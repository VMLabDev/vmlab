//! Tests of the models GZ30b adds to slice 4 (`frag.rs`): an iterator
//! whose coefficient register is named by a register (F3 of GZ30, a
//! varying array read at an index the program computes), and the point
//! coordinate as coefficient source 2 (F4). The programs are encoded from
//! the corpus of `tests/vary.rs`: `iter r0_r1_r2_r3, cf0` with the
//! register form of its coefficient source; and the main part of the
//! fragment shader of `indexing.varying_array.vec4_static_write_dynamic_read`
//! as Mesa's GL driver wrote it in the guest (GZ30b, `b1976` on helios).

use crate::exec::{self, Env, InputAt, POINT_SIDE};
use crate::program::from_parts;
use crate::translate::{Bindings, CfBinding, SLOT_POINT_COORD, Stage, translate};

/// `mov r4, u10`.
const MOV_R4: &str = "7e1194098000";
/// `iter r0_r1_r2_r3, r4l`: the coefficient register is the one whose
/// number `r4l` holds (bit 23 of the source).
const ITER_R4L: &str = "2181880000000000";
/// `iter r0_r1_r2_r3, cf0`.
const ITER_CF0: &str = "2181000000000000";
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
    for lower_left in [false, true] {
        b.point_coord_lower_left = lower_left;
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

#[test]
fn a_point_coordinate_read_at_an_index_is_one_of_the_candidates() {
    // `gl_PointCoord` beside a varying, the index naming each.
    let b = bindings(vec![linear(0, SLOT_POINT_COORD, 2), linear(2, VAR0, 4)]);
    let got = run(&b, &[MOV_R4, ITER_R4L, STORE], 0, 32, 16);
    let fx = 0.25 * 32.5;
    assert_eq!(
        got,
        [32.5 / POINT_SIDE, 16.5 / POINT_SIDE, 1.0 + fx, 2.0 + fx]
    );
}
