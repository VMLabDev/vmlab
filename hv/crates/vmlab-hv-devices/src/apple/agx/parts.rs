//! What the pipelines of draws share (G2711, card #3652).
//!
//! The host's compiler takes 10 to 20 s for a fragment shader of 700,000 words,
//! and the guest draws with one shader after many vertex shaders and into
//! targets of many formats, each of which is a pipeline of its own. So the
//! fragment shader is compiled one time, as a part that each pipeline links
//! (`VK_EXT_graphics_pipeline_library`).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// A part, or nothing while no thread has built it.
type Slot<P> = Arc<Mutex<Option<P>>>;

/// The parts `P` by their keys `K`, the one that was used last at the end.
pub(super) struct Parts<K, P> {
    kept: Mutex<Vec<(K, Slot<P>)>>,
    most: usize,
}

/// A part that stays while this is held.
pub(super) struct Held<P>(Slot<P>);

impl<P> Clone for Held<P> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<P: Copy> Held<P> {
    /// The part.
    pub fn get(&self) -> Option<P> {
        *locked(&self.0)
    }
}

impl<K: Eq, P: Copy> Parts<K, P> {
    /// None yet, and at most `most` that no thread uses.
    pub fn new(most: usize) -> Self {
        Self {
            kept: Mutex::new(Vec::new()),
            most,
        }
    }

    /// The part of `key`, which `make` builds when it is not there. A thread
    /// that asks for one that another builds waits for it. Past the most that
    /// are kept, the one that was not used for the longest time goes to `drop`.
    pub fn of(
        &self,
        key: K,
        make: impl FnOnce() -> Result<P, String>,
        drop: impl Fn(P),
    ) -> Result<Held<P>, String> {
        let slot = {
            let mut kept = locked(&self.kept);
            let one = match kept.iter().position(|(k, _)| *k == key) {
                Some(at) => kept.remove(at),
                None => (key, Slot::default()),
            };
            let slot = one.1.clone();
            kept.push(one);
            while kept.len() > self.most {
                // Nobody else holds it, and nobody can take it now.
                let free = kept.iter().position(|(_, s)| Arc::strong_count(s) == 1);
                let Some(at) = free else { break };
                if let Some(old) = locked(&kept.remove(at).1).take() {
                    drop(old);
                }
            }
            slot
        };
        {
            let mut part = locked(&slot);
            if part.is_none() {
                *part = Some(make()?);
            }
        }
        Ok(Held(slot))
    }

    /// How many there are.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        locked(&self.kept).len()
    }

    /// Every part, which are gone from here.
    pub fn take(&self) -> Vec<P> {
        let kept = std::mem::take(&mut *locked(&self.kept));
        kept.iter()
            .filter_map(|(_, slot)| locked(slot).take())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn threads_that_need_one_part_build_it_once() {
        let parts = Parts::new(4);
        let made = AtomicU32::new(0);
        let make = || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            Ok(made.fetch_add(1, Ordering::Relaxed))
        };
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| assert_eq!(parts.of("a", make, |_| ()).unwrap().get(), Some(0)));
            }
        });
        assert_eq!(parts.take(), [0]);
    }

    #[test]
    fn a_part_that_is_refused_is_built_again() {
        let parts = Parts::new(4);
        let refused = parts.of(1, || Err("no".into()), |_: u32| ());
        assert_eq!(refused.err().as_deref(), Some("no"));
        assert_eq!(parts.of(1, || Ok(7), |_| ()).unwrap().get(), Some(7));
    }

    #[test]
    fn the_part_that_waited_longest_goes_and_one_in_use_stays() {
        let parts = Parts::new(2);
        let gone = RefCell::new(Vec::new());
        let of = |n: u32| {
            parts
                .of(n, || Ok(n), |p| gone.borrow_mut().push(p))
                .unwrap()
        };
        let first = of(1);
        of(2);
        of(3);
        assert_eq!(*gone.borrow(), [2]);
        assert_eq!(first.get(), Some(1));
        drop(first);
        of(3);
        of(4);
        assert_eq!(*gone.borrow(), [2, 1]);
        assert_eq!(parts.take(), [3, 4]);
    }
}
