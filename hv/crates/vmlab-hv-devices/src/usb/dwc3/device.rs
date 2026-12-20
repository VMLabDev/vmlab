//! The device half of a DWC3 whose port has a USB host on its cable, and
//! that host (phase macos-m1 MC6p, card #2813): what m1n1's USB gadget
//! drives on a type C port of the Apple M1 machine when the port
//! controller has made the port the data device.
//!
//! Sources read: m1n1 v1.9.9 (W2, MIT), `src/usb_dwc3.c` and
//! `src/usb_dwc3_regs.h`, for what a gadget driver writes and waits on (the
//! register offsets, the endpoint commands, the TRB and the two event
//! layouts, the order of the phases of a control transfer), not copied;
//! the USB 2.0 specification, chapter 9, for the requests of an
//! enumeration and the two descriptors that the host reads.
//!
//! What the model does, and no more (mark D for every choice that no text
//! of ours gives):
//!
//! - `GSNPSID` reads a DWC_usb31, which m1n1 demands of an Apple port
//!   (`0x3331` in the upper half; the release below it is ours).
//! - A device command (`DGCMD`) and an endpoint command (`DEPCMD`) end at
//!   once with status 0. `Start Transfer` takes the TRB that its two
//!   parameters name, through the DART of the port.
//! - The link comes up when the run bit of `DCTL` is set and the port
//!   controller's flag says that the port is the data device of a host
//!   ([`crate::apple::cd321x::Cd321x::device_link`]): the events `USB
//!   Reset` and `Connect Done` go into the event buffer, at high speed.
//!   `DSTS` has the link state 0 with a link and 4 (disconnected) without
//!   one, and the halted bit while the run bit is clear. On a port whose
//!   description gates the wires on the USB 2.0 PHY (MC6q, card #2840) the
//!   link also needs [`crate::apple::atcphy::Usb2Phy::powered`], and on one
//!   that gates them on the eUSB2 repeater (MC6s, card #2857)
//!   [`crate::apple::cd321x::Cd321x::repeater`].
//! - The host on the cable ([`Host`]) then enumerates the device: the
//!   device descriptor, an address, the device descriptor again, the
//!   configuration descriptor in two reads, and the first configuration.
//!   It reads no string and opens no interface, so no transfer of a bulk
//!   or an interrupt endpoint ever ends. Each control transfer is three
//!   TRBs of the driver: the setup, which the model fills and completes;
//!   the data, which it reads from the driver's buffer; the status. After
//!   each it sends `XferComplete`, and `XferNotReady` for the next phase.
//! - A stall of the control endpoint, a descriptor that is no descriptor,
//!   or an address that the driver did not write into `DCFG` ends the
//!   enumeration with its reason ([`Enumeration::Failed`]).
//!
//! The host is a fake inside the model: nothing of the machine that runs
//! vmlab-hv is opened. Its progress is not in a snapshot: a restored
//! machine has the registers, and its host starts over at the next link.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::BusMemory;

pub(super) const GEVNTADRLO: u64 = 0xc400;
pub(super) const GEVNTADRHI: u64 = 0xc404;
pub(super) const GEVNTSIZ: u64 = 0xc408;
pub(super) const GEVNTCOUNT: u64 = 0xc40c;
pub(super) const DCFG: u64 = 0xc700;
pub(super) const DCTL: u64 = 0xc704;
pub(super) const DEVTEN: u64 = 0xc708;
pub(super) const DSTS: u64 = 0xc70c;
pub(super) const DGCMD: u64 = 0xc714;
/// The four registers of endpoint `n` are at `DEPCMDPAR2 + n * 0x10`: the
/// parameters 2, 1 and 0, then the command.
pub(super) const DEPCMDPAR2: u64 = 0xc800;
pub(super) const ENDPOINTS: u64 = 32;

pub(super) const DCTL_RUN_STOP: u32 = 1 << 31;
const CMDACT: u32 = 1 << 10;
const DSTS_DEVCTRLHLT: u32 = 1 << 22;
const DSTS_LINK_DISCONNECTED: u32 = 4 << 18;

const DEPCMD_SETSTALL: u32 = 4;
const DEPCMD_STARTTRANSFER: u32 = 6;

const TRB_HWO: u32 = 1;
const TRBCTL_SETUP: u32 = 2;
const TRBCTL_STATUS2: u32 = 3;
const TRBCTL_STATUS3: u32 = 4;
const TRBCTL_DATA: u32 = 5;

const DEVT_DISCONNECT: u32 = 0;
const DEVT_USB_RESET: u32 = 1;
const DEVT_CONNECT_DONE: u32 = 2;
const DEPEVT_XFER_COMPLETE: u32 = 1;
const DEPEVT_XFER_NOT_READY: u32 = 3;
const NOT_READY_DATA: u32 = 1;
const NOT_READY_STATUS: u32 = 2;

/// The control endpoint: OUT is endpoint 0 of the controller, IN is 1.
const EP0_OUT: u32 = 0;
const EP0_IN: u32 = 1;

/// The id of a DWC_usb31 (mark D for the lower half).
pub const SNPSID_USB31: u32 = 0x3331_190a;

/// The address that the host gives the device.
pub const HOST_ADDRESS: u8 = 1;

/// What the host on the cable found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Enumeration {
    /// No link yet, or the enumeration is under way.
    Pending,
    /// The device took its address and its first configuration.
    Done(Enumerated),
    /// The enumeration ended early: the request and the reason.
    Failed(String),
}

/// A device as the host enumerated it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Enumerated {
    pub vendor: u16,
    pub product: u16,
    pub address: u8,
    pub configuration: u8,
    pub interfaces: u8,
}

/// The steps of the host, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    DeviceDescriptor,
    SetAddress,
    DeviceDescriptorAtAddress,
    ConfigurationHeader,
    Configuration,
    SetConfiguration,
    Done,
}

/// The USB host on the cable: a fake that enumerates one device.
struct Host {
    step: Step,
    /// The setup of the request under way was handed to the device.
    sent: bool,
    vendor: u16,
    product: u16,
    total_length: u16,
    configuration: u8,
    interfaces: u8,
    result: Enumeration,
}

impl Host {
    fn new() -> Self {
        Self {
            step: Step::DeviceDescriptor,
            sent: false,
            vendor: 0,
            product: 0,
            total_length: 0,
            configuration: 0,
            interfaces: 0,
            result: Enumeration::Pending,
        }
    }

    /// The setup packet of the step, or `None` when the host is done or
    /// waits for the end of the request under way.
    fn setup(&mut self) -> Option<[u8; 8]> {
        if self.sent || self.result != Enumeration::Pending {
            return None;
        }
        let get_descriptor = |kind: u8, length: u16| {
            let length = length.to_le_bytes();
            [0x80, 6, 0, kind, 0, 0, length[0], length[1]]
        };
        let setup = match self.step {
            Step::DeviceDescriptor | Step::DeviceDescriptorAtAddress => get_descriptor(1, 18),
            Step::SetAddress => [0, 5, HOST_ADDRESS, 0, 0, 0, 0, 0],
            Step::ConfigurationHeader => get_descriptor(2, 9),
            Step::Configuration => get_descriptor(2, self.total_length),
            Step::SetConfiguration => [0, 9, self.configuration, 0, 0, 0, 0, 0],
            Step::Done => return None,
        };
        self.sent = true;
        Some(setup)
    }

    fn fail(&mut self, reason: impl Into<String>) {
        if self.result == Enumeration::Pending {
            self.result = Enumeration::Failed(format!("{:?}: {}", self.step, reason.into()));
        }
    }

    /// The data stage of the request under way.
    fn data(&mut self, bytes: &[u8]) {
        match self.step {
            Step::DeviceDescriptor | Step::DeviceDescriptorAtAddress => {
                if bytes.len() != 18 || bytes[0] != 18 || bytes[1] != 1 {
                    return self.fail(format!("{} bytes are no device descriptor", bytes.len()));
                }
                self.vendor = u16::from_le_bytes([bytes[8], bytes[9]]);
                self.product = u16::from_le_bytes([bytes[10], bytes[11]]);
                if bytes[17] == 0 {
                    self.fail("the device has no configuration");
                }
            }
            Step::ConfigurationHeader => {
                if bytes.len() != 9 || bytes[0] != 9 || bytes[1] != 2 {
                    return self.fail(format!(
                        "{} bytes are no configuration descriptor",
                        bytes.len()
                    ));
                }
                self.total_length = u16::from_le_bytes([bytes[2], bytes[3]]);
                if self.total_length < 9 {
                    return self.fail("a configuration shorter than its own header");
                }
                self.interfaces = bytes[4];
                self.configuration = bytes[5];
            }
            Step::Configuration => {
                if bytes.len() != usize::from(self.total_length) || bytes[1] != 2 {
                    self.fail(format!(
                        "{} bytes of a configuration of {}",
                        bytes.len(),
                        self.total_length
                    ));
                }
            }
            Step::SetAddress | Step::SetConfiguration | Step::Done => {
                self.fail("a data stage in a request that has none");
            }
        }
    }

    /// The status stage of the request under way: the next step.
    fn status(&mut self) {
        if !self.sent || self.result != Enumeration::Pending {
            return;
        }
        self.sent = false;
        self.step = match self.step {
            Step::DeviceDescriptor => Step::SetAddress,
            Step::SetAddress => Step::DeviceDescriptorAtAddress,
            Step::DeviceDescriptorAtAddress => Step::ConfigurationHeader,
            Step::ConfigurationHeader => Step::Configuration,
            Step::Configuration => Step::SetConfiguration,
            Step::SetConfiguration | Step::Done => Step::Done,
        };
        if self.step == Step::Done {
            self.result = Enumeration::Done(Enumerated {
                vendor: self.vendor,
                product: self.product,
                address: HOST_ADDRESS,
                configuration: self.configuration,
                interfaces: self.interfaces,
            });
        }
    }
}

/// The device half of one DWC3: the link, the event buffer's write side
/// and the host. The registers themselves are the front end's globals.
pub(super) struct DeviceSide {
    bus: Arc<dyn BusMemory>,
    link: Arc<AtomicBool>,
    /// The flags that the port's wires also need: the USB 2.0 PHY powered
    /// on for the device role (MC6q, card #2840), the eUSB2 repeater in
    /// step with it (MC6s, card #2857).
    gates: Vec<Arc<AtomicBool>>,
    label: String,
    connected: bool,
    /// Where the next event goes in the event buffer.
    event_at: u32,
    /// The setup TRB that waits for the host's next request: the TRB and
    /// its buffer.
    setup_trb: Option<(u64, u64)>,
    host: Host,
    /// The end of the enumeration is in the log.
    reported: bool,
}

/// The globals of the front end as the device half reads and writes them.
pub(super) struct Globals<'a>(pub &'a mut [u32]);

impl Globals<'_> {
    fn get(&self, offset: u64) -> u32 {
        self.0[((offset - super::GLOBALS) / 4) as usize]
    }

    fn set(&mut self, offset: u64, value: u32) {
        self.0[((offset - super::GLOBALS) / 4) as usize] = value;
    }
}

impl DeviceSide {
    pub(super) fn new(bus: Arc<dyn BusMemory>, link: Arc<AtomicBool>, label: String) -> Self {
        Self {
            bus,
            link,
            gates: Vec::new(),
            label,
            connected: false,
            event_at: 0,
            setup_trb: None,
            host: Host::new(),
            reported: false,
        }
    }

    pub(super) fn gate_on(&mut self, flag: Arc<AtomicBool>) {
        self.gates.push(flag);
    }

    pub(super) fn enumeration(&self) -> &Enumeration {
        &self.host.result
    }

    pub(super) fn reset(&mut self) {
        self.connected = false;
        self.event_at = 0;
        self.setup_trb = None;
        self.host = Host::new();
        self.reported = false;
    }

    /// `DSTS`: high speed, the link state, and whether the core is halted.
    pub(super) fn status(&self, dctl: u32) -> u32 {
        let halted = if dctl & DCTL_RUN_STOP == 0 {
            DSTS_DEVCTRLHLT
        } else {
            0
        };
        let link = if self.connected {
            0
        } else {
            DSTS_LINK_DISCONNECTED
        };
        halted | link
    }

    fn event(&mut self, globals: &mut Globals, event: u32) {
        let size = globals.get(GEVNTSIZ) & 0xfffc;
        if size == 0 {
            return;
        }
        let base = u64::from(globals.get(GEVNTADRHI)) << 32 | u64::from(globals.get(GEVNTADRLO));
        if !self
            .bus
            .write(base + u64::from(self.event_at), &event.to_le_bytes())
        {
            log::warn!("{}: the event buffer does not translate", self.label);
            return;
        }
        self.event_at = (self.event_at + 4) % size;
        globals.set(GEVNTCOUNT, globals.get(GEVNTCOUNT) + 4);
    }

    fn device_event(&mut self, globals: &mut Globals, kind: u32) {
        if globals.get(DEVTEN) & 1 << kind != 0 {
            self.event(globals, 1 | kind << 8);
        }
    }

    fn endpoint_event(&mut self, globals: &mut Globals, endpoint: u32, kind: u32, status: u32) {
        self.event(globals, endpoint << 1 | kind << 6 | status << 12);
    }

    /// The link follows the run bit and the port controller's flag, and
    /// the flags of the gates of a port gated on the PHY or the repeater.
    pub(super) fn pump(&mut self, globals: &mut Globals) {
        let running = globals.get(DCTL) & DCTL_RUN_STOP != 0;
        let link = self.link.load(Ordering::SeqCst)
            && self.gates.iter().all(|gate| gate.load(Ordering::SeqCst));
        if running && link && !self.connected {
            self.connected = true;
            self.host = Host::new();
            self.reported = false;
            self.setup_trb = None;
            log::info!(
                "{}: a host is on the USB 2.0 wires, it resets the bus",
                self.label
            );
            self.device_event(globals, DEVT_USB_RESET);
            self.device_event(globals, DEVT_CONNECT_DONE);
        } else if self.connected && !(running && link) {
            self.connected = false;
            self.setup_trb = None;
            log::info!("{}: the host is off the USB 2.0 wires", self.label);
            if running {
                self.device_event(globals, DEVT_DISCONNECT);
            }
        }
    }

    /// An endpoint command, with its three parameters in the registers
    /// before it. The value that `DEPCMD` reads afterwards.
    pub(super) fn endpoint_command(
        &mut self,
        globals: &mut Globals,
        endpoint: u64,
        value: u32,
    ) -> u32 {
        let done = value & !CMDACT & !(1 << 15);
        if value & CMDACT == 0 {
            return done;
        }
        let base = DEPCMDPAR2 + endpoint * 0x10;
        match value & 0xf {
            DEPCMD_STARTTRANSFER => {
                let trb = u64::from(globals.get(base + 8)) << 32 | u64::from(globals.get(base + 4));
                self.transfer(globals, endpoint as u32, trb);
                // The resource index of the transfer: the endpoint's own.
                done & !(0x7f << 16) | (endpoint as u32) << 16
            }
            DEPCMD_SETSTALL if endpoint < 2 => {
                if self.connected {
                    self.host.fail("the device stalled the control endpoint");
                    self.report();
                }
                done
            }
            _ => done,
        }
    }

    fn trb(&self, at: u64) -> Option<[u32; 4]> {
        let mut bytes = [0u8; 16];
        if !self.bus.read(at, &mut bytes) {
            log::warn!("{}: the TRB at {at:#x} does not translate", self.label);
            return None;
        }
        let word = |n: usize| u32::from_le_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap());
        Some([word(0), word(1), word(2), word(3)])
    }

    /// The end of a TRB: nothing left of its length, and the driver's
    /// again.
    fn complete(&self, at: u64, trb: [u32; 4]) {
        let mut bytes = [0u8; 8];
        bytes[4..].copy_from_slice(&(trb[3] & !TRB_HWO).to_le_bytes());
        self.bus.write(at + 8, &bytes);
    }

    fn transfer(&mut self, globals: &mut Globals, endpoint: u32, at: u64) {
        let Some(trb) = self.trb(at) else { return };
        if trb[3] & TRB_HWO == 0 || !self.connected {
            return;
        }
        let buffer = u64::from(trb[1]) << 32 | u64::from(trb[0]);
        let length = (trb[2] & 0x00ff_ffff) as usize;
        match (trb[3] >> 4 & 0x3f, endpoint) {
            (TRBCTL_SETUP, EP0_OUT) => {
                self.setup_trb = Some((at, buffer));
                self.send_setup(globals);
            }
            (TRBCTL_DATA, EP0_IN) => {
                let mut bytes = vec![0u8; length.min(4096)];
                if !self.bus.read(buffer, &mut bytes) {
                    self.host.fail("the data of the device does not translate");
                }
                self.host.data(&bytes);
                self.complete(at, trb);
                self.endpoint_event(globals, EP0_IN, DEPEVT_XFER_COMPLETE, 0);
                self.endpoint_event(globals, EP0_OUT, DEPEVT_XFER_NOT_READY, NOT_READY_STATUS);
                self.report();
            }
            (TRBCTL_STATUS2 | TRBCTL_STATUS3, EP0_OUT | EP0_IN) => {
                self.complete(at, trb);
                self.host.status();
                self.endpoint_event(globals, endpoint, DEPEVT_XFER_COMPLETE, 0);
                self.report();
            }
            // A data stage to the device, or a transfer of an endpoint
            // that the host never opens: it waits.
            _ => {}
        }
    }

    /// Hand the host's next request to the setup TRB that waits for it.
    fn send_setup(&mut self, globals: &mut Globals) {
        let Some((at, buffer)) = self.setup_trb else {
            return;
        };
        // The device answers at the address that the host gave it only if
        // its driver wrote that address.
        if self.host.step == Step::DeviceDescriptorAtAddress
            && !self.host.sent
            && (globals.get(DCFG) >> 3 & 0x7f) as u8 != HOST_ADDRESS
        {
            self.host.fail("the device does not answer at its address");
            self.report();
            return;
        }
        let Some(setup) = self.host.setup() else {
            return;
        };
        let Some(trb) = self.trb(at) else { return };
        if !self.bus.write(buffer, &setup) {
            self.host.fail("the setup buffer does not translate");
            self.report();
            return;
        }
        self.setup_trb = None;
        self.complete(at, trb);
        self.endpoint_event(globals, EP0_OUT, DEPEVT_XFER_COMPLETE, 0);
        let length = u16::from_le_bytes([setup[6], setup[7]]);
        let next = if setup[0] & 0x80 != 0 && length != 0 {
            NOT_READY_DATA
        } else {
            NOT_READY_STATUS
        };
        self.endpoint_event(globals, EP0_IN, DEPEVT_XFER_NOT_READY, next);
    }

    /// Say once how the enumeration ended.
    fn report(&mut self) {
        if self.reported {
            return;
        }
        match &self.host.result {
            Enumeration::Pending => return,
            Enumeration::Done(device) => log::info!(
                "{}: the host enumerated a USB 2.0 device {:04x}:{:04x} at address {}, \
                 configuration {} with {} interfaces",
                self.label,
                device.vendor,
                device.product,
                device.address,
                device.configuration,
                device.interfaces
            ),
            Enumeration::Failed(reason) => {
                log::warn!("{}: the host gave the device up: {reason}", self.label);
            }
        }
        self.reported = true;
    }
}
