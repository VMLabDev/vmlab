//! The varyings of a flat triangle as the M1 interpolates them (G1180 and
//! G1004, card #3183), mark TR: measured on a real M1 with the scenes
//! `tie_*` of `hv/scripts/macos-m1-pictures`.
//!
//! The M1 has a plane for each component, and its value at a pixel is
//! `A x + B y + C`, `x` and `y` the pixel's centre in its tile of 32 by 32:
//!
//! - `A` and `B` are the slopes over the triangle, whose corners are at
//!   whole 1/256 pixels (the nearest, a half up). G2564 (card #3640): the
//!   M1 rounds the reciprocal of the area to 25 bits, and the slope is the
//!   nearest float of its product with the exact numerator. Of 6144 slopes of
//!   quads of 2 to 2001 pixels, measured on a real M1, 90 % are that float
//!   and the others are the next one. The slope divided exactly is right in
//!   86 %, and wrong for a quad of 250 by 175, where it put a sample on the
//!   border of two texels into the wrong one at three pixels of four.
//! - `C` is the value at the tile's origin, `v + A (X - vx) + B (Y - vy)` as
//!   the nearest float, `v` the value at the corner `(vx, vy)` that is the
//!   topmost, and of those the leftmost. G2564: here `A` and `B` are the
//!   products before their rounding. With that all 1586 coordinates of the
//!   rows and columns of four quads are those of the M1 to the last bit.
//! - The sum is made once and rounded toward zero.
//!
//! What matters is that a slope that is 0 leaves its axis out: the two
//! triangles of a quad give one value at a pixel, whatever its row. The host
//! weighs the three corners instead, and rounds in each triangle and each
//! row another way. Where a picture is sampled on the border of two texels,
//! which a picture scrolled by half a pixel is at every pixel, that chose
//! the one texel here and its neighbour there, along the diagonal of the
//! quad.
//!
//! [`flat_triangles`] is the geometry shader that finds the planes, once a
//! triangle, and passes the rest through. The fragment module takes them
//! ([`Planes`]) beside the host's own varyings, and keeps the host's in a
//! triangle whose corners differ in w, or that has no area.

use super::Tx;
use super::frag::CfBinding;
use super::general::forms;
use crate::spirv::{Id, Module, Type, num, op, u32_type};

const MODEL_GEOMETRY: u32 = 3;
const MODE_INVOCATIONS: u32 = 0;
const MODE_TRIANGLES: u32 = 22;
const MODE_OUTPUT_VERTICES: u32 = 26;
const MODE_OUTPUT_TRIANGLE_STRIP: u32 = 29;
const OP_EMIT_VERTEX: u16 = 218;
const OP_END_PRIMITIVE: u16 = 219;
const OP_F_CONVERT: u16 = op::F_CONVERT;
const BUILTIN_POSITION: u32 = 0;
const BUILTIN_CLIP_DISTANCE: u32 = 3;
const CAP_FLOAT64: u32 = 10;
const CAP_CLIP_DISTANCE: u32 = 32;
const CAP_MULTI_VIEWPORT: u32 = 57;
const SC_PUSH_CONSTANT: u32 = 9;

/// Where the push constants of a draw hold its viewport for the geometry
/// shader, after those of its other stages: half its width and height, and
/// its centre, four floats in pixels. Four zeros keep the host's varyings.
pub const PUSH_VIEWPORT: u32 = super::STEPS_PUSH_BYTES;
/// The bytes of the push constants of such a draw.
pub const PLANES_PUSH_BYTES: u32 = PUSH_VIEWPORT + 16;
/// Where a draw with the general shader ([`super::general`]) has the varying of
/// each plane, a byte for each: its number in [`forms`], and
/// [`forms::INPUTS`] for a plane that the draw does not have
/// ([`PlaneStage::by_draw`]).
pub const PUSH_PLANES: u32 = PLANES_PUSH_BYTES;
/// The bytes of the push constants of such a draw.
pub const GENERAL_PUSH_BYTES: u32 = forms::PUSH_BYTES;
const _: () = assert!(PUSH_PLANES + forms::PLANES.next_multiple_of(16) == forms::PUSH_VERTICES);

/// The components that every host of Vulkan passes from a geometry shader to
/// a fragment shader. A varying whose plane does not fit is the host's.
const ROOM: u32 = 64;

/// The planes a fragment module reads, each four floats that are flat over
/// the triangle.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Planes {
    /// The location of the reference corner: its x and y in pixels, and 1
    /// where the planes hold, else 0.
    pub base: u32,
    /// The varyings (location, component) that the locations after `base`
    /// have the plane of: `A`, `B`, the value at the reference corner, and what
    /// the two floats leave of the slopes ([`left_of`]).
    pub of: Vec<(u32, u32)>,
}

/// What the geometry shader passes through from the vertex shader, and the
/// planes it adds.
#[derive(Clone, Copy, Debug)]
pub struct PlaneStage<'a> {
    /// The places (location, component) of its scalar user varyings.
    pub varyings: &'a [(u32, u32)],
    pub planes: &'a Planes,
    /// The size of its `ClipDistance`, 0 for none.
    pub clip_distances: u32,
    /// The fragment shader reads `PrimitiveId`.
    pub primitive_id: bool,
    /// The place of the layer and the viewport as one float
    /// ([`super::Interface::layer_varying`]).
    pub layer: Option<(u32, u32)>,
    /// The fragment module is one of the general shader ([`super::general`]),
    /// which declares every place of [`forms`](super::general::forms): one that the
    /// draw does not have is 0.
    pub every_place: bool,
    /// The planes are those that the draw says at [`PUSH_PLANES`], so that one
    /// module serves every program (card #3851). It goes with `every_place`.
    pub by_draw: bool,
    /// The host has 64-bit floats (`shaderFloat64`). Without them no plane
    /// holds, and the fragment shader keeps the host's varyings.
    pub wide: bool,
}

/// Whether a module whose planes start at the location `base` has no room for one
/// more beside the `planes` that it has.
pub(super) fn is_full(base: u32, planes: usize) -> bool {
    (base + 2 + planes as u32) * 4 > ROOM
}

fn v4() -> Type {
    Type::Vector(Box::new(Type::Float), 4)
}

/// The geometry shader of the planes (module doc).
pub fn flat_triangles(stage: &PlaneStage) -> Vec<u32> {
    let mut m = Module::new();
    m.capability(num::CAP_SHADER);
    m.capability(num::CAP_GEOMETRY);
    let float = Type::Float;
    let int = Type::Int {
        width: 32,
        signed: true,
    };
    let three = |t: &Type| Type::Array(Box::new(t.clone()), 3);
    let mut interface = Vec::new();
    let mut variable = |m: &mut Module, storage: u32, t: &Type, dec: &[(u32, u32)]| {
        let v = m.variable(storage, t);
        for &(d, value) in dec {
            m.decorate(v, d, &[value]);
        }
        interface.push(v);
        v
    };
    let place = |(location, component): (u32, u32)| {
        let mut dec = vec![(num::DEC_LOCATION, location)];
        if component != 0 {
            dec.push((num::DEC_COMPONENT, component));
        }
        dec
    };
    let builtin = |b: u32| [(num::DEC_BUILTIN, b)];

    let push = (stage.by_draw).then(|| push_floats(&mut m, GENERAL_PUSH_BYTES / 4));

    // What passes through, a value for each vertex.
    let mut through = vec![(
        variable(
            &mut m,
            num::SC_INPUT,
            &three(&v4()),
            &builtin(BUILTIN_POSITION),
        ),
        variable(&mut m, num::SC_OUTPUT, &v4(), &builtin(BUILTIN_POSITION)),
        v4(),
    )];
    let position = through[0].0;
    for p in stage.varyings {
        through.push((
            variable(&mut m, num::SC_INPUT, &three(&float), &place(*p)),
            variable(&mut m, num::SC_OUTPUT, &float, &place(*p)),
            float.clone(),
        ));
    }
    if stage.clip_distances != 0 {
        m.capability(CAP_CLIP_DISTANCE);
        let t = Type::Array(Box::new(Type::Float), stage.clip_distances);
        let clip = builtin(BUILTIN_CLIP_DISTANCE);
        through.push((
            variable(&mut m, num::SC_INPUT, &three(&t), &clip),
            variable(&mut m, num::SC_OUTPUT, &t, &clip),
            t,
        ));
    }
    let element = |m: &mut Module, var: Id, t: &Type, vertex: usize| {
        let ptr = Type::Pointer(num::SC_INPUT, Box::new(t.clone()));
        let at = m.constant_i32(vertex as i32);
        let p = m.emit(op::ACCESS_CHAIN, &ptr, &[var, at]);
        m.emit(op::LOAD, t, &[p])
    };

    // What is one value in the triangle: the variable and the value.
    let mut whole = Vec::new();
    if stage.primitive_id {
        let id = builtin(num::BUILTIN_PRIMITIVE_ID);
        let from = variable(&mut m, num::SC_INPUT, &int, &id);
        let to = variable(&mut m, num::SC_OUTPUT, &int, &id);
        whole.push((to, m.emit(op::LOAD, &int, &[from])));
    }
    if let Some(p) = stage.layer {
        m.capability(CAP_MULTI_VIEWPORT);
        let word = variable(&mut m, num::SC_INPUT, &three(&float), &place(p));
        let layer = builtin(num::BUILTIN_LAYER);
        let layer = variable(&mut m, num::SC_OUTPUT, &int, &layer);
        let viewport = builtin(num::BUILTIN_VIEWPORT_INDEX);
        let viewport = variable(&mut m, num::SC_OUTPUT, &int, &viewport);
        let value = element(&mut m, word, &float, 0);
        let value = m.emit(op::CONVERT_F_TO_S, &int, &[value]);
        let (four, fifteen) = (m.constant_i32(4), m.constant_i32(15));
        let high = m.emit(op::SHIFT_RIGHT_ARITHMETIC, &int, &[value, four]);
        let low = m.emit(op::BITWISE_AND, &int, &[value, fifteen]);
        whole.extend([(layer, high), (viewport, low)]);
    }

    let sources = push.map(|push| values_by_draw(&mut m, stage.varyings, &through, push));
    let base = place((stage.planes.base, 0));
    let mut outs = vec![variable(&mut m, num::SC_OUTPUT, &v4(), &base)];
    let mut varyings = Vec::new();
    // The draw says them itself.
    let known = stage.planes.of.iter().filter(|_| !stage.by_draw);
    for (n, from) in known.enumerate() {
        let out = place((stage.planes.base + 1 + n as u32, 0));
        outs.push(variable(&mut m, num::SC_OUTPUT, &v4(), &out));
        // `None` for a varying that the vertex shader does not write.
        let k = stage.varyings.iter().position(|p| p == from);
        varyings.push(k.map(|k| [0, 1, 2].map(|v| element(&mut m, through[1 + k].0, &float, v))));
    }
    if let Some(sources) = sources {
        for (n, values) in sources.into_iter().enumerate() {
            let out = place((stage.planes.base + 1 + n as u32, 0));
            outs.push(variable(&mut m, num::SC_OUTPUT, &v4(), &out));
            varyings.push(Some(values));
        }
    }
    let corners = [0, 1, 2].map(|v| element(&mut m, position, &v4(), v));
    if stage.wide {
        whole.extend(
            outs.into_iter()
                .zip(planes(&mut m, corners, &varyings, push)),
        );
    } else {
        let zero = m.constant_f32(0.0);
        let none = m.constant_composite(&v4(), &[zero; 4]);
        whole.extend(outs.into_iter().map(|out| (out, none)));
    }

    if stage.every_place {
        let zero = m.constant_f32(0.0);
        let none = m.constant_composite(&v4(), &[zero; 4]);
        let given = |p: &(u32, u32)| stage.varyings.contains(p);
        for p in (0..forms::INPUTS)
            .map(|n| (n / 4, n % 4))
            .filter(|p| !given(p))
        {
            whole.push((variable(&mut m, num::SC_OUTPUT, &float, &place(p)), zero));
        }
        let there = match stage.by_draw {
            true => forms::PLANES,
            false => stage.planes.of.len() as u32,
        };
        for n in there..forms::PLANES {
            let out = place((stage.planes.base + 1 + n, 0));
            whole.push((variable(&mut m, num::SC_OUTPUT, &v4(), &out), none));
        }
    }

    for vertex in 0..3 {
        for (from, to, t) in &through {
            let v = element(&mut m, *from, t, vertex);
            m.emit_void(op::STORE, &[*to, v]);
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
            vec![MODE_TRIANGLES],
            vec![MODE_OUTPUT_VERTICES, 3],
            vec![MODE_OUTPUT_TRIANGLE_STRIP],
        ],
    )
}

/// The push constants, as so many floats.
fn push_floats(m: &mut Module, words: u32) -> Id {
    m.variable(
        SC_PUSH_CONSTANT,
        &Type::Block(Box::new(Type::Array(Box::new(Type::Float), words))),
    )
}

/// The three values of the varying of each plane, which the draw names at
/// [`PUSH_PLANES`]. `through` has the position and then the varyings at `places`.
fn values_by_draw(
    m: &mut Module,
    places: &[(u32, u32)],
    through: &[(Id, Id, Type)],
    push: Id,
) -> Vec<[Id; 3]> {
    let (float, u32t) = (Type::Float, u32_type());
    let private = |t: &Type| Type::Pointer(num::SC_PRIVATE, Box::new(t.clone()));
    // Each varying by its number, and a zero behind them.
    let all = Type::Array(Box::new(float.clone()), forms::INPUTS + 1);
    let zero = m.constant_f32(0.0);
    let kept = [0, 1, 2].map(|vertex| {
        let var = m.variable(num::SC_PRIVATE, &all);
        for n in 0..=forms::INPUTS {
            let from = places.iter().position(|p| 4 * p.0 + p.1 == n);
            let value = match from {
                Some(k) => {
                    let ptr = Type::Pointer(num::SC_INPUT, Box::new(float.clone()));
                    let at = m.constant_i32(vertex);
                    let p = m.emit(op::ACCESS_CHAIN, &ptr, &[through[1 + k].0, at]);
                    m.emit(op::LOAD, &float, &[p])
                }
                None => zero,
            };
            let at = m.constant_u32(n);
            let p = m.emit(op::ACCESS_CHAIN, &private(&float), &[var, at]);
            m.emit_void(op::STORE, &[p, value]);
        }
        var
    });
    let words: Vec<Id> = (0..forms::PLANES.div_ceil(4))
        .map(|n| {
            let ptr = Type::Pointer(SC_PUSH_CONSTANT, Box::new(float.clone()));
            let (block, at) = (
                m.constant_i32(0),
                m.constant_i32((PUSH_PLANES / 4 + n) as i32),
            );
            let p = m.emit(op::ACCESS_CHAIN, &ptr, &[push, block, at]);
            let v = m.emit(op::LOAD, &float, &[p]);
            m.emit(op::BITCAST, &u32t, &[v])
        })
        .collect();
    let (low, last) = (m.constant_u32(255), m.constant_u32(forms::INPUTS));
    (0..forms::PLANES)
        .map(|n| {
            let by = m.constant_u32(8 * (n % 4));
            let word = words[n as usize / 4];
            let v = m.emit(op::SHIFT_RIGHT_LOGICAL, &u32t, &[word, by]);
            let v = m.emit(op::BITWISE_AND, &u32t, &[v, low]);
            let inside = m.emit(op::U_LESS_THAN, &Type::Bool, &[v, last]);
            let at = m.emit(op::SELECT, &u32t, &[inside, v, last]);
            kept.map(|var| {
                let p = m.emit(op::ACCESS_CHAIN, &private(&float), &[var, at]);
                m.emit(op::LOAD, &float, &[p])
            })
        })
        .collect()
}

/// The outputs of the planes: the reference corner of the triangle whose
/// clip positions are `clip`, and the plane of each of the `varyings`, given
/// as its three values. `push` is the push constants,
/// when the module has them already.
fn planes(
    m: &mut Module,
    clip: [Id; 3],
    varyings: &[Option<[Id; 3]>],
    push: Option<Id>,
) -> Vec<Id> {
    m.capability(CAP_FLOAT64);
    let (float, double, bool_t) = (Type::Float, Type::Double, Type::Bool);
    let int = Type::Int {
        width: 32,
        signed: true,
    };
    // The corners in pixels, in steps of 1/256.
    let glsl = m.glsl();
    let push = push.unwrap_or_else(|| push_floats(m, PLANES_PUSH_BYTES / 4));
    let mut viewport = |at: u32| {
        let ptr = Type::Pointer(SC_PUSH_CONSTANT, Box::new(Type::Float));
        let (zero, at) = (m.constant_i32(0), m.constant_i32(at as i32));
        let p = m.emit(op::ACCESS_CHAIN, &ptr, &[push, zero, at]);
        let v = m.emit(op::LOAD, &Type::Float, &[p]);
        m.emit(OP_F_CONVERT, &Type::Double, &[v])
    };
    let scale = [0, 1].map(|axis| viewport(PUSH_VIEWPORT / 4 + axis));
    let centre = [2, 3].map(|axis| viewport(PUSH_VIEWPORT / 4 + axis));
    let steps = m.constant_f64(256.0);
    let half = m.constant_f64(0.5);
    let far = m.constant_f64(32768.0);
    let mut holds = m.constant_bool(true);
    let mut corners = [[0; 2]; 3];
    let mut ws = [0; 3];
    for (vertex, corner) in corners.iter_mut().enumerate() {
        let p = clip[vertex];
        ws[vertex] = m.emit(op::COMPOSITE_EXTRACT, &float, &[p, 3]);
        let w = m.emit(OP_F_CONVERT, &double, &[ws[vertex]]);
        for (axis, at) in corner.iter_mut().enumerate() {
            let c = m.emit(op::COMPOSITE_EXTRACT, &float, &[p, axis as u32]);
            let c = m.emit(OP_F_CONVERT, &double, &[c]);
            let c = m.emit(op::F_DIV, &double, &[c, w]);
            let c = m.emit(op::F_MUL, &double, &[c, scale[axis]]);
            let c = m.emit(op::F_ADD, &double, &[c, centre[axis]]);
            let c = m.emit(op::F_MUL, &double, &[c, steps]);
            let c = m.emit(op::F_ADD, &double, &[c, half]);
            let c = m.emit(op::EXT_INST, &double, &[glsl, num::GLSL_FLOOR, c]);
            *at = m.emit(op::F_DIV, &double, &[c, steps]);
            // A place past this does not fit the float of the fragment
            // module's sums. Neither a NaN is below it.
            let size = m.emit(op::EXT_INST, &double, &[glsl, num::GLSL_FABS, *at]);
            let near = m.emit(op::F_ORD_LESS_THAN, &bool_t, &[size, far]);
            holds = m.emit(op::LOGICAL_AND, &bool_t, &[holds, near]);
        }
    }
    let zero = m.constant_f32(0.0);
    let ahead = m.emit(op::F_ORD_GREATER_THAN, &bool_t, &[ws[0], zero]);
    let one_w = [1, 2].map(|v| m.emit(op::F_ORD_EQUAL, &bool_t, &[ws[0], ws[v]]));
    for is in [ahead, one_w[0], one_w[1]] {
        holds = m.emit(op::LOGICAL_AND, &bool_t, &[holds, is]);
    }

    // The sides from corner 0, and twice the area.
    let mut side =
        |v: usize, axis: usize| m.emit(op::F_SUB, &double, &[corners[v][axis], corners[0][axis]]);
    let (x1, y1, x2, y2) = (side(1, 0), side(1, 1), side(2, 0), side(2, 1));
    let cross = |m: &mut Module, a: Id, b: Id, c: Id, d: Id| {
        let ab = m.emit(op::F_MUL, &Type::Double, &[a, b]);
        let cd = m.emit(op::F_MUL, &Type::Double, &[c, d]);
        m.emit(op::F_SUB, &Type::Double, &[ab, cd])
    };
    let area = cross(m, x1, y2, x2, y1);
    let nothing = m.constant_f64(0.0);
    let some = m.emit(op::F_ORD_NOT_EQUAL, &bool_t, &[area, nothing]);
    // G2564: the reciprocal in 25 bits.
    let one = m.constant_f64(1.0);
    let whole = m.emit(op::F_DIV, &double, &[one, area]);
    let reciprocal = to_bits(m, whole, 25);
    holds = m.emit(op::LOGICAL_AND, &bool_t, &[holds, some]);

    // The reference corner: the topmost, and of those the leftmost.
    let index = m.constant_i32(0);
    let (mut best, mut at) = (corners[0], index);
    for v in [1, 2] {
        let above = m.emit(op::F_ORD_LESS_THAN, &bool_t, &[corners[v][1], best[1]]);
        let level = m.emit(op::F_ORD_EQUAL, &bool_t, &[corners[v][1], best[1]]);
        let left = m.emit(op::F_ORD_LESS_THAN, &bool_t, &[corners[v][0], best[0]]);
        let left = m.emit(op::LOGICAL_AND, &bool_t, &[level, left]);
        let take = m.emit(op::LOGICAL_OR, &bool_t, &[above, left]);
        for axis in 0..2 {
            best[axis] = m.emit(op::SELECT, &double, &[take, corners[v][axis], best[axis]]);
        }
        let this = m.constant_i32(v as i32);
        at = m.emit(op::SELECT, &int, &[take, this, at]);
    }
    let best = best.map(|c| m.emit(OP_F_CONVERT, &float, &[c]));
    let one = m.constant_f32(1.0);
    let flag = m.emit(op::SELECT, &float, &[holds, one, zero]);
    let value = m.emit(
        op::COMPOSITE_CONSTRUCT,
        &v4(),
        &[best[0], best[1], flag, zero],
    );
    let mut out = vec![value];

    for values in varyings {
        let Some(values) = values else {
            out.push(m.constant_composite(&v4(), &[zero; 4]));
            continue;
        };
        let wide = values.map(|v| m.emit(OP_F_CONVERT, &double, &[v]));
        let [d1, d2] = [1, 2].map(|v| m.emit(op::F_SUB, &double, &[wide[v], wide[0]]));
        let a = cross(m, d1, y2, d2, y1);
        let b = cross(m, d2, x1, d1, x2);
        let slopes = [a, b].map(|s| m.emit(op::F_MUL, &double, &[s, reciprocal]));
        // As doubles: a compiler may take the conversion to a float and back
        // for nothing.
        let near = slopes.map(|s| to_bits(m, s, 24));
        let rest = left_of(m, slopes, near);
        let [a, b] = near.map(|s| m.emit(OP_F_CONVERT, &float, &[s]));
        let mut v = values[0];
        for (n, value) in values.iter().enumerate().skip(1) {
            let this = m.constant_i32(n as i32);
            let is = m.emit(op::I_EQUAL, &bool_t, &[at, this]);
            v = m.emit(op::SELECT, &float, &[is, *value, v]);
        }
        let value = m.emit(op::COMPOSITE_CONSTRUCT, &v4(), &[a, b, v, rest]);
        out.push(value);
    }
    out
}

/// The double `x` rounded to the nearest value of `bits` bits, by Dekker's
/// splitting.
fn to_bits(m: &mut Module, x: Id, bits: u32) -> Id {
    let split = m.constant_f64(f64::from((1u32 << (53 - bits)) + 1));
    let wide = m.emit(op::F_MUL, &Type::Double, &[x, split]);
    let low = m.emit(op::F_SUB, &Type::Double, &[wide, x]);
    let near = m.emit(op::F_SUB, &Type::Double, &[wide, low]);
    for id in [wide, low, near] {
        m.decorate(id, num::DEC_NO_CONTRACTION, &[]);
    }
    near
}

/// What the values `near` leave of the `slopes`, for the start of a plane in a
/// tile, in one float that [`Tx::left_of_slopes`] takes apart. Each part is a
/// half float: 2 and the rest in steps of 2^-24 of the slope, so that the float
/// is no NaN and no denormal. A slope that is 0 or too small has no rest.
fn left_of(m: &mut Module, slopes: [Id; 2], near: [Id; 2]) -> Id {
    let (float, double) = (Type::Float, Type::Double);
    let steps = m.constant_f64(f64::from(1 << 24));
    let (zero, one, two) = (
        m.constant_f32(0.0),
        m.constant_f32(1.0),
        m.constant_f32(2.0),
    );
    let glsl = m.glsl();
    let parts = [0, 1].map(|n| {
        let left = m.emit(op::F_SUB, &double, &[slopes[n], near[n]]);
        m.decorate(left, num::DEC_NO_CONTRACTION, &[]);
        let left = m.emit(op::F_DIV, &double, &[left, near[n]]);
        let left = m.emit(op::F_MUL, &double, &[left, steps]);
        let left = m.emit(OP_F_CONVERT, &float, &[left]);
        // Neither a NaN is under it.
        let size = m.emit(op::EXT_INST, &float, &[glsl, num::GLSL_FABS, left]);
        let holds = m.emit(op::F_ORD_LESS_THAN_EQUAL, &Type::Bool, &[size, one]);
        let left = m.emit(op::SELECT, &float, &[holds, left, zero]);
        m.emit(op::F_ADD, &float, &[left, two])
    });
    let v2 = Type::Vector(Box::new(Type::Float), 2);
    let pair = m.emit(op::COMPOSITE_CONSTRUCT, &v2, &parts);
    let word = m.emit(
        op::EXT_INST,
        &u32_type(),
        &[glsl, num::GLSL_PACK_HALF_2X16, pair],
    );
    m.emit(op::BITCAST, &Type::Float, &[word])
}

impl Tx<'_> {
    /// The value of component `i` of binding `b` at the pixel's centre: by
    /// its plane where the triangle has one, else `host`, the host's.
    pub(super) fn plane_value(&mut self, b: CfBinding, i: u32, host: Id) -> Id {
        let known = self.bindings.uvs_varyings && self.bindings.uvs_outputs != 0;
        if !self.bindings.planes || !known || self.bindings.samples > 1 || !b.smooth {
            return host;
        }
        let from = self.place(b, i);
        // After every location that the vertex shader can write.
        let used = self.bindings.uvs_outputs + self.bindings.uvs_halves.map_or(0, |h| h.count());
        let base = match &self.bindings.places {
            Some(places) => places.end(),
            None => used.div_ceil(4),
        };
        let mut planes = self.iface.planes.take().unwrap_or(Planes {
            base,
            of: Vec::new(),
        });
        let n = match planes.of.iter().position(|p| *p == from) {
            Some(n) => n,
            None if is_full(base, planes.of.len()) => {
                self.iface.planes = (!planes.of.is_empty()).then_some(planes);
                return host;
            }
            None => {
                planes.of.push(from);
                planes.of.len() - 1
            }
        };
        self.iface.planes = Some(planes);
        let [vx, vy, flag, _] = self.plane_input(base);
        let [a, b, v, left] = self.plane_input(base + 1 + n as u32);

        // The tile's origin from the reference corner, and the pixel's
        // centre in the tile: both are exact.
        let tile = self.m.constant_f32(32.0);
        let glsl = self.m.glsl();
        let mut from_corner = [0; 2];
        let mut inside = [0; 2];
        for (axis, corner) in [vx, vy].into_iter().enumerate() {
            let at = self.frag_coord_component(axis as u32);
            let t = self.exact(op::F_DIV, &[at, tile]);
            let t = self
                .m
                .emit(op::EXT_INST, &Type::Float, &[glsl, num::GLSL_FLOOR, t]);
            let t = self.exact(op::F_MUL, &[t, tile]);
            from_corner[axis] = self.exact(op::F_SUB, &[t, corner]);
            inside[axis] = self.exact(op::F_SUB, &[at, t]);
        }
        let mut terms = Vec::new();
        let left = self.left_of_slopes(left, [a, b]);
        for ((slope, left), d) in [a, b].into_iter().zip(left).zip(from_corner) {
            terms.extend(self.product(slope, d));
            terms.push(self.exact(op::F_MUL, &[left, d]));
        }
        let (c, rest) = self.sum(v, &terms);
        let c = self.exact(op::F_ADD, &[c, rest]);
        let mut terms = Vec::new();
        for (slope, d) in [a, b].into_iter().zip(inside) {
            terms.extend(self.product(slope, d));
        }
        let (sum, rest) = self.sum(c, &terms);
        let (sum, rest) = self.two_sum(sum, rest);
        // Toward zero: a step back where the nearest float is past the sum.
        let zero = self.m.constant_f32(0.0);
        let mut past = [0; 2];
        for (k, [s, r]) in [
            [op::F_ORD_GREATER_THAN, op::F_ORD_LESS_THAN],
            [op::F_ORD_LESS_THAN, op::F_ORD_GREATER_THAN],
        ]
        .into_iter()
        .enumerate()
        {
            let s = self.m.emit(s, &Type::Bool, &[sum, zero]);
            let r = self.m.emit(r, &Type::Bool, &[rest, zero]);
            past[k] = self.m.emit(op::LOGICAL_AND, &Type::Bool, &[s, r]);
        }
        let past = self.m.emit(op::LOGICAL_OR, &Type::Bool, &past);
        let bits = self.m.emit(op::BITCAST, &u32_type(), &[sum]);
        let one = self.m.constant_u32(1);
        let back = self.m.emit(op::I_SUB, &u32_type(), &[bits, one]);
        let bits = self.m.emit(op::SELECT, &u32_type(), &[past, back, bits]);
        let value = self.m.emit(op::BITCAST, &Type::Float, &[bits]);
        let holds = self.m.emit(op::F_ORD_NOT_EQUAL, &Type::Bool, &[flag, zero]);
        self.m.emit(op::SELECT, &Type::Float, &[holds, value, host])
    }

    /// What the floats `near` leave of two slopes, out of the float of
    /// [`left_of`].
    fn left_of_slopes(&mut self, packed: Id, near: [Id; 2]) -> [Id; 2] {
        let glsl = self.m.glsl();
        let v2 = Type::Vector(Box::new(Type::Float), 2);
        let word = self.m.emit(op::BITCAST, &u32_type(), &[packed]);
        let pair = self
            .m
            .emit(op::EXT_INST, &v2, &[glsl, num::GLSL_UNPACK_HALF_2X16, word]);
        let two = self.m.constant_f32(2.0);
        let step = self.m.constant_f32(1.0 / (1 << 24) as f32);
        [0, 1].map(|n| {
            let part = self.m.emit(op::COMPOSITE_EXTRACT, &Type::Float, &[pair, n]);
            let part = self.exact(op::F_SUB, &[part, two]);
            let part = self.exact(op::F_MUL, &[part, step]);
            self.exact(op::F_MUL, &[part, near[n as usize]])
        })
    }

    /// The four floats of the flat input at `location`.
    fn plane_input(&mut self, location: u32) -> [Id; 4] {
        let var = match self.fs.planes.get(&location) {
            Some(v) => *v,
            None => {
                let v = self.m.variable(num::SC_INPUT, &v4());
                self.m.decorate(v, num::DEC_LOCATION, &[location]);
                self.m.decorate(v, num::DEC_FLAT, &[]);
                self.interface.push(v);
                self.fs.planes.insert(location, v);
                v
            }
        };
        let value = self.m.emit(op::LOAD, &v4(), &[var]);
        [0, 1, 2, 3].map(|c| {
            self.m
                .emit(op::COMPOSITE_EXTRACT, &Type::Float, &[value, c])
        })
    }

    /// An operation on floats that the host rounds once and fuses with no
    /// other.
    pub(super) fn exact(&mut self, opcode: u16, operands: &[Id]) -> Id {
        let v = self.m.emit(opcode, &Type::Float, operands);
        self.m.decorate(v, num::DEC_NO_CONTRACTION, &[]);
        v
    }

    /// `a` as two floats of 12 bits each, whose sum it is.
    fn split(&mut self, a: Id) -> [Id; 2] {
        let bits = self.m.emit(op::BITCAST, &u32_type(), &[a]);
        let mask = self.m.constant_u32(!0xfff);
        let high = self.m.emit(op::BITWISE_AND, &u32_type(), &[bits, mask]);
        let high = self.m.emit(op::BITCAST, &Type::Float, &[high]);
        [high, self.exact(op::F_SUB, &[a, high])]
    }

    /// `a * b` as four floats, whose sum it is, the largest first.
    fn product(&mut self, a: Id, b: Id) -> [Id; 4] {
        let ([ah, al], [bh, bl]) = (self.split(a), self.split(b));
        [[ah, bh], [ah, bl], [al, bh], [al, bl]].map(|p| self.exact(op::F_MUL, &p))
    }

    /// `a + b` as the nearest float and what is left (Knuth's sum).
    fn two_sum(&mut self, a: Id, b: Id) -> (Id, Id) {
        let s = self.exact(op::F_ADD, &[a, b]);
        let bb = self.exact(op::F_SUB, &[s, a]);
        let aa = self.exact(op::F_SUB, &[s, bb]);
        let da = self.exact(op::F_SUB, &[a, aa]);
        let db = self.exact(op::F_SUB, &[b, bb]);
        (s, self.exact(op::F_ADD, &[da, db]))
    }

    /// `first` and the `terms` as a float and what is left.
    fn sum(&mut self, first: Id, terms: &[Id]) -> (Id, Id) {
        let mut sum = first;
        let mut rest = self.m.constant_f32(0.0);
        for t in terms {
            let (s, left) = self.two_sum(sum, *t);
            sum = s;
            rest = self.exact(op::F_ADD, &[rest, left]);
        }
        (sum, rest)
    }
}

#[cfg(test)]
#[path = "planes_tests.rs"]
mod tests;
