//! A USB 2.0 high-speed hub (USB 2.0 chapter 11; phase raspi RD3, RG5): the
//! hub of the LAN9514 on the Pi 3B and the LAN7515 of the 3B+. Its
//! downstream devices are [`Attached`], so a controller that addresses its
//! devices itself (the DWC2) reaches them through
//! [`UsbDevice::downstream`]. A port's reset completes at once and leaves
//! the port enabled at the device's speed. Every device behind it is high
//! speed (the machine attaches no other), so the transaction translator is
//! never used: its requests are acknowledged and do nothing.
//!
//! Sources: USB 2.0 chapters 9 and 11 (descriptors, the hub class
//! requests, the port status and change bits, the status change
//! endpoint). The identities are those that the device tree of the Pi 3B
//! and 3B+ names (`usb424,9514`, `usb424,2514`).

use super::{
    Attached, PointerEvent, SetupPacket, UsbDevice, UsbSpeed, UsbTransfer,
    state::{Reader, Writer, invalid},
};
use crate::{DeviceError, Snapshot};

/// What a hub says of itself.
#[derive(Clone, Copy, Debug)]
pub struct HubIdentity {
    pub vendor: u16,
    pub product: u16,
    pub release: u16,
    pub ports: u8,
    /// The ports whose device is not removable (bit n for port n).
    pub fixed: u8,
}

/// The hub of the LAN9514 of the Pi 3B: five ports, its network function
/// on port 1.
pub const LAN9514_HUB: HubIdentity = HubIdentity {
    vendor: 0x0424,
    product: 0x9514,
    release: 0x0200,
    ports: 5,
    fixed: 1 << 1,
};

/// A hub of the LAN7515 of the 3B+: four ports.
pub const LAN7515_HUB: HubIdentity = HubIdentity {
    vendor: 0x0424,
    product: 0x2514,
    release: 0x0b30,
    ports: 4,
    fixed: 1 << 1,
};

// Port features (USB 2.0 table 11-17).
const PORT_ENABLE: u16 = 1;
const PORT_SUSPEND: u16 = 2;
const PORT_RESET: u16 = 4;
const PORT_POWER: u16 = 8;
const C_PORT_CONNECTION: u16 = 16;
const C_PORT_ENABLE: u16 = 17;
const C_PORT_SUSPEND: u16 = 18;
const C_PORT_OVER_CURRENT: u16 = 19;
const C_PORT_RESET: u16 = 20;
const PORT_INDICATOR: u16 = 22;

#[derive(Default)]
struct Port {
    device: Option<Attached>,
    power: bool,
    enabled: bool,
    suspended: bool,
    indicator: bool,
    connect_change: bool,
    enable_change: bool,
    suspend_change: bool,
    reset_change: bool,
}

impl Port {
    fn connected(&self) -> bool {
        self.power && self.device.is_some()
    }

    fn status(&self) -> [u8; 4] {
        let mut status = 0u16;
        if self.connected() {
            status |= 1;
        }
        if self.enabled {
            status |= 1 << 1;
        }
        if self.suspended {
            status |= 1 << 2;
        }
        if self.power {
            status |= 1 << 8;
        }
        match self.device.as_ref().map(|d| d.device.speed()) {
            // The speed is reported for an enabled port (USB 2.0 11.24.2.7).
            Some(UsbSpeed::Low) if self.enabled => status |= 1 << 9,
            Some(UsbSpeed::High | UsbSpeed::Super) if self.enabled => status |= 1 << 10,
            _ => {}
        }
        if self.indicator {
            status |= 1 << 12;
        }
        let change = u16::from(self.connect_change)
            | u16::from(self.enable_change) << 1
            | u16::from(self.suspend_change) << 2
            | u16::from(self.reset_change) << 4;
        let [a, b] = status.to_le_bytes();
        let [c, d] = change.to_le_bytes();
        [a, b, c, d]
    }

    fn changed(&self) -> bool {
        self.connect_change || self.enable_change || self.suspend_change || self.reset_change
    }

    fn power_off(&mut self) {
        let was = self.connected();
        self.power = false;
        self.enabled = false;
        self.suspended = false;
        if was {
            self.connect_change = true;
        }
    }
}

/// A high-speed hub with its downstream devices.
pub struct Hub {
    identity: HubIdentity,
    ports: Vec<Port>,
    configuration: u8,
    remote_wakeup: bool,
    halted: bool,
}

impl Hub {
    pub fn new(identity: HubIdentity) -> Self {
        Self {
            identity,
            ports: (0..identity.ports).map(|_| Port::default()).collect(),
            configuration: 0,
            remote_wakeup: false,
            halted: false,
        }
    }

    /// Put `device` on downstream port `port` (1-based). The port shows the
    /// connection once the guest powers it.
    pub fn attach(&mut self, port: u8, device: Box<dyn UsbDevice>) -> Result<(), DeviceError> {
        let slot = self.port_mut(port)?;
        if slot.device.is_some() {
            return Err(DeviceError::Other(format!("hub port {port} is in use")));
        }
        slot.device = Some(Attached::new(device));
        if slot.power {
            slot.connect_change = true;
        }
        Ok(())
    }

    fn port_mut(&mut self, port: u8) -> Result<&mut Port, DeviceError> {
        let count = self.ports.len();
        port.checked_sub(1)
            .and_then(|index| self.ports.get_mut(index as usize))
            .ok_or_else(|| DeviceError::Other(format!("a hub of {count} ports has no port {port}")))
    }

    fn device_descriptor(&self) -> Vec<u8> {
        let [vl, vh] = self.identity.vendor.to_le_bytes();
        let [pl, ph] = self.identity.product.to_le_bytes();
        let [rl, rh] = self.identity.release.to_le_bytes();
        // USB 2.0, class hub, single TT, 64-byte endpoint 0, no strings.
        vec![18, 1, 0, 2, 9, 0, 1, 64, vl, vh, pl, ph, rl, rh, 0, 0, 0, 1]
    }

    fn configuration_descriptor(&self, kind: u8) -> Vec<u8> {
        // Self-powered, remote wakeup; one interface of class hub with its
        // status change endpoint, an interrupt IN of one byte per eight
        // ports, polled every 256 ms (bInterval 12) at high speed.
        let size = (usize::from(self.identity.ports) / 8 + 1) as u8;
        vec![
            9, kind, 25, 0, 1, 1, 0, 0xe0, 1, // configuration
            9, 4, 0, 0, 1, 9, 0, 0, 0, // interface
            7, 5, 0x81, 3, size, 0, 12, // endpoint
        ]
    }

    fn hub_descriptor(&self) -> Vec<u8> {
        // Per-port power switching and over-current reporting; power good
        // after 2 ms; the removable bitmap and the legacy power mask.
        vec![
            9,
            0x29,
            self.identity.ports,
            0x09,
            0,
            1,
            0,
            self.identity.fixed,
            0xff,
        ]
    }

    fn port_feature(&mut self, set: bool, feature: u16, index: u16) -> UsbTransfer {
        let Ok(port) = self.port_mut(index as u8) else {
            return UsbTransfer::Stall;
        };
        match (set, feature) {
            (true, PORT_POWER) => {
                if !port.power {
                    port.power = true;
                    if port.device.is_some() {
                        port.connect_change = true;
                    }
                }
            }
            (false, PORT_POWER) => port.power_off(),
            (true, PORT_RESET) => {
                if port.connected() {
                    if let Some(device) = &mut port.device {
                        device.reset();
                    }
                    port.enabled = true;
                    port.suspended = false;
                    port.reset_change = true;
                }
            }
            (false, PORT_ENABLE) => port.enabled = false,
            (true, PORT_ENABLE) => {}
            (true, PORT_SUSPEND) => port.suspended = port.enabled,
            (false, PORT_SUSPEND) => {
                if port.suspended {
                    port.suspended = false;
                    port.suspend_change = true;
                }
            }
            (true, PORT_INDICATOR) => port.indicator = true,
            (false, PORT_INDICATOR) => port.indicator = false,
            (false, C_PORT_CONNECTION) => port.connect_change = false,
            (false, C_PORT_ENABLE) => port.enable_change = false,
            (false, C_PORT_SUSPEND) => port.suspend_change = false,
            (false, C_PORT_OVER_CURRENT) => {}
            (false, C_PORT_RESET) => port.reset_change = false,
            // PORT_TEST and anything else.
            _ => return UsbTransfer::Stall,
        }
        UsbTransfer::Ack(Vec::new())
    }
}

impl UsbDevice for Hub {
    fn speed(&self) -> UsbSpeed {
        UsbSpeed::High
    }

    fn remote_wakeup(&self) -> bool {
        self.remote_wakeup
            && self.ports.iter().any(|port| {
                port.changed()
                    || port
                        .device
                        .as_ref()
                        .is_some_and(|d| port.enabled && d.device.remote_wakeup())
            })
    }

    fn reset(&mut self) {
        self.configuration = 0;
        self.remote_wakeup = false;
        self.halted = false;
        for port in &mut self.ports {
            port.power_off();
            port.connect_change = false;
            port.indicator = false;
            port.enable_change = false;
            port.suspend_change = false;
            port.reset_change = false;
            if let Some(device) = &mut port.device {
                device.reset();
            }
        }
    }

    fn control(&mut self, s: SetupPacket, _data: &[u8]) -> UsbTransfer {
        let reply = match (s.request_type, s.request) {
            // GET_STATUS of the device: self-powered, and remote wakeup.
            (0x80, 0) => vec![1 | u8::from(self.remote_wakeup) << 1, 0],
            (0x81, 0) => vec![0, 0],
            (0x82, 0) => vec![u8::from(self.halted), 0],
            (0x00, 1) if s.value == 1 => {
                self.remote_wakeup = false;
                vec![]
            }
            (0x00, 3) if s.value == 1 => {
                self.remote_wakeup = true;
                vec![]
            }
            (0x02, 1) if s.value == 0 => {
                self.halted = false;
                vec![]
            }
            (0x80, 6) => match s.value >> 8 {
                1 => self.device_descriptor(),
                2 => self.configuration_descriptor(2),
                6 => vec![10, 6, 0, 2, 9, 0, 1, 64, 1, 0],
                7 => self.configuration_descriptor(7),
                _ => return UsbTransfer::Stall,
            },
            // SET_ADDRESS from an xHCI, which addresses a device by its
            // slot (asahi Z17's F2); [`Attached`] keeps the address on a
            // controller that addresses its devices itself.
            (0x00, 5) => vec![],
            (0x80, 8) => vec![self.configuration],
            (0x00, 9) => {
                if s.value > 1 {
                    return UsbTransfer::Stall;
                }
                self.configuration = s.value as u8;
                vec![]
            }
            (0x81, 10) => vec![0],
            (0x01, 11) if s.value == 0 => vec![],
            // Class requests (USB 2.0 table 11-15).
            (0xa0, 6) if s.value >> 8 == 0x29 => self.hub_descriptor(),
            (0xa0, 0) => vec![0, 0, 0, 0],
            (0x20, 1 | 3) => vec![],
            (0xa3, 0) => match self.port_mut(s.index as u8) {
                Ok(port) => port.status().to_vec(),
                Err(_) => return UsbTransfer::Stall,
            },
            (0x23, 1) => return self.port_feature(false, s.value, s.index & 0xff),
            (0x23, 3) => return self.port_feature(true, s.value, s.index & 0xff),
            // CLEAR_TT_BUFFER, RESET_TT, STOP_TT: no TT is in use.
            (0x23, 8..=11) => vec![],
            _ => return UsbTransfer::Stall,
        };
        UsbTransfer::Ack(reply)
    }

    fn transfer(&mut self, endpoint: u8, _data: &[u8], max_length: usize) -> UsbTransfer {
        if endpoint != 0x81 || self.halted {
            return UsbTransfer::Stall;
        }
        if self.configuration == 0 {
            return UsbTransfer::Nak;
        }
        self.resume_ports();
        let mut bitmap = vec![0u8; self.ports.len() / 8 + 1];
        for (index, port) in self.ports.iter().enumerate() {
            if port.changed() {
                let bit = index + 1;
                bitmap[bit / 8] |= 1 << (bit % 8);
            }
        }
        if bitmap.iter().all(|byte| *byte == 0) {
            return UsbTransfer::Nak;
        }
        bitmap.truncate(max_length);
        UsbTransfer::Ack(bitmap)
    }

    fn resume_ports(&mut self) {
        for port in &mut self.ports {
            let Some(device) = &mut port.device else {
                continue;
            };
            device.device.resume_ports();
            if port.suspended && device.device.remote_wakeup() {
                port.suspended = false;
                port.suspend_change = true;
            }
        }
    }

    fn downstream(&mut self) -> Vec<&mut Attached> {
        self.ports
            .iter_mut()
            .filter(|port| port.enabled && port.connected())
            .filter_map(|port| port.device.as_mut())
            .collect()
    }

    fn port_device(&mut self, port: u8) -> Option<&mut (dyn UsbDevice + 'static)> {
        let slot = self.port_mut(port).ok()?;
        if !(slot.enabled && slot.connected()) {
            return None;
        }
        slot.device.as_mut().map(|d| d.device.as_mut())
    }

    fn holds(&self, state_id: &str) -> bool {
        self.state_id() == state_id
            || self
                .ports
                .iter()
                .filter_map(|port| port.device.as_ref())
                .any(|d| d.device.holds(state_id))
    }

    fn inject_key(&mut self, qcode: &str, down: bool) -> Result<(), DeviceError> {
        let mut failure = None;
        for device in self.ports.iter_mut().filter_map(|p| p.device.as_mut()) {
            match device.device.inject_key(qcode, down) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    failure.get_or_insert(e);
                }
            }
        }
        Err(failure.unwrap_or_else(|| DeviceError::Other("no USB keyboard on the hub".into())))
    }

    fn inject_pointer(&mut self, event: PointerEvent) -> Result<(), DeviceError> {
        let mut failure = None;
        for device in self.ports.iter_mut().filter_map(|p| p.device.as_mut()) {
            match device.device.inject_pointer(event) {
                Ok(()) => return Ok(()),
                // A full queue is the tablet's answer: no other device
                // takes the event.
                Err(DeviceError::Io(e)) => return Err(DeviceError::Io(e)),
                Err(e) => {
                    failure.get_or_insert(e);
                }
            }
        }
        Err(failure.unwrap_or_else(|| DeviceError::Other("no USB tablet on the hub".into())))
    }
}

/// The hub in a snapshot (RG7, card RC13): its device state, each port's
/// bits, and the device on each port with its own section.
impl Snapshot for Hub {
    fn state_id(&self) -> String {
        "usb-hub".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut w = Writer(b"VHVHUB01".to_vec());
        w.u64(u64::from(self.configuration));
        w.u64(u64::from(self.remote_wakeup));
        w.u64(u64::from(self.halted));
        w.u64(self.ports.len() as u64);
        for port in &self.ports {
            for bit in [
                port.power,
                port.enabled,
                port.suspended,
                port.indicator,
                port.connect_change,
                port.enable_change,
                port.suspend_change,
                port.reset_change,
            ] {
                w.u64(u64::from(bit));
            }
            w.u64(u64::from(port.device.is_some()));
            if let Some(device) = &port.device {
                device.save(&mut w)?;
            }
        }
        Ok(w.0)
    }
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let mut r = Reader(bytes);
        if r.take(8)? != b"VHVHUB01" {
            return Err(invalid());
        }
        let configuration = u8::try_from(r.u64()?).map_err(|_| invalid())?;
        if configuration > 1 {
            return Err(invalid());
        }
        let remote_wakeup = r.bool()?;
        let halted = r.bool()?;
        if r.u64()? != self.ports.len() as u64 {
            return Err(invalid());
        }
        for port in &mut self.ports {
            let mut bits = [false; 8];
            for bit in &mut bits {
                *bit = r.bool()?;
            }
            if r.bool()? != port.device.is_some() {
                return Err(DeviceError::State(
                    "the hub of the snapshot has its devices on other ports".into(),
                ));
            }
            if let Some(device) = &mut port.device {
                device.restore(&mut r)?;
            }
            let [
                power,
                enabled,
                suspended,
                indicator,
                connect,
                enable,
                suspend,
                reset,
            ] = bits;
            port.power = power;
            port.enabled = enabled;
            port.suspended = suspended;
            port.indicator = indicator;
            port.connect_change = connect;
            port.enable_change = enable;
            port.suspend_change = suspend;
            port.reset_change = reset;
        }
        r.end()?;
        self.configuration = configuration;
        self.remote_wakeup = remote_wakeup;
        self.halted = halted;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::{Keyboard, Tablet};

    fn setup(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> SetupPacket {
        SetupPacket {
            request_type,
            request,
            value,
            index,
            length,
        }
    }

    fn ack(transfer: UsbTransfer) -> Vec<u8> {
        match transfer {
            UsbTransfer::Ack(bytes) => bytes,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_powered_port_reports_its_device_and_a_reset_enables_it_at_high_speed() {
        let mut hub = Hub::new(LAN9514_HUB);
        hub.attach(2, Box::new(Keyboard::new("k"))).unwrap();
        let descriptor = ack(hub.control(setup(0xa0, 6, 0x2900, 0, 9), &[]));
        assert_eq!(descriptor[2], 5);
        ack(hub.control(setup(0, 9, 1, 0, 0), &[]));
        assert_eq!(hub.transfer(0x81, &[], 1), UsbTransfer::Nak);
        assert!(hub.downstream().is_empty());
        ack(hub.control(setup(0x23, 3, PORT_POWER, 2, 0), &[]));
        assert_eq!(hub.transfer(0x81, &[], 1), UsbTransfer::Ack(vec![1 << 2]));
        let status = ack(hub.control(setup(0xa3, 0, 0, 2, 4), &[]));
        assert_eq!(status, vec![0x01, 0x01, 0x01, 0x00]);
        ack(hub.control(setup(0x23, 1, C_PORT_CONNECTION, 2, 0), &[]));
        ack(hub.control(setup(0x23, 3, PORT_RESET, 2, 0), &[]));
        let status = ack(hub.control(setup(0xa3, 0, 0, 2, 4), &[]));
        // Connected, enabled, powered, high speed; the reset changed.
        assert_eq!(status, vec![0x03, 0x05, 0x10, 0x00]);
        assert_eq!(hub.downstream().len(), 1);
        assert_eq!(hub.downstream()[0].address, 0);
        ack(hub.control(setup(0x23, 1, C_PORT_RESET, 2, 0), &[]));
        assert_eq!(hub.transfer(0x81, &[], 1), UsbTransfer::Nak);
        // Port 7 does not exist.
        assert_eq!(
            hub.control(setup(0xa3, 0, 0, 7, 4), &[]),
            UsbTransfer::Stall
        );
    }

    /// A keyboard on a suspended port that has a key to report wakes: the
    /// hub resumes the port, sets its suspend change, and with its own
    /// remote wakeup on signals upstream (card RC13).
    #[test]
    fn a_suspended_keyboard_with_a_key_resumes_its_port() {
        let mut hub = Hub::new(LAN9514_HUB);
        hub.attach(2, Box::new(Keyboard::new("k"))).unwrap();
        ack(hub.control(setup(0, 9, 1, 0, 0), &[]));
        ack(hub.control(setup(0x23, 3, PORT_POWER, 2, 0), &[]));
        ack(hub.control(setup(0x23, 1, C_PORT_CONNECTION, 2, 0), &[]));
        ack(hub.control(setup(0x23, 3, PORT_RESET, 2, 0), &[]));
        ack(hub.control(setup(0x23, 1, C_PORT_RESET, 2, 0), &[]));
        // The keyboard configured with its remote wakeup on, as Linux
        // does before it autosuspends a HID device that is open.
        {
            let keyboard = &mut hub.downstream()[0].device;
            ack(keyboard.control(setup(0, 9, 1, 0, 0), &[]));
            ack(keyboard.control(setup(0, 3, 1, 0, 0), &[]));
        }
        ack(hub.control(setup(0, 3, 1, 0, 0), &[]));
        ack(hub.control(setup(0x23, 3, PORT_SUSPEND, 2, 0), &[]));
        let status = ack(hub.control(setup(0xa3, 0, 0, 2, 4), &[]));
        assert_eq!(status[0] & 0x04, 0x04, "suspended");
        hub.resume_ports();
        assert!(!hub.remote_wakeup(), "nothing to report yet");
        hub.inject_key("a", true).unwrap();
        hub.resume_ports();
        let status = ack(hub.control(setup(0xa3, 0, 0, 2, 4), &[]));
        assert_eq!(status[0] & 0x04, 0, "resumed");
        assert_eq!(status[2] & 0x04, 0x04, "the suspend changed");
        assert!(hub.remote_wakeup());
        assert_eq!(hub.transfer(0x81, &[], 1), UsbTransfer::Ack(vec![1 << 2]));
        ack(hub.control(setup(0x23, 1, C_PORT_SUSPEND, 2, 0), &[]));
        assert_eq!(hub.transfer(0x81, &[], 1), UsbTransfer::Nak);
    }

    #[test]
    fn a_device_behind_two_hubs_is_found_by_its_address() {
        let mut inner = Hub::new(LAN7515_HUB);
        inner.attach(1, Box::new(Tablet::default())).unwrap();
        // The outer hub at address 1, which enables its port 1 with the
        // inner hub.
        let mut outer = Hub::new(LAN7515_HUB);
        outer.attach(1, Box::new(inner)).unwrap();
        let mut root = Attached::new(Box::new(outer));
        root.address = 1;
        for (request_type, request, value, index) in [
            (0, 9, 1, 0),
            (0x23, 3, PORT_POWER, 1),
            (0x23, 3, PORT_RESET, 1),
        ] {
            root.setup(&[request_type, request, value as u8, 0, index as u8, 0, 0, 0]);
            assert_eq!(root.control_in(0), UsbTransfer::Ack(vec![]));
        }
        let inner = root.find(0).expect("the inner hub at address 0");
        inner.setup(&[0, 5, 2, 0, 0, 0, 0, 0]);
        inner.control_in(0);
        for (request_type, request, value, index) in [
            (0, 9, 1, 0),
            (0x23, 3, PORT_POWER, 1),
            (0x23, 3, PORT_RESET, 1),
        ] {
            let inner = root.find(2).unwrap();
            inner.setup(&[request_type, request, value as u8, 0, index as u8, 0, 0, 0]);
            assert_eq!(inner.control_in(0), UsbTransfer::Ack(vec![]));
        }
        let tablet = root.find(0).expect("the tablet at address 0");
        tablet.setup(&[0x80, 6, 0, 1, 0, 0, 18, 0]);
        let descriptor = ack(tablet.control_in(64));
        assert_eq!(&descriptor[8..12], &[0x27, 6, 1, 0]);
        root.device
            .inject_pointer(PointerEvent {
                x: 1,
                y: 2,
                buttons: 0,
                wheel: 0,
            })
            .unwrap();
    }
}
