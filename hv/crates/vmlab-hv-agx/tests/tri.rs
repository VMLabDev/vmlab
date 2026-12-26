//! The harness of GD5 for the vertex half of GP-c (asahi GZ7b,
//! `hv/docs/plans/phase-asahi/GZ7-REPORT.md` S2): `load` through the
//! address table, `st_var` for the position, and the pre-shader.
//!
//! The corpus is `tests/corpus/tri.jsonl`, written by
//! `hv/scripts/agx-oracle/tri.c` from Mesa's compiler at the pin of GW2: the
//! vertex and fragment shaders of a one-colour triangle as Mesa's GL driver
//! makes them, each a fast link of Mesa's prolog, the API shader's main
//! part and (for a fragment shader) Mesa's epilog, with the main part's
//! preamble apart, as the USC words name it (the pre-shader). The vertex
//! shaders read a position of 2, 3 or 4 floats from a vertex buffer, one of
//! them through a product of two uniforms that Mesa computes in the
//! pre-shader. The fragment shaders write a constant colour (Mesa's
//! promoted constants) or a uniform one into RGBA8 or BGRA8.
//!
//! GZ9b adds a vertex shader that also writes a colour attribute to its one
//! user varying, and a fragment shader that blends that varying, smoothly
//! interpolated, over the tile with GL's `SRC_ALPHA`, `ONE_MINUS_SRC_ALPHA`;
//! E checks the colour at its UVS place and the blend.
//!
//! For each program: D, every instruction's line of the linked code and of
//! the pre-shader equals Mesa's; S, both decode, each ending at its `stop`;
//! T, it translates; V, `spirv-val` accepts the module (Vulkan 1.2 for one
//! that reads memory by device address, 1.0 otherwise) where the tool is
//! installed; E, the module, run by the executor, computes what the GL
//! shader means: for a vertex shader, at several vertices, `Position` is
//! the attribute in the vertex buffer (with the missing components 0 and 1,
//! scaled for the scaled one, and z moved by the clip control coefficient)
//! and `PointSize` the uniform point size; for a fragment shader, the colour
//! output is the colour.
//!
//! The vertex buffer lies in guest memory across a page boundary, its two
//! pages at device addresses that are not adjacent, and the bytes between
//! the attributes of two vertices are a pattern that is not a float of the
//! buffer, so a translation that does not go through the address table, or
//! uses a wrong stride or a wrong shift, reads wrong values.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, Effects, Env};
use vmlab_hv_agx::isa::{Instr, Op};
use vmlab_hv_agx::program::{Program, from_parts};
use vmlab_hv_agx::translate::{
    Bindings, CfBinding, PAGE, PUSH_BYTES, Stage, TABLE_SECOND, TABLE_TOP, Translation, translate,
    uvs_place,
};

/// The programs of the corpus at mesa-26.3.1 (fec8830e).
const PROGRAMS: usize = 10;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/tri.jsonl");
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
        .then(|| hex(p["preamble"].as_str().unwrap()));
    from_parts(&code, preamble.as_deref()).map_err(|e| e.to_string())
}

fn check_disasm(program: &[Instr], mesa: &str, what: &str) {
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

fn spirv_val(words: &[u32], env: &str, dir: &Path, name: &str) -> Result<(), String> {
    let path = dir.join(format!("{name}.spv"));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let out = Command::new("spirv-val")
        .args(["--target-env", env])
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

/// Device memory as the executor sees it: the address table of GD4 at
/// [`Memory::TABLE`], sixteen zero bytes at [`Memory::ZERO`], and guest pages
/// at device addresses of their own.
pub struct Memory {
    table: Vec<u64>,
    pages: HashMap<u64, Vec<u8>>,
}

impl Memory {
    const TABLE: u64 = 0x1_0000_0000;
    const ZERO: u64 = 0x2_0000_0000;

    /// `pages`: a guest page (its GPU address), the device address it is at,
    /// and its bytes.
    pub fn new(pages: Vec<(u64, u64, Vec<u8>)>) -> Memory {
        let mut table = vec![0u64; TABLE_TOP as usize];
        let mut seconds: HashMap<u64, usize> = HashMap::new();
        let mut by_device = HashMap::new();
        for (va, device, bytes) in pages {
            assert_eq!(bytes.len() as u64, PAGE);
            let chunk = va >> 25;
            let at = *seconds.entry(chunk).or_insert_with(|| {
                let at = table.len();
                table.resize(at + TABLE_SECOND as usize, 0);
                table[chunk as usize] = Self::TABLE + 8 * at as u64;
                at
            });
            table[at + ((va >> 14) & (TABLE_SECOND - 1)) as usize] = device;
            by_device.insert(device, bytes);
        }
        Memory {
            table,
            pages: by_device,
        }
    }

    pub fn push(&self) -> [u32; 4] {
        [
            Self::TABLE as u32,
            (Self::TABLE >> 32) as u32,
            Self::ZERO as u32,
            (Self::ZERO >> 32) as u32,
        ]
    }

    pub fn word(&self, a: u64) -> Option<u32> {
        let end = Self::TABLE + 8 * self.table.len() as u64;
        if (Self::TABLE..end).contains(&a) {
            let e = self.table[((a - Self::TABLE) / 8) as usize];
            return Some(if (a - Self::TABLE).is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (Self::ZERO..Self::ZERO + 16).contains(&a) {
            return Some(0);
        }
        let page = a & !(PAGE - 1);
        let bytes = self.pages.get(&page)?;
        let o = (a - page) as usize;
        Some(u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap()))
    }
}

/// The GPU address of the vertex buffer: 8 bytes before a page boundary, so
/// the first vertex's attribute of 4 floats lies across it.
const VB: u64 = 0x40_0001_3ff8;
/// The device addresses of its two pages, apart and in the other order.
const DEVICE: [u64; 2] = [0x7000_0005_0000, 0x7000_0001_0000];
/// The bytes of guest memory that are no attribute.
const FILL: u32 = 0xdead_beef;
/// The vertex numbers each vertex shader runs at; 20 is past the clamp and
/// reads vertex 0, as Mesa's prolog clamps.
const VERTICES: [u32; 5] = [0, 1, 2, 7, 20];
/// The largest vertex the uniforms let the prolog read.
const CLAMP: u32 = 15;

/// Component `c` of the attribute of vertex `v`: a float that is exact
/// under the operations of the shaders.
fn attribute(v: u32, c: u32) -> f32 {
    v as f32 * 0.25 + c as f32 * 1.5 - 1.0
}

/// Guest memory with the vertex buffer of `stride` bytes and `comps`
/// floats a vertex.
fn vertex_memory(stride: u64, comps: u32) -> Memory {
    let base = VB & !(PAGE - 1);
    let mut bytes = vec![0u8; 2 * PAGE as usize];
    for w in bytes.chunks_mut(4) {
        w.copy_from_slice(&FILL.to_le_bytes());
    }
    for v in 0..=CLAMP {
        for c in 0..comps {
            let at = (VB - base + u64::from(v) * stride + 4 * u64::from(c)) as usize;
            bytes[at..at + 4].copy_from_slice(&attribute(v, c).to_bits().to_le_bytes());
        }
    }
    let (a, b) = bytes.split_at(PAGE as usize);
    Memory::new(vec![
        (base, DEVICE[0], a.to_vec()),
        (base + PAGE, DEVICE[1], b.to_vec()),
    ])
}

/// The uniform words of a vertex shader: the vertex buffer's base and clamp,
/// the clip control coefficient, the point size, and `s` and `t`.
fn vertex_uniforms(p: &Value, clip_z: f32, point_size: f32, s: f32, t: f32) -> Vec<u32> {
    let mut halves = vec![0u16; num(p, "uniforms") as usize + 8];
    let mut put32 = |half: u64, v: u32| {
        halves[half as usize] = v as u16;
        halves[half as usize + 1] = (v >> 16) as u16;
    };
    let base = num(p, "vbo_base");
    put32(base, VB as u32);
    put32(base + 2, (VB >> 32) as u32);
    if p.get("nr_vbos").is_some() {
        // GZ9b: the colour is a second vertex buffer, the same bytes from
        // the colour's offset, with a clamp of its own.
        let colour = num(p, "colour_vbo_base");
        put32(colour, (VB + COLOUR_OFFSET) as u32);
        put32(colour + 2, ((VB + COLOUR_OFFSET) >> 32) as u32);
        for c in p["clamp"].as_array().unwrap() {
            put32(c.as_u64().unwrap(), CLAMP);
        }
    } else {
        put32(base + 4, CLAMP);
    }
    put32(num(p, "clip_z"), clip_z.to_bits());
    put32(num(p, "point_size"), point_size.to_bits());
    put32(num(p, "user"), s.to_bits());
    put32(num(p, "user") + 2, t.to_bits());
    with_rodata(p, &mut halves);
    words(&halves)
}

/// The promoted constants of the program in their uniform halves.
fn with_rodata(p: &Value, halves: &mut Vec<u16>) {
    let rodata = hex(p["rodata"].as_str().unwrap());
    let base = num(p, "rodata_base") as usize;
    if halves.len() < base + rodata.len() / 2 {
        halves.resize(base + rodata.len() / 2, 0);
    }
    for (i, h) in rodata.chunks(2).enumerate() {
        halves[base + i] = u16::from_le_bytes([h[0], h[1]]);
    }
}

fn words(halves: &[u16]) -> Vec<u32> {
    halves
        .chunks(2)
        .map(|h| u32::from(h[0]) | u32::from(*h.get(1).unwrap_or(&0)) << 16)
        .collect()
}

fn none(_: u32, _: u32, _: u32, _: u32) -> [u32; 4] {
    [0; 4]
}

fn run_vertex(
    t: &Translation,
    uniforms: &[u32],
    memory: &Memory,
    vertex: u32,
) -> Result<Effects, String> {
    let push = memory.push();
    let read = |a: u64| memory.word(a);
    let env = Env {
        frag_coord: [0.0; 4],
        sample_id: 0,
        invocation: [0; 3],
        uniforms,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [vertex, 0],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    exec::run(&t.spirv, &env).map_err(|e| e.to_string())
}

/// What the GL vertex shader `gl_Position = vec4(a_pos, ...)` gives at
/// vertex `v`, with the clip control lowering of the GL driver.
fn expected_position(name: &str, comps: u32, v: u32, clip_z: f32, s: f32, t: f32) -> [f32; 4] {
    let v = if v > CLAMP { 0 } else { v };
    let mut p = [0.0, 0.0, 0.0, 1.0];
    for c in 0..comps {
        p[c as usize] = attribute(v, c);
    }
    if name == "pos2_scaled" {
        p[0] *= s * t;
        p[1] *= s * t;
    }
    // nir_lower_clip_halfz_dynamic: z + coefficient * (w - z).
    p[2] += clip_z * (p[3] - p[2]);
    p
}

/// The bindings of a vertex shader: the point size is the last index of its
/// UVS, after the user varyings (`agx_nir_lower_uvs`, GZ9b).
fn vertex_bindings(p: &Value) -> Bindings {
    Bindings {
        uvs_point_size: Some(num(p, "uvs_size") as u32 - 1),
        uvs_layer: None,
        uvs_clip: None,
        position: Default::default(),
        uvs_outputs: num(p, "uvs_size") as u32,
        uvs_halves: None,
        ..Bindings::default()
    }
}

fn fragment_bindings(p: &Value) -> Bindings {
    let varyings = p["cf"]
        .as_array()
        .map(|cf| {
            cf.iter()
                .map(|c| CfBinding {
                    cf_base: num(c, "cf_base") as u32,
                    slot: num(c, "slot") as u32,
                    offset: num(c, "offset") as u32,
                    count: num(c, "count") as u32,
                    smooth: c["smooth"].as_bool().unwrap(),
                    perspective: c["perspective"].as_bool().unwrap(),
                })
                .collect()
        })
        .unwrap_or_default();
    Bindings {
        tile: vec![(num(p, "tib_offset") as u32, 0)],
        samples: p["samples"].as_u64().unwrap_or(1) as u32,
        varyings,
        ..Bindings::default()
    }
}

/// The bytes from a vertex's position to its colour in the buffer of the
/// colour program, and the floats of a vertex there (GZ9b).
const COLOUR_OFFSET: u64 = 8;
const COLOUR_FLOATS: u32 = 6;

/// E of a vertex shader; the failures it finds.
fn check_vertex(p: &Value, t: &Translation) -> Vec<String> {
    let name = p["name"].as_str().unwrap();
    let comps = num(p, "comps") as u32;
    let colour = p.get("nr_vbos").is_some();
    let memory = vertex_memory(num(p, "stride"), if colour { COLOUR_FLOATS } else { comps });
    let mut failures = Vec::new();
    for (clip_z, point_size, s, t_) in [(0.0, 1.0, 1.0, 1.0), (0.5, 3.5, 2.0, 0.75)] {
        let uniforms = vertex_uniforms(p, clip_z, point_size, s, t_);
        for v in VERTICES {
            let what = format!("{name} vertex {v} clip_z {clip_z}");
            match run_vertex(t, &uniforms, &memory, v) {
                Err(e) => failures.push(format!("{what}: {e}")),
                Ok(fx) => {
                    let want = expected_position(name, comps, v, clip_z, s, t_).map(f32::to_bits);
                    if fx.position != Some(want) {
                        failures.push(format!(
                            "{what}: position {:?}, not {:?}",
                            fx.position.map(|p| p.map(f32::from_bits)),
                            want.map(f32::from_bits)
                        ));
                    }
                    if fx.point_size != Some(point_size.to_bits()) {
                        failures.push(format!("{what}: point size {:?}", fx.point_size));
                    }
                    if colour {
                        // The colour, the attribute's floats after the
                        // position, at the UVS place of VAR0's components.
                        let first = num(p, "uvs_varyings") as u32;
                        let read = if v > CLAMP { 0 } else { v };
                        for k in 0..4 {
                            let place = uvs_place(first + k);
                            let want = attribute(read, 2 + k).to_bits();
                            if fx.varyings.get(&place) != Some(&want) {
                                failures.push(format!(
                                    "{what}: colour {k} at {place:?} is {:?}, not {want:#x}",
                                    fx.varyings.get(&place)
                                ));
                            }
                        }
                        if fx.varyings.len() != 4 {
                            failures.push(format!("{what}: varyings {:?}", fx.varyings));
                        }
                    }
                }
            }
        }
    }
    failures
}

/// The varying of the blended program at the pixel, and the tile under it.
const SMOOTH: [f32; 4] = [0.25, 0.5, 0.875, 0.75];
const UNDER: [f32; 4] = [1.0, 0.125, 0.5, 0.5];

/// E of the blended program of smooth colours (GZ9b): the varying, read
/// through its input, over the tile with GL's `SRC_ALPHA`,
/// `ONE_MINUS_SRC_ALPHA`, for colour and alpha alike.
fn check_blend(p: &Value, t: &Translation) -> Vec<String> {
    let name = p["name"].as_str().unwrap();
    let i = &t.interface;
    if i.inputs.len() != 4 || i.inputs.iter().any(|x| x.flat || x.noperspective) {
        return vec![format!("{name}: inputs {:?}", i.inputs)];
    }
    if i.attachments.len() != 1 {
        return vec![format!("{name}: input attachments {:?}", i.attachments)];
    }
    let inputs = |at: &exec::InputAt| SMOOTH[at.component as usize];
    let read = |_: u32, _: u32, _: u32, _: u32| UNDER.map(f32::to_bits);
    let uniforms = vec![0u32; num(p, "uniforms") as usize];
    let push = [];
    let env = Env {
        frag_coord: [3.5, 7.5, 0.25, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &none,
        read: &read,
        inputs: &inputs,
        vertex: [0; 2],
        push: &push,
        memory: &exec::no_memory,
        sample: &exec::no_samples,
    };
    let a = SMOOTH[3];
    let want: Vec<f32> = (0..4)
        .map(|c| SMOOTH[c] * a + UNDER[c] * (1.0 - a))
        .collect();
    match exec::run(&t.spirv, &env) {
        Err(e) => vec![format!("{name}: {e}")],
        Ok(fx) => match fx.outputs.get(&0) {
            Some(got)
                if got
                    .iter()
                    .zip(&want)
                    .all(|(g, w)| (f32::from_bits(*g) - w).abs() < 1e-6) =>
            {
                Vec::new()
            }
            got => vec![format!(
                "{name}: colour {:?}, not {want:?}",
                got.map(|g| g.map(f32::from_bits))
            )],
        },
    }
}

/// The varying of the program shaded per sample at sample `s`, and the
/// tile's sample `s` under it.
fn smooth_at(c: usize, s: u32) -> f32 {
    SMOOTH[c] + 0.03125 * s as f32
}

fn under_at(c: usize, s: u32) -> f32 {
    UNDER[c] * (1.0 - 0.125 * s as f32)
}

/// E of the blended program shaded per sample at four samples (GZ9d): the
/// fast link's loop runs the shader and the epilog once for each sample,
/// `r1l` the bit of the sample, the varying read at the sample its first
/// set bit names and the tile read and written for the samples of the bit
/// only. The host runs one invocation for each sample (the module reads
/// `SampleId`), every iteration of the loop runs in each, and only the
/// iteration of the invocation's own sample writes the tile: so each
/// sample's colour is its varying over its own tile sample.
fn check_per_sample(p: &Value, t: &Translation) -> Vec<String> {
    let name = p["name"].as_str().unwrap();
    let i = &t.interface;
    if i.attachments.len() != 1 || !i.attachments[0].ms {
        return vec![format!("{name}: input attachments {:?}", i.attachments)];
    }
    let mut failures = Vec::new();
    for s in 0..4u32 {
        let inputs = |at: &exec::InputAt| match at.at {
            exec::At::Sample(k) => smooth_at(at.component as usize, k as u32),
            _ => f32::NAN,
        };
        let read = |_: u32, _: u32, _: u32, k: u32| [0, 1, 2, 3].map(|c| under_at(c, k).to_bits());
        let uniforms = vec![0u32; num(p, "uniforms") as usize];
        let env = Env {
            frag_coord: [3.5, 7.5, 0.25, 1.0],
            sample_id: s as i32,
            invocation: [0; 3],
            uniforms: &uniforms,
            fetch: &none,
            read: &read,
            inputs: &inputs,
            vertex: [0; 2],
            push: &[],
            memory: &exec::no_memory,
            sample: &exec::no_samples,
        };
        let a = smooth_at(3, s);
        let want: Vec<f32> = (0..4)
            .map(|c| smooth_at(c, s) * a + under_at(c, s) * (1.0 - a))
            .collect();
        match exec::run(&t.spirv, &env) {
            Err(e) => failures.push(format!("{name} sample {s}: {e}")),
            Ok(fx) => match fx.outputs.get(&0) {
                Some(got)
                    if got
                        .iter()
                        .zip(&want)
                        .all(|(g, w)| (f32::from_bits(*g) - w).abs() < 1e-6) => {}
                got => failures.push(format!(
                    "{name} sample {s}: colour {:?}, not {want:?}",
                    got.map(|g| g.map(f32::from_bits))
                )),
            },
        }
    }
    failures
}

/// E of a fragment shader.
fn check_fragment(p: &Value, t: &Translation) -> Vec<String> {
    let name = p["name"].as_str().unwrap();
    if name == "smooth_blend" {
        return check_blend(p, t);
    }
    if name == "sample_blend" {
        return check_per_sample(p, t);
    }
    let colour = if name == "constant" {
        [0.25f32, 0.5, 0.75, 1.0]
    } else {
        [0.125, 0.375, 0.625, 0.875]
    };
    let mut halves = vec![0u16; num(p, "uniforms") as usize + 8];
    let base = num(p, "colour") as usize;
    for (i, c) in colour.iter().enumerate() {
        halves[base + 2 * i] = c.to_bits() as u16;
        halves[base + 2 * i + 1] = (c.to_bits() >> 16) as u16;
    }
    with_rodata(p, &mut halves);
    let uniforms = words(&halves);
    let push = [];
    let env = Env {
        frag_coord: [3.5, 7.5, 0.25, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0; 2],
        push: &push,
        memory: &exec::no_memory,
        sample: &exec::no_samples,
    };
    match exec::run(&t.spirv, &env) {
        Err(e) => vec![format!("{name}: {e}")],
        Ok(fx) => {
            let mut f = Vec::new();
            if fx.outputs.get(&0) != Some(&colour.map(f32::to_bits)) {
                f.push(format!("{name}: colour {:?}", fx.outputs.get(&0)));
            }
            if fx.sample_mask.is_some_and(|m| m & 1 == 0) {
                f.push(format!(
                    "{name}: the sample is killed ({:?})",
                    fx.sample_mask
                ));
            }
            f
        }
    }
}

#[test]
fn the_shaders_of_a_one_colour_triangle_translate_and_compute_their_meaning() {
    let corpus = corpus();
    assert_eq!(corpus.len(), PROGRAMS, "programs in the corpus");
    let validate = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-agx-tri-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut failures = Vec::new();
    let mut validated = 0;
    let mut reached: HashMap<&'static str, usize> = HashMap::new();
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let vertex = p["stage"] == "vertex";
        let what = format!("{} {name}", p["stage"].as_str().unwrap());
        // S and D
        let program = program_of(p).unwrap_or_else(|e| panic!("{what}: {e}"));
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), &what);
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), &what);
        }
        for i in program.preamble.iter().flatten().chain(&program.main) {
            *reached.entry(i.op.name()).or_default() += 1;
        }
        // T
        let (stage, bindings) = if vertex {
            (Stage::Vertex, vertex_bindings(p))
        } else {
            (Stage::Fragment, fragment_bindings(p))
        };
        let t = match translate(&program, stage, &bindings) {
            Ok(t) => t,
            Err(e) => {
                failures.push(format!("{what}: {e}"));
                continue;
            }
        };
        if vertex {
            assert!(
                t.interface.writes_position && t.interface.writes_point_size,
                "{what}"
            );
            assert_eq!(t.interface.push_bytes, PUSH_BYTES, "{what}");
        }
        // V
        if validate {
            let env = if t.interface.push_bytes > 0 {
                "vulkan1.2"
            } else {
                "vulkan1.0"
            };
            match spirv_val(&t.spirv, env, &dir, name) {
                Ok(()) => validated += 1,
                Err(e) => failures.push(format!("{what}: spirv-val: {e}")),
            }
        }
        // E
        failures.extend(if vertex {
            check_vertex(p, &t)
        } else {
            check_fragment(p, &t)
        });
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "GZ7b corpus: {} programs, {validated} validated by spirv-val, instructions reached: {reached:?}",
        corpus.len()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{failures:#?}",
        failures.len()
    );
    for op in [
        Op::Load,
        Op::StVar,
        Op::UniformStore,
        Op::StTile,
        Op::Iterproj,
        Op::LdTile,
        Op::WhileIcmp,
        Op::JmpAny,
        Op::Ffs,
    ] {
        assert!(
            reached.get(op.name()).copied().unwrap_or(0) > 0,
            "the corpus reaches no {}",
            op.name()
        );
    }
}

#[test]
fn a_wrong_vertex_buffer_stride_is_caught() {
    // E fails a translation that reads the attribute at a wrong address: the
    // program of 4 floats a vertex, run over a buffer of 3 floats and a
    // stride of 20.
    let corpus = corpus();
    let p = corpus.iter().find(|p| p["name"] == "pos4").unwrap();
    let program = program_of(p).unwrap();
    let t = translate(&program, Stage::Vertex, &vertex_bindings(p)).unwrap();
    let memory = vertex_memory(20, 4);
    let uniforms = vertex_uniforms(p, 0.0, 1.0, 1.0, 1.0);
    let fx = run_vertex(&t, &uniforms, &memory, 1).unwrap();
    assert_ne!(
        fx.position,
        Some(expected_position("pos4", 4, 1, 0.0, 1.0, 1.0).map(f32::to_bits))
    );
}
