//! Pointer authentication in the model `vmlab-v8.5-pauth` (card Y13, I16 of
//! `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`): the PAC instructions of
//! each format class and of the hint space sign, check, strip, branch and
//! load, a failed check takes the exception of class 0x1C (FPAC,
//! FPACCOMBINE), and on `vmlab-v8.5` the hints stay NOPs and the other
//! records are undefined. Every test runs with the JIT off and on. The
//! codes themselves are the lockstep's (group `pauth`).

use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_aarch64::helpers::pauth::{self, Key, Operation};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::sysreg::{self, CpuModel, V8_5, V8_5_PAUTH, reg};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const CODE: u64 = RAM;
const VECTORS: u64 = RAM + 0x1000;
const TARGET: u64 = RAM + 0x3000;
const DATA: u64 = RAM + 0x4000;
const HVC: u32 = 0xd400_0002;
const IL: u64 = 1 << 25;
/// EnIA, EnIB, EnDA and EnDB.
const ENABLES: u64 = 1 << 31 | 1 << 30 | 1 << 27 | 1 << 13;

fn pacia(rd: u32, rn: u32) -> u32 {
    0xdac1_0000 | rn << 5 | rd
}
fn autia(rd: u32, rn: u32) -> u32 {
    0xdac1_1000 | rn << 5 | rd
}
fn pacdza(rd: u32) -> u32 {
    0xdac1_2be0 | rd
}
fn xpaci(rd: u32) -> u32 {
    0xdac1_43e0 | rd
}
fn pacga(rd: u32, rn: u32, rm: u32) -> u32 {
    0x9ac0_3000 | rm << 16 | rn << 5 | rd
}
fn braa(rn: u32, rm: u32) -> u32 {
    0xd71f_0800 | rn << 5 | rm
}
fn ldraa(rt: u32, rn: u32, offset: i32) -> u32 {
    let units = (offset / 8) as u32;
    0xf820_0400 | ((units >> 9) & 1) << 22 | (units & 0x1ff) << 12 | rn << 5 | rt
}
const PACIASP: u32 = 0xd503_233f;
const AUTIASP: u32 = 0xd503_23bf;
const RETAA: u32 = 0xd65f_0bff;
const ERETAA: u32 = 0xd69f_0bff;

struct Machine {
    cpu: Cpu<FlatMemory>,
}

impl Machine {
    /// A CPU of `model` at EL1 with the MMU off, 48 bits in each half, the
    /// keys set and enabled, and `words` at `CODE`. The vector table and
    /// `TARGET` hold `HVC`, which ends a run.
    fn new(model: &'static CpuModel, words: &[u32], jit: bool) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        for at in (0x1000..0x2000).chain(0x3000..0x3010) {
            if at % 4 == 0 {
                data[at..at + 4].copy_from_slice(&HVC.to_le_bytes());
            }
        }
        data[0x4000..0x4008].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        let mut state = State::reset_as(CODE, model);
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL1] = VECTORS;
        regs[reg::TCR_EL1] = 16 | 16 << 16;
        if model.pac.is_some() {
            regs[reg::SCTLR_EL1] |= ENABLES;
            for (n, name) in [
                "APIAKeyLo_EL1",
                "APIAKeyHi_EL1",
                "APIBKeyLo_EL1",
                "APIBKeyHi_EL1",
                "APDAKeyLo_EL1",
                "APDAKeyHi_EL1",
                "APDBKeyLo_EL1",
                "APDBKeyHi_EL1",
                "APGAKeyLo_EL1",
                "APGAKeyHi_EL1",
            ]
            .iter()
            .enumerate()
            {
                regs[sysreg::index(name)] = 0x0123_4567_89ab_cdefu64.rotate_left(7 * n as u32);
            }
        }
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
        if jit {
            cpu.set_jit(true).expect("the JIT starts");
        }
        Self { cpu }
    }

    /// Run to the `HVC` that ends it: the address of the `HVC`.
    fn run(&mut self) -> u64 {
        let stop = self.cpu.run(1000);
        let Stop::Hypercall { pc, .. } = stop else {
            panic!("{stop:?}");
        };
        pc
    }

    fn x(&self, n: usize) -> u64 {
        self.cpu.state.x(n)
    }

    fn esr(&self) -> u64 {
        self.cpu.state.system.regs[reg::ESR_EL1]
    }
}

/// The value of `operation` with `key` on the state of `machine`.
fn expected(machine: &Machine, operation: Operation, key: Key, pointer: u64, modifier: u64) -> u64 {
    pauth::run(&machine.cpu.state, operation, key, pointer, modifier).0
}

#[test]
fn a_pointer_signs_checks_and_strips() {
    for jit in [false, true] {
        let pointer = TARGET;
        let mut m = Machine::new(
            &V8_5_PAUTH,
            &[
                pacia(0, 1),
                0xaa00_03e2, // mov x2, x0
                autia(2, 1),
                0xaa00_03e3, // mov x3, x0
                xpaci(3),
                pacga(4, 5, 1),
                HVC,
            ],
            jit,
        );
        m.cpu.state.set_x(0, pointer);
        m.cpu.state.set_x(1, 0x77);
        m.cpu.state.set_x(5, 0xdead_beef);
        assert_eq!(m.run(), CODE + 24, "jit {jit}");
        let signed = expected(&m, Operation::Add, Key::Ia, pointer, 0x77);
        assert_ne!(signed, pointer);
        assert_eq!(signed & 0xffff_ffff_ffff, pointer);
        assert_eq!(m.x(0), signed, "jit {jit}");
        assert_eq!(m.x(2), pointer, "jit {jit}");
        assert_eq!(m.x(3), pointer, "jit {jit}");
        let generic = expected(&m, Operation::Generic, Key::Ga, 0xdead_beef, 0x77);
        assert_eq!(m.x(4), generic);
        assert_eq!(generic & 0xffff_ffff, 0);
    }
}

#[test]
fn a_failed_check_takes_the_exception_of_fpac() {
    for jit in [false, true] {
        let mut m = Machine::new(
            &V8_5_PAUTH,
            &[pacia(0, 1), 0x9100_0421, autia(0, 1), HVC],
            jit,
        );
        m.cpu.state.set_x(0, TARGET);
        m.cpu.state.set_x(1, 5);
        // add x1, x1, #1 changed the modifier.
        assert!(m.run() >= VECTORS, "jit {jit}");
        assert_eq!(m.esr(), 0x1c << 26 | IL, "jit {jit}");
        assert_eq!(m.cpu.state.system.regs[reg::ELR_EL1], CODE + 8);
        // The register keeps the signed pointer: the check wrote nothing.
        assert_eq!(
            m.x(0),
            expected(&m, Operation::Add, Key::Ia, TARGET, 5),
            "jit {jit}"
        );
    }
}

#[test]
fn a_branch_and_a_return_go_to_a_signed_target_and_fault_on_another() {
    for jit in [false, true] {
        // BRAA to a target signed with the same modifier.
        let mut m = Machine::new(&V8_5_PAUTH, &[pacia(0, 1), braa(0, 1), HVC], jit);
        m.cpu.state.set_x(0, TARGET);
        m.cpu.state.set_x(1, 9);
        assert_eq!(m.run(), TARGET, "jit {jit}");
        // RETAA with the hint PACIASP: X30 with SP.
        let mut m = Machine::new(&V8_5_PAUTH, &[PACIASP, RETAA, HVC], jit);
        m.cpu.state.set_x(30, TARGET);
        m.cpu.state.set_sp(DATA + 0x100);
        assert_eq!(m.run(), TARGET, "jit {jit}");
        // AUTIASP after a change of SP fails; RETAA after one too.
        for second in [AUTIASP, RETAA] {
            let mut m = Machine::new(&V8_5_PAUTH, &[PACIASP, 0x9100_43ff, second, HVC], jit);
            m.cpu.state.set_x(30, TARGET);
            m.cpu.state.set_sp(DATA + 0x100);
            assert!(m.run() >= VECTORS, "jit {jit}");
            // ISS 0: an instruction key, key A.
            assert_eq!(m.esr(), 0x1c << 26 | IL, "jit {jit}");
            assert_eq!(m.cpu.state.system.regs[reg::ELR_EL1], CODE + 8);
        }
    }
}

#[test]
fn a_load_authenticates_its_base_and_writes_it_back() {
    for jit in [false, true] {
        let mut m = Machine::new(
            &V8_5_PAUTH,
            // MSR PAN, #1 first: with the MMU off PAN takes nothing away.
            &[
                0xd500_419f,
                pacdza(0),
                ldraa(1, 0, 16),
                0xf860_0c02 | (0x1ff << 12),
                HVC,
            ],
            jit,
        );
        // The base is 16 bytes below the data; the writeback form then
        // loads 8 bytes below its signed base and writes that address.
        m.cpu.state.set_x(0, DATA - 16);
        assert_eq!(m.run(), CODE + 16, "jit {jit}");
        assert!(m.cpu.state.pan);
        assert_eq!(m.x(1), 0x1122_3344_5566_7788, "jit {jit}");
        // LDRAA x2, [x0, #-8]!: the base without its code, less 8.
        assert_eq!(m.x(0), DATA - 24, "jit {jit}");
    }
}

#[test]
fn an_exception_return_checks_elr_with_sp() {
    for jit in [false, true] {
        let mut m = Machine::new(
            &V8_5_PAUTH,
            &[
                pacia(0, 31),
                0xd518_4020, // msr elr_el1, x0
                ERETAA,
                HVC,
            ],
            jit,
        );
        m.cpu.state.set_x(0, TARGET);
        m.cpu.state.set_sp(DATA);
        // Back to EL1 with SP_EL1.
        m.cpu.state.system.regs[reg::SPSR_EL1] = 0x3c5;
        assert_eq!(m.run(), TARGET, "jit {jit}");
    }
}

#[test]
fn without_the_field_the_hints_are_nops_and_the_rest_is_undefined() {
    for jit in [false, true] {
        let mut m = Machine::new(&V8_5, &[PACIASP, AUTIASP, HVC], jit);
        m.cpu.state.set_x(30, 0x1234);
        assert_eq!(m.run(), CODE + 8, "jit {jit}");
        assert_eq!(m.x(30), 0x1234);
        let mut m = Machine::new(&V8_5, &[pacia(0, 1), HVC], jit);
        assert!(m.run() >= VECTORS, "jit {jit}");
        assert_eq!(m.esr(), IL, "jit {jit}");
        // The keys are no registers of `vmlab-v8.5`.
        let system = sysreg::System::reset(&V8_5);
        assert!(!sysreg::APA.holds(&system));
        assert!(sysreg::APA.holds(&sysreg::System::reset(&V8_5_PAUTH)));
        assert!(sysreg::GPA.holds(&sysreg::System::reset(&V8_5_PAUTH)));
    }
}

#[test]
fn the_model_is_named_and_keeps_its_field_off_in_vmlab_v8_5() {
    assert_eq!(sysreg::model_named("vmlab-v8.5-pauth"), Some(&V8_5_PAUTH));
    assert_eq!(V8_5.pac, None);
    let isar1 = |model: &'static CpuModel| {
        sysreg::System::reset(model).regs[sysreg::index("ID_AA64ISAR1_EL1")]
    };
    // APA 5 and GPA 1 beside every other field of `vmlab-v8.5`.
    assert_eq!(isar1(&V8_5_PAUTH) & !(0xf << 4 | 0xf << 24), isar1(&V8_5));
    assert_eq!(isar1(&V8_5_PAUTH) >> 4 & 15, 5);
    assert_eq!(isar1(&V8_5_PAUTH) >> 24 & 15, 1);
}
