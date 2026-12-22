//! A hasher for the tables of a translation: the interned scalars of a
//! graph and the pools of its passes. Their keys are small integers and
//! operations made of them, which nobody outside the emulator chooses, so
//! the hash needs no protection against chosen collisions. SipHash, the
//! default of the standard library, was a sixth of the time of a
//! translation on a guest boot (card C13).
//!
//! The mixing is the multiply-and-rotate of the Firefox hash, written here
//! from its description: each word is added in, rotated, and multiplied by
//! an odd constant.

use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher};

/// A `HashMap` with [`FastHasher`].
pub type FastMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// A `HashSet` with [`FastHasher`].
pub type FastSet<K> = std::collections::HashSet<K, BuildHasherDefault<FastHasher>>;

/// The maps of a `SplitMap`, a power of two.
const SPLITS: usize = 64;

/// A key of a `SplitMap`: it begins with the address of code.
pub trait CodeKey: Eq + Hash {
    fn address(&self) -> u64;
}

impl<A: Eq + Hash> CodeKey for (u64, A) {
    #[inline(always)]
    fn address(&self) -> u64 {
        self.0
    }
}

impl<A: Eq + Hash, B: Eq + Hash> CodeKey for (u64, A, B) {
    #[inline(always)]
    fn address(&self) -> u64 {
        self.0
    }
}

/// A map for the many blocks of a CPU, cut into `SPLITS` maps by the address
/// of the key. A `HashMap` that is full moves every entry at one insert, which
/// stopped a vCPU for 2 to 7 ms at half a million blocks (card #2967); here
/// that insert moves the entries of one of the maps.
#[derive(Clone, Debug)]
pub struct SplitMap<K, V, S = BuildHasherDefault<FastHasher>> {
    maps: Box<[std::collections::HashMap<K, V, S>]>,
    len: usize,
}

impl<K, V, S: Default> Default for SplitMap<K, V, S> {
    fn default() -> Self {
        Self {
            maps: (0..SPLITS)
                .map(|_| std::collections::HashMap::default())
                .collect(),
            len: 0,
        }
    }
}

impl<K: CodeKey, V, S: BuildHasher + Default> SplitMap<K, V, S> {
    /// The map of `key`. It is no second hash: a miss of the jump cache looks
    /// blocks up here.
    #[inline(always)]
    fn split(&self, key: &K) -> usize {
        let address = key.address();
        ((address >> 2) ^ (address >> 8) ^ (address >> 14)) as usize & (SPLITS - 1)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn get(&self, key: &K) -> Option<&V> {
        self.maps[self.split(key)].get(key)
    }

    #[inline]
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.maps[self.split(key)].get_mut(key)
    }

    /// Put `value` in under `key`. The value that was there.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let before = self.maps[self.split(&key)].insert(key, value);
        self.len += usize::from(before.is_none());
        before
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let value = self.maps[self.split(key)].remove(key);
        self.len -= usize::from(value.is_some());
        value
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.maps.iter().flat_map(|map| map.values())
    }
}

impl<K, V, S> IntoIterator for SplitMap<K, V, S> {
    type Item = (K, V);
    type IntoIter = SplitIter<K, V, S>;

    fn into_iter(self) -> SplitIter<K, V, S> {
        SplitIter {
            left: self.len,
            now: None,
            maps: self.maps.into_vec().into_iter(),
        }
    }
}

/// The entries of a `SplitMap`, which frees each of its maps when their
/// entries are taken.
#[derive(Debug)]
pub struct SplitIter<K, V, S = BuildHasherDefault<FastHasher>> {
    maps: std::vec::IntoIter<std::collections::HashMap<K, V, S>>,
    now: Option<std::collections::hash_map::IntoIter<K, V>>,
    left: usize,
}

impl<K, V, S> Iterator for SplitIter<K, V, S> {
    type Item = (K, V);

    fn next(&mut self) -> Option<(K, V)> {
        loop {
            if let Some(entry) = self.now.as_mut().and_then(Iterator::next) {
                self.left -= 1;
                return Some(entry);
            }
            self.now = Some(self.maps.next()?.into_iter());
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl<K, V, S> ExactSizeIterator for SplitIter<K, V, S> {}

/// The multiplier: an odd constant with its bits spread, the fractional part
/// of the golden ratio.
const SEED: u64 = 0x9e37_79b9_7f4a_7c15;

#[derive(Clone, Copy, Debug, Default)]
pub struct FastHasher {
    hash: u64,
}

impl FastHasher {
    #[inline(always)]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word) ^ (rest.len() as u64) << 59);
        }
    }

    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u16(&mut self, value: u16) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }

    #[inline]
    fn write_u128(&mut self, value: u128) {
        self.add(value as u64);
        self.add((value >> 64) as u64);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.add(value as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        // The low bits pick the bucket: fold the high bits, which the
        // multiplication fills best, into them.
        self.hash ^ (self.hash >> 32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Card #2967: the insert that made the map of a store grow moved every
    /// block of it.
    #[test]
    fn a_split_map_holds_what_a_map_holds_and_grows_a_part_at_a_time() {
        const KEYS: u64 = 100_000;
        let mut split: SplitMap<(u64, u32), u64> = SplitMap::default();
        let mut whole: FastMap<(u64, u32), u64> = FastMap::default();
        for n in 0..KEYS {
            let key = (n * 20 % (KEYS * 16), (n % 3) as u32);
            assert_eq!(split.insert(key, n), whole.insert(key, n));
            if n % 5 == 0 {
                let gone = (n * 4, 0);
                assert_eq!(split.remove(&gone), whole.remove(&gone));
            }
        }
        assert_eq!(split.len(), whole.len());
        assert!(!split.is_empty());
        for (key, value) in &whole {
            assert_eq!(split.get(key), Some(value));
            assert_eq!(split.get_mut(key), Some(&mut value.clone()));
        }
        let sum = |values: &mut dyn Iterator<Item = &u64>| values.sum::<u64>();
        assert_eq!(sum(&mut split.values()), sum(&mut whole.values()));
        // One map that grows moves a few times its share of the entries.
        let most = split.maps.iter().map(|map| map.len()).max();
        assert!(most.is_some_and(|most| most < 4 * split.len() / SPLITS));
        let entries = split.into_iter();
        assert_eq!(entries.len(), whole.len());
        assert_eq!(entries.collect::<FastMap<_, _>>(), whole);
    }

    #[test]
    fn equal_keys_hash_equal_and_near_keys_spread() {
        let mut map: FastMap<(u16, u128), usize> = FastMap::default();
        for i in 0..10_000u16 {
            map.insert((i, u128::from(i) << 64), usize::from(i));
        }
        for i in 0..10_000u16 {
            assert_eq!(map.get(&(i, u128::from(i) << 64)), Some(&usize::from(i)));
        }
        let mut buckets = [0usize; 64];
        for i in 0..64_000u64 {
            let mut hasher = FastHasher::default();
            hasher.write_u64(i);
            buckets[(hasher.finish() & 63) as usize] += 1;
        }
        assert!(
            buckets.iter().all(|&count| (500..1500).contains(&count)),
            "{buckets:?}"
        );
    }
}
