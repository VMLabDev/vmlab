//! The texture cache of card GZ10b against a page watch that logs as the
//! emulator's does: the first write into an armed page, once.

use std::collections::BTreeSet;
use std::sync::Mutex;

use super::texcache::{Counts, Found, Key, Source, TextureCache, hash, pieces};
use crate::{PageWatch, WATCH_PAGE};

/// A page watch: the armed pages, the log, and the arms that it refuses
/// (any page at or past `refuse_from`).
#[derive(Default)]
struct FakeWatch {
    armed: Mutex<BTreeSet<u64>>,
    log: Mutex<Vec<u64>>,
    arms: Mutex<Vec<(u64, u64)>>,
    refuse_from: Option<u64>,
    /// How many calls of `arm_all` there were.
    calls: Mutex<u32>,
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

    fn arm_all(&self, ranges: &[(u64, u64)]) -> bool {
        *self.calls.lock().unwrap() += 1;
        ranges.iter().all(|&(at, len)| self.arm(at, len))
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
    assert_eq!(&image.host[..], &[1; 64]);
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
    assert_eq!(&again.host[..], &[1; 64]);
    assert_eq!(again.version, image.version);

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
    assert_eq!(&image.host[..], &[2; 64]);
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
    assert_eq!(&moved.host[..], &[2; 8]);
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
    assert_eq!((large.host.len(), large.version), (101, None));
    let unarmed = cache
        .get_or_convert(
            &watch,
            key(6),
            &[(0x100_0000, 0x1000)],
            converted(&mut runs, 6, 8),
        )
        .unwrap();
    assert_eq!((&unarmed.host[..], unarmed.version), (&[6; 8][..], None));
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

/// Guest memory from address 0 behind [`FakeWatch`], and a texture in it whose
/// host form is its bytes, in rows of [`ROW`].
struct Guest {
    bytes: Vec<u8>,
    watch: FakeWatch,
    ranges: Vec<(u64, u64)>,
    /// Whether the rows are made alone, and the pages that a lookup read.
    patches: bool,
    read: Vec<u64>,
    /// A write that lands when the lookup reads its next page.
    late: Option<(u64, u8)>,
}

const ROW: usize = 256;

impl Guest {
    fn new(ranges: &[(u64, u64)]) -> Guest {
        Guest {
            bytes: (0..0x10_0000u32).map(|n| (n * 7 / 5) as u8).collect(),
            watch: FakeWatch::default(),
            ranges: ranges.to_vec(),
            patches: true,
            read: Vec::new(),
            late: None,
        }
    }

    /// A write that the watch sees.
    fn write(&mut self, at: u64, byte: u8) {
        self.bytes[at as usize] = byte;
        self.watch.write(at, 1);
    }

    fn host(&self) -> Vec<u8> {
        let of = |&(at, len): &(u64, u64)| &self.bytes[at as usize..(at + len) as usize];
        self.ranges.iter().flat_map(of).copied().collect()
    }

    /// The lookup of the texture, whose host form is the one of now.
    fn lookup(&mut self, cache: &mut TextureCache, key: Key) -> Found {
        self.read.clear();
        let ranges = self.ranges.clone();
        let watch = std::mem::take(&mut self.watch);
        let found = cache.lookup(&watch, key, &ranges, self).unwrap();
        self.watch = watch;
        found
    }

    fn check(&mut self, cache: &mut TextureCache, key: Key) -> Found {
        let found = self.lookup(cache, key);
        assert!(found.host[..] == self.host(), "an old byte");
        found
    }
}

impl Source for Guest {
    fn read(&mut self, at: u64, out: &mut [u8]) -> bool {
        self.read.push(at);
        out.copy_from_slice(&self.bytes[at as usize..][..out.len()]);
        true
    }

    fn convert(&mut self) -> Result<(Vec<u8>, Vec<u64>), String> {
        let host = self.host();
        let hashes = pieces(&self.ranges)
            .iter()
            .map(|(_, bytes)| hash(&host[bytes.clone()]))
            .collect();
        Ok((host, hashes))
    }

    fn patch(
        &mut self,
        stale: &[std::ops::Range<usize>],
        host: &mut [u8],
    ) -> Result<Option<Vec<std::ops::Range<u32>>>, String> {
        if !self.patches {
            return Ok(None);
        }
        let now = self.host();
        let rows = stale.iter().map(|s| {
            let rows = s.start / ROW..s.end.div_ceil(ROW);
            let bytes = rows.start * ROW..(rows.end * ROW).min(now.len());
            host[bytes.clone()].copy_from_slice(&now[bytes]);
            rows.start as u32..rows.end as u32
        });
        Ok(Some(super::texcache::merged(rows.collect())))
    }
}

/// Card #3215: the written pages of a texture are armed with one call, however
/// they lie, before one of them is read.
#[test]
fn the_written_pages_of_a_texture_are_armed_with_one_call() {
    let mut guest = Guest::new(&[(0x4000, 0x6000), (0xc000, 0x2000)]);
    let mut cache = TextureCache::new(1 << 20);
    guest.check(&mut cache, key(1));
    for at in [0x4010, 0x7010, 0x8010, 0xd010] {
        guest.write(at, 1);
    }
    guest.watch.arms.lock().unwrap().clear();
    *guest.watch.calls.lock().unwrap() = 0;
    guest.check(&mut cache, key(1));
    assert_eq!(*guest.watch.calls.lock().unwrap(), 1);
    let mut arms = guest.watch.arms.lock().unwrap().clone();
    arms.sort_unstable();
    assert_eq!(arms, [(0x4000, 0x1000), (0x7000, 0x2000), (0xd000, 0x1000)]);
    assert_eq!(guest.read, [0x4000, 0x7000, 0x8000, 0xd000]);
}

/// Card #3169: a write into a page of a texture with hashes makes the rows on
/// that page again and no other, arms that page and no other, and a write of
/// the same bytes changes nothing. The states before name the rows since.
#[test]
fn a_write_makes_the_rows_of_its_page_again_and_no_other() {
    let mut guest = Guest::new(&[(0x4000, 0x3000), (0x9000, 0x1800)]);
    let mut cache = TextureCache::new(1 << 20);
    let first = guest.check(&mut cache, key(1));
    guest.watch.arms.lock().unwrap().clear();
    guest.write(0x5010, 1);
    let second = guest.check(&mut cache, key(1));
    assert_eq!(*guest.watch.arms.lock().unwrap(), [(0x5000, 0x1000)]);
    assert_eq!(guest.read, [0x5000]);
    guest.write(0xa7ff, 2);
    let third = guest.check(&mut cache, key(1));
    let version = |f: &Found| f.version.unwrap();
    let rows = |new: &Found, old: &Found| {
        let rows = new.rows_since(version(old))?;
        Some(rows.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>())
    };
    assert_eq!(rows(&second, &first), Some(vec![(16, 32)]));
    assert_eq!(rows(&third, &second), Some(vec![(64, 72)]));
    let both = third.rows_since(version(&first));
    assert_eq!(both, Some(vec![16..32, 64..72]));
    assert_eq!(third.rows_since(version(&third)), Some(vec![]));
    assert_eq!(second.rows_since(version(&third)), None);

    let same = guest.bytes[0x4000];
    guest.write(0x4000, same);
    let fourth = guest.check(&mut cache, key(1));
    assert_eq!(version(&fourth), version(&third));
    // Armed again though its bytes are the same.
    guest.write(0x4000, same ^ 1);
    guest.check(&mut cache, key(1));
    // The model's write-back of an image, which no watch sees.
    guest.bytes[0x6000] ^= 1;
    assert_eq!(cache.invalidate(&[(0x6000, 4)]), 1);
    guest.check(&mut cache, key(1));
    let counts = cache.counts();
    assert_eq!((counts.conversions, counts.patched, counts.hits), (1, 4, 1));

    // Past the history nothing says which rows differ.
    for n in 0..9 {
        guest.write(0x5000, n);
        guest.check(&mut cache, key(1));
    }
    let last = guest.check(&mut cache, key(1));
    assert_eq!(last.rows_since(version(&first)), None);
}

/// A page that is written while the lookup reads it again is in the log for
/// the next one: it was armed before the read.
#[test]
fn a_write_while_a_stale_page_is_read_is_seen_by_the_next_lookup() {
    struct Late(Guest, std::sync::Arc<FakeWatch>);
    impl Source for Late {
        fn read(&mut self, at: u64, out: &mut [u8]) -> bool {
            let read = self.0.read(at, out);
            if let Some((at, byte)) = self.0.late.take() {
                self.0.bytes[at as usize] = byte;
                self.1.write(at, 1);
            }
            read
        }
        fn convert(&mut self) -> Result<(Vec<u8>, Vec<u64>), String> {
            self.0.convert()
        }
        fn patch(
            &mut self,
            stale: &[std::ops::Range<usize>],
            host: &mut [u8],
        ) -> Result<Option<Vec<std::ops::Range<u32>>>, String> {
            self.0.patch(stale, host)
        }
    }
    let ranges = [(0x4000, 0x2000)];
    let watch = std::sync::Arc::new(FakeWatch::default());
    let mut guest = Late(Guest::new(&ranges), watch.clone());
    let mut cache = TextureCache::new(1 << 20);
    let mut lookup = |guest: &mut Late| {
        let found = cache.lookup(&*watch, key(1), &ranges, guest);
        found.unwrap().host
    };
    lookup(&mut guest);
    // The write that logs the page puts back the byte that is there, so that
    // the late one alone changes the page.
    watch.write(0x4100, 1);
    guest.0.late = Some((0x4200, 0xa5));
    lookup(&mut guest);
    assert!(lookup(&mut guest)[..] == guest.0.host());
}

/// GD14 (GZ16): after a store by address, which the watch does not see, the
/// lookup of an image reads all its pages and compares their hashes: the rows
/// of a changed one are made again. It is so in each address space, as two of
/// them can map one page, and an image that no lookup takes is not read. An
/// image without hashes is converted, and a spent check reads nothing.
#[test]
fn a_store_by_address_is_seen_by_the_next_lookup_of_each_image() {
    let mut guest = Guest::new(&[(0x4000, 0x3000)]);
    let mut cache = TextureCache::new(1 << 20);
    let other = Key {
        context: 8,
        ..key(1)
    };
    let mut runs = 0;
    for k in [key(1), other, key(3)] {
        guest.check(&mut cache, k);
    }
    let whole = [(0x9000, 0x1000)];
    cache
        .get_or_convert(&guest.watch, key(2), &whole, converted(&mut runs, 1, 8))
        .unwrap();
    guest.bytes[0x5800] ^= 0xff;
    cache.suspect();
    for k in [key(1), other] {
        guest.check(&mut cache, k);
        assert_eq!(guest.read, [0x4000, 0x5000, 0x6000]);
        guest.check(&mut cache, k);
        assert!(guest.read.is_empty(), "a spent check");
    }
    let image = cache
        .get_or_convert(&guest.watch, key(2), &whole, converted(&mut runs, 2, 8))
        .unwrap();
    assert_eq!(&image.host[..], [2; 8]);
    let counts = cache.counts();
    assert_eq!((counts.checked, counts.changed), (3, 3));
    assert_eq!((counts.conversions, counts.patched), (5, 2));
    // The third image was under suspicion all the time.
    guest.check(&mut cache, key(3));
    assert_eq!(cache.counts().checked, 4);

    // Nothing changed: a hit, and the rows are not made again.
    cache.suspect();
    let hits = cache.counts().hits;
    guest.check(&mut cache, key(1));
    assert_eq!((cache.counts().hits, cache.counts().changed), (hits + 1, 4));
}

/// A texture whose rows are not made alone is converted whole at a write.
#[test]
fn a_texture_that_cannot_be_patched_is_converted_whole() {
    let mut guest = Guest::new(&[(0x4000, 0x3000)]);
    guest.patches = false;
    let mut cache = TextureCache::new(1 << 20);
    let first = guest.check(&mut cache, key(1));
    guest.write(0x4000, 0xff);
    let second = guest.check(&mut cache, key(1));
    assert_eq!(second.rows_since(first.version.unwrap()), None);
    let counts = cache.counts();
    assert_eq!((counts.conversions, counts.rewritten), (2, 1));
    // A reset drops all, and gives no version a second time.
    guest.bytes[0x4000] = 0;
    cache.clear();
    let third = guest.check(&mut cache, key(1));
    assert!(third.version > second.version);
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
/// space: one image, a write seen through either, and no drop of the walker's
/// cache.
#[test]
fn two_words_of_one_table_base_are_one_entry_of_the_cache() {
    use vm_memory::{Bytes, GuestAddress};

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
    struct Bytes64<'a>(&'a GuestMemory);
    impl Source for Bytes64<'_> {
        fn read(&mut self, at: u64, out: &mut [u8]) -> bool {
            self.0.read_slice(out, GuestAddress(at)).is_ok()
        }
        fn convert(&mut self) -> Result<(Vec<u8>, Vec<u64>), String> {
            let mut bytes = vec![0u8; 64];
            assert!(self.read(RAM + 4 * PAGE, &mut bytes));
            let h = hash(&bytes);
            Ok((bytes, vec![h]))
        }
        fn patch(
            &mut self,
            _: &[std::ops::Range<usize>],
            _: &mut [u8],
        ) -> Result<Option<Vec<std::ops::Range<u32>>>, String> {
            Ok(None)
        }
    }
    let lookup = |cache: &mut TextureCache, users: &mut UserVm| {
        let context = users.ttb0(SLOT).unwrap();
        let ranges = [(users.translate(SLOT, VA).unwrap(), 64)];
        let key = Key {
            context,
            descriptor,
        };
        let image = cache
            .lookup(&watch, key, &ranges, &mut Bytes64(&memory))
            .unwrap();
        (context, image.host[0])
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

    // A kernel's store behind the watch, looked up through `a`.
    memory.write_slice(&[3; 64], GuestAddress(tex)).unwrap();
    cache.suspect();
    put(a, context_word);
    assert_eq!(lookup(&mut cache, &mut users), (through_a, 3));
    assert_eq!(cache.len(), 1);
}
