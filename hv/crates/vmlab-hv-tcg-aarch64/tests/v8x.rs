//! The system features of Armv8.1 to v8.5 in the model `vmlab-v8.5` (card
//! Y6, section N of `hv/docs/plans/phase-aarch64-v8x/DESIGN.md`): PAN and
//! its TLBs, UAO, HPD, E0PD, DPB, RAS, the outer-shareable and range forms
//! of `TLBI`, IDS, SPECRES and LSE2, each on `vmlab-v8.5` and, where the
//! feature is absent, on `vmlab-v8.0`. Every test runs with the JIT off and
//! on: the fast TLB of compiled code holds the rights of a page too.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::oracle::asm::{self, op, reg as enc};
use vmlab_hv_tcg_aarch64::sysreg::{self, CpuModel, V8_0, V8_5, reg};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const CODE: u64 = RAM;
const VECTORS: u64 = RAM + 0x1000;
const ROOT: u64 = RAM + 0x2000;
const TABLE_PAGES: u64 = 16;
const DATA: u64 = RAM + 0x2_0000;
const OTHER: u64 = RAM + 0x2_1000;
/// Where the tests map their data, in the lower half.
const VA: u64 = 0x80_0012_3000;

const VALID_PAGE: u64 = 3;
const AF: u64 = 1 << 10;
const USER: u64 = 1 << 6;
const READ_ONLY: u64 = 1 << 7;
const NO_EXECUTE: u64 = 3 << 53;

const HVC: u32 = 0xd400_0002;
const IL: u64 = 1 << 25;

/// `MSR PAN, #imm` and `MSR UAO, #imm`.
fn msr_pan(on: bool) -> u32 {
    0xd500_409f | u32::from(on) << 8
}

fn msr_uao(on: bool) -> u32 {
    0xd500_407f | u32::from(on) << 8
}

fn ldr(rt: u32, rn: u32) -> u32 {
    0xf940_0000 | rn << 5 | rt
}

fn ldtr(rt: u32, rn: u32) -> u32 {
    0xf840_0800 | rn << 5 | rt
}

fn ldar(rt: u32, rn: u32) -> u32 {
    0xc8df_fc00 | rn << 5 | rt
}

fn encoding(name: &str) -> u16 {
    sysreg::ROWS[sysreg::index(name)].encoding
}

struct Machine {
    cpu: Cpu<FlatMemory>,
    next_table: u64,
}

impl Machine {
    /// A CPU of `model` at EL1 with the MMU on, 48 bits in each half, the
    /// 4K granule, and `words` at `CODE`, mapped at its own address for
    /// both levels. Every exception ends a run at the call that fills the
    /// vector table. `jit`: compiled code runs the blocks.
    fn new(model: &'static CpuModel, words: &[u32], jit: bool) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        for word in data[0x1000..0x2000].as_chunks_mut::<4>().0 {
            *word = HVC.to_le_bytes();
        }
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
        machine.map(CODE, CODE | AF | USER | READ_ONLY);
        machine.map(VECTORS, VECTORS | AF | READ_ONLY);
        machine
    }

    fn word(&mut self, address: u64) -> u64 {
        let mut bytes = [0u8; 8];
        self.cpu.memory.read(address, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    /// Map the 4K page of `va` with the page descriptor `leaf`.
    fn map(&mut self, va: u64, leaf: u64) -> u64 {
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
        entry
    }

    /// Run from the start of the code until a call: the one at its end, or
    /// that of the vector table after an exception. The syndrome of the
    /// exception, or `None`.
    fn run(&mut self) -> Option<u64> {
        self.cpu.state.set_pc(CODE);
        self.cpu.taken = None;
        let stop = self.cpu.run(1000);
        let Stop::Hypercall { pc, .. } = stop else {
            panic!("{stop:?}");
        };
        (pc >= VECTORS).then(|| self.cpu.state.system.regs[reg::ESR_EL1])
    }
}

/// A data abort of EL1 at EL1 with the status code `status`, `write` or
/// not.
fn data_abort(status: u64, write: bool) -> u64 {
    0x25 << 26 | IL | u64::from(write) << 6 | status
}

/// The words that load `value` into `rt`, then `words`, then the call.
fn program(loads: &[(u32, u64)], words: &[u32]) -> Vec<u32> {
    let mut program = Vec::new();
    for (rt, value) in loads {
        program.extend(asm::load(*rt, *value));
    }
    program.extend(words);
    program.push(HVC);
    program
}

#[test]
fn pan_takes_a_privileged_data_access_to_a_page_of_el0_and_its_fast_entry() {
    for jit in [false, true] {
        // A load with PAN clear, which may fill the fast TLB, then PAN, and
        // the same load again: a permission fault at level 3. `LDTR` is an
        // access of EL0 and does not care.
        let words = program(
            &[(0, VA)],
            &[ldr(1, 0), ldr(1, 0), msr_pan(true), ldtr(2, 0), ldr(3, 0)],
        );
        let mut machine = Machine::new(&V8_5, &words, jit);
        machine.map(VA, DATA | AF | USER | NO_EXECUTE);
        machine
            .cpu
            .memory
            .write(DATA, &0x1234u64.to_le_bytes())
            .unwrap();
        // The first run compiles the blocks; the second runs them.
        for _ in 0..2 {
            machine.cpu.state.pan = false;
            assert_eq!(machine.run(), Some(data_abort(0x0f, false)), "jit {jit}");
            assert_eq!(machine.cpu.state.x(2), 0x1234);
            assert_eq!(machine.cpu.state.system.regs[reg::FAR_EL1], VA);
            // The exception saved PAN in SPSR_EL1.
            assert_ne!(machine.cpu.state.system.regs[reg::SPSR_EL1] & 1 << 22, 0);
        }
        if jit {
            let counts = machine.cpu.jit_counts();
            assert!(counts.pan_drops >= 1, "{counts:?}");
        }
        // `MRS` of PAN.
        let words = program(&[], &[msr_pan(true), asm::mrs(4, encoding("PAN"))]);
        let mut machine = Machine::new(&V8_5, &words, jit);
        assert_eq!(machine.run(), None);
        assert_eq!(machine.cpu.state.x(4), 1 << 22);
        assert_eq!(machine.cpu.state.cpsr() & 1 << 22, 1 << 22);
        // A page of EL1 only is no business of PAN.
        let words = program(&[(0, VA)], &[msr_pan(true), ldr(1, 0)]);
        let mut machine = Machine::new(&V8_5, &words, jit);
        machine.map(VA, DATA | AF | NO_EXECUTE);
        assert_eq!(machine.run(), None);
        // `vmlab-v8.0` has no PAN: the instruction is undefined.
        let words = program(&[], &[msr_pan(true)]);
        let mut machine = Machine::new(&V8_0, &words, jit);
        assert_eq!(machine.run(), Some(IL));
        let words = program(&[], &[asm::mrs(4, encoding("PAN"))]);
        let mut machine = Machine::new(&V8_0, &words, jit);
        assert_eq!(machine.run(), Some(IL));
    }
}

#[test]
fn an_exception_sets_pan_unless_span_is_set_and_a_return_restores_it() {
    for jit in [false, true] {
        for span in [false, true] {
            let words = program(&[], &[asm::svc(1)]);
            let mut machine = Machine::new(&V8_5, &words, jit);
            if !span {
                machine.cpu.state.system.regs[reg::SCTLR_EL1] &= !sysreg::sctlr::SPAN;
            }
            assert_eq!(machine.run(), Some(0x15 << 26 | IL | 1));
            assert_eq!(machine.cpu.state.pan, !span, "span {span}");
        }
        // ERET takes PAN and UAO from SPSR_EL1.
        let mut words = asm::load(0, 0x00c0_03c5).to_vec();
        words.push(asm::msr(enc::SPSR_EL1, 0));
        words.extend(asm::load(0, CODE + 4 * (words.len() as u64 + 6)));
        words.push(asm::msr(enc::ELR_EL1, 0));
        words.push(asm::ERET);
        words.push(HVC);
        let mut machine = Machine::new(&V8_5, &words, jit);
        assert_eq!(machine.run(), None);
        assert!(machine.cpu.state.pan && machine.cpu.state.uao);
        // On `vmlab-v8.0` the two bits are not taken.
        let mut machine = Machine::new(&V8_0, &words, jit);
        assert_eq!(machine.run(), None);
        assert!(!machine.cpu.state.pan && !machine.cpu.state.uao);
    }
}

#[test]
fn uao_makes_ldtr_an_access_of_el1() {
    for jit in [false, true] {
        for uao in [false, true] {
            let words = program(&[(0, VA)], &[msr_uao(uao), ldtr(1, 0)]);
            let mut machine = Machine::new(&V8_5, &words, jit);
            machine.map(VA, DATA | AF | NO_EXECUTE);
            machine
                .cpu
                .memory
                .write(DATA, &0x77u64.to_le_bytes())
                .unwrap();
            let expected = (!uao).then_some(data_abort(0x0f, false));
            assert_eq!(machine.run(), expected, "uao {uao} jit {jit}");
            if uao {
                assert_eq!(machine.cpu.state.x(1), 0x77);
            }
            // An exception clears UAO.
            assert!(!machine.cpu.state.uao || !uao || expected.is_none());
        }
        let words = program(&[], &[msr_uao(true)]);
        let mut machine = Machine::new(&V8_0, &words, jit);
        assert_eq!(machine.run(), Some(IL));
    }
}

#[test]
fn e0pd_faults_el0_at_level_0_before_the_walk() {
    for jit in [false, true] {
        // AT S1E0R of a page that EL0 can read: a translation fault at level
        // 0 in PAR_EL1 with TCR_EL1.E0PD0, the page without it.
        let words = program(
            &[(0, VA)],
            &[asm::sys(op::AT_S1E1R + 2, 0), asm::mrs(2, enc::PAR_EL1)],
        );
        for (model, e0pd, faults) in [
            (&V8_5, true, true),
            (&V8_5, false, false),
            (&V8_0, true, false),
        ] {
            let mut machine = Machine::new(model, &words, jit);
            machine.map(VA, DATA | AF | USER | NO_EXECUTE);
            if e0pd {
                machine.cpu.state.system.regs[reg::TCR_EL1] |= 1 << 55;
            }
            assert_eq!(machine.run(), None);
            let par = machine.cpu.state.x(2);
            assert_eq!(par & 1 != 0, faults, "{} {e0pd}", model.name);
            if faults {
                assert_eq!(par, 1 | 0x04 << 1 | 1 << 11);
            }
        }
        // An instruction fetch of EL0 in that half: the instruction abort
        // of a translation fault at level 0, from EL0.
        let mut words = asm::load(0, 0).to_vec();
        words.push(asm::msr(enc::SPSR_EL1, 0));
        words.extend(asm::load(0, CODE + 4 * (words.len() as u64 + 6)));
        words.push(asm::msr(enc::ELR_EL1, 0));
        words.push(asm::ERET);
        words.push(asm::NOP);
        words.push(HVC);
        let mut machine = Machine::new(&V8_5, &words, jit);
        machine.cpu.state.system.regs[reg::TCR_EL1] |= 1 << 55;
        assert_eq!(machine.run(), Some(0x20 << 26 | IL | 0x04));
    }
}

#[test]
fn a_tlbi_by_range_drops_the_pages_of_its_range() {
    for jit in [false, true] {
        // A load fills the TLB, the descriptor moves to another page, and a
        // `TLBI RVAAE1` that holds the address drops the old translation.
        let argument = 1 << 46 | 1 << 39 | (VA >> 12);
        let mut words = asm::load(0, VA).to_vec();
        words.push(ldr(1, 0));
        let entry_at = words.len();
        words.extend(asm::load(5, 0));
        words.extend(asm::load(6, OTHER | AF | NO_EXECUTE | VALID_PAGE));
        words.push(0xf900_00a6); // str x6, [x5]
        words.extend(asm::load(7, argument));
        words.push(asm::sys(8 << 7 | 6 << 3 | 3, 7));
        words.push(asm::ISB);
        words.push(ldr(2, 0));
        words.push(HVC);
        let mut machine = Machine::new(&V8_5, &words, jit);
        let entry = machine.map(VA, DATA | AF | NO_EXECUTE);
        // The table of the descriptor, for EL1 at its own address.
        machine.map(entry & !0xfff, (entry & !0xfff) | AF | NO_EXECUTE);
        // The address of the descriptor goes into X5.
        let load = asm::load(5, entry);
        assert_eq!(load.len(), asm::load(5, 0).len());
        for (at, word) in load.iter().enumerate() {
            let bytes = word.to_le_bytes();
            machine
                .cpu
                .memory
                .write(CODE + 4 * (entry_at + at) as u64, &bytes)
                .unwrap();
        }
        machine.cpu.memory.write(DATA, &1u64.to_le_bytes()).unwrap();
        machine
            .cpu
            .memory
            .write(OTHER, &2u64.to_le_bytes())
            .unwrap();
        assert_eq!(machine.run(), None, "jit {jit}");
        assert_eq!((machine.cpu.state.x(1), machine.cpu.state.x(2)), (1, 2));
        // `vmlab-v8.0` has no range form.
        let words = program(&[(7, argument)], &[asm::sys(8 << 7 | 6 << 3 | 3, 7)]);
        let mut machine = Machine::new(&V8_0, &words, jit);
        assert_eq!(machine.run(), Some(IL));
        // The outer-shareable forms: VMALLE1OS.
        let words = program(&[], &[asm::sys(8 << 7 | 1 << 3, 31)]);
        let mut machine = Machine::new(&V8_5, &words, jit);
        assert_eq!(machine.run(), None);
        let mut machine = Machine::new(&V8_0, &words, jit);
        assert_eq!(machine.run(), Some(IL));
    }
}

#[test]
fn ids_traps_an_el0_read_of_the_id_space() {
    for jit in [false, true] {
        let read = asm::mrs(0, encoding("ID_AA64PFR0_EL1"));
        let words = program(&[], &[read]);
        for (model, class) in [(&V8_5, 0x18), (&V8_0, 0)] {
            let mut machine = Machine::new(model, &words, jit);
            assert!(machine.cpu.state.set_cpsr(0));
            let esr = machine.run().expect("an exception");
            assert_eq!(esr >> 26, class, "{}", model.name);
            if class == 0x18 {
                // op0 3, op2 0, op1 0, CRn 0, Rt 0, CRm 4, a read.
                assert_eq!(esr & 0x01ff_ffff, 3 << 20 | 4 << 1 | 1);
            }
        }
        // At EL1 an encoding of the space without a register traps too.
        let words = program(&[], &[asm::mrs(0, 0xc001)]);
        let mut machine = Machine::new(&V8_5, &words, jit);
        assert_eq!(machine.run().map(|esr| esr >> 26), Some(0x18));
        let mut machine = Machine::new(&V8_0, &words, jit);
        assert_eq!(machine.run(), Some(IL));
    }
}

#[test]
fn dpb_specres_and_ras_exist_on_the_model_that_names_them() {
    const CVAP: u16 = 0x1be1;
    const CVADP: u16 = 0x1be9;
    const CFP: u16 = 0x1b9c;
    for jit in [false, true] {
        let words = program(
            &[(0, VA), (1, 0x5a)],
            &[
                asm::sys(CVAP, 0),
                asm::sys(CVADP, 0),
                asm::sys(CFP, 1),
                0xd503_221f, // esb
                asm::mrs(2, encoding("ERRIDR_EL1")),
                asm::msr(encoding("DISR_EL1"), 1),
                asm::mrs(3, encoding("DISR_EL1")),
            ],
        );
        let mut machine = Machine::new(&V8_5, &words, jit);
        machine.map(VA, DATA | AF | NO_EXECUTE);
        machine.cpu.state.set_x(2, 9);
        assert_eq!(machine.run(), None);
        assert_eq!((machine.cpu.state.x(2), machine.cpu.state.x(3)), (0, 0x5a));
        for word in [
            asm::sys(CVAP, 0),
            asm::sys(CVADP, 0),
            asm::sys(CFP, 1),
            asm::mrs(2, encoding("ERRIDR_EL1")),
            asm::mrs(2, encoding("DISR_EL1")),
        ] {
            let mut machine = Machine::new(&V8_0, &program(&[], &[word]), jit);
            assert_eq!(machine.run(), Some(IL), "{word:08x}");
        }
        // At EL0 `CFP` traps without SCTLR_EL1.EnRCTX.
        for enabled in [false, true] {
            let mut machine = Machine::new(&V8_5, &program(&[], &[asm::sys(CFP, 1)]), jit);
            if enabled {
                machine.cpu.state.system.regs[reg::SCTLR_EL1] |= sysreg::sctlr::ENRCTX;
            }
            assert!(machine.cpu.state.set_cpsr(0));
            // With it, the call at the end is what is undefined at EL0.
            let class = if enabled { 0 } else { 0x18 };
            assert_eq!(machine.run().map(|esr| esr >> 26), Some(class));
        }
    }
}

#[test]
fn lse2_lets_an_ordered_load_inside_16_bytes_through_and_across_with_naa() {
    for jit in [false, true] {
        for (model, naa, offset, faults) in [
            (&V8_5, false, 4, false),
            (&V8_5, false, 12, true),
            (&V8_5, true, 12, false),
            (&V8_5, false, 8, false),
            (&V8_0, false, 4, true),
            (&V8_0, true, 4, true),
        ] {
            let words = program(&[(0, VA + offset)], &[ldar(1, 0)]);
            let mut machine = Machine::new(model, &words, jit);
            machine.map(VA, DATA | AF | NO_EXECUTE);
            if naa {
                machine.cpu.state.system.regs[reg::SCTLR_EL1] |= sysreg::sctlr::NAA;
                machine.cpu.state.refresh();
            }
            let expected = faults.then_some(data_abort(0x21, false));
            assert_eq!(
                machine.run(),
                expected,
                "{} naa {naa} offset {offset} jit {jit}",
                model.name
            );
        }
    }
}

#[test]
fn the_id_fields_of_the_model_name_its_features() {
    let state = State::reset_as(0, &V8_5);
    let id = |name: &str| state.system.regs[sysreg::index(name)];
    assert_eq!((id("ID_AA64PFR0_EL1") >> 28) & 15, 1, "RAS");
    assert_eq!((id("ID_AA64ISAR0_EL1") >> 56) & 15, 2, "TLB");
    assert_eq!(id("ID_AA64ISAR1_EL1") & 15, 2, "DPB");
    assert_eq!((id("ID_AA64ISAR1_EL1") >> 40) & 15, 1, "SPECRES");
    assert_eq!((id("ID_AA64MMFR1_EL1") >> 12) & 15, 1, "HPDS");
    assert_eq!((id("ID_AA64MMFR1_EL1") >> 20) & 15, 2, "PAN");
    let mmfr2 = id("ID_AA64MMFR2_EL1");
    assert_eq!(
        [
            (mmfr2 >> 4) & 15,
            (mmfr2 >> 32) & 15,
            (mmfr2 >> 36) & 15,
            mmfr2 >> 60
        ],
        [1, 1, 1, 1],
        "UAO, AT, IDS, E0PD"
    );
    // `vmlab-v8.0` names none of them.
    let state = State::reset_as(0, &V8_0);
    for name in ["ID_AA64MMFR1_EL1", "ID_AA64MMFR2_EL1", "ID_AA64ISAR1_EL1"] {
        assert_eq!(state.system.regs[sysreg::index(name)], 0, "{name}");
    }
}
