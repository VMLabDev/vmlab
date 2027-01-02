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
//!
//! **The layout** (macos-m1 card #3866). An entry has eight bytes, so that one
//! line of the host's cache holds eight of them and a lookup reads one line,
//! cold most of the time. The physical address and the number of the key
//! (`keys`) are mixed by a step that can be undone (`mix`). Some bits of the
//! result say which line, and the entry holds all the others: two blocks never
//! have the same entry, and a drop finds the address again.

use super::jit;
use std::cell::{Cell, RefCell};

/// The entries of one line of the host's cache.
const WAYS: usize = 8;
/// The lines, a power of two: 524,288 entries in 4 MiB, which are two huge
/// pages. In a login of macOS they hold the block of 94 % of the misses of the
/// jump cache, where 131,072 hold that of 80 % (the replay of a trace, card
/// #3866).
const SET_BITS: u32 = 16;
const SETS: usize = 1 << SET_BITS;

/// The place of the code in the region in units of `CODE_UNIT` bytes, in the low
/// `PLACE_BITS`, and the name above. No code is at the place 0, so an empty
/// entry is 0.
const PLACE_BITS: u32 = 27;
const CODE_UNIT: u64 = 16;
/// The physical addresses that have an entry, and the numbers of a key. The
/// number 0 is none.
const PHYS_BITS: u32 = 48;
const KEY_BITS: u32 = 5;
const KEYS: usize = (1 << KEY_BITS) - 1;
/// The bits that `mix` mixes: the address of an instruction and the number.
const NAME_BITS: u32 = PHYS_BITS - 2 + KEY_BITS;
const NAMES: u64 = (1 << NAME_BITS) - 1;
/// The bits of a name that the entry holds: the others say which line.
const TAG_BITS: u32 = NAME_BITS - SET_BITS;
const _: () = assert!(TAG_BITS + PLACE_BITS <= u64::BITS);

/// An odd number, and the one that undoes the product with it (`unmix`).
const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15;
const UNDO: u64 = {
    // Each step doubles the low bits that are right; three are from the start.
    let (mut undo, mut step) = (FACTOR, 0);
    while step < 5 {
        undo = undo.wrapping_mul(2u64.wrapping_sub(FACTOR.wrapping_mul(undo)));
        step += 1;
    }
    undo
};
const _: () = assert!(FACTOR.wrapping_mul(UNDO) == 1);

/// The line of the block at `phys` in the context with the number `number`, and
/// the name in its entry.
#[inline(always)]
fn mix(phys: u64, number: u64) -> (usize, u64) {
    let mixed = (phys >> 2 << KEY_BITS | number).wrapping_mul(FACTOR) & NAMES;
    ((mixed >> TAG_BITS) as usize, mixed & ((1 << TAG_BITS) - 1))
}

/// The physical address that `mix` made the line `set` and the name `tag` of.
fn unmix(set: usize, tag: u64) -> u64 {
    let name = ((set as u64) << TAG_BITS | tag).wrapping_mul(UNDO) & NAMES;
    name >> KEY_BITS << 2
}

/// The entries of one line, the one that was kept last first.
#[repr(align(64))]
struct Set([Cell<u64>; WAYS]);

const _: () = assert!(size_of::<Set>() == 64);

pub(super) struct Near {
    sets: jit::small::Table<Set>,
    /// The keys of the contexts that the entries are of: the number of each is
    /// its place and one. 0 is none.
    keys: [Cell<u64>; KEYS],
    /// The generation of each part of the region when the entries were last
    /// compared with it.
    generations: RefCell<Vec<u64>>,
}

impl Near {
    pub fn new() -> Self {
        Self {
            sets: jit::small::Table::new(SETS, || Set([const { Cell::new(0) }; WAYS])),
            keys: [const { Cell::new(0) }; KEYS],
            generations: RefCell::default(),
        }
    }

    #[inline(always)]
    fn number(&self, key: u64) -> Option<u64> {
        let at = self.keys.iter().position(|of| of.get() == key)?;
        Some(at as u64 + 1)
    }

    /// The code of the block at `phys` in the context of `key`.
    #[inline(always)]
    pub fn find(&self, jit: &jit::Jit, phys: u64, key: u64) -> Option<u64> {
        if phys >> PHYS_BITS != 0 {
            return None;
        }
        let (set, tag) = mix(phys, self.number(key)?);
        self.sets[set]
            .0
            .iter()
            .map(Cell::get)
            .find(|entry| *entry != 0 && entry >> PLACE_BITS == tag)
            .map(|entry| jit.region_start() + Self::place(entry))
    }

    /// The place of the code of `entry` in the region.
    #[inline(always)]
    fn place(entry: u64) -> u64 {
        (entry & ((1 << PLACE_BITS) - 1)) * CODE_UNIT
    }

    /// The vCPU took the block at `phys` in the context of `key`, whose code is
    /// at `code`: keep that in place of the entry of its line that came first.
    pub fn keep(&self, jit: &jit::Jit, phys: u64, key: u64, code: u64) {
        let place = code - jit.region_start();
        debug_assert!(key != 0);
        let fits =
            place != 0 && place.is_multiple_of(CODE_UNIT) && (place / CODE_UNIT) >> PLACE_BITS == 0;
        debug_assert!(fits, "the code of a block at {place:#x}");
        if !fits || phys >> PHYS_BITS != 0 {
            return;
        }
        let number = self.number(key).unwrap_or_else(|| {
            let free = self.keys.iter().position(|of| of.get() == 0);
            // More contexts than numbers: all start again.
            let at = free.unwrap_or_else(|| {
                self.clear();
                0
            });
            self.keys[at].set(key);
            at as u64 + 1
        });
        let (set, tag) = mix(phys, number);
        let set = &self.sets[set].0;
        let same = |entry: &Cell<u64>| entry.get() != 0 && entry.get() >> PLACE_BITS == tag;
        let at = set.iter().position(same).unwrap_or(WAYS - 1);
        for way in (0..at).rev() {
            set[way + 1].set(set[way].get());
        }
        set[0].set((tag << PLACE_BITS) | (place / CODE_UNIT));
    }

    /// Drop the entries that `gone` names by the physical address and the place
    /// of the code.
    fn drop_where(&self, gone: impl Fn(u64, u64) -> bool) {
        for (at, set) in self.sets.iter().enumerate() {
            for entry in &set.0 {
                let value = entry.get();
                if value != 0 && gone(unmix(at, value >> PLACE_BITS), Self::place(value)) {
                    entry.set(0);
                }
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
        for entry in self.sets.iter().flat_map(|set| &set.0) {
            entry.set(0);
        }
        for key in &self.keys {
            key.set(0);
        }
    }

    /// The code that the entries name, for the tests.
    #[cfg(test)]
    pub fn code(&self, jit: &jit::Jit) -> Vec<(u64, u64)> {
        let sets = self.sets.iter().enumerate();
        sets.flat_map(|(at, set)| set.0.iter().map(move |entry| (at, entry.get())))
            .filter(|(_, entry)| *entry != 0)
            .map(|(at, entry)| {
                let phys = unmix(at, entry >> PLACE_BITS);
                (phys, jit.region_start() + Self::place(entry))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every address and every number has its own line and name, and they give
    /// the address back.
    #[test]
    fn a_name_is_of_one_block_and_gives_its_address_back() {
        let mut names = HashMap::new();
        let pages = [
            0u64,
            0x4000_0000,
            0x8_0000_0000,
            0xb_ffff_f000,
            (1 << PHYS_BITS) - 0x1000,
        ];
        for phys in pages
            .iter()
            .flat_map(|page| (*page..page + 0x1000).step_by(4))
        {
            for number in [1, 2, 17, KEYS as u64] {
                let name = mix(phys, number);
                assert!(name.0 < SETS && name.1 >> TAG_BITS == 0);
                assert_eq!(unmix(name.0, name.1), phys);
                assert_eq!(names.insert(name, (phys, number)), None);
            }
        }
    }

    /// Random blocks, drops of pages and new contexts against a map: an entry is
    /// the one that was kept last for its name, or there is none.
    #[test]
    fn the_table_answers_for_what_it_was_given_and_for_nothing_else() {
        let jit = jit::Jit::with_capacity(1 << 20).expect("a code region");
        let near = Near::new();
        let mut seed = 0x3866u64;
        let mut below = |limit: u64| {
            seed = seed
                .wrapping_mul(0x5851_f42d_4c95_7f2d)
                .wrapping_add(0x1405_7b7e_f767_814f);
            (seed >> 33) % limit
        };
        let mut given: HashMap<(u64, u64), u64> = HashMap::new();
        let (mut found, mut dropped) = (0, 0);
        for round in 0..200_000u64 {
            // Now and then more contexts than there are numbers.
            let contexts = if round % 50_000 > 49_000 { 40 } else { 6 };
            let phys = 0x8_0000_0000 + (below(64) << 12) + below(1 << 7) * 4;
            let key = 1 << 15 | below(contexts) << 8;
            let name = (phys, key);
            match near.find(&jit, phys, key) {
                Some(code) => {
                    assert_eq!(Some(&code), given.get(&name), "round {round}");
                    found += 1;
                }
                None if near.number(key).is_none() => given.retain(|of, _| of.1 != key),
                None => assert!(!given.contains_key(&name), "round {round}: it is gone"),
            }
            if below(2) == 0 {
                let code = jit.region_start() + CODE_UNIT * (1 + below((1 << PLACE_BITS) - 1));
                if near.number(key).is_none() && near.keys.iter().all(|of| of.get() != 0) {
                    given.clear();
                }
                near.keep(&jit, phys, key, code);
                given.insert(name, code);
            }
            // One entry for each name, also when a name was kept many times.
            if round % 10_000 == 0 {
                assert_eq!(near.code(&jit).len(), given.len(), "round {round}");
            }
            if below(5000) == 0 {
                let page = 0x8_0000_0000 + (below(64) << 12);
                near.drop_page(page + below(0x1000));
                let before = given.len();
                given.retain(|of, _| of.0 >> 12 != page >> 12);
                dropped += before - given.len();
            }
        }
        assert!(found > 10_000 && dropped > 1000, "{found} {dropped}");
        // An address that no name holds has no entry.
        near.keep(
            &jit,
            1 << PHYS_BITS,
            1 << 15,
            jit.region_start() + CODE_UNIT,
        );
        assert_eq!(near.find(&jit, 1 << PHYS_BITS, 1 << 15), None);
        near.clear();
        assert!(near.code(&jit).is_empty());
    }
}
