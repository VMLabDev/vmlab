//! The order in which the locks of the GICv3 and its ITS are taken
//! (phase-aarch64-v8x DESIGN.md V4).
//!
//! A thread that holds more than one of these locks took them in the order
//! of [`Rank`], from the lowest to the highest:
//!
//! 1. the state of the ITS (`gicv3_its::Its`): a command, a message, a
//!    register,
//! 2. the controller (`gicv3::Gicv3`): the distributor, the redistributors,
//!    the CPU interfaces and the LPIs.
//!
//! The ITS takes the controller after its own lock, to make an LPI pending,
//! to move one or to ask a CPU to choose its candidate again. Nothing that
//! holds the controller takes the lock of the ITS: the controller calls no
//! MSI sink and reaches no bus device. The outer mutex that the bus keeps
//! around an ITS is taken before all of them, by an access of the bus or a
//! reset, and never while one of them is held.
//!
//! In a debug build each lock taken through [`Held::take`] checks this order
//! for its thread and panics on a lock taken after one of an equal or a
//! higher rank, whether or not another thread is there to deadlock with it.
//! A release build checks nothing: [`Held`] is empty there.

/// A lock of the order, from the first to be taken to the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// The state of the ITS.
    Its = 0,
    /// The GICv3 controller.
    Controller = 1,
}

#[cfg(debug_assertions)]
mod held {
    use std::cell::Cell;

    use super::Rank;

    const RANKS: usize = 2;

    thread_local! {
        /// How many locks of each rank this thread holds.
        static HELD: [Cell<u32>; RANKS] = const { [const { Cell::new(0) }; RANKS] };
    }

    pub(super) fn take(rank: Rank) {
        HELD.with(|held| {
            if let Some(after) = held[rank as usize..].iter().position(|n| n.get() > 0) {
                let holds = [Rank::Its, Rank::Controller][rank as usize + after];
                panic!("lock order: the lock of {rank:?} taken while this thread holds {holds:?}");
            }
            held[rank as usize].set(held[rank as usize].get() + 1);
        });
    }

    pub(super) fn release(rank: Rank) {
        HELD.with(|held| held[rank as usize].set(held[rank as usize].get() - 1));
    }
}

/// The record that this thread holds a lock of `Rank`, kept beside the guard
/// of that lock and dropped after it.
#[must_use]
pub struct Held {
    #[cfg(debug_assertions)]
    rank: Rank,
}

impl Held {
    /// Check the order and record the lock of `rank` as held, before it is
    /// taken: a lock taken in the wrong order panics here and not in a
    /// deadlock.
    #[cfg(debug_assertions)]
    pub fn take(rank: Rank) -> Self {
        held::take(rank);
        Self { rank }
    }

    /// Nothing is checked in a release build.
    #[cfg(not(debug_assertions))]
    pub fn take(_rank: Rank) -> Self {
        Self {}
    }
}

#[cfg(debug_assertions)]
impl Drop for Held {
    fn drop(&mut self) {
        held::release(self.rank);
    }
}

/// A lock guard of the order: the guard of the lock, then the record that
/// it is held, so that the lock is released before the record goes.
pub struct Ordered<G> {
    guard: G,
    _held: Held,
}

impl<G> Ordered<G> {
    /// Take a lock of `rank` with `lock`, after the check of the order.
    pub fn take(rank: Rank, lock: impl FnOnce() -> G) -> Self {
        let held = Held::take(rank);
        Self {
            guard: lock(),
            _held: held,
        }
    }
}

impl<G: std::ops::Deref> std::ops::Deref for Ordered<G> {
    type Target = G::Target;

    fn deref(&self) -> &G::Target {
        &self.guard
    }
}

impl<G: std::ops::DerefMut> std::ops::DerefMut for Ordered<G> {
    fn deref_mut(&mut self) -> &mut G::Target {
        &mut self.guard
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn the_its_then_the_controller_is_the_order() {
        let its = Held::take(Rank::Its);
        let controller = Held::take(Rank::Controller);
        drop(controller);
        drop(its);
        // Each again, alone, after both are released.
        drop(Held::take(Rank::Controller));
        drop(Held::take(Rank::Its));
    }

    #[test]
    #[should_panic(expected = "the lock of Its taken while this thread holds Controller")]
    fn the_its_after_the_controller_panics() {
        let _controller = Held::take(Rank::Controller);
        let _its = Held::take(Rank::Its);
    }

    #[test]
    #[should_panic(expected = "the lock of Controller taken while this thread holds Controller")]
    fn the_controller_twice_panics() {
        let _first = Held::take(Rank::Controller);
        let _second = Held::take(Rank::Controller);
    }
}
