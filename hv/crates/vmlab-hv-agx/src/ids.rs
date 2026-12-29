//! Maps and sets by the ids of a module, which this crate numbers itself.
//!
//! The clean-up of a long function (`shorten.rs`) looks up about ten ids for
//! each instruction, and the keyed hash of the standard library took most of its
//! time, while the guest waits for the draw (G3023, card #3707). Nobody chooses
//! an id, so a table by the number ([`ById`]) or a hash without a key does. A map by a number that the guest
//! chooses, as a constant, keeps the keyed one.

use std::hash::{BuildHasherDefault, Hasher};

use crate::spirv::Id;

pub(crate) type IdMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<IdHasher>>;
pub(crate) type IdSet<K> = std::collections::HashSet<K, BuildHasherDefault<IdHasher>>;

/// What is known of each id, in the place of its number: the ids of a module
/// are all below its bound.
#[derive(Clone, Default)]
pub(crate) struct ById<V>(Vec<Option<V>>);

impl<V> ById<V> {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn get(&self, id: &Id) -> Option<&V> {
        self.0.get(*id as usize)?.as_ref()
    }

    pub fn insert(&mut self, id: Id, value: V) {
        let at = id as usize;
        if at >= self.0.len() {
            self.0.resize_with(at + 1, || None);
        }
        self.0[at] = Some(value);
    }

    pub fn contains(&self, id: &Id) -> bool {
        self.get(id).is_some()
    }
}

impl<V> FromIterator<(Id, V)> for ById<V> {
    fn from_iter<I: IntoIterator<Item = (Id, V)>>(all: I) -> Self {
        let mut of = Self::new();
        all.into_iter().for_each(|(id, value)| of.insert(id, value));
        of
    }
}

/// Each word times an odd number, which spreads neighbours over the upper bits.
#[derive(Default)]
pub(crate) struct IdHasher(u64);

impl Hasher for IdHasher {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into());
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }

    /// A map takes its place from the lower bits, and the product has the best
    /// ones at the top.
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ids that follow one another, and those with a stride, spread over the
    /// lower bits, which give the place in a map.
    #[test]
    fn neighbouring_ids_have_places_of_their_own() {
        for stride in [1, 2, 64, 4096] {
            let mut places = std::collections::HashSet::new();
            for n in 0..1024u32 {
                let mut h = IdHasher::default();
                h.write_u32(n * stride);
                places.insert(h.finish() % 1024);
            }
            // A random hash fills 63 % of the places.
            assert!(places.len() > 500, "stride {stride}: {}", places.len());
        }
    }

    #[test]
    fn a_table_by_id_has_what_was_put_last() {
        let mut of: ById<u32> = [(7, 1), (3, 2)].into_iter().collect();
        of.insert(7, 5);
        assert_eq!(
            [3, 7, 8, 900].map(|id| of.get(&id).copied()),
            [Some(2), Some(5), None, None]
        );
        assert!(of.contains(&3) && !of.contains(&0));
    }

    #[test]
    fn an_operation_and_one_with_other_operands_differ() {
        let of = |words: Vec<u32>| {
            let mut h = IdHasher::default();
            std::hash::Hash::hash(&words, &mut h);
            h.finish()
        };
        assert_eq!(of(vec![1, 2, 3]), of(vec![1, 2, 3]));
        assert_ne!(of(vec![1, 2, 3]), of(vec![1, 3, 2]));
        assert_ne!(of(vec![1, 2, 3]), of(vec![1, 2, 3, 0]));
    }
}
