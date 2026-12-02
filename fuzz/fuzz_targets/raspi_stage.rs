//! The firmware stage of a Raspberry Pi (card #1525): `config.txt`, the FAT
//! reader, the kernel forms, the device tree and the `dtoverlay` and
//! `dtparam` edits, over input the guest can write to its SD card before a
//! reset. The body is `raspi::fuzzing::one`, which the tests of
//! `vmlab-hv-firmware` also run for a fixed number of iterations.
#![no_main]

#[allow(dead_code, unused_imports)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/raspi/mod.rs"]
mod raspi;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| raspi::fuzzing::one(data));
