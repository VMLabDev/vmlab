//! The body of the fuzz target `apple_apfs` (card MC12a, AW12): the reader
//! parses a container from outside the repository, the user's restore
//! image (BR2) and later the disk the template build composes. [`one`]
//! runs one input through the reader, the checker and the comparison of
//! BD4, and must neither panic nor hang on any input.
//! `fuzz/fuzz_targets/apple_apfs.rs` compiles these modules by their paths
//! and calls [`one`]; the tests below run it for a fixed number of
//! iterations over a seeded mutator, so the merge bar fuzzes the reader
//! too, with no wall-clock limit.
//!
//! The first byte of an input chooses what the rest is: zero, a container
//! from block zero; any other value, a list of patches to the made-up
//! container of [`testing`], so that the fuzzer starts inside a container
//! that the checker accepts with no corpus at all (a seed with an Image4
//! header may not be in the checkout, C2). A patch is a block byte (its
//! index into [`BLOCKS`], its high bit asking for the block's checksum to be
//! written again), a two-byte offset, a length byte and that many bytes.

use std::sync::OnceLock;

use super::check;
use super::container::Container;
use super::object;
use super::seal;
use super::testing::{self, BS};
use super::volume;

/// The blocks of the made-up container that hold something.
pub const BLOCKS: &[u64] = &[
    0,
    testing::MAP_BLOCK,
    testing::SB_BLOCK,
    testing::SPACEMAN_BLOCK,
    testing::REAPER_BLOCK,
    testing::NX_OMAP,
    testing::NX_OMAP_TREE,
    testing::SYS_SB,
    testing::SYS_OMAP,
    testing::SYS_OMAP_TREE,
    testing::SYS_ROOT,
    testing::SYS_LEAF_A,
    testing::SYS_LEAF_B,
    testing::SYS_INTEGRITY,
    testing::SYS_FEXT,
    testing::PRE_SB,
    testing::PRE_OMAP,
    testing::PRE_OMAP_TREE,
    testing::PRE_ROOT,
    testing::PRE_DATA,
    testing::IP_FQ_BLOCK,
    testing::MAIN_FQ_BLOCK,
    testing::IP_BM_BASE,
    testing::IP_BM_BASE + 16,
    testing::IP_BM_BASE + 17,
];

/// The made-up container as bytes, up to its last used block.
pub fn seed() -> &'static [u8] {
    static SEED: OnceLock<Vec<u8>> = OnceLock::new();
    SEED.get_or_init(|| {
        let mut data = testing::container().data;
        data.truncate(testing::SEED_BLOCKS as usize * BS);
        data
    })
}

/// The made-up container with `patches` applied.
pub fn patched(mut patches: &[u8]) -> Vec<u8> {
    let mut out = seed().to_vec();
    while let [block, hi, lo, len, rest @ ..] = patches {
        let index = usize::from(block & 0x7f) % BLOCKS.len();
        let base = BLOCKS[index] as usize * BS;
        let offset = usize::from(u16::from_be_bytes([*hi, *lo])) % BS;
        let take = usize::from(*len).min(rest.len());
        for (i, b) in rest[..take].iter().enumerate() {
            if offset + i < BS {
                out[base + offset + i] = *b;
            }
        }
        if block & 0x80 != 0 {
            object::seal_checksum(&mut out[base..base + BS]);
        }
        patches = &rest[take..];
    }
    out
}

/// Run one input: a container, or patches to the made-up one.
pub fn one(data: &[u8]) {
    match data.split_first() {
        Some((0, container)) => read(container),
        Some((_, patches)) => read(&patched(patches)),
        None => read(&[]),
    }
}

/// Run one container through the reader, the checker and the comparison.
pub fn read(data: &[u8]) {
    let report = check::check(&data);
    for v in &report.violations {
        assert!(!v.rule.is_empty());
    }
    if let Ok(c) = Container::open(&data) {
        assert!(c.block_size >= 4096 && c.block_size <= 65536);
        if let Ok(volumes) = volume::volumes(&c) {
            for v in volumes.into_iter().flatten() {
                for path in ["", "private-dir", "boot/root_hash.img4", "hello.txt"] {
                    if let Ok(id) = v.lookup(&c, path)
                        && let Ok(bytes) = v.read_file(&c, id)
                    {
                        assert!(bytes.len() as u64 <= volume::MAX_FILE);
                    }
                }
                let _ = v.integrity(&c);
            }
        }
    }
    let _ = seal::compare(
        &data,
        &seal::Inputs {
            root_hash_file: testing::ROOT_HASH_FILE,
            system_volume: None,
        },
    );
}

#[cfg(test)]
mod tests;
