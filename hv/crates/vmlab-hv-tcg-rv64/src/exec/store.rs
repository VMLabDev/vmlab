//! The block store of a hart, with a bound (phase 3c H4a, card C5).
//!
//! The store has two generations, as the store of the aarch64 cache has
//! (3e:H13c names the same scheme for the code region). A new block goes
//! into the young one. When the young one would pass the budget in bytes,
//! the store *turns*: the young generation becomes the old one, and the old
//! one leaves the store. A block of the old generation that the hart uses
//! goes back into the young one, a few at each insert (`MOVES`) and up to
//! half the budget between two turns. So the blocks that run stay, while
//! they fill no more than that, and those that did not run since the last
//! turn go: the store holds at most twice the budget, and a guest that
//! starts processes without end no longer grows it without end.
//!
//! A block is looked up in both generations. The first lookup of a block of
//! the old one in a window (the time between two turns, `Translated::seen`)
//! notes its key, and the inserts after it move the noted blocks. Compiled
//! code that goes from block to block makes no lookup, so the owner cuts
//! every link after a turn, a few at each insert: a block that still runs is
//! then looked up, and noted.
//!
//! No work of a turn is proportional to the store (cards #2948 and #2967).
//! The blocks of the old generation leave one at a time, at the inserts after
//! the turn. No lookup finds them from the turn on, so nothing links to them
//! or puts them into the jump cache, which the owner empties at the turn. A
//! link that was made before leads to a whole block with the right code
//! until the block leaves: the owner cuts every link to it, and then it is
//! freed. At 256 MiB, a turn that freed the generation at once stopped the
//! hart for 170 to 330 ms, and one that cut every link for up to 39 ms, and
//! every hart that waited for it.

use super::{Translated, jit::BlockKey};
use std::cell::RefCell;
use std::hash::BuildHasherDefault;
use vmlab_hv_tcg_ir::native::fasthash::SplitMap;

/// The bytes of the young generation of a hart's store when neither the
/// host nor `VMLAB_HV_JIT_STORE_MIB` names another: the store holds twice
/// as much at most. A Debian boot of card C4 left 0.66 M blocks of about
/// 1 KiB each.
pub const DEFAULT_BUDGET: usize = 256 << 20;

/// The most used blocks that one insert moves into the young generation.
const MOVES: usize = 16;

/// One generation of the store.
#[derive(Default)]
struct Generation {
    blocks: SplitMap<BlockKey, Box<Translated>, BuildHasherDefault<super::KeyHasher>>,
    /// The key of every block that was put into it, once each, for
    /// `Store::free_retired`: a map gives up its blocks one at a time only
    /// by their keys.
    keys: Vec<BlockKey>,
    /// The bytes of `blocks`.
    bytes: usize,
}

impl Generation {
    fn insert(&mut self, key: BlockKey, block: Box<Translated>) {
        self.bytes += block.bytes();
        self.blocks.insert(key, block);
    }

    fn remove(&mut self, key: &BlockKey) -> Option<Box<Translated>> {
        let block = self.blocks.remove(key)?;
        self.bytes -= block.bytes();
        Some(block)
    }
}

/// The budget of the store from `VMLAB_HV_JIT_STORE_MIB` (MiB, at least 1),
/// else `DEFAULT_BUDGET`.
pub(super) fn budget_from_environment() -> usize {
    std::env::var("VMLAB_HV_JIT_STORE_MIB")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|mib| *mib > 0)
        .map_or(DEFAULT_BUDGET, |mib| mib.saturating_mul(1 << 20))
}

/// The blocks of a hart.
pub(super) struct Store {
    young: Generation,
    old: Generation,
    /// The generation that leaves since the last turn, as far as it has not
    /// left yet. No lookup finds a block of it. When the last block left, its
    /// maps wait here, empty, for the next young generation.
    retired: Generation,
    /// The blocks of `old` that were used in this window and are not moved
    /// into `young` yet.
    used: RefCell<Vec<BlockKey>>,
    /// The bytes that went back into `young` in this window.
    moved: usize,
    /// The bytes of `young` at which the store turns.
    budget: usize,
    /// The window now: it moves at each turn.
    window: u32,
    /// The turns since the store was made.
    pub turns: u64,
}

impl Store {
    pub fn new(budget: usize) -> Self {
        Self {
            young: Generation::default(),
            old: Generation::default(),
            retired: Generation::default(),
            used: RefCell::default(),
            moved: 0,
            budget: budget.max(1),
            window: 0,
            turns: 0,
        }
    }

    /// The bytes of the young generation at which the store turns.
    pub fn budget(&self) -> usize {
        self.budget
    }

    /// Set the budget. It holds from the next block on.
    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget.max(1);
    }

    fn generations(&self) -> [&Generation; 3] {
        [&self.young, &self.old, &self.retired]
    }

    /// The blocks in the store, and those of them that leave it.
    pub fn len(&self) -> usize {
        self.generations()
            .map(|part| part.blocks.len())
            .iter()
            .sum()
    }

    /// The bytes of the blocks of `len` (`Translated::bytes`).
    pub fn bytes(&self) -> usize {
        self.generations().map(|part| part.bytes).iter().sum()
    }

    /// Note that the block of `key`, in the old generation, is used.
    fn note(used: &mut Vec<BlockKey>, window: u32, key: &BlockKey, block: &Translated) {
        if block.seen.replace(window) != window {
            used.push(*key);
        }
    }

    /// The block of `key`, marked as used in this window.
    pub fn get(&self, key: &BlockKey) -> Option<&Translated> {
        if let Some(block) = self.young.blocks.get(key) {
            return Some(block);
        }
        let block = self.old.blocks.get(key)?;
        Self::note(&mut self.used.borrow_mut(), self.window, key, block);
        Some(block)
    }

    /// The block of `key`, marked as used in this window.
    pub fn get_mut(&mut self, key: &BlockKey) -> Option<&mut Translated> {
        if let Some(block) = self.young.blocks.get_mut(key) {
            return Some(block);
        }
        let block = self.old.blocks.get_mut(key)?;
        Self::note(self.used.get_mut(), self.window, key, block);
        Some(block)
    }

    /// The blocks that a lookup finds.
    pub fn found(&self) -> impl Iterator<Item = &Translated> {
        [&self.young, &self.old]
            .into_iter()
            .flat_map(|part| part.blocks.values())
            .map(|block| &**block)
    }

    /// Every block of `len`.
    pub fn values(&self) -> impl Iterator<Item = &Translated> {
        self.generations()
            .into_iter()
            .flat_map(|part| part.blocks.values())
            .map(|block| &**block)
    }

    /// Drop every block.
    pub fn clear(&mut self) {
        self.young = Generation::default();
        self.old = Generation::default();
        self.retired = Generation::default();
        self.used.get_mut().clear();
        self.moved = 0;
    }

    /// Put `block` in the store under `key`. The block is in the young
    /// generation, at a place that the next insert may move but its `Box`
    /// keeps. When the store turned, the owner empties the jump cache before
    /// code runs, and cuts the links of now a few at a time. `freed` sees
    /// each block that leaves before it is freed, and cuts every link to it.
    pub fn insert(
        &mut self,
        key: BlockKey,
        block: Box<Translated>,
        mut freed: impl FnMut(&Translated),
    ) -> Inserted {
        let bytes = block.bytes();
        let mut replaced = self.young.remove(&key);
        // Then its key is in the list of the young generation already.
        let listed = replaced.is_some();
        if !listed {
            replaced = self.old.remove(&key);
        }
        let turned = self.young.bytes + bytes > self.budget && !self.young.blocks.is_empty();
        if turned {
            self.turn(&mut freed);
        }
        if turned || !listed {
            self.young.keys.push(key);
        }
        block.seen.set(self.window);
        self.young.insert(key, block);
        if !turned {
            let moved = self.move_used(MOVES);
            self.free_retired(2 * (bytes + moved), freed);
        }
        Inserted { replaced, turned }
    }

    /// Turn the generations: the young one becomes the old one, and the old
    /// one is retired. Of the blocks of it that were used in the window that
    /// ends and that no insert moved yet, a few go into the new young one, as
    /// at every insert. The others leave, and are translated again when they
    /// run again.
    fn turn(&mut self, freed: impl FnMut(&Translated)) {
        // Nothing is left of the generation before, but when the budget
        // was made smaller.
        self.free_retired(usize::MAX, freed);
        self.window = self.window.wrapping_add(1);
        self.turns += 1;
        self.moved = 0;
        // The noted blocks are in the old generation, so they move before
        // it retires.
        let empty = std::mem::take(&mut self.retired);
        let ended = std::mem::replace(&mut self.young, empty);
        self.move_used(MOVES);
        self.used.get_mut().clear();
        self.retired = std::mem::replace(&mut self.old, ended);
    }

    /// Move at most `most` of the noted blocks from the old generation into
    /// the young one, while the blocks moved in this window fill at most
    /// half the budget and the young generation has room. The bytes that
    /// moved.
    fn move_used(&mut self, most: usize) -> usize {
        let before = self.moved;
        let used = self.used.get_mut();
        for _ in 0..most {
            let Some(key) = used.last() else {
                break;
            };
            if let Some(block) = self.old.blocks.get(key) {
                let bytes = block.bytes();
                if self.moved + bytes > self.budget / 2 || self.young.bytes + bytes > self.budget {
                    break;
                }
                self.moved += bytes;
                let block = self.old.remove(key).expect("the block that was found");
                self.young.keys.push(*key);
                self.young.insert(*key, block);
            }
            used.pop();
        }
        self.moved - before
    }

    /// Free blocks of the retired generation until `bytes` are free. The
    /// caller frees twice the bytes that the young generation took, so the
    /// retired one is gone when the young one is half full, before the next
    /// one retires, and the three hold twice the budget at most.
    fn free_retired(&mut self, bytes: usize, mut freed: impl FnMut(&Translated)) {
        let mut done = 0;
        while done < bytes {
            let Some(key) = self.retired.keys.pop() else {
                return;
            };
            // A key whose block went on into the young generation counts as
            // the smallest block, so that many of them are no long walk.
            done += std::mem::size_of::<Translated>();
            if let Some(block) = self.retired.remove(&key) {
                done += block.bytes() - std::mem::size_of::<Translated>();
                freed(&block);
            }
        }
    }
}

/// What an insert into the store did.
pub(super) struct Inserted {
    /// The block that was there under the same key.
    pub replaced: Option<Box<Translated>>,
    /// The store turned.
    pub turned: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(start: u64) -> Box<Translated> {
        let mut block = Translated {
            frame: vec![0; 32],
            ops: Vec::new(),
            generics: Vec::new(),
            calls: Vec::new(),
            inputs: Vec::new(),
            exits: Vec::new(),
            writes: Vec::new(),
            last: 0,
            start,
            len: 4,
            stamp: None,
            first: 0,
            keep: true,
            fence: false,
            watched: false,
            compiled: None,
            checked: Default::default(),
            atomic: false,
            runs: Default::default(),
            seen: Default::default(),
            bytes: 0,
        };
        block.bytes = block.measure();
        Box::new(block)
    }

    fn key(n: usize) -> BlockKey {
        (n as u64 * 4, 0, 0)
    }

    /// Card #2948: a hart that freed a whole generation at the turn of its
    /// store stopped for 170 to 330 ms.
    #[test]
    fn a_dropped_generation_is_freed_a_few_blocks_at_a_time() {
        const BLOCKS: usize = 1000;
        const HOT: usize = 100;
        let mut store = Store::new(BLOCKS * block(0).bytes());
        let (mut inserted, mut freed) = (0, 0);
        for n in 0..BLOCKS * 8 {
            // The hot blocks are used in every window, all in one go.
            if n > HOT && store.young.blocks.len() == BLOCKS / 4 {
                for hot in 0..HOT {
                    assert!(store.get(&key(hot)).is_some(), "hot block {hot} at {n}");
                }
            }
            let before = (freed, store.retired.blocks.len());
            let turned = store.insert(key(n), block(n as u64), |_| freed += 1).turned;
            inserted += 1;
            if turned {
                // The generation before is gone, and this one is whole.
                assert_eq!(before.1, 0, "block {n}");
                assert_eq!(freed, before.0, "block {n}");
            } else {
                assert!(freed - before.0 <= 2 * (1 + MOVES), "block {n}");
            }
            // Every block is in the store or was freed, once.
            assert_eq!(store.len(), inserted - freed, "block {n}");
            assert_eq!(store.values().count(), store.len());
            // Twice the budget, and the block that turned it.
            assert!(
                store.bytes() <= 2 * store.budget() + block(0).bytes(),
                "block {n}"
            );
        }
        assert!(store.turns >= 7, "{} turns", store.turns);
        assert!(freed > 5 * BLOCKS, "{freed} blocks freed");
        assert!(store.get(&key(HOT)).is_none(), "a cold block came back");
    }

    /// A guest that uses all of the old generation keeps half a budget of
    /// it, and what one insert moves, also the one that turns the store: a
    /// turn that moved all that was left stopped the hart for 33 ms.
    #[test]
    fn a_turn_moves_a_few_of_the_used_blocks() {
        const BLOCKS: usize = 1000;
        let mut store = Store::new(BLOCKS * block(0).bytes());
        for n in 0..=BLOCKS {
            store.insert(key(n), block(n as u64), |_| {});
        }
        assert_eq!(store.turns, 1);
        for n in 0..BLOCKS {
            assert!(store.get(&key(n)).is_some(), "block {n}");
        }
        let mut next = BLOCKS + 1;
        while store.turns < 2 {
            let before = store.young.blocks.len();
            let turned = store.insert(key(next), block(next as u64), |_| {}).turned;
            let taken = store.young.blocks.len() - if turned { 0 } else { before };
            assert!(taken <= MOVES + 1, "block {next}: {taken} blocks");
            assert!(store.bytes() <= 2 * store.budget() + block(0).bytes());
            next += 1;
        }
        let kept = (0..BLOCKS).filter(|n| store.get(&key(*n)).is_some());
        assert_eq!(kept.count(), BLOCKS / 2 + MOVES);
    }

    /// A block that is translated again and again leaves nothing behind.
    #[test]
    fn a_block_that_is_replaced_keeps_one_key() {
        let mut store = Store::new(1 << 20);
        for _ in 0..1000 {
            store.insert(key(1), block(4), |_| panic!("a block was freed"));
        }
        assert_eq!((store.len(), store.young.keys.len()), (1, 1));
        assert_eq!(store.bytes(), block(4).bytes());
    }
}
