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
            || (ZERO..ZERO + 8).contains(&a)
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

#[test]
fn a_kernel_that_spills_to_its_stack_fills_what_each_thread_spilled() {
    let (code, lines) = spilling_kernel();
    let program = from_parts(&code, None).unwrap();
    assert_eq!(program.main.len(), lines.len());
    for (i, want) in program.main.iter().zip(&lines) {
        let ours = i.disasm(i.offset);
        assert_eq!(ours[28..].trim(), *want);
    }
    let local = [8, 1, 1];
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
    for g in [THREADS, 1, 1] {
        push.extend([g, 0]);
    }
    push.extend([u32::MAX, u32::MAX, 0, 0, 0, 0, 0, 0]);
    let ran = exec::dispatch(
        &t.spirv,
        &Grid {
            groups: [THREADS / local[0], 1, 1],
            local,
            limit: None,
        },
        &[],
        &push,
        &mut memory,
    )
    .unwrap();
    assert_eq!(ran, u64::from(THREADS));
    for i in 0..PAGE / 4 {
        let want = if i < u64::from(THREADS) {
            4 * i as u32 + 7
        } else {
            UNWRITTEN
        };
        assert_eq!(memory.words[&(DEVICE + 4 * i)], want, "OUT[{i}]");
    }
}
