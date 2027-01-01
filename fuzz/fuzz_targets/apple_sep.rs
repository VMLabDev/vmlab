//! The requests of the key store of the Apple M1's SEP (card #3044, phase
//! macos-m1): what a guest puts into the endpoint's input buffer, with the
//! size of the message and the length of the buffer. The body is
//! `sep::fuzzing::one`, which the tests of `vmlab-hv-devices` also run for a
//! fixed number of iterations. It needs no corpus.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/sep/fuzzing.rs"]
mod fuzzing;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/sep/credentials.rs"]
mod credentials;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/sep/key_bags.rs"]
mod key_bags;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/sep/key_store.rs"]
mod key_store;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = fuzzing::one(data);
    fuzzing::key_bags(data);
    fuzzing::contexts(data);
    fuzzing::users(data);
    fuzzing::session_file(data);
});
