//! The decoder against streams of the reference encoder (`fixtures/`),
//! the `bvx1` form made from them, and hand-made streams for each refusal.

use super::*;

const LZVN_FIXTURE: &[u8] = include_bytes!("fixtures/lzvn.lzfse");
const FSE_FIXTURE: &[u8] = include_bytes!("fixtures/fse.lzfse");
const RAW_FIXTURE: &[u8] = include_bytes!("fixtures/raw.lzfse");
const RUN_FIXTURE: &[u8] = include_bytes!("fixtures/run.lzfse");

const WORDS: [&str; 24] = [
    "vmlab",
    "kernel",
    "collection",
    "boot",
    "stage",
    "the",
    "of",
    "a",
    "segment",
    "memory",
    "map",
    "tree",
    "trust",
    "cache",
    "entry",
    "level",
    "slide",
    "page",
    "region",
    "arguments",
    "serial",
    "port",
    "and",
    "to",
];

/// xorshift64*, as `fixtures/make-input.py` draws.
struct Draws(u64);

impl Iterator for Draws {
    type Item = u64;
    fn next(&mut self) -> Option<u64> {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        Some(self.0.wrapping_mul(0x2545_f491_4f6c_dd1d))
    }
}

fn text(seed: u64, length: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut draws = Draws(seed);
    while out.len() < length {
        let value = draws.next().unwrap();
        out.extend_from_slice(WORDS[(value % WORDS.len() as u64) as usize].as_bytes());
        out.push(if (value >> 32).is_multiple_of(11) {
            b'\n'
        } else {
            b' '
        });
    }
    out.truncate(length);
    out
}

fn noise(seed: u64, length: usize) -> Vec<u8> {
    Draws(seed).take(length).map(|v| (v >> 56) as u8).collect()
}

/// The magics of the blocks of a stream, read by their sizes.
fn magics(stream: &[u8]) -> Vec<[u8; 4]> {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let magic: [u8; 4] = stream[at..at + 4].try_into().unwrap();
        out.push(magic);
        let word = |offset: usize| {
            u32::from_le_bytes(stream[at + offset..at + offset + 4].try_into().unwrap()) as usize
        };
        let step = match &magic {
            b"bvx$" => return out,
            b"bvx-" => 8 + word(4),
            b"bvxn" => 12 + word(8),
            b"bvx2" => {
                let (header, size) = header_v2(&stream[at..]).unwrap();
                size + (header.literal_payload + header.lmd_payload) as usize
            }
            other => panic!("no block magic: {other:?}"),
        };
        at += step;
    }
}

/// A fixture, the input it was made from, and the magics of its blocks.
type Case = (&'static [u8], Vec<u8>, &'static [&'static [u8; 4]]);

#[test]
fn the_streams_of_the_reference_encoder_decode_to_their_inputs() {
    let cases: [Case; 4] = [
        (LZVN_FIXTURE, text(1, 3000), &[b"bvxn", b"bvx$"]),
        (FSE_FIXTURE, text(2, 120_000), &[b"bvx2", b"bvx2", b"bvx$"]),
        (RAW_FIXTURE, noise(3, 3000), &[b"bvx-", b"bvx$"]),
        (RUN_FIXTURE, vec![b'a'; 100_000], &[b"bvx2", b"bvx$"]),
    ];
    for (stream, input, blocks) in cases {
        let found = magics(stream);
        assert_eq!(found.iter().collect::<Vec<_>>(), blocks.to_vec());
        assert_eq!(decode(stream, input.len()).unwrap(), input);
    }
}

#[test]
fn the_v1_form_of_the_same_blocks_decodes_alike() {
    let mut v1 = Vec::new();
    let mut at = 0;
    for magic in magics(FSE_FIXTURE) {
        if &magic == b"bvx$" {
            v1.extend_from_slice(b"bvx$");
            break;
        }
        let (header, size) = header_v2(&FSE_FIXTURE[at..]).unwrap();
        let payload = (header.literal_payload + header.lmd_payload) as usize;
        let encoded = header.encode_v1();
        assert_eq!(encoded.len(), V1_HEADER);
        assert_eq!(header_v1(&encoded).unwrap(), header);
        v1.extend_from_slice(&encoded);
        v1.extend_from_slice(&FSE_FIXTURE[at + size..at + size + payload]);
        at += size + payload;
    }
    assert_eq!(decode(&v1, 120_000).unwrap(), text(2, 120_000));
}

#[test]
fn the_output_stops_at_its_limit() {
    for (stream, length) in [
        (FSE_FIXTURE, 120_000),
        (LZVN_FIXTURE, 3000),
        (RAW_FIXTURE, 3000),
        (RUN_FIXTURE, 100_000),
    ] {
        assert!(decode(stream, length).is_ok());
        let error = decode(stream, length - 1).unwrap_err();
        assert!(error.contains("more than"), "{error}");
    }
}

#[test]
fn every_prefix_is_refused() {
    for stream in [LZVN_FIXTURE, RAW_FIXTURE, RUN_FIXTURE] {
        for end in 0..stream.len() {
            assert!(decode(&stream[..end], 1 << 20).is_err(), "prefix {end}");
        }
    }
    for end in (0..FSE_FIXTURE.len()).step_by(97) {
        assert!(
            decode(&FSE_FIXTURE[..end], 1 << 20).is_err(),
            "prefix {end}"
        );
    }
}

#[test]
fn a_changed_byte_is_decoded_or_refused_and_never_panics() {
    for stream in [FSE_FIXTURE, LZVN_FIXTURE, RUN_FIXTURE] {
        let span = stream.len().min(600);
        for at in 0..span {
            for bit in [0x01u8, 0x10, 0x80] {
                let mut changed = stream.to_vec();
                changed[at] ^= bit;
                let _ = decode(&changed, 1 << 18);
            }
        }
    }
}

/// An LZVN block of `ops` that decodes to `raw` bytes.
fn lzvn(raw: u32, ops: &[u8]) -> Vec<u8> {
    let mut out = b"bvxn".to_vec();
    out.extend(raw.to_le_bytes());
    out.extend((ops.len() as u32).to_le_bytes());
    out.extend_from_slice(ops);
    out
}

fn raw(bytes: &[u8]) -> Vec<u8> {
    let mut out = b"bvx-".to_vec();
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

const EOS: [u8; 8] = [6, 0, 0, 0, 0, 0, 0, 0];

#[test]
fn a_match_reaches_into_an_earlier_block() {
    // A raw block, then an LZVN block of one small-distance match of 3
    // bytes from 3 back, and the end.
    let mut ops = vec![0x00, 0x03];
    ops.extend(EOS);
    let stream = [raw(b"abc"), lzvn(3, &ops), b"bvx$".to_vec()].concat();
    assert_eq!(decode(&stream, 16).unwrap(), b"abcabc");
    // A distance of 1 repeats the last byte: a small literal, then the
    // match.
    let mut ops = vec![0xe1, b'z', 0x08, 0x01];
    ops.extend(EOS);
    let stream = [lzvn(5, &ops), b"bvx$".to_vec()].concat();
    assert_eq!(decode(&stream, 16).unwrap(), b"zzzzz");
}

#[test]
fn the_refusals_name_their_cause() {
    let refuse = |stream: Vec<u8>, words: &str| {
        let error = decode(&stream, 1 << 16).unwrap_err();
        assert!(error.contains(words), "{error} lacks {words:?}");
    };
    refuse(Vec::new(), "inside a block header");
    refuse(b"bvx?".to_vec(), "no block magic");
    refuse(raw(b"abc"), "inside a block header");
    refuse([raw(b"abc"), b"bvx$x".to_vec()].concat(), "after its end");
    // A match before the start of the output.
    let mut ops = vec![0x00, 0x03];
    ops.extend(EOS);
    refuse([lzvn(3, &ops), b"bvx$".to_vec()].concat(), "past the start");
    // An undefined opcode.
    refuse(
        [lzvn(3, &[0x70]), b"bvx$".to_vec()].concat(),
        "undefined opcode",
    );
    // An LZVN block that makes fewer bytes than its header says.
    let mut ops = vec![0xe1, b'z'];
    ops.extend(EOS);
    refuse(
        [lzvn(2, &ops), b"bvx$".to_vec()].concat(),
        "its header says",
    );
    // An end opcode that is not at the end of the block.
    let mut ops = EOS.to_vec();
    ops.push(0);
    refuse([lzvn(0, &ops), b"bvx$".to_vec()].concat(), "not 8 bytes");
    // A raw block longer than the stream.
    let mut short = raw(b"abcd");
    short.truncate(10);
    refuse(short, "past the end");
}

#[test]
fn a_header_of_v2_is_checked_against_its_limits() {
    let (header, size) = header_v2(FSE_FIXTURE).unwrap();
    let payload_len = (header.literal_payload + header.lmd_payload) as usize;
    let payload = &FSE_FIXTURE[size..size + payload_len];
    let refuse = |change: &dyn Fn(&mut BlockHeader), words: &str| {
        let mut bad = header.clone();
        change(&mut bad);
        let mut out = Output {
            bytes: Vec::new(),
            limit: 1 << 20,
        };
        let error = lzfse_block(&bad, payload, &mut out).unwrap_err();
        assert!(error.contains(words), "{error} lacks {words:?}");
    };
    refuse(&|h: &mut BlockHeader| h.matches = 10_001, "matches");
    refuse(&|h: &mut BlockHeader| h.literals = 40_004, "literals");
    refuse(&|h: &mut BlockHeader| h.literals = 6, "multiple of 4");
    refuse(&|h: &mut BlockHeader| h.l_state = 64, "initial state");
    refuse(&|h: &mut BlockHeader| h.freq[0] = 65, "past its 64 states");
    refuse(&|h: &mut BlockHeader| h.raw_bytes -= 1, "its header says");
}
