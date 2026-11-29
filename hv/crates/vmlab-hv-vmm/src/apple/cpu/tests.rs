//! Unit tests of the cores of card Z2: the identity, the stored rows and
//! the fast IPI in its four kinds against the Asahi page "System
//! Registers" (W1), and the FIQ line with its sources.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

struct Fixture {
    cores: Cores,
    lines: Vec<Arc<Line>>,
    now: Arc<AtomicU64>,
    el1: State,
}

fn cores(cpus: usize) -> Fixture {
    let lines: Vec<Arc<Line>> = (0..cpus).map(|_| Arc::new(Line::default())).collect();
    let now = Arc::new(AtomicU64::new(100));
    let clock = now.clone();
    let cores = Cores::new(
        lines
            .iter()
            .map(|line| Arc::new(CoreFiq::new(line.clone())))
            .collect(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    let mut el1 = State::reset_as(0, &vmlab_hv_tcg_aarch64::sysreg::V8_0);
    el1.context.el = 1;
    Fixture {
        cores,
        lines,
        now,
        el1,
    }
}

impl Fixture {
    fn msr(&self, id: usize, encoding: u16, value: u64) -> Option<u64> {
        self.cores.register(id, &self.el1, encoding, Some(value))
    }

    fn mrs(&self, id: usize, encoding: u16) -> Option<u64> {
        self.cores.register(id, &self.el1, encoding, None)
    }

    fn fiq(&self, id: usize) -> bool {
        self.lines[id].0.load(Ordering::SeqCst)
    }
}

#[test]
fn the_cores_have_the_part_numbers_and_affinities_of_an_m1() {
    let midrs: Vec<u64> = (0..8).map(|id| midr(id) >> 4 & 0xfff).collect();
    assert_eq!(midrs, [0x22, 0x22, 0x22, 0x22, 0x23, 0x23, 0x23, 0x23]);
    assert!(
        (0..8).all(|id| midr(id) >> 24 == 0x61),
        "Apple's implementer"
    );
    let affinities: Vec<u64> = (0..8).map(affinity).collect();
    assert_eq!(
        affinities,
        [0, 1, 2, 3, 0x10100, 0x10101, 0x10102, 0x10103],
        "the reg of the cpu@ nodes of t8103.dtsi"
    );
    assert_eq!(adt_reg(5), 0x101, "core 1 of cluster 1, as m1n1 reads it");
    let mut state = State::reset_as(0, &vmlab_hv_tcg_aarch64::sysreg::V8_0);
    identify(&mut state, 6);
    use vmlab_hv_tcg_aarch64::sysreg::reg;
    assert_eq!(state.system.regs[reg::MPIDR_EL1], 0x8001_0102);
}

#[test]
fn the_stored_rows_are_no_rows_of_the_core_and_keep_what_is_written_per_core() {
    for (name, encoding) in STORED {
        assert!(
            sysreg::find(*encoding).is_none(),
            "{name} is a row of the core: the hook never sees it"
        );
    }
    let mut seen = std::collections::BTreeSet::new();
    assert!(STORED.iter().all(|(_, encoding)| seen.insert(*encoding)));
    let f = cores(2);
    let hid4 = STORED.iter().find(|(name, _)| *name == "HID4").unwrap().1;
    assert_eq!(f.mrs(0, hid4), Some(0));
    f.msr(0, hid4, 0x1234);
    assert_eq!(f.mrs(0, hid4), Some(0x1234));
    assert_eq!(f.mrs(1, hid4), Some(0), "each core has its own");
    // At EL0 and outside the table the core takes the Undefined exception.
    let mut el0 = f.el1.clone();
    el0.context.el = 0;
    assert_eq!(f.cores.register(0, &el0, hid4, None), None);
    assert_eq!(f.mrs(0, row(0, 15, 2, 0)), None, "HID2 is not in the table");
    f.cores.start_core(0);
    assert_eq!(f.mrs(0, hid4), Some(0), "a core starts with its rows at 0");
}

#[test]
fn a_fast_ipi_raises_the_target_s_fiq_until_it_clears_the_pending_bit() {
    // Linux's aic_ipi_send_fast within the P cluster, then across.
    let f = cores(8);
    f.msr(4, IPI_RR_LOCAL, 2);
    assert!(f.fiq(6), "core 2 of the writer's cluster is CPU 6");
    assert!((0..8).filter(|id| *id != 6).all(|id| !f.fiq(id)));
    assert_eq!(f.mrs(6, IPI_SR), Some(1));
    f.msr(6, IPI_SR, 1);
    assert!(!f.fiq(6));
    assert_eq!(f.mrs(6, IPI_SR), Some(0));
    // m1n1's smp_send_ipi: the core in bits 7:0, the cluster in 23:16.
    f.msr(0, IPI_RR_GLOBAL, 1 << 16 | 3);
    assert!(f.fiq(7));
    f.msr(7, IPI_RR_GLOBAL, 1);
    assert!(f.fiq(1));
    // A request to a core that the machine lacks reaches no core.
    let small = cores(2);
    small.msr(0, IPI_RR_GLOBAL, 1 << 16);
    small.msr(0, IPI_RR_LOCAL, 3);
    assert!(!small.fiq(0) && !small.fiq(1));
}

#[test]
fn a_deferred_ipi_waits_for_the_count_of_ipi_cr_and_a_retract_cancels_it() {
    let f = cores(2);
    f.msr(0, IPI_CR, 240);
    assert_eq!(f.mrs(1, IPI_CR), Some(240), "one register for the machine");
    f.msr(0, IPI_RR_LOCAL, 2 << 28 | 1);
    f.cores.poll();
    assert!(!f.fiq(1));
    f.now.fetch_add(239, Ordering::SeqCst);
    f.cores.poll();
    assert!(!f.fiq(1));
    f.now.fetch_add(1, Ordering::SeqCst);
    f.cores.poll();
    assert!(f.fiq(1), "it arrives at its count");
    f.msr(1, IPI_SR, 1);
    f.msr(0, IPI_RR_LOCAL, 2 << 28 | 1);
    f.msr(0, IPI_RR_LOCAL, 1 << 28 | 1);
    f.now.fetch_add(1000, Ordering::SeqCst);
    f.cores.poll();
    assert!(!f.fiq(1), "retracted before it arrived");
    // The fourth kind, no wake, arrives at once.
    f.msr(1, IPI_RR_LOCAL, 3 << 28);
    assert!(f.fiq(0));
}

#[test]
fn the_fiq_line_is_high_while_any_source_is() {
    let f = cores(1);
    let timer = FiqSource {
        fiq: f.cores.fiq(0).clone(),
        source: FIQ_TIMER_VIRTUAL,
    };
    timer.set_level(true);
    assert!(f.fiq(0));
    f.msr(0, IPI_RR_LOCAL, 0);
    timer.set_level(false);
    assert!(f.fiq(0), "the fast IPI holds it");
    f.msr(0, IPI_SR, 1);
    assert!(!f.fiq(0));
    f.msr(0, IPI_RR_LOCAL, 0);
    f.cores.reset();
    assert!(!f.fiq(0), "a reset clears the pending bit");
}
