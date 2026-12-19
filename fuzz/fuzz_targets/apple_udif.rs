//! The UDIF reader (card MC12-u, phase macos-m1) over an image from outside
//! the repository: the restore image's `OS` member. The body is
//! `udif::fuzzing::one`, which the tests of `vmlab-hv-firmware` also run for
//! a fixed number of iterations. The first byte of an input chooses a whole
//! image or patches to the made-up one (`udif/fuzzing.rs`), so the target
//! needs no corpus.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/apfs/mod.rs"]
mod apfs;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/im4p.rs"]
mod im4p;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/lzbitmap.rs"]
mod lzbitmap;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/lzfse.rs"]
mod lzfse;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/testing.rs"]
mod testing;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/udif.rs"]
mod udif;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| udif::fuzzing::one(data));
