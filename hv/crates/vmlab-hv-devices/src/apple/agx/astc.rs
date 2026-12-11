//! ASTC LDR decoded on the host CPU at upload (phase asahi GS1, card
//! GZ28s, GH15 of `hv/docs/plans/phase-asahi/GS1-GPU.md`): GZ1 measured
//! that neither helios's RADV nor CI's lavapipe samples ASTC, and GZ28p
//! counted 100 `texture` cases that stop there. The path is GH6's for ETC2
//! (`etc.rs`): the blocks are decoded before the upload, and the host
//! samples the pixels.
//!
//! A block is 128 bits for every footprint, of which the AGX descriptor
//! names the 14 two-dimensional ones (`Channels` 0x60 to 0x6d) and no
//! three-dimensional one, so a 3D texture is slices of 2D blocks.
//! The output is what the host samples instead: the 16-bit value of the
//! interpolation (`R16G16B16A16_UNORM`) for a UNORM texture, and its top 8
//! bits (`R8G8B8A8_SRGB`) for an sRGB one, which is the specification's
//! decode of each. A block that the LDR profile cannot decode (a reserved
//! block mode, a weight grid past the footprint or past 64 weights, too
//! few or too many bits, an HDR or malformed void extent) is the error
//! colour, opaque magenta, in every texel. An HDR endpoint mode, which the
//! LDR profile does not decode, makes the error colour of the texels of its
//! partition only: a block whose HDR partition holds no texel decodes in
//! full, and the conformance tests' random blocks have such (GZ28s).
//!
//! Sources: the Khronos Data Format Specification 1.3, section "ASTC
//! Compressed Texture Image Formats" (the block mode table, the integer
//! sequence encoding, the unquantization tables, the partition function,
//! the weight infill and the endpoint modes). Mesa's sources may be read
//! for facts under D3; nothing is copied. The tests hold this decoder to
//! an independent one (ARM's astcenc through the `astc-encoder-py`
//! package) through vectors that `hv/scripts/agx-oracle/astc_vectors.py`
//! generates.

/// An ASTC format: its footprint and whether it is sRGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Astc {
    pub width: u8,
    pub height: u8,
    pub srgb: bool,
}

/// The footprints of `Channels` 0x60 to 0x6d, in order.
pub const FOOTPRINTS: [(u8, u8); 14] = [
    (4, 4),
    (5, 4),
    (5, 5),
    (6, 5),
    (6, 6),
    (8, 5),
    (8, 6),
    (8, 8),
    (10, 5),
    (10, 6),
    (10, 8),
    (10, 10),
    (12, 10),
    (12, 12),
];

impl Astc {
    /// The format of `Channels`, or `None` for one that is not ASTC.
    pub fn of(channels: u64, srgb: bool) -> Option<Astc> {
        let (width, height) = *FOOTPRINTS.get(channels.checked_sub(0x60)? as usize)?;
        Some(Astc {
            width,
            height,
            srgb,
        })
    }

    /// Bytes of a block.
    pub fn block_bytes(self) -> usize {
        16
    }

    /// Bytes of a decoded pixel: four 16-bit channels, or four 8-bit
    /// channels for sRGB.
    pub fn pixel_bytes(self) -> usize {
        if self.srgb { 4 } else { 8 }
    }

    /// Texels of a block.
    pub fn texels(self) -> usize {
        usize::from(self.width) * usize::from(self.height)
    }

    /// Decode one block into its texels, row by row, `pixel_bytes` each.
    pub fn decode_block(self, block: &[u8], out: &mut [u8]) {
        let v = u128::from_le_bytes(block[..16].try_into().unwrap());
        let mut texels = [[0u16; 4]; 144];
        let n = self.texels();
        if decode(self, v, &mut texels[..n]).is_none() {
            texels[..n].fill(ERROR);
        }
        let px = self.pixel_bytes();
        for (i, t) in texels[..n].iter().enumerate() {
            let o = &mut out[i * px..i * px + px];
            if self.srgb {
                for c in 0..4 {
                    o[c] = (t[c] >> 8) as u8;
                }
            } else {
                for c in 0..4 {
                    o[c * 2..c * 2 + 2].copy_from_slice(&t[c].to_le_bytes());
                }
            }
        }
    }

    /// Decode the blocks of a level, `width` by `height` pixels in rows of
    /// `width.div_ceil(footprint width)` blocks, into tight rows of pixels.
    pub fn decode_level(self, blocks: &[u8], width: u32, height: u32) -> Vec<u8> {
        let (w, h) = (width as usize, height as usize);
        let (bw, bh) = (usize::from(self.width), usize::from(self.height));
        let px = self.pixel_bytes();
        let across = w.div_ceil(bw);
        let mut out = vec![0u8; w * h * px];
        let mut one = [0u8; 144 * 8];
        for by in 0..h.div_ceil(bh) {
            for bx in 0..across {
                let at = (by * across + bx) * 16;
                self.decode_block(&blocks[at..at + 16], &mut one);
                for y in 0..bh {
                    let gy = by * bh + y;
                    if gy >= h {
                        break;
                    }
                    for x in 0..bw {
                        let gx = bx * bw + x;
                        if gx < w {
                            let src = (y * bw + x) * px;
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

/// The host form of an ASTC image (`Miptree::to_host`, blocks) decoded to
/// pixels, level by level and layer by layer in the same order.
pub fn decode_host(tree: &super::miptree::Miptree, astc: Astc, host: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for lv in &tree.levels {
        let level = lv.width_el as usize * lv.height_el as usize * astc.block_bytes();
        for _ in 0..lv.layers {
            out.extend(astc.decode_level(&host[at..at + level], lv.width, lv.height));
            at += level;
        }
    }
    out
}

/// `n` bits of `v` from bit `start`.
fn bits(v: u128, start: u32, n: u32) -> u32 {
    ((v >> start) & ((1u128 << n) - 1)) as u32
}

/// A range of the integer sequence encoding: `bits` plain bits a value,
/// with a trit or a quint above them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    trit: bool,
    quint: bool,
    bits: u32,
}

impl Range {
    const fn new(trit: bool, quint: bool, bits: u32) -> Range {
        Range { trit, quint, bits }
    }

    /// Bits of `n` values in this range.
    fn size(self, n: u32) -> u32 {
        n * self.bits
            + if self.trit {
                (8 * n).div_ceil(5)
            } else if self.quint {
                (7 * n).div_ceil(3)
            } else {
                0
            }
    }
}

const T: bool = true;
const F: bool = false;

/// The ranges of the colour endpoints, from the largest (0..255) down to
/// the smallest a block may use (0..5).
const COLOUR_RANGES: [Range; 17] = [
    Range::new(F, F, 8),
    Range::new(T, F, 6),
    Range::new(F, T, 5),
    Range::new(F, F, 7),
    Range::new(T, F, 5),
    Range::new(F, T, 4),
    Range::new(F, F, 6),
    Range::new(T, F, 4),
    Range::new(F, T, 3),
    Range::new(F, F, 5),
    Range::new(T, F, 3),
    Range::new(F, T, 2),
    Range::new(F, F, 4),
    Range::new(T, F, 2),
    Range::new(F, T, 1),
    Range::new(F, F, 3),
    Range::new(T, F, 1),
];

/// The weight ranges by the block mode's `H` and `R` (2 to 7): 0..1, 0..2,
/// 0..3, 0..4, 0..5, 0..7, then 0..9, 0..11, 0..15, 0..19, 0..23, 0..31.
const WEIGHT_RANGES: [[Range; 6]; 2] = [
    [
        Range::new(F, F, 1),
        Range::new(T, F, 0),
        Range::new(F, F, 2),
        Range::new(F, T, 0),
        Range::new(T, F, 1),
        Range::new(F, F, 3),
    ],
    [
        Range::new(F, T, 1),
        Range::new(T, F, 2),
        Range::new(F, F, 4),
        Range::new(F, T, 2),
        Range::new(T, F, 3),
        Range::new(F, F, 5),
    ],
];

/// A bit reader that reads zero past `end`.
struct Reader {
    v: u128,
    at: u32,
    end: u32,
}

impl Reader {
    fn read(&mut self, n: u32) -> u32 {
        let mut out = 0;
        for i in 0..n {
            let p = self.at + i;
            if p < self.end && p < 128 {
                out |= (((self.v >> p) & 1) as u32) << i;
            }
        }
        self.at += n;
        out
    }
}

fn bit(v: u32, i: u32) -> u32 {
    (v >> i) & 1
}

/// The five trits of the packed 8 bits `t`.
fn trits(t: u32) -> [u32; 5] {
    let (c, t4, t3);
    if (t >> 2) & 7 == 7 {
        c = (t >> 5 & 7) << 2 | (t & 3);
        t4 = 2;
        t3 = 2;
    } else {
        c = t & 0x1f;
        if (t >> 5) & 3 == 3 {
            t4 = 2;
            t3 = bit(t, 7);
        } else {
            t4 = bit(t, 7);
            t3 = (t >> 5) & 3;
        }
    }
    let (t2, t1, t0);
    if c & 3 == 3 {
        t2 = 2;
        t1 = bit(c, 4);
        t0 = bit(c, 3) << 1 | (bit(c, 2) & !bit(c, 3) & 1);
    } else if (c >> 2) & 3 == 3 {
        t2 = 2;
        t1 = 2;
        t0 = c & 3;
    } else {
        t2 = bit(c, 4);
        t1 = (c >> 2) & 3;
        t0 = bit(c, 1) << 1 | (bit(c, 0) & !bit(c, 1) & 1);
    }
    [t0, t1, t2, t3, t4]
}

/// The three quints of the packed 7 bits `q`.
fn quints(q: u32) -> [u32; 3] {
    if (q >> 1) & 3 == 3 && (q >> 5) & 3 == 0 {
        let q2 = bit(q, 0) << 2 | (bit(q, 4) & !bit(q, 0) & 1) << 1 | (bit(q, 3) & !bit(q, 0) & 1);
        return [4, 4, q2];
    }
    let (q2, c);
    if (q >> 1) & 3 == 3 {
        q2 = 4;
        c = (q >> 3 & 3) << 3 | (!(q >> 5) & 3) << 1 | bit(q, 0);
    } else {
        q2 = (q >> 5) & 3;
        c = q & 0x1f;
    }
    let (q1, q0) = if c & 7 == 5 {
        (4, (c >> 3) & 3)
    } else {
        ((c >> 3) & 3, c & 7)
    };
    [q0, q1, q2]
}

/// Decode `out.len()` values of range `r` from bit `start` of `v`.
fn ise(v: u128, start: u32, r: Range, out: &mut [u32]) {
    let n = out.len() as u32;
    let mut rd = Reader {
        v,
        at: start,
        end: start + r.size(n),
    };
    let b = r.bits;
    let mut i = 0;
    while i < out.len() {
        if r.trit {
            let mut m = [0; 5];
            m[0] = rd.read(b);
            let mut t = rd.read(2);
            m[1] = rd.read(b);
            t |= rd.read(2) << 2;
            m[2] = rd.read(b);
            t |= rd.read(1) << 4;
            m[3] = rd.read(b);
            t |= rd.read(2) << 5;
            m[4] = rd.read(b);
            t |= rd.read(1) << 7;
            for (k, hi) in trits(t).iter().enumerate() {
                if i + k < out.len() {
                    out[i + k] = hi << b | m[k];
                }
            }
            i += 5;
        } else if r.quint {
            let mut m = [0; 3];
            m[0] = rd.read(b);
            let mut q = rd.read(3);
            m[1] = rd.read(b);
            q |= rd.read(2) << 3;
            m[2] = rd.read(b);
            q |= rd.read(2) << 5;
            for (k, hi) in quints(q).iter().enumerate() {
                if i + k < out.len() {
                    out[i + k] = hi << b | m[k];
                }
            }
            i += 3;
        } else {
            out[i] = rd.read(b);
            i += 1;
        }
    }
}

/// `v` of `n` bits repeated into `to` bits from the top.
fn replicate(v: u32, n: u32, to: u32) -> u32 {
    let mut out = 0;
    let mut have = 0;
    while have < to {
        out = out << n | v;
        have += n;
    }
    out >> (have - to)
}

/// A colour endpoint value of range `r` as 0 to 255.
fn unquantize_colour(r: Range, v: u32) -> u32 {
    if !r.trit && !r.quint {
        return replicate(v, r.bits, 8);
    }
    let (d, m) = (v >> r.bits, v & ((1 << r.bits) - 1));
    let a = if m & 1 == 1 { 0x1ff } else { 0 };
    let (b, c, e, f) = (bit(m, 1), bit(m, 2), bit(m, 3), bit(m, 4));
    let (bb, cc) = match (r.trit, r.bits) {
        (true, 1) => (0, 204),
        (true, 2) => (b << 8 | b << 4 | b << 2 | b << 1, 93),
        (true, 3) => (c << 8 | b << 7 | c << 3 | b << 2 | c << 1 | b, 44),
        (true, 4) => (e << 8 | c << 7 | b << 6 | e << 2 | c << 1 | b, 22),
        (true, 5) => (f << 8 | e << 7 | c << 6 | b << 5 | f << 1 | e, 11),
        (true, _) => {
            let g = bit(m, 5);
            (g << 8 | f << 7 | e << 6 | c << 5 | b << 4 | g, 5)
        }
        (false, 1) => (0, 113),
        (false, 2) => (b << 8 | b << 3 | b << 2, 54),
        (false, 3) => (c << 8 | b << 7 | c << 2 | b << 1 | c, 26),
        (false, 4) => (e << 8 | c << 7 | b << 6 | e << 1 | c, 13),
        (false, _) => (f << 8 | e << 7 | c << 6 | b << 5 | f, 6),
    };
    let t = (d * cc + bb) ^ a;
    (a & 0x80) | (t >> 2)
}

/// A weight of range `r` as 0 to 64.
fn unquantize_weight(r: Range, v: u32) -> u32 {
    let t = if !r.trit && !r.quint {
        replicate(v, r.bits, 6)
    } else if r.bits == 0 {
        return if r.trit { v * 32 } else { v * 16 };
    } else {
        let (d, m) = (v >> r.bits, v & ((1 << r.bits) - 1));
        let a = if m & 1 == 1 { 0x7f } else { 0 };
        let (b, c) = (bit(m, 1), bit(m, 2));
        let (bb, cc) = match (r.trit, r.bits) {
            (true, 1) => (0, 50),
            (true, 2) => (b << 6 | b << 2 | b, 23),
            (true, _) => (c << 6 | b << 5 | c << 1 | b, 11),
            (false, 1) => (0, 28),
            (false, _) => (b << 6 | b << 1, 13),
        };
        let t = (d * cc + bb) ^ a;
        (a & 0x20) | (t >> 2)
    };
    if t > 32 { t + 1 } else { t }
}

/// The weight grid of a block mode: width, height, dual plane, range; or
/// `None` for a reserved mode.
fn block_mode(m: u32) -> Option<(u32, u32, bool, Range)> {
    let (w, h, r, high, dual);
    let a = (m >> 5) & 3;
    if m & 3 != 0 {
        r = bit(m, 4) | (m & 3) << 1;
        let b = (m >> 7) & 3;
        (w, h) = match (m >> 2) & 3 {
            0 => (b + 4, a + 2),
            1 => (b + 8, a + 2),
            2 => (a + 2, b + 8),
            _ if m & 0x100 == 0 => (a + 2, (b & 1) + 6),
            _ => ((b & 1) + 2, a + 2),
        };
        high = bit(m, 9);
        dual = bit(m, 10) == 1;
    } else {
        if (m >> 2) & 3 == 0 {
            return None;
        }
        r = bit(m, 4) | ((m >> 2) & 3) << 1;
        high = bit(m, 9);
        dual = bit(m, 10) == 1;
        match (m >> 7) & 3 {
            0 => (w, h) = (12, a + 2),
            1 => (w, h) = (a + 2, 12),
            3 => match a {
                0 => (w, h) = (6, 10),
                1 => (w, h) = (10, 6),
                _ => return None,
            },
            _ => {
                let b = (m >> 9) & 3;
                return Some((a + 6, b + 6, false, WEIGHT_RANGES[0][r as usize - 2]));
            }
        }
    }
    Some((w, h, dual, WEIGHT_RANGES[high as usize][r as usize - 2]))
}

/// The partition of texel (`x`, `y`, `z`) by the specification's hash.
fn partition(seed: u32, x: u32, y: u32, z: u32, count: u32, small: bool) -> usize {
    let (x, y, z) = if small {
        (x << 1, y << 1, z << 1)
    } else {
        (x, y, z)
    };
    let seed = seed.wrapping_add((count - 1) * 1024);
    let mut p = seed;
    p ^= p >> 15;
    p = p.wrapping_sub(p << 17);
    p = p.wrapping_add(p << 7);
    p = p.wrapping_add(p << 4);
    p ^= p >> 5;
    p = p.wrapping_add(p << 16);
    p ^= p >> 7;
    p ^= p >> 3;
    p ^= p << 6;
    p ^= p >> 17;
    let rnum = p;
    let s = |shift: u32| {
        let v = (rnum >> shift) & 0xf;
        v * v
    };
    let mut sd = [
        s(0),
        s(4),
        s(8),
        s(12),
        s(16),
        s(20),
        s(24),
        s(28),
        s(18),
        s(22),
        s(26),
        {
            let v = rnum.rotate_left(2) & 0xf;
            v * v
        },
    ];
    let (sh1, sh2) = if seed & 1 == 1 {
        (
            if seed & 2 == 2 { 4 } else { 5 },
            if count == 3 { 6 } else { 5 },
        )
    } else {
        (
            if count == 3 { 6 } else { 5 },
            if seed & 2 == 2 { 4 } else { 5 },
        )
    };
    let sh3 = if seed & 0x10 == 0x10 { sh1 } else { sh2 };
    for (i, v) in sd.iter_mut().enumerate() {
        *v >>= match i {
            0..=7 if i % 2 == 0 => sh1,
            0..=7 => sh2,
            _ => sh3,
        };
    }
    let a = (sd[0] * x + sd[1] * y + sd[10] * z).wrapping_add(rnum >> 14) & 0x3f;
    let b = (sd[2] * x + sd[3] * y + sd[11] * z).wrapping_add(rnum >> 10) & 0x3f;
    let mut c = (sd[4] * x + sd[5] * y + sd[8] * z).wrapping_add(rnum >> 6) & 0x3f;
    let mut d = (sd[6] * x + sd[7] * y + sd[9] * z).wrapping_add(rnum >> 2) & 0x3f;
    if count < 4 {
        d = 0;
    }
    if count < 3 {
        c = 0;
    }
    if a >= b && a >= c && a >= d {
        0
    } else if b >= c && b >= d {
        1
    } else if c >= d {
        2
    } else {
        3
    }
}

/// The base and the signed offset of an endpoint pair's bit transfer.
fn transfer(base: i32, offset: i32) -> (i32, i32) {
    let b = (base >> 1) | (offset & 0x80);
    let mut o = (offset >> 1) & 0x3f;
    if o & 0x20 != 0 {
        o -= 0x40;
    }
    (b, o)
}

fn contract(c: [i32; 4]) -> [i32; 4] {
    [(c[0] + c[2]) >> 1, (c[1] + c[2]) >> 1, c[2], c[3]]
}

/// The error colour: opaque magenta.
pub const ERROR: [u16; 4] = [0xffff, 0, 0xffff, 0xffff];

/// The two endpoints of LDR endpoint mode `mode` from its values, or
/// `None` for an HDR mode, which the LDR profile does not decode.
fn endpoints(mode: u32, v: &[u32]) -> Option<[[i32; 4]; 2]> {
    // At most 8 values (modes 12 and 13), copied to a fixed array: no
    // allocation per partition (GZ28z).
    let mut a = [0i32; 8];
    for (d, &x) in a.iter_mut().zip(v) {
        *d = x as i32;
    }
    let v = a;
    let clamp = |c: [i32; 4]| c.map(|x| x.clamp(0, 255));
    Some(match mode {
        0 => [[v[0], v[0], v[0], 255], [v[1], v[1], v[1], 255]],
        1 => {
            let l0 = (v[0] >> 2) | (v[1] & 0xc0);
            let l1 = (l0 + (v[1] & 0x3f)).min(255);
            [[l0, l0, l0, 255], [l1, l1, l1, 255]]
        }
        4 => [[v[0], v[0], v[0], v[2]], [v[1], v[1], v[1], v[3]]],
        5 => {
            let (l, dl) = transfer(v[0], v[1]);
            let (a, da) = transfer(v[2], v[3]);
            [[l, l, l, a], clamp([l + dl, l + dl, l + dl, a + da])]
        }
        6 | 10 => {
            let (a0, a1) = if mode == 10 { (v[4], v[5]) } else { (255, 255) };
            [
                [
                    (v[0] * v[3]) >> 8,
                    (v[1] * v[3]) >> 8,
                    (v[2] * v[3]) >> 8,
                    a0,
                ],
                [v[0], v[1], v[2], a1],
            ]
        }
        8 | 12 => {
            let (a0, a1) = if mode == 12 { (v[6], v[7]) } else { (255, 255) };
            let e0 = [v[0], v[2], v[4], a0];
            let e1 = [v[1], v[3], v[5], a1];
            if v[1] + v[3] + v[5] >= v[0] + v[2] + v[4] {
                [e0, e1]
            } else {
                [contract(e1), contract(e0)]
            }
        }
        9 | 13 => {
            let (r, dr) = transfer(v[0], v[1]);
            let (g, dg) = transfer(v[2], v[3]);
            let (b, db) = transfer(v[4], v[5]);
            let (a, da) = if mode == 13 {
                transfer(v[6], v[7])
            } else {
                (255, 0)
            };
            let base = [r, g, b, a];
            let sum = [r + dr, g + dg, b + db, a + da];
            if dr + dg + db >= 0 {
                [base, clamp(sum)]
            } else {
                [clamp(contract(sum)), contract(base)]
            }
        }
        _ => return None,
    })
}

/// Decode block `v` of footprint `f` into the 16-bit values of its texels,
/// or `None` for an error block.
fn decode(f: Astc, v: u128, out: &mut [[u16; 4]]) -> Option<()> {
    let (fw, fh) = (u32::from(f.width), u32::from(f.height));
    let mode = bits(v, 0, 11);
    if mode & 0x1ff == 0x1fc {
        // The void extent: one colour, its 16-bit values as they are.
        if bit(mode, 9) == 1 || bits(v, 10, 2) != 3 {
            return None;
        }
        let c = [
            bits(v, 12, 13),
            bits(v, 25, 13),
            bits(v, 38, 13),
            bits(v, 51, 13),
        ];
        if c.iter().any(|&x| x != 0x1fff) && (c[0] >= c[1] || c[2] >= c[3]) {
            return None;
        }
        let colour = [0, 1, 2, 3].map(|i| bits(v, 64 + 16 * i, 16) as u16);
        out.fill(colour);
        return Some(());
    }
    let (gw, gh, dual, wr) = block_mode(mode)?;
    if gw > fw || gh > fh {
        return None;
    }
    let parts = bits(v, 11, 2) + 1;
    if dual && parts == 4 {
        return None;
    }
    let planes = 1 + u32::from(dual);
    let nweights = gw * gh * planes;
    if nweights > 64 {
        return None;
    }
    let weight_bits = wr.size(nweights);
    if !(24..=96).contains(&weight_bits) {
        return None;
    }
    let mut below = 128 - weight_bits;
    let mut modes = [0u32; 4];
    let seed = bits(v, 13, 10);
    let start = if parts == 1 {
        modes[0] = bits(v, 13, 4);
        17
    } else {
        let selector = bits(v, 23, 2);
        if selector == 0 {
            modes = [bits(v, 25, 4); 4];
        } else {
            let extra = 3 * parts - 4;
            below -= extra;
            let enc = bits(v, 23, 6) | bits(v, below, extra) << 6;
            let base = selector - 1;
            for (i, m) in modes.iter_mut().enumerate().take(parts as usize) {
                let class = base + bit(enc, 2 + i as u32);
                *m = class << 2 | (enc >> (2 + parts + 2 * i as u32)) & 3;
            }
        }
        29
    };
    let ccs = if dual {
        below -= 2;
        Some(bits(v, below, 2) as usize)
    } else {
        None
    };
    let modes = &modes[..parts as usize];
    let count: u32 = modes.iter().map(|m| 2 * ((m >> 2) + 1)).sum();
    if count > 18 || below < start {
        return None;
    }
    let cr = *COLOUR_RANGES
        .iter()
        .find(|r| r.size(count) <= below - start)?;
    let mut values = [0u32; 18];
    let values = &mut values[..count as usize];
    ise(v, start, cr, values);
    for x in values.iter_mut() {
        *x = unquantize_colour(cr, *x);
    }
    let mut ends = [None; 4];
    let mut at = 0;
    for (i, &m) in modes.iter().enumerate() {
        let n = (2 * ((m >> 2) + 1)) as usize;
        ends[i] = endpoints(m, &values[at..at + n]);
        at += n;
    }
    let mut weights = [0u32; 64];
    let weights = &mut weights[..nweights as usize];
    ise(v.reverse_bits(), 0, wr, weights);
    for w in weights.iter_mut() {
        *w = unquantize_weight(wr, *w);
    }
    // The weight infill: a grid smaller than the footprint is sampled
    // bilinearly in 1/16 steps.
    let ds = (1024 + fw / 2) / (fw - 1);
    let dt = (1024 + fh / 2) / (fh - 1);
    let small = fw * fh < 31;
    let expand = |e: i32, c: usize| -> u32 {
        let e = e as u32;
        if f.srgb && c < 3 {
            e << 8 | 0x80
        } else {
            e * 257
        }
    };
    for y in 0..fh {
        for x in 0..fw {
            let gs = (ds * x * (gw - 1) + 32) >> 6;
            let gt = (dt * y * (gh - 1) + 32) >> 6;
            let (js, fs) = (gs >> 4, gs & 0xf);
            let (jt, ft) = (gt >> 4, gt & 0xf);
            let w11 = (fs * ft + 8) >> 4;
            let w10 = ft - w11;
            let w01 = fs - w11;
            let w00 = 16 + w11 - fs - ft;
            let v0 = js + jt * gw;
            let w_at = |i: u32, plane: u32| -> u32 {
                weights
                    .get((i * planes + plane) as usize)
                    .copied()
                    .unwrap_or(0)
            };
            let infill = |plane: u32| -> u32 {
                (w_at(v0, plane) * w00
                    + w_at(v0 + 1, plane) * w01
                    + w_at(v0 + gw, plane) * w10
                    + w_at(v0 + gw + 1, plane) * w11
                    + 8)
                    >> 4
            };
            let p0 = infill(0);
            let p1 = if dual { infill(1) } else { p0 };
            let part = if parts > 1 {
                partition(seed, x, y, 0, parts, small)
            } else {
                0
            };
            let texel = &mut out[(y * fw + x) as usize];
            let Some([e0, e1]) = ends[part] else {
                *texel = ERROR;
                continue;
            };
            for c in 0..4 {
                let w = if ccs == Some(c) { p1 } else { p0 };
                let (c0, c1) = (expand(e0[c], c), expand(e1[c], c));
                texel[c] = ((c0 * (64 - w) + c1 * w + 32) >> 6) as u16;
            }
        }
    }
    Some(())
}
