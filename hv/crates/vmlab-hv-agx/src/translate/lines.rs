//! GZ34a (T8 of GZ33t, K6 of GZ33n): a Bresenham line wider than the
//! host's widest, drawn in parts.
//!
//! Mesa's Vulkan driver states lines up to 16 pixels wide, RADV 8. Vulkan
//! and GL draw a Bresenham line `w` pixels wide as its segment moved by
//! `-(w - 1) / 2` pixels across its minor axis and rasterized one pixel
//! wide, with a run of `w` pixels across the minor axis at each pixel of
//! that line instead of one (the column of an x-major line, the row of a
//! y-major one). A run of `w` is `w / p` runs of `p` side by side, so a
//! line `w` wide is the same pixels as `w / p` lines `p` wide, part `k`
//! moved `k * p + (p - w) / 2` pixels across the minor axis
//! ([`LineParts::offset`]): its run starts where the whole line's run
//! starts, plus `k * p`. The major axis and the ends do not move.
//!
//! [`wide_lines`] is the geometry shader that draws them: one invocation a
//! part (`Invocations`), each copying the line into a viewport of its own
//! ([`LineParts::viewport`]): the draw's viewport moved by the part's
//! offset across the minor axis, which the shader computes from the two
//! ends in window coordinates, the scale of the viewport given as
//! constants. The renderer gives the host the [`LineParts::viewports`]
//! moved viewports, part `k`'s moved along x at `k` and along y at
//! `count + k`. The move is of the viewport's offset, a sum of floats that
//! holds whole and half pixels exactly, so a line's ends land on the
//! same fraction of a pixel in every part as in the whole line; a move of
//! the clip position instead is a product and a quotient, whose rounding
//! moved the end of a line at a pixel's centre off it on lavapipe. The
//! position, the user varyings, the clip distances and the primitive ID
//! pass through.

use crate::spirv::{Id, Module, Type, num, op};

/// `Geometry` of SPIR-V's execution models.
const MODEL_GEOMETRY: u32 = 3;
/// The execution modes of a geometry shader.
const MODE_INVOCATIONS: u32 = 0;
const MODE_INPUT_LINES: u32 = 20;
const MODE_OUTPUT_VERTICES: u32 = 26;
const MODE_OUTPUT_LINE_STRIP: u32 = 28;
const OP_EMIT_VERTEX: u16 = 218;
const OP_END_PRIMITIVE: u16 = 219;
const BUILTIN_POSITION: u32 = 0;
const BUILTIN_CLIP_DISTANCE: u32 = 3;
const BUILTIN_INVOCATION_ID: u32 = 8;
const BUILTIN_VIEWPORT_INDEX: u32 = num::BUILTIN_VIEWPORT_INDEX;
const CAP_CLIP_DISTANCE: u32 = 32;
const CAP_MULTI_VIEWPORT: u32 = 57;

/// How the host draws a draw's Bresenham lines wider than its widest
/// (GZ34a): `width / part` lines `part` pixels wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineParts {
    /// The guest's width, in whole pixels.
    pub width: u32,
    /// The host's width of each part, a divisor of `width`.
    pub part: u32,
    /// Half the width and half the height of the draw's viewport, the
    /// bits of each float: the scale from normalised device coordinates to
    /// pixels.
    pub scale: [u32; 2],
}

impl LineParts {
    /// The parts of a line `width` pixels wide on a host whose widest is
    /// `most`, in a viewport `viewport` (its width and height) pixels, or
    /// `None` where the host draws it whole. The width is rounded to the
    /// nearest whole pixel, as a Bresenham line's is; each part is the
    /// widest divisor of it the host draws, so the parts are as few as
    /// the host allows and none overlaps another.
    pub fn of(width: f32, most: f32, viewport: (f32, f32)) -> Option<LineParts> {
        if width <= most {
            return None;
        }
        let width = (width + 0.5).floor().max(1.0) as u32;
        let most = (most.floor() as u32).max(1);
        let part = (1..=most.min(width))
            .rev()
            .find(|p| width.is_multiple_of(*p))
            .unwrap_or(1);
        Some(LineParts {
            width,
            part,
            scale: [
                (viewport.0.abs() / 2.0).to_bits(),
                (viewport.1.abs() / 2.0).to_bits(),
            ],
        })
    }

    /// The number of parts.
    pub fn count(&self) -> u32 {
        self.width / self.part
    }

    /// The move of part `k` across the minor axis, in pixels: its run of
    /// `part` pixels starts `k * part` past the start of the whole line's.
    pub fn offset(&self, k: u32) -> f32 {
        (k * self.part) as f32 + (self.part as f32 - self.width as f32) / 2.0
    }

    /// The viewports the host takes for the parts: twice [`count`], the
    /// parts of a y-major line and then those of an x-major one.
    ///
    /// [`count`]: LineParts::count
    pub fn viewports(&self) -> u32 {
        2 * self.count()
    }

    /// The move (x, y) of the draw's viewport `at` of the
    /// [`LineParts::viewports`]: along x by part `at`'s offset, or along y
    /// by part `at - count`'s.
    pub fn viewport(&self, at: u32) -> (f32, f32) {
        let n = self.count();
        if at < n {
            (self.offset(at), 0.0)
        } else {
            (0.0, self.offset(at - n))
        }
    }
}

/// What the geometry shader passes through from the vertex shader: the
/// places (location, component) of its scalar user varyings, the size of
/// its `ClipDistance` (0 for none), and whether the fragment shader reads
/// `PrimitiveId`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineStage<'a> {
    pub varyings: &'a [(u32, u32)],
    pub clip_distances: u32,
    pub primitive_id: bool,
}

/// The geometry shader of [`LineParts`] `parts` behind a vertex shader of
/// `stage` (module doc).
pub fn wide_lines(stage: &LineStage, parts: &LineParts) -> Vec<u32> {
    let mut m = Module::new();
    m.capability(num::CAP_SHADER);
    m.capability(num::CAP_GEOMETRY);
    let float = Type::Float;
    let v4 = Type::Vector(Box::new(Type::Float), 4);
    let int = Type::Int {
        width: 32,
        signed: true,
    };
    let two = |t: &Type| Type::Array(Box::new(t.clone()), 2);
    let mut interface = Vec::new();
    let mut builtin = |m: &mut Module, storage: u32, t: &Type, b: u32| {
        let v = m.variable(storage, t);
        m.decorate(v, num::DEC_BUILTIN, &[b]);
        interface.push(v);
        v
    };
    let pos_in = builtin(&mut m, num::SC_INPUT, &two(&v4), BUILTIN_POSITION);
    let pos_out = builtin(&mut m, num::SC_OUTPUT, &v4, BUILTIN_POSITION);
    let invocation = builtin(&mut m, num::SC_INPUT, &int, BUILTIN_INVOCATION_ID);
    m.capability(CAP_MULTI_VIEWPORT);
    let viewport = builtin(&mut m, num::SC_OUTPUT, &int, BUILTIN_VIEWPORT_INDEX);
    let clip_t = Type::Array(Box::new(Type::Float), stage.clip_distances);
    let clip = (stage.clip_distances != 0).then(|| {
        m.capability(CAP_CLIP_DISTANCE);
        (
            builtin(&mut m, num::SC_INPUT, &two(&clip_t), BUILTIN_CLIP_DISTANCE),
            builtin(&mut m, num::SC_OUTPUT, &clip_t, BUILTIN_CLIP_DISTANCE),
        )
    });
    let primitive = stage.primitive_id.then(|| {
        (
            builtin(&mut m, num::SC_INPUT, &int, num::BUILTIN_PRIMITIVE_ID),
            builtin(&mut m, num::SC_OUTPUT, &int, num::BUILTIN_PRIMITIVE_ID),
        )
    });
    let mut varyings: Vec<(Id, Id)> = Vec::new();
    for &(location, component) in stage.varyings {
        let mut place = |m: &mut Module, storage: u32, t: &Type| {
            let v = m.variable(storage, t);
            m.decorate(v, num::DEC_LOCATION, &[location]);
            if component != 0 {
                m.decorate(v, num::DEC_COMPONENT, &[component]);
            }
            interface.push(v);
            v
        };
        let i = place(&mut m, num::SC_INPUT, &two(&float));
        let o = place(&mut m, num::SC_OUTPUT, &float);
        varyings.push((i, o));
    }
    let glsl = m.glsl();
    let element = |m: &mut Module, var: Id, t: &Type, at: u32| {
        let ptr = Type::Pointer(num::SC_INPUT, Box::new(t.clone()));
        let at = m.constant_i32(at as i32);
        let p = m.emit(op::ACCESS_CHAIN, &ptr, &[var, at]);
        m.emit(op::LOAD, t, &[p])
    };
    // The two ends, their window coordinates less the viewport's offset,
    // and the major axis: x-major where |dx| >= |dy| (Vulkan's x-major
    // segments have a slope in [-1, 1]).
    let scale = [
        f32::from_bits(parts.scale[0]),
        f32::from_bits(parts.scale[1]),
    ];
    let ends = [
        element(&mut m, pos_in, &v4, 0),
        element(&mut m, pos_in, &v4, 1),
    ];
    let mut window = [[0; 2]; 2];
    for (end, p) in ends.iter().enumerate() {
        let w = m.emit(op::COMPOSITE_EXTRACT, &float, &[*p, 3]);
        for axis in 0..2 {
            let c = m.emit(op::COMPOSITE_EXTRACT, &float, &[*p, axis as u32]);
            let ndc = m.emit(op::F_DIV, &float, &[c, w]);
            let s = m.constant_f32(scale[axis]);
            window[end][axis] = m.emit(op::F_MUL, &float, &[ndc, s]);
        }
    }
    let mut delta = [0; 2];
    for (axis, d) in delta.iter_mut().enumerate() {
        let diff = m.emit(op::F_SUB, &float, &[window[1][axis], window[0][axis]]);
        *d = m.emit(op::EXT_INST, &float, &[glsl, num::GLSL_FABS, diff]);
    }
    let x_major = m.emit(
        op::F_ORD_GREATER_THAN_EQUAL,
        &Type::Bool,
        &[delta[0], delta[1]],
    );
    // This invocation's part, in the viewport that moves it across the
    // minor axis: y for an x-major line and x for a y-major one.
    let k = m.emit(op::LOAD, &int, &[invocation]);
    let count = m.constant_i32(parts.count() as i32);
    let zero = m.constant_i32(0);
    let past = m.emit(op::SELECT, &int, &[x_major, count, zero]);
    let at = m.emit(op::I_ADD, &int, &[k, past]);
    for (end, p) in ends.iter().enumerate() {
        m.emit_void(op::STORE, &[viewport, at]);
        m.emit_void(op::STORE, &[pos_out, *p]);
        for &(i, o) in &varyings {
            let v = element(&mut m, i, &float, end as u32);
            m.emit_void(op::STORE, &[o, v]);
        }
        if let Some((i, o)) = clip {
            let v = element(&mut m, i, &clip_t, end as u32);
            m.emit_void(op::STORE, &[o, v]);
        }
        if let Some((i, o)) = primitive {
            let v = m.emit(op::LOAD, &int, &[i]);
            m.emit_void(op::STORE, &[o, v]);
        }
        m.emit_void(OP_EMIT_VERTEX, &[]);
    }
    m.emit_void(OP_END_PRIMITIVE, &[]);
    m.finish(
        MODEL_GEOMETRY,
        &interface,
        &[
            vec![MODE_INVOCATIONS, parts.count()],
            vec![MODE_INPUT_LINES],
            vec![MODE_OUTPUT_VERTICES, 2],
            vec![MODE_OUTPUT_LINE_STRIP],
        ],
    )
}

#[cfg(test)]
#[path = "lines_tests.rs"]
mod tests;
