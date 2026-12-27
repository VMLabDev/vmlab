//! The readers of the guest's shader programs in the M1's GPU model (card
//! GZ6 of phase asahi GS1, GR8): the USC word lists of a fragment job's
//! background and end-of-tile programs, the decoder of straight code and
//! the translation to SPIR-V (`vmlab-hv-agx`), as the renderer runs them
//! before it opens a device. The body is
//! `vmlab_hv_devices::apple::agx::fuzzing::shaders`, reached through the
//! crate, which cargo-fuzz builds with `--cfg fuzzing`; the tests of
//! `vmlab-hv-devices` also run it for a fixed number of iterations.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    vmlab_hv_devices::apple::agx::fuzzing::shaders(data);
});
