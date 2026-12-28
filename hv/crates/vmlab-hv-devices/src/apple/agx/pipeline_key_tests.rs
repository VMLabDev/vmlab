//! The key of the cache of draw pipelines (G2672, card #3645): its hash reads a
//! few words of a module, whatever its length, and the cache still tells every
//! two modules apart.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::vulkan::ModuleKey;

/// Counts the bytes that a hash reads.
#[derive(Default)]
struct Counted(usize);

impl Hasher for Counted {
    fn finish(&self) -> u64 {
        self.0 as u64
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0 += bytes.len();
    }
}

#[test]
fn the_hash_of_a_long_module_reads_a_few_words_of_it() {
    let read = |words: usize| {
        let mut counted = Counted::default();
        ModuleKey(Arc::new(vec![7; words])).hash(&mut counted);
        counted.0
    };
    assert_eq!(read(0), 8);
    assert_eq!(read(5), 8 + 4 * 5);
    for words in [64, 65, 1000, 700_000] {
        assert!(read(words) <= 8 + 4 * 64, "{words}");
        assert!(read(words) >= 8 + 4 * 32, "{words}");
    }
}

#[test]
fn modules_with_one_hash_are_two_keys() {
    let module = |at: usize| {
        let mut words = vec![7u32; 100_000];
        words[at] = 8;
        ModuleKey(Arc::new(words))
    };
    // Words 1 to 40 are none of those that the hash reads.
    let mut cache: HashMap<ModuleKey, usize> = (1..=40).map(|n| (module(n), n)).collect();
    assert_eq!(cache.len(), 40);
    for n in 1..=40 {
        assert_eq!(
            cache.get(&module(n)),
            Some(&n),
            "equal words, another place"
        );
    }
    assert_eq!(cache.get(&module(41)), None);
    assert_eq!(cache.insert(module(3), 0), Some(3));
}
