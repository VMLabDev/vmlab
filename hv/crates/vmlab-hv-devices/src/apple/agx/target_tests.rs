//! The attachments of the Vulkan driver's render pass in guest memory
//! (phase asahi GS3, card GZ26 of `hv/docs/plans/phase-asahi/GS1-GPU.md`,
//! GP-l, GR22): every renderable format stored and loaded back exactly, in
//! every form the driver's end-of-tile descriptor names (a level of a
//! mipmapped image, layers, two and four samples, compression), the
//! metadata of a compressed target, and the tilebuffer layout of eight
//! attachments. None of them needs a device.

use super::image::Decompressed;
use super::miptree;
use super::target::{self, Format, Layout, Target, View, values};
use super::vulkan;

/// A pseudo-random byte for `n` and `seed`.
fn byte(n: usize, seed: u64) -> u8 {
    let mut x = (n as u64)
        .wrapping_add(seed)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^= x >> 29;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    (x >> 32) as u8
}

fn linear_stride(t: &Target) -> u32 {
    match t.layout {
        Layout::Linear { stride } => stride,
        Layout::GpuTiled => unreachable!("a linear target"),
    }
}

fn gpu(format: Format, width: u32, height: u32, view: View) -> Target {
    Target {
        index: 0,
        format,
        layout: Layout::GpuTiled,
        width,
        height,
        address: 0x1_0000_0000,
        view,
    }
}

/// The forms of an attachment of the Vulkan driver, named, for `format`.
fn forms(format: Format) -> Vec<(&'static str, Target)> {
    let bytes = format.bytes() as u32;
    let linear = Target::plain(
        0,
        format,
        Layout::Linear {
            stride: (37 * bytes).next_multiple_of(16) + 16,
        },
        37,
        21,
        0x1_0000_0000,
    );
    let level = View {
        level: 2,
        levels: 7,
        layers: 1,
        base: Some((100, 70)),
        ..View::PLAIN
    };
    let layered = View {
        layers: 3,
        page_aligned_layers: true,
        ..View::PLAIN
    };
    // GZ31e: a linear 2D array, its layers a stride past the rows' that
    // the extended word names.
    let linear_layers = Target {
        view: View {
            layers: 3,
            linear_layer_stride: (u64::from(linear_stride(&linear)) * 21).next_multiple_of(0x80)
                + 0x100,
            ..View::PLAIN
        },
        ..linear
    };
    let meta = Some(0x2_0000_0000);
    vec![
        ("linear", linear),
        ("linear, 3 layers", linear_layers),
        ("GPU-tiled", gpu(format, 100, 70, View::PLAIN)),
        ("level 2 of 7", gpu(format, 25, 17, level)),
        ("3 layers", gpu(format, 40, 24, layered)),
        (
            "2 samples",
            gpu(
                format,
                33,
                20,
                View {
                    samples: 2,
                    ..View::PLAIN
                },
            ),
        ),
        (
            "4 samples, 2 layers",
            gpu(
                format,
                33,
                20,
                View {
                    samples: 4,
                    layers: 2,
                    ..View::PLAIN
                },
            ),
        ),
        (
            "compressed",
            gpu(
                format,
                48,
                40,
                View {
                    meta,
                    ..View::PLAIN
                },
            ),
        ),
        (
            "compressed, level 1 of 6, 2 layers",
            gpu(
                format,
                24,
                20,
                View {
                    level: 1,
                    levels: 6,
                    layers: 2,
                    base: Some((48, 40)),
                    meta,
                    ..View::PLAIN
                },
            ),
        ),
        (
            "compressed, 4 samples",
            gpu(
                format,
                20,
                16,
                View {
                    samples: 4,
                    meta,
                    ..View::PLAIN
                },
            ),
        ),
    ]
}

/// The proof of GZ26: for every renderable format and every form, the
/// end-of-tile descriptor that Mesa's Vulkan driver writes decodes to the
/// target, and what the store of one job writes the load of the next job
/// gives back exactly, every byte of every sample of every layer, while
/// every byte of guest memory that the store does not own keeps its value
/// (GR22: the model reads its own write-back).
#[test]
fn every_attachment_format_is_loaded_exactly_as_it_was_stored() {
    let formats = Format::all();
    assert_eq!(
        formats.len(),
        58,
        "the renderable formats of ail_pixel_format, and the two 4-bit ones with alpha first"
    );
    let mut checked = 0;
    for (n, format) in formats.iter().enumerate() {
        for (what, t) in forms(*format) {
            let pbe = target::encode_target_pbe(&t);
            let decoded = target::decode_pbe(0, &pbe)
                .unwrap_or_else(|why| panic!("{format:?} {what}: {why}"));
            assert_eq!(decoded, t, "{format:?} {what}: the descriptor");
            let span = t.span();
            assert!(span > 0, "{format:?} {what}");
            let before: Vec<u8> = (0..span).map(|i| byte(i, 7 + n as u64)).collect();
            let mut packed: Vec<u8> = (0..t.packed_size())
                .map(|i| byte(i, 1000 + n as u64))
                .collect();
            // Half floats on the host (G2554): those that a texel gives.
            if format.host_bytes() != format.bytes() {
                format.to_guest(&mut packed);
                format.to_host(&mut packed);
            }
            let mut guest = before.clone();
            t.store(&packed, &mut guest);
            let mut back = vec![0u8; t.packed_size()];
            t.load(&guest, &mut back);
            assert!(
                back == packed,
                "{format:?} {what}: the load differs from the store"
            );
            // A compressed target: the store marks its tiles uncompressed,
            // and the next job's load takes them as they are.
            let mut meta = vec![0x5au8; t.meta_bytes()];
            t.mark_meta(&mut meta);
            assert_eq!(
                t.load_meta(&guest, &meta, &mut back),
                Ok(Decompressed::default()),
                "{format:?} {what}"
            );
            assert!(
                back == packed,
                "{format:?} {what}: the metadata changed the load"
            );
            // The bytes the store owns: storing the old contents back
            // restores guest memory exactly, so no byte outside them moved.
            let mut old = vec![0u8; t.packed_size()];
            t.load(&before, &mut old);
            let mut restored = guest.clone();
            t.store(&old, &mut restored);
            assert!(
                restored == before,
                "{format:?} {what}: the store wrote outside its texels"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 58 * 10);
}

/// Card #2989: the store and the load, which go row by row, move the bytes
/// that a walk of one pixel after the other moves, which is what they did
/// before: of every renderable format in every form, and at sizes under a
/// tile, over it and no multiple of it. The reference takes the offset of
/// each pixel from the layout ([`Target::offset`] and `Miptree::offset`).
#[test]
fn the_rows_of_a_target_move_the_bytes_that_its_pixels_one_by_one_do() {
    let mut checked = 0;
    let xr = [Format::Bgra10XrWide, Format::Bgr10Xr];
    let every = Format::all().into_iter().chain(xr);
    for (n, format) in every.enumerate() {
        let sizes = [(1, 1), (5, 3), (17, 90), (130, 9), (64, 64), (129, 65)];
        let tiled = sizes.map(|(w, h)| ("GPU-tiled", gpu(format, w, h, View::PLAIN)));
        for (what, t) in forms(format).into_iter().chain(tiled) {
            let element = format.bytes() * t.view.samples as usize;
            let host = format.host_bytes() * t.view.samples as usize;
            let tree = t.tree().unwrap();
            let packed: Vec<u8> = (0..t.packed_size()).map(|i| byte(i, n as u64)).collect();
            let before: Vec<u8> = (0..t.span()).map(|i| byte(i, 99 + n as u64)).collect();
            let (mut stored, mut loaded) = (before.clone(), vec![0u8; packed.len()]);
            let mut at = 0;
            for z in 0..t.view.layers {
                for y in 0..t.height {
                    for x in 0..t.width {
                        let g = match z {
                            0 => t.offset(x, y),
                            _ => tree.offset(t.view.level, z, x, y) as usize,
                        };
                        let mut texel = packed[at..at + host].to_vec();
                        format.to_guest(&mut texel);
                        stored[g..g + element].copy_from_slice(&texel);
                        let mut texel = before[g..g + element].to_vec();
                        format.to_host(&mut texel);
                        loaded[at..at + host].copy_from_slice(&texel);
                        at += host;
                    }
                }
            }
            let name = format!("{format:?} {what} {}x{}", t.width, t.height);
            let (mut guest, mut back) = (before.clone(), vec![0u8; packed.len()]);
            t.store(&packed, &mut guest);
            assert!(guest == stored, "{name}: the store");
            t.load(&before, &mut back);
            assert!(back == loaded, "{name}: the load");
            checked += 1;
        }
    }
    assert_eq!(checked, 60 * 16);
}

/// A sample of a multisampled pixel is beside the pixel's others, and the
/// tile is the page tile of the whole pixel (`ail_get_block_size_B`,
/// `libagx_image_texel_address`).
#[test]
fn the_samples_of_a_pixel_are_side_by_side_in_a_tile_of_the_whole_pixel() {
    let t = gpu(
        Format::Rgba8Unorm,
        70,
        40,
        View {
            samples: 4,
            ..View::PLAIN
        },
    );
    let tree = t.tree().unwrap();
    assert_eq!(tree.levels[0].tile, (32, 32), "16-byte pixels");
    assert_eq!(t.offset(1, 0), 16);
    assert_eq!(t.offset(0, 1), 32);
    assert_eq!(t.offset(32, 0), 32 * 32 * 16);
    let mut packed = vec![0u8; t.packed_size()];
    // Sample 3 of pixel (5, 2).
    let at = (2 * 70 + 5) * 16 + 3 * 4;
    packed[at..at + 4].copy_from_slice(&[1, 2, 3, 4]);
    let mut guest = vec![0u8; t.span()];
    t.store(&packed, &mut guest);
    let o = t.offset(5, 2) + 12;
    assert_eq!(&guest[o..o + 4], &[1, 2, 3, 4]);
    let two = gpu(
        Format::Rgba16Float,
        70,
        40,
        View {
            samples: 2,
            ..View::PLAIN
        },
    );
    assert_eq!(
        two.tree().unwrap().levels[0].tile,
        (32, 32),
        "16-byte pixels"
    );
}

/// GZ31e: the end-of-tile PBE that Mesa's Vulkan driver writes for a
/// view of a linear image whose view type is an array (`pack_pbe`) has
/// the extended word of a linear 2D array, with no acceleration buffer:
/// its layers and layer stride. A layered store puts each layer a layer
/// stride on, a 2D store of it is its first layer, and the bytes between
/// the layers keep their values.
#[test]
fn a_linear_layered_target_stores_each_layer_a_layer_stride_on() {
    let format = Format::Rgba8Unorm;
    let stride = 16 * 4 + 32;
    let layer_stride = 0x80 * 12;
    let t = Target {
        view: View {
            layers: 4,
            linear_layer_stride: layer_stride,
            ..View::PLAIN
        },
        ..Target::plain(0, format, Layout::Linear { stride }, 16, 9, 0x1_0000_0000)
    };
    let mut pbe = target::encode_target_pbe(&t);
    assert_eq!(pbe[15] >> 7, 1, "the extended bit");
    let ext = u64::from_le_bytes(pbe[16..].try_into().unwrap());
    assert_eq!(ext & 0x7ff, 3, "Depth (linear), less 1");
    assert_eq!(ext >> 11 & 0x7ff_ffff, (layer_stride - 0x80) >> 7);
    assert_eq!(target::decode_pbe(0, &pbe), Ok(t));
    let tree = t.tree().unwrap();
    assert_eq!(tree.layer_stride, layer_stride);
    assert_eq!(
        t.span() as u64,
        3 * layer_stride + u64::from(stride) * 8 + 16 * 4
    );
    let mut guest = vec![0u8; t.span()];
    let packed: Vec<u8> = (0..t.packed_size()).map(|i| byte(i, 3)).collect();
    t.store(&packed, &mut guest);
    for z in 0..4usize {
        for y in 0..9usize {
            let row = &guest[z * layer_stride as usize + y * stride as usize..][..16 * 4];
            let want = &packed[(z * 9 + y) * 16 * 4..][..16 * 4];
            assert_eq!(row, want, "layer {z}, row {y}");
        }
        let gap = z * layer_stride as usize + stride as usize * 8 + 16 * 4;
        let end = (gap + layer_stride as usize - stride as usize * 8 - 16 * 4).min(guest.len());
        assert!(guest[gap..end].iter().all(|b| *b == 0), "past layer {z}");
    }
    // The 2D end-of-tile store of a view of one layer of it (the
    // dimension of `HK_DESC_USAGE_BG_EOT`): its first layer.
    pbe[0] = (pbe[0] & 0xf0) | 2;
    let first = target::decode_pbe(0, &pbe).unwrap();
    assert_eq!(first.view.layers, 1);
    assert_eq!(first.view.linear_layer_stride, layer_stride);
    assert_eq!(first.offset(3, 2), 2 * stride as usize + 3 * 4);
}

/// A layer of a view is a layer stride after the one before it, and a
/// level of a mipmapped image is stored without touching the others.
#[test]
fn a_layer_is_a_layer_stride_on_and_a_level_leaves_the_others_alone() {
    let t = gpu(
        Format::Rgba8Unorm,
        64,
        64,
        View {
            layers: 4,
            levels: 7,
            ..View::PLAIN
        },
    );
    let tree = t.tree().unwrap();
    assert_eq!(tree.levels.len(), 7);
    let mut guest = vec![0u8; t.span()];
    let packed = vec![0xffu8; t.packed_size()];
    t.store(&packed, &mut guest);
    for z in 0..4u64 {
        let layer = &guest[(z * tree.layer_stride) as usize..][..64 * 64 * 4];
        assert!(layer.iter().all(|b| *b == 0xff), "layer {z}, level 0");
        let rest = &guest[(z * tree.layer_stride) as usize + 64 * 64 * 4..][..128];
        assert!(rest.iter().all(|b| *b == 0), "layer {z}, level 1");
    }
    let one = Target {
        width: 32,
        height: 32,
        view: View {
            level: 1,
            base: Some((64, 64)),
            ..t.view
        },
        ..t
    };
    let mut guest = vec![0u8; one.span()];
    one.store(&vec![0x11u8; one.packed_size()], &mut guest);
    assert!(guest[..64 * 64 * 4].iter().all(|b| *b == 0), "level 0 kept");
    let l1 = tree.levels[1].offset as usize;
    assert!(guest[l1..l1 + 32 * 32 * 4].iter().all(|b| *b == 0x11));
}

/// The metadata of a compressed target: the model marks the rendered
/// level's tiles uncompressed and leaves the other levels' tiles alone,
/// loads a tile marked uncompressed or zero as it is, fills a solid tile
/// with its colour, and loads a tile in any other mode as plain, counting
/// it (GZ28l, F10).
#[test]
fn a_compressed_target_is_marked_uncompressed_and_a_solid_tile_is_filled() {
    let meta_at = Some(0x2_0000_0000);
    let base = gpu(
        Format::Rgba8Unorm,
        48,
        40,
        View {
            levels: 6,
            layers: 2,
            meta: meta_at,
            ..View::PLAIN
        },
    );
    let mtree = base.meta_tree().unwrap().unwrap();
    let m = mtree.metadata.as_ref().unwrap();
    assert_eq!(base.meta_bytes() as u64, m.size);
    let plain = miptree::uncompressed_tile_word(4).unwrap();
    let solid = target::solid_tile_word(4).unwrap();
    assert_eq!(plain, 0x7f7f_7f7f_7f7f_7f7f);
    assert_eq!(solid, 0x0303_0303_0303_0303);
    // Level 1 is rendered: its tiles are marked, level 0's are not.
    let one = Target {
        width: 24,
        height: 20,
        view: View {
            level: 1,
            base: Some((48, 40)),
            ..base.view
        },
        ..base
    };
    let mut meta = vec![0u8; one.meta_bytes()];
    one.mark_meta(&mut meta);
    let word = |meta: &[u8], n: usize, z: u32, x: u32, y: u32| {
        let at = mtree.metadata_offset(n, z, x, y).unwrap() as usize;
        u64::from_le_bytes(meta[at..at + 8].try_into().unwrap())
    };
    for z in 0..2 {
        for y in 0..2 {
            for x in 0..2 {
                assert_eq!(
                    word(&meta, 1, z, x, y),
                    plain,
                    "level 1 ({x}, {y}) of layer {z}"
                );
            }
        }
        assert_eq!(word(&meta, 0, z, 0, 0), 0, "level 0 of layer {z}");
    }
    // Level 0: a solid tile, written as libagx_fast_clear writes it.
    let mut guest = vec![0u8; base.span()];
    let tree = base.tree().unwrap();
    let colour = [9u8, 8, 7, 6];
    let from = tree.offset(0, 1, 16, 16) as usize;
    for c in guest[from..from + 32].as_chunks_mut::<4>().0 {
        c.copy_from_slice(&colour);
    }
    let mut meta = vec![0u8; base.meta_bytes()];
    base.mark_meta(&mut meta);
    let at = mtree.metadata_offset(0, 1, 1, 1).unwrap() as usize;
    meta[at..at + 8].copy_from_slice(&solid.to_le_bytes());
    let mut packed = vec![0u8; base.packed_size()];
    base.load(&guest, &mut packed);
    assert_eq!(
        base.load_meta(&guest, &meta, &mut packed),
        Ok(solid_tiles(1))
    );
    let px = |x: usize, y: usize| {
        let at = ((48 * 40) + y * 48 + x) * 4;
        [packed[at], packed[at + 1], packed[at + 2], packed[at + 3]]
    };
    for (x, y) in [(16, 16), (31, 31), (20, 25)] {
        assert_eq!(
            px(x, y),
            colour,
            "({x}, {y}) of layer 1 is the tile's colour"
        );
    }
    assert_eq!(px(15, 16), [0; 4], "outside the tile");
    assert_eq!(px(32, 16), [0; 4], "outside the tile");
    // GZ33j (C7 of GZ33c): copies that differ are memory the image never
    // wrote, loaded as plain and counted; a short buffer is refused.
    let mut bad = guest.clone();
    bad[from + 4] ^= 1;
    let mut plain_load = vec![0u8; base.packed_size()];
    base.load(&bad, &mut plain_load);
    let mut read = plain_load.clone();
    assert_eq!(
        base.load_meta(&bad, &meta, &mut read),
        Ok(Decompressed {
            solid: 0,
            undefined: 1
        })
    );
    assert!(read == plain_load, "the tile as its memory holds it");
    let why = base.load_meta(&guest, &meta[..8], &mut packed).unwrap_err();
    assert!(why.contains("the metadata is short"), "{why}");
    // GZ28l (F10): a mode that is neither plain nor solid is memory the
    // image never wrote. Its texels load as they are in guest memory, as a
    // plain tile's do, here with a word of texel bytes beside it.
    let texels: Vec<u8> = (0..guest.len()).map(|n| byte(n, 7)).collect();
    let mut plain_packed = vec![0u8; base.packed_size()];
    base.load(&texels, &mut plain_packed);
    let mut packed = plain_packed.clone();
    meta[at..at + 8].copy_from_slice(&0x1234u64.to_le_bytes());
    let other = mtree.metadata_offset(0, 0, 2, 0).unwrap() as usize;
    meta[other..other + 8].copy_from_slice(b"texels!\0");
    assert_eq!(
        base.load_meta(&texels, &meta, &mut packed),
        Ok(Decompressed {
            solid: 0,
            undefined: 2
        })
    );
    assert!(packed == plain_packed, "an undefined tile loads as plain");
}

/// GZ28o: the tile mode `0xff000000ff000000` that render target 0 of a
/// later job had in the six `fragdepth.*_d32_sfloat_multisample_{2,4}`
/// cases (GZ28m). It is no mode: it is two texels of opaque black. The case
/// renders a 16 by 16 rgba8 image of four samples at an address, its body
/// the 4096 bytes up to its metadata, and later makes a 16 by 16 rgba8
/// image of one sample at the same address, whose metadata starts at 1024
/// bytes, inside the first image's body. Mesa writes no metadata when it
/// makes an image, and the render pass loads the new image before anything
/// stored it, so the tile's word is the first image's black texels: memory
/// the image never wrote, whose texels Vulkan leaves undefined (GZ28l,
/// F10). The tile loads as a plain one, and the store marks it so.
#[test]
fn the_mode_of_the_multisample_cases_is_the_texels_of_the_image_before() {
    let at = 0x2f_fff3_0000;
    let four = Target {
        address: at,
        ..gpu(
            Format::Rgba8Unorm,
            16,
            16,
            View {
                samples: 4,
                meta: Some(at + 0x1000),
                ..View::PLAIN
            },
        )
    };
    let one = Target {
        address: at,
        ..gpu(
            Format::Rgba8Unorm,
            16,
            16,
            View {
                meta: Some(at + 0x400),
                ..View::PLAIN
            },
        )
    };
    // The addresses the log of the cases gives (lavapipe, `b1977`).
    assert_eq!(four.span(), 0x1000);
    assert_eq!(one.span(), 0x400);
    let mut guest = vec![0u8; four.span()];
    let mut black = vec![0u8; four.packed_size()];
    for texel in black.as_chunks_mut::<4>().0 {
        *texel = [0, 0, 0, 0xff];
    }
    four.store(&black, &mut guest);
    let (body, meta) = guest.split_at(one.span());
    let meta = &meta[..one.meta_bytes()];
    let mtree = one.meta_tree().unwrap().unwrap();
    let word = |meta: &[u8]| {
        let w = mtree.metadata_offset(0, 0, 0, 0).unwrap() as usize;
        u64::from_le_bytes(meta[w..w + 8].try_into().unwrap())
    };
    assert_eq!(word(meta), 0xff00_0000_ff00_0000);
    let mut plain = vec![0u8; one.packed_size()];
    one.load(body, &mut plain);
    let mut packed = plain.clone();
    assert_eq!(
        one.load_meta(body, meta, &mut packed),
        Ok(Decompressed {
            solid: 0,
            undefined: 1
        })
    );
    assert!(packed == plain, "the undefined tile loads as plain");
    let mut stored = meta.to_vec();
    one.mark_meta(&mut stored);
    assert_eq!(word(&stored), miptree::uncompressed_tile_word(4).unwrap());
}

/// What [`Target::load_meta`] gives for `n` solid tiles and nothing else.
fn solid_tiles(n: usize) -> Decompressed {
    Decompressed {
        solid: n,
        undefined: 0,
    }
}

/// A solid tile of a multisampled target gives every sample of each of its
/// pixels the colour: a tile is 16 by 16 samples, 8 by 8 pixels at four.
#[test]
fn a_solid_tile_of_four_samples_covers_eight_by_eight_pixels() {
    let t = gpu(
        Format::R32Float,
        20,
        16,
        View {
            samples: 4,
            meta: Some(0x2_0000_0000),
            ..View::PLAIN
        },
    );
    let mtree = t.meta_tree().unwrap().unwrap();
    assert_eq!(
        mtree.metadata.as_ref().unwrap().levels[0].1,
        3,
        "40 samples across"
    );
    let mut guest = vec![0u8; t.span()];
    let from = t.offset(8, 0);
    for c in guest[from..from + 8 * 16].as_chunks_mut::<4>().0 {
        c.copy_from_slice(&1.5f32.to_le_bytes());
    }
    let mut meta = vec![0u8; t.meta_bytes()];
    let at = mtree.metadata_offset(0, 0, 1, 0).unwrap() as usize;
    meta[at..at + 8].copy_from_slice(&target::solid_tile_word(4).unwrap().to_le_bytes());
    let mut packed = vec![0u8; t.packed_size()];
    t.load(&guest, &mut packed);
    assert_eq!(t.load_meta(&guest, &meta, &mut packed), Ok(solid_tiles(1)));
    let sample = |x: usize, y: usize, s: usize| {
        let at = ((y * 20 + x) * 4 + s) * 4;
        f32::from_le_bytes(packed[at..at + 4].try_into().unwrap())
    };
    for (x, y) in [(8, 0), (15, 7), (12, 3)] {
        for s in 0..4 {
            assert_eq!(sample(x, y, s), 1.5, "sample {s} of ({x}, {y})");
        }
    }
    assert_eq!(sample(16, 0, 0), 0.0);
    assert_eq!(sample(8, 8, 0), 0.0);
}

/// The tilebuffer layout of Mesa's `agx_build_tilebuffer_layout`: the
/// alignment is the renderable format's block size, so an RGBA8 target
/// (one byte, four components) goes after an R32 one; sRGB and RGB10A2
/// pack their components; eight attachments fit where their bytes do, and
/// past 64 bytes a sample, or a tile past 32 KiB at four samples, a target
/// is spilled and the next ones still placed (GF40).
#[test]
fn the_tilebuffer_layout_of_eight_attachments_is_mesas() {
    let at = |index, format| Target::plain(index, format, Layout::GpuTiled, 8, 8, 0);
    let f = |channels, kind| Format::of(channels, kind, false, false);
    assert_eq!(Format::Rgba8Unorm.tile_align(), 1);
    assert_eq!(Format::Rgba8Srgb.tile_align(), 4);
    assert_eq!(
        Format::of(values::R8, values::UNORM, true, false).tile_bytes(),
        4
    );
    assert_eq!(f(values::R10G10B10A2, values::UINT).tile_bytes(), 8);
    assert_eq!(f(values::R5G6B5, values::UNORM).tile_bytes(), 6);
    assert_eq!(f(values::R11G11B10, values::FLOAT).tile_bytes(), 4);
    assert_eq!(
        target::tile_offsets(&[at(0, Format::Rgba8Unorm), at(1, Format::R32Float)]),
        Ok(vec![(4, 0), (0, 1)])
    );
    assert_eq!(
        target::tile_offsets(&[at(0, Format::Rgba8Unorm), at(1, Format::Rgba8Srgb)]),
        Ok(vec![(4, 0), (0, 1)])
    );
    let eight: Vec<Target> = (0..8).map(|i| at(i, Format::Rgba16Float)).collect();
    let layout = target::tile_layout(&eight, 1);
    assert_eq!(
        layout.offsets,
        (0..8).map(|i| (8 * i, i)).collect::<Vec<_>>()
    );
    assert!(layout.spilled.is_empty());
    assert_eq!(layout.sample_bytes, 64);
    let four = target::tile_layout(&eight, 4);
    assert_eq!(four.offsets.len(), 3, "24 bytes a sample at four samples");
    assert_eq!(four.spilled, vec![3, 4, 5, 6, 7]);
    let mixed = [
        at(0, Format::Rgba32Float),
        at(1, Format::Rgba32Float),
        at(2, Format::Rgba32Float),
        at(3, Format::Rgba32Float),
        at(4, f(values::R32G32B32A32, values::UINT)),
        at(5, Format::R8Unorm),
    ];
    let layout = target::tile_layout(&mixed, 1);
    assert_eq!(layout.spilled, vec![4, 5]);
    let why = target::tile_offsets(&mixed).unwrap_err();
    assert!(why.starts_with("render target 4 does not fit"), "{why}");
}

/// GZ31d C4: every renderable format has a host colour attachment. Whether the
/// device renders to it is asked at the job.
#[test]
fn every_renderable_format_has_a_host_colour_attachment() {
    use ash::vk::Format as F;
    let without: Vec<Format> = Format::all()
        .into_iter()
        .filter(|f| vulkan::host_format(*f).is_none())
        .collect();
    assert_eq!(without, Vec::<Format>::new());
    // Half floats, as in the M1's tile (G2554, card #3640).
    let small = [values::R5G6B5, values::R5G5B5A1, values::R4G4B4A4]
        .map(|c| Format::of(c, values::UNORM, false, true));
    for (format, host) in [
        (small[0], F::R16G16B16A16_SFLOAT),
        (small[1], F::R16G16B16A16_SFLOAT),
        (small[2], F::R16G16B16A16_SFLOAT),
        (
            Format::of(values::R9G9B9E5, values::FLOAT, false, false),
            F::E5B9G9R9_UFLOAT_PACK32,
        ),
    ] {
        assert_eq!(vulkan::host_format(format), Some(host), "{format:?}");
    }
}

/// G2554 (card #3640), `target_b5g6r5` and `target_bgr5a1` of #3630 in small:
/// the host has a packed format of 16 bits as half floats. Every word comes back,
/// in each order of its components, red is where the order says, and a value in
/// the middle of two goes to the even one, as on the M1.
#[test]
fn the_packed_formats_of_16_bits_are_half_floats_on_the_host() {
    let of = |channels, bgra| Format::of(channels, values::UNORM, false, bgra);
    let a4 = |bgra| of(values::R4G4B4A4, bgra).with_alpha_first().unwrap();
    // The format, and its words of a red and of an alpha of 1.
    for (format, red, alpha) in [
        (of(values::R5G6B5, false), 0x001f, 0),
        (of(values::R5G6B5, true), 0xf800, 0),
        (of(values::R5G5B5A1, false), 0x001f, 0x8000),
        (of(values::R5G5B5A1, true), 0x7c00, 0x8000),
        (of(values::R4G4B4A4, false), 0x000f, 0xf000),
        (of(values::R4G4B4A4, true), 0x0f00, 0xf000),
        (a4(false), 0x00f0, 0x000f),
        (a4(true), 0xf000, 0x000f),
    ] {
        let words: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_le_bytes).collect();
        let mut there = words.clone();
        format.to_host(&mut there);
        assert_eq!(there.len(), words.len() / 2 * format.host_bytes());
        format.to_guest(&mut there);
        assert!(there == words, "{format:?}");
        let pack = |colour: [u16; 4]| {
            let mut texel = colour.map(u16::to_le_bytes).concat();
            format.to_guest(&mut texel);
            u16::from_le_bytes(texel.try_into().unwrap())
        };
        assert_eq!(pack([0x3c00, 0, 0, 0]), red, "{format:?}");
        assert_eq!(pack([0x4000, 0xbc00, 0x7e00, 0x3c00]), red | alpha);
    }
    // 0.5 is between 0 and 1 of one bit, between 15 and 16 of 5 bits, and
    // between 31 and 32 of 6 bits.
    let mut texel = [0x3800u16; 4].map(u16::to_le_bytes).concat();
    of(values::R5G5B5A1, true).to_guest(&mut texel);
    assert_eq!(texel, (16u16 << 10 | 16 << 5 | 16).to_le_bytes());
    let mut texel = [0x3800u16; 4].map(u16::to_le_bytes).concat();
    of(values::R5G6B5, true).to_guest(&mut texel);
    assert_eq!(texel, (16u16 << 11 | 32 << 5 | 16).to_le_bytes());
}

/// The descriptor's own refusals of what the driver's attachments add: a
/// compressed target without its acceleration buffer, levels that the
/// mipmapped flag does not match, a level past the image's levels, and a
/// sparse one (GZ27).
#[test]
fn a_descriptor_the_renderer_does_not_take_is_refused_by_name() {
    let t = gpu(
        Format::Rgba8Unorm,
        32,
        32,
        View {
            levels: 6,
            layers: 2,
            meta: Some(0x2_0000_0000),
            ..View::PLAIN
        },
    );
    let good = target::encode_target_pbe(&t);
    assert_eq!(target::decode_pbe(5, &good).map(|d| d.view), Ok(t.view));
    let with = |start: u32, size: u32, value: u128| {
        let mut raw = u128::from_le_bytes(good[..16].try_into().unwrap());
        raw &= !(((1u128 << size) - 1) << start);
        raw |= value << start;
        let mut out = good;
        out[..16].copy_from_slice(&raw.to_le_bytes());
        out
    };
    for (pbe, says) in [
        (with(127, 1, 0), "no acceleration buffer"),
        (with(58, 1, 0), "6 levels and the mipmapped flag false"),
        (with(60, 2, 2), "a sparse attachment"),
        (with(100, 4, 6), "level 6 of an image of 6 levels"),
    ] {
        let why = target::decode_pbe(5, &pbe).unwrap_err();
        assert!(why.starts_with("render target 5: "), "{why}");
        assert!(why.contains(says), "{why} does not say {says}");
    }
}

/// R2 of GZ26c (GZ26d): Mesa stores a render pass that is not layered
/// through the view's PBE of dimension 2D, which keeps the view's layer
/// count. Such a descriptor, plain or multisampled, is the target of its
/// first layer: the same target as the descriptor of one layer, whose
/// span, load and store reach the first layer alone.
#[test]
fn a_2d_descriptor_of_more_than_one_layer_is_its_first_layer() {
    for (samples, dimension) in [(1, 2u128), (4, 4)] {
        for layers in [2u32, 4, 6, 10, 32] {
            let array = gpu(
                Format::Rgba8Unorm,
                64,
                64,
                View {
                    layers,
                    samples,
                    ..View::PLAIN
                },
            );
            let first = gpu(
                Format::Rgba8Unorm,
                64,
                64,
                View {
                    layers: 1,
                    samples,
                    ..View::PLAIN
                },
            );
            let pbe = target::encode_target_pbe(&array);
            let mut raw = u128::from_le_bytes(pbe[..16].try_into().unwrap());
            raw = (raw & !0xf) | dimension;
            let mut flat = pbe;
            flat[..16].copy_from_slice(&raw.to_le_bytes());
            let got = target::decode_pbe(0, &flat)
                .unwrap_or_else(|why| panic!("{layers} layers, {samples} samples: {why}"));
            assert_eq!(got, first, "{layers} layers, {samples} samples");
            assert!(got.span() < array.span(), "{layers} layers");
            assert_eq!(got.packed_size(), array.packed_size() / layers as usize);
            // A store writes the first layer and nothing past it.
            let packed: Vec<u8> = (0..got.packed_size()).map(|n| byte(n, 7)).collect();
            let mut guest = vec![0xa5u8; array.span()];
            got.store(&packed, &mut guest);
            assert!(guest[got.span()..].iter().all(|b| *b == 0xa5));
            let mut back = vec![0u8; got.packed_size()];
            got.load(&guest, &mut back);
            assert_eq!(back, packed);
        }
    }
}

/// R1 of GZ25b: a job that stores no render target takes its samples from
/// its sample locations, the defaults of one count or 0 for one sample, and
/// any other locations are refused by name.
#[test]
fn a_job_with_no_target_takes_its_samples_from_its_sample_locations() {
    assert_eq!(target::samples_of_locations(0), Ok(1));
    for n in [1, 2, 4] {
        let ctrl = target::default_sample_locations(n).unwrap();
        assert_eq!(target::samples_of_locations(ctrl), Ok(n));
    }
    let why = target::samples_of_locations(0x1234).unwrap_err();
    assert!(why.contains("sample locations 0x1234"), "{why}");
}

/// GZ31d C5: Vulkan's `R4G4B4A4` and `B4G4R4A4`, alpha in the low bits,
/// are PBEs of the 4-bit channels with alpha in memory channel 0, the
/// swizzles `[3, 2, 1, 0]` and `[3, 0, 1, 2]` (the component of each memory
/// channel, GZ28n L5). They decode to the formats with alpha first and
/// encode back to the same swizzle; another order, or alpha first on
/// channels of other widths, is still refused by name.
#[test]
fn the_4_bit_formats_with_alpha_in_the_low_bits_are_stored() {
    let pbe = |channels, swizzle| {
        target::encode_pbe(
            channels,
            values::UNORM,
            swizzle,
            64,
            64,
            0,
            Layout::GpuTiled,
        )
    };
    for (swizzle, bgra) in [([3, 2, 1, 0], true), ([3, 0, 1, 2], false)] {
        let t = target::decode_pbe(0, &pbe(values::R4G4B4A4, swizzle))
            .unwrap_or_else(|why| panic!("{swizzle:?}: {why}"));
        let want = Format::of(values::R4G4B4A4, values::UNORM, false, bgra)
            .with_alpha_first()
            .unwrap();
        assert_eq!(t.format, want, "{swizzle:?}");
        assert_eq!(t.format.pbe_swizzle(), swizzle);
        assert_eq!(target::decode_pbe(0, &target::encode_target_pbe(&t)), Ok(t));
    }
    for (channels, swizzle) in [
        (values::R4G4B4A4, [3, 1, 0, 2]),
        (values::R4G4B4A4, [1, 2, 3, 0]),
        (values::R5G5B5A1, [3, 2, 1, 0]),
        (values::R8G8B8A8, [3, 0, 1, 2]),
    ] {
        let why = target::decode_pbe(0, &pbe(channels, swizzle)).unwrap_err();
        assert!(
            why.contains("a swizzle the renderer does not store"),
            "{channels:#x} {swizzle:?}: {why}"
        );
    }
    assert!(Format::Rgba8Unorm.with_alpha_first().is_err());
}

/// GZ31i: a render target takes the components the fragment shader writes
/// into it, and one the shader does not name every component.
#[test]
fn a_render_target_takes_only_the_components_its_shader_writes() {
    use ash::vk::ColorComponentFlags as C;
    let writes = [(0, 0b0110), (2, 0b1111)];
    assert_eq!(vulkan::write_mask(&writes, 0), C::G | C::B);
    assert_eq!(vulkan::write_mask(&writes, 1), C::RGBA);
    assert_eq!(vulkan::write_mask(&writes, 2), C::RGBA);
    assert_eq!(vulkan::write_mask(&[(0, 0)], 0), C::empty());
}

/// Card #2867 (GPU YC5, stop G14): a linear PBE's stride field is the
/// stride less 4 as Mesa writes it and less 16 as Apple's driver of 13.5
/// writes it; both decode to the row, a whole number of 16 bytes. The
/// 1920 pixels of 4 bytes are the measured target's width (a structural
/// number: its row is 7680 bytes).
#[test]
fn a_linear_stride_less_4_or_less_16_decodes_to_its_row() {
    let pbe = |field: u32| {
        let mut bytes = target::encode_pbe(
            values::R8G8B8A8,
            values::UNORM,
            [0, 1, 2, 3],
            1920,
            16,
            0,
            Layout::Linear { stride: 7680 },
        );
        let mut raw = u128::from_le_bytes(bytes[..16].try_into().unwrap());
        raw &= !(((1u128 << 21) - 1) << 104);
        raw |= u128::from(field) << 104;
        bytes[..16].copy_from_slice(&raw.to_le_bytes());
        bytes
    };
    for field in [7680 - 4, 7680 - 16] {
        let t = target::decode_pbe(0, &pbe(field)).unwrap_or_else(|why| panic!("{field}: {why}"));
        assert_eq!(linear_stride(&t), 7680, "{field}");
    }
    // Rounding this unknown form up would also give 7680.
    let why = target::decode_pbe(0, &pbe(7680 - 8)).unwrap_err();
    assert!(
        why.contains("render target 0: a linear stride field of 7672"),
        "{why}"
    );
    // A row wider than the field gives is still refused by name.
    let why = target::decode_pbe(0, &pbe(7680 - 32)).unwrap_err();
    assert!(why.contains("a stride of 7664 bytes"), "{why}");
}

/// Card #2867 (GPU YC5, stop G13): Apple's driver of 13.5 binds its whole
/// table of descriptors with one `Texture` word, more than there are
/// render targets, and its end-of-tile program stores into one of them.
/// The render targets are the descriptors the program stores into: the
/// others are not read (here, zeros, which no PBE decodes from). A word
/// past the render targets whose program cannot be read is refused as
/// before.
#[test]
fn the_render_targets_are_the_descriptors_the_end_of_tile_program_stores_into() {
    use super::fuzzing::{self, SHADER_PAGE, Scene, UVA, VM_SLOT};
    use super::queue::{Fragment, Job, pipe};
    use super::uat::UserVm;
    use vm_memory::{Bytes, GuestAddress};
    const WORDS: u64 = 0x100;
    const CODE: u64 = 0x800;
    const TABLE: u64 = 0x1000;
    // The store of render target 0 by Mesa's compiler (the corpus of GD5).
    const STORE: [u8; 18] = fuzzing::STORE_CODE;
    let words = |count: u32, code: u64| {
        let mut w = target::encode_texture_word(0, count, SHADER_PAGE + TABLE).to_vec();
        w.extend_from_slice(&[target::usc::SHADER, 0]);
        w.extend_from_slice(&((SHADER_PAGE - UVA + code) as u32).to_le_bytes());
        w.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
        w.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
        w
    };
    let scene = Scene::new();
    let write = |at: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(SHADER_PAGE + at)))
            .unwrap();
    };
    write(CODE, &STORE);
    // 22 descriptors, of which only the first is a PBE.
    write(TABLE, &[0u8; 22 * target::PBE_SIZE as usize]);
    write(
        TABLE,
        &target::encode_pbe(
            values::R8G8B8A8,
            values::UNORM,
            [0, 1, 2, 3],
            64,
            64,
            SHADER_PAGE,
            Layout::GpuTiled,
        ),
    );
    write(WORDS, &words(22, CODE));
    let job = Job {
        pipe: pipe::FRAGMENT,
        command: 0,
        vm_slot: VM_SLOT,
        stream: 0,
        usc_base: 0,
        attachments: vec![],
        fragment: Some(Fragment {
            width: 64,
            height: 64,
            usc_base: UVA,
            eot_usc: (SHADER_PAGE - UVA + WORDS) as u32 | 4,
            ..Fragment::default()
        }),
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let targets = vulkan::targets(&job, &mut users).unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(
        (targets[0].index, targets[0].format),
        (0, Format::Rgba8Unorm)
    );
    // The same word with a program that is no program: refused by name.
    write(CODE, &[0xff; 18]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let why = vulkan::targets(&job, &mut users).unwrap_err();
    assert!(
        why.contains("a Texture word of render targets 0 to 22"),
        "{why}"
    );
}

/// G2052 (card #3484), mark TR: the program stores render target 0, whose
/// descriptor is zeros. The job has no target, and the tile says which slot
/// is dropped. With one bit set the descriptor is refused as before.
#[test]
fn a_target_whose_descriptor_is_zeros_is_not_stored() {
    use super::background;
    use super::fuzzing::{self, SHADER_PAGE, Scene, UVA, VM_SLOT};
    use super::queue::{Fragment, Job, pipe};
    use super::uat::UserVm;
    use vm_memory::{Bytes, GuestAddress};
    let scene = Scene::new();
    let write = |at: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(SHADER_PAGE + at)))
            .unwrap();
    };
    write(0x800, &fuzzing::STORE_CODE);
    write(0x1000, &[0u8; target::PBE_SIZE as usize]);
    let mut words = target::encode_texture_word(0, 1, SHADER_PAGE + 0x1000).to_vec();
    words.extend_from_slice(&[target::usc::SHADER, 0]);
    words.extend_from_slice(&((SHADER_PAGE - UVA + 0x800) as u32).to_le_bytes());
    words.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
    words.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
    write(0x100, &words);
    let fragment = Fragment {
        width: 64,
        height: 64,
        usc_base: UVA,
        eot_usc: (SHADER_PAGE - UVA + 0x100) as u32 | 4,
        ..Fragment::default()
    };
    let job = Job {
        pipe: pipe::FRAGMENT,
        command: 0,
        vm_slot: VM_SLOT,
        stream: 0,
        usc_base: 0,
        attachments: vec![],
        fragment: Some(fragment),
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let mut targets = vulkan::targets(&job, &mut users).unwrap();
    assert!(targets.is_empty());
    let tile = background::tilebuffer(&mut users, VM_SLOT, &fragment, &mut targets).unwrap();
    assert_eq!((tile.offsets.len(), &tile.dropped[..]), (0, &[0][..]));
    let cache = &mut super::shader_cache::ShaderCache::default();
    background::end_of_tile(&mut users, VM_SLOT, &fragment, &targets, &tile, cache).unwrap();
    // One pixel at an address that is not 0.
    write(0x1000 + 8, &[1]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let why = vulkan::targets(&job, &mut users).unwrap_err();
    assert!(why.contains("dimension 0"), "{why}");
}

/// A PBE of our own of a target of two planes (stop G162, card #2973), in
/// the form of the window server's of 13.5: compressed, in the interchange
/// layout, with the tiles of a row less 1 where the layers are and behind
/// the second plane's address.
pub(super) fn planes_pbe(
    width: u32,
    height: u32,
    colour: u64,
    alpha: u64,
) -> [u8; target::PBE_SIZE as usize] {
    let layout = Layout::GpuTiled;
    let mut raw = target::encode_pbe(
        values::PLANES_XR10A8,
        values::XR,
        [2, 1, 0, 3],
        width,
        height,
        colour,
        layout,
    );
    let across = u64::from(width.div_ceil(16) - 1);
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(4, 2, 3);
    set(59, 1, 1);
    set(108, 14, across);
    set(127, 1, 1);
    set(128, 36, alpha >> 4);
    set(164, 16, across);
    raw
}

/// G162 (card #2973), mark TR: a target of an extended range colour plane
/// and an alpha plane is two images of rows as wide as the tiles, each
/// inside its plane's texels, and every other form is refused by name.
#[test]
fn a_target_of_two_planes_names_its_second_in_the_extended_word() {
    let (colour, alpha) = (0x15_0000_0000, 0x15_0039_4000);
    // 1280 by 720: 80 by 45 tiles of 1024 bytes, then the metadata.
    let raw = planes_pbe(1280, 720, colour, alpha);
    let t = target::decode_pbe(0, &raw).unwrap();
    assert_eq!(t.format, Format::Bgr10A8Planes);
    assert_eq!((t.width, t.height), (1280, 720));
    assert_eq!((t.view.meta, t.view.alpha_plane), (None, Some(alpha)));
    assert_eq!(t.packed_size(), 1280 * 720 * 8);
    let planes = t.planes();
    let of = |p: &Target| (p.address, p.span());
    assert_eq!(
        planes.iter().map(of).collect::<Vec<_>>(),
        [(colour, 80 * 45 * 1024), (alpha, 80 * 45 * 256)]
    );
    // A width that is no multiple of a tile has the row of its tiles.
    let t = target::decode_pbe(0, &planes_pbe(100, 20, colour, alpha)).unwrap();
    let strides: Vec<u32> = t.planes().iter().map(linear_stride).collect();
    assert_eq!(strides, [112 * 4, 112]);
    // Any other target is its own one image.
    let one = gpu(Format::Rgba8Unorm, 64, 64, View::PLAIN);
    assert_eq!(one.planes(), [one]);

    for (start, size, v, why) in [
        (0, 4, 3, "that is not a plain 2D image"),
        (4, 2, 2, "in the interchange layout"),
        (59, 1, 0, "in the interchange layout"),
        (104, 4, 1, "with more than one level"),
        (108, 14, 5, "with 6 and 80 tiles in a row"),
        (164, 16, 5, "with 80 and 6 tiles in a row"),
        (185, 1, 1, "with bits set past its second plane"),
        (13, 3, 0, "not a renderable format"),
    ] {
        let mut odd = raw;
        super::cmdbuf::set_bits(&mut odd, start, size, v);
        let got = target::decode_pbe(0, &odd).unwrap_err();
        assert!(got.contains(why), "{why}: {got}");
    }
}

/// The PBE of [`planes_pbe`] in the linear form of 27.3.1 (G2053, card
/// #3484), with the strides `strides`.
pub(super) fn linear_planes_pbe(
    (width, height): (u32, u32),
    [colour, alpha]: [u64; 2],
    strides: [u32; 2],
) -> [u8; target::PBE_SIZE as usize] {
    let mut raw = planes_pbe(width, height, colour, alpha);
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    set(4, 2, 0);
    set(59, 1, 0);
    set(104, 21, u64::from(strides[0]) - 16);
    set(164, 16, u64::from(strides[1]) / 16 - 1);
    raw
}

/// The PBE of two planes of one size (G2057, card #3484) at `at`, linear with
/// `rows` of bytes or in the interchange layout, with the conversion `ycbcr`.
pub(super) fn full_planes_pbe(
    (width, height): (u32, u32),
    at: [u64; 2],
    rows: [u32; 2],
    linear: bool,
    ycbcr: u64,
) -> [u8; target::PBE_SIZE as usize] {
    let layout = Layout::Linear { stride: rows[0] };
    let channels = values::PLANES_444;
    let order = [0, 1, 2, 3];
    let mut raw = target::encode_pbe(channels, values::UNORM, order, width, height, at[0], layout);
    let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
    if !linear {
        set(4, 2, 3);
        set(59, 1, 1);
        set(104, 21, 0);
        set(108, 14, u64::from(rows[0]) / 32 - 1);
    }
    let unit = if linear { 16 } else { 32 };
    set(127, 1, 1);
    set(128, 36, at[1] >> 4);
    set(164, 16, u64::from(rows[1]) / unit - 1);
    set(180, 4, ycbcr);
    set(185, 1, 1);
    raw
}

/// G2057 (card #3484), mark TR: the target of two planes of one size in both
/// layouts, and a view of each plane, which has the rows of the surface. A form
/// that the guest was not seen to send is refused.
#[test]
fn a_target_of_two_planes_of_one_size_names_its_rows_and_its_conversion() {
    use super::texture::YCbCr;
    let at = [0x15_0000_0000, 0x15_0010_0000];
    let size = (100, 20);
    let of = |p: &Target| (p.format, p.address, linear_stride(p));
    for (linear, rows, value, ycbcr) in [
        (true, [112, 208], 0, YCbCr::Planes),
        (false, [160, 288], 1, YCbCr::Full),
    ] {
        let raw = full_planes_pbe(size, at, rows, linear, value);
        let t = target::decode_pbe(0, &raw).unwrap();
        assert_eq!((t.format, t.view.ycbcr), (Format::Planes444, ycbcr));
        assert_eq!((t.format.tile_bytes(), t.packed_size()), (4, 100 * 20 * 4));
        let planes: Vec<_> = t.planes().iter().map(of).collect();
        assert_eq!(
            planes,
            [
                (Format::R8Unorm, at[0], rows[0]),
                (Format::R8G8Unorm, at[1], rows[1])
            ]
        );
        for (start, size, v, why) in [
            (58, 1, 1, "not a plain 2D image"),
            (100, 4, 1, "not a plain 2D image"),
            (59, 1, u64::from(linear), "neither linear nor compressed"),
            (180, 4, 3, "with the conversion 3"),
            (184, 1, 1, "with bits set past their conversion"),
            (164, 16, 2, "whose rows do not hold their pixels"),
            (13, 3, 1, "not a renderable format"),
        ] {
            let mut odd = raw;
            super::cmdbuf::set_bits(&mut odd, start, size, v);
            let e = target::decode_pbe(0, &odd).unwrap_err();
            assert!(e.contains(why), "{linear}, {why}: {e}");
        }
    }
    // A view of each plane, 90 pixels wide, with the field of the surface.
    for (channels, row, format) in [(0x01, 160, Format::R8Unorm), (0x0a, 288, Format::R8G8Unorm)] {
        let mut raw = full_planes_pbe((90, 20), at, [row, 288], false, 0);
        let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
        set(6, 7, channels);
        set(164, 28, 0);
        let t = target::decode_pbe(0, &raw).unwrap();
        assert_eq!(of(&t), (format, at[0], row));
        assert_eq!(t.view, View::PLAIN);
    }
    let mut raw = full_planes_pbe((90, 20), at, [96, 288], true, 0);
    super::cmdbuf::set_bits(&mut raw, 6, 7, 1);
    let e = target::decode_pbe(0, &raw).unwrap_err();
    assert!(e.contains("one plane of two"), "{e}");
}

/// G2057: the planes hold the luma and the chroma of BT.601, whose whole range
/// comes back within one step, or the bytes of the colour as they are.
#[test]
fn the_planes_of_one_size_hold_the_luma_and_the_chroma_of_the_colour() {
    let layout = Layout::GpuTiled;
    let mut target = Target::plain(0, Format::Planes444, layout, 4, 1, 0);
    let colours = [[0, 0, 0], [255, 255, 255], [255, 0, 0], [30, 120, 200]];
    let packed: Vec<u8> = colours.iter().flat_map(|&[r, g, b]| [r, g, b, 7]).collect();
    let mut back = vec![0; packed.len()];
    let (first, second) = target.split(&packed);
    assert_eq!(
        (first, second[4..].to_vec()),
        (vec![0, 255, 255, 30], vec![0, 0, 120, 200])
    );
    target.view.ycbcr = super::texture::YCbCr::Full;
    let (first, second) = target.split(&packed);
    assert_eq!(first, [0, 255, 76, 102]);
    assert_eq!(second, [128, 128, 128, 128, 85, 255, 183, 76]);
    target.join(&first, &second, &mut back);
    for (got, want) in back.as_chunks::<4>().0.iter().zip(colours) {
        assert_eq!(got[3], 255);
        for (got, want) in got.iter().zip(want) {
            assert!(got.abs_diff(want) <= 1, "{got} of {want}");
        }
    }
}

/// G2053 (card #3484), mark TR: the two planes of G162 in the linear layout,
/// each with the stride that the descriptor names, and no form of it that the
/// guest was not seen to send.
#[test]
fn a_linear_target_of_two_planes_names_both_strides() {
    let at = [0x15_0000_0000, 0x15_0010_0000];
    let raw = linear_planes_pbe((100, 20), at, [448, 128]);
    let t = target::decode_pbe(0, &raw).unwrap();
    assert_eq!(t.format, Format::Bgr10A8Planes);
    let planes = t.planes();
    let of = |p: &Target| (p.address, linear_stride(p));
    assert_eq!(
        planes.iter().map(of).collect::<Vec<_>>(),
        [(at[0], 448), (at[1], 128)]
    );
    // The span has every row, and none behind the last.
    assert!(planes[1].span() <= 128 * 20);
    for (start, size, v, why) in [
        (0, 4, 3, "that is not a plain 2D image"),
        (59, 1, 1, "that is linear with other flags"),
        (125, 1, 1, "that is linear with other flags"),
        (127, 1, 0, "that is linear with other flags"),
        (100, 4, 1, "with more than one level"),
        (185, 1, 1, "with bits set past its second plane"),
        (
            104,
            21,
            384 - 16,
            "with strides of 384 and 128 bytes for 100",
        ),
        (164, 16, 5, "with strides of 448 and 96 bytes for 100"),
    ] {
        let mut odd = raw;
        super::cmdbuf::set_bits(&mut odd, start, size, v);
        let got = target::decode_pbe(0, &odd).unwrap_err();
        assert!(got.contains(why), "{why}: {got}");
    }
}

/// Stop G281 (card #2997): a target of the wide extended range format is
/// one image of 64-bit texels, blue in the low bits. On the host it has
/// red, green, blue and alpha as half floats. With red in the low bits, or
/// as sRGB, it is refused by name.
#[test]
fn a_target_of_the_wide_extended_range_format_has_half_floats_on_the_host() {
    let pbe = |swizzle| {
        let layout = Layout::GpuTiled;
        let (channels, address) = (values::R16G16B16A16, 0x15_0000_0000);
        target::encode_pbe(channels, values::XR, swizzle, 64, 32, address, layout)
    };
    let t = target::decode_pbe(0, &pbe([2, 1, 0, 3])).unwrap();
    assert_eq!(t.format, Format::Bgra10XrWide);
    assert_eq!((t.packed_size(), t.format.tile_bytes()), (64 * 32 * 8, 8));
    assert_eq!(t.planes(), [t]);
    let got = target::decode_pbe(0, &pbe([0, 1, 2, 3])).unwrap_err();
    assert!(got.contains("in the order R, G, B"), "{got}");
    assert!(Format::renderable(values::R16G16B16A16, values::XR, true, true).is_err());

    // Blue 0, green a half, red 1 and alpha 1, by the documented numbers.
    let guest: Vec<u8> = [384u16, 639, 894, 894]
        .iter()
        .flat_map(|n| (n << 6).to_le_bytes())
        .collect();
    let mut texel = guest.clone();
    t.format.to_host(&mut texel);
    assert_eq!(
        super::xr::floats(texel[..].try_into().unwrap()),
        [1.0, 0.5, 0.0, 1.0]
    );
    t.format.to_guest(&mut texel);
    assert_eq!(texel, guest);
}

/// Stop G461 (card #3036): a target of the 32-bit extended range format has
/// four bytes a pixel in guest memory and four half floats on the host. The
/// numbers are the documented ones, the ones in the padding what a real M1
/// writes there for our scene `solid_bgr10xr`.
#[test]
fn a_target_of_the_32_bit_extended_range_format_has_half_floats_on_the_host() {
    let pbe = |swizzle| {
        let layout = Layout::Linear { stride: 256 };
        let (channels, address) = (values::R10G10B10A2, 0x15_0000_0000);
        target::encode_pbe(channels, values::XR, swizzle, 64, 32, address, layout)
    };
    let t = target::decode_pbe(0, &pbe([2, 1, 0, 3])).unwrap();
    assert_eq!(t.format, Format::Bgr10Xr);
    assert_eq!((t.span(), t.packed_size()), (64 * 32 * 4, 64 * 32 * 8));
    // G2557 (card #3638): the three halves of the colour.
    assert_eq!((t.format.tile_bytes(), t.planes()), (6, vec![t]));
    let got = target::decode_pbe(0, &pbe([0, 1, 2, 3])).unwrap_err();
    assert!(got.contains("in the order R, G, B"), "{got}");

    // Blue 0, green a half and red 1, and the alpha 1 whatever the padding.
    for padding in [0, 3u32] {
        let word = 384 | 639 << 10 | 894 << 20;
        let mut texel = (word | padding << 30).to_le_bytes().to_vec();
        t.format.to_host(&mut texel);
        assert_eq!(
            super::xr::floats(texel[..].try_into().unwrap()),
            [1.0, 0.5, 0.0, 1.0]
        );
        t.format.to_guest(&mut texel);
        assert_eq!(texel, (word | 3 << 30).to_le_bytes());
    }
}

/// G162: the packed form of a target of two planes, four half floats a
/// pixel, comes from the two planes and goes back into them.
#[test]
fn the_packed_form_of_two_planes_comes_from_both_and_goes_back() {
    let colour: Vec<u8> = (0..64u32)
        .flat_map(|n| (n << 20 | (n + 384) << 10 | 894).to_le_bytes())
        .collect();
    let alpha: Vec<u8> = (0..64).map(|n| n * 4).collect();
    let mut packed = vec![0; 64 * 8];
    let layout = Layout::GpuTiled;
    let target = Target::plain(0, Format::Bgr10A8Planes, layout, 64, 1, 0);
    target.join(&colour, &alpha, &mut packed);
    // Pixel 0: red below 0, green 0, blue 1, alpha 0.
    let half = |n: usize| u16::from_le_bytes([packed[2 * n], packed[2 * n + 1]]);
    assert_eq!([half(1), half(2), half(3)], [0, 0x3c00, 0]);
    assert!(half(0) & 0x8000 != 0);
    assert_eq!(target.split(&packed), (colour, alpha));
}

/// What a pass reads and writes of a target ends with its last pixel at sizes
/// that are no multiple of a tile, and with the 8 copies of a solid tile's
/// colour where it is compressed; and it is inside the layout (card #3010, a
/// leftover of #2973).
#[test]
fn a_target_reaches_its_last_pixel_and_no_further() {
    let sizes = [
        (1280, 720),
        (1920, 1080),
        (1024, 768),
        (36, 21),
        (141, 89),
        (16, 16),
    ];
    for (width, height) in sizes {
        for format in [Format::R8Unorm, Format::Bgra8Unorm, Format::Rgba16Float] {
            for (layers, levels, level) in [(1, 1, 0), (3, 1, 0), (1, 2, 1), (3, 4, 0)] {
                let plain = Target {
                    view: View {
                        layers,
                        levels,
                        level,
                        base: (level != 0).then_some((width, height)),
                        ..View::PLAIN
                    },
                    ..Target::plain(
                        0,
                        format,
                        Layout::GpuTiled,
                        (width >> level).max(1),
                        (height >> level).max(1),
                        0x1000,
                    )
                };
                let name = format!("{plain:?}");
                let tree = plain.tree().unwrap();
                let bytes = format.bytes();
                let last = (0..plain.height)
                    .flat_map(|y| (0..plain.width).map(move |x| (x, y)))
                    .map(|(x, y)| tree.offset(level, layers - 1, x, y) as usize + bytes)
                    .max()
                    .unwrap();
                assert_eq!(plain.reach(false), last, "{name}");
                assert!(last <= plain.span(), "{name}");
                let solid = Target {
                    view: View {
                        meta: Some(0x8000),
                        ..plain.view
                    },
                    ..plain
                };
                // The level's last tile of 16 by 16.
                let (x, y) = ((plain.width - 1) & !15, (plain.height - 1) & !15);
                let copies = tree.offset(level, layers - 1, x, y) as usize + 8 * bytes;
                let compressed = plain.width.min(plain.height) >= 16;
                let want = if compressed { last.max(copies) } else { last };
                assert_eq!(solid.reach(false), want, "{name}");
                assert_eq!(plain.reach(true), want, "{name}");
                assert!(want <= solid.span(), "{name}");
            }
        }
    }
}

/// G1976 (card #3444), mark TR: four empty words in the room of a `Uniform`
/// word change nothing of a list. One with a value is refused by name.
#[test]
fn empty_words_of_a_usc_list_give_nothing() {
    use super::target::{usc, usc_list};
    let uniform = 0x15_0000_0000u64 << 24 | 4 << 20 | u64::from(usc::UNIFORM);
    let shader = [usc::SHADER, 0, 0x40, 0, 0, 0];
    let list = |between: &[u8]| {
        let end = [usc::NO_PRESHADER, 0];
        usc_list(&[&uniform.to_le_bytes()[..], between, &shader, &end].concat())
    };
    let plain = list(&[]).unwrap();
    assert_eq!((plain.uniforms.len(), plain.shader), (1, Some(0x40)));
    assert_eq!(list(&[usc::EMPTY, 0].repeat(4)).unwrap(), plain);
    let why = list(&[usc::EMPTY, 1]).unwrap_err();
    assert!(why.contains("0x0108 at +0x8"), "{why}");
}

/// A `Constant` word: `value` in the two uniform halves from `start` on.
pub(super) fn constant(start: u32, value: u32) -> Vec<u8> {
    let head = u64::from(start) << 8 | 0x20 << 16 | u64::from(target::usc::CONSTANT);
    (u64::from(value) << 24 | head).to_le_bytes().to_vec()
}

/// G2559 (card #3640), mark TR: the loader in front of the words of a kernel of
/// 13.5 that takes its textures from an argument buffer, with two of the eight
/// that the scene `bag_kernel` of #3630 has. The addresses are our own.
#[test]
fn the_loader_of_a_usc_list_takes_its_textures_from_an_argument_buffer() {
    use super::target::{TextureWord, usc, usc_list};
    const DESCRIPTORS: u64 = 0x15_0040_0000;
    const ARGUMENTS: u64 = 0x15_0000_4900;
    // `ldimm r0` and `ldimm r1`, 32 bits each.
    let ldimm = |register: u8, value: u32| {
        let mut code = vec![0x62, 0x81 | register << 2];
        code.extend(value.to_le_bytes());
        code.extend([0, 0]);
        code
    };
    // `load r2, dr0, index`, a wait, and the store of the state of `slot`.
    let texture = |index: u8, slot: u8| {
        let mut code = vec![0x05, 0x11, index << 4, 0x43, 0, 0x90, 0x12, 0, 0x38, 1];
        code.extend([0xed, slot, 0x10, 0x10, 0, 0, 0, 0]);
        code
    };
    let end = [usc::SHADER, 0, 0x40, 0, 0, 0, usc::NO_PRESHADER, 0];
    let bytes = [
        constant(0, DESCRIPTORS as u32),
        constant(2, (DESCRIPTORS >> 32) as u32),
        ldimm(0, ARGUMENTS as u32),
        ldimm(1, (ARGUMENTS >> 32) as u32),
        texture(0, 2),
        texture(2, 3),
        target::encode_texture_word(0, 2, 0x15_0010_0000).to_vec(),
        end.to_vec(),
    ]
    .concat();
    let mut list = usc_list(&bytes).unwrap();
    assert_eq!((list.loader.len(), list.shader), (8, Some(0x40)));
    let handles = [(ARGUMENTS, 0x30u32), (ARGUMENTS + 8, 0x60)];
    list.load(|at, bytes| {
        let handle = handles.iter().find(|(va, _)| *va == at);
        let (_, handle) = handle.ok_or_else(|| format!("{at:#x}"))?;
        bytes.copy_from_slice(&handle.to_le_bytes());
        Ok(())
    })
    .unwrap();
    let word = |start, count, buffer| TextureWord {
        start,
        count,
        buffer,
    };
    assert_eq!(
        list.textures,
        [
            word(0, 2, 0x15_0010_0000),
            word(2, 1, DESCRIPTORS + 0x30),
            word(3, 1, DESCRIPTORS + 0x60),
        ]
    );
    // Another instruction.
    let stop = [constant(0, 1), vec![0x88, 0]].concat();
    let why = usc_list(&stop).unwrap_err();
    assert!(why.contains("in the loader of a word list"), "{why}");
}

/// G2577 (card #3731), mark TR: a constant among the usual words is the
/// program's. It is in the uniforms and in the halves. Where a uniform word fills
/// the same half, in front or behind, that one counts, and of two constants the
/// later one, as a real M1 did with our own kernel. The list is our own.
#[test]
fn a_constant_among_the_usual_words_is_in_the_uniforms_below_the_memory() {
    use super::background;
    use super::fuzzing::{Scene, TTBS, UVA, VM_SLOT, user_phys};
    use super::target::{encode_uniform_word, usc, usc_list};
    use super::uat::UserVm;
    use vm_memory::{Bytes, GuestAddress};
    let scene = Scene::new();
    let at = UVA + 2 * super::uat::PAGE;
    let memory: Vec<u8> = (1..=4u16).flat_map(u16::to_le_bytes).collect();
    let place = GuestAddress(user_phys(at));
    scene.memory.write_slice(&memory, place).unwrap();
    let mut users = UserVm::new(scene.memory.clone(), TTBS);
    users.bind(VM_SLOT).unwrap();
    let shader = vec![usc::SHADER, 0, 0x40, 0, 0, 0];
    let uniform = encode_uniform_word(4, 4, at).to_vec();
    let late = constant(6, 0xbbbb_aaaa);
    let mut run = |words: &[&Vec<u8>]| {
        let words: Vec<u8> = words.iter().flat_map(|w| w.iter().copied()).collect();
        let list = usc_list(&[&words[..], &[usc::NO_PRESHADER, 0]].concat()).unwrap();
        assert!(list.loader.is_empty());
        let buffer = background::uniforms(&mut users, VM_SLOT, &list, 16).unwrap();
        let halves = background::uniform_halves(&mut users, VM_SLOT, &list).unwrap();
        let all: Vec<u16> = buffer
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        for (half, value) in all.iter().enumerate() {
            let filled = halves.get(&(half as u16)).copied();
            assert_eq!(filled.unwrap_or(0), *value, "half {half}");
        }
        all[4..8].to_vec()
    };
    let high = constant(7, 0xdddd_cccc);
    assert_eq!(run(&[&uniform, &shader, &late]), [1, 2, 3, 4]);
    assert_eq!(run(&[&shader, &late, &uniform]), [1, 2, 3, 4]);
    assert_eq!(run(&[&shader, &late]), [0, 0, 0xaaaa, 0xbbbb]);
    assert_eq!(run(&[&shader, &late, &high]), [0, 0, 0xaaaa, 0xcccc]);
    assert_eq!(run(&[&shader, &high, &late]), [0, 0, 0xaaaa, 0xbbbb]);
    // At the start of a list with no loader behind it.
    assert_eq!(run(&[&late, &uniform, &shader]), [1, 2, 3, 4]);
    assert_eq!(run(&[&late, &shader]), [0, 0, 0xaaaa, 0xbbbb]);
    // Another count of halves, and a value of more bits.
    for (byte, value) in [(2, 0x10), (7, 1)] {
        let mut other = late.clone();
        other[byte] = value;
        let why = usc_list(&[shader.clone(), other].concat()).unwrap_err();
        assert!(why.contains("of another form"), "{why}");
    }
}
