//! The layouts of GF16 and the texture and sampler descriptors (card GZ10).
//!
//! Each layout is converted twice: by `Miptree::to_guest` and `to_host`,
//! and by a second walk written here the way Mesa's `ail_tile` walks a
//! level (`layout/tiling.cc`, read for facts under D3): row by row, the
//! Morton offset inside a tile advanced by the carry through the holes of
//! a bit mask rather than computed from the coordinates. Every element is
//! a distinct value, so a misplaced element, an overlap or a lost one
//! shows. The level offsets and tiles are pinned by hand from the rules of
//! `layout/layout.c`.

use super::cmdbuf::by_name;
use super::miptree::{
    CACHELINE, Element, MAX_IMAGE_BYTES, Miptree, PAGE, Shape, Tiling, solid_tile_word,
    uncompressed_tile_word,
};
use super::texture::{
    Border, Dimension, Filter, MipFilter, Texture, Wrap, decode_border, decode_sampler,
    decode_texture, element, encode_texture,
};

fn shape(tiling: Tiling, element: Element, width: u32, height: u32) -> Shape {
    Shape {
        tiling,
        element,
        width,
        height,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    }
}

/// The host form with every element distinct: its index in the host form,
/// spread over its bytes and offset by a seed so no element is all zero.
fn pattern(tree: &Miptree) -> Vec<u8> {
    let bytes = tree.shape.element.bytes as usize;
    let mut out = vec![0u8; tree.host_size() as usize];
    for (n, el) in out.chunks_exact_mut(bytes).enumerate() {
        let v = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        for (i, b) in el.iter_mut().enumerate() {
            *b = (v >> (8 * (i % 8))) as u8 ^ (i as u8);
        }
    }
    out
}

/// The second conversion: the guest offset of every element of every
/// level and layer in host order, by an incremental walk.
fn second_walk(tree: &Miptree) -> Vec<u64> {
    let mut out = Vec::new();
    let bytes = u64::from(tree.shape.element.bytes);
    for lv in &tree.levels {
        for z in 0..lv.layers {
            let base = u64::from(z) * tree.layer_stride + lv.offset;
            if tree.shape.tiling == Tiling::Linear {
                for y in 0..lv.height_el {
                    for x in 0..lv.width_el {
                        out.push(
                            base + u64::from(y) * u64::from(tree.shape.linear_stride)
                                + u64::from(x) * bytes,
                        );
                    }
                }
                continue;
            }
            let (tw, th) = lv.tile;
            let area = u64::from(tw) * u64::from(th);
            let per_row = u64::from(lv.stride_el.div_ceil(tw));
            // The masks of the x bits (even) and the y bits (odd) inside a
            // tile: 0x55.. cut to the bits a side of the tile needs.
            let mask_x = 0x5555_5555u64 & (u64::from(tw) * u64::from(tw) - 1);
            let mask_y = (0x5555_5555u64 & (u64::from(th) * u64::from(th) - 1)) << 1;
            let mut y_off = 0u64;
            for y in 0..lv.height_el {
                let row_tile = u64::from(y / th) * per_row;
                let mut x_off = 0u64;
                for x in 0..lv.width_el {
                    let tile = row_tile + u64::from(x / tw);
                    out.push(base + (tile * area + y_off + x_off) * bytes);
                    x_off = x_off.wrapping_sub(mask_x) & mask_x;
                }
                y_off = y_off.wrapping_sub(mask_y) & mask_y;
            }
        }
    }
    out
}

/// Both conversions of `shape`, and the checks of each: every element
/// lands where the second walk puts it, inside the span, on no other; the
/// padding keeps its bytes; and `to_host` gives back the pattern.
fn both_ways(shape: Shape) -> Miptree {
    let tree = Miptree::new(shape).unwrap_or_else(|e| panic!("{shape:?}: {e}"));
    let bytes = tree.shape.element.bytes as usize;
    let host = pattern(&tree);
    let mut guest = vec![0xa5u8; tree.size as usize];
    tree.to_guest(&host, &mut guest);
    let offsets = second_walk(&tree);
    assert_eq!(offsets.len() * bytes, host.len(), "{shape:?}");
    let mut owner = vec![false; guest.len()];
    for (n, &at) in offsets.iter().enumerate() {
        let at = at as usize;
        assert!(
            at + bytes <= guest.len(),
            "{shape:?}: element {n} at {at:#x}"
        );
        assert_eq!(
            &guest[at..at + bytes],
            &host[n * bytes..(n + 1) * bytes],
            "{shape:?}: element {n} at {at:#x}"
        );
        for o in &mut owner[at..at + bytes] {
            assert!(!*o, "{shape:?}: two elements on {at:#x}");
            *o = true;
        }
    }
    for (n, (&b, &o)) in guest.iter().zip(&owner).enumerate() {
        if !o {
            assert_eq!(b, 0xa5, "{shape:?}: padding at {n:#x} written");
        }
    }
    assert_eq!(tree.to_host(&guest), host, "{shape:?}: back");
    tree
}

const RGBA8: Element = Element::pixel(4);

#[test]
fn linear_one_image() {
    let mut s = shape(Tiling::Linear, RGBA8, 100, 30);
    s.linear_stride = 416;
    let t = both_ways(s);
    assert_eq!(t.levels.len(), 1);
    assert_eq!(t.size, 416 * 29 + 400);
    assert_eq!(t.offset(0, 0, 3, 2), 2 * 416 + 12);
}

#[test]
fn linear_array() {
    let mut s = shape(Tiling::Linear, Element::pixel(2), 33, 7);
    s.linear_stride = 80;
    s.layers = 3;
    let t = both_ways(s);
    // The default layer stride: the rows rounded up to a cache line.
    assert_eq!(t.layer_stride, (80 * 7u64).next_multiple_of(CACHELINE));
    s.linear_layer_stride = 0x400;
    assert_eq!(both_ways(s).layer_stride, 0x400);
}

#[test]
fn linear_refusals() {
    let mut s = shape(Tiling::Linear, RGBA8, 100, 30);
    s.linear_stride = 396;
    assert!(Miptree::new(s).unwrap_err().contains("stride"));
    s.linear_stride = 408; // not a multiple of 16
    assert!(Miptree::new(s).is_err());
    s.linear_stride = 416;
    s.mipmapped = true;
    assert!(Miptree::new(s).unwrap_err().contains("mipmaps"));
    let mut b = shape(Tiling::Linear, Element::block(8, 4, 4), 16, 16);
    b.linear_stride = 64;
    assert!(Miptree::new(b).is_err());
}

#[test]
fn gpu_tiled_mipmapped_levels_by_hand() {
    // 256 by 256 of 4 bytes: tiles of 64 by 64 (one page), 4 by 4 tiles.
    // Levels 0 to 2 are whole tiles (16, 4, 1); level 3 is 32 by 32, less
    // than a tile, and starts the power-of-two tail.
    let mut s = shape(Tiling::Gpu, RGBA8, 256, 256);
    s.mipmapped = true;
    let t = both_ways(s);
    let offsets: Vec<u64> = t.levels.iter().map(|l| l.offset).collect();
    assert_eq!(
        offsets,
        [
            0, 0x40000, 0x50000, 0x54000, 0x55000, 0x55400, 0x55500, 0x55580, 0x55600
        ]
    );
    let tiles: Vec<u32> = t.levels.iter().map(|l| l.tile.0).collect();
    assert_eq!(tiles, [64, 64, 64, 32, 16, 8, 4, 2, 1]);
    // One layer: not page-aligned unless the descriptor says so.
    assert_eq!(t.layer_stride, 0x55680);
    assert_eq!(t.size, 0x55680);
    // Morton inside a tile, tiles in raster order.
    assert_eq!(t.offset(0, 0, 1, 0), 4);
    assert_eq!(t.offset(0, 0, 0, 1), 8);
    assert_eq!(t.offset(0, 0, 2, 0), 16);
    assert_eq!(t.offset(0, 0, 64, 0), 0x4000);
    assert_eq!(t.offset(0, 0, 0, 64), 0x10000);
}

#[test]
fn gpu_tiled_padded_levels_by_hand() {
    // 200 by 72 of 4 bytes: 4 by 2 tiles of 64, level 0 whole tiles.
    let mut s = shape(Tiling::Gpu, RGBA8, 200, 72);
    s.mipmapped = true;
    let t = both_ways(s);
    assert_eq!(t.levels[0].offset, 0);
    assert_eq!(t.levels[1].offset, 8 * 0x4000);
    // Level 1 is 100 by 36, lower than a tile: the tail starts there, in
    // squares of the next power of two of its smaller side.
    assert_eq!(t.levels[1].tile, (64, 64));
    // The tail's allocation: 256 by 128 halved once, 128 by 64.
    assert_eq!(t.levels[2].offset, 8 * 0x4000 + 128 * 64 * 4);
    // 3 by 3 tiles of 64 at level 0 (150 by 150): level 1 (75 by 75) is
    // still one tile or more a side, padded on both sides.
    let mut s = shape(Tiling::Gpu, RGBA8, 150, 150);
    s.mipmapped = true;
    let t = both_ways(s);
    // Level 1: 9 >> 2 = 2, plus 3 >> 1 = 1 left, 1 bottom, 1 corner: 5.
    assert_eq!(t.levels[1].offset, 9 * 0x4000);
    assert_eq!(t.levels[2].offset, 14 * 0x4000);
}

#[test]
fn gpu_tiled_small_image() {
    // 40 by 20 of 1 byte: smaller than a tile of 128, so one square tile
    // of the power of two of the smaller side, 32.
    let t = both_ways(shape(Tiling::Gpu, Element::pixel(1), 40, 20));
    assert_eq!(t.levels[0].tile, (32, 32));
    assert_eq!(t.size, 64 * 32);
}

#[test]
fn gpu_tiled_every_pixel_size() {
    for bytes in [1, 2, 4, 8, 16] {
        let mut s = shape(Tiling::Gpu, Element::pixel(bytes), 130, 70);
        s.mipmapped = true;
        both_ways(s);
    }
}

/// G1250 (card #3216): the layouts of Mesa's `ail_make_miptree`
/// (`mesa-26.3.1`) for every texel size, at sizes that are a multiple of a
/// tile and at sizes that are not, with one level and all, one layer and three,
/// plain and compressed. The numbers are the count of the layouts and the
/// FNV-1a hash of what Mesa gives for them, made with its `layout.c`: the
/// strides of the layers, and of each level its offset, tile, row, metadata,
/// whether it is compressed and where its last tile starts.
#[test]
fn gpu_tiled_layouts_are_those_of_mesa() {
    const SIDES: [u32; 39] = [
        1, 2, 3, 7, 8, 15, 16, 17, 20, 27, 31, 32, 33, 37, 48, 60, 63, 64, 65, 91, 96, 100, 104,
        127, 128, 129, 150, 173, 200, 201, 252, 255, 256, 257, 300, 512, 777, 1000, 1023,
    ];
    for (bytes, mesa) in [
        (1, (10438, 0x130f_0ce5_e630_1581)),
        (2, (10438, 0x8d21_209b_0fa2_8e81)),
        (4, (10438, 0x6707_0d42_9eb2_c445)),
        (8, (10438, 0x8099_94d2_0e09_cea5)),
        (16, (10438, 0xa84_701b_551b_7f85)),
    ] {
        let (mut hash, mut count) = (0xcbf2_9ce4_8422_2325u64, 0);
        let mut put = |v: u64| {
            for b in v.to_le_bytes() {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        let sizes = SIDES
            .iter()
            .flat_map(|w| SIDES.iter().map(move |h| (*w, *h)));
        let kinds = (0..8).map(|k| (1 + (k >> 2) * 2, k & 2 != 0, k & 1 != 0));
        for ((w, h), (layers, mipmapped, compressed)) in
            sizes.flat_map(|s| kinds.clone().map(move |k| (s, k)))
        {
            if compressed && w.min(h) < 16 || mipmapped && w.max(h) == 1 {
                continue;
            }
            let mut s = shape(Tiling::Gpu, Element::pixel(bytes), w, h);
            (s.layers, s.mipmapped, s.compressed) = (layers, mipmapped, compressed);
            // Mesa's choice of the descriptor's `Page-aligned layers`.
            s.page_aligned_layers =
                mipmapped && layers > 1 && Miptree::new(s).unwrap().layer_stride > PAGE;
            let t = Miptree::new(s).unwrap();
            count += 1;
            put(t.layer_stride);
            put(t.metadata.as_ref().map_or(0, |m| m.layer_stride));
            for (l, lv) in t.levels.iter().enumerate() {
                let (tw, th) = lv.tile;
                let m = t.metadata.as_ref();
                put(lv.offset);
                put(tw.into());
                put(th.into());
                put(lv.stride_el.into());
                put(m.and_then(|m| m.levels.get(l)).map_or(u64::MAX, |m| m.0));
                put(m.is_some_and(|m| l < m.compressed).into());
                let last = ((lv.width - 1) / tw * tw, (lv.height - 1) / th * th);
                put(t.offset(l as u32, 0, last.0, last.1));
            }
        }
        assert_eq!((count, hash), mesa, "{bytes}-byte texels");
    }
}

#[test]
fn gpu_tiled_array_cube_and_3d() {
    let mut s = shape(Tiling::Gpu, RGBA8, 128, 128);
    s.mipmapped = true;
    s.layers = 6; // one cube
    s.page_aligned_layers = true;
    let t = both_ways(s);
    assert!(t.layer_stride.is_multiple_of(PAGE));
    assert_eq!(t.size, t.layer_stride * 6);
    // 3D: the depth minifies, and counts toward the levels.
    let mut s = shape(Tiling::Gpu, RGBA8, 16, 16);
    s.mipmapped = true;
    s.mipmapped_z = true;
    s.layers = 64;
    let t = both_ways(s);
    assert_eq!(t.levels.len(), 7);
    let layers: Vec<u32> = t.levels.iter().map(|l| l.layers).collect();
    assert_eq!(layers, [64, 32, 16, 8, 4, 2, 1]);
}

#[test]
fn gpu_tiled_block_compressed() {
    // BC1, 8 bytes a 4 by 4 block: 300 by 200 pixels are 75 by 50 blocks,
    // tiles of 64 by 32 blocks.
    let mut s = shape(Tiling::Gpu, Element::block(8, 4, 4), 300, 200);
    s.mipmapped = true;
    let t = both_ways(s);
    assert_eq!(t.levels[0].width_el, 75);
    assert_eq!(t.levels[0].tile, (64, 32));
    // Level 1 is 150 by 100 pixels, 38 by 25 blocks, lower than a tile:
    // the tail, whose stride is the level's width.
    assert_eq!(t.levels[1].width_el, 38);
    assert_eq!(t.levels[1].stride_el, 38);
    // ASTC 6x6 of 16 bytes, 70 by 140 blocks: 3 tiles of 32 across, an odd
    // count, so level 1 (35 by 70 blocks, still whole tiles) has its
    // stride padded by one block.
    let mut s = shape(Tiling::Gpu, Element::block(16, 6, 6), 6 * 70, 6 * 140);
    s.mipmapped = true;
    let t = both_ways(s);
    assert_eq!(t.levels[1].stride_el, t.levels[1].width_el + 1);
}

#[test]
fn twiddled_by_hand() {
    // 100 by 60 of 4 bytes: allocated as 128 by 64, tiles of 64, rows of
    // tiles 128 elements wide, the layer at a page.
    let t = both_ways(shape(Tiling::Twiddled, RGBA8, 100, 60));
    assert_eq!(t.levels[0].tile, (64, 64));
    assert_eq!(t.levels[0].stride_el, 128);
    assert_eq!(t.layer_stride, 0x8000);
    assert_eq!(t.offset(0, 0, 64, 0), 64 * 64 * 4);
    let mut s = shape(Tiling::Twiddled, RGBA8, 100, 60);
    s.mipmapped = true;
    s.layers = 3;
    let t = both_ways(s);
    let offsets: Vec<u64> = t.levels.iter().map(|l| l.offset).collect();
    // 128x64, 64x32, 32x16, 16x8, 8x4, 4x2, 2x1 of 4 bytes, each rounded
    // to a cache line.
    assert_eq!(offsets, [0, 0x8000, 0xa000, 0xa800, 0xaa00, 0xaa80, 0xab00]);
    assert_eq!(t.layer_stride, 0xc000);
}

#[test]
fn twiddled_every_form() {
    for bytes in [1, 2, 8, 16] {
        let mut s = shape(Tiling::Twiddled, Element::pixel(bytes), 37, 91);
        s.mipmapped = true;
        s.layers = 2;
        both_ways(s);
    }
    let mut s = shape(Tiling::Twiddled, Element::block(16, 4, 4), 64, 40);
    s.mipmapped = true;
    s.layers = 12; // a cube array of two
    both_ways(s);
    let mut s = shape(Tiling::Twiddled, Element::pixel(2), 8, 8);
    s.mipmapped = true;
    s.mipmapped_z = true;
    s.layers = 5;
    both_ways(s);
}

/// GZ28a (#1945, S5 of GZ28): hk clears a compressed render target with
/// `libagx_fast_clear` (an empty render pass of `indexed_draw`'s
/// `maintenance6` cases, `hk_optimize_empty_vdm`): it marks every subtile
/// of each 16 by 16 tile solid and writes the colour into the tile's first
/// 8 texels. Read as texels, the image held the colour in 8 texels of each
/// tile and the rest unwritten. Through its metadata, a solid tile is the
/// colour in every texel; a tile marked uncompressed, or of zero metadata,
/// keeps its texels; another mode and a mix of modes are undefined texels
/// read as plain (GZ28j, F10), and so is a solid tile whose copies differ
/// (GZ33j).
#[test]
fn a_solid_tile_of_a_compressed_texture_is_its_colour_in_every_texel() {
    let mut s = shape(Tiling::Gpu, RGBA8, 64, 40);
    s.compressed = true;
    let t = Miptree::new(s).unwrap();
    let m = t.metadata.as_ref().unwrap();
    assert_eq!(solid_tile_word(4), Some(0x0303_0303_0303_0303));
    let host = pattern(&t);
    let mut guest = vec![0u8; t.size as usize];
    t.to_guest(&host, &mut guest);
    let colour = [0x10u8, 0x20, 0x30, 0xff];
    // Tile (1, 2) solid, as the clear writes it; tile (2, 0) of zero
    // metadata; every other tile uncompressed.
    let mut meta = vec![0u8; m.size as usize];
    t.mark_uncompressed(&mut meta);
    let at = |x, y| t.metadata_offset(0, 0, x, y).unwrap() as usize;
    meta[at(1, 2)..at(1, 2) + 8].copy_from_slice(&solid_tile_word(4).unwrap().to_le_bytes());
    meta[at(2, 0)..at(2, 0) + 8].fill(0);
    let first = t.offset(0, 0, 16, 32) as usize;
    for k in 0..8 {
        guest[first + 4 * k..first + 4 * k + 4].copy_from_slice(&colour);
    }
    let before = guest.clone();
    let mut read = guest.clone();
    t.resolve_compression(&mut read, &meta).unwrap();
    for y in 0..40 {
        for x in 0..64 {
            let o = t.offset(0, 0, x, y) as usize;
            let want = if (16..32).contains(&x) && (32..40).contains(&y) {
                &colour[..]
            } else {
                &before[o..o + 4]
            };
            assert_eq!(&read[o..o + 4], want, "({x}, {y})");
        }
    }
    // GZ28j (F10): another mode and a mix of modes are memory the image
    // never wrote, read as plain; copies that differ are refused by name.
    let mut other = meta.clone();
    other[at(3, 1)..at(3, 1) + 8].fill(0x55);
    let mut mixed = other.clone();
    mixed[at(1, 2)] = 0x7f;
    let mut undefined = guest.clone();
    assert_eq!(t.resolve_compression(&mut undefined, &mixed), Ok(2));
    assert_eq!(undefined, before, "both tiles as their texels are");
    let mut one = guest.clone();
    assert_eq!(t.resolve_compression(&mut one, &other), Ok(1));
    assert_eq!(one, read);
    // GZ33j (C7 of GZ33c): copies that differ are memory the image never
    // wrote, read as plain and counted.
    let mut differ = guest.clone();
    differ[first + 4 * 7] ^= 1;
    let plain = differ.clone();
    assert_eq!(t.resolve_compression(&mut differ, &meta), Ok(1));
    assert!(differ == plain, "the tile as its memory holds it");
    // A short metadata buffer is refused, an uncompressed image is as read.
    assert!(
        t.resolve_compression(&mut guest.clone(), &meta[..8])
            .is_err()
    );
    let plain = Miptree::new(shape(Tiling::Gpu, RGBA8, 64, 40)).unwrap();
    let mut same = before.clone();
    plain.resolve_compression(&mut same, &[]).unwrap();
    assert_eq!(same, before);
}

/// GZ31m (L6 of GZ31l, #2106): a multisampled compressed texture, a
/// render target a shader samples, has a solid tile where Mesa's driver
/// cleared it. Its tile is 16 by 16 samples, so 8 by 8 pixels of 4
/// samples and 16 by 8 of 2, and `libagx_fast_clear` writes the colour
/// into every sample of the tile's first 8 pixels. Through its metadata
/// the tile is the colour in every sample of each of its pixels, a tile
/// cut by the image's edge as far as the image goes, and every other
/// sample keeps its value; copies that differ in one sample are read
/// plain (GZ33j).
#[test]
fn a_solid_tile_of_a_multisampled_texture_is_its_colour_in_every_sample() {
    for (samples, pw, ph) in [(4u32, 8u32, 8u32), (2, 16, 8)] {
        // 40 by 20 pixels: the last column and row of tiles are cut.
        let mut s = shape(Tiling::Gpu, RGBA8, 40, 20);
        s.samples = samples;
        s.compressed = true;
        let t = Miptree::new(s).unwrap();
        let m = t.metadata.as_ref().unwrap();
        let host = pattern(&t);
        let mut guest = vec![0u8; t.size as usize];
        t.to_guest(&host, &mut guest);
        let colour = [0x10u8, 0x20, 0x30, 0xff];
        let n = 4 * samples as usize;
        let mut meta = vec![0u8; m.size as usize];
        t.mark_uncompressed(&mut meta);
        let at = |x, y| t.metadata_offset(0, 0, x, y).unwrap() as usize;
        let (tw, th) = (40u32.div_ceil(pw), 20u32.div_ceil(ph));
        // Tile (1, 1) and the cut last tile solid, each as the clear
        // writes it: every sample of its first 8 pixels.
        let solid = [(1, 1), (tw - 1, th - 1)];
        for &(tx, ty) in &solid {
            meta[at(tx, ty)..at(tx, ty) + 8]
                .copy_from_slice(&solid_tile_word(4).unwrap().to_le_bytes());
            let first = t.offset(0, 0, tx * pw, ty * ph) as usize;
            for k in 0..8 * samples as usize {
                guest[first + 4 * k..first + 4 * k + 4].copy_from_slice(&colour);
            }
        }
        let before = guest.clone();
        let mut read = guest.clone();
        assert_eq!(t.resolve_compression(&mut read, &meta), Ok(0));
        for y in 0..20 {
            for x in 0..40 {
                let o = t.offset(0, 0, x, y) as usize;
                let inside = solid.contains(&(x / pw, y / ph));
                for k in 0..samples as usize {
                    let o = o + 4 * k;
                    let want = if inside {
                        &colour[..]
                    } else {
                        &before[o..o + 4]
                    };
                    assert_eq!(
                        &read[o..o + 4],
                        want,
                        "{samples} samples: ({x}, {y}) sample {k}"
                    );
                }
            }
        }
        // One sample of the copies differs: memory the image never wrote,
        // read as plain and counted (GZ33j).
        let first = t.offset(0, 0, pw, ph) as usize;
        let mut differ = guest.clone();
        differ[first + 8 * n - 4] ^= 1;
        let plain = differ.clone();
        assert_eq!(t.resolve_compression(&mut differ, &meta), Ok(1));
        assert!(differ[first..first + 8 * n] == plain[first..first + 8 * n]);
    }
}

/// GZ28l (F9): a texture view is read through its last level. A view of
/// one level of a block-compressed image in a format of its blocks names
/// the image's `Page-aligned layers`, so its padded span is a page from the
/// level's address; read through its level it ends at its last element and
/// gives the same texels. The levels after the view's are dropped from the
/// layout and from its metadata, which a compressed view is resolved by
/// without reaching them; a sparse view keeps the whole layout.
#[test]
fn a_texture_view_is_read_through_its_last_level() {
    // A level of 4 by 3 blocks of 16 bytes (an ASTC 4x4 level of 16 by 12
    // texels) viewed as rgba32ui, mipmapped and page aligned.
    let mut s = shape(Tiling::Gpu, Element::pixel(16), 4, 3);
    s.mipmapped = true;
    s.page_aligned_layers = true;
    let one = texture(s, Dimension::D2);
    let padded = one.miptree().unwrap();
    assert_eq!(padded.size, PAGE);
    let tree = one.read_tree().unwrap();
    assert_eq!(tree.levels.len(), 1);
    assert_eq!(tree.size, padded.offset(0, 0, 3, 2) + 16);
    assert_eq!(tree.size, 14 * 16, "the last element at Morton index 13");
    let host = pattern(&tree);
    let mut guest = vec![0u8; tree.size as usize];
    tree.to_guest(&host, &mut guest);
    let mut long = guest.clone();
    long.resize(padded.size as usize, 0xcd);
    assert_eq!(tree.to_host(&guest), padded.to_host(&long)[..host.len()]);
    assert_eq!(tree.to_host(&guest), host);

    // Levels 0 and 1 of a compressed 64 by 40 image of four levels: the
    // span ends in level 1, and level 2's metadata is not read.
    let mut c = shape(Tiling::Gpu, RGBA8, 64, 40);
    c.mipmapped = true;
    c.compressed = true;
    let mut two = texture(c, Dimension::D2);
    two.acceleration = Some(0x15_0010_0000);
    two.last_level = 1;
    let full = two.miptree().unwrap();
    assert!(full.levels.len() > 2);
    assert_eq!(full.metadata.as_ref().unwrap().levels.len(), 3);
    let tree = two.read_tree().unwrap();
    assert_eq!(tree.levels[..], full.levels[..2]);
    let m = tree.metadata.as_ref().unwrap();
    assert_eq!(m.levels[..], full.metadata.as_ref().unwrap().levels[..2]);
    assert_eq!(m.size, full.metadata.as_ref().unwrap().size);
    assert_eq!(tree.size, full.offset(1, 0, 31, 19) + 4);
    assert!(tree.size < full.size);
    let host = pattern(&full);
    let mut guest = vec![0u8; full.size as usize];
    full.to_guest(&host, &mut guest);
    let mut meta = vec![0u8; m.size as usize];
    full.mark_uncompressed(&mut meta);
    let mut short = guest[..tree.size as usize].to_vec();
    assert_eq!(tree.resolve_compression(&mut short, &meta), Ok(0));
    let kept = full.host_offset(2) as usize;
    assert_eq!(tree.to_host(&short), host[..kept]);

    // A solid last tile that the level fills 2 by 2 of: its copies lie
    // past the level's last element, and the span keeps them.
    let mut c = shape(Tiling::Gpu, RGBA8, 50, 34);
    c.compressed = true;
    let mut t = texture(c, Dimension::D2);
    t.acceleration = Some(0x15_0010_0000);
    let full = t.miptree().unwrap();
    let tree = t.read_tree().unwrap();
    let first = full.offset(0, 0, 48, 32);
    assert!(
        full.offset(0, 0, 49, 33) + 4 < first + 32,
        "the copies pass the last element"
    );
    assert_eq!(tree.size, first + 32);
    let host = pattern(&full);
    let mut guest = vec![0u8; full.size as usize];
    full.to_guest(&host, &mut guest);
    let colour = [1u8, 2, 3, 4];
    for k in 0..8 {
        let at = first as usize + 4 * k;
        guest[at..at + 4].copy_from_slice(&colour);
    }
    let m = tree.metadata.as_ref().unwrap();
    let mut meta = vec![0u8; m.size as usize];
    full.mark_uncompressed(&mut meta);
    let at = tree.metadata_offset(0, 0, 3, 2).unwrap() as usize;
    meta[at..at + 8].copy_from_slice(&solid_tile_word(4).unwrap().to_le_bytes());
    let mut short = guest[..tree.size as usize].to_vec();
    assert_eq!(tree.resolve_compression(&mut short, &meta), Ok(0));
    let o = tree.offset(0, 0, 49, 33) as usize;
    assert_eq!(short[o..o + 4], colour, "the solid tile's last texel");

    // A sparse view's page table is of the whole image.
    let sparse = Texture {
        sparse: true,
        ..two
    };
    assert_eq!(sparse.read_tree().unwrap(), sparse.miptree().unwrap());
}

#[test]
fn compressed_metadata() {
    // 64 by 40 of 4 bytes, compressed: the metadata of level 0 is 4 by 3
    // tiles of 16, allocated as 4 by 4 (powers of two) of 8 bytes. Level 1
    // (32 by 24, allocated 32 by 32) has 2 by 2; level 2 (16 by 16) has 1;
    // level 3 is under 16 and has none.
    let mut s = shape(Tiling::Twiddled, RGBA8, 64, 40);
    s.mipmapped = true;
    s.compressed = true;
    s.layers = 2;
    let t = both_ways(s);
    let m = t.metadata.as_ref().unwrap();
    assert_eq!(m.levels, [(0, 4, 3), (128, 2, 2), (256, 1, 1)]);
    assert_eq!(m.layer_stride, 384);
    assert_eq!(m.size, 768);
    // Interleaved over the smaller side (3, rounded to 2 bits), then the
    // larger side's rest: tile (3, 2) is x=0b11, y=0b10 -> 0b1101.
    assert_eq!(t.metadata_offset(0, 0, 3, 2), Some(13 * 8));
    assert_eq!(t.metadata_offset(0, 1, 0, 0), Some(384));
    // A wide level: 128 by 16 is 8 by 1 tiles, no interleave, x linear.
    let mut w = shape(Tiling::Twiddled, Element::pixel(1), 128, 16);
    w.compressed = true;
    let wt = Miptree::new(w).unwrap();
    assert_eq!(wt.metadata_offset(0, 0, 5, 0), Some(5 * 8));
    // Marked uncompressed: the mode of 4-byte pixels in every subtile of
    // every tile, the rest of the buffer untouched.
    let mut meta = vec![0u8; m.size as usize];
    t.mark_uncompressed(&mut meta);
    let word = uncompressed_tile_word(4).unwrap().to_le_bytes();
    assert_eq!(word, [0x7f; 8]);
    let mut marked = 0;
    for chunk in meta.as_chunks::<8>().0 {
        if *chunk == word {
            marked += 1;
        } else {
            assert_eq!(*chunk, [0; 8]);
        }
    }
    assert_eq!(marked, 2 * (12 + 4 + 1));
}

#[test]
fn compressed_refusals() {
    let mut s = shape(Tiling::Twiddled, RGBA8, 8, 64);
    s.compressed = true;
    assert!(Miptree::new(s).unwrap_err().contains("never compressed"));
    let mut s = shape(Tiling::Twiddled, Element::block(8, 4, 4), 64, 64);
    s.compressed = true;
    assert!(Miptree::new(s).is_err());
}

#[test]
fn bounds() {
    // 16384 by 16384 of 16 bytes is 4 GiB: refused before allocation.
    let s = shape(Tiling::Gpu, Element::pixel(16), 16384, 16384);
    let e = Miptree::new(s).unwrap_err();
    assert!(e.contains(&MAX_IMAGE_BYTES.to_string()), "{e}");
    assert!(Miptree::new(shape(Tiling::Gpu, RGBA8, 16385, 1)).is_err());
    assert!(Miptree::new(shape(Tiling::Gpu, RGBA8, 0, 1)).is_err());
    assert!(Miptree::new(shape(Tiling::Gpu, Element::pixel(12), 64, 64)).is_err());
}

fn texture(shape: Shape, dimension: Dimension) -> Texture {
    Texture {
        dimension,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: 0x15_0000_0040,
        acceleration: None,
        sparse: false,
        shape,
    }
}

#[test]
fn texture_round_trips() {
    let mut s = shape(Tiling::Gpu, RGBA8, 256, 128);
    s.mipmapped = true;
    s.page_aligned_layers = true;
    s.layers = 12;
    let mut t = texture(s, Dimension::CubeArray);
    t.shape.width = 128;
    t.last_level = 7;
    t.swizzle = [2, 1, 0, 5];
    t.srgb = true;
    let back = decode_texture(&encode_texture(&t)).unwrap();
    assert_eq!(back, t);
    assert_eq!(back.miptree().unwrap().levels.len(), 8);

    let mut l = shape(Tiling::Linear, Element::pixel(2), 33, 7);
    l.linear_stride = 80;
    l.layers = 4;
    l.linear_layer_stride = 0x280;
    let t = texture(l, Dimension::D2Array);
    let t = Texture {
        channels: 0x0a,
        ..t
    };
    assert_eq!(decode_texture(&encode_texture(&t)).unwrap(), t);

    let mut c = shape(Tiling::Twiddled, RGBA8, 64, 64);
    c.compressed = true;
    let mut t = texture(c, Dimension::D2);
    t.acceleration = Some(0x15_0010_0000);
    assert_eq!(decode_texture(&encode_texture(&t)).unwrap(), t);

    let mut d = shape(Tiling::Gpu, Element::pixel(8), 32, 32);
    d.mipmapped = true;
    d.mipmapped_z = true;
    d.layers = 9;
    let t = Texture {
        channels: 0x32,
        kind: 4,
        ..texture(d, Dimension::D3)
    };
    assert_eq!(decode_texture(&encode_texture(&t)).unwrap(), t);
}

#[test]
fn texture_by_hand() {
    // A 2D GPU-tiled RGBA8 unorm texture of 64 by 32, levels 0 to 2 of a
    // mipmapped image at 0x1234_5670, written bit by bit from the genxml.
    let mut raw = [0u8; 24];
    let mut set = |start: u32, size: u32, v: u64| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(0, 4, 2); // 2D
    set(4, 2, 2); // GPU
    set(6, 7, 0x28); // R8G8B8A8
    set(16, 3, 0);
    set(19, 3, 1);
    set(22, 3, 2);
    set(25, 3, 3);
    set(28, 14, 63);
    set(42, 14, 31);
    set(56, 4, 0);
    set(60, 4, 2);
    set(66, 36, 0x1234_5670 >> 4);
    set(102, 1, 1); // mipmapped
    set(110, 14, 0); // depth 1
    let t = decode_texture(&raw).unwrap();
    assert_eq!(t.dimension, Dimension::D2);
    assert_eq!((t.shape.width, t.shape.height), (64, 32));
    assert_eq!((t.first_level, t.last_level), (0, 2));
    assert_eq!(t.address, 0x1234_5670);
    assert_eq!(t.shape.tiling, Tiling::Gpu);
    assert_eq!(t.shape.element, RGBA8);
    assert!(t.shape.mipmapped);
    assert_eq!(t.miptree().unwrap().levels.len(), 7);
    // A linear 2D texture of 100 pixels: stride 400 written as (400-16)/16.
    let mut raw = [0u8; 24];
    let mut set = |start: u32, size: u32, v: u64| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(0, 4, 2);
    set(6, 7, 0x28);
    set(28, 14, 99);
    set(42, 14, 9);
    set(110, 16, (400 - 16) / 16);
    let t = decode_texture(&raw).unwrap();
    assert_eq!(t.shape.linear_stride, 400);
    assert_eq!(t.miptree().unwrap().size, 400 * 10);
}

#[test]
fn texture_refusals() {
    let base = texture(shape(Tiling::Gpu, RGBA8, 64, 64), Dimension::D2);
    let good = encode_texture(&base);
    let with = |start: u32, size: u32, v: u64| {
        let mut b = good.clone();
        super::cmdbuf::set_bits(&mut b, start, size, v);
        decode_texture(&b).unwrap_err()
    };
    // A dimension that no enum value names.
    assert!(with(0, 4, 9).contains('9'));
    // Layout 3 (Interchange) is the GPU-tiled layout (card #2892, G22).
    let mut three = good.clone();
    super::cmdbuf::set_bits(&mut three, 4, 2, 3);
    assert_eq!(decode_texture(&three), Ok(base));
    assert!(with(6, 7, 0x50).contains("not sampled"));
    assert!(with(6, 7, 0x02).contains("Channels"));
    assert!(with(104, 2, 1).contains("image mode 1"));
    assert!(with(104, 2, 2).contains("image mode 2"));
    assert!(with(106, 2, 1).contains("compression"));
    assert!(with(64, 1, 1).contains("sample count"));
    assert!(with(56, 4, 3).contains("levels"));
    // A cube that is not square.
    let mut c = base;
    c.dimension = Dimension::Cube;
    c.shape.layers = 6;
    c.shape.height = 32;
    assert!(
        decode_texture(&encode_texture(&c))
            .unwrap_err()
            .contains("cube")
    );
    // A view past the image's levels, other than Mesa's view of one level
    // in a format of its blocks (GZ31a): levels 0 to 2, and 1 to 1, of an
    // image of one level.
    for (first, last) in [(0, 2), (1, 1), (1, 2)] {
        let mut v = base;
        (v.first_level, v.last_level) = (first, last);
        let err = decode_texture(&encode_texture(&v))
            .unwrap()
            .miptree()
            .unwrap_err();
        assert!(err.contains("a view of levels"), "{first} to {last}: {err}");
    }
    // Compressed with no extended word.
    let mut b = good.clone();
    super::cmdbuf::set_bits(&mut b, 103, 1, 1);
    assert!(decode_texture(&b).unwrap_err().contains("extended"));
}

/// G513 of macos-m1 (card #3046), mark TR: the depth of a single 2D image is
/// not read, for the guest's Metal leaves the count of the layers of an array
/// there in a view of one of them. The depth starts at bit 110 and holds one
/// less than the count, as in `texture_by_hand`. That of a 1D image is refused.
#[test]
fn a_single_image_has_one_layer_whatever_its_depth() {
    let base = texture(shape(Tiling::Gpu, RGBA8, 64, 64), Dimension::D2);
    let mut raw = encode_texture(&base);
    super::cmdbuf::set_bits(&mut raw, 110, 14, 63);
    assert_eq!(decode_texture(&raw), Ok(base));
    super::cmdbuf::set_bits(&mut raw, 0, 4, 0);
    let why = decode_texture(&raw).unwrap_err();
    assert!(why.contains("a single image of depth 64"), "{why}");
}

/// A descriptor of our own of a texture of two planes (G52, card #2943),
/// 16 by 6: the first plane at `first` with a stride of 32, the second at
/// `second` with one of 48, channels as the 24 launches of card #2943
/// swizzle them (R from channel 2, G from 0, B from 1, A one).
pub(super) fn two_planes(first: u64, second: u64) -> Vec<u8> {
    let mut sh = shape(Tiling::Linear, Element::pixel(1), 16, 6);
    sh.linear_stride = 32;
    let mut raw = encode_texture(&Texture {
        channels: super::texture::PLANES_420,
        swizzle: [2, 0, 1, 4],
        address: first,
        ..texture(sh, Dimension::D2)
    });
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(127, 1, 1);
    set(128, 36, second >> 4);
    set(164, 16, (48 - 16) / 16);
    raw
}

/// G2030 (card #3484), mark TR: a null texture is one texel at an address of
/// the guest whose components are the constant 0. Mode 2 with anything else is
/// refused.
#[test]
fn a_null_texture_is_a_texel_of_zeros() {
    let mut raw = encode_texture(&Texture {
        swizzle: [5; 4],
        address: 0x15_0001_0000,
        channels: 0,
        ..texture(
            shape(Tiling::Twiddled, Element::pixel(1), 1, 1),
            Dimension::D2,
        )
    });
    let plain = decode_texture(&raw).unwrap();
    super::cmdbuf::set_bits(&mut raw, 104, 2, 2);
    let t = decode_texture(&raw).unwrap();
    assert_eq!(t, plain);
    assert_eq!(
        (t.address, t.swizzle, t.sparse),
        (0x15_0001_0000, [5; 4], false)
    );
    for (start, size, v) in [(16, 3, 0), (28, 14, 1), (6, 7, 0x28), (60, 4, 1), (4, 2, 2)] {
        let mut b = raw.clone();
        super::cmdbuf::set_bits(&mut b, start, size, v);
        let e = decode_texture(&b).unwrap_err();
        assert!(e.contains("image mode 2"), "bit {start}: {e}");
    }
}

/// G52 (card #2943, GPU YC18), mark TR: `Channels` 66 is an 8-bit plane
/// and one of two 8-bit channels of half its sides, whose address and
/// stride are in the extended word. Every other form is refused by name.
#[test]
fn a_texture_of_two_planes_names_its_second_in_the_extended_word() {
    use super::texture::{self, YCbCr, second_plane};
    let raw = two_planes(0x15_0000_0040, 0x15_0000_4000);
    let t = decode_texture(&raw).unwrap();
    assert_eq!((t.shape.linear_stride, t.shape.layers), (32, 1));
    // To the last element, as every linear image.
    assert_eq!(t.miptree().unwrap().size, 32 * 5 + 16);
    let (va, tree) = second_plane(&raw, &t).unwrap().unwrap();
    assert_eq!(va, 0x15_0000_4000);
    assert_eq!((tree.shape.width, tree.shape.height), (8, 3));
    assert_eq!(tree.shape.element, Element::pixel(2));
    assert_eq!((tree.shape.linear_stride, tree.size), (48, 48 * 2 + 16));
    // G84, mark TR (Q9 = O1): bit 185 is taken unread.
    let mut set = raw.clone();
    super::cmdbuf::set_bits(&mut set, 185, 1, 1);
    assert_eq!(decode_texture(&set).as_ref(), Ok(&t));
    assert_eq!(second_plane(&set, &t), second_plane(&raw, &t));
    // G468: the conversion to RGB moves no plane, and one that no picture
    // showed is refused.
    for (v, ycbcr) in [(0, YCbCr::Planes), (1, YCbCr::Full), (4, YCbCr::Video)] {
        super::cmdbuf::set_bits(&mut set, 180, 4, v);
        let with = decode_texture(&set).unwrap();
        assert_eq!(texture::ycbcr(with.kind), Ok(ycbcr));
        assert_eq!(Texture { kind: 0, ..with }, t);
        assert_eq!(second_plane(&set, &with), second_plane(&raw, &t));
    }
    // One plane has no second.
    let one = texture(shape(Tiling::Gpu, RGBA8, 64, 64), Dimension::D2);
    assert_eq!(second_plane(&encode_texture(&one), &one), Ok(None));
    for (start, size, v, why) in [
        (0, 4, 3, "that is not a plain 2D image"),
        (4, 2, 2, "that is not linear"),
        (127, 1, 0, "that is not linear"),
        (60, 4, 1, "with more than one level"),
        (13, 3, 2, "of a type other than unorm"),
        (108, 1, 1, "of a type other than unorm"),
        (28, 14, 14, "of an odd width or height"),
        (42, 14, 4, "of an odd width or height"),
        (180, 4, 2, "with the conversion 2"),
        (180, 4, 5, "with the conversion 5"),
        (180, 4, 8, "with the conversion 8"),
        (184, 1, 1, "with bit 184 set, past its second stride"),
        (186, 1, 1, "with bit 186 set, past its second stride"),
        (191, 1, 1, "with bit 191 set, past its second stride"),
    ] {
        let mut b = raw.clone();
        super::cmdbuf::set_bits(&mut b, start, size, v);
        let err = decode_texture(&b).unwrap_err();
        assert!(err.contains(why), "bit {start}: {err}");
    }
}

/// G1975 (card #3444), mark TR: `Channels` 68 has a second plane of the size of
/// the first, which may be odd. The other rules of two planes hold for it.
#[test]
fn a_texture_of_two_planes_of_one_size_has_a_whole_second_plane() {
    use super::texture::{PLANES_444, second_plane};
    let mut raw = two_planes(0x15_0000_0040, 0x15_0000_4000);
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(6, 7, PLANES_444);
    set(28, 14, 14);
    let t = decode_texture(&raw).unwrap();
    let (va, tree) = second_plane(&raw, &t).unwrap().unwrap();
    assert_eq!(va, 0x15_0000_4000);
    assert_eq!((tree.shape.width, tree.shape.height), (15, 6));
    assert_eq!(tree.shape.element, Element::pixel(2));
    assert_eq!((tree.shape.linear_stride, tree.size), (48, 48 * 5 + 30));
    for (start, size, v, why) in [
        (4, 2, 2, "that is not linear"),
        (13, 3, 2, "of a type other than unorm"),
        (184, 1, 1, "with bit 184 set, past its second stride"),
    ] {
        let mut b = raw.clone();
        super::cmdbuf::set_bits(&mut b, start, size, v);
        let err = decode_texture(&b).unwrap_err();
        assert!(err.contains(why), "bit {start}: {err}");
    }
}

/// [`two_planes`] of ten bits a channel (G2399, card #3580): the value of
/// `Channels` and of the bits past the second stride that the kernels of
/// 27.3.1 have.
pub(super) fn ten_bit_planes(first: u64, second: u64) -> Vec<u8> {
    let mut raw = two_planes(first, second);
    super::cmdbuf::set_bits(&mut raw, 6, 7, super::texture::PLANES_420_10);
    super::cmdbuf::set_bits(&mut raw, 180, 6, 0x18);
    raw
}

/// G2399 (card #3580), mark TR: `Channels` 70 is two planes of 4:2:0 with a
/// 16-bit word a channel. Without a conversion the program gets the planes, and
/// any other bits past its second stride are refused by name.
#[test]
fn a_texture_of_two_planes_of_ten_bits_has_words_of_16() {
    use super::texture::second_plane;
    let raw = ten_bit_planes(0x15_0000_0040, 0x15_0000_4000);
    let t = decode_texture(&raw).unwrap();
    assert_eq!((t.shape.element, t.kind), (Element::pixel(2), 0));
    assert_eq!(t.miptree().unwrap().size, 32 * 5 + 32);
    let (va, tree) = second_plane(&raw, &t).unwrap().unwrap();
    assert_eq!(va, 0x15_0000_4000);
    assert_eq!((tree.shape.width, tree.shape.height), (8, 3));
    assert_eq!(tree.shape.element, Element::pixel(4));
    assert_eq!((tree.shape.linear_stride, tree.size), (48, 48 * 2 + 32));
    for (start, size, v, why) in [
        (4, 2, 2, "that is not linear"),
        (13, 3, 2, "of a type other than unorm"),
        (28, 14, 14, "of an odd width or height"),
        (180, 3, 1, "with the conversion 1"),
        (180, 3, 4, "with the conversion 4"),
        (180, 3, 7, "with the conversion 7"),
        (180, 6, 0x20, "with 0x20 past its second stride"),
        (180, 6, 0x25, "with 0x25 past its second stride"),
        (186, 1, 1, "with 0x58 past its second stride"),
    ] {
        let mut b = raw.clone();
        super::cmdbuf::set_bits(&mut b, start, size, v);
        let err = decode_texture(&b).unwrap_err();
        assert!(err.contains(why), "bit {start}: {err}");
    }
}

/// G2403 (card #3597), mark TR: the three bits before the depth are the
/// conversion, and 5 is BT.709 in video range. The planes are the same. With
/// 8 bits a channel 5 was not seen, and stays refused.
#[test]
fn a_texture_of_two_planes_of_ten_bits_names_its_conversion() {
    use super::texture::{YCbCr, second_plane, ten_bit_ycbcr};
    let plain = ten_bit_planes(0x15_0000_0040, 0x15_0000_4000);
    let mut raw = plain.clone();
    super::cmdbuf::set_bits(&mut raw, 180, 6, 0x1d);
    let (t, of) = (decode_texture(&raw).unwrap(), decode_texture(&plain));
    assert_eq!(ten_bit_ycbcr(t.kind), Ok(YCbCr::Video709));
    assert_eq!(ten_bit_ycbcr(of.as_ref().unwrap().kind), Ok(YCbCr::Planes));
    assert_eq!(
        super::sampling::host_format(&t).unwrap().decoded,
        Some(super::sampling::Decoded::Planes420Ten(YCbCr::Video709))
    );
    assert_eq!(
        second_plane(&raw, &t).unwrap(),
        second_plane(&plain, &of.unwrap()).unwrap()
    );
    assert!(super::texture::ycbcr(5).is_err());
}

/// G2057 (card #3484), mark TR: the same two planes compressed in the
/// interchange layout, and a view of each, which has the rows of the surface.
#[test]
fn the_planes_of_one_size_in_the_interchange_layout_name_the_rows_of_the_surface() {
    use super::texture::{PLANE_R8, PLANES_444, R8G8, YCbCr, second_plane, ycbcr};
    let at = [0x15_0000_0000, 0x15_0000_4000];
    let mut raw = two_planes(at[0], at[1]);
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    let compressed = super::cmdbuf::by_name("Texture").field("Compressed").start;
    set(4, 2, 3);
    set(6, 7, PLANES_444);
    set(28, 14, 40 - 1);
    set(compressed, 1, 1);
    set(110, 16, 128 / 32 - 1);
    set(164, 16, 256 / 32 - 1);
    set(180, 4, 1);
    let t = decode_texture(&raw).unwrap();
    let of = |s: &Shape| (s.tiling, s.linear_stride, s.compressed);
    assert_eq!(of(&t.shape), (Tiling::Linear, 128, false));
    assert_eq!(ycbcr(t.kind), Ok(YCbCr::Full));
    let (va, tree) = second_plane(&raw, &t).unwrap().unwrap();
    assert_eq!((va, of(&tree.shape)), (at[1], (Tiling::Linear, 256, false)));
    for (channels, bytes, row) in [(PLANE_R8, 1, 128), (R8G8, 2, 256)] {
        let mut view = raw.clone();
        let mut set = |start, size, v| super::cmdbuf::set_bits(&mut view, start, size, v);
        set(6, 7, channels);
        set(28, 14, 33 - 1);
        set(110, 16, u64::from(row) / 32 - 1);
        set(164, 28, 0);
        let t = decode_texture(&view).unwrap();
        assert_eq!(of(&t.shape), (Tiling::Linear, row, false));
        assert_eq!(
            (t.shape.element, t.acceleration),
            (Element::pixel(bytes), None)
        );
    }
    let mut odd = raw.clone();
    super::cmdbuf::set_bits(&mut odd, 6, 7, PLANE_R8);
    super::cmdbuf::set_bits(&mut odd, compressed, 1, 0);
    let e = decode_texture(&odd).unwrap_err();
    assert!(e.contains("one plane of two"), "{e}");
}

#[test]
fn elements_of_every_channels_value() {
    let channels = super::cmdbuf_table::CHANNELS.values;
    let mut named = 0;
    for (name, v) in channels {
        match element(*v) {
            Some(e) => {
                named += 1;
                if name.starts_with("BC") || name.starts_with("ETC") || name.starts_with("EAC") {
                    assert_eq!((e.width, e.height), (4, 4), "{name}");
                }
                if let Some(dims) = name.strip_prefix("ASTC ") {
                    let (w, h) = dims.split_once('x').unwrap();
                    assert_eq!(
                        (e.width, e.height),
                        (w.parse().unwrap(), h.parse().unwrap())
                    );
                    assert_eq!(e.bytes, 16);
                }
            }
            None => assert!(name.contains("422") || name.starts_with("PVRTC"), "{name}"),
        }
    }
    assert_eq!(named, channels.len() - 4);
}

#[test]
fn sampler_of_the_end_of_tile_program() {
    // `agx_build_bg_eot`'s sampler: LOD 0 to infinity (the field's top),
    // linear magnify, nearest minify, no mip filter, clamp to edge, pixel
    // coordinates, compare Always but not enabled.
    let raw = by_name("Sampler").pack(&[
        ("Minimum LOD", 0),
        ("Maximum LOD", 0x3ff),
        ("Maximum anisotropy", 1),
        ("Magnify", 1),
        ("Minify", 0),
        ("Mip filter", 0),
        ("Pixel coordinates", 1),
        ("Compare func", 6),
    ]);
    let s = decode_sampler(&raw).unwrap();
    assert_eq!(s.magnify, Filter::Linear);
    assert_eq!(s.minify, Filter::Nearest);
    assert_eq!(s.mip, MipFilter::None);
    assert_eq!(s.wrap, [Wrap::ClampToEdge; 3]);
    assert!(s.pixel_coordinates);
    assert_eq!(s.compare, None);
    assert_eq!(s.min_lod, 0.0);
    assert_eq!(s.max_lod, 1023.0 / 64.0);
    assert_eq!(s.max_anisotropy, 1);
    assert_eq!(s.border, Border::TransparentBlack);
}

#[test]
fn sampler_modes() {
    let raw = by_name("Sampler").pack(&[
        ("Minimum LOD", 64),
        ("Maximum LOD", 640),
        ("Maximum anisotropy", 16),
        ("Magnify", 1),
        ("Minify", 1),
        ("Mip filter", 2),
        ("Wrap S", 1),
        ("Wrap T", 2),
        ("Wrap R", 3),
        ("Compare func", 2),
        ("Compare enable", 1),
        ("Border colour", 3),
        ("Seamful cube maps", 1),
    ]);
    let s = decode_sampler(&raw).unwrap();
    assert_eq!((s.min_lod, s.max_lod), (1.0, 10.0));
    assert_eq!(s.max_anisotropy, 16);
    assert_eq!(s.mip, MipFilter::Linear);
    assert_eq!(
        s.wrap,
        [Wrap::Repeat, Wrap::MirroredRepeat, Wrap::ClampToBorder]
    );
    assert_eq!(s.compare, Some(2));
    assert_eq!(s.border, Border::Custom);
    assert!(s.seamful_cubes);
    let mut bicubic = raw.clone();
    super::cmdbuf::set_bits(&mut bicubic, 23, 2, 2);
    assert_eq!(decode_sampler(&bicubic).unwrap().magnify, Filter::Bicubic);
    let mut clamp = raw.clone();
    super::cmdbuf::set_bits(&mut clamp, 29, 3, 4);
    assert!(decode_sampler(&clamp).unwrap_err().contains("clamp"));
    let border = by_name("Border").pack(&[
        ("Channel 0", 0x3f80_0000),
        ("Channel 1", 0),
        ("Channel 2", 0x3f00_0000),
        ("Channel 3", 0x3f80_0000),
    ]);
    assert_eq!(
        decode_border(&border).unwrap(),
        [0x3f80_0000, 0, 0x3f00_0000, 0x3f80_0000]
    );
}

/// The body of T14 over a seeded mutator of a mipmapped cube's descriptor
/// followed by texel bytes: bit flips and bytes set in the descriptor,
/// which reach every field, with no wall-clock limit.
#[test]
fn the_texture_readers_take_mutated_descriptors_without_a_panic() {
    use super::texture_fuzzing;
    let mut s = shape(Tiling::Gpu, RGBA8, 32, 32);
    s.mipmapped = true;
    s.layers = 6;
    s.page_aligned_layers = true;
    let mut t = texture(s, Dimension::Cube);
    t.last_level = 5;
    let mut image = encode_texture(&t);
    image.extend((0..4096u32).map(|n| (n * 7) as u8));
    assert_eq!(texture_fuzzing::one(&image), Some(t));
    let mut state = 0x1754u64;
    let mut step = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut accepted = 0;
    for _ in 0..3000 {
        let mut input = image.clone();
        for _ in 0..(step() % 4) + 1 {
            let pick = step();
            let at = ((pick >> 8) % 24) as usize;
            match step() % 3 {
                0 => input[at] ^= 1 << (pick % 8),
                1 => input[at] = (pick >> 32) as u8,
                _ => input[at] = 0,
            }
        }
        if texture_fuzzing::one(&input).is_some() {
            accepted += 1;
        }
        texture_fuzzing::one(&input[..(step() as usize) % input.len()]);
    }
    assert!(accepted > 0);
}

/// GZ26b2d: a multisampled texture is a 2D image or array of 2 or 4
/// samples, which round-trips and lays out a pixel's samples side by side.
#[test]
fn a_multisampled_texture_decodes_with_its_samples() {
    for (dimension, layers, samples) in [
        (Dimension::D2, 1, 4),
        (Dimension::D2, 1, 2),
        (Dimension::D2Array, 3, 4),
    ] {
        let mut sh = shape(Tiling::Gpu, RGBA8, 32, 16);
        sh.layers = layers;
        sh.samples = samples;
        let t = texture(sh, dimension);
        let raw = encode_texture(&t);
        let back = decode_texture(&raw).unwrap();
        assert_eq!(back, t, "{dimension:?} of {samples} samples");
        let dim = super::cmdbuf::bits(&raw, 0, 4);
        assert_eq!(dim, if layers > 1 { 8 } else { 4 });
        let tree = back.miptree().unwrap();
        assert_eq!(tree.shape.pixel_bytes(), 4 * samples);
        assert!(tree.size >= u64::from(32 * 16 * 4 * samples * layers));
    }
}

/// GZ26b2d: Mesa's Vulkan driver gives the input attachment of a
/// multisampled render target a compressed texture descriptor. Its texels
/// keep the layout of its samples side by side, as the uncompressed image
/// has them, and its metadata covers it in samples, as `target.rs` lays out
/// the render target's.
#[test]
fn a_compressed_multisampled_texture_keeps_its_texels_and_has_metadata_in_samples() {
    for (samples, sx, sy) in [(4, 2, 2), (2, 1, 2)] {
        let mut sh = shape(Tiling::Gpu, RGBA8, 64, 64);
        sh.samples = samples;
        let plain = texture(sh, Dimension::D2).miptree().unwrap();
        let mut t = texture(sh, Dimension::D2);
        t.shape.compressed = true;
        t.acceleration = Some(0x15_0010_0000);
        let back = decode_texture(&encode_texture(&t)).unwrap();
        assert_eq!(back, t, "{samples} samples");
        let tree = back.miptree().unwrap();
        assert_eq!(tree.levels, plain.levels, "{samples} samples");
        assert_eq!(tree.size, plain.size, "{samples} samples");
        let mut in_samples = shape(Tiling::Gpu, RGBA8, 64 * sx, 64 * sy);
        in_samples.compressed = true;
        let expect = Miptree::new(in_samples).unwrap().metadata.unwrap();
        let meta = tree.metadata.unwrap();
        assert_eq!(meta.levels, expect.levels, "{samples} samples");
        assert_eq!(meta.size, expect.size, "{samples} samples");
    }
}

/// GZ28r: a texel buffer, the linear 2D image of `TEXTURE_BUFFER_WIDTH`
/// elements a row Mesa's Vulkan driver makes of one, is read up to its
/// last element and its offset, not through the end of its last row; any
/// other texture is read whole.
#[test]
fn a_texel_buffer_is_read_to_its_last_element() {
    use super::texture::{TEXTURE_BUFFER_WIDTH, read_span};
    let el = element(0x28).unwrap();
    let mut sh = shape(Tiling::Linear, el, TEXTURE_BUFFER_WIDTH, 1);
    sh.linear_stride = 4 * TEXTURE_BUFFER_WIDTH;
    let t = Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: 0x2f_ffe9_4000,
        acceleration: None,
        sparse: false,
        shape: sh,
    };
    let with = |size: u64, offset: u64| {
        let mut bytes = encode_texture(&t);
        super::cmdbuf::set_bits(&mut bytes, 128, 32, size);
        super::cmdbuf::set_bits(&mut bytes, 160, 32, offset);
        let d = decode_texture(&bytes).unwrap();
        assert_eq!(d, t);
        let tree = d.read_tree().unwrap();
        (read_span(&bytes, &d, &tree), tree.size)
    };
    let (span, whole) = with(100, 2);
    assert_eq!(whole, 4 * u64::from(TEXTURE_BUFFER_WIDTH));
    assert_eq!(span, 4 * 102);
    // No count of elements, or one that another height would hold: the
    // whole image.
    assert_eq!(with(0, 0).0, whole);
    assert_eq!(with(u64::from(TEXTURE_BUFFER_WIDTH) + 1, 0).0, whole);
    // A full last row reads all of it.
    assert_eq!(with(u64::from(TEXTURE_BUFFER_WIDTH), 0).0, whole);
    // Any other linear image is read whole.
    let mut other = t;
    other.shape.width = 64;
    other.shape.linear_stride = 256;
    let bytes = encode_texture(&other);
    let tree = other.read_tree().unwrap();
    assert_eq!(read_span(&bytes, &other, &tree), tree.size);
}

/// GZ31a (C1): Mesa's Vulkan driver views one level of a block-compressed
/// image in a format of its blocks (`pack_texture` of `hk_image_view.c`)
/// at the level's address, with the level's sides in blocks and the
/// image's `Unk mipmapped`, as levels 0 to 1. Where those sides give one
/// level (a level of 1 by 1 blocks of a mipmapped image, or an image of
/// one level), the view decodes as its one level, 0 to 0, and its layout
/// and the span read are those of a one-level texture. Where they give
/// more, the view keeps levels 0 to 1, as before.
#[test]
fn a_view_of_one_level_in_a_format_of_its_blocks_is_its_level_0() {
    // ASTC 10x8 of 64 by 192 viewed at its last level, 1 by 1 pixels: one
    // 16-byte block, mipmapped; and a single-level BC1 image of 64 by 64
    // viewed as 16 by 16 blocks of 8 bytes.
    let mut last = shape(Tiling::Gpu, Element::pixel(16), 1, 1);
    last.mipmapped = true;
    let single = shape(Tiling::Twiddled, Element::pixel(8), 16, 16);
    for (what, s, channels) in [("mipmapped", last, 0x38), ("one level", single, 0x31)] {
        let mut t = texture(s, Dimension::D2);
        t.channels = channels;
        t.last_level = 1;
        let got = decode_texture(&encode_texture(&t)).unwrap();
        assert_eq!((got.first_level, got.last_level), (0, 0), "{what}");
        let plain = Texture { last_level: 0, ..t };
        assert_eq!(
            got,
            decode_texture(&encode_texture(&plain)).unwrap(),
            "{what}"
        );
        let tree = got.read_tree().unwrap();
        assert_eq!(tree.levels.len(), 1, "{what}");
        assert_eq!(tree, plain.read_tree().unwrap(), "{what}");
    }
    // A level whose sides give more than one: levels 0 to 1 stay.
    let mut wide = shape(Tiling::Gpu, Element::pixel(16), 7, 24);
    wide.mipmapped = true;
    let mut t = texture(wide, Dimension::D2);
    t.channels = 0x38;
    t.last_level = 1;
    let got = decode_texture(&encode_texture(&t)).unwrap();
    assert_eq!((got.first_level, got.last_level), (0, 1));
    assert!(got.miptree().unwrap().levels.len() > 1);
}

/// N3 of #2943, N4 of #2944: the memory of a texture is that of each of its
/// planes, so a kernel that writes the second plane alone writes the texture
/// that it samples. A write between the planes or behind them does not.
#[test]
fn a_write_of_the_second_plane_alone_is_a_write_of_the_texture() {
    use super::compute::samples_written;
    use super::image::WrittenImage;
    use super::texture::plane_spans;
    let (first, second) = (0x15_0000_0040, 0x15_0000_4000);
    let raw = two_planes(first, second);
    let t = decode_texture(&raw).unwrap();
    let ends = [first + 32 * 5 + 16, second + 48 * 2 + 16];
    assert_eq!(plane_spans(&raw, &t), [first..ends[0], second..ends[1]]);
    let one = texture(shape(Tiling::Gpu, RGBA8, 64, 64), Dimension::D2);
    let size = one.read_tree().unwrap().size;
    assert_eq!(
        plane_spans(&encode_texture(&one), &one),
        std::iter::once(one.address..one.address + size).collect::<Vec<_>>()
    );
    // One pixel of r8, a linear image.
    let mut sh = shape(Tiling::Linear, Element::pixel(1), 1, 1);
    sh.linear_stride = 16;
    let meets = |address| {
        let written = WrittenImage {
            dimension: Dimension::D2,
            channels: 0,
            kind: 0,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            level: 0,
            address,
            shape: sh,
        };
        samples_written(&raw, &t, &written)
    };
    for (address, want) in [
        (first, true),
        (ends[0], false),
        (second - 16, false),
        (second, true),
        (ends[1] - 1, true),
        (ends[1], false),
    ] {
        assert_eq!(meets(address), want, "a write at {address:#x}");
    }
}

/// A descriptor of our own of a texture of an extended range colour plane
/// and an alpha plane (stop G162, card #2973), in the form of the render
/// targets of that format (`target_tests::planes_pbe`).
pub(super) fn xr_planes(width: u32, height: u32, colour: u64, alpha: u64) -> Vec<u8> {
    let mut raw = encode_texture(&Texture {
        channels: super::texture::PLANES_XR10A8,
        kind: 5,
        swizzle: [2, 1, 0, 3],
        address: colour,
        ..texture(shape(Tiling::Gpu, RGBA8, width, height), Dimension::D2)
    });
    let across = u64::from(width.div_ceil(16) - 1);
    let compressed = super::cmdbuf::by_name("Texture").field("Compressed").start;
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(4, 2, super::miptree::INTERCHANGE);
    set(compressed, 1, 1);
    set(110, 14, across);
    set(127, 1, 1);
    set(128, 36, alpha >> 4);
    set(164, 16, across);
    raw
}

/// G162 (card #2973), mark TR: the texture of two planes is read in the
/// rows that `Target::planes` writes, and every other form is refused.
#[test]
fn a_texture_of_a_colour_and_an_alpha_plane_is_read_as_its_target_is_written() {
    use super::texture::second_plane;
    let (colour, alpha) = (0x15_0000_0000, 0x15_0001_0000);
    let raw = xr_planes(100, 20, colour, alpha);
    let t = decode_texture(&raw).unwrap();
    assert_eq!((t.address, t.acceleration), (colour, None));
    assert_eq!(
        (t.shape.tiling, t.shape.linear_stride),
        (Tiling::Linear, 448)
    );
    let (va, tree) = second_plane(&raw, &t).unwrap().unwrap();
    assert_eq!((va, tree.shape.linear_stride), (alpha, 112));
    assert_eq!(tree.shape.element, Element::pixel(1));
    for (start, size, v, why) in [
        (0, 4, 3, "that is not a plain 2D image"),
        (4, 2, 2, "in the interchange layout"),
        (60, 4, 1, "with more than one level"),
        (13, 3, 0, "of a type other than XR"),
        (110, 14, 3, "with 4 and 7 tiles in a row"),
        (164, 14, 3, "with 7 and 4 tiles in a row"),
    ] {
        let mut odd = raw.clone();
        super::cmdbuf::set_bits(&mut odd, start, size, v);
        let got = decode_texture(&odd).unwrap_err();
        assert!(got.contains(why), "{why}: {got}");
    }
}

/// [`xr_planes`] in the linear form of 27.3.1 (G2053, card #3484), with the
/// strides `strides`.
pub(super) fn linear_xr_planes(
    (width, height): (u32, u32),
    [colour, alpha]: [u64; 2],
    strides: [u32; 2],
) -> Vec<u8> {
    let mut raw = xr_planes(width, height, colour, alpha);
    let compressed = super::cmdbuf::by_name("Texture").field("Compressed").start;
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(4, 2, 0);
    set(compressed, 1, 0);
    set(110, 16, u64::from(strides[0]) / 16 - 1);
    set(164, 16, u64::from(strides[1]) / 16 - 1);
    raw
}

/// G2053 (card #3484), mark TR: the linear form of the texture has the stride
/// of each plane.
#[test]
fn a_linear_texture_of_a_colour_and_an_alpha_plane_names_both_strides() {
    use super::texture::second_plane;
    let at = [0x15_0000_0000, 0x15_0001_0000];
    let raw = linear_xr_planes((100, 20), at, [512, 160]);
    let t = decode_texture(&raw).unwrap();
    assert_eq!((t.address, t.acceleration), (at[0], None));
    assert_eq!(
        (t.shape.tiling, t.shape.linear_stride),
        (Tiling::Linear, 512)
    );
    let (va, tree) = second_plane(&raw, &t).unwrap().unwrap();
    assert_eq!((va, tree.shape.linear_stride), (at[1], 160));
    let compressed = super::cmdbuf::by_name("Texture").field("Compressed").start;
    for (start, size, v, why) in [
        (compressed, 1, 1, "that is linear with other flags"),
        (127, 1, 0, "that is linear with other flags"),
        (60, 4, 1, "with more than one level"),
        (13, 3, 0, "of a type other than XR"),
        (180, 4, 1, "with bits set past its second plane"),
        (110, 16, 20, "with strides of 336 and 160 bytes for 100"),
        (164, 16, 5, "with strides of 512 and 96 bytes for 100"),
    ] {
        let mut odd = raw.clone();
        super::cmdbuf::set_bits(&mut odd, start, size, v);
        let got = decode_texture(&odd).unwrap_err();
        assert!(got.contains(why), "{why}: {got}");
    }
}
