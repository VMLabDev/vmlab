//! The helpers of the lifters (DESIGN.md G1, G3c): work that a lifter does
//! not express in scalar operations, as pure helper calls of the typed IR.
//! Card C3 holds the FP helpers (`fp`). The AMOs and the CSR accesses come
//! with cards C2 and C4. Card C8 adds `TIME`, the read of `time` inside a
//! block (G7c).

pub mod fp;

use crate::trap::Lines;
use vmlab_hv_tcg_ir::native::{Effects, Helper, HelperFn};

/// A read of `time` that does not end its block (G7c, G8d): the arguments
/// are the address of the lines of the hart (`Lines::clock_address`) and
/// the PC of the instruction, which only keeps two reads of one block apart
/// in the graph, which merges equal calls.
pub static TIME: Helper = Helper {
    name: "rv64_time",
    args: 2,
    results: 1,
    effects: Effects::NONE,
    function: HelperFn::Pure(time),
};

fn time(args: &[u128]) -> u128 {
    let lines = args[0] as usize as *const Lines;
    // SAFETY: the lifter passes the address of the lines of the CPU that
    // translates the block (`Builder::time`), and the CPU drops the block
    // before it drops or replaces those lines (`Cpu::run`). `Lines::time`
    // reads the clock that the machine gave (`set_clock`), else the stored
    // value, as the interpreter's read does.
    u128::from(unsafe { &*lines }.time())
}
