//! The type C PHY of the Apple M1 for mainline's drivers (phase asahi,
//! Z14's F3, card #1529): the blocks of `apple,t8103-atcphy` that card Z13
//! left out (`core`, `lpdptx`, `axi2af`), the pipe handler with its lock
//! handshake, and the eFuse words that m1n1 reads for the PHY's fuses.
//! Card Z13 made the `usb2phy` and `pipehandler` blocks plain register
//! files for m1n1; Linux's `phy-apple-atc` (mainline `drivers/phy/apple/
//! atc.c`) waits on a few bits of these blocks as it powers the PHY on and
//! switches the DWC3's PIPE interface, and that is what this file adds.
//!
//! Sources: W4, Linux's `drivers/phy/apple/atc.c` (the register offsets
//! and bits below, the order of the power-on, the lock request and its
//! acknowledgement, the BIST status it polls), `drivers/soc/apple/
//! tunable.c` (a tunable is triples of offset, mask and value) and the
//! nodes `phy@383000000` and `phy@503000000` of `t8103.dtsi` (the five
//! blocks and their sizes); W2, m1n1 v1.9.9 `src/kboot_atc.c` (the eFuse
//! words of the T8103's two ports). Read for facts, nothing copied.
//!
//! What the model does (each with its mark, S1):
//!
//! - **`core`** (0x4c000 bytes) keeps what is written. `ATCPHY_POWER_STAT`
//!   reads the two sleep bits of `ATCPHY_POWER_CTRL`: the PHY leaves and
//!   enters each power state at once (E, the driver's power-on and
//!   power-off). `ACIOPHY_TOP_PHY_STAT` reads lane 0's status bit 0 set
//!   and its bit 23 clear, so the BIST sequence of host mode finds the
//!   lane ready (E). The AUSPLL command override acknowledges a request at
//!   once, the common block's command-ready bit is set and the
//!   DisplayPort clock reads locked (D: the DisplayPort path, which no
//!   guest of this card takes).
//! - **`pipehandler`** keeps what is written, and its lock acknowledgement
//!   follows its lock request (E). The mux and the overrides change
//!   nothing else: the xHCI core of Z14 needs no PIPE interface.
//! - **`lpdptx`** and **`axi2af`** keep what is written (E for `axi2af`,
//!   where the driver applies its tunable; D for `lpdptx`, the
//!   DisplayPort AUX block).
//! - **The eFuse words** read 0 (D): no open text gives an M1's fuses, and
//!   a fuse of 0 is a valid calibration code for the driver.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::apple::regfile::RegisterFile;
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The sizes of the blocks in the Linux tree (W4).
pub const CORE_SIZE: u64 = 0x4_c000;
pub const LPDPTX_SIZE: u64 = 0x8000;
pub const AXI2AF_SIZE: u64 = 0x4000;
pub const PIPEHANDLER_SIZE: u64 = 0x4000;
pub const USB2PHY_SIZE: u64 = 0x4000;

/// The registers of `core` that the model derives (W4).
pub const AUSPLL_APB_CMD_OVERRIDE: u64 = 0x2000;
pub const AUSPLL_APB_CMD_OVERRIDE_REQ: u32 = 1 << 0;
pub const AUSPLL_APB_CMD_OVERRIDE_ACK: u32 = 1 << 1;
pub const ACIOPHY_CMN_SHM_STS_REG0: u64 = 0x0a74;
pub const ACIOPHY_CMN_SHM_STS_REG0_CMD_READY: u32 = 1 << 0;
pub const ACIOPHY_TOP_PHY_STAT: u64 = 0x9c;
pub const ACIOPHY_TOP_PHY_STAT_LN0_UNK0: u32 = 1 << 0;
pub const ACIOPHY_TOP_PHY_STAT_LN0_UNK23: u32 = 1 << 23;
pub const ACIOPHY_DP_PCLK_STAT: u64 = 0x7044;
pub const ACIOPHY_AUSPLL_LOCK: u32 = 1 << 3;
pub const ATCPHY_POWER_CTRL: u64 = 0x2_0000;
pub const ATCPHY_POWER_STAT: u64 = 0x2_0004;
pub const ATCPHY_POWER_SLEEP_SMALL: u32 = 1 << 0;
pub const ATCPHY_POWER_SLEEP_BIG: u32 = 1 << 1;
const ATCPHY_POWER_SLEEP: u32 = ATCPHY_POWER_SLEEP_SMALL | ATCPHY_POWER_SLEEP_BIG;

/// The registers of `pipehandler` that the model derives (W4).
pub const PIPEHANDLER_LOCK_REQ: u64 = 0x10;
pub const PIPEHANDLER_LOCK_ACK: u64 = 0x14;
pub const PIPEHANDLER_LOCK_EN: u32 = 1 << 0;
/// The mux of the DWC3's PIPE interface (W4, and W2 `src/usb.c`): the PHY
/// that its data comes from in bits 2:0 and the PHY that clocks it in bits
/// 5:3. The value is the dummy PHY for both, which m1n1 writes before a
/// stage 2 and Linux's driver at its probe: no USB3, USB2 alone.
pub const PIPEHANDLER_MUX_CTRL: u64 = 0x0c;
pub const PIPEHANDLER_MUX_CTRL_DUMMY: u32 = 2 | 4 << 3;

/// The eFuse words of the T8103 that m1n1 reads for the PHYs of both
/// ports, `0x2_3d2b_c430` to `0x2_3d2b_c43f` (W2), in a block of their own.
pub const EFUSE: u64 = 0x2_3d2b_c000;
pub const EFUSE_SIZE: u64 = 0x4000;

fn read32(file: &RegisterFile, offset: u64) -> u32 {
    file.read_u64(offset) as u32
}

fn write32(file: &mut RegisterFile, offset: u64, value: u32) {
    let high = file.read_u64(offset) & !0xffff_ffff;
    file.write_u64(offset, high | value as u64);
}

/// The `core` block of one type C PHY.
pub struct AtcCore {
    file: RegisterFile,
}

impl AtcCore {
    pub fn named(id: impl Into<String>) -> Self {
        let mut core = Self {
            file: RegisterFile::named(CORE_SIZE, id),
        };
        core.derive();
        core
    }

    /// The registers that follow others or read a fixed status.
    fn derive(&mut self) {
        let file = &mut self.file;
        let power = read32(file, ATCPHY_POWER_CTRL) & ATCPHY_POWER_SLEEP;
        let stat = read32(file, ATCPHY_POWER_STAT) & !ATCPHY_POWER_SLEEP;
        write32(file, ATCPHY_POWER_STAT, stat | power);
        let phy = read32(file, ACIOPHY_TOP_PHY_STAT) & !ACIOPHY_TOP_PHY_STAT_LN0_UNK23;
        write32(
            file,
            ACIOPHY_TOP_PHY_STAT,
            phy | ACIOPHY_TOP_PHY_STAT_LN0_UNK0,
        );
        let apb = read32(file, AUSPLL_APB_CMD_OVERRIDE) & !AUSPLL_APB_CMD_OVERRIDE_ACK;
        let ack = if apb & AUSPLL_APB_CMD_OVERRIDE_REQ != 0 {
            AUSPLL_APB_CMD_OVERRIDE_ACK
        } else {
            0
        };
        write32(file, AUSPLL_APB_CMD_OVERRIDE, apb | ack);
        let ready = read32(file, ACIOPHY_CMN_SHM_STS_REG0);
        write32(
            file,
            ACIOPHY_CMN_SHM_STS_REG0,
            ready | ACIOPHY_CMN_SHM_STS_REG0_CMD_READY,
        );
        let lock = read32(file, ACIOPHY_DP_PCLK_STAT);
        write32(file, ACIOPHY_DP_PCLK_STAT, lock | ACIOPHY_AUSPLL_LOCK);
    }

    /// The 32-bit register at `offset`, for the machine and its tests.
    pub fn read32(&self, offset: u64) -> u32 {
        read32(&self.file, offset)
    }
}

impl BusDevice for AtcCore {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.file.read(offset, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.file.write(offset, data);
        self.derive();
    }
}

impl Resettable for AtcCore {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.file.reset()?;
        self.derive();
        Ok(())
    }
}

impl Snapshot for AtcCore {
    fn state_id(&self) -> String {
        self.file.state_id()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.file.save_state()
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.file.restore_state(state)
    }
}

/// The `pipehandler` block of one type C PHY.
pub struct Pipehandler {
    file: RegisterFile,
    /// What the mux control reads when the machine powers on or resets.
    boot_mux: u32,
}

impl Pipehandler {
    /// The block with its mux on no PHY and no clock, for a boot loader
    /// that writes the mux itself (m1n1).
    pub fn named(id: impl Into<String>) -> Self {
        Self {
            file: RegisterFile::named(PIPEHANDLER_SIZE, id),
            boot_mux: 0,
        }
    }

    /// The block as a boot stage hands it to a kernel that does not set
    /// the mux up itself (phase macos-m1, MC7d, stop Y17): the PIPE
    /// interface on the dummy PHY and clocked by it, the state of a port
    /// with no USB3 link (W4: `atc.c` puts the mux there at its probe and
    /// after each USB3 session, and `dwc3-apple.c` says that the DWC3 core
    /// is brought up on it; W2: m1n1 writes it before a stage 2). The
    /// 13.5 kernel of macOS reads the mux control before it starts the
    /// xHCI core and writes nothing to it for a port with no USB3 link;
    /// with no PHY selected its host driver waits 100 ms twice, fails the
    /// power change and leaves the controller in a state that a restart
    /// waits on without end (mark TR for that this state is what iBoot
    /// leaves, E for what the state is).
    pub fn on_dummy_phy(id: impl Into<String>) -> Self {
        let mut block = Self {
            boot_mux: PIPEHANDLER_MUX_CTRL_DUMMY,
            ..Self::named(id)
        };
        block.boot();
        block
    }

    fn boot(&mut self) {
        write32(&mut self.file, PIPEHANDLER_MUX_CTRL, self.boot_mux);
    }

    /// The 32-bit register at `offset`, for the machine and its tests.
    pub fn read32(&self, offset: u64) -> u32 {
        read32(&self.file, offset)
    }
}

impl BusDevice for Pipehandler {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.file.read(offset, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.file.write(offset, data);
        let lock = read32(&self.file, PIPEHANDLER_LOCK_REQ) & PIPEHANDLER_LOCK_EN;
        let ack = read32(&self.file, PIPEHANDLER_LOCK_ACK) & !PIPEHANDLER_LOCK_EN;
        write32(&mut self.file, PIPEHANDLER_LOCK_ACK, ack | lock);
    }
}

impl Resettable for Pipehandler {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.file.reset()?;
        self.boot();
        Ok(())
    }
}

impl Snapshot for Pipehandler {
    fn state_id(&self) -> String {
        self.file.state_id()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.file.save_state()
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.file.restore_state(state)
    }
}

/// The registers of the `usb2phy` block that [`Usb2Phy`] reads (W4,
/// `atc.c`): the run value of `USBCTL`, the resets and the low-power bit
/// of `CTL`, and the VBUS overrides and the host bits of `SIG`.
pub const USB2PHY_USBCTL: u64 = 0x00;
pub const USB2PHY_USBCTL_RUN: u32 = 2;
pub const USB2PHY_CTL: u64 = 0x04;
pub const USB2PHY_CTL_RESET: u32 = 1 << 0;
pub const USB2PHY_CTL_PORT_RESET: u32 = 1 << 1;
pub const USB2PHY_CTL_APB_RESET_N: u32 = 1 << 2;
pub const USB2PHY_CTL_SIDDQ: u32 = 1 << 3;
pub const USB2PHY_SIG: u64 = 0x08;
pub const USB2PHY_SIG_VBUS_FORCE: u32 = 0xf;
pub const USB2PHY_SIG_HOST: u32 = 7 << 12;

/// The `usb2phy` block of one type C PHY (cards Z13 and #2840): a register
/// file, as m1n1 and Linux write it, that also says whether the PHY is in
/// the state that Linux's driver leaves it in for the device role
/// ([`Usb2Phy::powered`]): `atcphy_usb2_power_on` then
/// `atcphy_usb2_set_mode` (W4): no reset, the APB reset released, out of
/// low power, the run value, both VBUS overrides on and the host bits
/// clear. m1n1 v1.9.9 leaves the APB reset asserted (W2, `src/usb.c`).
/// The machine gates a port's USB 2.0 wires on that state only when its
/// description asks for it (`apple_usb2_phy_gate`, MC6q, mark D: whether
/// the Mac needs it is what the visit measures); otherwise the flag is
/// kept and read by nothing.
pub struct Usb2Phy {
    file: RegisterFile,
    powered: Arc<AtomicBool>,
}

impl Usb2Phy {
    pub fn named(id: impl Into<String>) -> Self {
        let phy = Self {
            file: RegisterFile::named(USB2PHY_SIZE, id),
            powered: Arc::new(AtomicBool::new(false)),
        };
        phy.derive();
        phy
    }

    /// The flag of the powered-on state, which the machine hands to the
    /// DWC3's device half of the port.
    pub fn powered(&self) -> Arc<AtomicBool> {
        self.powered.clone()
    }

    fn derive(&self) {
        let usbctl = read32(&self.file, USB2PHY_USBCTL);
        let ctl = read32(&self.file, USB2PHY_CTL);
        let sig = read32(&self.file, USB2PHY_SIG);
        let held = USB2PHY_CTL_RESET | USB2PHY_CTL_PORT_RESET | USB2PHY_CTL_SIDDQ;
        let on = usbctl & 7 == USB2PHY_USBCTL_RUN
            && ctl & held == 0
            && ctl & USB2PHY_CTL_APB_RESET_N != 0
            && sig & USB2PHY_SIG_VBUS_FORCE == USB2PHY_SIG_VBUS_FORCE
            && sig & USB2PHY_SIG_HOST == 0;
        if self.powered.swap(on, Ordering::SeqCst) != on {
            log::info!(
                "{}: the USB 2.0 PHY is {}",
                self.file.state_id(),
                if on {
                    "powered on for the device role"
                } else {
                    "not powered on for the device role"
                }
            );
        }
    }

    /// The 32-bit register at `offset`, for the machine and its tests.
    pub fn read32(&self, offset: u64) -> u32 {
        read32(&self.file, offset)
    }
}

impl BusDevice for Usb2Phy {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.file.read(offset, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.file.write(offset, data);
        self.derive();
    }
}

impl Resettable for Usb2Phy {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.file.reset()?;
        self.derive();
        Ok(())
    }
}

impl Snapshot for Usb2Phy {
    fn state_id(&self) -> String {
        self.file.state_id()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.file.save_state()
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.file.restore_state(state)?;
        self.derive();
        Ok(())
    }
}

/// One entry of a tunable in the ADT's form, which m1n1 copies into the
/// Linux tree (W2, `struct atc_tunable`): the offset in bits 23:0 and the
/// access size in bits, 32, in bits 31:24 of the first word, then the mask
/// and the value, each little-endian.
pub fn adt_tunable(offset: u32, mask: u32, value: u32) -> [u8; 12] {
    let mut entry = [0; 12];
    entry[..4].copy_from_slice(&((offset & 0xff_ffff) | 32 << 24).to_le_bytes());
    entry[4..8].copy_from_slice(&mask.to_le_bytes());
    entry[8..].copy_from_slice(&value.to_le_bytes());
    entry
}

/// The tunables of the ADT's `atc-phy<n>` nodes that m1n1 v1.9.9 requires
/// of a T8103 (W2, `atc_tunables`), with the Linux property that each one
/// goes into.
pub const ADT_TUNABLES: &[(&str, &str)] = &[
    ("tunable_ATC0AXI2AF", "apple,tunable-axi2af"),
    ("tunable_ATC_FABRIC", "apple,tunable-common-b"),
    ("tunable_USB_ACIOPHY_TOP", "apple,tunable-common-b"),
    ("tunable_AUS_CMN_SHM", "apple,tunable-common-b"),
    ("tunable_AUS_CMN_TOP", "apple,tunable-common-b"),
    ("tunable_AUSPLL_CORE", "apple,tunable-common-b"),
    ("tunable_AUSPLL_TOP", "apple,tunable-common-b"),
    ("tunable_CIO3PLL_CORE", "apple,tunable-common-b"),
    ("tunable_CIO3PLL_TOP", "apple,tunable-common-b"),
    ("tunable_DP_LN0_AUSPMA_TX_TOP", "apple,tunable-lane0-dp"),
    ("tunable_DP_LN1_AUSPMA_TX_TOP", "apple,tunable-lane1-dp"),
    ("tunable_USB_LN0_AUSPMA_TX_TOP", "apple,tunable-lane0-usb"),
    ("tunable_USB_LN0_AUSPMA_RX_TOP", "apple,tunable-lane0-usb"),
    ("tunable_USB_LN0_AUSPMA_RX_SHM", "apple,tunable-lane0-usb"),
    ("tunable_USB_LN0_AUSPMA_RX_EQ", "apple,tunable-lane0-usb"),
    ("tunable_USB_LN1_AUSPMA_TX_TOP", "apple,tunable-lane1-usb"),
    ("tunable_USB_LN1_AUSPMA_RX_TOP", "apple,tunable-lane1-usb"),
    ("tunable_USB_LN1_AUSPMA_RX_SHM", "apple,tunable-lane1-usb"),
    ("tunable_USB_LN1_AUSPMA_RX_EQ", "apple,tunable-lane1-usb"),
    ("tunable_CIO_LN0_AUSPMA_TX_TOP", "apple,tunable-lane0-cio"),
    ("tunable_CIO_LN0_AUSPMA_RX_TOP", "apple,tunable-lane0-cio"),
    ("tunable_CIO_LN0_AUSPMA_RX_SHM", "apple,tunable-lane0-cio"),
    ("tunable_CIO_LN0_AUSPMA_RX_EQ", "apple,tunable-lane0-cio"),
    ("tunable_CIO_LN1_AUSPMA_TX_TOP", "apple,tunable-lane1-cio"),
    ("tunable_CIO_LN1_AUSPMA_RX_TOP", "apple,tunable-lane1-cio"),
    ("tunable_CIO_LN1_AUSPMA_RX_SHM", "apple,tunable-lane1-cio"),
    ("tunable_CIO_LN1_AUSPMA_RX_EQ", "apple,tunable-lane1-cio"),
];

/// The value of each tunable of [`ADT_TUNABLES`] in the machine's ADT
/// (vmlab-hv): one entry at the block's first word with an empty mask,
/// which the driver reads and leaves as it is. An emulated PHY has no
/// analogue part to calibrate, and no open text gives an M1's values;
/// the entry is there because m1n1 copies a table only into a Linux
/// property that it creates by appending, and Linux's driver refuses the
/// PHY when a property is missing, an empty table included.
pub fn adt_tunable_value() -> Vec<u8> {
    adt_tunable(0, 0, 0).to_vec()
}

#[cfg(test)]
mod tests;
