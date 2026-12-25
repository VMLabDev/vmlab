//! The readers of the guest's shader programs in the M1's GPU model (card
//! GZ6 of phase asahi GS1, GR8): the USC word lists of a fragment job's
//! background and end-of-tile programs, the decoder of straight code and
//! the translation to SPIR-V (`vmlab-hv-agx`), as the renderer runs them
//! before it opens a device. The body is `agx::fuzzing::shaders`, which the
//! tests of `vmlab-hv-devices` also run for a fixed number of iterations.
#![no_main]

/// The guest memory of the device models, with no dirty bitmap.
pub type GuestMemory = vm_memory::GuestMemoryMmap<()>;

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/background.rs"]
mod background;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/fuzzing.rs"]
mod fuzzing;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/initdata.rs"]
mod initdata;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/queue.rs"]
mod queue;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/target.rs"]
mod target;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/thread.rs"]
mod thread;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-devices/src/apple/agx/uat.rs"]
mod uat;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    fuzzing::shaders(data);
});
