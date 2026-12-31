//! The UDIF reader (card MC12-u, phase macos-m1) over an image from outside
//! the repository: the restore image's `OS` member. The body is
//! `udif::fuzzing::one`, which the tests of `vmlab-hv-firmware` also run for
//! a fixed number of iterations. The first byte of an input chooses a whole
//! image or patches to the made-up one (`udif/fuzzing.rs`), so the target
//! needs no corpus.
#![no_main]

use libfuzzer_sys::fuzz_target;
use vmlab_hv_firmware::apple::udif;

fuzz_target!(|data: &[u8]| udif::fuzzing::one(data));
