//! The residency block of GZ27b (`residency.rs`): its encoding, its
//! bounds, and the lookup the SPIR-V of a sparse sample makes, against
//! codes laid out by hand.

use super::*;

fn level(across: u32, down: u32, tile: u32, size: (u32, u32)) -> ResidencyLevel {
    ResidencyLevel {
        across,
        down,
        tile: (tile, tile),
        size,
    }
}

#[test]
fn a_block_holds_the_header_and_one_bit_for_each_tile() {
    // Two levels of two layers: 3 by 2 tiles of 16, then one tile.
    let levels = [level(3, 2, 16, (40, 20)), level(1, 1, 16, (20, 10))];
    let mut codes = vec![0u8; 3 * 2 * 2 + 2];
    codes[4] = 1; // level 0, layer 0, row 1, column 1
    codes[6] = 1; // level 0, layer 1, row 0, column 0
    codes[13] = 1; // level 1, layer 1
    let b = encode(&levels, 2, &codes).unwrap();
    assert_eq!(b.len(), RESIDENCY_WORDS as usize);
    assert_eq!(b[0], 2 | (2 << 16));
    assert_eq!(
        &b[1..5],
        &[0, 3 | (2 << 16), 16 | (16 << 16), 40 | (20 << 16)]
    );
    assert_eq!(
        &b[5..9],
        &[12, 1 | (1 << 16), 16 | (16 << 16), 20 | (10 << 16)]
    );
    assert_eq!(
        b[RESIDENCY_HEADER as usize],
        (1 << 4) | (1 << 6) | (1 << 13)
    );
    // Each texel of the tile of a code.
    for (l, z, x, y, want) in [
        (0, 0, 16, 16, 1),
        (0, 0, 31, 19, 1),
        (0, 0, 15, 16, 0),
        (0, 0, 32, 16, 0),
        (0, 1, 0, 0, 1),
        (0, 1, 15, 15, 1),
        (0, 1, 16, 0, 0),
        (1, 0, 3, 3, 0),
        (1, 1, 19, 9, 1),
    ] {
        assert_eq!(
            lookup(&b, l, z, x, y),
            want,
            "level {l}, layer {z}, ({x}, {y})"
        );
    }
    // Clamped to the view: a texel past the level, a layer and a level
    // past the view's.
    assert_eq!(lookup(&b, 0, 0, 1000, 17), lookup(&b, 0, 0, 39, 17));
    assert_eq!(lookup(&b, 0, 7, 0, 0), 1);
    assert_eq!(lookup(&b, 9, 1, 0, 0), 1);
    assert_eq!(lookup(&b, 9, 0, 0, 0), 0);
}

#[test]
fn a_zero_block_is_a_texture_that_is_not_sparse() {
    let zero = vec![0u32; RESIDENCY_WORDS as usize];
    for (l, z, x, y) in [
        (0, 0, 0, 0),
        (3, 2, 100, 7),
        (u32::MAX, u32::MAX, u32::MAX, 0),
    ] {
        assert_eq!(lookup(&zero, l, z, x, y), 0);
    }
}

#[test]
fn a_block_refuses_what_it_cannot_hold() {
    let one = [level(1, 1, 64, (64, 64))];
    assert!(encode(&[], 1, &[]).is_err());
    assert!(encode(&one, 0, &[0]).is_err());
    assert!(encode(&one, 1 << 16, &[0]).is_err());
    // Codes that are not as many as the tiles.
    assert!(encode(&one, 1, &[0, 0]).is_err());
    // A field past its half, and an empty one.
    assert!(encode(&[level(1 << 16, 1, 1, (1, 1))], 1, &[0]).is_err());
    assert!(encode(&[level(1, 1, 0, (1, 1))], 1, &[0]).is_err());
    // More levels than the header, more tiles than the codes (GR8).
    let many = vec![level(1, 1, 1, (1, 1)); RESIDENCY_LEVELS as usize + 1];
    assert!(encode(&many, 1, &vec![0; many.len()]).is_err());
    let big = [level(256, 128, 64, (16384, 8192))];
    let e = encode(&big, 1, &vec![0; 256 * 128]).unwrap_err();
    assert!(e.contains("GR8"), "{e}");
    // The most a block holds.
    let full = [level(
        RESIDENCY_CODES,
        1,
        1,
        (RESIDENCY_CODES.min(0xffff), 1),
    )];
    let mut codes = vec![0u8; RESIDENCY_CODES as usize];
    codes[RESIDENCY_CODES as usize - 1] = 1;
    let b = encode(&full, 1, &codes).unwrap();
    assert_eq!(b[RESIDENCY_WORDS as usize - 1], 1 << 31);
}
