//! The harness of GZ28f (S6 of `hv/docs/plans/phase-asahi/GZ28-REPORT.md`):
//! a kernel that spills to the thread's stack and fills from it, in the
//! encoding of Mesa's `agx_pack.c` (read for facts under D3), translated
//! and run by the executor over two groups.
//!
//! The kernel is Mesa's `linear` of `tests/corpus/cs.jsonl` (`OUT[i] = 3i +
//! 7`) with its value taken through the stack: `stack_adjust 16`, the value
//! spilled as an `i32` at byte 4 and the thread's place as an `i16` at
//! byte 2, both registers overwritten, then the value filled from the
//! offset in a register and the place from the immediate, and their sum
//! stored. So each thread writes `4i + 7` only if both fills read what its
//! own spills wrote. The device test of the same kernel on the host's
//! Vulkan is `vmlab-hv-devices`' `a_kernel_that_spills_to_its_stack_stores_what_it_filled`.

use std::collections::HashMap;

use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::program::from_parts;
use vmlab_hv_agx::spirv::{num, op};
use vmlab_hv_agx::translate::{
    Bindings, KERNEL_PUSH_BYTES, PAGE, Stage, TABLE_SECOND, TABLE_TOP, translate,
};

/// `OUT` of the compute corpus, and where the memory of the test keeps the
/// address table, the zero bytes and `OUT`'s page.
const OUT: u64 = 0x10_0000_0000;
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE: u64 = 0x4000_0000;
const UNWRITTEN: u32 = 0xdead_beef;
const THREADS: u32 = 16;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The index of a stack access: a byte offset, or the 32-bit register at a
/// half.
enum Ix {
    Imm(u16),
    Reg(u64),
}

/// `stack_load` or `stack_store` of the register at half `reg`, long, as
/// `agx_pack.c` packs it.
fn stack_op(load: bool, reg: u64, reg32: bool, index: Ix, format: u64, mask: u64) -> Vec<u8> {
    let (o, ot) = match index {
        Ix::Imm(v) => (u64::from(v), 1),
        Ix::Reg(h) => (h, 0),
    };
    let raw: u64 = if load { 0x35 } else { 0xb5 }
        | (format & 3) << 8
        | (reg & 0x3f) << 10
        | (o & 0xf) << 20
        | ot << 24
        | 1 << 26
        | ((o >> 4) & 0xf) << 32
        | ((reg >> 6) & 3) << 40
        | 1 << 46
        | 1 << 47
        | u64::from(reg32) << 49
        | (format >> 2) << 50
        | mask << 52
        | (o >> 8) << 56;
    raw.to_le_bytes().to_vec()
}

/// The kernel and Mesa's line for each of its instructions.
fn spilling_kernel() -> (Vec<u8>, Vec<&'static str>) {
    let parts: Vec<(Vec<u8>, &str)> = vec![
        (hex("b500010521800000"), "stack_adjust 16"),
        // `linear`'s place of the thread.
        (hex("f2011004"), "mov      $r0, thread_in_grid_x"),
        (hex("f2051104"), "mov      $r1, thread_in_grid_y"),
        (hex("f2091204"), "mov      $r2, thread_in_grid_z"),
        (hex("8e05c2466c000000"), "iadd     $r1, ^r1.sx, ^r2.sx"),
        (hex("9e01c28600c00603"), "imadd    $r0, ^r1.sx, 200, ^r0.sx"),
        (hex("1e05403600070000"), "imadd    r1, r0.sx, 3, 7"),
        // The spills.
        (
            stack_op(false, 2, true, Ix::Imm(4), 2, 1),
            "stack_store r1, 4, i32, x, a",
        ),
        (
            stack_op(false, 0, false, Ix::Imm(2), 1, 1),
            "stack_store r0l, 2, i16, x, a",
        ),
        (hex("620500000000"), "ldimm    r1, 0"),
        (hex("620904000000"), "ldimm    r2, 4"),
        // The fills.
        (
            stack_op(true, 2, true, Ix::Reg(4), 2, 1),
            "stack_load r1, r2.sx, i32, x, a",
        ),
        (
            stack_op(true, 4, false, Ix::Imm(2), 1, 1),
            "stack_load r2l, 2, i16, x, a",
        ),
        (hex("8e05c2466c000000"), "iadd     $r1, ^r1.sx, ^r2.sx"),
        // `linear`'s store.
        (hex("620900000000"), "ldimm    r2, 0"),
        (hex("620d10000000"), "ldimm    r3, 16"),
        (
            hex("4509040400c01200"),
            "store    r1, dr2, r0.sx, i32, x, a",
        ),
        (hex("8800"), "stop"),
    ];
    let code = parts.iter().flat_map(|(b, _)| b.iter().copied()).collect();
    (code, parts.iter().map(|(_, l)| *l).collect())
}

/// `OUT`'s one page through the address table of GD4.
struct Paged {
    words: HashMap<u64, u32>,
}

impl Paged {
    fn second() -> u64 {
        TABLE + 8 * TABLE_TOP
    }
}

impl DeviceMemory for Paged {
    fn read(&self, a: u64) -> Option<u32> {
        let top = TABLE + 8 * ((OUT >> 25) & (TABLE_TOP - 1));
        let second = Self::second() + 8 * ((OUT >> 14) & (TABLE_SECOND - 1));
        let entry = |a: u64, e: u64| {
            if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            }
        };
        if a & !7 == top {
            return Some(entry(a, Self::second()));
        }
        if a & !7 == second {
            return Some(entry(a, DEVICE));
        }
        if (TABLE..TABLE + 8 * (TABLE_TOP + TABLE_SECOND)).contains(&a)
            || (ZERO..ZERO + 16).contains(&a)
        {
            return Some(0);
        }
        self.words.get(&a).copied()
    }

    fn write(&mut self, a: u64, v: u32) -> bool {
        match self.words.get_mut(&a) {
            Some(w) => {
                *w = v;
                true
            }
            None => false,
        }
    }
}

/// `OUT`'s page after `threads` threads in groups of up to 8 ran `code`.
fn run(code: &[u8], threads: u32) -> Paged {
    run_module(code, threads, |spirv| spirv)
}

/// As [`run`], with the module changed by `change` first.
fn run_module(code: &[u8], threads: u32, change: impl Fn(Vec<u32>) -> Vec<u32>) -> Paged {
    let program = from_parts(code, None).unwrap();
    let local = [threads.min(8), 1, 1];
    let bindings = Bindings {
        local_size: local,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    assert_eq!(t.interface.push_bytes, KERNEL_PUSH_BYTES);
    let mut memory = Paged {
        words: (0..PAGE / 4).map(|i| (DEVICE + 4 * i, UNWRITTEN)).collect(),
    };
    let mut push = vec![TABLE as u32, (TABLE >> 32) as u32, ZERO as u32, 0];
    for g in [threads, 1, 1] {
        push.extend([g, 0]);
    }
    push.extend([u32::MAX, u32::MAX, 0, 0, 0, 0, 0, 0]);
    let ran = exec::dispatch(
        &change(t.spirv),
        &Grid {
            groups: [threads / local[0], 1, 1],
            local,
            limit: None,
        },
        &[],
        &push,
        &mut memory,
    )
    .unwrap();
    assert_eq!(ran, u64::from(threads));
    memory
}

#[test]
fn a_kernel_that_spills_to_its_stack_fills_what_each_thread_spilled() {
    let (code, lines) = spilling_kernel();
    let program = from_parts(&code, None).unwrap();
    assert_eq!(program.main.len(), lines.len());
    for (i, want) in program.main.iter().zip(&lines) {
        let ours = i.disasm(i.offset);
        assert_eq!(ours[28..].trim(), *want);
    }
    let memory = run(&code, THREADS);
    for i in 0..PAGE / 4 {
        let want = if i < u64::from(THREADS) {
            4 * i as u32 + 7
        } else {
            UNWRITTEN
        };
        assert_eq!(memory.words[&(DEVICE + 4 * i)], want, "OUT[{i}]");
    }
}

/// `ldimm r<n>, <bits>`.
fn ldimm(n: u8, bits: u32) -> Vec<u8> {
    let mut code = vec![0x62, 1 | (4 * n)];
    code.extend(bits.to_le_bytes());
    code
}

/// `store r1, dr2, r0.sx, i32, x, a` at `OUT[index]`.
fn out(index: u32) -> Vec<u8> {
    let mut code = ldimm(0, index);
    code.extend(hex("4509040400c01200"));
    code
}

/// What the bytes around a converting store hold before it.
const FILL: u32 = 0xa5a5_a5a5;

/// Each value a store as `u8norm` converts, and the byte it writes: 0, 1,
/// one that is a byte's own, one that rounds up, a tie, which goes to the
/// even byte, and one below 0 and one above 1, which clamp.
const U8NORM: [(f32, u8); 8] = [
    (0.0, 0),
    (1.0, 255),
    (0.2, 51),
    (0.25, 64),
    (0.5, 128),
    (0.75, 191),
    (-1.0, 0),
    (2.0, 255),
];

/// The half float of a value of [`U8NORM`], all but one exact.
fn half(f: f32) -> u32 {
    match f {
        0.0 => 0,
        0.2 => 0x3266,
        f => {
            let bits = f.to_bits();
            (bits >> 31) << 15 | (((bits >> 23) & 0xff) - 112) << 10 | (bits >> 13) & 0x3ff
        }
    }
}

/// G42: a store as `u8norm` writes the byte of a float in a 32-bit or a
/// 16-bit register, and no other byte of its half or its word, and a load
/// as `u8norm` gives the float of the byte. The words are our own, in the
/// encoding of Mesa's `agx_pack.c`; that the stack converts as device
/// memory does is inferred (TR, `translate/stack.rs`).
#[test]
fn a_u8norm_stack_access_converts_and_keeps_the_other_byte_of_the_half() {
    let store = stack_op(false, 2, true, Ix::Imm(5), 4, 1);
    let line = vmlab_hv_agx::isa::decode_one(&store, 0).unwrap().disasm(0);
    assert_eq!(line[28..].trim(), "stack_store r1, 5, u8norm, x, a");
    for wide in [true, false] {
        for byte in 0..4u16 {
            let mut code = hex("b500010521800000"); // stack_adjust 16
            code.extend(ldimm(2, 0));
            code.extend(ldimm(3, 16));
            for (k, (f, _)) in U8NORM.iter().enumerate() {
                let k = k as u32;
                code.extend(ldimm(1, FILL));
                code.extend(stack_op(false, 2, true, Ix::Imm(4), 2, 1));
                code.extend(ldimm(1, if wide { f.to_bits() } else { half(*f) }));
                code.extend(stack_op(false, 2, wide, Ix::Imm(4 + byte), 4, 1));
                code.extend(stack_op(true, 2, true, Ix::Imm(4), 2, 1));
                code.extend(out(2 * k));
                code.extend(ldimm(1, 0));
                code.extend(stack_op(true, 2, wide, Ix::Imm(4 + byte), 4, 1));
                code.extend(out(2 * k + 1));
            }
            code.extend(hex("8800"));
            let memory = run(&code, 1);
            for (k, (f, want)) in U8NORM.iter().enumerate() {
                let at = |i: usize| memory.words[&(DEVICE + 4 * i as u64)];
                let mut word = FILL.to_le_bytes();
                word[usize::from(byte)] = *want;
                let case = format!("{f} at byte {byte}, 32-bit {wide}");
                assert_eq!(at(2 * k), u32::from_le_bytes(word), "{case}");
                let got = at(2 * k + 1);
                let back = f32::from(*want) / 255.0;
                if wide {
                    assert_eq!(got, back.to_bits(), "{case}");
                } else {
                    let got = vmlab_hv_agx::exec::f16_to_f32(got as u16);
                    assert!((got - back).abs() <= 1.0 / 4096.0, "{case}: {got}");
                }
            }
        }
    }
}

/// The other normalised formats, by the same code: four components of
/// each, every one the next element, and the word after them kept. A
/// signed one clamps to -1 and has no other value for it.
#[test]
fn a_normalised_stack_store_of_four_components_writes_four_elements() {
    let floats = [1.0f32, -1.0, 0.5, -2.0];
    for (format, name, want) in [
        (4, "u8norm", [0x0080_00ff, FILL, FILL]),
        (5, "s8norm", [0x8140_817f, FILL, FILL]),
        (6, "u16norm", [0x0000_ffff, 0x0000_8000, FILL]),
        (7, "s16norm", [0x8001_7fff, 0x8001_4000, FILL]),
    ] {
        let mut code = hex("b500010521800000"); // stack_adjust 16
        code.extend(ldimm(1, FILL));
        for word in 0..3 {
            code.extend(stack_op(false, 2, true, Ix::Imm(8 + 4 * word), 2, 1));
        }
        for (r, f) in floats.iter().enumerate() {
            code.extend(ldimm(4 + r as u8, f.to_bits()));
        }
        code.extend(stack_op(false, 8, true, Ix::Imm(8), format, 0xf));
        code.extend(ldimm(2, 0));
        code.extend(ldimm(3, 16));
        for word in 0..3 {
            code.extend(stack_op(true, 2, true, Ix::Imm(8 + 4 * word), 2, 1));
            code.extend(out(u32::from(word)));
        }
        // The fourth component alone, at its own offset.
        let size = if format < 6 { 1 } else { 2 };
        code.extend(stack_op(true, 2, true, Ix::Imm(8 + 3 * size), format, 1));
        code.extend(out(3));
        code.extend(hex("8800"));
        let memory = run(&code, 1);
        let got: [u32; 4] = std::array::from_fn(|i| memory.words[&(DEVICE + 4 * i as u64)]);
        assert_eq!(got[..3], want, "{name}");
        let last = if format % 2 == 0 { 0.0 } else { -1.0f32 };
        assert_eq!(f32::from_bits(got[3]), last, "{name}");
    }
}

/// The module `spirv` with `word` in each word of the stack of `halves`
/// halves before the first store, where the module leaves them undefined.
fn started_with(spirv: Vec<u32>, halves: u32, word: u32) -> Vec<u32> {
    let mut out = spirv[..5].to_vec();
    let bound = out[3];
    out[3] += 2;
    let (mut u32_type, mut length, mut array, mut pointer) = (0, 0, 0, 0);
    let mut found = 0;
    let mut i = 5;
    while i < spirv.len() {
        let ins = &spirv[i..i + (spirv[i] >> 16) as usize];
        i += ins.len();
        match (ins[0] as u16, &ins[1..]) {
            (op::TYPE_INT, [id, 32, 0]) => u32_type = *id,
            (op::CONSTANT, [t, id, value]) if *t == u32_type && *value == halves => length = *id,
            (op::TYPE_ARRAY, [id, t, n]) if *t == u32_type && *n == length => array = *id,
            (op::TYPE_POINTER, [id, num::SC_PRIVATE, t]) if *t == array => pointer = *id,
            (op::VARIABLE, [t, id, class]) if *t == pointer => {
                found += 1;
                out.extend([4 << 16 | u32::from(op::CONSTANT), u32_type, bound, word]);
                let len = 3 + halves;
                out.extend([
                    len << 16 | u32::from(op::CONSTANT_COMPOSITE),
                    array,
                    bound + 1,
                ]);
                out.extend((0..halves).map(|_| bound));
                out.extend([
                    5 << 16 | u32::from(op::VARIABLE),
                    *t,
                    *id,
                    *class,
                    bound + 1,
                ]);
                continue;
            }
            _ => {}
        }
        out.extend(ins);
    }
    assert_eq!(found, 1, "one stack");
    out
}

/// G2120: a stack that the program writes by the byte, or only in part, has
/// in the other bits what the host left there. No load of a written byte
/// takes any of them.
#[test]
fn a_load_of_the_stack_takes_no_bit_that_the_program_did_not_write() {
    // The formats i8, i16, i32 and u8norm of `agx_pack.c`.
    let (i8, i16, i32, u8norm) = (0, 1, 2, 4);
    let bytes = [0x11u32, 0x82, 0x33, 0xc4];
    for left in [0, 0xdead_beef, u32::MAX] {
        for format in [i8, u8norm] {
            let mut code = hex("b500010521800000"); // stack_adjust 16
            code.extend(ldimm(2, 0));
            code.extend(ldimm(3, 16));
            for (at, byte) in bytes.iter().enumerate() {
                let value = match format {
                    4 => (*byte as f32 / 255.0).to_bits(),
                    _ => *byte,
                };
                code.extend(ldimm(1, value));
                code.extend(stack_op(false, 2, true, Ix::Imm(4 + at as u16), format, 1));
            }
            // One half alone, the high one of its word.
            code.extend(ldimm(1, 0x1234_9876));
            code.extend(stack_op(false, 2, true, Ix::Imm(10), i16, 1));
            for (n, (at, format)) in [(4, i32), (4, i16), (6, i16), (8, i32), (10, i16)]
                .into_iter()
                .enumerate()
            {
                code.extend(stack_op(true, 2, true, Ix::Imm(at), format, 1));
                code.extend(out(n as u32));
            }
            code.extend(hex("8800"));
            let memory = run_module(&code, 1, |spirv| started_with(spirv, 32, left));
            let got: Vec<u32> = (0..5).map(|i| memory.words[&(DEVICE + 4 * i)]).collect();
            let half = 0x9876 << 16 | left & 0xffff;
            let want = [0xc433_8211, 0x8211, 0xc433, half, 0x9876];
            assert_eq!(got, want, "format {format}, {left:#x} before");
        }
    }
}
