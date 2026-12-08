//! The walk of a compute job's CDM stream in the M1's GPU model (card GZ14
//! of phase asahi GS2, GR8): its launches in the three modes, barriers,
//! links and returns, and the grid of each launch with its indirect words.
//! The body is `agx::cdm_fuzzing::one`, which the tests of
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
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/cdm.rs"]
mod cdm;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/cdm_fuzzing.rs"]
mod cdm_fuzzing;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = cdm_fuzzing::one(data);
});
