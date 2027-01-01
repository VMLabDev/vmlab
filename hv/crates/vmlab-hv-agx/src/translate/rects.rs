//! The rectangles of the window server's draws (G44, G60 and G61, card
//! #2943, GPU YC18, question 19 of the operator), mark TR (HM4): primitive
//! 13 of the VDM's index list, three corners a rectangle. No public source
//! names that number.
//!
//! Counted in a boot of 13.5 (card #2943): in 54 of 54 and in 48 of 48
//! groups of three vertices the first joins the two sides, the second is
//! along x and the third along y from it, and all three have one z and w.
//!
//! The host has no such primitive, so the draw is a list of triangles and
//! [`rectangles`] is the geometry shader that gives each its fourth corner,
//! across from the vertex [`JOINT`] where the two sides meet: each of its
//! values is the sum of the other two vertices' less the joint's, which is
//! what a value that is linear over the rectangle has there. The strip of
//! the four corners has the winding of the three vertices, and its two
//! triangles share the diagonal, so the host's fill rule draws no pixel
//! twice. A flat varying is one vertex's in all four, and so are the layer
//! and the viewport, which are the first vertex's.

use super::general::forms;
use crate::spirv::{Id, Module, Type, num, op};

const MODEL_GEOMETRY: u32 = 3;
const MODE_INVOCATIONS: u32 = 0;
const MODE_TRIANGLES: u32 = 22;
const MODE_OUTPUT_VERTICES: u32 = 26;
const MODE_OUTPUT_TRIANGLE_STRIP: u32 = 29;
const OP_EMIT_VERTEX: u16 = 218;
const OP_END_PRIMITIVE: u16 = 219;
const BUILTIN_POSITION: u32 = 0;
const BUILTIN_LAYER: u32 = 9;
const CAP_MULTI_VIEWPORT: u32 = 57;

/// The vertex of the three where the two sides of the rectangle meet.
pub const JOINT: u32 = 0;

/// What the geometry shader passes through from the vertex shader.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectStage<'a> {
    /// The places (location, component) of its scalar user varyings, and
    /// those among them that the fragment shader reads flat.
    pub varyings: &'a [(u32, u32)],
    pub flat: &'a [(u32, u32)],
    /// The flat varyings take the last vertex, else the first.
    pub provoking_last: bool,
    /// The fragment shader reads `PrimitiveId`.
    pub primitive_id: bool,
    /// The place of the layer and the viewport as one float
    /// ([`super::Interface::layer_varying`]), when the vertex shader
    /// writes them.
    pub layer: Option<(u32, u32)>,
    /// The fragment module is one of the general shader ([`super::general`]), as
    /// [`super::PlaneStage::every_place`]. No plane holds.
    pub every_place: bool,
}

/// The geometry shader of a draw of rectangles (module doc).
pub fn rectangles(stage: &RectStage) -> Vec<u32> {
    let mut m = Module::new();
    m.capability(num::CAP_SHADER);
    m.capability(num::CAP_GEOMETRY);
    let float = Type::Float;
    let v4 = Type::Vector(Box::new(Type::Float), 4);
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
    let position = [(num::DEC_BUILTIN, BUILTIN_POSITION)];
    let mut values: Vec<(Id, Id, Type, bool)> = vec![(
        variable(&mut m, num::SC_INPUT, &three(&v4), &position),
        variable(&mut m, num::SC_OUTPUT, &v4, &position),
        v4,
        false,
    )];
    for place in stage.varyings {
        let mut dec = vec![(num::DEC_LOCATION, place.0)];
        if place.1 != 0 {
            dec.push((num::DEC_COMPONENT, place.1));
        }
        values.push((
            variable(&mut m, num::SC_INPUT, &three(&float), &dec),
            variable(&mut m, num::SC_OUTPUT, &float, &dec),
            float.clone(),
            stage.flat.contains(place),
        ));
    }
    let primitive = stage.primitive_id.then(|| {
        let id = [(num::DEC_BUILTIN, num::BUILTIN_PRIMITIVE_ID)];
        (
            variable(&mut m, num::SC_INPUT, &int, &id),
            variable(&mut m, num::SC_OUTPUT, &int, &id),
        )
    });
    // `Layer` and `ViewportIndex`, each with its value.
    let mut chosen = Vec::new();
    if let Some((location, component)) = stage.layer {
        m.capability(CAP_MULTI_VIEWPORT);
        let mut dec = vec![(num::DEC_LOCATION, location)];
        if component != 0 {
            dec.push((num::DEC_COMPONENT, component));
        }
        let word = variable(&mut m, num::SC_INPUT, &three(&float), &dec);
        let mut out = |m: &mut Module, builtin| {
            variable(m, num::SC_OUTPUT, &int, &[(num::DEC_BUILTIN, builtin)])
        };
        let layer = out(&mut m, BUILTIN_LAYER);
        let viewport = out(&mut m, num::BUILTIN_VIEWPORT_INDEX);
        let ptr = Type::Pointer(num::SC_INPUT, Box::new(float.clone()));
        let (zero, four, fifteen) = (m.constant_i32(0), m.constant_i32(4), m.constant_i32(15));
        let p = m.emit(op::ACCESS_CHAIN, &ptr, &[word, zero]);
        let value = m.emit(op::LOAD, &float, &[p]);
        let value = m.emit(op::CONVERT_F_TO_S, &int, &[value]);
        let high = m.emit(op::SHIFT_RIGHT_ARITHMETIC, &int, &[value, four]);
        let low = m.emit(op::BITWISE_AND, &int, &[value, fifteen]);
        chosen = vec![(layer, high), (viewport, low)];
    }
    if stage.every_place {
        let zero = m.constant_f32(0.0);
        let vector = Type::Vector(Box::new(Type::Float), 4);
        let none = m.constant_composite(&vector, &[zero; 4]);
        let places = (0..forms::INPUTS).map(|n| (n / 4, n % 4));
        for p in places.filter(|p| !stage.varyings.contains(p)) {
            let mut dec = vec![(num::DEC_LOCATION, p.0)];
            if p.1 != 0 {
                dec.push((num::DEC_COMPONENT, p.1));
            }
            chosen.push((variable(&mut m, num::SC_OUTPUT, &float, &dec), zero));
        }
        for n in 0..=forms::PLANES {
            let dec = [(num::DEC_LOCATION, forms::PLANES_BASE + n)];
            chosen.push((variable(&mut m, num::SC_OUTPUT, &vector, &dec), none));
        }
    }
    let (next, last) = ((JOINT + 1) % 3, (JOINT + 2) % 3);
    let provoking = if stage.provoking_last { 2 } else { 0 };
    // Each value at the joint, its two neighbours and the fourth corner.
    let corners: Vec<(Id, [Id; 4])> = values
        .iter()
        .map(|(from, to, t, flat)| {
            let mut at = |vertex: u32| {
                let ptr = Type::Pointer(num::SC_INPUT, Box::new(t.clone()));
                let index = m.constant_i32(vertex as i32);
                let p = m.emit(op::ACCESS_CHAIN, &ptr, &[*from, index]);
                m.emit(op::LOAD, t, &[p])
            };
            if *flat {
                return (*to, [at(provoking); 4]);
            }
            let (joint, a, b) = (at(JOINT), at(next), at(last));
            let sum = m.emit(op::F_ADD, t, &[a, b]);
            let across = m.emit(op::F_SUB, t, &[sum, joint]);
            (*to, [joint, a, b, across])
        })
        .collect();
    for corner in 0..4 {
        for (to, at) in &corners {
            m.emit_void(op::STORE, &[*to, at[corner]]);
        }
        for (to, value) in &chosen {
            m.emit_void(op::STORE, &[*to, *value]);
        }
        if let Some((from, to)) = primitive {
            let id = m.emit(op::LOAD, &int, &[from]);
            m.emit_void(op::STORE, &[to, id]);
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
            vec![MODE_OUTPUT_VERTICES, 4],
            vec![MODE_OUTPUT_TRIANGLE_STRIP],
        ],
    )
}

#[cfg(test)]
#[path = "rects_tests.rs"]
mod tests;
