//! A reader of UDIF disk images (phase macos-m1, card MC12-u, MU18): the
//! `OS` member of the restore image, which holds the GPT disk with the
//! system volume, is one (`MC2-REPORT.md`). [`Udif`] is the disk inside as
//! a [`Source`]: each read finds the chunks it covers and decodes them, so
//! an image of 7 GB is never read whole into memory, and a cache of a few
//! decoded chunks keeps a walk of nearby blocks from decoding one chunk
//! again and again.
//!
//! The layout, all words big-endian:
//!
//! - **the trailer** (`koly`), the last 512 bytes of the file: its version
//!   (4), its length (512), the data fork's offset and length, the XML
//!   property list's offset and length, the segment number and count, and
//!   the disk's sector count. The image is one segment.
//! - **the property list**, XML: under the key `resource-fork`, the array
//!   `blkx`, a dictionary for each part of the disk with its `Name` and its
//!   `Data`, base64 of a block table.
//! - **a block table** (`mish`, version 1): the first sector of its part and
//!   its count, an offset into the data fork, and its chunks, 40 bytes each:
//!   the kind, a comment word, the first sector relative to the table's,
//!   the sector count, the offset of its bytes in the data fork, their
//!   length. A table ends with a chunk of the kind `0xffffffff`.
//!
//! The chunk kinds built ([`Kind`]): zero fill (`0`), raw (`1`), ignored
//! sectors, read as zeros (`2`), zlib (`0x80000005`) and LZFSE
//! (`0x80000007`, [`super::lzfse`]); a comment (`0x7ffffffe`) is skipped.
//! ADC (`0x80000004`), bzip2 (`0x80000006`) and LZMA (`0x80000008`) are
//! refused by name, and any other kind by its number.
//!
//! The reader parses a file from outside the repository, so every length
//! and offset is checked before it is used: the trailer, the property list
//! and the data fork lie in the file and do not overlap the trailer; the
//! chunks of every table run one after another from its first sector, the
//! tables cover the disk's sectors once each with no gap, a raw chunk's
//! length is its sectors' bytes, every chunk's bytes lie in the data fork,
//! and a decoded chunk is exactly its sectors' bytes, at most
//! [`MAX_DECODED`]. The fuzz target `apple_udif` runs [`fuzzing::one`].
//!
//! Sources. Apple publishes no text of UDIF. The facts F1 to F7 of
//! [`FACTS`] come from public descriptions of the format (*from memory*);
//! no open implementation was read for this card. The real image settled
//! the rest on helios (`hv/docs/plans/phase-macos-m1/DESIGN.md`, MC12-u):
//! its chunk kinds, where a chunk's sector and offset count from, and that
//! the checker of MC12a accepts the container the reader gives.

use std::sync::Mutex;

use super::apfs::Source;
use super::lzfse;

// The paths are given because the fuzz target compiles this file by its
// path, where a module's children are looked up beside the file.
#[path = "udif/fuzzing.rs"]
pub mod fuzzing;
#[path = "udif/testing.rs"]
pub mod testing;
#[cfg(test)]
#[path = "udif/tests.rs"]
mod tests;

/// Where each fact of the format comes from.
pub const FACTS: &[&str] = &[
    "F1 the trailer: the last 512 bytes of the image, opened by `koly`, its words big-endian: version at 4, length at 8, flags at 12, the running data fork offset at 16, the data fork's offset at 24 and length at 32, the resource fork's offset at 40 and length at 48, the segment number at 56 and count at 60, the segment identifier at 64, the data checksum at 80, the property list's offset at 216 and length at 224, the master checksum at 352, the image variant at 488 and the sector count at 492 (public descriptions of UDIF, from memory; the real image has version 4, one segment and a sector count equal to the sum of its tables')",
    "F2 the property list: XML, the key `resource-fork` holding the array `blkx` of dictionaries with `Name` and `Data`, base64 of a block table (from memory; the real image has seven tables)",
    "F3 the block table: `mish`, version 1, the first sector at 8, the sector count at 16, the data offset at 24, the buffers needed at 32, the descriptor count at 36, a checksum at 64, the chunk count at 200 and the chunks from 204, 40 bytes each (from memory)",
    "F4 a chunk: the kind at 0, a comment word at 4, the first sector at 8, the sector count at 16, the offset of its bytes at 24 and their length at 32 (from memory); on the real image the first sector counts from the table's first sector and the offset from the data fork's start plus the table's data offset (0 on all seven tables)",
    "F5 the kinds: 0 zero fill, 1 raw, 2 ignored (read as zeros), 0x80000004 ADC, 0x80000005 zlib, 0x80000006 bzip2, 0x80000007 LZFSE, 0x80000008 LZMA, 0x7ffffffe a comment, 0xffffffff the end of a table (from memory); the real image uses LZFSE (8,113 chunks), raw (167) and ignored (4)",
    "F6 a sector is 512 bytes (from memory; the real image's GPT is of 512-byte sectors)",
    "F7 a chunk's compressed bytes are one zlib stream or one LZFSE stream that decodes to the chunk's sectors (from memory; every LZFSE chunk of the real image does)",
];

/// The bytes of a sector (F6).
pub const SECTOR: u64 = 512;
/// The length of the trailer (F1).
pub const TRAILER: u64 = 512;
/// The most bytes a compressed chunk decodes to: the real image's are of
/// 1 MiB at most.
pub const MAX_DECODED: u64 = 32 << 20;
/// The most bytes of a compressed chunk's input.
pub const MAX_COMPRESSED: u64 = 2 * MAX_DECODED;
/// The longest property list read: the real image's has 501,228 bytes.
pub const MAX_XML: u64 = 16 << 20;
/// The most decoded bytes the cache keeps.
pub const CACHE: usize = 64 << 20;

/// The kinds of a chunk (F5).
pub const ZERO: u32 = 0;
pub const RAW: u32 = 1;
pub const IGNORE: u32 = 2;
pub const ADC: u32 = 0x8000_0004;
pub const ZLIB: u32 = 0x8000_0005;
pub const BZIP2: u32 = 0x8000_0006;
pub const LZFSE: u32 = 0x8000_0007;
pub const LZMA: u32 = 0x8000_0008;
pub const COMMENT: u32 = 0x7fff_fffe;
pub const END: u32 = 0xffff_ffff;

/// A kind of chunk the reader reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Zero,
    Raw,
    Ignore,
    Zlib,
    Lzfse,
}

impl Kind {
    /// The kind of `word`, or its refusal by name.
    pub fn of(word: u32) -> Result<Kind, String> {
        Ok(match word {
            ZERO => Kind::Zero,
            RAW => Kind::Raw,
            IGNORE => Kind::Ignore,
            ZLIB => Kind::Zlib,
            LZFSE => Kind::Lzfse,
            ADC => return Err(not_built("ADC", word)),
            BZIP2 => return Err(not_built("bzip2", word)),
            LZMA => return Err(not_built("LZMA", word)),
            _ => return Err(format!("a chunk of the unknown kind {word:#010x}")),
        })
    }

    /// The word of the kind (F5).
    pub fn word(self) -> u32 {
        match self {
            Kind::Zero => ZERO,
            Kind::Raw => RAW,
            Kind::Ignore => IGNORE,
            Kind::Zlib => ZLIB,
            Kind::Lzfse => LZFSE,
        }
    }

    fn compressed(self) -> bool {
        matches!(self, Kind::Zlib | Kind::Lzfse)
    }
}

fn not_built(name: &str, word: u32) -> String {
    format!(
        "a chunk compressed with {name} ({word:#010x}), which the UDIF reader does not read \
         (it reads zero fill, raw, ignored, zlib and LZFSE chunks)"
    )
}

/// The trailer of an image (F1), as far as the reader uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trailer {
    pub version: u32,
    pub data_offset: u64,
    pub data_len: u64,
    pub resource_len: u64,
    pub segment: u32,
    pub segments: u32,
    pub xml_offset: u64,
    pub xml_len: u64,
    pub sectors: u64,
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

/// Whether `src` ends in a UDIF trailer.
pub fn is_udif(src: &dyn Source) -> Result<bool, String> {
    let size = src.size();
    if size < TRAILER {
        return Ok(false);
    }
    let mut magic = [0u8; 4];
    src.read_at(size - TRAILER, &mut magic)?;
    Ok(&magic == b"koly")
}

/// Read and check the trailer of `src`.
pub fn trailer(src: &dyn Source) -> Result<Trailer, String> {
    let size = src.size();
    if size < TRAILER {
        return Err(format!(
            "the image has {size} bytes, fewer than its trailer's {TRAILER}"
        ));
    }
    let end = size - TRAILER;
    let mut k = [0u8; TRAILER as usize];
    src.read_at(end, &mut k)?;
    if &k[..4] != b"koly" {
        return Err("the image does not end in a UDIF trailer (`koly`)".into());
    }
    let t = Trailer {
        version: be32(&k, 4),
        data_offset: be64(&k, 24),
        data_len: be64(&k, 32),
        resource_len: be64(&k, 48),
        segment: be32(&k, 56),
        segments: be32(&k, 60),
        xml_offset: be64(&k, 216),
        xml_len: be64(&k, 224),
        sectors: be64(&k, 492),
    };
    if t.version != 4 {
        return Err(format!(
            "the trailer is of version {}, and the reader reads version 4",
            t.version
        ));
    }
    let len = be32(&k, 8);
    if u64::from(len) != TRAILER {
        return Err(format!(
            "the trailer says it has {len} bytes, not {TRAILER}"
        ));
    }
    if t.segments > 1 || t.segment > 1 {
        return Err(format!(
            "the image is segment {} of {}, and the reader reads an image of one segment",
            t.segment, t.segments
        ));
    }
    if t.xml_len == 0 {
        return Err(if t.resource_len != 0 {
            "the image keeps its block tables in a resource fork and has no XML property list, \
             a form the reader does not read"
                .into()
        } else {
            "the image has no property list".into()
        });
    }
    if t.xml_len > MAX_XML {
        return Err(format!(
            "the property list has {} bytes, more than the {MAX_XML} the reader takes",
            t.xml_len
        ));
    }
    let within = |what: &str, offset: u64, len: u64| -> Result<(), String> {
        match offset.checked_add(len) {
            Some(e) if e <= end => Ok(()),
            _ => Err(format!(
                "the {what} (bytes {offset} and {len} on) runs past the trailer at byte {end}"
            )),
        }
    };
    within("data fork", t.data_offset, t.data_len)?;
    within("property list", t.xml_offset, t.xml_len)?;
    if t.sectors.checked_mul(SECTOR).is_none() {
        return Err(format!("the disk's sector count {} overflows", t.sectors));
    }
    Ok(t)
}

/// One chunk of the disk, as the reader keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// The first sector of the chunk on the disk, and its count.
    pub sector: u64,
    pub sectors: u64,
    pub kind: Kind,
    /// Where its bytes are in the image, and their length.
    pub offset: u64,
    pub len: u64,
}

impl Run {
    fn start(&self) -> u64 {
        self.sector * SECTOR
    }

    fn bytes(&self) -> u64 {
        self.sectors * SECTOR
    }
}

/// One block table (F3): its part's name and its first sector and count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub sector: u64,
    pub sectors: u64,
    /// The chunks it holds, comments and its end not counted.
    pub chunks: usize,
}

/// The texts between `open` and `close` that follow `from` in `text`, with
/// the offset after the close.
fn between<'t>(text: &'t str, from: usize, open: &str, close: &str) -> Option<(&'t str, usize)> {
    let start = from + text.get(from..)?.find(open)? + open.len();
    let len = text.get(start..)?.find(close)?;
    Some((&text[start..start + len], start + len + close.len()))
}

/// Skip ASCII white space in `text` from `at`.
fn skip_space(text: &str, mut at: usize) -> usize {
    let b = text.as_bytes();
    while at < b.len() && b[at].is_ascii_whitespace() {
        at += 1;
    }
    at
}

/// The value of `<key>name</key>` in `dict`, given its element `tag`
/// (`string`, `data`), when the key is there.
fn value<'t>(dict: &'t str, name: &str, tag: &str) -> Result<Option<&'t str>, String> {
    let key = format!("<key>{name}</key>");
    let Some(at) = dict.find(&key) else {
        return Ok(None);
    };
    let at = skip_space(dict, at + key.len());
    let open = format!("<{tag}>");
    if !dict[at..].starts_with(&open) {
        return Err(format!("the key {name} is not followed by a <{tag}>"));
    }
    let close = format!("</{tag}>");
    let (v, _) = between(dict, at, &open, &close)
        .ok_or_else(|| format!("the <{tag}> of the key {name} is not closed"))?;
    Ok(Some(v))
}

/// Decode base64 with white space between the characters, refusing any
/// other character and a padding in the wrong place.
pub fn base64(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    let mut pad = 0;
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                continue;
            }
            c if c.is_ascii_whitespace() => continue,
            c => return Err(format!("a byte {c:#04x} in base64 data")),
        };
        if pad > 0 {
            return Err("base64 data goes on after its padding".into());
        }
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if pad > 2 || bits >= 6 {
        return Err("base64 data has a bad end".into());
    }
    Ok(out)
}

/// The block tables of the property list `xml`: each table's name and
/// bytes (F2).
pub fn tables(xml: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let fork = xml
        .find("<key>resource-fork</key>")
        .ok_or("the property list has no key resource-fork")?;
    let blkx = fork
        + xml[fork..]
            .find("<key>blkx</key>")
            .ok_or("the resource fork of the property list has no key blkx")?;
    let at = skip_space(xml, blkx + "<key>blkx</key>".len());
    if !xml[at..].starts_with("<array>") {
        return Err("the key blkx is not followed by an <array>".into());
    }
    let (array, _) =
        between(xml, at, "<array>", "</array>").ok_or("the array of blkx is not closed")?;
    let mut out = Vec::new();
    let mut from = 0;
    while let Some((dict, next)) = between(array, from, "<dict>", "</dict>") {
        let index = out.len();
        let name = value(dict, "Name", "string")?
            .or(value(dict, "CFName", "string")?)
            .map_or_else(|| format!("#{index}"), str::to_string);
        let data = value(dict, "Data", "data")?
            .ok_or_else(|| format!("the blkx entry {name:?} has no Data"))?;
        out.push((name, base64(data)?));
        from = next;
    }
    if out.is_empty() {
        return Err("the array of blkx holds no table".into());
    }
    Ok(out)
}

/// The chunks of one block table `bytes` (F3, F4), named `name`, for an
/// image whose data fork is `fork` (its offset and length) and whose disk
/// has `disk` sectors.
pub fn table_runs(
    name: &str,
    bytes: &[u8],
    fork: (u64, u64),
    disk: u64,
) -> Result<(Table, Vec<Run>), String> {
    let at = |what: &str| format!("the blkx table {name:?}: {what}");
    if bytes.len() < 204 {
        return Err(at(&format!(
            "{} bytes, fewer than its header's 204",
            bytes.len()
        )));
    }
    if &bytes[..4] != b"mish" {
        return Err(at("it does not open with `mish`"));
    }
    let version = be32(bytes, 4);
    if version != 1 {
        return Err(at(&format!("version {version}, and the reader reads 1")));
    }
    let first = be64(bytes, 8);
    let count = be64(bytes, 16);
    let data = be64(bytes, 24);
    let chunks = be32(bytes, 200) as usize;
    let want = chunks
        .checked_mul(40)
        .and_then(|n| n.checked_add(204))
        .filter(|n| *n == bytes.len());
    if want.is_none() {
        return Err(at(&format!(
            "{chunks} chunks in {} bytes, which hold {}",
            bytes.len(),
            (bytes.len() - 204) / 40
        )));
    }
    match first.checked_add(count) {
        Some(e) if e <= disk => {}
        _ => {
            return Err(at(&format!(
                "sectors {first} and {count} on, past the disk's {disk}"
            )));
        }
    }
    let base = fork
        .0
        .checked_add(data)
        .ok_or_else(|| at("its data offset overflows"))?;
    let fork_end = fork.0 + fork.1;
    let mut runs = Vec::new();
    let mut next = 0u64;
    let mut ended = false;
    for i in 0..chunks {
        let c = &bytes[204 + 40 * i..244 + 40 * i];
        let word = be32(c, 0);
        let (sector, sectors, offset, len) = (be64(c, 8), be64(c, 16), be64(c, 24), be64(c, 32));
        let chunk = |what: &str| at(&format!("chunk {i}: {what}"));
        if ended {
            return Err(chunk("it follows the table's end"));
        }
        if word == COMMENT {
            continue;
        }
        if sector != next {
            return Err(chunk(&format!(
                "it starts at sector {sector}, and the chunk before it ends at {next}"
            )));
        }
        if word == END {
            ended = true;
            continue;
        }
        let kind = Kind::of(word).map_err(|e| chunk(&e))?;
        next = sector
            .checked_add(sectors)
            .filter(|e| *e <= count)
            .ok_or_else(|| {
                chunk(&format!(
                    "sectors {sector} and {sectors} on, past the table's {count}"
                ))
            })?;
        if sectors == 0 {
            return Err(chunk("it has no sectors"));
        }
        let bytes_of = sectors * SECTOR;
        let offset = match kind {
            Kind::Zero | Kind::Ignore => 0,
            _ => {
                if kind == Kind::Raw && len != bytes_of {
                    return Err(chunk(&format!(
                        "a raw chunk of {sectors} sectors has {len} bytes"
                    )));
                }
                if kind.compressed() {
                    if bytes_of > MAX_DECODED {
                        return Err(chunk(&format!(
                            "a compressed chunk of {bytes_of} bytes, more than the {MAX_DECODED} \
                             the reader decodes at once"
                        )));
                    }
                    if len == 0 || len > MAX_COMPRESSED {
                        return Err(chunk(&format!("a compressed chunk of {len} bytes")));
                    }
                }
                let start = base
                    .checked_add(offset)
                    .ok_or_else(|| chunk("its offset overflows"))?;
                match start.checked_add(len) {
                    Some(e) if start >= fork.0 && e <= fork_end => start,
                    _ => {
                        return Err(chunk(&format!(
                            "bytes {start} and {len} on, outside the data fork (bytes {} to {fork_end})",
                            fork.0
                        )));
                    }
                }
            }
        };
        runs.push(Run {
            sector: first + sector,
            sectors,
            kind,
            offset,
            len: if matches!(kind, Kind::Zero | Kind::Ignore) {
                0
            } else {
                len
            },
        });
    }
    if !ended {
        return Err(at("it has no end chunk"));
    }
    if next != count {
        return Err(at(&format!(
            "its chunks cover {next} of its {count} sectors"
        )));
    }
    let table = Table {
        name: name.to_string(),
        sector: first,
        sectors: count,
        chunks: runs.len(),
    };
    Ok((table, runs))
}

/// The decoded chunks the reader keeps: the run's index, its bytes and when
/// it was last read.
struct Cache {
    entries: Vec<(usize, Vec<u8>, u64)>,
    bytes: usize,
    tick: u64,
}

/// The disk inside a UDIF image.
pub struct Udif<'a> {
    src: &'a dyn Source,
    pub trailer: Trailer,
    pub tables: Vec<Table>,
    runs: Vec<Run>,
    cache: Mutex<Cache>,
}

impl<'a> Udif<'a> {
    /// Open the image `src`: its trailer, its property list and its block
    /// tables, checked. No chunk is decoded until it is read.
    pub fn open(src: &'a dyn Source) -> Result<Udif<'a>, String> {
        let trailer = trailer(src)?;
        let mut xml = vec![0u8; trailer.xml_len as usize];
        src.read_at(trailer.xml_offset, &mut xml)?;
        let xml = String::from_utf8(xml).map_err(|_| "the property list is not UTF-8")?;
        let mut tables = Vec::new();
        let mut runs = Vec::new();
        for (name, bytes) in self::tables(&xml)? {
            let (t, r) = table_runs(
                &name,
                &bytes,
                (trailer.data_offset, trailer.data_len),
                trailer.sectors,
            )?;
            tables.push(t);
            runs.extend(r);
        }
        runs.sort_by_key(|r| r.sector);
        let mut next = 0;
        for r in &runs {
            if r.sector != next {
                return Err(if r.sector < next {
                    format!("two blkx tables both hold sector {}", r.sector)
                } else {
                    format!("no blkx table holds sectors {next} to {}", r.sector - 1)
                });
            }
            next = r.sector + r.sectors;
        }
        if next != trailer.sectors {
            return Err(format!(
                "the blkx tables hold {next} sectors, and the trailer says the disk has {}",
                trailer.sectors
            ));
        }
        Ok(Udif {
            src,
            trailer,
            tables,
            runs,
            cache: Mutex::new(Cache {
                entries: Vec::new(),
                bytes: 0,
                tick: 0,
            }),
        })
    }

    /// The chunks of each kind.
    pub fn kinds(&self) -> Vec<(Kind, usize)> {
        let mut out: Vec<(Kind, usize)> = Vec::new();
        for r in &self.runs {
            match out.iter_mut().find(|(k, _)| *k == r.kind) {
                Some((_, n)) => *n += 1,
                None => out.push((r.kind, 1)),
            }
        }
        out
    }

    /// The decoded bytes of the compressed run `i`, through the cache.
    fn with_decoded<T>(&self, i: usize, f: impl FnOnce(&[u8]) -> T) -> Result<T, String> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.tick += 1;
        let tick = cache.tick;
        if let Some(e) = cache.entries.iter_mut().find(|e| e.0 == i) {
            e.2 = tick;
            return Ok(f(&e.1));
        }
        let decoded = self.decode(i)?;
        while cache.bytes + decoded.len() > CACHE && !cache.entries.is_empty() {
            let oldest = (0..cache.entries.len())
                .min_by_key(|&j| cache.entries[j].2)
                .unwrap();
            let gone = cache.entries.swap_remove(oldest);
            cache.bytes -= gone.1.len();
        }
        let out = f(&decoded);
        cache.bytes += decoded.len();
        cache.entries.push((i, decoded, tick));
        Ok(out)
    }

    /// Decode the compressed run `i` (F7).
    fn decode(&self, i: usize) -> Result<Vec<u8>, String> {
        let r = self.runs[i];
        let mut input = vec![0u8; r.len as usize];
        self.src.read_at(r.offset, &mut input)?;
        let want = r.bytes() as usize;
        let name = |e: &str| format!("the chunk at sector {} ({:?}): {e}", r.sector, r.kind);
        let out = match r.kind {
            Kind::Zlib => {
                use std::io::Read;
                let mut out = Vec::with_capacity(want);
                flate2::read::ZlibDecoder::new(input.as_slice())
                    .take(want as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| name(&format!("zlib: {e}")))?;
                out
            }
            Kind::Lzfse => lzfse::decode(&input, want).map_err(|e| name(&e))?,
            _ => unreachable!("only compressed runs are decoded"),
        };
        if out.len() != want {
            return Err(name(&format!(
                "it decodes to {} bytes, not its sectors' {want}",
                out.len()
            )));
        }
        Ok(out)
    }

    /// The index of the run that holds byte `at` of the disk.
    fn run_at(&self, at: u64) -> usize {
        self.runs.partition_point(|r| r.start() + r.bytes() <= at)
    }
}

impl Source for Udif<'_> {
    fn size(&self) -> u64 {
        self.trailer.sectors * SECTOR
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        match offset.checked_add(buf.len() as u64) {
            Some(e) if e <= self.size() => {}
            _ => {
                return Err(format!(
                    "the disk in the UDIF image ends at byte {} and a read asks for bytes {offset} to {}",
                    self.size(),
                    offset as u128 + buf.len() as u128
                ));
            }
        }
        let mut done = 0usize;
        while done < buf.len() {
            let at = offset + done as u64;
            let i = self.run_at(at);
            let r = self.runs[i];
            let within = at - r.start();
            let take = ((r.bytes() - within) as usize).min(buf.len() - done);
            let out = &mut buf[done..done + take];
            match r.kind {
                Kind::Zero | Kind::Ignore => out.fill(0),
                Kind::Raw => self.src.read_at(r.offset + within, out)?,
                Kind::Zlib | Kind::Lzfse => self.with_decoded(i, |d| {
                    out.copy_from_slice(&d[within as usize..within as usize + take]);
                })?,
            }
            done += take;
        }
        Ok(())
    }
}
