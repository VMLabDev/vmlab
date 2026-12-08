//! The readers of the command stream in the M1's GPU model (card GZ7 of
//! phase asahi GS1, GR8): the table of the 84 structures of the command
//! stream and the walk of a vertex job's VDM stream, with its PPP records,
//! links and draws. The body is `agx::vdm_fuzzing::one`, which the tests of
//! `vmlab-hv-devices` also run for a fixed number of iterations.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/cmdbuf.rs"]
mod cmdbuf;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/cmdbuf_table.rs"]
mod cmdbuf_table;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/vdm.rs"]
mod vdm;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/vdm_fuzzing.rs"]
mod vdm_fuzzing;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = vdm_fuzzing::one(data);
});
