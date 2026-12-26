//! xHCI 1.0 controller and USB HID tablet, implemented from Intel xHCI 1.2b
//! and USB HID 1.11. PCI layout and tablet descriptors are black-box QEMU
//! 11.1.2 observations. No QEMU or crosvm implementation code is included.
//!
//! The integration contract and black-box measurements are in
//! `usb/README.md` beside this module.

mod attached;
mod audio;
pub mod dwc2;
pub mod dwc3;
#[cfg(any(test, fuzzing))]
pub mod fuzzing;
mod host;
mod hub;
mod keyboard;
pub mod net;
pub(crate) mod ring;
mod state;
mod tablet;
mod uhci;
mod xhci;
pub use attached::Attached;
pub use audio::UsbAudio;
pub use host::HostUsbDevice;
pub use hub::{Hub, HubIdentity, LAN7515_HUB, LAN9514_HUB};
pub use keyboard::{KEYBOARD_PORT, KEYBOARD_REPORT_DESCRIPTOR, Keyboard};

pub use ring::BusMemory;
pub use tablet::{PointerEvent, TABLET_REPORT_DESCRIPTOR, Tablet};
pub use uhci::{UHCI_BAR_SIZE, UHCI_PORTS, UhciController};
pub use xhci::{BAR_SIZE, PciIdentity, TABLET_PORT, TYPE_C_USB2_PORT, XhciController};

use crate::{DeviceError, Snapshot};

/// USB speed IDs used by the xHCI Slot Context and PORTSC registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UsbSpeed {
    Full = 1,
    Low = 2,
    High = 3,
    Super = 4,
}

/// USB SETUP packet, with all multibyte fields in host byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupPacket {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl SetupPacket {
    pub fn from_bytes(b: [u8; 8]) -> Self {
        Self {
            request_type: b[0],
            request: b[1],
            value: u16::from_le_bytes([b[2], b[3]]),
            index: u16::from_le_bytes([b[4], b[5]]),
            length: u16::from_le_bytes([b[6], b[7]]),
        }
    }
}

/// A NAK keeps the transfer queued. The VMM calls `XhciController::poll`
/// when an asynchronous backend becomes ready. IN data is returned in `Ack`;
/// OUT data is acknowledged in full by an empty Ack or by byte count in Out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsbTransfer {
    Ack(Vec<u8>),
    Out(usize),
    Nak,
    Stall,
    Babble,
    TransactionError,
}

/// The data of one OUT transfer, still in the memory of the guest.
pub trait OutData {
    /// Read the next `out.len()` bytes. More than the transfer has left,
    /// or memory that the guest does not have, is an error.
    fn read(&mut self, out: &mut [u8]) -> Result<(), DeviceError>;
}

impl OutData for &[u8] {
    fn read(&mut self, out: &mut [u8]) -> Result<(), DeviceError> {
        let (data, rest) = self
            .split_at_checked(out.len())
            .ok_or_else(|| DeviceError::Other("USB transfer has no more data".into()))?;
        out.copy_from_slice(data);
        *self = rest;
        Ok(())
    }
}

/// Port backend seam for future host USB passthrough. Endpoint addresses
/// have the USB direction bit, not the xHCI endpoint-context index.
/// Implementations must not block. Physical backends can refuse snapshots
/// through `Snapshot`; the controller propagates that refusal.
pub trait UsbDevice: Snapshot {
    fn inject_key(&mut self, _qcode: &str, _down: bool) -> Result<(), DeviceError> {
        Err(DeviceError::Other(
            "USB device does not accept keyboard input".into(),
        ))
    }
    fn speed(&self) -> UsbSpeed;
    /// Whether the device signals a resume from suspend now: the guest
    /// enabled its remote wakeup, and it has input waiting (USB 2.0
    /// 9.1.1.6). A HID device that Linux autosuspends wakes so.
    fn remote_wakeup(&self) -> bool {
        false
    }
    fn reset(&mut self);
    fn control(&mut self, setup: SetupPacket, data: &[u8]) -> UsbTransfer;
    fn transfer(&mut self, endpoint: u8, data: &[u8], max_length: usize) -> UsbTransfer;
    /// Poll an already submitted OUT request without fetching its payload
    /// again. None means the controller must supply data for a new request.
    fn poll_out(&mut self, _endpoint: u8) -> Option<UsbTransfer> {
        None
    }
    /// Isochronous transfer: as `transfer`, for one TD, which is the data of
    /// one service interval: up to three packets on a high-bandwidth
    /// high-speed endpoint and more on SuperSpeed. `packet_size` is the
    /// endpoint's Max Packet Size and does not divide the TD. The default
    /// delegates to `transfer`.
    fn transfer_iso(
        &mut self,
        endpoint: u8,
        data: &[u8],
        max_length: usize,
        packet_size: u32,
    ) -> UsbTransfer {
        let _ = packet_size;
        self.transfer(endpoint, data, max_length)
    }
    /// Whether the controller times this device's isochronous transfers: it
    /// completes one TD in each service interval, by its own frame count.
    /// A device that the host's bus times itself (passthrough) says no.
    fn timed_iso(&self) -> bool {
        false
    }
    /// One isochronous OUT TD of `length` bytes of a device that the
    /// controller times. The device reads the bytes to where it keeps them,
    /// so no copy of the controller stands between.
    fn iso_out(
        &mut self,
        endpoint: u8,
        length: usize,
        data: &mut dyn OutData,
    ) -> Result<UsbTransfer, DeviceError> {
        let mut bytes = vec![0; length];
        data.read(&mut bytes)?;
        Ok(self.transfer(endpoint, &bytes, length))
    }
    /// Number of consecutive iso TDs already accepted, including the head.
    /// Zero disables lookahead for synchronous backends.
    fn iso_depth(&self, _endpoint: u8) -> usize {
        0
    }
    /// Append one more service interval without collecting the head.
    fn queue_iso(&mut self, _endpoint: u8, _data: &[u8], _length: usize) -> bool {
        false
    }
    /// The guest stops this endpoint with a transfer in flight (Stop
    /// Endpoint). A transfer that has finished already is handed over here,
    /// as `transfer` would hand it over: the device moved its data, so the
    /// guest must see it. Anything else is dropped as in
    /// `endpoint_dropped`, and the answer is `Nak`.
    fn endpoint_stopped(&mut self, endpoint: u8) -> UsbTransfer {
        self.endpoint_dropped(endpoint);
        UsbTransfer::Nak
    }
    /// The guest dropped this endpoint's transfer state: Stop Endpoint,
    /// Reset Endpoint, Set TR Dequeue Pointer, Reset Device, Disable Slot,
    /// a Configure Endpoint that drops, replaces or deconfigures it, a port
    /// reset, a controller reset or a machine reset. Backends with
    /// in-flight work discard it, so a stale completion is never
    /// attributed to a new TD.
    fn endpoint_dropped(&mut self, endpoint: u8) {
        let _ = endpoint;
    }
    /// Whether the physical device went away. The controller reports lost
    /// ports so the machine can detach them.
    fn is_lost(&self) -> bool {
        false
    }
    /// Whether this backend passes a host device through; such machines
    /// refuse online snapshots (D9).
    fn is_host_backed(&self) -> bool {
        false
    }
    /// A hub's devices on its enabled downstream ports, through which a
    /// controller that addresses devices itself (the DWC2) routes a
    /// transaction by its address (raspi RG5). Other devices have none.
    fn downstream(&mut self) -> Vec<&mut Attached> {
        Vec::new()
    }
    /// A hub's device on its downstream port `port` (one-based) while that
    /// port is enabled: the next tier of an xHCI route string, by which the
    /// xHCI reaches a device behind a hub (xHCI 4.3.3, 6.2.2; asahi Z17's
    /// F2). Other devices have no ports.
    fn port_device(&mut self, port: u8) -> Option<&mut (dyn UsbDevice + 'static)> {
        let _ = port;
        None
    }
    /// Whether this device is, or has on a port of its own or further
    /// down, a device of snapshot section `state_id`. A hub holds its
    /// keyboard and its tablet so.
    fn holds(&self, state_id: &str) -> bool {
        self.state_id() == state_id
    }
    /// A hub resumes each suspended port whose device signals a remote
    /// wakeup, as a hub does (USB 2.0 11.4.4, 11.9): the port is enabled
    /// again and its suspend change is set, which the hub's
    /// [`UsbDevice::remote_wakeup`] passes upstream. The hubs below it first.
    /// A controller that addresses its devices itself (the DWC2, raspi RC13)
    /// calls it at its poll. Other devices have no ports.
    fn resume_ports(&mut self) {}
    /// A full built-in tablet returns Io(WouldBlock) without consuming the event.
    /// Retry that event after the guest has drained interrupt reports.
    fn inject_pointer(&mut self, _event: PointerEvent) -> Result<(), DeviceError> {
        Err(DeviceError::Other(
            "USB device does not accept pointer input".into(),
        ))
    }
}

/// Counts the controller's reads of guest memory on the calling thread, so
/// a test can measure the work one poll or one frame run does (usb review
/// F11). Data buffers of a transfer are not counted.
#[cfg(test)]
pub(crate) mod dma_probe {
    use std::cell::Cell;

    thread_local! {
        static READS: Cell<u64> = const { Cell::new(0) };
    }
    pub fn count() {
        READS.with(|reads| reads.set(reads.get() + 1));
    }
    /// The reads since the last call, and zero from here.
    pub fn take() -> u64 {
        READS.with(|reads| reads.replace(0))
    }
}

#[cfg(test)]
mod tests;
