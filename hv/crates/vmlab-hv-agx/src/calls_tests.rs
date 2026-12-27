//! Tests of functions (card #3483), with shaders of our own. Each kernel is
//! run by the executor of the crate and compared with the function that it
//! computes.

use std::collections::HashMap;

use super::*;
use crate::exec::{self, DeviceMemory, Grid};
use crate::isa::decode_one;
use crate::program::{Program, ProgramError, RunDecoder, decode_run};
use crate::translate::{
    Bindings, CALL_KEY, CALL_MISSED, Computed, PAGE, PROBE_BYTES, PROBE_SLOTS_AT,
    PUSH_KERNEL_PROBE, PUSH_STATUS, Stage, TABLE_SECOND, TABLE_TOP, Translation, UNCALLED,
    translate, translate_every_copy,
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
/// before its own `jmp_incomplete`, stand in a shader of a draw, or run a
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
    let e = refused(steps().choose(&["more"]).unwrap(), Stage::Fragment);
    assert!(e.contains("outside a kernel"), "{e}");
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
