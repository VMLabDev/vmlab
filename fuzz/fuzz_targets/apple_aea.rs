//! The reader of Apple Encrypted Archives (card #3259, phase macos-m1) over
//! an archive from outside the repository: an encrypted image of the user's
//! restore image. The body is `aea::fuzzing::one`, which the tests of
//! `vmlab-hv-firmware` also run for a fixed number of iterations. The first
//! byte of an input chooses a whole archive or patches to a made-up one
//! (`aea/fuzzing.rs`), so the target needs no corpus.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/aea.rs"]
mod aea;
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

fuzz_target!(|data: &[u8]| aea::fuzzing::one(data));
