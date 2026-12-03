//! The helpers of the lifters (DESIGN.md G1, G3c): work that a lifter does
//! not express in scalar operations, as pure helper calls of the typed IR.
//! Card C3 holds the FP helpers (`fp`). The AMOs and the CSR accesses come
//! with cards C2 and C4. Card C8 adds `TIME`, the read of `time` inside a
//! block (G7c). Phase 3c C2 adds two ordered helpers that the lowering of
//! `exec` turns into effects of the block (H1b, H1c): `FENCE` and
//! `CSR_READ`.

pub mod fp;

use crate::state::State;
use crate::trap::Lines;
use vmlab_hv_tcg_ir::native::{Effects, Helper, HelperFn};

/// A `fence` that orders earlier stores before later loads (phase 3c C2,
/// H1b): a full fence of the host, inside the block. An x86 host keeps its
/// own stores in a store buffer past later loads, so the guest's half of a
/// handshake with a device thread (the event index of a virtio ring, C10)
/// needs it. Compiled code makes it an `mfence`.
pub static FENCE: Helper = Helper {
    name: "rv64_fence",
    args: 0,
    results: 0,
    effects: Effects::NONE,
    function: HelperFn::Ordered(fence),
};

fn fence(_: &mut dyn std::any::Any, _: &[u128], _: &mut [u128]) {
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
}

/// A read of the CSR whose number is the argument, which the context of
/// the block may read and which nothing inside a block changes (phase 3c
/// C2, H1c; `lift::csr_in_block`): the CSR writes and the traps that change
/// it end their block. The context is the `State` of the hart.
pub static CSR_READ: Helper = Helper {
    name: "rv64_csr_read",
    args: 1,
    results: 1,
    effects: Effects::NONE,
    function: HelperFn::Ordered(csr_read),
};

fn csr_read(context: &mut dyn std::any::Any, args: &[u128], results: &mut [u128]) {
    let state = context
        .downcast_ref::<State>()
        .expect("the state of the hart");
    results[0] = u128::from(crate::csr::read(state, args[0] as u16, 0));
}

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
