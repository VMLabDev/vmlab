//! `smpf` and `smpi` with their modes (GS1 GP-c slice 4, GZ10c): a sample,
//! a gather or a texel fetch of the texture a state slot names, through
//! the sampler a sampler slot names, to SPIR-V image operations.
//!
//! The operands, as Mesa's AGX compiler at the pin of GW2 writes them
//! (`agx_emit_tex`, `agx_nir_lower_texture.c`, read for facts under D3):
//!
//! - The coordinate is a register vector: two floats for 2D, three for 3D
//!   and a cube, then for an array the layer as an integer in the low 16
//!   bits of the next 32-bit element. A fetch takes integers, and for a
//!   multisampled image the sample in the element after the coordinate
//!   (with the layer in its high 16 bits for an array). Mesa lowers 1D to
//!   2D, so `1d` and `1d_array` are refused.
//! - The level operand follows the `lod_type`: none for `auto_lod`; one
//!   16-bit float for `auto_lod_bias` (a bias) and `lod_min` (a level; an
//!   integer for a fetch); two for `auto_lod_bias_min`, the bias and the
//!   minimum level; for `lod_grad` the gradients as 32-bit floats, x then
//!   y for each component of the coordinate in turn; `lod_grad_min` adds the
//!   minimum level as a 16-bit float in the low half of the next word.
//! - The compare/offset operand: a shadow sample's reference as a 32-bit
//!   float, then the texel offset as 4-bit two's complement fields, x in
//!   bits 0 to 3, y in 4 to 7, z in 8 to 11.
//! - The result is the components of `mask`, in order, at the width of the
//!   destination; a depth comparison that is not a gather gives one.
//!
//! The translation, by mode:
//!
//! - `auto_lod`, `auto_lod_bias`, `auto_lod_bias_min`: `OpImageSample-
//!   ImplicitLod` with `Bias` and `MinLod`, fragment programs only (a
//!   gather, which reads level 0, in a kernel too: #1843). A vertex
//!   shader's or a kernel's `auto_lod` at level operand 0 reads level 0
//!   (#1915, #1934). In a
//!   program with control flow the gradients of the coordinate are taken
//!   ahead of the selection on the execution flag (GR3, [`super::flow`])
//!   and the sample is `OpImageSampleExplicitLod` with `Grad`, a bias
//!   scaling both by 2^bias, and `MinLod`.
//! - `lod_min`, `lod_grad`, `lod_grad_min`: `OpImageSampleExplicitLod` with
//!   `Lod`, or `Grad` and `MinLod`.
//! - `shadow`: the `Dref` form of each, on an image declared as depth.
//! - `gather_*`: `OpImageGather` of the component, `OpImageDrefGather`
//!   with `shadow` (which takes no component).
//! - An offset: `ConstOffset` when the register holds a constant the
//!   translation knows, which is how Mesa writes it. The operand is a
//!   register for every form, so the chip takes a computed offset on any
//!   sample, and Mesa's Vulkan driver writes one for `maintenance8`'s
//!   offsets that are not constants (GZ28c). A sample takes it as `Offset`
//!   (`ImageGatherExtended`), which outside a gather is the host's
//!   `maintenance8` ([`super::Interface::sample_offsets`]).
//! - `smpi`: `OpImageFetch` with its level (or sample) and offset; a
//!   computed offset is added to the integer coordinate, which is what
//!   `texelFetchOffset` means.
//!
//! `rw` (with or without `coherent`) is the load of an image in a kernel
//! (GZ16): a fetch, of the storage image of a written image when the slot
//! is one of `Bindings::image_loads` (`image.rs`).
//!
//! GZ23 adds the textures and samplers of Mesa's Vulkan driver
//! ([`super::bindless`]): a texture in the memory form (a uniform base and
//! an offset register that the trace knows) samples the slot of its
//! descriptor, and a sampler in a register is an element of the job's
//! sampler heap.
//!
//! GZ27b adds the sparse form (`sparse`): the sample or fetch as before,
//! and the residency code of the tile it reads in the register element
//! after the four components, looked up in the slot's residency block of
//! the uniform buffer ([`super::residency`]). It is refused on a fetch of a
//! cube, a 3D or multisampled image, a computed texture, a comparison and a
//! mask other than `xyzw`. GZ28u adds the sample of a cube, whose lookup is
//! that of the face the direction selects.
//!
//! GZ28t adds the level query (`query_lod`), Mesa's `nir_texop_lod`
//! (`textureQueryLod`): an `smpf` at `auto_lod`, or at `auto_lod_bias`
//! with the sampler's LOD bias of the Vulkan driver's descriptor, whose
//! coordinate has no layer (`agx_coordinate_registers`), and whose first
//! two components are NIR's: the level the sample would use, clamped, and
//! the level it computed, unclamped, both relative to the view's first
//! level. It is `OpImageQueryLod` at the coordinate, which the host
//! computes from its derivatives through the same sampler. A bias `b`
//! scales the coordinate by 2^b, which adds `b` to the level of every
//! dimension but a cube, whose face coordinates the scale leaves as they
//! were: there `b` is added to both components (exact where the clamp of
//! the first does not apply). In a structured part the query is taken
//! ahead of the selection, where the whole quad runs (GR3, [`Tx::hoist`]).
//!
//! The nearest filter (G1182, card #3196). The M1 takes the texel
//! `floor(u * n)` of an axis of `n` texels with the product rounded to a
//! 32-bit float, measured on the Mac for each float around the border of two
//! texels. A sampler of the host takes that of the exact product. For the
//! samples [`super::Nearest`] names, the module moves the coordinate to the
//! centre of the M1's texel ([`Tx::at_texel_centre`]). Their view has one
//! level, so they are at the explicit level 0. The others keep the filter of
//! the host: a sampler or a texture the thread chooses, a cube, an offset, a
//! comparison, a gather and the sparse form. A coordinate in texels that the
//! module divides ([`Tx::divide`]) goes to the centre of its texel too (G2390).
//!
//! A texture whose number is in a register (G2031) is in `by_register.rs`.
//!
//! Refused (GD8): `kill`, `rw` and `coherent`
//! outside a kernel's fetch, an offset on a cube, and every operand form
//! Mesa does not write.

use super::computed::KeyFrom;
use super::cubic::Clamp;
use super::{Class, Fold, Hoisted, Image, Stage, Tx, class_type, descriptor_set, vec4};
use crate::isa::{DIM, Instr, Kind, Op, Operand, enum_name};
use crate::spirv::{Id, Type, num, op, u32_type};

/// The binding of sampler state slot `ss`: `SAMPLER_BINDING + ss`.
pub const SAMPLER_BINDING: u32 = 128;
/// The binding of the second sampler of state slot `ss`, of a program that
/// samples views of two kinds through it in texels ([`Sampler::divided`],
/// G2274): `SECOND_SAMPLER_BINDING + ss`.
pub const SECOND_SAMPLER_BINDING: u32 = 2048;

/// A sampler of the module. A state slot has one, or two that differ in
/// [`Sampler::divided`] (G2274, card #3580).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sampler {
    pub slot: u32,
    pub binding: u32,
    /// Every sample through it is of a view that is one 2D image: no array,
    /// no cube and no 3D image. Vulkan allows a sampler of unnormalised
    /// coordinates on no other view (F3 of card #2929).
    pub plain_2d: bool,
    /// The sampler takes unnormalised coordinates, and the module divides
    /// them by the size of the view, because the view is an array or a 3D
    /// image (G523): the host's sampler is one of normalised coordinates.
    pub divided: bool,
    /// The bicubic filter, of which the module takes the texels itself, each at
    /// its centre (G2398): the host's sampler is one of nearest filters.
    pub cubic: bool,
    /// The class of the textures sampled through it, `None` for more than one
    /// (G2064): a fixed border is of that class.
    pub class: Option<Class>,
    /// A sample through it has a reference to compare with (G2270): the
    /// host's sampler compares for such a sample alone.
    pub compares: bool,
}

/// The image a `dim` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) dim: u32,
    pub(super) arrayed: bool,
    pub(super) ms: bool,
    /// The components of the coordinate before the layer or sample.
    pub(super) comps: u16,
}

impl Shape {
    /// One 2D image: no array, no cube and no 3D image
    /// ([`Sampler::plain_2d`]).
    pub(super) fn plain_2d(self) -> bool {
        self.dim == num::DIM_2D && !self.arrayed
    }

    /// G523 (card #3046), mark D: whether the module divides the coordinates
    /// of a sample of unnormalised ones. Metal has them for an array and a 3D
    /// image, and a kernel that runs while a Quick Look opens has such a
    /// sample. Vulkan does not (F3 of card #2929). A cube stays refused: a
    /// direction has no place in texels.
    fn divided(self) -> bool {
        !self.plain_2d() && self.dim != num::DIM_CUBE && !self.ms
    }
}

pub(super) fn shape(dim: u32) -> Result<Shape, String> {
    let s = |dim, arrayed, ms, comps| Shape {
        dim,
        arrayed,
        ms,
        comps,
    };
    Ok(match enum_name(DIM, dim) {
        Some("2d") => s(num::DIM_2D, false, false, 2),
        Some("2d_array") => s(num::DIM_2D, true, false, 2),
        Some("2d_ms") => s(num::DIM_2D, false, true, 2),
        Some("2d_ms_array") => s(num::DIM_2D, true, true, 2),
        Some("3d") => s(num::DIM_3D, false, false, 3),
        Some("cube") => s(num::DIM_CUBE, false, false, 3),
        Some("cube_array") => s(num::DIM_CUBE, true, false, 3),
        Some(d @ ("1d" | "1d_array")) => {
            return Err(format!("dimension {d}, which Mesa lowers to 2D"));
        }
        _ => return Err(format!("dimension {dim}")),
    })
}

fn int_type() -> Type {
    Type::Int {
        width: 32,
        signed: true,
    }
}

fn vector(t: Type, n: u16) -> Type {
    if n == 1 {
        t
    } else {
        Type::Vector(Box::new(t), u32::from(n))
    }
}

/// The image operands of one instruction, in the order of their bits.
#[derive(Default)]
struct Operands {
    mask: u32,
    ids: Vec<(u32, Vec<Id>)>,
}

impl Operands {
    fn add(&mut self, flag: u32, ids: &[Id]) {
        self.mask |= flag;
        self.ids.push((flag, ids.to_vec()));
    }

    fn words(mut self) -> Vec<u32> {
        if self.mask == 0 {
            return Vec::new();
        }
        self.ids.sort_by_key(|(f, _)| *f);
        let mut w = vec![self.mask];
        for (_, ids) in self.ids {
            w.extend(ids);
        }
        w
    }
}

impl Tx<'_> {
    /// Half `k` of a register or uniform operand, as a 16-bit value.
    fn half_of(&mut self, o: &Operand, k: u16) -> Result<Id, String> {
        match o.kind {
            Kind::Reg | Kind::Uniform => {
                Ok(self.load_half(o.kind == Kind::Reg, o.value as u16 + k))
            }
            _ => Err("an operand not in registers".into()),
        }
    }

    /// Half `k` of an operand as a 16-bit float, widened.
    fn half_float(&mut self, o: &Operand, k: u16) -> Result<Id, String> {
        let h = self.half_of(o, k)?;
        let w = self.m.emit(op::U_CONVERT, &u32_type(), &[h]);
        Ok(self.half_to_float(w))
    }

    /// Halves `k` and `k + 1` of an operand as one 32-bit word.
    fn word_of(&mut self, o: &Operand, k: u16) -> Result<Id, String> {
        let lo = self.half_of(o, k)?;
        let hi = self.half_of(o, k + 1)?;
        let lo = self.m.emit(op::U_CONVERT, &u32_type(), &[lo]);
        let hi = self.m.emit(op::U_CONVERT, &u32_type(), &[hi]);
        let sixteen = self.m.constant_u32(16);
        let hi = self
            .m
            .emit(op::SHIFT_LEFT_LOGICAL, &u32_type(), &[hi, sixteen]);
        Ok(self.m.emit(op::BITWISE_OR, &u32_type(), &[lo, hi]))
    }

    fn word_float(&mut self, o: &Operand, k: u16) -> Result<Id, String> {
        let w = self.word_of(o, k)?;
        Ok(self.m.emit(op::BITCAST, &Type::Float, &[w]))
    }

    /// The variable of texture slot `slot`, declared at its first use; a
    /// later use must sample the same kind of image.
    pub(super) fn texture(
        &mut self,
        slot: u32,
        t: Type,
        class: Class,
        s: Shape,
    ) -> Result<Id, String> {
        if let Some((id, known)) = self.textures.get(&slot) {
            if *known != t {
                return Err(format!("ts{slot} used as two kinds of image"));
            }
            return Ok(*id);
        }
        if s.dim == num::DIM_CUBE && s.arrayed {
            self.m.capability(num::CAP_SAMPLED_CUBE_ARRAY);
        }
        let var = self.m.variable(num::SC_UNIFORM_CONSTANT, &t);
        let binding = if slot >= super::MEMORY_SLOT {
            slot
        } else {
            super::TEXTURE_BINDING + slot
        };
        // #1941: in the set of the module's stage, where the draw binds a
        // vertex shader's textures (`super::VERTEX_SET`).
        self.m
            .decorate(var, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
        self.m.decorate(var, num::DEC_BINDING, &[binding]);
        let depth = matches!(t, Type::Image { depth: true, .. });
        self.textures.insert(slot, (var, t));
        self.iface.textures.push(Image {
            slot,
            binding,
            class,
            ms: s.ms,
            dim: s.dim,
            arrayed: s.arrayed,
            depth,
        });
        Ok(var)
    }

    /// The sampler of state slot `slot`, for a sample of a view of `shape`,
    /// whose coordinates the module has `divided` (G523), and which `compares`
    /// (G2270).
    pub(super) fn sampler(
        &mut self,
        slot: u32,
        shape: Shape,
        divided: bool,
        class: Class,
        compares: bool,
    ) -> Result<Id, String> {
        let plain_2d = shape.plain_2d();
        if let Some(id) = self.samplers.get(&(slot, divided)) {
            let mut known = self.iface.samplers.iter_mut();
            if let Some(s) = known.find(|s| (s.slot, s.divided) == (slot, divided)) {
                s.plain_2d &= plain_2d;
                s.class = s.class.filter(|c| *c == class);
                s.compares |= compares;
            }
            return Ok(*id);
        }
        let var = self.m.variable(num::SC_UNIFORM_CONSTANT, &Type::Sampler);
        // G2274: a sampler of the host takes coordinates in texels or normalised
        // ones, so a slot with both uses has two. The first use is at the
        // binding of the slot, the other kind at the second one.
        let binding = match self.samplers.contains_key(&(slot, !divided)) {
            true => SECOND_SAMPLER_BINDING + slot,
            false => SAMPLER_BINDING + slot,
        };
        self.m
            .decorate(var, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
        self.m.decorate(var, num::DEC_BINDING, &[binding]);
        self.samplers.insert((slot, divided), var);
        self.iface.samplers.push(Sampler {
            slot,
            binding,
            plain_2d,
            divided,
            cubic: self.bindings.cubic.samplers.contains(&slot),
            class: Some(class),
            compares,
        });
        Ok(var)
    }

    /// `coord` in texels of the base level of `image`, over the size of that
    /// level: what a sampler of normalised coordinates takes (G523). With
    /// `centre` each is first moved to the centre of its texel (G2390): the
    /// quotient is rounded, and one of a border of two texels can fall into the
    /// texel before it.
    fn divide(&mut self, image: Id, s: Shape, centre: bool, coord: &mut [Id]) {
        self.m.capability(num::CAP_IMAGE_QUERY);
        let zero = self.m.constant_u32(0);
        let t = vector(u32_type(), s.comps + u16::from(s.arrayed));
        let size = self.m.emit(op::IMAGE_QUERY_SIZE_LOD, &t, &[image, zero]);
        for (i, c) in coord.iter_mut().enumerate() {
            let n = self
                .m
                .emit(op::COMPOSITE_EXTRACT, &u32_type(), &[size, i as u32]);
            let n = self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[n]);
            if centre {
                let texel = self.ext(num::GLSL_FLOOR, &[*c]);
                let half = self.m.constant_f32(0.5);
                *c = self.exact(op::F_ADD, &[texel, half]);
            }
            *c = self.m.emit(op::F_DIV, &Type::Float, &[*c, n]);
        }
    }

    /// The axes of a sample of texture `slot` through sampler `ss` whose
    /// coordinate the module moves to the centre of a texel, with their wraps
    /// (G1182). `None` when there is none.
    fn nearest_axes(&self, slot: u32, ss: u32, s: Shape) -> Option<Vec<(usize, Fold)>> {
        let nearest = &self.bindings.nearest;
        let (_, folds) = nearest.samplers.iter().find(|(n, _)| *n == ss)?;
        let (_, odd) = nearest.textures.iter().find(|(n, _)| *n == slot)?;
        let axes: Vec<_> = (0..s.comps as usize)
            .filter(|i| odd & (1 << i) != 0 && folds[*i] != Fold::Unknown)
            .map(|i| (i, folds[i]))
            .collect();
        (!axes.is_empty()).then_some(axes)
    }

    /// Move `coord` on each of `axes` to the centre of the texel that the M1
    /// takes (G1182): of `u` on an axis of `n` texels, `floor(u * n)` with the
    /// product rounded to the nearest float. A repeating axis takes `u` less
    /// its whole pictures first, a mirrored one less its whole pairs of them,
    /// and the bits of a negative `u` that the difference has no room for are
    /// cut off, 24 below the picture or the pair.
    fn at_texel_centre(&mut self, image: Id, s: Shape, axes: &[(usize, Fold)], coord: &mut [Id]) {
        let f = Type::Float;
        self.m.capability(num::CAP_IMAGE_QUERY);
        let zero = self.m.constant_u32(0);
        let t = vector(u32_type(), s.comps + u16::from(s.arrayed));
        let size = self.m.emit(op::IMAGE_QUERY_SIZE_LOD, &t, &[image, zero]);
        for &(i, fold) in axes {
            let n = self
                .m
                .emit(op::COMPOSITE_EXTRACT, &u32_type(), &[size, i as u32]);
            let n = self.m.emit(op::CONVERT_U_TO_F, &f, &[n]);
            let mut u = coord[i];
            if matches!(fold, Fold::Repeat | Fold::Mirror) {
                let period = if fold == Fold::Repeat { 1.0 } else { 2.0 };
                let up = self.m.constant_f32(16_777_216.0 / period);
                let down = self.m.constant_f32(period / 16_777_216.0);
                let none = self.m.constant_f32(0.0);
                let cut = self.exact(op::F_MUL, &[u, up]);
                let cut = self.ext(num::GLSL_TRUNC, &[cut]);
                let cut = self.exact(op::F_MUL, &[cut, down]);
                let below = self.m.emit(op::F_ORD_LESS_THAN, &Type::Bool, &[u, none]);
                u = self.m.emit(op::SELECT, &f, &[below, cut, u]);
                let (part, whole) = (
                    self.m.constant_f32(1.0 / period),
                    self.m.constant_f32(period),
                );
                let k = self.exact(op::F_MUL, &[u, part]);
                let k = self.ext(num::GLSL_FLOOR, &[k]);
                let k = self.exact(op::F_MUL, &[k, whole]);
                u = self.exact(op::F_SUB, &[u, k]);
            }
            let texel = self.exact(op::F_MUL, &[u, n]);
            let texel = self.ext(num::GLSL_FLOOR, &[texel]);
            let half = self.m.constant_f32(0.5);
            let centre = self.exact(op::F_ADD, &[texel, half]);
            coord[i] = self.exact(op::F_DIV, &[centre, n]);
        }
    }

    /// The sampler of the job's sampler heap whose handle the 16-bit
    /// register `index` holds (GD19, GZ23): an element of the heap's array,
    /// declared at its first use, the handle less 28 clamped to the array.
    /// A handle below 28 is the sampler state slot of that number, which the
    /// program's own words bind (G3102): the array has those slots behind the
    /// heap's entries. In a job with no heap the register names a bound sampler
    /// slot too (GZ24) and indexes the array of those, clamped, with nothing
    /// subtracted.
    /// The sample is of a view of `shape`. With it, the number of the element.
    fn heap_sampler(&mut self, index: &Operand, shape: Shape) -> Result<(Id, Id), String> {
        let (n, bound) = super::bindless::heap_size(self.bindings)?;
        if index.kind != Kind::Reg || index.size != 16 {
            return Err("a heap index not in a 16-bit register".into());
        }
        self.iface.heap_other_views |= !shape.plain_2d();
        let slots = if bound {
            0
        } else {
            self.bindings
                .bound_samplers
                .min(super::bindless::HEAP_FIRST_HANDLE)
        };
        let array_t = Type::Array(Box::new(Type::Sampler), n + slots);
        let var = match self.heap {
            Some(v) => v,
            None => {
                let v = self.m.variable(num::SC_UNIFORM_CONSTANT, &array_t);
                self.m
                    .decorate(v, num::DEC_DESCRIPTOR_SET, &[descriptor_set(self.stage)]);
                self.m.decorate(v, num::DEC_BINDING, &[super::HEAP_BINDING]);
                self.heap = Some(v);
                self.iface.heap_samplers = n;
                self.iface.heap_slots = slots;
                self.iface.heap_bound = bound;
                v
            }
        };
        let handle = self.read(index, 0, false).ok_or("heap index")?;
        // The chip numbers the heap's samplers from 28; a handle below that
        // names no bound slot wraps past the heap and takes its last entry.
        let first = self.m.constant_u32(if bound {
            0
        } else {
            super::bindless::HEAP_FIRST_HANDLE
        });
        let i = self.m.emit(op::I_SUB, &u32_type(), &[handle, first]);
        let last = self.m.constant_u32(n - 1);
        let past = self.m.emit(op::U_GREATER_THAN, &Type::Bool, &[i, last]);
        let mut i = self.m.emit(op::SELECT, &u32_type(), &[past, last, i]);
        if slots != 0 {
            let (slots, n) = (self.m.constant_u32(slots), self.m.constant_u32(n));
            let own = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[handle, slots]);
            let slot = self.m.emit(op::I_ADD, &u32_type(), &[handle, n]);
            i = self.m.emit(op::SELECT, &u32_type(), &[own, slot, i]);
        }
        let ptr_t = Type::Pointer(num::SC_UNIFORM_CONSTANT, Box::new(Type::Sampler));
        let ptr = self.m.emit(op::ACCESS_CHAIN, &ptr_t, &[var, i]);
        let smp = self.m.emit(op::LOAD, &Type::Sampler, &[ptr]);
        // In a program with a computed texture the handle is the thread's
        // too (GZ24). So is the number of a bound sampler, and that of a
        // program that takes its texture from a register (G2559, card #3640:
        // `bag_kernel` of #3630 took one sampler for a whole subgroup).
        let per_thread = bound || !self.bindings.bound_textures.is_empty();
        if per_thread {
            self.m
                .capability(super::computed::CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING);
            self.iface.sampler_per_thread = true;
        }
        if per_thread || self.found.has_computed() {
            self.non_uniform(ptr);
            self.non_uniform(smp);
        }
        Ok((smp, i))
    }

    /// The texel offset of `n` components from the 16-bit value at half
    /// `k` of `o`: a constant composite when the translation knows the
    /// value, else computed (`None` as the constant).
    fn offset(&mut self, o: &Operand, k: u16, n: u16) -> Result<(Option<Id>, Id), String> {
        let half = o.value as u16 + k;
        let field = |v: u32, c: u16| ((((v >> (4 * c)) & 0xf) as i32) << 28) >> 28;
        // What the translation knows, or else what the trace of straight
        // code knows (GZ23: Mesa's Vulkan programs sample again under the
        // border's selection with the offset loaded before it).
        let one = Operand {
            value: i64::from(half),
            size: 16,
            count: 1,
            ..*o
        };
        let known = match self.known.get(&half) {
            Some(&v) => Some(v),
            None => self.constant(&one).map(|v| v as u16),
        };
        if o.kind == Kind::Reg
            && let Some(v) = known
        {
            let parts: Vec<Id> = (0..n)
                .map(|c| self.m.constant_i32(field(u32::from(v), c)))
                .collect();
            let id = if n == 1 {
                parts[0]
            } else {
                self.m.constant_composite(&vector(int_type(), n), &parts)
            };
            return Ok((Some(id), id));
        }
        let h = self.half_of(o, k)?;
        let v = self.m.emit(op::U_CONVERT, &u32_type(), &[h]);
        let v = self.m.emit(op::BITCAST, &int_type(), &[v]);
        let mut parts = Vec::new();
        for c in 0..n {
            let up = self.m.constant_i32(28 - 4 * i32::from(c));
            let down = self.m.constant_i32(28);
            let x = self.m.emit(op::SHIFT_LEFT_LOGICAL, &int_type(), &[v, up]);
            parts.push(
                self.m
                    .emit(op::SHIFT_RIGHT_ARITHMETIC, &int_type(), &[x, down]),
            );
        }
        let id = if n == 1 {
            parts[0]
        } else {
            self.m
                .emit(op::COMPOSITE_CONSTRUCT, &vector(int_type(), n), &parts)
        };
        Ok((None, id))
    }

    /// The derivatives in x and in y of each component of the coordinate
    /// of a sample (not its layer), which [`Tx::hoist`] takes ahead of the
    /// selection on the execution flag (GR3).
    pub(super) fn coordinate_gradients(
        &mut self,
        ins: &Instr,
    ) -> Result<(Vec<Id>, Vec<Id>), String> {
        let coord = ins.srcs[3];
        if coord.kind != Kind::Reg || coord.size != 32 {
            return Err("coordinates not in 32-bit registers".into());
        }
        let s = shape(ins.modifier("dim").unwrap_or(0))?;
        let (mut dx, mut dy) = (Vec::new(), Vec::new());
        for i in 0..s.comps {
            let w = self.read(&coord, i, false).ok_or("coordinate")?;
            let f = self.m.emit(op::BITCAST, &Type::Float, &[w]);
            dx.push(self.m.emit(op::DPDX, &Type::Float, &[f]));
            dy.push(self.m.emit(op::DPDY, &Type::Float, &[f]));
        }
        Ok((dx, dy))
    }

    /// `smpf` with `query_lod` (GZ28t): the level of detail of a sample
    /// at the coordinate, as a vector of two floats, the level the sample
    /// would use and the level it computed.
    pub(super) fn query_lod(&mut self, ins: &Instr) -> Result<Id, String> {
        let (heap, texture, sampler, coord, lod, zs) = (
            ins.srcs[0],
            ins.srcs[1],
            ins.srcs[2],
            ins.srcs[3],
            ins.srcs[4],
            ins.srcs[5],
        );
        if ins.op != Op::Smpf {
            return Err("a level query of a fetch".into());
        }
        if self.stage != Stage::Fragment {
            return Err("a level query outside a fragment program".into());
        }
        for flag in ["shadow", "sparse", "kill", "rw", "coherent"] {
            if ins.modifier(flag) != Some(0) {
                return Err(format!("a level query with {flag}"));
            }
        }
        if ins.modifier("gather").unwrap_or(0) != 0 {
            return Err("a level query of a gather".into());
        }
        if zs.kind != Kind::None {
            return Err("a level query with a compare or offset operand".into());
        }
        let slot = match (heap.kind, texture.kind) {
            (Kind::None, Kind::Ts) => texture.value as u32,
            (Kind::Uniform, Kind::Reg)
                if self
                    .found
                    .computed
                    .contains_key(&(self.in_preamble, ins.offset)) =>
            {
                return Err("a level query of a texture at an offset the thread computes".into());
            }
            (Kind::Uniform, Kind::Reg) => *self
                .memory
                .get(&(self.in_preamble, ins.offset))
                .ok_or("a texture in memory with no traced descriptor")?,
            _ => return Err("a level query of a texture in a register".into()),
        };
        let s = shape(ins.modifier("dim").unwrap_or(0))?;
        if s.ms {
            return Err("a level query of a multisampled image".into());
        }
        let lod_type = enum_name(crate::isa::LOD_TYPE, ins.modifier("lod_type").unwrap_or(0))
            .ok_or("lod type")?;
        let bias = match (lod_type, lod.kind) {
            ("auto_lod", Kind::Imm) if lod.value == 0 => None,
            ("auto_lod_bias", Kind::Reg | Kind::Uniform) if lod.count == 1 => {
                Some(self.half_float(&lod, 0)?)
            }
            _ => return Err(format!("a level query at {lod_type}")),
        };
        if coord.kind != Kind::Reg || coord.size != 32 {
            return Err("coordinates of a level query not in 32-bit registers".into());
        }
        let v2 = vector(Type::Float, 2);
        // GZ32c (V11): a query of a null descriptor reads 0.
        if self.bindings.null_textures.contains(&slot) {
            let zero = self.m.constant_f32(0.0);
            return Ok(self.m.constant_composite(&v2, &[zero, zero]));
        }
        let class = self
            .bindings
            .textures
            .iter()
            .find(|(ts, _)| *ts == slot)
            .map(|(_, c)| *c)
            .ok_or_else(|| format!("no binding for ts{slot}"))?;
        // The query reads any image the slot is sampled as, a depth image
        // of a comparison too.
        let image_t = match self.textures.get(&slot) {
            Some((_, t @ Type::Image { .. })) => t.clone(),
            _ => Type::Image {
                sampled_type: Box::new(class_type(class)),
                dim: s.dim,
                depth: false,
                arrayed: s.arrayed,
                ms: false,
                storage: false,
            },
        };
        let var = self.texture(slot, image_t.clone(), class, s)?;
        let image = self.m.emit(op::LOAD, &image_t, &[var]);
        let smp = if sampler.kind == Kind::Reg {
            if !self.bindings.cubic.bound.is_empty() && self.bindings.heap_samplers == 0 {
                return Err("a level query through a sampler in a register where a bicubic one is bound (G2470)".into());
            }
            self.heap_sampler(&sampler, s)?.0
        } else if sampler.kind == Kind::Ss {
            if self.is_cubic(&sampler) {
                return Err("a level query through a bicubic sampler (G2398)".into());
            }
            let v = self.sampler(sampler.value as u32, s, false, class, false)?;
            self.m.emit(op::LOAD, &Type::Sampler, &[v])
        } else {
            return Err("a sampler that is not a state slot or a register".into());
        };
        let si_t = Type::SampledImage(Box::new(image_t));
        let si = self.m.emit(op::SAMPLED_IMAGE, &si_t, &[image, smp]);
        let cube = s.dim == num::DIM_CUBE;
        let scale = match bias {
            Some(b) if !cube => Some(self.ext(num::GLSL_EXP2, &[b])),
            _ => None,
        };
        let mut parts = Vec::new();
        for i in 0..s.comps {
            let w = self.read(&coord, i, false).ok_or("coordinate")?;
            let f = self.m.emit(op::BITCAST, &Type::Float, &[w]);
            parts.push(match scale {
                Some(k) => self.m.emit(op::F_MUL, &Type::Float, &[f, k]),
                None => f,
            });
        }
        let xy = self.m.emit(
            op::COMPOSITE_CONSTRUCT,
            &vector(Type::Float, s.comps),
            &parts,
        );
        self.m.capability(num::CAP_IMAGE_QUERY);
        let q = self.m.emit(op::IMAGE_QUERY_LOD, &v2, &[si, xy]);
        Ok(match bias {
            Some(b) if cube => {
                let f = Type::Float;
                let x = self.m.emit(op::COMPOSITE_EXTRACT, &f, &[q, 0]);
                let y = self.m.emit(op::COMPOSITE_EXTRACT, &f, &[q, 1]);
                let x = self.m.emit(op::F_ADD, &f, &[x, b]);
                let y = self.m.emit(op::F_ADD, &f, &[y, b]);
                self.m.emit(op::COMPOSITE_CONSTRUCT, &v2, &[x, y])
            }
            _ => q,
        })
    }

    /// `smpf` and `smpi`.
    pub(super) fn sample(&mut self, ins: &Instr) -> Result<(), String> {
        let fetch = ins.op == Op::Smpi;
        let dest = ins.dests[0];
        // GZ28t: a level query, taken here or ahead of the selection.
        if ins.modifier("query_lod") == Some(1) {
            let q = match self.hoisted.take() {
                Some(super::Hoisted::Value(q)) => q,
                Some(_) => return Err("gradients for a level query".into()),
                None => self.query_lod(ins)?,
            };
            let f = Type::Float;
            let x = self.m.emit(op::COMPOSITE_EXTRACT, &f, &[q, 0]);
            let y = self.m.emit(op::COMPOSITE_EXTRACT, &f, &[q, 1]);
            let zero = self.m.constant_f32(0.0);
            let t = self.m.emit(
                op::COMPOSITE_CONSTRUCT,
                &vec4(Class::Float),
                &[x, y, zero, zero],
            );
            return self.put_texel(&dest, ins.modifier("mask").unwrap_or(0), Class::Float, t);
        }
        let (heap, texture, sampler, coord, lod, zs) = (
            ins.srcs[0],
            ins.srcs[1],
            ins.srcs[2],
            ins.srcs[3],
            ins.srcs[4],
            ins.srcs[5],
        );
        if super::by_register::is_by_register(ins) {
            return self.sample_by_register(ins);
        }
        // The texture: a state slot, or the memory form, whose descriptor
        // `bindless::find` traced to a slot of its own (GZ23).
        // GZ24: a texture at an offset the thread computes is found by
        // its key (`computed.rs`); it has no slot.
        // GZ28v: so is a state slot that a state store filled at an
        // offset the preamble computes, by the key the store kept.
        // GZ31s: a sample of the preamble too, at an offset the preamble
        // computes.
        let computed = match (heap.kind, texture.kind) {
            (Kind::Uniform, Kind::Reg) => self
                .found
                .computed
                .get(&(self.in_preamble, ins.offset))
                .map(|(base, _)| KeyFrom::Memory(*base)),
            (Kind::None, Kind::Ts) if self.found.computed_slot(false, texture.value as u32) => {
                if self.in_preamble {
                    return Err(
                        "a sample in the preamble of a slot filled at a computed offset".into(),
                    );
                }
                Some(KeyFrom::Slot(texture.value as u32))
            }
            _ => None,
        };
        let computed_sampler = (!fetch
            && sampler.kind == Kind::Ss
            && self.found.computed_slot(true, sampler.value as u32))
        .then_some(sampler.value as u32);
        if computed_sampler.is_some() && self.in_preamble {
            return Err(
                "a sample in the preamble with a sampler filled at a computed offset".into(),
            );
        }
        let slot = match (heap.kind, texture.kind) {
            _ if computed.is_some() => u32::MAX,
            (Kind::None, Kind::Ts) => texture.value as u32,
            (Kind::Uniform, Kind::Reg) => *self
                .memory
                .get(&(self.in_preamble, ins.offset))
                .ok_or("a texture in memory with no traced descriptor")?,
            // G2558 (card #3640): at the base itself, the offset an immediate.
            (Kind::Uniform, Kind::Imm) => *self
                .memory
                .get(&(self.in_preamble, ins.offset))
                .ok_or("a texture from the heap at an offset not in a register")?,
            (Kind::None, _) => return Err("a texture in a register".into()),
            _ => return Err("a texture from the heap at an offset not in a register".into()),
        };
        if !fetch && !matches!(sampler.kind, Kind::Ss | Kind::Reg) {
            return Err("a sampler that is not a state slot or a register".into());
        }
        // `rw` and `coherent` mark the load of an image (GZ16): a fetch in
        // a kernel. One of an image the kernel writes reads its storage
        // binding (GD14).
        // G71 of macos-m1 (card #2944): on a sample, `rw` changes only what
        // the texture cache may answer: Mesa names it "Read/write image
        // (affects caching)" (`AGX2.xml`), and `agx_pack.c` sets it so that a
        // load sees the latest store. A kernel's `smpf` with it is a sample
        // of the image as the launches before it left it. The interface
        // names the texture of one that a thread can reach after it wrote
        // an image, for the renderer to refuse it when this kernel writes
        // that texture, whose copy would be stale.
        let rw = ins.modifier("rw") == Some(1);
        let image_load = rw && fetch;
        // GZ26b4: a fragment program loads a spilled render target, which
        // it blends into, by a fetch of the texture descriptor of the
        // table of `hk_usc_upload_spilled_rt_descs`: the device names an
        // image by address for its slot, which the draws before it wrote.
        // GZ28e: so does a storage image it loads through a state slot,
        // which the draw names by address too. GZ31j: and so does a
        // vertex shader's, as dEQP's `memory.pipeline_barrier` loads one.
        if fetch
            && matches!(self.stage, Stage::Fragment | Stage::Vertex)
            && self.address_image(slot).is_some()
        {
            return self.image_read_address(ins, slot);
        }
        // GZ31t: a load at an offset the thread computes (rung 2) is a
        // fetch of the table's host copy of its image, as a kernel's is
        // (the fall through below): Mesa's Vulkan driver loads an element
        // of an array of storage images so (dEQP's
        // `binding_model.descriptorset_random`). GZ32b: so is a load
        // through a state slot that a state store filled at an offset the
        // preamble computes, by the key the store kept.
        let computed_load = fetch && computed.is_some() && self.stage == Stage::Fragment;
        if rw && !fetch {
            if self.stage != Stage::Kernel {
                return Err("rw on a sample outside a kernel".into());
            }
            if computed.is_some() {
                return Err("rw on a sample of a texture at a computed offset".into());
            }
            if self
                .ks
                .late_samples
                .contains(&(self.in_preamble, ins.offset))
                && !self.iface.rw_samples.contains(&slot)
            {
                self.iface.rw_samples.push(slot);
            }
        }
        if image_load && self.stage != Stage::Kernel && !computed_load {
            return Err("rw outside a fetch of a kernel".into());
        }
        if ins.modifier("coherent") == Some(1) && !image_load {
            return Err("coherent".into());
        }
        if image_load && self.address_image(slot).is_some() {
            return self.image_read_address(ins, slot);
        }
        if image_load {
            self.copy_in_by_address()?;
        }
        if image_load
            && computed.is_none()
            && let Some(&(_, image)) = self.bindings.image_loads.iter().find(|(ts, _)| *ts == slot)
        {
            return self.image_read(ins, image);
        }
        if ins.modifier("kill") != Some(0) {
            return Err("kill".into());
        }
        // GZ27b: the sparse form, which writes a residency code after the
        // four components (`residency.rs`).
        let sparse = match ins.modifier("sparse") {
            Some(0) => false,
            Some(1) => true,
            _ => return Err("sparse".into()),
        };
        if coord.kind != Kind::Reg {
            return Err("coordinates not in registers".into());
        }
        let s = shape(ins.modifier("dim").unwrap_or(0))?;
        let shadow = ins.modifier("shadow") == Some(1);
        self.iface.compares |= shadow;
        let gather = ins.modifier("gather").unwrap_or(0);
        let lod_type = enum_name(crate::isa::LOD_TYPE, ins.modifier("lod_type").unwrap_or(0))
            .ok_or("lod type")?;
        if s.ms && !fetch {
            return Err("a sample of a multisampled image".into());
        }
        if fetch && (shadow || gather != 0) {
            return Err("a fetch with a comparison or a gather".into());
        }
        if gather != 0 && lod_type != "auto_lod" {
            return Err(format!("a gather at {lod_type}"));
        }
        let auto = matches!(lod_type, "auto_lod" | "auto_lod_bias" | "auto_lod_bias_min");
        // A gather reads level 0 and takes no derivatives, so a kernel's
        // gather is `OpImageGather` as a fragment program's is (#1843).
        // GZ18c: Mesa's compute blit, the kernel with an imageblock, samples
        // with an implicit level a view of the one level it copies
        // (`asahi_compute_blit`: the view's first and last level are the
        // source's), so its sample reads level 0 of the view.
        // #1915: a vertex shader has no quad, and Mesa writes `auto_lod`
        // for `textureLod` at level 0 as for an implicit level
        // (`a_sample_at_level_zero_is_the_code_of_an_implicit_level`),
        // whose level outside a fragment shader is 0 in GL and Vulkan; so
        // its `auto_lod` samples level 0.
        // #1934: a kernel has no quad either. Mesa runs a geometry shader
        // as a kernel (GZ19's `vary_by_texture` cases sample in one), and
        // lowers an implicit level outside a fragment shader to level 0
        // before it writes the `auto_lod`, so any kernel's samples level 0,
        // a shadow sample's too.
        // Card #2918: the sampler of unnormalised coordinates has the
        // base level alone and one filter, so no bias and no least level
        // changes what it reads. Mesa's GL driver samples a rectangle
        // texture through one at `auto_lod_bias`
        // (`lower_sampler_lod_bias`).
        let pixel = sampler.kind == Kind::Ss
            && self
                .bindings
                .pixel_samplers
                .contains(&(sampler.value as u32));
        let no_bias = lod_type == "auto_lod" && lod.kind == Kind::Imm && lod.value == 0;
        if !fetch && self.is_cubic(&sampler) {
            if computed.is_some() || computed_sampler.is_some() || pixel {
                return Err(
                    "a bicubic sample of a texture at a computed offset or in texels (G2398)"
                        .into(),
                );
            }
            return self.sample_cubic(ins, slot, s);
        }
        // G1182 (card #3196): the view of such a sample has one level, and its
        // sampler one filter, so whatever asks for a level gets this one.
        let nearest = if fetch
            || computed.is_some()
            || computed_sampler.is_some()
            || sampler.kind != Kind::Ss
            || s.dim == num::DIM_CUBE
            || gather != 0
            || pixel
            || sparse
            || zs.kind != Kind::None
        {
            None
        } else {
            self.nearest_axes(slot, sampler.value as u32, s)
        };
        let level0 = nearest.is_some()
            || auto
                && !fetch
                && gather == 0
                && if pixel {
                    no_bias
                        || (lod_type != "auto_lod" && matches!(lod.kind, Kind::Reg | Kind::Uniform))
                } else {
                    no_bias && !sparse && matches!(self.stage, Stage::Kernel | Stage::Vertex)
                };
        if auto && !fetch && gather == 0 && self.stage != Stage::Fragment && !level0 {
            return Err("an implicit level outside a fragment program".into());
        }
        // In a structured part the gradients of the coordinate were taken
        // where the whole quad runs, and the sample takes them (GR3).
        let grads = match self.hoisted.take() {
            Some(Hoisted::Grad(..)) if level0 => None,
            Some(Hoisted::Grad(dx, dy)) if auto && !fetch && gather == 0 => Some((dx, dy)),
            Some(_) => return Err("derivatives for an instruction that takes none".into()),
            None => None,
        };
        let implicit = auto && grads.is_none() && !level0;
        let class = match (computed, self.bindings.computed) {
            (None, _) => self
                .bindings
                .textures
                .iter()
                .find(|(ts, _)| *ts == slot)
                .map(|(_, c)| *c)
                .ok_or_else(|| format!("no binding for ts{slot}"))?,
            // GZ31z: the class of the textures of the sample's tag.
            (Some(_), super::Computed::Table { .. }) => self.tag_class(self.sample_tag()?),
            // The probe samples nothing: its texel is zero of any class.
            (Some(_), _) => Class::Float,
        };
        if shadow && class != Class::Float {
            return Err("a comparison on an integer texture".into());
        }
        if sparse {
            // Refused by name (GD8): what the Vulkan driver states no
            // sparse residency for (no sparse 3D or multisampled image,
            // GF34), a fetch of a cube (which Mesa does not write), a
            // computed texture, and a comparison, whose place of the code
            // Mesa does not show.
            let why = if computed.is_some() {
                Some("a texture at a computed offset")
            } else if s.ms {
                Some("a multisampled image")
            } else if s.dim == num::DIM_3D {
                Some("a 3D image")
            } else if s.dim == num::DIM_CUBE && fetch {
                Some("a fetch of a cube")
            } else if shadow {
                Some("a comparison")
            } else if ins.modifier("mask") != Some(0xf) {
                Some("a mask other than xyzw")
            } else {
                None
            };
            if let Some(why) = why {
                return Err(format!("the sparse form of a sample of {why}"));
            }
        }
        let mut look: Option<super::residency::Look> = None;

        // The compare and offset operand.
        let (dref, offset_at) = match (zs.kind, zs.size, zs.count) {
            (Kind::None, _, _) => (None, None),
            (Kind::Reg, 32, 1) => (Some(self.word_float(&zs, 0)?), None),
            (Kind::Reg, 16, 1) => (None, Some(0)),
            (Kind::Reg, 16, 3) => (Some(self.word_float(&zs, 0)?), Some(2)),
            _ => return Err("compare/offset operand".into()),
        };
        if shadow != dref.is_some() {
            return Err("a comparison without its reference, or the reverse".into());
        }
        let mut ops = Operands::default();
        // GZ28c: a fetch's computed offset, added to its coordinate.
        let mut fetch_offset = None;
        if let Some(k) = offset_at {
            if s.dim == num::DIM_CUBE {
                return Err("an offset on a cube".into());
            }
            match self.offset(&zs, k, s.comps)? {
                (Some(c), _) => ops.add(num::IMAGE_OPERANDS_CONST_OFFSET, &[c]),
                (None, v) if fetch => fetch_offset = Some(v),
                (None, v) => {
                    // GZ28c: outside a gather `Offset` is the host's
                    // `maintenance8` (the interface says so, and the
                    // renderer refuses the module where the host lacks it).
                    if gather == 0 {
                        self.iface.sample_offsets = true;
                    }
                    self.m.capability(num::CAP_IMAGE_GATHER_EXTENDED);
                    ops.add(num::IMAGE_OPERANDS_OFFSET, &[v]);
                }
            }
        }

        let image_t = Type::Image {
            sampled_type: Box::new(class_type(class)),
            dim: s.dim,
            depth: shadow,
            arrayed: s.arrayed,
            ms: s.ms,
            storage: false,
        };
        // GZ24: the probe puts the key into its set and gives zero; the
        // real draw samples the element of the table that holds the key,
        // and zero where none does (GX16).
        let mut hit = None;
        // The element of the table that a computed sample reads.
        let mut table_index = None;
        // GZ32g: the key and tag of a computed load in the real draw.
        let mut load_key = None;
        // GZ28v: the probe puts the key of a computed sampler into its set
        // too, and gives zero as well.
        if self.bindings.computed == super::Computed::Probe
            && (computed.is_some() || computed_sampler.is_some())
        {
            if let Some(from) = computed {
                let (key, _) = self.tagged_key(from, &texture)?;
                self.probe_key(key);
            }
            if let Some(ss) = computed_sampler {
                let key = self.slot_key(true, ss)?;
                self.probe_key(key);
            }
            let zero = self.zero_texel(class);
            return self.put_texel(&dest, ins.modifier("mask").unwrap_or(0), class, zero);
        }
        let image = match (computed, self.bindings.computed) {
            (None, _) => {
                let var = self.texture(slot, image_t.clone(), class, s)?;
                self.m.emit(op::LOAD, &image_t, &[var])
            }
            (Some(_), super::Computed::Probe) => unreachable!("the probe returned above"),
            (
                Some(from),
                super::Computed::Table {
                    images, samplers, ..
                },
            ) => {
                let (key, tag) = self.tagged_key(from, &texture)?;
                let (index, h) = self.table_lookup(key, images, samplers, false);
                self.count_miss(h, key);
                hit = Some(h);
                table_index = Some(index);
                if image_load {
                    load_key = Some((key, tag));
                }
                self.table_image(&image_t, images, index, tag, class, image_load)?
            }
            (Some(_), super::Computed::Refused) => {
                return Err("a texture at a computed offset, and no probe".into());
            }
        };

        let texel = if fetch {
            // Integer coordinates, then the layer or the sample.
            let mut parts = Vec::new();
            for i in 0..s.comps {
                let mut c = self.read(&coord, i, false).ok_or("coordinate")?;
                // GZ28c: `texelFetchOffset` is the fetch of the coordinate
                // plus the offset, so a computed offset is added to it here
                // rather than taken as `Offset`, which Vulkan allows on a
                // gather only without `maintenance8`.
                if let Some(v) = fetch_offset {
                    let o = if s.comps == 1 {
                        v
                    } else {
                        self.m
                            .emit(op::COMPOSITE_EXTRACT, &int_type(), &[v, u32::from(i)])
                    };
                    let o = self.m.emit(op::BITCAST, &u32_type(), &[o]);
                    c = self.m.emit(op::I_ADD, &u32_type(), &[c, o]);
                }
                parts.push(c);
            }
            let extra = if s.arrayed || s.ms {
                Some(self.read(&coord, s.comps, false).ok_or("coordinate")?)
            } else {
                None
            };
            let mask16 = self.m.constant_u32(0xffff);
            let sixteen = self.m.constant_u32(16);
            if let Some(e) = extra
                && s.arrayed
            {
                let layer = if s.ms {
                    self.m
                        .emit(op::SHIFT_RIGHT_LOGICAL, &u32_type(), &[e, sixteen])
                } else {
                    self.m.emit(op::BITWISE_AND, &u32_type(), &[e, mask16])
                };
                parts.push(layer);
            }
            let n = parts.len() as u16;
            let xy = self
                .m
                .emit(op::COMPOSITE_CONSTRUCT, &vector(u32_type(), n), &parts);
            if s.ms {
                let e = extra.ok_or("sample")?;
                let sample = if s.arrayed {
                    self.m.emit(op::BITWISE_AND, &u32_type(), &[e, mask16])
                } else {
                    e
                };
                ops.add(num::IMAGE_OPERANDS_SAMPLE, &[sample]);
            } else {
                let level = match (lod_type, lod.kind) {
                    ("auto_lod", Kind::Imm) if lod.value == 0 => self.m.constant_u32(0),
                    ("lod_min", Kind::Reg | Kind::Uniform) if lod.count == 1 => {
                        let h = self.half_of(&lod, 0)?;
                        self.m.emit(op::S_CONVERT, &u32_type(), &[h])
                    }
                    _ => return Err(format!("a fetch at {lod_type}")),
                };
                ops.add(num::IMAGE_OPERANDS_LOD, &[level]);
                if sparse {
                    look = Some(super::residency::Look {
                        lod: super::residency::Lod::Level(level),
                        coord: parts[..s.comps as usize].to_vec(),
                        texels: true,
                        layer: s.arrayed.then(|| parts[s.comps as usize]),
                        cube: s.dim == num::DIM_CUBE,
                    });
                }
            }
            let mut words = vec![image, xy];
            words.extend(ops.words());
            self.m.emit(op::IMAGE_FETCH, &vec4(class), &words)
        } else {
            let divided = pixel && s.divided();
            let mut element = None;
            let smp = if sampler.kind == Kind::Reg {
                let (smp, index) = self.heap_sampler(&sampler, s)?;
                element = Some(index);
                smp
            } else if let Some(ss) = computed_sampler {
                // GZ28v: the sampler of the table that holds its key.
                let super::Computed::Table {
                    images, samplers, ..
                } = self.bindings.computed
                else {
                    return Err("a sampler at a computed offset, and no probe".into());
                };
                let key = self.slot_key(true, ss)?;
                let (index, h) = self.table_lookup(key, images, samplers, true);
                self.count_miss(h, key);
                self.iface.table_sampler_other_views |= !s.plain_2d();
                hit = Some(match hit {
                    Some(t) => self.m.emit(op::LOGICAL_AND, &Type::Bool, &[t, h]),
                    None => h,
                });
                self.table_sampler(samplers, index)?
            } else {
                let sampler_var = self.sampler(sampler.value as u32, s, divided, class, shadow)?;
                self.m.emit(op::LOAD, &Type::Sampler, &[sampler_var])
            };
            let si_t = Type::SampledImage(Box::new(image_t));
            let si = self.m.emit(op::SAMPLED_IMAGE, &si_t, &[image, smp]);
            if computed.is_some() || computed_sampler.is_some() {
                self.non_uniform(si);
            }
            // Float coordinates, then the layer as a float.
            if coord.size != 32 {
                return Err("16-bit coordinates of a sample".into());
            }
            let mut parts = Vec::new();
            for i in 0..s.comps {
                let w = self.read(&coord, i, false).ok_or("coordinate")?;
                parts.push(self.m.emit(op::BITCAST, &Type::Float, &[w]));
            }
            if divided {
                if sparse {
                    return Err("the sparse form of a sample at divided coordinates".into());
                }
                // The host filters no integer texture. A gather takes the texels
                // around the place, so it keeps the place.
                let slot = sampler.value as u32;
                let nearest = class != Class::Float || self.bindings.nearest.pixel.contains(&slot);
                self.divide(image, s, nearest && gather == 0, &mut parts);
            }
            if let Some(axes) = &nearest {
                self.at_texel_centre(image, s, axes, &mut parts);
            }
            let mut layer = None;
            if s.arrayed {
                let w = self.read(&coord, s.comps, false).ok_or("layer")?;
                let mask16 = self.m.constant_u32(0xffff);
                let w = self.m.emit(op::BITWISE_AND, &u32_type(), &[w, mask16]);
                layer = Some(w);
                parts.push(self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[w]));
            }
            let floats = parts[..s.comps as usize].to_vec();
            let n = parts.len() as u16;
            let xy = self
                .m
                .emit(op::COMPOSITE_CONSTRUCT, &vector(Type::Float, n), &parts);
            let regs = matches!(lod.kind, Kind::Reg | Kind::Uniform);
            if let Some((dx, dy)) = grads {
                // The implicit level at the gradients the quad gave: a
                // bias b scales them by 2^b, which adds b to the level.
                let scale = match lod_type {
                    "auto_lod" if lod.kind == Kind::Imm && lod.value == 0 => None,
                    "auto_lod_bias" | "auto_lod_bias_min" if regs => {
                        let bias = self.half_float(&lod, 0)?;
                        Some(self.ext(num::GLSL_EXP2, &[bias]))
                    }
                    _ => return Err(format!("the level operand of {lod_type}")),
                };
                let mut vec = |parts: Vec<Id>| {
                    let parts: Vec<Id> = parts
                        .into_iter()
                        .map(|p| match scale {
                            Some(k) => self.m.emit(op::F_MUL, &Type::Float, &[p, k]),
                            None => p,
                        })
                        .collect();
                    self.m.emit(
                        op::COMPOSITE_CONSTRUCT,
                        &vector(Type::Float, s.comps),
                        &parts,
                    )
                };
                let gx = dx.clone();
                let gy = dy.clone();
                let dx = vec(dx);
                let dy = vec(dy);
                ops.add(num::IMAGE_OPERANDS_GRAD, &[dx, dy]);
                let mut min = None;
                if lod_type == "auto_lod_bias_min" {
                    let m = self.half_float(&lod, 1)?;
                    self.m.capability(num::CAP_MIN_LOD);
                    ops.add(num::IMAGE_OPERANDS_MIN_LOD, &[m]);
                    min = Some(m);
                }
                if sparse {
                    // The gradients as the quad gave them, the bias added
                    // to the level.
                    let bias = match scale {
                        Some(_) => Some(self.half_float(&lod, 0)?),
                        None => None,
                    };
                    look = Some(super::residency::Look {
                        lod: super::residency::Lod::Grad(gx, gy, bias, min),
                        coord: floats.clone(),
                        texels: false,
                        layer,
                        cube: s.dim == num::DIM_CUBE,
                    });
                }
            } else {
                use super::residency::Lod;
                // The level of detail of a sparse lookup: the level, or
                // the gradients of an implicit level, here where the
                // program has no control flow (GR3).
                let grads_here = |t: &mut Self, bias: Option<Id>, min: Option<Id>| {
                    let (mut gx, mut gy) = (Vec::new(), Vec::new());
                    for f in &floats {
                        gx.push(t.m.emit(op::DPDX, &Type::Float, &[*f]));
                        gy.push(t.m.emit(op::DPDY, &Type::Float, &[*f]));
                    }
                    Lod::Grad(gx, gy, bias, min)
                };
                let mut lookup_lod = None;
                match lod_type {
                    _ if level0 => {
                        let zero = self.m.constant_f32(0.0);
                        ops.add(num::IMAGE_OPERANDS_LOD, &[zero]);
                        if sparse {
                            lookup_lod = Some(Lod::Float(zero));
                        }
                    }
                    "auto_lod" if lod.kind == Kind::Imm && lod.value == 0 => {
                        if sparse && gather == 0 {
                            lookup_lod = Some(grads_here(self, None, None));
                        }
                    }
                    "auto_lod_bias" | "lod_min" if regs => {
                        let f = self.half_float(&lod, 0)?;
                        let flag = if lod_type == "lod_min" {
                            num::IMAGE_OPERANDS_LOD
                        } else {
                            num::IMAGE_OPERANDS_BIAS
                        };
                        ops.add(flag, &[f]);
                        if sparse {
                            lookup_lod = Some(if lod_type == "lod_min" {
                                Lod::Float(f)
                            } else {
                                grads_here(self, Some(f), None)
                            });
                        }
                    }
                    "auto_lod_bias_min" if regs => {
                        let bias = self.half_float(&lod, 0)?;
                        let min = self.half_float(&lod, 1)?;
                        self.m.capability(num::CAP_MIN_LOD);
                        ops.add(num::IMAGE_OPERANDS_BIAS, &[bias]);
                        ops.add(num::IMAGE_OPERANDS_MIN_LOD, &[min]);
                        if sparse {
                            lookup_lod = Some(grads_here(self, Some(bias), Some(min)));
                        }
                    }
                    "lod_grad" | "lod_grad_min" if lod.kind == Kind::Reg => {
                        let (mut dx, mut dy) = (Vec::new(), Vec::new());
                        for c in 0..s.comps {
                            dx.push(self.word_float(&lod, 4 * c)?);
                            dy.push(self.word_float(&lod, 4 * c + 2)?);
                        }
                        let t = vector(Type::Float, s.comps);
                        let dx = self.m.emit(op::COMPOSITE_CONSTRUCT, &t, &dx);
                        let dy = self.m.emit(op::COMPOSITE_CONSTRUCT, &t, &dy);
                        ops.add(num::IMAGE_OPERANDS_GRAD, &[dx, dy]);
                        let mut min = None;
                        if lod_type == "lod_grad_min" {
                            let m = self.half_float(&lod, 4 * s.comps)?;
                            self.m.capability(num::CAP_MIN_LOD);
                            ops.add(num::IMAGE_OPERANDS_MIN_LOD, &[m]);
                            min = Some(m);
                        }
                        if sparse {
                            let (mut gx, mut gy) = (Vec::new(), Vec::new());
                            for c in 0..s.comps {
                                gx.push(self.word_float(&lod, 4 * c)?);
                                gy.push(self.word_float(&lod, 4 * c + 2)?);
                            }
                            lookup_lod = Some(Lod::Grad(gx, gy, None, min));
                        }
                    }
                    _ => return Err(format!("the level operand of {lod_type}")),
                }
                if sparse {
                    // A gather reads level 0.
                    let lod = match lookup_lod {
                        Some(l) => l,
                        None => Lod::Level(self.m.constant_u32(0)),
                    };
                    look = Some(super::residency::Look {
                        lod,
                        coord: floats.clone(),
                        texels: false,
                        layer,
                        cube: s.dim == num::DIM_CUBE,
                    });
                }
            }
            let mut words = vec![si, xy];
            let (opcode, result) = if gather != 0 {
                if shadow {
                    words.push(dref.ok_or("reference")?);
                    (op::IMAGE_DREF_GATHER, vec4(class))
                } else {
                    // gather_r, _g, _b and _a are 1, 3, 5 and 7.
                    words.push(self.m.constant_u32(gather >> 1));
                    (op::IMAGE_GATHER, vec4(class))
                }
            } else if shadow {
                words.push(dref.ok_or("reference")?);
                let opcode = if implicit {
                    op::IMAGE_SAMPLE_DREF_IMPLICIT_LOD
                } else {
                    op::IMAGE_SAMPLE_DREF_EXPLICIT_LOD
                };
                (opcode, Type::Float)
            } else if implicit {
                (op::IMAGE_SAMPLE_IMPLICIT_LOD, vec4(class))
            } else {
                (op::IMAGE_SAMPLE_EXPLICIT_LOD, vec4(class))
            };
            words.extend(ops.words());
            let r = self.m.emit(opcode, &result, &words);
            if result == Type::Float {
                // One component: put it where a vector's first would be.
                let zero = self.m.constant_f32(0.0);
                self.m.emit(
                    op::COMPOSITE_CONSTRUCT,
                    &vec4(Class::Float),
                    &[r, zero, zero, zero],
                )
            } else {
                match element {
                    // G2470: the element that the register names can be one
                    // whose texels the module takes itself.
                    Some(index)
                        if self.iface.heap_bound && !self.bindings.cubic.bound.is_empty() =>
                    {
                        let why = if !s.plain_2d() {
                            "of a view that is not one 2D image"
                        } else if class != Class::Float {
                            "of integers"
                        } else if gather != 0 || sparse || zs.kind != Kind::None {
                            "with a gather, an offset or a residency code"
                        } else {
                            ""
                        };
                        if !why.is_empty() {
                            return Err(format!(
                                "a sample {why}, through a sampler in a register where a bicubic one is bound (G2470)"
                            ));
                        }
                        let clamp = match table_index {
                            Some(at) => self.cubic_table_clamp(at)?,
                            None => Clamp::Of(self.cubic_range(slot)?),
                        };
                        self.cubic_or(clamp, index, [image, si], &coord, r)?
                    }
                    _ => r,
                }
            }
        };

        let texel = match hit {
            Some(h) => {
                let zero = self.zero_texel(class);
                let b4 = Type::Vector(Box::new(Type::Bool), 4);
                let h4 = self.m.emit(op::COMPOSITE_CONSTRUCT, &b4, &[h, h, h, h]);
                self.m.emit(op::SELECT, &vec4(class), &[h4, texel, zero])
            }
            None => texel,
        };
        // GZ32g (N1 of GZ31t): a load of an image the program writes reads
        // it by address, not the table's copy from before the draw. It is
        // read before the texel is written: the destination may overlap
        // the coordinate.
        let texel = match load_key {
            Some((key, tag)) => self.load_computed_by_address(ins, key, tag, class, texel)?,
            None => texel,
        };
        let mask = ins.modifier("mask").unwrap_or(0);
        if shadow && gather == 0 && mask != 1 {
            return Err("a comparison that writes more than one component".into());
        }
        // The lookup is made before the texel is written: the destination
        // may overlap the coordinate.
        let code = match look {
            Some(look) => Some(self.residency_code(slot, look)?),
            None if sparse => return Err("a sparse form with no lookup".into()),
            None => None,
        };
        self.put_texel(&dest, mask, class, texel)?;
        if let Some(code) = code {
            // The code in the element after the four components.
            self.write(&dest, 4, code).ok_or("dest")?;
        }
        Ok(())
    }

    /// A texel of `class` whose components are all zero.
    pub(super) fn zero_texel(&mut self, class: Class) -> Id {
        let c = match class {
            Class::Float => self.m.constant_f32(0.0),
            Class::Uint => self.m.constant_u32(0),
            Class::Sint => self.m.constant_i32(0),
        };
        self.m.constant_composite(&vec4(class), &[c, c, c, c])
    }

    /// The components of `mask` of a texel of `class` into `dest`, in
    /// order, at the width of `dest`.
    pub(super) fn put_texel(
        &mut self,
        dest: &Operand,
        mask: u32,
        class: Class,
        texel: Id,
    ) -> Result<(), String> {
        if dest.kind != Kind::Reg {
            return Err("a destination not in registers".into());
        }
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
            self.write(dest, element, bits).ok_or("dest")?;
            element += 1;
        }
        Ok(())
    }
}
