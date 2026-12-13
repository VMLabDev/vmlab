//! The body of the fuzz target `apple_udif` (card MC12-u): the reader
//! parses the restore image's `OS` member, a file from outside the
//! repository. [`one`] runs one input through it and must neither panic nor
//! hang on any input. `fuzz/fuzz_targets/apple_udif.rs` compiles this
//! module by its path and calls [`one`]; the tests run it for a fixed
//! number of iterations over a seeded mutator, so the merge bar fuzzes the
//! reader too, with no wall-clock limit.
//!
//! The first byte of an input chooses what the rest is ([`Mode`], modulo
//! its count): a whole image; patches to the made-up image's bytes; patches
//! to its block tables, put together again; or the text of its property
//! list. Patches start inside an image the reader accepts, so the fuzzer
//! needs no corpus. A patch is a two-byte offset, a length byte and that
//! many bytes.

use std::sync::OnceLock;

use super::super::apfs::Source;
use super::testing::{self, Parts, Plan};
use super::{Kind, SECTOR, Udif};

/// The made-up disk: 64 sectors, some of zeros, the rest of a pattern.
pub fn disk() -> Vec<u8> {
    let mut d = vec![0u8; 64 * SECTOR as usize];
    for (i, b) in d.iter_mut().enumerate() {
        let sector = i / SECTOR as usize;
        if !(20..28).contains(&sector) {
            *b = (i * 7 + i / 13) as u8;
        }
    }
    d
}

/// The plan of the made-up image: three parts, chunks of four sectors,
/// every kind.
pub fn plan() -> Plan {
    Plan {
        chunk: 4,
        parts: vec![("MBR".into(), 0), ("disk".into(), 1), ("end".into(), 60)],
        kinds: vec![Kind::Lzfse, Kind::Raw, Kind::Zlib],
    }
}

fn parts() -> &'static Parts {
    static PARTS: OnceLock<Parts> = OnceLock::new();
    PARTS.get_or_init(|| testing::parts(&disk(), &plan()))
}

/// The made-up image as bytes.
pub fn seed() -> &'static [u8] {
    static SEED: OnceLock<Vec<u8>> = OnceLock::new();
    SEED.get_or_init(|| testing::wrap(&disk(), &plan()))
}

/// What an input is, from its first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Image,
    Bytes,
    Tables,
    Xml,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Image, Mode::Bytes, Mode::Tables, Mode::Xml];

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

/// The input of `mode` with `patches`: the bytes of an image.
pub fn image(mode: Mode, patches: &[u8]) -> Vec<u8> {
    match mode {
        Mode::Image => patches.to_vec(),
        Mode::Bytes => {
            let mut out = seed().to_vec();
            patch(&mut out, patches);
            out
        }
        Mode::Tables => {
            let p = parts();
            let mut all: Vec<u8> = p.tables.iter().flat_map(|t| t.1.clone()).collect();
            patch(&mut all, patches);
            let mut tables = Vec::new();
            let mut at = 0;
            for (name, t) in &p.tables {
                tables.push((name.clone(), all[at..at + t.len()].to_vec()));
                at += t.len();
            }
            testing::assemble(&p.data, testing::plist(&tables).as_bytes(), p.sectors)
        }
        Mode::Xml => {
            let p = parts();
            let mut xml = testing::plist(&p.tables).into_bytes();
            patch(&mut xml, patches);
            testing::assemble(&p.data, &xml, p.sectors)
        }
    }
}

/// Run one input through the reader.
pub fn one(data: &[u8]) {
    let Some((&first, body)) = data.split_first() else {
        return;
    };
    let bytes = image(Mode::of(first), body);
    let Ok(u) = Udif::open(&bytes) else {
        return;
    };
    let size = u.size();
    assert_eq!(size, u.trailer.sectors * SECTOR);
    // Read the start, the end and a span in the middle, in pieces that
    // cross chunks, and past the end.
    let mut buf = vec![0u8; 3000];
    for at in [0, size / 2, size.saturating_sub(buf.len() as u64)] {
        let n = (size - at).min(buf.len() as u64) as usize;
        let _ = u.read_at(at, &mut buf[..n]);
    }
    assert!(u.read_at(size, &mut [0u8; 1]).is_err());
}
