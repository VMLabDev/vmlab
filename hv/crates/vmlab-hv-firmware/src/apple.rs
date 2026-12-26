//! The boot stage of the Apple M1 machine (phase asahi B2 to B5, card Z1):
//! what iBoot hands the next stage on a real machine, made by vmlab-hv in
//! its place. The Mach-O loader (`macho`), the boot arguments
//! (`boot_args`) and the device tree in Apple's format (`adt`), each a pure
//! function of its inputs (ADR-0003).
//!
//! Sources (`hv/docs/plans/phase-asahi/DESIGN.md`, "Sources"): W1, the
//! Asahi documentation's pages on the Mach-O boot protocol and the ADT, *from
//! memory*; W2, m1n1 v1.9.9 (MIT): the boot arguments as `src/xnuboot.h`
//! reads them, the ADT as its `rust/src/adt.rs` walks it, and the Mach-O
//! that its `m1n1.ld` writes; W8, the Mach-O format as LLVM documents it.
//! Read for facts, nothing copied. No Apple file and no Apple device tree
//! was read (D1, V3).
//!
//! The boot stage for a macOS kernel collection (phase macos-m1, L2a to
//! L2c, card MC3, `hv/docs/plans/phase-macos-m1/DESIGN.md`) adds the
//! Image4 container reader (`im4p`), the LZFSE decoder (`lzfse`), the file
//! set of `macho`, and the readers of the boot set's files (`boot_set`),
//! with the fuzz body (`fuzzing`) and made-up files for tests (`testing`).
//! Its sources are in each module; no Apple file was read for them (C2).
//! `trust_cache` is the table that the kernel reads in front of the trust
//! cache modules (card MC6d).
//!
//! The reader and the checker of an APFS container (`apfs`, card MC12a)
//! come from Apple's published "Apple File System Reference" alone.
//!
//! The reader of UDIF disk images (`udif`, card MC12-u) gives the composer
//! the GPT disk inside the restore image's `OS` member (MU18). The reader of
//! Apple Encrypted Archives (`aea`, card #3259) gives it the images of a
//! later restore image, which are encrypted.

pub mod adt;
pub mod aea;
pub mod apfs;
pub mod boot_args;
pub mod boot_set;
pub mod fuzzing;
pub mod im4p;
pub mod lzbitmap;
pub mod lzfse;
pub mod macho;
pub mod testing;
pub mod trust_cache;
pub mod udif;
