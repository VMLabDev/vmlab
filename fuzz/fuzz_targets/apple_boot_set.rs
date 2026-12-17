//! The readers of the macOS boot set of the Apple M1 machine (card #1699,
//! phase macos-m1 F1): the Image4 container, the LZFSE decoder, the Mach-O
//! and its file set, the trust cache, and the user's tree file (card
//! #1704, the ADT's foreign reader), over files that come from the
//! user's restore image. The body is `fuzzing::one`, which the tests of
//! `vmlab-hv-firmware` also run for a fixed number of iterations.
#![no_main]

#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/adt.rs"]
mod adt;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/boot_set.rs"]
mod boot_set;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/fuzzing.rs"]
mod fuzzing;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/im4p.rs"]
mod im4p;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/lzfse.rs"]
mod lzfse;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/macho.rs"]
mod macho;
#[allow(dead_code)]
#[path = "../../hv/crates/vmlab-hv-firmware/src/apple/trust_cache.rs"]
mod trust_cache;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| fuzzing::one(data));
