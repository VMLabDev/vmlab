//! The reader and the checker of an APFS container (card #1714, phase
//! macos-m1 MC12a, AW12), over a container that comes from outside the
//! repository: the user's restore image, and later the disk that the
//! template build composes. The body is `fuzzing::one`, which the tests of
//! `vmlab-hv-firmware` also run for a fixed number of iterations. The first
//! byte of an input chooses a raw container or patches to the made-up one
//! (`apfs/fuzzing.rs`), so the target needs no corpus.
#![no_main]

use libfuzzer_sys::fuzz_target;
use vmlab_hv_firmware::apple::apfs;

fuzz_target!(|data: &[u8]| apfs::fuzzing::one(data));
