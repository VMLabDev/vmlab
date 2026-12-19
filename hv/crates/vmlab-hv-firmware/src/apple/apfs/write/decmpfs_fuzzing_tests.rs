//! The reader of a compressed file fuzzed for a fixed number of iterations
//! (card #2237): a seeded mutator over the made-up files of
//! [`decmpfs_fuzzing::seeds`]. No test here has a wall-clock limit: each
//! runs a fixed count of inputs.

use super::content::decompressed;
use super::decmpfs_fuzzing::{self, Mode};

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
        (self.next() % n.max(1) as u64) as usize
    }
}

/// The values at the edges of the reader's arithmetic: the kinds, the
/// markers of a stored piece, a chunk's length and the table's.
const NUMBERS: &[u64] = &[
    0,
    1,
    3,
    4,
    6,
    7,
    8,
    11,
    12,
    13,
    14,
    0x0f,
    0xff,
    0xffff,
    0x1_0000,
    0x1_0001,
    0x10_0000,
    0x7fff_ffff,
    0xffff_ffff,
    u64::MAX,
];

#[test]
fn every_seed_decodes_to_its_bytes() {
    for (i, s) in decmpfs_fuzzing::seeds().iter().enumerate() {
        assert_eq!(
            decompressed(&s.attr, s.fork.as_deref(), 1 << 20).unwrap(),
            s.bytes,
            "seed {i}"
        );
        // The input of each patch mode with no patch reads the seed again.
        for mode in [Mode::Attr, Mode::Fork] {
            let (attr, fork) = decmpfs_fuzzing::file(mode, &[i as u8]).unwrap();
            assert_eq!((&attr, &fork), (&s.attr, &s.fork), "seed {i} {mode:?}");
        }
    }
    let (lzvn, raw) = decmpfs_fuzzing::lzvn_seed();
    assert_eq!(
        super::super::super::lzfse::lzvn(lzvn, raw).unwrap().len(),
        raw
    );
}

#[test]
fn the_reader_survives_the_mutator() {
    let seeds = decmpfs_fuzzing::seeds();
    let mut rng = Rng(0x2237);
    for iteration in 0..6_000 {
        let mode = Mode::ALL[iteration % Mode::ALL.len()];
        let mut input = vec![mode.byte()];
        let which = rng.below(seeds.len());
        let span = match mode {
            Mode::Raw => {
                let s = &seeds[which];
                let mut body = s.attr.clone();
                let fork = s.fork.clone().unwrap_or_default();
                input.extend((body.len() as u16).to_be_bytes());
                body.extend(fork);
                let at = rng.below(body.len());
                body[at] ^= 1 << rng.below(8);
                input.extend(body);
                decmpfs_fuzzing::one(&input);
                continue;
            }
            Mode::Attr => {
                input.push(which as u8);
                seeds[which].attr.len()
            }
            Mode::Fork => {
                input.push(which as u8);
                seeds[which]
                    .fork
                    .as_ref()
                    .map_or(seeds[which].attr.len(), Vec::len)
            }
            Mode::Lzvn => {
                let (_, raw) = decmpfs_fuzzing::lzvn_seed();
                let want = match rng.below(4) {
                    0 => rng.below(0x1_0000),
                    _ => raw + rng.below(3) - 1,
                };
                input.extend((want as u16).to_be_bytes());
                decmpfs_fuzzing::lzvn_seed().0.len()
            }
        };
        for _ in 0..1 + rng.below(3) {
            let at = rng.below(span) as u32;
            input.extend(&at.to_be_bytes()[1..]);
            if rng.below(2) == 0 {
                let v = NUMBERS[rng.below(NUMBERS.len())];
                let bytes = match rng.below(3) {
                    0 => vec![v as u8],
                    1 => (v as u32).to_le_bytes().to_vec(),
                    _ => v.to_le_bytes().to_vec(),
                };
                input.push(bytes.len() as u8);
                input.extend(bytes);
            } else {
                let n = 1 + rng.below(4);
                input.push(n as u8);
                input.extend((0..n).map(|_| rng.next() as u8));
            }
        }
        decmpfs_fuzzing::one(&input);
    }
}
