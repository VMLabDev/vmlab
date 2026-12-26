//! A reader of Apple Encrypted Archives (phase macos-m1, card #3259): the
//! system image and the OS cryptex of the macOS 27.3.1 restore image are
//! archives of this form (`.dmg.aea`). [`Aea`] is the file inside as a
//! [`Source`]: `open` authenticates the headers and the padding, and each
//! read authenticates and decodes the segments it covers. So an image of
//! 11 GB is never whole in memory, nor on the disk, and no byte comes out
//! of the reader that its key did not authenticate.
//!
//! The layout of the profile that is read, all words little-endian:
//!
//! - **the prologue**: `AEA1`, a word with the profile in its low 24 bits
//!   and the strength of a password in the rest, the length of the
//!   authenticated data, that data ([`fields`]), a salt of 32 bytes, the
//!   MAC of the root header, the root header (48 bytes, encrypted) and the
//!   MAC of the first cluster header;
//! - **the root header**: the size of the file inside (8), the size of the
//!   archive (8), the size of a segment (4), the segments of a cluster (4),
//!   the compression (1), the checksum (1) and 22 bytes that are not read;
//! - **a cluster**, one after another: for each segment its size, its size
//!   in the archive and its checksum (encrypted), the MAC of the next
//!   cluster header, the MAC of each segment, then the segments;
//! - **the padding**, whose MAC is the last cluster's "next" one.
//!
//! Every key comes from the archive's key by HKDF-SHA-256 under a label
//! ([`Keys`]). A part is encrypted with AES-256-CTR and has an
//! HMAC-SHA-256 over what is authenticated with it, its encrypted bytes and
//! the length of the former.
//!
//! What it refuses, each by its name: a key that does not open the root
//! header, a changed header, segment or padding, an archive of another
//! length than its root header says (a cut file), the other profiles, and
//! the compressions LZ4 and LZMA. The fuzz target `apple_aea` runs
//! [`fuzzing::one`].
//!
//! Sources. Apple publishes no text of the format. The facts come from
//! public descriptions and from open code under the MIT license, read for
//! facts, nothing copied: `pkg/aea` of blacktop/ipsw, dhinakg/aeota and the
//! crate `aea-tools` 0.1.1. That crate is the only one that reads the
//! format in Rust, and it does not fit: it takes each checksum for
//! SHA-256, knows one LZFSE block kind and no other compression, does not
//! compare the length of the file, and allocates what the file says.

use std::sync::Mutex;

use aes::cipher::{KeyIvInit, StreamCipher};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use super::apfs::Source;
use super::{lzbitmap, lzfse};

// The paths are given because the fuzz target compiles this file by its
// path, where a module's children are looked up beside the file.
#[path = "aea/fuzzing.rs"]
pub mod fuzzing;
#[path = "aea/testing.rs"]
pub mod testing;
#[cfg(test)]
#[path = "aea/tests.rs"]
mod tests;

/// The first bytes of an archive.
pub const MAGIC: &[u8; 4] = b"AEA1";
/// The profile that is read: a symmetric key, no signature.
pub const PROFILE: u32 = 1;
/// The bytes of a key, a salt and a MAC.
pub const KEY: usize = 32;
/// The bytes of the root header.
pub const ROOT: usize = 48;
/// The most authenticated data that is read. The images of 27.3.1 have less
/// than 3 KiB.
pub const MAX_FIELDS: u32 = 1 << 20;
/// The largest segment that is read, since a segment is in memory whole.
pub const MAX_SEGMENT: u32 = 32 << 20;
/// The most segments of one cluster, and of an archive.
pub const MAX_PER_CLUSTER: u32 = 1 << 18;
pub const MAX_SEGMENTS: u64 = 1 << 20;
/// The decoded bytes that the cache keeps, and at least one segment.
const CACHE: usize = 64 << 20;

/// The length of the prologue's fixed start.
const START: usize = 12;
/// The length of what follows the authenticated data in the prologue: the
/// salt, the MAC of the root header, the root header, the first MAC.
const TAIL: usize = KEY + KEY + ROOT + KEY;

/// How the segments are compressed. One that did not get smaller is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    None,
    Lzbitmap,
    Lzfse,
    Lzvn,
    Zlib,
}

impl Compression {
    pub const ALL: [Compression; 5] = [
        Compression::None,
        Compression::Lzbitmap,
        Compression::Lzfse,
        Compression::Lzvn,
        Compression::Zlib,
    ];

    pub fn byte(self) -> u8 {
        match self {
            Compression::None => b'-',
            Compression::Lzbitmap => b'b',
            Compression::Lzfse => b'e',
            Compression::Lzvn => b'f',
            Compression::Zlib => b'z',
        }
    }

    fn of(byte: u8) -> Result<Compression, String> {
        Compression::ALL
            .into_iter()
            .find(|c| c.byte() == byte)
            .ok_or_else(|| {
                let name = match byte {
                    b'4' => "LZ4",
                    b'x' => "LZMA",
                    _ => "an unknown method",
                };
                format!(
                    "the archive is compressed with {name} ({byte:#04x}), which is not read (LZFSE, \
                     LZVN, LZBITMAP, zlib and no compression are)"
                )
            })
    }
}

/// The checksum of a segment's decoded bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checksum {
    None,
    Murmur,
    Sha256,
}

impl Checksum {
    pub const ALL: [Checksum; 3] = [Checksum::None, Checksum::Murmur, Checksum::Sha256];

    fn of(byte: u8) -> Result<Checksum, String> {
        Checksum::ALL
            .get(usize::from(byte))
            .copied()
            .ok_or_else(|| format!("the archive has checksums of the unknown kind {byte}"))
    }

    /// The bytes of one checksum.
    pub fn len(self) -> usize {
        match self {
            Checksum::None => 0,
            Checksum::Murmur => 8,
            Checksum::Sha256 => 32,
        }
    }

    pub fn is_empty(self) -> bool {
        self == Checksum::None
    }

    /// The checksum of `bytes`.
    pub fn sum(self, bytes: &[u8]) -> Vec<u8> {
        match self {
            Checksum::None => Vec::new(),
            Checksum::Murmur => murmur(bytes).to_le_bytes().to_vec(),
            Checksum::Sha256 => Sha256::digest(bytes).to_vec(),
        }
    }
}

/// MurmurHash64A (public domain, Austin Appleby) with the format's seed.
fn murmur(bytes: &[u8]) -> u64 {
    const M: u64 = 0xc6a4_a793_5bd1_e995;
    const SEED: u64 = 0xe223_6fdc_26a5_f6d2;
    let mut h = SEED ^ (bytes.len() as u64).wrapping_mul(M);
    let (words, rest) = bytes.as_chunks::<8>();
    for w in words {
        let k = u64::from_le_bytes(*w).wrapping_mul(M);
        h = (h ^ (k ^ (k >> 47)).wrapping_mul(M)).wrapping_mul(M);
    }
    if !rest.is_empty() {
        for (i, b) in rest.iter().enumerate() {
            h ^= u64::from(*b) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h = (h ^ (h >> 47)).wrapping_mul(M);
    h ^ (h >> 47)
}

/// The MAC key, the cipher key and the first counter block of one part.
struct PartKey([u8; 80]);

impl PartKey {
    /// The key of `from` under `label`.
    fn derive(from: &[u8; KEY], label: &[u8]) -> PartKey {
        let mut out = [0; 80];
        expand(None, from, label, &mut out);
        PartKey(out)
    }

    fn mac(&self) -> Hmac<Sha256> {
        hmac(&self.0[..KEY])
    }

    /// Encrypt or decrypt `bytes` in place.
    fn apply(&self, bytes: &mut [u8]) {
        ctr::Ctr128BE::<aes::Aes256>::new_from_slices(&self.0[KEY..2 * KEY], &self.0[2 * KEY..])
            .expect("the lengths of a key and a counter block")
            .apply_keystream(bytes);
    }
}

fn hmac(key: &[u8]) -> Hmac<Sha256> {
    Hmac::new_from_slice(key).expect("HMAC takes a key of any length")
}

/// HKDF-SHA-256 of `from` with `salt` and `label` into `out`.
fn expand(salt: Option<&[u8]>, from: &[u8], label: &[u8], out: &mut [u8]) {
    Hkdf::<Sha256>::new(salt, from)
        .expand(label, out)
        .expect("a length that HKDF gives");
}

/// `label` with `index` behind it.
fn indexed(label: &[u8], index: u32) -> Vec<u8> {
    [label, &index.to_le_bytes()].concat()
}

/// The keys of an archive, from the one its user holds.
struct Keys([u8; KEY]);

impl Keys {
    /// The main key, for the prologue's second word `word` and its `salt`.
    fn new(key: &[u8; KEY], salt: &[u8], word: u32) -> Keys {
        let mut main = [0; KEY];
        expand(Some(salt), key, &indexed(b"AEA_AMK", word), &mut main);
        Keys(main)
    }

    fn root(&self) -> PartKey {
        PartKey::derive(&self.0, b"AEA_RHEK")
    }

    fn cluster(&self, index: u32) -> [u8; KEY] {
        let mut out = [0; KEY];
        expand(None, &self.0, &indexed(b"AEA_CK", index), &mut out);
        out
    }

    fn padding(&self) -> [u8; KEY] {
        let mut out = [0; KEY];
        expand(None, &self.0, b"AEA_PAK", &mut out);
        out
    }
}

/// The key of the segment headers of the cluster with the key `cluster`.
fn header_key(cluster: &[u8; KEY]) -> PartKey {
    PartKey::derive(cluster, b"AEA_CHEK")
}

/// The key of the segment `index` of the cluster with the key `cluster`.
fn segment_key(cluster: &[u8; KEY], index: u32) -> PartKey {
    PartKey::derive(cluster, &indexed(b"AEA_SK", index))
}

/// The MAC under `key` of `bytes`, with `with` authenticated beside them.
fn mac_of(key: &PartKey, with: &[&[u8]], bytes: &[u8]) -> Hmac<Sha256> {
    let mut mac = key.mac();
    let mut len = 0u64;
    for w in with {
        mac.update(w);
        len += w.len() as u64;
    }
    mac.update(bytes);
    mac.update(&len.to_le_bytes());
    mac
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// Whether `src` opens with the magic of an archive.
pub fn is_aea(src: &dyn Source) -> Result<bool, String> {
    let mut magic = [0; MAGIC.len()];
    if src.size() < magic.len() as u64 {
        return Ok(false);
    }
    src.read_at(0, &mut magic)?;
    Ok(&magic == MAGIC)
}

fn cut(size: u64, want: u64, what: &str) -> String {
    format!("the archive is cut: it has {size} bytes, and {what} ends at byte {want}")
}

/// The second word of the prologue of `src` and its authenticated data.
fn authenticated(src: &dyn Source) -> Result<(u32, Vec<u8>), String> {
    let size = src.size();
    if size < START as u64 {
        return Err(cut(size, START as u64, "the start of its prologue"));
    }
    let mut start = [0; START];
    src.read_at(0, &mut start)?;
    if &start[..4] != MAGIC {
        return Err("the file is no Apple Encrypted Archive (`AEA1`)".into());
    }
    let word = u32_at(&start, 4);
    if word & 0xff_ffff != PROFILE {
        return Err(format!(
            "the archive is of the profile {}, and the reader reads {PROFILE} (a symmetric key, no \
             signature)",
            word & 0xff_ffff
        ));
    }
    let len = u32_at(&start, 8);
    if len > MAX_FIELDS {
        return Err(format!(
            "the archive has {len} bytes of authenticated data, more than {MAX_FIELDS}"
        ));
    }
    let end = (START + TAIL) as u64 + u64::from(len);
    if size < end {
        return Err(cut(size, end, "its prologue"));
    }
    let mut data = vec![0; len as usize];
    src.read_at(START as u64, &mut data)?;
    Ok((word, data))
}

/// The fields of the authenticated data of `src`, each a name and a value:
/// the restore image says in them where the key of the archive comes from.
/// They are read without a key, so nothing has authenticated them yet.
pub fn fields(src: &dyn Source) -> Result<Vec<(String, Vec<u8>)>, String> {
    let (_, data) = authenticated(src)?;
    let mut rest = data.as_slice();
    let mut out = Vec::new();
    while !rest.is_empty() {
        let bad = || format!("field {} of the authenticated data is malformed", out.len());
        let len = rest.get(..4).map(|b| u32_at(b, 0) as usize);
        let field = len.and_then(|n| rest.get(4..n)).ok_or_else(bad)?;
        let end = field.iter().position(|b| *b == 0).ok_or_else(bad)?;
        let name = std::str::from_utf8(&field[..end]).map_err(|_| bad())?;
        out.push((name.to_string(), field[end + 1..].to_vec()));
        rest = &rest[4 + field.len()..];
    }
    Ok(out)
}

/// The root header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Root {
    /// The size of the file inside.
    pub size: u64,
    /// The size of the archive.
    pub archive: u64,
    pub segment: u32,
    pub per_cluster: u32,
    pub compression: Compression,
    pub checksum: Checksum,
}

impl Root {
    /// The root header in the decrypted `bytes` of an archive of `size`
    /// bytes.
    fn read(bytes: &[u8; ROOT], size: u64) -> Result<Root, String> {
        let root = Root {
            size: u64_at(bytes, 0),
            archive: u64_at(bytes, 8),
            segment: u32_at(bytes, 16),
            per_cluster: u32_at(bytes, 20),
            compression: Compression::of(bytes[24])?,
            checksum: Checksum::of(bytes[25])?,
        };
        if root.segment == 0 || root.segment > MAX_SEGMENT {
            return Err(format!(
                "a segment has {} bytes, and the reader takes 1 to {MAX_SEGMENT}",
                root.segment
            ));
        }
        if root.per_cluster == 0 || root.per_cluster > MAX_PER_CLUSTER {
            return Err(format!(
                "a cluster has {} segments, and the reader takes 1 to {MAX_PER_CLUSTER}",
                root.per_cluster
            ));
        }
        let segments = root.size.div_ceil(u64::from(root.segment));
        if segments > MAX_SEGMENTS {
            return Err(format!(
                "the archive has {segments} segments, more than {MAX_SEGMENTS}"
            ));
        }
        if size < root.archive {
            return Err(cut(size, root.archive, "the archive"));
        }
        if size > root.archive {
            return Err(format!(
                "the file has {size} bytes, and the archive in it {}",
                root.archive
            ));
        }
        Ok(root)
    }
}

/// One segment: where it is in the archive, and what authenticates it.
struct Segment {
    offset: u64,
    /// Its bytes in the archive, and decoded.
    stored: u32,
    size: u32,
    mac: [u8; KEY],
    checksum: Vec<u8>,
}

/// The file inside an archive.
pub struct Aea<'a> {
    src: &'a dyn Source,
    pub root: Root,
    clusters: Vec<[u8; KEY]>,
    segments: Vec<Segment>,
    /// Decoded segments by their index, the last read one at the end.
    cache: Mutex<Vec<(usize, Vec<u8>)>>,
}

impl<'a> Aea<'a> {
    /// Open the archive `src` with its `key`: the prologue, every cluster
    /// header and the padding are read and authenticated, and no segment.
    pub fn open(src: &'a dyn Source, key: &[u8; KEY]) -> Result<Aea<'a>, String> {
        let (word, data) = authenticated(src)?;
        let mut at = (START + data.len()) as u64;
        let mut tail = [0; TAIL];
        src.read_at(at, &mut tail)?;
        at += TAIL as u64;
        let (salt, rest) = tail.split_at(KEY);
        let (root_mac, rest) = rest.split_at(KEY);
        let (header, first) = rest.split_at(ROOT);
        let keys = Keys::new(key, salt, word);
        let root_key = keys.root();
        mac_of(&root_key, &[first, &data], header)
            .verify_slice(root_mac)
            .map_err(|_| {
                "the key does not open the archive, or its prologue was changed: the MAC of the \
                 root header differs"
            })?;
        let mut header: [u8; ROOT] = header.try_into().unwrap();
        root_key.apply(&mut header);
        let root = Root::read(&header, src.size())?;

        let mut next: [u8; KEY] = first.try_into().unwrap();
        let entry = 8 + root.checksum.len();
        let entries = entry * root.per_cluster as usize;
        let mut clusters = Vec::new();
        let mut segments = Vec::new();
        let mut left = root.size;
        let mut block = vec![0; entries + KEY + KEY * root.per_cluster as usize];
        while left > 0 {
            let index = clusters.len();
            let name = |what: &str| format!("the header of cluster {index}: {what}");
            let body = at + block.len() as u64;
            if body > root.archive {
                return Err(name("it runs past the end of the archive"));
            }
            src.read_at(at, &mut block)?;
            let cluster = keys.cluster(index as u32);
            let key = header_key(&cluster);
            let (table, macs) = block.split_at_mut(entries);
            mac_of(&key, &[macs], table)
                .verify_slice(&next)
                .map_err(|_| name("it was changed, its MAC differs"))?;
            key.apply(table);
            next.copy_from_slice(&macs[..KEY]);
            at = body;
            for (i, (e, mac)) in table
                .chunks_exact(entry)
                .zip(macs[KEY..].as_chunks::<KEY>().0)
                .enumerate()
            {
                let (size, stored) = (u32_at(e, 0), u32_at(e, 4));
                let want = left.min(u64::from(root.segment));
                if u64::from(size) != want {
                    return Err(name(&format!(
                        "segment {i} has {size} bytes, where {want} are left for it"
                    )));
                }
                if stored > size || (stored == 0) != (size == 0) {
                    return Err(name(&format!(
                        "segment {i} of {size} bytes has {stored} in the archive"
                    )));
                }
                if size == 0 {
                    continue;
                }
                let offset = at;
                at += u64::from(stored);
                if at > root.archive {
                    return Err(name(&format!(
                        "segment {i} runs past the end of the archive"
                    )));
                }
                left -= want;
                segments.push(Segment {
                    offset,
                    stored,
                    size,
                    mac: *mac,
                    checksum: e[8..].to_vec(),
                });
            }
            clusters.push(cluster);
        }
        check_padding(src, at, &keys, &next)?;
        Ok(Aea {
            src,
            root,
            clusters,
            segments,
            cache: Mutex::default(),
        })
    }

    /// Authenticate and decode the segment `index`.
    fn decode(&self, index: usize) -> Result<Vec<u8>, String> {
        let s = &self.segments[index];
        let per = self.root.per_cluster as usize;
        let (cluster, i) = (index / per, index % per);
        let name = |what: &str| format!("segment {i} of cluster {cluster}: {what}");
        let mut bytes = vec![0; s.stored as usize];
        self.src.read_at(s.offset, &mut bytes)?;
        let key = segment_key(&self.clusters[cluster], i as u32);
        mac_of(&key, &[], &bytes)
            .verify_slice(&s.mac)
            .map_err(|_| name("it was changed, its MAC differs"))?;
        key.apply(&mut bytes);
        let want = s.size as usize;
        if s.stored != s.size {
            bytes = match self.root.compression {
                Compression::None => {
                    Err("it is shorter, and the archive has no compression".into())
                }
                Compression::Lzbitmap => lzbitmap::decode(&bytes, want),
                Compression::Lzfse => lzfse::decode(&bytes, want),
                Compression::Lzvn => lzfse::lzvn(&bytes, want),
                Compression::Zlib => {
                    use std::io::Read;
                    let mut out = Vec::with_capacity(want);
                    flate2::read::ZlibDecoder::new(bytes.as_slice())
                        .take(want as u64 + 1)
                        .read_to_end(&mut out)
                        .map(|_| out)
                        .map_err(|e| format!("zlib: {e}"))
                }
            }
            .map_err(|e| name(&e))?;
        }
        if bytes.len() != want {
            return Err(name(&format!(
                "it decodes to {} bytes, not its {want}",
                bytes.len()
            )));
        }
        if self.root.checksum.sum(&bytes) != s.checksum {
            return Err(name("its checksum differs"));
        }
        Ok(bytes)
    }
}

/// Authenticate the padding of `src` from `at` with its MAC `want`.
fn check_padding(
    src: &dyn Source,
    mut at: u64,
    keys: &Keys,
    want: &[u8; KEY],
) -> Result<(), String> {
    if at == src.size() {
        return Ok(());
    }
    let mut mac = hmac(&keys.padding());
    let mut buf = vec![0; 1 << 20];
    while at < src.size() {
        let take = (src.size() - at).min(buf.len() as u64) as usize;
        src.read_at(at, &mut buf[..take])?;
        mac.update(&buf[..take]);
        at += take as u64;
    }
    mac.verify_slice(want)
        .map_err(|_| "the padding of the archive was changed: its MAC differs".into())
}

impl Source for Aea<'_> {
    fn size(&self) -> u64 {
        self.root.size
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        let end = offset.checked_add(buf.len() as u64);
        if end.is_none_or(|e| e > self.root.size) {
            return Err(format!(
                "the file in the archive ends at byte {}, and a read asks for {} bytes at {offset}",
                self.root.size,
                buf.len()
            ));
        }
        let segment = u64::from(self.root.segment);
        let keep = (CACHE / segment as usize).max(1);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let index = (at / segment) as usize;
            let entry = match cache.iter().position(|e| e.0 == index) {
                Some(i) => cache.remove(i),
                None => {
                    let decoded = self.decode(index)?;
                    if cache.len() >= keep {
                        cache.remove(0);
                    }
                    (index, decoded)
                }
            };
            let from = &entry.1[(at % segment) as usize..];
            let take = from.len().min(buf.len() - done);
            buf[done..done + take].copy_from_slice(&from[..take]);
            done += take;
            cache.push(entry);
        }
        Ok(())
    }
}
