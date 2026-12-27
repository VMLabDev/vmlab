//! The written images of a kernel (card GZ16): the PBE descriptor of each
//! layout of GF16, and the write-back of a host copy against the
//! conversion GZ10 wrote, through the texture descriptor of the same image
//! that Mesa puts beside the PBE descriptor (`agx_upload_textures`).
//!
//! For each layout: the PBE and the texture descriptor describe the same
//! layout; the write-back of a view whose every element is distinct, read
//! back through the texture descriptor's conversion, gives the view at its
//! level and every other level as it was; the bytes of guest memory that
//! no element of the view holds keep their values; and the view the model
//! uploads first is the one the texture conversion reads.

use ash::vk;
use vmlab_hv_agx::translate::Class;

use super::image::{WrittenImage, decode_pbe, encode_pbe};
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::texture::{Dimension, Texture, decode_texture, encode_texture};

const ADDRESS: u64 = 0x12_3456_0000;

pub(super) fn shape(tiling: Tiling, bytes: u32, width: u32, height: u32, layers: u32) -> Shape {
    Shape {
        tiling,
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

/// Guest bytes with no two alike in a run, from a seed.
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

/// The image as Mesa's two descriptors name it: the PBE of `level` and the
/// texture descriptor of the same view.
pub(super) fn pair(
    shape: Shape,
    dimension: Dimension,
    channels: u64,
    kind: u64,
    level: u32,
) -> (Vec<u8>, Vec<u8>) {
    let image = WrittenImage {
        dimension,
        channels,
        kind,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level,
        address: ADDRESS,
        shape,
    };
    let texture = Texture {
        dimension,
        channels,
        kind,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: level,
        last_level: level,
        address: ADDRESS,
        acceleration: None,
        sparse: false,
        shape,
    };
    (encode_pbe(&image), encode_texture(&texture))
}

/// The proof of one layout.
fn write_back_against_gz10(
    what: &str,
    shape: Shape,
    dimension: Dimension,
    channels: u64,
    level: u32,
) {
    let (pbe, tex) = pair(shape, dimension, channels, 0, level);
    let image = decode_pbe(&pbe).unwrap_or_else(|e| panic!("{what}: {e}"));
    let texture = decode_texture(&tex).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(
        image.shape, texture.shape,
        "{what}: the two descriptors' layouts"
    );
    assert_eq!(image.level, texture.first_level, "{what}");
    assert_eq!(image.address, texture.address, "{what}");
    let tree = image.miptree().unwrap();
    let reference: Miptree = texture.miptree().unwrap();
    assert_eq!(tree, reference, "{what}");

    let before = noise(tree.size as usize, 0x5eed ^ u64::from(level));
    // The upload: the view as GZ10's conversion reads it.
    let host_before = reference.to_host(&before);
    let (at, len) = image.view_range(&tree);
    assert!(len > 0, "{what}");
    assert_eq!(
        image.view_from(&tree, &before),
        host_before[at..at + len],
        "{what}: the upload"
    );

    // A view whose every element differs from what was there.
    let view: Vec<u8> = host_before[at..at + len].iter().map(|b| !b).collect();
    let mut guest = before.clone();
    image.write_back(&tree, &mut guest, &view);
    let host_after = reference.to_host(&guest);
    assert_eq!(
        &host_after[at..at + len],
        &view[..],
        "{what}: the view's level"
    );
    assert_eq!(
        &host_after[..at],
        &host_before[..at],
        "{what}: the levels before it"
    );
    assert_eq!(
        &host_after[at + len..],
        &host_before[at + len..],
        "{what}: the levels after it"
    );

    /// G2030 (card #3484), mark TR: a null written image is one texel of a byte at
    /// an address of the guest. Mode 2 with anything else is refused.
    #[test]
    fn a_null_written_image_is_one_texel() {
        let mut raw = vec![0u8; 24];
        let mut set = |start, size, v| super::cmdbuf::set_bits(&mut raw, start, size, v);
        set(0, 4, 4);
        set(4, 2, 1);
        set(60, 2, 2);
        set(64, 36, ADDRESS >> 4);
        let image = decode_pbe(&raw).unwrap();
        assert_eq!((image.address, image.dimension), (ADDRESS, Dimension::D2));
        assert_eq!((image.shape.width, image.shape.height), (1, 1));
        assert_eq!(
            (image.shape.samples, image.shape.element),
            (1, Element::pixel(1))
        );
        assert_eq!(image.miptree().unwrap().size, 1);
        for (start, size, v) in [
            (0, 4, 2),
            (24, 14, 1),
            (6, 7, 0x28),
            (104, 4, 1),
            (59, 1, 1),
        ] {
            let mut b = raw.clone();
            super::cmdbuf::set_bits(&mut b, start, size, v);
            let e = decode_pbe(&b).unwrap_err();
            assert!(
                e.contains("mode 2") || e.contains("samples"),
                "bit {start}: {e}"
            );
        }
    }

    // Only the bytes of the view's elements changed: the write-back moved
    // nothing else of the span.
    let changed = guest.iter().zip(&before).filter(|(a, b)| a != b).count();
    assert_eq!(changed, len, "{what}: bytes changed in guest memory");
}

#[test]
fn a_linear_image_is_written_back_in_its_rows() {
    let mut s = shape(Tiling::Linear, 4, 37, 11, 1);
    s.linear_stride = 37 * 4 + 28;
    write_back_against_gz10("linear 2D", s, Dimension::D2, 0x28, 0);
}

/// Card #2917 (GPU YC11, stop G37): the stride field of a kernel's linear
/// PBE is the stride less 4 as Mesa writes it (`pack_pbe`) or less 16 as
/// Apple's driver writes it, and both decode to the stride the texture
/// descriptor of the same image names, with padded rows and with packed
/// ones. A field of neither form, and a stride below the row, are refused.
/// The sides and strides are the test's own.
#[test]
fn a_kernels_linear_stride_less_4_or_less_16_is_the_textures() {
    let with_field = |s: Shape, field: u32| {
        let (mut pbe, tex) = pair(s, Dimension::D2, 0x28, 0, 0);
        super::cmdbuf::set_bits(&mut pbe, 104, 21, u64::from(field));
        (decode_pbe(&pbe), decode_texture(&tex).unwrap())
    };
    // 40 pixels of 4 bytes: packed rows of 160 bytes, and padded ones.
    for stride in [160, 176, 256] {
        let mut s = shape(Tiling::Linear, 4, 40, 11, 1);
        s.linear_stride = stride;
        for less in [4, 16] {
            let (image, texture) = with_field(s, stride - less);
            let image = image.unwrap_or_else(|e| panic!("{stride} less {less}: {e}"));
            assert_eq!(image.shape, texture.shape, "{stride} less {less}");
        }
        for less in [1, 8, 12, 15] {
            let err = with_field(s, stride - less).0.unwrap_err();
            assert!(err.contains("a linear stride field of"), "{less}: {err}");
        }
    }
    let mut s = shape(Tiling::Linear, 4, 40, 11, 1);
    s.linear_stride = 160;
    for field in [144 - 4, 144 - 16] {
        let err = with_field(s, field).0.unwrap_err();
        assert!(err.contains("a linear stride of 144 bytes"), "{err}");
    }
}

#[test]
fn a_linear_array_is_written_back_layer_by_layer() {
    let mut s = shape(Tiling::Linear, 8, 20, 9, 3);
    s.linear_stride = 20 * 8;
    s.linear_layer_stride = 0x800;
    write_back_against_gz10("linear 2D array", s, Dimension::D2Array, 0x32, 0);
}

#[test]
fn a_gpu_tiled_image_is_written_back_at_each_level() {
    let mut s = shape(Tiling::Gpu, 4, 300, 129, 1);
    s.mipmapped = true;
    for level in [0, 1, 4, 8] {
        write_back_against_gz10(
            &format!("GPU-tiled 2D level {level}"),
            s,
            Dimension::D2,
            0x28,
            level,
        );
    }
}

#[test]
fn a_gpu_tiled_array_and_cube_are_written_back_with_every_layer() {
    let mut s = shape(Tiling::Gpu, 16, 64, 64, 6);
    s.mipmapped = true;
    s.page_aligned_layers = true;
    write_back_against_gz10(
        "GPU-tiled cube as a 2D array, level 2",
        s,
        Dimension::D2Array,
        0x38,
        2,
    );
    let s = shape(Tiling::Gpu, 1, 130, 70, 4);
    write_back_against_gz10("GPU-tiled 2D array of R8", s, Dimension::D2Array, 0x00, 0);
}

#[test]
fn a_gpu_tiled_3d_image_is_written_back_slice_by_slice() {
    let mut s = shape(Tiling::Gpu, 4, 40, 24, 5);
    s.mipmapped_z = true;
    write_back_against_gz10("GPU-tiled 3D", s, Dimension::D3, 0x21, 0);
}

#[test]
fn a_twiddled_image_is_written_back_at_each_level() {
    let mut s = shape(Tiling::Twiddled, 4, 96, 40, 1);
    s.mipmapped = true;
    for level in [0, 2, 5] {
        write_back_against_gz10(
            &format!("twiddled 2D level {level}"),
            s,
            Dimension::D2,
            0x28,
            level,
        );
    }
    let s = shape(Tiling::Twiddled, 8, 33, 17, 2);
    write_back_against_gz10("twiddled 2D array", s, Dimension::D2Array, 0x31, 0);
}

#[test]
fn the_storage_formats_of_the_gles_image_formats() {
    let s = shape(Tiling::Gpu, 4, 16, 16, 1);
    let format = |channels, kind| {
        let mut w = decode_pbe(&pair(s, Dimension::D2, channels, kind, 0).0).unwrap();
        w.shape.element = Element::pixel(4);
        (w.storage_format(), w.class())
    };
    for (channels, kind, want, class) in [
        (0x28, 0, vk::Format::R8G8B8A8_UNORM, Class::Float),
        (0x28, 1, vk::Format::R8G8B8A8_SNORM, Class::Float),
        (0x28, 2, vk::Format::R8G8B8A8_UINT, Class::Uint),
        (0x28, 3, vk::Format::R8G8B8A8_SINT, Class::Sint),
        (0x32, 4, vk::Format::R16G16B16A16_SFLOAT, Class::Float),
        (0x32, 2, vk::Format::R16G16B16A16_UINT, Class::Uint),
        (0x32, 3, vk::Format::R16G16B16A16_SINT, Class::Sint),
        (0x38, 4, vk::Format::R32G32B32A32_SFLOAT, Class::Float),
        (0x38, 2, vk::Format::R32G32B32A32_UINT, Class::Uint),
        (0x38, 3, vk::Format::R32G32B32A32_SINT, Class::Sint),
        (0x21, 4, vk::Format::R32_SFLOAT, Class::Float),
        (0x21, 2, vk::Format::R32_UINT, Class::Uint),
        (0x21, 3, vk::Format::R32_SINT, Class::Sint),
    ] {
        let (f, c) = format(channels, kind);
        assert_eq!(f, Ok(want), "channels {channels:#x} type {kind}");
        assert_eq!(c, class, "channels {channels:#x} type {kind}");
    }
    // BGRA is a host storage format; sRGB and another swizzle are not.
    let mut w = decode_pbe(&pair(s, Dimension::D2, 0x28, 0, 0).0).unwrap();
    w.swizzle = [2, 1, 0, 3];
    assert_eq!(w.storage_format(), Ok(vk::Format::B8G8R8A8_UNORM));
    w.swizzle = [1, 0, 2, 3];
    assert!(w.storage_format().unwrap_err().contains("swizzle"));
    w.swizzle = [0, 1, 2, 3];
    w.srgb = true;
    assert!(w.storage_format().unwrap_err().contains("sRGB"));
}

#[test]
fn the_extent_of_a_view_is_its_level() {
    let mut s = shape(Tiling::Gpu, 4, 300, 129, 3);
    s.mipmapped = true;
    let w = decode_pbe(&pair(s, Dimension::D2Array, 0x28, 0, 2).0).unwrap();
    let (extent, layers) = w.extent(&w.miptree().unwrap());
    assert_eq!(
        (extent.width, extent.height, extent.depth, layers),
        (75, 32, 1, 3)
    );
    let mut s = shape(Tiling::Gpu, 4, 40, 24, 5);
    s.mipmapped_z = true;
    let w = decode_pbe(&pair(s, Dimension::D3, 0x28, 0, 0).0).unwrap();
    let (extent, layers) = w.extent(&w.miptree().unwrap());
    assert_eq!(
        (extent.width, extent.height, extent.depth, layers),
        (40, 24, 5, 1)
    );
}

#[test]
fn what_a_written_image_cannot_be_is_refused_by_name() {
    let s = shape(Tiling::Gpu, 4, 16, 16, 1);
    let (pbe, _) = pair(s, Dimension::D2, 0x28, 0, 0);
    // The field's bits set in the descriptor of a good image.
    let refuse = |field: &str, start: u32, size: u32, value: u64, want: &str| {
        let mut bytes = pbe.clone();
        super::cmdbuf::set_bits(&mut bytes, start, size, value);
        let err = decode_pbe(&bytes).unwrap_err();
        assert!(err.contains(want), "{field} {value}: {err}");
    };
    refuse("Samples", 56, 1, 1, "multisampled");
    refuse("Mode", 60, 2, 1, "sparse");
    refuse("Compressed", 59, 1, 1, "compressed");
    refuse("Dimension", 0, 4, 6, "dimension 6");
    // Layout 3 (Interchange) is the GPU-tiled layout (card #2892, G22).
    let mut three = pbe.clone();
    super::cmdbuf::set_bits(&mut three, 4, 2, 3);
    assert_eq!(decode_pbe(&three), decode_pbe(&pbe));
    let mut s3 = shape(Tiling::Gpu, 4, 16, 16, 4);
    s3.mipmapped = true;
    s3.mipmapped_z = true;
    let (pbe3, _) = pair(s3, Dimension::D3, 0x28, 0, 1);
    assert!(decode_pbe(&pbe3).unwrap_err().contains("3D"));
}

/// GZ33u (K3 of GZ33n): the 24 bytes that two `descriptorset_random` cases
/// read at a PBE key of the probe are a buffer's descriptor, zero, its
/// address and its size 4 (`measure/gz33u`), one 48-byte slot before the
/// texel buffers' PBE descriptors, the key of K1. Read as a PBE they are a
/// linear image whose `Level` is 2 (bits 100 to 103 of the address), which
/// Mesa never writes (`ail_make_miptree` asserts one level of a linear
/// layout), so they stay refused by name. The texel buffer's PBE of the
/// same draw, a linear 2D image of level 0, decodes.
#[test]
fn a_buffer_descriptor_read_as_a_pbe_is_a_linear_image_with_mipmaps_refused() {
    let words = |w: [u64; 3]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let buffer = words([0, 0x2f_fff6_c980, 4]);
    let err = decode_pbe(&buffer).unwrap_err();
    assert!(err.contains("a linear image with mipmaps"), "{err}");
    assert_eq!(super::cmdbuf::bits(&buffer, 100, 4), 2, "the level");
    let texel_buffer = words([0x3f_ff00_6842, 0x00ff_fc02_ffff_6c48, 0]);
    let image = decode_pbe(&texel_buffer).unwrap();
    assert_eq!(image.shape.tiling, Tiling::Linear);
    assert_eq!(image.level, 0);
    assert!(!image.shape.mipmapped);
}

/// GZ26b4b: the PBE descriptor of a multisampled image, as the tests write
/// it, decodes to the image: dimension 4 or 8 and its count in `Samples`
/// (2 is 0 and 4 is 1), its layers those of the view.
#[test]
fn a_multisampled_pbe_descriptor_decodes_to_its_samples() {
    for (dimension, layers, field) in [(Dimension::D2, 1, 4), (Dimension::D2Array, 3, 8)] {
        for samples in [2u32, 4] {
            let mut s = shape(Tiling::Gpu, 4, 32, 32, layers);
            s.samples = samples;
            let (pbe, _) = pair(s, dimension, 0x28, 0, 0);
            let what = format!("{dimension:?} of {samples} samples");
            assert_eq!(
                super::cmdbuf::bits(&pbe, 0, 4),
                field,
                "{what}: the dimension"
            );
            let w = decode_pbe(&pbe).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(w.dimension, dimension, "{what}");
            assert_eq!(w.shape.samples, samples, "{what}");
            assert_eq!(w.shape.layers, layers, "{what}");
        }
    }
}

/// GZ30d (N2 of #1972): a component that a loaded texture reads as one or
/// zero has no memory channel, so the written image drops a store of it
/// (4) and does not make it a store to red. A view that reads red as zero
/// and green to alpha from the first three channels stores green to
/// channel 0, not red.
#[test]
fn a_loaded_textures_one_and_zero_are_dropped_from_its_stores() {
    use vmlab_hv_agx::translate::{SWIZZLE_ONE, SWIZZLE_ZERO};
    let s = shape(Tiling::Gpu, 4, 16, 16, 1);
    let texture = |swizzle| Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 2,
        swizzle,
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: ADDRESS,
        acceleration: None,
        sparse: false,
        shape: s,
    };
    let rgbx = WrittenImage::from_texture(&texture([0, 1, 2, SWIZZLE_ONE])).unwrap();
    assert_eq!(rgbx.swizzle, [0, 1, 2, 4]);
    let shifted = WrittenImage::from_texture(&texture([SWIZZLE_ZERO, 0, 1, 2])).unwrap();
    assert_eq!(shifted.swizzle, [4, 0, 1, 2]);
    let image = shifted.address_image(0, [SWIZZLE_ZERO, 0, 1, 2]).unwrap();
    assert_eq!(
        image.format.encode([9, 1, 2, 3])[0],
        u32::from_le_bytes([1, 2, 3, 0])
    );
}

/// GZ31r: a texel buffer is known by the count of elements its texture
/// descriptor names (`Buffer size (sw)` and `Buffer offset (sw)`), read
/// from the texture beside its PBE (`hk_storage_image_descriptor`), and not
/// by its width. A real linear image of the same width, whose texture
/// leaves those words zero (`hk_image_view.c`), has no count, and so does a
/// texture of another image or a count its height does not hold.
#[test]
fn a_texel_buffers_count_is_read_from_the_texture_beside_its_pbe() {
    use super::cmdbuf::set_bits;
    use super::texture::TEXTURE_BUFFER_WIDTH;
    let mut sh = shape(Tiling::Linear, 16, TEXTURE_BUFFER_WIDTH, 2, 1);
    sh.linear_stride = 16 * TEXTURE_BUFFER_WIDTH;
    let image = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x38,
        kind: 4,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: ADDRESS,
        shape: sh,
    };
    let texture = |t: Texture, size: u64, offset: u64| {
        let mut bytes = encode_texture(&t);
        set_bits(&mut bytes, 128, 32, size);
        set_bits(&mut bytes, 160, 32, offset);
        bytes
    };
    let t = Texture {
        dimension: Dimension::D2,
        channels: 0x38,
        kind: 4,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: ADDRESS,
        acceleration: None,
        sparse: false,
        shape: sh,
    };
    // A texel buffer of 20,000 elements from its third: two rows.
    assert_eq!(image.buffer_elements(&texture(t, 20_000, 3)), Some(20_003));
    assert_eq!(
        image.buffer_elements(&texture(t, TEXTURE_BUFFER_WIDTH as u64 + 1, 0)),
        Some(TEXTURE_BUFFER_WIDTH as u64 + 1)
    );
    // A real image of the same width and height: no count, read whole.
    assert_eq!(image.buffer_elements(&texture(t, 0, 0)), None);
    // A count of three rows or of one, for an image of two.
    assert_eq!(image.buffer_elements(&texture(t, 40_000, 0)), None);
    assert_eq!(image.buffer_elements(&texture(t, 100, 0)), None);
    // The texture of another image: another address, format or height.
    let other = Texture {
        address: ADDRESS + 0x1000,
        ..t
    };
    assert_eq!(image.buffer_elements(&texture(other, 20_000, 0)), None);
    let other = Texture {
        channels: 0x28,
        ..t
    };
    assert_eq!(image.buffer_elements(&texture(other, 20_000, 0)), None);
    let mut one_row = sh;
    one_row.height = 1;
    let other = Texture {
        shape: one_row,
        ..t
    };
    assert_eq!(image.buffer_elements(&texture(other, 100, 0)), None);
    // Bytes that are no texture: a PBE.
    assert_eq!(image.buffer_elements(&encode_pbe(&image)), None);
    // The same count on an image of another width is no texel buffer.
    let mut narrow = sh;
    narrow.width = 8192;
    narrow.linear_stride = 16 * 8192;
    let image = WrittenImage {
        shape: narrow,
        ..image
    };
    let t = Texture { shape: narrow, ..t };
    assert_eq!(image.buffer_elements(&texture(t, 10_000, 0)), None);
}

/// GZ31r: a view whose layout cannot be read has no size, so it aliases
/// every view of its level that starts at or after its first byte, however
/// far: before, it spanned one byte and missed a view a page later. A view
/// that ends before it still does not alias it.
#[test]
fn a_view_whose_layout_cannot_be_read_aliases_each_view_after_it() {
    let sh = shape(Tiling::Gpu, 4, 16, 16, 1);
    let view = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: ADDRESS,
        shape: sh,
    };
    let mut wide = sh;
    wide.width = 1 << 20;
    let unreadable = WrittenImage {
        shape: wide,
        kind: 3,
        ..view
    };
    assert!(unreadable.miptree().is_err());
    for at in [ADDRESS, ADDRESS + 1, ADDRESS + 0x1000, ADDRESS + (1 << 30)] {
        let later = WrittenImage {
            address: at,
            ..view
        };
        assert!(unreadable.aliases(&later), "{at:#x}");
        assert!(later.aliases(&unreadable), "{at:#x}");
    }
    let tree = view.miptree().unwrap();
    let before = WrittenImage {
        address: ADDRESS - tree.size,
        ..view
    };
    assert!(!unreadable.aliases(&before));
    assert!(!before.aliases(&unreadable));
    let other_level = WrittenImage {
        level: 1,
        address: ADDRESS + 0x1000,
        ..view
    };
    assert!(!unreadable.aliases(&other_level));
}

/// U4 of GZ31t: a storage view of level 1 of a mipmapped 3D image
/// (dEQP's `shader_access.*.storage_image.*.3d_base_mip`). Its texture
/// descriptor names the base sides and depth and the first level, so the
/// image by address is the level's: its sides and its slices minified,
/// at the level's offset, the slices as far apart as the image's.
#[test]
fn a_loaded_view_of_a_later_level_of_a_mipmapped_3d_image_is_its_level() {
    let mut s = shape(Tiling::Gpu, 4, 16, 16, 8);
    s.mipmapped = true;
    s.mipmapped_z = true;
    let texture = Texture {
        dimension: Dimension::D3,
        channels: 0x28,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 1,
        last_level: 1,
        address: ADDRESS,
        acceleration: None,
        sparse: false,
        shape: s,
    };
    let w = WrittenImage::from_texture(&texture).unwrap();
    assert_eq!((w.dimension, w.level), (Dimension::D3, 1));
    let tree = Miptree::new(s).unwrap();
    let image = w.address_image(0, [0, 1, 2, 3]).unwrap();
    let l = &image.layout;
    assert_eq!((l.width, l.height, l.layers), (8, 8, 4));
    assert_eq!(l.base, ADDRESS + tree.levels[1].offset);
    assert_eq!(l.layer_stride, tree.layer_stride);
    // Level 0 of the same image stays the base level.
    let base = WrittenImage::from_texture(&Texture {
        first_level: 0,
        last_level: 0,
        ..texture
    })
    .unwrap()
    .address_image(0, [0, 1, 2, 3])
    .unwrap();
    assert_eq!(
        (base.layout.width, base.layout.layers, base.layout.base),
        (16, 8, ADDRESS)
    );
}

/// GZ33e (C1 of GZ33d): views of one image in two formats of one texel
/// size (`r32_uint` and `r16g16_snorm`) name the same texels, and their
/// host formats differ; a view of another level, address, dimension or
/// layout does not.
#[test]
fn views_of_two_formats_of_one_texel_size_name_the_same_texels() {
    let sh = shape(Tiling::Gpu, 4, 16, 16, 1);
    let r32 = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: ADDRESS,
        shape: sh,
    };
    let rg16 = WrittenImage {
        channels: 0x23,
        kind: 1,
        ..r32
    };
    assert!(r32.same_texels(&rg16));
    assert!(rg16.same_texels(&r32));
    assert_ne!(
        r32.storage_format().unwrap(),
        rg16.storage_format().unwrap()
    );
    let mut linear = sh;
    linear.tiling = Tiling::Linear;
    linear.linear_stride = 64;
    for other in [
        WrittenImage { level: 1, ..rg16 },
        WrittenImage {
            address: ADDRESS + 0x1000,
            ..rg16
        },
        WrittenImage {
            dimension: Dimension::D2Array,
            ..rg16
        },
        WrittenImage {
            shape: linear,
            ..rg16
        },
    ] {
        assert!(!r32.same_texels(&other), "{other:?}");
    }
}

/// G52 (N2 of #2943): a texture of two planes that a kernel writes, or
/// loads as an image, is refused by name.
#[test]
fn an_image_of_two_planes_is_not_written_and_not_loaded() {
    let raw = super::texture_tests::two_planes(ADDRESS, ADDRESS + 0x4000);
    let why = WrittenImage::from_texture(&decode_texture(&raw).unwrap()).unwrap_err();
    assert!(why.contains("a loaded image of two planes (G52)"), "{why}");
    let image = |channels| WrittenImage {
        dimension: Dimension::D2,
        channels,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: ADDRESS,
        shape: shape(Tiling::Gpu, 1, 16, 6, 1),
    };
    decode_pbe(&encode_pbe(&image(0))).unwrap();
    let two = encode_pbe(&image(super::texture::PLANES_420));
    let why = decode_pbe(&two).unwrap_err();
    assert!(why.contains("a written image: channels 0x42"), "{why}");
}
