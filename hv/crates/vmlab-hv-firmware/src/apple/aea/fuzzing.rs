//! The body of the fuzz target `apple_aea` (card #3259): the reader parses
//! an image of the user's restore image. [`one`] runs one input through it
//! and must neither panic nor hang on any input.
//! `fuzz/fuzz_targets/apple_aea.rs` compiles this module by its path and
//! calls [`one`]; the tests run it for a fixed number of iterations.
//!
//! The first byte of an input chooses what the rest is, modulo four: a
//! whole archive; patches to the bytes of a sealed one, which its MACs
//! refuse; patches to its root header, its tables and its segments before
//! it is sealed, so that the reader finds them authentic; or patches to its
//! fields. A patch is a two-byte offset, a length byte and that many bytes.

use std::sync::OnceLock;

use super::super::apfs::Source;
use super::testing::{Parts, Plan};
use super::{Aea, Compression, KEY, fields};

/// The made-up key of the seeds.
pub const SEED_KEY: [u8; KEY] = [7; KEY];

/// The made-up file: runs of one byte, which compress, and a pattern, which
/// does not.
pub fn file() -> Vec<u8> {
    let pattern = |i: u32| (i.wrapping_mul(i).wrapping_mul(0x9e37_79b1) >> 24) as u8;
    (0..9500)
        .map(|i| if i / 1000 % 3 == 1 { pattern(i) } else { 3 })
        .collect()
}

fn parts(which: u8) -> &'static Parts {
    static PARTS: OnceLock<Vec<Parts>> = OnceLock::new();
    let all = PARTS.get_or_init(|| {
        Compression::ALL
            .map(|compression| {
                Parts::cut(
                    &file(),
                    &Plan {
                        compression,
                        ..Plan::default()
                    },
                )
            })
            .to_vec()
    });
    &all[usize::from(which) % all.len()]
}

/// Apply `patches` to `parts`, taken as one run of bytes.
fn patch(parts: &mut [&mut [u8]], mut patches: &[u8]) {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    while let [hi, lo, n, rest @ ..] = patches {
        let take = usize::from(*n).min(rest.len());
        for (i, b) in rest[..take].iter().enumerate() {
            let mut at = (usize::from(u16::from_be_bytes([*hi, *lo])) + i) % len.max(1);
            for p in parts.iter_mut() {
                match p.get_mut(at) {
                    Some(slot) => {
                        *slot = *b;
                        break;
                    }
                    None => at -= p.len(),
                }
            }
        }
        patches = &rest[take..];
    }
}

/// The archive that the input `data` stands for.
pub fn archive(data: &[u8]) -> Vec<u8> {
    let [first, body @ ..] = data else {
        return Vec::new();
    };
    let mut parts = parts(first / 4).clone();
    match first % 4 {
        0 => return body.to_vec(),
        1 => {
            let mut out = parts.seal(&SEED_KEY);
            patch(&mut [&mut out], body);
            return out;
        }
        2 => {
            let Parts { root, clusters, .. } = &mut parts;
            let mut all: Vec<&mut [u8]> = vec![root];
            for c in clusters {
                all.push(&mut c.table);
                all.extend(c.segments.iter_mut().map(Vec::as_mut_slice));
            }
            patch(&mut all, body);
        }
        _ => patch(&mut [&mut parts.fields], body),
    }
    parts.seal(&SEED_KEY)
}

/// Run one input through the reader.
pub fn one(data: &[u8]) {
    let bytes = archive(data);
    let _ = fields(&bytes);
    let Ok(a) = Aea::open(&bytes, &SEED_KEY) else {
        return;
    };
    let size = a.size();
    let mut buf = vec![0; 3000];
    for at in [0, size / 2, size.saturating_sub(buf.len() as u64)] {
        let n = (size - at).min(buf.len() as u64) as usize;
        let _ = a.read_at(at, &mut buf[..n]);
    }
    assert!(a.read_at(size, &mut [0]).is_err());
}
