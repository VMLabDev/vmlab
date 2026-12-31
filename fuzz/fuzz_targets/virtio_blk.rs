//! The virtio-blk device of vmlab-hv (card #2562, finding N2 of
//! `docs/reviews/fuzz-coverage.md`): a script of what its transport hands it
//! over a guest-memory image that holds the rings, with its disk in a memfd.
//! The body is `virtio::block_fuzzing::one`, which the tests of
//! `vmlab-hv-devices` also run over a seeded mutator.
#![no_main]
#![allow(dead_code, unused_imports)]

// The seam of `vmlab-hv-devices` (its traits and `GuestMemory`), the
// shared harness, and the modules the model reads through, compiled by their
// paths under the module paths they have in the crate, whose other modules
// link virglrenderer.
#[path = "../../hv/crates/vmlab-hv-devices/src/seam.rs"]
mod seam;
pub use seam::*;
#[path = "../../hv/crates/vmlab-hv-devices/src/storage_fuzzing.rs"]
mod storage_fuzzing;
#[path = "../../hv/crates/vmlab-hv-devices/src/sync_errors.rs"]
mod sync_errors;
mod virtio {
    // Inside this inline module a path is relative to `fuzz_targets/virtio/`.
    #[path = "../../../hv/crates/vmlab-hv-devices/src/virtio/ring.rs"]
    mod ring;
    pub(crate) use ring::{avail_idx_in_range, restore_queues, used_needs_interrupt};
    #[path = "../../../hv/crates/vmlab-hv-devices/src/virtio/block.rs"]
    pub mod block;
    #[path = "../../../hv/crates/vmlab-hv-devices/src/virtio/block_fuzzing.rs"]
    pub mod block_fuzzing;
}

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| virtio::block_fuzzing::one(data));
