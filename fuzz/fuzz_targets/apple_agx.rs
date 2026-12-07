//! The readers of the M1's GPU firmware model (card GZ3 of phase asahi
//! GS1, GR8): the init data, the pipe channels, the work queues, the
//! commands and their microsequences, the flush requests and the event
//! channel, over guest memory that the guest's driver writes. The body is
//! `agx::fuzzing::one`, which the tests of `vmlab-hv-devices` also run for
//! a fixed number of iterations: an input's bytes are written over a render
//! job that the driver's script laid out.
#![no_main]

/// The guest memory of the device models, with no dirty bitmap.
pub type GuestMemory = vm_memory::GuestMemoryMmap<()>;

#[allow(dead_code)]
mod agx {
    #[path = "../../../hv/crates/vmlab-hv-devices/src/apple/agx/fuzzing.rs"]
    pub mod fuzzing;
    #[path = "../../../hv/crates/vmlab-hv-devices/src/apple/agx/initdata.rs"]
    pub mod initdata;
    #[path = "../../../hv/crates/vmlab-hv-devices/src/apple/agx/queue.rs"]
    pub mod queue;
    #[path = "../../../hv/crates/vmlab-hv-devices/src/apple/agx/uat.rs"]
    pub mod uat;
}

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| agx::fuzzing::one(data));
