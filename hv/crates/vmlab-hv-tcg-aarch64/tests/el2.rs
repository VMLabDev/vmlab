//! EL2 with VHE in the core (card Z4 of phase asahi, E3 to E7 of
//! `hv/docs/plans/phase-asahi/DESIGN.md`): the registers of EL2, the names
//! that reach them while E2H is set, the exceptions that go to EL2, the
//! regime EL2&0 and its TLB, and the timers of EL2, on the model
//! `vmlab-v8.5-el2`, and the same instructions on `vmlab-v8.5`, which has
//! no EL2. Every test runs with the JIT off and on.
//!
//! What a test expects is general knowledge of the architecture's public
//! register layouts and of the rules of VHE. The lockstep of the group
//! `el2` against QEMU (E8) checks the same against a running leader.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::mmu::Regime;
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::sysreg::{self, CpuModel, V8_5, V8_5_EL2, reg};
use vmlab_hv_tcg_aarch64::timer::{self, Clock};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const CODE: u64 = RAM;
const VECTORS: u64 = RAM + 0x1000;
const ROOT: u64 = RAM + 0x4000;
const DATA: u64 = RAM + 0x2_0000;
const OTHER: u64 = RAM + 0x2_1000;
const VA: u64 = 0x80_0012_3000;

/// `SMC #0`: the machine call that ends every run, at the end of the code
/// and in every entry of the vector table. `HVC` is an exception on a model
/// with EL2.
const SMC: u32 = 0xd400_0003;
const IL: u64 = 1 << 25;
const HOST: u64 = sysreg::HCR_E2H | sysreg::HCR_TGE | sysreg::HCR_RW;

fn encoding(name: &str) -> u16 {
    sysreg::ROWS[sysreg::index(name)].encoding
}

fn ldr(rt: u32, rn: u32) -> u32 {
    0xf940_0000 | rn << 5 | rt
}

/// `FMOV D0, X0`: an FP instruction.
const FMOV: u32 = 0x9e67_0000;

struct Machine {
    cpu: Cpu<FlatMemory>,
}

impl Machine {
    /// A CPU of `model` with `words` at `CODE` and the call after them, the
    /// MMU off, and the vector tables of EL1 and EL2 at `VECTORS`. On a
    /// model with EL2 it starts at EL2 with SP_EL2 and HCR_EL2 `hcr`, else
    /// at EL1.
    fn new(model: &'static CpuModel, hcr: u64, words: &[u32], jit: bool) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        let mut code = words.to_vec();
        code.push(SMC);
        data[..code.len() * 4].copy_from_slice(&asm::bytes(&code));
        for word in data[0x1000..0x1800].as_chunks_mut::<4>().0 {
            *word = SMC.to_le_bytes();
        }
        let mut state = if model.extensions.contains(sysreg::Extensions::EL2) {
            State::reset_at_el2(CODE, model)
        } else {
            State::reset_as(CODE, model)
        };
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        regs[reg::VBAR_EL2] = VECTORS;
        regs[reg::HCR_EL2] = hcr | sysreg::HCR_E2H;
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
        cpu.clock = Clock::Manual(1000);
        if jit {
            cpu.set_jit(true).expect("the JIT starts");
        }
        Self { cpu }
    }

    fn word(&mut self, address: u64) -> u64 {
        let mut bytes = [0u8; 8];
        self.cpu.memory.read(address, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    /// Run until a call. The offset in the vector table of the exception
    /// that ended it, or `None` for the call at the end of the code.
    fn run(&mut self) -> Option<u64> {
        self.cpu.taken = None;
        let stop = self.cpu.run(1000);
        let Stop::Hypercall { pc, .. } = stop else {
            panic!("{stop:?}");
        };
        (VECTORS..VECTORS + 0x800)
            .contains(&pc)
            .then(|| pc - VECTORS)
    }

    fn regs(&self) -> &[u64] {
        &self.cpu.state.system.regs
    }
}

#[test]
fn the_registers_of_el2_exist_at_el2_only_and_only_on_a_model_with_el2() {
    for jit in [false, true] {
        let read = asm::mrs(1, encoding("TPIDR_EL2"));
        let mut machine = Machine::new(&V8_5_EL2, HOST, &[read], jit);
        machine.cpu.state.system.regs[sysreg::index("TPIDR_EL2")] = 0x1234;
        assert_eq!(machine.run(), None);
        assert_eq!(machine.cpu.state.x(1), 0x1234);
        // CurrentEL says EL2.
        let mut machine = Machine::new(&V8_5_EL2, HOST, &[asm::mrs(2, 0xc212)], jit);
        assert_eq!(machine.run(), None);
        assert_eq!(machine.cpu.state.x(2), 8);
        // At EL1 of the same model: undefined, taken to EL1.
        let mut machine = Machine::new(&V8_5_EL2, sysreg::HCR_RW, &[read], jit);
        assert!(machine.cpu.state.set_cpsr(0x3c5));
        assert_eq!(machine.run(), Some(0x200));
        assert_eq!(machine.regs()[reg::ESR_EL1], 0x0200_0000);
        // `vmlab-v8.5` has no EL2.
        let mut machine = Machine::new(&V8_5, 0, &[read], jit);
        assert_eq!(machine.run(), Some(0x200));
        assert_eq!(machine.regs()[reg::ESR_EL1], 0x0200_0000);
        assert!(!machine.cpu.state.set_cpsr(0x3c9));
    }
}

#[test]
fn e2h_reads_as_one_and_a_write_keeps_it() {
    for jit in [false, true] {
        let hcr = encoding("HCR_EL2");
        let words = [asm::msr(hcr, 31), asm::mrs(3, hcr)];
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        assert_eq!(machine.run(), None);
        assert_eq!(machine.cpu.state.x(3), sysreg::HCR_E2H);
    }
}

#[test]
fn with_e2h_an_el1_name_reaches_el2_and_an_el12_name_reaches_el1() {
    for jit in [false, true] {
        let words = [
            asm::movz(1, 0x11, 0),
            asm::msr(encoding("TCR_EL1"), 1),
            asm::movz(1, 0x22, 0),
            asm::msr(encoding("TCR_EL12"), 1),
            asm::movz(1, 0x33, 0),
            asm::msr(encoding("CONTEXTIDR_EL1"), 1),
            asm::mrs(4, encoding("TCR_EL2")),
            asm::mrs(5, encoding("TCR_EL12")),
            asm::mrs(6, encoding("TCR_EL1")),
            // A register that E2H does not redirect: TPIDR_EL1 is EL1's.
            asm::msr(encoding("TPIDR_EL1"), 1),
            // The timers: CNTP_CVAL_EL0 is the physical timer of EL2, and
            // CNTP_CVAL_EL02 the one of EL0.
            asm::movz(1, 0x44, 0),
            asm::msr(encoding("CNTP_CVAL_EL0"), 1),
            asm::movz(1, 0x55, 0),
            asm::msr(encoding("CNTP_CVAL_EL02"), 1),
            asm::movz(1, 0x66, 0),
            asm::msr(encoding("CNTV_CVAL_EL0"), 1),
            asm::mrs(7, encoding("CNTHV_CVAL_EL2")),
            // SP_EL1 by name.
            asm::movz(1, 0x77, 0),
            asm::msr(encoding("SP_EL1"), 1),
        ];
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        assert_eq!(machine.run(), None);
        let state = &machine.cpu.state;
        assert_eq!(state.system.regs[reg::TCR_EL2], 0x11);
        assert_eq!(state.system.regs[reg::TCR_EL1], 0x22);
        assert_eq!((state.x(4), state.x(5), state.x(6)), (0x11, 0x22, 0x11));
        assert_eq!(state.system.regs[sysreg::index("CONTEXTIDR_EL2")], 0x33);
        assert_eq!(state.system.regs[sysreg::index("CONTEXTIDR_EL1")], 0);
        assert_eq!(state.system.regs[sysreg::index("TPIDR_EL1")], 0x33);
        let timers = &state.system.timers;
        assert_eq!(timers[usize::from(timer::HYP_PHYSICAL)].compare, 0x44);
        assert_eq!(timers[usize::from(timer::PHYSICAL)].compare, 0x55);
        assert_eq!(timers[usize::from(timer::HYP_VIRTUAL)].compare, 0x66);
        assert_eq!(state.x(7), 0x66);
        assert_eq!(state.slots[vmlab_hv_tcg_aarch64::state::slot::SP_EL1], 0x77);
        // The names `_EL12` and `_EL02` are undefined below EL2.
        let words = [asm::mrs(1, encoding("TCR_EL12"))];
        let mut machine = Machine::new(&V8_5_EL2, sysreg::HCR_RW, &words, jit);
        assert!(machine.cpu.state.set_cpsr(0x3c5));
        assert_eq!(machine.run(), Some(0x200));
        assert_eq!(machine.regs()[reg::ESR_EL1], 0x0200_0000);
    }
}

/// Go from EL2 to EL0 with SP_EL0 at the words after the return, which
/// follow `before` words.
fn to_el0(before: usize) -> Vec<u32> {
    let mut words = Vec::new();
    words.extend(asm::load(16, 0x3c0));
    words.push(asm::msr(encoding("SPSR_EL1"), 16));
    let target = CODE + 4 * (before + words.len() + 6) as u64;
    words.extend(asm::load(16, target));
    words.push(asm::msr(encoding("ELR_EL1"), 16));
    words.push(asm::ERET);
    words
}

#[test]
fn with_tge_el0_calls_and_faults_go_to_el2() {
    for jit in [false, true] {
        let mut words = to_el0(0);
        words.push(asm::svc(0x42));
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        assert_eq!(machine.run(), Some(0x400));
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x5600_0042);
        assert_eq!(machine.regs()[reg::SPSR_EL2], 0x3c0);
        assert_eq!(machine.regs()[reg::ELR_EL2], CODE + 4 * words.len() as u64);
        assert_eq!(machine.regs()[reg::ESR_EL1], 0);
        assert_eq!(machine.cpu.state.context.el, 2);
        // An FP instruction at EL0 with CPTR_EL2.FPEN 1: trapped to EL2.
        let mut words = vec![asm::movz(1, 0x10, 1), asm::msr(encoding("CPACR_EL1"), 1)];
        words.extend(to_el0(2));
        words.push(FMOV);
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        assert_eq!(machine.run(), Some(0x400));
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x1fe0_0000);
        assert_eq!(machine.regs()[reg::CPTR_EL2], 1 << 20);
        // The same at EL2 runs.
        let words = [
            asm::movz(1, 0x10, 1),
            asm::msr(encoding("CPACR_EL1"), 1),
            FMOV,
        ];
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        assert_eq!(machine.run(), None);
        // EL0 reads the counter as CNTHCTL_EL2 lets it, not CNTKCTL_EL1.
        let mut words = to_el0(0);
        words.push(asm::mrs(3, encoding("CNTVCT_EL0")));
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        machine.cpu.state.system.regs[reg::CNTKCTL_EL1] = 3;
        assert_eq!(machine.run(), Some(0x400));
        assert_eq!(machine.regs()[reg::ESR_EL2] >> 26, 0x18);
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        machine.cpu.state.system.regs[reg::CNTHCTL_EL2] = 3;
        // The read runs; the call at the end is undefined at EL0.
        assert_eq!(machine.run(), Some(0x400));
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x0200_0000);
        assert_eq!(machine.cpu.state.x(3), 1000);
    }
}

#[test]
fn hvc_is_an_exception_to_el2_and_a_return_to_el1_under_tge_is_illegal() {
    for jit in [false, true] {
        let mut machine = Machine::new(&V8_5_EL2, HOST, &[asm::hvc(0x99)], jit);
        assert_eq!(machine.run(), Some(0x200));
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x5800_0099 | IL);
        assert_eq!(machine.regs()[reg::ELR_EL2], CODE + 4);
        // From EL1 with TGE clear: from a lower level.
        let mut words = vec![asm::movz(16, 0x3c5, 0), asm::msr(encoding("SPSR_EL2"), 16)];
        let target = CODE + 4 * (words.len() as u64 + 6);
        words.extend(asm::load(16, target));
        words.push(asm::msr(encoding("ELR_EL2"), 16));
        words.push(asm::ERET);
        words.push(asm::hvc(7));
        let mut machine = Machine::new(&V8_5_EL2, sysreg::HCR_RW, &words, jit);
        assert_eq!(machine.run(), Some(0x400));
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x5800_0007 | IL);
        assert_eq!(machine.regs()[reg::SPSR_EL2], 0x3c5);
        // HCD makes it undefined, at EL1.
        let mut machine = Machine::new(&V8_5_EL2, sysreg::HCR_RW | sysreg::HCR_HCD, &words, jit);
        assert_eq!(machine.run(), Some(0x200));
        assert_eq!(machine.regs()[reg::ESR_EL1], 0x0200_0000);
        // The same return with TGE set: the level stays EL2 and IL is set.
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        assert_eq!(machine.run(), Some(0x200));
        assert_eq!(machine.regs()[reg::ESR_EL2], 0x3a00_0000);
        assert_eq!(machine.regs()[reg::SPSR_EL2] & (1 << 20 | 0xf), 1 << 20 | 9);
    }
}

#[test]
fn interrupts_go_where_hcr_el2_routes_them() {
    for (hcr, el, daif, taken) in [
        // EL1 with IMO: to EL2, whatever PSTATE.I says.
        (sysreg::HCR_RW | sysreg::HCR_IMO, 1, 0xf, Some(2)),
        // EL1 without: to EL1, masked by PSTATE.I.
        (sysreg::HCR_RW, 1, 0xf, None),
        (sysreg::HCR_RW, 1, 0x0, Some(1)),
        // EL2 without IMO and TGE: the interrupt is for EL1, not taken.
        (sysreg::HCR_RW, 2, 0x0, None),
        // EL2 with TGE: taken unless masked.
        (HOST, 2, 0x0, Some(2)),
        (HOST, 2, 0xf, None),
        // EL0 with E2H and TGE: to EL2 unless masked, as the Arm manual
        // (DDI 0487H.a) has it and QEMU's `arm_excp_unmasked` cites it
        // (card #3258, G1456). This row said "whatever PSTATE.I says".
        (HOST, 0, 0x0, Some(2)),
        (HOST, 0, 0xf, None),
        // EL0 with TGE alone: to EL2, whatever PSTATE.I says.
        (sysreg::HCR_RW | sysreg::HCR_TGE, 0, 0xf, Some(2)),
    ] {
        let mut machine = Machine::new(&V8_5_EL2, hcr, &[asm::NOP], false);
        let cpsr = [0x3c0, 0x3c5, 0x3c9][el];
        assert!(machine.cpu.state.set_cpsr(cpsr & !0x3c0 | daif << 6));
        machine.cpu.irq = true;
        machine.cpu.step().unwrap();
        let level = machine.cpu.taken.map(|_| machine.cpu.state.context.el);
        assert_eq!(level, taken, "{hcr:#x} EL{el} {daif:#x}");
    }
}

#[test]
fn the_regime_el2_and_0_translates_through_its_own_tables_and_tlb() {
    for jit in [false, true] {
        // A load of VA at EL2, a change of its descriptor, TLBI VAE1 (which
        // at EL2 with TGE is of EL2&0), and the load again; then AT S1E1R
        // and AT S1E2R.
        let mut words = asm::load(0, VA).to_vec();
        words.extend(asm::load(5, 0));
        words.extend([ldr(1, 0), asm::msr(encoding("TPIDR_EL2"), 31)]);
        // str x6, [x7]: the new descriptor.
        words.push(0xf900_00e6);
        words.push(0xd503_3f9f); // dsb sy
        words.push(asm::lsr(8, 0, 12));
        words.push(asm::sys(0x0439, 8)); // tlbi vae1, x8
        words.push(ldr(2, 0));
        words.push(asm::sys(0x03c0, 0)); // at s1e1r, x0
        words.push(asm::mrs(3, encoding("PAR_EL1")));
        words.push(asm::sys(0x23c0, 0)); // at s1e2r, x0
        words.push(asm::mrs(4, encoding("PAR_EL1")));
        let mut machine = Machine::new(&V8_5_EL2, HOST, &words, jit);
        let regs = &mut machine.cpu.state.system.regs;
        regs[reg::TTBR0_EL2] = ROOT;
        regs[reg::TCR_EL2] = 16 | 16 << 16 | 2 << 30 | 2 << 32;
        regs[reg::MAIR_EL2] = 0xff;
        regs[reg::SCTLR_EL2] |= sysreg::sctlr::M;
        // The regime of EL1 has the MMU off.
        machine.cpu.state.refresh();
        let mut next = ROOT + 0x1000;
        let mut map = |machine: &mut Machine, va: u64, leaf: u64| -> u64 {
            let mut table = ROOT;
            for level in 0..3 {
                let entry = table + ((va >> (39 - 9 * level)) & 0x1ff) * 8;
                let mut found = machine.word(entry) & 0x0000_ffff_ffff_f000;
                if found == 0 {
                    found = next;
                    next += 0x1000;
                    machine
                        .cpu
                        .memory
                        .write(entry, &(found | 3).to_le_bytes())
                        .unwrap();
                }
                table = found;
            }
            let entry = table + ((va >> 12) & 0x1ff) * 8;
            machine
                .cpu
                .memory
                .write(entry, &(leaf | 3).to_le_bytes())
                .unwrap();
            entry
        };
        map(&mut machine, CODE, CODE | 1 << 10 | 1 << 7);
        map(&mut machine, VECTORS, VECTORS | 1 << 10 | 1 << 7);
        let entry = map(&mut machine, VA, DATA | 1 << 10);
        machine.cpu.state.set_x(6, OTHER | 1 << 10 | 3);
        machine.cpu.state.set_x(7, entry);
        machine
            .cpu
            .memory
            .write(DATA, &0x1111u64.to_le_bytes())
            .unwrap();
        machine
            .cpu
            .memory
            .write(OTHER, &0x2222u64.to_le_bytes())
            .unwrap();
        // The code is identity mapped: the descriptor is written there too.
        map(&mut machine, entry & !0xfff, (entry & !0xfff) | 1 << 10);
        assert_eq!(machine.run(), None, "jit {jit}");
        let state = &machine.cpu.state;
        assert_eq!((state.x(1), state.x(2)), (0x1111, 0x2222), "jit {jit}");
        // Both translations in EL2&0: TGE gives AT S1E1R that regime too.
        assert_eq!(state.x(3) & 0x0000_ffff_ffff_f001, OTHER);
        assert_eq!(state.x(4) & 0x0000_ffff_ffff_f001, OTHER);
        assert_eq!(machine.cpu.state.context.el, 2);
    }
}

#[test]
fn a_change_of_regime_keeps_the_entries_of_each() {
    let mut state = State::reset_at_el2(CODE, &V8_5_EL2);
    state.system.regs[reg::HCR_EL2] = HOST;
    state.refresh();
    let mut mmu = vmlab_hv_tcg_aarch64::mmu::Mmu::new(&state);
    assert_eq!(mmu.regime(), Regime::El20);
    let mut memory = FlatMemory::new(RAM, vec![0; 0x1000]);
    mmu.page(&mut memory, RAM, vmlab_hv_tcg_aarch64::mmu::Kind::Read)
        .unwrap();
    assert_eq!(mmu.entries(), 1);
    // EL1 with TGE clear: the regime EL1&0, and the entry of EL2&0 stays.
    state.system.regs[reg::HCR_EL2] = sysreg::HCR_RW | sysreg::HCR_E2H;
    assert!(state.set_cpsr(0x3c5));
    let changes = mmu.changes();
    mmu.sync(&state);
    assert_eq!(mmu.regime(), Regime::El10);
    assert!(mmu.changes() > changes);
    assert_eq!(mmu.entries(), 1);
    assert_eq!(mmu.hit(RAM, 8, vmlab_hv_tcg_aarch64::mmu::flag::PR), None);
    mmu.flush_page(Regime::El20, RAM >> 12, None);
    assert_eq!(mmu.entries(), 0);
}

#[test]
fn the_timers_of_el2_have_their_own_lines() {
    let words = [
        asm::movz(1, 500, 0),
        asm::msr(encoding("CNTHP_CVAL_EL2"), 1),
        asm::movz(1, 1, 0),
        asm::msr(encoding("CNTHP_CTL_EL2"), 1),
        asm::mrs(2, encoding("CNTP_CTL_EL0")),
    ];
    let mut machine = Machine::new(&V8_5_EL2, HOST, &words, false);
    assert_eq!(machine.run(), None);
    // Fired at 1000: ISTATUS through the name of EL0, which reaches it.
    assert_eq!(machine.cpu.state.x(2), 5);
    let lines = machine.cpu.timer_lines();
    assert!(lines.hyp_physical && !lines.physical && !lines.virtual_ && !lines.hyp_virtual);
}

/// E5 of phase asahi: in the regime of EL1, with TGE clear, CPTR_EL2 traps
/// an FP access of EL1 to EL2 while FPEN has its bit 0 clear, and a trap
/// of CPACR_EL1 comes first and goes to EL1.
#[test]
fn cptr_el2_traps_fp_at_el1_to_el2() {
    for jit in [false, true] {
        for (cptr, cpacr, ended) in [
            // CPTR_EL2 traps, CPACR_EL1 does not: to EL2, from a lower level.
            (0u64, 3u64, Some((0x400, 2))),
            (2 << 20, 3 << 20, Some((0x400, 2))),
            // Neither traps: the FP instruction runs, and the call ends it.
            (1 << 20, 3 << 20, None),
            (3 << 20, 1 << 20, None),
            // CPACR_EL1 traps: to EL1 itself.
            (0, 0, Some((0x200, 1))),
        ] {
            let cpacr = if cpacr == 3 { 3 << 20 } else { cpacr };
            let mut words = vec![asm::movz(16, 0x3c5, 0), asm::msr(encoding("SPSR_EL2"), 16)];
            let target = CODE + 4 * (words.len() as u64 + 6);
            words.extend(asm::load(16, target));
            words.push(asm::msr(encoding("ELR_EL2"), 16));
            words.push(asm::ERET);
            words.push(FMOV);
            let mut machine = Machine::new(&V8_5_EL2, sysreg::HCR_RW, &words, jit);
            machine.cpu.state.system.regs[reg::CPTR_EL2] = cptr;
            machine.cpu.state.system.regs[reg::CPACR_EL1] = cpacr;
            machine.cpu.state.refresh();
            let offset = machine.run();
            let label = format!("CPTR {cptr:#x} CPACR {cpacr:#x} jit {jit}");
            match ended {
                None => {
                    assert_eq!(offset, None, "{label}");
                    assert_eq!(machine.cpu.state.context.el, 1, "{label}");
                }
                Some((vector, level)) => {
                    assert_eq!(offset, Some(vector), "{label}");
                    assert_eq!(machine.cpu.state.context.el, level, "{label}");
                    let esr = if level == 2 {
                        reg::ESR_EL2
                    } else {
                        reg::ESR_EL1
                    };
                    assert_eq!(machine.regs()[esr], 0x1fe0_0000, "{label}");
                }
            }
        }
    }
}
