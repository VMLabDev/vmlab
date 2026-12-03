//! The block store of a hart, with a bound (phase 3c H4a, card C5).
//!
//! The store has two generations, as the store of the aarch64 cache has
//! (3e:H13c names the same scheme for the code region). A new block goes
//! into the young one. When the young one would pass the budget in bytes,
//! the store *turns*: the young generation becomes the old one, and the old
//! one leaves the store, but for the blocks of it that the hart used since
//! the last turn, which go back into the young one (up to half the
//! budget). So the blocks that run stay, and those that did not run since
//! the last turn go: the store holds at most twice the budget, and a guest
//! that starts processes without end no longer grows it without end.
//!
//! A block is looked up in both generations, and every lookup marks it
//! with the window (the time between two turns) that it was used in
//! (`Translated::seen`). A turn returns the blocks that left, for the
//! owner to count and to unlink before they are dropped: compiled code may
//! link to them, and the jump cache may hold them.

use super::{Translated, jit::BlockKey};
use std::collections::HashMap;
use std::hash::BuildHasherDefault;

/// The bytes of the young generation of a hart's store when neither the
/// host nor `VMLAB_HV_JIT_STORE_MIB` names another: the store holds twice
/// as much at most. A Debian boot of card C4 left 0.66 M blocks of about
/// 1 KiB each.
pub const DEFAULT_BUDGET: usize = 256 << 20;

/// One generation of the store.
type Generation = HashMap<BlockKey, Box<Translated>, BuildHasherDefault<super::KeyHasher>>;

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
    /// The bytes of the blocks in `young` and in `old`.
    young_bytes: usize,
    old_bytes: usize,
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
            young_bytes: 0,
            old_bytes: 0,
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

    /// The blocks in the store.
    pub fn len(&self) -> usize {
        self.young.len() + self.old.len()
    }

    /// The bytes of the blocks in the store (`Translated::bytes`).
    pub fn bytes(&self) -> usize {
        self.young_bytes + self.old_bytes
    }

    /// The block of `key`, marked as used in this window.
    pub fn get(&self, key: &BlockKey) -> Option<&Translated> {
        let block = self.young.get(key).or_else(|| self.old.get(key))?;
        block.seen.set(self.window);
        Some(block)
    }

    /// The block of `key`, marked as used in this window.
    pub fn get_mut(&mut self, key: &BlockKey) -> Option<&mut Translated> {
        let window = self.window;
        let block = match self.young.get_mut(key) {
            Some(block) => block,
            None => self.old.get_mut(key)?,
        };
        block.seen.set(window);
        Some(block)
    }

    /// Every block in the store.
    pub fn values(&self) -> impl Iterator<Item = &Translated> {
        self.young
            .values()
            .chain(self.old.values())
            .map(|block| &**block)
    }

    /// Drop every block.
    pub fn clear(&mut self) {
        self.young.clear();
        self.old.clear();
        self.young_bytes = 0;
        self.old_bytes = 0;
    }

    /// Put `block` in the store under `key`. `replaced`: the block that was
    /// there under the same key. `left`: the blocks that a turn took out of
    /// the store, when the block made it turn. The block is in the young
    /// generation, at a place that the next insert may move but its `Box`
    /// keeps.
    pub fn insert(&mut self, key: BlockKey, block: Box<Translated>) -> Inserted {
        let mut inserted = Inserted::default();
        if let Some(old) = self.remove(&key) {
            inserted.replaced = Some(old);
        }
        let bytes = block.bytes();
        if self.young_bytes + bytes > self.budget && !self.young.is_empty() {
            inserted.left = self.turn();
        }
        block.seen.set(self.window);
        self.young_bytes += bytes;
        self.young.insert(key, block);
        inserted
    }

    fn remove(&mut self, key: &BlockKey) -> Option<Box<Translated>> {
        if let Some(block) = self.young.remove(key) {
            self.young_bytes -= block.bytes();
            return Some(block);
        }
        let block = self.old.remove(key)?;
        self.old_bytes -= block.bytes();
        Some(block)
    }

    /// Turn the generations: the young one becomes the old one, and the
    /// blocks of the old one leave the store, but those used in the window
    /// that ends, which go into the new young one while they fill at most
    /// half the budget.
    fn turn(&mut self) -> Vec<Box<Translated>> {
        let ended = self.window;
        self.window = self.window.wrapping_add(1);
        self.turns += 1;
        let leaving = std::mem::replace(&mut self.old, std::mem::take(&mut self.young));
        self.old_bytes = std::mem::replace(&mut self.young_bytes, 0);
        let keep = self.budget / 2;
        let mut left = Vec::with_capacity(leaving.len());
        for (key, block) in leaving {
            let bytes = block.bytes();
            if block.seen.get() == ended && self.young_bytes + bytes <= keep {
                self.young_bytes += bytes;
                self.young.insert(key, block);
            } else {
                left.push(block);
            }
        }
        left
    }
}

/// What an insert into the store took out of it.
#[derive(Default)]
pub(super) struct Inserted {
    pub replaced: Option<Box<Translated>>,
    pub left: Vec<Box<Translated>>,
}
