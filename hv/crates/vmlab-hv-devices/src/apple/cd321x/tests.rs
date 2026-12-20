//! Unit tests of the port controller (P3 of phase asahi) against the
//! conversations of Linux's `tipd/core.c` and of m1n1's `src/tps6598x.c`
//! (W4, W2), through the I2C controller as each driver puts them into its
//! FIFO.

use std::sync::Arc;

use parking_lot::Mutex;

use super::*;
use crate::apple::i2c::{
    I2cController, MRXFIFO, MRXFIFO_EMPTY, MTXFIFO, MTXFIFO_READ, MTXFIFO_START, MTXFIFO_STOP,
    SMSTA, SMSTA_MTN, SMSTA_XEN,
};

const ADDRESS: u32 = 0x38;

struct Bus {
    i2c: I2cController,
    hpm: Arc<Mutex<Cd321x>>,
}

impl Bus {
    fn new() -> Self {
        Self::with(Cd321x::new("apple/hpm0"))
    }

    fn with(hpm: Cd321x) -> Self {
        let mut i2c = I2cController::new("apple/i2c0");
        let hpm = Arc::new(Mutex::new(hpm));
        i2c.attach(ADDRESS as u8, hpm.clone());
        Self { i2c, hpm }
    }

    fn tx(&mut self, entry: u32) {
        self.i2c.write_register(MTXFIFO, entry);
    }

    fn end(&mut self) {
        let status = self.i2c.read_register(SMSTA);
        assert_eq!(
            status & (SMSTA_XEN | SMSTA_MTN),
            SMSTA_XEN,
            "status {status:#x}"
        );
        self.i2c.write_register(SMSTA, SMSTA_XEN);
    }

    /// Linux's `tps6598x_block_read` with the I2C protocol: two messages,
    /// the register then a read of `len + 1`, and the first byte is the
    /// register's length.
    fn linux_read(&mut self, register: u8, len: usize) -> (u8, Vec<u8>) {
        self.tx(MTXFIFO_START | ADDRESS << 1);
        self.tx(u32::from(register));
        self.tx(MTXFIFO_START | ADDRESS << 1 | 1);
        self.tx(MTXFIFO_READ | MTXFIFO_STOP | (len as u32 + 1));
        self.end();
        let mut bytes: Vec<u8> = (0..=len)
            .map(|_| {
                let value = self.i2c.read_register(MRXFIFO);
                assert_eq!(value & MRXFIFO_EMPTY, 0);
                value as u8
            })
            .collect();
        assert_eq!(self.i2c.read_register(MRXFIFO), MRXFIFO_EMPTY);
        let length = bytes.remove(0);
        (length, bytes)
    }

    fn linux_read32(&mut self, register: u8) -> u32 {
        let (length, bytes) = self.linux_read(register, 4);
        assert!(length >= 4, "register {register:#x} has length {length}");
        u32::from_le_bytes(bytes.try_into().unwrap())
    }

    /// Linux's `tps6598x_block_write`: the register, the count, the bytes,
    /// in one message.
    fn linux_write(&mut self, register: u8, bytes: &[u8]) {
        self.tx(MTXFIFO_START | ADDRESS << 1);
        self.tx(u32::from(register));
        self.tx(bytes.len() as u32);
        for (at, byte) in bytes.iter().enumerate() {
            let stop = if at + 1 == bytes.len() {
                MTXFIFO_STOP
            } else {
                0
            };
            self.tx(u32::from(*byte) | stop);
        }
        self.end();
    }

    /// Linux's `tps6598x_exec_cmd`: `DATA1`, `CMD1`, poll `CMD1`, the result
    /// in the first byte of `DATA1`.
    fn linux_command(&mut self, command: &[u8; 4], data: &[u8]) -> Result<u8, [u8; 4]> {
        let busy = self.linux_read32(CMD1).to_le_bytes();
        assert!(busy == [0; 4] || busy == INVALID_CMD, "not busy");
        if !data.is_empty() {
            self.linux_write(DATA1, data);
        }
        self.linux_write(CMD1, command);
        let status = self.linux_read32(CMD1).to_le_bytes();
        if status != [0; 4] {
            return Err(status);
        }
        Ok(self.linux_read(DATA1, 1).1[0])
    }
}

#[test]
fn linux_probes_a_cd321x_and_finds_a_device_in_its_port() {
    let mut bus = Bus::new();
    assert_ne!(bus.linux_read32(VID), 0, "a VID that is not 0");
    // cd321x_switch_power_state: the controller is in a low-power state.
    assert_eq!(
        bus.linux_read(SYSTEM_POWER_STATE, 1).1,
        [POWER_STATE_AT_RESET]
    );
    assert_eq!(bus.linux_command(b"SSPS", &[0]), Ok(0));
    assert_eq!(bus.linux_read(SYSTEM_POWER_STATE, 1).1, [0]);
    // tps6598x_check_mode: the application firmware.
    assert_eq!(bus.linux_read32(MODE).to_le_bytes(), *b"APP ");
    // The mask of the cd321x: power, data and plug events.
    let mask = EVENT_POWER_STATUS_UPDATE | EVENT_DATA_STATUS_UPDATE | EVENT_PLUG;
    bus.linux_write(INT_MASK1, &mask.to_le_bytes());
    let status = bus.linux_read32(STATUS);
    assert_eq!(status & STATUS_PLUG_PRESENT, STATUS_PLUG_PRESENT, "a plug");
    assert_eq!((status >> 1) & 7, 6, "connected, no Ra");
    assert_ne!(
        status & STATUS_DATAROLE_HOST,
        0,
        "the port is the data host"
    );
    assert_eq!(bus.linux_read32(SYSTEM_CONF) & 7, PORTINFO_DRP_DFP_DRD);
    let (length, power) = bus.linux_read(POWER_STATUS, 2);
    assert_eq!(length, 2);
    let power = u16::from_le_bytes(power.try_into().unwrap());
    assert_eq!(power & 1, 1, "connected");
    assert_eq!((power >> 2) & 3, 0, "type C current, no power delivery");
    let data = bus.linux_read32(DATA_STATUS);
    assert_eq!(
        data & (DATA_STATUS_DATA_CONNECTION | DATA_STATUS_USB2_CONNECTION | 1 << 7),
        DATA_STATUS_DATA_CONNECTION | DATA_STATUS_USB2_CONNECTION,
        "a USB 2 data connection, the port as host"
    );
    // The events of the boot are pending under the mask.
    assert!(bus.hpm.lock().interrupt());
    let (_, events) = bus.linux_read(INT_EVENT1, 8);
    let events = u64::from_le_bytes(events.try_into().unwrap());
    assert_ne!(events & EVENT_PLUG, 0);
    bus.linux_write(INT_CLEAR1, &events.to_le_bytes());
    assert!(!bus.hpm.lock().interrupt());
}

#[test]
fn an_unknown_command_reads_back_as_bang_cmd() {
    let mut bus = Bus::new();
    assert_eq!(bus.linux_command(b"SWUF", &[]), Err(INVALID_CMD));
    // A state that is no system power state is refused the same way;
    // `!CMD` left from the last command is no busy controller.
    assert_eq!(bus.linux_command(b"SSPS", &[7]), Err(INVALID_CMD));
    assert_eq!(bus.hpm.lock().power_state(), POWER_STATE_AT_RESET);
}

#[test]
fn m1n1_powers_it_up_and_saves_clears_and_restores_the_nine_bytes_of_the_mask() {
    let mut bus = Bus::new();
    // m1n1's i2c_smbus_read: clear, the register, a read of len + 1 with
    // the stop, and the length first.
    let smbus_read = |bus: &mut Bus, register: u8, len: u32| -> Vec<u8> {
        bus.tx(MTXFIFO_START | ADDRESS << 1);
        bus.tx(u32::from(register));
        bus.tx(MTXFIFO_START | ADDRESS << 1 | 1);
        bus.tx(MTXFIFO_READ | MTXFIFO_STOP | (len + 1));
        bus.end();
        (0..=len)
            .map(|_| bus.i2c.read_register(MRXFIFO) as u8)
            .collect()
    };
    // m1n1's i2c_smbus_write: the register, the count, the bytes with the
    // stop on the last, each a write of its own.
    let smbus_write = |bus: &mut Bus, register: u8, bytes: &[u8]| {
        bus.tx(MTXFIFO_START | ADDRESS << 1);
        bus.tx(u32::from(register));
        bus.tx(bytes.len() as u32);
        for (at, byte) in bytes.iter().enumerate() {
            let stop = if at + 1 == bytes.len() {
                MTXFIFO_STOP
            } else {
                0
            };
            bus.tx(u32::from(*byte) | stop);
        }
        bus.end();
    };
    // tps6598x_powerup.
    assert_eq!(
        smbus_read(&mut bus, SYSTEM_POWER_STATE, 1),
        [1, POWER_STATE_AT_RESET]
    );
    smbus_write(&mut bus, DATA1, &[0]);
    smbus_write(&mut bus, CMD1, b"SSPS");
    assert_eq!(smbus_read(&mut bus, CMD1, 4), [4, 0, 0, 0, 0]);
    assert_eq!(smbus_read(&mut bus, SYSTEM_POWER_STATE, 1), [1, 0]);
    // tps6598x_disable_irqs: the mask is nine bytes, then all ones into
    // the clear register and zeros into the mask.
    let mask = [0x02, 0x07, 0, 0, 0, 0, 0, 0, 0x80];
    smbus_write(&mut bus, INT_MASK1, &mask);
    let saved = smbus_read(&mut bus, INT_MASK1, IRQ_WIDTH as u32);
    assert_eq!(saved[0] as usize, IRQ_WIDTH);
    assert_eq!(saved[1..], mask);
    smbus_write(&mut bus, INT_CLEAR1, &[0xff; IRQ_WIDTH]);
    smbus_write(&mut bus, INT_MASK1, &[0; IRQ_WIDTH]);
    assert_eq!(
        smbus_read(&mut bus, INT_EVENT1, IRQ_WIDTH as u32)[1..],
        [0; IRQ_WIDTH]
    );
    // tps6598x_restore_irqs.
    smbus_write(&mut bus, INT_MASK1, &saved[1..]);
    assert_eq!(smbus_read(&mut bus, INT_MASK1, IRQ_WIDTH as u32)[1..], mask);
}

#[test]
fn a_register_that_the_model_lacks_has_length_zero_and_a_write_to_a_status_changes_nothing() {
    let mut bus = Bus::new();
    let (length, bytes) = bus.linux_read(0x70, 1);
    assert_eq!((length, bytes), (0, vec![0]));
    let before = bus.linux_read32(STATUS);
    bus.linux_write(STATUS, &[0; 4]);
    assert_eq!(bus.linux_read32(STATUS), before);
}

#[test]
fn a_snapshot_keeps_the_power_state_and_the_mask_and_a_reset_brings_back_power_on() {
    let mut bus = Bus::new();
    assert_eq!(bus.linux_command(b"SSPS", &[0]), Ok(0));
    bus.linux_write(INT_MASK1, &[0xff; IRQ_WIDTH]);
    let saved = bus.hpm.lock().save_state().unwrap();
    let mut other = Cd321x::new("apple/hpm0");
    other.restore_state(&saved).unwrap();
    assert_eq!(other.power_state(), 0);
    assert_eq!(other.register(INT_MASK1), Some(vec![0xff; IRQ_WIDTH]));
    other.reset().unwrap();
    assert_eq!(other.power_state(), POWER_STATE_AT_RESET);
    assert_eq!(other.register(INT_MASK1), Some(vec![0; IRQ_WIDTH]));
}

/// The interrupt line of a controller, as the pin controller sees it.
#[derive(Default)]
struct Pin(std::sync::atomic::AtomicBool);

impl crate::IrqLine for Pin {
    fn set_level(&self, high: bool) {
        self.0.store(high, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Pin {
    fn high(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// `cd321x_interrupt` (W4): the events, their clear, the status, and the
/// power and data status after their updates.
fn linux_interrupt(bus: &mut Bus) -> (u64, u32, u32) {
    let (_, events) = bus.linux_read(INT_EVENT1, 8);
    let events = u64::from_le_bytes(events.try_into().unwrap());
    bus.linux_write(INT_CLEAR1, &events.to_le_bytes());
    let status = bus.linux_read32(STATUS);
    let data = bus.linux_read32(DATA_STATUS);
    (events, status, data)
}

#[test]
fn an_unplug_and_a_plug_raise_the_interrupt_and_the_status_follows() {
    let mut bus = Bus::new();
    let pin = Arc::new(Pin::default());
    bus.hpm.lock().set_irq(pin.clone());
    assert!(!pin.high(), "no event under a mask at power-on");
    // The probe: the mask of the cd321x, then the events of power-on.
    let mask = EVENT_PLUG | EVENT_POWER_STATUS_UPDATE | EVENT_DATA_STATUS_UPDATE;
    let mut bytes = [0; IRQ_WIDTH];
    bytes[..8].copy_from_slice(&mask.to_le_bytes());
    bus.linux_write(INT_MASK1, &bytes);
    assert!(pin.high(), "the events of power-on");
    let (events, status, _) = linux_interrupt(&mut bus);
    assert_eq!(events, EVENTS_OF_PLUG);
    assert_eq!(status, ATTACHED_STATUS);
    assert!(!pin.high(), "cleared");

    bus.hpm.lock().set_attached(false);
    assert!(pin.high(), "the unplug");
    let (events, status, data) = linux_interrupt(&mut bus);
    assert_eq!(events, EVENTS_OF_PLUG);
    assert_eq!(status & STATUS_PLUG_PRESENT, 0);
    assert_eq!(data, 0, "no data connection");
    assert_eq!(bus.linux_read(POWER_STATUS, 2).1, vec![0, 0]);
    assert!(!pin.high());
    bus.hpm.lock().set_attached(false);
    assert!(!pin.high(), "no change, no event");

    bus.hpm.lock().set_attached(true);
    assert!(pin.high(), "the plug");
    let (_, status, data) = linux_interrupt(&mut bus);
    assert_eq!(status, ATTACHED_STATUS);
    assert_eq!(
        data,
        DATA_STATUS_DATA_CONNECTION | DATA_STATUS_USB2_CONNECTION
    );
    assert!(!pin.high());
}

#[test]
fn an_unplugged_port_stays_empty_across_a_reset_and_a_snapshot() {
    let mut bus = Bus::new();
    bus.hpm.lock().set_attached(false);
    bus.hpm.lock().reset().unwrap();
    assert!(!bus.hpm.lock().attached());
    assert_eq!(bus.linux_read32(STATUS), 0);
    assert_eq!(
        bus.hpm.lock().register(INT_EVENT1),
        Some(vec![0; IRQ_WIDTH]),
        "an empty port raises no event at power-on"
    );
    let saved = bus.hpm.lock().save_state().unwrap();
    let mut other = Cd321x::new("apple/hpm0");
    other.restore_state(&saved).unwrap();
    assert!(!other.attached());
    // A section of card Z13 has no plug: a device is in the port.
    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    old.as_object_mut().unwrap().remove("attached");
    other
        .restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(other.attached());
}

/// A port that the machine makes with no device in it (MC7d): the three
/// status registers that a driver reads for the connection read 0, no
/// event is pending at power-on, a reset keeps the port empty, and a plug
/// raises the four events as on a port that had a device before.
#[test]
fn a_port_made_empty_says_no_plug_and_no_data_connection_until_a_plug() {
    let mut hpm = Cd321x::empty("apple/hpm1");
    assert!(!hpm.attached());
    for (register, len) in [(STATUS, 4), (POWER_STATUS, 2), (DATA_STATUS, 4)] {
        assert_eq!(hpm.register(register), Some(vec![0; len]), "{register:#x}");
    }
    assert_eq!(hpm.register(INT_EVENT1), Some(vec![0; IRQ_WIDTH]));
    hpm.reset().unwrap();
    assert!(!hpm.attached());
    assert_eq!(hpm.register(STATUS), Some(vec![0; 4]));
    hpm.set_attached(true);
    assert_eq!(
        hpm.register(STATUS),
        Some(ATTACHED_STATUS.to_le_bytes().to_vec())
    );
    let mut events = [0; IRQ_WIDTH];
    events[..8].copy_from_slice(&EVENTS_OF_PLUG.to_le_bytes());
    assert_eq!(hpm.register(INT_EVENT1), Some(events.to_vec()));
}

/// Card #2813 (MC6p): a port with a USB host on its cable is the data host
/// until `SWUF`, W4's swap to the device role. The command log has what the
/// controller was sent, in order.
#[test]
fn a_port_that_faces_a_host_becomes_the_data_device_by_swuf_and_logs_its_commands() {
    use std::sync::atomic::Ordering;

    let mut bus = Bus::with(Cd321x::facing_host("apple/hpm0"));
    let link = bus.hpm.lock().device_link();
    let pin = Arc::new(Pin::default());
    bus.hpm.lock().set_irq(pin.clone());
    assert_eq!(bus.linux_read32(STATUS), ATTACHED_STATUS);
    assert_eq!(
        bus.linux_read32(DATA_STATUS),
        DATA_STATUS_DATA_CONNECTION | DATA_STATUS_USB2_CONNECTION
    );
    assert!(!link.load(Ordering::SeqCst), "no device link as the host");

    assert_eq!(bus.linux_command(b"SSPS", &[0]), Ok(0));
    bus.linux_write(INT_CLEAR1, &[0xff; IRQ_WIDTH]);
    bus.linux_write(INT_MASK1, &[0xff; IRQ_WIDTH]);
    assert!(!pin.high());
    assert_eq!(bus.linux_command(b"SWUF", &[]), Ok(0));
    assert_eq!(
        bus.linux_read32(STATUS),
        ATTACHED_STATUS & !STATUS_DATAROLE_HOST
    );
    assert_eq!(
        bus.linux_read32(DATA_STATUS),
        DATA_STATUS_DATA_CONNECTION | DATA_STATUS_USB2_CONNECTION | DATA_STATUS_USB_DATA_ROLE
    );
    assert!(link.load(Ordering::SeqCst), "the device link");
    assert!(pin.high(), "the status updates raise the interrupt");
    let events = u64::from_le_bytes(
        bus.hpm.lock().register(INT_EVENT1).unwrap()[..8]
            .try_into()
            .unwrap(),
    );
    assert_eq!(events, EVENT_STATUS_UPDATE | EVENT_DATA_STATUS_UPDATE);
    assert_eq!(bus.hpm.lock().commands(), [*b"SSPS", *b"SWUF"]);

    // A snapshot keeps the role, and so does the link of the restored
    // controller; a reset brings the data host back and keeps the host on
    // the cable.
    let saved = bus.hpm.lock().save_state().unwrap();
    let mut other = Cd321x::new("apple/hpm0");
    other.restore_state(&saved).unwrap();
    assert!(other.device_link().load(Ordering::SeqCst));
    other.reset().unwrap();
    assert!(!other.device_link().load(Ordering::SeqCst));
    assert_eq!(
        other.register(STATUS),
        Some(ATTACHED_STATUS.to_le_bytes().to_vec())
    );

    // The swap back, and an unplug that ends the link.
    assert_eq!(bus.linux_command(b"SWDF", &[]), Ok(0));
    assert!(!link.load(Ordering::SeqCst));
    assert_eq!(bus.linux_command(b"SWUF", &[]), Ok(0));
    bus.hpm.lock().set_attached(false);
    assert!(!link.load(Ordering::SeqCst));
    assert_eq!(bus.linux_read32(DATA_STATUS), 0);
    // With no plug the port faces nothing, and the swap is unknown as on
    // every port without a host.
    assert_eq!(bus.linux_command(b"SWUF", &[]), Err(INVALID_CMD));
}

/// Card #2857 (MC6s): `Gaid` is the controller's soft reset. The power
/// state, the mask and the events go back to power-on, `MODE` reads `BOOT`
/// and the connection is away for [`GAID_MODE_READS`] reads, then the
/// connection comes back with its data role and the plug events. The
/// return resets the port's eUSB2 repeater: in step with the USB 2.0 PHY
/// when the PHY was off then, out of step when it was on. A reset of the
/// controller puts it out of step again.
#[test]
fn gaid_drops_the_connection_and_its_return_puts_the_repeater_in_step_with_a_phy_that_is_off() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut bus = Bus::with(Cd321x::facing_host("apple/hpm0"));
    let phy = Arc::new(AtomicBool::new(false));
    bus.hpm.lock().watch_phy(phy.clone());
    let link = bus.hpm.lock().device_link();
    let repeater = bus.hpm.lock().repeater();
    assert!(!repeater.load(Ordering::SeqCst), "out of step at power-on");

    assert_eq!(bus.linux_command(b"SSPS", &[0]), Ok(0));
    assert_eq!(bus.linux_command(b"SWUF", &[]), Ok(0));
    bus.linux_write(INT_CLEAR1, &[0xff; IRQ_WIDTH]);
    bus.linux_write(INT_MASK1, &[0xff; IRQ_WIDTH]);
    assert!(link.load(Ordering::SeqCst));

    // m1n1's write of CMD1 alone: no wait for it.
    bus.linux_write(CMD1, b"Gaid");
    assert_eq!(bus.linux_read32(CMD1), 0);
    assert_eq!(bus.hpm.lock().power_state(), POWER_STATE_AT_RESET);
    assert_eq!(bus.hpm.lock().register(INT_MASK1), Some(vec![0; IRQ_WIDTH]));
    assert!(!link.load(Ordering::SeqCst), "no link while it boots");
    for _ in 1..GAID_MODE_READS {
        assert_eq!(bus.linux_read32(MODE).to_le_bytes(), MODE_BOOT);
        assert_eq!(bus.linux_read32(DATA_STATUS), 0);
    }
    assert_eq!(bus.linux_read32(MODE).to_le_bytes(), *b"APP ");
    assert_eq!(
        bus.linux_read32(DATA_STATUS),
        DATA_STATUS_DATA_CONNECTION | DATA_STATUS_USB2_CONNECTION | DATA_STATUS_USB_DATA_ROLE
    );
    assert!(link.load(Ordering::SeqCst), "the device link again");
    assert!(repeater.load(Ordering::SeqCst), "the PHY was off: in step");
    let events = u64::from_le_bytes(
        bus.hpm.lock().register(INT_EVENT1).unwrap()[..8]
            .try_into()
            .unwrap(),
    );
    assert_eq!(events, EVENTS_OF_PLUG);
    assert_eq!(bus.hpm.lock().commands(), [*b"SSPS", *b"SWUF", *b"Gaid"]);

    // A snapshot keeps the repeater; a reset puts it out of step.
    let saved = bus.hpm.lock().save_state().unwrap();
    let mut other = Cd321x::facing_host("apple/hpm0");
    other.restore_state(&saved).unwrap();
    assert!(other.repeater().load(Ordering::SeqCst));
    other.reset().unwrap();
    assert!(!other.repeater().load(Ordering::SeqCst));

    // With the PHY on at the return, the repeater stays out of step.
    phy.store(true, Ordering::SeqCst);
    bus.linux_write(CMD1, b"Gaid");
    assert!(!repeater.load(Ordering::SeqCst));
    for _ in 0..GAID_MODE_READS {
        bus.linux_read32(MODE);
    }
    assert!(link.load(Ordering::SeqCst));
    assert!(
        !repeater.load(Ordering::SeqCst),
        "the PHY was on: out of step"
    );
}

/// Card #2861 (MC6t): `GAID`, the cold reset, drops the connection and
/// brings it back as `Gaid` does in the model (mark D), and is kept as its
/// own command.
#[test]
fn gaid_in_capitals_is_the_cold_reset_and_boots_the_controller_again() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut bus = Bus::with(Cd321x::facing_host("apple/hpm0"));
    let phy = Arc::new(AtomicBool::new(false));
    bus.hpm.lock().watch_phy(phy.clone());
    let link = bus.hpm.lock().device_link();
    let repeater = bus.hpm.lock().repeater();
    assert_eq!(bus.linux_command(b"SWUF", &[]), Ok(0));
    assert!(link.load(Ordering::SeqCst));

    bus.linux_write(CMD1, b"GAID");
    assert_eq!(bus.linux_read32(CMD1), 0);
    assert!(!link.load(Ordering::SeqCst), "no link while it boots");
    for _ in 1..GAID_MODE_READS {
        assert_eq!(bus.linux_read32(MODE).to_le_bytes(), MODE_BOOT);
    }
    assert_eq!(bus.linux_read32(MODE).to_le_bytes(), *b"APP ");
    assert!(link.load(Ordering::SeqCst), "the device link again");
    assert!(repeater.load(Ordering::SeqCst), "the PHY was off: in step");
    assert_eq!(bus.hpm.lock().commands(), [*b"SWUF", *b"GAID"]);
}
