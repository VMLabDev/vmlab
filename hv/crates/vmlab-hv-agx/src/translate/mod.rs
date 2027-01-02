//! The first slices of GP-c as one translation: a straight [`Program`] of
//! the table to a SPIR-V module for the host Vulkan.
//!
//! The register file is a private array of 16-bit halves, and a 32-bit
//! operand is a pair of them read or written together, so the halves alias
//! as they do on the chip (GP-c slice 1). The uniform registers are a second
//! such array, filled from a uniform buffer (descriptor set 0, binding 0)
//! of 32-bit words, two halves each and four words to an array element,
//! before the preamble runs. The preamble
//! of a straight program is uniform across the threads of a draw, so it is
//! translated in front of the main program: every invocation computes the
//! same uniform values the firmware's single run would have.
//!
//! The instructions of the background and end-of-tile programs:
//!
//! - `mov` of a special register: `thread_in_grid_x`/`_y` are the pixel of
//!   a fragment invocation (`FragCoord`) or the invocation of a compute
//!   dispatch (`GlobalInvocationId`).
//! - `ldimm`, `mov` and `not` of registers, uniforms and immediates, and the
//!   `mov` into uniform registers of a preamble (`uniform_store`).
//! - `csel` with an integer condition.
//! - `st_tile` (GH3): a write of the colour output of the render target
//!   that its tile offset names, as float components for the normalised and
//!   float tile formats and as unsigned components for the integer ones. A
//!   sample mask other than all samples writes only when the invocation's
//!   `SampleId` is in the mask, so a multisampled program runs per sample.
//!   A mask in a register is the samples of one iteration of the loop the
//!   fast link wraps around a program shaded per sample (GZ9d): the host
//!   runs every iteration in each sample's invocation, and only the
//!   iteration of its own sample writes.
//! - `smpi` with an immediate level 0: a texel fetch (`OpImageFetch`) of
//!   the texture whose state slot it names, 2D or 2D multisampled. GZ10c
//!   takes every mode of `smpf` and `smpi` (`sample.rs`).
//! - `imgwblk` (GD6): the end-of-tile write of a render target's tile into
//!   the image of its state slot, for every sample, in a compute dispatch
//!   of one invocation per pixel.
//! - `wait` has no meaning in SPIR-V, where a fetch completes in order.
//! - `dfdx` and `dfdy` (GZ9d): `OpDPdx` and `OpDPdy`, in a fragment program
//!   only; in a program with control flow they are taken where the whole
//!   quad runs ([`flow`], GR3).
//!
//! GZ8 adds slices 2 and 3 for the programs of Mesa's GL driver:
//!
//! - [`alu`]: the integer, bit, conversion and float operations of slice 3,
//!   in both widths, with half floats, the float source modifiers and
//!   saturation;
//! - [`flow`]: the control flow of slice 2, the nesting counter `r0l` and
//!   the execution flag it gives, a loop for a backward `jmp_any`, so that
//!   the SPIR-V is structured.
//!
//! Everything else, and every operand form these instructions take that
//! Mesa's compiler does not write, is refused with the offset and the reason
//! (GD8).

mod alu;
mod arms;
mod bindless;
mod block;
mod by_register;
mod computed;
pub mod cubic;
mod flow;
mod frag;
pub mod general;
mod image;
mod kernel;
mod lines;
mod live;
mod loads;
mod memory;
mod order;
mod own_pixel;
mod places;
mod planes;
mod rects;
mod residency;
mod resume;
mod sample;
mod shared;
mod skip;
mod stack;
mod subgroup;
mod texel;
mod vertex;
mod written;

pub use bindless::{Dependence, computed_samples, computed_state_slots, dependent_keys};
pub use bindless::{
    Descriptor, DescriptorKind, HEAP_BINDING, HEAP_FIRST_HANDLE, HEAP_IMAGE_SLOT, HeapImage,
    MAX_HEAP_IMAGES, MAX_HEAP_SAMPLERS, MAX_MEMORY_TEXTURES, MEMORY_SLOT, descriptors, heap_images,
    memory_image_loads,
};
pub use by_register::{
    BoundTexture, MAX_REGISTER_SAMPLES, MAX_REGISTER_SLOTS, MAX_REGISTER_TEXTURES, in_register,
    sampler_in_register,
};
pub use computed::{
    BELOW_ZERO_KEY, CALL_KEY, CALL_MISSED, COMPUTED_LOAD_SLOT, COMPUTED_PBE_SLOT,
    COMPUTED_PUSH_BYTES, Computed, EMPTY_KEY, MAX_COMPUTED_LOADS, MAX_COMPUTED_PBES,
    MAX_TABLE_IMAGES, PROBE_BYTES, PROBE_LOST, PROBE_MISSES, PROBE_SLOTS, PROBE_SLOTS_AT,
    PROBE_TRIES, PUSH_KERNEL_LOOKUP, PUSH_KERNEL_PROBE, PUSH_LOOKUP, PUSH_PROBE, SAMPLER_KEY,
    SAMPLER_TABLE_BINDING, TABLE_BINDING, TableTag, Tag, below_zero, key_address, key_below_zero,
    key_is_pbe, key_tag, probe_slot, table_entries, tag_is_vertex, tag_place,
};
pub use flow::MEMORY_STEPS;
pub use frag::{
    CfBinding, Input, PointCoord, SLOT_POINT_COORD, SLOT_POS, SLOT_PRIMITIVE_ID, TILE_PLACE,
};
pub use kernel::{
    DRAW_STATUS_BYTES, DRAW_STATUS_CALL, DRAW_STATUS_CARRY, DRAW_STATUS_COUNT, DRAW_STATUS_LIMIT,
    DRAW_STATUS_MOST, DRAW_STATUS_POINT, DRAW_STATUS_POINT_LIMIT, DRAW_STATUS_TEXTURE,
    KERNEL_PUSH_BYTES, OVERRUN, PUSH_BUDGET, PUSH_DRAW_BUDGET, PUSH_DRAW_STATUS, PUSH_GLOBAL,
    PUSH_GROUP_BASE, PUSH_RESUME, PUSH_SAVE, PUSH_STATUS, RECORD_HEADER_WORDS, RENDER_CHUNK_SHIFT,
    RENDER_REPORT_CHUNKS, SAVED, STATUS_SAVED, STEPS_PUSH_BYTES, UNCALLED,
};
pub use kernel::{LEVEL_STATUS_BLOCK, STATUS_LEVEL, STATUS_TEXTURE, host_group};
pub use lines::{LineParts, LineStage, MAX_LINE_VIEWS, general_lines, wide_lines};
pub use memory::DEVICE_SEQUENCE;
pub use own_pixel::own_pixel;
pub use places::{Halves, Places};
pub use planes::{
    GENERAL_PUSH_BYTES, PLANES_PUSH_BYTES, PUSH_PLANES, PUSH_VIEWPORT, PlaneStage, Planes,
    flat_triangles,
};
pub use rects::{JOINT, RectStage, rectangles};
pub use residency::{
    MAX_RESIDENCY_SLOTS, RESIDENCY_CODES, RESIDENCY_HEADER, RESIDENCY_LEVELS, RESIDENCY_WORDS,
    ResidencyBlock, ResidencyLevel, cube_face, cube_gradient, encode as residency_block,
    lookup as residency_lookup,
};
pub use sample::{SAMPLER_BINDING, SECOND_SAMPLER_BINDING, Sampler};
pub use subgroup::exchange_bytes;
pub use texel::{
    AddressImage, Channel, ChannelKind, Encoding, IMAGE_WORDS, SWIZZLE_ONE, SWIZZLE_ZERO,
    TexelFormat, TexelLayout, TexelTiling,
};
pub use vertex::{
    INSTANCE_ID_HALF, KEPT_PAGES, MAX_VIEWPORTS, PAGE, PUSH_BYTES, PUSH_TABLE, PUSH_ZERO,
    TABLE_HEAD, TABLE_MARKS, TABLE_SECOND, TABLE_TOP, UVS_LIMIT, VERTEX_ID_HALF, uvs_place,
};
pub use written::{
    PUSH_WRITTEN, WRITTEN_ENTRY_BYTES, WRITTEN_FLAGS, WRITTEN_HEIGHT, WRITTEN_LAYERS, WRITTEN_SHIFT,
};

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::calls;
use crate::isa::{Instr, Kind, Op, Operand, enum_name};
use crate::program::Program;
use crate::spirv::{Id, Module, Type, num, op, u16_type, u32_type};

/// The register file: 256 halves (r0l to r127h).
const REG_HALVES: u32 = 256;
/// The binding of the uniform buffer.
pub const UNIFORM_BINDING: u32 = 0;
/// The `r0l` of a thread that a `stop` under control flow ended (GZ16b):
/// past the pops of any part Mesa writes, so the thread is never active
/// again.
const STOPPED: u16 = 0x8000;
/// The descriptor set of a vertex module's bindings (GZ7c): a draw binds a
/// vertex and a fragment module in one pipeline, each with its own uniform
/// buffer, so the vertex module's are in set 1 and every other stage's in
/// set 0.
pub const VERTEX_SET: u32 = 1;

/// The descriptor set of the bindings of a module of `stage`.
pub fn descriptor_set(stage: Stage) -> u32 {
    match stage {
        Stage::Vertex => VERTEX_SET,
        Stage::Fragment | Stage::Compute | Stage::Kernel => 0,
    }
}
/// The binding of texture state slot `ts`: `TEXTURE_BINDING + ts`.
pub const TEXTURE_BINDING: u32 = 1;
/// The binding of the tile of render target `rt`: `TILE_BINDING + rt`.
pub const TILE_BINDING: u32 = 64;
/// The binding of the input attachment of render target `rt`, which
/// `ld_tile` reads: `INPUT_ATTACHMENT_BINDING + rt`.
pub const INPUT_ATTACHMENT_BINDING: u32 = 96;
/// The binding of the depth attachment a fragment program reads to run its
/// `zs_emit`'s depth test (GZ33c, [`ZsTests`]): an input attachment with no
/// `InputAttachmentIndex`, which local read maps to the depth attachment.
pub const DEPTH_INPUT_BINDING: u32 = 104;
/// The binding of the stencil attachment it reads for the stencil test.
pub const STENCIL_INPUT_BINDING: u32 = 105;
/// The binding of the copy of render target `rt` that an `ld_tile` at an
/// explicit place of the tile reads (G86, [`TilePlace`]):
/// `TILE_COPY_BINDING + rt`, a sampled image the renderer copies from the
/// attachment before the draw.
pub const TILE_COPY_BINDING: u32 = 112;

/// G86 (card #2957), mark TR: what a fragment program that addresses the
/// tile by thread needs of its render pass. The program is drawn as one
/// rectangle a tile, reads `thread_in_threadgroup`, the pixel in its tile,
/// and loads the pixels of the tile that it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TilePlace {
    /// The width and height of a tile in pixels, each a power of two.
    pub tile: (u32, u32),
}

/// The words of the uniform buffer at [`Interface::target_words`].
pub const TARGET_WORDS: u32 = 2;

/// G2680 (card #3652): with this mask at [`Interface::probe_word`] the probe form
/// of a fragment shader runs in one quad of eight, with 0 in each. The quads that
/// run are those whose column plus three times their row has none of the bits, so
/// every eight quads of a row and of a column have one, also in a thin line.
pub const PROBE_QUADS: u32 = 7;

/// G2652 (card #3641): [`PROBE_QUADS`], but of blocks of 4 by 4 quads. The host runs
/// some 16 quads that are neighbours together, and all of them wait for the one
/// that runs: with single quads the probe took the time of a probe in every quad.
/// The bits from the ninth are the shift from a quad to its block.
pub const PROBE_BLOCKS: u32 = PROBE_QUADS | 2 << 8;

/// Where a translated program runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Stage {
    /// A background program (and a fragment shader later): one invocation
    /// per pixel, or per sample when it writes single samples.
    Fragment,
    /// An end-of-tile program: one invocation per pixel.
    Compute,
    /// A vertex shader of the GL driver, its prolog and main part linked
    /// (GZ7b): one invocation per vertex.
    Vertex,
    /// A compute kernel of a CDM launch (GZ14b): one invocation per
    /// thread, in groups of [`Bindings::local_size`].
    Kernel,
}

/// The component type of a texture, a tile or an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Class {
    Float,
    Uint,
    Sint,
}

/// The samplers and textures that the nearest filter of the host would take
/// another texel of than the M1's (G1182, card #3196): the M1 rounds the
/// coordinate times the size to a 32-bit float, and the host does not. A
/// sample through one of `samplers` of one of `textures` is moved to the
/// centre of the M1's texel ([`sample`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Nearest {
    /// The sampler state slots whose two filters are nearest, with the wrap
    /// of each axis.
    pub samplers: Vec<(u32, [Fold; 3])>,
    /// The texture slots whose view has one level, with a bit for each axis
    /// whose size is not a power of two: the product with one that is has
    /// nothing to round.
    pub textures: Vec<(u32, u8)>,
    /// The sampler state slots of nearest filters that take coordinates in
    /// texels ([`Bindings::pixel_samplers`]). Where the module divides them,
    /// the quotient of a coordinate on the border of two texels can be below
    /// it, so the module takes the centre of the texel (G2390, card #3580).
    pub pixel: Vec<u32>,
}

/// The samplers of the bicubic filter and the textures that the module can
/// sample through one ([`cubic`], G2398).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cubic {
    /// The sampler state slots whose two filters are bicubic.
    pub samplers: Vec<u32>,
    /// Those of all the bound slots, in a program that takes the number of a
    /// sampler from a register (G2470, card #3597).
    pub bound: Vec<u32>,
    /// The texture slots of 2D textures of floats or normalised values, with
    /// the range of their values.
    pub textures: Vec<(u32, cubic::Range)>,
}

/// What a sampler does with a coordinate past the edge, before the M1
/// rounds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Fold {
    /// Nothing: the texel is clamped, or is the border.
    Edge,
    Repeat,
    Mirror,
    /// Not measured on the M1, so the coordinate stays as it is.
    Unknown,
}

/// What the translation needs to know of the state a program runs with:
/// the words of GD7 that change the meaning of the code. Two equal
/// bindings of one program give the same translation, which the device's
/// cache of translated kernels keys on (GZ19b).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bindings {
    /// The component type of each texture state slot a program samples.
    pub textures: Vec<(u32, Class)>,
    /// The render target behind each tile offset that `st_tile` or
    /// `imgwblk` names.
    pub tile: Vec<(u32, u32)>,
    /// The samples per pixel of the tile and its images.
    pub samples: u32,
    /// The render targets whose format holds 32-bit floats (GZ26b3): a `st_tile`
    /// of format `i32` into one writes the bits of 32-bit floats, as Mesa
    /// stores a format whose tilebuffer form is `r32_uint` (a clear of
    /// `r32g32b32a32_float` copies the clear colour's words), so the
    /// output is the target's float class with those bits.
    pub float_targets: Vec<u32>,
    /// The render targets whose tile holds 16-bit floats (G45 of
    /// macos-m1, card #2932): a `st_tile` of format `i16` into one writes
    /// the bits of those floats, so the output is the target's float class
    /// with them. Mesa reads such a tile the same way: `load_tilebuffer`
    /// of `agx_nir_lower_tilebuffer.c` loads a format whose tilebuffer
    /// form is `r16_float` as `r16_uint` and takes each half as a float.
    pub half_targets: Vec<u32>,
    /// The render targets of the packed float format of 11, 11 and 10 bits
    /// (G2562, card #3640). The tile holds a store in the format, rounded to
    /// the nearest value and at most the largest one, as measured on an M1. A
    /// host attachment cuts the bits that do not fit, so the module rounds.
    pub packed_float_targets: Vec<u32>,
    /// The render targets of the packed unorm formats of 16 bits (G2554, card
    /// #3640). A store of a colour outside 0 to 1 leaves 0 or 1 for the next
    /// blend, as the pictures `target_b5g6r5` and `target_bgr5a1` of #3630 of
    /// an M1 show. The host attachment is of half floats, which keep such a
    /// colour, so the module holds it.
    pub packed_unorm_targets: Vec<u32>,
    /// The render targets whose format holds signed integers (GZ28e): a
    /// `st_tile` of an integer format (`i8`, `i16`, `i32`) into one writes
    /// the integers that the target holds, so the output is of the signed
    /// class, as the host's attachment of the target is. Mesa's background
    /// program clears an `rgba8i` or `rg32i` target so, and a fragment
    /// shader writes an `ivec` output so.
    pub sint_targets: Vec<u32>,
    /// The components of the format of each render target, by render
    /// target (GZ31m). A fragment program whose `st_tile`s write only some
    /// of the components of an integer target loads the target's value
    /// first, as it loads a tile it reads (`frag.rs`), so that its output
    /// holds every component and the host attachment takes all of them:
    /// lavapipe wrote every component of an integer attachment whose write
    /// mask was partial (L5 of GZ31l). A target not named here keeps the
    /// components outside the stores by the host's write mask alone.
    pub target_components: Vec<(u32, u32)>,
    /// The coefficient register bindings of a fragment program (GF15).
    pub varyings: Vec<CfBinding>,
    /// G86: the tile of the render pass, for a program that addresses it;
    /// `None` when the renderer does not know it.
    pub tile_place: Option<TilePlace>,
    /// G2755 (card #3656): the render targets that the renderer can copy before
    /// a draw that reads them: the stored ones of a pass of one layer and one
    /// sample.
    pub tile_before: Vec<u32>,
    /// The `slot` of a binding of [`Bindings::varyings`] is a UVS index,
    /// as the renderer links a draw's two shaders (GZ9b), not Mesa's
    /// `gl_varying_slot`: component `c` of the binding is the input at
    /// [`uvs_place`]`(slot + c)`, where the vertex module writes that index.
    pub uvs_varyings: bool,
    /// The UVS index of the point size of a vertex program, when it writes
    /// one: 4, after the position, in Mesa's layout (GZ7b).
    pub uvs_point_size: Option<u32>,
    /// The UVS index of the layer and viewport word of a vertex program,
    /// when it writes one (GZ26b2b): after the point size, in Mesa's
    /// layout (`enum uvs_group` of `agx_uvs.h`: position, varyings, point
    /// size, layer and viewport, clip distances). The layer is its low 16
    /// bits and the viewport its high 16; the module writes the layer to
    /// `Layer`.
    pub uvs_layer: Option<u32>,
    /// The user clip distances of a vertex program (GZ31k): the UVS index
    /// of the distance of plane 0 and the count of planes, each next
    /// plane at the next index. Mesa puts them last in the UVS (`enum
    /// uvs_group` of `agx_uvs.h`) and names planes 0 to the count less one
    /// in the Output Select (`agx_nir_lower_uvs`). The module writes them
    /// to the host's `ClipDistance`, an array of the count.
    pub uvs_clip: Option<(u32, u32)>,
    /// What the draw's `Cull` word makes of the position of a vertex
    /// program ahead of the host's clip and viewport (G51, card #2938).
    pub position: PositionForm,
    /// The size of the UVS of a vertex program, from the VDM state: the
    /// indices a `st_var` whose index is a register may write (GZ18b); 0
    /// when it is not known.
    pub uvs_outputs: u32,
    /// G464 (card #3027): the 16-bit varyings of the draw, two in a word of
    /// the UVS. Varying `k` of them is the host's output
    /// and input at [`uvs_place`]`(uvs_outputs + k)`, after every word of the
    /// UVS, because the host interpolates each as a float of its own.
    pub uvs_halves: Option<Halves>,
    /// G1181 (card #3195): the places of the words of a draw whose locations
    /// would hold two kinds of interpolation, the same in both programs;
    /// `None` for [`uvs_place`]. A word with no place here is not an output
    /// of the vertex module, as the fragment program does not read it.
    pub places: Option<Places>,
    /// G1180 (card #3183): a fragment program of a draw of triangles, which
    /// takes the planes of its varyings ([`Planes`]).
    pub planes: bool,
    /// The local size of a kernel, from its CDM launch (GF21).
    pub local_size: [u32; 3],
    /// The samplers of the job's sampler heap (GD19, GZ23): the size of
    /// the array a sampler in a register indexes; 0 when the job names no
    /// heap.
    pub heap_samplers: u32,
    /// The sampler state slots whose sampler takes unnormalised
    /// coordinates (card #2918). Such a sampler reads the base level
    /// alone, and Vulkan allows no sample at an implicit level with it: a
    /// sample at `auto_lod` through one is at level 0.
    pub pixel_samplers: Vec<u32>,
    /// The samples whose texel the module chooses as the M1 does (card
    /// #3196).
    pub nearest: Nearest,
    /// The samples that the module filters itself (G2398).
    pub cubic: Cubic,
    /// The sampler state slots the program's USC words bind, 0 to this
    /// less one (GZ24): with no heap ([`Bindings::heap_samplers`] 0), a
    /// sampler in a register is one of them, and with one a handle below
    /// [`HEAP_FIRST_HANDLE`] is (G3102). Mesa's GL driver indexes an
    /// array of up to 16 samplers so, by the bound slot (`sampler_offset`
    /// plus 1, `agx_nir_lower_texture.c`), and names no heap.
    pub bound_samplers: u32,
    /// The component type of each image a kernel writes with `imgw`, by
    /// the texture state slot of its PBE descriptor (GZ16): the type of
    /// the descriptor's format.
    pub images: Vec<(u32, Class)>,
    /// The texture state slots whose `smpi` loads read a written image:
    /// the texture slot and the PBE slot of that image (GD14). A load of
    /// such a slot reads the image's storage binding, so it sees what the
    /// kernel wrote.
    pub image_loads: Vec<(u32, u32)>,
    /// The bytes of local memory of a kernel's thread group, from its
    /// `USC Shared` word (GF22, GZ15).
    pub local_bytes: u32,
    /// The images a kernel reaches by address through a texture state slot
    /// (GZ16c, `texel.rs`): an `imgw` or an `rw` load of such a slot reads
    /// and writes the texel in guest memory, converted in the shader. In a
    /// kernel with `flush_memory_to_texture` every image through a state
    /// slot must be one. GZ16e: so is the image of an `imgw` whose PBE
    /// descriptor is from the heap, at the slot `heap_images` gives it.
    pub address_images: Vec<AddressImage>,
    /// The place and the size of each of those images are words of the uniform
    /// buffer ([`Interface::image_words`]), and their layouts here are
    /// [forms](TexelLayout::form). As constants they made a module for each
    /// image, and the host's driver takes 1 to 2 s to build a long kernel, which
    /// its cache then never had (G3020, card #3707).
    pub image_words: bool,
    /// How a texture at an offset the thread computes is taken (rungs 2
    /// and 3 of GD18, GZ24): refused, the probe form, or the real draw
    /// with its table.
    pub computed: Computed,
    /// G2395 (card #3597): the real form puts the key of a sample that
    /// misses the table into the set of its probe's buffer, which then has
    /// [`PROBE_BYTES`], as the probe form's.
    pub missed_keys: bool,
    /// GZ31z: the class of the textures that each computed sample reads,
    /// by its tag ([`key_tag`]), as the renderer found them at the keys of
    /// the probe. A sample whose tag is not here takes the class of
    /// [`Computed::Table`].
    pub table_classes: Vec<(Tag, Class)>,
    /// GZ31z: the key of each PBE descriptor that an `imgw` at an offset
    /// the program computes put in the probe's set, with the slot of its
    /// image by address in [`Bindings::address_images`] (U3 of GZ31t).
    pub computed_pbes: Vec<(u64, u32)>,
    /// GZ32g (N1 of GZ31t): the key of each texture of the table whose
    /// image the program also writes by address, with the slot of its
    /// image by address in [`Bindings::address_images`]. A load (`rw`) at
    /// a computed offset of such a key reads the texel in guest memory,
    /// so it sees the program's own stores, where the table's host copy
    /// was made before the draw.
    pub computed_loads: Vec<(u64, u32)>,
    /// #1889: a vertex or fragment shader of a draw counts the steps of its
    /// loops against a budget of the submission, as a kernel always does
    /// (#1882): a program with a loop then takes [`STEPS_PUSH_BYTES`] of
    /// push constants, and a thread past its budget leaves every loop,
    /// writes nothing more and sets the status word. Off for a background
    /// or end-of-tile program, whose push constants are the renderer's own.
    pub count_steps: bool,
    /// Card #3215: a store by address marks the page that it writes in the
    /// words that the address table names ([`TABLE_MARKS`]), so that the
    /// renderer knows which pages the module wrote.
    pub mark_writes: bool,
    /// Card #3221: the module of a submission that resumes the threads that
    /// the one before it saved (`resume.rs`). The module of a launch's first
    /// submission can save its threads and has no way back into a loop.
    pub resumes: bool,
    /// GZ18c: the imageblock of a kernel whose `USC Shared` word has an
    /// imageblock layout (`block.rs`); `None` for any other program.
    pub imageblock: Option<Imageblock>,
    /// G2561 (card #3640): the group of a kernel is a tile of a pass, as in the
    /// mip command of 13.5. Its threads are then in the order of the pixels: a
    /// quad is 2 by 2 of them and a SIMD group 8 by 4. The tile is cut into
    /// strips of 16 threads, and each strip has its SIMD groups from the top, two
    /// in a row. Measured on an M1 with tile functions of our own, for tiles of
    /// 32 by 32, 32 by 16 and 16 by 16. In any other kernel the threads count up
    /// along the rows of the group, as measured with a kernel of our own.
    pub tile_threads: bool,
    /// GZ30b, GZ30e: what a binding of [`SLOT_POINT_COORD`] reads: the
    /// host's `PointCoord` from the upper left or the lower left in a draw
    /// of points, and fixed values in any other draw ([`PointCoord`]).
    pub point_coord: PointCoord,
    /// GZ32c (V11): the texture state slots whose descriptor is a null
    /// descriptor (Mesa's `agx_set_null_texture`). A level query of one
    /// is `(0, 0)`, as robustness2 has every query of a null descriptor
    /// read 0: the host image that stands for it is of one texel, whose
    /// level of detail is that of the coordinate's derivatives, and a
    /// cube's face coordinate gives a negative one.
    pub null_textures: Vec<u32>,
    /// The host converts between a half and a 32-bit float exactly as the
    /// module asks (G2271, card #3571): it has 16-bit floats and the modes
    /// `DenormPreserve` and `RoundingModeRTE` for them. The module then has one
    /// conversion where it else has 20 to 50 integer operations, by which a
    /// host's compiler takes seconds for a long program.
    pub native_halves: bool,
    /// The host has a fused multiply-add of halves (G1613, card #3598:
    /// `shaderFmaFloat16`), and [`native_halves`](Self::native_halves) is set.
    /// A half fma is then this one operation, where it else has some 20.
    pub native_half_fma: bool,
    /// The module takes the addresses of the functions that the program calls
    /// through a register from words of the uniform buffer
    /// ([`Interface::call_words`]), not as constants (G1613, card #3598). They
    /// are other ones in each process of the guest, and a host's compiler takes
    /// seconds for such a program: so one module serves them all.
    pub call_words: bool,
    /// The sample at a computed offset of a function has a tag of its own in
    /// each copy of the function (N1 of card #3598, card #3645), where it else
    /// has that of the first copy: two calls can then sample textures of two
    /// classes. No function is in the module once.
    pub copies_apart: bool,
    /// The host can exchange values between the threads of a quad in a fragment
    /// shader. A branch that takes a derivative is then jumped over where no
    /// thread of the quad takes it (G1611, card #3598).
    pub quads: bool,
    /// G2031 (card #3522): the textures that the state slots of a draw or a
    /// kernel hold,
    /// for a program with a sample whose texture number is in a register
    /// ([`in_register`]). Empty refuses such a sample by name.
    pub bound_textures: Vec<BoundTexture>,
    /// GZ33c (R6 of GZ32r): the depth and stencil tests of the draw, for a
    /// fragment program whose `zs_emit` runs them before it writes guest
    /// memory; `None` where the draw tests neither.
    pub zs_tests: Option<ZsTests>,
    /// The values of the uniform halves the program's uniform words fill,
    /// by half, where the caller knows them: an end-of-tile program of
    /// Apple's driver of 13.5 moves its tile offset from one (card #2867,
    /// GPU YC5, stop G15), so a `mov` of known uniform halves makes its
    /// destination known. Empty elsewhere.
    pub uniform_values: Vec<(u16, u16)>,
}

impl Bindings {
    /// The location and component of the word at UVS index `index` in this
    /// draw; `None` for a word that has no place ([`Bindings::places`]).
    pub fn word_place(&self, index: u32) -> Option<(u32, u32)> {
        match &self.places {
            Some(places) => places.place(index),
            None => Some(uvs_place(index)),
        }
    }
}

/// G51 (card #2938, GPU YC17, Q17 = O1 of the operator), mark TR (HM4):
/// what bits 5 and 6 of the `Cull` word make of the position a vertex
/// program writes. Mesa's `cmdbuf.xml` names neither. PowerVR's
/// `STATE_PPP_CTRL` (`src/imagination/csbgen/rogue/ppp.xml` of Mesa) names
/// both, and the fields the two words share are at the same bits.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct PositionForm {
    /// Bit 5, `wclampen`: "the W value going into the view port transform
    /// is clamped to the WCLAMP value", the bits of that value, a float
    /// above 0. The clip comes before that transform, so a vertex with a
    /// negative w is left to the host's clip.
    pub w_clamp: Option<u32>,
    /// Bit 6, `pretransform`: "clipping and viewport transform are
    /// disabled, as the data from the USC is treated as being in screen
    /// space". The value is the side in pixels of the host viewport, whose
    /// origin is the framebuffer's: x and y are pixels, z is the depth, and
    /// w is left to the interpolation of the varyings.
    pub screen: Option<u32>,
}

/// GZ33c (R6 of GZ32r): the depth and stencil tests a draw runs, as the
/// translation of a fragment program's `zs_emit` runs them in the program.
/// On the AGX `zs_emit` runs the tests of the samples it names, and a
/// sample that fails one leaves the coverage (`sample_mask` of Mesa's
/// `agx_nir_lower_sample_mask.c`): Mesa's epilog writes a multisampled
/// spilled render target only where the coverage has the sample
/// (`store_memory` of `agx_nir_lower_tilebuffer.c`), and a thread with no
/// sample left writes nothing. The host tests after the program, which
/// cannot hold back a store to guest memory, so the program reads the
/// depth and stencil attachments by local read and tests itself; the host
/// still tests for the attachments. A compare function is Vulkan's
/// `VkCompareOp` (`Never` 0 to `Always` 7), the hardware's order too.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ZsTests {
    /// The depth test's compare function, `None` where it is off.
    pub depth: Option<u8>,
    /// The host's depth attachment is 16-bit unorm: a depth is rounded to
    /// it before the compare, as the host stores and tests it.
    pub depth_unorm16: bool,
    /// The front and the back face's stencil tests, `None` where off.
    pub stencil: Option<[StencilTest; 2]>,
}

/// One face's stencil test (GZ33c): `(reference & read_mask) compare
/// (stencil & read_mask)`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct StencilTest {
    pub compare: u8,
    pub read_mask: u8,
    pub reference: u8,
}

/// The imageblock of a kernel (GZ18c): the extent of level 0 of the view
/// of each image its `imgwblk` writes, by the state slot of the PBE
/// descriptor, in pixels.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Imageblock {
    /// The width and height of the block, at least those of the group (G2401,
    /// card #3597).
    pub size: [u32; 2],
    /// The width and height of each image that the kernel writes, by its slot.
    /// With [`Bindings::image_words`] those of an image by address are not read.
    pub extents: Vec<(u32, [u32; 2])>,
    /// G2059 (card #3484), mark TR: the slots of the levels after 0 of an
    /// image whose `imgwblk` names a level, level 1 first. Each has its
    /// extent above and its image in [`Bindings::address_images`].
    pub levels: Vec<(u32, Vec<u32>)>,
}

/// A colour output of a fragment program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub rt: u32,
    pub location: u32,
    pub class: Class,
    /// The components the program writes into the render target, bit `c`
    /// for component `c` (GZ31i): those of its `st_tile`s' masks, or all
    /// four when it reads the tile, whose output then holds the whole
    /// tile. A `st_tile` keeps the channels outside its mask in the tile,
    /// so the host attachment takes only these, and a component the
    /// program neither loads nor stores keeps what the attachment held.
    pub mask: u32,
}

/// An image of the module: a sampled texture, a tile or a written image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    /// The texture state slot, or the render target of a tile.
    pub slot: u32,
    pub binding: u32,
    pub class: Class,
    pub ms: bool,
    /// The SPIR-V `Dim` of the image, whether it is arrayed, and whether it
    /// is the depth image of a comparison.
    pub dim: u32,
    pub arrayed: bool,
    pub depth: bool,
}

/// The interface of a translated module: how to bind it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Interface {
    /// The 16-bit halves of the uniform buffer the module reads.
    pub uniform_halves: u32,
    pub outputs: Vec<Output>,
    pub textures: Vec<Image>,
    /// The sampler states the samples of the textures take.
    pub samplers: Vec<Sampler>,
    pub tiles: Vec<Image>,
    pub images: Vec<Image>,
    /// The scalar varyings a fragment program reads.
    pub inputs: Vec<Input>,
    /// G1180: the planes of the varyings that a fragment program reads,
    /// which [`flat_triangles`] gives it; `None` for none.
    pub planes: Option<Planes>,
    /// The input attachments `ld_tile` reads, by render target.
    pub attachments: Vec<Image>,
    /// The descriptors the program takes from memory (GZ23): each fills a
    /// texture or sampler slot of [`Interface::textures`] and
    /// [`Interface::samplers`], or the slot of a texture in the memory
    /// form ([`MEMORY_SLOT`]).
    pub descriptors: Vec<Descriptor>,
    /// G71 (card #2944): the slots of the textures a kernel samples with
    /// `rw`, which marks an image that kernels write too, and that a thread
    /// can reach after it wrote an image. The renderer samples a copy taken
    /// before the launch, so it refuses one of them that the launch itself
    /// writes. A sample that is before every write of its thread is not
    /// here: no public source orders it after the write of another thread
    /// that no barrier puts before it.
    pub rw_samples: Vec<u32>,
    /// The size of the array of the sampler heap at [`HEAP_BINDING`] the
    /// module declares; 0 when it declares none.
    pub heap_samplers: u32,
    /// The elements of that array behind those of the job's heap: the first
    /// sampler state slots that the program's words bind, element
    /// `heap_samplers + i` slot `i` (G3102).
    pub heap_slots: u32,
    /// The array at [`HEAP_BINDING`] holds the bound sampler state slots,
    /// element `i` slot `i`, not the job's heap (GZ24,
    /// [`Bindings::bound_samplers`]).
    pub heap_bound: bool,
    /// The elements of that array whose sampler is bicubic: the module takes
    /// the texels of such a sample itself, each at its centre (G2470).
    pub heap_cubic: Vec<u32>,
    /// The tags of the computed samples that such a sampler can filter: the
    /// draw gives the range of each texture of its table ([`cubic::Range`],
    /// card #3638).
    pub cubic_tags: Vec<Tag>,
    /// A sample whose sampler is an element of that array, which a register
    /// chooses, is of a view that is not a plain 2D one (N1 of #2944): the
    /// host allows no sampler of unnormalised coordinates there.
    pub heap_other_views: bool,
    /// A sample of the program has a reference to compare with (G2270):
    /// without one, no sampler of an array compares.
    pub compares: bool,
    /// The size of the array of the table of computed textures at
    /// [`TABLE_BINDING`] (GZ24); 0 when the module declares none.
    pub table_images: u32,
    /// The image type of every element of that table, its binding
    /// [`TABLE_BINDING`] (GZ24); `None` when the module declares none.
    /// GZ31z: the image type of the first array the module declares,
    /// which the blank element of a table with no texture takes.
    pub table_image: Option<Image>,
    /// GZ31z: the image type each computed sample takes the elements of
    /// its keys as, by its tag: the module declares one array of each
    /// image type at [`TABLE_BINDING`], all of [`Interface::table_images`]
    /// elements, so a table holds textures of several classes and types.
    pub table_tags: Vec<TableTag>,
    /// The size of the array of the table's samplers at
    /// [`SAMPLER_TABLE_BINDING`] (GZ28v); 0 when the module declares none.
    pub table_samplers: u32,
    /// A sample whose sampler is an element of that array is of a view that
    /// is not a plain 2D one (N1 of #2944), as
    /// [`Interface::heap_other_views`].
    pub table_sampler_other_views: bool,
    /// The module has samples at a computed offset: its push constants
    /// are [`COMPUTED_PUSH_BYTES`], with the table's keys and the probe's
    /// buffer, and a draw of it runs the probe first (GZ24).
    pub computed: bool,
    /// GZ28c: a sample that is not a gather takes a texel offset the
    /// program computes (`Offset`, as Mesa writes it for a Vulkan program
    /// of `maintenance8`): the host needs `VK_KHR_maintenance8` and
    /// `shaderImageGatherExtended`. A fetch adds such an offset to its
    /// coordinate instead, and needs neither.
    pub sample_offsets: bool,
    /// G2559 (card #3640): the threads of a subgroup can each name another
    /// element of the array of samplers: the host needs
    /// `shaderSampledImageArrayNonUniformIndexing`.
    pub sampler_per_thread: bool,
    /// G377: a fragment module swaps values in its quad: the host needs the
    /// quad operations of a subgroup in the fragment stage.
    pub quad_swaps: bool,
    /// #1889: the module counts the steps of its loops: its push constants
    /// are [`STEPS_PUSH_BYTES`], with the budget at [`PUSH_DRAW_BUDGET`]
    /// and the status word's address at [`PUSH_DRAW_STATUS`], and a draw
    /// of it needs stores in its stage on the host.
    pub counts_steps: bool,
    /// A vertex program stores to guest memory (GZ18b): the rasterization
    /// shader of a geometry shader in Mesa writes the transform feedback
    /// (`create_gs_rast_shader`), so a draw of it needs
    /// `vertexPipelineStoresAndAtomics` on the host. GZ26b3: a fragment
    /// program stores so too, the image of a spilled render target, which
    /// needs `fragmentStoresAndAtomics`.
    pub stores: bool,
    /// G2395 (card #3597): a store, an atomic or an image by address is what
    /// made [`stores`](Self::stores), and not a memory barrier alone, which
    /// leaves guest memory as it is: a pass of it may run again.
    pub writes: bool,
    /// The residency block of each texture slot the program samples in the
    /// sparse form (GZ27b, `residency.rs`): [`RESIDENCY_WORDS`] words of
    /// the uniform buffer from `word`, after the uniform registers, which
    /// the renderer fills; the buffer is that much longer.
    pub residency: Vec<ResidencyBlock>,
    /// The first word of the uniform buffer that holds the address of a
    /// function called through a register, after the residency blocks, and how
    /// many there are ([`Bindings::call_words`]): the renderer writes the
    /// functions that the program was made with, in their order.
    pub call_words: Option<(u32, u32)>,
    /// G2712 (card #3652): the first of the words after those, and how many
    /// there are, that hold the numbers of [`calls::load_offsets`] in their
    /// order, for a program with [`Bindings::call_words`].
    pub load_words: Option<(u32, u32)>,
    /// The first of the [`TARGET_WORDS`] words of the uniform buffer, after
    /// those, that hold the last column and the last row of the render
    /// targets, for a program that loads at a place of its tile (G86). A tile
    /// at the right or bottom edge reaches past them, and what it holds there
    /// is in no source, so a load there gives the nearest pixel of the target.
    /// G2710 (card #3652): not constants, as the host takes seconds to build a
    /// long module, and the guest draws with one at many sizes.
    pub target_words: Option<u32>,
    /// The first of the [`IMAGE_WORDS`] words of each of
    /// [`Bindings::address_images`], after those: [`TexelLayout::words`].
    pub image_words: Option<u32>,
    /// The word of the uniform buffer, after those, with the [mask of the
    /// quads](PROBE_QUADS), or of [the blocks](PROBE_BLOCKS), that the probe form
    /// of a fragment shader runs.
    pub probe_word: Option<u32>,
    /// The uniform halves that an image load takes as its level (#1890):
    /// Mesa's compiler can put the level 0 of a load of a storage image in
    /// a uniform half that the word list fills and that the program does
    /// not write. The translation reads the image at its one level, so the
    /// renderer checks that each of these halves holds 0, and refuses the
    /// launch by name when one does not.
    pub zero_levels: Vec<u16>,
    pub writes_sample_mask: bool,
    pub writes_depth: bool,
    pub writes_stencil: bool,
    /// The translation read [`Bindings::tile_place`], or
    /// [`Bindings::zs_tests`] (G2674, card #3645). It is the same for whatever
    /// values of those that it did not read.
    pub reads_tile_place: bool,
    pub reads_zs_tests: bool,
    /// GZ33c: the program reads the depth attachment at
    /// [`DEPTH_INPUT_BINDING`] and the stencil attachment at
    /// [`STENCIL_INPUT_BINDING`] by local read, for its tests
    /// ([`ZsTests`]).
    pub depth_input: bool,
    pub stencil_input: bool,
    /// G86: the copy of each render target that the program reads at an
    /// explicit place of the tile, its binding [`TILE_COPY_BINDING`]` + rt`.
    pub tile_copies: Vec<Image>,
    /// The UVS indices of the user varyings a vertex program writes, each
    /// a scalar output at [`Bindings::word_place`] of it (GZ9b).
    pub varyings: Vec<u32>,
    /// A vertex program writes `Position`, and `PointSize`.
    pub writes_position: bool,
    pub writes_point_size: bool,
    /// N3 of GZ33o (#2254): a vertex program of a draw that writes
    /// `PointSize` checks it against the host's largest point: its push
    /// constants are [`STEPS_PUSH_BYTES`], with the status word's address
    /// at [`PUSH_DRAW_STATUS`] (0 for no check), and a size past the limit
    /// at [`DRAW_STATUS_POINT_LIMIT`] raises [`DRAW_STATUS_POINT`]. The
    /// check stores, so it needs `vertexPipelineStoresAndAtomics`.
    pub checks_point_size: bool,
    /// G2031 (card #3522): a program of a draw takes the number of a texture
    /// from a register: its push constants are [`STEPS_PUSH_BYTES`], with the
    /// status word's address at [`PUSH_DRAW_STATUS`], and a thread whose
    /// number names no texture of the sample's kind sets
    /// [`DRAW_STATUS_TEXTURE`]. That is a store, so it needs the
    /// `StoresAndAtomics` feature of its stage.
    pub checks_textures: bool,
    /// G2210 (card #3571): a fragment program that calls functions through a
    /// register: its push constants are [`STEPS_PUSH_BYTES`], and a thread that
    /// calls a function which the program was not made with sets
    /// [`DRAW_STATUS_CALL`], as for [`Interface::checks_textures`].
    pub checks_calls: bool,
    /// A vertex program writes `Layer` (GZ26b2b), a fragment program reads
    /// it: the host's `shaderOutputLayer`, through
    /// `SPV_EXT_shader_viewport_index_layer`.
    pub layer: bool,
    /// GZ34d: where a vertex program that writes the layer and the
    /// viewport writes them again as one float, `layer * 16 + viewport`
    /// (location, component: the UVS place of the word), for the geometry
    /// shader of wide lines in parts ([`super::LineStage::layer`]).
    pub layer_varying: Option<(u32, u32)>,
    /// The clip distances a vertex program writes to `ClipDistance`
    /// (GZ31k): the size of the array, 0 for none. It needs the host's
    /// `shaderClipDistance` and as many `maxClipDistances`.
    pub clip_distances: u32,
    /// A fragment program reads `PrimitiveId` (GZ30e: coefficient source
    /// 3, [`SLOT_PRIMITIVE_ID`]): the `Geometry` capability, which needs
    /// the host's `geometryShader`.
    pub primitive_id: bool,
    /// The bytes of push constants a module that reads guest memory takes:
    /// the address table's device address and that of sixteen zero bytes
    /// ([`PUSH_TABLE`], [`PUSH_ZERO`]); 0 for one that reads none. A kernel
    /// always takes [`KERNEL_PUSH_BYTES`]: the two and its global size
    /// ([`PUSH_GLOBAL`]).
    pub push_bytes: u32,
    /// The bytes of work group memory of the hidden array of GD13, beside
    /// the kernel's own local memory: 0 for a kernel without a subgroup
    /// instruction (GZ17).
    pub exchange_bytes: u32,
    /// The barriers of GD25 the translation put before an access to memory,
    /// for the order of a SIMD group in a kernel of 2 to 32 threads
    /// (GZ17d): 0 for every other program.
    pub order_barriers: u32,
    /// #1912: the bytes of a thread's record in the save area of a kernel
    /// whose threads save themselves past their budget and resume in the
    /// next submission ([`PUSH_SAVE`], `resume.rs`); 0 for every other
    /// program, whose threads are refused past their budget.
    pub resume_bytes: u32,
    /// Card #3010: the PBE slots of the storage images whose every store the
    /// kernel records by its row, in the order of their entries in the table
    /// at [`PUSH_WRITTEN`] (`written.rs`).
    pub recorded: Vec<u32>,
}

/// A translated program.
#[derive(Clone, Debug)]
pub struct Translation {
    pub stage: Stage,
    pub spirv: Vec<u32>,
    pub interface: Interface,
}

/// Why a program is outside what the translation takes.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{part} offset {offset:#x}: {op}: {why}")]
pub struct TranslateError {
    pub part: &'static str,
    pub offset: usize,
    pub op: &'static str,
    pub why: String,
}

/// Translate `program` for `stage`.
pub fn translate(
    program: &Program,
    stage: Stage,
    bindings: &Bindings,
) -> Result<Translation, TranslateError> {
    // G2120: a refusal in the form with each function once can come from
    // that form alone, which knows fewer constants.
    let shared = (!bindings.copies_apart && !shared::copies(&program.main).is_empty())
        .then(|| translate_as(program, stage, bindings, true, true).ok());
    match shared.flatten() {
        Some(t) => Ok(t),
        None => translate_as(program, stage, bindings, false, true),
    }
}

/// Whether `program` has the code of a function more than once, so that
/// [`Bindings::copies_apart`] changes the tags of its samples.
pub fn has_copies(program: &Program) -> bool {
    !shared::first_places(&program.main).is_empty()
}

/// [`translate`] with the code of a function at each of its calls, and with
/// every thread going through every branch, for a test that compares the two
/// forms.
#[cfg(test)]
pub(crate) fn translate_every_copy(
    program: &Program,
    stage: Stage,
    bindings: &Bindings,
) -> Result<Translation, TranslateError> {
    translate_as(program, stage, bindings, false, false)
}

/// The uniform halves that `program` names, from the first one on, at least two.
fn uniform_halves(program: &Program) -> u32 {
    let mut uniform_halves = 2;
    for ins in program.preamble.iter().flatten().chain(&program.main) {
        for o in ins.dests.iter().chain(&ins.srcs) {
            if o.kind == Kind::Uniform
                && let Some(last) = o.halves().last()
            {
                uniform_halves = uniform_halves.max((u32::from(last) + 2) & !1);
            }
        }
    }
    uniform_halves
}

/// The translation, with each function of much code in the module once
/// (`share`, [`shared`]) or in the place of each call, and with the branches that
/// no thread takes jumped over (`skip`, [`skip`]).
fn translate_as(
    program: &Program,
    stage: Stage,
    bindings: &Bindings,
    share: bool,
    skip: bool,
) -> Result<Translation, TranslateError> {
    let uniform_halves = uniform_halves(program);
    if bindings.uvs_varyings
        && let Some(b) = bindings.varyings.iter().find(|b| {
            b.slot != SLOT_POS
                && b.slot != SLOT_POINT_COORD
                && b.slot != SLOT_PRIMITIVE_ID
                && b.slot + b.offset + b.count > UVS_LIMIT
        })
    {
        return Err(TranslateError {
            part: "main",
            offset: 0,
            op: "iter",
            why: format!(
                "a coefficient binding of UVS index {} and {} components, past the {UVS_LIMIT} the host's locations hold",
                b.slot + b.offset,
                b.count
            ),
        });
    }
    let found = bindless::find(program)?;
    let sparse = residency_slots(program, &found, bindings)?;
    let called = match bindings.call_words {
        true => calls::call_words(&program.main),
        false => 0,
    };
    let offsets = match bindings.call_words {
        true => calls::load_offsets(&program.main),
        false => Vec::new(),
    };
    let placed = stage == Stage::Fragment && program.main.iter().any(frag::names_a_place);
    let probe = stage == Stage::Fragment && bindings.computed == Computed::Probe;
    let images = match bindings.image_words {
        true => bindings.address_images.len() as u32,
        false => 0,
    };
    let own = OwnWords {
        images,
        called,
        offsets: offsets.len() as u32,
        placed,
        probe,
    };
    let mut t = Tx::new(stage, bindings, uniform_halves, &sparse, own);
    t.load_offsets = offsets.into_iter().map(|(at, _)| at).collect();
    t.group = subgroup::group(program, stage)?;
    t.stack_words = stack::stack_words(program);
    t.share = share;
    t.skip = skip && stage == Stage::Fragment;
    t.written_uniforms = program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .flat_map(|ins| ins.dests.iter())
        .filter(|o| o.kind == Kind::Uniform)
        .flat_map(|o| o.halves())
        .collect();
    if bindings.computed == Computed::Refused
        && let Some((part, offset, op)) = found.first_computed()
    {
        let why = if part == "main" {
            "a texture at an offset the thread computes, and the draw ran no probe (rung 2 of GD18, GZ24)"
        } else if matches!(op, "smpf" | "smpi") {
            "a texture at an offset that the preamble computes, and the draw ran no probe (rung 2 of GD18, GZ31s)"
        } else {
            "a descriptor offset that the preamble computes, and the draw ran no probe (rung 2 of GD18, GZ28v)"
        };
        return Err(TranslateError {
            part,
            offset,
            op,
            why: why.into(),
        });
    }
    t.iface.computed = found.has_computed();
    t.iface.descriptors = found.descriptors.clone();
    t.memory = found.memory.clone();
    if found.has_computed() && !bindings.copies_apart {
        t.first_places = shared::first_places(&program.main);
    }
    t.found = found;
    if stage == Stage::Kernel {
        t.ks.late_samples = flow::late_samples(program);
    }
    t.by_address = program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .any(|ins| ins.op == Op::FlushMemoryToTexture);
    // GZ33t (K8 of GZ33n): the loads by address of a fragment shader with
    // a memory barrier are `Volatile`, as a kernel's are (GZ13's F1), so
    // that a host that keeps a load in a cache of its own reads another
    // invocation's store after the barrier.
    t.volatile_loads = stage == Stage::Fragment
        && program
            .preamble
            .iter()
            .flatten()
            .chain(&program.main)
            .any(|ins| memory::is_memory_barrier(ins.op));
    // #1889: a draw's shader with a loop counts its steps, as a kernel's
    // thread does.
    t.draw_steps = bindings.count_steps
        && matches!(stage, Stage::Vertex | Stage::Fragment)
        && flow::has_loop(program);
    t.iface.counts_steps = t.draw_steps;
    // G2031: a probe loads zero at a computed offset, so a number in it need
    // not be the draw's, and only the real form checks it.
    t.texture_check = bindings.count_steps
        && matches!(stage, Stage::Vertex | Stage::Fragment)
        && bindings.computed != Computed::Probe
        && by_register::in_register(program);
    t.iface.checks_textures = t.texture_check;
    // G2559: a kernel's status word is in its push constants anyway.
    t.texture_check |= stage == Stage::Kernel
        && bindings.computed != Computed::Probe
        && by_register::in_register(program);
    // G2210: the functions of a draw are found by its probe, and the real form
    // checks that a thread calls no other.
    let calls = stage == Stage::Fragment && calls::by_register(&program.main);
    t.call_check = bindings.count_steps && calls && bindings.computed != Computed::Probe;
    t.iface.checks_calls = t.call_check;
    if t.call_check {
        t.called = calls::call_addresses(&program.main);
    }
    t.names_calls = calls && bindings.computed == Computed::Probe;
    t.iface.computed |= t.names_calls;
    t.mark_writes = bindings.mark_writes;
    if flow::has_control_flow(program) {
        // The flag of the thread's execution, which the control flow
        // instructions compute from `r0l`.
        t.exec = Some(t.m.variable(num::SC_PRIVATE, &Type::Bool));
    }
    t.note_keys(&program.main);
    t.leave_out_quads();
    if stage == Stage::Fragment {
        // Slice 4's work at the start of the module, ahead of any control
        // flow: the coefficients of `ldcf`, the tiles `ld_tile` reads, and
        // the starting values of the outputs of `sample_mask` and `zs_emit`.
        t.ldcf_prologue(&program.main)?;
        t.tile_prologue(&program.main)?;
        t.output_prologue(&program.main)?;
    }
    if stage == Stage::Vertex {
        // The outputs of `st_var`; the vertex and instance numbers follow
        // the preamble.
        t.vertex_output_prologue(&program.main);
        // N3 of GZ33o (#2254): a draw's vertex shader that writes the
        // point size checks it against the host's largest point. The push
        // constants are not made yet, so they take the layout it needs.
        debug_assert!(t.vs.push.is_none());
        t.point_check = bindings.count_steps && t.vs.point_size.is_some();
        t.iface.checks_point_size = t.point_check;
    }
    if stage == Stage::Kernel {
        // GX13: the two barriers Mesa names unknown only in its sequence.
        for (code, part) in [
            (program.preamble.as_deref(), "preamble"),
            (Some(&program.main[..]), "main"),
        ] {
            if let Some(i) = code.and_then(memory::stray_unknown_barrier) {
                return Err(outside(
                    i,
                    part,
                    "an unknown barrier outside the sequence Mesa writes for a device-wide memory barrier (GX13)",
                ));
            }
        }
        // GD25: the barriers that give the order of a SIMD group.
        t.order = order::order(program, stage, bindings)?;
        t.iface.order_barriers = t.order.len() as u32;
        // The guard of the global size, ahead of everything: a flag where
        // the kernel has a barrier (GZ15), an exchange (GZ17, GD13) or a
        // barrier of GD25 (GZ17d).
        let group =
            memory::has_barrier(program) || subgroup::has_exchange(program) || !t.order.is_empty();
        t.kernel_guard(group);
        // #1912: a kernel whose threads are independent and whose main part
        // loops saves a thread past its budget and resumes it in the next
        // submission (`resume.rs`).
        if !group && t.exec.is_some() && flow::part_has_loop(&program.main) {
            t.resume_prologue();
        }
    }
    if let Some(pre) = &program.preamble {
        t.part(pre, "preamble")?;
    }
    if stage == Stage::Vertex {
        // GZ18b: the preamble runs on the chip once for the draw, with
        // registers of its own; the main program starts with the vertex
        // and instance numbers in `r5` and `r6` whatever it left there.
        t.vertex_prologue();
    }
    t.part(&program.main, "main")?;
    t.put_noted_keys();
    if stage == Stage::Vertex {
        t.position_form();
    }
    if let (true, Some(size)) = (t.point_check, t.vs.point_size) {
        t.point_size_check(size);
    }
    // #1912: local memory and imageblocks are the group's, which a later
    // submission does not see as the group left them: such a kernel gets no
    // save area, and its threads are refused as before. So does a kernel
    // with a stack (GZ28f): the record holds no stack.
    if t.ks.resume.is_some() && t.ks.local.is_none() && t.ks.blocks.is_empty() && t.stack.is_none()
    {
        t.iface.resume_bytes = resume::record_bytes(t.iface.uniform_halves);
    }
    Ok(t.finish())
}

/// The texture slots that the program samples in the sparse form, in the
/// order of their first sample (GZ27b); a texture at a computed offset is
/// left to `sample.rs` to refuse. GZ33f: a load of an image the device
/// names by address or as a storage image of its own (`image.rs`) reads
/// no block: its code is resident (`Tx::put_loaded`), and its slot is no
/// sampled texture that the device could make a block of.
fn residency_slots(
    program: &Program,
    found: &bindless::Found,
    bindings: &Bindings,
) -> Result<Vec<u32>, TranslateError> {
    let mut slots = Vec::new();
    let parts = [
        (program.preamble.as_deref(), true, "preamble"),
        (Some(&program.main[..]), false, "main"),
    ];
    for (part, pre, name) in parts {
        for ins in part.into_iter().flatten() {
            if !matches!(ins.op, Op::Smpf | Op::Smpi) || ins.modifier("sparse") != Some(1) {
                continue;
            }
            let (heap, texture) = (ins.srcs[0], ins.srcs[1]);
            let slot = match (heap.kind, texture.kind) {
                (Kind::None, Kind::Ts) => texture.value as u32,
                (Kind::Uniform, Kind::Reg) => match found.memory.get(&(pre, ins.offset)) {
                    Some(&s) => s,
                    None => continue,
                },
                _ => continue,
            };
            let storage = bindings.address_images.iter().any(|a| a.slot == slot)
                || (ins.modifier("rw") == Some(1)
                    && bindings.image_loads.iter().any(|(ts, _)| *ts == slot));
            if storage {
                continue;
            }
            if !slots.contains(&slot) {
                if slots.len() == residency::MAX_RESIDENCY_SLOTS {
                    return Err(outside(
                        ins,
                        name,
                        format!(
                            "more than {} textures sampled in the sparse form (GR8)",
                            residency::MAX_RESIDENCY_SLOTS
                        ),
                    ));
                }
                slots.push(slot);
            }
        }
    }
    Ok(slots)
}

struct Tx<'a> {
    m: Module,
    /// The uniform buffer, and the first word of the residency block of
    /// each texture slot sampled in the sparse form (GZ27b).
    ubo: Id,
    residency: HashMap<u32, u32>,
    stage: Stage,
    /// The SIMD group of the program's threads, chosen before translation
    /// ("GX15 narrowed", [`subgroup::group`]).
    group: Option<subgroup::Group>,
    bindings: &'a Bindings,
    regs: Id,
    unis: Id,
    interface: Vec<Id>,
    frag_coord: Option<Id>,
    /// The fragment program's `Layer` input (GZ26b2b).
    layer_in: Option<Id>,
    /// The fragment program's `HelperInvocation` input (GZ28).
    helper_in: Option<Id>,
    /// The fragment program's `FrontFacing` input (GZ28e).
    front_in: Option<Id>,
    sample_id: Option<Id>,
    invocation: Option<Id>,
    outputs: HashMap<u32, (Id, Class)>,
    /// The variable and image type of each texture slot (GZ10c).
    textures: HashMap<u32, (Id, Type)>,
    /// The variable of each sampler, by its state slot and whether the module
    /// divides the coordinates of its samples (G2274).
    samplers: HashMap<(u32, bool), Id>,
    /// The array of the sampler heap, when a sample takes one (GZ23).
    heap: Option<Id>,
    /// The arrays of the table of computed textures, one of each image
    /// type (GZ24, GZ31z).
    table: Vec<(Type, Id)>,
    /// The array of the table's samplers (GZ28v).
    sampler_table: Option<Id>,
    /// The key that each state store at a computed offset kept, by
    /// whether a sampler and its slot (GZ28v).
    slot_keys: HashMap<(bool, u32), Id>,
    /// The slot of each sample in the memory form, by its part (whether
    /// the preamble) and offset (GZ23).
    memory: HashMap<(bool, usize), u32>,
    /// The part being translated is the preamble, and the offset of the
    /// instruction being translated.
    in_preamble: bool,
    current: usize,
    /// The constants of straight code ([`bindless`]), which outlive the
    /// translation's own record of known halves across control flow.
    found: bindless::Found,
    tiles: HashMap<u32, (Id, Class, bool)>,
    images: HashMap<u32, (Id, Class, bool)>,
    /// The storage image of each PBE slot a kernel writes or loads, and
    /// its type (GZ16).
    storage: HashMap<u32, (Id, Type)>,
    /// The kernel holds `flush_memory_to_texture`, the mark of an image
    /// atomic (GF25): its images are bytes of guest memory, which the
    /// atomics reach by address (GD14, GZ16b).
    by_address: bool,
    /// GZ33t: a fragment shader with a memory barrier reads memory by
    /// address with `Volatile` loads, as a kernel does (GZ13's F1).
    volatile_loads: bool,
    /// The offset of the last instruction of the structured part being
    /// translated: its `stop` ends the part, not a thread.
    part_end: Option<usize>,
    /// The functions of the main part are in the module once ([`shared`]),
    /// and the bytes from the copy that is translated to each other copy.
    share: bool,
    /// Branches that no thread takes are jumped over ([`skip`]).
    skip: bool,
    copies: Vec<usize>,
    /// The offset of a sample of a called function in the first copy of it
    /// ([`shared::first_places`]).
    first_places: HashMap<usize, usize>,
    /// The 32-bit values of register and uniform pairs (`true` for a
    /// register), by their first half, and the block of the module in which
    /// each is defined ([`Tx::settle`]).
    pairs: HashMap<(bool, u16), (Id, u32)>,
    /// Register halves whose value the translation knows.
    known: HashMap<u16, u16>,
    /// The uniform halves an instruction of the program writes.
    written_uniforms: HashSet<u16>,
    /// The execution flag of a program with control flow.
    exec: Option<Id>,
    /// The loops around the instruction being translated (#1882).
    loops: u32,
    /// The `if`s around the instruction outside a loop (GZ28): `Some(0)`
    /// where every thread that runs is active, `None` once a control flow
    /// instruction leaves the count unknown.
    ifs: Option<u32>,
    /// The `if`s whose `pop_exec` is still to come, the innermost last: the
    /// value of `r0l` before each and its nest, while nothing else has
    /// changed `r0l` since (card #3180, [`Tx::count_back`]).
    counts: Vec<(Id, u32)>,
    /// A vertex or fragment shader of a draw whose loops count their steps
    /// (#1889, [`Bindings::count_steps`]): its push constants are
    /// [`STEPS_PUSH_BYTES`].
    draw_steps: bool,
    /// [`Bindings::mark_writes`].
    mark_writes: bool,
    /// N3 of GZ33o: a vertex shader of a draw that writes `PointSize`
    /// checks it ([`Interface::checks_point_size`]).
    point_check: bool,
    /// G2031: a shader of a draw, or a kernel (G2559), checks the number of a
    /// texture in a register ([`Interface::checks_textures`]).
    texture_check: bool,
    /// G2210: a fragment shader of a draw checks the functions that it calls
    /// through a register ([`Interface::checks_calls`]).
    call_check: bool,
    /// The keys that a thread stores at its end (card #3687).
    noted: computed::Noted,
    /// The functions that such a shader was made with, in the order of
    /// [`Interface::call_words`].
    called: Vec<u32>,
    /// Where the instructions of [`Interface::load_words`] are in the main
    /// part, in their order.
    load_offsets: Vec<usize>,
    /// G2210: the probe form of such a shader, which puts the functions that it
    /// calls into the set.
    names_calls: bool,
    /// The textures that the samples so far choose from by a register, one
    /// for each sample and texture (G2031).
    chosen_from: usize,
    /// The derivatives of the next instruction, taken ahead of the
    /// selection on the execution flag that runs it (GR3, [`flow`]).
    hoisted: Option<Hoisted>,
    iface: Interface,
    fs: frag::FragState,
    vs: vertex::VertexState,
    ks: kernel::KernelState,
    /// The instructions a barrier of GD25 comes before (GZ17d).
    order: order::Order,
    /// The words of the thread's stack and its array, once an access
    /// needs it (GZ28f, [`stack`]).
    stack_words: u32,
    stack: Option<Id>,
}

/// What an instruction that needs a derivative takes from its quad,
/// computed where every thread of the quad runs (GR3).
enum Hoisted {
    /// The result of `dfdx` or `dfdy`.
    Value(Id),
    /// The derivatives in x and in y of each component of the coordinate of
    /// a sample at an implicit level, which then samples at those
    /// gradients.
    Grad(Vec<Id>, Vec<Id>),
}

/// Whether an instruction needs the values of its quad's other threads:
/// `dfdx`, `dfdy`, the swap of a quad (G377), and a sample at an implicit
/// level that is not a gather (a gather reads level 0).
pub(super) fn needs_derivative(ins: &Instr) -> bool {
    match ins.op {
        Op::Dfdx | Op::Dfdy => true,
        Op::Shuffle => subgroup::quad_swap_lane(ins).is_some(),
        Op::Smpf => {
            ins.modifier("gather") == Some(0)
                && matches!(
                    enum_name(crate::isa::LOD_TYPE, ins.modifier("lod_type").unwrap_or(0)),
                    Some("auto_lod" | "auto_lod_bias" | "auto_lod_bias_min")
                )
        }
        _ => false,
    }
}

fn outside(ins: &Instr, part: &'static str, why: impl Into<String>) -> TranslateError {
    TranslateError {
        part,
        offset: ins.offset,
        op: ins.op.name(),
        why: why.into(),
    }
}

fn class_type(class: Class) -> Type {
    match class {
        Class::Float => Type::Float,
        Class::Uint => u32_type(),
        Class::Sint => Type::Int {
            width: 32,
            signed: true,
        },
    }
}

fn vec4(class: Class) -> Type {
    Type::Vector(Box::new(class_type(class)), 4)
}

/// The class of the components a tile or image format holds in registers.
fn format_class(format: u32) -> Class {
    match enum_name(crate::isa::FORMAT, format) {
        Some("i8" | "i16" | "i32") => Class::Uint,
        _ => Class::Float,
    }
}

/// What the uniform buffer has after the uniform registers and the residency
/// blocks.
#[derive(Default)]
struct OwnWords {
    /// How many [`Interface::call_words`] there are.
    called: u32,
    /// How many [`Interface::load_words`] there are.
    offsets: u32,
    /// [`Interface::target_words`], and [`Interface::probe_word`].
    placed: bool,
    probe: bool,
    /// The images that have [`Interface::image_words`].
    images: u32,
}

impl OwnWords {
    /// The first word of the uniform buffer after the uniform registers.
    fn first(uniform_halves: u32) -> u32 {
        uniform_halves.div_ceil(8) * 4
    }

    /// The interface of a module with `uniform_halves`, the residency `blocks`
    /// after them, and then these words.
    fn interface(&self, uniform_halves: u32, blocks: Vec<residency::ResidencyBlock>) -> Interface {
        let first_call =
            Self::first(uniform_halves) + blocks.len() as u32 * residency::RESIDENCY_WORDS;
        let first_offset = first_call + self.called.next_multiple_of(4);
        let target = first_offset + self.offsets.next_multiple_of(4);
        let places = target + 4 * u32::from(self.placed);
        Interface {
            uniform_halves,
            residency: blocks,
            call_words: (self.called != 0).then_some((first_call, self.called)),
            load_words: (self.offsets != 0).then_some((first_offset, self.offsets)),
            target_words: self.placed.then_some(target),
            image_words: (self.images != 0).then_some(places),
            probe_word: self.probe.then_some(places + self.images * IMAGE_WORDS),
            ..Interface::default()
        }
    }

    /// The word after all of them.
    fn end(&self, i: &Interface) -> u32 {
        let blocks = i.residency.len() as u32 * residency::RESIDENCY_WORDS;
        Self::first(i.uniform_halves)
            + blocks
            + self.called.next_multiple_of(4)
            + self.offsets.next_multiple_of(4)
            + 4 * u32::from(self.placed)
            + self.images * IMAGE_WORDS
            + 4 * u32::from(self.probe)
    }
}

impl<'a> Tx<'a> {
    fn new(
        stage: Stage,
        bindings: &'a Bindings,
        uniform_halves: u32,
        sparse: &[u32],
        own: OwnWords,
    ) -> Tx<'a> {
        let mut m = Module::new();
        m.capability(num::CAP_SHADER);
        m.capability(num::CAP_INT16);
        let regs = m.variable(
            num::SC_PRIVATE,
            &Type::Array(Box::new(u16_type()), REG_HALVES),
        );
        let unis = m.variable(
            num::SC_PRIVATE,
            &Type::Array(Box::new(u16_type()), uniform_halves),
        );
        // Four words to an array element: the stride of a uniform array is
        // 16 bytes under the standard layout.
        let uvec4 = Type::Vector(Box::new(u32_type()), 4);
        // GZ27b: the residency blocks after the uniform registers.
        let first_block = OwnWords::first(uniform_halves);
        let blocks: Vec<residency::ResidencyBlock> = sparse
            .iter()
            .enumerate()
            .map(|(i, &slot)| residency::ResidencyBlock {
                slot,
                word: first_block + i as u32 * residency::RESIDENCY_WORDS,
            })
            .collect();
        let residency = blocks.iter().map(|b| (b.slot, b.word)).collect();
        let iface = own.interface(uniform_halves, blocks);
        let words = Type::Block(Box::new(Type::Array(Box::new(uvec4), own.end(&iface) / 4)));
        let ubo = m.variable(num::SC_UNIFORM, &words);
        m.decorate(ubo, num::DEC_DESCRIPTOR_SET, &[descriptor_set(stage)]);
        m.decorate(ubo, num::DEC_BINDING, &[UNIFORM_BINDING]);
        let mut t = Tx {
            m,
            ubo,
            residency,
            stage,
            group: None,
            bindings,
            regs,
            unis,
            interface: Vec::new(),
            frag_coord: None,
            layer_in: None,
            helper_in: None,
            front_in: None,
            sample_id: None,
            invocation: None,
            outputs: HashMap::new(),
            textures: HashMap::new(),
            samplers: HashMap::new(),
            heap: None,
            table: Vec::new(),
            sampler_table: None,
            slot_keys: HashMap::new(),
            memory: HashMap::new(),
            in_preamble: false,
            current: 0,
            found: bindless::Found::default(),
            tiles: HashMap::new(),
            images: HashMap::new(),
            storage: HashMap::new(),
            by_address: false,
            volatile_loads: false,
            part_end: None,
            share: false,
            skip: false,
            copies: Vec::new(),
            first_places: HashMap::new(),
            pairs: HashMap::new(),
            known: HashMap::new(),
            written_uniforms: HashSet::new(),
            exec: None,
            loops: 0,
            ifs: Some(0),
            counts: Vec::new(),
            draw_steps: false,
            mark_writes: false,
            point_check: false,
            texture_check: false,
            call_check: false,
            noted: computed::Noted::default(),
            called: Vec::new(),
            load_offsets: Vec::new(),
            names_calls: false,
            chosen_from: 0,
            hoisted: None,
            fs: frag::FragState::default(),
            vs: vertex::VertexState::default(),
            ks: kernel::KernelState::default(),
            order: order::Order::default(),
            stack_words: 0,
            stack: None,
            iface,
        };
        // The uniform file from the buffer, two halves a word.
        let word_ptr = Type::Pointer(num::SC_UNIFORM, Box::new(u32_type()));
        let zero = t.m.constant_u32(0);
        let sixteen = t.m.constant_u32(16);
        for w in 0..uniform_halves / 2 {
            let element = t.m.constant_u32(w / 4);
            let component = t.m.constant_u32(w % 4);
            let ptr = t.m.emit(
                op::ACCESS_CHAIN,
                &word_ptr,
                &[ubo, zero, element, component],
            );
            let word = t.m.emit(op::LOAD, &u32_type(), &[ptr]);
            let high =
                t.m.emit(op::SHIFT_RIGHT_LOGICAL, &u32_type(), &[word, sixteen]);
            let lo = t.m.emit(op::U_CONVERT, &u16_type(), &[word]);
            let hi = t.m.emit(op::U_CONVERT, &u16_type(), &[high]);
            t.store_half(false, (w * 2) as u16, lo);
            t.store_half(false, (w * 2 + 1) as u16, hi);
        }
        t
    }

    fn half_ptr(&mut self, reg: bool, half: u16) -> Id {
        let file = if reg { self.regs } else { self.unis };
        let index = self.m.constant_u32(u32::from(half));
        let t = Type::Pointer(num::SC_PRIVATE, Box::new(u16_type()));
        self.m.place(&t, file, index)
    }

    fn load_half(&mut self, reg: bool, half: u16) -> Id {
        if reg {
            self.ks.loaded.insert(half);
        }
        let ptr = self.half_ptr(reg, half);
        self.m.emit(op::LOAD, &u16_type(), &[ptr])
    }

    fn store_half(&mut self, reg: bool, half: u16, value: Id) {
        let ptr = self.half_ptr(reg, half);
        self.m.emit_void(op::STORE, &[ptr, value]);
        self.pairs.remove(&(reg, half));
        self.pairs.remove(&(reg, half.wrapping_sub(1)));
        if reg {
            self.ks.stored.insert(half);
            self.known.remove(&half);
        }
    }

    /// Element `i` of a register or uniform operand, or an immediate, as a
    /// 32-bit value; a 16-bit element is sign-extended when `signed`.
    fn read(&mut self, o: &Operand, i: u16, signed: bool) -> Option<Id> {
        match o.kind {
            Kind::Imm => Some(self.m.constant_u32(o.value as u32)),
            Kind::Reg | Kind::Uniform => {
                let reg = o.kind == Kind::Reg;
                let base = o.value as u16 + i * u16::from(o.size / 16);
                match o.size {
                    16 => {
                        let h = self.load_half(reg, base);
                        let opcode = if signed { op::S_CONVERT } else { op::U_CONVERT };
                        Some(self.m.emit(opcode, &u32_type(), &[h]))
                    }
                    32 => {
                        let block = self.m.block();
                        if let Some(&(v, at)) = self.pairs.get(&(reg, base))
                            && at == block
                        {
                            // The instruction reads them all the same (G1430).
                            if reg {
                                self.ks.loaded.insert(base);
                                self.ks.loaded.insert(base + 1);
                            }
                            return Some(v);
                        }
                        let lo = self.load_half(reg, base);
                        let hi = self.load_half(reg, base + 1);
                        let lo = self.m.emit(op::U_CONVERT, &u32_type(), &[lo]);
                        let hi = self.m.emit(op::U_CONVERT, &u32_type(), &[hi]);
                        let sixteen = self.m.constant_u32(16);
                        let hi = self
                            .m
                            .emit(op::SHIFT_LEFT_LOGICAL, &u32_type(), &[hi, sixteen]);
                        let v = self.m.emit(op::BITWISE_OR, &u32_type(), &[lo, hi]);
                        self.pairs.insert((reg, base), (v, block));
                        Some(v)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Write a 32-bit value into element `i` of a register or uniform dest,
    /// truncated to its size.
    fn write(&mut self, o: &Operand, i: u16, value: Id) -> Option<()> {
        let reg = match o.kind {
            Kind::Reg => true,
            Kind::Uniform => false,
            _ => return None,
        };
        let base = o.value as u16 + i * u16::from(o.size / 16);
        if o.size == 64 {
            return self.write64(o, value);
        }
        let lo = self.m.emit(op::U_CONVERT, &u16_type(), &[value]);
        match o.size {
            16 => self.store_half(reg, base, lo),
            32 => {
                let sixteen = self.m.constant_u32(16);
                let high = self
                    .m
                    .emit(op::SHIFT_RIGHT_LOGICAL, &u32_type(), &[value, sixteen]);
                let hi = self.m.emit(op::U_CONVERT, &u16_type(), &[high]);
                self.store_half(reg, base, lo);
                self.store_half(reg, base + 1, hi);
                if self.m.is_u32(value) {
                    self.pairs.insert((reg, base), (value, self.m.block()));
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// After an instruction whose code began in the block `from` (G2120):
    /// the pairs from before it, and those that it read or wrote in its first
    /// or its last block, are defined wherever its last block runs, so the
    /// next instruction takes them as they are. The halves are stored all the
    /// same, for what reads them in another block or in another size.
    ///
    /// Without this each instruction put a pair together from its halves
    /// that the one before had just taken apart. RADV does not fold that
    /// where the value went through the flush of a subnormal, and it was a
    /// fifth of what it built for a long shader.
    fn settle(&mut self, from: u32) {
        let now = self.m.block();
        self.pairs.retain(|_, (_, at)| *at == from || *at == now);
        for (_, at) in self.pairs.values_mut() {
            *at = now;
        }
    }

    /// Note a constant written to a register dest.
    fn know(&mut self, o: &Operand, value: u64) {
        if o.kind == Kind::Reg {
            for (i, h) in o.halves().enumerate() {
                self.known.insert(h, (value >> (16 * i)) as u16);
            }
        }
    }

    fn input(&mut self, t: &Type, builtin: u32) -> Id {
        let v = self.m.variable(num::SC_INPUT, t);
        self.m.decorate(v, num::DEC_BUILTIN, &[builtin]);
        self.interface.push(v);
        v
    }

    /// The layer of the invocation (GZ26b2b), as a 32-bit unsigned value:
    /// a fragment program's `Layer`, which the renderer's vertex shader of
    /// the background program writes, one instance a layer, and an
    /// end-of-tile program's third invocation number, one a layer.
    fn layer_id(&mut self) -> Id {
        match self.stage {
            Stage::Fragment => {
                let int = Type::Int {
                    width: 32,
                    signed: true,
                };
                let var = match self.layer_in {
                    Some(v) => v,
                    None => {
                        self.layer_capability();
                        let v = self.input(&int, num::BUILTIN_LAYER);
                        self.m.decorate(v, num::DEC_FLAT, &[]);
                        self.layer_in = Some(v);
                        self.iface.layer = true;
                        v
                    }
                };
                let v = self.m.emit(op::LOAD, &int, &[var]);
                self.m.emit(op::BITCAST, &u32_type(), &[v])
            }
            _ => self.pixel(2),
        }
    }

    /// The capability and extension of `Layer` outside a geometry shader.
    fn layer_capability(&mut self) {
        self.m.capability(num::CAP_SHADER_VIEWPORT_INDEX_LAYER);
        self.m.extension("SPV_EXT_shader_viewport_index_layer");
    }

    /// Component `c` of the invocation's pixel, as a 32-bit unsigned value.
    fn pixel(&mut self, c: u32) -> Id {
        match self.stage {
            Stage::Fragment => {
                let v4 = Type::Vector(Box::new(Type::Float), 4);
                let var = match self.frag_coord {
                    Some(v) => v,
                    None => {
                        let v = self.input(&v4, num::BUILTIN_FRAG_COORD);
                        self.frag_coord = Some(v);
                        v
                    }
                };
                let coord = self.m.emit(op::LOAD, &v4, &[var]);
                let f = self
                    .m
                    .emit(op::COMPOSITE_EXTRACT, &Type::Float, &[coord, c]);
                self.m.emit(op::CONVERT_F_TO_U, &u32_type(), &[f])
            }
            // A vertex program reads no special register (`Op::Mfsr`).
            Stage::Vertex => self.m.constant_u32(0),
            Stage::Compute => self.host_invocation(c),
            // GZ28y: the thread's place in the launch, which a part of a
            // split launch offsets by its first group.
            Stage::Kernel => {
                let id = self.host_invocation(c);
                self.in_launch(c, id)
            }
        }
    }

    /// Axis `c` of the host's `GlobalInvocationId`, or its value from the
    /// group and the thread's place in it where the host has the group in
    /// another shape ([`host_group`]).
    fn host_invocation(&mut self, c: u32) -> Id {
        if self.stage == Stage::Kernel && self.in_one_row() {
            return self.row_invocation(c);
        }
        let v3 = Type::Vector(Box::new(u32_type()), 3);
        let var = match self.invocation {
            Some(v) => v,
            None => {
                let v = self.input(&v3, num::BUILTIN_GLOBAL_INVOCATION_ID);
                self.invocation = Some(v);
                v
            }
        };
        let id = self.m.emit(op::LOAD, &v3, &[var]);
        self.m.emit(op::COMPOSITE_EXTRACT, &u32_type(), &[id, c])
    }

    fn sample_bit(&mut self) -> Id {
        let id = self.sample_id_value();
        let id = self.m.emit(op::BITCAST, &u32_type(), &[id]);
        let one = self.m.constant_u32(1);
        self.m.emit(op::SHIFT_LEFT_LOGICAL, &u32_type(), &[one, id])
    }

    /// Whether the invocation of a fragment program is a helper, as the host
    /// says.
    fn helper(&mut self) -> Id {
        let var = match self.helper_in {
            Some(v) => v,
            None => {
                let v = self.input(&Type::Bool, num::BUILTIN_HELPER_INVOCATION);
                self.helper_in = Some(v);
                v
            }
        };
        self.m.emit(op::LOAD, &Type::Bool, &[var])
    }

    /// `is_active_thread` of a fragment program (GZ28): 1, and 0 in a
    /// helper invocation, which Mesa's `load_helper_invocation` compares
    /// with zero. The host's `HelperInvocation` says which.
    fn active_thread(&mut self) -> Id {
        let helper = self.helper();
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        self.m.emit(op::SELECT, &u32_type(), &[helper, zero, one])
    }

    /// `backfacing` of a fragment program (GZ28e): 1 for a back face and 0
    /// for a front one. Mesa's `load_front_face` is its negation
    /// (`agx_compile.c`, `load_back_face_agx`). The host's `FrontFacing`
    /// says which, under the winding the renderer gave the host.
    fn back_facing(&mut self) -> Id {
        let var = match self.front_in {
            Some(v) => v,
            None => {
                let v = self.input(&Type::Bool, num::BUILTIN_FRONT_FACING);
                self.front_in = Some(v);
                v
            }
        };
        let front = self.m.emit(op::LOAD, &Type::Bool, &[var]);
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        self.m.emit(op::SELECT, &u32_type(), &[front, zero, one])
    }

    /// The invocation's `SampleId`, a signed 32-bit value.
    fn sample_id_value(&mut self) -> Id {
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let var = match self.sample_id {
            Some(v) => v,
            None => {
                self.m.capability(num::CAP_SAMPLE_RATE_SHADING);
                let v = self.input(&int, num::BUILTIN_SAMPLE_ID);
                self.m.decorate(v, num::DEC_FLAT, &[]);
                self.sample_id = Some(v);
                v
            }
        };
        self.m.emit(op::LOAD, &int, &[var])
    }

    /// The storage image of a tile (`which` 1) or of a written texture
    /// (`which` 2), of the layers of a layered render pass when `arrayed`
    /// (GZ26b2b). A sampled texture is `Tx::texture`'s.
    fn image(&mut self, which: u8, slot: u32, class: Class, ms: bool, arrayed: bool) -> Id {
        let map = match which {
            1 => &self.tiles,
            _ => &self.images,
        };
        if let Some((id, _, _)) = map.get(&slot) {
            return *id;
        }
        self.m
            .capability(num::CAP_STORAGE_IMAGE_READ_WITHOUT_FORMAT);
        self.m
            .capability(num::CAP_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT);
        if ms {
            self.m.capability(num::CAP_STORAGE_IMAGE_MULTISAMPLE);
        }
        if ms && arrayed {
            self.m.capability(num::CAP_IMAGE_MS_ARRAY);
        }
        let t = Self::image_type(class, ms, arrayed, true);
        let var = self.m.variable(num::SC_UNIFORM_CONSTANT, &t);
        let binding = if which == 1 {
            TILE_BINDING + slot
        } else {
            TEXTURE_BINDING + slot
        };
        self.m
            .decorate(var, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
        self.m.decorate(var, num::DEC_BINDING, &[binding]);
        let image = Image {
            slot,
            binding,
            class,
            ms,
            dim: num::DIM_2D,
            arrayed,
            depth: false,
        };
        match which {
            1 => {
                self.tiles.insert(slot, (var, class, ms));
                self.iface.tiles.push(image);
            }
            _ => {
                self.images.insert(slot, (var, class, ms));
                self.iface.images.push(image);
            }
        }
        var
    }

    fn image_type(class: Class, ms: bool, arrayed: bool, storage: bool) -> Type {
        Type::Image {
            sampled_type: Box::new(class_type(class)),
            dim: num::DIM_2D,
            depth: false,
            arrayed,
            ms,
            storage,
        }
    }

    fn render_target(&self, offset: u32) -> Option<u32> {
        self.bindings
            .tile
            .iter()
            .find(|(o, _)| *o == offset)
            .map(|(_, rt)| *rt)
    }

    /// Translate one part, straight or, with control flow, structured.
    fn part(&mut self, code: &[Instr], part: &'static str) -> Result<(), TranslateError> {
        if self.exec.is_some() {
            return self.structured(code, part);
        }
        self.group_loads(code.iter());
        for ins in code {
            // GD25: the order of a SIMD group (GZ17d).
            if self.order.before(part == "preamble", ins) {
                self.barrier().map_err(|w| outside(ins, part, w))?;
            }
            let from = self.m.block();
            self.instr(ins, part)?;
            self.settle(from);
        }
        Ok(())
    }

    fn instr(&mut self, ins: &Instr, part: &'static str) -> Result<(), TranslateError> {
        let bad = |why: &str| outside(ins, part, why);
        self.in_preamble = part == "preamble";
        self.current = ins.offset;
        match ins.op {
            // GZ16b: a `stop` under the execution flag ends the thread: its
            // counter is set past any pop the part gives back, so it runs
            // nothing more, and it stays for the exchanges and barriers of
            // its group (GR10). The last `stop` of a part is its end.
            Op::Stop if self.exec.is_some() && Some(ins.offset) != self.part_end => {
                let gone = self.m.constant_u16(STOPPED);
                self.store_half(true, 0, gone);
                let exec = self.exec.expect("checked");
                let f = self.m.constant_bool(false);
                self.m.emit_void(op::STORE, &[exec, f]);
            }
            Op::Stop | Op::Trap | Op::Wait => {}
            // The probe form of a program (GZ24, GD18 rung 2) leaves out
            // every store, atomic, tile write and image write; an atomic's
            // old value reads 0.
            // GZ31z: but an `imgw` at an offset the program computes puts
            // its key; GZ32b: so does one through a state slot filled at an
            // offset the preamble computes.
            Op::Store | Op::StTile | Op::Imgw | Op::Imgwblk
                if self.bindings.computed == Computed::Probe
                    && !(ins.op == Op::Imgw && self.found.imgw_computed(self.in_preamble, ins)) => {
            }
            Op::Atomic | Op::Latomic if self.bindings.computed == Computed::Probe => {
                let d = ins.dests[0];
                if d.kind != Kind::None {
                    let zero = self.m.constant_u32(0);
                    self.write(&d, 0, zero).ok_or_else(|| bad("dest"))?;
                }
            }
            // The renderer fills the slot from the descriptor that
            // `bindless::find` names (GZ23); the module has nothing to do.
            // GZ28v: one at an offset the preamble computes keeps its key
            // for the samples of the slot.
            Op::TexStateStore | Op::SamplerStateStore => {
                if part != "preamble" {
                    return Err(bad("a state store outside the preamble"));
                }
                let sampler = ins.op == Op::SamplerStateStore;
                let slot = ins.dests[0].value as u32;
                if self.found.computed_slot(sampler, slot) {
                    self.store_slot_key(sampler, slot, ins.srcs[0].value as u16, &ins.srcs[1])
                        .map_err(|w| bad(&w))?;
                }
            }
            Op::Ldimm16 | Op::Ldimm32 => {
                if ins.is_ldimm32_with_kill() {
                    return Err(bad("kill, which a draw alone takes off (G2397)"));
                }
                let d = ins.dests[0];
                let value = ins.immediate("imm").unwrap_or(0);
                let n = self.load_offsets.iter().position(|at| *at == ins.offset);
                let c = match (self.iface.load_words, n) {
                    (Some((first, _)), Some(n)) if part == "main" => {
                        let word = self.m.constant_u32(first + n as u32);
                        self.ubo_word(word)
                    }
                    _ => self.m.constant_u32(value as u32),
                };
                self.write(&d, 0, c).ok_or_else(|| bad("dest"))?;
                self.know(&d, value);
            }
            Op::Mfsr => {
                // GD26 (GZ28x, GZ28x2): the subgroup registers of a thread
                // alone, in a vertex program too. `gl_SubgroupID` has no
                // thread group to index outside a kernel (GX15).
                let alone = self.group == Some(subgroup::Group::Alone)
                    && ins.modifier("sr").is_some_and(subgroup::alone_sr);
                if self.stage != Stage::Kernel && ins.modifier("sr") == Some(53) {
                    return Err(bad(
                        "simdgroup_index_in_threadgroup outside a kernel, which has no thread group to index (GX15)",
                    ));
                }
                if self.stage == Stage::Vertex && !alone {
                    return Err(bad("a special register in a vertex program"));
                }
                if self.stage == Stage::Kernel && subgroup::is_exchange(ins) {
                    return self.subgroup(ins).map_err(|w| bad(&w));
                }
                let d = ins.dests[0];
                let v = if self.stage == Stage::Kernel
                    && matches!(ins.modifier("sr"), Some(52 | 53))
                {
                    self.subgroup_position(ins.modifier("sr").unwrap_or(52))
                } else if self.stage == Stage::Kernel {
                    self.kernel_sr(ins.modifier("sr").unwrap_or(u32::MAX))
                        .map_err(|w| bad(&w))?
                } else {
                    match ins.modifier("sr") {
                        // GD26 (GZ28x): the thread alone is its SIMD
                        // group, at lane 0.
                        Some(code) if alone => self.thread_alone(code),
                        Some(80) => self.pixel(0),
                        Some(81) => self.pixel(1),
                        // G86: the pixel in its tile.
                        Some(sr @ (48 | 49)) if self.stage == Stage::Fragment => {
                            self.pixel_in_tile(sr - 48).map_err(|w| bad(&w))?
                        }
                        // G100: the place of the tile, in tiles.
                        Some(sr @ (0 | 1)) if self.stage == Stage::Fragment => {
                            self.tile_in_grid(sr).map_err(|w| bad(&w))?
                        }
                        // GZ26b2b: the layer of the tile, which Mesa's
                        // background and end-of-tile programs of a
                        // layered render pass read
                        // (`load_layer_id`).
                        Some(2) => self.layer_id(),
                        // GZ26b4: the coverage of a program that writes
                        // a multisampled spilled render target by
                        // address (`internal_coverage_mask`): the
                        // invocation's sample, unless `sample_mask`
                        // killed it (S4 of GZ31h, `frag::coverage`).
                        Some(60) if self.stage == Stage::Fragment => self.coverage(),
                        // GZ26b2d: `input_sample_mask`, the samples the
                        // invocation covers, which Mesa's read of a
                        // multisampled input attachment walks: its own
                        // sample's bit, as an invocation runs for one
                        // sample here.
                        Some(124) if self.stage == Stage::Fragment => self.sample_bit(),
                        // GZ28: whether the invocation is not a helper,
                        // Mesa's `load_helper_invocation`.
                        Some(63) if self.stage == Stage::Fragment => self.active_thread(),
                        // GZ28e: whether the primitive is a back face,
                        // Mesa's `load_front_face` negated.
                        Some(62) if self.stage == Stage::Fragment => self.back_facing(),
                        // GZ26b2d: the samples of the tile, a constant
                        // of the render pass, the same in every stage
                        // that is not a kernel.
                        Some(14) => self
                            .m
                            .constant_u32(self.bindings.samples.max(1).trailing_zeros()),
                        sr => {
                            return Err(bad(&format!(
                                "special register {}: only thread_in_grid_x and _y, threadgroup_in_grid_z, in a fragment program threadgroup_in_grid_x and _y and thread_in_threadgroup_x and _y, samples_log2, internal_coverage_mask, input_sample_mask, is_active_thread, backfacing and the subgroup registers of GD26",
                                sr.and_then(|v| enum_name(crate::isa::SR, v))
                                    .map_or_else(|| format!("{sr:?}"), str::to_string)
                            )));
                        }
                    }
                };
                self.write(&d, 0, v).ok_or_else(|| bad("dest"))?;
            }
            Op::Mov | Op::Not => {
                let (d, s) = (ins.dests[0], ins.srcs[0]);
                let v = self.read(&s, 0, false).ok_or_else(|| bad("source"))?;
                let v = if ins.op == Op::Not {
                    self.m.emit(op::NOT, &u32_type(), &[v])
                } else {
                    v
                };
                self.write(&d, 0, v).ok_or_else(|| bad("dest"))?;
                if ins.op == Op::Mov && s.kind == Kind::Imm {
                    self.know(&d, s.value as u64);
                }
                // A copy of uniform halves whose values the bindings give,
                // and that no instruction of the program writes, is known
                // (G15 of card #2867).
                if ins.op == Op::Mov && s.kind == Kind::Uniform && s.size == d.size {
                    let from: Option<Vec<u16>> = s
                        .halves()
                        .map(|h| {
                            if self.written_uniforms.contains(&h) {
                                return None;
                            }
                            self.bindings
                                .uniform_values
                                .iter()
                                .find(|(u, _)| *u == h)
                                .map(|(_, v)| *v)
                        })
                        .collect();
                    if let Some(from) = from {
                        for (h, v) in d.halves().zip(from) {
                            self.known.insert(h, v);
                        }
                    }
                }
                // A copy of a known register is known: Mesa moves the
                // packed texel offset of a sample this way (GZ10c).
                if ins.op == Op::Mov && s.kind == Kind::Reg && s.size == d.size {
                    let from: Option<Vec<u16>> =
                        s.halves().map(|h| self.known.get(&h).copied()).collect();
                    if let Some(from) = from {
                        for (h, v) in d.halves().zip(from) {
                            self.known.insert(h, v);
                        }
                    }
                }
            }
            Op::UniformStore => {
                let (d, s) = (ins.dests[0], ins.srcs[0]);
                let to: Vec<u16> = d.halves().collect();
                let from: Vec<u16> = s.halves().collect();
                if d.kind != Kind::Uniform || s.kind != Kind::Reg || to.len() != from.len() {
                    return Err(bad("the uniform and the registers differ in size"));
                }
                for (u, r) in to.into_iter().zip(from) {
                    let v = self.load_half(true, r);
                    self.store_half(false, u, v);
                }
            }
            Op::Icsel | Op::Fcsel => self.csel(ins).map_err(|w| bad(&w))?,
            Op::Iadd | Op::Isub | Op::Imul | Op::Imadd | Op::Imsub => {
                self.imad(ins).map_err(|w| bad(&w))?
            }
            Op::U8ToF
            | Op::S8ToF
            | Op::FToU16
            | Op::FToS16
            | Op::U16ToF
            | Op::S16ToF
            | Op::FToU32
            | Op::FToS32
            | Op::U32ToF
            | Op::S32ToF => self.convert(ins).map_err(|w| bad(&w))?,
            Op::Shl
            | Op::Shr
            | Op::Bfi
            | Op::Bfeil
            | Op::Extr
            | Op::Shlhi
            | Op::Shrhi
            | Op::Asr
            | Op::Asrh => self.bitfield(ins).map_err(|w| bad(&w))?,
            Op::Ffma
            | Op::Hfma
            | Op::Fadd
            | Op::Fmul
            | Op::Hadd
            | Op::Hmul
            | Op::Floor
            | Op::Rsqrts
            | Op::Rcp
            | Op::Rsqrt
            | Op::Sinr
            | Op::Sinc
            | Op::Log2
            | Op::Exp2
            | Op::Ceil
            | Op::Trunc
            | Op::Rint => self.float(ins).map_err(|w| bad(&w))?,
            Op::Zero
            | Op::And
            | Op::Andn1
            | Op::Andn2
            | Op::Xor
            | Op::Or
            | Op::Nor
            | Op::Xnor
            | Op::Orn1
            | Op::Orn2
            | Op::Nand
            | Op::One => self.bitop(ins).map_err(|w| bad(&w))?,
            Op::Bitrev | Op::Popcnt | Op::Ffs => self.unary(ins).map_err(|w| bad(&w))?,
            Op::Intl => self.interleave(ins).map_err(|w| bad(&w))?,
            Op::Dfdx | Op::Dfdy => self.dfdx(ins).map_err(|w| bad(&w))?,
            Op::PixWait | Op::PixRel => {}
            Op::StVar => self.st_var(ins).map_err(|w| bad(&w))?,
            // G2055 (card #3484): the mark of a vertex shader with no outputs,
            // as Mesa's compiler ends one (`agx_no_varyings`). A draw that
            // rasterizes needs a position, and the renderer refuses it.
            Op::NoVar if self.stage == Stage::Vertex => {}
            Op::NoVar => return Err(bad("no_var: a vertex with no outputs")),
            Op::Load => self.load(ins).map_err(|w| bad(&w))?,
            Op::Store => self.store(ins).map_err(|w| bad(&w))?,
            Op::Atomic => self.atomic(ins).map_err(|w| bad(&w))?,
            Op::Latomic => self.latomic(ins).map_err(|w| bad(&w))?,
            Op::Lload => self.lload(ins).map_err(|w| bad(&w))?,
            Op::Lstore => self.lstore(ins).map_err(|w| bad(&w))?,
            Op::StackLoad => self.stack_load(ins).map_err(|w| bad(&w))?,
            Op::StackStore => self.stack_store(ins).map_err(|w| bad(&w))?,
            Op::StackAdjust => self.stack_adjust(ins).map_err(|w| bad(&w))?,
            Op::Barrier => self.barrier().map_err(|w| bad(&w))?,
            // GX13: the memory barriers order caches the host does not
            // have. `flush_memory_to_texture` is GD14's mark (GZ16b),
            // below. GZ31p (M4): a fragment shader's is the host's
            // device-wide memory barrier, which orders its loads and
            // stores by address against those of the other invocations.
            Op::MemoryBarrier
            | Op::MemoryBarrier2
            | Op::MemoryBarrier3
            | Op::UnknownBarrier1
            | Op::UnknownBarrier2
            | Op::DeviceBarrier1
            | Op::DeviceBarrier2 => match self.stage {
                Stage::Kernel => {}
                Stage::Fragment => self.memory_barrier(ins.op),
                _ => {
                    return Err(bad(
                        "a memory barrier outside a kernel or a fragment shader",
                    ));
                }
            },
            Op::UnknownBarrier3 if matches!(self.stage, Stage::Kernel | Stage::Fragment) => {
                self.strongest_barrier()
            }
            Op::UnknownBarrier3 => {
                return Err(bad(
                    "a memory barrier outside a kernel or a fragment shader",
                ));
            }
            Op::Iter | Op::Iterproj => self.iter(ins).map_err(|w| bad(&w))?,
            Op::Ldcf => self.ldcf(ins).map_err(|w| bad(&w))?,
            Op::LdTile => self.ld_tile(ins).map_err(|w| bad(&w))?,
            Op::LdColorMasks => self.ld_color_masks(ins).map_err(|w| bad(&w))?,
            Op::SampleMask => self.sample_mask(ins).map_err(|w| bad(&w))?,
            Op::ZsEmit => self.zs_emit(ins).map_err(|w| bad(&w))?,
            // Card #3483: what is left of a call through a register.
            Op::CallReg if ins.modifier(calls::MARK).is_some() => {
                // G2210: a fragment shader's only in a draw, which runs a probe
                // and has a word for a thread that calls another function.
                if self.stage != Stage::Kernel && !self.names_calls && !self.call_check {
                    return Err(bad(
                        "a call through a register outside a kernel or the fragment shader of a draw, whose functions no probe finds",
                    ));
                }
                let mark = ins.modifier(calls::MARK).unwrap_or(calls::MARK_NONE);
                self.call_mark(ins, mark).map_err(|w| bad(&w))?;
            }
            Op::JmpIncomplete | Op::Ret | Op::CallReg | Op::Call => {
                return Err(bad(
                    "calls and returns are outside the form of slice 2 (GX6)",
                ));
            }
            Op::PopExec
            | Op::IfIcmp
            | Op::ElseIcmp
            | Op::WhileIcmp
            | Op::UpdateExec
            | Op::IfFcmp
            | Op::ElseFcmp
            | Op::WhileFcmp
            | Op::JmpAny
            | Op::JmpNone => return Err(bad("control flow outside a structured part")),
            Op::StTile => self.st_tile(ins).map_err(|w| bad(&w))?,
            Op::Smpi | Op::Smpf => self.sample(ins).map_err(|w| bad(&w))?,
            Op::Imgwblk => self.imgwblk(ins).map_err(|w| bad(&w))?,
            Op::Imgw => self.imgw(ins).map_err(|w| bad(&w))?,
            // GX13: a dispatch ends before the next begins, and a kernel
            // loads an image it writes through the binding it writes.
            // GZ26b3: a fragment program orders its stores of a spilled
            // render target so (`agx_nir_lower_tilebuffer.c`), which reach
            // guest memory by address, as its loads would.
            Op::ImageBarrier1 | Op::ImageBarrier2 | Op::ImageBarrier3 | Op::ImageBarrier4 => {
                if !matches!(self.stage, Stage::Kernel | Stage::Fragment) {
                    return Err(bad(
                        "an image barrier outside a kernel or a fragment program",
                    ));
                }
            }
            // GX13, GD14: the mark of an image atomic, which wrote guest
            // memory by address; a later image access of the same kernel
            // reads guest memory too (`image.rs`), so nothing is flushed.
            // GZ26b3: a fragment program ends its stores of a spilled
            // render target with it (`fence_pbe_to_tex_pixel_agx`).
            Op::FlushMemoryToTexture => {
                if !matches!(self.stage, Stage::Kernel | Stage::Fragment) {
                    return Err(bad(
                        "flush_memory_to_texture outside a kernel or a fragment program",
                    ));
                }
            }
            Op::NotA | Op::MovA => {
                return Err(bad("an undefined truth table"));
            }
            Op::Ballot | Op::IcmpBallot | Op::FcmpBallot | Op::Shuffle | Op::Quad | Op::Simd => {
                self.subgroup(ins).map_err(|w| bad(&w))?
            }
        }
        Ok(())
    }

    /// An integer condition of `csel` or of a control flow instruction on
    /// two sources; a 16-bit source is sign-extended for a signed one.
    fn icmp(&mut self, cond: u32, a: &Operand, b: &Operand) -> Result<Id, String> {
        let cond = enum_name(crate::isa::ICOND, cond).ok_or("condition")?;
        let signed = matches!(cond, "seq" | "slt" | "sgt" | "nseq" | "sgte" | "slte");
        let opcode = match cond {
            "ieq" | "seq" => op::I_EQUAL,
            "ine" | "nseq" => op::I_NOT_EQUAL,
            "ult" => op::U_LESS_THAN,
            "ugt" => op::U_GREATER_THAN,
            "ugte" => op::U_GREATER_THAN_EQUAL,
            "ulte" => op::U_LESS_THAN_EQUAL,
            "slt" => op::S_LESS_THAN,
            "sgt" => op::S_GREATER_THAN,
            "sgte" => op::S_GREATER_THAN_EQUAL,
            _ => op::S_LESS_THAN_EQUAL,
        };
        let a = self.read(a, 0, signed).ok_or("first source")?;
        let b = self.read(b, 0, signed).ok_or("second source")?;
        Ok(self.m.emit(opcode, &Type::Bool, &[a, b]))
    }

    fn csel(&mut self, ins: &Instr) -> Result<(), String> {
        let cond = ins.modifier("condition").unwrap_or(0);
        let c = if ins.op != Op::Fcsel {
            self.icmp(cond, &ins.srcs[0], &ins.srcs[1])?
        } else if let Some([a, b]) = self.half_sources([&ins.srcs[0], &ins.srcs[1]]) {
            self.fcmp(cond, a, b)?
        } else {
            let a = self.read_float(&ins.srcs[0]).ok_or("first source")?;
            let b = self.read_float(&ins.srcs[1]).ok_or("second source")?;
            self.fcmp(cond, a, b)?
        };
        let d = ins.dests[0];
        if let Some((x, y)) = self.chosen_halves(&d, &ins.srcs[2], &ins.srcs[3]) {
            let r = self.m.emit(op::SELECT, &u16_type(), &[c, x, y]);
            self.store_half(d.kind == Kind::Reg, d.value as u16, r);
            return Ok(());
        }
        let x = self.read(&ins.srcs[2], 0, false).ok_or("third source")?;
        let y = self.read(&ins.srcs[3], 0, false).ok_or("fourth source")?;
        let r = self.m.emit(op::SELECT, &u32_type(), &[c, x, y]);
        self.write(&d, 0, r).ok_or("dest")?;
        Ok(())
    }

    /// The two values that a select puts into a 16-bit destination, as 16
    /// bits: a half register needs no widening and no narrowing (G1613). None
    /// where the destination or a source has another size.
    fn chosen_halves(&mut self, d: &Operand, x: &Operand, y: &Operand) -> Option<(Id, Id)> {
        let half = |o: &Operand| o.size == 16 && matches!(o.kind, Kind::Reg | Kind::Uniform);
        if !half(d) || ![x, y].iter().all(|o| half(o) || o.kind == Kind::Imm) {
            return None;
        }
        let [x, y] = [x, y].map(|o| match o.kind {
            Kind::Imm => self.m.constant_u16(o.value as u16),
            _ => self.load_half(o.kind == Kind::Reg, o.value as u16),
        });
        Some((x, y))
    }

    fn st_tile(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage == Stage::Kernel {
            return self.st_tile_block(ins);
        }
        if self.stage != Stage::Fragment {
            return Err("st_tile outside a fragment program".into());
        }
        let (value, coord, samples) = (ins.srcs[0], ins.srcs[1], ins.srcs[2]);
        // The store is at the invocation's own pixel unless
        // `explicit_coords` (bit 35) is set: Mesa sets that bit and the
        // register case of the coordinate together (`agx_pack.c`). Apple's
        // driver of 13.5 gives its background program a register
        // coordinate without the bit, the register being the colour the
        // store writes (card #2867, GPU YC5, stop G17): with the bit clear
        // the coordinate field is not read, whatever it holds.
        let own = match coord.kind {
            Kind::Imm => coord.value == 0,
            Kind::Reg => true,
            _ => false,
        };
        // G2473: bit 76 adds to the row of an explicit place, and none is here.
        let moved = ins.modifier("y16") == Some(1);
        if !own || moved || ins.modifier("explicit_coords") != Some(0) {
            return Err("only the invocation's own pixel".into());
        }
        let offset = ins.immediate("offset").unwrap_or(0) as u32;
        let rt = self
            .render_target(offset)
            .ok_or_else(|| format!("no render target at tile offset {offset}"))?;
        let format = ins.modifier("format").unwrap_or(0);
        let class = self.store_class(format, rt);
        self.raw_halves(format, rt, value.size)?;
        let out_ty = vec4(class);
        let var = self.output(rt, class)?;
        let mask = ins.modifier("mask").unwrap_or(0);
        self.writes_components(rt, mask);
        let old = self.m.emit(op::LOAD, &out_ty, &[var]);
        let mut new = self.tile_texel(&value, mask, class, old)?;
        let cut = enum_name(crate::isa::FORMAT, format) == Some("rg11b10f_rtz");
        if !cut && class == Class::Float && self.bindings.packed_float_targets.contains(&rt) {
            new = self.packed_tile(new);
        }
        if class == Class::Float && self.bindings.packed_unorm_targets.contains(&rt) {
            new = self.unorm_tile(new);
        }
        // A mask of some samples, or one in a register (the samples of an
        // iteration of the loop of a program shaded per sample, GZ9d),
        // writes only for the invocation's sample.
        let all = samples.kind == Kind::Imm && (samples.value as u32 & 0xff) == 0xff;
        if !all {
            let bit = self.sample_bit();
            let m = self.samples(&samples)?;
            let zero = self.m.constant_u32(0);
            let hit = self.m.emit(op::BITWISE_AND, &u32_type(), &[bit, m]);
            let hit = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[hit, zero]);
            let b4 = Type::Vector(Box::new(Type::Bool), 4);
            let hit = self
                .m
                .emit(op::COMPOSITE_CONSTRUCT, &b4, &[hit, hit, hit, hit]);
            new = self.m.emit(op::SELECT, &out_ty, &[hit, new, old]);
        }
        self.m.emit_void(op::STORE, &[var, new]);
        Ok(())
    }

    /// The texel `texel` as a tile of 11, 11 and 10 bits holds its colour
    /// ([`Bindings::packed_float_targets`]).
    fn packed_tile(&mut self, texel: Id) -> Id {
        let format = TexelFormat::isa_packed("rg11b10f").expect("a format of the ISA");
        let bits: [Id; 4] = std::array::from_fn(|c| {
            let f = self
                .m
                .emit(op::COMPOSITE_EXTRACT, &Type::Float, &[texel, c as u32]);
            self.m.emit(op::BITCAST, &u32_type(), &[f])
        });
        let words = self.encode_texel(&format, bits);
        let held = self.decode_texel(&format, &words);
        (0..3).fold(texel, |t, c| {
            let f = self.m.emit(op::BITCAST, &Type::Float, &[held[c]]);
            self.m
                .emit(op::COMPOSITE_INSERT, &vec4(Class::Float), &[f, t, c as u32])
        })
    }

    /// The texel `texel` as a tile of a packed unorm format holds its colour
    /// ([`Bindings::packed_unorm_targets`]).
    fn unorm_tile(&mut self, texel: Id) -> Id {
        let glsl = self.m.glsl();
        let [zero, one] = [0.0, 1.0].map(|v| self.m.constant_f32(v));
        (0..4).fold(texel, |t, c| {
            let v = self
                .m
                .emit(op::COMPOSITE_EXTRACT, &Type::Float, &[texel, c]);
            let clamp = [glsl, num::GLSL_NCLAMP, v, zero, one];
            let v = self.m.emit(op::EXT_INST, &Type::Float, &clamp);
            self.m
                .emit(op::COMPOSITE_INSERT, &vec4(Class::Float), &[v, t, c])
        })
    }

    /// Add the components of `mask` to those the module writes into render
    /// target `rt` ([`Output::mask`]).
    fn writes_components(&mut self, rt: u32, mask: u32) {
        if let Some(o) = self.iface.outputs.iter_mut().find(|o| o.rt == rt) {
            o.mask |= mask & 0xf;
        }
    }

    /// The texel `old` with the components of `mask` from the registers of
    /// `value`, as `st_tile` writes them into a tile of `class`.
    fn tile_texel(
        &mut self,
        value: &Operand,
        mask: u32,
        class: Class,
        old: Id,
    ) -> Result<Id, String> {
        let out_ty = vec4(class);
        let mut new = old;
        let mut element = 0;
        for ch in 0..4 {
            if mask & (1 << ch) == 0 {
                continue;
            }
            // GZ28e: a signed tile takes a 16-bit register's integer
            // sign-extended.
            let bits = self
                .read(value, element, class == Class::Sint)
                .ok_or("value")?;
            element += 1;
            let comp = match class {
                Class::Uint => bits,
                Class::Sint => self.m.emit(op::BITCAST, &class_type(class), &[bits]),
                Class::Float if value.size == 16 => {
                    let glsl = self.m.glsl();
                    let v2 = Type::Vector(Box::new(Type::Float), 2);
                    let pair =
                        self.m
                            .emit(op::EXT_INST, &v2, &[glsl, num::GLSL_UNPACK_HALF_2X16, bits]);
                    self.m.emit(op::COMPOSITE_EXTRACT, &Type::Float, &[pair, 0])
                }
                Class::Float => self.m.emit(op::BITCAST, &Type::Float, &[bits]),
            };
            new = self.m.emit(op::COMPOSITE_INSERT, &out_ty, &[comp, new, ch]);
        }
        Ok(new)
    }

    /// The colour output of render target `rt`, the tile of a fragment
    /// program.
    /// The class of the output a `st_tile` of `format` into render target
    /// `rt` writes: the format's, but a float target's for `i32`, whose
    /// words are the floats' bits (GZ26b3, [`Bindings::float_targets`]).
    /// G45: so is `i16` into a target of 16-bit floats
    /// ([`Bindings::half_targets`]).
    /// GZ28e: an integer format into a signed target
    /// ([`Bindings::sint_targets`]) writes the signed class.
    pub(super) fn store_class(&self, format: u32, rt: u32) -> Class {
        let raw = match enum_name(crate::isa::FORMAT, format) {
            Some("i32") => self.bindings.float_targets.contains(&rt),
            _ => self.is_raw_half(format, rt),
        };
        if raw {
            return Class::Float;
        }
        self.integer_class(format, rt)
    }

    /// Whether an access of `format` is a raw `i16` one of a tile of 16-bit
    /// floats ([`Bindings::half_targets`]).
    pub(super) fn is_raw_half(&self, format: u32, rt: u32) -> bool {
        enum_name(crate::isa::FORMAT, format) == Some("i16")
            && self.bindings.half_targets.contains(&rt)
    }

    /// G45: a raw `i16` access of a tile of 16-bit floats
    /// ([`Bindings::half_targets`]) is the half itself in a 16-bit
    /// register. In a 32-bit register it is the half's integer, which the
    /// output's float class does not hold: refused by name.
    pub(super) fn raw_halves(&self, format: u32, rt: u32, size: u8) -> Result<(), String> {
        if size != 16 && self.is_raw_half(format, rt) {
            return Err(format!(
                "an i16 access of render target {rt}, of 16-bit floats, with {size}-bit registers"
            ));
        }
        Ok(())
    }

    /// The class in which an `ld_tile` of `format` reads the tile of render
    /// target `rt` that the program does not store: a raw `i16` load of a
    /// tile of 16-bit floats is the halves themselves
    /// ([`Self::raw_halves`]), as its store is (G283, card #2997, at a place
    /// of the tile, and G366, card #3002, at the invocation's own pixel).
    pub(super) fn load_class(&self, format: u32, rt: u32) -> Class {
        if self.is_raw_half(format, rt) {
            Class::Float
        } else {
            self.integer_class(format, rt)
        }
    }

    /// The class of the tile of `format` of render target `rt`: the
    /// format's, but the signed class for an integer format of a signed
    /// target (GZ28e, [`Bindings::sint_targets`]).
    pub(super) fn integer_class(&self, format: u32, rt: u32) -> Class {
        match format_class(format) {
            Class::Uint if self.bindings.sint_targets.contains(&rt) => Class::Sint,
            class => class,
        }
    }

    fn output(&mut self, rt: u32, class: Class) -> Result<Id, String> {
        Ok(match self.outputs.get(&rt) {
            Some((v, c)) if *c == class => *v,
            Some((_, c)) => {
                return Err(format!(
                    "render target {rt} written as two classes, {c:?} and {class:?}"
                ));
            }
            None => {
                let v = self.m.variable(num::SC_OUTPUT, &vec4(class));
                self.m.decorate(v, num::DEC_LOCATION, &[rt]);
                self.interface.push(v);
                self.outputs.insert(rt, (v, class));
                self.iface.outputs.push(Output {
                    rt,
                    location: rt,
                    class,
                    mask: 0,
                });
                v
            }
        })
    }

    fn imgwblk(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage == Stage::Kernel {
            return self.imgwblk_block(ins);
        }
        if self.stage != Stage::Compute {
            return Err("imgwblk outside an end-of-tile program".into());
        }
        let (offset, heap, texture, lod) = (ins.srcs[0], ins.srcs[1], ins.srcs[2], ins.srcs[4]);
        if heap.kind != Kind::None || texture.kind != Kind::Ts {
            return Err("only a texture state slot".into());
        }
        if lod.kind != Kind::Imm || lod.value != 0 {
            return Err("only level 0".into());
        }
        if ins.modifier("explicit_coords") != Some(0) || ins.modifier("rtz") != Some(0) {
            return Err("explicit coordinates or rtz".into());
        }
        // GZ26b2b: a layered render pass stores each layer of the tile
        // into that layer of the image, the layer in the fourth source.
        let (ms, arrayed) = match enum_name(crate::isa::DIM, ins.modifier("dim").unwrap_or(0)) {
            Some("2d") => (false, false),
            Some("2d_ms") => (true, false),
            Some("2d_array") => (false, true),
            // GZ26b2d: a layered multisampled render pass.
            Some("2d_ms_array") => (true, true),
            other => return Err(format!("dimension {}", other.unwrap_or("?"))),
        };
        let offset = match offset.kind {
            Kind::Imm => offset.value as u16,
            _ => self
                .known
                .get(&(offset.value as u16))
                .copied()
                .ok_or("a tile offset that is not a known constant")?,
        };
        let rt = self
            .render_target(u32::from(offset))
            .ok_or_else(|| format!("no render target at tile offset {offset}"))?;
        let class = format_class(ins.modifier("format").unwrap_or(0));
        let tile = self.image(1, rt, class, ms, arrayed);
        let target = self.image(2, texture.value as u32, class, ms, arrayed);
        let ty = Self::image_type(class, ms, arrayed, true);
        let x = self.pixel(0);
        let y = self.pixel(1);
        let xy = if arrayed {
            let layer = self.imgwblk_layer(ins)?;
            let v3 = Type::Vector(Box::new(u32_type()), 3);
            self.m.emit(op::COMPOSITE_CONSTRUCT, &v3, &[x, y, layer])
        } else {
            let v2 = Type::Vector(Box::new(u32_type()), 2);
            self.m.emit(op::COMPOSITE_CONSTRUCT, &v2, &[x, y])
        };
        let samples = if ms { self.bindings.samples.max(1) } else { 1 };
        for s in 0..samples {
            let tile_img = self.m.emit(op::LOAD, &ty, &[tile]);
            let target_img = self.m.emit(op::LOAD, &ty, &[target]);
            if ms {
                let s = self.m.constant_u32(s);
                let v = self.m.emit(
                    op::IMAGE_READ,
                    &vec4(class),
                    &[tile_img, xy, num::IMAGE_OPERANDS_SAMPLE, s],
                );
                self.m.emit_void(
                    op::IMAGE_WRITE,
                    &[target_img, xy, v, num::IMAGE_OPERANDS_SAMPLE, s],
                );
            } else {
                let v = self.m.emit(op::IMAGE_READ, &vec4(class), &[tile_img, xy]);
                self.m.emit_void(op::IMAGE_WRITE, &[target_img, xy, v]);
            }
        }
        Ok(())
    }

    /// The layer of a layered `imgwblk` (GZ26b2b): the low half of its
    /// coordinate source, which Mesa's end-of-tile program fills from the
    /// layer of the tile (`load_layer_id`).
    fn imgwblk_layer(&mut self, ins: &Instr) -> Result<Id, String> {
        let coord = ins.srcs[3];
        if coord.kind != Kind::Reg {
            return Err("a layered store with no layer in a register".into());
        }
        let v = self.read(&coord, 0, false).ok_or("layer")?;
        if coord.size == 16 {
            return Ok(v);
        }
        let mask = self.m.constant_u32(0xffff);
        Ok(self.m.emit(op::BITWISE_AND, &u32_type(), &[v, mask]))
    }

    fn finish(mut self) -> Translation {
        let (model, mut modes) = match self.stage {
            Stage::Fragment if self.fs.depth_replacing => (
                num::MODEL_FRAGMENT,
                vec![
                    vec![num::MODE_ORIGIN_UPPER_LEFT],
                    vec![num::MODE_DEPTH_REPLACING],
                ],
            ),
            Stage::Fragment => (num::MODEL_FRAGMENT, vec![vec![num::MODE_ORIGIN_UPPER_LEFT]]),
            Stage::Compute => (
                num::MODEL_GL_COMPUTE,
                vec![vec![num::MODE_LOCAL_SIZE, 1, 1, 1]],
            ),
            Stage::Vertex => (num::MODEL_VERTEX, Vec::new()),
            Stage::Kernel => {
                let [x, y, z] = host_group(self.bindings.local_size);
                (
                    num::MODEL_GL_COMPUTE,
                    vec![vec![num::MODE_LOCAL_SIZE, x, y, z]],
                )
            }
        };
        // GZ31w (R3): the AGX keeps signed zeros, infinities and NaNs
        // through its float operations (Mesa's `hk` names them preserved
        // for 32 bits), so the host may not take `0 * x` as 0 or `x - x`
        // as 0: without the mode, the host's compiler folded Mesa's
        // `fmul x, 0.0` of `refract` and lost the NaN of an infinite
        // argument. The 16-bit floats of the module are carried as 32-bit
        // ones (`half_to_float`), so the mode of 32 bits covers them.
        self.m.capability(num::CAP_SIGNED_ZERO_INF_NAN_PRESERVE);
        self.m.extension("SPV_KHR_float_controls");
        modes.push(vec![num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE, 32]);
        if self.bindings.native_halves {
            for (cap, mode) in [
                (num::CAP_DENORM_PRESERVE, num::MODE_DENORM_PRESERVE),
                (num::CAP_ROUNDING_MODE_RTE, num::MODE_ROUNDING_MODE_RTE),
            ] {
                self.m.capability(cap);
                modes.push(vec![mode, 16]);
            }
            self.m.capability(num::CAP_FLOAT16);
            modes.push(vec![num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE, 16]);
            if self.bindings.native_half_fma {
                self.m.capability(num::CAP_FMA_KHR);
                self.m.extension("SPV_KHR_fma");
            }
        }
        Translation {
            stage: self.stage,
            spirv: self.m.finish(model, &self.interface, &modes),
            interface: self.iface,
        }
    }
}
