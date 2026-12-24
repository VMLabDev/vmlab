//! Unit tests of the watchdog (P3 of phase asahi) against the Asahi page
//! "Watchdog Timer (WDT)" (W1) and what Linux's `apple_wdt.c` and m1n1's
//! `wdt.c` do with it (W4, W2), on a counter that the test moves.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

struct Fixture {
    wdt: Watchdog,
    now: Arc<AtomicU64>,
}

impl Fixture {
    fn new() -> Self {
        let now = Arc::new(AtomicU64::new(1_000));
        let clock = now.clone();
        Self {
            wdt: Watchdog::new(Arc::new(move || clock.load(Ordering::SeqCst))),
            now,
        }
    }

    fn advance(&self, ticks: u64) {
        self.now.fetch_add(ticks, Ordering::SeqCst);
    }
}

const WD1: u64 = 0x10;

#[test]
fn the_boot_hands_over_the_second_set_running_with_120_seconds_and_m1n1_disables_it() {
    let mut f = Fixture::new();
    assert_eq!(f.wdt.read_register(WD1 + CTRL), CTRL_RESET_EN);
    assert_eq!(f.wdt.read_register(WD1 + ALARM), BOOT_TIMEOUT);
    f.advance(FREQUENCY);
    assert_eq!(f.wdt.read_register(WD1 + COUNT), FREQUENCY as u32);
    assert!(!f.wdt.poll());
    f.advance(119 * FREQUENCY);
    assert!(f.wdt.poll(), "120 seconds without m1n1: a reset");
    // m1n1's wdt_disable: 0 into the control.
    f.wdt.reset().unwrap();
    f.wdt.write_register(WD1 + CTRL, 0);
    f.advance(200 * FREQUENCY);
    assert!(!f.wdt.poll());
}

#[test]
fn linux_starts_pings_and_stops_it_and_a_missed_ping_resets_the_machine() {
    let mut f = Fixture::new();
    f.wdt.write_register(WD1 + CTRL, 0);
    // apple_wdt_start: count 0, the timeout in ticks, RESET_EN.
    f.wdt.write_register(WD1 + COUNT, 0);
    f.wdt.write_register(WD1 + ALARM, 30 * FREQUENCY as u32);
    f.wdt.write_register(WD1 + CTRL, CTRL_RESET_EN);
    for _ in 0..5 {
        f.advance(20 * FREQUENCY);
        assert!(!f.wdt.poll());
        f.wdt.write_register(WD1 + COUNT, 0); // the ping
    }
    f.advance(29 * FREQUENCY);
    assert!(!f.wdt.poll());
    f.advance(FREQUENCY);
    assert!(f.wdt.poll(), "the counter reached the compare value");
}

#[test]
fn the_restart_of_linux_and_the_reboot_of_m1n1_reset_at_once() {
    // apple_wdt_restart: RESET_EN, compare 0, count 0.
    let mut f = Fixture::new();
    f.wdt.write_register(WD1 + CTRL, CTRL_RESET_EN);
    f.wdt.write_register(WD1 + ALARM, 0);
    f.wdt.write_register(WD1 + COUNT, 0);
    assert!(f.wdt.poll());
    // m1n1's wdt_reboot: compare 0x100000, count 0, control 4.
    let mut f = Fixture::new();
    f.wdt.write_register(WD1 + CTRL, 0);
    f.wdt.write_register(WD1 + ALARM, 0x10_0000);
    f.wdt.write_register(WD1 + COUNT, 0);
    f.wdt.write_register(WD1 + CTRL, CTRL_RESET_EN);
    f.advance(0x0f_ffff);
    assert!(!f.wdt.poll());
    f.advance(1);
    assert!(f.wdt.poll());
}

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

#[test]
fn the_interrupt_status_is_set_at_the_compare_value_and_cleared_by_a_write_of_one() {
    let mut f = Fixture::new();
    let line = Arc::new(Line::default());
    f.wdt.set_irq(line.clone());
    f.wdt.write_register(WD1 + CTRL, 0);
    f.wdt.write_register(0x20 + ALARM, 100);
    f.wdt.write_register(0x20 + COUNT, 0);
    f.wdt.write_register(0x20 + CTRL, CTRL_IRQ_EN);
    f.advance(99);
    assert!(!f.wdt.poll());
    assert!(!line.0.load(Ordering::SeqCst));
    f.advance(1);
    assert!(!f.wdt.poll(), "no RESET_EN: no reset");
    assert!(line.0.load(Ordering::SeqCst));
    assert_eq!(
        f.wdt.read_register(0x20 + CTRL),
        CTRL_IRQ_EN | CTRL_IRQ_STATUS
    );
    f.wdt.write_register(0x20 + COUNT, 0);
    f.wdt
        .write_register(0x20 + CTRL, CTRL_IRQ_EN | CTRL_IRQ_STATUS);
    assert!(!line.0.load(Ordering::SeqCst));
}

#[test]
fn the_counter_wraps_at_32_bits() {
    let mut f = Fixture::new();
    f.wdt.write_register(WD1 + CTRL, 0);
    f.wdt.write_register(WD1 + COUNT, u32::MAX - 1);
    f.advance(3);
    assert_eq!(f.wdt.read_register(WD1 + COUNT), 1);
}

/// Card #3118: the watchdog that a guest arms for its sleep does not bite
/// after a sleep that is longer than its time, and it goes on from where it
/// stood. A snapshot of the sleeping machine keeps that.
#[test]
fn the_counters_stand_still_while_the_machine_sleeps() {
    let mut f = Fixture::new();
    f.wdt.write_register(WD1 + ALARM, 60 * FREQUENCY as u32);
    f.wdt.write_register(WD1 + COUNT, 0);
    f.wdt.write_register(WD1 + CTRL, CTRL_RESET_EN);
    f.advance(FREQUENCY);
    f.wdt.set_stopped(true);
    let asleep = f.wdt.save_state().unwrap();
    f.wdt.set_stopped(false);
    f.wdt.restore_state(&asleep).unwrap();
    f.advance(1200 * FREQUENCY);
    assert!(!f.wdt.poll());
    f.wdt.set_stopped(false);
    assert!(!f.wdt.poll());
    assert_eq!(f.wdt.read_register(WD1 + COUNT), FREQUENCY as u32);
    f.advance(59 * FREQUENCY - 1);
    assert!(!f.wdt.poll());
    f.advance(1);
    assert!(f.wdt.poll());
}
