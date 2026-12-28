//! The textures and samplers of a draw as host values (phase asahi GS1,
//! card GZ10d, S4 of `hv/docs/plans/phase-asahi/GZ10-REPORT.md`): the host
//! format, image and view of each decoded `Texture`, the copies that put its
//! host form ([`super::miptree::Miptree::to_host`], or what GH6 decodes of
//! it) into the image, and the host sampler of each decoded `Sampler` with
//! its border. Pure over the descriptors, so the refusals (GD8) happen
//! before the device opens, and the renderer only makes the objects.
//!
//! The format. `Channels` and `Type` name the host format whose components
//! are the channels in their order, `sRGB` its sRGB variant; the swizzle of
//! the descriptor is the view's. The packed 32-bit channels are the host's
//! `A2B10G10R10`, `B10G11R11` and `E5B9G9R9`, channel 0 in the low bits.
//! Mesa gives `R5G6B5` and `B5G6R5` (and so for `R4G4B4A4`) the same
//! channels and tells them apart by the swizzle (`layout/formats.c`), so
//! the channels are in the order of the low bits up, the host's `B5G6R5` and
//! `A4B4G4R4`. ETC2 and EAC are decoded on the host's CPU by GH6 to RGBA8
//! and to 16-bit channels, and ASTC LDR by GH15 to 16-bit UNORM or sRGB
//! RGBA8; BC is the host's block format where the device samples it, else
//! refused by name. A sampled `A2B10G10R10_SINT_PACK32`, which RADV does
//! not sample, is widened on the CPU to `R16G16B16A16_SINT` (GZ31i).
//!
//! The sampler. Filters, the mip filter, wraps and the level-of-detail range
//! as the host's; `Mip filter` none is the host's base level only (a
//! maximum level of 0.25, which keeps the minification filter). The border:
//! the three fixed colours, float or integer by the class of the texture,
//! and a custom border, whose four words Mesa packs in the format's channels
//! (`agx_pack_border`: unorm and snorm of the channel's bits, 12 bits for
//! an sRGB colour channel, half floats below 32 bits), unpacked here to the
//! host's custom border colour. A sampler is in the job's sampler array at
//! a stride of 8 bytes, or 24 with its border behind it when the shader
//! word's `Sampler states` is extended (`agx_upload_samplers`,
//! `agx_translate_sampler_state_count`).
//!
//! The depth comparison (GZ28k). A program that samples with a reference
//! (the `shadow` form, a SPIR-V `Dref`) samples a host depth image: the
//! texture's 32-bit float channel is the host's `D32_SFLOAT` and its 16-bit
//! unorm channel `D16_UNORM`, the forms Mesa gives a depth texture
//! (`layout/formats.c`), with the bytes of the colour form unchanged. The
//! view swizzles nothing, so the comparison's one value is the result. The
//! sampler's `Compare func` is the host sampler's `compareOp`, by name
//! (`cmdbuf.xml`'s `Compare func`: `Lequal` 0, `Gequal` 1, `Less` 2,
//! `Greater` 3, `Equal` 4, `Not Equal` 5, `Always` 6, `Never` 7), the
//! reference compared with the texel as Vulkan and GL both do.
//!
//! What the renderer does not sample is refused by name (GD8): a depth
//! comparison of a multisampled texture or of a format that is not a depth
//! format, unnormalised coordinates off the edge or the border wrap or
//! with a comparison, the `XR` type but for the two planes of G162 and the
//! wide form of G281, the 16-bit packed
//! channels with one-bit alpha of a type other than unorm, the emulated R32G32B32, a custom border on
//! a shader that samples more than one texture (which texture a sampler
//! pairs with is not in the interface) or under a swizzle, and a texture
//! whose dimension is not the one the program declares.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `gallium/drivers/asahi/agx_state.c`
//! (`agx_create_sampler_state`, `agx_upload_samplers`),
//! `asahi/lib/agx_border.c`, `asahi/lib/agx_helpers.h`,
//! `asahi/layout/formats.c`; the Vulkan 1.3 specification. Read for facts
//! under D3, nothing copied.

use ash::vk;
use vmlab_hv_agx::translate::{BoundTexture, Class, Image, Interface};

use super::astc::Astc;
use super::etc::Etc;
use super::miptree::Miptree;
use super::texture::{Border, Dimension, Filter, MipFilter, Sampler, Texture, Wrap};

/// The SPIR-V `Dim` values of a sampled image.
const DIM_2D: u32 = 1;
const DIM_3D: u32 = 2;
const DIM_CUBE: u32 = 3;

/// The most bytes of host images one job uploads (GR8).
pub const MAX_JOB_TEXTURE_BYTES: u64 = 1 << 30;

/// Add `bytes` of one texture to the `held` bytes of the textures a batch
/// uploads, refused by name past [`MAX_JOB_TEXTURE_BYTES`] (GR8): the sum
/// of the batch, as a draw's job adds up its own, and not each texture
/// alone (#1843). `held` is left as it was on a refusal.
pub fn charge_texture_bytes(held: &mut u64, bytes: u64) -> Result<(), String> {
    match held.checked_add(bytes) {
        Some(sum) if sum <= MAX_JOB_TEXTURE_BYTES => {
            *held = sum;
            Ok(())
        }
        _ => Err(format!(
            "textures of more than {MAX_JOB_TEXTURE_BYTES} bytes in one batch of launches ({held} held, {bytes} more)"
        )),
    }
}

/// The class of the values a texture of `Type` `kind` gives a shader.
pub fn class(kind: u64) -> Class {
    match kind {
        2 => Class::Uint,
        3 => Class::Sint,
        _ => Class::Float,
    }
}

/// One channel as Mesa packs a custom border in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chan {
    None,
    Unorm(u8),
    Snorm(u8),
    Uint(u8),
    Sint(u8),
    Float(u8),
}

/// A format that no host samples, decoded on the host CPU before the
/// upload: ETC2 and EAC by GH6 (`etc.rs`), ASTC LDR by GH15 (`astc.rs`),
/// and `A2B10G10R10_SINT_PACK32` (GZ31i), which RADV samples no image of
/// (GZ31c), widened to `R16G16B16A16_SINT` with the same values. GZ1
/// measured that neither RADV nor lavapipe samples ETC2 or ASTC, so no
/// decode is conditional on the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Decoded {
    Etc(Etc),
    Astc(Astc),
    /// The signed 10-bit channels and 2-bit alpha of a 32-bit word, red in
    /// the low bits, each sign-extended to a 16-bit channel.
    Rgb10a2Sint,
    /// The 8-bit unorm channels of one or two channels, each widened to a
    /// 16-bit unorm channel of the same value (GZ33i, [`widened_unorm8`]).
    Unorm8(u8),
    /// The two planes of [`super::texture::PLANES_420`] (G52), joined to
    /// four 8-bit channels by [`join_planes`].
    Planes420(super::texture::YCbCr),
    /// The two planes of [`super::texture::PLANES_420_10`] (G2399), joined to
    /// four 16-bit channels by [`join_ten_bit_planes`].
    Planes420Ten(super::texture::YCbCr),
    /// The two planes of [`super::texture::PLANES_444`] (G1975), joined to
    /// four 8-bit channels by [`join_full_planes`].
    Planes444(super::texture::YCbCr),
    /// The two planes of [`super::texture::PLANES_XR10A8`] (G162), joined to
    /// four half floats by [`join_xr_planes`].
    PlanesXr10A8,
    /// The wide extended range format of [`super::xr`] (G281), each channel
    /// as a half float.
    Xr10Wide,
    /// The 32-bit extended range format of [`super::xr`] (G2394), each channel
    /// as a half float, by [`widen_xr10_packed`].
    Xr10,
}

impl Decoded {
    /// Bytes of a decoded pixel.
    pub fn pixel_bytes(self) -> usize {
        match self {
            Decoded::Etc(e) => e.pixel_bytes(),
            Decoded::Astc(a) => a.pixel_bytes(),
            Decoded::Rgb10a2Sint => 8,
            Decoded::Unorm8(channels) => 2 * usize::from(channels),
            Decoded::Planes420(_) | Decoded::Planes444(_) => 4,
            Decoded::Planes420Ten(_)
            | Decoded::PlanesXr10A8
            | Decoded::Xr10Wide
            | Decoded::Xr10 => 8,
        }
    }

    /// The host form of an image of this format (`Miptree::to_host`,
    /// blocks) decoded to pixels, level by level and layer by layer. For
    /// two planes `host` is the first plane's form with the second's behind
    /// it.
    pub fn decode_host(self, tree: &Miptree, host: &[u8]) -> Vec<u8> {
        match self {
            Decoded::Etc(e) => super::etc::decode_host(tree, e, host),
            Decoded::Astc(a) => super::astc::decode_host(tree, a, host),
            Decoded::Rgb10a2Sint => widen_rgb10a2_sint(host),
            Decoded::Unorm8(_) => widen_unorm8(host),
            Decoded::Planes420(ycbcr) => join_planes(host, tree.shape.width as usize, ycbcr),
            Decoded::Planes420Ten(ycbcr) => {
                join_ten_bit_planes(host, tree.shape.width as usize, ycbcr)
            }
            Decoded::Planes444(ycbcr) => join_full_planes(host, ycbcr),
            Decoded::PlanesXr10A8 => join_xr_planes(host),
            Decoded::Xr10Wide => widen_xr10(host),
            Decoded::Xr10 => widen_xr10_packed(host),
        }
    }
}

/// The near and the far pixel of a second plane of half the size (G468), for
/// the pixel `at` of `n` of the first.
fn around(at: usize, n: usize) -> (usize, usize) {
    let far = if at.is_multiple_of(2) {
        (at / 2).saturating_sub(1)
    } else {
        (at / 2 + 1).min(n / 2 - 1)
    };
    (at / 2, far)
}

/// G52 (card #2943), mark TR: the pixels of an image of two planes, `width`
/// wide, from the packed first plane and the packed second one of half the
/// width and height behind it: channel 0 the first plane's byte, channels 1
/// and 2 the two bytes of the second plane's pixel over it, channel 3 one.
/// Each pixel of the second plane is that of 2 by 2 pixels: a sampler that
/// filters blends the first plane as it is, and the second one only at the
/// edges of those squares. No source says how the hardware places it.
/// G468: with a conversion the pixel is the RGB of those three, and its
/// chroma is interpolated between the four pixels of the second plane around
/// it, 3/4 of the near and 1/4 of the far one in each direction, as a real M1
/// does in the pictures `yuv_two_plane*`.
pub fn join_planes(host: &[u8], width: usize, ycbcr: super::texture::YCbCr) -> Vec<u8> {
    // The second plane has half the bytes of the first.
    let (first, second) = host.split_at(host.len() / 3 * 2);
    let mut out = Vec::with_capacity(first.len() * 4);
    let rows = first.len() / width;
    let plain = ycbcr == super::texture::YCbCr::Planes;
    for (y, row) in first.chunks_exact(width).enumerate() {
        let (near, far) = around(y, rows);
        let [near, far] = [near, far].map(|r| &second[r * width..][..width]);
        for (x, &value) in row.iter().enumerate() {
            let (left, right) = around(x, width);
            let chroma = |c: usize| {
                if plain {
                    return f32::from(near[left * 2 + c]);
                }
                let line = |of: &[u8]| {
                    0.75 * f32::from(of[left * 2 + c]) + 0.25 * f32::from(of[right * 2 + c])
                };
                0.75 * line(near) + 0.25 * line(far)
            };
            let [r, g, b] = rgb_of(ycbcr, [f32::from(value), chroma(0), chroma(1)]);
            out.extend_from_slice(&[r, g, b, 0xff]);
        }
    }
    out
}

/// G2399 (card #3580), mark TR: [`join_planes`] with no conversion for channels
/// of ten bits, each the high bits of a 16-bit word: 1023 is one. The host's
/// channel has 16 bits, so its value is within 1/131070 of the quotient.
///
/// G2403 (card #3597), mark TR: with a conversion the pixel is RGB, and its
/// chroma is interpolated as that of [`join_planes`]. That a real M1 places the
/// chroma of ten bits so too is taken over from 8 bits, and not seen.
pub fn join_ten_bit_planes(host: &[u8], width: usize, ycbcr: super::texture::YCbCr) -> Vec<u8> {
    let ten = |c: [u8; 2]| u16::from_le_bytes(c) >> 6;
    let wide = |c: [u8; 2]| (((u32::from(ten(c)) * 0xffff + 511) / 1023) as u16).to_le_bytes();
    // The second plane has half the bytes of the first, in rows of the same
    // length: a pair for two pixels.
    let (first, second) = host.split_at(host.len() / 3 * 2);
    let mut out = Vec::with_capacity(first.len() * 4);
    if ycbcr != super::texture::YCbCr::Planes {
        // A quarter of a value of ten bits is one of 8 bits with its fraction.
        let quarter = |c: [u8; 2]| f32::from(ten(c)) / 4.0;
        let rows = first.len() / (width * 2);
        for (y, row) in first.chunks_exact(width * 2).enumerate() {
            let (near, far) = around(y, rows);
            let [near, far] =
                [near, far].map(|r| second[r * width * 2..][..width * 2].as_chunks::<4>().0);
            for (x, &value) in row.as_chunks::<2>().0.iter().enumerate() {
                let (left, right) = around(x, width);
                let chroma = |c: usize| {
                    let of = |pair: [u8; 4]| quarter([pair[2 * c], pair[2 * c + 1]]);
                    let line = |row: &[[u8; 4]]| 0.75 * of(row[left]) + 0.25 * of(row[right]);
                    0.75 * line(near) + 0.25 * line(far)
                };
                for c in rgb_values(ycbcr, [quarter(value), chroma(0), chroma(1)]) {
                    // A float to an integer keeps to the range of the integer.
                    out.extend(((c * 257.0).round() as u16).to_le_bytes());
                }
                out.extend([0xff; 2]);
            }
        }
        return out;
    }
    for (y, row) in first.chunks_exact(width * 2).enumerate() {
        let pairs = &second[y / 2 * width * 2..][..width * 2];
        for (x, &value) in row.as_chunks::<2>().0.iter().enumerate() {
            let pair = pairs.as_chunks::<4>().0[x / 2];
            for c in [value, [pair[0], pair[1]], [pair[2], pair[3]]] {
                out.extend(wide(c));
            }
            out.extend([0xff; 2]);
        }
    }
    out
}

/// G1975 (card #3444), mark TR: [`join_planes`] for a second plane of the size
/// of the first: each pixel has its own pair there, so nothing is interpolated.
pub fn join_full_planes(host: &[u8], ycbcr: super::texture::YCbCr) -> Vec<u8> {
    let (first, second) = host.split_at(host.len() / 3);
    let mut out = vec![0; first.len() * 4];
    join_full(first, second, ycbcr, &mut out);
    out
}

/// The pixels that [`join_full`] and [`split_full_planes`] convert at once. The
/// compiler makes vector code of a loop with a fixed count (G2671): a target of
/// the screen's size took most of the render thread's time pixel by pixel.
const PIXELS_AT_ONCE: usize = 16;

/// `f` with each conversion as a constant of its own copy, so that no pixel
/// looks which one it is.
macro_rules! by_conversion {
    ($ycbcr:expr, $f:ident($($arg:expr),*)) => {{
        use super::texture::YCbCr;
        match $ycbcr {
            YCbCr::Planes => $f(YCbCr::Planes, $($arg),*),
            YCbCr::Full => $f(YCbCr::Full, $($arg),*),
            YCbCr::Video => $f(YCbCr::Video, $($arg),*),
            YCbCr::Video709 => $f(YCbCr::Video709, $($arg),*),
        }
    }};
}

/// [`join_full_planes`] of the two planes into `out`.
pub fn join_full(first: &[u8], second: &[u8], ycbcr: super::texture::YCbCr, out: &mut [u8]) {
    by_conversion!(ycbcr, join_full_by(first, second, out))
}

#[inline(always)]
fn join_full_by(ycbcr: super::texture::YCbCr, first: &[u8], second: &[u8], out: &mut [u8]) {
    const N: usize = PIXELS_AT_ONCE;
    let pixels = out.len().min(first.len() * 4).min(second.len() / 2 * 4) / 4;
    let (blocks, rest) = out[..pixels * 4].as_chunks_mut::<{ 4 * N }>();
    let (firsts, first) = first[..pixels].as_chunks::<N>();
    let (seconds, second) = second[..pixels * 2].as_chunks::<{ 2 * N }>();
    for ((out, first), second) in blocks.iter_mut().zip(firsts).zip(seconds) {
        for n in 0..N {
            let planes = [first[n], second[2 * n], second[2 * n + 1]];
            let [r, g, b] = rgb_of(ycbcr, planes.map(f32::from));
            out[4 * n] = r;
            out[4 * n + 1] = g;
            out[4 * n + 2] = b;
            out[4 * n + 3] = 0xff;
        }
    }
    let pixels = first.iter().zip(second.as_chunks::<2>().0);
    for (out, (&value, &[one, two])) in rest.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
        let [r, g, b] = rgb_of(ycbcr, [value, one, two].map(f32::from));
        *out = [r, g, b, 0xff];
    }
}

/// `c.round() as u8`, which keeps to the range of the integer, without the call
/// of the library that `round` is on the oldest x86-64 (G2671).
#[inline(always)]
fn nearest(c: f32) -> u8 {
    let c = c.clamp(0.0, 255.0);
    // SAFETY: the value is of 0 to 255, no NaN: the conversions make sums and
    // products of finite numbers.
    let whole: i32 = unsafe { c.to_int_unchecked() };
    (whole + i32::from(c - whole as f32 >= 0.5)) as u8
}

/// The public luma weights of red, green and blue of the matrix of `ycbcr`, and
/// the factors of Cr and Cb that follow from them.
#[inline(always)]
fn matrix(ycbcr: super::texture::YCbCr) -> ([f32; 3], [f32; 2]) {
    match ycbcr {
        super::texture::YCbCr::Video709 => ([0.2126, 0.7152, 0.0722], [1.5748, 1.8556]),
        _ => ([0.299, 0.587, 0.114], [1.402, 1.772]),
    }
}

/// G468: the RGB of a luma, a Cb and a Cr, by the matrix of BT.601 (its
/// luma weights 0.299, 0.587 and 0.114) or that of BT.709 (G2403), in the range
/// that `ycbcr` names.
#[inline(always)]
fn rgb_of(ycbcr: super::texture::YCbCr, planes: [f32; 3]) -> [u8; 3] {
    if ycbcr == super::texture::YCbCr::Planes {
        return planes.map(|c| c as u8);
    }
    // A float to an integer keeps to the range of the integer.
    rgb_values(ycbcr, planes).map(nearest)
}

/// [`rgb_of`] before the rounding and the limits, for a conversion.
#[inline(always)]
fn rgb_values(ycbcr: super::texture::YCbCr, planes: [f32; 3]) -> [f32; 3] {
    use super::texture::YCbCr;
    let (low, luma, chroma) = match ycbcr {
        YCbCr::Planes | YCbCr::Full => (0.0, 1.0, 1.0),
        YCbCr::Video | YCbCr::Video709 => (16.0, 255.0 / 219.0, 255.0 / 224.0),
    };
    let ([kr, kg, kb], [of_cr, of_cb]) = matrix(ycbcr);
    let y = (planes[0] - low) * luma;
    let [cb, cr] = [planes[1], planes[2]].map(|c| (c - 128.0) * chroma);
    [
        y + of_cr * cr,
        y - (kb * of_cb * cb + kr * of_cr * cr) / kg,
        y + of_cb * cb,
    ]
}

/// The luma, the Cb and the Cr of an RGB pixel, the inverse of [`rgb_of`]
/// (G2057, card #3484).
#[inline(always)]
fn planes_of(ycbcr: super::texture::YCbCr, rgb: [u8; 3]) -> [u8; 3] {
    use super::texture::YCbCr;
    let (low, luma, chroma) = match ycbcr {
        YCbCr::Planes => return rgb,
        YCbCr::Full => (0.0, 1.0, 1.0),
        YCbCr::Video | YCbCr::Video709 => (16.0, 219.0 / 255.0, 224.0 / 255.0),
    };
    let ([kr, kg, kb], [of_cr, of_cb]) = matrix(ycbcr);
    let [r, g, b] = rgb.map(f32::from);
    let y = kr * r + kg * g + kb * b;
    [
        low + y * luma,
        128.0 + (b - y) / of_cb * chroma,
        128.0 + (r - y) / of_cr * chroma,
    ]
    .map(nearest)
}

/// The two planes of the RGBA pixels of `packed` (G2057, card #3484), mark TR,
/// the inverse of [`join_full_planes`]. They have no alpha.
pub fn split_full_planes(packed: &[u8], ycbcr: super::texture::YCbCr) -> (Vec<u8>, Vec<u8>) {
    by_conversion!(ycbcr, split_full_by(packed))
}

#[inline(always)]
fn split_full_by(ycbcr: super::texture::YCbCr, packed: &[u8]) -> (Vec<u8>, Vec<u8>) {
    const N: usize = PIXELS_AT_ONCE;
    let texels = packed.len() / 4;
    let (mut first, mut second) = (vec![0; texels], vec![0; 2 * texels]);
    let (blocks, rest) = packed[..texels * 4].as_chunks::<{ 4 * N }>();
    let (firsts, first_rest) = first.as_chunks_mut::<N>();
    let (seconds, second_rest) = second.as_chunks_mut::<{ 2 * N }>();
    for ((texels, first), second) in blocks.iter().zip(firsts).zip(seconds) {
        for n in 0..N {
            let rgb = [texels[4 * n], texels[4 * n + 1], texels[4 * n + 2]];
            let [y, cb, cr] = planes_of(ycbcr, rgb);
            first[n] = y;
            second[2 * n] = cb;
            second[2 * n + 1] = cr;
        }
    }
    let rest = rest.as_chunks::<4>().0.iter();
    let to = first_rest
        .iter_mut()
        .zip(second_rest.as_chunks_mut::<2>().0);
    for (&[r, g, b, _], (first, second)) in rest.zip(to) {
        let [y, cb, cr] = planes_of(ycbcr, [r, g, b]);
        *first = y;
        *second = [cb, cr];
    }
    (first, second)
}

/// G162 (card #2973), mark TR: the pixels of an image of an extended range
/// colour plane and an alpha plane, the packed second plane behind the
/// packed first one: channels 0 to 2 the ten bits of the word from the low
/// ones up (blue, green and red), channel 3 the alpha.
pub fn join_xr_planes(host: &[u8]) -> Vec<u8> {
    let (colour, alpha) = host.split_at(host.len() / 5 * 4);
    let mut out = Vec::with_capacity(alpha.len() * 8);
    let tables = super::xr::Tables::get();
    for (word, a) in colour.as_chunks::<4>().0.iter().zip(alpha) {
        // Red and blue change places, half floats 0 and 2.
        let [r0, r1, g0, g1, b0, b1, a0, a1] = tables.halves(*word, *a);
        out.extend_from_slice(&[b0, b1, g0, g1, r0, r1, a0, a1]);
    }
    out
}

/// G281 (card #2997): the host form of an image of the wide extended range
/// format, each pixel as the half floats of its channels, in their order in
/// memory.
pub fn widen_xr10(host: &[u8]) -> Vec<u8> {
    let tables = super::xr::Tables::get();
    host.as_chunks::<8>()
        .0
        .iter()
        .flat_map(|texel| tables.wide_halves(*texel))
        .collect()
}

/// G2394 (card #3580), mark TR: the host form of an image of the 32-bit extended
/// range format, each pixel as the half floats of its channels, in their order
/// in memory: blue, green, red, and an alpha of 1 for the two bits of padding,
/// whatever they hold. A program of 27.3.1 samples such an image.
pub fn widen_xr10_packed(host: &[u8]) -> Vec<u8> {
    let tables = super::xr::Tables::get();
    host.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|word| {
            let [r0, r1, g0, g1, b0, b1, a0, a1] = tables.halves(*word, 0xff);
            [b0, b1, g0, g1, r0, r1, a0, a1]
        })
        .collect()
}

/// The host form of an image of 8-bit unorm channels as 16-bit unorm
/// channels (GZ33i): each byte `v` the 16-bit `v * 257`, the same value,
/// as `v / 255 = v * 257 / 65535`.
pub fn widen_unorm8(host: &[u8]) -> Vec<u8> {
    host.iter()
        .flat_map(|&v| (u16::from(v) * 257).to_le_bytes())
        .collect()
}

/// GZ33i (C10 of GZ33d): the host image of a sampled texture of one or two
/// 8-bit unorm channels as one of 16-bit unorm channels of the same
/// values, for a host that filters an 8-bit unorm image in 8-bit fixed
/// point and returns the filtered value rounded to 8 bits: llvmpipe, the
/// software Vulkan of the tests. The AGX filters at a finer step, and
/// dEQP's bounds of the planes of an 8-bit Y'CbCr image, which Mesa
/// samples as `R8` and `R8G8` textures, take its 8 bits of sub-texel
/// precision and no rounding of the result: one texel of
/// `ycbcr.conversion.g8_b8_r8_3plane_420_unorm.chroma_reconstruction.linear`
/// filtered to 5/255 lay past its bound of 5/256. A host image of 16-bit
/// channels is filtered in float. Any other image is as it was.
pub fn widened_unorm8(image: HostImage) -> HostImage {
    let (format, channels) = match (image.format.format, image.format.decoded, image.samples) {
        (vk::Format::R8_UNORM, None, 1) => (vk::Format::R16_UNORM, 1),
        (vk::Format::R8G8_UNORM, None, 1) => (vk::Format::R16G16_UNORM, 2),
        _ => return image,
    };
    HostImage {
        format: HostFormat {
            format,
            decoded: Some(Decoded::Unorm8(channels)),
            ..image.format
        },
        ..image
    }
}

/// The host form of an image of `A2B10G10R10_SINT_PACK32` as
/// `R16G16B16A16_SINT` (GZ31i): word by word, each channel sign-extended
/// from its 10 or 2 bits to 16. The host form has no padding, so the
/// levels and layers stay in their order.
pub fn widen_rgb10a2_sint(host: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(host.len() * 2);
    for w in host.as_chunks::<4>().0 {
        let w = u32::from_le_bytes(*w);
        for (shift, bits) in [(0, 10), (10, 10), (20, 10), (30, 2)] {
            let v = ((w >> shift) << (32 - bits)) as i32 >> (32 - bits);
            out.extend_from_slice(&(v as i16).to_le_bytes());
        }
    }
    out
}

/// The format a texture of one sample is uploaded as: `f`, but for a
/// format no host samples that is widened on the host CPU (GZ31i). A
/// storage image keeps its raw format, as it is written back word for
/// word.
fn sampled_format(f: HostFormat) -> HostFormat {
    match (f.format, f.decoded) {
        (vk::Format::A2B10G10R10_SINT_PACK32, None) => HostFormat {
            format: vk::Format::R16G16B16A16_SINT,
            decoded: Some(Decoded::Rgb10a2Sint),
            ..f
        },
        _ => f,
    }
}

/// The host format of a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostFormat {
    pub format: vk::Format,
    /// A block format decoded before the upload (GH6, GH15).
    pub decoded: Option<Decoded>,
    /// The channels of a custom border.
    pub chans: [Chan; 4],
    /// The host component that holds each memory channel (GZ28r): R, G, B
    /// and A in order but for the 16-bit packed channels with a one-bit
    /// alpha, which no host format holds in the order of the low bits up.
    pub host_channel: [u8; 4],
}

/// Memory channel `i` in host component `i`.
pub const HOST_CHANNEL_IDENTITY: [u8; 4] = [0, 1, 2, 3];

impl HostFormat {
    /// The class of the values the format gives a shader.
    pub fn class(&self) -> Class {
        match self.chans[0] {
            Chan::Uint(_) => Class::Uint,
            Chan::Sint(_) => Class::Sint,
            _ => Class::Float,
        }
    }
}

/// The host format of `t`.
pub fn host_format(t: &Texture) -> Result<HostFormat, String> {
    use Chan::*;
    use vk::Format as F;
    let srgb = t.srgb;
    let k = t.kind;
    // Converted on the host CPU: the two planes of G162 joined, the wide form
    // of G281 and the 32-bit form of G2394.
    let extended = match t.channels {
        _ if k != 5 || srgb => Option::None,
        super::texture::PLANES_XR10A8 => Some(Decoded::PlanesXr10A8),
        0x32 => Some(Decoded::Xr10Wide),
        0x26 => Some(Decoded::Xr10),
        _ => Option::None,
    };
    if extended.is_some() {
        return Ok(HostFormat {
            format: F::R16G16B16A16_SFLOAT,
            decoded: extended,
            chans: [Float(16); 4],
            host_channel: HOST_CHANNEL_IDENTITY,
        });
    }
    // G2403: two planes of ten bits have their conversion there.
    if k == 5 && t.channels != super::texture::PLANES_420_10 {
        return Err(format!(
            "a texture of type XR in channels {:#x}",
            t.channels
        ));
    }
    let c8 = |n: usize| -> [Chan; 4] {
        let mut out = [None; 4];
        for (i, o) in out.iter_mut().enumerate().take(n) {
            *o = match k {
                1 => Snorm(8),
                2 => Uint(8),
                3 => Sint(8),
                _ if srgb && i < 3 => Unorm(12),
                _ => Unorm(8),
            };
        }
        out
    };
    let cn = |n: usize, bits: u8| -> [Chan; 4] {
        let mut out = [None; 4];
        for o in out.iter_mut().take(n) {
            *o = match k {
                0 => Unorm(bits),
                1 => Snorm(bits),
                2 => Uint(bits),
                3 => Sint(bits),
                _ => Float(bits),
            };
        }
        out
    };
    let pick = |formats: [F; 5]| -> Option<F> {
        let f = formats[k as usize];
        (f != F::UNDEFINED).then_some(f)
    };
    let plain = |format: Option<F>, chans: [Chan; 4]| {
        format.map(|format| HostFormat {
            format,
            decoded: Option::None,
            chans,
            host_channel: HOST_CHANNEL_IDENTITY,
        })
    };
    let u = F::UNDEFINED;
    let found = match t.channels {
        0x00 if srgb && k == 0 => plain(Some(F::R8_SRGB), c8(1)),
        // The first of two planes alone (G2057) is R8.
        0x00 | super::texture::PLANE_R8 => plain(
            pick([F::R8_UNORM, F::R8_SNORM, F::R8_UINT, F::R8_SINT, u]),
            c8(1),
        ),
        0x0a if srgb && k == 0 => plain(Some(F::R8G8_SRGB), c8(2)),
        0x0a => plain(
            pick([F::R8G8_UNORM, F::R8G8_SNORM, F::R8G8_UINT, F::R8G8_SINT, u]),
            c8(2),
        ),
        0x28 if srgb && k == 0 => plain(Some(F::R8G8B8A8_SRGB), c8(4)),
        0x28 => plain(
            pick([
                F::R8G8B8A8_UNORM,
                F::R8G8B8A8_SNORM,
                F::R8G8B8A8_UINT,
                F::R8G8B8A8_SINT,
                u,
            ]),
            c8(4),
        ),
        // G52: the two planes joined on the host CPU.
        super::texture::PLANES_420 if !srgb => Some(HostFormat {
            format: F::R8G8B8A8_UNORM,
            decoded: Some(Decoded::Planes420(super::texture::ycbcr(t.kind)?)),
            chans: [Unorm(8); 4],
            host_channel: HOST_CHANNEL_IDENTITY,
        }),
        super::texture::PLANES_420_10 if !srgb => Some(HostFormat {
            format: F::R16G16B16A16_UNORM,
            decoded: Some(Decoded::Planes420Ten(super::texture::ten_bit_ycbcr(
                t.kind,
            )?)),
            chans: [Unorm(16); 4],
            host_channel: HOST_CHANNEL_IDENTITY,
        }),
        super::texture::PLANES_444 if !srgb => Some(HostFormat {
            format: F::R8G8B8A8_UNORM,
            decoded: Some(Decoded::Planes444(super::texture::ycbcr(t.kind)?)),
            chans: [Unorm(8); 4],
            host_channel: HOST_CHANNEL_IDENTITY,
        }),
        0x09 => plain(
            pick([
                F::R16_UNORM,
                F::R16_SNORM,
                F::R16_UINT,
                F::R16_SINT,
                F::R16_SFLOAT,
            ]),
            cn(1, 16),
        ),
        0x23 => plain(
            pick([
                F::R16G16_UNORM,
                F::R16G16_SNORM,
                F::R16G16_UINT,
                F::R16G16_SINT,
                F::R16G16_SFLOAT,
            ]),
            cn(2, 16),
        ),
        0x32 => plain(
            pick([
                F::R16G16B16A16_UNORM,
                F::R16G16B16A16_SNORM,
                F::R16G16B16A16_UINT,
                F::R16G16B16A16_SINT,
                F::R16G16B16A16_SFLOAT,
            ]),
            cn(4, 16),
        ),
        0x21 => plain(
            pick([u, u, F::R32_UINT, F::R32_SINT, F::R32_SFLOAT]),
            cn(1, 32),
        ),
        0x31 => plain(
            pick([u, u, F::R32G32_UINT, F::R32G32_SINT, F::R32G32_SFLOAT]),
            cn(2, 32),
        ),
        0x38 => plain(
            pick([
                u,
                u,
                F::R32G32B32A32_UINT,
                F::R32G32B32A32_SINT,
                F::R32G32B32A32_SFLOAT,
            ]),
            cn(4, 32),
        ),
        0x26 => plain(
            pick([
                F::A2B10G10R10_UNORM_PACK32,
                u,
                F::A2B10G10R10_UINT_PACK32,
                F::A2B10G10R10_SINT_PACK32,
                u,
            ]),
            match k {
                0 => [Unorm(10), Unorm(10), Unorm(10), Unorm(2)],
                2 => [Uint(10), Uint(10), Uint(10), Uint(2)],
                _ => [Sint(10), Sint(10), Sint(10), Sint(2)],
            },
        ),
        0x25 if k == 4 => plain(Some(F::B10G11R11_UFLOAT_PACK32), [None; 4]),
        0x27 if k == 4 => plain(Some(F::E5B9G9R9_UFLOAT_PACK32), [None; 4]),
        0x0b if k == 0 => plain(
            Some(F::B5G6R5_UNORM_PACK16),
            [Unorm(5), Unorm(6), Unorm(5), None],
        ),
        0x0c if k == 0 => plain(Some(F::A4B4G4R4_UNORM_PACK16), [Unorm(4); 4]),
        // GZ28r: the 16-bit packed channels with a one-bit alpha, from the
        // low bits up: `R5G5B5A1` (0x0e) three of 5 bits and the one-bit
        // channel at bit 15, `A1R5G5B5` (0x0d) the one-bit channel at bit 0
        // and three of 5 bits. The order is Mesa's: the Vulkan driver's
        // meta copy gives each `Channels` a format of its bits
        // (`hk_cmd_meta.c`, `canonical_format_pipe`), `B5G5R5A1_UNORM`
        // to 0x0e and `A1R5G5B5_UNORM` to 0x0d, whose channels
        // `u_format.yaml` lists from the low bits as `UN5 UN5 UN5 UN1` and
        // `UN1 UN5 UN5 UN5`. The host holds them as `A1R5G5B5` (B in the
        // low bits) and `R5G5B5A1` (A in the low bits), the view taking
        // each memory channel from its host component.
        0x0e if k == 0 => Some(HostFormat {
            format: F::A1R5G5B5_UNORM_PACK16,
            decoded: Option::None,
            chans: [Unorm(5), Unorm(5), Unorm(5), Unorm(1)],
            host_channel: [2, 1, 0, 3],
        }),
        0x0d if k == 0 => Some(HostFormat {
            format: F::R5G5B5A1_UNORM_PACK16,
            decoded: Option::None,
            chans: [Unorm(1), Unorm(5), Unorm(5), Unorm(5)],
            host_channel: [3, 2, 1, 0],
        }),
        0x36 => return Err("a texture of the emulated R32G32B32".into()),
        0x58..=0x5c => {
            let etc = Etc::of(t.channels, k).ok_or("an ETC texture")?;
            let (format, chans) = match etc {
                Etc::Rgb8 | Etc::Rgb8A1 | Etc::Rgba8 if srgb => (
                    F::R8G8B8A8_SRGB,
                    [Unorm(12), Unorm(12), Unorm(12), Unorm(8)],
                ),
                Etc::Rgb8 | Etc::Rgb8A1 | Etc::Rgba8 => (F::R8G8B8A8_UNORM, [Unorm(8); 4]),
                Etc::R11 { signed: false } => (F::R16_UNORM, [Unorm(11), None, None, None]),
                Etc::R11 { signed: true } => (F::R16_SNORM, [Snorm(11), None, None, None]),
                Etc::Rg11 { signed: false } => {
                    (F::R16G16_UNORM, [Unorm(11), Unorm(11), None, None])
                }
                Etc::Rg11 { signed: true } => (F::R16G16_SNORM, [Snorm(11), Snorm(11), None, None]),
            };
            Some(HostFormat {
                format,
                decoded: Some(Decoded::Etc(etc)),
                chans,
                host_channel: HOST_CHANNEL_IDENTITY,
            })
        }
        0x60..=0x6d => {
            // GH15: decoded to the 16-bit values of the interpolation, or
            // their top 8 bits for sRGB, the specification's decode of each.
            let astc = Astc::of(t.channels, srgb).ok_or("an ASTC texture")?;
            let c = if srgb { Unorm(12) } else { Unorm(8) };
            Some(HostFormat {
                format: if srgb {
                    F::R8G8B8A8_SRGB
                } else {
                    F::R16G16B16A16_UNORM
                },
                decoded: Some(Decoded::Astc(astc)),
                chans: [c, c, c, Unorm(8)],
                host_channel: HOST_CHANNEL_IDENTITY,
            })
        }
        0x74..=0x7b => {
            let s = usize::from(srgb);
            let (format, chans) = match (t.channels, k) {
                (0x74, _) => ([F::BC1_RGBA_UNORM_BLOCK, F::BC1_RGBA_SRGB_BLOCK][s], c8(4)),
                (0x75, _) => ([F::BC2_UNORM_BLOCK, F::BC2_SRGB_BLOCK][s], c8(4)),
                (0x76, _) => ([F::BC3_UNORM_BLOCK, F::BC3_SRGB_BLOCK][s], c8(4)),
                (0x77, 1) => (F::BC4_SNORM_BLOCK, [Snorm(14), None, None, None]),
                (0x77, _) => (F::BC4_UNORM_BLOCK, [Unorm(14), None, None, None]),
                (0x78, 1) => (F::BC5_SNORM_BLOCK, [Snorm(14), Snorm(14), None, None]),
                (0x78, _) => (F::BC5_UNORM_BLOCK, [Unorm(14), Unorm(14), None, None]),
                (0x79, _) => (
                    F::BC6H_SFLOAT_BLOCK,
                    [Float(16), Float(16), Float(16), None],
                ),
                (0x7a, _) => (
                    F::BC6H_UFLOAT_BLOCK,
                    [Float(16), Float(16), Float(16), None],
                ),
                _ => ([F::BC7_UNORM_BLOCK, F::BC7_SRGB_BLOCK][s], c8(4)),
            };
            Some(HostFormat {
                format,
                decoded: Option::None,
                chans,
                host_channel: HOST_CHANNEL_IDENTITY,
            })
        }
        _ => Option::None,
    };
    found.ok_or_else(|| {
        format!(
            "a texture of channels {:#x}, type {k}{}, which has no host format",
            t.channels,
            if srgb { ", sRGB" } else { "" }
        )
    })
}

/// Why the host device `device` cannot take a texture of host format
/// `format`. ETC2, ASTC and `A2B10G10R10_SINT_PACK32` never reach a
/// device: they are decoded on the host CPU (GH6, GH15, GZ31i).
pub fn not_sampled(device: &str, format: vk::Format) -> String {
    format!("{device} samples no image of {format:?}")
}

/// The host component of a descriptor's `Channel`.
fn component(c: u8) -> Result<vk::ComponentSwizzle, String> {
    Ok(match c {
        0 => vk::ComponentSwizzle::R,
        1 => vk::ComponentSwizzle::G,
        2 => vk::ComponentSwizzle::B,
        3 => vk::ComponentSwizzle::A,
        4 => vk::ComponentSwizzle::ONE,
        5 => vk::ComponentSwizzle::ZERO,
        _ => return Err(format!("a swizzle channel {c}")),
    })
}

/// The host image and view of a texture that a program samples as `image`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostImage {
    pub format: HostFormat,
    pub image_type: vk::ImageType,
    pub view_type: vk::ImageViewType,
    pub flags: vk::ImageCreateFlags,
    /// Level 0's width, height and depth.
    pub extent: (u32, u32, u32),
    pub levels: u32,
    pub layers: u32,
    /// The view's levels.
    pub first_level: u32,
    pub view_levels: u32,
    pub components: [vk::ComponentSwizzle; 4],
    /// The samples of a pixel (GZ26b2d): more than one for a multisampled
    /// texture, whose host image is filled sample by sample from a
    /// one-sample image of its packed form.
    pub samples: u32,
}

impl HostImage {
    /// The aspect of the image: depth for the depth image of a comparison
    /// (GZ28k), else colour.
    pub fn aspect(&self) -> vk::ImageAspectFlags {
        if is_depth(self.format.format) {
            vk::ImageAspectFlags::DEPTH
        } else {
            vk::ImageAspectFlags::COLOR
        }
    }

    /// Whether the view swizzles nothing.
    pub fn identity(&self) -> bool {
        self.components
            == [
                vk::ComponentSwizzle::R,
                vk::ComponentSwizzle::G,
                vk::ComponentSwizzle::B,
                vk::ComponentSwizzle::A,
            ]
    }
}

/// Mesa's zero page (`AGX_ZERO_PAGE_ADDRESS`), which the driver binds in
/// every context: a null descriptor's texture names it.
pub const ZERO_PAGE: u64 = 1 << 32;

/// Whether `t` is Mesa's null texture (`agx_set_null_texture`): at the
/// zero page, not sparse, every channel the constant 0.
pub fn is_null(t: &Texture) -> bool {
    t.address == ZERO_PAGE && !t.sparse && t.swizzle == [5; 4]
}

/// GZ32c (V11): the texture state slots of `textures` whose descriptor is
/// a null descriptor ([`is_null`]), sorted, for
/// `Bindings::null_textures`. A descriptor that does not decode is not
/// one: its draw names it where it samples it.
pub fn null_slots<'a>(
    textures: impl IntoIterator<Item = (&'a u32, &'a [u8; super::texture::TEXTURE_SIZE])>,
) -> Vec<u32> {
    let mut slots: Vec<u32> = textures
        .into_iter()
        .filter(|(_, d)| super::texture::decode_texture(&d[..]).is_ok_and(|t| is_null(&t)))
        .map(|(ts, _)| *ts)
        .collect();
    slots.sort_unstable();
    slots
}

/// G2031 (card #3522): the kind of each texture of `textures` that a program
/// can sample by a number in a register, by slot. A slot past
/// [`MAX_REGISTER_SLOTS`](vmlab_hv_agx::translate::MAX_REGISTER_SLOTS), an
/// empty one, and one whose descriptor the model cannot sample, is left out:
/// a thread that names it has its job refused with the number.
pub fn bound_textures<'a>(
    textures: impl IntoIterator<Item = (&'a u32, &'a [u8; super::texture::TEXTURE_SIZE])>,
) -> Vec<BoundTexture> {
    let mut bound: Vec<BoundTexture> = textures
        .into_iter()
        .filter(|(ts, _)| **ts < vmlab_hv_agx::translate::MAX_REGISTER_SLOTS)
        .filter_map(|(ts, d)| bound_texture(*ts, d))
        .collect();
    bound.sort_unstable_by_key(|t| t.slot);
    bound
}

fn bound_texture(slot: u32, descriptor: &[u8]) -> Option<BoundTexture> {
    // An empty slot is all zero, and so would be a texture at address 0.
    if descriptor.iter().all(|b| *b == 0) {
        return None;
    }
    let t = super::texture::decode_texture(descriptor).ok()?;
    let (dim, arrayed) = match t.dimension {
        Dimension::D1 | Dimension::D2 => (DIM_2D, false),
        Dimension::D1Array | Dimension::D2Array => (DIM_2D, true),
        Dimension::D3 => (DIM_3D, false),
        Dimension::Cube => (DIM_CUBE, false),
        Dimension::CubeArray => (DIM_CUBE, true),
    };
    let ms = t.shape.samples > 1;
    if !is_null(&t) {
        let image = Image {
            slot,
            binding: 0,
            class: class(t.kind),
            ms,
            dim,
            arrayed,
            depth: false,
        };
        host_image(&t, &t.miptree().ok()?, &image).ok()?;
    }
    Some(BoundTexture {
        slot,
        dim,
        arrayed,
        ms,
        depth: !ms && host_format(&t).and_then(depth_format).is_ok(),
    })
}

/// GZ33b (Q3 of GZ32t): Mesa's null texture (`agx_set_null_texture`) as
/// a descriptor, one R8 texel at the zero page with every channel the
/// constant 0, for the element of a table that a program never samples;
/// [`null_texture`] shapes it as `image`, which it refuses by name when no
/// null texture has that shape.
pub fn blank_descriptor(image: &Image) -> Result<[u8; super::texture::TEXTURE_SIZE], String> {
    let base = Texture {
        dimension: Dimension::D1,
        channels: 0,
        kind: 0,
        swizzle: [5; 4],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: ZERO_PAGE,
        acceleration: None,
        sparse: false,
        shape: super::miptree::Shape {
            tiling: super::miptree::Tiling::Twiddled,
            element: super::miptree::Element::pixel(1),
            width: 1,
            height: 1,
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
        },
    };
    let shaped = null_texture(&base, image).ok_or_else(|| {
        format!("a blank element of the table as {image:?}, which no null texture is")
    })?;
    let mut out = [0u8; super::texture::TEXTURE_SIZE];
    out.copy_from_slice(&super::texture::encode_texture(&shaped));
    Ok(out)
}

/// GZ31v (S8): `t` shaped as `image` declares it when `t` is a null
/// descriptor, else `None`. Mesa writes a null texture as one R8 texel at
/// the zero page with every channel the constant 0 (`agx_set_null_texture`),
/// whatever image the binding declares, so it reads zero in any dimension
/// and as a multisampled texture too. The shape here is one texel a layer
/// in the GPU tiling (a cube's six faces fit in the zero page; a twiddled
/// image's layers are a page each), of the class the binding samples, and
/// the swizzle keeps every channel 0.
pub fn null_texture(t: &Texture, image: &Image) -> Option<Texture> {
    if !is_null(t) {
        return None;
    }
    null_as(t, image)
}

/// The null texture `t` in the shape `image` declares, `None` for one that no
/// null texture has.
pub fn null_as(t: &Texture, image: &Image) -> Option<Texture> {
    let (dimension, layers) = match (image.dim, image.arrayed) {
        (DIM_2D, false) => (Dimension::D2, 1),
        (DIM_2D, true) => (Dimension::D2Array, 1),
        (DIM_3D, _) => (Dimension::D3, 1),
        (DIM_CUBE, false) => (Dimension::Cube, 6),
        (DIM_CUBE, true) => (Dimension::CubeArray, 6),
        _ => return None,
    };
    let mut null = *t;
    null.dimension = dimension;
    // Mesa's type is "don't care": the class the binding samples it as.
    null.kind = match image.class {
        Class::Uint => 2,
        Class::Sint => 3,
        Class::Float => 0,
    };
    null.first_level = 0;
    null.last_level = 0;
    null.acceleration = None;
    null.shape = super::miptree::Shape {
        tiling: super::miptree::Tiling::Gpu,
        element: super::miptree::Element::pixel(1),
        width: 1,
        height: 1,
        layers,
        mipmapped: false,
        mipmapped_z: dimension == Dimension::D3,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: if image.ms { 4 } else { 1 },
    };
    Some(null)
}

/// The axes of the first level of the view `t` whose size is not a power of
/// two, a bit for each, x the lowest ([`vmlab_hv_agx::translate::Nearest`]).
pub fn odd_axes(t: &Texture) -> u8 {
    let level = |n: u32| (n >> t.first_level).max(1);
    let depth = match t.dimension {
        Dimension::D3 => level(t.shape.layers),
        _ => 1,
    };
    [level(t.shape.width), level(t.shape.height), depth]
        .iter()
        .enumerate()
        .map(|(axis, n)| u8::from(!n.is_power_of_two()) << axis)
        .sum()
}

/// The host image of `t`, whose miptree is `tree`, for a program that
/// samples it as `image`.
pub fn host_image(t: &Texture, tree: &Miptree, image: &Image) -> Result<HostImage, String> {
    // GZ26b2d: a multisampled texture is fetched sample by sample, from a
    // host image of its samples, of its one level.
    let samples = t.shape.samples;
    match (image.ms, samples > 1) {
        (true, false) => {
            return Err("a texture of one sample fetched as a multisampled texture".into());
        }
        (false, true) => {
            return Err(format!(
                "a multisampled texture of {samples} samples sampled as one of one sample"
            ));
        }
        (true, true) if t.sparse => {
            return Err("a sparse multisampled texture".into());
        }
        (true, true) if tree.levels.len() != 1 || t.first_level != 0 || t.last_level != 0 => {
            return Err(format!(
                "a multisampled texture of {} levels",
                tree.levels.len()
            ));
        }
        _ => {}
    }
    let mut format = host_format(t)?;
    if image.depth {
        if samples > 1 {
            return Err("a depth comparison of a multisampled texture".into());
        }
        format = depth_format(format)?;
    } else if samples == 1 {
        format = sampled_format(format);
    }
    if samples > 1 && format.decoded.is_some() {
        return Err("a multisampled texture of a block format".into());
    }
    if class(t.kind) != image.class {
        return Err(format!(
            "a texture of type {} sampled as {:?}",
            t.kind, image.class
        ));
    }
    let sh = &t.shape;
    let declared = (image.dim, image.arrayed);
    let (image_type, view_type, flags, extent, layers) = match (t.dimension, declared) {
        // Mesa lowers 1D to 2D (GZ10c), so a 1D descriptor is a 2D image of
        // one row.
        (Dimension::D1 | Dimension::D2, (DIM_2D, false)) => (
            vk::ImageType::TYPE_2D,
            vk::ImageViewType::TYPE_2D,
            vk::ImageCreateFlags::empty(),
            (sh.width, sh.height, 1),
            1,
        ),
        (Dimension::D1Array | Dimension::D2Array, (DIM_2D, true)) => (
            vk::ImageType::TYPE_2D,
            vk::ImageViewType::TYPE_2D_ARRAY,
            vk::ImageCreateFlags::empty(),
            (sh.width, sh.height, 1),
            sh.layers,
        ),
        (Dimension::D3, (DIM_3D, false)) => (
            vk::ImageType::TYPE_3D,
            vk::ImageViewType::TYPE_3D,
            vk::ImageCreateFlags::empty(),
            (sh.width, sh.height, sh.layers),
            1,
        ),
        (Dimension::Cube, (DIM_CUBE, false)) => (
            vk::ImageType::TYPE_2D,
            vk::ImageViewType::CUBE,
            vk::ImageCreateFlags::CUBE_COMPATIBLE,
            (sh.width, sh.height, 1),
            sh.layers,
        ),
        (Dimension::CubeArray, (DIM_CUBE, true)) => (
            vk::ImageType::TYPE_2D,
            vk::ImageViewType::CUBE_ARRAY,
            vk::ImageCreateFlags::CUBE_COMPATIBLE,
            (sh.width, sh.height, 1),
            sh.layers,
        ),
        (d, (dim, arrayed)) => {
            return Err(format!(
                "a texture of dimension {d:?} sampled as SPIR-V Dim {dim}{}",
                if arrayed { " arrayed" } else { "" }
            ));
        }
    };
    if layers == 0 || extent.0 == 0 || extent.1 == 0 || extent.2 == 0 {
        return Err(format!(
            "a texture of {} by {} by {}, {layers} layers",
            extent.0, extent.1, extent.2
        ));
    }
    // GZ28k: the depth image of a comparison swizzles nothing.
    let mut components = [
        vk::ComponentSwizzle::R,
        vk::ComponentSwizzle::G,
        vk::ComponentSwizzle::B,
        vk::ComponentSwizzle::A,
    ];
    if !image.depth {
        for (out, c) in components.iter_mut().zip(t.swizzle) {
            *out = match format.host_channel.get(usize::from(c)) {
                Some(&h) => component(h)?,
                None => component(c)?,
            };
        }
    }
    Ok(HostImage {
        format,
        image_type,
        view_type,
        flags,
        extent,
        levels: tree.levels.len() as u32,
        layers,
        first_level: t.first_level,
        view_levels: t.last_level - t.first_level + 1,
        components,
        samples,
    })
}

/// Whether `f` is one of the depth formats of [`depth_format`].
pub fn is_depth(f: vk::Format) -> bool {
    matches!(f, vk::Format::D32_SFLOAT | vk::Format::D16_UNORM)
}

/// The host depth format a comparison samples a texture of colour format
/// `f` as (GZ28k): the same bytes, a 32-bit float as `D32_SFLOAT` and a
/// 16-bit unorm as `D16_UNORM`; any other is refused by name.
pub fn depth_format(f: HostFormat) -> Result<HostFormat, String> {
    let format = match (f.format, f.decoded) {
        (vk::Format::R32_SFLOAT, None) => vk::Format::D32_SFLOAT,
        (vk::Format::R16_UNORM, None) => vk::Format::D16_UNORM,
        (other, _) => {
            return Err(format!(
                "a depth comparison of a texture of {other:?}, which is no depth format"
            ));
        }
    };
    Ok(HostFormat { format, ..f })
}

/// The host comparison of a sampler's raw `Compare func` (GZ28k).
pub fn compare_op(func: u64) -> vk::CompareOp {
    match func & 7 {
        0 => vk::CompareOp::LESS_OR_EQUAL,
        1 => vk::CompareOp::GREATER_OR_EQUAL,
        2 => vk::CompareOp::LESS,
        3 => vk::CompareOp::GREATER,
        4 => vk::CompareOp::EQUAL,
        5 => vk::CompareOp::NOT_EQUAL,
        6 => vk::CompareOp::ALWAYS,
        _ => vk::CompareOp::NEVER,
    }
}

/// The bytes of one texel of a [`blank_image`].
pub const BLANK_TEXEL: u64 = 4;

/// A host image of one zero texel a layer for a program that samples it as
/// `image` (GZ24): the element of a table of computed textures whose probe
/// found no key, which no sample reaches.
pub fn blank_image(image: &Image) -> Result<HostImage, String> {
    if image.ms {
        return Err("a multisampled texture".into());
    }
    let (format, chan) = match image.class {
        // GZ28k: the depth image of a comparison, one texel of 4 bytes.
        Class::Float if image.depth => (vk::Format::D32_SFLOAT, Chan::Float(32)),
        Class::Float => (vk::Format::R8G8B8A8_UNORM, Chan::Unorm(8)),
        Class::Uint => (vk::Format::R8G8B8A8_UINT, Chan::Uint(8)),
        Class::Sint => (vk::Format::R8G8B8A8_SINT, Chan::Sint(8)),
    };
    let (image_type, view_type, flags, extent, layers) = match (image.dim, image.arrayed) {
        (DIM_2D, false) => (
            vk::ImageType::TYPE_2D,
            vk::ImageViewType::TYPE_2D,
            vk::ImageCreateFlags::empty(),
            (1, 1, 1),
            1,
        ),
        (DIM_2D, true) => (
            vk::ImageType::TYPE_2D,
            vk::ImageViewType::TYPE_2D_ARRAY,
            vk::ImageCreateFlags::empty(),
            (1, 1, 1),
            1,
        ),
        (DIM_3D, false) => (
            vk::ImageType::TYPE_3D,
            vk::ImageViewType::TYPE_3D,
            vk::ImageCreateFlags::empty(),
            (1, 1, 1),
            1,
        ),
        (DIM_CUBE, arrayed) => (
            vk::ImageType::TYPE_2D,
            if arrayed {
                vk::ImageViewType::CUBE_ARRAY
            } else {
                vk::ImageViewType::CUBE
            },
            vk::ImageCreateFlags::CUBE_COMPATIBLE,
            (1, 1, 1),
            6,
        ),
        (dim, arrayed) => {
            return Err(format!(
                "a blank image of SPIR-V Dim {dim}{}",
                if arrayed { " arrayed" } else { "" }
            ));
        }
    };
    Ok(HostImage {
        format: HostFormat {
            format,
            decoded: None,
            chans: [chan; 4],
            host_channel: HOST_CHANNEL_IDENTITY,
        },
        image_type,
        view_type,
        flags,
        extent,
        levels: 1,
        layers,
        first_level: 0,
        view_levels: 1,
        components: [vk::ComponentSwizzle::IDENTITY; 4],
        samples: 1,
    })
}

/// The bytes and the one copy of a [`blank_image`]: zero.
pub fn blank_upload(image: &HostImage) -> (Vec<u8>, Vec<Copy>) {
    let bytes = BLANK_TEXEL * u64::from(image.layers);
    (
        vec![0u8; bytes as usize],
        vec![Copy {
            offset: 0,
            level: 0,
            extent: image.extent,
            layers: image.layers,
        }],
    )
}

/// One copy of a level into the image: where it is in the uploaded bytes,
/// the level, its extent and its layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Copy {
    pub offset: u64,
    pub level: u32,
    pub extent: (u32, u32, u32),
    pub layers: u32,
}

/// The copies of each level of `tree` from the bytes the cache keeps: the
/// host form, or the pixels GH6 decodes of it, level by level and layer by
/// layer.
pub fn copies(tree: &Miptree, image: &HostImage) -> Vec<Copy> {
    let three = image.image_type == vk::ImageType::TYPE_3D;
    let mut out = Vec::with_capacity(tree.levels.len());
    let mut at = 0u64;
    for (n, lv) in tree.levels.iter().enumerate() {
        let (depth, layers) = if three {
            (lv.layers, 1)
        } else {
            (1, lv.layers)
        };
        out.push(Copy {
            offset: match image.format.decoded {
                Some(_) => at,
                None => tree.host_offset(n as u32),
            },
            level: n as u32,
            // GZ26b2d: a multisampled texture's packed form, a pixel's
            // samples side by side, is one row of `samples` texels a pixel
            // of the one-sample image it is copied into.
            extent: (lv.width * image.samples, lv.height, depth),
            layers,
        });
        if let Some(d) = image.format.decoded {
            at += u64::from(lv.width)
                * u64::from(lv.height)
                * u64::from(lv.layers)
                * d.pixel_bytes() as u64;
        }
    }
    out
}

/// The border of a host sampler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HostBorder {
    Fixed(vk::BorderColor),
    Float([f32; 4]),
    Int([i32; 4]),
}

/// A host sampler, as values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostSampler {
    pub mag: vk::Filter,
    pub min: vk::Filter,
    pub mipmap: vk::SamplerMipmapMode,
    pub address: [vk::SamplerAddressMode; 3],
    pub min_lod: f32,
    pub max_lod: f32,
    /// The anisotropy to ask for, when more than 1.
    pub anisotropy: Option<f32>,
    pub border: HostBorder,
    /// A wrap of `MirroredClampToEdge`, which needs the device's feature.
    pub mirror_clamp: bool,
    /// The depth comparison of the sampler (GZ28k), which a `Dref` sample
    /// of a depth image takes.
    pub compare: Option<vk::CompareOp>,
    /// Unnormalised coordinates (GZ28r): the host's
    /// `unnormalizedCoordinates`, the sampler's `Pixel coordinates`.
    pub unnormalised: bool,
    /// A cube sampled without seamless filtering (the sampler's `Seamful
    /// cube maps`, Vulkan's `VK_SAMPLER_CREATE_NON_SEAMLESS_CUBE_MAP_BIT_EXT`),
    /// which needs the device's `VK_EXT_non_seamless_cube_map` (GZ28q).
    pub non_seamless: bool,
}

/// The create flags of the host sampler `h`: a cube filtered within one
/// face where the guest's sampler says `Seamful cube maps` (GZ28q). Without
/// the flag the host filters across the faces' edges, which a linear filter
/// or a mipmap level of a `non_seamless` case reaches.
pub fn sampler_flags(h: &HostSampler) -> vk::SamplerCreateFlags {
    if h.non_seamless {
        vk::SamplerCreateFlags::NON_SEAMLESS_CUBE_MAP_EXT
    } else {
        vk::SamplerCreateFlags::empty()
    }
}

fn sign_extend(v: u32, bits: u8) -> i32 {
    let shift = 32 - u32::from(bits);
    ((v << shift) as i32) >> shift
}

pub(super) fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let frac = f32::from(h & 0x3ff);
    sign * match exp {
        0 => frac * 2f32.powi(-24),
        31 if frac == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        e => (1.0 + frac / 1024.0) * 2f32.powi(e - 15),
    }
}

/// The colour of a custom border's four words in channels `chans`, as the
/// host's custom border colour.
pub fn custom_border(
    words: [u32; 4],
    chans: [Chan; 4],
    class: Class,
) -> Result<HostBorder, String> {
    if class == Class::Float {
        let mut out = [0f32; 4];
        for ((o, w), c) in out.iter_mut().zip(words).zip(chans) {
            *o = match c {
                Chan::None => 0.0,
                Chan::Unorm(b) => (w & ((1u64 << b) - 1) as u32) as f32 / ((1u64 << b) - 1) as f32,
                Chan::Snorm(b) => {
                    (sign_extend(w, b) as f32 / ((1u32 << (b - 1)) - 1) as f32).max(-1.0)
                }
                Chan::Float(32) => f32::from_bits(w),
                Chan::Float(_) => half(w as u16),
                Chan::Uint(_) | Chan::Sint(_) => {
                    return Err("a float border in integer channels".into());
                }
            };
        }
        if chans == [Chan::None; 4] {
            return Err("a custom border on a format whose channels Mesa does not pack".into());
        }
        return Ok(HostBorder::Float(out));
    }
    let mut out = [0i32; 4];
    for ((o, w), c) in out.iter_mut().zip(words).zip(chans) {
        *o = match c {
            Chan::None => 0,
            Chan::Uint(32) | Chan::Sint(32) => w as i32,
            Chan::Uint(b) => (w & ((1u32 << b) - 1)) as i32,
            Chan::Sint(b) => sign_extend(w, b),
            _ => return Err("an integer border in normalised channels".into()),
        };
    }
    Ok(HostBorder::Int(out))
}

/// A custom border of memory channels as the host components that hold
/// them (GZ28r): a border replaces the texel before the view's swizzle.
fn to_host_components(border: HostBorder, host_channel: [u8; 4]) -> HostBorder {
    fn put<T: std::marker::Copy + Default>(v: [T; 4], host_channel: [u8; 4]) -> [T; 4] {
        let mut out = [T::default(); 4];
        for (m, h) in host_channel.into_iter().enumerate() {
            out[usize::from(h)] = v[m];
        }
        out
    }
    match border {
        HostBorder::Float(v) => HostBorder::Float(put(v, host_channel)),
        HostBorder::Int(v) => HostBorder::Int(put(v, host_channel)),
        fixed => fixed,
    }
}

fn filter(f: Filter, class: Class) -> vk::Filter {
    // The host filters no integer texture linearly; GL leaves one that asks
    // for it incomplete, so nothing is lost.
    match (f, class) {
        (Filter::Linear, Class::Float) => vk::Filter::LINEAR,
        _ => vk::Filter::NEAREST,
    }
}

fn address(w: Wrap) -> Result<vk::SamplerAddressMode, String> {
    Ok(match w {
        Wrap::ClampToEdge => vk::SamplerAddressMode::CLAMP_TO_EDGE,
        Wrap::Repeat => vk::SamplerAddressMode::REPEAT,
        Wrap::MirroredRepeat => vk::SamplerAddressMode::MIRRORED_REPEAT,
        Wrap::ClampToBorder => vk::SamplerAddressMode::CLAMP_TO_BORDER,
        Wrap::MirroredClampToEdge => vk::SamplerAddressMode::MIRROR_CLAMP_TO_EDGE,
        Wrap::ClampGl => return Err("a wrap of GL's clamp".into()),
    })
}

/// The sampler `s` as a program of interface `i` uses it. A sampler's
/// comparison is that of the samples with a reference, the `shadow` form
/// of `smpf` (Mesa's and applegpu's tables), the only ones for which
/// Vulkan defines a sampler that compares. Where no sample of the program
/// has one, `s` compares nothing: G41 (card #2918, GPU YC12), Apple's
/// driver enables the comparison `Never` in the samplers of the window
/// server's draws, whose programs have no `shadow` sample. `Never` is the
/// default of Metal's `MTLSamplerDescriptor.compareFunction`.
///
/// `of`: the module's sampler that `s` is for, whose samples are known (G2270,
/// card #3571: a program with one comparing sample has other samplers too).
/// `None`: an element of an array of samplers, of which the program chooses as
/// it runs. There one comparing sample of the program
/// (`Interface::compares`) keeps them all as they are.
pub fn sampler_of_program(
    s: Sampler,
    i: &Interface,
    of: Option<&vmlab_hv_agx::translate::Sampler>,
) -> Sampler {
    let compares = of.map_or(i.compares, |of| of.compares);
    Sampler {
        compare: s.compare.filter(|_| compares),
        ..s
    }
}

/// The sampler that gives the module the texels of the bicubic `s`, each at its
/// centre and of level 0 (G2398): the same wrap and nearest filters.
pub fn of_texels(s: Sampler) -> Sampler {
    Sampler {
        magnify: Filter::Nearest,
        minify: Filter::Nearest,
        max_anisotropy: 1,
        ..s
    }
}

/// F3 of card #2929: Vulkan allows a sampler of unnormalised coordinates on
/// a 1D or a 2D view alone (`VUID-vkCmdDraw-None-08609`), so the host
/// sampler `h` of the module's sampler `s` is refused by name when a sample
/// through it is of an array, a cube or a 3D image.
///
/// N1 of #2944: a sampler of an array (`Interface::heap_samplers` or
/// `Interface::table_samplers`), of which the program chooses the element
/// as it runs, is checked against every view that the program samples
/// through that array, because nothing says at the launch which sample
/// takes which element. Such an array holds the samplers that the
/// program's own words bind, or those that its probe reached. The job's
/// sampler heap is not checked: it holds the samplers of every program of
/// the job, so an unnormalised one in it says nothing of this program, and
/// the handle in the register is known only to the thread.
pub fn check_views(h: &HostSampler, plain_2d: bool) -> Result<(), String> {
    if h.unnormalised && !plain_2d {
        return Err(
            "a sampler of unnormalised coordinates on a view that is an array, a cube or 3D".into(),
        );
    }
    Ok(())
}

/// The host sampler `h` for the views that the module samples through its
/// sampler `s` ([`check_views`]). G523 (card #3046): where the module divides
/// the coordinates by the size of the view, it is the same sampler of
/// normalised ones.
pub fn of_views(
    h: HostSampler,
    s: &vmlab_hv_agx::translate::Sampler,
) -> Result<HostSampler, String> {
    let h = HostSampler {
        unnormalised: h.unnormalised && !s.divided,
        ..h
    };
    check_views(&h, s.plain_2d).map(|()| h)
}

/// The host sampler of `s`, whose custom border words are `border`, for
/// textures of `class`; `pair` is the one texture the shader samples, which a
/// custom border is packed for.
pub fn host_sampler(
    s: &Sampler,
    border: Option<[u32; 4]>,
    class: Class,
    pair: Option<&HostImage>,
) -> Result<HostSampler, String> {
    // G2398: the host has no such filter. The samplers whose texels the module
    // takes itself come here as nearest ones ([`of_texels`]).
    if [s.magnify, s.minify].contains(&Filter::Bicubic) {
        // G2470 (card #3597): with the fields that say which form it is.
        return Err(format!(
            "a bicubic sampler of a form that the module does not filter (G2398): magnify {:?}, minify {:?}, mip {:?}, wrap {:?}, pixel coordinates {}, anisotropy {}, level of detail {} to {}, compare {:?} (G2470)",
            s.magnify,
            s.minify,
            s.mip,
            s.wrap,
            s.pixel_coordinates,
            s.max_anisotropy,
            s.min_lod,
            s.max_lod,
            s.compare
        ));
    }
    // GZ28r: a sampler of `Pixel coordinates` is Vulkan's of unnormalised
    // coordinates, which Mesa's Vulkan driver packs so
    // (`hk_sampler.c`, `pack_sampler`). Vulkan allows it only on the base
    // level, with one filter, a wrap of the edge or the border on the two
    // axes it reads and no comparison; the guest's own driver held the
    // guest to those rules, and a sampler that breaks them is refused by
    // name rather than given to the host. Its host form reads the base
    // level alone: no anisotropy and a level of detail of 0.
    if s.pixel_coordinates {
        if let Some(w) = s.wrap[..2]
            .iter()
            .find(|w| !matches!(w, Wrap::ClampToEdge | Wrap::ClampToBorder))
        {
            return Err(format!(
                "a sampler of unnormalised coordinates with a wrap of {w:?}"
            ));
        }
        if s.compare.is_some() {
            return Err("a sampler of unnormalised coordinates with a depth comparison".into());
        }
    }
    let address = [
        address(s.wrap[0])?,
        address(s.wrap[1])?,
        address(s.wrap[2])?,
    ];
    let int = class != Class::Float;
    let border = match s.border {
        Border::TransparentBlack if int => {
            HostBorder::Fixed(vk::BorderColor::INT_TRANSPARENT_BLACK)
        }
        Border::TransparentBlack => HostBorder::Fixed(vk::BorderColor::FLOAT_TRANSPARENT_BLACK),
        Border::OpaqueBlack if int => HostBorder::Fixed(vk::BorderColor::INT_OPAQUE_BLACK),
        Border::OpaqueBlack => HostBorder::Fixed(vk::BorderColor::FLOAT_OPAQUE_BLACK),
        Border::OpaqueWhite if int => HostBorder::Fixed(vk::BorderColor::INT_OPAQUE_WHITE),
        Border::OpaqueWhite => HostBorder::Fixed(vk::BorderColor::FLOAT_OPAQUE_WHITE),
        Border::Custom => {
            let words = border
                .ok_or("a custom border in a compact sampler array, which has no room for it")?;
            let image = pair.ok_or(
                "a custom border in a shader that samples more than one texture, which the border is packed for one of",
            )?;
            if !image.identity() {
                return Err("a custom border under a swizzle".into());
            }
            let border = custom_border(words, image.format.chans, class)?;
            to_host_components(border, image.format.host_channel)
        }
    };
    let (mipmap, min_lod, max_lod) = match s.mip {
        MipFilter::None => (vk::SamplerMipmapMode::NEAREST, 0.0, 0.25),
        MipFilter::Nearest => (vk::SamplerMipmapMode::NEAREST, s.min_lod, s.max_lod),
        MipFilter::Linear => (vk::SamplerMipmapMode::LINEAR, s.min_lod, s.max_lod),
    };
    let mipmap = if int {
        vk::SamplerMipmapMode::NEAREST
    } else {
        mipmap
    };
    if s.pixel_coordinates {
        let f = filter(s.magnify, class);
        return Ok(HostSampler {
            mag: f,
            min: f,
            mipmap: vk::SamplerMipmapMode::NEAREST,
            address,
            min_lod: 0.0,
            max_lod: 0.0,
            anisotropy: None,
            border,
            mirror_clamp: false,
            compare: None,
            unnormalised: true,
            non_seamless: s.seamful_cubes,
        });
    }
    Ok(HostSampler {
        mag: filter(s.magnify, class),
        min: filter(s.minify, class),
        mipmap,
        address,
        min_lod,
        max_lod: max_lod.max(min_lod),
        anisotropy: (s.max_anisotropy > 1 && !int).then_some(s.max_anisotropy as f32),
        border,
        mirror_clamp: s.wrap.contains(&Wrap::MirroredClampToEdge),
        compare: s.compare.map(compare_op),
        unnormalised: false,
        non_seamless: s.seamful_cubes,
    })
}
