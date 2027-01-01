//! The fast TLB of compiled code (3e DESIGN.md H7): what the inlined load
//! and store sequences of `emit` read, and the operations by which the
//! owner of a CPU fills and flushes it. The owner decides what goes in
//! (H7a) and when it goes (H7b): this file knows no guest architecture.
//!
//! The fast TLB is not a second translation: every entry is a copy of what
//! the architectural TLB of the CPU holds, filled where the Rust load and
//! store paths reach RAM through the host address of that entry (card S3),
//! and dropped with it. It has four tables, one for reads and one for
//! writes of each of two levels, each of `ENTRIES` entries direct-mapped by
//! the 4 KiB page of the virtual address. An entry holds:
//!
//! - `tag`: the number of the page, its virtual address shifted right by 12
//!   bits (card #3133: the shift is three bytes shorter than a mask). An
//!   empty entry holds `EMPTY`, which no page number equals.
//! - `addend`: the host address of a byte is its virtual address plus this.
//! - `watch`: the address of the watch word of the physical page (card S3).
//!   A store reads it after its write and tells the owner when it is odd.
//!   Only a write entry needs it.
//! - `phys`: the physical address of the page, which compiled code does not
//!   read: the owner drops the write entries of a page that gets
//!   translated code by it (H11a). Its low bits hold the class of the entry,
//!   by which the owner drops the entries whose rights changed
//!   (`drop_classes`, macos-m1 card #3836).
//!
//! The inlined lookup takes the entry at the place of the page of the
//! first byte of the access and compares the page of its last byte
//! (`va + size - 1`) with the tag (N10, card T3-D1). So an access that is
//! not aligned to its size hits where it stays in its page, and one that
//! crosses into the next page misses: the page of its last byte has
//! another place. The alignment that a memory asks of an address is not
//! checked here: an owner fills no entry for a page whose memory asks it.
//!
//! The TLB keeps `SETS` sets of the four tables, one for each of the
//! address spaces (the ASIDs of aarch64) used last, and compiled code reads
//! the set of the space of now (card V6). A switch to a space that kept its
//! set keeps its entries: a kernel's across its entries and exits, and a
//! process's across a switch to another and back. An entry also knows,
//! outside what compiled code reads, whether its mapping holds for every
//! address space (a global mapping of aarch64): a set given to a new space
//! keeps those, and an invalidation of a space drops only the others.
//!
//! A set knows which places are filled, one bit for each, and for each 64
//! places the classes that they can have. A flush, a drop and the search of
//! the write entries of a page that gets code visit filled places alone, so
//! that their cost follows what the TLB holds and not its size, and an
//! invalidation by address reads no entry where none is. Each takes the
//! entries that it names and no other (macos-m1 card #3836). A boot flushes
//! about a million times (card J12: a sweep of the whole tables each time took
//! 2.9 s of a boot at 4,096 entries and 55 s at 65,536).

/// The entries of one table: 16 MiB of guest pages, the four tables 512 KiB.
/// Of the misses of a login of macOS 27.3.1 at 1,024 entries, 45 % of the reads
/// at EL0 and 32 % of those at EL1 are hits at this size (macos-m1 card #3836).
/// With 256 nine of ten misses that the main TLB held found another page in the
/// place (card #3048). The curve of card J12 (3e DESIGN.md J12a, J12d) is of one
/// process at a time, which gains little.
pub const ENTRIES: usize = 4096;
/// Log2 of the bytes of one entry.
pub const ENTRY_BITS: u32 = 5;
/// The tag of an empty entry. A page number has no bit set above bit 51,
/// so it never equals this.
pub const EMPTY: u64 = u64::MAX;

/// The most mappings larger than a page that the TLB keeps apart. With
/// more, every invalidation by address drops everything.
const LARGE: usize = 64;

/// The largest mapping, as the bits of a page number inside it, whose
/// entries an invalidation by address finds at their places: `1 << SMALL`
/// places at most, 16 for a page of 64K. The pages of a guest with the 16K
/// granule (phase-aarch64-v8x K3, card Y7) are each four entries at four
/// places next to each other, and a guest has far more than `LARGE` of
/// them: kept in `large`, they made every invalidation drop everything.
const SMALL: u32 = 4;

/// The classes that an entry can have (`FastTlb::fill_class`).
pub const CLASSES: u32 = 16;

/// Log2 of the pages of a region (32 MiB) and the most regions that a set
/// remembers. A drop of a long range visits no set without a region in it.
const REGION: u32 = 13;
const REGIONS: usize = 32;

/// The words of a bitmap with a bit for each place of the four tables.
const WORDS: usize = 4 * ENTRIES / 64;

/// The words of the filter of the physical pages that write entries name,
/// one bit for a page by its low bits. An entry that went leaves its bit.
const WRITTEN: usize = 512;

/// The most places that the TLB remembers as marked (`FastTlb::mark`). With
/// more, a drop of the marked entries drops everything.
const MARKED: usize = 64;

/// One entry, as compiled code reads it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub tag: u64,
    pub addend: u64,
    pub watch: u64,
    pub phys: u64,
}

const _: () = assert!(std::mem::size_of::<Entry>() == 1 << ENTRY_BITS);

impl Entry {
    /// The class of the entry (`FastTlb::fill_class`).
    #[inline(always)]
    fn class(&self) -> u32 {
        self.phys as u32 % CLASSES
    }
}

const NOTHING: Entry = Entry {
    tag: EMPTY,
    addend: 0,
    watch: 0,
    phys: 0,
};

/// A table that holds nothing: compiled code reads it in place of a real
/// one where nothing may hit, for example the writes while an exclusive
/// mark is set. Nothing writes it.
pub static EMPTY_TABLE: [Entry; ENTRIES] = [NOTHING; ENTRIES];

/// The offsets in an entry, for the emitter.
pub(crate) const TAG: i32 = 0;
pub(crate) const ADDEND: i32 = 8;
pub(crate) const WATCH: i32 = 16;

/// Two entries, so that an entry never crosses a cache line of the host.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct Line([Entry; 2]);

const EMPTY_LINE: Line = Line([NOTHING; 2]);

/// The sets of tables that the TLB keeps, one for each of the address
/// spaces used last (card V6). A switch to a space that has a set keeps
/// its entries. A kernel with page tables apart from its processes (KPTI)
/// changes its address space at every entry and every exit, and a process
/// switch brings two more.
/// macOS runs more than four processes in turn: with four sets one of eight
/// misses at EL0 was of a set that had gone to another space (macos-m1 card
/// #3836).
pub const SETS: usize = 8;

/// What the entries of a set can be, so that a drop that names none of them
/// visits no entry (macos-m1 card #3836). An entry that went can still be in
/// it, until a drop visits every entry.
struct Summary {
    /// The regions of the virtual pages. `None`: more than `REGIONS`.
    regions: Option<Vec<u64>>,
    /// The filter of the physical pages of the write entries.
    written: Box<[u64; WRITTEN]>,
}

impl Summary {
    fn new() -> Self {
        Self {
            regions: Some(Vec::with_capacity(REGIONS)),
            written: Box::new([0; WRITTEN]),
        }
    }

    fn clear(&mut self) {
        *self.written = [0; WRITTEN];
        match &mut self.regions {
            Some(regions) => regions.clear(),
            None => self.regions = Some(Vec::with_capacity(REGIONS)),
        }
    }

    /// The word and the bit of the filter for the physical page of `phys`.
    #[inline]
    fn place(phys: u64) -> (usize, u64) {
        let page = phys >> 12;
        let page = page ^ (page >> 15);
        ((page >> 6) as usize % WRITTEN, 1 << (page % 64))
    }

    /// Whether a write entry can name the physical page of `phys`.
    fn writes(&self, phys: u64) -> bool {
        let (word, bit) = Self::place(phys);
        self.written[word] & bit != 0
    }

    #[inline]
    fn add(&mut self, entry: &Entry, write: bool) {
        if write {
            let (word, bit) = Self::place(entry.phys);
            self.written[word] |= bit;
        }
        let region = entry.tag >> REGION;
        if let Some(regions) = &mut self.regions
            && !regions.contains(&region)
        {
            if regions.len() < REGIONS {
                regions.push(region);
            } else {
                self.regions = None;
            }
        }
    }
}

/// The four tables of one address space, one after the other: table
/// `2 * level + write`. Level 0 serves a block of the lower level of the
/// guest (EL0 of aarch64), level 1 the upper one. On the heap: at a larger
/// `ENTRIES` the tables are more than a stack holds.
struct Set {
    /// No line until the set is used the first time (`Set::ready`).
    lines: Box<[Line]>,
    /// One bit a place, table after table: the entry there holds something.
    held: Box<[u64; WORDS]>,
    /// One bit a place: the entry there was filled from a mapping that holds
    /// for every address space.
    global: Box<[u64; WORDS]>,
    /// For each word of `held` the classes that its entries can have, a bit
    /// for each.
    classes: Box<[u16; WORDS]>,
    /// Entries that hold something, so that a flush of an empty set costs
    /// nothing.
    used: usize,
    /// The mappings larger than a page that entries were filled from since
    /// the last flush of everything, as a page of the mapping and the bits
    /// of a page number inside it. `None`: more than `LARGE`.
    large: Option<Vec<(u64, u32)>>,
    /// The sizes of the mappings not larger than `SMALL` and larger than a
    /// page that entries were filled from since the last flush of
    /// everything: bit `n` for a mapping of `1 << n` pages.
    small: u32,
    summary: Summary,
    /// The address space whose entries the set holds, beside the global
    /// ones. `None`: none yet.
    space: Option<u16>,
    /// When the set was last the one in use, for the choice of a set to
    /// give to a new space.
    used_at: u64,
}

const _: () = assert!(CLASSES == u16::BITS);

impl Set {
    fn new() -> Self {
        Self {
            lines: Box::default(),
            held: Box::new([0; WORDS]),
            global: Box::new([0; WORDS]),
            classes: Box::new([0; WORDS]),
            used: 0,
            large: Some(Vec::new()),
            small: 0,
            summary: Summary::new(),
            space: None,
            used_at: 0,
        }
    }

    /// Have the tables: compiled code reads them from now on.
    fn ready(&mut self) {
        if self.lines.is_empty() {
            self.lines = vec![EMPTY_LINE; 2 * ENTRIES].into_boxed_slice();
        }
    }

    /// The entry at `at` of the tables, table after table.
    #[inline(always)]
    fn entry(&self, at: usize) -> &Entry {
        &self.lines[at / 2].0[at % 2]
    }

    #[inline(always)]
    fn entry_mut(&mut self, at: usize) -> &mut Entry {
        &mut self.lines[at / 2].0[at % 2]
    }

    /// Drop the entry at `at`, which holds something.
    #[inline]
    fn clear(&mut self, at: usize) {
        *self.entry_mut(at) = NOTHING;
        self.held[at / 64] &= !(1 << (at % 64));
        self.used -= 1;
    }

    /// Drop every entry. Whether it held one.
    fn flush(&mut self) -> bool {
        self.large = Some(Vec::new());
        self.small = 0;
        if self.used == 0 {
            return false;
        }
        if self.used > ENTRIES {
            self.lines.fill(EMPTY_LINE);
            self.held.fill(0);
        } else {
            for word in 0..WORDS {
                let mut held = std::mem::take(&mut self.held[word]);
                while held != 0 {
                    *self.entry_mut(word * 64 + held.trailing_zeros() as usize) = NOTHING;
                    held &= held - 1;
                }
            }
        }
        self.classes.fill(0);
        self.used = 0;
        self.summary.clear();
        true
    }

    /// Drop every entry that is `gone`, by its place and what it holds. The
    /// summary is of those that stay from then on.
    fn drop_where(&mut self, gone: impl Fn(usize, &Entry) -> bool) {
        self.summary.clear();
        for word in 0..WORDS {
            let mut held = self.held[word];
            let mut classes = 0;
            while held != 0 {
                let at = word * 64 + held.trailing_zeros() as usize;
                held &= held - 1;
                let entry = *self.entry(at);
                if gone(at, &entry) {
                    self.clear(at);
                } else {
                    classes |= 1 << entry.class();
                    self.summary.add(&entry, Self::writes(at));
                }
            }
            self.classes[word] = classes;
        }
    }

    /// Whether the place `at` is in a table for writes.
    #[inline(always)]
    fn writes(at: usize) -> bool {
        at / ENTRIES % 2 == 1
    }

    /// Drop the entries of `classes`. Whether it visited one.
    fn drop_classes(&mut self, classes: u16) -> bool {
        if self.used == 0 {
            return false;
        }
        let mut visited = false;
        for word in 0..WORDS {
            if self.classes[word] & classes == 0 {
                continue;
            }
            let mut held = self.held[word];
            while held != 0 {
                let at = word * 64 + held.trailing_zeros() as usize;
                held &= held - 1;
                visited = true;
                if classes >> self.entry(at).class() & 1 != 0 {
                    self.clear(at);
                }
            }
            self.classes[word] &= !classes;
        }
        visited
    }

    /// Drop the entries of the mappings that hold one of the `count` pages
    /// from `first`, compared in the `significant` bits. Whether there can
    /// have been one.
    fn flush_range(&mut self, first: u64, count: u64, significant: u64) -> bool {
        // Whether `pages` pages from `start` have one in the range.
        let meets = |start: u64, pages: u64, first: u64, count: u64| {
            start.wrapping_sub(first) & significant < count
                || first.wrapping_sub(start) & significant < pages
        };
        if self.used == 0 {
            return false;
        }
        // An entry of a larger mapping goes with all of it, wherever its
        // page is.
        let in_large = self.large.as_ref().is_none_or(|large| {
            large.iter().any(|&(page, within)| {
                meets(page & !((1 << within) - 1), 1 << within, first, count)
            })
        });
        if in_large {
            return self.flush();
        }
        // The range out to the ends of the largest of the small mappings.
        let more = (1u64 << SMALL) - 1;
        let start = first & !more;
        let count = (first - start + count + more) & !more;
        let near = self.summary.regions.as_ref().is_none_or(|regions| {
            regions
                .iter()
                .any(|&region| meets(region << REGION, 1 << REGION, start, count))
        });
        if near {
            self.drop_where(|_, entry| entry.tag.wrapping_sub(start) & significant < count);
        }
        near
    }

    /// Drop every entry that is not global. Whether it held one.
    fn drop_local(&mut self) -> bool {
        if self.used == 0 {
            return false;
        }
        for word in 0..WORDS {
            let mut local = self.held[word] & !self.global[word];
            while local != 0 {
                self.clear(word * 64 + local.trailing_zeros() as usize);
                local &= local - 1;
            }
        }
        true
    }

    /// Drop every entry of the two tables of `level`. Whether it held one.
    fn drop_level(&mut self, level: usize) -> bool {
        if self.used == 0 {
            return false;
        }
        let first = (level & 1) * WORDS / 2;
        for word in first..first + WORDS / 2 {
            let mut held = self.held[word];
            while held != 0 {
                self.clear(word * 64 + held.trailing_zeros() as usize);
                held &= held - 1;
            }
        }
        true
    }

    /// Drop what an invalidation of the virtual page number `page` names,
    /// compared in its `significant` bits.
    fn flush_page(&mut self, page: u64, significant: u64) {
        if self.used == 0 {
            return;
        }
        let in_large = self.large.as_ref().is_none_or(|large| {
            large
                .iter()
                .any(|&(other, within)| ((other ^ page) & significant) >> within == 0)
        });
        if in_large {
            self.flush();
            return;
        }
        // The pages of the largest of the small mappings that holds the page
        // are next to each other. The size of the mapping of an entry is not
        // known: the pages of the largest go, more than must. Another page
        // that has one of these places stays.
        let within = u32::BITS - self.small.leading_zeros();
        let within = within.saturating_sub(1).min(SMALL);
        let index = page as usize & (ENTRIES - 1) & !((1 << within) - 1);
        let places = ((1u64 << (1 << within)) - 1) << (index % 64);
        for table in 0..4 {
            let word = (table * ENTRIES + index) / 64;
            let mut held = self.held[word] & places;
            while held != 0 {
                let at = word * 64 + held.trailing_zeros() as usize;
                held &= held - 1;
                if ((self.entry(at).tag ^ page) & significant) >> within == 0 {
                    self.clear(at);
                }
            }
        }
    }

    /// Drop the entry at `at` of the tables, table after table. Whether it
    /// held one.
    fn drop_at(&mut self, at: usize) -> bool {
        let held = self.held[at / 64] >> (at % 64) & 1 != 0;
        if held {
            self.clear(at);
        }
        held
    }

    /// Drop the write entries of the physical page `page`. Whether it
    /// visited an entry.
    fn drop_writes(&mut self, page: u64) -> bool {
        if self.used == 0 || !self.summary.writes(page) {
            return false;
        }
        for level in 0..2 {
            let first = FastTlb::place(level, true, 0) / 64;
            for word in first..first + ENTRIES / 64 {
                let mut held = self.held[word];
                while held != 0 {
                    let at = word * 64 + held.trailing_zeros() as usize;
                    held &= held - 1;
                    if self.entry(at).phys & !0xfff == page {
                        self.clear(at);
                    }
                }
            }
        }
        true
    }
}

/// The fast TLB of one CPU: `SETS` sets of four tables, of which compiled
/// code reads the set of the address space of now (`switch`).
pub struct FastTlb {
    sets: Box<[Set; SETS]>,
    /// The set of the address space of now.
    active: usize,
    /// The count of switches, the clock of `Set::used_at`.
    clock: u64,
    /// The entries that the owner marked since the last drop of the marked
    /// ones or flush (`mark`), as the set and the place in its tables. An
    /// entry can be gone since, or be another one. `None`: more than
    /// `MARKED`.
    marked: Option<Vec<(u8, u32)>>,
    /// Fills and the flushes of everything, for the counts of the owner.
    pub fills: u64,
    pub flushes: u64,
    /// The drops of the entries that are not global (`drop_local`,
    /// `drop_space`) on a set that held something.
    pub local_drops: u64,
    /// The drops of one level (`flush_level`) that found a set that held
    /// something.
    pub level_drops: u64,
    /// The switches to another address space: to one that kept its set,
    /// and to one that took the set used longest ago.
    pub kept: u64,
    pub taken: u64,
    /// The searches of the write tables for a page that gets code
    /// (`drop_writes` on a TLB that holds something), and the time that
    /// the flushes and those searches took, for the cost of a size.
    pub scans: u64,
    pub flush_ns: u64,
}

impl FastTlb {
    pub fn new() -> Box<Self> {
        let mut sets = Box::new(std::array::from_fn(|_| Set::new()));
        let first: &mut [Set; SETS] = &mut sets;
        first[0].ready();
        Box::new(Self {
            sets,
            active: 0,
            clock: 0,
            marked: Some(Vec::with_capacity(MARKED)),
            fills: 0,
            flushes: 0,
            local_drops: 0,
            level_drops: 0,
            kept: 0,
            taken: 0,
            scans: 0,
            flush_ns: 0,
        })
    }

    #[inline(always)]
    fn index(va: u64) -> usize {
        (va >> 12) as usize & (ENTRIES - 1)
    }

    /// The place of the entry `index` of the table of `level` for reads or
    /// for writes.
    #[inline(always)]
    fn place(level: usize, write: bool, index: usize) -> usize {
        ((level & 1) * 2 + usize::from(write)) * ENTRIES + index
    }

    #[inline(always)]
    fn set(&self) -> &Set {
        &self.sets[self.active]
    }

    #[inline(always)]
    fn set_mut(&mut self) -> &mut Set {
        &mut self.sets[self.active]
    }

    /// The table of `level` for reads or for writes of the address space of
    /// now, as compiled code takes it. A `switch` to another space moves
    /// it: the owner gives compiled code the tables again after one.
    pub fn table(&self, level: usize, write: bool) -> *const Entry {
        let lines = self.set().lines.as_ptr().cast::<Entry>();
        // In the allocation: a place is less than its length in entries.
        lines.wrapping_add(Self::place(level, write, 0))
    }

    /// Serve the address space `space` from now on: from the set that it
    /// had, with what that set kept, or from the set used longest ago,
    /// with only its global entries. The owner tells every invalidation to every set, so a kept
    /// set holds no entry that the TLB of the CPU dropped.
    pub fn switch(&mut self, space: u16) {
        if self.set().space == Some(space) {
            return;
        }
        self.clock += 1;
        let clock = self.clock;
        self.set_mut().used_at = clock;
        if let Some(at) = self.sets.iter().position(|set| set.space == Some(space)) {
            self.active = at;
            self.kept += 1;
        } else {
            let at = (0..SETS)
                .min_by_key(|&at| (self.sets[at].space.is_some(), self.sets[at].used_at))
                .unwrap_or(0);
            // Its global entries hold for every space, and stay.
            let start = std::time::Instant::now();
            let set = &mut self.sets[at];
            if set.drop_local() {
                self.local_drops += 1;
                self.flush_ns += start.elapsed().as_nanos() as u64;
            }
            set.space = Some(space);
            self.active = at;
            self.taken += 1;
        }
        let set = self.set_mut();
        set.used_at = clock;
        set.ready();
    }

    /// The entry that an access of `bytes` bytes at `va` hits, as the
    /// inlined lookup finds it: at the place of the page of `va`, with the
    /// page of the last byte as its tag.
    pub fn lookup(&self, level: usize, write: bool, va: u64, bytes: u8) -> Option<&Entry> {
        let entry = self.set().entry(Self::place(level, write, Self::index(va)));
        let last = va.wrapping_add(u64::from(bytes.max(1)) - 1);
        (last >> 12 == entry.tag).then_some(entry)
    }

    /// Keep the page of `va` for `level` in the set of now: its host page at
    /// `host`, its watch word at `watch` (0 for a read entry), its physical
    /// address `phys`, from a mapping of `1 << span` bytes that holds for
    /// every address space when `global`. The caller checked what H7a asks.
    #[allow(clippy::too_many_arguments)]
    pub fn fill(
        &mut self,
        level: usize,
        write: bool,
        va: u64,
        host: usize,
        watch: usize,
        phys: u64,
        span: u8,
        global: bool,
    ) {
        self.fill_class(level, write, va, host, watch, phys, span, global, 0);
    }

    /// `fill` with the class of the entry, below `CLASSES`: what
    /// `drop_classes` names.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_class(
        &mut self,
        level: usize,
        write: bool,
        va: u64,
        host: usize,
        watch: usize,
        phys: u64,
        span: u8,
        global: bool,
        class: u8,
    ) {
        let class = u32::from(class) % CLASSES;
        let at = Self::place(level, write, Self::index(va));
        let set = &mut self.sets[self.active];
        let bit = 1u64 << (at % 64);
        set.used += usize::from(set.held[at / 64] & bit == 0);
        set.held[at / 64] |= bit;
        set.classes[at / 64] |= 1 << class;
        let entry = Entry {
            tag: va >> 12,
            addend: (host as u64).wrapping_sub(va & !0xfff),
            watch: watch as u64,
            phys: phys & !0xfff | u64::from(class),
        };
        *set.entry_mut(at) = entry;
        set.summary.add(&entry, write);
        if global {
            set.global[at / 64] |= bit;
        } else {
            set.global[at / 64] &= !bit;
        }
        self.fills += 1;
        let within = u32::from(span).saturating_sub(12);
        if (1..=SMALL).contains(&within) {
            set.small |= 1 << within;
        } else if within != 0
            && let Some(large) = &mut set.large
            && !large
                .iter()
                .any(|&(page, bits)| bits == within && (page ^ (va >> 12)) >> within == 0)
        {
            if large.len() < LARGE {
                large.push((va >> 12, within));
            } else {
                set.large = None;
            }
        }
    }

    /// Mark the entry that was filled last for the page of `va`, in the set
    /// of now: it goes with `drop_marked`.
    pub fn mark(&mut self, level: usize, write: bool, va: u64) {
        let place = (
            self.active as u8,
            Self::place(level, write, Self::index(va)) as u32,
        );
        if let Some(marked) = &mut self.marked
            && !marked.contains(&place)
        {
            if marked.len() < MARKED {
                marked.push(place);
            } else {
                self.marked = None;
            }
        }
    }

    /// Drop every marked entry, in the set where it was marked, and maybe
    /// one that took its place since. The others stay. Whether there was
    /// something to drop.
    #[inline]
    pub fn drop_marked(&mut self) -> bool {
        match &mut self.marked {
            Some(marked) if marked.is_empty() => false,
            Some(marked) => {
                let mut dropped = false;
                for (set, at) in marked.drain(..) {
                    dropped |= self.sets[usize::from(set)].drop_at(at as usize);
                }
                dropped
            }
            None => {
                self.flush();
                true
            }
        }
    }

    /// Drop every entry of every set.
    pub fn flush(&mut self) {
        match &mut self.marked {
            Some(marked) => marked.clear(),
            None => self.marked = Some(Vec::with_capacity(MARKED)),
        }
        let start = std::time::Instant::now();
        let mut flushed = false;
        for set in self.sets.iter_mut() {
            flushed |= set.flush();
        }
        if flushed {
            self.flushes += 1;
            self.flush_ns += start.elapsed().as_nanos() as u64;
        }
    }

    /// Drop the entries of the set of now that are not global: its
    /// address space changed under the same number (card V6). The global
    /// entries stay, as they stay in the TLB of the CPU.
    pub fn drop_local(&mut self) {
        let start = std::time::Instant::now();
        if self.set_mut().drop_local() {
            self.local_drops += 1;
            self.flush_ns += start.elapsed().as_nanos() as u64;
        }
    }

    /// Drop the entries of the two tables of `level` in every set: what
    /// the owner checked the accesses of that level under changed, and
    /// the other level keeps its entries (riscv64 3c card C3).
    pub fn flush_level(&mut self, level: usize) {
        let start = std::time::Instant::now();
        let mut dropped = false;
        for set in self.sets.iter_mut() {
            dropped |= set.drop_level(level);
        }
        if dropped {
            self.level_drops += 1;
            self.flush_ns += start.elapsed().as_nanos() as u64;
        }
    }

    /// Drop the entries of the address space `space` that are not global,
    /// in the set that holds them if one does.
    pub fn drop_space(&mut self, space: u16) {
        let start = std::time::Instant::now();
        if let Some(set) = self.sets.iter_mut().find(|set| set.space == Some(space))
            && set.drop_local()
        {
            self.local_drops += 1;
            self.flush_ns += start.elapsed().as_nanos() as u64;
        }
    }

    /// Drop what an invalidation of the virtual page number `page` names,
    /// compared in its `significant` bits, in every set: the entries of the
    /// page and of those that can share its mapping, or everything of a set when an entry of
    /// it may come from a larger mapping that holds the page.
    pub fn flush_page(&mut self, page: u64, significant: u64) {
        for set in self.sets.iter_mut() {
            set.flush_page(page, significant);
        }
    }

    /// Drop the entries of the mappings that hold one of the `count` pages
    /// from the page number `first`, compared in the `significant` bits, in
    /// every set (macos-m1 card #3836).
    pub fn flush_range(&mut self, first: u64, count: u64, significant: u64) {
        let start = std::time::Instant::now();
        let mut dropped = false;
        for set in self.sets.iter_mut() {
            dropped |= set.flush_range(first, count, significant);
        }
        if dropped {
            self.flush_ns += start.elapsed().as_nanos() as u64;
        }
    }

    /// Drop the entries of `classes`, a bit for each, in every set: the
    /// rights that the owner filled them under changed (macos-m1 card
    /// #3836).
    pub fn drop_classes(&mut self, classes: u16) {
        let start = std::time::Instant::now();
        let mut dropped = false;
        for set in self.sets.iter_mut() {
            dropped |= set.drop_classes(classes);
        }
        if dropped {
            self.flush_ns += start.elapsed().as_nanos() as u64;
        }
    }

    /// Drop the write entries of the physical page that holds `phys` in
    /// every set: it holds translated code from now on (H11a).
    pub fn drop_writes(&mut self, phys: u64) {
        let start = std::time::Instant::now();
        let page = phys & !0xfff;
        let mut searched = false;
        for set in self.sets.iter_mut() {
            searched |= set.drop_writes(page);
        }
        if searched {
            self.scans += 1;
            self.flush_ns += start.elapsed().as_nanos() as u64;
        }
    }

    /// The entries that hold something, in every set.
    pub fn len(&self) -> usize {
        self.sets.iter().map(|set| set.used).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Card #2980: a drop of the marked entries takes those of every set and
    /// no other, and with more marks than the TLB keeps it takes all.
    #[test]
    fn a_drop_of_the_marked_entries_keeps_the_others() {
        let mut tlb = FastTlb::new();
        let fill = |tlb: &mut FastTlb, write, va: u64| {
            tlb.fill(1, write, va, 0x7000_0000, 0, 0x9000, 12, false);
        };
        let holds = |tlb: &FastTlb, write, va| tlb.lookup(1, write, va, 8).is_some();
        tlb.switch(1);
        assert!(!tlb.drop_marked());
        fill(&mut tlb, false, 0x1000);
        fill(&mut tlb, false, 0x2000);
        fill(&mut tlb, true, 0x2000);
        tlb.mark(1, false, 0x2000);
        // The mark is of the set that was in use.
        tlb.switch(2);
        fill(&mut tlb, false, 0x2000);
        fill(&mut tlb, true, 0x3000);
        tlb.mark(1, true, 0x3000);
        assert!(tlb.drop_marked());
        assert!(holds(&tlb, false, 0x2000));
        assert!(!holds(&tlb, true, 0x3000));
        tlb.switch(1);
        assert!(holds(&tlb, false, 0x1000));
        assert!(!holds(&tlb, false, 0x2000));
        assert!(holds(&tlb, true, 0x2000));
        assert_eq!(tlb.len(), 3);
        // The marks went with the drop, and go with a flush.
        assert!(!tlb.drop_marked());
        fill(&mut tlb, false, 0x2000);
        tlb.mark(1, false, 0x2000);
        tlb.flush();
        fill(&mut tlb, false, 0x2000);
        assert!(!tlb.drop_marked());
        assert!(holds(&tlb, false, 0x2000));
        // One more than it keeps.
        for page in 0..=MARKED as u64 {
            fill(&mut tlb, false, page << 12);
            tlb.mark(1, false, page << 12);
        }
        fill(&mut tlb, true, 0x5000);
        assert!(tlb.drop_marked());
        assert!(tlb.is_empty());
        assert!(!tlb.drop_marked());
    }

    /// macos-m1 card #3836: a drop by class, by range, by address, or of the
    /// writes of a physical page takes the entries that it names in every set, and no
    /// other, however many the TLB holds. A page of 16K goes as a whole.
    #[test]
    fn a_drop_takes_what_it_names_and_leaves_the_rest() {
        /// Whether the entry at a place must have gone.
        type Gone = Box<dyn Fn(usize, &Entry) -> bool>;
        const BITS: u64 = (1 << 44) - 1;
        let mut seed = 0x3836_u64;
        let mut random = move |limit: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) % limit
        };
        let entries = |tlb: &FastTlb| -> Vec<(usize, usize, Entry)> {
            let sets = tlb.sets.iter().enumerate();
            sets.flat_map(|(set, is)| {
                (0..2 * is.lines.len()).map(move |at| (set, at, *is.entry(at)))
            })
            .filter(|(.., entry)| entry.tag != EMPTY)
            .collect()
        };
        let mut tlb = FastTlb::new();
        let mut dropped = [0; 4];
        for round in 0..600 {
            tlb.switch(random(6) as u16);
            // Few entries, which the set remembers, and more than those.
            for _ in 0..[3, 40, 600][round % 3] {
                let half = [0, 0xffff_ff80_0000_0000][random(2) as usize];
                let va = half | random(12) << 25 | random(0x2000) << 12 & !0x3fff;
                let class = random(16) as u8;
                let phys = random(0x400) << 14;
                let level = random(2) as usize;
                let write = random(2) == 1;
                for part in 0..4 {
                    let at = part << 12;
                    tlb.fill_class(
                        level,
                        write,
                        va | at,
                        0x7000,
                        0,
                        phys | at,
                        14,
                        false,
                        class,
                    );
                }
            }
            let before = entries(&tlb);
            let some = before[random(before.len() as u64) as usize].2;
            let kind = random(4) as usize;
            let gone: Gone = match kind {
                0 => {
                    let classes = 1 << random(16) | 1 << random(16);
                    tlb.drop_classes(classes);
                    Box::new(move |_, entry| classes >> (entry.phys & 15) & 1 != 0)
                }
                1 => {
                    let (first, count) = (some.tag & BITS, 1 + random(1 << [4, 11, 16][round % 3]));
                    tlb.flush_range(first, count, BITS);
                    // Out to the ends of a mapping of 64K.
                    let (from, to) = (first & !15, (first + count + 15) & !15);
                    Box::new(move |_, entry| (from..to).contains(&(entry.tag & BITS)))
                }
                2 => {
                    tlb.flush_page(some.tag & BITS, BITS);
                    Box::new(move |_, entry| (entry.tag ^ some.tag) & BITS & !3 == 0)
                }
                _ => {
                    let phys = some.phys & !0xfff;
                    tlb.drop_writes(phys | 0x123);
                    Box::new(move |at, entry| at / ENTRIES % 2 == 1 && entry.phys & !0xfff == phys)
                }
            };
            let after = entries(&tlb);
            let left: Vec<_> = before
                .iter()
                .filter(|(_, at, entry)| !gone(*at, entry))
                .copied()
                .collect();
            assert!(after == left, "round {round}, kind {kind}");
            assert_eq!(tlb.len(), after.len());
            dropped[kind] += before.len() - after.len();
        }
        assert!(dropped.iter().all(|count| *count > 100), "{dropped:?}");
        // A mapping larger than 64K goes with the whole set.
        tlb.flush();
        tlb.fill(1, false, 0x4000_0000, 0x7000, 0, 0x9000, 25, false);
        tlb.fill(1, false, 0x1_0000_1000, 0x7000, 0, 0x9000, 12, false);
        tlb.flush_range(0x4_2000, 0x4000, BITS);
        assert_eq!(tlb.len(), 2);
        tlb.flush_range(0x4_1fff, 1, BITS);
        assert_eq!(tlb.len(), 0);
    }

    #[test]
    fn a_hit_needs_every_byte_of_the_access_in_the_page() {
        let mut tlb = FastTlb::new();
        tlb.fill(
            1,
            false,
            0x1234_5678,
            0x7000_0000,
            0,
            0x8000_5000,
            12,
            false,
        );
        let entry = *tlb.lookup(1, false, 0x1234_5000, 8).expect("a hit");
        assert_eq!(entry.tag, 0x1_2345);
        assert_eq!(0x1234_5678u64.wrapping_add(entry.addend), 0x7000_0678);
        assert_eq!(entry.phys, 0x8000_5000);
        // Aligned accesses of every size hit, up to the last of the page.
        for bytes in [1u8, 2, 4, 8] {
            assert!(
                tlb.lookup(1, false, 0x1234_6000 - u64::from(bytes), bytes)
                    .is_some()
            );
        }
        // One that is not aligned to its size hits in its page (N10), and
        // every one that crosses into the next page misses, also with that
        // page in the TLB.
        assert!(tlb.lookup(1, false, 0x1234_5001, 2).is_some());
        assert!(tlb.lookup(1, false, 0x1234_5ff7, 8).is_some());
        assert!(tlb.lookup(1, false, 0x1234_5fe9, 16).is_some());
        assert!(tlb.lookup(1, false, 0x1234_5fff, 1).is_some());
        tlb.fill(
            1,
            false,
            0x1234_6000,
            0x7000_1000,
            0,
            0x8000_6000,
            12,
            false,
        );
        for (va, bytes) in [(0x1234_5fff, 2), (0x1234_5ffc, 8), (0x1234_5ff8, 16)] {
            assert!(tlb.lookup(1, false, va, bytes).is_none(), "{va:#x}");
        }
        // The last page of the address space and the first: an access that
        // wraps around misses.
        tlb.fill(1, false, u64::MAX, 0x7000_2000, 0, 0x8000_7000, 12, false);
        tlb.fill(1, false, 0, 0x7000_3000, 0, 0x8000_8000, 12, false);
        assert!(tlb.lookup(1, false, u64::MAX - 7, 8).is_some());
        assert!(tlb.lookup(1, false, u64::MAX - 3, 8).is_none());
        for va in [u64::MAX, u64::MAX - 0xfff, 0x1234_6000, 0] {
            tlb.flush_page(va >> 12, u64::MAX);
        }
        // The other level, the other kind, and another page with its place.
        assert!(tlb.lookup(0, false, 0x1234_5000, 8).is_none());
        assert!(tlb.lookup(1, true, 0x1234_5000, 8).is_none());
        let rival = 0x1234_5000 + ((ENTRIES as u64) << 12);
        assert!(tlb.lookup(1, false, rival, 8).is_none());
        assert_eq!(tlb.len(), 1);
    }

    #[test]
    fn the_tables_follow_each_other_and_no_entry_crosses_a_cache_line() {
        let tlb = FastTlb::new();
        let first = tlb.table(0, false) as usize;
        assert_eq!(first % 64, 0);
        let size = ENTRIES * std::mem::size_of::<Entry>();
        assert_eq!(tlb.table(0, true) as usize, first + size);
        assert_eq!(tlb.table(1, false) as usize, first + 2 * size);
        assert_eq!(tlb.table(1, true) as usize, first + 3 * size);
        // The last entry of the last table is in the TLB.
        let mut tlb = FastTlb::new();
        let va = ((ENTRIES as u64 - 1) << 12) | 0x10;
        tlb.fill(1, true, va, 0x7000_0000, 0x55, 0x9000, 12, false);
        let entry = tlb.lookup(1, true, va, 8).expect("a hit") as *const Entry as usize;
        assert_eq!(entry, tlb.table(1, true) as usize + size - 32);
    }

    /// Cards #3048 and #3836: the pages of 16 MiB next to each other hit
    /// together, at both levels and for reads and writes at once.
    #[test]
    fn a_table_reaches_sixteen_mebibytes() {
        let mut tlb = FastTlb::new();
        let pages = || (0x7f_1234_5000u64..).step_by(1 << 12).take(4096);
        let tables = [(0, false), (0, true), (1, false), (1, true)];
        for (level, write) in tables {
            for va in pages() {
                tlb.fill(level, write, va, 0x1000_0000, 0x55, 0x9000, 12, false);
            }
        }
        for (level, write) in tables {
            assert!(pages().all(|va| tlb.lookup(level, write, va, 8).is_some()));
        }
    }

    #[test]
    fn flushes_and_searches_find_every_entry_with_few_or_many_filled() {
        // Few and many, each with a place filled twice and one dropped between.
        for pages in [3u64, 1000] {
            let mut tlb = FastTlb::new();
            for page in 0..pages {
                let write = page % 2 == 1;
                tlb.fill(1, write, page << 12, 0x1000_0000, 0x55, 0x9000, 12, false);
            }
            tlb.fill(0, true, 0x1000, 0x2000_0000, 0x56, 0xa000, 12, false);
            tlb.flush_page(0, u64::MAX);
            tlb.fill(1, false, 0, 0x1000_0000, 0, 0x9000, 12, false);
            // Every write entry of the page 0x9000 goes, and only those.
            tlb.drop_writes(0x9000);
            let writes = pages / 2;
            assert_eq!(tlb.len() as u64, pages - writes + 1);
            assert!(tlb.lookup(0, true, 0x1000, 8).is_some());
            assert!((0..pages).all(|page| tlb.lookup(1, true, page << 12, 1).is_none()));
            tlb.flush();
            assert!(tlb.is_empty());
            for (table, write) in [(0, false), (0, true), (1, false), (1, true)] {
                let first = tlb.table(table, write);
                // SAFETY: the table has `ENTRIES` entries from `first`.
                let entries = unsafe { std::slice::from_raw_parts(first, ENTRIES) };
                assert!(entries.iter().all(|entry| *entry == NOTHING));
            }
        }
    }

    #[test]
    fn an_empty_entry_matches_no_address() {
        let tlb = FastTlb::new();
        for va in [0, u64::MAX, !0xfff, u64::MAX - 7] {
            for bytes in [1u8, 2, 4, 8] {
                assert!(tlb.lookup(0, false, va, bytes).is_none());
                assert!(tlb.lookup(1, true, va, bytes).is_none());
            }
        }
        assert!(EMPTY_TABLE.iter().all(|entry| entry.tag == EMPTY));
    }

    /// H7b at 14 bits (phase-aarch64-v8x K3, card Y7): an invalidation of
    /// any 4K page of a 16K page drops the four entries of that page and
    /// keeps the others, also with far more 16K pages than `LARGE`.
    #[test]
    fn an_invalidation_of_a_16k_page_drops_its_four_entries_and_no_other() {
        let mut tlb = FastTlb::new();
        // Pages of 16K from 0x40_0000: each fills its four 4K pages for both
        // levels, reads and writes. The last quarter of `ENTRIES` pages hold
        // every place of the tables.
        let pages = ENTRIES as u64 / 4 + 36;
        let fill_page = |tlb: &mut FastTlb, page: u64| {
            for quarter in 0..4 {
                let va = 0x40_0000 + page * 0x4000 + quarter * 0x1000;
                for level in 0..2 {
                    for write in [false, true] {
                        tlb.fill(level, write, va, 0x100_0000 + va as usize, 0, va, 14, false);
                    }
                }
            }
        };
        for page in 0..pages {
            fill_page(&mut tlb, page);
        }
        assert_eq!(tlb.len(), 4 * ENTRIES);
        // A TLBI names one 4K page of the mapping, here its third.
        let gone = pages - 10;
        let named = (0x40_0000 + gone * 0x4000 + 0x2000) >> 12;
        tlb.flush_page(named, u64::MAX);
        assert_eq!(tlb.len(), 4 * ENTRIES - 16);
        for quarter in 0..4 {
            let va = 0x40_0000 + gone * 0x4000 + quarter * 0x1000;
            for level in 0..2 {
                for write in [false, true] {
                    assert!(tlb.lookup(level, write, va, 8).is_none(), "{va:#x}");
                }
            }
        }
        // Its neighbours stay, in every table.
        for page in [gone - 1, gone + 1] {
            for quarter in 0..4 {
                let va = 0x40_0000 + page * 0x4000 + quarter * 0x1000;
                assert!(tlb.lookup(1, true, va, 8).is_some(), "{va:#x}");
                assert!(tlb.lookup(0, false, va, 8).is_some(), "{va:#x}");
            }
        }
        // The first and the last 4K page of a 16K page name it too.
        for quarter in [0, 3] {
            fill_page(&mut tlb, gone);
            tlb.flush_page(((0x40_0000 + gone * 0x4000) >> 12) + quarter, u64::MAX);
            assert_eq!(tlb.len(), 4 * ENTRIES - 16, "{quarter}");
        }
        // In the significant bits only, as a TLBI of aarch64 names them.
        fill_page(&mut tlb, gone);
        let significant = (1 << 44) - 1;
        tlb.flush_page(named | 0xff << 44, significant);
        assert_eq!(tlb.len(), 4 * ENTRIES - 16);
        // A flush of everything forgets the sizes: a 4K page afterwards is
        // one place again.
        tlb.flush();
        tlb.fill(1, false, 0x5000, 0x10_0000, 0, 0x9000, 12, false);
        tlb.fill(1, false, 0x6000, 0x20_0000, 0, 0xa000, 12, false);
        tlb.flush_page(5, u64::MAX);
        assert_eq!(tlb.len(), 1);
    }

    #[test]
    fn an_invalidation_by_address_drops_its_place_or_everything() {
        let mut tlb = FastTlb::new();
        for level in 0..2 {
            for write in [false, true] {
                tlb.fill(level, write, 0x5000, 0x10_0000, 0, 0x9000, 12, false);
                tlb.fill(level, write, 0x6000, 0x20_0000, 0, 0xa000, 12, false);
            }
        }
        assert_eq!(tlb.len(), 8);
        // The place of the page in every table, and nothing else.
        tlb.flush_page(5, u64::MAX);
        assert_eq!(tlb.len(), 4);
        assert!(tlb.lookup(1, true, 0x6000, 1).is_some());
        // A page of a 2 MiB mapping: the invalidation of another page of
        // that mapping drops everything.
        tlb.fill(1, false, 0x20_0000, 0x40_0000, 0, 0x20_0000, 21, false);
        tlb.flush_page(0x201, u64::MAX);
        assert!(tlb.is_empty());
        // The large mappings are forgotten with a flush of everything.
        tlb.fill(1, false, 0x6000, 0x20_0000, 0, 0xa000, 12, false);
        tlb.flush_page(0x201, u64::MAX);
        assert_eq!(tlb.len(), 1);
        // More larger mappings than it keeps apart: every invalidation
        // drops everything.
        for mapping in 0..(LARGE as u64 + 1) {
            tlb.fill(
                0,
                false,
                0x4000_0000 + (mapping << 21),
                0x1000,
                0,
                0,
                21,
                false,
            );
        }
        tlb.flush_page(0x7_0000, u64::MAX);
        assert!(tlb.is_empty());
    }

    #[test]
    fn a_drop_of_a_space_keeps_its_global_entries_only() {
        for pages in [6u64, 768] {
            let mut tlb = FastTlb::new();
            for page in 0..pages {
                let (level, write) = ((page % 2) as usize, page % 3 == 0);
                let global = page % 4 == 0;
                tlb.fill(
                    level,
                    write,
                    page << 12,
                    0x1000_0000,
                    0x55,
                    0x9000,
                    12,
                    global,
                );
            }
            // A global entry replaced by one that is not, and the reverse.
            tlb.fill(0, true, 0, 0x1000_0000, 0x55, 0x9000, 12, false);
            tlb.fill(1, false, 1 << 12, 0x1000_0000, 0, 0x9000, 12, true);
            tlb.drop_local();
            for page in 0..pages {
                let (level, write) = ((page % 2) as usize, page % 3 == 0);
                let kept = page != 0 && page % 4 == 0 || page == 1;
                assert_eq!(
                    tlb.lookup(level, write, page << 12, 8).is_some(),
                    kept,
                    "page {page}"
                );
            }
            let kept = (1..pages).filter(|page| page % 4 == 0).count() + 1;
            assert_eq!(tlb.len(), kept);
            assert_eq!(tlb.local_drops, 1);
            // The next drop finds them again, and a flush drops them.
            tlb.drop_local();
            assert_eq!(tlb.len(), kept);
            tlb.flush();
            assert!(tlb.is_empty());
            for (level, write) in [(0, false), (0, true), (1, false), (1, true)] {
                let first = tlb.table(level, write);
                // SAFETY: the table has `ENTRIES` entries from `first`.
                let entries = unsafe { std::slice::from_raw_parts(first, ENTRIES) };
                assert!(entries.iter().all(|entry| *entry == NOTHING));
            }
        }
    }

    #[test]
    fn a_switch_keeps_the_set_of_each_space_used_last() {
        let mut tlb = FastTlb::new();
        tlb.switch(1);
        tlb.fill(0, false, 0x5000, 0x10_0000, 0, 0x9000, 12, false);
        tlb.fill(1, false, 0x9000, 0x20_0000, 0, 0xa000, 12, true);
        let first = tlb.table(0, false);
        // Another space reads another set, which holds nothing yet.
        tlb.switch(2);
        assert_ne!(tlb.table(0, false), first);
        assert!(tlb.lookup(0, false, 0x5000, 8).is_none());
        assert!(tlb.lookup(1, false, 0x9000, 8).is_none());
        tlb.fill(0, false, 0x6000, 0x30_0000, 0, 0xb000, 12, false);
        tlb.fill(1, false, 0xa000, 0x40_0000, 0, 0xc000, 12, true);
        tlb.fill(1, true, 0x7000, 0x50_0000, 0x77, 0x9000, 12, false);
        // Back: the first set, with what it held.
        tlb.switch(1);
        assert_eq!(tlb.table(0, false), first);
        assert!(tlb.lookup(0, false, 0x5000, 8).is_some());
        assert!(tlb.lookup(1, false, 0x9000, 8).is_some());
        assert!(tlb.lookup(0, false, 0x6000, 8).is_none());
        assert_eq!((tlb.kept, tlb.taken), (1, 2));
        assert_eq!(tlb.len(), 5);
        // Every invalidation reaches the set of another space too.
        tlb.drop_writes(0x9abc);
        tlb.flush_page(6, u64::MAX);
        assert_eq!(tlb.len(), 3);
        tlb.drop_space(1);
        assert_eq!(tlb.len(), 2);
        tlb.switch(2);
        assert!(tlb.lookup(1, true, 0x7000, 8).is_none());
        assert!(tlb.lookup(0, false, 0x6000, 8).is_none());
        assert!(tlb.lookup(1, false, 0xa000, 8).is_some());
        tlb.switch(1);
        assert!(tlb.lookup(0, false, 0x5000, 8).is_none());
        assert!(tlb.lookup(1, false, 0x9000, 8).is_some());
        // Past `SETS` spaces the set used longest ago goes to the new one,
        // with its global entries: here that of space 2.
        tlb.fill(0, false, 0x5000, 0x10_0000, 0, 0x9000, 12, false);
        for space in 3..=(SETS as u16 + 1) {
            tlb.switch(space);
        }
        assert_eq!(tlb.taken, SETS as u64 + 1);
        assert!(tlb.lookup(1, false, 0xa000, 8).is_some());
        assert!(tlb.lookup(0, false, 0x6000, 8).is_none());
        tlb.switch(1);
        assert!(tlb.lookup(0, false, 0x5000, 8).is_some());
        tlb.switch(2);
        assert_eq!(tlb.taken, SETS as u64 + 2);
        assert!(tlb.lookup(1, false, 0xa000, 8).is_none());
        // A flush empties every set.
        tlb.flush();
        assert!(tlb.is_empty());
        tlb.switch(1);
        assert!(tlb.lookup(1, false, 0x9000, 8).is_none());
    }

    #[test]
    fn a_level_drop_keeps_the_other_level_in_every_set() {
        // A few entries, and then enough to fill the tables.
        for count in [2u64, ENTRIES as u64] {
            let mut tlb = FastTlb::new();
            tlb.switch(1);
            for page in 0..count {
                let va = page << 12;
                tlb.fill(0, false, va, 0x10_0000, 0, 0x9000, 12, false);
                tlb.fill(1, false, va, 0x10_0000, 0, 0x9000, 12, true);
                tlb.fill(1, true, va, 0x10_0000, 0x77, 0x9000, 12, false);
            }
            tlb.switch(2);
            tlb.fill(1, false, 0x5000, 0x10_0000, 0, 0x9000, 12, false);
            tlb.fill(0, true, 0x6000, 0x10_0000, 0x77, 0x9000, 12, false);
            tlb.flush_level(1);
            assert_eq!(tlb.level_drops, 1);
            assert!(tlb.lookup(1, false, 0x5000, 8).is_none());
            assert!(tlb.lookup(0, true, 0x6000, 8).is_some());
            tlb.switch(1);
            for page in 0..count {
                let va = page << 12;
                assert!(tlb.lookup(0, false, va, 8).is_some(), "{count} {va:#x}");
                assert!(tlb.lookup(1, false, va, 8).is_none(), "{count} {va:#x}");
                assert!(tlb.lookup(1, true, va, 8).is_none(), "{count} {va:#x}");
            }
            assert_eq!(tlb.len(), count as usize + 1);
            // The places that stay are dropped by a flush.
            tlb.flush();
            assert!(tlb.is_empty() && tlb.lookup(0, false, 0, 8).is_none());
            tlb.switch(2);
            assert!(tlb.lookup(0, true, 0x6000, 8).is_none());
            // A drop of an empty TLB counts nothing.
            tlb.flush_level(0);
            assert_eq!(tlb.level_drops, 1);
        }
    }

    #[test]
    fn a_page_that_gets_code_loses_its_write_entries_only() {
        let mut tlb = FastTlb::new();
        tlb.fill(1, false, 0x5000, 0x10_0000, 0, 0x9000, 12, false);
        tlb.fill(1, true, 0x5000, 0x10_0000, 0x77, 0x9000, 12, false);
        tlb.fill(0, true, 0x8000, 0x10_0000, 0x77, 0x9000, 12, false);
        tlb.fill(0, true, 0x6000, 0x20_0000, 0x78, 0xa000, 12, false);
        tlb.drop_writes(0x9abc);
        assert!(tlb.lookup(1, false, 0x5000, 8).is_some());
        assert!(tlb.lookup(1, true, 0x5000, 8).is_none());
        assert!(tlb.lookup(0, true, 0x8000, 8).is_none());
        assert_eq!(
            tlb.lookup(0, true, 0x6000, 8).map(|entry| entry.watch),
            Some(0x78)
        );
        assert_eq!(tlb.len(), 2);
        tlb.flush();
        assert!(tlb.is_empty() && tlb.lookup(1, false, 0x5000, 8).is_none());
        assert_eq!(tlb.flushes, 1);
    }
}
