//! The DWC3 front end of RP1's two USB hosts (phase raspi, DESIGN.md RD4
//! and RG4, card RC16): each `snps,dwc3` block of 1 MiB at offsets
//! `0x200000` and `0x300000` of RP1's peripherals is the xHCI core of this
//! crate ([`XhciController`] as a platform device, as the CM4's xHCI of the
//! SoC is since RC7) at the start of the block, and beside it the few
//! global registers of the DesignWare core that Linux's `dwc3` driver reads
//! and writes before it hands the first 32 KiB to `xhci-plat`.
//!
//! Sources read: RS7 under Q2, Linux's `drivers/usb/dwc3/core.c`,
//! `core.h` and `host.c` of the `rpi-6.12.y` branch, read for the global
//! registers that the probe touches and what it waits on (`GSNPSID`, the
//! `GHWPARAMS`, the soft reset of `DCTL`), not copied; RS3, the tree
//! `bcm2712-rpi-5-b.dtb` of Raspberry Pi OS 2026-10-06 (the two `usb`
//! nodes: their `reg`, `dr_mode = "host"`, interrupts 31 and 36, rising
//! edge). The xHCI specification for the core (RS4).
//!
//! The globals:
//!
//! - `GSNPSID` reads a DWC_usb3 of revision 3.30a (*est.*: the release on
//!   RP1 was not available, Q5), which the driver takes as a DWC3.
//! - `GHWPARAMS0` says host only, a 64-bit bus; `GHWPARAMS3` a UTMI
//!   high-speed PHY and a SuperSpeed PIPE PHY; `GHWPARAMS1` no power
//!   optimisation, so no hibernation and no scratch buffers. The others
//!   read 0.
//! - A soft reset through `DCTL.CSFTRST`, which the probe writes before it
//!   knows that the core is a host, completes at once: the bit reads 0.
//! - Every other register from `0xc100` to the end of the device block
//!   keeps what is written (`GCTL` with its port capability, `GUCTL`, the
//!   PHY configuration, the event buffers, `GFLADJ`, ...) and does nothing:
//!   the core has no device mode here.
//!
//! The rest of the block reads 0 and ignores writes.
//!
//! The T8103 of phase asahi (card Z14, N18 of `phase-asahi/DESIGN.md`)
//! has the same front end on each of its two type C ports, at
//! `usb@382280000` and `usb@502280000` of mainline's `t8103.dtsi` (W4 at
//! `7cd8495c`): there the block is 0xcd00 long, the xHCI core does its DMA
//! through a DART, and the front end is a section of its own under
//! `apple/dwc3-` ([`Dwc3::named`]). The release and the parameters are
//! those above: no open text gives the Apple core's (mark D).

use std::sync::Arc;

use parking_lot::Mutex;

use super::xhci::{BAR_SIZE, XhciController};
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of each block in the device tree.
pub const SIZE: u64 = 0x10_0000;

/// The globals and the device registers, as offsets of the block.
const GLOBALS: u64 = 0xc100;
const GLOBALS_END: u64 = 0xd000;
const GSNPSID: u64 = 0xc120;
const GHWPARAMS0: u64 = 0xc140;
const GHWPARAMS1: u64 = 0xc144;
const GHWPARAMS2: u64 = 0xc148;
const GHWPARAMS3: u64 = 0xc14c;
const GHWPARAMS4: u64 = 0xc150;
const GHWPARAMS5: u64 = 0xc154;
const GHWPARAMS6: u64 = 0xc158;
const GHWPARAMS7: u64 = 0xc15c;
const GHWPARAMS8: u64 = 0xc600;
const DCTL: u64 = 0xc704;
const DCTL_CSFTRST: u32 = 1 << 30;

/// "U3" and the release 3.30a.
pub const SNPSID: u32 = 0x5533_330a;
/// Host only (mode 1), a master data bus of 64 bits (bits 8 to 15).
const HWPARAMS0: u32 = 1 | 64 << 8;
/// A SuperSpeed PIPE PHY (1 in bits 0 and 1), a UTMI high-speed PHY (1 in
/// bits 2 and 3).
const HWPARAMS3: u32 = 1 | 1 << 2;

/// One DWC3 host of RP1.
pub struct Dwc3 {
    xhci: Arc<Mutex<XhciController>>,
    /// The prefix of the snapshot section: the machine's name.
    machine: &'static str,
    /// The words from `GLOBALS` to `GLOBALS_END`.
    globals: Vec<u32>,
}

impl Dwc3 {
    /// The front end of `xhci`, which serves as a platform device from now
    /// on: no guest reaches its configuration space.
    pub fn new(xhci: Arc<Mutex<XhciController>>) -> Self {
        xhci.lock().as_platform_device();
        Self {
            xhci,
            machine: "raspi",
            globals: vec![0; ((GLOBALS_END - GLOBALS) / 4) as usize],
        }
    }

    /// The front end on the machine `machine`, which names its snapshot
    /// section (`raspi` for [`Dwc3::new`]).
    pub fn named(xhci: Arc<Mutex<XhciController>>, machine: &'static str) -> Self {
        Self {
            machine,
            ..Self::new(xhci)
        }
    }

    /// The xHCI core behind the front end.
    pub fn xhci(&self) -> &Arc<Mutex<XhciController>> {
        &self.xhci
    }

    fn global(&self, offset: u64) -> u32 {
        match offset {
            GSNPSID => SNPSID,
            GHWPARAMS0 => HWPARAMS0,
            GHWPARAMS3 => HWPARAMS3,
            GHWPARAMS1 | GHWPARAMS2 | GHWPARAMS4 | GHWPARAMS5 | GHWPARAMS6 | GHWPARAMS7
            | GHWPARAMS8 => 0,
            o => self.globals[((o - GLOBALS) / 4) as usize],
        }
    }

    fn set_global(&mut self, offset: u64, value: u32) {
        match offset {
            GSNPSID | GHWPARAMS0..=GHWPARAMS7 | GHWPARAMS8 => {}
            // The soft reset is over at once.
            DCTL => self.globals[((DCTL - GLOBALS) / 4) as usize] = value & !DCTL_CSFTRST,
            o => self.globals[((o - GLOBALS) / 4) as usize] = value,
        }
    }
}

impl BusDevice for Dwc3 {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        if offset < BAR_SIZE {
            self.xhci.lock().read(offset, data);
            return;
        }
        data.fill(0);
        if (GLOBALS..GLOBALS_END).contains(&offset) && data.len() <= 4 {
            let word = self.global(offset & !3).to_le_bytes();
            let shift = (offset & 3) as usize;
            for (index, byte) in data.iter_mut().enumerate() {
                *byte = word.get(shift + index).copied().unwrap_or(0);
            }
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if offset < BAR_SIZE {
            self.xhci.lock().write(offset, data);
            return;
        }
        if !(GLOBALS..GLOBALS_END).contains(&offset) || data.is_empty() || data.len() > 4 {
            return;
        }
        let aligned = offset & !3;
        let shift = (offset & 3) as usize;
        let mut word = self.global(aligned).to_le_bytes();
        for (index, byte) in data.iter().enumerate() {
            if let Some(slot) = word.get_mut(shift + index) {
                *slot = *byte;
            }
        }
        self.set_global(aligned, u32::from_le_bytes(word));
    }
}

impl Resettable for Dwc3 {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.globals.fill(0);
        self.xhci.lock().reset()
    }
}

const MAGIC: &[u8; 8] = b"RPIDW301";

/// The front end in a snapshot (RG7, card RC17): the globals that are not
/// 0. The xHCI core is a section of its own, under its own id.
impl Snapshot for Dwc3 {
    fn state_id(&self) -> String {
        format!("{}/dwc3-{}", self.machine, self.xhci.lock().state_id())
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let saved: Vec<(u32, u32)> = self
            .globals
            .iter()
            .enumerate()
            .filter(|(_, value)| **value != 0)
            .map(|(index, value)| (index as u32, *value))
            .collect();
        crate::bcm2835::save_state(MAGIC, &saved)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let id = self.state_id();
        let saved: Vec<(u32, u32)> = crate::bcm2835::load_state(MAGIC, bytes, &id)?;
        let mut globals = vec![0; self.globals.len()];
        for (index, value) in saved {
            *globals
                .get_mut(index as usize)
                .ok_or_else(|| DeviceError::State(format!("{id}: a global out of range")))? = value;
        }
        self.globals = globals;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GuestMemory, MsiMessage, MsiSink};
    use vm_memory::GuestAddress;

    struct NoMsi;
    impl MsiSink for NoMsi {
        fn signal(&self, _: MsiMessage) {}
    }

    fn dwc3() -> Dwc3 {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x10000)]).unwrap();
        Dwc3::new(Arc::new(Mutex::new(XhciController::new(
            "xhci",
            mem,
            Arc::new(NoMsi),
            None,
        ))))
    }

    fn read(dev: &mut Dwc3, offset: u64) -> u32 {
        let mut data = [0; 4];
        dev.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(dev: &mut Dwc3, offset: u64, value: u32) {
        dev.write(offset, &value.to_le_bytes());
    }

    /// What `dwc3_core_is_valid`, `dwc3_cache_hwparams` and
    /// `dwc3_core_soft_reset` read, and the globals that the probe writes.
    #[test]
    fn the_probe_finds_a_host_only_dwc3_whose_soft_reset_completes() {
        let mut dev = dwc3();
        let id = read(&mut dev, GSNPSID);
        assert_eq!(id >> 16, 0x5533, "a DWC_usb3");
        assert_eq!(read(&mut dev, GHWPARAMS0) & 3, 1, "host only");
        let hw3 = read(&mut dev, GHWPARAMS3);
        assert_eq!(hw3 & 3, 1, "a SuperSpeed PHY");
        assert_eq!(hw3 >> 2 & 3, 1, "UTMI, not ULPI");
        assert_eq!(read(&mut dev, GHWPARAMS1) >> 24 & 3, 0, "no hibernation");
        write(&mut dev, GSNPSID, 0);
        assert_eq!(read(&mut dev, GSNPSID), SNPSID, "read-only");
        write(&mut dev, DCTL, DCTL_CSFTRST | 0x10);
        assert_eq!(read(&mut dev, DCTL), 0x10, "the reset is over");
        // GCTL with the host port capability, and the PHY configuration.
        write(&mut dev, 0xc110, 1 << 12);
        assert_eq!(read(&mut dev, 0xc110), 1 << 12);
        write(&mut dev, 0xc2c0, 0x0102_0002);
        assert_eq!(read(&mut dev, 0xc2c0), 0x0102_0002);
        // Past the globals and between them and the xHCI: nothing.
        write(&mut dev, 0xd024, 7);
        assert_eq!(read(&mut dev, 0xd024), 0);
        assert_eq!(read(&mut dev, 0x8000), 0);
        dev.reset().unwrap();
        assert_eq!(read(&mut dev, 0xc110), 0);
    }

    /// The first 16 KiB are the xHCI's registers: its capability length
    /// and version, and an operational register that keeps a write.
    #[test]
    fn the_start_of_the_block_is_the_xhci_core() {
        let mut dev = dwc3();
        let mut direct = [0u8; 4];
        dev.xhci().lock().read(0, &mut direct);
        let caps = read(&mut dev, 0);
        assert_eq!(caps, u32::from_le_bytes(direct));
        let caplength = (caps & 0xff) as u64;
        assert!(caplength >= 0x20, "{caps:#x}");
        assert_ne!(caps >> 16, 0, "a version");
        // CONFIG of the operational registers: the slots enabled.
        write(&mut dev, caplength + 0x38, 4);
        assert_eq!(read(&mut dev, caplength + 0x38), 4);
    }

    /// RG7 (card RC17): the globals come back in a new front end, under an
    /// id of their xHCI's; the xHCI core is a section of its own.
    #[test]
    fn the_globals_come_back_from_a_snapshot() {
        let mut dev = dwc3();
        write(&mut dev, 0xc110, 1 << 12);
        write(&mut dev, 0xc2c0, 0x0102_0002);
        assert_eq!(dev.state_id(), "raspi/dwc3-xhci");
        let saved = dev.save_state().unwrap();
        let mut back = dwc3();
        back.restore_state(&saved).unwrap();
        assert_eq!(read(&mut back, 0xc110), 1 << 12);
        assert_eq!(read(&mut back, 0xc2c0), 0x0102_0002);
        assert_eq!(read(&mut back, GSNPSID), SNPSID);
        assert!(back.restore_state(b"RPIDW301[[99999,1]]").is_err());
    }

    /// Card Z14: the front end of the T8103 is a section of the Apple
    /// machine's.
    #[test]
    fn a_named_front_end_has_its_machine_in_its_section() {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x10000)]).unwrap();
        let xhci = XhciController::new("xhci0", mem, Arc::new(NoMsi), None);
        let dev = Dwc3::named(Arc::new(Mutex::new(xhci)), "apple");
        assert_eq!(dev.state_id(), "apple/dwc3-xhci0");
    }
}
