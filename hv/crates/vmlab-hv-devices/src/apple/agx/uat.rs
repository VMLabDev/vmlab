//! The UAT of the M1's GPU as its firmware sees it (phase asahi GS1, GF4
//! and GF5, card GZ2): the table of the 64 contexts in `uat-ttbs`, the
//! page tables in the format of ARM64 with 16K pages and three levels, and
//! the handoff structure in `uat-handoff` with its lock of two parties.
//!
//! Sources: GW1, the Asahi fork's `drivers/gpu/drm/asahi/mmu.rs` (the
//! handoff's fields and order, the magic number, the lock of the AP's side,
//! the context table and `TTBR_VALID`) and `pgtable.rs` (the 16K pages, a
//! VA of 39 bits, the three levels of 11 bits, type 3 for a table and for a
//! page, an output address of 40 bits). Read for facts under D3, nothing
//! copied. The firmware's side of the lock is the mirror of the AP's that
//! the driver's comments name (Dekker's algorithm with `turn`): which value
//! of `turn` gives the firmware its priority follows from the AP's code,
//! which yields while `turn` is not 0 and sets 1 when it unlocks.
//!
//! Every access is to guest physical memory through [`GuestMemory`]: a
//! table or a page outside RAM is a fault, never a host access (GR8).

use std::sync::atomic::Ordering;

use vm_memory::{Bytes, GuestAddress, GuestMemoryBackend};

use super::late;
use crate::GuestMemory;

/// The page of the UAT.
pub const PAGE: u64 = 0x4000;
const PAGE_BITS: u32 = 14;
/// The bits of an index into a table of one page of 8-byte entries.
const LEVEL_BITS: u32 = 11;
/// The bits of a VA that the tables translate.
pub const VA_BITS: u32 = 39;
/// The output address of an entry: 40 bits, page-aligned.
const OUTPUT: u64 = ((1 << 40) - 1) & !(PAGE - 1);
/// The type of a valid entry, a table and a page alike.
const TYPE_MASK: u64 = 3;
const TYPE_VALID: u64 = 3;

/// The contexts of the context table, each a pair of table bases.
pub const CONTEXTS: usize = 64;
/// The low bit of a table base says that it is valid; the context number
/// is in bits 63 to 48.
const TTB_VALID: u64 = 1;

/// The first table that a table base names: its bits of [`OUTPUT`], as the
/// walk takes the address of every table below it (#2247). The context
/// number in bits 63 to 48, bits 47 to 40 and the low bits are not of the
/// address. Every reader of the tables takes a base through this one
/// helper, so a guest that sets bits 47 to 40 cannot make one walk read
/// other tables than another: the overlap check of a launch
/// ([`UserVm::mapped_ranges`]) and the translations of its accesses see the
/// same pages.
pub fn table_base(ttb: u64) -> u64 {
    ttb & OUTPUT
}

/// Why a VA does not reach RAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The VA is not of the kernel's upper half.
    NotKernel,
    /// The context has no valid table base.
    NoTable,
    /// No valid entry at this level (2 is the first table, 0 the page).
    NotMapped(u8),
    /// The entry names an address outside RAM.
    NotRam(u64),
    /// The VA is not of a user context's lower half, or the context is
    /// not a user context (1 to 63).
    NotUser,
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::NotKernel => write!(f, "not an address of the kernel's half"),
            Fault::NoTable => write!(f, "the context has no table"),
            Fault::NotMapped(level) => write!(f, "no entry at level {level}"),
            Fault::NotRam(address) => write!(f, "{address:#x} is not RAM"),
            Fault::NotUser => write!(f, "not an address of a user context"),
        }
    }
}

/// The page of `va` in the tables at `ttb`: the physical address of the
/// byte.
pub fn translate(memory: &GuestMemory, ttb: u64, va: u64) -> Result<u64, Fault> {
    walk(memory, ttb, va, &mut 0)
}

/// [`translate`], adding to `reads` each entry of a table it reads.
fn walk(memory: &GuestMemory, ttb: u64, va: u64, reads: &mut u64) -> Result<u64, Fault> {
    let va = va & ((1 << VA_BITS) - 1);
    let mut table = table_base(ttb);
    for level in (0..3u32).rev() {
        let shift = PAGE_BITS + level * LEVEL_BITS;
        let index = (va >> shift) & ((1 << LEVEL_BITS) - 1);
        let at = table + index * 8;
        *reads += 1;
        let entry = memory
            .read_obj::<u64>(GuestAddress(at))
            .map_err(|_| Fault::NotRam(at))?;
        if entry & TYPE_MASK != TYPE_VALID {
            return Err(Fault::NotMapped(level as u8));
        }
        table = entry & OUTPUT;
    }
    Ok(table | (va & (PAGE - 1)))
}

/// The firmware's view of the kernel's half of the UAT: context 0's second
/// table base in the context table at `ttbs`.
#[derive(Clone)]
pub struct KernelVm {
    memory: GuestMemory,
    ttbs: u64,
    /// The check of the writes after a job's end, when it is on.
    pub late: late::Watch,
}

impl KernelVm {
    pub fn new(memory: GuestMemory, ttbs: u64) -> Self {
        Self {
            memory,
            ttbs,
            late: None,
        }
    }

    pub fn memory(&self) -> &GuestMemory {
        &self.memory
    }

    /// Context 0's table of the upper half, when the driver set it.
    fn ttb1(&self) -> Result<u64, Fault> {
        let ttb = self
            .memory
            .read_obj::<u64>(GuestAddress(self.ttbs + 8))
            .map_err(|_| Fault::NotRam(self.ttbs + 8))?;
        if ttb & TTB_VALID == 0 {
            return Err(Fault::NoTable);
        }
        Ok(table_base(ttb))
    }

    /// The physical address of the kernel VA `va`.
    pub fn translate(&self, va: u64) -> Result<u64, Fault> {
        if va >> VA_BITS != (u64::MAX >> VA_BITS) {
            return Err(Fault::NotKernel);
        }
        translate(&self.memory, self.ttb1()?, va)
    }

    /// Each piece of `len` bytes at `va` that lies in one page, as a
    /// physical address and a length.
    fn pieces(&self, va: u64, len: usize) -> Result<Vec<(u64, usize)>, Fault> {
        let mut pieces = Vec::new();
        let mut done = 0usize;
        while done < len {
            let at = va.wrapping_add(done as u64);
            let room = (PAGE - (at & (PAGE - 1))) as usize;
            let take = room.min(len - done);
            pieces.push((self.translate(at)?, take));
            done += take;
        }
        Ok(pieces)
    }

    pub fn read(&self, va: u64, buf: &mut [u8]) -> Result<(), Fault> {
        let mut done = 0;
        for (phys, take) in self.pieces(va, buf.len())? {
            self.memory
                .read_slice(&mut buf[done..done + take], GuestAddress(phys))
                .map_err(|_| Fault::NotRam(phys))?;
            done += take;
        }
        Ok(())
    }

    pub fn write(&self, va: u64, buf: &[u8]) -> Result<(), Fault> {
        let mut done = 0;
        for (phys, take) in self.pieces(va, buf.len())? {
            self.memory
                .write_slice(&buf[done..done + take], GuestAddress(phys))
                .map_err(|_| Fault::NotRam(phys))?;
            if let Some(late) = &self.late {
                late.wrote(
                    "the kernel's half",
                    va.wrapping_add(done as u64),
                    phys,
                    take,
                );
            }
            done += take;
        }
        Ok(())
    }

    pub fn read_u16(&self, va: u64) -> Result<u16, Fault> {
        let mut bytes = [0; 2];
        self.read(va, &mut bytes)?;
        Ok(u16::from_le_bytes(bytes))
    }

    pub fn read_u32(&self, va: u64) -> Result<u32, Fault> {
        let mut bytes = [0; 4];
        self.read(va, &mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    pub fn read_u64(&self, va: u64) -> Result<u64, Fault> {
        let mut bytes = [0; 8];
        self.read(va, &mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    pub fn write_u32(&self, va: u64, value: u32) -> Result<(), Fault> {
        self.write(va, &value.to_le_bytes())
    }

    pub fn write_u64(&self, va: u64, value: u64) -> Result<(), Fault> {
        self.write(va, &value.to_le_bytes())
    }
}

/// The page tables of a context as [`UserVm::tables`] read them: those of the
/// first two levels with their addresses, and those of the last level with the
/// bits of a VA above each.
pub struct Tables {
    upper: Vec<(u64, Vec<u8>)>,
    last: Vec<(u64, u64, Vec<u8>)>,
}

impl Tables {
    /// The bytes that they take.
    pub fn bytes(&self) -> u64 {
        (self.upper.len() + self.last.len()) as u64 * PAGE
    }
}

/// The most bytes of tables that a walk gives back (GR8): those of 32 GiB of
/// VAs. A guest can name one table in each entry above it.
pub const MAX_TABLES_BYTES: u64 = 16 << 20;

/// The bytes of the first table that translate a VA of [`VA_BITS`].
const TOP_BYTES: usize = 8 << (VA_BITS - PAGE_BITS - 2 * LEVEL_BITS);

/// The valid entries of the table `raw`, each its index and its address.
fn valid(raw: &[u8]) -> impl Iterator<Item = (u64, u64)> {
    let entries = raw
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| u64::from_le_bytes(*b));
    let valid = |(i, entry): (usize, u64)| {
        (entry & TYPE_MASK == TYPE_VALID).then_some((i as u64, entry & OUTPUT))
    };
    entries.enumerate().filter_map(valid)
}

/// How many translations the firmware keeps before it drops them all: a
/// bound on the host memory a guest can make it hold (GR8).
pub const CACHED_PAGES: usize = 1 << 14;

/// The firmware's view of the user contexts (GF4, GP-a step 5): the lower
/// half of a context of the table at `ttbs`, its first table base, walked
/// as the kernel's half is, with the translations kept in a cache that a
/// flush request of the driver, a `DestroyContext`, a change of the
/// bound context or the start of a job drops. The cache is the firmware's
/// TLB: the model reads the tables again after any of those, and only
/// then. The kernel invalidates a user context's pages that a `VM_BIND`
/// unmaps or replaces with a broadcast `tlbi` of the CPU (`mmu.rs`,
/// `sm_step_unmap` and `sm_step_remap`), not a flush request, and the
/// model sees no instruction of the CPU, so it drops the cache at each
/// job instead (GZ27c: a sparse bind replaces the scratch pages of an
/// image that an earlier job wrote).
pub struct UserVm {
    memory: GuestMemory,
    ttbs: u64,
    /// The context and its table base that the cache holds pages of.
    bound: Option<(u32, u64)>,
    cache: std::collections::HashMap<u64, u64>,
    /// The reads of the tables so far (GZ33l): one for each entry that a
    /// translation reads, one for each run of entries that
    /// [`UserVm::mapped_ranges`] reads.
    table_reads: u64,
    /// The check of the writes after a job's end, when it is on.
    pub late: late::Watch,
}

impl UserVm {
    pub fn new(memory: GuestMemory, ttbs: u64) -> Self {
        Self {
            memory,
            ttbs,
            bound: None,
            cache: std::collections::HashMap::new(),
            table_reads: 0,
            late: None,
        }
    }

    /// Tell the check of late writes of a write into context `slot`.
    fn wrote(&self, slot: u32, va: u64, phys: u64, bytes: usize) {
        if let Some(late) = &self.late {
            late.wrote(&format!("context {slot}"), va, phys, bytes);
        }
    }

    /// The first table of context `slot`, when its table base is valid:
    /// the base as [`table_base`] reads it, without the context number and
    /// the bits that the walk masks off (N2 of #2247). Every key and every
    /// compare on a context's tables takes this value and not the raw word,
    /// so two words that name the same tables are one address space: one
    /// entry of the texture cache, and no new bind.
    pub fn ttb0(&self, slot: u32) -> Result<u64, Fault> {
        if slot == 0 || slot as usize >= CONTEXTS {
            return Err(Fault::NotUser);
        }
        let at = self.ttbs + u64::from(slot) * 16;
        let ttb = self
            .memory
            .read_obj::<u64>(GuestAddress(at))
            .map_err(|_| Fault::NotRam(at))?;
        if ttb & TTB_VALID == 0 {
            return Err(Fault::NoTable);
        }
        Ok(table_base(ttb))
    }

    /// Guest RAM, as the walker reads it.
    pub fn memory(&self) -> &GuestMemory {
        &self.memory
    }

    /// The context the cache holds, with its table base ([`UserVm::ttb0`]).
    pub fn bound(&self) -> Option<(u32, u64)> {
        self.bound
    }

    /// Bind context `slot`: the cache is dropped when the context or its
    /// table base ([`UserVm::ttb0`]) changed since the last bind.
    pub fn bind(&mut self, slot: u32) -> Result<(), Fault> {
        let ttb = self.ttb0(slot)?;
        if self.bound != Some((slot, ttb)) {
            self.cache.clear();
            self.bound = Some((slot, ttb));
        }
        Ok(())
    }

    /// The start of a job in context `slot`: every translation is dropped,
    /// so the job sees the tables as the kernel left them, whatever `tlbi`
    /// it issued since the last job, and the context is bound.
    pub fn begin_job(&mut self, slot: u32) -> Result<(), Fault> {
        self.cache.clear();
        self.bind(slot)
    }

    /// The physical address of `va` in context `slot`.
    pub fn translate(&mut self, slot: u32, va: u64) -> Result<u64, Fault> {
        if va >> VA_BITS != 0 {
            return Err(Fault::NotUser);
        }
        self.bind(slot)?;
        let page = va & !(PAGE - 1);
        if let Some(phys) = self.cache.get(&page) {
            return Ok(phys | (va & (PAGE - 1)));
        }
        let ttb = self.ttb0(slot)?;
        let phys = walk(&self.memory, ttb, page, &mut self.table_reads)?;
        if self.cache.len() >= CACHED_PAGES {
            self.cache.clear();
        }
        self.cache.insert(page, phys);
        Ok(phys | (va & (PAGE - 1)))
    }

    /// `buf.len()` bytes at `va` of context `slot`, page by page.
    pub fn read(&mut self, slot: u32, va: u64, buf: &mut [u8]) -> Result<(), Fault> {
        let mut done = 0usize;
        while done < buf.len() {
            let at = va.checked_add(done as u64).ok_or(Fault::NotUser)?;
            let room = (PAGE - (at & (PAGE - 1))) as usize;
            let take = room.min(buf.len() - done);
            let phys = self.translate(slot, at)?;
            self.memory
                .read_slice(&mut buf[done..done + take], GuestAddress(phys))
                .map_err(|_| Fault::NotRam(phys))?;
            done += take;
        }
        Ok(())
    }

    /// Write `buf` at `va` of context `slot`, page by page: the GPU's
    /// stores of a job (GD6's write-back).
    pub fn write(&mut self, slot: u32, va: u64, buf: &[u8]) -> Result<(), Fault> {
        let mut done = 0usize;
        while done < buf.len() {
            let at = va.checked_add(done as u64).ok_or(Fault::NotUser)?;
            let room = (PAGE - (at & (PAGE - 1))) as usize;
            let take = room.min(buf.len() - done);
            let phys = self.translate(slot, at)?;
            self.memory
                .write_slice(&buf[done..done + take], GuestAddress(phys))
                .map_err(|_| Fault::NotRam(phys))?;
            self.wrote(slot, at, phys, take);
            done += take;
        }
        Ok(())
    }

    /// Bring `kept`, bytes at `va` of context `slot` as they were read
    /// before, to what guest memory holds now: every byte is read again and
    /// compared, page by page. Gives the parts of `kept` that changed, in
    /// order, each the piece of a page or several that follow one another
    /// (card #3001). At a fault `kept` is part old and part new.
    pub fn refresh(
        &mut self,
        slot: u32,
        va: u64,
        kept: &mut [u8],
    ) -> Result<Vec<std::ops::Range<usize>>, Fault> {
        let mut changed: Vec<std::ops::Range<usize>> = Vec::new();
        let mut now = vec![0u8; PAGE as usize];
        let mut done = 0usize;
        while done < kept.len() {
            let at = va.checked_add(done as u64).ok_or(Fault::NotUser)?;
            let room = (PAGE - (at & (PAGE - 1))) as usize;
            let end = kept.len().min(done + room);
            let now = &mut now[..end - done];
            self.read(slot, at, now)?;
            let kept = &mut kept[done..end];
            if kept != now {
                kept.copy_from_slice(now);
                match changed.last_mut() {
                    Some(last) if last.end == done => last.end = end,
                    _ => changed.push(done..end),
                }
            }
            done = end;
        }
        Ok(changed)
    }

    /// Write the bytes of `new` that differ from `old`, the bytes at `va` of
    /// context `slot` as they were read, and no other: a byte that did not
    /// change may have a new value from the guest since. Each page is
    /// translated once, and only one with a change (card #2998).
    pub fn write_changed(
        &mut self,
        slot: u32,
        va: u64,
        old: &[u8],
        new: &[u8],
    ) -> Result<(), Fault> {
        let mut done = 0usize;
        while done < new.len() {
            let at = va.checked_add(done as u64).ok_or(Fault::NotUser)?;
            let room = (PAGE - (at & (PAGE - 1))) as usize;
            let take = room.min(new.len() - done);
            let (old, new) = (&old[done..done + take], &new[done..done + take]);
            done += take;
            if old == new {
                continue;
            }
            let phys = self.translate(slot, at)?;
            let page = self
                .memory
                .get_slice(GuestAddress(phys), take)
                .map_err(|_| Fault::NotRam(phys))?;
            let mut i = 0;
            while i < take {
                if new[i] == old[i] {
                    i += 1;
                    continue;
                }
                let start = i;
                while i < take && new[i] != old[i] {
                    i += 1;
                }
                page.write_slice(&new[start..i], start)
                    .map_err(|_| Fault::NotRam(phys))?;
            }
            self.wrote(slot, at, phys, take);
        }
        Ok(())
    }

    /// Write `buf` at `va` of context `slot` page by page, each page
    /// through its own translation, and drop each page that no table maps
    /// (GZ27b, GD20: a write to a page that is not bound is dropped): the
    /// write-back of an attachment, which may be a sparse image whose
    /// unbound pages the driver left unmapped. Gives the bytes dropped; any
    /// other fault ends the write.
    pub fn write_bound(&mut self, slot: u32, va: u64, buf: &[u8]) -> Result<u64, Fault> {
        let mut done = 0usize;
        let mut dropped = 0u64;
        while done < buf.len() {
            let at = va.checked_add(done as u64).ok_or(Fault::NotUser)?;
            let room = (PAGE - (at & (PAGE - 1))) as usize;
            let take = room.min(buf.len() - done);
            match self.translate(slot, at) {
                Ok(phys) => {
                    self.memory
                        .write_slice(&buf[done..done + take], GuestAddress(phys))
                        .map_err(|_| Fault::NotRam(phys))?;
                    self.wrote(slot, at, phys, take);
                }
                Err(Fault::NotMapped(_)) => dropped += take as u64,
                Err(f) => return Err(f),
            }
            done += take;
        }
        Ok(dropped)
    }

    /// Every page of context `slot` that maps to RAM, as a VA and a
    /// physical address, in the order of the VAs, read from the tables and
    /// not from the cache: the walk behind GD4's address table. A table
    /// outside RAM ends the walk below it. `limit` bounds the pages (GR8):
    /// the flag is `false` when the context has more.
    pub fn pages(&self, slot: u32, limit: usize) -> Result<(Vec<(u64, u64)>, bool), Fault> {
        let (_, pages, complete) = self.tables(slot, limit)?;
        Ok((pages, complete))
    }

    /// [`UserVm::pages`], with the tables that it read, unless they take more
    /// than [`MAX_TABLES_BYTES`].
    #[allow(clippy::type_complexity)]
    pub fn tables(
        &self,
        slot: u32,
        limit: usize,
    ) -> Result<(Option<Tables>, Vec<(u64, u64)>, bool), Fault> {
        let ttb = self.ttb0(slot)?;
        // The top level translates bits 38:36 only.
        let top = self.table(ttb, TOP_BYTES);
        let mut tables = Some(Tables {
            upper: vec![(ttb, top.clone())],
            last: Vec::new(),
        });
        let mut out = Vec::new();
        for (i2, second) in valid(&top) {
            let raw = self.table(second, PAGE as usize);
            for (i1, last) in valid(&raw) {
                let chunk = i2 << LEVEL_BITS | i1;
                let raw = self.table(last, PAGE as usize);
                for (i0, page) in valid(&raw) {
                    if out.len() == limit {
                        return Ok((tables, out, false));
                    }
                    out.push((chunk << (PAGE_BITS + LEVEL_BITS) | i0 << PAGE_BITS, page));
                }
                tables = tables.filter(|t| t.bytes() < MAX_TABLES_BYTES);
                if let Some(tables) = &mut tables {
                    tables.last.push((chunk, last, raw));
                }
            }
            if let Some(tables) = &mut tables {
                tables.upper.push((second, raw));
            }
        }
        Ok((tables, out, true))
    }

    /// `bytes` bytes of the table at `at`, zeros where it is not RAM.
    fn table(&self, at: u64, bytes: usize) -> Vec<u8> {
        let mut raw = vec![0u8; bytes];
        if self.memory.read_slice(&mut raw, GuestAddress(at)).is_err() {
            raw.fill(0);
        }
        raw
    }

    /// Bring `had`, the tables of a context as a walk read them, to what guest
    /// memory holds now (card #3455). Every byte is read again and compared:
    /// nothing tells the model that the kernel changed an entry. Gives the
    /// last tables that changed, each as the bits of a VA above it and its
    /// pages, `None` where a table above them changed: then the context is to
    /// be walked again.
    #[allow(clippy::type_complexity)]
    pub fn changed_tables(&self, had: &mut Tables) -> Option<Vec<(u64, Vec<(u64, u64)>)>> {
        let mut now = vec![0u8; PAGE as usize];
        let mut same = |at: u64, raw: &mut Vec<u8>| {
            let now = &mut now[..raw.len()];
            if self.memory.read_slice(now, GuestAddress(at)).is_err() {
                now.fill(0);
            }
            let same = *raw == *now;
            if !same {
                raw.copy_from_slice(now);
            }
            same
        };
        if !had.upper.iter_mut().all(|(at, raw)| same(*at, raw)) {
            return None;
        }
        let mut changed = Vec::new();
        for (chunk, at, raw) in &mut had.last {
            if !same(*at, raw) {
                let base = *chunk << (PAGE_BITS + LEVEL_BITS);
                let pages = valid(raw).map(|(i, page)| (base | i << PAGE_BITS, page));
                changed.push((*chunk, pages.collect()));
            }
        }
        Some(changed)
    }

    /// GZ33l: the guest physical pages that the VAs `start..end` of
    /// context `slot` map to, as ranges of whole pages from a first byte to
    /// an end, sorted, each run of adjacent pages one range. A page that
    /// does not map is left out, as is one past the VAs of a user context,
    /// a page under a table outside RAM, and every page when the context
    /// has no table: the pages that [`UserVm::translate`] of each page
    /// gives. The tables are walked once for the whole span, each table
    /// read as one run of the entries the span covers, so the reads are
    /// one for each table and not three for each page. Read from the tables
    /// and not from the cache, as [`UserVm::pages`] is: within a job the
    /// two agree, the cache holding what the tables held at its start.
    pub fn mapped_ranges(&mut self, slot: u32, start: u64, end: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let end = end.min(1 << VA_BITS);
        let start = start & !(PAGE - 1);
        if start >= end {
            return out;
        }
        let Ok(ttb) = self.ttb0(slot) else {
            return out;
        };
        self.ranges_below(ttb, 2, start, end, &mut out);
        out.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(out.len());
        for (first, last) in out {
            match merged.last_mut() {
                Some(prev) if first <= prev.1 => prev.1 = prev.1.max(last),
                _ => merged.push((first, last)),
            }
        }
        merged
    }

    /// The pages that the entries of `table`, a table of `level`, map for
    /// the VAs `start..end`, which lie under one entry of the level above,
    /// added to `out` in the order of the VAs, adjacent pages as one range.
    fn ranges_below(
        &mut self,
        table: u64,
        level: u32,
        start: u64,
        end: u64,
        out: &mut Vec<(u64, u64)>,
    ) {
        let shift = PAGE_BITS + level * LEVEL_BITS;
        let mask = (1u64 << LEVEL_BITS) - 1;
        let first = (start >> shift) & mask;
        let last = ((end - 1) >> shift) & mask;
        let base = start & !((1u64 << (shift + LEVEL_BITS)) - 1);
        let count = (last - first + 1) as usize;
        let mut raw = vec![0u8; count * 8];
        self.table_reads += 1;
        let entries: Vec<Option<u64>> = if self
            .memory
            .read_slice(&mut raw, GuestAddress(table + first * 8))
            .is_ok()
        {
            raw.as_chunks::<8>()
                .0
                .iter()
                .map(|b| Some(u64::from_le_bytes(*b)))
                .collect()
        } else {
            // A run across the end of RAM: each entry alone, as a
            // translation reads it.
            self.table_reads -= 1;
            (first..=last)
                .map(|i| {
                    self.table_reads += 1;
                    self.memory
                        .read_obj::<u64>(GuestAddress(table + i * 8))
                        .ok()
                })
                .collect()
        };
        for (i, entry) in (first..=last).zip(entries) {
            let Some(entry) = entry else { continue };
            if entry & TYPE_MASK != TYPE_VALID {
                continue;
            }
            let at = base | (i << shift);
            let next = entry & OUTPUT;
            if level == 0 {
                match out.last_mut() {
                    Some(prev) if prev.1 == next => prev.1 = next + PAGE,
                    _ => out.push((next, next + PAGE)),
                }
            } else {
                let sub_start = start.max(at);
                let sub_end = end.min(at + (1 << shift));
                self.ranges_below(next, level - 1, sub_start, sub_end, out);
            }
        }
    }

    /// The reads of the tables so far, by translations and by
    /// [`UserVm::mapped_ranges`] (GZ33l).
    pub fn table_reads(&self) -> u64 {
        self.table_reads
    }

    /// How many translations the cache holds.
    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    /// A flush request: drop the translations of `size` bytes from `start`
    /// when they are of the bound context `slot`.
    pub fn flush(&mut self, slot: u32, start: u64, size: u64) {
        if self.bound.map(|(bound, _)| bound) != Some(slot) {
            return;
        }
        let end = start.saturating_add(size);
        self.cache
            .retain(|page, _| *page + PAGE <= start || *page >= end);
    }

    /// Drop every translation.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.bound = None;
    }
}

/// The number that the driver and the firmware each write into the
/// handoff when they are there, at 13.5. Each interface has its own
/// ([`super::initdata::Table::magic`]).
pub const MAGIC: u64 = 0x4b1d_0000_0000_0002;

/// The fields of the handoff (`struct Handoff` of `mmu.rs`).
pub mod handoff {
    pub const MAGIC_AP: u64 = 0x00;
    pub const MAGIC_FW: u64 = 0x08;
    pub const LOCK_AP: u64 = 0x10;
    pub const LOCK_FW: u64 = 0x11;
    pub const TURN: u64 = 0x14;
    pub const CUR_SLOT: u64 = 0x18;
    /// The flush slots: one for each context and one more, each a state,
    /// an address and a size of 8 bytes.
    pub const FLUSH: u64 = 0x20;
    pub const FLUSH_SLOTS: u64 = super::CONTEXTS as u64 + 1;
    pub const FLUSH_SIZE: u64 = 24;
    /// The states of a flush slot: the driver writes 1 with the range,
    /// the firmware 2 when it flushed, and the driver 0 after.
    pub const FLUSH_REQUESTED: u64 = 1;
    pub const FLUSH_DONE: u64 = 2;
    pub const UNK2: u64 = FLUSH + FLUSH_SLOTS * FLUSH_SIZE;
    pub const UNK3: u64 = UNK2 + 8;
    /// The size of the structure, which the region must hold.
    pub const SIZE: u64 = UNK3 + 8;
}

/// How many times the firmware looks at the AP's side of the lock before
/// it gives up for now: a count, not a time, so a guest that holds the lock
/// cannot stall the device model.
pub const LOCK_TRIES: u32 = 1 << 16;

/// The handoff at the physical address `base`, from the firmware's side.
pub struct Handoff<'a> {
    memory: &'a GuestMemory,
    base: u64,
}

impl<'a> Handoff<'a> {
    pub fn new(memory: &'a GuestMemory, base: u64) -> Self {
        Self { memory, base }
    }

    fn load_u8(&self, offset: u64) -> u8 {
        self.memory
            .load(GuestAddress(self.base + offset), Ordering::SeqCst)
            .unwrap_or(0)
    }

    fn load_u32(&self, offset: u64) -> u32 {
        self.memory
            .load(GuestAddress(self.base + offset), Ordering::SeqCst)
            .unwrap_or(0)
    }

    fn store_u8(&self, offset: u64, value: u8) {
        let _ = self
            .memory
            .store(value, GuestAddress(self.base + offset), Ordering::SeqCst);
    }

    fn store_u32(&self, offset: u64, value: u32) {
        let _ = self
            .memory
            .store(value, GuestAddress(self.base + offset), Ordering::SeqCst);
    }

    /// The firmware takes the lock: `false` when the AP held it through
    /// [`LOCK_TRIES`] looks, and then the firmware does not hold it.
    pub fn try_lock(&self) -> bool {
        self.store_u8(handoff::LOCK_FW, 1);
        std::sync::atomic::fence(Ordering::SeqCst);
        let mut tries = 0u32;
        while self.load_u8(handoff::LOCK_AP) != 0 {
            if self.load_u32(handoff::TURN) != 1 {
                // The AP's turn: step back until it gives the turn over.
                self.store_u8(handoff::LOCK_FW, 0);
                while self.load_u32(handoff::TURN) != 1 {
                    tries += 1;
                    if tries > LOCK_TRIES {
                        return false;
                    }
                    std::hint::spin_loop();
                }
                self.store_u8(handoff::LOCK_FW, 1);
                std::sync::atomic::fence(Ordering::SeqCst);
            }
            tries += 1;
            if tries > LOCK_TRIES {
                self.store_u8(handoff::LOCK_FW, 0);
                return false;
            }
            std::hint::spin_loop();
        }
        std::sync::atomic::fence(Ordering::Acquire);
        true
    }

    /// The firmware gives the lock back, and the turn to the AP.
    pub fn unlock(&self) {
        self.store_u32(handoff::TURN, 0);
        std::sync::atomic::fence(Ordering::Release);
        self.store_u8(handoff::LOCK_FW, 0);
    }

    /// The firmware says it is there: `magic` in its field, under the
    /// lock. `false` when the lock was not to be had.
    pub fn write_magic(&self, magic: u64) -> bool {
        if !self.try_lock() {
            return false;
        }
        let _ = self
            .memory
            .write_obj(magic, GuestAddress(self.base + handoff::MAGIC_FW));
        self.unlock();
        true
    }

    /// The context that the firmware has bound for the lower half: 0 for
    /// none.
    pub fn current_slot(&self) -> u32 {
        self.load_u32(handoff::CUR_SLOT)
    }

    /// The firmware binds context `slot` for the lower half (under the
    /// lock, which the caller holds).
    pub fn set_current_slot(&self, slot: u32) {
        self.store_u32(handoff::CUR_SLOT, slot);
    }

    /// The state, the address and the size of flush slot `slot`.
    pub fn flush_request(&self, slot: u32) -> (u64, u64, u64) {
        let at = handoff::FLUSH + u64::from(slot) * handoff::FLUSH_SIZE;
        (
            self.read_u64(at),
            self.read_u64(at + 8),
            self.read_u64(at + 16),
        )
    }

    /// The firmware says it did flush slot `slot`'s range: state 2.
    pub fn flush_done(&self, slot: u32) {
        let at = handoff::FLUSH + u64::from(slot) * handoff::FLUSH_SIZE;
        let _ = self.memory.store(
            handoff::FLUSH_DONE,
            GuestAddress(self.base + at),
            Ordering::SeqCst,
        );
    }

    /// What is at the field `offset`, for a test.
    pub fn read_u64(&self, offset: u64) -> u64 {
        self.memory
            .read_obj(GuestAddress(self.base + offset))
            .unwrap_or(0)
    }
}
