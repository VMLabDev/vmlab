//! The GPT reader over raw disks and mutations of a disk from the APFS writer.
#![no_main]

use libfuzzer_sys::fuzz_target;
use vmlab_hv_firmware::apple::apfs;

fuzz_target!(|data: &[u8]| apfs::write::gpt::fuzzing::one(data));
