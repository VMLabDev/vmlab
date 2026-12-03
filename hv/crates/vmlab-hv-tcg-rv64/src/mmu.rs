//! Translation on the shared TLB (DESIGN.md G5, G6, card C4): the Sv39 and
//! Sv48 walk with the level count as data, the fill of an entry of the
//! `Tlb` of `vmlab-hv-tcg` (E3c) with the rights that PMP gives its page,
//! and the flushes of `sfence.vma`, of a PMP write and of a change of the
//! translation mode.
//!
//! Two TLBs, one per translation regime: one for M-mode (no translation,
//! PMP only) and one for S and U together. An entry of the second keeps
//! the flags of its leaf PTE, so the rights of S and U, `SUM` and `MXR` are
//! applied at each lookup and a change of mode or of `mstatus` flushes
//! nothing. The ASID of `satp` is the identifier of an entry, and a change
//! of the ASID, of the root or of the mode flushes nothing: the
//! architecture asks for a `sfence.vma` before stale entries must go, as
//! the model's own TLB does. An entry made in Bare serves only in Bare, so
//! a change between Bare and a translation takes effect at once.
//!
//! The accessed and dirty bits are handled as the Sail model does for a
//! hart with Svade and without Svadu: a page fault when a bit is clear.
//!
//! Sources read: L1 (sail-riscv at `fc074f99`: `vmem.sail`, `vmem_pte.sail`,
//! `vmem_tlb.sail`, `vmem_ptw.sail`, `vmem_utils.sail`, `mem.sail`,
//! `sys_control.sail` for `effectivePrivilege`), L2 (volume II, "Supervisor
//! Address Translation and Protection", "Sv39", "Sv48", "Physical Memory
//! Protection").

use crate::csr::{Csrs, mstatus};
use crate::pmp::{self, Kind};
use crate::state::{Privilege, State};
use crate::trap::{Exception, Trap};
use vmlab_hv_tcg::Memory;
use vmlab_hv_tcg::tlb::{Entry, PAGE_BITS, Tlb};

/// The flags of a PTE.
pub mod pte {
    pub const V: u64 = 1 << 0;
    pub const R: u64 = 1 << 1;
    pub const W: u64 = 1 << 2;
    pub const X: u64 = 1 << 3;
    pub const U: u64 = 1 << 4;
    pub const G: u64 = 1 << 5;
    pub const A: u64 = 1 << 6;
    pub const D: u64 = 1 << 7;
}

/// The flags of a TLB entry: the low byte of the leaf PTE, the PMP rights of
/// the physical page, whether PMP gives the whole page one answer, and an
/// entry without translation.
const PMP_SHIFT: u16 = 8;
const PMP_UNIFORM: u16 = 1 << 11;
const BARE: u16 = 1 << 12;

/// The bits of a TLB entry's page number that `sfence.vma` compares: the
/// model compares virtual address bits 58 to 12.
pub const SFENCE_PAGE_BITS: u64 = (1 << 47) - 1;

/// The fault of an access of `kind` that the page tables refuse.
pub fn page_fault(kind: Kind, address: u64) -> Trap {
    let cause = match kind {
        Kind::Fetch => Exception::FetchPage,
        Kind::Load => Exception::LoadPage,
        Kind::Store | Kind::Amo => Exception::StorePage,
    };
    Trap::new(cause, address)
}

/// The fault of an access of `kind` that PMP or the memory refuses.
pub fn access_fault(kind: Kind, address: u64) -> Trap {
    let cause = match kind {
        Kind::Fetch => Exception::FetchAccess,
        Kind::Load => Exception::LoadAccess,
        Kind::Store | Kind::Amo => Exception::StoreAccess,
    };
    Trap::new(cause, address)
}

/// The privilege that a load or a store of the hart is checked at: `MPP`
/// under `MPRV` (the model's `effectivePrivilege`, which asks nothing of
/// the mode the hart is in). A fetch and a page-table access are made at
/// the hart's privilege.
pub fn data_privilege(state: &State) -> Privilege {
    if state.mstatus & mstatus::MPRV != 0 {
        match (state.mstatus & mstatus::MPP) >> mstatus::MPP_SHIFT {
            0 => Privilege::User,
            1 => Privilege::Supervisor,
            _ => Privilege::Machine,
        }
    } else {
        state.privilege
    }
}

/// The levels of the translation of `satp` for `privilege`: 0 for none.
pub fn levels(csrs: &Csrs, privilege: Privilege) -> u32 {
    if privilege == Privilege::Machine {
        return 0;
    }
    match csrs.satp >> 60 {
        8 => 3,
        9 => 4,
        _ => 0,
    }
}

/// Whether the leaf flags `flags` allow an access of `kind` at `privilege`
/// under `status`, with the accessed and dirty bits that it needs.
pub fn pte_allows(flags: u64, privilege: Privilege, status: u64, kind: Kind) -> bool {
    let user = flags & pte::U != 0;
    let privilege_ok = match privilege {
        Privilege::User => user,
        Privilege::Supervisor => !user || (status & mstatus::SUM != 0 && kind != Kind::Fetch),
        Privilege::Machine => true,
    };
    if !privilege_ok {
        return false;
    }
    let readable = flags & pte::R != 0 || (flags & pte::X != 0 && status & mstatus::MXR != 0);
    let allowed = match kind {
        Kind::Load => readable,
        Kind::Store => flags & pte::W != 0,
        Kind::Amo => readable && flags & pte::W != 0,
        Kind::Fetch => flags & pte::X != 0,
    };
    let dirty_ok = !matches!(kind, Kind::Store | Kind::Amo) || flags & pte::D != 0;
    allowed && flags & pte::A != 0 && dirty_ok
}

/// The result of a walk: the physical address of the page, the leaf flags
/// and the size of the mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Walked {
    pub page: u64,
    pub flags: u64,
    pub span: u8,
    pub global: bool,
}

/// Walk the page tables of `csrs.satp` (`levels` of them) for `vaddr`,
/// with the checks of the model's `pt_walk`; the permission of the leaf
/// is checked by the caller. A PTE is read at S-mode under PMP; a read
/// that PMP or the memory refuses is an access fault of `kind`, every
/// other refusal a page fault of `kind`.
pub fn walk<M: Memory>(
    memory: &mut M,
    csrs: &Csrs,
    levels: u32,
    vaddr: u64,
    kind: Kind,
) -> Result<Walked, Trap> {
    let bits = 12 + 9 * levels;
    let canonical = ((vaddr << (64 - bits)) as i64 >> (64 - bits)) as u64;
    if canonical != vaddr {
        return Err(page_fault(kind, vaddr));
    }
    let mut table = csrs.satp & ((1 << 44) - 1);
    let mut global = false;
    for level in (0..levels).rev() {
        let index = vaddr >> (12 + 9 * level) & 0x1ff;
        let address = (table << 12).wrapping_add(index * 8);
        if !pmp::check(csrs, address, 8, Kind::Load, false) {
            return Err(access_fault(kind, vaddr));
        }
        let mut bytes = [0u8; 8];
        if memory.read(address, &mut bytes).is_err() {
            return Err(access_fault(kind, vaddr));
        }
        let entry = u64::from_le_bytes(bytes);
        let leaf = entry & (pte::R | pte::W | pte::X) != 0;
        // Invalid: V clear, W without R, a bit of 63 to 54 set (no Svnapot,
        // Svpbmt or Svrsw60t59b), and for a pointer A, D or U set.
        if entry & pte::V == 0
            || (entry & pte::W != 0 && entry & pte::R == 0)
            || entry >> 54 != 0
            || (!leaf && entry & (pte::A | pte::D | pte::U) != 0)
        {
            return Err(page_fault(kind, vaddr));
        }
        let ppn = entry >> 10 & ((1 << 44) - 1);
        global |= entry & pte::G != 0;
        if !leaf {
            if level == 0 {
                return Err(page_fault(kind, vaddr));
            }
            table = ppn;
            continue;
        }
        let low = 9 * level;
        if ppn & ((1 << low) - 1) != 0 {
            return Err(page_fault(kind, vaddr));
        }
        let vpn_low = vaddr >> 12 & ((1 << low) - 1);
        return Ok(Walked {
            page: (ppn | vpn_low) << 12,
            flags: entry & 0xff,
            span: (12 + low) as u8,
            global,
        });
    }
    unreachable!("a walk ends at a leaf or a fault")
}

/// The bytes of a misaligned access that the model of `rv64-3b.json`
/// makes as one access: 16, its `misaligned_atomicity_granule_size_exp`.
pub const GRANULE: u64 = 16;

/// The pieces of an access of `width` bytes at `address` as the model makes
/// them (`split_misaligned`): one, when it is aligned or inside a granule,
/// else aligned pieces of the size that the address and the width are
/// both aligned to, in increasing order.
pub fn pieces(address: u64, width: u64) -> (u64, u64) {
    let crosses = address / GRANULE != (address + width - 1) / GRANULE;
    if address.is_multiple_of(width) || !crosses {
        return (1, width);
    }
    let piece = 1u64 << address.trailing_zeros().min(width.trailing_zeros());
    (width / piece, piece)
}

/// The offset of the first piece of the access that PMP refuses, or
/// `None`: the model checks PMP piece by piece (`checked_mem_read`,
/// `mem_write_ea`), so the fault names the first piece that it refuses.
fn pmp_refuses(csrs: &Csrs, address: u64, width: u64, kind: Kind, machine: bool) -> Option<u64> {
    // An AMO is never split: a misaligned one fails the check of its region
    // first, and PMP then checks it whole (`check_pma_with_pmp_priority`).
    let (count, piece) = if matches!(kind, Kind::Load | Kind::Store) {
        pieces(address, width)
    } else {
        (1, width)
    };
    (0..count)
        .map(|i| i * piece)
        .find(|offset| !pmp::check(csrs, address.wrapping_add(*offset), piece, kind, machine))
}

/// The last translation of each kind of access: one page, with what it
/// was checked under. It holds until a flush moves `Mmu::epoch`.
#[derive(Clone, Copy, Debug, Default)]
struct Last {
    epoch: u64,
    page: u64,
    privilege: u8,
    satp: u64,
    status: u64,
    phys: u64,
    span: u8,
    global: bool,
    user: bool,
}

/// The most invalidations by address or by address space that `Fences`
/// lists one by one. Past that it says that everything went.
const FENCES: usize = 32;

/// The most mappings larger than a page that `Mmu::code_mappings` names.
const CODE_MAPPINGS: usize = 16;

/// What the flushes and the `sfence.vma`s since the last
/// `Mmu::take_fences` dropped, for the copies of these entries that the
/// JIT forms keep: the fast TLB and the jump cache (phase 3c card C3,
/// DESIGN.md H2c). A copy that drops what this names drops at least what
/// the TLBs dropped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fences {
    /// Every entry went: a flush, a PMP write, `sfence.vma` without
    /// operands, or more than `FENCES` of the others.
    pub all: bool,
    /// The pages of the addresses of `sfence.vma` with an address: each
    /// names the whole mapping that holds it, in every address space. The
    /// address sign-extended from bit 58, as `sfence.vma` compares bits 58
    /// to 12, with its low 12 bits clear.
    pub pages: Vec<u64>,
    /// The ASIDs of `sfence.vma` with an ASID and without an address: the
    /// entries of that space that are not global.
    pub spaces: Vec<u16>,
}

impl Fences {
    pub fn is_empty(&self) -> bool {
        !self.all && self.pages.is_empty() && self.spaces.is_empty()
    }

    fn everything(&mut self) {
        self.all = true;
        self.pages.clear();
        self.spaces.clear();
    }

    fn page(&mut self, vaddr: u64) {
        if self.all {
            return;
        }
        if self.pages.len() + self.spaces.len() >= FENCES {
            self.everything();
            return;
        }
        let page = ((vaddr << 5) as i64 >> 5) as u64 & !0xfff;
        if !self.pages.contains(&page) {
            self.pages.push(page);
        }
    }

    fn space(&mut self, asid: u16) {
        if self.all {
            return;
        }
        if self.pages.len() + self.spaces.len() >= FENCES {
            self.everything();
            return;
        }
        if !self.spaces.contains(&asid) {
            self.spaces.push(asid);
        }
    }
}

/// The two TLBs of a hart and the walk count.
#[derive(Clone, Debug)]
pub struct Mmu {
    machine: Tlb,
    lower: Tlb,
    /// The last translation of a fetch, a load, a store and an AMO, each
    /// of a page that PMP gives one answer.
    last: [Last; 4],
    /// Moves at every flush and `sfence.vma`, which drops `last`.
    epoch: u64,
    /// What went since the last `take_fences`.
    fences: Fences,
    /// The mappings larger than a page that a fetch was translated through
    /// since the last `forget_code_mappings`, each as the page number of
    /// its first page and the bits of a page number inside it. `None`:
    /// more than `CODE_MAPPINGS`.
    code_mappings: Option<Vec<(u64, u32)>>,
    /// Page-table walks made since the hart was made.
    pub walks: u64,
}

impl Default for Mmu {
    fn default() -> Self {
        Self::new()
    }
}

/// A successful translation: the physical address, and whether PMP was
/// checked for the page as a whole (`false`: the caller checked the access
/// with its width, which `translate` did); the size of the mapping as the
/// bits of an offset in it, whether it holds for every address space, and
/// whether its page is a page of U-mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translated {
    pub address: u64,
    pub page_uniform: bool,
    pub span: u8,
    pub global: bool,
    pub user: bool,
}

impl Mmu {
    pub fn new() -> Self {
        Self {
            machine: Tlb::new(8),
            lower: Tlb::new(10),
            last: [Last::default(); 4],
            epoch: 1,
            fences: Fences::default(),
            code_mappings: Some(Vec::new()),
            walks: 0,
        }
    }

    /// Drop every entry of both regimes.
    pub fn flush(&mut self) {
        self.machine.flush();
        self.lower.flush();
        self.epoch += 1;
        self.fences.everything();
    }

    /// What the flushes and `sfence.vma`s dropped since the last call, and
    /// start again.
    pub fn take_fences(&mut self) -> Fences {
        std::mem::take(&mut self.fences)
    }

    /// Whether a fetch since the last `forget_code_mappings` was
    /// translated through a mapping larger than a page that holds the
    /// page of `vaddr` (sign-extended from bit 58, as `Fences::pages`), or
    /// may have been: the jump cache, whose entries are filled after a
    /// fetch is translated, then has entries that an invalidation of that
    /// page names outside the page.
    pub fn code_mapping_holds(&self, vaddr: u64) -> bool {
        let page = vaddr >> PAGE_BITS & SFENCE_PAGE_BITS;
        self.code_mappings.as_ref().is_none_or(|mappings| {
            mappings
                .iter()
                .any(|&(first, within)| ((first ^ page) & SFENCE_PAGE_BITS) >> within == 0)
        })
    }

    /// The jump cache was emptied: no fetch was translated since.
    pub fn forget_code_mappings(&mut self) {
        self.code_mappings = Some(Vec::new());
        // The next fetch of the last page is translated again, and names
        // its mapping.
        self.last[Kind::Fetch as usize].epoch = 0;
    }

    /// Keep the mapping of a fetch of `page` of `1 << span` bytes.
    fn note_code(&mut self, page: u64, span: u8) {
        let within = u32::from(span).saturating_sub(PAGE_BITS);
        if within == 0 {
            return;
        }
        let first = page & SFENCE_PAGE_BITS & !((1 << within) - 1);
        if let Some(mappings) = &mut self.code_mappings
            && !mappings.contains(&(first, within))
        {
            if mappings.len() < CODE_MAPPINGS {
                mappings.push((first, within));
            } else {
                self.code_mappings = None;
            }
        }
    }

    /// A value that moves at every flush and `sfence.vma`: the fast TLB of
    /// the JIT forms, a copy of these entries, follows it (G8b).
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// A PMP register changed: the rights in every entry are stale.
    pub fn pmp_changed(&mut self) {
        self.flush();
    }

    /// `sfence.vma`: every entry of S and U, those of one address, of one
    /// address space (not the global ones), or of both. An address names
    /// the whole mapping that holds it. With an address and an ASID the
    /// global entries of that address go too, which asks the model for
    /// nothing that it keeps.
    ///
    /// `take_fences` reports what went: everything, the address space, or
    /// the page of the address in every address space (more than the TLB
    /// dropped when an ASID is named too).
    pub fn sfence(&mut self, vaddr: Option<u64>, asid: Option<u16>) {
        self.epoch += 1;
        match (vaddr, asid) {
            (None, None) => {
                self.lower.flush();
                self.fences.everything();
            }
            (None, Some(asid)) => {
                self.lower.flush_asid(asid);
                self.fences.space(asid);
            }
            (Some(vaddr), asid) => {
                self.lower
                    .flush_page(vaddr >> PAGE_BITS, SFENCE_PAGE_BITS, asid);
                self.fences.page(vaddr);
            }
        }
    }

    /// The count of entries in the TLB of S and U, and of M.
    pub fn len(&self) -> (usize, usize) {
        (self.lower.len(), self.machine.len())
    }

    /// Translate an access of `width` bytes at `vaddr` of kind `kind` at
    /// `privilege`, with every check of the model in its order: the
    /// translation (a page fault, or an access fault of a PTE read), then
    /// PMP for the access. The access does not cross a page.
    pub fn translate<M: Memory>(
        &mut self,
        memory: &mut M,
        state: &State,
        vaddr: u64,
        width: u64,
        kind: Kind,
        privilege: Privilege,
    ) -> Result<Translated, Trap> {
        let page = vaddr >> PAGE_BITS;
        let offset = vaddr & ((1 << PAGE_BITS) - 1);
        let status = state.mstatus & (mstatus::SUM | mstatus::MXR);
        let last = &self.last[kind as usize];
        if last.epoch == self.epoch
            && last.page == page
            && last.privilege == privilege as u8
            && last.satp == state.csr.satp
            && last.status == status
            && offset + width <= 1 << PAGE_BITS
        {
            return Ok(Translated {
                address: last.phys | offset,
                page_uniform: true,
                span: last.span,
                global: last.global,
                user: last.user,
            });
        }
        let machine = privilege == Privilege::Machine;
        let levels = levels(&state.csr, privilege);
        let asid = (state.csr.satp >> 44) as u16;
        let tlb = if machine {
            &mut self.machine
        } else {
            &mut self.lower
        };
        // An entry made without translation serves only without it, and
        // one of a walk only with it: a change of the mode between Bare and
        // Sv39 or Sv48 takes effect at once, and flushes nothing.
        let hit = tlb
            .lookup(page, asid)
            .filter(|entry| (entry.flags & BARE != 0) == (levels == 0))
            .copied();
        let entry = match hit {
            Some(entry) => entry,
            None => {
                let (phys, flags, span, global) = if levels == 0 {
                    (page << PAGE_BITS, BARE, PAGE_BITS as u8, true)
                } else {
                    self.walks += 1;
                    let walked = walk(memory, &state.csr, levels, vaddr, kind)?;
                    (walked.page, walked.flags as u16, walked.span, walked.global)
                };
                let pmp = pmp::page_rights(&state.csr, phys, machine);
                let entry = Entry {
                    page,
                    phys,
                    host: 0,
                    watch: 0,
                    asid,
                    flags: flags
                        | pmp.map_or(0, |rights| u16::from(rights) << PMP_SHIFT | PMP_UNIFORM),
                    span,
                    global,
                };
                // A walk that the leaf refuses keeps no entry: the model
                // fills its TLB only after the checks.
                if flags & BARE == 0
                    && !pte_allows(u64::from(flags), privilege, state.mstatus, kind)
                {
                    return Err(page_fault(kind, vaddr));
                }
                let tlb = if machine {
                    &mut self.machine
                } else {
                    &mut self.lower
                };
                tlb.insert(entry);
                entry
            }
        };
        if entry.flags & BARE == 0
            && !pte_allows(
                u64::from(entry.flags & 0xff),
                privilege,
                state.mstatus,
                kind,
            )
        {
            return Err(page_fault(kind, vaddr));
        }
        if kind == Kind::Fetch {
            self.note_code(page, entry.span);
        }
        let user = entry.flags & BARE == 0 && u64::from(entry.flags) & pte::U != 0;
        let address = entry.phys | (vaddr & ((1 << PAGE_BITS) - 1));
        let uniform = entry.flags & PMP_UNIFORM != 0;
        let within = (vaddr & ((1 << PAGE_BITS) - 1)) + width <= 1 << PAGE_BITS;
        if uniform && within {
            let needs = kind.needs();
            if (entry.flags >> PMP_SHIFT) as u8 & needs != needs {
                return Err(access_fault(kind, vaddr));
            }
        } else if let Some(offset) = pmp_refuses(&state.csr, address, width, kind, machine) {
            return Err(access_fault(kind, vaddr.wrapping_add(offset)));
        }
        if uniform && within {
            self.last[kind as usize] = Last {
                epoch: self.epoch,
                page,
                privilege: privilege as u8,
                satp: state.csr.satp,
                status,
                phys: entry.phys,
                span: entry.span,
                global: entry.global,
                user,
            };
        }
        Ok(Translated {
            address,
            page_uniform: uniform,
            span: entry.span,
            global: entry.global,
            user,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vmlab_hv_tcg::FlatMemory;

    const BASE: u64 = 0x8000_0000;
    const ROOT: u64 = BASE + 0x1_0000;

    fn memory() -> FlatMemory {
        FlatMemory::new(BASE, vec![0; 0x40_0000])
    }

    fn put(memory: &mut FlatMemory, address: u64, value: u64) {
        memory.write(address, &value.to_le_bytes()).unwrap();
    }

    /// A state in S-mode with Sv39 at `ROOT`, ASID `asid`, and PMP open to
    /// every address with all rights.
    fn state(asid: u64) -> State {
        let mut state = State {
            privilege: Privilege::Supervisor,
            ..State::default()
        };
        state.csr.satp = 8 << 60 | asid << 44 | ROOT >> 12;
        state.csr.pmpcfg[0] = 3 << 3 | pmp::RWX;
        state.csr.pmpaddr[0] = u64::MAX >> 10;
        state
    }

    const LEAF: u64 = pte::V | pte::R | pte::W | pte::X | pte::A | pte::D;

    /// Map the 4 KiB page `va` to `pa` through tables at `ROOT`,
    /// `ROOT + 0x1000` and `ROOT + 0x2000`.
    fn map(memory: &mut FlatMemory, va: u64, pa: u64, flags: u64) {
        let l2 = ROOT + (va >> 30 & 0x1ff) * 8;
        let l1 = ROOT + 0x1000 + (va >> 21 & 0x1ff) * 8;
        let l0 = ROOT + 0x2000 + (va >> 12 & 0x1ff) * 8;
        put(memory, l2, (ROOT + 0x1000) >> 12 << 10 | pte::V);
        put(memory, l1, (ROOT + 0x2000) >> 12 << 10 | pte::V);
        put(memory, l0, pa >> 12 << 10 | flags);
    }

    #[test]
    fn a_walk_fills_and_a_hit_needs_no_walk() {
        let mut m = memory();
        map(&mut m, 0x4000, BASE + 0x5000, LEAF);
        let s = state(1);
        let mut mmu = Mmu::new();
        let t = mmu
            .translate(&mut m, &s, 0x4123, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(t.address, BASE + 0x5123);
        assert!(t.page_uniform);
        mmu.translate(&mut m, &s, 0x4ff8, 8, Kind::Store, Privilege::Supervisor)
            .unwrap();
        assert_eq!(mmu.walks, 1);
    }

    #[test]
    fn an_asid_change_flushes_nothing_and_sfence_by_asid_keeps_global_entries() {
        let mut m = memory();
        map(&mut m, 0x4000, BASE + 0x5000, LEAF);
        map(&mut m, 0x6000, BASE + 0x7000, LEAF | pte::G);
        let mut mmu = Mmu::new();
        let one = state(1);
        mmu.translate(&mut m, &one, 0x4000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        mmu.translate(&mut m, &one, 0x6000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        let two = state(2);
        // Another ASID misses the first entry and hits the global one.
        mmu.translate(&mut m, &two, 0x6000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(mmu.walks, 2);
        mmu.translate(&mut m, &two, 0x4000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(mmu.walks, 3);
        mmu.sfence(None, Some(1));
        mmu.translate(&mut m, &one, 0x6000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(mmu.walks, 3, "a global entry outlives sfence by ASID");
        mmu.translate(&mut m, &one, 0x4000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(mmu.walks, 4);
        mmu.sfence(Some(0x4abc), None);
        mmu.translate(&mut m, &two, 0x4000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(mmu.walks, 5, "sfence by address drops every ASID's entry");
        mmu.sfence(None, None);
        assert_eq!(mmu.len().0, 0);
    }

    #[test]
    fn a_stale_entry_stays_until_sfence() {
        let mut m = memory();
        map(&mut m, 0x4000, BASE + 0x5000, LEAF);
        let s = state(1);
        let mut mmu = Mmu::new();
        mmu.translate(&mut m, &s, 0x4000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        map(&mut m, 0x4000, BASE + 0x9000, LEAF);
        let t = mmu
            .translate(&mut m, &s, 0x4000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(t.address, BASE + 0x5000);
        mmu.sfence(Some(0x4000), Some(1));
        let t = mmu
            .translate(&mut m, &s, 0x4000, 4, Kind::Load, Privilege::Supervisor)
            .unwrap();
        assert_eq!(t.address, BASE + 0x9000);
    }

    #[test]
    fn sum_mxr_user_pages_and_the_accessed_and_dirty_bits() {
        let mut m = memory();
        map(
            &mut m,
            0x4000,
            BASE + 0x5000,
            pte::V | pte::R | pte::U | pte::A,
        );
        map(&mut m, 0x6000, BASE + 0x7000, pte::V | pte::X | pte::A);
        map(&mut m, 0x8000, BASE + 0x9000, pte::V | pte::R | pte::W);
        let mut s = state(1);
        let mut mmu = Mmu::new();
        let sup = Privilege::Supervisor;
        let fault = |address| page_fault(Kind::Load, address);
        assert_eq!(
            mmu.translate(&mut m, &s, 0x4000, 4, Kind::Load, sup),
            Err(fault(0x4000))
        );
        s.mstatus |= mstatus::SUM;
        mmu.translate(&mut m, &s, 0x4000, 4, Kind::Load, sup)
            .unwrap();
        // SUM never allows a fetch of a user page.
        assert_eq!(
            mmu.translate(&mut m, &s, 0x4000, 4, Kind::Fetch, sup),
            Err(page_fault(Kind::Fetch, 0x4000))
        );
        mmu.translate(&mut m, &s, 0x4000, 4, Kind::Load, Privilege::User)
            .unwrap();
        assert_eq!(
            mmu.translate(&mut m, &s, 0x6000, 4, Kind::Load, sup),
            Err(fault(0x6000))
        );
        s.mstatus |= mstatus::MXR;
        mmu.translate(&mut m, &s, 0x6000, 4, Kind::Load, sup)
            .unwrap();
        // A clear accessed bit is a page fault (Svade), and no entry.
        assert_eq!(
            mmu.translate(&mut m, &s, 0x8000, 4, Kind::Load, sup),
            Err(fault(0x8000))
        );
        let (entries, _) = mmu.len();
        assert_eq!(entries, 2);
    }

    #[test]
    fn mprv_takes_the_translation_of_mpp() {
        let mut s = state(1);
        s.privilege = Privilege::Machine;
        assert_eq!(data_privilege(&s), Privilege::Machine);
        s.mstatus |= mstatus::MPRV | 1 << 11;
        assert_eq!(data_privilege(&s), Privilege::Supervisor);
        assert_eq!(levels(&s.csr, Privilege::Machine), 0);
        assert_eq!(levels(&s.csr, data_privilege(&s)), 3);
    }

    #[test]
    fn superpages_misaligned_superpages_and_noncanonical_addresses() {
        let mut m = memory();
        // A 2 MiB leaf at level 1.
        put(&mut m, ROOT, (ROOT + 0x1000) >> 12 << 10 | pte::V);
        put(
            &mut m,
            ROOT + 0x1000 + 8,
            (BASE + 0x20_0000) >> 12 << 10 | LEAF,
        );
        // A misaligned 2 MiB leaf.
        put(
            &mut m,
            ROOT + 0x1000 + 16,
            (BASE + 0x1000) >> 12 << 10 | LEAF,
        );
        let s = state(3);
        let mut mmu = Mmu::new();
        let sup = Privilege::Supervisor;
        let t = mmu
            .translate(&mut m, &s, 0x20_1234, 4, Kind::Load, sup)
            .unwrap();
        assert_eq!(t.address, BASE + 0x20_1234);
        mmu.translate(&mut m, &s, 0x3f_f000, 4, Kind::Load, sup)
            .unwrap();
        assert_eq!(mmu.walks, 2, "one entry per 4 KiB page used");
        mmu.sfence(Some(0x20_0000), None);
        assert_eq!(mmu.len().0, 0, "an address names the whole mapping");
        assert_eq!(
            mmu.translate(&mut m, &s, 0x40_0000, 4, Kind::Load, sup),
            Err(page_fault(Kind::Load, 0x40_0000))
        );
        let high = 1u64 << 38;
        assert_eq!(
            mmu.translate(&mut m, &s, high, 4, Kind::Store, sup),
            Err(page_fault(Kind::Store, high))
        );
    }

    #[test]
    fn pmp_at_the_fill_and_its_flush() {
        let mut m = memory();
        map(&mut m, 0x4000, BASE + 0x5000, LEAF);
        let mut s = state(1);
        let mut mmu = Mmu::new();
        let sup = Privilege::Supervisor;
        mmu.translate(&mut m, &s, 0x4000, 4, Kind::Store, sup)
            .unwrap();
        // Read-only for S and U from here: the entry keeps the old rights
        // until the PMP write flushes it.
        s.csr.pmpcfg[0] = 3 << 3 | pmp::R | pmp::X;
        mmu.pmp_changed();
        assert_eq!(
            mmu.translate(&mut m, &s, 0x4000, 4, Kind::Store, sup),
            Err(access_fault(Kind::Store, 0x4000))
        );
        // The PTE reads need R of PMP at S-mode.
        s.csr.pmpcfg[0] = 3 << 3 | pmp::W | pmp::R;
        s.csr.pmpcfg[0] &= !pmp::R;
        mmu.pmp_changed();
        assert_eq!(
            mmu.translate(&mut m, &s, 0x4000, 4, Kind::Load, sup),
            Err(access_fault(Kind::Load, 0x4000))
        );
        // M-mode, bare, no entry: everything.
        let t = mmu
            .translate(&mut m, &s, 0x1234_5678, 8, Kind::Store, Privilege::Machine)
            .unwrap();
        assert_eq!(t.address, 0x1234_5678);
    }

    #[test]
    fn a_change_between_bare_and_a_translation_takes_effect_at_once() {
        let mut m = memory();
        map(&mut m, BASE, BASE + 0x5000, LEAF);
        let mut s = state(1);
        s.csr.satp &= !(0xf << 60);
        let mut mmu = Mmu::new();
        let sup = Privilege::Supervisor;
        let t = mmu.translate(&mut m, &s, BASE, 4, Kind::Load, sup).unwrap();
        assert_eq!(t.address, BASE, "bare");
        s.csr.satp |= 8 << 60;
        let t = mmu.translate(&mut m, &s, BASE, 4, Kind::Load, sup).unwrap();
        assert_eq!(t.address, BASE + 0x5000, "Sv39, with no flush");
        s.csr.satp &= !(0xf << 60);
        let t = mmu.translate(&mut m, &s, BASE, 4, Kind::Load, sup).unwrap();
        assert_eq!(t.address, BASE, "bare again");
    }
}
