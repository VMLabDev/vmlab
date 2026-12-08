//! The render targets of a fragment job and their layouts in guest memory
//! (phase asahi GS1, card GZ5 of `hv/docs/plans/phase-asahi/GS1-GPU.md`):
//! the end-of-tile program's USC words, the PBE descriptor of each render
//! target it stores, and the two layouts of GF16 that a stored attachment
//! is written back in (GD6): strided linear, and GPU-tiled, tiles of one
//! page in raster order with Morton order inside.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `genxml/cmdbuf.xml` (the USC
//! control words, their tags and sizes, the `Texture` word, the `PBE`
//! descriptor, the `Layout` and `Channels` values), `gallium/drivers/
//! asahi/agx_state.c` (`agx_build_bg_eot`: a stored render target is a
//! `Texture` word with `start` the target's index and `count` 1, naming a
//! PBE; `agx_batch_upload_pbe`: a linear stride is written less 4, the
//! swizzle names the memory channel of each component), `agx_pipe.c` (the
//! flag bits Mesa ORs into `eot.usc`), `lib/agx_device.h` (`agx_usc_addr`:
//! a USC address is relative to the USC heap, `usc_exec_base`),
//! `layout/layout.c` (`ail_get_max_tile_size`, `ail_initialize_gpu_tiled`:
//! the tile of a level that is smaller than one page tile) and
//! `layout/tiling.cc` (the Morton order inside a tile, tiles in raster
//! order). GW1, the Asahi fork at `asahi-7.3.4-2`: `fw/fragment.rs` and
//! `queue/render.rs` (where `eot_usc` and the framebuffer's size are in the
//! job's parameters). Read for facts under D3, nothing copied.
//!
//! Everything here is a value computed from guest bytes, with bounds
//! (GR8): an encoding that Mesa's GL driver does not emit is refused by
//! name (GD8): the job is refused, its queue takes a channel error (GZ4),
//! and nothing is written.

/// The longest USC word list the model reads: Mesa's end-of-tile program
/// has at most three words and one for each of eight render targets.
pub const MAX_USC: usize = 0x200;
/// The render targets of a job, which the `Texture` words index.
pub const MAX_TARGETS: u32 = 8;
/// The size of a PBE descriptor.
pub const PBE_SIZE: u64 = 24;
/// The largest framebuffer of the driver (`queue/render.rs`).
pub const MAX_SIZE: u32 = 16384;
/// The most bytes of guest RAM one render target spans, and the most its
/// packed rows on the host take (GR8): a 16384 by 4096 image of 4 bytes, or
/// 8192 by 8192. A guest's PBE names its stride and size; past this the
/// target is refused, so a guest cannot make the model allocate gigabytes.
pub const MAX_TARGET_BYTES: usize = 256 << 20;
/// The most bytes the render targets of one job take together, guest spans
/// and packed rows summed (GR8).
pub const MAX_JOB_BYTES: usize = 512 << 20;
/// The GPU's page: one tile of the GPU-tiled layout.
pub const PAGE: usize = 0x4000;

/// The USC control words (`USC Control`) and the size of each.
pub mod usc {
    pub const SHADER: u8 = 0x0d;
    pub const UNIFORM: u8 = 0x1d;
    pub const PRESHADER: u8 = 0x38;
    pub const UNIFORM_HIGH: u8 = 0x3d;
    pub const SHARED: u8 = 0x4d;
    pub const FRAGMENT_PROPERTIES: u8 = 0x58;
    pub const REGISTERS: u8 = 0x8d;
    pub const NO_PRESHADER: u8 = 0x88;
    pub const SAMPLER: u8 = 0x9d;
    pub const TEXTURE: u8 = 0xdd;

    /// The size of the word with `tag`, or `None` for a tag Mesa does not
    /// emit.
    pub fn size(tag: u8) -> Option<usize> {
        Some(match tag {
            NO_PRESHADER => 2,
            SHARED | REGISTERS | FRAGMENT_PROPERTIES => 4,
            SHADER => 6,
            UNIFORM | UNIFORM_HIGH | SAMPLER | TEXTURE | PRESHADER => 8,
            _ => return None,
        })
    }
}

/// The address of the USC word list that `eot_usc` names: Mesa allocates
/// the list 64-aligned and ORs flags into the low bits (`| 4`), so they
/// are not part of the address.
pub fn usc_words(usc_base: u64, eot_usc: u32) -> u64 {
    usc_base.wrapping_add(u64::from(eot_usc & !0x3f))
}

/// A `Texture` word: descriptors `start` to `start + count - 1` at
/// `buffer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureWord {
    pub start: u32,
    pub count: u32,
    pub buffer: u64,
}

/// A `Uniform` or `Uniform high` word: `size` 16-bit halves of the
/// uniform file from `start` on, read from `buffer` (GZ6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UniformWord {
    /// The first half: a `Uniform high` word's `Start` counts from half
    /// 256.
    pub start: u32,
    /// 1 to 64: the field's 0 is 64 (`groups(1)` of Mesa's genxml).
    pub size: u32,
    pub buffer: u64,
}

/// The words of a USC word list that the renderer reads (GZ5, GZ6).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UscList {
    pub textures: Vec<TextureWord>,
    /// The `Sampler` words, of the same form: the stride of the samplers is
    /// the shader word's (GZ10d).
    pub samplers: Vec<TextureWord>,
    pub uniforms: Vec<UniformWord>,
    /// The main program's code, relative to `usc_exec_base_isp`.
    pub shader: Option<u32>,
    /// The preamble's code, relative to the same base, when the list ends
    /// with `Preshader`.
    pub preshader: Option<u32>,
    /// The `USC Shared` word (GF22, GZ15).
    pub shared: Option<SharedWord>,
}

/// A `USC Shared` word: whether the program uses local memory, its layout,
/// and the bytes of each thread group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedWord {
    pub uses: bool,
    pub layout: u8,
    /// The field counts 256 bytes, and its 0 is 65,536 (GF22).
    pub bytes: u32,
}

/// The layout `Vertex/compute` of a `USC Shared` word, the one of a kernel.
pub const SHARED_LAYOUT_COMPUTE: u8 = 0x24;

/// The words of a USC word list, up to its end (`Preshader` or `No
/// preshader`).
pub fn usc_list(bytes: &[u8]) -> Result<UscList, String> {
    let mut out = UscList::default();
    let mut at = 0usize;
    loop {
        let Some(&tag) = bytes.get(at) else {
            return Err(format!(
                "the USC word list has no end in its first {} bytes",
                bytes.len()
            ));
        };
        let size = usc::size(tag).ok_or_else(|| {
            format!("a USC word {tag:#04x} at +{at:#x}, which Mesa does not emit")
        })?;
        let Some(word) = bytes.get(at..at + size) else {
            return Err(format!("the USC word at +{at:#x} runs past the list"));
        };
        let mut wide = [0u8; 8];
        wide[..size].copy_from_slice(word);
        let value = u64::from_le_bytes(wide);
        match tag {
            usc::TEXTURE | usc::SAMPLER => {
                let word = TextureWord {
                    start: ((value >> 8) & 0xff) as u32,
                    count: ((value >> 20) & 0x7f) as u32,
                    buffer: ((value >> 27) & ((1 << 36) - 1)) << 3,
                };
                if tag == usc::TEXTURE {
                    out.textures.push(word);
                } else {
                    out.samplers.push(word);
                }
            }
            usc::UNIFORM | usc::UNIFORM_HIGH => {
                let size = ((value >> 20) & 0x3f) as u32;
                out.uniforms.push(UniformWord {
                    start: ((value >> 8) & 0xff) as u32
                        + if tag == usc::UNIFORM_HIGH { 256 } else { 0 },
                    size: if size == 0 { 64 } else { size },
                    buffer: ((value >> 26) & ((1 << 38) - 1)) << 2,
                });
            }
            usc::SHADER => out.shader = Some((value >> 16) as u32),
            usc::SHARED => {
                let groups = ((value >> 24) & 0xff) as u32;
                out.shared = Some(SharedWord {
                    uses: value & (1 << 8) != 0,
                    layout: ((value >> 10) & 0x3f) as u8,
                    bytes: if groups == 0 { 65536 } else { groups * 256 },
                });
            }
            usc::PRESHADER => {
                out.preshader = Some((value >> 32) as u32);
                return Ok(out);
            }
            usc::NO_PRESHADER => return Ok(out),
            _ => {}
        }
        at += size;
    }
}

/// The `Texture` words of a USC word list, up to its end.
pub fn texture_words(bytes: &[u8]) -> Result<Vec<TextureWord>, String> {
    usc_list(bytes).map(|list| list.textures)
}

/// The bytes of one sample of the tilebuffer (Mesa's
/// `MAX_BYTES_PER_SAMPLE`): past it a render target is spilled to memory.
pub const MAX_TILE_BYTES: u32 = 64;

/// Where each render target is in a sample of the tilebuffer, in bytes:
/// the tile offset that `st_tile` and `imgwblk` name, and the render
/// target's index. Mesa's GL driver (`agx_build_tilebuffer_layout` in
/// `lib/agx_tilebuffer.c` at `mesa-26.3.1`, read for this card) sorts the
/// targets by descending alignment, the block size of the renderable
/// format, with an insertion sort, so the order is stable, and places each
/// at the end of the ones before it, so none needs padding. For the formats
/// of GZ5 the alignment is the pixel size. Only layouts of one target at
/// offset 0 are checked against Mesa's compiler (the corpus of GD5). A layout
/// past [`MAX_TILE_BYTES`] would spill a target to memory, which GZ6 does
/// not model: it is refused by name (GD8).
pub fn tile_offsets(targets: &[Target]) -> Result<Vec<(u32, u32)>, String> {
    let mut order: Vec<&Target> = targets.iter().collect();
    order.sort_by_key(|t| std::cmp::Reverse(t.format.bytes()));
    let mut at = 0u32;
    let mut out = Vec::with_capacity(targets.len());
    for t in order {
        out.push((at, t.index));
        at += t.format.bytes() as u32;
    }
    if at > MAX_TILE_BYTES {
        return Err(format!(
            "render targets of {at} bytes a sample, past the {MAX_TILE_BYTES} of the tilebuffer: a spilled render target"
        ));
    }
    out.sort_by_key(|(_, rt)| *rt);
    Ok(out)
}

/// A `Uniform` word of a USC word list, for the tests and the script of a
/// job.
pub fn encode_uniform_word(start: u32, size: u32, buffer: u64) -> [u8; 8] {
    let value = u64::from(usc::UNIFORM)
        | u64::from(start) << 8
        | u64::from(size & 0x3f) << 20
        | (buffer >> 2) << 26;
    value.to_le_bytes()
}

/// The `Layout` of an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Rows of `stride` bytes.
    Linear { stride: u32 },
    /// Tiles of one page in raster order, Morton order inside.
    GpuTiled,
}

/// A host format of a render target, by the PBE's channels, type and
/// swizzle: the formats of Mesa's GL render targets that GZ5 renders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    R8Unorm,
    R8G8Unorm,
    Rgba8Unorm,
    Rgba8Srgb,
    Bgra8Unorm,
    Bgra8Srgb,
    Rgb10A2Unorm,
    R32Float,
    R32Uint,
    Rgba16Float,
    Rgba32Float,
}

impl Format {
    /// Bytes per pixel.
    pub fn bytes(self) -> usize {
        match self {
            Format::R8Unorm => 1,
            Format::R8G8Unorm => 2,
            Format::Rgba8Unorm
            | Format::Rgba8Srgb
            | Format::Bgra8Unorm
            | Format::Bgra8Srgb
            | Format::Rgb10A2Unorm
            | Format::R32Float
            | Format::R32Uint => 4,
            Format::Rgba16Float => 8,
            Format::Rgba32Float => 16,
        }
    }
}

/// The values of the PBE's `Channels`, `Type` and `Dimension` that GZ5
/// knows.
mod pbe {
    pub const R8: u32 = 0x00;
    pub const R8G8: u32 = 0x0a;
    pub const R32: u32 = 0x21;
    pub const R10G10B10A2: u32 = 0x26;
    pub const R8G8B8A8: u32 = 0x28;
    pub const R16G16B16A16: u32 = 0x32;
    pub const R32G32B32A32: u32 = 0x38;
    pub const UNORM: u32 = 0;
    pub const UINT: u32 = 2;
    pub const FLOAT: u32 = 4;
    pub const DIM_2D: u32 = 2;
    pub const DIM_2D_ARRAY: u32 = 3;
    pub const LINEAR: u32 = 0;
    pub const TWIDDLED: u32 = 1;
    pub const GPU: u32 = 2;
}

/// A render target as its PBE describes it, in the forms GZ5 renders: one
/// 2D level and one layer, not compressed, not multisampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// The index of the render target, the `Texture` word's.
    pub index: u32,
    pub format: Format,
    pub layout: Layout,
    pub width: u32,
    pub height: u32,
    /// A VA of the job's context.
    pub address: u64,
}

fn bits(raw: u128, start: u32, size: u32) -> u32 {
    ((raw >> start) & ((1u128 << size) - 1)) as u32
}

/// Decode the PBE of render target `index`.
pub fn decode_pbe(index: u32, bytes: &[u8; PBE_SIZE as usize]) -> Result<Target, String> {
    let raw = u128::from_le_bytes(bytes[..16].try_into().unwrap());
    let name = |what: String| format!("render target {index}: {what}");
    let dimension = bits(raw, 0, 4);
    let layout = bits(raw, 4, 2);
    let channels = bits(raw, 6, 7);
    let kind = bits(raw, 13, 3);
    let swizzle = [16, 18, 20, 22].map(|start| bits(raw, start, 2));
    let width = bits(raw, 24, 14) + 1;
    let height = bits(raw, 38, 14) + 1;
    let samples = bits(raw, 56, 1);
    let compressed = bits(raw, 59, 1) != 0;
    let mode = bits(raw, 60, 2);
    let address = u64::from(bits(raw, 64, 32)) << 4 | u64::from(bits(raw, 96, 4)) << 36;
    let level = bits(raw, 100, 4);
    let srgb = bits(raw, 125, 1) != 0;
    if dimension != pbe::DIM_2D && dimension != pbe::DIM_2D_ARRAY {
        return Err(name(format!(
            "dimension {dimension}, which GZ5 does not render"
        )));
    }
    if samples != 0 {
        return Err(name("multisampled (GZ5 renders one sample)".into()));
    }
    if compressed || mode != 0 {
        return Err(name(format!(
            "compressed {compressed}, image mode {mode}: not written back (GD6)"
        )));
    }
    if level != 0 {
        return Err(name(format!("level {level}: GZ5 writes level 0")));
    }
    let layout = match layout {
        pbe::LINEAR => Layout::Linear {
            stride: bits(raw, 104, 21) + 4,
        },
        pbe::GPU => {
            // Levels and layers are fields of a tiled descriptor: one each.
            let levels = bits(raw, 104, 4) + 1;
            let layers = bits(raw, 108, 14) + 1;
            if levels != 1 || layers != 1 {
                return Err(name(format!(
                    "{levels} levels and {layers} layers: GZ5 writes one of each"
                )));
            }
            Layout::GpuTiled
        }
        pbe::TWIDDLED => return Err(name("the twiddled layout (GZ10)".into())),
        other => return Err(name(format!("layout {other}"))),
    };
    let identity = |n: usize| {
        swizzle
            .iter()
            .take(n)
            .enumerate()
            .all(|(i, s)| *s as usize == i)
    };
    let format = match (channels, kind) {
        (pbe::R8, pbe::UNORM) if identity(1) => Format::R8Unorm,
        (pbe::R8G8, pbe::UNORM) if identity(2) => Format::R8G8Unorm,
        (pbe::R8G8B8A8, pbe::UNORM) if identity(4) => {
            if srgb {
                Format::Rgba8Srgb
            } else {
                Format::Rgba8Unorm
            }
        }
        // `[2, 1, 0, x]` with `x` not 3 is an XRGB target, weston's default
        // `xrgb8888` (GZ11c F8): its fourth byte has no channel, so what
        // the host writes into it as alpha is never read as one.
        (pbe::R8G8B8A8, pbe::UNORM) if swizzle[..3] == [2, 1, 0] => {
            if srgb {
                Format::Bgra8Srgb
            } else {
                Format::Bgra8Unorm
            }
        }
        (pbe::R10G10B10A2, pbe::UNORM) if identity(4) => Format::Rgb10A2Unorm,
        (pbe::R32, pbe::FLOAT) if identity(1) => Format::R32Float,
        (pbe::R32, pbe::UINT) if identity(1) => Format::R32Uint,
        (pbe::R16G16B16A16, pbe::FLOAT) if identity(4) => Format::Rgba16Float,
        (pbe::R32G32B32A32, pbe::FLOAT) if identity(4) => Format::Rgba32Float,
        _ => {
            return Err(name(format!(
                "channels {channels:#x}, type {kind}, swizzle {swizzle:?}: not a format of GZ5"
            )));
        }
    };
    if width > MAX_SIZE || height > MAX_SIZE {
        return Err(name(format!("{width} by {height}")));
    }
    if let Layout::Linear { stride } = layout
        && (stride as usize) < width as usize * format.bytes()
    {
        return Err(name(format!(
            "a stride of {stride} bytes for {width} pixels of {} bytes",
            format.bytes()
        )));
    }
    let target = Target {
        index,
        format,
        layout,
        width,
        height,
        address,
    };
    if target.span() > MAX_TARGET_BYTES || target.packed_size() > MAX_TARGET_BYTES {
        return Err(name(format!(
            "{} bytes in guest RAM and {} packed, past the {MAX_TARGET_BYTES} of one target (GR8)",
            target.span(),
            target.packed_size()
        )));
    }
    Ok(target)
}

/// The bytes the render targets of a job take, guest spans and packed rows
/// summed, refused past [`MAX_JOB_BYTES`] (GR8).
pub fn job_bytes(targets: &[Target]) -> Result<usize, String> {
    let total: usize = targets.iter().map(|t| t.span() + t.packed_size()).sum();
    if total > MAX_JOB_BYTES {
        return Err(format!(
            "the render targets of the job take {total} bytes, past the {MAX_JOB_BYTES} of a job (GR8)"
        ));
    }
    Ok(total)
}

/// The tile of a GPU-tiled level 0 of `width` by `height` pixels of
/// `bytes` each, in pixels: one page, or, when the image is narrower or
/// lower than that, the square of the power of two of its smaller side.
pub fn tile(bytes: usize, width: u32, height: u32) -> (u32, u32) {
    let page = match bytes {
        1 => (128, 128),
        2 => (128, 64),
        4 => (64, 64),
        8 => (64, 32),
        16 => (32, 32),
        _ => unreachable!("a format of GZ5"),
    };
    if width < page.0 || height < page.1 {
        let side = width.min(height).next_power_of_two();
        (side, side)
    } else {
        page
    }
}

/// The bits of `v` spread to the even bit positions.
fn spread(v: u32) -> u64 {
    let mut out = 0u64;
    for bit in 0..16 {
        out |= u64::from((v >> bit) & 1) << (2 * bit);
    }
    out
}

impl Target {
    /// The tightly packed rows of the image on the host: what the render
    /// pass reads back.
    pub fn packed_size(&self) -> usize {
        self.width as usize * self.height as usize * self.format.bytes()
    }

    /// The bytes of the image in guest memory, from its address.
    pub fn span(&self) -> usize {
        let bytes = self.format.bytes();
        match self.layout {
            Layout::Linear { stride } => {
                stride as usize * (self.height as usize - 1) + self.width as usize * bytes
            }
            Layout::GpuTiled => {
                let (tw, th) = tile(bytes, self.width, self.height);
                let across = self.width.div_ceil(tw) as usize;
                let down = self.height.div_ceil(th) as usize;
                across * down * tw as usize * th as usize * bytes
            }
        }
    }

    /// The offset in guest memory of pixel (`x`, `y`) from the address.
    pub fn offset(&self, x: u32, y: u32) -> usize {
        let bytes = self.format.bytes();
        match self.layout {
            Layout::Linear { stride } => y as usize * stride as usize + x as usize * bytes,
            Layout::GpuTiled => {
                let (tw, th) = tile(bytes, self.width, self.height);
                let across = self.width.div_ceil(tw) as usize;
                let index = (y / th) as usize * across + (x / tw) as usize;
                let inside = spread(x % tw) | spread(y % th) << 1;
                (index * (tw * th) as usize + inside as usize) * bytes
            }
        }
    }

    /// Put the packed rows `packed` into `guest`, the image's span as it
    /// is in guest memory: the bytes of each pixel move, the padding stays
    /// as it was (GD6).
    pub fn store(&self, packed: &[u8], guest: &mut [u8]) {
        let bytes = self.format.bytes();
        for y in 0..self.height {
            let row =
                &packed[y as usize * self.width as usize * bytes..][..self.width as usize * bytes];
            match self.layout {
                Layout::Linear { .. } => {
                    let at = self.offset(0, y);
                    guest[at..at + row.len()].copy_from_slice(row);
                }
                Layout::GpuTiled => {
                    for (x, pixel) in row.chunks_exact(bytes).enumerate() {
                        let at = self.offset(x as u32, y);
                        guest[at..at + bytes].copy_from_slice(pixel);
                    }
                }
            }
        }
    }

    /// The packed rows of the image in `guest`, its span: the inverse of
    /// [`Target::store`], for the render pass's load of the target.
    pub fn load(&self, guest: &[u8], packed: &mut [u8]) {
        let bytes = self.format.bytes();
        for y in 0..self.height {
            let row = &mut packed[y as usize * self.width as usize * bytes..]
                [..self.width as usize * bytes];
            match self.layout {
                Layout::Linear { .. } => {
                    let at = self.offset(0, y);
                    row.copy_from_slice(&guest[at..at + row.len()]);
                }
                Layout::GpuTiled => {
                    for (x, pixel) in row.chunks_exact_mut(bytes).enumerate() {
                        let at = self.offset(x as u32, y);
                        pixel.copy_from_slice(&guest[at..at + bytes]);
                    }
                }
            }
        }
    }
}

/// A PBE of the forms [`decode_pbe`] takes, for the tests and the script
/// of a job: 2D, one level, one layer.
pub fn encode_pbe(
    channels: u32,
    kind: u32,
    swizzle: [u32; 4],
    width: u32,
    height: u32,
    address: u64,
    layout: Layout,
) -> [u8; PBE_SIZE as usize] {
    let mut raw: u128 = u128::from(pbe::DIM_2D);
    raw |= u128::from(match layout {
        Layout::Linear { .. } => pbe::LINEAR,
        Layout::GpuTiled => pbe::GPU,
    }) << 4;
    raw |= u128::from(channels) << 6;
    raw |= u128::from(kind) << 13;
    for (n, s) in swizzle.iter().enumerate() {
        raw |= u128::from(*s) << (16 + 2 * n);
    }
    raw |= u128::from(width - 1) << 24;
    raw |= u128::from(height - 1) << 38;
    raw |= u128::from(address >> 4) << 64;
    if let Layout::Linear { stride } = layout {
        raw |= u128::from(stride - 4) << 104;
    }
    let mut out = [0u8; PBE_SIZE as usize];
    out[..16].copy_from_slice(&raw.to_le_bytes());
    out
}

/// A `Texture` word of a USC word list.
pub fn encode_texture_word(start: u32, count: u32, buffer: u64) -> [u8; 8] {
    let value = u64::from(usc::TEXTURE)
        | u64::from(start) << 8
        | u64::from(count) << 20
        | (buffer >> 3) << 27;
    value.to_le_bytes()
}

/// The PBE values of the formats a test names.
#[allow(unused_imports)]
pub mod values {
    pub use super::pbe::{FLOAT, R8G8B8A8, R32, UINT, UNORM};
}
