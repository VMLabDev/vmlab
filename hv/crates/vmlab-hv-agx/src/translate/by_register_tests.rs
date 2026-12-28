//! Tests of `by_register.rs` with programs of our own, run by the executor.

use std::cell::{Cell, RefCell};

use super::*;
use crate::exec::{self, DeviceMemory, Env, Grid, InputAt, Sample, SampleKind};
use crate::program::from_parts;
use crate::translate::lines::tests::spirv_valid;
use crate::translate::{
    Bindings, CfBinding, Computed, DRAW_STATUS_TEXTURE, KERNEL_PUSH_BYTES, PUSH_STATUS,
    STATUS_TEXTURE, STEPS_PUSH_BYTES, Translation, translate,
};

/// `mov r2, thread_in_grid_x`, `mov r3, thread_in_grid_y`,
/// `imadd r12, r3, 2, r2`, `and r1l, r12l, 3`: a number for each pixel of a
/// quad, `(x + 2 y) & 3`.
const NUMBER: &str = "f2091004f20d11049e314626004406007e0403808500";
/// `iter r8_r9, cf0`.
const ITER: &str = "21210080";
/// `if r2, 0, 1, ine` and `pop_exec 1`.
const IF_X: &str = "520944020000";
const POP: &str = "520e00000000";
/// `smpf r4_r5_r6_r7, r1l, ss0, r8, 0, 2d, xyzw, auto_lod`.
const SAMPLE: &str = "3111100042620f00";
/// `pixwait 12, 0`, `st_tile r4_r5_r6_r7, 0, 255, 0, i32, xyzw`, `stop`.
const STORE: &str = "480c000009110002f0fc00038800";
const STATUS: u64 = 0x9000;
const VAR0: u32 = 32;

fn hex(parts: &[&str]) -> Vec<u8> {
    let s = parts.concat();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn bound(slot: u32, dim: u32) -> BoundTexture {
    BoundTexture {
        slot,
        dim,
        arrayed: false,
        ms: false,
        depth: false,
    }
}

/// 2D textures in the slots 0 and 1, a null one in 2 and a 3D one in 3.
fn bindings() -> Bindings {
    Bindings {
        tile: vec![(0, 0)],
        samples: 1,
        varyings: vec![CfBinding {
            cf_base: 0,
            slot: VAR0,
            offset: 0,
            count: 4,
            smooth: true,
            perspective: false,
        }],
        textures: (0..4).map(|ts| (ts, Class::Float)).collect(),
        null_textures: vec![2],
        bound_textures: vec![
            bound(0, num::DIM_2D),
            bound(1, num::DIM_2D),
            bound(2, num::DIM_2D),
            bound(3, num::DIM_3D),
        ],
        count_steps: true,
        ..Bindings::default()
    }
}

fn made(code: &[&str], b: &Bindings) -> Result<Translation, String> {
    let program = from_parts(&hex(code), None).unwrap();
    translate(&program, Stage::Fragment, b).map_err(|e| e.to_string())
}

/// A plane in the pixel.
fn input(q: &InputAt) -> f32 {
    q.component as f32 + 0.25 * q.frag_coord[0] + 0.5 * q.frag_coord[1]
}

/// The pixel's colour, what it asked of the texture unit, and the word of the
/// status buffer.
fn run(t: &Translation, x: u32, y: u32) -> ([u32; 4], Vec<Sample>, u32) {
    let asked = RefCell::new(Vec::new());
    let sample = |s: &Sample| {
        if !s.neighbour {
            asked.borrow_mut().push(s.clone());
        }
        [s.image, 7, 8, 9]
    };
    let mut push = [0u32; STEPS_PUSH_BYTES as usize / 4];
    push[10] = STATUS as u32;
    let status = Cell::new(0);
    let env = Env {
        frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.5, 1.0],
        sample_id: 0,
        invocation: [x, y, 0],
        uniforms: &[0; 64],
        fetch: &|image, _, _, _| [image, 7, 8, 9],
        read: &|_, _, _, _| [0; 4],
        inputs: &input,
        sample: &sample,
        vertex: [0; 2],
        push: &push,
        memory: &|_| Some(0),
    };
    let store = |at: u64, v: u32| {
        assert_eq!(at, STATUS + DRAW_STATUS_TEXTURE);
        status.set(v);
        true
    };
    let e = exec::run_device(&t.spirv, &env, &store).unwrap();
    let colour = e.outputs.get(&0).copied().unwrap_or([0xdead; 4]);
    (colour, asked.into_inner(), status.get())
}

#[test]
fn the_programs_are_the_instructions_they_are_said_to_be() {
    let program = from_parts(&hex(&[NUMBER, ITER, IF_X, SAMPLE, POP, STORE]), None).unwrap();
    let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
    let text = text.join("\n");
    for want in [
        "imadd    $r12, r3.sx, 2, r2.sx",
        "and      r1l, 3, r12l",
        "iter     r8_r9, cf0",
        "smpf     r4_r5_r6_r7, r1l, ss0, r8, 0, 2d, xyzw, auto_lod",
    ] {
        assert!(text.contains(want), "{want} in\n{text}");
    }
}

/// Each pixel of a quad samples the texture that it names itself, with the
/// gradients of the coordinate over the quad, in straight code and in an `if`.
#[test]
fn neighbours_in_a_quad_sample_different_textures_at_the_gradients_of_the_quad() {
    for code in [
        vec![NUMBER, ITER, SAMPLE, STORE],
        vec![NUMBER, ITER, IF_X, SAMPLE, POP, STORE],
    ] {
        let t = made(&code, &bindings()).unwrap();
        spirv_valid(&t.spirv, &format!("by-register-{}", code.len()));
        assert!(t.interface.checks_textures);
        assert_eq!(t.interface.push_bytes, STEPS_PUSH_BYTES);
        let slots: Vec<u32> = t.interface.textures.iter().map(|i| i.slot).collect();
        assert_eq!(slots, [0, 1], "only what the sample can take");
        for (x, y) in (2..6).flat_map(|x| (0..4).map(move |y| (x, y))) {
            let n = (x + 2 * y) & 3;
            let (colour, asked, status) = run(&t, x, y);
            if n >= 2 {
                // The null texture reads zero, and the 3D one is refused.
                assert_eq!((colour, asked.len()), ([0; 4], 0), "({x}, {y})");
                assert_eq!(status, if n == 3 { 4 } else { 0 }, "({x}, {y})");
                continue;
            }
            let [s] = &asked[..] else {
                panic!("({x}, {y}): {asked:?}")
            };
            assert_eq!((s.kind, s.image), (SampleKind::Explicit, 1 + n));
            assert_eq!(s.grad, Some((vec![0.25; 2], vec![0.5; 2])));
            let u = 0.25 * (x as f32 + 0.5) + 0.5 * (y as f32 + 0.5);
            assert_eq!(s.coord, [u, u + 1.0]);
            assert_eq!((colour, status), ([1 + n, 7, 8, 9], 0), "({x}, {y})");
        }
    }
}

/// Every mode asks of the slot that the register names what it asks of the
/// slot that the instruction names.
#[test]
fn a_number_in_a_register_asks_what_the_slot_itself_does() {
    // Coordinates and levels in `r2` to `r5`, the number in `r20l`.
    const HEAD: &str = "62090000803e620d0000003f62110000003e62150000803d";
    for (smp, dim) in [
        ("3111040800624f01", num::DIM_2D),
        ("3111041400621f01", num::DIM_2D),
        ("3111041400622f01", num::DIM_2D),
        ("3111041400629f01", num::DIM_2D),
        ("3111080000620f01", num::DIM_2D),
        ("3111040000650f01", num::DIM_3D),
        // `smpi`, 2D.
        ("7111440000620f003800", num::DIM_2D),
    ] {
        let mut b = bindings();
        b.null_textures.clear();
        b.bound_textures = (0..4).map(|ts| bound(ts, dim)).collect();
        for n in 0..4 {
            let named = |byte: u32| format!("{}{byte:02x}{}", &smp[..8], &smp[10..]);
            let program = |smp: &str| {
                let number = format!("6250{n:02x}00");
                made(&[HEAD, &number, IF_X, smp, POP, STORE], &b).unwrap()
            };
            let slot = run(&program(&named(n)), 3, 0);
            let register = run(&program(&named(0x40 | 40)), 3, 0);
            assert_eq!(slot, register, "{smp}, {n}");
            assert_eq!(slot.0[0], 1 + n, "{smp}, {n}");
        }
    }
}

/// The probe of a program with a computed texture loads zero there, so its
/// numbers are not checked. A program without the form is not changed.
#[test]
fn only_the_real_form_of_a_draw_with_a_number_in_a_register_checks_it() {
    let code = [NUMBER, ITER, SAMPLE, STORE];
    let mut b = bindings();
    b.computed = Computed::Probe;
    assert!(!made(&code, &b).unwrap().interface.checks_textures);
    let slot = [NUMBER, ITER, "3111100000620f00", STORE];
    let mut plain = bindings();
    plain.bound_textures.clear();
    let (with, without) = (made(&slot, &bindings()), made(&slot, &plain));
    let (with, without) = (with.unwrap(), without.unwrap());
    assert!(!with.interface.checks_textures);
    assert_eq!(with.spirv, without.spirv);
}

#[test]
fn what_a_number_in_a_register_cannot_be_is_refused_by_name() {
    let refused = |smp: &str, b: &Bindings, want: &str| {
        let why = made(&[NUMBER, ITER, smp, STORE], b).unwrap_err();
        assert!(why.contains(want), "{smp}: {why}");
    };
    let none = Bindings {
        bound_textures: Vec::new(),
        ..bindings()
    };
    refused(SAMPLE, &none, "a texture in a register");
    refused("3191100042620f0040000000", &bindings(), "with sparse");
    let many = |n: u32| Bindings {
        textures: (0..n).map(|ts| (ts, Class::Float)).collect(),
        bound_textures: (0..n).map(|ts| bound(ts, num::DIM_2D)).collect(),
        null_textures: Vec::new(),
        native_halves: false,
        ..bindings()
    };
    let most = MAX_REGISTER_TEXTURES as u32;
    made(&[NUMBER, ITER, SAMPLE, STORE], &many(most)).unwrap();
    refused(SAMPLE, &many(most + 1), "33 textures");
    let samples = SAMPLE.repeat(MAX_REGISTER_SAMPLES / MAX_REGISTER_TEXTURES);
    made(&[NUMBER, ITER, &samples, STORE], &many(most)).unwrap();
    refused(&[&samples, SAMPLE].concat(), &many(most), "in the program");
}

/// A comparison takes only the textures whose format is one of a depth.
#[test]
fn a_comparison_chooses_from_the_depth_textures() {
    let mut b = bindings();
    b.null_textures.clear();
    b.bound_textures[1].depth = true;
    // `shadow`, bit 23, with its reference in `r10` (`Zs`).
    let t = made(
        &[
            NUMBER,
            ITER,
            "62290000003f",
            "319190004262010000001400",
            STORE,
        ],
        &b,
    )
    .unwrap();
    let slots: Vec<u32> = t.interface.textures.iter().map(|i| i.slot).collect();
    assert_eq!(slots, [1]);
    assert_eq!(run(&t, 0, 0).2, 1, "number 0 is no depth texture");
    assert_eq!(run(&t, 1, 0).1[0].dref, Some(0.5));
}

/// G2559 (card #3640), `bag_kernel` of #3630 in small: a kernel takes the number
/// of its texture and that of its sampler from registers, and each thread its own.
/// A number that names no texture of the kind reads zero and puts itself plus 1
/// into the kernel's status word.
#[test]
fn a_kernel_takes_a_texture_and_a_sampler_from_registers() {
    #[derive(Default)]
    struct Asked {
        samples: RefCell<Vec<u32>>,
        words: Vec<(u64, u32)>,
    }
    impl DeviceMemory for Asked {
        fn read(&self, _: u64) -> Option<u32> {
            None
        }
        fn write(&mut self, at: u64, value: u32) -> bool {
            self.words.push((at, value));
            true
        }
        fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
            self.samples.borrow_mut().push(q.image);
            Some([q.image, 7, 8, 9])
        }
    }
    // The coordinates in `r8` and `r9`, and the sampler's number in `r0l`.
    const HEAD: &str = "62210000003e62250000003f62000100";
    let sample = "3111100042620f40";
    let code = hex(&[NUMBER, HEAD, sample, "8800"]);
    let program = from_parts(&code, None).unwrap();
    let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
    let text = text.join("\n");
    assert!(text.contains("r1l, r0l, r8, 0, 2d"), "{text}");
    let mut b = bindings();
    b.count_steps = false;
    b.heap_samplers = 4;
    b.local_size = [1, 1, 1];
    let t = translate(&program, Stage::Kernel, &b).unwrap();
    spirv_valid(&t.spirv, "by-register-kernel");
    let slots: Vec<u32> = t.interface.textures.iter().map(|i| i.slot).collect();
    assert_eq!((slots, t.interface.heap_samplers), (vec![0, 1], 4));
    // Each thread of a subgroup can name another sampler: `NonUniform`.
    let marked = |words: &[u32]| words[0] == 3 << 16 | 71 && words[2] == 5300;
    assert!(t.spirv.windows(3).any(marked));
    assert!(t.interface.sampler_per_thread);
    for x in 0..4u32 {
        let grid = Grid {
            groups: [1, 1, 1],
            local: [1, 1, 1],
            limit: None,
        };
        let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
        push[4..10].copy_from_slice(&[4, 0, 1, 0, 1, 0]);
        // The first thread group: thread `x` of the grid.
        push[crate::translate::PUSH_GROUP_BASE as usize / 4] = x;
        push[PUSH_STATUS as usize / 4] = STATUS as u32;
        let mut device = Asked::default();
        exec::dispatch(&t.spirv, &grid, &[0; 64], &push, &mut device).unwrap();
        let want = if x < 2 { vec![1 + x] } else { vec![] };
        assert_eq!(device.samples.into_inner(), want, "{x}");
        let words = match x {
            3 => vec![(STATUS + STATUS_TEXTURE, 4)],
            _ => vec![],
        };
        assert_eq!(device.words, words, "{x}");
    }
}
