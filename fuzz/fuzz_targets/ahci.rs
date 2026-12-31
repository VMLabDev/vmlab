//! The AHCI controller of vmlab-hv (card #2562, finding N2 of
//! `docs/reviews/fuzz-coverage.md`): a script of register writes over a
//! guest-memory image, with its disks in memfds. The body is
//! `ahci::fuzzing::one`, which the tests of `vmlab-hv-devices` also run over
//! a seeded mutator.
#![no_main]
#![allow(dead_code, unused_imports)]

// The seam of `vmlab-hv-devices` (its traits and `GuestMemory`), the
// shared harness, and the modules the model reads through, compiled by their
// paths under the module paths they have in the crate, whose other modules
// link virglrenderer.
#[path = "../../hv/crates/vmlab-hv-devices/src/seam.rs"]
mod seam;
pub use seam::*;
#[path = "../../hv/crates/vmlab-hv-devices/src/ahci/mod.rs"]
mod ahci;
#[path = "../../hv/crates/vmlab-hv-devices/src/ata/mod.rs"]
mod ata;
#[path = "../../hv/crates/vmlab-hv-devices/src/ahci/fuzzing.rs"]
mod body;
#[path = "../../hv/crates/vmlab-hv-devices/src/storage_fuzzing.rs"]
mod storage_fuzzing;
#[path = "../../hv/crates/vmlab-hv-devices/src/sync_errors.rs"]
mod sync_errors;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| body::one(data));
