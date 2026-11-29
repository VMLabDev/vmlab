//! The PCIe host of the BCM2711 (phase raspi, card RC5, RG3): a front end
//! of the machine's [`PciRoot`]. It is not an ECAM. The root port's own
//! configuration space is the first 4 KiB of the register block; a
//! function behind it is reached through an index register (`0x9000`)
//! that selects bus, device and function, and a 4 KiB data window
//! (`0x8000`) onto its configuration space. The link is up when the
//! bridge reset and PERST# are both released. One outbound window maps a
//! range of the CPU's addresses onto PCI memory addresses, and the host
//! has its own MSI controller of 32 vectors, which raises one SPI.
//!
//! The root port is modelled here; the bus behind it is the [`PciRoot`],
//! whose bus 0 is the root port's secondary bus. The PCI addresses of
//! inbound DMA equal the CPU's: the `dma-ranges` of the base tree of the
//! Pi 4B map PCI 0 onto CPU 0 (a window that is not, which the firmware
//! writes for more than 3 GiB of RAM, is logged, and is RC3's).
//!
//! Sources read: RS5, from memory: FreeBSD's `bcm2838_pci.c` (the
//! register offsets of the index, the data window, the bridge state and
//! reset, the windows and the MSI controller) and EDK2's
//! `Platform/RaspberryPi` PCIe notes. RS3: the node `pcie@7d500000` of
//! `bcm2711-rpi-4-b.dtb` (its `ranges`, `dma-ranges`, interrupts and
//! `brcm,enable-ssc`). RS4: the PCI Express base specification's type 1
//! header and capability layout. The log of a real Pi 4B (operator PQ5)
//! for what the kernel prints. No QEMU source (QEMU has no such host) and
//! no Linux source was read.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::{BusDevice, DeviceError, IrqLine, MsiMessage, MsiSink, Snapshot};

use crate::pci::PciRoot;

/// The size of the register block (the `reg` of the tree).
pub const SIZE: u64 = 0x9310;

/// The registers of the block, as offsets.
pub mod reg {
    /// The root port's configuration space: the first 4 KiB.
    pub const CONFIG_END: usize = 0x1000;
    /// Where the PCI Express capability of the root port starts.
    pub const PCIE_CAP: usize = 0xac;
    /// The power management capability, ahead of it.
    pub const PM_CAP: usize = 0x48;
    /// The class code that the root port reports, written by the driver.
    pub const ID_VAL3: usize = 0x043c;
    /// What the link capabilities of the PCIe capability read.
    pub const LINK_CAPABILITY: usize = 0x04dc;
    /// The MDIO port of the SerDes: the address packet, write data, read
    /// data.
    pub const MDIO_ADDR: usize = 0x1100;
    pub const MDIO_WR_DATA: usize = 0x1104;
    pub const MDIO_RD_DATA: usize = 0x1108;
    pub const MISC_CTRL: usize = 0x4008;
    /// The outbound window: its PCI address, and its CPU base and limit
    /// in MiB (the low 12 bits of each in `WIN0_BASE_LIMIT`, the upper
    /// bits in `WIN0_BASE_HI` and `WIN0_LIMIT_HI`).
    pub const WIN0_LO: usize = 0x400c;
    pub const WIN0_HI: usize = 0x4010;
    pub const WIN0_BASE_LIMIT: usize = 0x4070;
    pub const WIN0_BASE_HI: usize = 0x4080;
    pub const WIN0_LIMIT_HI: usize = 0x4084;
    /// The inbound window of RC BAR2: its PCI address and size.
    pub const RC_BAR2_LO: usize = 0x4034;
    pub const RC_BAR2_HI: usize = 0x4038;
    /// Where an MSI is written (bit 0 enables it), and the match of its
    /// data: the mask in the upper half, the value in the lower.
    pub const MSI_BAR_LO: usize = 0x4044;
    pub const MSI_BAR_HI: usize = 0x4048;
    pub const MSI_DATA_CONFIG: usize = 0x404c;
    pub const MSI_EOI: usize = 0x4060;
    /// The state of the port: bit 7 the root complex mode, bit 5 the data
    /// link active, bit 4 the physical link up.
    pub const STATUS: usize = 0x4068;
    pub const HW_REV: usize = 0x406c;
    /// The MSI controller: status, set, clear, mask status, mask set,
    /// mask clear.
    pub const MSI_STATUS: usize = 0x4500;
    pub const MSI_SET: usize = 0x4504;
    pub const MSI_CLEAR: usize = 0x4508;
    pub const MSI_MASK_STATUS: usize = 0x450c;
    pub const MSI_MASK_SET: usize = 0x4510;
    pub const MSI_MASK_CLEAR: usize = 0x4514;
    /// The data window onto the selected function's configuration space.
    pub const EXT_CFG_DATA: usize = 0x8000;
    /// Bus in bits 27:20, device in 19:15, function in 14:12.
    pub const EXT_CFG_INDEX: usize = 0x9000;
    /// Bit 1 holds the bridge in reset, bit 0 asserts PERST#.
    pub const SW_INIT: usize = 0x9210;
}

/// The root port's IDs: Broadcom's 2711.
pub const ROOT_PORT_ID: u32 = 0x2711_14e4;
/// The revision of the controller (hardware revision 3.4: its MSI
/// controller is the one at `0x4500`).
pub const HW_REVISION: u32 = 0x0304;
/// The root complex mode, the data link active and the physical link up.
const STATUS_RC: u32 = 1 << 7;
const STATUS_LINK: u32 = (1 << 5) | (1 << 4);
/// The link status of the PCIe capability with the link up: 5.0 GT/s,
/// x1, the slot clock and the data link layer active.
const LINK_STATUS_UP: u32 = 0x3012;
/// The link capabilities after a reset: 5.0 GT/s, x1, L0s and L1, and the
/// reporting of the data link layer's state.
const LINK_CAPABILITY_RESET: u32 = 0x0010_0c12;
/// The SSC and PLL lock bits of the SerDes' SSC status (block 0x1100,
/// register 1).
const SSC_LOCKED: u32 = 0x0c00;
const MDIO_BLOCK_SELECT: u32 = 0x1f;
const MDIO_SSC_BLOCK: u32 = 0x1100;
const MDIO_SSC_STATUS: u32 = 1;
/// The bit of an MDIO data register that says the access is done.
const MDIO_DONE: u32 = 1 << 31;

/// The MSI controller of the host. It is apart from the register block,
/// so that a function that signals an MSI while the CPU holds the block
/// takes no lock of the block.
pub struct Msi {
    state: Mutex<MsiState>,
    line: Arc<dyn IrqLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct MsiState {
    /// Where an MSI is written, bit 0 the enable.
    bar: u64,
    data_config: u32,
    status: u32,
    mask: u32,
}

impl MsiState {
    const RESET: Self = Self {
        bar: 0,
        data_config: 0,
        status: 0,
        // Every vector masked.
        mask: u32::MAX,
    };
}

impl Msi {
    pub fn new(line: Arc<dyn IrqLine>) -> Self {
        Self {
            state: Mutex::new(MsiState::RESET),
            line,
        }
    }

    fn update(&self, state: &MsiState) {
        self.line.set_level(state.status & !state.mask != 0);
    }

    fn change(&self, change: impl FnOnce(&mut MsiState)) {
        let mut state = self.state.lock();
        change(&mut state);
        self.update(&state);
    }

    fn reset(&self) {
        self.change(|state| *state = MsiState::RESET);
    }

    /// The vectors raised and not cleared.
    pub fn status(&self) -> u32 {
        self.state.lock().status
    }
}

impl MsiSink for Msi {
    /// A write of a function to the MSI address: the low 5 bits of its
    /// data name the vector when the rest matches the data config. Any
    /// other write is not an MSI of this host, and is dropped.
    fn signal(&self, msg: MsiMessage) {
        let mut state = self.state.lock();
        let mask = state.data_config >> 16;
        let matches = state.bar & 1 != 0
            && msg.address == state.bar & !3
            && (msg.data & mask) == (state.data_config & mask);
        if !matches {
            log::debug!(
                "raspi pcie: dropped a write of {:#x} to {:#x}, which is no MSI of the host",
                msg.data,
                msg.address
            );
            return;
        }
        state.status |= 1 << (msg.data & 0x1f);
        self.update(&state);
    }
}

/// The outbound window as the registers say: CPU base and limit, and the
/// PCI address of the base.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outbound {
    pub cpu_base: u64,
    pub cpu_limit: u64,
    pub pci_base: u64,
}

impl Outbound {
    /// The PCI address of `cpu`, when the window covers it.
    pub fn translate(&self, cpu: u64) -> Option<u64> {
        (self.cpu_limit > self.cpu_base && (self.cpu_base..=self.cpu_limit).contains(&cpu))
            .then(|| cpu - self.cpu_base + self.pci_base)
    }
}

/// The register block of the host.
pub struct Bcm2711Pcie {
    root: Arc<Mutex<PciRoot>>,
    msi: Arc<Msi>,
    outbound: Arc<Mutex<Outbound>>,
    regs: Vec<u32>,
    /// The SerDes registers behind MDIO, by block and register.
    mdio: BTreeMap<(u32, u32), u32>,
    mdio_block: u32,
    /// Whether an inbound window that is not the identity was logged.
    inbound_logged: bool,
}

impl Bcm2711Pcie {
    pub fn new(root: Arc<Mutex<PciRoot>>, msi: Arc<Msi>, outbound: Arc<Mutex<Outbound>>) -> Self {
        let mut this = Self {
            root,
            msi,
            outbound,
            regs: vec![0; SIZE as usize / 4],
            mdio: BTreeMap::new(),
            mdio_block: 0,
            inbound_logged: false,
        };
        this.reset();
        this
    }

    /// The state after a reset of the machine: the bridge in reset,
    /// PERST# asserted, no window, every MSI masked.
    pub fn reset(&mut self) {
        self.regs.fill(0);
        self.set(reg::SW_INIT, 0x3);
        // The bus numbers that the root port has before the kernel looks:
        // bus 1 behind bus 0, as a real Pi 4B's log reads them.
        self.set(0x18, 0x0001_0100);
        self.set(reg::LINK_CAPABILITY, LINK_CAPABILITY_RESET);
        // A root port's class code until the driver writes its own.
        self.set(reg::ID_VAL3, 0x06_0400);
        // The power management capability: D0 and D3hot, PME# from both.
        self.set(reg::PM_CAP, 0x4803_0001 | ((reg::PCIE_CAP as u32) << 8));
        self.mdio.clear();
        self.mdio_block = 0;
        self.inbound_logged = false;
        *self.outbound.lock() = Outbound::default();
        self.msi.reset();
    }

    fn get(&self, offset: usize) -> u32 {
        self.regs[offset / 4]
    }

    fn set(&mut self, offset: usize, value: u32) {
        self.regs[offset / 4] = value;
    }

    /// Whether the link is up: the bridge out of reset and PERST#
    /// released.
    pub fn link_up(&self) -> bool {
        self.get(reg::SW_INIT) & 0x3 == 0
    }

    /// The bus number behind the root port.
    fn secondary_bus(&self) -> u8 {
        (self.get(0x18) >> 8) as u8
    }

    /// The function that the index register selects, as an address of
    /// the root's bus 0, when the link is up and its bus is the root
    /// port's secondary bus.
    fn selected(&self) -> Option<(u8, u8)> {
        let index = self.get(reg::EXT_CFG_INDEX);
        let bus = (index >> 20) as u8;
        (self.link_up() && bus != 0 && bus == self.secondary_bus())
            .then_some((((index >> 15) & 0x1f) as u8, ((index >> 12) & 7) as u8))
    }

    /// A dword of the root port's configuration space.
    fn root_config(&self, offset: usize) -> u32 {
        let pcie = reg::PCIE_CAP;
        match offset {
            0x00 => ROOT_PORT_ID,
            // Status: a capability list. Command as written.
            0x04 => (self.get(0x04) & 0xffff) | 0x0010_0000,
            0x08 => (self.get(reg::ID_VAL3) << 8) | 0x20,
            // Type 1 header, the cache line size and timer as written.
            0x0c => 0x0001_0000 | (self.get(0x0c) & 0xffff),
            // No BAR, no I/O window, no prefetchable window, no ROM.
            0x10 | 0x14 | 0x24..=0x30 | 0x38 => 0,
            0x1c => 0,
            0x34 => reg::PM_CAP as u32,
            // No interrupt pin.
            0x3c => self.get(0x3c) & 0xffff_00ff,
            o if o == pcie => 0x0042_0010,
            // Device capabilities: a payload of 256 bytes, role-based
            // error reporting.
            o if o == pcie + 0x04 => 0x0000_8001,
            o if o == pcie + 0x0c => self.get(reg::LINK_CAPABILITY),
            o if o == pcie + 0x10 => {
                (self.get(offset) & 0xffff)
                    | if self.link_up() {
                        LINK_STATUS_UP << 16
                    } else {
                        0
                    }
            }
            // Link capabilities 2: 2.5 and 5.0 GT/s.
            o if o == pcie + 0x2c => 0x6,
            _ => self.get(offset),
        }
    }

    /// The bits of a root port configuration dword that a write keeps.
    fn root_config_writable(offset: usize) -> u32 {
        let pcie = reg::PCIE_CAP;
        match offset {
            0x04 => 0x0000_0547,
            0x0c => 0x0000_ffff,
            // The bus numbers and the secondary latency timer.
            0x18 => 0xffff_ffff,
            // The memory window.
            0x20 => 0xfff0_fff0,
            0x3c => 0xffff_00ff,
            o if o == reg::PM_CAP + 4 => 0x0000_8103,
            o if o == pcie + 0x08 || o == pcie + 0x10 => 0x0000_ffff,
            o if o == pcie + 0x18 || o == pcie + 0x1c || o == pcie + 0x28 => 0x0000_ffff,
            o if o == pcie + 0x30 => 0x0000_ffff,
            0x00..=0x3f => 0,
            o if o == reg::PM_CAP || (pcie..pcie + 0x3c).contains(&o) => 0,
            _ => u32::MAX,
        }
    }

    /// Read the dword at `offset` of the block.
    fn read_dword(&mut self, offset: usize) -> u32 {
        match offset {
            o if o < reg::CONFIG_END => self.root_config(o),
            reg::MDIO_WR_DATA => self.get(offset) & !MDIO_DONE,
            reg::MDIO_RD_DATA => self.get(offset) | MDIO_DONE,
            reg::STATUS => STATUS_RC | if self.link_up() { STATUS_LINK } else { 0 },
            reg::HW_REV => HW_REVISION,
            reg::MSI_BAR_LO => self.msi.state.lock().bar as u32,
            reg::MSI_BAR_HI => (self.msi.state.lock().bar >> 32) as u32,
            reg::MSI_DATA_CONFIG => self.msi.state.lock().data_config,
            reg::MSI_STATUS => self.msi.state.lock().status,
            reg::MSI_MASK_STATUS => self.msi.state.lock().mask,
            reg::MSI_SET | reg::MSI_CLEAR | reg::MSI_MASK_SET | reg::MSI_MASK_CLEAR => 0,
            o if (reg::EXT_CFG_DATA..reg::EXT_CFG_DATA + 0x1000).contains(&o) => {
                match self.selected() {
                    Some((slot, function)) => {
                        self.root
                            .lock()
                            .config_read(0, slot, function, (o - reg::EXT_CFG_DATA) / 4)
                    }
                    None => u32::MAX,
                }
            }
            _ => self.get(offset),
        }
    }

    /// Write `value` to the dword at `offset`, the bits of `mask` only.
    fn write_dword(&mut self, offset: usize, value: u32, mask: u32) {
        let merged = |old: u32| (old & !mask) | (value & mask);
        match offset {
            o if o < reg::CONFIG_END => {
                let keep = Self::root_config_writable(o);
                let old = self.get(o);
                self.set(o, (old & !(keep & mask)) | (value & keep & mask));
            }
            reg::MDIO_ADDR => self.set(offset, merged(self.get(offset))),
            reg::MDIO_WR_DATA => {
                let data = merged(self.get(offset));
                self.set(offset, data);
                if data & MDIO_DONE != 0 {
                    self.mdio_write(data & 0xffff);
                }
            }
            reg::MDIO_RD_DATA | reg::STATUS | reg::HW_REV => {}
            reg::MSI_BAR_LO => self.msi.change(|state| {
                state.bar = (state.bar & !0xffff_ffff) | u64::from(merged(state.bar as u32));
            }),
            reg::MSI_BAR_HI => self.msi.change(|state| {
                state.bar =
                    (state.bar & 0xffff_ffff) | (u64::from(merged((state.bar >> 32) as u32)) << 32);
            }),
            reg::MSI_DATA_CONFIG => self.msi.change(|state| {
                state.data_config = merged(state.data_config);
            }),
            // The end of an interrupt: a vector still raised and unmasked
            // raises the line again, as the level does.
            reg::MSI_EOI => self.msi.change(|_| {}),
            reg::MSI_STATUS | reg::MSI_MASK_STATUS => {}
            reg::MSI_SET => self.msi.change(|state| state.status |= value & mask),
            reg::MSI_CLEAR => self.msi.change(|state| state.status &= !(value & mask)),
            reg::MSI_MASK_SET => self.msi.change(|state| state.mask |= value & mask),
            reg::MSI_MASK_CLEAR => self.msi.change(|state| state.mask &= !(value & mask)),
            o if (reg::EXT_CFG_DATA..reg::EXT_CFG_DATA + 0x1000).contains(&o) => {
                if let Some((slot, function)) = self.selected() {
                    let bytes = value.to_le_bytes();
                    let mut root = self.root.lock();
                    // The bytes of the mask, as one write each run.
                    let mut index = 0;
                    while index < 4 {
                        if mask >> (index * 8) & 0xff == 0 {
                            index += 1;
                            continue;
                        }
                        let start = index;
                        while index < 4 && mask >> (index * 8) & 0xff != 0 {
                            index += 1;
                        }
                        root.config_write(
                            0,
                            slot,
                            function,
                            o - reg::EXT_CFG_DATA + start,
                            &bytes[start..index],
                        );
                    }
                }
            }
            _ => {
                self.set(offset, merged(self.get(offset)));
                match offset {
                    reg::WIN0_LO
                    | reg::WIN0_HI
                    | reg::WIN0_BASE_LIMIT
                    | reg::WIN0_BASE_HI
                    | reg::WIN0_LIMIT_HI => *self.outbound.lock() = self.outbound_window(),
                    reg::RC_BAR2_LO | reg::RC_BAR2_HI => self.check_inbound(),
                    _ => {}
                }
            }
        }
    }

    /// The outbound window that the registers describe.
    pub fn outbound_window(&self) -> Outbound {
        let base_limit = self.get(reg::WIN0_BASE_LIMIT);
        let base_mb = u64::from((base_limit & 0xfff0) >> 4)
            | (u64::from(self.get(reg::WIN0_BASE_HI) & 0xff) << 12);
        let limit_mb =
            u64::from(base_limit >> 20) | (u64::from(self.get(reg::WIN0_LIMIT_HI) & 0xff) << 12);
        Outbound {
            cpu_base: base_mb << 20,
            cpu_limit: (limit_mb << 20) | 0xf_ffff,
            pci_base: u64::from(self.get(reg::WIN0_LO)) | (u64::from(self.get(reg::WIN0_HI)) << 32),
        }
    }

    /// The inbound window: the functions' DMA reaches guest RAM at the
    /// PCI address itself, so a window at another PCI address is logged.
    fn check_inbound(&mut self) {
        let pci = u64::from(self.get(reg::RC_BAR2_LO) & !0x1f)
            | (u64::from(self.get(reg::RC_BAR2_HI)) << 32);
        if pci != 0 && !self.inbound_logged {
            self.inbound_logged = true;
            log::warn!(
                "raspi pcie: the inbound window puts RAM at PCI address {pci:#x}; the DMA of the \
                 functions behind the host reaches RAM at PCI address 0"
            );
        }
    }

    /// A write through MDIO: the block select, else a register of the
    /// selected block.
    fn mdio_write(&mut self, data: u32) {
        let packet = self.get(reg::MDIO_ADDR);
        let register = packet & 0xffff;
        if register == MDIO_BLOCK_SELECT {
            self.mdio_block = data;
        }
        self.mdio.insert((self.mdio_block, register), data);
    }

    /// The address packet was written: a read command loads the read
    /// data register.
    fn mdio_address(&mut self) {
        let packet = self.get(reg::MDIO_ADDR);
        if (packet >> 20) & 0xfff != 1 {
            return;
        }
        let register = packet & 0xffff;
        let mut value = if register == MDIO_BLOCK_SELECT {
            self.mdio_block
        } else {
            self.mdio
                .get(&(self.mdio_block, register))
                .copied()
                .unwrap_or(0)
        };
        if self.mdio_block == MDIO_SSC_BLOCK && register == MDIO_SSC_STATUS {
            value |= SSC_LOCKED;
        }
        self.set(reg::MDIO_RD_DATA, value & 0xffff);
    }
}

/// The host in a snapshot (RG7, card RC7): its registers, the SerDes
/// behind MDIO and the MSI controller. The outbound window follows from
/// the registers. The functions behind it are sections of their own.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    regs: Vec<u32>,
    mdio: Vec<((u32, u32), u32)>,
    mdio_block: u32,
    inbound_logged: bool,
    msi: MsiState,
}

const MAGIC: &[u8] = b"RPIPCI01";

impl Snapshot for Bcm2711Pcie {
    fn state_id(&self) -> String {
        "raspi/pcie".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let saved = Saved {
            regs: self.regs.clone(),
            mdio: self
                .mdio
                .iter()
                .map(|(key, value)| (*key, *value))
                .collect(),
            mdio_block: self.mdio_block,
            inbound_logged: self.inbound_logged,
            msi: *self.msi.state.lock(),
        };
        let mut bytes = MAGIC.to_vec();
        serde_json::to_writer(&mut bytes, &saved).map_err(|e| DeviceError::State(e.to_string()))?;
        Ok(bytes)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |why: &str| DeviceError::State(format!("raspi/pcie: {why}"));
        if bytes.len() > 1 << 20 {
            return Err(invalid("the state is too large"));
        }
        let body = bytes
            .strip_prefix(MAGIC)
            .ok_or_else(|| invalid("another device or version"))?;
        let saved: Saved = serde_json::from_slice(body).map_err(|e| invalid(&e.to_string()))?;
        if saved.regs.len() != self.regs.len() {
            return Err(invalid("the state has another register block"));
        }
        if saved.mdio.len() > 1024 {
            return Err(invalid(
                "the state has more SerDes registers than a guest writes",
            ));
        }
        self.regs = saved.regs;
        self.mdio = saved.mdio.into_iter().collect();
        self.mdio_block = saved.mdio_block;
        self.inbound_logged = saved.inbound_logged;
        *self.outbound.lock() = self.outbound_window();
        self.msi.change(|state| *state = saved.msi);
        Ok(())
    }
}

impl BusDevice for Bcm2711Pcie {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let offset = offset as usize;
        let aligned = offset & !3;
        let within = offset - aligned;
        if within + data.len() > 4 {
            data.fill(0xff);
            return;
        }
        let value = self.read_dword(aligned).to_le_bytes();
        data.copy_from_slice(&value[within..within + data.len()]);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let offset = offset as usize;
        let aligned = offset & !3;
        let within = offset - aligned;
        if within + data.len() > 4 {
            return;
        }
        let mut bytes = [0u8; 4];
        bytes[within..within + data.len()].copy_from_slice(data);
        let mask = (u64::MAX >> (64 - 8 * data.len() as u32) << (8 * within)) as u32;
        self.write_dword(aligned, u32::from_le_bytes(bytes), mask);
        if aligned == reg::MDIO_ADDR {
            self.mdio_address();
        }
    }
}

/// The CPU's side of the outbound window: an access in it goes to the
/// PCI memory address that the window maps it to.
pub struct Window {
    root: Arc<Mutex<PciRoot>>,
    outbound: Arc<Mutex<Outbound>>,
    /// The CPU address that offset 0 of this device is.
    base: u64,
}

impl Window {
    pub fn new(root: Arc<Mutex<PciRoot>>, outbound: Arc<Mutex<Outbound>>, base: u64) -> Self {
        Self {
            root,
            outbound,
            base,
        }
    }
}

impl BusDevice for Window {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let window = *self.outbound.lock();
        // A read that the window or no BAR takes ends in a master abort.
        match window.translate(self.base + offset) {
            Some(pci) if PciRoot::read_mmio(&self.root, pci, data) => {}
            _ => data.fill(0xff),
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let window = *self.outbound.lock();
        if let Some(pci) = window.translate(self.base + offset) {
            PciRoot::write_mmio(&self.root, pci, data);
        }
    }
}

#[cfg(test)]
mod tests;
