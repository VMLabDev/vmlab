//! The harness of GD5 for `smpf` and `smpi` with their modes (asahi GZ10c,
//! `hv/docs/plans/phase-asahi/GZ10-REPORT.md` S3): bias, explicit level,
//! gradients, shadow compare, gather, offsets and texel fetch.
//!
//! The corpus is `tests/corpus/sample.jsonl`, the fragment programs of
//! `hv/scripts/agx-oracle/sample.c` compiled by Mesa's AGX compiler at the
//! pin of GW2 with the texture lowerings of the GL driver. Each samples a
//! texture at the coordinate of a smooth varying, in one mode, and writes
//! the result to render target 0.
//!
//! For each program: D, every instruction's line equals Mesa's; S, each
//! part decodes; T, it translates; V, `spirv-val` accepts the module for
//! Vulkan 1.0 where the tool is installed; E, the module, run by the
//! executor at four pixels for each set of uniforms, asks the host's
//! texture unit for exactly the samples the NIR program asks for (the
//! instruction, the image and sampler bindings, the dimension, the
//! coordinate and layer, the reference, the bias, level, gradients and
//! minimum level, the offset, the sample and the component), by a reference
//! written here, and writes what the texture unit answers.
//!
//! The texture unit of the executor answers each request with values made
//! from a hash of the whole request, so a translation that asks for anything
//! else, or writes the wrong components, gives a wrong colour. The filtering
//! itself is the host's (GX5).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, At, DeviceMemory, Env, Grid, InputAt, Sample, SampleKind};
use vmlab_hv_agx::isa::Op;
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::spirv::num;
use vmlab_hv_agx::translate::{
    Bindings, CfBinding, Class, KERNEL_PUSH_BYTES, SAMPLER_BINDING, Stage, TEXTURE_BINDING,
    descriptor_set, translate,
};

/// The programs of the corpus at mesa-26.3.1 (fec8830e).
const PROGRAMS: usize = 43;
/// The w of `FragCoord` at every pixel.
const RHW: f32 = 0.5;
/// The pixels each program runs at.
const PIXELS: [(u32, u32); 4] = [(0, 0), (5, 3), (31, 17), (40, 33)];

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/sample.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

fn num(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_else(|| panic!("{k}"))
}

fn program_of(p: &Value) -> Result<Program, String> {
    let code = hex(p["code"].as_str().unwrap());
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| num(p, "preamble_offset") as usize);
    decode_program(&code, preamble, num(p, "main_offset") as usize).map_err(|e| e.to_string())
}

fn check_disasm(program: &[vmlab_hv_agx::isa::Instr], mesa: &str, what: &str) {
    let ours: Vec<String> = program.iter().map(|i| i.disasm(i.offset)).collect();
    let theirs: Vec<&str> = mesa.lines().collect();
    assert_eq!(
        ours.len(),
        theirs.len(),
        "{what}: ours\n{}\nMesa's\n{mesa}",
        ours.join("\n")
    );
    for (o, t) in ours.iter().zip(&theirs) {
        assert_eq!(o.trim_end(), t.trim_end(), "{what}");
    }
}

fn spirv_val(words: &[u32], dir: &Path, name: &str) -> Result<(), String> {
    let path = dir.join(format!("{name}.spv"));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let out = Command::new("spirv-val")
        .args(["--target-env", "vulkan1.0"])
        .arg(&path)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

fn spirv_val_present() -> bool {
    Command::new("spirv-val").arg("--version").output().is_ok()
}

/// The component type of each texture a program samples (`sample.c`).
fn textures(name: &str) -> Vec<(u32, Class)> {
    match name {
        "tex_two" => vec![(0, Class::Float), (2, Class::Float)],
        "gather_int" => vec![(0, Class::Sint)],
        "txf_uint" => vec![(0, Class::Uint)],
        _ => vec![(0, Class::Float)],
    }
}

fn bindings(p: &Value) -> Bindings {
    let varyings = p["cf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| CfBinding {
            cf_base: num(c, "cf_base") as u32,
            slot: num(c, "slot") as u32,
            offset: num(c, "offset") as u32,
            count: num(c, "count") as u32,
            smooth: c["smooth"].as_bool().unwrap(),
            perspective: c["perspective"].as_bool().unwrap(),
        })
        .collect();
    Bindings {
        planes: false,
        tile_place: None,
        tile_before: Vec::new(),
        textures: textures(p["name"].as_str().unwrap()),
        tile: vec![(num(p, "tib_offset") as u32, 0)],
        samples: 1,
        varyings,
        uvs_point_size: None,
        uvs_layer: None,
        uvs_clip: None,
        position: Default::default(),
        uvs_outputs: 0,
        uvs_halves: None,
        places: None,
        uvs_varyings: false,
        float_targets: Vec::new(),
        half_targets: Vec::new(),
        packed_float_targets: Vec::new(),
        packed_unorm_targets: Vec::new(),
        sint_targets: Vec::new(),
        target_components: Vec::new(),
        local_size: [0; 3],
        heap_samplers: 0,
        pixel_samplers: Vec::new(),
        nearest: Default::default(),
        cubic: Default::default(),
        bound_samplers: 0,
        images: Vec::new(),
        image_loads: Vec::new(),
        local_bytes: 0,
        address_images: Vec::new(),
        computed: Default::default(),
        missed_keys: false,
        table_classes: Vec::new(),
        computed_pbes: Vec::new(),
        call_words: false,
        copies_apart: false,
        tile_threads: false,
        quads: false,
        computed_loads: Vec::new(),
        count_steps: false,
        imageblock: None,
        point_coord: Default::default(),
        null_textures: Vec::new(),
        native_halves: false,
        native_half_fma: false,
        bound_textures: Vec::new(),
        zs_tests: None,
        mark_writes: false,
        image_words: false,
        resumes: false,
        uniform_values: Vec::new(),
    }
}

/// The texture coordinate, VAR0 (location 0), smooth: a plane in the pixel
/// for each component. Anything else the module reads is far off.
fn input(q: &InputAt) -> f32 {
    if q.location != 0 || q.flat || q.noperspective || q.at != At::Center {
        return 1.0e9;
    }
    let (x, y) = (q.frag_coord[0], q.frag_coord[1]);
    match q.component {
        0 => 0.25 + 0.75 * x + 0.125 * y,
        1 => -0.5 + 0.375 * x + 1.25 * y,
        2 => 1.3 + 0.25 * x + 0.5 * y,
        _ => 2.6 + 0.125 * x - 0.0625 * y,
    }
}

/// The uniforms of one run (`sample.c`'s header). u0 and u1 are halves
/// exactly, as the levels and biases they become are 16-bit floats.
#[derive(Clone, Copy, Debug)]
struct Uniforms {
    u0: f32,
    u1: f32,
    u2: f32,
    u3: u32,
}

impl Uniforms {
    fn words(&self) -> Vec<u32> {
        vec![
            0,
            0,
            self.u0.to_bits(),
            self.u1.to_bits(),
            self.u2.to_bits(),
            self.u3,
            0,
            0,
        ]
    }
}

const UNIFORMS: [Uniforms; 4] = [
    Uniforms {
        u0: 1.5,
        u1: -0.25,
        u2: 0.375,
        u3: 2,
    },
    Uniforms {
        u0: -2.75,
        u1: 3.5,
        u2: 0.8125,
        u3: 0,
    },
    Uniforms {
        u0: 0.0,
        u1: 0.5,
        u2: -1.0,
        u3: 3,
    },
    Uniforms {
        u0: 7.25,
        u1: 1.0,
        u2: 1.5,
        u3: 1,
    },
];

/// The answer of the texture unit: four values in eighths from a hash of
/// the request, exact in a half.
fn answer(q: &Sample) -> [u32; 4] {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{q:?}").bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    [0, 1, 2, 3].map(|i| (((h >> (16 * i)) & 0xff) as f32 / 8.0 + i as f32).to_bits())
}

/// What one run must ask and give.
struct Want {
    samples: Vec<Sample>,
    /// The colour of render target 0, as bits.
    colour: [u32; 4],
}

fn layer(f: f32) -> f32 {
    ((f.round_ties_even().max(0.0) as u32) & 0xffff) as f32
}

/// The 4-bit field of a texel offset, as the chip reads it.
fn nibble(v: i32) -> i32 {
    ((v & 0xf) << 28) >> 28
}

/// The meaning of each program of `sample.c` at a pixel.
fn reference(name: &str, x: u32, y: u32, u: Uniforms) -> Want {
    let fc = [x as f32 + 0.5, y as f32 + 0.5, 0.0, RHW];
    let v = [0, 1, 2, 3].map(|c| {
        input(&InputAt {
            location: 0,
            component: c,
            flat: false,
            noperspective: false,
            at: At::Center,
            frag_coord: fc,
        })
    });
    let t = |f: f32| f as i32;
    let (d2, d3, cube) = (num::DIM_2D, num::DIM_3D, num::DIM_CUBE);
    let q = |kind, dim, arrayed, coord: Vec<f32>| {
        let mut s = Sample::new(kind, TEXTURE_BINDING, dim, arrayed);
        s.sampler = Some(SAMPLER_BINDING + 1);
        s.coord = coord;
        s
    };
    let implicit = |dim, coord| q(SampleKind::Implicit, dim, false, coord);
    let explicit = |dim, coord| q(SampleKind::Explicit, dim, false, coord);
    let gather = |component: Option<u32>| {
        let mut s = q(SampleKind::Gather, d2, false, vec![v[0], v[1]]);
        s.component = component;
        s
    };
    let fetch = |dim, arrayed, texel: Vec<i32>| {
        let mut s = Sample::new(SampleKind::Fetch, TEXTURE_BINDING, dim, arrayed);
        s.texel = texel;
        s.level = Some(0);
        s
    };
    let xy = vec![v[0], v[1]];
    let xyz = vec![v[0], v[1], v[2]];
    let txy = vec![t(v[0]), t(v[1])];
    let mut shadow = false;
    let samples: Vec<Sample> = match name {
        "tex_2d" | "tex_half" | "lod_zero" => vec![implicit(d2, xy)],
        "tex_1d" => vec![implicit(d2, vec![v[0], 0.5])],
        "tex_3d" => vec![implicit(d3, xyz)],
        "tex_cube" => vec![implicit(cube, xyz)],
        "tex_2d_array" => vec![q(
            SampleKind::Implicit,
            d2,
            true,
            vec![v[0], v[1], layer(v[2])],
        )],
        "tex_cube_array" => vec![q(
            SampleKind::Implicit,
            cube,
            true,
            vec![v[0], v[1], v[2], layer(v[3])],
        )],
        "tex_two" => {
            let mut b = implicit(d2, xy.clone());
            b.image = TEXTURE_BINDING + 2;
            b.sampler = Some(SAMPLER_BINDING + 2);
            vec![implicit(d2, xy), b]
        }
        "bias" => {
            let mut s = implicit(d2, xy);
            s.bias = Some(u.u0);
            vec![s]
        }
        "bias_min" => {
            let mut s = implicit(d2, xy);
            s.bias = Some(u.u0);
            s.min_lod = Some(u.u1);
            vec![s]
        }
        "lod" | "lod_cube" => {
            let mut s = if name == "lod" {
                explicit(d2, xy)
            } else {
                explicit(cube, xyz)
            };
            s.lod = Some(u.u0);
            vec![s]
        }
        "grad_2d" | "grad_min" | "grad_2d_array" => {
            let mut s = explicit(d2, xy);
            if name == "grad_min" {
                s.grad = Some((vec![u.u0, u.u2], vec![u.u2, u.u0]));
                s.min_lod = Some(u.u1);
            } else {
                s.grad = Some((vec![u.u0, u.u1], vec![u.u1, u.u0]));
            }
            if name == "grad_2d_array" {
                s.arrayed = true;
                s.coord.push(layer(v[2]));
            }
            vec![s]
        }
        "grad_3d" | "offset_grad" => {
            let mut s = explicit(d3, xyz);
            s.grad = Some((vec![u.u0, u.u1, u.u2], vec![u.u2, u.u0, u.u1]));
            if name == "offset_grad" {
                s.offset = Some(vec![3, 0, -1]);
            }
            vec![s]
        }
        "shadow_2d" | "shadow_lod" | "shadow_bias" | "shadow_cube" | "shadow_2d_array"
        | "offset_shadow" => {
            shadow = true;
            let mut s = match name {
                "shadow_lod" => explicit(d2, xy),
                "shadow_cube" => implicit(cube, xyz),
                "shadow_2d_array" => q(
                    SampleKind::Implicit,
                    d2,
                    true,
                    vec![v[0], v[1], layer(v[2])],
                ),
                _ => implicit(d2, xy),
            };
            s.dref = Some(u.u2);
            match name {
                "shadow_lod" => s.lod = Some(u.u0),
                "shadow_bias" => s.bias = Some(u.u0),
                "offset_shadow" => s.offset = Some(vec![-1, 5]),
                _ => {}
            }
            vec![s]
        }
        "gather_r" => vec![gather(Some(0))],
        "gather_g" => vec![gather(Some(1))],
        "gather_a" => vec![gather(Some(3))],
        "gather_int" => vec![gather(Some(2))],
        "gather_shadow" => {
            let mut s = gather(None);
            s.dref = Some(u.u2);
            vec![s]
        }
        "offset" => {
            let mut s = implicit(d2, xy);
            s.offset = Some(vec![1, -2]);
            vec![s]
        }
        "offset_lod" => {
            let mut s = explicit(d2, xy);
            s.lod = Some(u.u0);
            s.offset = Some(vec![-8, 7]);
            vec![s]
        }
        "offset_gather" => {
            let mut s = gather(Some(1));
            s.offset = Some(vec![2, -3]);
            vec![s]
        }
        "offset_gather_u" => {
            let mut s = gather(Some(0));
            let k = u.u3 as i32;
            s.offset = Some(vec![nibble(k), nibble(-k)]);
            vec![s]
        }
        "txf" | "txf_uint" => vec![fetch(d2, false, txy)],
        "txf_lod" => {
            let mut s = fetch(d2, false, txy);
            s.level = Some(u.u3 as i32);
            vec![s]
        }
        "txf_offset" => {
            let mut s = fetch(d2, false, txy);
            s.offset = Some(vec![4, -5]);
            vec![s]
        }
        "txf_array" => vec![fetch(
            d2,
            true,
            vec![t(v[0]), t(v[1]), (t(v[2]) as u32 & 0xffff) as i32],
        )],
        "txf_3d" => vec![fetch(d3, false, vec![t(v[0]), t(v[1]), t(v[2])])],
        "txf_ms" => {
            let mut s = fetch(d2, false, txy);
            s.level = None;
            s.sample = Some(u.u3);
            vec![s]
        }
        // An implicit level in control flow (GZ9d, GR3): the gradients of
        // the coordinate taken where the quad runs together, the sample
        // made at them; a bias scales them by 2^bias.
        "tex_in_branch" | "bias_in_branch" if v[0] < u.u0 => {
            let mut s = explicit(d2, xy.clone());
            let k = if name == "bias_in_branch" {
                u.u1.exp2()
            } else {
                1.0
            };
            let g = |c: u32, dx: f32, dy: f32| {
                let at = |dx: f32, dy: f32| {
                    input(&InputAt {
                        location: 0,
                        component: c,
                        flat: false,
                        noperspective: false,
                        at: At::Center,
                        frag_coord: [fc[0] + dx, fc[1] + dy, fc[2], fc[3]],
                    })
                };
                (at(dx, dy) - at(0.0, 0.0)) * k
            };
            s.grad = Some((
                vec![g(0, 1.0, 0.0), g(1, 1.0, 0.0)],
                vec![g(0, 0.0, 1.0), g(1, 0.0, 1.0)],
            ));
            vec![s]
        }
        "tex_in_branch" | "bias_in_branch" => {
            return Want {
                samples: Vec::new(),
                colour: [u.u2.to_bits(); 4],
            };
        }
        "tex_in_loop" => (0..u.u3 as i32)
            .map(|i| {
                let k = (i + 1) as f32;
                let at = |c: u32, dx: f32, dy: f32| {
                    k * input(&InputAt {
                        location: 0,
                        component: c,
                        flat: false,
                        noperspective: false,
                        at: At::Center,
                        frag_coord: [fc[0] + dx, fc[1] + dy, fc[2], fc[3]],
                    })
                };
                let mut s = explicit(d2, vec![at(0, 0.0, 0.0), at(1, 0.0, 0.0)]);
                s.grad = Some((
                    vec![
                        at(0, 1.0, 0.0) - at(0, 0.0, 0.0),
                        at(1, 1.0, 0.0) - at(1, 0.0, 0.0),
                    ],
                    vec![
                        at(0, 0.0, 1.0) - at(0, 0.0, 0.0),
                        at(1, 0.0, 1.0) - at(1, 0.0, 0.0),
                    ],
                ));
                s
            })
            .collect(),
        other => panic!("no reference for {other}"),
    };
    let answers: Vec<[u32; 4]> = samples.iter().map(answer).collect();
    let colour = if name == "tex_in_loop" {
        // The sum of the answers, from 0, in the order of the loop.
        answers
            .iter()
            .fold([0.0f32; 4], |acc, a| {
                [0, 1, 2, 3].map(|c| acc[c] + f32::from_bits(a[c]))
            })
            .map(f32::to_bits)
    } else if name == "tex_two" {
        let (a, b) = (answers[0], answers[1]);
        [0, 1, 2, 3].map(|c| (f32::from_bits(a[c]) + f32::from_bits(b[c])).to_bits())
    } else if shadow {
        [answers[0][0], 0, 0, 0]
    } else {
        answers[0]
    };
    Want { samples, colour }
}

#[test]
fn the_sampling_programs_decode_translate_and_ask_for_what_they_mean() {
    let corpus = corpus();
    assert_eq!(corpus.len(), PROGRAMS);
    let val = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-agx-sample-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut reached: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut modes: BTreeMap<String, usize> = BTreeMap::new();
    let (mut points, mut validated) = (0, 0);
    let mut failures = Vec::new();
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        // S and D.
        let program = program_of(p).unwrap_or_else(|e| panic!("{name}: S: {e}"));
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);
        for i in program.preamble.iter().flatten().chain(&program.main) {
            *reached.entry(i.op.name()).or_default() += 1;
            if matches!(i.op, Op::Smpf | Op::Smpi) {
                let text = i.disasm(i.offset);
                let lod = [
                    "auto_lod_bias_min",
                    "auto_lod_bias",
                    "auto_lod",
                    "lod_min",
                    "lod_grad_min",
                    "lod_grad",
                ]
                .into_iter()
                .find(|m| text.contains(m));
                for m in lod.into_iter().chain(["shadow", "gather_"]) {
                    if text.contains(m) {
                        *modes.entry(m.to_string()).or_default() += 1;
                    }
                }
            }
        }
        // T.
        let b = bindings(p);
        let t = match translate(&program, Stage::Fragment, &b) {
            Ok(t) => t,
            Err(e) => {
                failures.push(format!("{name}: T: {e}"));
                continue;
            }
        };
        // V.
        if val {
            if let Err(e) = spirv_val(&t.spirv, &dir, name) {
                failures.push(format!("{name}: V: {e}"));
                continue;
            }
            validated += 1;
        }
        // E.
        for u in UNIFORMS {
            let words = u.words();
            for &(x, y) in &PIXELS {
                let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
                // What the neighbour's run up to a derivative asks is not
                // the program's request at this pixel.
                let sample = |q: &Sample| {
                    if !q.neighbour {
                        asked.borrow_mut().push(q.clone());
                    }
                    answer(q)
                };
                // The plain 2D fetch the executor hands to `fetch`.
                let fetch = |binding: u32, fx: u32, fy: u32, extra: u32| {
                    let mut q = Sample::new(SampleKind::Fetch, binding, num::DIM_2D, false);
                    q.texel = vec![fx as i32, fy as i32];
                    if name == "txf_ms" {
                        q.sample = Some(extra);
                    } else {
                        q.level = Some(extra as i32);
                    }
                    sample(&q)
                };
                let none = |_, _, _, _| [0u32; 4];
                let env = Env {
                    frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, RHW],
                    sample_id: 0,
                    invocation: [x, y, 0],
                    uniforms: &words,
                    fetch: &fetch,
                    read: &none,
                    inputs: &input,
                    sample: &sample,
                    vertex: [0; 2],
                    push: &[],
                    memory: &exec::no_memory,
                };
                let want = reference(name, x, y, u);
                match exec::run(&t.spirv, &env) {
                    Ok(e) => {
                        let got = asked.borrow().clone();
                        let out = e.outputs.get(&0).copied().unwrap_or([0; 4]);
                        if got != want.samples {
                            failures.push(format!(
                                "{name} at ({x}, {y}) {u:?}: E: asked\n{got:#?}\nwant\n{:#?}",
                                want.samples
                            ));
                        } else if out != want.colour {
                            failures.push(format!(
                                "{name} at ({x}, {y}) {u:?}: E: colour {out:08x?}, want {:08x?}",
                                want.colour
                            ));
                        } else {
                            points += 1;
                        }
                    }
                    Err(e) => failures.push(format!("{name}: E: {e}")),
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "GZ10c sampling corpus: {} programs, {points} points checked, {validated} validated by spirv-val",
        corpus.len()
    );
    println!("instructions reached: {reached:?}");
    println!("modes reached: {modes:?}");
    let shown: Vec<&String> = failures.iter().take(20).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    for m in [
        "auto_lod",
        "auto_lod_bias",
        "auto_lod_bias_min",
        "lod_min",
        "lod_grad",
        "lod_grad_min",
        "shadow",
        "gather_",
    ] {
        assert!(modes.contains_key(m), "the corpus reaches no {m}");
    }
    for op in [Op::Smpf, Op::Smpi] {
        assert!(reached.contains_key(op.name()), "no {}", op.name());
    }
}

/// `tex_2d` and `lod_zero` (`textureLod` at level 0) are the same code:
/// Mesa writes `auto_lod` for both (`agx_lod_mode_for_nir`), so the
/// translation can only give them one meaning, the implicit level.
#[test]
fn a_sample_at_level_zero_is_the_code_of_an_implicit_level() {
    let corpus = corpus();
    let code = |n: &str| {
        corpus
            .iter()
            .find(|p| p["name"] == n)
            .map(|p| p["code"].as_str().unwrap().to_string())
            .unwrap()
    };
    assert_eq!(code("tex_2d"), code("lod_zero"));
}

/// Corpus program `name` with the `query_lod` bit (31) set on its `smpf`,
/// and its dimension made `dim` where one is given: Mesa's form of
/// `textureQueryLod` (`agx_emit_tex`, GZ28t).
fn level_query(name: &str, dim: Option<u8>) -> (Value, Program) {
    let corpus = corpus();
    let mut p = corpus.into_iter().find(|p| p["name"] == name).unwrap();
    let program = program_of(&p).unwrap();
    let at = program
        .main
        .iter()
        .find(|i| i.op == Op::Smpf)
        .unwrap()
        .offset
        + num(&p, "main_offset") as usize;
    let mut code = hex(p["code"].as_str().unwrap());
    code[at + 3] |= 0x80;
    if let Some(d) = dim {
        code[at + 5] = (code[at + 5] & !7) | d;
    }
    let text: String = code.iter().map(|b| format!("{b:02x}")).collect();
    p["code"] = Value::String(text);
    let program = program_of(&p).unwrap();
    let smpf = program.main.iter().find(|i| i.op == Op::Smpf).unwrap();
    assert!(smpf.disasm(smpf.offset).contains("query_lod"), "{name}");
    (p, program)
}

/// GZ28t: a level query (`query_lod`) is `OpImageQueryLod` at the
/// coordinate, without the layer of an array, through the sampler of the
/// sample, and its first two components are the host's answer, the level
/// the sample would use and the level it computed. A bias (`bias`, the
/// sampler's LOD bias of the Vulkan driver) scales the coordinate by
/// 2^bias, which adds the bias to the level the host computes from its
/// derivatives, and is added to both components of a cube's answer. In a
/// structured part (`bias_in_branch`) the query is taken ahead of the
/// selection, at every pixel, and only its write runs under the flag.
#[test]
fn a_level_query_asks_the_host_for_the_level_at_the_coordinate() {
    let val = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-agx-qlod-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (d2, d3, cube) = (num::DIM_2D, num::DIM_3D, num::DIM_CUBE);
    // The program, the dimension it is made, and the image it queries.
    let cases: [(&str, Option<u8>, u32, bool, usize); 7] = [
        ("tex_2d", None, d2, false, 2),
        ("tex_2d_array", None, d2, true, 2),
        ("tex_3d", None, d3, false, 3),
        ("tex_cube", None, cube, false, 3),
        ("bias", None, d2, false, 2),
        ("bias", Some(6), cube, false, 3),
        ("bias_in_branch", None, d2, false, 2),
    ];
    let mut points = 0;
    for (name, dim, want_dim, arrayed, comps) in cases {
        let what = format!("{name} as dim {want_dim}");
        let (p, program) = level_query(name, dim);
        let t = translate(&program, Stage::Fragment, &bindings(&p))
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        if val {
            spirv_val(&t.spirv, &dir, &format!("qlod_{name}_{want_dim}"))
                .unwrap_or_else(|e| panic!("{what}: {e}"));
        }
        for u in UNIFORMS {
            let words = u.words();
            for &(x, y) in &PIXELS {
                let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
                let sample = |q: &Sample| {
                    if !q.neighbour {
                        asked.borrow_mut().push(q.clone());
                    }
                    answer(q)
                };
                let none = |_, _, _, _| [0u32; 4];
                let fc = [x as f32 + 0.5, y as f32 + 0.5, 0.0, RHW];
                let env = Env {
                    frag_coord: fc,
                    sample_id: 0,
                    invocation: [x, y, 0],
                    uniforms: &words,
                    fetch: &none,
                    read: &none,
                    inputs: &input,
                    sample: &sample,
                    vertex: [0; 2],
                    push: &[],
                    memory: &exec::no_memory,
                };
                let e = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{what}: {e}"));
                let v: Vec<f32> = (0..4)
                    .map(|c| {
                        input(&InputAt {
                            location: 0,
                            component: c,
                            flat: false,
                            noperspective: false,
                            at: At::Center,
                            frag_coord: fc,
                        })
                    })
                    .collect();
                // `bias` takes its bias from u0, `bias_in_branch` from u1.
                let biased = name.starts_with("bias");
                let b = if name == "bias" { u.u0 } else { u.u1 };
                let scale = if biased && want_dim != cube {
                    b.exp2()
                } else {
                    1.0
                };
                let mut q = Sample::new(SampleKind::QueryLod, TEXTURE_BINDING, want_dim, arrayed);
                q.sampler = Some(SAMPLER_BINDING + 1);
                q.coord = v[..comps].iter().map(|c| c * scale).collect();
                let a = answer(&q);
                let add = if biased && want_dim == cube { b } else { 0.0 };
                let lod = [
                    (f32::from_bits(a[0]) + add).to_bits(),
                    (f32::from_bits(a[1]) + add).to_bits(),
                    0,
                    0,
                ];
                // `bias_in_branch` queries where its coordinate's x is
                // below u0, and else writes u2 (its reference).
                let colour = if name == "bias_in_branch" {
                    let taken = reference(name, x, y, u);
                    if taken.samples.is_empty() {
                        taken.colour
                    } else {
                        lod
                    }
                } else {
                    lod
                };
                let at = format!("{what} at ({x}, {y}) {u:?}");
                assert_eq!(*asked.borrow(), vec![q], "{at}");
                let out = e.outputs.get(&0).copied().unwrap_or([0; 4]);
                assert_eq!(out, colour, "{at}");
                points += 1;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("GZ28t level queries: {points} points checked, spirv-val {val}");
}

/// GZ32c (V11): a level query of a texture slot that the bindings name
/// as a null descriptor (`Bindings::null_textures`) is `(0, 0)` in its
/// first two components, of every dimension, biased or not, and asks the
/// host nothing: robustness2 has every query of a null descriptor read 0,
/// where the host's one-texel image would answer a cube's face coordinate
/// with a negative level.
#[test]
fn a_level_query_of_a_null_descriptor_reads_zero() {
    let val = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-agx-qlod-null-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cases: [(&str, Option<u8>); 6] = [
        ("tex_2d", None),
        ("tex_2d_array", None),
        ("tex_3d", None),
        ("tex_cube", None),
        ("bias", None),
        ("bias", Some(6)),
    ];
    let mut points = 0;
    for (name, dim) in cases {
        let what = format!("{name} as dim {dim:?}");
        let (p, program) = level_query(name, dim);
        let mut b = bindings(&p);
        b.null_textures = b.textures.iter().map(|(ts, _)| *ts).collect();
        assert!(!b.null_textures.is_empty(), "{what}");
        let t = translate(&program, Stage::Fragment, &b).unwrap_or_else(|e| panic!("{what}: {e}"));
        if val {
            spirv_val(&t.spirv, &dir, &format!("qlod_null_{name}_{dim:?}"))
                .unwrap_or_else(|e| panic!("{what}: {e}"));
        }
        for u in UNIFORMS {
            let words = u.words();
            for &(x, y) in &PIXELS {
                let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
                let sample = |q: &Sample| {
                    asked.borrow_mut().push(q.clone());
                    answer(q)
                };
                let none = |_, _, _, _| [0u32; 4];
                let fc = [x as f32 + 0.5, y as f32 + 0.5, 0.0, RHW];
                let env = Env {
                    frag_coord: fc,
                    sample_id: 0,
                    invocation: [x, y, 0],
                    uniforms: &words,
                    fetch: &none,
                    read: &none,
                    inputs: &input,
                    sample: &sample,
                    vertex: [0; 2],
                    push: &[],
                    memory: &exec::no_memory,
                };
                let e = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{what}: {e}"));
                let at = format!("{what} at ({x}, {y}) {u:?}");
                assert!(asked.borrow().is_empty(), "{at}: {:?}", asked.borrow());
                let out = e.outputs.get(&0).copied().unwrap_or([1; 4]);
                assert_eq!(out, [0; 4], "{at}");
                points += 1;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("GZ32c null level queries: {points} points checked, spirv-val {val}");
}

/// The `smpf` (or `smpi`) of corpus program `name` alone after `prefix`, its `wait`,
/// then the `stop` and the eight `nop`s of padding after it: a program of
/// a stage with no quad (the preamble after them is left out).
fn sample_alone(name: &str, prefix: &[u8]) -> Program {
    let corpus = corpus();
    let p = corpus.iter().find(|p| p["name"] == name).unwrap();
    let program = program_of(p).unwrap();
    let smpf = program
        .main
        .iter()
        .find(|i| matches!(i.op, Op::Smpf | Op::Smpi))
        .unwrap();
    let stop = program.main.iter().find(|i| i.op == Op::Stop).unwrap();
    let code = hex(p["code"].as_str().unwrap());
    let mut alone = prefix.to_vec();
    alone.extend(&code[smpf.offset..smpf.offset + smpf.len()]);
    alone.extend([0x38, 0x00]);
    alone.extend(&code[stop.offset..stop.offset + 2 + 16]);
    decode_program(&alone, None, 0).unwrap()
}

/// Translates `program` as `stage`, checks it with `spirv-val` where
/// present, runs it on the executor with every uniform word `uniform`, and
/// gives the samples it asked for.
fn samples_without_a_quad(
    program: &Program,
    stage: Stage,
    uniform: f32,
    what: &str,
) -> Vec<Sample> {
    let b = Bindings {
        textures: vec![(0, Class::Float)],
        local_size: [1, 1, 1],
        ..Bindings::default()
    };
    let t = translate(program, stage, &b).unwrap_or_else(|e| panic!("{what}: {e}"));
    if spirv_val_present() {
        let dir = std::env::temp_dir().join(format!("vmlab-agx-lod0-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        spirv_val(&t.spirv, &dir, what).unwrap();
    }
    let words = [uniform.to_bits(); 16];
    if stage == Stage::Kernel {
        // One thread in one group: the grid's size in the push constants.
        let mut device = Asked::default();
        let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
        for c in 0..3 {
            push[4 + 2 * c] = 1;
        }
        let grid = Grid {
            groups: [1, 1, 1],
            local: [1, 1, 1],
            limit: None,
        };
        exec::dispatch(&t.spirv, &grid, &words, &push, &mut device)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        return device.0.into_inner();
    }
    let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
    let sample = |q: &Sample| {
        asked.borrow_mut().push(q.clone());
        [0u32; 4]
    };
    let none = |_, _, _, _| [0u32; 4];
    let zero = |_: &InputAt| 0.0;
    let env = Env {
        frag_coord: [0.0; 4],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &words,
        fetch: &none,
        read: &none,
        inputs: &zero,
        sample: &sample,
        vertex: [0; 2],
        push: &[],
        memory: &exec::no_memory,
    };
    exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{what}: {e}"));
    asked.into_inner()
}

/// A kernel's device: no memory, and a texture unit that keeps what it
/// was asked.
#[derive(Default)]
struct Asked(RefCell<Vec<Sample>>);

impl DeviceMemory for Asked {
    fn read(&self, _: u64) -> Option<u32> {
        None
    }
    fn write(&mut self, _: u64, _: u32) -> bool {
        false
    }
    fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
        self.0.borrow_mut().push(q.clone());
        Some([0; 4])
    }
}

fn assert_level_zero(asked: &[Sample], dref: Option<f32>, what: &str) {
    assert_eq!(asked.len(), 1, "{what}: {asked:?}");
    assert_eq!(asked[0].kind, SampleKind::Explicit, "{what}: {asked:?}");
    assert_eq!(asked[0].lod, Some(0.0), "{what}: {asked:?}");
    assert_eq!(asked[0].grad, None, "{what}: {asked:?}");
    assert_eq!(asked[0].bias, None, "{what}: {asked:?}");
    assert_eq!(asked[0].dref, dref, "{what}: {asked:?}");
}

/// #1915 (GZ19b's H3) and #1934: a vertex shader and a kernel have no quad
/// to take derivatives in, and Mesa writes `auto_lod` both for `texture`
/// and for `textureLod` at level 0. Outside a fragment shader the implicit
/// level is level 0, so the sample of each asks for level 0 explicitly:
/// a geometry shader, which Mesa runs as a kernel, samples so in GZ19's
/// `vary_by_texture` cases.
#[test]
fn a_sample_at_an_implicit_level_without_a_quad_reads_level_zero() {
    // The `mov r2, u4` writes a register the sample does not read: the
    // executor refuses a kernel's load of registers nothing has stored to.
    let program = sample_alone("tex_2d", &shadow_reference());
    for (stage, what) in [
        (Stage::Vertex, "vs_auto_lod"),
        (Stage::Kernel, "cs_auto_lod"),
    ] {
        let asked = samples_without_a_quad(&program, stage, 0.0, what);
        assert_level_zero(&asked, None, what);
    }
}

/// The code of `shadow_2d`'s `mov r2, u4`, the reference of its sample.
fn shadow_reference() -> Vec<u8> {
    let corpus = corpus();
    let p = corpus.iter().find(|p| p["name"] == "shadow_2d").unwrap();
    let main = program_of(p).unwrap().main;
    let mov = main.iter().find(|i| i.op == Op::Mov).unwrap();
    let smpf = main.iter().find(|i| i.op == Op::Smpf).unwrap();
    assert_eq!(smpf.modifier("shadow"), Some(1));
    hex(p["code"].as_str().unwrap())[mov.offset..mov.offset + mov.len()].to_vec()
}

/// N1 of #1915: a shadow sample (`Dref`) at an implicit level in a vertex
/// shader or a kernel is `OpImageSampleDrefExplicitLod` at level 0 with
/// the reference its register holds (`shadow_2d`'s `mov r2, u4`).
#[test]
fn a_shadow_sample_at_an_implicit_level_without_a_quad_reads_level_zero() {
    let program = sample_alone("shadow_2d", &shadow_reference());
    for (stage, what) in [
        (Stage::Vertex, "vs_shadow_lod"),
        (Stage::Kernel, "cs_shadow_lod"),
    ] {
        let asked = samples_without_a_quad(&program, stage, 0.75, what);
        assert_level_zero(&asked, Some(0.75), what);
    }
}

/// The descriptor set and binding of each variable of `spirv` that has
/// both, by the `OpDecorate`s of the module.
fn descriptor_bindings(spirv: &[u32]) -> Vec<(u32, u32)> {
    const OP_DECORATE: u32 = 71;
    let mut sets = BTreeMap::new();
    let mut bindings = BTreeMap::new();
    let mut at = 5;
    while at < spirv.len() {
        let (count, op) = ((spirv[at] >> 16) as usize, spirv[at] & 0xffff);
        assert!(count > 0, "an instruction of no words at {at}");
        if op == OP_DECORATE && count == 4 {
            let (target, decoration, value) = (spirv[at + 1], spirv[at + 2], spirv[at + 3]);
            if decoration == num::DEC_DESCRIPTOR_SET {
                sets.insert(target, value);
            } else if decoration == num::DEC_BINDING {
                bindings.insert(target, value);
            }
        }
        at += count;
    }
    sets.iter()
        .filter_map(|(id, set)| bindings.get(id).map(|binding| (*set, *binding)))
        .collect()
}

/// F6 of GZ28 (#1945): a vertex module's textures and samplers are in the
/// vertex set, beside its uniforms, where the renderer's pipeline layout
/// puts the vertex shader's bindings; a fragment module's and a kernel's
/// in set 0. They were in set 0 in every stage, which in a draw's layout
/// holds the fragment shader's bindings: the host driver crashed building
/// the pipeline of `glsl.texture_functions.texture.sampler2d_fixed_vertex`
/// (lavapipe and RADV, in `vkCreateGraphicsPipelines`), or sampled through
/// a descriptor nothing wrote, and vmlab-hv ended with SIGSEGV.
#[test]
fn the_textures_and_samplers_of_a_module_are_in_the_set_of_its_stage() {
    let program = sample_alone("tex_2d", &shadow_reference());
    let b = Bindings {
        textures: vec![(0, Class::Float)],
        local_size: [1, 1, 1],
        ..Bindings::default()
    };
    assert_eq!(descriptor_set(Stage::Vertex), 1);
    for stage in [Stage::Vertex, Stage::Fragment, Stage::Kernel] {
        let t = translate(&program, stage, &b).unwrap_or_else(|e| panic!("{stage:?}: {e}"));
        let bound = descriptor_bindings(&t.spirv);
        for (what, base) in [
            ("a texture", TEXTURE_BINDING),
            ("a sampler", SAMPLER_BINDING),
        ] {
            assert!(
                bound.iter().any(|(_, b)| (base..base + 64).contains(b)),
                "{stage:?}: no binding of {what}: {bound:?}"
            );
        }
        for (set, binding) in &bound {
            assert_eq!(
                *set,
                descriptor_set(stage),
                "{stage:?}: binding {binding} is in set {set}: {bound:?}"
            );
        }
    }
}

/// A bias outside a fragment shader has no level to add to: the sample of
/// `bias` as a vertex shader and as a kernel is still refused by name.
#[test]
fn a_bias_without_a_quad_is_refused_by_name() {
    let program = sample_alone("bias", &[]);
    let b = Bindings {
        textures: vec![(0, Class::Float)],
        ..Bindings::default()
    };
    for stage in [Stage::Vertex, Stage::Kernel] {
        let e = translate(&program, stage, &b).unwrap_err();
        assert!(
            e.why
                .contains("an implicit level outside a fragment program"),
            "{e}"
        );
    }
}

/// `mov rN, u7`: the 32-bit uniform word 7 into register `n`, the encoding
/// of `offset_gather_u`'s `mov r2, u6` with the uniform and the register
/// changed (GZ28c).
fn mov_from_u7(n: u8) -> [u8; 6] {
    [0x7e, (n << 2) | 1, 0x8e, 0x09, 0x80, 0x00]
}

/// Corpus program `name` with the instruction at main offset `at` (the
/// `ldimm` or `mov` that gives the texel offset operand its constant)
/// replaced by `mov`, so the offset is uniform word 7, which the
/// translation cannot know: a `maintenance8` offset that is not a
/// constant, as Mesa's Vulkan driver writes it (GZ28c).
fn with_offset_from_u7(name: &str, at: usize, mov: [u8; 6]) -> (Value, Program) {
    let corpus = corpus();
    let p = corpus.iter().find(|p| p["name"] == name).unwrap().clone();
    let program = program_of(&p).unwrap();
    let main = num(&p, "main_offset") as usize;
    let old = program.main.iter().find(|i| i.offset == at).unwrap();
    assert_eq!(old.len(), 6, "{name}: {}", old.disasm(old.offset));
    let mut code = hex(p["code"].as_str().unwrap());
    code[main + at..main + at + 6].copy_from_slice(&mov);
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| num(&p, "preamble_offset") as usize);
    let program = decode_program(&code, preamble, main).unwrap();
    let new = program.main.iter().find(|i| i.offset == at).unwrap();
    let text = new.disasm(new.offset);
    assert!(
        text.contains("mov") && text.contains("u7"),
        "{name}: {text}"
    );
    (p, program)
}

/// `spirv-val` for Vulkan 1.0 with `maintenance8`'s `Offset` on any
/// sample (`--allow-offset-texture-operand`).
fn spirv_val_offsets(words: &[u32], name: &str) -> Result<(), String> {
    // A folder of each call's own: the tests run in parallel, and each
    // removes its folder after it.
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vmlab-agx-gz28c-{}-{call}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.spv"));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let out = Command::new("spirv-val")
        .args([
            "--target-env",
            "vulkan1.0",
            "--allow-offset-texture-operand",
        ])
        .arg(&path)
        .output()
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&dir);
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// The texel offsets of the GZ28c tests, x then y, and the word that
/// packs them as the chip reads the operand (4-bit fields, x lowest).
const COMPUTED_OFFSETS: [(i32, i32); 4] = [(-8, 7), (3, -1), (0, 0), (7, -8)];

fn packed(dx: i32, dy: i32) -> u32 {
    ((dx & 0xf) | ((dy & 0xf) << 4)) as u32
}

/// GZ28c (S4 of GZ28-REPORT.md): the compare/offset operand is a register
/// for every form, and Mesa's Vulkan driver writes an offset there that
/// the program computes for `maintenance8`'s `textureOffset` and the like
/// (dEQP's `*_pcoffset` cases). A sample at an explicit level, a shadow
/// sample and a fetch in a fragment shader, their offsets in uniform word
/// 7, each ask the texture unit for the sample their GLSL means: a sample
/// at the offset the word packs (`Offset`, which the interface marks as
/// the host's `maintenance8`), and a fetch of the coordinate plus the
/// offset (no host feature).
#[test]
fn a_computed_offset_outside_a_gather_samples_at_that_offset_in_a_fragment_shader() {
    let val = spirv_val_present();
    for (name, at, mov) in [
        ("offset_lod", 0x8, mov_from_u7(2)),
        ("offset_shadow", 0x14, mov_from_u7(5)),
        ("txf_offset", 0x14, mov_from_u7(0)),
    ] {
        let (p, program) = with_offset_from_u7(name, at, mov);
        let t = translate(&program, Stage::Fragment, &bindings(&p))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let fetch = name == "txf_offset";
        assert_eq!(t.interface.sample_offsets, !fetch, "{name}");
        if val {
            spirv_val_offsets(&t.spirv, name).unwrap_or_else(|e| panic!("{name}: V: {e}"));
        }
        for u in UNIFORMS {
            for (dx, dy) in COMPUTED_OFFSETS {
                let mut words = u.words();
                words[7] = packed(dx, dy);
                for &(x, y) in &PIXELS {
                    let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
                    let sample = |q: &Sample| {
                        if !q.neighbour {
                            asked.borrow_mut().push(q.clone());
                        }
                        answer(q)
                    };
                    let plain = |binding: u32, fx: u32, fy: u32, level: u32| {
                        let mut q = Sample::new(SampleKind::Fetch, binding, num::DIM_2D, false);
                        q.texel = vec![fx as i32, fy as i32];
                        q.level = Some(level as i32);
                        sample(&q)
                    };
                    let none = |_, _, _, _| [0u32; 4];
                    let env = Env {
                        frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, RHW],
                        sample_id: 0,
                        invocation: [x, y, 0],
                        uniforms: &words,
                        fetch: &plain,
                        read: &none,
                        inputs: &input,
                        sample: &sample,
                        vertex: [0; 2],
                        push: &[],
                        memory: &exec::no_memory,
                    };
                    let e = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{name}: {e}"));
                    let mut want = reference(name, x, y, u).samples;
                    if fetch {
                        want[0].offset = None;
                        want[0].texel[0] += dx;
                        want[0].texel[1] += dy;
                    } else {
                        want[0].offset = Some(vec![dx, dy]);
                    }
                    let what = format!("{name} at ({x}, {y}) offset ({dx}, {dy}) {u:?}");
                    assert_eq!(*asked.borrow(), want, "{what}");
                    let a = answer(&want[0]);
                    let colour = if name == "offset_shadow" {
                        [a[0], 0, 0, 0]
                    } else {
                        a
                    };
                    assert_eq!(e.outputs.get(&0).copied(), Some(colour), "{what}");
                }
            }
        }
    }
}

/// GZ28c: the same in a vertex shader (dEQP's `*_pcoffset.*_vertex`
/// cases): `offset_lod`'s sample and `txf_offset`'s fetch alone, after the
/// `mov` of the offset from uniform word 7, ask for level 1.5 at that
/// offset, and for the texel at the offset from the coordinate, which no
/// instruction writes and the executor reads as zero.
#[test]
fn a_computed_offset_outside_a_gather_samples_at_that_offset_in_a_vertex_shader() {
    let val = spirv_val_present();
    for (name, reg) in [("offset_lod", 2), ("txf_offset", 0)] {
        let program = sample_alone(name, &mov_from_u7(reg));
        let b = Bindings {
            textures: vec![(0, Class::Float)],
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Vertex, &b).unwrap_or_else(|e| panic!("{name}: {e}"));
        let fetch = name == "txf_offset";
        assert_eq!(t.interface.sample_offsets, !fetch, "{name}");
        if val {
            spirv_val_offsets(&t.spirv, name).unwrap_or_else(|e| panic!("{name}: V: {e}"));
        }
        for (dx, dy) in COMPUTED_OFFSETS {
            // Word 6's low half is the level of `offset_lod` (1.5 as a
            // 16-bit float), word 7 the offset.
            let mut words = [0u32; 16];
            words[6] = 0x3e00;
            words[7] = packed(dx, dy);
            let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
            let sample = |q: &Sample| {
                asked.borrow_mut().push(q.clone());
                [0u32; 4]
            };
            let plain = |binding: u32, fx: u32, fy: u32, level: u32| {
                let mut q = Sample::new(SampleKind::Fetch, binding, num::DIM_2D, false);
                q.texel = vec![fx as i32, fy as i32];
                q.level = Some(level as i32);
                sample(&q)
            };
            let none = |_, _, _, _| [0u32; 4];
            let zero = |_: &InputAt| 0.0;
            let env = Env {
                frag_coord: [0.0; 4],
                sample_id: 0,
                invocation: [0; 3],
                uniforms: &words,
                fetch: &plain,
                read: &none,
                inputs: &zero,
                sample: &sample,
                vertex: [0; 2],
                push: &[],
                memory: &exec::no_memory,
            };
            exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{name}: {e}"));
            let asked = asked.into_inner();
            let what = format!("{name} offset ({dx}, {dy}): {asked:?}");
            assert_eq!(asked.len(), 1, "{what}");
            if fetch {
                assert_eq!(asked[0].kind, SampleKind::Fetch, "{what}");
                assert_eq!(asked[0].texel, vec![dx, dy], "{what}");
                assert_eq!(asked[0].offset, None, "{what}");
            } else {
                assert_eq!(asked[0].kind, SampleKind::Explicit, "{what}");
                assert_eq!(asked[0].lod, Some(1.5), "{what}");
                assert_eq!(asked[0].offset, Some(vec![dx, dy]), "{what}");
            }
        }
    }
}
