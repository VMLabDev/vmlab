//! The texture readers of the M1's GPU model (card GZ10 of phase asahi
//! GS1, GR8): the texture, sampler and border descriptors, the layouts of
//! GF16 and their conversion, the ETC2 and EAC decoder, the ASTC LDR
//! decoder (GH15), and the sparse
//! page table of GZ27. The body is
//! `agx::texture_fuzzing::one`, which the tests of `vmlab-hv-devices` also
//! run for a fixed number of iterations.
#![no_main]

use vmlab_hv_devices::apple::agx::{astc, etc, miptree, sparse, texture};

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/texture_fuzzing.rs"]
mod texture_fuzzing;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = texture_fuzzing::one(data);
});
