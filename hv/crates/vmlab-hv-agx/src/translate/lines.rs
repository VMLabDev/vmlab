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
//!
//! [`general_lines`] (card #3864) is the one of a line that the host draws whole
//! with the general shader ([`super::general`]): it passes the line through and
//! gives the fragment module the inputs that the vertex shader does not write.
//!
//! GZ34d: the parts move by whole pixels where the width allows
//! ([`LineParts::of`]), since a host that takes a line's ends on its own
//! centre decides them on another fraction after a half-pixel move. A draw
//! of several viewports draws the parts in its first, where every line of
//! a vertex shader that picks none lands; one whose vertex shader picks
//! the viewport and the layer draws them in each of its viewports
//! ([`LineParts::views`]), the shader reading the two from the float the
//! vertex shader writes at the UVS place of their word
//! ([`LineStage::layer`]), taking that viewport's scale for the major
//! axis, and writing `Layer` and the viewport of the part in that view.

use super::general::forms;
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
const BUILTIN_LAYER: u32 = 9;
const CAP_CLIP_DISTANCE: u32 = 32;
const CAP_MULTI_VIEWPORT: u32 = 57;

/// The most viewports of a draw the parts are drawn in (GZ34d), the
/// guest's 16.
pub const MAX_LINE_VIEWS: usize = 16;

/// How the host draws a draw's Bresenham lines wider than its widest
/// (GZ34a): `width / part` lines `part` pixels wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineParts {
    /// The guest's width, in whole pixels.
    pub width: u32,
    /// The host's width of each part, a divisor of `width`.
    pub part: u32,
    /// GZ34d: the draw's viewports the parts are drawn in: 1, its first,
    /// unless its vertex shader picks one, then each of the draw's.
    pub views: u32,
    /// Half the width and half the height of each of those viewports, the
    /// bits of each float: the scale from normalised device coordinates to
    /// pixels. Those past `views` are 0.
    pub scales: [[u32; 2]; MAX_LINE_VIEWS],
}

impl LineParts {
    /// The parts of a line `width` pixels wide on a host whose widest is
    /// `most`, in a viewport `viewport` (its width and height) pixels, or
    /// `None` where the host draws it whole. The width is rounded to the
    /// nearest whole pixel, as a Bresenham line's is; each part is the
    /// widest divisor of it the host draws whose parts move by whole
    /// pixels, so the parts are as few as that allows and none overlaps
    /// another.
    ///
    /// GZ34d (N2 of #2268): a part moves `(part - width) / 2` plus whole
    /// parts, a half pixel where the width is even and the part odd (6 in
    /// parts of 3 at -1.5 and 1.5). A host that takes a line's ends by the
    /// diamond-exit rule on the line's own centre, as lavapipe does for
    /// every width, decides the end of a part moved by a half pixel on
    /// another fraction across the minor axis than the whole line's, and
    /// gains or loses the end pixel there. A move by whole pixels keeps
    /// every fraction, so an even width takes even parts (6 on a widest of
    /// 4 is three parts of 2, 10 on 8 five of 2); a part of a half-pixel
    /// move is left only where no even part fits.
    ///
    /// `viewports` are the width and height of each viewport the parts
    /// are drawn in (GZ34d), at most [`MAX_LINE_VIEWS`] of them taken.
    pub fn of(width: f32, most: f32, viewports: &[(f32, f32)]) -> Option<LineParts> {
        if width <= most {
            return None;
        }
        let width = (width + 0.5).floor().max(1.0) as u32;
        let most = (most.floor() as u32).max(1);
        let divisors = || {
            (1..=most.min(width))
                .rev()
                .filter(|p| width.is_multiple_of(*p))
        };
        let part = divisors()
            .find(|p| (width - p).is_multiple_of(2))
            .or_else(|| divisors().next())
            .unwrap_or(1);
        let mut scales = [[0; 2]; MAX_LINE_VIEWS];
        for (s, v) in scales.iter_mut().zip(viewports) {
            *s = [(v.0.abs() / 2.0).to_bits(), (v.1.abs() / 2.0).to_bits()];
        }
        Some(LineParts {
            width,
            part,
            views: viewports.len().clamp(1, MAX_LINE_VIEWS) as u32,
            scales,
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

    /// The viewports the host takes for the parts: for each of the
    /// [`views`], twice [`count`], the parts of a y-major line and then
    /// those of an x-major one.
    ///
    /// [`count`]: LineParts::count
    /// [`views`]: LineParts::views
    pub fn viewports(&self) -> u32 {
        2 * self.count() * self.views
    }

    /// The draw's viewport whose move viewport `at` of the
    /// [`LineParts::viewports`] is, and the move (x, y): along x by part
    /// `k`'s offset at `k`, or along y by part `k - count`'s, `k` counted
    /// from the first of that viewport's.
    pub fn viewport(&self, at: u32) -> (u32, (f32, f32)) {
        let n = self.count();
        let (view, at) = (at / (2 * n), at % (2 * n));
        if at < n {
            (view, (self.offset(at), 0.0))
        } else {
            (view, (0.0, self.offset(at - n)))
        }
    }
}

/// What the geometry shader passes through from the vertex shader: the
/// places (location, component) of its scalar user varyings, the size of
/// its `ClipDistance` (0 for none), and whether the fragment shader reads
/// `PrimitiveId`; and (GZ34d) the place where a vertex shader that writes
/// the layer and the viewport writes them again as one float,
/// `layer * 16 + viewport` ([`super::Interface::layer_varying`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineStage<'a> {
    pub varyings: &'a [(u32, u32)],
    pub clip_distances: u32,
    pub primitive_id: bool,
    pub layer: Option<(u32, u32)>,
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
    // GZ34d: `Layer` out, and the layer and viewport float in.
    let layer_out = stage
        .layer
        .map(|_| builtin(&mut m, num::SC_OUTPUT, &int, BUILTIN_LAYER));
    let layer_vars = stage
        .layer
        .zip(layer_out)
        .map(|((location, component), o)| {
            let i = m.variable(num::SC_INPUT, &two(&float));
            m.decorate(i, num::DEC_LOCATION, &[location]);
            if component != 0 {
                m.decorate(i, num::DEC_COMPONENT, &[component]);
            }
            interface.push(i);
            (i, o)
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
    // GZ34d: the layer and the viewport the vertex shader picks, from
    // the first vertex, a viewport past the draw's count being its first
    // (GZ28l); else viewport 0.
    let zero = m.constant_i32(0);
    let (layer, view) = match (stage.layer, layer_vars) {
        (Some(_), Some((i, _))) => {
            let word = element(&mut m, i, &float, 0);
            let word = m.emit(op::CONVERT_F_TO_S, &int, &[word]);
            let fifteen = m.constant_i32(15);
            let four = m.constant_i32(4);
            let view = m.emit(op::BITWISE_AND, &int, &[word, fifteen]);
            let layer = m.emit(op::SHIFT_RIGHT_ARITHMETIC, &int, &[word, four]);
            let views = m.constant_i32(parts.views as i32);
            let inside = m.emit(op::S_LESS_THAN, &Type::Bool, &[view, views]);
            let view = m.emit(op::SELECT, &int, &[inside, view, zero]);
            (Some(layer), view)
        }
        _ => (None, zero),
    };
    // The scale of that viewport: a constant for each of the views.
    let mut scale = [0; 2];
    for (axis, s) in scale.iter_mut().enumerate() {
        *s = m.constant_f32(f32::from_bits(parts.scales[0][axis]));
        for at in 1..parts.views {
            let this = m.constant_f32(f32::from_bits(parts.scales[at as usize][axis]));
            let atc = m.constant_i32(at as i32);
            let hit = m.emit(op::I_EQUAL, &Type::Bool, &[view, atc]);
            *s = m.emit(op::SELECT, &float, &[hit, this, *s]);
        }
    }
    // The two ends, their window coordinates less the viewport's offset,
    // and the major axis: x-major where |dx| >= |dy| (Vulkan's x-major
    // segments have a slope in [-1, 1]).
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
            window[end][axis] = m.emit(op::F_MUL, &float, &[ndc, scale[axis]]);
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
    // minor axis: y for an x-major line and x for a y-major one, among
    // the moves of its view.
    let k = m.emit(op::LOAD, &int, &[invocation]);
    let count = m.constant_i32(parts.count() as i32);
    let past = m.emit(op::SELECT, &int, &[x_major, count, zero]);
    let at = m.emit(op::I_ADD, &int, &[k, past]);
    let stride = m.constant_i32(2 * parts.count() as i32);
    let first = m.emit(op::I_MUL, &int, &[view, stride]);
    let at = m.emit(op::I_ADD, &int, &[at, first]);
    for (end, p) in ends.iter().enumerate() {
        m.emit_void(op::STORE, &[viewport, at]);
        if let (Some(value), Some((_, o))) = (layer, layer_vars) {
            m.emit_void(op::STORE, &[o, value]);
        }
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

/// The geometry shader of a draw of lines with the general shader (card #3864),
/// behind a vertex shader that writes the scalars at the places `varyings`.
///
/// The host weighs a varying of a line by its two ends, as it does without this
/// shader for a translated module. A line has no plane ([`super::planes`]), so no
/// varying of its program names one, and the planes here are only 0 so that each
/// input of the module has a value. So is a place that the vertex shader does not
/// write.
pub fn general_lines(varyings: &[(u32, u32)]) -> Vec<u32> {
    let mut m = Module::new();
    m.capability(num::CAP_SHADER);
    m.capability(num::CAP_GEOMETRY);
    let float = Type::Float;
    let v4 = Type::Vector(Box::new(Type::Float), 4);
    let mut interface = Vec::new();
    let mut variable = |m: &mut Module, storage: u32, t: &Type, dec: &[(u32, u32)]| {
        let v = m.variable(storage, t);
        for &(d, value) in dec {
            m.decorate(v, d, &[value]);
        }
        interface.push(v);
        v
    };
    let two = |t: &Type| Type::Array(Box::new(t.clone()), 2);
    let position = [(num::DEC_BUILTIN, BUILTIN_POSITION)];
    let mut through = vec![(
        variable(&mut m, num::SC_INPUT, &two(&v4), &position),
        variable(&mut m, num::SC_OUTPUT, &v4, &position),
        v4.clone(),
    )];
    let zero = m.constant_f32(0.0);
    let none = m.constant_composite(&v4, &[zero; 4]);
    let mut whole = Vec::new();
    for n in 0..forms::INPUTS {
        let (location, component) = (n / 4, n % 4);
        let mut dec = vec![(num::DEC_LOCATION, location)];
        if component != 0 {
            dec.push((num::DEC_COMPONENT, component));
        }
        let out = variable(&mut m, num::SC_OUTPUT, &float, &dec);
        if varyings.contains(&(location, component)) {
            let from = variable(&mut m, num::SC_INPUT, &two(&float), &dec);
            through.push((from, out, float.clone()));
        } else {
            whole.push((out, zero));
        }
    }
    for n in 0..=forms::PLANES {
        let dec = [(num::DEC_LOCATION, forms::PLANES_BASE + n)];
        whole.push((variable(&mut m, num::SC_OUTPUT, &v4, &dec), none));
    }
    for end in 0..2 {
        for (from, to, t) in &through {
            let ptr = Type::Pointer(num::SC_INPUT, Box::new(t.clone()));
            let at = m.constant_i32(end);
            let p = m.emit(op::ACCESS_CHAIN, &ptr, &[*from, at]);
            let value = m.emit(op::LOAD, t, &[p]);
            m.emit_void(op::STORE, &[*to, value]);
        }
        for (to, value) in &whole {
            m.emit_void(op::STORE, &[*to, *value]);
        }
        m.emit_void(OP_EMIT_VERTEX, &[]);
    }
    m.emit_void(OP_END_PRIMITIVE, &[]);
    m.finish(
        MODEL_GEOMETRY,
        &interface,
        &[
            vec![MODE_INVOCATIONS, 1],
            vec![MODE_INPUT_LINES],
            vec![MODE_OUTPUT_VERTICES, 2],
            vec![MODE_OUTPUT_LINE_STRIP],
        ],
    )
}

#[cfg(test)]
#[path = "lines_tests.rs"]
pub(super) mod tests;
