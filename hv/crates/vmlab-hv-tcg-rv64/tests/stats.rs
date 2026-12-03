//! The counts of the JIT line of phase 3c C1 (DESIGN.md C1): stops by kind
//! at a block head and at a block end, CSR accesses by number,
//! `sfence.vma` by kind, and the runs per block, with the JIT forms on and
//! off.
use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_rv64::exec::StopKind;
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit, Trap};

const BASE: u64 = 0x8000_0000;
const DATA: u64 = BASE + 0x2000;

fn csr(funct3: u32, rd: u32, number: u32, rs1: u32) -> u32 {
    number << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | 0x73
}

fn addi(rd: u32, rs1: u32, imm: u32) -> u32 {
    imm << 20 | rs1 << 15 | rd << 7 | 0x13
}

fn sfence(rs1: u32, rs2: u32) -> u32 {
    0x1200_0073 | rs2 << 20 | rs1 << 15
}

fn amoadd_d(rd: u32, rs2: u32, rs1: u32) -> u32 {
    rs2 << 20 | rs1 << 15 | 3 << 12 | rd << 7 | 0x2f
}

/// A program of stops at the head and at the end of blocks, run `loops`
/// times by a branch back to its start, then an `ecall`.
fn program() -> Vec<u32> {
    vec![
        // A CSR read at the head of the first block.
        csr(2, 10, 0xf14, 0),
        addi(11, 10, 1),
        // A CSR write at the end of a block of one instruction.
        csr(1, 0, 0x340, 11),
        // Two `sfence.vma`s, each at the head of its block.
        sfence(0, 0),
        sfence(5, 0),
        addi(12, 0, 2),
        // An AMO, inside its block since phase 3c C2: no stop.
        amoadd_d(13, 12, 5),
        // x6 counts down; `bne x6, x0, -32` goes back to the start.
        addi(6, 6, 0xfff),
        0xfe03_10e3,
        0x0000_0073,
    ]
}

fn run(jit: bool, loops: u64) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; 0x4000];
    for (index, word) in program().iter().enumerate() {
        data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
    cpu.set_jit(jit);
    cpu.trap_exits = true;
    cpu.state.pc = BASE;
    cpu.state.x[5] = DATA;
    cpu.state.x[6] = loops;
    assert_eq!(
        cpu.run(u64::MAX),
        Exit::Trap(Trap::new(Exception::MachineCall, 0)),
        "jit {jit}"
    );
    cpu
}

#[test]
fn the_stops_are_counted_by_kind_at_a_block_head_and_at_its_end() {
    for jit in [false, true] {
        let cpu = run(jit, 3);
        let stats = &cpu.stats;
        let head = |kind: StopKind| stats.stops_head[kind as usize];
        let end = |kind: StopKind| stats.stops_end[kind as usize];
        assert_eq!(head(StopKind::Csr), 3, "jit {jit}");
        assert_eq!(end(StopKind::Csr), 3, "jit {jit}");
        assert_eq!(head(StopKind::SfenceVma), 6, "jit {jit}");
        assert_eq!(end(StopKind::SfenceVma), 0, "jit {jit}");
        assert_eq!(head(StopKind::Amo), 0, "jit {jit}");
        assert_eq!(end(StopKind::Amo), 0, "jit {jit}");
        // The `ecall` that ends the run follows the branch in its block.
        assert_eq!(head(StopKind::Ecall) + end(StopKind::Ecall), 1, "jit {jit}");
        assert_eq!(
            stats.stops_head.iter().chain(&stats.stops_end).sum::<u64>(),
            13,
            "jit {jit}"
        );
        assert_eq!(stats.csr_reads.top(4), vec![(0xf14, 3)], "jit {jit}");
        assert_eq!(stats.csr_writes.top(4), vec![(0x340, 3)], "jit {jit}");
        assert_eq!(
            (
                stats.sfence_all,
                stats.sfence_asid,
                stats.sfence_page,
                stats.sfence_page_asid
            ),
            (3, 0, 3, 0),
            "jit {jit}"
        );
        assert_eq!(stats.aliases, 0, "jit {jit}");
        // The blocks of the loop ran three times each, the first block
        // (the CSR read alone) among them.
        let histogram = cpu.run_histogram();
        assert!(histogram[1] >= 1, "jit {jit}: {histogram:?}");
        if jit {
            assert!(stats.compiles > 0, "the JIT compiled the loop");
            // Every block of the loop is compiled, and a stop at a block
            // head runs without a block of its own (phase 3c C2, H1d).
            assert_eq!(stats.interpreted_blocks, 0, "{}", cpu.jit_line(false));
        } else {
            assert_eq!(stats.compiles, 0);
            // The 12 stops that retired ran in the loop, the rest in the
            // interpreter.
            assert_eq!(
                stats.interpreted_instructions + 12,
                cpu.executed,
                "the interpreter ran every other instruction"
            );
        }
    }
}

#[test]
fn the_jit_line_starts_as_the_line_of_aarch64_and_names_every_count() {
    let cpu = run(true, 2);
    let line = cpu.jit_line(true);
    let start = format!(
        "{} instructions, {} of them in the interpreter in {} blocks; ",
        cpu.executed, cpu.stats.interpreted_instructions, cpu.stats.interpreted_blocks
    );
    assert!(line.starts_with(&start), "{line}");
    for part in [
        " blocks compiled, ",
        " ms of compiling; translations: ",
        " aliases, ",
        "; store: ",
        "; fast TLB drops: ",
        "; sfence.vma: 2 all, 0 ASID, 2 page, 0 page and ASID; ",
        "SBI timer: 0 calls; ",
        "stops at a block head: amo 0, lr 0, sc 0, fence 0, csr 2, sfence.vma 4,",
        "CSR reads: 0xf14 2; CSR writes: 0x340 2",
        "; runs per block: 1 ",
        ", 32768+ 0",
    ] {
        assert!(line.contains(part), "{part:?} not in {line}");
    }
    assert!(!cpu.jit_line(false).contains("runs per block"));
}
