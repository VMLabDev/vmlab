//! The body of the fuzz target `apple_decmpfs` (card #2237, N1 of #2223):
//! the reader of a compressed file ([`decompressed`], FB14) and the bare
//! LZVN decoder under it ([`lzfse::lzvn`]) parse the firmlink list of the
//! user's system volume, a file from outside the repository, and the
//! LZBITMAP decoder under it (kinds 13 and 14, card MC12e) the files of the
//! dyld shared cache in the user's OS cryptex. [`one`] runs
//! one input through them and must neither panic nor hang on any input.
//! `fuzz/fuzz_targets/apple_decmpfs.rs` compiles this module by its path
//! and calls [`one`]; the tests run it for a fixed number of iterations over
//! a seeded mutator, so the merge bar fuzzes the reader too, with no
//! wall-clock limit.
//!
//! The first byte of an input chooses what the rest is ([`Mode`], modulo
//! its count): an attribute and a resource fork of their own; patches to
//! the attribute or to the fork of one of the made-up compressed files of
//! [`seeds`], the second byte choosing which; or patches to a bare LZVN
//! stream, decoded to a length of the input's. The seeds are made-up files
//! in every kind the reader takes, so the fuzzer needs no corpus. A patch
//! is a three-byte offset, a length byte and that many bytes.

use std::sync::OnceLock;

use super::super::super::lzbitmap::testing::encode as lzbitmap;
use super::super::super::lzfse;
use super::super::super::testing::lzfse_raw;
use super::content::{DECMPFS_CHUNK, DECMPFS_MAGIC, MAX_FIRMLINKS, decompressed};

/// The made-up firmlink list most seeds compress.
pub const LIST: &[u8] = b"/Library\tLibrary\n/Users\tUsers\n/private/var\tprivate/var\n";

/// A made-up LZVN block (`lzfse/fixtures/lzvn.lzfse`, the reference
/// encoder's stream of made-up text): its header gives the decoded length
/// at 4 and the payload's at 8, then the payload, a bare LZVN stream.
const LZVN_BLOCK: &[u8] = include_bytes!("../../lzfse/fixtures/lzvn.lzfse");

/// The bare LZVN stream of [`LZVN_BLOCK`] and the length it decodes to.
pub fn lzvn_seed() -> (&'static [u8], usize) {
    let word = |at: usize| u32::from_le_bytes(LZVN_BLOCK[at..at + 4].try_into().unwrap()) as usize;
    (&LZVN_BLOCK[12..12 + word(8)], word(4))
}

/// A decmpfs attribute of `kind` for a file of `size` bytes, with `data`.
pub fn attribute(kind: u32, size: usize, data: &[u8]) -> Vec<u8> {
    let mut out = DECMPFS_MAGIC.to_le_bytes().to_vec();
    out.extend(kind.to_le_bytes());
    out.extend((size as u64).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// A resource fork of `pieces`: the table of their offsets, then them.
pub fn fork(pieces: &[Vec<u8>]) -> Vec<u8> {
    let mut at = 4 * (pieces.len() as u32 + 1);
    let mut out = at.to_le_bytes().to_vec();
    for p in pieces {
        at += p.len() as u32;
        out.extend(at.to_le_bytes());
    }
    for p in pieces {
        out.extend_from_slice(p);
    }
    out
}

fn zlib(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

/// The made-up file of two chunks, 64 KiB and the rest.
fn big() -> Vec<u8> {
    (0..DECMPFS_CHUNK as u32 + 4464)
        .map(|i| (i % 251) as u8)
        .collect()
}

/// One made-up compressed file: its attribute, its resource fork if it has
/// one, and the bytes it decodes to.
pub struct Seed {
    pub attr: Vec<u8>,
    pub fork: Option<Vec<u8>>,
    pub bytes: Vec<u8>,
}

/// The made-up compressed files: every kind the reader takes, each piece
/// compressed and stored, and the resource-fork kinds in one chunk and two.
pub fn seeds() -> &'static [Seed] {
    static SEEDS: OnceLock<Vec<Seed>> = OnceLock::new();
    SEEDS.get_or_init(|| {
        let (lzvn, raw) = lzvn_seed();
        let lzvn_bytes = lzfse::lzvn(lzvn, raw).unwrap();
        let big = big();
        let (head, tail) = big.split_at(DECMPFS_CHUNK);
        // A file of two chunks that LZBITMAP packs smaller than stored: a
        // pattern of 16 bytes, a period the encoder tries.
        let repeated: Vec<u8> = b"made-up pattern!"
            .iter()
            .copied()
            .cycle()
            .take(big.len())
            .collect();
        let (r_head, r_tail) = repeated.split_at(DECMPFS_CHUNK);
        let stored = |marker: u8, bytes: &[u8]| [&[marker][..], bytes].concat();
        let inline = |kind: u32, data: &[u8], bytes: &[u8]| Seed {
            attr: attribute(kind, bytes.len(), data),
            fork: None,
            bytes: bytes.to_vec(),
        };
        let forked = |kind: u32, pieces: &[Vec<u8>], bytes: &[u8]| Seed {
            attr: attribute(kind, bytes.len(), &[]),
            fork: Some(fork(pieces)),
            bytes: bytes.to_vec(),
        };
        vec![
            inline(1, LIST, LIST),
            inline(3, &zlib(LIST), LIST),
            inline(3, &stored(0xff, LIST), LIST),
            inline(7, lzvn, &lzvn_bytes),
            inline(7, &[lzvn, &[9; 44]].concat(), &lzvn_bytes),
            inline(7, &stored(0x06, LIST), LIST),
            inline(11, &lzfse_raw(LIST), LIST),
            inline(11, LZVN_BLOCK, &lzvn_bytes),
            inline(11, &stored(0xff, LIST), LIST),
            forked(8, &[lzvn.to_vec()], &lzvn_bytes),
            forked(8, &[stored(0x06, LIST)], LIST),
            forked(8, &[stored(0x06, head), stored(0x06, tail)], &big),
            forked(12, &[lzfse_raw(LIST)], LIST),
            forked(12, &[stored(0xff, head), lzfse_raw(tail)], &big),
            inline(13, &lzbitmap(LIST), LIST),
            inline(13, &stored(0x0f, LIST), LIST),
            forked(14, &[lzbitmap(LIST)], LIST),
            forked(14, &[lzbitmap(r_head), stored(0x0f, r_tail)], &repeated),
            forked(14, &[stored(0x0f, r_head), lzbitmap(r_tail)], &repeated),
        ]
    })
}

/// What an input is, from its first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Raw,
    Attr,
    Fork,
    Lzvn,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Raw, Mode::Attr, Mode::Fork, Mode::Lzvn];

    fn of(byte: u8) -> Mode {
        Mode::ALL[usize::from(byte) % Mode::ALL.len()]
    }

    /// The first byte of an input of this mode.
    pub fn byte(self) -> u8 {
        Mode::ALL.iter().position(|m| *m == self).unwrap() as u8
    }
}

/// Apply `patches` to `out`.
fn patch(out: &mut [u8], mut patches: &[u8]) {
    while let [a, b, c, len, rest @ ..] = patches {
        if out.is_empty() {
            return;
        }
        let at = (usize::from(*a) << 16 | usize::from(*b) << 8 | usize::from(*c)) % out.len();
        let take = usize::from(*len).min(rest.len());
        for (i, byte) in rest[..take].iter().enumerate() {
            if let Some(slot) = out.get_mut(at + i) {
                *slot = *byte;
            }
        }
        patches = &rest[take..];
    }
}

/// The attribute and the resource fork of an input of `mode` with `body`.
/// [`Mode::Lzvn`] has none.
pub fn file(mode: Mode, body: &[u8]) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    match mode {
        Mode::Raw => {
            let [hi, lo, rest @ ..] = body else {
                return Some((body.to_vec(), None));
            };
            let n = usize::from(u16::from_be_bytes([*hi, *lo])).min(rest.len());
            let (attr, fork) = rest.split_at(n);
            Some((attr.to_vec(), (!fork.is_empty()).then(|| fork.to_vec())))
        }
        Mode::Attr | Mode::Fork => {
            let (&which, patches) = body.split_first()?;
            let s = &seeds()[usize::from(which) % seeds().len()];
            let (mut attr, mut fork) = (s.attr.clone(), s.fork.clone());
            match (mode, fork.as_mut()) {
                (Mode::Fork, Some(f)) => patch(f, patches),
                _ => patch(&mut attr, patches),
            }
            Some((attr, fork))
        }
        Mode::Lzvn => None,
    }
}

/// Run one input through the reader.
pub fn one(data: &[u8]) {
    let Some((&first, body)) = data.split_first() else {
        return;
    };
    let mode = Mode::of(first);
    if mode == Mode::Lzvn {
        // Two bytes of the length to decode to, then patches to the seed.
        let (seed, raw) = lzvn_seed();
        let (want, patches) = match body {
            [hi, lo, rest @ ..] => (usize::from(u16::from_be_bytes([*hi, *lo])), rest),
            _ => (raw, body),
        };
        let mut src = seed.to_vec();
        patch(&mut src, patches);
        if let Ok(out) = lzfse::lzvn(&src, want) {
            assert_eq!(out.len(), want);
        }
        return;
    }
    let Some((attr, fork)) = file(mode, body) else {
        return;
    };
    if let Ok(out) = decompressed(&attr, fork.as_deref(), MAX_FIRMLINKS) {
        let size = u64::from_le_bytes(attr[8..16].try_into().unwrap());
        assert_eq!(out.len() as u64, size);
    }
}
