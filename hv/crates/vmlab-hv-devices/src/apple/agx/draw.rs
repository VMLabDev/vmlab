//! The draws of a fragment job as values (phase asahi GS1, card GZ7c of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-b steps 2 and 4, GD3): the
//! draws that the walk of the vertex job's VDM stream gives ([`vdm::walk`]),
//! each with its two programs translated and its fixed and dynamic state, so
//! that the renderer only records them into the render pass between the
//! background program and the store.
//!
//! A draw names its vertex shader by the USC word list of the VDM state
//! (`Pipeline` of `VDM State Vertex Shader Word 1`) and its fragment shader by
//! the list of the PPP state (`Pipeline` of `Fragment Shader Word 1`), both
//! relative to the USC heap. The kernel gives the vertex and the fragment
//! pipe one heap (`usc_exec_base_ta` and `usc_exec_base_isp` both from the
//! queue's `usc_exec_base`, `queue/render.rs` of the Asahi fork at
//! `asahi-7.3.4-2`), so the fragment job's base serves both. Each list's
//! programs are translated once per job, and its uniform words read once:
//! a list is the same bytes for every draw that names it.
//!
//! The state of a draw:
//!
//! - the topology from `Primitive`; line loops, quads and quad strips have no
//!   host topology and are refused by name;
//! - the viewport (`Viewport` of the PPP state): framebuffer x is
//!   `scale * x + translate` of the clip-space x over w, and so for y and z,
//!   which is a host viewport of origin `translate - scale` and size
//!   `2 * scale`, negative for a y that runs the other way. GZ28d: a
//!   draw of several viewports gives the host each, and the vertex
//!   shader's viewport index (the high half of the layer and viewport
//!   word) picks one; a draw whose vertex shader writes no such word draws
//!   into the first ([`views`]);
//! - the scissor: the entry of the job's scissor array that `Depth
//!   bias/Scissor` names when `Scissor enable` is set, its maximum one past
//!   the last pixel ([`zs::read_scissor`]), else the framebuffer;
//! - culling (`Cull`): `Front face CCW` is gallium's `front_ccw` as Mesa's
//!   GL driver writes it (`agx_state.c`). Gallium counts rows down, as the
//!   host does, and Mesa's state tracker flips GL's winding for an FBO,
//!   whose rows run up (`st_atom_rasterizer.c`), so the bit is the host's
//!   `COUNTER_CLOCKWISE` under the viewport above, which gives the host the
//!   guest's framebuffer coordinates; the seam of GZ7c culls a clockwise
//!   triangle of GL's and draws a counter-clockwise one so;
//!   `Rasterizer discard` draws nothing, but runs the vertex shader of a
//!   draw whose vertex shader stores (GZ33h, [`Raster::discard`]);
//! - the index buffer of an indexed draw, read from guest memory and given to
//!   the host as 16- or 32-bit indices, a primitive restart only for a strip
//!   or a fan, with the all-ones index.
//!
//! The textures of a draw (GZ10d): each texture state slot a shader
//! samples is read from the shader's `Texture` words and decoded
//! ([`texture::decode_texture`]), and each sampler state slot from its
//! `Sampler` words, 8 bytes apart, or 24 with the border behind each when
//! the shader word's `Sampler states` is extended; [`sampling`] makes them
//! host values. The renderer binds them beside the shader's uniforms.
//!
//! GZ9b adds:
//!
//! - the varyings: the fragment shader's coefficient register bindings are
//!   the table that `Fragment Shader Word 2` names (`CF bindings`, a header
//!   and `CF binding count` entries). Mesa's GL driver writes it from the
//!   vertex shader's UVS (`agx_link_varyings_vs_fs` of Mesa, read for facts):
//!   slot 0 is W, slot 1 the Z of `Fragcoord Z` when the shader reads it,
//!   and slot `user_base + k` is UVS index `4 + k`, with `user_base` one
//!   more when Z is read. Each binding is given to the translation by UVS
//!   index ([`Bindings::uvs_varyings`]), so that the fragment module's
//!   inputs sit where the vertex module writes its user varyings
//!   ([`translate::uvs_place`], or the draw's [`translate::Places`]). A flat
//!   binding of another vertex than the first or the last, a barycentric source and a source the hardware
//!   state does not name are refused by name, and so is an input the
//!   vertex shader does not write. GZ30b: a point coordinate (source 2)
//!   is a binding of [`translate::SLOT_POINT_COORD`], the host's
//!   `PointCoord`, with its origin at the lower left when the draw's
//!   object type is `Point sprite UV=10`; GZ30e: in a draw of points only
//!   ([`point_coord`]). A primitive ID (source 3) is a binding of
//!   [`translate::SLOT_PRIMITIVE_ID`], the host's `PrimitiveId`. Neither
//!   is a varying of a vertex, so neither counts toward the provoking
//!   vertex of the flat varyings;
//! - the point size is the last index of the UVS, after the user varyings
//!   (`enum uvs_group` of Mesa: position, varyings, point size), so the
//!   VDM state's output count names it. GZ26b2b: an `Output Select` of a
//!   viewport and a render target is the layer and viewport word, after
//!   the point size, whose low half is the host's `Layer`. GZ31k: an
//!   `Output Select` of clip distance planes 0 to n less one is the n user
//!   clip distances, the last indices of the UVS, which are the host's
//!   `ClipDistance` ([`clip_planes`]); planes that are not 0 to n less one
//!   are refused by name;
//! - the depth and stencil state of each draw ([`zs::state`]) as host
//!   dynamic state, and the depth and stencil buffers of the job
//!   ([`zs::Buffers`]): a draw that tests or writes either gives the render
//!   pass the attachment, cleared to the background's value or loaded from
//!   guest memory in the GPU tiling; a twiddled or compressed buffer is
//!   refused by name;
//! - a fragment shader that reads the tile (`ld_tile`, the blending of
//!   Mesa's epilog) reads the render target's input attachment
//!   (`VK_KHR_dynamic_rendering_local_read`); the host gives no order to the
//!   fragments of one draw that read and write the same pixel, so such a
//!   draw of a list is issued one primitive at a time, with a barrier by
//!   region between them ([`MAX_SPLIT_PRIMITIVES`] at most a job); a
//!   strip or a fan is drawn as the list of its primitives ([`as_list`],
//!   GZ11e L9). GZ26b4: a draw whose fragment shader writes a spilled
//!   render target by address is split so too, its primitives each in a
//!   rendering of its own, which is the order Mesa's pixel interlock gives
//!   those stores.
//!
//! GZ9c adds the forms Mesa's GL driver gives that the host tests of GZ9b
//! did not:
//!
//! - GL's provoking vertex, the last: a flat binding of `Flat vertex 2`
//!   is the host's last vertex (`VK_EXT_provoking_vertex`), a property of
//!   the draw's pipeline; a fragment shader of flat bindings of both the
//!   first and the last vertex, and `Flat vertex 1`, are refused by name;
//! - the depth bias: the entry of the job's depth bias array that `Depth
//!   bias/Scissor` names ([`zs::read_depth_bias`]). Mesa's GL driver writes
//!   GL's units times two (`agx_upload_depth_bias`), and Mesa's Vulkan
//!   driver takes the host's constant factor as the entry unchanged for a
//!   float depth buffer (`hk_depth_bias_factor`), so the entry is the host's
//!   constant factor, slope factor and clamp. A 16-bit depth buffer's bias
//!   takes the hardware's integer formula (`DRM_ASAHI_RENDER_DBIAS_IS_INT`,
//!   GZ25d): Mesa's Vulkan driver writes the constant factor divided by
//!   2^15, or by 2^16 when exact (`hk_depth_bias_factor`), the least
//!   representable value of a 16-bit depth or twice it, so the entry's
//!   constant is an offset in depth units, which the host takes with
//!   `VK_EXT_depth_bias_control`'s float representation (r = 1). GZ25e:
//!   the formula follows the job's `isp_ctl` bit ([`zs::DBIAS_IS_INT`]),
//!   which the Vulkan driver also sets for `FORCE_UNORM` on a float depth
//!   buffer (its constant over 2^23 or 2^24), and the GL driver's entry,
//!   GL's units times two, is the same hardware word: an offset of two
//!   depth units of 0 to 1 for each unit of `glPolygonOffset` on a
//!   `Z16_UNORM` buffer, which the model gives as the hardware would;
//! - a compressed depth or stencil buffer, loaded and stored in the form of
//!   GD6 with its metadata, its solid tiles decoded ([`zs::load_meta`]).
//!
//! GZ24 adds the textures at an offset the thread computes (rungs 2 and 3
//! of GD18, `vmlab_hv_agx::translate::computed`). A shader with such a
//! sample is translated in the probe form ([`Shader::probe`]), and the
//! renderer runs the draws of such shaders first with colour and depth
//! writes off ([`Plan::probe_plan`]); [`resolve`] then reads each draw's
//! set of keys, the 24 bytes of the descriptor at each key, and translates
//! the real program of that draw with its table ([`Draw::keys`],
//! [`Shader::table`]). A draw whose probe found no key is given one blank
//! image ([`Shader::table_blank`]), which no sample reaches.
//!
//! GZ18 adds the indirect draw (GD15): [`vdm::walk`] reads the words an
//! indirect index list names when the fragment job runs, after the kernels
//! of its batch wrote them, so a draw here is the same value either way. A
//! draw of no instances, which a kernel may compute, draws nothing. The
//! indices with restart that Mesa's geometry kernels write for any
//! topology are given to the host by [`index_data`]: a list without its
//! restarts and the vertices each interrupts, a strip or a fan with them.
//!
//! What GZ9c does not draw is refused by name (GD8): what [`sampling`]
//! refuses of a texture or a sampler. A fragment shader that writes the
//! stencil reference is drawn with the host's `FragStencilRefEXT` (GZ31e),
//! and refused by name on a host without `VK_EXT_shader_stencil_export`.
//! Every count has a limit and every guest read goes through the job's
//! context (GR8).
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `gallium/drivers/asahi/agx_state.c`
//! (`agx_upload_viewport_scissor`, `agx_get_scissor_extents`,
//! `agx_encode_state`'s `CULL`), `lib/agx_abi.h`. Read for facts under D3,
//! nothing copied.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use vmlab_hv_agx::calls;
use vmlab_hv_agx::translate::general::General;
use vmlab_hv_agx::translate::{self, Bindings, Class, Computed, Stage};

use super::background;
use super::cmdbuf;
use super::compute;
use super::general;
use super::image::{self, WrittenImage};
use super::prepared::Prepared;
use super::probe_set;
use super::queue::Fragment;
use super::sampling::{self, HostImage, HostSampler};
use super::shader_cache::{ShaderCache, Shared};
use super::shader_list::{Recipe, Slots};
use super::target::{self, Target, TextureWord, Tilebuffer, UscList};
use super::texture::{self, BORDER_SIZE, SAMPLER_SIZE, TEXTURE_SIZE, Texture};
use super::uat::UserVm;
use super::vdm::{self, Part};
use super::zs::{self, Compare};

/// The most index bytes one job may copy (GR8).
pub const MAX_INDEX_BYTES: u64 = 64 << 20;
/// The most primitives one job may issue one at a time, for the draws whose
/// fragment shader reads the tile (GR8).
pub const MAX_SPLIT_PRIMITIVES: u64 = 1 << 16;
/// The most host occlusion queries one job may make (GR8, N1 of #2228): a
/// draw's host queries come from the guest's vertex and instance counts
/// ([`Plan::host_queries`]), so their sum is bounded before a query pool
/// is sized by it. It admits a job of [`vdm::MAX_DRAWS`] draws of one each.
pub const MAX_HOST_QUERIES: u64 = 1 << 20;
/// The most coefficient register bindings a fragment shader declares: the
/// width of `CF binding count`.
pub const MAX_CF_BINDINGS: u32 = 127;

/// The most texture and sampler slots one shader binds (GR8): the 7 bits
/// of a `Texture` or `Sampler` word's count, twice over.
pub const MAX_SLOTS: u32 = 256;

/// A texture a shader samples (GZ10d).
#[derive(Clone, Debug, PartialEq)]
pub struct TextureUse {
    /// The binding of its sampled image in the shader's set.
    pub binding: u32,
    pub descriptor: [u8; TEXTURE_SIZE],
    pub texture: Texture,
    pub image: HostImage,
}

/// A sampler a shader samples with (GZ10d).
#[derive(Clone, Debug, PartialEq)]
pub struct SamplerUse {
    pub binding: u32,
    pub sampler: HostSampler,
}

/// A translated program of a job and the uniform buffer its USC words fill.
#[derive(Clone, Debug, PartialEq)]
pub struct Shader {
    pub spirv: Arc<Vec<u32>>,
    /// What the module was made of, for the list of pipelines (card #3698).
    pub recipe: Option<Arc<Recipe>>,
    pub uniforms: Vec<u8>,
    /// The textures and samplers the program samples, by binding.
    pub textures: Vec<TextureUse>,
    pub samplers: Vec<SamplerUse>,
    /// The job's sampler heap, entry by entry, when the program indexes it
    /// (GD19, GZ23): bound as one array at [`translate::HEAP_BINDING`].
    pub heap: Vec<HostSampler>,
    /// A shader that reads guest memory: it takes the address table in its
    /// push constants. Mesa's vertex shaders read their attributes so, and
    /// its fragment shaders' preambles their uniforms.
    pub push: bool,
    /// The render targets a fragment shader reads as input attachments
    /// (GZ9b).
    pub attachments: Vec<u32>,
    /// G86: the render targets a fragment shader reads at places of the
    /// tile that it names, each from a copy of the attachment made before
    /// the draw ([`translate::TILE_COPY_BINDING`]).
    pub tile_copies: Vec<u32>,
    /// The render targets a fragment shader writes, each with the
    /// components it writes (GZ31i, `translate::Output::mask`): the host
    /// attachment's write mask, so a component outside a `st_tile`'s mask
    /// keeps what the tile held. A target not listed takes every
    /// component.
    pub writes: Vec<(u32, u32)>,
    /// Those of [`Shader::attachments`] that the job does not store, with
    /// their layout in the tile (GZ25d): the tile offset of an attachment
    /// whose `storeOp` is DONT_CARE, which the shader blends into, or which
    /// a draw before it wrote (G376). The host gives each an attachment
    /// that is not written back ([`Plan::unstored_reads`]).
    pub unstored: Vec<(u32, background::TileKind)>,
    /// G376: what a fragment shader does at tile offsets that no stored
    /// attachment has.
    pub accesses: Vec<background::TileAccess>,
    /// The places (location, component) of a vertex shader's user varyings,
    /// or of a fragment shader's inputs.
    pub varyings: Vec<(u32, u32)>,
    /// Those of a fragment shader's inputs that are flat.
    pub flat: Vec<(u32, u32)>,
    /// G1180: the planes of the varyings a fragment shader reads, which its
    /// draw's geometry shader writes ([`translate::flat_triangles`]).
    pub planes: Option<translate::Planes>,
    /// A fragment shader's flat bindings take the last vertex of a
    /// primitive, GL's provoking vertex (GZ9c).
    pub flat_last: bool,
    /// The program samples a texture at a computed offset (GZ24): its push
    /// constants are [`translate::COMPUTED_PUSH_BYTES`], with the table's
    /// keys and the probe's buffer.
    pub computed_push: bool,
    /// The shader counts the steps of its loops (#1889,
    /// `translate::Interface::counts_steps`): its draw's push constants
    /// are [`translate::STEPS_PUSH_BYTES`], and its threads stop at the
    /// budget of the render and set the status word.
    pub steps: bool,
    /// N3 of GZ33o (#2254): a vertex shader that writes the point size
    /// and checks it against the host's largest point
    /// (`translate::Interface::checks_point_size`): its draw's push
    /// constants are [`translate::STEPS_PUSH_BYTES`], and a draw of points
    /// gives it the status word ([`Plan::checks_points`]).
    pub point_check: bool,
    /// G2031 (card #3522): the shader checks the number of a texture that it
    /// takes from a register (`translate::Interface::checks_textures`): its
    /// draw's push constants are [`translate::STEPS_PUSH_BYTES`], with the
    /// status word.
    pub texture_check: bool,
    /// G2210 (card #3571): the program calls functions through a register: the
    /// addresses, from the USC base, of the ones that it was made with. The
    /// probe of its draws finds them ([`find_calls`]).
    pub calls: Option<Vec<u32>>,
    /// The shader ends a thread that calls another one
    /// (`translate::Interface::checks_calls`): its draw's push constants are
    /// [`translate::STEPS_PUSH_BYTES`], with the status word.
    pub call_check: bool,
    /// A vertex shader that stores to guest memory (GZ18b): the
    /// rasterization shader of Mesa's geometry shader, which writes the
    /// transform feedback. Its draw needs `vertexPipelineStoresAndAtomics`.
    pub stores: bool,
    /// It changes guest memory (G2395, `translate::Interface::writes`).
    pub writes_memory: bool,
    /// G448: the guest memory of the images a fragment shader writes by
    /// address ([`written_images`]), which a later draw of the pass may
    /// sample ([`Plan::refreshes`]).
    pub written: Vec<Range<u64>>,
    /// The probe form of such a program, and where its real form is read
    /// from once the probe has run.
    pub probe: Option<Source>,
    /// Where such a fragment shader has the mask of the quads that it runs in
    /// its uniforms (G2680, `translate::Interface::probe_word`).
    pub probe_word: Option<u32>,
    /// GD38 (GZ33w): which of its keys at computed offsets depend on a
    /// value the probe makes zero, for the name of a refusal.
    pub dependence: translate::Dependence,
    /// The real form's table: element `i` at binding
    /// [`translate::TABLE_BINDING`] `+ i`, the texture of the draw's key `i`.
    pub table: Vec<TextureUse>,
    /// The words of [`cubic_words`] of that table.
    pub cubic_words: Vec<u64>,
    /// The one blank image of the elements past the last key, and how many
    /// those are.
    pub table_blank: Option<(HostImage, u32)>,
    /// GZ28v: the real form's samplers of the table, element `i` at
    /// binding [`translate::SAMPLER_TABLE_BINDING`] `+ i`: the sampler of
    /// the draw's sampler key `i`, or one default sampler where the probe
    /// found none and the program declares the array.
    pub table_samplers: Vec<HostSampler>,
    /// A vertex shader that writes `Layer` (GZ26b2b).
    pub layer: bool,
    /// GZ34d: where such a shader writes the layer and the viewport again
    /// as one float, for the geometry shader of wide lines in parts
    /// (`translate::Interface::layer_varying`).
    pub layer_varying: Option<(u32, u32)>,
    /// The user clip distances a vertex shader writes to `ClipDistance`
    /// (GZ31k): its draw needs the host's `shaderClipDistance` and as many
    /// `maxClipDistances`.
    pub clip_distances: u32,
    /// The shader samples at a texel offset it computes, outside a gather
    /// (GZ28c, `translate::Interface::sample_offsets`): its draw needs
    /// the host's `VK_KHR_maintenance8`.
    pub sample_offsets: bool,
    /// The threads of a subgroup can name samplers of their own (G2559,
    /// `translate::Interface::sampler_per_thread`): its draw needs the host's
    /// `shaderSampledImageArrayNonUniformIndexing`.
    pub sampler_per_thread: bool,
    /// The shader swaps values in its quad (G377,
    /// `translate::Interface::quad_swaps`): its draw needs the host's quad
    /// operations in the fragment stage.
    pub quad_swaps: bool,
    /// A fragment shader that reads `PrimitiveId` (GZ30e,
    /// `translate::Interface::primitive_id`): its draw needs the host's
    /// `geometryShader`.
    pub primitive_id: bool,
    /// A fragment shader that writes the stencil reference (`zs_emit` of
    /// the stencil, `FragStencilRefEXT`, GZ31e): its draw needs the host's
    /// `VK_EXT_shader_stencil_export`.
    pub stencil_ref: bool,
    /// GZ33c: a fragment shader that reads the depth attachment, and the
    /// stencil attachment, by local read, to run its `zs_emit`'s tests
    /// before it writes guest memory (`translate::ZsTests`): bound at
    /// [`translate::DEPTH_INPUT_BINDING`] and
    /// [`translate::STENCIL_INPUT_BINDING`], in the layout of local read.
    pub depth_input: bool,
    pub stencil_input: bool,
    /// A vertex program writes `Position` (GZ33h): a draw that
    /// rasterizes needs it, a draw under rasterizer discard does not.
    pub position: bool,
    /// Card #3736: the program as data, where the module is one of the general
    /// shader.
    pub general: Option<Arc<General>>,
    /// Card #3851: where the program of a vertex shader is that the general one
    /// runs, for a draw whose fragment shader is translated ([`pair`]).
    pub paired: Option<Source>,
}

impl Shader {
    /// The fragment shader of a draw whose PPP state names none (GZ25d, R3
    /// of `GZ25c-REPORT.md`): no program, so the host pipeline is the
    /// vertex stage alone, which still runs the depth and stencil tests
    /// and counts the occlusion query, and writes no colour. Its uniform
    /// buffer is 16 bytes of zero, as a descriptor's range may not be 0,
    /// in a set that no stage reads.
    pub fn none() -> Shader {
        Shader {
            spirv: Arc::default(),
            recipe: None,
            uniforms: vec![0; 16],
            textures: Vec::new(),
            samplers: Vec::new(),
            heap: Vec::new(),
            push: false,
            attachments: Vec::new(),
            tile_copies: Vec::new(),
            writes: Vec::new(),
            unstored: Vec::new(),
            accesses: Vec::new(),
            varyings: Vec::new(),
            flat: Vec::new(),
            planes: None,
            flat_last: false,
            computed_push: false,
            steps: false,
            point_check: false,
            texture_check: false,
            calls: None,
            call_check: false,
            stores: false,
            writes_memory: false,
            written: Vec::new(),
            probe: None,
            probe_word: None,
            dependence: translate::Dependence::default(),
            table: Vec::new(),
            cubic_words: Vec::new(),
            table_blank: None,
            table_samplers: Vec::new(),
            layer: false,
            layer_varying: None,
            clip_distances: 0,
            sample_offsets: false,
            sampler_per_thread: false,
            quad_swaps: false,
            primitive_id: false,
            stencil_ref: false,
            depth_input: false,
            stencil_input: false,
            position: false,
            general: None,
            paired: None,
        }
    }

    /// What follows from the translation `t` of a program of `stage` with
    /// `bindings`, and nothing of a draw: no uniforms and no descriptors.
    pub fn translated(t: &Shared, stage: Stage, bindings: &Bindings) -> Shader {
        let i = &t.interface;
        let flat = i.inputs.iter().filter(|x| x.flat);
        Shader {
            flat: flat.map(|x| (x.location, x.component)).collect(),
            planes: i.planes.clone(),
            push: i.push_bytes != 0,
            attachments: i.attachments.iter().map(|a| a.slot).collect(),
            tile_copies: i.tile_copies.iter().map(|c| c.slot).collect(),
            varyings: match stage {
                Stage::Vertex => i
                    .varyings
                    .iter()
                    .filter_map(|u| bindings.word_place(*u))
                    .collect(),
                _ => i.inputs.iter().map(|x| (x.location, x.component)).collect(),
            },
            spirv: t.spirv.clone(),
            recipe: t.recipe.clone(),
            computed_push: i.computed,
            steps: i.counts_steps,
            point_check: i.checks_point_size,
            texture_check: i.checks_textures,
            call_check: i.checks_calls,
            stores: i.stores,
            writes_memory: i.writes,
            probe_word: i.probe_word,
            layer: i.layer,
            layer_varying: i.layer_varying,
            clip_distances: i.clip_distances,
            sample_offsets: i.sample_offsets,
            sampler_per_thread: i.sampler_per_thread,
            quad_swaps: i.quad_swaps,
            primitive_id: i.primitive_id,
            stencil_ref: i.writes_stencil,
            depth_input: i.depth_input,
            stencil_input: i.stencil_input,
            position: i.writes_position,
            ..Shader::none()
        }
    }

    /// The descriptors that its set has beside those that its translation says.
    pub fn slots(&self) -> Slots {
        Slots {
            images: Vec::new(),
            textures: self.textures.iter().map(|t| t.binding).collect(),
            samplers: self.samplers.iter().map(|s| s.binding).collect(),
            heap: self.heap.len() as u32,
            table_images: self.table_images(),
            table_samplers: self.table_samplers.len() as u32,
        }
    }

    /// Whether this is [`Shader::none`]: a translated program is never
    /// empty.
    pub fn is_none(&self) -> bool {
        self.spirv.is_empty()
    }

    /// The images of its table of computed textures: the array's size at
    /// [`translate::TABLE_BINDING`], 0 for none (GZ24).
    pub fn table_images(&self) -> u32 {
        self.table.len() as u32 + self.table_blank.map_or(0, |(_, n)| n)
    }
}

/// Where a shader's program is, to translate it again (GZ24).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    stage: Stage,
    list: u64,
    link: Link,
    extended: bool,
}

impl Source {
    /// The stage of the program.
    pub fn stage(&self) -> Stage {
        self.stage
    }

    /// A fragment shader at `list` with no coefficient bindings.
    #[cfg(test)]
    pub fn fragment(list: u64) -> Source {
        Source {
            stage: Stage::Fragment,
            list,
            link: Link::Fragment {
                cf_bindings: 0,
                count: 0,
                point_coord: translate::PointCoord::NotPoints,
                outputs: 0,
                halves: None,
                zs_tests: None,
                planes: false,
                places: None,
                general: false,
            },
            extended: false,
        }
    }
}

/// What the probe of one draw left in its set (GZ24).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probed {
    /// The draw, by its index in the plan the probe ran from.
    pub draw: usize,
    /// The keys of the set, in any order; 0 is an empty slot.
    pub keys: Vec<u64>,
    /// The keys that found no slot ([`translate::PROBE_LOST`]).
    pub lost: u32,
}

/// The host topology of a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Topology {
    Points,
    Lines,
    LineStrip,
    Triangles,
    TriangleStrip,
    TriangleFan,
    /// G61 (card #2943): rectangles of three corners each, drawn with the
    /// geometry shader of [`translate::rectangles`].
    Rectangles,
}

impl Topology {
    fn of(primitive: u32) -> Result<Topology, String> {
        Ok(match primitive {
            0x0 => Topology::Points,
            0x1 => Topology::Lines,
            0x3 => Topology::LineStrip,
            0x6 => Topology::Triangles,
            0x9 => Topology::TriangleStrip,
            0xb => Topology::TriangleFan,
            0xd => Topology::Rectangles,
            0x5 => return Err("a draw of a line loop, which has no host topology".into()),
            0xe | 0xf => return Err("a draw of quads, which have no host topology".into()),
            other => return Err(format!("a draw of primitive {other:#x}")),
        })
    }
}

/// Which faces a draw culls, and which winding is the front.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cull {
    pub front: bool,
    pub back: bool,
    /// Gallium's `front_ccw`, the host's counter-clockwise.
    pub front_ccw: bool,
}

/// How the host fills a draw's triangles (GZ31k): the `Polygon mode` of
/// the front `Fragment face` word, which Mesa's Vulkan driver writes from
/// the pipeline's `VkPolygonMode`, whose values it has
/// (`translate_polygon_mode` of `hk_cmd_draw.c`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PolygonMode {
    Fill,
    Line,
    Point,
}

/// How the host rasterizes a draw (GZ31k, [`raster`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raster {
    pub polygon: PolygonMode,
    /// The width of its lines, in pixels.
    pub line_width: f32,
    /// The `Depth clip` and the `Depth clamp` of the `Cull` word: the
    /// host's `depthClipEnable` and `depthClampEnable`.
    pub depth_clip: bool,
    pub depth_clamp: bool,
    /// A draw of lines whose `Cull` word sets `Primitive MSAA`, which
    /// Mesa's Vulkan driver sets for the lines of
    /// `VK_LINE_RASTERIZATION_MODE_BRESENHAM` alone (`hk_cmd_draw.c`):
    /// the host draws Bresenham lines. A draw of triangles never is, in
    /// any polygon mode (N1 of #2100, card GZ31n): Mesa sets the bit only
    /// when the object type is a line (`object_type ==
    /// AGX_OBJECT_TYPE_LINE`, the topology that `hk_rast_prim` gives after
    /// a geometry shader), so the hardware draws the edges of a pipeline
    /// of triangles in polygon mode `Line` that asks for Bresenham lines
    /// with its default line mode, and so does the host. The bit on a
    /// triangle object is a word that no driver writes, whose effect on
    /// the hardware is not known, and the model does not guess it.
    pub bresenham: bool,
    /// The `Cull` word's `Rasterizer discard` (GZ33h): the host runs the
    /// vertex stage and rasterizes nothing (`rasterizerDiscardEnable`).
    /// [`plan`] keeps such a draw only when its vertex shader stores to
    /// guest memory, the transform feedback of Mesa's Vulkan driver.
    pub discard: bool,
}

impl Default for Raster {
    /// A filled draw of lines one pixel wide, clipped in depth, which is
    /// what the host draws with no state.
    fn default() -> Raster {
        Raster {
            polygon: PolygonMode::Fill,
            line_width: 1.0,
            depth_clip: true,
            depth_clamp: false,
            bresenham: false,
            discard: false,
        }
    }
}

/// How the host rasterizes a draw of `topology` (GZ31k). The polygon mode
/// and the line width are the front `Fragment face` word's: a draw of
/// points or lines fills nothing, so its polygon mode is `Fill`, and the
/// line width is a 4:4 fixed point number less one sixteenth
/// (`agx_pack_line_width` of Mesa's `agx_helpers.h`), 1 when the state
/// has no such word. The depth clip and the depth clamp are the `Cull`
/// word's: Mesa's drivers set exactly one of them (`depth_clamp =
/// !depth_clip` in `hk_cmd_draw.c` and `agx_state.c`), and a word of
/// neither, which no driver writes, is taken as a depth clip. The host
/// clamps to the viewport's depth range, which Mesa's Vulkan driver gives
/// as the scissor's `Min Z` and `Max Z` of a draw that clamps, unless
/// that range is 0 to 1 ([`Raster::clamp_range`], GZ33q). A draw of
/// lines whose `Cull` word sets `Primitive MSAA` is of Bresenham lines,
/// a draw of triangles in polygon mode `Line` is not
/// ([`Raster::bresenham`]). Read for facts under D3 at `mesa-26.1`.
pub fn raster(topology: Topology, ppp: &vdm::PppState) -> Result<Raster, String> {
    let mut raster = Raster::default();
    if let Some(cull) = ppp.part(Part::Cull) {
        raster.depth_clamp = cull.flag("Depth clamp");
        // G51: a position in screen space is not clipped, in depth neither.
        raster.depth_clip =
            !cull.flag("Pretransform") && (cull.flag("Depth clip") || !raster.depth_clamp);
        raster.bresenham = cull.flag("Primitive MSAA")
            && matches!(topology, Topology::Lines | Topology::LineStrip);
        raster.discard = cull.flag("Rasterizer discard");
    }
    let Some(face) = ppp.part(Part::FrontFace) else {
        return Ok(raster);
    };
    raster.polygon = match (topology, face.get("Polygon mode")) {
        (Topology::Points | Topology::Lines | Topology::LineStrip, _) | (_, 0) => PolygonMode::Fill,
        (_, 1) => PolygonMode::Line,
        (_, 2) => PolygonMode::Point,
        (_, other) => {
            return Err(format!(
                "the polygon mode {other:#x}, which no driver writes"
            ));
        }
    };
    raster.line_width = (face.get("Line width") + 1) as f32 / 16.0;
    Ok(raster)
}

impl Raster {
    /// GZ33q: the clamp of a draw whose `Cull` word clamps its depth, with
    /// `ranges` the `Min Z` and `Max Z` of each scissor entry that its
    /// viewports read. The hardware clamps to that range, the host's
    /// `depthClampEnable` to the viewport's depth range. Mesa's Vulkan
    /// driver writes the viewport's range when the pipeline's
    /// `depthClampEnable` is on and 0 to 1 when it is off
    /// (`hk_flush_vp_state`), which it is for a draw whose
    /// `depthClipEnable` is off alone (N1 of GZ33o): a viewport of 0.5 to
    /// 1 must then let a depth of 0.25 through. A clamp to 0 to 1 is the
    /// host's no clamp: a fragment's depth is still clamped to 0 to 1, as
    /// vmlab-hv enables no `VK_EXT_depth_range_unrestricted`. That last
    /// clamp is lavapipe's, and Vulkan's own only with `depthClampZeroOne`;
    /// without it a depth outside 0 to 1 in a fixed-point attachment is
    /// undefined. A draw with no scissor entry keeps the host's clamp.
    /// Read for facts under D3 at `mesa-26.3.1`.
    pub fn clamp_range(&mut self, ranges: &[(f32, f32)]) {
        if self.depth_clamp
            && !ranges.is_empty()
            && ranges.iter().all(|&(min, max)| min <= 0.0 && max >= 1.0)
        {
            self.depth_clamp = false;
        }
    }
}

/// G51 (card #2938, GPU YC17, Q17 = O1 of the operator), mark TR (HM4):
/// what bits 5 and 6 of the draw's `Cull` word make of its positions, in a
/// framebuffer of `extent`. A draw that contradicts the PowerVR meaning of
/// a bit is refused: a clamp of w with no value to clamp to, or user clip
/// distances (`clips`) in screen space, where nothing is clipped.
///
/// The host viewport of a draw in screen space is a square of a power of
/// two, so that a pixel's position survives the way through the clip
/// coordinates and back ([`screen_viewport`]).
pub fn position_form(
    ppp: &vdm::PppState,
    extent: (u32, u32),
    clips: bool,
) -> Result<translate::PositionForm, String> {
    let mut form = translate::PositionForm::default();
    let Some(cull) = ppp.part(Part::Cull) else {
        return Ok(form);
    };
    if cull.flag("Clamp W") {
        let least = ppp
            .part(Part::WClamp)
            .ok_or("a Cull word that clamps w, and no W Clamp in the PPP state (G51)")?
            .float("W Clamp");
        if !(least.is_finite() && least > 0.0) {
            return Err(
                "a Cull word that clamps w to a value that is not finite and above 0 (G51)".into(),
            );
        }
        form.w_clamp = Some(least.to_bits());
    }
    if cull.flag("Pretransform") {
        if clips {
            return Err(
                "a draw in screen space, which is not clipped, with user clip distances (G51)"
                    .into(),
            );
        }
        form.screen = Some(extent.0.max(extent.1).max(1).next_power_of_two());
    }
    Ok(form)
}

/// The viewport that gives a position of [`position_form`]'s screen space
/// its own pixel and depth, for a square of `side` pixels.
fn screen_viewport(side: u32) -> vdm::Viewport {
    let half = side as f32 / 2.0;
    vdm::Viewport {
        translate: [half, half, 0.0],
        scale: [half, half, 1.0],
    }
}

/// The index buffer of a draw, copied from guest memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexData {
    /// Little-endian indices of 2 or 4 bytes.
    pub bytes: Vec<u8>,
    pub wide: bool,
    pub restart: bool,
}

/// A host viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub min_depth: f32,
    pub max_depth: f32,
}

/// A rectangle of the framebuffer: x, y, width, height.
pub type Rect = (u32, u32, u32, u32);

/// One draw, ready to record.
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    /// The vertex and fragment shaders, indices into [`Plan::shaders`].
    pub vs: usize,
    pub fs: usize,
    pub topology: Topology,
    pub cull: Cull,
    /// Vertices of a direct draw, indices of an indexed one.
    pub count: u32,
    pub instances: u32,
    /// The first vertex of a direct draw, the base vertex of an indexed one.
    pub start: u32,
    pub indices: Option<IndexData>,
    /// The host viewports, in the guest's order, at least one (GZ28d): a
    /// vertex shader that writes the layer and viewport word draws into
    /// the one its high half names, any other into the first.
    pub viewports: Vec<Viewport>,
    /// The scissor of each viewport, in the same order.
    pub scissors: Vec<Rect>,
    /// The depth and stencil state (GZ9b).
    pub zs: zs::State,
    /// The depth bias, when the draw enables it (GZ9c).
    pub depth_bias: Option<zs::DepthBias>,
    /// The host's provoking vertex is the last (GZ9c).
    pub provoking_last: bool,
    /// How the host fills the draw's triangles, the width of its lines,
    /// and its depth clip and clamp (GZ31k, [`raster`]).
    pub raster: Raster,
    /// The sorted keys of the draw's table of computed textures, padded
    /// with [`translate::EMPTY_KEY`] to [`translate::table_entries`]; empty
    /// for a draw with no table (GZ24).
    pub keys: Vec<u64>,
    /// The occlusion query the draw counts into, if any (GD21, GZ25).
    pub occlusion: Option<Occlusion>,
}

/// The occlusion query of a draw (GD21, GZ25): the `Visibility mode` of
/// `Fragment control` and the slot of the job's result buffer that
/// `Fragment occlusion query` names. What the GPU writes into the slot is
/// not stated in the sources read (GU17), so the model does what both
/// drivers read back (D6): a counting query adds the samples that passed
/// to the 64-bit slot, and a boolean query sets the slot to 1 when any
/// sample passed and leaves it as it was when none did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Occlusion {
    /// `Counting`, else `Boolean`.
    pub counting: bool,
    /// The index of the slot, in 64-bit words from `isp_oclqry_base`.
    pub index: u32,
}

impl Occlusion {
    /// The slot after a draw whose host query gave `samples`.
    pub fn apply(self, slot: u64, samples: u64) -> u64 {
        match (self.counting, samples) {
            (true, _) => slot.wrapping_add(samples),
            (false, 0) => slot,
            (false, _) => 1,
        }
    }
}

/// The occlusion query of the PPP state `ppp`: `None` for the visibility
/// mode `None`, and a mode with no `Fragment occlusion query` word is
/// refused by name.
pub fn occlusion(ppp: &vdm::PppState) -> Result<Option<Occlusion>, String> {
    let mode = ppp
        .part(Part::FragmentControl)
        .map_or(0, |c| c.get("Visibility mode"));
    let counting = match mode {
        0 => return Ok(None),
        2 => true,
        3 => false,
        other => return Err(format!("a visibility mode of {other}")),
    };
    let index = ppp
        .part(Part::OcclusionQuery)
        .ok_or("a visibility mode with no Fragment occlusion query word")?
        .get("Index") as u32;
    Ok(Some(Occlusion { counting, index }))
}

impl Draw {
    /// Whether the draw tests or writes depth.
    pub fn uses_depth(&self) -> bool {
        self.zs.depth_compare != Compare::Always || self.zs.depth_write
    }

    /// Whether the host draws lines for the draw (GZ31k): a draw of lines,
    /// or of triangles in the polygon mode `Line`, whose width is then
    /// [`Raster::line_width`].
    pub fn draws_lines(&self) -> bool {
        matches!(self.topology, Topology::Lines | Topology::LineStrip)
            || self.raster.polygon == PolygonMode::Line
    }
}

/// The depth and stencil attachment of a job (GZ9b): which aspects the
/// render pass has, and the buffers in guest memory behind them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZsPlan {
    pub depth: bool,
    pub stencil: bool,
    pub buffers: zs::Buffers,
    /// The framebuffer, the size of the buffers.
    pub width: u32,
    pub height: u32,
    /// The samples of the render pass, 1, 2 or 4 (GZ26b2d): a buffer of
    /// several holds a pixel's samples side by side, as a multisampled
    /// render target does.
    pub samples: u32,
    /// The layers of the render (GZ32q): each layer of a buffer is one of
    /// [`ZsPlan::image`] at its own address, [`zs::Buffer::layer_stride`]
    /// bytes after the layer before, and its metadata
    /// [`zs::Buffer::meta_layer_stride`] bytes after the layer before's.
    pub layers: u32,
}

impl ZsPlan {
    /// The plan of a render of `layers` layers (GZ32q). Refused by name: a
    /// layered multisampled buffer, which the host's read-back of samples
    /// does not draw by layer, and a buffer whose layers overlap, by its
    /// values or its metadata.
    pub fn of_layers(self, layers: u32) -> Result<ZsPlan, String> {
        if layers <= 1 {
            return Ok(ZsPlan { layers: 1, ..self });
        }
        if self.samples > 1 {
            return Err(format!(
                "a render of {layers} layers with a depth or stencil buffer of {} samples, which the renderer does not draw by layer (GZ32q)",
                self.samples
            ));
        }
        for (what, stencil, b) in [
            ("depth", false, self.buffers.depth),
            ("stencil", true, self.buffers.stencil),
        ] {
            let Some(b) = b else { continue };
            let span = self.image(stencil, 0).span() as u64;
            if b.layer_stride < span {
                return Err(format!(
                    "a {what} buffer of {layers} layers {:#x} bytes apart, under the {span:#x} bytes of a layer",
                    b.layer_stride
                ));
            }
            if b.compressed {
                let meta = zs::meta_size(&self.meta_tree(stencil)?) as u64;
                if b.meta_layer_stride < meta {
                    return Err(format!(
                        "a compressed {what} buffer of {layers} layers whose metadata is {:#x} bytes apart, under the {meta:#x} bytes of a layer's",
                        b.meta_layer_stride
                    ));
                }
            }
        }
        Ok(ZsPlan { layers, ..self })
    }

    /// The buffer in guest memory of the depth (`stencil` false) or the
    /// stencil, as an image of the GPU tiling: a target of the bytes of a
    /// value, for [`Target::load`] and [`Target::store`].
    pub fn image(&self, stencil: bool, address: u64) -> Target {
        let format = match (stencil, self.buffers.depth_format) {
            (true, _) => target::Format::R8Unorm,
            (false, zs::DepthFormat::Float32) => target::Format::R32Float,
            (false, zs::DepthFormat::Unorm16) => target::Format::R8G8Unorm,
        };
        Target {
            index: 0,
            format,
            layout: target::Layout::GpuTiled,
            width: self.width,
            height: self.height,
            address,
            view: target::View {
                samples: self.samples,
                ..target::View::PLAIN
            },
        }
    }

    /// The bytes of one value of the depth (`stencil` false) or the
    /// stencil buffer.
    pub fn value_bytes(&self, stencil: bool) -> u32 {
        match (stencil, self.buffers.depth_format) {
            (true, _) => 1,
            (false, zs::DepthFormat::Float32) => 4,
            (false, zs::DepthFormat::Unorm16) => 2,
        }
    }

    /// The layout of the metadata of the compressed depth (`stencil`
    /// false) or stencil buffer (GZ9c): of a multisampled one, of the
    /// buffer in samples, a 4-sample pixel 2 by 2 of them and a 2-sample
    /// pixel 1 by 2, as a render target's (GZ26b2d).
    pub fn meta_tree(&self, stencil: bool) -> Result<super::miptree::Miptree, String> {
        let (sx, sy) = match self.samples {
            4 => (2, 2),
            2 => (1, 2),
            _ => (1, 1),
        };
        zs::meta_tree(self.value_bytes(stencil), self.width * sx, self.height * sy)
    }
}

/// How a render past its budget of steps runs (GD30 and GD31 of GZ32l,
/// design row GZ31t).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderParts {
    /// No fragment program stores: the render runs whole first, and when
    /// the render's count refuses it, again in parts by screen regions.
    /// Nothing of it has reached guest RAM, because the write-back has not
    /// run.
    AfterRefusal,
    /// A fragment program stores, and a fragment that has stored cannot
    /// run again: the render runs in parts from the start and no part
    /// runs twice.
    FromTheStart,
    /// The render is not split, for the reason named: it keeps the
    /// refusal by name.
    Never(&'static str),
}

/// [`Plan::push_bytes`] of a draw with the shaders `vs` and `fs`.
pub fn push_bytes(vs: &Shader, fs: &Shader) -> u32 {
    let either = |of: fn(&Shader) -> bool| of(vs) || of(fs);
    if fs.general.is_some() {
        translate::GENERAL_PUSH_BYTES
    } else if fs.planes.is_some() {
        translate::PLANES_PUSH_BYTES
    } else if either(|s| s.steps || s.texture_check) || vs.point_check || fs.call_check {
        translate::STEPS_PUSH_BYTES
    } else if either(|s| s.computed_push) {
        translate::COMPUTED_PUSH_BYTES
    } else if either(|s| s.push) {
        translate::PUSH_BYTES
    } else {
        0
    }
}

/// The draws of a fragment job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub shaders: Vec<Shader>,
    pub draws: Vec<Draw>,
    /// The depth and stencil attachment, when a draw uses one or the job
    /// loads or stores a buffer.
    pub zs: Option<ZsPlan>,
    /// `isp_oclqry_base`, the job's buffer of occlusion results (GD21):
    /// a VA of the context, 0 when the job names none.
    pub occlusion_base: u64,
    /// G376: the places of the tile that no stored attachment has, as the
    /// programs of the pass know them.
    pub places: Vec<background::Unstored>,
}

impl Plan {
    /// Whether a draw's shaders read guest memory: it takes the address
    /// table.
    pub fn pushes(&self, d: &Draw) -> bool {
        self.shaders[d.vs].push || self.shaders[d.fs].push
    }

    /// The bytes of a draw's push constants: the address table's, the two
    /// words of a computed texture after them (GZ24), and the budget of a
    /// thread's steps and the address of the status word after those
    /// (#1889).
    /// The viewport of a draw of planes is behind all of them (G1180).
    pub fn push_bytes(&self, d: &Draw) -> u32 {
        push_bytes(&self.shaders[d.vs], &self.shaders[d.fs])
    }

    /// The viewport that the geometry shader of a draw finds its planes in
    /// (G1180, [`translate::PUSH_VIEWPORT`]). Four zeros, with which the
    /// fragment shader keeps the host's varyings, for a draw of several
    /// viewports and for one that does not fill its triangles, whose pixels
    /// can lie outside them.
    pub fn planes_viewport(&self, d: &Draw) -> [f32; 4] {
        match d.viewports[..] {
            [v] if d.raster.polygon == PolygonMode::Fill => [
                v.width / 2.0,
                v.height / 2.0,
                v.x + v.width / 2.0,
                v.y + v.height / 2.0,
            ],
            _ => [0.0; 4],
        }
    }

    /// Whether a shader of a draw samples a texture at a computed offset
    /// (GZ24): its draw takes the probe's buffer and the table's keys,
    /// whatever the size of its push constants (#1889: a draw that also
    /// counts its steps takes [`translate::STEPS_PUSH_BYTES`]).
    pub fn computed(&self, d: &Draw) -> bool {
        self.shaders[d.vs].computed_push || self.shaders[d.fs].computed_push
    }

    /// Whether a shader of a draw counts the steps of its loops (#1889).
    pub fn counts_steps(&self, d: &Draw) -> bool {
        self.shaders[d.vs].steps || self.shaders[d.fs].steps
    }

    /// N3 of GZ33o (#2254): whether the host draws points of `d` at the
    /// size its vertex shader writes, and the shader checks that size
    /// against the host's largest point: a draw of points, or of
    /// triangles in the polygon mode `Point`.
    pub fn checks_points(&self, d: &Draw) -> bool {
        self.shaders[d.vs].point_check
            && (d.topology == Topology::Points || d.raster.polygon == PolygonMode::Point)
    }

    /// G2031: whether a shader of a draw checks the number of a texture that
    /// it takes from a register.
    pub fn checks_textures(&self, d: &Draw) -> bool {
        self.shaders[d.vs].texture_check || self.shaders[d.fs].texture_check
    }

    /// G2210: whether the fragment shader of a draw checks the address of a
    /// function that it calls through a register.
    pub fn checks_calls(&self, d: &Draw) -> bool {
        self.shaders[d.fs].call_check
    }

    /// GD38 (GZ33w): the dependence of the keys of `d`'s two programs.
    pub fn dependence(&self, d: &Draw) -> translate::Dependence {
        self.shaders[d.vs]
            .dependence
            .and(self.shaders[d.fs].dependence)
    }

    /// Whether a draw runs a probe first: a shader of it is in the probe
    /// form (GZ24).
    pub fn probes(&self, d: &Draw) -> bool {
        self.shaders[d.vs].probe.is_some() || self.shaders[d.fs].probe.is_some()
    }

    /// The probe's plan (GZ24): the draws that run a probe, with the
    /// index of each in this plan, or `None` when no draw does. Every
    /// other draw is left out: with colour and depth writes off it would
    /// change nothing the probe reads.
    ///
    /// `quads`: the mask of the quads that its fragment shaders run (G2680).
    pub fn probe_plan(&self, quads: u32) -> Option<(Plan, Vec<usize>)> {
        let at: Vec<usize> = (0..self.draws.len())
            .filter(|n| self.probes(&self.draws[*n]))
            .collect();
        (!at.is_empty()).then(|| (self.probe_plan_of(&at, quads), at))
    }

    /// The probe's plan of the draws `at` alone, each of which runs a probe.
    /// G2210: a draw that calls functions through a register is probed without
    /// its tests of depth and stencil, as the draws that are left out may write
    /// what lets more of its threads pass.
    pub fn probe_plan_of(&self, at: &[usize], quads: u32) -> Plan {
        let draw = |n: &usize| {
            let mut d = self.draws[*n].clone();
            if self.shaders[d.fs].calls.is_some() {
                d.zs = zs::State {
                    depth_compare: Compare::Always,
                    depth_write: false,
                    stencil: None,
                    ..d.zs
                };
            }
            d
        };
        let mut shaders = self.shaders.clone();
        for s in &mut shaders {
            if let Some(word) = s.probe_word {
                let at = word as usize * 4;
                s.uniforms[at..at + 4].copy_from_slice(&quads.to_le_bytes());
            }
        }
        Plan {
            shaders,
            draws: at.iter().map(draw).collect(),
            zs: self.zs,
            occlusion_base: self.occlusion_base,
            places: self.places.clone(),
        }
    }

    /// Whether a shader reads guest memory: the job needs the address
    /// table.
    pub fn needs_table(&self) -> bool {
        self.draws.iter().any(|d| self.pushes(d))
    }

    /// Whether a draw's fragment shader reads the tile: it is issued one
    /// primitive at a time.
    pub fn reads_tile(&self, d: &Draw) -> bool {
        !self.shaders[d.fs].attachments.is_empty()
    }

    /// G86: the render targets that the plan's fragment shaders read at
    /// places of the tile, each once, from a copy of the attachment.
    pub fn tile_copies(&self) -> Vec<u32> {
        let mut rts: Vec<u32> = self
            .draws
            .iter()
            .flat_map(|d| self.shaders[d.fs].tile_copies.iter().copied())
            .collect();
        rts.sort_unstable();
        rts.dedup();
        rts
    }

    /// GZ33c: whether the fragment shader of `d` reads the depth and
    /// stencil attachment, to run its `zs_emit`'s tests.
    pub fn reads_zs_of(&self, d: &Draw) -> bool {
        let fs = &self.shaders[d.fs];
        fs.depth_input || fs.stencil_input
    }

    /// GZ33i (C10 of GZ33d): every sampled texture of the plan's shaders,
    /// their tables' too, of one or two 8-bit unorm channels as a host
    /// image of 16-bit channels ([`sampling::widened_unorm8`]).
    pub fn widen_unorm8(&mut self) {
        for shader in &mut self.shaders {
            for t in shader.textures.iter_mut().chain(shader.table.iter_mut()) {
                t.image = sampling::widened_unorm8(t.image);
            }
        }
    }

    /// GZ33i (C9 of GZ33d): whether the renderer draws `d` a primitive at
    /// a time in renderings of their own, a rendering begun again before
    /// its primitives: a fragment shader that stores a spilled render
    /// target by address (GZ26b4) or reads the depth and stencil
    /// attachment (GZ33c), of a list topology.
    pub fn renders_apart(&self, d: &Draw) -> bool {
        (self.shaders[d.fs].writes_memory || self.reads_zs_of(d))
            && primitive_vertices(d.topology).is_some()
    }

    /// GZ33i (C9 of GZ33d): the host occlusion queries of `d`, in the
    /// order of its primitives. None without a query. A host query does
    /// not span two renderings, so a draw drawn in renderings of their own
    /// ([`Plan::renders_apart`]) has one for each primitive of each
    /// instance, and at least one, and the guest's query is their sum.
    /// Any other draw has one.
    pub fn host_queries(&self, d: &Draw) -> u32 {
        match (d.occlusion, primitive_vertices(d.topology)) {
            (None, _) => 0,
            (Some(_), Some(each)) if self.renders_apart(d) => {
                (d.count / each).saturating_mul(d.instances).max(1)
            }
            (Some(_), _) => 1,
        }
    }

    /// GD21: the host queries of each draw with an occlusion query, the
    /// first and how many, in the order of the draws ([`Plan::host_queries`]).
    /// Their sum is taken in 64 bits and refused by name past
    /// [`MAX_HOST_QUERIES`] (N1 of #2228): each draw's count saturates at
    /// `u32::MAX`, and two of them would wrap a 32-bit sum and size the
    /// query pool too small.
    pub fn host_query_ranges(&self) -> Result<Vec<Option<(u32, u32)>>, String> {
        let mut next = 0u64;
        let mut ranges = Vec::with_capacity(self.draws.len());
        for (n, d) in self.draws.iter().enumerate() {
            if d.occlusion.is_none() {
                ranges.push(None);
                continue;
            }
            let k = u64::from(self.host_queries(d));
            let end = next + k;
            if end > MAX_HOST_QUERIES {
                return Err(format!(
                    "draw {n}: more than the {MAX_HOST_QUERIES} host occlusion queries one job makes"
                ));
            }
            // Both fit: `end` is at most MAX_HOST_QUERIES.
            ranges.push(Some((next as u32, k as u32)));
            next = end;
        }
        Ok(ranges)
    }

    /// GZ33c: whether a draw's fragment shader does.
    pub fn reads_zs(&self) -> bool {
        self.draws.iter().any(|d| self.reads_zs_of(d))
    }

    /// GZ33c: the input attachments of the depth and stencil attachment
    /// the draws' fragment shaders bind, one for each aspect of each.
    pub fn zs_input_count(&self) -> usize {
        self.draws
            .iter()
            .map(|d| {
                let fs = &self.shaders[d.fs];
                usize::from(fs.depth_input) + usize::from(fs.stencil_input)
            })
            .sum()
    }

    /// The render targets the job's draws read that it does not store,
    /// each once with its layout (GZ25d): the host attachments that are not
    /// written back.
    pub fn unstored_reads(&self) -> Vec<(u32, background::TileKind)> {
        let mut out: Vec<(u32, background::TileKind)> = Vec::new();
        for d in &self.draws {
            for (rt, kind) in &self.shaders[d.fs].unstored {
                if out.iter().all(|(r, _)| r != rt) {
                    out.push((*rt, *kind));
                }
            }
        }
        out.sort_by_key(|(rt, _)| *rt);
        out
    }

    /// Whether a draw is issued one primitive at a time: its fragment
    /// shader reads the tile, or writes a spilled render target by address
    /// (GZ26b4), whose order between primitives the host gives only so, or
    /// reads the depth and stencil attachment for its tests (GZ33j, C9 of
    /// GZ33c), which sees the depth of the draw's earlier primitives only
    /// in a rendering begun after them.
    pub fn split(&self, d: &Draw) -> bool {
        self.reads_tile(d) || self.shaders[d.fs].writes_memory || self.reads_zs_of(d)
    }

    /// Whether draw `n` begins a rendering of its own (GZ30a): the draw
    /// before it has a vertex shader that stores to guest memory, the
    /// transform feedback that Mesa's GL driver writes in the
    /// rasterization shader of a draw and may read as the vertices of the
    /// next draw of the same job. The host orders no store of one draw's
    /// vertex stage before another draw's reads within one rendering, so
    /// the rendering ends after the storing draw and a barrier makes its
    /// stores visible to the draws after it.
    pub fn resumes_before(&self, n: usize) -> bool {
        n > 0 && n <= self.draws.len() && self.shaders[self.draws[n - 1].vs].stores
    }

    /// G448: for each draw the uploads whose memory a fragment shader of an
    /// earlier draw of the pass wrote by address since they were made.
    /// `of_shader` gives the uploads each shader samples and `spans` the
    /// guest memory each upload was made from. On the M1 a texture is
    /// memory, so a draw reads what an earlier draw stored there: macOS's
    /// window server saves the background under the corners of a window
    /// into an image, draws the window over it and puts the corners back
    /// from the image, in one pass. The host samples a copy, which is made
    /// again before such a draw.
    pub fn refreshes(
        &self,
        of_shader: &[Vec<usize>],
        spans: &[Vec<Range<u64>>],
    ) -> Vec<Vec<usize>> {
        let mut stale = vec![false; spans.len()];
        self.draws
            .iter()
            .map(|d| {
                let mut again = Vec::new();
                for u in of_shader[d.vs].iter().chain(&of_shader[d.fs]) {
                    if std::mem::take(&mut stale[*u]) {
                        again.push(*u);
                    }
                }
                let written = &self.shaders[d.fs].written;
                for (stale, spans) in stale.iter_mut().zip(spans) {
                    *stale |= spans
                        .iter()
                        .any(|s| written.iter().any(|w| w.start < s.end && s.start < w.end));
                }
                again
            })
            .collect()
    }

    /// How the render of the job runs past its budget of steps (GD30 and
    /// GD31 of GZ32l, design row GZ31t). `pixels` are those of the render, and
    /// `probe` tells whether it is a probe (GZ24) or the render of the job.
    pub fn render_parts(&self, pixels: u64, probe: bool) -> RenderParts {
        let fragment_steps = self.draws.iter().any(|d| self.shaders[d.fs].steps);
        if !fragment_steps {
            return RenderParts::Never(
                "no fragment program of the render counts its steps, and regions of the screen do not divide vertex work (GD31 of GZ32l)",
            );
        }
        if self.draws.iter().any(|d| self.shaders[d.vs].stores) {
            return RenderParts::Never(
                "a vertex program of the render stores, and its vertex stage would store once for each part (GD31 of GZ32l)",
            );
        }
        if self
            .draws
            .iter()
            .any(|d| !self.shaders[d.fs].tile_copies.is_empty())
        {
            return RenderParts::Never(
                "a fragment program of the render reads other pixels of its tile, which a later part has not drawn yet (G86)",
            );
        }
        if probe {
            // G2511: a part adds its keys to the set that the parts before it
            // left, and a probe draws nothing, so it runs in parts too.
            return match pixels > super::cdm::MAX_PROBE_PART_PIXELS {
                true => RenderParts::FromTheStart,
                false => RenderParts::Never(
                    "the probe of a computed texture over few pixels runs whole (G2511)",
                ),
            };
        }
        // G2650 (card #3641): a memory barrier alone changes nothing, so such a
        // render can start again. Each part of a long program takes the time of
        // the whole render however few pixels it has. Over many pixels the parts
        // cost little beside a whole render that is refused for its steps.
        let barrier = self.draws.iter().any(|d| self.shaders[d.fs].stores);
        if self.writes_memory() || barrier && pixels > super::cdm::MAX_BARRIER_PIXELS {
            RenderParts::FromTheStart
        } else {
            RenderParts::AfterRefusal
        }
    }

    /// Whether a draw of the job has a shader that stores to guest memory,
    /// in either stage.
    pub fn stores(&self) -> bool {
        self.draws
            .iter()
            .any(|d| self.shaders[d.vs].stores || self.shaders[d.fs].stores)
    }

    /// Whether a draw of the job changes guest memory, so that the job may not
    /// run twice (G2395). A memory barrier alone is a store of the host's
    /// ([`stores`](Self::stores)) and changes nothing.
    pub fn writes_memory(&self) -> bool {
        self.draws
            .iter()
            .any(|d| self.shaders[d.vs].writes_memory || self.shaders[d.fs].writes_memory)
    }

    /// The input attachments of the job's draws.
    pub fn attachment_count(&self) -> usize {
        self.draws
            .iter()
            .map(|d| self.shaders[d.fs].attachments.len())
            .sum()
    }
}

/// The vertices of one primitive of `topology`, for a list; `None` for a
/// strip or a fan, whose primitives share vertices.
pub fn primitive_vertices(topology: Topology) -> Option<u32> {
    match topology {
        Topology::Points => Some(1),
        Topology::Lines => Some(2),
        Topology::Triangles | Topology::Rectangles => Some(3),
        Topology::LineStrip | Topology::TriangleStrip | Topology::TriangleFan => None,
    }
}

/// Below this width every host with `wideLines` draws a line whole: Vulkan asks for
/// a `lineWidthRange` up to 8 less the last place of a float.
const WHOLE_LINE: f32 = 8.0;

/// Card #3864: whether the general shader has a geometry shader for a draw of
/// `topology`, as one of lines (`translate::general_lines`). Left to the translator:
/// lines that the host may draw in parts ([`translate::LineParts`]), and those
/// with a `layer` and viewport word or with `clip` distances.
pub fn general_lines(topology: Topology, raster: &Raster, layer: bool, clip: bool) -> bool {
    matches!(topology, Topology::Lines | Topology::LineStrip)
        && raster.line_width < WHOLE_LINE
        && !layer
        && !clip
}

/// The host viewport of a guest one.
pub fn viewport(v: &vdm::Viewport) -> Result<Viewport, String> {
    let [tx, ty, tz] = v.translate;
    let [sx, sy, sz] = v.scale;
    if ![tx, ty, tz, sx, sy, sz].iter().all(|f| f.is_finite()) {
        return Err(format!("a viewport that is not finite: {v:?}"));
    }
    Ok(Viewport {
        x: tx - sx,
        y: ty - sy,
        width: 2.0 * sx,
        height: 2.0 * sy,
        min_depth: tz.clamp(0.0, 1.0),
        max_depth: (tz + sz).clamp(0.0, 1.0),
    })
}

/// The most viewports of a draw: `HK_MAX_VIEWPORTS` of Mesa's Vulkan
/// driver and `PIPE_MAX_VIEWPORTS` of its GL driver (GZ28d).
pub const MAX_VIEWPORTS: usize = translate::MAX_VIEWPORTS as usize;

/// The viewports and scissors the host takes for `draw` (GZ28l, N3 of
/// #1948). A vertex shader that writes the viewport (`writes_viewport`)
/// can name one at or past the draw's count, which Vulkan leaves
/// undefined; the model draws it into viewport 0. The translation reads an
/// index at or past [`MAX_VIEWPORTS`] as 0, and on a host with
/// `multiViewport` (`most`, its `maxViewports`, which Vulkan makes at
/// least 16) each slot past the draw's count, up to [`MAX_VIEWPORTS`], is
/// a copy of the first viewport and its scissor. A host without it takes
/// the draw's own, one viewport, and an index past it stays undefined.
pub fn host_views(draw: &Draw, writes_viewport: bool, most: Option<u32>) -> Views {
    pad_views(&draw.viewports, &draw.scissors, writes_viewport, most)
}

/// [`host_views`] of the viewports `viewports` and their `scissors`.
pub fn pad_views(
    viewports: &[Viewport],
    scissors: &[Rect],
    writes_viewport: bool,
    most: Option<u32>,
) -> Views {
    let (first, rect) = (viewports.first().copied(), scissors.first().copied());
    let (mut viewports, mut scissors) = (viewports.to_vec(), scissors.to_vec());
    if let (true, Some(most), Some(first), Some(rect)) = (writes_viewport, most, first, rect) {
        let slots = MAX_VIEWPORTS.min(most as usize);
        while viewports.len() < slots {
            viewports.push(first);
            scissors.push(rect);
        }
    }
    (viewports, scissors)
}

/// The host viewports of a draw and the scissor of each, in order (GZ28d).
pub type Views = (Vec<Viewport>, Vec<Rect>);

/// The host viewports of the guest's `guest` and the scissor of each, in a
/// framebuffer of `extent`, or `None` when the draw draws nothing (GZ28d).
///
/// With `Scissor enable` (`scissor` is `Some`), viewport `i` takes entry
/// `index + i` of the job's scissor array, which `read` reads: both of
/// Mesa's drivers write one scissor for each viewport, in order, and name
/// the first in `Depth bias/Scissor` (`hk_flush_vp_state`,
/// `agx_upload_viewport_scissor`), so the hardware's choice of the entry
/// by the viewport index is *inferred* from that layout. Without it, each
/// viewport's scissor is the framebuffer.
///
/// A viewport of no area draws nothing. The host takes no such viewport,
/// so in a draw of several it is given as one pixel under an empty
/// scissor; a draw whose every scissor is empty draws nothing.
pub fn views(
    guest: &[vdm::Viewport],
    scissor: Option<Option<u32>>,
    mut read: impl FnMut(u32) -> Result<zs::Scissor, String>,
    extent: (u32, u32),
) -> Result<Option<Views>, String> {
    let mut viewports = Vec::with_capacity(guest.len());
    let mut scissors = Vec::with_capacity(guest.len());
    for (i, v) in guest.iter().enumerate() {
        let v = viewport(v)?;
        if v.width <= 0.0 || v.height == 0.0 {
            viewports.push(Viewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
                min_depth: 0.0,
                max_depth: 1.0,
            });
            scissors.push((0, 0, 0, 0));
            continue;
        }
        let rect = match scissor {
            Some(index) => {
                let index = index.ok_or("Scissor enable with no scissor index")?;
                let s = read(index + i as u32)?;
                let (x, w) = clip(s.min_x, s.max_x, extent.0);
                let (y, h) = clip(s.min_y, s.max_y, extent.1);
                (x, y, w, h)
            }
            None => (0, 0, extent.0, extent.1),
        };
        viewports.push(v);
        scissors.push(rect);
    }
    if scissors.iter().all(|s| s.2 == 0 || s.3 == 0) {
        return Ok(None);
    }
    Ok(Some((viewports, scissors)))
}

/// The host viewport and scissor of a draw under rasterizer discard whose
/// guest viewports draw nothing or are not viewports at all (GZ33h): one
/// pixel under an empty scissor, which the host takes and rasterizes
/// nothing in.
pub fn discard_views() -> Views {
    (
        vec![Viewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            min_depth: 0.0,
            max_depth: 1.0,
        }],
        vec![(0, 0, 0, 0)],
    )
}

/// The part of `[min, max)` inside `[0, size)`, as an origin and a length.
fn clip(min: u32, max: u32, size: u32) -> (u32, u32) {
    let min = min.min(size);
    let max = max.min(size);
    (min, max.saturating_sub(min))
}

/// Whether the draw rasterizes nothing: the `Cull` word's `Rasterizer
/// discard` (GZ33h) or the bits of its vertex state word (G2055).
fn discards(d: &vdm::Draw) -> bool {
    let cull = d.ppp.part(Part::Cull);
    d.vertex.discard || cull.is_some_and(|c| c.flag("Rasterizer discard"))
}

/// Whether no draw of the stream at `stream` rasterizes (G2062): a stream that
/// cannot be read is the plan's to refuse.
pub fn rasterizes_nothing(users: &mut UserVm, slot: u32, stream: u64) -> bool {
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    };
    vdm::walk(&mut read, stream).is_ok_and(|draws| draws.iter().all(discards))
}

/// The draws of the stream at `stream`, for a fragment job that stores
/// `targets` over `extent`, after the background program `bg`.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    bg: Option<&background::Background>,
    extent: (u32, u32),
    stream: u64,
    cache: &mut ShaderCache,
) -> Result<Plan, String> {
    let walked = {
        let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
            users.read(slot, va, buf).map_err(|f| f.to_string())
        };
        vdm::walk(&mut read, stream).map_err(|e| format!("the VDM stream at {stream:#x}: {e}"))?
    };
    cache.pass = general::PassSize {
        width: fragment.width,
        height: fragment.height,
        draws: walked.len(),
    };
    let mut plan = Plan {
        places: bg.map_or_else(Vec::new, |b| b.places.clone()),
        ..Plan::default()
    };
    // G376: what the tile holds where no stored attachment is.
    let mut contents = background::Contents::default();
    if let Some(b) = bg {
        contents.follow(&b.accesses, targets, tile)?;
    }
    let mut known: HashMap<ShaderKey, usize> = HashMap::new();
    let mut index_bytes = 0u64;
    // GZ33j (N2 of #2216): the format of the host's depth attachment, which
    // the draws' own tests follow, from every draw of the job before any
    // is translated.
    let stencils = walked
        .iter()
        .any(|d| zs::state(&d.ppp).is_ok_and(|s| s.stencil.is_some()));
    let host_unorm16 = host_depth_unorm16(&zs::Buffers::of(&fragment.zs)?, stencils);
    for (n, d) in walked.iter().enumerate() {
        let what = |why: String| format!("draw {n}: {why}");
        if let Some(draw) = one(
            users,
            slot,
            fragment,
            targets,
            extent,
            tile,
            d,
            &mut plan.shaders,
            &mut plan.places,
            &mut known,
            &mut index_bytes,
            host_unorm16,
            cache,
        )
        .map_err(what)?
        {
            contents
                .follow(&plan.shaders[draw.fs].accesses, targets, tile)
                .map_err(what)?;
            plan.draws.push(draw);
        }
    }
    log::debug!(
        "apple/agx: the VDM stream at {stream:#x}: {} of its {} draws are drawn",
        plan.draws.len(),
        walked.len()
    );
    plan.zs = zs_plan(fragment, &plan, tile.samples.max(1))?;
    if let Some(z) = &plan.zs
        && plan.draws.iter().any(|d| plan.shaders[d.fs].depth_input)
        && host_depth_unorm16(&z.buffers, z.stencil) != host_unorm16
    {
        // Only a draw the host skips (a rasterizer discard) with a stencil
        // test gets here.
        return Err(
            "a fragment shader runs its depth test for a host depth format the job does not take (GZ33j)"
                .into(),
        );
    }
    plan.occlusion_base = fragment.oclqry_base;
    if fragment.oclqry_base == 0
        && let Some(n) = plan.draws.iter().position(|d| d.occlusion.is_some())
    {
        return Err(format!(
            "draw {n}: an occlusion query in a job whose isp_oclqry_base is 0"
        ));
    }
    split_draws(&mut plan)?;
    pair(users, slot, fragment, targets, tile, &mut plan, cache)?;
    // N1 of #2228: the job's host queries, bounded before a pool is made.
    plan.host_query_ranges()?;
    Ok(plan)
}

/// The draws of `plan` that are issued one primitive at a time
/// ([`Plan::split`]) made lists: a strip or a fan is drawn as the list of
/// its primitives (GZ11e L9), and the primitives of the job are bounded by
/// [`MAX_SPLIT_PRIMITIVES`].
pub fn split_draws(plan: &mut Plan) -> Result<(), String> {
    let mut split = 0u64;
    for n in 0..plan.draws.len() {
        if !plan.split(&plan.draws[n]) {
            continue;
        }
        let d = &mut plan.draws[n];
        if primitive_vertices(d.topology).is_none() {
            // GZ11e L9: the host orders one primitive at a time only in a
            // list, so a strip or a fan is drawn as the list of its
            // primitives, bounded before it is made.
            let budget = (MAX_SPLIT_PRIMITIVES - split) / u64::from(d.instances.max(1));
            let (topology, list) = as_list(
                d.topology,
                d.count,
                d.indices.as_ref(),
                d.provoking_last,
                budget,
            )
            .map_err(|why| format!("draw {n}: {why}"))?;
            if list.count == 0 {
                d.count = 0;
                continue;
            }
            d.topology = topology;
            d.count = list.count;
            d.indices = Some(list.data);
        }
        let d = &plan.draws[n];
        let each = primitive_vertices(d.topology).expect("a list");
        split += u64::from(d.count / each) * u64::from(d.instances);
        if split > MAX_SPLIT_PRIMITIVES {
            return Err(format!(
                "more than {MAX_SPLIT_PRIMITIVES} primitives in one job whose fragment shader reads the tile or writes a spilled render target"
            ));
        }
    }
    Ok(())
}

/// The depth and stencil attachment of the job: the buffers its words name,
/// and an aspect for each a draw uses. With no draws it is the buffers the
/// job loads or stores, which the renderer moves without the device (GZ9c).
pub fn zs_plan(fragment: &Fragment, plan: &Plan, samples: u32) -> Result<Option<ZsPlan>, String> {
    let buffers = zs::Buffers::of(&fragment.zs)?;
    let depth = buffers.depth.is_some() || plan.draws.iter().any(Draw::uses_depth);
    let stencil = buffers.stencil.is_some() || plan.draws.iter().any(|d| d.zs.stencil.is_some());
    if !depth && !stencil {
        return Ok(None);
    }
    let z = ZsPlan {
        depth,
        stencil,
        buffers,
        width: fragment.width,
        height: fragment.height,
        samples,
        layers: 1,
    };
    for (what, b) in [("depth", buffers.depth), ("stencil", buffers.stencil)] {
        let Some(b) = b else { continue };
        if b.compressed {
            // GZ9c: the layout of its metadata, refused here when it has
            // none (an image under 16 pixels a side is never compressed).
            z.meta_tree(what == "stencil")
                .map_err(|e| format!("the compressed {what} buffer: {e}"))?;
        }
        if (b.load.is_some() && b.load_tiling != zs::Tiling::Gpu)
            || (b.store.is_some() && b.store_tiling != zs::Tiling::Gpu)
        {
            return Err(format!(
                "a twiddled {what} buffer, which GZ9b does not load or store"
            ));
        }
    }
    Ok(Some(z))
}

/// The bindings by UVS index of the coefficient binding table at `va`, of
/// `count` entries after its header (GZ9b), and whether its flat bindings
/// take the last vertex (GZ9c).
fn read_cf_bindings(
    users: &mut UserVm,
    slot: u32,
    va: u64,
    count: u32,
    outputs: u32,
    halves: Option<translate::Halves>,
) -> Result<(Vec<translate::CfBinding>, bool), String> {
    if count > MAX_CF_BINDINGS {
        return Err(format!("{count} coefficient bindings"));
    }
    let mut raw = vec![0u8; 4 * (1 + count as usize)];
    users
        .read(slot, va, &mut raw)
        .map_err(|f| format!("the coefficient bindings at {va:#x}: {f}"))?;
    let (mut bindings, last) = cf_bindings_of(&raw)?;
    if let Some(halves) = halves {
        let words = cmdbuf::by_name("CF binding header")
            .unpack(&raw[..4])?
            .get("Number of 32-bit slots") as u32;
        place_half_varyings(&mut bindings, reads_z(&raw)?, words, outputs, halves)?;
    }
    Ok((bindings, last))
}

/// Whether an entry of the coefficient binding table `raw` binds the z of the
/// position, which then takes slot 1, before the user varyings.
fn reads_z(raw: &[u8]) -> Result<bool, String> {
    for entry in raw.as_chunks::<4>().0.iter().skip(1) {
        if cmdbuf::by_name("CF binding").unpack(entry)?.get("Source") == 1 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// G464 (card #3027): the 16-bit varyings among `bindings`, moved to the
/// indices where the vertex module has them (`Bindings::uvs_halves`): after
/// the `outputs` words of the UVS. `halves` is from the counts of the draw.
/// A slot is one component, 32-bit ones first, so the header's number of
/// 32-bit slots `words` says the same. A draw whose two sources differ is
/// refused, because its colours would be wrong.
pub fn place_half_varyings(
    bindings: &mut [translate::CfBinding],
    reads_z: bool,
    words: u32,
    outputs: u32,
    halves: translate::Halves,
) -> Result<(), String> {
    let (first, count) = (halves.first, halves.count());
    let user_base = 1 + u32::from(reads_z);
    if words + 4 != first + user_base {
        return Err(format!(
            "16-bit varyings from UVS index {first}, where the coefficient bindings have {words} 32-bit slots, {user_base} of them the position's"
        ));
    }
    for b in bindings.iter_mut().filter(|b| {
        b.slot != translate::SLOT_POS
            && b.slot != translate::SLOT_POINT_COORD
            && b.slot != translate::SLOT_PRIMITIVE_ID
    }) {
        if b.slot >= first {
            let k = b.slot - first;
            if k + b.count > count {
                return Err(format!(
                    "a coefficient binding of 16-bit varyings {k} to {}, of {count}",
                    k + b.count - 1
                ));
            }
            b.slot = outputs + k;
        } else if b.slot + b.count > first {
            return Err(format!(
                "a coefficient binding of UVS index {} and {} components, across the first 16-bit varying at {first}",
                b.slot, b.count
            ));
        }
    }
    Ok(())
}

/// The 16-bit varyings of a draw (G464), after the position and the 32-bit
/// ones.
fn half_varyings(ppp: &vdm::PppState) -> Option<translate::Halves> {
    let counts = |part| {
        let counts = ppp.part(part);
        ["Smooth", "Flat", "Linear"].map(|kind| counts.map_or(0, |c| c.get(kind) as u32))
    };
    let halves = translate::Halves {
        first: 4 + counts(Part::VaryingCounts32).iter().sum::<u32>(),
        counts: counts(Part::VaryingCounts16),
    };
    (halves.count() != 0).then_some(halves)
}

/// The bindings by UVS index of a coefficient binding table, its header
/// and its entries in `raw`, and whether its flat bindings take the last
/// vertex.
pub fn cf_bindings_of(raw: &[u8]) -> Result<(Vec<translate::CfBinding>, bool), String> {
    let count = (raw.len() / 4).saturating_sub(1);
    let mut entries = Vec::with_capacity(count);
    for at in 1..=count {
        let e = cmdbuf::by_name("CF binding").unpack(&raw[4 * at..4 * at + 4])?;
        entries.push((
            e.get("Components") as u32,
            e.get("Shade model"),
            e.get("Source"),
            e.get("Base slot") as u32,
            e.get("Base coefficient register") as u32,
        ));
    }
    // Slot 1 is Z when the shader reads it, and the user varyings follow.
    let reads_z = entries.iter().any(|e| e.2 == 1);
    let user_base = 1 + u32::from(reads_z);
    let mut out = Vec::with_capacity(entries.len());
    let (mut first, mut last) = (false, false);
    for (components, shade, source, base, cf_base) in entries {
        let (slot, offset) = match source {
            0 if base == 0 => (translate::SLOT_POS, 3),
            0 if base >= user_base => (base - user_base + 4, 0),
            0 => return Err(format!("a varying of slot {base}, under the user varyings")),
            1 => (translate::SLOT_POS, 2),
            // GZ30b: `gl_PointCoord`, or a texture coordinate that
            // `sprite_coord_enable` replaces (`agx_link_varyings_vs_fs`).
            2 => (translate::SLOT_POINT_COORD, 0),
            // GZ30e: `VARYING_SLOT_PRIMITIVE_ID` that the vertex stage
            // does not write, which the hardware generates
            // (`agx_link_varyings_vs_fs`).
            3 => (translate::SLOT_PRIMITIVE_ID, 0),
            5 => {
                return Err(
                    "a coefficient source 5 (barycentrics), which no driver of Mesa writes, so no source names its components, and which the host gives only through VK_KHR_fragment_shader_barycentric, which lavapipe lacks (GH4)"
                        .into(),
                );
            }
            other => {
                return Err(format!(
                    "a coefficient source {other}, which the hardware state does not name"
                ));
            }
        };
        // GZ30e (N2 of #1976): the point coordinate and the primitive ID
        // are no varyings of a vertex, so their shade model names no
        // provoking vertex the host must take.
        let of_a_vertex = source == 0;
        let (smooth, perspective) = match shade {
            // G515 (card #3046), mark TR: the animation of a window into the
            // Dock has 5, the perspective model without the bit that the
            // linear one has too. No public source names that bit, so it is
            // taken as unread.
            0x7 | 0x5 => (true, true),
            0x3 => (true, false),
            0x0 => {
                first |= of_a_vertex;
                (false, false)
            }
            // GZ9c: GL's provoking vertex, the last of the primitive.
            0x2 => {
                last |= of_a_vertex;
                (false, false)
            }
            _ if !of_a_vertex => (false, false),
            other => {
                return Err(format!(
                    "a flat varying of the provoking vertex of shade model {other:#x}, which is neither the host's first vertex nor its last"
                ));
            }
        };
        out.push(translate::CfBinding {
            cf_base,
            slot,
            offset,
            count: components,
            smooth,
            perspective,
        });
    }
    if first && last {
        return Err(
            "flat varyings of both the first and the last vertex, of which the host takes one a draw"
                .into(),
        );
    }
    Ok((out, last))
}

/// What the point coordinate of a draw of `topology` reads (GZ30b,
/// GZ30e): in a draw of points, the host's `PointCoord`, from the lower
/// left when the object type is `Point sprite UV=10`, which Mesa's GL
/// driver writes for `PIPE_SPRITE_COORD_LOWER_LEFT`
/// (`agx_point_object_type`), and from the upper left for `UV=01` and a
/// state with no such word, as the host's `PointCoord` is. In any other
/// draw nothing: the host rasterizes points only in a draw of points (its
/// polygon mode is always fill), and its `PointCoord` is undefined
/// outside one ([`translate::PointCoord`]).
pub fn point_coord(topology: Topology, ppp: &vdm::PppState) -> translate::PointCoord {
    if topology != Topology::Points {
        return translate::PointCoord::NotPoints;
    }
    if ppp
        .part(Part::FrontFace2)
        .is_some_and(|p| p.get("Object type") == 0x2)
    {
        translate::PointCoord::LowerLeft
    } else {
        translate::PointCoord::UpperLeft
    }
}

/// The UVS index that a vertex shader of a draw of `topology` writes its
/// point size at, of `index`, where Mesa puts it (`agx_uvs.h`), in a draw
/// whose state selects one: `None` in a draw that draws no points.
///
/// G85 (card #2957, GPU YC20), mark TR (HM4): a draw of triangles of the
/// window server's selects a point size, and its fragment shader reads the
/// UVS index of it as the last component of a varying. Nothing but a point
/// has a size, so there the word is a varying as any other. A triangle in
/// the polygon mode `Point` is drawn as points. An index past the host's
/// locations stays the point size, which needs no location: no fragment
/// shader could read it.
pub fn point_size_index(topology: Topology, raster: &Raster, index: u32) -> Option<u32> {
    let points = topology == Topology::Points || raster.polygon == PolygonMode::Point;
    (points || index >= translate::UVS_LIMIT).then_some(index)
}

/// The fragment shader a draw runs: none when the PPP state names none,
/// and none when its second Fragment Control word sets `Tag write
/// disable` (GZ28m, F16). Mesa's linker marks a fragment program that
/// writes nothing (`tag_write_disable`, a depth-only clear of `vk_meta`)
/// a no-op, and its Vulkan driver then writes no Fragment Shader words
/// (`hk_flush_ppp_state`: `dirty.fragment_shader &= !no_op`), so the words
/// in the state are the previous draw's program, which the hardware does
/// not run: the tag write disable skips the fragment program. Read for
/// facts under D3 (`agx_linker.c`, `hk_cmd_draw.c` at `mesa-26.3.1`).
pub fn drawn_fragment_shader(ppp: &vdm::PppState) -> Option<vdm::FragmentShader> {
    let no_op = ppp
        .part(Part::FragmentControl2)
        .is_some_and(|c| c.flag("Tag write disable"));
    if no_op { None } else { ppp.fragment_shader }
}

/// G44 and G61 (card #2943), mark TR (HM4): why a draw of `topology` is
/// not one that a rectangle of three corners models. The window server's
/// draws of primitive 13 have the object type 7, no index buffer, and
/// groups of three vertices; a draw of another form is refused by name, and
/// so is what the fourth corner has no measured value for. The bits of
/// `Cull 2` that only their draws may have (G60) are refused in others.
pub fn check_rectangles(
    topology: Topology,
    d: &vdm::Draw,
    raster: &Raster,
    clips: bool,
) -> Result<(), String> {
    let typed = [Part::FrontFace2, Part::BackFace2]
        .map(|p| d.ppp.part(p).is_some_and(|f| f.get("Object type") == 0x7));
    if topology != Topology::Rectangles {
        let cull = d.ppp.part(Part::Cull2);
        let bit = super::cmdbuf::RECTANGLE_CULL_2.iter().find(|bit| {
            cull.as_ref()
                .is_some_and(|c| super::cmdbuf::bits(c.bytes, **bit, 1) != 0)
        });
        return match (typed, bit) {
            ([false, false], None) => Ok(()),
            ([false, false], Some(bit)) => Err(format!(
                "a draw of primitive {:#x} with bit {bit} of Cull 2 set (G60)",
                d.primitive
            )),
            _ => Err(format!(
                "a draw of primitive {:#x} with the object type of rectangles (G44)",
                d.primitive
            )),
        };
    }
    let why = if typed != [true, true] {
        "without the object type of rectangles".into()
    } else if d.indices.is_some() {
        "with an index buffer".into()
    } else if !d.count.is_multiple_of(3) {
        format!("of {} vertices, which are not three a rectangle", d.count)
    } else if raster.polygon != PolygonMode::Fill {
        "that are not filled".into()
    } else if clips {
        "with user clip distances".into()
    } else {
        return Ok(());
    };
    Err(format!("a draw of rectangles {why} (G61)"))
}

/// The key in a plan's `known` shaders of [`Shader::none`]: no program
/// is at address 0.
const NO_FRAGMENT_SHADER: ShaderKey = (
    false,
    0,
    u64::MAX,
    (0, false),
    None,
    None,
    translate::PositionForm {
        w_clamp: None,
        screen: None,
    },
    None,
);

/// The key of a plan's `known` shaders: the stage, the word list, the
/// link's words and the UVS size, (GZ33c) a fragment shader's tests, and
/// (G51) the form of a vertex shader's position, (G1181) and where the
/// draw's varyings are.
type ShaderKey = (
    bool,
    u64,
    u64,
    (u32, bool),
    Option<translate::Halves>,
    Option<translate::ZsTests>,
    translate::PositionForm,
    Option<translate::Places>,
);

#[allow(clippy::too_many_arguments)]
fn one(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    extent: (u32, u32),
    tile: &Tilebuffer,
    d: &vdm::Draw,
    shaders: &mut Vec<Shader>,
    places: &mut Vec<background::Unstored>,
    known: &mut HashMap<ShaderKey, usize>,
    index_bytes: &mut u64,
    host_unorm16: bool,
    cache: &mut ShaderCache,
) -> Result<Option<Draw>, String> {
    let topology = Topology::of(d.primitive)?;
    let cull = d
        .ppp
        .part(Part::Cull)
        .ok_or("no Cull word in the PPP state")?;
    // GZ33h: a draw under `Rasterizer discard` still runs its vertex
    // shader, whose stores to guest memory are the transform feedback of
    // Mesa's Vulkan driver (the rasterization shader of its geometry
    // shader, `poly_nir_lower_gs.c`, which every pipeline with transform
    // feedback outputs runs). It has no fragment stage, depth bias or
    // occlusion query, and is dropped below when its vertex shader stores
    // nothing.
    // G2055 (card #3484), mark TR: the draws of 27.3.1 that rasterize nothing
    // say so in the vertex state word alone. They name no viewport and no
    // fragment shader.
    let discard = discards(d);
    let cull = Cull {
        front: cull.flag("Cull front"),
        back: cull.flag("Cull back"),
        front_ccw: cull.flag("Front face CCW"),
    };
    let state = zs::state(&d.ppp)?;
    let occlusion = occlusion(&d.ppp)?;
    let mut raster = raster(topology, &d.ppp)?;
    // GZ26b2b: the layer and viewport word, which Mesa selects as both
    // the viewport and the render target (`agx_nir_lower_uvs`).
    let mut layered = false;
    let mut clip = 0;
    if let Some(o) = d.ppp.part(Part::OutputSelect) {
        // GZ31k: the user clip distances.
        clip = clip_planes(|n| o.flag(&format!("Clip distance plane {n}")))?;
        layered = o.flag("Viewport target") || o.flag("Render target");
    }
    check_rectangles(topology, d, &raster, clip != 0)?;
    // G51: a draw in screen space takes no viewport transform, so each of
    // its viewports is the host's of [`position_form`].
    let position = position_form(&d.ppp, extent, clip != 0)?;
    let screen: Option<Vec<vdm::Viewport>> = position
        .screen
        .map(|side| vec![screen_viewport(side); d.ppp.viewports.len().max(1)]);
    if position != translate::PositionForm::default() {
        log::debug!(
            "apple/agx: a draw with w clamped {}, in screen space {} (G51, TR)",
            position.w_clamp.is_some(),
            position.screen.is_some()
        );
    }
    // GZ28d: the viewports of the draw. A vertex shader that writes no
    // layer and viewport word draws into the first, whatever the count.
    let guest = match screen.as_deref().unwrap_or(&d.ppp.viewports) {
        [] if discard => &[],
        [] => return Err("no viewport in the PPP state".into()),
        v if v.len() > MAX_VIEWPORTS => {
            return Err(format!(
                "{} viewports, more than the {MAX_VIEWPORTS} of the guest's drivers",
                v.len()
            ));
        }
        v if layered => v,
        v => &v[..1],
    };
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    };
    // GZ33q: the depth range of each scissor entry read, which is the
    // range a draw that clamps its depth clamps to ([`Raster::clamp_range`]).
    let mut ranges = Vec::new();
    let views = views(
        guest,
        state.scissor.then(|| d.ppp.scissor()),
        |index| {
            let s = zs::read_scissor(&mut read, fragment.zs.scissor_base, index)?;
            ranges.push((s.min_z, s.max_z));
            Ok(s)
        },
        extent,
    );
    raster.clamp_range(&ranges);
    // GZ33h: a draw under rasterizer discard runs its vertex stage
    // whatever its viewports, which Mesa's Vulkan driver programs from
    // whatever the pipeline has, nothing at all when the pipeline discards
    // (`hk_flush_vp_state`): the host takes one pixel under an empty
    // scissor.
    //
    // GZ33m: so does a draw whose every scissor is empty. The hardware
    // runs its vertex stage and rasterizes nothing, as a discarding draw:
    // no fragment, no depth bias and no sample of an occlusion query. Mesa's
    // Vulkan driver gives such a draw for a multistream geometry shader
    // whose rasterization stream is not 0, which it does not discard
    // (`hk_rast_discard`), in a render pass with no attachment, whose
    // render area it clamps the scissors to; the stores of the
    // rasterization shader are the transform feedback of every stream.
    let (discard, (viewports, scissors)) = if discard {
        match views {
            Ok(Some(v)) => (true, v),
            _ => (true, discard_views()),
        }
    } else {
        match views? {
            Some(v) => (false, v),
            None => {
                log::debug!(
                    "apple/agx: a draw whose every scissor is empty runs its vertex stage alone"
                );
                (true, discard_views())
            }
        }
    };
    raster.discard = discard;
    let occlusion = if discard { None } else { occlusion };
    let depth_bias = if state.depth_bias && !discard {
        Some(depth_bias(users, slot, fragment, d)?)
    } else {
        None
    };
    if d.count == 0 || d.instances == 0 {
        log::debug!(
            "apple/agx: a draw of {} vertices and {} instances is dropped",
            d.count,
            d.instances
        );
        return Ok(None);
    }
    let vs_list = d
        .vertex
        .pipeline
        .ok_or("no vertex shader in the VDM state")?;
    let vs_extended = d.vertex.counts.is_some_and(|c| extended(c.samplers));
    // GZ25d: a draw with no fragment shader (a pipeline with no fragment
    // output: the driver binds none) runs with [`Shader::none`]; GZ28m
    // (F16): so does a draw whose fragment shader is a no-op.
    let fs = if discard {
        None
    } else {
        drawn_fragment_shader(&d.ppp)
    };
    // The point size is the last index of the UVS, after the user
    // varyings, when the shader writes one, as Mesa's GL driver always does.
    let outputs = d
        .vertex
        .outputs
        .map(|(n, _)| n)
        .ok_or("no vertex outputs in the VDM state")?;
    // The layer and viewport word follows the point size (`enum
    // uvs_group` of Mesa's `agx_uvs.h`: position, varyings, point size,
    // layer and viewport, clip distances), so it is the index before the
    // clip distances (GZ31k), which are the last of the UVS, and the point
    // size the one before it.
    let clip_first = outputs
        .checked_sub(clip)
        .filter(|first| *first >= 4 || clip == 0)
        .ok_or_else(|| format!("{clip} clip distances in a UVS of {outputs} outputs"))?;
    let layer = if layered {
        Some(clip_first.checked_sub(1).ok_or("a UVS of no outputs")?)
    } else {
        None
    };
    let point_size = match d.ppp.part(Part::OutputSelect) {
        Some(o) if !o.flag("Point size") => None,
        _ => point_size_index(
            topology,
            &raster,
            clip_first
                .checked_sub(1 + u32::from(layered))
                .ok_or("a UVS of no outputs")?,
        ),
    };
    let clip = (clip != 0).then_some((clip_first, clip));
    let halves = half_varyings(&d.ppp);
    // G1181: both programs take the places of the draw's varyings from what
    // the fragment program binds.
    // Card #3851: only then its geometry shader gives the general fragment shader
    // each of its inputs.
    let general = raster.polygon == PolygonMode::Fill
        && matches!(
            topology,
            Topology::Triangles
                | Topology::TriangleStrip
                | Topology::TriangleFan
                | Topology::Rectangles
        )
        || general_lines(topology, &raster, layered, clip.is_some());
    let varying_places = match &fs {
        Some(fs) if fs.cf_binding_count != 0 => {
            let at = fragment.usc_base.wrapping_add(fs.cf_bindings);
            let (bindings, _) =
                read_cf_bindings(users, slot, at, fs.cf_binding_count, outputs, halves)?;
            let words = outputs + halves.map_or(0, |h| h.count());
            translate::Places::of(&bindings, words, layer)?
        }
        _ => None,
    };
    let vs = shader(
        users,
        slot,
        fragment,
        targets,
        tile,
        Stage::Vertex,
        vs_list,
        Link::Vertex {
            point_size,
            layer,
            clip,
            outputs,
            halves,
            position,
            places: varying_places,
            general,
        },
        vs_extended,
        shaders,
        places,
        known,
        cache,
    )?;
    if discard && !shaders[vs].stores {
        log::debug!(
            "apple/agx: a draw that rasterizes nothing (rasterizer discard or every scissor empty) whose vertex shader stores nothing is dropped"
        );
        return Ok(None);
    }
    // GZ33h: Mesa's rasterization shader of a draw that discards may
    // write no position, which no rasterizer reads then.
    if !discard && !shaders[vs].position {
        return Err(format!(
            "the vertex shader at {:#x} writes no position",
            fragment.usc_base.wrapping_add(vs_list)
        ));
    }
    let fs = match fs {
        Some(fs) => shader(
            users,
            slot,
            fragment,
            targets,
            tile,
            Stage::Fragment,
            fs.pipeline,
            Link::Fragment {
                cf_bindings: fs.cf_bindings,
                count: fs.cf_binding_count,
                outputs,
                halves,
                // GZ30b: Mesa's GL driver writes the object type of a
                // point draw from `sprite_coord_mode`
                // (`agx_point_object_type`).
                point_coord: point_coord(topology, &d.ppp),
                zs_tests: zs_tests(&state, host_unorm16)?,
                planes: matches!(
                    topology,
                    Topology::Triangles | Topology::TriangleStrip | Topology::TriangleFan
                ),
                places: varying_places,
                general,
            },
            extended(fs.counts.samplers),
            shaders,
            places,
            known,
            cache,
        )?,
        None => *known.entry(NO_FRAGMENT_SHADER).or_insert_with(|| {
            shaders.push(Shader::none());
            shaders.len() - 1
        }),
    };
    let written = &shaders[vs].varyings;
    if let Some(missing) = shaders[fs]
        .varyings
        .iter()
        .find(|place| !written.contains(place))
    {
        // GZ28m: both programs and the Output Select, for whoever asks the
        // log (F16).
        if log::log_enabled!(log::Level::Debug) {
            let fs_list = d.ppp.fragment_shader.map(|f| f.pipeline);
            log::debug!(
                "apple/agx: a varying mismatch: Output Select {:02x?}, the vertex shader at {vs_list:#x}, the fragment shader at {fs_list:#x?}",
                d.ppp.parts.get(&Part::OutputSelect),
            );
            for (what, list) in [
                ("the vertex shader", Some(vs_list)),
                ("the fragment shader", fs_list),
            ] {
                let Some(list) = list else { continue };
                let va = fragment.usc_base.wrapping_add(list);
                if let Ok(words) = background::usc(users, slot, va, what)
                    && let Ok(program) =
                        background::program(users, slot, fragment.usc_base, &words, what)
                {
                    log_program(
                        &format!("{what} at {va:#x}"),
                        "of a varying mismatch",
                        &program.into(),
                    );
                }
            }
        }
        return Err(format!(
            "the fragment shader reads the varying at location {}, component {}, which the vertex shader does not write (it writes {written:?}, of a UVS of {outputs} with the point size at {point_size:?}, the layer at {layer:?} and the clip distances at {clip:?}; the fragment shader reads {:?}, in a draw of {topology:?})",
            missing.0, missing.1, shaders[fs].varyings
        ));
    }
    let mut count = d.count;
    let indices = match d.indices {
        None => None,
        Some(i) => {
            let need = u64::from(d.count) * u64::from(i.size);
            *index_bytes += need;
            if *index_bytes > MAX_INDEX_BYTES {
                return Err(format!(
                    "index buffers of more than {MAX_INDEX_BYTES} bytes in one job"
                ));
            }
            // GZ28: an index past the buffer's size reads 0. Mesa's Vulkan
            // driver binds a null index buffer as 4 bytes of its zero page
            // and draws its indices from there (`hk_needs_index_robustness`),
            // and lowers every draw that robustness asks to keep inside its
            // buffer in a kernel, so no defined draw sees another value
            // (*inferred*: what the GPU fetches past the size is not known).
            let raw = read_indices(i, need as usize, |va, out| users.read(slot, va, out))
                .map_err(|f| format!("the index buffer at {:#x}: {f}", i.va))?;
            let data = index_data(topology, i, d.vertex.restart_index, &raw)?;
            // GZ18b: the indices a geometry kernel wrote, for whoever asks
            // the log for them.
            log::debug!(
                "apple/agx: a draw of {} indices of {} bytes at {:#x} (restart {}, index {:?}), {} instance(s): {:02x?}",
                d.count,
                i.size,
                i.va,
                i.restart,
                d.vertex.restart_index,
                d.instances,
                &raw[..raw.len().min(64)]
            );
            count = data.count;
            if count == 0 {
                return Ok(None);
            }
            Some(data.data)
        }
    };
    if d.indices.is_none() {
        log::debug!(
            "apple/agx: a draw of {} vertices from {}, {} instance(s)",
            d.count,
            d.start,
            d.instances
        );
    }
    Ok(Some(Draw {
        vs,
        fs,
        topology,
        cull,
        count,
        instances: d.instances,
        start: d.start,
        indices,
        viewports,
        scissors,
        zs: state,
        depth_bias,
        provoking_last: shaders[fs].flat_last,
        raster,
        keys: Vec::new(),
        occlusion,
    }))
}

/// G471 (card #3027), mark TR: the size word of an index list names the last
/// word that the GPU fetches, not the first one past it. macOS writes 8 for
/// the 12 bytes of two triangles of 16-bit indices: the pictures
/// `attribute_indexed*` of `hv/scripts/macos-m1-pictures` lost their last
/// indices against those of a real M1. Mesa writes the whole range, so the
/// word after it is read too, which no defined draw of it uses (GZ28).
const LAST_INDEX_WORD: usize = 4;

/// The `need` bytes of the indices `i`: the size, then the word after it
/// (G471) when `read` has one, and zeros.
pub fn read_indices<E>(
    i: vdm::Indices,
    need: usize,
    mut read: impl FnMut(u64, &mut [u8]) -> Result<(), E>,
) -> Result<Vec<u8>, E> {
    let mut raw = vec![0u8; need];
    let size = need.min(usize::try_from(i.bytes).unwrap_or(need));
    read(i.va, &mut raw[..size])?;
    let last = need.min(size + LAST_INDEX_WORD);
    if size < last && read(i.va + size as u64, &mut raw[size..last]).is_err() {
        // Mesa's range may end with the last page that is mapped.
        raw[size..last].fill(0);
    }
    Ok(raw)
}

/// The indices of a draw as the host takes them, and how many.
pub struct HostIndices {
    pub data: IndexData,
    pub count: u32,
}

/// The index buffer `raw` of a draw of `topology` as the host takes it:
/// 16- or 32-bit indices, 8-bit ones widened. A strip or a fan restarts on
/// the host, which takes only the all-ones index. In a list (GZ18: the
/// geometry kernels of Mesa write 32-bit indices with restart for any
/// topology), a restart ends the primitive it falls in, so the vertices of
/// that primitive before it are dropped with it, and the host draws the
/// list without a restart: exact, as it needs no extension of the host.
pub fn index_data(
    topology: Topology,
    i: vdm::Indices,
    restart_index: Option<u32>,
    raw: &[u8],
) -> Result<HostIndices, String> {
    let all_ones = if i.size == 4 {
        u32::MAX
    } else {
        (1u32 << (8 * i.size)) - 1
    };
    let value = |n: usize| -> u32 {
        let b = &raw[n * i.size as usize..];
        match i.size {
            1 => u32::from(b[0]),
            2 => u32::from(u16::from_le_bytes([b[0], b[1]])),
            _ => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        }
    };
    let n = raw.len() / i.size as usize;
    let wide = i.size == 4;
    let pack = |values: &mut dyn Iterator<Item = u32>| -> Vec<u8> {
        if wide {
            values.flat_map(u32::to_le_bytes).collect()
        } else {
            values.flat_map(|v| (v as u16).to_le_bytes()).collect()
        }
    };
    if !i.restart {
        return Ok(HostIndices {
            data: IndexData {
                bytes: pack(&mut (0..n).map(value)),
                wide,
                restart: false,
            },
            count: n as u32,
        });
    }
    let restart =
        restart_index.ok_or("a primitive restart with no restart index in the VDM state")?;
    if let Some(per) = primitive_vertices(topology) {
        let mut kept: Vec<u32> = Vec::with_capacity(n);
        let mut run = 0usize;
        for v in (0..n).map(value) {
            if v == restart {
                kept.truncate(kept.len() - run % per as usize);
                run = 0;
            } else {
                kept.push(v);
                run += 1;
            }
        }
        kept.truncate(kept.len() - run % per as usize);
        return Ok(HostIndices {
            count: kept.len() as u32,
            data: IndexData {
                bytes: pack(&mut kept.into_iter()),
                wide,
                restart: false,
            },
        });
    }
    if restart != all_ones {
        return Err(format!(
            "a restart index {restart:#x} for indices of {} bytes in a {topology:?}, which the host restarts only on all ones",
            i.size
        ));
    }
    Ok(HostIndices {
        data: IndexData {
            bytes: pack(&mut (0..n).map(|k| {
                let v = value(k);
                if v == all_ones {
                    if wide { v } else { 0xffff }
                } else {
                    v
                }
            })),
            wide,
            restart: true,
        },
        count: n as u32,
    })
}

/// The list a strip or a fan is drawn as when its fragment shader reads the
/// tile (GZ11e L9, F12 of `GZ11-REPORT.md`): the host orders the
/// fragments of one primitive after those of the one before only when each
/// is a draw of its own, which needs a list. Each primitive keeps its
/// vertices, its winding and its provoking vertex as the host's strip or
/// fan gives them (the Vulkan specification's "Primitive Topologies" and
/// `VK_EXT_provoking_vertex`):
///
/// - a line strip's segment `i` is `(i, i + 1)`;
/// - a triangle strip's triangle `i` is `(i, i + 1, i + 2)` when `i` is
///   even; when it is odd the host's order is `(i, i + 2, i + 1)`, whose
///   first vertex is `i`, and with the last vertex provoking it is the
///   rotation `(i + 1, i, i + 2)`, whose last vertex is `i + 2`, the same
///   winding;
/// - a fan's triangle `i` is `(i + 1, i + 2, 0)`, or with the last vertex
///   provoking the rotation `(0, i + 1, i + 2)`.
///
/// A restart (the all-ones index of `indices`) ends a strip or a fan, and
/// the next one starts at its own first vertex. A direct draw's vertices
/// are the indices `0` to `count - 1`, which the host adds to the draw's
/// first vertex as it adds them to an indexed draw's base vertex. The list
/// keeps the width of the indices, 32 bits for a direct draw, and has no
/// restart. More than `budget` primitives are refused before the list is
/// made (GR8). Gives the list's topology and its indices.
pub fn as_list(
    topology: Topology,
    count: u32,
    indices: Option<&IndexData>,
    provoking_last: bool,
    budget: u64,
) -> Result<(Topology, HostIndices), String> {
    let (list, per) = match topology {
        Topology::LineStrip => (Topology::Lines, 2usize),
        Topology::TriangleStrip | Topology::TriangleFan => (Topology::Triangles, 3),
        other => return Err(format!("a {other:?} is already a list")),
    };
    let values: Vec<u32> = match indices {
        Some(i) if i.wide => i
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect(),
        Some(i) => i
            .bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u32::from(u16::from_le_bytes(*c)))
            .collect(),
        None => Vec::new(),
    };
    let restart = indices
        .filter(|i| i.restart)
        .map(|i| if i.wide { u32::MAX } else { 0xffff });
    let direct: Vec<u32>;
    let all: &[u32] = if indices.is_some() {
        &values
    } else {
        // Bounded before the vertices are named: a direct draw of more
        // vertices than the budget's primitives allow is refused here.
        if u64::from(count).saturating_sub(per as u64 - 1) > budget {
            return Err(format!(
                "a {topology:?} of {count} vertices whose fragment shader reads the tile: more than the {MAX_SPLIT_PRIMITIVES} primitives one job issues one at a time"
            ));
        }
        direct = (0..count).collect();
        &direct
    };
    let runs = || all.split(move |v| Some(*v) == restart);
    let primitives: u64 = runs().map(|r| r.len().saturating_sub(per - 1) as u64).sum();
    if primitives > budget {
        return Err(format!(
            "a {topology:?} of {primitives} primitives whose fragment shader reads the tile: more than the {MAX_SPLIT_PRIMITIVES} primitives one job issues one at a time"
        ));
    }
    let mut out: Vec<u32> = Vec::with_capacity(primitives as usize * per);
    for run in runs() {
        for i in 0..run.len().saturating_sub(per - 1) {
            match topology {
                Topology::LineStrip => out.extend([run[i], run[i + 1]]),
                Topology::TriangleStrip => {
                    let (a, b, c) = (run[i], run[i + 1], run[i + 2]);
                    out.extend(match (i % 2 == 0, provoking_last) {
                        (true, _) => [a, b, c],
                        (false, true) => [b, a, c],
                        (false, false) => [a, c, b],
                    });
                }
                _ => {
                    let (h, b, c) = (run[0], run[i + 1], run[i + 2]);
                    out.extend(if provoking_last { [h, b, c] } else { [b, c, h] });
                }
            }
        }
    }
    let wide = indices.is_none_or(|i| i.wide);
    let bytes = if wide {
        out.iter().flat_map(|v| v.to_le_bytes()).collect()
    } else {
        out.iter().flat_map(|v| (*v as u16).to_le_bytes()).collect()
    };
    Ok((
        list,
        HostIndices {
            count: out.len() as u32,
            data: IndexData {
                bytes,
                wide,
                restart: false,
            },
        },
    ))
}

/// The depth bias of a draw that enables it (GZ9c): the entry of the job's
/// array that `Depth bias/Scissor` names, the host's factors, or, where the
/// job's `isp_ctl` has [`zs::DBIAS_IS_INT`], the hardware's integer
/// formula, whose constant is an offset in depth units (GZ25d, GZ25e).
fn depth_bias(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    d: &vdm::Draw,
) -> Result<zs::DepthBias, String> {
    let integer = fragment.zs.isp_ctl & zs::DBIAS_IS_INT != 0;
    let index = d
        .ppp
        .depth_bias()
        .ok_or("Depth bias enable with no depth bias index")?;
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    };
    let b = zs::read_depth_bias(&mut read, fragment.zs.dbias_base, index)?;
    if ![b.constant, b.slope, b.clamp].iter().all(|f| f.is_finite()) {
        return Err(format!("a depth bias that is not finite: {b:?}"));
    }
    Ok(zs::DepthBias { integer, ..b })
}

/// The user clip distances of an Output Select whose plane `n` is
/// `plane(n)` (GZ31k): the count of planes, 0 to that count less one.
/// Mesa names planes 0 to the count less one (`agx_nir_lower_uvs`), so
/// where the distance of another set of planes sits in the UVS is not
/// known, and such a set is refused by name.
pub fn clip_planes(plane: impl Fn(u32) -> bool) -> Result<u32, String> {
    let planes: Vec<u32> = (0..16).filter(|n| plane(*n)).collect();
    let count = planes.len() as u32;
    if planes.iter().zip(0..).any(|(n, want)| *n != want) {
        return Err(format!(
            "an Output Select of the clip distance planes {planes:?}, which are not 0 to {}",
            count - 1
        ));
    }
    Ok(count)
}

/// What a shader of a draw is linked by (GZ9b): a vertex shader by the UVS
/// index of its point size, a fragment shader by its coefficient binding
/// table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    /// A vertex shader: the UVS indices of its point size and of its layer
    /// and viewport word, where it writes them, and `outputs`, the size of
    /// the UVS in the VDM state, the indices a `st_var` whose index is a
    /// register may write (GZ18b).
    Vertex {
        point_size: Option<u32>,
        layer: Option<u32>,
        /// GZ31k: the UVS index of the first user clip distance and the
        /// count of them.
        clip: Option<(u32, u32)>,
        outputs: u32,
        /// G464: the 16-bit varyings ([`half_varyings`]).
        halves: Option<translate::Halves>,
        /// G51: what the draw's `Cull` word makes of the position.
        position: translate::PositionForm,
        /// G1181: where the draw's varyings are ([`translate::Places`]).
        places: Option<translate::Places>,
        /// Card #3851: the general shader may run it.
        general: bool,
    },
    /// A fragment shader: its coefficient binding table and its entries,
    /// and what the draw's point coordinate reads ([`point_coord`]).
    /// GZ28y: `outputs`, the size of the vertex shader's UVS, past which a
    /// binding reads what no vertex shader wrote.
    Fragment {
        cf_bindings: u64,
        count: u32,
        point_coord: translate::PointCoord,
        outputs: u32,
        /// G464: the 16-bit varyings ([`half_varyings`]).
        halves: Option<translate::Halves>,
        /// GZ33c: the draw's depth and stencil tests ([`zs_tests`]).
        zs_tests: Option<translate::ZsTests>,
        /// G1180: a draw of triangles, whose varyings are planes
        /// ([`translate::Planes`]).
        planes: bool,
        /// G1181: where the draw's varyings are ([`translate::Places`]).
        places: Option<translate::Places>,
        /// Card #3736: the general shader may run it, as the draw fills triangles
        /// or rectangles, or is of plain lines ([`general_lines`]).
        general: bool,
    },
}

/// GZ33c (R6 of GZ32r): the depth and stencil tests of a draw of state
/// `state`, which a fragment program's `zs_emit` runs in the program before
/// it writes guest memory (`translate::ZsTests`); `None` where the draw
/// tests neither. A depth is rounded to 16-bit unorm where the job's depth
/// buffer is on the host (`host_unorm16`, [`host_depth_unorm16`]), as the
/// host tests it.
///
/// GZ33j (N2 of #2216): a 16-bit unorm depth with a stencil is a float
/// depth on the host (`D32_SFLOAT_S8_UINT`), whose test compares the depth
/// unrounded. The program then compares it unrounded too, so that the
/// program's test and the host's agree at the edge of a 16-bit step.
pub fn zs_tests(
    state: &zs::State,
    host_unorm16: bool,
) -> Result<Option<translate::ZsTests>, String> {
    let depth = (state.depth_compare != Compare::Always).then_some(state.depth_compare as u8);
    let face = |f: &zs::StencilFace| translate::StencilTest {
        compare: f.compare as u8,
        read_mask: f.read_mask,
        reference: f.reference,
    };
    let stencil = state.stencil.as_ref().map(|(f, b)| [face(f), face(b)]);
    if depth.is_none() && stencil.is_none() {
        return Ok(None);
    }
    Ok(Some(translate::ZsTests {
        depth,
        depth_unorm16: depth.is_some() && host_unorm16,
        stencil,
    }))
}

/// GZ33j (N2 of #2216): whether the host's depth attachment of a job is
/// 16-bit unorm: the job's depth buffer is, and no buffer or draw of it
/// has a stencil (`stencils`), which would make the attachment
/// `D32_SFLOAT_S8_UINT` (the host format of [`ZsPlan`]).
pub fn host_depth_unorm16(buffers: &zs::Buffers, stencils: bool) -> bool {
    buffers.depth_format == zs::DepthFormat::Unorm16 && buffers.stencil.is_none() && !stencils
}

/// Whether a `Sampler states` value is extended: each sampler is followed by
/// its border, 24 bytes a sampler (`agx_translate_sampler_state_count`).
pub fn extended(states: u32) -> bool {
    matches!(states, 6 | 7)
}

/// The descriptor of state slot `n` in `words`, each `stride` bytes apart:
/// the VA, or `None` when no word names the slot.
/// The sampler state slots `words` bind: 0 to the result less one, the
/// size of the array a register sampler of a job with no heap indexes
/// (GZ24, `Bindings::bound_samplers`), at most [`MAX_SLOTS`].
pub fn bound_samplers(words: &UscList) -> u32 {
    words
        .samplers
        .iter()
        .map(|w| w.start.saturating_add(w.count))
        .max()
        .unwrap_or(0)
        .min(MAX_SLOTS)
}

fn slot_va(words: &[TextureWord], n: u32, stride: u64) -> Option<u64> {
    words
        .iter()
        .find(|w| n >= w.start && n < w.start + w.count)
        .map(|w| w.buffer.wrapping_add(u64::from(n - w.start) * stride))
}

/// The sampler state slots that `program` samples through, each with its
/// descriptor. A slot that no word names or that does not read or decode is
/// left out: [`sampled`] refuses it by name.
pub fn program_samplers(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    found: &SlotDescriptors,
    extended: bool,
    program: &Prepared,
) -> Vec<(u32, texture::Sampler)> {
    let slots = program.sampler_slots().iter().copied();
    samplers_of(users, slot, words, found, extended, slots)
}

/// The samplers of all the bound slots, where `program` takes the number of
/// one from a register, and none where it does not (G2470, card #3597).
pub fn register_samplers(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    found: &SlotDescriptors,
    extended: bool,
    program: &Prepared,
) -> Vec<(u32, texture::Sampler)> {
    if !program.sampler_in_register() {
        return Vec::new();
    }
    let slots = 0..bound_samplers(words);
    samplers_of(users, slot, words, found, extended, slots)
}

fn samplers_of(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    found: &SlotDescriptors,
    extended: bool,
    slots: impl Iterator<Item = u32>,
) -> Vec<(u32, texture::Sampler)> {
    let stride = if extended {
        (SAMPLER_SIZE + BORDER_SIZE) as u64
    } else {
        SAMPLER_SIZE as u64
    };
    slots
        .filter_map(|ss| {
            let mut bytes = [0u8; SAMPLER_SIZE];
            match found.samplers.get(&ss) {
                Some(b) => bytes.copy_from_slice(&b[..SAMPLER_SIZE]),
                None => {
                    let at = slot_va(&words.samplers, ss, stride)?;
                    users.read(slot, at, &mut bytes).ok()?;
                }
            }
            Some((ss, texture::decode_sampler(&bytes).ok()?))
        })
        .collect()
}

/// Those of `samplers` that take unnormalised coordinates (card #2918), for
/// [`Bindings::pixel_samplers`].
pub fn pixel_samplers(samplers: &[(u32, texture::Sampler)]) -> Vec<u32> {
    let pixel = samplers.iter().filter(|(_, s)| s.pixel_coordinates);
    pixel.map(|(ss, _)| *ss).collect()
}

/// The range of the values of the texture of descriptor `bytes` that a bicubic
/// sample keeps to, when the module can take its texels.
fn cubic_range(bytes: &[u8]) -> Option<translate::cubic::Range> {
    use translate::cubic::Range;
    let t = texture::decode_texture(bytes).ok()?;
    let chans = sampling::host_format(&t).ok()?.chans;
    // The type of the extended range formats (`sampling::host_format`).
    const XR: u64 = 5;
    // The packed floats, whose channels the host's format does not name.
    const PACKED: [u64; 2] = [0x25, 0x27];
    match chans[0] {
        _ if t.dimension != texture::Dimension::D2 || t.shape.samples != 1 => None,
        _ if t.kind == XR => Some(Range::Extended),
        _ if t.kind == 4 && PACKED.contains(&t.channels) => Some(Range::Any),
        sampling::Chan::Unorm(_) => Some(Range::Unorm),
        sampling::Chan::Snorm(_) => Some(Range::Snorm),
        sampling::Chan::Float(bits) if bits <= 16 => Some(Range::Any),
        // G2555 (card #3640): the M1 does not filter these.
        sampling::Chan::Float(_) => Some(Range::Texel),
        _ => None,
    }
}

/// The word of the range of each texture of `table`
/// ([`translate::cubic::Range::word`]), for a program whose samples of `tags`
/// can be bicubic (G2470, card #3638): at least one, as a sample that misses
/// the table reads the first. Empty for a program with no such sample.
pub fn cubic_words(table: &Table, tags: &[translate::Tag]) -> Result<Vec<u64>, String> {
    if tags.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for (n, (bytes, tag)) in table.textures.iter().zip(&table.tags).enumerate() {
        out.push(match cubic_range(bytes) {
            Some(range) => range.word(),
            None if !tags.contains(tag) => 0,
            None => {
                let format = texture::decode_texture(bytes)
                    .map(|t| format!("{:?} of channels {:#x}, kind {}", t.dimension, t.channels, t.kind));
                return Err(format!(
                    "a bicubic sample of computed texture {n}, which is not a 2D texture of floats or normalised values: {format:?} (G2470)"
                ));
            }
        });
    }
    if out.is_empty() {
        out.push(0);
    }
    Ok(out)
}

/// The samplers of `samplers` that have the bicubic filter, and the textures of
/// `found` that the module can sample through one (G2398, card #3580), for
/// [`Bindings::cubic`]. A sampler with one filter bicubic, a mip filter,
/// coordinates in texels or a mirrored wrap was not seen, and nothing says
/// what it gives (a public measurement found one constant texel with a
/// mirrored one), so it is not here and is refused by name. `bound` has the
/// samplers of [`register_samplers`].
pub fn cubic(
    samplers: &[(u32, texture::Sampler)],
    bound: &[(u32, texture::Sampler)],
    found: &SlotDescriptors,
) -> translate::Cubic {
    use texture::{Filter, MipFilter, Wrap};
    let plain = |w: &Wrap| matches!(w, Wrap::ClampToEdge | Wrap::ClampToBorder | Wrap::Repeat);
    let bicubic = |of: &[(u32, texture::Sampler)]| -> Vec<u32> {
        of.iter()
            .filter(|(_, s)| {
                (s.magnify, s.minify, s.mip) == (Filter::Bicubic, Filter::Bicubic, MipFilter::None)
                    && !s.pixel_coordinates
                    && s.wrap[..2].iter().all(plain)
            })
            .map(|(ss, _)| *ss)
            .collect()
    };
    let (samplers, bound) = (bicubic(samplers), bicubic(bound));
    if samplers.is_empty() && bound.is_empty() {
        return translate::Cubic::default();
    }
    let textures = found.textures.iter();
    let mut textures: Vec<_> = textures
        .filter_map(|(ts, bytes)| Some((*ts, cubic_range(bytes)?)))
        .collect();
    textures.sort_unstable_by_key(|(ts, _)| *ts);
    translate::Cubic {
        samplers,
        bound,
        textures,
    }
}

/// The samples of `program` whose texel the module chooses as the M1 does
/// (G1182, card #3196), for [`Bindings::nearest`]: through those of its
/// `samplers` whose two filters are nearest, of the views of one level that it
/// samples and that have an axis whose size is not a power of two.
pub fn nearest(
    samplers: &[(u32, texture::Sampler)],
    found: &SlotDescriptors,
    program: &Prepared,
) -> translate::Nearest {
    use texture::{Filter, Wrap};
    // The host's sampler of texel coordinates has the filter of `magnify`.
    let pixel: Vec<_> = samplers
        .iter()
        .filter(|(_, s)| s.pixel_coordinates && s.magnify == Filter::Nearest)
        .map(|(ss, _)| *ss)
        .collect();
    let none = translate::Nearest {
        pixel: pixel.clone(),
        ..translate::Nearest::default()
    };
    let samplers: Vec<_> = samplers
        .iter()
        .filter(|(_, s)| {
            (s.magnify, s.minify) == (Filter::Nearest, Filter::Nearest) && !s.pixel_coordinates
        })
        .map(|(ss, s)| {
            let folds = s.wrap.map(|w| match w {
                Wrap::ClampToEdge | Wrap::ClampToBorder => translate::Fold::Edge,
                Wrap::Repeat => translate::Fold::Repeat,
                Wrap::MirroredRepeat => translate::Fold::Mirror,
                Wrap::MirroredClampToEdge | Wrap::ClampGl => translate::Fold::Unknown,
            });
            (*ss, folds)
        })
        .collect();
    if samplers.is_empty() {
        return none;
    }
    let used = program.texture_slots();
    let any = program.texture_in_register();
    let mut textures: Vec<_> = found
        .textures
        .iter()
        .filter(|(ts, _)| any || **ts >= translate::MEMORY_SLOT || used.contains(ts))
        .filter_map(|(ts, bytes)| {
            let t = texture::decode_texture(bytes).ok()?;
            let odd = sampling::odd_axes(&t);
            (t.first_level == t.last_level && odd != 0).then_some((*ts, odd))
        })
        .collect();
    textures.sort_unstable();
    if textures.is_empty() {
        return none;
    }
    translate::Nearest {
        samplers,
        textures,
        pixel,
    }
}

/// The samplers of a background program of interface `i` (G41, card
/// #2929), each from the `Sampler` word of `words` that names its slot. The
/// job's words that size a background program's sampler states are not
/// read, so whether a border follows each sampler is not known: a slot
/// that is not the first of its word, and a sampler of a custom border,
/// are refused by name (GD8).
pub fn background_samplers(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    i: &translate::Interface,
) -> Result<Vec<SamplerUse>, String> {
    let class = i.textures.first().map_or(Class::Float, |t| t.class);
    let mut one = |of: &translate::Sampler| -> Result<HostSampler, String> {
        let ss = of.slot;
        let at = slot_va(&words.samplers, ss, 0).ok_or("no word names it")?;
        if !words.samplers.iter().any(|w| w.start == ss) {
            return Err("it is not the first of its word".into());
        }
        let mut bytes = [0u8; SAMPLER_SIZE];
        users
            .read(slot, at, &mut bytes)
            .map_err(|f| format!("at {at:#x}: {f}"))?;
        let sampler = sampling::sampler_of_program(texture::decode_sampler(&bytes)?, i, Some(of));
        sampling::host_sampler(&sampler, None, class, None)
    };
    i.samplers
        .iter()
        .map(|s| {
            Ok(SamplerUse {
                binding: s.binding,
                sampler: one(s)
                    .and_then(|h| sampling::of_views(h, s))
                    .map_err(|e| format!("sampler {}: {e}", s.slot))?,
            })
        })
        .collect()
}

/// The program of the USC word list at `list` (relative to the heap) for
/// `stage`, translated, with its uniforms, textures and samplers: an index
/// into `shaders`. `extended`: the shader word's samplers carry borders.
#[allow(clippy::too_many_arguments)]
fn shader(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    stage: Stage,
    list: u64,
    link: Link,
    extended: bool,
    shaders: &mut Vec<Shader>,
    places: &mut Vec<background::Unstored>,
    known: &mut HashMap<ShaderKey, usize>,
    cache: &mut ShaderCache,
) -> Result<usize, String> {
    let key = (
        stage == Stage::Vertex,
        list,
        match link {
            Link::Vertex {
                point_size,
                layer,
                clip,
                outputs,
                ..
            } => {
                // GZ31k: the clip distances' count is enough, as they are
                // the last indices of the UVS.
                u64::from(clip.map_or(0, |c| c.1)) << 48
                    | u64::from(outputs) << 32
                    | layer.map_or(0xffff, u64::from) << 16
                    | point_size.map_or(0xffff, u64::from)
            }
            Link::Fragment {
                cf_bindings,
                count,
                point_coord,
                ..
            } => cf_bindings << 10 | (point_coord as u64) << 8 | u64::from(count),
        },
        match link {
            Link::Fragment {
                outputs, planes, ..
            } => (outputs, planes),
            Link::Vertex { .. } => (0, false),
        },
        match link {
            Link::Fragment { halves, .. } | Link::Vertex { halves, .. } => halves,
        },
        match link {
            Link::Fragment { zs_tests, .. } => zs_tests,
            Link::Vertex { .. } => None,
        },
        match link {
            Link::Vertex { position, .. } => position,
            Link::Fragment { .. } => translate::PositionForm::default(),
        },
        match link {
            Link::Fragment { places, .. } | Link::Vertex { places, .. } => places,
        },
    );
    if let Some(at) = known.get(&key) {
        return Ok(*at);
    }
    let source = Source {
        stage,
        list,
        link,
        extended,
    };
    let made = build(
        users, slot, fragment, targets, tile, places, source, None, None, cache,
    )?;
    shaders.push(made);
    known.insert(key, shaders.len() - 1);
    Ok(shaders.len() - 1)
}

/// G25 (card #2906, GPU YC9, Q5 = O1 of the operator), mark TR (HM4):
/// `iterproj` with its `kill` flag (bit 52) in a draw's fragment shader is
/// taken as `iterproj` without it. Seen in the fragment shaders of the
/// window server's draws (YC8 runs m4 and m5; YC9 run f1: 2,670 command
/// streams, each with one such draw). Mesa's table names the flag, its
/// compiler never sets it. Card #3680: it ends the helper pixels, and a real M1
/// draws the same with and without it (`elide_*` and `before_*` of
/// `hv/scripts/macos-m1-bits`). The flag is cleared on each `iterproj` of both
/// parts, and the count returned. [`iter_kill_unread`] does the same for `iter`.
pub fn iterproj_kill_unread(program: &mut vmlab_hv_agx::program::Program) -> usize {
    let mut n = 0;
    let parts = program.preamble.iter_mut().chain([&mut program.main]);
    for ins in parts
        .flatten()
        .filter(|i| i.op == vmlab_hv_agx::isa::Op::Iterproj)
    {
        for (name, value) in ins.mods.iter_mut() {
            if *name == "kill" && *value != 0 {
                *value = 0;
                n += 1;
            }
        }
    }
    n
}

/// G469 (card #3027, decided under question 5 = G25 and question 29 = G370),
/// mark TR: `iter` with its `kill` flag (bit 52) in a draw's fragment shader
/// is taken as `iter` without it. Seen in our own pictures `vary_half4_screen`
/// and `vary_same_half4_screen` of `hv/scripts/macos-m1-pictures`, whose
/// reference is a real M1's. The flag is cleared in both parts, and the
/// count returned.
pub fn iter_kill_unread(program: &mut vmlab_hv_agx::program::Program) -> usize {
    let mut n = 0;
    let parts = program.preamble.iter_mut().chain([&mut program.main]);
    for ins in parts
        .flatten()
        .filter(|i| i.op == vmlab_hv_agx::isa::Op::Iter)
    {
        for (name, value) in ins.mods.iter_mut() {
            if *name == "kill" && *value != 0 {
                *value = 0;
                n += 1;
            }
        }
    }
    n
}

/// G370 (card #3002, GPU YC26, question 29 = O1 of the operator), mark TR
/// (HM4): `dfdx` and `dfdy` with their `kill` flag (bit 46) in a draw's
/// fragment shader are taken without it, as G25 takes that of `iterproj`.
/// Seen in the fragment shaders of the setup's language screen (runs
/// c3002e1 and c3002e3). The applegpu documentation names the flag "Kill
/// helper invocations", and Mesa's table does not have it. A helper
/// invocation writes no pixel, and Vulkan ends it by itself. A real M1 draws
/// the same with and without it (card #3680, `help_derivative` of
/// `hv/scripts/macos-m1-bits`). The flag is cleared in both parts, and the count returned.
pub fn derivative_kill_unread(program: &mut vmlab_hv_agx::program::Program) -> usize {
    use vmlab_hv_agx::isa::Op;
    let mut n = 0;
    let parts = program.preamble.iter_mut().chain([&mut program.main]);
    for ins in parts
        .flatten()
        .filter(|i| matches!(i.op, Op::Dfdx | Op::Dfdy))
    {
        for (name, value) in ins.mods.iter_mut() {
            if *name == "kill" && *value != 0 {
                *value = 0;
                n += 1;
            }
        }
    }
    n
}

/// G2397 (card #3580, decided under question 29 = G370), mark TR: `ldimm32`
/// with its `kill` flag (bit 62) in a draw's fragment shader is taken without
/// it, as [`derivative_kill_unread`] takes that of the derivatives, and for the
/// same reason: a helper invocation writes no pixel. Seen in the fragment
/// shaders of 27.3.1 after the language window. A kernel with it is refused by
/// name. The flag is cleared in both parts, and the count returned.
pub fn ldimm32_kill_unread(program: &mut vmlab_hv_agx::program::Program) -> usize {
    use vmlab_hv_agx::isa::Op;
    let mut n = 0;
    let parts = program.preamble.iter_mut().chain([&mut program.main]);
    for ins in parts.flatten().filter(|i| i.op == Op::Ldimm32) {
        for (name, value) in ins.mods.iter_mut() {
            if *name == "kill" && *value != 0 {
                *value = 0;
                n += 1;
            }
        }
    }
    n
}

/// G28 (card #2914, GPU YC10, Q8 = O1 of the operator), mark TR (HM4):
/// `iterproj` with its `elide` flag (bit 46) in a draw's fragment shader is
/// taken as `iterproj` without it, as G25 takes `kill`. Seen in the
/// fragment shaders of the window server's draws (YC9 run n1: refused by
/// name 742 times, once G25 was taken). Mesa's table names the flag, its
/// compiler never sets it. A real M1 draws the same with and without it, in
/// each kind of interpolation, clamped, with four samples and in front of a
/// derivative or a discard (card #3680, `elide_*` of
/// `hv/scripts/macos-m1-bits`). The flag is cleared on each `iterproj` of both
/// parts, and the count returned. G80 (card #2943, question 20 = option 1 of the operator, mark
/// TR): so is `iter` with it, which was refused until then.
pub fn elide_unread(program: &mut vmlab_hv_agx::program::Program) -> usize {
    use vmlab_hv_agx::isa::Op;
    let mut n = 0;
    let parts = program.preamble.iter_mut().chain([&mut program.main]);
    for ins in parts
        .flatten()
        .filter(|i| matches!(i.op, Op::Iterproj | Op::Iter))
    {
        for (name, value) in ins.mods.iter_mut() {
            if *name == "elide" && *value != 0 {
                *value = 0;
                n += 1;
            }
        }
    }
    n
}

/// The components each render target takes from a fragment shader
/// ([`Shader::writes`]). G86: a shader that reads places of the tile and
/// has no output for a target leaves it as it is.
fn writes_of(i: &translate::Interface, targets: &[Target]) -> Vec<(u32, u32)> {
    let mut writes: Vec<(u32, u32)> = i.outputs.iter().map(|o| (o.rt, o.mask)).collect();
    if !i.tile_copies.is_empty() {
        for t in targets {
            if writes.iter().all(|(rt, _)| *rt != t.index) {
                writes.push((t.index, 0));
            }
        }
    }
    writes
}

/// The shader of `source`, translated, with its uniforms, textures and
/// samplers. With `table`, the descriptors of a draw's keys in their
/// order, it is the real form of a program with a computed texture
/// (GZ24); without, such a program is in the probe form. So is a fragment
/// shader that calls functions through a register (G2210), of which it is made
/// with those at `chosen`, or with those that the cache kept it with last.
#[allow(clippy::too_many_arguments)]
fn build(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    places: &mut Vec<background::Unstored>,
    source: Source,
    table: Option<&Table>,
    chosen: Option<&[u32]>,
    cache: &mut ShaderCache,
) -> Result<Shader, String> {
    let Source {
        stage,
        list,
        link,
        extended,
    } = source;
    let what = match stage {
        Stage::Vertex => "the vertex shader",
        _ => "the fragment shader",
    };
    let va = fragment.usc_base.wrapping_add(list);
    let words = background::usc(users, slot, va, what)?;
    // G40 (card #2928): a fragment shader past `MAX_CODE` is the case that
    // the draw's uniforms reach. Its loads stay loads, so what it reads for
    // a pixel is what memory holds when the draw runs; what decided a branch
    // is what memory held when the draw was translated, as its uniforms are.
    let mut calls = None;
    let program = if stage == Stage::Fragment {
        let taken = background::program_or_case(
            users,
            slot,
            fragment.usc_base,
            &words,
            what,
            super::eot::Loads::Kept,
            chosen,
            cache,
        )?;
        let program = taken.program;
        calls = calls::by_register(&program.main).then_some(taken.chosen);
        background::no_placed_store(&program, &format!("{what} at {va:#x}"))?;
        program
    } else {
        let base = fragment.usc_base;
        background::cached_program(users, slot, base, &words, what, cache)?
    };
    program.log_edits(&format!("{what} at {va:#x}"));
    let found = slot_descriptors(users, slot, &words, &program, &format!("{what} at {va:#x}"))?;
    let heap_samplers = if fragment.sampler_heap == 0 {
        0
    } else {
        fragment.sampler_count
    };
    let cf = match link {
        Link::Fragment {
            cf_bindings,
            count,
            outputs,
            halves,
            ..
        } if count != 0 => read_cf_bindings(
            users,
            slot,
            fragment.usc_base.wrapping_add(cf_bindings),
            count,
            outputs,
            halves,
        )?,
        _ => (Vec::new(), false),
    };
    // G460: a target that the background program did not show as sRGB would
    // hold the linear colour. G2551 (card #3640): the renderer plans the draws
    // again with it as sRGB, when the pass starts it with nothing.
    let encoded = match link {
        Link::Fragment { .. } => background::srgb_in_tile(&program, targets, tile),
        Link::Vertex { .. } => Vec::new(),
    };
    if let Some(rt) = encoded.first().copied() {
        cache.srgb = encoded;
        return Err(format!(
            "{what} at {va:#x}: render target {rt} is srgba8 in the tile, which neither the background program nor the end-of-tile program of the pass says"
        ));
    }
    // GZ24: a texture at a computed offset is the probe form until the
    // draw's probe has run, then the table of the descriptors it found.
    // GD38 (GZ33w): the name a refusal of its table takes.
    let dependence = program
        .dependent_keys()
        .map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    let computed_samples = program
        .computed_samples()
        .map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    let probed = table.is_some();
    let table = table.filter(|_| computed_samples != 0);
    let computed = match table {
        None if !probed && (computed_samples != 0 || calls.is_some()) => Computed::Probe,
        None => Computed::Refused,
        Some(table) => Computed::Table {
            // The sorted keys hold the samplers after the last texture.
            images: match (&calls, table.samplers.len()) {
                (Some(_), 0) => long_table(table.textures.len()),
                _ => table.textures.len(),
            } as u32,
            samplers: table.samplers.len() as u32,
            class: table_class(&table.textures),
        },
    };
    // R1 of GZ25b: a fragment shader's write of a tile offset that no
    // stored attachment has goes to a render target number with no host
    // attachment, where it is discarded, as the background program's
    // (F3 of GZ26b): the attachment of a pass that stores none, or not
    // that one. G376: the number is the pass's for that place, and it has
    // an attachment when a draw reads it.
    let accesses = match link {
        Link::Fragment { .. } => background::unstored_accesses(&program, tile)
            .map_err(|why| format!("{what} at {va:#x}: {why}"))?,
        Link::Vertex { .. } => Vec::new(),
    };
    let (tile_map, mine) = background::unstored_map(&accesses, targets, tile, places)
        .map_err(|why| format!("{what} at {va:#x}: {why}"))?;
    let mut bindings = match link {
        Link::Vertex {
            point_size,
            layer,
            clip,
            outputs,
            halves,
            position,
            places,
            ..
        } => Bindings {
            position,
            places,
            uvs_halves: halves,
            uvs_point_size: point_size,
            uvs_layer: layer,
            uvs_clip: clip,
            uvs_outputs: outputs,
            textures: found.classes.clone(),
            heap_samplers,
            ..Bindings::default()
        },
        Link::Fragment {
            point_coord,
            outputs,
            halves,
            zs_tests,
            planes,
            places,
            ..
        } => Bindings {
            zs_tests,
            planes,
            places,
            uvs_halves: halves,
            point_coord,
            // GZ28y: a binding past the vertex shader's UVS reads 0.
            uvs_outputs: outputs,
            tile: tile_map,
            samples: tile.samples,
            varyings: cf.0.clone(),
            // G86: the tile, for a program that addresses it.
            tile_place: fragment
                .tile_size
                .filter(|_| !tile.layered)
                .map(|tile| translate::TilePlace { tile }),
            tile_before: targets
                .iter()
                .filter(|_| tile.samples == 1 && !tile.layered)
                .map(|t| t.index)
                .collect(),
            uvs_varyings: true,
            // GZ26b3: Mesa's epilog stores a 32-bit float target's words.
            float_targets: targets
                .iter()
                .filter(|t| t.format.is_word_float())
                .map(|t| t.index)
                .collect(),
            // G45: a raw `i16` store of a target of 16-bit floats is its
            // halves, in a draw as in the background program.
            // G376: a place of halves that no attachment has is one too.
            half_targets: targets
                .iter()
                .filter(|t| t.format.has_half_tile())
                .map(|t| t.index)
                .chain(
                    mine.iter()
                        .filter(|p| p.kind == background::TileKind::Half)
                        .map(|p| p.rt),
                )
                .collect(),
            // G2562: the rounding of a packed float target.
            packed_float_targets: background::packed_floats(targets),
            // G2554: a packed unorm target holds 0 to 1.
            packed_unorm_targets: background::packed_unorms(targets),
            // GZ28e: an integer store into a signed target writes signed.
            sint_targets: targets
                .iter()
                .filter(|t| background::class(t.format) == Class::Sint)
                .map(|t| t.index)
                .collect(),
            // GZ31m: a partial store into an integer target loads it first.
            target_components: targets
                .iter()
                .map(|t| (t.index, t.format.components()))
                .collect(),
            textures: found.classes.clone(),
            heap_samplers,
            ..Bindings::default()
        },
    };
    bindings.computed = computed;
    bindings.missed_keys = matches!(computed, Computed::Table { .. });
    if let Some(table) = table {
        bindings.table_classes = table_classes(table).map_err(|e| {
            cache.again |= program.take_copies_apart();
            format!("{what} at {va:#x}: {e}")
        })?;
        // A sample with no class of its own has the table's: with one class the
        // translation is the same for whatever samples the probe saw.
        let class = table_class(&table.textures);
        if bindings.table_classes.iter().all(|(_, c)| *c == class) {
            bindings.table_classes.clear();
        }
    }
    // GZ32c (V11): a level query of a null descriptor reads 0.
    bindings.null_textures = sampling::null_slots(&found.textures);
    if program.texture_in_register() {
        bindings.bound_textures = sampling::bound_textures(&found.textures);
    }
    bindings.bound_samplers = bound_samplers(&words);
    let samplers = program_samplers(users, slot, &words, &found, extended, &program);
    bindings.pixel_samplers = pixel_samplers(&samplers);
    bindings.nearest = nearest(&samplers, &found, &program);
    let bound = register_samplers(users, slot, &words, &found, extended, &program);
    bindings.cubic = cubic(&samplers, &bound, &found);
    // #1889: a draw's shader counts the steps of its loops.
    bindings.count_steps = true;
    bindings.call_words = calls.is_some();
    bindings.copies_apart = program.copies_apart();
    cache.host().set(&mut bindings);
    bindings.mark_writes = true;
    // GZ26b3: the spilled render targets a fragment program writes as
    // images, by address.
    if stage == Stage::Fragment {
        bindings.address_images =
            spilled_images(users, slot, &words, &program, &format!("{what} at {va:#x}"))?;
        // GZ28e: the storage images it loads and writes through state
        // slots, by address too.
        let (images, compressed) = storage_images(&found, &program, &format!("{what} at {va:#x}"))?;
        with_loaded(&mut bindings.address_images, images);
        decompress_loaded(users, slot, &compressed, &format!("{what} at {va:#x}"))?;
    }
    // GZ31j: a vertex shader's storage images, by address.
    if stage == Stage::Vertex {
        let (images, compressed) = storage_images(&found, &program, &format!("{what} at {va:#x}"))?;
        bindings.address_images = images;
        decompress_loaded(users, slot, &compressed, &format!("{what} at {va:#x}"))?;
    }
    // GZ31z: the images of the PBE descriptors at computed offsets; GZ32e
    // (N2 of #2136): a vertex shader's too.
    if let Some(table) = table {
        bind_computed_pbes(&mut bindings, table, &format!("{what} at {va:#x}"))?;
        // GZ32g (N1 of GZ31t): the textures of the table whose image a
        // fragment program also writes, by address, for a load of them.
        if stage == Stage::Fragment {
            let written = written_images(&bindings, &program)
                .map_err(|e| format!("{what} at {va:#x}: {e}"))?;
            for (key, at, image) in computed_loads(table, &written) {
                bindings.address_images.push(image);
                bindings.computed_loads.push((key, at));
            }
        }
    }
    // Card #3736: a long program is data of the general shader, once that is
    // compiled.
    let general = match link {
        Link::Vertex { general: true, .. } | Link::Fragment { general: true, .. } => {
            cache.general(&program, stage, &bindings)
        }
        Link::Fragment { .. } => {
            cache.of_another_kind(program.main.len());
            None
        }
        _ => None,
    };
    let (general, made) = general.map_or((None, None), |(g, made)| (Some(g), Some(made)));
    let made = made.map_or_else(|| cache.translate(&program, stage, &bindings), Ok);
    let t = made.map_err(|e| {
        // The refused program as Mesa's disassembler prints it, for whoever
        // asks the log for it (GZ24: the GL driver's seam).
        log_program(&format!("{what} at {va:#x}"), "refused", &program);
        format!("{what} at {va:#x}: {e}")
    })?;
    if t.interface.stores {
        // GZ18b: a vertex shader that stores is the rasterization shader
        // of a geometry shader; GZ26b3: a fragment shader that stores
        // writes a spilled render target. Its program, for whoever asks
        // the log.
        log_program(&format!("{what} at {va:#x}"), "stores", &program);
    }
    let i = &t.interface;
    let mut unstored = Vec::new();
    match stage {
        // GZ33h: whether a vertex program writes the position is the
        // draw's to check (`Shader::position`).
        Stage::Vertex => {}
        _ => {
            if !i.tiles.is_empty() || !i.images.is_empty() {
                return Err(format!(
                    "{what} at {va:#x} writes an image, which a draw does not"
                ));
            }
            // GZ25d, G376: a read of a tile offset that no stored
            // attachment has is of the render target number of its place,
            // which the host makes an attachment that is not written back.
            for a in &i.attachments {
                if !targets.iter().any(|t| t.index == a.slot) {
                    let Some(place) = mine.iter().find(|p| p.rt == a.slot) else {
                        return Err(format!(
                            "{what} at {va:#x} reads render target {}, which the job does not store",
                            a.slot
                        ));
                    };
                    unstored.push((place.rt, place.kind));
                }
            }
            // G86: the copy is of a stored attachment, in its class.
            for c in &i.tile_copies {
                let format = targets.iter().find(|t| t.index == c.slot).map(|t| t.format);
                if format.map(background::class) != Some(c.class) {
                    return Err(format!(
                        "{what} at {va:#x} reads places of the tile of render target {} as {:?}, which is {format:?} (G86)",
                        c.slot, c.class
                    ));
                }
            }
            for o in i
                .outputs
                .iter()
                .filter(|o| mine.iter().all(|p| p.rt != o.rt))
            {
                let format = targets.iter().find(|t| t.index == o.rt).map(|t| t.format);
                if format.map(background::class) != Some(o.class) {
                    return Err(format!(
                        "{what} at {va:#x} writes render target {} as {:?}, which is {format:?}",
                        o.rt, o.class
                    ));
                }
            }
        }
    }
    let Sampled {
        textures,
        samplers,
        heap,
    } = sampled(
        users,
        slot,
        &words,
        i,
        &found,
        extended,
        fragment.sampler_heap,
        &format!("{what} at {va:#x}"),
    )?;
    let written =
        written_images(&bindings, &program).map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    // GZ24: the table's images, element `i` the texture of key `i`.
    let TableParts {
        textures: table_uses,
        blank: table_blank,
        samplers: table_samplers,
    } = match table {
        Some(table) => table_parts(
            i,
            table,
            &written,
            &bindings.computed_loads,
            &format!("{what} at {va:#x}"),
        )?,
        None => TableParts::default(),
    };
    let cubic_words = match table {
        Some(table) => {
            cubic_words(table, &i.cubic_tags).map_err(|e| format!("{what} at {va:#x}: {e}"))?
        }
        None => Vec::new(),
    };
    let mut uniforms = background::uniforms(users, slot, &words, i.uniform_halves)?;
    background::zero_levels(&uniforms, &i.zero_levels)
        .map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    if i.stores {
        log::debug!(
            "apple/agx: {what} at {va:#x}: the uniforms: {}",
            hex(&uniforms)
        );
    }
    append_residency(users, slot, &mut uniforms, &i.residency, &textures)
        .map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    if let Some((first, count)) = i.call_words {
        append_calls(&mut uniforms, &program.main, first, count);
    }
    if let Some((first, _)) = i.load_words {
        append_load_offsets(&mut uniforms, &program.main, first);
    }
    if let Some(first) = i.target_words {
        append_target(&mut uniforms, first, (fragment.width, fragment.height));
    }
    if let Some(word) = i.probe_word {
        // A probe runs in every quad, unless its plan says another mask.
        uniforms.resize((word as usize + 4) * 4, 0);
    }
    let mut shader = Shader {
        writes: writes_of(i, targets),
        unstored,
        accesses,
        flat_last: cf.1,
        uniforms,
        textures,
        samplers,
        heap,
        calls,
        written: match stage {
            Stage::Vertex => Vec::new(),
            _ => written,
        },
        probe: (computed == Computed::Probe).then_some(source),
        dependence,
        table: table_uses,
        cubic_words,
        table_blank,
        table_samplers,
        ..Shader::translated(&t, stage, &bindings)
    };
    if let Some(g) = &general {
        // What the device reads through the address table, whose size this is.
        let mut word = |at: u64| {
            let mut bytes = [0; 4];
            let read = at >> 39 == 0 && users.read(slot, at, &mut bytes).is_ok();
            if read { u32::from_le_bytes(bytes) } else { 0 }
        };
        general::fit(&mut shader, g, computed == Computed::Probe, &mut word)
            .map_err(|e| format!("{what} at {va:#x}, in the general shader: {e}"))?;
        shader.paired = (stage == Stage::Vertex).then_some(source);
    }
    Ok(shader)
}

/// The descriptors a program may sample (GZ10d, GZ23): each texture slot
/// the USC words name, with the class its `Type` gives the program, and
/// each descriptor the program takes from memory, at a base the word list
/// loads plus an offset the translation knows. Shared by the shaders of a
/// draw and the kernels of a compute job (#1843).
#[derive(Clone, Debug, Default)]
pub struct SlotDescriptors {
    pub textures: HashMap<u32, [u8; TEXTURE_SIZE]>,
    /// GZ31r: the address each of `textures` was read from, which a
    /// written image's texture descriptor lies before
    /// (`WrittenImage::buffer_elements`).
    pub sources: HashMap<u32, u64>,
    pub classes: Vec<(u32, vmlab_hv_agx::translate::Class)>,
    /// The samplers of state stores: 8 bytes, with no border behind them.
    pub samplers: HashMap<u32, [u8; SAMPLER_SIZE]>,
}

/// Each PBE descriptor that an `imgw` of `program` takes from the heap
/// (GZ16e, GZ26b3), read from guest memory at the base the USC `words`
/// fill into its uniform pair plus the offset the translation traced, with
/// the slot of its image by address. A multisampled store of the GL
/// driver's kernels takes its descriptor so, and so do the fragment and
/// background programs of the Vulkan driver for a spilled render target,
/// from the table of `hk_usc_upload_spilled_rt_descs`.
pub fn heap_pbes(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    program: &Prepared,
    what: &str,
) -> Result<Vec<(u32, WrittenImage)>, String> {
    let heap = program.heap_images().map_err(|e| format!("{what}: {e}"))?;
    let Some(top) = heap.iter().map(|h| u32::from(h.base) + 4).max() else {
        return Ok(Vec::new());
    };
    let table = background::uniforms(users, slot, words, top)?;
    if log::log_enabled!(log::Level::Debug) {
        // GZ26b3: the whole table the descriptors are in, from its base,
        // for whoever asks the log.
        let end = heap
            .iter()
            .map(|h| h.offset as usize + image::PBE_SIZE)
            .max();
        for h in heap.iter().filter(|h| h.offset == heap[0].offset) {
            let at = usize::from(h.base) * 2;
            let base = u64::from_le_bytes(table[at..at + 8].try_into().expect("8 bytes"));
            let mut bytes = vec![0u8; end.unwrap_or(0)];
            if users.read(slot, base, &mut bytes).is_ok() {
                log::debug!(
                    "apple/agx: {what}: the descriptor table at u{}, {base:#x}: {}",
                    h.base / 2,
                    hex(&bytes)
                );
            }
        }
    }
    let mut out = Vec::new();
    for h in heap {
        let at = usize::from(h.base) * 2;
        let base = u64::from_le_bytes(table[at..at + 8].try_into().expect("8 bytes"));
        let va = base.wrapping_add(u64::from(h.offset));
        let mut bytes = [0u8; image::PBE_SIZE];
        users.read(slot, va, &mut bytes).map_err(|f| {
            format!(
                "{what}: the PBE descriptor at u{}+{:#x}, {va:#x}: {f}",
                h.base / 2,
                h.offset
            )
        })?;
        log::debug!(
            "apple/agx: {what}: the PBE descriptor at u{}+{:#x}, {va:#x}: {}",
            h.base / 2,
            h.offset,
            hex(&bytes)
        );
        let image = image::decode_pbe(&bytes).map_err(|e| {
            format!(
                "{what}: the PBE descriptor at u{}+{:#x}: {e}",
                h.base / 2,
                h.offset
            )
        })?;
        out.push((h.slot, image));
    }
    Ok(out)
}

/// Bytes as hex, for the debug log.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The images by address of a fragment or background program's spilled
/// render targets (GZ26b3): each PBE descriptor it takes from the heap.
/// GZ26b4: a load of a spilled target (blending into it, Mesa's
/// `load_memory`) fetches through its texture descriptor, the one before
/// its PBE descriptor in the table: the slot of that descriptor names the
/// same image by address, so the load reads what the stores before it
/// wrote and not a copy from before the render pass.
pub fn spilled_images(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    program: &Prepared,
    what: &str,
) -> Result<Vec<translate::AddressImage>, String> {
    let heap = program.heap_images().map_err(|e| format!("{what}: {e}"))?;
    let samples = program.descriptors().map_err(|e| format!("{what}: {e}"))?;
    let pbes = heap_pbes(users, slot, words, program, what)?;
    let mut out = Vec::new();
    for (h, (ts, image)) in heap.iter().zip(pbes) {
        let named = |ts: u32| {
            image
                .address_image(ts, [0, 1, 2, 3])
                .map_err(|e| format!("{what}: the spilled render target of slot {ts}: {e}"))
        };
        out.push(named(ts)?);
        for d in samples.iter().filter(|d| {
            d.kind == translate::DescriptorKind::Texture
                && d.base == h.base
                && d.offset + image::PBE_SIZE as u32 == h.offset
        }) {
            out.push(named(d.slot)?);
        }
    }
    Ok(out)
}

/// The storage images a fragment shader loads (an `smpi` marked `rw`) and
/// writes (an `imgw`) through a state slot (GZ28e): Vulkan's
/// `fragmentStoresAndAtomics`, which dEQP's layered rendering of
/// `secondary_cmd_buffer` takes, an image load and store of the pixel in
/// the layer. The preamble copies each descriptor from the descriptor set
/// into its slot (`found`, GZ23): a texture descriptor for the load and a
/// PBE descriptor for the store. Each is an image by address (GZ16c), as a
/// spilled render target's is (GZ26b3), so a load reads what the stores
/// before it wrote, and the draw's stores reach guest memory behind the
/// watch of the texture cache. Mesa's Vulkan driver never compresses a
/// storage image (`hk_image.c`), so a compressed PBE is refused by name, as
/// is an image in sparse mode.
///
/// GZ32r (B2 of GZ32n): a loaded image is a texture, which can be a
/// compressed one: an input attachment that an earlier render of the
/// subpasses wrote (dEQP's `multisample.misc.multi_subpass`). It is
/// loaded in the layout of an image that is not compressed, and returned
/// with its metadata for [`build`] to decompress in guest memory before
/// the draw runs ([`WrittenImage::loaded`]).
///
/// GZ31j: a vertex shader loads one so too (dEQP's
/// `memory.pipeline_barrier.all`, an image load of the vertex's texel). A
/// vertex shader's `imgw` stays refused by the translation.
///
/// GZ31t: and a load in the memory form, at a base and an offset the
/// translation knows (`translate::memory_image_loads`), is of the slot
/// from `MEMORY_SLOT` whose descriptor `slot_descriptors` read: Mesa's
/// Vulkan driver loads a storage image or a storage texel buffer so in a
/// fragment shader's preamble (dEQP's `binding_model.shader_access` and
/// `descriptor_copy.graphics`).
pub fn storage_images(
    found: &SlotDescriptors,
    program: &Prepared,
    what: &str,
) -> Result<(Vec<translate::AddressImage>, Vec<image::Compressed>), String> {
    let (written, loaded) = program.image_slots().map_err(|e| format!("{what}: {e}"))?;
    let mut loaded = loaded.clone();
    for ts in program
        .memory_image_loads()
        .map_err(|e| format!("{what}: {e}"))?
    {
        if !loaded.contains(ts) {
            loaded.push(*ts);
        }
    }
    let bytes = |ts: u32| {
        found.textures.get(&ts).ok_or_else(|| {
            // N2 of GZ31t: a slot of the memory form is no state slot.
            if ts >= translate::MEMORY_SLOT {
                format!(
                    "{what}: a storage image loaded in the memory form (slot {ts}), whose descriptor no trace read"
                )
            } else {
                format!("{what}: a storage image of state slot {ts}, which no state store fills")
            }
        })
    };
    let mut out = Vec::new();
    for &ts in written {
        let (image, compressed) = image::decode_written(bytes(ts)?)
            .map_err(|e| format!("{what}: the storage image of slot {ts}: {e}"))?;
        if compressed.is_some() {
            return Err(format!(
                "{what}: the storage image of slot {ts}: compressed, which Mesa's Vulkan driver does not make"
            ));
        }
        out.push(
            image
                .address_image(ts, [0, 1, 2, 3])
                .map_err(|e| format!("{what}: the storage image of slot {ts}: {e}"))?,
        );
    }
    let mut compressed = Vec::new();
    for ts in loaded {
        let named = |e: String| format!("{what}: the loaded image of slot {ts}: {e}");
        let t = texture::decode_texture(bytes(ts)?).map_err(named)?;
        let (image, c) = WrittenImage::loaded(&t).map_err(named)?;
        out.push(image.address_image(ts, t.swizzle).map_err(named)?);
        compressed.extend(c);
    }
    Ok((out, compressed))
}

/// GZ32r: add the images a fragment shader loads ([`storage_images`]) to
/// its spilled render targets ([`spilled_images`]). The texture beside a
/// spilled target's PBE is taken as the PBE's image there, but Mesa's
/// Vulkan driver writes the PBE of a multisampled spilled target in the
/// buffer form, a linear 2D image of one sample that the store's own
/// arithmetic addresses (`pack_pbe` of `hk_image_view.c`), while its
/// texture is the multisampled image a load reads (`2d_ms_array`, the
/// blending of dEQP's `multisample.misc.multi_subpass`). A loaded image of
/// more than one sample replaces the spilled image of its slot, which the
/// translation would find first.
pub fn with_loaded(
    spilled: &mut Vec<translate::AddressImage>,
    loaded: Vec<translate::AddressImage>,
) {
    spilled.retain(|a| {
        !loaded
            .iter()
            .any(|l| l.slot == a.slot && l.layout.samples > 1)
    });
    spilled.extend(loaded);
}

/// GZ32r (B2 of GZ32n): decompress in guest memory each compressed image
/// a shader loads by address ([`storage_images`]), as a kernel's is
/// (`compute::decompress`, GZ28b). The fragment job's plan is made when
/// the job runs, after the jobs before it wrote guest memory, and the
/// draws read the image there. The texels mean what they meant (N2 of
/// GZ28j): a reader through the metadata, a render target's load or a
/// sampled texture of the cache, sees the same values before and after.
fn decompress_loaded(
    users: &mut UserVm,
    slot: u32,
    compressed: &[image::Compressed],
    what: &str,
) -> Result<(), String> {
    for c in compressed {
        super::compute::decompress(users, slot, c).map_err(|e| format!("{what}: {e}"))?;
    }
    Ok(())
}

/// GZ31z: the address ranges of the images a shader writes by address
/// (`bindings.address_images`): the spilled render targets and the
/// storage images of its `imgw`s, so a load at a computed offset of one of
/// them is refused ([`table_parts`]). GZ32e: each range is
/// [`written_span`]'s, not the base alone.
pub fn written_images(bindings: &Bindings, program: &Prepared) -> Result<Vec<Range<u64>>, String> {
    let (written, _) = program.image_slots()?;
    let heap = program.heap_images().unwrap_or_default();
    Ok(bindings
        .address_images
        .iter()
        .filter(|a| {
            written.contains(&a.slot)
                || heap.iter().any(|h| h.slot == a.slot)
                || bindings.computed_pbes.iter().any(|(_, s)| *s == a.slot)
        })
        .map(|a| written_span(&a.layout))
        .collect())
}

/// GZ32e (N3 of #2136): the addresses a level of an image by address may
/// occupy, from its base to the end of its last layer: the last row of a
/// linear level, the last row of tiles of a tiled one. A tiled level's
/// padding past its texels is in the range, which only widens the check
/// it serves.
pub fn written_span(l: &translate::TexelLayout) -> Range<u64> {
    let pixel = u64::from(l.bytes) * u64::from(l.samples);
    let level = match l.tiling {
        translate::TexelTiling::Linear { stride } => {
            u64::from(l.height.saturating_sub(1)) * u64::from(stride) + u64::from(l.width) * pixel
        }
        translate::TexelTiling::Tiled {
            tile: (tw, th),
            across,
        } => {
            u64::from(l.height.div_ceil(th.max(1)))
                * u64::from(across)
                * u64::from(tw)
                * u64::from(th)
                * pixel
        }
    };
    let end = u64::from(l.layers.saturating_sub(1))
        .saturating_mul(l.layer_stride)
        .saturating_add(level);
    l.base..l.base.saturating_add(end)
}

/// The [`SlotDescriptors`] of `program` and its USC `words`, read from
/// guest memory; `what` names the program in the errors.
pub fn slot_descriptors(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    program: &Prepared,
    what: &str,
) -> Result<SlotDescriptors, String> {
    // Each texture slot the words name, with the class its `Type` gives the
    // program; decoded in full only where the program samples it.
    let mut descriptors = HashMap::new();
    let mut sources = HashMap::new();
    let mut classes = Vec::new();
    for word in &words.textures {
        for ts in word.start..word.start + word.count {
            if ts >= MAX_SLOTS || descriptors.contains_key(&ts) {
                continue;
            }
            let at = word
                .buffer
                .wrapping_add(u64::from(ts - word.start) * TEXTURE_SIZE as u64);
            let mut bytes = [0u8; TEXTURE_SIZE];
            users
                .read(slot, at, &mut bytes)
                .map_err(|f| format!("{what}: texture {ts} at {at:#x}: {f}"))?;
            classes.push((ts, sampling::class(super::cmdbuf::bits(&bytes, 13, 3))));
            descriptors.insert(ts, bytes);
            sources.insert(ts, at);
        }
    }
    // GZ23: the descriptors the program takes from memory, at a base the
    // word list loads plus an offset the translation knows. A state store
    // runs after the word list, so its descriptor replaces a word's.
    let in_memory = program.descriptors().map_err(|e| format!("{what}: {e}"))?;
    let mut memory_samplers: HashMap<u32, [u8; SAMPLER_SIZE]> = HashMap::new();
    if !in_memory.is_empty() {
        let halves = in_memory
            .iter()
            .map(|d| u32::from(d.base) + 4)
            .max()
            .unwrap_or(0);
        let uniforms = background::uniforms(users, slot, words, halves)?;
        // G2558: the uniforms that the preamble leaves, where it computes a
        // base.
        let left = if in_memory.iter().any(|d| d.written) {
            let filled = background::uniform_halves(users, slot, words)?;
            let mut read = |at, bytes: &mut [u8]| {
                let read = users.read(slot, at, bytes);
                read.map_err(|f| f.to_string())
            };
            super::eot::after_preamble(program, &filled, &mut read)
                .map_err(|why| format!("{what}: the preamble computes a descriptor base: {why}"))?
        } else {
            HashMap::new()
        };
        for d in in_memory {
            let at = usize::from(d.base) * 2;
            let base = if d.written {
                (0..4).try_fold(0u64, |v, n| {
                    let half = left.get(&(d.base + n)).copied().flatten();
                    let half = half.ok_or_else(|| {
                        format!(
                            "{what}: the descriptor base in u{}, which the preamble computes from what the host does not know",
                            d.base >> 1
                        )
                    })?;
                    Ok::<u64, String>(v | u64::from(half) << (16 * n))
                })?
            } else {
                u64::from_le_bytes(uniforms[at..at + 8].try_into().expect("8 bytes"))
            };
            let at = base.wrapping_add(u64::from(d.offset));
            let kind = match d.kind {
                translate::DescriptorKind::Texture => "texture",
                translate::DescriptorKind::Sampler => "sampler",
            };
            let read_err = |f| {
                format!(
                    "{what}: the {kind} descriptor of slot {} at {at:#x} (u{} + {}): {f}",
                    d.slot,
                    d.base >> 1,
                    d.offset
                )
            };
            match d.kind {
                translate::DescriptorKind::Texture => {
                    let mut bytes = [0u8; TEXTURE_SIZE];
                    users.read(slot, at, &mut bytes).map_err(read_err)?;
                    classes.retain(|(ts, _)| *ts != d.slot);
                    classes.push((d.slot, sampling::class(super::cmdbuf::bits(&bytes, 13, 3))));
                    descriptors.insert(d.slot, bytes);
                    sources.insert(d.slot, at);
                }
                translate::DescriptorKind::Sampler => {
                    let mut bytes = [0u8; SAMPLER_SIZE];
                    users.read(slot, at, &mut bytes).map_err(read_err)?;
                    memory_samplers.insert(d.slot, bytes);
                }
            }
        }
    }
    Ok(SlotDescriptors {
        textures: descriptors,
        sources,
        classes,
        samplers: memory_samplers,
    })
}

/// The textures and samplers a translated program samples, by binding, and
/// the job's sampler heap when it indexes it (GD19, GZ23).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sampled {
    pub textures: Vec<TextureUse>,
    pub samplers: Vec<SamplerUse>,
    pub heap: Vec<HostSampler>,
}

/// A texture descriptor decoded, or a null descriptor in the shape `image`
/// declares (GZ31v, S8, [`sampling::null_texture`]) with its descriptor
/// written again in that shape, so the texture cache, which keys a
/// conversion by the descriptor, keeps one host image a shape. G2068 (card
/// #3484), mark TR: the null texture of 27.3.1 ([`texture::is_null`]) is 2D
/// whatever the program samples, a 3D image too, and is shaped so as well.
pub(super) fn null_shaped(
    descriptor: [u8; TEXTURE_SIZE],
    image: &translate::Image,
) -> Result<([u8; TEXTURE_SIZE], texture::Texture), String> {
    let t = texture::decode_texture(&descriptor)?;
    let null = if texture::is_null(&descriptor) {
        sampling::null_as(&t, image)
    } else {
        sampling::null_texture(&t, image)
    };
    Ok(match null {
        Some(null) => {
            let mut packed = [0u8; TEXTURE_SIZE];
            packed.copy_from_slice(&texture::encode_texture(&null));
            (packed, null)
        }
        None => (descriptor, t),
    })
}

/// The [`Sampled`] of a program whose translation's interface is `i`: each
/// texture of `found` decoded with its host image, each sampler from its
/// state store or its USC word (with its border when `extended`), and the
/// heap at `heap_va`. Shared by draws and kernels (#1843).
#[allow(clippy::too_many_arguments)]
pub fn sampled(
    users: &mut UserVm,
    slot: u32,
    words: &UscList,
    i: &translate::Interface,
    found: &SlotDescriptors,
    extended: bool,
    heap_va: u64,
    what: &str,
) -> Result<Sampled, String> {
    let mut textures = Vec::with_capacity(i.textures.len());
    for image in &i.textures {
        let ts = image.slot;
        let descriptor = *found
            .textures
            .get(&ts)
            .ok_or_else(|| format!("{what} samples texture {ts}, which no word names"))?;
        let one = || -> Result<TextureUse, String> {
            let (descriptor, texture) = null_shaped(descriptor, image)?;
            let tree = texture.miptree()?;
            let host = sampling::host_image(&texture, &tree, image)?;
            Ok(TextureUse {
                binding: image.binding,
                descriptor,
                texture,
                image: host,
            })
        };
        textures.push(one().map_err(|e| format!("{what}, texture {ts}: {e}"))?);
    }
    let mut samplers = Vec::with_capacity(i.samplers.len());
    let stride = if extended {
        (SAMPLER_SIZE + BORDER_SIZE) as u64
    } else {
        SAMPLER_SIZE as u64
    };
    // The texture a custom border is packed for, and the class of the
    // fixed borders: known when the shader samples one texture, or textures
    // of one class.
    let pair = match textures.as_slice() {
        [one] => Some(&one.image),
        _ => None,
    };
    let class = match textures.first() {
        Some(first)
            if textures
                .iter()
                .all(|t| t.image.format.class() == first.image.format.class()) =>
        {
            Some(first.image.format.class())
        }
        Some(_) => None,
        None => Some(vmlab_hv_agx::translate::Class::Float),
    };
    // G2064 (card #3484): with textures of several classes, a sampler's fixed
    // border is of the class of those that are sampled through it.
    let class_of = |ss: u32, of: Option<&translate::Sampler>| {
        class.or_else(|| {
            // Each of the two samplers of a slot has its own (G2274).
            let of_slot = of.or_else(|| i.samplers.iter().find(|s| s.slot == ss));
            of_slot.and_then(|s| s.class)
        })
    };
    // The sampler of state slot `ss`: from a state store, or from the word
    // that names the slot. `of`: the module's sampler that it is for, or an
    // element of its array.
    type Of<'a> = Option<&'a translate::Sampler>;
    let one = |users: &mut UserVm, ss: u32, of: Of| -> Result<HostSampler, String> {
        let from_memory = found.samplers.get(&ss).copied();
        let at = match from_memory {
            Some(_) => 0,
            None => slot_va(&words.samplers, ss, stride)
                .ok_or_else(|| "no word names it".to_string())?,
        };
        {
            // A sampler of a state store is 8 bytes with no border behind
            // it: the Vulkan driver emulates a custom border through the
            // heap (GZ23).
            let (bytes, extended) = match from_memory {
                Some(b) => (b.to_vec(), false),
                None => {
                    let mut bytes = vec![0u8; stride as usize];
                    users
                        .read(slot, at, &mut bytes)
                        .map_err(|f| format!("at {at:#x}: {f}"))?;
                    (bytes, extended)
                }
            };
            let sampler = texture::decode_sampler(&bytes[..SAMPLER_SIZE])?;
            let sampler = sampling::sampler_of_program(sampler, i, of);
            let border = if extended {
                Some(texture::decode_border(&bytes[SAMPLER_SIZE..])?)
            } else {
                None
            };
            let uses_border = sampler.wrap.contains(&texture::Wrap::ClampToBorder);
            let class = match class_of(ss, of) {
                Some(c) => c,
                None if !uses_border => vmlab_hv_agx::translate::Class::Float,
                None => {
                    return Err("a border of a sampler for textures of more than one class".into());
                }
            };
            let sampler = match of {
                Some(s) if s.cubic => sampling::of_texels(sampler),
                // G2470: an element of the array that a register names.
                None if i.heap_cubic.contains(&ss) => sampling::of_texels(sampler),
                _ => sampler,
            };
            sampling::host_sampler(&sampler, border, class, pair)
        }
    };
    for s in &i.samplers {
        let ss = s.slot;
        let sampler = one(users, ss, Some(s))
            .and_then(|h| sampling::of_views(h, s))
            .map_err(|e| format!("{what}, sampler {ss}: {e}"))?;
        samplers.push(SamplerUse {
            binding: s.binding,
            sampler,
        });
    }
    let heap = if i.heap_samplers == 0 {
        Vec::new()
    } else if i.heap_bound {
        // GZ24: the bound sampler slots, element `s` slot `s`; a slot no
        // word names takes the first one that is (GR8).
        let mut out = Vec::with_capacity(i.heap_samplers as usize);
        for ss in 0..i.heap_samplers {
            out.push(match slot_va(&words.samplers, ss, stride) {
                Some(_) => Some(
                    one(users, ss, None)
                        .and_then(|h| sampling::check_views(&h, !i.heap_other_views).map(|()| h))
                        .map_err(|e| format!("{what}, sampler {ss}: {e}"))?,
                ),
                None => None,
            });
        }
        let first = out.iter().flatten().next().copied().ok_or_else(|| {
            format!("{what}: a sampler in a register, and no word binds a sampler")
        })?;
        out.into_iter().map(|s| s.unwrap_or(first)).collect()
    } else {
        let mut out = heap(users, slot, heap_va, i.heap_samplers, i, class)
            .map_err(|e| format!("{what}: {e}"))?;
        // G3102 (card #3730): a handle below the heap's first names a bound
        // slot. One that no word binds, or that the host has no sampler for,
        // takes the heap's first, as an entry of the heap does.
        let first = out[0];
        for ss in 0..i.heap_slots {
            let bound = slot_va(&words.samplers, ss, stride).map(|_| {
                one(users, ss, None)
                    .and_then(|h| sampling::check_views(&h, !i.heap_other_views).map(|()| h))
            });
            out.push(match bound {
                Some(Ok(h)) => h,
                Some(Err(why)) => {
                    log::debug!("apple/agx: {what}, sampler {ss} of a register: {why} (G3102)");
                    first
                }
                None => first,
            });
        }
        out
    };
    Ok(Sampled {
        textures,
        samplers,
        heap,
    })
}

/// Whether the `count` samplers that a module of the `what` stage binds by
/// state slot, of which one slot can take two (G2274), are within the `limit`
/// of the host for one stage.
pub fn check_sampler_count(what: &str, count: usize, limit: u32) -> Result<(), String> {
    if count > limit as usize {
        return Err(format!(
            "the {what} module binds {count} samplers, past the host's {limit} of a stage"
        ));
    }
    Ok(())
}

/// A program at the debug level, in chunks of 24 lines that the log keeps
/// whole: each instruction with its offset and bytes, `how` naming why
/// (GZ18b: a program that stores; GZ26b3: one refused). One time for each
/// program (G2677): the recorder of vmlab-hv takes every record, so
/// `log::log_enabled!` is always true there, and a shader of 27.3.1 has
/// thousands of instructions, which each of its draws would print again.
pub fn log_program(what: &str, how: &str, program: &Prepared) {
    if !log::log_enabled!(log::Level::Debug) {
        return;
    }
    let lines = lines_once(program).unwrap_or_default();
    for (n, chunk) in lines.chunks(24).enumerate() {
        log::debug!("apple/agx: {what} {how} ({n}):\n{}", chunk.join("\n"));
    }
}

/// The lines of [`log_program`] the first time they are asked for.
pub(super) fn lines_once(program: &Prepared) -> Option<Vec<String>> {
    if !program.first_print() {
        return None;
    }
    let mut lines = Vec::new();
    for (part, code) in [
        ("preamble", program.preamble.as_deref()),
        ("main", Some(&program.main[..])),
    ] {
        let mut at = 0;
        for ins in code.unwrap_or_default() {
            lines.push(format!("{part} {}", ins.disasm(at)));
            at += ins.len();
        }
    }
    Some(lines)
}

/// The descriptors of a table of computed textures (GZ24): the texture
/// descriptor at each texture key, and the sampler descriptor at each
/// sampler key (GZ28v), each in the order of the sorted keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub textures: Vec<[u8; TEXTURE_SIZE]>,
    /// GZ31z: the tag of each texture's key (`translate::key_tag`): the
    /// sample that read it.
    pub tags: Vec<translate::Tag>,
    /// GZ32g: the key of each texture, with its tag.
    pub keys: Vec<u64>,
    /// GZ31z (U3 of GZ31t): the PBE descriptor at each key of an `imgw` at
    /// an offset the program computes (`translate::key_is_pbe`), with its
    /// key.
    pub pbes: Vec<(u64, [u8; image::PBE_SIZE])>,
    pub samplers: Vec<[u8; SAMPLER_SIZE]>,
}

/// The table of the sorted `keys` of a probe's set (GZ24, GZ28v): the 24
/// bytes of a texture descriptor at each key, and the 8 of a sampler
/// descriptor at each key with [`translate::SAMPLER_KEY`], which sort
/// after every texture's.
///
/// GZ32t (Q2 of GZ32o): keys of which one has a 32-bit offset below zero
/// (`translate::below_zero`) are refused by that name, rung 3 of GD18,
/// before a descriptor is read: such a key is 2^32 past the base, where
/// the job maps nothing or a descriptor the draw does not take.
pub fn read_table(users: &mut UserVm, slot: u32, keys: &[u64]) -> Result<Table, String> {
    if let Some(refusal) = translate::below_zero(keys) {
        return Err(refusal);
    }
    let mut table = Table::default();
    for key in keys {
        if translate::key_is_pbe(*key) {
            let at = translate::key_address(*key);
            let mut bytes = [0u8; image::PBE_SIZE];
            users
                .read(slot, at, &mut bytes)
                .map_err(|f| format!("the PBE descriptor at a computed offset at {at:#x}: {f}"))?;
            table.pbes.push((*key, bytes));
        } else if key & translate::SAMPLER_KEY != 0 {
            let at = key & !translate::SAMPLER_KEY;
            let mut bytes = [0u8; SAMPLER_SIZE];
            users.read(slot, at, &mut bytes).map_err(|f| {
                format!("the descriptor of a sampler at a computed offset at {at:#x}: {f}")
            })?;
            table.samplers.push(bytes);
        } else {
            if !table.samplers.is_empty() {
                return Err(format!("the key {key:#x} of a texture after a sampler's"));
            }
            let at = translate::key_address(*key);
            let mut bytes = [0u8; TEXTURE_SIZE];
            users.read(slot, at, &mut bytes).map_err(|f| {
                format!("the descriptor of a texture at a computed offset at {at:#x}: {f}")
            })?;
            table.textures.push(bytes);
            table.tags.push(translate::key_tag(*key));
            table.keys.push(*key);
        }
    }
    Ok(table)
}

/// The sorted keys of a table padded with [`translate::EMPTY_KEY`] to
/// [`translate::table_entries`], at least one (GZ24).
///
/// GZ31z: the keys of PBE descriptors are not among them: an `imgw` finds
/// its image by address by a key the translation holds.
pub fn padded_keys(mut keys: Vec<u64>) -> Vec<u64> {
    keys.retain(|k| !translate::key_is_pbe(*k));
    if keys.is_empty() {
        keys.push(translate::EMPTY_KEY);
    }
    keys.resize(
        translate::table_entries(keys.len() as u32) as usize,
        translate::EMPTY_KEY,
    );
    keys
}

/// The host samplers of a table's sampler descriptors (GZ28v), for a
/// program that declares an array of `declared` of them: a sampler of a
/// state store is 8 bytes with no border (GZ23), taken for the class of
/// the table's textures; where the probe found none, one default sampler
/// that no key reaches. They compare as `i`, the program's interface, says.
pub fn table_samplers_of(
    table: &Table,
    i: &translate::Interface,
) -> Result<Vec<HostSampler>, String> {
    if i.table_samplers == 0 {
        return Ok(Vec::new());
    }
    let class = table_class(&table.textures);
    let mut out = Vec::with_capacity(table.samplers.len().max(1));
    for (n, bytes) in table.samplers.iter().enumerate() {
        let one = || -> Result<HostSampler, String> {
            let sampler = texture::decode_sampler(bytes)?;
            let sampler = sampling::sampler_of_program(sampler, i, None);
            sampling::host_sampler(&sampler, None, class, None)
        };
        out.push(one().map_err(|e| format!("computed sampler {n}: {e}"))?);
    }
    if out.is_empty() {
        let sampler = texture::decode_sampler(&[0u8; SAMPLER_SIZE])?;
        out.push(sampling::host_sampler(&sampler, None, class, None)?);
    }
    Ok(out)
}

/// What a translation's table binds (GZ24, GZ28v): element `i` of the
/// image array the texture of key `i`, a blank image in the elements past the
/// last key and how many those are, and the samplers of the sampler array.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableParts {
    pub textures: Vec<TextureUse>,
    pub blank: Option<(HostImage, u32)>,
    pub samplers: Vec<HostSampler>,
}

/// How many textures the table has of a shader that calls functions through a
/// register, for `textures` that its probe found (G1613, card #3598): the
/// length is in the module, and the host takes seconds to build this one, so
/// one length serves the draws that differ by some textures. The others are
/// blank and have no key ([`table_parts`]).
fn long_table(textures: usize) -> usize {
    textures.next_power_of_two().max(LONG_TABLE)
}

/// The least length of [`long_table`].
const LONG_TABLE: usize = 128;

/// The [`TableParts`] of `table` for a translation whose interface is
/// `i`. Shared by draws and kernels (GZ28v).
///
/// GZ31z: element `i` is a view of the image type of the tag of key `i`
/// (`translate::Interface::table_tags`). A load (`rw`) of a texture whose
/// image the program also writes, in a range of `written`, is refused
/// by name: the load reads the table's host copy, made before the draw,
/// so it would not see the program's own stores (N1 of GZ31t).
/// GZ32g: unless its key is among `by_address`, the keys
/// ([`computed_loads`]) whose load reads the image by address.
pub fn table_parts(
    i: &translate::Interface,
    table: &Table,
    written: &[Range<u64>],
    by_address: &[(u64, u32)],
    what: &str,
) -> Result<TableParts, String> {
    let mut out = TableParts {
        samplers: table_samplers_of(table, i).map_err(|e| format!("{what}: {e}"))?,
        ..TableParts::default()
    };
    for (n, h) in out.samplers.iter().enumerate() {
        sampling::check_views(h, !i.table_sampler_other_views)
            .map_err(|e| format!("{what}, computed sampler {n}: {e}"))?;
    }
    // GZ28v: a program whose computed state stores are all samplers
    // declares no image table.
    if table.textures.is_empty() && i.table_image.is_none() {
        return Ok(out);
    }
    let image = i
        .table_image
        .ok_or_else(|| format!("{what}: the real form of a computed texture declares no table"))?;
    // G1613: an image of its own, which needs no guest memory: a guest that is
    // not Mesa's has nothing at the address of the null texture.
    let left = i
        .table_images
        .max(1)
        .saturating_sub(table.textures.len() as u32);
    if left > 0 {
        let blank = sampling::blank_image(&image)
            .map_err(|e| format!("{what}, the blank table image: {e}"))?;
        out.blank = Some((blank, left));
    }
    for (n, descriptor) in table.textures.iter().enumerate() {
        let tag = table.tags.get(n).copied().unwrap_or(0);
        let used = i.table_tags.iter().find(|u| u.tag == tag);
        let element = translate::Image {
            binding: translate::TABLE_BINDING + n as u32,
            ..used.map_or(image, |u| u.image)
        };
        // GZ33b (Q3 of GZ32t): the table is the draw's, one for its vertex
        // and fragment programs, so a key of the other program's stage is
        // an element this program never samples: it is bound blank, Mesa's
        // null texture in the shape of the first array. Every tag of one
        // program has its stage's bit, so the program's own tags tell it.
        let other = used.is_none()
            && !i.table_tags.is_empty()
            && i.table_tags
                .iter()
                .all(|u| translate::tag_is_vertex(u.tag) != translate::tag_is_vertex(tag));
        let one = || -> Result<TextureUse, String> {
            if used.is_none() && !other && !i.table_tags.is_empty() {
                return Err(format!(
                    "a key of tag {tag:#x}, which no sample of the program has"
                ));
            }
            let descriptor = if other {
                sampling::blank_descriptor(&element)?
            } else {
                *descriptor
            };
            let (descriptor, texture) = null_shaped(descriptor, &element)?;
            let tree = texture.miptree()?;
            let loaded_by_address = table
                .keys
                .get(n)
                .is_some_and(|k| by_address.iter().any(|(b, _)| b == k));
            // GZ32e (N3 of #2136): a written image that starts before the
            // texture and reaches into it overlaps it too. N3 of #2943: so
            // does one that reaches into the second plane alone.
            let spans = texture::plane_spans(&descriptor, &texture);
            if used.is_some_and(|u| u.load)
                && !loaded_by_address
                && let Some(w) = written
                    .iter()
                    .find(|w| spans.iter().any(|s| w.start < s.end && s.start < w.end))
            {
                return Err(format!(
                    "a load at a computed offset of the image at {:#x}, which the program also writes (at {:#x} to {:#x}): the load reads the table's copy from before the draw, which holds none of the program's stores",
                    texture.address, w.start, w.end
                ));
            }
            let host = sampling::host_image(&texture, &tree, &element)?;
            Ok(TextureUse {
                binding: element.binding,
                descriptor,
                texture,
                image: host,
            })
        };
        out.textures
            .push(one().map_err(|e| format!("{what}, computed texture {n}: {e}"))?);
    }
    Ok(out)
}

/// GZ32g (N1 of GZ31t): the image by address of each texture of `table`
/// whose image overlaps a range of `written`, at a slot from
/// `translate::COMPUTED_LOAD_SLOT`, with its key: a load (`rw`) at a
/// computed offset of such a key reads guest memory, so it sees the
/// program's own stores (`Bindings::computed_loads`). A texture that is
/// no image by address, or past `translate::MAX_COMPUTED_LOADS`, has none,
/// and a load of it stays refused by name ([`table_parts`]); a sample of
/// it reads the table's copy as before. So does a texture of two planes
/// (G52), which is no image by address.
pub fn computed_loads(
    table: &Table,
    written: &[Range<u64>],
) -> Vec<(u64, u32, translate::AddressImage)> {
    let mut out = Vec::new();
    for (n, bytes) in table.textures.iter().enumerate() {
        let Some(&key) = table.keys.get(n) else {
            continue;
        };
        if out.len() >= translate::MAX_COMPUTED_LOADS as usize {
            break;
        }
        let at = translate::COMPUTED_LOAD_SLOT + out.len() as u32;
        let one = || -> Result<Option<translate::AddressImage>, String> {
            let t = texture::decode_texture(bytes)?;
            let tree = t.miptree()?;
            let span = t.address..t.address.saturating_add(tree.size);
            if !written
                .iter()
                .any(|w| w.start < span.end && span.start < w.end)
            {
                return Ok(None);
            }
            let image = WrittenImage::from_texture(&t)?;
            image.address_image(at, t.swizzle).map(Some)
        };
        if let Ok(Some(image)) = one() {
            out.push((key, at, image));
        }
    }
    out
}

/// GZ31z: the image by address of each PBE descriptor of `table` at a
/// computed offset, and its key, in `bindings`, so that an `imgw` at that
/// offset writes it. GZ32e (N2 of #2136): a vertex shader's as a fragment
/// shader's; without them the vertex shader's `imgw` wrote nothing.
pub fn bind_computed_pbes(
    bindings: &mut Bindings,
    table: &Table,
    what: &str,
) -> Result<(), String> {
    for (key, at, image) in computed_pbes(table, what)? {
        bindings.address_images.push(
            image
                .address_image(at, [0, 1, 2, 3])
                .map_err(|e| format!("{what}: the PBE of key {key:#x}: {e}"))?,
        );
        bindings.computed_pbes.push((key, at));
    }
    Ok(())
}

/// GZ31z (U3 of GZ31t): the image by address of each PBE descriptor of
/// `table`, at a slot from `translate::COMPUTED_PBE_SLOT`, with its key:
/// the images an `imgw` at an offset the program computes writes.
pub fn computed_pbes(table: &Table, what: &str) -> Result<Vec<(u64, u32, WrittenImage)>, String> {
    if table.pbes.len() > translate::MAX_COMPUTED_PBES as usize {
        return Err(format!(
            "{what}: {} PBE descriptors at computed offsets, past the {}",
            table.pbes.len(),
            translate::MAX_COMPUTED_PBES
        ));
    }
    let mut out = Vec::new();
    for (n, (key, bytes)) in table.pbes.iter().enumerate() {
        let at = translate::key_address(*key);
        let image = image::decode_pbe(bytes).map_err(|e| {
            format!("{what}: the PBE descriptor at a computed offset at {at:#x}: {e}")
        })?;
        out.push((*key, translate::COMPUTED_PBE_SLOT + n as u32, image));
    }
    Ok(out)
}

/// The class of the textures of a draw's table (GZ24): their one class,
/// `Float` for an empty table. GZ31z: the class the table's samplers are
/// made for, and of a sample the probe did not see; with textures of two
/// classes, each sample takes the class of its tag ([`table_classes`]),
/// and the samplers `Float`'s.
pub fn table_class(descriptors: &[[u8; TEXTURE_SIZE]]) -> Class {
    let mut classes = descriptors.iter().map(descriptor_class);
    let first = classes.next().unwrap_or(Class::Float);
    if classes.all(|c| c == first) {
        first
    } else {
        Class::Float
    }
}

/// The class of a texture descriptor's format.
fn descriptor_class(d: &[u8; TEXTURE_SIZE]) -> Class {
    sampling::class(super::cmdbuf::bits(d, 13, 3))
}

/// GZ31z: the class of the textures of each tag of `table`, the class the
/// sample of that tag takes its elements as (`Bindings::table_classes`).
/// One sample whose keys are of two classes is refused by name, as one
/// image type does not hold them.
pub fn table_classes(table: &Table) -> Result<Vec<(translate::Tag, Class)>, String> {
    let mut out: Vec<(translate::Tag, Class)> = Vec::new();
    for (d, tag) in table.textures.iter().zip(&table.tags) {
        let class = descriptor_class(d);
        match out.iter().find(|(t, _)| t == tag) {
            Some((_, c)) if *c != class => {
                return Err(format!(
                    "textures at computed offsets of two classes, {c:?} and {class:?}, which the one sample of tag {tag:#x} reads"
                ));
            }
            Some(_) => {}
            None => out.push((*tag, class)),
        }
    }
    Ok(out)
}

/// GD38 (GZ33w): `why`, a refusal of the table of `what` (a draw or a
/// launch), with the name of rung 3 and the count of its dependent places
/// first when the program is dependent.
pub fn dependent_refusal(dependence: translate::Dependence, what: &str, why: String) -> String {
    if dependence.dependent() {
        format!("{what}: {}: {why}", dependence.name())
    } else {
        format!("{what}: {why}")
    }
}

/// GD38 (GZ33w): the name of the rung for a line of GX16, or nothing for a
/// program that is not dependent.
pub fn dependent_note(dependence: translate::Dependence) -> String {
    if dependence.dependent() {
        format!("; {}", dependence.name())
    } else {
        String::new()
    }
}

/// G2210 (card #3571): the searches for the functions that the fragment
/// shaders of a plan call through a register, by the shader's place in it.
pub(super) type CallSearches = HashMap<usize, compute::CallSearch>;

/// G2210: what a probe pass of the draws in `probed` says of the functions that
/// their fragment shaders call through a register. A shader for which its draws
/// named others than it was made with is made again with those, in its place in
/// `plan`, and its draws are given back, to be probed again; the others are put
/// into `settled`, with the keys of their textures. The draws of one shader are
/// searched as one, so that it is built once.
#[allow(clippy::too_many_arguments)]
pub(super) fn find_calls(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    plan: &mut Plan,
    probed: Vec<Probed>,
    searches: &mut CallSearches,
    settled: &mut Vec<Probed>,
    cache: &mut ShaderCache,
) -> Result<Vec<usize>, String> {
    let mut of: BTreeMap<usize, Vec<Probed>> = BTreeMap::new();
    for p in probed {
        let Some(d) = plan.draws.get(p.draw) else {
            return Err(format!("draw {}: a probe of no draw", p.draw));
        };
        of.entry(d.fs).or_default().push(p);
    }
    let mut again = Vec::new();
    for (fs, mut draws) in of {
        let (Some(calls), Some(source)) = (plan.shaders[fs].calls.clone(), plan.shaders[fs].probe)
        else {
            settled.extend(draws);
            continue;
        };
        let names: Vec<String> = draws.iter().map(|p| p.draw.to_string()).collect();
        let what = format!("draw {}", names.join(", "));
        let lost = draws.iter().fold(0u32, |n, p| n.saturating_add(p.lost));
        // Each draw's calls are taken out of its keys.
        let mut keys = Vec::new();
        for p in &mut draws {
            let (call, other) = p.keys.iter().partition(|k| compute::is_call(**k));
            p.keys = other;
            keys.extend::<Vec<u64>>(call);
        }
        let search = searches
            .entry(fs)
            .or_insert_with(|| compute::CallSearch::of_draws(calls));
        let named = search.named(&mut keys, lost, &what)?;
        log::debug!(
            "apple/agx: {what}: the functions that it calls through a register are at {named:x?}"
        );
        if !search.goes_on(named) {
            settled.extend(draws);
            continue;
        }
        let made = build(
            users,
            slot,
            fragment,
            targets,
            tile,
            &mut plan.places,
            source,
            None,
            Some(search.chosen()),
            cache,
        );
        plan.shaders[fs] = made.map_err(|why| format!("{what}: {why}"))?;
        again.extend(draws.iter().map(|p| p.draw));
    }
    again.sort_unstable();
    Ok(again)
}

/// `plan` with the draws `at`, which a probe pass comes for, in the real form
/// that they have when the probe finds what is expected: no other function
/// called through a register, and textures of floats (G1613, card #3598). Only
/// the pipelines are made of it, beside those of the probe, as the host takes
/// seconds for each; the draws themselves are made of what the probe finds
/// ([`resolve`]). `None` with no draw whose shader calls such a function, or
/// when one is not translated so: then nothing is built ahead.
#[allow(clippy::too_many_arguments)]
pub fn ahead(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    plan: &Plan,
    at: &[usize],
    cache: &mut ShaderCache,
) -> Option<Plan> {
    let calls = |n: &&usize| {
        let fs = &plan.shaders[plan.draws[**n].fs];
        fs.calls.is_some() && fs.probe.is_some()
    };
    let at: Vec<usize> = at.iter().filter(calls).copied().collect();
    if at.is_empty() {
        return None;
    }
    let mut out = plan.clone();
    out.draws = at.iter().map(|n| plan.draws[*n].clone()).collect();
    let none = Table::default();
    let mut made = HashMap::new();
    for d in &mut out.draws {
        for end in [&mut d.vs, &mut d.fs] {
            let shader = &plan.shaders[*end];
            let Some(source) = shader.probe else {
                continue;
            };
            if let Some(real) = made.get(end) {
                *end = *real;
                continue;
            }
            let calls = shader.calls.as_deref();
            // The places of the pass are the plan's own.
            let places = &mut out.places;
            let real = build(
                users,
                slot,
                fragment,
                targets,
                tile,
                places,
                source,
                Some(&none),
                calls,
                cache,
            );
            let real = real
                .inspect_err(|why| log::debug!("apple/agx: not built ahead of the probe: {why}"))
                .ok()?;
            out.shaders.push(real);
            made.insert(*end, out.shaders.len() - 1);
            *end = out.shaders.len() - 1;
        }
    }
    pair(users, slot, fragment, targets, tile, &mut out, cache).ok()?;
    Some(out)
}

/// G2395 (card #3597): add the keys that the samples of real draws missed to
/// those of their probes. A probe gives zero for each sample, so it does not
/// see a texture that a draw reads only behind a test of such a texel. False
/// when no key is new, so a further pass would miss the same.
pub fn add_missed(probed: &mut [Probed], missed: &[Probed]) -> bool {
    let mut new = false;
    for m in missed {
        let Some(p) = probed.iter_mut().find(|p| p.draw == m.draw) else {
            continue;
        };
        for k in &m.keys {
            if !p.keys.contains(k) {
                p.keys.push(*k);
                new = true;
            }
        }
    }
    new
}

/// The real form of each probed draw of `plan` (GZ24): the descriptor at
/// each key of its set, read from guest memory, and its shaders in the
/// probe form translated again with the table of those, as new shaders of
/// the plan (a table is one draw's). A key that was lost is logged by name
/// (GX16): its samples count as misses of the real draw.
#[allow(clippy::too_many_arguments)]
pub fn resolve(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    plan: &mut Plan,
    probed: &[Probed],
    cache: &mut ShaderCache,
) -> Result<(), String> {
    for p in probed {
        let n = p.draw;
        if n >= plan.draws.len() {
            return Err(format!("draw {n}: a probe of no draw"));
        }
        // GD38 (GZ33w): every refusal of the table of a dependent draw
        // names rung 3 and its places.
        let dependence = plan.dependence(&plan.draws[n]);
        let what = |why: String| dependent_refusal(dependence, &format!("draw {n}"), why);
        let keys = probe_set::table_keys(&p.keys).map_err(what)?;
        if p.lost != 0 {
            log::warn!(
                "apple/agx: GX16: the probe of draw {n} lost {} key(s) of textures at computed offsets (rung 3 of GD18{}): their samples give zero",
                p.lost,
                dependent_note(dependence)
            );
        }
        let descriptors = read_table(users, slot, &keys).map_err(what)?;
        let d = plan.draws[n].clone();
        let mut ends = [d.vs, d.fs];
        for end in &mut ends {
            let Some(source) = plan.shaders[*end].probe else {
                continue;
            };
            let made = build(
                users,
                slot,
                fragment,
                targets,
                tile,
                &mut plan.places,
                source,
                Some(&descriptors),
                plan.shaders[*end].calls.clone().as_deref(),
                cache,
            )
            .map_err(what)?;
            plan.shaders.push(made);
            *end = plan.shaders.len() - 1;
        }
        let mut padded = padded_keys(keys);
        // G1613: the lookup of a shader with a long table goes over all of it.
        let longest = ends.iter().map(|e| plan.shaders[*e].table_images());
        let entries = translate::table_entries(longest.max().unwrap_or(0)) as usize;
        if padded.len() < entries {
            padded.resize(entries, translate::EMPTY_KEY);
        }
        let draw = &mut plan.draws[n];
        draw.vs = ends[0];
        draw.fs = ends[1];
        draw.keys = padded;
    }
    pair(users, slot, fragment, targets, tile, plan, cache)
}

/// Give each draw of `plan` that has the general vertex shader beside a
/// translated fragment shader its translated vertex shader (card #3851): the
/// parts that are compiled in advance are for the general one alone.
fn pair(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    tile: &Tilebuffer,
    plan: &mut Plan,
    cache: &mut ShaderCache,
) -> Result<(), String> {
    let mut made: HashMap<usize, usize> = HashMap::new();
    for n in 0..plan.draws.len() {
        let (vs, fs) = (plan.draws[n].vs, plan.draws[n].fs);
        let Some(mut source) = plan.shaders[vs].paired else {
            continue;
        };
        if plan.shaders[fs].general.is_some() {
            continue;
        }
        let at = match made.get(&vs) {
            Some(at) => *at,
            None => {
                if let Link::Vertex { general, .. } = &mut source.link {
                    *general = false;
                }
                let places = &mut plan.places;
                let shader = build(
                    users, slot, fragment, targets, tile, places, source, None, None, cache,
                )
                .map_err(|why| format!("draw {n}: {why}"))?;
                plan.shaders.push(shader);
                made.insert(vs, plan.shaders.len() - 1);
                plan.shaders.len() - 1
            }
        };
        plan.draws[n].vs = at;
    }
    Ok(())
}

/// GZ27b: the residency block of each texture slot that a shader samples
/// in the sparse form, after its uniform registers, at the word the
/// translation gave it (`translate::ResidencyBlock`): the codes of the
/// texture's sparse page table for the view's levels, read now, or zero
/// for a texture that is not sparse, whose every code is resident. The
/// uniform buffer is bound with its length, so the blocks need no
/// descriptor of their own.
pub fn append_residency(
    users: &mut UserVm,
    slot: u32,
    uniforms: &mut Vec<u8>,
    blocks: &[translate::ResidencyBlock],
    textures: &[TextureUse],
) -> Result<(), String> {
    for b in blocks {
        let t = textures
            .iter()
            .find(|t| t.binding == texture_binding(b.slot))
            .ok_or_else(|| {
                format!(
                    "a residency block for texture {}, which is not bound",
                    b.slot
                )
            })?;
        let words = residency_words(users, slot, &t.texture)
            .map_err(|e| format!("the residency of texture {}: {e}", b.slot))?;
        let at = b.word as usize * 4;
        if uniforms.len() < at {
            uniforms.resize(at, 0);
        }
        uniforms.truncate(at);
        uniforms.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    }
    Ok(())
}

/// G1613, G2673: the addresses of the functions that the program `main` calls
/// through a register, `count` words of the uniform buffer from the word `first` on
/// (`translate::Interface::call_words`).
pub fn append_calls(
    uniforms: &mut Vec<u8>,
    main: &[vmlab_hv_agx::isa::Instr],
    first: u32,
    count: u32,
) {
    uniforms.resize(first as usize * 4, 0);
    let called = calls::call_addresses(main);
    uniforms.extend(called.iter().flat_map(|to| to.to_le_bytes()));
    uniforms.resize((first + count).next_multiple_of(4) as usize * 4, 0);
}

/// G2712: the numbers that the program `main` only loads its memory at, from
/// the word `first` of the uniform buffer on (`translate::Interface::load_words`).
pub fn append_load_offsets(uniforms: &mut Vec<u8>, main: &[vmlab_hv_agx::isa::Instr], first: u32) {
    uniforms.resize(first as usize * 4, 0);
    let numbers = calls::load_offsets(main);
    uniforms.extend(numbers.iter().flat_map(|(_, n)| n.to_le_bytes()));
    uniforms.resize(uniforms.len().next_multiple_of(16), 0);
}

/// G2710: the last column and the last row of the render targets of `size`, at
/// the word `first` of the uniform buffer (`translate::Interface::target_words`).
fn append_target(uniforms: &mut Vec<u8>, first: u32, size: (u32, u32)) {
    uniforms.resize(first as usize * 4, 0);
    for side in [size.0, size.1, 0, 0] {
        uniforms.extend(side.saturating_sub(1).to_le_bytes());
    }
}

/// The binding of the texture of slot `ts`, as the translation declares
/// it.
fn texture_binding(ts: u32) -> u32 {
    if ts >= translate::MEMORY_SLOT {
        ts
    } else {
        translate::TEXTURE_BINDING + ts
    }
}

/// The residency block of `texture` (GZ27b): from its sparse page table
/// for the view's levels, or zero when it is not sparse.
pub fn residency_words(
    users: &mut UserVm,
    slot: u32,
    texture: &texture::Texture,
) -> Result<Vec<u32>, String> {
    if !texture.sparse {
        return Ok(vec![0; translate::RESIDENCY_WORDS as usize]);
    }
    let tree = texture.miptree()?;
    let table = super::sparse::Table::new(&tree)?;
    let mut bytes = vec![0u8; table.bytes() as usize];
    users
        .read(slot, texture.address, &mut bytes)
        .map_err(|f| format!("the sparse page table at {:#x}: {f}", texture.address))?;
    let pages = super::sparse::Pages::read(table, &bytes)?;
    pages
        .residency(&tree)
        .block(&tree, texture.first_level, texture.last_level)
}

/// The `count` samplers of the sampler heap at `va`, read whole (GD19,
/// GZ23), each made a host sampler. The heap holds 8-byte `Sampler`
/// descriptors with no border (the Vulkan driver keeps a custom border in
/// the descriptor set and samples a clamp-to-zero sampler of the heap). An
/// entry that does not decode is one the driver has not filled: it is
/// given the first entry's host sampler, and an index that reaches it
/// samples with that.
///
/// G3100 (card #3730): an entry compares for a program of interface `i` as an
/// element of any other array of samplers does
/// ([`sampling::sampler_of_program`]), and one of pixel coordinates never
/// does, because no comparing sample takes it. 27.3.1 gives its entries of
/// pixel coordinates a comparison too. They were taken for entries that do
/// not decode, and a sample in texels read past the far corner of its picture.
pub fn heap(
    users: &mut UserVm,
    slot: u32,
    va: u64,
    count: u32,
    i: &translate::Interface,
    class: Option<vmlab_hv_agx::translate::Class>,
) -> Result<Vec<HostSampler>, String> {
    if count > translate::MAX_HEAP_SAMPLERS {
        return Err(format!(
            "a sampler heap of {count} samplers, past the {} the model binds",
            translate::MAX_HEAP_SAMPLERS
        ));
    }
    let mut bytes = vec![0u8; count as usize * SAMPLER_SIZE];
    users
        .read(slot, va, &mut bytes)
        .map_err(|f| format!("the sampler heap at {va:#x}: {f}"))?;
    let class = class.unwrap_or(vmlab_hv_agx::translate::Class::Float);
    let mut out: Vec<Option<HostSampler>> = Vec::with_capacity(count as usize);
    let mut cache: HashMap<[u8; SAMPLER_SIZE], Option<HostSampler>> = HashMap::new();
    for entry in bytes.as_chunks::<SAMPLER_SIZE>().0 {
        let key = *entry;
        let made = *cache.entry(key).or_insert_with(|| {
            texture::decode_sampler(entry)
                .map(|s| sampling::sampler_of_program(s, i, None))
                .map(|s| texture::Sampler {
                    compare: s.compare.filter(|_| !s.pixel_coordinates),
                    ..s
                })
                .and_then(|s| sampling::host_sampler(&s, None, class, None))
                .ok()
        });
        out.push(made);
    }
    let first =
        out.iter().flatten().next().copied().ok_or_else(|| {
            format!("the sampler heap at {va:#x} holds no sampler the model takes")
        })?;
    Ok(out.into_iter().map(|s| s.unwrap_or(first)).collect())
}

/// The descriptor bindings a translated module declares (#1958): the
/// `(set, binding)` of each variable that carries a `DescriptorSet` and a
/// `Binding` decoration, sorted. A module whose words do not parse as
/// instructions is refused by name.
pub fn module_bindings(spirv: &[u32]) -> Result<Vec<(u32, u32)>, String> {
    use vmlab_hv_agx::spirv::{num, op};
    let mut sets: HashMap<u32, u32> = HashMap::new();
    let mut bindings: HashMap<u32, u32> = HashMap::new();
    let mut at = 5;
    while at < spirv.len() {
        let count = (spirv[at] >> 16) as usize;
        if count == 0 || at + count > spirv.len() {
            return Err(format!(
                "a translated module of {} words: no instruction at word {at}",
                spirv.len()
            ));
        }
        if spirv[at] & 0xffff == u32::from(op::DECORATE) && count >= 4 {
            let (id, decoration, value) = (spirv[at + 1], spirv[at + 2], spirv[at + 3]);
            if decoration == num::DEC_DESCRIPTOR_SET {
                sets.insert(id, value);
            } else if decoration == num::DEC_BINDING {
                bindings.insert(id, value);
            }
        }
        at += count;
    }
    let mut out: Vec<(u32, u32)> = sets
        .iter()
        .filter_map(|(id, set)| bindings.get(id).map(|b| (*set, *b)))
        .collect();
    out.sort_unstable();
    Ok(out)
}

/// #1958: a draw's module of `stage` (`"vertex"` or `"fragment"`) reads
/// only the bindings that the draw's pipeline layout gives that stage,
/// the `layout` bindings of set `set`. A module that names any other
/// descriptor is refused by name before the host compiles it. Before
/// #1941 a vertex shader's texture and sampler were in set 0, the
/// fragment shader's: RADV read whatever that set held at their place as
/// a texture descriptor, the vertex job ran on until the host's GPU reset
/// it (122 s, F8 of GZ28b) and the device was lost. A job's step budget
/// (#1889) cannot bound that: the shader has no loop, and the time is the
/// texture unit's on a descriptor that is not one.
pub fn check_layout(spirv: &[u32], stage: &str, set: u32, layout: &[u32]) -> Result<(), String> {
    let outside: Vec<String> = module_bindings(spirv)?
        .into_iter()
        .filter(|(s, b)| *s != set || !layout.contains(b))
        .map(|(s, b)| format!("set {s} binding {b}"))
        .collect();
    if outside.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the {stage} shader reads {}, which the draw's layout does not give it (set {set}, bindings {layout:?}) (#1958): the host GPU would read a descriptor that is not there",
        outside.join(", ")
    ))
}
