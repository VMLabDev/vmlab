//! The reader of Apple Encrypted Archives (card #3259, phase macos-m1) over
//! an archive from outside the repository: an encrypted image of the user's
//! restore image. The body is `aea::fuzzing::one`, which the tests of
//! `vmlab-hv-firmware` also run for a fixed number of iterations. The first
//! byte of an input chooses a whole archive or patches to a made-up one
//! (`aea/fuzzing.rs`), so the target needs no corpus.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| vmlab_hv_firmware::apple::aea::fuzzing::one(data));
