//! Tests of the kernel half (GZ14b): the special registers, the guard and
//! `store`, on instructions as Mesa's compiler wrote them for the kernels of
//! `tests/corpus/cs.jsonl`, and on edits of their bits. The corpus itself is
//! the harness of `tests/cs.rs`.

use std::collections::HashMap;

use super::*;
use crate::exec::{self, DeviceMemory, Grid};
use crate::program::from_parts;
use crate::spirv::num;
use crate::translate::{
    Bindings, DRAW_STATUS_BYTES, DRAW_STATUS_CARRY, DRAW_STATUS_COUNT, DRAW_STATUS_MOST, PAGE,
    PUSH_BYTES, RENDER_CHUNK_SHIFT, RENDER_REPORT_CHUNKS, TABLE_HEAD, TABLE_MARKS, TABLE_SECOND,
    TABLE_TOP, translate,
};

/// `mov $r0, thread_in_grid_x`.
const GRID_X: [u8; 4] = [0xf2, 0x01, 0x10, 0x04];
/// `ldimm r2, 0` and `ldimm r3, 16`: the base `0x10_0000_0000` in `dr2`.
const BASE_LO: [u8; 6] = [0x62, 0x09, 0x00, 0x00, 0x00, 0x00];
const BASE_HI: [u8; 6] = [0x62, 0x0d, 0x10, 0x00, 0x00, 0x00];
/// `store r1, dr2, r0.sx, i32, x, a`.
const STORE: [u8; 8] = [0x45, 0x09, 0x04, 0x04, 0x00, 0xc0, 0x12, 0x00];
const STOP: [u8; 2] = [0x88, 0x00];

const OUT: u64 = 0x10_0000_0000;
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE_PAGE: u64 = 0x5000_0000;

/// `mov $r1, <sr>`.
fn mfsr_r1(sr: u32) -> [u8; 4] {
    [0xf2, 0x05, (sr & 0x3f) as u8, (((sr >> 6) & 3) << 2) as u8]
}

/// r0 the thread's place on x, r1 a special register, then the store of r1
/// at `OUT + 4 * r0`.
fn kernel(sr: u32, store: [u8; 8], base_lo: [u8; 6]) -> Vec<u8> {
    let mut code = GRID_X.to_vec();
    code.extend(mfsr_r1(sr));
    code.extend(base_lo);
    code.extend(BASE_HI);
    code.extend(store);
    code.extend(STOP);
    code
}

/// One page of guest memory at `OUT`, mapped or not, and the writes made.
struct Memory {
    table: Vec<u64>,
    page: HashMap<u64, u32>,
    writes: usize,
}

impl Memory {
    fn new(mapped: bool) -> Memory {
        let mut table = vec![0u64; (TABLE_TOP + TABLE_SECOND) as usize];
        if mapped {
            table[(OUT >> 25) as usize & (TABLE_TOP as usize - 1)] = TABLE + 8 * TABLE_TOP;
            table[(TABLE_TOP + ((OUT >> 14) & (TABLE_SECOND - 1))) as usize] = DEVICE_PAGE;
        }
        let page = (0..PAGE / 4).map(|i| (DEVICE_PAGE + 4 * i, 0)).collect();
        Memory {
            table,
            page,
            writes: 0,
        }
    }
}

impl DeviceMemory for Memory {
    fn read(&self, a: u64) -> Option<u32> {
        if (TABLE..TABLE + 8 * self.table.len() as u64).contains(&a) {
            let e = self.table[((a - TABLE) / 8) as usize];
            return Some(if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (ZERO..ZERO + 16).contains(&a) {
            return Some(0);
        }
        self.page.get(&a).copied()
    }
    fn write(&mut self, a: u64, v: u32) -> bool {
        self.writes += 1;
        match self.page.get_mut(&a) {
            Some(w) => {
                *w = v;
                true
            }
            None => false,
        }
    }
}

fn bindings(local: [u32; 3]) -> Bindings {
    Bindings {
        local_size: local,
        ..Bindings::default()
    }
}

fn run(code: &[u8], local: [u32; 3], groups: [u32; 3], global: [u32; 3], memory: &mut Memory) {
    run_part(code, local, groups, global, [0; 3], memory);
}

/// [`run`] of the part of a launch whose first group is `base`
/// ([`PUSH_GROUP_BASE`](crate::translate::PUSH_GROUP_BASE), GZ28y).
fn run_part(
    code: &[u8],
    local: [u32; 3],
    groups: [u32; 3],
    global: [u32; 3],
    base: [u32; 3],
    memory: &mut Memory,
) {
    run_with(code, &bindings(local), groups, global, base, memory);
}

/// [`run_part`] with the bindings given.
fn run_with(
    code: &[u8],
    bindings: &Bindings,
    groups: [u32; 3],
    global: [u32; 3],
    base: [u32; 3],
    memory: &mut Memory,
) {
    let local = bindings.local_size;
    let program = from_parts(code, None).unwrap();
    let t = translate(&program, Stage::Kernel, bindings).unwrap();
    let mut push = vec![0u32; (crate::translate::KERNEL_PUSH_BYTES / 4) as usize];
    push[..4].copy_from_slice(&[TABLE as u32, 0, ZERO as u32, 0]);
    for (c, g) in global.into_iter().enumerate() {
        push[4 + 2 * c] = g;
    }
    for (c, b) in base.into_iter().enumerate() {
        push[(crate::translate::PUSH_GROUP_BASE / 4) as usize + 2 * c] = b;
    }
    let grid = Grid {
        groups,
        local: crate::translate::host_group(local),
        limit: None,
    };
    exec::dispatch(&t.spirv, &grid, &[], &push, memory).unwrap();
}

/// Stop G3121 (card #3731): a group deeper than 64 threads runs as one row on the
/// host, and each special register has the value of the guest's shape. Each thread
/// stores it at its index over all groups, in a launch whose first group is not
/// group 0 and whose last group is not full.
#[test]
fn a_group_deeper_than_the_hosts_runs_as_one_row() {
    use crate::translate::host_group;
    assert_eq!(host_group([8, 8, 64]), [8, 8, 64]);
    assert_eq!(host_group([1, 1, 320]), [320, 1, 1]);
    let local = [2u32, 3, 80];
    assert_eq!(host_group(local), [480, 1, 1]);
    // `mov r0, thread_index_in_threadgroup`, the place of the store.
    let code = |sr: u32| {
        let mut code = kernel(sr, STORE, BASE_LO);
        code[2..4].copy_from_slice(&[0x33, 0x00]);
        code
    };
    let (base, global) = ([1u32, 0, 2], [4u32, 3, 230]);
    for (axis, srs) in [[80, 0, 48, 4], [81, 1, 49, 5], [82, 2, 50, 6]]
        .into_iter()
        .enumerate()
    {
        for (kind, sr) in srs.into_iter().enumerate() {
            let mut m = Memory::new(true);
            run_part(&code(sr), local, [1; 3], global, base, &mut m);
            for index in 0..480u32 {
                let at = [index % 2, index / 2 % 3, index / 6];
                let grid = [0, 1, 2].map(|c| base[c] * local[c] + at[c]);
                let inside = (0..3).all(|c| grid[c] < global[c]);
                let want = [grid[axis], base[axis], at[axis], local[axis]][kind];
                let got = m.page[&(DEVICE_PAGE + 4 * u64::from(index))];
                let want = if inside { want } else { 0 };
                assert_eq!(got, want, "register {sr}, thread {index}");
            }
        }
    }
    // The groups of one dispatch, each at its place.
    let mut m = Memory::new(true);
    let mut by_place = kernel(82, STORE, BASE_LO);
    by_place[2..4].copy_from_slice(&[0x12, 0x04]);
    run(&by_place, [1, 1, 320], [1, 1, 3], [1, 1, 900], &mut m);
    for z in 0..960u32 {
        let want = if z < 900 { z } else { 0 };
        assert_eq!(m.page[&(DEVICE_PAGE + 4 * u64::from(z))], want, "{z}");
    }
}

#[test]
fn the_local_size_is_a_constant_of_the_module() {
    // threads_per_threadgroup_x, _y and _z (4 to 6), and the same of
    // dispatch_threads_per_threadgroup (8 to 10; G2550, card #3640).
    for (sr, want) in [(4, 8), (5, 2), (6, 1), (8, 8), (9, 2), (10, 1)] {
        let mut m = Memory::new(true);
        run(
            &kernel(sr, STORE, BASE_LO),
            [8, 2, 1],
            [2, 1, 1],
            [16, 1, 1],
            &mut m,
        );
        for x in 0..16 {
            assert_eq!(m.page[&(DEVICE_PAGE + 4 * x)], want, "sr {sr}, thread {x}");
        }
    }
}

#[test]
fn the_guard_stops_the_threads_past_the_global_size() {
    // threadgroup_in_grid_x: groups of 8, a global size of 13.
    let mut m = Memory::new(true);
    run(
        &kernel(0, STORE, BASE_LO),
        [8, 1, 1],
        [2, 1, 1],
        [13, 1, 1],
        &mut m,
    );
    assert_eq!(m.writes, 13);
    for x in 0..16u64 {
        let want = if x < 13 { (x / 8) as u32 } else { 0 };
        assert_eq!(m.page[&(DEVICE_PAGE + 4 * x)], want, "thread {x}");
    }
    // A global size of 0 on another axis runs no thread.
    let mut m = Memory::new(true);
    run(
        &kernel(0, STORE, BASE_LO),
        [8, 1, 1],
        [2, 1, 1],
        [16, 0, 1],
        &mut m,
    );
    assert_eq!(m.writes, 0);
}

/// GZ28y: a part of a launch dispatched from group 0 on the host, with its
/// first group in the push constants, reads its place in the launch:
/// `threadgroup_in_grid` and `thread_in_grid` count from that group, and
/// the guard of the global size holds at the launch's last group. Groups
/// of 4, the part's three groups from group 1,000, a global size of 4,010.
#[test]
fn a_part_of_a_launch_reads_its_place_from_its_first_group() {
    // threadgroup_in_grid_x (0) and thread_in_grid_x (80).
    for (sr, want) in [(0u32, (|x: u64| x / 4) as fn(u64) -> u64), (80, |x| x)] {
        let mut m = Memory::new(true);
        run_part(
            &kernel(sr, STORE, BASE_LO),
            [4, 1, 1],
            [3, 1, 1],
            [4010, 1, 1],
            [1000, 0, 0],
            &mut m,
        );
        assert_eq!(
            m.writes, 10,
            "sr {sr}: the guard stops threads 4010 and 4011"
        );
        for x in 3990..4012u64 {
            let want = if (4000..4010).contains(&x) {
                want(x) as u32
            } else {
                0
            };
            assert_eq!(m.page[&(DEVICE_PAGE + 4 * x)], want, "sr {sr}, thread {x}");
        }
    }
}

#[test]
fn a_store_where_nothing_maps_writes_nothing() {
    let mut m = Memory::new(false);
    run(
        &kernel(80, STORE, BASE_LO),
        [4, 1, 1],
        [1, 1, 1],
        [4, 1, 1],
        &mut m,
    );
    assert_eq!(m.writes, 0);
}

#[test]
fn a_store_to_an_address_that_is_not_a_multiple_of_four_writes_nothing() {
    // ldimm r2, 2: the base is OUT + 2.
    let mut lo = BASE_LO;
    lo[2] = 2;
    let mut m = Memory::new(true);
    run(
        &kernel(80, STORE, lo),
        [4, 1, 1],
        [1, 1, 1],
        [4, 1, 1],
        &mut m,
    );
    assert_eq!(m.writes, 0);
}

#[test]
fn the_registers_of_the_subgroup_count_the_threads_of_the_grid() {
    // GZ17 (GD13): groups of 64, two of them, a global size of 100, so the
    // last subgroup has four threads inside the global size.
    for sr in [52, 53, 56, 57, 58, 59] {
        let mut m = Memory::new(true);
        run(
            &kernel(sr, STORE, BASE_LO),
            [64, 1, 1],
            [2, 1, 1],
            [100, 1, 1],
            &mut m,
        );
        assert_eq!(m.writes, 100, "sr {sr}");
        for g in 0..128u32 {
            let x = g % 64;
            let active_in_subgroup = (100u32.saturating_sub(g & !31)).min(32);
            let want = match sr {
                52 => x % 32,
                53 => x / 32,
                56 => x % 4,
                57 => 4,
                58 => x % 32,
                _ => active_in_subgroup,
            };
            let want = if g < 100 { want } else { 0 };
            assert_eq!(
                m.page[&(DEVICE_PAGE + 4 * u64::from(g))],
                want,
                "sr {sr}, thread {g}"
            );
        }
    }
    // core_index has no meaning on the host.
    let program = from_parts(&kernel(20, STORE, BASE_LO), None).unwrap();
    let e = translate(&program, Stage::Kernel, &bindings([8, 1, 1])).unwrap_err();
    assert!(e.why.contains("core_index"), "{e}");
}

/// G2561 (card #3640): the index of each thread of a tile, as our own tile
/// functions had it on an M1. The kernel stores its place on one axis at its
/// index.
#[test]
fn the_threads_of_a_tile_count_in_quads_and_strips() {
    // The first index over 32 of each 8 by 4 threads, in rows, from the M1.
    let rows: [(u32, u32, &[u32]); 3] = [
        (
            32,
            32,
            &[
                0, 1, 16, 17, 2, 3, 18, 19, 4, 5, 20, 21, 6, 7, 22, 23, 8, 9, 24, 25, 10, 11, 26,
                27, 12, 13, 28, 29, 14, 15, 30, 31,
            ],
        ),
        (
            32,
            16,
            &[0, 1, 8, 9, 2, 3, 10, 11, 4, 5, 12, 13, 6, 7, 14, 15],
        ),
        (16, 16, &[0, 1, 2, 3, 4, 5, 6, 7]),
    ];
    for (w, h, groups) in rows {
        // `mov r0, thread_index_in_threadgroup`, the place of the store.
        let mut code = [kernel(80, STORE, BASE_LO), kernel(81, STORE, BASE_LO)];
        let mut b = bindings([w, h, 1]);
        b.tile_threads = true;
        let mut at = [Memory::new(true), Memory::new(true)];
        for (code, m) in code.iter_mut().zip(&mut at) {
            code[2..4].copy_from_slice(&[0x33, 0x00]);
            run_with(code, &b, [1; 3], [w, h, 1], [0; 3], m);
        }
        for y in 0..h {
            for x in 0..w {
                // The lane in the 8 by 4: a quad has its threads in rows of two.
                let quad = (x % 8) / 2 + (y % 4) / 2 * 4;
                let lane = quad * 4 + x % 2 + y % 2 * 2;
                let index = groups[(y / 4 * (w / 8) + x / 8) as usize] * 32 + lane;
                let word = DEVICE_PAGE + 4 * u64::from(index);
                let got = [at[0].page[&word], at[1].page[&word]];
                assert_eq!(got, [x, y], "index {index} of {w} by {h}");
            }
        }
    }
    // A tile that has no whole strips is refused by name.
    let mut b = bindings([24, 32, 1]);
    b.tile_threads = true;
    let program = from_parts(&kernel(51, STORE, BASE_LO), None).unwrap();
    let e = translate(&program, Stage::Kernel, &b).unwrap_err();
    assert!(e.why.contains("strips"), "{e}");
}

/// G2561 (card #3640): the shuffles of a quad by a distance, which the mip
/// kernel of 13.5 has. The values are those of a Metal kernel of our own on an
/// M1: a thread with no lane at the distance keeps its own.
#[test]
fn a_quad_shuffle_by_a_distance_reads_the_lane_there_or_keeps_its_own() {
    for (op, name, sign) in [(0xc0u8, "down", 1i64), (0x80, "up", -1)] {
        for by in 1..4u8 {
            // `shuffle r1, r1, by, quad, op`: the operation in bits 38 and 39.
            let shuffle = [0xef, 0x05, 0x42, 0x02 | by << 4, op, 0x00];
            let text = crate::isa::decode_one(&shuffle, 0).unwrap().disasm(0);
            let want = format!("shuffle  $r1, r1, {by}, quad, {name}");
            assert!(text.contains(&want), "{text}, not {want}");
            let mut code = kernel(80, STORE, BASE_LO);
            // After the two reads of special registers.
            code.splice(8..8, shuffle);
            let mut m = Memory::new(true);
            run(&code, [8, 1, 1], [1, 1, 1], [8, 1, 1], &mut m);
            for i in 0..8i64 {
                let lane = i % 4 + sign * i64::from(by);
                let from = if (0..4).contains(&lane) {
                    i / 4 * 4 + lane
                } else {
                    i
                };
                let got = m.page[&(DEVICE_PAGE + 4 * i as u64)];
                assert_eq!(i64::from(got), from, "{name} by {by}, thread {i}");
            }
        }
    }
}

/// The store with its format field "7:9 48" set: i8 is 0, i16 is 1 and
/// i32 is 2 (bit 8).
fn store_of(size: u64) -> [u8; 8] {
    let mut store = STORE;
    store[1] &= !1;
    if size == 2 {
        store[0] |= 0x80;
    }
    store
}

#[test]
fn a_store_of_eight_or_sixteen_bits_writes_its_bytes_and_keeps_the_rest() {
    // Thread x writes x at OUT + size * x, its neighbours in the same word
    // at the same time, over a page whose bytes are all set.
    for size in [1u64, 2] {
        let mut m = Memory::new(true);
        for w in m.page.values_mut() {
            *w = 0xffff_ffff;
        }
        run(
            &kernel(80, store_of(size), BASE_LO),
            [8, 1, 1],
            [2, 1, 1],
            [13, 1, 1],
            &mut m,
        );
        let mut bytes = [0xffu8; 64];
        for x in 0..13u64 {
            for b in 0..size {
                bytes[(size * x + b) as usize] = (x >> (8 * b)) as u8;
            }
        }
        for (k, c) in bytes.chunks(4).enumerate() {
            let want = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            assert_eq!(
                m.page[&(DEVICE_PAGE + 4 * k as u64)],
                want,
                "size {size}, word {k}"
            );
        }
    }
}

/// Card #3215: with [`Bindings::mark_writes`] each kind of store by address
/// sets the bit of the page that it writes and of no other, and none for a
/// page that does not map. Four threads store one behind the other from a
/// place at the end of a page, whose second level is the second of the table.
#[test]
fn each_store_by_address_marks_the_page_that_it_writes() {
    /// `atomic _, r0, dr2, r1.sx, add, coherent1, a`.
    const ATOMIC: [u8; 8] = [0x15, 0x00, 0x24, 0x84, 0x00, 0x50, 0x00, 0x00];
    const MARKS: u64 = 0x3000_0000;
    const NEXT_PAGE: u64 = 0x6000_0000;
    let second = TABLE_TOP + TABLE_HEAD + TABLE_SECOND;
    let word = MARKS + TABLE_SECOND / 8;
    // Of `r0_r1_r2_r3`, 16 bytes a thread, which cross into the next page
    // where the first thread is 24 bytes before it.
    let mut four = access(true, 4, 0b1111, 0, 4, Index::Register(0));
    four[5] |= 2 << 2; // lsl 2
    for (what, store, size) in [
        ("32 bits", STORE, 4),
        ("16 bits", store_of(2), 2),
        ("8 bits", store_of(1), 1),
        ("an atomic", ATOMIC, 4),
        ("four words", four, 16),
        ("four words, one access across the pages", four, 12),
    ] {
        for (first, next_maps, want) in [
            (0, true, 0b01),
            (PAGE - 2 * size, true, 0b11),
            (PAGE - 2 * size, false, 0b01),
            (PAGE, true, 0b10),
        ] {
            let mut table = vec![0u64; (second + TABLE_SECOND) as usize];
            table[TABLE_MARKS as usize] = MARKS;
            table[(OUT >> 25) as usize & (TABLE_TOP as usize - 1)] = TABLE + 8 * second;
            table[second as usize] = DEVICE_PAGE;
            table[second as usize + 1] = if next_maps { NEXT_PAGE } else { 0 };
            let words = |at: u64, bytes: u64| (0..bytes / 4).map(move |i| (at + 4 * i, 0));
            let mut m = Memory {
                table,
                page: words(DEVICE_PAGE, PAGE)
                    .chain(words(NEXT_PAGE, PAGE))
                    .chain(words(MARKS, TABLE_SECOND / 4))
                    .collect(),
                writes: 0,
            };
            let mut base = BASE_LO;
            base[2..].copy_from_slice(&(first as u32).to_le_bytes());
            let mut bindings = bindings([4, 1, 1]);
            bindings.mark_writes = true;
            let code = kernel(80, store, base);
            run_with(&code, &bindings, [1; 3], [4, 1, 1], [0; 3], &mut m);
            for (at, _) in words(MARKS, TABLE_SECOND / 4) {
                let want = if at == word { want } else { 0 };
                assert_eq!(m.page[&at], want, "{what} from {first:#x}, word {at:#x}");
            }
        }
    }
}

/// The index of an [`access`].
#[derive(Clone, Copy)]
enum Index {
    Zero,
    /// A 32-bit register, sign-extended.
    Register(u8),
}

/// A `load` or `store` of the elements of `mask`, of `size` bytes, with the
/// registers from half `value` and the 64-bit base at half `base`.
fn access(store: bool, size: u64, mask: u8, value: u8, base: u8, index: Index) -> [u8; 8] {
    let mut bytes = if size == 4 { STORE } else { store_of(size) };
    if !store {
        bytes[0] &= !0x40;
    }
    bytes[1] = (bytes[1] & 0x03) | (value << 2);
    bytes[2] = base & 0x0f;
    bytes[4] = (base >> 4) << 4;
    match index {
        Index::Zero => bytes[3] |= 1,
        Index::Register(r) => bytes[2] |= (2 * r) << 4,
    }
    bytes[6] = (bytes[6] & 0x0d) | (u8::from(size == 4) << 1) | (mask << 4);
    let ins = crate::isa::decode_one(&bytes, 0).unwrap();
    let (values, address) = if store {
        (ins.srcs[0], ins.srcs[1])
    } else {
        (ins.dests[0], ins.srcs[0])
    };
    assert_eq!(values.value, i64::from(value), "{}", ins.disasm(0));
    assert_eq!(address.value, i64::from(base), "{}", ins.disasm(0));
    assert_eq!(u32::from(values.count), mask.count_ones());
    bytes
}

/// The GPU addresses of two pages that a copy reads and of two that it
/// writes, one behind the other, and their places on the device, which are
/// not.
const COPY_FROM: u64 = OUT;
const COPY_TO: u64 = OUT + 2 * PAGE;
const COPY_PAGES: [u64; 4] = [0x5000_0000, 0x7000_0000, 0x6000_0000, 0x4000_0000];

/// What byte `at` of the four pages holds before the copy.
fn copy_byte(at: u64) -> u8 {
    (at * 7 + at / 251 + 1) as u8
}

/// The memory of a copy, of its four pages the ones in `mapped`, and the
/// words of the address table that were read.
struct CopyMemory {
    memory: Memory,
    looked_up: std::cell::Cell<usize>,
}

impl CopyMemory {
    fn new(mapped: [bool; 4]) -> CopyMemory {
        let mut memory = Memory::new(true);
        memory.page.clear();
        for (n, device) in COPY_PAGES.into_iter().enumerate() {
            let entry = TABLE_TOP + ((OUT >> 14) & (TABLE_SECOND - 1)) + n as u64;
            memory.table[entry as usize] = if mapped[n] { device } else { 0 };
            if mapped[n] {
                memory.page.extend((0..PAGE / 4).map(|w| {
                    let at = n as u64 * PAGE + 4 * w;
                    let bytes = std::array::from_fn(|b| copy_byte(at + b as u64));
                    (device + 4 * w, u32::from_le_bytes(bytes))
                }));
            }
        }
        CopyMemory {
            memory,
            looked_up: Default::default(),
        }
    }

    /// The bytes of the pages that map, by their place in the four.
    fn bytes(&self) -> Vec<Option<u8>> {
        let words = (0..4 * PAGE / 4).map(|w| {
            let device = COPY_PAGES[(4 * w / PAGE) as usize] + 4 * w % PAGE;
            self.memory.page.get(&device).copied()
        });
        words
            .flat_map(|w| match w {
                Some(w) => w.to_le_bytes().map(Some),
                None => [None; 4],
            })
            .collect()
    }
}

impl DeviceMemory for CopyMemory {
    fn read(&self, a: u64) -> Option<u32> {
        if (TABLE..TABLE + 8 * self.memory.table.len() as u64).contains(&a) {
            self.looked_up.set(self.looked_up.get() + 1);
        }
        self.memory.read(a)
    }
    fn write(&mut self, a: u64, v: u32) -> bool {
        self.memory.write(a, v)
    }
}

/// Run `code` in one thread, which reads the bases in `r2_r3` and `r8_r9`.
fn run_copy(code: &[u8], from: u64, to: u64, memory: &mut CopyMemory) {
    let parts = [
        &ldimm(2, from as u32)[..],
        &ldimm(3, (from >> 32) as u32),
        &ldimm(8, to as u32),
        &ldimm(9, (to >> 32) as u32),
        code,
        &STOP,
    ];
    let program = from_parts(&parts.concat(), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings([1; 3])).unwrap();
    let mut push = vec![0u32; (crate::translate::KERNEL_PUSH_BYTES / 4) as usize];
    push[..4].copy_from_slice(&[TABLE as u32, 0, ZERO as u32, 0]);
    push[4..10].copy_from_slice(&[1, 0, 1, 0, 1, 0]);
    push[10..12].copy_from_slice(&[u32::MAX; 2]);
    let grid = Grid {
        groups: [1; 3],
        local: [1; 3],
        limit: None,
    };
    exec::dispatch(&t.spirv, &grid, &[], &push, memory).unwrap();
}

/// The four pages after elements `mask` of `size` bytes were copied from
/// place `from` to place `to`: a byte of a page that does not map reads 0,
/// and an element is written only where its page maps and its address is a
/// multiple of its size.
fn copied(bytes: &mut [Option<u8>], from: u64, to: u64, size: u64, mask: u8) {
    let elements: Vec<_> = (0..4)
        .filter(|c| mask & (1 << c) != 0)
        .map(|c| (c * size, (0..size).map(move |b| from + c * size + b)))
        .map(|(at, places)| {
            let v: Vec<u8> = places.map(|p| bytes[p as usize].unwrap_or(0)).collect();
            (to + at, v)
        })
        .collect();
    for (at, v) in elements {
        if at.is_multiple_of(size) && bytes[at as usize].is_some() {
            for (b, v) in v.into_iter().enumerate() {
                bytes[at as usize + b] = Some(v);
            }
        }
    }
}

/// Card #3221 (G1302): the components of a load or a store go through one
/// look-up of the address where they lie in one page, and each through its
/// own page where they do not. Every place around the end of a page, for the
/// load and for the store, with both pages mapped or one of them.
#[test]
fn an_access_across_the_end_of_a_page_reads_and_writes_both_pages() {
    let middle = PAGE / 2;
    for size in [1u64, 2, 4] {
        for mask in [0b0001u8, 0b0011, 0b0111, 0b1111, 0b0101] {
            let code = [
                access(false, size, mask, 8, 4, Index::Zero),
                access(true, size, mask, 8, 16, Index::Zero),
            ]
            .concat();
            for place in PAGE - 17..=PAGE + 1 {
                for (from, to) in [(place, middle), (middle, place)] {
                    for maps in [[true, true], [true, false], [false, true]] {
                        let mapped = [maps[0], maps[1], maps[0], maps[1]];
                        let mut m = CopyMemory::new(mapped);
                        let mut want = m.bytes();
                        copied(&mut want, from, 2 * PAGE + to, size, mask);
                        run_copy(&code, COPY_FROM + from, COPY_TO + to, &mut m);
                        assert!(
                            m.bytes() == want,
                            "size {size}, mask {mask:#b}, from {from:#x} to {to:#x}, mapped {maps:?}"
                        );
                    }
                }
            }
        }
    }
}

/// The same in a loop, where an access keeps the page that it found last:
/// 100 elements of 16 bytes, over the end of the page of both sides, at
/// places that are a multiple of 16, of 4 only, and of 2 only.
#[test]
fn a_loop_that_copies_across_the_end_of_a_page_copies_every_element() {
    let mut load = access(false, 4, 0b1111, 8, 4, Index::Register(1));
    let mut store = access(true, 4, 0b1111, 8, 16, Index::Register(1));
    for a in [&mut load, &mut store] {
        a[5] |= 2 << 2; // lsl 2
    }
    let mut back = LOOP_101[10].to_vec();
    let body = LOOP_101[1].len() + LOOP_101[2].len() + load.len() + store.len();
    back[2..].copy_from_slice(&(-(body as i32)).to_le_bytes());
    let code = [
        LOOP_101[0],
        LOOP_101[1],
        LOOP_101[2],
        &load,
        &store,
        &back,
        LOOP_101[11],
    ]
    .concat();
    for (from, to) in [(0, 0), (4, 8), (12, 0), (0, 4), (2, 0), (0, 2)] {
        let (from, to) = (PAGE - 800 + from, PAGE - 800 + to);
        for second in [true, false] {
            let mut m = CopyMemory::new([true, second, true, true]);
            let mut want = m.bytes();
            for pass in 1..=100 {
                let (from, to) = (from + 16 * pass, 2 * PAGE + to + 16 * pass);
                copied(&mut want, from, to, 4, 0b1111);
            }
            run_copy(&code, COPY_FROM + from, COPY_TO + to, &mut m);
            assert!(m.bytes() == want, "from {from:#x} to {to:#x}, {second}");
        }
    }
}

#[test]
fn the_components_of_an_access_in_one_page_share_a_look_up() {
    let words = |mask: u8, from: u64| {
        let code = access(false, 4, mask, 8, 4, Index::Zero);
        let mut m = CopyMemory::new([true; 4]);
        run_copy(&code, COPY_FROM + from, COPY_TO, &mut m);
        m.looked_up.get()
    };
    // An entry of each of the two levels, of two words.
    assert_eq!(words(0b0001, 0), 4);
    assert_eq!(words(0b1111, 0), 4);
    assert_eq!(words(0b1111, PAGE - 16), 4);
    // Across the end of the page: a look-up for each of the two pages.
    assert_eq!(words(0b1111, PAGE - 8), 8);
}

#[test]
fn a_store_of_sixteen_bits_at_an_odd_address_writes_nothing() {
    // ldimm r2, 1: the base is OUT + 1.
    let mut lo = BASE_LO;
    lo[2] = 1;
    let mut m = Memory::new(true);
    run(
        &kernel(80, store_of(2), lo),
        [4, 1, 1],
        [1, 1, 1],
        [4, 1, 1],
        &mut m,
    );
    assert_eq!(m.writes, 0);
}

#[test]
fn a_converting_store_is_refused_by_name() {
    // The format field 3 is f16.
    let mut store = STORE;
    store[0] |= 0x80;
    let program = from_parts(&kernel(80, store, BASE_LO), None).unwrap();
    let e = translate(&program, Stage::Kernel, &bindings([8, 1, 1])).unwrap_err();
    assert_eq!(e.op, "store");
    assert!(e.why.contains("converts"), "{e}");
}

/// `ldimm r<n>, <bits>`.
fn ldimm(n: u8, bits: u32) -> [u8; 6] {
    let b = bits.to_le_bytes();
    [0x62, 1 | (4 * n), b[0], b[1], b[2], b[3]]
}

/// GZ28r: a store of `r4_r5_r6` as one element of a packed float format
/// (12 `rg11b10f`, 13 `rgb9e5`, in the format field "7:9 48"), mask `xyz`,
/// at `OUT + 4 * r0`.
fn store_packed(format: u32) -> [u8; 8] {
    let mut store = STORE;
    // The registers r4 (half 8) in bits 10:15, the mask xyz in 52:55.
    store[1] = (store[1] & 0x03) | (8 << 2);
    store[6] = (store[6] & 0x0f) | (7 << 4);
    for (k, bit) in [7usize, 8, 9, 48].into_iter().enumerate() {
        let (byte, mask) = (bit / 8, 1u8 << (bit % 8));
        if format & (1 << k) != 0 {
            store[byte] |= mask;
        } else {
            store[byte] &= !mask;
        }
    }
    store
}

#[test]
fn a_store_of_a_packed_float_format_converts_three_components_into_one_word() {
    // Each thread stores the same three floats; thread x at OUT + 4 * x.
    let floats = [1.0f32, 0.5, 2.0];
    let model = |name: &str| {
        crate::translate::TexelFormat::isa_packed(name)
            .unwrap()
            .encode([
                floats[0].to_bits(),
                floats[1].to_bits(),
                floats[2].to_bits(),
                0,
            ])[0]
    };
    for (format, name, want) in [
        (12u32, "rg11b10f", 0x3c0 | 0x380 << 11 | 0x200 << 22),
        (13, "rgb9e5", 128 | 64 << 9 | 256 << 18 | 17 << 27),
    ] {
        assert_eq!(model(name), want, "{name}, the model");
        let store = store_packed(format);
        let ins = crate::isa::decode_one(&store, 0).unwrap();
        assert!(
            ins.disasm(0).contains(" store ") && ins.disasm(0).contains(&format!("{name}, xyz")),
            "{}",
            ins.disasm(0)
        );
        let mut code = GRID_X.to_vec();
        for (r, f) in floats.iter().enumerate() {
            code.extend(ldimm(4 + r as u8, f.to_bits()));
        }
        code.extend(BASE_LO);
        code.extend(BASE_HI);
        code.extend(store);
        code.extend(STOP);
        let mut m = Memory::new(true);
        run(&code, [4, 1, 1], [1, 1, 1], [3, 1, 1], &mut m);
        for x in 0..4u64 {
            let want = if x < 3 { want } else { 0 };
            assert_eq!(m.page[&(DEVICE_PAGE + 4 * x)], want, "{name}, thread {x}");
        }
    }
}

/// GZ31e: the module's encode of `rg11b10f` is the model's on the values
/// where a conversion through half floats would differ: a NaN of a
/// payload, a denormal of the format, a tie, a value past the largest and
/// below the least denormal, a negative value and an infinity.
#[test]
fn a_store_of_rg11b10f_is_exact_on_nans_denormals_and_ties() {
    let sets: [[f32; 3]; 4] = [
        [
            f32::from_bits(0x7fa0_0000),
            2f32.powi(-20),
            f32::from_bits(0x7f88_0000),
        ],
        [1.0 + 1.0 / 128.0, 1.5 * 2f32.powi(-20), 1.0e6],
        [2f32.powi(-22), -2.0, f32::INFINITY],
        [65024.0, 0.75 * 2f32.powi(-14), f32::from_bits(1)],
    ];
    let format = crate::translate::TexelFormat::isa_packed("rg11b10f").unwrap();
    let wants = [
        0x7d0 | 1 << 11 | (0x3e0 | 2) << 22,
        0x3c0 | 2 << 11 | 0x3df << 22,
        0x3e0 << 22,
        0x7bf | 0x30 << 11,
    ];
    for (floats, want) in sets.iter().zip(wants) {
        let model = format.encode([
            floats[0].to_bits(),
            floats[1].to_bits(),
            floats[2].to_bits(),
            0,
        ])[0];
        assert_eq!(model, want, "{floats:?}: the model");
        let mut code = GRID_X.to_vec();
        for (r, f) in floats.iter().enumerate() {
            code.extend(ldimm(4 + r as u8, f.to_bits()));
        }
        code.extend(BASE_LO);
        code.extend(BASE_HI);
        code.extend(store_packed(12));
        code.extend(STOP);
        let mut m = Memory::new(true);
        run(&code, [4, 1, 1], [1, 1, 1], [3, 1, 1], &mut m);
        assert_eq!(m.page[&DEVICE_PAGE], want, "{floats:?}: the module");
    }
}

/// GZ31c: a store of `r4_r5_r6_r7` as one element of `rgb10a2` (format 8,
/// bit 48 of the field "7:9 48"), mask `xyzw`, at `OUT + 4 * r0`: R, G and
/// B unorm of 10 bits and A of 2, R in the low bits, each clamped to 0 to 1
/// and rounded to the nearest even.
#[test]
fn a_store_of_rgb10a2_converts_four_components_into_one_word() {
    let floats = [1.5f32, 0.25, -1.0, 0.4];
    // 1.5 clamps to 1023, 0.25 is 255.75 and 256, -1 clamps to 0, and 0.4
    // of the 2-bit alpha is 1.2 and 1.
    let want = 1023 | 256 << 10 | 1 << 30;
    let f = crate::translate::TexelFormat::isa_packed("rgb10a2").unwrap();
    f.check().unwrap();
    assert_eq!(f.encode(floats.map(f32::to_bits))[0], want, "the model");
    let mut store = store_packed(8);
    store[6] = (store[6] & 0x0f) | (0xf << 4);
    let ins = crate::isa::decode_one(&store, 0).unwrap();
    assert!(
        ins.disasm(0).contains(" store ") && ins.disasm(0).contains("rgb10a2, xyzw"),
        "{}",
        ins.disasm(0)
    );
    let mut code = GRID_X.to_vec();
    for (r, f) in floats.iter().enumerate() {
        code.extend(ldimm(4 + r as u8, f.to_bits()));
    }
    code.extend(BASE_LO);
    code.extend(BASE_HI);
    code.extend(store);
    code.extend(STOP);
    let mut m = Memory::new(true);
    run(&code, [4, 1, 1], [1, 1, 1], [3, 1, 1], &mut m);
    for x in 0..4u64 {
        let want = if x < 3 { want } else { 0 };
        assert_eq!(m.page[&(DEVICE_PAGE + 4 * x)], want, "thread {x}");
    }
}

/// A store of a program of the compute stage that is not a kernel is
/// refused; a fragment shader's stores, as a draw's (GZ26b2d), and a
/// kernel's are not.
#[test]
fn a_store_outside_a_kernel_a_vertex_or_a_fragment_shader_is_refused() {
    let mut code = BASE_LO.to_vec();
    code.extend(BASE_HI);
    code.extend(STORE);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let e = translate(&program, Stage::Compute, &bindings([8, 1, 1])).unwrap_err();
    assert_eq!(e.op, "store");
    assert!(
        e.why
            .contains("outside a kernel, a vertex or a fragment shader"),
        "{e}"
    );
    let t = translate(&program, Stage::Fragment, &bindings([8, 1, 1])).unwrap();
    assert!(
        t.interface.stores,
        "a fragment shader's stores are a draw's"
    );
    let t = translate(&program, Stage::Kernel, &bindings([8, 1, 1])).unwrap();
    assert!(!t.interface.stores, "a kernel's stores are not a draw's");
}

#[test]
fn a_vertex_shader_stores_through_the_address_table_of_its_draw() {
    // GZ18b: csel r0, u2, r5, 0, r5, ult (the vertex number, clamped to
    // u2), ldimm r1, 0x1234, the base OUT in dr2, and the store of r1 at
    // OUT + 4 * r0, as the rasterization shader of Mesa's geometry shader
    // writes its transform feedback.
    let mut code = vec![0x12, 0x01, 0x84, 0xa1, 0x24, 0x00, 0xa1, 0x24];
    code.extend([0x62, 0x05, 0x34, 0x12, 0x00, 0x00]);
    code.extend(BASE_LO);
    code.extend(BASE_HI);
    code.extend(STORE);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Vertex, &Bindings::default()).unwrap();
    assert!(t.interface.stores);
    assert_eq!(t.interface.push_bytes, PUSH_BYTES);
    for (mapped, vertex) in [(true, 0u32), (true, 9), (false, 3)] {
        let memory = Memory::new(mapped);
        let read = |a: u64| memory.read(a);
        let writes = std::cell::RefCell::new(Vec::new());
        let store = |a: u64, v: u32| {
            writes.borrow_mut().push((a, v));
            true
        };
        let push = [TABLE as u32, 0, ZERO as u32, 0];
        let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
        let env = exec::Env {
            frag_coord: [0.0; 4],
            sample_id: 0,
            invocation: [0; 3],
            uniforms: &[0, 0, 15, 0],
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            vertex: [vertex, 0],
            push: &push,
            memory: &read,
            sample: &exec::no_samples,
        };
        exec::run_device(&t.spirv, &env, &store).unwrap();
        let want = if mapped {
            vec![(DEVICE_PAGE + 4 * u64::from(vertex), 0x1234)]
        } else {
            Vec::new()
        };
        assert_eq!(*writes.borrow(), want, "mapped {mapped}, vertex {vertex}");
    }
}

#[test]
fn a_kernel_is_a_compute_entry_of_its_local_size_with_the_global_size_pushed() {
    let program = from_parts(&kernel(80, STORE, BASE_LO), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings([7, 3, 2])).unwrap();
    assert_eq!(t.interface.push_bytes, KERNEL_PUSH_BYTES);
    // OpExecutionMode %main LocalSize 7 3 2.
    let w = &t.spirv;
    let found = (5..w.len().saturating_sub(5)).any(|i| {
        w[i] == (6 << 16 | u32::from(op::EXECUTION_MODE))
            && w[i + 2] == num::MODE_LOCAL_SIZE
            && w[i + 3..i + 6] == [7, 3, 2]
    });
    assert!(found, "no LocalSize 7 3 2");
}

#[test]
fn the_executor_stores_only_inside_a_dispatch_and_bounds_a_grid() {
    let program = from_parts(&kernel(80, STORE, BASE_LO), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings([4, 1, 1])).unwrap();
    let m = Memory::new(true);
    let read = |a: u64| m.read(a);
    let push = [TABLE as u32, 0, ZERO as u32, 0, 4, 0, 1, 0, 1, 0];
    let env = exec::Env {
        frag_coord: [0.0; 4],
        sample_id: 0,
        invocation: [1, 0, 0],
        uniforms: &[],
        fetch: &|_, _, _, _| [0; 4],
        read: &|_, _, _, _| [0; 4],
        inputs: &exec::no_inputs,
        sample: &exec::no_samples,
        vertex: [0; 2],
        push: &push,
        memory: &read,
    };
    let e = exec::run(&t.spirv, &env).unwrap_err();
    assert!(e.0.contains("outside a dispatch"), "{e}");

    let mut m = Memory::new(true);
    let grid = Grid {
        groups: [65, 1, 1],
        local: [1024, 1, 1],
        limit: None,
    };
    let e = exec::dispatch(&t.spirv, &grid, &[], &push, &mut m).unwrap_err();
    assert!(e.0.contains("invocations"), "{e}");
    assert_eq!(m.writes, 0);
}

/// The loop of dEQP's `for_constant_iterations.101_iterations_fragment`
/// as Mesa's compiler wrote it, from `ldimm r1, 0` to its `pop_exec`: `r1`
/// counts 101 passes (`iadd r1, r1.sx, 1`, `while r1, 101, 1, slt`), and
/// the body swaps halves of `r2` to `r5`.
const LOOP_101: [&[u8]; 12] = [
    &[0x62, 0x05, 0x00, 0x00, 0x00, 0x00],
    &[0x0e, 0x05, 0x42, 0x16, 0x00, 0x00, 0x00, 0x00],
    &[0x52, 0xac, 0x42, 0x52, 0x02, 0x01],
    &[0xfe, 0x08, 0x44, 0x88, 0x48, 0x00],
    &[0xfe, 0x10, 0x84, 0x88, 0x44, 0x00],
    &[0x7e, 0x08, 0x44, 0x88, 0x48, 0x00],
    &[0x2e, 0x11, 0x48, 0x86, 0x24, 0x10, 0x00, 0x00],
    &[0xfe, 0x12, 0x49, 0xa8, 0x48, 0x00],
    &[0xfe, 0x14, 0x89, 0xa8, 0x44, 0x00],
    &[0x7e, 0x12, 0x49, 0xa8, 0x44, 0x00],
    &[0x00, 0xc0, 0xc6, 0xff, 0xff, 0xff],
    &[0x52, 0x0e, 0x00, 0x00, 0x00, 0x00],
];
/// The steps of one pass through [`LOOP_101`]: `iadd`, `while` and the
/// seven instructions of the body, one each.
const LOOP_101_PASS: u64 = 9;
const DRAW_STATUS: u64 = 0x3000_0000;

fn loop_101() -> Vec<u8> {
    LOOP_101.concat()
}

/// A draw's push constants with the budget `budget` (#1889).
fn draw_push(budget: u64) -> Vec<u32> {
    let mut push = vec![TABLE as u32, 0, ZERO as u32, 0, 0, 0, 0, 0];
    push.extend([
        budget as u32,
        (budget >> 32) as u32,
        DRAW_STATUS as u32,
        (DRAW_STATUS >> 32) as u32,
    ]);
    assert_eq!(push.len() * 4, STEPS_PUSH_BYTES as usize);
    push
}

/// Run a draw's module once, and the words it stored, under no limit of
/// the render's steps.
fn run_draw(spirv: &[u32], push: &[u32]) -> Vec<(u64, u32)> {
    run_draw_on(
        spirv,
        push,
        &std::cell::RefCell::new(status_buffer(u32::MAX)),
    )
}

/// The words of a draw's status buffer (#1908): the status word, the
/// render's count of chunks, the host's limit of them and the carry of
/// the count (#1916), and the most chunks one thread reached (GD30 of
/// GZ32l), in a buffer of `DRAW_STATUS_BYTES`.
fn status_buffer(limit: u32) -> [u32; 8] {
    [0, 0, limit, 0, 0, 0, 0, 0]
}

/// Run a draw's module once on the status buffer `status`, as one
/// invocation of a render whose invocations share it, and the words it
/// stored outside the render's count (#1908).
fn run_draw_on(
    spirv: &[u32],
    push: &[u32],
    status: &std::cell::RefCell<[u32; 8]>,
) -> Vec<(u64, u32)> {
    let memory = Memory::new(true);
    let word = |a: u64| {
        (DRAW_STATUS..DRAW_STATUS + DRAW_STATUS_BYTES)
            .contains(&a)
            .then(|| ((a - DRAW_STATUS) / 4) as usize)
    };
    let read = |a: u64| match word(a) {
        Some(i) => Some(status.borrow()[i]),
        None => memory.read(a),
    };
    let writes = std::cell::RefCell::new(Vec::new());
    let store = |a: u64, v: u32| {
        if let Some(i) = word(a) {
            status.borrow_mut()[i] = v;
        }
        if a != DRAW_STATUS + DRAW_STATUS_COUNT
            && a != DRAW_STATUS + DRAW_STATUS_CARRY
            && a != DRAW_STATUS + DRAW_STATUS_MOST
        {
            writes.borrow_mut().push((a, v));
        }
        true
    };
    let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
    let env = exec::Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &[0, 0, 15, 0],
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0, 0],
        push,
        memory: &read,
        sample: &exec::no_samples,
    };
    exec::run_device(spirv, &env, &store).unwrap();
    writes.into_inner()
}

/// `spirv-val` on a module for Vulkan 1.2, where the tool is installed: a
/// draw's module that counts its steps declares the push block of
/// [`STEPS_PUSH_BYTES`] and stores the status word by device address.
fn spirv_valid(words: &[u32], name: &str) {
    if std::process::Command::new("spirv-val")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let path =
        std::env::temp_dir().join(format!("vmlab-agx-steps-{}-{name}.spv", std::process::id()));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&path, bytes).unwrap();
    let out = std::process::Command::new("spirv-val")
        .args(["--target-env", "vulkan1.2"])
        .arg(&path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(
        out.status.success(),
        "{name}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn draw_bindings() -> Bindings {
    Bindings {
        count_steps: true,
        ..Bindings::default()
    }
}

/// #1889: a vertex shader of a draw counts the steps of its loops as a
/// kernel's thread does (#1882). The loop of 101 passes, then the store of
/// its count at `OUT`: under a budget of every step it stores 101 and sets
/// no status; one step less and the thread leaves the loop at its last
/// pass, stores nothing and sets the status word; under no step it leaves
/// at the end of its first pass.
#[test]
fn a_vertex_shader_of_a_draw_stops_its_loop_at_its_budget_of_steps() {
    let mut code = loop_101();
    code.extend(BASE_LO);
    code.extend(BASE_HI);
    code.extend(STORE);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Vertex, &draw_bindings()).unwrap();
    assert!(t.interface.counts_steps);
    assert_eq!(t.interface.push_bytes, STEPS_PUSH_BYTES);
    spirv_valid(&t.spirv, "vertex");
    let all = 101 * LOOP_101_PASS;
    assert_eq!(
        run_draw(&t.spirv, &draw_push(all)),
        vec![(DEVICE_PAGE, 101)],
        "a budget of every step"
    );
    assert_eq!(
        run_draw(&t.spirv, &draw_push(u64::MAX)),
        vec![(DEVICE_PAGE, 101)],
        "no bound"
    );
    for budget in [all - 1, 0] {
        assert_eq!(
            run_draw(&t.spirv, &draw_push(budget)),
            vec![(DRAW_STATUS, 1)],
            "budget {budget}"
        );
    }
}

/// `words` with the register file (the first `Private` array of 256 16-bit
/// halves) starting with `r0l` at `half` and every other half at 0: an
/// initializer the translation does not give it, standing for what an
/// undefined `r0l` read on RADV (GZ32k). The other halves stay 0 because
/// the store of the test reads `r0h` as its index, which the program does
/// not write either.
fn with_r0l_at(words: &[u32], half: u16) -> Vec<u32> {
    let mut pointee = HashMap::new();
    let mut arrays = HashMap::new();
    let mut ints = HashMap::new();
    let mut constants = HashMap::new();
    let mut at = 5;
    let mut file = None;
    while at < words.len() {
        let count = (words[at] >> 16) as usize;
        let w = &words[at + 1..at + count];
        match words[at] as u16 {
            op::TYPE_INT => {
                ints.insert(w[0], w[1]);
            }
            op::TYPE_POINTER => {
                pointee.insert(w[0], w[2]);
            }
            op::TYPE_ARRAY => {
                arrays.insert(w[0], (w[1], w[2]));
            }
            op::CONSTANT => {
                constants.insert(w[1], w[2]);
            }
            op::VARIABLE if w[2] == num::SC_PRIVATE && count == 4 => {
                let array = pointee[&w[0]];
                if let Some(&(element, len)) = arrays.get(&array)
                    && constants.get(&len) == Some(&256)
                    && ints.get(&element) == Some(&16)
                {
                    file = Some((at, array, element));
                    break;
                }
            }
            _ => {}
        }
        at += count;
    }
    let (at, array, element) = file.expect("the register file");
    let mut out = words[..at].to_vec();
    let (value, zero, all) = (out[3], out[3] + 1, out[3] + 2);
    out[3] += 3;
    out.extend([
        (4 << 16) | u32::from(op::CONSTANT),
        element,
        value,
        u32::from(half),
    ]);
    out.extend([(4 << 16) | u32::from(op::CONSTANT), element, zero, 0]);
    out.push(((3 + 256) << 16) | u32::from(op::CONSTANT_COMPOSITE));
    out.extend([array, all, value]);
    out.extend([zero; 255]);
    out.push((5 << 16) | u32::from(op::VARIABLE));
    out.extend(&words[at + 1..at + 4]);
    out.push(all);
    out.extend(&words[at + 4..]);
    out
}

/// GZ32k (#2164, L5 of GZ32j): the loop of [`loop_101`] reads `r0l` at its
/// `while` before the program writes it, as the loops of the device tests
/// do. The register file is a `Private` array with no initializer, so on
/// RADV that read gave what the compiler left there, mostly not 0: the
/// `while` left the thread inactive, the loop ended at its first pass,
/// and, past 1, the loop's closing `pop_exec` left it inactive too: the
/// thread stored nothing and set no status word. The translation sets
/// `r0l` to 0 where the flag starts set, so with `r0l` starting at any
/// value the loop runs whole and stores its count, and a budget still
/// stops it by name.
#[test]
fn a_loop_runs_whole_whatever_r0l_starts_at() {
    let mut code = loop_101();
    code.extend(BASE_LO);
    code.extend(BASE_HI);
    code.extend(STORE);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Vertex, &draw_bindings()).unwrap();
    let all = 101 * LOOP_101_PASS;
    for half in [1u16, 0x0101, 0x8000, 0xffff] {
        let spirv = with_r0l_at(&t.spirv, half);
        spirv_valid(&spirv, &format!("r0l-{half:x}"));
        assert_eq!(
            run_draw(&spirv, &draw_push(u64::MAX)),
            vec![(DEVICE_PAGE, 101)],
            "r0l at {half:#x}"
        );
        assert_eq!(
            run_draw(&spirv, &draw_push(all - 1)),
            vec![(DRAW_STATUS, 1)],
            "r0l at {half:#x}, a step short"
        );
    }
}

/// #1889: so does a fragment shader of a draw, whose loop stops at its
/// budget and sets the status word, and which sets nothing within it.
#[test]
fn a_fragment_shader_of_a_draw_stops_its_loop_at_its_budget_of_steps() {
    let mut code = loop_101();
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Fragment, &draw_bindings()).unwrap();
    assert!(t.interface.counts_steps);
    assert_eq!(t.interface.push_bytes, STEPS_PUSH_BYTES);
    spirv_valid(&t.spirv, "fragment");
    let all = 101 * LOOP_101_PASS;
    assert_eq!(run_draw(&t.spirv, &draw_push(all)), Vec::new());
    assert_eq!(
        run_draw(&t.spirv, &draw_push(all - 1)),
        vec![(DRAW_STATUS, 1)]
    );
}

/// The chunks that a thread of `steps` steps has reported, which adds few in a
/// pass ([`RENDER_REPORT_CHUNKS`]).
fn reported(steps: u64) -> u32 {
    match (steps >> RENDER_CHUNK_SHIFT) as u32 {
        0 => 0,
        n if n < RENDER_REPORT_CHUNKS => 1 << n.ilog2(),
        n => n / RENDER_REPORT_CHUNKS * RENDER_REPORT_CHUNKS,
    }
}

/// #1908: overdraw. Each primitive that covers a pixel runs the fragment
/// shader there again, so the render runs more invocations than the share
/// of its budget was sized for, and each of them may take its whole share.
/// The render's count of steps bounds them all: every invocation of the
/// loop of 101 passes (909 steps, three chunks of 256, of which it reports
/// two) adds its chunks to the one count, and under a limit of ten chunks the
/// first five invocations run whole while the sixth, which reaches eleven,
/// stops and sets the status word, as does every one after it, whatever the
/// budget of a thread.
#[test]
fn overdraw_of_a_looping_fragment_shader_stops_at_the_steps_of_the_render() {
    let mut code = loop_101();
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Fragment, &draw_bindings()).unwrap();
    spirv_valid(&t.spirv, "fragment-overdraw");
    let pass = 101 * LOOP_101_PASS;
    assert_eq!(pass >> RENDER_CHUNK_SHIFT, 3);
    let chunks = reported(pass);
    assert_eq!(chunks, 2);
    let status = std::cell::RefCell::new(status_buffer(10));
    let push = draw_push(u64::MAX);
    for n in 1..=5 {
        assert_eq!(
            run_draw_on(&t.spirv, &push, &status),
            Vec::new(),
            "invocation {n}"
        );
        assert_eq!(status.borrow()[1], n * chunks);
    }
    assert_eq!(
        run_draw_on(&t.spirv, &push, &status),
        vec![(DRAW_STATUS, 1)],
        "the sixth invocation"
    );
    // It stopped at the end of the pass that reached the eleventh chunk,
    // not at the end of its loop.
    assert_eq!(status.borrow()[1], 5 * chunks + 1);
    status.borrow_mut()[0] = 0;
    assert_eq!(
        run_draw_on(&t.spirv, &push, &status),
        vec![(DRAW_STATUS, 1)],
        "the seventh"
    );
    // Under a render limit that holds every invocation, none stops.
    let status = std::cell::RefCell::new(status_buffer(5 * chunks));
    for _ in 0..5 {
        assert_eq!(run_draw_on(&t.spirv, &push, &status), Vec::new());
    }
}

/// GD30 of GZ32l: each thread raises the word of the most chunks one
/// thread of the render reached ([`DRAW_STATUS_MOST`]) to its own count,
/// beside its add to the render's count. A thread of the loop of 101 passes
/// reports two chunks: after any number of them the word is two, while the
/// count adds them all. A word the host left higher stays.
#[test]
fn the_most_chunks_of_one_thread_are_the_word_beside_the_renders_count() {
    let mut code = loop_101();
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Fragment, &draw_bindings()).unwrap();
    let chunks = reported(101 * LOOP_101_PASS);
    let most = (DRAW_STATUS_MOST / 4) as usize;
    let status = std::cell::RefCell::new(status_buffer(u32::MAX));
    let push = draw_push(u64::MAX);
    for n in 1..=4 {
        assert_eq!(run_draw_on(&t.spirv, &push, &status), Vec::new());
        assert_eq!(status.borrow()[1], n * chunks);
        assert_eq!(status.borrow()[most], chunks, "after {n} threads");
    }
    status.borrow_mut()[most] = 40;
    assert_eq!(run_draw_on(&t.spirv, &push, &status), Vec::new());
    assert_eq!(status.borrow()[most], 40);
}

/// GD28 of GZ31y: a draw of few fragments under the budgets the host now
/// gives, a thread's most of 2^23 steps and a render's count. Under the
/// old share of a render of 1,000 pixels at 500 steps a pixel (half a
/// million steps), the loop's 909 steps stopped the first thread. Under
/// 2^23 a thread, 100 fragments of the loop (200 chunks) are drawn whole
/// within the render's limit of 1,953 chunks, and the render stops only
/// where its count passes that limit: the invocation of the same loop
/// after the 976th is refused, at the pass that reached a chunk past it.
#[test]
fn a_draw_of_few_fragments_is_bounded_by_its_render_not_by_a_share() {
    let mut code = loop_101();
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Fragment, &draw_bindings()).unwrap();
    let render = 1_000u64 * 500;
    let limit = (render >> RENDER_CHUNK_SHIFT) as u32;
    assert_eq!(limit, 1_953);
    let chunks = reported(101 * LOOP_101_PASS);
    // The old share: refused at the first thread.
    let share = render / 1_000;
    let status = std::cell::RefCell::new(status_buffer(limit));
    assert_eq!(
        run_draw_on(&t.spirv, &draw_push(share), &status),
        vec![(DRAW_STATUS, 1)],
        "the share of 500 steps"
    );
    // A thread's most: drawn.
    let push = draw_push(1 << 23);
    let status = std::cell::RefCell::new(status_buffer(limit));
    for n in 1..=100 {
        assert_eq!(
            run_draw_on(&t.spirv, &push, &status),
            Vec::new(),
            "fragment {n}"
        );
    }
    assert_eq!(status.borrow()[1], 100 * chunks);
    // Past the count: the invocation whose chunks pass the limit stops.
    let fit = limit / chunks;
    assert_eq!(fit, 976);
    for _ in 100..fit {
        assert_eq!(run_draw_on(&t.spirv, &push, &status), Vec::new());
    }
    assert_eq!(
        run_draw_on(&t.spirv, &push, &status),
        vec![(DRAW_STATUS, 1)],
        "the fragment past the count"
    );
    assert!(status.borrow()[1] > limit);
}

/// G1611 (card #3598): a thread reports at 1, 2, 4, 8 and 16 chunks and then at
/// each 16 more, each time what it took since its last report. So after a long
/// loop the count of the render lacks fewer than 16 chunks of the thread.
#[test]
fn a_long_thread_reports_each_sixteenth_chunk() {
    // 91 more instructions of six bytes in the body, 100 steps in a pass.
    const MORE: usize = 91;
    let mut code = LOOP_101[..4].concat();
    code.extend(LOOP_101[3].repeat(MORE));
    code.extend(LOOP_101[4..10].concat());
    let back = -58 - 6 * MORE as i32;
    code.extend([0x00, 0xc0]);
    code.extend(back.to_le_bytes());
    code.extend(LOOP_101[11]);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Fragment, &draw_bindings()).unwrap();
    let status = std::cell::RefCell::new(status_buffer(u32::MAX));
    let push = draw_push(u64::MAX);
    assert_eq!(run_draw_on(&t.spirv, &push, &status), Vec::new());
    let steps = 101 * (LOOP_101_PASS + MORE as u64);
    assert_eq!(steps >> RENDER_CHUNK_SHIFT, 39);
    assert_eq!(reported(steps), 32);
    assert_eq!(status.borrow()[1], 32);
    assert_eq!(status.borrow()[(DRAW_STATUS_MOST / 4) as usize], 32);
}

/// #1916: the render's count cannot wrap. A count two chunks short of
/// 2^32 under the highest limit: the loop of 101 passes reaches its first
/// chunk at `u32::MAX`, not past the limit, and its second wraps the 32-bit
/// count to 0. Before #1916 the sum 0 was under the limit and the thread
/// ran its loop whole. Now the add carries into the high word, the thread
/// stops at the end of that pass and sets the status word, and the next
/// invocation, whose own add leaves the low half far under the limit,
/// finds the carry and stops at its first chunk. The host reads the two
/// words as one count past its limit (`cdm::render_count`).
#[test]
fn a_render_count_that_would_wrap_carries_and_stops_the_render() {
    let mut code = loop_101();
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Fragment, &draw_bindings()).unwrap();
    spirv_valid(&t.spirv, "fragment-wrap");
    let push = draw_push(u64::MAX);
    let mut start = status_buffer(u32::MAX);
    start[1] = u32::MAX - 1;
    let status = std::cell::RefCell::new(start);
    assert_eq!(
        run_draw_on(&t.spirv, &push, &status),
        vec![(DRAW_STATUS, 1)],
        "the invocation that wraps the count"
    );
    assert_eq!(status.borrow()[..4], [1, 0, u32::MAX, 1]);
    status.borrow_mut()[0] = 0;
    assert_eq!(
        run_draw_on(&t.spirv, &push, &status),
        vec![(DRAW_STATUS, 1)],
        "the invocation after the wrap"
    );
    // It added its first chunk and stopped there.
    assert_eq!(status.borrow()[..4], [1, 1, u32::MAX, 1]);
    // Without the carry the same invocation runs whole under that limit,
    // and reports two of its three chunks.
    let status = std::cell::RefCell::new(status_buffer(u32::MAX));
    assert_eq!(run_draw_on(&t.spirv, &push, &status), Vec::new());
    assert_eq!(status.borrow()[..4], [0, 2, u32::MAX, 0]);
    // GZ32l: and the most chunks of one thread beside the count.
    assert_eq!(status.borrow()[(DRAW_STATUS_MOST / 4) as usize], 2);
}

/// #1908: a draw's status word at address 0 has no render count either: a
/// thread past no budget of its own then runs its loop whole.
#[test]
fn a_draw_without_a_status_word_counts_no_render_steps() {
    let mut code = loop_101();
    code.extend(BASE_LO);
    code.extend(BASE_HI);
    code.extend(STORE);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Vertex, &draw_bindings()).unwrap();
    let mut push = draw_push(u64::MAX);
    push[10] = 0;
    push[11] = 0;
    let status = std::cell::RefCell::new(status_buffer(0));
    assert_eq!(
        run_draw_on(&t.spirv, &push, &status),
        vec![(DEVICE_PAGE, 101)]
    );
    assert_eq!(*status.borrow(), [0; 8]);
}

/// #1889: only a draw's shader with a loop counts its steps. A background
/// program (no `count_steps`) and a draw's shader without a loop keep the
/// push constants they had.
#[test]
fn only_a_draw_shader_with_a_loop_counts_its_steps() {
    let mut code = loop_101();
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Fragment, &Bindings::default()).unwrap();
    assert!(!t.interface.counts_steps);
    assert_eq!(t.interface.push_bytes, 0);
    let mut code = BASE_LO.to_vec();
    code.extend(BASE_HI);
    code.extend(STORE);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Vertex, &draw_bindings()).unwrap();
    assert!(!t.interface.counts_steps);
    assert_eq!(t.interface.push_bytes, PUSH_BYTES);
}

/// GZ26b2d: a fragment shader of a draw stores the special registers that
/// Mesa's read of a multisampled input attachment takes: the store of
/// `internal_coverage_mask` (60) and `input_sample_mask` (124) is the bit
/// of the invocation's sample, and of `samples_log2` (14) the log2 of the
/// tile's samples, at `OUT + 4 * x` of the pixel. GZ28: the store of
/// `is_active_thread` (63) is 1, as the executor runs no helper invocation.
/// GZ28e: the store of `backfacing` (62) is 0, as the executor draws front
/// faces.
#[test]
fn a_fragment_shader_stores_its_sample_masks_and_the_samples_of_the_tile() {
    for (sr, samples, sample_id, want) in [
        (60u32, 4u32, 2i32, 4u32),
        (124, 4, 3, 8),
        (124, 2, 1, 2),
        (14, 4, 0, 2),
        (14, 2, 0, 1),
        (63, 1, 0, 1),
        (62, 1, 0, 0),
    ] {
        let program = from_parts(&kernel(sr, STORE, BASE_LO), None).unwrap();
        let b = Bindings {
            samples,
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        assert!(t.interface.stores, "sr {sr}");
        let memory = Memory::new(true);
        let read = |a: u64| memory.read(a);
        let writes = std::cell::RefCell::new(Vec::new());
        let store = |a: u64, v: u32| {
            writes.borrow_mut().push((a, v));
            true
        };
        let push = [TABLE as u32, 0, ZERO as u32, 0];
        let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
        let env = exec::Env {
            frag_coord: [3.5, 1.5, 0.0, 1.0],
            sample_id,
            invocation: [0; 3],
            uniforms: &[0, 0, 15, 0],
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            vertex: [0, 0],
            push: &push,
            memory: &read,
            sample: &exec::no_samples,
        };
        exec::run_device(&t.spirv, &env, &store).unwrap();
        assert_eq!(
            *writes.borrow(),
            vec![(DEVICE_PAGE + 12, want)],
            "sr {sr}, {samples} samples, sample {sample_id}"
        );
    }
}

/// S4 of GZ31h (GZ31u): `internal_coverage_mask` (60) after a
/// `sample_mask` is the invocation's sample bit less the samples it
/// killed, as Mesa's store of a multisampled spilled render target reads
/// it (`store_memory`): a `gl_SampleMask` of 0 keeps that store from
/// every sample. `input_sample_mask` (124), the rasteriser's coverage,
/// stays the sample's bit. GZ33z: the plain store of a killed sample
/// does not happen, so only a live sample writes either.
#[test]
fn the_coverage_mask_drops_the_samples_sample_mask_killed() {
    // `sample_mask 255, 0` kills every sample, `sample_mask 4, 0` sample 2.
    let all = [0xc1, 0x7f, 0x80, 0x03];
    let two = [0xc1, 0x09, 0x80, 0x00];
    use crate::isa::Kind::Imm;
    for (kill, target) in [(all, 0xff), (two, 4)] {
        let program = from_parts(&[&kill[..], &STOP[..]].concat(), None).unwrap();
        let ins = &program.main[0];
        assert_eq!(ins.op, crate::isa::Op::SampleMask);
        assert_eq!(
            (
                ins.srcs[0].kind,
                ins.srcs[0].value,
                ins.srcs[1].kind,
                ins.srcs[1].value
            ),
            (Imm, target, Imm, 0)
        );
    }
    // GZ33z (N2 of #2253): a sample that was killed stores nothing at all,
    // as the AGX predicates the store of a thread with no live sample.
    for (kill, sr, sample_id, want) in [
        (all, 60u32, 2i32, None),
        (all, 60, 0, None),
        (two, 60, 2, None),
        (two, 60, 1, Some(2u32)),
        (two, 124, 2, None),
        (two, 124, 1, Some(2)),
        (all, 124, 3, None),
    ] {
        let mut code = kill.to_vec();
        code.extend(kernel(sr, STORE, BASE_LO));
        let program = from_parts(&code, None).unwrap();
        let b = Bindings {
            samples: 4,
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        let memory = Memory::new(true);
        let read = |a: u64| memory.read(a);
        let writes = std::cell::RefCell::new(Vec::new());
        let store = |a: u64, v: u32| {
            writes.borrow_mut().push((a, v));
            true
        };
        let push = [TABLE as u32, 0, ZERO as u32, 0];
        let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
        let env = exec::Env {
            frag_coord: [3.5, 1.5, 0.0, 1.0],
            sample_id,
            invocation: [0; 3],
            uniforms: &[0, 0, 15, 0],
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            vertex: [0, 0],
            push: &push,
            memory: &read,
            sample: &exec::no_samples,
        };
        exec::run_device(&t.spirv, &env, &store).unwrap();
        assert_eq!(
            *writes.borrow(),
            want.map(|w| (DEVICE_PAGE + 12, w))
                .into_iter()
                .collect::<Vec<_>>(),
            "sr {sr}, kill {kill:x?}, sample {sample_id}"
        );
    }
}

/// GZ28e: Mesa's background program clears an `rgba8i` target, and a
/// fragment shader writes an `ivec` output, with a `st_tile` of the integer
/// format `i32`. Into a signed target ([`Bindings::sint_targets`]) the
/// output is of the signed class, as the host's attachment is, with the
/// registers' integers; into any other its class stays unsigned.
#[test]
fn an_integer_store_into_a_signed_target_is_a_signed_output() {
    use crate::translate::Class;
    // `ldimm r4, -5`, `ldimm r5, 7`, `ldimm r6, 0x80000000`, `ldimm r7, 0`,
    // `pixwait 12, 0`, `st_tile r4_r5_r6_r7, 0, 255, 0, i32, xyzw`, `stop`.
    let ldimm = |reg: u8, v: u32| {
        let mut b = vec![0x62, 0x01 + 4 * reg];
        b.extend(v.to_le_bytes());
        b
    };
    let mut code = Vec::new();
    for (reg, v) in [(4, (-5i32) as u32), (5, 7), (6, 0x8000_0000), (7, 0)] {
        code.extend(ldimm(reg, v));
    }
    code.extend([0x48, 0x0c, 0x00, 0x00]);
    code.extend([0x09, 0x11, 0x00, 0x02, 0xf0, 0xfc, 0x00, 0x03]);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let st = program
        .main
        .iter()
        .find(|i| i.op == crate::isa::Op::StTile)
        .expect("a st_tile");
    assert_eq!(
        enum_name(crate::isa::FORMAT, st.modifier("format").unwrap()),
        Some("i32")
    );
    for (sint, want) in [(vec![], Class::Uint), (vec![0], Class::Sint)] {
        let b = Bindings {
            tile: vec![(0, 0)],
            samples: 1,
            sint_targets: sint.clone(),
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        let classes: Vec<_> = t
            .interface
            .outputs
            .iter()
            .map(|o| (o.rt, o.class))
            .collect();
        assert_eq!(classes, [(0, want)], "signed targets {sint:?}");
        let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
        let env = exec::Env {
            frag_coord: [0.5, 0.5, 0.0, 1.0],
            sample_id: 0,
            invocation: [0; 3],
            uniforms: &[0; 4],
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            vertex: [0, 0],
            push: &[],
            memory: &exec::no_memory,
            sample: &exec::no_samples,
        };
        let fx = exec::run(&t.spirv, &env).unwrap();
        assert_eq!(
            fx.outputs[&0],
            [(-5i32) as u32, 7, 0x8000_0000, 0],
            "signed targets {sint:?}"
        );
    }
}

/// A special register a fragment program does not take is refused by its
/// name (GZ26b2d).
#[test]
fn an_unknown_special_register_of_a_fragment_program_is_refused_by_name() {
    // 4, threads_per_threadgroup_x.
    let program = from_parts(&kernel(4, STORE, BASE_LO), None).unwrap();
    let e = translate(&program, Stage::Fragment, &Bindings::default()).unwrap_err();
    assert!(e.why.contains("special register"), "{e}");
}

/// GZ33g (C4 of GZ33d): a group of 64 threads with an exchange keeps the
/// order of its SIMD groups (GD25). Each thread stores 7 times its index
/// into local memory and reads the word of the thread at its lane XOR 1,
/// with nothing between them, as Mesa writes a barrier of subgroup scope
/// (dEQP's `memory_model.write_after_read` at subgroup scope). The
/// executor runs the threads of a group one after another to the next
/// barrier, so without the order thread 0 read thread 1's word before
/// thread 1 wrote it. The instructions are Mesa's of `local_u32` and
/// `sg_shuffle` (`tests/corpus/`).
#[test]
fn a_wide_group_with_an_exchange_reads_local_memory_in_its_simd_groups_order() {
    let parts: [&[u8]; 15] = [
        &GRID_X,
        // mov $r1, thread_index_in_threadgroup
        &mfsr_r1(51),
        // iadd $r4, 0, $r1.sx, lsl 2
        &[0x8e, 0x11, 0x00, 0x20, 0x68, 0x00, 0x10, 0x00],
        // shuffle $r5, $r1, $r4: the exchange
        &[0xef, 0x15, 0x82, 0x86, 0x28, 0x00],
        // mov r5l, $r4l
        &[0x7e, 0x14, 0x88, 0x08, 0x80, 0x00],
        // imul r3, $r1.sx, 7
        &[0x1e, 0x0d, 0x82, 0x76, 0x00, 0x00, 0x00, 0x00],
        // lstore r3, r5l, 0, i32, x
        &[0x29, 0x8d, 0x0a, 0x02, 0x14, 0x00, 0x00, 0x00],
        // xor $r1, ^r1, 1
        &[0xfe, 0x05, 0xc2, 0x1a, 0x40, 0x00],
        // iadd r1, 0, ^r1.sx, lsl 2
        &[0x0e, 0x05, 0x00, 0x20, 0x6c, 0x00, 0x10, 0x00],
        // lload r4, r1l, 0, i32, x
        &[0x69, 0x91, 0x02, 0x02, 0x14, 0x00, 0x00, 0x00],
        // shl $r1, ^r4, 8
        &[0xae, 0x05, 0x00, 0x80, 0x2c, 0x08, 0x00, 0x00],
        &BASE_LO,
        &BASE_HI,
        &STORE,
        &STOP,
    ];
    let code: Vec<u8> = parts.concat();
    let program = from_parts(&code, None).unwrap();
    let local = [64, 1, 1];
    let b = Bindings {
        local_size: local,
        local_bytes: 256,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Kernel, &b).unwrap();
    assert_eq!(
        t.interface.order_barriers, 1,
        "the barrier of GD25 before the lload"
    );
    let mut push = vec![0u32; (crate::translate::KERNEL_PUSH_BYTES / 4) as usize];
    push[..4].copy_from_slice(&[TABLE as u32, 0, ZERO as u32, 0]);
    push[4..10].copy_from_slice(&[64, 0, 1, 0, 1, 0]);
    let grid = Grid {
        groups: [1, 1, 1],
        local,
        limit: None,
    };
    let mut m = Memory::new(true);
    exec::dispatch(&t.spirv, &grid, &[], &push, &mut m).unwrap();
    for lid in 0..64u64 {
        assert_eq!(
            m.page[&(DEVICE_PAGE + 4 * lid)],
            (((lid ^ 1) * 7) << 8) as u32,
            "thread {lid}"
        );
    }
}

/// GZ33f (C2 of GZ33d): the sparse form of the load of a storage image
/// (`smpi` with `rw` and `sparse`), as Mesa's Vulkan driver writes
/// `sparseImageLoadARB`, reads the texel and writes the residency code 0,
/// resident, in the element after the four components: the device names
/// such an image as a storage image only when its texture descriptor is
/// not in sparse mode (a level in the mip tail), which reads no page
/// table. The load takes no residency block.
#[test]
fn the_sparse_form_of_a_storage_image_load_is_resident() {
    use crate::translate::{Class, TEXTURE_BINDING};
    /// `smpi r16_r17_r18_r19, ts0, ss0, r2, 0, rw, sparse, 2d, xyzw,
    /// auto_lod`: the fetch of the sparse corpus (`vk_sparse.jsonl`)
    /// with `rw` (bit 43) set.
    const SMPI: [u8; 12] = [
        0x71, 0xc1, 0x04, 0x00, 0x00, 0x6a, 0x0f, 0x00, 0x40, 0x00, 0x00, 0x00,
    ];
    /// The image: texel (x, y) is (100 + x, y, 8, 9).
    struct Image(Memory);
    impl DeviceMemory for Image {
        fn read(&self, a: u64) -> Option<u32> {
            self.0.read(a)
        }
        fn write(&mut self, a: u64, v: u32) -> bool {
            self.0.write(a, v)
        }
        fn texel(&self, binding: u32, c: [u32; 3]) -> Option<[u32; 4]> {
            (binding == TEXTURE_BINDING).then_some([100 + c[0], c[1], 8, 9])
        }
    }
    // `mov r1, r20` (the code) or `mov r1, r16` (the texel's x).
    for (mov, texel) in [
        ([0x7e, 0x05, 0x68, 0x0a, 0x80, 0x00], false),
        ([0x7e, 0x05, 0x60, 0x0a, 0x80, 0x00], true),
    ] {
        let mut code = Vec::new();
        // mov r0h, thread_in_grid_x; mov r1l, thread_in_grid_y; the
        // coordinate in r2 and r3, as the corpus's fetch has it.
        code.extend([0x72, 0x02, 0x10, 0x04, 0x72, 0x04, 0x11, 0x04]);
        code.extend([0x7e, 0x0d, 0x42, 0x08, 0x80, 0x00]);
        code.extend([0x7e, 0x09, 0x41, 0x08, 0x80, 0x00]);
        // ldimm r20, 0x12345: a code the load must replace.
        code.extend([0x62, 0x51, 0x45, 0x23, 0x01, 0x00]);
        code.extend(SMPI);
        code.extend([0x38, 0x00]); // wait a
        code.extend(GRID_X);
        code.extend(mov);
        code.extend(BASE_LO);
        code.extend(BASE_HI);
        code.extend(STORE);
        code.extend(STOP);
        let program = from_parts(&code, None).unwrap();
        let smpi = &program.main[5];
        assert_eq!(smpi.op, crate::isa::Op::Smpi);
        assert_eq!(
            (smpi.modifier("rw"), smpi.modifier("sparse")),
            (Some(1), Some(1))
        );
        let b = Bindings {
            local_size: [4, 1, 1],
            textures: vec![(0, Class::Uint)],
            images: vec![(0, Class::Uint)],
            image_loads: vec![(0, 0)],
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Kernel, &b).unwrap();
        assert!(
            t.interface.residency.is_empty(),
            "{:?}",
            t.interface.residency
        );
        let mut m = Image(Memory::new(true));
        let mut push = vec![0u32; (crate::translate::KERNEL_PUSH_BYTES / 4) as usize];
        push[..4].copy_from_slice(&[TABLE as u32, 0, ZERO as u32, 0]);
        push[4..10].copy_from_slice(&[4, 0, 1, 0, 1, 0]);
        let grid = Grid {
            groups: [1, 1, 1],
            local: [4, 1, 1],
            limit: None,
        };
        exec::dispatch(&t.spirv, &grid, &[], &push, &mut m).unwrap();
        for x in 0..4u32 {
            let want = if texel { 100 + x } else { 0 };
            assert_eq!(
                m.0.page[&(DEVICE_PAGE + 4 * u64::from(x))],
                want,
                "thread {x}"
            );
        }
    }
}

/// G71 of macos-m1 (card #2944): bit 43 of a sample is Mesa's "Read/write
/// image (affects caching)" (`AGX2.xml`), so a kernel's sample with it is
/// the module of the same sample without it. The interface does not name its
/// texture, because no image write is before the sample
/// (`Interface::rw_samples`). In a fragment program it stays refused by name.
/// The word is Mesa's `smpf r0_r1_r2_r3, ts0, ss1, ^r0, 0, 2d, xyzw, auto_lod, a`.
#[test]
fn rw_on_a_kernels_sample_before_any_image_write_changes_nothing() {
    const PLAIN: [u8; 10] = [0x31, 0x01, 0x40, 0, 0, 0x62, 0x0f, 0x01, 0x88, 0x00];
    let run = |rw: bool, stage: Stage| {
        let mut code = PLAIN;
        code[5] |= u8::from(rw) << 3;
        let program = crate::program::from_parts(&code, None).unwrap();
        let b = Bindings {
            textures: vec![(0, crate::translate::Class::Float)],
            samples: 1,
            local_size: [8, 8, 1],
            ..Bindings::default()
        };
        translate(&program, stage, &b).map_err(|e| e.to_string())
    };
    let plain = run(false, Stage::Kernel).unwrap();
    let marked = run(true, Stage::Kernel).unwrap();
    assert_eq!(plain.spirv, marked.spirv);
    assert_eq!(plain.interface.rw_samples, [0u32; 0]);
    assert_eq!(marked.interface.rw_samples, [0u32; 0]);
    assert!(run(false, Stage::Fragment).is_ok());
    let why = run(true, Stage::Fragment).err().unwrap();
    assert!(why.contains("rw on a sample outside a kernel"), "{why}");
}

/// G1002 and G1120 (card #3180): the index of a local memory access counts
/// its stride (1, 2 or 4 elements), is zero-extended from its register, and
/// reaches nothing past the memory. The words are those of kernels of our own
/// as Apple's compiler made them, and the places are where a real M1 wrote or
/// read with the same base and index.
#[test]
fn the_index_of_a_local_memory_access_reaches_the_place_a_real_m1_reaches() {
    let local = [256, 1, 1];
    // `prepare`, a barrier, `access`; then thread x reads the word x of the
    // local memory, or `read` gives r4 instead.
    let run = |prepare: &[u8], access: &[u8], read: Option<&[u8]>| {
        let parts: [&[u8]; 13] = [
            prepare,
            &[0x68, 0x00],
            access,
            &[0x68, 0x00],
            &GRID_X,
            &mfsr_r1(51),
            // iadd r1, 0, ^r1.sx, lsl 2
            &[0x0e, 0x05, 0x00, 0x20, 0x6c, 0x00, 0x10, 0x00],
            // lload r4, r1l, 0, i32, x
            read.unwrap_or(&[0x69, 0x91, 0x02, 0x02, 0x14, 0x00, 0x00, 0x00]),
            // shl $r1, ^r4, 8
            &[0xae, 0x05, 0x00, 0x80, 0x2c, 0x08, 0x00, 0x00],
            &BASE_LO,
            &BASE_HI,
            &STORE,
            &STOP,
        ];
        let program = from_parts(&parts.concat(), None).unwrap();
        let b = Bindings {
            local_size: local,
            local_bytes: 1024,
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Kernel, &b).unwrap();
        let mut push = vec![0u32; (crate::translate::KERNEL_PUSH_BYTES / 4) as usize];
        push[..4].copy_from_slice(&[TABLE as u32, 0, ZERO as u32, 0]);
        push[4..10].copy_from_slice(&[256, 0, 1, 0, 1, 0]);
        let grid = Grid {
            groups: [1, 1, 1],
            local,
            limit: None,
        };
        let mut m = Memory::new(true);
        exec::dispatch(&t.spirv, &grid, &[], &push, &mut m).unwrap();
        (0..256u64)
            .map(|x| m.page[&(DEVICE_PAGE + 4 * x)] >> 8)
            .collect::<Vec<u32>>()
    };
    // The base in r0h, the index in r2l; r1, r3 and r5 to r8 the values.
    let set = |base: u32, index: u32| {
        let mut code = [ldimm(0, base << 16), ldimm(2, index)].concat();
        for r in [1, 3, 5, 6, 7, 8] {
            code.extend(ldimm(r, 100 + u32::from(r)));
        }
        code
    };
    let hex = |s: &str| -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    // The word, the index, the byte where the M1 wrote first, the values.
    type Case<'a> = (&'a str, u32, Option<u32>, &'a [u32]);
    let stores: [Case; 9] = [
        ("290d01421881", 5, Some(276), &[103]),
        ("290d01421882", 5, Some(296), &[103]),
        ("290d01421884", 5, Some(336), &[103]),
        ("291501423882", 5, Some(296), &[105, 106]),
        ("29150142f884", 5, Some(336), &[105, 106, 107, 108]),
        // As -1 it would be the word below the base.
        ("290d01421881", 0xffff, None, &[]),
        // In 16 bits it would be the base.
        ("290d01421881", 0x4000, None, &[]),
        // An immediate index: `g[-2]` and `g[3]` of a `float2`.
        ("298501c23781ff03", 0, Some(240), &[101]),
        ("290501323482", 0, Some(280), &[101]),
    ];
    for (word, index, at, values) in stores {
        let got = run(&set(256, index), &hex(word), None);
        let mut want = vec![0; 256];
        if let Some(at) = at {
            want[at as usize / 4..][..values.len()].copy_from_slice(values);
        }
        if word.ends_with("ff03") || word == "290501323482" {
            // The second component is r2, the index register.
            want[at.unwrap() as usize / 4 + 1] = index;
        }
        assert_eq!(got, want, "{word} at index {index}");
    }
    // `latomic _, r1, r2h, r2l, add`, from all 256 threads.
    let atomic = |index: u32| {
        let mut code = ldimm(1, 1).to_vec();
        code.extend(ldimm(2, 256 << 16 | index));
        run(&code, &hex("19810540188100000200"), None)
    };
    let mut want = vec![0; 256];
    want[276 / 4] = 256;
    assert_eq!(atomic(5), want);
    assert_eq!(atomic(0xffff), vec![0; 256]);
    // A load at the index: thread x stores 7 * x into its word first.
    let mut fill = mfsr_r1(51).to_vec();
    // imul r3, $r1.sx, 7
    fill.extend([0x1e, 0x0d, 0x82, 0x76, 0, 0, 0, 0]);
    // iadd $r5, 0, $r1.sx, lsl 2, and lstore r3, r5l, 0, i32, x
    fill.extend([0x8e, 0x15, 0x00, 0x20, 0x68, 0x00, 0x10, 0x00]);
    fill.extend([0x29, 0x8d, 0x0a, 0x02, 0x14, 0, 0, 0]);
    for (index, value) in [(5, 7 * 276 / 4), (0xffff, 0)] {
        let mut access = [ldimm(0, 256 << 16), ldimm(2, index)].concat();
        // The word of the load, "690501421881", with r4 as its destination.
        access.extend(hex("691101421881"));
        let got = run(&fill, &access, Some(&[0x68, 0x00]));
        assert_eq!(got, vec![value; 256], "a load at index {index}");
    }
}

/// `r4 = 3 * x + 7`, `r5 = 60`, then `code` once for each of `steps`, and
/// `OUT[x] = r4` in the threads that are active: what 32 threads stored, and
/// how many comparisons `>=` the module has, one of which each `pop_exec`
/// that computes its count holds. x is in r6: the low half of r0 is the count.
fn counted(steps: usize, code: &[&[u8]]) -> (Vec<u32>, usize) {
    let store_r4 = [0x45, 0x21, 0xc4, 0x04, 0x00, 0xc0, 0x12, 0x00];
    let code = [
        &[0xf2, 0x19, 0x10, 0x04][..], // mov $r6, thread_in_grid_x
        &[0x1e, 0x11, 0x4c, 0x36, 0x00, 0x07, 0x00, 0x00], // imadd r4, r6.sx, 3, 7
        &[0x62, 0x15, 60, 0, 0, 0],    // ldimm r5, 60
        &BASE_LO,
        &BASE_HI,
        &code.concat().repeat(steps),
        &store_r4,
        &STOP,
    ]
    .concat();
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings([8, 1, 1])).unwrap();
    let (mut at, mut compared) = (5, 0);
    while at < t.spirv.len() {
        compared += usize::from(t.spirv[at] & 0xffff == u32::from(op::U_GREATER_THAN_EQUAL));
        at += (t.spirv[at] >> 16) as usize;
    }
    let mut m = Memory::new(true);
    run(&code, [8, 1, 1], [4, 1, 1], [32, 1, 1], &mut m);
    let words = (0..32u64).map(|x| m.page[&(DEVICE_PAGE + 4 * x)]);
    (words.collect(), compared)
}

/// `if r4, r5, 1, ult`: active where `r4 < r5`.
const IF: [u8; 6] = [0x52, 0x28, 0x48, 0xa2, 0x24, 0x00];
/// `pop_exec 1` and `pop_exec 2`.
const POP_1: [u8; 6] = [0x52, 0x0e, 0, 0, 0, 0];
const POP_2: [u8; 6] = [0x52, 0x16, 0, 0, 0, 0];
/// `imadd r4, ^r4.sx, 32, ^r5.sx`.
const ADD: [u8; 8] = [0x1e, 0x11, 0xc8, 6, 2, 0xca, 6, 0];

/// Card #3180: a `pop_exec` that takes back what the `if`s before it added
/// gives `r0l` the value from before them. The module then has no chain of
/// counts through all `if`s, which RADV's compiler followed one `if` at a
/// time: the module of 16 steps computes no more counts than that of 1.
#[test]
fn a_pop_exec_gives_back_the_count_from_before_its_ifs() {
    for step in [
        &[&IF[..], &ADD, &POP_1][..],
        &[&IF, &IF, &ADD, &POP_1, &POP_1],
        &[&IF, &IF, &ADD, &POP_2],
    ] {
        let (_, one) = counted(1, step);
        let (got, many) = counted(16, step);
        assert_eq!(one, many, "{step:x?}");
        for (x, got) in got.into_iter().enumerate() {
            let mut v = 3 * x as u32 + 7;
            while v < 60 {
                v = v * 32 + 60;
            }
            assert_eq!(got, v, "thread {x} of {step:x?}");
        }
    }
}

/// Card #3180: a count that something else than an `if` changed is computed.
/// A thread that writes 3 into `r0l` inside its `if`, as a `break` does, is
/// inactive after the `pop_exec` of that `if`, and so it stores nothing.
#[test]
fn a_pop_exec_after_a_write_to_the_count_computes_it() {
    // ldimm r0l, 3
    let leave = [0x62, 0x00, 3, 0];
    for step in [
        &[&IF[..], &leave, &POP_1][..],
        &[&IF, &IF, &leave, &POP_2],
        // More taken back than the last `if` added.
        &[&IF, &leave, &IF, &POP_2],
    ] {
        let (got, _) = counted(1, step);
        for (x, got) in got.into_iter().enumerate() {
            let v = 3 * x as u32 + 7;
            assert_eq!(got, if v < 60 { 0 } else { v }, "thread {x} of {step:x?}");
        }
    }
}
