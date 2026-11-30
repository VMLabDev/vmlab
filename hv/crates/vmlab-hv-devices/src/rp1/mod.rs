//! RP1, the I/O controller of the Raspberry Pi 5 (phase raspi, card RC15,
//! `hv/docs/plans/phase-raspi/DESIGN.md` RD4): one PCI Express function,
//! `1de4:0001`, behind the BCM2712's PCIe host. Its peripherals sit in BAR
//! 1 (4 MiB), which the `ranges` of the tree's `rp1` node put at PCI
//! address 0; BAR 0 holds the MSI-X table and its pending bits, BAR 2 the
//! shared SRAM.
//!
//! Each interrupt of a peripheral is one MSI-X vector, its number in the
//! `interrupts` of the tree (6 for the network, 31 and 36 for USB, 0 to 2
//! for the GPIO banks). The `PCIE_APBS` block (BAR 1 offset `0x108000`)
//! holds one `MSIX_CFG` register per interrupt: `ENABLE` lets it signal,
//! and `IACK_EN` makes it a level interrupt that signals once and again
//! only after the driver writes `IACK`, if the line is still high. An edge
//! interrupt signals at each rising edge. The interrupt state is apart
//! from the function, so that a peripheral behind RP1 raises its line
//! without the lock of the function ([`Line`]).
//!
//! Here (RC15): the system information block (the chip ID of a C0 RP1),
//! the `PCIE_APBS` block, and the register files of tier T2 of the clocks
//! and of the GPIO, RIO and pad banks ([`files`]). Every other address of
//! BAR 1, and BAR 2, reads 0 and ignores a write (tier T3); the first
//! access to each page is logged.
//!
//! RC16 adds the peripherals that the machine attaches to BAR 1
//! ([`Rp1::attach`]): the Cadence GEM, the two DWC3 hosts and the PL011
//! `uart0`, at their offsets of [`map`] and on their interrupts of
//! [`irq`]. Their DMA reaches RAM as RP1 does ([`dma_memory`]).
//!
//! Sources read: RS3, the tree `bcm2712-rpi-5-b.dtb` of Raspberry Pi OS
//! 2026-10-06 (the `rp1` node: its `ranges`, its children's `reg` and
//! `interrupts`, `status`); RS7 under Q2, Linux's `drivers/mfd/rp1.c`,
//! `include/dt-bindings/mfd/rp1.h`, `include/linux/rp1_platform.h`,
//! `drivers/clk/clk-rp1.c` and `drivers/pinctrl/pinctrl-rp1.c` of the
//! `rpi-6.12.y` branch, read for which registers the drivers touch and
//! wait on (RU6), not copied; RS4, the PCI Express base specification for
//! the configuration space and the MSI-X capability. The log of a real Pi
//! 5 was not available (Q5): the BAR sizes are those that the kernel's
//! `rp1` driver prints on one, *from memory*.

pub mod files;

use std::collections::BTreeSet;
use std::sync::Arc;

use parking_lot::Mutex;

use crate::bcm2835::{put, take};
use crate::{
    BarInfo, BarKind, BusDevice, DeviceError, IrqLine, MsiMessage, MsiSink, PciDevice, Resettable,
    Snapshot,
};

/// The IDs of RP1: Raspberry Pi Ltd's `1de4`, device 1, revision 2 (C0).
pub const ID: u32 = 0x0001_1de4;
pub const REVISION: u32 = 2;
/// An Ethernet controller, as the real function reports itself.
pub const CLASS: u32 = 0x02_0000;
/// What `SYSINFO_CHIP_ID` reads: a C0 RP1.
pub const CHIP_ID: u32 = 0x2000_1927;
/// `SYSINFO_PLATFORM`: an ASIC, not an FPGA.
pub const PLATFORM_ASIC: u32 = 1 << 1;

/// The BARs: the MSI-X table and its pending bits, the peripherals, and
/// the shared SRAM.
pub const BAR0_SIZE: u64 = 0x4000;
pub const BAR1_SIZE: u64 = 0x40_0000;
pub const BAR2_SIZE: u64 = 0x1_0000;

/// The MSI-X vectors: the table has 64, the interrupts of RP1 are 61
/// (`RP1_INT_END`), each the vector of its number.
pub const VECTORS: usize = 64;
pub const INTERRUPTS: usize = 61;
/// Where in BAR 0 the table and the pending bits are.
pub const MSIX_TABLE: u64 = 0;
pub const MSIX_PBA: u64 = 0x2000;

/// The blocks of BAR 1 that are modelled, as offsets (`rp1.h`).
pub mod map {
    pub const SYSINFO: u64 = 0x0_0000;
    /// The clocks of the default bank, the video bank and the three PLLs:
    /// the `reg` of the tree's `clocks@18000`.
    pub const CLOCKS: u64 = 0x1_8000;
    pub const CLOCKS_SIZE: u64 = 0x1_0040;
    /// The GPIO banks, the RIO banks and the pads, 16 KiB each.
    pub const GPIO: u64 = 0xd_0000;
    pub const GPIO_SIZE: u64 = 0x3_0000;
    pub const PCIE_APBS: u64 = 0x10_8000;
    pub const PCIE_APBS_SIZE: u64 = 0x1000;
    /// The PL011 `uart0`, the agent's port (RF6): `serial@30000`.
    pub const UART0: u64 = 0x3_0000;
    /// The Cadence GEM: `ethernet@100000`.
    pub const ETH: u64 = 0x10_0000;
    /// The two DWC3 hosts: `usb@200000` and `usb@300000`.
    pub const USB0: u64 = 0x20_0000;
    pub const USB1: u64 = 0x30_0000;
}

/// The interrupt of each attached peripheral: its number in the
/// `interrupts` of its node, which is its MSI-X vector (`rp1.h`).
pub mod irq {
    pub const ETH: usize = 6;
    pub const UART0: usize = 25;
    pub const USB0: usize = 31;
    pub const USB1: usize = 36;
}

/// Where RAM is for a bus master of RP1. The `dma-ranges` of the tree's
/// `rp1` node map RP1's addresses `0x10_0000_0000` and up, and also 0 and
/// up, onto PCI `0x10_0000_0000`, which the host's inbound window of the
/// tree's `dma-ranges` maps onto the CPU's 0.
pub const RAM_ON_PCI: u64 = 0x10_0000_0000;

/// Guest memory as a bus master of RP1 reaches it: each region of `mem`
/// where it is, and again at [`RAM_ON_PCI`] above it, the address that
/// Linux gives a peripheral of RP1. The regions share their mappings, and
/// so what a write tells the emulated CPU about its translated code. The
/// windows are those that the tree asks the host for; a guest that
/// programs other inbound windows is not followed (RC16).
pub fn dma_memory(mem: &crate::GuestMemory) -> crate::GuestMemory {
    use vm_memory::{GuestMemoryBackend, GuestMemoryRegion};
    let mut regions = Vec::new();
    for region in mem.iter() {
        let base = region.start_addr().0;
        for at in [base, base + RAM_ON_PCI] {
            regions.push(
                crate::GuestRegion::with_arc(region.get_mmap(), vm_memory::GuestAddress(at))
                    .expect("RAM below 64 GiB stays inside the address space"),
            );
        }
    }
    crate::GuestMemory::from_regions(regions).expect("the views of RAM do not overlap")
}

/// The configuration space of the function, as offsets.
mod cfg {
    pub const PM_CAP: usize = 0x40;
    pub const MSIX_CAP: usize = 0x50;
    pub const PCIE_CAP: usize = 0x70;
}

/// The bits of an `MSIX_CFG` register.
pub const MSIX_CFG_ENABLE: u32 = 1 << 0;
pub const MSIX_CFG_TEST: u32 = 1 << 1;
pub const MSIX_CFG_IACK: u32 = 1 << 2;
pub const MSIX_CFG_IACK_EN: u32 = 1 << 3;
/// `INTSTATL` and `INTSTATH` of the `PCIE_APBS` block: the level of each
/// interrupt line.
const INTSTATL: u64 = 0x108;
const INTSTATH: u64 = 0x10c;

/// The interrupts of RP1 and its MSI-X state.
pub struct Interrupts {
    state: Mutex<IrqState>,
    msi: Arc<dyn MsiSink>,
}

#[derive(Clone)]
struct IrqState {
    /// `MSIX_CFG` of each interrupt; `IACK` is never kept.
    cfg: [u32; VECTORS],
    /// The level of each line.
    levels: u64,
    /// The level interrupts that signalled and wait for their `IACK`.
    awaiting: u64,
    /// The MSI-X table: address low, address high, data, vector control.
    table: [[u32; 4]; VECTORS],
    pending: u64,
    /// MSI-X enable and the function mask of the capability.
    enabled: bool,
    function_mask: bool,
}

impl IrqState {
    fn reset() -> Self {
        let mut table = [[0; 4]; VECTORS];
        for entry in &mut table {
            // Each vector masked.
            entry[3] = 1;
        }
        Self {
            cfg: [0; VECTORS],
            levels: 0,
            awaiting: 0,
            table,
            pending: 0,
            enabled: false,
            function_mask: false,
        }
    }
}

impl Interrupts {
    fn new(msi: Arc<dyn MsiSink>) -> Self {
        Self {
            state: Mutex::new(IrqState::reset()),
            msi,
        }
    }

    /// The line of interrupt `number`, for a peripheral behind RP1.
    pub fn line(self: &Arc<Self>, number: usize) -> Arc<dyn IrqLine> {
        assert!(number < INTERRUPTS, "RP1 has {INTERRUPTS} interrupts");
        Arc::new(Line {
            interrupts: self.clone(),
            number,
        })
    }

    fn set_level(&self, number: usize, high: bool) {
        let mut state = self.state.lock();
        let bit = 1u64 << number;
        let rising = high && state.levels & bit == 0;
        if high {
            state.levels |= bit;
        } else {
            state.levels &= !bit;
        }
        if rising {
            self.assert(&mut state, number);
        }
    }

    /// The line of `number` went high, or what lets it signal changed
    /// while it is high: an enabled edge interrupt signals, a level
    /// interrupt signals unless it waits for its acknowledge.
    fn assert(&self, state: &mut IrqState, number: usize) {
        let cfg = state.cfg[number];
        if cfg & MSIX_CFG_ENABLE == 0 {
            return;
        }
        if cfg & MSIX_CFG_IACK_EN != 0 {
            let bit = 1u64 << number;
            if state.awaiting & bit != 0 {
                return;
            }
            state.awaiting |= bit;
        }
        self.send(state, number);
    }

    /// Send the message of vector `number`, or hold it pending while it
    /// or the function is masked. With MSI-X off nothing is sent: the
    /// function has no other interrupt here.
    fn send(&self, state: &mut IrqState, number: usize) {
        if !state.enabled {
            return;
        }
        let bit = 1u64 << number;
        if state.function_mask || state.table[number][3] & 1 != 0 {
            state.pending |= bit;
            return;
        }
        state.pending &= !bit;
        let entry = state.table[number];
        self.msi.signal(MsiMessage {
            address: u64::from(entry[0]) | u64::from(entry[1]) << 32,
            data: entry[2],
        });
    }

    /// Send what is pending and no longer masked.
    fn flush(&self, state: &mut IrqState) {
        let mut pending = state.pending;
        while pending != 0 {
            let number = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            self.send(state, number);
        }
    }

    fn set_control(&self, enabled: bool, function_mask: bool) {
        let mut state = self.state.lock();
        state.enabled = enabled;
        state.function_mask = function_mask;
        self.flush(&mut state);
    }

    /// A read of the `PCIE_APBS` block.
    fn apbs_read(&self, offset: u64) -> u32 {
        let state = self.state.lock();
        match offset & 0x3ff {
            INTSTATL => state.levels as u32,
            INTSTATH => (state.levels >> 32) as u32,
            register @ 0x8..0x108 => state.cfg[(register as usize - 8) / 4],
            _ => 0,
        }
    }

    /// A write of the `PCIE_APBS` block: through the plain register, its
    /// XOR alias (`+0x400`), its set alias (`+0x800`) or its clear alias
    /// (`+0xc00`).
    fn apbs_write(&self, offset: u64, value: u32) {
        let register = offset & 0x3ff;
        if !(0x8..0x108).contains(&register) {
            return;
        }
        let number = (register as usize - 8) / 4;
        let mut state = self.state.lock();
        let old = state.cfg[number];
        let new = match (offset >> 10) & 3 {
            0 => value,
            1 => old ^ value,
            2 => old | value,
            _ => old & !value,
        };
        state.cfg[number] = new & !MSIX_CFG_IACK;
        let bit = 1u64 << number;
        let high = state.levels & bit != 0;
        if new & MSIX_CFG_IACK != 0 {
            // The acknowledge of a level interrupt: it signals again when
            // its line is still high.
            state.awaiting &= !bit;
            if high {
                self.assert(&mut state, number);
            }
        } else if new & !old & (MSIX_CFG_ENABLE | MSIX_CFG_IACK_EN) != 0 && high {
            self.assert(&mut state, number);
        }
        if new & MSIX_CFG_ENABLE == 0 {
            state.awaiting &= !bit;
        }
    }

    /// A dword of BAR 0: the table, or the pending bits.
    fn msix_read(&self, offset: u64) -> u32 {
        let state = self.state.lock();
        match offset {
            o if o < MSIX_TABLE + 16 * VECTORS as u64 => {
                state.table[(o / 16) as usize][(o % 16 / 4) as usize]
            }
            o if o == MSIX_PBA => state.pending as u32,
            o if o == MSIX_PBA + 4 => (state.pending >> 32) as u32,
            _ => 0,
        }
    }

    fn msix_write(&self, offset: u64, value: u32) {
        if offset >= MSIX_TABLE + 16 * VECTORS as u64 {
            return;
        }
        let mut state = self.state.lock();
        let (entry, word) = ((offset / 16) as usize, (offset % 16 / 4) as usize);
        state.table[entry][word] = if word == 3 { value & 1 } else { value };
        if word == 3 {
            self.flush(&mut state);
        }
    }

    fn reset(&self) {
        *self.state.lock() = IrqState::reset();
    }

    /// The vectors whose message waits for an unmask.
    pub fn pending(&self) -> u64 {
        self.state.lock().pending
    }
}

/// The line of one interrupt of RP1.
struct Line {
    interrupts: Arc<Interrupts>,
    number: usize,
}

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.interrupts.set_level(self.number, high);
    }
}

/// A peripheral in BAR 1: its offset, its size, the device.
type Child = (u64, u64, Arc<Mutex<dyn BusDevice>>);

/// The PCI function of RP1.
pub struct Rp1 {
    config: Vec<u32>,
    interrupts: Arc<Interrupts>,
    clocks: files::Clocks,
    gpio: files::Gpio,
    /// The pages of BAR 1 and BAR 2 that are not modelled and were
    /// accessed: each is logged once.
    absent: BTreeSet<(u8, u64)>,
    /// The peripherals in BAR 1: offset, size, device.
    children: Vec<Child>,
}

impl Rp1 {
    /// RP1 whose MSI-X messages go to `msi`, the host's.
    pub fn new(msi: Arc<dyn MsiSink>) -> Self {
        let mut rp1 = Self {
            config: vec![0; 1024],
            interrupts: Arc::new(Interrupts::new(msi)),
            clocks: files::Clocks::new(),
            gpio: files::Gpio::new(),
            absent: BTreeSet::new(),
            children: Vec::new(),
        };
        rp1.power_on();
        rp1
    }

    /// Put `device` at `offset` of BAR 1, `size` bytes: an access there
    /// reaches it at its own offset. The machine resets it.
    pub fn attach(&mut self, offset: u64, size: u64, device: Arc<Mutex<dyn BusDevice>>) {
        self.children.push((offset, size, device));
    }

    /// The attached peripheral at `offset` of BAR 1, and the offset in it.
    fn child(&self, offset: u64) -> Option<(Arc<Mutex<dyn BusDevice>>, u64)> {
        self.children
            .iter()
            .find(|(base, size, _)| (*base..base + size).contains(&offset))
            .map(|(base, _, device)| (device.clone(), offset - base))
    }

    /// The interrupts, whose lines the peripherals behind RP1 drive.
    pub fn interrupts(&self) -> Arc<Interrupts> {
        self.interrupts.clone()
    }

    fn power_on(&mut self) {
        let config = &mut self.config;
        config.fill(0);
        config[0] = ID;
        // Status: a capability list.
        config[1] = 0x0010_0000;
        config[2] = CLASS << 8 | REVISION;
        config[11] = ID;
        config[13] = cfg::PM_CAP as u32;
        // Interrupt pin A.
        config[15] = 0x0100;
        // Power management, version 3, D0 only.
        config[cfg::PM_CAP / 4] = 0x0003_0001 | (cfg::MSIX_CAP as u32) << 8;
        // MSI-X with 64 vectors, the table and the pending bits in BAR 0.
        config[cfg::MSIX_CAP / 4] =
            0x11 | (cfg::PCIE_CAP as u32) << 8 | ((VECTORS as u32 - 1) << 16);
        config[cfg::MSIX_CAP / 4 + 1] = MSIX_TABLE as u32;
        config[cfg::MSIX_CAP / 4 + 2] = MSIX_PBA as u32;
        // PCI Express, version 2, an endpoint.
        let pcie = cfg::PCIE_CAP / 4;
        config[pcie] = 0x0002_0010;
        // Device capabilities: a payload of 256 bytes, role-based error
        // reporting.
        config[pcie + 1] = 0x0000_8001;
        // Link capabilities: 5.0 GT/s, x4, L0s and L1.
        config[pcie + 3] = 0x0000_0c42;
        // Link status: 5.0 GT/s, x4, the slot's clock.
        config[pcie + 4] = 0x1042 << 16;
        // Link capabilities 2: 2.5 and 5.0 GT/s.
        config[pcie + 11] = 0x6;
        self.interrupts.reset();
    }

    /// The bits of a configuration dword that a write keeps.
    fn writable(reg: usize) -> u32 {
        let pcie = cfg::PCIE_CAP / 4;
        match reg {
            // Memory space, bus master, parity and SERR# responses, the
            // INTx disable.
            1 => 0x0000_0546,
            3 => 0x0000_ffff,
            15 => 0x0000_00ff,
            r if r == cfg::PM_CAP / 4 + 1 => 0x0000_0003,
            // MSI-X enable and the function mask.
            r if r == cfg::MSIX_CAP / 4 => 0xc000_0000,
            r if r == pcie + 2 || r == pcie + 4 || r == pcie + 10 || r == pcie + 12 => 0x0000_ffff,
            _ => 0,
        }
    }

    /// A read of BAR 1.
    fn peripheral_read(&mut self, offset: u64) -> u32 {
        match offset {
            o if o == map::SYSINFO => CHIP_ID,
            o if o == map::SYSINFO + 4 => PLATFORM_ASIC,
            o if (map::CLOCKS..map::CLOCKS + map::CLOCKS_SIZE).contains(&o) => {
                self.clocks.read(o - map::CLOCKS)
            }
            o if (map::GPIO..map::GPIO + map::GPIO_SIZE).contains(&o) => {
                self.gpio.read(o - map::GPIO)
            }
            o if (map::PCIE_APBS..map::PCIE_APBS + map::PCIE_APBS_SIZE).contains(&o) => {
                self.interrupts.apbs_read(o - map::PCIE_APBS)
            }
            o if o < map::SYSINFO + 0x4000 => 0,
            o => {
                self.absent(1, o, false);
                0
            }
        }
    }

    fn peripheral_write(&mut self, offset: u64, value: u32) {
        match offset {
            o if (map::CLOCKS..map::CLOCKS + map::CLOCKS_SIZE).contains(&o) => {
                self.clocks.write(o - map::CLOCKS, value)
            }
            o if (map::GPIO..map::GPIO + map::GPIO_SIZE).contains(&o) => {
                self.gpio.write(o - map::GPIO, value)
            }
            o if (map::PCIE_APBS..map::PCIE_APBS + map::PCIE_APBS_SIZE).contains(&o) => {
                self.interrupts.apbs_write(o - map::PCIE_APBS, value)
            }
            o if o < map::SYSINFO + 0x4000 => {}
            o => self.absent(1, o, true),
        }
    }

    fn absent(&mut self, bar: u8, offset: u64, write: bool) {
        if self.absent.insert((bar, offset & !0xfff)) {
            log::info!(
                "rp1: the guest {} BAR {bar} offset {offset:#x}, which no device of RP1 decodes",
                if write { "wrote" } else { "read" }
            );
        }
    }
}

impl PciDevice for Rp1 {
    fn config_read(&mut self, reg: usize) -> u32 {
        self.config.get(reg).copied().unwrap_or(0)
    }

    fn config_write(&mut self, reg: usize, offset: u64, data: &[u8]) {
        let Some(old) = self.config.get(reg).copied() else {
            return;
        };
        let keep = Self::writable(reg);
        let mut bytes = old.to_le_bytes();
        for (index, byte) in data.iter().enumerate() {
            if let Some(slot) = bytes.get_mut(offset as usize + index) {
                *slot = *byte;
            }
        }
        let mut lanes = 0u32;
        for index in offset as usize..(offset as usize + data.len()).min(4) {
            lanes |= 0xff << (8 * index);
        }
        let value = u32::from_le_bytes(bytes);
        self.config[reg] = (old & !(keep & lanes)) | (value & keep & lanes);
        if reg == cfg::MSIX_CAP / 4 {
            let control = self.config[reg] >> 16;
            self.interrupts
                .set_control(control & 0x8000 != 0, control & 0x4000 != 0);
        }
    }

    fn bars(&self) -> Vec<BarInfo> {
        vec![
            BarInfo {
                index: 0,
                size: BAR0_SIZE,
                kind: BarKind::Mmio32,
            },
            BarInfo {
                index: 1,
                size: BAR1_SIZE,
                kind: BarKind::Mmio32,
            },
            BarInfo {
                index: 2,
                size: BAR2_SIZE,
                kind: BarKind::Mmio32,
            },
        ]
    }

    fn bar_read(&mut self, bar: u8, offset: u64, data: &mut [u8]) {
        if bar == 1
            && let Some((device, at)) = self.child(offset)
        {
            device.lock().read(at, data);
            return;
        }
        let register = offset & !3;
        let value = match bar {
            0 => self.interrupts.msix_read(register),
            1 => self.peripheral_read(register),
            _ => {
                self.absent(bar, offset, false);
                0
            }
        };
        put(offset, value, data);
    }

    fn bar_write(&mut self, bar: u8, offset: u64, data: &[u8]) {
        if bar == 1
            && let Some((device, at)) = self.child(offset)
        {
            device.lock().write(at, data);
            return;
        }
        let register = offset & !3;
        match bar {
            0 => {
                let mut bytes = self.interrupts.msix_read(register).to_le_bytes();
                for (index, byte) in data.iter().enumerate() {
                    if let Some(slot) = bytes.get_mut((offset & 3) as usize + index) {
                        *slot = *byte;
                    }
                }
                self.interrupts
                    .msix_write(register, u32::from_le_bytes(bytes));
            }
            1 => self.peripheral_write(register, take(offset, data)),
            _ => self.absent(bar, offset, true),
        }
    }
}

impl Resettable for Rp1 {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.power_on();
        self.clocks.reset();
        self.gpio.reset();
        Ok(())
    }
}

/// RP1 in a snapshot (RG7, card RC17): its configuration space, its
/// interrupts with the MSI-X table, and the register files of its clocks
/// and banks, each as the words that are not 0. The peripherals in BAR 1
/// are sections of their own; the BARs' addresses are the PCI root's.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    config: Vec<u32>,
    cfg: Vec<u32>,
    levels: u64,
    awaiting: u64,
    table: Vec<[u32; 4]>,
    pending: u64,
    enabled: bool,
    function_mask: bool,
    clocks: Vec<(u32, u32)>,
    gpio: Vec<(u32, u32)>,
}

const MAGIC: &[u8; 8] = b"RPIRP101";

impl Snapshot for Rp1 {
    fn state_id(&self) -> String {
        "raspi/rp1".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let state = self.interrupts.state.lock().clone();
        let saved = Saved {
            config: self.config.clone(),
            cfg: state.cfg.to_vec(),
            levels: state.levels,
            awaiting: state.awaiting,
            table: state.table.to_vec(),
            pending: state.pending,
            enabled: state.enabled,
            function_mask: state.function_mask,
            clocks: self.clocks.saved(),
            gpio: self.gpio.saved(),
        };
        crate::bcm2835::save_state(MAGIC, &saved)
    }

    /// Nothing is signalled at a restore: what was pending stays pending
    /// until its vector is unmasked, and a level interrupt that waits for
    /// its acknowledge keeps waiting.
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = crate::bcm2835::load_state(MAGIC, bytes, "raspi/rp1")?;
        let invalid = |why: &str| DeviceError::State(format!("raspi/rp1: {why}"));
        if saved.config.len() != self.config.len() {
            return Err(invalid("the state has another configuration space"));
        }
        let (Ok(cfg), Ok(table)) = (
            <[u32; VECTORS]>::try_from(saved.cfg),
            <[[u32; 4]; VECTORS]>::try_from(saved.table),
        ) else {
            return Err(invalid("the state has another count of vectors"));
        };
        let mut clocks = files::Clocks::new();
        let mut gpio = files::Gpio::new();
        if !clocks.restore(&saved.clocks) || !gpio.restore(&saved.gpio) {
            return Err(invalid("a register outside the clocks or the banks"));
        }
        self.config = saved.config;
        *self.interrupts.state.lock() = IrqState {
            cfg,
            levels: saved.levels,
            awaiting: saved.awaiting,
            table,
            pending: saved.pending,
            enabled: saved.enabled,
            function_mask: saved.function_mask,
        };
        self.clocks = clocks;
        self.gpio = gpio;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
