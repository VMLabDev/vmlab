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
//! installed.

use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::program::{Program, from_parts};
use vmlab_hv_agx::translate::{
    Bindings, Class, DescriptorKind, HEAP_BINDING, Stage, descriptors, translate,
};

/// The programs of the corpus at mesa-26.3.1 (fec8830e).
const PROGRAMS: usize = 9;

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
    assert_eq!(corpus.len(), PROGRAMS, "the corpus has changed");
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
