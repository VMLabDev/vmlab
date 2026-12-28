//! The compressed images a kernel writes and the levels a PBE names (card
//! GZ28b of `hv/docs/plans/phase-asahi/GS1-GPU.md`, S4 of
//! `GZ28-REPORT.md`).
//!
//! Mesa's Vulkan driver copies into a compressed image with a kernel that
//! writes it through a PBE descriptor naming its metadata, and loads it
//! through its compressed texture descriptor (`hk_cmd_meta.c`,
//! `pack_pbe`). The model decompresses the view's level in guest memory
//! first: a solid tile's colour fills the tile, a tile marked uncompressed
//! or zero keeps its texels, any other mode is refused by name, and every
//! tile of the level is then marked uncompressed (GD6). The PBE names the
//! image's levels, which a 3D image viewed as a 2D array counts from its
//! depth: the view's layers are as far apart as the 3D image's.

use super::image::{
    Compressed, Decompressed, WrittenImage, decode_pbe, decode_written, encode_compressed_pbe,
    encode_pbe,
};
use super::miptree::{self, Element, Miptree, Shape, Tiling};
use super::target::solid_tile_word;
use super::texture::{Dimension, Texture, decode_texture};

const ADDRESS: u64 = 0x12_3456_0000;
const META: u64 = 0x12_9876_0000;

fn shape(bytes: u32, width: u32, height: u32, layers: u32) -> Shape {
    Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(bytes),
        width,
        height,
        layers,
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

fn image(dimension: Dimension, shape: Shape, level: u32) -> WrittenImage {
    WrittenImage {
        dimension,
        channels: if shape.element.bytes == 16 {
            0x38
        } else {
            0x28
        },
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level,
        address: ADDRESS,
        shape,
    }
}

/// Bytes with no two alike in a run, from a seed.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn set_word(tree: &Miptree, meta: &mut [u8], level: usize, z: u32, tx: u32, ty: u32, word: u64) {
    let at = tree.metadata_offset(level, z, tx, ty).unwrap() as usize;
    meta[at..at + 8].copy_from_slice(&word.to_le_bytes());
}

#[test]
fn a_compressed_pbe_names_its_metadata_and_decode_pbe_refuses_it() {
    let mut s = shape(4, 64, 64, 2);
    s.mipmapped = true;
    let c = Compressed {
        image: image(Dimension::D2Array, s, 1),
        meta: META,
    };
    let bytes = encode_compressed_pbe(&c);
    let (got, compressed) = decode_written(&bytes).unwrap();
    assert_eq!(got, c.image);
    assert_eq!(compressed, Some(c));
    assert!(!got.shape.compressed);
    assert!(decode_pbe(&bytes).unwrap_err().contains("compressed"));
    // Without its extended word, the metadata is nowhere.
    let mut short = bytes.clone();
    super::cmdbuf::set_bits(&mut short, 127, 1, 0);
    let err = decode_written(&short).unwrap_err();
    assert!(err.contains("no extended word"), "{err}");
    // Mesa compresses GPU-tiled images only.
    let mut t = s;
    t.tiling = Tiling::Twiddled;
    let twiddled = encode_compressed_pbe(&Compressed {
        image: image(Dimension::D2Array, t, 1),
        meta: META,
    });
    let err = decode_written(&twiddled).unwrap_err();
    assert!(err.contains("not GPU-tiled"), "{err}");
    // An image too small to be compressed is refused by name.
    let small = encode_compressed_pbe(&Compressed {
        image: image(Dimension::D2, shape(4, 8, 8, 1), 0),
        meta: META,
    });
    let err = decode_written(&small).unwrap_err();
    assert!(err.contains("small images are never compressed"), "{err}");
}

/// Level 1 (32 by 32, 2 by 2 tiles) of a 64 by 64 mipmapped array of two
/// layers: a zero tile and a tile marked uncompressed keep their texels,
/// each solid tile is its colour, and the level's every tile is marked
/// uncompressed; level 0 and the bytes outside level 1 keep their values.
#[test]
fn a_compressed_level_is_decompressed_in_place_and_marked_uncompressed() {
    let mut s = shape(4, 64, 64, 2);
    s.mipmapped = true;
    let c = Compressed {
        image: image(Dimension::D2Array, s, 1),
        meta: META,
    };
    let tree = c.tree().unwrap();
    let m = tree.metadata.clone().unwrap();
    assert_eq!((m.levels[1].1, m.levels[1].2), (2, 2));
    let plain = miptree::uncompressed_tile_word(4).unwrap();
    let solid = solid_tile_word(4).unwrap();
    let mut guest = noise(tree.size as usize, 7);
    // Every word solid, so that a word the decompression should not touch
    // would show as changed.
    let mut meta: Vec<u8> = solid.to_le_bytes().repeat((m.size / 8) as usize);
    let mut solids = Vec::new();
    for z in 0..2 {
        for (tx, ty) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let word = match (z, tx, ty) {
                (_, 0, 0) => 0,
                (_, 1, 0) => plain,
                (0, 1, 1) => plain,
                _ => solid,
            };
            set_word(&tree, &mut meta, 1, z, tx, ty, word);
            if word == solid {
                let colour = [z as u8, tx as u8, ty as u8, 0xa5];
                let from = tree.offset(1, z, tx * 16, ty * 16) as usize;
                guest[from..from + 32].copy_from_slice(&colour.repeat(8));
                solids.push((z, tx, ty, colour));
            }
        }
    }
    let mut want = guest.clone();
    for &(z, tx, ty, colour) in &solids {
        for y in ty * 16..ty * 16 + 16 {
            for x in tx * 16..tx * 16 + 16 {
                let at = tree.offset(1, z, x, y) as usize;
                want[at..at + 4].copy_from_slice(&colour);
            }
        }
    }
    let mut want_meta = meta.clone();
    for z in 0..2 {
        for (tx, ty) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            set_word(&tree, &mut want_meta, 1, z, tx, ty, plain);
        }
    }
    let n = c.decompress(&tree, &mut guest, &mut meta).unwrap();
    assert_eq!(n.solid, solids.len());
    assert_eq!(
        n,
        Decompressed {
            solid: 3,
            undefined: 0
        }
    );
    assert!(guest == want, "the texels of the decompressed level");
    assert!(meta == want_meta, "the metadata of the decompressed level");
    // A second pass finds nothing to do.
    assert_eq!(
        c.decompress(&tree, &mut guest, &mut meta).unwrap(),
        Decompressed::default()
    );
    assert!(guest == want && meta == want_meta);
}

/// GZ28j (F10): a metadata word that is neither plain nor solid is memory
/// the image never wrote (the model writes no other word): its tile keeps
/// its texels, undefined ones, and is marked uncompressed with the rest.
/// GZ33j (C7 of GZ33c): so is a solid tile whose eight copies differ,
/// which neither Mesa's clear nor the model writes.
#[test]
fn a_tile_neither_plain_nor_solid_is_undefined_texels_and_a_solid_one_is_checked() {
    let c = Compressed {
        image: image(Dimension::D2, shape(4, 32, 32, 1), 0),
        meta: META,
    };
    let tree = c.tree().unwrap();
    let size = tree.metadata.as_ref().unwrap().size as usize;
    let mut guest = noise(tree.size as usize, 3);
    let mut meta = vec![0u8; size];
    set_word(&tree, &mut meta, 0, 0, 1, 0, 0x0123_4567_89ab_cdef);
    // A mix: one subtile solid, the rest plain.
    let plain = miptree::uncompressed_tile_word(4).unwrap();
    let mixed = (plain & !0xff) | (solid_tile_word(4).unwrap() & 0xff);
    set_word(&tree, &mut meta, 0, 0, 1, 1, mixed);
    let texels = guest.clone();
    let n = c.decompress(&tree, &mut guest, &mut meta).unwrap();
    assert_eq!(
        n,
        Decompressed {
            solid: 0,
            undefined: 2
        }
    );
    assert!(guest == texels, "the texels kept");
    let mut want = vec![0u8; size];
    tree.mark_uncompressed(&mut want);
    assert!(meta == want, "every tile marked uncompressed");
    // The reader of a texture takes the same tiles as plain.
    let mut meta = vec![0u8; size];
    set_word(&tree, &mut meta, 0, 0, 1, 0, 0x0123_4567_89ab_cdef);
    set_word(&tree, &mut meta, 0, 0, 1, 1, mixed);
    let mut read = texels.clone();
    assert_eq!(tree.resolve_compression(&mut read, &meta), Ok(2));
    assert!(read == texels);
    // A solid tile whose eight copies differ is not a solid tile.
    let mut meta = vec![0u8; size];
    set_word(&tree, &mut meta, 0, 0, 0, 1, solid_tile_word(4).unwrap());
    let before = guest.clone();
    assert_eq!(
        c.decompress(&tree, &mut guest, &mut meta).unwrap(),
        Decompressed {
            solid: 0,
            undefined: 1
        }
    );
    assert!(guest == before, "its texels kept");
    assert!(meta == want, "marked uncompressed with the rest");
    // A level too small for metadata is never compressed.
    let mut s = shape(4, 32, 32, 1);
    s.mipmapped = true;
    let c = Compressed {
        image: image(Dimension::D2, s, 2),
        meta: META,
    };
    let tree = c.tree().unwrap();
    let size = tree.metadata.as_ref().unwrap().size as usize;
    let mut meta = vec![0xffu8; size];
    let mut guest = noise(tree.size as usize, 5);
    let before = (guest.clone(), meta.clone());
    assert_eq!(
        c.decompress(&tree, &mut guest, &mut meta).unwrap(),
        Decompressed::default()
    );
    assert!((guest, meta) == before);
}

/// GZ28y: dEQP's `texture_gather.offset.*.2d.rgba8i.size_npot.*`. Level 1
/// of a mipmapped 17 by 23 image is 8 by 11: its larger side, 16 padded,
/// gives it metadata (`ail_is_level_allocated_compressed`), and its smaller
/// side under 16 makes it not compressed
/// (`ail_is_level_logically_compressed`), so the GPU reads its texels
/// plainly whatever its metadata holds: here a solid word over texels
/// that differ, what a buffer the guest's allocator gave again held. The
/// copy into level 1 leaves texels and metadata as they are; level 0 is
/// still decompressed, and the reader of the texture reads level 1 plain.
#[test]
fn a_level_whose_smaller_side_is_under_a_tile_is_not_compressed() {
    let mut s = shape(4, 17, 23, 1);
    s.mipmapped = true;
    let at_level = |level| Compressed {
        image: image(Dimension::D2, s, level),
        meta: META,
    };
    let tree = at_level(1).tree().unwrap();
    let m = tree.metadata.as_ref().unwrap();
    assert!(m.levels.len() >= 2, "{m:?}");
    assert_eq!(m.compressed, 1, "{m:?}");
    let size = m.size as usize;
    let solid = solid_tile_word(4).unwrap();
    let mut meta = vec![0u8; size];
    set_word(&tree, &mut meta, 1, 0, 0, 0, solid);
    let mut guest = noise(tree.size as usize, 7);
    let before = (guest.clone(), meta.clone());
    assert_eq!(
        at_level(1)
            .decompress(&tree, &mut guest, &mut meta)
            .unwrap(),
        Decompressed::default()
    );
    assert!(
        (guest.clone(), meta.clone()) == before,
        "level 1 is left as it is"
    );
    let mut read = guest.clone();
    assert_eq!(tree.resolve_compression(&mut read, &meta), Ok(0));
    assert!(read == guest, "the reader takes level 1 plain");
    // Level 0, 17 by 23, is compressed: its solid tile is filled.
    let tree0 = at_level(0).tree().unwrap();
    let mut meta0 = vec![0u8; tree0.metadata.as_ref().unwrap().size as usize];
    set_word(&tree0, &mut meta0, 0, 0, 0, 0, solid);
    let mut guest0 = vec![0x5au8; tree0.size as usize];
    let n = at_level(0)
        .decompress(&tree0, &mut guest0, &mut meta0)
        .unwrap();
    assert_eq!(n.solid, 1);
}

/// A 4-sample image's metadata is in samples: a 16 by 16 tile of it holds
/// 8 by 8 pixels, and its solid colour is that of every sample.
#[test]
fn a_solid_tile_of_a_multisampled_image_fills_every_sample_of_its_pixels() {
    let mut s = shape(4, 16, 16, 1);
    s.samples = 4;
    let c = Compressed {
        image: image(Dimension::D2, s, 0),
        meta: META,
    };
    let tree = c.tree().unwrap();
    let m = tree.metadata.clone().unwrap();
    assert_eq!((m.levels[0].1, m.levels[0].2), (2, 2));
    let mut guest = noise(tree.size as usize, 11);
    let mut meta = vec![0u8; m.size as usize];
    set_word(&tree, &mut meta, 0, 0, 1, 1, solid_tile_word(4).unwrap());
    let colour = [1u8, 2, 3, 4];
    let from = tree.offset(0, 0, 8, 8) as usize;
    guest[from..from + 8 * 16].copy_from_slice(&colour.repeat(32));
    let mut want = guest.clone();
    for y in 8..16 {
        for x in 8..16 {
            let at = tree.offset(0, 0, x, y) as usize;
            want[at..at + 16].copy_from_slice(&colour.repeat(4));
        }
    }
    assert_eq!(c.decompress(&tree, &mut guest, &mut meta).unwrap().solid, 1);
    assert!(guest == want);
}

/// `pack_pbe` names the image's levels. A 3D image of 1 by 1 by 4 has
/// three, from its depth; viewed as a 2D array of its four slices
/// (`hk_cmd_meta.c`'s copies) its layers are as far apart as the 3D
/// image's, which the sides alone, one level, would not give.
#[test]
fn a_view_of_more_layers_than_its_sides_levels_is_laid_out_with_the_levels_it_names() {
    let mut s3 = shape(4, 1, 1, 4);
    s3.mipmapped = true;
    s3.mipmapped_z = true;
    let three = Miptree::new(s3).unwrap();
    assert_eq!(three.levels.len(), 3);
    let mut sv = s3;
    sv.mipmapped_z = false;
    assert_eq!(Miptree::new(sv).unwrap().levels.len(), 1);
    let mut pbe = encode_pbe(&image(Dimension::D2Array, sv, 0));
    super::cmdbuf::set_bits(&mut pbe, 104, 4, 2);
    super::cmdbuf::set_bits(&mut pbe, 100, 4, 1);
    let w = decode_pbe(&pbe).unwrap();
    assert_eq!((w.level, w.shape.min_levels), (1, 3));
    let tree = w.miptree().unwrap();
    assert_eq!(tree.layer_stride, three.layer_stride);
    assert_ne!(three.layer_stride, Miptree::new(sv).unwrap().layer_stride);
    for z in 0..2 {
        assert_eq!(
            tree.offset(1, z, 0, 0),
            three.offset(1, z, 0, 0),
            "slice {z}"
        );
    }
}

/// A view of one layer at a level its sides give, as a view of one level
/// of a block-compressed image in a format of its blocks is (the level's
/// sides, level 0), needs no level after its own: its layout is that of
/// its sides. More levels than one of an image that is not mipmapped are
/// refused, and so is a layout of more levels than a descriptor names.
#[test]
fn a_view_of_one_layer_takes_more_levels_named_than_its_sides_give() {
    let mut s = shape(16, 4, 3, 1);
    s.mipmapped = true;
    let own = Miptree::new(s).unwrap();
    assert_eq!(own.levels.len(), 3);
    let mut pbe = encode_pbe(&image(Dimension::D2Array, s, 0));
    super::cmdbuf::set_bits(&mut pbe, 104, 4, 6);
    let w = decode_pbe(&pbe).unwrap();
    assert_eq!(w.shape.min_levels, 0);
    assert_eq!(w.miptree().unwrap(), own);

    let flat = shape(16, 4, 3, 1);
    let mut pbe = encode_pbe(&image(Dimension::D2, flat, 0));
    super::cmdbuf::set_bits(&mut pbe, 104, 4, 2);
    let err = decode_pbe(&pbe).unwrap_err();
    assert!(err.contains("not mipmapped"), "{err}");

    let mut many = s;
    many.min_levels = miptree::MAX_LEVELS + 1;
    assert!(Miptree::new(many).unwrap_err().contains("levels"));
}

/// GZ28j (F9): a view of one level of a block-compressed image in a format
/// of its blocks starts at the level's address and names the image's
/// `Page-aligned layers`, so its layout is a whole page long, which runs
/// past the image when the level is near its end. Through its level, the
/// span ends at the level's last element: the view is read and written
/// back from exactly those bytes, as from the padded span.
#[test]
fn a_one_level_view_spans_to_its_last_element_and_no_further() {
    // A level of 4 by 3 blocks of 16 bytes (an ASTC 4x4 level of 16 by 12
    // texels) viewed as rgba32ui, mipmapped and page aligned as the PBE
    // names it.
    let mut s = shape(16, 4, 3, 1);
    s.mipmapped = true;
    s.page_aligned_layers = true;
    let w = image(Dimension::D2, s, 0);
    let padded = w.miptree().unwrap();
    assert_eq!(padded.size, miptree::PAGE);
    let tree = padded.through_level(0);
    assert_eq!(tree.levels.len(), 1);
    assert_eq!(tree.levels[0], padded.levels[0]);
    // The level is its own 4 by 4 tile: its last element, (3, 2), is at
    // Morton index 13.
    assert_eq!(tree.size, 14 * 16);
    assert_eq!(tree.size, padded.offset(0, 0, 3, 2) + 16);
    let guest = noise(tree.size as usize, 9);
    let mut long = guest.clone();
    long.resize(padded.size as usize, 0xcd);
    let view = w.view_from(&tree, &guest);
    assert_eq!(view, w.view_from(&padded, &long));
    let new = noise(view.len(), 10);
    let mut short = guest.clone();
    w.write_back(&tree, &mut short, &new);
    w.write_back(&padded, &mut long, &new);
    assert!(short[..] == long[..short.len()]);
    assert!(long[short.len()..].iter().all(|&b| b == 0xcd));

    // Every level up to the view's is kept, and of an array the span ends
    // in the last layer: level 1 of a 64 by 64 array of two layers.
    let mut s = shape(4, 64, 64, 2);
    s.mipmapped = true;
    s.page_aligned_layers = true;
    let full = Miptree::new(s).unwrap();
    let tree = full.through_level(1);
    assert_eq!(tree.levels[..], full.levels[..2]);
    assert_eq!(tree.layer_stride, full.layer_stride);
    assert_eq!(tree.size, full.offset(1, 1, 31, 31) + 4);
    assert!(tree.size < full.size);
}

/// GZ28j (N2): decompressing a compressed image a kernel only loads
/// changes guest memory, and no reader of it sees the change: the texels
/// every tile gives through its metadata (`resolve_compression`) are the
/// same before and after, and after it the texels are those plainly.
#[test]
fn decompressing_an_image_for_a_load_changes_no_texel_any_reader_sees() {
    let mut s = shape(4, 64, 32, 2);
    s.mipmapped = true;
    let c = Compressed {
        image: image(Dimension::D2Array, s, 0),
        meta: META,
    };
    let tree = c.tree().unwrap();
    let m = tree.metadata.clone().unwrap();
    let plain = miptree::uncompressed_tile_word(4).unwrap();
    let solid = solid_tile_word(4).unwrap();
    let mut guest = noise(tree.size as usize, 13);
    let mut meta = vec![0u8; m.size as usize];
    for z in 0..2 {
        for ty in 0..2 {
            for tx in 0..4 {
                let word = match (tx + ty + z) % 4 {
                    0 => 0,
                    1 => plain,
                    2 => 0x5555_5555_5555_5555,
                    _ => solid,
                };
                set_word(&tree, &mut meta, 0, z, tx, ty, word);
                if word == solid {
                    let colour = [tx as u8, ty as u8, z as u8, 0x77];
                    let from = tree.offset(0, z, tx * 16, ty * 16) as usize;
                    guest[from..from + 32].copy_from_slice(&colour.repeat(8));
                }
            }
        }
    }
    // What a reader saw before: the texels through the metadata.
    let mut seen = guest.clone();
    tree.resolve_compression(&mut seen, &meta).unwrap();
    let (mut after, mut after_meta) = (guest.clone(), meta.clone());
    c.decompress(&tree, &mut after, &mut after_meta).unwrap();
    let mut seen_after = after.clone();
    assert_eq!(
        tree.resolve_compression(&mut seen_after, &after_meta),
        Ok(0)
    );
    let level0 = |g: &[u8]| -> Vec<u8> {
        let host = tree.to_host(g);
        host[..tree.host_offset(1) as usize].to_vec()
    };
    assert!(
        level0(&seen_after) == level0(&seen),
        "a reader sees the same texels"
    );
    assert!(
        level0(&after) == level0(&seen),
        "the texels are those plainly"
    );
    // Level 1, which the view does not name, keeps its bytes and its words.
    assert!(
        tree.to_host(&after)[tree.host_offset(1) as usize..]
            == tree.to_host(&guest)[tree.host_offset(1) as usize..]
    );
    let (at1, _, _) = m.levels[1];
    let end1 = m.levels.get(2).map_or(m.layer_stride, |l| l.0);
    assert!(after_meta[at1 as usize..end1 as usize] == meta[at1 as usize..end1 as usize]);
}

/// GZ28m (T4): the texture descriptor that the copy kernel of
/// `texture.filtering.3d.combinations.*` loads, logged on lavapipe: the 2D
/// array view of a compressed 3D image of 63 by 57 by 64 at level 6, one
/// layer. Its sides give 6 levels, the image has 7 (its depth), and the
/// descriptor names no count. The view's level follows the levels of its
/// sides, where the 3D image's is. GZ28o: a view of more layers past its
/// sides' levels has its layers as far apart as the hardware strides them,
/// by the levels of its sides alone, and its level past that stride.
#[test]
fn a_loaded_view_past_its_sides_levels_is_laid_out_up_to_its_level() {
    let bytes = [
        0x23, 0x4a, 0x88, 0xe6, 0x03, 0xe0, 0x00, 0x66, 0x00, 0x80, 0xf4, 0xff, 0xcb, 0x00, 0x00,
        0xc0, 0x00, 0x38, 0xff, 0xff, 0x02, 0x00, 0x00, 0x00,
    ];
    let t = decode_texture(&bytes).unwrap();
    assert_eq!(
        (
            t.shape.width,
            t.shape.height,
            t.shape.layers,
            t.first_level,
            t.last_level
        ),
        (63, 57, 1, 6, 6)
    );
    assert!(t.shape.mipmapped && t.acceleration.is_some());
    assert_eq!(Miptree::new(t.shape).unwrap().levels.len(), 6);
    let plain = Texture {
        acceleration: None,
        shape: Shape {
            compressed: false,
            ..t.shape
        },
        ..t
    };
    let w = WrittenImage::from_texture(&plain).unwrap();
    assert_eq!((w.level, w.shape.min_levels), (6, 7));
    let tree = w.miptree().unwrap();
    let mut s3 = Shape {
        layers: 64,
        mipmapped_z: true,
        ..plain.shape
    };
    s3.min_levels = 0;
    let three = Miptree::new(s3).unwrap();
    assert_eq!(three.levels.len(), 7);
    assert_eq!(tree.offset(6, 0, 0, 0), three.offset(6, 0, 0, 0));
    assert_eq!(tree.offset(5, 0, 0, 0), three.offset(5, 0, 0, 0));
    // Its metadata is laid out so too.
    let c = Compressed {
        image: w,
        meta: META,
    };
    assert_eq!(c.tree().unwrap().levels.len(), 7);

    let two = Texture {
        shape: Shape {
            layers: 2,
            ..plain.shape
        },
        ..plain
    };
    let w2 = WrittenImage::from_texture(&two).unwrap();
    assert_eq!(
        (w2.level, w2.shape.min_levels, w2.shape.stride_levels),
        (6, 7, 6)
    );
    let tree2 = w2.miptree().unwrap();
    assert_eq!(tree2.levels.len(), 7);
    // The stride is that of the 6 levels of the sides, as an image of two
    // layers of those levels has it.
    let sides = Miptree::new(two.shape).unwrap();
    assert_eq!(sides.levels.len(), 6);
    assert_eq!(tree2.layer_stride, sides.layer_stride);
    assert_eq!(tree2.offset(0, 1, 0, 0), sides.offset(0, 1, 0, 0));
    // Level 6 follows level 5 in each layer, from the start of the layer.
    assert_eq!(tree2.offset(6, 0, 0, 0), tree.offset(6, 0, 0, 0));
    assert_eq!(
        tree2.offset(6, 1, 0, 0),
        sides.layer_stride + tree.offset(6, 0, 0, 0)
    );
    // The span ends at the last layer's level 6, past the two strides of
    // the sides' levels when level 6 is past the first's padding.
    let last = sides.layer_stride + tree.offset(6, 0, 0, 0) + u64::from(two.shape.pixel_bytes());
    assert!(tree2.size >= last && tree2.size >= 2 * sides.layer_stride);
    assert!(tree2.size <= sides.layer_stride + tree.layer_stride);
}

/// GZ32r (B2 of GZ32n): a fragment shader's read-write load of a
/// compressed texture, the multisampled input attachment of dEQP's
/// `multisample.misc.multi_subpass`, which `from_texture` refused. The
/// load takes the image in the layout of one that is not compressed, with
/// the texture's metadata to decompress it by, and the decompressed level
/// holds the texels a reader through the metadata sees
/// (`Miptree::resolve_compression`): a solid tile's colour in every
/// sample of its pixels, and a plain tile's own bytes.
#[test]
fn a_loaded_compressed_texture_is_read_after_it_is_decompressed() {
    let mut s = shape(4, 32, 16, 1);
    s.samples = 4;
    s.compressed = true;
    let t = Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: ADDRESS,
        acceleration: Some(META),
        sparse: false,
        shape: s,
    };
    let e = WrittenImage::from_texture(&t).unwrap_err();
    assert!(e.contains("compressed"), "{e}");

    let (image, c) = WrittenImage::loaded(&t).unwrap();
    let plain = Texture {
        acceleration: None,
        shape: Shape {
            compressed: false,
            ..s
        },
        ..t
    };
    assert_eq!(image, WrittenImage::from_texture(&plain).unwrap());
    assert!(!image.shape.compressed && image.shape.samples == 4);
    let c = c.expect("the metadata of a compressed texture");
    assert_eq!((c.image, c.meta), (image, META));

    // A texture that is not compressed has none.
    assert_eq!(WrittenImage::loaded(&plain).unwrap(), (image, None));

    // The tiles of 4 samples are 8 by 8 pixels: the level of 32 by 16 has
    // 4 by 2. Tile (1, 0) is solid, its colour in every sample of its
    // first 8 pixels; tile (2, 1) is plain; the rest are zero, fresh.
    let tree = c.tree().unwrap();
    let m = tree.metadata.as_ref().unwrap();
    assert_eq!((m.levels[0].1, m.levels[0].2), (4, 2));
    let mut guest = noise(tree.size as usize, 11);
    let mut meta = vec![0u8; m.size as usize];
    let colour = [0x12, 0x34, 0x56, 0x78];
    let first = tree.offset(0, 0, 8, 0) as usize;
    guest[first..first + 8 * 4 * 4].copy_from_slice(&colour.repeat(8 * 4));
    set_word(&tree, &mut meta, 0, 0, 1, 0, solid_tile_word(4).unwrap());
    let plain_word = miptree::uncompressed_tile_word(4).unwrap();
    set_word(&tree, &mut meta, 0, 0, 2, 1, plain_word);
    let mut seen = guest.clone();
    assert_eq!(tree.resolve_compression(&mut seen, &meta), Ok(0));

    let n = c.decompress(&tree, &mut guest, &mut meta).unwrap();
    assert_eq!(
        n,
        Decompressed {
            solid: 1,
            undefined: 0
        }
    );
    assert!(guest == seen, "the texels the load reads");
    let at = tree.offset(0, 0, 15, 7) as usize;
    assert_eq!(guest[at..at + 16], colour.repeat(4)[..]);
    for (tx, ty) in [(0, 0), (1, 0), (2, 1), (3, 1)] {
        let at = tree.metadata_offset(0, 0, tx, ty).unwrap() as usize;
        assert_eq!(meta[at..at + 8], plain_word.to_le_bytes());
    }
    // The load's layout is the decompressed one: the texel the image by
    // address reads at (15, 7) is the one decompressed there.
    assert_eq!(
        image.miptree().unwrap().offset(0, 0, 15, 7),
        tree.offset(0, 0, 15, 7)
    );
}

/// The memory and the metadata of a compressed image whose host form is
/// `host`, as macOS writes it (G449): tile by tile, a subtile of 8 by 4
/// pixels that has no pixel of the image left out with mode 0, the others one
/// behind another. A level that is not compressed has its plain layout.
fn pack(tree: &Miptree, host: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let m = tree.metadata.as_ref().unwrap();
    let n = tree.shape.element.bytes as usize;
    let plain = miptree::uncompressed_tile_word(n as u32).unwrap() as u8;
    let mut guest = vec![0u8; tree.size as usize];
    let mut meta = vec![0u8; m.size as usize];
    tree.to_guest(host, &mut guest);
    for (level, &(_, tw, th)) in m.levels.iter().enumerate().take(m.compressed) {
        let lv = &tree.levels[level];
        for z in 0..lv.layers {
            for (tx, ty) in (0..th).flat_map(|ty| (0..tw).map(move |tx| (tx, ty))) {
                let (x0, y0) = (16 * tx, 16 * ty);
                let tile = tree.offset(level as u32, z, x0, y0) as usize;
                let mut modes = [0u8; 8];
                for y in y0..(y0 + 16).min(lv.height) {
                    for x in x0..(x0 + 16).min(lv.width) {
                        let place = tree.offset(level as u32, z, x, y) as usize - tile;
                        modes[place / (32 * n)] = plain;
                    }
                }
                let own = guest[tile..tile + 256 * n].to_vec();
                let mut data: Vec<u8> = own
                    .chunks_exact(32 * n)
                    .zip(modes)
                    .filter(|(_, mode)| *mode != 0)
                    .flat_map(|(subtile, _)| subtile.to_vec())
                    .collect();
                data.resize(256 * n, 0);
                guest[tile..tile + 256 * n].copy_from_slice(&data);
                set_word(tree, &mut meta, level, z, tx, ty, u64::from_le_bytes(modes));
            }
        }
    }
    (guest, meta)
}

/// G449 (card #3028), mark TR: macOS writes the mask of its window corners,
/// a compressed image of 27 by 27 pixels of one byte, tile by tile. The
/// subtiles below the last row have no data and mode 0, and those with data
/// follow one another, so the pixels at (8, 24) lie at byte 672 and not at
/// byte 704, their place in the layout. The three readers of a compressed
/// image see every pixel at its place, and a second reading after the
/// decompression in guest memory sees the same. A pixel of the 32-bit extended
/// range format (G461) is wider in the packed form of a target than in guest
/// memory.
#[test]
fn a_packed_tile_has_its_subtiles_one_behind_another() {
    use super::target::{Format, Layout, Target, View};
    for (bytes, format) in [
        (1, Format::R8Unorm),
        (4, Format::Rgba8Unorm),
        (4, Format::Bgr10Xr),
        (16, Format::Rgba32Float),
    ] {
        let n = bytes as usize;
        let side = 27;
        let c = Compressed {
            image: image(Dimension::D2, shape(bytes, side, side, 1), 0),
            meta: META,
        };
        let tree = c.tree().unwrap();
        let at = |x, y| tree.offset(0, 0, x, y) as usize;
        let pixels = noise((side * side) as usize * n, 7);
        let pixel = |x: u32, y: u32| &pixels[(y * side + x) as usize * n..][..n];
        // The image as the guest writes it.
        let (mut guest, mut meta) = pack(&tree, &pixels);
        if bytes == 1 {
            let word = tree.metadata_offset(0, 0, 0, 1).unwrap() as usize;
            let modes = [0x1f, 0x1f, 0x1f, 0x1f, 0x1f, 0, 0x1f, 0];
            assert_eq!(meta[word..word + 8], modes);
            assert_eq!(at(8, 24), 704);
            assert_eq!(guest[672], pixel(8, 24)[0]);
        }
        let check = |got: &dyn Fn(u32, u32) -> Vec<u8>, what: &str| {
            for y in 0..side {
                for x in 0..side {
                    assert_eq!(got(x, y), pixel(x, y), "{what}, {n} bytes, ({x}, {y})");
                }
            }
        };
        // Each reader takes the memory through the last texel, which cuts
        // the last tile (G1250).
        let tree = tree.through_level(0);
        assert!((tree.size as usize) < guest.len());
        guest.truncate(tree.size as usize);
        // A sampled texture.
        let mut read = guest.clone();
        assert_eq!(tree.resolve_compression(&mut read, &meta), Ok(0));
        check(&|x, y| read[at(x, y)..][..n].to_vec(), "a texture");
        // A render target that loads the image.
        let target = Target {
            index: 0,
            format,
            layout: Layout::GpuTiled,
            width: side,
            height: side,
            address: ADDRESS,
            view: View {
                meta: Some(META),
                ..View::PLAIN
            },
        };
        let mut packed = vec![0u8; target.packed_size()];
        assert_eq!(target.reach(true), guest.len());
        target.load(&guest, &mut packed);
        let found = target.load_meta(&guest, &meta, &mut packed).unwrap();
        assert_eq!(found.undefined, 0);
        let host = format.host_bytes();
        assert_eq!(packed.len(), (side * side) as usize * host);
        for y in 0..side {
            for x in 0..side {
                let mut want = pixel(x, y).to_vec();
                format.to_host(&mut want);
                let got = &packed[(y * side + x) as usize * host..][..host];
                assert_eq!(got, want, "a target, {format:?}, ({x}, {y})");
            }
        }
        // An image that a shader loads or writes, decompressed in place.
        let found = c.decompress(&tree, &mut guest, &mut meta).unwrap();
        assert_eq!(found.undefined, 0);
        assert!(found.solid > 0);
        check(&|x, y| guest[at(x, y)..][..n].to_vec(), "a written image");
        assert_eq!(tree.resolve_compression(&mut guest, &meta), Ok(0));
        check(&|x, y| guest[at(x, y)..][..n].to_vec(), "a second reading");
    }
}

/// G2610 (card #3638), mark TR: the clear of 27.3.1 marks the tiles of a
/// compressed BGRA10_XR image with a colour of 40 bits and leaves the old bytes
/// behind it. Each of the three readers sees the colour in every pixel of such a
/// tile, and the pixels of the tiles beside it as they are. A tile whose copies
/// differ is one that the image never wrote.
#[test]
fn a_tile_with_a_colour_of_40_bits_is_that_colour_in_every_pixel() {
    use super::target::{Format, Layout, Target, View};
    let (width, height, format) = (40u32, 27u32, Format::Bgra10XrWide);
    let c = Compressed {
        image: image(Dimension::D2, shape(8, width, height, 1), 0),
        meta: META,
    };
    let tree = c.tree().unwrap();
    let at = |x, y| tree.offset(0, 0, x, y) as usize;
    let old = noise(tree.size as usize, 3);
    let mut meta = vec![0u8; tree.metadata.as_ref().unwrap().size as usize];
    tree.mark_uncompressed(&mut meta);
    let channels = [384u64, 500, 1023, 894];
    let bits = (0..4).fold(0, |v, n| v | channels[n] << (10 * n));
    let colour: Vec<u8> = channels
        .iter()
        .flat_map(|c| ((*c as u16) << 6).to_le_bytes())
        .collect();
    // The tiles at (16, 0) and at the lower edge (0, 16).
    let mut guest = old.clone();
    for (tx, ty) in [(1, 0), (0, 1)] {
        set_word(&tree, &mut meta, 0, 0, tx, ty, 0x0404_0404_0404_0404);
        for copy in guest[at(tx * 16, ty * 16)..][..40].as_chunks_mut::<5>().0 {
            copy.copy_from_slice(&bits.to_le_bytes()[..5]);
        }
    }
    let written = |x: u32, y: u32| [(1, 0), (0, 1)].contains(&(x / 16, y / 16));
    let want = |x: u32, y: u32| match written(x, y) {
        true => colour.clone(),
        false => old[at(x, y)..][..8].to_vec(),
    };
    let check = |got: &dyn Fn(u32, u32) -> Vec<u8>, what: &str| {
        for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
            assert_eq!(got(x, y), want(x, y), "{what}, ({x}, {y})");
        }
    };
    let mut read = guest.clone();
    assert_eq!(tree.resolve_compression(&mut read, &meta), Ok(0));
    check(&|x, y| read[at(x, y)..][..8].to_vec(), "a texture");
    let target = Target {
        index: 0,
        format,
        layout: Layout::GpuTiled,
        width,
        height,
        address: ADDRESS,
        view: View {
            meta: Some(META),
            ..View::PLAIN
        },
    };
    assert!(!target.plain_meta(&meta));
    let mut packed = vec![0u8; target.packed_size()];
    target.load(&guest, &mut packed);
    let found = target.load_meta(&guest, &meta, &mut packed).unwrap();
    assert_eq!((found.solid, found.undefined), (2, 0));
    let host = format.host_bytes();
    for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
        let mut want = want(x, y);
        format.to_host(&mut want);
        let got = &packed[(y * width + x) as usize * host..][..host];
        assert_eq!(got, want, "a target, ({x}, {y})");
    }
    // One copy with another colour: the tile is read as it is.
    let mut torn = guest.clone();
    torn[at(16, 0) + 39] ^= 1;
    let before = torn.clone();
    assert_eq!(tree.resolve_compression(&mut torn, &meta), Ok(1));
    assert_eq!(torn[at(16, 0)..][..2048], before[at(16, 0)..][..2048]);
    let found = c.decompress(&tree, &mut guest, &mut meta).unwrap();
    assert_eq!((found.solid, found.undefined), (2, 0));
    check(&|x, y| guest[at(x, y)..][..8].to_vec(), "a written image");
    assert_eq!(tree.resolve_compression(&mut guest, &meta), Ok(0));
    check(&|x, y| guest[at(x, y)..][..8].to_vec(), "a second reading");
}

/// G1250 (card #3216), mark TR: a picture that macOS wrote reads right for
/// every texel size, at sizes that are no multiple of a tile, in every level
/// and every layer. A picture of 16-byte texels was read as it lies in memory.
/// The texels that were zero then are those of the table in section 5 of
/// `card-3196.md`: their count, the first and the last of them. A view reads
/// the memory through the last texel of its last level, which cuts the last
/// tile: that one was read as it lies in memory at every texel size.
#[test]
fn a_packed_picture_reads_right_at_every_texel_size() {
    for (width, height, zeros) in [
        (128, 100, Some((256, (8, 96), (127, 99)))),
        (252, 100, Some((496, (8, 96), (251, 99)))),
        (256, 100, Some((512, (8, 96), (255, 99)))),
        (200, 100, Some((768, (192, 8), (191, 99)))),
        (256, 64, None),
        (256, 104, None),
        (256, 128, None),
    ] {
        let mut s = shape(16, width, height, 1);
        s.compressed = true;
        let tree = Miptree::new(s).unwrap();
        // No byte of the picture is zero.
        let host = vec![1u8; tree.host_size() as usize];
        let (guest, _) = pack(&tree, &host);
        let seen = tree.to_host(&guest);
        let zero: Vec<(u32, u32)> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .zip(seen.as_chunks::<16>().0)
            .filter(|(_, texel)| texel.iter().all(|b| *b == 0))
            .map(|(at, _)| at)
            .collect();
        let found = zero
            .first()
            .map(|f| (zero.len(), *f, *zero.last().unwrap()));
        assert_eq!(found, zeros, "{width} by {height}");
    }
    for bytes in [1, 2, 4, 8, 16] {
        for (width, height) in [
            (256, 100),
            (200, 100),
            (27, 27),
            (37, 91),
            (100, 37),
            (64, 64),
        ] {
            for (layers, mipmapped) in [(1, false), (1, true), (3, false), (3, true)] {
                let mut s = shape(bytes, width, height, layers);
                s.compressed = true;
                s.mipmapped = mipmapped;
                let tree = Miptree::new(s).unwrap();
                let host = noise(tree.host_size() as usize, 5);
                let (guest, meta) = pack(&tree, &host);
                for last in 0..tree.levels.len() as u32 {
                    let view = tree.through_level(last);
                    let mut guest = guest[..view.size as usize].to_vec();
                    assert_eq!(view.resolve_compression(&mut guest, &meta), Ok(0), "{s:?}");
                    let seen = view.to_host(&guest);
                    assert!(seen == host[..seen.len()], "{s:?} through level {last}");
                }
            }
        }
    }
}
