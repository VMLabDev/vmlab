//! Pointer authentication inline (card 1528; the register forms, the data
//! keys, the strips, the branches, the returns and the loads since card
//! #2916): on `apple-m1`, whose function is `folded_multiply` and whose level is
//! FEAT_PAuth without PAuth2 or FPAC, `PACIASP`, `AUTIASP`, `PACIBSP`,
//! `AUTIBSP` and the other `PAC*` and `AUT*` forms sign and check in
//! a pure function that the block calls, with the keys and the code fields
//! from the register slots that `State::refresh` copies them into. Each
//! sequence of hints here runs in the interpreter, as compiled code and
//! under K3, from random keys, enables, sizes and tags of the address
//! space, at EL1 and at EL2, and each result is the one of the helper that
//! the other models still call (`helpers::pauth::run`).

use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_aarch64::helpers::pauth::{self, Key, Operation};
use vmlab_hv_tcg_aarch64::oracle::asm;
use vmlab_hv_tcg_aarch64::state::slot;
use vmlab_hv_tcg_aarch64::sysreg::{self, APPLE_M1_ICESTORM, V8_5, V8_5_PAUTH, reg};
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const RAM: u64 = 0x4000_0000;
const CODE: u64 = RAM;
/// `B .`: a run ends in it when its budget is spent. `HVC` would trap
/// to EL2 on this model.
const HALT: u32 = 0x1400_0000;
/// EnIA, EnIB, EnDA and EnDB.
const ENABLES: u64 = 1 << 31 | 1 << 30 | 1 << 27 | 1 << 13;

/// The hint forms that sign or check, and after them register forms, with
/// what each does: the operation, the key, the register of the pointer, and
/// that of the modifier (31 SP, `None` zero).
const HINTS: [(u32, Operation, Key, usize, Option<usize>); 28] = [
    (0xd503_233f, Operation::Add, Key::Ia, 30, Some(31)), // PACIASP
    (0xd503_237f, Operation::Add, Key::Ib, 30, Some(31)), // PACIBSP
    (0xd503_23bf, Operation::Auth, Key::Ia, 30, Some(31)), // AUTIASP
    (0xd503_23ff, Operation::Auth, Key::Ib, 30, Some(31)), // AUTIBSP
    (0xd503_231f, Operation::Add, Key::Ia, 30, None),     // PACIAZ
    (0xd503_235f, Operation::Add, Key::Ib, 30, None),     // PACIBZ
    (0xd503_239f, Operation::Auth, Key::Ia, 30, None),    // AUTIAZ
    (0xd503_23df, Operation::Auth, Key::Ib, 30, None),    // AUTIBZ
    (0xd503_211f, Operation::Add, Key::Ia, 17, Some(16)), // PACIA1716
    (0xd503_215f, Operation::Add, Key::Ib, 17, Some(16)), // PACIB1716
    (0xd503_219f, Operation::Auth, Key::Ia, 17, Some(16)), // AUTIA1716
    (0xd503_21df, Operation::Auth, Key::Ib, 17, Some(16)), // AUTIB1716
    (0xdac1_0230, Operation::Add, Key::Ia, 16, Some(17)), // PACIA X16, X17
    (0xdac1_07fe, Operation::Add, Key::Ib, 30, Some(31)), // PACIB X30, SP
    (0xdac1_1230, Operation::Auth, Key::Ia, 16, Some(17)), // AUTIA X16, X17
    (0xdac1_17fe, Operation::Auth, Key::Ib, 30, Some(31)), // AUTIB X30, SP
    (0xdac1_23f1, Operation::Add, Key::Ia, 17, None),     // PACIZA X17
    (0xdac1_27f0, Operation::Add, Key::Ib, 16, None),     // PACIZB X16
    (0xdac1_33f1, Operation::Auth, Key::Ia, 17, None),    // AUTIZA X17
    (0xdac1_37f0, Operation::Auth, Key::Ib, 16, None),    // AUTIZB X16
    (0xdac1_0a30, Operation::Add, Key::Da, 16, Some(17)), // PACDA X16, X17
    (0xdac1_0ffe, Operation::Add, Key::Db, 30, Some(31)), // PACDB X30, SP
    (0xdac1_1a30, Operation::Auth, Key::Da, 16, Some(17)), // AUTDA X16, X17
    (0xdac1_1ffe, Operation::Auth, Key::Db, 30, Some(31)), // AUTDB X30, SP
    (0xdac1_2bf1, Operation::Add, Key::Da, 17, None),     // PACDZA X17
    (0xdac1_3ff1, Operation::Auth, Key::Db, 17, None),    // AUTDZB X17
    (0xdac1_43f0, Operation::Strip, Key::Ia, 16, None),   // XPACI X16
    (0xdac1_47f1, Operation::Strip, Key::Da, 17, None),   // XPACD X17
];

/// xorshift64*, so that a failure names its seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A pointer: of the lower or the upper half, with a tag or not, with
    /// a code in its field or the extension of its sign, or any value.
    fn pointer(&mut self) -> u64 {
        let address = self.next() & 0x0000_00ff_ffff_fff0;
        match self.below(6) {
            0 => address | 0xffff_ff00_0000_0000,
            1 => address,
            2 => address | (self.next() & 0xff) << 56,
            3 => address | 0xff80_0000_0000_0000 | (self.next() & 0x7f) << 48,
            _ => self.next(),
        }
    }
}

/// How a run executes its blocks.
#[derive(Clone, Copy, Debug)]
enum Mode {
    Interpreter,
    Jit,
    Checked,
}

/// A CPU of `apple-m1` at `el` (1, or 2 with E2H and TGE as a host
/// kernel runs, or 2 without) with the MMU off and the random controls of
/// pointer authentication of `random`, running `words` at `CODE`.
fn machine(random: &mut Random, el: u8, e2h: bool, words: &[u32], mode: Mode) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; 0x1_0000];
    data[..words.len() * 4].copy_from_slice(&asm::bytes(words));
    let mut state = if el == 2 {
        State::reset_at_el2(CODE, &APPLE_M1_ICESTORM)
    } else {
        State::reset_as(CODE, &APPLE_M1_ICESTORM)
    };
    let regs = &mut state.system.regs;
    if el == 2 && e2h {
        regs[reg::HCR_EL2] |= 1 << 34 | sysreg::HCR_TGE;
    }
    // T0SZ and T1SZ in and past the range that the CPU translates, the
    // tag bits TBI0, TBI1, TBID0 and TBID1 at random.
    let tcr = random.below(64)
        | random.below(64) << 16
        | (random.next() & 3) << 37
        | (random.next() & 3) << 51;
    let tcr_row = if el == 2 { reg::TCR_EL2 } else { reg::TCR_EL1 };
    regs[tcr_row] = tcr;
    let sctlr_row = if el == 2 {
        reg::SCTLR_EL2
    } else {
        reg::SCTLR_EL1
    };
    regs[sctlr_row] = regs[sctlr_row] & !ENABLES | random.next() & ENABLES;
    if random.below(4) == 0 {
        regs[sctlr_row] |= ENABLES;
    }
    for name in [
        "APIAKeyLo_EL1",
        "APIAKeyHi_EL1",
        "APIBKeyLo_EL1",
        "APIBKeyHi_EL1",
        "APDAKeyLo_EL1",
        "APDAKeyHi_EL1",
        "APDBKeyLo_EL1",
        "APDBKeyHi_EL1",
    ] {
        regs[sysreg::index(name)] = random.next();
    }
    // The enables of EL0 alone (card #2836), in one run of three.
    state.pac_el0_enables = random.below(3) == 0;
    state.refresh();
    for n in [16, 17, 30] {
        state.set_x(n, random.pointer());
    }
    state.set_sp(random.pointer());
    let mut cpu = Cpu::new(FlatMemory::new(RAM, data), state);
    match mode {
        Mode::Interpreter => {}
        Mode::Jit => cpu.set_jit(true).expect("the JIT starts"),
        Mode::Checked => cpu.set_jit_check(true).expect("the JIT starts"),
    }
    cpu
}

/// X16, X17, X30 and SP after `hints` as the helper computes them on
/// `state`.
fn expected(state: &State, hints: &[usize]) -> [u64; 4] {
    let mut x = [state.x(16), state.x(17), state.x(30), state.sp()];
    let index = |n: usize| match n {
        16 => 0,
        17 => 1,
        30 => 2,
        _ => 3,
    };
    for &hint in hints {
        let (_, operation, key, pointer, modifier) = HINTS[hint];
        let modifier = modifier.map_or(0, |n| x[index(n)]);
        x[index(pointer)] = pauth::run(state, operation, key, x[index(pointer)], modifier).0;
    }
    x
}

#[test]
fn the_model_with_the_inline_forms_is_apple_m1_alone() {
    assert!(pauth::inline_keys(&State::reset_as(0, &APPLE_M1_ICESTORM)));
    assert!(!pauth::inline_keys(&State::reset_as(0, &V8_5_PAUTH)));
    assert!(!pauth::inline_keys(&State::reset_as(0, &V8_5)));
}

#[test]
fn the_copies_follow_the_keys_the_enables_and_the_level() {
    let mut state = State::reset_at_el2(0, &APPLE_M1_ICESTORM);
    state.system.regs[sysreg::index("APIAKeyLo_EL1")] = 0x1111;
    state.system.regs[sysreg::index("APIBKeyHi_EL1")] = 0x2222;
    state.system.regs[reg::SCTLR_EL2] |= 1 << 31;
    state.system.regs[reg::SCTLR_EL1] &= !ENABLES;
    // TCR_EL2: 48 bits in each half, a tag for instruction addresses in
    // the upper half alone.
    state.system.regs[reg::TCR_EL2] = 16 | 16 << 16 | 1 << 38;
    state.refresh();
    let copy = |state: &State, n: usize| state.slots[n] as u64;
    assert_eq!(copy(&state, slot::PAC_IA_LO), 0x1111);
    assert_eq!(copy(&state, slot::PAC_IB_HI), 0x2222);
    assert_eq!(copy(&state, slot::PAC_IA_FIELD), 0xffff_0000_0000_0000);
    assert_eq!(copy(&state, slot::PAC_IA_FIELD + 1), 0x00ff_0000_0000_0000);
    assert_eq!(copy(&state, slot::PAC_IB_FIELD), 0, "EnIB clear");
    // At EL1 the regime is EL1's, whose SCTLR enables no key.
    state.context.el = 1;
    state.refresh();
    assert_eq!(copy(&state, slot::PAC_IA_FIELD), 0);
    assert_eq!(copy(&state, slot::PAC_IA_LO), 0x1111, "the keys are shared");
    // A model without pointer authentication copies nothing.
    let mut plain = State::reset_as(0, &V8_5);
    plain.system.regs[sysreg::index("APIAKeyLo_EL1")] = 0x1111;
    plain.refresh();
    assert!(
        plain.slots[slot::ARCHITECTURAL..]
            .iter()
            .all(|copy| *copy == 0)
    );
}

/// Phase macos-m1, card #2836 (S27): with `State::pac_el0_enables` the
/// bits EnIA, EnDA and EnDB of SCTLR enable their keys at EL0 alone. Above
/// EL0 the three keys are on with the bits clear, and EnIB still decides
/// key IB at every level.
#[test]
fn the_enables_of_el0_alone_leave_the_keys_ia_da_and_db_on_above_el0() {
    const POINTER: u64 = 0x0000_7000_1234_5678;
    const MODIFIER: u64 = 0x77;
    let mut state = State::reset_as(0, &APPLE_M1_ICESTORM);
    for name in ["APIAKeyLo_EL1", "APDAKeyHi_EL1", "APDBKeyLo_EL1"] {
        state.system.regs[sysreg::index(name)] = 0x1111;
    }
    state.system.regs[reg::SCTLR_EL1] &= !ENABLES;
    state.system.regs[reg::TCR_EL1] = 16 | 16 << 16;
    state.refresh();
    let copy = |state: &State, n: usize| state.slots[n] as u64;
    let signs = |state: &State, key: Key| {
        let (signed, _) = pauth::run(state, Operation::Add, key, POINTER, MODIFIER);
        let (checked, _) = pauth::run(state, Operation::Auth, key, signed, MODIFIER);
        assert_eq!(
            checked, POINTER,
            "{key:?}: the check gives the pointer back"
        );
        signed != POINTER
    };
    // Without it no key is on at EL1: SCTLR enables none.
    assert_eq!(pauth::enables(&state), 0);
    for key in [Key::Ia, Key::Ib, Key::Da, Key::Db] {
        assert!(!signs(&state, key), "{key:?}");
    }
    assert_eq!(copy(&state, slot::PAC_IA_FIELD), 0);
    // With it the three keys are on at EL1, and IB is not.
    state.pac_el0_enables = true;
    state.refresh_pac();
    assert_eq!(pauth::enables(&state), 1 << 31 | 1 << 27 | 1 << 13);
    for key in [Key::Ia, Key::Da, Key::Db] {
        assert!(signs(&state, key), "{key:?}");
    }
    assert!(!signs(&state, Key::Ib));
    assert_eq!(copy(&state, slot::PAC_IA_FIELD), 0xffff_0000_0000_0000);
    assert_eq!(copy(&state, slot::PAC_IB_FIELD), 0);
    // A pointer with a code is stripped while a key is on.
    let (signed, _) = pauth::run(&state, Operation::Add, Key::Da, POINTER, MODIFIER);
    assert_eq!(
        pauth::run(&state, Operation::Strip, Key::Da, signed, 0).0,
        POINTER
    );
    // At EL0 the bits of SCTLR decide: no key is on.
    let mut el0 = state.clone();
    el0.context.el = 0;
    el0.refresh();
    assert_eq!(pauth::enables(&el0), 0);
    for key in [Key::Ia, Key::Ib, Key::Da, Key::Db] {
        assert!(!signs(&el0, key), "{key:?} at EL0");
    }
    assert_eq!(copy(&el0, slot::PAC_IA_FIELD), 0);
    // And each bit enables its key there.
    el0.system.regs[reg::SCTLR_EL1] |= 1 << 27;
    el0.refresh();
    assert!(signs(&el0, Key::Da));
    assert!(!signs(&el0, Key::Ia));
    // EnIB enables key IB at both levels.
    state.system.regs[reg::SCTLR_EL1] |= 1 << 30;
    state.refresh();
    assert!(signs(&state, Key::Ib));
    assert_eq!(copy(&state, slot::PAC_IB_FIELD), 0xffff_0000_0000_0000);
}

#[test]
fn every_form_signs_checks_and_strips_inline_as_the_helper_does() {
    let mut random = Random(0x1528_0000_c0de_0001);
    let mut compiled = 0;
    for round in 0..900 {
        let (el, e2h) = [(1, false), (2, true), (2, false)][round % 3];
        let length = 1 + random.below(4) as usize;
        let hints: Vec<usize> = (0..length)
            .map(|_| random.below(HINTS.len() as u64) as usize)
            .collect();
        // Sign then check under the same key is the common pair.
        let hints = if round % 4 == 0 {
            let sign = random.below(2) as usize + 4 * random.below(3) as usize;
            vec![sign, sign + 2]
        } else {
            hints
        };
        let mut words: Vec<u32> = hints.iter().map(|&hint| HINTS[hint].0).collect();
        words.push(HALT);
        let seed = random.0;
        for mode in [Mode::Interpreter, Mode::Jit, Mode::Checked] {
            let mut copy = Random(seed);
            let mut cpu = machine(&mut copy, el, e2h, &words, mode);
            let want = expected(&cpu.state, &hints);
            // Twice from the same state: the second run is of the block
            // that the first compiled.
            let start = cpu.state.clone();
            for _ in 0..2 {
                cpu.state = start.clone();
                let stop = cpu.run(100);
                assert!(
                    matches!(stop, Stop::Budget),
                    "round {round} {mode:?}: {stop:?}"
                );
                assert_eq!(cpu.state.pc(), CODE + 4 * hints.len() as u64);
                let got = [
                    cpu.state.x(16),
                    cpu.state.x(17),
                    cpu.state.x(30),
                    cpu.state.sp(),
                ];
                assert_eq!(
                    got, want,
                    "round {round} {mode:?} EL{el} E2H {e2h} seed {seed:#x} hints {hints:?}"
                );
            }
            if !matches!(mode, Mode::Interpreter) {
                let counts = cpu.jit_counts();
                assert_eq!(counts.refused, 0, "round {round} {mode:?}");
                compiled += counts.compiled_runs;
            }
        }
        random.next();
    }
    assert!(compiled > 0, "no block ran as compiled code");
}

/// Card #3170: X0 to X15 are computed before three forms that sign and
/// check, and read after them, so that their values live in the registers of
/// the host across the calls. Each gives what the interpreter gives.
#[test]
fn the_registers_of_the_guest_live_across_the_calls() {
    // add xd, xn, xm
    let add = |d: u32, n: u32, m: u32| 0x8b00_0000 | m << 16 | n << 5 | d;
    let mut words: Vec<u32> = (0..16).map(|n| add(n, n, (n + 1) % 16)).collect();
    // PACIA X16, X17 ; PACDB X30, SP ; AUTIA X16, X17
    words.extend([0xdac1_0230, 0xdac1_0ffe, 0xdac1_1230]);
    words.extend((0..16).map(|n| add(n, n, (n + 3) % 16)));
    words.push(HALT);
    let mut random = Random(0x3170);
    let mut compiled = 0;
    for round in 0..200 {
        let seed = random.0;
        let values: [u64; 16] = std::array::from_fn(|_| random.next());
        let run = |mode| {
            let mut cpu = machine(&mut Random(seed), 1, false, &words, mode);
            for (n, value) in values.iter().enumerate() {
                cpu.state.set_x(n as u32, *value);
            }
            let stop = cpu.run(100);
            assert!(matches!(stop, Stop::Budget), "{round} {mode:?}: {stop:?}");
            let runs = cpu.jit_counts().compiled_runs;
            let mut x: Vec<u64> = (0..31).map(|n| cpu.state.x(n)).collect();
            x.push(cpu.state.sp());
            (x, runs)
        };
        let want = run(Mode::Interpreter).0;
        for mode in [Mode::Jit, Mode::Checked] {
            let (got, runs) = run(mode);
            assert_eq!(got, want, "round {round} {mode:?} seed {seed:#x}");
            compiled += runs;
        }
    }
    assert!(compiled > 0, "no block ran as compiled code");
}

#[test]
fn a_sign_and_a_check_round_trip_and_another_modifier_fails() {
    for mode in [Mode::Interpreter, Mode::Jit, Mode::Checked] {
        let mut random = Random(0x1528);
        // PACIASP, then AUTIASP with the same SP; then PACIASP, a change
        // of SP and AUTIASP.
        let mut cpu = machine(
            &mut random,
            1,
            false,
            &[
                0xd503_233f,
                0xd503_23bf,
                0xaa1e_03e1, // mov x1, x30
                0xd503_233f,
                0x9100_43ff, // add sp, sp, #16
                0xd503_23bf,
                HALT,
            ],
            mode,
        );
        let regs = &mut cpu.state.system.regs;
        regs[reg::SCTLR_EL1] |= ENABLES;
        regs[reg::TCR_EL1] = 16 | 16 << 16;
        cpu.state.refresh();
        let lr = 0xffff_8000_1234_5678;
        cpu.state.set_x(30, lr);
        cpu.state.set_sp(0xffff_8000_0000_8000);
        let stop = cpu.run(100);
        assert!(matches!(stop, Stop::Budget), "{mode:?}: {stop:?}");
        assert_eq!(cpu.state.pc(), CODE + 24, "{mode:?}");
        assert_eq!(cpu.state.x(1), lr, "{mode:?}");
        // The check failed: the error code of key A in bits 62:61.
        assert_eq!(cpu.state.x(30), lr & !(3 << 61) | 1 << 61, "{mode:?}");
    }
}

/// Card #2916: the branches and the returns check inline. A pointer that
/// the helper signed is reached without its code, and one signed under
/// another modifier goes to the address with the error code.
#[test]
fn the_branches_and_the_returns_go_where_the_helper_says() {
    // The word, the key, the registers of the pointer and of the modifier,
    // and whether it links.
    let forms: [(u32, Key, usize, Option<usize>, bool); 10] = [
        (0xd71f_0a30, Key::Ia, 17, Some(16), false), // BRAA X17, X16
        (0xd71f_0e30, Key::Ib, 17, Some(16), false), // BRAB X17, X16
        (0xd73f_0a30, Key::Ia, 17, Some(16), true),  // BLRAA X17, X16
        (0xd73f_0e30, Key::Ib, 17, Some(16), true),  // BLRAB X17, X16
        (0xd61f_0a3f, Key::Ia, 17, None, false),     // BRAAZ X17
        (0xd61f_0e3f, Key::Ib, 17, None, false),     // BRABZ X17
        (0xd63f_0a3f, Key::Ia, 17, None, true),      // BLRAAZ X17
        (0xd63f_0e3f, Key::Ib, 17, None, true),      // BLRABZ X17
        (0xd65f_0bff, Key::Ia, 30, Some(31), false), // RETAA
        (0xd65f_0fff, Key::Ib, 30, Some(31), false), // RETAB
    ];
    const TARGET: u64 = CODE + 0x100;
    for (word, key, pointer, modifier, links) in forms {
        for mode in [Mode::Interpreter, Mode::Jit, Mode::Checked] {
            for good in [true, false] {
                // Also the vectors halt.
                let mut words = vec![HALT; 0x400];
                words[0] = word;
                let mut cpu = machine(&mut Random(0x2916), 1, false, &words, mode);
                let regs = &mut cpu.state.system.regs;
                regs[reg::SCTLR_EL1] |= ENABLES;
                regs[reg::TCR_EL1] = 16 | 16 << 16;
                regs[reg::VBAR_EL1] = CODE + 0x800;
                cpu.state.refresh();
                let with = match modifier {
                    Some(31) => cpu.state.sp(),
                    Some(n) => cpu.state.x(n),
                    None => 0,
                };
                let under = if good { with } else { with ^ 0x10 };
                let (signed, _) = pauth::run(&cpu.state, Operation::Add, key, TARGET, under);
                assert_ne!(signed, TARGET);
                cpu.state.set_x(pointer, signed);
                let link = if links { CODE + 4 } else { cpu.state.x(30) };
                let (want, _) = pauth::run(&cpu.state, Operation::Combined, key, signed, with);
                assert_eq!(want == TARGET, good);
                let start = cpu.state.clone();
                for _ in 0..2 {
                    cpu.state = start.clone();
                    let stop = cpu.run(50);
                    let name = format!("{word:#x} {mode:?} good {good}: {stop:?}");
                    assert_eq!(cpu.state.x(30), link, "{name}");
                    if good {
                        assert!(matches!(stop, Stop::Budget), "{name}");
                        assert_eq!(cpu.state.pc(), TARGET, "{name}");
                    } else {
                        // The fetch at the address with the error code faulted.
                        assert_eq!(cpu.state.system.regs[reg::ELR_EL1], want, "{name}");
                    }
                }
            }
        }
    }
}

/// Card #2916: `LDRAA` and `LDRAB` check the base with a data key inline
/// and load from it; with writeback the base becomes the address.
#[test]
fn the_loads_that_authenticate_read_through_the_checked_base() {
    const PLACE: u64 = CODE + 0x4000;
    const VALUE: u64 = 0x0123_4567_89ab_cdef;
    // The word (offset 8), the key, and whether it writes the base back.
    let forms = [
        (0xf820_1630 | 1 << 12, Key::Da, false), // LDRAA X16, [X17, #8]
        (0xf8a0_1630 | 1 << 12, Key::Db, false), // LDRAB X16, [X17, #8]
        (0xf820_1e30 | 1 << 12, Key::Da, true),  // LDRAA X16, [X17, #8]!
        (0xf8a0_1e30 | 1 << 12, Key::Db, true),  // LDRAB X16, [X17, #8]!
    ];
    for (word, key, writeback) in forms {
        for mode in [Mode::Interpreter, Mode::Jit, Mode::Checked] {
            let mut cpu = machine(&mut Random(0x2916), 1, false, &[word, HALT], mode);
            let regs = &mut cpu.state.system.regs;
            regs[reg::SCTLR_EL1] |= ENABLES;
            regs[reg::TCR_EL1] = 16 | 16 << 16;
            cpu.state.refresh();
            use vmlab_hv_tcg::Memory;
            // The offset is in units of eight bytes from bit 12 on.
            let offset = 8 * u64::from(word >> 12 & 0x1ff);
            cpu.memory
                .write(PLACE + offset, &VALUE.to_le_bytes())
                .unwrap();
            let (signed, _) = pauth::run(&cpu.state, Operation::Add, key, PLACE, 0);
            assert_ne!(signed, PLACE);
            cpu.state.set_x(17, signed);
            let start = cpu.state.clone();
            for _ in 0..2 {
                cpu.state = start.clone();
                let stop = cpu.run(50);
                let name = format!("{word:#x} {mode:?}: {stop:?}");
                assert_eq!(cpu.state.x(16), VALUE, "{name}");
                let base = if writeback { PLACE + offset } else { signed };
                assert_eq!(cpu.state.x(17), base, "{name}");
            }
        }
    }
}

/// Card #3133: a macOS guest signs or checks a pointer in 4 or 5 of 100
/// instructions, so the hot code of one form is a call and not the whole
/// computation, which was 576 bytes to sign and 504 to check.
#[test]
fn a_form_that_signs_or_checks_is_short_in_compiled_code() {
    let size = |words: &[u32]| {
        let mut random = Random(0x3133);
        let mut cpu = machine(&mut random, 1, false, words, Mode::Jit);
        assert!(matches!(cpu.run(100), Stop::Budget));
        cpu.jit_counts().hot.iter().sum::<u64>()
    };
    let plain = size(&[HALT]);
    for hint in [0, 1, 2, 3, 26] {
        let bytes = size(&[HINTS[hint].0, HALT]) - plain;
        println!("{:?} {:?}: {bytes} bytes", HINTS[hint].1, HINTS[hint].2);
        assert!(bytes <= 120, "{:?}: {bytes} bytes", HINTS[hint]);
    }
}
