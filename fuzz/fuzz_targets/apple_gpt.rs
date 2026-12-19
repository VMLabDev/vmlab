//! The GPT reader over raw disks and mutations of a disk from the APFS writer.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/apfs/mod.rs"]
mod apfs;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/im4p.rs"]
mod im4p;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/lzbitmap.rs"]
mod lzbitmap;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/lzfse.rs"]
mod lzfse;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/testing.rs"]
mod testing;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/udif.rs"]
mod udif;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| apfs::write::gpt::fuzzing::one(data));
