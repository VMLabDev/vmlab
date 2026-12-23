//! The pixels of an extended range image of two planes (stop G162, card
//! #2973 of phase macos-m1): ten bits of blue, green and red in a 32-bit
//! word, blue in the low bits, and one byte of alpha.
//!
//! Source: Apple's public documentation of `MTLPixelFormat.bgr10_xr`: a
//! channel of ten bits `n` is the value `(n - 384) / 510`, so that 384 is 0
//! and 894 is 1. The alpha is the byte over 255.
//!
//! The wide form (stop G281, card #2997) is one 64-bit word: blue, green,
//! red and alpha from the low bits up, each such a number in the high ten
//! bits of 16, the six bits below it zeros. Source: Apple's public
//! documentation of `MTLPixelFormat.bgra10_xr`, which also says that the
//! alpha is always clamped to 0 to 1.
//!
//! The 32-bit form (stop G461, card #3036) is the colour word alone, with
//! two bits of padding on top. Source: Apple's public documentation of
//! `MTLPixelFormat.bgr10_xr`. A real M1 writes ones into the padding (our
//! scene `solid_bgr10xr`, mark TR), and a read has the alpha 1.

use super::cmdbuf::half;

/// The number of the value 0, and the numbers from 0 to 1.
const ZERO: f32 = 384.0;
const ONE: f32 = 510.0;

/// The padding below a number of the wide form.
const PADDING: u32 = 6;

/// Red, green, blue and alpha of a pixel.
pub fn rgba(word: [u8; 4], alpha: u8) -> [f32; 4] {
    let word = u32::from_le_bytes(word);
    let channel = |shift: u32| (((word >> shift) & 0x3ff) as f32 - ZERO) / ONE;
    [
        channel(20),
        channel(10),
        channel(0),
        f32::from(alpha) / 255.0,
    ]
}

/// The word and the alpha of a pixel, each channel at the nearest number.
pub fn planes([r, g, b, a]: [f32; 4]) -> ([u8; 4], u8) {
    // A float to an integer saturates, and NaN is 0.
    let channel = |v: f32| ((v * ONE + ZERO).round() as u32).min(0x3ff);
    let word = channel(r) << 20 | channel(g) << 10 | channel(b);
    (word.to_le_bytes(), (a * 255.0).round() as u8)
}

/// Red, green and blue of a word as 8-bit channels of a display, each
/// clamped to 0 to 1.
pub fn rgb8(word: [u8; 4]) -> [u8; 3] {
    let [r, g, b, _] = rgba(word, 0);
    [r, g, b].map(|v| (v * 255.0).round() as u8)
}

/// Four half floats.
pub fn halves(values: [f32; 4]) -> [u8; 8] {
    let mut out = [0; 8];
    for (to, v) in out.as_chunks_mut::<2>().0.iter_mut().zip(values) {
        *to = to_half(v).to_le_bytes();
    }
    out
}

/// The values of four half floats.
pub fn floats(texel: [u8; 8]) -> [f32; 4] {
    std::array::from_fn(|n| half(u16::from_le_bytes([texel[2 * n], texel[2 * n + 1]])))
}

/// The conversions between a pixel of two planes and four half floats, each
/// channel looked up (card #2989): a channel has few values, and a render
/// target of a desktop's size has millions of them.
pub struct Tables {
    /// The half float of each number of a channel.
    colour: [u16; 1024],
    /// The half float of each alpha.
    alpha: [u16; 256],
    /// The number of a channel, and the alpha, nearest to each half float.
    numbers: Vec<(u16, u8)>,
}

impl Tables {
    /// The tables, made at the first use from [`rgba`], [`halves`],
    /// [`floats`] and [`planes`].
    pub fn get() -> &'static Tables {
        static TABLES: std::sync::LazyLock<Tables> = std::sync::LazyLock::new(|| Tables {
            colour: std::array::from_fn(|n| to_half(rgba((n as u32).to_le_bytes(), 0)[2])),
            alpha: std::array::from_fn(|n| to_half(rgba([0; 4], n as u8)[3])),
            numbers: (0..=u16::MAX)
                .map(|bits| {
                    let (word, alpha) = planes([0.0, 0.0, half(bits), half(bits)]);
                    ((u32::from_le_bytes(word) & 0x3ff) as u16, alpha)
                })
                .collect(),
        });
        &TABLES
    }

    /// `halves(rgba(word, alpha))`.
    pub fn halves(&self, word: [u8; 4], alpha: u8) -> [u8; 8] {
        let word = u32::from_le_bytes(word);
        let channel = |shift: u32| u64::from(self.colour[(word >> shift) as usize & 0x3ff]);
        let alpha = u64::from(self.alpha[usize::from(alpha)]);
        (channel(20) | channel(10) << 16 | channel(0) << 32 | alpha << 48).to_le_bytes()
    }

    /// `planes(floats(texel))`.
    pub fn planes(&self, texel: [u8; 8]) -> ([u8; 4], u8) {
        let texel = u64::from_le_bytes(texel);
        let of = |n: u32| self.numbers[usize::from((texel >> (16 * n)) as u16)];
        let word = u32::from(of(0).0) << 20 | u32::from(of(1).0) << 10 | u32::from(of(2).0);
        (word.to_le_bytes(), of(3).1)
    }

    /// The pixel of the 32-bit form nearest to four half floats, red first,
    /// whose alpha has no place in it. [`Tables::halves`] with an alpha of
    /// 1 is the way back.
    pub fn narrow(&self, halves: [u8; 8]) -> [u8; 4] {
        let word = u32::from_le_bytes(self.planes(halves).0);
        (word | 3 << 30).to_le_bytes()
    }

    /// The half floats of a pixel of the wide form, in the order of its
    /// channels in memory: blue, green, red and alpha.
    pub fn wide_halves(&self, texel: [u8; 8]) -> [u8; 8] {
        let texel = u64::from_le_bytes(texel);
        let number = |n: u32| (texel >> (16 * n + PADDING)) as usize & 0x3ff;
        let alpha = number(3).clamp(ZERO as usize, (ZERO + ONE) as usize);
        let half = |n: u32, number: usize| u64::from(self.colour[number]) << (16 * n);
        (half(0, number(0)) | half(1, number(1)) | half(2, number(2)) | half(3, alpha))
            .to_le_bytes()
    }

    /// The pixel of the wide form nearest to four half floats, the inverse
    /// of [`Tables::wide_halves`].
    pub fn wide(&self, halves: [u8; 8]) -> [u8; 8] {
        let halves = u64::from_le_bytes(halves);
        let number = |n: u32| self.numbers[usize::from((halves >> (16 * n)) as u16)].0;
        let alpha = number(3).clamp(ZERO as u16, (ZERO + ONE) as u16);
        let texel = |n: u32, number: u16| u64::from(number) << (16 * n + PADDING);
        (texel(0, number(0)) | texel(1, number(1)) | texel(2, number(2)) | texel(3, alpha))
            .to_le_bytes()
    }
}

/// `v`, of at most a magnitude of 2, as the nearest half float.
fn to_half(v: f32) -> u16 {
    let sign = if v < 0.0 { 0x8000 } else { 0 };
    let v = v.abs();
    // The unit in the last place of the binade of `v`, at least that of
    // the numbers below 2 to the -14.
    let exponent = if v == 0.0 {
        -14
    } else {
        (v.log2().floor() as i32).max(-14)
    };
    let units = (v * (2f32).powi(10 - exponent)).round() as u16;
    // 1024 units and more have the exponent's own bit in them, so a
    // rounding up to the next binade carries into the exponent.
    sign | ((((exponent + 14) as u16) << 10) + units)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every number of a channel and every alpha comes back from the half
    /// floats of the host, and the two numbers of the documentation are 0
    /// and 1.
    #[test]
    fn every_pixel_comes_back_from_the_half_floats() {
        for n in 0..=0x3ffu32 {
            let word = (n << 20 | (0x3ff - n) << 10 | n).to_le_bytes();
            let alpha = (n % 256) as u8;
            let there = floats(halves(rgba(word, alpha)));
            assert_eq!(planes(there), (word, alpha), "{n}");
        }
        let word = (894u32 << 20 | 384 << 10 | 639).to_le_bytes();
        assert_eq!(rgba(word, 255), [1.0, 0.0, 0.5, 1.0]);
        assert_eq!(rgb8(word), [255, 0, 128]);
        assert_eq!(rgb8((1023u32 << 20).to_le_bytes()), [255, 0, 0], "clamped");
    }

    /// Card #2989: the tables give what the conversions by floats give, for
    /// every number, every alpha and every half float in every channel.
    #[test]
    fn the_tables_give_what_the_floats_give() {
        let tables = Tables::get();
        for n in 0..=0x3ffu32 {
            let word = (n << 20 | (n ^ 0x155) << 10 | (0x3ff - n)).to_le_bytes();
            let alpha = (n % 256) as u8;
            assert_eq!(tables.halves(word, alpha), halves(rgba(word, alpha)), "{n}");
        }
        for bits in 0..=u16::MAX {
            let mut texel = [0; 8];
            let of = [bits, bits ^ 0x1234, bits.rotate_left(5), !bits];
            for (to, v) in texel.as_chunks_mut::<2>().0.iter_mut().zip(of) {
                *to = v.to_le_bytes();
            }
            assert_eq!(tables.planes(texel), planes(floats(texel)), "{bits:#x}");
        }
    }

    /// Stop G281 (card #2997): the numbers of the documentation of the wide
    /// form, 384 for 0, 639 for a half and 894 for 1, in the high ten bits
    /// of each 16 with blue the lowest, every number of a colour channel
    /// there and back, and the alpha clamped to 0 to 1 both ways.
    #[test]
    fn a_pixel_of_the_wide_form_comes_back_from_the_half_floats() {
        let tables = Tables::get();
        let texel = |bgra: [u16; 4]| -> [u8; 8] {
            let mut out = [0; 8];
            for (to, n) in out.as_chunks_mut::<2>().0.iter_mut().zip(bgra) {
                *to = (n << 6).to_le_bytes();
            }
            out
        };
        assert_eq!(
            floats(tables.wide_halves(texel([384, 639, 894, 894]))),
            [0.0, 0.5, 1.0, 1.0]
        );
        for n in 0..=0x3ffu16 {
            let there = texel([n, 0x3ff - n, n ^ 0x155, n.clamp(384, 894)]);
            assert_eq!(tables.wide(tables.wide_halves(there)), there, "{n}");
        }
        assert_eq!(floats(tables.wide_halves(texel([0, 0, 0, 0])))[3], 0.0);
        assert_eq!(floats(tables.wide_halves(texel([0, 0, 0, 1023])))[3], 1.0);
        assert_eq!(
            tables.wide(halves([0.0, 0.0, 0.0, 1.25])),
            texel([384, 384, 384, 894])
        );
        assert_eq!(
            tables.wide(halves([-0.5, 1.25, 1.0, -0.5])),
            texel([129, 1022, 894, 384]),
            "the colour keeps its extended range"
        );
    }

    #[test]
    fn a_half_float_is_the_nearest_one() {
        for (v, bits) in [
            (0.0, 0),
            (1.0, 0x3c00),
            (-0.75, 0xba00),
            (1.25, 0x3d00),
            (1.0 / 510.0, 0x1804),
            (1.0 - 1.0 / 8192.0, 0x3c00),
        ] {
            assert_eq!(to_half(v), bits, "{v}");
        }
        assert_eq!(planes([f32::NAN, -9.0, 9.0, 2.0]).1, 255);
    }
}
