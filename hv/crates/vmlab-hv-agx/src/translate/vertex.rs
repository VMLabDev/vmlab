//! The vertex half of GP-c (GZ7b, `GZ7-REPORT.md` S2): what a vertex
//! shader of Mesa's GL driver needs beyond the arithmetic of slice 3.
//!
//! - **The vertex and instance numbers.** The chip starts a vertex shader
//!   with the vertex number in `r5` and the instance number in `r6` (GF13,
//!   `agx_abi.h`). The module stores `VertexIndex` and `InstanceIndex` there
//!   after the preamble and before the main program: the chip runs the
//!   preamble once for the draw with registers of its own, and Mesa's
//!   preambles use `r5` and `r6` as temporaries (GZ18b), which must not
//!   reach the main program's numbers. Vulkan's `VertexIndex` counts from the draw's
//!   first vertex, as the vertex number of a GL draw does. `InstanceIndex`
//!   counts from the first instance, so the renderer draws with a first
//!   instance of 0 and gives the base instance in the uniforms, where the
//!   VS prolog of Mesa reads it.
//! - **`load`** (slice 5, GF14, GD4), in a vertex or fragment program (a
//!   fragment shader's preamble loads its uniforms, GZ7c): the address
//!   is the 64-bit base plus
//!   the index (a register zero- or sign-extended, `.sx`, or an
//!   immediate), shifted left by the instruction's shift, in elements of the
//!   format (1, 2 or 4 bytes for `i8`, `i16`, `i32`). Each component of the
//!   mask is the next element. A 32-bit word of guest memory is reached by
//!   its GPU address through the address table of GD4, by device address
//!   (`PhysicalStorageBuffer64`): the push constants hold the table's
//!   address and the address of sixteen zero bytes. The table's first level
//!   has an entry for each 32 MiB of the 39-bit VA, the device address of a
//!   second level of 2048 entries, each the device address of a 16 KiB page
//!   or 0. A GPU address that maps nothing reads 0, through the zero bytes,
//!   with no branch, so the lookup stays straight code. A component at an
//!   address that is not a multiple of four is put together from the two
//!   words around it. Mesa's VS prolog loads float and 32-bit attributes
//!   as `i32`, which a triangle's position is, and an 8-bit or 16-bit
//!   normalized attribute with the converting format (`agx_nir_lower_vbo`):
//!   GZ31j converts `u8norm`, `s8norm`, `u16norm` and `s16norm`, an element
//!   of 1 or 2 bytes for each component, to a float of 32 or 16 bits as the
//!   registers are (GZ28r and GZ31c the packed formats). `f16` and the
//!   other formats that convert are refused by name.
//! - **`st_var`** (GF15): the outputs of a vertex shader are numbered in
//!   the UVS. Mesa's `agx_nir_lower_uvs` puts the position first, at 0 to
//!   3, and the point size after it when the shader writes one, which the
//!   GL driver's always does. Those are `Position` and `PointSize`. Every
//!   other index is a user varying (GZ9b): a scalar output at location
//!   `index / 4`, component `index % 4` ([`uvs_place`], or the draw's own
//!   [`super::Places`]), which the
//!   fragment shader's inputs meet at the same place when the renderer
//!   names its coefficient bindings by UVS index
//!   ([`super::Bindings::uvs_varyings`]). An index past the host's 32
//!   locations is refused by name.
//! - **The pre-shader** is the preamble of the main part, which the USC
//!   words name apart from the code (`PRESHADER`). It runs once for a draw
//!   and writes uniform registers (`uniform_store`). It is straight code that
//!   reads only uniforms, so every invocation computes the same values: it
//!   is translated in front of the main program, as for the background
//!   programs of GZ6. [`crate::program::from_parts`] puts a program together
//!   from the two pieces of guest memory.

use super::{Stage, Tx, alu::u64_type};
use crate::isa::{Hint, Instr, Kind, Op, Operand, enum_name};
use crate::spirv::{Id, Type, num, op, u32_type};

/// The register half of the vertex number, `r5` (`AGX_ABI_VIN_VERTEX_ID`).
pub const VERTEX_ID_HALF: u16 = 10;
/// The register half of the instance number, `r6`.
pub const INSTANCE_ID_HALF: u16 = 12;

/// The push constants of a module that reads memory: the device address of
/// the address table, then the device address of sixteen zero bytes, two
/// 64-bit words.
pub const PUSH_TABLE: u32 = 0;
pub const PUSH_ZERO: u32 = 8;
pub const PUSH_BYTES: u32 = 16;

/// The first level of the address table: an entry for each 32 MiB of the
/// 39-bit VA. The same layout as the renderer's (`vmlab-hv-devices`,
/// `apple/agx/vulkan.rs`, `address_table`).
pub const TABLE_TOP: u64 = 1 << (39 - 25);
/// Entries of a second level: the 16 KiB pages of 32 MiB.
pub const TABLE_SECOND: u64 = 2048;
/// The words between the two levels in a table of the renderer, whose second
/// levels follow them. The one at [`TABLE_MARKS`] is the device address of the
/// marks of the pages that a store by address wrote
/// ([`super::Bindings::mark_writes`]): a bit for each entry of the second
/// levels, one behind the other.
pub const TABLE_HEAD: u64 = 2;
pub const TABLE_MARKS: u64 = TABLE_TOP;
/// The page of the table.
pub const PAGE: u64 = 1 << 14;
/// The places an access in a loop keeps its page in, shared by the accesses
/// of a module (#1915).
pub const KEPT_PAGES: usize = 4;
/// The most bases of the loads of a fragment shader whose page a thread keeps
/// ([`Tx::base_address`]).
const KEPT_BASES: usize = 8;

/// `Position` and `PointSize` of SPIR-V.
const BUILTIN_POSITION: u32 = 0;
const BUILTIN_POINT_SIZE: u32 = 1;
/// `ClipDistance` and its capability (GZ31k).
const BUILTIN_CLIP_DISTANCE: u32 = 3;
const CAP_CLIP_DISTANCE: u32 = 32;
const BUILTIN_LAYER: u32 = num::BUILTIN_LAYER;
const BUILTIN_VIEWPORT_INDEX: u32 = num::BUILTIN_VIEWPORT_INDEX;
const BUILTIN_VERTEX_INDEX: u32 = 42;
const BUILTIN_INSTANCE_INDEX: u32 = 43;
const SC_PUSH_CONSTANT: u32 = 9;
const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
const CAP_PHYSICAL_STORAGE_BUFFER_ADDRESSES: u32 = 5347;
const MEMORY_ACCESS_ALIGNED: u32 = 2;
const OP_CONVERT_U_TO_PTR: u16 = 120;
const OP_ATOMIC_OR: u16 = 241;
const SCOPE_DEVICE: u32 = 1;

/// The UVS indices a module may place: four components to a location, in
/// the 32 locations of `maxVertexOutputComponents` 128.
pub const UVS_LIMIT: u32 = 128;

/// The most viewports of a draw, `HK_MAX_VIEWPORTS` of Mesa's Vulkan driver
/// and `PIPE_MAX_VIEWPORTS` of its GL driver: a vertex shader's viewport at
/// or past it is viewport 0 (GZ28l).
pub const MAX_VIEWPORTS: u32 = 16;

/// The location and component of UVS index `index`, where a vertex module
/// writes it and a fragment module reads it (GZ9b).
pub fn uvs_place(index: u32) -> (u32, u32) {
    (index / 4, index % 4)
}

/// The state of the vertex half in one translation.
#[derive(Default)]
pub(super) struct VertexState {
    position: Option<Id>,
    pub(super) point_size: Option<Id>,
    /// `Layer`, from the low half of the layer and viewport word (GZ26b2b).
    layer: Option<Id>,
    /// `ViewportIndex`, from the high half of that word (GZ28d).
    viewport: Option<Id>,
    /// GZ34d: the two as one float, `layer * 16 + viewport`, at the UVS
    /// place of the word ([`super::Interface::layer_varying`]).
    layer_word: Option<Id>,
    /// `ClipDistance`, the array of the user clip distances (GZ31k).
    clip: Option<Id>,
    pub(super) push: Option<Id>,
    /// The output of each user varying, by UVS index.
    varyings: std::collections::BTreeMap<u32, Id>,
    /// The kept pages of the accesses in loops (#1882, #1915): the page
    /// number and its device address, each a `Private` variable, and the
    /// accesses that took one so far.
    kept: Vec<(Id, Id)>,
    sites: usize,
    /// The bases of the loads, a uniform (`true`) or a register pair by its first
    /// half, each with its two variables, in turn when they are many.
    bases: Vec<((bool, i64), (Id, Id))>,
    next_base: usize,
    /// The page that the thread marked last (card #3215), a `Private`
    /// variable.
    marked: Option<Id>,
    /// The words of the last [`Tx::read_span`], each a `Private` variable.
    span: Vec<Id>,
    /// The loads of the run that are read together (card #3687).
    pub(super) groups: super::loads::Groups,
}

impl Tx<'_> {
    /// The vertex and instance numbers into `r5` and `r6`, at the start of a
    /// vertex module.
    pub(super) fn vertex_prologue(&mut self) {
        for (builtin, half) in [
            (BUILTIN_VERTEX_INDEX, VERTEX_ID_HALF),
            (BUILTIN_INSTANCE_INDEX, INSTANCE_ID_HALF),
        ] {
            let int = Type::Int {
                width: 32,
                signed: true,
            };
            let var = self.input(&int, builtin);
            let v = self.m.emit(op::LOAD, &int, &[var]);
            let v = self.m.emit(op::BITCAST, &u32_type(), &[v]);
            let d = Operand {
                kind: Kind::Reg,
                value: i64::from(half),
                size: 32,
                count: 1,
                hint: Hint::None,
                cache: false,
                lu: false,
                abs: false,
                neg: false,
                sat: false,
                sx: false,
            };
            self.write(&d, 0, v).expect("a register");
        }
    }

    /// The outputs the `st_var` of `code` write, with their starting
    /// values, at the start of the module ahead of any control flow: a
    /// position component the program never writes is 0, the point size
    /// 1, and a user varying 0.
    pub(super) fn vertex_output_prologue(&mut self, code: &[Instr]) {
        let mut position = false;
        let mut point_size = false;
        let mut layer = false;
        let mut clip = false;
        let mut user = std::collections::BTreeSet::new();
        for ins in code.iter().filter(|i| i.op == Op::StVar) {
            let index = ins.srcs[1];
            if index.kind != Kind::Imm {
                // GZ18b: an index in a register may be any index of the
                // draw's UVS, so each has its output.
                position = true;
                point_size |= self.bindings.uvs_point_size.is_some();
                layer |= self.bindings.uvs_layer.is_some();
                clip |= self.bindings.uvs_clip.is_some();
                for at in 4..self.bindings.uvs_outputs.min(UVS_LIMIT) {
                    if Some(at) != self.bindings.uvs_point_size
                        && Some(at) != self.bindings.uvs_layer
                        && self.clip_plane(at).is_none()
                    {
                        user.insert(at);
                    }
                }
                continue;
            }
            let at = index.value as u32;
            position |= at < 4;
            if Some(at) == self.bindings.uvs_point_size {
                point_size = true;
            } else if Some(at) == self.bindings.uvs_layer {
                layer = true;
            } else if self.clip_plane(at).is_some() {
                clip = true;
            } else if let Some((first, count)) = self.half_varyings(at) {
                user.extend((first..first + count).filter(|at| *at < UVS_LIMIT));
            } else if (4..UVS_LIMIT).contains(&at) {
                user.insert(at);
            }
        }
        for index in user {
            // G1181: a word with no place is read by nothing.
            let v = match self.bindings.word_place(index) {
                Some(place) => {
                    self.iface.varyings.push(index);
                    self.placed_output(place)
                }
                None => self.m.variable(num::SC_PRIVATE, &Type::Float),
            };
            let zero = self.m.constant_f32(0.0);
            self.m.emit_void(op::STORE, &[v, zero]);
            self.vs.varyings.insert(index, v);
        }
        if position {
            let v4 = Type::Vector(Box::new(Type::Float), 4);
            let v = self.builtin_output(&v4, BUILTIN_POSITION);
            // G2654 (card #3682): every pipeline with this shader gives a
            // vertex the same place, to the last bit. The renderer finds the
            // triangles that overlap with a pipeline of its own.
            self.m.decorate(v, num::DEC_INVARIANT, &[]);
            let zero = self.m.constant_f32(0.0);
            let z4 = self.m.constant_composite(&v4, &[zero; 4]);
            self.m.emit_void(op::STORE, &[v, z4]);
            self.vs.position = Some(v);
            self.iface.writes_position = true;
        }
        if point_size {
            let v = self.builtin_output(&Type::Float, BUILTIN_POINT_SIZE);
            let one = self.m.constant_f32(1.0);
            self.m.emit_void(op::STORE, &[v, one]);
            self.vs.point_size = Some(v);
            self.iface.writes_point_size = true;
        }
        if layer {
            let int = Type::Int {
                width: 32,
                signed: true,
            };
            self.layer_capability();
            let zero = self.m.constant_u32(0);
            let zero = self.m.emit(op::BITCAST, &int, &[zero]);
            let v = self.builtin_output(&int, BUILTIN_LAYER);
            self.m.emit_void(op::STORE, &[v, zero]);
            self.vs.layer = Some(v);
            // GZ28d: the viewport of the word, which the renderer gives the
            // host as the index into the draw's viewports.
            let v = self.builtin_output(&int, BUILTIN_VIEWPORT_INDEX);
            self.m.emit_void(op::STORE, &[v, zero]);
            self.vs.viewport = Some(v);
            self.iface.layer = true;
            // GZ34d: the two again as a user varying at the word's own
            // place in the UVS, which no other output takes, for the
            // geometry shader of wide lines in parts: a geometry shader
            // cannot read `Layer` or `ViewportIndex`, and must write both.
            let index = self.bindings.uvs_layer.filter(|i| *i < UVS_LIMIT);
            if let Some(place) = index.and_then(|i| self.bindings.word_place(i)) {
                let v = self.placed_output(place);
                let zero = self.m.constant_f32(0.0);
                self.m.emit_void(op::STORE, &[v, zero]);
                self.vs.layer_word = Some(v);
                self.iface.layer_varying = Some(place);
            }
        }
        // GZ31k: the user clip distances, each 0 until the program writes
        // it, which clips nothing.
        if let (true, Some((_, planes))) = (clip, self.bindings.uvs_clip) {
            self.m.capability(CAP_CLIP_DISTANCE);
            let t = Type::Array(Box::new(Type::Float), planes);
            let v = self.builtin_output(&t, BUILTIN_CLIP_DISTANCE);
            let zero = self.m.constant_f32(0.0);
            let zeros = self.m.constant_composite(&t, &vec![zero; planes as usize]);
            self.m.emit_void(op::STORE, &[v, zeros]);
            self.vs.clip = Some(v);
            self.iface.clip_distances = planes;
        }
    }

    /// A new scalar output at `(location, component)`.
    fn placed_output(&mut self, (location, component): (u32, u32)) -> Id {
        let v = self.m.variable(num::SC_OUTPUT, &Type::Float);
        self.m.decorate(v, num::DEC_LOCATION, &[location]);
        if component != 0 {
            self.m.decorate(v, num::DEC_COMPONENT, &[component]);
        }
        self.interface.push(v);
        v
    }

    /// The clip plane whose distance is at UVS index `at`, when the draw
    /// has user clip distances there (GZ31k).
    fn clip_plane(&self, at: u32) -> Option<u32> {
        let (first, planes) = self.bindings.uvs_clip?;
        at.checked_sub(first).filter(|plane| *plane < planes)
    }

    /// A pointer to the distance of clip plane `plane` in `ClipDistance`.
    fn clip_pointer(&mut self, var: Id, plane: u32) -> Id {
        let ptr_t = Type::Pointer(num::SC_OUTPUT, Box::new(Type::Float));
        let at = self.m.constant_u32(plane);
        self.m.emit(op::ACCESS_CHAIN, &ptr_t, &[var, at])
    }

    /// The position as the draw's `Cull` word takes it
    /// ([`super::PositionForm`], G51), at the end of a vertex module: the
    /// w clamped, and a position in screen space as the clip coordinates
    /// that the host's viewport puts back at the same pixels and depth. No
    /// source says what a screen position with a w that is not above 0
    /// interpolates by, and the host would clip it away, so it takes 1.
    pub(super) fn position_form(&mut self) {
        let form = self.bindings.position;
        let Some(var) = self.vs.position else {
            return;
        };
        if form == super::PositionForm::default() {
            return;
        }
        let (f, b) = (Type::Float, Type::Bool);
        let v4 = Type::Vector(Box::new(Type::Float), 4);
        let old = self.m.emit(op::LOAD, &v4, &[var]);
        let [x, y, z, mut w] =
            [0u32, 1, 2, 3].map(|c| self.m.emit(op::COMPOSITE_EXTRACT, &f, &[old, c]));
        let zero = self.m.constant_f32(0.0);
        let one = self.m.constant_f32(1.0);
        if let Some(bits) = form.w_clamp {
            let least = self.m.constant_f32(f32::from_bits(bits));
            let mut raise = self.m.emit(op::F_ORD_LESS_THAN, &b, &[w, least]);
            if form.screen.is_none() {
                let kept = self.m.emit(op::F_ORD_GREATER_THAN_EQUAL, &b, &[w, zero]);
                raise = self.m.emit(op::LOGICAL_AND, &b, &[raise, kept]);
            }
            w = self.m.emit(op::SELECT, &f, &[raise, least, w]);
        }
        let new = if let Some(side) = form.screen {
            let above = self.m.emit(op::F_ORD_GREATER_THAN, &b, &[w, zero]);
            w = self.m.emit(op::SELECT, &f, &[above, w, one]);
            let scale = self.m.constant_f32(2.0 / side as f32);
            let [x, y] = [x, y].map(|p| {
                let p = self.m.emit(op::F_MUL, &f, &[p, scale]);
                let p = self.m.emit(op::F_SUB, &f, &[p, one]);
                self.m.emit(op::F_MUL, &f, &[p, w])
            });
            let z = self.m.emit(op::F_MUL, &f, &[z, w]);
            self.m.emit(op::COMPOSITE_CONSTRUCT, &v4, &[x, y, z, w])
        } else {
            self.m.emit(op::COMPOSITE_CONSTRUCT, &v4, &[x, y, z, w])
        };
        self.m.emit_void(op::STORE, &[var, new]);
    }

    /// The host's indices, as the first and their count, of the 16-bit
    /// varyings that the word at UVS index `at` holds (G464,
    /// [`super::Bindings::uvs_halves`]).
    fn half_varyings(&self, at: u32) -> Option<(u32, u32)> {
        let (k, count) = self.bindings.uvs_halves?.of_word(at)?;
        Some((self.bindings.uvs_outputs + k, count))
    }

    pub(super) fn st_var(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage != Stage::Vertex {
            return Err("st_var outside a vertex program".into());
        }
        let (value, index) = (ins.srcs[0], ins.srcs[1]);
        if value.size != 32 {
            return Err("a 16-bit value".into());
        }
        if index.kind != Kind::Imm {
            return self.st_var_dynamic(&value, &index);
        }
        let index = index.value as u32;
        let bits = self.read(&value, 0, false).ok_or("value")?;
        let f = self.m.emit(op::BITCAST, &Type::Float, &[bits]);
        if index < 4 {
            let v4 = Type::Vector(Box::new(Type::Float), 4);
            let var = self.vs.position.ok_or("no position output")?;
            let old = self.m.emit(op::LOAD, &v4, &[var]);
            let new = self.m.emit(op::COMPOSITE_INSERT, &v4, &[f, old, index]);
            self.m.emit_void(op::STORE, &[var, new]);
            return Ok(());
        }
        if Some(index) == self.bindings.uvs_point_size {
            let var = self.vs.point_size.ok_or("no point size output")?;
            self.m.emit_void(op::STORE, &[var, f]);
            return Ok(());
        }
        // GZ26b2b: the layer is the low half of the word. GZ28d: the
        // viewport is the high half (`agx_nir_lower_uvs`), an index into
        // the draw's viewports, which the renderer gives the host in order.
        if Some(index) == self.bindings.uvs_layer {
            let (layer, viewport) = self.layer_viewport(bits);
            let var = self.vs.layer.ok_or("no layer output")?;
            self.m.emit_void(op::STORE, &[var, layer]);
            let var = self.vs.viewport.ok_or("no viewport output")?;
            self.m.emit_void(op::STORE, &[var, viewport]);
            if let Some(var) = self.vs.layer_word {
                let word = self.layer_word(layer, viewport);
                self.m.emit_void(op::STORE, &[var, word]);
            }
            return Ok(());
        }
        // GZ31k: the distance of a user clip plane.
        if let Some(plane) = self.clip_plane(index) {
            let var = self.vs.clip.ok_or("no clip distance output")?;
            let ptr = self.clip_pointer(var, plane);
            self.m.emit_void(op::STORE, &[ptr, f]);
            return Ok(());
        }
        // G464: the word holds one or two 16-bit varyings, the first in its
        // low half.
        if let Some((first, count)) = self.half_varyings(index) {
            for k in 0..count {
                let half = if k == 0 {
                    bits
                } else {
                    let sixteen = self.m.constant_u32(16);
                    self.m
                        .emit(op::SHIFT_RIGHT_LOGICAL, &u32_type(), &[bits, sixteen])
                };
                let value = self.half_to_float(half);
                let var = *self.vs.varyings.get(&(first + k)).ok_or_else(|| {
                    format!(
                        "16-bit varying {}, past the {UVS_LIMIT} the host's locations hold",
                        first + k
                    )
                })?;
                self.m.emit_void(op::STORE, &[var, value]);
            }
            return Ok(());
        }
        match self.vs.varyings.get(&index) {
            Some(var) => {
                self.m.emit_void(op::STORE, &[*var, f]);
                Ok(())
            }
            None => Err(format!(
                "UVS index {index}, past the {UVS_LIMIT} the host's locations hold"
            )),
        }
    }

    /// `st_var` with its UVS index in a register (GZ18b): the GL driver
    /// loads the index of a user varying from its system values when the
    /// shader is not linked with its fragment shader, as the rasterization
    /// shader of a geometry shader is (`load_uvs_index_agx`). Every output
    /// of the draw's UVS ([`super::Bindings::uvs_outputs`]) takes the value
    /// when the index is its own and keeps what it holds otherwise; an
    /// index past them writes nothing.
    fn st_var_dynamic(&mut self, value: &Operand, index: &Operand) -> Result<(), String> {
        if self.bindings.uvs_outputs == 0 {
            return Err("an index of the UVS in a register, and no UVS size for the draw".into());
        }
        if self.bindings.uvs_halves.is_some() {
            return Err("an index of the UVS in a register, in a draw with 16-bit varyings".into());
        }
        if !matches!(index.kind, Kind::Reg | Kind::Uniform) {
            return Err("an index of the UVS that is neither an immediate nor a register".into());
        }
        let bits = self.read(value, 0, false).ok_or("value")?;
        let f = self.m.emit(op::BITCAST, &Type::Float, &[bits]);
        let at = self.read(index, 0, false).ok_or("index")?;
        let b = Type::Bool;
        let v4 = Type::Vector(Box::new(Type::Float), 4);
        let position = self.vs.position.ok_or("no position output")?;
        for c in 0..4u32 {
            let k = self.m.constant_u32(c);
            let hit = self.m.emit(op::I_EQUAL, &b, &[at, k]);
            let old = self.m.emit(op::LOAD, &v4, &[position]);
            let was = self.m.emit(op::COMPOSITE_EXTRACT, &Type::Float, &[old, c]);
            let now = self.m.emit(op::SELECT, &Type::Float, &[hit, f, was]);
            let new = self.m.emit(op::COMPOSITE_INSERT, &v4, &[now, old, c]);
            self.m.emit_void(op::STORE, &[position, new]);
        }
        let mut scalars: Vec<(u32, Id)> = self.vs.varyings.iter().map(|(k, v)| (*k, *v)).collect();
        if let (Some(k), Some(v)) = (self.bindings.uvs_point_size, self.vs.point_size) {
            scalars.push((k, v));
        }
        // GZ31k: each user clip distance, through its element of
        // `ClipDistance`.
        if let (Some((first, planes)), Some(clip)) = (self.bindings.uvs_clip, self.vs.clip) {
            for plane in 0..planes {
                let ptr = self.clip_pointer(clip, plane);
                scalars.push((first + plane, ptr));
            }
        }
        for (k, var) in scalars {
            let kc = self.m.constant_u32(k);
            let hit = self.m.emit(op::I_EQUAL, &b, &[at, kc]);
            let old = self.m.emit(op::LOAD, &Type::Float, &[var]);
            let new = self.m.emit(op::SELECT, &Type::Float, &[hit, f, old]);
            self.m.emit_void(op::STORE, &[var, new]);
        }
        // GZ26b2b: the layer word's index writes the layer from its low
        // half, and (GZ28d) the viewport from its high half.
        if let (Some(k), Some(layer), Some(viewport)) =
            (self.bindings.uvs_layer, self.vs.layer, self.vs.viewport)
        {
            let int = Type::Int {
                width: 32,
                signed: true,
            };
            let (low, high) = self.layer_viewport(bits);
            let kc = self.m.constant_u32(k);
            let hit = self.m.emit(op::I_EQUAL, &b, &[at, kc]);
            for (var, value) in [(layer, low), (viewport, high)] {
                let old = self.m.emit(op::LOAD, &int, &[var]);
                let new = self.m.emit(op::SELECT, &int, &[hit, value, old]);
                self.m.emit_void(op::STORE, &[var, new]);
            }
            if let Some(var) = self.vs.layer_word {
                let word = self.layer_word(low, high);
                let old = self.m.emit(op::LOAD, &Type::Float, &[var]);
                let new = self.m.emit(op::SELECT, &Type::Float, &[hit, word, old]);
                self.m.emit_void(op::STORE, &[var, new]);
            }
        }
        Ok(())
    }

    /// The layer and the viewport of the layer and viewport word `bits`,
    /// its low and its high 16 bits, as the signed integers of `Layer` and
    /// `ViewportIndex`.
    ///
    /// GZ28l (N3 of #1948): a viewport at or past [`MAX_VIEWPORTS`] is
    /// viewport 0. Vulkan leaves an index past the draw's count undefined;
    /// hk passes it to the hardware unchecked and lavapipe's draw module
    /// reads one past its 16 as 0, and no driver drops the primitive. The
    /// renderer gives the host [`MAX_VIEWPORTS`] viewports for a draw of
    /// such a shader, each past the draw's count a copy of its first, so an
    /// index past the count draws into viewport 0 too.
    fn layer_viewport(&mut self, bits: Id) -> (Id, Id) {
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let mask = self.m.constant_u32(0xffff);
        let low = self.m.emit(op::BITWISE_AND, &u32_type(), &[bits, mask]);
        let low = self.m.emit(op::BITCAST, &int, &[low]);
        let sixteen = self.m.constant_u32(16);
        let high = self
            .m
            .emit(op::SHIFT_RIGHT_LOGICAL, &u32_type(), &[bits, sixteen]);
        let most = self.m.constant_u32(MAX_VIEWPORTS);
        let inside = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[high, most]);
        let zero = self.m.constant_u32(0);
        let high = self.m.emit(op::SELECT, &u32_type(), &[inside, high, zero]);
        let high = self.m.emit(op::BITCAST, &int, &[high]);
        (low, high)
    }

    /// GZ34d: the layer `layer` and the viewport `viewport` (of
    /// [`Tx::layer_viewport`]) as one float, `layer * 16 + viewport`: the
    /// layer is below 65536 and the viewport below 16, so the sum is below
    /// 2^20 and the float holds it exactly.
    fn layer_word(&mut self, layer: Id, viewport: Id) -> Id {
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let sixteen = self.m.constant_i32(16);
        let shifted = self.m.emit(op::I_MUL, &int, &[layer, sixteen]);
        let sum = self.m.emit(op::I_ADD, &int, &[shifted, viewport]);
        self.m.emit(op::CONVERT_S_TO_F, &Type::Float, &[sum])
    }

    fn builtin_output(&mut self, t: &Type, builtin: u32) -> Id {
        let v = self.m.variable(num::SC_OUTPUT, t);
        self.m.decorate(v, num::DEC_BUILTIN, &[builtin]);
        self.interface.push(v);
        v
    }

    pub(super) fn load(&mut self, ins: &Instr) -> Result<(), String> {
        // A draw's pipeline carries the address table in its push constants
        // for both its shaders (GZ7c): the fragment shader's preamble of
        // Mesa's GL driver loads its uniforms from memory. An end-of-tile
        // program's dispatch has none, so a `load` there is refused, never
        // translated into a read of push constants its layout does not
        // declare (GD8, GR8); the renderer refuses a background program
        // that reads memory the same way. A kernel's dispatch has the table
        // (GZ14b).
        if self.stage == Stage::Compute {
            return Err("load in a compute program: its dispatch has no address table".into());
        }
        let (dest, base) = (ins.dests[0], ins.srcs[0]);
        let format = enum_name(crate::isa::FORMAT, ins.modifier("format").unwrap_or(0));
        // GZ28r, GZ31c: a packed format (the two packed floats and
        // rgb10a2) is one 32-bit element whose channels convert to floats,
        // of 32 or 16 bits as the registers are.
        let packed = format.and_then(super::TexelFormat::isa_packed);
        // GZ31j: a normalised format is one element of 1 or 2 bytes for
        // each component, which converts to a float.
        let norm = format.and_then(super::TexelFormat::isa_norm);
        let size: u64 = match format {
            Some("i8") => 1,
            Some("i16") => 2,
            Some("i32") => 4,
            _ if packed.is_some() => 4,
            other => match &norm {
                Some(f) => u64::from(f.bytes),
                None => {
                    return Err(format!(
                        "the format {} converts, which only i8, i16, i32, the normalised formats and the packed ones do not",
                        other.unwrap_or("?")
                    ));
                }
            },
        };
        if dest.kind != Kind::Reg || (dest.size == 16 && size == 4 && packed.is_none()) {
            return Err("a 32-bit element into 16-bit registers".into());
        }
        if !matches!(base.kind, Kind::Reg | Kind::Uniform) || base.size != 64 {
            return Err("the base is not a 64-bit register or uniform pair".into());
        }
        let mask = ins.modifier("mask").unwrap_or(0);
        let first = u64::from(mask.trailing_zeros());
        // The words of the components from the first of the mask to its last,
        // and the place of the first byte in them. Every component of a packed
        // format is a channel of one element.
        let (span, skipped) = match self.grouped(ins)? {
            Some(read) => read,
            None => {
                let element = self.load_element(ins, size)?;
                let from = (base.kind == Kind::Uniform, base.value);
                let span = match &packed {
                    Some(_) => vec![self.read_element(element, 4, Some(from))],
                    None if mask != 0 => {
                        let w = u64_type();
                        let k = self.m.constant_u64(first * size);
                        let start = self.m.emit(op::I_ADD, &w, &[element, k]);
                        let bytes = (u64::from(32 - mask.leading_zeros()) - first) * size;
                        match bytes {
                            ..=4 => vec![self.read_element(start, bytes, Some(from))],
                            _ => self.read_span(start, bytes.div_ceil(4) as u32, from),
                        }
                    }
                    None => Vec::new(),
                };
                (span, 0)
            }
        };
        let decoded = packed.as_ref().map(|f| self.decode_texel(f, &span[..1]));
        let mut n: u16 = 0;
        for c in 0..4u64 {
            if mask & (1 << c) == 0 {
                continue;
            }
            let v = match decoded {
                Some(d) if dest.size == 16 => {
                    let f = self.m.emit(op::BITCAST, &Type::Float, &[d[c as usize]]);
                    self.half(f)
                }
                Some(d) => d[c as usize],
                None => {
                    let raw = self.span_bytes(&span, skipped + (c - first) * size, size);
                    match &norm {
                        Some(f) => self.norm_to_register(f, raw, dest.size),
                        None => raw,
                    }
                }
            };
            self.write(&dest, n, v).ok_or("dest")?;
            n += 1;
        }
        if n != u16::from(dest.count) {
            return Err("the mask and the registers differ".into());
        }
        Ok(())
    }

    /// The GPU address of the element that the load `ins` names, of `size` bytes.
    fn load_element(&mut self, ins: &Instr, size: u64) -> Result<Id, String> {
        let (base, index) = (ins.srcs[0], ins.srcs[1]);
        let w = u64_type();
        let base = self.read_wide(&base).ok_or("base")?;
        let index = match index.kind {
            Kind::Imm => self.m.constant_u64(index.value as u64),
            Kind::Reg => {
                let v = self.read(&index, 0, false).ok_or("index")?;
                let extend = if index.sx {
                    op::S_CONVERT
                } else {
                    op::U_CONVERT
                };
                self.m.emit(extend, &w, &[v])
            }
            _ => return Err("index".into()),
        };
        let shift = u64::from(ins.modifier("shift").unwrap_or(0));
        let scale = self.m.constant_u64(size << shift);
        let offset = self.m.emit(op::I_MUL, &w, &[index, scale]);
        Ok(self.m.emit(op::I_ADD, &w, &[base, offset]))
    }

    /// `count` words, two to four, of guest memory from the GPU address
    /// `start`, which need not be a multiple of four, each 0 where nothing
    /// maps (card #3221).
    ///
    /// The words of an address that is a multiple of four and that are all
    /// in one page are read by one walk of the address table and one load.
    /// Other ones are read word by word, one more than `count`, and put
    /// together ([`Self::span_by_word`]).
    fn read_span(&mut self, start: Id, count: u32, base: (bool, i64)) -> Vec<Id> {
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        while self.vs.span.len() < count as usize {
            let var = self.m.variable(num::SC_PRIVATE, &u);
            self.vs.span.push(var);
        }
        let out: Vec<Id> = self.vs.span[..count as usize].to_vec();
        let zero = self.m.constant_u32(0);
        let three = self.m.constant_u32(3);
        let not3 = self.m.constant_u64(!3);
        let start_low = self.m.emit(op::U_CONVERT, &u, &[start]);
        let low = self.m.emit(op::BITWISE_AND, &u, &[start_low, three]);
        let aligned = self.m.emit(op::BITWISE_AND, &w, &[start, not3]);
        let in_page = self.m.constant_u32(PAGE as u32 - 4);
        let offset = self.m.emit(op::BITWISE_AND, &u, &[start_low, in_page]);
        let whole = self.m.emit(op::I_EQUAL, &b, &[low, zero]);
        let last = self.m.constant_u32(PAGE as u32 - 4 * count);
        let same = self.m.emit(op::U_LESS_THAN_EQUAL, &b, &[offset, last]);
        let whole = self.m.emit(op::LOGICAL_AND, &b, &[whole, same]);
        let at = self.base_address(aligned, base);
        let one = self.m.id();
        let each = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[whole, one, each]);
        self.m.label(one);
        let t = Type::Vector(Box::new(u.clone()), count);
        let read = self.guest_load(at.0, &t);
        for (n, var) in out.iter().enumerate() {
            let v = self.m.emit(op::COMPOSITE_EXTRACT, &u, &[read, n as u32]);
            self.m.emit_void(op::STORE, &[*var, v]);
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(each);
        self.span_by_word(aligned, offset, low, at, &out);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        out.iter()
            .map(|var| self.m.emit(op::LOAD, &u, &[*var]))
            .collect()
    }

    /// The words of `out` from the bytes `low` past `aligned`, which is
    /// `offset` in its page; `at` is its device address and whether it maps.
    ///
    /// These words and the one after them are at most 20 bytes, in at most
    /// two pages, so one more walk of the table finds all of them. A loop
    /// with a walk for each word was a fourth of the time that the host's
    /// compiler took for a long program (G1613, card #3598), and a walk
    /// for each word without a loop was more (G2120).
    fn span_by_word(&mut self, aligned: Id, offset: Id, low: Id, at: (Id, Id), out: &[Id]) {
        let w = u64_type();
        let u = u32_type();
        let page = self.m.constant_u64(!(PAGE - 1));
        let end = self.m.constant_u64(4 * out.len() as u64);
        let end = self.m.emit(op::I_ADD, &w, &[aligned, end]);
        let end = self.m.emit(op::BITWISE_AND, &w, &[end, page]);
        // The start of the page of the last word.
        let (second, _) = self.device_address(end);
        let page = self.m.constant_u32(PAGE as u32);
        let (at, maps) = at;
        let mut before = self.guest_load(at, &u);
        for (n, var) in out.iter().enumerate() {
            let by = 4 * (n as u32 + 1);
            let k = self.m.constant_u32(by);
            let past = self.m.emit(op::I_ADD, &u, &[offset, k]);
            let same = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[past, page]);
            let in_second = self.m.emit(op::I_SUB, &u, &[past, page]);
            let base = self.m.emit(op::SELECT, &w, &[same, at, second]);
            // The zero bytes, for a page that does not map, are sixteen.
            let k = match by {
                16 => {
                    let zero = self.m.constant_u32(0);
                    self.m.emit(op::SELECT, &u, &[maps, k, zero])
                }
                _ => k,
            };
            let by = self.m.emit(op::SELECT, &u, &[same, k, in_second]);
            let by = self.m.emit(op::U_CONVERT, &w, &[by]);
            let from = self.m.emit(op::I_ADD, &w, &[base, by]);
            let word = self.guest_load(from, &u);
            let whole = self.funnel(low, before, word);
            self.m.emit_void(op::STORE, &[*var, whole]);
            before = word;
        }
    }

    /// The `size` bytes at byte `at`, a multiple of `size`, of `span`,
    /// zero-extended to 32 bits.
    fn span_bytes(&mut self, span: &[Id], at: u64, size: u64) -> Id {
        let u = u32_type();
        let word = span[(at / 4) as usize];
        if size == 4 {
            return word;
        }
        let shift = self.m.constant_u32(8 * (at % 4) as u32);
        let mask = self.m.constant_u32(((1u64 << (8 * size)) - 1) as u32);
        let v = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[word, shift]);
        self.m.emit(op::BITWISE_AND, &u, &[v, mask])
    }

    /// The four bytes from byte `low`, 0 to 3 in 32 bits, of the words `w0`
    /// and `w1`.
    pub(super) fn funnel(&mut self, low: Id, w0: Id, w1: Id) -> Id {
        let u = u32_type();
        let eight = self.m.constant_u32(8);
        let sh = self.m.emit(op::I_MUL, &u, &[low, eight]);
        // A shift by 32 is undefined in SPIR-V, so the second word is shifted
        // by one and by the rest: at an aligned address nothing of it is left.
        let most = self.m.constant_u32(31);
        let back = self.m.emit(op::I_SUB, &u, &[most, sh]);
        let one = self.m.constant_u32(1);
        let a = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[w0, sh]);
        let b = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[w1, one]);
        let b = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[b, back]);
        self.m.emit(op::BITWISE_OR, &u, &[a, b])
    }

    /// `size` bytes, at most four, of guest memory at the GPU address `va`,
    /// zero-extended to 32 bits.
    pub(super) fn read_bytes(&mut self, va: Id, size: u64) -> Id {
        let v = self.read_element(va, size, None);
        if size == 4 {
            return v;
        }
        let m = self.m.constant_u32(((1u64 << (8 * size)) - 1) as u32);
        self.m.emit(op::BITWISE_AND, &u32_type(), &[v, m])
    }

    /// The word whose low `size` bytes, at most four, are those from the GPU
    /// address `va` on, 0 where nothing maps; what its other bytes are is not
    /// defined. `base` is the base of the load, for the page that is kept of it.
    ///
    /// The word that holds the first byte holds all of them at each address but
    /// a few: a half is in two words only at the last byte of one. So one word
    /// is read, and the next one where it is needed (card #3687).
    fn read_element(&mut self, va: Id, size: u64, base: Option<(bool, i64)>) -> Id {
        let w = u64_type();
        let u = u32_type();
        let not3 = self.m.constant_u64(!3);
        let aligned = self.m.emit(op::BITWISE_AND, &w, &[va, not3]);
        let (at, _) = match base {
            Some(base) => self.base_address(aligned, base),
            None => self.device_address(aligned),
        };
        let word = self.guest_load(at, &u);
        let three = self.m.constant_u32(3);
        let low = self.m.emit(op::U_CONVERT, &u, &[va]);
        let low = self.m.emit(op::BITWISE_AND, &u, &[low, three]);
        let shift = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[low, three]);
        let first = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[word, shift]);
        if size == 1 {
            return first;
        }
        let out = match self.vs.span.first() {
            Some(var) => *var,
            None => {
                let var = self.m.variable(num::SC_PRIVATE, &u);
                self.vs.span.push(var);
                var
            }
        };
        self.m.emit_void(op::STORE, &[out, first]);
        let last = self.m.constant_u32(4 - size as u32);
        let over = self.m.emit(op::U_GREATER_THAN, &Type::Bool, &[low, last]);
        self.where_true(over, |tx| {
            let four = tx.m.constant_u64(4);
            let next = tx.m.emit(op::I_ADD, &w, &[aligned, four]);
            let next = tx.device_word(next);
            // `low` is not 0 here, so the shift is below 32.
            let thirty_two = tx.m.constant_u32(32);
            let back = tx.m.emit(op::I_SUB, &u, &[thirty_two, shift]);
            let high = tx.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[next, back]);
            let all = tx.m.emit(op::BITWISE_OR, &u, &[first, high]);
            tx.m.emit_void(op::STORE, &[out, all]);
        });
        self.m.emit(op::LOAD, &u, &[out])
    }

    /// The push constants of the address table.
    fn push(&mut self) -> Id {
        if let Some(p) = self.vs.push {
            return p;
        }
        self.m.capability(num::CAP_INT64);
        self.m.capability(CAP_PHYSICAL_STORAGE_BUFFER_ADDRESSES);
        self.m.extension("SPV_KHR_physical_storage_buffer");
        self.m.physical_storage_buffer();
        // A kernel's push constants add its global size (GZ14b).
        let (t, bytes) = if self.stage == Stage::Kernel {
            let words = super::KERNEL_PUSH_BYTES / 8;
            (
                Type::Block(Box::new(Type::Array(Box::new(u64_type()), words))),
                super::KERNEL_PUSH_BYTES,
            )
        } else if self.draw_steps || self.point_check || self.texture_check || self.call_check {
            // #1889: the budget and the status word after the two words of
            // a computed texture, which a module without one leaves unread;
            // N3 of GZ33o: the status word of the point size check, G2031
            // that of the check of a texture number, and G2210 that of the
            // check of a function.
            let words = super::STEPS_PUSH_BYTES / 8;
            (
                Type::Block(Box::new(Type::Array(Box::new(u64_type()), words))),
                super::STEPS_PUSH_BYTES,
            )
        } else if self.takes_computed_push() {
            // GZ24: the table's keys and the probe's buffer after them.
            (
                Type::Block(Box::new(Type::Vector(Box::new(u64_type()), 4))),
                super::computed::COMPUTED_PUSH_BYTES,
            )
        } else {
            (
                Type::Block(Box::new(Type::Vector(Box::new(u64_type()), 2))),
                PUSH_BYTES,
            )
        };
        let p = self.m.variable(SC_PUSH_CONSTANT, &t);
        self.iface.push_bytes = bytes;
        self.vs.push = Some(p);
        p
    }

    pub(super) fn push_word(&mut self, offset: u32) -> Id {
        let p = self.push();
        let w = u64_type();
        let zero = self.m.constant_u32(0);
        let which = self.m.constant_u32(offset / 8);
        let ptr = self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(SC_PUSH_CONSTANT, Box::new(w.clone())),
            &[p, zero, which],
        );
        self.m.emit(op::LOAD, &w, &[ptr])
    }

    /// A load of `t` at the device address `address`.
    pub(super) fn device_load(&mut self, address: Id, t: &Type, align: u32) -> Id {
        let ptr_ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(t.clone()));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ptr_ty, &[address]);
        self.m
            .emit(op::LOAD, t, &[ptr, MEMORY_ACCESS_ALIGNED, align])
    }

    /// The 32-bit word at the 4-aligned GPU address `va`, through the
    /// address table; 0 where nothing maps.
    pub(super) fn device_word(&mut self, va: Id) -> Id {
        let (at, _) = self.device_address(va);
        self.guest_load(at, &u32_type())
    }

    /// A load of `t`, words of guest memory, at the device address `at`.
    pub(super) fn guest_load(&mut self, at: Id, t: &Type) -> Id {
        if self.stage == Stage::Kernel || self.volatile_loads {
            let ptr_ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(t.clone()));
            let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ptr_ty, &[at]);
            return self.m.emit(
                op::LOAD,
                t,
                &[ptr, super::kernel::MEMORY_ACCESS_VOLATILE_ALIGNED, 4],
            );
        }
        self.device_load(at, t, 4)
    }

    /// The device address of the GPU address `va` through the address
    /// table, and whether it maps; the address of the zero bytes where it
    /// does not.
    ///
    /// #1882: inside a loop an access keeps the page it found last, in two
    /// `Private` variables, and walks the table again only for another
    /// page. A thread that walks a buffer, such as the copy of dEQP's
    /// `commonPrograms`, then reads the two levels of the table once a page
    /// and not at every word. The table does not change during a
    /// submission, and a page that does not map is kept as 0, which no
    /// page of the table is.
    ///
    /// #1915: the accesses of a module share [`KEPT_PAGES`] places, the
    /// n-th access in a loop the place n modulo [`KEPT_PAGES`], so that
    /// neighbouring accesses of a pass (the load and the store of a copy)
    /// keep a page each. A place for each access was two 64-bit values
    /// live through the loops for each of the up to 81 accesses of Mesa's
    /// triangle and quad tessellators, and the tessellation cases failed on
    /// RADV. A key that matches gives the right page whoever wrote it, so
    /// sharing changes no result.
    pub(super) fn device_address(&mut self, va: Id) -> (Id, Id) {
        if self.loops == 0 {
            return self.table_walk(va);
        }
        let place = self.vs.sites % KEPT_PAGES;
        self.vs.sites += 1;
        let vars = match self.vs.kept.get(place) {
            Some(&k) => k,
            None => {
                let vars = self.kept_page();
                self.vs.kept.push(vars);
                vars
            }
        };
        self.kept_address(va, vars)
    }

    /// [`Tx::device_address`] of a load from `base`. A fragment shader keeps the
    /// page of each base, also outside a loop: the loads from one base are mostly
    /// members of one structure, and the two reads of the table, one after the
    /// other, take the thread as long as the load itself (G1611, card #3598).
    pub(super) fn base_address(&mut self, va: Id, base: (bool, i64)) -> (Id, Id) {
        if self.stage != Stage::Fragment {
            return self.device_address(va);
        }
        let vars = match self.vs.bases.iter().find(|b| b.0 == base) {
            Some(b) => b.1,
            None if self.vs.bases.len() < KEPT_BASES => {
                let vars = self.kept_page();
                self.vs.bases.push((base, vars));
                vars
            }
            None => {
                let place = self.vs.next_base % KEPT_BASES;
                self.vs.next_base += 1;
                self.vs.bases[place].0 = base;
                self.vs.bases[place].1
            }
        };
        self.kept_address(va, vars)
    }

    /// The two variables of a page that a thread keeps: its number and its device
    /// address.
    fn kept_page(&mut self) -> (Id, Id) {
        let w = u64_type();
        let c0 = self.m.constant_u64(0);
        let never = self.m.constant_u64(u64::MAX);
        let key = self.m.variable_init(num::SC_PRIVATE, &w, never);
        let kept = self.m.variable_init(num::SC_PRIVATE, &w, c0);
        (key, kept)
    }

    /// [`Tx::device_address`] with the page that the thread keeps in the two
    /// variables, or else by the table, which then takes its place there.
    fn kept_address(&mut self, va: Id, (key, kept): (Id, Id)) -> (Id, Id) {
        let w = u64_type();
        let b = Type::Bool;
        let c0 = self.m.constant_u64(0);
        let k14 = self.m.constant_u64(14);
        let number = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[va, k14]);
        let last = self.m.emit(op::LOAD, &w, &[key]);
        let hit = self.m.emit(op::I_EQUAL, &b, &[number, last]);
        let walk = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[hit, merge, walk]);
        self.m.label(walk);
        let start = self.m.constant_u64(!(PAGE - 1));
        let start = self.m.emit(op::BITWISE_AND, &w, &[va, start]);
        let (found, present) = self.table_walk(start);
        let found = self.m.emit(op::SELECT, &w, &[present, found, c0]);
        self.m.emit_void(op::STORE, &[kept, found]);
        self.m.emit_void(op::STORE, &[key, number]);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        let page = self.m.emit(op::LOAD, &w, &[kept]);
        let present = self.m.emit(op::I_NOT_EQUAL, &b, &[page, c0]);
        let in_page = self.m.constant_u64(PAGE - 1);
        let off = self.m.emit(op::BITWISE_AND, &w, &[va, in_page]);
        let at = self.m.emit(op::I_ADD, &w, &[page, off]);
        let zero_page = self.push_word(PUSH_ZERO);
        let at = self.m.emit(op::SELECT, &w, &[present, at, zero_page]);
        (at, present)
    }

    /// Mark the page of the GPU address `va`, which maps and which the thread
    /// writes ([`super::Bindings::mark_writes`]). The mark is a bit that only
    /// an atomic OR sets, and only when a load does not show it yet: a load
    /// of an old word costs an OR more and loses nothing.
    pub(super) fn mark_written(&mut self, va: Id) {
        if !self.mark_writes {
            return;
        }
        let (w, u, b) = (u64_type(), u32_type(), Type::Bool);
        let marked = match self.vs.marked {
            Some(marked) => marked,
            None => {
                let never = self.m.constant_u64(u64::MAX);
                let marked = self.m.variable_init(num::SC_PRIVATE, &w, never);
                self.vs.marked = Some(marked);
                marked
            }
        };
        let k14 = self.m.constant_u64(14);
        let page = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[va, k14]);
        let last = self.m.emit(op::LOAD, &w, &[marked]);
        let other = self.m.emit(op::I_NOT_EQUAL, &b, &[page, last]);
        let after = self.when(other);
        self.m.emit_void(op::STORE, &[marked, page]);
        // The place of the page's entry among those of the second levels.
        let table = self.push_word(PUSH_TABLE);
        let c8 = self.m.constant_u64(8);
        let k25 = self.m.constant_u64(25);
        let top_mask = self.m.constant_u64(TABLE_TOP - 1);
        let top = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[va, k25]);
        let top = self.m.emit(op::BITWISE_AND, &w, &[top, top_mask]);
        let top = self.m.emit(op::I_MUL, &w, &[top, c8]);
        let first = self.m.emit(op::I_ADD, &w, &[table, top]);
        let second = self.device_load(first, &w, 8);
        let start = self.m.constant_u64(8 * (TABLE_TOP + TABLE_HEAD));
        let start = self.m.emit(op::I_ADD, &w, &[table, start]);
        let before = self.m.emit(op::I_SUB, &w, &[second, start]);
        let k3 = self.m.constant_u64(3);
        let before = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[before, k3]);
        let second_mask = self.m.constant_u64(TABLE_SECOND - 1);
        let entry = self.m.emit(op::BITWISE_AND, &w, &[page, second_mask]);
        let entry = self.m.emit(op::I_ADD, &w, &[before, entry]);
        // Its bit.
        let at = self.m.constant_u64(8 * TABLE_MARKS);
        let at = self.m.emit(op::I_ADD, &w, &[table, at]);
        let marks = self.device_load(at, &w, 8);
        let k5 = self.m.constant_u64(5);
        let word = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[entry, k5]);
        let c4 = self.m.constant_u64(4);
        let word = self.m.emit(op::I_MUL, &w, &[word, c4]);
        let word = self.m.emit(op::I_ADD, &w, &[marks, word]);
        let bit = self.m.emit(op::U_CONVERT, &u, &[entry]);
        let c31 = self.m.constant_u32(31);
        let bit = self.m.emit(op::BITWISE_AND, &u, &[bit, c31]);
        let one = self.m.constant_u32(1);
        let bit = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[one, bit]);
        let had = self.device_load(word, &u, 4);
        let had = self.m.emit(op::BITWISE_AND, &u, &[had, bit]);
        let zero = self.m.constant_u32(0);
        let new = self.m.emit(op::I_EQUAL, &b, &[had, zero]);
        let set = self.when(new);
        let ptr_ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u.clone()));
        let ptr = self.m.emit(OP_CONVERT_U_TO_PTR, &ptr_ty, &[word]);
        let scope = self.m.constant_u32(SCOPE_DEVICE);
        self.m.emit(OP_ATOMIC_OR, &u, &[ptr, scope, zero, bit]);
        self.close(set);
        self.close(after);
    }

    /// [`Tx::device_address`] by the two levels of the table.
    fn table_walk(&mut self, va: Id) -> (Id, Id) {
        let w = u64_type();
        let b = Type::Bool;
        let table = self.push_word(PUSH_TABLE);
        let zero_page = self.push_word(PUSH_ZERO);
        let c0 = self.m.constant_u64(0);
        // The offsets in the two levels and in the page are of 32 bits, as
        // an operation of 64 bits is several for the host.
        let u = u32_type();
        let field = |tx: &mut Self, from: Id, mask: u64| {
            let mask = tx.m.constant_u32(mask as u32);
            let v = tx.m.emit(op::BITWISE_AND, &u, &[from, mask]);
            tx.m.emit(op::U_CONVERT, &w, &[v])
        };
        let low = self.m.emit(op::U_CONVERT, &u, &[va]);
        // A VA past 39 bits maps nothing.
        let k32 = self.m.constant_u64(32);
        let high = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[va, k32]);
        let high = self.m.emit(op::U_CONVERT, &u, &[high]);
        let k128 = self.m.constant_u32(1 << (39 - 32));
        let inside = self.m.emit(op::U_LESS_THAN, &b, &[high, k128]);
        let k = self.m.constant_u64(25 - 3);
        let top = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[va, k]);
        let top = self.m.emit(op::U_CONVERT, &u, &[top]);
        let top = field(self, top, 8 * (TABLE_TOP - 1));
        let first = self.m.emit(op::I_ADD, &w, &[table, top]);
        let second = self.device_load(first, &w, 8);
        let mapped = self.m.emit(op::I_NOT_EQUAL, &b, &[second, c0]);
        let mapped = self.m.emit(op::LOGICAL_AND, &b, &[mapped, inside]);
        let k = self.m.constant_u32(14 - 3);
        let entry = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[low, k]);
        let entry = field(self, entry, 8 * (TABLE_SECOND - 1));
        let entry = self.m.emit(op::I_ADD, &w, &[second, entry]);
        let entry = self.m.emit(op::SELECT, &w, &[mapped, entry, zero_page]);
        let page = self.device_load(entry, &w, 8);
        let present = self.m.emit(op::I_NOT_EQUAL, &b, &[page, c0]);
        let present = self.m.emit(op::LOGICAL_AND, &b, &[present, mapped]);
        let off = field(self, low, PAGE - 1);
        let at = self.m.emit(op::I_ADD, &w, &[page, off]);
        let at = self.m.emit(op::SELECT, &w, &[present, at, zero_page]);
        (at, present)
    }
}

#[cfg(test)]
#[path = "vertex_tests.rs"]
mod tests;
