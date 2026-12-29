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
    Bindings, CfBinding, Class, Fold, Halves, Nearest, PointCoord, SLOT_POINT_COORD, SLOT_POS,
    SLOT_PRIMITIVE_ID, Stage, translate,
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

/// G517 (card #3046), mark TR: an `iterproj` whose projector is a varying
/// divides by its value, as a texture coordinate with a divisor of its own
/// needs. The position's w stays the projector of a plain varying, whose value
/// it leaves as it is. A flat projector is refused. The words are [`ITER_CF0`] in
/// the opcode of `iterproj`, with the projectors cf4 and cf5.
#[test]
fn an_iterator_projects_by_a_varying_of_the_program() {
    const BY_CF4: &str = "6181000400000000";
    const BY_CF5: &str = "6181000500000000";
    let perspective = |cf_base, slot, count| CfBinding {
        perspective: true,
        ..linear(cf_base, slot, count)
    };
    let mut b = bindings(vec![
        perspective(0, VAR0, 4),
        perspective(4, VAR0 + 1, 1),
        CfBinding {
            offset: 3,
            ..linear(5, SLOT_POS, 1)
        },
    ]);
    for (x, y) in [(0, 0), (9, 4)] {
        let fx = 0.25 * (x as f32 + 0.5);
        let value = [0, 1, 2, 3].map(|c| 1.0 + c as f32 + fx);
        assert_eq!(run(&b, &[BY_CF5, STORE], 0, x, y), value);
        let q = 11.0 + fx;
        assert_eq!(run(&b, &[BY_CF4, STORE], 0, x, y), value.map(|v| v / q));
    }
    b.varyings[1].smooth = false;
    let program = from_parts(&hex(&[BY_CF4, STORE]), None).unwrap();
    let e = translate(&program, Stage::Fragment, &b).unwrap_err();
    assert!(e.why.contains("neither 1/w nor a smooth varying"), "{e}");
}

/// G2758 (card #3656): an iterator with its clamp gives 1 for a value above 1,
/// 0 for one below 0, and any other as it is. The words are those of the test
/// above, and an `iter` of cf0, with the bit of the clamp.
#[test]
fn an_iterator_with_a_clamp_gives_0_to_1() {
    const PLAIN: &str = "2181000000000000";
    let clamp = |word: &str| format!("{}0400", &word[..12]);
    let perspective = |cf_base, slot, count| CfBinding {
        perspective: true,
        ..linear(cf_base, slot, count)
    };
    let mut b = bindings(vec![
        perspective(0, VAR0, 4),
        perspective(4, VAR0 + 1, 1),
        CfBinding {
            offset: 3,
            ..linear(5, SLOT_POS, 1)
        },
    ]);
    for (word, projected) in [(PLAIN, false), ("6181000500000000", true)] {
        b.varyings[0].perspective = projected;
        assert!(run(&b, &[word, STORE], 0, 9, 4).iter().all(|v| *v > 1.0));
        assert_eq!(run(&b, &[&clamp(word), STORE], 0, 9, 4), [1.0; 4]);
    }
    // Quotients under 1.
    let by_cf4 = "6181000400000000";
    let plain = run(&b, &[by_cf4, STORE], 0, 9, 4);
    assert!(plain.iter().all(|v| (0.0..1.0).contains(v)), "{plain:?}");
    assert_eq!(run(&b, &[&clamp(by_cf4), STORE], 0, 9, 4), plain);
}

/// G464 (card #3027): 16-bit varyings are inputs after the words of the UVS,
/// and not past it, where a register reads 0.
#[test]
fn a_16_bit_varying_is_an_input_after_the_words_of_the_uvs() {
    let b = Bindings {
        uvs_varyings: true,
        uvs_outputs: 8,
        uvs_halves: Some(Halves {
            first: 6,
            counts: [0, 0, 4],
        }),
        ..bindings(vec![linear(0, 8, 4)])
    };
    let got = run(&b, &[MOV_R4, ITER_R4L, STORE], 0, 0, 0);
    assert_eq!(got, [0, 1, 2, 3].map(|c| 1.0 + 20.0 + c as f32 + 0.125));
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

/// `ldimm r4l, 1.0`, `ldimm r4h, 1.0`, `ldimm r5l, 1.0` and `ldimm r5h,
/// 1.0` (half floats): the colour a [`store_of_samples`] writes.
const WHITE_R4_R5: [&str; 4] = ["6210003c", "6212003c", "6214003c", "6216003c"];

/// `st_tile r4l_r4h_r5l_r5h, 0, <samples>, 0, u8norm, xyzw` (GZ34c): the
/// samples in `r6l` (`ldimm r6l, <samples>` first, after a
/// [`SAMPLE_MASK_ALL`], as Mesa's early tests of a program that discards)
/// or as an immediate.
fn store_of_samples(samples: Option<u16>) -> Vec<String> {
    let mut code: Vec<String> = vec![SAMPLE_MASK_ALL.into()];
    code.extend(WHITE_R4_R5.iter().map(|s| s.to_string()));
    match samples {
        Some(m) => {
            code.push(format!("6218{:02x}{:02x}", m & 0xff, m >> 8));
            code.push("09104004f0300000".into());
        }
        None => code.push("09100004f0000000".into()),
    }
    code
}

/// GZ34c: a `st_tile` of some samples (its sample mask in a register, or
/// an immediate that does not name every sample) starts its target at the
/// tile's value, read as an input attachment: a sample it leaves out keeps
/// what the tile had, as on the AGX, where before the host wrote the
/// output's 0 into it. Mesa's epilog masks the colour so after a
/// `gl_SampleMask` of a program of `early_fragment_tests`
/// (`fragment_operations.early_fragment.sample_count_early_fragment_tests_depth_samples_4`
/// wrote alpha 0 into the samples the shader dropped).
#[test]
fn a_store_of_some_samples_keeps_the_tile_in_the_samples_it_leaves_out() {
    let b = bindings(Vec::new());
    let tile = [
        0.25f32.to_bits(),
        0.5f32.to_bits(),
        0.75f32.to_bits(),
        1.0f32.to_bits(),
    ];
    let colour = |samples: Option<u16>| -> ([f32; 4], usize) {
        let mut main = vec!["480c0000".to_string()];
        main.extend(store_of_samples(samples));
        main.push("8800".into());
        let main: Vec<&str> = main.iter().map(String::as_str).collect();
        let program = from_parts(&hex(&main), None).unwrap();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        let none = |_, _, _, _| [0u32; 4];
        let read = |_, _, _, _| tile;
        let words = [0u32; 16];
        let env = Env {
            frag_coord: [0.5, 0.5, 0.5, 1.0],
            sample_id: 0,
            invocation: [0, 0, 0],
            uniforms: &words,
            fetch: &none,
            read: &read,
            inputs: &input,
            sample: &exec::no_samples,
            vertex: [0; 2],
            push: &[],
            memory: &exec::no_memory,
        };
        let e = exec::run(&t.spirv, &env).unwrap();
        (
            e.outputs[&0].map(f32::from_bits),
            t.interface.attachments.len(),
        )
    };
    let tile = tile.map(f32::from_bits);
    // The register names no sample: the tile's value, read.
    assert_eq!(colour(Some(0)), (tile, 1));
    // It names the invocation's sample 0: the store's white.
    assert_eq!(colour(Some(1)), ([1.0; 4], 1));
    // It names sample 1 only: the tile's value.
    assert_eq!(colour(Some(2)), (tile, 1));
    // An immediate of no sample: the tile's value.
    assert_eq!(colour(None), (tile, 1));
    // A store of every sample reads no tile.
    let program = from_parts(&hex(&[STORE]), None).unwrap();
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    assert!(t.interface.attachments.is_empty());
    // Nor do stores of sample 0 and of sample 1, by immediates, of a
    // target of two samples, as a background program writes one; of four
    // samples they leave out 2 and 3, and read it.
    let mut main: Vec<&str> = WHITE_R4_R5.to_vec();
    main.extend(["09100004f0040000", "09100004f0080000", "8800"]);
    let program = from_parts(&hex(&main), None).unwrap();
    let reads = |samples: u32| {
        let b = Bindings {
            samples,
            ..bindings(Vec::new())
        };
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        t.interface.attachments.len()
    };
    assert_eq!(reads(2), 0);
    assert_eq!(reads(4), 1);
    // A store whose samples are in a register, in a program with no
    // `sample_mask`, is of a loop over every sample: it reads no tile.
    let mut main: Vec<&str> = WHITE_R4_R5.to_vec();
    main.extend(["62180100", "09104004f0300000", "8800"]);
    let program = from_parts(&hex(&main), None).unwrap();
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    assert!(t.interface.attachments.is_empty());
}

/// `sample_mask 255, 255`: Mesa's early test of every sample
/// (`agx_nir_lower_sample_mask.c`, `run_tests_at_start`).
const SAMPLE_MASK_ALL: &str = "c17fbf0f";
/// `ldimm r2, 0` and `ldimm r3, 16`: the base `0x10_0000_0000` in `dr2`.
const BASE: [&str; 2] = ["620900000000", "620d10000000"];
/// `ldimm r0, 0`, `ldimm r1, 7` and `store r1, dr2, r0.sx, i32, x, a`:
/// 7 into the first word at the base.
const PLAIN_STORE: [&str; 3] = ["620100000000", "620507000000", "4509040400c01200"];
/// `ldimm r0, 5`, `ldimm r1, 0` and `atomic _, r0, dr2, r1.sx, add,
/// coherent1, a`: 5 added to the first word at the base.
const ATOMIC_ADD: [&str; 3] = ["620105000000", "620500000000", "1500248400500000"];

/// `zs_emit r0h, r2` of every sample at the depth 0.25, after `ldimm r1l,
/// 1`, `and r0h, 255, r1l` and `ldimm r2, 0.25`.
const ZS_EMIT_QUARTER: [&str; 4] = ["62040100", "7e023f20840c", "62090000803e", "41020420"];

/// GZ33r: the program `head`, the write `write` (a [`PLAIN_STORE`] or an
/// [`ATOMIC_ADD`]) into the word `OUT` that holds 1, and `tail`, as a
/// fragment program of one sample at `FragCoord.z` 0.25 under the tests
/// `tests`, over the old depth `old`: the word after it, and whether the
/// translation reads the depth input.
fn write_under_tests(
    head: &[&str],
    write: [&str; 3],
    tail: &[&str],
    tests: Option<crate::translate::ZsTests>,
    old: f32,
) -> (u32, bool) {
    let (word, depth_input, _) = write_under_tests_mask(head, write, tail, tests, old);
    (word, depth_input)
}

/// [`write_under_tests`], and the bit of the invocation's sample 0 in the
/// `SampleMask` the program wrote (GZ33z).
fn write_under_tests_mask(
    head: &[&str],
    write: [&str; 3],
    tail: &[&str],
    tests: Option<crate::translate::ZsTests>,
    old: f32,
) -> (u32, bool, Option<u32>) {
    use crate::translate::{DEPTH_INPUT_BINDING, PAGE, TABLE_SECOND, TABLE_TOP};
    use std::cell::RefCell;
    use std::collections::HashMap;

    const OUT: u64 = 0x10_0000_0000;
    const TABLE: u64 = 0x1000_0000;
    const ZERO: u64 = 0x2000_0000;
    const DEVICE_PAGE: u64 = 0x5000_0000;
    let mut parts: Vec<&str> = head.to_vec();
    parts.extend(BASE);
    parts.extend(write);
    parts.extend(tail);
    parts.push("8800");
    let program = from_parts(&hex(&parts), None).unwrap();
    let b = Bindings {
        samples: 1,
        zs_tests: tests,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    assert!(t.interface.stores, "a draw's write");
    // G2674: where the translation did not read them, none makes the same.
    let b = Bindings {
        zs_tests: None,
        ..b
    };
    let without = translate(&program, Stage::Fragment, &b).unwrap();
    let same = without.spirv == t.spirv && without.interface == t.interface;
    assert!(same || t.interface.reads_zs_tests);
    assert_eq!(without.interface.reads_zs_tests, t.interface.reads_zs_tests);

    // The address table maps the page of OUT at DEVICE_PAGE.
    let top = TABLE + 8 * ((OUT >> 25) & (TABLE_TOP - 1));
    let second = TABLE + 8 * (TABLE_TOP + ((OUT >> 14) & (TABLE_SECOND - 1)));
    let mut words: HashMap<u64, u32> = HashMap::from([
        (top, (TABLE + 8 * TABLE_TOP) as u32),
        (top + 4, ((TABLE + 8 * TABLE_TOP) >> 32) as u32),
        (second, DEVICE_PAGE as u32),
        (second + 4, (DEVICE_PAGE >> 32) as u32),
        (ZERO, 0),
        (ZERO + 4, 0),
    ]);
    for i in 0..PAGE / 4 {
        words.insert(DEVICE_PAGE + 4 * i, 0);
    }
    words.insert(DEVICE_PAGE, 1);
    let words = RefCell::new(words);
    let memory = |a: u64| {
        if (TABLE..TABLE + 8 * (TABLE_TOP + TABLE_SECOND)).contains(&a) {
            return Some(words.borrow().get(&a).copied().unwrap_or(0));
        }
        words.borrow().get(&a).copied()
    };
    let store = |a: u64, v: u32| {
        assert_eq!(a, DEVICE_PAGE, "the one word at the base");
        words.borrow_mut().insert(a, v);
        true
    };
    let depth = |binding: u32, _: u32, _: u32, _: u32| -> [u32; 4] {
        assert_eq!(binding, DEPTH_INPUT_BINDING, "only the depth input is read");
        [old.to_bits(), 0, 0, 0]
    };
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no texel fetch") };
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let uniforms = vec![0u32; (t.interface.uniform_halves as usize).div_ceil(2).max(8)];
    let env = Env {
        frag_coord: [0.5, 0.5, 0.25, 1.0],
        sample_id: 0,
        invocation: [0, 0, 0],
        uniforms: &uniforms,
        fetch: &none,
        read: &depth,
        inputs: &exec::no_inputs,
        sample: &exec::no_samples,
        vertex: [0; 2],
        push: &push,
        memory: &memory,
    };
    let effects = exec::run_device(&t.spirv, &env, &store).unwrap();
    let after = words.borrow()[&DEVICE_PAGE];
    (
        after,
        t.interface.depth_input,
        effects.sample_mask.map(|m| m & 1),
    )
}

/// GZ33r (N2 of GZ33o, C8 of GZ33c): a plain `store` and an `atomic` to
/// guest memory wait for the draw's tests where the AGX runs them, as a
/// store by address does (GZ33c, GZ33j). Under `early_fragment_tests`
/// Mesa tests every sample with a `sample_mask` at the start of a program
/// that writes memory, so `dEQP-VK.fragment_operations.early_fragment.
/// early_fragment_tests_depth`'s `imageAtomicAdd` counts only the
/// fragments that pass the depth test. A program with no instruction that
/// tests is tested before it runs. A `GREATER` test of the depth 0.25
/// passes over 0.0 and fails over 0.5. Without tests nothing is read and
/// the write happens. A `zs_emit` runs the tests late and kills no sample
/// (Mesa's `agx_nir_lower_frag_sidefx.c` puts one into a program with side
/// effects so that they happen for a pixel that fails), so a program with
/// one writes before it and after it, and reads no depth for it.
#[test]
fn a_plain_store_and_an_atomic_wait_for_the_tests_where_the_agx_runs_them() {
    use crate::translate::ZsTests;

    let greater = Some(ZsTests {
        depth: Some(4),
        ..ZsTests::default()
    });
    for (write, what, done) in [(PLAIN_STORE, "store", 7), (ATOMIC_ADD, "atomic", 6)] {
        for (head, place) in [
            (&[SAMPLE_MASK_ALL][..], "sample_mask"),
            (&[][..], "neither"),
        ] {
            let at = format!("{what} after {place}");
            assert_eq!(
                write_under_tests(head, write, &[], None, 0.5),
                (done, false),
                "{at}: no tests, a write and no depth read"
            );
            assert_eq!(
                write_under_tests(head, write, &[], greater, 0.0),
                (done, true),
                "{at}: 0.25 > 0.0 passes, a write"
            );
            assert_eq!(
                write_under_tests(head, write, &[], greater, 0.5),
                (1, true),
                "{at}: 0.25 > 0.5 fails, no write"
            );
        }
        assert_eq!(
            write_under_tests(&ZS_EMIT_QUARTER, write, &[], greater, 0.5),
            (done, false),
            "{what} after a zs_emit that fails: the late tests do not gate it"
        );
        assert_eq!(
            write_under_tests(&[], write, &ZS_EMIT_QUARTER, greater, 0.5),
            (done, false),
            "{what} before the zs_emit: the late tests do not gate it"
        );
        assert_eq!(
            write_under_tests(&[SAMPLE_MASK_ALL], write, &ZS_EMIT_QUARTER, greater, 0.5),
            (done, false),
            "{what} after a sample_mask in a program that tests at its zs_emit"
        );
    }
}

/// `sample_mask 255, 0`: Mesa's discard of every sample
/// (`agx_nir_lower_sample_mask.c`).
const SAMPLE_MASK_KILL: &str = "c17f8003";

/// `zs_emit r0h, r2` of every sample at the depth NaN, after `ldimm r1l,
/// 1`, `and r0h, 255, r1l` and `ldimm r2, 0x7fc00000`.
const ZS_EMIT_NAN: [&str; 4] = ["62040100", "7e023f20840c", "62090000c07f", "41020420"];

/// GZ33z (`rasterization.frag_side_effects.*.depth_never`): Mesa draws a
/// depth test of `NEVER` whose shader writes memory with the AGX's test
/// `ALWAYS` and a `zs_emit` of a NaN depth (`insert_z_write`,
/// `force_never_in_shader`), which fails the AGX's test. The host passes
/// it, so the program drops the samples of a NaN depth from `SampleMask`:
/// no colour and no depth are written, and the write to memory before or
/// after the `zs_emit` still happens, as the late tests of Vulkan want. A
/// depth that is a number keeps every sample.
#[test]
fn a_nan_depth_of_a_zs_emit_fails_its_samples_and_keeps_the_side_effects() {
    for (write, what, done) in [(PLAIN_STORE, "store", 7), (ATOMIC_ADD, "atomic", 6)] {
        assert_eq!(
            write_under_tests_mask(&ZS_EMIT_NAN, write, &[], None, 0.5),
            (done, false, Some(0)),
            "{what} after a zs_emit of NaN: a write, the sample dropped"
        );
        assert_eq!(
            write_under_tests_mask(&[], write, &ZS_EMIT_NAN, None, 0.5),
            (done, false, Some(0)),
            "{what} before a zs_emit of NaN: a write, the sample dropped"
        );
        assert_eq!(
            write_under_tests_mask(&ZS_EMIT_QUARTER, write, &[], None, 0.5),
            (done, false, Some(1)),
            "{what} after a zs_emit of 0.25: a write, the sample kept"
        );
    }
}

/// GZ33z (N2 of #2253): the AGX predicates a plain store of a thread with
/// no live sample, and Mesa guards an atomic so in software
/// (`agx_nir_lower_frag_sidefx.c`, `nir_lower_helper_writes`): after a
/// `sample_mask 255, 0` (a discard) neither writes, with tests or
/// without. Before it both do, and a `sample_mask` that keeps the sample
/// live leaves the write to the tests (GZ33r).
#[test]
fn a_plain_store_and_an_atomic_wait_for_a_live_sample() {
    use crate::translate::ZsTests;

    let greater = Some(ZsTests {
        depth: Some(4),
        ..ZsTests::default()
    });
    for (write, what, done) in [(PLAIN_STORE, "store", 7), (ATOMIC_ADD, "atomic", 6)] {
        for (tests, old) in [(None, 0.5), (greater, 0.0)] {
            assert_eq!(
                write_under_tests_mask(&[SAMPLE_MASK_KILL], write, &[], tests, old),
                (1, tests.is_some(), Some(0)),
                "{what} after a discard ({tests:?}): no write"
            );
            assert_eq!(
                write_under_tests_mask(&[], write, &[SAMPLE_MASK_KILL], tests, old).0,
                done,
                "{what} before a discard ({tests:?}): a write"
            );
        }
        assert_eq!(
            write_under_tests(&[SAMPLE_MASK_ALL], write, &[], greater, 0.0),
            (done, true),
            "{what} after a sample_mask that tests and keeps the sample"
        );
    }
}

/// Card #2867, GPU YC5, stop G17: `st_tile r4l_r4h_r5l_r5h, r0l_r0h, 255,
/// 0, u8norm, xyzw` with `explicit_coords` clear, the form of Apple's
/// background program (a register coordinate, bit 55, without bit 35):
/// the store is at the invocation's own pixel, as with the immediate 0,
/// and with `explicit_coords` set (bit 35, as Mesa packs it) it is refused.
/// The words are the corpus line of the `u8norm` store with bit 55, then
/// also bit 35, set.
#[test]
fn a_tile_store_whose_coordinate_is_a_register_without_explicit_coords_is_at_its_own_pixel() {
    const OWN: &str = "09100004f0fc8003";
    const EXPLICIT: &str = "09100004f8fc8003";
    let b = bindings(Vec::new());
    let program = from_parts(&hex(&["480c0000", OWN, "8800"]), None).unwrap();
    let st = &program.main[1];
    assert_eq!(st.op, crate::isa::Op::StTile);
    assert_eq!(st.srcs[1].kind, crate::isa::Kind::Reg);
    assert_eq!(st.modifier("explicit_coords"), Some(0));
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    assert_eq!(
        t.interface
            .outputs
            .iter()
            .map(|o| (o.rt, o.mask))
            .collect::<Vec<_>>(),
        [(0, 0b1111)]
    );
    // G2473: bit 76 moves an explicit place, so it is refused here too.
    const MOVED: &str = "09900004f0fc80030010";
    for (word, explicit) in [(EXPLICIT, 1), (MOVED, 0)] {
        let program = from_parts(&hex(&["480c0000", word, "8800"]), None).unwrap();
        assert_eq!(program.main[1].modifier("explicit_coords"), Some(explicit));
        let why = translate(&program, Stage::Fragment, &b)
            .unwrap_err()
            .to_string();
        assert!(why.contains("only the invocation's own pixel"), "{why}");
    }
}

/// G620 (card #3097), mark TR: a tile load with bit 34 clear is at the
/// invocation's own pixel, as with the immediate 0, whatever register it names
/// (bit 55) and whatever that holds. Each case was measured on an M1 with a
/// shader of our own. With bit 34 set the load is at the place that the register
/// names (G86). The words are Mesa's, of the corpus, with other destinations.
#[test]
fn a_tile_load_without_the_place_bit_is_at_its_own_pixel() {
    use crate::isa::{Kind, Op};
    const OWN: &str = "4910000468fc8003";
    const PLACED: &str = "491000046cfc8003";
    // `ldimm`, `hadd` and `fcsel` into each half of register 0, a `mov` of a
    // uniform into the whole, and `smpf`.
    const LDIMM: [&str; 2] = ["62000000", "62020000"];
    const HADD: [&str; 2] = ["2680c4000c00", "2682c4000c00"];
    const FCSEL: [&str; 2] = ["028084f10384f1333003", "028284f10384f1333003"];
    const MOV_R0: &str = "7e0194098000";
    const FADD_R0: &str = "2a81c4000c00";
    const SMPF: &str = "3101400000620f01";
    // `if r0, 0, 1, ieq` and `pop_exec 1`.
    const IF_R0: &str = "520840020000";
    const POP_EXEC: &str = "520e00000000";
    const WAIT: &str = "480c0000";
    let mut b = bindings(vec![linear(0, VAR0, 4)]);
    b.textures = vec![(0, Class::Float)];
    let program = |main: &[&str]| from_parts(&hex(main), None).unwrap();
    let run = |main: &[&str]| {
        translate(&program(main), Stage::Fragment, &b)
            .map(|t| t.spirv)
            .map_err(|e| e.to_string())
    };
    let coord = program(&[OWN, "8800"]).main[0].srcs[0];
    assert_eq!((coord.kind, coord.value), (Kind::Reg, 0));
    assert_eq!((coord.size, coord.count), (16, 2));
    let written = |word| {
        let i = &program(&[word, "8800"]).main[0];
        (i.op, i.dests[0].halves().collect::<Vec<_>>())
    };
    assert_eq!(written(LDIMM[1]), (Op::Ldimm16, vec![1]));
    assert_eq!(written(HADD[0]), (Op::Hadd, vec![0]));
    assert_eq!(written(FCSEL[1]), (Op::Fcsel, vec![1]));
    assert_eq!(written(MOV_R0), (Op::Mov, vec![0, 1]));

    for before in [
        &[][..],
        &LDIMM,
        &[MOV_R0],
        &[SMPF],
        &[ITER_CF0],
        &HADD,
        &FCSEL,
        &[HADD[0], LDIMM[1]],
        &[FADD_R0, HADD[0]],
        &[IF_R0, LDIMM[1], POP_EXEC],
    ] {
        let at = |load| run(&[before, &[WAIT, load, "8800"]].concat()).unwrap();
        assert_eq!(at(OWN), at(LOAD_YZ), "{before:?}");
    }
    // Inside a selection, and in a loop that writes the register after it:
    // `jmp_any` back over the load and the write, 12 bytes.
    for (before, after) in [
        (&[IF_R0][..], &[POP_EXEC][..]),
        (&[], &[LDIMM[1], "00c0f4ffffff"]),
    ] {
        let at = |load| run(&[&[WAIT], before, &[load], after, &["8800"]].concat());
        assert_eq!(at(OWN), at(LOAD_YZ), "{before:?} {after:?}");
        assert!(at(OWN).is_ok(), "{before:?} {after:?}");
    }
    // The coordinate at the halves 1, 2, 7 and 15 (bits 16 to 21).
    for half in ["01", "02", "07", "0f"] {
        let load = OWN.replacen("491000", &format!("4910{half}"), 1);
        assert_ne!(program(&[&load, "8800"]).main[0].srcs[0].value, 0);
        assert_eq!(run(&[WAIT, &load, "8800"]), run(&[WAIT, LOAD_YZ, "8800"]));
    }
    let why = run(&[&LDIMM[..], &[WAIT, PLACED, "8800"]].concat()).unwrap_err();
    assert!(why.contains("at a place of a tile"), "{why}");
}

/// G371 (card #3002): with one sample a pixel, the centroid is the centre,
/// so the z and w of the position there are those at the centre. With four
/// samples they stay refused. The word is [`ITER_CF0`] with the centroid in
/// bits 48 and 49.
#[test]
fn the_position_at_the_centroid_of_a_pixel_of_one_sample_is_at_the_centre() {
    const ITER_CENTROID: &str = "2181000000000200";
    let mut b = bindings(vec![
        CfBinding {
            offset: 2,
            ..linear(0, crate::translate::SLOT_POS, 2)
        },
        linear(2, VAR0, 2),
    ]);
    let got = run(&b, &[ITER_CENTROID, STORE], 0, 5, 3);
    assert_eq!(got, run(&b, &[ITER_CF0, STORE], 0, 5, 3));
    assert_eq!(&got[..2], &[0.5, 1.0]);
    b.samples = 4;
    let program = from_parts(&hex(&[ITER_CENTROID, STORE]), None).unwrap();
    let e = translate(&program, Stage::Fragment, &b).unwrap_err();
    assert!(e.to_string().contains("away from the centre"), "{e}");
}

/// Card #2918 (GPU YC12): a sample at `auto_lod` through a sampler of
/// unnormalised coordinates is at the explicit level 0, the one level such
/// a sampler has; Vulkan allows no implicit level with it. The first word
/// is Mesa's `smpf r0_r1_r2_r3, ts0, ss1, ^r0, 0, 2d, xyzw, auto_lod, a`.
/// The second is Mesa's at `auto_lod_bias`, `u10l` the bias, which its GL
/// driver uses for a rectangle texture: the base level is all there is, so
/// the bias changes nothing. The third is the second at
/// `auto_lod_bias_min`, the last the first in its sparse form.
#[test]
fn a_sample_of_unnormalised_coordinates_is_at_level_0() {
    const AUTO: &str = "3101400000620f01";
    const BIAS: &str = "3111041400621f01";
    const BIAS_MIN: &str = "3111041400629f01";
    const SPARSE: &str = "3181400000620f0140000000";
    let run = |smpf: &str, pixel_samplers: Vec<u32>| {
        let program = from_parts(&hex(&[smpf, "8800"]), None).unwrap();
        let b = Bindings {
            textures: vec![(0, crate::translate::Class::Float)],
            samples: 1,
            pixel_samplers,
            ..Bindings::default()
        };
        translate(&program, Stage::Fragment, &b).map_err(|e| e.to_string())
    };
    let count = |spirv: &[u32], opcode: u16| {
        let (mut at, mut n) = (5, 0);
        while at < spirv.len() {
            n += u32::from(spirv[at] as u16 == opcode);
            at += (spirv[at] >> 16) as usize;
        }
        n
    };
    for smpf in [AUTO, BIAS, BIAS_MIN, SPARSE] {
        for (slots, implicit, explicit) in [(vec![], 1, 0), (vec![0], 1, 0), (vec![1], 0, 1)] {
            let t = run(smpf, slots.clone()).unwrap();
            let got = (
                count(&t.spirv, op::IMAGE_SAMPLE_IMPLICIT_LOD),
                count(&t.spirv, op::IMAGE_SAMPLE_EXPLICIT_LOD),
            );
            assert_eq!(got, (implicit, explicit), "{smpf} {slots:?}");
        }
    }
}

/// G523 (card #3046): a sample of unnormalised coordinates in an array or a 3D
/// image is one at the coordinates over the size of the base level, the layer
/// as it is, and the interface says so of the sampler. In a 2D image, and
/// through another sampler, the coordinates stay. The sparse form is refused. The
/// word is the one above with its `dim` (bits 40 to 42) made another.
#[test]
fn a_sample_of_unnormalised_coordinates_in_an_array_or_3d_is_over_the_size() {
    // `ldimm r0, 4.0`, `r1, 6.0` and `r2`, which is 2.0 or the layer 1.
    const AT: [&str; 2] = ["620100008040", "62050000c040"];
    let run = |main: &[&str], pixel: bool, nearest: bool| {
        let program = from_parts(&hex(&[main, &["8800"]].concat()), None).unwrap();
        let b = Bindings {
            textures: vec![(0, Class::Float), (1, Class::Float)],
            samples: 1,
            pixel_samplers: if pixel { vec![1] } else { Vec::new() },
            nearest: Nearest {
                pixel: if nearest { vec![1] } else { Vec::new() },
                ..Nearest::default()
            },
            ..Bindings::default()
        };
        translate(&program, Stage::Fragment, &b).map_err(|e| e.to_string())
    };
    const LAYER: &str = "620901000000";
    const Z: &str = "620900000040";
    // The last two are of a nearest filter: the centre of the texel (G2390).
    for (smpf, r2, pixel, nearest, want) in [
        ("3101400000630f01", LAYER, true, false, [0.25, 0.5, 1.0]),
        ("3101400000650f01", Z, true, false, [0.25, 0.5, 0.25]),
        ("3101400000650f01", Z, false, false, [4.0, 6.0, 2.0]),
        (
            "3101400000630f01",
            LAYER,
            true,
            true,
            [4.5 / 16.0, 6.5 / 12.0, 1.0],
        ),
        (
            "3101400000650f01",
            Z,
            true,
            true,
            [4.5 / 16.0, 6.5 / 12.0, 2.5 / 8.0],
        ),
    ] {
        let t = run(&[AT[0], AT[1], r2, smpf], pixel, nearest).unwrap();
        let s = t.interface.samplers[0];
        assert_eq!((s.divided, s.plain_2d), (pixel, false));
        let asked = std::cell::RefCell::new(Vec::new());
        let sample = |s: &exec::Sample| {
            if s.kind == exec::SampleKind::Size {
                assert_eq!(s.level, Some(0));
                return [16, 12, 8, 0];
            }
            asked.borrow_mut().push(s.coord.clone());
            [0; 4]
        };
        let env = exec::Env {
            frag_coord: [0.5, 0.5, 0.0, 1.0],
            sample_id: 0,
            invocation: [0; 3],
            uniforms: &[0; 64],
            fetch: &|_, _, _, _| [0; 4],
            read: &|_, _, _, _| [0; 4],
            inputs: &exec::no_inputs,
            sample: &sample,
            vertex: [0; 2],
            push: &[0; 16],
            memory: &exec::no_memory,
        };
        exec::run(&t.spirv, &env).unwrap();
        assert_eq!(asked.into_inner(), [want.to_vec()], "{smpf}");
    }
    let flat = run(&["3101400000620f01"], true, false).unwrap();
    assert!(!flat.interface.samplers[0].divided);
    let why = run(&["3181400000630f0140000000"], true, false).unwrap_err();
    assert!(why.contains("divided coordinates"), "{why}");
}

/// G2274 (card #3580): a slot of unnormalised coordinates that a program uses
/// for a 2D view and for an array or a 3D one is two samplers of the module, in
/// either order: one takes the texels, the other the coordinates that the module
/// divides. The first is at the binding of the slot, so a program with one kind
/// gives the module that it gave before. A cube is not divided, so it leaves the
/// first one no plain view, which the device refuses. The words sample `ts0` in
/// 2D, and `ts1` in another dimension.
#[test]
fn a_sampler_slot_of_views_of_two_kinds_is_two_samplers() {
    use crate::translate::{SAMPLER_BINDING, SECOND_SAMPLER_BINDING};
    const FLAT: &str = "3101400000620f01";
    let run = |main: &[&str], pixel: bool| {
        let program = from_parts(&hex(&[main, &["8800"]].concat()), None).unwrap();
        let b = Bindings {
            textures: vec![(0, Class::Float), (1, Class::Uint)],
            samples: 1,
            pixel_samplers: if pixel { vec![1] } else { Vec::new() },
            ..Bindings::default()
        };
        let made = translate(&program, Stage::Fragment, &b).unwrap();
        let samplers = made.interface.samplers.iter();
        samplers
            .map(|s| (s.slot, s.binding, s.divided, s.plain_2d, s.class))
            .collect::<Vec<_>>()
    };
    let (first, second) = (SAMPLER_BINDING + 1, SECOND_SAMPLER_BINDING + 1);
    let (float, uint) = (Some(Class::Float), Some(Class::Uint));
    for other in ["3101400001630f01", "3101400001650f01"] {
        let flat_first = [
            (1, first, false, true, float),
            (1, second, true, false, uint),
        ];
        assert_eq!(run(&[FLAT, other, FLAT, other], true), flat_first);
        let flat_second = [
            (1, first, true, false, uint),
            (1, second, false, true, float),
        ];
        assert_eq!(run(&[other, FLAT], true), flat_second);
        assert_eq!(run(&[other], true), flat_second[..1]);
        // Normalised coordinates need one sampler for all views.
        let one = [(1, first, false, false, None)];
        assert_eq!(run(&[FLAT, other], false), one);
    }
    let cube = [(1, first, false, false, None)];
    assert_eq!(run(&[FLAT, "3101400001660f01"], true), cube);
}

/// G1182 (card #3196): the coordinates and the explicit level that the host is
/// asked for by the sample `smpf` of `ts0` through `ss1` at
/// `at` (`r0` to `r2`), where `nearest` names what is moved. The view is of
/// 201 by 173 by 13, or of 13 layers.
fn asked(smpf: &str, at: [u32; 3], nearest: Nearest) -> (Vec<f32>, Option<f32>) {
    let load = |r: u8, v: u32| {
        let b = v.to_le_bytes();
        let d = 1 + 4 * r;
        format!("62{d:02x}{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3])
    };
    let [a, b, c] = [0, 1, 2].map(|i| load(i, at[usize::from(i)]));
    let program = from_parts(&hex(&[&a, &b, &c, smpf, "8800"]), None).unwrap();
    let b = Bindings {
        textures: vec![(0, Class::Float)],
        samples: 1,
        nearest,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    let asked = std::cell::RefCell::new(Vec::new());
    let sample = |s: &exec::Sample| {
        if s.kind == exec::SampleKind::Size {
            return [201, 173, 13, 0];
        }
        asked.borrow_mut().push((s.coord.clone(), s.lod));
        [0; 4]
    };
    let env = exec::Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &[0; 64],
        fetch: &|_, _, _, _| [0; 4],
        read: &|_, _, _, _| [0; 4],
        inputs: &exec::no_inputs,
        sample: &sample,
        vertex: [0; 2],
        push: &[0; 16],
        memory: &exec::no_memory,
    };
    exec::run(&t.spirv, &env).unwrap();
    let mut asked = asked.into_inner();
    assert_eq!(asked.len(), 1);
    asked.pop().unwrap()
}

/// G1182 (card #3196): a sample through a nearest sampler is at the centre of
/// the texel that the M1 takes, which is that of the product rounded to a
/// 32-bit float. The coordinates and texels are measured on the Mac, and
/// the exact product names the neighbour of each. An axis that is not
/// named, the layer of an array and the samples the change leaves alone keep
/// their coordinates.
#[test]
fn a_nearest_sample_is_at_the_centre_of_the_texel_of_the_m1() {
    const PLAIN: &str = "3101400000620f01";
    const ARRAY: &str = "3101400000630f01";
    let nearest = |fold, axes| Nearest {
        samplers: vec![(1, [fold; 3])],
        textures: vec![(0, axes)],
        ..Nearest::default()
    };
    let y = 0.3f32;
    for (fold, rows) in [
        (Fold::Edge, &[(0x3ebf_0b76, 75), (0x3f39_f343, 146)][..]),
        (
            Fold::Repeat,
            &[
                (0xc01d_4b25, 109),
                (0xbfc8_98d6, 87),
                (0xbe55_f85c, 159),
                (0x3ebf_0b76, 75),
                (0x3fdd_9ca8, 147),
                (0x4032_4ef7, 158),
            ],
        ),
        (
            Fold::Mirror,
            // The texel in the pair of pictures: 201 less one past the first
            // is the last of the turned one.
            &[
                (0xc012_c93c, 401 - 58),
                (0xbfc8_98d6, 87),
                (0xbecb_c7f8, 401 - 79),
                (0x3ebf_0b76, 75),
                (0x3fc5_69b6, 401 - 91),
                (0x4032_4ef7, 158),
            ],
        ),
    ] {
        for &(u, texel) in rows {
            let at = [u, y.to_bits(), 3];
            let (coord, level) = asked(PLAIN, at, nearest(fold, 1));
            let centre = |t: u32| (t as f32 + 0.5) / 201.0;
            assert_eq!(coord, [centre(texel), y], "{fold:?} {u:#x}");
            assert_eq!(level, Some(0.0), "{fold:?} {u:#x}");
            let (coord, _) = asked(ARRAY, at, nearest(fold, 1));
            assert_eq!(coord, [centre(texel), y, 3.0], "{fold:?} {u:#x}");
        }
    }
    let at = [0x3ebf_0b76, y.to_bits(), 0.5f32.to_bits()];
    let plain = [f32::from_bits(at[0]), y];
    let mut other = nearest(Fold::Edge, 1);
    other.samplers[0].0 = 0;
    for (what, n) in [
        ("another sampler", other),
        ("an axis of a power of two", nearest(Fold::Edge, 0)),
        ("a wrap that is not measured", nearest(Fold::Unknown, 7)),
        ("nothing", Nearest::default()),
    ] {
        assert_eq!(asked(PLAIN, at, n).0, plain, "{what}");
    }
    // A cube has directions, no places in texels.
    let cube = asked("3101400000660f01", at, nearest(Fold::Edge, 7)).0;
    assert_eq!(cube, at.map(f32::from_bits));
}

/// Card #2929 (GPU YC15): the draw of G41 has one sample at `auto_lod`
/// through a sampler of unnormalised coordinates and no jump. A program of
/// our own of that shape ends on the executor, under its budget of steps:
/// the centre of the pixel interpolated by hand (`tex2d` of the corpus
/// with the scale 1), Mesa's `smpf` and Mesa's store. It asks for one
/// sample, at the pixel's own coordinate and the explicit level 0, and
/// writes what the sample gives.
#[test]
fn a_program_of_one_sample_at_unnormalised_coordinates_ends() {
    let main = [
        "72021004",
        "72041104",
        "be8906140c00",
        "aa89c4020200",
        "be8d06240c00",
        "aa85c6020200",
        "9a89c4020300",
        "9a8dc2020300",
        "3111040000620f01",
        "3800",
        "480c0000",
        "09110004f0fc0003",
        "8800",
    ];
    let program = from_parts(&hex(&main), None).unwrap();
    assert!(
        !program
            .main
            .iter()
            .any(|i| matches!(i.op, crate::isa::Op::JmpAny | crate::isa::Op::JmpNone))
    );
    let mut b = bindings(Vec::new());
    b.textures = vec![(0, Class::Float)];
    b.pixel_samplers = vec![1];
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    assert!(!t.interface.textures[0].depth);
    for (x, y) in [(0.5f32, 0.5f32), (1876.5, 23.5)] {
        let asked = std::cell::RefCell::new(Vec::new());
        let sample = |s: &exec::Sample| {
            asked.borrow_mut().push((s.kind, s.coord.clone(), s.lod));
            [0.25f32, 0.5, 0.75, 1.0].map(f32::to_bits)
        };
        let env = exec::Env {
            frag_coord: [x, y, 0.0, 1.0],
            sample_id: 0,
            invocation: [0; 3],
            uniforms: &[0; 64],
            fetch: &|_, _, _, _| [0; 4],
            read: &|_, _, _, _| [0; 4],
            inputs: &exec::no_inputs,
            sample: &sample,
            vertex: [0; 2],
            push: &[0; 16],
            memory: &exec::no_memory,
        };
        let out = exec::run(&t.spirv, &env).unwrap().outputs[&0];
        assert_eq!(out.map(f32::from_bits), [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(
            asked.into_inner(),
            [(exec::SampleKind::Explicit, vec![x, y], Some(0.0))]
        );
    }
}

/// `mov r5, u11`, after [`MOV_R4`].
const MOV_R5: &str = "7e1596098000";
/// `st_tile r4l_r4h_r5l_r5h, 0, 255, 0, i16, xyzw`: the store of
/// [`VARYING_ARRAY`] with the format `i16` in place of `u8norm`.
const STORE_I16: &str = "09100001f0fc0003";

/// G45 of macos-m1 (card #2932): `st_tile` of the format `i16` into a
/// target whose tile holds 16-bit floats ([`Bindings::half_targets`])
/// writes the floats whose bits the registers hold, as Mesa reads such a
/// tile (`load_tilebuffer` of `agx_nir_lower_tilebuffer.c`). Into any other
/// target it stays an integer store. The program is our own: two `mov`s
/// from uniforms and the store.
#[test]
fn an_i16_store_into_a_half_float_target_writes_the_floats_of_its_bits() {
    let main = [MOV_R4, MOV_R5, "480c0000", STORE_I16, "8800"];
    let program = from_parts(&hex(&main), None).unwrap();
    assert!(
        program.main[3].disasm(0).ends_with("i16, xyzw"),
        "{}",
        program.main[3].disasm(0)
    );
    let mut b = bindings(Vec::new());
    let class = |b: &Bindings| {
        translate(&program, Stage::Fragment, b)
            .unwrap()
            .interface
            .outputs[0]
            .class
    };
    assert_eq!(class(&b), Class::Uint);
    // `i32` into a target of floats does not make `i16` one.
    b.float_targets = vec![0];
    assert_eq!(class(&b), Class::Uint);
    b.half_targets = vec![0];
    assert_eq!(class(&b), Class::Float);
    // The halves 1.0, -2.0, 0.5 and the largest half, 65504.
    let words = [0xc000_3c00, 0x7bff_3800];
    assert_eq!(run_with(&b, &main, &words, 0, 0), [1.0, -2.0, 0.5, 65504.0]);
    // From 32-bit registers (bit 8 set) it is refused by name.
    let wide = [MOV_R4, MOV_R5, "480c0000", "09110001f0fc0003", "8800"];
    let e = translate(&from_parts(&hex(&wide), None).unwrap(), Stage::Fragment, &b).unwrap_err();
    assert!(e.to_string().contains("with 32-bit registers"), "{e}");
}

/// G2554 (card #3640), `target_b5g6r5` of #3630 in small: a target of a packed
/// unorm format has half floats on the host, and a store holds its colour to 0
/// to 1, so that the next blend does not start from more.
#[test]
fn a_store_into_a_packed_unorm_target_is_held_to_zero_to_one() {
    let main = [MOV_R4, MOV_R5, "480c0000", STORE_I16, "8800"];
    let mut b = bindings(Vec::new());
    b.half_targets = vec![0];
    b.packed_unorm_targets = vec![0];
    // The halves 1.5, -2.0, 0.5 and 65504, then a NaN, 0.0, 1.0 and 0.25.
    for (words, want) in [
        ([0xc000_3e00, 0x7bff_3800], [1.0, 0.0, 0.5, 1.0]),
        ([0x0000_7e00, 0x3400_3c00], [0.0, 0.0, 1.0, 0.25]),
    ] {
        assert_eq!(run_with(&b, &main, &words, 0, 0), want);
    }
}

/// G2755 (card #3656): only a program that takes the difference of a tile value
/// inside its quad reads the copy of the target from before the draw, and only
/// where the renderer can make one.
#[test]
fn a_difference_of_the_tile_reads_the_target_from_before_the_draw() {
    const LOAD: &str = "49100004f8fc0003";
    const SWAP: &str = "ef1148124000";
    const STORE: &str = "09100004f0fc0003";
    let copies = |main: &[&str], tile_before: &[u32]| {
        let program = from_parts(&hex(&[&["480c0000"], main, &["8800"]].concat()), None).unwrap();
        let mut b = bindings(Vec::new());
        b.tile_before = tile_before.to_vec();
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        t.interface.tile_copies.len()
    };
    assert_eq!(copies(&[LOAD, SWAP, STORE], &[0]), 1);
    assert_eq!(copies(&[LOAD, SWAP, STORE], &[1]), 0);
    assert_eq!(copies(&[LOAD, SWAP, STORE], &[]), 0);
    assert_eq!(copies(&[LOAD, STORE], &[0]), 0);
    assert_eq!(copies(&[SWAP, LOAD, STORE], &[0]), 0);
}

/// Stop G283 (card #2997): a raw `i16` load at a place of the tile of a
/// target whose tile holds 16-bit floats reads the copy of the target as
/// floats, and the registers hold the halves. In another target it stays an
/// integer load. The program is that of the renderer's test of G86: the
/// pixel's place in its tile, the load there and a store of it, here both
/// of `i16` and the store into the second target at tile offset 8.
#[test]
fn an_i16_load_at_a_place_of_a_half_float_tile_reads_its_halves() {
    let main = [
        "480c0000",
        "72003000",
        "72023100",
        "49900001fc0480000000",
        "09100081f0fc0003",
        "8800",
    ];
    let program = from_parts(&hex(&main), None).unwrap();
    let mut b = bindings(Vec::new());
    b.tile = vec![(0, 0), (8, 1)];
    b.tile_place = Some(crate::translate::TilePlace { tile: (32, 16) });
    let class = |b: &Bindings| {
        let t = translate(&program, Stage::Fragment, b).unwrap();
        t.interface.tile_copies[0].class
    };
    assert_eq!(class(&b), Class::Uint);
    b.half_targets = vec![0, 1];
    assert_eq!(class(&b), Class::Float);

    let texel = [1.0f32, -2.0, 0.5, 65504.0];
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    // G2710: one module for targets of 64 by 64 and of 30 by 20, whose last
    // pixel is the nearest one to this place.
    for (last, at) in [([63, 63], (37, 21)), ([29, 19], (29, 19))] {
        let first = t.interface.target_words.unwrap() as usize;
        let mut uniforms = vec![0; first];
        uniforms.extend(last);
        uniforms.extend([0; 2]);
        let fetch = |_, x, y, _| {
            assert_eq!((x, y), at, "the pixel itself, or the nearest one");
            texel.map(f32::to_bits)
        };
        let env = Env {
            frag_coord: [37.5, 21.5, 0.5, 1.0],
            sample_id: 0,
            invocation: [37, 21, 0],
            uniforms: &uniforms,
            fetch: &fetch,
            read: &|_, _, _, _| [0; 4],
            inputs: &input,
            sample: &exec::no_samples,
            vertex: [0; 2],
            push: &[],
            memory: &exec::no_memory,
        };
        let out = exec::run(&t.spirv, &env).unwrap().outputs[&1];
        assert_eq!(out.map(f32::from_bits), texel);
    }
}

/// Stop G366 (card #3002): a raw `i16` load at the invocation's own pixel,
/// of a target whose tile holds 16-bit floats and which the program does
/// not store, reads the target as floats, as G283 does at a place of the
/// tile. In another target it stays an integer load. The program loads the
/// target at tile offset 0 and stores the halves into the one at 8.
#[test]
fn an_i16_load_at_the_own_pixel_of_a_half_float_tile_reads_its_halves() {
    let main = ["480c0000", "49100001f8fc0003", "09100081f0fc0003", "8800"];
    let program = from_parts(&hex(&main), None).unwrap();
    let mut b = bindings(Vec::new());
    b.tile = vec![(0, 0), (8, 1)];
    let classes = |b: &Bindings| {
        let i = translate(&program, Stage::Fragment, b).unwrap().interface;
        let output = i.outputs.iter().find(|o| o.rt == 0).unwrap().class;
        (i.attachments[0].class, output)
    };
    assert_eq!(classes(&b), (Class::Uint, Class::Uint));
    b.half_targets = vec![0, 1];
    assert_eq!(classes(&b), (Class::Float, Class::Float));

    let texel = [1.0f32, -2.0, 0.5, 65504.0];
    let read = |_, _, _, _| texel.map(f32::to_bits);
    let env = Env {
        frag_coord: [5.5, 3.5, 0.5, 1.0],
        sample_id: 0,
        invocation: [5, 3, 0],
        uniforms: &[0; 16],
        fetch: &read,
        read: &read,
        inputs: &input,
        sample: &exec::no_samples,
        vertex: [0; 2],
        push: &[],
        memory: &exec::no_memory,
    };
    let t = translate(&program, Stage::Fragment, &b).unwrap();
    let out = exec::run(&t.spirv, &env).unwrap().outputs[&1];
    assert_eq!(out.map(f32::from_bits), texel);
}

/// G621 (cards #3120 and #3153): a fragment function of our own with four
/// samples, as Metal compiled it: `c` is the pixel's colour, and the result is
/// `(c.b, c.r, c.g / 2, c.a)`. It runs one time a pixel: `ld_color_masks` into
/// `r3`, then load, compute and store one time for each byte of it.
const OWN_COLOURS: &str = "4800c20048080000590d0000103c800049044001f8180000480c0000\
    ae9c0060080800407e02460880009686c30002007e18430880007e14840880007e1642088000\
    7e1a85088000e200000052894e0000007e02c40880007e08c508800020c0f4000000\
    09024001f018800049044001f83880007e02ce0880009698c30002007e14840880007e1642088000\
    7e1a850880005289470000002e9000600c0800007e02c40880007e08c50880007e064c088000\
    20c09a00000009024001f020800049044001f81c8000ae8c0070080800007e0247088000\
    9698c30002007e14840880007e16420880007e1a850880005289460000007e02c4088000\
    7e08c50880007e064c08800020c04600000009024001f01c800049184001f81880007e02c6088000\
    fe16ce088000fe1ccf088000969a8d0002007e148b088000fe168c088000fe188d088000\
    7e1ace088000d21600000000520e0000000009144001f00480008800";
/// `ld_color_masks r3, r0l_r0h, 15` of [`OWN_COLOURS`].
const LD_COLOR_MASKS: &str = "590d0000103c8000";

/// The bindings of a draw with `samples` samples into a target of half floats.
fn of_samples(samples: u32) -> Bindings {
    Bindings {
        samples,
        half_targets: vec![0],
        ..bindings(Vec::new())
    }
}

/// What the program `main` stores at each sample of a pixel whose sample `s`
/// holds `(s + 1) * (0.25, 0.5, 0.125, 1)`.
fn at_each_sample(main: &str, samples: u32) -> Vec<exec::Effects> {
    let program = from_parts(&hex(&[main]), None).unwrap();
    let t = translate(&program, Stage::Fragment, &of_samples(samples)).unwrap();
    let read = |_, _, _, s: u32| own_colour(s).map(f32::to_bits);
    (0..samples)
        .map(|s| {
            let env = Env {
                frag_coord: [5.5, 3.5, 0.5, 1.0],
                sample_id: s as i32,
                invocation: [5, 3, 0],
                uniforms: &[0; 16],
                fetch: &|_, _, _, _| [0; 4],
                read: &read,
                inputs: &input,
                sample: &exec::no_samples,
                vertex: [0; 2],
                push: &[],
                memory: &exec::no_memory,
            };
            exec::run(&t.spirv, &env).unwrap()
        })
        .collect()
}

fn own_colour(s: u32) -> [f32; 4] {
    [0.25, 0.5, 0.125, 1.0].map(|c| c * (s + 1) as f32)
}

/// G621: each sample is computed from its own colour, with four samples and
/// with two, as on the M1. With the instruction's sample mask at 1, only
/// sample 0 is, and the others keep the tile, as on the M1.
#[test]
fn each_sample_is_computed_from_its_own_colour_and_has_its_own_mask() {
    let computed = |s| {
        let [r, g, b, a] = own_colour(s);
        [b, r, g * 0.5, a]
    };
    for samples in [4, 2] {
        for (s, e) in at_each_sample(OWN_COLOURS, samples).iter().enumerate() {
            let s = s as u32;
            assert_eq!(e.outputs[&0].map(f32::from_bits), computed(s), "{s}");
        }
        let one = OWN_COLOURS.replacen(LD_COLOR_MASKS, "590d000010048000", 1);
        for (s, e) in at_each_sample(&one, samples).iter().enumerate() {
            let s = s as u32;
            let want = if s == 0 { computed(0) } else { own_colour(s) };
            assert_eq!(e.outputs[&0].map(f32::from_bits), want, "{s}");
        }
    }
    // The register: the sample's bit in the lowest byte, 0 in the others.
    // `ld_color_masks r3`, then `st_tile r3, 0, 255, 0, i32, x`.
    let program = |word: &str| from_parts(&hex(&[word, "090d000210fc0003", "8800"]), None).unwrap();
    for (word, named) in [(LD_COLOR_MASKS, 15), ("590d000010148000", 5)] {
        let t = translate(&program(word), Stage::Fragment, &bindings_of_four()).unwrap();
        for s in 0..4 {
            let env = Env {
                frag_coord: [5.5, 3.5, 0.5, 1.0],
                sample_id: s,
                invocation: [5, 3, 0],
                uniforms: &[0; 16],
                fetch: &|_, _, _, _| [0; 4],
                read: &|_, _, _, _| [0; 4],
                inputs: &input,
                sample: &exec::no_samples,
                vertex: [0; 2],
                push: &[],
                memory: &exec::no_memory,
            };
            let e = exec::run(&t.spirv, &env).unwrap();
            assert_eq!(e.outputs[&0][0], (1 << s) & named, "{word} {s}");
        }
    }
}

fn bindings_of_four() -> Bindings {
    Bindings {
        samples: 4,
        ..bindings(Vec::new())
    }
}

/// G621: a sample mask on the output (samples 0 and 2 of four). A function of
/// our own as Metal compiled it: the result is `(c.b, c.g, c.r, c.a) / 2`.
#[test]
fn a_sample_mask_on_the_output_leaves_the_other_samples_of_a_loaded_pixel() {
    const MAIN: &str = "4800c20048010000c17f85035801000048080000590d0000103c8000\
        49144001f8180000480c0000ae820060080800407e10460880001688ca0002001686cb000200\
        1684cc000200168acd000200e200000052894100000020c0be00000009044001f0188000\
        49144001f80480007e10c10880001688ca0002001686cb0002001684cc000200168acd000200\
        5289470000002e8200600c08000020c07600000009044001f004800049144001f81c8000\
        ae820070080800007e10470880001688ca0002001686cb0002001684cc000200168acd000200\
        52894100000020c03400000009044001f01c800049084001f80480007e10c1088000\
        1688440002001686850002001684c6000200168ac7000200d21600000000520e00000000\
        09044001f02080008800";
    for (s, e) in at_each_sample(MAIN, 4).iter().enumerate() {
        let [r, g, b, a] = own_colour(s as u32);
        let mask = e.sample_mask.unwrap();
        assert_eq!(mask >> s & 1, u32::from(s % 2 == 0), "{s}");
        if s % 2 == 0 {
            let got = e.outputs[&0].map(f32::from_bits);
            assert_eq!(got, [b, g, r, a].map(|c| c * 0.5), "{s}");
        }
    }
}

/// G621: the instruction is refused by name in a tile function (bit 34, and
/// any stage but a fragment function), with one sample or eight, and with an
/// operand that the measurement of card #3120 did not have, by its bits.
#[test]
fn ld_color_masks_is_refused_in_a_tile_function_and_with_unmeasured_operands() {
    let why = |word: &str, stage, samples| {
        let program = from_parts(&hex(&[word, "8800"]), None).unwrap();
        translate(&program, stage, &of_samples(samples))
            .unwrap_err()
            .to_string()
    };
    for (word, text) in [
        ("59010000143c8000", "with bit 34"),
        ("590c0000103c8000", "bit 8 clear"),
        ("590d0000303c8000", "bits 36 to 39"),
        ("590d0000103c8010", "bit 60 or 61"),
        ("590d0000103c0000", "bit 55 clear"),
        ("590d0100103c8000", "bits 16 to 21, 58 and 59"),
        ("590d0000103c8004", "bits 16 to 21, 58 and 59"),
    ] {
        let e = why(word, Stage::Fragment, 4);
        assert!(e.contains("ld_color_masks") && e.contains(text), "{e}");
    }
    let e = why("59010000143c8000", Stage::Fragment, 4);
    assert!(e.contains("tile function"), "{e}");
    let e = why(LD_COLOR_MASKS, Stage::Kernel, 4);
    assert!(e.contains("outside a fragment function"), "{e}");
    for samples in [1, 8] {
        let e = why(LD_COLOR_MASKS, Stage::Fragment, samples);
        assert!(e.contains("samples a pixel"), "{e}");
    }
}

/// G2556 (card #3640): a tile function that reads and writes the pixel it runs
/// for names that pixel in registers, which `mfsr`s of
/// `thread_in_threadgroup_x` and `_y` filled. Both accesses are at the own
/// pixel. A register that holds another value, or holds one on one way only,
/// keeps the place, and the store there is refused by name. The words are those
/// of the test of G620 and of `tile_place_scene`.
#[test]
fn a_tile_function_at_its_own_place_reads_and_writes_its_own_pixel() {
    // `ld_tile` and `st_tile` of `r4l_r4h_r5l_r5h` at `r0l_r0h`.
    const LOAD: &str = "49900004fc0480000000";
    const STORE: &str = "09100004f8fc8003";
    const X: &str = "72003000";
    const Y: &str = "72023100";
    // `if r0, 0, 1, ieq` and `pop_exec 1`: each writes r0l, so the pair at r0
    // does not hold the place after them.
    const IF_R0: &str = "520840020000";
    const POP_EXEC: &str = "520e00000000";
    const WAIT: &str = "480c0000";
    let mut b = bindings(Vec::new());
    b.tile_place = Some(super::super::TilePlace { tile: (32, 16) });
    let program = |main: &[&str]| from_parts(&hex(main), None).unwrap();
    let mut own = program(&[WAIT, X, Y, LOAD, STORE, "8800"]);
    let e = translate(&own, Stage::Fragment, &b).unwrap_err();
    assert!(e.why.contains("which the program stores"), "{e}");
    assert_eq!(super::super::own_pixel(&mut own), 2);
    assert_eq!(super::super::own_pixel(&mut own), 0);
    let t = translate(&own, Stage::Fragment, &b).unwrap();
    assert!(t.interface.tile_copies.is_empty());
    let masks: Vec<_> = t.interface.outputs.iter().map(|o| (o.rt, o.mask)).collect();
    assert_eq!(masks, [(0, 0b1111)]);
    for main in [
        // Swapped, x alone, x written over, nothing, and after control flow.
        &[WAIT, "72023000", "72003100", STORE, "8800"][..],
        &[WAIT, X, STORE, "8800"],
        &[WAIT, X, Y, "62000000", STORE, "8800"],
        &[WAIT, STORE, "8800"],
        &[WAIT, IF_R0, X, Y, POP_EXEC, STORE, "8800"],
    ] {
        let mut p = program(main);
        assert_eq!(super::super::own_pixel(&mut p), 0, "{main:?}");
        let e = translate(&p, Stage::Fragment, &b).unwrap_err();
        assert!(e.why.contains("only the invocation's own pixel"), "{e}");
    }
    // The bit that adds 1 to x keeps the place.
    let mut moved = program(&[WAIT, X, Y, "49900004fc0480000100", STORE, "8800"]);
    assert_eq!(super::super::own_pixel(&mut moved), 1);
}
