//! The body of the fuzz target `snapshot_format` (card #2594, finding N4 of
//! `docs/reviews/fuzz-coverage.md`): the vmstate stream a template or a disk
//! image carries in the vmstate area of its qcow2. [`one`] decodes one input
//! as a load does, through both readers: the header, every section, the
//! framing of the RAM records to the end of the stream, then the RAM pages.
//! `fuzz/fuzz_targets/snapshot_format.rs` compiles this module with
//! [`format`](super) by their paths and calls [`one`]. The tests run it over
//! a seeded mutator, so the merge bar fuzzes the decoder too.
//!
//! The first byte of an input chooses what the rest is ([`Mode`], modulo its
//! count): a whole stream; patches to the made-up stream; or the RAM part
//! after the made-up header and sections. A patch is a two-byte offset, a
//! length byte and that many bytes. The second byte makes the stream's read
//! fail from an offset on (none when it is zero).
//!
//! The oracle, beyond a panic, a sanitizer report and libFuzzer's limits:
//! the slice reader and the stream reader agree, a stream that validates
//! also decodes, every page written lies inside a region the stream names,
//! no more bytes are written than the stream holds, and a decoded stream
//! encodes again into one that decodes to the same machine state.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use super::{
    Header, Input, PAGE_SIZE, RUN_RUNNING, Reader, StreamReader, decode_ram_regions,
    encode_header_sections, encode_ram_regions, read_header, read_section, validate_ram_regions,
};

/// What an input is, from its first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Stream,
    Bytes,
    Ram,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Stream, Mode::Bytes, Mode::Ram];

    fn of(byte: u8) -> Mode {
        Mode::ALL[usize::from(byte) % Mode::ALL.len()]
    }

    /// The first byte of an input of this mode.
    pub fn byte(self) -> u8 {
        Mode::ALL.iter().position(|m| *m == self).unwrap() as u8
    }
}

/// The made-up machine's sections: a device, a vCPU's registers and an
/// empty one.
fn sections() -> Vec<(String, Vec<u8>)> {
    vec![
        ("serial0".to_string(), b"UART\x01{}".to_vec()),
        ("vcpu0/regs".to_string(), vec![0xa5; 40]),
        ("reset-pending".to_string(), Vec::new()),
    ]
}

/// The made-up machine's RAM: sixteen pages below 1 MiB, of which three
/// hold data, then four at 1 MiB with one.
fn ram() -> Vec<u8> {
    encode_ram_regions(
        [(0, 16 * PAGE_SIZE), (0x10_0000, 4 * PAGE_SIZE)].into_iter(),
        |at, page| {
            page.fill(0);
            if matches!(at / PAGE_SIZE, 3 | 4 | 9 | 0x101) {
                page.fill((at / PAGE_SIZE) as u8);
            }
            Ok(())
        },
    )
    .expect("encode the made-up RAM")
}

/// The header and the sections of the made-up stream.
pub fn head() -> &'static [u8] {
    static HEAD: OnceLock<Vec<u8>> = OnceLock::new();
    HEAD.get_or_init(|| encode_header_sections(RUN_RUNNING, "0.0.0-fuzz", &[7; 32], &sections()))
}

/// The made-up stream, whole.
pub fn seed() -> &'static [u8] {
    static SEED: OnceLock<Vec<u8>> = OnceLock::new();
    SEED.get_or_init(|| [head(), &ram()].concat())
}

/// Apply `patches` to `out`.
fn patch(out: &mut [u8], mut patches: &[u8]) {
    while let [hi, lo, len, rest @ ..] = patches {
        if out.is_empty() {
            return;
        }
        let at = usize::from(u16::from_be_bytes([*hi, *lo])) % out.len();
        let take = usize::from(*len).min(rest.len());
        for (i, b) in rest[..take].iter().enumerate() {
            if let Some(slot) = out.get_mut(at + i) {
                *slot = *b;
            }
        }
        patches = &rest[take..];
    }
}

/// The stream an input of `mode` describes.
pub fn stream(mode: Mode, body: &[u8]) -> Vec<u8> {
    match mode {
        Mode::Stream => body.to_vec(),
        Mode::Bytes => {
            let mut out = seed().to_vec();
            patch(&mut out, body);
            out
        }
        Mode::Ram => [head(), body].concat(),
    }
}

/// Guest memory as the decoder left it: a page's bytes by its address.
/// A page of zeros is left out, as a load leaves it dropped.
type Pages = BTreeMap<u64, Vec<u8>>;

/// What a stream decodes to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decoded {
    header: Header,
    sections: Vec<(String, Vec<u8>)>,
    regions: Vec<(u64, u64)>,
    /// Each run handed to the writer, joined where one ends at the next.
    writes: Vec<(u64, Vec<u8>)>,
}

/// Why a stream was refused: the decoder's word, or the source's read.
#[derive(Debug)]
enum Refused {
    Format,
    Read,
}

impl From<super::FormatError> for Refused {
    fn from(_: super::FormatError) -> Self {
        Refused::Format
    }
}

/// Where a decode stopped.
#[derive(Debug)]
enum Failure<E> {
    /// The validation refused the stream, as a load refuses it before it
    /// writes anything.
    Validation(E),
    /// The pages of a stream that validated failed to decode.
    Pages(E),
}

/// Decode a stream as a load does: the header and the sections, the RAM
/// framing to the end, then the pages from a second reader at the RAM.
fn decode<I: Input>(
    mut open: impl FnMut(u64) -> I,
    len: u64,
    position: impl Fn(&I) -> u64,
) -> Result<Decoded, Failure<I::Error>>
where
    I::Error: From<super::FormatError>,
{
    let (header, sections, regions, ram_at) =
        validate(&mut open, &position).map_err(Failure::Validation)?;
    let mut reader = open(ram_at);
    let mut writes: Vec<(u64, Vec<u8>)> = Vec::new();
    let decoded = decode_ram_regions(&mut reader, |at, run| {
        match writes.last_mut() {
            Some((start, bytes)) if *start + bytes.len() as u64 == at => {
                bytes.extend_from_slice(run)
            }
            _ => writes.push((at, run.to_vec())),
        }
        Ok(())
    })
    .map_err(Failure::Pages)?;
    assert_eq!(decoded, regions, "the decode found other regions");
    assert_eq!(
        reader.remaining(),
        0,
        "the decode left bytes the validation read"
    );
    assert_eq!(position(&reader), len);
    Ok(Decoded {
        header,
        sections,
        regions,
        writes,
    })
}

/// What a validated stream holds before its pages: the header, the
/// sections, the regions and where the RAM starts.
type Validated = (Header, Vec<(String, Vec<u8>)>, Vec<(u64, u64)>, u64);

/// The validation of a load: the header, every section, and the framing
/// of every RAM record to the end of the stream.
fn validate<I: Input>(
    open: &mut impl FnMut(u64) -> I,
    position: &impl Fn(&I) -> u64,
) -> Result<Validated, I::Error>
where
    I::Error: From<super::FormatError>,
{
    let mut reader = open(0);
    let header = read_header(&mut reader)?;
    let mut sections = Vec::new();
    for _ in 0..header.section_count {
        sections.push(read_section(&mut reader)?);
    }
    let ram_at = position(&reader);
    let regions = validate_ram_regions(&mut reader)?;
    if reader.remaining() != 0 {
        return Err(super::FormatError::Corrupt("trailing bytes after RAM".into()).into());
    }
    Ok((header, sections, regions, ram_at))
}

/// A stream reader over `bytes` whose reads fail from `fail_at` on.
fn stream_reader(
    bytes: &[u8],
    fail_at: Option<u64>,
    start: u64,
) -> StreamReader<impl FnMut(u64, &mut [u8]) -> Result<(), Refused> + '_> {
    let read = move |offset: u64, buf: &mut [u8]| {
        let end = offset + buf.len() as u64;
        assert!(end <= bytes.len() as u64, "a read past the stream's length");
        if fail_at.is_some_and(|fail| end > fail) {
            return Err(Refused::Read);
        }
        buf.copy_from_slice(&bytes[offset as usize..end as usize]);
        Ok(())
    };
    StreamReader::new(read, start, bytes.len() as u64)
}

/// The pages the writes leave, from the regions' bases.
fn pages(decoded: &Decoded) -> Pages {
    let mut pages = Pages::new();
    for (at, bytes) in &decoded.writes {
        for (i, page) in bytes.chunks(PAGE_SIZE as usize).enumerate() {
            pages.insert(at + i as u64 * PAGE_SIZE, page.to_vec());
        }
    }
    pages.retain(|_, page| page.iter().any(|&b| b != 0));
    pages
}

/// The most pages of RAM the re-encoding oracle walks.
const REENCODE_PAGES: u64 = 1 << 14;

/// Run one input through the decoder.
pub fn one(data: &[u8]) {
    let [first, fail, body @ ..] = data else {
        return;
    };
    let bytes = stream(Mode::of(*first), body);
    let len = bytes.len() as u64;

    let sliced = decode(
        |at| Reader::new(&bytes[at as usize..]),
        len,
        |r| len - Input::remaining(r),
    );
    let fail_at = (*fail != 0).then(|| u64::from(*fail) * 61);
    let streamed = decode(
        |at| stream_reader(&bytes, fail_at, at),
        len,
        |r| r.position(),
    );
    let sliced = match sliced {
        Ok(decoded) => Some(decoded),
        Err(Failure::Validation(_)) => None,
        Err(Failure::Pages(error)) => panic!("a stream that validated fails to decode: {error}"),
    };
    let streamed = match streamed {
        Ok(decoded) => Some(decoded),
        // A read of the source failed: the stream reader says nothing of
        // the stream.
        Err(Failure::Validation(Refused::Read) | Failure::Pages(Refused::Read)) => {
            if sliced.is_none() {
                return;
            }
            sliced.clone()
        }
        Err(Failure::Validation(Refused::Format)) => None,
        Err(Failure::Pages(Refused::Format)) => {
            panic!("a stream that validated fails to decode through the stream reader")
        }
    };
    let decoded = match (sliced, streamed) {
        (Some(sliced), Some(streamed)) => {
            assert_eq!(sliced, streamed, "the two readers decode differently");
            sliced
        }
        (None, None) => return,
        (None, Some(_)) => panic!("only the stream reader accepts the stream"),
        (Some(_), None) => panic!("only the slice reader accepts the stream"),
    };

    let written: u64 = decoded.writes.iter().map(|(_, b)| b.len() as u64).sum();
    assert!(
        written <= len,
        "{written} bytes written from a stream of {len}"
    );
    for (at, run) in &decoded.writes {
        let end = at + run.len() as u64;
        assert!(
            decoded
                .regions
                .iter()
                .any(|&(base, size)| *at >= base && end <= base + size),
            "a run at {at:#x}+{:#x} lies outside every region",
            run.len()
        );
    }

    // Encode the state again and decode that: the same machine comes back.
    let total: u64 = decoded
        .regions
        .iter()
        .map(|&(_, size)| size / PAGE_SIZE)
        .sum();
    let mut sorted = decoded.regions.clone();
    sorted.sort_unstable();
    let overlap = sorted.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0);
    if total > REENCODE_PAGES || overlap {
        return;
    }
    let memory = pages(&decoded);
    let mut again = encode_header_sections(
        decoded.header.run_state,
        &decoded.header.hv_version,
        &decoded.header.digest,
        &decoded.sections,
    );
    let ram = encode_ram_regions(decoded.regions.iter().copied(), |at, page| {
        match memory.get(&at) {
            Some(bytes) => page.copy_from_slice(bytes),
            None => page.fill(0),
        }
        Ok(())
    })
    .expect("encode the decoded RAM");
    again.extend_from_slice(&ram);
    let len = again.len() as u64;
    let redecoded = decode(
        |at| Reader::new(&again[at as usize..]),
        len,
        |r| len - Input::remaining(r),
    )
    .unwrap_or_else(|error| panic!("a stream encoded from a decoded one is refused: {error:?}"));
    // The encoder writes this build's minor version, and a load accepts any.
    let header = Header {
        minor: redecoded.header.minor,
        ..decoded.header.clone()
    };
    assert_eq!(redecoded.header, header);
    assert_eq!(redecoded.sections, decoded.sections);
    assert_eq!(redecoded.regions, decoded.regions);
    assert_eq!(
        pages(&redecoded),
        memory,
        "the encoded stream holds other RAM"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mutator with a seed: xorshift.
    struct Mutator(u64);

    impl Mutator {
        fn step(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn the_seed_decodes_through_both_readers() {
        for mode in [Mode::Bytes, Mode::Stream] {
            let body = match mode {
                Mode::Stream => seed().to_vec(),
                _ => Vec::new(),
            };
            let bytes = stream(mode, &body);
            let len = bytes.len() as u64;
            let decoded = decode(
                |at| Reader::new(&bytes[at as usize..]),
                len,
                |r| len - Input::remaining(r),
            )
            .unwrap();
            assert_eq!(decoded.sections, sections());
            assert_eq!(pages(&decoded).len(), 4);
            one(&[[mode.byte(), 0].as_slice(), &body].concat());
        }
        // The RAM mode with the made-up RAM is the seed too.
        one(&[[Mode::Ram.byte(), 0].as_slice(), &ram()].concat());
    }

    #[test]
    fn a_read_that_fails_refuses_the_stream() {
        let bytes = seed();
        let len = bytes.len() as u64;
        let refused = decode(
            |at| stream_reader(bytes, Some(100), at),
            len,
            |r| r.position(),
        );
        assert!(matches!(refused, Err(Failure::Validation(Refused::Read))));
    }

    /// Found by the smoke run of the target: a load accepts any minor
    /// version, which the encoder does not keep.
    #[test]
    fn a_stream_of_another_minor_version_encodes_again() {
        // The minor version is the two bytes after the magic and the major.
        one(&[Mode::Bytes.byte(), 0, 0, 6, 2, 9, 0]);
    }

    #[test]
    fn the_decoder_takes_mutated_streams_without_a_panic() {
        let mut mutator = Mutator(0x2594);
        let seed = seed().len();
        let ram = ram().len();
        for round in 0..3000 {
            let mode = Mode::ALL[round % Mode::ALL.len()];
            let mut data = vec![mode.byte(), if round % 7 == 0 { 3 } else { 0 }];
            match mode {
                Mode::Bytes => {
                    for _ in 0..1 + mutator.step() % 4 {
                        let pick = mutator.step();
                        let at = (pick % seed as u64) as u16;
                        data.extend_from_slice(&at.to_be_bytes());
                        data.push(1 + (pick >> 32) as u8 % 8);
                        for _ in 0..8 {
                            let value = mutator.step();
                            data.push(match value % 4 {
                                0 => 0,
                                1 => 0xff,
                                2 => (value >> 8) as u8 % 4,
                                _ => (value >> 16) as u8,
                            });
                        }
                    }
                }
                Mode::Ram | Mode::Stream => {
                    let mut out = if mode == Mode::Ram {
                        super::ram()
                    } else {
                        super::seed().to_vec()
                    };
                    let take = (mutator.step() as usize % (out.len() + 1)).max(1);
                    out.truncate(take);
                    for _ in 0..1 + mutator.step() % 3 {
                        let pick = mutator.step();
                        let at = (pick % (ram.max(out.len()) as u64)) as usize;
                        if let Some(slot) = out.get_mut(at) {
                            *slot = (pick >> 40) as u8;
                        }
                    }
                    data.extend_from_slice(&out);
                }
            }
            one(&data);
        }
    }
}
