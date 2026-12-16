//! The vmstate stream format: a header, keyed sections, then RAM.
//!
//! ```text
//! header:   u32 magic "VLHV" | u16 major | u16 minor |
//!           u8 run state (0 paused, 1 running, 2 suspended) |
//!           u16 len + vmlab-hv version | u16 len + machine digest |
//!           u32 section count
//! section:  u16 id len | id bytes | u64 body len | body
//! RAM:      u32 region count |
//!           per region: u64 base | u64 len, then records until covered:
//!             tag 0: u64 pages    (that many all-zero pages)
//!             tag 1: u64 pages | pages * 4096 bytes
//! ```
//!
//! All integers are little-endian. RAM is last and self-delimiting so it can
//! stream: pages are examined one at a time and all-zero pages collapse
//! into run markers, so a fresh machine costs kilobytes, not its RAM size.

// The path is given because the fuzz target compiles this file by its path,
// where a module's children are looked up beside the file.
#[doc(hidden)]
#[path = "format/fuzzing.rs"]
pub mod fuzzing;

/// Stream magic: `"VLHV"`.
pub const MAGIC: u32 = 0x564C_4856;

/// Device-state format version this build writes. A different major version
/// refuses to restore; minors are best effort before 1.0 compatibility
/// freezes (D32).
pub const DEVICE_STATE_MAJOR_VERSION: u16 = 1;
pub const DEVICE_STATE_MINOR_VERSION: u16 = 0;

/// RAM page granularity of the run-length coding.
pub const PAGE_SIZE: u64 = 4096;

/// Most pages one data record buffers before it is flushed (1 MiB).
pub const MAX_DATA_PAGES: u64 = 256;

/// Run states as recorded in the header.
pub const RUN_PAUSED: u8 = 0;
pub const RUN_RUNNING: u8 = 1;
pub const RUN_SUSPENDED: u8 = 2;

/// What the header says, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub major: u16,
    pub minor: u16,
    pub run_state: u8,
    pub hv_version: String,
    pub digest: [u8; 32],
    pub section_count: u32,
}

/// Why a stream cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// The magic or structure is not a vmlab-hv vmstate stream at all.
    #[error("not a vmlab-hv snapshot stream: {0}")]
    NotVmstate(String),
    /// The device-state major version differs; both are named.
    #[error(
        "snapshot device-state version {saved_major}.{saved_minor} is not compatible with this vmlab-hv ({DEVICE_STATE_MAJOR_VERSION}.{DEVICE_STATE_MINOR_VERSION})"
    )]
    VersionMismatch { saved_major: u16, saved_minor: u16 },
    /// The machine-description digest differs; both are named.
    #[error("machine description digest {saved} does not match this machine ({current})")]
    DigestMismatch { saved: String, current: String },
    /// The stream is structurally broken.
    #[error("corrupt vmstate stream: {0}")]
    Corrupt(String),
}

/// Hex, without a dependency for thirty-two bytes.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

// ---- encoding helpers -------------------------------------------------

pub(crate) fn push_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}

pub(crate) fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn push_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub(crate) fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    push_u16(out, bytes.len() as u16);
    out.extend_from_slice(bytes);
}

/// A checked little-endian reader over a byte slice.
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, pos: 0 }
    }

    pub fn take(&mut self, len: usize) -> Result<&'a [u8], FormatError> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| FormatError::Corrupt("stream ends early".into()))?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub fn u8(&mut self) -> Result<u8, FormatError> {
        Ok(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Result<u16, FormatError> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes(s.try_into().expect("2 bytes")))
    }

    pub fn u32(&mut self) -> Result<u32, FormatError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes(s.try_into().expect("4 bytes")))
    }

    pub fn u64(&mut self) -> Result<u64, FormatError> {
        let s = self.take(8)?;
        Ok(u64::from_le_bytes(s.try_into().expect("8 bytes")))
    }

    pub fn done(&self) -> bool {
        self.pos == self.bytes.len()
    }

    pub fn remaining(&self) -> &'a [u8] {
        &self.bytes[self.pos..]
    }
}

/// Encode the header and every section. RAM is appended by the caller
/// through [`RamEncoder`].
pub fn encode_header_sections(
    run_state: u8,
    hv_version: &str,
    digest: &[u8; 32],
    sections: &[(String, Vec<u8>)],
) -> Vec<u8> {
    let mut out = Vec::new();
    push_u32(&mut out, MAGIC);
    push_u16(&mut out, DEVICE_STATE_MAJOR_VERSION);
    push_u16(&mut out, DEVICE_STATE_MINOR_VERSION);
    push_u8(&mut out, run_state);
    push_bytes(&mut out, hv_version.as_bytes());
    push_bytes(&mut out, digest);
    push_u32(&mut out, sections.len() as u32);
    for (id, body) in sections {
        push_bytes(&mut out, id.as_bytes());
        push_u64(&mut out, body.len() as u64);
        out.extend_from_slice(body);
    }
    out
}

/// What receives the pieces of a run: the offset, then the bytes.
pub type Pieces<'a> = dyn FnMut(u64, &[u8]) -> Result<(), String> + 'a;

/// What the decoders read from: a slice ([`Reader`]) or a stream that is
/// read in bounded pieces ([`StreamReader`]).
pub trait Input {
    /// A read error of the source, or a [`FormatError`] of the stream.
    type Error: From<FormatError>;

    /// The next `len` bytes. `len` is small: a field or a record header.
    fn bytes(&mut self, len: usize) -> Result<&[u8], Self::Error>;

    /// Bytes left in the stream.
    fn remaining(&self) -> u64;

    /// Pass over `len` bytes without reading them.
    fn skip(&mut self, len: u64) -> Result<(), Self::Error>;

    /// The next `len` bytes, as one owned buffer (a section body).
    fn vec(&mut self, len: u64) -> Result<Vec<u8>, Self::Error>;

    /// The next `len` bytes, handed to `each` in pieces in order, each
    /// with its offset into the `len` bytes. `len` is checked against the
    /// stream before the first piece.
    fn pieces(&mut self, len: u64, each: &mut Pieces<'_>) -> Result<(), Self::Error>;

    fn u8(&mut self) -> Result<u8, Self::Error> {
        Ok(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, Self::Error> {
        Ok(u16::from_le_bytes(
            self.bytes(2)?.try_into().expect("2 bytes"),
        ))
    }

    fn u32(&mut self) -> Result<u32, Self::Error> {
        Ok(u32::from_le_bytes(
            self.bytes(4)?.try_into().expect("4 bytes"),
        ))
    }

    fn u64(&mut self) -> Result<u64, Self::Error> {
        Ok(u64::from_le_bytes(
            self.bytes(8)?.try_into().expect("8 bytes"),
        ))
    }
}

fn ends_early() -> FormatError {
    FormatError::Corrupt("stream ends early".into())
}

impl Input for Reader<'_> {
    type Error = FormatError;

    fn bytes(&mut self, len: usize) -> Result<&[u8], FormatError> {
        self.take(len)
    }

    fn remaining(&self) -> u64 {
        (self.bytes.len() - self.pos) as u64
    }

    fn skip(&mut self, len: u64) -> Result<(), FormatError> {
        let len = usize::try_from(len).map_err(|_| ends_early())?;
        self.take(len).map(|_| ())
    }

    fn vec(&mut self, len: u64) -> Result<Vec<u8>, FormatError> {
        let len = usize::try_from(len).map_err(|_| ends_early())?;
        Ok(self.take(len)?.to_vec())
    }

    fn pieces(&mut self, len: u64, each: &mut Pieces<'_>) -> Result<(), FormatError> {
        let len = usize::try_from(len).map_err(|_| ends_early())?;
        each(0, self.take(len)?).map_err(FormatError::Corrupt)
    }
}

/// Bytes a [`StreamReader`] reads ahead for the small fields.
const STREAM_READ_AHEAD: usize = 4096;

/// Most bytes one piece of a data run holds (1 MiB, one full data record).
pub const STREAM_PIECE: usize = (MAX_DATA_PAGES * PAGE_SIZE) as usize;

/// A vmstate stream of `len` bytes read through `read(offset, buf)` in
/// bounded pieces, so a load holds no copy of the whole stream. The host
/// memory it uses is a read-ahead page and one piece of a data run.
pub struct StreamReader<F> {
    read: F,
    len: u64,
    pos: u64,
    ahead: Vec<u8>,
    ahead_at: u64,
    piece: Vec<u8>,
}

impl<E, F> StreamReader<F>
where
    E: From<FormatError>,
    F: FnMut(u64, &mut [u8]) -> Result<(), E>,
{
    /// A reader at `start` of a stream that ends at `len`.
    pub fn new(read: F, start: u64, len: u64) -> Self {
        StreamReader {
            read,
            len,
            pos: start.min(len),
            ahead: Vec::new(),
            ahead_at: 0,
            piece: Vec::new(),
        }
    }

    /// The offset of the next byte.
    pub fn position(&self) -> u64 {
        self.pos
    }

    fn check(&self, len: u64) -> Result<(), E> {
        if len > self.len - self.pos {
            return Err(ends_early().into());
        }
        Ok(())
    }

    /// The offset of `pos` in the read-ahead, when `len` bytes from it are
    /// all there.
    fn ahead_offset(&self, len: usize) -> Option<usize> {
        let start = self.pos.checked_sub(self.ahead_at)?;
        let start = usize::try_from(start).ok()?;
        (start.checked_add(len)? <= self.ahead.len()).then_some(start)
    }
}

impl<E, F> Input for StreamReader<F>
where
    E: From<FormatError>,
    F: FnMut(u64, &mut [u8]) -> Result<(), E>,
{
    type Error = E;

    fn bytes(&mut self, len: usize) -> Result<&[u8], E> {
        self.check(len as u64)?;
        let start = match self.ahead_offset(len) {
            Some(start) => start,
            None => {
                let fill = (self.len - self.pos).min(len.max(STREAM_READ_AHEAD) as u64) as usize;
                self.ahead.resize(fill, 0);
                (self.read)(self.pos, &mut self.ahead)?;
                self.ahead_at = self.pos;
                0
            }
        };
        self.pos += len as u64;
        Ok(&self.ahead[start..start + len])
    }

    fn remaining(&self) -> u64 {
        self.len - self.pos
    }

    fn skip(&mut self, len: u64) -> Result<(), E> {
        self.check(len)?;
        self.pos += len;
        Ok(())
    }

    fn vec(&mut self, len: u64) -> Result<Vec<u8>, E> {
        self.check(len)?;
        let size = usize::try_from(len).map_err(|_| ends_early())?;
        let mut out = Vec::new();
        out.try_reserve_exact(size).map_err(|e| {
            FormatError::Corrupt(format!("allocating {size} bytes for a section: {e}"))
        })?;
        out.resize(size, 0);
        self.pieces(len, &mut |offset, piece| {
            let offset = offset as usize;
            out[offset..offset + piece.len()].copy_from_slice(piece);
            Ok(())
        })?;
        Ok(out)
    }

    fn pieces(&mut self, len: u64, each: &mut Pieces<'_>) -> Result<(), E> {
        self.check(len)?;
        let mut done = 0;
        while done < len {
            let count = (len - done).min(STREAM_PIECE as u64) as usize;
            if let Some(start) = self.ahead_offset(count) {
                each(done, &self.ahead[start..start + count]).map_err(FormatError::Corrupt)?;
            } else {
                self.piece.resize(count, 0);
                (self.read)(self.pos, &mut self.piece)?;
                each(done, &self.piece).map_err(FormatError::Corrupt)?;
            }
            self.pos += count as u64;
            done += count as u64;
        }
        Ok(())
    }
}

/// Decode and validate the header against this build and this machine.
pub fn decode_header(bytes: &[u8]) -> Result<(Header, Reader<'_>), FormatError> {
    let mut r = Reader::new(bytes);
    let header = read_header(&mut r)?;
    Ok((header, r))
}

/// [`decode_header`] from any [`Input`], which is left at the first section.
pub fn read_header<I: Input>(r: &mut I) -> Result<Header, I::Error> {
    if r.u32()? != MAGIC {
        return Err(FormatError::NotVmstate("bad magic".into()).into());
    }
    let major = r.u16()?;
    let minor = r.u16()?;
    if major != DEVICE_STATE_MAJOR_VERSION {
        return Err(FormatError::VersionMismatch {
            saved_major: major,
            saved_minor: minor,
        }
        .into());
    }
    let run_state = r.u8()?;
    let hv_len = r.u16()? as usize;
    let hv_version = String::from_utf8(r.bytes(hv_len)?.to_vec())
        .map_err(|_| FormatError::Corrupt("version is not UTF-8".into()))?;
    let digest_len = r.u16()? as usize;
    let digest: [u8; 32] = r
        .bytes(digest_len)?
        .to_vec()
        .try_into()
        .map_err(|_| FormatError::Corrupt("machine digest is not 32 bytes".into()))?;
    let section_count = r.u32()?;
    Ok(Header {
        major,
        minor,
        run_state,
        hv_version,
        digest,
        section_count,
    })
}

/// Read one section from the reader positioned at a section header.
pub fn read_section<I: Input>(reader: &mut I) -> Result<(String, Vec<u8>), I::Error> {
    let id_len = reader.u16()? as usize;
    let id = String::from_utf8(reader.bytes(id_len)?.to_vec())
        .map_err(|_| FormatError::Corrupt("section id is not UTF-8".into()))?;
    let len = reader.u64()?;
    let body = reader.vec(len)?;
    Ok((id, body))
}

// ---- RAM run-length coding --------------------------------------------

/// Incremental RAM-region encoder: feed pages in order, it yields record
/// bytes to stream out. Zero runs grow without bound; data runs flush at
/// [`MAX_DATA_PAGES`] pages.
pub struct RamEncoder {
    zero_pages: u64,
    data: Vec<u8>,
}

impl RamEncoder {
    pub fn new() -> Self {
        RamEncoder {
            zero_pages: 0,
            data: Vec::new(),
        }
    }

    fn flush_zero(&mut self, out: &mut Vec<u8>) {
        if self.zero_pages > 0 {
            push_u8(out, 0);
            push_u64(out, self.zero_pages);
            self.zero_pages = 0;
        }
    }

    fn flush_data(&mut self, out: &mut Vec<u8>) {
        let pages = (self.data.len() as u64) / PAGE_SIZE;
        if pages > 0 {
            push_u8(out, 1);
            push_u64(out, pages);
            out.append(&mut self.data);
        }
        self.data.clear();
    }

    /// Feed one page; appends any completed records to `out`.
    pub fn page(&mut self, page: &[u8], out: &mut Vec<u8>) {
        if page.iter().all(|&b| b == 0) {
            self.flush_data(out);
            self.zero_pages += 1;
        } else {
            self.flush_zero(out);
            self.data.extend_from_slice(page);
            if self.data.len() as u64 >= MAX_DATA_PAGES * PAGE_SIZE {
                self.flush_data(out);
            }
        }
    }

    /// End of a region: flush what is pending.
    pub fn finish_region(&mut self, out: &mut Vec<u8>) {
        self.flush_zero(out);
        self.flush_data(out);
    }
}

impl Default for RamEncoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Encode whole regions from an iterator of `(base, len)` and a page
/// reader, for tests and in-memory uses.
pub fn encode_ram_regions<'a>(
    regions: impl Iterator<Item = (u64, u64)> + 'a,
    mut read_page: impl FnMut(u64, &mut [u8]) -> Result<(), String> + 'a,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let regions: Vec<(u64, u64)> = regions.collect();
    push_u32(&mut out, regions.len() as u32);
    for &(base, len) in &regions {
        push_u64(&mut out, base);
        push_u64(&mut out, len);
    }
    let mut enc = RamEncoder::new();
    let mut page = vec![0u8; PAGE_SIZE as usize];
    for (base, len) in regions {
        if len % PAGE_SIZE != 0 {
            return Err(format!("RAM region {base:#x}+{len:#x} is not page aligned"));
        }
        let mut off = 0;
        while off < len {
            read_page(base + off, &mut page).map_err(|e| format!("page {:#x}: {e}", base + off))?;
            enc.page(&page, &mut out);
            off += PAGE_SIZE;
        }
        enc.finish_region(&mut out);
    }
    Ok(out)
}

/// Bytes of one `(base, len)` entry of the RAM region list.
const RAM_REGION_ENTRY: u64 = 16;

/// Decode the RAM region and stream pages back out through `write_pages`
/// (guest physical address, then bytes of a data run, a run in pieces when
/// the input is a [`StreamReader`]).
pub fn decode_ram_regions<I: Input>(
    reader: &mut I,
    mut write_pages: impl FnMut(u64, &[u8]) -> Result<(), String>,
) -> Result<Vec<(u64, u64)>, I::Error> {
    walk_ram_regions(reader, Some(&mut write_pages))
}

/// Check the framing of the RAM region list and every record, and pass
/// over the page data without reading it.
pub fn validate_ram_regions<I: Input>(reader: &mut I) -> Result<Vec<(u64, u64)>, I::Error> {
    walk_ram_regions(reader, None)
}

fn walk_ram_regions<I: Input>(
    reader: &mut I,
    mut write_pages: Option<&mut Pieces<'_>>,
) -> Result<Vec<(u64, u64)>, I::Error> {
    let count = reader.u32()? as u64;
    // The count comes from the file. Every entry is 16 bytes of the stream,
    // so a count the stream cannot hold is refused before it sizes anything.
    if count > reader.remaining() / RAM_REGION_ENTRY {
        return Err(
            FormatError::Corrupt(format!("RAM region count {count} exceeds the stream")).into(),
        );
    }
    let mut regions = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let base = reader.u64()?;
        let len = reader.u64()?;
        if len % PAGE_SIZE != 0 {
            return Err(FormatError::Corrupt(format!(
                "RAM region {base:#x}+{len:#x} is not page aligned"
            ))
            .into());
        }
        if base.checked_add(len).is_none() {
            return Err(FormatError::Corrupt(format!(
                "RAM region {base:#x}+{len:#x} overflows the address space"
            ))
            .into());
        }
        regions.push((base, len));
    }
    for (base, len) in &regions {
        let overrun = || FormatError::Corrupt(format!("RAM region {base:#x} overruns its length"));
        let mut covered = 0u64;
        while covered < *len {
            // A run is refused when it passes the end of its region, so
            // `covered` stays at most `len` and `base + covered` cannot
            // overflow.
            let left = *len - covered;
            match reader.u8()? {
                0 => {
                    let bytes = reader
                        .u64()?
                        .checked_mul(PAGE_SIZE)
                        .filter(|bytes| *bytes <= left)
                        .ok_or_else(overrun)?;
                    covered += bytes;
                }
                1 => {
                    let bytes = reader
                        .u64()?
                        .checked_mul(PAGE_SIZE)
                        .filter(|bytes| *bytes <= left)
                        .ok_or_else(overrun)?;
                    let at = base + covered;
                    match write_pages.as_deref_mut() {
                        Some(write) => {
                            reader.pieces(bytes, &mut |offset, run| write(at + offset, run))?
                        }
                        None => reader.skip(bytes)?,
                    }
                    covered += bytes;
                }
                tag => {
                    return Err(
                        FormatError::Corrupt(format!("unknown RAM record tag {tag}")).into(),
                    );
                }
            }
        }
    }
    Ok(regions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sections() -> Vec<(String, Vec<u8>)> {
        vec![
            ("pic-master".to_string(), vec![1, 2, 3]),
            ("vcpu0/regs".to_string(), vec![0xA5; 40]),
        ]
    }

    fn sample_stream() -> Vec<u8> {
        let mut out = encode_header_sections(RUN_RUNNING, "0.1.0", &[7u8; 32], &sample_sections());
        out.extend_from_slice(&sample_ram());
        out
    }

    /// 4 MiB: zeros, two data pages, zeros.
    fn sample_ram() -> Vec<u8> {
        encode_ram_regions(
            [(0x1000_0000u64, 4 * 1024 * 1024)].into_iter(),
            |addr, buf| {
                buf.fill(0);
                let page = (addr - 0x1000_0000) / PAGE_SIZE;
                if page == 1 || page == 2 {
                    buf.fill((page + 1) as u8);
                }
                Ok(())
            },
        )
        .unwrap()
    }

    #[test]
    fn header_and_sections_round_trip() {
        let bytes = sample_stream();
        let (header, mut r) = decode_header(&bytes).unwrap();
        assert_eq!(header.major, DEVICE_STATE_MAJOR_VERSION);
        assert_eq!(header.minor, DEVICE_STATE_MINOR_VERSION);
        assert_eq!(header.run_state, RUN_RUNNING);
        assert_eq!(header.hv_version, "0.1.0");
        assert_eq!(header.digest, [7u8; 32]);
        assert_eq!(header.section_count, 2);
        let sections: Vec<(String, Vec<u8>)> = (0..header.section_count)
            .map(|_| read_section(&mut r).unwrap())
            .collect();
        assert_eq!(sections, sample_sections());
        // The rest is RAM and decodes cleanly.
        let mut written: Vec<(u64, Vec<u8>)> = Vec::new();
        let regions = decode_ram_regions(&mut r, |base, bytes| {
            written.push((base, bytes.to_vec()));
            Ok(())
        })
        .unwrap();
        assert_eq!(regions, [(0x1000_0000, 4 * 1024 * 1024)]);
        // Exactly the two data pages came back, merged into one run at the
        // right offset.
        let mut expected = vec![2u8; PAGE_SIZE as usize];
        expected.extend_from_slice(&vec![3u8; PAGE_SIZE as usize]);
        assert_eq!(written, vec![(0x1000_0000 + PAGE_SIZE, expected)]);
    }

    #[test]
    fn major_version_refusal_names_both() {
        let mut bytes = sample_stream();
        // Patch the major version in place.
        let major_at = 4; // after the magic
        let bumped = DEVICE_STATE_MAJOR_VERSION + 1;
        bytes[major_at..major_at + 2].copy_from_slice(&bumped.to_le_bytes());
        let err = decode_header(&bytes).unwrap_err();
        assert!(
            err.to_string()
                .contains(&format!("{bumped}.{}", DEVICE_STATE_MINOR_VERSION)),
            "message names the saved version: {err}"
        );
        assert!(
            err.to_string().contains(&format!(
                "{}.{}",
                DEVICE_STATE_MAJOR_VERSION, DEVICE_STATE_MINOR_VERSION
            )),
            "message names this build's version: {err}"
        );
    }

    #[test]
    fn minor_version_difference_is_accepted() {
        let mut bytes = sample_stream();
        let minor_at = 6;
        bytes[minor_at..minor_at + 2]
            .copy_from_slice(&(DEVICE_STATE_MINOR_VERSION + 1).to_le_bytes());
        assert!(decode_header(&bytes).is_ok());
    }

    #[test]
    fn bad_magic_refused() {
        let mut bytes = sample_stream();
        bytes[0] ^= 0xFF;
        assert!(matches!(
            decode_header(&bytes),
            Err(FormatError::NotVmstate(_))
        ));
    }

    #[test]
    fn zero_pages_collapse_to_run_markers() {
        let ram = sample_ram();
        // 4 MiB of RAM with two data pages: two records plus headers, not
        // 4 MiB of bytes.
        assert!(ram.len() < 4 * PAGE_SIZE as usize, "ram len {}", ram.len());
    }

    #[test]
    fn truncated_stream_refused() {
        let bytes = sample_stream();
        // Cuts inside the header must fail to decode.
        let (_, reader) = decode_header(&bytes).unwrap();
        let consumed = bytes.len() - reader.remaining().len();
        for cut in 1..consumed {
            assert!(decode_header(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn multiple_ram_region_headers_precede_their_records() {
        let regions = [(0, PAGE_SIZE), (0x100000, PAGE_SIZE)];
        let encoded = encode_ram_regions(regions.into_iter(), |base, page| {
            page.fill(if base == 0 { 0x11 } else { 0x22 });
            Ok(())
        })
        .unwrap();
        let mut reader = Reader::new(&encoded);
        let decoded = decode_ram_regions(&mut reader, |base, bytes| {
            assert!(
                bytes
                    .iter()
                    .all(|&b| b == if base == 0 { 0x11 } else { 0x22 })
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(decoded, regions);
        assert!(reader.done());
    }

    #[test]
    fn data_runs_flush_at_capacity() {
        let regions = [(0u64, MAX_DATA_PAGES * PAGE_SIZE + PAGE_SIZE)];
        let ram = encode_ram_regions(regions.into_iter(), |_, buf| {
            buf.fill(0xEE);
            Ok(())
        })
        .unwrap();
        // (MAX_DATA_PAGES + 1) data pages in two records plus the region
        // header: 4 + 16 + (1 + 8 + MAX*4096) + (1 + 8 + 4096).
        let expected = 4 + 16 + 9 + (MAX_DATA_PAGES * PAGE_SIZE) as usize + 9 + 4096;
        assert_eq!(ram.len(), expected);
        let mut r = Reader::new(&ram);
        let mut pages = 0;
        decode_ram_regions(&mut r, |_, bytes| {
            assert!(bytes.iter().all(|&b| b == 0xEE));
            pages += (bytes.len() as u64) / PAGE_SIZE;
            Ok(())
        })
        .unwrap();
        assert_eq!(pages, MAX_DATA_PAGES + 1);
    }

    #[test]
    fn decode_ram_regions_rejects_a_huge_region_count() {
        // Card #612: the count sized a `Vec` of 16-byte entries before any
        // entry was read, 64 GiB for this stream.
        let stream = u32::MAX.to_le_bytes();
        let error = decode_ram_regions(&mut Reader::new(&stream), |_, _| Ok(())).unwrap_err();
        assert!(
            matches!(&error, FormatError::Corrupt(why) if why.contains("region count 4294967295")),
            "{error}"
        );
    }

    /// One region of `len` bytes at `base`, then `records`.
    fn ram_stream(base: u64, len: u64, records: &[(u8, u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        push_u32(&mut out, 1);
        push_u64(&mut out, base);
        push_u64(&mut out, len);
        for &(tag, pages) in records {
            out.push(tag);
            push_u64(&mut out, pages);
        }
        out
    }

    #[test]
    fn decode_ram_regions_rejects_a_run_that_overflows() {
        // Card #612: `pages * PAGE_SIZE` and `base + covered` were unchecked.
        let cases = [
            // A zero run of `u64::MAX` pages.
            ram_stream(0, PAGE_SIZE, &[(0, u64::MAX)]),
            // A zero run whose byte count wraps to exactly one page.
            ram_stream(0, PAGE_SIZE, &[(0, (1 << 52) + 1)]),
            // A zero run past the end of its region.
            ram_stream(0, PAGE_SIZE, &[(0, 2)]),
            // A data run of `u64::MAX` pages.
            ram_stream(0, PAGE_SIZE, &[(1, u64::MAX)]),
            // A region that ends past the address space.
            ram_stream(u64::MAX - PAGE_SIZE + 1, 2 * PAGE_SIZE, &[(0, 2)]),
        ];
        for (case, stream) in cases.iter().enumerate() {
            let mut written = false;
            let result = decode_ram_regions(&mut Reader::new(stream), |_, _| {
                written = true;
                Ok(())
            });
            assert!(
                matches!(result, Err(FormatError::Corrupt(_))),
                "case {case}: {result:?}"
            );
            assert!(!written, "case {case} wrote guest memory");
        }
    }

    #[test]
    fn decode_ram_regions_refuses_an_overrunning_data_run_before_it_writes() {
        let mut stream = ram_stream(0, PAGE_SIZE, &[(1, 2)]);
        stream.extend_from_slice(&[0x5a; 2 * PAGE_SIZE as usize]);
        let mut written = false;
        let result = decode_ram_regions(&mut Reader::new(&stream), |_, _| {
            written = true;
            Ok(())
        });
        assert!(matches!(result, Err(FormatError::Corrupt(_))), "{result:?}");
        assert!(!written);
    }

    /// A stream of `pages` data pages in one region behind a section of
    /// `section` bytes, and its encoding.
    fn large_stream(pages: u64, section: usize) -> Vec<u8> {
        let sections = vec![("display".to_string(), vec![0x5a; section])];
        let mut out = encode_header_sections(RUN_PAUSED, "0.1.0", &[3u8; 32], &sections);
        let ram = encode_ram_regions([(0, pages * PAGE_SIZE)].into_iter(), |addr, page| {
            page.fill((addr / PAGE_SIZE % 251) as u8 + 1);
            Ok(())
        })
        .unwrap();
        out.extend_from_slice(&ram);
        out
    }

    /// Reads of `stream` as a vmstate disk serves them, recording each
    /// `(offset, len)`.
    fn disk_reads<'a>(
        stream: &'a [u8],
        reads: &'a std::cell::RefCell<Vec<(u64, usize)>>,
    ) -> impl FnMut(u64, &mut [u8]) -> Result<(), FormatError> + 'a {
        move |offset, buf| {
            reads.borrow_mut().push((offset, buf.len()));
            let start = offset as usize;
            buf.copy_from_slice(&stream[start..start + buf.len()]);
            Ok(())
        }
    }

    /// Snapshots N2 (card #2560): a load read the whole vmstate into one
    /// buffer. The stream reader gives the same header, sections and RAM
    /// with no read larger than one data record.
    #[test]
    fn a_stream_reader_decodes_what_the_slice_reader_does_in_bounded_reads() {
        let stream = large_stream(5 * MAX_DATA_PAGES + 3, 3 << 20);
        let reads = std::cell::RefCell::new(Vec::new());
        let mut streamed = StreamReader::new(disk_reads(&stream, &reads), 0, stream.len() as u64);
        let mut slice = Reader::new(&stream);

        let header = read_header(&mut streamed).unwrap();
        assert_eq!(header, read_header(&mut slice).unwrap());
        for _ in 0..header.section_count {
            assert_eq!(
                read_section(&mut streamed).unwrap(),
                read_section(&mut slice).unwrap()
            );
        }
        let mut from_stream = vec![0u8; ((5 * MAX_DATA_PAGES + 3) * PAGE_SIZE) as usize];
        let mut from_slice = from_stream.clone();
        let mut largest_run = 0;
        let regions = decode_ram_regions(&mut streamed, |at, run| {
            largest_run = largest_run.max(run.len());
            from_stream[at as usize..at as usize + run.len()].copy_from_slice(run);
            Ok(())
        })
        .unwrap();
        decode_ram_regions(&mut slice, |at, run| {
            from_slice[at as usize..at as usize + run.len()].copy_from_slice(run);
            Ok(())
        })
        .unwrap();
        assert_eq!(regions, [(0, (5 * MAX_DATA_PAGES + 3) * PAGE_SIZE)]);
        assert!(from_stream == from_slice, "the streamed RAM differs");
        assert_eq!(streamed.remaining(), 0);
        assert!(largest_run <= STREAM_PIECE);

        let reads = reads.borrow();
        let largest = reads.iter().map(|&(_, len)| len).max().unwrap();
        assert!(largest <= STREAM_PIECE, "a read of {largest} bytes");
        let read: usize = reads.iter().map(|&(_, len)| len).sum();
        assert!(
            read < stream.len() + 64 * STREAM_READ_AHEAD,
            "{read} bytes read"
        );
    }

    /// The check a load runs before it switches a disk reads the record
    /// headers and passes over the page data.
    #[test]
    fn validating_the_ram_stream_reads_no_page_data() {
        let stream = large_stream(16 * MAX_DATA_PAGES, 16);
        let reads = std::cell::RefCell::new(Vec::new());
        let mut reader = StreamReader::new(disk_reads(&stream, &reads), 0, stream.len() as u64);
        let header = read_header(&mut reader).unwrap();
        for _ in 0..header.section_count {
            read_section(&mut reader).unwrap();
        }
        let regions = validate_ram_regions(&mut reader).unwrap();
        assert_eq!(regions, [(0, 16 * MAX_DATA_PAGES * PAGE_SIZE)]);
        assert_eq!(reader.remaining(), 0);
        let read: usize = reads.borrow().iter().map(|&(_, len)| len).sum();
        // One read-ahead per record header, of a 64 MiB stream.
        assert!(read <= 20 * STREAM_READ_AHEAD, "{read} bytes read");
    }

    /// A stream that ends inside a data run refuses before it writes, read
    /// in pieces as it is.
    #[test]
    fn a_stream_reader_refuses_a_truncated_run_before_it_writes() {
        let stream = large_stream(2 * MAX_DATA_PAGES, 16);
        let short = stream.len() as u64 - 1;
        let reads = std::cell::RefCell::new(Vec::new());
        let mut reader = StreamReader::new(disk_reads(&stream, &reads), 0, short);
        let header = read_header(&mut reader).unwrap();
        for _ in 0..header.section_count {
            read_section(&mut reader).unwrap();
        }
        let mut validation =
            StreamReader::new(disk_reads(&stream, &reads), reader.position(), short);
        assert!(matches!(
            validate_ram_regions(&mut validation),
            Err(FormatError::Corrupt(_))
        ));
        let mut written = 0;
        let result = decode_ram_regions(&mut reader, |_, run| {
            written += run.len();
            Ok(())
        });
        assert!(matches!(result, Err(FormatError::Corrupt(_))), "{result:?}");
        // The first record is whole; the second is refused before it writes.
        assert_eq!(written, STREAM_PIECE);
    }

    /// A read error of the source is the caller's error, not a format one.
    #[test]
    fn a_stream_reader_returns_the_source_error() {
        #[derive(Debug)]
        enum Failed {
            Disk,
            Format,
        }
        impl From<FormatError> for Failed {
            fn from(_: FormatError) -> Self {
                Failed::Format
            }
        }
        let mut reader = StreamReader::new(|_, _: &mut [u8]| Err(Failed::Disk), 0, 64);
        assert!(matches!(read_header(&mut reader), Err(Failed::Disk)));
        let mut empty = StreamReader::new(|_, _: &mut [u8]| Err(Failed::Disk), 0, 0);
        assert!(matches!(read_header(&mut empty), Err(Failed::Format)));
    }
}
