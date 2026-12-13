//! The texture cache of card GZ10b against a page watch that logs as the
//! emulator's does: the first write into an armed page, once.

use std::collections::BTreeSet;
use std::sync::Mutex;

use super::texcache::{Counts, Key, TextureCache};
use crate::{PageWatch, WATCH_PAGE};

/// A page watch: the armed pages, the log, and the arms that it refuses
/// (any page at or past `refuse_from`).
#[derive(Default)]
struct FakeWatch {
    armed: Mutex<BTreeSet<u64>>,
    log: Mutex<Vec<u64>>,
    arms: Mutex<Vec<(u64, u64)>>,
    refuse_from: Option<u64>,
}

impl FakeWatch {
    /// A write of the guest: logs each armed page that it touches.
    fn write(&self, at: u64, len: u64) {
        let mut armed = self.armed.lock().unwrap();
        for page in at / WATCH_PAGE..=(at + len - 1) / WATCH_PAGE {
            if armed.remove(&(page * WATCH_PAGE)) {
                self.log.lock().unwrap().push(page * WATCH_PAGE);
            }
        }
    }
}

impl PageWatch for FakeWatch {
    fn arm(&self, address: u64, len: u64) -> bool {
        self.arms.lock().unwrap().push((address, len));
        if self.refuse_from.is_some_and(|from| address + len > from) {
            return false;
        }
        let mut armed = self.armed.lock().unwrap();
        for page in address / WATCH_PAGE..=(address + len - 1) / WATCH_PAGE {
            armed.insert(page * WATCH_PAGE);
        }
        true
    }

    fn take(&self) -> Vec<u64> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }
}

fn key(n: u8) -> Key {
    Key {
        context: 7,
        descriptor: [n; 24],
    }
}

/// A conversion that counts its runs and gives `bytes` bytes of `fill`.
fn converted(runs: &mut u32, fill: u8, bytes: usize) -> impl FnOnce() -> Result<Vec<u8>, String> {
    *runs += 1;
    move || Ok(vec![fill; bytes])
}

#[test]
fn a_store_into_a_watched_page_drops_the_cached_image() {
    let watch = FakeWatch::default();
    let mut cache = TextureCache::new(1 << 20);
    let ranges = [(0x10_0800, 0x2000), (0x20_0000, 0x1000)];
    let mut runs = 0;
    let image = cache
        .get_or_convert(&watch, key(1), &ranges, converted(&mut runs, 1, 64))
        .unwrap();
    assert_eq!(&image[..], &[1; 64]);
    // Arm before read: the ranges were armed, every page of them.
    assert_eq!(*watch.arms.lock().unwrap(), ranges.to_vec());
    assert_eq!(
        *watch.armed.lock().unwrap(),
        BTreeSet::from([0x10_0000, 0x10_1000, 0x10_2000, 0x20_0000])
    );

    // Kept: the second lookup converts nothing.
    let again = cache
        .get_or_convert(&watch, key(1), &ranges, || panic!("converted again"))
        .unwrap();
    assert_eq!(&again[..], &[1; 64]);

    // A write outside the texture's pages keeps it.
    watch.write(0x10_3000, 8);
    watch.write(0x30_0000, 8);
    cache
        .get_or_convert(&watch, key(1), &ranges, || panic!("converted again"))
        .unwrap();

    // A store into the last page of the first range drops it, and the
    // next lookup converts again and arms again.
    watch.write(0x10_2ff8, 8);
    let image = cache
        .get_or_convert(&watch, key(1), &ranges, converted(&mut runs, 2, 64))
        .unwrap();
    assert_eq!(&image[..], &[2; 64]);
    assert_eq!(watch.arms.lock().unwrap().len(), 4);
    // A store into the second range, seen by `sync` alone.
    watch.write(0x20_0010, 1);
    assert_eq!(cache.sync(&watch), 1);
    assert!(cache.is_empty());
    assert_eq!(cache.bytes(), 0);
    assert_eq!(
        cache.counts(),
        Counts {
            hits: 2,
            conversions: 2,
            written: 2,
            ..Counts::default()
        }
    );
}

/// Two images on one page (two views of a texture) both go at a write
/// into it, and an image on other pages stays.
#[test]
fn a_write_drops_every_image_on_its_page_and_no_other() {
    let watch = FakeWatch::default();
    let mut cache = TextureCache::new(1 << 20);
    let mut runs = 0;
    for (n, ranges) in [
        (1, vec![(0x4000, 0x2000)]),
        (2, vec![(0x5000, 0x100)]),
        (3, vec![(0x9000, 0x1000)]),
    ] {
        cache
            .get_or_convert(&watch, key(n), &ranges, converted(&mut runs, n, 16))
            .unwrap();
    }
    assert_eq!(cache.len(), 3);
    watch.write(0x5080, 4);
    assert_eq!(cache.sync(&watch), 2);
    assert_eq!(cache.len(), 1);
    cache
        .get_or_convert(&watch, key(3), &[(0x9000, 0x1000)], || panic!("dropped"))
        .unwrap();
    // A write into a page of a dropped image, still armed: logged, and
    // nothing is left to drop.
    watch.write(0x4000, 4);
    assert_eq!(cache.sync(&watch), 0);
}

/// The same descriptor at other pages (the guest moved the texture in the
/// GPU's page tables): converted again. Another context is another image.
#[test]
fn a_texture_at_other_pages_or_in_another_context_is_converted_again() {
    let watch = FakeWatch::default();
    let mut cache = TextureCache::new(1 << 20);
    let mut runs = 0;
    cache
        .get_or_convert(
            &watch,
            key(1),
            &[(0x4000, 0x1000)],
            converted(&mut runs, 1, 8),
        )
        .unwrap();
    let moved = cache
        .get_or_convert(
            &watch,
            key(1),
            &[(0x8000, 0x1000)],
            converted(&mut runs, 2, 8),
        )
        .unwrap();
    assert_eq!(&moved[..], &[2; 8]);
    let other = Key {
        context: 8,
        ..key(1)
    };
    cache
        .get_or_convert(
            &watch,
            other,
            &[(0x8000, 0x1000)],
            converted(&mut runs, 3, 8),
        )
        .unwrap();
    assert_eq!(runs, 3);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.counts().moved, 1);
    // The old pages left the index: a write there drops nothing.
    watch.write(0x4000, 4);
    assert_eq!(cache.sync(&watch), 0);
}

/// Room: the image used longest ago goes first; an image larger than the
/// cache, or one whose pages cannot be armed, is given and not kept; a
/// failed conversion keeps nothing.
#[test]
fn the_cache_keeps_its_bytes_and_only_what_it_could_arm() {
    let watch = FakeWatch {
        refuse_from: Some(0x100_0000),
        ..FakeWatch::default()
    };
    let mut cache = TextureCache::new(100);
    let mut runs = 0;
    for n in 1..=3 {
        let at = u64::from(n) * 0x1000;
        cache
            .get_or_convert(&watch, key(n), &[(at, 0x1000)], converted(&mut runs, n, 40))
            .unwrap();
    }
    // 120 bytes do not fit 100: the first went.
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.bytes(), 80);
    assert_eq!(cache.counts().evicted, 1);
    // The second used now, so the third goes for the next.
    cache
        .get_or_convert(&watch, key(2), &[(0x2000, 0x1000)], || panic!("evicted"))
        .unwrap();
    cache
        .get_or_convert(
            &watch,
            key(4),
            &[(0x4000, 0x1000)],
            converted(&mut runs, 4, 40),
        )
        .unwrap();
    cache
        .get_or_convert(&watch, key(2), &[(0x2000, 0x1000)], || panic!("evicted"))
        .unwrap();
    assert_eq!(cache.counts().evicted, 2);

    let large = cache
        .get_or_convert(
            &watch,
            key(5),
            &[(0x5000, 0x1000)],
            converted(&mut runs, 5, 101),
        )
        .unwrap();
    assert_eq!(large.len(), 101);
    let unarmed = cache
        .get_or_convert(
            &watch,
            key(6),
            &[(0x100_0000, 0x1000)],
            converted(&mut runs, 6, 8),
        )
        .unwrap();
    assert_eq!(&unarmed[..], &[6; 8]);
    assert_eq!(cache.counts().unkept, 2);
    assert!(
        cache
            .get_or_convert(&watch, key(7), &[(0x7000, 0x10)], || Err("bad".into()))
            .is_err()
    );
    assert_eq!(cache.len(), 2);
    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.bytes(), 0);
}

/// GD14 (GZ16): after a kernel's `store`, which the watch does not see,
/// every image of the kernel's address space is checked by the hash of its
/// pages at the next check: one whose bytes changed goes, one whose bytes
/// did not stays, one converted without a hash goes, and an image of
/// another address space is not checked at all. A check with no suspect
/// reads nothing.
#[test]
fn a_kernel_store_drops_the_images_whose_hash_changed_at_the_next_check() {
    use super::texcache::hash;
    let watch = FakeWatch::default();
    let mut cache = TextureCache::new(1 << 20);
    let mut guest = std::collections::HashMap::new();
    for (n, at) in [(1u8, 0x10_0000u64), (2, 0x20_0000), (3, 0x30_0000)] {
        guest.insert(at, vec![n; 64]);
    }
    let hash_of = |guest: &std::collections::HashMap<u64, Vec<u8>>, ranges: &[(u64, u64)]| {
        Some(hash(&guest[&ranges[0].0]))
    };
    for (n, at) in [(1u8, 0x10_0000u64), (2, 0x20_0000)] {
        let h = hash_of(&guest, &[(at, 64)]);
        cache
            .get_or_convert_hashed(&watch, key(n), &[(at, 64)], || Ok((vec![n; 16], h)))
            .unwrap();
    }
    // Converted without a hash.
    cache
        .get_or_convert(&watch, key(3), &[(0x30_0000, 64)], || Ok(vec![3; 16]))
        .unwrap();
    // Another address space.
    let other = Key {
        context: 8,
        descriptor: [9; 24],
    };
    cache
        .get_or_convert(&watch, other, &[(0x40_0000, 64)], || Ok(vec![9; 16]))
        .unwrap();
    let mut reads = 0;
    assert_eq!(
        cache.check(7, |_| {
            reads += 1;
            None
        }),
        0
    );
    assert_eq!(reads, 0, "nothing suspect, nothing read");

    // The kernel changes the first texture's bytes behind the watch.
    guest.get_mut(&0x10_0000).unwrap()[5] ^= 0xff;
    assert_eq!(cache.suspect(7), 3);
    let dropped = cache.check(7, |ranges| {
        reads += 1;
        hash_of(&guest, ranges)
    });
    assert_eq!(dropped, 2, "the changed one and the one without a hash");
    assert_eq!(reads, 2, "the image without a hash is not read");
    assert_eq!(cache.len(), 2, "the unchanged one and the other space's");
    assert_eq!((cache.counts().checked, cache.counts().changed), (3, 2));
    // The check is spent: a second one reads nothing.
    assert_eq!(cache.check(7, |_| panic!("read again")), 0);
    // The unchanged image is still a hit.
    let mut runs = 0;
    cache
        .get_or_convert(
            &watch,
            key(2),
            &[(0x20_0000, 64)],
            converted(&mut runs, 0, 16),
        )
        .unwrap();
    assert_eq!(cache.counts().hits, 1);
}

/// GZ16: the model's write-back of a kernel's storage image drops every
/// image on the pages it wrote, and only those.
#[test]
fn an_image_write_back_drops_the_images_on_its_pages() {
    let watch = FakeWatch::default();
    let mut cache = TextureCache::new(1 << 20);
    for (n, at) in [(1u8, 0x10_0000u64), (2, 0x10_0800), (3, 0x30_0000)] {
        cache
            .get_or_convert(&watch, key(n), &[(at, 0x100)], || Ok(vec![n; 16]))
            .unwrap();
    }
    assert_eq!(cache.invalidate(&[(0x10_0400, 0x10)]), 2);
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.counts().overwritten, 2);
}

/// GU11: what GD14's hash costs, printed for the report (no limit of time
/// is asserted): 64 MiB, the most a texture's pages take.
#[test]
fn the_cost_of_the_hash_of_gd14() {
    let bytes: Vec<u8> = (0..64u32 << 20)
        .map(|i| i.wrapping_mul(2_654_435_761) as u8)
        .collect();
    let started = std::time::Instant::now();
    let h = super::texcache::hash(&bytes);
    let took = started.elapsed();
    println!(
        "GU11: the hash of 64 MiB took {:.1} ms ({:.2} GB/s) = {h:#x}",
        took.as_secs_f64() * 1e3,
        bytes.len() as f64 / took.as_secs_f64() / 1e9
    );
    assert_ne!(super::texcache::hash(&bytes[1..]), h);
}

/// N2 of #2247: two words of a context's table base that differ only in
/// the bits the walk masks off (bits 47 to 40, the context number) name
/// the same tables. The cache keys and the bind of the walker take the
/// base as `UserVm::ttb0` gives it, so the two words are one address
/// space: one image, a write seen through either, a kernel's store through
/// one suspected through the other, and no drop of the walker's cache.
#[test]
fn two_words_of_one_table_base_are_one_entry_of_the_cache() {
    use vm_memory::{Bytes, GuestAddress};

    use super::texcache::hash;
    use super::uat::{PAGE, UserVm};
    use crate::GuestMemory;

    const RAM: u64 = 0x8_0000_0000;
    const SLOT: u32 = 1;
    const VA: u64 = 0x1_0000_0000;
    let (l2, l1, l0, tex) = (RAM + PAGE, RAM + 2 * PAGE, RAM + 3 * PAGE, RAM + 4 * PAGE);
    let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), 1 << 20)]).unwrap();
    let put = |value: u64, at: u64| memory.write_obj(value, GuestAddress(at)).unwrap();
    put(l1 | 3, l2 + ((VA >> 36) & 0x7ff) * 8);
    put(l0 | 3, l1 + ((VA >> 25) & 0x7ff) * 8);
    put(tex | 3 | (1 << 10), l0 + ((VA >> 14) & 0x7ff) * 8);
    memory.write_slice(&[1; 64], GuestAddress(tex)).unwrap();
    let context_word = RAM + u64::from(SLOT) * 16;
    let a = l2 | 1 | (u64::from(SLOT) << 48);
    let b = l2 | 1 | (0xab << 40) | (5 << 48);

    let mut users = UserVm::new(memory.clone(), RAM);
    let watch = FakeWatch::default();
    let mut cache = TextureCache::new(1 << 20);
    let descriptor = [4; 24];
    let read = |memory: &GuestMemory, ranges: &[(u64, u64)]| {
        let mut bytes = vec![0u8; ranges[0].1 as usize];
        memory
            .read_slice(&mut bytes, GuestAddress(ranges[0].0))
            .unwrap();
        bytes
    };
    let lookup = |cache: &mut TextureCache, users: &mut UserVm| {
        let context = users.ttb0(SLOT).unwrap();
        let ranges = [(users.translate(SLOT, VA).unwrap(), 64)];
        let bytes = read(&memory, &ranges);
        let image = cache
            .get_or_convert_hashed(
                &watch,
                Key {
                    context,
                    descriptor,
                },
                &ranges,
                || Ok((bytes.clone(), Some(hash(&bytes)))),
            )
            .unwrap();
        (context, image[0])
    };

    put(a, context_word);
    users.begin_job(SLOT).unwrap();
    let (through_a, first) = lookup(&mut cache, &mut users);
    assert_eq!((through_a, first), (l2, 1));
    assert_eq!(users.cached(), 1);

    // The guest writes the other word: the same address space.
    put(b, context_word);
    assert_eq!(users.ttb0(SLOT), Ok(through_a));
    users.bind(SLOT).unwrap();
    assert_eq!(users.cached(), 1, "the bind keeps the walker's cache");
    assert_eq!(users.bound(), Some((SLOT, l2)));
    let (through_b, image) = lookup(&mut cache, &mut users);
    assert_eq!((through_b, image), (through_a, 1));
    assert_eq!(cache.len(), 1);
    assert_eq!(
        (cache.counts().conversions, cache.counts().hits),
        (1, 1),
        "one image for both words"
    );

    // A guest write under the watch, looked up through the other word.
    memory.write_slice(&[2; 64], GuestAddress(tex)).unwrap();
    watch.write(tex, 64);
    put(a, context_word);
    assert_eq!(lookup(&mut cache, &mut users), (through_a, 2));
    assert_eq!(cache.len(), 1);

    // A kernel's store behind the watch, suspected through `b` and
    // checked and looked up through `a`.
    memory.write_slice(&[3; 64], GuestAddress(tex)).unwrap();
    put(b, context_word);
    assert_eq!(cache.suspect(users.ttb0(SLOT).unwrap()), 1);
    put(a, context_word);
    let dropped = cache.check(users.ttb0(SLOT).unwrap(), |ranges| {
        Some(hash(&read(&memory, ranges)))
    });
    assert_eq!(dropped, 1);
    assert_eq!(lookup(&mut cache, &mut users), (through_a, 3));
    assert_eq!(cache.len(), 1);
}
