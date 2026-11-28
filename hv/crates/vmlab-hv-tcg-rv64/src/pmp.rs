//! PMP (DESIGN.md G5, card C4): the 16 entries of `rv64-3b.json` with a
//! grain of 4 bytes, as one check of an access and as the rights of a whole
//! page, which the fill of a TLB entry keeps (G5). A page that the entries
//! do not cover with one answer for all of its bytes has no rights of its
//! own, and each access of it is checked by `check`.
//!
//! Sources read: L1 (sail-riscv at `fc074f99`: `pmp_control.sail`,
//! `pmp_regs.sail`), L2 (volume II, "Physical Memory Protection").

use crate::csr::{Csrs, PMP_ENTRIES, pmpcfg};

/// The kind of an access, for PMP and for the page tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fetch,
    Load,
    Store,
    /// An AMO: read and write rights both.
    Amo,
}

/// Rights as the R, W and X bits of a configuration byte.
pub const R: u8 = pmpcfg::R;
pub const W: u8 = pmpcfg::W;
pub const X: u8 = pmpcfg::X;
pub const RWX: u8 = R | W | X;

impl Kind {
    /// The rights the access needs.
    pub fn needs(self) -> u8 {
        match self {
            Kind::Fetch => X,
            Kind::Load => R,
            Kind::Store => W,
            Kind::Amo => R | W,
        }
    }
}

const OFF: u8 = 0;
const TOR: u8 = 1;
const NA4: u8 = 2;

/// The byte range `[begin, end)` of entry `i`, or `None` when it is off
/// or empty. Bounds are kept in 128 bits, so a NAPOT range of the whole
/// address space has its end.
fn range(csrs: &Csrs, i: usize) -> Option<(u128, u128)> {
    let cfg = csrs.pmpcfg[i];
    let addr = u128::from(csrs.pmpaddr[i]);
    match cfg >> 3 & 3 {
        OFF => None,
        TOR => {
            let previous = if i > 0 {
                u128::from(csrs.pmpaddr[i - 1])
            } else {
                0
            };
            (previous < addr).then_some((previous * 4, addr * 4))
        }
        NA4 => Some((addr * 4, addr * 4 + 4)),
        _ => {
            let mask = addr ^ (addr + 1);
            let begin = addr & !mask;
            Some((begin * 4, (begin + mask + 1) * 4))
        }
    }
}

/// The model's `pmpCheck`: whether an access of `width` bytes at `address`
/// of kind `kind` is allowed at `machine` (M-mode) or below.
pub fn check(csrs: &Csrs, address: u64, width: u64, kind: Kind, machine: bool) -> bool {
    let begin = u128::from(address);
    let end = begin + u128::from(width);
    for i in 0..PMP_ENTRIES {
        let Some((low, high)) = range(csrs, i) else {
            continue;
        };
        if end <= low || high <= begin {
            continue;
        }
        if !(low <= begin && end <= high) {
            return false;
        }
        let cfg = csrs.pmpcfg[i];
        return cfg & kind.needs() == kind.needs() || (machine && cfg & pmpcfg::L == 0);
    }
    machine
}

/// The rights that every byte of the 4 KiB page at `page` (a multiple of
/// 4096) has at `machine` or below, or `None` when the bytes differ: the
/// first entry that overlaps the page covers only part of it.
pub fn page_rights(csrs: &Csrs, page: u64, machine: bool) -> Option<u8> {
    let begin = u128::from(page);
    let end = begin + 4096;
    for i in 0..PMP_ENTRIES {
        let Some((low, high)) = range(csrs, i) else {
            continue;
        };
        if end <= low || high <= begin {
            continue;
        }
        if !(low <= begin && end <= high) {
            return None;
        }
        let cfg = csrs.pmpcfg[i];
        return Some(if machine && cfg & pmpcfg::L == 0 {
            RWX
        } else {
            cfg & RWX
        });
    }
    Some(if machine { RWX } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn csrs(entries: &[(u8, u64)]) -> Csrs {
        let mut c = Csrs::default();
        for (i, (cfg, addr)) in entries.iter().enumerate() {
            c.pmpcfg[i] = *cfg;
            c.pmpaddr[i] = *addr;
        }
        c
    }

    const NAPOT: u8 = 3 << 3;

    #[test]
    fn no_entry_allows_m_and_refuses_s_and_u() {
        let c = Csrs::default();
        assert!(check(&c, 0x8000_0000, 8, Kind::Store, true));
        assert!(!check(&c, 0x8000_0000, 8, Kind::Load, false));
        assert_eq!(page_rights(&c, 0x8000_0000, false), Some(0));
    }

    #[test]
    fn napot_of_everything() {
        let c = csrs(&[(NAPOT | R | X, u64::MAX >> 10)]);
        assert!(check(&c, 0x7fff_fff0, 8, Kind::Load, false));
        assert!(!check(&c, 0xffff_ffff_ffff_fff0, 8, Kind::Load, false));
        assert!(!check(&c, 0x1000, 8, Kind::Store, false));
        assert!(check(&c, 0x1000, 8, Kind::Store, true));
        assert_eq!(page_rights(&c, 0x1000, false), Some(R | X));
    }

    #[test]
    fn a_partial_match_refuses_even_m_and_a_page_has_no_single_answer() {
        // TOR [0x8000_0000, 0x8000_0804): an 8-byte access at 0x8000_0800
        // matches only in part.
        let c = csrs(&[
            (0, 0x8000_0000 >> 2),
            (TOR << 3 | RWX | pmpcfg::L, 0x8000_0804 >> 2),
        ]);
        assert!(!check(&c, 0x8000_0800, 8, Kind::Load, true));
        assert!(check(&c, 0x8000_0800, 4, Kind::Load, false));
        assert_eq!(page_rights(&c, 0x8000_0000, false), None);
        assert_eq!(page_rights(&c, 0x8000_1000, false), Some(0));
    }

    #[test]
    fn a_locked_entry_binds_m() {
        let c = csrs(&[(NAPOT | R | pmpcfg::L, (0x8000_0000 >> 2) | 0x3ff)]);
        assert!(!check(&c, 0x8000_0000, 4, Kind::Fetch, true));
        assert_eq!(page_rights(&c, 0x8000_0000, true), Some(R));
    }
}
