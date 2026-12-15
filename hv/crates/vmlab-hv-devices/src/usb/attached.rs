//! A USB device as a host controller that addresses its devices itself
//! sees it: the DWC2 (phase raspi, RC12) and the downstream ports of a hub.
//! Such a controller sends each transaction to a device address and moves
//! a control transfer in three stages, each a transaction of its own
//! (USB 2.0 8.5.3): SETUP, the data stage and the status stage. The
//! [`UsbDevice`] seam takes a whole control transfer, so [`Attached`] holds
//! the stages in between, and the address that SET_ADDRESS gave the device,
//! which takes effect after its status stage (USB 2.0 9.4.6).

use super::state::{Reader, Writer, invalid};
use super::{SetupPacket, UsbDevice, UsbTransfer};
use crate::DeviceError;

/// What a control transfer's data stage answers from.
#[derive(Debug)]
enum Reply {
    /// The device has not answered yet (it NAKed): ask again.
    Pending,
    Data(Vec<u8>),
    Stalled,
}

#[derive(Debug)]
enum Control {
    Idle,
    Stages {
        setup: SetupPacket,
        /// The OUT data stage so far.
        out: Vec<u8>,
        /// The IN data stage, or the result of an OUT transfer.
        reply: Reply,
        /// How much of an IN reply went to the host.
        sent: usize,
        /// The address of a SET_ADDRESS, set by its status stage.
        address: Option<u8>,
    },
}

/// A device, its address and the stage of its control transfer.
pub struct Attached {
    pub device: Box<dyn UsbDevice>,
    pub address: u8,
    control: Control,
}

impl Attached {
    pub fn new(device: Box<dyn UsbDevice>) -> Self {
        Self {
            device,
            address: 0,
            control: Control::Idle,
        }
    }

    /// A bus reset of the device's port: it answers at the default address
    /// again (USB 2.0 9.1.2).
    pub fn reset(&mut self) {
        self.address = 0;
        self.control = Control::Idle;
        self.device.reset();
    }

    /// The device at `address` here or downstream of this one through a
    /// hub, if any.
    pub fn find(&mut self, address: u8) -> Option<&mut Attached> {
        if self.address == address {
            return Some(self);
        }
        for child in self.device.downstream() {
            if let Some(found) = child.find(address) {
                return Some(found);
            }
        }
        None
    }

    fn ask(&mut self, setup: SetupPacket, data: &[u8]) -> Reply {
        // The host side of SET_ADDRESS: the device keeps no address of its
        // own on this seam.
        if setup.request_type == 0 && setup.request == 5 {
            return Reply::Data(Vec::new());
        }
        match self.device.control(setup, data) {
            UsbTransfer::Ack(mut bytes) => {
                bytes.truncate(setup.length as usize);
                Reply::Data(bytes)
            }
            UsbTransfer::Nak => Reply::Pending,
            UsbTransfer::Out(_) => Reply::Data(Vec::new()),
            UsbTransfer::Stall | UsbTransfer::Babble | UsbTransfer::TransactionError => {
                Reply::Stalled
            }
        }
    }

    /// A SETUP transaction. A device takes every SETUP (USB 2.0 8.5.3): an
    /// IN transfer and one without data run at once, an OUT transfer with
    /// data when its data stage is complete.
    pub fn setup(&mut self, bytes: &[u8]) -> UsbTransfer {
        let Ok(bytes) = <[u8; 8]>::try_from(bytes) else {
            return UsbTransfer::Stall;
        };
        let setup = SetupPacket::from_bytes(bytes);
        let into = setup.request_type & 0x80 != 0;
        let reply = if into || setup.length == 0 {
            self.ask(setup, &[])
        } else {
            Reply::Pending
        };
        let address =
            (setup.request_type == 0 && setup.request == 5).then_some((setup.value & 0x7f) as u8);
        self.control = Control::Stages {
            setup,
            out: Vec::new(),
            reply,
            sent: 0,
            address,
        };
        UsbTransfer::Ack(Vec::new())
    }

    /// An IN transaction of endpoint 0: the data stage of an IN transfer,
    /// or the status stage of an OUT transfer.
    pub fn control_in(&mut self, max_length: usize) -> UsbTransfer {
        let (setup, pending) = match &self.control {
            Control::Idle => return UsbTransfer::Stall,
            Control::Stages { setup, reply, .. } => (*setup, matches!(reply, Reply::Pending)),
        };
        if pending {
            // An IN transfer that the device NAKed at its SETUP, or the
            // status stage of an OUT transfer with data, which runs it.
            let data = match &mut self.control {
                Control::Stages { out, .. } => std::mem::take(out),
                Control::Idle => unreachable!(),
            };
            let answer = self.ask(setup, &data);
            if let Control::Stages { out, reply, .. } = &mut self.control {
                *out = data;
                *reply = answer;
            }
        }
        let Control::Stages {
            reply,
            sent,
            address,
            ..
        } = &mut self.control
        else {
            unreachable!()
        };
        match reply {
            Reply::Pending => UsbTransfer::Nak,
            Reply::Stalled => UsbTransfer::Stall,
            Reply::Data(bytes) if setup.request_type & 0x80 != 0 => {
                let start = (*sent).min(bytes.len());
                let end = (start + max_length).min(bytes.len());
                *sent = end;
                UsbTransfer::Ack(bytes[start..end].to_vec())
            }
            Reply::Data(_) => {
                if let Some(address) = address.take() {
                    self.address = address;
                }
                self.control = Control::Idle;
                UsbTransfer::Ack(Vec::new())
            }
        }
    }

    /// An OUT transaction of endpoint 0: the data stage of an OUT transfer,
    /// or the status stage of an IN transfer.
    pub fn control_out(&mut self, data: &[u8]) -> UsbTransfer {
        let Control::Stages {
            setup, out, reply, ..
        } = &mut self.control
        else {
            return UsbTransfer::Stall;
        };
        if setup.request_type & 0x80 == 0 {
            if out.len() + data.len() > setup.length as usize {
                return UsbTransfer::Stall;
            }
            out.extend_from_slice(data);
            return UsbTransfer::Ack(Vec::new());
        }
        match reply {
            Reply::Stalled => UsbTransfer::Stall,
            _ => {
                self.control = Control::Idle;
                UsbTransfer::Ack(Vec::new())
            }
        }
    }
}

impl Attached {
    /// The device in a snapshot (RG7 of phase raspi, card RC13): its
    /// address, the stage of its control transfer, and the device's own
    /// section under its id. A hub's section holds its downstream devices
    /// the same way.
    pub(super) fn save(&self, w: &mut Writer) -> Result<(), DeviceError> {
        w.u64(u64::from(self.address));
        match &self.control {
            Control::Idle => w.u64(0),
            Control::Stages {
                setup,
                out,
                reply,
                sent,
                address,
            } => {
                w.u64(1);
                let mut packet = vec![setup.request_type, setup.request];
                packet.extend(setup.value.to_le_bytes());
                packet.extend(setup.index.to_le_bytes());
                packet.extend(setup.length.to_le_bytes());
                w.bytes(&packet);
                w.bytes(out);
                match reply {
                    Reply::Pending => w.u64(0),
                    Reply::Data(bytes) => {
                        w.u64(1);
                        w.bytes(bytes);
                    }
                    Reply::Stalled => w.u64(2),
                }
                w.u64(*sent as u64);
                w.u64(address.map_or(0x100, u64::from));
            }
        }
        w.bytes(self.device.state_id().as_bytes());
        w.bytes(&self.device.save_state()?);
        Ok(())
    }

    /// Put back what [`Attached::save`] wrote. The device must be the one
    /// that was saved: the same id.
    pub(super) fn restore(&mut self, r: &mut Reader) -> Result<(), DeviceError> {
        let address = u8::try_from(r.u64()?).map_err(|_| invalid())?;
        if address > 127 {
            return Err(invalid());
        }
        let control = match r.u64()? {
            0 => Control::Idle,
            1 => {
                let packet: [u8; 8] = r.bytes(8)?.try_into().map_err(|_| invalid())?;
                let setup = SetupPacket::from_bytes(packet);
                let out = r.bytes(usize::from(u16::MAX))?.to_vec();
                let reply = match r.u64()? {
                    0 => Reply::Pending,
                    1 => Reply::Data(r.bytes(usize::from(u16::MAX))?.to_vec()),
                    2 => Reply::Stalled,
                    _ => return Err(invalid()),
                };
                let sent = usize::try_from(r.u64()?).map_err(|_| invalid())?;
                let address = match r.u64()? {
                    0x100 => None,
                    a @ 0..=127 => Some(a as u8),
                    _ => return Err(invalid()),
                };
                Control::Stages {
                    setup,
                    out,
                    reply,
                    sent,
                    address,
                }
            }
            _ => return Err(invalid()),
        };
        if r.bytes(256)? != self.device.state_id().as_bytes() {
            return Err(DeviceError::State(format!(
                "the USB device of the snapshot is not {}",
                self.device.state_id()
            )));
        }
        self.device.restore_state(r.bytes(1 << 20)?)?;
        self.address = address;
        self.control = control;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::Keyboard;

    #[test]
    fn set_address_takes_effect_after_its_status_stage() {
        let mut port = Attached::new(Box::new(Keyboard::new("k")));
        assert_eq!(
            port.setup(&[0, 5, 9, 0, 0, 0, 0, 0]),
            UsbTransfer::Ack(vec![])
        );
        assert_eq!(port.address, 0);
        assert_eq!(port.control_in(0), UsbTransfer::Ack(vec![]));
        assert_eq!(port.address, 9);
        assert!(port.find(9).is_some());
        assert!(port.find(0).is_none());
        port.reset();
        assert_eq!(port.address, 0);
    }

    #[test]
    fn an_in_data_stage_comes_in_pieces_and_ends_with_an_out_status() {
        let mut port = Attached::new(Box::new(Keyboard::new("k")));
        port.setup(&[0x80, 6, 0, 1, 0, 0, 18, 0]);
        let UsbTransfer::Ack(first) = port.control_in(8) else {
            panic!()
        };
        assert_eq!(&first[..2], &[18, 1]);
        let UsbTransfer::Ack(rest) = port.control_in(64) else {
            panic!()
        };
        assert_eq!(rest.len(), 10);
        assert_eq!(port.control_in(64), UsbTransfer::Ack(vec![]));
        assert_eq!(port.control_out(&[]), UsbTransfer::Ack(vec![]));
        // No transfer runs: a status stage stalls.
        assert_eq!(port.control_out(&[]), UsbTransfer::Stall);
    }

    #[test]
    fn an_out_data_stage_runs_at_the_status_stage() {
        let mut port = Attached::new(Box::new(Keyboard::new("k")));
        // SET_CONFIGURATION 1, then SET_REPORT of the LEDs with one byte.
        port.setup(&[0, 9, 1, 0, 0, 0, 0, 0]);
        assert_eq!(port.control_in(0), UsbTransfer::Ack(vec![]));
        port.setup(&[0x21, 9, 0, 2, 0, 0, 1, 0]);
        assert_eq!(port.control_out(&[3]), UsbTransfer::Ack(vec![]));
        assert_eq!(port.control_in(0), UsbTransfer::Ack(vec![]));
        port.setup(&[0xa1, 1, 0, 2, 0, 0, 1, 0]);
        assert_eq!(port.control_in(8), UsbTransfer::Ack(vec![3]));
    }
}
