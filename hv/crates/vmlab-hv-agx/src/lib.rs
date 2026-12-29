//! The shader translator of the asahi GPU model (GS1 GP-c,
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`): AGX machine code, as Mesa's
//! `asahi` compiler writes it, to SPIR-V for the host Vulkan.
//!
//! This crate holds the first slices for straight code (GZ6):
//!
//! - [`isa`]: slice 1, the instruction table and the typed form of a
//!   decoded instruction, for the instructions of the background and
//!   end-of-tile programs;
//! - [`program`]: slice 2 for straight code, a binary as its preamble and
//!   main program;
//! - [`translate`]: the typed form to SPIR-V, with `st_tile` and the
//!   uniform words, through the module builder of [`spirv`];
//! - [`exec`]: an executor of the emitted SPIR-V for one invocation, which
//!   the harness of GD5 (`tests/bg_eot.rs`) checks results with where no
//!   Vulkan driver may be taken.
//!
//! Card #3483 adds [`calls`]: a program that calls functions as one that
//! holds them in the place of their calls.
//!
//! GZ14b adds the kernels of a CDM launch without barriers
//! (`translate::Stage::Kernel`) and [`exec::dispatch`], which runs a grid of
//! invocations against one device memory (`tests/cs.rs`, GD16).
//!
//! The harness's corpus is made by `hv/scripts/agx-oracle.sh` from Mesa's
//! compiler at the pin of GW2. Asahi and Mesa sources were read for facts
//! (D3); nothing of them is copied.

pub mod calls;
pub mod exec;
mod ids;
pub mod isa;
pub mod program;
mod shorten;
pub mod spirv;
pub mod translate;
