//! What a vCPU keeps of the store beside its jump cache (macos-m1 card
//! #3783): where the code is of the blocks that it took last. A miss of the
//! jump cache looks here before it looks in the table of all vCPUs. That
//! costs one line of the host's cache, where the table costs its bucket, the
//! name in the record and the place of the code in the record, each far away.
//!
//! **The name** of an entry is the physical address of the block and the key
//! of its context (`context_key`). The class is that of the vCPU: a new one
//! empties this. The vCPU translates the PC before it looks, so no change of
//! the translation (a `TLBI`, another table, another address space, other
//! rights) leaves an entry behind that is wrong. The jump cache, which is
//! named by the virtual PC, has to drop entries for each of them.
//!
//! **What drops entries.** The rest of what the jump cache is emptied for:
//! - A part of the region is dropped: the vCPU drops the entries of each part
//!   whose generation moved, at the places where it empties its jump cache
//!   (`drop_parts`). Until then the code of the part stays whole (D2).
//! - The code of a page ended, by a store of any vCPU or device: the entries of
//!   the page go when the vCPU takes that (`drop_page`).
//! - The store was emptied, or the class changed: all of them (`clear`).
//!
//! So an entry is at most as old as one of the jump cache may be, and the vCPU
//! ran a serializing instruction for its code when it took the block
//! (`Member::take`). The page of an entry is marked as one with code
//! (`Side::mark_code`): both go together.

use super::jit;
use std::alloc::Layout;
use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

/// The entries of one line of the host's cache.
const WAYS: usize = 4;
/// The lines, a power of two: 131,072 entries in 2 MiB, which is one huge
/// page. In a login of macOS they hold the block of 94 % of the misses of the
/// jump cache.
const SETS: usize = 1 << 15;
const BYTES: usize = SETS * size_of::<Set>();

/// The physical address, and the key of the context with the place of the code
/// in the region above it. A key is never zero, so an empty entry has none.
type Entry = [Cell<u64>; 2];

#[repr(align(64))]
struct Set([Entry; WAYS]);

const _: () = assert!(size_of::<Set>() == 64);

pub(super) struct Near {
    sets: NonNull<Set>,
    /// The generation of each part of the region when the entries were last
    /// compared with it.
    generations: RefCell<Vec<u64>>,
}

// SAFETY: the memory is of this table alone, and `Near` is not `Sync`.
unsafe impl Send for Near {}

impl Drop for Near {
    fn drop(&mut self) {
        // SAFETY: allocated with this layout in `new`.
        unsafe { std::alloc::dealloc(self.sets.as_ptr().cast(), Self::layout()) };
    }
}

impl Near {
    fn layout() -> Layout {
        Layout::from_size_align(BYTES, BYTES).expect("a table of 2 MiB")
    }

    pub fn new() -> Self {
        // SAFETY: the layout is not empty, and zeros are empty entries.
        let at = unsafe { std::alloc::alloc_zeroed(Self::layout()) };
        let Some(sets) = NonNull::new(at.cast::<Set>()) else {
            std::alloc::handle_alloc_error(Self::layout());
        };
        if jit::small::started() {
            // SAFETY: the bytes are of this function alone.
            unsafe { jit::small::make_huge(at, BYTES) };
        }
        Self {
            sets,
            generations: RefCell::default(),
        }
    }

    fn sets(&self) -> &[Set] {
        // SAFETY: allocated in `new` for so many, and all of it is `Cell`s.
        unsafe { std::slice::from_raw_parts(self.sets.as_ptr(), SETS) }
    }

    #[inline(always)]
    fn set(&self, phys: u64, key: u64) -> &[Entry; WAYS] {
        let mixed = (phys >> 2 ^ key.rotate_left(40)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        &self.sets()[(mixed >> (u64::BITS - SETS.trailing_zeros())) as usize].0
    }

    /// The code of the block at `phys` in the context of `key`.
    #[inline(always)]
    pub fn find(&self, jit: &jit::Jit, phys: u64, key: u64) -> Option<u64> {
        self.set(phys, key)
            .iter()
            .find(|entry| entry[0].get() == phys && entry[1].get() & 0xffff_ffff == key)
            .map(|entry| jit.region_start() + (entry[1].get() >> 32))
    }

    /// The vCPU took the block at `phys` in the context of `key`, whose code is
    /// at `code`: keep that in place of the entry of its line that came first.
    pub fn keep(&self, jit: &jit::Jit, phys: u64, key: u64, code: u64) {
        let place = code - jit.region_start();
        debug_assert!(key != 0 && key >> 32 == 0 && place >> 32 == 0);
        let set = self.set(phys, key);
        let same = |entry: &Entry| entry[0].get() == phys && entry[1].get() & 0xffff_ffff == key;
        let at = set.iter().position(same).unwrap_or(WAYS - 1);
        for way in (0..at).rev() {
            for (to, from) in set[way + 1].iter().zip(&set[way]) {
                to.set(from.get());
            }
        }
        set[0][0].set(phys);
        set[0][1].set(key | place << 32);
    }

    fn drop_where(&self, gone: impl Fn(u64, u64) -> bool) {
        for entry in self.sets().iter().flat_map(|set| &set.0) {
            let [phys, code] = entry;
            if code.get() != 0 && gone(phys.get(), code.get() >> 32) {
                phys.set(0);
                code.set(0);
            }
        }
    }

    /// Drop the entries of the parts of the region that were dropped since the
    /// last call. A run of compiled code may hold the JIT, from its thunk.
    #[cold]
    pub fn drop_parts(&self, jit: &jit::Jit) {
        let mut generations = self.generations.borrow_mut();
        let now = jit.part_generations();
        let gone: Vec<bool> = now
            .iter()
            .enumerate()
            .map(|(part, now)| generations.get(part) != Some(now))
            .collect();
        *generations = now;
        if gone.contains(&true) {
            let start = jit.region_start();
            self.drop_where(|_, place| jit.part_at(start + place).is_none_or(|part| gone[part]));
        }
    }

    /// Drop the entries of the page of 4 KiB at `address`.
    #[cold]
    pub fn drop_page(&self, address: u64) {
        self.drop_where(|phys, _| phys >> 12 == address >> 12);
    }

    #[cold]
    pub fn clear(&self) {
        self.drop_where(|_, _| true);
    }

    /// The code that the entries name, for the tests.
    #[cfg(test)]
    pub fn code(&self, jit: &jit::Jit) -> Vec<(u64, u64)> {
        let entries = self.sets().iter().flat_map(|set| &set.0);
        entries
            .filter(|entry| entry[1].get() != 0)
            .map(|entry| (entry[0].get(), jit.region_start() + (entry[1].get() >> 32)))
            .collect()
    }
}
