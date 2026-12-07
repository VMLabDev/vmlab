//! The readers of the boot set fuzzed for a fixed number of iterations
//! (card #1699): a seeded mutator over seeds of each mode, built here in
//! memory. No test here has a wall-clock limit: each runs a fixed count of
//! inputs.

use super::super::adt::{Foreign, Node, encode_foreign};
use super::super::testing::{im4p, kernel_collection, lzfse_raw};
use super::*;

const LZVN: &[u8] = include_bytes!("../lzfse/fixtures/lzvn.lzfse");
const FSE: &[u8] = include_bytes!("../lzfse/fixtures/fse.lzfse");
const RAW: &[u8] = include_bytes!("../lzfse/fixtures/raw.lzfse");
const RUN: &[u8] = include_bytes!("../lzfse/fixtures/run.lzfse");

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

/// The values at the edges of the arithmetic, written as 32-bit and
/// 64-bit words.
const NUMBERS: &[u64] = &[
    0,
    1,
    3,
    4,
    7,
    8,
    0x7f,
    0x80,
    0xff,
    0x3ff,
    0x400,
    0x4000,
    0xf_ffff,
    0x10_0000,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    0xffff_fe00_0700_4000,
    u64::MAX,
];

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut out = seed.to_vec();
    for _ in 0..1 + rng.below(4) {
        if out.is_empty() {
            out.push(rng.next() as u8);
            continue;
        }
        let at = rng.below(out.len());
        match rng.below(6) {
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
            3 => {
                let end = (at + 1 + rng.below(64)).min(out.len());
                out.drain(at..end);
            }
            4 => {
                let count = 1 + rng.below(16);
                let byte = rng.next() as u8;
                for _ in 0..count {
                    out.insert(at, byte);
                }
            }
            _ => out.truncate(at),
        }
    }
    out
}

fn seeds() -> Vec<Vec<u8>> {
    let program = [0xd503_201fu32, 0x1400_0000]; // nop; b .
    let program: Vec<u8> = program.iter().flat_map(|w| w.to_le_bytes()).collect();
    let collection = kernel_collection(0xffff_fe00_0700_4000, &program, 2);
    vec![
        input(Mode::Container, &im4p("krnl", RUN, Some((1, 100_000)))),
        input(Mode::Container, &im4p("trst", b"made up", None)),
        input(Mode::Stream, LZVN),
        input(Mode::Stream, FSE),
        input(Mode::Stream, RAW),
        input(Mode::Stream, RUN),
        input(Mode::MachO, &collection),
        input(Mode::Kernel, &collection),
        input(
            Mode::Kernel,
            &im4p(
                "krnl",
                &lzfse_raw(&collection),
                Some((1, collection.len() as u64)),
            ),
        ),
        input(
            Mode::TrustCache,
            &im4p("trst", &lzfse_raw(b"a trust cache"), None),
        ),
        input(Mode::DeviceTree, &made_up_tree()),
        input(Mode::DeviceTree, &im4p("dtre", &made_up_tree(), None)),
    ]
}

/// A made-up tree with the template flag on two properties (card MC4).
fn made_up_tree() -> Vec<u8> {
    let root = Node::new("device-tree")
        .u32("#address-cells", 2)
        .with(
            Node::new("arm-io")
                .cells("ranges", &[0, 0, 0, 2, 0, 6])
                .with(Node::new("uart0").cells("reg", &[0x3520_0000, 0, 0x4000, 0])),
        )
        .with(
            Node::new("chosen")
                .u64("dram-size", 0)
                .bytes("random-seed", &[0; 8]),
        )
        .with(Node::new("vmlab"));
    encode_foreign(&Foreign {
        root,
        templates: vec![
            ("/chosen".into(), "dram-size".into()),
            ("/chosen".into(), "random-seed".into()),
        ],
    })
    .unwrap()
}

#[test]
fn the_seeds_are_read_by_their_modes() {
    let seeds = seeds();
    assert!(im4p::unwrap(&seeds[0][1..], LIMIT).is_ok());
    assert!(lzfse::decode(&seeds[3][1..], LIMIT).is_ok());
    let collection = boot_set::kernel_collection(&seeds[8][1..]).unwrap();
    assert!(collection.unpacked);
    assert_eq!(collection.kind.as_deref(), Some("krnl"));
    assert_eq!(collection.image.entries.len(), 1);
    assert_eq!(collection.image.entries[0].id, "com.apple.kernel");
    assert_eq!(
        boot_set::trust_cache(&seeds[9][1..]).unwrap(),
        b"a trust cache"
    );
    let tree = boot_set::device_tree(&seeds[11][1..]).unwrap();
    assert_eq!(tree.templates.len(), 2);
    assert_eq!(boot_set::device_tree(&seeds[10][1..]).unwrap(), tree);
    for seed in &seeds {
        one(seed);
    }
}

#[test]
fn the_readers_survive_the_mutator() {
    let seeds = seeds();
    let mut rng = Rng(0x1699);
    for iteration in 0..20_000 {
        let seed = &seeds[iteration % seeds.len()];
        let mut data = mutate(&mut rng, seed);
        // Keep the mode byte of the seed most of the time.
        if rng.below(8) != 0 && !data.is_empty() {
            data[0] = seed[0];
        }
        one(&data);
    }
}

#[test]
fn a_kernel_file_that_is_not_a_file_set_is_refused() {
    let program = 0x1400_0000u32.to_le_bytes();
    let mut collection = kernel_collection(0xffff_fe00_0700_4000, &program, 0);
    collection[12] = 2; // MH_EXECUTE
    let error = boot_set::kernel_collection(&collection).unwrap_err();
    assert!(error.contains("not a kernel collection"), "{error}");
}
