//! The readers of the M1's GPU firmware model (card GZ3 of phase asahi
//! GS1, GR8): the init data, the pipe channels, the work queues, the
//! commands and their microsequences, the flush requests and the event
//! channel, over guest memory that the guest's driver writes. The body is
//! `vmlab_hv_devices::apple::agx::fuzzing::one`, reached through the crate,
//! which cargo-fuzz builds with `--cfg fuzzing`; the tests of
//! `vmlab-hv-devices` also run it for a fixed number of iterations. An input's
//! bytes are written over a job that the driver's script laid out, by the
//! interface of 13.5 or of 27.3.1.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    vmlab_hv_devices::apple::agx::fuzzing::one(data);
});
