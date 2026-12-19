//! Unit tests of the AIC (P3 of phase asahi) against the two flows of the
//! Asahi page "Apple Interrupt Controller (AIC)" (W1), and against what
//! Linux's `irq-apple-aic.c` does at init on a version 1 AIC (W4).

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

fn aic(cpus: usize) -> (Arc<Mutex<Aic>>, Vec<Arc<Line>>) {
    let lines: Vec<Arc<Line>> = (0..cpus).map(|_| Arc::new(Line::default())).collect();
    let aic = Aic::new(
        lines
            .iter()
            .map(|line| line.clone() as Arc<dyn IrqLine>)
            .collect(),
    );
    (Arc::new(Mutex::new(aic)), lines)
}

fn high(line: &Line) -> bool {
    line.0.load(Ordering::SeqCst)
}

/// What Linux writes at init: every IRQ masked, no software bit, every
/// IRQ targeted at CPU 0.
fn linux_init(aic: &mut Aic) {
    for word in 0..WORDS as u64 {
        aic.write_register(0, MASK_SET + word * 4, u32::MAX);
        aic.write_register(0, SW_CLR + word * 4, u32::MAX);
    }
    for irq in 0..IRQS as u64 {
        aic.write_register(0, TARGET_CPU + irq * 4, 1);
    }
}

#[test]
fn info_reads_the_irq_count_and_whoami_the_accessing_cpu() {
    let (aic, _) = aic(8);
    let mut aic = aic.lock();
    assert_eq!(aic.read_register(0, INFO) & 0xffff, 896);
    for cpu in 0..8 {
        assert_eq!(aic.read_register(cpu, WHOAMI), cpu as u32);
        assert_eq!(
            aic.read_register(0, CPU_VIEW + cpu as u64 * CPU_VIEW_STRIDE),
            cpu as u32,
            "the per-CPU view names its CPU from any CPU"
        );
    }
}

#[test]
fn the_hardware_irq_flow_masks_on_the_event_read_and_reasserts_until_the_device_clears() {
    // W1: set the target, unmask, the line rises, the event read masks it
    // and the CPU line drops, a write of MASK_CLR unmasks it, and a level
    // that the device has not cleared asserts again.
    let (aic, lines) = aic(2);
    let uart = Aic::irq_line(&aic, 605);
    let mut guard = aic.lock();
    linux_init(&mut guard);
    let word = MASK_CLR + (605 / 32) * 4;
    let bit = 1 << (605 % 32);
    guard.write_register(0, TARGET_CPU + 605 * 4, 0b10);
    guard.write_register(1, word, bit);
    drop(guard);
    assert!(!high(&lines[1]));
    uart.set_level(true);
    assert!(high(&lines[1]), "the target CPU's line rises");
    assert!(!high(&lines[0]), "another CPU's line does not");
    let mut guard = aic.lock();
    assert_eq!(guard.read_register(0, EVENT), 0, "CPU 0 is not a target");
    assert_eq!(
        guard.read_register(1, HW_STATE + (605 / 32) * 4) & bit,
        bit,
        "HW_STATE reads the device's level"
    );
    assert_eq!(guard.read_register(1, EVENT), EVENT_IRQ | 605);
    assert!(!high(&lines[1]), "the read masked it");
    assert_eq!(guard.read_register(1, MASK_SET + (605 / 32) * 4) & bit, bit);
    assert_eq!(guard.read_register(1, EVENT), 0, "nothing else is pending");
    guard.write_register(1, word, bit);
    assert!(high(&lines[1]), "the level is still high: it asserts again");
    assert_eq!(guard.read_register(1, EVENT), EVENT_IRQ | 605);
    drop(guard);
    uart.set_level(false);
    let mut guard = aic.lock();
    guard.write_register(1, word, bit);
    assert!(!high(&lines[1]), "the device cleared it");
}

#[test]
fn software_bits_are_ored_with_the_lines_and_events_come_by_number() {
    let (aic, lines) = aic(1);
    let mut aic = aic.lock();
    linux_init(&mut aic);
    for irq in [700u64, 33] {
        aic.write_register(0, SW_SET + (irq / 32) * 4, 1 << (irq % 32));
        aic.write_register(0, MASK_CLR + (irq / 32) * 4, 1 << (irq % 32));
    }
    assert_eq!(aic.read_register(0, SW_SET + 4), 1 << 1);
    assert!(high(&lines[0]));
    assert_eq!(aic.read_register(0, EVENT), EVENT_IRQ | 33);
    assert_eq!(aic.read_register(0, EVENT), EVENT_IRQ | 700);
    assert_eq!(aic.read_register(0, EVENT), 0);
    assert!(!high(&lines[0]));
    aic.write_register(0, SW_CLR + 4, 1 << 1);
    aic.write_register(0, MASK_CLR + 4, 1 << 1);
    assert!(!high(&lines[0]), "a cleared software bit is not pending");
}

#[test]
fn the_ipi_flow_masks_on_read_and_waits_for_the_ack_before_the_unmask() {
    // W1: IPI_SEND, the line rises, the event read masks the IPI and the
    // line drops, IPI_ACK then IPI_MASK_CLR: without the ACK it would rise
    // again.
    let (aic, lines) = aic(4);
    let mut aic = aic.lock();
    for cpu in 0..4 {
        aic.write_register(cpu, IPI_MASK_CLR, IPI_OTHER | IPI_SELF);
    }
    aic.write_register(0, IPI_SEND, 1 << 2);
    assert!(high(&lines[2]));
    assert!(!high(&lines[0]) && !high(&lines[1]) && !high(&lines[3]));
    assert_eq!(aic.read_register(2, EVENT), EVENT_IPI | 1);
    assert!(!high(&lines[2]));
    aic.write_register(2, IPI_MASK_CLR, IPI_OTHER);
    assert!(high(&lines[2]), "not acknowledged: it asserts again");
    assert_eq!(aic.read_register(2, EVENT), EVENT_IPI | 1);
    aic.write_register(2, IPI_ACK, IPI_OTHER);
    aic.write_register(2, IPI_MASK_CLR, IPI_OTHER);
    assert!(!high(&lines[2]));
    // The self IPI goes to the writer.
    aic.write_register(3, IPI_SEND, IPI_SELF);
    assert!(high(&lines[3]));
    assert_eq!(aic.read_register(3, EVENT), EVENT_IPI | 2);
    aic.write_register(3, IPI_ACK, IPI_SELF);
    aic.write_register(3, IPI_MASK_CLR, IPI_SELF);
    assert!(!high(&lines[3]));
}

#[test]
fn a_masked_ipi_waits_and_the_per_cpu_view_reaches_another_cpu() {
    let (aic, lines) = aic(2);
    let mut aic = aic.lock();
    // At reset the IPIs are masked: Linux unmasks only what it uses.
    aic.write_register(0, IPI_SEND, 1 << 1);
    assert!(!high(&lines[1]));
    assert_eq!(aic.read_register(1, IPI_ACK), IPI_OTHER, "it is pending");
    aic.write_register(0, CPU_VIEW + CPU_VIEW_STRIDE + 0x28, IPI_OTHER);
    assert!(high(&lines[1]), "CPU 0 unmasked it through CPU 1's view");
    aic.write_register(0, CPU_VIEW + CPU_VIEW_STRIDE + 0x0c, IPI_OTHER);
    assert!(!high(&lines[1]));
    aic.write_register(1, CPU_VIEW + 0x08, IPI_SELF);
    assert_eq!(aic.read_register(0, IPI_ACK), IPI_SELF);
}

#[test]
fn a_reset_masks_everything_and_keeps_the_device_levels() {
    let (aic, lines) = aic(1);
    let line = Aic::irq_line(&aic, 338);
    let mut guard = aic.lock();
    linux_init(&mut guard);
    guard.write_register(0, MASK_CLR + (338 / 32) * 4, 1 << (338 % 32));
    drop(guard);
    line.set_level(true);
    assert!(high(&lines[0]));
    let mut guard = aic.lock();
    guard.reset().unwrap();
    assert!(!high(&lines[0]));
    assert_eq!(guard.read_register(0, TARGET_CPU + 338 * 4), 0);
    assert_eq!(
        guard.read_register(0, HW_STATE + (338 / 32) * 4) & 1 << (338 % 32),
        1 << (338 % 32)
    );
}

#[test]
fn a_pulse_is_pending_until_the_event_read_takes_it_and_waits_out_a_mask() {
    let (aic, lines) = aic(1);
    let mut guard = aic.lock();
    linux_init(&mut guard);
    guard.write_register(0, TARGET_CPU + 704 * 4, 1);
    guard.pulse_irq(704);
    assert!(!high(&lines[0]), "a masked pulse is latched, not delivered");
    guard.write_register(0, MASK_CLR + (704 / 32) * 4, 1 << (704 % 32));
    assert!(
        high(&lines[0]),
        "the latched pulse is delivered at the unmask"
    );
    assert_eq!(guard.read_register(0, EVENT), EVENT_IRQ | 704);
    assert!(!high(&lines[0]));
    guard.write_register(0, MASK_CLR + (704 / 32) * 4, 1 << (704 % 32));
    assert!(!high(&lines[0]), "the event read cleared the edge");
    assert_eq!(guard.read_register(0, EVENT), 0);
}

/// The controller in a snapshot (card Z5; the test is card #2833's, YC9 of
/// phase macos-m1, which asks a save, a load and the same answers of each
/// model on the restore path): a device's level that is unmasked and
/// targeted at CPU 1, a pulse latched behind its mask, a software bit and
/// an IPI that waits behind its mask. A new controller that takes the
/// section drives the CPUs' lines as the first did and gives the same
/// events in the same order.
#[test]
fn a_snapshot_keeps_the_levels_the_masks_the_latched_pulse_and_the_ipis() {
    fn prepared() -> (Arc<Mutex<Aic>>, Vec<Arc<Line>>) {
        let (aic, lines) = aic(2);
        let line = Aic::irq_line(&aic, 338);
        let mut guard = aic.lock();
        linux_init(&mut guard);
        guard.write_register(0, TARGET_CPU + 338 * 4, 1 << 1);
        guard.write_register(0, MASK_CLR + (338 / 32) * 4, 1 << (338 % 32));
        guard.pulse_irq(704);
        // IRQ 33: bit 1 of word 1.
        guard.write_register(0, SW_SET + 4, 1 << 1);
        guard.write_register(0, MASK_CLR + 4, 1 << 1);
        // CPU 1 sends to CPU 0, bit 0 of the mask.
        guard.write_register(1, IPI_SEND, 1);
        drop(guard);
        line.set_level(true);
        (aic, lines)
    }
    /// What the guest reads, and the lines after each read.
    fn answers(aic: &mut Aic, lines: &[Arc<Line>]) -> Vec<(u32, bool, bool)> {
        let mut got = Vec::new();
        let mut note = |value: u32, lines: &[Arc<Line>]| {
            got.push((value, high(&lines[0]), high(&lines[1])));
        };
        note(aic.read_register(0, IPI_ACK), lines);
        note(aic.read_register(0, HW_STATE + (338 / 32) * 4), lines);
        note(aic.read_register(0, TARGET_CPU + 338 * 4), lines);
        note(aic.read_register(1, EVENT), lines);
        note(aic.read_register(0, EVENT), lines);
        aic.write_register(0, MASK_CLR + (704 / 32) * 4, 1 << (704 % 32));
        note(aic.read_register(0, EVENT), lines);
        aic.write_register(0, IPI_MASK_CLR, IPI_OTHER);
        note(aic.read_register(0, EVENT), lines);
        note(aic.read_register(0, EVENT), lines);
        got
    }

    let (first, first_lines) = prepared();
    assert!(high(&first_lines[0]), "the software bit, at CPU 0");
    assert!(high(&first_lines[1]), "the device's level, at CPU 1");
    let saved = first.lock().save_state().unwrap();

    let (second, second_lines) = aic(2);
    assert!(!high(&second_lines[0]) && !high(&second_lines[1]));
    second.lock().restore_state(&saved).unwrap();
    assert!(
        high(&second_lines[0]) && high(&second_lines[1]),
        "the restore drives the lines"
    );
    let expected = answers(&mut first.lock(), &first_lines);
    assert_eq!(answers(&mut second.lock(), &second_lines), expected);
    // The answers are those of the state, not of an empty controller.
    assert_eq!(expected[0].0, IPI_OTHER, "the IPI waits");
    assert_eq!(expected[3].0, EVENT_IRQ | 338);
    assert_eq!(expected[4].0, EVENT_IRQ | 33);
    assert_eq!(expected[5].0, EVENT_IRQ | 704, "the pulse, at its unmask");
    assert_eq!(expected[6].0, EVENT_IPI | 1);
    assert_eq!(expected[7], (0, false, false));

    // A section of another count of CPUs is refused.
    let (other, _) = aic(4);
    assert!(other.lock().restore_state(&saved).is_err());
}
