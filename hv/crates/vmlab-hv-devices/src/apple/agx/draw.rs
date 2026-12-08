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
//! - the viewport (`Viewport` 0 of the PPP state): framebuffer x is
//!   `scale * x + translate` of the clip-space x over w, and so for y and z,
//!   which is a host viewport of origin `translate - scale` and size
//!   `2 * scale`, negative for a y that runs the other way;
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
//!   `Rasterizer discard` draws nothing;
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
//! What GZ7c does not draw is refused by name (GD8): a depth or stencil
//! test (GZ9), a fragment shader that reads varyings or the tile (GZ9b),
//! what [`sampling`] refuses of a texture or a sampler, more than one
//! viewport.
//! Every count has a limit and every guest read goes through the job's
//! context (GR8).
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `gallium/drivers/asahi/agx_state.c`
//! (`agx_upload_viewport_scissor`, `agx_get_scissor_extents`,
//! `agx_encode_state`'s `CULL`), `lib/agx_abi.h`. Read for facts under D3,
//! nothing copied.

use std::collections::HashMap;

use vmlab_hv_agx::translate::{self, Bindings, Stage};

use super::background;
use super::queue::Fragment;
use super::sampling::{self, HostImage, HostSampler};
use super::target::{self, Target, TextureWord};
use super::texture::{self, BORDER_SIZE, SAMPLER_SIZE, TEXTURE_SIZE, Texture};
use super::uat::UserVm;
use super::vdm::{self, Part};
use super::zs::{self, Compare};

/// The UVS index of the point size in Mesa's layout, after the position
/// (`agx_nir_lower_uvs`, GZ7b F9).
pub const UVS_POINT_SIZE: u32 = 4;
/// The most index bytes one job may copy (GR8).
pub const MAX_INDEX_BYTES: u64 = 64 << 20;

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
    pub spirv: Vec<u32>,
    pub uniforms: Vec<u8>,
    /// The textures and samplers the program samples, by binding.
    pub textures: Vec<TextureUse>,
    pub samplers: Vec<SamplerUse>,
    /// A shader that reads guest memory: it takes the address table in its
    /// push constants. Mesa's vertex shaders read their attributes so, and
    /// its fragment shaders' preambles their uniforms.
    pub push: bool,
}

/// The host topology of a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topology {
    Points,
    Lines,
    LineStrip,
    Triangles,
    TriangleStrip,
    TriangleFan,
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
            0x5 => return Err("a draw of a line loop, which has no host topology".into()),
            0xe | 0xf => return Err("a draw of quads, which have no host topology".into()),
            other => return Err(format!("a draw of primitive {other:#x}")),
        })
    }

    fn strip(self) -> bool {
        matches!(
            self,
            Topology::LineStrip | Topology::TriangleStrip | Topology::TriangleFan
        )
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
    pub viewport: Viewport,
    pub scissor: Rect,
}

/// The draws of a fragment job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub shaders: Vec<Shader>,
    pub draws: Vec<Draw>,
}

impl Plan {
    /// Whether a draw's shaders read guest memory: it takes the address
    /// table.
    pub fn pushes(&self, d: &Draw) -> bool {
        self.shaders[d.vs].push || self.shaders[d.fs].push
    }

    /// Whether a shader reads guest memory: the job needs the address
    /// table.
    pub fn needs_table(&self) -> bool {
        self.draws.iter().any(|d| self.pushes(d))
    }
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

/// The part of `[min, max)` inside `[0, size)`, as an origin and a length.
fn clip(min: u32, max: u32, size: u32) -> (u32, u32) {
    let min = min.min(size);
    let max = max.min(size);
    (min, max.saturating_sub(min))
}

/// The draws of the stream at `stream`, for a fragment job that stores
/// `targets` over `extent`.
pub fn plan(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    extent: (u32, u32),
    stream: u64,
) -> Result<Plan, String> {
    let walked = {
        let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
            users.read(slot, va, buf).map_err(|f| f.to_string())
        };
        vdm::walk(&mut read, stream).map_err(|e| format!("the VDM stream at {stream:#x}: {e}"))?
    };
    let mut plan = Plan::default();
    let mut known: HashMap<(bool, u64), usize> = HashMap::new();
    let tile = target::tile_offsets(targets)?;
    let mut index_bytes = 0u64;
    for (n, d) in walked.iter().enumerate() {
        let what = |why: String| format!("draw {n}: {why}");
        if let Some(draw) = one(
            users,
            slot,
            fragment,
            targets,
            extent,
            &tile,
            d,
            &mut plan.shaders,
            &mut known,
            &mut index_bytes,
        )
        .map_err(what)?
        {
            plan.draws.push(draw);
        }
    }
    Ok(plan)
}

#[allow(clippy::too_many_arguments)]
fn one(
    users: &mut UserVm,
    slot: u32,
    fragment: &Fragment,
    targets: &[Target],
    extent: (u32, u32),
    tile: &[(u32, u32)],
    d: &vdm::Draw,
    shaders: &mut Vec<Shader>,
    known: &mut HashMap<(bool, u64), usize>,
    index_bytes: &mut u64,
) -> Result<Option<Draw>, String> {
    let topology = Topology::of(d.primitive)?;
    let cull = d
        .ppp
        .part(Part::Cull)
        .ok_or("no Cull word in the PPP state")?;
    if cull.flag("Rasterizer discard") {
        return Ok(None);
    }
    let cull = Cull {
        front: cull.flag("Cull front"),
        back: cull.flag("Cull back"),
        front_ccw: cull.flag("Front face CCW"),
    };
    let state = zs::state(&d.ppp)?;
    if state.depth_compare != Compare::Always || state.stencil.is_some() {
        return Err(format!(
            "a depth test ({:?}) or a stencil test ({}), which GZ9 draws",
            state.depth_compare,
            if state.stencil.is_some() { "on" } else { "off" }
        ));
    }
    if state.depth_bias {
        return Err("a depth bias, which GZ9 draws".into());
    }
    let viewport = match d.ppp.viewports.as_slice() {
        [v] => viewport(v)?,
        [] => return Err("no viewport in the PPP state".into()),
        more => return Err(format!("{} viewports, of which GZ7c draws one", more.len())),
    };
    if viewport.width <= 0.0 || viewport.height == 0.0 {
        // A viewport of no area draws nothing.
        return Ok(None);
    }
    let scissor = if state.scissor {
        let index = d
            .ppp
            .scissor()
            .ok_or("Scissor enable with no scissor index")?;
        let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
            users.read(slot, va, buf).map_err(|f| f.to_string())
        };
        let s = zs::read_scissor(&mut read, fragment.zs.scissor_base, index)?;
        let (x, w) = clip(s.min_x, s.max_x, extent.0);
        let (y, h) = clip(s.min_y, s.max_y, extent.1);
        (x, y, w, h)
    } else {
        (0, 0, extent.0, extent.1)
    };
    if d.count == 0 || scissor.2 == 0 || scissor.3 == 0 {
        return Ok(None);
    }
    let vs_list = d
        .vertex
        .pipeline
        .ok_or("no vertex shader in the VDM state")?;
    let vs_extended = d.vertex.counts.is_some_and(|c| extended(c.samplers));
    let fs = d
        .ppp
        .fragment_shader
        .ok_or("no fragment shader in the PPP state")?;
    let vs = shader(
        users,
        slot,
        fragment,
        targets,
        tile,
        Stage::Vertex,
        vs_list,
        vs_extended,
        shaders,
        known,
    )?;
    let fs = shader(
        users,
        slot,
        fragment,
        targets,
        tile,
        Stage::Fragment,
        fs.pipeline,
        extended(fs.counts.samplers),
        shaders,
        known,
    )?;
    let indices = match d.indices {
        None => None,
        Some(i) => {
            let need = u64::from(d.count) * u64::from(i.size);
            if need > i.bytes {
                return Err(format!(
                    "{} indices of {} bytes in an index buffer of {} bytes",
                    d.count, i.size, i.bytes
                ));
            }
            *index_bytes += need;
            if *index_bytes > MAX_INDEX_BYTES {
                return Err(format!(
                    "index buffers of more than {MAX_INDEX_BYTES} bytes in one job"
                ));
            }
            if i.restart {
                if !topology.strip() {
                    return Err(format!(
                        "a primitive restart in a draw of {topology:?}, which the host restarts only in a strip or a fan"
                    ));
                }
                let all_ones = if i.size == 4 {
                    u32::MAX
                } else {
                    (1u32 << (8 * i.size)) - 1
                };
                if d.vertex.restart_index != Some(all_ones) {
                    return Err(format!(
                        "a restart index {:?} for indices of {} bytes, which the host takes only as all ones",
                        d.vertex.restart_index, i.size
                    ));
                }
            }
            let mut raw = vec![0u8; need as usize];
            users
                .read(slot, i.va, &mut raw)
                .map_err(|f| format!("the index buffer at {:#x}: {f}", i.va))?;
            let bytes = match i.size {
                1 => raw
                    .iter()
                    .flat_map(|b| {
                        let v = if i.restart && *b == 0xff {
                            0xffff
                        } else {
                            u16::from(*b)
                        };
                        v.to_le_bytes()
                    })
                    .collect(),
                _ => raw,
            };
            Some(IndexData {
                bytes,
                wide: i.size == 4,
                restart: i.restart,
            })
        }
    };
    Ok(Some(Draw {
        vs,
        fs,
        topology,
        cull,
        count: d.count,
        instances: d.instances,
        start: d.start,
        indices,
        viewport,
        scissor,
    }))
}

/// Whether a `Sampler states` value is extended: each sampler is followed by
/// its border, 24 bytes a sampler (`agx_translate_sampler_state_count`).
fn extended(states: u32) -> bool {
    matches!(states, 6 | 7)
}

/// The descriptor of state slot `n` in `words`, each `stride` bytes apart:
/// the VA, or `None` when no word names the slot.
fn slot_va(words: &[TextureWord], n: u32, stride: u64) -> Option<u64> {
    words
        .iter()
        .find(|w| n >= w.start && n < w.start + w.count)
        .map(|w| w.buffer.wrapping_add(u64::from(n - w.start) * stride))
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
    tile: &[(u32, u32)],
    stage: Stage,
    list: u64,
    extended: bool,
    shaders: &mut Vec<Shader>,
    known: &mut HashMap<(bool, u64), usize>,
) -> Result<usize, String> {
    if let Some(at) = known.get(&(stage == Stage::Vertex, list)) {
        return Ok(*at);
    }
    let what = match stage {
        Stage::Vertex => "the vertex shader",
        _ => "the fragment shader",
    };
    let va = fragment.usc_base.wrapping_add(list);
    let words = background::usc(users, slot, va, what)?;
    let program = background::program(users, slot, fragment.usc_base, &words, what)?;
    // Each texture slot the words name, with the class its `Type` gives the
    // program; decoded in full only where the program samples it.
    let mut descriptors = HashMap::new();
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
        }
    }
    let bindings = match stage {
        Stage::Vertex => Bindings {
            uvs_point_size: Some(UVS_POINT_SIZE),
            textures: classes,
            ..Bindings::default()
        },
        _ => Bindings {
            tile: tile.to_vec(),
            samples: 1,
            textures: classes,
            ..Bindings::default()
        },
    };
    let t = translate::translate(&program, stage, &bindings)
        .map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    let i = &t.interface;
    match stage {
        Stage::Vertex => {
            if !i.writes_position {
                return Err(format!("{what} at {va:#x} writes no position"));
            }
        }
        _ => {
            if !i.inputs.is_empty() {
                return Err(format!(
                    "{what} at {va:#x} reads varyings, which GZ9b links"
                ));
            }
            if !i.attachments.is_empty() || !i.tiles.is_empty() || !i.images.is_empty() {
                return Err(format!(
                    "{what} at {va:#x} reads the tile or writes an image, which GZ9 draws"
                ));
            }
            if i.writes_depth || i.writes_stencil {
                return Err(format!(
                    "{what} at {va:#x} writes depth or stencil, which GZ9 draws"
                ));
            }
            for o in &i.outputs {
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
    let mut textures = Vec::with_capacity(i.textures.len());
    for image in &i.textures {
        let ts = image.slot;
        let descriptor = *descriptors.get(&ts).ok_or_else(|| {
            format!("{what} at {va:#x} samples texture {ts}, which no word names")
        })?;
        let one = || -> Result<TextureUse, String> {
            let texture = texture::decode_texture(&descriptor)?;
            let tree = texture.miptree()?;
            let host = sampling::host_image(&texture, &tree, image)?;
            Ok(TextureUse {
                binding: image.binding,
                descriptor,
                texture,
                image: host,
            })
        };
        textures.push(one().map_err(|e| format!("{what} at {va:#x}, texture {ts}: {e}"))?);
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
    for s in &i.samplers {
        let ss = s.slot;
        let at = slot_va(&words.samplers, ss, stride).ok_or_else(|| {
            format!("{what} at {va:#x} samples with sampler {ss}, which no word names")
        })?;
        let one = |users: &mut UserVm| -> Result<SamplerUse, String> {
            let mut bytes = vec![0u8; stride as usize];
            users
                .read(slot, at, &mut bytes)
                .map_err(|f| format!("at {at:#x}: {f}"))?;
            let sampler = texture::decode_sampler(&bytes[..SAMPLER_SIZE])?;
            let border = if extended {
                Some(texture::decode_border(&bytes[SAMPLER_SIZE..])?)
            } else {
                None
            };
            let uses_border = sampler.wrap.contains(&texture::Wrap::ClampToBorder);
            let class = match class {
                Some(c) => c,
                None if !uses_border => vmlab_hv_agx::translate::Class::Float,
                None => {
                    return Err(
                        "a border in a shader that samples textures of more than one class".into(),
                    );
                }
            };
            Ok(SamplerUse {
                binding: s.binding,
                sampler: sampling::host_sampler(&sampler, border, class, pair)?,
            })
        };
        samplers.push(one(users).map_err(|e| format!("{what} at {va:#x}, sampler {ss}: {e}"))?);
    }
    let uniforms = background::uniforms(users, slot, &words, i.uniform_halves)?;
    shaders.push(Shader {
        push: i.push_bytes != 0,
        spirv: t.spirv,
        uniforms,
        textures,
        samplers,
    });
    known.insert((stage == Stage::Vertex, list), shaders.len() - 1);
    Ok(shaders.len() - 1)
}
