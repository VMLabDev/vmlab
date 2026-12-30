//! The host values of textures and samplers (card GZ10d, `sampling.rs`):
//! the format of each kind of descriptor, the image and view of each
//! dimension, the copies of each level, the border words of each channel
//! kind, and each refusal.

use ash::vk;
use vmlab_hv_agx::translate::{Class, Image, Interface};

use super::etc::Etc;
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::sampling::{
    Chan, Decoded, HOST_CHANNEL_IDENTITY, HostBorder, check_views, custom_border, host_format,
    host_image, host_sampler, sampler_flags, sampler_of_program, widen_xr10, widen_xr10_packed,
};
use super::texture::{
    Border, Dimension, Filter, MipFilter, Sampler, Texture, Wrap, decode_sampler, encode_texture,
};

fn shape(width: u32, height: u32, layers: u32, mipmapped: bool) -> Shape {
    Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width,
        height,
        layers,
        mipmapped,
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

fn texture(shape: Shape, dimension: Dimension, channels: u64, kind: u64) -> Texture {
    Texture {
        dimension,
        channels,
        kind,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: 0x15_0000_0000,
        acceleration: None,
        sparse: false,
        shape,
    }
}

fn image(dim: u32, arrayed: bool, class: Class) -> Image {
    Image {
        slot: 0,
        binding: 1,
        class,
        ms: false,
        dim,
        arrayed,
        depth: false,
    }
}

fn sampler() -> Sampler {
    Sampler {
        min_lod: 0.0,
        max_lod: 15.0,
        max_anisotropy: 1,
        magnify: Filter::Nearest,
        minify: Filter::Linear,
        mip: MipFilter::Nearest,
        wrap: [Wrap::Repeat, Wrap::ClampToEdge, Wrap::MirroredRepeat],
        pixel_coordinates: false,
        compare: None,
        border: Border::TransparentBlack,
        seamful_cubes: false,
    }
}

#[test]
fn the_host_format_of_each_kind_of_descriptor() {
    let t = |channels, kind, srgb| {
        let mut t = texture(shape(8, 8, 1, false), Dimension::D2, channels, kind);
        t.srgb = srgb;
        host_format(&t)
    };
    assert_eq!(
        t(0x28, 0, false).unwrap().format,
        vk::Format::R8G8B8A8_UNORM
    );
    assert_eq!(t(0x28, 0, true).unwrap().format, vk::Format::R8G8B8A8_SRGB);
    assert_eq!(t(0x28, 2, false).unwrap().format, vk::Format::R8G8B8A8_UINT);
    assert_eq!(t(0x28, 3, false).unwrap().class(), Class::Sint);
    assert_eq!(t(0x09, 4, false).unwrap().format, vk::Format::R16_SFLOAT);
    assert_eq!(
        t(0x32, 1, false).unwrap().format,
        vk::Format::R16G16B16A16_SNORM
    );
    assert_eq!(
        t(0x38, 4, false).unwrap().format,
        vk::Format::R32G32B32A32_SFLOAT
    );
    assert_eq!(
        t(0x26, 0, false).unwrap().format,
        vk::Format::A2B10G10R10_UNORM_PACK32
    );
    assert_eq!(
        t(0x25, 4, false).unwrap().format,
        vk::Format::B10G11R11_UFLOAT_PACK32
    );
    assert_eq!(
        t(0x0b, 0, false).unwrap().format,
        vk::Format::B5G6R5_UNORM_PACK16
    );
    let etc = t(0x58, 0, true).unwrap();
    assert_eq!(
        (etc.format, etc.decoded),
        (vk::Format::R8G8B8A8_SRGB, Some(Decoded::Etc(Etc::Rgb8)))
    );
    let r11 = t(0x5b, 1, false).unwrap();
    assert_eq!(
        (r11.format, r11.decoded),
        (
            vk::Format::R16_SNORM,
            Some(Decoded::Etc(Etc::R11 { signed: true }))
        )
    );
    assert_eq!(
        t(0x74, 0, true).unwrap().format,
        vk::Format::BC1_RGBA_SRGB_BLOCK
    );
    assert_eq!(
        t(0x77, 1, false).unwrap().format,
        vk::Format::BC4_SNORM_BLOCK
    );
    // GH15: ASTC is decoded on the host, to 16-bit UNORM or sRGB bytes.
    let astc = t(0x64, 0, false).unwrap();
    assert_eq!(astc.format, vk::Format::R16G16B16A16_UNORM);
    assert!(matches!(
        astc.decoded,
        Some(Decoded::Astc(a)) if (a.width, a.height, a.srgb) == (6, 6, false)
    ));
    let astc = t(0x6d, 0, true).unwrap();
    assert_eq!(astc.format, vk::Format::R8G8B8A8_SRGB);
    assert!(matches!(
        astc.decoded,
        Some(Decoded::Astc(a)) if (a.width, a.height, a.srgb) == (12, 12, true)
    ));
    // GZ28r: the 16-bit packed channels with a one-bit alpha, in the host
    // format whose bits match, each memory channel in its host component.
    let a1 = t(0x0e, 0, false).unwrap();
    assert_eq!(
        (a1.format, a1.host_channel),
        (vk::Format::A1R5G5B5_UNORM_PACK16, [2, 1, 0, 3])
    );
    let a1 = t(0x0d, 0, false).unwrap();
    assert_eq!(
        (a1.format, a1.host_channel),
        (vk::Format::R5G5B5A1_UNORM_PACK16, [3, 2, 1, 0])
    );
    // Refused by name.
    assert!(t(0x0d, 2, false).unwrap_err().contains("no host format"));
    assert!(t(0x36, 4, false).unwrap_err().contains("R32G32B32"));
    assert!(t(0x28, 5, false).unwrap_err().contains("XR"));
    assert!(t(0x32, 5, true).unwrap_err().contains("XR"));
    // G281: the wide extended range format, converted on the host CPU, its
    // channels in the order of the memory.
    let wide = t(0x32, 5, false).unwrap();
    assert_eq!(
        (wide.format, wide.decoded, wide.host_channel),
        (
            vk::Format::R16G16B16A16_SFLOAT,
            Some(Decoded::Xr10Wide),
            HOST_CHANNEL_IDENTITY
        )
    );
    let texel: Vec<u8> = [384u16, 639, 894, 1023]
        .iter()
        .flat_map(|n| (n << 6).to_le_bytes())
        .collect();
    assert_eq!(
        super::xr::floats(widen_xr10(&texel).try_into().unwrap()),
        [0.0, 0.5, 1.0, 1.0]
    );
    // G2394: the 32-bit form, blue in the low bits. Its padding reads as an
    // alpha of 1, whatever it holds.
    let packed = t(0x26, 5, false).unwrap();
    assert_eq!(
        (packed.format, packed.decoded, packed.host_channel),
        (
            vk::Format::R16G16B16A16_SFLOAT,
            Some(Decoded::Xr10),
            HOST_CHANNEL_IDENTITY
        )
    );
    for padding in 0..4u32 {
        let word = (384 | 639 << 10 | 894 << 20 | padding << 30).to_le_bytes();
        assert_eq!(
            super::xr::floats(widen_xr10_packed(&word).try_into().unwrap()),
            [0.0, 0.5, 1.0, 1.0]
        );
    }
    let e = t(0x26, 5, true).unwrap_err();
    assert!(e.contains("XR in channels 0x26"), "{e}");
    assert!(t(0x21, 0, false).unwrap_err().contains("no host format"));
}

#[test]
fn a_mipmapped_2d_texture_is_an_image_of_every_level_and_a_view_of_the_descriptors() {
    let mut t = texture(shape(64, 64, 1, true), Dimension::D2, 0x28, 0);
    t.first_level = 1;
    t.last_level = 4;
    t.swizzle = [2, 1, 0, 4];
    let tree = Miptree::new(t.shape).unwrap();
    let h = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap();
    assert_eq!(h.image_type, vk::ImageType::TYPE_2D);
    assert_eq!(h.view_type, vk::ImageViewType::TYPE_2D);
    assert_eq!((h.extent, h.levels, h.layers), ((64, 64, 1), 7, 1));
    assert_eq!((h.first_level, h.view_levels), (1, 4));
    assert_eq!(
        h.components,
        [
            vk::ComponentSwizzle::B,
            vk::ComponentSwizzle::G,
            vk::ComponentSwizzle::R,
            vk::ComponentSwizzle::ONE,
        ]
    );
    assert!(!h.identity());
    // Each level's copy at its offset in the host form, of its size.
    let copies = super::sampling::copies(&tree, &h);
    assert_eq!(copies.len(), 7);
    for (n, c) in copies.iter().enumerate() {
        assert_eq!(c.offset, tree.host_offset(n as u32));
        assert_eq!(c.extent, (64 >> n, 64 >> n, 1));
        assert_eq!(c.layers, 1);
    }
}

#[test]
fn a_cube_an_array_and_a_3d_texture_take_their_host_shapes() {
    let cube = texture(shape(16, 16, 6, false), Dimension::Cube, 0x28, 0);
    let tree = Miptree::new(cube.shape).unwrap();
    let h = host_image(&cube, &tree, &image(3, false, Class::Float)).unwrap();
    assert_eq!(h.view_type, vk::ImageViewType::CUBE);
    assert_eq!(h.flags, vk::ImageCreateFlags::CUBE_COMPATIBLE);
    assert_eq!(h.layers, 6);
    assert_eq!(super::sampling::copies(&tree, &h)[0].layers, 6);

    let array = texture(shape(8, 4, 5, false), Dimension::D2Array, 0x28, 0);
    let tree = Miptree::new(array.shape).unwrap();
    let h = host_image(&array, &tree, &image(1, true, Class::Float)).unwrap();
    assert_eq!(
        (h.view_type, h.layers),
        (vk::ImageViewType::TYPE_2D_ARRAY, 5)
    );

    let mut three = texture(shape(16, 8, 4, true), Dimension::D3, 0x28, 0);
    three.shape.mipmapped_z = true;
    let tree = Miptree::new(three.shape).unwrap();
    let h = host_image(&three, &tree, &image(2, false, Class::Float)).unwrap();
    assert_eq!(
        (h.image_type, h.extent, h.layers),
        (vk::ImageType::TYPE_3D, (16, 8, 4), 1)
    );
    let copies = super::sampling::copies(&tree, &h);
    assert_eq!((copies[1].extent, copies[1].layers), ((8, 4, 2), 1));

    // A 1D descriptor, lowered by Mesa to 2D, is an image of one row.
    let one = texture(shape(32, 1, 1, false), Dimension::D1, 0x28, 0);
    let tree = Miptree::new(one.shape).unwrap();
    let h = host_image(&one, &tree, &image(1, false, Class::Float)).unwrap();
    assert_eq!(h.extent, (32, 1, 1));
}

#[test]
fn an_etc_texture_is_copied_from_its_decoded_pixels() {
    let mut s = shape(8, 8, 1, true);
    s.element = Element::block(8, 4, 4);
    let t = texture(s, Dimension::D2, 0x5b, 0);
    let tree = Miptree::new(t.shape).unwrap();
    let h = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap();
    let copies = super::sampling::copies(&tree, &h);
    // Levels of 8, 4, 2 and 1 pixels a side, 2 bytes a decoded pixel.
    let offsets: Vec<u64> = copies.iter().map(|c| c.offset).collect();
    assert_eq!(offsets, vec![0, 128, 160, 168]);
}

#[test]
fn a_sampled_a2b10g10r10_sint_texture_is_widened_to_r16g16b16a16_sint() {
    // GZ31i: RADV samples no image of A2B10G10R10_SINT_PACK32, so a
    // sampled one is uploaded as R16G16B16A16_SINT with the same values.
    let t = texture(shape(4, 4, 2, true), Dimension::D2Array, 0x26, 3);
    assert_eq!(
        host_format(&t).unwrap().format,
        vk::Format::A2B10G10R10_SINT_PACK32,
        "the raw format stays the one a storage image is written back as"
    );
    let tree = Miptree::new(t.shape).unwrap();
    let h = host_image(&t, &tree, &image(1, true, Class::Sint)).unwrap();
    assert_eq!(
        (h.format.format, h.format.decoded, h.format.class()),
        (
            vk::Format::R16G16B16A16_SINT,
            Some(Decoded::Rgb10a2Sint),
            Class::Sint
        )
    );
    assert_eq!(
        h.format.chans,
        [
            Chan::Sint(10),
            Chan::Sint(10),
            Chan::Sint(10),
            Chan::Sint(2)
        ],
        "a custom border is packed in the guest's channels"
    );
    // Levels of 4, 2 and 1 pixels a side, two layers, 8 bytes a pixel.
    let copies = super::sampling::copies(&tree, &h);
    let offsets: Vec<u64> = copies.iter().map(|c| c.offset).collect();
    assert_eq!(offsets, vec![0, 256, 320]);
    // Each channel sign-extended: the extremes of 10 bits, -1, and the
    // four values of the 2-bit alpha.
    let word = |r: u32, g: u32, b: u32, a: u32| (r | g << 10 | b << 20 | a << 30).to_le_bytes();
    let host: Vec<u8> = [
        word(0x200, 0x1ff, 0x3ff, 0b10),
        word(0, 1, 0x3fe, 0b01),
        word(0x3ff, 0x200, 0x1ff, 0b11),
        word(0, 0, 0, 0),
    ]
    .concat();
    let wide = Decoded::Rgb10a2Sint.decode_host(&tree, &host);
    let values: Vec<i16> = wide
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    assert_eq!(
        values,
        vec![
            -512, 511, -1, -2, //
            0, 1, -2, 1, //
            -1, -512, 511, -1, //
            0, 0, 0, 0,
        ]
    );
    // A multisampled texture is filled by a pass of its raw format and
    // keeps it.
    let mut s = shape(4, 4, 1, false);
    s.samples = 4;
    let ms = texture(s, Dimension::D2, 0x26, 3);
    let tree = Miptree::new(ms.shape).unwrap();
    let mut msi = image(1, false, Class::Sint);
    msi.ms = true;
    let h = host_image(&ms, &tree, &msi).unwrap();
    assert_eq!(
        (h.format.format, h.format.decoded),
        (vk::Format::A2B10G10R10_SINT_PACK32, None)
    );
}

#[test]
fn a_texture_unlike_the_programs_declaration_is_refused_by_name() {
    let t = texture(shape(16, 16, 6, false), Dimension::Cube, 0x28, 0);
    let tree = Miptree::new(t.shape).unwrap();
    let why = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap_err();
    assert!(why.contains("Cube") && why.contains("Dim 1"), "{why}");
    let why = host_image(&t, &tree, &image(3, false, Class::Uint)).unwrap_err();
    assert!(why.contains("sampled as Uint"), "{why}");
    let mut depth = image(3, false, Class::Float);
    depth.depth = true;
    assert!(host_image(&t, &tree, &depth).unwrap_err().contains("depth"));
}

#[test]
fn a_custom_borders_words_unpack_by_the_channels_mesa_packed_them_in() {
    let f = |words, chans| match custom_border(words, chans, Class::Float).unwrap() {
        HostBorder::Float(v) => v,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        f([255, 0, 0x80, 255], [Chan::Unorm(8); 4]),
        [1.0, 0.0, 128.0 / 255.0, 1.0]
    );
    // sRGB colour channels in 12 bits.
    assert_eq!(
        f(
            [4095, 0, 0, 255],
            [
                Chan::Unorm(12),
                Chan::Unorm(12),
                Chan::Unorm(12),
                Chan::Unorm(8)
            ]
        ),
        [1.0, 0.0, 0.0, 1.0]
    );
    // snorm: the most negative value clamps to -1.
    assert_eq!(
        f([0x80, 0x7f, 0, 0], [Chan::Snorm(8); 4]),
        [-1.0, 1.0, 0.0, 0.0]
    );
    // Half floats below 32 bits, the bits themselves at 32.
    assert_eq!(
        f([0x3c00, 0xc000, 0x3800, 0], [Chan::Float(16); 4]),
        [1.0, -2.0, 0.5, 0.0]
    );
    assert_eq!(f([0x3f80_0000, 0, 0, 0], [Chan::Float(32); 4])[0], 1.0);
    match custom_border([0xff, 7, 0, 0], [Chan::Sint(8); 4], Class::Sint).unwrap() {
        HostBorder::Int(v) => assert_eq!(v, [-1, 7, 0, 0]),
        other => panic!("{other:?}"),
    }
    match custom_border([0x3ff, 1, 0, 0], [Chan::Uint(10); 4], Class::Uint).unwrap() {
        HostBorder::Int(v) => assert_eq!(v, [1023, 1, 0, 0]),
        other => panic!("{other:?}"),
    }
    assert!(custom_border([0; 4], [Chan::None; 4], Class::Float).is_err());
}

#[test]
fn a_sampler_takes_the_host_filters_wraps_levels_and_border() {
    let h = host_sampler(&sampler(), None, Class::Float, None).unwrap();
    assert_eq!((h.mag, h.min), (vk::Filter::NEAREST, vk::Filter::LINEAR));
    assert_eq!(h.mipmap, vk::SamplerMipmapMode::NEAREST);
    assert_eq!(
        h.address,
        [
            vk::SamplerAddressMode::REPEAT,
            vk::SamplerAddressMode::CLAMP_TO_EDGE,
            vk::SamplerAddressMode::MIRRORED_REPEAT,
        ]
    );
    assert_eq!((h.min_lod, h.max_lod), (0.0, 15.0));
    assert_eq!(h.anisotropy, None);
    assert_eq!(
        h.border,
        HostBorder::Fixed(vk::BorderColor::FLOAT_TRANSPARENT_BLACK)
    );

    // No mip filter: the base level only, keeping the minification filter.
    let mut s = sampler();
    s.mip = MipFilter::None;
    s.max_anisotropy = 8;
    s.border = Border::OpaqueWhite;
    let h = host_sampler(&s, None, Class::Float, None).unwrap();
    assert_eq!((h.min_lod, h.max_lod), (0.0, 0.25));
    assert_eq!(h.anisotropy, Some(8.0));
    assert_eq!(
        h.border,
        HostBorder::Fixed(vk::BorderColor::FLOAT_OPAQUE_WHITE)
    );

    // An integer texture: nearest everywhere, integer borders.
    let mut s = sampler();
    s.magnify = Filter::Linear;
    s.mip = MipFilter::Linear;
    s.border = Border::OpaqueBlack;
    let h = host_sampler(&s, None, Class::Uint, None).unwrap();
    assert_eq!((h.mag, h.min), (vk::Filter::NEAREST, vk::Filter::NEAREST));
    assert_eq!(h.mipmap, vk::SamplerMipmapMode::NEAREST);
    assert_eq!(
        h.border,
        HostBorder::Fixed(vk::BorderColor::INT_OPAQUE_BLACK)
    );

    let mut s = sampler();
    s.wrap[0] = Wrap::MirroredClampToEdge;
    assert!(
        host_sampler(&s, None, Class::Float, None)
            .unwrap()
            .mirror_clamp
    );
}

#[test]
fn a_custom_border_is_unpacked_for_the_one_texture_it_pairs_with() {
    let t = texture(shape(8, 8, 1, false), Dimension::D2, 0x28, 0);
    let tree = Miptree::new(t.shape).unwrap();
    let pair = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap();
    let mut s = sampler();
    s.border = Border::Custom;
    s.wrap = [Wrap::ClampToBorder; 3];
    let h = host_sampler(&s, Some([0, 255, 0, 255]), Class::Float, Some(&pair)).unwrap();
    assert_eq!(h.border, HostBorder::Float([0.0, 1.0, 0.0, 1.0]));
    // No room for the border, no one texture, a swizzle: refused by name.
    let why = host_sampler(&s, None, Class::Float, Some(&pair)).unwrap_err();
    assert!(why.contains("compact"), "{why}");
    let why = host_sampler(&s, Some([0; 4]), Class::Float, None).unwrap_err();
    assert!(why.contains("more than one texture"), "{why}");
    let mut swizzled = t;
    swizzled.swizzle = [3, 2, 1, 0];
    let pair = host_image(&swizzled, &tree, &image(1, false, Class::Float)).unwrap();
    let why = host_sampler(&s, Some([0; 4]), Class::Float, Some(&pair)).unwrap_err();
    assert!(why.contains("swizzle"), "{why}");
}

/// GZ28r: a texture of the 16-bit packed channels with a one-bit alpha
/// takes each memory channel from the host component that holds it. Mesa
/// views `A1R5G5B5_UNORM_PACK16` (B in the low bits) as 0x0e with the
/// swizzle B, G, R, A of memory channels, which is the host's
/// `A1R5G5B5` unswizzled; a custom border, packed in memory channels, goes
/// to the same host components.
#[test]
fn a_texture_of_a_one_bit_alpha_takes_each_channel_from_its_host_component() {
    let mut t = texture(shape(8, 8, 1, false), Dimension::D2, 0x0e, 0);
    t.shape.element = Element::pixel(2);
    t.swizzle = [2, 1, 0, 3];
    let tree = t.miptree().unwrap();
    let h = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap();
    assert_eq!(h.format.format, vk::Format::A1R5G5B5_UNORM_PACK16);
    assert!(h.identity(), "{:?}", h.components);
    let mut s = sampler();
    s.border = Border::Custom;
    s.wrap = [Wrap::ClampToBorder; 3];
    // Memory channel 0 (the view's B) full, channel 3 (alpha) set.
    let b = host_sampler(&s, Some([31, 0, 0, 1]), Class::Float, Some(&h)).unwrap();
    assert_eq!(b.border, HostBorder::Float([0.0, 0.0, 1.0, 1.0]));
    // The identity swizzle of memory channels reads them through the host
    // components that hold them.
    t.swizzle = [0, 1, 2, 4];
    let h = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap();
    assert_eq!(
        h.components,
        [
            vk::ComponentSwizzle::B,
            vk::ComponentSwizzle::G,
            vk::ComponentSwizzle::R,
            vk::ComponentSwizzle::ONE,
        ]
    );
}

/// GZ28k: each `Compare func` is the host's compare op by name, and a
/// sampler without compare enabled has none.
#[test]
fn a_comparison_is_the_hosts_compare_op_of_its_function() {
    let ops = [
        vk::CompareOp::LESS_OR_EQUAL,
        vk::CompareOp::GREATER_OR_EQUAL,
        vk::CompareOp::LESS,
        vk::CompareOp::GREATER,
        vk::CompareOp::EQUAL,
        vk::CompareOp::NOT_EQUAL,
        vk::CompareOp::ALWAYS,
        vk::CompareOp::NEVER,
    ];
    for (func, op) in ops.into_iter().enumerate() {
        let mut s = sampler();
        s.compare = Some(func as u64);
        let h = host_sampler(&s, None, Class::Float, None).unwrap();
        assert_eq!(h.compare, Some(op), "func {func}");
    }
    assert_eq!(
        host_sampler(&sampler(), None, Class::Float, None)
            .unwrap()
            .compare,
        None
    );
}

/// GZ28k: the depth image of a comparison is the host's depth format of
/// the same bytes, of the depth aspect and with no swizzle; a texture of
/// another format, a multisampled one, and a colour sample of the same
/// texture keep or refuse by name.
#[test]
fn the_depth_image_of_a_comparison_is_a_host_depth_format() {
    let depth = |dim, arrayed| Image {
        depth: true,
        ..image(dim, arrayed, Class::Float)
    };
    let mut t = texture(shape(8, 8, 1, false), Dimension::D2, 0x21, 4);
    t.swizzle = [0, 0, 0, 5];
    let tree = t.miptree().unwrap();
    let h = host_image(&t, &tree, &depth(1, false)).unwrap();
    assert_eq!(h.format.format, vk::Format::D32_SFLOAT);
    assert_eq!(h.aspect(), vk::ImageAspectFlags::DEPTH);
    assert!(h.identity());
    let colour = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap();
    assert_eq!(colour.format.format, vk::Format::R32_SFLOAT);
    assert_eq!(colour.aspect(), vk::ImageAspectFlags::COLOR);
    // A 1D array, which Mesa lowers to a 2D array.
    let mut a = texture(shape(8, 1, 3, false), Dimension::D1Array, 0x09, 0);
    a.shape.element = Element::pixel(2);
    let tree = a.miptree().unwrap();
    let h = host_image(&a, &tree, &depth(1, true)).unwrap();
    assert_eq!(h.format.format, vk::Format::D16_UNORM);
    assert_eq!(h.view_type, vk::ImageViewType::TYPE_2D_ARRAY);
    // An RGBA8 texture is no depth format.
    let rgba = texture(shape(8, 8, 1, false), Dimension::D2, 0x28, 0);
    let tree = rgba.miptree().unwrap();
    let why = host_image(&rgba, &tree, &depth(1, false)).unwrap_err();
    assert!(why.contains("no depth format"), "{why}");
    let mut ms = texture(shape(8, 8, 1, false), Dimension::D2, 0x21, 4);
    ms.shape.samples = 4;
    let tree = ms.miptree().unwrap();
    let why = host_image(
        &ms,
        &tree,
        &Image {
            ms: true,
            ..depth(1, false)
        },
    )
    .unwrap_err();
    assert!(why.contains("depth comparison of a multisampled"), "{why}");
}

/// GZ28r: a sampler of `Pixel coordinates` is the host's of unnormalised
/// coordinates, in the form Vulkan allows: one filter, the base level, no
/// anisotropy. A wrap past the edge or the border and a comparison, which
/// Vulkan does not allow with it, are refused by name.
#[test]
fn unnormalised_coordinates_are_the_hosts_on_the_base_level() {
    let mut s = sampler();
    s.pixel_coordinates = true;
    s.magnify = Filter::Linear;
    s.minify = Filter::Linear;
    s.max_anisotropy = 4;
    s.wrap = [Wrap::ClampToEdge, Wrap::ClampToBorder, Wrap::Repeat];
    let h = host_sampler(&s, None, Class::Float, None).unwrap();
    assert!(h.unnormalised);
    assert_eq!((h.mag, h.min), (vk::Filter::LINEAR, vk::Filter::LINEAR));
    assert_eq!(h.mipmap, vk::SamplerMipmapMode::NEAREST);
    assert_eq!((h.min_lod, h.max_lod, h.anisotropy), (0.0, 0.0, None));
    assert!(
        !host_sampler(&sampler(), None, Class::Float, None)
            .unwrap()
            .unnormalised
    );
    let mut wrapped = s;
    wrapped.wrap[1] = Wrap::Repeat;
    let why = host_sampler(&wrapped, None, Class::Float, None).unwrap_err();
    assert!(
        why.contains("unnormalised") && why.contains("Repeat"),
        "{why}"
    );
    let mut compared = s;
    compared.compare = Some(0);
    let why = host_sampler(&compared, None, Class::Float, None).unwrap_err();
    assert!(
        why.contains("unnormalised") && why.contains("comparison"),
        "{why}"
    );
}

/// F3 of card #2929: Vulkan allows a sampler of unnormalised coordinates on
/// a 2D view that is not an array. The interface of a translated program
/// says which samplers have another view, and those are refused by name. The
/// programs are Mesa's `smpf r0_r1_r2_r3, ts0, ss1` at `auto_lod`, and the
/// same word with its `dim` (bits 40 to 42) made another.
#[test]
fn a_sampler_of_unnormalised_coordinates_is_refused_on_an_array_a_cube_and_3d() {
    use vmlab_hv_agx::program::from_parts;
    use vmlab_hv_agx::translate::{Bindings, Stage, translate};
    let sampler_of = |dims: &[u8]| {
        let mut code = Vec::new();
        for dim in dims {
            code.extend([0x31, 0x01, 0x40, 0, 0, 0x60 | dim, 0x0f, 0x01]);
        }
        code.extend([0x88, 0x00]);
        let b = Bindings {
            textures: vec![(0, Class::Float)],
            samples: 1,
            ..Bindings::default()
        };
        let program = from_parts(&code, None).unwrap();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        assert_eq!(t.interface.samplers.len(), 1);
        t.interface.samplers[0]
    };
    let mut s = sampler();
    let plain = host_sampler(&s, None, Class::Float, None).unwrap();
    s.pixel_coordinates = true;
    s.wrap = [Wrap::ClampToEdge; 3];
    let pixel = host_sampler(&s, None, Class::Float, None).unwrap();
    let dim = |name: &str| {
        let found = vmlab_hv_agx::isa::DIM.iter().find(|(_, n)| *n == name);
        found.unwrap().0 as u8
    };
    // G523 (card #3046): with the coordinates divided by the module, the same
    // sampler of normalised ones takes every view.
    let divided = vmlab_hv_agx::translate::Sampler {
        divided: true,
        ..sampler_of(&[dim("3d")])
    };
    let h = super::sampling::of_views(pixel, &divided).unwrap();
    assert_eq!(
        h,
        super::sampling::HostSampler {
            unnormalised: false,
            ..pixel
        }
    );
    let flat = sampler_of(&[dim("2d")]);
    assert!(flat.plain_2d);
    check_views(&pixel, flat.plain_2d).unwrap();
    for name in ["2d_array", "cube", "3d"] {
        let other = sampler_of(&[dim(name)]);
        let why = check_views(&pixel, other.plain_2d).unwrap_err();
        assert!(
            why.contains("unnormalised") && why.contains("array"),
            "{why}"
        );
        check_views(&plain, other.plain_2d).unwrap();
    }
}

/// G1182 (card #3196): the samples whose texel the module chooses are those
/// through a sampler whose two filters are nearest, of a view of one level, on
/// the axes whose size is not a power of two. The program samples `ts0` through
/// `ss1`.
#[test]
fn a_nearest_sampler_and_a_view_of_an_odd_size_are_bound_as_such() {
    use super::draw::{SlotDescriptors, nearest};
    use vmlab_hv_agx::translate::{Fold, Nearest};
    let code = [0x31, 0x01, 0x40, 0, 0, 0x62, 0x0f, 0x01, 0x88, 0x00];
    let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
    let of = |s: Sampler, t: Texture| {
        let bytes = encode_texture(&t).try_into().unwrap();
        let mut found = SlotDescriptors::default();
        // The program does not name the slot 7.
        found.textures.extend([(0, bytes), (7, bytes)]);
        nearest(&[(1, s)], &found, &program.clone().into())
    };
    let mut s = sampler();
    let flat = texture(shape(201, 64, 1, false), Dimension::D2, 0x28, 0);
    assert_eq!(of(s, flat), Nearest::default(), "a linear filter");
    s.minify = Filter::Nearest;
    let samplers = vec![(1, [Fold::Repeat, Fold::Edge, Fold::Mirror])];
    let bound = |axes| Nearest {
        samplers: samplers.clone(),
        textures: vec![(0, axes)],
        ..Nearest::default()
    };
    assert_eq!(of(s, flat), bound(1));
    let deep = texture(shape(64, 173, 13, false), Dimension::D3, 0x28, 0);
    assert_eq!(of(s, deep), bound(6));
    // The layers of an array are not an axis.
    let array = texture(shape(64, 64, 13, false), Dimension::D2Array, 0x28, 0);
    assert_eq!(of(s, array), Nearest::default());
    // Of 201 by 173 the level 1 is 100 by 86, and the level 7 is 1 by 1.
    let mut levels = texture(shape(201, 173, 1, true), Dimension::D2, 0x28, 0);
    levels.last_level = 1;
    assert_eq!(of(s, levels), Nearest::default(), "two levels");
    levels.first_level = 1;
    assert_eq!(of(s, levels), bound(3));
    (levels.first_level, levels.last_level) = (7, 7);
    assert_eq!(of(s, levels), Nearest::default());
    // Of texel coordinates the slot alone (G2390), and with the filter of the
    // magnification, which is the one that the host's sampler has.
    s.pixel_coordinates = true;
    let pixel = Nearest {
        pixel: vec![1],
        ..Nearest::default()
    };
    assert_eq!(of(s, flat), pixel);
    s.magnify = Filter::Linear;
    assert_eq!(of(s, flat), Nearest::default());
}

/// G2398 (card #3580): the samplers and textures of the bicubic filter. Each
/// other form of such a sampler is not named, and the host has none for it, so
/// it is refused by name. The program samples `ts0` through `ss1`.
#[test]
fn a_bicubic_sampler_is_the_modules_in_one_form_only() {
    use super::draw::{SlotDescriptors, cubic, cubic_words};
    use super::sampling::{host_sampler, of_texels};
    use vmlab_hv_agx::translate::cubic::Range;
    use vmlab_hv_agx::translate::{Bindings, Cubic, Stage, translate};
    let of = |s: Sampler, t: Texture| {
        let mut found = SlotDescriptors::default();
        let bytes = encode_texture(&t).try_into().unwrap();
        found.textures.insert(0, bytes);
        cubic(&[(1, s)], &[], &found)
    };
    let seen = Sampler {
        magnify: Filter::Bicubic,
        minify: Filter::Bicubic,
        mip: MipFilter::None,
        wrap: [Wrap::ClampToEdge; 3],
        ..sampler()
    };
    let flat = |channels, kind| texture(shape(20, 10, 1, false), Dimension::D2, channels, kind);
    for (channels, kind, range) in [
        (0x28, 0, Some(Range::Unorm)),
        (0x28, 1, Some(Range::Snorm)),
        (0x32, 4, Some(Range::Any)),
        // G2555 and G2563 (card #3640): the packed floats, floats of 32 bits,
        // and the two extended range formats.
        (0x25, 4, Some(Range::Any)),
        (0x27, 4, Some(Range::Any)),
        (0x21, 4, Some(Range::Texel)),
        (0x32, 5, Some(Range::Extended)),
        (0x26, 5, Some(Range::Extended)),
        // Integers.
        (0x28, 2, None),
    ] {
        let want = Cubic {
            samplers: vec![1],
            bound: vec![],
            textures: range.map(|r| (0, r)).into_iter().collect(),
        };
        assert_eq!(of(seen, flat(channels, kind)), want, "{channels:#x} {kind}");
    }
    let array = texture(shape(20, 10, 4, false), Dimension::D2Array, 0x28, 0);
    assert!(of(seen, array).textures.is_empty());
    for other in [
        Sampler {
            minify: Filter::Linear,
            ..seen
        },
        Sampler {
            magnify: Filter::Linear,
            ..seen
        },
        Sampler {
            mip: MipFilter::Linear,
            ..seen
        },
        Sampler {
            pixel_coordinates: true,
            ..seen
        },
        Sampler {
            wrap: [Wrap::MirroredRepeat; 3],
            ..seen
        },
    ] {
        assert_eq!(of(other, flat(0x28, 0)), Cubic::default(), "{other:?}");
        let why = host_sampler(&other, None, Class::Float, None).unwrap_err();
        assert!(why.contains("bicubic"), "{why}");
        // G2470 (card #3597): the refusal says which form it is.
        let fields = format!(
            "magnify {:?}, minify {:?}, mip {:?}, wrap {:?}, pixel coordinates {}",
            other.magnify, other.minify, other.mip, other.wrap, other.pixel_coordinates
        );
        assert!(why.contains(&fields), "{why}");
    }
    // G2470: the same form, of a sampler that a register can name.
    let named = cubic(
        &[],
        &[(0, sampler()), (6, seen)],
        &SlotDescriptors::default(),
    );
    assert_eq!((named.samplers, named.bound), (vec![], vec![6]));
    // G2470 (card #3638): the word of the range of each texture of a table.
    // Only a sample that can be bicubic asks for one.
    let bytes = |channels, kind| encode_texture(&flat(channels, kind)).try_into().unwrap();
    let table = |textures: Vec<[u8; 24]>, tags| super::draw::Table {
        textures,
        tags,
        keys: Vec::new(),
        samplers: Vec::new(),
        pbes: Vec::new(),
    };
    let mixed = [(0x28, 0), (0x28, 1), (0x32, 4), (0x28, 2)].map(|(c, k)| bytes(c, k));
    let mixed = table(mixed.to_vec(), vec![0, 0, 0, 5]);
    assert_eq!(cubic_words(&mixed, &[0]).unwrap(), [0, 1, 2, 0]);
    assert!(cubic_words(&mixed, &[]).unwrap().is_empty());
    let why = cubic_words(&mixed, &[0, 5]).unwrap_err();
    assert!(why.contains("channels 0x28, kind 2"), "{why}");
    assert_eq!(cubic_words(&table(vec![], vec![]), &[0]).unwrap(), [0]);
    let h = host_sampler(&of_texels(seen), None, Class::Float, None).unwrap();
    assert_eq!((h.mag, h.min), (vk::Filter::NEAREST, vk::Filter::NEAREST));

    // `smpf` of a 2D view, of an array, and a gather.
    let module = |dim: u8, gather: bool, textures: Vec<(u32, Range)>| {
        let code = [0x31, 0x01, 0x40, 0, 0, 0x60 | dim, 0x0f, 0x01, 0x88, 0x00];
        let mut program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
        for (name, v) in program.main[0].mods.iter_mut() {
            if gather && *name == "gather" {
                *v = 1;
            }
        }
        let b = Bindings {
            textures: vec![(0, Class::Float)],
            samples: 1,
            cubic: Cubic {
                samplers: vec![1],
                bound: vec![],
                textures,
            },
            ..Bindings::default()
        };
        translate(&program, Stage::Fragment, &b).map_err(|e| e.to_string())
    };
    let named = vec![(0, Range::Unorm)];
    let t = module(2, false, named.clone()).unwrap();
    assert!(t.interface.samplers[0].cubic);
    for (dim, gather, textures) in [
        (3, false, named.clone()),
        (2, true, named),
        (2, false, vec![]),
    ] {
        let why = module(dim, gather, textures).unwrap_err();
        assert!(why.contains("a bicubic sample"), "{why}");
    }
}

/// G41 (card #2918, GPU YC12): a sampler of unnormalised coordinates with
/// a comparison enabled, as Apple's driver writes the samplers of the
/// window server's draws (YC10 run s2, YC12 run kyp2: `Never`, 7), in a
/// program with no sample of a reference is one with no comparison. With
/// such a sample it stays refused.
#[test]
fn a_comparison_that_no_sample_of_the_program_asks_for_is_not_the_samplers() {
    let mut s = sampler();
    s.pixel_coordinates = true;
    s.wrap = [Wrap::ClampToEdge; 3];
    s.compare = Some(7);
    let program = |compares| Interface {
        compares,
        // G2270: a table of computed textures says nothing of a comparison.
        table_images: 1,
        ..Interface::default()
    };
    let used = sampler_of_program(s, &program(false), None);
    assert_eq!(used, Sampler { compare: None, ..s });
    let h = host_sampler(&used, None, Class::Float, None).unwrap();
    assert!(h.unnormalised && h.compare.is_none());
    let used = sampler_of_program(s, &program(true), None);
    assert_eq!(used, s);
    let why = host_sampler(&used, None, Class::Float, None).unwrap_err();
    assert!(why.contains("comparison"), "{why}");
}

/// G3100 (card #3730): the entries of a sampler heap whose coordinates are in
/// texels keep them, also when they carry a comparison (`Never`, 7), and none is
/// taken for the first entry. The normalised entry compares for a program that
/// has a comparing sample, and for no other.
#[test]
fn an_entry_of_the_heap_in_texels_with_a_comparison_is_not_the_first_one() {
    use super::fuzzing::{Scene, TTBS, UVA, VM_SLOT, user_phys};
    use vm_memory::{Bytes, GuestAddress};
    let entry = |texels| {
        super::cmdbuf::by_name("Sampler").pack(&[
            ("Maximum anisotropy", 1),
            ("Pixel coordinates", texels),
            ("Compare func", 7),
            ("Compare enable", 1),
        ])
    };
    let scene = Scene::new();
    let bytes = [entry(0), entry(1)].concat();
    let at = GuestAddress(user_phys(UVA));
    scene.memory.write_slice(&bytes, at).unwrap();
    let mut users = super::uat::UserVm::new(scene.memory.clone(), TTBS);
    users.bind(VM_SLOT).unwrap();
    for compares in [false, true] {
        let i = Interface {
            compares,
            ..Interface::default()
        };
        let heap = super::draw::heap(&mut users, VM_SLOT, UVA, 2, &i, None).unwrap();
        let got: Vec<_> = heap.iter().map(|h| h.unnormalised).collect();
        assert_eq!(got, [false, true]);
        let got: Vec<_> = heap.iter().map(|h| h.compare.is_some()).collect();
        assert_eq!(got, [compares, false]);
    }
}

/// G2270 (card #3571): a program with one comparing sample, through the sampler
/// 2, and a sample without a reference through the sampler 1. The first compares
/// and the second does not; an element of an array compares, as nothing says
/// which sample takes it.
#[test]
fn only_the_sampler_of_the_comparing_sample_compares() {
    use vmlab_hv_agx::program::from_parts;
    use vmlab_hv_agx::translate::{Bindings, Stage, translate};
    let both = [
        // `smpf r0_r1_r2_r3, ts0, ss1, r0, 0, 2d, xyzw, auto_lod`.
        &[0x31, 0x01, 0x40, 0, 0, 0x62, 0x0f, 0x01][..],
        // `smpf r0, ts1, ss2, ^r0, 0, r2, shadow, 2d, x, auto_lod, a`.
        &[0x31, 0x81, 0xc0, 0, 1, 0x62, 0x01, 0x02, 0, 0, 0x04, 0],
        &[0x38, 0, 0x88, 0],
    ]
    .concat();
    let program = from_parts(&both, None).unwrap();
    let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
    assert!(
        text[0].contains("ts0, ss1") && !text[0].contains("shadow"),
        "{text:?}"
    );
    assert!(
        text[1].contains("ts1, ss2") && text[1].contains("shadow"),
        "{text:?}"
    );
    let b = Bindings {
        textures: vec![(0, Class::Float), (1, Class::Float)],
        ..Bindings::default()
    };
    let i = translate(&program, Stage::Fragment, &b).unwrap().interface;
    let mut s = sampler();
    s.compare = Some(7);
    let of = |ss| {
        let of = i.samplers.iter().find(|x| x.slot == ss).unwrap();
        sampler_of_program(s, &i, Some(of)).compare
    };
    assert_eq!((of(1), of(2)), (None, Some(7)));
    assert_eq!(sampler_of_program(s, &i, None).compare, Some(7));
}

#[test]
fn a_batch_of_many_large_textures_is_refused_by_name_at_the_sum() {
    // #1843, N1: each of these textures is under the limit alone; the
    // fourth takes the batch past it.
    let big = 300 << 20;
    let mut held = 0;
    for _ in 0..3 {
        super::sampling::charge_texture_bytes(&mut held, big).unwrap();
    }
    assert_eq!(held, 3 * big);
    let e = super::sampling::charge_texture_bytes(&mut held, big).unwrap_err();
    assert!(
        e.contains("textures of more than 1073741824 bytes in one batch"),
        "{e}"
    );
    assert_eq!(held, 3 * big, "a refusal adds nothing");
    // A size that overflows is refused, not wrapped.
    assert!(super::sampling::charge_texture_bytes(&mut held, u64::MAX).is_err());
    // The limit itself fits.
    let mut held = 0;
    super::sampling::charge_texture_bytes(&mut held, super::sampling::MAX_JOB_TEXTURE_BYTES)
        .unwrap();
}

/// GZ28q: the guest's `Seamful cube maps` reaches the host sampler as
/// `NON_SEAMLESS_CUBE_MAP_EXT`, from the descriptor's bytes; a sampler
/// without it keeps the host's seamless filtering.
#[test]
fn a_seamful_sampler_filters_a_cube_within_one_face() {
    let raw = |seamful| {
        super::cmdbuf::by_name("Sampler").pack(&[
            ("Magnify", 1),
            ("Minify", 1),
            ("Mip filter", 2),
            ("Seamful cube maps", seamful),
        ])
    };
    for (seamful, want) in [
        (0, vk::SamplerCreateFlags::empty()),
        (1, vk::SamplerCreateFlags::NON_SEAMLESS_CUBE_MAP_EXT),
    ] {
        let s = decode_sampler(&raw(seamful)).unwrap();
        for class in [Class::Float, Class::Uint] {
            let h = host_sampler(&s, None, class, None).unwrap();
            assert_eq!(h.non_seamless, seamful == 1);
            assert_eq!(sampler_flags(&h), want);
        }
        // A depth comparison (the `shadow.cube` cases) keeps it too.
        let mut c = s;
        c.compare = Some(1);
        let h = host_sampler(&c, None, Class::Float, None).unwrap();
        assert_eq!(sampler_flags(&h), want);
        assert!(h.compare.is_some());
    }
}

/// GZ31v (S8): Mesa's null texture (`agx_set_null_texture`): one twiddled
/// R8 texel at the zero page, every channel the constant 0, of the
/// descriptor's default dimension, 1D.
fn null_texture() -> Texture {
    let mut s = shape(1, 1, 1, false);
    s.tiling = Tiling::Twiddled;
    s.element = Element::pixel(1);
    let mut t = texture(s, Dimension::D1, 0x00, 0);
    t.swizzle = [5; 4];
    t.address = super::sampling::ZERO_PAGE;
    t
}

#[test]
fn a_null_descriptor_reads_zero_in_any_dimension_and_as_a_multisampled_texture() {
    use super::sampling::null_texture as shaped;
    use super::texture::{decode_texture, encode_texture};
    let null = null_texture();
    // As decoded from what Mesa writes, a 1D null refuses a cube.
    let tree = Miptree::new(null.shape).unwrap();
    assert!(host_image(&null, &tree, &image(3, true, Class::Uint)).is_err());
    let zero = [vk::ComponentSwizzle::ZERO; 4];
    for (dim, arrayed, ms, view, layers) in [
        (1, false, false, vk::ImageViewType::TYPE_2D, 1),
        (1, true, false, vk::ImageViewType::TYPE_2D_ARRAY, 1),
        (2, false, false, vk::ImageViewType::TYPE_3D, 1),
        (3, false, false, vk::ImageViewType::CUBE, 6),
        (3, true, false, vk::ImageViewType::CUBE_ARRAY, 6),
        (1, false, true, vk::ImageViewType::TYPE_2D, 1),
    ] {
        for class in [Class::Float, Class::Uint, Class::Sint] {
            let mut declared = image(dim, arrayed, class);
            declared.ms = ms;
            let t = shaped(&null, &declared).unwrap();
            let tree = t.miptree().unwrap();
            let h = host_image(&t, &tree, &declared)
                .unwrap_or_else(|e| panic!("Dim {dim} arrayed {arrayed} ms {ms}: {e}"));
            assert_eq!((h.view_type, h.layers), (view, layers));
            assert_eq!(h.samples > 1, ms);
            assert_eq!(h.components, zero);
            // The texels lie in the zero page, which the driver binds.
            assert_eq!(t.address, super::sampling::ZERO_PAGE);
            assert!(tree.size <= super::miptree::PAGE, "{}", tree.size);
            // The descriptor written again decodes to the same texture,
            // which keys the texture cache by its shape.
            assert_eq!(decode_texture(&encode_texture(&t)).unwrap(), t);
        }
    }
    // A texture at another address, or with a channel that is not the
    // constant 0, is not a null descriptor.
    let declared = image(3, false, Class::Float);
    let mut other = null;
    other.address = 0x15_0000_0000;
    assert_eq!(shaped(&other, &declared), None);
    let mut other = null;
    other.swizzle = [0, 5, 5, 5];
    assert_eq!(shaped(&other, &declared), None);
}

/// G2068 (card #3484), mark TR: the null texture of 27.3.1, image mode 2 at an
/// address of the guest, has a 2D descriptor also where the kernel samples a 3D
/// image. It reads 0 in the shape that the program declares. The same
/// descriptor without the mode is an ordinary 2D texture and stays refused.
#[test]
fn a_null_texture_of_mode_2_reads_zero_in_the_dimension_the_program_samples() {
    use super::draw::null_shaped;
    let mut null = null_texture();
    null.dimension = Dimension::D2;
    null.address = 0x15_0001_0000;
    let mut raw = [0u8; super::texture::TEXTURE_SIZE];
    raw.copy_from_slice(&super::texture::encode_texture(&null));
    let plain = raw;
    super::cmdbuf::set_bits(&mut raw, 104, 2, 2);
    for (dim, arrayed, view) in [
        (1, false, vk::ImageViewType::TYPE_2D),
        (1, true, vk::ImageViewType::TYPE_2D_ARRAY),
        (2, false, vk::ImageViewType::TYPE_3D),
    ] {
        let declared = image(dim, arrayed, Class::Float);
        let (_, t) = null_shaped(raw, &declared).unwrap();
        let tree = t.miptree().unwrap();
        let h = host_image(&t, &tree, &declared).unwrap();
        assert_eq!(h.view_type, view);
        assert_eq!(h.components, [vk::ComponentSwizzle::ZERO; 4]);
        assert_eq!(t.address, null.address);
        assert!(tree.size <= super::miptree::PAGE);
    }
    let three = image(2, false, Class::Float);
    let (_, t) = null_shaped(plain, &three).unwrap();
    let e = host_image(&t, &t.miptree().unwrap(), &three).unwrap_err();
    assert!(e.contains("dimension D2 sampled"), "{e}");
}

/// GZ33i (C10 of GZ33d): on the software Vulkan a sampled texture of one
/// or two 8-bit unorm channels, the planes of an 8-bit Y'CbCr image, is a
/// host image of 16-bit unorm channels of the same values: each byte `v`
/// is `v * 257`, and `v / 255` and `v * 257 / 65535` are one value for
/// every `v`. The widened host form keeps the levels in their order, each
/// at twice its offset, and every other texture is as it was: sRGB, snorm,
/// four channels, a multisampled texture and a depth comparison's image.
#[test]
fn an_8_bit_unorm_texture_of_one_or_two_channels_widens_to_16_bits_of_the_same_values() {
    use super::sampling::{widen_unorm8, widened_unorm8};
    for v in 0..=255u8 {
        let wide = u16::from_le_bytes(widen_unorm8(&[v]).try_into().unwrap());
        assert_eq!(wide, u16::from(v) * 257);
        assert_eq!(f64::from(v) / 255.0, f64::from(wide) / 65535.0, "{v}");
    }
    assert_eq!(widen_unorm8(&[1, 254]), [1, 1, 254, 254]);
    let element = |bytes: u32| {
        let mut s = shape(32, 16, 1, true);
        s.element = Element::pixel(bytes);
        s
    };
    for (channels, bytes, wide, n) in [
        (0x00, 1, vk::Format::R16_UNORM, 1u8),
        (0x0a, 2, vk::Format::R16G16_UNORM, 2),
    ] {
        let mut t = texture(element(bytes), Dimension::D2, channels, 0);
        t.last_level = 5;
        let tree = Miptree::new(t.shape).unwrap();
        let h = host_image(&t, &tree, &image(1, false, Class::Float)).unwrap();
        assert_eq!(h.format.decoded, None);
        let w = widened_unorm8(h);
        assert_eq!(w.format.format, wide);
        assert_eq!(w.format.decoded, Some(Decoded::Unorm8(n)));
        assert_eq!(w.format.decoded.unwrap().pixel_bytes(), 2 * bytes as usize);
        assert_eq!(w.format.chans, h.format.chans, "the border is the memory's");
        assert_eq!(
            (w.extent, w.levels, w.components),
            (h.extent, h.levels, h.components)
        );
        let (narrow, widened) = (
            super::sampling::copies(&tree, &h),
            super::sampling::copies(&tree, &w),
        );
        assert_eq!(narrow.len(), widened.len());
        for (a, b) in narrow.iter().zip(&widened) {
            assert_eq!(b.offset, 2 * a.offset);
            assert_eq!((b.level, b.extent, b.layers), (a.level, a.extent, a.layers));
        }
    }
    // Not widened.
    let kept = |channels: u64, kind: u64, srgb: bool, bytes: u32| {
        let mut t = texture(element(bytes), Dimension::D2, channels, kind);
        t.srgb = srgb;
        let tree = Miptree::new(t.shape).unwrap();
        let class = if kind == 2 { Class::Uint } else { Class::Float };
        let h = host_image(&t, &tree, &image(1, false, class)).unwrap();
        assert_eq!(widened_unorm8(h), h, "{channels:#x} {kind} {srgb}");
    };
    kept(0x00, 0, true, 1);
    kept(0x00, 1, false, 1);
    kept(0x00, 2, false, 1);
    kept(0x0a, 1, false, 2);
    kept(0x28, 0, false, 4);
    kept(0x09, 0, false, 2);
}

/// G52 (card #2943), mark TR: each pixel of an image of two planes takes
/// its own byte of the first and the pair of its 2 by 2 square of the
/// second. The bytes are our own.
#[test]
fn two_planes_join_to_one_pixel_of_three_channels_and_one() {
    let first = [1, 2, 3, 4, 5, 6, 7, 8];
    let second = [10, 20, 30, 40];
    let planes = super::texture::YCbCr::Planes;
    let got = super::sampling::join_planes(&[&first[..], &second].concat(), 4, planes);
    let want: Vec<u8> = [
        [1, 10, 20, 255],
        [2, 10, 20, 255],
        [3, 30, 40, 255],
        [4, 30, 40, 255],
        [5, 10, 20, 255],
        [6, 10, 20, 255],
        [7, 30, 40, 255],
        [8, 30, 40, 255],
    ]
    .concat();
    assert_eq!(got, want);
}

/// G2399 (card #3580), mark TR: the same join of channels of ten bits, the high
/// ones of 16-bit words. The words are our own; their low six bits add nothing.
#[test]
fn two_planes_of_ten_bits_join_to_channels_of_16_bits() {
    let words = |v: &[u16]| -> Vec<u8> { v.iter().flat_map(|w| w.to_le_bytes()).collect() };
    let host = words(&[
        0,
        1023 << 6,
        512 << 6,
        1 << 6 | 0x3f,
        4 << 6,
        5 << 6,
        6 << 6,
        7 << 6,
        // The second plane.
        10 << 6,
        20 << 6,
        30 << 6,
        40 << 6,
    ]);
    let got = super::sampling::join_ten_bit_planes(&host, 4, super::texture::YCbCr::Planes);
    let rows = [[0, 1023, 512, 1], [4, 5, 6, 7]];
    let mut want = Vec::new();
    for row in rows {
        for (x, y) in row.into_iter().enumerate() {
            let [u, v] = [[10, 20], [30, 40]][x / 2];
            for c in [y, u, v, 1023] {
                want.push((f64::from(c) / 1023.0 * 65535.0).round() as u16);
            }
        }
    }
    assert_eq!(got, words(&want));
}

/// G2403 (card #3597): the RGB of ten-bit YCbCr of BT.709 in video range, as its
/// public text defines it, from 0 to 1.
pub(super) fn bt709(y: f64, cb: f64, cr: f64) -> [f64; 3] {
    let (y, cb, cr) = ((y - 64.) / 876., (cb - 512.) / 896., (cr - 512.) / 896.);
    let (red, blue) = (y + 2. * (1. - 0.2126) * cr, y + 2. * (1. - 0.0722) * cb);
    let green = (y - 0.2126 * red - 0.0722 * blue) / 0.7152;
    [red, green, blue].map(|c| c.clamp(0., 1.))
}

/// G2403 (card #3597), mark TR: the join of ten bits with the conversion of
/// BT.709 in video range. Black, white, a red, a green and a blue of 3/4, and
/// values past the range, against the public definition, and the chroma between
/// two pixels of the second plane.
#[test]
fn two_planes_of_ten_bits_join_to_rgb_of_bt709() {
    use super::texture::YCbCr::Video709;
    let join = |words: &[u16], width| -> Vec<u16> {
        let host: Vec<u8> = words.iter().flat_map(|w| (w << 6).to_le_bytes()).collect();
        let out = super::sampling::join_ten_bit_planes(&host, width, Video709);
        let halves = out.as_chunks::<2>().0.iter();
        halves.map(|c| u16::from_le_bytes(*c)).collect()
    };
    let near = |got: &[u16], want: [f64; 3], what: &str| {
        for (got, want) in got.iter().zip(want) {
            let off = (f64::from(*got) - want * 65535.0).abs();
            assert!(off <= 1.0, "{what}: {got} for {}", want * 65535.0);
        }
        assert_eq!(got[3], 0xffff, "{what}");
    };
    for [y, cb, cr] in [
        [64, 512, 512],
        [940, 512, 512],
        [204, 435, 848],
        [534, 253, 207],
        [111, 848, 481],
        [29, 512, 512],
        [1010, 512, 512],
    ] {
        let got = join(&[y, y, y, y, cb, cr], 2);
        assert_eq!(got[..4], got[12..], "each pixel of the square");
        let want = bt709(y.into(), cb.into(), cr.into());
        near(&got[..4], want, &format!("{y} {cb} {cr}"));
    }
    // A Cr of 512 to 612 along a row: at 0, 1/4, 3/4 and 1 of the way.
    let mut words = vec![500; 16];
    words.extend([512, 512, 512, 612, 512, 512, 512, 612]);
    let got = join(&words, 4);
    for (x, cr) in [512., 537., 587., 612.].into_iter().enumerate() {
        near(
            &got[x * 4..][..4],
            bt709(500., 512., cr),
            &format!("at {x}"),
        );
    }
}

/// G1975 (card #3444), mark TR: with a second plane of the size of the first
/// each pixel takes its own pair, and a conversion gives the RGB of the three.
#[test]
fn two_planes_of_one_size_join_pixel_by_pixel() {
    use super::sampling::join_full_planes;
    use super::texture::YCbCr::{Full, Planes};
    let got = join_full_planes(&[1, 2, 3, 10, 20, 30, 40, 50, 60], Planes);
    assert_eq!(got, [1, 10, 20, 255, 2, 30, 40, 255, 3, 50, 60, 255]);
    let got = join_full_planes(&[76, 255, 85, 255, 128, 128], Full);
    assert_eq!(got, [254, 0, 0, 255, 255, 255, 255, 255]);
}

/// G2671 (card #3645): the join and the split of two planes convert many pixels
/// at once, and give each pixel what its definition gives: the nearest number to
/// the float, halves away from zero. Every luma with a grid of chromas, every
/// colour of a grid, and every count of pixels up to two blocks and a rest.
#[test]
fn many_pixels_at_once_are_converted_as_one_alone() {
    use super::sampling::{join_full, split_full_planes};
    use super::texture::YCbCr::{Full, Planes, Video, Video709};
    let mut seed = 1u32;
    let mut noise = |count: usize| -> Vec<u8> {
        let mut next = || {
            seed = seed.wrapping_mul(0x41c6_4e6d).wrapping_add(12345);
            (seed >> 16) as u8
        };
        (0..count).map(|_| next()).collect()
    };
    for ycbcr in [Planes, Full, Video, Video709] {
        // One pixel alone goes the way of the rest behind the blocks.
        let one = |y: u8, c: &[u8]| {
            let mut out = [0; 4];
            join_full(&[y], c, ycbcr, &mut out);
            out
        };
        for count in (0..40).chain([4096]) {
            let (first, second) = (noise(count), noise(2 * count));
            let mut out = vec![0; 4 * count];
            join_full(&first, &second, ycbcr, &mut out);
            for (n, got) in out.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(*got, one(first[n], &second[2 * n..2 * n + 2]), "{ycbcr:?}");
            }
            let (firsts, seconds) = split_full_planes(&out, ycbcr);
            assert_eq!((firsts.len(), seconds.len()), (count, 2 * count));
            for (n, texel) in out.as_chunks::<4>().0.iter().enumerate() {
                let (y, c) = split_full_planes(texel, ycbcr);
                assert_eq!((firsts[n], &seconds[2 * n..2 * n + 2]), (y[0], &c[..]));
            }
        }
    }
    // The definition of BT.601 in full range, with the library's rounding.
    for y in 0..=255u8 {
        for cb in (0..=255u8).step_by(5) {
            for cr in (0..=255u8).step_by(5) {
                let [l, b, r] = [y, cb, cr].map(f32::from);
                let (b, r) = (b - 128.0, r - 128.0);
                let green = l - (0.114 * 1.772 * b + 0.299 * 1.402 * r) / 0.587;
                let want = [l + 1.402 * r, green, l + 1.772 * b].map(|c| c.round() as u8);
                let mut got = [0; 4];
                join_full(&[y], &[cb, cr], Full, &mut got);
                assert_eq!(got[..3], want, "{y} {cb} {cr}");
            }
        }
    }
}

/// G468 (card #3027), mark TR: the same join with a conversion gives RGB.
/// Black, white and red by the public definition of BT.601 in both ranges,
/// and a pixel of our own picture `yuv_two_plane`, for which a real M1 has
/// 0.41, 0.01 and 0.
#[test]
fn two_planes_join_to_rgb_by_the_conversion_of_their_descriptor() {
    use super::texture::YCbCr::{Full, Video};
    let rgb = |ycbcr, [y, cb, cr]: [u8; 3]| {
        let got = super::sampling::join_planes(&[y, y, y, y, cb, cr], 2, ycbcr);
        assert_eq!(got[..4], got[12..], "each pixel of the square");
        [got[0], got[1], got[2], got[3]]
    };
    for (ycbcr, planes, want) in [
        (Full, [0, 128, 128], [0, 0, 0]),
        (Full, [255, 128, 128], [255, 255, 255]),
        (Full, [76, 85, 255], [254, 0, 0]),
        (Video, [16, 128, 128], [0, 0, 0]),
        (Video, [235, 128, 128], [255, 255, 255]),
        (Video, [81, 90, 240], [254, 0, 0]),
        (Video, [36, 77, 179], [105, 2, 0]),
    ] {
        let got = rgb(ycbcr, planes);
        assert_eq!(got[..3], want, "{ycbcr:?} {planes:?}");
        assert_eq!(got[3], 255);
    }
    // The chroma between two pixels of the second plane: grey to a Cr of 228
    // along a row, and Cb of 28 along a column, at 0, 1/4, 3/4 and 1.
    let y = [100; 16];
    let across = [128, 128, 128, 228, 128, 128, 128, 228];
    let down = [128, 128, 128, 128, 28, 128, 28, 128];
    let join = |uv: [u8; 8]| super::sampling::join_planes(&[&y[..], &uv].concat(), 4, Full);
    let (row, column) = (join(across), join(down));
    assert_eq!([0, 1, 2, 3].map(|x| row[x * 4]), [100, 135, 205, 240]);
    assert_eq!([0, 1, 2, 3].map(|y| column[y * 16 + 2]), [100, 56, 0, 0]);
}

/// G2064 (card #3484), mark TR: a shader of 27.3.1 samples textures of two
/// classes, and its sampler of a border samples those of one. The fixed border
/// is of that class. A sampler for textures of both is refused by name.
#[test]
fn a_border_is_of_the_class_of_the_textures_its_sampler_samples() {
    use super::draw::{SlotDescriptors, sampled};
    use super::fuzzing::{self, Scene};
    let scene = Scene::new();
    let mut users = super::uat::UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let one = |kind| {
        let t = texture(shape(8, 8, 1, false), Dimension::D2, 0x28, kind);
        <[u8; super::texture::TEXTURE_SIZE]>::try_from(encode_texture(&t).as_slice()).unwrap()
    };
    let border = super::cmdbuf::by_name("Sampler").pack(&[
        ("Maximum LOD", 0),
        ("Maximum anisotropy", 1),
        ("Wrap S", 3),
        ("Wrap T", 3),
    ]);
    let found = SlotDescriptors {
        textures: [(0, one(0)), (1, one(2))].into(),
        samplers: [(0, border.as_slice().try_into().unwrap())].into(),
        ..SlotDescriptors::default()
    };
    let mut run = |class| {
        let of = |slot, class| Image {
            slot,
            binding: slot,
            ..image(vmlab_hv_agx::spirv::num::DIM_2D, false, class)
        };
        let i = Interface {
            textures: vec![of(0, Class::Float), of(1, Class::Uint)],
            samplers: vec![vmlab_hv_agx::translate::Sampler {
                slot: 0,
                binding: 128,
                plain_2d: true,
                divided: false,
                cubic: false,
                class,
                compares: false,
            }],
            ..Interface::default()
        };
        let list = super::target::UscList::default();
        let slot = fuzzing::VM_SLOT;
        sampled(&mut users, slot, &list, &i, &found, false, 0, "it")
            .map(|s| s.samplers[0].sampler.border)
    };
    use vk::BorderColor;
    let fixed = |b| Ok(HostBorder::Fixed(b));
    let float = run(Some(Class::Float));
    assert_eq!(float, fixed(BorderColor::FLOAT_TRANSPARENT_BLACK));
    let int = run(Some(Class::Uint));
    assert_eq!(int, fixed(BorderColor::INT_TRANSPARENT_BLACK));
    let why = run(None).unwrap_err();
    assert!(why.contains("more than one class"), "{why}");
}
