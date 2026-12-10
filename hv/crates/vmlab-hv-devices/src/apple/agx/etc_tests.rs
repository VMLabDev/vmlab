//! The ETC2 and EAC decoder of GH6 (card GZ10), held to an independent
//! decoder through `etc_vectors.txt` (`hv/scripts/agx-oracle/etc_vectors.py`):
//! blocks of each mode of each format, with the pixels the oracle gives.

use super::etc::{Etc, decode_host, r11_values};
use super::miptree::{Element, Miptree, Shape, Tiling};

const VECTORS: &str = include_str!("etc_vectors.txt");

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The oracle's 8 bits of an 11-bit EAC value.
fn eac8(v: i32, signed: bool) -> u8 {
    if signed {
        ((v.clamp(-1023, 1024) + 1023) >> 3) as u8
    } else {
        (v.clamp(0, 2047) >> 3) as u8
    }
}

#[test]
fn every_vector_matches_the_oracle() {
    let mut count = std::collections::BTreeMap::new();
    for line in VECTORS.lines() {
        let mut parts = line.split(' ');
        let (fmt, block, want) = (
            parts.next().unwrap(),
            hex(parts.next().unwrap()),
            hex(parts.next().unwrap()),
        );
        *count.entry(fmt).or_insert(0) += 1;
        let etc = match fmt {
            "rgb8" => Etc::Rgb8,
            "rgb8a1" => Etc::Rgb8A1,
            "rgba8" => Etc::Rgba8,
            "r11" => Etc::R11 { signed: false },
            "r11s" => Etc::R11 { signed: true },
            "rg11" => Etc::Rg11 { signed: false },
            "rg11s" => Etc::Rg11 { signed: true },
            other => panic!("format {other}"),
        };
        assert_eq!(block.len(), etc.block_bytes(), "{line}");
        let mut out = [0u8; 64];
        etc.decode_block(&block, &mut out);
        match etc {
            Etc::Rgb8 | Etc::Rgb8A1 | Etc::Rgba8 => {
                let mut want = want.clone();
                if etc == Etc::Rgb8A1 {
                    // The oracle keeps the colour of a transparent pixel;
                    // the format makes it transparent black, as Mesa does.
                    for p in want.chunks_mut(4) {
                        if p[3] == 0 {
                            p.fill(0);
                        }
                    }
                }
                assert_eq!(&out[..64], &want[..], "{line}");
            }
            Etc::R11 { signed } | Etc::Rg11 { signed } => {
                let channels = etc.pixel_bytes() / 2;
                for c in 0..channels {
                    let half = &block[c * 8..c * 8 + 8];
                    let v = r11_values(u64::from_be_bytes(half.try_into().unwrap()), signed);
                    // The oracle takes a signed base of -128 as it is; the
                    // format says -127, one step of 8 away.
                    let slack = i32::from(signed && half[0] == 0x80);
                    for i in 0..16 {
                        let got = eac8(v[i], signed);
                        // The oracle's red is the first block, its green the
                        // second.
                        let w = want[i * 4 + c];
                        assert!(
                            (i32::from(got) - i32::from(w)).abs() <= slack,
                            "{line}: pixel {i} channel {c}: {got} for {w}"
                        );
                        // The 16 bits carry the 11 in their top.
                        let at = i * etc.pixel_bytes() + c * 2;
                        let wide = u16::from_le_bytes([out[at], out[at + 1]]);
                        if signed {
                            let w = i32::from(wide as i16);
                            assert_eq!(w.abs() >> 5, v[i].abs(), "{line}");
                            assert_eq!(w.signum(), v[i].signum(), "{line}");
                        } else {
                            assert_eq!(i32::from(wide >> 5), v[i], "{line}");
                        }
                    }
                }
            }
        }
    }
    // Every format, and for the RGB formats every mode, has vectors.
    assert_eq!(count["rgb8"], 40);
    assert_eq!(count["rgb8a1"], 48);
    assert_eq!(count["rgba8"], 20);
    assert_eq!(count["r11"], 32);
    assert_eq!(count["r11s"], 32);
    assert_eq!(count["rg11"], 16);
    assert_eq!(count["rg11s"], 16);
}

#[test]
fn blocks_by_hand() {
    let mut out = [0u8; 64];
    // All zero: individual mode, base colours 0, table 0, every index 0,
    // the modifier +2.
    Etc::Rgb8.decode_block(&[0; 8], &mut out);
    assert!(out.chunks(4).all(|p| p == [2, 2, 2, 255]));
    // Differential, base 31 in each channel with deltas 0, table 7 on both
    // halves, index 3 (-183) everywhere: 255 - 183 = 72.
    let v: u64 =
        (31 << 59) | (31 << 51) | (31 << 43) | (7 << 37) | (7 << 34) | (1 << 33) | 0xffff_ffff;
    Etc::Rgb8.decode_block(&v.to_be_bytes(), &mut out);
    assert!(out.chunks(4).all(|p| p == [72, 72, 72, 255]));
    // The same in RGB8A1 with bit 33, the opaque bit, clear: index 3 keeps
    // -183; index 2 is transparent black.
    let a1 = v & !(1 << 33);
    Etc::Rgb8A1.decode_block(&a1.to_be_bytes(), &mut out);
    assert!(out.chunks(4).all(|p| p == [72, 72, 72, 255]));
    let v2 = a1 & !0xffff; // high bits set, low clear: index 2
    Etc::Rgb8A1.decode_block(&v2.to_be_bytes(), &mut out);
    assert!(out.chunks(4).all(|p| p == [0, 0, 0, 0]));
    // EAC R11 unsigned: base 100, multiplier 0, table 13, index 4 (0):
    // 100 * 8 + 4 = 804, and 804 << 5 | 804 >> 6 in 16 bits.
    let eac: u64 = (100 << 56) | (13 << 48) | 0x9249_2492_4924; // every index 4
    let mut out = [0u8; 32];
    Etc::R11 { signed: false }.decode_block(&eac.to_be_bytes(), &mut out);
    let want = (804u16 << 5 | 804 >> 6).to_le_bytes();
    assert!(out.chunks(2).all(|p| p == want));
}

#[test]
fn a_level_is_cropped_to_its_pixels() {
    // 6 by 5 pixels: 2 by 2 blocks of RGB8, each all zero but for its base
    // red (individual mode, both halves), so each block is one colour.
    let mut blocks = Vec::new();
    for n in 0..4u64 {
        let v = (n << 60) | (n << 56);
        blocks.extend(v.to_be_bytes());
    }
    let out = Etc::Rgb8.decode_level(&blocks, 6, 5);
    assert_eq!(out.len(), 6 * 5 * 4);
    let red = |x: usize, y: usize| out[(y * 6 + x) * 4];
    assert_eq!(red(0, 0), 2);
    assert_eq!(red(5, 0), 17 + 2);
    assert_eq!(red(0, 4), 34 + 2);
    assert_eq!(red(5, 4), 51 + 2);
}

#[test]
fn a_mipmapped_image_decodes_level_by_level() {
    let s = Shape {
        tiling: Tiling::Gpu,
        element: Element::block(8, 4, 4),
        width: 20,
        height: 12,
        layers: 2,
        mipmapped: true,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: true,
        compressed: false,
        samples: 1,
    };
    let tree = Miptree::new(s).unwrap();
    let host = vec![0u8; tree.host_size() as usize];
    let out = decode_host(&tree, Etc::Rgb8, &host);
    let want: usize = tree
        .levels
        .iter()
        .map(|l| (l.width * l.height * l.layers * 4) as usize)
        .sum();
    assert_eq!(out.len(), want);
    assert!(out.chunks(4).all(|p| p == [2, 2, 2, 255]));
}
