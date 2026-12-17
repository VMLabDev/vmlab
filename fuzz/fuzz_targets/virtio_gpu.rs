//! The virtio-gpu device of vmlab-hv in its 2D mode (card #2638, finding N2 of `docs/reviews/fuzz-coverage.md`): a
//! script of register writes over a guest-memory image. The body is
//! `vmlab_hv_devices::virtio::gpu::fuzzing::one`, reached through the crate,
//! which cargo-fuzz builds with `--cfg fuzzing`; the tests of
//! `vmlab-hv-devices` also run it over a seeded mutator.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| vmlab_hv_devices::virtio::gpu::fuzzing::one(data));
