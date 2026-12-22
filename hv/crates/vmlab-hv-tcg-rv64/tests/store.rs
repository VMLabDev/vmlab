//! The bounded block store of phase 3c card C5 (DESIGN.md H4a) inside
//! `just ci::check`: a program of more blocks than the budget holds runs to
//! the same state as without a bound, on the interpreter, with the JIT and
//! with the JIT and its replay check (O2); the store stays under twice its
//! budget; and a block that runs in every window between two turns is
//! translated once, while the blocks that did not run go.
use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_rv64::decode::Mnemonic::{self, *};
use vmlab_hv_tcg_rv64::oracle::stream::encode;
use vmlab_hv_tcg_rv64::{Cpu, DEFAULT_STORE_BUDGET, Exception, Exit, Trap};

const BASE: u64 = 0x8000_0000;
const ECALL: u32 = 0x0000_0073;
/// The cold blocks of one pass, two to a call of the hot block.
const CALLS: usize = 500;
/// The passes over the cold blocks.
const PASSES: i64 = 3;

fn insn(m: Mnemonic, rd: u8, rs1: u8, rs2: u8, imm: i64) -> u32 {
    encode(m, rd, rs1, rs2, imm).expect("an encoding")
}

/// `PASSES` passes over `CALLS` places that each call the one hot block
/// (`jal ra, hot`) and go on to the next (`jal x0, +4`): two cold blocks
/// each, and the hot block adds one to `x12`. Then an `ecall`.
fn program() -> Vec<u32> {
    let mut words = vec![insn(Addi, 11, 0, 0, PASSES)];
    let calls_at = words.len();
    let tail_at = calls_at + 2 * CALLS;
    let hot_at = tail_at + 3;
    for call in 0..CALLS {
        let at = calls_at + 2 * call;
        words.push(insn(Jal, 1, 0, 0, (hot_at as i64 - at as i64) * 4));
        words.push(insn(Jal, 0, 0, 0, 4));
    }
    // tail: one pass less, back to the first call, else the end.
    words.push(insn(Addi, 11, 11, 0, -1));
    words.push(insn(
        Bne,
        0,
        11,
        0,
        (calls_at as i64 - (tail_at as i64 + 1)) * 4,
    ));
    words.push(ECALL);
    assert_eq!(words.len(), hot_at);
    words.push(insn(Addi, 12, 12, 0, 1));
    words.push(insn(Jalr, 0, 1, 0, 0));
    words
}

fn hart(jit: bool, check: bool, budget: Option<usize>) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; 0x4000];
    for (at, word) in program().iter().enumerate() {
        data[at * 4..at * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
    cpu.set_jit(jit);
    cpu.set_jit_check(check);
    if let Some(budget) = budget {
        cpu.set_store_budget(budget);
    }
    cpu.state.pc = BASE;
    cpu.trap_exits = true;
    cpu
}

fn run(cpu: &mut Cpu<FlatMemory>) {
    assert_eq!(
        cpu.run(10_000_000),
        Exit::Trap(Trap::new(Exception::MachineCall, 0))
    );
    assert_eq!(cpu.state.x[12], CALLS as u64 * PASSES as u64);
}

#[test]
fn the_default_budget_bounds_a_store_of_hundreds_of_megabytes() {
    // The default holds the 0.66 M blocks of a Debian boot of C4 in two
    // generations, and no more than twice the budget.
    assert_eq!(DEFAULT_STORE_BUDGET, 256 << 20);
    let cpu = hart(false, false, None);
    assert_eq!(cpu.store_budget(), DEFAULT_STORE_BUDGET);
}

#[test]
fn a_bounded_store_runs_to_the_same_state_and_stays_under_its_bound() {
    let mut unbounded = hart(false, false, None);
    run(&mut unbounded);
    assert_eq!(unbounded.store_turns(), 0);
    let blocks = unbounded.stored_blocks();
    assert!(blocks >= 2 * CALLS, "{blocks} blocks");
    let block = unbounded.stored_bytes() / blocks;
    // A young generation of about forty blocks: the store turns every
    // twenty calls or so.
    let budget = 40 * block;
    for (jit, check) in [(false, false), (true, false), (true, true)] {
        let mut cpu = hart(jit, check, Some(budget));
        run(&mut cpu);
        let mode = format!("jit {jit}, check {check}");
        assert_eq!(cpu.state, unbounded.state, "{mode}");
        assert!(
            cpu.store_turns() >= 20,
            "{mode}: {} turns",
            cpu.store_turns()
        );
        // Twice the budget, and the block that turned it.
        assert!(
            cpu.stored_bytes() <= 2 * budget + 4 * block,
            "{mode}: {} bytes in the store",
            cpu.stored_bytes()
        );
        assert!(cpu.stored_blocks() < blocks / 4, "{mode}");
        // The hot block runs in every window: it is translated once. The
        // cold blocks of a pass left before the next pass came back to
        // them. Without the blocks used since the last turn kept, the hot
        // block would be translated again after every second turn.
        let cold = 2 * CALLS as u64 * PASSES as u64;
        let translations = cpu.translations;
        assert!(
            translations >= cold && translations <= cold + 8,
            "{mode}: {translations} translations, {cold} cold, {} turns",
            cpu.store_turns()
        );
        if jit {
            let counts = cpu.jit_counts();
            assert!(counts.runs > 0, "{mode}: {counts:?}");
            if check {
                assert!(counts.checked > 0, "{mode}: {counts:?}");
            }
        }
        // The JIT line names the store.
        assert!(
            cpu.jit_line(false).contains(&format!(
                "store: {} blocks, {} MB, {} turns; ",
                cpu.stored_blocks(),
                cpu.stored_bytes() >> 20,
                cpu.store_turns()
            )),
            "{mode}"
        );
    }
}

/// Card #2967: a block leaves the store a while after the turn that dropped
/// it, and links to it can last until then. For each reason that drops a
/// block, no link and no entry of the jump cache leads to one that left.
#[test]
fn compiled_code_never_leads_to_a_block_that_left_the_store() {
    let unbounded = {
        let mut cpu = hart(true, false, None);
        run(&mut cpu);
        cpu
    };
    let block = unbounded.stored_bytes() / unbounded.stored_blocks();
    let mut cpu = hart(true, false, Some(block * 40));
    let (mut steps, mut cut_later, mut most) = (0u64, 0, 0);
    loop {
        let before = (cpu.store_turns(), cpu.jit_counts(), cpu.translations);
        let exit = cpu.run(4);
        assert_eq!(cpu.dangling_code(), 0, "step {steps}");
        let counts = cpu.jit_counts();
        if cpu.store_turns() == before.0 && counts.epochs == before.1.epochs {
            cut_later += counts.unlinks - before.1.unlinks;
        }
        most = most.max(counts.unlinks - before.1.unlinks);
        if exit != Exit::Budget {
            break;
        }
        steps += 1;
        // The code of the first calls and of the hot block is written again
        // with the bytes that it holds, and every block is dropped once.
        if steps.is_multiple_of(701) {
            let hot = 4 * (program().len() as u64 - 2);
            for at in [4, 8, 12, hot] {
                let word = program()[at as usize / 4].to_le_bytes();
                cpu.memory.write(BASE + at, &word).expect("in the memory");
            }
        }
        if steps == 1000 {
            cpu.flush();
            assert_eq!((cpu.stored_blocks(), cpu.dangling_code()), (0, 0));
        }
    }
    assert_eq!(cpu.state.x[12], CALLS as u64 * PASSES as u64);
    assert!(cpu.store_turns() >= 20, "{} turns", cpu.store_turns());
    let counts = cpu.jit_counts();
    assert!(counts.epochs >= 2, "{counts:?}");
    assert!(cut_later > 100, "{cut_later} links cut after a turn");
    assert!(most <= 4 * (64 + 40), "{most} links cut in one step");
}

#[test]
fn a_store_without_a_turn_translates_each_block_once() {
    // The budget holds the whole program: nothing leaves, and a second run
    // translates nothing.
    for jit in [false, true] {
        let mut cpu = hart(jit, false, Some(64 << 20));
        run(&mut cpu);
        let translations = cpu.translations;
        assert_eq!(cpu.store_turns(), 0);
        cpu.state.pc = BASE;
        cpu.state.x[12] = 0;
        run(&mut cpu);
        assert_eq!(cpu.translations, translations, "jit {jit}");
    }
}

/// The longest stop of the hart where the store turns, at the default
/// budget (card #2948). Between two turns a hot set runs again, so a turn
/// has blocks to keep and blocks to drop: a third of the budget, which the
/// store keeps whole, and four fifths, which is more than it keeps.
#[test]
#[ignore = "a measurement, of a release build: it takes 1 GiB of RAM"]
fn the_longest_stop_of_a_turn() {
    use std::time::{Duration, Instant};
    /// The blocks of the program, five instructions each.
    const BLOCKS: usize = 1_200_000;
    const TURNS: u64 = 5;
    let mut data = Vec::with_capacity(BLOCKS * 20);
    for n in 0..BLOCKS as i64 {
        for word in [
            insn(Addi, 11, 11, 0, n % 1000),
            insn(Add, 12, 12, 11, 0),
            insn(Xor, 13, 12, 11, 0),
            insn(Sub, 14, 13, 12, 0),
            insn(Jal, 0, 0, 0, 4),
        ] {
            data.extend_from_slice(&word.to_le_bytes());
        }
    }
    for (jit, percent) in [(false, 33), (false, 80), (true, 33), (true, 80)] {
        let mut cpu = Cpu::new(FlatMemory::new(BASE, data.clone()));
        cpu.set_jit(jit);
        let mut turns = Vec::new();
        let mut others = Duration::ZERO;
        let mut step = |cpu: &mut Cpu<FlatMemory>, block: usize| {
            cpu.state.pc = BASE + block as u64 * 20;
            let before = cpu.store_turns();
            let started = Instant::now();
            assert_eq!(cpu.run(5), Exit::Budget);
            let took = started.elapsed();
            if cpu.store_turns() > before {
                turns.push((took, cpu.stored_blocks()));
            } else {
                others = others.max(took);
            }
        };
        step(&mut cpu, 0);
        let hot = cpu.store_budget() / cpu.stored_bytes() * percent / 100;
        let mut cold = hot;
        while cpu.store_turns() < TURNS {
            let turn = cpu.store_turns();
            for block in 0..hot {
                step(&mut cpu, block);
            }
            while cpu.store_turns() == turn {
                step(&mut cpu, cold);
                cold += 1;
            }
        }
        println!(
            "jit {jit}: hot {percent}%, {hot} blocks, longest other step {others:?}, turns {turns:?}"
        );
    }
}
