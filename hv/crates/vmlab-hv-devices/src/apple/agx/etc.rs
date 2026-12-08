//! The ETC2 and EAC formats decoded on the host CPU at upload (phase asahi
//! GS1, card GZ10, GH6 of `hv/docs/plans/phase-asahi/GS1-GPU.md`): GZ1
//! measured that neither helios's RADV nor CI's lavapipe has them, while
//! both have the BC formats (`GZ1-REPORT.md`).
//!
//! A block is 4 by 4 pixels. ETC2 RGB8 is 64 bits in five modes (the
//! individual and differential modes of ETC1, and T, H and planar, which an
//! overflowing differential sum selects); RGB8A1 has no individual mode and
//! puts an opaque flag in the differential bit; RGBA8 is an 8-bit EAC block
//! for alpha before an RGB8 block; R11 and RG11 are one or two 11-bit EAC
//! blocks. The output is what the host samples instead: RGBA8 for the three
//! ETC2 formats (sRGB is the host format's, the bytes are the same), and 16
//! bits a channel, unsigned or signed, for R11 and RG11.
//!
//! Sources: the Khronos Data Format Specification 1.3, section "ETC2
//! Compressed Texture Image Formats", and Mesa at `mesa-26.3.1`
//! (`src/mesa/main/texcompress_etc.c`, MIT), read for the tables and bit
//! positions under D3; nothing copied. The tests hold this decoder to an
//! independent one (the `texture2ddecoder` package) through vectors that
//! `hv/scripts/agx-oracle/etc_vectors.py` generates.

/// The ETC2 and EAC formats, by the descriptor's `Channels`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Etc {
    Rgb8,
    Rgb8A1,
    Rgba8,
    R11 { signed: bool },
    Rg11 { signed: bool },
}

impl Etc {
    /// The format of `Channels` and `Type` (`Snorm` is 1), or `None` for one
    /// that is not ETC2 or EAC.
    pub fn of(channels: u64, kind: u64) -> Option<Etc> {
        let signed = kind == 1;
        Some(match channels {
            0x58 => Etc::Rgb8,
            0x59 => Etc::Rgba8,
            0x5a => Etc::Rgb8A1,
            0x5b => Etc::R11 { signed },
            0x5c => Etc::Rg11 { signed },
            _ => return None,
        })
    }

    /// Bytes of a block.
    pub fn block_bytes(self) -> usize {
        match self {
            Etc::Rgb8 | Etc::Rgb8A1 | Etc::R11 { .. } => 8,
            Etc::Rgba8 | Etc::Rg11 { .. } => 16,
        }
    }

    /// Bytes of a decoded pixel.
    pub fn pixel_bytes(self) -> usize {
        match self {
            Etc::R11 { .. } => 2,
            _ => 4,
        }
    }

    /// Decode one block into its 16 pixels, row by row.
    pub fn decode_block(self, block: &[u8], out: &mut [u8]) {
        let px = self.pixel_bytes();
        match self {
            Etc::Rgb8 | Etc::Rgb8A1 => {
                let rgba = rgb_block(word(&block[..8]), self == Etc::Rgb8A1);
                for (i, p) in rgba.iter().enumerate() {
                    out[i * 4..i * 4 + 4].copy_from_slice(p);
                }
            }
            Etc::Rgba8 => {
                let rgba = rgb_block(word(&block[8..16]), false);
                let alpha = eac_block(word(&block[..8]));
                for (i, p) in rgba.iter().enumerate() {
                    let a = (alpha[i] as i32).clamp(0, 255) as u8;
                    out[i * 4..i * 4 + 4].copy_from_slice(&[p[0], p[1], p[2], a]);
                }
            }
            Etc::R11 { signed } | Etc::Rg11 { signed } => {
                let channels = px / 2;
                for c in 0..channels {
                    let v = r11_block(word(&block[c * 8..c * 8 + 8]), signed);
                    for (i, v) in v.iter().enumerate() {
                        out[i * px + c * 2..i * px + c * 2 + 2].copy_from_slice(&v.to_le_bytes());
                    }
                }
            }
        }
    }

    /// Decode the blocks of a level, `width` by `height` pixels in rows of
    /// `width.div_ceil(4)` blocks, into tight rows of pixels.
    pub fn decode_level(self, blocks: &[u8], width: u32, height: u32) -> Vec<u8> {
        let (w, h) = (width as usize, height as usize);
        let px = self.pixel_bytes();
        let across = w.div_ceil(4);
        let mut out = vec![0u8; w * h * px];
        let mut one = [0u8; 64];
        for by in 0..h.div_ceil(4) {
            for bx in 0..across {
                let at = (by * across + bx) * self.block_bytes();
                self.decode_block(&blocks[at..at + self.block_bytes()], &mut one);
                for y in 0..4 {
                    for x in 0..4 {
                        let (gx, gy) = (bx * 4 + x, by * 4 + y);
                        if gx < w && gy < h {
                            let src = (y * 4 + x) * px;
                            let dst = (gy * w + gx) * px;
                            out[dst..dst + px].copy_from_slice(&one[src..src + px]);
                        }
                    }
                }
            }
        }
        out
    }
}

fn word(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.try_into().unwrap())
}

fn bits(v: u64, start: u32, size: u32) -> i32 {
    ((v >> start) & ((1 << size) - 1)) as i32
}

fn clamp8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// The modifiers of ETC1's tables: `a`, `b`, `-a`, `-b` for a pixel index
/// of 0 to 3.
const ETC1: [[i32; 4]; 8] = [
    [2, 8, -2, -8],
    [5, 17, -5, -17],
    [9, 29, -9, -29],
    [13, 42, -13, -42],
    [18, 60, -18, -60],
    [24, 80, -24, -80],
    [33, 106, -33, -106],
    [47, 183, -47, -183],
];

/// The distances of the T and H modes.
const DISTANCE: [i32; 8] = [3, 6, 11, 16, 23, 32, 41, 64];

/// The 16 tables of EAC's modifiers.
const EAC: [[i32; 8]; 16] = [
    [-3, -6, -9, -15, 2, 5, 8, 14],
    [-3, -7, -10, -13, 2, 6, 9, 12],
    [-2, -5, -8, -13, 1, 4, 7, 12],
    [-2, -4, -6, -13, 1, 3, 5, 12],
    [-3, -6, -8, -12, 2, 5, 7, 11],
    [-3, -7, -9, -11, 2, 6, 8, 10],
    [-4, -7, -8, -11, 3, 6, 7, 10],
    [-3, -5, -8, -11, 2, 4, 7, 10],
    [-2, -6, -8, -10, 1, 5, 7, 9],
    [-2, -5, -8, -10, 1, 4, 7, 9],
    [-2, -4, -8, -10, 1, 3, 7, 9],
    [-2, -5, -7, -10, 1, 4, 6, 9],
    [-3, -4, -7, -10, 2, 3, 6, 9],
    [-1, -2, -3, -10, 0, 1, 2, 9],
    [-4, -6, -8, -9, 3, 5, 7, 8],
    [-3, -5, -7, -9, 2, 4, 6, 8],
];

fn ext4(c: i32) -> i32 {
    c << 4 | c
}

fn ext5(c: i32) -> i32 {
    c << 3 | c >> 2
}

fn ext6(c: i32) -> i32 {
    c << 2 | c >> 4
}

fn ext7(c: i32) -> i32 {
    c << 1 | c >> 6
}

/// The 2-bit index of pixel (`x`, `y`): pixels are numbered down the
/// columns, the high bits in bits 31..16, the low in 15..0.
fn index2(v: u64, x: usize, y: usize) -> usize {
    let i = (x * 4 + y) as u32;
    (((v >> (16 + i)) & 1) << 1 | ((v >> i) & 1)) as usize
}

/// The three-bit signed delta of the differential mode.
fn delta(d: i32) -> i32 {
    if d >= 4 { d - 8 } else { d }
}

/// One ETC2 RGB8 block (or RGB8A1 with `punch`), as RGBA8 pixels row by
/// row.
fn rgb_block(v: u64, punch: bool) -> [[u8; 4]; 16] {
    let mut out = [[0u8; 4]; 16];
    let flag = bits(v, 33, 1) == 1;
    // RGB8A1 has no individual mode: its bit 33 is the opaque flag.
    let (differential, opaque) = if punch { (true, flag) } else { (flag, true) };
    let (r, g, b) = (bits(v, 59, 5), bits(v, 51, 5), bits(v, 43, 5));
    let (dr, dg, db) = (
        delta(bits(v, 56, 3)),
        delta(bits(v, 48, 3)),
        delta(bits(v, 40, 3)),
    );
    let outside = |c: i32| !(0..=31).contains(&c);
    let transparent = |idx: usize| punch && !opaque && idx == 2;
    if differential && outside(r + dr) {
        // T: a colour, and a second with the distance either side.
        let c1 = [
            ext4(bits(v, 59, 2) << 2 | bits(v, 56, 2)),
            ext4(bits(v, 52, 4)),
            ext4(bits(v, 48, 4)),
        ];
        let c2 = [
            ext4(bits(v, 44, 4)),
            ext4(bits(v, 40, 4)),
            ext4(bits(v, 36, 4)),
        ];
        let d = DISTANCE[(bits(v, 34, 2) << 1 | bits(v, 32, 1)) as usize];
        let paint = [c1, c2.map(|c| c + d), c2, c2.map(|c| c - d)];
        paint_pixels(v, &paint, transparent, &mut out);
    } else if differential && outside(g + dg) {
        // H: two colours, each with the distance either side.
        let c1 = [
            ext4(bits(v, 59, 4)),
            ext4(bits(v, 56, 3) << 1 | bits(v, 52, 1)),
            ext4(bits(v, 51, 1) << 3 | bits(v, 47, 3)),
        ];
        let c2 = [
            ext4(bits(v, 43, 4)),
            ext4(bits(v, 39, 4)),
            ext4(bits(v, 35, 4)),
        ];
        let value = |c: [i32; 3]| c[0] << 16 | c[1] << 8 | c[2];
        let low = i32::from(value(c1) >= value(c2));
        let d = DISTANCE[(bits(v, 34, 1) << 2 | bits(v, 32, 1) << 1 | low) as usize];
        let paint = [
            c1.map(|c| c + d),
            c1.map(|c| c - d),
            c2.map(|c| c + d),
            c2.map(|c| c - d),
        ];
        paint_pixels(v, &paint, transparent, &mut out);
    } else if differential && outside(b + db) {
        // Planar: a colour at the origin, one at x = 4 and one at y = 4.
        let o = [
            ext6(bits(v, 57, 6)),
            ext7(bits(v, 56, 1) << 6 | bits(v, 49, 6)),
            ext6(bits(v, 48, 1) << 5 | bits(v, 43, 2) << 3 | bits(v, 39, 3)),
        ];
        let h = [
            ext6(bits(v, 34, 5) << 1 | bits(v, 32, 1)),
            ext7(bits(v, 25, 7)),
            ext6(bits(v, 19, 6)),
        ];
        let vv = [
            ext6(bits(v, 13, 6)),
            ext7(bits(v, 6, 7)),
            ext6(bits(v, 0, 6)),
        ];
        for y in 0..4 {
            for x in 0..4 {
                let p = &mut out[y * 4 + x];
                for c in 0..3 {
                    let xi = x as i32;
                    let yi = y as i32;
                    p[c] = clamp8((xi * (h[c] - o[c]) + yi * (vv[c] - o[c]) + 4 * o[c] + 2) >> 2);
                }
                p[3] = 255;
            }
        }
    } else {
        // Individual or differential: two half-blocks, a base colour and a
        // table each.
        let bases = if differential {
            [
                [ext5(r), ext5(g), ext5(b)],
                [ext5(r + dr), ext5(g + dg), ext5(b + db)],
            ]
        } else {
            [
                [
                    ext4(bits(v, 60, 4)),
                    ext4(bits(v, 52, 4)),
                    ext4(bits(v, 44, 4)),
                ],
                [
                    ext4(bits(v, 56, 4)),
                    ext4(bits(v, 48, 4)),
                    ext4(bits(v, 40, 4)),
                ],
            ]
        };
        let tables = [bits(v, 37, 3) as usize, bits(v, 34, 3) as usize];
        let flip = bits(v, 32, 1) == 1;
        for y in 0..4 {
            for x in 0..4 {
                let idx = index2(v, x, y);
                if transparent(idx) {
                    continue;
                }
                let half = usize::from(if flip { y >= 2 } else { x >= 2 });
                let mut m = ETC1[tables[half]][idx];
                // Not opaque: the small modifiers are 0.
                if punch && !opaque && idx % 2 == 0 {
                    m = 0;
                }
                let base = bases[half];
                out[y * 4 + x] = [
                    clamp8(base[0] + m),
                    clamp8(base[1] + m),
                    clamp8(base[2] + m),
                    255,
                ];
            }
        }
    }
    out
}

fn paint_pixels(
    v: u64,
    paint: &[[i32; 3]; 4],
    transparent: impl Fn(usize) -> bool,
    out: &mut [[u8; 4]; 16],
) {
    for y in 0..4 {
        for x in 0..4 {
            let idx = index2(v, x, y);
            if transparent(idx) {
                continue;
            }
            let p = paint[idx];
            out[y * 4 + x] = [clamp8(p[0]), clamp8(p[1]), clamp8(p[2]), 255];
        }
    }
}

/// The 3-bit index of pixel (`x`, `y`) of an EAC block, pixels numbered
/// down the columns from bit 47.
fn index3(v: u64, x: usize, y: usize) -> usize {
    let i = (x * 4 + y) as u32;
    ((v >> (45 - 3 * i)) & 7) as usize
}

/// The parts of an EAC block: base, multiplier, table.
fn eac_parts(v: u64) -> (i32, i32, &'static [i32; 8]) {
    (
        bits(v, 56, 8),
        bits(v, 52, 4),
        &EAC[bits(v, 48, 4) as usize],
    )
}

/// An 8-bit EAC block, row by row, before the clamp.
fn eac_block(v: u64) -> [i32; 16] {
    let (base, mult, table) = eac_parts(v);
    let mut out = [0; 16];
    for y in 0..4 {
        for x in 0..4 {
            out[y * 4 + x] = base + table[index3(v, x, y)] * mult;
        }
    }
    out
}

/// The 11-bit value of each pixel of an R11 block, row by row.
pub fn r11_values(v: u64, signed: bool) -> [i32; 16] {
    let (base, mult, table) = eac_parts(v);
    let mut out = [0; 16];
    for y in 0..4 {
        for x in 0..4 {
            let m = table[index3(v, x, y)];
            let step = if mult == 0 { m } else { m * mult * 8 };
            out[y * 4 + x] = if signed {
                let base = (base as u8 as i8).max(-127) as i32;
                (base * 8 + step).clamp(-1023, 1023)
            } else {
                (base * 8 + 4 + step).clamp(0, 2047)
            };
        }
    }
    out
}

/// An R11 block as 16-bit channels: the 11 bits replicated into the low
/// ones, a negative value by its magnitude.
fn r11_block(v: u64, signed: bool) -> [u16; 16] {
    r11_values(v, signed).map(|c| {
        if signed {
            let m = c.abs();
            let wide = m << 5 | m >> 5;
            (if c < 0 { -wide } else { wide }) as i16 as u16
        } else {
            (c << 5 | c >> 6) as u16
        }
    })
}

/// The host form of an ETC2 or EAC image (`Miptree::to_host`, blocks)
/// decoded to pixels, level by level and layer by layer in the same order.
pub fn decode_host(tree: &super::miptree::Miptree, etc: Etc, host: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for lv in &tree.levels {
        let level = lv.width_el as usize * lv.height_el as usize * etc.block_bytes();
        for _ in 0..lv.layers {
            out.extend(etc.decode_level(&host[at..at + level], lv.width, lv.height));
            at += level;
        }
    }
    out
}
