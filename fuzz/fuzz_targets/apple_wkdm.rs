//! The compressed pages of the Apple M1's `wkdmd` (card #3485): what a guest
//! puts into the data that the instruction expands. The body is
//! `wkdm::fuzzing::one`, which the tests of `vmlab-hv-tcg-aarch64` also run
//! for a fixed number of iterations. It needs no corpus.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-tcg-aarch64/src/wkdm.rs"]
mod wkdm;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| wkdm::fuzzing::one(data));
