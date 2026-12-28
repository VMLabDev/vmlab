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
    /// The memory channel of each component, 4 for one that is dropped
    /// ([`store_swizzle`] of the PBE's `Swizzle R` to `A`).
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

/// The bytes of a linear row by the `Stride` field of a PBE.
/// A linear stride is a whole number of 16 bytes
/// (Mesa's `ail` asserts it, and its driver documentation says it). Mesa
/// writes the field as the stride less 4 (`pack_pbe`, `hk_buffer_view.c`),
/// so it is 12 past a multiple of 16. Apple's driver writes the stride less
/// 16, as Mesa and Apple both write a texture descriptor's: measured for a
/// render target in card #2867 (stop G14) and for the images of kernels in
/// card #2917 (stop G37), mark TR. Read as less 4, that is 12 bytes short:
/// no multiple of 16, and below the row where the rows are packed.
pub(super) fn linear_stride(field: u32) -> Result<u32, String> {
    match field % 16 {
        12 => Ok(field + 4),
        0 => Ok(field + 16),
        _ => Err(format!(
            "a linear stride field of {field}, neither 4 nor 16 below a whole number of 16 bytes"
        )),
    }
}

/// Decode a PBE descriptor of a written image that is not compressed.
pub fn decode_pbe(bytes: &[u8]) -> Result<WrittenImage, String> {
    match decode_written(bytes)? {
        (image, None) => Ok(image),
        (_, Some(_)) => Err("a written image: compressed".into()),
    }
}

/// The first 16 bytes of a null written image, less its address: of the
/// dimension 4, twiddled, R8 unorm, 1 by 1, and mode 2.
const NULL_IMAGE: u128 = 4 | 1 << 4 | 2 << 60;

/// The address of a null written image (G2030, card #3484), mark TR, when
/// `descriptor` is of one: the driver of 27.3.1 binds it where a kernel that
/// can write an image has none, beside the null texture
/// ([`texture::is_null`]). Mesa binds the same one with mode 0 and a
/// dimension of 0 (`agx_set_null_pbe`), at a page of its own that nothing
/// reads. So the texel at 0, 0 goes to the page the guest names, and any
/// other is outside.
fn null_image(descriptor: &[u8]) -> Option<u64> {
    let words = u128::from_le_bytes(*descriptor.first_chunk::<16>()?);
    let address = (words >> 64) as u64 & ((1 << 36) - 1);
    (words == NULL_IMAGE | u128::from(address) << 64).then_some(address << 4)
}

/// Decode a PBE descriptor of a written image, and of a compressed one the
/// metadata it names (GZ28b): the image's texels are in the layout of one
/// that is not compressed, which a tile marked uncompressed holds.
pub fn decode_written(bytes: &[u8]) -> Result<(WrittenImage, Option<Compressed>), String> {
    if let Some(address) = null_image(bytes) {
        return Ok((
            WrittenImage {
                dimension: Dimension::D2,
                channels: 0,
                kind: 0,
                swizzle: store_swizzle([0; 4]),
                srgb: false,
                level: 0,
                address,
                shape: Shape {
                    tiling: Tiling::Twiddled,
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
            },
            None,
        ));
    }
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
    let tiling = super::miptree::tiling_of(s.get("Layout"))
        .ok_or_else(|| name(format!("layout {}", s.get("Layout"))))?;
    let channels = s.get("Channels");
    let element = texture::element(channels)
        .filter(|_| !texture::is_planar(channels))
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
    // `pack_pbe` of Mesa's Vulkan driver names a compressed image's
    // metadata at the view's first layer in the extended word.
    let meta = match (s.flag("Compressed"), s.flag("Extended")) {
        (false, _) => None,
        (true, true) if tiling == Tiling::Gpu => Some(s.get("Acceleration buffer")),
        (true, true) => return Err(name("compressed and not GPU-tiled".into())),
        (true, false) => return Err(name("compressed with no extended word".into())),
    };
    let level = s.get("Level") as u32;
    let mut shape = Shape {
        tiling,
        element,
        width: s.get("Width") as u32,
        height: s.get("Height") as u32,
        layers: 1,
        mipmapped: s.flag("Unk mipmapped"),
        mipmapped_z: dimension == Dimension::D3,
        min_levels: 0,
        stride_levels: 0,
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
        let field = s.get("Stride") as u32;
        shape.linear_stride = linear_stride(field).map_err(name)?;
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
    if s.get("Layout") == super::miptree::INTERCHANGE {
        // G240: the layout of the render target of the same surface.
        shape = super::miptree::interchange(shape);
    }
    let meta = meta.filter(|_| shape.tiling == Tiling::Gpu);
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
        swizzle: store_swizzle(
            ["Swizzle R", "Swizzle G", "Swizzle B", "Swizzle A"].map(|f| s.get(f) as u8),
        ),
        srgb: s.flag("sRGB"),
        level,
        address: s.get("Buffer"),
        shape,
    };
    let mut image = image;
    let own = Miptree::new(image.shape).map(|t| t.levels.len() as u32);
    if let Ok(own) = own
        && levels > own
    {
        // GZ28b: Mesa's Vulkan driver names the image's levels, which can
        // be more than the view's sides give: a 3D image viewed as a 2D
        // array counts its depth (the copy kernels of `hk_cmd_meta.c`),
        // and a view of one level of a block-compressed image in a format
        // of its blocks has the level's sides (`pack_pbe`). Its layers
        // are as far apart as the image's levels make them, so a view of
        // more than one layer, or past the levels of its sides, is laid
        // out with every level named; a view of one layer at a level its
        // sides give needs no level after its own.
        if !image.shape.mipmapped {
            return Err(name(format!(
                "{levels} levels named of an image that is not mipmapped"
            )));
        }
        if image.shape.layers > 1 || image.level >= own {
            image.shape.min_levels = levels;
        }
    }
    let tree = image.miptree()?;
    if s.get("Layout") == super::miptree::INTERCHANGE {
        let surface = super::interchange::Surface {
            address: image.address,
            bytes: tree.size,
            sides: (image.shape.width, image.shape.height),
            rows: image.shape.tiling == Tiling::Linear,
        };
        super::interchange::surface(surface, "a written image");
    } else {
        super::interchange::writer(image.address, s.get("Layout"), "a written image");
    }
    let compressed = match meta {
        Some(meta) => {
            let c = Compressed { image, meta };
            c.tree()?;
            Some(c)
        }
        None => None,
    };
    Ok((image, compressed))
}

/// The levels after 0 that a written image names, each as a view of its own
/// (G2059, card #3484), mark TR: a kernel whose block write names a level
/// binds one descriptor, at level 0 of a mipmapped image, whose `Levels`
/// field counts them. An image at another level, or of one level, has none.
/// G2067 (card #3484): a 3D image at level 0 names the depth of the whole image,
/// so its later levels have their minified depths.
pub fn later_levels(bytes: &[u8], image: &WrittenImage) -> Result<Vec<WrittenImage>, String> {
    if !image.shape.mipmapped || image.level != 0 {
        return Ok(Vec::new());
    }
    let named = by_name("PBE").unpack(bytes)?.get("Levels") as u32;
    let own = image.miptree()?.levels.len() as u32;
    Ok((1..named.min(own))
        .map(|level| WrittenImage { level, ..*image })
        .collect())
}

/// A compressed image a kernel writes or loads, and its metadata (GZ28b):
/// the model writes no compressed tile (GD6), so before the kernel runs
/// the view's level is decompressed in guest memory, every tile of it
/// marked uncompressed, and the kernel reaches the image as one that is
/// not compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Compressed {
    /// The image, its shape not compressed.
    pub image: WrittenImage,
    /// A VA of the context: the metadata of the view's first layer.
    pub meta: u64,
}

impl Compressed {
    /// The layout of the image with its metadata.
    pub fn tree(&self) -> Result<Miptree, String> {
        let tree = Miptree::new(Shape {
            compressed: true,
            ..self.image.shape
        })
        .map_err(|e| format!("a compressed image: {e}"))?;
        if self.image.level as usize >= tree.levels.len() {
            return Err(format!(
                "a compressed image: level {} of an image of {}",
                self.image.level,
                tree.levels.len()
            ));
        }
        Ok(tree)
    }

    /// Decompress the view's level, every layer of the view, in `guest`
    /// (the image's span, [`Miptree::size`] bytes of [`Compressed::tree`]
    /// or of its [`Miptree::through_level`] at the view's level) and `meta`
    /// (the metadata, its `size` bytes): a tile marked uncompressed, or
    /// zero as fresh metadata is, holds its texels plainly; a tile whose
    /// every subtile is solid holds one colour, eight copies of it at its
    /// start (`libagx_fast_clear`), which are written to every texel of the
    /// tile. G449: a packed tile's subtiles are put to their places
    /// (`miptree::unpack_tile`). GZ28j (F10): any other word is memory the
    /// image never wrote, undefined texels, kept as they
    /// are, and so is a solid tile whose copies differ (GZ33j, C7 of
    /// GZ33c), which neither the clear nor the model writes.
    /// Every tile of the level is then marked uncompressed.
    pub fn decompress(
        &self,
        tree: &Miptree,
        guest: &mut [u8],
        meta: &mut [u8],
    ) -> Result<Decompressed, String> {
        let none = Decompressed::default();
        let Some(m) = tree.metadata.as_ref() else {
            return Ok(none);
        };
        let level = self.image.level;
        // A level too small to have metadata is never compressed, and
        // GZ28y: nor is one whose smaller side is under a tile.
        let Some(&(_, tw, th)) = m
            .levels
            .get(level as usize)
            .filter(|_| (level as usize) < m.compressed)
        else {
            return Ok(none);
        };
        let bytes = self.image.shape.element.bytes;
        let plain = super::miptree::uncompressed_tile_word(bytes)
            .ok_or_else(|| format!("a compressed image of {bytes}-byte texels"))?;
        let solid = super::target::solid_tile_word(bytes)
            .ok_or_else(|| format!("a compressed image of {bytes}-byte texels"))?;
        let element = self.image.shape.pixel_bytes() as usize;
        let samples = self.image.shape.samples;
        // The metadata is in samples: a 4-sample pixel is 2 by 2 of them
        // and a 2-sample pixel 1 by 2 (`Miptree::new`).
        let (sx, sy) = match samples {
            4 => (2, 2),
            2 => (1, 2),
            _ => (1, 1),
        };
        let (pw, ph) = (16 / sx, 16 / sy);
        let lv = &tree.levels[level as usize];
        let meta_len = meta.len();
        let word_at = |z: u32, tx: u32, ty: u32| -> Result<usize, String> {
            let at = tree
                .metadata_offset(level as usize, z, tx, ty)
                .ok_or("a compressed image: a level with no metadata")?
                as usize;
            if at + 8 > meta_len {
                return Err("a compressed image: the metadata is short".into());
            }
            Ok(at)
        };
        let mut out = none;
        for z in 0..lv.layers {
            for ty in 0..th {
                for tx in 0..tw {
                    let at = word_at(z, tx, ty)?;
                    let word = u64::from_le_bytes(meta[at..at + 8].try_into().unwrap());
                    if word == 0 || word == plain {
                        continue;
                    }
                    let (x0, y0) = (tx * pw, ty * ph);
                    let from = tree.offset(level, z, x0, y0) as usize;
                    if word != solid {
                        // G449: a packed tile, its subtiles to their places.
                        let own = super::miptree::tile_in(from, guest.len(), bytes);
                        let packed = guest
                            .get_mut(own)
                            .filter(|_| samples == 1)
                            .is_some_and(|t| super::miptree::unpack_tile(t, word, bytes));
                        out.solid += usize::from(packed);
                        out.undefined += usize::from(!packed);
                        continue;
                    }
                    let copies = guest
                        .get(from..from + 8 * element)
                        .ok_or("a compressed image: a solid tile past the image")?;
                    let colour = copies[..bytes as usize].to_vec();
                    if copies.chunks_exact(bytes as usize).any(|c| c != colour) {
                        // GZ28y: the copies, for whoever asks the log.
                        log::debug!(
                            "apple/agx: a solid tile whose copies differ: level {level}, layer {z}, tile ({tx}, {ty}) at byte {from:#x} of the image, metadata {word:#018x} at byte {at:#x}, copies {:02x?}, the level {}x{} pixels, {}x{} tiles",
                            copies,
                            lv.width,
                            lv.height,
                            tw,
                            th
                        );
                        // GZ33j (C7 of GZ33c): memory the image never wrote,
                        // as F10's other words are.
                        out.undefined += 1;
                        continue;
                    }
                    for y in y0..(y0 + ph).min(lv.height) {
                        for x in x0..(x0 + pw).min(lv.width) {
                            let at = tree.offset(level, z, x, y) as usize;
                            for s in guest[at..at + element].chunks_exact_mut(bytes as usize) {
                                s.copy_from_slice(&colour);
                            }
                        }
                    }
                    out.solid += 1;
                }
            }
        }
        for z in 0..lv.layers {
            for ty in 0..th {
                for tx in 0..tw {
                    let at = word_at(z, tx, ty)?;
                    meta[at..at + 8].copy_from_slice(&plain.to_le_bytes());
                }
            }
        }
        Ok(out)
    }
}

/// What [`Compressed::decompress`] found in the view's level, and what
/// `Target::load_meta` found in a render target's (GZ28l).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decompressed {
    /// Solid tiles, filled with their colour, and packed ones (G449),
    /// whose subtiles were put to their places.
    pub solid: usize,
    /// Tiles whose metadata is of none of these forms (F10): undefined
    /// texels, kept as they are.
    pub undefined: usize,
}

impl WrittenImage {
    /// The image a kernel loads through the texture descriptor `t` (an
    /// `smpi` marked `rw`), as a storage image of the host: its first
    /// level, and a cube as the 2D array of its faces, as Mesa reads it.
    /// A compressed texture is refused by name: [`WrittenImage::loaded`]
    /// takes one with the metadata to decompress it by.
    pub fn from_texture(t: &Texture) -> Result<WrittenImage, String> {
        if t.acceleration.is_some() {
            return Err(
                "a loaded image: compressed, which only a load that decompresses it first reads"
                    .into(),
            );
        }
        if t.sparse {
            // The storage image of a kernel is the image's own memory; a
            // sparse one reaches it through its page table (GZ27, GD20).
            return Err("a loaded image in sparse mode, which a kernel does not yet".into());
        }
        if texture::is_planar(t.channels) {
            return Err("a loaded image of two planes (G52)".into());
        }
        let dimension = match t.dimension {
            Dimension::D1 | Dimension::D2 => Dimension::D2,
            Dimension::D3 => Dimension::D3,
            _ => Dimension::D2Array,
        };
        // U4 of GZ31t: a view of a later level of a mipmapped 3D image is
        // taken as a view of a level of any other image. Unlike a PBE
        // descriptor, a texture descriptor names the image's base width,
        // height and depth with the view's first level
        // (`hk_image_view.c`'s `pack_texture`: `depth` is the layout's
        // depth for a 3D view), so the miptree of its shape has the level
        // and its minified slices.
        // GZ28m (T4): a texture descriptor names no count of levels, and a
        // view of a level past those its sides give is of an image that
        // has more: the copy kernels of `hk_cmd_meta.c` load the 2D array
        // view of a 3D image, whose levels count its depth, a level and a
        // layer at a time. Its level follows the levels of its sides, so
        // the view is laid out with the levels up to its own. GZ28o: the
        // hardware strides the layers by the levels of the sides alone
        // (`ail_make_miptree`), so the layers of a view of more than one
        // are as far apart as those levels make them, and its level lies
        // past that stride.
        let mut shape = t.shape;
        if dimension != Dimension::D3
            && shape.mipmapped
            && let Ok(own) = Miptree::new(shape).map(|tree| tree.levels.len() as u32)
            && t.first_level >= own
        {
            shape.min_levels = shape.min_levels.max(t.first_level + 1);
            if shape.layers > 1 {
                shape.stride_levels = own;
            }
        }
        // A component the texture reads as one or zero (4 or 5) has no
        // memory channel: a store of it is dropped (4), as `swizzle` reads
        // it (GZ28n). Channel 0 in its place made it a store to red, where
        // it could take red from the component that holds it (GZ30d).
        let swizzle = t.swizzle.map(|c| if c < 4 { c } else { 4 });
        let image = WrittenImage {
            dimension,
            channels: t.channels,
            kind: t.kind,
            swizzle,
            srgb: t.srgb,
            level: t.first_level,
            address: t.address,
            shape,
        };
        image.miptree()?;
        Ok(image)
    }

    /// GZ32r (B2 of GZ32n): the image a shader loads through the texture
    /// descriptor `t` (an `smpi` marked `rw`), as [`from_texture`] gives
    /// it, and of a compressed texture the metadata it names. The image is
    /// in the layout of one that is not compressed, which a tile marked
    /// uncompressed holds: the caller decompresses the view's level in
    /// guest memory ([`Compressed::decompress`]) before the shader runs,
    /// as a kernel's load of one is (GZ28b). A multisampled texture is
    /// decompressed so too: its tiles are counted in samples.
    ///
    /// [`from_texture`]: WrittenImage::from_texture
    pub fn loaded(t: &Texture) -> Result<(WrittenImage, Option<Compressed>), String> {
        let plain = Texture {
            acceleration: None,
            shape: Shape {
                compressed: false,
                ..t.shape
            },
            ..*t
        };
        let image = WrittenImage::from_texture(&plain)?;
        let compressed = match t.acceleration {
            Some(meta) => {
                let c = Compressed { image, meta };
                c.tree()?;
                Some(c)
            }
            None => None,
        };
        Ok((image, compressed))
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

    /// M1, M2 of `hv/docs/plans/phase-asahi/gz31-report/GZ31o.md`:
    /// `other` is another view of
    /// texels of this view, in another format or layout: the same level,
    /// and spans of guest memory that meet, with a descriptor that differs
    /// in any field. A job holds one host storage image for each view
    /// (`vulkan_kernels.rs`), so a write through one is seen through the
    /// other only by way of guest memory: a write-back, then a fresh read.
    /// The views of two levels hold distinct texels and do not alias. A
    /// view whose layout cannot be read has no size to bound it (GZ31r), so
    /// it spans all the memory from its first byte: it aliases each view of
    /// its level that meets it there or starts later, and the wait and the
    /// fresh read cost time, where a missed alias would lose a write.
    pub fn aliases(&self, other: &WrittenImage) -> bool {
        if self == other || self.level != other.level {
            return false;
        }
        let span = |w: &WrittenImage| {
            let end = match w.miptree() {
                Ok(t) => w
                    .address
                    .saturating_add(t.through_level(w.level).size.max(1)),
                Err(_) => u64::MAX,
            };
            (w.address, end)
        };
        let (a, b) = (span(self), span(other));
        a.0 < b.1 && b.0 < a.1
    }

    /// GZ33e (C1 of GZ33d): `other` names the same texels as this view,
    /// perhaps in another format: the same address, level, dimension and
    /// layout. The layout holds the bytes of a texel, so the two formats
    /// have one texel size, and one host image of a mutable format serves
    /// both, each through a view of its own format (`vulkan_kernels.rs`).
    pub fn same_texels(&self, other: &WrittenImage) -> bool {
        self.address == other.address
            && self.level == other.level
            && self.dimension == other.dimension
            && self.shape == other.shape
    }

    /// GZ31r: the elements of a texel buffer this written image is, read
    /// from `texture`, the texture descriptor beside its PBE. Mesa's Vulkan
    /// driver keeps a storage image's two descriptors together, the texture
    /// first (`hk_storage_image_descriptor`), and a texel buffer's texture
    /// names its count of elements, which its PBE does not
    /// ([`texture::buffer_elements`]; `hk_buffer_view.c`). The PBE of a
    /// texel buffer is the linear 2D image of
    /// [`texture::TEXTURE_BUFFER_WIDTH`] elements a row, whose last row runs
    /// past the buffer into memory that need not map (GZ31p, M3); a shader
    /// writes no element at or past the count (`agx_nir_lower_texture.c`).
    /// `None` when the texture is not a texel buffer's, or not this image's:
    /// another address, format or size. A real image of that width has a
    /// texture whose count is zero (`hk_image_view.c`), so it is read whole.
    pub fn buffer_elements(&self, texture: &[u8]) -> Option<u64> {
        let t = texture::decode_texture(texture).ok()?;
        let same = self.dimension == Dimension::D2
            && self.level == 0
            && self.shape.layers == 1
            && !self.shape.mipmapped
            && t.address == self.address
            && t.channels == self.channels
            && t.shape.tiling == self.shape.tiling
            && t.shape.element == self.shape.element
            && (t.shape.width, t.shape.height) == (self.shape.width, self.shape.height);
        if !same {
            return None;
        }
        texture::buffer_elements(texture, &t)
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
        let mut host = tree.to_host(guest);
        let (at, len) = self.view_range(tree);
        host.truncate(at + len);
        host.drain(..at);
        host
    }

    /// Write the host copy `view` back into `guest`, the image's span, in
    /// its layout: the other levels and the padding keep their bytes.
    pub fn write_back(&self, tree: &Miptree, guest: &mut [u8], view: &[u8]) {
        let (at, len) = self.view_range(tree);
        if (at, len) == (0, tree.host_size() as usize) {
            tree.to_guest(&view[..len], guest);
            return;
        }
        let mut host = tree.to_host(guest);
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
        if host.decoded.is_some() || self.shape.element.is_block() {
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

/// The memory channel each component of a store goes to, from the PBE's
/// swizzle (GZ28n). A PBE's `Swizzle R` to `A` name the component each
/// memory channel takes, the inverse of a texture's: Mesa sets the field of
/// memory channel `i` to the component the format's channel `i` holds
/// (`agx_batch_upload_pbe` of the GL driver, `hk_image_view.c`), and leaves
/// the field of a channel that holds none (the X of RGBX, the channels past
/// an R8's) at 0, the component R. A component goes to the first memory
/// channel that takes it, and one that none takes is dropped (4).
pub fn store_swizzle(pbe: [u8; 4]) -> [u8; 4] {
    [0u8, 1, 2, 3].map(|c| pbe.iter().position(|&p| p == c).map_or(4, |m| m as u8))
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
        5 if matches!(channels, 0x26 | 0x32) && !srgb => ChannelKind::Extended,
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
    // G282 (card #2997): the wide extended range format (`xr.rs`), ten bits
    // in the high ones of each 16, alpha last.
    let extended = || {
        Encoding::Channels(std::array::from_fn(|m| {
            Some(Channel {
                kind: match m {
                    3 => ChannelKind::ExtendedAlpha,
                    _ => ck,
                },
                bits: 10,
                shift: 16 * m as u32 + 6,
            })
        }))
    };
    let (bytes, encoding) = match (channels, kind) {
        (0x32, 5) => (8, extended()),
        // G2552 (card #3640): the 32-bit one, its two bits past the colour set.
        (0x26, 5) => (
            4,
            Encoding::Channels(std::array::from_fn(|m| {
                let (kind, bits) = if m == 3 {
                    (ChannelKind::Ones, 2)
                } else {
                    (ck, 10)
                };
                let shift = 10 * m as u32;
                Some(Channel { kind, bits, shift })
            })),
        ),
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
        // GZ28r: the bit order of `sampling::host_format`'s, from Mesa's
        // meta copy formats.
        (0x0e, 0) => (2, ch(&[5, 5, 5, 1])),
        (0x0d, 0) => (2, ch(&[1, 5, 5, 5])),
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
        toward_zero: false,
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
    // GZ28n: the component each memory channel takes.
    let pbe = [0u8, 1, 2, 3].map(|m| {
        image
            .swizzle
            .iter()
            .position(|&c| c == m)
            .map_or(0, |c| c as u8)
    });
    let mut fields: Vec<(&str, u64)> = vec![
        ("Dimension", dim),
        ("Samples", u64::from(sh.samples == 4)),
        ("Layout", tiling),
        ("Channels", image.channels),
        ("Type", image.kind),
        ("Swizzle R", u64::from(pbe[0])),
        ("Swizzle G", u64::from(pbe[1])),
        ("Swizzle B", u64::from(pbe[2])),
        ("Swizzle A", u64::from(pbe[3])),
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

/// A PBE descriptor of a compressed image as Mesa's Vulkan driver writes
/// it (`pack_pbe`), for the tests: [`encode_pbe`]'s, `Compressed` and
/// `Extended` set and the extended word the metadata's address in place of
/// the sideband.
pub fn encode_compressed_pbe(c: &Compressed) -> Vec<u8> {
    let mut out = encode_pbe(&c.image);
    super::cmdbuf::set_bits(&mut out, 59, 1, 1);
    super::cmdbuf::set_bits(&mut out, 127, 1, 1);
    out[16..24].copy_from_slice(&(c.meta >> 4).to_le_bytes());
    out
}
