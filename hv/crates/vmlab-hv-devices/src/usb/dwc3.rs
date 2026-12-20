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
//!
//! A type C port of that machine with a USB host on its cable (phase
//! macos-m1 MC6p, card #2813) has a device half too
//! ([`Dwc3::with_device_side`], `dwc3/device.rs`): the id of a DWC_usb31,
//! device and endpoint commands that end, an event buffer, and a host that
//! enumerates the gadget of the guest's driver. Every other front end is
//! as above.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use parking_lot::Mutex;

use super::BusMemory;
use super::xhci::{BAR_SIZE, XhciController};

mod device;

use crate::{BusDevice, DeviceError, Resettable, Snapshot};
use device::{DeviceSide, Globals};
pub use device::{Enumerated, Enumeration, HOST_ADDRESS, SNPSID_USB31};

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
    /// The device half, on a port with a USB host on its cable (phase
    /// macos-m1 MC6p, card #2813).
    device: Option<DeviceSide>,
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
            device: None,
        }
    }

    /// Give the front end its device half (phase macos-m1 MC6p, card
    /// #2813, `dwc3/device.rs`): the port has a USB host on its cable,
    /// which enumerates the gadget that the guest's driver runs once
    /// `link` is set, the flag of the port controller. The gadget's DMA
    /// goes through `bus`. `GSNPSID` then reads a DWC_usb31.
    pub fn with_device_side(
        mut self,
        bus: Arc<dyn BusMemory>,
        link: Arc<AtomicBool>,
        label: impl Into<String>,
    ) -> Self {
        self.device = Some(DeviceSide::new(bus, link, label.into()));
        self
    }

    /// Gate the device half's link on the USB 2.0 PHY's flag as well
    /// (phase macos-m1 MC6q, card #2840,
    /// [`crate::apple::atcphy::Usb2Phy::powered`]). Nothing on a front end
    /// without a device half.
    pub fn gate_on_phy(&mut self, phy: Arc<AtomicBool>) {
        if let Some(device) = self.device.as_mut() {
            device.gate_on(phy);
        }
    }

    /// Gate the USB 2.0 wires of the device half also on the port's eUSB2
    /// repeater ([`crate::apple::cd321x::Cd321x::repeater`], phase macos-m1
    /// MC6s, card #2857).
    pub fn gate_on_repeater(&mut self, repeater: Arc<AtomicBool>) {
        if let Some(device) = self.device.as_mut() {
            device.gate_on(repeater);
        }
    }

    /// What the host on the cable found, or `None` on a port without one.
    pub fn enumeration(&self) -> Option<&Enumeration> {
        self.device.as_ref().map(DeviceSide::enumeration)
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
            GSNPSID if self.device.is_some() => SNPSID_USB31,
            device::DSTS if self.device.is_some() => {
                let dctl = self.globals[((DCTL - GLOBALS) / 4) as usize];
                self.device.as_ref().map_or(0, |device| device.status(dctl))
            }
            GSNPSID => SNPSID,
            GHWPARAMS0 => HWPARAMS0,
            GHWPARAMS3 => HWPARAMS3,
            GHWPARAMS1 | GHWPARAMS2 | GHWPARAMS4 | GHWPARAMS5 | GHWPARAMS6 | GHWPARAMS7
            | GHWPARAMS8 => 0,
            o => self.globals[((o - GLOBALS) / 4) as usize],
        }
    }

    fn set_global(&mut self, offset: u64, value: u32) {
        if self.device.is_some() && self.set_device_register(offset, value) {
            return;
        }
        match offset {
            GSNPSID | GHWPARAMS0..=GHWPARAMS7 | GHWPARAMS8 => {}
            // The soft reset is over at once.
            DCTL => self.globals[((DCTL - GLOBALS) / 4) as usize] = value & !DCTL_CSFTRST,
            o => self.globals[((o - GLOBALS) / 4) as usize] = value,
        }
    }
}

impl Dwc3 {
    /// A write of a register of the device half. `false`: the register is
    /// one that the front end stores as before.
    fn set_device_register(&mut self, offset: u64, value: u32) -> bool {
        let Some(device) = self.device.as_mut() else {
            return false;
        };
        let mut globals = Globals(&mut self.globals);
        let at = |offset: u64| ((offset - GLOBALS) / 4) as usize;
        let endpoint_registers = device::DEPCMDPAR2..device::DEPCMDPAR2 + device::ENDPOINTS * 0x10;
        match offset {
            device::DSTS => {}
            // The driver gives back the bytes that it has read.
            device::GEVNTCOUNT => {
                let count = globals.0[at(offset)];
                globals.0[at(offset)] = count.saturating_sub(value & 0xfffc);
            }
            DCTL => {
                // A soft reset puts the event buffer's write position back
                // to its start (MC6q, card #2840): m1n1's driver soft-resets
                // the core in `usb_dwc3_init` and `usb_dwc3_shutdown`, and a
                // core that it starts again is read from the start of its
                // new buffer (W2, `src/usb_dwc3.c`, mark E).
                if value & DCTL_CSFTRST != 0 {
                    device.reset();
                    globals.0[at(device::GEVNTCOUNT)] = 0;
                }
                globals.0[at(offset)] = value & !DCTL_CSFTRST;
                device.pump(&mut globals);
            }
            // A device command ends at once, with status 0.
            device::DGCMD => globals.0[at(offset)] = value & !(1 << 10) & !(1 << 15),
            o if endpoint_registers.contains(&o) && o & 0xf == 0xc => {
                let endpoint = (o - device::DEPCMDPAR2) / 0x10;
                globals.0[at(offset)] = device.endpoint_command(&mut globals, endpoint, value);
            }
            _ => return false,
        }
        true
    }
}

impl BusDevice for Dwc3 {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        if offset < BAR_SIZE {
            self.xhci.lock().read(offset, data);
            return;
        }
        // The driver polls the count of the event buffer: the link is
        // looked at there, so that a role that the port controller takes
        // after the run bit still brings the host.
        if offset & !3 == device::GEVNTCOUNT
            && let Some(device) = self.device.as_mut()
        {
            device.pump(&mut Globals(&mut self.globals));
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
        if let Some(device) = self.device.as_mut() {
            device.reset();
        }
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

    /// RAM that a device reaches with no translation.
    struct Ram(Mutex<Vec<u8>>);

    impl BusMemory for Ram {
        fn read(&self, address: u64, bytes: &mut [u8]) -> bool {
            let ram = self.0.lock();
            let start = address as usize;
            match ram.get(start..start + bytes.len()) {
                Some(range) => {
                    bytes.copy_from_slice(range);
                    true
                }
                None => false,
            }
        }

        fn write(&self, address: u64, bytes: &[u8]) -> bool {
            let mut ram = self.0.lock();
            let start = address as usize;
            match ram.get_mut(start..start + bytes.len()) {
                Some(range) => {
                    range.copy_from_slice(bytes);
                    true
                }
                None => false,
            }
        }
    }

    const EVENTS: u64 = 0x1000;
    const EVENTS_SIZE: u32 = 256;
    const SETUP_TRB: u64 = 0x2000;
    const OTHER_TRB: u64 = 0x2100;
    const SETUP_BUFFER: u64 = 0x3000;
    const DATA_BUFFER: u64 = 0x4000;
    const CMDACT: u32 = 1 << 10;
    const TRB_HWO: u32 = 1;
    const XFER_COMPLETE: u32 = 1 << 6;
    const XFER_NOT_READY: u32 = 3 << 6;

    /// A gadget driver as m1n1's `src/usb_dwc3.c` drives the core (W2):
    /// its registers, its TRBs and its event loop, with made-up
    /// descriptors.
    struct Gadget {
        dev: Dwc3,
        ram: Arc<Ram>,
        link: Arc<AtomicBool>,
        event_at: u32,
        /// Whether the driver writes the address of `SET_ADDRESS` to
        /// `DCFG`, and whether it stalls the first request.
        takes_address: bool,
        stalls: bool,
    }

    /// A device descriptor of our own: 18 bytes, the vendor 0x1209 and
    /// the product 0x316d of m1n1's proxy, one configuration.
    const DEVICE: [u8; 18] = [
        18, 1, 0, 2, 2, 0, 0, 64, 0x09, 0x12, 0x6d, 0x31, 0, 1, 1, 2, 3, 1,
    ];
    /// A configuration of 32 bytes in sum with 4 interfaces, number 1;
    /// what follows the header is filler that the host does not parse.
    const CONFIGURATION: [u8; 32] = {
        let mut bytes = [0u8; 32];
        bytes[0] = 9;
        bytes[1] = 2;
        bytes[2] = 32;
        bytes[4] = 4;
        bytes[5] = 1;
        bytes[7] = 0xc0;
        bytes
    };

    impl Gadget {
        fn new() -> Self {
            let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x10000)]).unwrap();
            let xhci = XhciController::new("xhci0", mem, Arc::new(NoMsi), None);
            let ram = Arc::new(Ram(Mutex::new(vec![0; 0x8000])));
            let link = Arc::new(AtomicBool::new(false));
            let dev = Dwc3::named(Arc::new(Mutex::new(xhci)), "apple").with_device_side(
                ram.clone(),
                link.clone(),
                "usb0",
            );
            Self {
                dev,
                ram,
                link,
                event_at: 0,
                takes_address: true,
                stalls: false,
            }
        }

        /// `usb_dwc3_init` as far as the model takes part in it.
        fn init(&mut self) {
            assert_eq!(read(&mut self.dev, GSNPSID) >> 16, 0x3331, "a DWC_usb31");
            write(&mut self.dev, DCTL, DCTL_CSFTRST);
            assert_eq!(read(&mut self.dev, DCTL) & DCTL_CSFTRST, 0);
            // A device command, then the event buffer and the events.
            write(&mut self.dev, device::DGCMD, 4 | CMDACT);
            assert_eq!(read(&mut self.dev, device::DGCMD) & (CMDACT | 1 << 15), 0);
            write(&mut self.dev, device::GEVNTADRLO, EVENTS as u32);
            write(&mut self.dev, device::GEVNTADRHI, 0);
            write(&mut self.dev, device::GEVNTSIZ, EVENTS_SIZE);
            write(&mut self.dev, device::GEVNTCOUNT, 0);
            write(&mut self.dev, device::DEVTEN, 7);
            // The start configuration and the two halves of endpoint 0.
            assert_eq!(self.command(0, 9), 0);
            for endpoint in 0..2 {
                assert_eq!(self.command(endpoint, 1), 0);
                assert_eq!(self.command(endpoint, 2), 0);
            }
            write(&mut self.dev, DCTL, device::DCTL_RUN_STOP);
        }

        /// An endpoint command with the parameters written before: the
        /// status bit of the command register afterwards.
        fn command(&mut self, endpoint: u64, command: u32) -> u32 {
            let at = device::DEPCMDPAR2 + endpoint * 0x10 + 0xc;
            write(&mut self.dev, at, command | CMDACT);
            let value = read(&mut self.dev, at);
            assert_eq!(value & CMDACT, 0, "the command is over");
            value >> 15 & 1
        }

        fn start(&mut self, endpoint: u64, trb: u64, buffer: u64, length: u32, kind: u32) {
            let mut bytes = Vec::new();
            for word in [buffer as u32, 0, length, TRB_HWO | 1 << 1 | kind << 4] {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
            assert!(self.ram.write(trb, &bytes));
            let base = device::DEPCMDPAR2 + endpoint * 0x10;
            write(&mut self.dev, base + 8, 0);
            write(&mut self.dev, base + 4, trb as u32);
            assert_eq!(self.command(endpoint, 6), 0);
        }

        fn hardware_owns(&self, trb: u64) -> bool {
            let mut word = [0u8; 4];
            assert!(self.ram.read(trb + 12, &mut word));
            u32::from_le_bytes(word) & TRB_HWO != 0
        }

        /// `usb_dwc3_handle_events`: the events since the last call.
        fn events(&mut self) -> Vec<u32> {
            let count = read(&mut self.dev, device::GEVNTCOUNT);
            let events = (0..count / 4)
                .map(|_| {
                    let mut word = [0u8; 4];
                    assert!(self.ram.read(EVENTS + u64::from(self.event_at), &mut word));
                    self.event_at = (self.event_at + 4) % EVENTS_SIZE;
                    u32::from_le_bytes(word)
                })
                .collect();
            write(&mut self.dev, device::GEVNTCOUNT, count);
            events
        }

        /// One control transfer as the driver answers it. `false`: the
        /// host sent no request.
        fn control_transfer(&mut self) -> bool {
            self.start(0, SETUP_TRB, SETUP_BUFFER, 8, 2);
            if self.hardware_owns(SETUP_TRB) {
                return false;
            }
            let mut setup = [0u8; 8];
            assert!(self.ram.read(SETUP_BUFFER, &mut setup));
            let length = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
            if self.stalls {
                assert_eq!(self.command(0, 4), 0);
                return true;
            }
            match (setup[0], setup[1]) {
                (0x80, 6) => {
                    let descriptor: &[u8] = match setup[3] {
                        1 => &DEVICE,
                        2 => &CONFIGURATION,
                        kind => panic!("a descriptor of type {kind}"),
                    };
                    let data = &descriptor[..descriptor.len().min(length)];
                    assert_eq!(
                        self.events(),
                        [XFER_COMPLETE, 1 << 1 | XFER_NOT_READY | 1 << 12],
                        "the setup is over and the data stage is next"
                    );
                    assert!(self.ram.write(DATA_BUFFER, data));
                    self.start(1, OTHER_TRB, DATA_BUFFER, data.len() as u32, 5);
                    assert!(!self.hardware_owns(OTHER_TRB));
                    assert_eq!(
                        self.events(),
                        [1 << 1 | XFER_COMPLETE, XFER_NOT_READY | 2 << 12],
                        "the data is over and the status stage is next"
                    );
                    self.start(0, OTHER_TRB, DATA_BUFFER, 0, 3);
                    assert_eq!(self.events(), [XFER_COMPLETE]);
                }
                (0, 5 | 9) => {
                    if setup[1] == 5 && self.takes_address {
                        write(&mut self.dev, device::DCFG, u32::from(setup[2]) << 3);
                    }
                    assert_eq!(
                        self.events(),
                        [XFER_COMPLETE, 1 << 1 | XFER_NOT_READY | 2 << 12],
                        "the setup is over and the status stage is next"
                    );
                    self.start(1, OTHER_TRB, DATA_BUFFER, 0, 3);
                    assert_eq!(self.events(), [1 << 1 | XFER_COMPLETE]);
                }
                other => panic!("the request {other:?}"),
            }
            true
        }
    }

    /// Card #2813 (MC6p): with the run bit set and the port the data
    /// device of a host, the host resets the bus and enumerates the gadget
    /// through the driver's TRBs, and an unplug ends the link.
    #[test]
    fn the_host_on_the_cable_enumerates_the_gadget_once_the_port_is_the_data_device() {
        use std::sync::atomic::Ordering;

        let mut gadget = Gadget::new();
        assert_eq!(gadget.dev.enumeration(), Some(&Enumeration::Pending));
        assert_ne!(read(&mut gadget.dev, device::DSTS) & 1 << 22, 0, "halted");
        gadget.init();
        // The run bit alone brings no host: the port controller has not
        // made the port the data device.
        assert!(gadget.events().is_empty());
        assert_eq!(read(&mut gadget.dev, device::DSTS), 4 << 18, "no link");
        gadget.link.store(true, Ordering::SeqCst);
        assert_eq!(
            gadget.events(),
            [1 | 1 << 8, 1 | 2 << 8],
            "the bus reset and the end of the connection"
        );
        assert_eq!(read(&mut gadget.dev, device::DSTS), 0, "a high speed link");

        let mut transfers = 0;
        while gadget.control_transfer() {
            transfers += 1;
            assert!(transfers < 10);
        }
        assert_eq!(transfers, 6, "the six requests of the host");
        assert_eq!(
            gadget.dev.enumeration(),
            Some(&Enumeration::Done(Enumerated {
                vendor: 0x1209,
                product: 0x316d,
                address: HOST_ADDRESS,
                configuration: 1,
                interfaces: 4,
            }))
        );

        gadget.link.store(false, Ordering::SeqCst);
        assert_eq!(gadget.events(), [1], "the disconnect");
        assert_eq!(read(&mut gadget.dev, device::DSTS), 4 << 18);
        // A reset of the machine: no link and no result.
        gadget.dev.reset().unwrap();
        assert_eq!(gadget.dev.enumeration(), Some(&Enumeration::Pending));
    }

    /// MC6q (card #2840): a driver that stops the core and starts it again,
    /// as m1n1's `usb_dwc3_shutdown` and `usb_dwc3_init` do, each with a
    /// soft reset, reads the events of the new start from the start of its
    /// buffer, and the host enumerates the device again.
    #[test]
    fn a_soft_reset_starts_the_event_buffer_over_and_the_host_enumerates_again() {
        use std::sync::atomic::Ordering;

        let mut gadget = Gadget::new();
        gadget.init();
        gadget.link.store(true, Ordering::SeqCst);
        assert_eq!(gadget.events(), [1 | 1 << 8, 1 | 2 << 8]);
        // The stop, then the start again with a reader at 0.
        write(&mut gadget.dev, DCTL, 0);
        write(&mut gadget.dev, DCTL, DCTL_CSFTRST);
        assert_eq!(read(&mut gadget.dev, device::GEVNTCOUNT), 0);
        gadget.event_at = 0;
        gadget.init();
        assert_eq!(
            gadget.events(),
            [1 | 1 << 8, 1 | 2 << 8],
            "the events of the new start, from the start of the buffer"
        );
        let mut transfers = 0;
        while gadget.control_transfer() {
            transfers += 1;
            assert!(transfers < 10);
        }
        assert_eq!(transfers, 6);
        assert!(matches!(
            gadget.dev.enumeration(),
            Some(Enumeration::Done(_))
        ));
    }

    /// The host gives a device up that stalls its first request, and one
    /// that does not take its address.
    #[test]
    fn the_host_gives_up_a_gadget_that_stalls_or_takes_no_address() {
        use std::sync::atomic::Ordering;

        let mut gadget = Gadget::new();
        gadget.stalls = true;
        gadget.init();
        gadget.link.store(true, Ordering::SeqCst);
        gadget.events();
        assert!(gadget.control_transfer());
        let Some(Enumeration::Failed(reason)) = gadget.dev.enumeration() else {
            panic!("{:?}", gadget.dev.enumeration());
        };
        assert!(reason.contains("stalled"), "{reason}");
        assert!(!gadget.control_transfer(), "no further request");

        let mut gadget = Gadget::new();
        gadget.takes_address = false;
        gadget.init();
        gadget.link.store(true, Ordering::SeqCst);
        gadget.events();
        assert!(gadget.control_transfer());
        assert!(gadget.control_transfer());
        assert!(!gadget.control_transfer());
        let Some(Enumeration::Failed(reason)) = gadget.dev.enumeration() else {
            panic!("{:?}", gadget.dev.enumeration());
        };
        assert!(reason.contains("address"), "{reason}");
    }

    /// A front end without the device half is what it was: a DWC_usb3 that
    /// stores the device registers.
    #[test]
    fn a_front_end_without_a_device_half_stores_the_device_registers() {
        let mut dev = dwc3();
        assert_eq!(dev.enumeration(), None);
        write(&mut dev, device::DEPCMDPAR2 + 0xc, 6 | CMDACT);
        assert_eq!(read(&mut dev, device::DEPCMDPAR2 + 0xc), 6 | CMDACT);
        write(&mut dev, device::GEVNTCOUNT, 8);
        assert_eq!(read(&mut dev, device::GEVNTCOUNT), 8);
    }
}
