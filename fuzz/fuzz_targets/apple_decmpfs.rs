//! The reader of a compressed file of an APFS volume (card #2237, N1 of
//! #2223), over the firmlink list of the user's system volume, a file from
//! outside the repository, and the files of the dyld shared cache in the
//! user's OS cryptex (card MC12e): `content::decompressed` with the decmpfs
//! kinds 1, 3, 7, 8, 11, 12, 13 and 14, the LZBITMAP decoder
//! `lzbitmap::decode` under the last two, and the bare LZVN decoder
//! `lzfse::lzvn`. The body
//! is `apfs::write::decmpfs_fuzzing::one`, which the tests of
//! `vmlab-hv-firmware` also run for a fixed number of iterations. The first
//! byte of an input chooses a raw attribute and fork, patches to a made-up
//! compressed file, or patches to a bare LZVN stream
//! (`apfs/write/decmpfs_fuzzing.rs`), so the target needs no corpus.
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

fuzz_target!(|data: &[u8]| apfs::write::decmpfs_fuzzing::one(data));
