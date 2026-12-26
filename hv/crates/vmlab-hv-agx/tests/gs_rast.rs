//! The rasterization vertex shaders of GZ19e (#1941): Mesa runs a
//! geometry shader as a kernel that writes the index buffer and as a
//! vertex shader that runs the geometry shader's code again for each
//! vertex it emits (`poly_nir_lower_gs.c`, `create_gs_rast_shader`).
//! `tests/corpus/gs_rast.jsonl` holds that vertex shader of two cases of
//! `dEQP-GLES31.functional.geometry_shading.basic`, as vmlab-hv's debug
//! log printed it on helios: `output_vary_by_texture`, whose count of
//! vertices is the texel its primitive samples from a 4 by 1 texture, and
//! `output_vary_by_uniform`, whose count is a uniform. Each line holds the
//! uniform words before the preamble.
//!
//! The executor runs each as the draw does, over guest memory of four
//! points whose geometry shader inputs are their index, and the module's
//! position and varyings of every vertex the index buffer names are
//! checked against what the GLSL of the case computes. The executor finds
//! a binding by its number alone, so the descriptor set of every binding
//! is checked apart: GZ19e's cause was a vertex module that declared its
//! texture and sampler in set 0, the fragment shader's, where the draw
//! binds nothing of the vertex shader, and RADV sampled what it found
//! there.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, Env, Sample};
use vmlab_hv_agx::program::{Program, from_parts};
use vmlab_hv_agx::spirv::num;
use vmlab_hv_agx::translate::{
    Bindings, Class, PAGE, Stage, TABLE_SECOND, TABLE_TOP, VERTEX_SET, translate,
};

fn corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/gs_rast.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

/// The bytes of a part, from the bytes of each line of the disassembly.
fn code(disasm: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for line in disasm.lines() {
        let mut words = line.split_whitespace();
        let offset = words.next().unwrap().trim_end_matches(':');
        assert_eq!(
            usize::from_str_radix(offset, 16).unwrap(),
            out.len(),
            "{line}"
        );
        let hex = words.next().unwrap();
        for i in (0..hex.len()).step_by(2) {
            out.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
        }
    }
    out
}

fn program(p: &Value) -> Program {
    let main = code(p["main"].as_str().unwrap());
    let pre = p["preamble"].as_str().map(code);
    from_parts(&main, pre.as_deref()).unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
}

fn uniform_words(p: &Value) -> Vec<u32> {
    let s = p["uniforms"].as_str().unwrap();
    (0..s.len())
        .step_by(8)
        .map(|i| {
            let b: Vec<u8> = (0..4)
                .map(|k| u8::from_str_radix(&s[i + 2 * k..i + 2 * k + 2], 16).unwrap())
                .collect();
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        })
        .collect()
}

/// The vertices each primitive emits: 6, 0, the maximum and 10
/// (`VaryingOutputCountShader`), the maximum 128 on Mesa's GL driver for
/// the AGX (256 vertices and 1024 components, of 8 a vertex).
const COUNTS: [u32; 4] = [6, 0, 128, 10];
/// The vertices of one primitive in the index buffer the kernel wrote.
const STRIDE: u32 = 128;
/// The points of the draw.
const POINTS: [[f32; 4]; 4] = [
    [-0.5, -0.5, 0.0, 1.0],
    [0.5, -0.5, 0.0, 1.0],
    [-0.5, 0.5, 0.0, 1.0],
    [0.5, 0.5, 0.0, 1.0],
];
const COLORS: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 1.0],
    [0.0, 1.0, 0.0, 1.0],
    [0.0, 0.0, 1.0, 1.0],
    [1.0, 1.0, 0.0, 1.0],
];

/// The device addresses of the address table of GD4, of its sixteen zero
/// bytes and of the guest memory below 32 MiB, page for page
/// (`translate::vertex`).
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE: u64 = 0x5000_0000;

/// The word at device address `a`: the table that maps the first 32 MiB
/// of GPU addresses onto [`DEVICE`], its zero bytes, and `guest`'s words,
/// zero where it holds none.
fn device_word(guest: &HashMap<u64, u32>, a: u64) -> Option<u32> {
    let second = TABLE + 8 * TABLE_TOP;
    if (TABLE..second + 8 * TABLE_SECOND).contains(&a) {
        let i = (a - TABLE) / 8;
        let e = if i == 0 {
            second
        } else if i >= TABLE_TOP {
            DEVICE + (i - TABLE_TOP) * PAGE
        } else {
            0
        };
        return Some(if a.is_multiple_of(8) {
            e as u32
        } else {
            (e >> 32) as u32
        });
    }
    if (ZERO..ZERO + 16).contains(&a) {
        return Some(0);
    }
    // A load reads the word after each component too (a component at an
    // address that is not a multiple of four is put together from two):
    // the words of a mapped page that `guest` does not hold are zero.
    let va = a.checked_sub(DEVICE)?;
    (va < TABLE_SECOND * PAGE).then(|| guest.get(&va).copied().unwrap_or(0))
}

const CONSTANTS: u64 = 0x10_0000;
const PARAMS: u64 = 0x20_0000;
const VERTEX_PARAMS: u64 = 0x30_0000;
const OUTPUTS: u64 = 0x40_0000;

/// Guest memory: the constants at the first uniform pair (the colours,
/// after the counts of `vary_by_uniform`), the geometry parameters at the
/// second (the primitives of an instance in word 5, the vertex shader's
/// outputs at words 12 and 13 with their two slot masks after them), the
/// vertex parameters at the third (the bits of the primitive index in
/// word 76), and each point's position and index as two slots of 16
/// bytes.
fn memory(uniform_counts: bool) -> HashMap<u64, u32> {
    let mut m = HashMap::new();
    let mut put = |at: u64, v: u32| {
        m.insert(at, v);
    };
    let mut colours = CONSTANTS;
    if uniform_counts {
        for (i, c) in COUNTS.iter().enumerate() {
            put(CONSTANTS + 4 * i as u64, *c);
        }
        colours += 16;
    }
    for (i, c) in COLORS.iter().enumerate() {
        for (k, v) in c.iter().enumerate() {
            put(colours + 16 * i as u64 + 4 * k as u64, v.to_bits());
        }
    }
    for w in 0..32 {
        put(PARAMS + 4 * w, 0);
        put(VERTEX_PARAMS + 4 * w, 0);
    }
    for w in 32..128 {
        put(VERTEX_PARAMS + 4 * w, 0);
    }
    put(PARAMS + 4 * 5, 4);
    put(PARAMS + 4 * 12, OUTPUTS as u32);
    put(PARAMS + 4 * 13, (OUTPUTS >> 32) as u32);
    put(PARAMS + 4 * 14, 1);
    put(PARAMS + 4 * 15, 1);
    put(VERTEX_PARAMS + 4 * 76, 2);
    for (p, pos) in POINTS.iter().enumerate() {
        let slot = OUTPUTS + 32 * p as u64;
        for (k, v) in pos.iter().enumerate() {
            put(slot + 4 * k as u64, v.to_bits());
        }
        put(slot + 16, (p as f32).to_bits());
        for k in 1..4 {
            put(slot + 16 + 4 * k, 0f32.to_bits());
        }
    }
    m
}

/// The case's texture: 4 by 1, texel `i` 1.0 in channel `i` only, sampled
/// at the nearest texel with repeat.
fn texel(q: &Sample) -> [u32; 4] {
    let x = q.coord[0];
    let i = ((x - x.floor()) * 4.0).floor() as usize % 4;
    let mut t = [0f32; 4];
    t[i] = 1.0;
    t.map(f32::to_bits)
}

/// The constant of the case's GLSL, `3.142`, not `PI`.
#[allow(clippy::approx_constant)]
const ANGLE: f32 = 3.142;

/// What the GLSL emits for vertex `k` of primitive `p`.
fn expected(p: usize, k: u32) -> [f32; 4] {
    let n = COUNTS[p] / 2;
    let i = k / 2;
    let angle = (i as f32 + 0.5) / n as f32 * ANGLE;
    let sign = if k.is_multiple_of(2) { 1.0 } else { -1.0 };
    let b = POINTS[p];
    [
        b[0] + angle.cos() * 0.15,
        b[1] + sign * angle.sin() * 0.15,
        b[2],
        b[3],
    ]
}

fn run(p: &Value, uniform_counts: bool) -> Vec<(usize, u32, [u32; 4], Vec<u32>)> {
    let name = p["name"].as_str().unwrap();
    let b = Bindings {
        textures: vec![(0, Class::Float)],
        uvs_outputs: 8,
        uvs_halves: None,
        ..Bindings::default()
    };
    let t = translate(&program(p), Stage::Vertex, &b).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut words = uniform_words(p);
    words[0] = CONSTANTS as u32;
    words[1] = (CONSTANTS >> 32) as u32;
    words[2] = PARAMS as u32;
    words[3] = (PARAMS >> 32) as u32;
    words[4] = VERTEX_PARAMS as u32;
    words[5] = (VERTEX_PARAMS >> 32) as u32;
    let mem = memory(uniform_counts);
    let read = |a: u64| device_word(&mem, a);
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let none = |_, _, _, _| [0u32; 4];
    let mut out = Vec::new();
    for (prim, count) in COUNTS.iter().enumerate() {
        for k in 0..*count {
            let vid = prim as u32 * STRIDE + k;
            let env = Env {
                frag_coord: [0.0; 4],
                sample_id: 0,
                invocation: [0; 3],
                uniforms: &words,
                fetch: &none,
                read: &none,
                inputs: &exec::no_inputs,
                sample: &texel,
                vertex: [vid, 0],
                push: &push,
                memory: &read,
            };
            let e =
                exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{name} vertex {vid}: {e}"));
            let pos = e
                .position
                .unwrap_or_else(|| panic!("{name} vertex {vid}: no position"));
            let mut vary: Vec<_> = e.varyings.iter().map(|(k, v)| (*k, *v)).collect();
            vary.sort_unstable();
            out.push((prim, k, pos, vary.into_iter().map(|(_, v)| v).collect()));
        }
    }
    out
}

/// GZ19e: each vertex of the rasterization shader of both cases is where
/// the GLSL puts it, with its primitive's colour.
#[test]
fn the_rasterization_shader_of_a_geometry_shader_emits_the_vertices_of_its_case() {
    let corpus = corpus();
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let uniform_counts = name == "vary_by_uniform";
        let mut bad = Vec::new();
        for (prim, k, pos, vary) in run(p, uniform_counts) {
            let want = expected(prim, k);
            let got = pos.map(f32::from_bits);
            let close = (0..2).all(|c| (got[c] - want[c]).abs() < 1e-3) && got[3] == want[3];
            let colour: Vec<f32> = vary.iter().map(|v| f32::from_bits(*v)).collect();
            if !close || colour != COLORS[prim] {
                bad.push(format!(
                    "primitive {prim} vertex {k}: {got:?} {colour:?}, want {want:?} {:?}",
                    COLORS[prim]
                ));
            }
        }
        assert!(
            bad.is_empty(),
            "{name}: {} wrong:\n{}",
            bad.len(),
            bad[..bad.len().min(20)].join("\n")
        );
    }
}

/// The descriptor set of each variable `words` decorates with one
/// (`OpDecorate <id> DescriptorSet <set>`).
fn descriptor_sets(words: &[u32]) -> Vec<(u32, u32)> {
    const OP_DECORATE: u32 = 71;
    let mut out = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let (count, opcode) = ((words[at] >> 16) as usize, words[at] & 0xffff);
        assert!(count > 0, "a malformed module at word {at}");
        if opcode == OP_DECORATE && count >= 4 && words[at + 2] == num::DEC_DESCRIPTOR_SET {
            out.push((words[at + 1], words[at + 3]));
        }
        at += count;
    }
    out
}

/// #1941: every binding of a vertex module, its uniform buffer, texture
/// and sampler, is in [`VERTEX_SET`], the set the draw binds the vertex
/// shader's descriptors in; before, the texture and the sampler were in
/// set 0, the fragment shader's.
#[test]
fn a_vertex_module_samples_from_its_own_descriptor_set() {
    for p in &corpus() {
        let name = p["name"].as_str().unwrap();
        let b = Bindings {
            textures: vec![(0, Class::Float)],
            uvs_outputs: 8,
            uvs_halves: None,
            ..Bindings::default()
        };
        let t = translate(&program(p), Stage::Vertex, &b).unwrap_or_else(|e| panic!("{name}: {e}"));
        let sets = descriptor_sets(&t.spirv);
        let want = if name == "vary_by_texture" { 3 } else { 1 };
        assert_eq!(sets.len(), want, "{name}: {sets:?}");
        assert!(
            sets.iter().all(|(_, set)| *set == VERTEX_SET),
            "{name}: {sets:?}"
        );
    }
}
