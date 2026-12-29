//! Tests of the loads that are read together (card #3687).

use super::*;
use crate::exec::{self, Env};
use crate::isa::{Operand, decode_one};
use crate::program::Program;
use crate::translate::{Bindings, Stage, translate};
use std::cell::RefCell;
use std::collections::BTreeMap;

const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const VA: u64 = 0x12_3456_8000;
/// The device addresses of the two pages from `VA` on. The page after them maps
/// nothing, nor does the one ahead of them.
const PAGES: [u64; 2] = [0x5000_0000, 0x7000_0000];

/// The first word of the two pages and each one after it.
fn pages() -> Vec<u32> {
    (0..PAGE as u32 / 2)
        .map(|k| k.wrapping_mul(0x0107_0b0d) ^ 0x5a00_00a5)
        .collect()
}

/// The address table of the two pages, by the byte of the table.
fn table() -> BTreeMap<u64, u64> {
    let second = TABLE + 0x10_0000;
    let mut t = BTreeMap::from([(TABLE + 8 * (VA >> 25), second)]);
    for (k, page) in PAGES.iter().enumerate() {
        t.insert(second + 8 * (((VA >> 14) & 2047) + k as u64), *page);
    }
    t
}

/// What a run gave: the four words that it stored into the target, and the
/// bytes from `VA` of the words of the guest that it read, in their order.
pub(in crate::translate) struct Ran {
    pub out: [u32; 4],
    read: Vec<u64>,
}

/// Run `main`, then a store of `r0` to `r3` into the target, with the uniforms
/// `u` on the memory of [`pages`]. A read outside the table, the zero bytes and
/// the two pages fails.
fn run(main: Vec<Instr>, u: &[u32]) -> Ran {
    run_with(main, u, false)
}

/// The same, on a host with or without halves of its own.
pub(in crate::translate) fn run_with(main: Vec<Instr>, u: &[u32], native_halves: bool) -> Ran {
    let program = Program {
        preamble: None,
        main: ends(main),
    };
    let b = Bindings {
        tile: vec![(0, 0)],
        samples: 1,
        native_halves,
        native_half_fma: native_halves,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    let guest = RefCell::new(pages());
    let table = table();
    let seen = RefCell::new(Vec::new());
    let place = |a: u64| {
        let k = PAGES.iter().position(|p| (*p..*p + PAGE).contains(&a))?;
        Some(k as u64 * PAGE + a - PAGES[k])
    };
    let read = |a: u64| {
        if let Some(at) = place(a) {
            seen.borrow_mut().push(at);
            return Some(guest.borrow()[at as usize / 4]);
        }
        if (ZERO..ZERO + 16).contains(&a) {
            return Some(0);
        }
        let entry = table.get(&(a & !7)).copied().unwrap_or(0);
        let inside = (TABLE..TABLE + 0x20_0000).contains(&a);
        inside.then_some((entry >> (8 * (a & 7))) as u32)
    };
    let store = |a: u64, v: u32| {
        // A memory barrier adds nothing to the zero bytes.
        if a != ZERO {
            guest.borrow_mut()[place(a).expect("a store in a page") as usize / 4] = v;
        }
        true
    };
    let mut uniforms = u.to_vec();
    uniforms.resize(16, 0);
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let env = Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &|_, _, _, _| [0; 4],
        read: &|_, _, _, _| [0; 4],
        inputs: &exec::no_inputs,
        vertex: [0; 2],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    let fx = exec::run_device(&t.spirv, &env, &store).unwrap();
    Ran {
        out: fx.outputs[&0],
        read: seen.into_inner(),
    }
}

fn hex(s: &str) -> Vec<u8> {
    let digits = s.as_bytes().as_chunks::<2>().0;
    let byte = |d: &[u8; 2]| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap();
    digits.iter().map(byte).collect()
}

pub(in crate::translate) fn one(s: &str) -> Instr {
    decode_one(&hex(s), 0).unwrap()
}

/// `main`, then `pixwait 12, 0`, `st_tile r0_r1_r2_r3, 0, 255, 0, i32, xyzw`
/// and `stop`, each at a place of its own.
fn ends(mut main: Vec<Instr>) -> Vec<Instr> {
    main.extend(["480c0000", "09010002f0fc0003", "8800"].map(one));
    let mut at = 0;
    for ins in &mut main {
        ins.offset = at;
        at += ins.len();
    }
    main
}

fn set(ins: &mut Instr, name: &str, to: u32) {
    let m = ins.mods.iter_mut().find(|(n, _)| *n == name).unwrap();
    m.1 = to;
}

/// The number of the format `name`.
fn format(name: &str) -> u32 {
    (0..32)
        .find(|f| enum_name(crate::isa::FORMAT, *f) == Some(name))
        .unwrap()
}

/// A base: the uniform pair or the register pair from half `.1` on.
#[derive(Clone, Copy)]
struct Base(Kind, i64);
const U0: Base = Base(Kind::Uniform, 0);

/// A load of the components `mask` of element `index` into the 32-bit registers
/// from `r{to}` on.
fn load(to: i64, from: Base, index: i64, f: &str, mask: u32) -> Instr {
    // load r8_r9_r10_r11, du0, r0, lsl 2, i32, xyzw, a
    let mut ins = one("0541000e00c8f200");
    ins.dests[0].value = 2 * to;
    ins.dests[0].count = mask.count_ones() as u8;
    (ins.srcs[0].kind, ins.srcs[0].value) = (from.0, from.1);
    ins.srcs[1] = Operand::immediate(index as u32);
    set(&mut ins, "format", format(f));
    set(&mut ins, "mask", mask);
    set(&mut ins, "shift", 0);
    ins
}

/// `ldimm r{to}, value`.
fn ldimm(to: u8, value: u32) -> Instr {
    let mut code = vec![0x62, (to << 2) | 1];
    code.extend(value.to_le_bytes());
    let ins = decode_one(&code, 0).unwrap();
    assert_eq!(ins.dests[0].value, 2 * i64::from(to));
    ins
}

/// `if r{r}l, 0, 1, seq`.
fn if_zero(r: u8) -> Instr {
    decode_one(&[0x52, 0x88, 0x40 | (2 * r), 0, 0, 0], 0).unwrap()
}

/// `pop_exec 1`.
fn pop() -> Instr {
    one("520e00000000")
}

fn uniforms(va: u64) -> Vec<u32> {
    vec![va as u32, (va >> 32) as u32]
}

/// The word at `va`, 0 where a byte of it maps nothing.
fn word(va: u64) -> u32 {
    let byte = |a: u64| {
        let at = a.wrapping_sub(VA) as usize;
        pages().get(at / 4).map_or(0, |w| w.to_le_bytes()[at % 4])
    };
    u32::from_le_bytes(std::array::from_fn(|k| byte(va + k as u64)))
}

/// Four loads of one structure, of the words 1, 3 and 9 and of the 16 bits at
/// byte 14.
fn structure() -> Vec<Instr> {
    vec![
        load(0, U0, 9, "i32", 1),
        load(1, U0, 1, "i32", 1),
        load(2, U0, 3, "i32", 1),
        load(3, U0, 7, "i16", 1),
    ]
}

fn structure_at(va: u64) -> [u32; 4] {
    [
        word(va + 36),
        word(va + 4),
        word(va + 12),
        word(va + 14) & 0xffff,
    ]
}

#[test]
fn loads_of_one_page_are_read_together_and_no_other_word_is() {
    let ran = run(structure(), &uniforms(VA + 64));
    assert_eq!(ran.out, structure_at(VA + 64));
    // The first load reads the words of all, each one time.
    assert_eq!(ran.read, [68, 76, 100]);
}

#[test]
fn loads_over_the_edge_of_a_page_take_the_page_of_each_word() {
    // From the last place in one page to the first in the next one, at each
    // distance from a multiple of four.
    for va in VA + PAGE - 48..VA + PAGE + 4 {
        let ran = run(structure(), &uniforms(va));
        assert_eq!(ran.out, structure_at(va), "{va:#x}");
    }
}

#[test]
fn loads_that_map_nothing_read_zero() {
    // The page behind the two that map, the one ahead of them, a place far
    // from both, and one past the 39 bits of an address.
    for va in [VA + 2 * PAGE, VA - 256, VA + (1 << 25) + 2, VA | 1 << 39] {
        let ran = run(structure(), &uniforms(va));
        assert_eq!((ran.out, ran.read), ([0; 4], vec![]), "{va:#x}");
    }
    // And over the edge between a page that maps and one that does not.
    for va in (VA + 2 * PAGE - 48..VA + 2 * PAGE).chain(VA - 48..VA) {
        let ran = run(structure(), &uniforms(va));
        assert_eq!(ran.out, structure_at(va), "{va:#x}");
    }
}

#[test]
fn a_base_that_changes_between_two_loads_is_read_again() {
    // r4_r5 is the base, then the low word of it changes.
    let base = Base(Kind::Reg, 8);
    let low = VA as u32;
    let ran = run(
        vec![
            ldimm(4, low),
            ldimm(5, (VA >> 32) as u32),
            load(0, base, 1, "i32", 1),
            load(1, base, 2, "i32", 1),
            ldimm(4, low + 256),
            load(2, base, 1, "i32", 1),
            load(3, base, 2, "i32", 1),
        ],
        &[],
    );
    let want = [4, 8, 260, 264].map(|k| word(VA + k));
    assert_eq!((ran.out, ran.read), (want, vec![4, 8, 260, 264]));
}

#[test]
fn a_load_over_its_own_base_is_the_last_of_its_base() {
    // The words at VA + 512 are the address VA + 256, and the second load
    // puts them into the base.
    let base = Base(Kind::Reg, 8);
    let to = VA + 256;
    let mut main = vec![
        ldimm(4, VA as u32),
        ldimm(5, (VA >> 32) as u32),
        ldimm(6, to as u32),
        ldimm(7, (to >> 32) as u32),
        store(6, base, 128),
        store(7, base, 129),
    ];
    main.push(load(0, base, 1, "i32", 1));
    main.push(load(4, base, 128, "i32", 3));
    main.push(load(1, base, 1, "i32", 3));
    main.push(ldimm(3, 0));
    let ran = run(main, &[]);
    assert_eq!(ran.out, [word(VA + 4), word(to + 4), word(to + 8), 0]);
}

/// `store r{from}, base, index, i32, x`.
fn store(from: i64, to: Base, index: i64) -> Instr {
    // store r1, dr2, r0.sx, i32, x, a
    let mut ins = one("4509040400c01200");
    ins.srcs[0].value = 2 * from;
    (ins.srcs[1].kind, ins.srcs[1].value) = (to.0, to.1);
    ins.srcs[2] = Operand::immediate(index as u32);
    ins
}

#[test]
fn a_load_behind_a_store_reads_what_it_stored() {
    let ran = run(
        vec![
            ldimm(4, 0x1234_5678),
            load(0, U0, 1, "i32", 1),
            load(1, U0, 2, "i32", 1),
            store(4, U0, 2),
            load(2, U0, 1, "i32", 1),
            load(3, U0, 2, "i32", 1),
        ],
        &uniforms(VA),
    );
    let (a, b) = (word(VA + 4), word(VA + 8));
    assert_eq!(ran.out, [a, b, a, 0x1234_5678]);
}

#[test]
fn a_load_behind_a_branch_that_is_not_taken_reads_nothing() {
    // The loads of words 5 and 6 are in the branch, those of 1 and 2 around it.
    let program = |test: u32| {
        vec![
            ldimm(0, 0),
            ldimm(6, test),
            ldimm(3, 7),
            load(1, U0, 1, "i32", 1),
            if_zero(6),
            load(2, U0, 5, "i32", 1),
            load(3, U0, 6, "i32", 1),
            pop(),
            load(2, U0, 2, "i32", 1),
        ]
    };
    let mut ran = run(program(1), &uniforms(VA));
    ran.read.sort_unstable();
    assert_eq!(ran.out[1..], [word(VA + 4), word(VA + 8), 7]);
    assert_eq!(ran.read, [4, 8]);
    let ran = run(program(0), &uniforms(VA));
    assert_eq!(ran.out[1..], [4, 8, 24].map(|k| word(VA + k)));
}

#[test]
fn each_format_and_mask_reads_its_own_bytes() {
    // Members of 8, 16 and 32 bits with holes in their masks.
    let main = || vec![load(0, U0, 5, "i8", 0b1010), load(2, U0, 6, "i16", 0b1001)];
    for va in VA + 32..VA + 40 {
        let ran = run(main(), &uniforms(va));
        let want = [
            word(va + 6) & 0xff,
            word(va + 8) & 0xff,
            word(va + 12) & 0xffff,
            word(va + 18) & 0xffff,
        ];
        assert_eq!(ran.out, want, "{va:#x}");
    }
}

#[test]
fn a_group_is_of_at_most_32_words_and_ends_at_what_may_order_memory() {
    let sizes = |run: &[Instr]| {
        let g = groups(run.iter());
        let mut sizes: Vec<u32> = g.groups.iter().map(|g| g.words.count_ones()).collect();
        sizes.sort_unstable();
        (sizes, g.members.len())
    };
    let word = |k: i64| load(0, U0, k, "i32", 1);
    assert_eq!(sizes(&[word(0), word(31)]), (vec![2], 2));
    assert_eq!(sizes(&[word(0), word(32)]), (vec![], 0));
    // `pixwait` gives the order of two threads at one pixel.
    let wait = one("480c0000");
    assert_eq!(sizes(&[word(0), wait, word(1)]), (vec![], 0));
    assert_eq!(sizes(&[word(0), one("8800"), word(1)]), (vec![], 0));
    // A memory barrier.
    assert_eq!(sizes(&[word(0), one("f596"), word(1)]), (vec![], 0));
    // A base of its own is a group of its own.
    let other = |k: i64| load(0, Base(Kind::Uniform, 4), k, "i32", 1);
    let two = [word(0), other(0), word(1), other(1), other(2)];
    assert_eq!(sizes(&two), (vec![2, 3], 5));
}

#[test]
fn a_memory_barrier_is_between_the_reads_of_the_loads_around_it() {
    // `store`, then the device-wide sequence of barriers between two pairs.
    let fence = ["f596", "f533", "f59a", "f59e", "f503", "f599", "f59d"].map(one);
    let mut main = vec![load(0, U0, 1, "i32", 1), load(1, U0, 2, "i32", 1)];
    main.extend(fence);
    main.extend([load(2, U0, 1, "i32", 1), load(3, U0, 2, "i32", 1)]);
    let g = groups(main.iter());
    assert_eq!(g.groups.len(), 2);
    let ran = run(main, &uniforms(VA));
    // Each pair reads the memory for itself.
    assert_eq!(ran.read, [4, 8, 4, 8]);
    let (a, b) = (word(VA + 4), word(VA + 8));
    assert_eq!(ran.out, [a, b, a, b]);
}

#[test]
fn an_element_alone_is_read_from_one_word_unless_it_is_in_two() {
    // One element at the index in r8, of 1, 2 or 4 bytes, at each place in a
    // word, in the page and over its edges, mapped and not.
    let near = |va: u64| va - 5..va + 5;
    let places = near(VA + 64)
        .chain(near(VA + PAGE))
        .chain(near(VA))
        .chain(near(VA + 2 * PAGE));
    for va in places {
        for (f, size) in [("i8", 1), ("i16", 2), ("i32", 4)] {
            let mut ins = load(0, U0, 0, f, 1);
            ins.srcs[1] = Operand {
                value: 16,
                ..one("0541000e00c8f200").srcs[1]
            };
            let zeros = (1..4).map(|r| ldimm(r, 0));
            let main = std::iter::once(ldimm(8, 3)).chain(zeros).chain([ins]);
            let ran = run(main.collect(), &uniforms(va - 3 * size));
            let mask = u32::MAX >> (32 - 8 * size);
            assert_eq!(ran.out, [word(va) & mask, 0, 0, 0], "{va:#x} {f}");
            let mapped = |a: &u64| (VA..VA + 2 * PAGE).contains(a);
            let mut want: Vec<u64> = vec![va & !3, (va + size - 1) & !3];
            want.dedup();
            want.retain(mapped);
            let want: Vec<u64> = want.iter().map(|a| a - VA).collect();
            assert_eq!(ran.read, want, "{va:#x} {f}");
        }
    }
}
