//! The FUSE server, the passthrough file system and the body of `fuse`,
//! compiled by their paths under the module path they have in
//! `vmlab-hv-devices`, whose other modules link virglrenderer.
#![allow(dead_code, unused_imports)]

#[path = "../../../../hv/crates/vmlab-hv-devices/src/virtio/fs/fuse/mod.rs"]
pub mod fuse;
#[path = "../../../../hv/crates/vmlab-hv-devices/src/virtio/fs/fuzzing.rs"]
pub mod fuzzing;
#[path = "../../../../hv/crates/vmlab-hv-devices/src/virtio/fs/passthrough.rs"]
pub mod passthrough;
