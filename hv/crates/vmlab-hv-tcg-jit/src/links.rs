//! The linked jumps of a region (DESIGN.md H5), by the part of the region
//! that they lead into, so that dropping a part, dropping one block and
//! cutting every link each take the work of the links that they cut.
//!
//! A `LinkSet` is a log of the jumps that were linked, with an index by
//! target. The log is not told when a jump goes another way: the owner
//! cuts a jump only when its code is still in the region and still leads to
//! the target of the entry. So an entry can be of no link any more, but
//! every link has its entry.

use vmlab_hv_tcg_ir::native::fasthash::FastMap;

/// No entry.
const NONE: u32 = u32::MAX;

/// A jump of a block that `Jit::link` pointed at the code of another block:
/// the address of its `jmp rel32`, that of the stub it starts at, and the
/// generation of the region that its code belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    /// The code that it leads to. 0: the entry is free.
    pub target: u64,
    pub jump: u64,
    pub stub: u64,
    pub generation: u64,
    /// The entry before it with the same target, or the next free one.
    next: u32,
}

impl Link {
    pub fn new(target: u64, jump: u64, stub: u64, generation: u64) -> Self {
        Self {
            target,
            jump,
            stub,
            generation,
            next: NONE,
        }
    }
}

/// The links into one part of the region.
#[derive(Debug)]
pub struct LinkSet {
    log: Vec<Link>,
    /// The last entry of each target.
    heads: FastMap<u64, u32>,
    /// The first of the free entries of `log`.
    free: u32,
    /// The entries at the front of `log` that `take_some` took.
    taken: usize,
}

impl Default for LinkSet {
    fn default() -> Self {
        Self {
            log: Vec::new(),
            heads: FastMap::default(),
            free: NONE,
            taken: 0,
        }
    }
}

impl LinkSet {
    pub fn is_empty(&self) -> bool {
        self.log.is_empty()
    }

    /// The entries that are left, in the order of the log.
    pub fn entries(&self) -> impl Iterator<Item = &Link> {
        self.log[self.taken..]
            .iter()
            .filter(|link| link.target != 0)
    }

    pub fn push(&mut self, mut link: Link) {
        debug_assert!(link.target != 0 && self.taken == 0);
        let reused = self.log.get(self.free as usize).map(|free| free.next);
        let at = match reused {
            Some(_) => self.free,
            None => u32::try_from(self.log.len()).expect("fewer links than bytes of a part"),
        };
        link.next = self.heads.insert(link.target, at).unwrap_or(NONE);
        match reused {
            Some(next) => {
                self.log[at as usize] = link;
                self.free = next;
            }
            None => self.log.push(link),
        }
    }

    /// Take every entry of `target` out, `cut` seeing each.
    pub fn take(&mut self, target: u64, mut cut: impl FnMut(&Link)) {
        let mut at = self.heads.remove(&target).unwrap_or(NONE);
        while let Some(link) = self.log.get_mut(at as usize) {
            cut(link);
            let next = link.next;
            link.target = 0;
            link.next = self.free;
            self.free = at;
            at = next;
        }
    }

    /// Let `cut` see at most `most` entries more, in the order of the log,
    /// and clear the set after the last one. The entries looked at. No entry
    /// is pushed between the first call and the clear.
    pub fn take_some(&mut self, most: usize, cut: impl FnMut(&Link)) -> usize {
        let end = self.log.len().min(self.taken.saturating_add(most));
        let looked = end - self.taken;
        self.log[self.taken..end]
            .iter()
            .filter(|link| link.target != 0)
            .for_each(cut);
        self.taken = end;
        if end == self.log.len() {
            self.clear();
        }
        looked
    }

    /// Take every entry out and keep the memory (card #1282): `cut` sees
    /// each.
    pub fn take_all(&mut self, cut: impl FnMut(&Link)) {
        self.entries().for_each(cut);
        self.clear();
    }

    /// Forget every entry and keep the memory.
    pub fn clear(&mut self) {
        // Emptying the index writes all of it, so few targets go one by one.
        if self.log.len() < self.heads.capacity() / 16 {
            for link in &self.log {
                self.heads.remove(&link.target);
            }
        }
        self.heads.clear();
        self.log.clear();
        self.free = NONE;
        self.taken = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(target: u64, jump: u64) -> Link {
        Link::new(target, jump, jump + 5, 1)
    }

    fn jumps(set: &LinkSet) -> Vec<u64> {
        set.entries().map(|link| link.jump).collect()
    }

    #[test]
    fn a_target_gives_its_own_links_and_their_entries_are_used_again() {
        let mut set = LinkSet::default();
        for (target, jump) in [(1, 10), (2, 20), (1, 11), (3, 30), (1, 12)] {
            set.push(link(target, jump));
        }
        let mut seen = Vec::new();
        set.take(1, |link| seen.push(link.jump));
        assert_eq!(seen, [12, 11, 10]);
        set.take(1, |_| panic!("the links are gone"));
        assert_eq!(jumps(&set), [20, 30]);
        // Three places are free: the log does not grow, and an entry that
        // took an old place is in the list of its target.
        for jump in 21..24 {
            set.push(link(2, jump));
        }
        assert_eq!(set.log.len(), 5);
        seen.clear();
        set.take(2, |link| seen.push(link.jump));
        assert_eq!(seen, [23, 22, 21, 20]);
        assert_eq!(jumps(&set), [30]);
    }

    #[test]
    fn taking_some_sees_each_entry_once_and_leaves_an_empty_set() {
        let mut set = LinkSet::default();
        for n in 0..100u64 {
            set.push(link(1 + n % 7, n));
        }
        let mut seen = Vec::new();
        assert_eq!(set.take_some(30, |link| seen.push(link.jump)), 30);
        // A target that goes meanwhile takes its links with it.
        let mut gone = Vec::new();
        set.take(3, |link| gone.push(link.jump));
        assert_eq!(gone.len(), 14);
        while !set.is_empty() {
            assert!(set.take_some(30, |link| seen.push(link.jump)) <= 30);
        }
        gone.retain(|jump| *jump >= 30);
        assert!(gone.iter().all(|jump| !seen.contains(jump)));
        assert_eq!(seen.len() + gone.len(), 100);
        // The set is as a new one.
        set.push(link(3, 7));
        seen.clear();
        set.take_all(|link| seen.push(link.jump));
        assert_eq!(seen, [7]);
        assert!(set.is_empty() && set.heads.is_empty());
    }
}
