//! The walk of a vertex job's VDM control stream (phase asahi GS1, card
//! GZ7 of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-b step 3, GD3): the
//! stream's blocks in order, each read with the table of `cmdbuf.rs`.
//! State blocks update a current state, and each index list is one draw
//! with the state current at it. The result is a value, the list of draws,
//! which the renderer turns into Vulkan draws.
//!
//! The blocks (GF11): a PPP state update names a record of PPP state in
//! memory, a header of flags followed by the parts it marks present; a VDM
//! state update carries the restart index, the vertex shader's two words,
//! the vertex outputs and the vertex control word in line; an index list
//! is a draw, direct or indexed; a stream link jumps, or calls with a
//! return; a barrier may return; a stream terminate ends the stream.
//!
//! Sources: GW2, Mesa at `mesa-26.3.1`: `genxml/cmdbuf.xml` (the blocks and
//! the parts), `lib/decode.c` (`agxdecode_vdm`, `agxdecode_record`,
//! `agxdecode_stateful`: the length of each block, the order of its parts,
//! a VDM state update padded to 8 bytes, a link with a return pushed and a
//! returning barrier popped, a PPP record read whole), `lib/agx_ppp.h`
//! (`agx_ppp_update_size`: the order and the sizes of the PPP parts, the
//! record's size in words), `libagx/libagx_dgc.h` (`agx_vdm_draw`: the
//! words of a direct and an indexed draw), `gallium/drivers/asahi/
//! agx_state.c` (`agx_encode_state`, `agx_upload_viewport_scissor`,
//! `agx_draw_vbo`: what the GL driver emits). Read for facts under D3,
//! nothing copied.
//!
//! What GS1 does not model is refused by name (GD8): tessellation (the
//! `Tessellate` block and the tessellation words of a VDM state update)
//! and the two index list words whose meaning is unknown.
//!
//! An indirect index list (GZ18, GP-h step 1, GD15) names, in place of its
//! count, instances and start, the address of the words of the draw: four
//! for a direct draw (count, instances, first vertex, first instance) and
//! five for an indexed one (count, instances, first index, base vertex,
//! first instance), the layouts of GL's and Vulkan's indirect commands
//! (`agx_vdm_draw` and `agx_upload_draw_params` of Mesa). The walk reads
//! them, so it runs when the kernels that write them are over: the
//! fragment job walks the stream after the compute job of its batch (GD9).
//! An indexed draw's buffer word is the buffer itself, not offset by the
//! first index, and its size word the whole range (`agx_draw_index_buffer`,
//! `agx_draw_index_range_B`), so the first index moves the buffer here.
//! The first instance is not the hardware's: Mesa's shaders read it from
//! the same words as a system value, so the walk leaves it.
//! Every count has a limit and every address is read through the caller,
//! which reads through the job's context of the UAT (GR8).

use std::collections::BTreeMap;
use std::sync::Arc;

use super::cmdbuf::{Unpacked, by_name};

/// The most blocks one stream may have, links followed: four for each of
/// [`MAX_DRAWS`] (a draw of Mesa's Vulkan driver is a VDM state, its index
/// list and at times a PPP state or a link).
pub const MAX_BLOCKS: usize = 4 * MAX_DRAWS;
/// The most draws of one stream (GZ25, GP-k): two multi-draws of the
/// Vulkan driver's `maxDrawIndirectCount`, 65,535, which writes an indirect
/// index list for each possible draw of a `drawIndirectCount`
/// (`hk_draw_indirect_count`), the ones past the count of no instances.
pub const MAX_DRAWS: usize = 1 << 17;
/// The deepest nesting of links with a return.
pub const MAX_DEPTH: usize = 8;

/// The block types (`VDM Block Type`).
pub mod block {
    pub const PPP_STATE: u32 = 0;
    pub const BARRIER: u32 = 1;
    pub const VDM_STATE: u32 = 2;
    pub const INDEX_LIST: u32 = 3;
    pub const STREAM_LINK: u32 = 4;
    pub const TESSELLATE: u32 = 5;
    pub const STREAM_TERMINATE: u32 = 6;
}

/// The parts of a PPP record that are one structure each, in the order of
/// the record, with the flag of the header that marks each present and its
/// structure. The region clips and the viewports, which are counted, come
/// between `DepthBiasScissor` and `WClamp`, and the fragment shader's four
/// words between `Cull2` and `OcclusionQuery`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    FragmentControl,
    FragmentControl2,
    FrontFace,
    FrontFace2,
    FrontStencil,
    BackFace,
    BackFace2,
    BackStencil,
    DepthBiasScissor,
    WClamp,
    OutputSelect,
    VaryingCounts32,
    VaryingCounts16,
    Cull,
    Cull2,
    OcclusionQuery,
    OcclusionQuery2,
    OutputUnknown,
    OutputSize,
    Varying2,
}

impl Part {
    /// The flag of the PPP header, and the structure.
    pub fn of(self) -> (&'static str, &'static str) {
        match self {
            Part::FragmentControl => ("Fragment control", "Fragment control"),
            Part::FragmentControl2 => ("Fragment control 2", "Fragment control"),
            Part::FrontFace => ("Fragment front face", "Fragment face"),
            Part::FrontFace2 => ("Fragment front face 2", "Fragment face 2"),
            Part::FrontStencil => ("Fragment front stencil", "Fragment stencil"),
            Part::BackFace => ("Fragment back face", "Fragment face"),
            Part::BackFace2 => ("Fragment back face 2", "Fragment face 2"),
            Part::BackStencil => ("Fragment back stencil", "Fragment stencil"),
            Part::DepthBiasScissor => ("Depth bias/scissor", "Depth bias/Scissor"),
            Part::WClamp => ("W clamp", "W Clamp"),
            Part::OutputSelect => ("Output select", "Output Select"),
            Part::VaryingCounts32 => ("Varying counts 32", "Varying Counts"),
            Part::VaryingCounts16 => ("Varying counts 16", "Varying Counts"),
            Part::Cull => ("Cull", "Cull"),
            Part::Cull2 => ("Cull 2", "Cull 2"),
            Part::OcclusionQuery => ("Occlusion query", "Fragment occlusion query"),
            Part::OcclusionQuery2 => ("Occlusion query 2", "Fragment occlusion query 2"),
            Part::OutputUnknown => ("Output unknown", "Output Unknown"),
            Part::OutputSize => ("Output size", "Output Size"),
            Part::Varying2 => ("Varying word 2", "Varying 2"),
        }
    }

    const BEFORE_VIEWPORTS: [Part; 9] = [
        Part::FragmentControl,
        Part::FragmentControl2,
        Part::FrontFace,
        Part::FrontFace2,
        Part::FrontStencil,
        Part::BackFace,
        Part::BackFace2,
        Part::BackStencil,
        Part::DepthBiasScissor,
    ];
    const BEFORE_SHADER: [Part; 6] = [
        Part::WClamp,
        Part::OutputSelect,
        Part::VaryingCounts32,
        Part::VaryingCounts16,
        Part::Cull,
        Part::Cull2,
    ];
    const AFTER_SHADER: [Part; 5] = [
        Part::OcclusionQuery,
        Part::OcclusionQuery2,
        Part::OutputUnknown,
        Part::OutputSize,
        Part::Varying2,
    ];
}

/// A viewport: clip space to framebuffer coordinates (`Viewport`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub translate: [f32; 3],
    pub scale: [f32; 3],
}

/// A region clip, in tiles of 32 pixels (`Region clip`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionClip {
    pub enable: bool,
    pub min_x: u32,
    /// One past the last tile.
    pub max_x: u32,
    pub min_y: u32,
    pub max_y: u32,
}

/// The fragment shader's words of a PPP record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FragmentShader {
    pub counts: ShaderCounts,
    /// The coefficient bindings declared.
    pub cf_binding_count: u32,
    /// The USC word list, relative to the USC heap (`usc_exec_base_isp`).
    pub pipeline: u64,
    /// The coefficient binding table, relative to the same base; 0 for
    /// none.
    pub cf_bindings: u64,
    /// Word 3's four bits.
    pub word3: u32,
}

/// The register counts of a shader word 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderCounts {
    /// Uniform halves, a multiple of 64.
    pub uniforms: u32,
    /// Texture state registers, a multiple of 8.
    pub textures: u32,
    /// The `Sampler states` value.
    pub samplers: u32,
    /// Preshader registers, a multiple of 16.
    pub preshader: u32,
}

impl ShaderCounts {
    pub fn read(word: &Unpacked) -> Self {
        Self {
            uniforms: word.get("Uniform register count") as u32,
            textures: word.get("Texture state register count") as u32,
            samplers: word.get("Sampler state register count") as u32,
            preshader: word.get("Preshader register count") as u32,
        }
    }
}

/// The PPP state current at a draw: each part as its bytes, which were
/// accepted by the table when read, and the counted ones decoded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PppState {
    pub parts: BTreeMap<Part, Vec<u8>>,
    pub region_clips: Vec<RegionClip>,
    pub viewports: Vec<Viewport>,
    pub fragment_shader: Option<FragmentShader>,
}

impl PppState {
    /// The part `part`, if a record has set it.
    pub fn part(&self, part: Part) -> Option<Unpacked<'_>> {
        let bytes = self.parts.get(&part)?;
        // Accepted when read, so it unpacks again.
        by_name(part.of().1).unpack(bytes).ok()
    }

    /// The index into the job's scissor array, if set.
    pub fn scissor(&self) -> Option<u32> {
        self.part(Part::DepthBiasScissor)
            .map(|p| p.get("Scissor") as u32)
    }

    /// The index into the job's depth bias array, if set.
    pub fn depth_bias(&self) -> Option<u32> {
        self.part(Part::DepthBiasScissor)
            .map(|p| p.get("Depth bias") as u32)
    }
}

/// What a VDM state update sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VertexState {
    pub restart_index: Option<u32>,
    pub counts: Option<ShaderCounts>,
    /// The vertex shader's USC word list, relative to the USC heap.
    pub pipeline: Option<u64>,
    /// `Output count 1` and `Output count 2`.
    pub outputs: Option<(u32, u32)>,
    /// The `VDM Vertex` of flat shading.
    pub flat_vertex: Option<u32>,
    pub generate_primitive_id: bool,
    /// Bits 4 and 5 of the `VDM State Vertex Unknown` (G2055, card #3484):
    /// Mesa's drivers set both for a rasterizer discard, beside the flag of
    /// the `Cull` word. 27.3.1 sets them alone.
    pub discard: bool,
}

/// The index buffer of an indexed draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indices {
    /// A VA of the job's context.
    pub va: u64,
    /// Its size in bytes, a multiple of 4.
    pub bytes: u64,
    /// The size of an index: 1, 2 or 4 bytes.
    pub size: u32,
    pub restart: bool,
}

/// One draw: an index list with the state current at it.
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    /// The `Primitive` value.
    pub primitive: u32,
    pub indices: Option<Indices>,
    /// Vertices of a direct draw, indices of an indexed one.
    pub count: u32,
    pub instances: u32,
    /// The first vertex of a direct draw, the base vertex of an indexed one.
    pub start: u32,
    /// The address of the words an indirect draw was read from (GZ18).
    pub indirect: Option<u64>,
    pub vertex: VertexState,
    /// Shared by the draws between two PPP records.
    pub ppp: Arc<PppState>,
}

/// Read `buf.len()` bytes at a VA of the job's context.
pub type Read<'a> = dyn FnMut(u64, &mut [u8]) -> Result<(), String> + 'a;

fn read_bytes(read: &mut Read, va: u64, len: usize, what: &str) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    read(va, &mut buf).map_err(|e| format!("{what} at {va:#x}: {e}"))?;
    Ok(buf)
}

/// Read and unpack the structure `name` at `va`.
fn word(read: &mut Read, va: u64, name: &'static str) -> Result<Vec<u8>, String> {
    let s = by_name(name);
    let bytes = read_bytes(read, va, s.size, name)?;
    s.unpack(&bytes).map_err(|e| format!("{e}, at {va:#x}"))?;
    Ok(bytes)
}

/// Walk the stream at `va` to its terminate, and give its draws.
pub fn walk(read: &mut Read, va: u64) -> Result<Vec<Draw>, String> {
    let mut at = va;
    let mut stack: Vec<u64> = Vec::new();
    let mut vertex = VertexState::default();
    let mut ppp = PppState::default();
    let mut shared = Arc::new(PppState::default());
    let mut changed = false;
    let mut draws = Vec::new();
    for _ in 0..MAX_BLOCKS {
        let head = read_bytes(read, at, 4, "a VDM block")?;
        let kind = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) >> 29;
        match kind {
            block::PPP_STATE => {
                let bytes = word(read, at, "PPP State")?;
                let s = by_name("PPP State").unpack(&bytes)?;
                let pointer = (s.get("Pointer (hi)") << 32) | s.get("Pointer (lo)");
                let size = s.get("Size (words)") as usize * 4;
                let record = read_bytes(read, pointer, size, "a PPP record")?;
                ppp_record(&mut ppp, &record)
                    .map_err(|e| format!("{e}, in the PPP record at {pointer:#x}"))?;
                changed = true;
                at += 8;
            }
            block::BARRIER => {
                let bytes = word(read, at, "VDM Barrier")?;
                if by_name("VDM Barrier").unpack(&bytes)?.flag("Returns") {
                    at = stack
                        .pop()
                        .ok_or_else(|| format!("a returning barrier at {at:#x} with no call"))?;
                } else {
                    at += 4;
                }
            }
            block::VDM_STATE => at = vdm_state(read, at, &mut vertex)?,
            block::INDEX_LIST => {
                if draws.len() == MAX_DRAWS {
                    return Err(format!("a stream of more than {MAX_DRAWS} draws"));
                }
                let (draw, next) = index_list(read, at)?;
                if changed {
                    shared = Arc::new(ppp.clone());
                    changed = false;
                }
                draws.push(Draw {
                    vertex,
                    ppp: shared.clone(),
                    ..draw
                });
                at = next;
            }
            block::STREAM_LINK => {
                let bytes = word(read, at, "VDM Stream Link")?;
                let s = by_name("VDM Stream Link").unpack(&bytes)?;
                let target = (s.get("Target hi") << 32) | s.get("Target lo");
                if s.flag("With return") {
                    if stack.len() == MAX_DEPTH {
                        return Err(format!("stream links nested deeper than {MAX_DEPTH}"));
                    }
                    stack.push(at + 8);
                }
                at = target;
            }
            block::TESSELLATE => {
                return Err(format!(
                    "a tessellation block at {at:#x}, which GS1 does not model"
                ));
            }
            block::STREAM_TERMINATE => {
                // The terminate is 32 bytes; its first word is all the
                // walk needs, and must be the block type alone.
                if head != [0, 0, 0, 0xc0] {
                    return Err(format!(
                        "a VDM Stream Terminate at {at:#x} with other bits set"
                    ));
                }
                return Ok(draws);
            }
            _ => return Err(format!("a VDM block of type {kind} at {at:#x}")),
        }
    }
    Err(format!("a VDM stream of more than {MAX_BLOCKS} blocks"))
}

/// A VDM state update at `at`: its words into `vertex`, and where the next
/// block is.
fn vdm_state(read: &mut Read, at: u64, vertex: &mut VertexState) -> Result<u64, String> {
    let bytes = word(read, at, "VDM State")?;
    let hdr = by_name("VDM State").unpack(&bytes)?;
    for (flag, what) in [
        ("Tessellation present", "tessellation"),
        ("Tessellation scale present", "a tessellation scale"),
    ] {
        if hdr.flag(flag) {
            return Err(format!(
                "a VDM state update at {at:#x} with {what}, which GS1 does not model"
            ));
        }
    }
    let mut next = at + 4;
    if hdr.flag("Restart index present") {
        let w = word(read, next, "VDM State Restart Index")?;
        vertex.restart_index =
            Some(by_name("VDM State Restart Index").unpack(&w)?.get("Value") as u32);
        next += 4;
    }
    if hdr.flag("Vertex shader word 0 present") {
        let w = word(read, next, "VDM State Vertex Shader Word 0")?;
        vertex.counts = Some(ShaderCounts::read(
            &by_name("VDM State Vertex Shader Word 0").unpack(&w)?,
        ));
        next += 4;
    }
    if hdr.flag("Vertex shader word 1 present") {
        let w = word(read, next, "VDM State Vertex Shader Word 1")?;
        vertex.pipeline = Some(
            by_name("VDM State Vertex Shader Word 1")
                .unpack(&w)?
                .get("Pipeline"),
        );
        next += 4;
    }
    if hdr.flag("Vertex outputs present") {
        let w = word(read, next, "VDM State Vertex Outputs")?;
        let o = by_name("VDM State Vertex Outputs").unpack(&w)?;
        vertex.outputs = Some((
            o.get("Output count 1") as u32,
            o.get("Output count 2") as u32,
        ));
        next += 4;
    }
    if hdr.flag("Vertex unknown present") {
        let w = word(read, next, "VDM State Vertex Unknown")?;
        let u = by_name("VDM State Vertex Unknown").unpack(&w)?;
        vertex.discard = u.flag("Unknown 4") && u.flag("Unknown 5");
        if w[0] & 1 << 2 != 0 && !vertex.discard {
            return Err(
                "a VDM State Vertex Unknown with bit 2 set and no rasterizer discard (G2055)"
                    .into(),
            );
        }
        vertex.flat_vertex = Some(u.get("Flat shading control") as u32);
        vertex.generate_primitive_id = u.flag("Generate primitive ID");
        next += 4;
    }
    // Padded to 8 bytes (no tessellation scale, which is refused above).
    Ok(at + (next - at).next_multiple_of(8))
}

/// An index list at `at`: the draw it makes, with the state left to the
/// caller, and where the next block is.
fn index_list(read: &mut Read, at: u64) -> Result<(Draw, u64), String> {
    let bytes = word(read, at, "Index List")?;
    let hdr = by_name("Index List").unpack(&bytes)?;
    for (flag, what) in [
        ("Unk 1 present", "its unknown word 1"),
        ("Unk 2 present", "its unknown word 2"),
    ] {
        if hdr.flag(flag) {
            return Err(format!(
                "an index list at {at:#x} with {what}, which GS1 does not model"
            ));
        }
    }
    let indirect = hdr.flag("Indirect buffer present");
    for flag in [
        "Index count present",
        "Instance count present",
        "Start present",
    ] {
        if hdr.flag(flag) == indirect {
            return Err(if indirect {
                format!("an indirect index list at {at:#x} with its {flag}")
            } else {
                format!("an index list at {at:#x} without its {flag}")
            });
        }
    }
    let indexed = hdr.flag("Index buffer present");
    if indexed != hdr.flag("Index buffer size present") {
        return Err(format!(
            "an index list at {at:#x} with an index buffer but not its size, or a size but no buffer"
        ));
    }
    let mut next = at + 4;
    // One word of the list, at `next`, which moves past it.
    fn one(
        read: &mut Read,
        next: &mut u64,
        name: &'static str,
        field: &str,
    ) -> Result<u64, String> {
        let w = word(read, *next, name)?;
        *next += by_name(name).size as u64;
        Ok(by_name(name).unpack(&w)?.get(field))
    }
    let lo = if indexed {
        one(read, &mut next, "Index List: Buffer lo", "Buffer lo")?
    } else {
        0
    };
    let (mut count, mut instances, mut start) = (0, 0, 0);
    if !indirect {
        count = one(read, &mut next, "Index List: Count", "Count")? as u32;
        instances = one(read, &mut next, "Index List: Instances", "Count")? as u32;
        start = one(read, &mut next, "Index List: Start", "Start")? as u32;
    }
    let indirect = if indirect {
        let w = word(read, next, "Index List: Indirect buffer")?;
        next += 8;
        let s = by_name("Index List: Indirect buffer").unpack(&w)?;
        Some((s.get("Address hi") << 32) | s.get("Address lo"))
    } else {
        None
    };
    let size = match hdr.get("Index size") {
        0 => 1,
        1 => 2,
        _ => 4,
    };
    let mut indices = if indexed {
        Some(Indices {
            va: (hdr.get("Index buffer hi") << 32) | lo,
            bytes: one(read, &mut next, "Index List: Buffer size", "Size")?,
            size,
            restart: hdr.flag("Restart enable"),
        })
    } else {
        // A draw with no index buffer reads no index: its restart flag,
        // index size and the high bits of an index buffer's address are
        // not read. Mesa leaves them zero; Apple's driver of 13.5 sets
        // some of them on a direct draw (card #2867, GPU YC5, stop G19).
        if hdr.flag("Restart enable")
            || hdr.get("Index buffer hi") != 0
            || hdr.get("Index size") != 0
        {
            log::debug!(
                "apple/agx: a direct draw at {at:#x} with the fields of an index buffer it has not (restart {}, size {}, high bits {}): not read",
                hdr.flag("Restart enable"),
                hdr.get("Index size"),
                hdr.get("Index buffer hi") != 0
            );
        }
        None
    };
    if let Some(va) = indirect {
        let words = if indexed { 5 } else { 4 };
        let raw = read_bytes(read, va, 4 * words, "the words of an indirect draw")?;
        let w = |i: usize| {
            u32::from_le_bytes([raw[4 * i], raw[4 * i + 1], raw[4 * i + 2], raw[4 * i + 3]])
        };
        count = w(0);
        instances = w(1);
        if let Some(i) = indices.as_mut() {
            let skip = u64::from(w(2)) * u64::from(i.size);
            i.va = i.va.wrapping_add(skip);
            i.bytes = i.bytes.saturating_sub(skip);
            start = w(3);
        } else {
            start = w(2);
        }
        // GZ18b: what the kernels before the draw wrote, for whoever asks
        // the log for it.
        log::debug!(
            "apple/agx: an indirect draw from {va:#x}: count {count}, instances {instances}, words {:?}, indices {:?}",
            (0..words).map(w).collect::<Vec<_>>(),
            indices.as_ref().map(|i| (i.va, i.bytes, i.size, i.restart))
        );
    }
    // GZ28: a list of no instances in line, as an indirect one, is a draw
    // of nothing: Mesa's Vulkan driver writes a draw of `instanceCount` 0
    // as it is, and the renderer skips it.
    Ok((
        Draw {
            primitive: hdr.get("Primitive") as u32,
            indices,
            count,
            instances,
            start,
            indirect,
            vertex: VertexState::default(),
            ppp: Arc::default(),
        },
        next,
    ))
}

/// Read a PPP record into `state`: the header, then each part it marks
/// present, in order, to exactly the record's end.
pub fn ppp_record(state: &mut PppState, record: &[u8]) -> Result<(), String> {
    let header = by_name("PPP Header").unpack(record)?;
    let mut at = 4usize;
    let mut take = |name: &'static str| -> Result<&[u8], String> {
        let s = by_name(name);
        let bytes = record.get(at..at + s.size).ok_or_else(|| {
            format!(
                "a PPP record of {} bytes ends inside its {name}",
                record.len()
            )
        })?;
        s.unpack(bytes)?;
        at += s.size;
        Ok(bytes)
    };
    for part in Part::BEFORE_VIEWPORTS {
        if header.flag(part.of().0) {
            state.parts.insert(part, take(part.of().1)?.to_vec());
        }
    }
    let count = header.get("Viewport count") as usize;
    if header.flag("Region clip") {
        state.region_clips.clear();
        for _ in 0..count {
            let r = by_name("Region clip").unpack(take("Region clip")?)?;
            state.region_clips.push(RegionClip {
                enable: r.flag("Enable"),
                min_x: r.get("Min X") as u32,
                max_x: r.get("Max X") as u32,
                min_y: r.get("Min Y") as u32,
                max_y: r.get("Max Y") as u32,
            });
        }
    }
    if header.flag("Viewport") {
        take("Viewport control")?;
        state.viewports.clear();
        for _ in 0..count {
            let v = by_name("Viewport").unpack(take("Viewport")?)?;
            state.viewports.push(Viewport {
                translate: [
                    v.float("Translate X"),
                    v.float("Translate Y"),
                    v.float("Translate Z"),
                ],
                scale: [v.float("Scale X"), v.float("Scale Y"), v.float("Scale Z")],
            });
        }
    }
    for part in Part::BEFORE_SHADER {
        if header.flag(part.of().0) {
            state.parts.insert(part, take(part.of().1)?.to_vec());
        }
    }
    if header.flag("Fragment shader") {
        let w0 = take("Fragment Shader Word 0")?.to_vec();
        let w1 = take("Fragment Shader Word 1")?.to_vec();
        let w2 = take("Fragment Shader Word 2")?.to_vec();
        let w3 = take("Fragment Shader Word 3")?.to_vec();
        let w0 = by_name("Fragment Shader Word 0").unpack(&w0)?;
        state.fragment_shader = Some(FragmentShader {
            counts: ShaderCounts::read(&w0),
            cf_binding_count: w0.get("CF binding count") as u32,
            pipeline: by_name("Fragment Shader Word 1")
                .unpack(&w1)?
                .get("Pipeline"),
            cf_bindings: by_name("Fragment Shader Word 2")
                .unpack(&w2)?
                .get("CF bindings"),
            word3: by_name("Fragment Shader Word 3")
                .unpack(&w3)?
                .get("Unknown") as u32,
        });
    }
    for part in Part::AFTER_SHADER {
        if header.flag(part.of().0) {
            state.parts.insert(part, take(part.of().1)?.to_vec());
        }
    }
    if at != record.len() {
        return Err(format!(
            "a PPP record of {} bytes whose parts take {at}",
            record.len()
        ));
    }
    Ok(())
}
