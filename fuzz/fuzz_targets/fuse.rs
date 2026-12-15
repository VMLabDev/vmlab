//! The FUSE server of vmlab-hv's virtio-fs device over its passthrough file
//! system (card #2467, finding N1 of `docs/reviews/fuzz-coverage.md`): a
//! session of guest requests against a temporary directory. The body is
//! `virtio::fs::fuzzing::one`, which the tests of `vmlab-hv-devices` also run
//! over a seeded mutator.
//!
//! The server, the file system and the body are compiled by their paths
//! (`virtio/fs/mod.rs`). The target touches the host file system: run it only
//! through `scripts/fuzz.sh`, which puts it in a bwrap sandbox.
#![no_main]

mod virtio;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| virtio::fs::fuzzing::one(data));
