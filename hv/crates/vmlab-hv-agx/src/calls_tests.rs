//! Tests of functions (card #3483), with shaders of our own. Each kernel is
//! run by the executor of the crate and compared with the function that it
//! computes.

use std::collections::HashMap;

use super::*;
use crate::exec::{self, DeviceMemory, Grid};
use crate::isa::decode_one;
use crate::program::{Program, ProgramError, RunDecoder, decode_run};
use crate::translate::{
    Bindings, CALL_KEY, CALL_MISSED, Computed, DRAW_STATUS_BYTES, DRAW_STATUS_CALL, PAGE,
    PROBE_BYTES, PROBE_SLOTS_AT, PUSH_DRAW_STATUS, PUSH_KERNEL_PROBE, PUSH_PROBE, PUSH_STATUS,
    Stage, TABLE_SECOND, TABLE_TOP, Translation, UNCALLED, translate, translate_every_copy,
};

/// Where the code is, and the page that the kernels write.
const BASE: u32 = 0x4000;
const OUT: u64 = 0x10_0000_0000;
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE: u64 = 0x4000_0000;
const STATUS: u64 = 0x5000_0000;
const PROBE: u64 = 0x6000_0000;
const UNWRITTEN: u32 = 0xdead_beef;
const THREADS: u32 = 16;

const STOP: [u8; 2] = [0x88, 0];
const POP1: [u8; 6] = [0x52, 0x0e, 0, 0, 0, 0];

/// `ldimm r<d>, <bits>`.
fn ldimm(d: u8, bits: u32) -> Vec<u8> {
    let mut code = vec![0x62, 1 | (4 * d)];
    code.extend(bits.to_le_bytes());
    code
}

/// `mov r<d>, r<s>`.
fn mov(d: u8, s: u8) -> Vec<u8> {
    vec![0x7e, 1 | (4 * d), 0x40 | (2 * s), 0x0a, 0x80, 0]
}

/// `iadd r<d>, r<a>, r<b>`, with `b` below 8.
fn add(d: u8, a: u8, b: u8) -> Vec<u8> {
    let (first, second) = (0xc0 | (2 * a), ((2 * b) << 4) | 6);
    vec![0x8e, 1 | (4 * d), first, second, 0x6c, 0, 0, 0]
}

/// `if r<r>l, 0, 1, seq`.
fn if_zero(r: u8) -> Vec<u8> {
    vec![0x52, 0x88, 0x40 | (2 * r), 0, 0, 0]
}

/// `while r<r>l, 0, 1, nseq`.
fn while_not_zero(r: u8) -> Vec<u8> {
    vec![0x52, 0x8d, 0x40 | (2 * r), 0, 0, 0]
}

/// A jump or a call to a place `by` bytes on.
fn jump_by(op: u8, by: i32) -> Vec<u8> {
    let mut code = vec![op, 0xc0];
    code.extend(by.to_le_bytes());
    code
}

fn ret(r: u8) -> Vec<u8> {
    vec![0x14, 2 * r]
}

/// `call r<r>`, then the `jmp_incomplete` back to it.
fn call_register(r: u8) -> Vec<u8> {
    vec![0x04, 2 * r, 0, 0, 0xfe, 0]
}

/// `stack_load` or `stack_store` of the 32-bit register `r` at byte `at`
/// from the top.
fn stack(load: bool, r: u8, at: i16) -> Vec<u8> {
    let o = u64::from(at as u16);
    let raw: u64 = if load { 0x35 } else { 0xb5 }
        | 2 << 8
        | u64::from(2 * r) << 10
        | (o & 0xf) << 20
        | 1 << 24
        | 1 << 26
        | ((o >> 4) & 0xf) << 32
        | 1 << 46
        | 1 << 47
        | 1 << 49
        | 1 << 52
        | (o >> 8) << 56;
    raw.to_le_bytes().to_vec()
}

fn adjust(words: i16) -> Vec<u8> {
    let o = u64::from(words as u16);
    let raw: u64 = 0xb5
        | 1 << 16
        | (o & 0xf) << 20
        | 1 << 24
        | 1 << 26
        | ((o >> 4) & 0xf) << 32
        | 1 << 37
        | 1 << 47
        | (o >> 8) << 56;
    raw.to_le_bytes().to_vec()
}

/// `mov r0, thread_in_grid_x`.
const THREAD: [u8; 4] = [0xf2, 0x01, 0x10, 0x04];

/// A piece of code: bytes, or a call to a label.
enum Piece {
    Code(Vec<u8>),
    Call(&'static str),
}
use Piece::{Call, Code};

/// Code in one run from [`BASE`]: the functions, by their labels, and the
/// main part last.
struct Text {
    bytes: Vec<u8>,
    labels: HashMap<&'static str, u32>,
}

fn assemble(parts: Vec<(&'static str, Vec<Piece>)>) -> Text {
    let size = |p: &Piece| match p {
        Code(c) => c.len(),
        Call(_) => 6,
    };
    let mut labels = HashMap::new();
    let mut at = 0;
    for (name, pieces) in &parts {
        labels.insert(*name, BASE + at as u32);
        at += pieces.iter().map(size).sum::<usize>();
    }
    let mut bytes = Vec::new();
    for piece in parts.into_iter().flat_map(|(_, p)| p) {
        match piece {
            Code(c) => bytes.extend(c),
            Call(to) => {
                let here = BASE + bytes.len() as u32;
                bytes.extend(jump_by(0x10, labels[to] as i32 - here as i32));
            }
        }
    }
    Text { bytes, labels }
}

impl Text {
    fn at(&self, address: u32) -> &[u8] {
        &self.bytes[(address - BASE) as usize..]
    }

    fn main(&self) -> Vec<Instr> {
        decode_run(self.at(self.labels["main"]), "main").unwrap()
    }

    fn functions(&self) -> Functions {
        self.labels
            .iter()
            .filter(|(name, _)| **name != "main")
            .map(|(name, at)| {
                let code = RunDecoder::function().decode(self.at(*at), "function");
                (*at, code.unwrap_or_else(|e| panic!("{name}: {e}")))
            })
            .collect()
    }

    fn place(&self) -> Result<Vec<Instr>, CallError> {
        place(self.main(), self.labels["main"], &self.functions(), &[])
    }

    /// The main part, whose calls through a register reach the functions
    /// `chosen`, by their labels.
    fn choose(&self, chosen: &[&str]) -> Result<Vec<Instr>, CallError> {
        let chosen: Vec<u32> = chosen.iter().map(|n| self.labels[n]).collect();
        place(self.main(), self.labels["main"], &self.functions(), &chosen)
    }
}

struct Memory(HashMap<u64, u32>);

impl DeviceMemory for Memory {
    fn read(&self, a: u64) -> Option<u32> {
        let second = TABLE + 8 * TABLE_TOP;
        let half = |e: u64| {
            if a & 7 == 0 {
                e as u32
            } else {
                (e >> 32) as u32
            }
        };
        if a & !7 == TABLE + 8 * ((OUT >> 25) & (TABLE_TOP - 1)) {
            return Some(half(second));
        }
        if a & !7 == second + 8 * ((OUT >> 14) & (TABLE_SECOND - 1)) {
            return Some(half(DEVICE));
        }
        let table = TABLE..second + 8 * TABLE_SECOND;
        if table.contains(&a) || (ZERO..ZERO + 16).contains(&a) {
            return Some(0);
        }
        self.0.get(&a).copied()
    }

    fn write(&mut self, a: u64, v: u32) -> bool {
        self.0.get_mut(&a).map(|w| *w = v).is_some()
    }
}

/// The first words of `OUT` after 16 threads in groups of 8 ran `main`.
fn run(main: Vec<Instr>) -> Vec<u32> {
    let (out, status, _) = launch(main, Computed::Refused);
    assert_eq!(status, 0);
    out
}

/// What 16 threads leave that run `main` ([`launch_of`]).
fn launch(main: Vec<Instr>, computed: Computed) -> (Vec<u32>, u32, Vec<u64>) {
    launch_of(THREADS, main, computed)
}

/// What `threads` threads in groups of 8 leave that run `main`: the first
/// words of `OUT`, the status word, and the sorted keys of the probe's set.
fn launch_of(threads: u32, main: Vec<Instr>, computed: Computed) -> (Vec<u32>, u32, Vec<u64>) {
    let program = Program {
        preamble: None,
        main,
    };
    let local = [8, 1, 1];
    let bindings = Bindings {
        local_size: local,
        computed,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    execute(threads, &t)
}

/// What `threads` threads leave that run the kernel `t` ([`launch_of`]).
fn execute(threads: u32, t: &Translation) -> (Vec<u32>, u32, Vec<u64>) {
    let local = [8, 1, 1];
    let mut memory = Memory((0..PAGE / 4).map(|i| (DEVICE + 4 * i, UNWRITTEN)).collect());
    memory.0.insert(STATUS, 0);
    memory
        .0
        .extend((0..PROBE_BYTES / 4).map(|i| (PROBE + 4 * i, 0)));
    let mut push = vec![TABLE as u32, 0, ZERO as u32, 0];
    for g in [threads, 1, 1] {
        push.extend([g, 0]);
    }
    push.extend([u32::MAX, u32::MAX]);
    push.resize(t.interface.push_bytes as usize / 4, 0);
    push.resize(push.len().max(PUSH_KERNEL_PROBE as usize / 4 + 2), 0);
    push[PUSH_STATUS as usize / 4] = STATUS as u32;
    push[PUSH_KERNEL_PROBE as usize / 4] = PROBE as u32;
    let grid = Grid {
        groups: [threads.div_ceil(local[0]), 1, 1],
        local,
        limit: None,
    };
    exec::dispatch(&t.spirv, &grid, &[], &push, &mut memory).unwrap();
    let out = (0..u64::from(THREADS) + 1).map(|i| memory.0[&(DEVICE + 4 * i)]);
    let word = |a: u64| u64::from(memory.0[&a]);
    let mut keys: Vec<u64> = (PROBE_SLOTS_AT..PROBE_BYTES)
        .step_by(8)
        .map(|at| word(PROBE + at) | word(PROBE + at + 4) << 32)
        .filter(|k| *k != 0)
        .collect();
    keys.sort_unstable();
    (out.collect(), memory.0[&STATUS], keys)
}

/// The start of a main part: the stack, the thread in `r10` and in `r4`, and
/// `r0`, whose low half counts the pops, at 0.
fn start(words: i16) -> Piece {
    let parts = [
        adjust(words),
        THREAD.to_vec(),
        mov(10, 0),
        mov(4, 0),
        ldimm(0, 0),
    ];
    Code(parts.concat())
}

/// The end of a main part: `OUT[thread] = r4`.
fn end() -> Piece {
    let store = vec![0x45, 0x09, 0x04, 0x04, 0x00, 0xc0, 0x12, 0x00];
    let parts = [
        mov(0, 10),
        mov(1, 4),
        ldimm(2, OUT as u32),
        ldimm(3, (OUT >> 32) as u32),
        store,
        STOP.to_vec(),
    ];
    Code(parts.concat())
}

/// `g(x) = 2x`, and `f(x)`, which adds `r5` to `x` three times in a loop,
/// calls `g`, and adds what it kept on the stack: `3(x + 3 r5)`. `f` keeps its
/// return address on the stack, and leaves `x + 3 r5` in `r5`.
fn functions() -> Vec<(&'static str, Vec<Piece>)> {
    let pass = [add(4, 4, 5), add(7, 7, 6), while_not_zero(7)].concat();
    let back = -(pass.len() as i32);
    let first = [
        adjust(8),
        stack(false, 1, -4),
        ldimm(7, 3),
        ldimm(6, u32::MAX),
        // The selection of the loop, which every thread enters.
        ldimm(8, 0),
        if_zero(8),
        pass,
        jump_by(0x00, back),
        POP1.to_vec(),
        stack(false, 4, -8),
    ];
    let last = [
        stack(true, 1, -4),
        stack(true, 5, -8),
        add(4, 4, 5),
        adjust(-8),
        ret(1),
    ];
    vec![
        ("g", vec![Code([add(4, 4, 4), ret(1)].concat())]),
        (
            "f",
            vec![Code(first.concat()), Call("g"), Code(last.concat())],
        ),
    ]
}

#[test]
fn the_encoders_write_what_the_table_reads() {
    let line = |b: Vec<u8>| {
        let i = decode_one(&b, 0).unwrap();
        assert_eq!(i.len(), b.len());
        i.disasm(0)[28..].trim().replace(['^', '$'], "")
    };
    assert_eq!(line(mov(10, 4)), "mov      r10, r4");
    assert_eq!(line(add(4, 10, 5)), "iadd     r4, r10.sx, r5.sx");
    assert_eq!(line(if_zero(10)), "if       r10l, 0, 1, seq");
    assert_eq!(line(while_not_zero(7)), "while    r7l, 0, 1, nseq");
    assert_eq!(line(jump_by(0x10, -20)), "call     -20");
    assert_eq!(line(ret(1)), "ret      r1");
    assert_eq!(line(stack(false, 1, -4)), "stack_store r1, -4, i32, x, a");
    assert_eq!(line(adjust(-8)), "stack_adjust -8");
}

/// The main part calls `f` in every thread and once more in thread 0 alone,
/// and keeps the thread's number in its own frame meanwhile.
#[test]
fn calls_inside_calls_with_a_stack_and_a_loop_compute_what_they_say() {
    let mut parts = functions();
    parts.push((
        "main",
        vec![
            start(16),
            Code([stack(false, 10, -8), ldimm(5, 5)].concat()),
            Call("f"),
            Code(if_zero(10)),
            Call("f"),
            Code([POP1.to_vec(), stack(true, 5, -8), add(4, 4, 5)].concat()),
            end(),
        ],
    ));
    let got = run(assemble(parts).place().unwrap());
    let f = |x: u32, r5: u32| 3 * (x + 3 * r5);
    for i in 0..THREADS {
        let once = f(i, 5);
        let want = if i == 0 { f(once, i + 15) } else { once };
        assert_eq!(got[i as usize], want + i, "thread {i}");
    }
    assert_eq!(got[THREADS as usize], UNWRITTEN);
}

/// A thread group barrier: a kernel with one keeps its threads together, so
/// it does not save them, and its functions may be shared.
const BARRIER: [u8; 2] = [0x68, 0];
/// The adds at the start of the function `long` of [`long_functions`].
const LONG: u32 = 600;

/// [`functions`], and `long(x) = f(x + LONG r5)`, with a frame of its own.
fn long_functions() -> Vec<(&'static str, Vec<Piece>)> {
    let mut parts = functions();
    let adds = add(4, 4, 5).repeat(LONG as usize);
    parts.push((
        "long",
        vec![
            Code([adjust(8), stack(false, 1, -4), adds].concat()),
            Call("f"),
            Code([stack(true, 1, -4), adjust(-8), ret(1)].concat()),
        ],
    ));
    parts
}

/// What `long` leaves in `r4` and `r5`.
fn long(x: u32, r5: u32) -> (u32, u32) {
    let kept = x
        .wrapping_add(r5.wrapping_mul(LONG))
        .wrapping_add(r5.wrapping_mul(3));
    (kept.wrapping_mul(3), kept)
}

/// The two forms of the kernel `main` leave the same, and the one with its
/// functions once has fewer than `part` hundredths of the other's words.
fn same_in_both_forms(main: Vec<Instr>, part: usize) -> Vec<u32> {
    let program = Program {
        preamble: None,
        main,
    };
    let bindings = Bindings {
        local_size: [8, 1, 1],
        ..Bindings::default()
    };
    let once = translate(&program, Stage::Kernel, &bindings).unwrap();
    let each = translate_every_copy(&program, Stage::Kernel, &bindings).unwrap();
    let (words, all) = (once.spirv.len(), each.spirv.len());
    assert!(words * 100 < all * part, "{words} words of {all}");
    let got = execute(THREADS, &once);
    assert_eq!(got, execute(THREADS, &each));
    assert_eq!(got.1, 0);
    got.0
}

/// G2120: a long function that is called four times is in the module once.
/// Each call has its own argument, and the third is made by thread 0 alone.
#[test]
fn a_long_function_is_in_the_module_once() {
    let mut parts = long_functions();
    parts.push((
        "main",
        vec![
            start(16),
            Code([BARRIER.to_vec(), stack(false, 10, -8), ldimm(5, 5)].concat()),
            Call("long"),
            Code(ldimm(5, 7)),
            Call("long"),
            Code(if_zero(10)),
            Call("long"),
            Code([POP1.to_vec(), add(4, 4, 5)].concat()),
            Call("long"),
            Code([stack(true, 5, -8), add(4, 4, 5)].concat()),
            end(),
        ],
    ));
    let got = same_in_both_forms(assemble(parts).place().unwrap(), 40);
    for i in 0..THREADS {
        let (x, _) = long(i, 5);
        let (mut x, mut r5) = long(x, 7);
        if i == 0 {
            (x, r5) = long(x, r5);
        }
        let (x, _) = long(x.wrapping_add(r5), r5);
        assert_eq!(got[i as usize], x.wrapping_add(i), "thread {i}");
    }
}

/// The calls may all be in one loop of the program, and a shared function may
/// call another one several times.
#[test]
fn long_functions_inside_loops_and_functions_are_in_the_module_once() {
    let mut parts = long_functions();
    parts.push((
        "outer",
        vec![
            Code([adjust(8), stack(false, 1, -8)].concat()),
            Call("long"),
            Code(add(4, 4, 4)),
            Call("long"),
            Code(ldimm(5, 11)),
            Call("long"),
            Code([stack(true, 1, -8), adjust(-8), ret(1)].concat()),
        ],
    ));
    // Three passes with two calls of `outer`; `r9` counts them, and `r3` is
    // -1.
    let ahead = [
        BARRIER.to_vec(),
        ldimm(5, 5),
        ldimm(9, 3),
        ldimm(3, u32::MAX),
        ldimm(8, 0),
        if_zero(8),
    ];
    let again = [add(9, 9, 3), while_not_zero(9)].concat();
    let between = ldimm(5, 3);
    let pass = 2 * 6 + between.len() + again.len();
    parts.push((
        "main",
        vec![
            start(32),
            Code(ahead.concat()),
            Call("outer"),
            Code(between),
            Call("outer"),
            Code([again, jump_by(0x00, -(pass as i32)), POP1.to_vec()].concat()),
            end(),
        ],
    ));
    let got = same_in_both_forms(assemble(parts).place().unwrap(), 35);
    let outer = |x: u32, r5: u32| {
        let (x, r5) = long(x, r5);
        let (x, _) = long(x.wrapping_mul(2), r5);
        long(x, 11)
    };
    for i in 0..THREADS {
        let (mut x, mut r5) = (i, 5);
        for _ in 0..3 {
            (x, _) = outer(x, r5);
            (x, r5) = outer(x, 3);
        }
        assert_eq!(got[i as usize], x, "thread {i}");
    }
}

/// The same functions at another address, with the same distance from the
/// main part, make the same program: the cache of the device relies on it.
#[test]
fn the_program_does_not_depend_on_its_address() {
    let mut parts = functions();
    parts.push(("main", vec![start(16), Code(ldimm(5, 5)), Call("f"), end()]));
    let text = assemble(parts);
    let moved: Functions = text
        .functions()
        .into_iter()
        .map(|(at, code)| (at + 0x100, code))
        .collect();
    let there = place(text.main(), text.labels["main"] + 0x100, &moved, &[]);
    assert_eq!(there.unwrap(), text.place().unwrap());
}

/// The main part keeps the thread's number above the top of its stack over a
/// call of `f`, which has a frame there too, but not at that place. `h` moves
/// the top and finds the number below it.
#[test]
fn a_place_above_the_top_of_the_stack_is_kept_over_a_call() {
    let mut parts = functions();
    let h = [
        adjust(4),
        stack(true, 5, -12),
        add(4, 4, 5),
        adjust(-4),
        ret(1),
    ];
    parts.push(("h", vec![Code(h.concat())]));
    parts.push((
        "main",
        vec![
            start(16),
            Code([stack(false, 10, 4), ldimm(5, 5)].concat()),
            Call("f"),
            Call("h"),
            Code([stack(true, 5, 4), add(4, 4, 5)].concat()),
            end(),
        ],
    ));
    let got = run(assemble(parts).place().unwrap());
    for i in 0..THREADS {
        assert_eq!(got[i as usize], 3 * (i + 15) + 2 * i, "thread {i}");
    }
}

#[test]
fn code_without_a_call_is_not_changed() {
    let main = assemble(vec![("main", vec![start(16), end()])]).main();
    let placed = place(main.clone(), BASE, &Functions::new(), &[]).unwrap();
    assert_eq!(placed, main);
}

/// Why `main`, which calls `f` once with a stack of 16 words, is refused.
fn refusal(f: Vec<Piece>) -> String {
    let main = vec![start(16), Call("f"), end()];
    let text = assemble(vec![("f", f), ("main", main)]);
    text.place().unwrap_err().to_string()
}

#[test]
fn a_function_that_does_not_go_back_to_its_caller_is_refused_by_name() {
    let other = "a return to another address than that after its call";
    // The register of the return address overwritten, another register, and
    // one that holds it only in the threads of a condition.
    assert!(refusal(vec![Code([ldimm(1, 0x40), ret(1)].concat())]).contains(other));
    assert!(refusal(vec![Code(ret(3))]).contains(other));
    let some = [if_zero(10), mov(3, 1), POP1.to_vec(), ret(3)].concat();
    assert!(refusal(vec![Code(some)]).contains(other));
    // Its place on the stack overwritten, also in part.
    let kept = |at| {
        [
            stack(false, 1, -4),
            stack(false, 4, at),
            stack(true, 3, -4),
            ret(3),
        ]
        .concat()
    };
    assert!(refusal(vec![Code(kept(-4))]).contains(other));
    assert!(refusal(vec![Code(kept(-6))]).contains(other));
    let text = assemble(vec![
        ("f", vec![Code(kept(-8))]),
        ("main", vec![start(16), Call("f"), end()]),
    ]);
    assert!(text.place().is_ok());
    // The caller's frame is left moved.
    let moved = refusal(vec![Code([adjust(8), ret(1)].concat())]);
    assert!(
        moved.contains("another stack than its caller had"),
        "{moved}"
    );
}

#[test]
fn calls_past_the_limits_are_refused_by_name() {
    let own = refusal(vec![Call("f"), Code(ret(1))]);
    assert!(own.contains("calls itself"), "{own}");
    // Two functions that call each other.
    let text = assemble(vec![
        ("f", vec![Call("g"), Code(ret(1))]),
        ("g", vec![Call("f"), Code(ret(1))]),
        ("main", vec![start(16), Call("f"), end()]),
    ]);
    let e = text.place().unwrap_err().to_string();
    assert!(e.contains("calls itself"), "{e}");

    // A chain of functions: each saves its return address in a register.
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let chain = |n: usize| {
        let mut parts: Vec<(&'static str, Vec<Piece>)> = (0..n)
            .map(|k| {
                let kept = 12 + k as u8;
                let mut code = vec![Code(mov(kept, 1))];
                code.extend(names[..n].get(k + 1).map(|next| Call(next)));
                code.push(Code(ret(kept)));
                (names[k], code)
            })
            .collect();
        parts.push(("main", vec![start(16), Call("a"), end()]));
        assemble(parts).place()
    };
    assert!(chain(MAX_DEPTH).is_ok());
    let e = chain(MAX_DEPTH + 1).unwrap_err().to_string();
    assert!(e.contains("calls inside one another"), "{e}");

    // Calls that double the code at each level.
    let mut parts = vec![("a", vec![Code([mov(4, 4).repeat(0x400), ret(1)].concat())])];
    for k in 1..7u8 {
        let (below, kept) = (names[k as usize - 1], 12 + k);
        let calls = (0..4).map(|_| Call(below));
        let code = std::iter::once(Code(mov(kept, 1)))
            .chain(calls)
            .chain([Code(ret(kept))]);
        parts.push((names[k as usize], code.collect()));
    }
    parts.push(("main", vec![start(16), Call("g"), end()]));
    let e = assemble(parts).place().unwrap_err().to_string();
    assert!(e.contains("bytes of code with the functions"), "{e}");

    // A function that leaves nothing in the program, 40000 times.
    let main = [
        vec![start(16)],
        vec![Call("g"), Call("g"), Call("g"), Call("g")],
        vec![end()],
    ];
    let calls = std::iter::once(Code(mov(12, 1))).chain((0..10_000).map(|_| Call("f")));
    let text = assemble(vec![
        ("f", vec![Code([adjust(0).repeat(8000), ret(1)].concat())]),
        ("g", calls.chain([Code(ret(12))]).collect()),
        ("main", main.into_iter().flatten().collect()),
    ]);
    let functions = text.functions();
    let mut p = Placer::new(&functions, &[]);
    let e = p.body(&text.main(), text.labels["main"], None);
    assert!(
        e.unwrap_err()
            .to_string()
            .contains("bytes of code with the functions")
    );
    // It is refused as soon as the limit is reached, not at the end.
    assert!(p.walked < 2 * MAX_PLACED_BYTES, "{:#x}", p.walked);

    let deep = refusal(vec![Code(
        [adjust(0x4000), adjust(-0x4000), ret(1)].concat(),
    )]);
    assert!(deep.contains("words, outside 0 to"), "{deep}");
    let below = refusal(vec![Code([stack(true, 5, -100), ret(1)].concat())]);
    assert!(below.contains("an access outside the stack"), "{below}");
    let above = refusal(vec![Code([stack(true, 5, 0x7000), ret(1)].concat())]);
    assert!(above.contains("an access outside the stack"), "{above}");
}

#[test]
fn a_call_or_a_jump_to_no_code_of_the_program_is_refused_by_name() {
    // Below address 0.
    let far = [jump_by(0x10, i32::MIN), STOP.to_vec()].concat();
    let main = decode_run(&far, "main").unwrap();
    let e = targets(&main, BASE).unwrap_err().to_string();
    assert!(e.contains("outside the code of the guest"), "{e}");
    let near = decode_run(&[jump_by(0x10, 0x40), STOP.to_vec()].concat(), "main").unwrap();
    assert_eq!(targets(&near, BASE), Ok(vec![BASE + 0x40]));
    let e = place(near, BASE, &Functions::new(), &[])
        .unwrap_err()
        .to_string();
    assert!(e.contains("no function was read"), "{e}");
    let out = refusal(vec![Code([jump_by(0x20, 0x200), ret(1)].concat())]);
    assert!(out.contains("a jump out of its function"), "{out}");
}

/// A `stop` under no condition would end the thread in the middle of the
/// caller, and code with no return has no end.
#[test]
fn a_function_without_a_return_is_refused_by_name() {
    let code = [mov(4, 4), STOP.to_vec(), ret(1)].concat();
    assert_eq!(
        RunDecoder::function().decode(&code, "function"),
        Err(ProgramError::NoReturn { part: "function" })
    );
    assert_eq!(
        RunDecoder::function().decode(&mov(4, 4), "function"),
        Err(ProgramError::NoStop { part: "function" })
    );
}

/// `double(x) = 2x` and `more(x) = x + 7`, and a main part of two steps: the
/// first calls `more` in every thread, and the second `double` in thread 0 and
/// `more` in the others. Each function changes the register of the call.
fn steps() -> Text {
    let double = [add(4, 4, 4), ldimm(12, 0), ret(1)].concat();
    let more = [ldimm(5, 7), add(4, 4, 5), ldimm(12, 0), ret(1)].concat();
    let (first, second) = (BASE, BASE + double.len() as u32);
    let calls = [
        ldimm(12, second),
        call_register(12),
        ldimm(12, second),
        if_zero(10),
        ldimm(12, first),
        POP1.to_vec(),
        call_register(12),
    ];
    let text = assemble(vec![
        ("double", vec![Code(double)]),
        ("more", vec![Code(more)]),
        ("main", vec![start(16), Code(calls.concat()), end()]),
    ]);
    assert_eq!(
        (text.labels["double"], text.labels["more"]),
        (first, second)
    );
    text
}

#[test]
fn a_call_through_a_register_reaches_the_function_that_each_thread_names() {
    let text = steps();
    let line = |b: &[u8]| decode_one(b, 0).unwrap();
    assert_eq!(line(&call_register(12)).op, Op::CallReg);
    assert_eq!(line(&call_register(12)[2..]).op, Op::JmpIncomplete);
    let want = |i: u32| if i == 0 { 14 } else { i + 14 };
    for chosen in [["double", "more"], ["more", "double"]] {
        let got = run(text.choose(&chosen).unwrap());
        for i in 0..THREADS {
            assert_eq!(got[i as usize], want(i), "thread {i}");
        }
    }
}

/// A thread that calls a function which the program does not have ends
/// there, and says so. The other threads end as they would.
#[test]
fn a_thread_that_calls_an_unknown_function_ends_and_sets_the_status() {
    let text = steps();
    let (got, status, keys) = launch(text.choose(&["more"]).unwrap(), Computed::Refused);
    assert_eq!((status, keys), (UNCALLED, vec![]));
    assert_eq!(got[0], UNWRITTEN);
    for i in 1..THREADS {
        assert_eq!(got[i as usize], i + 14, "thread {i}");
    }
    let (got, status, _) = launch(text.choose(&[]).unwrap(), Computed::Refused);
    assert_eq!(status, UNCALLED);
    assert!(got.iter().all(|w| *w == UNWRITTEN));
}

/// The probe names each address that a thread calls, those of no function
/// of the program with a mark, and writes nothing else.
#[test]
fn the_probe_names_the_functions_that_the_threads_call() {
    let text = steps();
    let key = |name: &str| CALL_KEY | u64::from(text.labels[name]);
    let probe = |chosen: &[&str]| launch(text.choose(chosen).unwrap(), Computed::Probe);
    let (got, status, keys) = probe(&[]);
    assert_eq!(status, 0);
    assert!(got.iter().all(|w| *w == UNWRITTEN));
    let missed = |name: &str| key(name) | CALL_MISSED;
    assert_eq!(keys, [key("more"), missed("more")]);
    let (.., keys) = probe(&["more"]);
    assert_eq!(keys, [key("double"), key("more"), missed("double")]);
    let (.., keys) = probe(&["double", "more"]);
    assert_eq!(keys, [key("double"), key("more")]);
}

/// The rest of the last group is no thread, and its registers name nothing:
/// also with a barrier, where the kernel runs it too.
#[test]
fn the_probe_names_what_the_threads_of_the_grid_call_and_no_more() {
    let barrier = vec![0x68, 0];
    assert_eq!(decode_one(&barrier, 0).unwrap().op, Op::Barrier);
    for (threads, wait) in [(12, vec![]), (12, barrier.clone()), (5, barrier)] {
        // Each thread calls its own number.
        let code = [mov(12, 10), wait, call_register(12)].concat();
        let main = assemble(vec![("main", vec![start(16), Code(code), end()])]);
        let main = main.choose(&[]).unwrap();
        let (.., keys) = launch_of(threads, main.clone(), Computed::Probe);
        let of = |bits: u64| (0..u64::from(threads)).map(move |i| bits | i);
        let want: Vec<u64> = of(CALL_KEY).chain(of(CALL_KEY | CALL_MISSED)).collect();
        assert_eq!(keys, want, "{threads} threads");
        let (_, status, _) = launch_of(threads, main, Computed::Refused);
        assert_eq!(status, UNCALLED);
    }
}

/// What a call through a register may not do: end elsewhere than right
/// before its own `jmp_incomplete`, stand in a vertex shader, or run a
/// function inside itself, where the thread ends as at an unknown one.
#[test]
fn calls_through_a_register_are_refused_by_name() {
    let refused = |main: Vec<Instr>, stage: Stage| {
        let program = Program {
            preamble: None,
            main,
        };
        let e = translate(&program, stage, &Bindings::default());
        e.unwrap_err().to_string()
    };
    // No probe finds the functions of a vertex shader, or of a program that is
    // no draw's.
    let alone = [ldimm(12, BASE), call_register(12), STOP.to_vec()].concat();
    let alone = assemble(vec![("main", vec![Code(alone)])]);
    for stage in [Stage::Vertex, Stage::Fragment] {
        let e = refused(alone.choose(&[]).unwrap(), stage);
        assert!(e.contains("outside a kernel"), "{e}");
    }
    let mut back = call_register(12);
    back[4] = 0xfc;
    let text = assemble(vec![(
        "main",
        vec![
            start(16),
            Code([vec![0x7e, 0x11, 0x48, 0x0a, 0x80, 0], back].concat()),
            end(),
        ],
    )]);
    let e = refused(text.choose(&[]).unwrap(), Stage::Kernel);
    assert!(e.contains("jmp_incomplete"), "{e}");

    let own = [mov(11, 1), ldimm(12, BASE), call_register(12), ret(11)].concat();
    let text = assemble(vec![
        ("own", vec![Code(own)]),
        (
            "main",
            vec![
                start(16),
                Code([ldimm(12, BASE), call_register(12)].concat()),
                end(),
            ],
        ),
    ]);
    let (_, status, _) = launch(text.choose(&["own"]).unwrap(), Computed::Refused);
    assert_eq!(status, UNCALLED);
}

/// The sides of the square that the fragment shaders below draw, and the bytes
/// from one of their four functions to the next.
const SIDE: u32 = 8;
const EACH: usize = 0x80;
/// The words of `OUT` that the pixels of one row write.
const ROW: u32 = 16;

/// `imadd r<d>, r<a>, r8, r9`.
fn scaled(d: u8, a: u8) -> Vec<u8> {
    let reg = |r: u8| u64::from(2 * r) | 0x240;
    let word = 0x9e
        | u64::from(1 | (4 * d)) << 8
        | reg(a) << 16
        | 1 << 26
        | reg(8) << 28
        | 1 << 38
        | reg(9) << 40
        | 1 << 50;
    word.to_le_bytes().to_vec()
}

/// `dfdx r<d>, r<s>`.
fn slope(d: u8, s: u8) -> Vec<u8> {
    vec![0x0a, 1 | (4 * d), 0x40 | (2 * s), 0x42]
}

/// What `r11` rises by from a pixel to the next, as a float.
const STEP: f32 = 1.0 / 16.0;

/// The number of the function that the pixel calls: four in each quad.
fn number(x: u32, y: u32) -> u32 {
    (x + 2 * y) & 3
}

/// Four functions of `r4`, each at its place, and a main part that calls the
/// one of the pixel's number, from the register `r12`, in `calls`:
/// `2 r4`; the slope of `r11` over the quad; `g` with a frame on the stack
/// (`3 (r4 + 3 r5)`); and one that ends the threads of the first row and adds
/// `r5` in the others.
fn chooser(calls: Vec<u8>) -> Text {
    let ends = [
        if_zero(3),
        STOP.to_vec(),
        POP1.to_vec(),
        add(4, 4, 5),
        ret(1),
    ];
    let four = [
        ("double", vec![Code([add(4, 4, 4), ret(1)].concat())]),
        ("slope", vec![Code([slope(4, 11), ret(1)].concat())]),
        ("f", functions().remove(1).1),
        ("ends", vec![Code(ends.concat())]),
    ];
    let mut parts: Vec<(&'static str, Vec<Piece>)> = Vec::new();
    for (name, mut code) in four {
        let size: usize = code
            .iter()
            .map(|p| match p {
                Code(c) => c.len(),
                Call(_) => 6,
            })
            .sum();
        code.push(Code(vec![0; EACH.checked_sub(size).expect("room")]));
        parts.push((name, code));
    }
    parts.push(functions().remove(0));
    let main = [
        adjust(16),
        // The pixel in `r2` and `r3`, and its number in `r1l`.
        vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04],
        ldimm(1, 0),
        vec![
            0x9e, 0x31, 0x46, 0x26, 0x00, 0x44, 0x06, 0x00, 0x7e, 0x04, 0x03, 0x80, 0x85, 0x00,
        ],
        // The address of its function in `r12`.
        ldimm(8, EACH as u32),
        ldimm(9, BASE),
        scaled(12, 1),
        // `r11`, the bits of the float `1 + x STEP`.
        ldimm(8, (1.0 + STEP).to_bits() - 1.0f32.to_bits()),
        ldimm(9, 1.0f32.to_bits()),
        scaled(11, 2),
        // The place of the pixel in `r10` and `r4`.
        ldimm(8, ROW),
        mov(9, 2),
        scaled(10, 3),
        mov(4, 10),
        ldimm(5, 5),
        ldimm(0, 0),
        calls,
    ];
    parts.push(("main", vec![Code(main.concat()), end()]));
    assemble(parts)
}

const FOUR: [&str; 4] = ["double", "slope", "f", "ends"];

/// What the pixel's function makes of `r4`, or nothing where it ends the
/// thread.
fn called(x: u32, y: u32, r4: u32) -> Option<u32> {
    Some(match number(x, y) {
        0 => 2 * r4,
        1 => STEP.to_bits(),
        2 => 3 * (r4 + 3 * 5),
        _ if y == 0 => return None,
        _ => r4 + 5,
    })
}

/// A fragment shader of a draw with the main part `main`.
fn fragment(main: Vec<Instr>, computed: Computed) -> Translation {
    let program = Program {
        preamble: None,
        main,
    };
    translate(&program, Stage::Fragment, &draw(computed)).unwrap()
}

fn draw(computed: Computed) -> Bindings {
    Bindings {
        computed,
        count_steps: true,
        ..Bindings::default()
    }
}

/// What `pixels` leave that run `t`: the page `OUT`, the word of the status
/// buffer for a call, and the sorted keys of the probe's set.
fn pixels(
    t: &Translation,
    pixels: impl IntoIterator<Item = (u32, u32)>,
) -> (Vec<u32>, u32, Vec<u64>) {
    pixels_with(t, &[0; 32], pixels)
}

/// [`pixels`] with the words of the uniform buffer.
fn pixels_with(
    t: &Translation,
    uniforms: &[u32],
    pixels: impl IntoIterator<Item = (u32, u32)>,
) -> (Vec<u32>, u32, Vec<u64>) {
    let zeros = (STATUS..STATUS + DRAW_STATUS_BYTES)
        .chain(PROBE..PROBE + PROBE_BYTES)
        .step_by(4);
    let mut words: HashMap<u64, u32> = zeros.map(|a| (a, 0)).collect();
    words.extend((0..PAGE / 4).map(|i| (DEVICE + 4 * i, UNWRITTEN)));
    let memory = std::cell::RefCell::new(Memory(words));
    let mut push = [0u32; crate::translate::STEPS_PUSH_BYTES as usize / 4];
    push[0] = TABLE as u32;
    push[2] = ZERO as u32;
    push[PUSH_PROBE as usize / 4] = PROBE as u32;
    push[crate::translate::PUSH_DRAW_BUDGET as usize / 4] = u32::MAX;
    push[PUSH_DRAW_STATUS as usize / 4] = STATUS as u32;
    // The limit of the render's steps.
    let limit = STATUS + crate::translate::DRAW_STATUS_LIMIT;
    memory.borrow_mut().write(limit, u32::MAX);
    let read = |a: u64| memory.borrow().read(a);
    let store = |a: u64, v: u32| memory.borrow_mut().write(a, v);
    let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
    for (x, y) in pixels {
        let env = exec::Env {
            frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
            sample_id: 0,
            invocation: [0; 3],
            uniforms,
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            vertex: [0; 2],
            push: &push,
            memory: &read,
            sample: &exec::no_samples,
        };
        exec::run_device(&t.spirv, &env, &store).unwrap();
    }
    let word = |a: u64| memory.borrow().0[&a];
    let mut keys: Vec<u64> = (PROBE + PROBE_SLOTS_AT..PROBE + PROBE_BYTES)
        .step_by(8)
        .map(|a| u64::from(word(a)) | u64::from(word(a + 4)) << 32)
        .filter(|k| *k != 0)
        .collect();
    keys.sort_unstable();
    let out = (0..u64::from(ROW * SIDE)).map(|i| word(DEVICE + 4 * i));
    (out.collect(), word(STATUS + DRAW_STATUS_CALL), keys)
}

fn square() -> impl Iterator<Item = (u32, u32)> + Clone {
    (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y)))
}

/// `OUT` after each pixel wrote `want`, where it wrote.
fn picture(want: impl Fn(u32, u32) -> Option<u32>) -> Vec<u32> {
    let mut out = vec![UNWRITTEN; (ROW * SIDE) as usize];
    for (x, y) in square() {
        if let Some(v) = want(x, y) {
            out[(y * ROW + x) as usize] = v;
        }
    }
    out
}

/// G2210: the four pixels of a quad call four functions through one register: a
/// plain one, one that takes a derivative of its quad, one that calls another
/// with a frame on the stack, and one that ends some of its threads.
#[test]
fn each_pixel_of_a_quad_calls_its_own_function() {
    let main = chooser(call_register(12)).choose(&FOUR).unwrap();
    let t = fragment(main, Computed::Refused);
    assert!(t.interface.checks_calls && !t.interface.computed);
    let (out, status, keys) = pixels(&t, square());
    assert_eq!(out, picture(|x, y| called(x, y, y * ROW + x)));
    assert_eq!((status, keys), (0, vec![]));
}

/// The probe of a draw names the functions of all four threads of a quad from
/// any one of them, because three of them can be helper invocations, whose
/// atomics do nothing. In a loop each thread names its own.
#[test]
fn one_pixel_of_the_probe_names_the_functions_of_its_quad() {
    let call = call_register(12);
    let text = chooser(call.clone());
    let key = |name: &str| CALL_KEY | u64::from(text.labels[name]);
    let mut all = FOUR.map(key).to_vec();
    all.sort_unstable();
    for chosen in [&[][..], &FOUR] {
        let t = fragment(text.choose(chosen).unwrap(), Computed::Probe);
        let i = &t.interface;
        assert!(i.computed && i.quad_swaps && !i.checks_calls);
        for at in [(0, 0), (1, 0), (0, 1), (5, 3)] {
            let (out, status, keys) = pixels(&t, [at]);
            let keys: Vec<u64> = keys.into_iter().filter(|k| k & CALL_MISSED == 0).collect();
            assert_eq!(keys, all, "{at:?} with {chosen:?}");
            // The probe stores nothing.
            assert_eq!((out, status), (picture(|_, _| None), 0));
        }
    }
    // One pass of a loop around the call.
    let pass = [call, ldimm(7, 0), while_not_zero(7)].concat();
    let back = -(pass.len() as i32);
    let looped = [
        ldimm(8, 0),
        if_zero(8),
        pass,
        jump_by(0x00, back),
        POP1.to_vec(),
    ];
    let text = chooser(looped.concat());
    let t = fragment(text.choose(&FOUR).unwrap(), Computed::Probe);
    assert!(!t.interface.quad_swaps);
    let (.., keys) = pixels(&t, [(4, 0)]);
    assert_eq!(keys, [CALL_KEY | u64::from(text.labels["double"])]);
    let t = fragment(text.choose(&FOUR).unwrap(), Computed::Refused);
    let (out, ..) = pixels(&t, square());
    assert_eq!(out, picture(|x, y| called(x, y, y * ROW + x)));
}

/// G2680 (card #3652): with a mask in its uniforms the probe runs in the quads
/// whose column plus three times their row is a multiple of eight, so in one of
/// every eight along a row and along a column. The others name nothing.
#[test]
fn the_probe_runs_in_the_quads_that_its_mask_leaves() {
    let text = chooser(call_register(12));
    let t = fragment(text.choose(&FOUR).unwrap(), Computed::Probe);
    let mut uniforms = [0; 32];
    let word = t.interface.probe_word.unwrap() as usize;
    uniforms[word] = crate::translate::PROBE_BLOCKS;
    // G2652: the same of blocks of 4 by 4 quads, and a block runs whole.
    for (column, row, want) in [
        (0, 0, true),
        (3, 3, true),
        (4, 0, false),
        (0, 4, false),
        (20, 4, true),
        (23, 7, true),
        (24, 7, false),
        (32, 0, true),
    ] {
        let (.., keys) = pixels_with(&t, &uniforms, [(2 * column, 2 * row); 4]);
        assert_eq!(!keys.is_empty(), want, "quad {column}, {row}");
    }
    uniforms[word] = crate::translate::PROBE_QUADS;
    let runs = |column: u32, row: u32| {
        let all = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| (2 * column + x, 2 * row + y));
        let (.., keys) = pixels_with(&t, &uniforms, all);
        !keys.is_empty()
    };
    let grid: Vec<Vec<bool>> = (0..8)
        .map(|row| (0..8).map(|column| runs(column, row)).collect())
        .collect();
    for n in 0..8 {
        assert_eq!(grid[n].iter().filter(|r| **r).count(), 1, "row {n}");
        assert_eq!(grid.iter().filter(|r| r[n]).count(), 1, "column {n}");
        assert!(grid[n][5 * n % 8], "row {n}");
    }
    // The form that draws has no such word.
    let t = fragment(text.choose(&FOUR).unwrap(), Computed::Refused);
    assert_eq!(t.interface.probe_word, None);
}

/// Card #3652: a pixel names the unknown function of its neighbour in the quad
/// too. The neighbour can be a helper invocation, which cannot name its own, and
/// what it computes goes into the slopes and the levels of the quad.
#[test]
fn a_pixel_names_the_unknown_function_of_its_neighbour() {
    let text = chooser(call_register(12));
    let without = |name: &str| {
        let chosen: Vec<&str> = FOUR.into_iter().filter(|f| *f != name).collect();
        fragment(text.choose(&chosen).unwrap(), Computed::Refused)
    };
    // The pixel (0, 0) calls `double` itself.
    for name in ["slope", "f", "ends"] {
        let (_, status, _) = pixels(&without(name), [(0, 0)]);
        assert_eq!(status, text.labels[name] | 1, "{name}");
    }
    let all = fragment(text.choose(&FOUR).unwrap(), Computed::Refused);
    let (_, status, _) = pixels(&all, [(0, 0)]);
    assert_eq!(status, 0);
}

/// A pixel that calls a function which the shader was not made with ends, and
/// its address is in the status buffer. The others are as they were.
#[test]
fn a_pixel_that_calls_an_unknown_function_ends_and_names_it() {
    let text = chooser(call_register(12));
    let t = fragment(
        text.choose(&["double", "slope", "ends"]).unwrap(),
        Computed::Refused,
    );
    let (out, status, _) = pixels(&t, square());
    let known = |x, y| number(x, y) != 2;
    let want = |x, y| known(x, y).then(|| called(x, y, y * ROW + x)).flatten();
    assert_eq!(out, picture(want));
    assert_eq!(status, text.labels["f"] | 1);
}

/// A long function that a fragment shader calls three times through registers
/// is in its module once (G2120), and gives what its copies give.
#[test]
fn a_long_function_called_through_a_register_is_in_a_fragment_shader_once() {
    let mut parts = long_functions();
    let start = [
        adjust(16),
        vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04],
        ldimm(8, ROW),
        mov(9, 2),
        scaled(10, 3),
        mov(4, 10),
        ldimm(5, 5),
        ldimm(0, 0),
        ldimm(12, BASE),
        call_register(12).repeat(3),
    ];
    // `long` first, so that it is at `BASE`.
    parts.rotate_right(1);
    parts.push(("main", vec![Code(start.concat()), end()]));
    let program = Program {
        preamble: None,
        main: assemble(parts).choose(&["long"]).unwrap(),
    };
    let once = translate(&program, Stage::Fragment, &draw(Computed::Refused)).unwrap();
    let copies = translate_every_copy(&program, Stage::Fragment, &draw(Computed::Refused)).unwrap();
    assert!(
        once.spirv.len() * 3 < copies.spirv.len() * 2,
        "{} words, and {} with every copy",
        once.spirv.len(),
        copies.spirv.len()
    );
    let want = picture(|x, y| {
        let r = (0..3).fold((y * ROW + x, 5), |(r4, r5), _| long(r4, r5));
        Some(r.0)
    });
    for t in [once, copies] {
        assert_eq!(pixels(&t, square()).0, want);
    }
}

/// G1613: with [`Bindings::call_words`] the module of a program does not depend
/// on where its functions are, and the uniform buffer says it. The pixels are
/// those of the module with the addresses in it.
#[test]
fn one_module_serves_the_functions_at_every_address() {
    const MOVED: u32 = 0x1_0000;
    let text = chooser(call_register(12));
    let program = |by: u32| {
        let mut main = text.choose(&FOUR).unwrap();
        let mut functions = 0;
        for ins in main.iter_mut().filter(|i| i.immediate(CALLED).is_some()) {
            ins.srcs[1].value += i64::from(by);
            functions += 1;
        }
        assert_eq!(functions, 4);
        let moved = FOUR.map(|f| text.labels[f] + by);
        assert_eq!(call_addresses(&main), moved);
        Program {
            preamble: None,
            main,
        }
    };
    for computed in [Computed::Refused, Computed::Probe] {
        let translated = |by: u32, call_words: bool| {
            let bindings = Bindings {
                call_words,
                ..draw(computed)
            };
            translate(&program(by), Stage::Fragment, &bindings).unwrap()
        };
        assert_ne!(translated(0, false).spirv, translated(MOVED, false).spirv);
        assert_eq!(translated(0, false).interface.call_words, None);
        let t = translated(0, true);
        assert_eq!(t.spirv, translated(MOVED, true).spirv);
        let (first, count) = t.interface.call_words.unwrap();
        assert_eq!(count, 4);
        let mut uniforms = vec![0; first as usize];
        uniforms.extend(FOUR.map(|f| text.labels[f]));
        assert_eq!(
            pixels_with(&t, &uniforms, square()),
            pixels(&translated(0, false), square())
        );
    }
}

/// G2712: two programs that differ in the number that a load takes as its index
/// are one module, and the uniform buffer says the number. The pixels are those
/// of the module with the number in it. The other numbers of the program, which
/// go into sums, stay in the module.
#[test]
fn one_module_serves_a_load_at_every_offset() {
    let program = |index: u32| {
        // `load r8, du0, r8, lsl 2, i32, x`: the word `4 * index` of the page.
        let load = vec![0x05, 0x41, 0x00, 0x0e, 0x01, 0xc8, 0x12, 0x00];
        let after = [call_register(12), ldimm(8, index), load, add(4, 8, 4)];
        let text = chooser(after.concat());
        let main = text.choose(&FOUR).unwrap();
        let of_loads: Vec<u32> = load_offsets(&main).iter().map(|(_, n)| *n).collect();
        assert_eq!(of_loads, [index]);
        let addresses = call_addresses(&main);
        let preamble = None;
        (Program { preamble, main }, addresses)
    };
    let mut seen = Vec::new();
    for computed in [Computed::Refused, Computed::Probe] {
        let translated = |index: u32, call_words: bool| {
            let bindings = Bindings {
                call_words,
                ..draw(computed)
            };
            translate(&program(index).0, Stage::Fragment, &bindings).unwrap()
        };
        assert_ne!(translated(1, false).spirv, translated(2, false).spirv);
        assert_eq!(translated(1, false).interface.load_words, None);
        let t = translated(1, true);
        assert_eq!(t.spirv, translated(2, true).spirv);
        let (calls, count) = t.interface.call_words.unwrap();
        let (loads, 1) = t.interface.load_words.unwrap() else {
            panic!("{:?}", t.interface.load_words);
        };
        assert!(loads >= calls + count);
        for index in [1, 2] {
            // `du0` is the page of memory.
            let mut uniforms = vec![0; loads as usize + 4];
            (uniforms[0], uniforms[1]) = (OUT as u32, (OUT >> 32) as u32);
            uniforms[calls as usize..][..4].copy_from_slice(&program(index).1);
            uniforms[loads as usize] = index;
            let got = pixels_with(&t, &uniforms, square());
            let want = pixels_with(&translated(index, false), &uniforms, square());
            assert_eq!(got, want, "index {index}");
            seen.push(got.0);
        }
    }
    assert_ne!(seen[0], seen[1]);
}

/// A random program of a fragment shader: sums, slopes, branches inside one
/// another with and without an `else`, ends of the thread, and a loop, over `r4`
/// to `r7` and the pixel in `r2` and `r3`.
struct Random {
    state: u64,
    code: Vec<Instr>,
    at: usize,
    looped: bool,
}

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state % n
    }

    /// Add the instructions of `bytes`, as an `op` where one is named.
    fn put(&mut self, bytes: &[u8], op: Option<Op>) {
        let mut at = 0;
        while at < bytes.len() {
            let mut ins = decode_one(bytes, at).unwrap();
            at += ins.len();
            if let Some(op) = op {
                ins.op = op;
            }
            ins.offset = self.at;
            self.at += ins.len();
            self.code.push(ins);
        }
    }

    fn register(&mut self) -> u8 {
        4 + self.below(4) as u8
    }

    /// The register that a branch tests.
    fn test(&mut self) -> u8 {
        // `r15` and `r16` are the same in each pixel.
        [2, 3, 4, 5, 6, 7, 15, 15, 16][self.below(9) as usize]
    }

    fn sums(&mut self) {
        for _ in 0..1 + self.below(12) {
            let (d, a, b) = (self.register(), self.register(), 2 + self.below(6) as u8);
            self.put(&add(d, a, b), None);
        }
    }

    fn list(&mut self, depth: u32) {
        for _ in 0..1 + self.below(4) {
            match self.below(8) {
                0..=2 => self.sums(),
                // In a loop a slope is defined only where the quad makes the
                // same passes. No branch tests one: the executor takes the
                // slopes of a neighbour as 0.
                3 if !self.looped => {
                    let of = [11, 4, 5, 6, 7][self.below(5) as usize];
                    self.put(&[slope(14, of), mov(1, 14), add(13, 13, 1)].concat(), None);
                }
                4 if depth > 1 && self.below(4) == 0 => self.put(&STOP, None),
                5 if !self.looped && depth < 4 => {
                    self.looped = true;
                    self.put(
                        &[ldimm(12, 1 + depth), ldimm(8, 0), if_zero(8)].concat(),
                        None,
                    );
                    let top = self.at;
                    self.list(depth + 1);
                    let next = [ldimm(1, u32::MAX), add(12, 12, 1), while_not_zero(12)];
                    self.put(&next.concat(), None);
                    let back = jump_by(0x00, top as i32 - self.at as i32);
                    self.put(&back, None);
                    self.put(&POP1, None);
                    self.looped = false;
                }
                _ if depth < 5 => {
                    let r = self.test();
                    self.put(&if_zero(r), None);
                    self.list(depth + 1);
                    if self.below(2) == 0 {
                        let r = self.test();
                        let any = [if_zero(r), if_zero(9)][self.below(2) as usize].clone();
                        self.put(&any, Some(Op::ElseIcmp));
                        self.list(depth + 1);
                    }
                    self.put(&POP1, None);
                }
                _ => self.sums(),
            }
        }
    }

    fn program(seed: u64) -> Program {
        let mut r = Random {
            state: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1,
            code: Vec::new(),
            at: 0,
            looped: false,
        };
        let start = [
            vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04],
            ldimm(8, (1.0 + STEP).to_bits() - 1.0f32.to_bits()),
            ldimm(9, 1.0f32.to_bits()),
            scaled(11, 2),
            ldimm(8, ROW),
            mov(9, 2),
            scaled(10, 3),
            mov(4, 10),
            // Each is 0 in some pixels of a quad and not in the others.
            add(5, 2, 2),
            mov(6, 3),
            ldimm(7, u32::MAX),
            add(7, 7, 2),
            ldimm(9, 0),
            ldimm(15, 0),
            ldimm(16, 5),
            ldimm(13, 0),
            ldimm(0, 0),
        ];
        r.put(&start.concat(), None);
        r.list(0);
        r.list(0);
        r.put(&add(4, 13, 4), None);
        let Code(end) = end() else { unreachable!() };
        r.put(&end, None);
        Program {
            preamble: None,
            main: r.code,
        }
    }
}

/// G1611: a branch that no thread of a quad takes is jumped over, and the
/// pixels are those of the module in which each thread goes through all of it.
#[test]
fn a_branch_that_is_jumped_over_leaves_the_pixels_as_they_are() {
    let (mut skipped, mut quads) = (0, 0);
    for seed in 1..=20 {
        let program = Random::program(seed);
        let mut bindings = draw(Computed::Refused);
        let plain = translate_every_copy(&program, Stage::Fragment, &bindings).unwrap();
        let want = pixels(&plain, square());
        for on in [false, true] {
            bindings.quads = on;
            let t = translate(&program, Stage::Fragment, &bindings).unwrap();
            let got = std::panic::catch_unwind(|| pixels(&t, square()));
            assert_eq!(got.ok(), Some(want.clone()), "seed {seed}, quads {on}");
            skipped += usize::from(t.spirv != plain.spirv);
            quads += usize::from(t.interface.quad_swaps);
        }
    }
    println!("{skipped} modules with code that is jumped over, {quads} by quads");
    assert!(skipped > 20 && quads > 6, "{skipped} and {quads}");
}
