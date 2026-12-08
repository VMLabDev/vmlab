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

use std::collections::HashMap;
use std::sync::Arc;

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
    /// Images dropped because the guest wrote one of their pages.
    pub written: u64,
    /// Images dropped because their ranges were other than the lookup's.
    pub moved: u64,
    /// Images dropped for room.
    pub evicted: u64,
    /// Images dropped because a kernel's image write-back covered their
    /// pages (GZ16).
    pub overwritten: u64,
    /// Images checked by their hash after a kernel's stores (GD14), and
    /// those of them dropped because the hash differed or was not known.
    pub checked: u64,
    pub changed: u64,
    /// Conversions not kept: a range could not be armed, or the image is
    /// larger than the cache.
    pub unkept: u64,
}

struct Image {
    host: Arc<[u8]>,
    ranges: Vec<(u64, u64)>,
    /// The lookup that used it last, for eviction.
    used: u64,
    /// The hash of the guest bytes it was converted from (GD14), when the
    /// converter gave one.
    hash: Option<u64>,
    /// A kernel may have stored into its pages by address since: its hash
    /// is checked at the next [`TextureCache::check`].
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
    ) -> Result<Arc<[u8]>, String> {
        self.get_or_convert_hashed(watch, key, ranges, || Ok((convert()?, None)))
    }

    /// [`TextureCache::get_or_convert`] whose `convert` also gives the hash
    /// of the guest bytes it read ([`hash`]), which GD14's check compares.
    pub fn get_or_convert_hashed(
        &mut self,
        watch: &dyn PageWatch,
        key: Key,
        ranges: &[(u64, u64)],
        convert: impl FnOnce() -> Result<(Vec<u8>, Option<u64>), String>,
    ) -> Result<Arc<[u8]>, String> {
        self.sync(watch);
        self.clock += 1;
        if let Some(image) = self.images.get_mut(&key) {
            if image.ranges == ranges {
                image.used = self.clock;
                self.counts.hits += 1;
                return Ok(image.host.clone());
            }
            self.counts.moved += 1;
            self.remove(&key);
        }
        // Every range armed before a byte of it is read.
        let armed = ranges.iter().all(|&(at, len)| watch.arm(at, len));
        let (host, hash) = convert()?;
        let host: Arc<[u8]> = host.into();
        self.counts.conversions += 1;
        let size = host.len() as u64;
        if !armed || size > self.limit {
            self.counts.unkept += 1;
            return Ok(host);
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
        self.images.insert(
            key,
            Image {
                host: host.clone(),
                ranges: ranges.to_vec(),
                used: self.clock,
                hash,
                suspect: false,
            },
        );
        Ok(host)
    }

    /// Take the log of `watch` and drop every image that a logged page
    /// belongs to. The count of the images dropped.
    pub fn sync(&mut self, watch: &dyn PageWatch) -> usize {
        let mut dropped = 0;
        for page in watch.take() {
            let Some(keys) = self.pages.get(&page).cloned() else {
                continue;
            };
            for key in keys {
                if self.remove(&key) {
                    dropped += 1;
                }
            }
        }
        self.counts.written += dropped as u64;
        dropped
    }

    /// Drop every image that holds a byte of the guest physical `ranges`:
    /// the model wrote them back from a kernel's storage image (GZ16), and
    /// the watch need not see a write of the model's. The count dropped.
    pub fn invalidate(&mut self, ranges: &[(u64, u64)]) -> usize {
        let mut dropped = 0;
        for page in pages_of(ranges) {
            for key in self.pages.get(&page).cloned().unwrap_or_default() {
                if self.remove(&key) {
                    dropped += 1;
                }
            }
        }
        self.counts.overwritten += dropped as u64;
        dropped
    }

    /// GD14: a kernel of the address space `context` held a `store`, which
    /// the watch does not see when the host GPU writes guest RAM. Every
    /// image of the context is checked by its hash at the next
    /// [`TextureCache::check`] of the context.
    pub fn suspect(&mut self, context: u64) -> usize {
        let mut n = 0;
        for (key, image) in self.images.iter_mut() {
            if key.context == context {
                image.suspect = true;
                n += 1;
            }
        }
        n
    }

    /// The images of `context` that a kernel may have changed: each is
    /// hashed again with `hash` over its ranges, and dropped when the hash
    /// differs from the one of its conversion or none is known. The count
    /// dropped.
    pub fn check(
        &mut self,
        context: u64,
        mut hash: impl FnMut(&[(u64, u64)]) -> Option<u64>,
    ) -> usize {
        let suspects: Vec<Key> = self
            .images
            .iter()
            .filter(|(key, image)| key.context == context && image.suspect)
            .map(|(key, _)| *key)
            .collect();
        let mut dropped = 0;
        for key in suspects {
            let image = self.images.get_mut(&key).unwrap();
            image.suspect = false;
            self.counts.checked += 1;
            let now = image.hash.and_then(|_| hash(&image.ranges));
            if now.is_none() || now != image.hash {
                self.remove(&key);
                self.counts.changed += 1;
                dropped += 1;
            }
        }
        dropped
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

impl Default for TextureCache {
    fn default() -> Self {
        Self::new(CACHE_BYTES)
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
    let mut words = bytes.chunks_exact(8);
    for w in &mut words {
        let v = u64::from_le_bytes(w.try_into().unwrap());
        h = (h ^ v).wrapping_mul(0x0100_0000_01b3).rotate_left(29);
    }
    for b in words.remainder() {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}
