//! The harness of GD5 for GZ6 (`hv/docs/plans/phase-asahi/GS1-GPU.md`):
//! the background and end-of-tile programs of every render target format
//! that Mesa's GL driver makes, compiled by Mesa's compiler at the pin of
//! GW2 (`tests/corpus/bg_eot.jsonl`, made by `hv/scripts/agx-oracle.sh`),
//! through the translator's first slices, each result checked.
//!
//! For each distinct program:
//!
//! - D: every instruction decodes, and its line in Mesa's syntax equals the
//!   line of Mesa's own disassembler, address and bytes included;
//! - S: each part is straight code ending at `stop`, with trap padding.
//!
//! For each key that makes it (format, operation, samples):
//!
//! - T: it translates to SPIR-V with the bindings of the key;
//! - V: `spirv-val` accepts the module for Vulkan 1.0, where `spirv-val` is
//!   installed (it is on helios; elsewhere the check says it is skipped);
//! - E: the module, run by [`vmlab_hv_agx::exec`] at a pixel and for every
//!   sample, computes what the operation means for the format: a clear
//!   writes the clear colour of the uniform words clamped to an integer
//!   format's channel widths, a load writes the fetched texel clamped the
//!   same way, and a store writes every sample of the tile into the image.
//!
//! The counts are printed and asserted, so a corpus that shrinks fails.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, Env};
use vmlab_hv_agx::isa::Op;
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, Class, Stage, TEXTURE_BINDING, TILE_BINDING, Translation, translate,
};

/// The counts of the corpus of mesa-26.3.1 (fec8830e).
const KEYS: usize = 801;
const PROGRAMS: usize = 168;
const FORMATS: usize = 89;

fn corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/bg_eot.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn num(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_else(|| panic!("{k}"))
}

/// Check D: our line for each instruction is Mesa's line.
/// The offsets of a part's instructions start at the part, as Mesa's do.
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

/// The channels of a format in RGBA order, with their widths, from its
/// name (`b10g10r10a2_uint` gives 10, 10, 10, 2 for R, G, B, A).
fn channels(format: &str) -> Vec<u32> {
    let spec = format.split('_').next().unwrap();
    let mut widths = [0u32; 4];
    let mut n = 0;
    let bytes = spec.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let w: u32 = spec[start..i].parse().unwrap_or(0);
        let slot = match c {
            'r' => 0,
            'g' => 1,
            'b' => 2,
            'a' | 'x' => 3,
            _ => panic!("{format}: channel {c}"),
        };
        widths[slot] = w;
        n += 1;
    }
    widths[..n].to_vec()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Uint,
    Sint,
    Other,
}

fn kind(format: &str) -> Kind {
    if format.ends_with("_uint") {
        Kind::Uint
    } else if format.ends_with("_sint") {
        Kind::Sint
    } else {
        Kind::Other
    }
}

/// What the tile holds for channel value `v` of a format: an integer clamped
/// to the channel's width and compared on those bits, anything else as it
/// is.
fn expect(kind: Kind, width: u32, v: u32) -> (u32, u32) {
    let mask = if width >= 32 || kind == Kind::Other {
        u32::MAX
    } else {
        (1 << width) - 1
    };
    let value = match kind {
        Kind::Uint if width < 32 => v.min(mask),
        Kind::Sint if width < 32 => {
            let max = (1i64 << (width - 1)) - 1;
            i64::from(v as i32).clamp(-max - 1, max) as u32
        }
        _ => v,
    };
    (value & mask, mask)
}

/// The clear colour of a key: values past the integer ranges, and exact
/// floats.
fn clear_colour(kind: Kind) -> [u32; 4] {
    match kind {
        Kind::Uint => [0x1234_5678, 7, u32::MAX, 1],
        Kind::Sint => [(-200i32) as u32, 100, 0x7fff_ffff, (-1i32) as u32],
        Kind::Other => [0.25f32, 0.5, 0.75, 1.0].map(f32::to_bits),
    }
}

/// The texel a load fetches at (x, y) for sample `s`.
fn texel(kind: Kind, x: u32, y: u32, s: u32) -> [u32; 4] {
    let mut t = [0u32; 4];
    for (c, v) in t.iter_mut().enumerate() {
        let c = c as u32;
        *v = match kind {
            Kind::Uint => 0x0001_2345 + c * 0x111 + s * 7 + x * 3 + y * 5,
            Kind::Sint if c.is_multiple_of(2) => (-(70_000 + c as i32 * 13 + s as i32)) as u32,
            Kind::Sint => 90_000 + c * 17 + s,
            Kind::Other => {
                (0.125 + c as f32 * 0.25 + s as f32 * 0.03125 + x as f32 + y as f32 * 16.0)
                    .to_bits()
            }
        };
    }
    t
}

/// The tile a store reads at (x, y) for sample `s`.
fn tile(x: u32, y: u32, s: u32) -> [u32; 4] {
    [
        0xa000_0000 | x << 8 | y,
        0x0b00 + s,
        0xc0de_0000 + s,
        0x0d0d_0d0d ^ x,
    ]
}

fn spirv_val(words: &[u32], dir: &Path, n: usize) -> Result<(), String> {
    let path = dir.join(format!("m{n}.spv"));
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

/// Check E for one key.
fn check_result(t: &Translation, key: &Value, what: &str) {
    let format = key["format"].as_str().unwrap();
    let op = key["op"].as_str().unwrap();
    let samples = num(key, "samples") as u32;
    let k = kind(format);
    let widths = channels(format);
    let (x, y) = (3u32, 5u32);
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("{what}: no image access") };
    match op {
        "clear" | "load" => {
            assert_eq!(t.stage, Stage::Fragment, "{what}");
            let colour = clear_colour(k);
            let mut uniforms = vec![0u32; t.interface.uniform_halves.div_ceil(2) as usize];
            for (i, c) in colour.iter().enumerate() {
                if let Some(w) = uniforms.get_mut(2 + i) {
                    *w = *c;
                }
            }
            let fetch = |binding: u32, fx: u32, fy: u32, s: u32| -> [u32; 4] {
                assert_eq!(binding, TEXTURE_BINDING, "{what}: the texture of rt 0");
                texel(k, fx, fy, s)
            };
            for s in 0..samples {
                let env = Env {
                    frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
                    sample_id: s as i32,
                    invocation: [0; 3],
                    uniforms: &uniforms,
                    fetch: &fetch,
                    read: &none,
                    inputs: &exec::no_inputs,
                    sample: &exec::no_samples,
                    vertex: [0; 2],
                    push: &[],
                    memory: &exec::no_memory,
                };
                let fx = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{what}: {e}"));
                let out = fx
                    .outputs
                    .get(&0)
                    .unwrap_or_else(|| panic!("{what}: no output for rt 0"));
                let source = if op == "clear" {
                    colour
                } else {
                    texel(k, x, y, if samples > 1 { s } else { 0 })
                };
                for (c, w) in widths.iter().enumerate() {
                    let (want, mask) = expect(k, *w, source[c]);
                    assert_eq!(
                        out[c] & mask,
                        want,
                        "{what} sample {s} channel {c}: {:#x} for {:#x}",
                        out[c],
                        source[c]
                    );
                }
            }
        }
        "store" => {
            assert_eq!(t.stage, Stage::Compute, "{what}");
            let read = |binding: u32, rx: u32, ry: u32, s: u32| -> [u32; 4] {
                assert_eq!(binding, TILE_BINDING, "{what}: the tile of rt 0");
                tile(rx, ry, s)
            };
            let env = Env {
                frag_coord: [0.0; 4],
                sample_id: 0,
                invocation: [x, y, 0],
                uniforms: &[0],
                fetch: &none,
                read: &read,
                inputs: &exec::no_inputs,
                sample: &exec::no_samples,
                vertex: [0; 2],
                push: &[],
                memory: &exec::no_memory,
            };
            let fx = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{what}: {e}"));
            let want: Vec<_> = (0..samples)
                .map(|s| (TEXTURE_BINDING, x, y, s, tile(x, y, s)))
                .collect();
            assert_eq!(fx.writes, want, "{what}");
        }
        _ => panic!("{what}: operation {op}"),
    }
}

#[test]
fn every_background_and_end_of_tile_program_translates_and_computes_its_meaning() {
    let corpus = corpus();
    let validator = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-hv-agx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let mut keys = 0;
    let mut formats = HashSet::new();
    let mut ops: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut instructions = 0;
    let mut validated = HashSet::new();
    let mut failures = Vec::new();

    for p in &corpus {
        let code = hex(p["code"].as_str().unwrap());
        let main = num(p, "main_offset") as usize;
        let has_preamble = p["has_preamble"].as_bool().unwrap();
        let preamble = has_preamble.then(|| num(p, "preamble_offset") as usize);
        let first = &p["keys"][0];
        let name = format!(
            "{} {} x{}",
            first["format"].as_str().unwrap(),
            first["op"].as_str().unwrap(),
            num(first, "samples")
        );

        // S and D.
        let program: Program =
            decode_program(&code, preamble, main).unwrap_or_else(|e| panic!("{name}: {e}"));
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), &name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), &name);
        for ins in program.preamble.iter().flatten().chain(&program.main) {
            instructions += 1;
            *ops.entry(ins.op.name()).or_default() += 1;
            assert_ne!(ins.op, Op::Trap, "{name}: a trap before the stop");
        }

        for key in p["keys"].as_array().unwrap() {
            keys += 1;
            let format = key["format"].as_str().unwrap();
            formats.insert(format.to_string());
            let op = key["op"].as_str().unwrap();
            let samples = num(key, "samples") as u32;
            let what = format!("{format} {op} x{samples}");
            let class = match kind(format) {
                Kind::Uint => Class::Uint,
                Kind::Sint => Class::Sint,
                Kind::Other => Class::Float,
            };
            let bindings = Bindings {
                planes: false,
                tile_place: None,
                tile_before: Vec::new(),
                textures: vec![(0, class)],
                tile: vec![(num(key, "tib_offset") as u32, 0)],
                samples,
                varyings: Vec::new(),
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
            };
            let stage = if op == "store" {
                Stage::Compute
            } else {
                Stage::Fragment
            };
            // T.
            let t = match translate(&program, stage, &bindings) {
                Ok(t) => t,
                Err(e) => {
                    failures.push(format!("{what}: {e}"));
                    continue;
                }
            };
            // V.
            if validator
                && validated.insert(t.spirv.clone())
                && let Err(e) = spirv_val(&t.spirv, &dir, validated.len())
            {
                failures.push(format!("{what}: spirv-val: {e}"));
                continue;
            }
            // E.
            check_result(&t, key, &what);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);

    println!(
        "GZ6 harness: {keys} keys of {} formats, {} distinct programs, {instructions} instructions decoded and matched to Mesa's disassembly",
        formats.len(),
        corpus.len()
    );
    println!("instructions by kind: {ops:?}");
    if validator {
        println!(
            "spirv-val: {} distinct modules accepted for Vulkan 1.0",
            validated.len()
        );
    } else {
        println!("spirv-val: skipped, the tool is not installed on this host");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(keys, KEYS);
    assert_eq!(corpus.len(), PROGRAMS);
    assert_eq!(formats.len(), FORMATS);
}

/// The counts of the layered corpus (GZ26b2b): `corpus.c --layered`, of 1,
/// 2 and 4 samples (GZ26b2d), every format of the corpus.
const LAYERED_KEYS: usize = 801;
const LAYERED_PROGRAMS: usize = 168;

/// The layer a layered program of the harness runs at.
const LAYER: u32 = 2;

/// Check E for one key of the layered corpus (GZ26b2b): a clear is the
/// clear of one layer; a load fetches the texel of the invocation's layer
/// from a 2D array, the layer the third invocation number of a fragment
/// invocation (`Layer`); a store writes the tile into a 2D array image.
/// GZ26b2d: of more than one sample, a load fetches the invocation's
/// sample of the multisampled 2D array, and a store writes every sample.
fn check_layered(t: &Translation, key: &Value, what: &str) {
    let format = key["format"].as_str().unwrap();
    let op = key["op"].as_str().unwrap();
    let samples = num(key, "samples") as u32;
    let k = kind(format);
    let widths = channels(format);
    let (x, y) = (3u32, 5u32);
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("{what}: no image access") };
    match op {
        "clear" => check_result(t, key, what),
        "load" => {
            assert_eq!(t.stage, Stage::Fragment, "{what}");
            assert!(t.interface.layer, "{what}: the load reads the layer");
            assert!(
                t.interface.textures.iter().all(|i| i.arrayed),
                "{what}: the load samples a 2D array"
            );
            assert!(
                t.interface.textures.iter().all(|i| i.ms == (samples > 1)),
                "{what}: the load samples a multisampled image exactly of samples"
            );
            let uniforms = vec![0u32; t.interface.uniform_halves.div_ceil(2).max(1) as usize];
            // The texel of a sample: of the layer, and of the sample.
            let of = |s: u32| texel(k, x, y, LAYER + 4 * s);
            for s in 0..samples {
                let sample = |q: &exec::Sample| -> [u32; 4] {
                    assert_eq!(q.image, TEXTURE_BINDING, "{what}: the texture of rt 0");
                    assert!(q.arrayed, "{what}: a fetch of a 2D array");
                    assert_eq!(q.texel, [x as i32, y as i32, LAYER as i32], "{what}");
                    // Mesa's load fetches each sample in turn and stores
                    // each into its own sample of the tile; the
                    // invocation's output is its own sample's.
                    assert_eq!(q.sample.is_some(), samples > 1, "{what}: the sample");
                    of(q.sample.unwrap_or(0))
                };
                let env = Env {
                    frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
                    sample_id: s as i32,
                    invocation: [0, 0, LAYER],
                    uniforms: &uniforms,
                    fetch: &none,
                    read: &none,
                    inputs: &exec::no_inputs,
                    sample: &sample,
                    vertex: [0; 2],
                    push: &[],
                    memory: &exec::no_memory,
                };
                let fx = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{what}: {e}"));
                let out = fx
                    .outputs
                    .get(&0)
                    .unwrap_or_else(|| panic!("{what}: no output for rt 0"));
                let source = of(s);
                for (c, w) in widths.iter().enumerate() {
                    let (want, mask) = expect(k, *w, source[c]);
                    assert_eq!(out[c] & mask, want, "{what} sample {s} channel {c}");
                }
            }
        }
        "store" => {
            assert_eq!(t.stage, Stage::Compute, "{what}");
            assert!(
                t.interface
                    .images
                    .iter()
                    .chain(&t.interface.tiles)
                    .all(|i| i.arrayed),
                "{what}: the store writes a 2D array"
            );
            let read = |binding: u32, rx: u32, ry: u32, s: u32| -> [u32; 4] {
                assert_eq!(binding, TILE_BINDING, "{what}: the tile of rt 0");
                tile(rx, ry, s)
            };
            let env = Env {
                frag_coord: [0.0; 4],
                sample_id: 0,
                invocation: [x, y, LAYER],
                uniforms: &[0],
                fetch: &none,
                read: &read,
                inputs: &exec::no_inputs,
                sample: &exec::no_samples,
                vertex: [0; 2],
                push: &[],
                memory: &exec::no_memory,
            };
            let fx = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("{what}: {e}"));
            let want: Vec<_> = (0..samples)
                .map(|s| (TEXTURE_BINDING, x, y, s, tile(x, y, s)))
                .collect();
            assert_eq!(fx.writes, want, "{what}");
        }
        _ => panic!("{what}: operation {op}"),
    }
}

/// GZ26b2b: the programs of a layered render pass, of every format Mesa's
/// Vulkan driver renders to (`corpus.c --layered`): each decodes to Mesa's
/// lines (D, S), translates (T), passes `spirv-val` (V) and computes its
/// meaning at a layer that is not the first (E, [`check_layered`]).
#[test]
fn every_layered_background_and_end_of_tile_program_translates_and_computes_its_meaning() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/bg_eot_layered.jsonl");
    let corpus: Vec<Value> = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect();
    let validator = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-hv-agx-layered-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut keys = 0;
    let mut validated = HashSet::new();
    let mut failures = Vec::new();
    for p in &corpus {
        let code = hex(p["code"].as_str().unwrap());
        let main = num(p, "main_offset") as usize;
        let preamble = p["has_preamble"]
            .as_bool()
            .unwrap()
            .then(|| num(p, "preamble_offset") as usize);
        let first = &p["keys"][0];
        let name = format!(
            "{} {} layered",
            first["format"].as_str().unwrap(),
            first["op"].as_str().unwrap()
        );
        let program: Program =
            decode_program(&code, preamble, main).unwrap_or_else(|e| panic!("{name}: {e}"));
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), &name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), &name);
        for key in p["keys"].as_array().unwrap() {
            keys += 1;
            assert_eq!(key["layered"], true, "{name}");
            let format = key["format"].as_str().unwrap();
            let op = key["op"].as_str().unwrap();
            let samples = num(key, "samples") as u32;
            let what = format!("{format} {op} layered x{samples}");
            let class = match kind(format) {
                Kind::Uint => Class::Uint,
                Kind::Sint => Class::Sint,
                Kind::Other => Class::Float,
            };
            let bindings = Bindings {
                textures: vec![(0, class)],
                tile: vec![(num(key, "tib_offset") as u32, 0)],
                samples,
                ..Bindings::default()
            };
            let stage = if op == "store" {
                Stage::Compute
            } else {
                Stage::Fragment
            };
            let t = match translate(&program, stage, &bindings) {
                Ok(t) => t,
                Err(e) => {
                    failures.push(format!("{what}: {e}"));
                    continue;
                }
            };
            if validator
                && validated.insert(t.spirv.clone())
                && let Err(e) = spirv_val(&t.spirv, &dir, validated.len())
            {
                failures.push(format!("{what}: spirv-val: {e}"));
                continue;
            }
            check_layered(&t, key, &what);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "GZ26b2b harness: {keys} layered keys, {} distinct programs; spirv-val {}",
        corpus.len(),
        if validator {
            format!("accepted {} distinct modules", validated.len())
        } else {
            "skipped, the tool is not installed on this host".into()
        }
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(keys, LAYERED_KEYS);
    assert_eq!(corpus.len(), LAYERED_PROGRAMS);
}

/// Check E fails for a program that computes the wrong thing: the clear of
/// `r32_uint`, which does not clamp, checked as the clear of `r8_uint`.
#[test]
fn the_result_check_catches_a_program_of_another_format() {
    let corpus = corpus();
    let find = |format: &str| {
        corpus
            .iter()
            .find(|p| {
                p["keys"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|k| k["format"] == format && k["op"] == "clear" && k["samples"] == 1)
            })
            .unwrap_or_else(|| panic!("{format}"))
    };
    let wide = find("r32_uint");
    let narrow_key = find("r8_uint")["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["format"] == "r8_uint" && k["samples"] == 1)
        .unwrap()
        .clone();
    let code = hex(wide["code"].as_str().unwrap());
    let program = decode_program(&code, None, num(wide, "main_offset") as usize).unwrap();
    let bindings = Bindings {
        planes: false,
        tile_place: None,
        tile_before: Vec::new(),
        textures: vec![(0, Class::Uint)],
        tile: vec![(0, 0)],
        samples: 1,
        varyings: Vec::new(),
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
        heap_samplers: 0,
        pixel_samplers: Vec::new(),
        nearest: Default::default(),
        cubic: Default::default(),
        bound_samplers: 0,
        local_size: [0; 3],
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
    };
    let t = translate(&program, Stage::Fragment, &bindings).unwrap();
    let caught = std::panic::catch_unwind(|| check_result(&t, &narrow_key, "mutant"));
    assert!(caught.is_err(), "an unclamped clear passed as r8_uint");
}
