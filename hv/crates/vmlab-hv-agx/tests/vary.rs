//! The harness of GD5 for slice 4 of GP-c less sampling (asahi GZ9,
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`): `iter`, `iterproj`, `ldcf`,
//! `ld_tile`, `sample_mask` and `zs_emit`.
//!
//! The corpus is `tests/corpus/vary.jsonl`, the fragment programs of
//! `hv/scripts/agx-oracle/vary.c` compiled by Mesa's AGX compiler at the pin
//! of GW2 with the fragment lowerings of the GL driver: varyings smooth,
//! linear, flat, at the centroid, at a sample and at an offset, the z and w
//! of the position, blending through a read of the tile, discards, and
//! depth and stencil writes, one and four samples, and `dfdx` and `dfdy`
//! straight, in 16 bits, in a branch and in a loop (GZ9d).
//!
//! For each program: D, every instruction's line equals Mesa's; S, each
//! part decodes and ends at its `stop`; T, it translates with the
//! coefficient register bindings Mesa reported; V, `spirv-val` accepts the
//! module for Vulkan 1.0 where the tool is installed; E, the module, run by
//! the executor at four pixels for each set of uniforms, computes what the
//! NIR program means, by a reference written here.
//!
//! The executor's inputs are planes in the pixel, different for each
//! location, component, decoration and place of interpolation, so a
//! translation that reads the wrong varying, or reads it flat where it is
//! smooth, or at the centre where it is at the centroid, gives a wrong
//! value. The interpolation itself is the host's (GX5).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, At, Effects, Env, InputAt};
use vmlab_hv_agx::isa::Op;
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, CfBinding, INPUT_ATTACHMENT_BINDING, SLOT_POS, Stage, translate,
};

/// The programs of the corpus at mesa-26.3.1 (fec8830e).
const PROGRAMS: usize = 32;
/// `VARYING_SLOT_VAR0` and `VARYING_SLOT_VAR1`.
const VAR0: u32 = 32;
const VAR1: u32 = 33;
/// The w of `FragCoord` (`1/w` of the clip position) at every pixel.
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
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vary.jsonl");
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
        textures: Vec::new(),
        tile: vec![(num(p, "tib_offset") as u32, 0)],
        samples: num(p, "samples") as u32,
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

/// The location the translation gives a slot: its rank among the slots of
/// the bindings other than the position.
fn location(b: &Bindings, slot: u32) -> u32 {
    let mut slots: Vec<u32> = b
        .varyings
        .iter()
        .map(|v| v.slot)
        .filter(|s| *s != SLOT_POS)
        .collect();
    slots.sort_unstable();
    slots.dedup();
    slots.iter().position(|s| *s == slot).expect("a bound slot") as u32
}

/// The value of every input: a plane in the pixel, apart for each
/// location, component, decoration and place.
fn input(q: &InputAt) -> f32 {
    let at = match q.at {
        At::Center => 0.0,
        At::Centroid => 1000.0,
        At::Sample(s) => 2000.0 + 10.0 * s as f32,
    };
    let (loc, comp) = (q.location as f32, q.component as f32);
    1.0 + 0.5 * comp
        + 4.0 * loc
        + if q.flat { 100.0 } else { 0.0 }
        + if q.noperspective { 200.0 } else { 0.0 }
        + at
        + 0.25 * (1.0 + comp) * q.frag_coord[0]
        + 0.125 * (1.0 + loc) * q.frag_coord[1]
}

/// What the reference reads of a varying.
#[derive(Clone, Copy)]
struct Var {
    slot: u32,
    component: u32,
    flat: bool,
    noperspective: bool,
    at: At,
}

fn smooth(slot: u32, component: u32) -> Var {
    Var {
        slot,
        component,
        flat: false,
        noperspective: false,
        at: At::Center,
    }
}

/// The uniforms of one run (`vary.c`'s header).
#[derive(Clone, Copy, Debug)]
struct Uniforms {
    u0: f32,
    u1: f32,
    provoking: u16,
    tests: u16,
    u2: u32,
}

impl Uniforms {
    fn words(&self) -> Vec<u32> {
        vec![
            0,
            0,
            self.u0.to_bits(),
            self.u1.to_bits(),
            u32::from(self.provoking) | u32::from(self.tests) << 16,
            self.u2,
            0,
            0,
        ]
    }
}

const UNIFORMS: [Uniforms; 4] = [
    Uniforms {
        u0: 5.0,
        u1: 4.0,
        provoking: 0,
        tests: 0,
        u2: 2,
    },
    Uniforms {
        u0: 0.25,
        u1: -0.375,
        provoking: 1,
        tests: 0xff,
        u2: 0x1_0003,
    },
    Uniforms {
        u0: -1000.0,
        u1: 1000.0,
        provoking: 2,
        tests: 0,
        u2: 1,
    },
    Uniforms {
        u0: 0.75,
        u1: 10.0,
        provoking: 1,
        tests: 0xff,
        u2: 0xdead_beef,
    },
];

/// The colour already in the tile: float bits of a value of the pixel and
/// the sample, in [0, 1] for a normalised target.
fn dst(x: u32, y: u32, s: u32, c: usize, unorm: bool) -> f32 {
    let v = ((x * 7 + y * 3 + s * 5 + c as u32 * 11) % 17) as f32 / 16.0;
    if unorm { v } else { v * 4.0 - 1.0 }
}

/// What one run must give.
struct Want {
    colour: [Option<f32>; 4],
    /// The colour as integer bits, for an integer target.
    bits: Option<[u32; 4]>,
    /// The relative tolerance of the colour.
    tol: f32,
    killed: Option<bool>,
    depth: Option<f32>,
    stencil: Option<u32>,
}

impl Want {
    fn colour(c: [f32; 4], tol: f32) -> Want {
        Want {
            colour: c.map(Some),
            bits: None,
            tol,
            killed: None,
            depth: None,
            stencil: None,
        }
    }
}

struct Point<'a> {
    b: &'a Bindings,
    x: u32,
    y: u32,
    sample: u32,
    u: Uniforms,
}

impl Point<'_> {
    fn fc(&self) -> [f32; 4] {
        [self.x as f32 + 0.5, self.y as f32 + 0.5, 0.375, RHW]
    }

    /// The difference of `f` between the pixel's two of the quad in x, at
    /// offsets from the pixel.
    fn across(&self, f: impl Fn(f32, f32) -> f32) -> f32 {
        let first = -((self.x & 1) as f32);
        f(first + 1.0, 0.0) - f(first, 0.0)
    }

    /// The same in y.
    fn down(&self, f: impl Fn(f32, f32) -> f32) -> f32 {
        let first = -((self.y & 1) as f32);
        f(0.0, first + 1.0) - f(0.0, first)
    }

    fn var_at(&self, v: Var, dx: f32, dy: f32) -> f32 {
        let mut fc = self.fc();
        fc[0] += dx;
        fc[1] += dy;
        input(&InputAt {
            location: location(self.b, v.slot),
            component: v.component,
            flat: v.flat,
            noperspective: v.noperspective,
            at: v.at,
            frag_coord: fc,
        })
    }

    fn var(&self, v: Var) -> f32 {
        self.var_at(v, 0.0, 0.0)
    }
}

fn f16_round(v: f32) -> f32 {
    // Through the executor's own conversions is not independent: round by
    // the bits, to nearest even, for normal halves.
    let b = v.to_bits();
    let keep = b & !0x1fff;
    let rest = b & 0x1fff;
    let half = 0x1000;
    let up = rest > half || (rest == half && keep & 0x2000 != 0);
    f32::from_bits(if up { keep + 0x2000 } else { keep })
}

/// The meaning of each program of `vary.c`.
fn reference(name: &str, p: &Point) -> Option<Want> {
    let v4 = |f: &dyn Fn(u32) -> Var| -> [f32; 4] { [0, 1, 2, 3].map(|c| p.var(f(c))) };
    let with = |at: At, noperspective: bool| {
        move |c| Var {
            at,
            noperspective,
            ..smooth(VAR0, c)
        }
    };
    let flat = |slot, c| Var {
        flat: true,
        ..smooth(slot, c)
    };
    let fc = p.fc();
    Some(match name {
        "smooth" => Want::colour(v4(&with(At::Center, false)), 1e-6),
        "noperspective" => Want::colour(v4(&with(At::Center, true)), 1e-6),
        "centroid" => Want::colour(v4(&with(At::Centroid, false)), 1e-6),
        "centroid_noperspective" => Want::colour(v4(&with(At::Centroid, true)), 1e-6),
        "sample2" => Want::colour(v4(&with(At::Sample(2), false)), 1e-6),
        // A sample index past the samples of the pixel is undefined in GL.
        "sample_u" if p.u.u2 >= 4 => return None,
        "sample_u" => Want::colour(v4(&with(At::Sample(p.u.u2 as i32), false)), 1e-6),
        "two_varyings" => {
            let lin = |c| Var {
                noperspective: true,
                ..smooth(VAR1, c)
            };
            Want::colour(
                [
                    p.var(smooth(VAR0, 0)),
                    p.var(smooth(VAR0, 1)),
                    p.var(lin(2)),
                    p.var(lin(3)),
                ],
                1e-6,
            )
        }
        "frag_zw" => Want::colour([fc[2], fc[3], 0.0, 0.0], 0.0),
        "smooth_half" => Want::colour(v4(&with(At::Center, false)).map(f16_round), 1e-3),
        "flat" => Want::colour(v4(&|c| flat(VAR0, c)), 0.0),
        "flat_and_smooth" => Want::colour(
            [
                p.var(flat(VAR0, 0)),
                p.var(flat(VAR0, 1)),
                p.var(smooth(VAR1, 0)),
                p.var(smooth(VAR1, 1)),
            ],
            1e-6,
        ),
        "at_offset" | "at_offset_noperspective" => {
            let noperspective = name.ends_with("noperspective");
            let v = |c| Var {
                noperspective,
                ..smooth(VAR0, c)
            };
            Want::colour(
                [
                    p.var_at(v(0), p.u.u0, p.u.u1),
                    p.var_at(v(1), p.u.u0, p.u.u1),
                    0.0,
                    0.0,
                ],
                1e-4,
            )
        }
        "blend_rgba8" | "blend_rgba16f" | "blend_rgba32f" | "blend_rgba8_ms4" => {
            let unorm = name.contains("rgba8");
            let src = v4(&with(At::Center, false));
            let k = p.u.u0;
            let mut out = [0f32; 4];
            for c in 0..4 {
                let d = dst(p.x, p.y, p.sample, c, unorm);
                let d = if name == "blend_rgba16f" {
                    f16_round(d)
                } else {
                    d
                };
                out[c] = src[c] * k + d * (1.0 - k);
            }
            // A raw 32-bit tile (rgba32f) holds the bits of the float, so
            // the colour compares the same way for every format.
            let tol = if name == "blend_rgba16f" { 2e-3 } else { 1e-5 };
            Want::colour(out, tol)
        }
        "add_r32ui" => {
            let d = [0, 1, 2, 3].map(|c| dst(p.x, p.y, p.sample, c, false).to_bits());
            Want {
                colour: [None; 4],
                bits: Some([d[0].wrapping_add(p.u.u2), d[1] + 1, d[2] + 2, d[3] + 3]),
                tol: 0.0,
                killed: None,
                depth: None,
                stencil: None,
            }
        }
        "discard_if" | "discard_if_tests" | "discard_if_ms4" | "discard_in_branch"
        | "discard_always" | "depth_discard" => {
            let v = v4(&with(At::Center, false));
            let killed = match name {
                "discard_always" => true,
                "discard_in_branch" => v[1] > p.u.u1 && v[0] < p.u.u0,
                _ => v[0] < p.u.u0,
            };
            let mut w = Want::colour(v, 1e-6);
            w.killed = Some(killed);
            if name == "depth_discard" {
                w.depth = Some(v[1]);
            }
            w
        }
        "depth" | "depth_ms4" | "stencil" | "depth_stencil" => {
            let v = v4(&with(At::Center, false));
            let mut w = Want::colour(v, 1e-6);
            if name != "stencil" {
                w.depth = Some(v[2]);
            }
            if name.contains("stencil") {
                w.stencil = Some(p.u.u2 & 0xffff);
            }
            w
        }
        // A derivative is the difference of the two pixels of the quad, as the
        // executor takes it: computed here in the same order, so exact.
        "dfdx" => {
            let x = |dx, dy| p.var_at(smooth(VAR0, 0), dx, dy);
            let y = |dx, dy| p.var_at(smooth(VAR0, 1), dx, dy);
            let z = |dx, dy| p.var_at(smooth(VAR0, 2), dx, dy);
            let w = |dx, dy| p.var_at(smooth(VAR0, 3), dx, dy);
            Want::colour(
                [
                    p.across(x),
                    p.down(y),
                    p.across(|a, b| z(a, b) * z(a, b)),
                    p.down(|a, b| w(a, b) * x(a, b)),
                ],
                1e-6,
            )
        }
        "dfdx_half" => {
            let h = |c, dx, dy| f16_round(p.var_at(smooth(VAR0, c), dx, dy));
            Want::colour(
                [
                    f16_round(p.across(|a, b| h(0, a, b))),
                    f16_round(p.down(|a, b| h(1, a, b))),
                    0.0,
                    0.0,
                ],
                1e-3,
            )
        }
        "dfdx_in_branch" => {
            let x = |dx, dy| p.var_at(smooth(VAR0, 0), dx, dy);
            let y = |dx, dy| p.var_at(smooth(VAR0, 1), dx, dy);
            let taken = |dx, dy| y(dx, dy) > p.u.u1;
            // The quad must take the branch together for the derivative
            // to be defined.
            let parts = |dx, dy| f32::from(u8::from(taken(dx, dy)));
            if p.across(parts) != 0.0 || p.down(parts) != 0.0 {
                return None;
            }
            let v = v4(&with(At::Center, false));
            if !taken(0.0, 0.0) {
                let mut w = Want::colour(v, 1e-6);
                w.killed = Some(false);
                return Some(w);
            }
            let a = p.across(|a, b| x(a, b) * x(a, b));
            let b = p.down(|a, b| x(a, b) * y(a, b));
            let mut w = Want::colour([a, b, v[2], v[3]], 1e-6);
            w.killed = Some(a < p.u.u0);
            w
        }
        "dfdx_in_loop" => {
            // u2 times, a signed count: a += dFdx(x * x * (i + 1)).
            let x = |dx, dy| p.var_at(smooth(VAR0, 0), dx, dy);
            let y = |dx, dy| p.var_at(smooth(VAR0, 1), dx, dy);
            let mut a = 0.0f32;
            for i in 0..(p.u.u2 as i32).max(0) {
                let k = (i + 1) as f32;
                a += p.across(|a, b| x(a, b) * x(a, b) * k);
            }
            Want::colour([a, p.down(y), 0.0, 0.0], 1e-6)
        }
        other => panic!("no reference for {other}"),
    })
}

/// The executor takes a derivative by running the neighbour up to it, so a
/// derivative in a loop of n iterations costs n^2 / 2 runs of the body: a
/// run of `dfdx_in_loop` with more than this many iterations is not made.
const LOOP_LIMIT: i32 = 64;

fn close(got: f32, want: f32, tol: f32) -> bool {
    got == want || (got - want).abs() <= tol * want.abs().max(1.0)
}

/// Check a run against the reference: `Ok(false)` where the program is
/// undefined and nothing is checked.
fn check(name: &str, p: &Point, e: &Effects) -> Result<bool, String> {
    let Some(w) = reference(name, p) else {
        return Ok(false);
    };
    let out = e.outputs.get(&0).copied().unwrap_or([0; 4]);
    match w.bits {
        Some(bits) => {
            if out != bits {
                return Err(format!("colour bits {out:08x?}, want {bits:08x?}"));
            }
        }
        None => {
            for (c, want) in w.colour.iter().enumerate() {
                if let Some(want) = want {
                    let got = f32::from_bits(out[c]);
                    if !close(got, *want, w.tol) {
                        return Err(format!("component {c}: {got}, want {want}"));
                    }
                }
            }
        }
    }
    if let Some(killed) = w.killed {
        let mask = e.sample_mask.ok_or("no SampleMask written")?;
        let bit = 1 << p.sample;
        if (mask & bit == 0) != killed {
            return Err(format!("SampleMask {mask:#x}, want killed {killed}"));
        }
    }
    match (w.depth, e.depth) {
        (Some(want), Some(got)) if close(f32::from_bits(got), want, w.tol) => {}
        (None, None) => {}
        (want, got) => return Err(format!("depth {got:?}, want {want:?}")),
    }
    if e.stencil != w.stencil {
        return Err(format!("stencil {:?}, want {:?}", e.stencil, w.stencil));
    }
    Ok(true)
}

#[test]
fn the_slice_4_programs_decode_translate_and_compute_what_they_mean() {
    let corpus = corpus();
    assert_eq!(corpus.len(), PROGRAMS);
    let val = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-agx-vary-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut reached: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut points, mut validated, mut undefined, mut long_loops) = (0, 0, 0, 0);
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
        let unorm = name.contains("rgba8");
        let ms = b.samples > 1;
        let samples: &[u32] = if ms { &[0, 2] } else { &[0] };
        for u in UNIFORMS {
            let words = u.words();
            if name == "dfdx_in_loop" && u.u2 as i32 > LOOP_LIMIT {
                undefined += PIXELS.len() * samples.len();
                long_loops += PIXELS.len() * samples.len();
                continue;
            }
            for &(x, y) in &PIXELS {
                for &sample in samples {
                    let point = Point {
                        b: &b,
                        x,
                        y,
                        sample,
                        u,
                    };
                    let none = |_, _, _, _| [0u32; 4];
                    let read = |binding: u32, rx: u32, ry: u32, s: u32| -> [u32; 4] {
                        assert_eq!(binding, INPUT_ATTACHMENT_BINDING, "{name}");
                        assert_eq!((rx, ry), (x, y), "{name}: the attachment's pixel");
                        assert_eq!(s, if ms { sample } else { 0 }, "{name}: the sample");
                        [0, 1, 2, 3].map(|c| dst(x, y, s, c, unorm).to_bits())
                    };
                    let env = Env {
                        frag_coord: point.fc(),
                        sample_id: sample as i32,
                        invocation: [x, y, 0],
                        uniforms: &words,
                        fetch: &none,
                        read: &read,
                        inputs: &input,
                        sample: &exec::no_samples,
                        vertex: [0; 2],
                        push: &[],
                        memory: &exec::no_memory,
                    };
                    match exec::run(&t.spirv, &env) {
                        Ok(e) => match check(name, &point, &e) {
                            Ok(true) => points += 1,
                            Ok(false) => undefined += 1,
                            Err(why) => failures.push(format!(
                                "{name} at ({x}, {y}) sample {sample} {u:?}: E: {why}"
                            )),
                        },
                        Err(e) => failures.push(format!("{name}: E: {e}")),
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "GZ9 slice 4 corpus: {} programs, {points} points checked, {undefined} skipped ({} undefined in GL, {long_loops} loops past the executor's limit), {validated} validated by spirv-val",
        corpus.len(),
        undefined - long_loops
    );
    println!("instructions reached: {reached:?}");
    let shown: Vec<&String> = failures.iter().take(30).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    for op in [
        Op::Iter,
        Op::Iterproj,
        Op::Ldcf,
        Op::LdTile,
        Op::SampleMask,
        Op::ZsEmit,
        Op::Dfdx,
        Op::Dfdy,
    ] {
        let n = reached.get(op.name()).copied().unwrap_or(0);
        assert!(n > 0, "the corpus reaches no {}", op.name());
    }
}
