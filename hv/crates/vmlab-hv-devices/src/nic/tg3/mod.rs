//! The Broadcom BCM57762 gigabit Ethernet function (phase asahi, card Z21,
//! feature N24 and part K8 of `hv/docs/plans/phase-asahi/DESIGN.md`): the
//! one PCIe function of the Apple M1 Mac mini (J274) that is not Apple's,
//! behind port 2 of its PCIe host. Linux drives it with `tg3`, as a chip of
//! the 57765 class (`ASIC_REV_57766`).
//!
//! Sources read, for facts, nothing copied: Linux v6.18
//! `drivers/net/ethernet/broadcom/tg3.c` and `tg3.h` (the identity, the
//! register and SRAM map, the descriptor and status block formats, what the
//! driver polls, its interrupt protocol and its MSI test); IEEE 802.3
//! clause 22 for the PHY; the PCI and PCI Express base specifications for
//! the capabilities. No Broadcom document, no Broadcom firmware, no Apple
//! file.
//!
//! What the model is:
//!
//! - PCI 14e4:1682, class 020000, one 64-bit memory BAR of 64 KiB, the power
//!   management capability at 0x48, a 64-bit MSI capability with one vector
//!   at 0x58 (its data word is the driver's `TG3PCI_MSI_DATA`, 0x64), a PCI
//!   Express endpoint capability at 0xac (`TG3PCI_DEV_STATUS_CTRL`, 0xb4, is
//!   its device control) and the product ID 0x57766001 at 0xfc
//!   (`TG3PCI_GEN15_PRODID_ASICREV`), which `MISC_HOST_CTRL` (0x68) sends
//!   the driver to with 0xf000 in its upper half. No MSI-X capability: the
//!   real chip has five vectors and receive-side scaling, the model one
//!   vector (mark D, finding F2 of the card's report).
//! - The first 256 bytes of the BAR are the configuration space, so the
//!   driver's registers at 0x68 to 0xff are one store in both views; the
//!   memory window pair (0x7c, 0x84) and the register window pair (0x78,
//!   0x80) reach the SRAM and the registers indirectly. The BAR's upper half
//!   (0x8000) is the SRAM window the memory window base selects.
//! - Every register that the model gives no behaviour reads what was last
//!   written, which makes each block's ENABLE bit read back as the driver
//!   polls it. Those with behaviour: the MDIO command (`MAC_MI_COM`), done
//!   at once; the NVRAM arbiter and the CPMU's mutex, which grant at once; `NVRAM_CFG1`, whose
//!   vendor field names no part the driver knows, so it runs without NVRAM
//!   and the device address comes from the tree; the core clock reset of
//!   `GRC_MISC_CFG`; `GRC_LOCAL_CTRL`'s interrupt set and clear;
//!   `HOSTCC_MODE`'s "now"; `MAC_STATUS`, whose change bits clear by
//!   writing them; and the mailboxes.
//! - The boot code is emulated: a core reset puts the inverted magic in the
//!   firmware mailbox of the SRAM (0x0b50) at once, which ends the driver's
//!   wait, and loads the device's address into `MAC_ADDR_0`; the RX CPU's
//!   breakpoint register says the boot code waits in its service loop. A
//!   core reset keeps `MSGINT_MODE`, which the driver sets once before the
//!   reset of a bring-up (finding F1 of the card's report). No firmware
//!   patch is loaded or needed: the driver asks for `tg357766` at open and
//!   goes on without EEE when it is missing (mark D).
//! - The PHY at address 1 is the BCM57765's (identifier 0x5c0d8a40): clause
//!   22 registers whose link follows the connection to the switch, whose
//!   link is down while a restarted negotiation runs and then comes up at
//!   1000 Mb/s full duplex, the auxiliary control shadows, the auxiliary
//!   status that reports the speed, and the latched interrupt status.
//! - The rings live in host memory, as a chip of the 57765 class keeps them:
//!   the send ring of the send RCB (SRAM 0x100), the standard receive
//!   producer ring of `RCVDBDI_STD_BD`, and the receive return ring of the
//!   return RCB (SRAM 0x200). The status block is written at the address of
//!   `HOSTCC_STATUS_BLK_HOST_ADDR` with an incremented tag at each update,
//!   after a transmit doorbell, after a batch of received frames, on
//!   `HOSTCC_MODE`'s "now" and on a change of the link.
//! - Transmit: a frame is the buffers up to the descriptor with END. Its
//!   first descriptor's flags ask for the checksum of the IPv4 header, which
//!   macOS does and Linux does not, for the TCP or UDP checksum, a VLAN tag
//!   to insert, or (an MSS in the upper half of the tag word) TCP
//!   segmentation, which the model does from the frame's own headers: each
//!   segment gets its IP length and identifier, its sequence number, its
//!   flags, and both checksums.
//! - Receive: the filter of the four perfect addresses and the twelve
//!   extended ones, broadcast, the multicast hash and promiscuous mode; the
//!   VLAN tag stripped unless `RX_MODE_KEEP_VLAN_TAG`; the length with the
//!   FCS, which the driver takes off; the IP and TCP or UDP checksums
//!   verified and reported.
//! - Interrupts follow the tagged status protocol: the interrupt mailbox
//!   holds the tag that the driver has seen in its upper byte, or 1 to mask.
//!   An interrupt is due while the status tag differs from the mailbox's
//!   and nothing masks it (`MISC_HOST_CTRL`'s mask bit). With MSI enabled
//!   (the capability and `MSGINT_MODE`) a message is sent each time the
//!   interrupt becomes due, and in one-shot mode (no `ONE_SHOT_DISABLE`)
//!   the next waits for a write of the mailbox; otherwise the INTx line is
//!   the level.
//! - Descriptors and the status block are little-endian, as an arm64 or x86
//!   host is: the byte and word swap modes of `GRC_MODE` are not modelled
//!   (mark D). No jumbo ring, no statistics block, no APE, no PTP.
//!
//! Every descriptor and buffer access goes through [`GuestMemory`], which
//! on the Apple machine is a DART window: an address that the window does
//! not reach fails that access and is skipped. Under macOS the machine
//! gives the function a [`BusMemory`] in its place ([`Tg3::set_bus`]),
//! which walks the DART's tables at each access (card #3277, stop G1700).

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::phy::Phy;
use super::{Link, LinkClient, fcs, fold, ones_sum};
use crate::usb::BusMemory;
use crate::usb::ring::{Dma, DmaMemory};
use crate::{
    BarInfo, BarKind, DeviceError, GuestMemory, IrqLine, MsiMessage, MsiSink, PciDevice,
    PciSnapshot, Resettable, Snapshot,
};

/// PCI identity: 14e4:1682, the BCM57762.
pub const VENDOR_DEVICE: u32 = 0x1682_14e4;
/// The subsystem: Broadcom's own (mark D: the value of a J274 is not in
/// any source the card read).
const SUBSYSTEM: u32 = 0x1682_14e4;
/// `TG3PCI_GEN15_PRODID_ASICREV`: ASIC 57766, revision A1.
pub const CHIP_REV_ID: u32 = 0x5776_6001;
/// The size of BAR 0.
pub const BAR_SIZE: u64 = 64 << 10;
/// The SRAM the model keeps: the windows reach 128 KiB.
const SRAM_SIZE: usize = 128 << 10;
/// The PHY's MDIO address (`TG3_PHY_MII_ADDR`).
const PHY_ADDRESS: u32 = 1;
/// PHYSID1 and PHYSID2 of the BCM57765 PHY, `TG3_PHY_ID_BCM57765`.
const PHY_ID: [u16; 2] = [0x0362, 0x5e40];

// Configuration space (and the BAR's first 256 bytes).
const PM_CAP: usize = 0x48;
const MSI_CAP: usize = 0x58;
const PCIE_CAP: usize = 0xac;
pub const MISC_HOST_CTRL: usize = 0x68;
const REG_BASE_ADDR: usize = 0x78;
const MEM_WIN_BASE_ADDR: usize = 0x7c;
const REG_DATA: usize = 0x80;
const MEM_WIN_DATA: usize = 0x84;
const GEN15_PRODID_ASICREV: usize = 0xfc;
const MISC_HOST_CTRL_CLEAR_INT: u32 = 1 << 0;
pub const MISC_HOST_CTRL_MASK_PCI_INT: u32 = 1 << 1;
const MISC_HOST_CTRL_TAGGED_STATUS: u32 = 1 << 9;

// Mailboxes (the low word of each 64-bit mailbox).
pub const INT_MBOX_0: usize = 0x204;
pub const STD_PROD_MBOX: usize = 0x26c;
pub const RET_CON_MBOX_0: usize = 0x284;
pub const SND_PROD_MBOX_0: usize = 0x304;

// MAC.
const MAC_STATUS: usize = 0x404;
const MAC_STATUS_LNKSTATE_CHANGED: u32 = 1 << 12;
pub const MAC_ADDR_0_HIGH: usize = 0x410;
const MAC_MI_COM: usize = 0x44c;
const MI_COM_CMD_WRITE: u32 = 0x0400_0000;
const MI_COM_CMD_READ: u32 = 0x0800_0000;
const MI_COM_READ_FAILED: u32 = 0x1000_0000;
const MI_COM_BUSY: u32 = 0x2000_0000;
pub const MAC_RX_MODE: usize = 0x468;
pub const RX_MODE_ENABLE: u32 = 1 << 1;
const RX_MODE_PROMISC: u32 = 1 << 8;
const RX_MODE_KEEP_VLAN_TAG: u32 = 1 << 10;
const MAC_HASH_REG_0: usize = 0x470;
const MAC_EXTADDR_0_HIGH: usize = 0x530;

// Receive and host coalescing.
pub const RCVDBDI_STD_BD: usize = 0x2450;
pub const HOSTCC_MODE: usize = 0x3c00;
pub const HOSTCC_MODE_ENABLE: u32 = 1 << 1;
pub const HOSTCC_MODE_NOW: u32 = 1 << 3;
pub const HOSTCC_STATUS_BLK_HOST_ADDR: usize = 0x3c38;

// GRC, message interrupts, NVRAM.
pub const MSGINT_MODE: usize = 0x6000;
pub const MSGINT_MODE_ENABLE: u32 = 1 << 1;
pub const MSGINT_MODE_ONE_SHOT_DISABLE: u32 = 1 << 5;
const GRC_MISC_CFG: usize = 0x6804;
pub const GRC_MISC_CFG_CORECLK_RESET: u32 = 1 << 0;
const GRC_LOCAL_CTRL: usize = 0x6808;
const GRC_LCLCTRL_CLEARINT: u32 = 1 << 1;
const GRC_LCLCTRL_SETINT: u32 = 1 << 2;
const NVRAM_CFG1: usize = 0x7014;
/// The CPMU's mutex: a request bit per agent, and the grant that answers it
/// and that the agent clears by writing it (`TG3_CPMU_MUTEX_REQ` and `_GNT`).
pub const CPMU_MUTEX_REQ: usize = 0x365c;
pub const CPMU_MUTEX_GNT: usize = 0x3660;
/// The RX CPU's breakpoint register, where the boot code says it waits in
/// its service loop (`TG3_SBROM_IN_SERVICE_LOOP`), which the driver polls
/// before it would patch a 57766's firmware.
pub const RX_CPU_HWBKPT: usize = 0x5034;
const SBROM_IN_SERVICE_LOOP: u32 = 0x51;
/// A vendor field (`FLASH_5787VENDOR_MICRO_EEPROM_64KHZ`) that the 57765
/// class's NVRAM probe does not take: the driver sets `NO_NVRAM`.
const NVRAM_CFG1_RESET: u32 = 0x0300_0000;
pub const NVRAM_SWARB: usize = 0x7020;
pub const SWARB_REQ_SET1: u32 = 1 << 1;
const SWARB_REQ_CLR1: u32 = 1 << 5;
pub const SWARB_GNT1: u32 = 1 << 9;

// SRAM.
pub const SRAM_WINDOW: u64 = 0x8000;
pub const SRAM_SEND_RCB: usize = 0x100;
pub const SRAM_RCV_RET_RCB: usize = 0x200;
pub const SRAM_FIRMWARE_MBOX: usize = 0x0b50;
/// `NIC_SRAM_FW_ASF_STATUS_MBOX`: where the boot code without management
/// firmware says, with the same inverted magic, that it is done.
pub const SRAM_ASF_STATUS_MBOX: usize = 0x0c00;
pub const FIRMWARE_MBOX_MAGIC1: u32 = 0x4b65_7654;
const BDINFO_FLAGS_DISABLED: u32 = 1 << 1;

// Descriptor flags.
pub const TXD_FLAG_TCPUDP_CSUM: u32 = 0x0001;
pub const TXD_FLAG_IP_CSUM: u32 = 0x0002;
pub const TXD_FLAG_END: u32 = 0x0004;
pub const TXD_FLAG_VLAN: u32 = 0x0040;
pub const RXD_FLAG_END: u32 = 0x0004;
pub const RXD_FLAG_VLAN: u32 = 0x0040;
pub const RXD_FLAG_IP_CSUM: u32 = 0x1000;
pub const RXD_FLAG_TCPUDP_CSUM: u32 = 0x2000;
pub const RXD_FLAG_IS_TCP: u32 = 0x4000;
pub const SD_STATUS_UPDATED: u32 = 1 << 0;
pub const SD_STATUS_LINK_CHG: u32 = 1 << 1;

// PHY vendor registers.
const MII_TG3_AUX_CTRL: usize = 0x18;
const MII_TG3_AUX_STAT: usize = 0x19;
const MII_TG3_ISTAT: usize = 0x1a;
/// How long the link is down after a reset of the PHY or a restart of its
/// negotiation, until the event of the new link. The `break_link_timer` of
/// IEEE 802.3 clause 28 alone takes 1.2 to 1.5 s. The driver of macOS relies
/// on it: it resets the PHY when a link that is up reports a change, and
/// pauses for 1 s when it sets a link up. With an event inside that pause
/// it started over without end and held the lock of the interface (card
/// #3815, stop G3460). The model reports no event for the loss of the link
/// that the driver itself caused (mark D).
const NEGOTIATION: std::time::Duration = std::time::Duration::from_millis(1500);
const AUX_STAT_1000FULL: u16 = 0x0700;
const AUX_STAT_LINK: u16 = 0x0004;
const ISTAT_LINKCHG: u16 = 0x0002;

/// The biggest frame the model gathers: a segmentation request's 64 KiB
/// plus its headers.
const MAX_TX_FRAME: usize = 0x1_0000 + 256;

/// The power-on configuration space.
fn config_reset() -> [u8; 256] {
    let mut c = [0u8; 256];
    let put = |c: &mut [u8; 256], at: usize, value: u32| {
        c[at..at + 4].copy_from_slice(&value.to_le_bytes())
    };
    put(&mut c, 0x00, VENDOR_DEVICE);
    // Status: a capability list.
    put(&mut c, 0x04, 0x0010_0000);
    // Revision 1, Ethernet controller.
    put(&mut c, 0x08, 0x0200_0001);
    put(&mut c, 0x2c, SUBSYSTEM);
    c[0x34] = PM_CAP as u8;
    c[0x3d] = 1;
    // Power management, version 3, PME from D0, D3hot and D3cold.
    put(&mut c, PM_CAP, 0xc803_0001 | (MSI_CAP as u32) << 8);
    // MSI: 64-bit, one vector.
    put(&mut c, MSI_CAP, 0x0080_0005 | (PCIE_CAP as u32) << 8);
    put(&mut c, MISC_HOST_CTRL, 0xf000_0000);
    // PCI Express version 2, an endpoint.
    put(&mut c, PCIE_CAP, 0x0002_0010);
    // A payload of 256 bytes, role-based error reporting.
    put(&mut c, PCIE_CAP + 0x04, 0x0000_8001);
    // Relaxed ordering, no snoop, reads of 512 bytes.
    put(&mut c, PCIE_CAP + 0x08, 0x0000_2810);
    // 5 GT/s, x1, ASPM L0s and L1.
    put(&mut c, PCIE_CAP + 0x0c, 0x0000_0c12);
    // The link: 5 GT/s, x1, the slot's clock.
    put(&mut c, PCIE_CAP + 0x10, 0x1012_0000);
    // Link capabilities 2: 2.5 and 5 GT/s.
    put(&mut c, PCIE_CAP + 0x2c, 0x0000_0006);
    put(&mut c, GEN15_PRODID_ASICREV, CHIP_REV_ID);
    c
}

/// The bits of a configuration dword that a write changes. The driver's
/// registers from 0x68 are plain storage, but for the revision field of
/// `MISC_HOST_CTRL` and the product ID.
fn config_writable(offset: usize) -> u32 {
    match offset {
        0x04 => 0x0000_0546,
        0x0c => 0x0000_ffff,
        0x3c => 0x0000_00ff,
        o if o == PM_CAP + 4 => 0x0000_0103,
        // MSI enable; the vector count stays one.
        o if o == MSI_CAP => 0x0001_0000,
        o if (MSI_CAP + 4..MSI_CAP + 16).contains(&o) => u32::MAX,
        MISC_HOST_CTRL => 0x0000_ffff,
        GEN15_PRODID_ASICREV => 0,
        o if (MISC_HOST_CTRL..PCIE_CAP).contains(&o) => u32::MAX,
        // Device, link, device 2 and link 2 control.
        o if o == PCIE_CAP + 0x08
            || o == PCIE_CAP + 0x10
            || o == PCIE_CAP + 0x28
            || o == PCIE_CAP + 0x30 =>
        {
            0x0000_ffff
        }
        o if (PCIE_CAP + 0x3c..GEN15_PRODID_ASICREV).contains(&o) => u32::MAX,
        _ => 0,
    }
}

/// The PHY: the shared clause 22 PHY with the BCM57765's identifier and
/// the vendor registers that `tg3` reads.
#[derive(Clone, Serialize, Deserialize)]
struct Tg3Phy {
    mii: Phy,
    /// The shadows of the auxiliary control register.
    aux: [u16; 8],
    /// The shadow a read of the auxiliary control register returns.
    aux_read: u8,
    /// The latched interrupt status (`MII_TG3_ISTAT`), cleared by a read.
    istat: u16,
}

impl Tg3Phy {
    fn new() -> Self {
        let mut mii = Phy::new();
        mii.regs[2] = PHY_ID[0];
        mii.regs[3] = PHY_ID[1];
        Self {
            mii,
            aux: [0; 8],
            aux_read: 0,
            istat: 0,
        }
    }

    fn read(&mut self, reg: usize, carrier: bool) -> u16 {
        match reg {
            MII_TG3_AUX_CTRL => self.aux[usize::from(self.aux_read & 7)],
            MII_TG3_AUX_STAT if self.mii.link(carrier) => AUX_STAT_1000FULL | AUX_STAT_LINK,
            MII_TG3_AUX_STAT => 0,
            MII_TG3_ISTAT => std::mem::take(&mut self.istat),
            _ => self.mii.read(reg, carrier),
        }
    }

    fn write(&mut self, reg: usize, value: u16) {
        match reg {
            0 if value & 0x8000 != 0 => {
                let istat = self.istat;
                *self = Self::new();
                self.istat = istat;
            }
            MII_TG3_AUX_CTRL => {
                let shadow = usize::from(value & 7);
                if shadow == 7 && value & 0x8000 == 0 {
                    // A read select of the misc shadow's field.
                    self.aux_read = ((value >> 12) & 7) as u8;
                } else {
                    self.aux[shadow] = value;
                    self.aux_read = shadow as u8;
                }
            }
            MII_TG3_AUX_STAT | MII_TG3_ISTAT => {}
            _ => self.mii.write(reg, value),
        }
    }
}

/// A frame being gathered from send descriptors.
#[derive(Clone, Default, Serialize, Deserialize)]
struct TxFrame {
    data: Vec<u8>,
    /// The flags and tag word of its first descriptor.
    flags: Option<(u32, u32)>,
}

/// The BCM57762 function.
pub struct Tg3 {
    id: String,
    memory: Dma,
    irq: Arc<dyn IrqLine>,
    msi: Arc<dyn MsiSink>,
    link: Link,
    mac: [u8; 6],
    config: [u8; 256],
    /// The registers from 0x100 to 0x7fff, by dword.
    regs: Vec<u32>,
    sram: Vec<u32>,
    phy: Tg3Phy,
    carrier: bool,
    tx: TxFrame,
    tx_cons: u32,
    std_cons: u32,
    ret_prod: u32,
    status_tag: u8,
    /// A status update the driver has not written the mailbox since (the
    /// untagged protocol).
    unacked: bool,
    /// `GRC_LOCAL_CTRL`'s interrupt set, until its clear or a mailbox write.
    forced: bool,
    /// One-shot MSI: a message was sent and the next waits for a mailbox
    /// write.
    oneshot: bool,
    /// Whether the interrupt was due at the last evaluation (the edge an
    /// MSI is sent on).
    due: bool,
    level: bool,
    /// Received frames written since the last status update.
    rx_dirty: bool,
    /// When the negotiation that the driver started ends in a link event.
    /// The PHY has no link until then.
    negotiated: Option<Instant>,
    quiesced: bool,
}

impl Tg3 {
    pub fn new(
        id: impl Into<String>,
        mac: [u8; 6],
        memory: GuestMemory,
        irq: Arc<dyn IrqLine>,
        msi: Arc<dyn MsiSink>,
    ) -> std::io::Result<Self> {
        let mut device = Self {
            id: id.into(),
            memory: Dma { memory, bus: None },
            irq,
            msi,
            link: Link::new()?,
            mac,
            config: config_reset(),
            regs: vec![0; 0x8000 / 4],
            sram: vec![0; SRAM_SIZE / 4],
            phy: Tg3Phy::new(),
            carrier: false,
            tx: TxFrame::default(),
            tx_cons: 0,
            std_cons: 0,
            ret_prod: 0,
            status_tag: 0,
            unacked: false,
            forced: false,
            oneshot: false,
            due: false,
            level: false,
            rx_dirty: false,
            negotiated: None,
            quiesced: false,
        };
        device.core_reset();
        Ok(device)
    }

    /// Connect to the switch at `socket` and start passing frames.
    pub fn start(device: &Arc<parking_lot::Mutex<Self>>, socket: std::path::PathBuf) {
        let mut link = std::mem::replace(
            &mut device.lock().link,
            Link::new().expect("socketpair for the tg3 link"),
        );
        link.start(device, socket);
        device.lock().link = link;
    }

    /// Reach the rings, the status block and the buffers through `bus` in
    /// place of the memory that the function was made with.
    pub fn set_bus(&mut self, bus: Arc<dyn BusMemory>) {
        self.memory.bus = Some(bus);
    }

    /// The link this model sends through (tests read frames off it).
    pub fn link(&self) -> &Link {
        &self.link
    }

    fn cfg(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.config[offset..offset + 4].try_into().unwrap())
    }

    fn set_cfg(&mut self, offset: usize, value: u32) {
        self.config[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn reg(&self, offset: usize) -> u32 {
        self.regs.get(offset / 4).copied().unwrap_or(0)
    }

    fn set(&mut self, offset: usize, value: u32) {
        if let Some(r) = self.regs.get_mut(offset / 4) {
            *r = value;
        }
    }

    fn sram_read(&self, address: u32) -> u32 {
        self.sram.get(address as usize / 4).copied().unwrap_or(0)
    }

    fn sram_write(&mut self, address: u32, value: u32) {
        if let Some(word) = self.sram.get_mut(address as usize / 4) {
            *word = value;
        }
    }

    fn bus_master(&self) -> bool {
        self.config[4] & 4 != 0
    }

    /// The core clock reset, and the emulated boot code after it.
    fn core_reset(&mut self) {
        // The message block keeps its mode: the driver turns MSI on once,
        // before the reset of each bring-up, and puts it back after one
        // only on the 5780 class (`tg3_restore_pci_state`).
        let msgint = self.reg(MSGINT_MODE);
        self.regs.fill(0);
        self.set(MSGINT_MODE, msgint);
        self.set(NVRAM_CFG1, NVRAM_CFG1_RESET);
        let mac = self.mac;
        self.set(MAC_ADDR_0_HIGH, u32::from(mac[0]) << 8 | u32::from(mac[1]));
        self.set(
            MAC_ADDR_0_HIGH + 4,
            u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]),
        );
        self.sram_write(SRAM_FIRMWARE_MBOX as u32, !FIRMWARE_MBOX_MAGIC1);
        // macOS waits for this one after a reset, for 13 s (card #3277,
        // stop G1703), Linux when it powers the port down.
        self.sram_write(SRAM_ASF_STATUS_MBOX as u32, !FIRMWARE_MBOX_MAGIC1);
        self.tx = TxFrame::default();
        self.tx_cons = 0;
        self.std_cons = 0;
        self.ret_prod = 0;
        self.status_tag = 0;
        self.unacked = false;
        self.forced = false;
        self.oneshot = false;
        self.rx_dirty = false;
        self.drive();
    }

    // Interrupts.

    fn msi_enabled(&self) -> bool {
        self.config[MSI_CAP + 2] & 1 != 0 && self.reg(MSGINT_MODE) & MSGINT_MODE_ENABLE != 0
    }

    /// Whether an interrupt is due: unmasked, with status the driver has
    /// not acknowledged.
    fn interrupt_due(&self) -> bool {
        let mailbox = self.reg(INT_MBOX_0);
        let misc = self.cfg(MISC_HOST_CTRL);
        if misc & MISC_HOST_CTRL_MASK_PCI_INT != 0 {
            return false;
        }
        if self.forced {
            return true;
        }
        if mailbox & 1 != 0 {
            return false;
        }
        if misc & MISC_HOST_CTRL_TAGGED_STATUS != 0 {
            self.status_tag != (mailbox >> 24) as u8
        } else {
            self.unacked
        }
    }

    /// Give the interrupt its level or send its message.
    fn drive(&mut self) {
        let due = self.interrupt_due();
        if self.msi_enabled() {
            let due = due && !self.oneshot;
            if due && !self.due && self.bus_master() {
                let address =
                    u64::from(self.cfg(MSI_CAP + 4)) | u64::from(self.cfg(MSI_CAP + 8)) << 32;
                let data = self.cfg(MSI_CAP + 12) & 0xffff;
                self.msi.signal(MsiMessage { address, data });
                if self.reg(MSGINT_MODE) & MSGINT_MODE_ONE_SHOT_DISABLE == 0 {
                    self.oneshot = true;
                }
            }
            self.due = due && !self.oneshot;
            self.set_level(false);
        } else {
            self.due = due;
            self.set_level(due && self.config[5] & 4 == 0);
        }
    }

    fn set_level(&mut self, level: bool) {
        if self.level != level {
            self.level = level;
            self.irq.set_level(level);
        }
    }

    /// Write the status block with a new tag, and interrupt.
    fn update_status(&mut self) {
        if !self.bus_master() || self.reg(HOSTCC_MODE) & HOSTCC_MODE_ENABLE == 0 {
            return;
        }
        let address = u64::from(self.reg(HOSTCC_STATUS_BLK_HOST_ADDR)) << 32
            | u64::from(self.reg(HOSTCC_STATUS_BLK_HOST_ADDR + 4));
        if address == 0 {
            return;
        }
        self.status_tag = self.status_tag.wrapping_add(1);
        let mut status = SD_STATUS_UPDATED;
        if self.reg(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED != 0 {
            status |= SD_STATUS_LINK_CHG;
        }
        let mut indices = [0u8; 12];
        indices[2..4].copy_from_slice(&(self.std_cons as u16).to_le_bytes());
        indices[8..10].copy_from_slice(&(self.ret_prod as u16).to_le_bytes());
        indices[10..12].copy_from_slice(&(self.tx_cons as u16).to_le_bytes());
        let mut head = [0u8; 8];
        head[..4].copy_from_slice(&status.to_le_bytes());
        head[4..].copy_from_slice(&u32::from(self.status_tag).to_le_bytes());
        // The indices land before the tag that announces them.
        let _ = self.memory.dma_write(address.wrapping_add(8), &indices);
        let _ = self.memory.dma_write(address, &head);
        self.unacked = true;
        self.drive();
    }

    /// The link changed: say so in the PHY, the MAC and the status block.
    fn link_event(&mut self) {
        self.phy.istat |= ISTAT_LINKCHG;
        self.set(
            MAC_STATUS,
            self.reg(MAC_STATUS) | MAC_STATUS_LNKSTATE_CHANGED,
        );
        self.update_status();
    }

    // Register access.

    /// A configuration dword (and the BAR's view of it).
    fn config_dword(&mut self, offset: usize) -> u32 {
        match offset {
            REG_DATA => {
                let address = self.cfg(REG_BASE_ADDR) as usize;
                self.read_register(address & !3)
            }
            MEM_WIN_DATA => self.sram_read(self.cfg(MEM_WIN_BASE_ADDR) & !3),
            o if o < 256 => self.cfg(o),
            _ => 0,
        }
    }

    fn write_config_dword(&mut self, offset: usize, value: u32, mask: u32) {
        match offset {
            REG_DATA => {
                let address = self.cfg(REG_BASE_ADDR) as usize & !3;
                let old = self.read_register_raw(address);
                self.write_register(address, (old & !mask) | (value & mask));
            }
            MEM_WIN_DATA => {
                let address = self.cfg(MEM_WIN_BASE_ADDR) & !3;
                let old = self.sram_read(address);
                self.sram_write(address, (old & !mask) | (value & mask));
            }
            o if o < 256 => {
                let keep = config_writable(o) & mask;
                let old = self.cfg(o);
                self.set_cfg(o, (old & !keep) | (value & keep));
                if o == MISC_HOST_CTRL && value & mask & MISC_HOST_CTRL_CLEAR_INT != 0 {
                    self.forced = false;
                }
                if o == 0x04 || o == MSI_CAP || o == MISC_HOST_CTRL {
                    self.drive();
                }
                if o == 0x04 {
                    // Bus mastering lets held frames and the rings move.
                    self.link.kick();
                    self.transmit();
                }
            }
            _ => {}
        }
    }

    /// A register as stored, with no side effect.
    fn read_register_raw(&self, offset: usize) -> u32 {
        if offset < 256 {
            self.cfg(offset)
        } else {
            self.reg(offset)
        }
    }

    fn read_register(&mut self, offset: usize) -> u32 {
        match offset {
            o if o < 256 => self.config_dword(o),
            NVRAM_SWARB => self.reg(offset),
            RX_CPU_HWBKPT => SBROM_IN_SERVICE_LOOP,
            o if o >= 0x8000 => 0,
            _ => self.reg(offset),
        }
    }

    fn write_register(&mut self, offset: usize, value: u32) {
        match offset {
            o if o < 256 => self.write_config_dword(o, value, u32::MAX),
            INT_MBOX_0 => {
                self.set(offset, value);
                self.oneshot = false;
                self.forced = false;
                self.unacked = false;
                // The edge starts again from the mailbox write.
                self.due = false;
                self.drive();
            }
            STD_PROD_MBOX | RET_CON_MBOX_0 => {
                self.set(offset, value);
                self.link.kick();
            }
            SND_PROD_MBOX_0 => {
                self.set(offset, value);
                self.transmit();
            }
            MAC_STATUS => self.set(offset, self.reg(offset) & !value),
            MAC_MI_COM => self.mdio(value),
            GRC_MISC_CFG => {
                if value & GRC_MISC_CFG_CORECLK_RESET != 0 {
                    self.core_reset();
                }
                self.set(offset, value & !GRC_MISC_CFG_CORECLK_RESET);
            }
            GRC_LOCAL_CTRL => {
                if value & GRC_LCLCTRL_SETINT != 0 {
                    self.forced = true;
                }
                if value & GRC_LCLCTRL_CLEARINT != 0 {
                    self.forced = false;
                }
                self.set(offset, value & !(GRC_LCLCTRL_SETINT | GRC_LCLCTRL_CLEARINT));
                self.drive();
            }
            HOSTCC_MODE => {
                self.set(offset, value & !HOSTCC_MODE_NOW);
                if value & HOSTCC_MODE_NOW != 0 {
                    self.update_status();
                }
            }
            NVRAM_SWARB => {
                let mut grant = self.reg(offset) & SWARB_GNT1;
                if value & SWARB_REQ_SET1 != 0 {
                    grant = SWARB_GNT1;
                }
                if value & SWARB_REQ_CLR1 != 0 {
                    grant = 0;
                }
                self.set(offset, grant);
            }
            // No other agent asks for the mutex. macOS waits for the grant
            // for 5 s at each reset (card #3277, stop G1702).
            CPMU_MUTEX_REQ => {
                self.set(offset, value);
                self.set(CPMU_MUTEX_GNT, self.reg(CPMU_MUTEX_GNT) | value);
            }
            CPMU_MUTEX_GNT => self.set(offset, self.reg(offset) & !value),
            o if o >= 0x8000 => {}
            _ => self.set(offset, value),
        }
    }

    /// An MDIO command, done at once.
    fn mdio(&mut self, value: u32) {
        let address = (value >> 21) & 0x1f;
        let reg = ((value >> 16) & 0x1f) as usize;
        let mut result = value & !(MI_COM_BUSY | MI_COM_READ_FAILED);
        if value & MI_COM_BUSY != 0 {
            if value & MI_COM_CMD_READ != 0 {
                let data = if address == PHY_ADDRESS {
                    let link = self.carrier && self.negotiated.is_none();
                    self.phy.read(reg, link)
                } else {
                    0xffff
                };
                result = (result & !0xffff) | u32::from(data);
            } else if value & MI_COM_CMD_WRITE != 0 && address == PHY_ADDRESS {
                self.phy.write(reg, value as u16);
                // A reset or a restarted negotiation of a PHY with a cable
                // ends in a link event, which the driver of macOS waits for
                // (card #3277, stop G1704).
                if !self.phy.mii.link(self.carrier) {
                    self.negotiated = None;
                } else if reg == 0 && value & 0x8200 != 0 {
                    self.negotiated = Some(Instant::now() + NEGOTIATION);
                    self.link.kick();
                }
            }
        }
        self.set(MAC_MI_COM, result);
    }

    /// A BAR access of `data.len()` bytes at `offset`, as dwords.
    fn access(&mut self, offset: u64, data: &mut [u8], write: Option<&[u8]>) {
        let mut done = 0;
        while done < data.len() {
            let at = offset + done as u64;
            let dword = (at & !3) as usize;
            let within = (at & 3) as usize;
            let n = (data.len() - done).min(4 - within);
            if let Some(bytes) = write {
                let mut value = [0u8; 4];
                value[within..within + n].copy_from_slice(&bytes[done..done + n]);
                let mask = (0..n).fold(0u32, |m, i| m | 0xff << ((within + i) * 8));
                self.write_dword(dword, u32::from_le_bytes(value), mask);
            } else {
                let value = self.read_dword(dword).to_le_bytes();
                data[done..done + n].copy_from_slice(&value[within..within + n]);
            }
            done += n;
        }
    }

    fn read_dword(&mut self, offset: usize) -> u32 {
        if offset as u64 >= SRAM_WINDOW {
            let base = self.cfg(MEM_WIN_BASE_ADDR) & !0x7fff;
            return self.sram_read(base + (offset as u32 - SRAM_WINDOW as u32));
        }
        self.read_register(offset)
    }

    fn write_dword(&mut self, offset: usize, value: u32, mask: u32) {
        if offset as u64 >= SRAM_WINDOW {
            let base = self.cfg(MEM_WIN_BASE_ADDR) & !0x7fff;
            let address = base + (offset as u32 - SRAM_WINDOW as u32);
            let old = self.sram_read(address);
            self.sram_write(address, (old & !mask) | (value & mask));
            return;
        }
        if offset < 256 {
            self.write_config_dword(offset, value, mask);
            return;
        }
        let old = self.read_register_raw(offset);
        self.write_register(offset, (old & !mask) | (value & mask));
    }

    // Transmit.

    /// A ring control block in the SRAM: (host address, entries), or
    /// `None` while it is disabled.
    fn rcb(&self, at: u32) -> Option<(u64, u32)> {
        let flags = self.sram_read(at + 8);
        let entries = flags >> 16;
        (flags & BDINFO_FLAGS_DISABLED == 0 && entries != 0).then(|| {
            (
                u64::from(self.sram_read(at)) << 32 | u64::from(self.sram_read(at + 4)),
                entries,
            )
        })
    }

    fn transmit(&mut self) {
        if self.quiesced || !self.bus_master() {
            return;
        }
        let Some((base, entries)) = self.rcb(SRAM_SEND_RCB as u32) else {
            return;
        };
        let producer = self.reg(SND_PROD_MBOX_0) % entries;
        let mut moved = false;
        while self.tx_cons % entries != producer {
            let index = self.tx_cons % entries;
            let mut desc = [0u8; 16];
            let Some(address) = base.checked_add(u64::from(index) * 16) else {
                break;
            };
            if self.memory.dma_read(address, &mut desc).is_err() {
                break;
            }
            let word = |i: usize| u32::from_le_bytes(desc[i * 4..i * 4 + 4].try_into().unwrap());
            let buffer = u64::from(word(0)) << 32 | u64::from(word(1));
            let len_flags = word(2);
            let length = (len_flags >> 16) as usize;
            if self.tx.flags.is_none() {
                self.tx.flags = Some((len_flags & 0xffff, word(3)));
            }
            if self.tx.data.len() + length <= MAX_TX_FRAME {
                let start = self.tx.data.len();
                self.tx.data.resize(start + length, 0);
                if self
                    .memory
                    .dma_read(buffer, &mut self.tx.data[start..])
                    .is_err()
                {
                    self.tx.data.truncate(start);
                }
            }
            self.tx_cons = (index + 1) % entries;
            moved = true;
            if len_flags & TXD_FLAG_END != 0 {
                let frame = std::mem::take(&mut self.tx);
                self.send(frame);
            }
        }
        if moved {
            self.update_status();
        }
    }

    fn send(&mut self, frame: TxFrame) {
        let (flags, tag) = frame.flags.unwrap_or((0, 0));
        let mut data = frame.data;
        if data.len() < 14 {
            return;
        }
        let mss = ((tag >> 16) & 0x3fff) as usize;
        let mut frames = if mss != 0 {
            segment(&data, mss)
        } else {
            // Of every IPv4 frame, ICMP and fragments among them: without it
            // no TCP and no ping of macOS is answered (card #3277, G1705).
            if flags & TXD_FLAG_IP_CSUM != 0 {
                ipv4_header_checksum(&mut data);
            }
            if flags & TXD_FLAG_TCPUDP_CSUM != 0 {
                l4_checksum(&mut data);
            }
            vec![data]
        };
        if flags & TXD_FLAG_VLAN != 0 {
            for frame in &mut frames {
                let mut tagged = Vec::with_capacity(frame.len() + 4);
                tagged.extend_from_slice(&frame[..12]);
                tagged.extend_from_slice(&[0x81, 0x00]);
                tagged.extend_from_slice(&(tag as u16).to_be_bytes());
                tagged.extend_from_slice(&frame[12..]);
                *frame = tagged;
            }
        }
        if self.carrier {
            for frame in frames {
                self.link.send(frame);
            }
        }
    }

    // Receive.

    fn accepts(&self, frame: &[u8]) -> bool {
        let mode = self.reg(MAC_RX_MODE);
        if mode & RX_MODE_PROMISC != 0 {
            return true;
        }
        let destination = &frame[..6];
        if destination.iter().all(|b| *b == 0xff) {
            return true;
        }
        if destination[0] & 1 != 0 {
            let mut crc = u32::MAX;
            for byte in destination {
                crc ^= u32::from(*byte);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xedb8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            let bit = crc & 0x7f;
            let word = self.reg(MAC_HASH_REG_0 + 4 * (bit as usize >> 5));
            return word & 1 << (bit & 31) != 0;
        }
        let high = u32::from(destination[0]) << 8 | u32::from(destination[1]);
        let low = u32::from_be_bytes([
            destination[2],
            destination[3],
            destination[4],
            destination[5],
        ]);
        let perfect = (0..4).map(|i| MAC_ADDR_0_HIGH + 8 * i);
        let extended = (0..12).map(|i| MAC_EXTADDR_0_HIGH + 8 * i);
        perfect
            .chain(extended)
            .any(|at| self.reg(at) & 0xffff == high && self.reg(at + 4) == low)
    }

    fn receive_frame(&mut self, input: &[u8]) -> bool {
        if self.quiesced || !self.bus_master() {
            return false;
        }
        if self.reg(MAC_RX_MODE) & RX_MODE_ENABLE == 0 || input.len() < 14 {
            return true;
        }
        if !self.accepts(input) {
            return true;
        }
        let Some((ret_base, ret_entries)) = self.rcb(SRAM_RCV_RET_RCB as u32) else {
            return true;
        };
        let std_base =
            u64::from(self.reg(RCVDBDI_STD_BD)) << 32 | u64::from(self.reg(RCVDBDI_STD_BD + 4));
        let std_entries = match self.reg(RCVDBDI_STD_BD + 8) >> 16 {
            0 => 512,
            n => n,
        };
        if std_base == 0 {
            return true;
        }
        let std_producer = self.reg(STD_PROD_MBOX) % std_entries;
        if self.std_cons % std_entries == std_producer {
            return false;
        }
        let ret_consumer = self.reg(RET_CON_MBOX_0) % ret_entries;
        if (self.ret_prod + 1) % ret_entries == ret_consumer {
            return false;
        }
        let mut frame = input.to_vec();
        let mut vlan = None;
        if self.reg(MAC_RX_MODE) & RX_MODE_KEEP_VLAN_TAG == 0
            && frame.len() >= 18
            && frame[12..14] == [0x81, 0x00]
        {
            vlan = Some(u16::from_be_bytes([frame[14], frame[15]]));
            frame.drain(12..16);
        }
        if frame.len() < 60 {
            frame.resize(60, 0);
        }
        let (csum_flags, csum) = receive_checksums(&frame);
        let fcs = fcs(&frame);
        frame.extend_from_slice(&fcs);
        let std_index = self.std_cons % std_entries;
        let mut desc = [0u8; 32];
        let Some(std_address) = std_base.checked_add(u64::from(std_index) * 32) else {
            return true;
        };
        if self.memory.dma_read(std_address, &mut desc).is_err() {
            return true;
        }
        self.std_cons = (std_index + 1) % std_entries;
        let word = |i: usize| u32::from_le_bytes(desc[i * 4..i * 4 + 4].try_into().unwrap());
        let buffer = u64::from(word(0)) << 32 | u64::from(word(1));
        let size = (word(2) & 0xffff) as usize;
        let opaque = word(7);
        let mut type_flags = RXD_FLAG_END;
        let mut err_vlan = 0;
        if frame.len() > size {
            // Too big for the buffer: returned with an error.
            err_vlan |= 0x0100_0000;
        } else {
            let _ = self.memory.dma_write(buffer, &frame);
            type_flags |= csum_flags;
        }
        if let Some(tag) = vlan {
            type_flags |= RXD_FLAG_VLAN;
            err_vlan |= u32::from(tag);
        }
        let mut ret = [0u8; 32];
        let mut put =
            |i: usize, value: u32| ret[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
        put(0, word(0));
        put(1, word(1));
        put(2, std_index << 16 | frame.len().min(0xffff) as u32);
        put(3, type_flags);
        put(4, csum);
        put(5, err_vlan);
        put(7, opaque);
        let ret_index = self.ret_prod % ret_entries;
        if let Some(address) = ret_base.checked_add(u64::from(ret_index) * 32) {
            let _ = self.memory.dma_write(address, &ret);
        }
        self.ret_prod = (ret_index + 1) % ret_entries;
        self.rx_dirty = true;
        true
    }
}

/// Where the IP and TCP or UDP headers of an untagged frame are.
struct Layers {
    l3: usize,
    v6: bool,
    l4: usize,
    protocol: u8,
    end: usize,
}

fn layers(frame: &[u8]) -> Option<Layers> {
    let ethertype = u16::from_be_bytes([*frame.get(12)?, *frame.get(13)?]);
    let l3 = 14;
    match ethertype {
        0x0800 => {
            let ihl = usize::from(frame.get(l3)? & 0xf) * 4;
            if frame[l3] >> 4 != 4 || ihl < 20 || frame.len() < l3 + ihl {
                return None;
            }
            let total = usize::from(u16::from_be_bytes([frame[l3 + 2], frame[l3 + 3]]));
            let fragment = u16::from_be_bytes([frame[l3 + 6], frame[l3 + 7]]) & 0x3fff != 0;
            if fragment || total < ihl || l3 + total > frame.len() {
                return None;
            }
            Some(Layers {
                l3,
                v6: false,
                l4: l3 + ihl,
                protocol: frame[l3 + 9],
                end: l3 + total,
            })
        }
        0x86dd => {
            if frame.len() < l3 + 40 || frame[l3] >> 4 != 6 {
                return None;
            }
            let payload = usize::from(u16::from_be_bytes([frame[l3 + 4], frame[l3 + 5]]));
            if l3 + 40 + payload > frame.len() {
                return None;
            }
            Some(Layers {
                l3,
                v6: true,
                l4: l3 + 40,
                protocol: frame[l3 + 6],
                end: l3 + 40 + payload,
            })
        }
        _ => None,
    }
    .filter(|l| matches!(l.protocol, 6 | 17))
}

/// The pseudo-header sum of the TCP or UDP segment `frame[l4..end]`.
fn pseudo_sum(frame: &[u8], l: &Layers) -> u32 {
    let length = (l.end - l.l4) as u32;
    let addresses = if l.v6 {
        &frame[l.l3 + 8..l.l3 + 40]
    } else {
        &frame[l.l3 + 12..l.l3 + 20]
    };
    ones_sum(0, addresses) + u32::from(l.protocol) + (length >> 16) + (length & 0xffff)
}

/// The offset of the checksum field in a TCP or UDP header.
fn checksum_field(l: &Layers) -> usize {
    l.l4 + if l.protocol == 6 { 16 } else { 6 }
}

/// Fill in the TCP or UDP checksum of a frame.
fn l4_checksum(frame: &mut [u8]) {
    let Some(l) = layers(frame) else {
        return;
    };
    let field = checksum_field(&l);
    if field + 2 > l.end {
        return;
    }
    frame[field..field + 2].fill(0);
    let mut sum = !fold(ones_sum(pseudo_sum(frame, &l), &frame[l.l4..l.end]));
    if l.protocol == 17 && sum == 0 {
        sum = 0xffff;
    }
    frame[field..field + 2].copy_from_slice(&sum.to_be_bytes());
}

/// Fill in the header checksum of an IPv4 frame, whatever it carries.
fn ipv4_header_checksum(frame: &mut [u8]) {
    const L3: usize = 14;
    if frame.len() < L3 + 20 || frame[12..14] != [0x08, 0x00] || frame[L3] >> 4 != 4 {
        return;
    }
    let l4 = L3 + usize::from(frame[L3] & 0xf) * 4;
    if l4 < L3 + 20 || l4 > frame.len() {
        return;
    }
    frame[L3 + 10..L3 + 12].fill(0);
    let sum = !fold(ones_sum(0, &frame[L3..l4]));
    frame[L3 + 10..L3 + 12].copy_from_slice(&sum.to_be_bytes());
}

/// TCP segmentation from the frame's own headers: each segment carries at
/// most `mss` bytes of payload behind a copy of the headers.
fn segment(frame: &[u8], mss: usize) -> Vec<Vec<u8>> {
    let Some(l) = layers(frame).filter(|l| l.protocol == 6) else {
        return vec![frame.to_vec()];
    };
    let header = l.l4 + usize::from(frame.get(l.l4 + 12).map_or(5, |b| b >> 4)) * 4;
    if header > frame.len() || header < l.l4 + 20 {
        return vec![frame.to_vec()];
    }
    // The driver puts one segment's length in the IP header: the payload
    // is everything after the headers.
    let payload = &frame[header..];
    if payload.is_empty() {
        let mut only = frame.to_vec();
        let l = Layers {
            end: only.len(),
            ..l
        };
        fix_lengths(&mut only, &l);
        ipv4_header_checksum(&mut only);
        l4_checksum(&mut only);
        return vec![only];
    }
    let chunks: Vec<&[u8]> = payload.chunks(mss).collect();
    let count = chunks.len();
    let sequence = u32::from_be_bytes(frame[l.l4 + 4..l.l4 + 8].try_into().unwrap());
    let id = u16::from_be_bytes([frame[l.l3 + 4], frame[l.l3 + 5]]);
    let mut offset = 0u32;
    let mut out = Vec::with_capacity(count);
    for (index, chunk) in chunks.into_iter().enumerate() {
        let mut segment = Vec::with_capacity(header + chunk.len());
        segment.extend_from_slice(&frame[..header]);
        segment.extend_from_slice(chunk);
        let seg = Layers {
            end: segment.len(),
            ..l
        };
        fix_lengths(&mut segment, &seg);
        if !seg.v6 {
            segment[seg.l3 + 4..seg.l3 + 6]
                .copy_from_slice(&id.wrapping_add(index as u16).to_be_bytes());
        }
        segment[seg.l4 + 4..seg.l4 + 8]
            .copy_from_slice(&sequence.wrapping_add(offset).to_be_bytes());
        if index + 1 != count {
            // FIN and PSH only on the last segment.
            segment[seg.l4 + 13] &= !0x09;
        }
        if index != 0 {
            // CWR only on the first.
            segment[seg.l4 + 13] &= !0x80;
        }
        ipv4_header_checksum(&mut segment);
        l4_checksum(&mut segment);
        offset = offset.wrapping_add(chunk.len() as u32);
        out.push(segment);
    }
    out
}

/// Set the IP length fields of `frame` for its end at `l.end`.
fn fix_lengths(frame: &mut [u8], l: &Layers) {
    if l.v6 {
        let length = (l.end - l.l3 - 40) as u16;
        frame[l.l3 + 4..l.l3 + 6].copy_from_slice(&length.to_be_bytes());
    } else {
        let length = (l.end - l.l3) as u16;
        frame[l.l3 + 2..l.l3 + 4].copy_from_slice(&length.to_be_bytes());
    }
}

/// The checksum flags and the checksum word of a received frame: the IP
/// header checksum in the upper half and the TCP or UDP checksum in the
/// lower, each 0xffff when it verifies.
fn receive_checksums(frame: &[u8]) -> (u32, u32) {
    let Some(l) = layers(frame) else {
        return (0, 0);
    };
    let mut flags = 0;
    let mut csum = 0;
    if !l.v6 && fold(ones_sum(0, &frame[l.l3..l.l4])) == 0xffff {
        flags |= RXD_FLAG_IP_CSUM;
        csum |= 0xffff << 16;
    }
    let field = checksum_field(&l);
    let unchecked_udp = l.protocol == 17 && frame.get(field..field + 2) == Some(&[0, 0]);
    if l.v6 || !unchecked_udp {
        let sum = fold(ones_sum(pseudo_sum(frame, &l), &frame[l.l4..l.end]));
        if sum == 0xffff {
            flags |= RXD_FLAG_TCPUDP_CSUM;
            csum |= 0xffff;
        }
    }
    if l.protocol == 6 {
        flags |= RXD_FLAG_IS_TCP;
    }
    (flags, csum)
}

impl LinkClient for Tg3 {
    fn link_changed(&mut self, up: bool) {
        if self.carrier == up {
            return;
        }
        self.carrier = up;
        self.negotiated = None;
        self.link_event();
    }

    fn receive(&mut self, frame: &[u8]) -> bool {
        self.receive_frame(frame)
    }

    fn poll_timers(&mut self, now: Instant) -> Option<Instant> {
        if self.quiesced {
            return None;
        }
        if std::mem::take(&mut self.rx_dirty) {
            self.update_status();
        }
        if self.negotiated.is_some_and(|at| at <= now) {
            self.negotiated = None;
            self.link_event();
        }
        self.negotiated
    }
}

impl PciDevice for Tg3 {
    fn config_read(&mut self, reg: usize) -> u32 {
        match reg.checked_mul(4) {
            Some(offset) if offset < 256 => self.config_dword(offset),
            _ => 0,
        }
    }

    fn config_write(&mut self, reg: usize, offset: u64, data: &[u8]) {
        let Some(base) = reg.checked_mul(4).filter(|b| *b < 256) else {
            return;
        };
        let within = offset as usize;
        if within + data.len() > 4 {
            return;
        }
        let mut value = [0u8; 4];
        value[within..within + data.len()].copy_from_slice(data);
        let mask = (0..data.len()).fold(0u32, |m, i| m | 0xff << ((within + i) * 8));
        self.write_config_dword(base, u32::from_le_bytes(value), mask);
    }

    fn bars(&self) -> Vec<BarInfo> {
        vec![BarInfo {
            index: 0,
            size: BAR_SIZE,
            kind: BarKind::Mmio64 {
                prefetchable: false,
            },
        }]
    }

    fn bar_read(&mut self, bar: u8, offset: u64, data: &mut [u8]) {
        if bar == 0 && offset + data.len() as u64 <= BAR_SIZE {
            self.access(offset, data, None);
        } else {
            data.fill(0xff);
        }
    }

    fn bar_write(&mut self, bar: u8, offset: u64, data: &[u8]) {
        if bar == 0 && offset + data.len() as u64 <= BAR_SIZE {
            let mut scratch = vec![0u8; data.len()];
            self.access(offset, &mut scratch, Some(data));
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    config: Vec<u8>,
    /// Non-zero registers and SRAM words: (dword index, value).
    regs: Vec<(u32, u32)>,
    sram: Vec<(u32, u32)>,
    phy: Tg3Phy,
    tx: TxFrame,
    tx_cons: u32,
    std_cons: u32,
    ret_prod: u32,
    status_tag: u8,
    unacked: bool,
    forced: bool,
    oneshot: bool,
    due: bool,
    level: bool,
    rx_dirty: bool,
    /// A negotiation was on its way. Its event comes after the restore.
    #[serde(default)]
    negotiating: bool,
}

fn nonzero(words: &[u32]) -> Vec<(u32, u32)> {
    words
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != 0)
        .map(|(i, v)| (i as u32, *v))
        .collect()
}

fn load(pairs: Vec<(u32, u32)>, len: usize, what: &str) -> Result<Vec<u32>, DeviceError> {
    let mut words = vec![0; len];
    for (index, value) in pairs {
        *words
            .get_mut(index as usize)
            .ok_or_else(|| DeviceError::State(format!("tg3 {what} word out of range")))? = value;
    }
    Ok(words)
}

impl Snapshot for Tg3 {
    fn quiesce(&mut self) {
        self.quiesced = true;
    }

    fn resume_snapshot(&mut self) {
        self.quiesced = false;
        self.link.kick();
    }

    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        serde_json::to_vec(&Saved {
            version: 1,
            config: self.config.to_vec(),
            regs: nonzero(&self.regs),
            sram: nonzero(&self.sram),
            phy: self.phy.clone(),
            tx: self.tx.clone(),
            tx_cons: self.tx_cons,
            std_cons: self.std_cons,
            ret_prod: self.ret_prod,
            status_tag: self.status_tag,
            unacked: self.unacked,
            forced: self.forced,
            oneshot: self.oneshot,
            due: self.due,
            level: self.level,
            rx_dirty: self.rx_dirty,
            negotiating: self.negotiated.is_some(),
        })
        .map_err(|e| DeviceError::State(e.to_string()))
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved =
            serde_json::from_slice(state).map_err(|e| DeviceError::State(e.to_string()))?;
        if saved.version != 1 || saved.config.len() != 256 || saved.phy.mii.regs.len() != 32 {
            return Err(DeviceError::State("invalid tg3 state".into()));
        }
        let regs = load(saved.regs, self.regs.len(), "register")?;
        let sram = load(saved.sram, self.sram.len(), "SRAM")?;
        self.config.copy_from_slice(&saved.config);
        self.regs = regs;
        self.sram = sram;
        self.phy = saved.phy;
        self.tx = saved.tx;
        self.tx_cons = saved.tx_cons;
        self.std_cons = saved.std_cons;
        self.ret_prod = saved.ret_prod;
        self.status_tag = saved.status_tag;
        self.unacked = saved.unacked;
        self.forced = saved.forced;
        self.oneshot = saved.oneshot;
        self.due = saved.due;
        self.rx_dirty = saved.rx_dirty;
        self.negotiated = saved.negotiating.then(Instant::now);
        // The line takes the restored level whatever it held.
        self.level = !saved.level;
        self.set_level(saved.level);
        self.link.kick();
        Ok(())
    }
}

impl Resettable for Tg3 {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.config = config_reset();
        self.sram.fill(0);
        self.phy = Tg3Phy::new();
        self.negotiated = None;
        self.due = false;
        self.core_reset();
        self.set_level(false);
        Ok(())
    }
}

impl PciSnapshot for Tg3 {
    fn quiesce(&mut self) {
        Snapshot::quiesce(self);
    }
    fn resume_snapshot(&mut self) {
        Snapshot::resume_snapshot(self);
    }
    fn snapshot_id(&self) -> String {
        self.state_id()
    }
    fn save_function_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.save_state()
    }
    fn save_wrapped_state(&self) -> Result<Vec<u8>, DeviceError> {
        Ok(Vec::new())
    }
    fn restore_function_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.restore_state(state)
    }
    fn restore_wrapped_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        if state.is_empty() {
            Ok(())
        } else {
            Err(DeviceError::State("unexpected tg3 wrapped state".into()))
        }
    }
}
