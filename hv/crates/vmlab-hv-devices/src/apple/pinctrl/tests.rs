//! Unit tests of the pin controller's interrupts (card #1555) against what
//! Linux's `pinctrl-apple-gpio.c` writes (W4): the start of an interrupt
//! (group, input, mode), the mask and the acknowledgement of
//! `handle_level_irq`, and the unmask.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;

use super::*;

const PIN: u32 = 106;

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

struct Rig {
    pinctrl: Arc<Mutex<Pinctrl>>,
    groups: Vec<Arc<Line>>,
    sources: [Arc<dyn IrqLine>; 2],
}

impl Rig {
    fn new() -> Self {
        let groups: Vec<Arc<Line>> = (0..GROUPS).map(|_| Arc::new(Line::default())).collect();
        let pinctrl = Arc::new(Mutex::new(Pinctrl::new(
            SIZE,
            groups
                .iter()
                .map(|line| line.clone() as Arc<dyn IrqLine>)
                .collect(),
            "apple/pinctrl@23c100000",
        )));
        let sources = [0, 1].map(|source| Pinctrl::open_drain(&pinctrl, PIN, source));
        Self {
            pinctrl,
            groups,
            sources,
        }
    }

    fn read(&self, offset: u64) -> u32 {
        let mut bytes = [0; 4];
        self.pinctrl.lock().read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn write(&self, offset: u64, value: u32) {
        self.pinctrl.lock().write(offset, &value.to_le_bytes());
    }

    fn set_mode(&self, mode: u32) {
        let register = self.read(pin_register(PIN));
        self.write(
            pin_register(PIN),
            register & !MODE_MASK | mode << MODE_SHIFT,
        );
    }

    /// `apple_gpio_irq_startup` with the type of the trigger: group 0,
    /// input, the mode of the type.
    fn startup(&self, mode: u32) {
        let register = self.read(pin_register(PIN)) & !GROUP_MASK;
        self.write(pin_register(PIN), register);
        self.write(pin_register(PIN), MODE_IRQ_OFF << MODE_SHIFT | INPUT_ENABLE);
        self.set_mode(mode);
    }

    fn pending(&self) -> u32 {
        self.read(pending_register(0, PIN))
    }

    fn group0(&self) -> bool {
        self.groups[0].0.load(Ordering::SeqCst)
    }
}

#[test]
fn a_level_low_pin_raises_its_group_until_the_device_lets_go() {
    let rig = Rig::new();
    rig.startup(MODE_IRQ_LOW);
    assert!(!rig.group0(), "the pin is high: no interrupt");
    rig.sources[0].set_level(true);
    assert_eq!(rig.pending(), 1 << (PIN % 32));
    assert!(rig.group0());
    assert!(
        rig.groups[1..]
            .iter()
            .all(|line| !line.0.load(Ordering::SeqCst))
    );
    // handle_level_irq: mask (the mode off) and acknowledge.
    rig.set_mode(MODE_IRQ_OFF);
    rig.write(pending_register(0, PIN), 1 << (PIN % 32));
    assert_eq!(rig.pending(), 0);
    assert!(!rig.group0(), "masked and acknowledged");
    // The unmask while the device still pulls: pending again.
    rig.set_mode(MODE_IRQ_LOW);
    assert!(rig.group0());
    rig.set_mode(MODE_IRQ_OFF);
    rig.write(pending_register(0, PIN), 1 << (PIN % 32));
    // The handler cleared the device's events: the pin goes high, and the
    // unmask finds nothing.
    rig.sources[0].set_level(false);
    rig.set_mode(MODE_IRQ_LOW);
    assert!(!rig.group0());
    assert_eq!(rig.pending(), 0);
}

#[test]
fn the_pin_is_low_while_either_source_pulls_and_its_data_bit_reads_the_level() {
    let rig = Rig::new();
    rig.startup(MODE_IRQ_OFF);
    assert_eq!(rig.read(pin_register(PIN)) & DATA, DATA, "pulled up");
    rig.sources[0].set_level(true);
    rig.sources[1].set_level(true);
    assert_eq!(rig.read(pin_register(PIN)) & DATA, 0);
    rig.sources[0].set_level(false);
    assert_eq!(rig.read(pin_register(PIN)) & DATA, 0, "the other pulls");
    assert!(!rig.group0(), "the mode off raises nothing");
    rig.sources[1].set_level(false);
    assert_eq!(rig.read(pin_register(PIN)) & DATA, DATA);
    // An output reads what was written.
    rig.write(pin_register(PIN), MODE_OUT << MODE_SHIFT);
    rig.sources[0].set_level(true);
    assert_eq!(rig.read(pin_register(PIN)) & DATA, 0);
    rig.write(pin_register(PIN), MODE_OUT << MODE_SHIFT | DATA);
    assert_eq!(rig.read(pin_register(PIN)) & DATA, DATA);
}

#[test]
fn an_edge_mode_latches_the_edge_once_and_the_group_field_picks_the_parent() {
    let rig = Rig::new();
    rig.write(
        pin_register(PIN),
        MODE_IRQ_FALLING << MODE_SHIFT | INPUT_ENABLE | 3 << GROUP_SHIFT,
    );
    rig.sources[0].set_level(true);
    assert!(rig.groups[3].0.load(Ordering::SeqCst));
    assert!(!rig.group0());
    rig.write(pending_register(3, PIN), 1 << (PIN % 32));
    assert!(
        !rig.groups[3].0.load(Ordering::SeqCst),
        "an edge is not latched again while the level holds"
    );
    rig.sources[0].set_level(false);
    assert!(!rig.groups[3].0.load(Ordering::SeqCst), "a rising edge");
}

#[test]
fn a_register_of_an_undriven_pin_keeps_what_is_written() {
    let rig = Rig::new();
    rig.write(pin_register(12), 0x0060_0213);
    assert_eq!(rig.read(pin_register(12)), 0x0060_0213);
    assert_eq!(rig.read(pin_register(12) + 4), 0);
}

#[test]
fn a_snapshot_keeps_the_registers_and_levels_and_a_reset_keeps_the_levels() {
    let rig = Rig::new();
    rig.startup(MODE_IRQ_LOW);
    rig.sources[1].set_level(true);
    let saved = rig.pinctrl.lock().save_state().unwrap();

    let other = Rig::new();
    other.pinctrl.lock().restore_state(&saved).unwrap();
    assert!(other.group0());
    assert_eq!(other.pending(), 1 << (PIN % 32));
    assert!(!other.pinctrl.lock().level(PIN));
    other.pinctrl.lock().reset().unwrap();
    assert!(
        !other.group0(),
        "a reset clears the mode and the pending bits"
    );
    assert!(
        !other.pinctrl.lock().level(PIN),
        "and keeps the device's pull"
    );
    assert_eq!(other.read(pin_register(PIN)) & DATA, 0);
}

/// Card #2757: the lines of an idle I2C bus. The macOS 13.5 driver takes
/// each pin as an input and reads its data bit before its first transfer,
/// and then drives the clock as an output (TR).
#[test]
fn a_pulled_up_pin_reads_high_as_an_input_and_its_register_as_an_output() {
    let rig = Rig::new();
    const SDA: u32 = 72;
    const SCL: u32 = 73;
    rig.pinctrl.lock().pull_up(SDA);
    rig.pinctrl.lock().pull_up(SCL);
    let read = |pin: u32| {
        let mut bytes = [0; 4];
        rig.pinctrl.lock().read(pin_register(pin), &mut bytes);
        u32::from_le_bytes(bytes)
    };
    let write = |pin: u32, value: u32| {
        rig.pinctrl
            .lock()
            .write(pin_register(pin), &value.to_le_bytes());
    };
    // An input: the level of the line, with the rest as written.
    write(SDA, INPUT_ENABLE);
    assert_eq!(read(SDA), INPUT_ENABLE | DATA);
    // An output that drives low reads what was written, and the line is
    // high again when the pin is an input.
    write(SCL, INPUT_ENABLE | MODE_OUT << MODE_SHIFT);
    assert_eq!(read(SCL), INPUT_ENABLE | MODE_OUT << MODE_SHIFT);
    write(SCL, INPUT_ENABLE);
    assert_eq!(read(SCL), INPUT_ENABLE | DATA);
    // A pin beside them that nothing drives keeps what is written.
    write(SCL + 1, INPUT_ENABLE);
    assert_eq!(read(SCL + 1), INPUT_ENABLE);
    // No interrupt comes of it.
    assert!(rig.groups.iter().all(|line| !line.0.load(Ordering::SeqCst)));
}

/// Card #2784: a pin that drives a device tells it the level at each
/// change: the data bit while the pin is an output, else high. A reset
/// and a restore tell the level that they leave.
#[test]
fn an_output_pin_tells_the_device_that_it_drives_each_change_of_its_level() {
    const OUT: u32 = 45;
    let rig = Rig::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    {
        let seen = seen.clone();
        rig.pinctrl
            .lock()
            .output(OUT, Arc::new(move |high| seen.lock().push(high)));
    }
    let write = |value: u32| {
        rig.pinctrl
            .lock()
            .write(pin_register(OUT), &value.to_le_bytes());
    };
    let out = MODE_OUT << MODE_SHIFT;
    // Not an output: the data bit means nothing, the line stays high.
    write(0);
    write(INPUT_ENABLE);
    assert!(seen.lock().is_empty());
    // An output: low, the same again, high, low.
    write(out);
    write(out | INPUT_ENABLE);
    write(out | DATA);
    write(out);
    assert_eq!(*seen.lock(), [false, true, false]);
    // A write of another pin tells nothing.
    rig.pinctrl
        .lock()
        .write(pin_register(OUT + 1), &out.to_le_bytes());
    assert_eq!(seen.lock().len(), 3);
    // A snapshot taken with the pin low, a reset (high), and the restore
    // (low again).
    let saved = rig.pinctrl.lock().save_state().unwrap();
    rig.pinctrl.lock().reset().unwrap();
    assert_eq!(*seen.lock(), [false, true, false, true]);
    rig.pinctrl.lock().restore_state(&saved).unwrap();
    assert_eq!(*seen.lock(), [false, true, false, true, false]);
}
