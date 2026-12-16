//! The vmstate stream of vmlab-hv (card #2594, finding N4 of
//! `docs/reviews/fuzz-coverage.md`): the machine state a template or a disk
//! image carries in the vmstate area of its qcow2. The body is
//! `snapshot::format::fuzzing::one`, which the tests of `vmlab-hv-vmm` also
//! run over a seeded mutator.
#![no_main]

// The format compiled by its path: the rest of `vmlab-hv-vmm` needs KVM and
// the device models.
#[allow(dead_code, unused_imports)]
#[path = "../../hv/crates/vmlab-hv-vmm/src/snapshot/format.rs"]
mod format;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| format::fuzzing::one(data));
