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
use super::interchange;
use super::miptree::{self, Tiling};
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

/// A BGRA target of 96 by 70, compressed, at addresses of our own.
fn bgra(address: u64, meta: u64) -> Target {
    Target {
        index: 0,
        format: Format::Bgra8Unorm,
        layout: Layout::GpuTiled,
        width: 96,
        height: 70,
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
        (95, 69),
        (40, 66),
    ] {
        let at = tree.offset(0, 0, x, y) as usize;
        let host = ((y * 96 + x) * 4) as usize;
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
