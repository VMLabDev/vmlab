//! The layouts of an image in guest memory and their conversion to and from
//! the host's packed form (phase asahi GS1, card GZ10 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GF16 and GD4).
//!
//! GF16: an image is strided linear, GPU-tiled (tiles of one page in raster
//! order, Morton order inside, a power-of-two tail of the miptree in square
//! tiles) or twiddled (every level padded to powers of two, square tiles of
//! its smaller side), each with mipmaps, layers, cubes and 3D. Lossless
//! compression of a non-linear image adds a metadata buffer of 8 bytes for
//! each 16 by 16 tile of each level that is large enough.
//!
//! The host form is the one a Vulkan buffer-to-image copy reads: for each
//! level from 0 on, for each layer (each face of each cube, each slice of
//! the level of a 3D image), the rows of the level's elements packed tight.
//! An element is a pixel, or a block of a block-compressed format.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `layout/layout.c`
//! (`ail_initialize_linear`, `ail_get_max_tile_size`,
//! `ail_initialize_gpu_tiled`, `ail_initialize_twiddled`,
//! `ail_initialize_compression`, `ail_make_miptree`: every level of a
//! mipmapped image is allocated), `layout/layout.h` (the level and layer
//! offsets, the compressed levels, the modes of an uncompressed tile),
//! `layout/tiling.cc` (the one address function of the two non-linear
//! layouts) and `libagx/compression.cl` (`index_metadata`, and that a tile
//! marked uncompressed holds its texels in the image's non-linear layout).
//! Read for facts under D3, nothing copied.
//!
//! GZ16e: a multisampled image is laid out as an image of pixels whose
//! element is all the pixel's samples side by side, sample 0 first
//! (`layout.c`, `ail_get_block_size_B`, and `libagx/texture.cl`,
//! `libagx_image_texel_address`: the pixel's index shifted by the log2 of
//! the samples, plus the sample). Mesa lays out no linear or
//! block-compressed image of samples. A compressed one (a render target, or
//! the texture of an input attachment, GZ26b2d) keeps its texels so and has
//! its metadata laid out in samples.
//!
//! Everything here is a value computed from a descriptor's numbers, with
//! bounds (GR8): an image past [`MAX_IMAGE_BYTES`] in guest RAM or on the
//! host is refused by name, before anything is allocated.

use super::kept;

/// The GPU's page.
pub const PAGE: u64 = 0x4000;
/// The alignment of a level and of a linear layer (`AIL_CACHELINE`).
pub const CACHELINE: u64 = 0x80;
/// The largest side of an image (`queue/render.rs`, the 14 bits of the
/// descriptor's width and height).
pub const MAX_SIDE: u32 = 16384;
/// The most layers of one image: the descriptor's 14 bits of depth, times
/// the six faces of a cube.
pub const MAX_LAYERS: u32 = 16384 * 6;
/// The most levels a descriptor names (the 4 bits of a PBE's `Levels`).
pub const MAX_LEVELS: u32 = 16;
/// The most bytes one image spans in guest RAM, and the most its host form
/// takes (GR8).
pub const MAX_IMAGE_BYTES: u64 = 256 << 20;

/// The layout of an image (the `Layout` enumeration of the genxml).
/// `Interchange` has no layout of its own here: it is the GPU-tiled one
/// ([`tiling_of`]), or rows where that one does not fit ([`interchange`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tiling {
    Linear,
    Twiddled,
    Gpu,
}

/// The `Layout` value `Interchange` of the genxml.
pub const INTERCHANGE: u64 = 3;
/// The side in pixels of a tile of a surface of that layout.
const INTERCHANGE_TILE: u32 = super::texture::PLANE_TILE;

/// The tiling of a descriptor's `Layout` (a texture's or a PBE's): 0
/// linear, 1 twiddled, 2 GPU-tiled, and 3, `Interchange`, the GPU-tiled
/// layout as a layout of the model's own (card #2892, GPU YC6, stop G22,
/// the operator's Q3 = O1, mark TR). No public source gives the memory
/// layout of `Interchange` or its compression, so the model lays it out
/// as it lays out layout 2, its metadata marked uncompressed as for a
/// compressed GPU-tiled image (GZ28b). That holds while only the GPU model
/// and the display model (`iomfb::scanout`) read those bytes; what the
/// model can see of another reader is counted by `interchange`. Every
/// other value has no tiling.
pub fn tiling_of(layout: u64) -> Option<Tiling> {
    match layout {
        0 => Some(Tiling::Linear),
        1 => Some(Tiling::Twiddled),
        2 | INTERCHANGE => Some(Tiling::Gpu),
        _ => None,
    }
}

/// The bytes that a unit of [`plane_row`] stands for.
const PLANE_ROW_UNIT: u32 = 32;

/// The bytes from row to row of one plane of a surface of two planes of the
/// same size in the interchange layout (G2057, card #3484), mark TR, of `width`
/// pixels of `bytes` bytes, whose descriptor has `field` where another image
/// has its layers: units of 32 bytes, less 1. A surface of 27.3.1 of 4096
/// pixels has 127 for its plane of 1 byte and 255 for that of 2 bytes, in the
/// descriptor of the whole surface and in those of views of 3840 pixels of
/// each plane. `None` when such a row does not hold the pixels.
pub fn plane_row(width: u32, bytes: u32, field: u64) -> Option<u32> {
    let row = u32::try_from(field)
        .ok()?
        .checked_add(1)?
        .checked_mul(PLANE_ROW_UNIT)?;
    (row >= width.checked_mul(bytes)?).then_some(row)
}

/// Whether `channels` are those of a view of one such plane. R8G8 is any
/// other image's too: it is taken for a plane where [`plane_row`] gives a row.
pub fn is_plane_view(channels: u64) -> bool {
    matches!(channels, super::texture::PLANE_R8 | super::texture::R8G8)
}

/// The layout of an image of layout 3 (`Interchange`) that `shape` lays out
/// GPU-tiled (card #2989, stop G240, mark TR). The surface's texels end
/// after its tiles of 16 by 16 pixels, and its metadata or its next plane
/// can follow there. The page tiles of the GPU-tiled layout are larger, so
/// at a side that is no multiple of theirs, such as a height of 720, the
/// last ones end past the texels. There the model keeps the image as rows as
/// wide as its tiles of 16 by 16, as it keeps a surface of two planes
/// (`Target::planes`), which lie inside the texels at every size, and has no
/// metadata. Each reader and each writer of the layout takes it from here.
///
/// The count of layers does not decide (card #2998, note N1 of the review of
/// #2989): a 2D render target of an array names no count that is read, a
/// texture of the same surface names all its layers, and a view of one layer
/// names one. So each layer is rows where one layer alone would be, and the
/// layers are as far apart as in the GPU-tiled layout. An image of more than
/// one level or sample, and a 3D image of more than one slice, is left as it
/// is: no public source gives where its parts end.
pub fn interchange(shape: Shape) -> Shape {
    let volume = shape.mipmapped_z && shape.layers > 1;
    let kept = shape.mipmapped || volume || shape.samples != 1 || shape.element.is_block();
    if shape.tiling != Tiling::Gpu || kept {
        return shape;
    }
    let plain = Shape {
        compressed: false,
        ..shape
    };
    let one = Shape {
        layers: 1,
        page_aligned_layers: false,
        ..plain
    };
    let row = shape.width.next_multiple_of(INTERCHANGE_TILE) * shape.element.bytes;
    let texels = u64::from(row) * u64::from(shape.height.next_multiple_of(INTERCHANGE_TILE));
    let layer_stride = match (Miptree::new(one), Miptree::new(plain)) {
        (Ok(layer), Ok(all)) if layer.size > texels => all.layer_stride,
        _ => return shape,
    };
    Shape {
        tiling: Tiling::Linear,
        linear_stride: row,
        linear_layer_stride: if shape.layers > 1 { layer_stride } else { 0 },
        page_aligned_layers: false,
        ..plain
    }
}

/// The element of a format: a pixel, or a block of a block-compressed
/// format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Element {
    /// Bytes of one element.
    pub bytes: u32,
    /// The pixels of a block, across and down: 1 by 1 for a pixel format.
    pub width: u32,
    pub height: u32,
}

impl Element {
    pub const fn pixel(bytes: u32) -> Self {
        Element {
            bytes,
            width: 1,
            height: 1,
        }
    }

    pub const fn block(bytes: u32, width: u32, height: u32) -> Self {
        Element {
            bytes,
            width,
            height,
        }
    }

    /// A block-compressed format (`util_format_is_compressed`).
    pub fn is_block(&self) -> bool {
        self.width > 1 || self.height > 1
    }
}

/// What an image's layout is made from: the numbers of a texture descriptor
/// (`texture.rs`) or of a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shape {
    pub tiling: Tiling,
    pub element: Element,
    /// Level 0 in pixels.
    pub width: u32,
    pub height: u32,
    /// Layers: the slices of a 3D image, the faces of its cubes (six to a
    /// cube), else the layers of an array; 1 for one image.
    pub layers: u32,
    /// A mipmapped image: every level down to 1 by 1 is allocated
    /// (`ail_make_miptree`), whichever levels a view names.
    pub mipmapped: bool,
    /// A 3D image: its depth minifies with the levels and counts toward
    /// their number.
    pub mipmapped_z: bool,
    /// The fewest levels a mipmapped image is laid out with: the levels a
    /// PBE names (`Levels`) when they are more than its sides give, as a
    /// 3D image's 2D-array view names its depth's levels (GZ28b). 0 for
    /// the levels of the sides alone.
    pub min_levels: u32,
    /// GZ28o: the levels whose chain is the layer stride, when fewer than
    /// the levels laid out. The hardware strides the layers of a texture
    /// by the levels its sides give ("Hardware strides are based on the
    /// maximum number of levels", `ail_make_miptree`), as a texture
    /// descriptor names no count of levels, so the levels of a view past
    /// those lie past the stride, in the next layer's span. 0 for every
    /// level laid out.
    pub stride_levels: u32,
    /// A linear image's row stride in bytes.
    pub linear_stride: u32,
    /// A linear array's layer stride in bytes; 0 for the default, the rows
    /// rounded up to a cache line.
    pub linear_layer_stride: u64,
    /// Layers at page boundaries (the descriptor's `Page-aligned layers`).
    pub page_aligned_layers: bool,
    /// Lossless compression (the descriptor's `Compressed`).
    pub compressed: bool,
    /// The samples of a pixel: 1, 2 or 4 (GZ16e). The element is one
    /// sample's; a pixel's samples are side by side.
    pub samples: u32,
}

impl Shape {
    /// The bytes of one pixel's element: every sample of it.
    pub fn pixel_bytes(&self) -> u32 {
        self.element.bytes * self.samples
    }
}

/// One level of a miptree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    /// From the start of a layer.
    pub offset: u64,
    /// The level in pixels.
    pub width: u32,
    pub height: u32,
    /// The level in elements.
    pub width_el: u32,
    pub height_el: u32,
    /// The layers of the level: a 3D image's slices minify.
    pub layers: u32,
    /// The tile of a non-linear level, in elements.
    pub tile: (u32, u32),
    /// The row of tiles of a non-linear level is this many elements wide.
    pub stride_el: u32,
}

/// The metadata of a compressed image (`ail_initialize_compression`), from
/// the descriptor's acceleration buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    /// Each level that has metadata, in order from level 0: its offset in
    /// the buffer, and its width and height in 16 by 16 tiles.
    pub levels: Vec<(u64, u32, u32)>,
    pub layer_stride: u64,
    /// The bytes of the buffer, all layers.
    pub size: u64,
    /// GZ28y: the levels from level 0 that are compressed
    /// (`ail_is_level_logically_compressed`): whose smaller side, in
    /// samples, is 16 or more. A level after them has metadata (its larger
    /// side is, `ail_is_level_allocated_compressed`) that the GPU does not
    /// read: its texels are plain, whatever the metadata holds, which is
    /// what the memory held before.
    pub compressed: usize,
}

/// The layout of an image in guest memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Miptree {
    pub shape: Shape,
    pub levels: Vec<Level>,
    pub layer_stride: u64,
    /// The bytes of the image in guest RAM from its address.
    pub size: u64,
    pub metadata: Option<Metadata>,
}

/// The rows of a band of a linear image ([`Miptree::bands`]).
const LINEAR_BAND: u32 = 16;

/// Rows of one layer of a level: where the bytes of their elements are in
/// guest memory, from the image's address, and in the level's host form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Band {
    pub layer: u32,
    pub rows: std::ops::Range<u32>,
    pub guest: std::ops::Range<usize>,
    pub host: std::ops::Range<usize>,
}

/// The rows of a level in bands ([`Miptree::bands`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bands {
    level: u32,
    /// The bytes of a row in the host form.
    pub row: usize,
    /// The offset of each element of a row ([`Miptree::columns`]).
    columns: Vec<usize>,
    pub list: Vec<Band>,
}

/// `u_minify`.
fn minify(x: u32, level: u32) -> u32 {
    (x >> level).max(1)
}

fn align(x: u64, to: u64) -> u64 {
    x.div_ceil(to) * to
}

/// The tile of one page for an element of `bytes` (`ail_get_max_tile_size`).
pub fn page_tile(bytes: u32) -> Option<(u32, u32)> {
    Some(match bytes {
        1 => (128, 128),
        2 => (128, 64),
        4 => (64, 64),
        8 => (64, 32),
        16 => (32, 32),
        32 => (32, 16),
        64 => (16, 16),
        _ => return None,
    })
}

/// The bits of `v` spread to the even bit positions.
fn spread(v: u32) -> u64 {
    let mut out = 0u64;
    for bit in 0..16 {
        out |= u64::from((v >> bit) & 1) << (2 * bit);
    }
    out
}

/// Put the elements of `row`, `N` bytes each, at the offsets `columns` of
/// `guest`.
fn scatter<const N: usize>(row: &[u8], columns: &[usize], guest: &mut [u8]) {
    for (element, at) in row.as_chunks::<N>().0.iter().zip(columns) {
        guest[*at..*at + N].copy_from_slice(element);
    }
}

/// The inverse of [`scatter`].
fn gather<const N: usize>(guest: &[u8], columns: &[usize], row: &mut [u8]) {
    for (element, at) in row.as_chunks_mut::<N>().0.iter_mut().zip(columns) {
        element.copy_from_slice(&guest[*at..*at + N]);
    }
}

/// Put a row of elements of `element` bytes into `guest`, each at its
/// offset of `columns`, or as one run where there is none.
pub(super) fn scatter_row(element: u32, row: &[u8], columns: &[usize], guest: &mut [u8]) {
    match element {
        _ if columns.is_empty() => guest[..row.len()].copy_from_slice(row),
        1 => scatter::<1>(row, columns, guest),
        2 => scatter::<2>(row, columns, guest),
        4 => scatter::<4>(row, columns, guest),
        8 => scatter::<8>(row, columns, guest),
        16 => scatter::<16>(row, columns, guest),
        32 => scatter::<32>(row, columns, guest),
        64 => scatter::<64>(row, columns, guest),
        n => unreachable!("an element of {n} bytes has no tile"),
    }
}

/// The inverse of [`scatter_row`].
pub(super) fn gather_row(element: u32, guest: &[u8], columns: &[usize], row: &mut [u8]) {
    match element {
        _ if columns.is_empty() => row.copy_from_slice(&guest[..row.len()]),
        1 => gather::<1>(guest, columns, row),
        2 => gather::<2>(guest, columns, row),
        4 => gather::<4>(guest, columns, row),
        8 => gather::<8>(guest, columns, row),
        16 => gather::<16>(guest, columns, row),
        32 => gather::<32>(guest, columns, row),
        64 => gather::<64>(guest, columns, row),
        n => unreachable!("an element of {n} bytes has no tile"),
    }
}

/// The bytes of a host form that a thread makes at least (card #3729): one
/// makes them in about 0.4 ms, and an image of fewer starts no thread.
const THREAD_BYTES: usize = 512 << 10;

/// The modes of an uncompressed 8 by 4 subtile, by the bytes of a pixel,
/// replicated to the 8 bytes of a 16 by 16 tile (`ail_tile_mode_uncompressed`).
pub fn uncompressed_tile_word(bytes: u32) -> Option<u64> {
    let mode: u64 = match bytes {
        1 => 0x1f,
        2 => 0x3f,
        4 => 0x7f,
        8 | 16 => 0xff,
        _ => return None,
    };
    Some(mode * 0x0101_0101_0101_0101)
}

/// The mode of a solid 8 by 4 subtile, by the bytes of a pixel, replicated
/// to the 8 bytes of a 16 by 16 tile (`ail_tile_mode_solid`): the tile
/// that `libagx_fast_clear` writes, Mesa's clear of a compressed image.
pub fn solid_tile_word(bytes: u32) -> Option<u64> {
    let mode: u64 = match bytes {
        1 => 0x60,
        2 => 0x01,
        4 => 0x03,
        8 | 16 => 0x07,
        _ => return None,
    };
    Some(mode * 0x0101_0101_0101_0101)
}

/// The word of a tile of 8-byte pixels whose 8 subtiles are one colour of 40
/// bits ([`unpack_tile`], G2610).
pub(super) const PACKED_SOLID: u64 = 0x0404_0404_0404_0404;

/// Put the subtiles of a packed 16 by 16 tile to their places, where the
/// tile's metadata `word` is one of a packed tile; `tile` is its memory
/// and `bytes` those of a pixel. Whether it was one.
///
/// G449 (card #3028), mark TR: macOS writes small compressed textures
/// itself, tile by tile. Each byte of the word is the mode of one subtile
/// of 8 by 4 pixels, in the order of their memory. A subtile of mode 0 has
/// no data (in the trace those lie below the image's last row), and the
/// subtiles that have data follow one another from the tile's start. So
/// in a word that mixes mode 0 with the uncompressed mode, the texels of a
/// subtile lie before their place in the image's layout. A subtile with no
/// data reads as zero, which is a choice of ours: no trace shows one
/// inside an image. A word of zeros is a fresh buffer's, not a packed
/// tile's.
///
/// G1250 (card #3216), mark TR: a pixel of 16 bytes has the mode of one of 8
/// bytes, and its subtile is twice as large. The texels that macOS showed
/// as zero are those that this rule moves.
///
/// G2610 (card #3638), mark TR: a mode is the bytes of the subtile's data less
/// 1, so [`PACKED_SOLID`] is one colour of 40 bits, four channels of ten. The
/// clear of 27.3.1 marks each subtile so and stores 8 copies of the colour one
/// behind another at the start of the tile. A pixel of BGRA10_XR has each ten
/// bits at the top of 16. Every channel of the colour that was seen is 384, the
/// zero of the format. So its place in the 40 bits is not seen: the first
/// channel is taken from the low bits, as in the packed formats of 32 bits. As
/// with the other solid tile (GZ33j), copies that differ are memory that the
/// image never wrote.
///
/// `tile` can end before the tile does, as the span of an image ends at its
/// last texel ([`Miptree::through_level`], `Target::reach`). A subtile's data
/// lies at its place or before it, so the bytes that are missing hold no texel
/// of the image.
pub(super) fn unpack_tile(tile: &mut [u8], word: u64, bytes: u32) -> bool {
    let Some(plain) = uncompressed_tile_word(bytes) else {
        return false;
    };
    if bytes == 8 && word == PACKED_SOLID {
        let Some(colour) = tile.first_chunk::<5>().copied() else {
            return false;
        };
        if tile.as_chunks::<5>().0.iter().take(8).any(|c| *c != colour) {
            return false;
        }
        let bits = colour
            .iter()
            .rev()
            .fold(0u64, |v, b| v << 8 | u64::from(*b));
        let pixel = [0, 10, 20, 30].map(|at| ((bits >> at & 0x3ff) as u16) << 6);
        for texel in tile.as_chunks_mut::<8>().0 {
            for (to, channel) in texel.as_chunks_mut::<2>().0.iter_mut().zip(pixel) {
                *to = channel.to_le_bytes();
            }
        }
        return true;
    }
    let (modes, plain) = (word.to_le_bytes(), plain as u8);
    if modes.iter().any(|m| *m != 0 && *m != plain) || modes.iter().all(|m| *m == modes[0]) {
        return false;
    }
    let mut packed = tile.to_vec();
    packed.resize(tile_bytes(bytes), 0);
    let size = packed.len() / 8;
    let mut data = packed.chunks_exact(size);
    for (subtile, mode) in tile.chunks_mut(size).zip(modes) {
        match mode {
            0 => subtile.fill(0),
            _ => subtile.copy_from_slice(&data.next().expect("8 subtiles")[..subtile.len()]),
        }
    }
    true
}

/// The bytes of the 16 by 16 tile at `first` that a span of `len` bytes
/// holds.
pub(super) fn tile_in(first: usize, len: usize, bytes: u32) -> std::ops::Range<usize> {
    first..(first + tile_bytes(bytes)).min(len)
}

/// The bytes of a 16 by 16 tile of one-sample pixels of `bytes`.
pub(super) fn tile_bytes(bytes: u32) -> usize {
    16 * 16 * bytes as usize
}

impl Miptree {
    /// The layout of `shape`, or the reason it is refused.
    pub fn new(shape: Shape) -> Result<Miptree, String> {
        let e = shape.element;
        match shape.samples {
            1 => {}
            2 | 4 => {
                if shape.tiling == Tiling::Linear || e.is_block() {
                    return Err(format!(
                        "an image of {} samples that is linear or of a block format",
                        shape.samples
                    ));
                }
            }
            n => return Err(format!("an image of {n} samples")),
        }
        if shape.width == 0 || shape.height == 0 || shape.layers == 0 {
            return Err(format!(
                "an image of {} by {} with {} layers",
                shape.width, shape.height, shape.layers
            ));
        }
        if shape.width > MAX_SIDE || shape.height > MAX_SIDE || shape.layers > MAX_LAYERS {
            return Err(format!(
                "an image of {} by {} with {} layers, past {MAX_SIDE} a side or {MAX_LAYERS} layers",
                shape.width, shape.height, shape.layers
            ));
        }
        if shape.min_levels > MAX_LEVELS {
            return Err(format!(
                "an image of {} levels, past the {MAX_LEVELS} a descriptor names",
                shape.min_levels
            ));
        }
        let count = if shape.mipmapped {
            let mut major = shape.width.max(shape.height);
            if shape.mipmapped_z {
                major = major.max(shape.layers);
            }
            (major.ilog2() + 1).max(shape.min_levels)
        } else {
            1
        };
        let mut tree = match shape.tiling {
            Tiling::Linear => Self::linear(shape, count)?,
            Tiling::Gpu => Self::nonlinear(shape, Self::gpu_levels(shape, count)?),
            Tiling::Twiddled => Self::nonlinear(shape, Self::twiddled_levels(shape, count)?),
        };
        if shape.compressed {
            if shape.tiling == Tiling::Linear || e.is_block() {
                return Err("a compressed image that is linear or of a block format".into());
            }
            if uncompressed_tile_word(e.bytes).is_none() {
                return Err(format!("a compressed image of {}-byte pixels", e.bytes));
            }
            // GZ26b2d: the metadata of a multisampled image covers it in
            // samples, a 4-sample pixel 2 by 2 of them and a 2-sample pixel
            // 1 by 2 (`ail_effective_width_sa`, `ail_effective_height_sa`),
            // as `target.rs` lays out a render target's; its texels keep
            // the layout of their samples side by side.
            let (sx, sy) = match shape.samples {
                4 => (2, 2),
                2 => (1, 2),
                _ => (1, 1),
            };
            let in_samples = Shape {
                width: shape.width * sx,
                height: shape.height * sy,
                samples: 1,
                ..shape
            };
            if in_samples.width < 16 || in_samples.height < 16 {
                return Err(format!(
                    "a compressed image of {} by {}: small images are never compressed",
                    in_samples.width, in_samples.height
                ));
            }
            tree.metadata = Some(Self::metadata(in_samples, count));
        }
        let host = tree.host_size();
        let meta = tree.metadata.as_ref().map_or(0, |m| m.size);
        if tree.size > MAX_IMAGE_BYTES || host > MAX_IMAGE_BYTES || meta > MAX_IMAGE_BYTES {
            return Err(format!(
                "an image of {} bytes in guest RAM and {host} on the host, past the {MAX_IMAGE_BYTES} of one image (GR8)",
                tree.size
            ));
        }
        Ok(tree)
    }

    fn level_dims(shape: Shape, l: u32) -> (u32, u32, u32, u32, u32) {
        let e = shape.element;
        let w = minify(shape.width, l);
        let h = minify(shape.height, l);
        let layers = if shape.mipmapped_z {
            minify(shape.layers, l)
        } else {
            shape.layers
        };
        (w, h, w.div_ceil(e.width), h.div_ceil(e.height), layers)
    }

    fn linear(shape: Shape, count: u32) -> Result<Miptree, String> {
        let e = shape.element;
        if count != 1 || e.is_block() {
            return Err("a linear image with mipmaps or of a block format".into());
        }
        if shape.mipmapped_z && shape.layers > 1 {
            return Err("a linear 3D image".into());
        }
        let row = u64::from(shape.width) * u64::from(e.bytes);
        let stride = u64::from(shape.linear_stride);
        if stride < row || !stride.is_multiple_of(16) {
            return Err(format!(
                "a linear stride of {stride} bytes for rows of {row}"
            ));
        }
        let min_layer = align(stride * u64::from(shape.height), CACHELINE);
        let layer_stride = match shape.linear_layer_stride {
            0 => min_layer,
            s if s >= stride * u64::from(shape.height) && s.is_multiple_of(CACHELINE) => s,
            s => {
                return Err(format!(
                    "a linear layer stride of {s} bytes for {} rows of {stride}",
                    shape.height
                ));
            }
        };
        let (w, h, w_el, h_el, layers) = Self::level_dims(shape, 0);
        Ok(Miptree {
            shape,
            levels: vec![Level {
                offset: 0,
                width: w,
                height: h,
                width_el: w_el,
                height_el: h_el,
                layers,
                tile: (1, 1),
                stride_el: w_el,
            }],
            layer_stride,
            // The last layer needs only its rows, not its padding.
            size: layer_stride * u64::from(shape.layers - 1)
                + stride * u64::from(shape.height - 1)
                + row,
            metadata: None,
        })
    }

    /// The levels of a GPU-tiled image (`ail_initialize_gpu_tiled`):
    /// offsets, tiles and strides, and the end of the last level.
    fn gpu_levels(shape: Shape, count: u32) -> Result<(Vec<Level>, u64), String> {
        let e = shape.element;
        let pb = shape.pixel_bytes();
        let tile =
            page_tile(pb).ok_or_else(|| format!("a GPU-tiled image of {pb}-byte elements"))?;
        let block = e.is_block();
        let (_, _, w_el, h_el, _) = Self::level_dims(shape, 0);
        let stx = w_el.div_ceil(tile.0);
        let sty = h_el.div_ceil(tile.1);
        let sarea = u64::from(stx) * u64::from(sty);
        // The first level of the power-of-two tail: the first whose side,
        // in elements, is less than a page's tile.
        let mut pot_level = 0;
        let (mut pw, mut ph) = (e.width * w_el, e.height * h_el);
        while pw.div_ceil(e.width) >= tile.0 && ph.div_ceil(e.height) >= tile.1 {
            pw = minify(pw, 1);
            ph = minify(ph, 1);
            pot_level += 1;
        }
        let mut levels = Vec::with_capacity(count as usize);
        let mut offset = 0u64;
        for l in 0..pot_level.min(count) {
            let mut tiles = sarea >> (2 * l);
            let low = (1u32 << l) - 1;
            let pad_left = stx & low != 0;
            let pad_bottom = sty & low != 0;
            if pad_left {
                tiles += u64::from(sty >> l);
            }
            if pad_bottom {
                tiles += u64::from(stx >> l);
            }
            if pad_left && pad_bottom {
                tiles += 1;
            }
            let (w, h, lw, lh, layers) = Self::level_dims(shape, l);
            let mut stride_el = lw;
            if block && pad_left {
                stride_el += 1;
            }
            levels.push(Level {
                offset,
                width: w,
                height: h,
                width_el: lw,
                height_el: lh,
                layers,
                tile,
                stride_el,
            });
            let bytes = tiles * u64::from(tile.0 * tile.1) * u64::from(pb);
            offset = align(offset + bytes, CACHELINE);
        }
        let (mut potw, mut poth) = if block {
            (
                minify(w_el.next_power_of_two(), pot_level),
                minify(h_el.next_power_of_two(), pot_level),
            )
        } else {
            (
                minify(w_el, pot_level).next_power_of_two(),
                minify(h_el, pot_level).next_power_of_two(),
            )
        };
        for l in pot_level..count {
            let size_el = u64::from(potw) * u64::from(poth);
            let (w, h, lw, lh, layers) = Self::level_dims(shape, l);
            let side = if block {
                potw.min(poth).next_power_of_two()
            } else {
                minify(w_el.min(h_el), l).next_power_of_two()
            };
            levels.push(Level {
                offset,
                width: w,
                height: h,
                width_el: lw,
                height_el: lh,
                layers,
                tile: (side, side),
                stride_el: lw,
            });
            offset = align(offset + size_el * u64::from(pb), CACHELINE);
            potw = minify(potw, 1);
            poth = minify(poth, 1);
        }
        Ok((levels, offset))
    }

    /// The levels of a twiddled image (`ail_initialize_twiddled`).
    fn twiddled_levels(shape: Shape, count: u32) -> Result<(Vec<Level>, u64), String> {
        let e = shape.element;
        let pb = shape.pixel_bytes();
        if !pb.is_power_of_two() || pb > 16 {
            return Err(format!("a twiddled image of {pb}-byte elements"));
        }
        let (_, _, w_el, h_el, _) = Self::level_dims(shape, 0);
        let mut levels = Vec::with_capacity(count as usize);
        let mut offset = 0u64;
        for l in 0..count {
            let alloc_w = minify(w_el.next_power_of_two(), l);
            let alloc_h = minify(h_el.next_power_of_two(), l);
            let (logical_w, logical_h) = if e.is_block() {
                (alloc_w, alloc_h)
            } else {
                (
                    minify(w_el, l).next_power_of_two(),
                    minify(h_el, l).next_power_of_two(),
                )
            };
            let (w, h, lw, lh, layers) = Self::level_dims(shape, l);
            let side = logical_w.min(logical_h);
            levels.push(Level {
                offset,
                width: w,
                height: h,
                width_el: lw,
                height_el: lh,
                layers,
                tile: (side, side),
                stride_el: logical_w,
            });
            let bytes = u64::from(alloc_w) * u64::from(alloc_h) * u64::from(pb);
            offset = align(offset + bytes, CACHELINE);
        }
        Ok((levels, offset))
    }

    fn nonlinear(shape: Shape, (levels, end): (Vec<Level>, u64)) -> Miptree {
        let page_aligned = match shape.tiling {
            // `ail_initialize_twiddled` aligns every layer.
            Tiling::Twiddled => true,
            _ => shape.page_aligned_layers,
        };
        // GZ28o: the chain of the levels that stride the layers ends where
        // the next level starts.
        let chain = match levels.get(shape.stride_levels as usize) {
            Some(next) if shape.stride_levels > 0 => next.offset,
            _ => end,
        };
        let layer_stride = if page_aligned {
            align(chain, PAGE)
        } else {
            chain
        };
        // The last layer takes every level laid out, past the stride when
        // the levels are more than those that stride the layers.
        let size = (layer_stride * u64::from(shape.layers - 1) + end)
            .max(layer_stride * u64::from(shape.layers));
        Miptree {
            shape,
            levels,
            layer_stride,
            size,
            metadata: None,
        }
    }

    /// The metadata buffer of a compressed image.
    fn metadata(shape: Shape, count: u32) -> Metadata {
        let mut w = u64::from(shape.width.next_multiple_of(16));
        let mut h = u64::from(shape.height.next_multiple_of(16));
        let major = w.max(h);
        let mut levels = Vec::new();
        let mut at = 0u64;
        for l in 0..count {
            // `ail_is_level_allocated_compressed`.
            if (major >> l).max(1) < 16 {
                break;
            }
            let wt = w.next_power_of_two().div_ceil(16);
            let ht = h.next_power_of_two().div_ceil(16);
            let tw = u64::from(minify(shape.width, l)).div_ceil(16) as u32;
            let th = u64::from(minify(shape.height, l)).div_ceil(16) as u32;
            levels.push((at, tw, th));
            at += align(wt * ht * 8, CACHELINE);
            w = w.div_ceil(2);
            h = h.div_ceil(2);
        }
        let smaller = shape.width.min(shape.height);
        let compressed = (0..levels.len() as u32)
            .take_while(|&l| minify(smaller, l) >= 16)
            .count();
        Metadata {
            levels,
            layer_stride: at,
            size: at * u64::from(shape.layers),
            compressed,
        }
    }

    /// The offset in guest memory of element (`x`, `y`) of layer `layer` of
    /// level `level`, from the image's address: of a multisampled image, its
    /// sample 0. The caller keeps the coordinates inside the level.
    pub fn offset(&self, level: u32, layer: u32, x: u32, y: u32) -> u64 {
        let lv = &self.levels[level as usize];
        let bytes = u64::from(self.shape.pixel_bytes());
        let base = u64::from(layer) * self.layer_stride + lv.offset;
        match self.shape.tiling {
            Tiling::Linear => {
                base + u64::from(y) * u64::from(self.shape.linear_stride) + u64::from(x) * bytes
            }
            Tiling::Gpu | Tiling::Twiddled => {
                let (tw, th) = lv.tile;
                let across = u64::from(lv.stride_el.div_ceil(tw));
                let index = u64::from(y / th) * across + u64::from(x / tw);
                let inside = spread(x % tw) | spread(y % th) << 1;
                base + (index * u64::from(tw * th) + inside) * bytes
            }
        }
    }

    /// The offset in guest memory of sample `sample` of pixel (`x`, `y`)
    /// of layer `layer` of level `level` (GZ16e): the samples of a pixel
    /// follow one another. The caller keeps the sample below the image's.
    pub fn sample_offset(&self, level: u32, layer: u32, x: u32, y: u32, sample: u32) -> u64 {
        self.offset(level, layer, x, y) + u64::from(sample) * u64::from(self.shape.element.bytes)
    }

    /// GZ28j (F9): the layout of a view whose last level is `level`: the
    /// levels after it dropped and [`Miptree::size`] ending at the last
    /// byte an element of the levels kept takes, not at the end of the
    /// last layer's padding. A view of one level of a block-compressed
    /// image in a format of its blocks starts at the level's address and
    /// names the image's `Page-aligned layers`, so its padded span is a
    /// whole page from that address, which can run past the image's last
    /// mapped page. The caller keeps `level` inside the tree.
    ///
    /// GZ28l: the metadata keeps the levels kept, so a reader of it reaches
    /// no level past the span; its buffer's size stays. A level with
    /// metadata keeps its last tile's first 8 elements too, where a solid
    /// tile holds the copies of its colour (`libagx_fast_clear`): in a
    /// tile the level does not fill they lie past its last element, in the
    /// tile's padding, which is the image's memory.
    pub fn through_level(&self, level: u32) -> Miptree {
        let mut tree = self.clone();
        tree.levels.truncate(level as usize + 1);
        if let Some(m) = &mut tree.metadata {
            m.levels.truncate(level as usize + 1);
            m.compressed = m.compressed.min(m.levels.len());
        }
        let bytes = u64::from(self.shape.pixel_bytes());
        let elements = tree.levels.iter().enumerate().map(|(l, lv)| {
            // An element's offset grows with each coordinate, so the last
            // element of the level's last layer is its last byte.
            self.offset(l as u32, lv.layers - 1, lv.width_el - 1, lv.height_el - 1) + bytes
        });
        // The metadata's tiles are 16 by 16 samples (`Miptree::new`).
        let (sx, sy) = match self.shape.samples {
            4 => (2, 2),
            2 => (1, 2),
            _ => (1, 1),
        };
        let copies = tree.metadata.iter().flat_map(|m| {
            m.levels.iter().enumerate().map(|(l, &(_, tw, th))| {
                let lv = &tree.levels[l];
                let (x, y) = ((tw - 1) * (16 / sx), (th - 1) * (16 / sy));
                self.offset(l as u32, lv.layers - 1, x, y) + 8 * bytes
            })
        });
        let end = elements.chain(copies).max().unwrap_or(0);
        tree.size = end.min(self.size);
        tree
    }

    /// The offset of level `level`'s first layer in the host form.
    pub fn host_offset(&self, level: u32) -> u64 {
        self.levels[..level as usize]
            .iter()
            .map(|l| self.host_level_size(l))
            .sum()
    }

    fn host_level_size(&self, l: &Level) -> u64 {
        u64::from(l.width_el)
            * u64::from(l.height_el)
            * u64::from(l.layers)
            * u64::from(self.shape.pixel_bytes())
    }

    /// The bytes of the host form, every level and layer.
    pub fn host_size(&self) -> u64 {
        self.levels.iter().map(|l| self.host_level_size(l)).sum()
    }

    /// Walk the rows of every level and layer: the offset of the row in the
    /// host form and its bytes there, the offset in guest memory that its
    /// elements count from, and the offset of each from there, none where
    /// the row is one run of bytes. A tile's Morton order takes the bits of
    /// x and of y from different places, so the offset of an element
    /// ([`Miptree::offset`]) is a part of its row and a part of its column,
    /// and the columns' parts are worked out once a level (card #2998).
    fn each_row(&self, mut f: impl FnMut(std::ops::Range<usize>, usize, &[usize])) {
        let bytes = self.shape.pixel_bytes() as usize;
        let mut host = 0usize;
        for (l, lv) in self.levels.iter().enumerate() {
            let row = lv.width_el as usize * bytes;
            let columns = self.columns(lv);
            for z in 0..lv.layers {
                for y in 0..lv.height_el {
                    // Column 0 of the row: its part is 0.
                    let start = self.offset(l as u32, z, 0, y) as usize;
                    f(host..host + row, start, &columns);
                    host += row;
                }
            }
        }
    }

    /// The rows of level `level` in bands, each of them the rows whose
    /// elements lie in one run of guest memory that no other band's elements
    /// lie in: a row of tiles, or [`LINEAR_BAND`] rows of a linear image
    /// (card #3001).
    pub fn bands(&self, level: u32) -> Bands {
        let lv = &self.levels[level as usize];
        let bytes = self.shape.pixel_bytes() as usize;
        let row = lv.width_el as usize * bytes;
        let (tw, th) = lv.tile;
        let area = tw as usize * th as usize;
        let columns = self.columns(lv);
        let (high, run) = match self.shape.tiling {
            Tiling::Linear => (LINEAR_BAND, 0),
            Tiling::Gpu | Tiling::Twiddled => {
                (th, lv.stride_el.div_ceil(tw) as usize * area * bytes)
            }
        };
        let mut list = Vec::new();
        let mut host = 0;
        for layer in 0..lv.layers {
            for y in (0..lv.height_el).step_by(high as usize) {
                let rows = y..(y + high).min(lv.height_el);
                let start = self.offset(level, layer, 0, y) as usize;
                let end = match self.shape.tiling {
                    Tiling::Linear => self.offset(level, layer, 0, rows.end - 1) as usize + row,
                    Tiling::Gpu | Tiling::Twiddled => start + run,
                };
                let len = rows.len() * row;
                list.push(Band {
                    layer,
                    rows,
                    guest: start..end.min(self.size as usize),
                    host: host..host + len,
                });
                host += len;
            }
        }
        Bands {
            level,
            row,
            columns,
            list,
        }
    }

    /// The host form of `band` from `guest`, the image's span: `host` is the
    /// band's own bytes of the level's host form.
    pub fn band_to_host(&self, bands: &Bands, band: &Band, guest: &[u8], host: &mut [u8]) {
        let element = self.shape.pixel_bytes();
        for (y, row) in band.rows.clone().zip(host.chunks_exact_mut(bands.row)) {
            let start = self.offset(bands.level, band.layer, 0, y) as usize;
            gather_row(element, &guest[start..], &bands.columns, row);
        }
    }

    /// Put `row`, the host form of row `y` of `band`, into `guest`, the
    /// image's span; the padding stays as it was.
    pub fn row_to_guest(&self, bands: &Bands, band: &Band, y: u32, row: &[u8], guest: &mut [u8]) {
        let start = self.offset(bands.level, band.layer, 0, y) as usize;
        let element = self.shape.pixel_bytes();
        scatter_row(element, row, &bands.columns, &mut guest[start..]);
    }

    /// The offset of each element of a row of `lv` from the row's start,
    /// none where the row is one run of bytes.
    fn columns(&self, lv: &Level) -> Vec<usize> {
        let bytes = self.shape.pixel_bytes() as usize;
        let (tw, th) = lv.tile;
        let area = tw as usize * th as usize;
        match self.shape.tiling {
            Tiling::Linear => Vec::new(),
            Tiling::Gpu | Tiling::Twiddled => (0..lv.width_el)
                .map(|x| ((x / tw) as usize * area + spread(x % tw) as usize) * bytes)
                .collect(),
        }
    }

    /// The host form of the image in `guest`, the bytes of its span from its
    /// address ([`Miptree::size`] of them).
    pub fn to_host(&self, guest: &[u8]) -> Vec<u8> {
        let threads = self.host_size() as usize / THREAD_BYTES;
        self.to_host_on(guest, threads.min(kept::threads()))
    }

    /// [`Miptree::to_host`] on `threads` threads, each with rows of its own;
    /// guest memory is only read.
    pub(super) fn to_host_on(&self, guest: &[u8], threads: usize) -> Vec<u8> {
        let mut out = vec![0u8; self.host_size() as usize];
        let element = self.shape.pixel_bytes();
        if threads < 2 {
            self.each_row(|h, g, columns| gather_row(element, &guest[g..], columns, &mut out[h]));
            return out;
        }
        // Where each thread starts: at the first row at its share of the bytes.
        let share = out.len().div_ceil(threads).max(1);
        let mut starts = vec![0];
        self.each_row(|h, _, _| {
            if h.start >= starts.len() * share {
                starts.push(h.start);
            }
        });
        let mut rest = &mut out[..];
        let mut parts = Vec::new();
        for (n, from) in starts.iter().enumerate() {
            let to = starts.get(n + 1).copied().unwrap_or(from + rest.len());
            let (part, behind) = rest.split_at_mut(to - from);
            parts.push((*from..to, part));
            rest = behind;
        }
        kept::on_threads(parts, |(at, part)| {
            self.each_row(|h, g, columns| {
                if at.start <= h.start && h.start < at.end {
                    let row = &mut part[h.start - at.start..h.end - at.start];
                    gather_row(element, &guest[g..], columns, row);
                }
            });
        });
        out
    }

    /// Put the host form `host` into `guest`, the image's span: the bytes
    /// of each element move, the padding stays as it was. The inverse of
    /// [`Miptree::to_host`].
    pub fn to_guest(&self, host: &[u8], guest: &mut [u8]) {
        let element = self.shape.pixel_bytes();
        self.each_row(|h, g, columns| scatter_row(element, &host[h], columns, &mut guest[g..]));
    }

    /// The offset in the metadata buffer of the 16 by 16 tile (`x`, `y`) of
    /// layer `layer` of the `n`th level with metadata (`index_metadata`):
    /// the coordinates interleaved as far as the smaller side goes, the
    /// rest of the larger one above, layers linear.
    pub fn metadata_offset(&self, n: usize, layer: u32, x: u32, y: u32) -> Option<u64> {
        let m = self.metadata.as_ref()?;
        let &(at, w, h) = m.levels.get(n)?;
        let major = if w > h { x } else { y };
        let bits = w.min(h).next_power_of_two().trailing_zeros();
        let mask = (1u32 << bits) - 1;
        let index = (spread(x & mask) | spread(y & mask) << 1) + (u64::from(major & !mask) << bits);
        Some(u64::from(layer) * m.layer_stride + at + index * 8)
    }

    /// GZ28a (#1945): the texels of a compressed image in `guest` (its span
    /// from its address) as a reader of it sees them, by its metadata buffer
    /// `meta`. A tile marked uncompressed holds its texels in the image's
    /// layout, and so does a tile of zero metadata, that of a fresh buffer.
    /// A tile marked solid in every subtile, as `libagx_fast_clear` writes
    /// it, is the colour at its first texel in every texel; the clear
    /// writes that colour into the first 8 texels of the tile, one for each
    /// 8 by 4 subtile. Neither the clear nor the model writes a solid tile
    /// whose copies differ, so such a tile is memory the image never wrote
    /// (GZ33j, C7 of GZ33c: a buffer the guest's allocator gave again,
    /// whose old metadata calls a tile solid over texels written since),
    /// read as a plain one and counted, as F10's words are. A solid tile of a
    /// multisampled image (GZ31m) is the colour in every sample of each
    /// of its pixels, its tile 16 by 16 samples and its copies every
    /// sample of the first 8 pixels.
    ///
    /// G449: a tile whose subtiles are uncompressed or have no data is
    /// packed, as macOS writes it ([`unpack_tile`]).
    ///
    /// GZ28j (F10): any other word is memory the image never wrote, as no
    /// writer of compressed tiles that is known writes it. Vulkan leaves such texels
    /// undefined, so the tile is read as a plain one. Gives the tiles read
    /// so, for the caller to log once for the image.
    pub fn resolve_compression(&self, guest: &mut [u8], meta: &[u8]) -> Result<usize, String> {
        let Some(m) = &self.metadata else {
            return Ok(0);
        };
        if (meta.len() as u64) < m.size {
            return Err(format!(
                "a metadata buffer of {} bytes, which needs {}",
                meta.len(),
                m.size
            ));
        }
        let bytes = self.shape.element.bytes;
        let plain = uncompressed_tile_word(bytes)
            .ok_or_else(|| format!("a compressed image of {bytes}-byte pixels"))?;
        let solid = solid_tile_word(bytes)
            .ok_or_else(|| format!("a compressed image of {bytes}-byte pixels"))?;
        let n = bytes as usize;
        // GZ31m (L6): the tiles of a multisampled image are 16 by 16
        // samples, so 8 by 8 pixels of 4 samples and 16 by 8 of 2, and
        // `libagx_fast_clear` writes the colour into every sample of the
        // tile's first 8 pixels.
        let samples = self.shape.samples as usize;
        let (pw, ph) = match self.shape.samples {
            4 => (8, 8),
            2 => (16, 8),
            _ => (16, 16),
        };
        let copies = 8 * samples;
        let mut undefined = 0;
        // GZ28y: a level that is not compressed has plain texels.
        for (level, &(_, tw, th)) in m.levels.iter().enumerate().take(m.compressed) {
            let lv = &self.levels[level];
            for z in 0..self.shape.layers {
                for ty in 0..th {
                    for tx in 0..tw {
                        let at = self.metadata_offset(level, z, tx, ty).unwrap() as usize;
                        let word = u64::from_le_bytes(meta[at..at + 8].try_into().unwrap());
                        if word == plain || word == 0 {
                            continue;
                        }
                        let (x0, y0) = (tx * pw, ty * ph);
                        let first = self.offset(level as u32, z, x0, y0) as usize;
                        if word != solid {
                            let own = tile_in(first, guest.len(), bytes);
                            let packed = guest
                                .get_mut(own)
                                .filter(|_| samples == 1)
                                .is_some_and(|t| unpack_tile(t, word, bytes));
                            undefined += usize::from(!packed);
                            continue;
                        }
                        let tile = format!("tile ({tx}, {ty}) of level {level}, layer {z}");
                        let colour = guest[first..first + n].to_vec();
                        if (1..copies)
                            .any(|k| guest[first + k * n..first + (k + 1) * n] != colour[..])
                        {
                            log::debug!(
                                "apple/agx: a solid {tile} whose {copies} colours differ: memory the image never wrote, read as plain (GZ33j)"
                            );
                            undefined += 1;
                            continue;
                        }
                        for y in y0..(y0 + ph).min(lv.height_el) {
                            for x in x0..(x0 + pw).min(lv.width_el) {
                                let o = self.offset(level as u32, z, x, y) as usize;
                                for s in guest[o..o + n * samples].chunks_exact_mut(n) {
                                    s.copy_from_slice(&colour);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(undefined)
    }

    /// Mark every tile of the metadata buffer `meta` uncompressed: the form
    /// the model writes a compressed image in (GD6), its texels in the
    /// image's non-linear layout as a tile marked so holds them.
    pub fn mark_uncompressed(&self, meta: &mut [u8]) {
        let Some(m) = &self.metadata else { return };
        let word = uncompressed_tile_word(self.shape.element.bytes)
            .expect("checked by Miptree::new")
            .to_le_bytes();
        for (n, &(_, w, h)) in m.levels.iter().enumerate() {
            for z in 0..self.shape.layers {
                for y in 0..h {
                    for x in 0..w {
                        let at = self.metadata_offset(n, z, x, y).unwrap() as usize;
                        meta[at..at + 8].copy_from_slice(&word);
                    }
                }
            }
        }
    }
}
