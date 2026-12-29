//! When the calls of a function are one loop, with code of our own. What such
//! a module computes is tested with the functions (`calls_tests.rs`).

use super::super::bindless;
use super::*;
use crate::isa::decode_one;

/// `iadd r4, r4, r5`, `ldimm r5, <bits>`, and `mov r4, r4`.
const ADD: [u8; 8] = [0x8e, 0x11, 0xc8, 0xa6, 0x6c, 0, 0, 0];
const MOV: [u8; 6] = [0x7e, 0x11, 0x48, 0x0a, 0x80, 0];
const STOP: [u8; 2] = [0x88, 0];

fn ldimm5(bits: u32) -> Vec<u8> {
    let mut code = vec![0x62, 0x15];
    code.extend(bits.to_le_bytes());
    code
}

/// A main part with a call for each argument in `calls`: the argument into
/// `r5`, and then the function, `len` adds and an instruction of its own.
fn part(calls: &[(u32, &[u8])], len: usize) -> Vec<Instr> {
    let mut out: Vec<Instr> = Vec::new();
    let mut at = 0;
    let mut push = |bytes: &[u8], placed: Option<usize>| {
        let mut ins = decode_one(bytes, 0).unwrap();
        ins.offset = at;
        at += ins.len();
        ins.imms.extend(placed.map(|n| (PLACED, n as u64)));
        out.push(ins);
    };
    for (argument, own) in calls {
        push(&ldimm5(*argument), Some(len + 1));
        (0..len).for_each(|_| push(&ADD, None));
        push(own, None);
    }
    push(&STOP, None);
    out
}

fn chosen(code: &[Instr], loops: &[(usize, usize)]) -> Option<usize> {
    let all = (0, code.len());
    choose(code, all, loops, &copies(code), &|_, _| true).map(|c| c.len())
}

#[test]
fn a_function_is_shared_where_that_leaves_out_enough() {
    let calls = |n: usize| vec![(1, &ADD[..]); n];
    assert_eq!(chosen(&part(&calls(3), 600), &[]), Some(3));
    assert_eq!(chosen(&part(&calls(1), 6000), &[]), None);
    // 2 * 401 instructions are too few, and a function of 101 is too short.
    assert_eq!(chosen(&part(&calls(3), 400), &[]), None);
    assert_eq!(chosen(&part(&calls(60), 100), &[]), None);
    assert_eq!(chosen(&part(&calls(40), 300), &[]), Some(MAX_CALLS));
}

#[test]
fn a_function_is_not_shared_with_other_code_or_out_of_a_loop() {
    let code = part(&[(1, &ADD[..]), (1, &ADD), (1, &MOV)], 600);
    assert_eq!(chosen(&code, &[]), None);
    // A loop with the second call alone, one inside the function, and one with
    // every call, whose body is looked at on its own.
    let code = part(&[(1, &ADD[..]); 3], 600);
    let call = 602;
    assert_eq!(chosen(&code, &[(call, 2 * call - 1)]), None);
    assert_eq!(chosen(&code, &[(10, 20)]), Some(3));
    assert_eq!(chosen(&code, &[(0, 3 * call - 1)]), None);
    let copies = copies(&code);
    let body = (0, 3 * call - 1);
    let inner = choose(&code, body, &[body], &copies[..2], &|_, _| true);
    assert_eq!(inner, None, "two calls leave out too little");
    assert_eq!(
        choose(&code, (0, code.len()), &[], &copies, &|_, by| by == 0).map(|c| c.len()),
        None,
        "the translation knows other things of the copies"
    );
}

/// The constant in `r5` at the last add of the first copy, where the copies
/// of the calls with these arguments are one.
fn constant_in(calls: &[u32]) -> Option<u64> {
    let calls: Vec<(u32, &[u8])> = calls.iter().map(|a| (*a, &ADD[..])).collect();
    let main = part(&calls, 600);
    let program = Program {
        preamble: None,
        main,
    };
    let bindings = Bindings::default();
    let mut t = Tx::new(Stage::Fragment, &bindings, 2, &[], OwnWords::default());
    t.found = bindless::find(&program).unwrap();
    let length = program.main[602].offset;
    t.copies = (1..calls.len()).map(|n| n * length).collect();
    t.current = program.main[600].offset;
    t.constant(&Operand::register32(10))
}

#[test]
fn a_constant_is_known_in_a_shared_function_where_each_call_has_it() {
    assert_eq!(constant_in(&[7]), Some(7));
    assert_eq!(constant_in(&[7, 7, 7]), Some(7));
    assert_eq!(constant_in(&[7, 7, 8]), None);
}

/// A register that is taken as it was read or written before is a read of
/// the instruction like any other, for the check of G1430.
#[test]
fn a_register_read_again_counts_as_read() {
    let bindings = Bindings::default();
    let mut t = Tx::new(Stage::Kernel, &bindings, 2, &[], OwnWords::default());
    let label = t.m.id();
    t.m.label(label);
    let r5 = Operand::register32(10);
    let first = t.read(&r5, 0, false).unwrap();
    let loaded = t.ks.loaded;
    assert!(loaded.has(10) && loaded.has(11));
    t.ks.loaded = Default::default();
    assert_eq!(t.read(&r5, 0, false), Some(first), "the same value");
    assert!(t.ks.loaded == loaded);
}
