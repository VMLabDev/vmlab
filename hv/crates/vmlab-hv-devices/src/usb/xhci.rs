use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    BarInfo, BarKind, BusDevice, DeviceError, GuestMemory, IrqLine, MsiMessage, MsiSink, PciDevice,
    PciSnapshot, Snapshot,
};

use super::{
    OutData, PointerEvent, SetupPacket, Tablet, UsbDevice, UsbSpeed, UsbTransfer,
    ring::{BusMemory, Dma, DmaMemory, Pop, Ring, Trb, read, write},
    state::{Reader, Writer, invalid},
};

pub const BAR_SIZE: u64 = 0x4000;
/// Ports 1..4 are USB3; ports 5..8 are USB2, as on qemu-xhci.
pub const TABLET_PORT: u8 = 5;
/// The USB 2 root port of a controller with the two root ports of a type C
/// receptacle ([`XhciController::as_type_c_host`]); its USB 3 root port is
/// the next one.
pub const TYPE_C_USB2_PORT: u8 = 1;
const SLOTS: usize = 64;
const INTERRUPTERS: usize = 16;
const PORTS: usize = 8;
const OP: usize = 0x40;
const CMD: usize = OP;
const STS: usize = OP + 4;
const CRCR: usize = OP + 0x18;
const DCBAAP: usize = OP + 0x30;
const CONFIG: usize = OP + 0x38;
const PORT: usize = OP + 0x400;
const IMAN: usize = 0x1020;
const IMOD: usize = 0x1024;
const ERSTSZ: usize = 0x1028;
const ERSTBA: usize = 0x1030;
const ERDP: usize = 0x1038;
const MSIX: usize = 0x3000;
const PBA: usize = 0x3800;
/// Controller Save State and Controller Restore State of the command
/// register, and the restore error of the status register (xHCI 5.4.1,
/// 5.4.2).
const CMD_SAVE: u32 = 1 << 8;
const CMD_RESTORE: u32 = 1 << 9;
/// Enable Wrap Event of the command register (xHCI 5.4.1).
const CMD_WRAP_EVENT: u32 = 1 << 10;
/// The bits of the microframe index that MFINDEX shows (xHCI 5.5.1).
const MFINDEX_BITS: u32 = 14;
const STS_RESTORE_ERROR: u32 = 1 << 10;
const SUCCESS: u32 = 1;
const BABBLE: u32 = 3;
const USB_TRANSACTION_ERROR: u32 = 4;
const TRB_ERROR: u32 = 5;
const STALL: u32 = 6;
const RING_UNDERRUN: u32 = 14;
const RING_OVERRUN: u32 = 15;
const CONTEXT_ERROR: u32 = 19;
const MISSED_SERVICE: u32 = 23;
/// The furthest an isochronous TD can be ahead, in microframes: half the
/// range of a TRB's Frame ID, and one interval of the longest endpoint.
const ISO_AHEAD: i32 = (1 << 13) + (1 << 15);
const BUDGET: usize = 256;
/// The TRBs one `poll` reads from the command ring, and again from all the
/// transfer rings together, Link TRBs included. The per-ring limits bound
/// one ring; this bounds the controller (usb review F11).
const POLL_READS: usize = 1024;
/// The endpoints `poll` serves, in order: 31 on each slot.
const ENDPOINTS: usize = SLOTS * 31;

/// How `transfers` left an endpoint.
enum Served {
    /// The endpoint has nothing more to do in this poll.
    Idle,
    /// The poll's reads ran out between two TDs.
    Spent,
    /// The poll's reads ran out inside a TD, which is not consumed.
    Cut,
}

#[derive(Clone)]
struct Endpoint {
    context: [u32; 8],
    ring: Ring,
    kicked: bool,
    service_counter: u32,
    service_clock: Instant,
    /// The microframe of the next isochronous TD, while the controller
    /// times this endpoint ([`UsbDevice::timed_iso`]) and its ring has not
    /// run dry.
    iso_next: Option<u32>,
}

/// When the isochronous TD at the dequeue pointer is served.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IsoTime {
    Now,
    Later,
    /// Its frame had passed when the guest queued it.
    Missed,
}

/// The data of an OUT TD, read from the guest as the device asks for it.
struct TdData<'a> {
    mem: &'a Dma,
    trbs: &'a [(u64, Trb)],
    /// What was read of the first TRB in `trbs`.
    offset: usize,
}

impl OutData for TdData<'_> {
    fn read(&mut self, mut out: &mut [u8]) -> Result<(), DeviceError> {
        while !out.is_empty() {
            let Some((_, t)) = self.trbs.first() else {
                return Err(DeviceError::Other("USB transfer has no more data".into()));
            };
            let n = (t.length() - self.offset).min(out.len());
            let (part, rest) = out.split_at_mut(n);
            if t.control & 64 != 0 {
                part.copy_from_slice(&t.parameter.to_le_bytes()[self.offset..self.offset + n]);
            } else if n != 0 {
                let addr = t
                    .parameter
                    .checked_add(self.offset as u64)
                    .ok_or_else(invalid)?;
                addr.checked_add(n as u64).ok_or_else(invalid)?;
                self.mem.dma_read(addr, part)?;
            }
            self.offset += n;
            if self.offset == t.length() {
                self.trbs = &self.trbs[1..];
                self.offset = 0;
            }
            out = rest;
        }
        Ok(())
    }
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            context: [0; 8],
            ring: Ring::default(),
            kicked: false,
            service_counter: 0,
            service_clock: Instant::now(),
            iso_next: None,
        }
    }
}

impl Endpoint {
    fn service_remaining(&self) -> u32 {
        let elapsed =
            (self.service_clock.elapsed().as_micros() / 125).min(u128::from(u32::MAX)) as u32;
        self.service_counter.saturating_sub(elapsed)
    }
}

#[derive(Clone)]
struct Slot {
    enabled: bool,
    port: usize,
    context: [u32; 8],
    endpoints: Vec<Endpoint>,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 0,
            context: [0; 8],
            endpoints: vec![Endpoint::default(); 32],
        }
    }
}

#[derive(Clone)]
struct Interrupter {
    event_segment: usize,
    event_index: u32,
    event_cycle: bool,
    event_used: usize,
    pending: VecDeque<Trb>,
    ehb: bool,
    interrupt_sent: bool,
    moderation_counter: u32,
    moderation_clock: Instant,
}

impl Default for Interrupter {
    fn default() -> Self {
        Self {
            event_segment: 0,
            event_index: 0,
            event_cycle: true,
            event_used: 0,
            pending: VecDeque::new(),
            ehb: false,
            interrupt_sent: false,
            moderation_counter: 0,
            moderation_clock: Instant::now(),
        }
    }
}

/// The place in the event ring of one interrupter where the controller
/// writes its next event: the internal state that Controller Save State
/// keeps (xHCI 4.23.2, card #3105). No register shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EventPlace {
    segment: usize,
    index: u32,
    cycle: bool,
}

#[derive(Clone)]
struct ControllerState {
    pci: [u8; 256],
    regs: Vec<u32>,
    command: Ring,
    command_running: bool,
    slots: Vec<Slot>,
    mfindex: u32,
    /// How often MFINDEX had wrapped at the last poll.
    wraps: u32,
    interrupters: Vec<Interrupter>,
    /// What Controller Save State kept, for each interrupter.
    saved: Option<Vec<EventPlace>>,
}

/// qemu-xhci PCI presentation, 16 interrupters, 64 slots and eight root ports.
/// Call `poll()` on backend readiness and periodically while running. Calls
/// are serialized with MMIO and snapshots by the VMM's device lock.
pub struct XhciController {
    id: String,
    mem: Dma,
    msi: Arc<dyn MsiSink>,
    intx: Option<Arc<dyn IrqLine>>,
    /// The level line of each interrupter after the primary one, in order
    /// ([`XhciController::set_interrupter_lines`]).
    lines: Vec<Arc<dyn IrqLine>>,
    devices: Vec<Option<Box<dyn UsbDevice>>>,
    state: ControllerState,
    clock: Instant,
    // Runtime-register and event operations select a bank for their duration.
    interrupter: usize,
    /// The transfer-ring reads the running `poll` has left.
    reads: usize,
    /// The endpoint the next `poll` serves first, as an index into
    /// `ENDPOINTS`. It moves only when a poll runs out of reads, so that an
    /// endpoint whose ring never runs dry cannot starve the ones behind it.
    first: usize,
    /// The PCI identity in place of qemu-xhci's, kept across a reset.
    identity: Option<PciIdentity>,
    /// A controller behind an MMIO front end, with no configuration space
    /// that a guest reaches (the CM4's xHCI of the SoC, phase raspi RG4):
    /// memory decoding and bus mastering stay on, across a reset too.
    platform: bool,
    /// The two root ports of a type C receptacle in place of qemu-xhci's
    /// eight ([`XhciController::as_type_c_host`]), kept across a reset.
    type_c: bool,
    /// How long a root port holds a reset
    /// ([`XhciController::set_port_reset_time`]), kept across a reset of
    /// the controller. Zero completes the reset inside the write.
    port_reset_time: Duration,
    /// When the reset of each root port began, while its port register
    /// has Port Reset set. Runtime only: a port restored with the bit set
    /// completes its reset at the next poll.
    port_resets: [Option<Instant>; PORTS],
    /// The size of BAR 0 ([`XhciController::set_bar_size`]), kept across a
    /// reset. The registers end at [`BAR_SIZE`]; the rest of a larger BAR
    /// reads 0 and takes no write.
    bar_size: u64,
}

/// A PCI identity that an xHCI presents in place of qemu-xhci's: the VL805
/// of the Raspberry Pi 4B (phase raspi, card RC5) is the same controller
/// with the IDs that the guest's quirks look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciIdentity {
    /// The device ID in the upper half, the vendor ID in the lower.
    pub id: u32,
    pub revision: u8,
    /// The subsystem ID in the upper half, its vendor in the lower.
    pub subsystem: u32,
    /// A PCI Express Endpoint behind a link, in place of qemu-xhci's
    /// integrated endpoint of the root complex.
    pub endpoint: bool,
}

impl XhciController {
    /// Construct a controller with one tablet on root port 5. The VMM routes
    /// PCI config and BAR0 through `PciDevice` and saves `Snapshot` state.
    pub fn new(
        id: impl Into<String>,
        mem: GuestMemory,
        msi: Arc<dyn MsiSink>,
        intx: Option<Arc<dyn IrqLine>>,
    ) -> Self {
        let mut devices: Vec<Option<Box<dyn UsbDevice>>> = (0..PORTS).map(|_| None).collect();
        devices[TABLET_PORT as usize - 1] = Some(Box::new(Tablet::default()));
        let mut this = Self {
            id: id.into(),
            mem: Dma {
                memory: mem,
                bus: None,
            },
            msi,
            intx,
            lines: Vec::new(),
            devices,
            state: Self::initial_state(),
            clock: Instant::now(),
            interrupter: 0,
            reads: 0,
            first: 0,
            identity: None,
            platform: false,
            type_c: false,
            port_reset_time: Duration::ZERO,
            port_resets: [None; PORTS],
            bar_size: BAR_SIZE,
        };
        this.reset_ports();
        this
    }

    /// Do the controller's DMA on `bus` from now on, in place of the
    /// memory it was made with: a bus that translates each access as it
    /// happens ([`BusMemory`]).
    pub fn set_bus(&mut self, bus: Arc<dyn BusMemory>) {
        self.mem.bus = Some(bus);
    }

    /// Have the two root ports of the host of one type C receptacle from
    /// now on, a reset included: root port 1 is the USB 2 port and root
    /// port 2 the USB 3 port, as the two protocol capabilities then say,
    /// in place of qemu-xhci's four USB 3 ports and four USB 2 ports. The
    /// two port nodes of the J293's tree under `usb-drd<n>` carry these
    /// numbers, and a driver that takes its ports from such a tree looks
    /// at no other port (phase macos-m1, MC7d). A device in a port that
    /// the layout does not have is refused.
    pub fn as_type_c_host(&mut self) -> Result<(), DeviceError> {
        if let Some(p) = (0..PORTS).find(|&p| {
            self.devices[p]
                .as_ref()
                .is_some_and(|d| p >= 2 || (p == 1) != (d.speed() == UsbSpeed::Super))
        }) {
            return Err(DeviceError::Other(format!(
                "USB port {} holds a device that the type C layout has no port for",
                p + 1
            )));
        }
        self.type_c = true;
        self.reset_ports();
        Ok(())
    }

    /// Give each interrupter after the primary one a level line of its
    /// own, in order, and report these interrupters and the primary one
    /// as all that the controller has, from now on and across a reset. A
    /// DWC3 has one interrupt output for each interrupter of its host
    /// (the tree's four interrupts of `usb-drd<n>`), and a driver that
    /// sends the events of transfers to a secondary interrupter waits for
    /// that one's line (phase macos-m1, MC7d). Without this call a
    /// secondary interrupter signals through MSI-X alone.
    pub fn set_interrupter_lines(&mut self, lines: Vec<Arc<dyn IrqLine>>) {
        assert!(lines.len() < INTERRUPTERS);
        self.lines = lines;
    }

    /// Hold the reset of a root port for `time` from now on: the write of
    /// Port Reset leaves the bit set and the port disabled, and the port
    /// is enabled with its reset change when the time has passed, at a
    /// poll. A root port drives its reset for 50 ms (USB 2.0 7.1.7.5,
    /// TDRSTR), and xHCI 4.19.5 keeps Port Reset at 1 until the reset
    /// has ended. A driver that takes a reset change before that time as a
    /// reset cut short, and writes the bit again, never leaves a port that
    /// completes each reset inside the write (phase macos-m1, MC7e).
    /// Without this call a reset completes inside the write, as
    /// qemu-xhci's does.
    pub fn set_port_reset_time(&mut self, time: Duration) {
        self.port_reset_time = time;
    }

    /// Give BAR 0 the size `size` in place of [`BAR_SIZE`]: a power of two
    /// that is not smaller. The registers of the controller stay where
    /// they are, and the bytes after them read 0 and take no write: the
    /// place of the vendor registers of a part with a larger BAR, with no
    /// register in it. A driver that takes the controller for such a part
    /// (by a name of its platform's device tree, not by the PCI IDs) reads
    /// and writes there. With a BAR that ends before those offsets the
    /// accesses leave the guest's mapping of the BAR and land in whatever
    /// the guest mapped after it (phase macos-m1, MC7f, stop G4).
    pub fn set_bar_size(&mut self, size: u64) -> Result<(), DeviceError> {
        if !size.is_power_of_two() || size < BAR_SIZE {
            return Err(DeviceError::Other(format!(
                "{}: a BAR of {size:#x} bytes: a power of two from {BAR_SIZE:#x} up",
                self.id
            )));
        }
        self.bar_size = size;
        Ok(())
    }

    /// End the reset of each root port whose time has passed: the port is
    /// enabled, Port Reset reads 0, and the change that the reset began
    /// with (a warm reset's or a reset's) is reported.
    fn finish_port_resets(&mut self) {
        for p in 0..PORTS {
            let off = PORT + p * 16;
            let value = self.get(off);
            if value & (1 << 4) == 0 {
                self.port_resets[p] = None;
                continue;
            }
            if self.port_resets[p].is_some_and(|began| began.elapsed() < self.port_reset_time) {
                continue;
            }
            self.port_resets[p] = None;
            // Bit 31 holds, while the reset runs, that it is a warm one.
            let change = if value & (1 << 31) != 0 {
                1 << 19
            } else {
                1 << 21
            };
            self.set(
                off,
                (value & !((15 << 5) | (1 << 4) | (1 << 31))) | 2 | change,
            );
            self.port_event(p);
        }
    }

    /// The level line of interrupter `n`.
    fn line(&self, n: usize) -> Option<&Arc<dyn IrqLine>> {
        match n {
            0 => self.intx.as_ref(),
            n => self.lines.get(n - 1),
        }
    }

    /// The count of interrupters that the structural parameters report.
    fn interrupters(&self) -> usize {
        if self.lines.is_empty() {
            INTERRUPTERS
        } else {
            self.lines.len() + 1
        }
    }

    /// The count of root ports.
    fn ports(&self) -> usize {
        if self.type_c { 2 } else { PORTS }
    }

    /// Whether the root port of index `p` is a USB 3 port.
    fn usb3(&self, p: usize) -> bool {
        if self.type_c { p == 1 } else { p < 4 }
    }

    /// Present `identity` in config space from now on, a reset included.
    pub fn present_as(&mut self, identity: PciIdentity) {
        self.identity = Some(identity);
        self.apply_identity();
    }

    /// Serve as a platform device behind an MMIO front end from now on, a
    /// reset included: the guest has no command register to turn bus
    /// mastering on with, so it is on (phase raspi RG4, card RC7).
    pub fn as_platform_device(&mut self) {
        self.platform = true;
        self.apply_identity();
    }

    fn apply_identity(&mut self) {
        if self.platform {
            // Memory space and bus master in the command register.
            self.state.pci[4] |= 0x6;
        }
        if let Some(identity) = self.identity {
            let pci = &mut self.state.pci;
            pci[0..4].copy_from_slice(&identity.id.to_le_bytes());
            pci[8] = identity.revision;
            pci[0x2c..0x30].copy_from_slice(&identity.subsystem.to_le_bytes());
            if identity.endpoint {
                // The device/port type of the PCI Express capability at
                // 0xa0: 0 is an Endpoint, 9 an integrated endpoint.
                pci[0xa2] &= 0x0f;
            }
        }
    }
    fn initial_state() -> ControllerState {
        let mut pci = [0u8; 256];
        for (offset, value) in [
            (0, 0x000d1b36u32),
            (4, 0x00100000),
            (8, 0x0c033001),
            (0x10, 4),
            (0x2c, 0x11001af4),
            (0x34, 0x90),
            (0x3c, 0x100),
            (0x60, 0x30),
            (0x90, 0x000fa011),
            (0x94, 0x3000),
            (0x98, 0x3800),
            (0xa0, 0x00920010),
            (0xa4, 0x8020),
            (0xac, 0x411),
            (0xb0, 0x110000),
            (0xc4, 0x300000),
        ] {
            pci[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut state = ControllerState {
            pci,
            regs: vec![0; BAR_SIZE as usize / 4],
            command: Ring::default(),
            command_running: false,
            slots: vec![Slot::default(); SLOTS + 1],
            mfindex: 0,
            wraps: 0,
            interrupters: vec![Interrupter::default(); INTERRUPTERS],
            saved: None,
        };
        state.regs[STS / 4] = 1;
        for index in 0..INTERRUPTERS {
            state.regs[MSIX / 4 + index * 4 + 3] = 1;
        }
        state
    }
    fn reset_ports(&mut self) {
        for p in 0..PORTS {
            let mut value = 0x200 | (5 << 5);
            if let Some(d) = &self.devices[p] {
                // A reset controller reports the device it finds as a
                // connect change (xHCI 4.19.3). A driver that enumerates a
                // root port on its change bits alone, as EDK2's USB bus
                // does, finds no device without it.
                value |= 1 | (1 << 17) | ((d.speed() as u32) << 10);
                if d.speed() == UsbSpeed::Super {
                    value = (value & !(15 << 5)) | 2;
                } else {
                    value &= !(15 << 5);
                }
            }
            self.set(PORT + p * 16, value);
        }
    }
    fn bank_offset(&self, off: usize) -> usize {
        if (IMAN..IMAN + 32).contains(&off) {
            off + self.interrupter * 32
        } else if (MSIX..MSIX + 16).contains(&off) {
            off + self.interrupter * 16
        } else {
            off
        }
    }
    fn get(&self, off: usize) -> u32 {
        self.state.regs[self.bank_offset(off) / 4]
    }
    fn set(&mut self, off: usize, value: u32) {
        let off = self.bank_offset(off);
        self.state.regs[off / 4] = value;
    }
    fn select_bank(&mut self, off: usize) -> usize {
        self.interrupter = 0;
        if (IMAN..IMAN + INTERRUPTERS * 32).contains(&off) {
            self.interrupter = (off - IMAN) / 32;
            off - self.interrupter * 32
        } else if (MSIX..MSIX + INTERRUPTERS * 16).contains(&off) {
            self.interrupter = (off - MSIX) / 16;
            off - self.interrupter * 16
        } else {
            off
        }
    }
    fn get64(&self, off: usize) -> u64 {
        u64::from(self.get(off)) | (u64::from(self.get(off + 4)) << 32)
    }
    fn pci16(&self, off: usize) -> u16 {
        u16::from_le_bytes(self.state.pci[off..off + 2].try_into().unwrap())
    }
    fn running(&self) -> bool {
        self.get(CMD) & 1 != 0 && self.get(STS) & 0x1001 == 0 && self.pci16(4) & 4 != 0
    }
    fn dma_error(&mut self) {
        self.set(STS, self.get(STS) | 0x1001);
        self.set(CMD, self.get(CMD) & !1);
    }
    fn context_addr(&self, slot: usize) -> Result<u64, DeviceError> {
        let base = self.get64(DCBAAP) & !63;
        let addr = base.checked_add((slot * 8) as u64).ok_or_else(invalid)?;
        Ok(u64::from_le_bytes(read::<8>(&self.mem, addr)?) & !63)
    }
    fn load_context(&self, addr: u64) -> Result<[u32; 8], DeviceError> {
        let bytes = read::<32>(&self.mem, addr)?;
        Ok(std::array::from_fn(|i| {
            u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        }))
    }
    fn store_context(&self, addr: u64, ctx: [u32; 8]) -> Result<(), DeviceError> {
        let bytes: Vec<u8> = ctx.into_iter().flat_map(u32::to_le_bytes).collect();
        write(&self.mem, addr, &bytes)
    }
    fn store_slot(&self, slot: usize) -> Result<(), DeviceError> {
        let base = self.context_addr(slot)?;
        self.store_context(base, self.state.slots[slot].context)?;
        for ep in 1..32 {
            self.store_endpoint(slot, ep)?;
        }
        Ok(())
    }
    fn store_endpoint(&self, slot: usize, ep: usize) -> Result<(), DeviceError> {
        let base = self
            .context_addr(slot)?
            .checked_add((ep * 32) as u64)
            .ok_or_else(invalid)?;
        let endpoint = &self.state.slots[slot].endpoints[ep];
        let mut context = endpoint.context;
        context[2] = endpoint.ring.value() as u32;
        context[3] = (endpoint.ring.value() >> 32) as u32;
        self.store_context(base, context)
    }
    /// Attach to a 1-based root port. USB2 devices belong on ports 5..8,
    /// SuperSpeed devices on ports 1..4, and on port 1 and port 2 of the
    /// type C layout. Occupied ports are never replaced.
    pub fn attach(&mut self, port: u8, device: Box<dyn UsbDevice>) -> Result<(), DeviceError> {
        let p = self.port_index(port)?;
        if self.devices[p].is_some() {
            return Err(DeviceError::Other("USB port occupied".into()));
        }
        if self.usb3(p) != (device.speed() == UsbSpeed::Super) {
            return Err(DeviceError::Other("USB port protocol mismatch".into()));
        }
        let speed = device.speed();
        self.devices[p] = Some(device);
        let value = 0x20201 | ((speed as u32) << 10) | if self.usb3(p) { 2 } else { 0 };
        self.set(PORT + p * 16, value);
        self.port_event(p);
        Ok(())
    }
    pub fn detach(&mut self, port: u8) -> Result<Box<dyn UsbDevice>, DeviceError> {
        let p = self.port_index(port)?;
        let d = self.devices[p]
            .take()
            .ok_or_else(|| DeviceError::Other("USB port empty".into()))?;
        // Keep guest contexts until Disable Slot, but sever every route
        // through this attachment before the port can be reused.
        for slot in &mut self.state.slots {
            if slot.port == usize::from(port) {
                slot.port = 0;
            }
        }
        self.set(PORT + p * 16, 0x202a0);
        self.port_event(p);
        Ok(d)
    }
    fn port_index(&self, port: u8) -> Result<usize, DeviceError> {
        if !(1..=self.ports() as u8).contains(&port) {
            return Err(DeviceError::Other("invalid USB port".into()));
        }
        Ok(port as usize - 1)
    }
    /// Whether root port `port` carries no device.
    pub fn port_free(&self, port: u8) -> bool {
        self.port_index(port)
            .map(|p| self.devices[p].is_none())
            .unwrap_or(false)
    }

    /// Root ports whose backend reports the physical device gone. The
    /// machine detaches these, which drops the backend and returns the
    /// host device to the host.
    pub fn lost_ports(&self) -> Vec<u8> {
        self.devices
            .iter()
            .enumerate()
            .filter_map(|(p, device)| {
                device.as_ref().filter(|d| d.is_lost())?;
                Some(p as u8 + 1)
            })
            .collect()
    }

    /// Whether any root port carries a host passthrough device (D9).
    pub fn has_host_devices(&self) -> bool {
        self.devices
            .iter()
            .flatten()
            .any(|device| device.is_host_backed())
    }

    pub fn inject_pointer(&mut self, event: PointerEvent) -> Result<(), DeviceError> {
        let result = self
            .devices
            .iter_mut()
            .flatten()
            .find(|device| device.holds("usb-tablet"))
            .ok_or_else(|| DeviceError::Other("USB tablet disconnected".into()))?
            .inject_pointer(event);
        self.poll();
        result
    }
    /// Whether a USB keyboard is in a root port: in [`super::KEYBOARD_PORT`]
    /// on most machines, after a network adapter on the Apple M1 (card
    /// Z17).
    pub fn has_keyboard(&self) -> bool {
        self.devices
            .iter()
            .flatten()
            .any(|device| device.holds("usb-keyboard"))
    }
    pub fn inject_key(&mut self, qcode: &str, down: bool) -> Result<(), DeviceError> {
        self.devices
            .iter_mut()
            .flatten()
            .find(|device| device.holds("usb-keyboard"))
            .ok_or_else(|| DeviceError::Other("USB keyboard disconnected".into()))?
            .inject_key(qcode, down)?;
        self.poll();
        Ok(())
    }
    /// A device on a suspended port (U3) that signals a remote wakeup puts
    /// its port in Resume, with a port link state change (xHCI 4.15.2).
    /// The guest then drives the port back to U0.
    fn remote_wakeups(&mut self) {
        for p in 0..PORTS {
            // A hub resumes its own suspended ports first, so a keyboard
            // behind it wakes it (USB 2.0 11.9).
            if let Some(device) = self.devices[p].as_mut() {
                device.resume_ports();
            }
            let off = PORT + p * 16;
            let value = self.get(off);
            let waking = self.devices[p]
                .as_ref()
                .is_some_and(|device| device.remote_wakeup());
            if waking && (value >> 5) & 15 == 3 {
                self.set(off, (value & !(15 << 5)) | (15 << 5) | (1 << 22));
                self.port_event(p);
            }
        }
    }
    /// Whether a device asks for the wake of a machine that sleeps: its port
    /// is in Resume. A running controller has put it there itself, at the
    /// input or at a poll, and it stays there until the guest takes it back
    /// to U0 (card #3105). A stopped one does so here.
    pub fn wakes_machine(&mut self) -> bool {
        self.remote_wakeups();
        (0..PORTS).any(|p| self.devices[p].is_some() && (self.get(PORT + p * 16) >> 5) & 15 == 15)
    }
    fn port_event(&mut self, p: usize) {
        self.set(STS, self.get(STS) | (1 << 4));
        if self.get(CMD) & 1 != 0 {
            self.event(Trb {
                parameter: ((p + 1) as u64) << 24,
                status: SUCCESS << 24,
                control: 34 << 10,
            });
        }
    }
    fn segments(&self) -> Result<Vec<(u64, u32)>, DeviceError> {
        let count = self.get(ERSTSZ) & 0xffff;
        if count == 0 {
            return Ok(vec![]);
        }
        if count > 16 {
            return Err(DeviceError::Other(
                "USB event segment count exceeds capability".into(),
            ));
        }
        let base = self.get64(ERSTBA) & !63;
        let mut segments = Vec::new();
        for n in 0..count {
            let addr = base.checked_add(u64::from(n) * 16).ok_or_else(invalid)?;
            let b = read::<16>(&self.mem, addr)?;
            let addr = u64::from_le_bytes(b[..8].try_into().unwrap());
            let size = u32::from_le_bytes(b[8..12].try_into().unwrap()) & 0xffff;
            if !(16..=4096).contains(&size) || addr & 63 != 0 {
                return Err(DeviceError::Other("invalid USB event segment".into()));
            }
            addr.checked_add(u64::from(size) * 16).ok_or_else(invalid)?;
            segments.push((addr, size));
        }
        Ok(segments)
    }
    fn event(&mut self, trb: Trb) {
        if self.state.interrupters[self.interrupter].pending.len() == 4096 {
            self.dma_error();
            return;
        }
        self.state.interrupters[self.interrupter]
            .pending
            .push_back(trb);
        if self.flush_events().is_err() {
            self.dma_error();
        }
    }
    fn flush_events(&mut self) -> Result<(), DeviceError> {
        if self.state.interrupters[self.interrupter].pending.is_empty() {
            self.update_interrupt();
            return Ok(());
        }
        let segments = self.segments()?;
        if segments.is_empty() {
            return Ok(());
        }
        let capacity: usize = segments.iter().map(|(_, n)| *n as usize).sum();
        while self.state.interrupters[self.interrupter].event_used < capacity.saturating_sub(1) {
            let Some(mut event) = self.state.interrupters[self.interrupter]
                .pending
                .pop_front()
            else {
                break;
            };
            let &(base, size) = segments
                .get(self.state.interrupters[self.interrupter].event_segment)
                .ok_or_else(invalid)?;
            if self.state.interrupters[self.interrupter].event_index >= size {
                return Err(invalid());
            }
            let addr = base + u64::from(self.state.interrupters[self.interrupter].event_index) * 16;
            event.control = (event.control & !1)
                | u32::from(self.state.interrupters[self.interrupter].event_cycle);
            event.write(&self.mem, addr)?;
            if event.kind() == 33 {
                log::trace!(
                    "{}: command event at {addr:#x}: {event:?}, used {}/{}",
                    self.id,
                    self.state.interrupters[self.interrupter].event_used + 1,
                    capacity
                );
            }
            self.state.interrupters[self.interrupter].event_used += 1;
            self.state.interrupters[self.interrupter].event_index += 1;
            if self.state.interrupters[self.interrupter].event_index == size {
                self.state.interrupters[self.interrupter].event_index = 0;
                self.state.interrupters[self.interrupter].event_segment += 1;
                if self.state.interrupters[self.interrupter].event_segment == segments.len() {
                    self.state.interrupters[self.interrupter].event_segment = 0;
                    self.state.interrupters[self.interrupter].event_cycle =
                        !self.state.interrupters[self.interrupter].event_cycle;
                }
            }
            self.set(STS, self.get(STS) | 8);
            self.set(IMAN, self.get(IMAN) | 1);
        }
        self.update_interrupt();
        Ok(())
    }
    fn acknowledge_events(&mut self, old: u64, new: u64) -> Result<(), DeviceError> {
        if !self.running() {
            return Ok(());
        }
        let seg = self.segments()?;
        let index = |ptr: u64| -> Option<usize> {
            let mut n = 0;
            for &(base, size) in &seg {
                if ptr >= base
                    && ptr < base + u64::from(size) * 16
                    && (ptr - base).is_multiple_of(16)
                {
                    return Some(n + ((ptr - base) / 16) as usize);
                }
                n += size as usize;
            }
            None
        };
        if let (Some(old), Some(new)) = (index(old & !15), index(new & !15)) {
            let cap: usize = seg.iter().map(|(_, n)| *n as usize).sum();
            let used = (new + cap - old) % cap;
            self.state.interrupters[self.interrupter].event_used = self.state.interrupters
                [self.interrupter]
                .event_used
                .saturating_sub(used);
        }
        if self.state.interrupters[self.interrupter].event_used == 0
            && self.state.interrupters[self.interrupter].pending.is_empty()
        {
            self.set(IMAN, self.get(IMAN) & !1);
        }
        self.flush_events()
    }
    fn update_interrupt(&mut self) {
        let active = self.get(IMAN) & 3 == 3 && self.get(CMD) & 4 != 0;
        let msix = self.pci16(0x92);
        let ready = self.moderation_counter() == 0;
        let intx_enabled = msix & 0x8000 == 0
            && self.pci16(4) & 0x400 == 0
            && self.line(self.interrupter).is_some();
        if active && intx_enabled && ready && !self.state.interrupters[self.interrupter].ehb {
            log::trace!(
                target: "vmlab_hv_devices::usb::xhci::irq",
                "{}: assert INTx, ERDP {:#x}, used {}",
                self.id,
                self.get64(ERDP),
                self.state.interrupters[self.interrupter].event_used
            );
            self.state.interrupters[self.interrupter].interrupt_sent = true;
            self.state.interrupters[self.interrupter].ehb = true;
            self.start_moderation();
        }
        if let Some(irq) = &self.intx {
            irq.set_level(
                self.state.regs[IMAN / 4] & 3 == 3
                    && self.get(CMD) & 4 != 0
                    && msix & 0x8000 == 0
                    && self.pci16(4) & 0x400 == 0
                    && self.state.interrupters[0].interrupt_sent,
            );
        }
        if self.interrupter != 0
            && let Some(irq) = self.line(self.interrupter)
        {
            irq.set_level(
                active
                    && msix & 0x8000 == 0
                    && self.pci16(4) & 0x400 == 0
                    && self.state.interrupters[self.interrupter].interrupt_sent,
            );
        }
        if !active {
            self.state.interrupters[self.interrupter].interrupt_sent = false;
            return;
        }
        if msix & 0x8000 != 0
            && !self.state.interrupters[self.interrupter].interrupt_sent
            && !self.state.interrupters[self.interrupter].ehb
            && ready
        {
            if msix & 0x4000 != 0 || self.get(MSIX + 12) & 1 != 0 {
                self.set(PBA, self.get(PBA) | (1 << self.interrupter));
            } else {
                self.msi.signal(MsiMessage {
                    address: self.get64(MSIX),
                    data: self.get(MSIX + 8),
                });
                self.set(PBA, self.get(PBA) & !(1 << self.interrupter));
                self.set(IMAN, self.get(IMAN) & !1);
                self.state.interrupters[self.interrupter].interrupt_sent = true;
                self.state.interrupters[self.interrupter].ehb = true;
                self.start_moderation();
            }
        }
    }
    /// As `update_interrupt`, and for each secondary interrupter with a
    /// line of its own too: what changes the state of them all (the
    /// command register, a reset) moves every line.
    fn update_interrupts(&mut self) {
        self.update_interrupt();
        let previous = self.interrupter;
        for index in 1..=self.lines.len() {
            self.interrupter = index;
            self.update_interrupt();
        }
        self.interrupter = previous;
    }
    fn moderation_counter(&self) -> u32 {
        self.state.interrupters[self.interrupter]
            .moderation_counter
            .saturating_sub(
                (self.state.interrupters[self.interrupter]
                    .moderation_clock
                    .elapsed()
                    .as_nanos()
                    / 250)
                    .min(u128::from(u32::MAX)) as u32,
            )
    }
    fn start_moderation(&mut self) {
        self.state.interrupters[self.interrupter].moderation_counter = self.get(IMOD) & 0xffff;
        self.state.interrupters[self.interrupter].moderation_clock = Instant::now();
    }
    /// Resume NAKed transfers and bounded ring work. No guest-controlled
    /// traversal can monopolize the VMM thread: one call reads at most
    /// `POLL_READS` TRBs of the command ring and as many of all the transfer
    /// rings together, and what is left waits for the next call.
    pub fn poll(&mut self) {
        // A port ends its reset whether the controller runs or not.
        self.finish_port_resets();
        if !self.running() {
            return;
        }
        self.remote_wakeups();
        for index in 0..INTERRUPTERS {
            self.interrupter = index;
            if self.flush_events().is_err() {
                self.interrupter = 0;
                self.dma_error();
                return;
            }
        }
        self.interrupter = 0;
        self.report_wrap();
        self.reads = POLL_READS;
        if self.state.command_running && self.commands().is_err() {
            self.dma_error();
            return;
        }
        self.reads = POLL_READS;
        for n in 0..ENDPOINTS {
            let index = (self.first + n) % ENDPOINTS;
            let (slot, ep) = (index / 31 + 1, index % 31 + 1);
            if !self.state.slots[slot].endpoints[ep].kicked {
                continue;
            }
            if self.reads == 0 {
                // Not served at all: it goes first next time.
                self.first = index;
                return;
            }
            match self.transfers(slot, ep) {
                Err(_) => {
                    self.dma_error();
                    return;
                }
                Ok(Served::Idle) => {}
                // This endpoint had its turn: the next poll starts behind it.
                Ok(Served::Spent) => {
                    self.first = (index + 1) % ENDPOINTS;
                    return;
                }
                // Its TD needs more than was left: it goes first next time,
                // with a whole poll's reads.
                Ok(Served::Cut) => {
                    self.first = index;
                    return;
                }
            }
        }
    }
    /// Tell the backend of slot `slot` (its root port and route string)
    /// that the guest ended the endpoints `endpoints` (xHCI context
    /// indices). Every way an endpoint ends goes through here, so no
    /// in-flight backend transfer outlives it and completes a later TD.
    fn drop_endpoints(&mut self, slot: usize, endpoints: std::ops::Range<u8>) {
        let s = &self.state.slots[slot];
        if let Some(device) = routed(&mut self.devices, s.port, s.context[0]) {
            for ep in endpoints {
                device.endpoint_dropped(endpoint_address(ep));
            }
        }
    }
    /// As `drop_endpoints` for every endpoint of the device in root port
    /// `port` (one-based) and of each slot behind a hub in that port: the
    /// port, or the whole controller, was reset.
    fn drop_port(&mut self, port: usize) {
        if let Some(device) = routed(&mut self.devices, port, 0) {
            for ep in 1..32 {
                device.endpoint_dropped(endpoint_address(ep));
            }
        }
        for slot in 1..=SLOTS {
            let s = &self.state.slots[slot];
            if s.enabled && s.port == port && s.context[0] & ROUTE != 0 {
                self.drop_endpoints(slot, 1..32);
            }
        }
    }
    fn reset_devices(&mut self) {
        for port in 1..=PORTS {
            self.drop_port(port);
        }
        for device in self.devices.iter_mut().flatten() {
            device.reset();
        }
    }
    fn commands(&mut self) -> Result<(), DeviceError> {
        for _ in 0..BUDGET {
            if self.state.interrupters[self.interrupter].pending.len() >= BUDGET {
                break;
            }
            // A command ring out of reads keeps its place for the next poll.
            let Pop::Trb(addr, t) = self.state.command.pop_within(&self.mem, &mut self.reads)?
            else {
                break;
            };
            log::trace!("{}: command at {addr:#x}: {t:?}", self.id);
            let (cc, slot) = self.command(t)?;
            self.event(Trb {
                parameter: addr,
                status: cc << 24,
                control: (33 << 10) | ((slot as u32) << 24),
            });
            if !self.running() {
                break;
            }
        }
        Ok(())
    }
    fn command(&mut self, t: Trb) -> Result<(u32, usize), DeviceError> {
        let mut slot = (t.control >> 24) as usize;
        let kind = t.kind();
        if kind == 23 {
            return Ok((SUCCESS, 0));
        }
        if kind == 9 {
            let max = (self.get(CONFIG) & 255).min(SLOTS as u32) as usize;
            return Ok(match (1..=max).find(|&i| !self.state.slots[i].enabled) {
                Some(i) => {
                    self.state.slots[i].enabled = true;
                    slot = i;
                    (SUCCESS, slot)
                }
                None => (9, 0),
            });
        }
        if slot == 0 || slot > SLOTS || !self.state.slots[slot].enabled {
            return Ok((11, slot));
        }
        let ep = ((t.control >> 16) & 31) as usize;
        match kind {
            10 => {
                self.drop_endpoints(slot, 1..32);
                self.state.slots[slot] = Slot::default();
                Ok((SUCCESS, slot))
            }
            11..=13 => {
                let previous = self.state.slots[slot].clone();
                let result = self.input_context(t, slot);
                if !matches!(result, Ok(SUCCESS)) {
                    self.state.slots[slot] = previous;
                }
                result.map(|cc| (cc, slot))
            }
            14..=16 => {
                let e = &self.state.slots[slot].endpoints[ep];
                if ep == 0 || e.context[0] & 7 == 0 {
                    return Ok((12, slot));
                }
                // The packets whose time came since the last poll have gone
                // over the bus before the command.
                if kind == 15 && e.iso_next.is_some() {
                    self.serve(slot, ep, false)?;
                }
                let e = &self.state.slots[slot].endpoints[ep];
                // Review usb-2.md F15: a transfer the backend has finished
                // and the poll has not collected yet completes its TD here.
                // The device moved those bytes, so the guest gets them in a
                // Transfer Event ahead of the Stopped event. The control
                // endpoint has no such look: its request is dropped whole.
                if kind == 15 && ep > 1 && e.kicked && e.context[0] & 7 == 1 {
                    self.serve(slot, ep, true)?;
                }
                let e = &mut self.state.slots[slot].endpoints[ep];
                // A halt predating Stop Endpoint or caused by the final
                // transfer above survives the command (xHCI 4.6.9).
                if kind == 15 && e.context[0] & 7 == 2 {
                    return Ok((CONTEXT_ERROR, slot));
                }
                let stopped = if kind == 15 && e.kicked && e.context[0] & 7 == 1 {
                    let mut ring = e.ring;
                    match ring.pop_within(&self.mem, &mut self.reads)? {
                        Pop::Trb(addr, trb) => Some((addr, trb)),
                        Pop::Empty | Pop::Spent => None,
                    }
                } else {
                    None
                };
                match kind {
                    14 if e.context[0] & 7 != 2 => return Ok((CONTEXT_ERROR, slot)),
                    14 => e.context[0] = (e.context[0] & !7) | 3,
                    15 => {
                        e.context[0] = (e.context[0] & !7) | 3;
                        e.kicked = false;
                        e.iso_next = None;
                    }
                    16 if e.context[0] & 7 != 3 => return Ok((CONTEXT_ERROR, slot)),
                    16 => {
                        e.ring = Ring::new(t.parameter);
                        e.kicked = false;
                        e.iso_next = None;
                    }
                    _ => unreachable!(),
                }
                self.store_endpoint(slot, ep)?;
                // The endpoint's transfer state is gone; a backend with
                // in-flight work must not attribute it to the next TD.
                self.drop_endpoints(slot, ep as u8..ep as u8 + 1);
                if let Some((addr, trb)) = stopped {
                    self.transfer_event(
                        (slot, ep),
                        addr,
                        trb.status >> 22,
                        26,
                        trb.length() as u32,
                        false,
                    );
                }
                Ok((SUCCESS, slot))
            }
            17 => {
                let s = &self.state.slots[slot];
                if let Some(device) = routed(&mut self.devices, s.port, s.context[0]) {
                    device.reset();
                }
                // The control endpoint keeps its context, but the request
                // in flight on it is aborted with the rest.
                self.drop_endpoints(slot, 1..32);
                for e in &mut self.state.slots[slot].endpoints[2..] {
                    *e = Endpoint::default();
                }
                self.state.slots[slot].context[3] =
                    (self.state.slots[slot].context[3] & 0x07ff_ff00) | (1 << 27);
                self.store_slot(slot)?;
                Ok((SUCCESS, slot))
            }
            _ => Ok((TRB_ERROR, slot)),
        }
    }
    fn input_context(&mut self, t: Trb, slot: usize) -> Result<u32, DeviceError> {
        let kind = t.kind();
        if kind == 11 && self.state.slots[slot].context[3] >> 27 >= 2 {
            return Ok(CONTEXT_ERROR);
        }
        if kind == 12 && t.control & 0x200 != 0 {
            if self.state.slots[slot].context[3] >> 27 < 2 {
                return Ok(CONTEXT_ERROR);
            }
            self.drop_endpoints(slot, 2..32);
            for ep in &mut self.state.slots[slot].endpoints[2..] {
                *ep = Endpoint::default();
            }
            self.state.slots[slot].context[0] =
                (self.state.slots[slot].context[0] & 0x07ff_ffff) | (1 << 27);
            self.state.slots[slot].context[3] = (2 << 27) | slot as u32;
            self.store_slot(slot)?;
            return Ok(SUCCESS);
        }
        let base = t.parameter & !15;
        base.checked_add(33 * 32).ok_or_else(invalid)?;
        let input = self.load_context(base)?;
        let (drop, add) = (input[0], input[1]);
        if (kind == 11 && (drop != 0 || add != 3))
            || (kind == 12 && (drop & 3 != 0 || add & 2 != 0))
            || (kind == 13 && (drop != 0 || add & !3 != 0))
        {
            return Ok(TRB_ERROR);
        }
        // Validate all endpoint contexts before changing a slot or USB address.
        for ep in 1..32 {
            if add & (1 << ep) != 0 && kind != 13 {
                let ctx = self.load_context(base + ((ep + 1) * 32) as u64)?;
                let endpoint_type = (ctx[1] >> 3) & 7;
                // MaxPStreams (dword 0 bits 10 to 14): streams are not
                // advertised, and a stream context array is not a ring.
                if (ctx[0] >> 10) & 31 != 0
                    || ctx[1] >> 16 == 0
                    || (ep == 1 && endpoint_type != 4)
                    || (ep != 1 && !matches!(endpoint_type, 1 | 2 | 3 | 5 | 6 | 7))
                {
                    return Ok(TRB_ERROR);
                }
            }
        }
        if kind == 11 {
            if add & 3 != 3 || drop != 0 {
                return Ok(TRB_ERROR);
            }
            let context = self.load_context(base + 32)?;
            let port = ((context[1] >> 16) & 255) as usize;
            let route = context[0] & ROUTE;
            // The device behind each hub of the route string, on a port
            // that hub has enabled (xHCI 4.3.3).
            if port == 0 || port > PORTS || routed(&mut self.devices, port, route).is_none() {
                return Ok(4);
            }
            if self.get(PORT + (port - 1) * 16) & 2 == 0 {
                return Ok(4);
            }
            if self.state.slots.iter().enumerate().any(|(i, s)| {
                i != slot
                    && s.enabled
                    && s.context[3] >> 27 >= 1
                    && s.port == port
                    && s.context[0] & ROUTE == route
            }) {
                return Ok(CONTEXT_ERROR);
            }
            self.state.slots[slot].context = context;
            self.state.slots[slot].port = port;
            let bsr = t.control & 0x200 != 0;
            if !bsr {
                let result = routed(&mut self.devices, port, route).unwrap().control(
                    SetupPacket {
                        request_type: 0,
                        request: 5,
                        value: slot as u16,
                        index: 0,
                        length: 0,
                    },
                    &[],
                );
                if !matches!(result, UsbTransfer::Ack(_)) {
                    return Ok(4);
                }
            }
            self.state.slots[slot].context[3] = if bsr {
                1 << 27
            } else {
                (2 << 27) | slot as u32
            };
        } else if self.state.slots[slot].context[3] >> 27 == 0 {
            return Ok(CONTEXT_ERROR);
        }
        {
            for ep in 1..32 {
                // A dropped endpoint, and one an add replaces with a new
                // ring, both end what the backend has in flight for it.
                if drop & (1 << ep) != 0 || (add & (1 << ep) != 0 && kind != 13) {
                    self.drop_endpoints(slot, ep as u8..ep as u8 + 1);
                }
                if drop & (1 << ep) != 0 {
                    self.state.slots[slot].endpoints[ep] = Endpoint::default();
                }
                if add & (1 << ep) != 0 {
                    let mut ctx = self.load_context(base + ((ep + 1) * 32) as u64)?;
                    if kind == 13 {
                        let e = &mut self.state.slots[slot].endpoints[ep];
                        e.context[1] = (e.context[1] & 0xffff) | (ctx[1] & 0xffff0000);
                        e.context[4] = ctx[4];
                    } else {
                        if (ctx[0] >> 10) & 31 != 0 {
                            return Ok(TRB_ERROR);
                        }
                        if matches!((ctx[1] >> 3) & 7, 3 | 7) && (ctx[0] >> 16) & 255 > 15 {
                            return Ok(CONTEXT_ERROR);
                        }
                        let ring = Ring::new(u64::from(ctx[2]) | (u64::from(ctx[3]) << 32));
                        ctx[0] = (ctx[0] & !7) | 1;
                        self.state.slots[slot].endpoints[ep] = Endpoint {
                            context: ctx,
                            ring,
                            kicked: false,
                            ..Endpoint::default()
                        };
                    }
                }
            }
            if kind == 12 {
                if add & 1 != 0 {
                    // The route string is Address Device's: Configure
                    // Endpoint takes the hub fields and the context entries
                    // of the slot, never where the device is (xHCI 6.2.2.3).
                    let old = self.state.slots[slot].context[0];
                    self.state.slots[slot].context[0] =
                        (self.load_context(base + 32)?[0] & !ROUTE) | (old & ROUTE);
                }
                self.state.slots[slot].context[3] = (3 << 27) | slot as u32;
            }
            if kind == 13 && add & 1 != 0 {
                let ctx = self.load_context(base + 32)?;
                self.state.slots[slot].context[1] =
                    (self.state.slots[slot].context[1] & 0xffff0000) | (ctx[1] & 0xffff);
                self.state.slots[slot].context[2] = ctx[2];
            }
        }
        self.store_slot(slot)?;
        Ok(SUCCESS)
    }
    /// When the isochronous TD that starts with `trb` is served, for an
    /// endpoint whose timing the controller keeps (xHCI 4.11.2.5). A TD
    /// with SIA takes the interval after the one before it, or the next
    /// boundary when it is the first. One without names its frame. A TD
    /// that follows the one before it is served however late this poll
    /// comes: the guest queued it in time.
    fn iso_time(&mut self, slot: usize, ep: usize, trb: Trb) -> IsoTime {
        let now = self.microframes();
        let endpoint = &mut self.state.slots[slot].endpoints[ep];
        let interval = 1u32 << ((endpoint.context[0] >> 16) & 255).min(15);
        let align = |at: u32| at.wrapping_add(interval - 1) & !(interval - 1);
        let next = endpoint.iso_next;
        let at = if trb.control & (1 << 31) != 0 {
            next.unwrap_or_else(|| align(now.wrapping_add(1)))
        } else {
            let from = next.unwrap_or_else(|| now.wrapping_add(8)) >> 3;
            let ahead = ((trb.control >> 20) & 0x7ff).wrapping_sub(from) & 0x7ff;
            match next {
                _ if ahead >= 0x400 => return IsoTime::Missed,
                // One of the intervals inside the frame that is on.
                Some(next) if ahead == 0 => next,
                _ => align(from.wrapping_add(ahead) << 3),
            }
        };
        if (now.wrapping_sub(at) as i32) < 0 {
            endpoint.iso_next = Some(at);
            return IsoTime::Later;
        }
        endpoint.iso_next = Some(at.wrapping_add(interval));
        IsoTime::Now
    }
    /// When the next packet of a timed isochronous endpoint is due, or when
    /// its ring runs dry: the time for the next `poll`. The guest takes the
    /// time of a completion for the time of the packet. macOS makes the
    /// clock of its sound from that of one packet in each 0.68 s, and a
    /// poll that comes at its own times completes one up to a period late
    /// (card #3430, stop G1940).
    pub fn iso_due(&self) -> Option<Instant> {
        if !self.running() {
            return None;
        }
        let microframes = self
            .state
            .slots
            .iter()
            .filter(|slot| slot.enabled)
            .flat_map(|slot| &slot.endpoints)
            .filter(|endpoint| endpoint.kicked && matches!(endpoint.context[0] & 7, 1 | 3))
            .filter_map(|endpoint| endpoint.iso_next)
            .map(|at| at.wrapping_sub(self.state.mfindex) as i32)
            .min()?;
        Some(self.clock + Duration::from_micros(125) * microframes.max(0) as u32)
    }
    /// The ring of a timed isochronous endpoint had no TD at its time: the
    /// guest is told, and the endpoint waits for a doorbell (xHCI 4.10.3.1).
    fn iso_ran_dry(&mut self, slot: usize, ep: usize) {
        let now = self.microframes();
        let target = self.state.slots[slot].context[2] >> 22;
        let endpoint = &mut self.state.slots[slot].endpoints[ep];
        if endpoint
            .iso_next
            .is_none_or(|next| (now.wrapping_sub(next) as i32) < 0)
        {
            return;
        }
        endpoint.iso_next = None;
        endpoint.kicked = false;
        let code = if ep & 1 == 0 {
            RING_UNDERRUN
        } else {
            RING_OVERRUN
        };
        self.transfer_event((slot, ep), 0, target, code, 0, false);
    }
    fn transfers(&mut self, slot: usize, ep: usize) -> Result<Served, DeviceError> {
        self.serve(slot, ep, false)
    }
    /// Serve the TDs of one endpoint. With `stopping`, this is the last
    /// look of a Stop Endpoint command at the TD at the dequeue pointer:
    /// the backend is asked through `endpoint_stopped` for a transfer that
    /// has finished already. A stop drains completed iso TDs but starts none.
    fn serve(&mut self, slot: usize, ep: usize, stopping: bool) -> Result<Served, DeviceError> {
        // Cover two milliseconds at eight service intervals per millisecond.
        // The speculative cursor never advances the guest dequeue pointer.
        const ISO_WINDOW: usize = 16;
        let mut ahead = None;
        let mut queued = 0;
        let mut seen = Vec::new();
        for _ in 0..BUDGET {
            // A stop reports what the backend holds whatever is queued:
            // the command drops that result otherwise.
            if !stopping && self.state.interrupters[self.interrupter].pending.len() >= BUDGET {
                break;
            }
            if self.reads == 0 {
                return Ok(Served::Spent);
            }
            // A TD walked from a whole poll's reads gets no more by waiting.
            let whole = self.reads == POLL_READS;
            let mut cut = false;
            let endpoint = &self.state.slots[slot].endpoints[ep];
            if !self.state.slots[slot].enabled || !matches!(endpoint.context[0] & 7, 1 | 3) {
                break;
            }
            let interrupt = matches!((endpoint.context[1] >> 3) & 7, 3 | 7);
            let interval = (endpoint.context[0] >> 16) & 15;
            let max_packet = endpoint.context[1] >> 16;
            let mut ring = ahead.unwrap_or(endpoint.ring);
            let mut td = Vec::new();
            let control = ep == 1;
            let mut finished = false;
            for _ in 0..BUDGET {
                let (addr, t) = match ring.pop_within(&self.mem, &mut self.reads)? {
                    Pop::Trb(addr, t) => (addr, t),
                    Pop::Empty => break,
                    Pop::Spent => {
                        cut = true;
                        break;
                    }
                };
                td.push((addr, t));
                if (control && t.kind() == 4 && t.control & 16 == 0)
                    || (!control && t.control & 16 == 0)
                    || t.kind() == 7
                {
                    finished = true;
                    break;
                }
            }
            if cut && !(whole && !td.is_empty()) {
                return Ok(Served::Cut);
            }
            if td.is_empty() {
                if !stopping {
                    self.iso_ran_dry(slot, ep);
                }
                break;
            }
            if !finished {
                if stopping || ahead.is_some() {
                    break;
                }
                // An unfinished TD waits for the guest to queue the rest,
                // unless it is longer than the controller walks at all: in
                // TRBs, or in the reads of one whole poll.
                if td.len() < BUDGET && !cut {
                    break;
                }
                let context = endpoint.context[0];
                self.transfer_event(
                    (slot, ep),
                    td[0].0,
                    td[0].1.status >> 22,
                    TRB_ERROR,
                    0,
                    false,
                );
                self.state.slots[slot].endpoints[ep].context[0] = (context & !7) | 2;
                self.store_endpoint(slot, ep)?;
                break;
            }
            let setup = if control && td[0].1.kind() == 2 {
                Some(SetupPacket::from_bytes(td[0].1.parameter.to_le_bytes()))
            } else {
                None
            };
            let input = setup.map_or(ep & 1 != 0, |s| s.request_type & 0x80 != 0);
            let mut buffers = Vec::new();
            let mut length = 0usize;
            let mut valid = true;
            for &(addr, t) in &td {
                if (t.status >> 22) as usize >= INTERRUPTERS {
                    valid = false;
                }
                let data = if control {
                    t.kind() == 3 || t.kind() == 1
                } else {
                    // Normal and Isoch TRBs carry the data of a TD.
                    t.kind() == 1 || t.kind() == 5
                };
                if data {
                    length = length.saturating_add(t.length());
                    if t.control & 64 != 0 && (input || t.length() > 8) {
                        valid = false;
                    }
                    buffers.push((addr, t));
                } else if !matches!(t.kind(), 2 | 4 | 7 | 8) {
                    valid = false;
                }
            }
            if control {
                if setup.is_some() {
                    if td[0].1.control & 64 == 0 || td[0].1.length() != 8 {
                        valid = false;
                    }
                } else if !td.iter().all(|(_, t)| matches!(t.kind(), 4 | 7 | 8)) {
                    valid = false;
                }
            }
            if length > 1024 * 1024 {
                valid = false;
            }
            let bus_transfer = control || !td.iter().all(|(_, t)| matches!(t.kind(), 7 | 8));
            if stopping && (!valid || control || !bus_transfer) {
                break;
            }
            // The service interval paces new transactions. A stop starts
            // none.
            if !stopping && interrupt && bus_transfer && endpoint.service_remaining() != 0 {
                break;
            }
            let (port, route) = (
                self.state.slots[slot].port,
                self.state.slots[slot].context[0],
            );
            let address = ((ep / 2) as u8) | if input { 0x80 } else { 0 };
            let enabled = valid && port != 0 && self.get(PORT + (port - 1) * 16) & 2 != 0;
            let iso = !control && matches!((endpoint.context[1] >> 3) & 7, 1 | 5);
            if ahead.is_some() {
                // Bound extra buffering and never enqueue the same ring entry twice.
                if !enabled || td[0].1.kind() != 5 || length > 65536 || seen.contains(&td[0].0) {
                    break;
                }
                if seen.len() < queued {
                    seen.push(td[0].0);
                    ahead = Some(ring);
                    continue;
                }
            }
            let timed = iso
                && enabled
                && td[0].1.kind() == 5
                && routed(&mut self.devices, port, route).is_some_and(|d| d.timed_iso());
            let missed = if timed && !stopping {
                match self.iso_time(slot, ep, td[0].1) {
                    IsoTime::Later => break,
                    IsoTime::Now => false,
                    IsoTime::Missed => true,
                }
            } else {
                false
            };
            let pending = if ahead.is_none()
                && enabled
                && !timed
                && !input
                && !stopping
                && (setup.is_some() || (!control && bus_transfer))
            {
                routed(&mut self.devices, port, route).and_then(|d| d.poll_out(address))
            } else {
                None
            };
            let mut data = Vec::new();
            if enabled && !timed && !input && !stopping && pending.is_none() {
                for &(_, t) in &buffers {
                    if t.control & 64 != 0 {
                        data.extend_from_slice(&t.parameter.to_le_bytes()[..t.length()]);
                    } else {
                        let start = data.len();
                        data.resize(start + t.length(), 0);
                        t.parameter
                            .checked_add(t.length() as u64)
                            .ok_or_else(invalid)?;
                        self.mem.dma_read(t.parameter, &mut data[start..])?;
                    }
                }
            }
            if ahead.is_some() {
                if !routed(&mut self.devices, port, route)
                    .is_some_and(|d| d.queue_iso(address, &data, length))
                {
                    break;
                }
                seen.push(td[0].0);
                if seen.len() == ISO_WINDOW {
                    break;
                }
                ahead = Some(ring);
                continue;
            }
            let outcome = if let Some(result) = pending {
                result
            } else if !enabled {
                UsbTransfer::Stall
            } else if stopping {
                routed(&mut self.devices, port, route)
                    .map_or(UsbTransfer::Nak, |d| d.endpoint_stopped(address))
            } else if let Some(d) = routed(&mut self.devices, port, route) {
                if let Some(s) = setup {
                    d.control(s, &data)
                } else if control {
                    // UsbDevice::control completes the USB request atomically. xHCI
                    // 4.11.2.2 permits the guest to queue Status after the data event.
                    UsbTransfer::Ack(vec![])
                } else if !bus_transfer {
                    UsbTransfer::Ack(vec![])
                } else {
                    if missed {
                        UsbTransfer::Nak
                    } else if timed && !input {
                        let mut data = TdData {
                            mem: &self.mem,
                            trbs: &buffers,
                            offset: 0,
                        };
                        d.iso_out(address, length, &mut data)?
                    } else if td.iter().any(|(_, t)| t.kind() == 5) {
                        // One isochronous TD is the data of one service
                        // interval, whatever the endpoint's packet size.
                        d.transfer_iso(address, &data, length, max_packet)
                    } else {
                        d.transfer(address, &data, length)
                    }
                }
            } else {
                UsbTransfer::Stall
            };
            if interrupt && bus_transfer && !stopping {
                // xHCI 6.2.3.6: one interrupt transaction per 2^Interval microframes.
                let endpoint = &mut self.state.slots[slot].endpoints[ep];
                endpoint.service_counter = 1 << interval;
                endpoint.service_clock = Instant::now();
            }
            let (cc, actual) = match outcome {
                _ if missed => (MISSED_SERVICE, 0),
                // The interval is over: a timed device moved nothing in it.
                UsbTransfer::Nak if timed && !stopping => (SUCCESS, 0),
                UsbTransfer::Nak if iso && !stopping && td[0].1.kind() == 5 => {
                    queued =
                        routed(&mut self.devices, port, route).map_or(0, |d| d.iso_depth(address));
                    if queued == 0 || queued >= ISO_WINDOW {
                        break;
                    }
                    seen.push(td[0].0);
                    ahead = Some(ring);
                    continue;
                }
                UsbTransfer::Nak => break,
                UsbTransfer::Babble => (BABBLE, 0),
                UsbTransfer::TransactionError => (USB_TRANSACTION_ERROR, 0),
                UsbTransfer::Out(actual) => (SUCCESS, actual.min(length)),
                UsbTransfer::Stall => (if valid { STALL } else { TRB_ERROR }, 0),
                UsbTransfer::Ack(bytes) => {
                    let actual = if input {
                        bytes.len().min(length)
                    } else {
                        length
                    };
                    if input {
                        let mut offset = 0;
                        for &(_, t) in &buffers {
                            let n = t.length().min(actual - offset);
                            write(&self.mem, t.parameter, &bytes[offset..offset + n])?;
                            offset += n;
                        }
                    }
                    (SUCCESS, actual)
                }
            };
            self.state.slots[slot].endpoints[ep].ring = ring;
            if cc != SUCCESS {
                if !iso || !valid {
                    self.state.slots[slot].endpoints[ep].context[0] =
                        (self.state.slots[slot].endpoints[ep].context[0] & !7) | 2;
                    self.state.slots[slot].endpoints[ep].kicked = false;
                }
                self.transfer_event(
                    (slot, ep),
                    td[0].0,
                    td[0].1.status >> 22,
                    cc,
                    length as u32,
                    false,
                );
            } else {
                self.state.slots[slot].endpoints[ep].context[0] =
                    (self.state.slots[slot].endpoints[ep].context[0] & !7) | 1;
                let mut remaining = actual;
                let mut short_reported = false;
                for &(addr, t) in &td {
                    let is_data = buffers.iter().any(|(p, _)| *p == addr);
                    let n = if is_data {
                        t.length().min(remaining)
                    } else {
                        0
                    };
                    let short = is_data && n < t.length();
                    remaining -= n;
                    let event_data = t.kind() == 7;
                    if t.control & 32 != 0 || (short && t.control & 4 != 0 && !short_reported) {
                        let code = if short { 13 } else { SUCCESS };
                        let residual = if event_data {
                            actual as u32
                        } else if is_data {
                            (t.length() - n) as u32
                        } else {
                            0
                        };
                        self.transfer_event(
                            (slot, ep),
                            if event_data { t.parameter } else { addr },
                            t.status >> 22,
                            code,
                            residual,
                            event_data,
                        );
                        if short {
                            short_reported = true;
                        }
                    }
                }
            }
            self.store_endpoint(slot, ep)?;
            if !valid || !self.running() || (!iso && (cc != SUCCESS || stopping)) {
                break;
            }
        }
        Ok(Served::Idle)
    }
    fn transfer_event(
        &mut self,
        endpoint: (usize, usize),
        pointer: u64,
        target: u32,
        cc: u32,
        residual: u32,
        event_data: bool,
    ) {
        let (slot, ep) = endpoint;
        let previous = self.interrupter;
        self.interrupter = if (target as usize) < INTERRUPTERS {
            target as usize
        } else {
            0
        };
        self.event(Trb {
            parameter: pointer,
            status: (cc << 24) | (residual & 0xff_ffff),
            control: (32 << 10)
                | ((slot as u32) << 24)
                | ((ep as u32) << 16)
                | (u32::from(event_data) << 2),
        });
        self.interrupter = previous;
    }
    /// Tell a guest that asked for it that MFINDEX went back to 0, which it
    /// does each 2.048 s (xHCI 4.14.2). A guest that counts frames from the
    /// register alone cannot see it: macOS ends the stream of a sound
    /// device there (card #3409, stop G1890). After a long pause of the
    /// machine one event stands for all the wraps that nobody saw.
    fn report_wrap(&mut self) {
        let wraps = self.microframes() >> MFINDEX_BITS;
        if wraps == self.state.wraps {
            return;
        }
        self.state.wraps = wraps;
        if self.get(CMD) & CMD_WRAP_EVENT != 0 {
            self.event(Trb {
                parameter: 0,
                status: SUCCESS << 24,
                control: 39 << 10,
            });
        }
    }
    /// Let `count` microframes pass.
    #[cfg(test)]
    pub(super) fn pass_microframes(&mut self, count: u32) {
        self.state.mfindex = self.state.mfindex.wrapping_add(count);
    }
    /// The microframe index of the guest's MFINDEX register.
    fn microframe(&self) -> u32 {
        self.microframes() & ((1 << MFINDEX_BITS) - 1)
    }
    /// The same count, which does not wrap each two seconds.
    fn microframes(&self) -> u32 {
        self.state.mfindex.wrapping_add(if self.get(CMD) & 1 != 0 {
            (self.clock.elapsed().as_micros() / 125) as u32
        } else {
            0
        })
    }
    fn read_reg(&self, off: usize) -> u32 {
        match off {
            0 => 0x01000040,
            4 => ((self.ports() as u32) << 24) | ((self.interrupters() as u32) << 8) | SLOTS as u32,
            8 => 0x4f,
            // Streams are optional and are not advertised by this controller.
            0x10 => 0x00080001,
            0x14 => 0x2000,
            0x18 => 0x1000,
            0x20 => 0x02000402,
            0x24 | 0x34 => 0x20425355,
            // The USB 2 ports: their count above the first one's number.
            0x28 if self.type_c => 0x101,
            0x28 => 0x405,
            0x30 => 0x03000002,
            0x38 if self.type_c => 0x102,
            0x38 => 0x401,
            0x48 => 1,
            CRCR => (self.get(CRCR) & !0xe) | if self.state.command_running { 8 } else { 0 },
            ERDP => {
                (self.get(ERDP) & !8)
                    | (u32::from(self.state.interrupters[self.interrupter].ehb) << 3)
            }
            0x1000 => self.microframe(),
            IMOD => (self.get(IMOD) & 0xffff) | (self.moderation_counter() << 16),
            // Warm Port Reset reads 0 (xHCI 5.4.8); the register keeps it
            // while a warm reset runs.
            x if (PORT..PORT + PORTS * 16).contains(&x) && (x - PORT).is_multiple_of(16) => {
                self.get(off) & !(1 << 31)
            }
            _ => self.get(off),
        }
    }
    fn write_port(&mut self, off: usize, v: u32, mask: u32) {
        let p = (off - PORT) / 16;
        if !(off - PORT).is_multiple_of(16) {
            if (off - PORT) % 16 == 4 {
                self.set(off, (self.get(off) & !mask) | (v & mask));
            }
            return;
        }
        let old = self.get(off);
        let mut value = old & !(v & 0xfe0000);
        if v & 2 != 0 {
            value &= !2;
        }
        // PPC is zero, so port power is always on.
        let rw = mask & (7 << 25);
        value = (value & !rw) | (v & rw);
        if v & (1 << 16) != 0 {
            value = (value & !(15 << 5)) | (v & (15 << 5));
            if value & (15 << 5) != old & (15 << 5) {
                value |= 1 << 22;
            }
        }
        if old & (1 << 4) != 0 {
            // A reset that runs takes no second one.
        } else if v & ((1 << 4) | (1 << 31)) != 0 && self.devices[p].is_some() {
            // The devices behind a hub in the port are found through its
            // enabled ports, which its reset turns off: drop first.
            self.drop_port(p + 1);
            if let Some(d) = &mut self.devices[p] {
                d.reset();
            }
            if self.port_reset_time.is_zero() {
                value = (value & !((15 << 5) | (1 << 4) | (1 << 31))) | 2;
                value |= if v & (1 << 31) != 0 { 1 << 19 } else { 1 << 21 };
            } else {
                // The port is disabled while its reset runs (xHCI 4.19.1.1).
                value = (value & !(2 | (1 << 31))) | (1 << 4) | (v & (1 << 31));
                self.port_resets[p] = Some(Instant::now());
            }
        }
        self.set(off, value);
        if (value & 0xfe0000) & !(old & 0xfe0000) != 0 {
            self.port_event(p);
        }
    }
    fn write_reg(&mut self, off: usize, v: u32, mask: u32) {
        let merged = (self.get(off) & !mask) | (v & mask);
        match off {
            CMD => {
                if v & 2 != 0 {
                    self.reset_devices();
                    let pci = self.state.pci;
                    let msix = self.state.regs[MSIX / 4..MSIX / 4 + INTERRUPTERS * 4].to_vec();
                    self.state = Self::initial_state();
                    self.state.pci = pci;
                    self.state.regs[MSIX / 4..MSIX / 4 + INTERRUPTERS * 4].copy_from_slice(&msix);
                    self.reset_ports();
                    self.clock = Instant::now();
                    self.state.interrupters[self.interrupter].moderation_clock = Instant::now();
                    self.update_interrupts();
                    return;
                }
                if self.get(STS) & 1 != 0 {
                    // Each is over at once: its status bit reads 0.
                    if v & CMD_SAVE != 0 {
                        self.save_controller();
                    }
                    if v & CMD_RESTORE != 0 {
                        self.restore_controller();
                    }
                }
                let mf = self.microframes();
                self.set(CMD, merged & 0xc0d);
                self.state.mfindex = mf;
                self.clock = Instant::now();
                self.set(STS, (self.get(STS) & !1) | u32::from(merged & 1 == 0));
                if merged & 1 == 0 {
                    self.state.command_running = false;
                }
                self.poll();
                self.update_interrupts();
            }
            STS => {
                self.set(STS, self.get(STS) & !(v & 0x41c));
                self.update_interrupt();
            }
            CRCR => {
                if v & 6 != 0 && self.state.command_running {
                    log::trace!(
                        "{}: command ring stop/abort {v:#x} at {:#x}",
                        self.id,
                        self.state.command.pointer
                    );
                    self.state.command_running = false;
                    self.event(Trb {
                        parameter: self.state.command.pointer,
                        status: 24 << 24,
                        control: 33 << 10,
                    });
                } else if !self.state.command_running {
                    self.set(off, merged & !0x3e);
                    self.state.command = Ring::new(self.get64(CRCR));
                }
            }
            x if x == CRCR + 4 => {
                if !self.state.command_running {
                    self.set(off, merged);
                    // A split CRCR write can stop the ring with its low
                    // dword before its high dword arrives. Update only
                    // the upper address bits so that restart retains the
                    // current dequeue position and consumer cycle.
                    let low = self.state.command.pointer & u64::from(u32::MAX);
                    self.state.command.pointer = low | (u64::from(merged) << 32);
                }
            }
            DCBAAP => self.set(off, merged & !63),
            x if x == DCBAAP + 4 => self.set(off, merged),
            CONFIG => self.set(off, (merged & 255).min(SLOTS as u32)),
            IMAN => {
                self.set(off, ((self.get(off) & 1) & !(v & 1)) | (merged & 2));
                if v & 1 != 0 {
                    self.state.interrupters[self.interrupter].interrupt_sent = false;
                }
                self.update_interrupt();
            }
            IMOD => {
                let current = self.read_reg(IMOD);
                let merged = (current & !mask) | (v & mask);
                self.set(IMOD, merged & 0xffff);
                self.state.interrupters[self.interrupter].moderation_counter = merged >> 16;
                self.state.interrupters[self.interrupter].moderation_clock = Instant::now();
                self.update_interrupt();
            }
            ERSTSZ => self.set(off, merged & 0xffff),
            ERSTBA => {
                self.set(off, merged & !63);
                self.reset_event_ring();
            }
            x if x == ERSTBA + 4 => {
                self.set(off, merged);
                self.reset_event_ring();
            }
            ERDP => {
                let old = self.get64(ERDP);
                self.set(off, merged & !15);
                if v & 8 != 0 {
                    self.state.interrupters[self.interrupter].ehb = false;
                    self.state.interrupters[self.interrupter].interrupt_sent = false;
                }
                if self.acknowledge_events(old, self.get64(ERDP)).is_err() {
                    self.dma_error();
                }
                log::trace!(
                    target: "vmlab_hv_devices::usb::xhci::irq",
                    "{}: ERDP {old:#x} -> {:#x}, EHB clear {}, used {}",
                    self.id,
                    self.get64(ERDP),
                    v & 8 != 0,
                    self.state.interrupters[self.interrupter].event_used
                );
                self.update_interrupt();
            }
            x if x == ERDP + 4 => {
                let old = self.get64(ERDP);
                self.set(off, merged);
                if self.acknowledge_events(old, self.get64(ERDP)).is_err() {
                    self.dma_error();
                }
            }
            x if (PORT..PORT + PORTS * 16).contains(&x) => self.write_port(off, v, mask),
            x if (0x2000..0x2000 + (SLOTS + 1) * 4).contains(&x) => {
                if !self.running() {
                    return;
                }
                let slot = (off - 0x2000) / 4;
                if slot == 0 {
                    log::trace!(
                        "{}: command doorbell at {:#x}",
                        self.id,
                        self.state.command.pointer
                    );
                    self.state.command_running = true;
                } else {
                    let ep = (v & 255) as usize;
                    if ep == 0 || ep > 31 || v >> 16 != 0 {
                        return;
                    }
                    self.state.slots[slot].endpoints[ep].kicked = true;
                }
                self.poll();
            }
            x if (MSIX..MSIX + 16).contains(&x) => {
                self.set(off, if off == MSIX + 12 { merged & 1 } else { merged });
                self.update_interrupt();
            }
            _ => {}
        }
    }
    /// Controller Save State (xHCI 4.23.2, card #3105), before a guest puts
    /// its machine to sleep. The slots, their endpoints and the ports stay
    /// as they are, since the model loses no power.
    fn save_controller(&mut self) {
        let places = self.state.interrupters.iter().map(|i| EventPlace {
            segment: i.event_segment,
            index: i.event_index,
            cycle: i.event_cycle,
        });
        self.state.saved = Some(places.collect());
        self.set(STS, self.get(STS) & !STS_RESTORE_ERROR);
    }
    /// Controller Restore State, after the wake. The guest has written the
    /// registers again, and the write of an event ring's table put the ring
    /// at its start: it goes on where it was, with the events that the guest
    /// has not taken yet. With nothing saved, or a ring that does not hold
    /// its place, this is a restore error, and the guest starts the
    /// controller anew.
    fn restore_controller(&mut self) {
        let places = self.state.saved.take();
        let restored = places.is_some_and(|places| {
            let previous = self.interrupter;
            let all = places.iter().enumerate().all(|(index, place)| {
                self.interrupter = index;
                self.restore_event_ring(*place).is_some()
            });
            self.interrupter = previous;
            all
        });
        let status = self.get(STS) & !STS_RESTORE_ERROR;
        self.set(
            STS,
            if restored {
                status
            } else {
                status | STS_RESTORE_ERROR
            },
        );
    }
    /// Put the event ring of the selected interrupter at `place`.
    fn restore_event_ring(&mut self, place: EventPlace) -> Option<()> {
        let segments = self.segments().ok()?;
        let used = if segments.is_empty() {
            0 // No ring: the interrupter is not in use.
        } else {
            let &(_, size) = segments.get(place.segment)?;
            if place.index >= size {
                return None;
            }
            let before = |n: usize| {
                segments[..n]
                    .iter()
                    .map(|(_, n)| *n as usize)
                    .sum::<usize>()
            };
            let next = before(place.segment) + place.index as usize;
            let dequeue = self.get64(ERDP) & !15;
            let taken = segments.iter().enumerate().find_map(|(n, &(base, size))| {
                let index = dequeue.checked_sub(base)? / 16;
                (index < u64::from(size)).then(|| before(n) + index as usize)
            })?;
            let capacity = before(segments.len());
            (next + capacity - taken) % capacity
        };
        let interrupter = &mut self.state.interrupters[self.interrupter];
        interrupter.event_segment = place.segment;
        interrupter.event_index = place.index;
        interrupter.event_cycle = place.cycle;
        interrupter.event_used = used;
        Some(())
    }
    fn reset_event_ring(&mut self) {
        self.state.interrupters[self.interrupter].event_segment = 0;
        self.state.interrupters[self.interrupter].event_index = 0;
        self.state.interrupters[self.interrupter].event_cycle = true;
        self.state.interrupters[self.interrupter].event_used = 0;
    }
}

impl BusDevice for XhciController {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        data.fill(0);
        let Ok(mut offset) = usize::try_from(offset) else {
            return;
        };
        let mut copied = 0;
        while copied < data.len() && offset < BAR_SIZE as usize {
            let reg = self.select_bank(offset & !3);
            let bytes = self.read_reg(reg).to_le_bytes();
            self.interrupter = 0;
            let n = (4 - (offset & 3)).min(data.len() - copied);
            data[copied..copied + n].copy_from_slice(&bytes[offset & 3..(offset & 3) + n]);
            offset += n;
            copied += n;
        }
    }
    fn write(&mut self, offset: u64, data: &[u8]) {
        let Ok(mut offset) = usize::try_from(offset) else {
            return;
        };
        let mut data = data;
        while !data.is_empty() && offset < BAR_SIZE as usize {
            let n = (4 - (offset & 3)).min(data.len());
            let mut v = 0u32;
            let mut mask = 0u32;
            for (i, b) in data[..n].iter().enumerate() {
                let shift = ((offset & 3) + i) * 8;
                v |= u32::from(*b) << shift;
                mask |= 255 << shift;
            }
            let reg = self.select_bank(offset & !3);
            self.write_reg(reg, v, mask);
            self.interrupter = 0;
            offset += n;
            data = &data[n..];
        }
    }
}

impl PciDevice for XhciController {
    fn config_read(&mut self, reg: usize) -> u32 {
        if (64..1024).contains(&reg) {
            return 0;
        }
        reg.checked_mul(4)
            .and_then(|off| self.state.pci.get(off..off.checked_add(4)?))
            .map_or(u32::MAX, |b| u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn config_write(&mut self, reg: usize, offset: u64, data: &[u8]) {
        let Some(start) = reg
            .checked_mul(4)
            .and_then(|r| r.checked_add(usize::try_from(offset).ok()?))
        else {
            return;
        };
        for (i, &b) in data.iter().enumerate() {
            let Some(off) = start.checked_add(i).filter(|&off| off < 256) else {
                break;
            };
            let mask = match off {
                4 => 7,
                5 => 5,
                0xc | 0xd | 0x3c => 255,
                0x10 => 0,
                0x11 => 0xc0,
                0x12..=0x17 => 255,
                0x93 => 0xc0,
                _ => 0,
            };
            self.state.pci[off] = (self.state.pci[off] & !mask) | (b & mask);
        }
        for index in 0..INTERRUPTERS {
            self.interrupter = index;
            self.update_interrupt();
        }
        self.interrupter = 0;
    }
    fn bars(&self) -> Vec<BarInfo> {
        vec![BarInfo {
            index: 0,
            size: self.bar_size,
            kind: BarKind::Mmio64 {
                prefetchable: false,
            },
        }]
    }
    fn bar_read(&mut self, bar: u8, offset: u64, data: &mut [u8]) {
        if bar == 0 {
            self.read(offset, data);
        } else {
            data.fill(0xff);
        }
    }
    fn bar_write(&mut self, bar: u8, offset: u64, data: &[u8]) {
        if bar == 0 {
            self.write(offset, data);
        }
    }
}

impl Snapshot for XhciController {
    fn state_id(&self) -> String {
        self.id.clone()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let s = &self.state;
        let mut w = Writer(b"VHVXHC05".to_vec());
        let now = self.microframes();
        w.bytes(&s.pci);
        for &v in &s.regs {
            w.u64(u64::from(v));
        }
        s.command.save(&mut w);
        w.u64(u64::from(s.command_running));
        for slot in &s.slots {
            w.u64(u64::from(slot.enabled));
            w.u64(slot.port as u64);
            for &v in &slot.context {
                w.u64(u64::from(v));
            }
            for ep in &slot.endpoints {
                for &v in &ep.context {
                    w.u64(u64::from(v));
                }
                ep.ring.save(&mut w);
                w.u64(u64::from(ep.kicked));
                w.u64(u64::from(ep.service_remaining()));
                w.u64(u64::from(ep.iso_next.is_some()));
                if let Some(next) = ep.iso_next {
                    let ahead = (next.wrapping_sub(now) as i32).clamp(-ISO_AHEAD, ISO_AHEAD);
                    w.u64((ahead + ISO_AHEAD) as u64);
                }
            }
        }
        w.u64(u64::from(self.microframe()));
        for intr in &s.interrupters {
            w.u64(intr.event_segment as u64);
            w.u64(u64::from(intr.event_index));
            w.u64(u64::from(intr.event_cycle));
            w.u64(intr.event_used as u64);
            w.u64(intr.pending.len() as u64);
            for t in &intr.pending {
                w.u64(t.parameter);
                w.u64(u64::from(t.status));
                w.u64(u64::from(t.control));
            }
            w.u64(u64::from(intr.ehb));
            w.u64(u64::from(intr.interrupt_sent));
            let elapsed =
                (intr.moderation_clock.elapsed().as_nanos() / 250).min(u128::from(u32::MAX)) as u32;
            w.u64(u64::from(intr.moderation_counter.saturating_sub(elapsed)));
        }
        w.u64(u64::from(s.saved.is_some()));
        for place in s.saved.iter().flatten() {
            w.u64(place.segment as u64);
            w.u64(u64::from(place.index));
            w.u64(u64::from(place.cycle));
        }
        for d in &self.devices {
            w.u64(u64::from(d.is_some()));
            if let Some(d) = d {
                w.bytes(d.state_id().as_bytes());
                w.bytes(&d.save_state()?);
            }
        }
        Ok(w.0)
    }
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let mut r = Reader(bytes);
        let version = r.take(8)?;
        // 03 added what is left of an endpoint's service interval, 04 what
        // Controller Save State kept, 05 the time of the next isochronous TD.
        let version = match version {
            b"VHVXHC02" => 2,
            b"VHVXHC03" => 3,
            b"VHVXHC04" => 4,
            b"VHVXHC05" => 5,
            _ => return Err(invalid()),
        };
        let mut state = Self::initial_state();
        state.pci = r.bytes(256)?.try_into().map_err(|_| invalid())?;
        for v in &mut state.regs {
            *v = r.u32()?;
        }
        state.command = Ring::restore(&mut r)?;
        state.command_running = r.bool()?;
        for slot in &mut state.slots {
            slot.enabled = r.bool()?;
            slot.port = usize::try_from(r.u64()?).map_err(|_| invalid())?;
            if slot.port > PORTS {
                return Err(invalid());
            }
            for v in &mut slot.context {
                *v = r.u32()?;
            }
            for ep in &mut slot.endpoints {
                for v in &mut ep.context {
                    *v = r.u32()?;
                }
                ep.ring = Ring::restore(&mut r)?;
                ep.kicked = r.bool()?;
                if version >= 3 {
                    ep.service_counter = r.u32()?;
                    if ep.service_counter > 32768 {
                        return Err(invalid());
                    }
                }
                if version >= 5 && r.bool()? {
                    // From the frame index, which is read below.
                    let ahead = r.u32()?;
                    if ahead > 2 * ISO_AHEAD as u32 {
                        return Err(invalid());
                    }
                    ep.iso_next = Some(ahead.wrapping_sub(ISO_AHEAD as u32));
                }
                if matches!((ep.context[1] >> 3) & 7, 3 | 7) && (ep.context[0] >> 16) & 255 > 15 {
                    return Err(invalid());
                }
            }
        }
        state.mfindex = r.u32()? & 0x3fff;
        for ep in state.slots.iter_mut().flat_map(|s| &mut s.endpoints) {
            ep.iso_next = ep.iso_next.map(|ahead| state.mfindex.wrapping_add(ahead));
        }
        for intr in &mut state.interrupters {
            intr.event_segment = usize::try_from(r.u64()?).map_err(|_| invalid())?;
            intr.event_index = r.u32()?;
            intr.event_cycle = r.bool()?;
            intr.event_used = usize::try_from(r.u64()?).map_err(|_| invalid())?;
            if intr.event_segment >= 16 || intr.event_index >= 4096 || intr.event_used > 65536 {
                return Err(invalid());
            }
            let count = r.u64()?;
            if count > 4096 {
                return Err(invalid());
            }
            for _ in 0..count {
                intr.pending.push_back(Trb {
                    parameter: r.u64()?,
                    status: r.u32()?,
                    control: r.u32()?,
                });
            }
            intr.ehb = r.bool()?;
            intr.interrupt_sent = r.bool()?;
            intr.moderation_counter = r.u32()?;
            if intr.moderation_counter > 0xffff {
                return Err(invalid());
            }
        }
        if version >= 4 && r.bool()? {
            let mut places = Vec::with_capacity(INTERRUPTERS);
            for _ in 0..INTERRUPTERS {
                let place = EventPlace {
                    segment: usize::try_from(r.u64()?).map_err(|_| invalid())?,
                    index: r.u32()?,
                    cycle: r.bool()?,
                };
                if place.segment >= 16 || place.index >= 4096 {
                    return Err(invalid());
                }
                places.push(place);
            }
            state.saved = Some(places);
        }
        let mut device_states = Vec::new();
        for d in &self.devices {
            if r.bool()? != d.is_some() {
                return Err(DeviceError::State("USB snapshot topology differs".into()));
            }
            if let Some(d) = d {
                if r.bytes(4096)? != d.state_id().as_bytes() {
                    return Err(DeviceError::State("USB snapshot backend differs".into()));
                }
                device_states.push(Some(r.bytes(16 * 1024 * 1024)?.to_vec()));
            } else {
                device_states.push(None);
            }
        }
        r.end()?;
        let previous: Vec<_> = self
            .devices
            .iter()
            .map(|d| d.as_ref().map(|d| d.save_state()).transpose())
            .collect::<Result<_, _>>()?;
        for (p, bytes) in device_states.iter().enumerate() {
            if let (Some(d), Some(bytes)) = (&mut self.devices[p], bytes)
                && let Err(error) = d.restore_state(bytes)
            {
                for (d, bytes) in self.devices.iter_mut().zip(&previous) {
                    if let (Some(d), Some(bytes)) = (d, bytes) {
                        d.restore_state(bytes)?;
                    }
                }
                return Err(error);
            }
        }
        self.state = state;
        self.clock = Instant::now();
        for index in 0..INTERRUPTERS {
            self.interrupter = index;
            self.update_interrupt();
        }
        self.interrupter = 0;
        Ok(())
    }
}

/// The route string of a Slot Context's first dword: a hub's downstream
/// port for each tier below the root port, four bits each (xHCI 8.9).
const ROUTE: u32 = 0xf_ffff;

/// The device that root port `port` (one-based) and the route string in
/// `route` (a Slot Context's first dword) name: the device in the root
/// port, or the one behind its hubs, each on an enabled port of the hub
/// above it (xHCI 4.3.3; asahi Z17's F2). None for an empty or disabled
/// place.
fn routed(
    devices: &mut [Option<Box<dyn UsbDevice>>],
    port: usize,
    route: u32,
) -> Option<&mut (dyn UsbDevice + 'static)> {
    let mut device: &mut (dyn UsbDevice + 'static) =
        devices.get_mut(port.checked_sub(1)?)?.as_mut()?.as_mut();
    let mut route = route & ROUTE;
    while route & 15 != 0 {
        device = device.port_device((route & 15) as u8)?;
        route >>= 4;
    }
    Some(device)
}

/// The USB endpoint address of an xHCI endpoint context index: the control
/// endpoint is address 0, every other index carries its direction bit.
fn endpoint_address(ep: u8) -> u8 {
    if ep == 1 {
        0
    } else {
        (ep / 2) | if ep & 1 == 1 { 0x80 } else { 0 }
    }
}

// xHCI is a single PCI function. Its snapshot includes all root-port devices;
// there is no separate transport-wrapped device section.
impl crate::Resettable for XhciController {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.reset_devices();
        self.state = Self::initial_state();
        self.apply_identity();
        self.interrupter = 0;
        self.reset_ports();
        self.clock = Instant::now();
        self.update_interrupts();
        Ok(())
    }
}

impl PciSnapshot for XhciController {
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
            Err(invalid())
        }
    }
}
