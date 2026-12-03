//! The compile threshold of phase 3c H6 (DESIGN.md C7): a block runs in
//! the interpreter until its run `compile_at`, and the JIT compiles it at
//! that run.
use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_rv64::exec::{VM_COMPILE_AT, vm_compile_at};
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit, Trap};

const BASE: u64 = 0x8000_0000;

/// `x7 += 1; x6 -= 1; bne x6, x0, -8`, then `ecall`: the loop is one
/// block, which links to itself once it is compiled.
const PROGRAM: [u32; 4] = [0x0013_8393, 0xfff3_0313, 0xfe03_1ce3, 0x0000_0073];

fn run(jit: bool, compile_at: u32, loops: u64) -> Cpu<FlatMemory> {
    let mut data = vec![0u8; 0x1000];
    for (index, word) in PROGRAM.iter().enumerate() {
        data[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut cpu = Cpu::new(FlatMemory::new(BASE, data));
    cpu.set_jit(jit);
    cpu.set_compile_at(compile_at);
    cpu.trap_exits = true;
    cpu.state.pc = BASE;
    cpu.state.x[6] = loops;
    assert_eq!(
        cpu.run(u64::MAX),
        Exit::Trap(Trap::new(Exception::MachineCall, 0)),
        "jit {jit}, compile at {compile_at}, loops {loops}"
    );
    assert_eq!(cpu.state.x[7], loops, "jit {jit}, compile at {compile_at}");
    cpu
}

#[test]
fn a_block_runs_in_the_interpreter_until_its_run_compile_at() {
    for (compile_at, loops, interpreted, compiles) in [
        // The default: a compile at the first run.
        (1, 20, 0, 1),
        (2, 20, 1, 1),
        (8, 20, 7, 1),
        // Exactly at the threshold: compiled at its last run.
        (8, 8, 7, 1),
        // Fewer runs than the threshold: never compiled.
        (8, 5, 5, 0),
    ] {
        let cpu = run(true, compile_at, loops);
        let what = format!("compile at {compile_at}, loops {loops}");
        assert_eq!(cpu.stats.interpreted_blocks, interpreted, "{what}");
        assert_eq!(
            cpu.stats.interpreted_instructions,
            3 * interpreted,
            "{what}"
        );
        assert_eq!(cpu.stats.compiles, compiles, "{what}");
        assert_eq!(cpu.jit_counts().compiled, compiles, "{what}");
    }
}

#[test]
fn a_cpu_compiles_at_the_first_run_and_a_vm_at_its_threshold() {
    let mut cpu = Cpu::new(FlatMemory::new(BASE, vec![0u8; 0x1000]));
    assert_eq!(cpu.compile_at(), 1);
    if std::env::var_os("VMLAB_HV_RV64_COMPILE_AT").is_none() {
        assert_eq!(vm_compile_at(), VM_COMPILE_AT);
    }
    cpu.set_compile_at(0);
    assert_eq!(cpu.compile_at(), 1);
    cpu.set_compile_at(10);
    assert_eq!(cpu.compile_at(), 10);
}

#[test]
fn with_the_jit_off_the_threshold_changes_nothing() {
    for compile_at in [1, 8] {
        let cpu = run(false, compile_at, 20);
        assert_eq!(cpu.stats.interpreted_blocks, 20, "compile at {compile_at}");
        assert_eq!(cpu.stats.compiles, 0, "compile at {compile_at}");
    }
}
