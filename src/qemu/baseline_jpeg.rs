//! A baseline JPEG encoder of the one form SeaBIOS's decoder reads: three
//! components numbered 1, 2 and 3, luma sampled 2x2 and both chroma planes
//! 1x1 (4:2:0), 8-bit quantisation tables, the standard Huffman tables of
//! ITU-T T.81 Annex K, no restart markers and no progressive scans. It is
//! the form `guest/logo/render.sh` asks ImageMagick for, and the one
//! SeaBIOS's `jpeg.c` refuses everything else than (`ERR_NOT_YCBCR_221111`).
//! The `image` crate's own encoder writes 4:4:4 only, so it does not do.

use image::RgbImage;

/// Natural (row-major) index of each zig-zag position.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Annex K.1, natural order.
const LUMA_QUANT: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];

/// Annex K.2, natural order.
const CHROMA_QUANT: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_LUMA_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const AC_CHROMA_VALUES: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// One Huffman table as codes by symbol: (code, length), length 0 = unused.
struct Huffman([(u16, u8); 256]);

impl Huffman {
    /// Annex C: canonical codes from the count of codes of each length.
    fn new(bits: &[u8; 16], values: &[u8]) -> Self {
        let mut table = [(0u16, 0u8); 256];
        let mut code = 0u16;
        let mut k = 0;
        for (len, &count) in bits.iter().enumerate() {
            for _ in 0..count {
                table[values[k] as usize] = (code, len as u8 + 1);
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        Self(table)
    }
}

/// The quantisation table of `quality` (1..=100), libjpeg's scaling.
fn scaled(base: &[u16; 64], quality: u8) -> [u16; 64] {
    let quality = u32::from(quality.clamp(1, 100));
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - 2 * quality
    };
    base.map(|q| ((u32::from(q) * scale + 50) / 100).clamp(1, 255) as u16)
}

struct BitWriter {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl BitWriter {
    fn put(&mut self, code: u16, len: u8) {
        if len == 0 {
            return;
        }
        self.acc = (self.acc << len) | u32::from(code) & ((1 << len) - 1);
        self.n += u32::from(len);
        while self.n >= 8 {
            let byte = (self.acc >> (self.n - 8)) as u8;
            self.out.push(byte);
            // A 0xFF in entropy-coded data is followed by a stuffed 0x00.
            if byte == 0xff {
                self.out.push(0);
            }
            self.n -= 8;
            self.acc &= (1 << self.n) - 1;
        }
    }

    /// Pad the last byte with one-bits (T.81 F.1.2.3).
    fn flush(&mut self) {
        if self.n > 0 {
            let pad = 8 - self.n as u8;
            self.put((1 << pad) - 1, pad);
        }
    }
}

/// The magnitude category of a coefficient and its additional bits.
fn category(value: i32) -> (u8, u16) {
    let magnitude = value.unsigned_abs();
    let size = (32 - magnitude.leading_zeros()) as u8;
    let bits = if value < 0 {
        (value - 1) as u32 & ((1 << size) - 1)
    } else {
        value as u32
    };
    (size, bits as u16)
}

struct Component<'a> {
    quant: &'a [u16; 64],
    dc: &'a Huffman,
    ac: &'a Huffman,
    previous_dc: i32,
}

/// Forward DCT, quantisation and entropy coding of one 8x8 block of
/// level-shifted samples.
fn encode_block(block: &[f32; 64], cos: &[[f32; 8]; 8], c: &mut Component<'_>, w: &mut BitWriter) {
    let mut coefficients = [0i32; 64];
    for v in 0..8 {
        for u in 0..8 {
            let mut sum = 0f32;
            for y in 0..8 {
                let row = &block[y * 8..y * 8 + 8];
                let mut inner = 0f32;
                for (x, sample) in row.iter().enumerate() {
                    inner += sample * cos[x][u];
                }
                sum += inner * cos[y][v];
            }
            let cu = if u == 0 {
                std::f32::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            let cv = if v == 0 {
                std::f32::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            let at = v * 8 + u;
            let value = 0.25 * cu * cv * sum / f32::from(c.quant[at]);
            coefficients[at] = value.round() as i32;
        }
    }
    let dc = coefficients[0];
    let (size, bits) = category(dc - c.previous_dc);
    c.previous_dc = dc;
    let (code, len) = c.dc.0[size as usize];
    w.put(code, len);
    w.put(bits, size);
    let mut run = 0usize;
    for &at in &ZIGZAG[1..] {
        let value = coefficients[at];
        if value == 0 {
            run += 1;
            continue;
        }
        while run > 15 {
            let (code, len) = c.ac.0[0xf0];
            w.put(code, len);
            run -= 16;
        }
        let (size, bits) = category(value);
        let (code, len) = c.ac.0[(run << 4) | usize::from(size)];
        w.put(code, len);
        w.put(bits, size);
        run = 0;
    }
    if run > 0 {
        let (code, len) = c.ac.0[0x00];
        w.put(code, len);
    }
}

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend_from_slice(&[0xff, marker]);
    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(body);
}

fn dqt(out: &mut Vec<u8>, id: u8, table: &[u16; 64]) {
    let mut body = vec![id];
    body.extend(ZIGZAG.iter().map(|&at| table[at] as u8));
    segment(out, 0xdb, &body);
}

fn dht(out: &mut Vec<u8>, class_id: u8, bits: &[u8; 16], values: &[u8]) {
    let mut body = vec![class_id];
    body.extend_from_slice(bits);
    body.extend_from_slice(values);
    segment(out, 0xc4, &body);
}

/// Encode `image` as a baseline 4:2:0 JFIF at `quality`. The image may be
/// any size up to 65535 on each side; edges are padded by repeating the
/// last row and column.
pub fn encode(image: &RgbImage, quality: u8) -> Vec<u8> {
    let (width, height) = image.dimensions();
    let luma_q = scaled(&LUMA_QUANT, quality);
    let chroma_q = scaled(&CHROMA_QUANT, quality);
    let tables = [
        Huffman::new(&DC_LUMA_BITS, &DC_VALUES),
        Huffman::new(&AC_LUMA_BITS, &AC_LUMA_VALUES),
        Huffman::new(&DC_CHROMA_BITS, &DC_VALUES),
        Huffman::new(&AC_CHROMA_BITS, &AC_CHROMA_VALUES),
    ];

    let mut out = vec![0xff, 0xd8];
    segment(
        &mut out,
        0xe0,
        b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00",
    );
    dqt(&mut out, 0, &luma_q);
    dqt(&mut out, 1, &chroma_q);
    let mut sof = vec![8];
    sof.extend_from_slice(&(height as u16).to_be_bytes());
    sof.extend_from_slice(&(width as u16).to_be_bytes());
    sof.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    segment(&mut out, 0xc0, &sof);
    dht(&mut out, 0x00, &DC_LUMA_BITS, &DC_VALUES);
    dht(&mut out, 0x10, &AC_LUMA_BITS, &AC_LUMA_VALUES);
    dht(&mut out, 0x01, &DC_CHROMA_BITS, &DC_VALUES);
    dht(&mut out, 0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALUES);
    segment(&mut out, 0xda, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let mut cos = [[0f32; 8]; 8];
    for (x, row) in cos.iter_mut().enumerate() {
        for (u, value) in row.iter_mut().enumerate() {
            *value = (((2 * x + 1) * u) as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    let (luma, chroma) = (&tables[..2], &tables[2..]);
    let mut components = [
        Component {
            quant: &luma_q,
            dc: &luma[0],
            ac: &luma[1],
            previous_dc: 0,
        },
        Component {
            quant: &chroma_q,
            dc: &chroma[0],
            ac: &chroma[1],
            previous_dc: 0,
        },
        Component {
            quant: &chroma_q,
            dc: &chroma[0],
            ac: &chroma[1],
            previous_dc: 0,
        },
    ];
    let pixel = |x: u32, y: u32| -> [f32; 3] {
        let p = image.get_pixel(x.min(width - 1), y.min(height - 1)).0;
        let (r, g, b) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
        [
            0.299 * r + 0.587 * g + 0.114 * b,
            -0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0,
            0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0,
        ]
    };
    let mut w = BitWriter { out, acc: 0, n: 0 };
    let mut ycc = [[[0f32; 3]; 16]; 16];
    for my in 0..height.div_ceil(16) {
        for mx in 0..width.div_ceil(16) {
            for (dy, row) in ycc.iter_mut().enumerate() {
                for (dx, value) in row.iter_mut().enumerate() {
                    *value = pixel(mx * 16 + dx as u32, my * 16 + dy as u32);
                }
            }
            let mut block = [0f32; 64];
            for (bx, by) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                for y in 0..8 {
                    for x in 0..8 {
                        block[y * 8 + x] = ycc[by + y][bx + x][0] - 128.0;
                    }
                }
                encode_block(&block, &cos, &mut components[0], &mut w);
            }
            for plane in 1..3 {
                for y in 0..8 {
                    for x in 0..8 {
                        let sum = ycc[2 * y][2 * x][plane]
                            + ycc[2 * y][2 * x + 1][plane]
                            + ycc[2 * y + 1][2 * x][plane]
                            + ycc[2 * y + 1][2 * x + 1][plane];
                        block[y * 8 + x] = sum / 4.0 - 128.0;
                    }
                }
                encode_block(&block, &cos, &mut components[plane], &mut w);
            }
        }
    }
    w.flush();
    let mut out = w.out;
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_tables_are_whole() {
        let sum = |bits: &[u8; 16]| bits.iter().map(|&b| usize::from(b)).sum::<usize>();
        assert_eq!(sum(&DC_LUMA_BITS), DC_VALUES.len());
        assert_eq!(sum(&DC_CHROMA_BITS), DC_VALUES.len());
        assert_eq!(sum(&AC_LUMA_BITS), AC_LUMA_VALUES.len());
        assert_eq!(sum(&AC_CHROMA_BITS), AC_CHROMA_VALUES.len());
        let mut seen = [false; 64];
        for at in ZIGZAG {
            assert!(!seen[at]);
            seen[at] = true;
        }
    }

    #[test]
    fn categories_and_their_bits() {
        assert_eq!(category(0), (0, 0));
        assert_eq!(category(1), (1, 1));
        assert_eq!(category(-1), (1, 0));
        assert_eq!(category(5), (3, 5));
        assert_eq!(category(-5), (3, 2));
        assert_eq!(category(1023), (10, 1023));
        assert_eq!(category(-1024), (11, 1023));
    }

    /// The output decodes, with each pixel near the source's, in the
    /// sampling form SeaBIOS reads.
    #[test]
    fn round_trips_through_a_decoder() {
        for (w, h) in [(640, 480), (37, 21)] {
            // A smooth image: what is lost is quantisation, not the 4:2:0
            // chroma a hard colour edge gives up by design.
            let img = RgbImage::from_fn(w, h, |x, y| {
                image::Rgb([
                    (x * 255 / w) as u8,
                    (y * 255 / h) as u8,
                    ((x + y) * 255 / (w + h)) as u8,
                ])
            });
            let jpeg = encode(&img, 90);
            let back = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
                .unwrap()
                .to_rgb8();
            assert_eq!(back.dimensions(), (w, h));
            let mut total = 0u64;
            for (a, b) in img.pixels().zip(back.pixels()) {
                for c in 0..3 {
                    total += u64::from(a.0[c].abs_diff(b.0[c]));
                }
            }
            let mean = total as f64 / f64::from(w * h * 3);
            assert!(mean < 4.0, "{w}x{h}: mean error {mean}");
        }
    }
}
