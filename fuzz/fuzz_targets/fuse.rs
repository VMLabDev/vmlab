//! The FUSE server of vmlab-hv's virtio-fs device over its passthrough file
//! system (card #2467, finding N1 of `docs/reviews/fuzz-coverage.md`): a
//! session of guest requests against a temporary directory. The body is
//! `virtio::fs::fuzzing::one`, which the tests of `vmlab-hv-devices` also run
//! over a seeded mutator.
//!
//! The server, the file system and the body are compiled by their paths,
//! under the module path they have in `vmlab-hv-devices`, whose other modules
//! link virglrenderer. The target touches the host file system: run it only
//! through `scripts/fuzz.sh`, which puts it in a bwrap sandbox.
#![no_main]

#[allow(dead_code, unused_imports)]
mod virtio {
    pub mod fs {
        #[path = "../../../../hv/crates/vmlab-hv-devices/src/virtio/fs/fuse/mod.rs"]
        pub mod fuse;
        #[path = "../../../../hv/crates/vmlab-hv-devices/src/virtio/fs/fuzzing.rs"]
        pub mod fuzzing;
        #[path = "../../../../hv/crates/vmlab-hv-devices/src/virtio/fs/passthrough.rs"]
        pub mod passthrough;
    }
}

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| virtio::fs::fuzzing::one(data));
