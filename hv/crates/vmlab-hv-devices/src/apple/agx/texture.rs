//! The texture and sampler descriptors that a USC word list names (phase
//! asahi GS1, card GZ10 of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-b
//! step 5): each `Texture` descriptor read through the table of GF11 into
//! the format and the miptree of `miptree.rs`, each `Sampler` into its
//! filters, wraps, level-of-detail range, compare and border.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `genxml/cmdbuf.xml` (`Texture`,
//! `Sampler`, `Border` and their enumerations), `gallium/drivers/asahi/
//! agx_state.c` (`agx_pack_texture`: width and height are level 0's, the
//! address is that of the view's first layer, a cube's depth counts cubes,
//! a linear stride is written less 16 and a linear array's layer stride
//! less 128 in the extended word, `Unk mipmapped` is the resource's having
//! levels; `agx_create_sampler_state`), `vulkan/hk_image_view.c`
//! (`pack_texture`: the view of one level of a block-compressed image in a
//! format of its blocks, levels 0 to 1 at the level's address, GZ31a),
//! `agx_pipe.c` (`mipmapped`,
//! `mipmapped_z` of a 3D image) and `layout/formats.c` (the channels of
//! each format Mesa samples). Read for facts under D3, nothing copied.
//!
//! What Mesa's GL driver does not emit is refused by name (GD8):
//! multisampled images, the image modes 1 and 2, the channels that no
//! format of Mesa's table names, and a `Compression` other than 0.

use super::cmdbuf::by_name;
use super::miptree::{Element, Miptree, Shape, Tiling};

/// The bytes of a `Texture` descriptor.
pub const TEXTURE_SIZE: usize = 24;
/// The bytes of a `Sampler` descriptor.
pub const SAMPLER_SIZE: usize = 8;
/// The bytes of a custom border colour (`Border`).
pub const BORDER_SIZE: usize = 16;

/// The `Texture dimension` of a descriptor that Mesa's GL driver samples,
/// a multisampled one a 2D image or array whose shape has its samples
/// (GZ26b2d).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dimension {
    D1,
    D1Array,
    D2,
    D2Array,
    D3,
    Cube,
    CubeArray,
}

/// The `Channels` of an image of two planes (G52, card #2943), mark TR: an
/// 8-bit first plane, and a second one of half its width and height whose
/// pixels are two 8-bit channels. No public source names the value.
/// Channel 0 is the first plane's, channels 1 and 2 are the second's:
/// what the swizzle of the descriptors names, R from channel 2, G from 0, B
/// from 1 and A one, is then Vulkan's `G8_B8R8_2PLANE_420_UNORM`.
pub const PLANES_420: u64 = 0x42;

/// The `Channels` of an image of two planes of the same size (G1975, card
/// #3444), mark TR. No public source names the value. All else is as in
/// [`PLANES_420`]. Seen in the first compute job of 27.3.1: the second plane
/// has twice the stride of the first and as many rows, up to the last page
/// that is mapped behind it.
///
/// G2057 (card #3484), mark TR: also in the interchange layout, compressed,
/// where the rows of each plane are those of [`plane_row`] and nothing but the
/// model reads the surface, so the metadata is not read.
///
/// [`plane_row`]: super::miptree::plane_row
pub const PLANES_444: u64 = 0x44;

/// The `Channels` of an image of two planes as [`PLANES_420`] is, of ten bits
/// a channel (G2399, card #3580), mark TR. No public source names the value.
/// Each channel is the high ten bits of a 16-bit word, as in the public format
/// `G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16` of Vulkan. Seen in kernels of
/// the setup of 27.3.1: the low six bits of every word were 0, and the second
/// plane had half the rows of the first.
pub const PLANES_420_10: u64 = 0x46;

/// The `Channels` of a view of the first plane of [`PLANES_444`] (G2057, card
/// #3484), mark TR: one unorm channel of 8 bits, as R8, in the interchange
/// layout. No public source names the value.
pub const PLANE_R8: u64 = 0x01;
/// The `Channels` of the format R8G8, which a view of the second plane has.
pub const R8G8: u64 = 0x0a;

/// The `Channels` of an image of an extended range colour plane and an alpha
/// plane (stop G162, card #2973), mark TR. No public source names the value.
/// Public texts name the pair: `b3a8` of Core Video's list, whose first
/// plane is `BGR10_XR` words and whose second is one byte of alpha a pixel,
/// and m1n1's `experiments/dcp.py` has the planes of such a surface, each
/// its tiles of 16 by 16 pixels and its metadata behind them.
pub const PLANES_XR10A8: u64 = 0x4c;
/// The side of a tile of those planes, in pixels.
pub const PLANE_TILE: u32 = 16;

/// Whether `channels` names an image of two planes.
pub fn is_planar(channels: u64) -> bool {
    matches!(
        channels,
        PLANES_420 | PLANES_420_10 | PLANES_444 | PLANES_XR10A8
    )
}

/// The first 16 bytes of a null texture, less its address: 2D, twiddled, R8
/// unorm, 1 by 1, every component the constant 0, and mode 2.
const NULL_TEXTURE: u128 = 2 | 1 << 4 | 0o5555 << 16 | 2 << 104;
/// The address of a texture descriptor, bits 66 to 101.
const ADDRESS: u128 = ((1 << 36) - 1) << 66;

/// Whether `descriptor` is of a null texture (G2030, card #3484), mark TR.
/// The driver of 27.3.1 binds it where the program has no texture. Mesa binds
/// the same one with mode 0 (`agx_set_null_texture`), at an address that
/// maps, and says that only Metal sets a flag for it. A read gives 0, by the
/// swizzle, whatever the memory holds.
pub fn is_null(descriptor: &[u8]) -> bool {
    let Some(words) = descriptor.first_chunk::<16>() else {
        return false;
    };
    u128::from_le_bytes(*words) & !ADDRESS == NULL_TEXTURE
}

/// The element of each value of `Channels`, or `None` for one that Mesa's
/// format table does not name for a sampled image (the 4:2:2 and PVRTC
/// values).
pub fn element(channels: u64) -> Option<Element> {
    Some(match channels {
        // R8, and the first plane of two (G52, G1975)
        0x00 | PLANE_R8 | PLANES_420 | PLANES_444 => Element::pixel(1),
        // R16, R8G8, the 16-bit packed, and the first plane of G2399
        0x09..=0x0e | PLANES_420_10 => Element::pixel(2),
        // R32 .. R8G8B8A8
        // and the first plane of G162
        0x21 | 0x23 | 0x25 | 0x26 | 0x27 | 0x28 | PLANES_XR10A8 => Element::pixel(4),
        // R32G32, R16G16B16A16
        0x31 | 0x32 => Element::pixel(8),
        // R32G32B32 (emulated)
        0x36 => Element::pixel(12),
        // R32G32B32A32
        0x38 => Element::pixel(16),
        // ETC2 RGB8, RGB8A1, EAC R11
        0x58 | 0x5a | 0x5b => Element::block(8, 4, 4),
        // ETC2 RGBA8, EAC RG11
        0x59 | 0x5c => Element::block(16, 4, 4),
        0x60..=0x6d => {
            const ASTC: [(u32, u32); 14] = [
                (4, 4),
                (5, 4),
                (5, 5),
                (6, 5),
                (6, 6),
                (8, 5),
                (8, 6),
                (8, 8),
                (10, 5),
                (10, 6),
                (10, 8),
                (10, 10),
                (12, 10),
                (12, 12),
            ];
            let (w, h) = ASTC[(channels - 0x60) as usize];
            Element::block(16, w, h)
        }
        // BC1, BC4
        0x74 | 0x77 => Element::block(8, 4, 4),
        0x75 | 0x76 | 0x78..=0x7b => Element::block(16, 4, 4),
        _ => return None,
    })
}

/// A texture descriptor, decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Texture {
    pub dimension: Dimension,
    /// The raw `Channels` and `Type`: the host format is chosen from them
    /// with the swizzle and sRGB by the renderer. Of [`PLANES_420`], whose
    /// `Type` is 0, `kind` is what the GPU makes of the two planes
    /// ([`ycbcr`]).
    pub channels: u64,
    pub kind: u64,
    /// The `Channel` of each of R, G, B and A: 0 to 3 a component, 4 one,
    /// 5 zero.
    pub swizzle: [u8; 4],
    pub srgb: bool,
    /// The view's levels.
    pub first_level: u32,
    pub last_level: u32,
    /// A VA of the context: the view's first layer.
    pub address: u64,
    /// The VA of a compressed image's metadata, at the view's first layer.
    pub acceleration: Option<u64>,
    /// Sparse mode (`Mode` 3, GZ27): `address` names the entry of the
    /// view's first layer in a sparse page table (`sparse.rs`), not the
    /// image.
    pub sparse: bool,
    /// The layout of the image from the view's first layer.
    pub shape: Shape,
}

impl Texture {
    pub fn miptree(&self) -> Result<Miptree, String> {
        let tree = Miptree::new(self.shape)?;
        if self.last_level as usize >= tree.levels.len() {
            return Err(format!(
                "a view of levels {} to {} of an image of {}",
                self.first_level,
                self.last_level,
                tree.levels.len()
            ));
        }
        Ok(tree)
    }

    /// GZ28l (F9): the layout a reader of the view's texels reads, through
    /// [`Miptree::through_level`] of the view's last level: the levels
    /// after it are not sampled, and a one-level view near the end of an
    /// image, whose padded span is a whole page from the level's address,
    /// reads no byte past its last element. A sparse texture keeps the
    /// whole layout, which its page table is of.
    pub fn read_tree(&self) -> Result<Miptree, String> {
        let tree = self.miptree()?;
        Ok(match self.sparse {
            true => tree,
            false => tree.through_level(self.last_level),
        })
    }
}

/// The width of the linear 2D image Mesa's Vulkan driver makes of a
/// texel buffer (`AGX_TEXTURE_BUFFER_WIDTH`).
pub const TEXTURE_BUFFER_WIDTH: u32 = 16384;

/// GZ28r: the bytes from the texture's address that a reader of `t`, whose
/// descriptor is `descriptor` and the layout it reads `tree`, takes from
/// guest memory; the rest of `tree.size` reads zero. That is all of it but
/// for a texel buffer ([`buffer_elements`]), whose last row runs past the
/// buffer, into memory that need not map.
pub fn read_span(descriptor: &[u8], t: &Texture, tree: &Miptree) -> u64 {
    match buffer_elements(descriptor, t) {
        Some(n) => (n * u64::from(t.shape.element.bytes)).min(tree.size),
        None => tree.size,
    }
}

/// GZ28r, GZ31r: the elements from the texture's address that a reader of a
/// texel buffer takes, when `t`, whose descriptor is `descriptor`, is one:
/// Mesa's Vulkan driver gives a texel buffer a linear 2D image of
/// [`TEXTURE_BUFFER_WIDTH`] elements a row and the rows its elements fill,
/// with its count of elements in `Buffer size (sw)` and the elements before
/// its first in `Buffer offset (sw)` (`hk_buffer_view.c`), and a shader
/// reads no element at or past the count (`agx_nir_lower_texture.c`,
/// `lower_buffer_texture`, which sends such an index out of the image). The
/// descriptor of an image view leaves those words zero when it is not
/// extended (`hk_image_view.c`), so a count that is not zero and fills the
/// rows the height gives names a texel buffer.
pub fn buffer_elements(descriptor: &[u8], t: &Texture) -> Option<u64> {
    let s = by_name("Texture").unpack(descriptor).ok()?;
    let size = s.get("Buffer size (sw)");
    let buffer = t.dimension == Dimension::D2
        && t.shape.tiling == Tiling::Linear
        && !s.flag("Extended")
        && t.shape.width == TEXTURE_BUFFER_WIDTH
        && t.shape.samples == 1
        && !t.shape.element.is_block()
        && (t.first_level, t.last_level) == (0, 0)
        && size != 0
        && u64::from(t.shape.height) == size.div_ceil(u64::from(TEXTURE_BUFFER_WIDTH));
    buffer.then(|| size + s.get("Buffer offset (sw)"))
}

/// G468 (card #3027), mark TR: what the GPU makes of a texture of two planes
/// ([`PLANES_420`], [`PLANES_444`]), by the four bits behind the stride of its second plane.
/// With 0 a program gets the bytes of the planes. With the others it gets
/// RGB, of the public matrix of BT.601: seen in the pictures `yuv_two_plane*`
/// of `hv/scripts/macos-m1-pictures`, which are our own, against those of a
/// real M1. Any other value is refused by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum YCbCr {
    Planes,
    /// Luma and chroma of 0 to 255.
    Full,
    /// Luma of 16 to 235 and chroma of 16 to 240.
    Video,
    /// The range of [`YCbCr::Video`] with the public matrix of BT.709 (G2403),
    /// seen with ten bits a channel only ([`ten_bit_ycbcr`]).
    Video709,
}

/// [`YCbCr`] by the value of its bits, which `Texture::kind` holds.
pub fn ycbcr(value: u64) -> Result<YCbCr, String> {
    match value {
        0 => Ok(YCbCr::Planes),
        1 => Ok(YCbCr::Full),
        4 => Ok(YCbCr::Video),
        v => Err(format!(
            "two planes with the conversion {v}, of which no colours are known (G468)"
        )),
    }
}

/// [`YCbCr`] by the value of its three bits in a texture of
/// [`PLANES_420_10`].
///
/// G2403 (card #3597), mark TR: 5 is BT.709 in video range. The draw of 27.3.1
/// that samples such a texture treats its three channels alike, so it gets RGB
/// and no planes. It undoes a power of 1.961 with a slope of 1/16 near black
/// and has no matrix for other primaries, and a kernel of the same guest takes
/// the offsets of video range off planes of the same size and layout that it
/// gets with 0. Any other value is refused by name.
pub fn ten_bit_ycbcr(value: u64) -> Result<YCbCr, String> {
    match value {
        0 => Ok(YCbCr::Planes),
        5 => Ok(YCbCr::Video709),
        v => Err(format!(
            "two planes of ten bits with the conversion {v}, of which no colours are known (G2403)"
        )),
    }
}

/// The bytes from row to row that the 16 bits of `descriptor` from bit `at`
/// on name: in units of 16 bytes, less 1.
fn stride(descriptor: &[u8], at: u32) -> u32 {
    ((super::cmdbuf::bits(descriptor, at, 16) << 4) + 16) as u32
}

/// The address and the layout of the second plane of `t`, whose descriptor
/// is `descriptor`, when its `Channels` names two ([`is_planar`]).
///
/// G52 (card #2943), mark TR, of [`PLANES_420`]: its extended word names them: the address in the 36 bits
/// where a compressed image has its metadata's, in units of 16 bytes, and
/// the stride behind it, encoded as the first plane's. Counted in all 24
/// launches of a boot of 13.5 that sample such a texture: the address is a
/// whole first plane behind the first, the stride is the first plane's, and
/// the pages of one and a half planes are mapped.
pub fn second_plane(descriptor: &[u8], t: &Texture) -> Result<Option<(u64, Miptree)>, String> {
    if !is_planar(t.channels) {
        return Ok(None);
    }
    if descriptor.len() < TEXTURE_SIZE {
        return Err("a texture of two planes with no extended word".into());
    }
    let bits = |start, size| super::cmdbuf::bits(descriptor, start, size);
    if t.channels == PLANES_XR10A8 {
        // G162: checked by `decode_texture`. G2053: a linear one names the
        // second stride too.
        let linear = super::miptree::tiling_of(bits(4, 2)) == Some(Tiling::Linear);
        let tree = Miptree::new(Shape {
            element: Element::pixel(1),
            linear_stride: if linear {
                stride(descriptor, 164)
            } else {
                t.shape.linear_stride / 4
            },
            ..t.shape
        })
        .map_err(|e| format!("the second plane of a texture: {e}"))?;
        return Ok(Some((bits(128, 36) << 4, tree)));
    }
    // G84 (card #2943, TR, Q9 = O1): bit 185 is set in all those launches,
    // the only bit past the stride, and no public source names it. The bits
    // before 184 are those of [`ycbcr`]: bit 180, set in the textures of 6016
    // by 6016 of the login window (G378, card #3018), is conversion 1. It is
    // no 17th bit of the stride: the 16 bits before it are the first plane's
    // stride, and with it a row had over 1 MiB.
    //
    // G2399 (card #3580), mark TR: with ten bits a channel, bits 183 and 184
    // are set in place of bit 185. So bits 183 to 185 are 4 for 8 bits and 3
    // for ten, and the conversion is the three bits before them
    // ([`ten_bit_ycbcr`]): with 0 the kernel that samples the texture has the
    // offsets and the products of a conversion itself. Any other value of the
    // bits from 183 on is refused.
    let deep = t.channels == PLANES_420_10;
    if deep && bits(183, 9) != TEN_BITS {
        return Err(format!(
            "a texture of two planes of ten bits with {:#x} past its second stride (G2399)",
            bits(180, 12)
        ));
    }
    if !deep && let Some(bit) = (184..192).find(|bit| *bit != 185 && bits(*bit, 1) != 0) {
        return Err(format!(
            "a texture of two planes with bit {bit} set, past its second stride (G52)"
        ));
    }
    let part = if t.channels == PLANES_444 { 1 } else { 2 };
    let tree = Miptree::new(Shape {
        element: Element::pixel(if deep { 4 } else { 2 }),
        width: t.shape.width / part,
        height: t.shape.height / part,
        linear_stride: if bits(4, 2) == super::miptree::INTERCHANGE {
            super::miptree::plane_row(t.shape.width, 2, bits(164, 16))
                .ok_or("a texture of two planes with a short second row (G2057)")?
        } else {
            stride(descriptor, 164)
        },
        ..t.shape
    })
    .map_err(|e| format!("the second plane of a texture: {e}"))?;
    Ok(Some((bits(128, 36) << 4, tree)))
}

/// The guest memory of each plane of `t`, whose descriptor is `descriptor`:
/// the levels up to its last, and of a texture of two planes (G52) the
/// second plane. A plane with no readable layout reaches to the end of
/// memory. What a program writes is compared with every one of them before
/// a host copy of the texture is sampled (N3 of #2943, N4 of #2944).
pub fn plane_spans(descriptor: &[u8], t: &Texture) -> Vec<std::ops::Range<u64>> {
    let to = |at: u64, size: u64| at..at.saturating_add(size.max(1));
    let first = t
        .read_tree()
        .map_or(t.address..u64::MAX, |m| to(t.address, m.size));
    let second = match second_plane(descriptor, t) {
        Ok(plane) => plane.map(|(at, m)| to(at, m.size)),
        Err(_) => Some(0..u64::MAX),
    };
    std::iter::once(first).chain(second).collect()
}

/// The bits past the conversion of a texture of [`PLANES_420_10`], from bit 183
/// on.
const TEN_BITS: u64 = 3;

/// Decode a `Texture` descriptor.
pub fn decode_texture(bytes: &[u8]) -> Result<Texture, String> {
    let s = by_name("Texture").unpack(bytes)?;
    let name = |what: String| format!("a texture: {what}");
    let dimension = match s.get("Dimension") {
        0 => Dimension::D1,
        1 => Dimension::D1Array,
        2 => Dimension::D2,
        3 => Dimension::D2Array,
        5 => Dimension::D3,
        6 => Dimension::Cube,
        7 => Dimension::CubeArray,
        // GZ26b2d: a multisampled image is a 2D image or array of samples,
        // its count in `Samples` (`Miptree`'s pixels of samples side by
        // side, GZ16e).
        4 => Dimension::D2,
        8 => Dimension::D2Array,
        d => return Err(name(format!("dimension {d}"))),
    };
    let ms = matches!(s.get("Dimension"), 4 | 8);
    let tiling = super::miptree::tiling_of(s.get("Layout"))
        .ok_or_else(|| name(format!("layout {}", s.get("Layout"))))?;
    let channels = s.get("Channels");
    let element = element(channels)
        .ok_or_else(|| name(format!("channels {channels:#x}, not sampled by Mesa")))?;
    // `Samples` is 2 (0) or 4 (1) samples of a multisampled image, and 0
    // for every other.
    let samples = match (ms, s.get("Samples")) {
        (false, 0) => 1,
        (false, _) => {
            return Err(name(
                "a sample count of an image that is not multisampled".into(),
            ));
        }
        (true, 0) => 2,
        (true, _) => 4,
    };
    // Mode 3 is the sparse mode Mesa's Vulkan driver writes (GZ27). Mode 2
    // is a null texture's ([`is_null`]). Any other is refused.
    let sparse = match s.get("Mode") {
        0 => false,
        2 if is_null(bytes) => false,
        3 => true,
        m => return Err(name(format!("image mode {m}"))),
    };
    if s.get("Compression") != 0 {
        return Err(name(format!("compression {:#x}", s.get("Compression"))));
    }
    let swizzle = ["Swizzle R", "Swizzle G", "Swizzle B", "Swizzle A"].map(|f| s.get(f) as u8);
    let width = s.get("Width") as u32;
    let height = s.get("Height") as u32;
    let first_level = s.get("First level") as u32;
    let last_level = s.get("Last level") as u32;
    if first_level > last_level {
        return Err(name(format!("levels {first_level} to {last_level}")));
    }
    let mut compressed = s.flag("Compressed");
    let extended = s.flag("Extended");
    if compressed && !extended {
        return Err(name("compressed with no extended word".into()));
    }
    // G52: only the form of the launches that name the value.
    let half = matches!(channels, PLANES_420 | PLANES_420_10);
    let planes = half || channels == PLANES_444;
    let interchange = s.get("Layout") == super::miptree::INTERCHANGE;
    let mut tiling = tiling;
    // G2057: the row of a plane in the interchange layout, whose metadata is
    // not read.
    let mut plane_row = None;
    let single = dimension == Dimension::D2
        && !ms
        && !sparse
        && !s.flag("Unk mipmapped")
        && (first_level, last_level) == (0, 0);
    if interchange && compressed && single {
        if channels == PLANES_444 || super::miptree::is_plane_view(channels) {
            plane_row = super::miptree::plane_row(
                width,
                element.bytes,
                super::cmdbuf::bits(bytes, 110, 14),
            );
        }
        if plane_row.is_some() {
            tiling = Tiling::Linear;
            compressed = false;
        }
    }
    if channels == PLANE_R8 && (plane_row.is_none() || s.get("Type") != 0 || s.flag("sRGB")) {
        return Err(name(
            "of one plane of two that is not a compressed unorm image in the interchange layout (G2057)"
                .into(),
        ));
    }
    if planes {
        let why = if dimension != Dimension::D2 || ms || sparse {
            "that is not a plain 2D image"
        } else if tiling != Tiling::Linear || !extended || compressed {
            "that is not linear with an extended word"
        } else if (first_level, last_level) != (0, 0) {
            "with more than one level"
        } else if s.get("Type") != 0 || s.flag("sRGB") {
            "of a type other than unorm"
        } else if half && !(width.is_multiple_of(2) && height.is_multiple_of(2)) {
            "of an odd width or height"
        } else {
            ""
        };
        if !why.is_empty() {
            return Err(name(format!("two planes {why} (G52)")));
        }
    }
    // G162: the form of the render targets of that format
    // (`target::alpha_plane`), read in the layout they are written in
    // (`Target::planes`).
    let xr_planes = channels == PLANES_XR10A8;
    // G2053 (card #3484), mark TR: the linear form, whose descriptor has the
    // stride of each plane where [`PLANES_420`] has them.
    let xr_linear = xr_planes && tiling == Tiling::Linear;
    if xr_planes {
        let across = u64::from(width.div_ceil(PLANE_TILE) - 1);
        let tiles = [110, 164].map(|at| super::cmdbuf::bits(bytes, at, 14));
        let why = if dimension != Dimension::D2 || ms || sparse || s.flag("Unk mipmapped") {
            "that is not a plain 2D image".to_owned()
        } else if xr_linear && (!extended || compressed || s.flag("Page-aligned layers")) {
            "that is linear with other flags than an extended word (G2053)".to_owned()
        } else if !xr_linear && (s.get("Layout") != super::miptree::INTERCHANGE || !compressed) {
            "that is not compressed in the interchange layout".to_owned()
        } else if (first_level, last_level) != (0, 0) {
            "with more than one level".to_owned()
        } else if s.get("Type") != 5 || s.flag("sRGB") {
            "of a type other than XR".to_owned()
        } else if xr_linear {
            match super::cmdbuf::bits(bytes, 180, 12) {
                0 => String::new(),
                _ => "with bits set past its second plane".to_owned(),
            }
        } else if tiles != [across; 2] {
            format!(
                "of {width} pixels with {} and {} tiles in a row",
                tiles[0] + 1,
                tiles[1] + 1
            )
        } else {
            String::new()
        };
        if !why.is_empty() {
            return Err(name(format!("two planes {why} (G162)")));
        }
        if xr_linear {
            let strides = [110, 164].map(|at| stride(bytes, at));
            super::target::check_plane_strides(width, strides).map_err(name)?;
        }
        tiling = Tiling::Linear;
        compressed = false;
    }
    let mut shape = Shape {
        tiling,
        element,
        width,
        height,
        layers: 1,
        mipmapped: s.flag("Unk mipmapped"),
        mipmapped_z: dimension == Dimension::D3,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed,
        samples,
    };
    if let Some(row) = plane_row {
        shape.linear_stride = row;
    } else if xr_linear {
        shape.linear_stride = stride(bytes, 110);
    } else if xr_planes {
        shape.linear_stride = width.next_multiple_of(PLANE_TILE) * 4;
    } else if tiling == Tiling::Linear {
        // The stride shares bits 126 and 127 with the two flags of a
        // non-linear image: Mesa's strides fit in the 16 bits below them.
        if s.flag("Page-aligned layers") {
            return Err(name("linear with page-aligned layers".into()));
        }
        shape.linear_stride = stride(bytes, 110);
        if extended && !planes {
            if !matches!(dimension, Dimension::D1Array | Dimension::D2Array) {
                return Err(name(
                    "a linear image with an extended word that is not an array".into(),
                ));
            }
            shape.layers = s.get("Depth (linear)") as u32;
            shape.linear_layer_stride = s.get("Layer stride (linear)") + 0x80;
        }
        if shape.mipmapped {
            return Err(name("a linear image with mipmaps".into()));
        }
    } else {
        let depth = s.get("Depth") as u32;
        shape.page_aligned_layers = s.flag("Page-aligned layers");
        shape.layers = match dimension {
            Dimension::Cube | Dimension::CubeArray => depth * 6,
            // G513 (card #3046), mark TR: Metal of macOS 13 leaves the count
            // of the layers of an array in the depth of a 2D view of one of
            // them, whose address is that of the layer.
            Dimension::D2 => 1,
            Dimension::D1 if depth != 1 => {
                return Err(name(format!("a single image of depth {depth}")));
            }
            _ => depth,
        };
    }
    if matches!(dimension, Dimension::Cube | Dimension::CubeArray) && width != height {
        return Err(name(format!("a cube of {width} by {height}")));
    }
    // GZ31a (C1): Mesa's Vulkan driver views one level of a block-
    // compressed image in a format of its blocks (`view_denominator` of
    // `hk_image_view.c`, `pack_texture`) at that level's address, with
    // that level's sides in blocks and the image's `Unk mipmapped`, and
    // names it levels 0 to 1. Its one level is the view's level 0: the
    // sides of a level of 1 by 1 blocks, or an image of one level, give
    // no level 1, which nothing samples. Such a view is levels 0 to 0.
    // Any other view past the levels of its sides is still refused (by
    // `Texture::miptree`).
    let mut last_level = last_level;
    if (first_level, last_level) == (0, 1)
        && Miptree::new(shape).is_ok_and(|tree| tree.levels.len() == 1)
    {
        last_level = 0;
    }
    if s.get("Layout") == super::miptree::INTERCHANGE && !xr_planes && !sparse {
        // G240: the layout of the render target of the same surface.
        shape = super::miptree::interchange(shape);
    }
    let acceleration = shape.compressed.then(|| s.get("Acceleration buffer"));
    let address = s.get("Address");
    if sparse {
        // The address names a sparse page table, not the image.
    } else if s.get("Layout") == super::miptree::INTERCHANGE {
        let surface = super::interchange::Surface {
            address,
            bytes: Miptree::new(shape).map_or(0, |t| t.size),
            sides: (width, height),
            rows: shape.tiling == Tiling::Linear,
        };
        super::interchange::surface(surface, "a texture");
    } else {
        super::interchange::reader(address, s.get("Layout"), "a texture");
    }
    let texture = Texture {
        dimension,
        channels,
        kind: if channels == PLANES_420_10 {
            let conversion = super::cmdbuf::bits(bytes, 180, 3);
            ten_bit_ycbcr(conversion).map_err(name)?;
            conversion
        } else if planes {
            let conversion = super::cmdbuf::bits(bytes, 180, 4);
            ycbcr(conversion).map_err(name)?;
            conversion
        } else {
            s.get("Type")
        },
        swizzle,
        srgb: s.flag("sRGB"),
        first_level,
        last_level,
        address,
        acceleration,
        sparse,
        shape,
    };
    second_plane(bytes, &texture).map_err(name)?;
    Ok(texture)
}

/// A texture descriptor of the forms [`decode_texture`] takes, for the
/// tests and the scenes that stand in for Mesa.
pub fn encode_texture(t: &Texture) -> Vec<u8> {
    let ms = t.shape.samples > 1;
    let dim = match t.dimension {
        Dimension::D1 => 0,
        Dimension::D1Array => 1,
        Dimension::D2 if ms => 4,
        Dimension::D2Array if ms => 8,
        Dimension::D2 => 2,
        Dimension::D2Array => 3,
        Dimension::D3 => 5,
        Dimension::Cube => 6,
        Dimension::CubeArray => 7,
    };
    let sh = &t.shape;
    let tiling = match sh.tiling {
        Tiling::Linear => 0,
        Tiling::Twiddled => 1,
        Tiling::Gpu => 2,
    };
    let mut fields: Vec<(&str, u64)> = vec![
        ("Dimension", dim),
        ("Layout", tiling),
        ("Channels", t.channels),
        ("Type", t.kind),
        ("Swizzle R", u64::from(t.swizzle[0])),
        ("Swizzle G", u64::from(t.swizzle[1])),
        ("Swizzle B", u64::from(t.swizzle[2])),
        ("Swizzle A", u64::from(t.swizzle[3])),
        ("Width", u64::from(sh.width)),
        ("Height", u64::from(sh.height)),
        ("First level", u64::from(t.first_level)),
        ("Last level", u64::from(t.last_level)),
        ("Address", t.address),
        ("Unk mipmapped", u64::from(sh.mipmapped)),
        ("sRGB", u64::from(t.srgb)),
    ];
    if ms {
        fields.push(("Samples", u64::from(sh.samples == 4)));
    }
    let cube = matches!(t.dimension, Dimension::Cube | Dimension::CubeArray);
    if sh.tiling == Tiling::Linear {
        if sh.layers > 1 || sh.linear_layer_stride != 0 {
            fields.push(("Extended", 1));
            fields.push(("Depth (linear)", u64::from(sh.layers)));
            fields.push(("Layer stride (linear)", sh.linear_layer_stride - 0x80));
        }
    } else {
        fields.push((
            "Depth",
            u64::from(if cube { sh.layers / 6 } else { sh.layers }),
        ));
        fields.push(("Page-aligned layers", u64::from(sh.page_aligned_layers)));
    }
    if let Some(a) = t.acceleration {
        fields.push(("Compressed", 1));
        fields.push(("Extended", 1));
        fields.push(("Acceleration buffer", a));
    }
    if t.sparse {
        fields.push(("Mode", 3));
    }
    let mut out = by_name("Texture").pack(&fields);
    if sh.tiling == Tiling::Linear {
        super::cmdbuf::set_bits(&mut out, 110, 16, u64::from((sh.linear_stride - 16) >> 4));
    }
    out
}

/// `Filter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Filter {
    Nearest,
    Linear,
    /// 4 by 4 texels, which the module takes itself (G2398, card #3580).
    Bicubic,
}

/// `Mip filter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MipFilter {
    None,
    Nearest,
    Linear,
}

/// `Wrap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wrap {
    ClampToEdge,
    Repeat,
    MirroredRepeat,
    ClampToBorder,
    /// GL's `GL_CLAMP`, which Mesa's GL driver lowers in the shader and does
    /// not emit.
    ClampGl,
    MirroredClampToEdge,
}

/// `Border colour`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Border {
    TransparentBlack,
    OpaqueBlack,
    OpaqueWhite,
    /// The four 32-bit words of a `Border` that follows the sampler.
    Custom,
}

/// A sampler descriptor, decoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sampler {
    pub min_lod: f32,
    pub max_lod: f32,
    pub max_anisotropy: u32,
    pub magnify: Filter,
    pub minify: Filter,
    pub mip: MipFilter,
    pub wrap: [Wrap; 3],
    /// Unnormalised coordinates.
    pub pixel_coordinates: bool,
    /// The compare function's raw `Compare func`, when compare is enabled.
    pub compare: Option<u64>,
    pub border: Border,
    pub seamful_cubes: bool,
}

/// Decode a `Sampler` descriptor.
pub fn decode_sampler(bytes: &[u8]) -> Result<Sampler, String> {
    let s = by_name("Sampler").unpack(bytes)?;
    // The table holds the field to its three names.
    let filter = |f: &str| match s.get(f) {
        0 => Filter::Nearest,
        1 => Filter::Linear,
        _ => Filter::Bicubic,
    };
    let wrap = |f: &str| match s.get(f) {
        0 => Ok(Wrap::ClampToEdge),
        1 => Ok(Wrap::Repeat),
        2 => Ok(Wrap::MirroredRepeat),
        3 => Ok(Wrap::ClampToBorder),
        4 => Err(format!(
            "a sampler whose {f} is GL's clamp, which Mesa lowers"
        )),
        _ => Ok(Wrap::MirroredClampToEdge),
    };
    Ok(Sampler {
        min_lod: s.float("Minimum LOD"),
        max_lod: s.float("Maximum LOD"),
        max_anisotropy: s.get("Maximum anisotropy") as u32,
        magnify: filter("Magnify"),
        minify: filter("Minify"),
        mip: match s.get("Mip filter") {
            0 => MipFilter::None,
            1 => MipFilter::Nearest,
            _ => MipFilter::Linear,
        },
        wrap: [wrap("Wrap S")?, wrap("Wrap T")?, wrap("Wrap R")?],
        pixel_coordinates: s.flag("Pixel coordinates"),
        compare: s.flag("Compare enable").then(|| s.get("Compare func")),
        border: match s.get("Border colour") {
            0 => Border::TransparentBlack,
            1 => Border::OpaqueBlack,
            2 => Border::OpaqueWhite,
            _ => Border::Custom,
        },
        seamful_cubes: s.flag("Seamful cube maps"),
    })
}

/// The four words of a custom border colour, as the format's channels.
pub fn decode_border(bytes: &[u8]) -> Result<[u32; 4], String> {
    let s = by_name("Border").unpack(bytes)?;
    Ok(["Channel 0", "Channel 1", "Channel 2", "Channel 3"].map(|f| s.get(f) as u32))
}
