//! Tests of the models GZ30b adds to slice 4 (`frag.rs`): an iterator
//! whose coefficient register is named by a register (F3 of GZ30, a
//! varying array read at an index the program computes), and the point
//! coordinate as coefficient source 2 (F4). The programs are encoded from
//! the corpus of `tests/vary.rs`: `iter r0_r1_r2_r3, cf0` with the
//! register form of its coefficient source; and the main part of the
//! fragment shader of `indexing.varying_array.vec4_static_write_dynamic_read`
//! as Mesa's GL driver wrote it in the guest (GZ30b, `b1976` on helios).
//! GZ30e adds `ldcf` whose coefficient register is named by a register,
//! the primitive ID (coefficient source 3) and the point coordinate of a
//! draw that is not of points.

use crate::exec::{self, Env, InputAt, POINT_SIDE, PRIMITIVE_ID};
use crate::program::from_parts;
use crate::spirv::{num, op};
use crate::translate::{
    Bindings, CfBinding, PointCoord, SLOT_POINT_COORD, SLOT_PRIMITIVE_ID, Stage, translate,
};

/// `mov r4, u10`.
const MOV_R4: &str = "7e1194098000";
/// `iter r0_r1_r2_r3, r4l`: the coefficient register is the one whose
/// number `r4l` holds (bit 23 of the source).
const ITER_R4L: &str = "2181880000000000";
/// `iter r0_r1_r2_r3, cf0`.
const ITER_CF0: &str = "2181000000000000";
/// `ldcf r0_r1_r2, r4l` (GZ30e): the coefficient register is the one
/// whose number `r4l` holds (bit 23 of the source).
const LDCF_R4L: &str = "a181884000000000";
/// `ldcf r0_r1_r2, cfN` for N from 0 to 5.
const LDCF_CF: [&str; 6] = [
    "a181004000000000",
    "a181014000000000",
    "a181024000000000",
    "a181034000000000",
    "a181044000000000",
    "a181054000000000",
];
/// `pixwait 12, 0`, `st_tile r0_r1_r2_r3, 0, 255, 0, i32, xyzw`, `stop`.
const STORE: &str = "480c000009010002f0fc00038800";

const VAR0: u32 = 32;

/// The main part of the GL driver's fragment shader of
/// `varying_array.vec4_static_write_dynamic_read`: the sum of four
/// elements of `varying vec4 v[4]`, each read by `iterproj` at the
/// coefficient register `1 + 4 * u`, for the uniforms `u12`, `u13`, `u11`
/// and `u10` that its preamble loaded, in halves.
const VARYING_ARRAY: &[&str] = &[
    "0e00018059001000", // iadd r0l, 1, u12.sx, lsl 2
    "6180800000000000", // iter r0l_r0h_r1l_r1h, r0l, cf0
    "0e0801a059001000", // iadd r2l, 1, u13.sx, lsl 2
    "6188840000000000", // iter r2l_r2h_r3l_r3h, r2l, cf0
    "a680c0400c00",     // hadd $r0l, ^r0l, ^r2l
    "a682c1500c00",
    "a684c2600c00",
    "a686c3700c00",
    "0e08016059001000", // iadd r2l, 1, u11.sx, lsl 2
    "6188840000000000",
    "a680c0400c00",
    "a682c1500c00",
    "a684c2600c00",
    "a686c3700c00",
    "0e08014059001000", // iadd r2l, 1, u10.sx, lsl 2
    "6188840000000000",
    "2690c4000c00", // hadd r4l, ^r2l, ^r0l
    "2692c5100c00",
    "2694c6200c00",
    "2696c7300c00",
    "480c0000",         // pixwait 12, 0
    "09100004f0fc0003", // st_tile r4l_r4h_r5l_r5h, 0, 255, 0, u8norm, xyzw
    "8800",
];

fn hex(parts: &[&str]) -> Vec<u8> {
    let s: String = parts.concat();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn linear(cf_base: u32, slot: u32, count: u32) -> CfBinding {
    CfBinding {
        cf_base,
        slot,
        offset: 0,
        count,
        smooth: true,
        perspective: false,
    }
}

fn bindings(varyings: Vec<CfBinding>) -> Bindings {
    Bindings {
        tile: vec![(0, 0)],
        samples: 1,
        varyings,
        ..Bindings::default()
    }
}

/// Whether `spirv` decorates a variable with the built-in `builtin`.
fn declares_builtin(spirv: &[u32], builtin: u32) -> bool {
    let mut at = 5;
    while at < spirv.len() {
        let count = (spirv[at] >> 16) as usize;
        let opcode = (spirv[at] & 0xffff) as u16;
        if opcode == op::DECORATE
            && count == 4
            && spirv[at + 2] == num::DEC_BUILTIN
            && spirv[at + 3] == builtin
        {
            return true;
        }
        at += count.max(1);
    }
    false
}

/// Every input: apart for each location and component, and a plane in
/// the pixel.
fn input(q: &InputAt) -> f32 {
    1.0 + 10.0 * q.location as f32 + q.component as f32 + 0.25 * q.frag_coord[0]
}

/// The colour the module stores at the pixel `(x, y)` with the uniform
/// `u10` (word 10).
fn run(b: &Bindings, main: &[&str], u10: u32, x: u32, y: u32) -> [f32; 4] {
    run_with(b, main, &[u10], x, y)
}

/// The same with the uniforms from `u10` on.
fn run_with(b: &Bindings, main: &[&str], from_u10: &[u32], x: u32, y: u32) -> [f32; 4] {
    let program = from_parts(&hex(main), None).unwrap();
    let t = translate(&program, Stage::Fragment, b).unwrap();
    let mut words = [0; 16];
    words[10..10 + from_u10.len()].copy_from_slice(from_u10);
    let none = |_, _, _, _| [0u32; 4];
    let env = Env {
        frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.5, 1.0],
        sample_id: 0,
        invocation: [x, y, 0],
        uniforms: &words,
        fetch: &none,
        read: &none,
        inputs: &input,
        sample: &exec::no_samples,
        vertex: [0; 2],
        push: &[],
        memory: &exec::no_memory,
    };
    let e = exec::run(&t.spirv, &env).unwrap();
    e.outputs[&0].map(f32::from_bits)
}

#[test]
fn an_iterator_reads_the_coefficient_register_whose_number_a_register_holds() {
    // A varying array of three vec4 in the registers 0 to 11, as Mesa
    // binds `v[3]` of `VAR0` to `VAR2`.
    let b = bindings(vec![
        linear(0, VAR0, 4),
        linear(4, VAR0 + 1, 4),
        linear(8, VAR0 + 2, 4),
    ]);
    for (x, y) in [(0, 0), (5, 3), (31, 17)] {
        let fx = 0.25 * (x as f32 + 0.5);
        for element in 0..3u32 {
            let got = run(&b, &[MOV_R4, ITER_R4L, STORE], 4 * element, x, y);
            let want = [0, 1, 2, 3].map(|c| 1.0 + 10.0 * element as f32 + c as f32 + fx);
            assert_eq!(got, want, "element {element} at ({x}, {y})");
        }
        // From the middle of an element: the four registers after it.
        let got = run(&b, &[MOV_R4, ITER_R4L, STORE], 6, x, y);
        assert_eq!(got, [13.0 + fx, 14.0 + fx, 21.0 + fx, 22.0 + fx]);
        // Past the array: a register no binding has reads 0.
        let got = run(&b, &[MOV_R4, ITER_R4L, STORE], 10, x, y);
        assert_eq!(got, [23.0 + fx, 24.0 + fx, 0.0, 0.0]);
    }
}

#[test]
fn the_gl_drivers_varying_array_read_at_uniform_indices_sums_the_elements_named() {
    // The position's w in cf0, `v[0]` to `v[3]` perspective after it.
    let mut varyings = vec![CfBinding {
        cf_base: 0,
        slot: crate::translate::SLOT_POS,
        offset: 3,
        count: 1,
        smooth: true,
        perspective: false,
    }];
    for e in 0..4 {
        varyings.push(CfBinding {
            perspective: true,
            ..linear(1 + 4 * e, VAR0 + e, 4)
        });
    }
    let b = bindings(varyings);
    for picks in [[0, 1, 2, 3], [3, 3, 0, 1], [2, 0, 0, 2]] {
        // u10 to u13.
        let got = run_with(&b, VARYING_ARRAY, &picks, 0, 0);
        let sum: u32 = picks.iter().sum();
        let want = [0, 1, 2, 3].map(|c| 4.0 * (1.125 + c as f32) + 10.0 * sum as f32);
        assert_eq!(got, want, "{picks:?}");
    }
}

/// GZ28y: `indexing.varying_array.float_*_dynamic_read` of dEQP-VK. The
/// vertex shader writes `float v[4]` one component an element, so its UVS
/// is the position and UVS indices 4 to 7 (`agx_assign_uvs`); Mesa binds
/// the fragment shader's array read at a computed index four registers an
/// element (`agx_link_varyings_vs_fs`), element `e` from UVS index `4 + e`,
/// so the last three registers of the last element are past the UVS. They
/// read 0 and have no input of the host, and every element the program
/// names reads what the vertex shader wrote for it.
#[test]
fn registers_bound_past_the_vertex_shaders_uvs_read_zero_and_have_no_input() {
    let b = Bindings {
        uvs_varyings: true,
        uvs_outputs: 8,
        ..bindings((0..4).map(|e| linear(4 * e, 4 + e, 4)).collect())
    };
    let program = from_parts(&hex(&[MOV_R4, ITER_R4L, STORE]), None).unwrap();
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    let places: Vec<(u32, u32)> = t
        .interface
        .inputs
        .iter()
        .map(|i| (i.location, i.component))
        .collect();
    assert_eq!(places.len(), 4, "{places:?}");
    assert!(places.iter().all(|&(l, c)| l == 1 && c < 4), "{places:?}");
    for (x, y) in [(0, 0), (9, 4)] {
        let fx = 0.25 * (x as f32 + 0.5);
        for e in 0..4u32 {
            let got = run(&b, &[MOV_R4, ITER_R4L, STORE], 4 * e, x, y);
            let want = [0, 1, 2, 3].map(|c| {
                let uvs = 4 + e + c;
                if uvs < 8 {
                    1.0 + 10.0 * (uvs / 4) as f32 + (uvs % 4) as f32 + fx
                } else {
                    0.0
                }
            });
            assert_eq!(got, want, "element {e} at ({x}, {y})");
        }
    }
}

#[test]
fn an_iterator_named_by_a_register_with_no_register_it_can_read_is_refused() {
    // A perspective binding is not read by `iter`, only by `iterproj`.
    let mut b = bindings(vec![linear(0, VAR0, 4)]);
    b.varyings[0].perspective = true;
    let program = from_parts(&hex(&[MOV_R4, ITER_R4L, STORE]), None).unwrap();
    let e = translate(&program, Stage::Fragment, &b).unwrap_err();
    assert!(e.why.contains("none bound"), "{e}");
}

#[test]
fn the_point_coordinate_is_point_coord_with_zero_and_one_after_it() {
    // A texture coordinate that `sprite_coord_enable` replaces: four
    // components of coefficient source 2.
    let mut b = bindings(vec![linear(0, SLOT_POINT_COORD, 4)]);
    for origin in [PointCoord::UpperLeft, PointCoord::LowerLeft] {
        let lower_left = origin == PointCoord::LowerLeft;
        b.point_coord = origin;
        let program = from_parts(&hex(&[ITER_CF0, STORE]), None).unwrap();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        // No input of a location: nothing for the vertex stage to write.
        assert!(t.interface.inputs.is_empty());
        for (x, y) in [(0, 0), (5, 3), (31, 17), (63, 63)] {
            let got = run(&b, &[ITER_CF0, STORE], 0, x, y);
            let u = (x as f32 + 0.5) / POINT_SIDE;
            let v = (y as f32 + 0.5) / POINT_SIDE;
            let v = if lower_left { 1.0 - v } else { v };
            assert_eq!(got, [u, v, 0.0, 1.0], "({x}, {y}), lower left {lower_left}");
        }
    }
}

/// GZ30e (L6 of GZ30b): in a draw that is not of points the point
/// coordinate is `(0, 0, 0, 1)`, and the module reads no `PointCoord`,
/// which the host leaves undefined outside a point; by `iter` and by
/// `ldcf` alike.
#[test]
fn the_point_coordinate_of_a_draw_that_is_not_of_points_reads_no_point_coord() {
    let b = bindings(vec![linear(0, SLOT_POINT_COORD, 4)]);
    assert_eq!(b.point_coord, PointCoord::NotPoints);
    for main in [&[ITER_CF0, STORE][..], &[LDCF_CF[1], STORE][..]] {
        let program = from_parts(&hex(main), None).unwrap();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        assert!(!declares_builtin(&t.spirv, num::BUILTIN_POINT_COORD));
    }
    for (x, y) in [(0, 0), (5, 3), (31, 17)] {
        assert_eq!(run(&b, &[ITER_CF0, STORE], 0, x, y), [0.0, 0.0, 0.0, 1.0]);
        // The plane of component 1 is 0 everywhere.
        let got = run(&b, &[LDCF_CF[1], STORE], 0, x, y);
        assert_eq!(&got[..3], &[0.0; 3], "({x}, {y})");
    }
    // In a draw of points the same program reads it.
    let points = Bindings {
        point_coord: PointCoord::UpperLeft,
        ..b
    };
    let program = from_parts(&hex(&[ITER_CF0, STORE]), None).unwrap();
    let t = translate(&program, Stage::Fragment, &points).unwrap();
    assert!(declares_builtin(&t.spirv, num::BUILTIN_POINT_COORD));
}

/// The bindings of the `ldcf` tests: a flat vec2, a linear vec2 and a
/// perspective scalar.
fn ldcf_bindings() -> Bindings {
    bindings(vec![
        CfBinding {
            smooth: false,
            ..linear(0, VAR0, 2)
        },
        linear(2, VAR0 + 1, 2),
        CfBinding {
            perspective: true,
            ..linear(4, VAR0 + 2, 1)
        },
    ])
}

/// GZ30e (L5 of GZ30b): `ldcf` whose coefficient register is named by a
/// register reads the coefficients of the bound register whose number the
/// register holds, the same as `ldcf` of that number; a number that names
/// none reads 0.
#[test]
fn an_ldcf_reads_the_coefficient_register_whose_number_a_register_holds() {
    let b = ldcf_bindings();
    for (x, y) in [(0, 0), (5, 3), (31, 17), (40, 33)] {
        for cf in 0..5u32 {
            let by_number = run(&b, &[LDCF_CF[cf as usize], STORE], 0, x, y);
            let by_register = run(&b, &[MOV_R4, LDCF_R4L, STORE], cf, x, y);
            assert_eq!(by_register, by_number, "cf{cf} at ({x}, {y})");
            assert_ne!(&by_number[..3], &[0.0; 3], "cf{cf} at ({x}, {y})");
        }
        // The flat cf1: no slope, its value in B and C.
        let flat = run(&b, &[LDCF_CF[1], STORE], 0, x, y);
        assert_eq!(flat[0], 0.0);
        assert_eq!(flat[1], flat[2]);
        // Past the bindings.
        let got = run(&b, &[MOV_R4, LDCF_R4L, STORE], 9, x, y);
        assert_eq!(&got[..3], &[0.0; 3], "({x}, {y})");
    }
}

#[test]
fn an_ldcf_named_by_a_register_with_no_register_bound_is_refused() {
    // The position's x, which has no coefficients to give.
    let b = bindings(vec![CfBinding {
        offset: 0,
        ..linear(0, crate::translate::SLOT_POS, 1)
    }]);
    let program = from_parts(&hex(&[MOV_R4, LDCF_R4L, STORE]), None).unwrap();
    let e = translate(&program, Stage::Fragment, &b).unwrap_err();
    assert!(e.why.contains("none bound"), "{e}");
}

/// GZ30e (L6 of GZ30b): coefficient source 3 is the primitive ID, flat:
/// `ldcf` gives `(0, id, id)` in the bits of `PrimitiveId`, whatever its
/// shade model, and the module asks for `geometryShader`. `iter` of it is
/// refused, as Mesa reads it with `ldcf`.
#[test]
fn the_primitive_id_is_primitive_id_by_ldcf() {
    for smooth in [false, true] {
        let b = bindings(vec![
            linear(0, VAR0, 2),
            CfBinding {
                smooth,
                ..linear(2, SLOT_PRIMITIVE_ID, 1)
            },
        ]);
        let program = from_parts(&hex(&[LDCF_CF[2], STORE]), None).unwrap();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        assert!(t.interface.primitive_id);
        assert!(declares_builtin(&t.spirv, num::BUILTIN_PRIMITIVE_ID));
        // No input of a location: nothing for the vertex stage to write.
        assert!(t.interface.inputs.is_empty());
        for (x, y) in [(0, 0), (17, 9)] {
            let got = run(&b, &[LDCF_CF[2], STORE], 0, x, y);
            assert_eq!(
                got.map(f32::to_bits)[..3],
                [0, PRIMITIVE_ID, PRIMITIVE_ID],
                "smooth {smooth}"
            );
            // And by a register.
            let got = run(&b, &[MOV_R4, LDCF_R4L, STORE], 2, x, y);
            assert_eq!(got.map(f32::to_bits)[..3], [0, PRIMITIVE_ID, PRIMITIVE_ID]);
        }
        // A program that does not read it asks for nothing.
        let program = from_parts(&hex(&[LDCF_CF[0], STORE]), None).unwrap();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        assert!(!t.interface.primitive_id);
    }
    let b = bindings(vec![CfBinding {
        smooth: false,
        ..linear(0, SLOT_PRIMITIVE_ID, 1)
    }]);
    let program = from_parts(&hex(&[ITER_CF0, STORE]), None).unwrap();
    let e = translate(&program, Stage::Fragment, &b).unwrap_err();
    assert!(e.why.contains("primitive ID"), "{e}");
}

#[test]
fn a_point_coordinate_read_at_an_index_is_one_of_the_candidates() {
    // `gl_PointCoord` beside a varying, the index naming each.
    let b = Bindings {
        point_coord: PointCoord::UpperLeft,
        ..bindings(vec![linear(0, SLOT_POINT_COORD, 2), linear(2, VAR0, 4)])
    };
    let got = run(&b, &[MOV_R4, ITER_R4L, STORE], 0, 32, 16);
    let fx = 0.25 * 32.5;
    assert_eq!(
        got,
        [32.5 / POINT_SIDE, 16.5 / POINT_SIDE, 1.0 + fx, 2.0 + fx]
    );
}

/// `st_tile r4l_r4h, 0, 255, 0, u8norm, yz` (GZ31i): a store of the green
/// and blue channels alone, as Mesa stores a colour write mask of G and B
/// into a tile whose format masks natively, with no load of the tile.
const STORE_YZ: &str = "0910000460fc0003";
/// `ld_tile r4l_r4h, 0, 255, 0, u8norm, yz`.
const LOAD_YZ: &str = "4910000468fc0003";

/// GZ31i (E2 of GZ31d): an output takes the components of its `st_tile`s,
/// so the host attachment keeps the others as the tile does, or all four
/// when the program reads the tile, whose output then holds all of it.
#[test]
fn an_output_writes_the_components_of_its_stores_or_all_when_it_reads_the_tile() {
    let b = bindings(Vec::new());
    let masks = |main: &[&str]| -> Vec<(u32, u32)> {
        let program = from_parts(&hex(main), None).unwrap();
        let stores: Vec<_> = program
            .main
            .iter()
            .filter(|i| i.op == crate::isa::Op::StTile)
            .map(|i| i.modifier("mask"))
            .collect();
        assert_eq!(stores, [Some(0b0110)], "{main:?}");
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        t.interface.outputs.iter().map(|o| (o.rt, o.mask)).collect()
    };
    assert_eq!(masks(&["480c0000", STORE_YZ, "8800"]), [(0, 0b0110)]);
    assert_eq!(
        masks(&[LOAD_YZ, "480c0000", STORE_YZ, "8800"]),
        [(0, 0b1111)]
    );
    // A store of every channel writes all four.
    let program = from_parts(&hex(&[STORE]), None).unwrap();
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    assert_eq!(t.interface.outputs[0].mask, 0b1111);
}

/// `st_tile r0_r1, 0, 255, 0, i32, yz` (GZ31m): a store of the green and
/// blue components of a 32-bit integer target.
const STORE_I32_YZ: &str = "0901000260fc0003";

/// GZ31m (L5 of GZ31l): a store of some components of an integer target
/// whose format has more starts from the target's value, read as an input
/// attachment, and writes all four, so the host attachment's write mask is
/// full; lavapipe wrote every component of an integer attachment whose
/// mask was partial. A store of every component of the format, a float
/// target and a target whose format is not known keep the store's mask.
#[test]
fn a_partial_store_into_an_integer_target_loads_the_target_and_writes_all() {
    let shape = |main: &[&str], components: Vec<(u32, u32)>| -> (u32, usize) {
        let b = Bindings {
            target_components: components,
            ..bindings(Vec::new())
        };
        let program = from_parts(&hex(main), None).unwrap();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        assert_eq!(t.interface.outputs.len(), 1, "{main:?}");
        (t.interface.outputs[0].mask, t.interface.attachments.len())
    };
    let partial = ["480c0000", STORE_I32_YZ, "8800"];
    // An integer target of four components: loaded, all four written.
    assert_eq!(shape(&partial, vec![(0, 4)]), (0b1111, 1));
    // Of three: the store misses red, so it loads too.
    assert_eq!(shape(&partial, vec![(0, 3)]), (0b1111, 1));
    // Of two components, red and green: the store misses red.
    assert_eq!(shape(&partial, vec![(0, 2)]), (0b1111, 1));
    // A target whose format is not known keeps the store's mask.
    assert_eq!(shape(&partial, Vec::new()), (0b0110, 0));
    assert_eq!(shape(&partial, vec![(1, 4)]), (0b0110, 0));
    // A store of every component reads nothing.
    assert_eq!(shape(&[STORE], vec![(0, 4)]), (0b1111, 0));
    // A float target (`u8norm`) keeps its mask.
    assert_eq!(
        shape(&["480c0000", STORE_YZ, "8800"], vec![(0, 4)]),
        (0b0110, 0)
    );
}
