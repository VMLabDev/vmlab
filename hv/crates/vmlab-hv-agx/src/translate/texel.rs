//! Images by address in a kernel (GS2 GP-g, card GZ16c of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GD14, GH10).
//!
//! An `imgw` or an `smpi` load (`rw`) through a texture state slot that the
//! device names in [`super::Bindings::address_images`] reads and writes the
//! texel's bytes in guest memory, through the address table of GD4, with
//! the conversion of the format done in the shader. The device names a
//! slot so in two cases:
//!
//! - the kernel holds an image atomic (`flush_memory_to_texture`, GZ16b):
//!   its atomics reach the image's bytes by address, so a host copy would
//!   not see them, and they would not see a store into a host copy;
//! - the image's format has no host storage image (GH10): sRGB, the packed
//!   16-bit formats, E5B9G9R9 where the host does not bind it.
//!
//! **The texel's place** is [`TexelLayout::offset`], the arithmetic of the
//! model's `Miptree::offset` for one level of one image, with the terms the
//! device reads from the descriptor written into the module as constants:
//! the level's address, the layer stride, the bytes of an element, and the
//! linear row stride or the tile and the tiles of a row. A translation is
//! made for each launch (`compute::translate`), so the terms of the
//! descriptor the launch names are known when it is made. A coordinate past
//! the level's width, height or layers stores nothing and loads zero.
//!
//! **The format** is a [`TexelFormat`]: channels at bit offsets from the
//! texel's first byte, each unorm, snorm, uint, sint or float, or one of the
//! two packed float formats (R11G11B10 and the shared exponent of
//! E5B9G9R9), with sRGB on the colour channels of an 8-bit unorm format,
//! the memory channel each component of a store goes to, and the channel
//! or constant each component of a load reads. [`TexelFormat::encode`] and
//! [`TexelFormat::decode`] are the same conversions in Rust, operation for
//! operation, so a test can say what a texel holds. The conversions are
//! those of the Vulkan specification (the conversion of a float to a
//! normalised integer rounds to the nearest even, sRGB is the curve of its
//! chapter on colour spaces), and of `EXT_packed_float` and
//! `EXT_texture_shared_exponent` for the two packed formats.
//!
//! **A multisampled image** (GZ26b2e) is reached by address only: a pixel
//! is its samples side by side, sample 0 first ([`TexelLayout::samples`]),
//! and a coordinate of dimension `2d_ms` or `2d_ms_array` names the sample
//! in the low 16 bits of the word after the pixel and the layer in its high
//! 16 bits. A sample past the image's loads zero and stores nothing. Mesa's
//! `libagx_decompress` loads each sample of a compressed attachment so.
//!
//! A texel of fewer than four bytes shares its word with others: its store
//! is an atomic AND that clears its bits and an atomic OR that sets them,
//! as GZ15 stores a byte of local memory.

use super::sample::Shape;
use super::{Class, Tx, alu::u64_type, class_type, vec4};
use crate::exec::{f16_to_f32, f32_to_f16};
use crate::isa::{Instr, Kind, Operand};
use crate::spirv::{Id, Type, num, op, u32_type};

const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
const OP_CONVERT_U_TO_PTR: u16 = 120;
const OP_ATOMIC_AND: u16 = 240;
const OP_ATOMIC_OR: u16 = 241;
const SCOPE_DEVICE: u32 = 1;

/// A load swizzle that reads the constant one (the descriptor's encoding).
pub const SWIZZLE_ONE: u8 = 4;
/// A load swizzle that reads zero.
pub const SWIZZLE_ZERO: u8 = 5;

/// How a channel holds its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChannelKind {
    Unorm,
    Snorm,
    Uint,
    Sint,
    Float,
    /// G282 (card #2997): a number `n` of ten bits of an extended range
    /// format that is the value `(n - 384) / 510`, as Apple's public
    /// documentation of `MTLPixelFormat.bgra10_xr` gives it.
    Extended,
    /// The alpha of such a format: the same numbers, always clamped to 0
    /// to 1.
    ExtendedAlpha,
    /// G2552 (card #3640): the bits beside the colour of the 32-bit form of
    /// such a format, which has no alpha: a store sets them, as the store of a
    /// render target does (`xr::Tables::narrow` of the device), and a load
    /// reads one.
    Ones,
}

/// One channel of a texel: its kind, its bits, and its first bit from the
/// texel's first byte, little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Channel {
    pub kind: ChannelKind,
    pub bits: u32,
    pub shift: u32,
}

/// How a texel's channels are packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Encoding {
    /// Memory channels 0 to 3, each at its own bits.
    Channels([Option<Channel>; 4]),
    /// Three unsigned floats of 11, 11 and 10 bits, R in the low bits.
    Rg11B10F,
    /// Three 9-bit mantissas and a shared 5-bit exponent, R in the low bits.
    Rgb9E5,
}

/// The format of a texel by address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TexelFormat {
    /// The bytes of a texel: 1, 2, 4, 8 or 16.
    pub bytes: u32,
    pub encoding: Encoding,
    /// The colour channels (0 to 2) of an 8-bit unorm format are sRGB.
    pub srgb: bool,
    /// The memory channel each component of a store goes to; one past the
    /// format's channels is dropped; a channel that several of the stored
    /// components name takes the first of them (GZ28l, GZ28m).
    pub store_swizzle: [u8; 4],
    /// What each component of a load reads: a memory channel (0 to 3),
    /// [`SWIZZLE_ONE`] or [`SWIZZLE_ZERO`]. A channel the format lacks
    /// reads zero, and one for the fourth.
    pub load_swizzle: [u8; 4],
    /// G101 (card #2957): a store rounds toward zero, not to the nearest:
    /// the `round` field of an image write, bit 53, as applegpu's table
    /// gives it (`rte`, `rtz`). It is of the instruction, not of the
    /// image, and [`Self::check_toward_zero`] says which formats take it.
    /// G490 (card #3036) applies this mode only to floating point channels.
    /// Normalised channels round to nearest in either mode. The Mac runs
    /// compared only rgba8, bgra8 and bgra10xr. For signed and 16-bit
    /// normalised formats this follows from the Metal specification.
    pub toward_zero: bool,
}

/// The tiling of one level, as `Miptree::offset` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TexelTiling {
    /// Rows of `stride` bytes.
    Linear { stride: u32 },
    /// Tiles of `tile.0` by `tile.1` elements, both powers of two, in rows
    /// of `across` tiles; Morton order inside a tile.
    Tiled { tile: (u32, u32), across: u32 },
}

/// Where the texels of one level of an image are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TexelLayout {
    /// The GPU address of the level's first layer.
    pub base: u64,
    pub layer_stride: u64,
    /// The bytes of an element (the texel): of a multisampled image, of
    /// one sample.
    pub bytes: u32,
    /// The level in texels, and its layers (a 3D level's slices).
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub tiling: TexelTiling,
    /// The samples of a pixel (GZ26b2e): 1, or 2 or 4 of a multisampled
    /// image, whose pixel is its samples side by side, sample 0 first
    /// (`Miptree::sample_offset`).
    pub samples: u32,
}

/// An image a kernel reaches by address through a texture state slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AddressImage {
    pub slot: u32,
    pub format: TexelFormat,
    pub layout: TexelLayout,
}

impl AddressImage {
    /// The image without its place and its size ([`TexelLayout::form`]).
    pub fn form(self) -> Self {
        let layout = self.layout.form();
        Self { layout, ..self }
    }

    /// The image as a store with `rtz` sees it (G101): its format rounds
    /// toward zero where it can, and is refused where no run showed it.
    pub(super) fn rounded(self, toward_zero: bool) -> Result<Self, String> {
        if !toward_zero {
            return Ok(self);
        }
        self.format.check_toward_zero()?;
        let format = TexelFormat {
            toward_zero,
            ..self.format
        };
        Ok(Self { format, ..self })
    }
}

/// The bits of `v` spread to the even bit positions (`Miptree`'s).
fn spread(v: u32) -> u64 {
    let mut out = 0u64;
    for bit in 0..16 {
        out |= u64::from((v >> bit) & 1) << (2 * bit);
    }
    out
}

/// The words of one image at [`Interface::image_words`](super::Interface): what
/// [`TexelLayout::words`] gives.
pub const IMAGE_WORDS: u32 = 12;

impl TexelLayout {
    /// What a module with [`Bindings::image_words`](super::Bindings) holds of
    /// the layout: the kind of its tiling, the bytes of an element and the
    /// samples. Two images of one form have one module (G3020, card #3707).
    pub fn form(&self) -> Self {
        Self {
            base: 0,
            layer_stride: 0,
            width: 0,
            height: 0,
            layers: 0,
            tiling: match self.tiling {
                TexelTiling::Linear { .. } => TexelTiling::Linear { stride: 0 },
                TexelTiling::Tiled { .. } => TexelTiling::Tiled {
                    tile: (1, 1),
                    across: 0,
                },
            },
            ..*self
        }
    }

    /// The rest of the layout, as such a module reads it: the base and the
    /// layer stride, low word first, the width, the height, the layers, the
    /// bytes of a row or the tiles of one, and the shifts of a tile's width
    /// and height.
    pub fn words(&self) -> Result<[u32; IMAGE_WORDS as usize], String> {
        self.check()?;
        let (across, tile) = match self.tiling {
            TexelTiling::Linear { stride } => (stride, (1, 1)),
            TexelTiling::Tiled { tile, across } => (across, tile),
        };
        Ok([
            self.base as u32,
            (self.base >> 32) as u32,
            self.layer_stride as u32,
            (self.layer_stride >> 32) as u32,
            self.width,
            self.height,
            self.layers,
            across,
            tile.0.trailing_zeros(),
            tile.1.trailing_zeros(),
            0,
            0,
        ])
    }

    /// The offset of texel (`x`, `y`) of `layer` from [`TexelLayout::base`]:
    /// what the module computes.
    pub fn offset(&self, x: u32, y: u32, layer: u32) -> u64 {
        self.sample_offset(x, y, layer, 0)
    }

    /// The offset of sample `sample` of pixel (`x`, `y`) of `layer` from
    /// [`TexelLayout::base`] (GZ26b2e): the pixel's place in elements of
    /// all its samples, then the sample's.
    pub fn sample_offset(&self, x: u32, y: u32, layer: u32, sample: u32) -> u64 {
        let bytes = u64::from(self.bytes) * u64::from(self.samples);
        let base = u64::from(layer) * self.layer_stride + u64::from(sample) * u64::from(self.bytes);
        match self.tiling {
            TexelTiling::Linear { stride } => {
                base + u64::from(y) * u64::from(stride) + u64::from(x) * bytes
            }
            TexelTiling::Tiled {
                tile: (tw, th),
                across,
            } => {
                let index = u64::from(y / th) * u64::from(across) + u64::from(x / tw);
                let inside = spread(x % tw) | spread(y % th) << 1;
                base + (index * u64::from(tw * th) + inside) * bytes
            }
        }
    }

    fn check(&self) -> Result<(), String> {
        if !matches!(self.bytes, 1 | 2 | 4 | 8 | 16) {
            return Err(format!("a texel of {} bytes", self.bytes));
        }
        if !matches!(self.samples, 1 | 2 | 4) {
            return Err(format!("an image of {} samples", self.samples));
        }
        if self.samples > 1 && !matches!(self.tiling, TexelTiling::Tiled { .. }) {
            return Err("a linear image of samples, which Mesa does not lay out".into());
        }
        if let TexelTiling::Tiled { tile: (tw, th), .. } = self.tiling
            && (!tw.is_power_of_two() || !th.is_power_of_two() || tw > 1 << 15 || th > 1 << 15)
        {
            return Err(format!("a tile of {tw} by {th}, not powers of two"));
        }
        Ok(())
    }
}

fn mask(bits: u32) -> u32 {
    if bits >= 32 {
        u32::MAX
    } else {
        (1 << bits) - 1
    }
}

/// The largest value of an unsigned normalised channel of `bits`, and of a
/// signed one.
fn unorm_max(bits: u32) -> f32 {
    mask(bits) as f32
}

fn snorm_max(bits: u32) -> f32 {
    mask(bits - 1) as f32
}

/// The number of the value 0 in a channel of the extended range, the
/// numbers from 0 to 1, and the largest number.
const EXTENDED_ZERO: f32 = 384.0;
const EXTENDED_ONE: f32 = 510.0;
const EXTENDED_MAX: f32 = 1023.0;

/// The largest finite value of the shared exponent format.
const RGB9E5_MAX: f32 = 65408.0;
const SRGB_LINEAR_TOP: f32 = 0.003_130_8;
const SRGB_ENCODED_TOP: f32 = 0.040_45;

/// The Rust model of each conversion: the same operations as the module.
mod model {
    use super::*;

    pub fn clamp01(f: f32) -> f32 {
        let x = if f > 0.0 { f } else { 0.0 };
        if x < 1.0 { x } else { 1.0 }
    }

    pub fn unorm(f: f32, bits: u32) -> u32 {
        (clamp01(f) * unorm_max(bits)).round_ties_even() as u32
    }

    /// The number of an extended range channel, clamped to its ten bits (a
    /// NaN is 0).
    pub fn extended(f: f32) -> u32 {
        let x = f * EXTENDED_ONE + EXTENDED_ZERO;
        let x = if x > 0.0 { x } else { 0.0 };
        let x = if x < EXTENDED_MAX { x } else { EXTENDED_MAX };
        x.round_ties_even() as u32
    }

    pub fn extended_back(n: u32) -> f32 {
        (n as f32 - EXTENDED_ZERO) / EXTENDED_ONE
    }

    pub fn snorm(f: f32, bits: u32) -> u32 {
        let x = if f > -1.0 { f } else { -1.0 };
        let x = if x < 1.0 { x } else { 1.0 };
        let x = if f.is_nan() { 0.0 } else { x };
        ((x * snorm_max(bits)).round_ties_even() as i32 as u32) & mask(bits)
    }

    /// The half float nearest to `f`, or with `toward_zero` (G443) the one
    /// before it when that is further from zero than `f`: the bits of a half
    /// float less 1 are the next one toward zero, and those of an infinity
    /// less 1 the largest finite one.
    pub fn half(f: f32, toward_zero: bool) -> u32 {
        let h = f32_to_f16(f);
        let past = toward_zero && f16_to_f32(h).abs() > f.abs();
        u32::from(h) - u32::from(past)
    }

    pub fn srgb(f: f32) -> f32 {
        let c = clamp01(f);
        let lo = c * 12.92;
        let hi = (c.log2() * (1.0 / 2.4)).exp2() * 1.055 - 0.055;
        if c <= SRGB_LINEAR_TOP { lo } else { hi }
    }

    pub fn linear(c: f32) -> f32 {
        let lo = c * (1.0 / 12.92);
        let hi = (((c + 0.055) * (1.0 / 1.055)).log2() * 2.4).exp2();
        if c <= SRGB_ENCODED_TOP { lo } else { hi }
    }

    /// The 11-bit unsigned float for `k` 4 and the 10-bit one for `k` 5,
    /// from the float's bits in integer steps (GZ31e): its exponent
    /// rebiased and its mantissa rounded to the nearest even once, a value
    /// past the largest finite one that largest, one below the least
    /// denormal half of it or less 0, a negative value or zero 0, and an
    /// infinity an infinity. A NaN keeps the top bits of its mantissa (1
    /// when they are 0), so a value that came from the format goes back to
    /// the same bits, a NaN and a denormal included: Mesa's copy of an
    /// image into this format unpacks the source's bits to floats and
    /// stores them, and the copy is bitwise (`hk_cmd_meta.c`).
    ///
    /// G2553: with `toward_zero` the rounding is a cut.
    pub fn ufloat(f: f32, k: u32, toward_zero: bool) -> u32 {
        let mb = 10 - k;
        let b = f.to_bits();
        let e = (b >> 23) & 0xff;
        let m = b & 0x7f_ffff;
        let inf = 0x1f << mb;
        if e == 0xff && m != 0 {
            let top = m >> (23 - mb);
            return inf | if top == 0 { 1 } else { top };
        }
        if b >> 31 != 0 || b == 0 {
            return 0;
        }
        if e == 0xff {
            return inf;
        }
        let (v, s, base) = if e > 112 {
            (m, 23 - mb, (e - 112) << mb)
        } else {
            ((1 << 23) | m, 136 - mb - e, 0)
        };
        if s > 31 {
            return 0;
        }
        let q = v >> s;
        let rem = v & ((1 << s) - 1);
        let half = 1 << (s - 1);
        let up = u32::from(!toward_zero && (rem > half || (rem == half && q & 1 == 1)));
        let r = base + q + up;
        if r >= inf { inf - 1 } else { r }
    }

    /// The bits of the float of the unsigned float `v` of `10 - k`
    /// mantissa bits and 5 exponent bits, in integer operations (GZ33a):
    /// a NaN keeps every bit of its payload, quiet or signalling, a
    /// denormal is normalised and an infinity stays one. A conversion
    /// through a half float (`UnpackHalf2x16`) is not used: Vulkan leaves
    /// what it does to a NaN's bits open, and llvmpipe quiets a
    /// signalling one where RADV keeps it (E1 of GZ32p).
    pub fn ufloat_back(v: u32, k: u32) -> u32 {
        let mb = 10 - k;
        let e = v >> mb;
        let m = v & ((1 << mb) - 1);
        match (e, m) {
            (0, 0) => 0,
            (0, m) => {
                let p = 31 - m.leading_zeros();
                ((p + 113 - mb) << 23) | ((m << (23 - p)) & 0x7f_ffff)
            }
            (31, m) => 0x7f80_0000 | m << (23 - mb),
            (e, m) => ((e + 112) << 23) | m << (23 - mb),
        }
    }

    /// 2 to the power `e`, for `e` from -126 to 127.
    pub fn pow2(e: i32) -> f32 {
        f32::from_bits(((e + 127) as u32) << 23)
    }

    /// G2553: with `toward_zero` nothing is added before the cut.
    pub fn rgb9e5(c: [f32; 3], toward_zero: bool) -> u32 {
        let half = if toward_zero { 0.0 } else { 0.5 };
        let c = c.map(|f| {
            let x = if f > 0.0 { f } else { 0.0 };
            if x < RGB9E5_MAX { x } else { RGB9E5_MAX }
        });
        let m = if c[1] > c[2] { c[1] } else { c[2] };
        let m = if c[0] > m { c[0] } else { m };
        let e = ((m.to_bits() >> 23) & 0xff) as i32 - 127;
        let e = if e > -16 { e } else { -16 };
        let es = e + 16;
        let maxm = (m * pow2(24 - es) + half).floor() as u32;
        let es = if maxm == 512 { es + 1 } else { es };
        let scale = pow2(24 - es);
        let [r, g, b] = c.map(|x| (x * scale + half).floor() as u32);
        r | g << 9 | b << 18 | (es as u32) << 27
    }

    pub fn rgb9e5_back(w: u32) -> [f32; 3] {
        let scale = pow2((w >> 27) as i32 - 24);
        [0, 9, 18].map(|s| ((w >> s) & 0x1ff) as f32 * scale)
    }
}

impl TexelFormat {
    /// The packed format of a `load` or a `store` of the ISA, or `None`
    /// for another: one 32-bit element holds every channel, R in the low
    /// bits, and a mask leaves a component out but does not move the
    /// others (Mesa's `ail_isa_format_supports_mask` is false for the
    /// three).
    ///
    /// GZ28r: the packed floats `rg11b10f` and `rgb9e5`. Mesa's meta copy
    /// of an image and a buffer (`hk_cmd_meta.c`, `load_store_formatted`)
    /// loads and stores these formats natively, four 32-bit components
    /// with a mask of all four; the fourth component of a load, which the
    /// format lacks, reads one, as a missing alpha does in Vulkan (an
    /// assumption: no source says what the chip gives there, and the copy
    /// drops it).
    ///
    /// GZ31c: `rgb10a2` is `R10G10B10A2_UNORM` and nothing else
    /// (`AIL_ISA_FORMAT_RGB10A2` of Mesa's `layout.h`): three 10-bit unorm
    /// channels and a 2-bit unorm alpha. The ISA names no uint or snorm
    /// form of it. The meta copy takes every format of those channels,
    /// the uint and sint ones too, through `R10G10B10A2_UNORM`
    /// (`canonical_format_pipe`), whose conversion to a float and back
    /// gives each channel's bits again.
    ///
    /// G2560 (card #3640): `srgba8` is four 8-bit unorm channels, the colour of
    /// them in the curve of sRGB.
    pub fn isa_packed(isa_format: &str) -> Option<TexelFormat> {
        let (encoding, alpha) = match isa_format {
            "rg11b10f" => (Encoding::Rg11B10F, SWIZZLE_ONE),
            "rgb9e5" => (Encoding::Rgb9E5, SWIZZLE_ONE),
            "rgb10a2" => {
                let c = |bits, shift| {
                    Some(Channel {
                        kind: ChannelKind::Unorm,
                        bits,
                        shift,
                    })
                };
                (
                    Encoding::Channels([c(10, 0), c(10, 10), c(10, 20), c(2, 30)]),
                    3,
                )
            }
            "srgba8" => {
                let c = |m: u32| {
                    Some(Channel {
                        kind: ChannelKind::Unorm,
                        bits: 8,
                        shift: 8 * m,
                    })
                };
                (Encoding::Channels([c(0), c(1), c(2), c(3)]), 3)
            }
            _ => return None,
        };
        Some(TexelFormat {
            bytes: 4,
            encoding,
            srgb: isa_format == "srgba8",
            store_swizzle: [0, 1, 2, 3],
            toward_zero: false,
            load_swizzle: [0, 1, 2, alpha],
        })
    }

    /// GZ31j: the normalised format of a `load` of the ISA (`u8norm`,
    /// `s8norm`, `u16norm`, `s16norm`), or `None` for another, as the
    /// format of one component: an element of 1 or 2 bytes, its one
    /// channel a unorm or snorm of 8 or 16 bits. Each component of the
    /// mask is the next element, as for `i8` and `i16`. Mesa's VS prolog
    /// loads an 8-bit or 16-bit normalised attribute so
    /// (`agx_nir_lower_vbo`). A unorm channel reads its value over its
    /// largest, a snorm one its value over its largest positive value and
    /// at least -1, Vulkan's conversions.
    pub fn isa_norm(isa_format: &str) -> Option<TexelFormat> {
        let (kind, bits) = match isa_format {
            "u8norm" => (ChannelKind::Unorm, 8),
            "s8norm" => (ChannelKind::Snorm, 8),
            "u16norm" => (ChannelKind::Unorm, 16),
            "s16norm" => (ChannelKind::Snorm, 16),
            _ => return None,
        };
        Some(TexelFormat {
            bytes: bits / 8,
            encoding: Encoding::Channels([
                Some(Channel {
                    kind,
                    bits,
                    shift: 0,
                }),
                None,
                None,
                None,
            ]),
            srgb: false,
            store_swizzle: [0, 1, 2, 3],
            toward_zero: false,
            load_swizzle: [0, SWIZZLE_ZERO, SWIZZLE_ZERO, SWIZZLE_ONE],
        })
    }

    /// The class of the values the shader holds.
    pub fn class(&self) -> Class {
        match self.encoding {
            Encoding::Channels(c) => match c.iter().flatten().next().map(|c| c.kind) {
                Some(ChannelKind::Uint) => Class::Uint,
                Some(ChannelKind::Sint) => Class::Sint,
                _ => Class::Float,
            },
            _ => Class::Float,
        }
    }

    /// G101: whether a store that rounds toward zero is of a format whose
    /// conversion here can: normalised channels (G490) and 32-bit floats,
    /// which it does not change, and half floats (G443, card #3018, seen in the session of
    /// a user). An integer has no fraction to round, so its store is the same
    /// in either mode (G2391, card #3580): a kernel of 27.3.1 writes a block of
    /// 32-bit integers with the mode set (TR). The packed floats take it too
    /// (G2553, card #3640): a kernel of our own that writes them has the mode.
    pub(super) fn check_toward_zero(&self) -> Result<(), String> {
        let rounds = |c: &Channel| match c.kind {
            ChannelKind::Float => matches!(c.bits, 16 | 32),
            _ => true,
        };
        match self.encoding {
            Encoding::Channels(chans) if !chans.iter().flatten().all(rounds) => Err(format!(
                "rtz into {:?}: a float of other than 16 or 32 bits (G101)",
                self.encoding
            )),
            _ => Ok(()),
        }
    }

    /// Whether the module can convert the format, or why not.
    pub fn check(&self) -> Result<(), String> {
        if !matches!(self.bytes, 1 | 2 | 4 | 8 | 16) {
            return Err(format!("a texel of {} bytes", self.bytes));
        }
        match self.encoding {
            Encoding::Channels(chans) => {
                let class = self.class();
                if chans.iter().all(Option::is_none) {
                    return Err("a format of no channel".into());
                }
                for c in chans.iter().flatten() {
                    let fits = c.bits >= 1
                        && c.bits <= 32
                        && (c.shift % 32) + c.bits <= 32
                        && c.shift + c.bits <= 8 * self.bytes;
                    if !fits {
                        return Err(format!(
                            "a channel of {} bits at bit {} of a {}-byte texel",
                            c.bits, c.shift, self.bytes
                        ));
                    }
                    if c.kind == ChannelKind::Float && !matches!(c.bits, 16 | 32) {
                        return Err(format!("a float channel of {} bits", c.bits));
                    }
                    if matches!(c.kind, ChannelKind::Extended | ChannelKind::ExtendedAlpha)
                        && c.bits != 10
                    {
                        return Err(format!("an extended range channel of {} bits", c.bits));
                    }
                    let same = match c.kind {
                        ChannelKind::Uint => class == Class::Uint,
                        ChannelKind::Sint => class == Class::Sint,
                        _ => class == Class::Float,
                    };
                    if !same {
                        return Err("channels of two classes".into());
                    }
                }
                if self.srgb
                    && chans
                        .iter()
                        .take(3)
                        .flatten()
                        .any(|c| c.kind != ChannelKind::Unorm || c.bits != 8)
                {
                    return Err("sRGB on channels that are not 8-bit unorm".into());
                }
            }
            Encoding::Rg11B10F | Encoding::Rgb9E5 => {
                if self.bytes != 4 || self.srgb {
                    return Err("a packed float format of other than four bytes, or sRGB".into());
                }
            }
        }
        if self.load_swizzle.iter().any(|s| *s > SWIZZLE_ZERO) {
            return Err(format!("a load swizzle {:?}", self.load_swizzle));
        }
        Ok(())
    }

    /// The channels the format has, as memory channels 0 to 3.
    fn channels(&self) -> [Option<Channel>; 4] {
        let f = |bits, shift| {
            Some(Channel {
                kind: ChannelKind::Float,
                bits,
                shift,
            })
        };
        match self.encoding {
            Encoding::Channels(c) => c,
            // Placeholders: the packed formats convert as a whole.
            Encoding::Rg11B10F => [f(11, 0), f(11, 11), f(10, 22), None],
            Encoding::Rgb9E5 => [f(9, 0), f(9, 9), f(9, 18), None],
        }
    }

    /// The component of a store each memory channel takes: the first that
    /// names it.
    ///
    /// Mesa's `pack_pbe` (`hk_image_view.c`) sets the swizzle of a
    /// component from the format's channel that holds it and leaves every
    /// other component's at 0, so the PBE of an r32 image is `[0, 0, 0,
    /// 0]`: green, blue and alpha name channel 0 too, and are not stores
    /// to it. A channel takes the first component that names it (GZ28l:
    /// `compute.pipeline.basic.image_atomic_op_local_size_1` wrote its
    /// undefined alpha register over red; GZ28m, F17: fragdepth wrote its
    /// alpha 0 over red). GZ28o (N1 of #1969): a PBE's swizzle reaches here
    /// inverted (`store_swizzle` of the device, GZ28n), each component's
    /// channel or 4 for one no channel takes, so a component past the
    /// format's count of channels is stored when the PBE names it for a
    /// channel: a one-channel format whose channel 0 takes alpha stores
    /// alpha. `pack_pbe` gives no such PBE: its loop runs over the format's
    /// count of channels and names the components they hold, which for a
    /// one-channel format is component 0 or, for an alpha-only one whose
    /// component 0 is a constant, none, `[0, 0, 0, 0]` either way.
    fn sources(&self) -> [Option<usize>; 4] {
        let mut out = [None; 4];
        for (c, m) in self.store_swizzle.iter().enumerate() {
            if let Some(o) = out.get_mut(usize::from(*m))
                && o.is_none()
            {
                *o = Some(c);
            }
        }
        out
    }

    /// The words of the texel a store of the components `comps` (as the
    /// shader's registers hold them, floats as their bits) writes: the
    /// texel's bytes from the low ones of the first word.
    pub fn encode(&self, comps: [u32; 4]) -> [u32; 4] {
        let src = self.sources();
        let value = |m: usize| src[m].map_or(0, |c| comps[c]);
        let fl = |m: usize| f32::from_bits(value(m));
        let mut words = [0u32; 4];
        match self.encoding {
            Encoding::Rg11B10F => {
                let cut = self.toward_zero;
                words[0] = model::ufloat(fl(0), 4, cut)
                    | model::ufloat(fl(1), 4, cut) << 11
                    | model::ufloat(fl(2), 5, cut) << 22;
            }
            Encoding::Rgb9E5 => {
                words[0] = model::rgb9e5([fl(0), fl(1), fl(2)], self.toward_zero);
            }
            Encoding::Channels(chans) => {
                for (m, c) in chans.iter().enumerate() {
                    let Some(c) = c else { continue };
                    let bits = match c.kind {
                        ChannelKind::Uint | ChannelKind::Sint => value(m),
                        ChannelKind::Float if c.bits == 32 => value(m),
                        ChannelKind::Float => model::half(fl(m), self.toward_zero),
                        ChannelKind::Snorm => model::snorm(fl(m), c.bits),
                        ChannelKind::Unorm if self.srgb && m < 3 => {
                            model::unorm(model::srgb(fl(m)), c.bits)
                        }
                        ChannelKind::Unorm => model::unorm(fl(m), c.bits),
                        ChannelKind::Extended => model::extended(fl(m)),
                        ChannelKind::ExtendedAlpha => model::extended(model::clamp01(fl(m))),
                        ChannelKind::Ones => u32::MAX,
                    } & mask(c.bits);
                    words[(c.shift / 32) as usize] |= bits << (c.shift % 32);
                }
            }
        }
        words
    }

    /// The components a load of the texel `words` gives, as the shader's
    /// registers hold them.
    pub fn decode(&self, words: [u32; 4]) -> [u32; 4] {
        let chans = self.channels();
        let mut mem = [None; 4];
        match self.encoding {
            Encoding::Rg11B10F => {
                let w = words[0];
                mem[0] = Some(model::ufloat_back(w & 0x7ff, 4));
                mem[1] = Some(model::ufloat_back((w >> 11) & 0x7ff, 4));
                mem[2] = Some(model::ufloat_back(w >> 22, 5));
            }
            Encoding::Rgb9E5 => {
                let c = model::rgb9e5_back(words[0]);
                for (m, c) in mem.iter_mut().zip(c) {
                    *m = Some(c.to_bits());
                }
            }
            Encoding::Channels(_) => {
                for (m, c) in chans.iter().enumerate() {
                    let Some(c) = c else { continue };
                    let raw = (words[(c.shift / 32) as usize] >> (c.shift % 32)) & mask(c.bits);
                    mem[m] = Some(match c.kind {
                        ChannelKind::Uint => raw,
                        ChannelKind::Float if c.bits == 32 => raw,
                        ChannelKind::Float => f16_to_f32(raw as u16).to_bits(),
                        ChannelKind::Sint => {
                            (((raw << (32 - c.bits)) as i32) >> (32 - c.bits)) as u32
                        }
                        ChannelKind::Snorm => {
                            let s = ((raw << (32 - c.bits)) as i32) >> (32 - c.bits);
                            let x = s as f32 / snorm_max(c.bits);
                            (if x > -1.0 { x } else { -1.0 }).to_bits()
                        }
                        ChannelKind::Extended => model::extended_back(raw).to_bits(),
                        ChannelKind::ExtendedAlpha => {
                            model::clamp01(model::extended_back(raw)).to_bits()
                        }
                        ChannelKind::Ones => 1f32.to_bits(),
                        ChannelKind::Unorm => {
                            let x = raw as f32 / unorm_max(c.bits);
                            let x = if self.srgb && m < 3 {
                                model::linear(x)
                            } else {
                                x
                            };
                            x.to_bits()
                        }
                    });
                }
            }
        }
        let one = if self.class() == Class::Float {
            1.0f32.to_bits()
        } else {
            1
        };
        self.load_swizzle.map(|s| match s {
            SWIZZLE_ONE => one,
            0..=3 => mem[usize::from(s)].unwrap_or(if s == 3 { one } else { 0 }),
            _ => 0,
        })
    }
}

/// The refusal of an image by address outside a kernel and a fragment
/// program: a fragment program writes its spilled render targets so
/// (GZ26b3), and loads them so to blend into them (GZ26b4).
fn kernel_or_fragment(t: &Tx<'_>) -> Result<(), String> {
    match t.stage {
        super::Stage::Kernel | super::Stage::Fragment => Ok(()),
        _ => Err("an image by address outside a kernel or a fragment program".into()),
    }
}

/// The values of a [`TexelLayout`] in a module.
struct PlaceValues {
    base: Id,
    layer_stride: Id,
    /// The width, the height and the layers.
    size: [Id; 3],
    /// The bytes of a row, or the tiles of one.
    across: Id,
    /// Of a tile's width and height: the shift and the mask, and the shift of
    /// both.
    shifts: [Id; 2],
    masks: [Id; 2],
    area: Id,
}

impl Tx<'_> {
    /// The image by address of state slot `slot`, if the device names one.
    pub(super) fn address_image(&self, slot: u32) -> Option<AddressImage> {
        self.bindings
            .address_images
            .iter()
            .find(|a| a.slot == slot)
            .copied()
    }

    fn f(&mut self, v: f32) -> Id {
        self.m.constant_f32(v)
    }

    fn u(&mut self, v: u32) -> Id {
        self.m.constant_u32(v)
    }

    fn fop(&mut self, opcode: u16, a: Id, b: Id) -> Id {
        self.m.emit(opcode, &Type::Float, &[a, b])
    }

    fn uop(&mut self, opcode: u16, a: Id, b: Id) -> Id {
        self.m.emit(opcode, &u32_type(), &[a, b])
    }

    fn glsl1(&mut self, inst: u32, a: Id) -> Id {
        let glsl = self.m.glsl();
        self.m.emit(op::EXT_INST, &Type::Float, &[glsl, inst, a])
    }

    fn sel(&mut self, t: &Type, cond: Id, a: Id, b: Id) -> Id {
        self.m.emit(op::SELECT, t, &[cond, a, b])
    }

    /// `if a > b { a } else { b }` and `if a < b { a } else { b }` for
    /// floats, as the model writes them (a NaN `a` gives `b`).
    fn fmax_to(&mut self, a: Id, b: Id) -> Id {
        let gt = self.m.emit(op::F_ORD_GREATER_THAN, &Type::Bool, &[a, b]);
        self.sel(&Type::Float, gt, a, b)
    }

    fn fmin_to(&mut self, a: Id, b: Id) -> Id {
        let lt = self.m.emit(op::F_ORD_LESS_THAN, &Type::Bool, &[a, b]);
        self.sel(&Type::Float, lt, a, b)
    }

    fn clamp01(&mut self, f: Id) -> Id {
        let zero = self.f(0.0);
        let one = self.f(1.0);
        let x = self.fmax_to(f, zero);
        self.fmin_to(x, one)
    }

    fn unorm(&mut self, f: Id, bits: u32) -> Id {
        let c = self.clamp01(f);
        let max = self.f(unorm_max(bits));
        let x = self.fop(op::F_MUL, c, max);
        let x = self.glsl1(num::GLSL_ROUND_EVEN, x);
        self.m.emit(op::CONVERT_F_TO_U, &u32_type(), &[x])
    }

    /// [`model::extended`], step for step.
    fn extended(&mut self, f: Id) -> Id {
        let one = self.f(EXTENDED_ONE);
        let zero = self.f(EXTENDED_ZERO);
        let x = self.fop(op::F_MUL, f, one);
        let x = self.fop(op::F_ADD, x, zero);
        let least = self.f(0.0);
        let most = self.f(EXTENDED_MAX);
        let x = self.fmax_to(x, least);
        let x = self.fmin_to(x, most);
        let x = self.glsl1(num::GLSL_ROUND_EVEN, x);
        self.m.emit(op::CONVERT_F_TO_U, &u32_type(), &[x])
    }

    /// [`model::extended_back`], step for step.
    fn extended_back(&mut self, raw: Id) -> Id {
        let x = self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[raw]);
        let zero = self.f(EXTENDED_ZERO);
        let one = self.f(EXTENDED_ONE);
        let x = self.fop(op::F_SUB, x, zero);
        self.fop(op::F_DIV, x, one)
    }

    fn snorm(&mut self, f: Id, bits: u32) -> Id {
        let neg = self.f(-1.0);
        let one = self.f(1.0);
        let zero = self.f(0.0);
        let x = self.fmax_to(f, neg);
        let x = self.fmin_to(x, one);
        let nan = self.m.emit(op::IS_NAN, &Type::Bool, &[f]);
        let x = self.sel(&Type::Float, nan, zero, x);
        let max = self.f(snorm_max(bits));
        let x = self.fop(op::F_MUL, x, max);
        let x = self.glsl1(num::GLSL_ROUND_EVEN, x);
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let s = self.m.emit(op::CONVERT_F_TO_S, &int, &[x]);
        let s = self.m.emit(op::BITCAST, &u32_type(), &[s]);
        let m = self.u(mask(bits));
        self.uop(op::BITWISE_AND, s, m)
    }

    fn srgb(&mut self, f: Id) -> Id {
        let c = self.clamp01(f);
        let k = self.f(12.92);
        let lo = self.fop(op::F_MUL, c, k);
        let l = self.glsl1(num::GLSL_LOG2, c);
        let inv = self.f(1.0 / 2.4);
        let l = self.fop(op::F_MUL, l, inv);
        let p = self.glsl1(num::GLSL_EXP2, l);
        let a = self.f(1.055);
        let p = self.fop(op::F_MUL, p, a);
        let b = self.f(0.055);
        let hi = self.fop(op::F_SUB, p, b);
        let top = self.f(SRGB_LINEAR_TOP);
        let low = self
            .m
            .emit(op::F_ORD_LESS_THAN_EQUAL, &Type::Bool, &[c, top]);
        self.sel(&Type::Float, low, lo, hi)
    }

    fn linear(&mut self, c: Id) -> Id {
        let k = self.f(1.0 / 12.92);
        let lo = self.fop(op::F_MUL, c, k);
        let a = self.f(0.055);
        let x = self.fop(op::F_ADD, c, a);
        let b = self.f(1.0 / 1.055);
        let x = self.fop(op::F_MUL, x, b);
        let l = self.glsl1(num::GLSL_LOG2, x);
        let g = self.f(2.4);
        let l = self.fop(op::F_MUL, l, g);
        let hi = self.glsl1(num::GLSL_EXP2, l);
        let top = self.f(SRGB_ENCODED_TOP);
        let low = self
            .m
            .emit(op::F_ORD_LESS_THAN_EQUAL, &Type::Bool, &[c, top]);
        self.sel(&Type::Float, low, lo, hi)
    }

    /// The half float of `f`, in the low 16 bits.
    pub(super) fn half(&mut self, f: Id) -> Id {
        let zero = self.f(0.0);
        let v2 = Type::Vector(Box::new(Type::Float), 2);
        let pair = self.m.emit(op::COMPOSITE_CONSTRUCT, &v2, &[f, zero]);
        let glsl = self.m.glsl();
        self.m.emit(
            op::EXT_INST,
            &u32_type(),
            &[glsl, num::GLSL_PACK_HALF_2X16, pair],
        )
    }

    /// The half float `h` of `f`, by whichever rounding the host has, or
    /// the one before it when that is further from zero than `f`
    /// ([`model::half`], G443).
    fn half_toward_zero(&mut self, f: Id, h: Id) -> Id {
        let back = self.unhalf(h);
        let back = self.glsl1(num::GLSL_FABS, back);
        let size = self.glsl1(num::GLSL_FABS, f);
        let past = self
            .m
            .emit(op::F_ORD_GREATER_THAN, &Type::Bool, &[back, size]);
        let one = self.u(1);
        let zero = self.u(0);
        let past = self.sel(&u32_type(), past, one, zero);
        self.uop(op::I_SUB, h, past)
    }

    /// The float of the half float in the low 16 bits of `h`.
    pub(super) fn unhalf(&mut self, h: Id) -> Id {
        let glsl = self.m.glsl();
        let v2 = Type::Vector(Box::new(Type::Float), 2);
        let pair = self
            .m
            .emit(op::EXT_INST, &v2, &[glsl, num::GLSL_UNPACK_HALF_2X16, h]);
        self.m.emit(op::COMPOSITE_EXTRACT, &Type::Float, &[pair, 0])
    }

    /// The register bits of the element `raw` of the normalised format
    /// `f` ([`TexelFormat::isa_norm`]): a float of `size` bits, 32 or 16.
    pub(super) fn norm_to_register(&mut self, f: &TexelFormat, raw: Id, size: u8) -> Id {
        let x = self.decode_texel(f, &[raw])[0];
        if size == 16 {
            let x = self.m.emit(op::BITCAST, &Type::Float, &[x]);
            self.half(x)
        } else {
            x
        }
    }

    /// The element of the normalised format `f` from the register bits
    /// `v`, a float of `size` bits: the other way of
    /// [`Self::norm_to_register`].
    pub(super) fn norm_from_register(&mut self, f: &TexelFormat, v: Id, size: u8) -> Id {
        let x = if size == 16 {
            let x = self.unhalf(v);
            self.m.emit(op::BITCAST, &u32_type(), &[x])
        } else {
            v
        };
        let zero = self.u(0);
        self.encode_texel(f, [x, zero, zero, zero])[0]
    }

    /// [`model::ufloat`], step for step on the float's bits.
    fn ufloat(&mut self, f: Id, k: u32, toward_zero: bool) -> Id {
        let u = u32_type();
        let bool_ = Type::Bool;
        let mb = 10 - k;
        let b = self.m.emit(op::BITCAST, &u, &[f]);
        let c23 = self.u(23);
        let cff = self.u(0xff);
        let e = self.uop(op::SHIFT_RIGHT_LOGICAL, b, c23);
        let e = self.uop(op::BITWISE_AND, e, cff);
        let mmask = self.u(0x7f_ffff);
        let m = self.uop(op::BITWISE_AND, b, mmask);
        let inf = self.u(0x1f << mb);
        let zero = self.u(0);
        let one = self.u(1);
        // A NaN: the top bits of its mantissa, 1 for none.
        let ts = self.u(23 - mb);
        let top = self.uop(op::SHIFT_RIGHT_LOGICAL, m, ts);
        let top_zero = self.m.emit(op::I_EQUAL, &bool_, &[top, zero]);
        let top = self.sel(&u, top_zero, one, top);
        let nan_v = self.uop(op::BITWISE_OR, inf, top);
        let e_max = self.m.emit(op::I_EQUAL, &bool_, &[e, cff]);
        let m_some = self.m.emit(op::I_NOT_EQUAL, &bool_, &[m, zero]);
        let nan = self.m.emit(op::LOGICAL_AND, &bool_, &[e_max, m_some]);
        // A finite positive value: rebiased and rounded to the nearest even.
        let c112 = self.u(112);
        let normal = self.m.emit(op::U_GREATER_THAN, &bool_, &[e, c112]);
        let implicit = self.u(1 << 23);
        let full = self.uop(op::BITWISE_OR, m, implicit);
        let v = self.sel(&u, normal, m, full);
        let rebiased = self.uop(op::I_SUB, e, c112);
        let mbs = self.u(mb);
        let base = self.uop(op::SHIFT_LEFT_LOGICAL, rebiased, mbs);
        let base = self.sel(&u, normal, base, zero);
        let c136 = self.u(136 - mb);
        let ds = self.uop(op::I_SUB, c136, e);
        let s = self.sel(&u, normal, ts, ds);
        let c31 = self.u(31);
        let far = self.m.emit(op::U_GREATER_THAN, &bool_, &[s, c31]);
        let s = self.sel(&u, far, c31, s);
        let q = self.uop(op::SHIFT_RIGHT_LOGICAL, v, s);
        let low = self.uop(op::SHIFT_LEFT_LOGICAL, one, s);
        let low = self.uop(op::I_SUB, low, one);
        let rem = self.uop(op::BITWISE_AND, v, low);
        let s1 = self.uop(op::I_SUB, s, one);
        let half = self.uop(op::SHIFT_LEFT_LOGICAL, one, s1);
        let above = self.m.emit(op::U_GREATER_THAN, &bool_, &[rem, half]);
        let tie = self.m.emit(op::I_EQUAL, &bool_, &[rem, half]);
        let odd = self.uop(op::BITWISE_AND, q, one);
        let odd = self.m.emit(op::I_EQUAL, &bool_, &[odd, one]);
        let tie_odd = self.m.emit(op::LOGICAL_AND, &bool_, &[tie, odd]);
        let up = self.m.emit(op::LOGICAL_OR, &bool_, &[above, tie_odd]);
        let up = self.sel(&u, up, one, zero);
        let r = self.uop(op::I_ADD, base, q);
        let r = if toward_zero {
            r
        } else {
            self.uop(op::I_ADD, r, up)
        };
        let r = self.sel(&u, far, zero, r);
        let past = self.m.emit(op::U_GREATER_THAN_EQUAL, &bool_, &[r, inf]);
        let largest = self.u((0x1f << mb) - 1);
        let r = self.sel(&u, past, largest, r);
        // An infinity, a negative value or zero, then a NaN.
        let r = self.sel(&u, e_max, inf, r);
        let sign = self.uop(op::SHIFT_RIGHT_LOGICAL, b, c31);
        let negative = self.m.emit(op::I_NOT_EQUAL, &bool_, &[sign, zero]);
        let r = self.sel(&u, negative, zero, r);
        self.sel(&u, nan, nan_v, r)
    }

    /// [`model::ufloat_back`], step for step: the bits of the float of
    /// the unsigned float `v`, with no float operation.
    fn ufloat_back(&mut self, v: Id, k: u32) -> Id {
        let u = u32_type();
        let bool_ = Type::Bool;
        let mb = 10 - k;
        let mbs = self.u(mb);
        let e = self.uop(op::SHIFT_RIGHT_LOGICAL, v, mbs);
        let mmask = self.u((1 << mb) - 1);
        let m = self.uop(op::BITWISE_AND, v, mmask);
        let zero = self.u(0);
        let c23 = self.u(23);
        let up = self.u(23 - mb);
        let frac = self.uop(op::SHIFT_LEFT_LOGICAL, m, up);
        // A normal value: rebiased from 15 to 127.
        let c112 = self.u(112);
        let be = self.uop(op::I_ADD, e, c112);
        let be = self.uop(op::SHIFT_LEFT_LOGICAL, be, c23);
        let normal = self.uop(op::BITWISE_OR, be, frac);
        // An infinity or a NaN, every bit of its payload kept.
        let inf = self.u(0x7f80_0000);
        let special = self.uop(op::BITWISE_OR, inf, frac);
        // A denormal: normalised by its highest set bit `p`.
        let glsl = self.m.glsl();
        let p = self
            .m
            .emit(op::EXT_INST, &u, &[glsl, num::GLSL_FIND_U_MSB, m]);
        let c113 = self.u(113 - mb);
        let de = self.uop(op::I_ADD, p, c113);
        let de = self.uop(op::SHIFT_LEFT_LOGICAL, de, c23);
        let ds = self.uop(op::I_SUB, c23, p);
        let dm = self.uop(op::SHIFT_LEFT_LOGICAL, m, ds);
        let low = self.u(0x7f_ffff);
        let dm = self.uop(op::BITWISE_AND, dm, low);
        let denormal = self.uop(op::BITWISE_OR, de, dm);
        let m_zero = self.m.emit(op::I_EQUAL, &bool_, &[m, zero]);
        let denormal = self.sel(&u, m_zero, zero, denormal);
        let e_zero = self.m.emit(op::I_EQUAL, &bool_, &[e, zero]);
        let c31 = self.u(31);
        let e_max = self.m.emit(op::I_EQUAL, &bool_, &[e, c31]);
        let r = self.sel(&u, e_max, special, normal);
        self.sel(&u, e_zero, denormal, r)
    }

    /// 2 to the power `e`, a signed integer from -126 to 127 as u32 bits.
    fn pow2(&mut self, e: Id) -> Id {
        let bias = self.u(127);
        let x = self.uop(op::I_ADD, e, bias);
        let s = self.u(23);
        let x = self.uop(op::SHIFT_LEFT_LOGICAL, x, s);
        self.m.emit(op::BITCAST, &Type::Float, &[x])
    }

    fn rgb9e5(&mut self, c: [Id; 3], toward_zero: bool) -> Id {
        let u = u32_type();
        let zero = self.f(0.0);
        let top = self.f(RGB9E5_MAX);
        let c = c.map(|f| {
            let x = self.fmax_to(f, zero);
            self.fmin_to(x, top)
        });
        let m = self.fmax_to(c[1], c[2]);
        let m = self.fmax_to(c[0], m);
        let mb = self.m.emit(op::BITCAST, &u, &[m]);
        let s23 = self.u(23);
        let ff = self.u(0xff);
        let e = self.uop(op::SHIFT_RIGHT_LOGICAL, mb, s23);
        let e = self.uop(op::BITWISE_AND, e, ff);
        let k127 = self.u(127);
        let e = self.uop(op::I_SUB, e, k127);
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let floor_e = self.m.constant_i32(-16);
        let floor_e = self.m.emit(op::BITCAST, &u, &[floor_e]);
        let ei = self.m.emit(op::BITCAST, &int, &[e]);
        let fi = self.m.emit(op::BITCAST, &int, &[floor_e]);
        let gt = self.m.emit(op::S_GREATER_THAN, &Type::Bool, &[ei, fi]);
        let e = self.sel(&u, gt, e, floor_e);
        let k16 = self.u(16);
        let es = self.uop(op::I_ADD, e, k16);
        let k24 = self.u(24);
        let half = self.f(if toward_zero { 0.0 } else { 0.5 });
        let scale_of = |t: &mut Self, es: Id| {
            let d = t.uop(op::I_SUB, k24, es);
            t.pow2(d)
        };
        let scale = scale_of(self, es);
        let x = self.fop(op::F_MUL, m, scale);
        let x = self.fop(op::F_ADD, x, half);
        let x = self.glsl1(num::GLSL_FLOOR, x);
        let maxm = self.m.emit(op::CONVERT_F_TO_U, &u, &[x]);
        let k512 = self.u(512);
        let full = self.m.emit(op::I_EQUAL, &Type::Bool, &[maxm, k512]);
        let one = self.u(1);
        let bumped = self.uop(op::I_ADD, es, one);
        let es = self.sel(&u, full, bumped, es);
        let scale = scale_of(self, es);
        let mut out = None;
        for (i, x) in c.into_iter().enumerate() {
            let x = self.fop(op::F_MUL, x, scale);
            let x = self.fop(op::F_ADD, x, half);
            let x = self.glsl1(num::GLSL_FLOOR, x);
            let v = self.m.emit(op::CONVERT_F_TO_U, &u, &[x]);
            let sh = self.u(9 * i as u32);
            let v = self.uop(op::SHIFT_LEFT_LOGICAL, v, sh);
            out = Some(match out {
                None => v,
                Some(o) => self.uop(op::BITWISE_OR, o, v),
            });
        }
        let s27 = self.u(27);
        let e = self.uop(op::SHIFT_LEFT_LOGICAL, es, s27);
        self.uop(op::BITWISE_OR, out.expect("three channels"), e)
    }

    fn rgb9e5_back(&mut self, w: Id) -> [Id; 3] {
        let s27 = self.u(27);
        let es = self.uop(op::SHIFT_RIGHT_LOGICAL, w, s27);
        let k24 = self.u(24);
        let d = self.uop(op::I_SUB, es, k24);
        let scale = self.pow2(d);
        let m9 = self.u(0x1ff);
        [0u32, 9, 18].map(|s| {
            let sh = self.u(s);
            let v = self.uop(op::SHIFT_RIGHT_LOGICAL, w, sh);
            let v = self.uop(op::BITWISE_AND, v, m9);
            let v = self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[v]);
            self.fop(op::F_MUL, v, scale)
        })
    }

    /// The words of a texel of `format` from the components `comps` (u32
    /// bits as the registers hold them): [`TexelFormat::encode`].
    pub(super) fn encode_texel(&mut self, format: &TexelFormat, comps: [Id; 4]) -> Vec<Id> {
        let u = u32_type();
        let src = format.sources();
        let zero = self.u(0);
        let value = |m: usize| src[m].map_or(zero, |c| comps[c]);
        let fl = |t: &mut Self, m: usize| {
            let v = value(m);
            t.m.emit(op::BITCAST, &Type::Float, &[v])
        };
        let n = format.bytes.div_ceil(4) as usize;
        let mut words: Vec<Option<Id>> = vec![None; n];
        match format.encoding {
            Encoding::Rg11B10F => {
                let (r, g, b) = (fl(self, 0), fl(self, 1), fl(self, 2));
                let r = self.ufloat(r, 4, format.toward_zero);
                let g = self.ufloat(g, 4, format.toward_zero);
                let b = self.ufloat(b, 5, format.toward_zero);
                let s11 = self.u(11);
                let s22 = self.u(22);
                let g = self.uop(op::SHIFT_LEFT_LOGICAL, g, s11);
                let b = self.uop(op::SHIFT_LEFT_LOGICAL, b, s22);
                let w = self.uop(op::BITWISE_OR, r, g);
                words[0] = Some(self.uop(op::BITWISE_OR, w, b));
            }
            Encoding::Rgb9E5 => {
                let c = [fl(self, 0), fl(self, 1), fl(self, 2)];
                words[0] = Some(self.rgb9e5(c, format.toward_zero));
            }
            Encoding::Channels(chans) => {
                for (m, c) in chans.iter().enumerate() {
                    let Some(c) = c else { continue };
                    let bits = match c.kind {
                        ChannelKind::Uint | ChannelKind::Sint => value(m),
                        ChannelKind::Float if c.bits == 32 => value(m),
                        ChannelKind::Float => {
                            let f = fl(self, m);
                            let h = self.half(f);
                            if format.toward_zero {
                                self.half_toward_zero(f, h)
                            } else {
                                h
                            }
                        }
                        ChannelKind::Snorm => {
                            let f = fl(self, m);
                            self.snorm(f, c.bits)
                        }
                        ChannelKind::Unorm => {
                            let f = fl(self, m);
                            let f = if format.srgb && m < 3 {
                                self.srgb(f)
                            } else {
                                f
                            };
                            self.unorm(f, c.bits)
                        }
                        ChannelKind::Extended => {
                            let f = fl(self, m);
                            self.extended(f)
                        }
                        ChannelKind::ExtendedAlpha => {
                            let f = fl(self, m);
                            let f = self.clamp01(f);
                            self.extended(f)
                        }
                        ChannelKind::Ones => self.u(u32::MAX),
                    };
                    let k = self.u(mask(c.bits));
                    let bits = self.uop(op::BITWISE_AND, bits, k);
                    let sh = self.u(c.shift % 32);
                    let bits = self.uop(op::SHIFT_LEFT_LOGICAL, bits, sh);
                    let w = &mut words[(c.shift / 32) as usize];
                    *w = Some(match *w {
                        None => bits,
                        Some(o) => self.m.emit(op::BITWISE_OR, &u, &[o, bits]),
                    });
                }
            }
        }
        words.into_iter().map(|w| w.unwrap_or(zero)).collect()
    }

    /// The components a load of the texel `words` gives: [`TexelFormat::decode`].
    pub(super) fn decode_texel(&mut self, format: &TexelFormat, words: &[Id]) -> [Id; 4] {
        let mut mem: [Option<Id>; 4] = [None; 4];
        let bits_of = |t: &mut Self, f: Id| t.m.emit(op::BITCAST, &u32_type(), &[f]);
        match format.encoding {
            Encoding::Rg11B10F => {
                let w = words[0];
                let m11 = self.u(0x7ff);
                let s11 = self.u(11);
                let s22 = self.u(22);
                let r = self.uop(op::BITWISE_AND, w, m11);
                let g = self.uop(op::SHIFT_RIGHT_LOGICAL, w, s11);
                let g = self.uop(op::BITWISE_AND, g, m11);
                let b = self.uop(op::SHIFT_RIGHT_LOGICAL, w, s22);
                mem[0] = Some(self.ufloat_back(r, 4));
                mem[1] = Some(self.ufloat_back(g, 4));
                mem[2] = Some(self.ufloat_back(b, 5));
            }
            Encoding::Rgb9E5 => {
                let c = self.rgb9e5_back(words[0]);
                for (m, c) in mem.iter_mut().zip(c) {
                    *m = Some(bits_of(self, c));
                }
            }
            Encoding::Channels(chans) => {
                for (m, c) in chans.iter().enumerate() {
                    let Some(c) = c else { continue };
                    let w = words[(c.shift / 32) as usize];
                    let sh = self.u(c.shift % 32);
                    let k = self.u(mask(c.bits));
                    let raw = self.uop(op::SHIFT_RIGHT_LOGICAL, w, sh);
                    let raw = self.uop(op::BITWISE_AND, raw, k);
                    let signed = |t: &mut Self| {
                        let up = t.u(32 - c.bits);
                        let x = t.uop(op::SHIFT_LEFT_LOGICAL, raw, up);
                        t.uop(op::SHIFT_RIGHT_ARITHMETIC, x, up)
                    };
                    mem[m] = Some(match c.kind {
                        ChannelKind::Uint => raw,
                        ChannelKind::Float if c.bits == 32 => raw,
                        ChannelKind::Float => {
                            let f = self.unhalf(raw);
                            bits_of(self, f)
                        }
                        ChannelKind::Sint => signed(self),
                        ChannelKind::Snorm => {
                            let s = signed(self);
                            let int = Type::Int {
                                width: 32,
                                signed: true,
                            };
                            let s = self.m.emit(op::BITCAST, &int, &[s]);
                            let x = self.m.emit(op::CONVERT_S_TO_F, &Type::Float, &[s]);
                            let max = self.f(snorm_max(c.bits));
                            let x = self.fop(op::F_DIV, x, max);
                            let neg = self.f(-1.0);
                            let x = self.fmax_to(x, neg);
                            bits_of(self, x)
                        }
                        ChannelKind::Extended => {
                            let x = self.extended_back(raw);
                            bits_of(self, x)
                        }
                        ChannelKind::ExtendedAlpha => {
                            let x = self.extended_back(raw);
                            let x = self.clamp01(x);
                            bits_of(self, x)
                        }
                        ChannelKind::Ones => self.u(1f32.to_bits()),
                        ChannelKind::Unorm => {
                            let x = self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[raw]);
                            let max = self.f(unorm_max(c.bits));
                            let x = self.fop(op::F_DIV, x, max);
                            let x = if format.srgb && m < 3 {
                                self.linear(x)
                            } else {
                                x
                            };
                            bits_of(self, x)
                        }
                    });
                }
            }
        }
        let one = if format.class() == Class::Float {
            self.u(1.0f32.to_bits())
        } else {
            self.u(1)
        };
        let zero = self.u(0);
        format.load_swizzle.map(|s| match s {
            SWIZZLE_ONE => one,
            0..=3 => mem[usize::from(s)].unwrap_or(if s == 3 { one } else { zero }),
            _ => zero,
        })
    }

    /// The GPU address of the texel of `img` that the coordinate `coord`
    /// of shape `s` names, and whether it is inside the level.
    fn texel_place(
        &mut self,
        img: &AddressImage,
        coord: &Operand,
        s: Shape,
    ) -> Result<(Id, Id), String> {
        // G102 (card #2957): the pair of a 2D image can be of 16-bit
        // registers, as applegpu gives the size bit of the coordinate. The
        // forms with a sample stay refused: no source read says where their
        // 16-bit form holds it. G2061 (card #3484), mark TR:
        // a 3D image has its three in the halves one after the other. A kernel
        // of 27.3.1 reads a 2D image at `r9l`, writes `r10l`, the half after
        // the pair, and reads a 3D image at `r9l`. G2573 (card #3633), mark
        // TR: so has a 2D array its x, y and layer.
        if coord.kind != Kind::Reg || !(coord.size == 32 || coord.size == 16 && !s.ms) {
            return Err(super::image::not_32_bit(coord, s));
        }
        let l = img.layout;
        l.check()?;
        let x = self.read(coord, 0, false).ok_or("coordinate")?;
        let y = self.read(coord, 1, false).ok_or("coordinate")?;
        // GZ26b2e: a multisampled image's coordinate holds the sample in
        // the low 16 bits of the element after the pixel and the layer in
        // its high 16 bits, as a draw's fetch reads them (`sample.rs`).
        // GZ26b4b (N2 of #1917): the sample of a 2D one, with no layer, is
        // the low 16 bits too. Mesa's high half is 0 there: the sample
        // index is legalised to 16 bits and widened with a zero extension
        // (`agx_nir_lower_texture`'s `nir_u2u32`, `agx_emit_image_load`'s
        // move into a 32-bit register), so the mask changes nothing of
        // Mesa's. Without it another program's word with a high bit set
        // would be a sample past the image's, which writes nothing, where
        // the array form of the same word reaches its low 16 bits.
        if s.ms != (l.samples > 1) {
            return Err(format!(
                "an image of {} sample(s) reached with a dimension {} multisampled",
                l.samples,
                if s.ms { "that is" } else { "that is not" }
            ));
        }
        let m16 = self.u(0xffff);
        let (layer, sample) = if s.ms {
            let e = self.read(coord, s.comps, false).ok_or("sample")?;
            let sample = self.uop(op::BITWISE_AND, e, m16);
            let layer = if s.arrayed {
                let sixteen = self.u(16);
                self.uop(op::SHIFT_RIGHT_LOGICAL, e, sixteen)
            } else {
                self.u(0)
            };
            (layer, sample)
        } else if s.arrayed {
            let v = self.read(coord, s.comps, false).ok_or("layer")?;
            (self.uop(op::BITWISE_AND, v, m16), self.u(0))
        } else if s.comps == 3 {
            (self.read(coord, 2, false).ok_or("z")?, self.u(0))
        } else {
            (self.u(0), self.u(0))
        };
        Ok(self.texel_place_at(img, [x, y, layer, sample]))
    }

    /// The GPU address of texel (`x`, `y`) of `layer` of the image by
    /// address `img`, which has one sample, and whether it is inside the
    /// level: the place an `imgwblk` writes each texel of its block
    /// (GZ28n).
    pub(super) fn texel_place_of(
        &mut self,
        img: &AddressImage,
        x: Id,
        y: Id,
        layer: Id,
    ) -> Result<(Id, Id), String> {
        kernel_or_fragment(self)?;
        img.format.check()?;
        img.layout.check()?;
        if img.layout.samples > 1 {
            return Err(format!(
                "an image of {} samples written as a block",
                img.layout.samples
            ));
        }
        let sample = self.u(0);
        Ok(self.texel_place_at(img, [x, y, layer, sample]))
    }

    /// The first of the words of `img` at
    /// [`Interface::image_words`](super::Interface), when the module has them.
    fn words_of(&self, img: &AddressImage) -> Option<u32> {
        let first = self.iface.image_words?;
        let mut images = self.bindings.address_images.iter();
        let n = images.position(|a| a.slot == img.slot)?;
        Some(first + n as u32 * IMAGE_WORDS)
    }

    fn image_word(&mut self, word: u32) -> Id {
        let word = self.u(word);
        self.ubo_word(word)
    }

    /// The width and the height of `img`: `known`, or its words.
    pub(super) fn image_extent(&mut self, img: &AddressImage, known: [u32; 2]) -> [Id; 2] {
        match self.words_of(img) {
            Some(first) => [4, 5].map(|n| self.image_word(first + n)),
            None => known.map(|n| self.u(n)),
        }
    }

    /// The place and the size of `img` for [`Self::texel_place_at`]: constants,
    /// or with [`Bindings::image_words`](super::Bindings) words of the uniform
    /// buffer.
    fn place_values(&mut self, img: &AddressImage) -> PlaceValues {
        let l = img.layout;
        let Some(first) = self.words_of(img) else {
            let (across, (tw, th)) = match l.tiling {
                TexelTiling::Linear { stride } => (stride, (1, 1)),
                TexelTiling::Tiled { tile, across } => (across, tile),
            };
            return PlaceValues {
                base: self.m.constant_u64(l.base),
                layer_stride: self.m.constant_u64(l.layer_stride),
                size: [l.width, l.height, l.layers].map(|n| self.u(n)),
                across: self.u(across),
                shifts: [tw, th].map(|n| self.u(n.trailing_zeros())),
                masks: [tw, th].map(|n| self.u(n - 1)),
                area: self.u((tw * th).trailing_zeros()),
            };
        };
        let word = |t: &mut Self, n: u32| t.image_word(first + n);
        let long = |t: &mut Self, n: u32| {
            let w = u64_type();
            let [low, high] = [n, n + 1].map(|n| {
                let v = word(t, n);
                t.m.emit(op::U_CONVERT, &w, &[v])
            });
            let by = t.m.constant_u64(32);
            let high = t.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[high, by]);
            t.m.emit(op::BITWISE_OR, &w, &[low, high])
        };
        let shifts = [8, 9].map(|n| word(self, n));
        let one = self.u(1);
        let masks = shifts.map(|by| {
            let side = self.uop(op::SHIFT_LEFT_LOGICAL, one, by);
            self.uop(op::I_SUB, side, one)
        });
        PlaceValues {
            base: long(self, 0),
            layer_stride: long(self, 2),
            size: [4, 5, 6].map(|n| word(self, n)),
            across: word(self, 7),
            shifts,
            masks,
            area: self.uop(op::I_ADD, shifts[0], shifts[1]),
        }
    }

    /// The GPU address of the texel of `img` at `x`, `y`, `layer` and
    /// `sample`, and whether it is inside the level: the arithmetic of
    /// [`TexelLayout::sample_offset`] on the module's values.
    fn texel_place_at(&mut self, img: &AddressImage, at: [Id; 4]) -> (Id, Id) {
        let l = img.layout;
        let place = self.place_values(img);
        let u = u32_type();
        let w = u64_type();
        let b = Type::Bool;
        let [x, y, layer, sample] = at;
        let [width, height, layers] = place.size;
        let samples = self.u(l.samples);
        let mut inside = None;
        for (v, n) in [(x, width), (y, height), (layer, layers), (sample, samples)] {
            let lt = self.m.emit(op::U_LESS_THAN, &b, &[v, n]);
            inside = Some(match inside {
                None => lt,
                Some(p) => self.m.emit(op::LOGICAL_AND, &b, &[p, lt]),
            });
        }
        let inside = inside.expect("four axes");
        // Outside the level the coordinates are 0, so the arithmetic stays
        // inside the image.
        let zero = self.u(0);
        let x = self.sel(&u, inside, x, zero);
        let y = self.sel(&u, inside, y, zero);
        let layer = self.sel(&u, inside, layer, zero);
        let sample = self.sel(&u, inside, sample, zero);
        let bytes = self.u(l.bytes * l.samples);
        let within = match l.tiling {
            TexelTiling::Linear { .. } => {
                let row = self.uop(op::I_MUL, y, place.across);
                let col = self.uop(op::I_MUL, x, bytes);
                self.uop(op::I_ADD, row, col)
            }
            TexelTiling::Tiled { .. } => {
                let [lw, lh] = place.shifts;
                let tx = self.uop(op::SHIFT_RIGHT_LOGICAL, x, lw);
                let ty = self.uop(op::SHIFT_RIGHT_LOGICAL, y, lh);
                let index = self.uop(op::I_MUL, ty, place.across);
                let index = self.uop(op::I_ADD, index, tx);
                let index = self.uop(op::SHIFT_LEFT_LOGICAL, index, place.area);
                let [mw, mh] = place.masks;
                let ix = self.uop(op::BITWISE_AND, x, mw);
                let iy = self.uop(op::BITWISE_AND, y, mh);
                let ix = self.spread(ix);
                let iy = self.spread(iy);
                let one = self.u(1);
                let iy = self.uop(op::SHIFT_LEFT_LOGICAL, iy, one);
                let morton = self.uop(op::BITWISE_OR, ix, iy);
                let el = self.uop(op::I_ADD, index, morton);
                let at = self.uop(op::I_MUL, el, bytes);
                let one_sample = self.u(l.bytes);
                let in_pixel = self.uop(op::I_MUL, sample, one_sample);
                self.uop(op::I_ADD, at, in_pixel)
            }
        };
        let within = self.m.emit(op::U_CONVERT, &w, &[within]);
        let layer = self.m.emit(op::U_CONVERT, &w, &[layer]);
        let layer_off = self.m.emit(op::I_MUL, &w, &[layer, place.layer_stride]);
        let va = self.m.emit(op::I_ADD, &w, &[place.base, layer_off]);
        let va = self.m.emit(op::I_ADD, &w, &[va, within]);
        (va, inside)
    }

    /// The bits of the 16-bit `v` spread to the even positions.
    fn spread(&mut self, v: Id) -> Id {
        let mut v = v;
        for (s, m) in [
            (8, 0x00ff_00ffu32),
            (4, 0x0f0f_0f0f),
            (2, 0x3333_3333),
            (1, 0x5555_5555),
        ] {
            let sh = self.u(s);
            let k = self.u(m);
            let up = self.uop(op::SHIFT_LEFT_LOGICAL, v, sh);
            let o = self.uop(op::BITWISE_OR, v, up);
            v = self.uop(op::BITWISE_AND, o, k);
        }
        v
    }

    /// `imgw` into the image by address `img`.
    pub(super) fn imgw_by_address(
        &mut self,
        img: &AddressImage,
        value: &Operand,
        coord: &Operand,
        s: Shape,
    ) -> Result<(), String> {
        kernel_or_fragment(self)?;
        if self.stage == super::Stage::Fragment {
            // GZ26b3: a spilled render target is guest memory that the
            // draw writes, as a vertex program's store is (GZ18b).
            self.writes_memory();
        }
        img.format.check()?;
        let class = img.format.class();
        let mut comps = [0; 4];
        for (i, c) in comps.iter_mut().enumerate() {
            let bits = self
                .read(value, i as u16, class == Class::Sint)
                .ok_or("value")?;
            *c = if class == Class::Float && value.size == 16 {
                let f = self.unhalf(bits);
                self.m.emit(op::BITCAST, &u32_type(), &[f])
            } else {
                bits
            };
        }
        let (va, inside) = self.texel_place(img, coord, s)?;
        self.store_texel(img, comps, va, inside);
        Ok(())
    }

    /// The store of the texel `comps` (the bits of each component, a float
    /// as its 32-bit pattern) into `img` at the GPU address `va`, when
    /// `inside` and the kernel's thread is active.
    pub(super) fn store_texel(&mut self, img: &AddressImage, comps: [Id; 4], va: Id, inside: Id) {
        let words = self.encode_texel(&img.format, comps);
        let cond = self.and_active_flag(inside);
        let w = u64_type();
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[cond, then, merge]);
        self.m.label(then);
        if img.format.bytes >= 4 {
            for (i, word) in words.into_iter().enumerate() {
                let k = self.m.constant_u64(4 * i as u64);
                let at = self.m.emit(op::I_ADD, &w, &[va, k]);
                self.device_store(at, word, 4);
            }
        } else {
            self.device_merge(va, words[0], img.format.bytes);
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// `cond`, and the flag of the guard of the global size where the
    /// kernel keeps one (GZ15).
    fn and_active_flag(&mut self, cond: Id) -> Id {
        // GZ33c (R6 of GZ32r): a fragment program that runs the draw's
        // tests in its `zs_emit` writes guest memory only for a sample
        // that passed them, as the AGX's thread with no sample left
        // writes nothing.
        let cond = match self.tests_passed() {
            Some(passed) => self.m.emit(op::LOGICAL_AND, &Type::Bool, &[cond, passed]),
            None => cond,
        };
        // GZ33z (N2 of #2253): nor for a thread whose samples a
        // `sample_mask` killed, which the AGX predicates off
        // (`frag::has_live_sample`).
        let cond = match self.has_live_sample() {
            Some(live) => self.m.emit(op::LOGICAL_AND, &Type::Bool, &[cond, live]),
            None => cond,
        };
        match self.ks.active {
            Some(var) => {
                let a = self.m.emit(op::LOAD, &Type::Bool, &[var]);
                self.m.emit(op::LOGICAL_AND, &Type::Bool, &[cond, a])
            }
            None => cond,
        }
    }

    /// Put the `bytes` (1 or 2) low bytes of `value` at the GPU address
    /// `va`, inside its word, when the word maps: an atomic AND that clears
    /// them and an atomic OR that sets them.
    fn device_merge(&mut self, va: Id, value: Id, bytes: u32) {
        let w = u64_type();
        let u = u32_type();
        let not3 = self.m.constant_u64(!3);
        let three = self.m.constant_u64(3);
        let aligned = self.m.emit(op::BITWISE_AND, &w, &[va, not3]);
        let low = self.m.emit(op::BITWISE_AND, &w, &[va, three]);
        let low = self.m.emit(op::U_CONVERT, &u, &[low]);
        let eight = self.u(8);
        let sh = self.uop(op::I_MUL, low, eight);
        let m = self.u(mask(8 * bytes));
        let field = self.uop(op::SHIFT_LEFT_LOGICAL, m, sh);
        let clear = self.m.emit(op::NOT, &u, &[field]);
        let v = self.uop(op::BITWISE_AND, value, m);
        let v = self.uop(op::SHIFT_LEFT_LOGICAL, v, sh);
        let (at, present) = self.device_address(aligned);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[present, then, merge]);
        self.m.label(then);
        self.mark_written(va);
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[at]);
        let scope = self.u(SCOPE_DEVICE);
        let relaxed = self.u(0);
        self.m
            .emit(OP_ATOMIC_AND, &u, &[ptr, scope, relaxed, clear]);
        self.m.emit(OP_ATOMIC_OR, &u, &[ptr, scope, relaxed, v]);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// The `smpi` load (`rw`) of the image by address `img` into the
    /// destination of `ins`: the shape is checked by the caller.
    pub(super) fn image_read_by_address(
        &mut self,
        ins: &Instr,
        img: &AddressImage,
        coord: &Operand,
        s: Shape,
    ) -> Result<(), String> {
        let (texel, class) = self.texel_by_address(img, coord, s)?;
        self.put_loaded(ins, class, texel)
    }

    /// The texel of the image by address `img` at the coordinate `coord`
    /// of shape `s`, zero outside the level, and its class: what
    /// [`Tx::image_read_by_address`] puts. GZ32g: a load at a computed
    /// offset of an image the program writes takes it too.
    pub(super) fn texel_by_address(
        &mut self,
        img: &AddressImage,
        coord: &Operand,
        s: Shape,
    ) -> Result<(Id, Class), String> {
        // GZ31j: a vertex shader loads a storage image by address too; it
        // writes none so.
        if self.stage != super::Stage::Vertex {
            kernel_or_fragment(self)?;
        }
        img.format.check()?;
        let class = img.format.class();
        let (va, inside) = self.texel_place(img, coord, s)?;
        let w = u64_type();
        let words: Vec<Id> = if img.format.bytes >= 4 {
            (0..img.format.bytes / 4)
                .map(|i| {
                    let k = self.m.constant_u64(4 * u64::from(i));
                    let at = self.m.emit(op::I_ADD, &w, &[va, k]);
                    self.device_word(at)
                })
                .collect()
        } else {
            vec![self.read_bytes(va, u64::from(img.format.bytes))]
        };
        let comps = self.decode_texel(&img.format, &words);
        let zero = self.u(0);
        let mut parts = Vec::new();
        for c in comps {
            let v = self.sel(&u32_type(), inside, c, zero);
            parts.push(match class {
                Class::Uint => v,
                _ => self.m.emit(op::BITCAST, &class_type(class), &[v]),
            });
        }
        let texel = self.m.emit(op::COMPOSITE_CONSTRUCT, &vec4(class), &parts);
        Ok((texel, class))
    }
}

#[cfg(test)]
#[path = "texel_tests.rs"]
mod tests;
