//! The emitter against the interpreter of the block form: every inline
//! form on random operands, and random blocks long enough to spill, with
//! thunk calls, guards, and loads and stores over the fast TLB between the
//! operations.

mod atomics;

use super::*;
use crate::asm::Cond;
use emit::{THUNK_ACCESS, USER_ACCESS};
use std::sync::atomic::AtomicU32;
use tlb::FastTlb;
use vmlab_hv_tcg_ir::block::{
    Code, Generic, Kind as GenericKind, Op, Place, Slot, op_in_frame, step_unchecked,
};
use vmlab_hv_tcg_ir::native::{Binary, ScalarType, Unary};

/// The guest memory of the tests: `PAGES` pages at the virtual address
/// `RAM`. The page `WATCHED_PAGE` has an odd watch word.
const RAM: u64 = 0x7000_0000;
const PAGES: usize = 4;
const WATCHED_PAGE: usize = 2;
/// The slots of the random blocks that hold one word (`Shape::narrow`):
/// every other one. Their high halves start at 0.
const NARROW: u128 = 0x5555;

/// Where an access of `bytes` at `va` is in the memory of the tests, when it
/// is there.
fn offset_of(va: u64, bytes: u8) -> Option<usize> {
    let offset = va.checked_sub(RAM)?;
    (offset + u64::from(bytes) <= (PAGES * 4096) as u64).then_some(offset as usize)
}

fn access_size(code: Code) -> Option<(u8, bool)> {
    Some(match code {
        Code::Load1 => (1, false),
        Code::Load2 => (2, false),
        Code::Load4 => (4, false),
        Code::Load8 => (8, false),
        Code::Store1 => (1, true),
        Code::Store2 => (2, true),
        Code::Store4 => (4, true),
        Code::Store8 => (8, true),
        Code::LoadPair => (16, false),
        Code::StorePair => (16, true),
        Code::Zero => (ZERO_BYTES, true),
        _ => return None,
    })
}

/// A load or a store of the tests on `ram`. `false`: the address is outside
/// it, and the access leaves the block.
fn access(op: &Op, frame: &mut [u64], ram: &mut [u8]) -> bool {
    let (bytes, store) = access_size(op.code).expect("an access");
    let mut address = frame[usize::from(op.a)];
    if op.code == Code::Zero {
        address &= !63;
    }
    let Some(offset) = offset_of(address, bytes) else {
        return false;
    };
    let part = &mut ram[offset..offset + usize::from(bytes)];
    if op.code == Code::Zero {
        part.fill(0);
        return true;
    }
    if bytes == 16 {
        // A pair: the result in `dst` and the word after it, the value in
        // `b` (low) and `dst` (high).
        if store {
            part[..8].copy_from_slice(&frame[usize::from(op.b)].to_le_bytes());
            part[8..].copy_from_slice(&frame[usize::from(op.dst)].to_le_bytes());
        } else {
            let (low, high) = part.split_at(8);
            frame[usize::from(op.dst)] = u64::from_le_bytes(low.try_into().expect("8 bytes"));
            frame[usize::from(op.dst) + 1] = u64::from_le_bytes(high.try_into().expect("8 bytes"));
        }
        return true;
    }
    if store {
        part.copy_from_slice(&frame[usize::from(op.b)].to_le_bytes()[..usize::from(bytes)]);
    } else {
        let mut value = [0u8; 8];
        value[..usize::from(bytes)].copy_from_slice(part);
        frame[usize::from(op.dst)] = u64::from_le_bytes(value);
    }
    true
}

/// xorshift64, so that a failure repeats.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    /// A value with the edges of the range more often than not.
    fn value(&mut self) -> u64 {
        match self.below(10) {
            0 => 0,
            1 => u64::MAX,
            2 => 1,
            3 => self.below(70),
            4 => 1 << self.below(64),
            5 => !(1 << self.below(64)),
            6 => self.next() & 0xffff_ffff,
            7 => 0x8000_0000_0000_0000,
            _ => self.next(),
        }
    }

    fn mask(&mut self) -> u64 {
        match self.below(5) {
            0 => u64::MAX,
            1 => u64::from(u32::MAX),
            2 => u64::MAX >> self.below(64),
            3 => 1,
            _ => self.next(),
        }
    }
}

const PURE: [Code; 25] = [
    Code::Add,
    Code::Sub,
    Code::Mul,
    Code::And,
    Code::Or,
    Code::Xor,
    Code::ShiftLeft,
    Code::ShiftRight,
    Code::ArithmeticShiftRight,
    Code::Equal,
    Code::NotEqual,
    Code::Less,
    Code::LessEqual,
    Code::IsZero,
    Code::BitNot,
    Code::Negate,
    Code::SignExtend,
    Code::LeadingZeros,
    Code::TrailingZeros,
    Code::ReverseBytes,
    Code::ReverseBits,
    Code::PopCount,
    Code::Slice,
    Code::Concat,
    Code::Select,
];

/// A random operation of `code` with the operands given, as the lowering
/// of the block form makes them.
fn operation(random: &mut Random, code: Code, dst: Slot, a: Slot, b: Slot, c: Slot) -> Op {
    let width = |random: &mut Random| 1 + random.below(64) as u8;
    let (aux, imm) = match code {
        Code::ArithmeticShiftRight
        | Code::SignExtend
        | Code::LeadingZeros
        | Code::TrailingZeros
        | Code::ReverseBits
        | Code::PopCount => {
            let width = width(random);
            (width, random.mask())
        }
        Code::ReverseBytes => (8 * (1 + random.below(8) as u8), random.mask()),
        Code::Slice | Code::Concat => (random.below(64) as u8, random.mask()),
        Code::Equal | Code::NotEqual | Code::Less | Code::LessEqual | Code::IsZero => (0, 0),
        Code::Select => (0, u64::from(c)),
        _ => (0, random.mask()),
    };
    Op {
        code,
        aux,
        dst,
        a,
        b,
        imm,
    }
}

/// The environment of the test thunk: the block and its frame, and the
/// memory with its fast TLB.
struct Env {
    ops: Vec<Op>,
    generics: Vec<Generic>,
    frame: *mut u64,
    words: usize,
    calls: Vec<Effect>,
    thunk_calls: u64,
    /// The helper calls that compiled code made itself (`Effect::direct`).
    direct_calls: u64,
    /// The guard or the access that left the block.
    left_at: Option<usize>,
    ram: *mut u8,
    tlb: Box<FastTlb>,
    watch: Vec<AtomicU32>,
    /// A miss fills the TLB.
    fill: bool,
    misses: u64,
    watched: u64,
    /// The accesses that hits asked to keep: address, size, value, store.
    logged: Vec<(u64, u8, u128, bool)>,
    /// What a miss of the jump cache (`JUMP`) gets: the code to go on to,
    /// or 0. And the count of those calls.
    serve: u64,
    jumps: u64,
    /// The key that the last of them came with.
    asked: u32,
}

impl Env {
    /// The fields beside the block: no memory, an empty TLB.
    fn base() -> Self {
        Self {
            ops: Vec::new(),
            generics: Vec::new(),
            frame: std::ptr::null_mut(),
            words: 0,
            calls: Vec::new(),
            thunk_calls: 0,
            direct_calls: 0,
            left_at: None,
            ram: std::ptr::null_mut(),
            tlb: FastTlb::new(),
            watch: Vec::new(),
            fill: false,
            misses: 0,
            watched: 0,
            logged: Vec::new(),
            serve: 0,
            jumps: 0,
            asked: 0,
        }
    }
}

/// A helper call of the test: the first word that it writes gets a mix of
/// the words that it reads.
fn call(effect: &Effect, frame: &mut [u64]) {
    // A lazy condition gives what its form gives for a kind with one.
    if let Some(lazy) = &effect.condition {
        let word = |slot: Slot| frame[usize::from(slot)];
        if let Some((_, test)) = lazy.cases.iter().find(|(kind, _)| *kind == word(lazy.kind)) {
            frame[usize::from(lazy.result)] = u64::from(test.evaluate(word(lazy.a), word(lazy.b)));
            return;
        }
    }
    let mut value = 0x9e37_79b9_7f4a_7c15u64;
    for word in &effect.reads {
        value = value.rotate_left(7) ^ frame[usize::from(*word)];
    }
    for (n, word) in effect.writes.iter().enumerate() {
        frame[usize::from(*word)] = value.wrapping_mul(n as u64 + 3);
    }
}

/// What a guard that fails gives back: the block leaves.
const LEFT: u64 = 7;

/// # Safety
/// `env` is an `Env` whose frame is valid.
unsafe extern "sysv64" fn thunk(env: *mut c_void, index: u64, _block: *mut c_void) -> u64 {
    // SAFETY: the test passes its `Env`.
    let env = unsafe { &mut *env.cast::<Env>() };
    env.thunk_calls += 1;
    if index & !0xffff_ffff == JUMP {
        env.jumps += 1;
        env.asked = index as u32;
        return env.serve;
    }
    // SAFETY: the frame of the test, as long as its `words`.
    let frame = unsafe { std::slice::from_raw_parts_mut(env.frame, env.words) };
    let request = index & !0xffff_ffff;
    let index = index & 0xffff_ffff;
    let op = env.ops[index as usize];
    // SAFETY: the memory of the test, `PAGES` pages.
    let ram = unsafe { std::slice::from_raw_parts_mut(env.ram, PAGES * 4096) };
    if let Some((bytes, store)) = access_size(op.code) {
        let va = frame[usize::from(op.a)];
        match request {
            WATCHED => {
                assert!(store);
                assert_eq!(offset_of(va, bytes).map(|at| at / 4096), Some(WATCHED_PAGE));
                env.watched += 1;
                return 0;
            }
            LOGGED if op.code == Code::Zero => {
                env.logged.push((va, bytes, 0, store));
                return 0;
            }
            LOGGED => {
                let value = match (bytes, store) {
                    (16, true) => {
                        u128::from(frame[usize::from(op.b)])
                            | u128::from(frame[usize::from(op.dst)]) << 64
                    }
                    (16, false) => {
                        u128::from(frame[usize::from(op.dst)])
                            | u128::from(frame[usize::from(op.dst) + 1]) << 64
                    }
                    (_, true) => u128::from(frame[usize::from(op.b)]),
                    (_, false) => u128::from(frame[usize::from(op.dst)]),
                };
                let mask = u128::MAX >> (128 - 8 * u32::from(bytes));
                env.logged.push((va, bytes, value & mask, store));
                return 0;
            }
            MISS => env.misses += 1,
            0 => {}
            _ => panic!("a request {request:#x} of an access"),
        }
        if !access(&op, frame, ram) {
            env.left_at = Some(index as usize);
            return LEFT;
        }
        if env.fill {
            let page = offset_of(va, bytes).expect("the access was made") / 4096;
            let watch = if store {
                &env.watch[page] as *const AtomicU32 as usize
            } else {
                0
            };
            let host = env.ram as usize + page * 4096;
            env.tlb
                .fill(1, store, va, host, watch, page as u64 * 4096, 12, false);
        }
        return 0;
    }
    assert_eq!(request, 0);
    match op.code {
        Code::Guard => {
            if (frame[usize::from(op.a)] != 0) != (op.aux != 0) {
                env.left_at = Some(index as usize);
                LEFT
            } else {
                0
            }
        }
        Code::Call => {
            call(&env.calls[op.imm as usize], frame);
            0
        }
        _ => {
            assert!(op_in_frame(&op, frame.len(), env.generics.len()));
            // SAFETY: checked just above.
            assert!(unsafe { step_unchecked(&op, frame, &env.generics) });
            0
        }
    }
}

/// The function that compiled code calls for a helper call with
/// `Effect::direct`: the call of the index `argument`, as the thunk runs it.
///
/// # Safety
/// As for `thunk`.
unsafe extern "sysv64" fn direct(env: *mut c_void, argument: u64, _block: *mut c_void) -> u64 {
    // SAFETY: the test passes its `Env`.
    let env = unsafe { &mut *env.cast::<Env>() };
    env.direct_calls += 1;
    // SAFETY: the frame of the test, as long as its `words`.
    let frame = unsafe { std::slice::from_raw_parts_mut(env.frame, env.words) };
    call(&env.calls[argument as usize], frame);
    0
}

/// The function of a helper call with `Effect::registers` that reads `N`
/// words: what `call` computes, from the argument registers.
extern "sysv64" fn fold<const N: usize>(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> Words {
    let mut value = 0x9e37_79b9_7f4a_7c15u64;
    for word in [a, b, c, d, e, f].into_iter().take(N) {
        value = value.rotate_left(7) ^ word;
    }
    Words {
        low: value.wrapping_mul(3),
        high: value.wrapping_mul(4),
    }
}

/// The address of `fold` for `count` words.
fn fold_of(count: usize) -> u64 {
    let functions: [RegisterFn; 7] = [
        fold::<0>, fold::<1>, fold::<2>, fold::<3>, fold::<4>, fold::<5>, fold::<6>,
    ];
    functions[count] as usize as u64
}

/// A block of the test.
struct Block {
    ops: Vec<Op>,
    generics: Vec<Generic>,
    frame: Vec<u64>,
    calls: Vec<Effect>,
    leaves: Vec<Vec<Slot>>,
    inputs: Vec<(Place, u32)>,
    outputs: Vec<(u32, Place)>,
    memory: Memory,
    /// `Shape::narrow`.
    narrow: u128,
}

/// The block in the interpreter, on `ram`: the slots after it, and the
/// leave and the words of the frame that it names when it left through one.
fn interpret(block: &Block, slots: &mut [u128], ram: &mut [u8]) -> (u64, Vec<u64>) {
    let mut frame = block.frame.clone();
    for (place, register) in &block.inputs {
        place.write(&mut frame, slots[*register as usize]);
    }
    for op in &block.ops {
        if access_size(op.code).is_some() {
            if !access(op, &mut frame, ram) {
                let words = block.leaves[op.imm as usize]
                    .iter()
                    .map(|word| frame[usize::from(*word)])
                    .collect();
                return (LEFT, words);
            }
            continue;
        }
        match op.code {
            Code::Guard => {
                if (frame[usize::from(op.a)] != 0) != (op.aux != 0) {
                    let words = block.leaves[op.imm as usize]
                        .iter()
                        .map(|word| frame[usize::from(*word)])
                        .collect();
                    return (LEFT, words);
                }
            }
            Code::Call => call(&block.calls[op.imm as usize], &mut frame),
            _ => {
                assert!(op_in_frame(op, frame.len(), block.generics.len()));
                // SAFETY: checked just above.
                assert!(unsafe { step_unchecked(op, &mut frame, &block.generics) });
            }
        }
    }
    for (register, place) in &block.outputs {
        slots[*register as usize] = place.read(&frame);
    }
    (DONE, Vec::new())
}

/// What a compiled run did beside its slots.
struct Ran {
    code: u64,
    words: Vec<u64>,
    thunk_calls: u64,
    misses: u64,
    watched: u64,
    logged: Vec<(u64, u8, u128, bool)>,
    direct_calls: u64,
}

fn compiled(jit: &mut Jit, block: &Block, slots: &mut [u128], budget: i64) -> (u64, Vec<u64>, u64) {
    let mut ram = vec![0u8; PAGES * 4096];
    let ran = compiled_on(jit, block, slots, budget, &mut ram, None);
    (ran.code, ran.words, ran.thunk_calls)
}

thread_local! {
    /// The code region of the runs in a shared frame.
    static SHARED: std::cell::RefCell<Jit> =
        std::cell::RefCell::new(Jit::with_capacity(1 << 20).expect("a code region"));
}

/// Run `block` compiled on `ram`, with the fast TLB `tlb`, which a miss
/// fills, or with an empty one that stays empty. The block runs first in a
/// frame that blocks share (card #3125), from the same state, and does the
/// same there.
fn compiled_on(
    jit: &mut Jit,
    block: &Block,
    slots: &mut [u128],
    budget: i64,
    ram: &mut [u8],
    tlb: Option<Box<FastTlb>>,
) -> Ran {
    let mut shared_slots = slots.to_vec();
    let mut shared_ram = ram.to_vec();
    let shared = SHARED.with_borrow_mut(|other| {
        other.features = jit.features;
        other.host_flags = jit.host_flags;
        let tlb = tlb.is_some().then(FastTlb::new);
        let (slots, ram) = (&mut shared_slots, &mut shared_ram);
        run_in(other, block, slots, budget, ram, tlb, true)
    });
    let ran = run_in(jit, block, slots, budget, ram, tlb, false);
    assert_eq!((shared.code, &shared.words), (ran.code, &ran.words));
    assert_eq!(
        shared_slots, slots,
        "the slots after a run in a shared frame"
    );
    assert!(
        shared_ram == ram,
        "the memory after a run in a shared frame"
    );
    ran
}

/// `compiled_on` in a frame of the block, or with `shared` in one that
/// holds a pattern in place of the constants, with the operations of the
/// thunk under other numbers than their own.
fn run_in(
    jit: &mut Jit,
    block: &Block,
    slots: &mut [u128],
    budget: i64,
    ram: &mut [u8],
    tlb: Option<Box<FastTlb>>,
    shared: bool,
) -> Ran {
    let numbers: Vec<u32> = (0..block.ops.len() as u32).rev().collect();
    let shape = Shape {
        ops: &block.ops,
        generics: &block.generics,
        frame: &block.frame,
        accesses: &[],
        calls: &block.calls,
        leaves: &block.leaves,
        inputs: &block.inputs,
        outputs: &block.outputs,
        instructions: 1,
        chain: None,
        next: None,
        memory: block.memory,
        sides: &[],
        narrow: block.narrow,
        shared: shared.then_some(&numbers),
    };
    let entry = jit.compile(&shape).expect("a block that the emitter takes");
    let mut frame = block.frame.clone();
    let mut ops = block.ops.clone();
    if shared {
        frame.fill(0x6b33_dead_6b33_dead);
        ops.reverse();
    }
    let fill = tlb.is_some();
    let mut env = Env {
        ops,
        generics: block.generics.clone(),
        frame: frame.as_mut_ptr(),
        words: frame.len(),
        calls: block.calls.clone(),
        ram: ram.as_mut_ptr(),
        tlb: tlb.unwrap_or_else(FastTlb::new),
        watch: (0..PAGES)
            .map(|page| AtomicU32::new(u32::from(page == WATCHED_PAGE)))
            .collect(),
        fill,
        ..Env::base()
    };
    let reads = env.tlb.table(1, false);
    let writes = env.tlb.table(1, true);
    let mut context = jit.context(budget, thunk, (&raw mut env).cast());
    context.reads = reads;
    context.writes = writes;
    // SAFETY: the entry was just compiled from this block, and the slots
    // and the frame are as large as it names. The tables live in `env`.
    let code = unsafe {
        jit.enter(
            &entry,
            &raw mut context,
            slots.as_mut_ptr(),
            frame.as_mut_ptr(),
        )
    };
    let mut words = Vec::new();
    if code == LEFT {
        let op = env.ops[env.left_at.expect("the guard that failed")];
        if shared {
            // The owner knows the constants that only a leave reads.
            let written = crate::emit::written(&shape).expect("a block");
            for (word, _) in written.iter().enumerate().filter(|(_, written)| !**written) {
                frame[word] = block.frame[word];
            }
        }
        words = block.leaves[op.imm as usize]
            .iter()
            .map(|word| frame[usize::from(*word)])
            .collect();
    }
    Ran {
        code,
        words,
        thunk_calls: env.thunk_calls,
        misses: env.misses,
        watched: env.watched,
        logged: env.logged,
        direct_calls: env.direct_calls,
    }
}

#[test]
fn every_inline_form_computes_what_the_interpreter_computes() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut random = Random(0x0123_4567_89ab_cdef);
    for code in PURE {
        for round in 0..400 {
            // Words 1 to 3 are inputs, 4 to 6 constants, 7 the result.
            let mut frame = vec![0u64; 8];
            for word in &mut frame[4..7] {
                *word = random.value();
            }
            // Some rounds take their operands from the constants, so that
            // the immediate forms run too.
            let pick = |random: &mut Random, n: u16| {
                if round % 3 == 0 && random.below(2) == 0 {
                    n + 3
                } else {
                    n
                }
            };
            let (a, b, c) = (
                pick(&mut random, 1),
                pick(&mut random, 2),
                pick(&mut random, 3),
            );
            let op = operation(&mut random, code, 7, a, b, c);
            let block = Block {
                ops: vec![op],
                generics: Vec::new(),
                frame,
                calls: Vec::new(),
                leaves: Vec::new(),
                inputs: (1..4)
                    .map(|n| {
                        (
                            Place {
                                slot: n,
                                wide: false,
                            },
                            u32::from(n),
                        )
                    })
                    .collect(),
                outputs: vec![(
                    0,
                    Place {
                        slot: 7,
                        wide: false,
                    },
                )],
                memory: Memory::Thunk,
                narrow: 0,
            };
            let mut slots = [0u128; 4];
            for slot in &mut slots {
                *slot = u128::from(random.value());
            }
            // A slot holds a value of one word.
            let mut expected = slots;
            interpret(&block, &mut expected, &mut []);
            let mut got = slots;
            compiled(&mut jit, &block, &mut got, 100);
            assert_eq!(
                got,
                expected,
                "{op:?} on {slots:x?} and {:x?}",
                &block.frame[4..7]
            );
        }
    }
}

/// A random block: `count` operations over inputs, constants and the
/// results before them, with helper calls and guards, and outputs of the
/// last results and of some inputs.
fn random_block(random: &mut Random, count: usize) -> Block {
    random_block_with(random, count, Memory::Thunk)
}

/// An address for an access of `bytes` of the tests: mostly aligned and in
/// the memory, sometimes not aligned, sometimes across a page, sometimes
/// outside.
fn address(random: &mut Random, bytes: u8) -> u64 {
    let page = RAM + 4096 * random.below(PAGES as u64);
    // A pair hits inline where its 16 bytes are in its page, aligned or
    // not (N10), and misses where it crosses into the next.
    if bytes == 16 && random.below(3) == 0 {
        return page + random.below(512) * 8 + random.below(2) * random.below(8);
    }
    match random.below(16) {
        0 => page + 4096 - u64::from(bytes) / 2 - 1 + u64::from(bytes == 1),
        1 => page + random.below(4096 - u64::from(bytes)),
        2 => RAM - 4096 + random.below(4096),
        3 => RAM + (PAGES * 4096) as u64 - u64::from(bytes) / 2,
        _ => page + random.below(4096 / u64::from(bytes)) * u64::from(bytes),
    }
}

/// The mask of the low `width` bits of a value of two words.
fn mask128(width: u16) -> u128 {
    if width >= 128 {
        u128::MAX
    } else {
        (1u128 << width) - 1
    }
}

/// A random generic operation into the words from `dst` on, over the words
/// of `defined` and the values of two words from the words of `wides`, as
/// the lowering makes one: the kinds that the emitter has a form for, and
/// some that it has none for, which run through the thunk.
fn random_generic(random: &mut Random, defined: &[Slot], wides: &[Slot], dst: Slot) -> Generic {
    let pick = |random: &mut Random, list: &[Slot]| list[random.below(list.len() as u64) as usize];
    let place = |random: &mut Random, wide: bool| {
        if wide && !wides.is_empty() {
            Place {
                slot: pick(random, wides),
                wide: true,
            }
        } else {
            Place {
                slot: pick(random, defined),
                wide: false,
            }
        }
    };
    // A place of two words where `random.below(n) == 0` is `when`.
    let place_by = |random: &mut Random, n: u64, when: bool| {
        let wide = (random.below(n) == 0) == when;
        place(random, wide)
    };
    let width = 1 + random.below(128) as u16;
    let wide = width > 64;
    let ty = ScalarType::Bits(width);
    let out = Place { slot: dst, wide };
    let none = Place::default();
    match random.below(12) {
        0..=3 => {
            let operation = [
                Binary::And,
                Binary::Or,
                Binary::Xor,
                Binary::Add,
                Binary::Sub,
                Binary::Mul,
                Binary::ShiftLeft,
            ][random.below(7) as usize];
            let (a, b) = (place(random, wide), place(random, wide));
            Generic::new(GenericKind::Binary(operation), ty, 0, [a, b, none], out)
        }
        4 => {
            let operation = [Binary::Equal, Binary::NotEqual][random.below(2) as usize];
            let (a, b) = (place_by(random, 2, true), place_by(random, 2, true));
            let out = Place {
                slot: dst,
                wide: false,
            };
            Generic::new(
                GenericKind::Binary(operation),
                ScalarType::Bool,
                0,
                [a, b, none],
                out,
            )
        }
        5 | 6 => {
            let offset = random.below(140) as u16;
            let a = place_by(random, 4, false);
            Generic::new(
                GenericKind::Slice { offset },
                ty,
                mask128(width),
                [a, none, none],
                out,
            )
        }
        7 | 8 => {
            let low_width = random.below(130) as u16;
            let (a, b) = (place_by(random, 2, true), place_by(random, 2, true));
            Generic::new(
                GenericKind::Concat { low_width },
                ty,
                mask128(width),
                [a, b, none],
                out,
            )
        }
        9 => {
            let operation = [
                Unary::BitNot,
                Unary::Truncate(1 + random.below(128) as u16),
                Unary::PopCount(1 + random.below(128) as u16),
            ][random.below(3) as usize];
            let a = place_by(random, 2, true);
            Generic::new(
                GenericKind::Unary(operation),
                ty,
                mask128(width),
                [a, none, none],
                out,
            )
        }
        _ => {
            let condition = place(random, false);
            let (b, c) = (place(random, wide), place(random, wide));
            Generic::new(GenericKind::Select, ty, 0, [condition, b, c], out)
        }
    }
}

fn random_block_with(random: &mut Random, count: usize, memory: Memory) -> Block {
    let inputs = 1 + random.below(12) as u16;
    let constants = 1 + random.below(6) as u16;
    let mut frame = vec![0u64; usize::from(1 + inputs + constants)];
    for word in &mut frame[usize::from(1 + inputs)..] {
        *word = random.value();
    }
    let mut ops = Vec::new();
    let mut generics = Vec::new();
    let mut calls = Vec::new();
    let mut leaves = Vec::new();
    let mut defined: Vec<Slot> = (1..1 + inputs + constants).collect();
    // Two words that follow each other are a value of two words.
    let mut wides: Vec<Slot> = (1..inputs + constants).collect();
    for _ in 0..count {
        let any = |random: &mut Random, defined: &[Slot]| {
            // Mostly a recent value, so that values die and registers come
            // back, sometimes an old one, which keeps it alive.
            if random.below(4) == 0 {
                defined[random.below(defined.len() as u64) as usize]
            } else {
                let recent = defined.len().min(6);
                defined[defined.len() - 1 - random.below(recent as u64) as usize]
            }
        };
        let dst = frame.len() as Slot;
        // The comparisons that a select or a guard reads (12 and 13) are in
        // the blocks of the thunk, the loads and stores (12 to 16) in the
        // others, and the generic operations (14 and 15, 17 and 18) in both.
        match random.below(if memory == Memory::Thunk { 16 } else { 21 }) {
            12..=16 if memory != Memory::Thunk => {
                // A load or a store at an address of a constant word, with
                // a leave like a guard's.
                let bytes = [1u8, 2, 4, 8, 16][random.below(5) as usize];
                let store = random.below(2) == 0;
                let at = frame.len() as Slot;
                frame.push(address(random, bytes));
                let leave: Vec<Slot> = (0..random.below(5))
                    .map(|_| any(random, &defined))
                    .collect();
                let code = match (bytes, store) {
                    (1, false) => Code::Load1,
                    (2, false) => Code::Load2,
                    (4, false) => Code::Load4,
                    (8, false) => Code::Load8,
                    (16, false) => Code::LoadPair,
                    (1, true) => Code::Store1,
                    (2, true) => Code::Store2,
                    (4, true) => Code::Store4,
                    (8, true) => Code::Store8,
                    _ => Code::StorePair,
                };
                let (dst, b) = match (bytes, store) {
                    // A pair stores `b` (low) and `dst` (high).
                    (16, true) => (any(random, &defined), any(random, &defined)),
                    (_, true) => (0, any(random, &defined)),
                    (16, false) => {
                        frame.extend([0, 0]);
                        (at + 1, 0)
                    }
                    (_, false) => {
                        frame.push(0);
                        (at + 1, 0)
                    }
                };
                ops.push(Op {
                    code,
                    aux: 0,
                    dst,
                    a: at,
                    b,
                    imm: leaves.len() as u64,
                });
                leaves.push(leave);
                if !store {
                    defined.push(dst);
                    if bytes == 16 {
                        defined.push(dst + 1);
                        wides.push(dst);
                    }
                }
            }
            12 | 13 => {
                // A comparison, its operands flipped at 32 or 64 bits
                // sometimes, and the select or the guard that reads it.
                let mut x = any(random, &defined);
                let mut y = any(random, &defined);
                let mut conjunction = false;
                if random.below(4) == 0 {
                    let and = frame.len() as Slot;
                    frame.push(0);
                    ops.push(Op {
                        code: Code::And,
                        aux: 0,
                        dst: and,
                        a: x,
                        b: y,
                        imm: if random.below(2) == 0 {
                            u64::MAX
                        } else {
                            u64::from(u32::MAX)
                        },
                    });
                    x = and;
                    conjunction = true;
                } else if random.below(2) == 0 {
                    let (sign, mask) = if random.below(2) == 0 {
                        (1u64 << 63, u64::MAX)
                    } else {
                        (1 << 31, u64::from(u32::MAX))
                    };
                    let sign_word = frame.len() as Slot;
                    frame.push(sign);
                    for operand in [&mut x, &mut y] {
                        if random.below(4) == 0 {
                            continue;
                        }
                        let flipped = frame.len() as Slot;
                        frame.push(0);
                        ops.push(Op {
                            code: Code::Xor,
                            aux: 0,
                            dst: flipped,
                            a: *operand,
                            b: sign_word,
                            imm: mask,
                        });
                        *operand = flipped;
                    }
                }
                let code = if conjunction {
                    Code::IsZero
                } else {
                    [
                        Code::Equal,
                        Code::NotEqual,
                        Code::Less,
                        Code::LessEqual,
                        Code::IsZero,
                    ][random.below(5) as usize]
                };
                let condition = frame.len() as Slot;
                frame.push(0);
                ops.push(Op {
                    code,
                    aux: 0,
                    dst: condition,
                    a: x,
                    b: y,
                    imm: 0,
                });
                if random.below(3) == 0 {
                    let leave: Vec<Slot> = (0..random.below(4))
                        .map(|_| any(random, &defined))
                        .collect();
                    ops.push(Op {
                        code: Code::Guard,
                        aux: u8::from(random.below(2) == 0),
                        dst: 0,
                        a: condition,
                        b: 0,
                        imm: leaves.len() as u64,
                    });
                    leaves.push(leave);
                } else {
                    let dst = frame.len() as Slot;
                    frame.push(0);
                    ops.push(Op {
                        code: Code::Select,
                        aux: 0,
                        dst,
                        a: any(random, &defined),
                        b: any(random, &defined),
                        imm: u64::from(condition),
                    });
                    defined.push(dst);
                }
            }
            14..=18 => {
                let generic = random_generic(random, &defined, &wides, dst);
                let out = generic.dst();
                frame.push(0);
                defined.push(dst);
                if out.wide {
                    frame.push(0);
                    defined.push(dst + 1);
                    wides.push(dst);
                }
                ops.push(Op {
                    code: Code::Generic,
                    aux: 0,
                    dst: 0,
                    a: 0,
                    b: 0,
                    imm: generics.len() as u64,
                });
                generics.push(generic);
            }
            0 => {
                let reads: Vec<Slot> = (0..random.below(4))
                    .map(|_| any(random, &defined))
                    .collect();
                let writes: Vec<Slot> = (0..1 + random.below(2)).map(|n| dst + n as Slot).collect();
                frame.extend(writes.iter().map(|_| 0));
                defined.extend(&writes);
                ops.push(Op {
                    code: Code::Call,
                    aux: 0,
                    dst: 0,
                    a: 0,
                    b: 0,
                    imm: calls.len() as u64,
                });
                // Half of the calls go to their own function (H12), and a
                // third of those with their words in registers (J13).
                let how = random.below(6);
                let direct =
                    (how < 3).then_some((direct as Thunk as usize as u64, calls.len() as u64));
                let registers = (how == 0).then(|| Registers {
                    function: fold_of(reads.len()),
                    args: reads.clone(),
                    results: writes.clone(),
                });
                calls.push(Effect {
                    reads,
                    writes,
                    leave: None,
                    direct,
                    condition: None,
                    registers,
                    fence: false,
                    state: None,
                    atomic: None,
                });
            }
            1 => {
                // A guard that holds most of the time.
                let leave: Vec<Slot> = (0..random.below(5))
                    .map(|_| any(random, &defined))
                    .collect();
                let condition = any(random, &defined);
                ops.push(Op {
                    code: Code::Guard,
                    aux: u8::from(random.below(8) != 0),
                    dst: 0,
                    a: condition,
                    b: 0,
                    imm: leaves.len() as u64,
                });
                leaves.push(leave);
            }
            _ => {
                let code = PURE[random.below(PURE.len() as u64) as usize];
                let (a, b, c) = (
                    any(random, &defined),
                    any(random, &defined),
                    any(random, &defined),
                );
                ops.push(operation(random, code, dst, a, b, c));
                frame.push(0);
                defined.push(dst);
            }
        }
    }
    let mut outputs = Vec::new();
    for register in 0..(1 + random.below(16) as u32) {
        // Some outputs are values of two words.
        let place = if random.below(4) == 0 {
            Place {
                slot: wides[random.below(wides.len() as u64) as usize],
                wide: true,
            }
        } else {
            Place {
                slot: defined[random.below(defined.len() as u64) as usize],
                wide: false,
            }
        };
        outputs.push((register, place));
    }
    Block {
        ops,
        generics,
        frame,
        calls,
        leaves,
        inputs: (1..1 + inputs)
            .map(|n| {
                (
                    Place {
                        slot: n,
                        wide: false,
                    },
                    // Inputs from slots that outputs also write.
                    u32::from(n - 1) % 16,
                )
            })
            .collect(),
        outputs,
        memory,
        narrow: NARROW,
    }
}

#[test]
fn random_blocks_spill_call_and_leave_as_the_interpreter_does() {
    let mut jit = Jit::with_capacity(4 << 20).expect("a code region");
    let mut random = Random(0xfeed_face_dead_beef);
    let mut left = 0;
    for round in 0..3000 {
        let count = 1 + random.below(if round % 10 == 0 { 400 } else { 60 }) as usize;
        let block = random_block(&mut random, count);
        let mut slots = [0u128; 16];
        for slot in &mut slots {
            *slot = u128::from(random.value());
        }
        let mut expected = slots;
        let (code, words) = interpret(&block, &mut expected, &mut []);
        let mut got = slots;
        let (got_code, got_words, _) = compiled(&mut jit, &block, &mut got, 100);
        assert_eq!(got_code, code, "round {round}");
        if code == DONE {
            assert_eq!(got, expected, "round {round}");
        } else {
            left += 1;
            // A block that leaves writes no slot: the words of the leave are
            // in the frame.
            assert_eq!(got, slots, "round {round}");
            assert_eq!(got_words, words, "round {round}");
        }
    }
    assert!(left > 100, "{left} blocks left through a guard");
}

/// Operands at the edges of the orders of 32 and 64 bits.
const EDGES: [u64; 14] = [
    0,
    1,
    2,
    0x7fff_ffff,
    0x8000_0000,
    0x8000_0001,
    0xffff_ffff,
    0x1_0000_0000,
    0x7fff_ffff_ffff_ffff,
    0x8000_0000_0000_0000,
    0x8000_0000_7fff_ffff,
    0xffff_ffff_8000_0000,
    u64::MAX - 1,
    u64::MAX,
];

/// H8a: a comparison that a select or a guard reads next is host flags.
/// Every comparison, unsigned and signed at both widths, with its operands
/// in registers, in the state and constant, against the interpreter on the
/// edges of the orders.
#[test]
fn comparisons_read_as_host_flags_give_what_the_interpreter_gives() {
    let mut jit = Jit::with_capacity(16 << 20).expect("a code region");
    let codes = [
        Code::Equal,
        Code::NotEqual,
        Code::Less,
        Code::LessEqual,
        Code::IsZero,
    ];
    let mut random = Random(0x0e85_0001);
    let mut rounds = 0;
    for code in codes {
        // 0: unsigned, 32 and 64: the operands flipped at that width, 2
        // and 3: the conjunction of the operands at 64 and 32 bits compared
        // with zero.
        for flip in [0u8, 32, 64, 2, 3] {
            if flip < 32 && flip != 0 && matches!(code, Code::Less | Code::LessEqual) {
                continue;
            }
            // 0: a select, 1 and 2: a guard that expects zero or not.
            for consumer in 0..3 {
                // Which operands are constants.
                for constants in 0..4u8 {
                    for _ in 0..40 {
                        let x = EDGES[random.below(EDGES.len() as u64) as usize];
                        let y = EDGES[random.below(EDGES.len() as u64) as usize];
                        // Words 1, 2: inputs x and y. 3, 4: constants x and
                        // y. 5: the sign. 6, 7: flips. 8: the condition. 9,
                        // 10: what the select picks from. 11: its result.
                        let (sign, mask) = match flip {
                            32 => (1u64 << 31, u64::from(u32::MAX)),
                            _ => (1 << 63, u64::MAX),
                        };
                        let frame = vec![0, 0, 0, x, y, sign, 0, 0, 0, 0, 0, 0];
                        let left = if constants & 1 != 0 { 3 } else { 1 };
                        let right = if constants & 2 != 0 { 4 } else { 2 };
                        let mut ops = Vec::new();
                        let (mut a, mut b) = (left, right);
                        if flip == 2 || flip == 3 {
                            ops.push(Op {
                                code: Code::And,
                                aux: 0,
                                dst: 6,
                                a: left,
                                b: right,
                                imm: if flip == 2 {
                                    u64::MAX
                                } else {
                                    u64::from(u32::MAX)
                                },
                            });
                            // Word 0 is the constant zero.
                            (a, b) = (6, 0);
                        } else if flip != 0 {
                            ops.push(Op {
                                code: Code::Xor,
                                aux: 0,
                                dst: 6,
                                a: left,
                                b: 5,
                                imm: mask,
                            });
                            // A constant operand is flipped already.
                            if constants & 2 == 0 {
                                ops.push(Op {
                                    code: Code::Xor,
                                    aux: 0,
                                    dst: 7,
                                    a: right,
                                    b: 5,
                                    imm: mask,
                                });
                                b = 7;
                            }
                            a = 6;
                        }
                        ops.push(Op {
                            code,
                            aux: 0,
                            dst: 8,
                            a,
                            b,
                            imm: 0,
                        });
                        let mut leaves = Vec::new();
                        if consumer == 0 {
                            ops.push(Op {
                                code: Code::Select,
                                aux: 0,
                                dst: 11,
                                a: 9,
                                b: 10,
                                imm: 8,
                            });
                        } else {
                            ops.push(Op {
                                code: Code::Guard,
                                aux: consumer - 1,
                                dst: 0,
                                a: 8,
                                b: 0,
                                imm: 0,
                            });
                            leaves.push(vec![1, 2, 9]);
                        }
                        let block = Block {
                            ops,
                            generics: Vec::new(),
                            frame,
                            calls: Vec::new(),
                            leaves,
                            inputs: vec![(word(1), 0), (word(2), 1), (word(9), 2), (word(10), 3)],
                            outputs: vec![(0, word(11)), (1, word(1))],
                            memory: Memory::Thunk,
                            narrow: 0,
                        };
                        let mut slots = [
                            u128::from(x),
                            u128::from(y),
                            u128::from(random.value()),
                            u128::from(random.value()),
                        ];
                        let mut expected = slots;
                        let (code_expected, words) = interpret(&block, &mut expected, &mut []);
                        let (got_code, got_words, _) = compiled(&mut jit, &block, &mut slots, 100);
                        let what = format!("{:?}", block.ops);
                        assert_eq!(got_code, code_expected, "{what} on {x:#x} {y:#x}");
                        assert_eq!(got_words, words, "{what} on {x:#x} {y:#x}");
                        if code_expected == DONE {
                            assert_eq!(slots, expected, "{what} on {x:#x} {y:#x}");
                        }
                        rounds += 1;
                    }
                }
            }
        }
    }
    assert!(
        jit.stats.fused >= rounds,
        "{} of {rounds} fused",
        jit.stats.fused
    );
}

/// H8c: a lazy condition runs its form for a kind that has one and calls
/// the thunk for any other, for every host test on the edges.
#[test]
fn lazy_conditions_run_their_forms_inline_and_call_for_other_kinds() {
    let mut jit = Jit::with_capacity(16 << 20).expect("a code region");
    let conds = [
        Cond::O,
        Cond::No,
        Cond::B,
        Cond::Ae,
        Cond::E,
        Cond::Ne,
        Cond::Be,
        Cond::A,
        Cond::S,
        Cond::Ns,
        Cond::L,
        Cond::Ge,
        Cond::Le,
        Cond::G,
    ];
    let mut tests = vec![
        FlagTest::Always(false),
        FlagTest::Always(true),
        FlagTest::Table(0xa5c3),
        FlagTest::Table(1),
    ];
    for operation in [FlagOperation::Sub, FlagOperation::Add, FlagOperation::Test] {
        for wide in [false, true] {
            for cond in conds {
                tests.push(FlagTest::Host {
                    operation,
                    wide,
                    cond,
                });
            }
        }
    }
    let mut random = Random(0x0e85_0002);
    let mut stubs = 0;
    for test in tests {
        for constant_kind in [false, true] {
            for _ in 0..60 {
                let a = EDGES[random.below(EDGES.len() as u64) as usize];
                let b = EDGES[random.below(EDGES.len() as u64) as usize];
                // Kind 9 has the form, 3 an explicit one, 5 none.
                let kind = [9u64, 3, 5][random.below(3) as usize];
                // Words 1: the kind, 2, 3: a, b, 4: the condition, 5: the
                // result, 6: the kind as a constant.
                let frame = vec![0, 0, 0, 0, 11, 0, kind];
                let kind_word = if constant_kind { 6 } else { 1 };
                let lazy = LazyCondition {
                    kind: kind_word,
                    a: 2,
                    b: 3,
                    code: 4,
                    code_value: 11,
                    result: 5,
                    cases: vec![(9, test), (3, FlagTest::Table(0x0ff0))].into(),
                };
                let calls = vec![Effect {
                    reads: vec![kind_word, 2, 3, 4],
                    writes: vec![5],
                    leave: None,
                    direct: None,
                    condition: Some(lazy),
                    registers: None,
                    fence: false,
                    state: None,
                    atomic: None,
                }];
                let block = Block {
                    generics: Vec::new(),
                    ops: vec![Op {
                        code: Code::Call,
                        aux: 0,
                        dst: 0,
                        a: 0,
                        b: 0,
                        imm: 0,
                    }],
                    frame,
                    calls,
                    leaves: Vec::new(),
                    inputs: vec![(word(1), 0), (word(2), 1), (word(3), 2)],
                    outputs: vec![(0, word(5)), (1, word(2))],
                    memory: Memory::Thunk,
                    narrow: 0,
                };
                let mut slots = [u128::from(kind), u128::from(a), u128::from(b)];
                let mut expected = slots;
                interpret(&block, &mut expected, &mut []);
                let (code, _, thunk_calls) = compiled(&mut jit, &block, &mut slots, 100);
                assert_eq!(code, DONE);
                assert_eq!(slots, expected, "{test:?} kind {kind} on {a:#x} {b:#x}");
                assert_eq!(thunk_calls, u64::from(kind == 5), "{test:?} kind {kind}");
                stubs += thunk_calls;
            }
        }
    }
    assert!(stubs > 0);
    assert!(jit.stats.lazy > 0);
}

/// The forms of a lazy condition are those of its one condition: where the
/// word of the condition is not the constant they are for, the call runs.
#[test]
fn a_lazy_condition_for_another_code_is_a_call() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let lazy = LazyCondition {
        kind: 1,
        a: 2,
        b: 3,
        code: 4,
        code_value: 12,
        result: 5,
        cases: vec![(1, FlagTest::Always(true))].into(),
    };
    let block = Block {
        ops: vec![Op {
            code: Code::Call,
            aux: 0,
            dst: 0,
            a: 0,
            b: 0,
            imm: 0,
        }],
        generics: Vec::new(),
        frame: vec![0, 0, 0, 0, 11, 0],
        calls: vec![Effect {
            reads: vec![1, 2, 3, 4],
            writes: vec![5],
            leave: None,
            direct: None,
            condition: Some(lazy),
            registers: None,
            fence: false,
            state: None,
            atomic: None,
        }],
        leaves: Vec::new(),
        inputs: vec![(word(1), 0), (word(2), 1), (word(3), 2)],
        outputs: vec![(0, word(5))],
        memory: Memory::Thunk,
        narrow: 0,
    };
    let mut slots = [1u128, 2, 3];
    let (_, _, thunk_calls) = compiled(&mut jit, &block, &mut slots, 100);
    assert_eq!((thunk_calls, jit.stats.lazy), (1, 0));
}

/// The definitions of the host flags that the forms are checked against.
#[test]
fn the_host_flags_are_those_of_the_definitions() {
    for a in EDGES {
        for b in EDGES {
            let (cf, zf, sf, of) = sub_flags(a, b, true);
            assert_eq!(cf, a < b);
            assert_eq!(zf, a == b);
            assert_eq!(sf, (a.wrapping_sub(b) as i64) < 0);
            assert_eq!(of, (a as i64).checked_sub(b as i64).is_none());
            let (cf, zf, sf, of) = sub_flags(a, b, false);
            let (a32, b32) = (a as u32, b as u32);
            assert_eq!(cf, a32 < b32);
            assert_eq!(zf, a32 == b32);
            assert_eq!(sf, (a32.wrapping_sub(b32) as i32) < 0);
            assert_eq!(of, (a32 as i32).checked_sub(b32 as i32).is_none());
            let (cf, zf, sf, of) = add_flags(a, b, true);
            assert_eq!(cf, a.checked_add(b).is_none());
            assert_eq!(zf, a.wrapping_add(b) == 0);
            assert_eq!(sf, (a.wrapping_add(b) as i64) < 0);
            assert_eq!(of, (a as i64).checked_add(b as i64).is_none());
            let (cf, _, _, of) = add_flags(a, b, false);
            assert_eq!(cf, a32.checked_add(b32).is_none());
            assert_eq!(of, (a32 as i32).checked_add(b32 as i32).is_none());
        }
    }
}

#[test]
fn the_head_of_a_block_takes_its_count_from_the_budget() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let block = Block {
        ops: Vec::new(),
        generics: Vec::new(),
        frame: vec![0, 5],
        calls: Vec::new(),
        leaves: Vec::new(),
        inputs: Vec::new(),
        outputs: vec![(
            0,
            Place {
                slot: 1,
                wide: false,
            },
        )],
        memory: Memory::Thunk,
        narrow: 0,
    };
    let mut slots = [0u128; 1];
    let (code, _, _) = compiled(&mut jit, &block, &mut slots, 0);
    assert_eq!((code, slots[0]), (BUDGET, 0));
    let (code, _, _) = compiled(&mut jit, &block, &mut slots, 1);
    assert_eq!((code, slots[0]), (DONE, 5));
}

#[test]
fn a_form_that_the_host_lacks_is_refused() {
    let mut jit = Jit::with_features(1 << 20, Features::default()).expect("a code region");
    let op = Op {
        code: Code::PopCount,
        aux: 64,
        dst: 2,
        a: 1,
        b: 0,
        imm: u64::MAX,
    };
    let frame = [0u64; 3];
    let outputs = [(
        0,
        Place {
            slot: 2,
            wide: false,
        },
    )];
    let inputs = [(
        Place {
            slot: 1,
            wide: false,
        },
        0,
    )];
    let shape = Shape {
        ops: &[op],
        generics: &[],
        frame: &frame,
        accesses: &[],
        calls: &[],
        leaves: &[],
        inputs: &inputs,
        outputs: &outputs,
        instructions: 1,
        chain: None,
        next: None,
        memory: Memory::Thunk,
        sides: &[],
        narrow: 0,
        shared: None,
    };
    assert_eq!(jit.compile(&shape), Err(Refused::Form(Code::PopCount)));
    let rbit = Op {
        code: Code::ReverseBits,
        ..op
    };
    let shape = Shape {
        ops: &[rbit],
        ..shape
    };
    // RBIT needs no extension of the host (3e J6).
    assert!(jit.compile(&shape).is_ok());
}

#[test]
fn a_full_region_starts_a_new_generation() {
    let mut jit = Jit::with_capacity(64 << 10).expect("a code region");
    let mut random = Random(3);
    let block = random_block(&mut random, 50);
    let mut first = None;
    for _ in 0..2000 {
        let shape = Shape {
            ops: &block.ops,
            generics: &block.generics,
            frame: &block.frame,
            accesses: &[],
            calls: &block.calls,
            leaves: &block.leaves,
            inputs: &block.inputs,
            outputs: &block.outputs,
            instructions: 1,
            chain: None,
            next: None,
            memory: Memory::Thunk,
            sides: &[],
            narrow: 0,
            shared: None,
        };
        let entry = jit.compile(&shape).expect("a block");
        let first = *first.get_or_insert(entry);
        if !jit.current(&first) {
            assert!(jit.stats.resets > 0);
            return;
        }
    }
    panic!("the region never filled");
}

#[test]
fn the_perf_map_names_the_trampoline_and_each_block() {
    assert_eq!(
        crate::perf::line(0x7f00_1000, 0x40, "a\nb"),
        "7f001000 40 a b\n"
    );
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut random = Random(5);
    let block = random_block(&mut random, 20);
    let shape = Shape {
        ops: &block.ops,
        generics: &block.generics,
        frame: &block.frame,
        accesses: &[],
        calls: &block.calls,
        leaves: &block.leaves,
        inputs: &block.inputs,
        outputs: &block.outputs,
        instructions: 1,
        chain: None,
        next: None,
        memory: Memory::Thunk,
        sides: &[],
        narrow: 0,
        shared: None,
    };
    // Off: nothing is written.
    let entry = jit.compile(&shape).expect("a block");
    jit.name(&entry, "not named").expect("no map, no write");
    jit.set_perf_map(true).expect("the perf map opens");
    let entry = jit.compile(&shape).expect("a block");
    jit.name(&entry, "a64 0x1000 test block")
        .expect("a line of the map");
    let map = std::fs::read_to_string(crate::perf::path()).expect("the perf map");
    let line = format!(
        "{:x} {:x} a64 0x1000 test block",
        entry.address, entry.bytes
    );
    assert!(map.lines().any(|l| l == line), "{map}");
    assert!(
        map.lines().any(|l| l.ends_with(" vmlab-hv-jit enter")),
        "{map}"
    );
    assert!(!map.contains("not named"));
    let _ = std::fs::remove_file(crate::perf::path());
}

#[test]
fn written_words_are_the_results_and_the_inputs_and_the_rest_are_constants() {
    let mut random = Random(9);
    for _ in 0..50 {
        let block = random_block(&mut random, 30);
        let shape = Shape {
            ops: &block.ops,
            generics: &block.generics,
            frame: &block.frame,
            accesses: &[],
            calls: &block.calls,
            leaves: &block.leaves,
            inputs: &block.inputs,
            outputs: &block.outputs,
            instructions: 1,
            chain: None,
            next: None,
            memory: Memory::Thunk,
            sides: &[],
            narrow: 0,
            shared: None,
        };
        let written = crate::emit::written(&shape).expect("a block");
        assert_eq!(written.len(), block.frame.len());
        for op in &block.ops {
            if (op.code as u8) < vmlab_hv_tcg_ir::block::FIRST_EFFECT && op.code != Code::Generic {
                assert!(written[usize::from(op.dst)], "{op:?}");
            }
        }
        for (place, _) in &block.inputs {
            assert!(written[usize::from(place.slot)]);
        }
    }
}

#[test]
fn a_seeded_defect_makes_an_add_subtract() {
    // add, of the inputs, to the output: 5 + 3 is 2 with the defect.
    let frame = vec![0u64; 3];
    let ops = [Op {
        code: Code::Add,
        aux: 64,
        dst: 2,
        a: 0,
        b: 1,
        imm: u64::MAX,
    }];
    let inputs = [
        (
            Place {
                slot: 0,
                wide: false,
            },
            0,
        ),
        (
            Place {
                slot: 1,
                wide: false,
            },
            1,
        ),
    ];
    let outputs = [(
        2,
        Place {
            slot: 2,
            wide: false,
        },
    )];
    let shape = Shape {
        ops: &ops,
        generics: &[],
        frame: &frame,
        accesses: &[],
        calls: &[],
        leaves: &[],
        inputs: &inputs,
        outputs: &outputs,
        instructions: 1,
        chain: None,
        next: None,
        memory: Memory::Thunk,
        sides: &[],
        narrow: 0,
        shared: None,
    };
    for (defect, expected) in [(crate::Defect::None, 8), (crate::Defect::AddSubtracts, 2)] {
        let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
        jit.seed_defect(defect);
        let entry = jit.compile(&shape).expect("a block");
        let mut slots = [5u128, 3, 0];
        let mut run_frame = frame.clone();
        let mut env = Env {
            ops: ops.to_vec(),
            frame: run_frame.as_mut_ptr(),
            words: run_frame.len(),
            calls: Vec::new(),
            ..Env::base()
        };
        let mut context = jit.context(10, thunk, (&raw mut env).cast());
        // SAFETY: the entry was just compiled from this block, and the
        // slots and the frame are as large as it names.
        let code = unsafe {
            jit.enter(
                &entry,
                &raw mut context,
                slots.as_mut_ptr(),
                run_frame.as_mut_ptr(),
            )
        };
        assert_eq!((code, slots[2]), (DONE, expected), "{defect:?}");
    }
}

/// A block of one instruction that adds 1 to the register 0 and moves the
/// PC (the register 1) by the constant 0 or to the value of the register 2:
/// it chains to itself through a linked jump or through the jump cache.
struct Looping {
    frame: Vec<u64>,
    ops: Vec<Op>,
    inputs: Vec<(Place, u32)>,
    outputs: Vec<(u32, Place)>,
    /// A miss of the jump cache asks the thunk (`Chain::serve`).
    serve: bool,
    /// The key that it was compiled with last.
    key: u64,
}

fn word(slot: Slot) -> Place {
    Place { slot, wide: false }
}

impl Looping {
    fn new() -> Self {
        // Word 1 is the register 0, 2 the sum, 3 the constant 1, 4 the
        // distance 0, 5 the register 2.
        let mut frame = vec![0u64; 6];
        frame[3] = 1;
        Self {
            frame,
            ops: vec![Op {
                code: Code::Add,
                aux: 0,
                dst: 2,
                a: 1,
                b: 3,
                imm: u64::MAX,
            }],
            inputs: vec![(word(1), 0), (word(5), 2)],
            outputs: vec![(0, word(2))],
            serve: false,
            key: 0,
        }
    }

    fn compile(&mut self, jit: &mut Jit, kind: NextPc, key: u64) -> Entry {
        self.compile_as(jit, kind, key, 0x7a6)
    }

    /// `compile`, for a block that names itself `tag`.
    fn compile_as(&mut self, jit: &mut Jit, kind: NextPc, key: u64, tag: u64) -> Entry {
        self.key = key;
        let frame = self.frame.as_mut_ptr() as u64;
        let shape = Shape {
            ops: &self.ops,
            generics: &[],
            frame: &self.frame,
            accesses: &[],
            calls: &[],
            leaves: &[],
            inputs: &self.inputs,
            outputs: &self.outputs,
            instructions: 1,
            chain: Some(Chain {
                frame,
                tag,
                key,
                side_key: key,
                page_offset: 0x100,
                sites: true,
                jumps: true,
                verify: false,
                serve: self.serve,
                terminal: false,
            }),
            next: Some(Next { pc: 1, kind }),
            memory: Memory::Thunk,
            sides: &[],
            narrow: 0,
            shared: None,
        };
        jit.compile(&shape).expect("a block that the emitter takes")
    }

    /// Run from `entry` with `budget`: the code it left with, and the
    /// context after.
    fn run(
        &mut self,
        jit: &Jit,
        entry: &Entry,
        slots: &mut [u128; 3],
        budget: i64,
    ) -> (u64, Context) {
        let (code, context, _) = self.run_served(jit, entry, slots, budget, 0);
        (code, context)
    }

    /// `run`, with a thunk that answers a miss of the jump cache with
    /// `serve`: the code, the context after, and the count of those misses.
    fn run_served(
        &mut self,
        jit: &Jit,
        entry: &Entry,
        slots: &mut [u128; 3],
        budget: i64,
        serve: u64,
    ) -> (u64, Context, u64) {
        let mut env = Env {
            ops: self.ops.clone(),
            frame: self.frame.as_mut_ptr(),
            words: self.frame.len(),
            calls: Vec::new(),
            serve,
            ..Env::base()
        };
        let mut context = jit.context(budget, thunk, (&raw mut env).cast());
        // SAFETY: the entry was compiled from this block, whose frame is
        // alive, and the slots are as many as it names.
        let code = unsafe {
            jit.enter(
                entry,
                &raw mut context,
                slots.as_mut_ptr(),
                self.frame.as_mut_ptr(),
            )
        };
        // The shared lookup names the key of the block that came to it.
        assert!(env.jumps == 0 || u64::from(env.asked) == self.key);
        (code, context, env.jumps)
    }
}

#[test]
fn a_miss_of_the_jump_cache_asks_the_thunk_and_goes_on_to_the_code_it_gives() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    block.serve = true;
    let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    let pc = 0x4000_0100u64;
    let mut slots = [0u128, u128::from(pc), u128::from(pc)];
    // The thunk has no code: the block leaves with `LOOKUP`, after one ask.
    let (code, context, jumps) = block.run_served(&jit, &entry, &mut slots, 100, 0);
    assert_eq!((code, context.hits, jumps), (LOOKUP, 0, 1));
    assert_eq!(slots[0], 1);
    // The thunk gives the code: the run goes on until its budget, with no
    // return to the owner, every turn through the thunk.
    let (code, context, jumps) = block.run_served(&jit, &entry, &mut slots, 20, entry.address);
    assert_eq!(
        (code, context.budget, context.hits, jumps),
        (BUDGET, 0, 0, 20)
    );
    assert_eq!(slots[0], 21);
    // A filled entry hits inline and asks nothing.
    jit.fill(pc, 9, 12, &entry);
    let (code, context, jumps) = block.run_served(&jit, &entry, &mut slots, 20, 0);
    assert_eq!((code, context.hits, jumps), (BUDGET, 20, 0));
    // A block that does not ask leaves at a miss without a call.
    let mut plain = Looping::new();
    let entry = plain.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    slots[2] = u128::from(pc + 4);
    let (code, _, jumps) = plain.run_served(&jit, &entry, &mut slots, 20, entry.address);
    assert_eq!((code, jumps), (LOOKUP, 0));
}

#[test]
fn the_hot_code_is_counted_by_its_parts() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let entry = Looping::new().compile(&mut jit, NextPc::Absolute(word(5)), 9);
    let part = |name: &str| {
        let at = HOT_PARTS.iter().position(|part| *part == name);
        jit.stats.hot[at.expect("a part")]
    };
    assert_eq!(jit.stats.guest, 1);
    // One `Add` and one output, and no access and no call.
    for name in ["head", "one word", "write-back", "next PC", "jump cache"] {
        assert!(part(name) > 0, "{name}: {:?}", jit.stats.hot);
    }
    for name in ["loads", "stores", "two words", "calls and guards"] {
        assert_eq!(part(name), 0, "{name}: {:?}", jit.stats.hot);
    }
    // The rest of the code is the stubs.
    assert!(jit.stats.hot.iter().sum::<u64>() < u64::from(entry.bytes));
}

#[test]
fn a_block_counts_only_where_it_is_asked() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let pc = 0x4000_0100u64;
    // The shared lookup has a form that counts and one that does not. The
    // code of an access is in `an_access_at_a_register_and_a_displacement_is_short`.
    for counting in [false, true] {
        jit.counting = counting;
        let mut block = Looping::new();
        let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
        jit.fill(pc, 9, 12, &entry);
        let mut slots = [0u128, u128::from(pc), u128::from(pc)];
        let (code, context) = block.run(&jit, &entry, &mut slots, 10);
        assert_eq!((code, slots[0]), (BUDGET, 10));
        assert_eq!(context.hits, if counting { 10 } else { 0 });
    }
}

/// Card #3133: the lookup that all blocks share runs no more instructions,
/// with the constant and the jump that lead to it, than the one that each
/// block had.
#[test]
fn the_shared_lookup_is_short() {
    let mut asm = Asm::new();
    let exit = asm.label();
    asm.bind(exit);
    emit::lookup(&mut asm, exit, false, false);
    // Eleven instructions to the hit, then the exit code and its jump. Each
    // block held thirteen, and has a constant and a jump in their place. The
    // look at the second entry is apart.
    assert!(asm.hot_len() <= 57, "{}", asm.hot_len());
    // The place that the code computes is `jump_index`, in bytes.
    for (pc, number) in [
        (0x4000_0100u64, 0u32),
        (u64::MAX - 7, 3),
        (0x1_0000_2f3e, 77),
    ] {
        let mask = ((JUMP_SETS - 1) << JUMP_SHIFT) as u64;
        let place = ((pc << (JUMP_SHIFT - 2)) ^ jump_salt(number)) & mask;
        assert_eq!(
            place as usize,
            jump_index(pc, jump_salt(number)) << JUMP_SHIFT
        );
    }
}

/// Card #3133: the head of a block holds no tag, and the owner still finds
/// the block that left, whatever it leaves by.
#[test]
fn a_block_names_itself_where_it_leaves() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    jit.counting = false;
    let pc = 0x4000_0100u64;
    let mut slots = [0u128, u128::from(pc), 0];
    let (mut first, mut second) = (Looping::new(), Looping::new());
    let tags = [0x7f00_1234_5670, 0x7f00_1234_5680];
    let a = first.compile_as(&mut jit, NextPc::Relative(word(4)), 9, tags[0]);
    // The frame in ten bytes, the budget in five and its jump in six.
    assert!(jit.stats.hot[0] <= 21, "{:?}", jit.stats.hot);
    let b = second.compile_as(&mut jit, NextPc::Relative(word(4)), 9, tags[1]);
    assert!(jit.link(&a, 0, &b));
    // The first block at its spent budget, the second one at its own, and
    // the second one at its jump that is not linked.
    for (budget, code, tag) in [
        (0, BUDGET, tags[0]),
        (1, BUDGET, tags[1]),
        (9, CHAIN, tags[1]),
    ] {
        slots[1] = u128::from(pc);
        let (left, context) = first.run(&jit, &a, &mut slots, budget);
        assert_eq!((left, context.block as u64), (code, tag));
    }
}

/// Card #3133: a block whose every next PC is a jump that can be linked has
/// no lookup in the jump cache, and one that has another next PC keeps it.
#[test]
fn a_block_with_only_linked_targets_has_no_lookup() {
    let lookup = HOT_PARTS.len() - 1;
    let mut slots = [0u128; 3];
    for far in [false, true] {
        let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
        // The register 2 picks the distance: 8, or 16 bytes back, which is
        // in the page of the block (`page_offset` 0x100), or a page back.
        let back = if far { -4096i64 } else { -16 };
        let mut block = Looping::new();
        block.frame.extend([8, back as u64, 0]);
        block.ops.push(Op {
            code: Code::Select,
            aux: 0,
            dst: 8,
            a: 6,
            b: 7,
            imm: 5,
        });
        let entry = block.compile(&mut jit, NextPc::Relative(word(8)), 9);
        assert_eq!(usize::from(entry.site_count), if far { 1 } else { 2 });
        // The key in at most five bytes, and a jump to the shared lookup.
        assert!(jit.stats.hot[lookup] <= if far { 10 } else { 0 });
        let pc = 0x4000_0100u64;
        for (pick, distance) in [(3, 8), (0, back)] {
            slots[1] = u128::from(pc);
            slots[2] = pick;
            let (code, _) = block.run(&jit, &entry, &mut slots, 10);
            let expected = match (pick, far) {
                (0, true) => LOOKUP,
                (0, false) => CHAIN + 1,
                _ => CHAIN,
            };
            assert_eq!(code, expected, "{pick} {far}");
            assert_eq!(slots[1], u128::from(pc.wrapping_add_signed(distance)));
        }
    }
    // One constant distance: a jump, and nothing to compare.
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    block.frame[4] = 32;
    let entry = block.compile(&mut jit, NextPc::Relative(word(4)), 9);
    assert_eq!((entry.site_count, jit.stats.hot[lookup]), (1, 0));
    slots[1] = 0x4000_0100;
    let (code, _) = block.run(&jit, &entry, &mut slots, 10);
    assert_eq!((code, slots[1]), (CHAIN, 0x4000_0120));
}

#[test]
fn an_entry_of_the_jump_cache_hits_only_in_its_address_space() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    let pc = 0x4000_0100u64;
    let mut slots = [0u128, u128::from(pc), u128::from(pc)];
    jit.set_jump_space(1);
    jit.fill(pc, 9, 12, &entry);
    let (code, context) = block.run(&jit, &entry, &mut slots, 10);
    assert_eq!((code, context.hits), (BUDGET, 10));
    // Another space: a miss, inline and in `jump_target`.
    jit.set_jump_space(2);
    assert_eq!(jit.jump_target(pc, 9), None);
    let (code, context) = block.run(&jit, &entry, &mut slots, 10);
    assert_eq!((code, context.hits), (LOOKUP, 0));
    // The first space again: the entry was kept.
    jit.set_jump_space(1);
    assert_eq!(jit.jump_target(pc, 9), Some(entry.address));
    let (code, context) = block.run(&jit, &entry, &mut slots, 10);
    assert_eq!((code, context.hits), (BUDGET, 10));
    assert_eq!(jit.stats.spaces, 3);
    // An emptied cache misses in every space.
    jit.clear_jumps();
    assert_eq!(jit.jump_target(pc, 9), None);
    // Any name of a space keeps the bits of the key and of the generation.
    jit.set_jump_space(u64::MAX);
    jit.fill(pc, 9, 12, &entry);
    assert_eq!(jit.jump_target(pc, 9), Some(entry.address));
    assert_eq!(jit.jump_target(pc, 8), None);
}

/// Card #3048: with the places spread, one PC keeps an entry in each of the
/// spaces that ran it, compiled code looks at the place of its own space, and
/// a drop of the space of now takes its entry alone. Without, the last fills
/// stay, one for each way.
#[test]
fn one_pc_keeps_an_entry_in_each_address_space_where_the_places_are_spread() {
    for spread in [false, true] {
        let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
        if spread {
            jit.spread_jump_spaces();
        }
        let mut block = Looping::new();
        let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
        let pc = 0x4000_0100u64;
        let mut slots = [0u128, u128::from(pc), u128::from(pc)];
        let spaces = [1u64, 2, 3, 1 << 16 | 1];
        for space in spaces {
            jit.set_jump_space(space);
            jit.fill(pc, 9, 12, &entry);
        }
        let mut hits = |jit: &mut Jit, space: u64| {
            jit.set_jump_space(space);
            let (code, context) = block.run(jit, &entry, &mut slots, 10);
            let hit = jit.jump_target(pc, 9).is_some();
            assert_eq!(context.hits, if hit { 10 } else { 0 });
            assert_eq!(code, if hit { BUDGET } else { LOOKUP });
            hit
        };
        for space in spaces {
            assert_eq!(
                hits(&mut jit, space),
                spread || spaces[2..].contains(&space)
            );
        }
        // The space of now, then one that does not run.
        jit.set_jump_space(2);
        jit.drop_jump_space(2);
        assert!(!hits(&mut jit, 2));
        jit.drop_jump_space(3);
        assert!(!hits(&mut jit, 3));
        assert_eq!(hits(&mut jit, 1), spread);
        // The page, in every space.
        jit.drop_jump_pages(pc >> 12, 1);
        for space in spaces {
            assert!(!hits(&mut jit, space));
        }
    }
}

/// Card #3048: a run that goes on after its thunk changed the space looks at
/// the places of the new space (`tag_context`).
#[test]
fn a_context_is_tagged_with_the_places_of_the_space_of_now() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    jit.spread_jump_spaces();
    jit.set_jump_space(1);
    let mut context = jit.context(10, thunk, std::ptr::null_mut());
    let before = (context.jump_generation, context.jump_salt);
    assert!(jit.set_jump_space_shared(2));
    // SAFETY: nothing runs with the context.
    unsafe { jit.tag_context(&raw mut context) };
    let now = (context.jump_generation, context.jump_salt);
    assert_eq!(now, (jit.jump_tag(), jit.jump_salt.get()));
    assert!(now.0 != before.0 && now.1 != before.1);
}

#[test]
fn the_numbers_of_the_address_spaces_start_again_on_an_empty_jump_cache() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    let pc = 0x4000_0100u64;
    jit.set_jump_space(3);
    jit.fill(pc, 9, 12, &entry);
    jit.set_jump_space(7);
    jit.fill(pc + 4, 9, 12, &entry);
    // Each drop of the space of now takes a number, more than there are.
    for n in 0..(1u32 << 17) + 10 {
        jit.fill(pc + 8, 9, 12, &entry);
        assert_eq!(jit.jump_target(pc + 8, 9), Some(entry.address), "{n}");
        jit.drop_jump_space(7);
        assert_eq!(jit.jump_target(pc + 8, 9), None, "{n}");
        assert_eq!(jit.jump_target(pc + 4, 9), None, "{n}");
    }
    // The other space went with the turn of the numbers, and works again.
    jit.set_jump_space(3);
    assert_eq!(jit.jump_target(pc, 9), None);
    jit.fill(pc, 9, 12, &entry);
    assert_eq!(jit.jump_target(pc, 9), Some(entry.address));
}

/// Card #2990: a drop of pages takes the entries of every mapping that holds
/// one of them, whatever its size, a drop of a space those of the space, and
/// the others stay. Against a list of what was filled, entry by entry.
#[test]
fn a_drop_of_pages_or_of_a_space_takes_what_it_names_and_no_more() {
    drops_take_what_they_name(false);
}

/// Card #3048: the same drops where each space has places of its own.
#[test]
fn a_drop_finds_the_entries_of_every_space_where_their_places_are_spread() {
    drops_take_what_they_name(true);
}

fn drops_take_what_they_name(spread: bool) {
    #[derive(Clone, Copy)]
    struct Filled {
        pc: u64,
        space: u64,
        span: u8,
    }
    /// Whether the mapping of `span` that holds `pc` meets the `count` pages
    /// from `page`, as addresses of 56 bits that wrap.
    fn meets(filled: &Filled, page: u64, count: u64) -> bool {
        if filled.span == SPAN_UNKNOWN {
            return true;
        }
        let bits = (1u128 << 56) - 1;
        let size = 1u128 << filled.span;
        let start = u128::from(filled.pc) & bits & !(size - 1);
        let from = u128::from(page) << 12 & bits;
        let length = u128::from(count) << 12;
        // Again one turn on, for a range that wraps.
        [0, 1 << 56].iter().any(|turn| {
            start < from + turn + length && from + turn < start + size
                || start + turn < from + length && from < start + turn + size
        })
    }
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    if spread {
        jit.spread_jump_spaces();
    }
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    let mut seed = 0x2990u64;
    let mut below = |limit: u64| {
        seed = seed
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(0x1405_7b7e_f767_814f);
        (seed >> 33) % limit
    };
    // The low half, the high half and the end of the addresses.
    let bases = [
        0x40_0000_0000u64,
        0xffff_ff80_0000_0000,
        0xffff_ffff_ffc0_0000,
    ];
    let spans = [12, 12, 12, 14, 14, 16, 21, 25, 30, SPAN_UNKNOWN];
    let mut model: Vec<Option<Filled>> = vec![None; JUMP_ENTRIES];
    // The set, and the first of its entries in `model`.
    let set = |jit: &Jit, pc: u64| JUMP_WAYS * jump_index(pc, jit.jump_salt.get());
    let (mut gone, mut stayed, mut back) = (0u64, 0u64, 0u64);
    let mut again = Vec::new();
    let phys = |pc: u64| pc & 0xff_ffff_fffc | 1 << 40;
    for round in 0..3000 {
        for _ in 0..below(20) {
            let pc = bases[below(3) as usize] + (below(1 << 22) & !3);
            // A span that is not known, or wide, is dropped by nearly all.
            let span = spans[below(if round % 8 == 0 { 10 } else { 7 }) as usize];
            let space = below(4) | below(2) << 16;
            jit.set_jump_space(space);
            jit.fill_code(pc, 9, span, phys(pc), entry.address);
            let at = set(&jit, pc);
            if model[at].is_some() {
                model[at + 1] = model[at];
            }
            model[at] = Some(Filled { pc, space, span });
        }
        let base = bases[below(3) as usize];
        // Two drops of three name pages, with bits above the number set.
        let (page, count) = (
            (base + below(1 << 22)) >> 12 | below(16) << 48,
            [1, 1, 2, 16, 512, 1 << 22][below(6) as usize],
        );
        let space = below(4) | below(2) << 16;
        let pages = below(3) != 0;
        match (round % 97, pages) {
            (96, _) => jit.clear_jumps(),
            (_, true) => jit.drop_jump_pages(page, count),
            (_, false) => jit.drop_jump_space(space),
        }
        for place in &mut model {
            let Some(filled) = *place else { continue };
            let drops = match (round % 97, pages) {
                (96, _) => true,
                (_, true) => meets(&filled, page, count),
                (_, false) => filled.space == space,
            };
            jit.set_jump_space(filled.space);
            let hit = jit.jump_target(filled.pc, 9);
            assert_eq!(
                hit.is_none(),
                drops,
                "round {round}: pc {:#x} span {} space {:#x}; pages {pages} {page:#x} {count}, space {space:#x}",
                filled.pc,
                filled.span,
                filled.space
            );
            if drops {
                gone += 1;
                *place = None;
            } else {
                stayed += 1;
            }
            if drops && round % 3 == 0 {
                again.push(filled);
            }
        }
        // What was dropped for its translation comes back for the physical
        // address that it was filled for, in the place that it has in the set
        // of the space of now, and counts as an entry again.
        for filled in again.drain(..) {
            jit.set_jump_space(filled.space);
            if jit.jump_target(filled.pc, 9).is_some() {
                continue;
            }
            let at = set(&jit, filled.pc);
            let way = (0..JUMP_WAYS).find(|way| {
                let entry = jit.jump[at / JUMP_WAYS].0[*way].get();
                entry.pc == filled.pc && jit.names_code(&entry)
            });
            let taken = jit.take_back(filled.pc, 9, filled.span, phys(filled.pc));
            assert_eq!(taken.is_some(), way.is_some(), "round {round}");
            assert!(way.is_none() || round % 97 != 96);
            if let Some(way) = way {
                assert!(jit.jump_target(filled.pc, 9).is_some());
                model[at + way] = Some(filled);
                back += 1;
            }
        }
    }
    assert!(back > 1000, "{back}");
    let drops = jit.jump_drops();
    assert!(gone > 1000 && stayed > 1000, "{gone} {stayed}");
    // Some drops named nothing that the cache holds, and looked at nothing.
    assert!(drops.looks < drops.asked, "{drops:?}");
    // The counts are those of the entries, and none is left at the end.
    jit.drop_jump_pages(0, 1 << 44);
    let generation = jit.jump_generation.get();
    let mut counts = jit.jump_filter.counts.iter().map(Cell::get);
    assert!(counts.all(|count| count & JUMP_GENERATIONS != generation));
}

/// What the jump cache lost for a change of the translation it takes back when
/// the PC, the context and the physical address are those of the entry, and
/// for nothing that ended the code (macos-m1 card #3866).
#[test]
fn an_entry_comes_back_for_its_physical_address_until_code_ends() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    let (pc, phys) = (0x40_0000_0100u64, 0x8_0000_4100u64);
    type Change = (&'static str, fn(&mut Jit));
    let hide: [Change; 4] = [
        ("new controls", |jit| jit.hide_jumps()),
        ("a page", |jit| jit.drop_jump_pages(0x40_0000_0100 >> 12, 1)),
        ("a page twice", |jit| {
            jit.drop_jump_pages(0x40_0000_0100 >> 12, 1);
            jit.drop_jump_pages(0x40_0000_0100 >> 12, 1);
        }),
        ("an address space", |jit| jit.drop_jump_space(0)),
    ];
    for (name, hide) in hide {
        jit.fill_code(pc, 9, 14, phys, entry.address);
        hide(&mut jit);
        assert_eq!(jit.jump_target(pc, 9), None, "{name}");
        for (pc, key, phys) in [
            (pc + 4 * JUMP_SETS as u64, 9, phys),
            (pc, 8, phys),
            (pc, 9, phys + 0x4000),
            (pc, 9, 0),
        ] {
            assert_eq!(jit.take_back(pc, key, 14, phys), None, "{name}");
        }
        assert_eq!(
            jit.take_back(pc, 9, 14, phys),
            Some(entry.address),
            "{name}"
        );
        assert_eq!(jit.jump_target(pc, 9), Some(entry.address), "{name}");
        // It is an entry like another again, which a page drops.
        jit.drop_jump_pages(pc >> 12, 1);
        assert_eq!(jit.jump_target(pc, 9), None, "{name}");
    }
    let end: [Change; 4] = [
        ("code ended", |jit| jit.clear_jumps()),
        ("code ended, then new controls", |jit| {
            jit.clear_jumps();
            jit.hide_jumps();
        }),
        ("new controls, then code ended", |jit| {
            jit.hide_jumps();
            jit.clear_jumps();
        }),
        ("every block is dropped", |jit| jit.unlink_all()),
    ];
    for (name, end) in end {
        jit.fill_code(pc, 9, 14, phys, entry.address);
        end(&mut jit);
        assert_eq!(jit.take_back(pc, 9, 14, phys), None, "{name}");
        assert_eq!(jit.jump_targets().count(), 0, "{name}");
    }
    // Without a physical address there is nothing to compare.
    jit.fill(pc, 9, 14, &entry);
    jit.hide_jumps();
    assert_eq!(jit.take_back(pc, 9, 14, 0), None);
    // The generations start again: no entry of before comes back, and a new
    // one does.
    jit.fill_code(pc, 9, 14, phys, entry.address);
    jit.jump_generation.set(JUMP_GENERATION_LAST);
    jit.clear_jumps();
    assert_eq!(jit.jump_generation.get(), JUMP_GENERATION_STEP);
    assert_eq!(jit.take_back(pc, 9, 14, phys), None);
    jit.jump_code.set(JUMP_GENERATION_LAST);
    jit.jump_generation.set(JUMP_GENERATION_LAST);
    jit.hide_jumps();
    assert_eq!(jit.take_back(pc, 9, 14, phys), None);
    jit.fill_code(pc, 9, 14, phys, entry.address);
    jit.hide_jumps();
    assert_eq!(jit.take_back(pc, 9, 14, phys), Some(entry.address));
}

#[test]
fn a_page_drop_of_the_jump_cache_drops_that_page_in_every_space_and_no_other() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    // Two PCs of the page, one of each space; the page after it; and a
    // page whose PCs share the places of the first page.
    let (first, last) = (0x4000_0000u64, 0x4000_0ffeu64);
    let (next, alias) = (0x4000_1000u64, first + 4 * JUMP_SETS as u64);
    assert_eq!(jump_index(first, 0), jump_index(alias, 0));
    const { assert!(JUMP_WAYS == 2) };
    jit.set_jump_space(1);
    jit.fill(first, 9, 12, &entry);
    jit.fill(next, 9, 12, &entry);
    jit.set_jump_space(2);
    jit.fill(last, 9, 12, &entry);
    jit.fill(alias + 8, 9, 12, &entry);
    jit.drop_jump_page(0x4000_0abc);
    assert_eq!(jit.jump_target(last, 9), None);
    assert_eq!(jit.jump_target(alias + 8, 9), Some(entry.address));
    jit.set_jump_space(1);
    assert_eq!(jit.jump_target(first, 9), None);
    assert_eq!(jit.jump_target(next, 9), Some(entry.address));
    assert_eq!((jit.stats.page_drops, jit.stats.page_dropped), (1, 2));
}

#[test]
fn a_linked_jump_chains_until_the_budget_and_unlinks_to_its_stub() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Relative(word(4)), 9);
    assert_eq!(entry.site_count, 1);
    let mut slots = [0u128, 0x4000_0100, 0];
    // Not linked: one run, and the exit of the jump.
    let (code, context) = block.run(&jit, &entry, &mut slots, 100);
    assert_eq!((code, context.budget, context.chained), (CHAIN, 99, 1));
    assert_eq!(context.block as u64, 0x7a6);
    assert_eq!(slots[..2], [1, 0x4000_0100]);
    // Linked: the block runs until its head finds the budget spent.
    assert!(jit.link(&entry, 0, &entry));
    assert_eq!(jit.linked(), 1);
    let (code, context) = block.run(&jit, &entry, &mut slots, 10);
    assert_eq!((code, context.budget, context.chained), (BUDGET, 0, 10));
    assert_eq!(slots[0], 11);
    // Unlinked: back to the stub.
    jit.unlink_to(entry.address);
    assert_eq!(jit.linked(), 0);
    let (code, _) = block.run(&jit, &entry, &mut slots, 10);
    assert_eq!(code, CHAIN);
    assert_eq!(slots[0], 12);
    assert_eq!((jit.stats.links, jit.stats.unlinks), (1, 1));
}

#[test]
fn a_full_region_drops_the_part_written_longest_ago_and_the_links_into_it() {
    // X goes into the first part, A and B into the second. A is linked to
    // X and B to A. The drop of the first part sets the jump of A back to
    // its stub and keeps B linked to A (H13c, card J11).
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut x = Looping::new();
    let mut a = Looping::new();
    let mut b = Looping::new();
    let mut filler = Looping::new();
    let relative = NextPc::Relative(word(4));
    let to_x = x.compile(&mut jit, relative, 9);
    let mut probe = to_x;
    while probe.generation == to_x.generation {
        probe = filler.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    }
    let to_a = a.compile(&mut jit, relative, 9);
    let to_b = b.compile(&mut jit, relative, 9);
    assert_eq!(to_a.generation, to_b.generation);
    assert!(jit.link(&to_a, 0, &to_x));
    assert!(jit.link(&to_b, 0, &to_a));
    let mut slots = [0u128, 0x4000_0100, 0];
    // A runs and jumps to X, whose head finds the budget spent.
    let (code, context) = a.run(&jit, &to_a, &mut slots, 1);
    assert_eq!((code, context.chained), (BUDGET, 1));
    assert_eq!(jit.stats.resets, 0);
    while jit.stats.resets == 0 {
        filler.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    }
    assert!(!jit.current(&to_x));
    assert!(jit.current(&to_a) && jit.current(&to_b));
    assert_eq!(jit.linked(), 1);
    // A leaves at its stub, and B still goes on to A.
    let (code, context) = a.run(&jit, &to_a, &mut slots, 10);
    assert_eq!((code, context.budget), (CHAIN, 9));
    let (code, context) = b.run(&jit, &to_b, &mut slots, 10);
    assert_eq!((code, context.budget, context.chained), (CHAIN, 8, 2));
}

/// Card #2967: a turn of a block store that cut every link stopped the vCPU
/// for up to 39 ms.
#[test]
fn retired_links_are_cut_a_few_at_a_time_and_at_once_before_a_block_goes() {
    const BLOCKS: usize = 1000;
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let relative = NextPc::Relative(word(4));
    let mut blocks: Vec<Looping> = (0..BLOCKS).map(|_| Looping::new()).collect();
    let entries: Vec<Entry> = blocks
        .iter_mut()
        .map(|block| block.compile(&mut jit, relative, 9))
        .collect();
    assert!(entries.iter().all(|entry| jit.current(entry)));
    // A ring: each block goes on to the next one.
    for n in 0..BLOCKS {
        assert!(jit.link(&entries[n], 0, &entries[(n + 1) % BLOCKS]));
    }
    let pc = 0x4000_0100u64;
    jit.fill(pc, 9, 12, &entries[7]);
    jit.retire_links();
    // Nothing is cut yet, and the jump cache names no block.
    assert_eq!((jit.linked(), jit.stats.unlinks), (BLOCKS, 0));
    assert_eq!(jit.jump_target(pc, 9), None);
    assert_eq!(jit.jump_targets().count(), 0);
    let mut slots = [0u128, u128::from(pc), 0];
    let (code, context) = blocks[4].run(&jit, &entries[4], &mut slots, 3);
    assert_eq!((code, context.chained), (BUDGET, 3));
    // Block 7 goes: 6 leaves at its stub, and 5 still goes on to 6.
    jit.drop_links(entries[7].address);
    assert_eq!((jit.linked(), jit.stats.unlinks), (BLOCKS - 1, 1));
    assert!(jit.link_targets().all(|code| code != entries[7].address));
    let (code, context) = blocks[4].run(&jit, &entries[4], &mut slots, 10);
    assert_eq!((code, context.budget, context.chained), (CHAIN, 7, 3));
    // The others go a few at a time, and a new link stays.
    assert!(jit.link(&entries[6], 0, &entries[8]));
    let mut linked = jit.linked();
    while linked > 1 {
        jit.unlink_some(64);
        let left = jit.linked();
        assert!(linked - left <= 64 && left < linked, "{linked} to {left}");
        linked = left;
    }
    assert_eq!(jit.link_targets().collect::<Vec<_>>(), [entries[8].address]);
    let (code, context) = blocks[6].run(&jit, &entries[6], &mut slots, 10);
    assert_eq!((code, context.chained), (CHAIN, 2));
    // A second call while links of the first are left cuts those first.
    assert!(jit.link(&entries[1], 0, &entries[2]));
    jit.retire_links();
    assert!(jit.link(&entries[2], 0, &entries[3]));
    jit.retire_links();
    jit.unlink_some(1 << 20);
    assert_eq!(jit.link_targets().collect::<Vec<_>>(), [entries[3].address]);
    // Changed code cuts them all, retired or not.
    jit.retire_links();
    assert!(jit.link(&entries[1], 0, &entries[2]));
    jit.unlink_all();
    assert_eq!(jit.linked(), 0);
}

/// Card #2967: a full region that dropped a quarter of its code cut the
/// links into 64 MiB at once.
#[test]
fn a_large_region_drops_a_small_part_with_the_retired_links_into_it() {
    let mut jit = Jit::with_capacity(32 << 20).expect("a code region");
    let relative = NextPc::Relative(word(4));
    let mut first = Looping::new();
    let mut second = Looping::new();
    let mut filler = Looping::new();
    let to_first = first.compile(&mut jit, relative, 9);
    let mut bytes = 0;
    while filler.compile(&mut jit, relative, 9).generation == to_first.generation {
        bytes = jit.stats.bytes;
    }
    assert!(bytes <= 4 << 20, "{bytes} bytes in one part");
    let to_second = second.compile(&mut jit, relative, 9);
    assert!(jit.link(&to_second, 0, &to_first));
    assert!(jit.link(&to_first, 0, &to_second));
    jit.retire_links();
    while jit.stats.resets == 0 {
        filler.compile(&mut jit, relative, 9);
    }
    // The first part went with its code: the link into it is cut, and the
    // one out of it is none any more.
    assert!(!jit.current(&to_first) && jit.current(&to_second));
    assert_eq!((jit.linked(), jit.stats.unlinks), (0, 1));
    let mut slots = [0u128, 0x4000_0100, 0];
    let (code, context) = second.run(&jit, &to_second, &mut slots, 10);
    assert_eq!((code, context.budget), (CHAIN, 9));
}

#[test]
fn the_jump_cache_serves_its_pc_and_its_key_and_is_dropped_with_the_region() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    assert_eq!(entry.site_count, 0);
    let pc = 0x4000_0100u64;
    let mut slots = [0u128, u128::from(pc), u128::from(pc)];
    let (code, _) = block.run(&jit, &entry, &mut slots, 100);
    assert_eq!(code, LOOKUP);
    jit.fill(pc, 9, 12, &entry);
    assert_eq!(jit.jump_target(pc, 9), Some(entry.address));
    let (code, context) = block.run(&jit, &entry, &mut slots, 20);
    assert_eq!((code, context.hits), (BUDGET, 20));
    assert_eq!(slots[0], 21);
    // An entry of another context is a miss, whatever the other way has.
    jit.fill(pc, 8, 12, &entry);
    assert_eq!(jit.jump_target(pc, 9), Some(entry.address));
    jit.fill(pc, 7, 12, &entry);
    let (code, context) = block.run(&jit, &entry, &mut slots, 20);
    assert_eq!((code, context.hits), (LOOKUP, 0));
    // An entry from before the cache was emptied is a miss.
    jit.fill(pc, 9, 12, &entry);
    jit.clear_jumps();
    assert_eq!(jit.jump_target(pc, 9), None);
    let (code, _) = block.run(&jit, &entry, &mut slots, 20);
    assert_eq!(code, LOOKUP);
    // Another PC is a miss.
    jit.fill(pc, 9, 12, &entry);
    slots[2] = u128::from(pc + 4);
    let (code, _) = block.run(&jit, &entry, &mut slots, 20);
    assert_eq!(code, LOOKUP);
    // A full region drops the jump cache with the code.
    let mut other = Looping::new();
    let resets = jit.stats.resets;
    while jit.stats.resets == resets {
        other.compile(&mut jit, NextPc::Absolute(word(5)), 9);
    }
    assert_eq!(jit.jump_target(pc, 9), None);
    assert!(!jit.current(&entry));
}

#[test]
fn a_fixed_next_pc_leaves_with_done_and_a_jump_outside_the_page_has_no_site() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let mut block = Looping::new();
    let entry = block.compile(&mut jit, NextPc::Fixed(8), 9);
    assert_eq!(entry.site_count, 0);
    let mut slots = [0u128, 0x4000_0100, 0];
    let (code, _) = block.run(&jit, &entry, &mut slots, 100);
    assert_eq!(code, DONE);
    assert_eq!(slots[1], 0x4000_0108);
    // A distance of a page from the offset 0x100 leaves it: the jump cache.
    block.frame[4] = 0x1000;
    let entry = block.compile(&mut jit, NextPc::Relative(word(4)), 9);
    assert_eq!(entry.site_count, 0);
    let (code, _) = block.run(&jit, &entry, &mut slots, 100);
    assert_eq!(code, LOOKUP);
    assert_eq!(slots[1], 0x4000_1108);
}

/// The memory of the tests with a pattern in it.
fn pattern(random: &mut Random) -> Vec<u8> {
    (0..PAGES * 4096).map(|_| random.next() as u8).collect()
}

#[test]
fn inlined_loads_and_stores_leave_what_the_interpreter_leaves() {
    access_rounds(0x3e_0003, false);
}

/// Card #1213: loads and stores whose address an `Add` before them
/// computes, which the emitter takes into the access, leave what the
/// interpreter leaves: on a hit, on a miss, logged, into the watched page,
/// and through their leave.
#[test]
fn loads_and_stores_that_fold_their_address_leave_what_the_interpreter_leaves() {
    access_rounds(0x3e_1213, true);
}

/// Random blocks with loads and stores over the fast TLB against the
/// interpreter, with the addresses of `with_sums` when `fold`.
fn access_rounds(seed: u64, fold: bool) {
    let mut jit = Jit::with_capacity(16 << 20).expect("a code region");
    let mut random = Random(seed);
    let (mut hits, mut misses, mut watched, mut left) = (0u64, 0u64, 0u64, 0);
    let mut unaligned = 0u64;
    for round in 0..3000 {
        let count = 1 + random.below(if round % 10 == 0 { 300 } else { 60 }) as usize;
        let memory = if round % 4 == 0 {
            Memory::Logged
        } else {
            Memory::Inline
        };
        let mut block = random_block_with(&mut random, count, memory);
        if fold {
            block = with_sums(&mut random, block);
        }
        let accesses = block
            .ops
            .iter()
            .filter(|op| access_size(op.code).is_some())
            .count() as u64;
        let mut slots = [0u128; 16];
        for slot in &mut slots {
            *slot = u128::from(random.value());
        }
        let ram = pattern(&mut random);
        let mut expected = slots;
        let mut expected_ram = ram.clone();
        let (code, words) = interpret(&block, &mut expected, &mut expected_ram);
        let mut got = slots;
        let mut got_ram = ram.clone();
        // Some rounds start with every page in the read table. The write
        // entries need the watch words of the run, so a miss fills them.
        let mut tlb = FastTlb::new();
        if round % 3 != 0 {
            for page in 0..PAGES {
                let host = got_ram.as_ptr() as usize + page * 4096;
                let va = RAM + page as u64 * 4096;
                tlb.fill(1, false, va, host, 0, page as u64 * 4096, 12, false);
            }
        }
        let ran = compiled_on(&mut jit, &block, &mut got, 100, &mut got_ram, Some(tlb));
        assert_eq!(ran.code, code, "round {round}");
        assert!(
            got_ram == expected_ram,
            "round {round}: the memories differ"
        );
        if code == DONE {
            assert_eq!(got, expected, "round {round}");
        } else {
            left += 1;
            assert_eq!(got, slots, "round {round}");
            assert_eq!(ran.words, words, "round {round}");
        }
        if memory == Memory::Logged {
            // Every hit kept its access, in order, and a miss none: the
            // owner keeps those itself.
            assert!(ran.logged.len() as u64 <= accesses);
        }
        misses += ran.misses;
        hits += ran.logged.len() as u64;
        // Hits at an address that is not a multiple of the size (N10).
        unaligned += ran
            .logged
            .iter()
            .filter(|&&(va, bytes, ..)| va % u64::from(bytes.min(8)) != 0)
            .count() as u64;
        watched += ran.watched;
    }
    assert!(left > 100, "{left} blocks left");
    assert!(unaligned > 20, "{unaligned} logged hits not aligned");
    assert!(
        misses > 1000 && hits > 1000,
        "{misses} misses, {hits} logged hits"
    );
    assert!(watched > 100, "{watched} stores into the watched page");
}

/// One block of `ops` over the constant words `frame`, with leaves of no
/// words, that writes the word `result` to the slot 0.
fn access_block(ops: Vec<Op>, frame: Vec<u64>, result: Slot, memory: Memory) -> Block {
    let leaves = vec![Vec::new(); ops.len()];
    Block {
        ops,
        generics: Vec::new(),
        frame,
        calls: Vec::new(),
        leaves,
        inputs: Vec::new(),
        outputs: vec![(
            0,
            Place {
                slot: result,
                wide: false,
            },
        )],
        memory,
        narrow: 0,
    }
}

/// Run `block` once on `ram` with the tables `reads` and `writes`, which
/// the thunk does not fill, the thunk running the operations of `thunk_ops`.
/// The exit code, the calls of the thunk, and the misses among them.
fn run_on_tables(
    jit: &mut Jit,
    block: &Block,
    thunk_ops: &[Op],
    ram: &mut [u8],
    reads: *const tlb::Entry,
    writes: *const tlb::Entry,
) -> (u64, u64, u64, u64) {
    let empty = tlb::EMPTY_TABLE.as_ptr();
    run_on_all_tables(jit, block, thunk_ops, ram, [reads, writes, empty, empty])
}

/// `run_on_tables` with the user tables too: `reads`, `writes`,
/// `user_reads` and `user_writes` of the context, in that order.
fn run_on_all_tables(
    jit: &mut Jit,
    block: &Block,
    thunk_ops: &[Op],
    ram: &mut [u8],
    tables: [*const tlb::Entry; 4],
) -> (u64, u64, u64, u64) {
    let [reads, writes, user_reads, user_writes] = tables;
    let shape = Shape {
        ops: &block.ops,
        generics: &[],
        frame: &block.frame,
        accesses: &[],
        calls: &[],
        leaves: &block.leaves,
        inputs: &[],
        outputs: &block.outputs,
        instructions: 1,
        chain: None,
        next: None,
        memory: block.memory,
        sides: &[],
        narrow: 0,
        shared: None,
    };
    let entry = jit.compile(&shape).expect("a block");
    let mut frame = block.frame.clone();
    let mut env = Env {
        ops: thunk_ops.to_vec(),
        frame: frame.as_mut_ptr(),
        words: frame.len(),
        ram: ram.as_mut_ptr(),
        ..Env::base()
    };
    let mut context = jit.context(10, thunk, (&raw mut env).cast());
    context.reads = reads;
    context.writes = writes;
    context.user_reads = user_reads;
    context.user_writes = user_writes;
    let mut slots = [0u128; 1];
    // SAFETY: the entry was just compiled from this block, the slots and
    // the frame are as large as it names, and the caller's tables live
    // through the run.
    let code = unsafe {
        jit.enter(
            &entry,
            &raw mut context,
            slots.as_mut_ptr(),
            frame.as_mut_ptr(),
        )
    };
    (code, env.thunk_calls, env.misses, env.watched)
}

/// A Load8 of the word 2 at the address of the word 1, and a Store4 of the
/// word 3 at the address of the word 4.
fn load_and_store(load_at: u64, store_at: u64) -> (Vec<Op>, Vec<u64>) {
    let ops = vec![
        Op {
            code: Code::Load8,
            aux: 0,
            dst: 2,
            a: 1,
            b: 0,
            imm: 0,
        },
        Op {
            code: Code::Store4,
            aux: 0,
            dst: 0,
            a: 4,
            b: 3,
            imm: 1,
        },
    ];
    (ops, vec![0, load_at, 0, 0xaabb_ccdd_eeff_1122, store_at])
}

/// Card #3133: an access whose address is a register and a displacement
/// computes no address of its own, and reads and writes the right bytes.
#[test]
fn an_access_at_a_register_and_a_displacement_is_short() {
    for (load, store) in [(Code::Load8, Code::Store8), (Code::Load1, Code::Store1)] {
        let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
        let key = 0x1234_5678_9abc_def0u64;
        // 1: the base, in a register. 4 and 6: the two addresses. 5: loaded.
        let op = |code, dst, a, b, imm| Op {
            code,
            aux: 0,
            dst,
            a,
            b,
            imm,
        };
        let ops = vec![
            op(Code::Xor, 1, 2, 3, u64::MAX),
            op(Code::Add, 4, 1, 7, u64::MAX),
            op(load, 5, 4, 0, 1),
            op(Code::Add, 6, 1, 8, u64::MAX),
            op(store, 0, 6, 5, 3),
            op(Code::Add, 5, 5, 1, u64::MAX),
        ];
        let mut block = access_block(
            ops.clone(),
            vec![0, 0, (RAM + 0x100) ^ key, key, 0, 0, 0, 24, (-8i64) as u64],
            5,
            Memory::Inline,
        );
        block.leaves = vec![Vec::new(); 4];
        let mut ram: Vec<u8> = (0..PAGES * 4096).map(|n| (n % 251) as u8).collect();
        let before = ram.clone();
        let mut tlb = FastTlb::new();
        let watch = AtomicU32::new(0);
        for write in [false, true] {
            let watch = &raw const watch as usize;
            tlb.fill(1, write, RAM, ram.as_ptr() as usize, watch, 0, 12, false);
        }
        let (reads, writes) = (tlb.table(1, false), tlb.table(1, true));
        let ran = run_on_tables(&mut jit, &block, &ops, &mut ram, reads, writes);
        assert_eq!(ran, (DONE, 0, 0, 0));
        let bytes = if load == Code::Load8 { 8 } else { 1 };
        assert_eq!(ram[0xf8..0xf8 + bytes], before[0x118..0x118 + bytes]);
        assert_eq!(ram[..0xf8], before[..0xf8]);
        assert_eq!(ram[0xf8 + bytes..], before[0xf8 + bytes..]);
        // The load was 51 bytes and the store 65 before the card.
        let [head, loads, stores, ..] = jit.stats.hot;
        assert!(loads <= 46 && stores <= 60, "{loads} {stores}");
        // The head counts the accesses, and only where it is asked.
        jit.counting = false;
        let ran = run_on_tables(&mut jit, &block, &ops, &mut ram, reads, writes);
        assert_eq!(ran, (DONE, 0, 0, 0));
        assert!(jit.stats.hot[0] - head < head);
    }
}

#[test]
fn a_hit_asks_nothing_and_a_miss_runs_the_access_in_the_thunk() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let (ops, frame) = load_and_store(RAM + 8, RAM + 0x1004);
    let block = access_block(ops.clone(), frame, 2, Memory::Inline);
    let mut random = Random(9);
    let mut ram = pattern(&mut random);
    let want = u64::from_le_bytes(ram[8..16].try_into().expect("eight bytes"));
    // An empty TLB that the misses fill: both miss.
    let mut slots = [0u128; 1];
    let ran = compiled_on(
        &mut jit,
        &block,
        &mut slots,
        10,
        &mut ram,
        Some(FastTlb::new()),
    );
    assert_eq!((ran.code, ran.misses, ran.thunk_calls), (DONE, 2, 2));
    assert_eq!(slots[0], u128::from(want));
    assert_eq!(&ram[0x1004..0x1008], &0xeeff_1122u32.to_le_bytes());
    // A TLB that holds both pages: no call at all.
    let mut tlb = FastTlb::new();
    let watch = AtomicU32::new(0);
    let host = ram.as_ptr() as usize;
    tlb.fill(1, false, RAM, host, 0, 0, 12, false);
    let watch_at = &watch as *const AtomicU32 as usize;
    tlb.fill(
        1,
        true,
        RAM + 0x1000,
        host + 0x1000,
        watch_at,
        0x1000,
        12,
        false,
    );
    ram[0x1004..0x1008].fill(0);
    let (reads, writes) = (tlb.table(1, false), tlb.table(1, true));
    let run = |jit: &mut Jit, block: &Block, ram: &mut [u8], writes| {
        run_on_tables(jit, block, &ops, ram, reads, writes)
    };
    assert_eq!(run(&mut jit, &block, &mut ram, writes), (DONE, 0, 0, 0));
    assert_eq!(&ram[0x1004..0x1008], &0xeeff_1122u32.to_le_bytes());
    // The write table of nothing: the store misses alone.
    let empty = tlb::EMPTY_TABLE.as_ptr();
    assert_eq!(run(&mut jit, &block, &mut ram, empty), (DONE, 1, 1, 0));
    // A load that is not aligned hits in a page that the TLB holds (N10),
    // one that crosses into a page that it does not hold misses, and one
    // outside the memory leaves the block.
    for (load_at, calls, code) in [
        (RAM + 9, 0, DONE),
        (RAM + 0xff8, 0, DONE),
        (RAM + 0xffc, 1, DONE),
        (RAM + 0x1ff8, 1, DONE),
        (RAM - 8, 1, LEFT),
    ] {
        let (ops, frame) = load_and_store(load_at, RAM + 0x1004);
        let block = access_block(ops, frame, 2, Memory::Inline);
        // RAM + 0x1ff8 is in the second page, which has no read entry.
        assert_eq!(
            run(&mut jit, &block, &mut ram, writes),
            (code, calls, calls, 0),
            "{load_at:#x}"
        );
    }
}

#[test]
fn an_unprivileged_access_and_a_block_without_inlining_take_the_thunk() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let load = Op {
        code: Code::Load4,
        aux: 0,
        dst: 2,
        a: 1,
        b: 0,
        imm: 0,
    };
    let frame = vec![0, RAM + 16, 0];
    let mut ram = vec![0u8; PAGES * 4096];
    let mut tlb = FastTlb::new();
    tlb.fill(1, false, RAM, ram.as_ptr() as usize, 0, 0, 12, false);
    let (reads, writes) = (tlb.table(1, false), tlb.table(1, true));
    for (op, memory) in [
        (
            Op {
                aux: THUNK_ACCESS,
                ..load
            },
            Memory::Inline,
        ),
        (load, Memory::Thunk),
    ] {
        let block = access_block(vec![op], frame.clone(), 2, memory);
        // One call of the operation itself, not a miss. The test thunk
        // runs the plain load.
        assert_eq!(
            run_on_tables(&mut jit, &block, &[load], &mut ram, reads, writes),
            (DONE, 1, 0, 0)
        );
    }
    // The same load inline: a hit.
    let block = access_block(vec![load], frame, 2, Memory::Inline);
    assert_eq!(
        run_on_tables(&mut jit, &block, &[load], &mut ram, reads, writes),
        (DONE, 0, 0, 0)
    );
    // The owner's bits of `aux` (an alignment of 16 here) do not change
    // what hits: every address whose bytes are in the page (N10).
    let aligned = Op { aux: 0x0f, ..load };
    for (address, misses) in [
        (RAM + 16, 0),
        (RAM + 24, 0),
        (RAM + 0xffc, 0),
        (RAM + 0xffd, 1),
    ] {
        let block = access_block(vec![aligned], vec![0, address, 0], 2, Memory::Inline);
        assert_eq!(
            run_on_tables(&mut jit, &block, &[load], &mut ram, reads, writes),
            (DONE, misses, misses, 0),
            "{address:#x}"
        );
    }
}

#[test]
fn an_access_with_the_rights_of_the_lower_level_looks_up_the_user_tables() {
    // Card #1221: `USER_ACCESS` reads `Context::user_reads` and
    // `user_writes`, and nothing else does.
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let (plain, frame) = load_and_store(RAM + 0x1008, RAM + 0x1004);
    let user: Vec<Op> = plain
        .iter()
        .map(|op| Op {
            aux: USER_ACCESS,
            ..*op
        })
        .collect();
    let mut ram = pattern(&mut Random(21));
    let host = ram.as_ptr() as usize;
    let watch = AtomicU32::new(0);
    let watch_at = &watch as *const AtomicU32 as usize;
    // The page at RAM + 0x1000 for the lower level only.
    let mut tlb = FastTlb::new();
    tlb.fill(0, false, RAM + 0x1000, host + 0x1000, 0, 0x1000, 12, false);
    tlb.fill(
        0,
        true,
        RAM + 0x1000,
        host + 0x1000,
        watch_at,
        0x1000,
        12,
        false,
    );
    let lower = [tlb.table(0, false), tlb.table(0, true)];
    let upper = [tlb.table(1, false), tlb.table(1, true)];
    let run = |jit: &mut Jit, ops: &[Op], ram: &mut [u8], tables| {
        let block = access_block(ops.to_vec(), frame.clone(), 2, Memory::Inline);
        run_on_all_tables(jit, &block, ops, ram, tables)
    };
    // The user tables hold the page: both hit, and the store is made.
    ram[0x1004..0x1008].fill(0);
    let tables = [upper[0], upper[1], lower[0], lower[1]];
    assert_eq!(run(&mut jit, &user, &mut ram, tables), (DONE, 0, 0, 0));
    assert_eq!(&ram[0x1004..0x1008], &0xeeff_1122u32.to_le_bytes());
    // The tables of the block hold it and the user tables do not: both
    // miss, and a plain access hits.
    let tables = [lower[0], lower[1], upper[0], upper[1]];
    assert_eq!(run(&mut jit, &user, &mut ram, tables), (DONE, 2, 2, 0));
    assert_eq!(run(&mut jit, &plain, &mut ram, tables), (DONE, 0, 0, 0));
    // The plain access reads the tables of the block, not the user ones.
    let tables = [upper[0], upper[1], lower[0], lower[1]];
    assert_eq!(run(&mut jit, &plain, &mut ram, tables), (DONE, 2, 2, 0));
}

/// `Code::Zero` clears the aligned block of 64 bytes of its address, and no
/// other byte: inline where the page hits, also for an address in the last
/// bytes of the page, and through the thunk where it misses (card #3123).
/// A watched page asks the thunk once after the write, and a CPU that keeps
/// its accesses is told of each.
#[test]
fn a_zeroed_block_is_inline_where_its_page_hits() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let page = RAM + 4096 * WATCHED_PAGE as u64;
    for (address, memory, watched) in [
        (RAM + 0x1040, Memory::Inline, 0),
        (RAM + 0x1fff, Memory::Inline, 0),
        (page + 0x47, Memory::Inline, 1),
        (RAM + 0x1081, Memory::Logged, 0),
    ] {
        let zero = Op {
            code: Code::Zero,
            aux: 0,
            dst: 0,
            a: 1,
            b: 0,
            imm: 0,
        };
        let block = access_block(vec![zero], vec![0, address], 1, memory);
        let start = pattern(&mut Random(9));
        let mut expected = start.clone();
        let at = ((address - RAM) & !63) as usize;
        expected[at..at + 64].fill(0);
        let ops = block.ops.clone();
        let empty = tlb::EMPTY_TABLE.as_ptr();
        let mut ram = start.clone();
        let ran = run_on_tables(&mut jit, &block, &ops, &mut ram, empty, empty);
        assert_eq!(ran, (DONE, 1, 1, 0), "{address:#x}: a miss");
        assert!(ram == expected, "{address:#x}: a miss");
        let mut ram = start;
        let offset = (address - RAM) as usize & !0xfff;
        let watch = AtomicU32::new(watched);
        let watch_at = &watch as *const AtomicU32 as usize;
        let host = ram.as_ptr() as usize + offset;
        let mut tlb = FastTlb::new();
        tlb.fill(1, true, address, host, watch_at, offset as u64, 12, false);
        let writes = tlb.table(1, true);
        let ran = run_on_tables(&mut jit, &block, &ops, &mut ram, empty, writes);
        let asked = u64::from(watched) + u64::from(memory == Memory::Logged);
        assert_eq!(ran, (DONE, asked, 0, watched.into()), "{address:#x}: a hit");
        assert!(ram == expected, "{address:#x}: a hit");
    }
}

#[test]
fn a_store_into_a_watched_page_tells_the_thunk_after_its_write() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let page = RAM + 4096 * WATCHED_PAGE as u64;
    let (ops, frame) = load_and_store(RAM + 8, page + 4);
    let block = access_block(ops.clone(), frame, 2, Memory::Inline);
    let mut ram = vec![0u8; PAGES * 4096];
    let host = ram.as_ptr() as usize;
    let offset = WATCHED_PAGE * 4096;
    // A word with neither bit of `WATCH_BITS` (the count above them moved),
    // the code bit, the GPU bit (phase asahi GZ10b), and both.
    for word in [4u32, 5, 6, 7] {
        let watched = word & u32::from(crate::WATCH_BITS) != 0;
        let watch = AtomicU32::new(word);
        let mut tlb = FastTlb::new();
        tlb.fill(1, false, RAM, host, 0, 0, 12, false);
        let watch_at = &watch as *const AtomicU32 as usize;
        tlb.fill(
            1,
            true,
            page,
            host + offset,
            watch_at,
            offset as u64,
            12,
            false,
        );
        let (reads, writes) = (tlb.table(1, false), tlb.table(1, true));
        ram[offset + 4..offset + 8].fill(0);
        let ran = run_on_tables(&mut jit, &block, &ops, &mut ram, reads, writes);
        // The store hit and wrote, and a watched word asked the thunk once.
        let calls = u64::from(watched);
        assert_eq!(ran, (DONE, calls, 0, calls), "word: {word}");
        assert_eq!(&ram[offset + 4..offset + 8], &0xeeff_1122u32.to_le_bytes());
    }
}

/// The generic operations of a block of one operation, on random values of
/// one and two words: the forms of two words (3e J6) leave what the
/// interpreter leaves, and a kind without a form runs through the thunk.
#[test]
fn every_generic_form_computes_what_the_interpreter_computes() {
    let mut jit = Jit::with_capacity(4 << 20).expect("a code region");
    let mut random = Random(0x3e_0006);
    let (mut inline, mut through) = (0u64, 0u64);
    for round in 0..20_000 {
        // Words 1 to 6 are inputs, 7 to 12 constants, 13 and 14 the
        // result.
        let mut frame = vec![0u64; 15];
        for word in &mut frame[7..13] {
            *word = random.value();
        }
        let defined: Vec<Slot> = if round % 3 == 0 {
            (1..13).collect()
        } else {
            (1..7).collect()
        };
        let wides: Vec<Slot> = defined[..defined.len() - 1].to_vec();
        let generic = random_generic(&mut random, &defined, &wides, 13);
        let block = Block {
            ops: vec![Op {
                code: Code::Generic,
                aux: 0,
                dst: 0,
                a: 0,
                b: 0,
                imm: 0,
            }],
            generics: vec![generic],
            frame,
            calls: Vec::new(),
            leaves: Vec::new(),
            inputs: (1..7).map(|n| (word(n), u32::from(n))).collect(),
            outputs: vec![(0, generic.dst())],
            memory: Memory::Thunk,
            narrow: 0,
        };
        let mut slots = [0u128; 7];
        for slot in &mut slots[1..] {
            *slot = u128::from(random.value());
        }
        let mut expected = slots;
        interpret(&block, &mut expected, &mut []);
        let mut got = slots;
        let (_, _, thunk_calls) = compiled(&mut jit, &block, &mut got, 100);
        assert_eq!(got, expected, "round {round}: {generic:?} on {slots:x?}");
        if thunk_calls == 0 {
            inline += 1;
        } else {
            through += 1;
        }
    }
    assert!(
        inline > 10_000 && through > 1000,
        "{inline} inline, {through} through the thunk"
    );
}

/// A helper call with `Effect::direct` is a call of its own function, not
/// of the thunk (H12), and computes what the thunk computes.
#[test]
fn a_direct_call_runs_its_function_and_not_the_thunk() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let effect = Effect {
        reads: vec![1, 2],
        writes: vec![3, 4],
        leave: None,
        direct: Some((direct as Thunk as usize as u64, 0)),
        condition: None,
        registers: None,
        fence: false,
        state: None,
        atomic: None,
    };
    let block = Block {
        ops: vec![Op {
            code: Code::Call,
            aux: 0,
            dst: 0,
            a: 0,
            b: 0,
            imm: 0,
        }],
        generics: Vec::new(),
        frame: vec![0; 5],
        calls: vec![effect],
        leaves: Vec::new(),
        inputs: vec![(word(1), 1), (word(2), 2)],
        outputs: vec![(0, word(3)), (3, word(4))],
        memory: Memory::Thunk,
        narrow: 0,
    };
    let slots = [0, 0x1234, 0x5678_9abc_def0, 7];
    let mut expected = slots;
    interpret(&block, &mut expected, &mut []);
    let mut got = slots;
    let mut ram = vec![0u8; PAGES * 4096];
    let ran = compiled_on(&mut jit, &block, &mut got, 10, &mut ram, None);
    assert_eq!((ran.code, got), (DONE, expected));
    assert_eq!((ran.thunk_calls, ran.direct_calls), (0, 1));
}

/// An effect with `Effect::fence` is an `mfence` inline (riscv64 3c H1b):
/// no thunk call and no direct call, and the words live across it keep
/// their values.
#[test]
fn a_fence_effect_is_inline_and_calls_nothing() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let fence = Effect {
        // A function that the fence must not call.
        direct: Some((direct as Thunk as usize as u64, 0)),
        fence: true,
        ..Effect::default()
    };
    let call = Op {
        code: Code::Call,
        aux: 0,
        dst: 0,
        a: 0,
        b: 0,
        imm: 0,
    };
    let block = Block {
        ops: vec![
            call,
            Op {
                code: Code::Add,
                aux: 0,
                dst: 3,
                a: 1,
                b: 2,
                imm: u64::MAX,
            },
            call,
        ],
        generics: Vec::new(),
        frame: vec![0; 4],
        calls: vec![fence],
        leaves: Vec::new(),
        inputs: vec![(word(1), 1), (word(2), 2)],
        outputs: vec![(0, word(3)), (3, word(1))],
        memory: Memory::Thunk,
        narrow: 0,
    };
    let slots = [0, 0x1234, 0x5678_9abc_def0, 7];
    let mut expected = slots;
    interpret(&block, &mut expected, &mut []);
    let mut got = slots;
    let mut ram = vec![0u8; PAGES * 4096];
    let ran = compiled_on(&mut jit, &block, &mut got, 10, &mut ram, None);
    assert_eq!((ran.code, got), (DONE, expected));
    assert_eq!(got[0], 0x1234 + 0x5678_9abc_def0);
    assert_eq!((ran.thunk_calls, ran.direct_calls), (0, 0));
}

/// An effect with `Effect::state` is a load of the state in place, one word
/// or a shifted byte of it (card #3123): no thunk call and no direct call,
/// and the words live across it keep their values. One that does not fit
/// the words that the call writes calls as before.
#[test]
fn a_state_load_is_inline_and_calls_nothing() {
    for (bytes, shift, writes, value, calls) in [
        (8, 0, vec![3], 0x5678_9abc_def0, 0),
        (1, 6, vec![3], 0xf0 << 6, 0),
        (8, 0, vec![3, 4], 0, 1),
    ] {
        let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
        let fits = writes.len() == 1;
        let load = Effect {
            reads: vec![1, 2],
            writes,
            direct: Some((direct as Thunk as usize as u64, 0)),
            state: Some(StateAccess::Load {
                // The slot 2.
                offset: 32,
                bytes,
                shift,
            }),
            ..Effect::default()
        };
        let op = |code, dst, a, b| Op {
            code,
            aux: 0,
            dst,
            a,
            b,
            imm: if code == Code::Call { 0 } else { u64::MAX },
        };
        let block = Block {
            ops: vec![op(Code::Call, 0, 0, 0), op(Code::Add, 5, 3, 1)],
            generics: Vec::new(),
            frame: vec![0; 6],
            calls: vec![load],
            leaves: Vec::new(),
            inputs: vec![(word(1), 1), (word(2), 2)],
            outputs: vec![(0, word(5)), (3, word(3))],
            memory: Memory::Thunk,
            narrow: 0,
        };
        let slots = [0, 0x1234, 0x5678_9abc_def0, 7];
        let mut got = slots;
        let mut ram = vec![0u8; PAGES * 4096];
        let ran = compiled_on(&mut jit, &block, &mut got, 10, &mut ram, None);
        assert_eq!(ran.code, DONE);
        assert_eq!((ran.thunk_calls, ran.direct_calls), (0, calls));
        if fits {
            assert_eq!((got[3], got[0]), (value, value + 0x1234));
        }
    }
}

/// An effect with `StateAccess::Store` stores its word in place and calls
/// nothing (card #3123, G825), with the word in a register or in its slot.
/// One whose word the call does not read calls as before.
#[test]
fn a_state_store_is_inline_and_calls_nothing() {
    for (value, stored, calls) in [(1, 0x1234, 0), (2, 0x5678_9abc_def0, 0), (3, 7, 1)] {
        let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
        let store = Effect {
            reads: vec![1, 2],
            writes: vec![4],
            direct: Some((direct as Thunk as usize as u64, 0)),
            state: Some(StateAccess::Store {
                // The slot 3.
                offset: 48,
                value,
            }),
            ..Effect::default()
        };
        let op = |code, dst, a, b| Op {
            code,
            aux: 0,
            dst,
            a,
            b,
            imm: if code == Code::Call { 0 } else { u64::MAX },
        };
        let block = Block {
            ops: vec![op(Code::Call, 0, 0, 0), op(Code::Add, 5, 1, 2)],
            generics: Vec::new(),
            frame: vec![0; 6],
            calls: vec![store],
            leaves: Vec::new(),
            inputs: vec![(word(1), 1), (word(2), 2)],
            outputs: vec![(0, word(5))],
            memory: Memory::Thunk,
            narrow: 0,
        };
        let mut got = [0, 0x1234, 0x5678_9abc_def0, 7];
        let mut ram = vec![0u8; PAGES * 4096];
        let ran = compiled_on(&mut jit, &block, &mut got, 10, &mut ram, None);
        assert_eq!(ran.code, DONE);
        assert_eq!((ran.thunk_calls, ran.direct_calls), (0, calls));
        if calls == 0 {
            assert_eq!((got[3], got[0]), (stored, 0x1234 + 0x5678_9abc_def0));
        }
    }
}

/// A helper call with `Effect::registers` takes six words in the argument
/// registers and gives two in RAX and RDX, with no thunk and no direct
/// call (3e DESIGN.md J13), while other words stay live in the registers
/// that a call does not keep. A call whose words do not fit the effect
/// goes through `direct` as before.
#[test]
fn a_register_call_takes_its_words_in_registers() {
    for fits in [true, false] {
        let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
        let reads: Vec<Slot> = vec![1, 2, 3, 4, 5, 6];
        let effect = Effect {
            reads: reads.clone(),
            writes: vec![7, 8],
            leave: None,
            direct: Some((direct as Thunk as usize as u64, 0)),
            condition: None,
            registers: Some(Registers {
                function: fold_of(6),
                args: reads,
                // A word that the effect does not write: the call does not fit.
                results: if fits { vec![7, 8] } else { vec![7, 9] },
            }),
            fence: false,
            state: None,
            atomic: None,
        };
        // Words 1 to 6 are read again after the call, from the registers
        // that the allocator gave them.
        let mut ops = vec![Op {
            code: Code::Call,
            aux: 0,
            dst: 0,
            a: 0,
            b: 0,
            imm: 0,
        }];
        for n in 0..6u16 {
            ops.push(Op {
                code: Code::Add,
                aux: 0,
                dst: 10 + n,
                a: 1 + n,
                b: 7 + n % 2,
                imm: u64::MAX,
            });
        }
        let block = Block {
            ops,
            generics: Vec::new(),
            frame: vec![0; 16],
            calls: vec![effect],
            leaves: Vec::new(),
            inputs: (1..=6).map(|n| (word(n), u32::from(n))).collect(),
            outputs: (0..6).map(|n| (n, word(10 + n as Slot))).collect(),
            memory: Memory::Thunk,
            narrow: 0,
        };
        let slots: Vec<u128> = (0..8).map(|n| 0x1111_2222_3333_4444 * (n + 1)).collect();
        let mut expected = slots.clone();
        interpret(&block, &mut expected, &mut []);
        let mut got = slots;
        let mut ram = vec![0u8; PAGES * 4096];
        let ran = compiled_on(&mut jit, &block, &mut got, 10, &mut ram, None);
        assert_eq!((ran.code, &got), (DONE, &expected), "fits: {fits}");
        let calls = if fits { (0, 0) } else { (0, 1) };
        assert_eq!((ran.thunk_calls, ran.direct_calls), calls, "fits: {fits}");
    }
}

/// Leave another value in every register that the System V convention lets a
/// function change, as far as compiled code uses them. It comes last in a
/// function: what the function computes after it leaves values of its own.
macro_rules! clobber {
    () => {
        // SAFETY: it writes only the registers that it names.
        unsafe {
            std::arch::asm!(
                "mov rcx, -2",
                "mov rsi, -3",
                "mov rdi, -4",
                "mov r8, -5",
                "mov r9, -6",
                "mov r10, -7",
                "mov r11, -8",
                out("rcx") _,
                out("rsi") _,
                out("rdi") _,
                out("r8") _,
                out("r9") _,
                out("r10") _,
                out("r11") _,
                options(nomem, nostack),
            );
        }
    };
}

/// `fold::<6>`, which changes the registers that it may.
extern "sysv64" fn fold_and_clobber(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> Words {
    let words = fold::<6>(a, b, c, d, e, f);
    clobber!();
    words
}

/// The same with a seventh word, on the stack, which it changes there too:
/// the function owns that place.
extern "sysv64" fn fold_seven_and_clobber(
    a: u64,
    b: u64,
    c: u64,
    d: u64,
    e: u64,
    f: u64,
    mut g: u64,
) -> Words {
    // What `fold` makes of six words before it multiplies.
    let six = fold::<6>(a, b, c, d, e, f)
        .low
        .wrapping_mul(0xaaaa_aaaa_aaaa_aaab);
    let value = six.rotate_left(7) ^ g;
    *std::hint::black_box(&mut g) = !g;
    let words = Words {
        low: value.wrapping_mul(3),
        high: value.wrapping_mul(4),
    };
    clobber!();
    words
}

/// Card #3170: a register call with one result while nine words live in the
/// nine registers of the pool, all of them read after it. Its arguments are
/// any of these words in any order, so that they move between the argument
/// registers in chains and in cycles, words of the state that no register
/// holds, and constants. The function changes every register that it may.
/// With the defect that one of RSI, RDI and R8 to R11 is not kept, some word
/// is wrong.
#[test]
fn the_words_in_registers_live_across_a_register_call() {
    const LIVE: u16 = 9;
    let mut wrong = [0; 6];
    let forgets = (0..6).map(crate::Defect::CallForgets);
    for defect in std::iter::once(crate::Defect::None).chain(forgets) {
        let mut jit = Jit::with_capacity(16 << 20).expect("a code region");
        jit.seed_defect(defect);
        SHARED.with_borrow_mut(|other| other.seed_defect(defect));
        let mut random = Random(0x3170_0001);
        for round in 0..400 {
            // Words 1 to 9 are inputs, 10 to 18 the live words, 19 and 20
            // inputs that only the call reads, 21 and 22 constants, 23 the
            // result, 24 to 32 what is computed after the call.
            let mut frame = vec![0u64; 33];
            (frame[21], frame[22]) = (0x55, 0x1234_5678_9abc_def0);
            let op = |code, dst, a, b| Op {
                code,
                aux: 0,
                dst,
                a,
                b,
                // The mask of the sum.
                imm: u64::MAX,
            };
            let mut ops: Vec<Op> = (0..LIVE)
                .map(|n| op(Code::Add, 10 + n, 1 + n, 1 + (n + 1) % LIVE))
                .collect();
            // Each second call has a seventh word, on the stack.
            let stacked = round % 2 == 1;
            let reads: Vec<Slot> = (0..6 + usize::from(stacked))
                .map(|_| match random.below(6) {
                    0 => 19 + random.below(4) as Slot,
                    _ => 10 + random.below(LIVE.into()) as Slot,
                })
                .collect();
            ops.push(Op {
                imm: 0,
                ..op(Code::Call, 0, 0, 0)
            });
            ops.extend((0..LIVE).map(|n| op(Code::Add, 24 + n, 10 + n, 23)));
            let block = Block {
                ops,
                generics: Vec::new(),
                frame,
                calls: vec![Effect {
                    reads: reads.clone(),
                    writes: vec![23],
                    registers: Some(Registers {
                        function: if stacked {
                            fold_seven_and_clobber as StackedFn as usize as u64
                        } else {
                            fold_and_clobber as RegisterFn as usize as u64
                        },
                        args: reads,
                        results: vec![23],
                    }),
                    ..Effect::default()
                }],
                leaves: Vec::new(),
                inputs: (0..LIVE)
                    .map(|n| (word(1 + n), u32::from(n)))
                    .chain([(word(19), 9), (word(20), 10)])
                    .collect(),
                outputs: (0..LIVE).map(|n| (n.into(), word(24 + n))).collect(),
                memory: Memory::Thunk,
                narrow: 0,
            };
            let slots: Vec<u128> = (0..11).map(|_| random.value().into()).collect();
            let mut expected = slots.clone();
            interpret(&block, &mut expected, &mut []);
            let mut got = slots;
            let (code, _, thunk_calls) = compiled(&mut jit, &block, &mut got, 10);
            assert_eq!((code, thunk_calls), (DONE, 0));
            match defect {
                crate::Defect::CallForgets(place) => {
                    wrong[usize::from(place)] += usize::from(got != expected);
                }
                _ => assert_eq!(got, expected, "round {round}: {:?}", block.calls[0].reads),
            }
        }
    }
    SHARED.with_borrow_mut(|other| other.seed_defect(crate::Defect::None));
    assert!(wrong.iter().all(|count| *count > 300), "{wrong:?}");
}

/// `block` with the constant address of most of its loads and stores
/// computed before the access by an `Add`, as the lifter computes a base
/// register plus an offset (card #1213): a base and a displacement in either
/// order, small, large or past 32 bits, or a base and an index. The base and
/// the index are results of an operation, so that they are in registers.
/// Some leaves read the sum, which keeps it from the access, or the base,
/// which keeps the base alive past it.
fn with_sums(random: &mut Random, mut block: Block) -> Block {
    fn push(frame: &mut Vec<u64>, value: u64) -> Slot {
        frame.push(value);
        (frame.len() - 1) as Slot
    }
    // A word that no constant holds: the XOR of two constants.
    fn computed(frame: &mut Vec<u64>, out: &mut Vec<Op>, value: u64, random: &mut Random) -> Slot {
        let key = random.value();
        let (a, b) = (push(frame, value ^ key), push(frame, key));
        let dst = push(frame, 0);
        out.push(Op {
            code: Code::Xor,
            aux: 0,
            dst,
            a,
            b,
            imm: u64::MAX,
        });
        dst
    }
    let ops = std::mem::take(&mut block.ops);
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        if access_size(op.code).is_none() || random.below(5) == 0 {
            out.push(op);
            continue;
        }
        let address = block.frame_value(op.a);
        let displacement = match random.below(4) {
            0 => 0,
            1 => random.below(256),
            2 => random.below(1 << 20).wrapping_sub(1 << 19),
            _ => random.value(),
        };
        let frame = &mut block.frame;
        let base = computed(frame, &mut out, address.wrapping_sub(displacement), random);
        let other = if random.below(3) == 0 {
            computed(frame, &mut out, displacement, random)
        } else {
            push(frame, displacement)
        };
        let sum = push(frame, 0);
        let (a, b) = if random.below(2) == 0 {
            (base, other)
        } else {
            (other, base)
        };
        out.push(Op {
            code: Code::Add,
            aux: 0,
            dst: sum,
            a,
            b,
            imm: u64::MAX,
        });
        match random.below(6) {
            0 => block.leaves[op.imm as usize].push(sum),
            1 => block.leaves[op.imm as usize].push(base),
            _ => {}
        }
        out.push(Op { a: sum, ..op });
    }
    block.ops = out;
    block
}

impl Block {
    /// The constant of the word `slot` of the frame.
    fn frame_value(&self, slot: Slot) -> u64 {
        self.frame[usize::from(slot)]
    }
}

/// Card #1213: an output of one word to a narrow slot writes its low half
/// and leaves the high half, which the owner keeps at 0, as it is; to any
/// other slot it writes the high half with 0. A wide output writes both.
#[test]
fn an_output_to_a_narrow_slot_makes_no_store_to_its_high_half() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    for narrow in [0u128, 0b11] {
        let block = Block {
            ops: Vec::new(),
            generics: Vec::new(),
            frame: vec![0, 5, 6, 7],
            calls: Vec::new(),
            leaves: Vec::new(),
            inputs: Vec::new(),
            outputs: vec![
                (0, word(1)),
                (
                    1,
                    Place {
                        slot: 2,
                        wide: true,
                    },
                ),
                (2, word(1)),
            ],
            memory: Memory::Thunk,
            narrow,
        };
        let high = 0xdead_u128 << 64;
        let mut slots = [high; 3];
        let (code, _, _) = compiled(&mut jit, &block, &mut slots, 10);
        assert_eq!(code, DONE);
        let kept = if narrow & 1 != 0 { high } else { 0 };
        assert_eq!(slots, [kept | 5, 7 << 64 | 6, 5], "narrow {narrow:#b}");
    }
}

/// The ring of `patched_while_other_cpus_run`: `PLACES` places with `WAYS`
/// blocks each. A block adds 1 to the register 0 and leaves through its one
/// jump, which goes to its stub or to a block of the next place. The tag of
/// a block is its place, from 1.
const PLACES: usize = 64;
const WAYS: usize = 4;

/// A CPU of the ring, with nothing of the `Jit`, which another thread
/// changes meanwhile.
struct Runner {
    enter: Enter,
    context: Context,
    /// The code of the first block of each place.
    heads: Vec<u64>,
}

// SAFETY: the pointers of the context are the jump cache, which no block of
// the ring reads, and the tables of the TLB, which nothing changes.
unsafe impl Send for Runner {}

/// What a runner did: blocks, and runs that ended at a stub and at the
/// budget.
#[derive(Clone, Copy, Debug, Default)]
struct RunnerCounts {
    blocks: u64,
    stubs: u64,
    budgets: u64,
}

impl Runner {
    /// Run the ring until `stop`. Each run must have gone from place to
    /// place, whatever block of a place it took.
    fn run(mut self, stop: &std::sync::atomic::AtomicBool) -> RunnerCounts {
        const BUDGET_OF_RUN: i64 = 500;
        let mut counts = RunnerCounts::default();
        let mut place = 0;
        let mut slots = [0u128, 0x4000_0100, 0];
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let before = slots[0] as u64;
            self.context.budget = BUDGET_OF_RUN;
            self.context.chained = 0;
            // SAFETY: the code is that of a block of the ring, which stays
            // in the region while the runners run. A block loads its own
            // frame and only reads it, and has the three slots.
            let code = unsafe {
                (self.enter)(
                    &raw mut self.context,
                    self.heads[place],
                    slots.as_mut_ptr(),
                    std::ptr::null_mut(),
                )
            };
            let ran = (BUDGET_OF_RUN - self.context.budget) as u64;
            assert_eq!(slots[0] as u64 - before, ran, "each block adds 1");
            assert_eq!(slots[1..], [0x4000_0100, 0]);
            assert_eq!(self.context.chained, ran, "each block leaves by its jump");
            // A block that finds the budget spent has named itself.
            let last = match code {
                CHAIN => {
                    counts.stubs += 1;
                    place + ran as usize - 1
                }
                BUDGET => {
                    counts.budgets += 1;
                    place + ran as usize
                }
                other => panic!("the code {other:#x}"),
            };
            assert_eq!(self.context.block as usize, last % PLACES + 1);
            place = (place + ran as usize) % PLACES;
            counts.blocks += ran;
        }
        counts
    }
}

/// Link and unlink the jumps of a ring for `time` with `Jit::link` and
/// `Jit::drop_links` while other threads run them: the patches at each place
/// of a displacement modulo 8.
fn patched_while_other_cpus_run(time: std::time::Duration) -> [u64; 8] {
    let mut jit = Jit::with_capacity(16 << 20).expect("a code region");
    let mut random = Random(0x3130);
    // Operations of other lengths put the jumps at every place modulo 8. The
    // blocks read their frames, so those live until the end.
    let mut blocks = Vec::new();
    for at in 0..PLACES * WAYS {
        let mut block = Looping::new();
        for _ in 0..random.below(5) {
            let dst = block.frame.len() as Slot;
            block.frame.extend([0, 1 << random.below(14)]);
            block.ops.push(Op {
                code: Code::Add,
                aux: 0,
                dst,
                a: 5,
                b: dst + 1,
                imm: u64::MAX,
            });
            // The register 2 is 0, and gets a word that is 0 again.
            block.ops.push(Op {
                code: Code::Sub,
                aux: 0,
                dst,
                a: dst,
                b: dst + 1,
                imm: u64::MAX,
            });
            block.outputs = vec![(0, word(2)), (2, word(dst))];
        }
        blocks.push((block, at / WAYS + 1));
    }
    // The blocks of a place are far from each other, with other code between
    // them, so that the ways of a jump differ in three of its four bytes: a
    // half of an old and a half of a new displacement lead elsewhere.
    let mut filler = Looping::new();
    let mut entries = vec![None; blocks.len()];
    for at in 0..blocks.len() {
        let at = at * 101 % blocks.len();
        let (block, tag) = &mut blocks[at];
        entries[at] = Some(block.compile_as(&mut jit, NextPc::Relative(word(4)), 9, *tag as u64));
        for _ in 0..8 {
            filler.compile(&mut jit, NextPc::Absolute(word(5)), 9);
        }
    }
    let entries: Vec<Entry> = entries.into_iter().flatten().collect();
    assert_eq!((entries.len(), jit.stats.resets), (blocks.len(), 0));
    let displacement = |entry: &Entry| entry.address + u64::from(entry.sites[0].0) + 1;
    let lines = entries.iter().filter(|e| displacement(e) % 64 > 60).count();
    if jit.align_jumps {
        assert!(
            entries
                .iter()
                .all(|e| asm::inside_eight(displacement(e)) && e.site_count == 1)
        );
    }
    let runners = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .clamp(3, 8)
        - 1;
    let stop = std::sync::atomic::AtomicBool::new(false);
    let ready = std::sync::Barrier::new(runners + 1);
    let mut patches = [0u64; 8];
    let counts: Vec<RunnerCounts> = std::thread::scope(|scope| {
        let (stop, ready) = (&stop, &ready);
        let running: Vec<_> = (0..runners)
            .map(|_| {
                let runner = Runner {
                    enter: jit.enter,
                    context: jit.context(0, thunk, std::ptr::null_mut()),
                    heads: entries.iter().step_by(WAYS).map(|e| e.address).collect(),
                };
                scope.spawn(move || {
                    ready.wait();
                    runner.run(stop)
                })
            })
            .collect();
        ready.wait();
        let start = std::time::Instant::now();
        for round in 0u64.. {
            if round % 1024 == 0 && start.elapsed() >= time {
                break;
            }
            let from = random.below(entries.len() as u64) as usize;
            let next = (from / WAYS + 1) % PLACES * WAYS;
            let to = entries[next + random.below(WAYS as u64) as usize];
            let links = jit.stats.links;
            assert!(jit.link(&entries[from], 0, &to));
            patches[(displacement(&entries[from]) % 8) as usize] += jit.stats.links - links;
            if round % 64 == 0 {
                jit.drop_links(entries[random.below(entries.len() as u64) as usize].address);
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        running
            .into_iter()
            .map(|runner| runner.join().expect("a runner"))
            .collect()
    });
    eprintln!(
        "{runners} runners: {counts:?}; {lines} jumps across two lines of the cache; links at each place modulo 8: {patches:?}, unlinks: {}",
        jit.stats.unlinks
    );
    assert!(jit.stats.unlinks > 0);
    for count in &counts {
        assert!(count.blocks > 0 && count.stubs + count.budgets > 0);
    }
    assert!(counts.iter().any(|count| count.stubs > 0));
    assert!(counts.iter().any(|count| count.budgets > 0));
    patches
}

/// Card #3130, the second half of rule L1 of card #3124. The places 1 to 3
/// modulo 8 are inside eight aligned bytes and at no multiple of 4. Without
/// the alignment (`VMLAB_HV_JIT_ALIGN=0`) a runner can die: a store that
/// crosses a line of the host's cache is seen in halves.
#[test]
fn a_link_is_patched_while_other_cpus_run_the_jump() {
    let patches = patched_while_other_cpus_run(std::time::Duration::from_secs(2));
    assert!(patches[..5].iter().all(|count| *count > 500), "{patches:?}");
}

/// The same for longer, by hand.
#[test]
#[ignore = "runs for 50 s: by hand"]
fn a_link_is_patched_while_other_cpus_run_the_jump_for_long() {
    patched_while_other_cpus_run(std::time::Duration::from_secs(50));
}

/// A shared region for two JITs, and a block of the first one in each of its
/// first parts.
fn shared_blocks(count: usize) -> (Shared, Jit, Vec<(Looping, Entry)>) {
    let shared = Shared::new(1 << 20, 2, Memory::Thunk).expect("a code region");
    let mut jit = Jit::of_shared(&shared);
    let blocks = (0..count)
        .map(|_| {
            jit.close_part();
            let mut block = Looping::new();
            let entry = block.compile(&mut jit, NextPc::Relative(word(4)), 9);
            (block, entry)
        })
        .collect();
    (shared, jit, blocks)
}

/// macos-m1 card #3194, L2: a link leads only to a block that is current, and
/// only from one. A part that is dropped loses the links into it, and those
/// between other parts stay.
#[test]
fn a_block_that_is_dropped_gets_no_new_link() {
    let (shared, mut jit, mut blocks) = shared_blocks(4);
    let entries: Vec<_> = blocks.iter().map(|(_, entry)| *entry).collect();
    let part = |at: usize| jit.part_of(&entries[at]).unwrap();
    let parts: Vec<_> = (0..4).map(part).collect();
    assert_eq!(parts, [0, 1, 2, 3]);
    // Another CPU links the code of the first one.
    let mut other = Jit::of_shared(&shared);
    for (from, to) in [(0, 1), (1, 2), (3, 2)] {
        assert!(other.link(&entries[from], 0, &entries[to]));
        // It is a link already.
        assert!(jit.link(&entries[from], 0, &entries[to]));
    }
    assert_eq!((other.stats.links, jit.stats.links), (3, 0));
    let mut slots = [0u128, 0x4000_0100, 0];
    let mut run = |jit: &Jit, at: usize| {
        let (block, entry) = &mut blocks[at];
        let (code, context) = block.run(jit, entry, &mut slots, 10);
        (code, context.chained)
    };
    // 0, 1 and 2, whose jump is not linked.
    assert_eq!(run(&jit, 0), (CHAIN, 3));
    shared.drop_code(2);
    assert_eq!(shared.links_cut(), 2);
    assert_eq!(run(&jit, 0), (CHAIN, 2));
    assert_eq!(run(&jit, 3), (CHAIN, 1));
    // Neither to the dropped block nor from it.
    for (from, to) in [(1, 2), (3, 2), (2, 1)] {
        assert!(!other.link(&entries[from], 0, &entries[to]));
        assert!(!jit.link(&entries[from], 0, &entries[to]));
    }
    let jumps = |shared: &Shared| shared.linked().len();
    assert_eq!(jumps(&shared), 1);
    assert_eq!(run(&jit, 1), (CHAIN, 1));
    // The part is used again: an entry of before is of no code in it.
    // SAFETY: no code runs.
    unsafe { shared.give(2, true) };
    assert!(!other.link(&entries[2], 0, &entries[1]));
    assert!(!other.link(&entries[1], 0, &entries[2]));
    // SAFETY: as above, and no JIT of it is used after this.
    unsafe { shared.empty() };
    assert_eq!(jumps(&shared), 0);
}

/// The same while two CPUs link and a third one drops: when a part was
/// dropped, no jump of code that is current leads into it.
#[test]
fn links_and_drops_at_the_same_time_leave_no_link_into_a_dropped_part() {
    for _ in 0..200 {
        let (shared, _jit, blocks) = shared_blocks(8);
        let entries: Vec<_> = blocks.iter().map(|(_, entry)| *entry).collect();
        let start = std::sync::Barrier::new(3);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    let mut jit = Jit::of_shared(&shared);
                    start.wait();
                    for round in 0..64 {
                        for (at, from) in entries.iter().enumerate() {
                            jit.link(from, 0, &entries[(at + round) % 8]);
                        }
                    }
                });
            }
            start.wait();
            for part in 0..4 {
                shared.drop_code(part);
            }
        });
        for (jump, target) in shared.linked() {
            for address in [jump, target] {
                let part = shared.pool.part_of(address).unwrap();
                assert!(part >= 4, "a link of the dropped part {part}");
            }
        }
        // Each jump leads to its stub or to a block that is current.
        for from in &entries[4..] {
            let (jump, stub) = from.sites[0];
            let jump = from.address + u64::from(jump);
            let to = (jump + 5).wrapping_add_signed(shared.pool.displacement(jump + 1).into());
            let current = entries[4..].iter().any(|entry| entry.address == to);
            assert!(current || to == from.address + u64::from(stub));
        }
    }
}

/// L2 and D1 at their worst moments. A CPU looked at both blocks and waits for
/// the lock of the target when its part goes: it makes no link. And a drop
/// moves the generation before it takes that lock: no link comes after its cut.
#[test]
fn a_link_that_waits_for_the_lock_while_its_target_goes_is_not_made() {
    let (shared, _jit, blocks) = shared_blocks(3);
    let entries: Vec<_> = blocks.iter().map(|(_, entry)| *entry).collect();
    let generation = |at: usize| shared.generation_of(entries[at].address);
    let asked = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let set = shared.links.set(1);
        let linker = scope.spawn(|| {
            let mut jit = Jit::of_shared(&shared);
            asked.wait();
            jit.link(&entries[0], 0, &entries[1])
        });
        asked.wait();
        // Until the linker is at the lock. Too short a wait hides the defect
        // and never fails.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let dropper = scope.spawn(|| shared.drop_code(1));
        let started = std::time::Instant::now();
        while generation(1) == Some(entries[1].generation) {
            let waited = started.elapsed();
            assert!(
                waited.as_secs() < 10,
                "the lock comes before the generation"
            );
            std::thread::yield_now();
        }
        drop(set);
        assert!(!linker.join().unwrap(), "a link to a block that is gone");
        dropper.join().unwrap();
    });
    assert!(shared.linked().is_empty());
}
