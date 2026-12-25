//! The Apple registers that rest on a trace (phase macos-m1, P2 step 4,
//! mark TR, card MC5 of `hv/docs/plans/phase-macos-m1/DESIGN.md`).
//!
//! Each row is an encoding that the unmodified kernel of macOS 13.5
//! accessed on this machine under the stop mode, at its start (MS1), and
//! that no public text gives a rule for: not the Asahi pages "System
//! Registers" and "System Register Dumps" (W1, T1), not the 198 names of
//! m1n1 v1.9.9 (`src/cpu_regs.h`, `proxyclient/m1n1/apple_regs.json`, T2),
//! not the published XNU source of 13.5 (T3, which has no code for them,
//! M5), not Linux or OpenBSD (T4, T5). Where one of those names the
//! encoding, the row has that name; else the name is the encoding, as
//! the page's unnamed rows have theirs.
//!
//! A row stores what was last written and reads it back, at EL1 and EL2,
//! on both core types. Its reset value is 0 and vmlab-hv's own (mark D),
//! so the stop mode still stops at a read that comes before any write.
//! A row whose first read the trace showed, and after which the boot went
//! on with the 0, is in [`READ_FIRST`]: the report names each, as the place
//! to look first if a later stop depends on its value (ST1). The access is the one the trace showed, widened to
//! read and write only where a later access of the trace needs it.
//!
//! What each row was seen doing, with the instruction count of core 0 at
//! the access, is in `hv/docs/plans/phase-macos-m1/MS1-REPORT.md`. No
//! value that the kernel wrote is kept here (MD10). No Apple binary was
//! disassembled to find any of them (MD2): the stop line names the
//! encoding, the PC and the level, and nothing else was read.

use super::cpu::{Access, AppleRow};
use vmlab_hv_tcg_aarch64::sysreg::encoding;

/// A stored row, the same on both core types, from 0.
const fn tr(
    name: &'static str,
    op1: u16,
    crn: u16,
    crm: u16,
    op2: u16,
    access: Access,
) -> AppleRow {
    AppleRow {
        name,
        encoding: encoding(3, op1, crn, crm, op2),
        access,
        icestorm: Some(0),
        firestorm: Some(0),
    }
}

/// The rows marked TR, in the order the kernel first touched them.
#[rustfmt::skip]
pub static TRACE_ROWS: &[AppleRow] = &[
    // Written at EL2 with the MMU off, right after KERNELKEYLO_EL1 and
    // KERNELKEYHI_EL1, in the order 0 to 3: the first two stopped the
    // boot (MS1, stops 1 and 2), the next run wrote the other two. None
    // is among the readable registers of the page of dumps.
    tr("S3_4_C15_C10_0", 4, 15, 10, 0, Access::Rw),
    tr("S3_4_C15_C10_1", 4, 15, 10, 1, Access::Rw),
    tr("S3_4_C15_C10_2", 4, 15, 10, 2, Access::Rw),
    tr("S3_4_C15_C10_3", 4, 15, 10, 3, Access::Rw),
    // Written by the page table monitor of 27.3.1 at its guarded level
    // (card #3258, G1452), and never by the 13.5 kernel. m1n1 lists the
    // first with the registers whose use is unknown and only stores it,
    // and does not name the second.
    tr("S3_6_C15_C8_5", 6, 15, 8, 5, Access::Rw),
    tr("S3_1_C15_C8_2", 1, 15, 8, 2, Access::Rw),
    // The two SPRR registers that m1n1's `apple_regs.json` names,
    // `SPRR_UMPRR_EL1` and `SPRR_PMPRR_EL1` (MS1, stops 3 and 4), were
    // rows here until card #2784: they are the mask registers of the
    // core's SPRR model now (`vmlab_hv_tcg_aarch64::gxf`).
];

/// The rows of [`TRACE_ROWS`] that the kernel read before it wrote them,
/// with the stored 0, after which the boot went on (P2 step 4). The stop
/// mode stops at the first read of any other row of the table that comes
/// before a write. If a later stop turns out to depend on one of these
/// values, that is ST1.
///
/// None now: the one row that was here, `SPRR_UMPRR_EL1` (MS1 stop 4), is
/// the core's since card #2784, where it reads 0 before a write too.
pub static READ_FIRST: &[u16] = &[];

/// Whether `encoding` is a row of [`TRACE_ROWS`].
pub fn traced(encoding: u16) -> bool {
    TRACE_ROWS.iter().any(|row| row.encoding == encoding)
}

/// Whether the stop mode stops at a read of the row `encoding` that comes
/// before any write: a row of [`TRACE_ROWS`] not in [`READ_FIRST`].
pub fn reset_d(encoding: u16) -> bool {
    traced(encoding) && !READ_FIRST.contains(&encoding)
}
