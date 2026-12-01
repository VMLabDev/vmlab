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

/// A2b of card Z5 under `apple-m1`: the guest timers reach the FIQ line
/// only while their bit of `VM_TMR_FIQ_ENA_EL2` is set (bit 0 the virtual,
/// bit 1 the physical, as Linux's AIC driver writes them), the timers of
/// EL2 and the fast IPI always do, and a start of the core puts the row
/// back at the page's 3. The CPU of the bring-up gates nothing.
#[test]
fn vm_tmr_fiq_ena_lets_the_guest_timers_reach_the_fiq_line_under_apple_m1() {
    let line = Arc::new(Line::default());
    let m1 = Cores::with_model(
        Model::AppleM1,
        vec![Arc::new(CoreFiq::new(line.clone()))],
        Arc::new(|| 0),
    );
    let state = State::reset_at_el2(0, model(0));
    let high = || line.0.load(Ordering::SeqCst);
    let source = |source| FiqSource {
        fiq: m1.fiq(0).clone(),
        source,
    };
    assert_eq!(m1.register(0, &state, VM_TMR_FIQ_ENA, None), Some(3));
    let (physical, virtual_) = (source(FIQ_TIMER_PHYSICAL), source(FIQ_TIMER_VIRTUAL));
    physical.set_level(true);
    assert!(high(), "the page's 3 lets both through");
    // Linux at EL2 clears both (`aic_init_cpu`).
    m1.register(0, &state, VM_TMR_FIQ_ENA, Some(0));
    assert!(
        !high(),
        "the physical guest timer no longer reaches the line"
    );
    virtual_.set_level(true);
    assert!(!high());
    m1.register(0, &state, VM_TMR_FIQ_ENA, Some(1));
    assert!(high(), "bit 0 is the virtual guest timer");
    m1.register(0, &state, VM_TMR_FIQ_ENA, Some(0));
    virtual_.set_level(false);
    m1.register(0, &state, VM_TMR_FIQ_ENA, Some(2));
    assert!(high(), "bit 1 is the physical guest timer");
    m1.register(0, &state, VM_TMR_FIQ_ENA, Some(0));
    physical.set_level(false);
    for source in [FIQ_TIMER_HYP_PHYSICAL, FIQ_TIMER_HYP_VIRTUAL] {
        let timer = FiqSource {
            fiq: m1.fiq(0).clone(),
            source,
        };
        timer.set_level(true);
        assert!(high(), "a timer of EL2 is no guest timer");
        timer.set_level(false);
        assert!(!high());
    }
    physical.set_level(true);
    m1.start_core(0);
    assert!(high(), "a start puts the row back at 3");
    assert_eq!(m1.register(0, &state, VM_TMR_FIQ_ENA, None), Some(3));

    let f = cores(1);
    let timer = FiqSource {
        fiq: f.cores.fiq(0).clone(),
        source: FIQ_TIMER_PHYSICAL,
    };
    f.msr(0, VM_TMR_FIQ_ENA, 0);
    timer.set_level(true);
    assert!(f.fiq(0), "the bring-up CPU gates nothing");
}

/// P2 of phase asahi for card Z3: a flat image of our own, with no
/// firmware, runs on one core of each type of `apple-m1` with the machine's
/// register hook. For each Apple register of the table, and for the two
/// fast IPI requests, it reads the register, writes a pattern and reads it
/// again; its vector of the Undefined Instruction exception puts `0xdead`
/// in the result and goes on at the next instruction. The results are
/// checked against the access and the value of the page "System Register
/// Dumps" (W1): a register reads its value of the core type, keeps a write
/// when it is read-write and refuses it when it is read-only, and is
/// undefined on the type that lacks it.
mod p2 {
    use super::*;
    use vmlab_hv_tcg::FlatMemory;
    use vmlab_hv_tcg_aarch64::sysreg::reg;
    use vmlab_hv_tcg_aarch64::{Cpu, Stop};

    const BASE: u64 = 0x4000_0000;
    const CODE: u64 = BASE + 0x800;
    const RESULTS: u64 = BASE + 0x2_0000;
    const PATTERN: u64 = 0x0123_4567_89ab_cdef;
    const UNDEFINED: u64 = 0xdead;
    const ELR_EL1: u32 = 0xc201;

    fn mrs(rt: u32, encoding: u32) -> u32 {
        0xd520_0000 | encoding << 5 | rt
    }

    fn msr(encoding: u32, rt: u32) -> u32 {
        0xd500_0000 | encoding << 5 | rt
    }

    /// str x1, [x10], #8
    const STORE: u32 = 0xf800_8541;
    /// movz x1, #0
    const CLEAR: u32 = 0xd280_0001;

    /// The image at `BASE`: the vector of a synchronous exception from EL1
    /// with SP_EL1 at `BASE + 0x200`, and the program at `CODE`, which ends
    /// in a branch to itself. Its end.
    fn image(program: &[u32]) -> (Vec<u8>, u64) {
        let mut data = vec![0u8; 0x3_0000];
        let handler = [
            mrs(9, ELR_EL1),
            0x9100_1129, // add x9, x9, #4
            msr(ELR_EL1, 9),
            0xd29b_d5a1, // movz x1, #0xdead
            0xd69f_03e0, // eret
        ];
        let mut put = |at: u64, words: &[u32]| {
            for (n, word) in words.iter().enumerate() {
                let offset = (at - BASE) as usize + n * 4;
                data[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
            }
        };
        put(BASE + 0x200, &handler);
        put(CODE, program);
        let end = CODE + program.len() as u64 * 4;
        put(end, &[0x1400_0000]);
        (data, end)
    }

    /// Run `program` on core `id` of an `apple-m1` machine of eight cores,
    /// to its end, with the register and instruction hooks of the machine.
    /// The results that it stored, one word each.
    fn run(f: &Arc<Cores>, id: usize, program: &[u32]) -> (Vec<u64>, Cpu<FlatMemory>) {
        let (data, end) = image(program);
        let mut state = State::reset_as(CODE, model(id));
        state.system.regs[reg::VBAR_EL1] = BASE;
        state.set_x(2, PATTERN);
        state.set_x(10, RESULTS);
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
        let cores = f.clone();
        cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
            cores.register(id, state, encoding, write)
        }));
        cpu.hooks.instruction = Some(instruction);
        let mut budget = 1000 + 16 * program.len() as u64;
        while cpu.state.pc() != end {
            assert_eq!(cpu.run(1000), Stop::Budget);
            budget = budget.checked_sub(1000).expect("the program ends");
        }
        let stored = (cpu.state.x(10) - RESULTS) as usize / 8;
        let bytes = cpu.memory.bytes();
        let at = (RESULTS - BASE) as usize;
        let results = (0..stored)
            .map(|n| {
                let word = &bytes[at + n * 8..at + n * 8 + 8];
                u64::from_le_bytes(word.try_into().unwrap())
            })
            .collect();
        (results, cpu)
    }

    fn m1_cores() -> Arc<Cores> {
        let lines: Vec<Arc<CoreFiq>> = (0..MAX_CPUS)
            .map(|_| Arc::new(CoreFiq::new(Arc::new(Line::default()))))
            .collect();
        Arc::new(Cores::with_model(Model::AppleM1, lines, Arc::new(|| 0)))
    }

    #[test]
    fn each_documented_register_reads_its_value_and_takes_a_write_under_its_access_on_both_core_types()
     {
        use super::super::super::pmu;
        let rows = &super::super::super::rows::M1_ROWS;
        assert_eq!(rows.len(), 366, "the 364 rows of the page and two");
        let mut seen = std::collections::BTreeSet::new();
        for row in rows.iter() {
            assert!(seen.insert(row.encoding), "{} twice", row.name);
            assert!(
                sysreg::find(row.encoding).is_none(),
                "{} is a row of the core: the hook never sees it",
                row.name
            );
        }
        let encodings: Vec<u16> = rows
            .iter()
            .map(|row| row.encoding)
            .chain([IPI_RR_LOCAL, IPI_RR_GLOBAL])
            .collect();
        let mut program = Vec::new();
        for encoding in &encodings {
            let encoding = u32::from(*encoding);
            program.extend([
                mrs(1, encoding),
                STORE,
                CLEAR,
                msr(encoding, 2),
                STORE,
                mrs(1, encoding),
                STORE,
            ]);
        }
        for id in [0, 4] {
            let f = m1_cores();
            let (results, _) = run(&f, id, &program);
            assert_eq!(results.len(), encodings.len() * 3);
            let mut present = 0;
            let mut first_count = (0, 0);
            for (n, row) in rows.iter().enumerate() {
                let got = &results[n * 3..n * 3 + 3];
                let value = if id == 0 { row.icestorm } else { row.firestorm };
                let want = match (value, row.access) {
                    (None, _) => [UNDEFINED; 3],
                    // The fast IPI's status: a write of 1 clears the pending
                    // bit, which is clear.
                    (Some(_), _) if row.encoding == IPI_SR => [0, 0, 0],
                    // The PMU of card Z6: a counter is 48 bits wide. The
                    // pattern in `PMCR0` and `PMCR1` enables counters 0 and
                    // 1, at both levels, and their fixed events count: from
                    // the write of `PMCR1` to the first read, which for
                    // counter 1 is seven instructions a row later than for
                    // counter 0, and after the write, the `STR` and the
                    // `MRS`.
                    (Some(_), _) if pmu::PMC.contains(&row.encoding) => {
                        let counting = pmu::PMC[..2].contains(&row.encoding);
                        let first = match (counting, row.encoding == pmu::PMC[0]) {
                            (false, _) => 0,
                            (true, true) => {
                                first_count = (n, got[0]);
                                got[0]
                            }
                            (true, false) => first_count.1 + 7 * (n - first_count.0) as u64,
                        };
                        let counted = if counting { 2 } else { 0 };
                        [first, 0, (PATTERN & pmu::COUNTER_MASK) + counted]
                    }
                    (Some(value), Access::Rw) => [value, 0, PATTERN],
                    (Some(value), Access::Ro) => [value, UNDEFINED, value],
                    (Some(_), Access::Wo) => [UNDEFINED, 0, UNDEFINED],
                };
                present += usize::from(value.is_some());
                assert_eq!(got, want, "core {id}: {} {:#06x}", row.name, row.encoding);
            }
            // The fast IPI requests are write-only.
            let tail = &results[rows.len() * 3..];
            assert_eq!(tail, [UNDEFINED, 0, UNDEFINED, UNDEFINED, 0, UNDEFINED]);
            assert_eq!(f.rows(id).len(), present);
            // The two core types differ in their HID and EHID rows (M3).
            let missing = rows.len() - present;
            assert_eq!(missing, if id == 0 { 25 } else { 22 }, "core {id}");
        }
    }

    #[test]
    fn the_fast_ipi_runs_in_its_four_kinds_from_an_image() {
        // CPU 0 (cluster 0) asks for core 1 of cluster 1, CPU 5, now; then
        // a deferred request to CPU 6, retracted; then "no wake" to CPU 7.
        let f = m1_cores();
        let global = u32::from(IPI_RR_GLOBAL);
        let program = [
            0xd2a00021, // movz x1, #0x1, lsl #16: now, to CPU 5
            0xf2800021, // movk x1, #1
            msr(global, 1),
            0xd2a40021, // movz x1, #0x2001, lsl #16: deferred, to CPU 6
            0xf2800041, // movk x1, #2
            msr(global, 1),
            0xd2a20021, // movz x1, #0x1001, lsl #16: retract, CPU 6
            0xf2800041, // movk x1, #2
            msr(global, 1),
            0xd2a60021, // movz x1, #0x3001, lsl #16: no wake, to CPU 7
            0xf2800061, // movk x1, #3
            msr(global, 1),
        ];
        run(&f, 0, &program);
        let pending: Vec<bool> = (0..MAX_CPUS)
            .map(|id| f.fiq(id).sources() & FIQ_FAST_IPI != 0)
            .collect();
        assert_eq!(
            pending,
            [false, false, false, false, false, true, false, true]
        );
        f.poll();
        assert_eq!(f.fiq(6).sources() & FIQ_FAST_IPI, 0, "retracted");
    }

    #[test]
    fn sdsb_is_a_barrier_and_the_rest_of_the_apple_range_is_undefined() {
        let f = m1_cores();
        // movz x1, #0 ; sdsb osh, nsh, ish, sy ; str x1 ; then the word
        // after them and gexit, each with its result.
        let program = [
            CLEAR,
            0x0020_1460,
            0x0020_1461,
            0x0020_1462,
            0x0020_1463,
            STORE,
            CLEAR,
            0x0020_1464,
            STORE,
            CLEAR,
            0x0020_1400,
            STORE,
        ];
        let (results, cpu) = run(&f, 4, &program);
        assert_eq!(results, [0, UNDEFINED, UNDEFINED]);
        let unknown: Vec<String> = cpu.unknown.iter().map(ToString::to_string).collect();
        assert_eq!(
            unknown,
            [
                "undefined instruction 00201400",
                "undefined instruction 00201464"
            ]
        );
    }

    #[test]
    fn the_two_core_types_of_apple_m1_have_their_identity_and_the_sets_of_vmlab_v8_5_el2() {
        use vmlab_hv_tcg_aarch64::sysreg::{APPLE_M1_FIRESTORM, APPLE_M1_ICESTORM, V8_5_EL2};
        let ice = State::reset_as(0, &APPLE_M1_ICESTORM);
        let fire = State::reset_as(0, &APPLE_M1_FIRESTORM);
        let v85 = State::reset_as(0, &V8_5_EL2);
        let at = sysreg::index;
        assert_eq!(ice.system.regs[at("MIDR_EL1")], midr(0));
        assert_eq!(fire.system.regs[at("MIDR_EL1")], midr(4));
        assert_eq!(ice.system.regs[at("AIDR_EL1")], 0);
        for name in [
            "ID_AA64PFR0_EL1",
            "ID_AA64PFR1_EL1",
            "ID_AA64ISAR0_EL1",
            "ID_AA64ISAR1_EL1",
            "ID_AA64ISAR2_EL1",
            "ID_AA64MMFR1_EL1",
            "ID_AA64MMFR2_EL1",
            "ID_AA64DFR0_EL1",
        ] {
            assert_eq!(
                ice.system.regs[at(name)],
                v85.system.regs[at(name)],
                "{name}"
            );
            assert_eq!(
                fire.system.regs[at(name)],
                v85.system.regs[at(name)],
                "{name}"
            );
        }
        // EL2 with VHE (Z5, E1), and no pointer authentication (C4): the
        // APA, API, GPA and GPI fields of ID_AA64ISAR1_EL1 are 0. The
        // physical address size is the M1's 40 bits (Z3, U3), not the 52
        // of `vmlab-v8.5-el2`'s leader.
        assert_eq!(ice.system.regs[at("ID_AA64PFR0_EL1")] >> 8 & 0xf, 1);
        assert_eq!(ice.system.regs[at("ID_AA64MMFR1_EL1")] >> 8 & 0xf, 1);
        assert_eq!(ice.system.regs[at("ID_AA64MMFR0_EL1")] & 0xf, 2);
        assert_eq!(ice.system.regs[at("ID_AA64ISAR1_EL1")] & 0xff00_0ff0, 0);
        assert!(ice.has_el2() && fire.has_el2());
        assert_eq!(
            ice.system.regs[sysreg::reg::HCR_EL2] & sysreg::HCR_E2H,
            sysreg::HCR_E2H
        );
        assert_eq!(APPLE_M1_ICESTORM.features, V8_5_EL2.features);
        assert_ne!(APPLE_M1_ICESTORM.ccsidr, APPLE_M1_FIRESTORM.ccsidr);
        assert_eq!(Model::AppleM1.cpu(3).ccsidr, APPLE_M1_ICESTORM.ccsidr);
        assert_eq!(Model::AppleM1.cpu(7).ccsidr, APPLE_M1_FIRESTORM.ccsidr);
        assert!(
            sysreg::model_named("apple-m1").is_none(),
            "no virt machine has it"
        );
    }

    /// P2 for card Z6: a flat image enables counters 0 to 3 of the core
    /// PMU, counter 2 on `INST_ALL` (0x8c) and counter 3 on an event that
    /// does not count here, runs eight `NOP`s and reads the counters. Each
    /// counts the instructions after the write of `PMCR0` up to and
    /// including the `MRS` that reads it, the cycle counter too (C8).
    #[test]
    fn the_core_pmu_counts_the_instructions_of_an_image() {
        use super::super::super::pmu::{PMC, PMCR0, PMCR1, PMESR0, PMSR};
        let f = m1_cores();
        let nop = 0xd503_201f;
        let mut program = vec![
            0xd2a0_01e1, // movz x1, #0xf, lsl #16: EL1 for counters 0 to 3
            0xf281_e001, // movk x1, #0xf00: EL0 for them
            msr(PMCR1.into(), 1),
            0xd280_0001 | 0x058c << 5, // movz x1, #0x58c: 0x8c on 2, 0x05 on 3
            msr(PMESR0.into(), 1),
            0xd280_01e1, // movz x1, #0xf: enable counters 0 to 3
            msr(PMCR0.into(), 1),
        ];
        program.extend([nop; 8]);
        for n in [1, 0, 2, 3] {
            program.extend([mrs(1, PMC[n].into()), STORE]);
        }
        program.extend([mrs(1, PMSR.into()), STORE]);
        for id in [0, 4] {
            let (results, _) = run(&f, id, &program);
            assert_eq!(results, [9, 11, 13, 0, 0], "core {id}");
        }
    }

    /// P2 for card Z6: the overflow. A counter set 16 instructions short of
    /// bit 47, with its interrupt on and the PMU in the FIQ mode, overflows
    /// in a run of `NOP`s: `PMSR` shows it, `PMCR0` has its active bit and
    /// the PMU's FIQ source is high. The handler of Linux drops the source
    /// by writing the mode off with the active bit clear, and clears the
    /// overflow by writing the counter.
    #[test]
    fn a_counter_of_the_core_pmu_overflows_at_bit_47_and_raises_the_fiq() {
        use super::super::super::pmu::{PMC, PMCR0, PMCR1, PMSR};
        let f = m1_cores();
        let nop = 0xd503_201f;
        let mut program = vec![
            0xd2a0_0041, // movz x1, #0x2, lsl #16: EL1 for counter 1
            msr(PMCR1.into(), 1),
            0xd2c0_0001 | 0x8000 << 5, // movz x1, #0x8000, lsl #32: bit 47
            0xd100_4021,               // sub x1, x1, #16
            msr(PMC[1].into(), 1),
            0xd284_8041, // movz x1, #0x2402: counter 1, its interrupt, mode FIQ
            msr(PMCR0.into(), 1),
        ];
        program.extend([nop; 20]);
        program.extend([mrs(1, PMSR.into()), STORE, mrs(1, PMCR0.into()), STORE]);
        let (results, _) = run(&f, 0, &program);
        assert_eq!(results, [1 << 1, 0x2402 | 1 << 11]);
        assert_ne!(f.fiq(0).sources() & FIQ_PMU, 0, "the PMU raises the FIQ");
        let (results, _) = run(
            &f,
            0,
            &[
                0xd284_0041, // movz x1, #0x2002: the mode off, no active bit
                msr(PMCR0.into(), 1),
                CLEAR,
                msr(PMC[1].into(), 1),
                mrs(1, PMSR.into()),
                STORE,
            ],
        );
        assert_eq!(results, [0]);
        assert_eq!(f.fiq(0).sources() & FIQ_PMU, 0, "the handler drops it");
    }
}

/// The core PMU of card Z6 at the hook, with the instruction count that the
/// CPU gives it (`State::retired`) and that its vCPU gives after a slice.
mod pmu {
    use super::*;
    use crate::apple::pmu::{PMC, PMCR0, PMCR1, PMESR1, PMSR};

    fn m1() -> (Arc<Cores>, State) {
        let lines: Vec<Arc<CoreFiq>> = (0..2)
            .map(|_| Arc::new(CoreFiq::new(Arc::new(Line::default()))))
            .collect();
        let mut state = State::reset_as(0, model(0));
        state.context.el = 1;
        (
            Arc::new(Cores::with_model(Model::AppleM1, lines, Arc::new(|| 0))),
            state,
        )
    }

    fn at(state: &mut State, retired: u64) -> &State {
        state.retired = retired;
        state
    }

    #[test]
    fn the_slice_ends_at_the_next_overflow_and_the_count_after_it_raises_the_fiq() {
        let (cores, mut state) = m1();
        let left = Arc::new(AtomicU64::new(0));
        let count = left.clone();
        cores.set_leave(
            0,
            Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        );
        assert_eq!(cores.pmu_deadline(0), None);
        cores.register(0, at(&mut state, 100), PMCR1, Some(1 << 9));
        cores.register(0, at(&mut state, 101), PMC[1], Some((1 << 47) - 50));
        assert_eq!(left.load(Ordering::SeqCst), 0, "nothing interrupts yet");
        cores.register(0, at(&mut state, 102), PMCR0, Some(0x2402));
        assert_eq!(cores.pmu_deadline(0), Some(152));
        assert_eq!(left.load(Ordering::SeqCst), 1, "the write ends the slice");
        cores.pmu_ran(0, 151);
        assert_eq!(cores.fiq(0).sources() & FIQ_PMU, 0);
        cores.pmu_ran(0, 152);
        assert_ne!(cores.fiq(0).sources() & FIQ_PMU, 0);
        assert_eq!(cores.register(0, at(&mut state, 153), PMSR, None), Some(2));
        assert_eq!(
            cores.register(0, at(&mut state, 154), PMC[1], None),
            Some((1 << 47) + 2)
        );
        // The next overflow is past the wrap of the 48 bits.
        assert_eq!(cores.pmu_deadline(0), Some(154 + (1 << 48) - 2));
        // The other core counted nothing.
        assert_eq!(cores.register(1, &state, PMC[1], None), Some(0));
    }

    #[test]
    fn a_counter_stops_while_disabled_without_a_level_on_another_event_and_on_pmi_when_asked() {
        let (cores, mut state) = m1();
        cores.register(0, at(&mut state, 0), PMCR0, Some(0b11 << 32 | 0xff));
        cores.register(0, at(&mut state, 0), PMESR1, Some(0x8c_02_05_8c));
        cores.register(0, at(&mut state, 0), PMCR1, Some(0x3 << 48 | 0xfe << 16));
        cores.pmu_ran(0, 10);
        let read = |cores: &Cores, state: &mut State, n: usize| {
            cores.register(0, at(state, 10), PMC[n], None).unwrap()
        };
        // Counter 0 has no level bit; 6 and 9 count instructions, 8 cycles
        // and 7 an event that stands still.
        let got: Vec<u64> = (0..10).map(|n| read(&cores, &mut state, n)).collect();
        assert_eq!(got, [0, 10, 0, 0, 0, 0, 10, 0, 10, 10]);
        // Bit 20 stops the counters while the interrupt is active.
        cores.register(0, at(&mut state, 10), PMCR0, Some(1 << 20 | 1 << 11 | 0xff));
        cores.pmu_ran(0, 30);
        assert_eq!(read(&cores, &mut state, 1), 10);
    }

    #[test]
    fn the_counters_keep_their_values_through_a_snapshot_and_a_start_clears_them() {
        let (cores, mut state) = m1();
        cores.register(0, at(&mut state, 0), PMCR1, Some(1 << 17));
        cores.register(0, at(&mut state, 0), PMCR0, Some(1 << 1));
        cores.pmu_ran(0, 1000);
        let saved = cores.save().unwrap();
        let (other, mut state2) = m1();
        other.restore(&saved).unwrap();
        // The vCPU of the restored machine counts from its own count.
        other.pmu_ran(0, 5);
        other.pmu_ran(0, 25);
        assert_eq!(
            other.register(0, at(&mut state2, 25), PMC[1], None),
            Some(1020)
        );
        other.start_core(0);
        assert_eq!(
            other.register(0, at(&mut state2, 40), PMC[1], None),
            Some(0)
        );
    }

    #[test]
    fn the_bring_up_cpu_keeps_the_pmu_registers_as_stored_rows() {
        let f = cores(1);
        f.msr(0, PMCR1, 1 << 17);
        f.msr(0, PMCR0, 1 << 1);
        f.msr(0, PMC[1], u64::MAX);
        f.cores.pmu_ran(0, 1000);
        assert_eq!(f.mrs(0, PMC[1]), Some(u64::MAX));
        assert_eq!(f.cores.pmu_deadline(0), None);
    }
}
