//! The heap calls of a translation and of a compile (phase 3c C6, DESIGN.md
//! H5a, as 3e DESIGN.md J11 for aarch64). A program of many blocks runs
//! twice on one hart, the second time from a copy at another address, so
//! that every block of the second run is translated, and compiled, with
//! the buffers that the first run grew. The heap calls of the second run
//! are counted on this thread, once with the JIT off and once with it on:
//! the first count is what the translations make, the difference what the
//! compiles make.
//!
//! What a translation keeps is the block of the store: its box, and its
//! lists (the frame, the operations, the inputs, the exits and the writes
//! of the exits; the helper calls and the generic operations when it has
//! them), each made at its size once. A compile keeps its form: the box,
//! and its frame and its operations (C5 makes those one copy). Everything
//! else (the graph, the events, the lists of the exits of the lifter, the
//! pruning, the lowering, the lists that the emitter reads) is in buffers
//! of the hart that a block leaves for the next one.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit, Trap};

/// Counts the allocations and reallocations of the thread that turned it
/// on.
struct Counting;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static CALLS: Cell<u64> = const { Cell::new(0) };
}

fn count() {
    if ON.with(Cell::get) {
        CALLS.with(|calls| calls.set(calls.get() + 1));
    }
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's promise.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's promise.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        // SAFETY: the caller's promise.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's promise.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const BASE: u64 = 0x8000_0000;
/// The second copy of the program.
const COPY: u64 = 0x8000;
/// The data that the blocks load and store, past both copies.
const DATA: u64 = 0x1_0000;

fn r(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32) -> u32 {
    funct7 << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | 0x33
}

fn i(opcode: u32, imm: u32, rs1: u32, funct3: u32, rd: u32) -> u32 {
    (imm & 0xfff) << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}

fn s(imm: u32, rs2: u32, rs1: u32) -> u32 {
    (imm >> 5 & 0x7f) << 25 | rs2 << 20 | rs1 << 15 | 3 << 12 | (imm & 0x1f) << 7 | 0x23
}

/// `bne rs1, rs2, imm` with an even positive `imm` below 4096.
fn bne(rs1: u32, rs2: u32, imm: u32) -> u32 {
    (imm >> 5 & 0x3f) << 25 | rs2 << 20 | rs1 << 15 | 1 << 12 | (imm >> 1 & 0xf) << 8 | 0x63
}

/// `jal x0, imm` with an even positive `imm` below 2048.
fn j(imm: u32) -> u32 {
    (imm >> 1 & 0x3ff) << 21 | 0x6f
}

/// One piece of the program, two blocks or three: arithmetic, loads and
/// stores, a comparison, and a conditional branch over one instruction to
/// a jump to the next piece.
fn piece() -> [u32; 10] {
    [
        i(0x13, 1, 2, 0, 2),  // addi x2, x2, 1
        i(0x03, 8, 1, 3, 3),  // ld x3, 8(x1)
        r(0, 2, 3, 0, 3),     // add x3, x3, x2
        s(8, 3, 1),           // sd x3, 8(x1)
        r(0, 3, 2, 2, 5),     // slt x5, x2, x3
        i(0x03, 16, 1, 3, 6), // ld x6, 16(x1)
        s(32, 6, 1),          // sd x6, 32(x1)
        bne(5, 6, 8),         // bne x5, x6, +8
        i(0x13, 1, 8, 0, 8),  // addi x8, x8, 1
        j(4),                 // jal x0, +4
    ]
}

const PIECES: usize = 300;
const ECALL: u32 = 0x0000_0073;

/// The hart of the program, with both copies in its memory.
fn program_cpu(jit: bool) -> Cpu<FlatMemory> {
    let mut program = Vec::new();
    for _ in 0..PIECES {
        program.extend_from_slice(&piece());
    }
    program.push(ECALL);
    let code: Vec<u8> = program.iter().flat_map(|word| word.to_le_bytes()).collect();
    assert!(code.len() <= COPY as usize);
    let mut data = vec![0u8; DATA as usize + 0x1000];
    data[..code.len()].copy_from_slice(&code);
    data[COPY as usize..COPY as usize + code.len()].copy_from_slice(&code);
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
    cpu.set_jit(jit);
    cpu.trap_exits = true;
    cpu.state.pc = BASE;
    cpu.state.x[1] = BASE + DATA;
    cpu
}

fn run_to_ecall(cpu: &mut Cpu<FlatMemory>) {
    assert_eq!(
        cpu.run(u64::MAX),
        Exit::Trap(Trap::new(Exception::MachineCall, 0)),
    );
}

/// The heap calls of a run of the copy at `COPY`, after a run of the copy
/// at 0, the blocks that it translated, those that it compiled and the
/// jumps that it linked.
fn second_run(jit: bool) -> (u64, u64, u64, u64) {
    let mut cpu = program_cpu(jit);
    run_to_ecall(&mut cpu);
    let (translations, compiled, links) = (
        cpu.translations,
        cpu.jit_counts().compiled,
        cpu.jit_counts().links,
    );
    cpu.state.pc = BASE + COPY;
    CALLS.with(|calls| calls.set(0));
    ON.with(|on| on.set(true));
    run_to_ecall(&mut cpu);
    ON.with(|on| on.set(false));
    (
        CALLS.with(Cell::get),
        cpu.translations - translations,
        cpu.jit_counts().compiled - compiled,
        cpu.jit_counts().links - links,
    )
}

/// The lists that a block of this program keeps in the store: the box,
/// the frame, the operations, the inputs, the exits and the writes of
/// its exits.
const KEPT_BY_A_TRANSLATION: u64 = 6;
/// What a compile keeps: the box of its form, its frame and its
/// operations.
const KEPT_BY_A_COMPILE: u64 = 3;

#[test]
fn a_translation_and_a_compile_make_heap_calls_only_for_what_they_keep() {
    let (interpreted, translations, none, _) = second_run(false);
    let (with_jit, again, blocks, links) = second_run(true);
    assert_eq!(none, 0);
    assert_eq!(translations, again);
    assert!(translations >= PIECES as u64 * 2, "{translations}");
    let compiles = with_jit.saturating_sub(interpreted);
    eprintln!(
        "{translations} blocks: {interpreted} heap calls without the JIT ({:.2} a block), \
         {with_jit} with it: {compiles} of the compiles and {links} links ({:.2} a block)",
        interpreted as f64 / translations as f64,
        compiles as f64 / blocks as f64,
    );
    // The block of the `ecall` starts at a stop, and runs it without a
    // compile (phase 3c C2, H1d).
    assert_eq!(
        blocks + 1,
        translations,
        "every block of the second run but the last is compiled"
    );
    // The store's own table grows by doubling: a few calls over the run.
    let growth = 64;
    assert!(
        interpreted <= translations * KEPT_BY_A_TRANSLATION + growth,
        "a translation makes heap calls beside the lists of its block"
    );
    // A block that a jump is linked to keeps the list of the jumps linked
    // to it (`vmlab_hv_tcg_jit::Jit::link`): at most one list a link, and
    // that table grows by doubling too.
    assert!(
        compiles <= blocks * KEPT_BY_A_COMPILE + links + growth,
        "a compile makes heap calls beside its form"
    );
}
