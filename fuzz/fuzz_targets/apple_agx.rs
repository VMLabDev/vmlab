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

// `fuzzing.rs` also holds the body of `apple_agx_shaders`, which reads
// through `background.rs` and `target.rs`.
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

fuzz_target!(|data: &[u8]| fuzzing::one(data));
