//! The Rust model of the conversions of `texel.rs` at values the formats'
//! specifications fix, and the place of a texel in a small layout.

use super::*;

fn chans(kind: ChannelKind, bits: &[(u32, u32)]) -> Encoding {
    let mut out = [None; 4];
    for (i, (b, s)) in bits.iter().enumerate() {
        out[i] = Some(Channel {
            kind,
            bits: *b,
            shift: *s,
        });
    }
    Encoding::Channels(out)
}

fn format(bytes: u32, encoding: Encoding, srgb: bool) -> TexelFormat {
    TexelFormat {
        bytes,
        encoding,
        srgb,
        store_swizzle: [0, 1, 2, 3],
        toward_zero: false,
        load_swizzle: [0, 1, 2, 3],
    }
}

fn f(v: [f32; 4]) -> [u32; 4] {
    v.map(f32::to_bits)
}

#[test]
fn unorm_rounds_to_the_nearest_even_and_clamps() {
    let rgba8 = format(
        4,
        chans(ChannelKind::Unorm, &[(8, 0), (8, 8), (8, 16), (8, 24)]),
        false,
    );
    rgba8.check().unwrap();
    // 0.5 * 255 = 127.5 rounds to 128; -1 and NaN clamp to 0, 2 to 255.
    assert_eq!(rgba8.encode(f([0.5, -1.0, f32::NAN, 2.0]))[0], 0xff00_0080);
    let back = rgba8.decode([0xff00_0080, 0, 0, 0]);
    assert_eq!(f32::from_bits(back[0]), 128.0 / 255.0);
    assert_eq!(f32::from_bits(back[3]), 1.0);
}

/// Stop G282 (card #2997): the 64-bit extended range format by the numbers
/// of its public documentation, 384 for 0, 639 for a half and 894 for 1,
/// each above six zeros: the colour keeps what is outside 0 to 1, the alpha
/// does not.
#[test]
fn the_extended_range_format_has_its_documented_numbers() {
    let channel = |kind, m: u32| {
        Some(Channel {
            kind,
            bits: 10,
            shift: 16 * m + 6,
        })
    };
    let colour = |m| channel(ChannelKind::Extended, m);
    let alpha = channel(ChannelKind::ExtendedAlpha, 3);
    let xr = format(
        8,
        Encoding::Channels([colour(0), colour(1), colour(2), alpha]),
        false,
    );
    xr.check().unwrap();
    assert_eq!(xr.class(), Class::Float);
    let words = |n: [u32; 4]| [n[0] << 6 | n[1] << 22, n[2] << 6 | n[3] << 22, 0, 0];
    assert_eq!(
        xr.encode(f([0.0, 0.5, 1.0, 1.25])),
        words([384, 639, 894, 894])
    );
    assert_eq!(
        xr.encode(f([-0.5, 9.0, f32::NAN, -0.5])),
        words([129, 1023, 0, 384])
    );
    assert_eq!(
        xr.decode(words([384, 639, 894, 1023])),
        f([0.0, 0.5, 1.0, 1.0])
    );
    for n in 0..1024 {
        let there = words([n, 1023 - n, n ^ 0x155, n.clamp(384, 894)]);
        assert_eq!(xr.encode(xr.decode(there)), there, "{n}");
    }
    let wide = format(8, chans(ChannelKind::Extended, &[(16, 0)]), false);
    assert!(wide.check().unwrap_err().contains("16 bits"));
}

#[test]
fn srgb_follows_the_curve_on_the_colour_channels_only() {
    let srgb = format(
        4,
        chans(ChannelKind::Unorm, &[(8, 0), (8, 8), (8, 16), (8, 24)]),
        true,
    );
    srgb.check().unwrap();
    // Linear 0.5 is sRGB 0.7354, 187.5 of 255: 188. Alpha stays linear.
    let w = srgb.encode(f([0.5, 0.0, 1.0, 0.5]))[0];
    assert_eq!(w, 0x80ff_00bc);
    let back = srgb.decode([w, 0, 0, 0]);
    assert!((f32::from_bits(back[0]) - 0.5).abs() < 0.003);
    assert!((f32::from_bits(back[2]) - 1.0).abs() < 1.0e-6);
}

#[test]
fn the_packed_16_bit_formats_put_red_in_the_low_bits() {
    let rgb565 = format(
        2,
        chans(ChannelKind::Unorm, &[(5, 0), (6, 5), (5, 11)]),
        false,
    );
    rgb565.check().unwrap();
    assert_eq!(rgb565.encode(f([1.0, 0.0, 1.0, 0.0]))[0], 0xf81f);
    assert_eq!(rgb565.encode(f([0.0, 1.0, 0.0, 0.0]))[0], 0x07e0);
    let rgba4 = format(
        2,
        chans(ChannelKind::Unorm, &[(4, 0), (4, 4), (4, 8), (4, 12)]),
        false,
    );
    assert_eq!(rgba4.encode(f([1.0, 0.0, 0.2, 1.0]))[0], 0xf30f);
}

#[test]
fn the_packed_floats_agree_with_their_extensions() {
    let r11 = format(4, Encoding::Rg11B10F, false);
    r11.check().unwrap();
    // 1.0 is exponent 15, mantissa 0, in both widths.
    assert_eq!(
        r11.encode(f([1.0, 1.0, 1.0, 0.0]))[0],
        0x3c0 | 0x3c0 << 11 | 0x1e0 << 22
    );
    // Negative values are 0, past the largest finite is the largest finite.
    assert_eq!(r11.encode(f([-3.0, 1.0e6, 0.0, 0.0]))[0], 0x7bf << 11);
    assert_eq!(r11.encode(f([f32::INFINITY, 0.0, 0.0, 0.0]))[0], 0x7c0);
    let back = r11.decode([0x3c0 | 0x3c0 << 11 | 0x1e0 << 22, 0, 0, 0]);
    assert_eq!(&back[..3], &f([1.0, 1.0, 1.0, 0.0])[..3]);

    let e5 = format(4, Encoding::Rgb9E5, false);
    // (1, 1, 1): exponent 16 (bias 15, one more for the mantissa's point),
    // each mantissa 256.
    let w = e5.encode(f([1.0, 1.0, 1.0, 0.0]))[0];
    assert_eq!(w, 256 | 256 << 9 | 256 << 18 | 16 << 27);
    assert_eq!(&e5.decode([w, 0, 0, 0])[..3], &f([1.0, 1.0, 1.0, 0.0])[..3]);
    // A mantissa that rounds up to 512 takes the next exponent.
    let w = e5.encode(f([1.999, 0.0, 0.5, 0.0]))[0];
    assert_eq!(w >> 27, 17);
    assert_eq!(w & 0x1ff, 256);
    // The largest value, and what is past it.
    let w = e5.encode(f([1.0e9, 0.0, 0.0, 0.0]))[0];
    assert_eq!(f32::from_bits(e5.decode([w, 0, 0, 0])[0]), 65408.0);
}

/// GZ31c: Mesa's meta copy moves every format of 10, 10, 10 and 2 bits,
/// its uint and sint ones too, through `rgb10a2`'s unorm conversion
/// (`canonical_format_pipe`): a load and a store give each word back.
#[test]
fn rgb10a2_gives_every_word_back_through_its_floats() {
    let f = TexelFormat::isa_packed("rgb10a2").unwrap();
    f.check().unwrap();
    assert_eq!(f.class(), Class::Float);
    for v in 0..1024u32 {
        let w = v | (1023 - v) << 10 | (v * 7 % 1024) << 20 | (v % 4) << 30;
        assert_eq!(f.encode(f.decode([w, 0, 0, 0]))[0], w, "{w:#x}");
    }
}

/// GZ28l: Mesa's PBE of a one-channel image names channel 0 for every
/// component (`pack_pbe` sets red's and leaves the others at 0), and of a
/// two-channel image channel 0 for blue and alpha: a channel takes the
/// first component that names it, whatever the later ones hold.
#[test]
fn a_channel_named_by_several_components_takes_the_first() {
    let mut r32 = format(4, chans(ChannelKind::Uint, &[(32, 0)]), false);
    r32.store_swizzle = [0, 0, 0, 0];
    r32.check().unwrap();
    assert_eq!(r32.encode([0, 7, 9, 0x1000_0002])[0], 0);
    assert_eq!(r32.encode([5, 0, 0, 0])[0], 5);
    let mut rg16 = format(4, chans(ChannelKind::Uint, &[(16, 0), (16, 16)]), false);
    rg16.store_swizzle = [0, 1, 0, 0];
    rg16.check().unwrap();
    assert_eq!(rg16.encode([1, 2, 0xffff, 0xffff])[0], 0x0002_0001);
    // A permutation is kept: BGRA's swizzle.
    let mut bgra = format(
        4,
        chans(ChannelKind::Uint, &[(8, 0), (8, 8), (8, 16), (8, 24)]),
        false,
    );
    bgra.store_swizzle = [2, 1, 0, 3];
    assert_eq!(bgra.encode([1, 2, 3, 4])[0], 0x0401_0203);
}

#[test]
fn integer_and_snorm_channels_truncate_and_extend() {
    let rg16i = format(4, chans(ChannelKind::Sint, &[(16, 0), (16, 16)]), false);
    rg16i.check().unwrap();
    let w = rg16i.encode([(-2i32) as u32, 0x1_0005, 0, 0])[0];
    assert_eq!(w, 0x0005_fffe);
    assert_eq!(rg16i.decode([w, 0, 0, 0])[0], (-2i32) as u32);
    let snorm = format(1, chans(ChannelKind::Snorm, &[(8, 0)]), false);
    assert_eq!(snorm.encode(f([-1.0, 0.0, 0.0, 0.0]))[0], 0x81);
    assert_eq!(f32::from_bits(snorm.decode([0x80, 0, 0, 0])[0]), -1.0);
}

#[test]
fn a_load_swizzle_reads_constants_and_absent_channels() {
    let mut r32 = format(4, chans(ChannelKind::Uint, &[(32, 0)]), false);
    r32.load_swizzle = [0, SWIZZLE_ZERO, SWIZZLE_ZERO, SWIZZLE_ONE];
    assert_eq!(r32.decode([7, 0, 0, 0]), [7, 0, 0, 1]);
    r32.load_swizzle = [0, 1, 2, 3];
    assert_eq!(r32.decode([7, 0, 0, 0]), [7, 0, 0, 1]);
}

#[test]
fn refused_formats_are_named() {
    let f3 = format(4, chans(ChannelKind::Float, &[(8, 0)]), false);
    assert!(f3.check().unwrap_err().contains("float channel"));
    let wide = format(2, chans(ChannelKind::Uint, &[(16, 8)]), false);
    assert!(wide.check().unwrap_err().contains("channel of 16 bits"));
    let srgb16 = format(2, chans(ChannelKind::Unorm, &[(16, 0)]), true);
    assert!(srgb16.check().is_err());
}

#[test]
fn a_tiled_texel_is_morton_ordered_inside_its_tile() {
    let l = TexelLayout {
        base: 0,
        layer_stride: 0x10000,
        bytes: 4,
        width: 100,
        height: 100,
        layers: 2,
        tiling: TexelTiling::Tiled {
            tile: (64, 64),
            across: 2,
        },
        samples: 1,
    };
    assert_eq!(l.offset(1, 0, 0), 4);
    assert_eq!(l.offset(0, 1, 0), 8);
    assert_eq!(l.offset(3, 3, 0), 60);
    assert_eq!(l.offset(64, 0, 0), 64 * 64 * 4);
    assert_eq!(l.offset(0, 64, 1), 0x10000 + 2 * 64 * 64 * 4);
    let lin = TexelLayout {
        tiling: TexelTiling::Linear { stride: 512 },
        ..l
    };
    assert_eq!(lin.offset(3, 2, 1), 0x10000 + 1024 + 12);
}

/// GZ26b2e: a multisampled image's pixel is its samples side by side,
/// sample 0 first; the tile counts pixels, each of all its samples.
#[test]
fn a_sample_of_a_multisampled_texel_follows_the_samples_before_it() {
    let l = TexelLayout {
        base: 0,
        layer_stride: 0x40000,
        bytes: 16,
        width: 100,
        height: 70,
        layers: 1,
        tiling: TexelTiling::Tiled {
            tile: (16, 16),
            across: 7,
        },
        samples: 4,
    };
    l.check().unwrap();
    // The byte `gs3-vk samples32` reads sample `s` of pixel (x, y) at.
    let want = |x: u32, y: u32, s: u32| {
        let tile = u64::from((y / 16) * 7 + x / 16);
        let inside = spread(x % 16) | spread(y % 16) << 1;
        (tile * 256 + inside) * 64 + u64::from(s) * 16
    };
    for (x, y) in [
        (0, 0),
        (1, 0),
        (0, 1),
        (15, 15),
        (16, 0),
        (99, 69),
        (37, 52),
    ] {
        for s in 0..4 {
            assert_eq!(l.sample_offset(x, y, 0, s), want(x, y, s), "({x}, {y}) {s}");
        }
        assert_eq!(l.offset(x, y, 0), want(x, y, 0));
    }
    let lin = TexelLayout {
        tiling: TexelTiling::Linear { stride: 6400 },
        ..l
    };
    assert!(lin.check().unwrap_err().contains("linear"));
    let three = TexelLayout { samples: 3, ..l };
    assert!(three.check().unwrap_err().contains("3 samples"));
}

/// GZ28m (F17): Mesa's `pack_pbe` names the store swizzle of a component
/// only for the format's channels and leaves the rest 0, so the PBE of an
/// `R32` float image has the swizzle `[0, 0, 0, 0]`. A channel takes the
/// first component that names it: the red one reaches channel 0 and the
/// others, whose swizzle also names it, do not overwrite it. A two-channel
/// format and BGRA keep their order.
#[test]
fn a_store_keeps_only_the_components_of_the_formats_channels() {
    let mut r32f = format(4, chans(ChannelKind::Float, &[(32, 0)]), false);
    r32f.store_swizzle = [0, 0, 0, 0];
    assert_eq!(r32f.encode(f([0.25, 0.0, 0.0, 1.0]))[0], 0.25f32.to_bits());
    let mut rg16 = format(4, chans(ChannelKind::Uint, &[(16, 0), (16, 16)]), false);
    rg16.store_swizzle = [0, 1, 0, 0];
    assert_eq!(rg16.encode([3, 5, 7, 9])[0], 3 | 5 << 16);
    let mut gr16 = rg16;
    gr16.store_swizzle = [1, 0, 0, 0];
    assert_eq!(gr16.encode([3, 5, 7, 9])[0], 5 | 3 << 16);
    let mut bgra8 = format(
        4,
        chans(ChannelKind::Uint, &[(8, 0), (8, 8), (8, 16), (8, 24)]),
        false,
    );
    bgra8.store_swizzle = [2, 1, 0, 3];
    assert_eq!(
        bgra8.encode([1, 2, 3, 4])[0],
        3 | 2 << 8 | 1 << 16 | 4 << 24
    );
}

/// GZ28o (N1 of #1969): the store swizzle of a one-channel format checked
/// against `pack_pbe`. Its loop names the components of the format's count
/// of channels, so the PBE of every one-channel format is `[0, 0, 0, 0]`,
/// an alpha-only one's too (its component 0 is a constant and names no
/// channel), which the device inverts to `[0, 4, 4, 4]`: channel 0 takes
/// red. A PBE whose channel 0 takes alpha, `[3, 0, 0, 0]`, inverts to
/// `[1, 4, 4, 0]` (red to channel 1, which the format lacks, alpha to
/// channel 0), and the alpha is stored, not dropped for being past the
/// format's count of channels.
#[test]
fn a_one_channel_store_takes_the_component_its_channel_names() {
    let mut a8 = format(1, chans(ChannelKind::Unorm, &[(8, 0)]), false);
    a8.check().unwrap();
    a8.store_swizzle = [0, 4, 4, 4];
    assert_eq!(a8.encode(f([1.0, 0.0, 0.0, 0.5]))[0], 255);
    a8.store_swizzle = [1, 4, 4, 0];
    assert_eq!(a8.encode(f([1.0, 0.0, 0.0, 0.5]))[0], 128);
    let mut r32ui = format(4, chans(ChannelKind::Uint, &[(32, 0)]), false);
    r32ui.store_swizzle = [1, 4, 4, 0];
    assert_eq!(r32ui.encode([7, 8, 9, 10])[0], 10);
    r32ui.store_swizzle = [4, 4, 4, 4];
    assert_eq!(r32ui.encode([7, 8, 9, 10])[0], 0, "no component is stored");
}

/// GZ31e: the encode of the 11-bit and 10-bit unsigned floats is exact on
/// every value of the format, so a copy of a texel's bits through floats
/// (Mesa's copy of an image into R11G11B10) gives the bits back: every
/// pattern of both widths, denormals and NaNs included (GZ33a: a NaN keeps
/// its payload, signalling or quiet, as RADV's copy does), and the
/// rounding is once, to the nearest even.
#[test]
fn every_value_of_the_packed_float_round_trips_bit_for_bit() {
    let r11 = format(4, Encoding::Rg11B10F, false);
    for (bits, shift, width) in [(11u32, 0u32, 11u32), (11, 11, 11), (10, 22, 10)] {
        let mb = width - 5;
        for p in 0..(1u32 << bits) {
            let mut word = [0u32; 4];
            word[0] = p << shift;
            let value = r11.decode(word)[(shift / 11) as usize];
            let nan = p >> mb == 0x1f && p & ((1 << mb) - 1) != 0;
            if !nan {
                // Every value but a NaN is the half float's of the bits.
                let half = crate::exec::f16_to_f32((p << (10 - mb)) as u16);
                assert_eq!(value, half.to_bits(), "{width}-bit pattern {p:#x}");
            }
            let back = r11.encode(r11.decode(word))[0] >> shift & ((1 << bits) - 1);
            assert_eq!(back, p, "{width}-bit pattern {p:#x}");
        }
    }
    let one = |v: f32| r11.encode(f([v, 0.0, 0.0, 0.0]))[0];
    // The least denormal, 2^-20, and half of it, a tie to even (0).
    assert_eq!(one(2f32.powi(-20)), 1);
    assert_eq!(one(2f32.powi(-21)), 0);
    assert_eq!(one(1.5 * 2f32.powi(-20)), 2, "a tie rounds to even");
    // 1 + 1/128 lies halfway between 1 and 1 + 1/64: to even, 1.
    assert_eq!(one(1.0 + 1.0 / 128.0), 0x3c0);
    assert_eq!(one(1.0 + 3.0 / 128.0), 0x3c2);
    // A float denormal, -0 and a NaN of a payload.
    assert_eq!(one(f32::from_bits(1)), 0);
    assert_eq!(one(-0.0), 0);
    assert_eq!(one(f32::from_bits(0x7fa0_0000)), 0x7c0 | 0x10);
    assert_eq!(one(f32::from_bits(0x7f80_0001)), 0x7c1);
    assert_eq!(one(f32::NEG_INFINITY), 0);
}

/// GZ31r: the cause of `image.queue_transfer.*.e5b9g9r9_ufloat_pack32`.
/// Mesa's Vulkan driver copies a buffer into an `E5B9G9R9` image and back
/// through floats (`hk_cmd_meta.c`: `canonical_format_pipe` keeps
/// `R9G9B9E5_FLOAT`, "minifloat formats are the unfortunate exception"),
/// and dEQP fills the buffer with random bytes. A word whose largest
/// mantissa lacks its top bit holds values a smaller exponent holds too,
/// and the store writes that smaller one, as `EXT_texture_shared_exponent`
/// gives it: the values come back, the bits do not, and dEQP compares the
/// bits. Mesa's own CI expects the 15 cases to fail on the chip
/// (`src/asahi/ci/asahi-agx2-fails.txt`).
#[test]
fn a_shared_exponent_word_comes_back_in_its_canonical_form() {
    let f = TexelFormat::isa_packed("rgb9e5").unwrap();
    let word = |r: u32, g: u32, b: u32, e: u32| r | g << 9 | b << 18 | e << 27;
    // 1, 2 and 3 sixteenths, at exponent 20 and at exponent 13.
    let loose = word(1, 2, 3, 20);
    let canonical = word(128, 256, 384, 13);
    let values = f.decode([loose, 0, 0, 0]);
    assert_eq!(
        values[..3],
        [0.0625f32, 0.125, 0.1875].map(f32::to_bits),
        "the values of the loose word"
    );
    assert_eq!(f.decode([canonical, 0, 0, 0])[..3], values[..3]);
    assert_eq!(f.encode(values)[0], canonical, "the store's word");
    assert_eq!(f.encode(f.decode([canonical, 0, 0, 0]))[0], canonical);
}
