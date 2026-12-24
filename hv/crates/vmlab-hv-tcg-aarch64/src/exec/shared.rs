//! One store and one region of compiled code for all vCPUs of a machine
//! (macos-m1 card #3145, the first half of step B5 of card #3124; the rules
//! W, F and I are of section 3 of its report). Off unless the owner of the
//! CPUs gives each of them the same `SharedCode` (`Cpu::share_code`).
//!
//! **The table.** A bucket is one line of the host's cache: a word with a
//! lock and seven slots. A slot is empty, holds the address of a record, or
//! holds the claim of a vCPU that compiles the block now. The key of a block
//! is its physical address, its `Context` and its class (`Class`). A record
//! does not change after it is in the table, and stays allocated until the
//! store is emptied, also when a newer record of its key took its slot.
//!
//! **Who compiles.** A vCPU that finds no record claims the key under the
//! lock of its bucket (W1), compiles with no lock held into a part of the
//! region that it alone writes, and puts the record in the slot. A second one
//! waits for the claim, and takes its mail while it waits (W2): the compiling
//! vCPU may be waiting for that. A claim that is dropped without a record is
//! free again (W3, `Claim`).
//!
//! **A lookup** takes no lock and writes nothing (F1).
//!
//! **What a write into code does.** A record has the watch word that its page
//! had when its code was read (`Memory::watch_code`). A write makes the word
//! even, and the word never comes back, so each lookup compares the two and
//! takes no record of old code: no list of the blocks of a page is needed
//! here. The next compile of the key takes the slot of the old record. What a
//! vCPU has beside the table is its jump cache. It empties that when a write
//! ended a page that it took a block of (`Side::code_set`). For that, a vCPU
//! marks the page of a block when it **takes** the block, not only when it
//! compiles one: its own store into the page then also ends the block where
//! another vCPU's write has made the word even just before and has not named
//! the page or posted its mail yet (review of #3131, D2).
//!
//! **Full.** When the region or the store is full, one vCPU stops the others
//! at a quiet point, empties both, and lets them go on (`Cpu::empty_shared`).
//! A quiet point is a place where a vCPU holds no address of a record or of
//! code: the head of the loop, a wait for a claim, and everywhere outside
//! `Cpu::run`. A vCPU inside a device access is not at one: the access
//! returns into its block. A vCPU takes its mail while it waits here too.
//! After it was stopped, it starts its view of the region, its jump cache and
//! its blocks of one instruction again (`Cpu::renew_shared`).
//!
//! Sources read: none. This file holds no instruction semantics.

use super::*;
use std::alloc::Layout;
use std::cell::{Cell, RefCell, UnsafeCell};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, fence};
use std::sync::{Arc, Mutex, MutexGuard};

const SLOTS: usize = 7;
/// The word of a bucket: its lock, and that a key whose bucket this is can
/// be in the next bucket.
const LOCKED: u64 = 1;
const OVERFLOW: u64 = 2;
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
    /// `Chaining`.
    pub form: u8,
    pub chain: [bool; 4],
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

/// What the store has of one vCPU, on cache lines of its own.
#[derive(Default)]
#[repr(align(128))]
struct Place {
    /// The vCPU can hold addresses of records and of code.
    busy: AtomicBool,
    /// The key of its claim, as `Key::phys` and `Key::rest`. It writes them
    /// under the lock of the bucket of the claim.
    claim: [AtomicU64; 2],
    /// Its compiled code, for a kick.
    seat: Mutex<Option<Arc<jit::seat::Seat>>>,
    /// The records that it published since the store was emptied.
    records: Mutex<Vec<BlockBox>>,
}

/// The records that are freed at each publish of one, of those that an
/// emptying took: freeing them all at once would hold the vCPU for longer
/// than a guest lets a lock be held (card #2923).
const FREED: usize = 4;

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
    /// A vCPU stops the others to empty the store.
    stopping: AtomicBool,
    /// Moves at each emptying.
    generation: AtomicU64,
    entries: AtomicUsize,
    bytes: AtomicUsize,
    /// The bounds of `entries` and of `bytes`.
    most_entries: usize,
    most_bytes: usize,
    classes: Mutex<Vec<Class>>,
    retired: Mutex<Vec<BlockBox>>,
    /// A digest of each block that was compiled, with its words: for the
    /// count of the different ones.
    seen: Box<[Mutex<FastSet<u64>>]>,
    distinct: AtomicU64,
}

// SAFETY: the table is read by busy vCPUs and replaced only while none is
// (`empty`). A record is not written after it is in the table. Everything else
// is atomic or behind a lock.
unsafe impl Send for SharedCode {}
// SAFETY: as above.
unsafe impl Sync for SharedCode {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Turn until `done`, and let another thread run now and then. `each` runs
/// at every turn, with its number.
fn turn(mut done: impl FnMut() -> bool, mut each: impl FnMut(u32)) {
    let mut turns = 0u32;
    while !done() {
        turns = turns.wrapping_add(1);
        each(turns);
        if turns.is_multiple_of(64) {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
}

/// `count` empty buckets. The host gives memory for those that are used.
fn buckets(count: usize) -> Box<[Bucket]> {
    let layout = Layout::array::<Bucket>(count).expect("a table of at most 64 MiB");
    // SAFETY: the layout is not empty, zeros are a valid `Bucket`, and a box
    // of a slice has this layout.
    unsafe {
        let at = std::alloc::alloc_zeroed(layout).cast::<Bucket>();
        if at.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        Box::from_raw(std::ptr::slice_from_raw_parts_mut(at, count))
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
    cpu: usize,
    home: usize,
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
        lock(&store.cpus[self.cpu].records).push(record);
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
        // SAFETY: the record is in `records`, which are kept until the store
        // is emptied, and its allocation does not move.
        unsafe { &*at }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let _bucket = self.store.lock_bucket(self.home);
        self.slot.store(0, Ordering::Release);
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
        Ok(Arc::new(Self {
            memory,
            table: UnsafeCell::new(buckets(count)),
            cpus: (0..cpus).map(|_| Place::default()).collect(),
            stopping: AtomicBool::new(false),
            generation: AtomicU64::new(1),
            entries: AtomicUsize::new(0),
            bytes: AtomicUsize::new(0),
            most_entries: count * SLOTS / 2,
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
    fn chain(&self, home: usize) -> impl Iterator<Item = &AtomicU64> {
        let buckets = self.buckets();
        let mut next = Some(home);
        std::iter::from_fn(move || {
            let at = next?;
            let bucket = &buckets[at];
            // Before the slots: a key that went over is seen, or the lookup
            // came before it.
            let over = bucket.word.load(Ordering::Acquire) & OVERFLOW != 0;
            let after = (at + 1) & (buckets.len() - 1);
            next = (over && after != home).then_some(after);
            Some(bucket.slots.iter())
        })
        .flatten()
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
        // whole record, which lives until the store is emptied, and that
        // waits for the caller.
        Some(unsafe { &*((value & ADDRESS) as *const Compiled) })
    }

    /// The record of `key`, which can be of older code. No lock is taken and
    /// nothing is written (F1).
    pub(super) fn find(&self, key: &Key) -> Option<&Compiled> {
        let hash = key.hash();
        let tag = Key::tag(hash);
        self.chain(hash as usize & (self.buckets().len() - 1))
            // SAFETY: the vCPU that looks is busy.
            .filter_map(|slot| unsafe { self.record(slot.load(Ordering::Acquire), tag) })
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
        for slot in self.chain(home) {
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
                old = Some(slot);
                break;
            }
        }
        let mine = &self.cpus[cpu].claim;
        mine[0].store(key.phys, Ordering::Relaxed);
        mine[1].store(key.rest(), Ordering::Relaxed);
        let value = tag << TAG_SHIFT | (cpu as u64) << 1 | CLAIM;
        let slot = match old {
            Some(slot) => {
                slot.store(value, Ordering::Release);
                slot
            }
            None => self.free_slot(home, value),
        };
        Claimed::Mine(Claim {
            store: self,
            cpu,
            home,
            tag,
            slot,
            stale: old.is_some(),
        })
    }

    /// Put `value` into the first free slot for a key of the bucket `home`.
    fn free_slot(&self, home: usize, value: u64) -> &AtomicU64 {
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
                    return slot;
                }
            }
            // `most_entries` leaves half of the slots free.
            buckets[at].word.fetch_or(OVERFLOW, Ordering::Release);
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

    /// Whether a vCPU stops the others.
    #[inline(always)]
    pub(super) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    fn others_busy(&self, cpu: Option<usize>) -> bool {
        self.cpus
            .iter()
            .enumerate()
            .any(|(id, place)| Some(id) != cpu && place.busy.load(Ordering::SeqCst))
    }

    fn kick_busy(&self, cpu: usize) {
        for (id, place) in self.cpus.iter().enumerate() {
            if id != cpu
                && place.busy.load(Ordering::SeqCst)
                && let Some(seat) = &*lock(&place.seat)
            {
                seat.kick();
            }
        }
    }

    /// Drop every record and all code.
    ///
    /// # Safety
    /// `stopping` is set by the caller, and no other vCPU is busy. The caller
    /// holds no address of a record or of code.
    unsafe fn empty(&self) {
        let count = self.buckets().len();
        // SAFETY: nothing reads the table (the caller's promise): a vCPU
        // reads it only while it is busy.
        unsafe { *self.table.get() = buckets(count) };
        let mut retired = lock(&self.retired);
        for place in &self.cpus {
            retired.append(&mut lock(&place.records));
        }
        drop(retired);
        self.entries.store(0, Ordering::Relaxed);
        self.bytes.store(0, Ordering::Relaxed);
        // SAFETY: as above, and a vCPU that comes back sees the generation
        // move and renews its view (`Cpu::enter_shared`, `Cpu::park`).
        unsafe { self.code.empty() };
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Empty the store when it holds something and no vCPU is busy: the
    /// machine is paused, and a vCPU gets another state (I9).
    pub(super) fn empty_idle(&self) {
        if self.entries.load(Ordering::SeqCst) == 0 && self.code.parts_taken() == 0 {
            return;
        }
        if self.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        if !self.others_busy(None) {
            // SAFETY: a vCPU that becomes busy now looks at `stopping` first
            // (`Member::enter`), and none was. The caller is outside its loop.
            unsafe { self.empty() };
        }
        self.stopping.store(false, Ordering::SeqCst);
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
    /// The blocks that this CPU put into the store, and those of them that
    /// took the place of a block of older code.
    pub published: u64,
    pub replaced: u64,
    /// The blocks of all CPUs together that differ in their name or their
    /// words, and the times that the store was emptied: of the machine.
    pub distinct: u64,
    pub emptied: u64,
    /// The waits for a block that another CPU compiled.
    pub claims: Waits,
    /// The waits for the store to be emptied, by this CPU or another.
    pub stops: Waits,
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
    /// By the address of the record, since the store was emptied.
    checks: RefCell<FastMap<usize, Checked>>,
    lookups: Cell<u64>,
    pub counts: SharedCounts,
    /// The region had no part for a block that went into no table.
    full: bool,
}

impl Drop for Member {
    fn drop(&mut self) {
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
            checks: RefCell::default(),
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
    fn enter(&self) -> bool {
        self.place().busy.store(true, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        if self.store.stopping.load(Ordering::SeqCst) {
            self.leave();
            return false;
        }
        true
    }

    fn leave(&self) {
        self.place().busy.store(false, Ordering::SeqCst);
    }

    #[inline(always)]
    pub fn stopping(&self) -> bool {
        self.store.stopping() || self.full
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
                .get(&(&raw const *block as usize))
                .is_none_or(|checked| checked.runs < runs)
    }

    /// The whole of `block` for a check of K3, when the CPU has it.
    pub fn take_kept(&self, block: &Compiled) -> Option<Box<Body>> {
        let mut checks = self.checks.borrow_mut();
        checks.get_mut(&(&raw const *block as usize))?.kept.take()
    }

    /// K3 checked a run of `block`: keep `kept` while it checks more.
    pub fn checked(&self, block: &Compiled, kept: Box<Body>, runs: u32) {
        let mut checks = self.checks.borrow_mut();
        let checked = checks.entry(&raw const *block as usize).or_default();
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
            // The jump cache can hold blocks of the class before.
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
        let generation = member.store.generation.load(Ordering::SeqCst);
        if member.generation == generation {
            return;
        }
        member.generation = generation;
        member.full = false;
        member.checks.get_mut().clear();
        self.chaining.links.forget();
        self.singles = Cache::new();
        if let Some(jit) = &mut self.jit {
            jit.renew();
        }
    }

    /// The head of the loop found that the store is being emptied, or that
    /// it has to be.
    #[cold]
    pub(super) fn stop_shared(&mut self) {
        if self.shared.as_ref().is_some_and(|member| member.full) {
            self.empty_shared();
        } else {
            self.park();
        }
    }

    /// A quiet point: wait until the store is emptied. The CPU holds no
    /// address of a record or of code.
    fn park(&mut self) {
        let started = std::time::Instant::now();
        let Some(member) = &self.shared else {
            return;
        };
        // SAFETY: nothing here drops the member.
        let store = unsafe { member.store() };
        member.leave();
        loop {
            turn(
                || !store.stopping.load(Ordering::SeqCst),
                // Another CPU can wait for this one to take its mail.
                |_| self.side.take_mail(),
            );
            if self.shared.as_ref().is_none_or(Member::enter) {
                break;
            }
        }
        self.renew_shared();
        if let Some(member) = &mut self.shared {
            member
                .counts
                .stops
                .add(true, started.elapsed().as_nanos() as u64);
        }
    }

    /// The region or the store is full: stop the other CPUs at a quiet point,
    /// empty both, and let them go on. The CPU holds no address of a record
    /// or of code, and no claim.
    #[cold]
    pub(super) fn empty_shared(&mut self) {
        let Some(member) = &self.shared else {
            return;
        };
        let cpu = member.cpu;
        // SAFETY: nothing here drops the member.
        let store = unsafe { member.store() };
        if store.stopping.swap(true, Ordering::SeqCst) {
            // Another one does it.
            return self.park();
        }
        // Another one did it since this CPU found the store full.
        if store.generation.load(Ordering::SeqCst) == member.generation {
            let started = std::time::Instant::now();
            turn(
                || !store.others_busy(Some(cpu)),
                |turns| {
                    // A CPU that waits for this one to take its mail.
                    self.side.take_mail();
                    // Again and again: a kick can be lost.
                    if turns % 64 == 1 {
                        store.kick_busy(cpu);
                    }
                },
            );
            // SAFETY: `stopping` is set, and no other CPU is busy.
            unsafe { store.empty() };
            if let Some(member) = &mut self.shared {
                member
                    .counts
                    .stops
                    .add(true, started.elapsed().as_nanos() as u64);
            }
        }
        store.stopping.store(false, Ordering::SeqCst);
        self.renew_shared();
    }

    /// The region had no part for the code of a block that is in no table.
    pub(super) fn note_full(&mut self) {
        if let (Some(member), Some(jit)) = (&mut self.shared, &mut self.jit) {
            member.full |= jit.take_full();
        }
    }

    /// The block of the code at `phys` for the state of now: of the store,
    /// or compiled by this CPU for all of them.
    pub(super) fn take_shared(&mut self, phys: u64) -> Result<Next, Refused> {
        let context = self.state.context;
        let Some(member) = &self.shared else {
            return Err(Refused::Stop(host("the CPU shares no blocks")));
        };
        if let Some(block) = member.current(&self.memory, phys, context) {
            let block = &raw const *block;
            // The page of a block that the CPU runs (the header, D2).
            self.side.mark_code(phys);
            return Ok(Next::Block(block));
        }
        let (cpu, key) = (member.cpu, member.key(phys, context));
        // SAFETY: the member stays to the end of the function.
        let store = unsafe { member.store() };
        if store.is_full() {
            self.empty_shared();
            return Ok(Next::Again);
        }
        let claim = match store.claim(cpu, &key, |block| holds(&self.memory, block)) {
            Claimed::Mine(claim) => claim,
            Claimed::Ready => return Ok(Next::Again),
            Claimed::Wait(other) => {
                self.await_claim(store, &other);
                return Ok(Next::Again);
            }
        };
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
            false,
            chaining.jumps,
            chaining.verify,
            chaining.serve,
            chaining.terminal && chaining.serve && !chaining.verify,
        );
        if jit.take_full() {
            drop(claim);
            self.empty_shared();
            return Ok(Next::Again);
        }
        self.jit_counts.records += 1;
        self.jit_counts.record_bytes += block.heap_bytes() as u64;
        let stale = claim.stale;
        let block = &raw const *claim.publish(block);
        if let Some(member) = &mut self.shared {
            member.counts.published += 1;
            member.counts.replaced += u64::from(stale);
        }
        Ok(Next::Block(block))
    }

    /// Wait until the CPU that holds the claim `other` gave it back or put
    /// its block into the store (W2). This is a quiet point.
    fn await_claim(&mut self, store: &SharedCode, other: &Awaited) {
        let started = std::time::Instant::now();
        turn(
            // The one that empties the store waits for this CPU too.
            || other.over() || store.stopping(),
            |_| self.side.take_mail(),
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
                distinct: member.store.distinct.load(Ordering::Relaxed),
                emptied: member.store.generation.load(Ordering::Relaxed) - 1,
                ..member.counts
            })
    }

    /// A page ended whose blocks this CPU can have in its jump cache: that
    /// is emptied. `own`: a store of this CPU ended it.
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
        // The CPU holds no block of the page any more, and marks it again
        // when it takes one.
        self.side.forget_code(address);
        self.jit_counts.pages_ended += 1;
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
    let Some(block) = member.current(&*env.memory, phys, context) else {
        return 0;
    };
    let Some(code) = block.code.filter(|_| !member.due(block, lookup.check)) else {
        return 0;
    };
    // As in `Cpu::take_shared`.
    env.side.mark_code(phys);
    if jit.fill_shared(pc, key, span, &code) {
        code.address
    } else {
        0
    }
}

/// `execute` for a block of the store that the CPU shares. Its exits go
/// through the jump cache: no jump is linked.
///
/// # Safety
/// `block` is a record of the store, and the CPU is busy.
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
    sync_jumps(jit, chaining, side);
    let mmu = side.mmu.changes();
    let entry = compiled.code.filter(|entry| jit.current(entry));
    let due = entry.is_some() && member.due(compiled, check);
    // A block that K3 has checks left of is reached through the loop alone.
    if let Some(pending) = pending
        && entry.is_some()
        && !due
    {
        let pc = state.pc();
        let span = fetch_span(&side.mmu, pc);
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
            // the store alone, which live while the CPU is busy.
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
