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
    let cores = Cores::with_model(
        Model::AppleM1,
        vec![Arc::new(CoreFiq::new(line.clone()))],
        Arc::new(|| 0),
    );
    let state = State::reset_at_el2(0, model(0));
    let high = || line.0.load(Ordering::SeqCst);
    let source = |source| FiqSource {
        fiq: cores.fiq(0).clone(),
        source,
    };
    assert_eq!(cores.register(0, &state, VM_TMR_FIQ_ENA, None), Some(3));
    let (physical, virtual_) = (source(FIQ_TIMER_PHYSICAL), source(FIQ_TIMER_VIRTUAL));
    physical.set_level(true);
    assert!(high(), "the page's 3 lets both through");
    // Linux at EL2 clears both (`aic_init_cpu`).
    cores.register(0, &state, VM_TMR_FIQ_ENA, Some(0));
    assert!(!high(), "the physical guest timer no longer reaches the line");
    virtual_.set_level(true);
    assert!(!high());
    cores.register(0, &state, VM_TMR_FIQ_ENA, Some(1));
    assert!(high(), "bit 0 is the virtual guest timer");
    cores.register(0, &state, VM_TMR_FIQ_ENA, Some(0));
    virtual_.set_level(false);
    cores.register(0, &state, VM_TMR_FIQ_ENA, Some(2));
    assert!(high(), "bit 1 is the physical guest timer");
    cores.register(0, &state, VM_TMR_FIQ_ENA, Some(0));
    physical.set_level(false);
    for source in [FIQ_TIMER_HYP_PHYSICAL, FIQ_TIMER_HYP_VIRTUAL] {
        let timer = FiqSource {
            fiq: cores.fiq(0).clone(),
            source,
        };
        timer.set_level(true);
        assert!(high(), "a timer of EL2 is no guest timer");
        timer.set_level(false);
        assert!(!high());
    }
    physical.set_level(true);
    cores.start_core(0);
    assert!(high(), "a start puts the row back at 3");
    assert_eq!(cores.register(0, &state, VM_TMR_FIQ_ENA, None), Some(3));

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
            for (n, row) in rows.iter().enumerate() {
                let got = &results[n * 3..n * 3 + 3];
                let value = if id == 0 { row.icestorm } else { row.firestorm };
                let want = match (value, row.access) {
                    (None, _) => [UNDEFINED; 3],
                    // The fast IPI's status: a write of 1 clears the pending
                    // bit, which is clear.
                    (Some(_), _) if row.encoding == IPI_SR => [0, 0, 0],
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
}
