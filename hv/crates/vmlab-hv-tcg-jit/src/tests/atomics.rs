//! The inline atomics (card #3217) against their definition: each operation
//! and size in random blocks that spill, on a hit, a miss, in a watched page,
//! while a CPU waits, and for an owner that keeps the accesses.

use super::*;
use std::sync::atomic::AtomicUsize;

const OPS: [AtomicOp; 6] = [
    AtomicOp::Add,
    AtomicOp::Swap,
    AtomicOp::Compare,
    AtomicOp::Clear,
    AtomicOp::Xor,
    AtomicOp::Set,
];

fn mask(bytes: u8) -> u64 {
    u64::MAX >> (64 - 8 * u32::from(bytes))
}

/// What the memory gets, `None` where a compare finds another value.
fn apply(op: AtomicOp, bytes: u8, old: u64, operand: u64, expected: u64) -> Option<u64> {
    let new = match op {
        AtomicOp::Add => old.wrapping_add(operand),
        AtomicOp::Swap => operand,
        AtomicOp::Compare if old == expected & mask(bytes) => operand,
        AtomicOp::Compare => return None,
        AtomicOp::Clear => old & !operand,
        AtomicOp::Xor => old ^ operand,
        AtomicOp::Set => old | operand,
    };
    Some(new & mask(bytes))
}

fn read(ram: &[u8], at: usize, bytes: u8) -> u64 {
    let mut value = [0u8; 8];
    value[..usize::from(bytes)].copy_from_slice(&ram[at..at + usize::from(bytes)]);
    u64::from_le_bytes(value)
}

fn write(ram: &mut [u8], at: usize, bytes: u8, value: u64) {
    ram[at..at + usize::from(bytes)].copy_from_slice(&value.to_le_bytes()[..usize::from(bytes)]);
}

/// The atomic on `frame` and `ram`. `false`: its address is outside.
fn run(atomic: &Atomic, frame: &mut [u64], ram: &mut [u8]) -> bool {
    let word = |slot: Slot| frame[usize::from(slot)];
    let Some(at) = offset_of(word(atomic.address), atomic.bytes) else {
        return false;
    };
    let old = read(ram, at, atomic.bytes);
    let expected = if atomic.op == AtomicOp::Compare {
        word(atomic.expected)
    } else {
        0
    };
    if let Some(new) = apply(atomic.op, atomic.bytes, old, word(atomic.operand), expected) {
        write(ram, at, atomic.bytes, new);
    }
    frame[usize::from(atomic.result)] = old;
    true
}

/// What the thunk was asked for an atomic: the request, and the words of the
/// address, the operand, the expected value (of a compare) and the result.
type Asked = (u64, [u64; 4]);

struct Machine {
    ops: Vec<Op>,
    accesses: Vec<Effect>,
    frame: *mut u64,
    words: usize,
    ram: *mut u8,
    asked: Vec<Asked>,
}

/// # Safety
/// `env` is a `Machine` whose frame and memory are valid.
unsafe extern "sysv64" fn serve(env: *mut c_void, index: u64, _block: *mut c_void) -> u64 {
    // SAFETY: the test passes its `Machine`.
    let env = unsafe { &mut *env.cast::<Machine>() };
    // SAFETY: the frame of the test, as long as its `words`.
    let frame = unsafe { std::slice::from_raw_parts_mut(env.frame, env.words) };
    // SAFETY: the memory of the test, `PAGES` pages.
    let ram = unsafe { std::slice::from_raw_parts_mut(env.ram, PAGES * 4096) };
    let op = env.ops[(index & 0xffff_ffff) as usize];
    assert_eq!(op.code, Code::Access);
    let atomic = env.accesses[op.imm as usize].atomic.expect("an atomic");
    let request = index & !0xffff_ffff;
    let left = matches!(request, 0 | MISS) && !run(&atomic, frame, ram);
    let word = |slot: Slot| frame[usize::from(slot)];
    let words = [
        word(atomic.address),
        word(atomic.operand),
        if atomic.op == AtomicOp::Compare {
            word(atomic.expected)
        } else {
            0
        },
        word(atomic.result),
    ];
    env.asked.push((request, words));
    if left { LEFT } else { 0 }
}

/// How a block runs.
#[derive(Clone, Copy, Debug)]
struct Way {
    memory: Memory,
    /// Each write entry is there.
    hits: bool,
    /// The entries are of the lower level and so are the atomics.
    user: bool,
    waiters: usize,
    shared: bool,
}

/// The atomics of a block, the pure operations between them, and what is
/// read at its end.
struct Case {
    ops: Vec<Op>,
    accesses: Vec<Effect>,
    frame: Vec<u64>,
    outputs: Vec<(u32, Place)>,
}

fn run_case(jit: &mut Jit, case: &Case, way: Way, ram: &mut [u8]) -> (u64, [u128; 16], Vec<Asked>) {
    let numbers: Vec<u32> = (0..case.ops.len() as u32).rev().collect();
    let shape = Shape {
        ops: &case.ops,
        generics: &[],
        frame: &case.frame,
        accesses: &case.accesses,
        calls: &[],
        leaves: &[Vec::new()],
        inputs: &[],
        outputs: &case.outputs,
        instructions: 1,
        chain: None,
        next: None,
        memory: way.memory,
        sides: &[],
        narrow: 0,
        shared: way.shared.then_some(&numbers),
    };
    let entry = jit.compile(&shape).expect("a block");
    let mut frame = case.frame.clone();
    let mut ops = case.ops.clone();
    if way.shared {
        frame.fill(0x6b33_dead_6b33_dead);
        ops.reverse();
    }
    let watch: Vec<AtomicU32> = (0..PAGES)
        .map(|page| AtomicU32::new(u32::from(page == WATCHED_PAGE)))
        .collect();
    let mut tlb = FastTlb::new();
    for (page, watch) in watch.iter().enumerate().filter(|_| way.hits) {
        let at = page * 4096;
        tlb.fill(
            usize::from(!way.user),
            true,
            RAM + at as u64,
            ram.as_ptr() as usize + at,
            &raw const *watch as usize,
            at as u64,
            12,
            false,
        );
    }
    let mut env = Machine {
        ops,
        accesses: case.accesses.clone(),
        frame: frame.as_mut_ptr(),
        words: frame.len(),
        ram: ram.as_mut_ptr(),
        asked: Vec::new(),
    };
    let waiters = AtomicUsize::new(way.waiters);
    let mut context = jit.context(100, serve, (&raw mut env).cast());
    context.writes = tlb.table(1, true);
    context.user_writes = tlb.table(0, true);
    context.waiters = &waiters;
    let mut slots = [0u128; 16];
    // SAFETY: the entry was just compiled from this block, the slots and the
    // frame are as large as it names, and the tables, the watch words and the
    // count live through the run.
    let code = unsafe {
        jit.enter(
            &entry,
            &raw mut context,
            slots.as_mut_ptr(),
            frame.as_mut_ptr(),
        )
    };
    (code, slots, env.asked)
}

/// A word that is a constant or, where `computed`, the result of an operation
/// that the block runs.
fn give(case: &mut Case, value: u64, computed: bool, random: &mut Random) -> Slot {
    let push = |frame: &mut Vec<u64>, value| {
        frame.push(value);
        (frame.len() - 1) as Slot
    };
    if !computed {
        return push(&mut case.frame, value);
    }
    let key = random.next();
    let a = push(&mut case.frame, value ^ key);
    let b = push(&mut case.frame, key);
    let dst = push(&mut case.frame, 0);
    case.ops.push(Op {
        code: Code::Xor,
        aux: 0,
        dst,
        a,
        b,
        imm: u64::MAX,
    });
    dst
}

fn random_case(random: &mut Random, start: &[u8], user: bool) -> Case {
    let mut case = Case {
        ops: Vec::new(),
        accesses: Vec::new(),
        frame: vec![0],
        outputs: Vec::new(),
    };
    // The words that later operations and the end of the block can read.
    let mut words: Vec<Slot> = Vec::new();
    for _ in 0..random.below(12) {
        let value = random.value();
        let word = give(&mut case, value, true, random);
        words.push(word);
    }
    // One place in each page, so that atomics meet each other's values.
    let mut ram = start.to_vec();
    for _ in 0..1 + random.below(8) {
        let op = OPS[random.below(6) as usize];
        let bytes = 1u8 << random.below(4);
        let page = random.below(PAGES as u64) as usize;
        let at = page * 4096 + 0xff0 + usize::from(bytes) * (random.below(2) as usize);
        let computed = random.below(3) != 0;
        let address = give(&mut case, RAM + at as u64, computed, random);
        let operand = if words.is_empty() || random.below(2) == 0 {
            let (value, computed) = (random.value(), random.below(2) == 0);
            give(&mut case, value, computed, random)
        } else {
            words[random.below(words.len() as u64) as usize]
        };
        // Half of the compares meet the value of the memory in the bytes of
        // the access, and none above them.
        let expected = if op == AtomicOp::Compare && random.below(2) == 0 {
            let value = read(&ram, at, bytes) | random.next() & !mask(bytes);
            let computed = random.below(2) == 0;
            give(&mut case, value, computed, random)
        } else {
            operand
        };
        case.frame.push(0);
        let atomic = Atomic {
            op,
            bytes,
            user,
            address,
            operand,
            expected,
            result: (case.frame.len() - 1) as Slot,
        };
        // Follow the values, for the compares after this one.
        let mut frame = case.frame.clone();
        let mut scratch = start.to_vec();
        for op in &case.ops {
            if op.code == Code::Access {
                let earlier = case.accesses[op.imm as usize].atomic.expect("an atomic");
                assert!(run(&earlier, &mut frame, &mut scratch));
            } else {
                // SAFETY: the operations of `give` are in the frame.
                assert!(unsafe { step_unchecked(op, &mut frame, &[]) });
            }
        }
        assert!(run(&atomic, &mut frame, &mut scratch));
        ram = scratch;
        case.ops.push(Op {
            code: Code::Access,
            aux: 0,
            dst: 0,
            a: 0,
            b: 0,
            imm: case.accesses.len() as u64,
        });
        case.accesses.push(Effect {
            reads: vec![address, operand, expected],
            writes: vec![atomic.result],
            leave: Some(0),
            atomic: Some(atomic),
            ..Effect::default()
        });
        // A result that nothing reads, for the forms without one.
        if random.below(3) != 0 {
            words.push(atomic.result);
        }
    }
    for (slot, word) in words.iter().rev().take(16).enumerate() {
        case.outputs.push((
            slot as u32,
            Place {
                slot: *word,
                wide: false,
            },
        ));
    }
    case
}

#[test]
fn inline_atomics_leave_what_their_definition_leaves() {
    let mut jit = Jit::with_capacity(16 << 20).expect("a code region");
    let mut random = Random(0x3217);
    // How often each operation and size ran inline, and compares that wrote.
    let mut inline = [[0u32; 4]; 6];
    let (mut wrote, mut differed) = (0, 0);
    for round in 0..6000 {
        let way = Way {
            memory: if round % 4 == 0 {
                Memory::Logged
            } else {
                Memory::Inline
            },
            hits: round % 5 != 0,
            user: round % 3 == 0,
            waiters: usize::from(round % 7 == 0) * 2,
            shared: round % 2 == 0,
        };
        let start = pattern(&mut random);
        let case = random_case(&mut random, &start, way.user);
        let mut frame = case.frame.clone();
        let mut expected = start.clone();
        let mut want: Vec<Asked> = Vec::new();
        for op in &case.ops {
            if op.code != Code::Access {
                // SAFETY: the operations of `give` are in the frame.
                assert!(unsafe { step_unchecked(op, &mut frame, &[]) });
                continue;
            }
            let atomic = case.accesses[op.imm as usize].atomic.expect("an atomic");
            assert!(run(&atomic, &mut frame, &mut expected));
            let word = |slot: Slot| frame[usize::from(slot)];
            let compare = atomic.op == AtomicOp::Compare;
            let old = word(atomic.result);
            let words = [
                word(atomic.address),
                word(atomic.operand),
                if compare { word(atomic.expected) } else { 0 },
                old,
            ];
            let read = case
                .outputs
                .iter()
                .any(|(_, place)| place.slot == atomic.result)
                || case.accesses.iter().any(|other| {
                    let other = other.atomic.expect("an atomic");
                    other.operand == atomic.result || other.expected == atomic.result
                });
            let gives = matches!(
                atomic.op,
                AtomicOp::Add | AtomicOp::Swap | AtomicOp::Compare
            );
            if !gives && (read || way.memory == Memory::Logged) {
                want.push((0, words));
            } else if !way.hits {
                want.push((MISS, words));
            } else {
                let kind = OPS.iter().position(|op| *op == atomic.op).expect("listed");
                inline[kind][atomic.bytes.trailing_zeros() as usize] += 1;
                if compare {
                    let same = old == word(atomic.expected) & mask(atomic.bytes);
                    *if same { &mut wrote } else { &mut differed } += 1;
                }
                if (word(atomic.address) - RAM) / 4096 == WATCHED_PAGE as u64 {
                    want.push((WATCHED, words));
                }
                if way.waiters != 0 {
                    want.push((WAITED, words));
                }
                if way.memory == Memory::Logged {
                    want.push((LOGGED, words));
                }
            }
        }
        let mut slots = [0u128; 16];
        for (slot, place) in &case.outputs {
            slots[*slot as usize] = place.read(&frame);
        }
        let mut ram = start;
        let (code, got, asked) = run_case(&mut jit, &case, way, &mut ram);
        assert_eq!(code, DONE, "round {round}: {way:?}");
        assert!(ram == expected, "round {round}: {way:?}: the memories");
        assert_eq!(got, slots, "round {round}: {way:?}");
        assert_eq!(asked.len(), want.len(), "round {round}: {way:?}");
        for (asked, want) in asked.iter().zip(&want) {
            assert_eq!(asked.0, want.0, "round {round}: {way:?}");
            // `WAITED` reads no word, and a form without a result has none.
            if asked.0 == WAITED {
                continue;
            }
            assert_eq!(asked.1[..3], want.1[..3], "round {round}: {way:?}");
            let gives = case.accesses.iter().all(|access| {
                let op = access.atomic.expect("an atomic").op;
                matches!(op, AtomicOp::Add | AtomicOp::Swap | AtomicOp::Compare)
            });
            if gives {
                assert_eq!(asked.1[3], want.1[3], "round {round}: {way:?}");
            }
        }
    }
    let few = inline.iter().flatten().any(|count| *count < 50);
    assert!(!few, "{inline:?}");
    assert!(wrote > 200 && differed > 200, "{wrote} {differed}");
}

/// An atomic whose page is not in the memory leaves the block, and one with
/// the rights of the other level does not hit.
#[test]
fn an_atomic_looks_up_the_table_of_its_level_and_leaves_through_its_leave() {
    let mut jit = Jit::with_capacity(1 << 20).expect("a code region");
    let case = |address: u64, user: bool| Case {
        ops: vec![Op {
            code: Code::Access,
            aux: 0,
            dst: 0,
            a: 0,
            b: 0,
            imm: 0,
        }],
        accesses: vec![Effect {
            reads: vec![1, 2, 2],
            writes: vec![3],
            leave: Some(0),
            atomic: Some(Atomic {
                op: AtomicOp::Add,
                bytes: 8,
                user,
                address: 1,
                operand: 2,
                expected: 2,
                result: 3,
            }),
            ..Effect::default()
        }],
        frame: vec![0, address, 5, 0],
        outputs: vec![(
            0,
            Place {
                slot: 3,
                wide: false,
            },
        )],
    };
    for entries in [false, true] {
        for user in [false, true] {
            let way = Way {
                memory: Memory::Inline,
                hits: true,
                user: entries,
                waiters: 0,
                shared: false,
            };
            let mut ram = vec![0u8; PAGES * 4096];
            write(&mut ram, 8, 8, 7);
            let (code, slots, asked) = run_case(&mut jit, &case(RAM + 8, user), way, &mut ram);
            assert_eq!((code, slots[0], read(&ram, 8, 8)), (DONE, 7, 12));
            assert_eq!(asked.len(), usize::from(entries != user));
            let (code, slots, asked) = run_case(
                &mut jit,
                &case(RAM + (PAGES * 4096) as u64, user),
                way,
                &mut ram,
            );
            assert_eq!((code, slots[0], asked.len()), (LEFT, 0, 1));
        }
    }
}
