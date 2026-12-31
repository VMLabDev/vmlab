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

/// The registers of AMX at EL2 (card #2974): the core answers them, and the
/// section of the cores keeps what was written, from which a snapshot from
/// before the card gets its control registers.
#[test]
fn the_registers_of_amx_are_the_core_s_and_an_older_snapshot_gives_the_controls() {
    let lines = vec![Arc::new(CoreFiq::new(Arc::new(Line::default())))];
    let cores = Cores::with_model(Model::AppleM1, lines, Arc::new(|| 0));
    let mut state = State::reset_at_el2(0, model(0));
    assert_eq!(cores.hook(0, &mut state, amx::CTL_EL1, None), Some(0x100));
    let on = amx::ctl::EN | amx::ctl::SET_ONCE;
    cores.hook(0, &mut state, amx::CTL_EL1, Some(on));
    cores.hook(0, &mut state, amx::CTL_EL12, Some(5));
    assert_eq!(state.amx.ctl, [5, on]);
    assert_eq!(cores.hook(0, &mut state, amx::CTL_EL2, None), Some(on));
    assert_eq!(cores.hook(0, &mut state, amx::STATE_T, None), Some(0));
    amx::toggle(&mut state, true);
    assert_eq!(cores.hook(0, &mut state, amx::STATE_T, None), Some(1));
    let section = cores.save().unwrap();
    assert_eq!(amx_controls(&section, 0), Some([5, on]));
    assert_eq!(amx_controls(&section, 1), None);
    assert_eq!(amx_controls(b"{}", 0), None);
}

/// m1n1 runs AdvSIMD at EL2 without enabling it (card GZ2): the cores
/// start with CPTR_EL2.FPEN = 3, as iBoot leaves them.
#[test]
fn the_cores_start_at_el2_with_fp_on_as_iboot_leaves_them() {
    use vmlab_hv_tcg_aarch64::sysreg::{APPLE_M1_FIRESTORM, APPLE_M1_ICESTORM, reg};
    for (id, model) in [(0, &APPLE_M1_ICESTORM), (4, &APPLE_M1_FIRESTORM)] {
        let mut state = State::reset_at_el2(0, model);
        assert!(!state.context.fp, "a reset traps FP");
        identify(&mut state, id);
        assert_eq!(state.system.regs[reg::CPTR_EL2] >> 20 & 3, 3);
        assert!(state.context.fp, "core {id}");
    }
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
    use vmlab_hv_tcg_aarch64::asked::What;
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
        let (mut cpu, end) = start(f, id, program);
        let mut budget = 1000 + 16 * program.len() as u64;
        while cpu.state.pc() != end {
            assert_eq!(cpu.run(1000), Stop::Budget);
            budget = budget.checked_sub(1000).expect("the program ends");
        }
        (results(&cpu), cpu)
    }

    /// Core `id` of an `apple-m1` machine at the start of `program`, with
    /// the register and instruction hooks of the machine, and the end of
    /// the program.
    fn start(f: &Arc<Cores>, id: usize, program: &[u32]) -> (Cpu<FlatMemory>, u64) {
        let (data, end) = image(program);
        let mut state = State::reset_as(CODE, model(id));
        state.system.regs[reg::VBAR_EL1] = BASE;
        state.set_x(2, PATTERN);
        state.set_x(10, RESULTS);
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
        let cores = f.clone();
        cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
            cores.hook(id, state, encoding, write)
        }));
        cpu.hooks.instruction = Some(instruction);
        (cpu, end)
    }

    /// The results that the program of `cpu` stored, one word each.
    fn results(cpu: &Cpu<FlatMemory>) -> Vec<u64> {
        let stored = (cpu.state.x(10) - RESULTS) as usize / 8;
        let bytes = cpu.memory.bytes();
        let at = (RESULTS - BASE) as usize;
        (0..stored)
            .map(|n| {
                let word = &bytes[at + n * 8..at + n * 8 + 8];
                u64::from_le_bytes(word.try_into().unwrap())
            })
            .collect()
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
        let all = &super::super::super::rows::M1_ROWS;
        assert_eq!(all.len(), 364, "the 364 rows of the page");
        // The three of SPRR and GXF are the core's (card Z18, module
        // `gxf` below).
        let rows: Vec<_> = all
            .iter()
            .filter(|row| !vmlab_hv_tcg_aarch64::gxf::owns(row.encoding))
            .collect();
        assert_eq!(rows.len(), 361);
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
                    // The registers of AMX are the core's (card #2974). The
                    // program is at EL1: it has no name for the copy of EL2,
                    // `AMX_CTL_EL1` is its own copy, which the page reads as
                    // 0 under `AMX_CTL_EL12`, and `AMX_STATE_T` has bit 0.
                    _ if matches!(row.encoding, amx::CTL_EL12 | amx::CTL_EL2) => [UNDEFINED; 3],
                    _ if row.encoding == amx::CTL_EL1 => [0, 0, PATTERN],
                    _ if row.encoding == amx::STATE_T => [0, 0, PATTERN & 1],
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
                    // The counter alias (card MC6) reads the machine's
                    // counter, which is 0 here, and takes no write.
                    (Some(_), _) if row.encoding == CNTVCT_ALIAS => [0, UNDEFINED, 0],
                    // `L2C_ERR_STS` from the page's value, whose bit 56
                    // makes its two fault bits clear on a write of 1 (card
                    // Z22): the pattern's are set, and they read clear.
                    (Some(value), _) if row.encoding == L2C_ERR_STS => [
                        value,
                        0,
                        PATTERN & !(L2C_ERR_STS_ACCESS | L2C_ERR_STS_RECURSIVE),
                    ],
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
            // Beside them, the rows of the trace of macOS (card MC5).
            assert_eq!(
                f.rows(id).len(),
                present + super::super::super::trace_rows::TRACE_ROWS.len()
            );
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
        assert_eq!(
            ice.system.regs[at("AIDR_EL1")],
            vmlab_hv_tcg_aarch64::gxf::AIDR_GXF
                | amx::AIDR_AMX
                | vmlab_hv_tcg_aarch64::wkdm::AIDR_WKDM
        );
        for name in [
            "ID_AA64PFR0_EL1",
            "ID_AA64PFR1_EL1",
            "ID_AA64ISAR0_EL1",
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
        // EL2 with VHE (Z5, E1), and pointer authentication with an
        // IMPLEMENTATION DEFINED algorithm (C4, N30, card Z22): API 1 and
        // GPI 1 of ID_AA64ISAR1_EL1 beside its fields of `vmlab-v8.5-el2`,
        // APA and GPA 0. The physical address size is the M1's 40 bits
        // (Z3, U3), not the 52 of `vmlab-v8.5-el2`'s leader.
        assert_eq!(ice.system.regs[at("ID_AA64PFR0_EL1")] >> 8 & 0xf, 1);
        assert_eq!(ice.system.regs[at("ID_AA64MMFR1_EL1")] >> 8 & 0xf, 1);
        assert_eq!(ice.system.regs[at("ID_AA64MMFR0_EL1")] & 0xf, 2);
        // An ASID has 8 bits (card #3408): Linux prints an ASID allocator of
        // 256 entries on a Mac mini M1.
        assert_eq!(ice.system.regs[at("ID_AA64MMFR0_EL1")] >> 4 & 0xf, 0);
        assert_eq!(fire.system.regs[at("ID_AA64MMFR0_EL1")] >> 4 & 0xf, 0);
        for state in [&ice, &fire] {
            let isar1 = state.system.regs[at("ID_AA64ISAR1_EL1")];
            assert_eq!(isar1 & 0xff00_0ff0, 0x1000_0100);
            assert_eq!(
                isar1 & !0xff00_0ff0,
                v85.system.regs[at("ID_AA64ISAR1_EL1")] & !0xff00_0ff0
            );
            assert!(sysreg::APA.holds(&state.system) && sysreg::GPA.holds(&state.system));
        }
        assert!(ice.has_el2() && fire.has_el2());
        assert_eq!(
            ice.system.regs[sysreg::reg::HCR_EL2] & sysreg::HCR_E2H,
            sysreg::HCR_E2H
        );
        assert_eq!(
            APPLE_M1_ICESTORM.features,
            V8_5_EL2
                .features
                .union(vmlab_hv_tcg_aarch64::Features::SET_PAUTH)
        );
        assert!(APPLE_M1_ICESTORM.pac.is_some() && APPLE_M1_FIRESTORM.pac.is_some());
        assert_ne!(APPLE_M1_ICESTORM.ccsidr, APPLE_M1_FIRESTORM.ccsidr);
        assert_eq!(Model::AppleM1.cpu(3).ccsidr, APPLE_M1_ICESTORM.ccsidr);
        assert_eq!(Model::AppleM1.cpu(7).ccsidr, APPLE_M1_FIRESTORM.ccsidr);
        assert!(
            sysreg::model_named("apple-m1").is_none(),
            "no virt machine has it"
        );
    }

    /// P2 of card Z22 (N30, C4): pointer authentication on both core types
    /// of `apple-m1`. The image enables key IA in SCTLR_EL1, gives the
    /// addresses 48 bits in TCR_EL1, writes the key, signs a pointer with
    /// `PACIA`, authenticates a copy with `AUTIA` under the same modifier
    /// and the signed pointer under another. The code fills the bits above
    /// the address, the check gives the pointer back, and the failed check
    /// leaves the error code of FEAT_PAuth without FPAC (no exception).
    /// Both core types compute the same function.
    #[test]
    fn pointer_authentication_signs_and_checks_a_pointer_on_both_core_types() {
        const POINTER: u64 = 0x4000_0000;
        const ADDRESS: u64 = (1 << 48) - 1;
        let program = [
            0xd2b0_0004, // movz x4, #0x8000, lsl #16: SCTLR_EL1.EnIA
            msr(0xc080, 4),
            0xd280_0204, // movz x4, #16: TCR_EL1.T0SZ
            msr(0xc102, 4),
            0xd297_dde4, // movz x4, #0xbeef
            msr(0xc108, 4),
            0xd299_5fc4, // movz x4, #0xcafe
            msr(0xc109, 4),
            0xd503_3fdf, // isb
            0xd2a8_0000, // movz x0, #0x4000, lsl #16
            0xd280_0ee1, // movz x1, #0x77
            0xdac1_0020, // pacia x0, x1
            0xf800_8540, // str x0, [x10], #8
            0xaa00_03e6, // mov x6, x0
            0xdac1_1026, // autia x6, x1
            0xf800_8546, // str x6, [x10], #8
            0xdac1_1040, // autia x0, x2
            0xf800_8540, // str x0, [x10], #8
        ];
        let f = m1_cores();
        let (ice, _) = run(&f, 0, &program);
        let (fire, _) = run(&f, 4, &program);
        assert_eq!(ice, fire, "one function on both core types");
        let [signed, checked, failed] = ice[..] else {
            panic!("three results: {ice:x?}");
        };
        assert_ne!(signed, POINTER, "the code fills the bits above the address");
        assert_eq!(signed & ADDRESS, POINTER);
        assert_eq!(checked, POINTER, "the check gives the pointer back");
        assert_ne!(failed, POINTER);
        assert_eq!(failed & ADDRESS, POINTER);
        // Without TBI the error code is in bits 62:61, which no address of
        // the lower half has.
        assert_ne!(failed >> 61 & 3, 0, "the error code of a failed check");
    }

    /// `pacda x0, x1`, `autda x6, x1`, and the registers of the key DA.
    const PACDA_X0_X1: u32 = 0xdac1_0820;
    const AUTDA_X6_X1: u32 = 0xdac1_1826;
    const APDAKEYLO: u32 = 0xc110;
    const APDAKEYHI: u32 = 0xc111;
    const SCTLR_EL1: u32 = 0xc080;
    const TCR_EL1: u32 = 0xc102;
    /// SCTLR with EnIA, EnIB, EnDA and EnDB, and with EnIB alone, in X4.
    const SCTLR_ALL_KEYS: [u32; 2] = [
        0xd284_0004, // movz x4, #0x2000
        0xf2b9_0004, // movk x4, #0xc800, lsl #16
    ];
    const SCTLR_IB_ALONE: u32 = 0xd2a8_0004; // movz x4, #0x4000, lsl #16

    /// The case of S27 (phase macos-m1, card #2836): kernel code sets the
    /// Apple mode in `APCTL_EL1`, signs a pointer with the key DA, clears
    /// EnIA, EnDA and EnDB in SCTLR as macOS does for a user address space
    /// without them, and checks the pointer. With the mode the check gives
    /// the pointer back. Without it, as m1n1 and Linux run, the cleared
    /// bit turns the key off, as the architecture says, and the check
    /// leaves the code in the pointer.
    #[test]
    fn the_apple_mode_keeps_the_key_da_on_in_the_kernel_with_its_sctlr_bit_clear() {
        const POINTER: u64 = 0x4000_0000;
        let program = |mode: bool| {
            let mut words = Vec::new();
            if mode {
                // A value of this test: bit 0, the mode, and bit 5, a bit
                // that only shows that the other bits are stored.
                words.extend([0xd280_0424, msr(u32::from(APCTL), 4)]); // movz x4, #0x21
            }
            words.extend(SCTLR_ALL_KEYS);
            words.extend([
                msr(SCTLR_EL1, 4),
                0xd280_0204, // movz x4, #16: TCR_EL1.T0SZ
                msr(TCR_EL1, 4),
                0xd297_dde4, // movz x4, #0xbeef
                msr(APDAKEYLO, 4),
                0xd503_3fdf, // isb
                0xd2a8_0000, // movz x0, #0x4000, lsl #16
                0xd280_0ee1, // movz x1, #0x77
                PACDA_X0_X1,
                0xf800_8540, // str x0, [x10], #8
                SCTLR_IB_ALONE,
                msr(SCTLR_EL1, 4),
                0xd503_3fdf, // isb
                0xaa00_03e6, // mov x6, x0
                AUTDA_X6_X1,
                0xf800_8546, // str x6, [x10], #8
            ]);
            words
        };
        let f = m1_cores();
        for id in [0, 4] {
            let (with, cpu) = run(&f, id, &program(true));
            assert!(cpu.state.pac_el0_enables, "core {id}");
            assert_ne!(with[0], POINTER, "core {id}: signed");
            assert_eq!(with[1], POINTER, "core {id}: checked with EnDA clear");
            assert_eq!(f.value(id, APCTL), Some(0x21), "the other bits are stored");
            // The copy that compiled code reads (card #3123).
            assert!(cpu.state.context.apctl, "core {id}");
            assert_eq!(cpu.state.apctl, 0x21, "core {id}");
        }
        // Another core of the same machine never set the mode.
        for id in [1, 5] {
            let (without, cpu) = run(&f, id, &program(false));
            assert!(!cpu.state.pac_el0_enables, "core {id}");
            assert_ne!(without[0], POINTER, "core {id}: signed");
            assert_eq!(without[1], without[0], "core {id}: the key is off");
        }
        // Clearing the mode gives SCTLR's bits back to every level.
        let mut words = program(true);
        words.extend([
            0xd280_0404, // movz x4, #0x20: bit 5 alone, the mode off
            msr(u32::from(APCTL), 4),
            0xaa00_03e6, // mov x6, x0
            AUTDA_X6_X1,
            0xf800_8546, // str x6, [x10], #8
        ]);
        let (cleared, cpu) = run(&f, 2, &words);
        assert!(!cpu.state.pac_el0_enables);
        assert_eq!(cleared[2], cleared[0], "the key is off again");
    }

    /// The thunk of compiled code knows no count of the instructions, which
    /// a register of the PMU needs (card #3123), but for a counter that can
    /// stand still (card #3784).
    #[test]
    fn the_thunk_asks_for_no_register_of_the_pmu_that_always_needs_the_count() {
        use crate::apple::pmu::{PMC, REGISTERS};
        let f = m1_cores();
        for encoding in THUNK_WRITES {
            assert!(!REGISTERS.contains(&encoding), "{encoding:#x}");
        }
        for encoding in THUNK_READS.into_iter().chain(THUNK_WRITES) {
            assert!(
                !REGISTERS.contains(&encoding) || PMC[2..].contains(&encoding),
                "{encoding:#x}"
            );
            assert!(
                matches!(encoding, CNTVCT_ALIAS | IPI_SR) || f.value(0, encoding).is_some(),
                "{encoding:#x}"
            );
        }
    }

    /// Card #3784: the thunk reads a counter of the PMU that stands still,
    /// and the loop one that counts, with the same values and the same state
    /// of the PMU as the loop alone. `PMC7` counts instructions in the second
    /// half of the program, `PMC2` counts an event that stands still.
    #[test]
    fn the_thunk_reads_a_counter_of_the_pmu_that_stands_still_and_the_loop_one_that_counts() {
        use crate::apple::pmu::{PMC, PMCR0, PMCR1, PMESR0, PMESR1};
        let read = |n: usize, rt| mrs(rt, u32::from(PMC[n]));
        let write = |encoding: u16| msr(u32::from(encoding), 4);
        // A loop of 300 rounds that adds what it reads of the two counters.
        let turn = [
            0xd280_2585, // movz x5, #300
            read(2, 1),
            0x8b01_0063, // add x3, x3, x1
            read(7, 1),
            0x8b01_0063, // add x3, x3, x1
            0xf100_04a5, // subs x5, x5, #1
            0x54ff_ff61, // b.ne -20
            0xf800_8543, // str x3, [x10], #8
        ];
        let mut program = vec![
            0xd280_0f64, // movz x4, #123
            write(PMC[2]),
            write(PMC[7]),
            0xd280_1fe4, // movz x4, #0xff
            write(PMCR0),
            0xd29f_e004, // movz x4, #0xff00
            write(PMCR1),
            0xd280_00a4, // movz x4, #5: PMC2 counts an event that stands still
            write(PMESR0),
        ];
        program.extend(turn);
        // movz x4, #0x8c00: PMC7 counts instructions, from that value.
        program.extend([0xd291_8004, write(PMESR1), write(PMC[7])]);
        program.extend(turn);
        let mut ends = Vec::new();
        for (jit, served) in [(false, false), (true, false), (true, true)] {
            let f = m1_cores();
            let (mut cpu, end) = start(&f, 0, &program);
            cpu.set_jit(jit).unwrap();
            if served {
                cpu.hooks.thunk_reads = &THUNK_READS;
            }
            cpu.count_registers(true);
            assert_eq!(cpu.run(5000), Stop::Budget);
            assert_eq!(cpu.state.pc(), end);
            if served {
                let lines = cpu.asked().unwrap().sorted();
                let of = |n: usize| {
                    let name = What::Read(PMC[n]);
                    let line = lines.iter().find(|line| line.0 == name).unwrap();
                    (line.2, line.3)
                };
                let ((still, a), (first, second)) = (of(2), of(7));
                assert_eq!((still + a, first + second), (600, 600));
                assert!(still >= 590, "{still}");
                assert!(
                    (290..=300).contains(&first),
                    "{first}: while it stands still"
                );
            }
            cpu.state.retired = 0;
            let values: Vec<_> = PMC.iter().map(|e| f.value(0, *e)).collect();
            ends.push((results(&cpu), cpu.state.clone(), values));
        }
        assert!(ends[0] == ends[1], "the loop differs");
        assert!(ends[0] == ends[2], "the thunk differs");
        let sums = &ends[0].0;
        assert_eq!(sums[0], 2 * 300 * 123);
        let stood = 300 * 123 + 300 * 0x8c00;
        assert!(
            sums[1] - sums[0] > stood + 300 * 600,
            "PMC7 counted: {sums:?}"
        );
    }

    /// Card #3784: each register that the thunk of compiled code reads or
    /// writes gives there what the loop gives: the values that the program
    /// reads, the state of the core, the row of the machine, and the line of
    /// the core, with a fast IPI pending at the start.
    #[test]
    fn the_thunk_and_the_loop_give_the_registers_of_the_machine_the_same_values() {
        for encoding in THUNK_READS.into_iter().chain(THUNK_WRITES) {
            let named = u32::from(encoding);
            let writes = THUNK_WRITES.contains(&encoding);
            // add x4, x4, #1 ; msr of x4 or a nop ; mrs x1 ; add x3, x3, x1 ;
            // subs x5, x5, #1 ; b.ne -20 ; str x1, [x10], #8 ; and x3 too.
            let program = [
                0x9100_0484,
                if writes { msr(named, 4) } else { 0xd503_201f },
                mrs(1, named),
                0x8b01_0063,
                0xf100_04a5,
                0x54ff_ff61,
                STORE,
                0xf800_8543,
            ];
            let mut ends = Vec::new();
            for (jit, served) in [(false, false), (true, false), (true, true)] {
                let f = m1_cores();
                f.fiq[0].set(FIQ_FAST_IPI, true);
                let (mut cpu, end) = start(&f, 0, &program);
                cpu.set_jit(jit).unwrap();
                cpu.state.set_x(5, 300);
                cpu.state.daif = 0xf;
                if served {
                    cpu.hooks.thunk_reads = &THUNK_READS;
                    cpu.hooks.thunk_writes = &THUNK_WRITES;
                }
                cpu.count_registers(true);
                assert_eq!(cpu.run(6 * 300 + 100), Stop::Budget);
                assert_eq!(cpu.state.pc(), end, "{encoding:#x}");
                let by_loop: u64 = cpu.asked().unwrap().sorted().iter().map(|l| l.3).sum();
                // Compiled code reads `APCTL` in place after the first time,
                // and the loop reads a row that the thunk only writes.
                let most = match served {
                    true if THUNK_READS.contains(&encoding) => 8,
                    true => 308,
                    false => u64::MAX,
                };
                let least = if served || encoding == APCTL { 0 } else { 300 };
                assert!(
                    (least..=most).contains(&by_loop),
                    "{encoding:#x}: {by_loop}"
                );
                cpu.state.retired = 0;
                ends.push((
                    results(&cpu),
                    cpu.state.clone(),
                    f.value(0, encoding),
                    f.fiq[0].sources(),
                ));
            }
            assert!(ends[0] == ends[1], "{encoding:#x}: the loop differs");
            assert!(ends[0] == ends[2], "{encoding:#x}: the thunk differs");
            let pending = ends[2].3 & FIQ_FAST_IPI != 0;
            assert_eq!(pending, encoding != IPI_SR, "{encoding:#x}");
        }
    }

    /// Card #2836, task 2: the keys and the mode are a core's own. Core 4
    /// writes its key DA, its `APCTL_EL1` and signs in a loop, 200 times
    /// with 200 keys, while core 0 checks one pointer that it signed with
    /// its key, 200 times, the two cores a few instructions at a time in
    /// turn. No check of core 0 fails, its key and its mode are what it
    /// wrote, and core 4 signs the same pointer to another value.
    #[test]
    fn a_core_that_changes_its_keys_does_not_change_what_another_core_signs_and_checks() {
        const POINTER: u64 = 0x4000_0000;
        let mut signer = vec![0xd280_0424, msr(u32::from(APCTL), 4)]; // movz x4, #0x21
        signer.extend(SCTLR_ALL_KEYS);
        signer.extend([
            msr(SCTLR_EL1, 4),
            0xd280_0204, // movz x4, #16: TCR_EL1.T0SZ
            msr(TCR_EL1, 4),
            0xd297_dde4, // movz x4, #0xbeef
            msr(APDAKEYLO, 4),
            0xd503_3fdf, // isb
            0xd2a8_0000, // movz x0, #0x4000, lsl #16
            0xd2a8_0005, // movz x5, #0x4000, lsl #16
            0xd280_0ee1, // movz x1, #0x77
            PACDA_X0_X1,
            0xd280_0007, // movz x7, #0: the failed checks
            0xd280_1908, // movz x8, #200
            // The loop: check a copy, count it when it is not the pointer.
            0xaa00_03e6, // mov x6, x0
            AUTDA_X6_X1,
            0xca05_00c6, // eor x6, x6, x5
            0xb400_0046, // cbz x6, +8
            0x9100_04e7, // add x7, x7, #1
            0xf100_0508, // subs x8, x8, #1
            0x54ff_ff41, // b.ne -24
            0xf800_8540, // str x0, [x10], #8
            0xf800_8547, // str x7, [x10], #8
        ]);
        let mut changer = SCTLR_ALL_KEYS.to_vec();
        changer.extend([
            msr(SCTLR_EL1, 4),
            0xd280_0204, // movz x4, #16: TCR_EL1.T0SZ
            msr(TCR_EL1, 4),
            0xd2a8_0000, // movz x0, #0x4000, lsl #16
            0xd280_0ee1, // movz x1, #0x77
            0xd280_1908, // movz x8, #200
            // The loop: a new key, the mode on and off, a signature.
            msr(APDAKEYLO, 8),
            msr(APDAKEYHI, 8),
            msr(u32::from(APCTL), 8),
            0xaa00_03e6, // mov x6, x0
            0xdac1_0826, // pacda x6, x1
            0xf100_0508, // subs x8, x8, #1
            0x54ff_ff41, // b.ne -24
            0xf800_8546, // str x6, [x10], #8
        ]);
        let f = m1_cores();
        let (mut a, a_end) = start(&f, 0, &signer);
        let (mut b, b_end) = start(&f, 4, &changer);
        let mut turns = 0;
        while a.state.pc() != a_end || b.state.pc() != b_end {
            for (cpu, end) in [(&mut a, a_end), (&mut b, b_end)] {
                if cpu.state.pc() != end {
                    assert_eq!(cpu.run(5), Stop::Budget);
                }
            }
            turns += 1;
            assert!(turns < 2000, "the programs end");
        }
        let [signed, failed] = results(&a)[..] else {
            panic!("two results of core 0");
        };
        assert_ne!(signed, POINTER);
        assert_eq!(failed, 0, "no check of core 0 failed");
        let regs = &a.state.system.regs;
        assert_eq!(regs[sysreg::index("APDAKeyLo_EL1")], 0xbeef);
        assert_eq!(regs[sysreg::index("APDAKeyHi_EL1")], 0);
        assert!(a.state.pac_el0_enables);
        assert_eq!(f.value(0, APCTL), Some(0x21));
        // Core 4 ends with the key 1 in both halves and the mode of the
        // value 1.
        let other = results(&b);
        assert_ne!(other[0], POINTER);
        assert_ne!(other[0], signed, "another key, another code");
        assert_eq!(b.state.system.regs[sysreg::index("APDAKeyLo_EL1")], 1);
        assert!(b.state.pac_el0_enables);
        assert_eq!(f.value(4, APCTL), Some(1));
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

    /// P2 of card Z18 (phase asahi N21, N22): a flat image of our own on
    /// each core type of `apple-m1`, with the machine's hooks, at EL1 with
    /// the MMU on over tables that the test writes (4K pages, identity).
    /// The code pages have the SPRR index 2 (AP 00, UXN), the data pages
    /// 3 (AP 00, UXN, PXN), and the test page 0, which starts with `RET`.
    /// The image turns SPRR on, writes the permissions (code 5: r-x at both
    /// levels, data 15: rw- at both), turns the MMU and GXF on, and sets up
    /// GL1 through `genter`: its stack, VBAR_GL1 and its entry, then
    /// `gexit`. For each of the sixteen values in the test page's field it
    /// reads, writes and calls the test page at EL1 and, through `genter`,
    /// at GL1, where the entry saves SPSR, ASPSR and ELR of GL1 around the
    /// probes as m1n1 does. A fault at EL1 goes through VBAR_EL1 and one
    /// at GL1 through VBAR_GL1, whose handler returns with `gexit` to GL1:
    /// each puts 0xdead in the result, counts, and goes on after the access
    /// or after the call. Then `genter #0x15` reads the guarded bank, and
    /// EL1 reads GXF_STATUS_EL1, its stack pointer and `at_as1elx` of the
    /// test page. The rights are those of W1's table.
    mod gxf {
        use super::*;
        use vmlab_hv_tcg_aarch64::gxf::{EL_RIGHTS, GL_RIGHTS};

        const GL_VECTORS: u64 = BASE + 0x800;
        const PROGRAM: u64 = BASE + 0x1000;
        const SP_EL1: u64 = BASE + 0x9000;
        const SP_GL1: u64 = BASE + 0xc000;
        const OUT: u64 = BASE + 0xd000;
        const TABLES: u64 = BASE + 0x1_0000;
        const TEST: u64 = BASE + 0x2_0000;
        const SIZE: usize = 0x3_0000;

        #[rustfmt::skip]
        const EL_HANDLER: [u32; 12] = [
                0x9100075a, // add x26, x26, #1
                0xd5385209, // mrs x9, esr_el1
                0xd35afd29, // lsr x9, x9, #26
                0xf100853f, // cmp x9, #0x21
                0x540000a0, // b.eq fetch
                0xd5384029, // mrs x9, elr_el1
                0x91001129, // add x9, x9, #4
                0xd5184029, // msr elr_el1, x9
                0x14000002, // b out
                0xd518403e, // msr elr_el1, x30
                0xd29bd5a1, // movz x1, #0xdead
                0xd69f03e0, // eret
        ];

        #[rustfmt::skip]
        const GL_HANDLER: [u32; 12] = [
                0x91000739, // add x25, x25, #1
                0xd53efaa9, // mrs x9, s3_6_c15_c10_5
                0xd35afd29, // lsr x9, x9, #26
                0xf100853f, // cmp x9, #0x21
                0x540000a0, // b.eq fetch
                0xd53efac9, // mrs x9, s3_6_c15_c10_6
                0x91001129, // add x9, x9, #4
                0xd51efac9, // msr s3_6_c15_c10_6, x9
                0x14000002, // b out
                0xd51efade, // msr s3_6_c15_c10_6, x30
                0xd29bd5a1, // movz x1, #0xdead
                0x00201400, // .inst 0x00201400
        ];

        #[rustfmt::skip]
        const IMAGE: [u32; 79] = [
                0xd2800020, // mov x0, #1
                0xd51ef100, // msr s3_6_c15_c1_0, x0
                0xd29ea005, // movz x5, #0xf500
                0xd51ef1c5, // msr s3_6_c15_c1_6, x5
                0xd51ef1a5, // msr s3_6_c15_c1_5, x5
                0xd518100d, // msr sctlr_el1, x13
                0xd5033fdf, // isb
                0xd51ef140, // msr s3_6_c15_c1_2, x0
                0x10000380, // adr x0, gl_setup
                0xd51ef820, // msr s3_6_c15_c8_1, x0
                0x00201420, // .inst 0x00201420
                0xd2800014, // mov x20, #0
                0xd29ea005, // movz x5, #0xf500
                0xaa1400a5, // orr x5, x5, x20
                0xd51ef1c5, // msr s3_6_c15_c1_6, x5
                0xd5033fdf, // isb
                0x94000032, // bl probe
                0x00201420, // .inst 0x00201420
                0x91000694, // add x20, x20, #1
                0xf100429f, // cmp x20, #16
                0x54ffff01, // b.ne loop
                0x100003a0, // adr x0, gl_bank
                0xd51ef820, // msr s3_6_c15_c8_1, x0
                0x910003fb, // mov x27, sp
                0x00201435, // .inst 0x00201435
                0xd53ef801, // mrs x1, s3_6_c15_c8_0
                0xf8008541, // str x1, [x10], #8
                0x910003e1, // mov x1, sp
                0xcb1b0021, // sub x1, x1, x27
                0xf8008541, // str x1, [x10], #8
                0xaa0303e1, // mov x1, x3
                0x00201441, // .inst 0x00201441
                0xf8008541, // str x1, [x10], #8
                0xf8008559, // str x25, [x10], #8
                0xf800855a, // str x26, [x10], #8
                0x1400002b, // b done
                0x9100017f, // mov sp, x11
                0xd51efa4c, // msr s3_6_c15_c10_2, x12
                0x10000080, // adr x0, gl_probe
                0xd51ef820, // msr s3_6_c15_c8_1, x0
                0xd5033fdf, // isb
                0x00201400, // .inst 0x00201400
                0xd53efa75, // mrs x21, s3_6_c15_c10_3
                0xd53efa96, // mrs x22, s3_6_c15_c10_4
                0xd53efad7, // mrs x23, s3_6_c15_c10_6
                0x94000015, // bl probe
                0xd51efa75, // msr s3_6_c15_c10_3, x21
                0xd51efa96, // msr s3_6_c15_c10_4, x22
                0xd51efad7, // msr s3_6_c15_c10_6, x23
                0x00201400, // .inst 0x00201400
                0xd53efaa1, // mrs x1, s3_6_c15_c10_5
                0xf8008541, // str x1, [x10], #8
                0xd53efa81, // mrs x1, s3_6_c15_c10_4
                0xf8008541, // str x1, [x10], #8
                0xd53ef801, // mrs x1, s3_6_c15_c8_0
                0xf8008541, // str x1, [x10], #8
                0xd53efac1, // mrs x1, s3_6_c15_c10_6
                0xf8008541, // str x1, [x10], #8
                0xd53efa61, // mrs x1, s3_6_c15_c10_3
                0xf8008541, // str x1, [x10], #8
                0x910003e1, // mov x1, sp
                0xf8008541, // str x1, [x10], #8
                0xd51efa22, // msr s3_6_c15_c10_1, x2
                0xd53efa21, // mrs x1, s3_6_c15_c10_1
                0xf8008541, // str x1, [x10], #8
                0x00201400, // .inst 0x00201400
                0xaa1e03f8, // mov x24, x30
                0xd2800021, // mov x1, #1
                0xf9400464, // ldr x4, [x3, #8]
                0xf8008541, // str x1, [x10], #8
                0xd2800021, // mov x1, #1
                0xf9000462, // str x2, [x3, #8]
                0xf8008541, // str x1, [x10], #8
                0xd2800021, // mov x1, #1
                0xd63f0060, // blr x3
                0xf8008541, // str x1, [x10], #8
                0xaa1803fe, // mov x30, x24
                0xd65f03c0, // ret
                0x14000000, // b done
        ];

        /// The image with its tables: L1[1] and L2[0] to tables, and an L3
        /// page for each 4K page of the image.
        fn memory() -> Vec<u8> {
            let mut data = vec![0u8; SIZE];
            let mut put = |at: u64, word: u64, bytes: usize| {
                let offset = (at - BASE) as usize;
                data[offset..offset + bytes].copy_from_slice(&word.to_le_bytes()[..bytes]);
            };
            for (n, word) in EL_HANDLER.iter().enumerate() {
                put(BASE + 0x200 + 4 * n as u64, (*word).into(), 4);
            }
            for (n, word) in GL_HANDLER.iter().enumerate() {
                put(GL_VECTORS + 0x200 + 4 * n as u64, (*word).into(), 4);
            }
            for (n, word) in IMAGE.iter().enumerate() {
                put(PROGRAM + 4 * n as u64, (*word).into(), 4);
            }
            put(TEST, 0xd65f_03c0, 4); // ret
            put(TABLES + 8, (TABLES + 0x1000) | 3, 8);
            put(TABLES + 0x1000, (TABLES + 0x2000) | 3, 8);
            const UXN: u64 = 1 << 54;
            const PXN: u64 = 1 << 53;
            for page in 0..(SIZE as u64 >> 12) {
                let address = BASE + (page << 12);
                let permissions = if address < BASE + 0x8000 {
                    UXN
                } else if address == TEST {
                    0
                } else {
                    UXN | PXN
                };
                put(
                    TABLES + 0x2000 + 8 * page,
                    address | 1 << 10 | permissions | 3,
                    8,
                );
            }
            data
        }

        /// What the image stored, and the counts of card MC6 (MR5): the
        /// `genter` and `gexit` that ran and the TLB flushes they caused.
        fn run_image(id: usize) -> (Vec<u64>, [u64; 3]) {
            let f = m1_cores();
            let mut state = State::reset_as(PROGRAM, model(id));
            state.system.regs[reg::VBAR_EL1] = BASE;
            state.system.regs[reg::TTBR0_EL1] = TABLES;
            // T0SZ 25 (39 bits, from level 1), 4K, TTBR1 off.
            state.system.regs[reg::TCR_EL1] = 25 | 1 << 23;
            state.system.regs[reg::MAIR_EL1] = 0xff;
            state.set_x(13, state.system.regs[reg::SCTLR_EL1] | 1);
            state.slots[vmlab_hv_tcg_aarch64::state::slot::SP_EL1] = SP_EL1.into();
            state.set_x(2, PATTERN);
            state.set_x(3, TEST);
            state.set_x(10, OUT);
            state.set_x(11, SP_GL1);
            state.set_x(12, GL_VECTORS);
            state.refresh();
            let mut cpu = Cpu::new(FlatMemory::new(BASE, memory()), state);
            let cores = f.clone();
            cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
                cores.register(id, state, encoding, write)
            }));
            cpu.hooks.instruction = Some(instruction);
            let end = PROGRAM + 4 * (IMAGE.len() as u64 - 1);
            let mut budget = 200_000u64;
            while cpu.state.pc() != end {
                assert_eq!(cpu.run(1000), Stop::Budget);
                budget = budget
                    .checked_sub(1000)
                    .unwrap_or_else(|| panic!("the image ends: pc {:#x}", cpu.state.pc()));
            }
            let unknown: Vec<String> = cpu.unknown.iter().map(ToString::to_string).collect();
            assert!(unknown.is_empty(), "{unknown:?}");
            assert!(cpu.tlb_flushes() >= cpu.gxf_flushes);
            let counts = [cpu.gxf_entries, cpu.gxf_exits, cpu.gxf_flushes];
            let stored = (cpu.state.x(10) - OUT) as usize / 8;
            let bytes = cpu.memory.bytes();
            let at = (OUT - BASE) as usize;
            let results = (0..stored)
                .map(|n| u64::from_le_bytes(bytes[at + n * 8..at + n * 8 + 8].try_into().unwrap()))
                .collect();
            (results, counts)
        }

        /// What a probe of the rights `rights` (read 1, write 2, execute 4)
        /// stores: 1 for each allowed access, 0xdead for each fault.
        fn probed(rights: u8) -> [u64; 3] {
            [1, 2, 4].map(|bit| if rights & bit != 0 { 1 } else { UNDEFINED })
        }

        #[test]
        fn the_sixteen_values_of_sprr_give_their_rights_at_el1_and_gl1_and_genter_and_gexit_keep_every_bank()
         {
            for id in [0, 4] {
                let (results, [entries, exits, flushes]) = run_image(id);
                assert_eq!(results.len(), 16 * 6 + 7 + 5, "core {id}");
                let (mut el_faults, mut gl_faults) = (0, 0);
                for value in 0..16 {
                    let got = &results[value * 6..value * 6 + 6];
                    let el = probed(EL_RIGHTS[value]);
                    let gl = probed(GL_RIGHTS[value]);
                    assert_eq!(&got[..3], el, "core {id}: EL1 rights of {value:04b}");
                    assert_eq!(&got[3..], gl, "core {id}: GL1 rights of {value:04b}");
                    el_faults += el.iter().filter(|r| **r == UNDEFINED).count() as u64;
                    gl_faults += gl.iter().filter(|r| **r == UNDEFINED).count() as u64;
                }
                let bank = &results[96..103];
                // ESR_GL1 has the immediate of `genter`, ASPSR_GL1 says "from
                // EL1", GXF_STATUS_EL1 says "guarded", ELR_GL1 is the word
                // after `genter #0x15`, SPSR_GL1 the PSTATE of EL1h with the
                // flags of the last `CMP` (Z and C) and D, A, I and F set,
                // the stack pointer is GL1's, and TPIDR_GL1 keeps a write.
                assert_eq!(
                    bank,
                    [0x15, 0, 1, PROGRAM + 0x64, 0x6000_03c5, SP_GL1, PATTERN],
                    "core {id}"
                );
                let tail = &results[103..];
                // At EL1 again: not guarded, its stack pointer kept, and
                // `at_as1elx` gives what PAR_EL1 would: the page, bits 11
                // and 9, and the MAIR byte 0xff. The faults of each level
                // went through its own vectors.
                assert_eq!(
                    tail,
                    [0, 0, 0xff00_0000_4002_0a00, gl_faults, el_faults],
                    "core {id}"
                );
                // Each `genter` ran, and each fault at GL1 came back to GL1
                // through a `gexit` of its handler beside the `gexit` of each
                // entry. No change of the level flushed the TLB: each level
                // has entries of its own (MR5, card #2916).
                assert!(entries > 0, "core {id}");
                assert_eq!(exits, entries + gl_faults, "core {id}");
                assert_eq!(flushes, 0, "core {id}");
            }
        }

        /// `TPIDR_GL2` on `apple-m1` (phase macos-m1, card MC6e): the
        /// thread pointer of GL2 by the name of m1n1's `apple_regs.json`,
        /// which the kernel of macOS 13.5 writes at EL2 in the guarded
        /// level. A flat image of our own at EL2 with the MMU off, on each
        /// core type, under the stop mode: it turns SPRR and GXF on, enters
        /// GL2, writes the register there and reads it there and, after
        /// `gexit`, at EL2. The core answers, so the machine stops at
        /// nothing. The value is made up.
        #[test]
        fn tpidr_gl2_keeps_a_write_of_the_guarded_level_of_el2_and_is_no_stop() {
            use vmlab_hv_tcg_aarch64::gxf::{
                GENTER, GEXIT, GXF_CONFIG_EL1, GXF_ENTER_EL1, GXF_STATUS_EL1, SPRR_CONFIG_EL1,
                TPIDR_GL2,
            };
            #[rustfmt::skip]
            let program = [
                0xd280_0024, // movz x4, #1
                msr(SPRR_CONFIG_EL1.into(), 4),
                msr(GXF_CONFIG_EL1.into(), 4),
                msr(GXF_ENTER_EL1.into(), 5),
                GENTER,
                // At EL2 again.
                CLEAR,
                mrs(1, GXF_STATUS_EL1.into()),
                STORE,
                CLEAR,
                mrs(1, TPIDR_GL2.into()),
                STORE,
                0x1400_0000, // b .
                // The entry of GL2.
                mrs(1, GXF_STATUS_EL1.into()),
                STORE,
                msr(TPIDR_GL2.into(), 2),
                CLEAR,
                mrs(1, TPIDR_GL2.into()),
                STORE,
                GEXIT,
            ];
            let end = PROGRAM + 4 * 11;
            let entry = PROGRAM + 4 * 12;
            for id in [0, 4] {
                let f = m1_cores();
                let (lines, stop) = recorder();
                f.set_stop(stop);
                let mut data = vec![0u8; SIZE];
                for (n, word) in program.iter().enumerate() {
                    let at = (PROGRAM - BASE) as usize + n * 4;
                    data[at..at + 4].copy_from_slice(&word.to_le_bytes());
                }
                let mut state = State::reset_at_el2(PROGRAM, model(id));
                state.set_x(2, PATTERN);
                state.set_x(5, entry);
                state.set_x(10, OUT);
                let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
                let cores = f.clone();
                cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
                    cores.register(id, state, encoding, write)
                }));
                cpu.hooks.instruction = Some(instruction);
                let mut budget = 10_000u64;
                while cpu.state.pc() != end {
                    assert_eq!(cpu.run(1000), Stop::Budget);
                    budget = budget
                        .checked_sub(1000)
                        .unwrap_or_else(|| panic!("the image ends: pc {:#x}", cpu.state.pc()));
                }
                let bytes = cpu.memory.bytes();
                let at = (OUT - BASE) as usize;
                let results: Vec<u64> = (0..(cpu.state.x(10) - OUT) as usize / 8)
                    .map(|n| {
                        u64::from_le_bytes(bytes[at + n * 8..at + n * 8 + 8].try_into().unwrap())
                    })
                    .collect();
                // Guarded at the entry, the value read back at GL2, not
                // guarded after `gexit`, and the value still there.
                assert_eq!(results, [1, PATTERN, 0, PATTERN], "core {id}");
                assert_eq!((cpu.gxf_entries, cpu.gxf_exits), (1, 1), "core {id}");
                assert_eq!(cpu.state.context.el, 2, "core {id}");
                let seen = lines.lock().clone();
                assert!(seen.is_empty(), "core {id}: {seen:?}");
            }
        }

        /// An `ERET` in the guarded level of EL2 returns through the guarded
        /// bank and stays guarded (phase macos-m1, card #2723, MC6i), in the
        /// order of the kernel of macOS 13.5 when it goes back to guarded
        /// code that an interrupt left: `genter`, then in GL2 a write of
        /// `ELR_GL1` and of `SPSR_GL1`, and `ERET`. A flat image of our own
        /// at EL2 with the MMU off, on each core type, under the stop mode.
        /// `ELR_EL2` holds another place, as after an older interrupt of
        /// the normal level: the model before the card went there. The
        /// code after the `ERET` reads that it is guarded, and leaves with
        /// `gexit`.
        #[test]
        fn an_eret_in_the_guarded_level_of_el2_goes_to_elr_gl1_and_stays_guarded() {
            use vmlab_hv_tcg_aarch64::gxf::{
                ELR_GL1, GENTER, GEXIT, GXF_CONFIG_EL1, GXF_ENTER_EL1, GXF_STATUS_EL1,
                SPRR_CONFIG_EL1, SPSR_GL1,
            };
            const ELR_EL2: u32 = 0xe201;
            const SPSR_EL2: u32 = 0xe200;
            const ERET: u32 = 0xd69f_03e0;
            #[rustfmt::skip]
            let program = [
                0xd280_0024, // movz x4, #1
                msr(SPRR_CONFIG_EL1.into(), 4),
                msr(GXF_CONFIG_EL1.into(), 4),
                msr(GXF_ENTER_EL1.into(), 5),
                msr(ELR_EL2, 12),
                msr(SPSR_EL2, 9),
                GENTER,
                // 7: at EL2 again, after `gexit`.
                CLEAR,
                mrs(1, GXF_STATUS_EL1.into()),
                STORE,
                0x1400_0000, // 10: b .
                // 11: where ELR_EL2 points.
                0xd29b_d5a1, // movz x1, #0xdead
                STORE,
                0x17ff_fffd, // b 10
                // 14: the entry of GL2.
                msr(ELR_GL1.into(), 8),
                msr(SPSR_GL1.into(), 9),
                ERET,
                // 17: where ELR_GL1 points.
                CLEAR,
                mrs(1, GXF_STATUS_EL1.into()),
                STORE,
                msr(ELR_GL1.into(), 11),
                GEXIT,
            ];
            let end = PROGRAM + 4 * 10;
            for id in [0, 4] {
                let f = m1_cores();
                let (lines, stop) = recorder();
                f.set_stop(stop);
                let mut data = vec![0u8; SIZE];
                for (n, word) in program.iter().enumerate() {
                    let at = (PROGRAM - BASE) as usize + n * 4;
                    data[at..at + 4].copy_from_slice(&word.to_le_bytes());
                }
                let mut state = State::reset_at_el2(PROGRAM, model(id));
                state.set_x(5, PROGRAM + 4 * 14);
                state.set_x(8, PROGRAM + 4 * 17);
                // EL2 with SP_EL2, D, A, I and F masked.
                state.set_x(9, 0x3c9);
                state.set_x(10, OUT);
                state.set_x(11, PROGRAM + 4 * 7);
                state.set_x(12, PROGRAM + 4 * 11);
                let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
                let cores = f.clone();
                cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
                    cores.register(id, state, encoding, write)
                }));
                cpu.hooks.instruction = Some(instruction);
                let mut budget = 10_000u64;
                while cpu.state.pc() != end {
                    assert_eq!(cpu.run(1000), Stop::Budget);
                    budget = budget
                        .checked_sub(1000)
                        .unwrap_or_else(|| panic!("the image ends: pc {:#x}", cpu.state.pc()));
                }
                let bytes = cpu.memory.bytes();
                let at = (OUT - BASE) as usize;
                let results: Vec<u64> = (0..(cpu.state.x(10) - OUT) as usize / 8)
                    .map(|n| {
                        u64::from_le_bytes(bytes[at + n * 8..at + n * 8 + 8].try_into().unwrap())
                    })
                    .collect();
                // Guarded after the `ERET`, not guarded after `gexit`, and
                // the place of ELR_EL2 never ran.
                assert_eq!(results, [1, 0], "core {id}");
                assert_eq!((cpu.gxf_entries, cpu.gxf_exits), (1, 1), "core {id}");
                assert_eq!(cpu.state.context.el, 2, "core {id}");
                let seen = lines.lock().clone();
                assert!(seen.is_empty(), "core {id}: {seen:?}");
            }
        }

        /// The locks of `SPRR_CONFIG_EL1` on `apple-m1` hold against the
        /// normal level and not against the guarded one (phase macos-m1,
        /// card MC6f), in the order of the kernel of macOS 13.5: SPRR on,
        /// the permissions of EL2 written, the lock bits set from EL2, GXF
        /// on, and then the permissions written again in GL2. A flat image
        /// of our own at EL2 with the MMU off, on each core type, under the
        /// stop mode. The write from EL2 after the locks changes the bits
        /// alone that the mask register `SPRR_PMPRR_EL1` opens
        /// (`gxf::open`, card #2784), the one from GL2 is kept whole, and
        /// GL2 and EL2 read it. The values are made up.
        #[test]
        fn the_guarded_level_of_el2_writes_the_sprr_permissions_past_the_locks() {
            use vmlab_hv_tcg_aarch64::gxf::{
                GENTER, GEXIT, GXF_CONFIG_EL1, GXF_ENTER_EL1, SPRR_CONFIG_EL1, SPRR_PERM_EL1,
                SPRR_PMPRR_EL1, config, open,
            };
            const SECOND: u64 = 0xfedc_ba98_7654_3210;
            // The mask: both bits of the pair of the index 9, one of the
            // pair of the index 2.
            const MASK: u64 = 3 << 18 | 1 << 4;
            #[rustfmt::skip]
            let program = [
                0xd280_0024, // movz x4, #1
                msr(SPRR_CONFIG_EL1.into(), 4),
                msr(SPRR_PERM_EL1.into(), 2),
                msr(SPRR_CONFIG_EL1.into(), 6),
                msr(GXF_CONFIG_EL1.into(), 4),
                msr(GXF_ENTER_EL1.into(), 5),
                // Locked for EL2: this write changes the bits that the
                // mask opens only.
                msr(SPRR_PMPRR_EL1.into(), 8),
                msr(SPRR_PERM_EL1.into(), 7),
                CLEAR,
                mrs(1, SPRR_PERM_EL1.into()),
                STORE,
                GENTER,
                // At EL2 again.
                CLEAR,
                mrs(1, SPRR_PERM_EL1.into()),
                STORE,
                0x1400_0000, // b .
                // The entry of GL2: the same write is kept.
                msr(SPRR_PERM_EL1.into(), 7),
                CLEAR,
                mrs(1, SPRR_PERM_EL1.into()),
                STORE,
                GEXIT,
            ];
            let end = PROGRAM + 4 * 15;
            let entry = PROGRAM + 4 * 16;
            for id in [0, 4] {
                let f = m1_cores();
                let (lines, stop) = recorder();
                f.set_stop(stop);
                let mut data = vec![0u8; SIZE];
                for (n, word) in program.iter().enumerate() {
                    let at = (PROGRAM - BASE) as usize + n * 4;
                    data[at..at + 4].copy_from_slice(&word.to_le_bytes());
                }
                let mut state = State::reset_at_el2(PROGRAM, model(id));
                state.set_x(2, PATTERN);
                state.set_x(5, entry);
                state.set_x(6, config::MASK);
                state.set_x(7, SECOND);
                state.set_x(8, MASK);
                state.set_x(10, OUT);
                let mut cpu = Cpu::new(FlatMemory::new(BASE, data), state);
                let cores = f.clone();
                cpu.hooks.register = Some(Arc::new(move |state, encoding, write| {
                    cores.register(id, state, encoding, write)
                }));
                cpu.hooks.instruction = Some(instruction);
                let mut budget = 10_000u64;
                while cpu.state.pc() != end {
                    assert_eq!(cpu.run(1000), Stop::Budget);
                    budget = budget
                        .checked_sub(1000)
                        .unwrap_or_else(|| panic!("the image ends: pc {:#x}", cpu.state.pc()));
                }
                let bytes = cpu.memory.bytes();
                let at = (OUT - BASE) as usize;
                let results: Vec<u64> = (0..(cpu.state.x(10) - OUT) as usize / 8)
                    .map(|n| {
                        u64::from_le_bytes(bytes[at + n * 8..at + n * 8 + 8].try_into().unwrap())
                    })
                    .collect();
                // The first value after the locked write of EL2, the
                // second in GL2 and again at EL2 after `gexit`.
                let locked = PATTERN & !open(MASK) | SECOND & open(MASK);
                assert_ne!(locked, PATTERN);
                assert_eq!(results, [locked, SECOND, SECOND], "core {id}");
                assert_eq!((cpu.gxf_entries, cpu.gxf_exits), (1, 1), "core {id}");
                assert_eq!(cpu.state.context.el, 2, "core {id}");
                let seen = lines.lock().clone();
                assert!(seen.is_empty(), "core {id}: {seen:?}");
            }
        }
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

/// The lines of a stop mode, and the stop that keeps them.
fn recorder() -> (Arc<Mutex<Vec<String>>>, Stop) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let kept = lines.clone();
    (lines, Arc::new(move |line| kept.lock().push(line)))
}

/// A vendor encoding that core 0 of `cores` has no row for, which the core
/// itself does not answer either.
fn unknown_vendor_encoding(cores: &Cores) -> u16 {
    let rows: BTreeSet<u16> = cores.rows(0).iter().map(|row| row.1).collect();
    (0..8u16)
        .flat_map(|op1| (0..16u16).flat_map(move |crm| (0..8u16).map(move |op2| (op1, crm, op2))))
        .map(|(op1, crm, op2)| encoding(3, op1, 15, crm, op2))
        .find(|e| {
            !rows.contains(e)
                && !cores.has_row(0, *e)
                && !vmlab_hv_tcg_aarch64::gxf::owns(*e)
                && sysreg::find(*e).is_none()
        })
        .expect("an encoding with no row")
}

#[test]
fn the_stop_mode_stops_once_at_a_vendor_encoding_with_no_row() {
    let line = Arc::new(Line::default());
    let m1 = Cores::with_model(
        Model::AppleM1,
        vec![Arc::new(CoreFiq::new(line))],
        Arc::new(|| 0),
    );
    let state = State::reset_at_el2(0x8_0123_4560, model(0));
    let unknown = unknown_vendor_encoding(&m1);
    assert!(vendor(unknown));
    // Without the mode the access is undefined, and nothing stops.
    assert_eq!(m1.register(0, &state, unknown, None), None);
    let (lines, stop) = recorder();
    m1.set_stop(stop);
    // A row of the page read before any write is no stop: its reset value
    // is the page's (mark E).
    assert_eq!(m1.register(0, &state, VM_TMR_FIQ_ENA, None), Some(3));
    assert!(lines.lock().is_empty());
    // A write of an encoding with no row stops, with its value.
    assert_eq!(m1.register(0, &state, unknown, Some(0x55)), None);
    let seen = lines.lock().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let name = encoding_name(unknown);
    for words in [
        "P2 stop: core 0 writes",
        name.as_str(),
        "at pc 0x801234560",
        "EL2,",
        "value 0x55",
        "a vendor encoding with no row",
    ] {
        assert!(seen[0].contains(words), "{words} in {}", seen[0]);
    }
    // The machine stops once: a second access adds no line.
    m1.register(0, &state, unknown, None);
    m1.register(0, &state, ICH_VTR, None);
    assert_eq!(lines.lock().len(), 1);
}

#[test]
fn the_stop_mode_stops_at_the_first_read_of_a_row_marked_d() {
    let line = Arc::new(Line::default());
    let m1 = Cores::with_model(
        Model::AppleM1,
        vec![Arc::new(CoreFiq::new(line))],
        Arc::new(|| 0),
    );
    let mut state = State::reset_at_el2(0x8_0000_4000, model(0));
    state.gxf.guarded = true;
    let (lines, stop) = recorder();
    m1.set_stop(stop);
    assert_eq!(m1.register(0, &state, ICH_VTR, None), Some(0));
    let seen = lines.lock().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    for words in [
        "reads ICH_VTR_EL2 (S3_4_C12_C11_1)",
        "EL2 guarded",
        "value 0x0",
        "marked D",
    ] {
        assert!(seen[0].contains(words), "{words} in {}", seen[0]);
    }

    // On the CPU of the bring-up every stored row starts at vmlab-hv's 0:
    // a read after a write is no stop, a read before one is.
    let fixture = cores(1);
    let (lines, stop) = recorder();
    fixture.cores.set_stop(stop);
    let hid0 = row(0, 15, 0, 0);
    let hid1 = row(0, 15, 1, 0);
    fixture.msr(0, hid0, 7);
    assert_eq!(fixture.mrs(0, hid0), Some(7));
    assert!(lines.lock().is_empty());
    assert_eq!(fixture.mrs(0, hid1), Some(0));
    let seen = lines.lock().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(
        seen[0].contains("reads HID1 (S3_0_C15_C1_0)"),
        "{}",
        seen[0]
    );
    assert!(seen[0].contains("EL1,"), "{}", seen[0]);
}

/// The rows of the trace of macOS (P2 step 4, mark TR, card MC5): rows of
/// `apple-m1` on both core types and on no other model, apart from the
/// page's rows and the core's SPRR and GXF; stored at EL1 and EL2 and
/// undefined at EL0; and, in the stop mode, a stop at a read that comes
/// before any write, except for the rows whose first read the trace
/// showed ([`super::super::trace_rows::READ_FIRST`]).
#[test]
fn the_rows_of_the_trace_are_stored_and_stop_at_a_read_before_a_write() {
    use super::super::trace_rows::{READ_FIRST, TRACE_ROWS};
    let m1_cores = || {
        Cores::with_model(
            Model::AppleM1,
            (0..MAX_CPUS)
                .map(|_| Arc::new(CoreFiq::new(Arc::new(Line::default()))))
                .collect(),
            Arc::new(|| 0),
        )
    };
    let el2 = State::reset_at_el2(0x8_0000_4000, model(0));
    let mut el1 = el2.clone();
    el1.context.el = 1;
    let mut el0 = el2.clone();
    el0.context.el = 0;
    let bringup = cores(1);
    for &encoding in READ_FIRST {
        assert!(
            TRACE_ROWS.iter().any(|row| row.encoding == encoding),
            "{} is a row of the trace",
            encoding_name(encoding)
        );
    }
    for row in TRACE_ROWS {
        assert!(vendor(row.encoding), "{} is a vendor encoding", row.name);
        assert!(
            !vmlab_hv_tcg_aarch64::gxf::owns(row.encoding),
            "{}",
            row.name
        );
        assert!(
            super::super::rows::M1_ROWS
                .iter()
                .all(|page| page.encoding != row.encoding),
            "{} is not a row of the page",
            row.name
        );
        assert_eq!(
            TRACE_ROWS
                .iter()
                .filter(|other| other.encoding == row.encoding)
                .count(),
            1,
            "{} once",
            row.name
        );
        // Not a row of the CPU of the bring-up.
        assert_eq!(bringup.mrs(0, row.encoding), None, "{}", row.name);

        // Stored on both core types, at EL1 and EL2; undefined at EL0.
        let m1 = m1_cores();
        for (id, state, value) in [(0, &el2, 0x11), (4, &el2, 0x44), (0, &el1, 0x22)] {
            assert_eq!(
                m1.register(id, state, row.encoding, Some(value)),
                Some(value)
            );
            assert_eq!(
                m1.register(id, state, row.encoding, None),
                Some(value),
                "{}",
                row.name
            );
        }
        assert_eq!(m1.register(4, &el1, row.encoding, None), Some(0x44));
        assert_eq!(m1.register(0, &el0, row.encoding, None), None);

        // The stop mode at a read before any write.
        let m1 = m1_cores();
        let (lines, stop) = recorder();
        m1.set_stop(stop);
        assert_eq!(m1.register(0, &el2, row.encoding, None), Some(0));
        let seen = lines.lock().clone();
        if READ_FIRST.contains(&row.encoding) {
            assert!(seen.is_empty(), "{}: {seen:?}", row.name);
        } else {
            assert_eq!(seen.len(), 1, "{}: {seen:?}", row.name);
            assert!(
                seen[0].contains(&format!("reads {}", row.name)),
                "{}",
                seen[0]
            );
            assert!(seen[0].contains("marked D"), "{}", seen[0]);
        }
        // After a write a read is no stop.
        let m1 = m1_cores();
        let (lines, stop) = recorder();
        m1.set_stop(stop);
        m1.register(0, &el2, row.encoding, Some(5));
        assert_eq!(m1.register(0, &el2, row.encoding, None), Some(5));
        assert!(lines.lock().is_empty(), "{}", row.name);
    }
}

/// `CNTVCT_ALIAS_EL0` under `apple-m1` (card MC6, mark TR): the machine's
/// counter with `CNTVOFF_EL2` taken off outside the regime of EL2, as
/// `CNTVCT_EL0` reads it; a count that moves, read-only, and no stop. The
/// counts and the offset are made up.
#[test]
fn the_counter_alias_reads_the_machine_counter_with_the_virtual_offset() {
    use vmlab_hv_tcg_aarch64::sysreg::reg;
    let now = Arc::new(AtomicU64::new(0x1234_5678));
    let clock = now.clone();
    let m1 = Cores::with_model(
        Model::AppleM1,
        (0..MAX_CPUS)
            .map(|_| Arc::new(CoreFiq::new(Arc::new(Line::default()))))
            .collect(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    let (lines, stop) = recorder();
    m1.set_stop(stop);
    let mut el2 = State::reset_at_el2(0x8_0000_4000, model(0));
    el2.system.regs[reg::CNTVOFF_EL2] = 0x1000;
    let mut el1 = el2.clone();
    el1.context.el = 1;
    let mut el0 = el2.clone();
    el0.context.el = 0;
    assert_eq!(
        CNTVCT_ALIAS,
        vmlab_hv_tcg_aarch64::sysreg::encoding(3, 4, 15, 10, 6)
    );
    for id in [0, 4] {
        // In the regime of EL2 the whole count, at EL1 the offset behind.
        assert_eq!(m1.register(id, &el2, CNTVCT_ALIAS, None), Some(0x1234_5678));
        assert_eq!(m1.register(id, &el1, CNTVCT_ALIAS, None), Some(0x1234_4678));
    }
    // It counts with the machine's counter: no stored value.
    now.store(0x2_0000_0000, Ordering::SeqCst);
    assert_eq!(
        m1.register(0, &el2, CNTVCT_ALIAS, None),
        Some(0x2_0000_0000)
    );
    assert_eq!(
        m1.register(4, &el1, CNTVCT_ALIAS, None),
        Some(0x1_ffff_f000)
    );
    // An offset past the count wraps, as CNTVCT_EL0 does.
    now.store(0x10, Ordering::SeqCst);
    assert_eq!(
        m1.register(0, &el1, CNTVCT_ALIAS, None),
        Some(0x10u64.wrapping_sub(0x1000))
    );
    // Read-only, and not at EL0 while the kernel has not opened the
    // virtual counter to EL0.
    assert_eq!(m1.register(0, &el2, CNTVCT_ALIAS, Some(5)), None);
    assert_eq!(m1.register(0, &el0, CNTVCT_ALIAS, None), None);
    // With EL0VCTEN (card #2780, stop Y11) a program reads it: with the
    // offset behind under EL1's kernel (CNTKCTL_EL1), the whole count
    // under a kernel at EL2 (TGE: CNTHCTL_EL2, which has the bit at
    // the same place with E2H). The bit of the physical counter alone opens nothing, and
    // nothing lets EL0 write.
    let mut open = el0.clone();
    open.system.regs[reg::CNTKCTL_EL1] = 1 << 0;
    assert_eq!(m1.register(0, &open, CNTVCT_ALIAS, None), None);
    open.system.regs[reg::CNTKCTL_EL1] = 1 << 1;
    assert_eq!(
        m1.register(0, &open, CNTVCT_ALIAS, None),
        Some(0x10u64.wrapping_sub(0x1000))
    );
    assert_eq!(m1.register(0, &open, CNTVCT_ALIAS, Some(5)), None);
    let mut host = el0.clone();
    host.system.regs[reg::HCR_EL2] |=
        vmlab_hv_tcg_aarch64::sysreg::HCR_TGE | vmlab_hv_tcg_aarch64::sysreg::HCR_E2H;
    assert_eq!(m1.register(0, &host, CNTVCT_ALIAS, None), None);
    host.system.regs[reg::CNTHCTL_EL2] = 1 << 1;
    assert_eq!(m1.register(0, &host, CNTVCT_ALIAS, None), Some(0x10));
    // A read before any write is no stop: its value is not a reset value.
    assert!(lines.lock().is_empty(), "{:?}", lines.lock());
    // Not a register of the CPU of the bring-up.
    assert_eq!(cores(1).mrs(0, CNTVCT_ALIAS), None);
}

/// The registers that the page table monitor of 27.3.1 writes at its
/// guarded level (card #3258, G1452): each keeps what was written, on both
/// core types.
#[test]
fn the_registers_of_the_page_table_monitor_keep_what_is_written() {
    use vmlab_hv_tcg_aarch64::sysreg::encoding;
    let line = Arc::new(Line::default());
    let fiq = || Arc::new(CoreFiq::new(line.clone()));
    let m1 = Cores::with_model(
        Model::AppleM1,
        (0..5).map(|_| fiq()).collect(),
        Arc::new(|| 0),
    );
    let mut state = State::reset_at_el2(0x8_0000_4000, model(0));
    state.gxf.guarded = true;
    for (op1, crm, op2) in [(6, 8, 5), (1, 8, 2), (6, 15, 1)] {
        let register = encoding(3, op1, 15, crm, op2);
        for id in [0, 4] {
            assert!(m1.has_row(id, register), "{}", encoding_name(register));
            m1.register(id, &state, register, Some(0x51 + id as u64));
            assert_eq!(
                m1.register(id, &state, register, None),
                Some(0x51 + id as u64)
            );
        }
    }
}
