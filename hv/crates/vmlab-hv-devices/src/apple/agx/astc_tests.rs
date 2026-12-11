//! The ASTC LDR decoder of GH15 (card GZ28s), held to an independent
//! decoder through `astc_vectors.txt` (`hv/scripts/agx-oracle/astc_vectors.py`):
//! for each of the 14 footprints one block of every block mode that the
//! footprint decodes, more multi-partition blocks, blocks the LDR profile
//! refuses and void extents, each with a digest of the oracle's texels in
//! the UNORM and the sRGB decode. In a block with an HDR endpoint mode
//! (`hdr`) the texels of that partition are the error colour in the LDR
//! profile, as the conformance tests' reference decodes them, where astcenc
//! decodes them: such a line has a digest per texel, and a texel is either
//! the oracle's or the error colour.

use super::astc::{Astc, FOOTPRINTS, decode_host};
use super::miptree::{Element, Miptree, Shape, Tiling};

const VECTORS: &str = include_str!("astc_vectors.txt");

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The oracle's float16 of a 16-bit UNORM value: truncated, 1.0 for
/// 0xffff and the value times 256 (a subnormal) below 4. The vectors'
/// script checked this against the oracle for all 65,536 values.
fn half(p: u16) -> u16 {
    if p == 0xffff {
        return 0x3c00;
    }
    if p < 4 {
        return p << 8;
    }
    let lz = p.leading_zeros();
    let q = (u32::from(p) << (lz + 1)) & 0xffff;
    ((q >> 6) | ((14 - lz) << 10)) as u16
}

fn fnv32(bytes: impl IntoIterator<Item = u8>) -> u32 {
    let mut h = 0x811c_9dc5u32;
    for b in bytes {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    h
}

fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    h
}

const MAGENTA16: [u8; 8] = [0xff, 0xff, 0, 0, 0xff, 0xff, 0xff, 0xff];

#[test]
fn every_vector_matches_the_oracle() {
    let mut count = std::collections::BTreeMap::new();
    let mut modes = std::collections::BTreeMap::new();
    // The texels of the `hdr` lines: the oracle's, and the error colour.
    let mut hdr_texels = [0usize; 2];
    for line in VECTORS.lines() {
        let mut parts = line.split(' ');
        let (fp, block, want) = (
            parts.next().unwrap(),
            hex(parts.next().unwrap()),
            parts.next().unwrap(),
        );
        let (w, h) = fp.split_once('x').unwrap();
        let (w, h): (u8, u8) = (w.parse().unwrap(), h.parse().unwrap());
        *count.entry((w, h)).or_insert(0) += 1;
        let unorm = Astc {
            width: w,
            height: h,
            srgb: false,
        };
        let srgb = Astc {
            srgb: true,
            ..unorm
        };
        let n = unorm.texels();
        let mut a = vec![0u8; n * 8];
        let mut b = vec![0u8; n * 4];
        unorm.decode_block(&block, &mut a);
        srgb.decode_block(&block, &mut b);
        let halves = |a: &[u8]| -> Vec<u8> {
            a.chunks(2)
                .flat_map(|c| half(u16::from_le_bytes([c[0], c[1]])).to_le_bytes())
                .collect()
        };
        if want == "error" {
            assert!(a.chunks(8).all(|p| p == MAGENTA16), "{line}");
            assert!(b.chunks(4).all(|p| p == [255, 0, 255, 255]), "{line}");
            continue;
        }
        if want == "hdr" {
            let texels = parts.next().unwrap();
            assert_eq!(texels.len(), n * 8, "{line}");
            for i in 0..n {
                let (u, s) = (&a[i * 8..i * 8 + 8], &b[i * 4..i * 4 + 4]);
                let error = u == MAGENTA16 && s == [255, 0, 255, 255];
                let got = fnv32(halves(u).into_iter().chain(s.iter().copied()));
                assert!(
                    error || format!("{got:08x}") == texels[i * 8..i * 8 + 8],
                    "{line}: texel {i}"
                );
                hdr_texels[usize::from(error)] += 1;
            }
            continue;
        }
        let mode = u16::from_le_bytes([block[0], block[1]]) & 0x7ff;
        if mode & 0x1ff != 0x1fc {
            modes.entry((w, h)).or_insert_with(Vec::new).push(mode);
        }
        let got = fnv(halves(&a).into_iter().chain(b.iter().copied()));
        assert_eq!(format!("{got:016x}"), want, "{line}");
    }
    // Every footprint has vectors, and every one of its decodable block
    // modes: the 4x4 footprint takes fewest, the 12x12 most.
    assert_eq!(count.len(), FOOTPRINTS.len());
    let hdr = VECTORS.lines().filter(|l| l.contains(" hdr ")).count();
    assert!(hdr >= FOOTPRINTS.len(), "{hdr}");
    assert!(hdr_texels.iter().all(|&n| n > 0), "{hdr_texels:?}");
    let distinct = |f: (u8, u8)| {
        let mut m = modes[&f].clone();
        m.sort();
        m.dedup();
        m.len()
    };
    assert!(distinct((4, 4)) > 100, "{}", distinct((4, 4)));
    assert!(distinct((12, 12)) > distinct((4, 4)));
}

/// A void extent of colour `c`, its extent all ones.
fn void_extent(c: [u16; 4]) -> [u8; 16] {
    let mut v: u128 = 0x1fc | 3 << 10 | ((1u128 << 52) - 1) << 12;
    for (i, x) in c.iter().enumerate() {
        v |= u128::from(*x) << (64 + 16 * i);
    }
    v.to_le_bytes()
}

/// GZ28s: a block of `dEQP-VK.texture.compressed.astc_6x6_unorm_block_2d_npot`
/// whose second partition has endpoint mode 2 (HDR luminance) and no
/// texel: the conformance tests take it as valid in the LDR profile, and
/// it decodes in full, as the oracle decodes it.
#[test]
fn an_hdr_partition_without_a_texel_leaves_the_block_whole() {
    let f = Astc::of(0x64, false).unwrap();
    let block = hex("13d580b05b00619b3e38bb04518fca2e");
    let mut out = [0u8; 36 * 8];
    f.decode_block(&block, &mut out);
    assert!(out.chunks(8).all(|p| p != MAGENTA16));
    // The oracle's first texel: float16 0x320a, 0x3010, 0x3010 of red,
    // green and blue, which the 16-bit values give by the oracle's
    // truncation.
    let first: Vec<u16> = (0..3)
        .map(|c| half(u16::from_le_bytes([out[c * 2], out[c * 2 + 1]])))
        .collect();
    assert_eq!(first, [0x320a, 0x3010, 0x3010]);
}

#[test]
fn blocks_by_hand() {
    let f = Astc::of(0x60, false).unwrap();
    assert_eq!((f.width, f.height), (4, 4));
    assert_eq!(
        Astc::of(0x6d, true).map(|a| (a.width, a.height)),
        Some((12, 12))
    );
    assert_eq!(Astc::of(0x6e, false), None);
    // A void extent is its 16-bit colour, and its top 8 bits in sRGB.
    let mut out = [0u8; 16 * 8];
    f.decode_block(&void_extent([0x1234, 0x8081, 0xffff, 1]), &mut out);
    let want: Vec<u8> = [0x1234u16, 0x8081, 0xffff, 1]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    assert!(out.chunks(8).all(|p| p == want));
    let s = Astc { srgb: true, ..f };
    s.decode_block(&void_extent([0x1234, 0x8081, 0xffff, 1]), &mut out);
    assert!(out[..64].chunks(4).all(|p| p == [0x12, 0x80, 0xff, 0]));
    // An all-zero block is a reserved block mode: the error colour.
    f.decode_block(&[0; 16], &mut out);
    assert!(out.chunks(8).all(|p| p == MAGENTA16));
    // Block mode 0x42: a 4x4 grid of 2-bit weights, one partition. Endpoint
    // mode 0 (luminance) decodes; mode 15 (HDR RGBA) is the error colour.
    for (cem, error) in [(0u128, false), (15, true)] {
        let v: u128 = 0x42 | cem << 13 | 0x1234_5678 << 17;
        f.decode_block(&v.to_le_bytes(), &mut out);
        assert_eq!(out.chunks(8).all(|p| p == MAGENTA16), error, "{cem}");
    }
    // An HDR void extent is an error in the LDR profile.
    let mut hdr = void_extent([0; 4]);
    hdr[1] |= 2;
    f.decode_block(&hdr, &mut out);
    assert!(out.chunks(8).all(|p| p == MAGENTA16));
}

#[test]
fn a_level_is_cropped_to_its_pixels() {
    // 7 by 6 pixels of 6x5 blocks: 2 by 2 blocks, each a void extent of its
    // own red.
    let f = Astc::of(0x63, false).unwrap();
    let mut blocks = Vec::new();
    for n in 0..4u16 {
        blocks.extend(void_extent([n * 1000, 0, 0, 0xffff]));
    }
    let out = f.decode_level(&blocks, 7, 6);
    assert_eq!(out.len(), 7 * 6 * 8);
    let red =
        |x: usize, y: usize| u16::from_le_bytes([out[(y * 7 + x) * 8], out[(y * 7 + x) * 8 + 1]]);
    assert_eq!(red(5, 4), 0);
    assert_eq!(red(6, 0), 1000);
    assert_eq!(red(0, 5), 2000);
    assert_eq!(red(6, 5), 3000);
}

#[test]
fn a_mipmapped_array_decodes_level_by_level() {
    let s = Shape {
        tiling: Tiling::Gpu,
        element: Element::block(16, 8, 6),
        width: 40,
        height: 20,
        layers: 3,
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
    let mut host = Vec::new();
    while host.len() < tree.host_size() as usize {
        host.extend(void_extent([0x4000, 0x8000, 0xc000, 0xffff]));
    }
    let f = Astc::of(0x66, true).unwrap();
    let out = decode_host(&tree, f, &host);
    let want: usize = tree
        .levels
        .iter()
        .map(|l| (l.width * l.height * l.layers * 4) as usize)
        .sum();
    assert_eq!(out.len(), want);
    assert!(out.chunks(4).all(|p| p == [0x40, 0x80, 0xc0, 0xff]));
}

/// GZ28z: the time to decode a 2048x2048 texture of the 4x4 and the 12x12
/// footprint, its blocks the vectors' decodable blocks (no void extent, no
/// error, no HDR mode) repeated. It prints the times and asserts only that
/// the decode is the same each run. By hand, in release:
/// `cargo test -p vmlab-hv-devices --release --lib astc_decode_time -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, run by hand"]
fn astc_decode_time() {
    for (w, h) in [(4u8, 4u8), (12, 12)] {
        let f = Astc {
            width: w,
            height: h,
            srgb: false,
        };
        let fp = format!("{w}x{h} ");
        let pool: Vec<Vec<u8>> = VECTORS
            .lines()
            .filter(|l| l.starts_with(&fp) && !l.contains("error") && !l.contains("hdr"))
            .map(|l| hex(l.split(' ').nth(1).unwrap()))
            .filter(|b| u16::from_le_bytes([b[0], b[1]]) & 0x1ff != 0x1fc)
            .collect();
        let size = 2048u32;
        let n = size.div_ceil(u32::from(w)) as usize * size.div_ceil(u32::from(h)) as usize;
        let blocks: Vec<u8> = (0..n).flat_map(|i| pool[i % pool.len()].clone()).collect();
        let mut times = Vec::new();
        let mut first = None;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let out = f.decode_level(&blocks, size, size);
            times.push(t.elapsed());
            let digest = fnv(out.iter().copied());
            assert_eq!(*first.get_or_insert(digest), digest);
        }
        times.sort();
        println!(
            "astc {w}x{h} 2048x2048: {} blocks of {} distinct, best {:?}, median {:?}, digest {:016x}",
            n,
            pool.len(),
            times[0],
            times[2],
            first.unwrap()
        );
    }
}
