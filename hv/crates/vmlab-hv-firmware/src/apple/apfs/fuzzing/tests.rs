//! The reader fuzzed for a fixed number of iterations (card MC12a): a
//! seeded mutator over the made-up container. No test here has a
//! wall-clock limit: each runs a fixed count of inputs.

use super::super::testing::{self, BS};
use super::*;

/// xorshift64*: the mutator's only source of choices, so a failure
/// reproduces from its iteration number.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

/// The values at the edges of the arithmetic.
const NUMBERS: &[u64] = &[
    0,
    1,
    2,
    7,
    8,
    0x3ff,
    0x400,
    0xfff,
    0x1000,
    0x1_0000,
    0xffff,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    0x0800_0000_0000_0000,
    u64::MAX,
];

/// Change one used block a few times. Half the time the block's checksum
/// is written again, so the change reaches past the checksum check.
fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut out = seed.to_vec();
    let block = BLOCKS[rng.below(BLOCKS.len())] as usize;
    let base = block * BS;
    for _ in 0..1 + rng.below(4) {
        let at = base + rng.below(BS);
        match rng.below(4) {
            0 => out[at] ^= 1 << rng.below(8),
            1 => out[at] = rng.next() as u8,
            2 => {
                let value = NUMBERS[rng.below(NUMBERS.len())];
                let bytes = if rng.below(2) == 0 {
                    (value as u32).to_le_bytes().to_vec()
                } else {
                    value.to_le_bytes().to_vec()
                };
                for (offset, byte) in bytes.into_iter().enumerate() {
                    if let Some(slot) = out.get_mut(at + offset) {
                        *slot = byte;
                    }
                }
            }
            _ => {
                let len = rng.below(64);
                let end = (at + len).min(base + BS);
                for b in &mut out[at..end] {
                    *b = 0;
                }
            }
        }
    }
    if rng.below(2) == 0 {
        super::super::object::seal_checksum(&mut out[base..base + BS]);
    }
    if rng.below(16) == 0 {
        out.truncate(rng.below(out.len()));
    }
    out
}

#[test]
fn the_seed_is_read_and_accepted() {
    let report = check::check(&seed());
    assert!(report.accepted(), "{report}");
    let mut raw = vec![0];
    raw.extend_from_slice(seed());
    one(&raw);
    one(&[]);
    one(&[0; 4096]);
    // A patch input with no patches is the seed itself.
    assert_eq!(patched(&[]), seed());
}

#[test]
fn a_patch_lands_where_it_says() {
    // Block index 15 is the Preboot volume's superblock: its magic, and
    // the checksum written again.
    let out = patched(&[0x80 | 15, 0, 32, 4, 0, 0, 0, 0]);
    let at = testing::PRE_SB as usize * BS;
    assert_eq!(&out[at + 32..at + 36], &[0, 0, 0, 0]);
    assert!(super::super::object::checksum_ok(&out[at..at + BS]));
    let report = check::check(&out.as_slice());
    assert!(report.refuses(&check::rules::APFS_MAGIC), "{report}");
}

#[test]
fn the_reader_survives_the_mutator() {
    let mut rng = Rng(0x1714);
    for _ in 0..3_000 {
        let mut data = vec![0];
        data.extend(mutate(&mut rng, seed()));
        one(&data);
    }
}

#[test]
fn the_reader_survives_random_patches() {
    let mut rng = Rng(0x1714_0001);
    for _ in 0..3_000 {
        let mut data = vec![1];
        for _ in 0..1 + rng.below(3) {
            let len = rng.below(16);
            data.extend([
                rng.next() as u8,
                rng.next() as u8,
                rng.next() as u8,
                len as u8,
            ]);
            for _ in 0..len {
                let value = NUMBERS[rng.below(NUMBERS.len())];
                data.push(if rng.below(2) == 0 {
                    value as u8
                } else {
                    rng.next() as u8
                });
            }
        }
        one(&data);
    }
}
