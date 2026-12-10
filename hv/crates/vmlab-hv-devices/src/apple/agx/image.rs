//! The images a kernel writes (phase asahi GS2, card GZ16 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-g, GD14): the PBE descriptor
//! that an `imgw` names, read into the layout of `miptree.rs` and the host
//! format of a storage image, and the write-back of the host copy into
//! guest memory in that layout (GF16), with the conversions that GZ10
//! wrote in both directions.
//!
//! A kernel's image is a view: one level of the image and the layers from
//! the descriptor's address on. The host copy is that level, every layer
//! of the view, in the packed form of `Miptree::to_host`, which is the form
//! a Vulkan copy between a buffer and an image reads and writes. The
//! write-back converts the image's span to the host form, puts the view's
//! level in, and converts it back (`Miptree::to_guest`), so every other
//! level and the padding keep the bytes guest memory had.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `genxml/cmdbuf.xml` (`PBE`),
//! `gallium/drivers/asahi/agx_state.c` (`agx_batch_upload_pbe`: the address
//! is that of the view's first layer, `Level` the view's level, a cube and
//! a 3D image of the driver's own are a 2D array, a linear stride is
//! written less 4 and a linear array's layer stride less 128 in the
//! extended word, a non-linear image names its levels and the view's
//! layers; a multisampled image is bound as a linear 2D image, a buffer
//! image as a 2D image 16,384 texels wide; `agx_upload_textures`: image
//! `n` is the pair of state slots after the textures, its texture
//! descriptor for loads and its PBE descriptor for stores). Read for facts
//! under D3, nothing copied.
//!
//! What Mesa's GL driver does not emit for a written image, and what this
//! card does not take, is refused by name (GD8): a multisampled, sparse or
//! compressed image, a 3D image at a level other than 0 of a mipmapped
//! image (the descriptor names the level's depth, not the image's), and a
//! format that no host storage image holds (GH10: sRGB, the block formats,
//! a swizzle other than the identity and BGRA). An image atomic needs no
//! storage image: Mesa's code computes the texel's address from the PBE
//! descriptor's sideband ([`encode_pbe`]) and writes guest memory (GZ16b).
//! An image of a format no host storage image holds, or of a kernel with an
//! image atomic, is reached by address ([`WrittenImage::address_image`],
//! GZ16c).

use ash::vk;
use vmlab_hv_agx::translate::{
    AddressImage, Channel, ChannelKind, Class, Encoding, TexelFormat, TexelLayout, TexelTiling,
};

use super::cmdbuf::by_name;
use super::miptree::{Miptree, Shape, Tiling};
use super::sampling;
use super::texture::{self, Dimension, Texture};

/// The bytes of a PBE descriptor.
pub const PBE_SIZE: usize = 24;

/// A written image as its PBE descriptor names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WrittenImage {
    /// The dimension of the host's storage image: a 1D image is a 2D image
    /// of one row, as Mesa writes it.
    pub dimension: Dimension,
    pub channels: u64,
    pub kind: u64,
    /// The memory channel of each component (`Swizzle R` to `A`).
    pub swizzle: [u8; 4],
    pub srgb: bool,
    /// The view's level.
    pub level: u32,
    /// A VA of the context: the view's first layer.
    pub address: u64,
    /// The layout of the image from the view's first layer: its layers are
    /// the view's.
    pub shape: Shape,
}

/// Decode a PBE descriptor of a written image.
pub fn decode_pbe(bytes: &[u8]) -> Result<WrittenImage, String> {
    let s = by_name("PBE").unpack(bytes)?;
    let name = |what: String| format!("a written image: {what}");
    let dimension = match s.get("Dimension") {
        0 | 2 => Dimension::D2,
        1 | 3 => Dimension::D2Array,
        5 => Dimension::D3,
        // GZ26b2e: a multisampled image, written by address only (the
        // store of `libagx_decompress`), its count in `Samples`.
        4 => Dimension::D2,
        8 => Dimension::D2Array,
        d => return Err(name(format!("dimension {d}, which Mesa does not write"))),
    };
    let ms = matches!(s.get("Dimension"), 4 | 8);
    let tiling = match s.get("Layout") {
        0 => Tiling::Linear,
        1 => Tiling::Twiddled,
        2 => Tiling::Gpu,
        l => return Err(name(format!("layout {l} (Interchange)"))),
    };
    let channels = s.get("Channels");
    let element = texture::element(channels)
        .ok_or_else(|| name(format!("channels {channels:#x}, which Mesa does not name")))?;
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
    if s.get("Mode") != 0 {
        return Err(name(format!("image mode {} (sparse)", s.get("Mode"))));
    }
    if s.flag("Compressed") {
        return Err(name("compressed".into()));
    }
    let level = s.get("Level") as u32;
    let mut shape = Shape {
        tiling,
        element,
        width: s.get("Width") as u32,
        height: s.get("Height") as u32,
        layers: 1,
        mipmapped: s.flag("Unk mipmapped"),
        mipmapped_z: dimension == Dimension::D3,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples,
    };
    let mut levels = 1;
    if tiling == Tiling::Linear {
        // The stride shares its bits with the levels and the layers of a
        // non-linear image.
        shape.linear_stride = s.get("Stride") as u32 + 4;
        if s.flag("Extended") {
            shape.layers = s.get("Depth (linear)") as u32;
            shape.linear_layer_stride = s.get("Layer stride (linear)") + 0x80;
        }
        if shape.mipmapped || level != 0 {
            return Err(name("a linear image with mipmaps".into()));
        }
    } else {
        levels = s.get("Levels") as u32;
        shape.layers = s.get("Layers") as u32;
        shape.page_aligned_layers = s.flag("Page-aligned layers");
    }
    if dimension == Dimension::D3 && shape.mipmapped && level != 0 {
        return Err(name(format!(
            "level {level} of a mipmapped 3D image, whose descriptor names the level's depth"
        )));
    }
    if dimension == Dimension::D2 && shape.layers != 1 {
        return Err(name(format!("a single image of {} layers", shape.layers)));
    }
    let image = WrittenImage {
        dimension,
        channels,
        kind: s.get("Type"),
        swizzle: ["Swizzle R", "Swizzle G", "Swizzle B", "Swizzle A"].map(|f| s.get(f) as u8),
        srgb: s.flag("sRGB"),
        level,
        address: s.get("Buffer"),
        shape,
    };
    let tree = image.miptree()?;
    if tree.levels.len() < levels as usize {
        return Err(name(format!(
            "{levels} levels named, {} in the layout",
            tree.levels.len()
        )));
    }
    Ok(image)
}

impl WrittenImage {
    /// The image a kernel loads through the texture descriptor `t` (an
    /// `smpi` marked `rw`), as a storage image of the host: its first
    /// level, and a cube as the 2D array of its faces, as Mesa reads it.
    pub fn from_texture(t: &Texture) -> Result<WrittenImage, String> {
        if t.acceleration.is_some() {
            return Err("a loaded image: compressed".into());
        }
        if t.sparse {
            // The storage image of a kernel is the image's own memory; a
            // sparse one reaches it through its page table (GZ27, GD20).
            return Err("a loaded image in sparse mode, which a kernel does not yet".into());
        }
        let dimension = match t.dimension {
            Dimension::D1 | Dimension::D2 => Dimension::D2,
            Dimension::D3 => Dimension::D3,
            _ => Dimension::D2Array,
        };
        if dimension == Dimension::D3 && t.shape.mipmapped && t.first_level != 0 {
            return Err(format!(
                "a loaded image: level {} of a mipmapped 3D image",
                t.first_level
            ));
        }
        // A storage image reads the format's channels and gives zero and
        // one for the rest, which is the swizzle Mesa writes for them.
        let swizzle = t.swizzle.map(|c| if c < 4 { c } else { 0 });
        let image = WrittenImage {
            dimension,
            channels: t.channels,
            kind: t.kind,
            swizzle,
            srgb: t.srgb,
            level: t.first_level,
            address: t.address,
            shape: t.shape,
        };
        image.miptree()?;
        Ok(image)
    }

    /// The layout of the image in guest memory, from the view's first
    /// layer.
    pub fn miptree(&self) -> Result<Miptree, String> {
        let tree = Miptree::new(self.shape)?;
        if self.level as usize >= tree.levels.len() {
            return Err(format!(
                "a written image: level {} of an image of {}",
                self.level,
                tree.levels.len()
            ));
        }
        Ok(tree)
    }

    /// The class of the values a kernel stores (`sampling::class`).
    pub fn class(&self) -> Class {
        sampling::class(self.kind)
    }

    /// The view's level and layers as the host's storage image holds them:
    /// its width, height and depth, and its layers.
    pub fn extent(&self, tree: &Miptree) -> (vk::Extent3D, u32) {
        let lv = &tree.levels[self.level as usize];
        match self.dimension {
            Dimension::D3 => (
                vk::Extent3D {
                    width: lv.width,
                    height: lv.height,
                    depth: lv.layers,
                },
                1,
            ),
            _ => (
                vk::Extent3D {
                    width: lv.width,
                    height: lv.height,
                    depth: 1,
                },
                lv.layers,
            ),
        }
    }

    /// Where the view's level is in the host form of [`Self::miptree`]:
    /// its offset and its bytes, every layer.
    pub fn view_range(&self, tree: &Miptree) -> (usize, usize) {
        let at = tree.host_offset(self.level) as usize;
        let lv = &tree.levels[self.level as usize];
        let len = lv.width_el as usize
            * lv.height_el as usize
            * lv.layers as usize
            * self.shape.element.bytes as usize;
        (at, len)
    }

    /// The host copy of the view from `guest`, the image's span.
    pub fn view_from(&self, tree: &Miptree, guest: &[u8]) -> Vec<u8> {
        let host = tree.to_host(guest);
        let (at, len) = self.view_range(tree);
        host[at..at + len].to_vec()
    }

    /// Write the host copy `view` back into `guest`, the image's span, in
    /// its layout: the other levels and the padding keep their bytes.
    pub fn write_back(&self, tree: &Miptree, guest: &mut [u8], view: &[u8]) {
        let mut host = tree.to_host(guest);
        let (at, len) = self.view_range(tree);
        host[at..at + len].copy_from_slice(&view[..len]);
        tree.to_guest(&host, guest);
    }

    /// The host format of the storage image, or why there is none (GH10).
    pub fn storage_format(&self) -> Result<vk::Format, String> {
        if self.srgb {
            return Err("an sRGB image, which no host storage image holds (GH10)".into());
        }
        let t = Texture {
            dimension: self.dimension,
            channels: self.channels,
            kind: self.kind,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: self.level,
            last_level: self.level,
            address: self.address,
            acceleration: None,
            sparse: false,
            shape: self.shape,
        };
        let host = sampling::host_format(&t)?;
        if host.etc.is_some() || self.shape.element.is_block() {
            return Err("a written image of a block format".into());
        }
        let n = host
            .chans
            .iter()
            .take_while(|c| **c != sampling::Chan::None)
            .count()
            .max(1);
        let identity = self
            .swizzle
            .iter()
            .take(n)
            .enumerate()
            .all(|(i, s)| *s as usize == i);
        if identity {
            return Ok(host.format);
        }
        if host.format == vk::Format::R8G8B8A8_UNORM && self.swizzle == [2, 1, 0, 3] {
            return Ok(vk::Format::B8G8R8A8_UNORM);
        }
        Err(format!(
            "a written image with the swizzle {:?}, which no host storage image holds (GH10)",
            self.swizzle
        ))
    }
}

/// The format of a texel by address (GZ16c) of `channels`, `kind` and
/// sRGB: channel 0 in the low bits, as GZ10's host formats read them
/// (`sampling::host_format`), or the refusal by name.
pub fn texel_format(
    channels: u64,
    kind: u64,
    srgb: bool,
    store_swizzle: [u8; 4],
    load_swizzle: [u8; 4],
) -> Result<TexelFormat, String> {
    let ck = match kind {
        0 => ChannelKind::Unorm,
        1 => ChannelKind::Snorm,
        2 => ChannelKind::Uint,
        3 => ChannelKind::Sint,
        4 => ChannelKind::Float,
        k => return Err(format!("an image by address of type {k}")),
    };
    let ch = |bits: &[u32]| {
        let mut out = [None; 4];
        let mut shift = 0;
        for (o, b) in out.iter_mut().zip(bits) {
            *o = Some(Channel {
                kind: ck,
                bits: *b,
                shift,
            });
            shift += b;
        }
        Encoding::Channels(out)
    };
    let (bytes, encoding) = match (channels, kind) {
        (0x00, _) => (1, ch(&[8])),
        (0x0a, _) => (2, ch(&[8, 8])),
        (0x28, _) => (4, ch(&[8, 8, 8, 8])),
        (0x09, _) => (2, ch(&[16])),
        (0x23, _) => (4, ch(&[16, 16])),
        (0x32, _) => (8, ch(&[16, 16, 16, 16])),
        (0x21, _) => (4, ch(&[32])),
        (0x31, _) => (8, ch(&[32, 32])),
        (0x38, _) => (16, ch(&[32, 32, 32, 32])),
        (0x26, 0 | 2 | 3) => (4, ch(&[10, 10, 10, 2])),
        (0x25, 4) => (4, Encoding::Rg11B10F),
        (0x27, 4) => (4, Encoding::Rgb9E5),
        (0x0b, 0) => (2, ch(&[5, 6, 5])),
        (0x0c, 0) => (2, ch(&[4, 4, 4, 4])),
        (0x0d | 0x0e, _) => {
            return Err(format!(
                "an image by address of channels {channels:#x}, the 16-bit packed channels with a one-bit alpha, whose bit order no source gives"
            ));
        }
        _ => {
            return Err(format!(
                "an image by address of channels {channels:#x} and type {kind}, which the shader does not convert"
            ));
        }
    };
    let f = TexelFormat {
        bytes,
        encoding,
        srgb,
        store_swizzle,
        load_swizzle,
    };
    f.check().map_err(|e| format!("an image by address: {e}"))?;
    Ok(f)
}

impl WrittenImage {
    /// The image by address of state slot `slot` (GZ16c): the view's level
    /// as `Miptree::offset` places its texels, and the format converted in
    /// the shader. `load_swizzle` is what each component of a load reads
    /// (a texture descriptor's swizzle); a PBE's loads are not made.
    pub fn address_image(&self, slot: u32, load_swizzle: [u8; 4]) -> Result<AddressImage, String> {
        let tree = self.miptree()?;
        if self.shape.element.is_block() {
            return Err("an image by address of a block format".into());
        }
        let format = texel_format(
            self.channels,
            self.kind,
            self.srgb,
            self.swizzle,
            load_swizzle,
        )?;
        let lv = &tree.levels[self.level as usize];
        let tiling = match self.shape.tiling {
            Tiling::Linear => TexelTiling::Linear {
                stride: self.shape.linear_stride,
            },
            Tiling::Gpu | Tiling::Twiddled => TexelTiling::Tiled {
                tile: lv.tile,
                across: lv.stride_el.div_ceil(lv.tile.0),
            },
        };
        let layout = TexelLayout {
            base: self.address.wrapping_add(lv.offset),
            layer_stride: tree.layer_stride,
            bytes: self.shape.element.bytes,
            width: lv.width,
            height: lv.height,
            layers: lv.layers,
            tiling,
            samples: self.shape.samples,
        };
        if layout.bytes != format.bytes {
            return Err(format!(
                "an image by address of {}-byte elements in a {}-byte format",
                layout.bytes, format.bytes
            ));
        }
        Ok(AddressImage {
            slot,
            format,
            layout,
        })
    }
}

/// A PBE descriptor of the forms [`decode_pbe`] takes, for the tests: the
/// fields Mesa's `agx_batch_upload_pbe` writes for an image of `shape`
/// viewed at `level`. A non-linear image's descriptor, which is not
/// extended, carries the sideband the driver writes for image atomics
/// (GZ16b): the level's offset, its tile and the layer stride, which
/// `libagx_image_texel_address` reads to compute a texel's address.
pub fn encode_pbe(image: &WrittenImage) -> Vec<u8> {
    let sh = &image.shape;
    let dim = match image.dimension {
        Dimension::D1 | Dimension::D2 => 2,
        Dimension::D1Array | Dimension::D2Array | Dimension::Cube | Dimension::CubeArray => 3,
        Dimension::D3 => 5,
    };
    let tiling = match sh.tiling {
        Tiling::Linear => 0,
        Tiling::Twiddled => 1,
        Tiling::Gpu => 2,
    };
    // GZ26b4b: a multisampled image is dimension 4 or 8 of the decode,
    // its count in `Samples`.
    let dim = match (sh.samples > 1, dim) {
        (true, 2) => 4,
        (true, _) => 8,
        (false, d) => d,
    };
    let mut fields: Vec<(&str, u64)> = vec![
        ("Dimension", dim),
        ("Samples", u64::from(sh.samples == 4)),
        ("Layout", tiling),
        ("Channels", image.channels),
        ("Type", image.kind),
        ("Swizzle R", u64::from(image.swizzle[0])),
        ("Swizzle G", u64::from(image.swizzle[1])),
        ("Swizzle B", u64::from(image.swizzle[2])),
        ("Swizzle A", u64::from(image.swizzle[3])),
        ("Width", u64::from(sh.width)),
        ("Height", u64::from(sh.height)),
        ("Unk mipmapped", u64::from(sh.mipmapped)),
        ("Buffer", image.address),
        ("Level", u64::from(image.level)),
        ("sRGB", u64::from(image.srgb)),
    ];
    if sh.tiling == Tiling::Linear {
        fields.push(("Stride", u64::from(sh.linear_stride - 4)));
        if sh.layers > 1 || sh.linear_layer_stride != 0 {
            fields.push(("Extended", 1));
            fields.push(("Depth (linear)", u64::from(sh.layers)));
            fields.push(("Layer stride (linear)", sh.linear_layer_stride - 0x80));
        }
    } else {
        let levels = Miptree::new(*sh).map_or(1, |t| t.levels.len() as u64);
        fields.push(("Levels", levels));
        fields.push(("Layers", u64::from(sh.layers)));
        fields.push(("Page-aligned layers", u64::from(sh.page_aligned_layers)));
        if let Ok(tree) = Miptree::new(*sh)
            && let Some(lv) = tree.levels.get(image.level as usize)
        {
            fields.push(("Level offset (sw)", lv.offset));
            fields.push(("Tile width (sw)", u64::from(lv.tile.0)));
            fields.push(("Tile height (sw)", u64::from(lv.tile.1)));
            fields.push(("Layer stride (sw)", tree.layer_stride));
        }
    }
    by_name("PBE").pack(&fields)
}
