//! The matrix instructions of the Apple M1 in the core (card #2974,
//! `src/amx.rs`): the words through the loop at EL0 under a host at EL2,
//! with the JIT off and on. The words are assembled here, and what a test
//! expects follows from the rules in the module's text. The arithmetic has
//! its tests in the module.

use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_aarch64::amx::{self, ctl};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::sysreg::{self, APPLE_M1_FIRESTORM, V8_5_EL2, reg};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const VECTORS: u64 = RAM + 0x1000;
const ROOT: u64 = RAM + 0x4000;
/// Three pages of data, of which the second is read-only and the third has
/// no translation, and a page in the high half.
const DATA: u64 = RAM + 0x2_0000;
const READ_ONLY: u64 = DATA + 0x1000;
const NO_PAGE: u64 = DATA + 0x2000;

const SMC: u32 = 0xd400_0003;
const SET: u32 = 0x0020_1220;
const CLR: u32 = 0x0020_1221;
const HOST: u64 = sysreg::HCR_E2H | sysreg::HCR_TGE | sysreg::HCR_RW;
/// The vector of a synchronous exception from EL0.
const FROM_EL0: Option<u64> = Some(0x400);

/// The word of `operation` with the register `x`.
const fn word(operation: u32, x: u32) -> u32 {
    0x0020_1000 | operation << 5 | x
}

struct Machine(Cpu<FlatMemory>);

impl Machine {
    /// A CPU of the M1 at EL0 of a host at EL2, with AMX on, `words` at the
    /// start of the RAM, and the MMU on: the RAM is mapped to itself.
    fn new(words: &[u32], jit: bool) -> Self {
        let mut data = vec![0u8; 0x10_0000];
        data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
        for word in data[0x1000..0x1800].as_chunks_mut::<4>().0 {
            *word = SMC.to_le_bytes();
        }
        let mut put = |at: u64, value: u64| {
            let at = (at - RAM) as usize;
            data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        // Three levels of tables down to 4K pages.
        put(ROOT, (ROOT + 0x1000) | 3);
        put(ROOT + 0x1000 + 8, (ROOT + 0x2000) | 3);
        put(ROOT + 0x2000, (ROOT + 0x3000) | 3);
        for page in 0..0x100 {
            let at = RAM + page * 0x1000;
            // The access flag, inner shareable, and EL0 may use the page.
            let leaf = at | 1 << 10 | 3 << 8 | 1 << 6 | 3;
            let leaf = match at {
                VECTORS => leaf & !(1 << 6),
                READ_ONLY => leaf | 1 << 7,
                NO_PAGE => 0,
                _ => leaf,
            };
            put(ROOT + 0x3000 + page * 8, leaf);
        }
        let mut state = State::reset_at_el2(RAM, &APPLE_M1_FIRESTORM);
        let regs = &mut state.system.regs;
        regs[reg::VBAR_EL2] = VECTORS;
        regs[reg::HCR_EL2] = HOST;
        regs[reg::TTBR0_EL2] = ROOT;
        regs[reg::TCR_EL2] = 16 | 16 << 16 | 2 << 30 | 2 << 32;
        regs[reg::MAIR_EL2] = 0xff;
        regs[reg::SCTLR_EL2] |= sysreg::sctlr::M;
        state.amx.ctl[1] = ctl::EN | ctl::SET_ONCE;
        assert!(state.set_cpsr(0x3c0));
        state.refresh();
        let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
        cpu.set_jit(jit).expect("the JIT starts");
        Self(cpu)
    }

    fn set_x(&mut self, values: &[u64]) {
        for (at, value) in values.iter().enumerate() {
            self.0.state.set_x(at, *value);
        }
    }

    /// Run to the exception that ends it: its vector, its syndrome and its
    /// return address in words of the program.
    fn run(&mut self) -> (Option<u64>, u64, u64) {
        let Stop::Hypercall { pc, .. } = self.0.run(10_000) else {
            panic!("no end");
        };
        let regs = &self.0.state.system.regs;
        let at = (regs[reg::ELR_EL2] - RAM) / 4;
        (pc.checked_sub(VECTORS), regs[reg::ESR_EL2], at)
    }

    fn bytes(&mut self, at: u64, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        self.0.memory.read(at, &mut bytes).unwrap();
        bytes
    }

    fn write(&mut self, at: u64, bytes: &[u8]) {
        self.0.memory.write(at, bytes).unwrap();
    }
}

/// `SVC #0`, the end of a program at EL0.
const SVC: u32 = 0xd400_0001;
const DONE: u64 = 0x5600_0000;

#[test]
fn a_program_loads_multiplies_and_stores_with_both_engines() {
    for jit in [false, true] {
        // ldx X0 from x0, ldy Y0 from x0, fma32 of the matrix, stz of the
        // rows 0 and 1 to x2, and CLR.
        let words = [
            SET,
            word(0, 0),
            word(1, 0),
            word(12, 1),
            word(5, 2),
            CLR,
            SVC,
        ];
        let mut machine = Machine::new(&words, jit);
        let row: Vec<u8> = (1u8..=16)
            .flat_map(|n| f32::from(n).to_le_bytes())
            .collect();
        machine.write(DATA + 4, &row);
        machine.set_x(&[DATA + 4, 0, (DATA + 0x80) | 1 << 62]);
        assert_eq!(machine.run(), (FROM_EL0, DONE, 7), "jit {jit}");
        // Row 0 of Z is 1.0 times X. Row 1 was not written.
        assert_eq!(machine.bytes(DATA + 0x80, 64), row);
        assert_eq!(machine.bytes(DATA + 0xc0, 64), [0; 64]);
        assert!(machine.0.state.amx.file.is_none());
        assert!(machine.0.unknown.is_empty());
    }
}

#[test]
fn what_the_state_does_not_allow_takes_class_3f() {
    let on = ctl::EN | ctl::SET_ONCE;
    for (control, words, iss, at) in [
        (0x100, &[SET][..], 3, 0),
        (0x100, &[word(12, 31)], 3, 0),
        (on, &[word(12, 31)], 4, 0),
        (on, &[word(0, 31)], 4, 0),
        (on, &[CLR], 2, 0),
        (on, &[SET, CLR, SET, SET], 2, 3),
        (on, &[SET, CLR, CLR], 2, 2),
    ] {
        for jit in [false, true] {
            let mut machine = Machine::new(words, jit);
            machine.0.state.amx.ctl[1] = control;
            assert_eq!(machine.run(), (FROM_EL0, 0xfe00_0000 | iss, at));
        }
    }
}

#[test]
fn a_form_without_a_description_is_undefined_and_counted_by_its_name() {
    for (bad, name) in [
        (
            0x0020_1222,
            "undefined matrix instruction (AMX operation 17, immediate 2)",
        ),
        (
            word(23, 0),
            "undefined matrix instruction (AMX operation 23)",
        ),
        (
            word(31, 5),
            "undefined matrix instruction (AMX operation 31)",
        ),
    ] {
        // With AMX off and before SET it is undefined too.
        for (control, before) in [(ctl::EN, &[SET][..]), (ctl::EN, &[]), (0, &[])] {
            let words = [before, &[bad]].concat();
            let mut machine = Machine::new(&words, false);
            machine.0.state.amx.ctl[1] = control;
            let end = machine.run();
            assert_eq!(end, (FROM_EL0, 0x0200_0000, before.len() as u64));
            let names: Vec<String> = machine.0.unknown.iter().map(ToString::to_string).collect();
            assert_eq!(names, [name]);
        }
    }
    // Another CPU model has none of it, and names the word.
    let mut machine = Machine::new(&[SET], false);
    let mut state = State::reset_at_el2(RAM, &V8_5_EL2);
    state.system.regs[reg::VBAR_EL2] = VECTORS;
    state.system.regs[reg::HCR_EL2] = HOST;
    state.refresh();
    machine.0.replace_state(state);
    assert_eq!(machine.run(), (Some(0x200), 0x0200_0000, 0));
    let names: Vec<String> = machine.0.unknown.iter().map(ToString::to_string).collect();
    assert_eq!(names, ["undefined instruction 00201220"]);
}

/// The abort of a load is class 0x24, of a store with WnR (bit 6) too. A
/// translation fault at level 3 is 0x07, a permission fault there 0x0f.
#[test]
fn a_fault_in_the_middle_of_a_transfer_changes_nothing_and_it_can_run_again() {
    for jit in [false, true] {
        // ldx from 16 bytes before the page without a translation: FAR is
        // the first byte of that page.
        let mut machine = Machine::new(&[SET, word(0, 0), SVC], jit);
        machine.set_x(&[NO_PAGE - 16]);
        assert_eq!(machine.run(), (FROM_EL0, 0x9200_0007, 1));
        assert_eq!(machine.0.state.system.regs[reg::FAR_EL2], NO_PAGE);
        let file = machine.0.state.amx.file.as_ref().expect("still set");
        assert_eq!(file.x, [0; 512], "no part of the load is in X0");
        // stx from a page that takes the store into one that does not: the
        // first 48 bytes are not written.
        let mut machine = Machine::new(&[SET, word(0, 0), word(2, 1), SVC], jit);
        machine.write(DATA, &[0x55; 64]);
        machine.write(READ_ONLY - 48, &[0x11; 64]);
        machine.set_x(&[DATA, READ_ONLY - 48]);
        assert_eq!(machine.run(), (FROM_EL0, 0x9200_004f, 2));
        assert_eq!(machine.0.state.system.regs[reg::FAR_EL2], READ_ONLY);
        assert_eq!(machine.bytes(READ_ONLY - 48, 64), [0x11; 64]);
        // The kernel makes the page writable and returns to the store.
        let entry = ROOT + 0x3000 + (READ_ONLY - RAM) / 0x1000 * 8;
        let leaf = u64::from_le_bytes(machine.bytes(entry, 8).try_into().unwrap());
        machine.write(entry, &(leaf & !(1 << 7)).to_le_bytes());
        let mut state = machine.0.state.clone();
        assert!(state.set_cpsr(0x3c0));
        state.set_pc(RAM + 8);
        machine.0.replace_state(state);
        assert_eq!(machine.run(), (FROM_EL0, DONE, 4));
        assert_eq!(machine.bytes(READ_ONLY - 48, 64), [0x55; 64]);
    }
}

#[test]
fn a_pair_is_aligned_to_128_bytes_and_a_single_needs_no_alignment() {
    for (operation, iss) in [(0, 0x21), (5, 0x61)] {
        let mut machine = Machine::new(&[SET, word(operation, 0), word(operation, 1)], false);
        machine.set_x(&[DATA + 1, (DATA + 64) | 1 << 62]);
        assert_eq!(machine.run(), (FROM_EL0, 0x9200_0000 | iss, 2));
        assert_eq!(machine.0.state.system.regs[reg::FAR_EL2], DATA + 64);
    }
}

#[test]
fn a_store_into_code_that_ran_is_seen() {
    // movz x3, #1 ; ret. The program calls it, writes the first word anew
    // with stx, and calls it again.
    for jit in [false, true] {
        const CODE: u64 = DATA + 0x8000;
        const RET: u32 = 0xd65f_03c0;
        const BLR_X2: u32 = 0xd63f_0040;
        const MOV_X4_X3: u32 = 0xaa03_03e4;
        let words = [
            BLR_X2,
            MOV_X4_X3,
            SET,
            word(0, 0),
            word(2, 1),
            CLR,
            BLR_X2,
            SVC,
        ];
        let mut machine = Machine::new(&words, jit);
        machine.write(CODE, &asm::bytes(&[asm::movz(3, 1, 0), RET]));
        machine.write(DATA, &asm::bytes(&[asm::movz(3, 2, 0), RET]));
        machine.set_x(&[DATA, CODE, CODE]);
        assert_eq!(machine.run(), (FROM_EL0, DONE, 8));
        assert_eq!((machine.0.state.x(4), machine.0.state.x(3)), (1, 2));
    }
}

/// A kernel changes from a thread with live registers to one without and
/// back with the loads and stores of pairs (A3).
#[test]
fn a_kernel_saves_and_loads_the_whole_state_by_pairs() {
    let bank = |first: u32, rows: u64, at: u64| {
        (0..rows).step_by(2).map(move |row| {
            let operand = (at + row * 64) | row << 56 | 1 << 62;
            (first, operand)
        })
    };
    let all = |load: bool| -> Vec<(u32, u64)> {
        let [x, y, z] = if load { [0, 1, 4] } else { [2, 3, 5] };
        bank(x, 8, DATA + 0x8000)
            .chain(bank(y, 8, DATA + 0x8200))
            .chain(bank(z, 64, DATA + 0x8400))
            .collect()
    };
    let mut machine = Machine::new(&[SVC], false);
    let mut words = vec![0, 0];
    words.extend((0..640u64).map(|n| n * 0x0101_0101_0101));
    let live = amx::Amx::of_words(&words).unwrap();
    let mut state = machine.0.state.clone();
    state.amx.file = live.file.clone();
    machine.0.replace_state(state);
    let mut step = |word: u32, operand: u64| {
        machine.write(RAM, &asm::bytes(&[word, SVC]));
        let mut state = machine.0.state.clone();
        assert!(state.set_cpsr(0x3c0));
        state.set_pc(RAM);
        state.set_x(0, operand);
        machine.0.replace_state(state);
        assert_eq!(machine.run(), (FROM_EL0, DONE, 2));
        machine.0.state.amx.file.clone()
    };
    for (operation, operand) in all(false) {
        step(word(operation, 0), operand);
    }
    assert_eq!(step(CLR, 0), None);
    assert!(step(SET, 0).is_some_and(|file| file.z == [0; 4096]));
    let mut back = None;
    for (operation, operand) in all(true) {
        back = step(word(operation, 0), operand);
    }
    assert_eq!(back, live.file);
}
