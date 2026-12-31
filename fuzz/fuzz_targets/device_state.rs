//! What a vmstate stream hands the device models of vmlab-hv (card #2594,
//! finding N4 of `docs/reviews/fuzz-coverage.md`): a section restored into
//! one model, then a script of register accesses into the restored model,
//! over a guest-memory image. The body is `state_fuzzing::one`, which the
//! tests of `vmlab-hv-devices` also run over a seeded mutator.
#![no_main]
#![allow(dead_code, unused_imports)]

// The seam of `vmlab-hv-devices` (its traits and `GuestMemory`), the
// shared harness, and the models with the modules they read through,
// compiled by their paths under the module paths they have in the crate,
// whose other modules link virglrenderer.
#[path = "../../hv/crates/vmlab-hv-devices/src/seam.rs"]
mod seam;
pub use seam::*;
#[path = "../../hv/crates/vmlab-hv-devices/src/ahci/mod.rs"]
mod ahci;
#[path = "../../hv/crates/vmlab-hv-devices/src/applesmc.rs"]
mod applesmc;
#[path = "../../hv/crates/vmlab-hv-devices/src/ata/mod.rs"]
mod ata;
#[path = "../../hv/crates/vmlab-hv-devices/src/chipset/mod.rs"]
mod chipset;
#[path = "../../hv/crates/vmlab-hv-devices/src/floppy/mod.rs"]
mod floppy;
#[path = "../../hv/crates/vmlab-hv-devices/src/ide/mod.rs"]
mod ide;
#[path = "../../hv/crates/vmlab-hv-devices/src/nvme/mod.rs"]
mod nvme;
#[path = "../../hv/crates/vmlab-hv-devices/src/serial.rs"]
mod serial;
#[path = "../../hv/crates/vmlab-hv-devices/src/serial_listener.rs"]
mod serial_listener;
#[path = "../../hv/crates/vmlab-hv-devices/src/state_fuzzing.rs"]
mod state_fuzzing;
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
}

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| state_fuzzing::one(data));
