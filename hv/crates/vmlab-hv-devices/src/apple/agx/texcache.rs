//! The host images of textures, kept while the guest leaves their pages
//! alone (phase asahi GS1, card GZ10b, S2 of
//! `hv/docs/plans/phase-asahi/GZ10-REPORT.md`; GU2 of `GS1-GPU.md`).
//!
//! An image is the host form of a texture (`Miptree::to_host`, or what
//! GH6 decodes of it), keyed by its descriptor and the address space the
//! descriptor's address is in. The host image is a cache (GD7): the truth
//! is guest RAM. Before the model reads a texture's pages to convert them,
//! it arms them in the emulator's watch words (`PageWatch`), so the first
//! write into each, of a CPU or a device, the model's own write-back
//! included, is logged. Each lookup first takes the log and drops every
//! image a logged page belongs to.
//!
//! The order is what makes it hold: arm, then read. A write that the arm
//! does not see is in what the read gets, and one that it sees is in the
//! log that the next lookup takes, while the image is in the index. A write
//! between the two can be in both, and only drops an image that was right.
//!
//! The pages of an image are kept with it as guest physical ranges. A
//! lookup gives the ranges that the descriptor's address has now, and an
//! image whose ranges differ is converted again: the guest moved the
//! texture in the GPU's page tables without writing its pages. An image
//! that the cache drops, by a write or for room, leaves its pages armed:
//! the first write into one later is logged and finds no image.
//!
//! Card #3169: an image converted with the hashes of its pages stays at a
//! write, and only the page is stale. The next lookup arms the stale pages
//! again and gives those whose hash changed to [`Source::patch`], which makes
//! the rows that lie on them again, or says that it cannot, and then the
//! whole image is converted. Each state of an image has a version, by which
//! the renderer knows what its image on the host GPU holds.
//!
//! A store by address, which no watch sees (GD14), marks its page, and the log
//! names it at the next lookup (card #3215). A job that failed puts every image
//! under suspicion, of each address space, as two can map one page: the lookup
//! that takes the image next reads all its pages and compares their hashes. An
//! image that no job takes costs nothing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use super::sampling::HostImage;
use super::texture::TEXTURE_SIZE;
use crate::{PageWatch, WATCH_PAGE};

/// The bytes of the host images that a cache keeps by default.
pub const CACHE_BYTES: u64 = 1 << 30;

/// What names one image: the descriptor, and the address space that its
/// address is in (the translation table base of the GPU context).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub context: u64,
    pub descriptor: [u8; TEXTURE_SIZE],
}

/// What a cache did, for the model's log and the tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Lookups that found their image.
    pub hits: u64,
    /// Lookups that converted.
    pub conversions: u64,
    /// Lookups that made only the rows on the changed pages again.
    pub patched: u64,
    /// Lookups that converted an image again whose bytes changed, as its rows
    /// cannot be made alone.
    pub rewritten: u64,
    /// Images dropped, or with a page that got stale, because the guest wrote
    /// one of their pages.
    pub written: u64,
    /// Images dropped because their ranges were other than the lookup's.
    pub moved: u64,
    /// Images dropped for room.
    pub evicted: u64,
    /// Images dropped, or with a page that got stale, because a kernel's
    /// image write-back covered their pages (GZ16).
    pub overwritten: u64,
    /// Images checked by their hashes after a kernel's stores (GD14), and
    /// those of them where a hash differed or none was known.
    pub checked: u64,
    pub changed: u64,
    /// Conversions not kept: a range could not be armed, or the image is
    /// larger than the cache.
    pub unkept: u64,
}

/// The states of an image that its next versions still know the way from.
const MAX_HISTORY: usize = 8;

/// How a texture's bytes come from guest memory ([`TextureCache::lookup`]).
pub trait Source {
    /// Read guest physical memory. `false`: not RAM.
    fn read(&mut self, at: u64, out: &mut [u8]) -> bool;
    /// The host form, and the hash of each piece of its ranges ([`pieces`]).
    fn convert(&mut self) -> Result<(Vec<u8>, Vec<u64>), String>;
    /// Make the rows of `host` again that hold a byte of `stale`, offsets in
    /// the ranges one behind the other, and give those rows. `None`: the
    /// texture's rows cannot be made alone, and `host` is as it was.
    fn patch(
        &mut self,
        stale: &[Range<usize>],
        host: &mut [u8],
    ) -> Result<Option<Vec<Range<u32>>>, String>;
}

/// The host form of a texture, and which state of it.
#[derive(Clone, Debug)]
pub struct Found {
    pub host: Arc<[u8]>,
    /// The state, that no other image or other bytes have; `None` for an
    /// image that the cache does not keep.
    pub version: Option<u64>,
    /// The states before it, oldest first, each with the rows that the next
    /// one made again.
    pub history: Vec<(u64, Vec<Range<u32>>)>,
}

impl Found {
    /// The rows that differ between the state `version` and this one, or
    /// `None` where any byte may.
    pub fn rows_since(&self, version: u64) -> Option<Vec<Range<u32>>> {
        if self.version == Some(version) {
            return Some(Vec::new());
        }
        let from = self.history.iter().position(|(v, _)| *v == version)?;
        let rows = self.history[from..].iter().flat_map(|(_, rows)| rows);
        Some(merged(rows.cloned().collect()))
    }
}

/// `list` sorted, the ranges that meet as one.
pub fn merged(mut list: Vec<Range<u32>>) -> Vec<Range<u32>> {
    list.sort_unstable_by_key(|r| r.start);
    let mut out: Vec<Range<u32>> = Vec::new();
    for r in list {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

struct Image {
    host: Arc<[u8]>,
    version: u64,
    history: VecDeque<(u64, Vec<Range<u32>>)>,
    ranges: Vec<(u64, u64)>,
    /// The lookup that used it last, for eviction.
    used: u64,
    /// The hash of each piece of the ranges as it was converted from them,
    /// none when the converter gave none: a write then drops the image.
    hashes: Vec<u64>,
    /// The watched pages written since.
    stale: HashSet<u64>,
    /// A kernel may have stored into its pages by address since.
    suspect: bool,
}

/// The host images of the textures of one GPU.
pub struct TextureCache {
    images: HashMap<Key, Image>,
    /// For each watched page (`WATCH_PAGE`), the images that hold it.
    pages: HashMap<u64, Vec<Key>>,
    bytes: u64,
    limit: u64,
    clock: u64,
    /// The versions given so far, which go on after a reset.
    versions: u64,
    counts: Counts,
}

impl TextureCache {
    /// A cache that keeps at most `limit` bytes of host images.
    pub fn new(limit: u64) -> Self {
        Self {
            images: HashMap::new(),
            pages: HashMap::new(),
            bytes: 0,
            limit,
            clock: 0,
            versions: 0,
            counts: Counts::default(),
        }
    }

    /// The image of `key`, whose texture is the guest physical `ranges`
    /// (address and length) now: the one kept, unless the guest wrote one
    /// of its pages, or `convert` run after its pages are armed. `convert`
    /// reads guest RAM and gives the host form; its error is the lookup's.
    pub fn get_or_convert(
        &mut self,
        watch: &dyn PageWatch,
        key: Key,
        ranges: &[(u64, u64)],
        convert: impl FnOnce() -> Result<Vec<u8>, String>,
    ) -> Result<Found, String> {
        self.lookup(watch, key, ranges, &mut Whole(Some(convert)))
    }

    /// [`TextureCache::get_or_convert`] of a texture whose `source` gives the
    /// hashes of its pages, so that a write makes only its rows again.
    pub fn lookup(
        &mut self,
        watch: &dyn PageWatch,
        key: Key,
        ranges: &[(u64, u64)],
        source: &mut dyn Source,
    ) -> Result<Found, String> {
        self.sync(watch);
        self.clock += 1;
        if let Some(image) = self.images.get(&key) {
            if image.ranges != ranges {
                self.counts.moved += 1;
                self.remove(&key);
            } else if let Some(found) = self.up_to_date(watch, &key, source)? {
                return Ok(found);
            } else {
                self.counts.rewritten += 1;
                self.remove(&key);
            }
        }
        // Every range armed before a byte of it is read.
        let armed = watch.arm_all(ranges);
        let (host, hashes) = source.convert()?;
        let host: Arc<[u8]> = host.into();
        self.counts.conversions += 1;
        let size = host.len() as u64;
        if !armed || size > self.limit {
            self.counts.unkept += 1;
            return Ok(Found {
                host,
                version: None,
                history: Vec::new(),
            });
        }
        while self.bytes + size > self.limit {
            let Some(oldest) = self
                .images
                .iter()
                .min_by_key(|(_, image)| image.used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            self.counts.evicted += 1;
            self.remove(&oldest);
        }
        for page in pages_of(ranges) {
            self.pages.entry(page).or_default().push(key);
        }
        self.bytes += size;
        self.versions += 1;
        let image = Image {
            host,
            version: self.versions,
            history: VecDeque::new(),
            ranges: ranges.to_vec(),
            used: self.clock,
            hashes,
            stale: HashSet::new(),
            suspect: false,
        };
        let found = image.found();
        self.images.insert(key, image);
        Ok(found)
    }

    /// The image of `key`, which is there, with every changed page's rows
    /// made again; `None` where it must be converted whole.
    fn up_to_date(
        &mut self,
        watch: &dyn PageWatch,
        key: &Key,
        source: &mut dyn Source,
    ) -> Result<Option<Found>, String> {
        let image = self.images.get_mut(key).expect("there");
        image.used = self.clock;
        let suspect = std::mem::take(&mut image.suspect);
        let written = std::mem::take(&mut image.stale);
        if suspect {
            self.counts.checked += 1;
        } else if written.is_empty() {
            self.counts.hits += 1;
            return Ok(Some(image.found()));
        }
        let pieces = pieces(&image.ranges);
        if image.hashes.len() != pieces.len() {
            self.counts.changed += u64::from(suspect);
            return Ok(None);
        }
        // Armed before a byte is read; pages that follow one another at once.
        // A page that is not in the log is armed still.
        let logged = |at: u64| written.contains(&(at / WATCH_PAGE * WATCH_PAGE));
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for (at, bytes) in pieces.iter().filter(|(at, _)| logged(*at)) {
            match runs.last_mut() {
                Some((from, len)) if *from + *len == *at => *len += bytes.len() as u64,
                _ => runs.push((*at, bytes.len() as u64)),
            }
        }
        if !watch.arm_all(&runs) {
            return Ok(None);
        }
        let mut stale: Vec<Range<usize>> = Vec::new();
        let mut page = [0u8; WATCH_PAGE as usize];
        for ((at, bytes), had) in pieces.iter().zip(&mut image.hashes) {
            if !suspect && !logged(*at) {
                continue;
            }
            let page = &mut page[..bytes.len()];
            if !source.read(*at, page) {
                return Ok(None);
            }
            let now = hash(page);
            if *had != now {
                *had = now;
                stale.push(bytes.clone());
            }
        }
        if stale.is_empty() {
            self.counts.hits += 1;
            return Ok(Some(image.found()));
        }
        self.counts.changed += u64::from(suspect);
        let made = source.patch(&stale, Arc::make_mut(&mut image.host));
        let Ok(Some(rows)) = made else {
            // After a failure the bytes are of no state.
            return made.map(|_| None).inspect_err(|_| {
                self.remove(key);
            });
        };
        self.versions += 1;
        self.counts.patched += 1;
        image.history.push_back((image.version, rows));
        if image.history.len() > MAX_HISTORY {
            image.history.pop_front();
        }
        image.version = self.versions;
        Ok(Some(image.found()))
    }

    /// Take the log of `watch`: a logged page is stale in every image that it
    /// belongs to, and an image with no hashes goes. The count of the images.
    pub fn sync(&mut self, watch: &dyn PageWatch) -> usize {
        let n = self.pages_written(watch.take());
        self.counts.written += n as u64;
        n
    }

    /// As [`TextureCache::sync`], for the guest physical `ranges`: the model
    /// wrote them back from a kernel's storage image (GZ16), and the watch
    /// need not see a write of the model's.
    pub fn invalidate(&mut self, ranges: &[(u64, u64)]) -> usize {
        let n = self.pages_written(pages_of(ranges));
        self.counts.overwritten += n as u64;
        n
    }

    fn pages_written(&mut self, pages: Vec<u64>) -> usize {
        let mut n = 0;
        for page in pages {
            for key in self.pages.get(&page).cloned().unwrap_or_default() {
                let Some(image) = self.images.get_mut(&key) else {
                    continue;
                };
                if image.hashes.is_empty() {
                    self.remove(&key);
                    n += 1;
                } else {
                    n += usize::from(image.stale.is_empty());
                    image.stale.insert(page);
                }
            }
        }
        n
    }

    /// GD14: a kernel or a draw stored to guest memory by address, which the
    /// watch does not see when the host GPU writes guest RAM. Every image is
    /// checked by its hashes when a lookup takes it next.
    pub fn suspect(&mut self) {
        for image in self.images.values_mut() {
            image.suspect = true;
        }
    }

    /// Drop every image (GD7: a reset or a restore).
    pub fn clear(&mut self) {
        self.images.clear();
        self.pages.clear();
        self.bytes = 0;
    }

    /// The images kept.
    pub fn len(&self) -> usize {
        self.images.len()
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    /// The bytes of the images kept.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Drop the image of `key` and its pages from the index. `false`: no
    /// image of `key`.
    fn remove(&mut self, key: &Key) -> bool {
        let Some(image) = self.images.remove(key) else {
            return false;
        };
        self.bytes -= image.host.len() as u64;
        for page in pages_of(&image.ranges) {
            if let Some(keys) = self.pages.get_mut(&page) {
                keys.retain(|other| other != key);
                if keys.is_empty() {
                    self.pages.remove(&page);
                }
            }
        }
        true
    }
}

impl Image {
    fn found(&self) -> Found {
        Found {
            host: self.host.clone(),
            version: Some(self.version),
            history: self.history.iter().cloned().collect(),
        }
    }
}

/// The [`Source`] of a texture that is only converted whole.
struct Whole<F>(Option<F>);

impl<F: FnOnce() -> Result<Vec<u8>, String>> Source for Whole<F> {
    fn read(&mut self, _: u64, _: &mut [u8]) -> bool {
        false
    }

    fn convert(&mut self) -> Result<(Vec<u8>, Vec<u64>), String> {
        let convert = self.0.take().ok_or("a second conversion")?;
        Ok((convert()?, Vec::new()))
    }

    fn patch(
        &mut self,
        _: &[Range<usize>],
        _: &mut [u8],
    ) -> Result<Option<Vec<Range<u32>>>, String> {
        Ok(None)
    }
}

impl Default for TextureCache {
    fn default() -> Self {
        Self::new(CACHE_BYTES)
    }
}

/// The ranges cut at the watched pages: where each piece is, and its bytes in
/// the ranges one behind the other.
pub fn pieces(ranges: &[(u64, u64)]) -> Vec<(u64, Range<usize>)> {
    let mut out = Vec::new();
    let mut done = 0;
    for &(at, len) in ranges {
        let mut a = at;
        while a < at + len {
            let take = (WATCH_PAGE - a % WATCH_PAGE).min(at + len - a);
            out.push((a, done..done + take as usize));
            done += take as usize;
            a += take;
        }
    }
    out
}

/// The most bytes of texels that the images on the host GPU take, and the
/// most of the images (GR8). They hold what the cache's host forms hold.
pub const MAX_DEVICE_BYTES: u64 = 512 << 20;
pub const MAX_DEVICE_IMAGES: usize = 1024;

/// An image on the host GPU that holds the state `version` of a texture.
pub struct DeviceImage<B> {
    pub key: Key,
    /// The image and its view: two views of one descriptor are two images.
    pub image: HostImage,
    pub version: u64,
    pub bytes: u64,
    pub made: B,
}

/// What the textures of the draws took of the images on the host GPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceCounts {
    /// The images uploaded whole, in part, and not at all.
    pub whole: u64,
    pub rows: u64,
    pub same: u64,
    /// The bytes uploaded.
    pub uploaded: u64,
}

/// The images on the host GPU of the textures that the cache keeps, the one
/// used last at the end (card #3169). An image names the state that it holds,
/// so nothing has to drop one whose texture changed: a job that takes it
/// uploads the rows since, or all of them.
pub struct DeviceImages<B> {
    list: Vec<DeviceImage<B>>,
    pub counts: DeviceCounts,
}

impl<B> Default for DeviceImages<B> {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            counts: DeviceCounts::default(),
        }
    }
}

impl<B> DeviceImages<B> {
    pub fn take(&mut self, key: &Key, image: &HostImage) -> Option<DeviceImage<B>> {
        let same = |k: &DeviceImage<B>| k.key == *key && k.image == *image;
        let at = self.list.iter().position(same)?;
        Some(self.list.remove(at))
    }

    /// Keep `image`, and give those that go for it.
    pub fn keep(&mut self, image: DeviceImage<B>) -> Vec<B> {
        self.list.push(image);
        let mut out = Vec::new();
        while self.list.len() > MAX_DEVICE_IMAGES || self.bytes() > MAX_DEVICE_BYTES {
            out.push(self.list.remove(0).made);
        }
        out
    }

    /// Drop every image (GD7), or those that are not of the job that runs,
    /// for room on the device.
    pub fn clear(&mut self) -> Vec<B> {
        self.list.drain(..).map(|k| k.made).collect()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn bytes(&self) -> u64 {
        self.list.iter().map(|k| k.bytes).sum()
    }
}

/// The `WATCH_PAGE` pages of the ranges, each once.
fn pages_of(ranges: &[(u64, u64)]) -> Vec<u64> {
    let mut pages: Vec<u64> = ranges
        .iter()
        .filter(|(_, len)| *len > 0)
        .flat_map(|&(at, len)| {
            let first = at / WATCH_PAGE;
            let last = at.saturating_add(len - 1) / WATCH_PAGE;
            (first..=last).map(|page| page * WATCH_PAGE)
        })
        .collect();
    pages.sort_unstable();
    pages.dedup();
    pages
}

/// The hash of GD14's check: 64-bit words folded by multiplication, fast
/// enough to read a texture's pages at the speed of memory (GU11). Not a
/// hash against an adversary: a guest that makes two pages of a texture
/// collide only gets its own old texture.
pub fn hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64;
    let (words, rest) = bytes.as_chunks::<8>();
    for w in words {
        let v = u64::from_le_bytes(*w);
        h = (h ^ v).wrapping_mul(0x0100_0000_01b3).rotate_left(29);
    }
    for b in rest {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The pieces that a thread hashes at least, 512 KiB of them.
const THREAD_PIECES: usize = 128;

/// The [`hash`] of each of `pieces`, of many on more than one thread.
pub fn hashes(pieces: &[&[u8]]) -> Vec<u64> {
    let threads = (pieces.len() / THREAD_PIECES).clamp(1, super::kept::threads());
    let share = pieces.len().div_ceil(threads).max(1);
    let of = |part: &[&[u8]]| part.iter().map(|p| hash(p)).collect::<Vec<u64>>();
    super::kept::on_threads(pieces.chunks(share).collect(), of).concat()
}
