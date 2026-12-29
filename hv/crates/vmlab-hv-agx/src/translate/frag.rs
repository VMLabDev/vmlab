//! Slice 4 of GP-c less sampling (GZ9): the instructions of a fragment
//! program that are the GPU's own.
//!
//! - `iter` and `iterproj` (GF15): a coefficient register names one
//!   component of a varying through the bindings Mesa's compiler chose
//!   ([`CfBinding`]). Each bound component is a scalar input of the module,
//!   at the location of its slot ([`Interface::inputs`]), `Flat` for a flat
//!   binding and `NoPerspective` for a linear one. `iterproj` divides by the
//!   coefficient of `1/w`, which is what a perspective-correct input already
//!   is, so it is the input; `iter` of a linear binding is the input too.
//!   The z and w of the position are `FragCoord`'s. The centroid and the
//!   sample of the interpolation are `InterpolateAtCentroid` and
//!   `InterpolateAtSample`. GZ30b: a coefficient register named by a
//!   register (a varying array read at an index the program computes) is
//!   the bound register whose number the register holds, chosen by
//!   `OpSelect` among every register the iterator can read. G1180: at a
//!   pixel's centre in a flat triangle the value is that of the plane the
//!   real GPU finds ([`super::planes`]), not the host's. The point
//!   coordinate (coefficient source 2, [`SLOT_POINT_COORD`]) is
//!   `PointCoord` in a draw of points, and fixed values in any other
//!   ([`PointCoord`], GZ30e).
//! - `ldcf`: the three plane coefficients `A`, `B`, `C` of a component,
//!   with `A x + B y + C` its value at the pixel `(x, y)` of the tile. A flat
//!   component is `(0, v, v)` (Mesa's lowering takes `C`, or `B` for the
//!   first vertex of a fan). A smooth one is computed from the screen-space
//!   derivatives of its linear form (the value times `1/w` for a
//!   perspective binding), which are exact for a plane. Derivatives need
//!   uniform control flow (GR3), so every `ldcf` of the program is computed
//!   once at the start of the module, before any of its control flow, and
//!   the instruction copies the result. This needs no
//!   `VK_KHR_fragment_shader_barycentric` (GH4), which lavapipe lacks.
//!   GZ30e: an `ldcf` whose coefficient register is named by a register
//!   reads the coefficients of the bound register whose number the
//!   register holds, chosen by `OpSelect` among every bound register the
//!   prologue computed; a number that names none reads 0. The primitive
//!   ID (coefficient source 3, [`SLOT_PRIMITIVE_ID`]) is flat:
//!   `PrimitiveId`'s bits, as Mesa reads an integer varying.
//! - `ld_tile` (GH3): the tile is the colour output of the render target;
//!   a program that reads a render target loads its output from the input
//!   attachment of that target (`VK_KHR_dynamic_rendering_local_read`) at
//!   the start, so a read after a store sees the store, as the tile does.
//! - `sample_mask` (GH5): the samples killed so far are a private mask,
//!   `TARGET & !LIVE` added by each instruction, and the module writes the
//!   complement to `SampleMask`. Running the depth and stencil tests is the
//!   host's, after the program; a program that writes guest memory by
//!   address runs them itself too, where the AGX does (GZ33c, GZ33j).
//! - `zs_emit` (GH5): `FragDepth`, and `FragStencilRefEXT` of
//!   `VK_EXT_shader_stencil_export`.
//! - `pixwait` and `pixrel` order the fragments of one pixel. The host's
//!   rasterization order with local read gives that order, so they are
//!   nothing.
//!
//! `st_var` is of the vertex stage ([`super::vertex`], GZ7b).

use std::collections::HashMap;

use super::{Class, Stage, TranslateError, Tx, class_type, live, outside, subgroup, vec4};
use crate::isa::{Instr, Kind, Op, Operand};
use crate::spirv::{Id, Type, num, op, u32_type};

/// `VARYING_SLOT_POS` of Mesa's `gl_varying_slot`.
pub const SLOT_POS: u32 = 0;

/// The `slot` of a binding of the point coordinate (GZ30b): coefficient
/// source 2 of the CF binding (`AGX_COEFFICIENT_SOURCE_POINT_COORD`),
/// which Mesa's linker gives `gl_PointCoord` and a texture coordinate that
/// `sprite_coord_enable` replaces. It is no varying of the vertex stage:
/// component 0 and 1 are `PointCoord`'s, 2 and 3 are 0 and 1.
pub const SLOT_POINT_COORD: u32 = u32::MAX;

/// The `slot` of a binding of the primitive ID (GZ30e): coefficient
/// source 3 of the CF binding (`AGX_COEFFICIENT_SOURCE_PRIMITIVE_ID`),
/// which Mesa's linker gives `VARYING_SLOT_PRIMITIVE_ID` when the vertex
/// stage writes none (`agx_link_varyings_vs_fs`). It is no varying of the
/// vertex stage: its one component is the host's `PrimitiveId`, flat.
pub const SLOT_PRIMITIVE_ID: u32 = u32::MAX - 1;

/// What a binding of [`SLOT_POINT_COORD`] reads in a draw (GZ30b, GZ30e).
/// The coordinate is defined in a draw of points only: GL leaves
/// `gl_PointCoord` undefined in any other, Mesa's GL driver gives a
/// texture coordinate the point coordinate only in a draw of points
/// (`sprite_coord_enable`, `agx_encode_state`), and Vulkan leaves
/// `PointCoord` undefined outside a point. So a draw that is not of
/// points reads fixed values, `(0, 0, 0, 1)`, and not the host's
/// `PointCoord`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum PointCoord {
    /// A draw that is not of points.
    #[default]
    NotPoints,
    /// A draw of points, the origin at the upper left as the host's
    /// `PointCoord` (object type `Point sprite UV=01`).
    UpperLeft,
    /// A draw of points, the origin at the lower left (object type `Point
    /// sprite UV=10`, which Mesa's GL driver writes for
    /// `PIPE_SPRITE_COORD_LOWER_LEFT`, `agx_point_object_type`).
    LowerLeft,
}

/// One coefficient register binding of a fragment program, as Mesa's
/// compiler reports it (`agx_cf_binding`): `count` components of `slot`
/// from component `offset`, in coefficient registers from `cf_base`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CfBinding {
    pub cf_base: u32,
    pub slot: u32,
    pub offset: u32,
    pub count: u32,
    pub smooth: bool,
    pub perspective: bool,
}

/// A scalar input of a translated fragment program: component `component`
/// of the varying `slot`, at `location`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub slot: u32,
    pub location: u32,
    pub component: u32,
    pub flat: bool,
    pub noperspective: bool,
}

/// G86 (card #2957), mark TR: the bit of the tile offset of an `ld_tile`
/// that says that its coordinate pair names a pixel of the tile. The public
/// sources give it as a bit of the offset; a boot of 13.5 showed it in a
/// render pass whose one target is at offset 0.
pub const TILE_PLACE: u32 = 64;

/// The state of slice 4 in one translation.
#[derive(Default)]
pub(super) struct FragState {
    /// The input variable of each bound (location, component).
    inputs: HashMap<(u32, u32), Id>,
    /// G1180: the flat input of each location of the planes.
    pub(super) planes: HashMap<u32, Id>,
    /// The coefficients of each `ldcf` register, computed at the start.
    coefficients: HashMap<u32, [Id; 3]>,
    /// The `PointCoord` input (GZ30b).
    point_coord: Option<Id>,
    /// The `PrimitiveId` input (GZ30e).
    primitive_id: Option<Id>,
    /// The private mask of killed samples.
    killed: Option<Id>,
    sample_mask: Option<Id>,
    frag_depth: Option<Id>,
    stencil: Option<Id>,
    /// The input attachment of each render target read by `ld_tile`.
    subpasses: HashMap<u32, Id>,
    /// G86: the copy of each render target read at an explicit place of
    /// the tile, and the class it is read in.
    copies: HashMap<u32, (Id, Class)>,
    pub(super) depth_replacing: bool,
    /// GZ33c: whether the invocation's sample passed the tests its
    /// `zs_emit` ran (a private bool, true until one fails), and the depth
    /// and stencil attachments read for them ([`super::ZsTests`]).
    passed: Option<Id>,
    depth_input: Option<Id>,
    stencil_input: Option<Id>,
    /// GZ33r: whether a plain `store` or `atomic` waits for the flag
    /// ([`plain_writes_tested`]): the program runs the tests at a
    /// `sample_mask` or before it, not at a `zs_emit`.
    plain_writes_tested: bool,
    /// GZ33z: the program has a `zs_emit`, which runs the tests where the
    /// AGX runs them, so a `sample_mask` runs none (rule 5 of Mesa's
    /// `agx_nir_lower_sample_mask.c`).
    tests_at_zs_emit: bool,
    /// GZ33z: the samples whose `zs_emit` depth is a NaN, which fail the
    /// depth test (`Tx::nan_bits`), a private mask; `None` in a program with
    /// no `zs_emit` of depth.
    nan_failed: Option<Id>,
    /// GZ33z: the `SampleMask` input (`gl_SampleMaskIn`).
    sample_mask_in: Option<Id>,
}

/// Where an iterator interpolates.
enum Where {
    Center,
    Centroid,
    Sample(Id),
}

/// Whether `ins` is an `ld_tile` with the bit of a place in the tile (G86).
pub(super) fn names_a_place(ins: &Instr) -> bool {
    ins.op == Op::LdTile && ins.immediate("offset").unwrap_or(0) as u32 & TILE_PLACE != 0
}

impl Tx<'_> {
    fn binding(&self, cf: u32) -> Option<(CfBinding, u32)> {
        self.bindings
            .varyings
            .iter()
            .find(|b| cf >= b.cf_base && cf < b.cf_base + b.count)
            .map(|b| (*b, cf - b.cf_base))
    }

    /// The location of a slot: its index among the slots of the bindings,
    /// in the order of the slots.
    fn location(&self, slot: u32) -> u32 {
        let mut slots: Vec<u32> = self
            .bindings
            .varyings
            .iter()
            .map(|b| b.slot)
            .filter(|s| ![SLOT_POS, SLOT_POINT_COORD, SLOT_PRIMITIVE_ID].contains(s))
            .collect();
        slots.sort_unstable();
        slots.dedup();
        slots.iter().position(|s| *s == slot).unwrap_or(0) as u32
    }

    /// The location and component of component `i` of binding `b`: by its
    /// UVS index when the renderer links the draw (GZ9b), else by Mesa's
    /// slot.
    pub(super) fn place(&self, b: CfBinding, i: u32) -> (u32, u32) {
        if self.bindings.uvs_varyings {
            // A word past the host's limit has no place of its own, and the
            // vertex program refuses it.
            let index = b.slot + b.offset + i;
            self.bindings
                .word_place(index)
                .unwrap_or_else(|| super::uvs_place(index))
        } else {
            (self.location(b.slot), b.offset + i)
        }
    }

    /// GZ28y: component `i` of binding `b` is past the vertex shader's UVS
    /// ([`super::Bindings::uvs_outputs`] of a linked draw): Mesa binds the
    /// registers of a varying array read at a computed index four to each
    /// element (`agx_link_varyings_vs_fs`), and a vertex shader that writes
    /// fewer components an element packs them closer, so the last
    /// element's registers reach past what it wrote. The hardware reads
    /// what no shader wrote there, which the program never chooses; the
    /// model reads 0, and the host's fragment shader has no input for it.
    fn unwritten(&self, b: CfBinding, i: u32) -> bool {
        self.bindings.uvs_varyings
            && self.bindings.uvs_outputs != 0
            // G464: the 16-bit varyings are after the words of the UVS.
            && b.slot + b.offset + i
                >= self.bindings.uvs_outputs + self.bindings.uvs_halves.map_or(0, |h| h.count())
    }

    fn input_var(&mut self, b: CfBinding, i: u32) -> Id {
        let (location, component) = self.place(b, i);
        if let Some(v) = self.fs.inputs.get(&(location, component)) {
            return *v;
        }
        let var = self.m.variable(num::SC_INPUT, &Type::Float);
        self.m.decorate(var, num::DEC_LOCATION, &[location]);
        if component != 0 {
            self.m.decorate(var, num::DEC_COMPONENT, &[component]);
        }
        let flat = !b.smooth;
        let noperspective = b.smooth && !b.perspective;
        if flat {
            self.m.decorate(var, num::DEC_FLAT, &[]);
        } else if noperspective {
            self.m.decorate(var, num::DEC_NO_PERSPECTIVE, &[]);
        }
        self.interface.push(var);
        self.iface.inputs.push(Input {
            slot: b.slot,
            location,
            component,
            flat,
            noperspective,
        });
        self.fs.inputs.insert((location, component), var);
        var
    }

    pub(super) fn frag_coord_component(&mut self, c: u32) -> Id {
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
        self.m
            .emit(op::COMPOSITE_EXTRACT, &Type::Float, &[coord, c])
    }

    /// Component `c` of the point coordinate (GZ30b): `PointCoord`'s x and
    /// y, its y from the lower left when the draw says so, and 0 and 1
    /// after them, as Mesa's lowering fills a texture coordinate. In a
    /// draw that is not of points, x and y are 0 (GZ30e, [`PointCoord`]).
    fn point_coord_component(&mut self, c: u32) -> Id {
        match c {
            0 | 1 if self.bindings.point_coord == PointCoord::NotPoints => {
                return self.m.constant_f32(0.0);
            }
            0 | 1 => {}
            2 => return self.m.constant_f32(0.0),
            _ => return self.m.constant_f32(1.0),
        }
        let v2 = Type::Vector(Box::new(Type::Float), 2);
        let var = match self.fs.point_coord {
            Some(v) => v,
            None => {
                let v = self.input(&v2, num::BUILTIN_POINT_COORD);
                self.fs.point_coord = Some(v);
                v
            }
        };
        let coord = self.m.emit(op::LOAD, &v2, &[var]);
        let v = self
            .m
            .emit(op::COMPOSITE_EXTRACT, &Type::Float, &[coord, c]);
        if c == 1 && self.bindings.point_coord == PointCoord::LowerLeft {
            let one = self.m.constant_f32(1.0);
            return self.m.emit(op::F_SUB, &Type::Float, &[one, v]);
        }
        v
    }

    /// The value of coefficient register `cf` at `at`.
    fn interpolate(&mut self, cf: u32, at: &Where, projected: bool) -> Result<Id, String> {
        let (b, i) = self
            .binding(cf)
            .ok_or_else(|| format!("no binding for cf{cf}"))?;
        if b.slot == SLOT_POS {
            let c = b.offset + i;
            if !(2..=3).contains(&c) || projected {
                return Err(format!("component {c} of the position"));
            }
            // G371 (card #3002): with one sample a pixel, the centroid and
            // the sample are at the centre.
            if !matches!(at, Where::Center) && self.bindings.samples > 1 {
                return Err("the position away from the centre".into());
            }
            return Ok(self.frag_coord_component(c));
        }
        if b.slot == SLOT_POINT_COORD {
            // The coordinate within the point: the same at the centroid
            // and at any sample of the pixel, and linear, so projected
            // or not alike.
            return Ok(self.point_coord_component(b.offset + i));
        }
        if b.slot == SLOT_PRIMITIVE_ID {
            return Err(format!(
                "cf{cf} is the primitive ID, which is flat: Mesa reads it with ldcf"
            ));
        }
        if !b.smooth {
            return Err(format!("cf{cf} is flat: Mesa reads it with ldcf"));
        }
        if projected != b.perspective {
            return Err(format!(
                "cf{cf} is {} and the iterator {}",
                if b.perspective {
                    "perspective"
                } else {
                    "linear"
                },
                if projected {
                    "projects"
                } else {
                    "does not project"
                }
            ));
        }
        if self.unwritten(b, i) {
            return Ok(self.m.constant_f32(0.0));
        }
        let var = self.input_var(b, i);
        Ok(match at {
            Where::Center => {
                let host = self.m.emit(op::LOAD, &Type::Float, &[var]);
                self.plane_value(b, i, host)
            }
            Where::Centroid => {
                self.m.capability(num::CAP_INTERPOLATION_FUNCTION);
                let glsl = self.m.glsl();
                self.m.emit(
                    op::EXT_INST,
                    &Type::Float,
                    &[glsl, num::GLSL_INTERPOLATE_AT_CENTROID, var],
                )
            }
            Where::Sample(s) => {
                self.m.capability(num::CAP_INTERPOLATION_FUNCTION);
                let glsl = self.m.glsl();
                self.m.emit(
                    op::EXT_INST,
                    &Type::Float,
                    &[glsl, num::GLSL_INTERPOLATE_AT_SAMPLE, var, *s],
                )
            }
        })
    }

    fn write_floats(&mut self, d: &Operand, values: &[Id]) -> Result<(), String> {
        for (k, f) in values.iter().enumerate() {
            let bits = if d.size == 16 {
                let glsl = self.m.glsl();
                let zero = self.m.constant_f32(0.0);
                let v2 = Type::Vector(Box::new(Type::Float), 2);
                let pair = self.m.emit(op::COMPOSITE_CONSTRUCT, &v2, &[*f, zero]);
                self.m.emit(
                    op::EXT_INST,
                    &u32_type(),
                    &[glsl, num::GLSL_PACK_HALF_2X16, pair],
                )
            } else {
                self.m.emit(op::BITCAST, &u32_type(), &[*f])
            };
            self.write(d, k as u16, bits).ok_or("dest")?;
        }
        Ok(())
    }

    pub(super) fn iter(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage != Stage::Fragment {
            return Err("an iterator outside a fragment program".into());
        }
        for flag in ["kill", "elide"] {
            if ins.modifier(flag) != Some(0) {
                return Err(format!("{flag}, which Mesa's compiler does not set"));
            }
        }
        let projected = ins.op == Op::Iterproj;
        let d = ins.dests[0];
        let cf = ins.srcs[0];
        // G517 (card #3046), mark TR: the program of a window on its way into
        // the Dock projects by a varying of its own, as a texture coordinate
        // with a divisor needs. Both hold the attribute over w, so the
        // quotient is that of the two values with perspective.
        let mut divisor = None;
        let sample = if projected {
            let j = ins.srcs[1].value as u32;
            match self.binding(j) {
                Some((b, i)) if b.slot == SLOT_POS && b.offset + i == 3 => {}
                Some((b, _))
                    if b.smooth
                        && ![SLOT_POS, SLOT_POINT_COORD, SLOT_PRIMITIVE_ID].contains(&b.slot) =>
                {
                    divisor = Some(j);
                }
                _ => {
                    return Err(format!(
                        "the projection by cf{j}, neither 1/w nor a smooth varying"
                    ));
                }
            }
            ins.srcs[2]
        } else {
            ins.srcs[1]
        };
        if !matches!(cf.kind, Kind::Cf | Kind::Reg) {
            return Err("a coefficient register named by neither a number nor a register".into());
        }
        let at = match ins.modifier("interpolation") {
            Some(0) => Where::Center,
            Some(2) => Where::Centroid,
            _ => {
                let s = match sample.kind {
                    Kind::Imm => self.m.constant_i32(sample.value as i32),
                    Kind::Reg => {
                        let v = self.read(&sample, 0, false).ok_or("sample")?;
                        let int = Type::Int {
                            width: 32,
                            signed: true,
                        };
                        self.m.emit(op::BITCAST, &int, &[v])
                    }
                    _ => return Err("a sample with no index".into()),
                };
                Where::Sample(s)
            }
        };
        let mut values = Vec::new();
        if cf.kind == Kind::Reg {
            // GZ30b (F3): a varying array read at an index the program
            // computes. Mesa's compiler adds the index, in components, to
            // the first coefficient register of the array
            // (`cf_for_intrinsic`), so the register names the first of
            // `count` consecutive ones. Each is the one of the bound
            // registers whose number it holds, chosen by `OpSelect` among
            // every register the iterator can read; a number that names
            // none reads 0.
            let index = self.read(&cf, 0, false).ok_or("the coefficient register")?;
            let mut bound = Vec::new();
            for b in self.bindings.varyings.clone() {
                for i in 0..b.count {
                    let n = b.cf_base + i;
                    if let Ok(v) = self.interpolate(n, &at, projected) {
                        bound.push((n, v));
                    }
                }
            }
            if bound.is_empty() {
                return Err("a coefficient register named by a register, and none bound".into());
            }
            for k in 0..u32::from(d.count) {
                let kc = self.m.constant_u32(k);
                let n = self.m.emit(op::I_ADD, &u32_type(), &[index, kc]);
                let mut value = self.m.constant_f32(0.0);
                for (cf, v) in &bound {
                    let c = self.m.constant_u32(*cf);
                    let hit = self.m.emit(op::I_EQUAL, &Type::Bool, &[n, c]);
                    value = self.m.emit(op::SELECT, &Type::Float, &[hit, *v, value]);
                }
                values.push(value);
            }
        } else {
            for k in 0..u32::from(d.count) {
                values.push(self.interpolate(cf.value as u32 + k, &at, projected)?);
            }
        }
        if let Some(j) = divisor {
            let q = self.interpolate(j, &at, projected)?;
            for v in &mut values {
                *v = self.m.emit(op::F_DIV, &Type::Float, &[*v, q]);
            }
        }
        // G2758 (card #3656): the bound of a gradient's table, which a
        // program of 27.3.1 reads at the position it iterates.
        if ins.modifier("sat") == Some(1) {
            values = values.into_iter().map(|v| self.clamped(v)).collect();
        }
        self.write_floats(&d, &values)
    }

    /// Compute the coefficients of every `ldcf` of `code` at the start of
    /// the module (GR3).
    pub(super) fn ldcf_prologue(&mut self, code: &[Instr]) -> Result<(), TranslateError> {
        for ins in code.iter().filter(|i| i.op == Op::Ldcf) {
            let cf = ins.srcs[0];
            if !matches!(cf.kind, Kind::Cf | Kind::Reg) {
                return Err(outside(
                    ins,
                    "main",
                    "a coefficient register named by neither a number nor a register",
                ));
            }
            if ins.srcs[1].kind != Kind::None {
                return Err(outside(ins, "main", "ldcf at a sample"));
            }
            if cf.kind == Kind::Reg {
                // GZ30e (L5 of GZ30b): the register names any bound
                // register, so the prologue computes every one it can.
                let mut any = false;
                for b in self.bindings.varyings.clone() {
                    for i in 0..b.count {
                        any |= self.coefficient_vars(b.cf_base + i).is_ok();
                    }
                }
                if !any {
                    return Err(outside(
                        ins,
                        "main",
                        "a coefficient register named by a register, and none bound",
                    ));
                }
                continue;
            }
            self.coefficient_vars(cf.value as u32)
                .map_err(|why| outside(ins, "main", why))?;
        }
        Ok(())
    }

    /// The private variables of the coefficients of `cf`, computed and
    /// stored at the first call.
    fn coefficient_vars(&mut self, cf: u32) -> Result<[Id; 3], String> {
        if let Some(vars) = self.fs.coefficients.get(&cf) {
            return Ok(*vars);
        }
        let set = self.coefficients(cf)?;
        let mut vars = [0; 3];
        for (k, value) in set.into_iter().enumerate() {
            let v = self.m.variable(num::SC_PRIVATE, &Type::Float);
            self.m.emit_void(op::STORE, &[v, value]);
            vars[k] = v;
        }
        self.fs.coefficients.insert(cf, vars);
        Ok(vars)
    }

    /// The `PrimitiveId` of the invocation (GZ30e), its bits as a float.
    fn primitive_id_bits(&mut self) -> Id {
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let var = match self.fs.primitive_id {
            Some(v) => v,
            None => {
                self.m.capability(num::CAP_GEOMETRY);
                let v = self.input(&int, num::BUILTIN_PRIMITIVE_ID);
                self.m.decorate(v, num::DEC_FLAT, &[]);
                self.fs.primitive_id = Some(v);
                self.iface.primitive_id = true;
                v
            }
        };
        let v = self.m.emit(op::LOAD, &int, &[var]);
        self.m.emit(op::BITCAST, &Type::Float, &[v])
    }

    fn coefficients(&mut self, cf: u32) -> Result<[Id; 3], String> {
        let (b, i) = self
            .binding(cf)
            .ok_or_else(|| format!("no binding for cf{cf}"))?;
        let linear = if b.slot == SLOT_POS {
            let c = b.offset + i;
            if c != 3 {
                return Err(format!("ldcf of component {c} of the position"));
            }
            self.frag_coord_component(3)
        } else if b.slot == SLOT_POINT_COORD {
            self.point_coord_component(b.offset + i)
        } else if b.slot == SLOT_PRIMITIVE_ID {
            if b.offset + i != 0 {
                return Err(format!("component {} of the primitive ID", b.offset + i));
            }
            // Flat whatever its shade model: one value a primitive.
            let v = self.primitive_id_bits();
            let zero = self.m.constant_f32(0.0);
            return Ok([zero, v, v]);
        } else {
            let v = if self.unwritten(b, i) {
                self.m.constant_f32(0.0)
            } else {
                let var = self.input_var(b, i);
                self.m.emit(op::LOAD, &Type::Float, &[var])
            };
            if !b.smooth {
                let zero = self.m.constant_f32(0.0);
                return Ok([zero, v, v]);
            }
            if b.perspective {
                let rhw = self.frag_coord_component(3);
                self.m.emit(op::F_MUL, &Type::Float, &[v, rhw])
            } else {
                v
            }
        };
        let a = self.m.emit(op::DPDX, &Type::Float, &[linear]);
        let bb = self.m.emit(op::DPDY, &Type::Float, &[linear]);
        // The pixel's centre within its tile of 32 by 32.
        let tile = self.m.constant_f32(32.0);
        let x = self.frag_coord_component(0);
        let y = self.frag_coord_component(1);
        let x = self.m.emit(op::F_MOD, &Type::Float, &[x, tile]);
        let y = self.m.emit(op::F_MOD, &Type::Float, &[y, tile]);
        let ax = self.m.emit(op::F_MUL, &Type::Float, &[a, x]);
        let by = self.m.emit(op::F_MUL, &Type::Float, &[bb, y]);
        let c = self.m.emit(op::F_SUB, &Type::Float, &[linear, ax]);
        let c = self.m.emit(op::F_SUB, &Type::Float, &[c, by]);
        Ok([a, bb, c])
    }

    pub(super) fn ldcf(&mut self, ins: &Instr) -> Result<(), String> {
        let cf = ins.srcs[0];
        if cf.kind == Kind::Reg {
            // GZ30e: the coefficients of the bound register whose number
            // the register holds, among those the prologue computed (in
            // the order of their numbers, so the module is the same each
            // time); a number that names none reads 0.
            let index = self.read(&cf, 0, false).ok_or("the coefficient register")?;
            let mut bound: Vec<(u32, [Id; 3])> =
                self.fs.coefficients.iter().map(|(n, v)| (*n, *v)).collect();
            bound.sort_unstable_by_key(|(n, _)| *n);
            if bound.is_empty() {
                return Err("an ldcf the prologue did not see".into());
            }
            let zero = self.m.constant_f32(0.0);
            let mut values = [zero; 3];
            for (n, vars) in bound {
                let c = self.m.constant_u32(n);
                let hit = self.m.emit(op::I_EQUAL, &Type::Bool, &[index, c]);
                for (k, var) in vars.into_iter().enumerate() {
                    let v = self.m.emit(op::LOAD, &Type::Float, &[var]);
                    values[k] = self.m.emit(op::SELECT, &Type::Float, &[hit, v, values[k]]);
                }
            }
            return self.write_floats(&ins.dests[0], &values);
        }
        let vars = *self
            .fs
            .coefficients
            .get(&(cf.value as u32))
            .ok_or("an ldcf the prologue did not see")?;
        let mut values = Vec::new();
        for v in vars {
            values.push(self.m.emit(op::LOAD, &Type::Float, &[v]));
        }
        self.write_floats(&ins.dests[0], &values)
    }

    /// Load the colour output of every render target that `code` reads
    /// with `ld_tile` from its input attachment, at the start.
    pub(super) fn tile_prologue(&mut self, code: &[Instr]) -> Result<(), TranslateError> {
        let compares = !self.bindings.tile_before.is_empty() && compares_tile(code);
        for ins in code.iter().filter(|i| i.op == Op::LdTile) {
            if self.placed(ins) {
                continue;
            }
            let offset = ins.immediate("offset").unwrap_or(0) as u32;
            let rt = self.render_target(offset).ok_or_else(|| {
                outside(
                    ins,
                    "main",
                    format!("no render target at tile offset {offset}"),
                )
            })?;
            if self.fs.subpasses.contains_key(&rt) {
                continue;
            }
            // The class of the tile is that of the render target's store,
            // as the renderer makes its attachment: a float target whose
            // tile is raw (`i16`, `i32`) is read in its stored class.
            let class = code
                .iter()
                .find(|s| s.op == Op::StTile && s.immediate("offset") == Some(u64::from(offset)))
                .map(|s| self.store_class(s.modifier("format").unwrap_or(0), rt))
                .unwrap_or_else(|| self.load_class(ins.modifier("format").unwrap_or(0), rt));
            let before = compares && self.bindings.tile_before.contains(&rt);
            self.load_tile(rt, class, before)
                .map_err(|w| outside(ins, "main", w))?;
        }
        Ok(())
    }

    /// Load the colour output of render target `rt`, of `class`, from the
    /// render target's input attachment, so that the output holds the
    /// whole tile and all of it goes back. With `before`, a helper invocation
    /// has what the target held before the draw ([`Self::unless_helper`]).
    fn load_tile(&mut self, rt: u32, class: Class, before: bool) -> Result<(), String> {
        let out = self.output(rt, class)?;
        let ms = self.bindings.samples > 1;
        self.m.capability(num::CAP_INPUT_ATTACHMENT);
        let ty = Type::Subpass {
            sampled_type: Box::new(class_type(class)),
            ms,
        };
        let var = self.m.variable(num::SC_UNIFORM_CONSTANT, &ty);
        let binding = super::INPUT_ATTACHMENT_BINDING + rt;
        self.m.decorate(var, num::DEC_DESCRIPTOR_SET, &[0]);
        self.m.decorate(var, num::DEC_BINDING, &[binding]);
        self.m.decorate(var, num::DEC_INPUT_ATTACHMENT_INDEX, &[rt]);
        self.iface.attachments.push(super::Image {
            slot: rt,
            binding,
            class,
            ms,
            dim: num::DIM_SUBPASS_DATA,
            arrayed: false,
            depth: false,
        });
        let image = self.m.emit(op::LOAD, &ty, &[var]);
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let zero = self.m.constant_i32(0);
        let v2 = Type::Vector(Box::new(int.clone()), 2);
        let origin = self.m.constant_composite(&v2, &[zero, zero]);
        let value = if ms {
            let s = self.sample_id_value();
            self.m.emit(
                op::IMAGE_READ,
                &vec4(class),
                &[image, origin, num::IMAGE_OPERANDS_SAMPLE, s],
            )
        } else {
            self.m.emit(op::IMAGE_READ, &vec4(class), &[image, origin])
        };
        let value = match before {
            true => self.unless_helper(rt, class, value)?,
            false => value,
        };
        self.m.emit_void(op::STORE, &[out, value]);
        // The output holds the whole tile now, so all of it goes back.
        self.writes_components(rt, 0xf);
        self.fs.subpasses.insert(rt, var);
        Ok(())
    }

    /// Whether the `st_tile`s of `code` at tile offset `offset` write only
    /// some of the components of render target `rt`'s format
    /// ([`super::Bindings::target_components`]); `false` where its format
    /// is not known.
    fn partial_store(&self, code: &[Instr], offset: u32, rt: u32) -> bool {
        let Some(&(_, components)) = self
            .bindings
            .target_components
            .iter()
            .find(|(r, _)| *r == rt)
        else {
            return false;
        };
        let full = (1u32 << components.min(4)) - 1;
        let written = code
            .iter()
            .filter(|i| i.op == Op::StTile && i.immediate("offset") == Some(u64::from(offset)))
            .fold(0, |m, i| m | i.modifier("mask").unwrap_or(0));
        written & full != full
    }

    pub(super) fn ld_tile(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage == Stage::Kernel {
            return self.ld_tile_block(ins);
        }
        if self.stage != Stage::Fragment {
            return Err("ld_tile outside a fragment program".into());
        }
        let (dest, coord) = (ins.dests[0], ins.srcs[0]);
        if self.placed(ins) {
            return self.ld_tile_placed(ins);
        }
        let set = |name| ins.modifier(name).unwrap_or(0) != 0;
        if set("x1") || set("y1") {
            return Err("bit 64 or 72 without an explicit place in the tile (G86)".into());
        }
        // G620 (card #3097), mark TR: with bit 34 clear ([`TILE_PLACE`] of the
        // offset), the load is at the invocation's own pixel and does not read
        // its coordinate, whatever register it names and whatever wrote that.
        // Measured on an M1 with shaders of our own whose register held the
        // place of another pixel (a constant, a uniform, the position with bits
        // flipped, a texel, a varying, half floats, in and after a loop): every
        // pixel got its own colour, also with bit 55 or the register's number
        // changed. With bit 34 alone set, the same shaders got the colour at the
        // place in the register. It replaces the rules by what wrote register 0
        // (G43, G166, G367, G379, G383, G440, G462, G512, G516, G520, G521).
        match coord.kind {
            Kind::Imm if coord.value == 0 => {}
            Kind::Reg if ins.immediate("offset").unwrap_or(0) as u32 & TILE_PLACE == 0 => {}
            Kind::Reg => {
                return Err(format!(
                    "at the pixel that register {} names, or at tile offset {TILE_PLACE}",
                    coord.value
                ));
            }
            _ => return Err("only the invocation's own pixel".into()),
        }
        let offset = ins.immediate("offset").unwrap_or(0) as u32;
        let rt = self
            .render_target(offset)
            .ok_or_else(|| format!("no render target at tile offset {offset}"))?;
        self.raw_halves(ins.modifier("format").unwrap_or(0), rt, dest.size)?;
        let class = match self.outputs.get(&rt) {
            Some((_, c)) => *c,
            None => self.load_class(ins.modifier("format").unwrap_or(0), rt),
        };
        let out = self.output(rt, class)?;
        let texel = self.m.emit(op::LOAD, &vec4(class), &[out]);
        self.loaded_texel(ins, texel, class)
    }

    /// G621 (cards #3120 and #3153, question 45): the masks of the samples
    /// that share a colour of the pixel, one byte for each colour.
    ///
    /// No public description of the instruction set names this instruction.
    /// The Metal Shading Language Specification (section 6.14) describes the
    /// value, and our own measurement on an M1 (card #3120) is the proof.
    ///
    /// The compiler writes it into a function of two or four samples that
    /// loads its pixel and runs one time a pixel: a loop that loads, computes
    /// and stores one time for each byte, and stops at a byte of 0. The module
    /// runs such a function one time a sample, so the value is the mask of
    /// the invocation's own sample, or 0 when the instruction's sample mask
    /// leaves that sample out. On the M1, the masks 1, 2, 4, 8 in the register
    /// gave the picture that the instruction gave.
    ///
    /// The known difference: a program that counts the colours of a pixel, or
    /// writes memory one time for each colour, can get another result here
    /// than on an M1, where samples of one colour share a mask.
    ///
    /// A tile function stays refused, as does each operand that the
    /// measurement did not have.
    pub(super) fn ld_color_masks(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage != Stage::Fragment {
            return Err("ld_color_masks outside a fragment function (G621)".into());
        }
        if ins.modifier("place").unwrap_or(0) != 0 {
            return Err(
                "ld_color_masks with bit 34, at the pixel that a register names, as in a tile function (G621)"
                    .into(),
            );
        }
        let (dest, coord) = (ins.dests[0], ins.srcs[0]);
        if dest.size != 32 {
            return Err("ld_color_masks into a 16-bit register, bit 8 clear (G621)".into());
        }
        if dest.count != 1 || ins.bytes[4] >> 4 != 1 {
            return Err("ld_color_masks with bits 36 to 39 other than 1 (G621)".into());
        }
        if ins.bytes[7] & 0x30 != 0 {
            return Err("ld_color_masks with bit 60 or 61 set (G621)".into());
        }
        if coord.kind != Kind::Reg {
            return Err("ld_color_masks with bit 55 clear (G621)".into());
        }
        if coord.value != 0 {
            return Err("ld_color_masks with one of bits 16 to 21, 58 and 59 set (G621)".into());
        }
        if !matches!(self.bindings.samples, 2 | 4) {
            return Err(format!(
                "ld_color_masks with {} samples a pixel (G621)",
                self.bindings.samples
            ));
        }
        let own = self.sample_bit();
        let named = self
            .m
            .constant_u32(ins.immediate("samples").unwrap_or(0) as u32);
        let masks = self.m.emit(op::BITWISE_AND, &u32_type(), &[own, named]);
        self.write(&dest, 0, masks).ok_or("dest")?;
        Ok(())
    }

    /// Whether `ins`, an `ld_tile`, names its place in the tile (G86,
    /// [`TILE_PLACE`]). A render pass with a target at that tile offset
    /// means the offset.
    fn placed(&self, ins: &Instr) -> bool {
        names_a_place(ins) && self.render_target(TILE_PLACE).is_none()
    }

    /// G86: component `c` of the pixel in its tile.
    pub(super) fn pixel_in_tile(&mut self, c: u32) -> Result<Id, String> {
        self.iface.reads_tile_place = true;
        let place = self.bindings.tile_place.ok_or(
            "thread_in_threadgroup in a fragment program, of a render pass whose tile size is not known (G86)",
        )?;
        let size = [place.tile.0, place.tile.1][c as usize];
        let pixel = self.pixel(c);
        let mask = self.m.constant_u32(size - 1);
        Ok(self.m.emit(op::BITWISE_AND, &u32_type(), &[pixel, mask]))
    }

    /// G100 (card #2957), mark TR: component `c` of the place of the
    /// invocation's tile, in tiles: `threadgroup_in_grid` of a program that
    /// is drawn as one rectangle a tile. It writes its image at 16 times
    /// this place plus the pixel in the tile.
    pub(super) fn tile_in_grid(&mut self, c: u32) -> Result<Id, String> {
        self.iface.reads_tile_place = true;
        let place = self.bindings.tile_place.ok_or(
            "threadgroup_in_grid in a fragment program, of a render pass whose tile size is not known (G100)",
        )?;
        let size = [place.tile.0, place.tile.1][c as usize];
        let pixel = self.pixel(c);
        let shift = self.m.constant_u32(size.trailing_zeros());
        Ok(self
            .m
            .emit(op::SHIFT_RIGHT_LOGICAL, &u32_type(), &[pixel, shift]))
    }

    /// G86: an `ld_tile` at an explicit place of the tile, mark TR. The
    /// coordinate pair and bits 64 (x) and 72 (y) added to it name a pixel
    /// of the invocation's own tile. The load reads the copy of the render
    /// target that the renderer makes before the draw, so a program that
    /// stores the target too is refused, as is every form no run showed.
    fn ld_tile_placed(&mut self, ins: &Instr) -> Result<(), String> {
        let (dest, coord, samples) = (ins.dests[0], ins.srcs[0], ins.srcs[1]);
        self.iface.reads_tile_place = true;
        let place = self
            .bindings
            .tile_place
            .ok_or("at a place of a tile whose size is not known (G86)")?;
        if self.bindings.samples > 1 {
            return Err("at a place of a multisampled tile (G86)".into());
        }
        if samples.kind != Kind::Imm || samples.value & 1 == 0 {
            return Err("at a place of the tile, without sample 0 (G86)".into());
        }
        if coord.kind != Kind::Reg || coord.size != 16 || coord.halves().count() != 2 {
            return Err("at a place of the tile that is no pair of 16-bit registers (G86)".into());
        }
        let offset = ins.immediate("offset").unwrap_or(0) as u32 & !TILE_PLACE;
        let format = ins.modifier("format").unwrap_or(0);
        let rt = self
            .render_target(offset)
            .ok_or_else(|| format!("no render target at tile offset {offset}"))?;
        if self.outputs.contains_key(&rt) {
            return Err(format!(
                "at a place of the tile of render target {rt}, which the program stores (G86)"
            ));
        }
        self.raw_halves(format, rt, dest.size)?;
        let class = self.load_class(format, rt);
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let last = self
            .iface
            .target_words
            .ok_or("at a place of a target whose size is not known (G2710)")?;
        let mut at = [0; 2];
        for (c, (tile, bit)) in [(place.tile.0, "x1"), (place.tile.1, "y1")]
            .into_iter()
            .enumerate()
        {
            let v = self.read(&coord, c as u16, false).ok_or("coordinate")?;
            let one = self.m.constant_u32(ins.modifier(bit).unwrap_or(0));
            let v = self.m.emit(op::I_ADD, &u32_type(), &[v, one]);
            let most = self.m.constant_u32(tile - 1);
            let v = self.at_most(v, most);
            let pixel = self.pixel(c as u32);
            let high = self.m.constant_u32(!(tile - 1));
            let origin = self.m.emit(op::BITWISE_AND, &u32_type(), &[pixel, high]);
            let v = self.m.emit(op::I_ADD, &u32_type(), &[origin, v]);
            let word = self.m.constant_u32(last + c as u32);
            let most = self.ubo_word(word);
            let v = self.at_most(v, most);
            at[c] = self.m.emit(op::BITCAST, &int, &[v]);
        }
        let v2 = Type::Vector(Box::new(int), 2);
        let xy = self.m.emit(op::COMPOSITE_CONSTRUCT, &v2, &at);
        let (var, ty) = self.tile_copy(rt, class)?;
        let image = self.m.emit(op::LOAD, &ty, &[var]);
        let level = self.m.constant_u32(0);
        let texel = self.m.emit(
            op::IMAGE_FETCH,
            &vec4(class),
            &[image, xy, num::IMAGE_OPERANDS_LOD, level],
        );
        self.loaded_texel(ins, texel, class)
    }

    /// G86: the copy of render target `rt` that the renderer makes before the
    /// draw, declared at its first use, and its type.
    fn tile_copy(&mut self, rt: u32, class: Class) -> Result<(Id, Type), String> {
        let ty = Type::Image {
            sampled_type: Box::new(class_type(class)),
            dim: num::DIM_2D,
            depth: false,
            arrayed: false,
            ms: false,
            storage: false,
        };
        let var = match self.fs.copies.get(&rt) {
            Some((_, c)) if *c != class => {
                return Err(format!("render target {rt} read as two classes"));
            }
            Some((var, _)) => *var,
            None => {
                let var = self.m.variable(num::SC_UNIFORM_CONSTANT, &ty);
                let binding = super::TILE_COPY_BINDING + rt;
                self.m.decorate(var, num::DEC_DESCRIPTOR_SET, &[0]);
                self.m.decorate(var, num::DEC_BINDING, &[binding]);
                self.iface.tile_copies.push(super::Image {
                    slot: rt,
                    binding,
                    class,
                    ms: false,
                    dim: num::DIM_2D,
                    arrayed: false,
                    depth: false,
                });
                self.fs.copies.insert(rt, (var, class));
                var
            }
        };
        Ok((var, ty))
    }

    /// G2755 (card #3656), mark TR: `own`, the texel of render target `rt` that
    /// the attachment gave, and in a helper invocation the one that the target
    /// held before the draw.
    ///
    /// A helper invocation lies outside its primitive. Where two triangles of a
    /// draw make a rectangle, the one of the second lies in the first, which
    /// has stored its pixel already. A `dfdx` of the tile then takes the
    /// difference of a new value and an old one: a line along the seam, which
    /// the icons of macOS 27.3.1 had.
    fn unless_helper(&mut self, rt: u32, class: Class, own: Id) -> Result<Id, String> {
        let (var, ty) = self.tile_copy(rt, class)?;
        self.m.capability(num::CAP_IMAGE_QUERY);
        let image = self.m.emit(op::LOAD, &ty, &[var]);
        let level = self.m.constant_u32(0);
        let pair = Type::Vector(Box::new(u32_type()), 2);
        let size = self
            .m
            .emit(op::IMAGE_QUERY_SIZE_LOD, &pair, &[image, level]);
        let mut at = [0; 2];
        for c in 0..2 {
            // A quad can lie across the last column or row.
            let one = self.m.constant_u32(1);
            let n = self.m.emit(op::COMPOSITE_EXTRACT, &u32_type(), &[size, c]);
            let last = self.m.emit(op::I_SUB, &u32_type(), &[n, one]);
            let pixel = self.pixel(c);
            let inside = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[pixel, last]);
            at[c as usize] = self.m.emit(op::SELECT, &u32_type(), &[inside, pixel, last]);
        }
        let xy = self.m.emit(op::COMPOSITE_CONSTRUCT, &pair, &at);
        let before = self.m.emit(
            op::IMAGE_FETCH,
            &vec4(class),
            &[image, xy, num::IMAGE_OPERANDS_LOD, level],
        );
        let helper = self.helper();
        let four = Type::Vector(Box::new(Type::Bool), 4);
        let helper = self.m.emit(op::COMPOSITE_CONSTRUCT, &four, &[helper; 4]);
        Ok(self
            .m
            .emit(op::SELECT, &vec4(class), &[helper, before, own]))
    }

    /// The smaller of `v` and the constant `most`, unsigned.
    fn at_most(&mut self, v: Id, most: Id) -> Id {
        let under = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[v, most]);
        self.m.emit(op::SELECT, &u32_type(), &[under, v, most])
    }

    /// The components of `texel` that the mask of `ins`, an `ld_tile`,
    /// names, into its registers.
    pub(super) fn loaded_texel(
        &mut self,
        ins: &Instr,
        texel: Id,
        class: Class,
    ) -> Result<(), String> {
        let dest = ins.dests[0];
        let mask = ins.modifier("mask").unwrap_or(0);
        let mut element = 0;
        for ch in 0..4u32 {
            if mask & (1 << ch) == 0 {
                continue;
            }
            let comp = self
                .m
                .emit(op::COMPOSITE_EXTRACT, &class_type(class), &[texel, ch]);
            let bits = match (class, dest.size) {
                (Class::Float, 16) => {
                    let glsl = self.m.glsl();
                    let zero = self.m.constant_f32(0.0);
                    let v2f = Type::Vector(Box::new(Type::Float), 2);
                    let pair = self.m.emit(op::COMPOSITE_CONSTRUCT, &v2f, &[comp, zero]);
                    self.m.emit(
                        op::EXT_INST,
                        &u32_type(),
                        &[glsl, num::GLSL_PACK_HALF_2X16, pair],
                    )
                }
                (Class::Uint, _) => comp,
                _ => self.m.emit(op::BITCAST, &u32_type(), &[comp]),
            };
            self.write(&dest, element, bits).ok_or("dest")?;
            element += 1;
        }
        Ok(())
    }

    /// A sample mask operand as a 32-bit value.
    pub(super) fn samples(&mut self, o: &Operand) -> Result<Id, String> {
        match o.kind {
            Kind::Imm => Ok(self.m.constant_u32(o.value as u32)),
            Kind::Reg => self.read(o, 0, false).ok_or_else(|| "a mask".into()),
            _ => Err("a mask".into()),
        }
    }

    /// The outputs of `sample_mask` and `zs_emit`, made and given their
    /// starting values at the start of the module, ahead of any control
    /// flow: SPIR-V leaves a variable without a store undefined, and Vulkan
    /// a declared built-in output that a path never writes.
    ///
    /// - A colour output that `st_tile` writes starts at 0 in every channel.
    /// - The killed mask starts at 0, and `SampleMask` at every sample, so a
    ///   path that kills nothing covers the pixel.
    /// - `FragDepth` starts at `FragCoord.z`, the depth the rasteriser
    ///   computed, which a `zs_emit` of some samples keeps for the others.
    /// - `FragStencilRefEXT` starts at 0: the stencil reference of the draw
    ///   is not the shader's to see, and a `zs_emit` of some samples writes
    ///   0 for the others.
    pub(super) fn output_prologue(&mut self, code: &[Instr]) -> Result<(), TranslateError> {
        // A colour output starts at 0, because `st_tile` loads it to keep
        // the channels outside its mask. One `ld_tile` reads has its tile
        // already (`tile_prologue`).
        for ins in code.iter().filter(|i| i.op == Op::StTile) {
            let offset = ins.immediate("offset").unwrap_or(0) as u32;
            let Some(rt) = self.render_target(offset) else {
                continue; // st_tile refuses it by name
            };
            if self.outputs.contains_key(&rt) {
                continue;
            }
            let class = self.store_class(ins.modifier("format").unwrap_or(0), rt);
            // GZ31m (L5 of GZ31l): an integer target whose stores write
            // only some of its format's components starts at the target's
            // value, as a tile the program reads does, so that the output
            // holds every component and the host attachment takes all of
            // them. lavapipe wrote every component of an integer attachment
            // whose write mask was partial.
            //
            // GZ34c: so does a target whose stores can leave out one of
            // the draw's samples (`some_samples_store`): the sample a
            // store leaves out keeps the tile's value on the AGX, where
            // the host would take the output's 0. Mesa's epilog masks the
            // stores so after a discard in a program of
            // `early_fragment_tests` (`masked_samples` of
            // `agx_nir_prolog_epilog.c`), whose tests already ran.
            if (class != Class::Float && self.partial_store(code, offset, rt))
                || some_samples_store(code, offset, self.bindings.samples)
            {
                self.load_tile(rt, class, false)
                    .map_err(|w| outside(ins, "main", w))?;
                continue;
            }
            let out = self
                .output(rt, class)
                .map_err(|w| outside(ins, "main", w))?;
            let zero = match class {
                Class::Float => self.m.constant_f32(0.0),
                Class::Uint => self.m.constant_u32(0),
                Class::Sint => self.m.constant_i32(0),
            };
            let zeros = self.m.constant_composite(&vec4(class), &[zero; 4]);
            self.m.emit_void(op::STORE, &[out, zeros]);
        }
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        // GZ33z: a `zs_emit` of depth can fail its samples by a NaN depth
        // (`nan_bits`), which the program says through `SampleMask`.
        let depth_emit = code
            .iter()
            .filter(|i| i.op == Op::ZsEmit)
            .any(|i| zs_parts(&i.srcs[1]).is_some_and(|(d, _)| d.is_some()));
        if depth_emit && self.fs.nan_failed.is_none() {
            let failed = self.m.variable(num::SC_PRIVATE, &u32_type());
            let zero = self.m.constant_u32(0);
            self.m.emit_void(op::STORE, &[failed, zero]);
            self.fs.nan_failed = Some(failed);
        }
        if code.iter().any(|i| i.op == Op::SampleMask) && self.fs.killed.is_none() {
            let killed = self.m.variable(num::SC_PRIVATE, &u32_type());
            let zero = self.m.constant_u32(0);
            self.m.emit_void(op::STORE, &[killed, zero]);
            self.fs.killed = Some(killed);
        }
        if (self.fs.killed.is_some() || self.fs.nan_failed.is_some())
            && self.fs.sample_mask.is_none()
        {
            let zero = self.m.constant_u32(0);
            let arr = Type::Array(Box::new(int.clone()), 1);
            let out = self.m.variable(num::SC_OUTPUT, &arr);
            self.m
                .decorate(out, num::DEC_BUILTIN, &[num::BUILTIN_SAMPLE_MASK]);
            self.interface.push(out);
            self.iface.writes_sample_mask = true;
            let all = self.m.constant_u32(u32::MAX);
            let all = self.m.emit(op::BITCAST, &int, &[all]);
            let ptr = self.m.emit(
                op::ACCESS_CHAIN,
                &Type::Pointer(num::SC_OUTPUT, Box::new(int.clone())),
                &[out, zero],
            );
            self.m.emit_void(op::STORE, &[ptr, all]);
            self.fs.sample_mask = Some(out);
        }
        for ins in code.iter().filter(|i| i.op == Op::ZsEmit) {
            let (depth, stencil) = zs_parts(&ins.srcs[1])
                .ok_or_else(|| outside(ins, "main", "neither depth nor stencil"))?;
            if depth.is_some() && self.fs.frag_depth.is_none() {
                let v = self.m.variable(num::SC_OUTPUT, &Type::Float);
                self.m
                    .decorate(v, num::DEC_BUILTIN, &[num::BUILTIN_FRAG_DEPTH]);
                self.interface.push(v);
                self.iface.writes_depth = true;
                self.fs.depth_replacing = true;
                let z = self.frag_coord_component(2);
                self.m.emit_void(op::STORE, &[v, z]);
                self.fs.frag_depth = Some(v);
            }
            if stencil.is_some() && self.fs.stencil.is_none() {
                self.m.capability(num::CAP_STENCIL_EXPORT);
                self.m.extension("SPV_EXT_shader_stencil_export");
                let v = self.m.variable(num::SC_OUTPUT, &int);
                self.m
                    .decorate(v, num::DEC_BUILTIN, &[num::BUILTIN_FRAG_STENCIL_REF]);
                self.interface.push(v);
                self.iface.writes_stencil = true;
                let zero = self.m.constant_u32(0);
                let zero = self.m.emit(op::BITCAST, &int, &[zero]);
                self.m.emit_void(op::STORE, &[v, zero]);
                self.fs.stencil = Some(v);
            }
        }
        self.tests_prologue(code);
        Ok(())
    }

    /// GZ33c (R6 of GZ32r): a program that runs the draw's tests
    /// ([`super::Bindings::zs_tests`]) and writes guest memory (an `imgw`,
    /// Mesa's epilog storing a spilled render target) tests itself: the
    /// flag that its sample passed starts true, and the depth and stencil
    /// attachments the tests read are input attachments with no
    /// `InputAttachmentIndex`, which local read maps to the rendering's
    /// depth and stencil attachments, by their component type.
    ///
    /// Where the AGX runs the tests (the comment of Mesa's
    /// `agx_nir_lower_sample_mask.c`): at the `zs_emit`; else at a
    /// `sample_mask`, for the samples it names that it keeps live (GZ33j,
    /// C8 of GZ33c); and in a program with neither, before the program, so
    /// that a sample that fails them runs nothing (GZ33j), which the
    /// translation does here, ahead of any store.
    ///
    /// GZ33r (C8 of GZ33c, N2 of GZ33o): a plain `store` and an `atomic`
    /// to guest memory are gated too where the AGX gates them
    /// ([`plain_writes_tested`]).
    fn tests_prologue(&mut self, code: &[Instr]) {
        let plain = plain_writes_tested(code);
        if !plain && !code.iter().any(|i| i.op == Op::Imgw) {
            return;
        }
        self.iface.reads_zs_tests = true;
        let Some(tests) = self.bindings.zs_tests else {
            return;
        };
        self.fs.tests_at_zs_emit = code.iter().any(|i| i.op == Op::ZsEmit);
        self.fs.plain_writes_tested = plain;
        let passed = self.m.variable(num::SC_PRIVATE, &Type::Bool);
        let yes = self.m.constant_bool(true);
        self.m.emit_void(op::STORE, &[passed, yes]);
        self.fs.passed = Some(passed);
        let ms = self.bindings.samples > 1;
        if tests.depth.is_some() {
            self.fs.depth_input = Some(self.zs_input(Class::Float, super::DEPTH_INPUT_BINDING, ms));
            self.iface.depth_input = true;
        }
        if tests.stencil.is_some() {
            self.fs.stencil_input =
                Some(self.zs_input(Class::Uint, super::STENCIL_INPUT_BINDING, ms));
            self.iface.stencil_input = true;
        }
        if !code
            .iter()
            .any(|i| matches!(i.op, Op::ZsEmit | Op::SampleMask))
        {
            self.run_tests(None);
        }
    }

    /// An input attachment of the depth or stencil attachment (GZ33c).
    fn zs_input(&mut self, class: Class, binding: u32, ms: bool) -> Id {
        self.m.capability(num::CAP_INPUT_ATTACHMENT);
        let ty = Type::Subpass {
            sampled_type: Box::new(class_type(class)),
            ms,
        };
        let var = self.m.variable(num::SC_UNIFORM_CONSTANT, &ty);
        self.m.decorate(var, num::DEC_DESCRIPTOR_SET, &[0]);
        self.m.decorate(var, num::DEC_BINDING, &[binding]);
        self.interface.push(var);
        var
    }

    /// The first component of the invocation's sample of the depth or
    /// stencil input attachment `var` (GZ33c).
    fn read_zs_input(&mut self, var: Id, class: Class) -> Id {
        let ty = Type::Subpass {
            sampled_type: Box::new(class_type(class)),
            ms: self.bindings.samples > 1,
        };
        let image = self.m.emit(op::LOAD, &ty, &[var]);
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let zero = self.m.constant_i32(0);
        let v2 = Type::Vector(Box::new(int), 2);
        let origin = self.m.constant_composite(&v2, &[zero, zero]);
        let texel = if self.bindings.samples > 1 {
            let s = self.sample_id_value();
            self.m.emit(
                op::IMAGE_READ,
                &vec4(class),
                &[image, origin, num::IMAGE_OPERANDS_SAMPLE, s],
            )
        } else {
            self.m.emit(op::IMAGE_READ, &vec4(class), &[image, origin])
        };
        self.m
            .emit(op::COMPOSITE_EXTRACT, &class_type(class), &[texel, 0])
    }

    /// `a compare b` of the Vulkan compare function `compare` (GZ33c), on
    /// floats or on unsigned integers.
    fn compare(&mut self, compare: u8, a: Id, b: Id, float: bool) -> Id {
        let opcode = match (compare, float) {
            (0, _) => return self.m.constant_bool(false),
            (1, true) => op::F_ORD_LESS_THAN,
            (2, true) => op::F_ORD_EQUAL,
            (3, true) => op::F_ORD_LESS_THAN_EQUAL,
            (4, true) => op::F_ORD_GREATER_THAN,
            (5, true) => op::F_ORD_NOT_EQUAL,
            (6, true) => op::F_ORD_GREATER_THAN_EQUAL,
            (1, false) => op::U_LESS_THAN,
            (2, false) => op::I_EQUAL,
            (3, false) => op::U_LESS_THAN_EQUAL,
            (4, false) => op::U_GREATER_THAN,
            (5, false) => op::I_NOT_EQUAL,
            (6, false) => op::U_GREATER_THAN_EQUAL,
            _ => return self.m.constant_bool(true),
        };
        self.m.emit(opcode, &Type::Bool, &[a, b])
    }

    /// GZ33c: run the draw's tests for the invocation's sample when
    /// `hit` (a `zs_emit` of it, `None` for one of every sample), after the
    /// `zs_emit` wrote its depth and stencil: the depth the host tests
    /// (the written one, else `FragCoord.z`), clamped to 0 to 1 and, for a
    /// 16-bit unorm attachment, rounded to it; the stencil reference the
    /// program exported, else the face's. The flag keeps the result.
    fn run_tests(&mut self, hit: Option<Id>) {
        let (Some(passed), Some(tests)) = (self.fs.passed, self.bindings.zs_tests) else {
            return;
        };
        let mut pass = self.m.constant_bool(true);
        // GZ33z: a NaN depth the program wrote fails the depth test,
        // whatever its compare function (`Self::nan_bits`).
        if let Some(v) = self.fs.frag_depth
            && self.fs.nan_failed.is_some()
        {
            let z = self.m.emit(op::LOAD, &Type::Float, &[v]);
            let bits = self.m.emit(op::BITCAST, &u32_type(), &[z]);
            let nan = self.nan_bits(bits);
            let ok = self.m.emit(op::LOGICAL_NOT, &Type::Bool, &[nan]);
            pass = self.m.emit(op::LOGICAL_AND, &Type::Bool, &[pass, ok]);
        }
        if let (Some(compare), Some(input)) = (tests.depth, self.fs.depth_input) {
            let mut z = match self.fs.frag_depth {
                Some(v) => self.m.emit(op::LOAD, &Type::Float, &[v]),
                None => self.frag_coord_component(2),
            };
            let zero = self.m.constant_f32(0.0);
            let one = self.m.constant_f32(1.0);
            z = self.ext(num::GLSL_FCLAMP, &[z, zero, one]);
            if tests.depth_unorm16 {
                let scale = self.m.constant_f32(65535.0);
                let half = self.m.constant_f32(0.5);
                let up = self.m.emit(op::F_MUL, &Type::Float, &[z, scale]);
                let up = self.m.emit(op::F_ADD, &Type::Float, &[up, half]);
                let up = self.ext(num::GLSL_FLOOR, &[up]);
                z = self.m.emit(op::F_DIV, &Type::Float, &[up, scale]);
            }
            let old = self.read_zs_input(input, Class::Float);
            let ok = self.compare(compare, z, old, true);
            pass = self.m.emit(op::LOGICAL_AND, &Type::Bool, &[pass, ok]);
        }
        if let (Some([front, back]), Some(input)) = (tests.stencil, self.fs.stencil_input) {
            let u = u32_type();
            let back_face = self.back_facing();
            let zero = self.m.constant_u32(0);
            let is_back = self
                .m
                .emit(op::I_NOT_EQUAL, &Type::Bool, &[back_face, zero]);
            let pick = |tx: &mut Self, f: u8, b: u8| {
                let f = tx.m.constant_u32(u32::from(f));
                let b = tx.m.constant_u32(u32::from(b));
                tx.m.emit(op::SELECT, &u, &[is_back, b, f])
            };
            let mask = pick(self, front.read_mask, back.read_mask);
            let reference = match self.fs.stencil {
                Some(v) => {
                    let int = Type::Int {
                        width: 32,
                        signed: true,
                    };
                    let r = self.m.emit(op::LOAD, &int, &[v]);
                    self.m.emit(op::BITCAST, &u, &[r])
                }
                None => pick(self, front.reference, back.reference),
            };
            let reference = self.m.emit(op::BITWISE_AND, &u, &[reference, mask]);
            let old = self.read_zs_input(input, Class::Uint);
            let old = self.m.emit(op::BITWISE_AND, &u, &[old, mask]);
            let ok = if front.compare == back.compare {
                self.compare(front.compare, reference, old, false)
            } else {
                let f = self.compare(front.compare, reference, old, false);
                let b = self.compare(back.compare, reference, old, false);
                self.m.emit(op::SELECT, &Type::Bool, &[is_back, b, f])
            };
            pass = self.m.emit(op::LOGICAL_AND, &Type::Bool, &[pass, ok]);
        }
        let was = self.m.emit(op::LOAD, &Type::Bool, &[passed]);
        let now = self.m.emit(op::LOGICAL_AND, &Type::Bool, &[was, pass]);
        let now = match hit {
            Some(h) => self.m.emit(op::SELECT, &Type::Bool, &[h, now, was]),
            None => now,
        };
        self.m.emit_void(op::STORE, &[passed, now]);
    }

    /// GZ33c: the flag that the invocation's sample passed the tests of
    /// its `zs_emit`, for a store to guest memory; `None` where the
    /// program does not test itself.
    pub(super) fn tests_passed(&mut self) -> Option<Id> {
        let passed = self.fs.passed?;
        Some(self.m.emit(op::LOAD, &Type::Bool, &[passed]))
    }

    /// GZ33r: [`Self::tests_passed`] for a plain `store` or `atomic`, where
    /// the program gates them ([`plain_writes_tested`]); `None` elsewhere.
    ///
    /// GZ33z (N2 of #2253): and on the invocation's live samples in a
    /// program with a `sample_mask` ([`Self::has_live_sample`]). The AGX
    /// predicates a plain store of a thread with no live sample, and Mesa
    /// guards an atomic in software with the same condition
    /// (`agx_nir_lower_frag_sidefx.c`, `nir_lower_helper_writes`).
    pub(super) fn plain_write_passed(&mut self) -> Option<Id> {
        let live = self.has_live_sample();
        let passed = if self.fs.plain_writes_tested {
            self.tests_passed()
        } else {
            None
        };
        match (live, passed) {
            (Some(l), Some(p)) => Some(self.m.emit(op::LOGICAL_AND, &Type::Bool, &[l, p])),
            (l, p) => l.or(p),
        }
    }

    /// `internal_coverage_mask` of a fragment program (GZ26b4, and S4 of
    /// GZ31h): the samples of the invocation that are still covered. An
    /// invocation runs for one sample here, so its coverage is that
    /// sample's bit, less the samples `sample_mask` killed so far. Mesa
    /// writes a multisampled spilled render target by address only where
    /// this mask has the sample (`store_memory` of
    /// `agx_nir_lower_tilebuffer.c`), so a `gl_SampleMask` that drops the
    /// sample reaches the spilled target as it reaches the tile.
    pub(super) fn coverage(&mut self) -> Id {
        let mut bit = self.sample_bit();
        // GZ33c: less a sample that failed the tests of its `zs_emit`.
        if let Some(passed) = self.tests_passed() {
            let zero = self.m.constant_u32(0);
            bit = self.m.emit(op::SELECT, &u32_type(), &[passed, bit, zero]);
        }
        let Some(dead) = self.dead_samples() else {
            return bit;
        };
        let live = self.m.emit(op::NOT, &u32_type(), &[dead]);
        self.m.emit(op::BITWISE_AND, &u32_type(), &[bit, live])
    }

    /// GZ33z: the samples of the pixel that `sample_mask` killed so far,
    /// and those whose `zs_emit` depth is a NaN; `None` where the program
    /// has neither.
    fn dead_samples(&mut self) -> Option<Id> {
        let u = u32_type();
        let killed = self.fs.killed.map(|k| self.m.emit(op::LOAD, &u, &[k]));
        let failed = self.fs.nan_failed.map(|f| self.m.emit(op::LOAD, &u, &[f]));
        match (killed, failed) {
            (Some(k), Some(f)) => Some(self.m.emit(op::BITWISE_OR, &u, &[k, f])),
            (k, f) => k.or(f),
        }
    }

    /// GZ33z: write `SampleMask`, every sample less the dead ones
    /// ([`Self::dead_samples`]).
    fn write_sample_mask(&mut self) -> Result<(), String> {
        let out = self
            .fs
            .sample_mask
            .ok_or("a sample_mask or zs_emit the prologue did not see")?;
        let Some(dead) = self.dead_samples() else {
            return Ok(());
        };
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let keep = self.m.emit(op::NOT, &u32_type(), &[dead]);
        let keep = self.m.emit(op::BITCAST, &int, &[keep]);
        let zero = self.m.constant_u32(0);
        let ptr = self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(num::SC_OUTPUT, Box::new(int)),
            &[out, zero],
        );
        self.m.emit_void(op::STORE, &[ptr, keep]);
        Ok(())
    }

    /// GZ33z: whether the 32 bits `bits` are a NaN float, by integer
    /// operations: a module with `OpIsNan` needs the host's
    /// `SignedZeroInfNanPreserve` (GZ32d).
    fn nan_bits(&mut self, bits: Id) -> Id {
        let u = u32_type();
        let abs = self.m.constant_u32(0x7fff_ffff);
        let inf = self.m.constant_u32(0x7f80_0000);
        let magnitude = self.m.emit(op::BITWISE_AND, &u, &[bits, abs]);
        self.m
            .emit(op::U_GREATER_THAN, &Type::Bool, &[magnitude, inf])
    }

    /// GZ33z (N2 of #2253): whether the invocation still has a live
    /// sample: one of `SampleMask`'s input (`gl_SampleMaskIn`, the
    /// invocation's samples) that no `sample_mask` killed so far. A NaN
    /// depth of a `zs_emit` does not count: its tests are late, and a
    /// write still happens for the sample (`agx_nir_lower_frag_sidefx.c`).
    /// `None` in a program with no `sample_mask`.
    pub(super) fn has_live_sample(&mut self) -> Option<Id> {
        let killed = self.fs.killed?;
        let int = Type::Int {
            width: 32,
            signed: true,
        };
        let var = match self.fs.sample_mask_in {
            Some(v) => v,
            None => {
                let arr = Type::Array(Box::new(int.clone()), 1);
                let v = self.input(&arr, num::BUILTIN_SAMPLE_MASK);
                self.fs.sample_mask_in = Some(v);
                v
            }
        };
        let u = u32_type();
        let zero = self.m.constant_u32(0);
        let ptr = self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(num::SC_INPUT, Box::new(int.clone())),
            &[var, zero],
        );
        let covered = self.m.emit(op::LOAD, &int, &[ptr]);
        let covered = self.m.emit(op::BITCAST, &u, &[covered]);
        let killed = self.m.emit(op::LOAD, &u, &[killed]);
        let live = self.m.emit(op::NOT, &u, &[killed]);
        let live = self.m.emit(op::BITWISE_AND, &u, &[covered, live]);
        Some(self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[live, zero]))
    }

    pub(super) fn sample_mask(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage != Stage::Fragment {
            return Err("sample_mask outside a fragment program".into());
        }
        let target = self.samples(&ins.srcs[0])?;
        let live = self.samples(&ins.srcs[1])?;
        let killed = self
            .fs
            .killed
            .ok_or("a sample_mask the prologue did not see")?;
        let not_live = self.m.emit(op::NOT, &u32_type(), &[live]);
        let kill = self
            .m
            .emit(op::BITWISE_AND, &u32_type(), &[target, not_live]);
        let old = self.m.emit(op::LOAD, &u32_type(), &[killed]);
        let now = self.m.emit(op::BITWISE_OR, &u32_type(), &[old, kill]);
        self.m.emit_void(op::STORE, &[killed, now]);
        self.write_sample_mask()?;
        let zero = self.m.constant_u32(0);
        // GZ33j (C8 of GZ33c): a sample it names and keeps live runs the
        // draw's tests here, as Mesa's `sample_mask` does. GZ33z: not in a
        // program with a `zs_emit`, which runs them there and only there
        // (rule 5 of `agx_nir_lower_sample_mask.c`).
        if self.fs.passed.is_some() && !self.fs.tests_at_zs_emit {
            let bit = self.sample_bit();
            let named = self.m.emit(op::BITWISE_AND, &u32_type(), &[target, live]);
            let named = self.m.emit(op::BITWISE_AND, &u32_type(), &[bit, named]);
            let hit = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[named, zero]);
            self.run_tests(Some(hit));
        }
        Ok(())
    }

    pub(super) fn zs_emit(&mut self, ins: &Instr) -> Result<(), String> {
        if self.stage != Stage::Fragment {
            return Err("zs_emit outside a fragment program".into());
        }
        let (mask, zs) = (ins.srcs[0], ins.srcs[1]);
        let (depth, stencil) = zs_parts(&zs).ok_or("neither depth nor stencil")?;
        // A mask of some samples writes only for the invocation's sample.
        let hit = match mask.kind {
            Kind::Imm if mask.value & 0xff == 0xff => None,
            _ => {
                let m = self.samples(&mask)?;
                let bit = self.sample_bit();
                let zero = self.m.constant_u32(0);
                let and = self.m.emit(op::BITWISE_AND, &u32_type(), &[bit, m]);
                Some(self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[and, zero]))
            }
        };
        if let Some(h) = depth {
            let var = self
                .fs
                .frag_depth
                .ok_or("a zs_emit the prologue did not see")?;
            let reg = Operand {
                kind: Kind::Reg,
                value: i64::from(h),
                size: 32,
                ..ins.srcs[1]
            };
            let bits = self.read(&reg, 0, false).ok_or("depth")?;
            let mut f = self.m.emit(op::BITCAST, &Type::Float, &[bits]);
            if let Some(hit) = hit {
                let old = self.m.emit(op::LOAD, &Type::Float, &[var]);
                f = self.m.emit(op::SELECT, &Type::Float, &[hit, f, old]);
            }
            self.m.emit_void(op::STORE, &[var, f]);
            // GZ33z: a NaN depth fails the depth test of the samples it is
            // written for, whatever the compare function: Mesa makes a
            // draw whose depth test is `NEVER` and whose shader writes
            // memory test `ALWAYS` and write the depth NaN
            // (`insert_z_write`, `force_never_in_shader` of
            // `hk_cmd_draw.c`), "to work around the hardware discarding
            // depth=NEVER". The host tests no NaN so, so the program drops
            // those samples from `SampleMask`.
            let failed = self
                .fs
                .nan_failed
                .ok_or("a zs_emit the prologue did not see")?;
            let u = u32_type();
            let named = match mask.kind {
                Kind::Imm if mask.value & 0xff == 0xff => self.m.constant_u32(u32::MAX),
                _ => self.samples(&mask)?,
            };
            let nan = self.nan_bits(bits);
            let zero = self.m.constant_u32(0);
            let drop = self.m.emit(op::SELECT, &u, &[nan, named, zero]);
            let old = self.m.emit(op::LOAD, &u, &[failed]);
            let now = self.m.emit(op::BITWISE_OR, &u, &[old, drop]);
            self.m.emit_void(op::STORE, &[failed, now]);
            self.write_sample_mask()?;
        }
        if let Some(h) = stencil {
            let int = Type::Int {
                width: 32,
                signed: true,
            };
            let var = self
                .fs
                .stencil
                .ok_or("a zs_emit the prologue did not see")?;
            let half = self.load_half(true, h);
            let wide = self.m.emit(op::U_CONVERT, &u32_type(), &[half]);
            let mut s = self.m.emit(op::BITCAST, &int, &[wide]);
            if let Some(hit) = hit {
                let old = self.m.emit(op::LOAD, &int, &[var]);
                s = self.m.emit(op::SELECT, &int, &[hit, s, old]);
            }
            self.m.emit_void(op::STORE, &[var, s]);
        }
        self.run_tests(hit);
        Ok(())
    }
}

/// G2755: whether `code` takes the difference of a tile value between the
/// pixels of a quad, with `dfdx`, `dfdy` or the swap of a quad: one of them
/// reads a register that an `ld_tile` at the own pixel gave, or that was
/// computed from one. It says yes too for a value that only one side of a branch
/// has.
fn compares_tile(code: &[Instr]) -> bool {
    let mut held = live::Halves::default();
    // What a pass of a loop leaves, the next one reads.
    let loops = code.iter().any(|i| i.op == Op::JmpAny);
    for _ in 0..1 + usize::from(loops) {
        let mut open = 0;
        for ins in code {
            open = crate::program::selections(open, ins);
            let from_tile = live::reads(ins).meets(held);
            let compares =
                matches!(ins.op, Op::Dfdx | Op::Dfdy) || subgroup::quad_swap_lane(ins).is_some();
            if from_tile && compares {
                return true;
            }
            if from_tile || ins.op == Op::LdTile {
                held = held.or(live::writes(ins));
            } else if open == 0 {
                held = held.without(live::writes(ins));
            }
        }
    }
    false
}

/// GZ34c: whether the `st_tile`s of the target at tile offset `offset`
/// can leave out one of the draw's `samples` samples.
///
/// - The immediates of their sample masks miss one. A background program
///   of a multisampled target stores each sample by an immediate of its
///   own, which together name every sample.
/// - One has its sample mask in a register, in a program with a
///   `sample_mask`. Mesa masks the colour so after a discard in a program
///   of `early_fragment_tests`, whose tests ran at the start by a
///   `sample_mask` of every sample (`run_tests_at_start`; rule 4 of
///   `agx_nir_lower_sample_mask.c`). A program with no `sample_mask` has
///   no discard, and a register there is the sample of a loop over every
///   sample (GZ9d, a multisampled background program), which leaves none
///   out. The loop over the masks of an `ld_color_masks` (G621) leaves out
///   the samples that the instruction does not name.
fn some_samples_store(code: &[Instr], offset: u32, samples: u32) -> bool {
    let every = (1u32 << samples.clamp(1, 8)) - 1;
    let discards = code.iter().any(|i| match i.op {
        Op::SampleMask => true,
        Op::LdColorMasks => i.immediate("samples").unwrap_or(0) as u32 & every != every,
        _ => false,
    });
    let mut named = 0;
    for i in code
        .iter()
        .filter(|i| i.op == Op::StTile && i.immediate("offset") == Some(u64::from(offset)))
    {
        match i.srcs.get(2) {
            Some(s) if s.kind == Kind::Imm => named |= s.value as u32,
            _ if discards => return true,
            _ => named = every,
        }
    }
    named & every != every
}

/// GZ33r (C8 of GZ33c, N2 of GZ33o): whether the draw's tests gate a
/// fragment program's plain `store` and `atomic` to guest memory, so that
/// it runs them itself (`tests_prologue`): it has one after the first
/// `sample_mask`, or has one and no `sample_mask`, and it has no
/// `zs_emit`.
///
/// The facts are Mesa's (`agx_nir_lower_sample_mask.c`,
/// `agx_nir_lower_frag_sidefx.c`). A `sample_mask` runs the tests of the
/// samples it names and kills the samples that fail, and the AGX
/// predicates a thread's writes on its live samples. A program that
/// declares `early_fragment_tests` and writes memory starts with a
/// `sample_mask` of every sample, so its writes wait for the tests; a
/// program with no instruction that tests is tested before it runs
/// (GZ33j). A `zs_emit` runs the tests late and kills no sample: Mesa
/// puts one, of `FragCoord.z`, into a program that writes memory without
/// `early_fragment_tests`, "to ensure the side effects happen even for
/// killed pixels", before its first colour output. So a program with a
/// `zs_emit` writes whatever its tests give, and only its stores by
/// address of a spilled render target, which Mesa's epilog masks with
/// the coverage in software, wait for them (GZ33c). The order is that of
/// the instructions: a write inside a loop that also runs a `sample_mask`
/// counts as after it only where it is.
pub(super) fn plain_writes_tested(code: &[Instr]) -> bool {
    if code.iter().any(|i| i.op == Op::ZsEmit) {
        return false;
    }
    let first = code.iter().position(|i| i.op == Op::SampleMask);
    code.iter()
        .enumerate()
        .any(|(n, i)| matches!(i.op, Op::Store | Op::Atomic) && first.is_none_or(|f| n > f))
}

/// The depth and stencil registers of a `zs_emit`'s source: 32 bits of
/// depth, 16 of stencil, or both in three halves.
fn zs_parts(zs: &Operand) -> Option<(Option<u16>, Option<u16>)> {
    match (zs.kind, zs.size, zs.count) {
        (Kind::Reg, 32, 1) => Some((Some(zs.value as u16), None)),
        (Kind::Reg, 16, 1) => Some((None, Some(zs.value as u16))),
        (Kind::Reg, 16, 3) => Some((Some(zs.value as u16), Some(zs.value as u16 + 2))),
        _ => None,
    }
}

#[cfg(test)]
#[path = "frag_tests.rs"]
mod tests;
