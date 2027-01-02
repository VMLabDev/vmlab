//! One store and one region of compiled code for all vCPUs of a machine
//! (macos-m1 card #3145, the first half of step B5 of card #3124; the rules
//! W, F and I are of section 3 of its report). Used when the owner of the
//! CPUs gives each of them the same `SharedCode` (`Cpu::share_code`).
//!
//! **The table.** A bucket is one line of the host's cache: a word with a
//! lock and seven slots. A slot is empty, holds the address of a record, or
//! holds the claim of a vCPU that compiles the block now. The key of a block
//! is its physical address, its `Context` and its class (`Class`). A record
//! does not change after it is in the table. It stays allocated until the part
//! of the region that it belongs to is free again, also when a newer record of
//! its key took its slot.
//!
//! **Who compiles.** A vCPU that finds no record claims the key under the
//! lock of its bucket (W1), compiles with no lock held into a part of the
//! region that it alone writes, and puts the record in the slot. A second one
//! waits for the claim out of its run loop (W2, macos-m1 card #3672): the
//! compiling vCPU may be waiting until the others took its mail. A claim that
//! is dropped without a record is free again (W3, `Claim`).
//!
//! **A lookup** takes no lock and writes nothing (F1).
//!
//! **The own table.** A vCPU looks in a small table of its own first, after a
//! miss of its jump cache (`near`, macos-m1 card #3783).
//!
//! **What a write into code does.** A record has the watch word that its page
//! had when its code was read (`Memory::watch_code`). A write makes the word
//! even, and the word never comes back, so each lookup compares the two and
//! takes no record of old code: no list of the blocks of a page is needed
//! here. The next compile of the key takes the slot of the old record. What a
//! vCPU has beside the table is its jump cache and its own table. It empties
//! the first, and drops the page from the second, when a write ended a page that
//! it took a block of (`Side::code_set`). For that, a vCPU
//! marks the page of a block when it **takes** the block, not only when it
//! compiles one: its own store into the page then also ends the block where
//! another vCPU's write has made the word even just before and has not named
//! the page or posted its mail yet (review of #3131, D2).
//!
//! **Full** (macos-m1 card #3146, D1 to D5). The region has parts, and a
//! record belongs to the part that has its code. When few parts are free, or
//! the records take too much, a vCPU drops the part written longest ago
//! (`SharedCode::cut`): it takes the records out of the table, makes the code
//! one of an older generation, and moves `Signals::drops`. Nobody stops. The
//! part is free for new code when every vCPU has passed a quiet point after
//! that (`SharedCode::left`), and its records are freed then.
//!
//! A quiet point is a place where a vCPU holds no address of a record or of
//! code: the head of the loop, a wait for a claim or for a free part, and
//! everywhere outside `Cpu::run`. A vCPU that sees `drops` move there empties
//! its jump cache and writes the number that it saw into its `Place`
//! (`Cpu::pass_shared`). That is the mail of D1.
//!
//! A vCPU that waits inside a block, for a device or for the others to take
//! its mail, is not at a quiet point: the wait returns into the block. It
//! names the part of that block (`SharedCode::keep_part`), and only that part
//! waits for it. When it comes back and `drops` moved, its jump cache can lead
//! into a part that has new code, so it is emptied before the block goes on
//! (`Env::came_back`).
//!
//! Bytes of a part that is used again can be in a CPU that read them ahead.
//! So each record of such a part has a number, and a vCPU that takes one with
//! a higher number than at its last serializing instruction runs one first
//! (`Member::take`).
//!
//! **Links** (macos-m1 card #3194, L2 and L3 of card #3124). A jump to a block
//! in the same page is linked for every CPU, under the lock of the part that
//! it leads into (`jit::Jit::link`). A vCPU forgets the link that it was about
//! to make when it passes a quiet point after a drop: the code that the jump is
//! in can be gone. A part that is dropped first loses the links into it, and
//! then `drops` moves. A vCPU that sees it move runs a serializing instruction,
//! so it holds no jump that it read ahead before the cut.
//!
//! A write into code cuts no link. A link stays inside a page, so it leads from
//! a block of the page to another one of it, and the write ended both. A vCPU
//! that links took the block at the target after it left the one with the jump,
//! and a watch word never comes back: so the target is never of older code than
//! the jump, and no block of new code leads to one of old code. What still runs
//! the old blocks is a vCPU that was inside them. The mail of the write kicks
//! it, and it leaves at the next head of a block, as in the private form.
//!
//! A vCPU that follows a link runs no serializing instruction for the block
//! that it comes to. So a block in a part that was used before gets a link only
//! when every thread of the process ran one since the block was written
//! (`SharedCode::may_link`). One call serves all blocks up to then, and there is
//! at most one in each `SYNC_EVERY`: until then the jump leaves to the loop.
//!
//! **Emptied.** A restore and a reset empty the store while no vCPU runs
//! (`SharedCode::empty_idle`, I9). A vCPU that wants to run meanwhile waits
//! (`Cpu::park`), and starts its view of the region again.
//!
//! Sources read: none. This file holds no instruction semantics.

mod near;

use super::*;
use near::Near;
use std::alloc::Layout;
use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, fence};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const SLOTS: usize = 7;
/// The word of a bucket: its lock, and above it the count of the keys that
/// found no slot here and are in a bucket after it. A count and no mark: a
/// mark would stay when the key goes, and with each drop more lookups would
/// read more buckets.
const LOCKED: u64 = 1;
const OVER: u64 = 2;
/// A slot: the low bits hold the address of a record, which is aligned to 16,
/// or a claim, the number of the vCPU above `CLAIM`. The high bits hold a tag
/// of the key, which is never zero.
const CLAIM: u64 = 1;
const TAG_SHIFT: u32 = 48;
const ADDRESS: u64 = (1 << TAG_SHIFT) - 1;

#[derive(Default)]
#[repr(C, align(64))]
struct Bucket {
    word: AtomicU64,
    slots: [AtomicU64; SLOTS],
}

/// What decides the code of a block beside its words, its address and its
/// `Context`: two vCPUs of one class run each other's blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Class {
    pub features: crate::Features,
    /// `flag::JOINS`, `flag::BTI` and `flag::INLINE_PAC`.
    pub flags: u8,
    /// `jit::Jit::form`, and `jumps`, `verify`, `serve` and `terminal` of
    /// `Chaining`, and `sites` of it.
    pub form: u8,
    pub chain: [bool; 5],
}

/// The name of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Key {
    pub phys: u64,
    pub context: Context,
    pub class: u32,
}

impl Key {
    fn of(block: &Compiled) -> Self {
        Self {
            phys: block.phys,
            context: block.context,
            class: block.class,
        }
    }

    /// Everything but the address, in one word.
    fn rest(&self) -> u64 {
        context_key(self.context) | u64::from(self.class) << 32
    }

    fn hash(&self) -> u64 {
        let mixed =
            (self.phys >> 2 ^ self.rest().rotate_left(40)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (mixed ^ mixed >> 32).wrapping_mul(0xd6e8_feb8_6659_fd93)
    }

    fn tag(hash: u64) -> u64 {
        (hash >> TAG_SHIFT).max(1)
    }
}

/// `Compiled::part` of a block that is in no part of a shared region.
pub(super) const NO_PART: u32 = u32::MAX;
/// `Place::passed` of a vCPU that holds no address.
const IDLE: u64 = u64::MAX;

/// What the store has of one vCPU, on cache lines of its own.
#[repr(align(128))]
struct Place {
    /// `IDLE`, or the vCPU can hold addresses of records and of code: those
    /// of the parts that were in use when this many were dropped.
    passed: AtomicU64,
    /// Not 0: the vCPU waits inside a block, and holds only what is of the
    /// part with this number less 1 (`keep_part`).
    kept: AtomicU64,
    /// The key of its claim, as `Key::phys` and `Key::rest`. It writes them
    /// under the lock of the bucket of the claim.
    claim: [AtomicU64; 2],
    /// Its compiled code, for a kick.
    seat: Mutex<Option<Arc<jit::seat::Seat>>>,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            passed: AtomicU64::new(IDLE),
            kept: AtomicU64::new(0),
            claim: Default::default(),
            seat: Mutex::default(),
        }
    }
}

impl Place {
    fn is_busy(&self) -> bool {
        self.passed.load(Ordering::SeqCst) != IDLE
    }
}

/// What every vCPU reads before each run, and few write.
#[derive(Default)]
#[repr(align(128))]
struct Signals {
    /// The store is being emptied.
    stopping: AtomicBool,
    /// Moves at each emptying.
    generation: AtomicU64,
    /// The parts that were dropped, ever.
    drops: AtomicU64,
}

/// The parts of the region that are not free and that no vCPU writes.
#[derive(Default)]
struct Parts {
    /// Those that are in use, the one written longest ago first.
    filled: VecDeque<usize>,
    /// Those that a vCPU drops now.
    cutting: usize,
    /// Those that were dropped, with the number of the drop: free when every
    /// vCPU left them.
    dropped: Vec<(usize, u64)>,
}

/// The records that are freed at each publish of one, of those whose part is
/// free: freeing them all at once would hold the vCPU for longer than a guest
/// lets a lock be held (card #2923).
const FREED: usize = 4;
/// The free parts that the vCPUs keep, for each vCPU (D1).
const SPARE_PARTS: usize = 2;

/// The shortest time between two calls of `jit::serialize_all`: each stops
/// every vCPU that runs for about a microsecond.
const SYNC_EVERY: Duration = Duration::from_micros(500);

/// The shards of the set of blocks that were compiled.
const SHARDS: usize = 64;

/// The store and the region of the compiled code of a machine.
pub struct SharedCode {
    code: jit::Shared,
    /// The memory that the blocks are of (`Memory::host_mapping`).
    memory: (u64, u64),
    /// Replaced only while no vCPU is busy (`empty`).
    table: UnsafeCell<Box<[Bucket]>>,
    cpus: Box<[Place]>,
    signals: Signals,
    parts: Mutex<Parts>,
    /// The records of each part.
    records: Box<[Mutex<Vec<BlockBox>>]>,
    /// The blocks that went into parts that were used before (`Member::take`).
    renewed: AtomicU64,
    /// Every thread ran a serializing instruction after the blocks up to this
    /// number of `renewed` were written, and when it was asked for last, with
    /// the count of the calls (`may_link`).
    synced: AtomicU64,
    syncing: Mutex<(Option<Instant>, u64)>,
    /// The host has `jit::serialize_all`.
    syncs: bool,
    /// Overwrite each part before it is used again (`poison_parts`).
    poison: AtomicBool,
    /// Do not wait until the vCPUs left a dropped part: the defect that the
    /// tests of D2 must see.
    #[cfg(test)]
    no_wait: AtomicBool,
    /// Keep the link that a vCPU is about to make across a quiet point, by the
    /// address of its jump alone: the defect that the test of L3 must see.
    #[cfg(test)]
    keep_pending: AtomicBool,
    entries: AtomicUsize,
    bytes: AtomicUsize,
    /// The bounds of `entries` and of `bytes`.
    most_entries: usize,
    most_bytes: usize,
    /// The bound of the records of one part.
    part_entries: usize,
    classes: Mutex<Vec<Class>>,
    retired: Mutex<Vec<BlockBox>>,
    /// A digest of each block that was compiled, with its words: for the
    /// count of the different ones.
    seen: Box<[Mutex<FastSet<u64>>]>,
    distinct: AtomicU64,
}

// SAFETY: the table is read by busy vCPUs and replaced only while none is
// (`empty`). A record is not written after it is in the table, and is freed
// when no vCPU can hold its address (`left`). Everything else is atomic or
// behind a lock.
unsafe impl Send for SharedCode {}
// SAFETY: as above.
unsafe impl Sync for SharedCode {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Turn until `done` (`Wait`). `each` runs at every turn, with its number.
fn turn(mut done: impl FnMut() -> bool, mut each: impl FnMut(u32)) {
    let mut turns = 0u32;
    // The first look at a lock that is free costs no look at the clock.
    let mut wait = None;
    while !done() {
        turns = turns.wrapping_add(1);
        each(turns);
        wait.get_or_insert_with(Wait::new).pause();
    }
}

/// `count` empty buckets. The host gives memory for those that are used.
fn buckets(count: usize) -> std::io::Result<Box<[Bucket]>> {
    let layout = Layout::array::<Bucket>(count).map_err(std::io::Error::other)?;
    // SAFETY: the layout is not empty, zeros are a valid `Bucket`, and a box
    // of a slice has this layout.
    unsafe {
        let at = std::alloc::alloc_zeroed(layout).cast::<Bucket>();
        if at.is_null() {
            return Err(std::io::ErrorKind::OutOfMemory.into());
        }
        Ok(Box::from_raw(std::ptr::slice_from_raw_parts_mut(at, count)))
    }
}

/// What `SharedCode::claim` found.
pub(super) enum Claimed<'a> {
    /// The block is there now.
    Ready,
    /// Another vCPU compiles it.
    Wait(Awaited<'a>),
    /// This vCPU compiles it.
    Mine(Claim<'a>),
}

/// The claim of another vCPU.
pub(super) struct Awaited<'a> {
    slot: &'a AtomicU64,
    claim: u64,
}

impl Awaited<'_> {
    /// Whether the claim ended.
    pub fn over(&self) -> bool {
        self.slot.load(Ordering::Acquire) != self.claim
    }
}

/// The right to compile a block. Dropped, it is free again (W3).
pub(super) struct Claim<'a> {
    store: &'a SharedCode,
    home: usize,
    /// The bucket of `slot`.
    at: usize,
    tag: u64,
    slot: &'a AtomicU64,
    /// The slot had a block of older code.
    pub stale: bool,
}

impl<'a> Claim<'a> {
    /// Put `record`, which is of the key of the claim, into the table.
    pub fn publish(self, record: BlockBox) -> &'a Compiled {
        let store = self.store;
        let at: *const Compiled = &raw const *record;
        store
            .bytes
            .fetch_add(record.heap_bytes(), Ordering::Relaxed);
        if !self.stale {
            store.entries.fetch_add(1, Ordering::Relaxed);
        }
        lock(&store.records[record.part as usize]).push(record);
        {
            // The lock: who holds it reads the key of a claim.
            let _bucket = store.lock_bucket(self.home);
            self.slot
                .store(self.tag << TAG_SHIFT | at as u64, Ordering::Release);
        }
        std::mem::forget(self);
        let mut retired = lock(&store.retired);
        let left = retired.len().saturating_sub(FREED);
        retired.truncate(left);
        if left == 0 {
            retired.shrink_to_fit();
        }
        drop(retired);
        // SAFETY: the record is in `records`, which keep it until its part is
        // dropped and this vCPU passed a quiet point. It does not move.
        unsafe { &*at }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let _bucket = self.store.lock_bucket(self.home);
        self.store.clear_slot(self.slot, self.home, self.at);
        if self.stale {
            self.store.entries.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

struct Locked<'a>(&'a AtomicU64);

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!LOCKED, Ordering::Release);
    }
}

impl SharedCode {
    /// A store for `cpus` vCPUs on the memory `memory`
    /// (`Memory::host_mapping`), with a region of `bytes`, at most 2 GiB. The
    /// host gives memory for what is used of it.
    pub fn new(bytes: usize, cpus: usize, memory: (u64, u64)) -> std::io::Result<Arc<Self>> {
        let code = jit::Shared::new(bytes, cpus, jit::Memory::Inline)?;
        // A block has about 600 bytes of code, so half of the slots of a
        // full region are used at most.
        let count = (code.capacity() / 2048).next_power_of_two().max(16);
        let most_entries = count * SLOTS / 2;
        let mut table = buckets(count)?;
        if jit::small::started() {
            let bytes = size_of_val(&*table);
            // SAFETY: the table is of this function alone.
            unsafe { jit::small::make_huge(table.as_mut_ptr().cast(), bytes) };
        }
        Ok(Arc::new(Self {
            memory,
            table: UnsafeCell::new(table),
            cpus: (0..cpus).map(|_| Place::default()).collect(),
            signals: Signals {
                generation: AtomicU64::new(1),
                ..Signals::default()
            },
            parts: Mutex::default(),
            records: (0..code.parts()).map(|_| Mutex::default()).collect(),
            renewed: AtomicU64::new(0),
            synced: AtomicU64::new(0),
            syncing: Mutex::default(),
            syncs: jit::register_serialize_all(),
            poison: AtomicBool::new(false),
            #[cfg(test)]
            no_wait: AtomicBool::new(false),
            #[cfg(test)]
            keep_pending: AtomicBool::new(false),
            entries: AtomicUsize::new(0),
            bytes: AtomicUsize::new(0),
            most_entries,
            // The parts that the vCPUs write into cannot be dropped. There are
            // 8 parts for each vCPU at least, so with this bound those hold a
            // quarter of `most_entries` at most.
            part_entries: (2 * most_entries / code.parts()).max(1),
            most_bytes: code.capacity() + code.capacity() / 8,
            classes: Mutex::default(),
            retired: Mutex::default(),
            seen: (0..SHARDS).map(|_| Mutex::default()).collect(),
            distinct: AtomicU64::new(0),
            code,
        }))
    }

    /// The bytes of the region.
    pub fn capacity(&self) -> usize {
        self.code.capacity()
    }

    /// Overwrite each part of the region with `int3` before it is used again:
    /// a vCPU that still runs code of a dropped part dies there. For checks.
    pub fn poison_parts(&self) {
        self.poison.store(true, Ordering::Relaxed);
    }

    fn buckets(&self) -> &[Bucket] {
        // SAFETY: the caller is a busy vCPU, or the one that stopped the
        // others: nothing replaces the table now.
        unsafe { &*self.table.get() }
    }

    fn lock_bucket(&self, home: usize) -> Locked<'_> {
        let word = &self.buckets()[home].word;
        turn(
            || {
                word.load(Ordering::Relaxed) & LOCKED == 0
                    && word.fetch_or(LOCKED, Ordering::Acquire) & LOCKED == 0
            },
            |_| {},
        );
        Locked(word)
    }

    /// The slots that a key of the bucket `home` can be in, with the number
    /// of the bucket of each.
    fn chain(&self, home: usize) -> impl Iterator<Item = (usize, &AtomicU64)> {
        let buckets = self.buckets();
        let mut next = Some(home);
        std::iter::from_fn(move || {
            let at = next?;
            let bucket = &buckets[at];
            // Before the slots: a key that went over is seen, or the lookup
            // came before it.
            let over = bucket.word.load(Ordering::Acquire) >= OVER;
            let after = (at + 1) & (buckets.len() - 1);
            next = (over && after != home).then_some(after);
            Some(bucket.slots.iter().map(move |slot| (at, slot)))
        })
        .flatten()
    }

    /// Empty `slot` of the bucket `at`, which a key of the bucket `home` has.
    /// The caller holds the lock of `home`.
    fn clear_slot(&self, slot: &AtomicU64, home: usize, at: usize) {
        slot.store(0, Ordering::Release);
        let buckets = self.buckets();
        let mut over = home;
        while over != at {
            buckets[over].word.fetch_sub(OVER, Ordering::Release);
            over = (over + 1) & (buckets.len() - 1);
        }
    }

    /// The record in a slot that has the value `value` with the tag `tag`.
    ///
    /// # Safety
    /// The caller is busy and read the value since then with `Acquire`.
    unsafe fn record(&self, value: u64, tag: u64) -> Option<&Compiled> {
        if value >> TAG_SHIFT != tag || value & CLAIM != 0 {
            return None;
        }
        // SAFETY: a slot without `CLAIM` and with a tag has the address of a
        // whole record, which lives until every busy vCPU passed a quiet point
        // after it left the table.
        Some(unsafe { &*((value & ADDRESS) as *const Compiled) })
    }

    /// The record of `key`, which can be of older code. No lock is taken and
    /// nothing is written (F1).
    pub(super) fn find(&self, key: &Key) -> Option<&Compiled> {
        let hash = key.hash();
        let tag = Key::tag(hash);
        self.chain(hash as usize & (self.buckets().len() - 1))
            // SAFETY: the vCPU that looks is busy.
            .filter_map(|(_, slot)| unsafe { self.record(slot.load(Ordering::Acquire), tag) })
            .find(|block| Key::of(block) == *key)
    }

    /// Claim `key` for `cpu`, which found no block of the code of now
    /// (`current` says whether a record is one).
    pub(super) fn claim(
        &self,
        cpu: usize,
        key: &Key,
        current: impl Fn(&Compiled) -> bool,
    ) -> Claimed<'_> {
        let hash = key.hash();
        let tag = Key::tag(hash);
        let home = hash as usize & (self.buckets().len() - 1);
        let _bucket = self.lock_bucket(home);
        let mut old = None;
        for (at, slot) in self.chain(home) {
            let value = slot.load(Ordering::Acquire);
            if value >> TAG_SHIFT != tag {
                continue;
            }
            if value & CLAIM != 0 {
                // A claim of this bucket keeps its key while the lock is
                // held. The key of a claim of another bucket can change now,
                // and a wait for one is only a wait too many.
                let of = &self.cpus[((value & ADDRESS) >> 1) as usize].claim;
                if of[0].load(Ordering::Relaxed) == key.phys
                    && of[1].load(Ordering::Relaxed) == key.rest()
                {
                    return Claimed::Wait(Awaited { slot, claim: value });
                }
                continue;
            }
            // SAFETY: as in `find`.
            if let Some(block) = unsafe { self.record(value, tag) }
                && Key::of(block) == *key
            {
                if current(block) {
                    return Claimed::Ready;
                }
                old = Some((at, slot));
                break;
            }
        }
        let mine = &self.cpus[cpu].claim;
        mine[0].store(key.phys, Ordering::Relaxed);
        mine[1].store(key.rest(), Ordering::Relaxed);
        let value = tag << TAG_SHIFT | (cpu as u64) << 1 | CLAIM;
        let (at, slot) = match old {
            Some((at, slot)) => {
                slot.store(value, Ordering::Release);
                (at, slot)
            }
            None => self.free_slot(home, value),
        };
        Claimed::Mine(Claim {
            store: self,
            home,
            at,
            tag,
            slot,
            stale: old.is_some(),
        })
    }

    /// Put `value` into the first free slot for a key of the bucket `home`:
    /// the number of its bucket, and the slot. The caller holds the lock of
    /// `home`.
    fn free_slot(&self, home: usize, value: u64) -> (usize, &AtomicU64) {
        let buckets = self.buckets();
        let mut at = home;
        loop {
            for slot in &buckets[at].slots {
                // A key of another bucket can take the slot at the same time.
                if slot.load(Ordering::Relaxed) == 0
                    && slot
                        .compare_exchange(0, value, Ordering::AcqRel, Ordering::Relaxed)
                        .is_ok()
                {
                    return (at, slot);
                }
            }
            // `most_entries` leaves about half of the slots free.
            buckets[at].word.fetch_add(OVER, Ordering::Release);
            at = (at + 1) & (buckets.len() - 1);
        }
    }

    /// Whether the store holds as many records as it may.
    pub(super) fn is_full(&self) -> bool {
        self.entries.load(Ordering::Relaxed) >= self.most_entries
            || self.bytes.load(Ordering::Relaxed) >= self.most_bytes
    }

    /// The number of `class`.
    fn intern(&self, class: Class) -> u32 {
        let mut classes = lock(&self.classes);
        let at = classes.iter().position(|known| *known == class);
        at.unwrap_or_else(|| {
            classes.push(class);
            classes.len() - 1
        }) as u32
    }

    /// Note that the block `block` was compiled. Whether it is a new one.
    pub(super) fn note(&self, block: &Compiled) -> bool {
        let mut hash = Key::of(block).hash();
        for word in block.words() {
            hash = (hash.rotate_left(5) ^ u64::from(*word)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        hash ^= hash >> 29;
        let new = lock(&self.seen[hash as usize % SHARDS]).insert(hash);
        self.distinct.fetch_add(u64::from(new), Ordering::Relaxed);
        new
    }

    /// Whether the store is being emptied.
    #[inline(always)]
    pub(super) fn stopping(&self) -> bool {
        self.signals.stopping.load(Ordering::Relaxed)
    }

    /// The parts that were dropped, ever.
    #[inline(always)]
    fn drops(&self) -> u64 {
        self.signals.drops.load(Ordering::Acquire)
    }

    /// The vCPU `cpu` waits inside a block of the part `part`, or outside of
    /// all blocks: until `keep_all` it uses no other record and no other code
    /// (D4).
    pub(super) fn keep_part(&self, cpu: usize, part: Option<u32>) {
        let kept = u64::from(part.unwrap_or(NO_PART)) + 1;
        self.cpus[cpu].kept.store(kept, Ordering::SeqCst);
    }

    /// The wait of `keep_part` is over. Whether parts were dropped since the
    /// vCPU passed its last quiet point: its jump cache can lead into one that
    /// has other code now. It says that it holds everything again before it
    /// looks at `drops`, and the one that drops moves `drops` before it looks
    /// at the vCPUs: one of the two sees the other.
    pub(super) fn keep_all(&self, cpu: usize) -> bool {
        let place = &self.cpus[cpu];
        place.kept.store(0, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        self.drops() != place.passed.load(Ordering::Relaxed)
    }

    /// Whether the vCPU of `place` can hold nothing of the part `part`, which
    /// the drop number `drop` dropped (D2).
    fn has_left(place: &Place, part: usize, drop: u64) -> bool {
        // `IDLE` is above every number.
        if place.passed.load(Ordering::SeqCst) >= drop {
            return true;
        }
        let kept = place.kept.load(Ordering::SeqCst);
        kept != 0 && kept != part as u64 + 1
    }

    /// Whether every vCPU left the part `part` after the drop `drop`.
    fn left(&self, part: usize, drop: u64) -> bool {
        #[cfg(test)]
        if self.no_wait.load(Ordering::Relaxed) {
            return true;
        }
        self.cpus
            .iter()
            .all(|place| Self::has_left(place, part, drop))
    }

    /// Kick the vCPUs that a dropped part waits for.
    fn kick_late(&self) {
        let parts = lock(&self.parts);
        for place in &self.cpus {
            let late = |&(part, drop): &(usize, u64)| !Self::has_left(place, part, drop);
            if parts.dropped.iter().any(late)
                && let Some(seat) = &*lock(&place.seat)
            {
                seat.kick();
            }
        }
    }

    /// A vCPU writes no more into the part `part`.
    fn fill(&self, part: usize) {
        lock(&self.parts).filled.push_back(part);
    }

    /// Give back the dropped parts that every vCPU left.
    fn reclaim(&self) {
        let mut parts = lock(&self.parts);
        let mut at = 0;
        while let Some(&(part, drop)) = parts.dropped.get(at) {
            if !self.left(part, drop) {
                at += 1;
                continue;
            }
            parts.dropped.swap_remove(at);
            let mut records = std::mem::take(&mut *lock(&self.records[part]));
            lock(&self.retired).append(&mut records);
            // SAFETY: no vCPU holds anything of the part (`left`), and the one
            // that wrote it closed it before it was dropped.
            unsafe { self.code.give(part, self.poison.load(Ordering::Relaxed)) };
        }
    }

    /// Drop the part written longest ago when fewer parts are free than the
    /// vCPUs may need, or when the store has too many records (D1). Whether
    /// one was dropped.
    fn drop_oldest(&self) -> bool {
        let part = {
            let mut parts = lock(&self.parts);
            let spare = self.code.free_parts() + parts.dropped.len() + parts.cutting;
            if spare >= SPARE_PARTS * self.cpus.len() && !self.is_full() {
                return false;
            }
            let Some(part) = parts.filled.pop_front() else {
                return false;
            };
            parts.cutting += 1;
            part
        };
        self.cut(part);
        true
    }

    /// Whether a jump may be linked to `block`, a record of the store: every
    /// CPU that comes to its code through the link runs the bytes of now (the
    /// header).
    fn may_link(&self, block: &Compiled) -> bool {
        if block.epoch <= self.synced.load(Ordering::Acquire) {
            return true;
        }
        if !self.syncs {
            return false;
        }
        // Another vCPU asks for it now: this link waits.
        let Ok(mut last) = self.syncing.try_lock() else {
            return false;
        };
        if last.0.is_some_and(|last| last.elapsed() < SYNC_EVERY) {
            return false;
        }
        // Before the call: the blocks up to this number are written.
        let written = self.renewed.load(Ordering::Acquire);
        let done = jit::serialize_all();
        *last = (Some(Instant::now()), last.1 + 1);
        if done {
            self.synced.fetch_max(written, Ordering::AcqRel);
        }
        done && block.epoch <= written
    }

    /// Take the blocks of the part `part` out of the table, make its code one
    /// of an older generation and cut the links into it. The part is not free
    /// yet (`reclaim`).
    fn cut(&self, part: usize) {
        let mut bytes = 0;
        {
            // Nobody else wants the list now: the part is filled.
            let records = lock(&self.records[part]);
            for record in records.iter() {
                bytes += record.heap_bytes();
                self.unlist(record);
            }
        }
        self.bytes.fetch_sub(bytes, Ordering::Relaxed);
        self.code.drop_code(part);
        // After all of that: a vCPU that sees the number move finds nothing
        // of the part any more.
        let drop = self.signals.drops.fetch_add(1, Ordering::SeqCst) + 1;
        fence(Ordering::SeqCst);
        let mut parts = lock(&self.parts);
        parts.cutting -= 1;
        parts.dropped.push((part, drop));
        #[cfg(test)]
        if self.no_wait.load(Ordering::Relaxed) {
            std::mem::drop(parts);
            self.reclaim();
        }
    }

    /// Take `record` out of the table, unless a newer one has its slot.
    fn unlist(&self, record: &Compiled) {
        let hash = Key::of(record).hash();
        let home = hash as usize & (self.buckets().len() - 1);
        let value = Key::tag(hash) << TAG_SHIFT | &raw const *record as u64;
        let _bucket = self.lock_bucket(home);
        let found = self
            .chain(home)
            .find(|(_, slot)| slot.load(Ordering::Acquire) == value);
        if let Some((at, slot)) = found {
            self.clear_slot(slot, home, at);
            self.entries.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Drop every record and all code.
    ///
    /// # Safety
    /// `stopping` is set by the caller, and no vCPU is busy.
    unsafe fn empty(&self) {
        let count = self.buckets().len();
        // SAFETY: nothing reads the table (the caller's promise): a vCPU
        // reads it only while it is busy.
        let table = unsafe { &mut *self.table.get() };
        match buckets(count) {
            Ok(empty) => *table = empty,
            Err(_) => table.fill_with(Bucket::default),
        }
        let mut retired = lock(&self.retired);
        for records in &self.records {
            retired.append(&mut lock(records));
        }
        drop(retired);
        self.entries.store(0, Ordering::Relaxed);
        self.bytes.store(0, Ordering::Relaxed);
        *lock(&self.parts) = Parts::default();
        // SAFETY: as above, and a vCPU that comes back sees the generation
        // move and renews its view (`Cpu::renew_shared`).
        unsafe { self.code.empty() };
        self.signals.drops.fetch_add(1, Ordering::SeqCst);
        self.signals.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Empty the store when it holds something and no vCPU is busy: the
    /// machine is paused, and a vCPU gets another state (I9).
    pub(super) fn empty_idle(&self) {
        if self.entries.load(Ordering::SeqCst) == 0 && self.code.free_parts() == self.code.parts() {
            return;
        }
        if self.signals.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        fence(Ordering::SeqCst);
        if !self.cpus.iter().any(Place::is_busy) {
            // SAFETY: a vCPU that becomes busy now looks at `stopping` first
            // (`Member::enter`), and none was. The caller is outside its loop.
            unsafe { self.empty() };
        }
        self.signals.stopping.store(false, Ordering::SeqCst);
    }
}

impl std::fmt::Debug for SharedCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedCode")
            .field("capacity", &self.capacity())
            .field("cpus", &self.cpus.len())
            .finish_non_exhaustive()
    }
}

/// What a CPU did with the store that it shares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SharedCounts {
    /// The CPU shares its blocks.
    pub on: bool,
    /// The lookups in the table: of the loop, and of the thunk after a miss
    /// of the jump cache.
    pub lookups: u64,
    /// The misses of the jump cache that the CPU's own table answered, so that
    /// there was no lookup (`near`).
    pub near: u64,
    /// The misses of the jump cache whose block was still in its place.
    pub taken_back: u64,
    /// The blocks that this CPU put into the store, and those of them that
    /// took the place of a block of older code.
    pub published: u64,
    pub replaced: u64,
    /// The blocks of all CPUs together that differ in their name or their
    /// words, the times that the store was emptied, the parts of the region
    /// that were dropped, and those that are free, all of them and those that
    /// wait for a CPU to leave them: of the machine.
    pub distinct: u64,
    pub emptied: u64,
    pub dropped: u64,
    pub free: usize,
    pub parts: usize,
    pub leaving: usize,
    /// The bytes of the records in use: of the machine.
    pub record_bytes: usize,
    /// The waits for a block that another CPU compiled.
    pub claims: Waits,
    /// The waits for a free part of the region, and for the store to be
    /// emptied.
    pub stops: Waits,
    /// The parts that this CPU dropped, and the time that it took.
    pub cuts: Waits,
    /// The serializing instructions before a block that another CPU wrote
    /// into a part that was used before (D5).
    pub serialized: u64,
    /// The links that a drop of their target cut, and the serializing
    /// instructions of all threads for links into parts that were used before
    /// (`SharedCode::may_link`): of the machine. `JitCounts::links` counts the
    /// links that this CPU made.
    pub links_cut: u64,
    pub synced: u64,
    /// The links that this CPU did not make, because such an instruction was
    /// owed.
    pub links_put_off: u64,
}

/// The runs of a block that K3 checked on this CPU, and the whole block
/// while there are more to check.
#[derive(Default)]
struct Checked {
    runs: u32,
    kept: Option<Box<Body>>,
}

/// What a CPU has of its own beside the store that it shares.
pub(super) struct Member {
    store: Arc<SharedCode>,
    pub cpu: usize,
    class: Option<(Class, u32)>,
    /// `SharedCode::generation` of what the CPU holds.
    generation: u64,
    seated: Option<Arc<jit::seat::Seat>>,
    /// `SharedCode::drops` at its last quiet point.
    drops: u64,
    /// `SharedCode::renewed` at its last serializing instruction, and how
    /// many it ran.
    renewed: Cell<u64>,
    serialized: Cell<u64>,
    /// `SharedCounts::links_put_off`.
    put_off: Cell<u64>,
    /// The part of the region that the CPU writes into.
    open: Option<usize>,
    /// By the code of the block.
    checks: RefCell<FastMap<CodeName, Checked>>,
    /// Where the code is of the blocks that the CPU took last, and how often
    /// that was asked for and there.
    near: Near,
    near_hits: Cell<u64>,
    /// The misses of the jump cache whose block was still in its place
    /// (`jit::Jit::take_back`).
    taken_back: Cell<u64>,
    lookups: Cell<u64>,
    pub counts: SharedCounts,
    /// The region had no part for a block that went into no table.
    full: bool,
}

/// The address and the generation of the code of a block. No other block has
/// both, also when it is written to the same place later.
type CodeName = (u64, u64);

fn code_name(block: &Compiled) -> CodeName {
    block
        .code
        .map_or((0, 0), |code| (code.address, code.generation))
}

impl Drop for Member {
    fn drop(&mut self) {
        // Its part can be dropped as every other. The store was emptied when
        // the generation moved, and the part is no longer that of the CPU.
        if let Some(part) = self.open.take()
            && self.generation == self.store.signals.generation.load(Ordering::SeqCst)
        {
            self.store.fill(part);
        }
        // Also when the thread of the CPU panics in its loop.
        self.leave();
    }
}

impl Member {
    fn new(store: Arc<SharedCode>, cpu: usize) -> Self {
        Self {
            // The first entry renews what the CPU has.
            generation: 0,
            store,
            cpu,
            class: None,
            seated: None,
            drops: 0,
            renewed: Cell::new(0),
            serialized: Cell::new(0),
            put_off: Cell::new(0),
            open: None,
            checks: RefCell::default(),
            near: Near::new(),
            near_hits: Cell::new(0),
            taken_back: Cell::new(0),
            lookups: Cell::new(0),
            counts: SharedCounts::default(),
            full: false,
        }
    }

    /// The store, for as long as the caller needs it.
    ///
    /// # Safety
    /// The member outlives the result.
    unsafe fn store<'a>(&self) -> &'a SharedCode {
        // SAFETY: the `Arc` keeps the store, and the caller's promise.
        unsafe { &*Arc::as_ptr(&self.store) }
    }

    fn place(&self) -> &Place {
        &self.store.cpus[self.cpu]
    }

    /// Become busy, unless the store is being emptied. The vCPU says that it
    /// is busy before it looks at `stopping`, and the one that empties stores
    /// `stopping` before it looks who is busy: one of the two sees the other.
    /// The vCPU holds everything until `pass`.
    fn enter(&self) -> bool {
        let place = self.place();
        place.kept.store(0, Ordering::Relaxed);
        place.passed.store(0, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        if self.store.signals.stopping.load(Ordering::SeqCst) {
            self.leave();
            return false;
        }
        true
    }

    fn leave(&self) {
        self.place().passed.store(IDLE, Ordering::SeqCst);
    }

    /// Whether the CPU has to look at the store at its next quiet point.
    #[inline(always)]
    pub fn stopping(&self) -> bool {
        self.store.stopping() || self.full || self.store.drops() != self.drops
    }

    /// The CPU is about to run `block` of the store. When the bytes of its
    /// code held other code before, and were written since the CPU last ran a
    /// serializing instruction, it runs one (D5).
    #[inline(always)]
    fn take(&self, block: &Compiled) {
        if block.epoch > self.renewed.get() {
            // Before the instruction: every block up to this number was
            // written then.
            self.renewed.set(self.store.renewed.load(Ordering::Acquire));
            self.serialized.set(self.serialized.get() + 1);
            jit::serialize();
        }
    }

    /// Whether the CPU may do for `block` what `pending` asks. Only a link is
    /// for the other CPUs too.
    #[inline(always)]
    fn links(&self, pending: &Pending, block: &Compiled) -> bool {
        let may = !matches!(pending, Pending::Site { .. }) || self.store.may_link(block);
        self.put_off.set(self.put_off.get() + u64::from(!may));
        may
    }

    /// With the defect `SharedCode::keep_pending`: a link by the address of its
    /// jump, whatever code is there now.
    #[cfg(test)]
    fn stale_pending(&self, jit: &jit::Jit, mut pending: Pending) -> Pending {
        if let Pending::Site { from, .. } = &mut pending
            && self.store.keep_pending.load(Ordering::Relaxed)
        {
            from.generation = jit.generation_of(from.address).unwrap();
        }
        pending
    }

    fn key(&self, phys: u64, context: Context) -> Key {
        Key {
            phys,
            context,
            class: self.class.map_or(u32::MAX, |(_, number)| number),
        }
    }

    /// The block of the code at `phys` in `context`, of the code that the
    /// memory holds now.
    pub fn current<M: Memory>(&self, memory: &M, phys: u64, context: Context) -> Option<&Compiled> {
        self.lookups.set(self.lookups.get() + 1);
        self.store
            .find(&self.key(phys, context))
            .filter(|block| holds(memory, block))
    }

    /// `SharedCode::empty_idle`.
    pub fn empty_idle(&self) {
        self.store.empty_idle();
    }

    /// Whether K3 checks the next run of `block`, of which it checks `runs`.
    pub fn due(&self, block: &Compiled, runs: u32) -> bool {
        runs > 0
            && self
                .checks
                .borrow()
                .get(&code_name(block))
                .is_none_or(|checked| checked.runs < runs)
    }

    /// The whole of `block` for a check of K3, when the CPU has it.
    pub fn take_kept(&self, block: &Compiled) -> Option<Box<Body>> {
        let mut checks = self.checks.borrow_mut();
        checks.get_mut(&code_name(block))?.kept.take()
    }

    /// K3 checked a run of `block`: keep `kept` while it checks more.
    pub fn checked(&self, block: &Compiled, kept: Box<Body>, runs: u32) {
        let mut checks = self.checks.borrow_mut();
        let checked = checks.entry(code_name(block)).or_default();
        checked.runs += 1;
        checked.kept = (checked.runs < runs).then_some(kept);
    }
}

/// Whether `block` is of the code that the memory holds.
#[inline]
fn holds<M: Memory>(memory: &M, block: &Compiled) -> bool {
    block
        .watch
        .is_some_and(|word| memory.watch_holds(block.phys, word))
}

/// What a CPU runs next from the store that it shares.
pub(super) enum Next {
    /// A record of the store.
    Block(*const Compiled),
    /// A block that a later write would not end: it runs once.
    Once(BlockBox),
    /// Something can have changed: the loop looks again.
    Again,
}

impl<M: Memory> Cpu<M> {
    /// Run the blocks of `store`, which the other CPUs of the machine run
    /// and fill too, as its CPU number `cpu` (macos-m1 card #3145). `false`:
    /// the CPU keeps a cache of its own, because it needs one (`own_blocks`)
    /// or because its JIT is off.
    ///
    /// A CPU that needs a cache of its own later gets one then, and does not
    /// come back.
    pub fn share_code(&mut self, store: &Arc<SharedCode>, cpu: usize) -> std::io::Result<bool> {
        let Some(own) = &self.jit else {
            return Ok(false);
        };
        if cpu >= store.cpus.len() || self.own_blocks(store) {
            return Ok(false);
        }
        let mut jit = jit::Jit::of_shared(&store.code);
        jit.spread_jump_spaces();
        jit.host_flags = own.host_flags;
        jit.align_jumps = own.align_jumps;
        jit.counting = own.counting;
        jit.set_perf_map(self.jit_perf_map)?;
        self.jit = Some(jit);
        self.side.store = Some((store.clone(), cpu));
        self.side.running = Running(std::ptr::null());
        self.shared = Some(Member::new(store.clone(), cpu));
        self.drop_blocks();
        Ok(true)
    }

    /// Whether the CPU shares its blocks with the others.
    pub fn shares_code(&self) -> bool {
        self.shared.is_some()
    }

    /// Whether the CPU cannot use the blocks of `store`: a lockstep and a
    /// trace keep the accesses, for which the code of a block is another one,
    /// and a memory that does not say which code a write ended, or another
    /// memory, has no blocks there.
    fn own_blocks(&self, store: &SharedCode) -> bool {
        self.side.log.is_some()
            || self.trace.is_some()
            || !self.side.by_page
            || self.memory.host_mapping() != Some(store.memory)
    }

    fn drop_blocks(&mut self) {
        self.chaining.links.forget();
        self.blocks = Cache::new();
        self.singles = Cache::new();
        self.translator.forget();
    }

    /// Give the CPU a cache and a region of its own, with nothing in them.
    /// No code of the CPU runs.
    pub(super) fn leave_shared(&mut self) -> std::io::Result<()> {
        if self.shared.take().is_none() {
            return Ok(());
        }
        self.side.store = None;
        self.drop_blocks();
        self.jit = None;
        self.jit = Some(self.own_jit()?);
        Ok(())
    }

    /// At the start of `run` and `step`: the CPU can hold addresses of the
    /// store from here to `exit_shared`.
    pub(super) fn enter_shared(&mut self) {
        let Some(member) = &self.shared else {
            return;
        };
        if self.own_blocks(&member.store) {
            if let Err(error) = self.leave_shared() {
                self.jit_error = Some(error.to_string());
                self.side.mmu.set_fast(false);
            }
            return;
        }
        let class = self.class();
        let seat = match &self.lines {
            Some(lines) => &lines.seat,
            None => &self.seat,
        };
        let Some(member) = &mut self.shared else {
            return;
        };
        if member.class.is_none_or(|(known, _)| known != class) {
            member.class = Some((class, member.store.intern(class)));
            // The jump cache and the own table can hold blocks of the class
            // before.
            member.near.clear();
            self.chaining.links.forget();
            if let Some(jit) = &mut self.jit {
                jit.clear_jumps();
            }
        }
        if !member
            .seated
            .as_ref()
            .is_some_and(|now| Arc::ptr_eq(now, seat))
        {
            *lock(&member.place().seat) = Some(seat.clone());
            member.seated = Some(seat.clone());
        }
        if member.enter() {
            self.renew_shared();
            self.pass_shared();
        } else {
            self.park();
        }
    }

    pub(super) fn exit_shared(&mut self) {
        if let Some(member) = &self.shared {
            member.leave();
        }
    }

    fn class(&self) -> Class {
        Class {
            features: self.state.system.model.features,
            flags: self.block_flags(false),
            form: self.jit.as_ref().map_or(0, jit::Jit::form),
            chain: [
                self.chaining.sites,
                self.chaining.jumps,
                self.chaining.verify,
                self.chaining.serve,
                self.chaining.terminal,
            ],
        }
    }

    /// Start again what the CPU has beside the store, when that was emptied
    /// since the CPU last looked. The CPU is busy.
    fn renew_shared(&mut self) {
        let Some(member) = &mut self.shared else {
            return;
        };
        let generation = member.store.signals.generation.load(Ordering::SeqCst);
        if member.generation == generation {
            return;
        }
        member.generation = generation;
        member.full = false;
        member.open = None;
        member.near.clear();
        self.singles = Cache::new();
        if let Some(jit) = &mut self.jit {
            jit.renew();
        }
    }

    /// The CPU is busy and at a quiet point. When parts of the region were
    /// dropped since the last one, its jump cache can lead into them, and the
    /// link that it was about to make can be of a jump in one (L3): both are
    /// emptied, and its own table drops their blocks. From here the CPU holds
    /// nothing of those parts (D2).
    fn pass_shared(&mut self) {
        let Some(member) = &mut self.shared else {
            return;
        };
        let drops = member.store.drops();
        if member.drops != drops {
            member.drops = drops;
            self.side.parts_gone = false;
            // The cut of a link was written before the number moved.
            jit::serialize();
            #[cfg(test)]
            let forget = !member.store.keep_pending.load(Ordering::Relaxed);
            #[cfg(not(test))]
            let forget = true;
            if forget {
                self.chaining.links.forget();
            }
            if let Some(jit) = &mut self.jit {
                jit.clear_jumps();
                member.near.drop_parts(jit);
                let checks = member.checks.get_mut();
                checks.retain(|(address, generation), _| {
                    jit.generation_of(*address) == Some(*generation)
                });
            }
        }
        member.place().passed.store(drops, Ordering::SeqCst);
    }

    /// The head of the loop found that parts were dropped, that the store is
    /// being emptied, or that the CPU needs a part.
    #[cold]
    pub(super) fn stop_shared(&mut self) {
        if self
            .shared
            .as_ref()
            .is_some_and(|member| member.store.stopping())
        {
            self.park();
        }
        self.pass_shared();
        if self
            .shared
            .as_mut()
            .is_some_and(|member| std::mem::take(&mut member.full))
        {
            self.out_of_loop(Self::await_part);
            // The blocks that found no part count as refused.
            self.singles = Cache::new();
        }
    }

    /// A quiet point: wait until the store is emptied. The CPU holds no
    /// address of a record or of code.
    fn park(&mut self) {
        let _stands = track::enter(track::What::Part, 0);
        let started = std::time::Instant::now();
        let Some(member) = &self.shared else {
            return;
        };
        // SAFETY: nothing here drops the member.
        let store = unsafe { member.store() };
        member.leave();
        loop {
            // No other CPU waits for this one to take its mail.
            self.out_of_loop(|_| {
                turn(|| !store.signals.stopping.load(Ordering::SeqCst), |_| {});
            });
            if self.shared.as_ref().is_none_or(Member::enter) {
                break;
            }
        }
        self.renew_shared();
        self.pass_shared();
        self.count_stop(started);
    }

    fn count_stop(&mut self, started: std::time::Instant) {
        if let Some(member) = &mut self.shared {
            let ns = started.elapsed().as_nanos() as u64;
            member.counts.stops.add(true, ns);
        }
    }

    /// Give back what the CPUs left, and drop the oldest parts while the
    /// store needs it (D1). The CPU holds no claim.
    fn make_room(&mut self) {
        let Some(member) = &mut self.shared else {
            return;
        };
        let store = member.store.clone();
        let _stands = track::enter(track::What::Cut, 0);
        store.reclaim();
        loop {
            let started = std::time::Instant::now();
            if !store.drop_oldest() {
                break;
            }
            let ns = started.elapsed().as_nanos() as u64;
            member.counts.cuts.add(true, ns);
        }
    }

    /// Wait until a part of the region is free. The CPU holds no address of a
    /// record or of code, and no claim, so this is a quiet point. The caller
    /// has the CPU out of its run loop.
    #[cold]
    fn await_part(&mut self) {
        let Some(member) = &self.shared else {
            return;
        };
        // SAFETY: nothing here drops the member.
        let store = unsafe { member.store() };
        let started = std::time::Instant::now();
        let _stands = track::enter(track::What::Part, 1);
        let mut turns = 0u32;
        let mut wait = Wait::new();
        loop {
            self.pass_shared();
            self.make_room();
            // The store can be emptied meanwhile only while no CPU is busy.
            if store.code.free_parts() > 0 {
                break;
            }
            // Again and again: a kick can be lost.
            if turns == 0 {
                store.kick_late();
            }
            if wait.pause() {
                store.kick_late();
            }
            turns += 1;
        }
        if turns > 0 {
            self.count_stop(started);
        }
    }

    /// The parts that the CPU filled since the last call are those of the
    /// store now, and can be dropped. Whether there was one.
    fn hand_over_parts(&mut self) -> bool {
        let (Some(member), Some(jit)) = (&mut self.shared, &mut self.jit) else {
            return false;
        };
        let open = jit.part();
        if member.open == open {
            return false;
        }
        for part in jit.take_closed() {
            member.store.fill(part);
        }
        member.open = open;
        true
    }

    /// The region had no part for the code of a block that is in no table.
    pub(super) fn note_full(&mut self) {
        if let (Some(member), Some(jit)) = (&mut self.shared, &mut self.jit) {
            member.full |= jit.take_full();
        }
        if self.hand_over_parts() {
            self.make_room();
        }
    }

    /// The block of the code at `phys` for the state of now: of the store,
    /// or compiled by this CPU for all of them. The CPU can take mail here, so
    /// `phys` can be of a translation that is gone after it.
    pub(super) fn take_shared(&mut self, phys: u64) -> Result<Next, Refused> {
        let context = self.state.context;
        let Some(member) = &self.shared else {
            return Err(Refused::Stop(host("the CPU shares no blocks")));
        };
        if let Some(block) = member.current(&self.memory, phys, context) {
            let block = &raw const *block;
            // SAFETY: a record of the store lives until the next quiet point.
            member.take(unsafe { &*block });
            // SAFETY: as above.
            self.keep_near(unsafe { &*block });
            // The page of a block that the CPU runs (the header, D2 of card
            // #3131).
            self.side.mark_code(phys);
            return Ok(Next::Block(block));
        }
        let key = member.key(phys, context);
        self.translate_away(|cpu| cpu.compile_shared(phys, key))
    }

    /// `take_shared` for a block that is not in the table: compile it, or wait
    /// for the CPU that does. The CPU can be out of its run loop: this reads the
    /// code at a physical address, and whether the block is of the code that is
    /// there says its watch word.
    fn compile_shared(&mut self, phys: u64, key: Key) -> Result<Next, Refused> {
        let Some(member) = &self.shared else {
            return Err(Refused::Stop(host("the CPU shares no blocks")));
        };
        let cpu = member.cpu;
        // SAFETY: the member stays to the end of the function.
        let store = unsafe { member.store() };
        if store.is_full() {
            self.make_room();
        }
        let claim = match store.claim(cpu, &key, |block| holds(&self.memory, block)) {
            Claimed::Mine(claim) => claim,
            Claimed::Ready => return Ok(Next::Again),
            Claimed::Wait(other) => {
                self.out_of_loop(|cpu| cpu.await_claim(store, &other));
                return Ok(Next::Again);
            }
        };
        let _stands = track::enter(track::What::Translate, phys);
        let started = std::time::Instant::now();
        // A fault gives the claim back.
        let translated = self.translate(phys, false);
        self.translation_ns += started.elapsed().as_nanos() as u64;
        let mut block = translated?;
        if block.stamp.is_none() || !holds(&self.memory, &block) {
            // I2: a write raced the translation, or the memory does not say
            // when the code ends.
            drop(claim);
            self.jit_counts.unpublished += 1;
            return Ok(Next::Once(block));
        }
        block.class = key.class;
        let new = store.note(&block);
        block.origin = match (new, claim.stale) {
            (true, _) => Origin::First,
            (false, true) => Origin::Invalidated,
            (false, false) => Origin::Evicted,
        };
        self.jit_counts.origin(block.origin);
        let Some(jit) = self.jit.as_mut() else {
            return Err(Refused::Stop(host("a CPU that shares blocks has no JIT")));
        };
        let chaining = &self.chaining;
        block.compile_code(
            &self.translator.lifted,
            &self.translator.numbers,
            jit,
            &mut self.shape_buffers,
            self.state.pc(),
            chaining.sites,
            chaining.jumps,
            chaining.verify,
            chaining.serve,
            chaining.terminal && chaining.serve && !chaining.verify,
        );
        // The record of a block without code goes with the part that the CPU
        // writes into, too.
        let part = match &block.code {
            Some(code) => jit.part_of(code),
            None => jit.open_part(),
        };
        let full = jit.take_full();
        let part = part.filter(|_| !full);
        let reused = jit.reused();
        let opened = self.hand_over_parts();
        let Some(part) = part else {
            drop(claim);
            self.out_of_loop(Self::await_part);
            return Ok(Next::Again);
        };
        block.part = part as u32;
        // The code is written: a CPU that sees the number sees the code.
        block.epoch = match reused {
            true => store.renewed.fetch_add(1, Ordering::AcqRel) + 1,
            false => 0,
        };
        self.jit_counts.records += 1;
        self.jit_counts.record_bytes += block.heap_bytes() as u64;
        let stale = claim.stale;
        let block = &raw const *claim.publish(block);
        if lock(&store.records[part]).len() >= store.part_entries
            && let Some(jit) = &mut self.jit
        {
            // Small blocks: the part goes before it is full of code. The
            // block stays until the next quiet point of this CPU.
            jit.close_part();
        }
        if self.hand_over_parts() || opened {
            self.make_room();
        }
        // SAFETY: a record of the store lives until the next quiet point.
        self.keep_near(unsafe { &*block });
        if let Some(member) = &mut self.shared {
            member.counts.published += 1;
            member.counts.replaced += u64::from(stale);
        }
        Ok(Next::Block(block))
    }

    /// Wait until the CPU that holds the claim `other` gave it back or put
    /// its block into the store (W2). This is a quiet point, and the caller has
    /// the CPU out of its run loop.
    fn await_claim(&mut self, store: &SharedCode, other: &Awaited) {
        let _stands = track::enter(track::What::Claim, 0);
        let started = std::time::Instant::now();
        turn(
            || other.over() || store.stopping(),
            |_| {
                if self
                    .shared
                    .as_ref()
                    .is_some_and(|member| member.drops != store.drops())
                {
                    self.pass_shared();
                }
            },
        );
        if let Some(member) = &mut self.shared {
            member
                .counts
                .claims
                .add(true, started.elapsed().as_nanos() as u64);
        }
    }

    /// `JitCounts::shared`.
    pub(super) fn shared_counts(&self) -> SharedCounts {
        self.shared
            .as_ref()
            .map_or_else(SharedCounts::default, |member| SharedCounts {
                on: true,
                lookups: member.lookups.get(),
                near: member.near_hits.get(),
                taken_back: member.taken_back.get(),
                distinct: member.store.distinct.load(Ordering::Relaxed),
                emptied: member.store.signals.generation.load(Ordering::Relaxed) - 1,
                dropped: member.store.drops(),
                free: member.store.code.free_parts(),
                parts: member.store.code.parts(),
                leaving: lock(&member.store.parts).dropped.len(),
                record_bytes: member.store.bytes.load(Ordering::Relaxed),
                serialized: member.serialized.get(),
                links_cut: member.store.code.links_cut(),
                synced: lock(&member.store.syncing).1,
                links_put_off: member.put_off.get(),
                ..member.counts
            })
    }

    /// The CPU took or compiled `block`, a record of the store: keep where its
    /// code is in the CPU's own table.
    fn keep_near(&self, block: &Compiled) {
        if let (Some(member), Some(jit), Some(code)) = (&self.shared, &self.jit, &block.code)
            && jit.current(code)
        {
            let key = context_key(block.context);
            member.near.keep(jit, block.phys, key, code.address);
        }
    }

    /// Empty the CPU's own table.
    pub(super) fn forget_near(&self) {
        if let Some(member) = &self.shared {
            member.near.clear();
        }
    }

    /// A page ended whose blocks this CPU can have in its jump cache and its
    /// own table: the first is emptied, and the second drops the page. `own`:
    /// a store of this CPU ended it.
    pub(super) fn end_shared_page(&mut self, address: u64, own: bool, first: &mut bool) {
        if self.shared.is_none() || !(own || self.side.holds_code(address)) {
            return;
        }
        if std::mem::take(first) {
            self.chaining.links.forget();
            if let Some(jit) = &mut self.jit {
                jit.clear_jumps();
            }
        }
        if let Some(member) = &self.shared {
            member.near.drop_page(address);
        }
        // The CPU holds no block of the page any more, and marks it again
        // when it takes one.
        self.side.forget_code(address);
        self.jit_counts.pages_ended += 1;
    }
}

/// Parts of the region were dropped while the CPU waited: its own table forgets
/// their blocks, as its jump cache does (`Env::came_back`).
///
/// # Safety
/// As for `serve_jump`.
#[cold]
pub(super) unsafe fn forget_parts(lookup: Option<JumpLookup>, jit: &jit::Jit) {
    if let Some(lookup) = lookup
        && !lookup.shared.is_null()
    {
        // SAFETY: the caller's promise. Only the cells are touched.
        unsafe { (*lookup.shared).near.drop_parts(jit) };
    }
}

/// `serve_from` for a CPU that shares its blocks.
///
/// # Safety
/// As for `serve_jump`. `lookup.shared` is the member of the CPU.
pub(super) unsafe fn serve_shared<M: Memory>(
    env: &mut Env<M>,
    lookup: JumpLookup,
    (phys, context): BlockKey,
    pc: u64,
    key: u64,
    span: u8,
) -> u64 {
    // SAFETY: the caller's promise. Both are only read, but for their cells.
    let (member, jit) = unsafe { (&*lookup.shared, &*lookup.jit) };
    // A block that K3 has checks left of is reached through its record.
    if lookup.check == 0 {
        // The entry that the translation was taken from. What ends code drops
        // it as it drops the entries of the own table.
        if let Some(code) = jit.take_back(pc, key, span, phys) {
            member.taken_back.set(member.taken_back.get() + 1);
            return code;
        }
        if let Some(code) = member.near.find(jit, phys, key) {
            member.near_hits.set(member.near_hits.get() + 1);
            jit.fill_code(pc, key, span, phys, code);
            return code;
        }
    }
    let Some(block) = member.current(&*env.memory, phys, context) else {
        return 0;
    };
    let Some(code) = block.code.filter(|_| !member.due(block, lookup.check)) else {
        return 0;
    };
    // As in `Cpu::take_shared`.
    member.take(block);
    env.side.mark_code(phys);
    if jit.current(&code) {
        jit.fill_code(pc, key, span, phys, code.address);
        member.near.keep(jit, phys, key, code.address);
        code.address
    } else {
        0
    }
}

/// `execute` for a block of the store that the CPU shares.
///
/// # Safety
/// `block` is a record of the store, and the CPU is busy and passed no quiet
/// point since it took the block.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn execute_shared<M: Memory>(
    block: *const Compiled,
    member: &Member,
    state: &mut State,
    memory: &mut M,
    side: &mut Side,
    run: JitRun,
    pending: Option<Pending>,
    epoch: u64,
    budget: u64,
) -> Ran {
    let JitRun {
        jit,
        counts,
        check,
        chaining,
        seat,
        blocks,
        buffers: _,
        lifter,
        terminal,
    } = run;
    // SAFETY: the caller's promise. Nothing writes a record of the store.
    let compiled = unsafe { &*block };
    let stopped = |stop| Ran {
        count: 0,
        halt: Some(Halt::Stop(stop)),
        terminal: None,
        pending: None,
    };
    let Some(jit) = jit.as_mut() else {
        return stopped(host("a CPU that shares blocks has no JIT"));
    };
    let user = state.context.el == 0;
    sync_jumps(jit, chaining, side, user);
    let mmu = side.mmu.changes();
    let entry = compiled.code.filter(|entry| jit.current(entry));
    let due = entry.is_some() && member.due(compiled, check);
    // A block that K3 has checks left of is reached through the loop alone.
    if let Some(pending) = pending
        && entry.is_some()
        && !due
        // The compile of this block waited for the others, and the code that
        // the jump is in can be gone since (L3).
        && !side.parts_gone
        && member.links(&pending, compiled)
    {
        #[cfg(test)]
        let pending = member.stale_pending(jit, pending);
        let pc = state.pc();
        let span = fetch_span(&mut side.mmu, pc, user);
        make_link(jit, chaining, pending, compiled, (pc, span), epoch, mmu);
    }
    let mut alone = None;
    if let Some(entry) = entry {
        if due {
            let mut kept = match member.take_kept(compiled) {
                Some(kept) => kept,
                None => match lifter.lift_again(compiled) {
                    Ok(()) => lifter.lifted.keep(),
                    Err(stop) => return stopped(stop),
                },
            };
            let (count, halt) =
                compiled.compare(&mut kept, &entry, jit, lifter, state, memory, side);
            member.checked(compiled, kept, check);
            counts.checked_runs += 1;
            counts.checked_instructions += u64::from(count);
            counts.exit(&halt);
            alone = Some((count, halt));
        } else {
            let served = (counts.shared_clears, counts.shared_spaces);
            let terminal = chaining.terminal.then_some(Terminal {
                seen: &raw mut chaining.seen,
                ..terminal
            });
            // SAFETY: the caller's promise. The jump cache reaches records of
            // the store alone, which live until the CPU passes a quiet point,
            // but for a wait inside a block (`Env::came_back`).
            let ran = unsafe {
                run_chained(
                    block.cast_mut(),
                    &entry,
                    jit,
                    lifter,
                    state,
                    memory,
                    side,
                    budget,
                    counts,
                    None,
                    Some(seat),
                    (chaining.serve && !chaining.verify).then_some(JumpLookup {
                        blocks,
                        shared: member,
                        jit: &raw const *jit,
                        epoch,
                        changes: mmu,
                        check,
                        terminal,
                    }),
                )
            };
            jit.count_shared(
                counts.shared_clears - served.0,
                counts.shared_spaces - served.1,
            );
            if let Some(ran) = ran {
                counts.exit(&ran.halt);
                return ran;
            }
            counts.exits_budget += 1;
        }
    } else {
        counts.refused_runs += 1;
    }
    let (count, halt) = alone.unwrap_or_else(|| {
        let (count, halt) = lifter.interpret_again(compiled, state, memory, side);
        counts.interpreted_runs += 1;
        counts.interpreted_instructions += u64::from(count);
        (count, halt)
    });
    let (halt, end) = ended(halt);
    Ran {
        count,
        halt,
        terminal: compiled.terminal.map(|(_, trap)| trap).filter(|_| end),
        pending: None,
    }
}

#[cfg(test)]
mod tests;
