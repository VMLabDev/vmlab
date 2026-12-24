//! The JIT forms of card C8 (DESIGN.md G8, O2) inside `just ci::check`: the
//! block differential of every group against the interpreter of the block
//! form, over a `FlatMemory` whose host pages the compiled loads and stores
//! reach inline, and the cases that a random stream meets rarely: code that
//! a store changes before `fence.i`, a read of `time` that does not end its
//! block and the one that its context refuses, and a loop that runs chained.
//! O1 with the JIT on is `tests/lockstep_model.rs` and `tests/corpus.rs`,
//! which run every stream and every case on both; the stress test of two
//! harts with the JIT on is in `tests/atomics.rs`.
use std::sync::atomic::{AtomicU64, Ordering};
use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_rv64::decode::Mnemonic::*;
use vmlab_hv_tcg_rv64::oracle::differential::{Differential, differential, differential_with};
use vmlab_hv_tcg_rv64::oracle::stream::{Group, encode};
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit, JitDefect, Privilege, Trap};

const BASE: u64 = 0x8000_0000;
const ECALL: u32 = 0x0000_0073;
const FENCE_I: u32 = 0x0000_100f;

/// `csrrs rd, csr, x0`: a read of `csr`.
fn csr_read(rd: u32, csr: u32) -> u32 {
    csr << 20 | 2 << 12 | rd << 7 | 0x73
}

fn hart(words: &[u32], jit: bool) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; 0x4000];
    for (at, word) in words.iter().enumerate() {
        data[at * 4..at * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
    cpu.set_jit(jit);
    cpu.set_jit_counting();
    cpu.state.pc = BASE;
    cpu.trap_exits = true;
    cpu
}

fn insn(m: vmlab_hv_tcg_rv64::decode::Mnemonic, rd: u8, rs1: u8, rs2: u8, imm: i64) -> u32 {
    encode(m, rd, rs1, rs2, imm).expect("an encoding")
}

#[test]
fn the_block_differential_holds_for_every_group() {
    // (group, seeds, instructions or items of a stream)
    let plan = [
        (Group::Integer, 400, 120),
        (Group::Memory, 300, 80),
        (Group::Fp, 300, 120),
        (Group::Privileged, 40, 60),
    ];
    let mut total = Differential::default();
    for (group, seeds, count) in plan {
        let mut sum = Differential::default();
        for seed in 0..seeds {
            sum += differential(group, 0xc8_0000 + seed, count, count as u64 * 6)
                .unwrap_or_else(|error| panic!("{error}"));
        }
        eprintln!("{group:?}: {sum:?}");
        assert!(sum.blocks > 0 && sum.runs > 0, "{group:?} compiled nothing");
        // The fast TLB served loads and stores, under translation too.
        if matches!(group, Group::Memory | Group::Privileged) {
            assert!(sum.inline > 0, "{group:?}: nothing inline");
        }
        total += sum;
    }
    eprintln!("total: {total:?}");
    assert!(total.blocks >= 20_000, "{total:?}");
}

#[test]
fn a_fence_of_stores_before_loads_is_a_host_fence_inside_its_block() {
    // `fence rw,rw` (0x0330000f) orders a store before a load: a full fence
    // of the host (C10), inside the block since phase 3c C2 (H1b), an
    // `mfence` of compiled code. `fence rw,w` (0x0310000f) and `fence.tso`
    // (0x8330000f) do not order that pair, and are nothing.
    const FENCE_RW_RW: u32 = 0x0330_000f;
    const FENCE_RW_W: u32 = 0x0310_000f;
    const FENCE_TSO: u32 = 0x8330_000f;
    // `fence.tso` names rw,rw too, but decodes as its own mnemonic.
    use vmlab_hv_tcg_rv64::lift::orders_store_load;
    assert!(orders_store_load(FENCE_RW_RW >> 20));
    assert!(!orders_store_load(FENCE_RW_W >> 20));
    let code = |jit: bool| {
        let mut cpu = hart(
            &[
                insn(Addi, 10, 0, 0, 1),
                insn(Sw, 0, 5, 10, 0),
                FENCE_RW_RW,
                insn(Lw, 11, 5, 0, 0),
                FENCE_RW_W,
                FENCE_TSO,
                insn(Addi, 10, 11, 0, 2),
                ECALL,
            ],
            jit,
        );
        cpu.state.x[5] = BASE + 0x100;
        assert_eq!(
            cpu.run(1000),
            Exit::Trap(Trap::new(Exception::MachineCall, 0))
        );
        cpu
    };
    let (interpreted, compiled) = (code(false), code(true));
    assert_eq!(interpreted.state.x[10], 3);
    assert_eq!(interpreted.state.instret, 7);
    assert_eq!(compiled.state, interpreted.state);
    assert_eq!((interpreted.executed, compiled.executed), (7, 7));
    // No stop: the interpreter ran all but the `ecall`, and the fence
    // block was compiled.
    for cpu in [&interpreted, &compiled] {
        let stops: u64 = cpu
            .stats
            .stops_head
            .iter()
            .chain(&cpu.stats.stops_end)
            .sum();
        assert_eq!(stops, 1, "the ecall alone");
    }
    assert_eq!(interpreted.stats.interpreted_instructions, 7);
    assert_eq!(compiled.stats.interpreted_blocks, 0);
}

#[test]
fn the_steps_of_the_hart_count_on_while_minstret_is_inhibited() {
    // Linux's SBI PMU driver inhibits `minstret` early in a boot; the
    // windows of a boot count `Cpu::executed`, which goes on (C10).
    for jit in [false, true] {
        let mut cpu = hart(
            &[
                insn(Addi, 10, 0, 0, 1),
                insn(Addi, 10, 10, 0, 1),
                insn(Addi, 10, 10, 0, 1),
                ECALL,
            ],
            jit,
        );
        cpu.state.csr.mcountinhibit = 4;
        assert_eq!(
            cpu.run(1000),
            Exit::Trap(Trap::new(Exception::MachineCall, 0))
        );
        assert_eq!((cpu.state.instret, cpu.executed), (0, 3), "jit {jit}");
    }
}

#[test]
fn a_store_into_code_and_fence_i_run_the_new_code() {
    // x5 = the address of the instruction at 6, x6 its new bits.
    let code = |jit: bool| {
        let mut cpu = hart(
            &[
                insn(Addi, 10, 0, 0, 0),
                insn(Jal, 1, 0, 0, 20),
                insn(Sw, 0, 5, 6, 0),
                FENCE_I,
                insn(Jal, 1, 0, 0, 8),
                ECALL,
                insn(Addi, 10, 10, 0, 1),
                insn(Jalr, 0, 1, 0, 0),
            ],
            jit,
        );
        cpu.state.x[5] = BASE + 24;
        cpu.state.x[6] = u64::from(insn(Addi, 10, 10, 0, 16));
        assert_eq!(
            cpu.run(1000),
            Exit::Trap(Trap::new(Exception::MachineCall, 0))
        );
        cpu
    };
    let (interpreted, compiled) = (code(false), code(true));
    assert_eq!(interpreted.state.x[10], 17);
    assert_eq!(compiled.state, interpreted.state);
    assert!(compiled.jit_counts().compiled > 0);
}

#[test]
fn time_is_a_helper_and_its_refusal_traps() {
    let words = [
        csr_read(10, 0xc01),
        insn(Addi, 12, 0, 0, 3),
        csr_read(11, 0xc01),
        ECALL,
    ];
    for jit in [false, true] {
        let mut cpu = hart(&words, jit);
        cpu.lines.set_time(1234);
        assert_eq!(
            cpu.run(100),
            Exit::Trap(Trap::new(Exception::MachineCall, 0))
        );
        assert_eq!((cpu.state.x[10], cpu.state.x[11]), (1234, 1234));
        assert_eq!(cpu.state.instret, 3);
        // One block to the `ecall`: the reads do not end it (G7c).
        assert_eq!(cpu.translations, 1, "jit {jit}");

        // S-mode, PMP open, `mcounteren.TM` clear: the read is illegal.
        let supervisor = |cpu: &mut Cpu<FlatMemory>| {
            cpu.state.privilege = Privilege::Supervisor;
            cpu.state.csr.pmpcfg[0] = 3 << 3 | 7;
            cpu.state.csr.pmpaddr[0] = u64::MAX >> 10;
        };
        let mut cpu = hart(&words, jit);
        supervisor(&mut cpu);
        assert_eq!(cpu.run(100), Exit::Trap(Trap::illegal(words[0])));
        // With TM set it reads.
        let mut cpu = hart(&words, jit);
        supervisor(&mut cpu);
        cpu.state.csr.mcounteren = 2;
        cpu.lines.set_time(99);
        assert_eq!(
            cpu.run(100),
            Exit::Trap(Trap::new(Exception::SupervisorCall, 0))
        );
        assert_eq!(cpu.state.x[11], 99);
    }
}

#[test]
fn time_reads_the_clock_that_the_machine_gave() {
    // The clock of `set_clock` (card C6) counts its reads: the two reads of
    // one block see two values, in the interpreter and in compiled code.
    let words = [csr_read(10, 0xc01), csr_read(11, 0xc01), ECALL];
    for jit in [false, true] {
        let mut cpu = hart(&words, jit);
        cpu.lines.set_time(7);
        let ticks = AtomicU64::new(500);
        let clock = move || ticks.fetch_add(1, Ordering::SeqCst);
        assert!(cpu.lines.set_clock(clock));
        assert_eq!(
            cpu.run(100),
            Exit::Trap(Trap::new(Exception::MachineCall, 0))
        );
        assert_eq!((cpu.state.x[10], cpu.state.x[11]), (500, 501), "jit {jit}");
        assert_eq!(cpu.translations, 1, "jit {jit}");
        if jit {
            assert!(cpu.jit_counts().compiled > 0);
        }
    }
}

#[test]
fn a_loop_runs_chained_and_stops_at_its_budget() {
    // x10 counts to 1000 in a loop of two blocks: a store and a branch back.
    let words = [
        insn(Addi, 10, 10, 0, 1),
        insn(Sd, 0, 5, 10, 0),
        insn(Blt, 0, 10, 11, -8),
        ECALL,
    ];
    let run = |jit: bool, budget: u64| {
        let mut cpu = hart(&words, jit);
        cpu.state.x[5] = BASE + 0x2000;
        cpu.state.x[11] = 1000;
        let exit = cpu.run(budget);
        (cpu, exit)
    };
    // An exact budget inside the loop, which ends inside a block.
    let (interpreted, exit) = run(false, 1501);
    let (mut compiled, jit_exit) = run(true, 1501);
    assert_eq!((exit, jit_exit), (Exit::Budget, Exit::Budget));
    assert_eq!(compiled.state, interpreted.state);
    let counts = compiled.jit_counts();
    assert!(counts.chained > 400, "{counts:?}");
    // The rest of it.
    assert_eq!(
        compiled.run(10_000),
        Exit::Trap(Trap::new(Exception::MachineCall, 0))
    );
    assert_eq!(compiled.state.x[10], 1000);
    assert_eq!(compiled.state.instret, 3000);
    let mut bytes = [0u8; 8];
    compiled.memory.read(BASE + 0x2000, &mut bytes).unwrap();
    assert_eq!(u64::from_le_bytes(bytes), 1000);
}

#[test]
fn the_replay_check_holds_on_every_group_and_on_the_programs_above() {
    for (group, count) in [
        (Group::Integer, 120),
        (Group::Memory, 80),
        (Group::Fp, 120),
        (Group::Privileged, 60),
    ] {
        for seed in 0..20 {
            differential_with(group, 0xc8_1000 + seed, count, count as u64 * 6, true)
                .unwrap_or_else(|error| panic!("{error}"));
        }
    }
    // A loop and a store into code, every block replayed twice.
    let words = [
        insn(Addi, 10, 10, 0, 1),
        insn(Sd, 0, 5, 10, 0),
        insn(Blt, 0, 10, 11, -8),
        ECALL,
    ];
    let mut cpu = hart(&words, true);
    cpu.set_jit_check(true);
    cpu.state.x[5] = BASE + 0x2000;
    cpu.state.x[11] = 100;
    assert_eq!(
        cpu.run(10_000),
        Exit::Trap(Trap::new(Exception::MachineCall, 0))
    );
    assert_eq!(cpu.state.x[10], 100);
    assert!(cpu.jit_counts().checked >= 2, "{:?}", cpu.jit_counts());
}

/// The loop of `the_replay_check_holds...` on a hart with an `add` that
/// subtracts in every compiled block.
fn defective(check: bool) -> Cpu<FlatMemory> {
    let words = [
        insn(Addi, 10, 10, 0, 1),
        insn(Add, 12, 12, 10, 0),
        insn(Blt, 0, 10, 11, -8),
        ECALL,
    ];
    let mut cpu = hart(&words, true);
    cpu.seed_jit_defect(JitDefect::AddSubtracts);
    cpu.set_jit_check(check);
    cpu.state.x[11] = 100;
    cpu.run(10_000);
    cpu
}

#[test]
fn the_differential_catches_a_defect_of_the_jit() {
    let compiled = defective(false);
    let mut interpreted = hart(&[], false);
    interpreted.memory = FlatMemory::new(BASE, compiled.memory.bytes().to_vec());
    interpreted.state.x[11] = 100;
    interpreted.run(10_000);
    assert_eq!(interpreted.state.x[12], 5050);
    assert_ne!(compiled.state, interpreted.state);
}

#[test]
#[should_panic(expected = "the replay check of the compiled block")]
fn the_replay_check_catches_a_defect_of_the_jit() {
    defective(true);
}

#[test]
fn a_miss_of_the_jump_cache_is_served_from_the_block_store() {
    // A call and a return in a loop whose `sfence.vma` empties the jump
    // cache at every iteration: the return misses it, and the thunk finds
    // the compiled block after the call.
    const SFENCE_VMA: u32 = 0x1200_0073;
    let words = [
        insn(Addi, 10, 10, 0, 1),
        insn(Jal, 1, 0, 0, 20),
        insn(Addi, 13, 13, 0, 1),
        SFENCE_VMA,
        insn(Blt, 0, 10, 11, -16),
        ECALL,
        insn(Addi, 12, 12, 0, 2),
        insn(Jalr, 0, 1, 0, 0),
    ];
    let run = |jit: bool| {
        let mut cpu = hart(&words, jit);
        cpu.state.x[11] = 200;
        assert_eq!(
            cpu.run(100_000),
            Exit::Trap(Trap::new(Exception::MachineCall, 0))
        );
        cpu
    };
    let (interpreted, compiled) = (run(false), run(true));
    assert_eq!((compiled.state.x[12], compiled.state.x[13]), (400, 200));
    assert_eq!(compiled.state, interpreted.state);
    let counts = compiled.jit_counts();
    assert!(counts.served >= 190, "{counts:?}");
}

#[test]
fn the_fast_tlb_follows_a_new_mapping_after_sfence_vma() {
    // S-mode under Sv39: the code in an identity gigapage, and the page at
    // 0x4000_0000 mapped to `first`, then to `second` by a store into its
    // PTE and `sfence.vma`. The loads of the page are inline over the fast
    // TLB, which must not keep the first mapping.
    const SFENCE_VMA: u32 = 0x1200_0073;
    const ROOT: u64 = BASE + 0x1_0000;
    const L1: u64 = BASE + 0x1_1000;
    const L0: u64 = BASE + 0x1_2000;
    const FIRST: u64 = BASE + 0x2_0000;
    const SECOND: u64 = BASE + 0x2_1000;
    const LEAF: u64 = 0xc7; // V R W A D
    let words = [
        insn(Ld, 10, 5, 0, 0),
        insn(Ld, 10, 5, 0, 0),
        insn(Sd, 0, 6, 7, 0),
        SFENCE_VMA,
        insn(Ld, 11, 5, 0, 0),
        ECALL,
    ];
    let run = |jit: bool| {
        let mut data = vec![0u8; 0x40_0000];
        for (at, word) in words.iter().enumerate() {
            data[at * 4..at * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        let mut put = |address: u64, value: u64| {
            let at = (address - BASE) as usize;
            data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        put(ROOT + 2 * 8, (BASE >> 12) << 10 | LEAF | 0x8); // X
        put(ROOT + 8, (L1 >> 12) << 10 | 1);
        put(L1, (L0 >> 12) << 10 | 1);
        put(L0, (FIRST >> 12) << 10 | LEAF);
        put(FIRST, 0x1111);
        put(SECOND, 0x2222);
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
        cpu.set_jit(jit);
        cpu.set_jit_counting();
        cpu.trap_exits = true;
        cpu.state.pc = BASE;
        cpu.state.privilege = Privilege::Supervisor;
        cpu.state.csr.pmpcfg[0] = 3 << 3 | 7;
        cpu.state.csr.pmpaddr[0] = u64::MAX >> 10;
        cpu.state.csr.satp = 8 << 60 | ROOT >> 12;
        cpu.state.x[5] = 0x4000_0000;
        cpu.state.x[6] = L0;
        cpu.state.x[7] = (SECOND >> 12) << 10 | LEAF;
        assert_eq!(
            cpu.run(100),
            Exit::Trap(Trap::new(Exception::SupervisorCall, 0))
        );
        cpu
    };
    let (interpreted, compiled) = (run(false), run(true));
    assert_eq!(
        (interpreted.state.x[10], interpreted.state.x[11]),
        (0x1111, 0x2222)
    );
    assert_eq!(compiled.state, interpreted.state);
    assert!(
        compiled.jit_counts().inline > 0,
        "{:?}",
        compiled.jit_counts()
    );
}

#[test]
fn the_replay_check_holds_on_a_clock_that_runs() {
    // `time` read inside a block whose clock moves at every read, as the
    // CLINT of a machine does: the checked run and its replay read one
    // value (card C7, the first block of OpenSBI that reads `time`).
    const RDTIME_A3: u32 = 0xc010_26f3;
    let words = [
        insn(Addi, 10, 10, 0, 1),
        RDTIME_A3,
        insn(Add, 12, 12, 13, 0),
        insn(Blt, 0, 10, 11, -12),
        ECALL,
    ];
    let mut cpu = hart(&words, true);
    let clock = std::sync::Arc::new(AtomicU64::new(1000));
    let source = clock.clone();
    assert!(
        cpu.lines
            .set_clock(move || source.fetch_add(1, Ordering::SeqCst))
    );
    cpu.set_jit_check(true);
    cpu.state.x[11] = 100;
    assert_eq!(
        cpu.run(100_000),
        Exit::Trap(Trap::new(Exception::MachineCall, 0))
    );
    assert!(cpu.jit_counts().checked > 0, "{:?}", cpu.jit_counts());
    // The clock still runs after the checked runs.
    assert!(cpu.state.x[13] > 1000);
    let before = cpu.lines.time();
    assert_ne!(cpu.lines.time(), before);
}

/// Phase 3c C2 (H1a, H1d): an AMO, and an `lr` at the head of the block
/// that its retry branch goes to, are calls of compiled code. Nothing of
/// the loop below is a stop, and no block runs in the interpreter.
#[test]
fn the_instructions_of_a_run_inside_compiled_blocks() {
    const DATA: u64 = BASE + 0x2000;
    let words = [
        insn(AmoaddD, 0, 10, 5, 0),
        insn(LrD, 6, 11, 0, 0),
        insn(Addi, 6, 6, 0, 1),
        insn(ScD, 7, 11, 6, 0),
        insn(Bne, 0, 7, 0, -12),
        insn(Addi, 8, 8, 0, -1),
        insn(Bne, 0, 8, 0, -24),
        ECALL,
    ];
    let code = |jit: bool| {
        let mut cpu = hart(&words, jit);
        cpu.state.x[5] = 1;
        cpu.state.x[8] = 100;
        cpu.state.x[10] = DATA;
        cpu.state.x[11] = DATA + 8;
        assert_eq!(
            cpu.run(1_000_000),
            Exit::Trap(Trap::new(Exception::MachineCall, 0)),
            "jit {jit}"
        );
        cpu
    };
    let (mut interpreted, mut compiled) = (code(false), code(true));
    for cpu in [&mut interpreted, &mut compiled] {
        let mut bytes = [0u8; 16];
        cpu.memory.read(DATA, &mut bytes).expect("the data");
        assert_eq!(u64::from_le_bytes(bytes[..8].try_into().unwrap()), 100);
        assert_eq!(u64::from_le_bytes(bytes[8..].try_into().unwrap()), 100);
        let stops: u64 = cpu
            .stats
            .stops_head
            .iter()
            .chain(&cpu.stats.stops_end)
            .sum();
        assert_eq!(stops, 1, "the ecall alone: {}", cpu.jit_line(false));
        assert_eq!(cpu.reservation, None);
    }
    assert_eq!(compiled.state, interpreted.state);
    assert_eq!(
        compiled.stats.interpreted_blocks,
        0,
        "{}",
        compiled.jit_line(false)
    );
    assert!(compiled.jit_counts().runs > 0);
}

/// A store of the hart between its `lr` and its `sc`, to the reserved
/// address itself, keeps the reservation (`invalidate_on_same_hart_store`
/// false): the `sc` succeeds. In compiled code the `lr` sends the stores
/// after it through the thunk (phase 3c C2), as the memory keeps the
/// reservation there.
#[test]
fn a_store_between_lr_and_sc_keeps_the_reservation() {
    const DATA: u64 = BASE + 0x2000;
    let words = [
        insn(LrD, 6, 11, 0, 0),
        insn(Addi, 6, 6, 0, 5),
        insn(Sd, 0, 11, 6, 0),
        insn(ScD, 7, 11, 6, 0),
        insn(Or, 9, 9, 7, 0),
        insn(Addi, 8, 8, 0, -1),
        insn(Bne, 0, 8, 0, -24),
        ECALL,
    ];
    for jit in [false, true] {
        let mut cpu = hart(&words, jit);
        cpu.state.x[8] = 3;
        cpu.state.x[11] = DATA;
        assert_eq!(
            cpu.run(1000),
            Exit::Trap(Trap::new(Exception::MachineCall, 0)),
            "jit {jit}"
        );
        assert_eq!(cpu.state.x[9], 0, "every sc succeeded, jit {jit}");
        let mut bytes = [0u8; 8];
        cpu.memory.read(DATA, &mut bytes).expect("the data");
        assert_eq!(u64::from_le_bytes(bytes), 15, "jit {jit}");
    }
}

/// Phase 3c C2 (H1c): the reads of `mscratch`, `mepc`, `mstatus`,
/// `sstatus` and `sscratch` stay inside their block. `mstatus` and
/// `sstatus` come from the block's own `mstatus`, which the FP move before
/// them made dirty (FS and SD).
#[test]
fn the_reads_of_the_hot_csrs_stay_inside_their_block() {
    let words = [
        csr_read(10, 0x340),
        csr_read(11, 0x341),
        insn(FmvDX, 1, 5, 0, 0),
        csr_read(12, 0x300),
        csr_read(13, 0x100),
        csr_read(14, 0x140),
        ECALL,
    ];
    let code = |jit: bool| {
        let mut cpu = hart(&words, jit);
        cpu.state.x[5] = 7;
        cpu.state.csr.mscratch = 0x1234;
        cpu.state.csr.mepc = 0x5679;
        cpu.state.csr.sscratch = 0xabcd;
        // FS Initial: the FP move may run and makes it Dirty.
        cpu.state.mstatus |= 1 << 13;
        assert_eq!(
            cpu.run(100),
            Exit::Trap(Trap::new(Exception::MachineCall, 0)),
            "jit {jit}"
        );
        cpu
    };
    let (interpreted, compiled) = (code(false), code(true));
    for cpu in [&interpreted, &compiled] {
        let status = cpu.state.mstatus;
        assert_eq!(status >> 13 & 3, 3, "FS Dirty");
        assert_eq!(status >> 63, 1, "SD");
        assert_eq!(
            &cpu.state.x[10..15],
            &[
                0x1234,
                0x5678,
                status,
                status & vmlab_hv_tcg_rv64::csr::mstatus::SSTATUS,
                0xabcd
            ]
        );
        assert_eq!(cpu.state.instret, 6);
        let stops: u64 = cpu
            .stats
            .stops_head
            .iter()
            .chain(&cpu.stats.stops_end)
            .sum();
        assert_eq!(stops, 1, "the ecall alone");
        // One block to the `ecall`.
        assert_eq!(cpu.translations, 1);
    }
    assert_eq!(compiled.state, interpreted.state);
}

/// Phase 3c C4 (DESIGN.md H3, R1, R2): S-mode under Sv39, the code in an
/// identity gigapage at `BASE`, and the physical page `CODE` mapped at the
/// two virtual pages `VA1` and `VA2`. Its code reads its own PC (`auipc`),
/// links (`jal`), takes a branch that falls through, and faults on a load
/// of an address that no table maps.
mod shared_page {
    use super::*;

    const ROOT: u64 = BASE + 0x1_0000;
    const L1: u64 = BASE + 0x1_1000;
    const L0: u64 = BASE + 0x1_2000;
    pub const CODE: u64 = BASE + 0x2_0000;
    pub const VA1: u64 = 0x4000_0000;
    pub const VA2: u64 = 0x4000_7000;
    /// No table maps it: a load page fault.
    pub const UNMAPPED: u64 = 0x6000_0000;
    /// The offset in `CODE` of the instruction that faults.
    pub const FAULT: u64 = 20;
    /// The offset of `addi x12, x12, 1`, which the store of R2 replaces.
    pub const INCREMENT: u64 = 12;

    pub fn hart(jit: bool, check: bool) -> Cpu<FlatMemory> {
        const LEAF_RWX: u64 = 0xcf; // V R W X A D
        const LEAF_RX: u64 = 0x4b; // V R X A
        let code = [
            insn(Auipc, 10, 0, 0, 0),
            insn(Jal, 1, 0, 0, 8),
            insn(Addi, 0, 0, 0, 0),
            insn(Addi, 12, 12, 0, 1),
            insn(Bne, 0, 0, 0, 8),
            insn(Ld, 11, 13, 0, 0),
        ];
        let mut data = vec![0u8; 0x40_0000];
        for (at, word) in code.iter().enumerate() {
            let at = (CODE - BASE) as usize + at * 4;
            data[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
        let mut put = |address: u64, value: u64| {
            let at = (address - BASE) as usize;
            data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        put(ROOT + 2 * 8, (BASE >> 12) << 10 | LEAF_RWX);
        put(ROOT + 8, (L1 >> 12) << 10 | 1);
        put(L1, (L0 >> 12) << 10 | 1);
        put(L0, (CODE >> 12) << 10 | LEAF_RX);
        put(L0 + 7 * 8, (CODE >> 12) << 10 | LEAF_RX);
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
        cpu.set_jit(jit);
        cpu.set_jit_counting();
        cpu.set_jit_check(check);
        cpu.trap_exits = true;
        cpu.state.privilege = Privilege::Supervisor;
        cpu.state.csr.pmpcfg[0] = 3 << 3 | 7;
        cpu.state.csr.pmpaddr[0] = u64::MAX >> 10;
        cpu.state.csr.satp = 8 << 60 | ROOT >> 12;
        cpu
    }

    /// Run the shared code at the virtual page `va` to its fault: the
    /// fault, the PC and the registers report `va`, not the address that
    /// the code was translated at first.
    pub fn run_at(cpu: &mut Cpu<FlatMemory>, va: u64) {
        cpu.state.pc = va;
        cpu.state.x[13] = UNMAPPED;
        assert_eq!(
            cpu.run(1000),
            Exit::Trap(Trap::new(Exception::LoadPage, UNMAPPED)),
            "at {va:#x}"
        );
        assert_eq!(cpu.state.pc, va + FAULT, "the PC of the fault at {va:#x}");
        assert_eq!(cpu.state.x[10], va, "auipc at {va:#x}");
        assert_eq!(cpu.state.x[1], va + 8, "the link of jal at {va:#x}");
    }

    /// Store `word` at `CODE + offset` through the identity mapping, then
    /// `fence.i`, from code at `BASE`.
    pub fn patch(cpu: &mut Cpu<FlatMemory>, offset: u64, word: u32) {
        let stub = [insn(Sw, 0, 5, 6, 0), FENCE_I, ECALL];
        for (at, insn) in stub.iter().enumerate() {
            cpu.memory
                .write(BASE + at as u64 * 4, &insn.to_le_bytes())
                .expect("RAM");
        }
        cpu.state.pc = BASE;
        cpu.state.x[5] = CODE + offset;
        cpu.state.x[6] = u64::from(word);
        assert_eq!(
            cpu.run(100),
            Exit::Trap(Trap::new(Exception::SupervisorCall, 0))
        );
    }
}

#[test]
fn one_physical_page_at_two_addresses_is_translated_once_and_traps_at_each() {
    use shared_page::*;
    // R1: the replay check (O2) compares every compiled block's first runs
    // with the interpreter, the second of them at the other address.
    for (jit, check) in [(false, false), (true, false), (true, true)] {
        let mut cpu = hart(jit, check);
        run_at(&mut cpu, VA1);
        let translations = cpu.translations;
        assert_eq!(cpu.stored_blocks(), 3, "jit {jit}");
        for round in 1..=3 {
            run_at(&mut cpu, VA2);
            run_at(&mut cpu, VA1);
            assert_eq!(cpu.state.x[12], 1 + 2 * round, "jit {jit}");
        }
        // H3b: the blocks of the second address are those of the first.
        assert_eq!(cpu.translations, translations, "jit {jit}");
        assert_eq!(cpu.stored_blocks(), 3, "jit {jit}");
        assert_eq!(cpu.stats.aliases, 0, "jit {jit}");
        if jit {
            let counts = cpu.jit_counts();
            assert_eq!(counts.compiled + counts.refused, 3, "{counts:?}");
            assert!(counts.runs > 0, "{counts:?}");
            if check {
                assert!(counts.checked >= 6, "{counts:?}");
            }
        }
    }
}

#[test]
fn a_write_into_shared_code_drops_its_block_under_every_address() {
    use shared_page::*;
    // R2: the new code runs at both addresses, translated once more.
    let run = |jit: bool| {
        let mut cpu = hart(jit, false);
        run_at(&mut cpu, VA1);
        run_at(&mut cpu, VA2);
        assert_eq!(cpu.state.x[12], 2);
        patch(&mut cpu, INCREMENT, insn(Addi, 12, 12, 0, 16));
        run_at(&mut cpu, VA2);
        assert_eq!(cpu.state.x[12], 18, "jit {jit}: the new code at VA2");
        let translations = cpu.translations;
        run_at(&mut cpu, VA1);
        assert_eq!(cpu.state.x[12], 34, "jit {jit}: the new code at VA1");
        assert_eq!(cpu.translations, translations, "jit {jit}");
        cpu
    };
    let (interpreted, compiled) = (run(false), run(true));
    assert_eq!(compiled.state, interpreted.state);
}
