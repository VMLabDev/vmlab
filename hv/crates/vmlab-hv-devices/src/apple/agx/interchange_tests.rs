//! Layout 3 (`Interchange`) as the GPU-tiled layout of the model's own
//! (card #2892, GPU YC6, stop G22, the operator's Q3 = O1, mark TR): a
//! render target of layout 3 stored and a texture of layout 3 loaded, with
//! the swizzle `[2, 1, 0, 3]` of a BGRA surface, compressed with its
//! metadata in the extended word, the form G22 names (MS7-REPORT.md, YC5).
//! The sizes and addresses are made up, the descriptors packed by our own
//! encoders.

use ash::vk;
use vmlab_hv_agx::translate::{Class, Image};

use super::cmdbuf;
use super::image;
use super::interchange;
use super::miptree::{self, Miptree, Tiling};
use super::sampling;
use super::target::{self, Format, Layout, Target, View};
use super::texture::{self, Dimension, Texture};

/// A pseudo-random byte for `n`.
fn byte(n: usize) -> u8 {
    let x = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((x ^ (x >> 29)) >> 32) as u8
}

/// The PBE's `Layout`, bits 4 and 5.
fn with_layout<const N: usize>(mut bytes: [u8; N], layout: u64) -> [u8; N] {
    cmdbuf::set_bits(&mut bytes, 4, 2, layout);
    bytes
}

/// A BGRA target of 128 by 120, compressed, at addresses of our own: its
/// page tiles end where its tiles of 16 by 16 pixels do.
fn bgra(address: u64, meta: u64) -> Target {
    Target {
        index: 0,
        format: Format::Bgra8Unorm,
        layout: Layout::GpuTiled,
        width: 128,
        height: 120,
        address,
        view: View {
            meta: Some(meta),
            ..View::PLAIN
        },
    }
}

#[test]
fn a_render_target_of_layout_3_is_stored_gpu_tiled_with_its_swizzle_and_marked_uncompressed() {
    let t = bgra(0x31_0000_0000, 0x31_4000_0000);
    let gpu = target::encode_target_pbe(&t);
    let pbe = with_layout(gpu, miptree::INTERCHANGE);
    assert_ne!(pbe, gpu);
    // The descriptor: R8G8B8A8, swizzle 2, 1, 0, 3 (bits 16 to 23),
    // compressed (bit 59) with its extended word (bit 127).
    let raw = u128::from_le_bytes(pbe[..16].try_into().unwrap());
    let swizzle = [16, 18, 20, 22].map(|at| (raw >> at) & 3);
    assert_eq!(swizzle, [2, 1, 0, 3]);
    assert_eq!((raw >> 59) & 1, 1);
    assert_eq!(raw >> 127, 1);
    let decoded = target::decode_pbe(0, &pbe).unwrap();
    assert_eq!(decoded, t, "layout 3 decodes as layout 2 does");
    assert_eq!(decoded, target::decode_pbe(0, &gpu).unwrap());

    // The store: the host's B8G8R8A8 pixels land at the GPU-tiled offsets,
    // blue first, as the swizzle puts blue in memory channel 0.
    let packed: Vec<u8> = (0..t.packed_size()).map(byte).collect();
    let mut guest = vec![0u8; t.span()];
    t.store(&packed, &mut guest);
    let tree = t.tree().unwrap();
    assert_eq!(tree.shape.tiling, Tiling::Gpu);
    for (x, y) in [
        (0, 0),
        (1, 0),
        (0, 1),
        (63, 63),
        (64, 0),
        (127, 119),
        (40, 66),
    ] {
        let at = tree.offset(0, 0, x, y) as usize;
        let host = ((y * 128 + x) * 4) as usize;
        assert_eq!(guest[at..at + 4], packed[host..host + 4], "({x}, {y})");
    }
    // Its metadata: every tile marked uncompressed, and the load takes
    // the tiles as they are.
    let mut meta = vec![0u8; t.meta_bytes()];
    t.mark_meta(&mut meta);
    let plain = miptree::uncompressed_tile_word(4).unwrap();
    assert!(
        meta.as_chunks::<8>()
            .0
            .iter()
            .filter(|w| u64::from_le_bytes(**w) != 0)
            .all(|w| u64::from_le_bytes(*w) == plain)
    );
    let mut back = vec![0u8; t.packed_size()];
    t.load(&guest, &mut back);
    assert_eq!(
        t.load_meta(&guest, &meta, &mut back),
        Ok(Default::default())
    );
    assert!(back == packed, "the load is the store");
}

#[test]
fn a_texture_of_layout_3_loads_the_gpu_tiled_layout_with_its_swizzle() {
    let t = bgra(0x32_0000_0000, 0x32_4000_0000);
    let packed: Vec<u8> = (0..t.packed_size()).map(byte).collect();
    let mut guest = vec![0u8; t.span()];
    t.store(&packed, &mut guest);

    let mut shape = t.tree().unwrap().shape;
    shape.compressed = true;
    let ours = Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [2, 1, 0, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: t.address,
        acceleration: t.view.meta,
        sparse: false,
        shape,
    };
    let bytes = texture::encode_texture(&ours);
    let mut three = bytes.clone();
    cmdbuf::set_bits(&mut three, 4, 2, miptree::INTERCHANGE);
    assert_ne!(three, bytes);
    let decoded = texture::decode_texture(&three).unwrap();
    assert_eq!(decoded, ours, "layout 3 decodes as layout 2 does");

    // The load: the host form of the GPU-tiled level is the target's
    // packed pixels.
    let tree = decoded.miptree().unwrap();
    assert!(tree.to_host(&guest) == packed);
    // The swizzle: the host view reads blue, green, red and alpha.
    let image = Image {
        slot: 0,
        binding: 1,
        class: Class::Float,
        ms: false,
        dim: 1,
        arrayed: false,
        depth: false,
    };
    let plain = texture::Texture {
        acceleration: None,
        shape: miptree::Shape {
            compressed: false,
            ..decoded.shape
        },
        ..decoded
    };
    let h = sampling::host_image(&plain, &tree, &image).unwrap();
    assert_eq!(
        h.components,
        [
            vk::ComponentSwizzle::B,
            vk::ComponentSwizzle::G,
            vk::ComponentSwizzle::R,
            vk::ComponentSwizzle::A,
        ]
    );
}

#[test]
fn a_linear_reader_of_a_layout_3_surface_is_counted() {
    let t = bgra(0x33_0000_0000, 0x33_4000_0000);
    let _ = target::decode_pbe(
        0,
        &with_layout(target::encode_target_pbe(&t), miptree::INTERCHANGE),
    )
    .unwrap();
    let inside = t.address + 0x1000;
    assert!(interchange::reader(inside, 0, "a test's texture"));
    assert!(interchange::reader(inside, 1, "a test's texture"));
    assert!(!interchange::reader(inside, 2, "a test's texture"));
    assert!(!interchange::reader(
        t.address + t.span() as u64,
        0,
        "a test's texture"
    ));
    let counts = interchange::counts();
    assert!(counts.surfaces >= 1 && counts.readers >= 2, "{counts:?}");
}

/// At 1920 by 1080 of 4 bytes, G22's size, the GPU-tiled layout spans
/// 30 by 17 pages of 64 by 64 pixels: the bytes of the 120 by 68 tiles of
/// 16 by 16 pixels that Asahi Linux's `apple_get_ix_layout`
/// (`drivers/gpu/drm/apple/plane.c`, the interchange layout it gives the
/// display) puts before the metadata, so the model's layout of the window
/// server's surface writes no byte past the surface's texels, and its
/// metadata is as long as that function's.
#[test]
fn the_gpu_tiled_layout_of_a_1080p_surface_spans_the_interchange_texels() {
    let t = Target {
        width: 1920,
        height: 1080,
        ..bgra(0x34_0000_0000, 0x34_4000_0000)
    };
    assert_eq!(t.span(), 30 * 17 * 0x4000);
    assert_eq!(t.span(), 120 * 68 * 16 * 16 * 4);
    // Its metadata: 2048 by 2048 (the sides rounded up to powers of two)
    // in tiles of 16 by 16, 8 bytes a tile, `meta_size` of the same
    // function.
    assert_eq!(t.meta_bytes(), 128 * 128 * 8);
}

/// Stop G240 (card #2989): a surface of layout 3 ends after its tiles of 16
/// by 16 pixels, where its metadata or its next plane can follow. At 720
/// rows the page tiles of the GPU-tiled layout end at row 768. The render
/// target, the texture and the written image of such a surface, compressed
/// or not, lie inside its texels at every size, agree on where each pixel
/// is, and change no byte behind them. Layout 2 stays as it was.
#[test]
fn a_surface_of_layout_3_stays_inside_its_texels_at_every_size() {
    let (address, meta) = (0x35_0000_0000u64, 0x35_4000_0000u64);
    let sizes = [
        (1280, 720, true),
        (2056, 1216, true),
        (141, 89, true),
        (36, 21, true),
        (1024, 768, false),
        (1920, 1080, false),
    ];
    for format in [Format::R8Unorm, Format::Bgra8Unorm, Format::Rgba16Float] {
        for (width, height, rows) in sizes {
            for compressed in [true, false] {
                let name = format!("{format:?} {width}x{height} compressed {compressed}");
                let ours = Target {
                    format,
                    width,
                    height,
                    view: View {
                        meta: compressed.then_some(meta),
                        ..View::PLAIN
                    },
                    ..bgra(address, meta)
                };
                let gpu = target::encode_target_pbe(&ours);
                assert_eq!(target::decode_pbe(0, &gpu).unwrap(), ours, "{name}");
                let three = with_layout(gpu, miptree::INTERCHANGE);
                let t = target::decode_pbe(0, &three).unwrap();
                let bytes = format.bytes();
                let texels = (width.next_multiple_of(16) * height.next_multiple_of(16)) as usize;
                assert!(t.span() <= texels * bytes, "{name}: {} bytes", t.span());
                if format == Format::Bgra8Unorm {
                    assert_eq!(ours.span() > texels * bytes, rows, "{name}");
                    assert_eq!(t != ours, rows, "{name}");
                }
                // The store, with a guard where the metadata can begin.
                let packed: Vec<u8> = (0..t.packed_size()).map(byte).collect();
                let mut guest = vec![0xa5u8; texels * bytes + 0x4000];
                t.store(&packed, &mut guest);
                assert!(guest[texels * bytes..].iter().all(|b| *b == 0xa5), "{name}");
                // The texture and the written image of the same surface.
                let mut shape = ours.tree().unwrap().shape;
                shape.compressed = compressed;
                let texture = texture::encode_texture(&Texture {
                    dimension: Dimension::D2,
                    channels: format.channels.into(),
                    kind: format.kind.into(),
                    swizzle: [0, 1, 2, 3],
                    srgb: false,
                    first_level: 0,
                    last_level: 0,
                    address,
                    acceleration: ours.view.meta,
                    sparse: false,
                    shape,
                });
                let mut texture = texture;
                cmdbuf::set_bits(&mut texture, 4, 2, miptree::INTERCHANGE);
                let texture = texture::decode_texture(&texture).unwrap();
                assert_eq!(texture.acceleration, t.view.meta, "{name}");
                let tree = texture.miptree().unwrap();
                assert!(tree.to_host(&guest) == packed, "{name}: the texture");
                let (image, its_meta) = image::decode_written(&three).unwrap();
                assert_eq!(its_meta.map(|c| c.meta), t.view.meta, "{name}");
                let tree = Miptree::new(image.shape).unwrap();
                assert!(tree.to_host(&guest) == packed, "{name}: the image");
            }
        }
    }
}

/// Card #2998, note N1 of the review of #2989: the descriptors that can name
/// one surface of several layers agree on where its pixels are: a 2D render
/// target, whose count of layers is not read, a render target and a texture
/// of all the layers, and a texture of the first. Each layer is stored and
/// read back, no two of them share a byte, and the last ends inside the span
/// of the GPU-tiled layout. At a size that fits the page tiles all stay
/// GPU-tiled.
#[test]
fn the_views_of_an_array_of_layout_3_agree() {
    const LAYERS: u32 = 3;
    let address = 0x36_0000_0000u64;
    let three = |t: &Target, dimension: u64| {
        let mut pbe = with_layout(target::encode_target_pbe(t), miptree::INTERCHANGE);
        cmdbuf::set_bits(&mut pbe, 0, 4, dimension);
        target::decode_pbe(0, &pbe).unwrap()
    };
    let sizes = [
        (1280, 720, true),
        (141, 89, true),
        (1024, 768, false),
        (1920, 1080, false),
    ];
    for (width, height, rows) in sizes {
        let name = format!("{width}x{height}");
        let array = Target {
            width,
            height,
            view: View {
                layers: LAYERS,
                ..View::PLAIN
            },
            ..bgra(address, 0)
        };
        // 2 is a 2D image, 3 an array of them (the genxml's `Dimension`).
        let flat = three(&array, 2);
        let layered = three(&array, 3);
        assert_eq!((flat.view.layers, layered.view.layers), (1, LAYERS));
        assert_eq!(flat.layout, layered.layout, "{name}");
        assert_eq!(flat.layout != Layout::GpuTiled, rows, "{name}");
        assert_eq!(layered == array, !rows, "{name}");
        assert!(layered.span() <= array.span(), "{name}");

        let packed: Vec<u8> = (0..layered.packed_size()).map(byte).collect();
        let first = &packed[..flat.packed_size()];
        let mut guest = vec![0u8; layered.span()];
        layered.store(&packed, &mut guest);
        let mut back = vec![0u8; packed.len()];
        layered.load(&guest, &mut back);
        assert!(back == packed, "{name}: two layers share a byte");
        let mut alone = vec![0u8; flat.span()];
        flat.store(first, &mut alone);
        let mut back = vec![0u8; first.len()];
        flat.load(&guest, &mut back);
        assert!(back == first, "{name}: the 2D target");

        for (dimension, layers, from, host) in [
            (Dimension::D2Array, LAYERS, &guest, &packed[..]),
            (Dimension::D2, 1, &alone, first),
        ] {
            let shape = miptree::Shape {
                layers,
                ..array.tree().unwrap().shape
            };
            let mut texture = texture::encode_texture(&Texture {
                dimension,
                channels: 0x28,
                kind: 0,
                swizzle: [2, 1, 0, 3],
                srgb: false,
                first_level: 0,
                last_level: 0,
                address,
                acceleration: None,
                sparse: false,
                shape,
            });
            cmdbuf::set_bits(&mut texture, 4, 2, miptree::INTERCHANGE);
            let tree = texture::decode_texture(&texture).unwrap().miptree();
            let tree = tree.unwrap();
            assert!(tree.to_host(from) == host, "{name}: {dimension:?}");
            assert!(tree.to_host(&guest) == host, "{name}: {dimension:?}");
        }
    }
}

/// Card #2998, notes N1 and N2 of the review of #2989: a descriptor of
/// layout 2 in a surface of layout 3 is counted where the model keeps the
/// surface as rows, and one of layout 3 that has a known surface in the
/// other form is counted too. A surface of other sides at the same address
/// is a new one.
#[test]
fn a_view_that_reads_a_surface_in_another_form_is_counted() {
    let kept = |address, sides, rows| interchange::Surface {
        address,
        bytes: 0x1_0000,
        sides,
        rows,
    };
    let what = "a test's texture";
    let (tiled, rows) = (0x37_0000_0000u64, 0x37_1000_0000u64);
    let before = interchange::counts();
    assert!(!interchange::surface(kept(tiled, (64, 64), false), what));
    assert!(!interchange::surface(kept(rows, (40, 40), true), what));
    assert!(!interchange::reader(tiled + 0x100, 2, what));
    assert!(interchange::reader(rows + 0x100, 2, what));
    assert!(interchange::reader(rows + 0x100, 0, what));
    assert!(!interchange::reader(rows + 0x1_0000, 2, what));
    // The same surface again, then in the other form, which it has from now.
    assert!(!interchange::surface(kept(rows, (40, 40), true), what));
    assert!(interchange::surface(kept(rows, (40, 40), false), what));
    assert!(!interchange::reader(rows + 0x100, 2, what));
    // Other sides: the memory was given to another surface.
    assert!(!interchange::surface(kept(rows, (50, 40), true), what));
    assert!(interchange::reader(rows + 0x100, 2, what));
    let after = interchange::counts();
    assert!(after.readers >= before.readers + 3 && after.split > before.split);
    assert!(after.rows >= before.rows + 3 && after.surfaces >= before.surfaces + 5);
}

/// G447 (card #3028): a render target of another layout in a surface of
/// layout 3 takes its memory for another use. It is no reader of the
/// surface, and neither is a texture that reads the target after it. A
/// target beside the surface leaves it as it was.
#[test]
fn a_target_of_another_layout_takes_the_memory_of_a_surface() {
    let kept = |address| interchange::Surface {
        address,
        bytes: 0x1_0000,
        sides: (40, 40),
        rows: true,
    };
    let what = "a test's texture";
    let address = 0x38_0000_0000u64;
    let t = bgra(address + 0x8000, 0x38_4000_0000);
    let pbe = target::encode_target_pbe(&t);
    let before = interchange::counts();
    assert!(!interchange::surface(kept(address + 0x100_0000), what));
    target::decode_pbe(0, &pbe).unwrap();
    assert!(interchange::reader(address + 0x100_8000, 2, what));
    assert!(!interchange::surface(kept(address), what));
    assert!(interchange::reader(address + 0x8000, 2, what));
    target::decode_pbe(0, &pbe).unwrap();
    assert!(!interchange::reader(address + 0x8000, 2, what));
    let after = interchange::counts();
    assert!(after.reused > before.reused, "{after:?}");
    // The next surface there is known again.
    assert!(!interchange::surface(kept(address), what));
    assert!(interchange::reader(address + 0x8000, 0, what));
}

/// G447 (card #3028): a target of two planes is a surface up to the end of
/// its second plane. An image in the memory behind it is no reader of it.
#[test]
fn a_surface_of_two_planes_ends_with_its_second_plane() {
    let (colour, alpha) = (0x39_0000_0000u64, 0x39_0039_4000u64);
    let pbe = super::target_tests::planes_pbe(1280, 720, colour, alpha);
    target::decode_pbe(0, &pbe).unwrap();
    // 720 rows of 1280 bytes.
    let end = alpha + 1280 * 720;
    let what = "a test's texture";
    assert!(interchange::reader(colour, 0, what));
    assert!(interchange::reader(end - 1, 0, what));
    assert!(!interchange::reader(end, 0, what));
}
