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

pub mod adt;
pub mod boot_args;
pub mod macho;
