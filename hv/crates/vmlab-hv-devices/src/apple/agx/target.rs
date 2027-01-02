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

use std::collections::HashMap;

use vmlab_hv_agx::isa::{FORMAT, Instr, Kind, Op, Operand, decode_one, enum_name};

use super::cmdbuf::by_name;
use super::image::{Decompressed, linear_stride};
use super::miptree::{self, Element, Miptree, Shape, Tiling};
use super::texture::YCbCr;

/// The longest USC word list the model reads: Mesa's end-of-tile program
/// has at most three words and one for each of eight render targets. The
/// loader of one of 13.5 (G2559) takes 18 bytes for each of up to 128 textures.
pub const MAX_USC: usize = 0x1000;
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
    /// A word that gives the program nothing (G1976, card #3444), mark TR: no
    /// public source names it. 27.3.1 writes four in a row, the room of one
    /// `Uniform` word, in the list of a kernel that gets every uniform and
    /// every texture that it reads from the other words.
    pub const EMPTY: u8 = 0x08;
    /// 32 bits for the uniforms (G2559, card #3640), mark TR: no public source
    /// names it. The loader of a list of 13.5 starts with it ([`super::Load`]),
    /// and a kernel of 27.3.1 has one among the usual words (G2577, card #3731).
    pub const CONSTANT: u8 = 0x5d;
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
            EMPTY | NO_PRESHADER => 2,
            SHARED | REGISTERS | FRAGMENT_PROPERTIES => 4,
            SHADER => 6,
            UNIFORM | UNIFORM_HIGH | SAMPLER | TEXTURE | PRESHADER | CONSTANT => 8,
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

/// A step of the loader of a word list (G2559, card #3640), mark TR: the list
/// of a kernel of 13.5 that takes its textures from an argument buffer begins
/// with one. Its [`usc::CONSTANT`] words give the address of the descriptors,
/// and instructions follow that load the handles of the argument buffer, each
/// the offset of a descriptor, and copy each descriptor into a state slot. The
/// usual words are behind it. [`UscList::load`] runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    /// 32 bits into the uniform halves from `start` on.
    Uniform { start: u32, value: u32 },
    /// 32 bits into the register halves from `half` on.
    Set { half: u32, value: u32 },
    /// 32 bits of guest memory into the register halves from `half` on, from
    /// `offset` bytes past the address in the four halves from `base` on.
    Read { half: u32, base: u32, offset: u64 },
    /// The texture descriptor of slot `slot`: the address in the four uniform
    /// halves from `base` on, and the offset in the two register halves from
    /// `offset` on.
    Texture { slot: u32, base: u32, offset: u32 },
}

/// The step of the loader that the instruction `ins` is, or `None` for one that
/// waits.
fn load_step(ins: &Instr) -> Result<Option<Load>, String> {
    let other = || format!("`{}` in the loader of a word list (G2559)", ins.disasm(0));
    let half = |o: &Operand| (o.value as u32, o.kind, o.size, o.count);
    let dest = ins.dests.first().map(half);
    let srcs: Vec<_> = ins.srcs.iter().map(half).collect();
    Ok(Some(match (ins.op, dest, srcs.as_slice()) {
        (Op::Wait, ..) => return Ok(None),
        (Op::Ldimm32, Some((half, Kind::Reg, 32, 1)), _) => Load::Set {
            half,
            value: ins.immediate("imm").ok_or_else(other)? as u32,
        },
        (
            Op::Load,
            Some((half, Kind::Reg, 32, 1)),
            &[(base, Kind::Reg, 64, _), (index, Kind::Imm, ..), ..],
        ) if enum_name(FORMAT, ins.modifier("format").unwrap_or(0)) == Some("i32")
            && ins.modifier("shift").unwrap_or(0) == 0 =>
        {
            let offset = 4 * i64::from(index as i32);
            Load::Read {
                half,
                base,
                offset: offset as u64,
            }
        }
        (
            Op::TexStateStore,
            Some((slot, Kind::Ts, ..)),
            &[(base, Kind::Uniform, 64, _), (offset, Kind::Reg, 32, _), ..],
        ) => Load::Texture { slot, base, offset },
        _ => return Err(other()),
    }))
}

/// The words of a USC word list that the renderer reads (GZ5, GZ6).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UscList {
    pub textures: Vec<TextureWord>,
    /// The `Sampler` words, of the same form: the stride of the samplers is
    /// the shader word's (GZ10d).
    pub samplers: Vec<TextureWord>,
    pub uniforms: Vec<UniformWord>,
    /// The [`usc::CONSTANT`] words of the program (G2577, card #3731): the first
    /// of two uniform halves, and their value. A real M1 with our own kernel in
    /// each order of the words: a uniform word that fills the same half wins
    /// wherever it is in the list, and of two constants the later one does.
    pub constants: Vec<(u32, u32)>,
    /// The main program's code, relative to `usc_exec_base_isp`.
    pub shader: Option<u32>,
    /// The preamble's code, relative to the same base, when the list ends
    /// with `Preshader`.
    pub preshader: Option<u32>,
    /// The `USC Shared` word (GF22, GZ15).
    pub shared: Option<SharedWord>,
    /// The loader in front of the other words (G2559).
    pub loader: Vec<Load>,
}

impl UscList {
    /// Run the loader, which reads guest memory through `read`: each descriptor
    /// that it copies becomes a `Texture` word. The registers and the uniforms
    /// that it sets are its own: those of the program come from the other words.
    pub fn load(
        &mut self,
        mut read: impl FnMut(u64, &mut [u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        let (mut uniforms, mut registers) = (HashMap::new(), HashMap::new());
        let set = |of: &mut HashMap<u32, u16>, half: u32, value: u32| {
            of.insert(half, value as u16);
            of.insert(half + 1, (value >> 16) as u16);
        };
        let get = |of: &HashMap<u32, u16>, half: u32, halves: u32| -> Result<u64, String> {
            (0..halves).try_fold(0u64, |v, n| match of.get(&(half + n)) {
                Some(h) => Ok(v | u64::from(*h) << (16 * n)),
                None => Err("a value that the loader did not set (G2559)".to_string()),
            })
        };
        for step in std::mem::take(&mut self.loader) {
            match step {
                Load::Uniform { start, value } => set(&mut uniforms, start, value),
                Load::Set { half, value } => set(&mut registers, half, value),
                Load::Read { half, base, offset } => {
                    let mut word = [0u8; 4];
                    let at = get(&registers, base, 4)?.wrapping_add(offset);
                    read(at, &mut word)?;
                    set(&mut registers, half, u32::from_le_bytes(word));
                }
                Load::Texture { slot, base, offset } => self.textures.push(TextureWord {
                    start: slot,
                    count: 1,
                    buffer: get(&uniforms, base, 4)?.wrapping_add(get(&registers, offset, 2)?),
                }),
            }
        }
        Ok(())
    }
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
/// The 32x32 imageblock layout, which Mesa's compute blit gives a kernel
/// (`agx_usc_shared`, GZ18c).
pub const SHARED_LAYOUT_32X32: u8 = 0x2f;

/// The width and height of the imageblock that a layout of a `USC Shared`
/// word names. Mesa's `cmdbuf.xml` has 32x32, 32x16 and 16x16. The others are
/// G511 (card #3046), mark TR: the guest's Metal gives each of our own kernels
/// `kernel_block_*` of `hv/scripts/macos-m1-pictures` the layout of its size,
/// and the three that Mesa names agree. All of them have the Gray code of the
/// width's logarithm in the low three bits and that of the area's, less 4, in the
/// high three. G2069 (card #3484), mark TR: a kernel of 27.3.1 has 0xa, which is
/// 8x4 by that. G2070, mark TR: 0x26 is not of that rule. The kernels of 27.3.1
/// that have it store blocks in groups of 2x2, so that much of the block is known,
/// and a larger group is refused. G2568 (card #3638), mark TR: 0x22 is not of that
/// rule either. The guest's command that makes the levels of a texture of 100 by
/// 76 runs one kernel for each level and picks the layout by the group: 12x9
/// has that of 16x16, 6x4 that of 8x4, 3x2 has 0x22, and 1x1 has the
/// `Vertex/compute` one. So 0x22 is the next size down, 4x2.
pub fn block_size(layout: u8) -> Option<(u32, u32)> {
    match layout {
        SHARED_LAYOUT_32X32 => Some((32, 32)),
        0x3f => Some((32, 16)),
        0x3e => Some((16, 32)),
        0x36 => Some((16, 16)),
        0x16 => Some((16, 8)),
        0x12 => Some((8, 16)),
        0x1a => Some((8, 8)),
        0x0a => Some((8, 4)),
        0x03 => Some((4, 4)),
        0x26 => Some((2, 2)),
        0x22 => Some((4, 2)),
        _ => None,
    }
}

/// The words of a USC word list, up to its end (`Preshader` or `No
/// preshader`).
pub fn usc_list(bytes: &[u8]) -> Result<UscList, String> {
    let mut out = UscList::default();
    let mut at = 0usize;
    // G2559: the constants at the start, and after them instructions up to the
    // first of the usual words.
    let mut loading = bytes.first() == Some(&usc::CONSTANT);
    loop {
        let Some(&tag) = bytes.get(at) else {
            return Err(format!(
                "the USC word list has no end in its first {} bytes",
                bytes.len()
            ));
        };
        if loading
            && (matches!(tag, usc::UNIFORM | usc::UNIFORM_HIGH | usc::TEXTURE)
                || matches!(tag, usc::SAMPLER | usc::SHADER | usc::SHARED))
        {
            loading = false;
            // Constants with no instruction behind them are no loader: they
            // are the program's (G2577).
            let constant = |step: &Load| match *step {
                Load::Uniform { start, value } => Some((start, value)),
                _ => None,
            };
            if let Some(constants) = out.loader.iter().map(constant).collect() {
                out.constants = constants;
                out.loader.clear();
            }
        }
        if loading && tag != usc::CONSTANT {
            let ins = decode_one(bytes, at)
                .map_err(|e| format!("the loader of the USC words: {e} (G2559)"))?;
            out.loader.extend(load_step(&ins)?);
            at += ins.len();
            continue;
        }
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
            usc::CONSTANT => {
                // Two halves, their first one, and 32 bits: no other bit was
                // seen set.
                let start = (value >> 8) as u32 & 0xff;
                if (value >> 16) & 0xff != 0x20 || value >> 56 != 0 {
                    return Err(format!(
                        "a constant USC word {value:#018x} at +{at:#x} of another form (G2559)"
                    ));
                }
                let value = (value >> 24) as u32;
                if loading {
                    out.loader.push(Load::Uniform { start, value });
                } else {
                    out.constants.push((start, value));
                }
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
            usc::EMPTY if value != u64::from(usc::EMPTY) => {
                return Err(format!(
                    "an empty USC word {value:#06x} at +{at:#x} with a value (G1976)"
                ));
            }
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
/// The bytes of one tile of the tilebuffer (`MAX_BYTES_PER_TILE`).
pub const MAX_TILE_TOTAL: u32 = 32768 - 1;
/// The smallest tile, in pixels (`MIN_TILE_SIZE_PX`).
pub const MIN_TILE_PIXELS: u32 = 16 * 16;

/// The tilebuffer layout of a job's render targets: where each target that
/// fits is in a sample, and the targets that are spilled to memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TileLayout {
    /// The tile offset that `st_tile` and `imgwblk` name, and the render
    /// target's index, by index.
    pub offsets: Vec<(u32, u32)>,
    /// The render targets that do not fit, by index (GF40).
    pub spilled: Vec<u32>,
    /// The bytes of a sample, rounded up to 8.
    pub sample_bytes: u32,
}

/// The tilebuffer layout of `targets` at `samples` samples a pixel, as
/// Mesa builds it for both its drivers (`agx_build_tilebuffer_layout` in
/// `lib/agx_tilebuffer.c` at `mesa-26.3.1`, read for card GZ26): the targets
/// in the order of their indices are sorted by descending alignment, the
/// block size of the renderable format ([`Format::tile_align`]), with an
/// insertion sort, so the order is stable, and each is placed at the end of
/// the ones before it, so none needs padding. A target takes
/// [`Format::tile_bytes`]. One that would end past [`MAX_TILE_BYTES`], or
/// make a tile of [`MIN_TILE_PIXELS`] at `samples` samples larger than
/// [`MAX_TILE_TOTAL`], is spilled, and the targets after it are still
/// placed.
pub fn tile_layout(targets: &[Target], samples: u32) -> TileLayout {
    let mut order: Vec<&Target> = targets.iter().collect();
    order.sort_by_key(|t| t.index);
    order.sort_by_key(|t| std::cmp::Reverse(t.format.tile_align()));
    let mut at = 0u32;
    let mut out = TileLayout::default();
    for t in order {
        let next = at + t.format.tile_bytes();
        let fits = next <= MAX_TILE_BYTES
            && next.next_multiple_of(8) * MIN_TILE_PIXELS * samples.max(1) <= MAX_TILE_TOTAL;
        if fits {
            out.offsets.push((at, t.index));
            at = next;
        } else {
            out.spilled.push(t.index);
        }
    }
    out.offsets.sort_by_key(|(_, rt)| *rt);
    out.spilled.sort_unstable();
    out.sample_bytes = at.next_multiple_of(8);
    out
}

/// The tile offset of each render target of a job of one sample
/// ([`tile_layout`]). Only layouts of one target at offset 0 are checked
/// against Mesa's compiler (the corpus of GD5). A spilled target is
/// written by the fragment program as an image (GF40), which the renderer
/// does not draw yet: it is refused by name (GD8).
pub fn tile_offsets(targets: &[Target]) -> Result<Vec<(u32, u32)>, String> {
    tile_layout_checked(targets, 1)
}

/// The samples of a job: those of its render targets, which a render pass
/// shares (`agx_tilebuffer_set_samples` takes one count for all of them).
/// A job of no target has one sample.
pub fn job_samples(targets: &[Target]) -> Result<u32, String> {
    let mut samples = None;
    for t in targets {
        match samples {
            None => samples = Some(t.tile_samples()),
            Some(s) if s == t.tile_samples() => {}
            Some(s) => {
                return Err(format!(
                    "render target {} has {} samples and another {s}: one render pass of two sample counts",
                    t.index,
                    t.tile_samples()
                ));
            }
        }
    }
    Ok(samples.unwrap_or(1))
}

/// The render target that texture slot `slot` of an end-of-tile program is
/// stored for, in a render pass of `samples` samples (G445, card #3028,
/// mark TR): slot `n` is render target `n`, and in a pass of several samples
/// slot [`MAX_TARGETS`]` + n` is what render target `n` is resolved into.
/// The first end-of-tile program of a process names them so, its slot `n`
/// then being the target of all the samples, bound and not stored.
pub fn target_of_slot(slot: u32, samples: u32) -> Option<u32> {
    match slot {
        _ if slot < MAX_TARGETS => Some(slot),
        _ if samples > 1 && slot < 2 * MAX_TARGETS => Some(slot - MAX_TARGETS),
        _ => None,
    }
}

/// The sample locations both of Mesa's drivers write when the program sets
/// none (`hk_default_sample_positions`, `agx_default_sample_positions`): a
/// byte for each sample, x in its low nibble and y in its high, in 16ths
/// of a pixel, the first sample lowest.
pub fn default_sample_locations(samples: u32) -> Option<u64> {
    match samples {
        1 => Some(0x88),
        2 => Some(0x44cc),
        4 => Some(0xeaa2_6e26),
        _ => None,
    }
}

/// The samples of a job that stores no render target (R1 of
/// `GZ25b-REPORT.md`), whose count no PBE gives: those of its sample
/// locations, the defaults of one count, or one for 0, which the Vulkan
/// driver leaves in a render pass of no draw. Other locations are refused
/// by name, as [`sample_locations`] refuses them.
pub fn samples_of_locations(ctrl: u64) -> Result<u32, String> {
    if ctrl == 0 {
        return Ok(1);
    }
    [1, 2, 4]
        .into_iter()
        .find(|n| default_sample_locations(*n) == Some(ctrl))
        .ok_or_else(|| {
            format!(
                "sample locations {ctrl:#x} in a job that stores no render target: the renderer draws only the standard locations of 1, 2 or 4 samples, with no VK_EXT_sample_locations on the host (GH16, GX18)"
            )
        })
}

/// Whether the host draws the job's sample locations (GZ26b): the
/// defaults of its samples, which are the host's standard locations, or 0,
/// which the Vulkan driver leaves in a render pass of no draw. Locations
/// that the program sets (`VK_EXT_sample_locations`) are refused by name
/// (GX18): the host renders with no `VK_EXT_sample_locations` (GH16).
pub fn sample_locations(ctrl: u64, samples: u32) -> Result<(), String> {
    if ctrl == 0 || default_sample_locations(samples) == Some(ctrl) {
        return Ok(());
    }
    Err(format!(
        "sample locations {ctrl:#x} at {samples} sample(s), set by the program: the renderer draws only the standard locations, with no VK_EXT_sample_locations on the host (GH16, GX18)"
    ))
}

/// One store of an end-of-tile program (GZ26b): an `imgwblk` that writes
/// the tile at `offset`, in the tilebuffer's renderable format `format`
/// (the ISA's name, `srgba8` for an sRGB target), into the PBE of texture
/// state slot `slot`, which is render target `slot`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileStore {
    pub offset: u32,
    pub slot: u32,
    pub format: &'static str,
    /// The `2d_ms` dimension: the store writes every sample.
    pub ms: bool,
    /// The `2d_array` dimension (GZ26b2b): the store writes the tile's
    /// layer into that layer of the image, in a layered render pass.
    pub layered: bool,
}

/// The tilebuffer of a job as the programs of its render pass use it
/// (GZ26b): the tile offset of each stored render target, by index, and
/// the samples of a pixel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tilebuffer {
    pub offsets: Vec<(u32, u32)>,
    pub samples: u32,
    /// The render pass is layered (GZ26b2b): its end-of-tile program
    /// stores each layer of the tile, and its background program runs once
    /// for each layer.
    pub layered: bool,
    /// The texture slots that the end-of-tile program stores and the pass
    /// does not keep ([`super::background::is_null_target`]).
    pub dropped: Vec<u32>,
}

impl Tilebuffer {
    /// The tilebuffer of Mesa's layout of `targets` alone ([`tile_offsets`]),
    /// at their samples: what a job is when its end-of-tile program is not
    /// read, and what the tests of one program give.
    pub fn of(targets: &[Target]) -> Result<Tilebuffer, String> {
        let samples = job_samples(targets)?;
        Ok(Tilebuffer {
            offsets: tile_layout_checked(targets, samples)?,
            samples,
            layered: targets.iter().any(|t| t.view.layers > 1),
            dropped: Vec::new(),
        })
    }
}

/// [`tile_layout`] at `samples`, with a spilled target refused by name.
fn tile_layout_checked(targets: &[Target], samples: u32) -> Result<Vec<(u32, u32)>, String> {
    let layout = tile_layout(targets, samples);
    if let Some(rt) = layout.spilled.first() {
        return Err(format!(
            "render target {rt} does not fit the {MAX_TILE_BYTES} bytes of a sample of the tilebuffer at {samples} sample(s): a spilled render target, which the fragment program writes as an image (GF40) and the renderer does not draw yet"
        ));
    }
    Ok(layout.offsets)
}

/// The tilebuffer of a job from the stores of its end-of-tile program
/// (GZ26b), which name where each stored target is in the tile and in
/// which renderable format.
///
/// The offsets are the program's, not a layout of the stored targets:
/// Mesa lays out every attachment of the render pass, and one that is not
/// stored has no PBE but keeps its place (F5 of `GZ26-REPORT.md`). The
/// format names sRGB where the Vulkan driver's PBE does not (F4): a store
/// in `srgba8` makes its target's format sRGB, so its host attachment
/// converts what the shader writes, as the tilebuffer does.
///
/// Refused by name: a target that the program does not store or stores
/// twice, a store of no target, a store of the wrong dimension for the
/// job's samples, an sRGB store of a target that has no sRGB format or an
/// sRGB target stored linear, and offsets that are unaligned, overlap or
/// pass the bytes of a sample or of a tile.
pub fn tilebuffer(targets: &mut [Target], stores: &[TileStore]) -> Result<Tilebuffer, String> {
    let samples = job_samples(targets)?;
    let slot = |s: &TileStore| target_of_slot(s.slot, samples);
    for s in stores {
        if !targets.iter().any(|t| Some(t.index) == slot(s)) {
            return Err(format!(
                "the end-of-tile program stores tile offset {} into texture slot {}, which names no stored render target",
                s.offset, s.slot
            ));
        }
    }
    let mut offsets = Vec::with_capacity(targets.len());
    let mut ranges: Vec<(u32, u32, u32)> = Vec::new();
    for t in targets.iter_mut() {
        let name = |what: String| format!("render target {}: {what}", t.index);
        let mut mine = stores.iter().filter(|s| slot(s) == Some(t.index));
        let Some(s) = mine.next() else {
            return Err(name("the end-of-tile program does not store it".into()));
        };
        if mine.next().is_some() {
            return Err(name("the end-of-tile program stores it twice".into()));
        }
        // G445: a store of one sample in a pass of several is a resolve.
        if s.ms != (t.view.samples > 1) {
            return Err(name(format!(
                "stored with the dimension {} in a job of {samples} sample(s)",
                if s.ms { "2d_ms" } else { "2d" }
            )));
        }
        // GZ26b2b: Mesa makes a layered render pass's views of layers and
        // stores each layer (`key.tib.layered`), and a render of one layer
        // a view of one.
        if s.layered != (t.view.layers > 1) {
            return Err(name(format!(
                "a view of {} layer(s) stored with the dimension {}",
                t.view.layers,
                match (s.layered, s.ms) {
                    (true, true) => "2d_ms_array",
                    (true, false) => "2d_array",
                    (false, true) => "2d_ms",
                    (false, false) => "2d",
                }
            )));
        }
        let srgb = s.format == "srgba8";
        if srgb && !t.format.srgb {
            t.format = t
                .format
                .with_srgb()
                .map_err(|why| name(format!("stored as srgba8, but {why}")))?;
        } else if !srgb && t.format.srgb {
            return Err(name(format!(
                "an sRGB target stored from the tile as {}",
                s.format
            )));
        }
        let (align, bytes) = (t.format.tile_align().max(1), t.format.tile_bytes());
        let end = s.offset + bytes;
        if s.offset % align != 0 || end > MAX_TILE_BYTES {
            return Err(name(format!(
                "at tile offset {} of {bytes} bytes aligned to {align}: not inside the {MAX_TILE_BYTES} bytes of a sample",
                s.offset
            )));
        }
        if let Some((_, _, other)) = ranges
            .iter()
            .find(|(start, stop, _)| s.offset < *stop && *start < end)
        {
            return Err(name(format!(
                "its tile bytes {} to {} overlap those of render target {other}",
                s.offset,
                end - 1
            )));
        }
        ranges.push((s.offset, end, t.index));
        offsets.push((s.offset, t.index));
    }
    let layered = stores.iter().any(|s| s.layered);
    let sample_bytes = ranges.iter().map(|r| r.1).max().unwrap_or(0);
    if sample_bytes.next_multiple_of(8) * MIN_TILE_PIXELS * samples > MAX_TILE_TOTAL {
        return Err(format!(
            "{sample_bytes} bytes a sample at {samples} samples: past the {MAX_TILE_TOTAL} bytes of a tile"
        ));
    }
    offsets.sort_by_key(|(_, rt)| *rt);
    Ok(Tilebuffer {
        offsets,
        samples,
        layered,
        dropped: Vec::new(),
    })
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

/// The values of the PBE's `Channels`, `Type` and `Dimension` that the
/// renderer knows (`genxml/cmdbuf.xml`).
mod pbe {
    pub const R8: u32 = 0x00;
    pub const R16: u32 = 0x09;
    pub const R8G8: u32 = 0x0a;
    pub const R5G6B5: u32 = 0x0b;
    pub const R4G4B4A4: u32 = 0x0c;
    pub const R5G5B5A1: u32 = 0x0e;
    pub const R32: u32 = 0x21;
    pub const R16G16: u32 = 0x23;
    pub const R11G11B10: u32 = 0x25;
    pub const R10G10B10A2: u32 = 0x26;
    pub const R9G9B9E5: u32 = 0x27;
    pub const R8G8B8A8: u32 = 0x28;
    pub const R32G32: u32 = 0x31;
    pub const R16G16B16A16: u32 = 0x32;
    pub const R32G32B32A32: u32 = 0x38;
    pub const PLANES_444: u32 = super::super::texture::PLANES_444 as u32;
    pub const PLANES_XR10A8: u32 = super::super::texture::PLANES_XR10A8 as u32;
    pub const UNORM: u32 = 0;
    pub const SNORM: u32 = 1;
    pub const UINT: u32 = 2;
    pub const SINT: u32 = 3;
    pub const FLOAT: u32 = 4;
    pub const XR: u32 = 5;
    pub const DIM_2D: u32 = 2;
    pub const DIM_2D_ARRAY: u32 = 3;
    pub const DIM_2D_MS: u32 = 4;
    pub const DIM_2D_ARRAY_MS: u32 = 8;
    pub const LINEAR: u32 = 0;
    pub const TWIDDLED: u32 = 1;
    pub const GPU: u32 = 2;
    pub const INTERCHANGE: u32 = 3;
}

/// Every `Channels` value of [`pbe`], for [`Format::all`].
const CHANNELS: [u32; 15] = [
    pbe::R8,
    pbe::R16,
    pbe::R8G8,
    pbe::R5G6B5,
    pbe::R4G4B4A4,
    pbe::R5G5B5A1,
    pbe::R32,
    pbe::R16G16,
    pbe::R11G11B10,
    pbe::R10G10B10A2,
    pbe::R9G9B9E5,
    pbe::R8G8B8A8,
    pbe::R32G32,
    pbe::R16G16B16A16,
    pbe::R32G32B32A32,
];

/// Four half floats with the first and the third in each other's place: blue
/// and red of the wide extended range format (G281).
fn swap_ends([b0, b1, g0, g1, r0, r1, a0, a1]: [u8; 8]) -> [u8; 8] {
    [r0, r1, g0, g1, b0, b1, a0, a1]
}

/// The format of a render target as its PBE names it: the memory channels
/// and their type, sRGB, and whether the first three components are
/// stored in the order B, G, R (the swizzle Mesa writes for a BGRA
/// format), and whether alpha is in the first memory channel, the other
/// three in the order R, G, B or (with `bgra`) B, G, R after it: the
/// 4-bit formats whose alpha is in the low bits (GZ31d C5). The
/// renderable formats are those of Mesa's table
/// (`layout/formats.c`, `ail_pixel_format`, an entry with a renderable
/// format), read for card GZ26 under D3: each has a renderable format of
/// the ISA, which is what the tilebuffer holds ([`Format::tile_align`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Format {
    pub channels: u32,
    pub kind: u32,
    pub srgb: bool,
    pub bgra: bool,
    /// Alpha in memory channel 0, only of `R4G4B4A4` (GZ31d C5).
    pub alpha_first: bool,
}

#[allow(non_upper_case_globals)]
impl Format {
    pub const R8Unorm: Format = Format::of(pbe::R8, pbe::UNORM, false, false);
    pub const R8G8Unorm: Format = Format::of(pbe::R8G8, pbe::UNORM, false, false);
    pub const Rgba8Unorm: Format = Format::of(pbe::R8G8B8A8, pbe::UNORM, false, false);
    pub const Rgba8Srgb: Format = Format::of(pbe::R8G8B8A8, pbe::UNORM, true, false);
    pub const Bgra8Unorm: Format = Format::of(pbe::R8G8B8A8, pbe::UNORM, false, true);
    pub const Bgra8Srgb: Format = Format::of(pbe::R8G8B8A8, pbe::UNORM, true, true);
    pub const Rgb10A2Unorm: Format = Format::of(pbe::R10G10B10A2, pbe::UNORM, false, false);
    pub const R32Float: Format = Format::of(pbe::R32, pbe::FLOAT, false, false);
    pub const R32Uint: Format = Format::of(pbe::R32, pbe::UINT, false, false);
    pub const Rgba16Float: Format = Format::of(pbe::R16G16B16A16, pbe::FLOAT, false, false);
    /// The two planes of [`super::texture::PLANES_XR10A8`] (G162), whose
    /// packed form on the host is four half floats.
    pub const Bgr10A8Planes: Format = Format::of(pbe::PLANES_XR10A8, pbe::XR, false, true);
    /// The two planes of [`super::texture::PLANES_444`] (G2057), whose packed
    /// form on the host is RGBA8.
    pub const Planes444: Format = Format::of(pbe::PLANES_444, pbe::UNORM, false, false);
    /// The wide extended range format of [`super::xr`] (G281), whose texel
    /// on the host is four half floats.
    pub const Bgra10XrWide: Format = Format::of(pbe::R16G16B16A16, pbe::XR, false, true);
    /// The 32-bit extended range format of [`super::xr`] (G461), whose texel
    /// on the host is four half floats ([`Format::host_bytes`]).
    pub const Bgr10Xr: Format = Format::of(pbe::R10G10B10A2, pbe::XR, false, true);
    pub const Rgba32Float: Format = Format::of(pbe::R32G32B32A32, pbe::FLOAT, false, false);

    pub const fn of(channels: u32, kind: u32, srgb: bool, bgra: bool) -> Format {
        Format {
            channels,
            kind,
            srgb,
            bgra,
            alpha_first: false,
        }
    }

    /// The format with alpha in memory channel 0 and the colour channels
    /// after it (GZ31d C5), or why it has none: only the 4-bit channels of
    /// `R4G4B4A4`, whose four are of one width, take it.
    pub fn with_alpha_first(self) -> Result<Format, String> {
        if self.channels != pbe::R4G4B4A4 {
            return Err(format!(
                "channels {:#x} with alpha in the first memory channel",
                self.channels
            ));
        }
        Ok(Format {
            alpha_first: true,
            ..self
        })
    }

    /// This format as sRGB, or why it has no such form.
    pub fn with_srgb(self) -> Result<Format, String> {
        let f = Format::renderable(self.channels, self.kind, true, self.bgra)?;
        if self.alpha_first {
            f.with_alpha_first()
        } else {
            Ok(f)
        }
    }

    /// Turn texels of the format from the guest's bytes to the host's
    /// ([`Format::host_bytes`]).
    pub fn to_host(self, texels: &mut Vec<u8>) {
        if self.is_narrow() {
            let tables = super::xr::Tables::get();
            let words = texels.as_chunks::<4>().0.iter();
            *texels = words.flat_map(|w| tables.halves(*w, u8::MAX)).collect();
        }
        if self.is_wide() {
            let tables = super::xr::Tables::get();
            for t in texels.as_chunks_mut::<8>().0 {
                *t = swap_ends(tables.wide_halves(*t));
            }
        }
        if self.is_small() {
            let words = texels.as_chunks::<2>().0.iter();
            *texels = words.flat_map(|w| self.small_halves(*w)).collect();
        }
    }

    /// Turn texels of the format from the host's bytes to the guest's: the
    /// inverse of [`Format::to_host`].
    pub fn to_guest(self, texels: &mut Vec<u8>) {
        if self.is_narrow() {
            let tables = super::xr::Tables::get();
            let halves = texels.as_chunks::<8>().0.iter();
            *texels = halves.flat_map(|h| tables.narrow(*h)).collect();
        }
        if self.is_wide() {
            let tables = super::xr::Tables::get();
            for t in texels.as_chunks_mut::<8>().0 {
                *t = tables.wide(swap_ends(*t));
            }
        }
        if self.is_small() {
            let halves = texels.as_chunks::<8>().0.iter();
            *texels = halves.flat_map(|h| self.small(*h)).collect();
        }
    }

    /// The place of red, green, blue and alpha in a texel of a packed format of
    /// 16 bits: the first bit and the largest value, 0 for a component that the
    /// format does not have.
    fn small_fields(self) -> [(u32, u32); 4] {
        let bits = match self.channels {
            pbe::R5G6B5 => [5, 6, 5, 0],
            pbe::R5G5B5A1 => [5, 5, 5, 1],
            _ => [4; 4],
        };
        let mut fields = [(0, 0); 4];
        let mut at = 0;
        for (component, bits) in self.pbe_swizzle().into_iter().zip(bits) {
            fields[component as usize] = (at, (1 << bits) - 1);
            at += bits;
        }
        fields
    }

    /// The four half floats of the texel `word` of a packed format of 16 bits.
    fn small_halves(self, word: [u8; 2]) -> [u8; 8] {
        let word = u32::from(u16::from_le_bytes(word));
        super::xr::halves(self.small_fields().map(|(at, most)| match most {
            0 => 1.0,
            most => ((word >> at) & most) as f32 / most as f32,
        }))
    }

    /// The texel of a packed format of 16 bits from four half floats. A value
    /// between two of the format goes to the nearest, and from the middle to
    /// the even one, as on an M1 (G2554, card #3640: the pictures
    /// `target_b5g6r5` and `target_bgr5a1` of #3630).
    fn small(self, halves: [u8; 8]) -> [u8; 2] {
        let halves = halves.as_chunks::<2>().0;
        let mut word = 0;
        for ((at, most), half) in self.small_fields().into_iter().zip(halves) {
            let v = super::sampling::half(u16::from_le_bytes(*half)).clamp(0.0, 1.0);
            word |= ((v * most as f32).round_ties_even() as u32) << at;
        }
        (word as u16).to_le_bytes()
    }

    /// The PBE's swizzle of a format of four components: the component
    /// each memory channel holds (GZ28n L5).
    pub fn pbe_swizzle(self) -> [u32; 4] {
        match (self.alpha_first, self.bgra) {
            (false, false) => [0, 1, 2, 3],
            (false, true) => [2, 1, 0, 3],
            (true, false) => [3, 0, 1, 2],
            (true, true) => [3, 2, 1, 0],
        }
    }

    /// The format, or why it is not a render target's (GD8).
    pub fn renderable(channels: u32, kind: u32, srgb: bool, bgra: bool) -> Result<Format, String> {
        let f = Format::of(channels, kind, srgb, bgra);
        if f.physical().is_none() {
            return Err(format!(
                "channels {channels:#x}, type {kind}{}: not a renderable format",
                if srgb { ", sRGB" } else { "" }
            ));
        }
        let ordered = matches!(
            channels,
            pbe::R8G8B8A8
                | pbe::R10G10B10A2
                | pbe::R5G6B5
                | pbe::R5G5B5A1
                | pbe::R4G4B4A4
                | pbe::PLANES_XR10A8
        );
        let ordered = ordered || f.is_wide();
        if kind == pbe::XR && !bgra {
            return Err(format!(
                "channels {channels:#x} with the components in the order R, G, B"
            ));
        }
        if bgra && !ordered {
            return Err(format!(
                "channels {channels:#x} with the components in the order B, G, R"
            ));
        }
        Ok(f)
    }

    /// Every renderable format of one plane.
    pub fn all() -> Vec<Format> {
        let mut out = Vec::new();
        for channels in CHANNELS {
            for kind in [pbe::UNORM, pbe::SNORM, pbe::UINT, pbe::SINT, pbe::FLOAT] {
                for srgb in [false, true] {
                    for bgra in [false, true] {
                        if let Ok(f) = Format::renderable(channels, kind, srgb, bgra) {
                            out.push(f);
                            if let Ok(a) = f.with_alpha_first() {
                                out.push(a);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// The renderable format of the ISA that the tilebuffer holds: its
    /// bytes, and whether it packs all the components (`RGB10A2`,
    /// `SRGBA8`, `RG11B10F`, `RGB9E5`) or holds one of them.
    fn physical(self) -> Option<(u32, bool)> {
        use pbe::*;
        Some(match (self.channels, self.kind, self.srgb) {
            (R8 | R8G8 | R8G8B8A8, UNORM, true) => (4, true),
            (_, _, true) => return None,
            (R8 | R8G8 | R8G8B8A8, UNORM | SNORM | UINT | SINT, _) => (1, false),
            (PLANES_444, UNORM, _) => (1, false),
            (R16 | R16G16 | R16G16B16A16, UNORM | SNORM | UINT | SINT | FLOAT, _) => (2, false),
            (R32 | R32G32 | R32G32B32A32, UINT | SINT | FLOAT, _) => (4, false),
            (R5G6B5 | R5G5B5A1 | R4G4B4A4, UNORM, _) => (2, false),
            (R10G10B10A2, UNORM, _) => (4, true),
            (R10G10B10A2, UINT, _) => (2, false),
            (R11G11B10 | R9G9B9E5, FLOAT, _) => (4, true),
            (PLANES_XR10A8 | R16G16B16A16 | R10G10B10A2, XR, _) => (2, false),
            _ => return None,
        })
    }

    /// Whether the tile holds each component as a 16-bit float: `r16`,
    /// `r16g16` and `r16g16b16a16` of the type float, whose renderable
    /// format is `F16` in Mesa's table, and the two planes of G162, which a
    /// clear stores as raw halves too (stop G164, card #2973, mark TR), and
    /// the wide and the 32-bit extended range formats as they do (G281 and
    /// G461, mark D). G2060 (card #3484), mark TR: so do the two planes of one
    /// size ([`Self::Planes444`]), into which the setup window of 27.3.1 stores
    /// the 16-bit registers of a sample as `i16`.
    pub fn is_half_float(self) -> bool {
        use pbe::*;
        self.is_planes()
            || self == Self::Planes444
            || self.is_wide()
            || self.is_narrow()
            || self.kind == FLOAT && matches!(self.channels, R16 | R16G16 | R16G16B16A16)
    }

    /// Whether the tile holds each component as a 16-bit float, also where the
    /// memory does not: the packed formats of 16 bits have the renderable
    /// format `F16` in Mesa's table. A clear of 13.5 and of 27.3.1 stores them
    /// as raw halves (G2554, card #3640).
    pub fn has_half_tile(self) -> bool {
        self.is_half_float() || self.is_small()
    }

    /// The packed unorm formats of 16 bits.
    pub(super) fn is_small(self) -> bool {
        use pbe::*;
        self.kind == UNORM && matches!(self.channels, R5G6B5 | R5G5B5A1 | R4G4B4A4)
    }

    /// The two planes of G162 ([`Self::Bgr10A8Planes`]).
    fn is_planes(self) -> bool {
        (self.channels, self.kind) == (pbe::PLANES_XR10A8, pbe::XR)
    }

    /// The wide extended range format ([`Self::Bgra10XrWide`]).
    fn is_wide(self) -> bool {
        (self.channels, self.kind) == (pbe::R16G16B16A16, pbe::XR)
    }

    /// The 32-bit extended range format ([`Self::Bgr10Xr`]).
    fn is_narrow(self) -> bool {
        (self.channels, self.kind) == (pbe::R10G10B10A2, pbe::XR)
    }

    /// Whether the memory and the tile both hold each component as a
    /// 32-bit float: `r32`, `r32g32` and `r32g32b32a32` of the type float.
    /// A raw `i32` store of a tile writes the bits of these alone (R2 of
    /// card #2932): a normalised target's tile holds no floats.
    pub fn is_word_float(self) -> bool {
        use pbe::*;
        self.kind == FLOAT && matches!(self.channels, R32 | R32G32 | R32G32B32A32)
    }

    /// The components of the format.
    pub fn components(self) -> u32 {
        use pbe::*;
        match self.channels {
            R8 | R16 | R32 => 1,
            R8G8 | R16G16 | R32G32 => 2,
            R5G6B5 | R11G11B10 | R9G9B9E5 => 3,
            _ => 4,
        }
    }

    /// Bytes per pixel in memory; of the two planes of G162, of the packed
    /// form on the host ([`Target::planes`] has those in memory).
    pub fn bytes(self) -> usize {
        use pbe::*;
        match self.channels {
            R8 => 1,
            R16 | R8G8 | R5G6B5 | R4G4B4A4 | R5G5B5A1 => 2,
            R32G32 | R16G16B16A16 | PLANES_XR10A8 => 8,
            R32G32B32A32 => 16,
            _ => 4,
        }
    }

    /// Bytes per pixel of the packed form on the host: those in memory, but
    /// for [`Self::Bgr10Xr`] and the packed formats of 16 bits, whose texels are
    /// four half floats there, as in the tile.
    pub fn host_bytes(self) -> usize {
        if self.is_narrow() || self.is_small() {
            8
        } else {
            self.bytes()
        }
    }

    /// The alignment of the target in a sample of the tilebuffer: the
    /// block size of the renderable format (`format_align_B`).
    pub fn tile_align(self) -> u32 {
        self.physical().map_or(0, |(bytes, _)| bytes)
    }

    /// The bytes the target takes in a sample of the tilebuffer: the
    /// renderable format's, times the components when it holds one. Of
    /// [`Self::Bgr10Xr`] they are the three halves of its colour: a pass of
    /// 27.3.1 has a second target behind them at tile offset 6 (stop G2557,
    /// card #3638, mark TR). Its alpha has no place in the format.
    pub fn tile_bytes(self) -> u32 {
        match self.physical() {
            Some((bytes, _)) if self.is_narrow() => bytes * 3,
            Some((bytes, true)) => bytes,
            Some((bytes, false)) => bytes * self.components(),
            None => 0,
        }
    }

    /// Whether a load of `bytes` at `offset` from the target's start in the tile
    /// is one of the target. G2757 (card #3656), mark TR: passes of 27.3.1 have a
    /// second target of four halves at tile offset 6 behind one of four halves
    /// too ([`Self::Bgra10XrWide`], [`Self::Rgba16Float`]), whose shaders store
    /// only its colour. A load that starts there and goes past the target's own
    /// alpha is of the second.
    pub fn holds(self, offset: u32, bytes: u32) -> bool {
        let end = self.tile_bytes();
        let halves =
            self.channels == pbe::R16G16B16A16 && matches!(self.kind, pbe::FLOAT | pbe::XR);
        let behind = halves && offset == Self::Bgr10Xr.tile_bytes() && offset + bytes > end;
        offset < end && !behind
    }

    /// Whether a shader writes the target as unsigned or signed integers.
    pub fn is_integer(self) -> bool {
        matches!(self.kind, pbe::UINT | pbe::SINT)
    }
}

/// How a render target is viewed beyond one level, one layer and one
/// sample: what the Vulkan driver's attachments add (GP-l). Mesa's Vulkan
/// driver (`hk_image_view.c`, `pack_pbe`, read for card GZ26) names the
/// image's level 0 size, the view's level and the image's levels, the
/// view's layers from the address of its first layer, the samples of a
/// multisampled image, and the metadata of a compressed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// The level the job renders.
    pub level: u32,
    /// The levels of the image: every level of a mipmapped image is
    /// allocated.
    pub levels: u32,
    /// The view's layers.
    pub layers: u32,
    /// 1, 2 or 4.
    pub samples: u32,
    /// The image's level 0, when the job renders a later level: the
    /// target's own width and height are those of its level.
    pub base: Option<(u32, u32)>,
    pub page_aligned_layers: bool,
    /// A linear array's layer stride in bytes (`Layer stride (linear)` of
    /// the extended word, GZ31e); 0 for the default of [`Miptree`].
    pub linear_layer_stride: u64,
    /// The metadata of a compressed image (`Acceleration buffer`), at the
    /// view's first layer.
    pub meta: Option<u64>,
    /// The second plane of [`Format::Bgr10A8Planes`] (G162) and of
    /// [`Format::Planes444`] (G2057).
    pub alpha_plane: Option<u64>,
    /// What the planes of [`Format::Planes444`] hold.
    pub ycbcr: YCbCr,
    /// G2053 (card #3484): the bytes from row to row of the colour plane and
    /// of that one, where they are linear; none for the rows of the model's
    /// own layout ([`Target::planes`]).
    pub plane_strides: Option<[u32; 2]>,
    /// G445 (card #3028): the samples of the render pass, where the image of
    /// one sample takes their mean ([`Target::resolved`]).
    pub resolve: Option<u32>,
}

impl View {
    /// One level, one layer, one sample, no compression: the target of
    /// Mesa's GL driver that GZ5 renders.
    pub const PLAIN: View = View {
        level: 0,
        levels: 1,
        layers: 1,
        samples: 1,
        base: None,
        page_aligned_layers: false,
        linear_layer_stride: 0,
        meta: None,
        alpha_plane: None,
        ycbcr: YCbCr::Planes,
        plane_strides: None,
        resolve: None,
    };
}

impl Default for View {
    fn default() -> Self {
        View::PLAIN
    }
}

/// How the mean of some texels of a format is made, in the host's packed form
/// (G445).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mean {
    /// 8-bit unorm channels. With `true` the first three are sRGB.
    Bytes(bool),
    /// `R10G10B10A2`.
    Ten,
    /// Half floats.
    Halves,
    /// Floats.
    Words,
}

impl Mean {
    fn of(format: Format) -> Option<Mean> {
        use pbe::*;
        match (format.channels, format.kind) {
            _ if format.is_planes() || format == Format::Planes444 => None,
            _ if format.is_half_float() => Some(Mean::Halves),
            (R8 | R8G8 | R8G8B8A8, UNORM) => Some(Mean::Bytes(format.srgb)),
            (R10G10B10A2, UNORM) => Some(Mean::Ten),
            (R32 | R32G32 | R32G32B32A32, FLOAT) => Some(Mean::Words),
            _ => None,
        }
    }

    /// The mean of the texels of `bytes` bytes in `pixel`, behind `out`.
    fn push(self, pixel: &[u8], bytes: usize, out: &mut Vec<u8>) {
        use vmlab_hv_agx::exec::{f16_to_f32, f32_to_f16};
        let n = (pixel.len() / bytes) as u32;
        let texels = || pixel.chunks_exact(bytes);
        let whole = |sum: u32| (sum + n / 2) / n;
        match self {
            Mean::Bytes(srgb) => out.extend((0..bytes).map(|c| {
                if srgb && c < 3 {
                    let light: f32 = texels().map(|t| srgb_to_light(t[c])).sum();
                    light_to_srgb(light / n as f32)
                } else {
                    whole(texels().map(|t| u32::from(t[c])).sum()) as u8
                }
            })),
            Mean::Ten => {
                let word = |t: &[u8]| u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
                let field =
                    |at: u32, mask: u32| whole(texels().map(|t| word(t) >> at & mask).sum()) << at;
                let v = field(0, 0x3ff) | field(10, 0x3ff) | field(20, 0x3ff) | field(30, 3);
                out.extend(v.to_le_bytes());
            }
            Mean::Halves => {
                for c in (0..bytes).step_by(2) {
                    let sum: f32 = texels()
                        .map(|t| f16_to_f32(u16::from_le_bytes([t[c], t[c + 1]])))
                        .sum();
                    out.extend(f32_to_f16(sum / n as f32).to_le_bytes());
                }
            }
            Mean::Words => {
                for c in (0..bytes).step_by(4) {
                    let sum: f32 = texels()
                        .map(|t| f32::from_le_bytes([t[c], t[c + 1], t[c + 2], t[c + 3]]))
                        .sum();
                    out.extend((sum / n as f32).to_le_bytes());
                }
            }
        }
    }
}

/// The light of an 8-bit sRGB value (IEC 61966-2-1).
fn srgb_to_light(v: u8) -> f32 {
    let v = f32::from(v) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The 8-bit sRGB value of a light, the inverse of [`srgb_to_light`].
fn light_to_srgb(v: f32) -> u8 {
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

/// Where the rows of a target are in its span ([`Target::rows`]), those of
/// each layer behind one another.
#[derive(Clone, Debug)]
pub struct Rows {
    /// Where each row starts, and each of its elements from there, none
    /// where the row is one run of bytes.
    starts: Vec<usize>,
    columns: Vec<usize>,
    element: usize,
}

impl Rows {
    /// The bytes of the span among which the elements `at` of row `n` are, one
    /// or more: a row of tiles also holds those of the rows beside it.
    pub fn guest(&self, n: usize, at: std::ops::Range<usize>) -> std::ops::Range<usize> {
        let start = self.starts[n];
        start + self.offset(at.start)..start + self.offset(at.end - 1) + self.element
    }

    /// Where row `n` starts: no element of it is before.
    pub fn start(&self, n: usize) -> usize {
        self.starts[n]
    }

    /// Where element `at` is from the start of its row. The elements of a row
    /// follow one another in guest memory, in tiles too.
    fn offset(&self, at: usize) -> usize {
        match self.columns.is_empty() {
            true => at * self.element,
            false => self.columns[at],
        }
    }

    /// The start of the elements `at` of row `n` in the span, and their columns.
    fn part(&self, n: usize, at: std::ops::Range<usize>) -> (usize, &[usize]) {
        match self.columns.is_empty() {
            true => (self.starts[n] + at.start * self.element, &[]),
            false => (self.starts[n], &self.columns[at]),
        }
    }
}

/// A render target as its PBE describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// The index of the render target, the `Texture` word's.
    pub index: u32,
    pub format: Format,
    pub layout: Layout,
    /// The rendered level's size.
    pub width: u32,
    pub height: u32,
    /// A VA of the job's context: the view's first layer.
    pub address: u64,
    pub view: View,
}

fn bits(raw: u128, start: u32, size: u32) -> u32 {
    ((raw >> start) & ((1u128 << size) - 1)) as u32
}

/// `u_minify`.
fn minify(x: u32, level: u32) -> u32 {
    (x >> level).max(1)
}

/// The second plane of a render target of two planes (stop G162, card #2973,
/// mark TR) and the rows of both, whose PBE is `raw` and `extended`, of
/// `width` pixels. The window server's descriptors of 13.5 name the
/// interchange layout, compressed: where a compressed image has its layers
/// and its metadata's address, they have the tiles of 16 pixels in a row,
/// less 1, and the second plane's address with the same count behind it.
///
/// G2053 (card #3484), mark TR: those of 27.3.1 also name the linear layout,
/// not compressed: the first plane's stride is where a linear image has it,
/// and the second's is behind its address, in units of 16 bytes less 1. Any
/// other form is refused.
fn alpha_plane(raw: u128, extended: u64, width: u32) -> Result<(u64, Option<[u32; 2]>), String> {
    let across = width.div_ceil(super::texture::PLANE_TILE) - 1;
    let flags = (bits(raw, 59, 1), bits(raw, 122, 4), bits(raw, 126, 2));
    let second = u128::from(extended);
    let linear = bits(raw, 4, 2) == pbe::LINEAR;
    let why = if bits(raw, 0, 4) != pbe::DIM_2D || bits(raw, 58, 1) != 0 {
        "that is not a plain 2D image".to_owned()
    } else if linear && flags != (0, 0, 0b10) {
        "that is linear with other flags than an extended word (G2053)".to_owned()
    } else if !linear && (bits(raw, 4, 2) != pbe::INTERCHANGE || flags != (1, 0, 0b10)) {
        "that is not compressed in the interchange layout".to_owned()
    } else if linear && bits(raw, 100, 4) != 0 || !linear && bits(raw, 100, 8) != 0 {
        "with more than one level".to_owned()
    } else if extended >> 52 != 0 {
        "with bits set past its second plane".to_owned()
    } else if !linear && (bits(raw, 108, 14), bits(second, 36, 16)) != (across, across) {
        format!(
            "of {width} pixels with {} and {} tiles in a row",
            bits(raw, 108, 14) + 1,
            bits(second, 36, 16) + 1
        )
    } else {
        let strides = if linear {
            let strides = [
                linear_stride(bits(raw, 104, 21))?,
                (bits(second, 36, 16) << 4) + 16,
            ];
            check_plane_strides(width, strides)?;
            Some(strides)
        } else {
            None
        };
        return Ok(((extended & ((1 << 36) - 1)) << 4, strides));
    };
    Err(format!("two planes {why} (G162)"))
}

/// The second plane of a render target of two planes of one size (G2057, card
/// #3484), mark TR, the rows of both and what they hold, whose PBE is `raw` and
/// `extended`, of `width` pixels. The fields are where the texture of the same
/// surface has them: linear, the strides, and compressed in the interchange
/// layout, the rows of [`miptree::plane_row`]. The four bits behind the second
/// plane's are those of [`texture::ycbcr`](super::texture::ycbcr): with a
/// conversion the program writes RGB and the planes take its luma and chroma.
/// Bit 185 is set here as in the textures (G84). Any other form is refused.
fn full_plane(
    raw: u128,
    extended: u64,
    width: u32,
) -> Result<(u64, Option<[u32; 2]>, YCbCr), String> {
    let layout = bits(raw, 4, 2);
    let flags = (bits(raw, 59, 1), bits(raw, 122, 4), bits(raw, 126, 2));
    let second = u128::from(extended);
    let name = |why: &str| format!("two planes of one size {why} (G2057)");
    if bits(raw, 0, 4) != pbe::DIM_2D || bits(raw, 58, 1) != 0 || bits(raw, 100, 4) != 0 {
        return Err(name("that are not a plain 2D image"));
    }
    if extended >> 56 & !(1 << 1) != 0 {
        return Err(name("with bits set past their conversion"));
    }
    let ycbcr = super::texture::ycbcr(extended >> 52 & 0xf)?;
    let strides = match (layout, flags) {
        (pbe::LINEAR, (0, 0, 0b10)) => {
            let strides = [
                linear_stride(bits(raw, 104, 21))?,
                (bits(second, 36, 16) << 4) + 16,
            ];
            (strides[0] >= width && strides[1] / 2 >= width).then_some(strides)
        }
        (pbe::INTERCHANGE, (1, 0, 0b10)) if bits(raw, 104, 4) == 0 => {
            let row = |bytes, field: u32| miptree::plane_row(width, bytes, field.into());
            row(1, bits(raw, 108, 14))
                .zip(row(2, bits(second, 36, 16)))
                .map(|(a, b)| [a, b])
        }
        _ => {
            return Err(name(
                "that are neither linear nor compressed in the interchange layout",
            ));
        }
    };
    let strides = strides.ok_or_else(|| name("whose rows do not hold their pixels"))?;
    Ok(((extended & ((1 << 36) - 1)) << 4, Some(strides), ycbcr))
}

/// The rows of the two planes of G162 in the linear layout (G2053), of `width`
/// pixels, hold their pixels.
pub(super) fn check_plane_strides(width: u32, strides: [u32; 2]) -> Result<(), String> {
    if strides[0] < width * COLOUR_BYTES as u32 || strides[1] < width {
        return Err(format!(
            "two planes with strides of {} and {} bytes for {width} pixels (G2053)",
            strides[0], strides[1]
        ));
    }
    Ok(())
}

/// The bytes of a pixel of the colour plane of G162.
const COLOUR_BYTES: usize = 4;

/// Decode the PBE of render target `index`.
pub fn decode_pbe(index: u32, bytes: &[u8; PBE_SIZE as usize]) -> Result<Target, String> {
    let raw = u128::from_le_bytes(bytes[..16].try_into().unwrap());
    let extended_word = u64::from_le_bytes(bytes[16..].try_into().unwrap());
    let name = |what: String| format!("render target {index}: {what}");
    let dimension = bits(raw, 0, 4);
    let layout = bits(raw, 4, 2);
    let channels = bits(raw, 6, 7);
    let kind = bits(raw, 13, 3);
    let swizzle = [16, 18, 20, 22].map(|start| bits(raw, start, 2));
    let image_width = bits(raw, 24, 14) + 1;
    let image_height = bits(raw, 38, 14) + 1;
    let sample_bit = bits(raw, 56, 1);
    let mipmapped = bits(raw, 58, 1) != 0;
    let compressed = bits(raw, 59, 1) != 0;
    let mode = bits(raw, 60, 2);
    let address = u64::from(bits(raw, 64, 32)) << 4 | u64::from(bits(raw, 96, 4)) << 36;
    let level = bits(raw, 100, 4);
    // A linear stride takes the bits of the levels, layers and page
    // alignment of a tiled image.
    let page_aligned_layers =
        matches!(layout, pbe::GPU | pbe::INTERCHANGE) && bits(raw, 124, 1) != 0;
    let srgb = bits(raw, 125, 1) != 0;
    let extended = bits(raw, 127, 1) != 0;
    let multisampled = match dimension {
        pbe::DIM_2D | pbe::DIM_2D_ARRAY => false,
        pbe::DIM_2D_MS | pbe::DIM_2D_ARRAY_MS => true,
        _ => {
            return Err(name(format!(
                "dimension {dimension}, which the renderer does not render"
            )));
        }
    };
    let samples = match (multisampled, sample_bit) {
        (false, 0) => 1,
        (false, _) => {
            return Err(name(format!(
                "the samples of a multisampled image on dimension {dimension}"
            )));
        }
        (true, 0) => 2,
        (true, _) => 4,
    };
    if mode != 0 {
        return Err(name(format!(
            "image mode {mode}: a sparse attachment, not written back (GZ27)"
        )));
    }
    let second = match channels {
        pbe::PLANES_XR10A8 => alpha_plane(raw, extended_word, image_width)
            .map(|(address, strides)| Some((address, strides, YCbCr::Planes))),
        pbe::PLANES_444 => full_plane(raw, extended_word, image_width).map(Some),
        _ => Ok(None),
    }
    .map_err(name)?;
    let planes = second.is_some();
    // G2057: a view of one plane of two in the interchange layout has the rows
    // of the surface, and no metadata that is read.
    let plane_row = (layout == pbe::INTERCHANGE
        && compressed
        && dimension == pbe::DIM_2D
        && !mipmapped
        && level == 0
        && miptree::is_plane_view(channels.into()))
    .then(|| {
        let bytes = if channels == pbe::R8G8 { 2 } else { 1 };
        miptree::plane_row(image_width, bytes, bits(raw, 108, 14).into())
    })
    .flatten();
    let channels = match u64::from(channels) {
        super::texture::PLANE_R8 if plane_row.is_some() && kind == pbe::UNORM && !srgb => pbe::R8,
        super::texture::PLANE_R8 => {
            return Err(name(
                "one plane of two that is not a compressed unorm image in the interchange layout (G2057)"
                    .into(),
            ));
        }
        _ => channels,
    };
    let meta = match (compressed, extended) {
        _ if planes => None,
        (false, _) => None,
        (true, true) => Some(extended_word << 4),
        (true, false) => {
            return Err(name(
                "compressed, with no acceleration buffer: not written back (GD6)".into(),
            ));
        }
    };
    let mut linear_layer_stride = 0;
    let layout_field = layout;
    let (layout, levels, layers) = match layout {
        // G2053: the rows are those of the planes, not of the target's
        // texels of four half floats, as in the interchange layout.
        pbe::LINEAR if planes => (Layout::GpuTiled, 1, 1),
        pbe::LINEAR => {
            if mipmapped {
                return Err(name("a linear image with mipmaps".into()));
            }
            // GZ31e: Mesa's Vulkan driver gives the view of a linear image
            // whose view type is an array (`pack_pbe`) the extended word
            // of a linear 2D array, its layers (`Depth (linear)`, less 1)
            // and its layer stride (`Layer stride (linear)`, less 128 and
            // in 128 bytes), whatever the dimension: a 2D end-of-tile
            // store of it is its first layer, as of a GPU-tiled one.
            let layers = if extended && meta.is_none() {
                let word = u128::from(extended_word);
                linear_layer_stride = (u64::from(bits(word, 11, 27)) << 7) + 0x80;
                bits(word, 0, 11) + 1
            } else {
                1
            };
            let stride = linear_stride(bits(raw, 104, 21)).map_err(name)?;
            (Layout::Linear { stride }, 1, layers)
        }
        // Layout 3, `Interchange`, is the GPU-tiled layout as a layout of
        // the model's own (`miptree::tiling_of`, card #2892, G22, Q3 = O1,
        // mark TR): Apple's window server renders into it, compressed,
        // with its metadata in the extended word.
        pbe::GPU | pbe::INTERCHANGE => (
            Layout::GpuTiled,
            bits(raw, 104, 4) + 1,
            bits(raw, 108, 14) + 1,
        ),
        pbe::TWIDDLED => return Err(name("the twiddled layout (GZ10)".into())),
        other => return Err(name(format!("layout {other}"))),
    };
    if (levels > 1) != mipmapped {
        return Err(name(format!(
            "{levels} levels and the mipmapped flag {mipmapped}"
        )));
    }
    if level >= levels {
        return Err(name(format!(
            "level {level} of an image of {levels} levels"
        )));
    }
    // GZ26d (R2, F3 of GZ26c): Mesa's Vulkan driver stores a render pass
    // that is not layered (a view mask of 1) through the view's
    // end-of-tile PBE, whose dimension is always 2D but whose layer count
    // is the view's (`pack_pbe`). The hardware renders one layer on a
    // dimension of one layer, from the address of the view's first layer,
    // so such a target is its first layer and its layer count is not read.
    let layers = match dimension {
        pbe::DIM_2D_ARRAY | pbe::DIM_2D_ARRAY_MS => layers,
        _ => 1,
    };
    if meta.is_some() && layout != Layout::GpuTiled {
        return Err(name("a compressed image that is not GPU-tiled".into()));
    }
    let comps = (Format::of(channels, kind, false, false).components()).min(3) as usize;
    let rgb = swizzle
        .iter()
        .take(comps)
        .enumerate()
        .all(|(i, s)| *s as usize == i);
    let bgr = comps == 3 && swizzle[..3] == [2, 1, 0];
    // An X format leaves its fourth component unnamed. `[2, 1, 0, x]` with
    // any `x` is an XRGB target, weston's default `xrgb8888` (GZ11c F8,
    // L4): its fourth byte has no channel, so what the host writes into it
    // as alpha is never read as one.
    let alpha = Format::of(channels, kind, false, false).components() < 4
        || swizzle[3] == 3
        || swizzle[3] == 0
        || bgr;
    // GZ31d C5: Vulkan's `R4G4B4A4` and `B4G4R4A4` (alpha in the low bits)
    // are Mesa's `A4B4G4R4` and `A4R4G4B4`, whose PBE puts alpha in memory
    // channel 0 and the colour channels after it, `[3, 2, 1, 0]` and
    // `[3, 0, 1, 2]`.
    let alpha_first = channels == pbe::R4G4B4A4 && matches!(swizzle, [3, 0, 1, 2] | [3, 2, 1, 0]);
    if !alpha_first && (!(rgb || bgr) || !alpha) {
        return Err(name(format!(
            "channels {channels:#x}, type {kind}, swizzle {swizzle:?}: a swizzle the renderer does not store"
        )));
    }
    let format = if alpha_first {
        Format::renderable(channels, kind, srgb, swizzle[1] == 2)
            .and_then(Format::with_alpha_first)
            .map_err(name)?
    } else {
        Format::renderable(channels, kind, srgb, bgr && !rgb).map_err(name)?
    };
    if image_width > MAX_SIZE || image_height > MAX_SIZE {
        return Err(name(format!("{image_width} by {image_height}")));
    }
    if let Layout::Linear { stride } = layout
        && (stride as usize) < image_width as usize * format.bytes()
    {
        return Err(name(format!(
            "a stride of {stride} bytes for {image_width} pixels of {} bytes",
            format.bytes()
        )));
    }
    let view = View {
        level,
        levels,
        layers,
        samples,
        base: (level != 0).then_some((image_width, image_height)),
        page_aligned_layers,
        linear_layer_stride,
        meta,
        alpha_plane: second.map(|(address, ..)| address),
        ycbcr: second.map_or(YCbCr::Planes, |(_, _, ycbcr)| ycbcr),
        plane_strides: second.and_then(|(_, strides, _)| strides),
        resolve: None,
    };
    let mut target = Target {
        index,
        format,
        layout,
        width: minify(image_width, level),
        height: minify(image_height, level),
        address,
        view,
    };
    if let Some(stride) = plane_row {
        target.layout = Layout::Linear { stride };
        target.view = View::PLAIN;
    } else if layout_field == pbe::INTERCHANGE
        && !planes
        && let Ok(tree) = target.tree()
    {
        // G240: rows where the page tiles reach past the texels.
        let shape = miptree::interchange(tree.shape);
        if shape.tiling == Tiling::Linear {
            target.layout = Layout::Linear {
                stride: shape.linear_stride,
            };
            target.view = View {
                layers: shape.layers,
                linear_layer_stride: shape.linear_layer_stride,
                ..View::PLAIN
            };
        }
    }
    target.check_size().map_err(name)?;
    if layout_field == pbe::INTERCHANGE {
        // The end of the last plane: the span of the target is that of its
        // texels of four half floats, which reaches past the two planes of
        // G162 into the memory behind them (G447).
        let end = target
            .planes()
            .iter()
            .map(|p| p.address + p.span() as u64)
            .max()
            .unwrap_or(address);
        let surface = super::interchange::Surface {
            address,
            bytes: end - address,
            sides: (image_width, image_height),
            rows: planes || target.layout != Layout::GpuTiled,
        };
        super::interchange::surface(surface, "a render target");
    } else {
        super::interchange::writer(address, layout_field.into(), "a render target");
    }
    Ok(target)
}

/// The bytes the render targets of a job take, guest spans and packed rows
/// summed, refused past [`MAX_JOB_BYTES`] (GR8).
pub fn job_bytes(targets: &[Target]) -> Result<usize, String> {
    let total: usize = targets
        .iter()
        .map(|t| t.span() + t.packed_size() + t.meta_bytes())
        .sum();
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
    let page = miptree::page_tile(bytes as u32).expect("a pixel of 1 to 64 bytes");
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

/// The mode of a solid 8 by 4 subtile by the bytes of a pixel, replicated
/// to the 8 bytes of a 16 by 16 tile (`ail_tile_mode_solid`): its colour
/// is at the start of the tile, eight copies of it (`libagx_fast_clear`).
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

impl Target {
    /// A target of one level, one layer and one sample.
    pub fn plain(
        index: u32,
        format: Format,
        layout: Layout,
        width: u32,
        height: u32,
        address: u64,
    ) -> Target {
        Target {
            index,
            format,
            layout,
            width,
            height,
            address,
            view: View::PLAIN,
        }
    }

    /// The samples of a pixel of the target in the tile.
    pub fn tile_samples(&self) -> u32 {
        self.view.resolve.unwrap_or(self.view.samples)
    }

    /// The target, an image of one sample, as what the `samples` samples of
    /// the render pass are resolved into (G445), or why it is none.
    pub fn resolving(mut self, samples: u32) -> Result<Target, String> {
        let name = |what: &str| format!("render target {}: {what} (G445)", self.index);
        if self.view.samples != 1 {
            return Err(name("a resolve into an image of several samples"));
        }
        if Mean::of(self.format).is_none() {
            return Err(name(&format!(
                "a resolve of {:?}, whose mean no run showed",
                self.format
            )));
        }
        self.view.resolve = Some(samples);
        if self.attachment().packed_size() > MAX_TARGET_BYTES {
            return Err(name("its samples pass the bytes of one target (GR8)"));
        }
        Ok(self)
    }

    /// What the render pass draws into: the target, or for one that takes a
    /// resolve an image of all the samples, which guest memory does not hold.
    pub fn attachment(&self) -> Target {
        let Some(samples) = self.view.resolve else {
            return *self;
        };
        Target {
            view: View {
                samples,
                layers: self.view.layers,
                resolve: self.view.resolve,
                ..View::PLAIN
            },
            ..*self
        }
    }

    /// The packed form of the target from that of its [`Target::attachment`]:
    /// the mean of each pixel's samples (G445, mark TR). An sRGB colour is
    /// averaged as light, not as its encoding, which is how Vulkan resolves
    /// one. The rounding of the chip is not known.
    pub fn resolved(&self, packed: &[u8]) -> Vec<u8> {
        let (Some(samples), Some(mean)) = (self.view.resolve, Mean::of(self.format)) else {
            return packed.to_vec();
        };
        let bytes = self.format.host_bytes();
        let mut out = Vec::with_capacity(packed.len() / samples as usize);
        for pixel in packed.chunks_exact(bytes * samples as usize) {
            mean.push(pixel, bytes, &mut out);
        }
        out
    }

    /// Copy the pixels of the first `layers` layers inside `extent` from one
    /// packed form of the target into another.
    pub fn copy_area(&self, from: &[u8], extent: (u32, u32), layers: u32, to: &mut [u8]) {
        let element = self.host_element();
        let row = self.width as usize * element;
        let run = extent.0.min(self.width) as usize * element;
        for z in 0..layers.min(self.view.layers) as usize {
            for y in 0..extent.1.min(self.height) as usize {
                let at = (z * self.height as usize + y) * row;
                to[at..at + run].copy_from_slice(&from[at..at + run]);
            }
        }
    }

    /// Whether the target is the one level, layer and sample of GZ5, in
    /// the layout GZ5 computes ([`tile`]).
    fn is_plain(&self) -> bool {
        self.view == View::PLAIN
    }

    /// The images in guest memory that hold the target: itself, or the two
    /// planes of G162, the colour as 32-bit words and the alpha as bytes.
    /// The layout of an interchange surface is the model's own (G22): rows
    /// as wide as the plane's tiles of 16 by 16 pixels, which lie inside
    /// the plane's texels at every size. The metadata behind them is
    /// neither read nor written: nothing but the model reads the surface.
    /// Linear planes (G2053) have the rows that the descriptor names.
    pub fn planes(&self) -> Vec<Target> {
        let Some(alpha) = self.view.alpha_plane else {
            return vec![*self];
        };
        let row = self.width.next_multiple_of(super::texture::PLANE_TILE);
        let [colour, second] = self
            .view
            .plane_strides
            .unwrap_or([row * COLOUR_BYTES as u32, row]);
        let plane = |format: Format, address, stride| {
            let layout = Layout::Linear { stride };
            Target::plain(self.index, format, layout, self.width, self.height, address)
        };
        if self.format == Format::Planes444 {
            return vec![
                plane(Format::R8Unorm, self.address, colour),
                plane(Format::R8G8Unorm, alpha, second),
            ];
        }
        vec![
            plane(Format::R32Uint, self.address, colour),
            plane(Format::R8Unorm, alpha, second),
        ]
    }

    /// The packed form of the target from those of its two planes: red,
    /// green, blue and alpha, bytes of [`Format::Planes444`] and half floats of
    /// [`Format::Bgr10A8Planes`].
    pub fn join(&self, colour: &[u8], alpha: &[u8], packed: &mut [u8]) {
        if self.format == Format::Planes444 {
            return super::sampling::join_full(colour, alpha, self.view.ycbcr, packed);
        }
        let words = colour.as_chunks::<COLOUR_BYTES>().0;
        let tables = super::xr::Tables::get();
        for ((out, word), a) in packed
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(words)
            .zip(alpha)
        {
            *out = tables.halves(*word, *a);
        }
    }

    /// The packed forms of the two planes of `packed`, the inverse of
    /// [`Target::join`].
    pub fn split(&self, packed: &[u8]) -> (Vec<u8>, Vec<u8>) {
        if self.format == Format::Planes444 {
            return super::sampling::split_full_planes(packed, self.view.ycbcr);
        }
        let texels = packed.as_chunks::<8>().0;
        let tables = super::xr::Tables::get();
        let mut colour = vec![0; texels.len() * COLOUR_BYTES];
        let mut alpha = vec![0; texels.len()];
        let words = colour.as_chunks_mut::<COLOUR_BYTES>().0;
        for ((word, a), texel) in words.iter_mut().zip(&mut alpha).zip(texels) {
            (*word, *a) = tables.planes(*texel);
        }
        (colour, alpha)
    }

    /// The bytes of one element of the image: a pixel's samples, side by
    /// side (`ail_get_block_size_B`).
    fn element(&self) -> usize {
        self.format.bytes() * self.view.samples as usize
    }

    /// The bytes of a pixel's samples in the packed form on the host.
    fn host_element(&self) -> usize {
        self.format.host_bytes() * self.view.samples as usize
    }

    /// The image's layout from the view's first layer (GZ10's
    /// `miptree.rs`): a multisampled pixel is one element of all its
    /// samples.
    pub fn tree(&self) -> Result<Miptree, String> {
        let (width, height) = self.view.base.unwrap_or((self.width, self.height));
        let tiling = match self.layout {
            Layout::Linear { .. } => Tiling::Linear,
            Layout::GpuTiled => Tiling::Gpu,
        };
        Miptree::new(Shape {
            tiling,
            element: Element::pixel(self.format.bytes() as u32),
            width,
            height,
            layers: self.view.layers,
            mipmapped: self.view.levels > 1,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: match self.layout {
                Layout::Linear { stride } => stride,
                Layout::GpuTiled => 0,
            },
            linear_layer_stride: self.view.linear_layer_stride,
            page_aligned_layers: self.view.page_aligned_layers,
            compressed: false,
            samples: self.view.samples,
        })
    }

    /// The layout whose metadata a compressed image has: the image in
    /// samples, a 4-sample pixel 2 by 2 of them and a 2-sample pixel 1 by
    /// 2 (`ail_effective_width_sa`, `ail_effective_height_sa`).
    pub fn meta_tree(&self) -> Result<Option<Miptree>, String> {
        if self.view.meta.is_none() {
            return Ok(None);
        }
        let (width, height) = self.view.base.unwrap_or((self.width, self.height));
        let (sx, sy) = self.sample_stretch();
        Miptree::new(Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(self.format.bytes() as u32),
            width: width * sx,
            height: height * sy,
            layers: self.view.layers,
            mipmapped: self.view.levels > 1,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: 0,
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: true,
            samples: 1,
        })
        .map(Some)
    }

    /// The samples of a pixel across and down, in the image's samples.
    fn sample_stretch(&self) -> (u32, u32) {
        match self.view.samples {
            4 => (2, 2),
            2 => (1, 2),
            _ => (1, 1),
        }
    }

    /// The bounds of GR8 on what the target makes the model read and
    /// allocate, and that its layout exists.
    fn check_size(&self) -> Result<(), String> {
        if !self.is_plain() {
            let tree = self.tree()?;
            if self.view.level as usize >= tree.levels.len() {
                return Err(format!(
                    "level {} of an image of {} levels",
                    self.view.level,
                    tree.levels.len()
                ));
            }
            self.meta_tree()?;
        }
        if self.span() > MAX_TARGET_BYTES
            || self.packed_size() > MAX_TARGET_BYTES
            || self.meta_bytes() > MAX_TARGET_BYTES
        {
            return Err(format!(
                "{} bytes in guest RAM and {} packed, past the {MAX_TARGET_BYTES} of one target (GR8)",
                self.span(),
                self.packed_size()
            ));
        }
        Ok(())
    }

    /// The tightly packed form of the target on the host: for each layer
    /// of the view, the rows of the level, each pixel its samples side by
    /// side. What the render pass reads back.
    pub fn packed_size(&self) -> usize {
        self.width as usize * self.height as usize * self.view.layers as usize * self.host_element()
    }

    /// The bytes of the image in guest memory, from its address.
    pub fn span(&self) -> usize {
        if !self.is_plain() {
            return self.tree().map_or(0, |t| t.size as usize);
        }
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

    /// The bytes from the address that a render pass reads and writes back
    /// (card #3010): through the last pixel of the last layer of the rendered
    /// level, and of a compressed level with metadata, as `compressed` says,
    /// through the 8 copies of the colour at the start of its last tile. The
    /// rest of [`Target::span`] is the padding of its last tiles, layers and
    /// levels, which at a side that is no multiple of a tile, such as a height
    /// of 720, holds no pixel, and which need not map behind a view of one
    /// level (F9 of GZ28l, `Miptree::through_level`, for a texture).
    pub fn reach(&self, compressed: bool) -> usize {
        let (last, element) = (self.view.layers as usize - 1, self.element());
        let stride = match self.is_plain() {
            true => 0,
            false => self.tree().map_or(0, |t| t.layer_stride as usize),
        };
        // An element's offset grows with each coordinate.
        let mut end = self.offset(self.width - 1, self.height - 1) + element;
        let with_meta = Target {
            view: View {
                meta: self.view.meta.or(compressed.then_some(0)),
                ..self.view
            },
            ..*self
        };
        if let Ok(Some(tree)) = with_meta.meta_tree()
            && let Some((_, tw, th)) = with_meta.meta_level(&tree)
        {
            let (sx, sy) = self.sample_stretch();
            let (x, y) = ((tw - 1) * (16 / sx), (th - 1) * (16 / sy));
            end = end.max(self.offset(x, y) + 8 * element);
        }
        (last * stride + end).min(self.span())
    }

    /// The offset in guest memory of pixel (`x`, `y`) of the view's first
    /// layer from the address: its first sample.
    pub fn offset(&self, x: u32, y: u32) -> usize {
        if !self.is_plain() {
            return self
                .tree()
                .map_or(0, |t| t.offset(self.view.level, 0, x, y) as usize);
        }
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

    /// Walk the rows of the rendered level, every layer: the offset of the
    /// row in the packed form, the offset in guest memory that its elements
    /// count from, and the offset of each from there, none where the row is
    /// one run of bytes. A tile's Morton order takes the bits of x and of y
    /// from different places, so the offset of an element is a part of its
    /// row and a part of its column, and the columns' parts are worked out
    /// once (card #2989).
    fn each_row(&self, mut f: impl FnMut(usize, usize, &[usize])) {
        let element = self.element();
        let row = self.width as usize * self.host_element();
        let tree = (!self.is_plain()).then(|| self.tree().expect("checked by decode_pbe"));
        // The tile, the elements that a row of tiles covers, and where the
        // level is in its layer.
        let (tile, stride, level, layer_stride) = match &tree {
            Some(tree) => {
                let l = &tree.levels[self.view.level as usize];
                (
                    l.tile,
                    l.stride_el,
                    l.offset as usize,
                    tree.layer_stride as usize,
                )
            }
            None => (tile(element, self.width, self.height), self.width, 0, 0),
        };
        let area = (tile.0 * tile.1) as usize;
        let across = stride.div_ceil(tile.0) as usize;
        let columns: Vec<usize> = match self.layout {
            Layout::Linear { .. } => Vec::new(),
            Layout::GpuTiled => (0..self.width)
                .map(|x| ((x / tile.0) as usize * area + spread(x % tile.0) as usize) * element)
                .collect(),
        };
        let mut packed = 0usize;
        for z in 0..self.view.layers as usize {
            for y in 0..self.height {
                let start = match self.layout {
                    Layout::Linear { stride } => y as usize * stride as usize,
                    Layout::GpuTiled => {
                        let inside = (spread(y % tile.1) << 1) as usize;
                        ((y / tile.1) as usize * across * area + inside) * element
                    }
                };
                f(packed, z * layer_stride + level + start, &columns);
                packed += row;
            }
        }
    }

    /// Put the packed form `packed` into `guest`, the image's span as it
    /// is in guest memory: the bytes of each pixel move, the padding and
    /// every other level stay as they were (GD6).
    pub fn store(&self, packed: &[u8], guest: &mut [u8]) {
        let element = self.element();
        let bytes = self.width as usize * self.host_element();
        let mut row = Vec::with_capacity(bytes);
        self.each_row(|p, g, columns| {
            row.clear();
            row.extend_from_slice(&packed[p..p + bytes]);
            self.format.to_guest(&mut row);
            miptree::scatter_row(element as u32, &row, columns, &mut guest[g..]);
        });
    }

    /// The packed form of the image in `guest`, its span: the inverse of
    /// [`Target::store`], for the render pass's load of the target.
    pub fn load(&self, guest: &[u8], packed: &mut [u8]) {
        let element = self.element();
        let bytes = self.width as usize * element;
        let mut row = Vec::with_capacity(bytes);
        self.each_row(|p, g, columns| {
            row.resize(bytes, 0);
            miptree::gather_row(element as u32, &guest[g..], columns, &mut row);
            self.format.to_host(&mut row);
            packed[p..p + row.len()].copy_from_slice(&row);
        });
    }

    /// Where the rows of the rendered level are, for [`Target::load_row`] and
    /// [`Target::store_row`] (card #3169).
    pub fn rows(&self) -> Rows {
        let mut rows = Rows {
            starts: Vec::with_capacity(self.height as usize * self.view.layers as usize),
            columns: Vec::new(),
            element: self.element(),
        };
        self.each_row(|_, guest, columns| {
            if rows.starts.is_empty() {
                rows.columns = columns.to_vec();
            }
            rows.starts.push(guest);
        });
        rows
    }

    /// The elements `at` of row `n` of the packed form, into `row`, from
    /// `guest`, the image's span from its byte `from` on: a part of a row of
    /// [`Target::load`].
    pub fn load_row(
        &self,
        rows: &Rows,
        n: usize,
        at: std::ops::Range<usize>,
        (from, guest): (usize, &[u8]),
        row: &mut Vec<u8>,
    ) {
        row.resize(at.len() * rows.element, 0);
        let (start, columns) = rows.part(n, at);
        miptree::gather_row(rows.element as u32, &guest[start - from..], columns, row);
        self.format.to_host(row);
    }

    /// Put `packed`, the elements `at` of row `n` of the packed form, into
    /// `guest`, the image's span from its byte `from` on: a part of a row of
    /// [`Target::store`].
    pub fn store_row(
        &self,
        rows: &Rows,
        n: usize,
        at: std::ops::Range<usize>,
        packed: &[u8],
        (from, guest): (usize, &mut [u8]),
    ) {
        let mut row = packed.to_vec();
        self.format.to_guest(&mut row);
        let (start, columns) = rows.part(n, at);
        miptree::scatter_row(
            rows.element as u32,
            &row,
            columns,
            &mut guest[start - from..],
        );
    }

    /// The bytes of the metadata of the view's layers of a compressed
    /// target, from [`View::meta`]; 0 for one that is not compressed.
    pub fn meta_bytes(&self) -> usize {
        match self.meta_tree() {
            Ok(Some(t)) => t.metadata.map_or(0, |m| m.size as usize),
            _ => 0,
        }
    }

    /// The 16 by 16 tiles of the rendered level in the metadata, if that
    /// level has metadata: its index among the levels with metadata, and
    /// its width and height in tiles.
    fn meta_level(&self, tree: &Miptree) -> Option<(usize, u32, u32)> {
        let m = tree.metadata.as_ref()?;
        let n = self.view.level as usize;
        // GZ28y: a level that is not compressed has none to read.
        m.levels
            .get(n)
            .filter(|_| n < m.compressed)
            .map(|&(_, w, h)| (n, w, h))
    }

    /// Fix up the packed form that [`Target::load`] made of a compressed
    /// target, from its metadata `meta` ([`Target::meta_bytes`] of them):
    /// a tile of the rendered level marked uncompressed, or zero as fresh
    /// metadata is, holds its texels plainly; a tile whose every subtile is
    /// solid holds one colour, eight copies of it at its start, which fill
    /// the tile. G449: a packed tile's subtiles are put to their places
    /// ([`miptree::unpack_tile`]). GZ28l (F10, the rule of GZ28j): a tile in
    /// any other mode is memory the image never wrote, whose texels Vulkan
    /// leaves undefined, so it is loaded as a plain one and counted, for the
    /// caller to log. GZ33j (C7 of GZ33c):
    /// so is a solid tile whose copies differ, which neither Mesa's clear
    /// nor the model writes: a buffer the guest's allocator gave again,
    /// whose old metadata calls the tile solid over values written since.
    /// A solid tile that lies past the image and a short metadata buffer
    /// are still refused by name. Gives the solid and the undefined tiles.
    pub fn load_meta(
        &self,
        guest: &[u8],
        meta: &[u8],
        packed: &mut [u8],
    ) -> Result<Decompressed, String> {
        let mut found = Decompressed::default();
        let Some(mtree) = self.meta_tree()? else {
            return Ok(found);
        };
        let Some((n, tw, th)) = self.meta_level(&mtree) else {
            return Ok(found);
        };
        let bytes = self.format.bytes();
        let plain = miptree::uncompressed_tile_word(bytes as u32).expect("checked by Miptree::new");
        let solid = solid_tile_word(bytes as u32).expect("checked by Miptree::new");
        let tree = self.tree()?;
        let (element, out) = (self.element(), self.host_element());
        let (sx, sy) = self.sample_stretch();
        let (pw, ph) = (16 / sx, 16 / sy);
        for z in 0..self.view.layers {
            for ty in 0..th {
                for tx in 0..tw {
                    let at = mtree
                        .metadata_offset(n, z, tx, ty)
                        .expect("a level with metadata") as usize;
                    let word = meta
                        .get(at..at + 8)
                        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
                        .ok_or_else(|| {
                            format!("render target {}: the metadata is short", self.index)
                        })?;
                    if word == 0 || word == plain {
                        continue;
                    }
                    let (x0, y0) = (tx * pw, ty * ph);
                    let from = tree.offset(self.view.level, z, x0, y0) as usize;
                    if word != solid {
                        // G449: a packed tile, its subtiles to their places.
                        let mut tile = guest
                            .get(miptree::tile_in(from, guest.len(), bytes as u32))
                            .filter(|_| self.view.samples == 1)
                            .map(<[u8]>::to_vec)
                            .unwrap_or_default();
                        if tile.is_empty() || !miptree::unpack_tile(&mut tile, word, bytes as u32) {
                            found.undefined += 1;
                            continue;
                        }
                        // The host's texel can be wider than the guest's (G461).
                        let mut pixel = Vec::with_capacity(out);
                        for y in y0..(y0 + ph).min(self.height) {
                            for x in x0..(x0 + pw).min(self.width) {
                                let to = ((z * self.height + y) * self.width + x) as usize * out;
                                let own = tree.offset(self.view.level, z, x, y) as usize - from;
                                pixel.clear();
                                pixel.extend_from_slice(&tile[own..own + bytes]);
                                self.format.to_host(&mut pixel);
                                packed[to..to + out].copy_from_slice(&pixel);
                            }
                        }
                        found.solid += 1;
                        continue;
                    }
                    let copies = guest.get(from..from + 8 * element).ok_or_else(|| {
                        format!("render target {}: a solid tile past the image", self.index)
                    })?;
                    let mut colour = copies[..bytes].to_vec();
                    if copies.chunks_exact(bytes).any(|c| c != colour) {
                        found.undefined += 1;
                        continue;
                    }
                    self.format.to_host(&mut colour);
                    for y in y0..(y0 + ph).min(self.height) {
                        for x in x0..(x0 + pw).min(self.width) {
                            let at = ((z * self.height + y) * self.width + x) as usize * out;
                            for s in packed[at..at + out].chunks_exact_mut(colour.len()) {
                                s.copy_from_slice(&colour);
                            }
                        }
                    }
                    found.solid += 1;
                }
            }
        }
        Ok(found)
    }

    /// Whether [`Target::load_meta`] would change nothing: every tile of the
    /// rendered level is marked uncompressed, or zero as fresh metadata is.
    pub fn plain_meta(&self, meta: &[u8]) -> bool {
        let Ok(Some(mtree)) = self.meta_tree() else {
            return true;
        };
        let Some((n, tw, th)) = self.meta_level(&mtree) else {
            return true;
        };
        let plain = miptree::uncompressed_tile_word(self.format.bytes() as u32)
            .expect("checked by Miptree::new")
            .to_le_bytes();
        (0..self.view.layers).all(|z| {
            (0..th).all(|ty| {
                (0..tw).all(|tx| {
                    let at = mtree
                        .metadata_offset(n, z, tx, ty)
                        .expect("a level with metadata") as usize;
                    meta.get(at..at + 8)
                        .is_some_and(|word| word == plain || word == [0; 8])
                })
            })
        })
    }

    /// Mark the tiles of the rendered level, every layer of the view,
    /// uncompressed in the metadata `meta`: the form the model stores a
    /// compressed target in (GD6), its texels in the image's layout as a
    /// tile marked so holds them. Every other level keeps its metadata.
    pub fn mark_meta(&self, meta: &mut [u8]) {
        let Ok(Some(mtree)) = self.meta_tree() else {
            return;
        };
        let Some((n, tw, th)) = self.meta_level(&mtree) else {
            return;
        };
        let word = miptree::uncompressed_tile_word(self.format.bytes() as u32)
            .expect("checked by Miptree::new")
            .to_le_bytes();
        for z in 0..self.view.layers {
            for ty in 0..th {
                for tx in 0..tw {
                    let at = mtree
                        .metadata_offset(n, z, tx, ty)
                        .expect("a level with metadata") as usize;
                    meta[at..at + 8].copy_from_slice(&word);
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

/// The PBE that Mesa's Vulkan driver writes for the end-of-tile store of
/// `target` (`pack_pbe` with `HK_DESC_USAGE_BG_EOT`), for the tests: a
/// GPU-tiled image of its view's levels, layers and samples, compressed
/// when the view names metadata.
pub fn encode_target_pbe(target: &Target) -> [u8; PBE_SIZE as usize] {
    let v = &target.view;
    let (width, height) = v.base.unwrap_or((target.width, target.height));
    let f = target.format;
    let swizzle: [u64; 4] = match (f.components(), f.bgra) {
        (1, _) => [0, 0, 0, 0],
        (2, _) => [0, 1, 0, 0],
        (3, false) => [0, 1, 2, 0],
        (3, true) => [2, 1, 0, 0],
        _ => f.pbe_swizzle().map(u64::from),
    };
    let dimension = match (v.samples > 1, v.layers > 1) {
        (false, false) => pbe::DIM_2D,
        (false, true) => pbe::DIM_2D_ARRAY,
        (true, false) => pbe::DIM_2D_MS,
        (true, true) => pbe::DIM_2D_ARRAY_MS,
    };
    let mut fields: Vec<(&str, u64)> = vec![
        ("Dimension", u64::from(dimension)),
        ("Channels", u64::from(f.channels)),
        ("Type", u64::from(f.kind)),
        ("Swizzle R", swizzle[0]),
        ("Swizzle G", swizzle[1]),
        ("Swizzle B", swizzle[2]),
        ("Swizzle A", swizzle[3]),
        ("Width", u64::from(width)),
        ("Height", u64::from(height)),
        ("Unk mipmapped", u64::from(v.levels > 1)),
        ("Buffer", target.address),
        ("Level", u64::from(v.level)),
        ("sRGB", u64::from(f.srgb)),
    ];
    match target.layout {
        Layout::Linear { stride } => {
            fields.push(("Layout", u64::from(pbe::LINEAR)));
            fields.push(("Stride", u64::from(stride - 4)));
            if v.layers > 1 || v.linear_layer_stride != 0 {
                fields.push(("Extended", 1));
                fields.push(("Depth (linear)", u64::from(v.layers)));
                let stride = target.tree().expect("a linear array").layer_stride;
                fields.push(("Layer stride (linear)", stride - 0x80));
            }
        }
        Layout::GpuTiled => {
            fields.push(("Layout", u64::from(pbe::GPU)));
            fields.push(("Levels", u64::from(v.levels)));
            fields.push(("Layers", u64::from(v.layers)));
            fields.push(("Page-aligned layers", u64::from(v.page_aligned_layers)));
        }
    }
    if v.samples == 4 {
        fields.push(("Samples", 1));
    }
    if let Some(meta) = v.meta {
        fields.push(("Compressed", 1));
        fields.push(("Extended", 1));
        fields.push(("Acceleration buffer", meta));
    }
    let bytes = by_name("PBE").pack(&fields);
    bytes.try_into().expect("a PBE is 24 bytes")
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
    pub use super::pbe::{
        FLOAT, PLANES_444, PLANES_XR10A8, R4G4B4A4, R5G5B5A1, R5G6B5, R8, R8G8, R8G8B8A8, R9G9B9E5,
        R10G10B10A2, R11G11B10, R16, R16G16, R16G16B16A16, R32, R32G32, R32G32B32A32, SINT, SNORM,
        UINT, UNORM, XR,
    };
}
