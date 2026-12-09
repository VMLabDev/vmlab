//! The reader of a probe's set in the M1's GPU model (card GZ24b of phase
//! asahi GS3, GR21): the buffer a probe draw of a texture at a computed
//! offset wrote, which the guest's program fills, read back as the keys of
//! a draw's table. The body is `agx::probe_set_fuzzing::one`, which the
//! tests of `vmlab-hv-devices` also run for a fixed number of iterations.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/probe_set.rs"]
mod probe_set;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/probe_set_fuzzing.rs"]
mod probe_set_fuzzing;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = probe_set_fuzzing::one(data);
});
