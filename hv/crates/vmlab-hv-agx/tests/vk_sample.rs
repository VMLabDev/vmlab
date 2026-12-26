//! The harness of GD22 for textures by descriptor, the constant case (asahi
//! GZ23, `hv/docs/plans/phase-asahi/GS1-GPU.md`): sampling programs compiled
//! through the front of Mesa's Vulkan driver.
//!
//! The corpus is `tests/corpus/vk_sample.jsonl`: the fragment shaders of
//! `hv/scripts/agx-oracle/vk/`, each made into a graphics pipeline on Mesa's
//! Vulkan driver for the AGX at the pin of GW2, on Mesa's drm-shim, by
//! `hv/scripts/agx-vk-oracle.sh`. The driver binds every texture and
//! sampler by descriptor (GF35): the preamble copies each from the
//! descriptor set into a state slot, or the main part samples it in the
//! memory form, and a sampler whose border the driver emulates is an index
//! into the sampler heap (F1, F2 of GZ21).
//!
//! For each program: D, every instruction's line equals Mesa's; R, the
//! descriptors that rung 1 of GD18 finds are as many as the GLSL samples
//! (its first comment line says how many), and a sampler of a combined
//! image sampler sits 24 bytes after its texture, where the driver's
//! sampled image descriptor keeps it; T, it translates with a sampler heap;
//! V, `spirv-val` accepts the module for Vulkan 1.0 where the tool is
//! installed; E, the module, with the epilog of a render target behind its
//! main part, run by the executor at four pixels for each descriptor set of
//! [`SETS`] in guest memory, asks the host's texture unit for exactly the
//! samples the GLSL means (the image and sampler bindings, the sampler of
//! the heap where the border is emulated, the coordinate, the level, bias,
//! gradients, offset and component, with the sampler's LOD bias of the
//! descriptor applied as Vulkan applies it), by a reference written here,
//! and writes the colour the GLSL makes of the answers.

use std::cell::RefCell;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, Env, Sample, SampleKind};
use vmlab_hv_agx::program::{Program, from_parts};
use vmlab_hv_agx::spirv::num;
use vmlab_hv_agx::translate::{
    Bindings, Class, Computed, DescriptorKind, EMPTY_KEY, HEAP_BINDING, HEAP_FIRST_HANDLE,
    PROBE_BYTES, PROBE_LOST, PROBE_MISSES, PROBE_SLOTS, PROBE_SLOTS_AT, RESIDENCY_WORDS,
    ResidencyLevel, SAMPLER_BINDING, Stage, TABLE_BINDING, TABLE_SECOND, TABLE_TOP,
    TEXTURE_BINDING, computed_samples, cube_face, descriptors, key_address, residency_block,
    table_entries, translate,
};

/// The programs of the corpus at mesa-26.3.1 (fec8830e): the nine of
/// GZ23 and the two of GZ24 whose names start with `pick`.
const PROGRAMS: usize = 9;
const PICK_PROGRAMS: usize = 2;

/// A program of GZ24: a texture at an offset the thread computes.
fn is_pick(p: &Value) -> bool {
    p["name"].as_str().unwrap().starts_with("pick")
}

fn corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vk_sample.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

/// The bytes of a part, from the bytes of each line of Mesa's disassembly.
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

/// The text of a line after its offset and bytes.
fn text(line: &str) -> String {
    let mut words = line.split_whitespace();
    words.next();
    words.next();
    words.collect::<Vec<_>>().join(" ")
}

fn check_disasm(part: &[vmlab_hv_agx::isa::Instr], mesa: &str, what: &str) {
    let ours: Vec<String> = part.iter().map(|i| text(&i.disasm(i.offset))).collect();
    let theirs: Vec<String> = mesa.lines().map(text).collect();
    assert_eq!(ours, theirs, "{what}");
}

fn program(p: &Value) -> Program {
    // The driver links an epilog behind the main part, which writes the
    // tile and stops; the corpus holds the main part alone, so it is
    // given its `stop` here.
    let mut main = code(p["main"].as_str().unwrap());
    main.extend([0x88, 0x00]);
    let pre = p["preamble"].as_str().map(code);
    from_parts(&main, pre.as_deref()).unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
}

/// `// textures <n> samplers <m>`, the first comment of the GLSL.
fn expected(glsl: &str) -> (usize, usize) {
    let line = glsl
        .lines()
        .find(|l| l.starts_with("// textures"))
        .expect("the counts");
    let w: Vec<&str> = line.split_whitespace().collect();
    (w[2].parse().unwrap(), w[4].parse().unwrap())
}

fn spirv_val(words: &[u32], name: &str) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("vk-sample-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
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

#[test]
fn the_vulkan_drivers_sampling_programs_bind_by_descriptor_and_translate() {
    let corpus = corpus();
    assert_eq!(
        corpus.len(),
        PROGRAMS + PICK_PROGRAMS,
        "the corpus has changed"
    );
    let val = Command::new("spirv-val").arg("--version").output().is_ok();
    let mut heaps = 0;
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let prog = program(p);
        // D.
        if let (Some(pre), Some(mesa)) = (&prog.preamble, p["preamble"].as_str()) {
            check_disasm(pre, mesa, &format!("{name} preamble"));
        }
        check_disasm(
            &prog.main[..prog.main.len() - 1],
            p["main"].as_str().unwrap(),
            name,
        );
        // The programs of GZ24 are the third test's.
        if is_pick(p) {
            continue;
        }
        // R.
        let found = descriptors(&prog).unwrap_or_else(|e| panic!("{name}: {e}"));
        let tex: Vec<_> = found
            .iter()
            .filter(|d| d.kind == DescriptorKind::Texture)
            .collect();
        let smp: Vec<_> = found
            .iter()
            .filter(|d| d.kind == DescriptorKind::Sampler)
            .collect();
        let (n_tex, n_smp) = expected(p["glsl"].as_str().unwrap());
        assert_eq!(tex.len(), n_tex, "{name}: textures {found:?}");
        assert!(smp.len() <= n_smp, "{name}: samplers {found:?}");
        if name != "separate" {
            for s in &smp {
                assert!(
                    tex.iter()
                        .any(|t| t.base == s.base && t.offset + 24 == s.offset),
                    "{name}: a sampler not 24 bytes after its texture: {found:?}"
                );
            }
        }
        // T.
        let bindings = Bindings {
            textures: tex.iter().map(|t| (t.slot, Class::Float)).collect(),
            tile: vec![(0, 0)],
            samples: 1,
            heap_samplers: 16,
            ..Bindings::default()
        };
        let t =
            translate(&prog, Stage::Fragment, &bindings).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(t.interface.descriptors, found, "{name}");
        assert_eq!(t.interface.textures.len(), n_tex, "{name}");
        if t.interface.heap_samplers != 0 {
            heaps += 1;
        }
        // V.
        if val {
            spirv_val(&t.spirv, name).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    // The border emulation reaches the heap in the programs that sample
    // with a sampler (F2 of GZ21); it is bound at its own binding.
    assert!(
        heaps > 0,
        "no program indexes the sampler heap at {HEAP_BINDING}"
    );
}

/// The epilog the harness links behind a main part for E: `pixwait 12, 0`,
/// `st_tile r4_r5_r6_r7, 0, 255, 0, i32, xyzw` (the driver's programs leave
/// render target 0 in `r4` to `r7` for its epilog) and `stop`.
const EPILOG: [u8; 14] = [
    0x48, 0x0c, 0x00, 0x00, 0x09, 0x11, 0x00, 0x02, 0xf0, 0xfc, 0x00, 0x03, 0x88, 0x00,
];

/// The pixels each program runs at in E.
const PIXELS: [(u32, u32); 4] = [(0, 0), (5, 3), (31, 17), (40, 63)];

/// The GPU address of the descriptor set, on a page of its own: high bits
/// set, so a base read as 32 bits misses.
const SET: u64 = 0x0000_0012_3456_0000;
/// The device addresses of the address table of GD4, of its sixteen zero
/// bytes and of the page of the set (`translate::vertex`).
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE_PAGE: u64 = 0x5000_0000;

/// The word at device address `a`: the address table that maps the page
/// of [`SET`], its zero bytes, and the set's bytes.
fn device_word(bytes: &[u8], a: u64) -> Option<u32> {
    let second = TABLE + 8 * TABLE_TOP;
    let entry = if (TABLE..TABLE + 8 * (TABLE_TOP + TABLE_SECOND)).contains(&a) {
        let i = (a - TABLE) / 8;
        let e = if i == SET >> 25 {
            second
        } else if i == TABLE_TOP + ((SET >> 14) & (TABLE_SECOND - 1)) {
            DEVICE_PAGE
        } else {
            0
        };
        Some(e)
    } else {
        None
    };
    if let Some(e) = entry {
        return Some(if a.is_multiple_of(8) {
            e as u32
        } else {
            (e >> 32) as u32
        });
    }
    if (ZERO..ZERO + 16).contains(&a) {
        return Some(0);
    }
    let i = usize::try_from(a.checked_sub(DEVICE_PAGE)?).ok()?;
    let w = bytes.get(i..i + 4)?;
    Some(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

/// The sampled image descriptor of the Vulkan driver, 64 bytes for each
/// binding (`hk_descriptor_set.h`): the texture at 0, the sampler at 24,
/// then 16-bit fields, the sampler's index in the heap at 32, the index of
/// its clamp-to-zero twin or a negative number at 34 (the border that the
/// driver emulates, F2 of GZ21) and the sampler's LOD bias as a half at
/// 36, and the border colour at 44 as four words.
#[derive(Clone, Copy, Debug)]
struct Set {
    /// The clamp-to-zero sampler of every binding: negative where the
    /// sampler's border is the chip's own.
    clamp: i16,
    /// The first and last level in word 1 of every texture descriptor
    /// (bits 24 to 27 and 28 to 31).
    levels: (u32, u32),
}

/// The sets of E: no emulated border, a border emulated with the heap's
/// sampler 5 (handle 33: the chip numbers the heap from 28), and one whose
/// handle is past the heap of 16, clamped to its last element (GR8), on a
/// texture of one level.
const SETS: [Set; 3] = [
    Set {
        clamp: -1,
        levels: (0, 3),
    },
    Set {
        clamp: 33,
        levels: (0, 3),
    },
    Set {
        clamp: 68,
        levels: (2, 2),
    },
];

/// The samplers of the heap in E.
const HEAP: u32 = 16;

/// The LOD bias of the sampler of each binding, exact in a half, and its
/// bits.
fn sampler_bias(binding: u32) -> (f32, u16) {
    match binding {
        0 => (1.0, 0x3c00),
        1 => (0.25, 0x3400),
        2 => (0.5, 0x3800),
        _ => (-0.5, 0xb800),
    }
}

/// The border colour of each binding, exact in a float.
fn border(binding: u32) -> [f32; 4] {
    match binding {
        0 => [0.5, 0.25, 1.0, 0.0],
        1 => [0.25, 0.75, 0.5, 1.0],
        2 => [1.0, 0.0, 0.25, 0.5],
        _ => [0.75, 0.5, 0.0, 0.25],
    }
}

/// The bytes of the descriptor set of four bindings.
fn set_bytes(set: Set) -> Vec<u8> {
    let mut b = vec![0u8; 4 * 64];
    for binding in 0..4u32 {
        let at = 64 * binding as usize;
        // Word 1 of the texture, its levels; the rest of the texture and
        // the sampler are the host's (GZ10), not the program's.
        let word1 = (set.levels.0 << 24) | (set.levels.1 << 28);
        b[at + 4..at + 8].copy_from_slice(&word1.to_le_bytes());
        b[at + 32..at + 34].copy_from_slice(&7u16.to_le_bytes());
        b[at + 34..at + 36].copy_from_slice(&set.clamp.to_le_bytes());
        b[at + 36..at + 38].copy_from_slice(&sampler_bias(binding).1.to_le_bytes());
        for (i, c) in border(binding).iter().enumerate() {
            b[at + 44 + 4 * i..at + 48 + 4 * i].copy_from_slice(&c.to_bits().to_le_bytes());
        }
    }
    b
}

/// The answer of the texture unit: four values in eighths from a hash of
/// the request, exact in a half.
fn answer(q: &Sample) -> [u32; 4] {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{q:?}").bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    [0, 1, 2, 3].map(|i| (((h >> (16 * i)) & 0xff) as f32 / 8.0 + i as f32).to_bits())
}

/// The program of E: the main part with [`EPILOG`] behind it.
fn program_with_epilog(p: &Value) -> Program {
    let mut main = code(p["main"].as_str().unwrap());
    main.extend(EPILOG);
    let pre = p["preamble"].as_str().map(code);
    from_parts(&main, pre.as_deref()).unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
}

/// What one run must ask and give.
struct Want {
    samples: Vec<Sample>,
    colour: [u32; 4],
}

/// The meaning of each GLSL program of `agx-oracle/vk/` at a pixel, with
/// the descriptor set `set`. A sample whose sampler has an emulated border
/// is asked twice: with the sampler of the descriptor and with the heap's
/// clamp-to-zero twin, and the colour is the twin's answer plus the border
/// colour times the difference (a gather keeps the twin's component where
/// both agree, else takes the border's).
fn reference(name: &str, x: u32, y: u32, set: Set) -> Want {
    let (u, v) = ((x as f32 + 0.5) / 64.0, (y as f32 + 0.5) / 64.0);
    let heap = (set.clamp >= 0).then(|| {
        let entry = (set.clamp as u32).wrapping_sub(HEAP_FIRST_HANDLE);
        HEAP_BINDING + entry.min(HEAP - 1)
    });
    let f = |a: [u32; 4]| a.map(f32::from_bits);
    let bits = |c: [f32; 4]| c.map(f32::to_bits);
    // One sample of `binding`'s texture in state slot `ts` with its
    // sampler in slot `ss`, and its colour.
    let sample = |q: Sample, binding: u32, ss: u32, gather: bool| -> (Vec<Sample>, [f32; 4]) {
        let mut a = q.clone();
        a.sampler = Some(SAMPLER_BINDING + ss);
        let ra = f(answer(&a));
        match heap {
            None => (vec![a], ra),
            Some(h) => {
                let mut b = q;
                b.sampler = Some(h);
                let rb = f(answer(&b));
                let bc = border(binding);
                let c = if gather {
                    [0, 1, 2, 3].map(|i| if rb[i] == ra[i] { rb[i] } else { bc[2] })
                } else {
                    [0, 1, 2, 3].map(|i| bc[i] * (ra[i] - rb[i]) + rb[i])
                };
                (vec![a, b], c)
            }
        }
    };
    // Every implicit sample of the corpus is in a program with control
    // flow (the border's selection), so the translation takes the
    // gradients of the coordinate ahead of it and asks for the explicit
    // sample at them, a bias b scaling both by 2^b (GR3, GZ9d). The
    // coordinate moves by 1/64 a pixel.
    let implicit = |ts: u32, coord: Vec<f32>, bias: f32, swap: bool| {
        let mut q = Sample::new(
            SampleKind::Explicit,
            TEXTURE_BINDING + ts,
            num::DIM_2D,
            false,
        );
        q.coord = coord;
        let d = (1.0f32 / 64.0) * bias.exp2();
        let (dx, dy) = (vec![d, 0.0], vec![0.0, d]);
        q.grad = Some(if swap { (dy, dx) } else { (dx, dy) });
        q
    };
    let (samples, colour): (Vec<Sample>, [f32; 4]) = match name {
        "tex2d" => sample(
            implicit(0, vec![u, v], sampler_bias(0).0, false),
            0,
            1,
            false,
        ),
        "bias" => sample(
            implicit(0, vec![u, v], 0.75 + sampler_bias(0).0, false),
            0,
            1,
            false,
        ),
        "separate" => sample(
            implicit(0, vec![u, v], sampler_bias(3).0, false),
            3,
            1,
            false,
        ),
        "offset" => {
            let mut q = implicit(0, vec![u, v], sampler_bias(0).0, false);
            q.offset = Some(vec![1, -2]);
            sample(q, 0, 1, false)
        }
        "lod" => {
            let mut q = Sample::new(SampleKind::Explicit, TEXTURE_BINDING, num::DIM_2D, false);
            q.coord = vec![u, v];
            q.lod = Some(1.5 + sampler_bias(1).0);
            sample(q, 1, 1, false)
        }
        "grad" => {
            // The bias scales the gradients by 2 to its power.
            let k = sampler_bias(0).0.exp2();
            let mut q = Sample::new(SampleKind::Explicit, TEXTURE_BINDING, num::DIM_2D, false);
            q.coord = vec![u, v];
            q.grad = Some((vec![0.25 * k, 0.0], vec![0.0, 0.125 * k]));
            sample(q, 0, 1, false)
        }
        "gather" => {
            let mut q = Sample::new(SampleKind::Gather, TEXTURE_BINDING, num::DIM_2D, false);
            q.coord = vec![u, v];
            q.component = Some(2);
            sample(q, 1, 1, true)
        }
        "two" => {
            let (s0, c0) = sample(
                implicit(0, vec![u, v], sampler_bias(0).0, false),
                0,
                1,
                false,
            );
            let (s1, c1) = sample(
                implicit(1, vec![v, u], sampler_bias(1).0, true),
                1,
                2,
                false,
            );
            let c = [0, 1, 2, 3].map(|i| 0.5 * (c0[i] + c1[i]));
            (s0.into_iter().chain(s1).collect(), c)
        }
        "fetch" => {
            // Level 1 of a texture of one level is out of range: the
            // driver moves x to the word list's u11, out of every image.
            let mut q = Sample::new(SampleKind::Fetch, TEXTURE_BINDING, num::DIM_2D, false);
            let fx = if set.levels.0 == set.levels.1 {
                FETCH_OUT as i32
            } else {
                (x & 7) as i32
            };
            q.texel = vec![fx, (y & 7) as i32];
            q.level = Some(1);
            let r = f(answer(&q));
            (vec![q], r)
        }
        other => panic!("no reference for {other}"),
    };
    Want {
        samples,
        colour: bits(colour),
    }
}

/// The word list's u11 of `fetch`: the coordinate the driver gives a fetch
/// at a level the texture lacks.
const FETCH_OUT: u32 = 0x0000_dead;

/// The uniform words of a run: the address of the set in `du8`, and the
/// two constants of `fetch` that the driver put in its word list (the
/// level 1 of the GLSL in u10h, the out-of-range coordinate in u11).
fn uniforms(name: &str) -> Vec<u32> {
    let mut u = vec![0u32; 24];
    u[8] = SET as u32;
    u[9] = (SET >> 32) as u32;
    if name == "fetch" {
        u[10] = 1 << 16;
        u[11] = FETCH_OUT;
    }
    u
}

#[test]
fn the_vulkan_drivers_sampling_programs_ask_for_what_their_glsl_means() {
    // The epilog is the instruction it says it is.
    let ep = from_parts(&EPILOG, None).unwrap();
    assert_eq!(
        text(&ep.main[1].disasm(ep.main[1].offset)),
        "st_tile r4_r5_r6_r7, 0, 255, 0, i32, xyzw"
    );
    let corpus = corpus();
    let (mut points, mut heaped) = (0, 0);
    let mut failures = Vec::new();
    for p in corpus.iter().filter(|p| !is_pick(p)) {
        let name = p["name"].as_str().unwrap();
        let prog = program_with_epilog(p);
        let found = descriptors(&prog).unwrap_or_else(|e| panic!("{name}: {e}"));
        let bindings = Bindings {
            textures: found
                .iter()
                .filter(|d| d.kind == DescriptorKind::Texture)
                .map(|t| (t.slot, Class::Float))
                .collect(),
            tile: vec![(0, 0)],
            samples: 1,
            heap_samplers: HEAP,
            ..Bindings::default()
        };
        let t = match translate(&prog, Stage::Fragment, &bindings) {
            Ok(t) => t,
            Err(e) => {
                failures.push(format!("{name}: T: {e}"));
                continue;
            }
        };
        let words = uniforms(name);
        for set in SETS {
            let bytes = set_bytes(set);
            let memory = |a: u64| device_word(&bytes, a);
            for &(x, y) in &PIXELS {
                let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
                let sample = |q: &Sample| {
                    if !q.neighbour {
                        asked.borrow_mut().push(q.clone());
                    }
                    answer(q)
                };
                let fetch = |binding: u32, fx: u32, fy: u32, level: u32| {
                    let mut q = Sample::new(SampleKind::Fetch, binding, num::DIM_2D, false);
                    q.texel = vec![fx as i32, fy as i32];
                    q.level = Some(level as i32);
                    sample(&q)
                };
                let none = |_, _, _, _| [0u32; 4];
                let env = Env {
                    frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
                    sample_id: 0,
                    invocation: [x, y, 0],
                    uniforms: &words,
                    fetch: &fetch,
                    read: &none,
                    inputs: &exec::no_inputs,
                    sample: &sample,
                    vertex: [0; 2],
                    push: &[TABLE as u32, 0, ZERO as u32, 0],
                    memory: &memory,
                };
                let want = reference(name, x, y, set);
                match exec::run(&t.spirv, &env) {
                    Ok(e) => {
                        let got = asked.borrow().clone();
                        let out = e.outputs.get(&0).copied().unwrap_or([0; 4]);
                        if got != want.samples {
                            failures.push(format!(
                                "{name} at ({x}, {y}) {set:?}: E: asked\n{got:?}\nwant\n{:?}",
                                want.samples
                            ));
                        } else if out != want.colour {
                            failures.push(format!(
                                "{name} at ({x}, {y}) {set:?}: E: colour {out:08x?}, want {:08x?}",
                                want.colour
                            ));
                        } else {
                            points += 1;
                            if got
                                .iter()
                                .any(|q| q.sampler.is_some_and(|s| s >= HEAP_BINDING))
                            {
                                heaped += 1;
                            }
                        }
                    }
                    Err(e) => failures.push(format!("{name} at ({x}, {y}) {set:?}: E: {e}")),
                }
            }
        }
    }
    println!(
        "GZ23 E: {PROGRAMS} programs, {points} points checked, {heaped} of them through the sampler heap"
    );
    let shown: Vec<&String> = failures.iter().take(12).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    assert_eq!(points, PROGRAMS * SETS.len() * PIXELS.len());
    assert!(heaped > 0, "no point reached the sampler heap");
}

// GZ24: the two programs that pick one of 64 textures by a value from a
// storage buffer (`pick.frag`, an array of combined image samplers, and
// `pick_separate.frag`, an array of sampled images with one sampler).
// Their set, as the driver lays it out and its word list names it (read
// from the programs' own loads): binding 3, the sampler, at 192; binding
// 4, 64 elements of 64 bytes, at 256; binding 5, the storage buffer's
// address and size, at 4352; binding 6, 64 sampled images, at 4416.

/// Where the bindings of the pick set start.
const PICK_SAMPLER: usize = 192;
const PICK_COMBINED: usize = 256;
const PICK_SSBO: usize = 4352;
const PICK_IMAGES: usize = 4416;
/// The storage buffer's 64 words, in the set's page.
const PICK_BUFFER: usize = 0x3000;
/// The heap handle of every element's sampler: entry 3.
const PICK_HANDLE: u16 = 31;
/// The host buffers of the push words of a computed texture.
const LOOKUP: u64 = 0x7000_0000;
const PROBE: u64 = 0x8000_0000;

/// The value of the storage buffer for block `b`: 48 distinct elements,
/// with high bits the program's `& 63` drops.
fn pick_value(b: u32) -> u32 {
    (b * 37 + 5) % 48 + 64 * (b % 3)
}

/// The border colour of element `i` of binding 4, exact in a float.
fn pick_border(i: u32) -> [f32; 4] {
    [i as f32 / 64.0, 0.5, 0.25, 1.0]
}

fn pick_bytes(set: Set, values: &[u32; 64]) -> Vec<u8> {
    // A word past the buffer: a load reads the word after its own.
    let mut b = vec![0u8; PICK_BUFFER + 256 + 4];
    let mut fields = |at: usize, handle: u16, bc: [f32; 4]| {
        b[at + 32..at + 34].copy_from_slice(&handle.to_le_bytes());
        b[at + 34..at + 36].copy_from_slice(&set.clamp.to_le_bytes());
        // A LOD bias of 1.
        b[at + 36..at + 38].copy_from_slice(&0x3c00u16.to_le_bytes());
        for (i, c) in bc.iter().enumerate() {
            b[at + 44 + 4 * i..at + 48 + 4 * i].copy_from_slice(&c.to_bits().to_le_bytes());
        }
    };
    fields(PICK_SAMPLER, 7, border(3));
    for i in 0..64u32 {
        fields(PICK_COMBINED + 64 * i as usize, PICK_HANDLE, pick_border(i));
    }
    let ssbo = SET + PICK_BUFFER as u64;
    b[PICK_SSBO..PICK_SSBO + 8].copy_from_slice(&ssbo.to_le_bytes());
    b[PICK_SSBO + 8..PICK_SSBO + 12].copy_from_slice(&256u32.to_le_bytes());
    for (k, v) in values.iter().enumerate() {
        let at = PICK_BUFFER + 4 * k;
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    b
}

/// The word list of a pick program: the set in `du8`, and the constants
/// the driver put there (the offsets of the binding of the array and of
/// its sampler index, and the mask of `b.y * 8`).
fn pick_uniforms(name: &str) -> Vec<u32> {
    let mut u = vec![0u32; 24];
    u[8] = SET as u32;
    u[9] = (SET >> 32) as u32;
    if name == "pick" {
        u[12] = PICK_COMBINED as u32 + 32;
        u[13] = PICK_COMBINED as u32;
        u[14] = !7;
    } else {
        u[18] = PICK_IMAGES as u32;
        u[19] = !7;
    }
    u
}

/// The key of element `i` of a pick program's array: its descriptor's
/// address.
fn pick_key(name: &str, i: u32) -> u64 {
    let at = if name == "pick" {
        PICK_COMBINED
    } else {
        PICK_IMAGES
    };
    SET + at as u64 + 64 * u64::from(i)
}

/// One pixel of each 8 by 8 block, and its block.
fn pick_pixels() -> Vec<(u32, u32, u32)> {
    (0..64)
        .map(|b| (8 * (b % 8) + 3, 8 * (b / 8) + 5, b))
        .collect()
}

/// What a pick program at (x, y) must ask for with the table `keys`, and
/// the colour it must give: the sample of element `i` through its heap
/// sampler (or the one sampler of binding 3), at the gradients of the
/// coordinate a bias of 1 doubles, and the twin of an emulated border.
fn pick_reference(name: &str, x: u32, y: u32, i: u32, keys: &[u64], set: Set) -> Want {
    let (u, v) = ((x as f32 + 0.5) / 64.0, (y as f32 + 0.5) / 64.0);
    // GZ31z: a key for each of the two samples, by their tags: the
    // sample's first, then its twin's.
    let at: Vec<u32> = keys
        .iter()
        .enumerate()
        .filter(|(_, k)| key_address(**k) == pick_key(name, i))
        .map(|(n, _)| n as u32)
        .collect();
    let index = *at.first().expect("the key is in the table");
    let twin = *at.get(1).unwrap_or(&index);
    let mut a = Sample::new(
        SampleKind::Explicit,
        TABLE_BINDING + index,
        num::DIM_2D,
        false,
    );
    a.coord = vec![u, v];
    let d = 2.0 / 64.0;
    a.grad = Some((vec![d, 0.0], vec![0.0, d]));
    let (bc, sampler) = if name == "pick" {
        (
            pick_border(i),
            HEAP_BINDING + u32::from(PICK_HANDLE) - HEAP_FIRST_HANDLE,
        )
    } else {
        (border(3), SAMPLER_BINDING + 1)
    };
    a.sampler = Some(sampler);
    let f = |q: &Sample| answer(q).map(f32::from_bits);
    let ra = f(&a);
    let (samples, colour) = if set.clamp >= 0 {
        let entry = (set.clamp as u32).wrapping_sub(HEAP_FIRST_HANDLE);
        let mut b = a.clone();
        b.image = TABLE_BINDING + twin;
        b.sampler = Some(HEAP_BINDING + entry.min(HEAP - 1));
        let rb = f(&b);
        let c = [0, 1, 2, 3].map(|k| bc[k] * (ra[k] - rb[k]) + rb[k]);
        (vec![a, b], c)
    } else {
        (vec![a], ra)
    };
    Want {
        samples,
        colour: colour.map(f32::to_bits),
    }
}

/// The host buffers of a run: the sorted keys and the probe's buffer.
struct Host {
    words: RefCell<std::collections::HashMap<u64, u32>>,
}

impl Host {
    fn new(keys: &[u64]) -> Host {
        let mut w = std::collections::HashMap::new();
        for k in 0..PROBE_BYTES / 4 {
            w.insert(PROBE + 4 * k, 0);
        }
        for (i, k) in keys.iter().enumerate() {
            w.insert(LOOKUP + 8 * i as u64, *k as u32);
            w.insert(LOOKUP + 8 * i as u64 + 4, (*k >> 32) as u32);
        }
        Host {
            words: RefCell::new(w),
        }
    }

    fn word(&self, a: u64) -> u32 {
        self.words.borrow()[&a]
    }

    /// The keys in the probe's set.
    fn probed(&self) -> Vec<u64> {
        let mut keys: Vec<u64> = (0..PROBE_SLOTS)
            .map(|i| PROBE + PROBE_SLOTS_AT + 8 * i)
            .map(|a| u64::from(self.word(a)) | u64::from(self.word(a + 4)) << 32)
            .filter(|k| *k != 0)
            .collect();
        keys.sort_unstable();
        keys
    }
}

/// Run a pick module at (x, y), and give the samples it asked for and
/// the colour of render target 0.
fn pick_run(
    spirv: &[u32],
    name: &str,
    bytes: &[u8],
    host: &Host,
    x: u32,
    y: u32,
) -> Result<(Vec<Sample>, [u32; 4]), String> {
    let words = pick_uniforms(name);
    let memory = |a: u64| {
        host.words
            .borrow()
            .get(&a)
            .copied()
            .or_else(|| device_word(bytes, a))
    };
    let store = |a: u64, v: u32| match host.words.borrow_mut().get_mut(&a) {
        Some(w) => {
            *w = v;
            true
        }
        None => false,
    };
    let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
    let sample = |q: &Sample| {
        if !q.neighbour {
            asked.borrow_mut().push(q.clone());
        }
        answer(q)
    };
    let none = |_, _, _, _| [0u32; 4];
    let push = [
        TABLE as u32,
        0,
        ZERO as u32,
        0,
        LOOKUP as u32,
        (LOOKUP >> 32) as u32,
        PROBE as u32,
        (PROBE >> 32) as u32,
    ];
    let env = Env {
        frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [x, y, 0],
        uniforms: &words,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        sample: &sample,
        vertex: [0; 2],
        push: &push,
        memory: &memory,
    };
    let e = exec::run_device(spirv, &env, &store).map_err(|e| e.to_string())?;
    let out = e.outputs.get(&0).copied().unwrap_or([0; 4]);
    Ok((asked.into_inner(), out))
}

#[test]
fn a_pick_of_64_textures_takes_the_probe_then_the_table() {
    let corpus = corpus();
    let picks: Vec<&Value> = corpus.iter().filter(|p| is_pick(p)).collect();
    assert_eq!(picks.len(), PICK_PROGRAMS);
    let val = Command::new("spirv-val").arg("--version").output().is_ok();
    let mut values = [0u32; 64];
    for (b, v) in values.iter_mut().enumerate() {
        *v = pick_value(b as u32);
    }
    let (mut points, mut misses) = (0, 0);
    let mut failures = Vec::new();
    for p in picks {
        let name = p["name"].as_str().unwrap();
        let prog = program_with_epilog(p);
        // R: no texture of rung 1, two samples at a computed offset (the
        // sample and its border's twin), and in `pick_separate` the one
        // sampler as a state store.
        let found = descriptors(&prog).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            found.iter().all(|d| d.kind == DescriptorKind::Sampler),
            "{name}: {found:?}"
        );
        assert_eq!(computed_samples(&prog).unwrap(), 2, "{name}");
        let base = Bindings {
            textures: Vec::new(),
            tile: vec![(0, 0)],
            samples: 1,
            heap_samplers: HEAP,
            ..Bindings::default()
        };
        // Without a probe the program is refused by name.
        let e = translate(&prog, Stage::Fragment, &base).unwrap_err();
        assert!(e.why.contains("ran no probe"), "{name}: {e}");
        let probe = Bindings {
            computed: Computed::Probe,
            ..base.clone()
        };
        let tp =
            translate(&prog, Stage::Fragment, &probe).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(tp.interface.computed, "{name}");
        if val {
            spirv_val(&tp.spirv, &format!("{name}-probe"))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        for set in SETS {
            let bytes = pick_bytes(set, &values);
            // The probe: every block's key, each once, and no sample.
            let host = Host::new(&[]);
            for (x, y, _) in pick_pixels() {
                match pick_run(&tp.spirv, name, &bytes, &host, x, y) {
                    Ok((asked, _)) if asked.is_empty() => {}
                    Ok((asked, _)) => failures.push(format!("{name} probe: sampled {asked:?}")),
                    Err(e) => failures.push(format!("{name} probe at ({x}, {y}): {e}")),
                }
            }
            let mut want: Vec<u64> = values.iter().map(|v| pick_key(name, v & 63)).collect();
            want.sort_unstable();
            want.dedup();
            assert_eq!(want.len(), 48);
            // GZ31z: the keys carry the tag of the one sample.
            let probed = host.probed();
            let mut addresses: Vec<u64> = probed.iter().map(|k| key_address(*k)).collect();
            addresses.sort_unstable();
            addresses.dedup();
            if addresses != want {
                failures.push(format!(
                    "{name} {set:?}: probed {probed:x?}, want {want:x?}"
                ));
                continue;
            }
            assert_eq!(host.word(PROBE + PROBE_LOST), 0, "{name}");
            // The real draw with the table the renderer makes of the set.
            let images = probed.len() as u32;
            let real = Bindings {
                computed: Computed::Table {
                    images,
                    samplers: 0,
                    class: Class::Float,
                },
                ..base.clone()
            };
            let t =
                translate(&prog, Stage::Fragment, &real).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(t.interface.table_images, images);
            if val && set.clamp < 0 {
                spirv_val(&t.spirv, name).unwrap_or_else(|e| panic!("{name}: {e}"));
            }
            let mut keys = probed.clone();
            keys.resize(table_entries(images) as usize, EMPTY_KEY);
            let host = Host::new(&keys);
            for (x, y, b) in pick_pixels() {
                let want = pick_reference(name, x, y, values[b as usize] & 63, &probed, set);
                match pick_run(&t.spirv, name, &bytes, &host, x, y) {
                    Ok((asked, _)) if asked != want.samples => failures.push(format!(
                        "{name} at ({x}, {y}) {set:?}: asked\n{asked:?}\nwant\n{:?}",
                        want.samples
                    )),
                    Ok((_, out)) if out != want.colour => failures.push(format!(
                        "{name} at ({x}, {y}) {set:?}: colour {out:08x?}, want {:08x?}",
                        want.colour
                    )),
                    Ok(_) => points += 1,
                    Err(e) => failures.push(format!("{name} at ({x}, {y}) {set:?}: {e}")),
                }
            }
            assert_eq!(host.word(PROBE + PROBE_MISSES), 0, "{name}: a miss");
            // Rung 3 (GX16): block 0 now picks element 50, which the probe
            // never saw: it samples zero and counts each of its samples.
            let mut changed = values;
            changed[0] = 50;
            let bytes = pick_bytes(set, &changed);
            let (x, y, _) = pick_pixels()[0];
            match pick_run(&t.spirv, name, &bytes, &host, x, y) {
                Ok((_, out)) if out == [0; 4] => {
                    let n = host.word(PROBE + PROBE_MISSES);
                    let want = if set.clamp >= 0 { 2 } else { 1 };
                    if n == want {
                        misses += 1;
                    } else {
                        failures.push(format!("{name} {set:?}: {n} misses, want {want}"));
                    }
                }
                Ok((_, out)) => failures.push(format!("{name} {set:?}: a miss gave {out:08x?}")),
                Err(e) => failures.push(format!("{name} {set:?}: miss: {e}")),
            }
        }
    }
    println!(
        "GZ24 E: {PICK_PROGRAMS} programs, {points} points checked through the table, {misses} misses counted"
    );
    let shown: Vec<&String> = failures.iter().take(12).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    assert_eq!(points, PICK_PROGRAMS * SETS.len() * 64);
    assert_eq!(misses, PICK_PROGRAMS * SETS.len());
}

// GZ27b: the sparse corpus (`tests/corpus/vk_sparse.jsonl`, made from
// `hv/scripts/agx-oracle/vk-sparse/` by `SHADERS=vk-sparse
// hv/scripts/agx-vk-oracle.sh`): a sample at an explicit level and a fetch,
// each in the sparse form, whose residency codes pick the colour
// (`sparseTexelsResidentARB`). The driver writes the code in the element
// after the four components and tests bit 0 (`and`, then `csel` against
// the constants -1 and -2 of its word list, u16 and u17); its border
// emulation mixes the code of the twin's sample as it mixes a component,
// which keeps it where both samples give one code.

fn sparse_corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vk_sparse.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

/// The residency of the sparse texture of E: levels of 256, 128, 64 and 32
/// texels square in tiles of 32, or the one level of 64 of a view of level
/// 2 alone, with the tiles in odd columns of an even level (and in even
/// columns of an odd one) not resident. `None`: a texture that is not
/// sparse, whose block is zero.
fn sparse_levels(set: Set) -> Vec<(u32, u32)> {
    let all = [(256u32, 0u32), (128, 1), (64, 2), (32, 3)];
    all.iter()
        .copied()
        .filter(|&(_, l)| l >= set.levels.0 && l <= set.levels.1)
        .collect()
}

/// The code of the tile of column `tx` of level `l` of the image.
fn sparse_code(l: u32, tx: u32) -> u32 {
    (tx + l) & 1
}

fn sparse_block(set: Set, sparse: bool) -> Vec<u32> {
    if !sparse {
        return vec![0; RESIDENCY_WORDS as usize];
    }
    let levels = sparse_levels(set);
    let mut lv = Vec::new();
    let mut codes = Vec::new();
    for &(size, l) in &levels {
        let n = size / 32;
        lv.push(ResidencyLevel {
            across: n,
            down: n,
            tile: (32, 32),
            size: (size, size),
        });
        for _ty in 0..n {
            for tx in 0..n {
                codes.push(sparse_code(l, tx) as u8);
            }
        }
    }
    residency_block(&lv, 1, &codes).unwrap()
}

/// What the sparse program asks and gives at a pixel: the sample at level
/// 1 plus the sampler's LOD bias (which the driver adds), and the fetch at
/// level 0; the colour's x and y the sample's and the fetch's where their
/// codes say resident, else -1 and -2.
fn sparse_reference(x: u32, y: u32, set: Set, sparse: bool) -> Want {
    let (u, v) = ((x as f32 + 0.5) / 64.0, (y as f32 + 0.5) / 64.0);
    let heap = (set.clamp >= 0).then(|| {
        let entry = (set.clamp as u32).wrapping_sub(HEAP_FIRST_HANDLE);
        HEAP_BINDING + entry.min(HEAP - 1)
    });
    let f = |a: [u32; 4]| a.map(f32::from_bits);
    let mut q = Sample::new(SampleKind::Explicit, TEXTURE_BINDING, num::DIM_2D, false);
    q.coord = vec![u, v];
    let lod = 1.0 + sampler_bias(0).0;
    q.lod = Some(lod);
    let mut a = q.clone();
    a.sampler = Some(SAMPLER_BINDING + 1);
    let ra = f(answer(&a));
    let mut samples = vec![a];
    let mut c = ra;
    if let Some(h) = heap {
        let mut b = q;
        b.sampler = Some(h);
        let rb = f(answer(&b));
        let bc = border(0);
        for i in [0, 2] {
            c[i] = bc[i] * (ra[i] - rb[i]) + rb[i];
        }
        samples.push(b);
    }
    let mut fq = Sample::new(SampleKind::Fetch, TEXTURE_BINDING, num::DIM_2D, false);
    fq.texel = vec![x as i32, y as i32];
    fq.level = Some(0);
    let rf = f(answer(&fq));
    samples.push(fq);
    // The codes, from the levels of the view: the level nearest the
    // sample's, clamped, and the column of 32 texels the texel is in.
    let levels = sparse_levels(set);
    let code = |level: usize, texel: u32| -> u32 {
        if !sparse {
            return 0;
        }
        let (size, l) = levels[level.min(levels.len() - 1)];
        sparse_code(l, texel.min(size - 1) / 32)
    };
    let sl = (lod + 0.5).floor() as usize;
    let size = levels[sl.min(levels.len() - 1)].0;
    let code_a = code(sl, (u * size as f32).floor() as u32);
    let code_b = code(0, x);
    let colour = [
        if code_a == 0 { c[0] } else { -1.0 },
        if code_b == 0 { rf[1] } else { -2.0 },
        c[2],
        rf[3],
    ];
    Want {
        samples,
        colour: colour.map(f32::to_bits),
    }
}

#[test]
fn the_sparse_forms_give_the_residency_of_the_tile_they_read() {
    let corpus = sparse_corpus();
    assert_eq!(corpus.len(), 2, "the sparse corpus has changed");
    let p = corpus.iter().find(|p| p["name"] == "sparse").unwrap();
    let name = p["name"].as_str().unwrap();
    // D.
    let plain = program(p);
    if let (Some(pre), Some(mesa)) = (&plain.preamble, p["preamble"].as_str()) {
        check_disasm(pre, mesa, &format!("{name} preamble"));
    }
    check_disasm(
        &plain.main[..plain.main.len() - 1],
        p["main"].as_str().unwrap(),
        name,
    );
    let prog = program_with_epilog(p);
    let found = descriptors(&prog).unwrap();
    let bindings = Bindings {
        textures: found
            .iter()
            .filter(|d| d.kind == DescriptorKind::Texture)
            .map(|t| (t.slot, Class::Float))
            .collect(),
        tile: vec![(0, 0)],
        samples: 1,
        heap_samplers: HEAP,
        ..Bindings::default()
    };
    // T: one texture sampled sparse, one residency block after the
    // uniform registers.
    let t = translate(&prog, Stage::Fragment, &bindings).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        t.interface.residency.len(),
        1,
        "{:?}",
        t.interface.residency
    );
    let block_at = t.interface.residency[0].word as usize;
    assert_eq!(
        block_at,
        t.interface.uniform_halves.div_ceil(8) as usize * 4
    );
    // V.
    if Command::new("spirv-val").arg("--version").output().is_ok() {
        spirv_val(&t.spirv, name).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // E.
    let (mut points, mut not_resident) = (0, 0);
    let mut failures = Vec::new();
    for set in SETS {
        let bytes = set_bytes(set);
        let memory = |a: u64| device_word(&bytes, a);
        for sparse in [true, false] {
            let mut words = vec![0u32; block_at + RESIDENCY_WORDS as usize];
            words[8] = SET as u32;
            words[9] = (SET >> 32) as u32;
            words[16] = (-1.0f32).to_bits();
            words[17] = (-2.0f32).to_bits();
            words[block_at..].copy_from_slice(&sparse_block(set, sparse));
            for &(x, y) in &PIXELS {
                let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
                let sample = |q: &Sample| {
                    if !q.neighbour {
                        asked.borrow_mut().push(q.clone());
                    }
                    answer(q)
                };
                let fetch = |binding: u32, fx: u32, fy: u32, level: u32| {
                    let mut q = Sample::new(SampleKind::Fetch, binding, num::DIM_2D, false);
                    q.texel = vec![fx as i32, fy as i32];
                    q.level = Some(level as i32);
                    sample(&q)
                };
                let none = |_, _, _, _| [0u32; 4];
                let env = Env {
                    frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
                    sample_id: 0,
                    invocation: [x, y, 0],
                    uniforms: &words,
                    fetch: &fetch,
                    read: &none,
                    inputs: &exec::no_inputs,
                    sample: &sample,
                    vertex: [0; 2],
                    push: &[TABLE as u32, 0, ZERO as u32, 0],
                    memory: &memory,
                };
                let want = sparse_reference(x, y, set, sparse);
                let what = format!("({x}, {y}) {set:?} sparse {sparse}");
                match exec::run(&t.spirv, &env) {
                    Ok(e) => {
                        let got = asked.borrow().clone();
                        let out = e.outputs.get(&0).copied().unwrap_or([0; 4]);
                        if got != want.samples {
                            failures
                                .push(format!("{what}: asked\n{got:?}\nwant\n{:?}", want.samples));
                        } else if out != want.colour {
                            failures.push(format!(
                                "{what}: colour {out:08x?}, want {:08x?}",
                                want.colour
                            ));
                        } else {
                            points += 1;
                            not_resident += want.colour[..2]
                                .iter()
                                .filter(|c| f32::from_bits(**c) < 0.0)
                                .count();
                        }
                    }
                    Err(e) => failures.push(format!("{what}: {e}")),
                }
            }
        }
    }
    println!("GZ27b E: {points} points checked, {not_resident} residency codes not resident");
    assert!(
        failures.is_empty(),
        "{} failures:\n{failures:#?}",
        failures.len()
    );
    assert_eq!(points, SETS.len() * 2 * PIXELS.len());
    assert!(
        not_resident > 0,
        "no point read a tile that is not resident"
    );
}

// GZ28u: the sparse forms of a sample of a cube (`sparse_cube` of the
// sparse corpus): at an explicit level, a gather, a sample at gradients
// (which Mesa lowers to an explicit level, `lower_txd_cube_map`) and a
// sample of a cube array at an explicit level, each picking its colour by
// its residency code. The block of each texture is a 2D array of six
// layers a cube, each level in two tiles across and down, so the code
// depends on the face and the tile and on no level: faces -x and +z are
// not resident, and on the others the tile of s < 0.5, t < 0.5 is not
// either. At the pixels of the harness each of the four samples reads a
// tile that is resident and one that is not. In the cube array, cube 0 is not resident at all and the
// program samples cube 1.

/// The code of face `face` and tile (`tx`, `ty`) of a cube.
fn cube_code(face: u32, tx: u32, ty: u32) -> u8 {
    u8::from(matches!(face, 1 | 4) || (tx == 0 && ty == 0))
}

/// The block of a cube texture of `cubes` cubes, the levels of `set`;
/// cube 0 of an array (`cubes` 2) is not resident.
fn cube_block(set: Set, cubes: u32) -> Vec<u32> {
    let layers = 6 * cubes;
    let mut lv = Vec::new();
    let mut codes = Vec::new();
    for &(size, _) in &sparse_levels(set) {
        lv.push(ResidencyLevel {
            across: 2,
            down: 2,
            tile: (size / 2, size / 2),
            size: (size, size),
        });
        for z in 0..layers {
            for ty in 0..2 {
                for tx in 0..2 {
                    codes.push(if cubes > 1 && z < 6 {
                        1
                    } else {
                        cube_code(z % 6, tx, ty)
                    });
                }
            }
        }
    }
    residency_block(&lv, layers, &codes).unwrap()
}

/// The code the reference gives a sample of direction `r`: its face and
/// the tile its coordinate is in.
fn cube_reference(r: [f32; 3]) -> u8 {
    let (face, s, t) = cube_face(r);
    let tile = |c: f32| u32::from(c >= 0.5);
    cube_code(face, tile(s), tile(t))
}

#[test]
fn the_sparse_forms_of_a_cube_give_the_residency_of_the_face_they_read() {
    let corpus = sparse_corpus();
    let p = corpus.iter().find(|p| p["name"] == "sparse_cube").unwrap();
    let name = "sparse_cube";
    // D.
    let plain = program(p);
    if let (Some(pre), Some(mesa)) = (&plain.preamble, p["preamble"].as_str()) {
        check_disasm(pre, mesa, &format!("{name} preamble"));
    }
    check_disasm(
        &plain.main[..plain.main.len() - 1],
        p["main"].as_str().unwrap(),
        name,
    );
    let prog = program_with_epilog(p);
    let found = descriptors(&prog).unwrap();
    let bindings = Bindings {
        textures: found
            .iter()
            .filter(|d| d.kind == DescriptorKind::Texture)
            .map(|t| (t.slot, Class::Float))
            .collect(),
        tile: vec![(0, 0)],
        samples: 1,
        heap_samplers: HEAP,
        ..Bindings::default()
    };
    // T: two textures sampled sparse, a block each.
    let t = translate(&prog, Stage::Fragment, &bindings).unwrap_or_else(|e| panic!("{e}"));
    let blocks = &t.interface.residency;
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    // V.
    if Command::new("spirv-val").arg("--version").output().is_ok() {
        spirv_val(&t.spirv, name).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // E.
    let (mut points, mut not_resident, mut resident) = (0, 0, 0);
    let mut seen = [[false; 2]; 4];
    let mut faces = [false; 6];
    let mut failures = Vec::new();
    for set in SETS {
        let mut bytes = set_bytes(set);
        // Word 3 of binding 1's texture: the cube array's cubes less one
        // in bits 14 to 27, which the preamble clamps the layer to.
        bytes[64 + 12..64 + 16].copy_from_slice(&(1u32 << 14).to_le_bytes());
        let memory = |a: u64| device_word(&bytes, a);
        let end = blocks.iter().map(|b| b.word).max().unwrap() as usize + RESIDENCY_WORDS as usize;
        let mut words = vec![0u32; end];
        words[8] = SET as u32;
        words[9] = (SET >> 32) as u32;
        // The constants of the driver's word list.
        words[33] = 0.6f32.to_bits();
        words[34] = (1.7f32 * 0.3).to_bits();
        words[37] = 1.7f32.to_bits();
        for (w, v) in [(35, -1.0f32), (36, -2.0), (39, -3.0), (38, -4.0)] {
            words[w] = v.to_bits();
        }
        for b in blocks {
            let cubes = if b.slot == 0 { 1 } else { 2 };
            let at = b.word as usize;
            words[at..at + RESIDENCY_WORDS as usize].copy_from_slice(&cube_block(set, cubes));
        }
        for &(x, y) in &PIXELS {
            let asked: RefCell<Vec<Sample>> = RefCell::new(Vec::new());
            let sample = |q: &Sample| {
                if !q.neighbour {
                    asked.borrow_mut().push(q.clone());
                }
                answer(q)
            };
            let fetch = |_, _, _, _| [0u32; 4];
            let none = |_, _, _, _| [0u32; 4];
            let env = Env {
                frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
                sample_id: 0,
                invocation: [x, y, 0],
                uniforms: &words,
                fetch: &fetch,
                read: &none,
                inputs: &exec::no_inputs,
                sample: &sample,
                vertex: [0; 2],
                push: &[TABLE as u32, 0, ZERO as u32, 0],
                memory: &memory,
            };
            // The directions of the GLSL.
            let px = (x as f32 + 0.5) / 32.0 - 1.0;
            let py = (y as f32 + 0.5) / 32.0 - 1.0;
            let d = [px * 2.0, py * 1.7, 0.6];
            let e = [py * (1.7f32 * 0.3), 0.6, d[0]];
            let f = [0.6, d[1], -d[0]];
            let want = [d, e, f, d].map(cube_reference);
            let what = format!("({x}, {y}) {set:?}");
            match exec::run(&t.spirv, &env) {
                Ok(run) => {
                    let out = run
                        .outputs
                        .get(&0)
                        .copied()
                        .unwrap_or([0; 4])
                        .map(f32::from_bits);
                    // The cube array is sampled at cube 1, its layer last.
                    let arrays: Vec<f32> = asked
                        .borrow()
                        .iter()
                        .filter(|q| q.arrayed)
                        .map(|q| q.coord[3])
                        .collect();
                    if arrays.is_empty() || arrays.iter().any(|l| *l != 1.0) {
                        failures.push(format!("{what}: cube array layers {arrays:?}"));
                    }
                    for (i, (&c, &o)) in want.iter().zip(&out).enumerate() {
                        let ok = if c == 0 {
                            o >= 0.0
                        } else {
                            o == -(i as f32 + 1.0)
                        };
                        seen[i][usize::from(c)] = true;
                        if !ok {
                            failures.push(format!("{what}: component {i} {o}, want code {c}"));
                        } else if c == 0 {
                            resident += 1;
                        } else {
                            not_resident += 1;
                        }
                    }
                    for r in [d, e, f] {
                        faces[cube_face(r).0 as usize] = true;
                    }
                    points += 1;
                }
                Err(e) => failures.push(format!("{what}: {e}")),
            }
        }
    }
    println!(
        "GZ28u E: {points} points checked, {resident} codes resident, {not_resident} not, faces {faces:?}"
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{failures:#?}",
        failures.len()
    );
    assert_eq!(points, SETS.len() * PIXELS.len());
    assert!(resident > 0 && not_resident > 0);
    assert_eq!(
        seen, [[true; 2]; 4],
        "a sample that reads only one kind of tile"
    );
    assert!(faces.iter().filter(|f| **f).count() >= 4, "{faces:?}");
}
