//! Run a flat rv64gc image of `bench/rv64` on the run loop of the new core
//! and time it (card C5, DESIGN.md E3j): the bench backend
//! `interpreter-block` (`bench/micro_rv64.py`).
//!
//! The image is loaded at `BASE` in 16 MiB of RAM, the RAM of `bench/rv64/
//! link.ld`, and runs from its first word in M-mode. It ends with the HTIF
//! exit store, `(code << 1) | 1` to `tohost`, which QEMU's `spike` machine
//! also ends on. The CoreMark image follows the store with an `ecall`, the
//! stop of this core. The loop image follows it with a jump to itself, so
//! the bench gives the loop's exact count as the budget, and the run ends
//! with the budget and the store done.
//!
//! Usage: `rv64_flat IMAGE MAX_INSTRUCTIONS`. It prints one line of JSON:
//! the instructions retired, the seconds, the MIPS, the exit code of the
//! guest and the blocks translated, and with the JIT forms on (card C8, the
//! default unless `VMLAB_HV_JIT` is `0`) the counts of the JIT. The time
//! holds the translation and the compiling of the blocks: nothing is warmed
//! first.

use std::time::Instant;
use vmlab_hv_tcg::{FlatMemory, Memory};
use vmlab_hv_tcg_rv64::{Cpu, Exception, Exit};

/// `bench/rv64/link.ld`: the image at the start of RAM, the stack below
/// 0x80f00000.
const BASE: u64 = 0x8000_0000;
const RAM_BYTES: usize = 16 * 1024 * 1024;
/// `tohost` of `bench/rv64/link.ld`.
const TOHOST: u64 = 0x8000_1000;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [image, limit] = arguments.as_slice() else {
        return Err("usage: rv64_flat IMAGE MAX_INSTRUCTIONS".into());
    };
    let limit: u64 = limit.parse()?;
    let image = std::fs::read(image)?;
    if image.len() > RAM_BYTES {
        return Err(format!("the image is {} bytes, the RAM {RAM_BYTES}", image.len()).into());
    }
    let mut memory = FlatMemory::new(BASE, vec![0; RAM_BYTES]);
    memory.write(BASE, &image)?;
    let mut cpu = Cpu::new(memory);
    cpu.state.pc = BASE;
    // The `ecall` after the exit store ends the run instead of trapping.
    cpu.trap_exits = true;
    let start = Instant::now();
    let exit = cpu.run(limit);
    let seconds = start.elapsed().as_secs_f64();
    let pc = cpu.state.pc;
    let mut bytes = [0u8; 8];
    cpu.memory.read(TOHOST, &mut bytes)?;
    let tohost = u64::from_le_bytes(bytes);
    match exit {
        Exit::Trap(trap) if trap.cause == Exception::MachineCall => {}
        Exit::Budget if tohost != 0 => {}
        Exit::Budget => return Err(format!("instruction limit at PC {pc:#x}").into()),
        other => {
            return Err(format!("the image stopped at PC {pc:#x}: {other:?}").into());
        }
    }
    if tohost & 1 == 0 {
        return Err(format!("tohost {tohost:#x} is not an HTIF exit").into());
    }
    let instructions = cpu.state.instret;
    let jit = cpu.jit_counts();
    println!(
        "{{\"instructions\": {instructions}, \"seconds\": {seconds}, \"mips\": {}, \
         \"exit_code\": {}, \"stop\": \"{}\", \"pc\": {pc}, \"translations\": {}, \
         \"jit\": {}, \"jit_compiled\": {}, \"jit_refused\": {}, \"jit_runs\": {}, \
         \"jit_chained\": {}, \"jit_hits\": {}, \"jit_served\": {}, \"jit_leaves\": {}, \
         \"tlb_accesses\": {}, \"tlb_misses\": {}, \"jit_kicks\": {}, \"jit_checked\": {}}}",
        instructions as f64 / seconds / 1e6,
        tohost >> 1,
        if exit == Exit::Budget {
            "budget"
        } else {
            "ecall"
        },
        cpu.translations,
        cpu.jit(),
        jit.compiled,
        jit.refused,
        jit.runs,
        jit.chained,
        jit.hits,
        jit.served,
        jit.leaves,
        jit.inline + jit.misses,
        jit.misses,
        jit.kicks,
        jit.checked,
    );
    Ok(())
}
