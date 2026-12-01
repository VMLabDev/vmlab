//! BTI in the model `vmlab-v8.5-bti` (card Y14, N16 of
//! `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`): PSTATE.BTYPE after `BR`
//! and `BLR`, the GP bit of a page, the check of the first instruction
//! after an indirect branch, the Branch Target exception, SCTLR_EL1.BT1,
//! and BTYPE in SPSR_EL1 at an exception and an exception return. Every
//! test runs with the JIT off and on, and `vmlab-v8.5`, which has no BTI,
//! runs the same code without a check. The lockstep against QEMU's `max`
//! is the proof (`VERIFICATION.md`, card Y14); this test keeps the core
//! where the lockstep left it, without QEMU.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::exception::{Cause, Exception};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::sysreg::{self, CpuModel, V8_0, V8_5, V8_5_BTI, V8_5_PAUTH, reg};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const CODE: u64 = RAM;
const VECTORS: u64 = RAM + 0x1000;
const ROOT: u64 = RAM + 0x2000;
const TABLE_PAGES: u64 = 16;
/// The page of the branch targets, and where the tests map it.
const TARGET_PA: u64 = RAM + 0x3_0000;
const TARGET: u64 = 0x80_0040_0000;
/// A page of data that nothing maps.
const UNMAPPED: u64 = 0x80_0080_0000;

const VALID_PAGE: u64 = 3;
const AF: u64 = 1 << 10;
const READ_ONLY: u64 = 1 << 7;
const GP: u64 = 1 << 50;

const HVC: u32 = 0xd400_0002;
const BTI: u32 = 0xd503_241f;
const BTI_C: u32 = 0xd503_245f;
const BTI_J: u32 = 0xd503_249f;
const BTI_JC: u32 = 0xd503_24df;
const PACIASP: u32 = 0xd503_233f;
const PACIBSP: u32 = 0xd503_237f;
const BRK: u32 = 0xd420_0020;
const SVC: u32 = 0xd400_0001;
/// `LDR X1, [X2]`.
const LDR: u32 = 0xf940_0041;
/// The syndrome of a Branch Target exception without its BTYPE.
const BRANCH_TARGET: u64 = 0x0d << 26 | 1 << 25;

struct Machine {
    cpu: Cpu<FlatMemory>,
    next_table: u64,
}

impl Machine {
    /// A CPU of `model` at EL1 with the MMU on, the 4K granule, `words` at
    /// `CODE` mapped at its own address (guarded where `code_gp`), and
    /// `target` at `TARGET` (guarded where `target_gp`). Every exception
    /// ends a run at the call that fills the vector table.
    fn new(
        model: &'static CpuModel,
        words: &[u32],
        code_gp: bool,
        target: &[u32],
        target_gp: bool,
        jit: bool,
    ) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        for word in data[0x1000..0x2000].as_chunks_mut::<4>().0 {
            *word = HVC.to_le_bytes();
        }
        let at = (TARGET_PA - RAM) as usize;
        data[at..at + target.len() * 4].copy_from_slice(&asm::bytes(target));
        let mut state = State::reset_as(CODE, model);
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        regs[reg::TTBR0_EL1] = ROOT | 1 << 48;
        regs[reg::TTBR1_EL1] = ROOT;
        regs[reg::TCR_EL1] = 16 | 16 << 16 | 2 << 30 | 2 << 32 | 1 << 36;
        regs[reg::MAIR_EL1] = 0x04ff;
        regs[reg::SCTLR_EL1] |= sysreg::sctlr::M;
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
        if jit {
            cpu.set_jit(true).expect("the JIT starts");
        }
        let mut machine = Self {
            cpu,
            next_table: ROOT + 0x1000,
        };
        let gp = |on: bool| if on { GP } else { 0 };
        machine.map(CODE, CODE | AF | READ_ONLY | gp(code_gp));
        machine.map(VECTORS, VECTORS | AF | READ_ONLY);
        machine.map(TARGET, TARGET_PA | AF | READ_ONLY | gp(target_gp));
        machine
    }

    fn word(&mut self, address: u64) -> u64 {
        let mut bytes = [0u8; 8];
        self.cpu.memory.read(address, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    /// Map the 4K page of `va` with the page descriptor `leaf`.
    fn map(&mut self, va: u64, leaf: u64) {
        let mut table = ROOT;
        for level in 0..3 {
            let entry = table + ((va >> (39 - 9 * level)) & 0x1ff) * 8;
            let mut next = self.word(entry) & 0x0000_ffff_ffff_f000;
            if next == 0 {
                next = self.next_table;
                self.next_table += 0x1000;
                assert!(next < ROOT + TABLE_PAGES * 0x1000, "the tables are full");
                self.cpu
                    .memory
                    .write(entry, &(next | 3).to_le_bytes())
                    .unwrap();
            }
            table = next;
        }
        let entry = table + ((va >> 12) & 0x1ff) * 8;
        self.cpu
            .memory
            .write(entry, &(leaf | VALID_PAGE).to_le_bytes())
            .unwrap();
    }

    /// Run from the start of the code until a call. The exception that the
    /// CPU took, with ESR_EL1, ELR_EL1 and SPSR_EL1 after it.
    fn run(&mut self) -> Option<(Exception, u64, u64, u64)> {
        self.cpu.state.set_pc(CODE);
        self.cpu.taken = None;
        let stop = self.cpu.run(1000);
        assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
        self.cpu.taken.map(|taken| {
            let Cause::Exception(exception) = taken.cause else {
                panic!("{taken:?}");
            };
            let regs = &self.cpu.state.system.regs;
            (
                exception,
                regs[reg::ESR_EL1],
                regs[reg::ELR_EL1],
                regs[reg::SPSR_EL1],
            )
        })
    }
}

/// The four kinds of indirect branch to `TARGET`, by the BTYPE that each
/// sets from a page that is guarded: `BR` from X16 and from X17 (1), `BLR`
/// (2), and `BR` from another register (3).
const KINDS: [(&str, u32, bool, u8); 4] = [
    ("br x16", 16, false, 1),
    ("br x17", 17, false, 1),
    ("blr x9", 9, true, 2),
    ("br x9", 9, false, 3),
];

fn branch(register: u32, link: bool) -> Vec<u32> {
    let mut words = asm::load(register, TARGET).to_vec();
    words.extend(asm::load(2, UNMAPPED));
    if link {
        words.push(asm::blr(register));
    } else {
        words.push(asm::adr_after_next(30));
        words.push(asm::br(register));
    }
    words.push(HVC);
    words
}

/// The BTYPEs that each landing word takes, with SCTLR_EL1.BT1 clear and
/// set.
fn takes(word: u32, btype: u8, bt1: bool) -> bool {
    match word {
        BTI_C => btype != 3,
        BTI_J => btype != 2,
        BTI_JC | BRK => true,
        PACIASP | PACIBSP => btype != 3 || !bt1,
        _ => false,
    }
}

#[test]
fn the_first_instruction_after_an_indirect_branch_into_a_guarded_page_is_checked() {
    let landings = [
        BTI,
        BTI_C,
        BTI_J,
        BTI_JC,
        PACIASP,
        PACIBSP,
        BRK,
        asm::NOP,
        asm::RET,
    ];
    let mut checked = 0;
    for jit in [false, true] {
        for (name, register, link, btype) in KINDS {
            for landing in landings {
                for bt1 in [false, true] {
                    let code = branch(register, link);
                    let mut machine =
                        Machine::new(&V8_5_BTI, &code, true, &[landing, HVC], true, jit);
                    if bt1 {
                        machine.cpu.state.system.regs[reg::SCTLR_EL1] |= sysreg::sctlr::BT1;
                    }
                    let case = format!("{name} to {landing:08x}, BT1 {bt1}, JIT {jit}");
                    let taken = machine.run();
                    if !takes(landing, btype, bt1) {
                        let (exception, esr, elr, spsr) = taken.expect(&case);
                        assert_eq!(exception, Exception::BranchTarget(btype), "{case}");
                        assert_eq!(esr, BRANCH_TARGET | u64::from(btype), "{case}");
                        assert_eq!(elr, TARGET, "{case}");
                        assert_eq!(spsr >> 10 & 3, u64::from(btype), "{case}");
                        assert_eq!(machine.cpu.state.btype, 0, "{case}");
                        checked += 1;
                    } else if landing == BRK {
                        // A breakpoint saves the BTYPE that it was checked
                        // against, and returns to be checked again.
                        let (exception, _, elr, spsr) = taken.expect(&case);
                        assert_eq!(exception, Exception::Breakpoint(1), "{case}");
                        assert_eq!((elr, spsr >> 10 & 3), (TARGET, u64::from(btype)), "{case}");
                    } else {
                        assert_eq!(taken, None, "{case}");
                        assert_eq!(machine.cpu.state.pc(), TARGET + 8, "{case}");
                    }
                }
            }
        }
    }
    // BTYPE 1 (two kinds): BTI, NOP and RET; 2: those and BTI j; 3: BTI,
    // BTI c, NOP and RET, and PACIASP and PACIBSP with BT1. Each with BT1
    // clear and set, interpreter and JIT.
    assert_eq!(checked, 2 * (2 * 3 * 2 + 4 * 2 + 4 + 6));
}

#[test]
fn a_page_that_is_not_guarded_and_a_model_without_bti_check_nothing() {
    for jit in [false, true] {
        for (name, register, link, _) in KINDS {
            let code = branch(register, link);
            for (model, target_gp) in [(&V8_5_BTI, false), (&V8_5, true), (&V8_0, true)] {
                let mut machine =
                    Machine::new(model, &code, true, &[asm::NOP, HVC], target_gp, jit);
                let case = format!("{name} on {}, GP {target_gp}, JIT {jit}", model.name);
                assert_eq!(machine.run(), None, "{case}");
                assert_eq!(machine.cpu.state.pc(), TARGET + 8, "{case}");
                assert_eq!(machine.cpu.state.btype, 0, "{case}");
            }
        }
    }
}

#[test]
fn br_from_a_page_that_is_not_guarded_sets_btype_1() {
    // From a page that is not guarded `BR` from any register is a 1, which
    // `BTI c` takes; from a guarded page a 3, which it does not.
    for jit in [false, true] {
        for code_gp in [false, true] {
            let code = branch(9, false);
            let mut machine = Machine::new(&V8_5_BTI, &code, code_gp, &[BTI_C, HVC], true, jit);
            let taken = machine.run().map(|(exception, ..)| exception);
            let expected = code_gp.then_some(Exception::BranchTarget(3));
            assert_eq!(taken, expected, "code GP {code_gp}, JIT {jit}");
        }
    }
}

#[test]
fn an_exception_of_the_checked_instruction_saves_btype_and_a_later_one_does_not() {
    for jit in [false, true] {
        for (name, register, link, btype) in KINDS {
            // From a page that is not guarded every `BR` is a 1.
            let btype = if register == 9 && !link { 1 } else { btype };
            let code = branch(register, link);
            // A data abort at the first instruction, in a page that is not
            // guarded: the instruction did not complete.
            let mut machine = Machine::new(&V8_5_BTI, &code, false, &[LDR, HVC], false, jit);
            let (exception, _, elr, spsr) = machine.run().expect(name);
            assert!(matches!(exception, Exception::DataAbort { .. }), "{name}");
            assert_eq!((elr, spsr >> 10 & 3), (TARGET, u64::from(btype)), "{name}");
            // `SVC` returns after itself, and saves BTYPE too, as QEMU's
            // `max` does.
            let mut machine = Machine::new(&V8_5_BTI, &code, false, &[SVC, HVC], false, jit);
            let (exception, _, elr, spsr) = machine.run().expect(name);
            assert_eq!(exception, Exception::SupervisorCall(0), "{name}");
            assert_eq!(
                (elr, spsr >> 10 & 3),
                (TARGET + 4, u64::from(btype)),
                "{name}"
            );
            // An exception later in the block saves 0.
            let mut machine =
                Machine::new(&V8_5_BTI, &code, false, &[asm::NOP, LDR, HVC], false, jit);
            let (_, _, elr, spsr) = machine.run().expect(name);
            assert_eq!((elr, spsr >> 10 & 3), (TARGET + 4, 0), "{name}");
        }
    }
}

#[test]
fn an_exception_return_takes_btype_from_spsr_and_checks_its_target() {
    for jit in [false, true] {
        for btype in 1..=3u64 {
            for (landing, takes_it) in [(BTI_JC, true), (asm::NOP, false)] {
                let mut code = asm::load(16, 0x3c5 | btype << 10).to_vec();
                code.push(asm::msr(asm::reg::SPSR_EL1, 16));
                code.extend(asm::load(16, TARGET));
                code.push(asm::msr(asm::reg::ELR_EL1, 16));
                code.push(asm::ERET);
                let mut machine = Machine::new(&V8_5_BTI, &code, false, &[landing, HVC], true, jit);
                let case = format!("BTYPE {btype} to {landing:08x}, JIT {jit}");
                let taken = machine.run().map(|(exception, esr, ..)| (exception, esr));
                if takes_it {
                    assert_eq!(taken, None, "{case}");
                } else {
                    assert_eq!(
                        taken,
                        Some((Exception::BranchTarget(btype as u8), BRANCH_TARGET | btype)),
                        "{case}"
                    );
                }
                // `vmlab-v8.5` keeps no BTYPE from SPSR_EL1.
                let mut machine = Machine::new(&V8_5, &code, false, &[landing, HVC], true, jit);
                assert_eq!(machine.run(), None, "{case} on vmlab-v8.5");
            }
        }
    }
}

#[test]
fn the_id_field_of_bti_is_only_in_the_bti_model() {
    let bt = |model: &'static CpuModel| {
        let state = State::reset_as(0, model);
        state.system.regs[sysreg::index("ID_AA64PFR1_EL1")] & 15
    };
    assert_eq!(bt(&V8_5_BTI), 1);
    assert_eq!(bt(&V8_5), 0);
    assert_eq!(bt(&V8_0), 0);
    // The rest of the ID registers of `vmlab-v8.5-bti` are those of
    // `vmlab-v8.5`.
    for (name, value) in V8_5.resets {
        let expected = if *name == "ID_AA64PFR1_EL1" {
            value | 1
        } else {
            *value
        };
        assert!(V8_5_BTI.resets.contains(&(*name, expected)), "{name}");
    }
    assert_eq!(V8_5_BTI.resets.len(), V8_5.resets.len());
    assert_eq!(V8_5_BTI.features, V8_5.features);
    assert_eq!(
        sysreg::model_named("vmlab-v8.5-bti").map(|model| model.name),
        Some("vmlab-v8.5-bti")
    );
}

#[test]
fn a_refused_call_after_an_indirect_branch_saves_btype() {
    // `SMC #0` at the target, which this machine does not serve: the
    // owner refuses it, as the lockstep against `max` does.
    const SMC: u32 = 0xd400_0003;
    for jit in [false, true] {
        let code = branch(9, true);
        let mut machine = Machine::new(&V8_5_BTI, &code, false, &[SMC, HVC], false, jit);
        machine.cpu.state.set_pc(CODE);
        let stop = machine.cpu.run(1000);
        let Stop::Hypercall { pc, .. } = stop else {
            panic!("{stop:?}");
        };
        assert_eq!(pc, TARGET, "JIT {jit}");
        // Served, the call returns with BTYPE as it was.
        assert_eq!(machine.cpu.state.btype, 2, "JIT {jit}");
        machine.cpu.refuse_hypercall(pc);
        assert_eq!(machine.cpu.state.btype, 0, "JIT {jit}");
        let regs = &machine.cpu.state.system.regs;
        assert_eq!(regs[reg::ELR_EL1], TARGET, "JIT {jit}");
        assert_eq!(regs[reg::SPSR_EL1] >> 10 & 3, 2, "JIT {jit}");
    }
}

#[test]
fn an_exception_return_that_is_itself_checked_leaves_btype_0() {
    // `BR` into a page that is not guarded, onto an `ERET` whose SPSR_EL1
    // holds BTYPE 1, which returns into a guarded page onto a `NOP`: no
    // exception, as on QEMU's `max`. A plain `ERET` with that SPSR_EL1
    // takes the Branch Target exception there
    // (`an_exception_return_takes_btype_from_spsr_and_checks_its_target`).
    const TARGET_NOP: u64 = TARGET + 0x800;
    for jit in [false, true] {
        let mut code = asm::load(16, 0x3c5 | 1 << 10).to_vec();
        code.push(asm::msr(asm::reg::SPSR_EL1, 16));
        code.extend(asm::load(16, TARGET_NOP));
        code.push(asm::msr(asm::reg::ELR_EL1, 16));
        code.extend(asm::load(9, CODE + 4 * (code.len() as u64 + 5)));
        code.push(asm::br(9));
        code.push(asm::ERET);
        let mut target = vec![HVC; 0x800 / 4];
        target.extend([asm::NOP, HVC]);
        let mut machine = Machine::new(&V8_5_BTI, &code, false, &target, true, jit);
        assert_eq!(machine.run(), None, "JIT {jit}");
        assert_eq!(machine.cpu.state.pc(), TARGET_NOP + 8, "JIT {jit}");
    }
}

#[test]
fn a_cached_block_after_an_indirect_branch_is_checked_too() {
    // The run loop takes a block that it translated before without a
    // lookup of its own. A first run enters the target without a branch,
    // which translates its block; then the branch finds it cached, and
    // the check still holds.
    for jit in [false, true] {
        let code = branch(9, false);
        for (target, expected) in [
            (vec![asm::NOP, HVC], Some(Exception::BranchTarget(3))),
            (vec![BTI_J, asm::NOP, HVC], None),
        ] {
            let mut machine = Machine::new(&V8_5_BTI, &code, true, &target, true, jit);
            for run in 0..3 {
                machine.cpu.state.set_pc(TARGET);
                let stop = machine.cpu.run(1000);
                assert!(matches!(stop, Stop::Hypercall { .. }), "{stop:?}");
                let taken = machine.run().map(|(exception, ..)| exception);
                assert_eq!(taken, expected, "run {run}, JIT {jit}");
                assert_eq!(machine.cpu.state.btype, 0, "run {run}, JIT {jit}");
            }
        }
    }
}

/// `vmlab-v8.5` with both fields, BTI and pointer authentication: no
/// machine has it, but a branch of pointer authentication on a CPU with
/// both checks its target first and then sets PSTATE.BTYPE, as `BR` and
/// `BLR` do (cards Y13 and Y14).
static V8_5_PAUTH_BTI: CpuModel = CpuModel {
    name: "vmlab-v8.5-pauth-bti",
    resets: &[
        ("ID_AA64PFR0_EL1", 0x0001_0000_1011_0011),
        ("ID_AA64PFR1_EL1", 0x21),
        ("ID_AA64ISAR0_EL1", 0x0221_1001_1021_2120),
        ("ID_AA64ISAR1_EL1", 0x0111_0121_1052),
        ("ID_AA64MMFR1_EL1", 0x0021_1000),
        ("ID_AA64MMFR2_EL1", 0x1000_0011_0000_0010),
        ("ID_AA64MMFR0_EL1", 0x0f10_0022),
    ],
    ccsidr: V8_5_PAUTH.ccsidr,
    features: V8_5_PAUTH.features,
    extensions: V8_5_BTI.extensions,
    pac: V8_5_PAUTH.pac,
};

fn pacia(rd: u32, rn: u32) -> u32 {
    0xdac1_0000 | rn << 5 | rd
}
fn paciza(rd: u32) -> u32 {
    0xdac1_23e0 | rd
}
fn braa(rn: u32, rm: u32) -> u32 {
    0xd71f_0800 | rn << 5 | rm
}
fn blraa(rn: u32, rm: u32) -> u32 {
    0xd73f_0800 | rn << 5 | rm
}
fn braaz(rn: u32) -> u32 {
    0xd61f_081f | rn << 5
}
fn blraaz(rn: u32) -> u32 {
    0xd63f_081f | rn << 5
}

#[test]
fn a_branch_of_pointer_authentication_checks_its_target_and_then_sets_btype() {
    // EnIA in SCTLR_EL1: key A of the instructions checks.
    const EN_IA: u64 = 1 << 31;
    const OLD_X30: u64 = 0x1234;
    // The sign, the branch with the modifier X10 (signed) or X11 (another),
    // whether it links, and the BTYPE that it sets from a guarded page.
    let kinds: [(&str, u32, u32, bool, u8); 5] = [
        ("braa x9", pacia(9, 10), braa(9, 10), false, 3),
        ("blraa x9", pacia(9, 10), blraa(9, 10), true, 2),
        ("braaz x16", paciza(16), braaz(16), false, 1),
        ("blraaz x9", paciza(9), blraaz(9), true, 2),
        ("braa x17", pacia(17, 10), braa(17, 10), false, 1),
    ];
    let mut cases = 0;
    for jit in [false, true] {
        for (name, sign, branch, link, btype) in kinds {
            let rn = branch >> 5 & 31;
            for (landing, takes_it) in [
                (asm::NOP, false),
                (BTI_C, btype != 3),
                (BTI_J, btype != 2),
                (PACIASP, true),
            ] {
                let mut machine = Machine::new(
                    &V8_5_PAUTH_BTI,
                    &[sign, branch, HVC],
                    true,
                    &[landing, HVC],
                    true,
                    jit,
                );
                machine.cpu.state.system.regs[reg::SCTLR_EL1] |= EN_IA;
                for n in [9, 16, 17] {
                    machine.cpu.state.set_x(n, TARGET);
                }
                machine.cpu.state.set_x(10, 7);
                machine.cpu.state.set_x(30, OLD_X30);
                let case = format!("{name} to {landing:08x}, JIT {jit}");
                let taken = machine.run();
                if takes_it {
                    assert_eq!(taken, None, "{case}");
                    assert_eq!(machine.cpu.state.pc(), TARGET + 8, "{case}");
                } else {
                    let (exception, esr, elr, spsr) = taken.expect(&case);
                    assert_eq!(exception, Exception::BranchTarget(btype), "{case}");
                    assert_eq!(esr, BRANCH_TARGET | u64::from(btype), "{case}");
                    assert_eq!((elr, spsr >> 10 & 3), (TARGET, u64::from(btype)), "{case}");
                }
                let x30 = machine.cpu.state.x(30);
                if link {
                    assert_eq!(x30 & 0xffff_ffff, CODE + 8, "{case}");
                } else if landing != PACIASP || !takes_it {
                    assert_eq!(x30, OLD_X30, "{case}");
                }
                // The register of the target keeps its code.
                assert_ne!(machine.cpu.state.x(rn as usize), TARGET, "{case}");
                cases += 1;
            }
            // A target signed with another modifier fails its check at the
            // branch, before BTYPE: class 0x1C (FPACCOMBINE), BTYPE 0 in
            // SPSR_EL1, and X30 as it was.
            let (sign, wrong) = match branch & 31 {
                10 => (sign, branch + 1),
                _ => (pacia(rn, 10), branch),
            };
            let mut machine = Machine::new(
                &V8_5_PAUTH_BTI,
                &[sign, wrong, HVC],
                true,
                &[BTI_JC, HVC],
                true,
                jit,
            );
            machine.cpu.state.system.regs[reg::SCTLR_EL1] |= EN_IA;
            for n in [9, 16, 17] {
                machine.cpu.state.set_x(n, TARGET);
            }
            machine.cpu.state.set_x(10, 7);
            machine.cpu.state.set_x(11, 8);
            machine.cpu.state.set_x(30, OLD_X30);
            let case = format!("{name} with a wrong code, JIT {jit}");
            let (exception, esr, elr, spsr) = machine.run().expect(&case);
            assert_eq!(exception, Exception::PointerAuth(0), "{case}");
            assert_eq!(esr, 0x1c << 26 | 1 << 25, "{case}");
            assert_eq!((elr, spsr >> 10 & 3), (CODE + 4, 0), "{case}");
            assert_eq!(machine.cpu.state.x(30), OLD_X30, "{case}");
            assert_eq!(machine.cpu.state.btype, 0, "{case}");
        }
    }
    assert_eq!(cases, 2 * 5 * 4);
}
