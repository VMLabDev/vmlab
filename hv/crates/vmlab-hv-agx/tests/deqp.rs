//! The second corpus of GZ8 (`hv/docs/plans/phase-asahi/GS1-GPU.md`, GU6):
//! the programs Mesa's GL driver for the AGX writes for the shader groups of
//! the GLES 2 conformance suite, `dEQP-GLES2.functional.shaders.*`, made by
//! `hv/scripts/agx-deqp.sh` and kept in `tests/corpus/deqp.jsonl`.
//!
//! These programs are whole shaders: they read vertex attributes and
//! varyings, write varyings and sample textures, which are the instructions
//! of slices 4 and 5 of GP-c (GZ7, GZ9, GZ10). So the harness here is D and
//! the count: every instruction of the table prints as Mesa printed it, an
//! instruction the table refuses is one of a later slice (never one of the
//! arithmetic or the control flow of slices 2 and 3), and the instructions
//! reached are counted. A fragment program whose every instruction is in
//! the table must translate, and its module must pass `spirv-val` where the
//! tool is installed.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::isa::decode_one;
use vmlab_hv_agx::program::decode_program;
use vmlab_hv_agx::translate::{Bindings, Stage, translate};

/// The distinct programs of the run at the pins of `agx-deqp.sh`.
const PROGRAMS: usize = 0;

/// Mesa's mnemonics of the instructions of later slices: inputs and outputs
/// (slice 4), memory and sampling (slices 4 and 5), and the derivatives,
/// which need the threads of a quad (GZ9).
const LATER: &[&str] = &[];

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// A line of Mesa's disassembly: its offset, its bytes and its mnemonic.
fn parse(line: &str) -> (usize, Vec<u8>, String) {
    let (off, rest) = line.split_once(':').expect("an offset");
    let mut words = rest.split_whitespace();
    let bytes = hex(words.next().expect("bytes"));
    let mnemonic = words.next().expect("a mnemonic").to_string();
    (
        usize::from_str_radix(off.trim(), 16).unwrap(),
        bytes,
        mnemonic,
    )
}

fn corpus() -> Vec<Value> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/deqp.jsonl");
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

#[test]
fn the_conformance_shaders_decode_as_mesa_prints_them_up_to_later_slices() {
    let corpus = corpus();
    let validator = Command::new("spirv-val").arg("--version").output().is_ok();
    let dir = std::env::temp_dir().join(format!("vmlab-hv-agx-deqp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut reached: BTreeMap<String, usize> = BTreeMap::new();
    let mut decoded: BTreeSet<String> = BTreeSet::new();
    let mut refused: BTreeMap<String, usize> = BTreeMap::new();
    let (mut lines, mut matched, mut whole, mut translated, mut cases) = (0, 0, 0, 0, 0);
    let mut failures = Vec::new();
    for p in &corpus {
        let case = p["case"].as_str().unwrap();
        cases += p["cases"].as_u64().unwrap();
        let mut parts: Vec<(bool, Vec<u8>)> = Vec::new();
        let mut complete = true;
        for part in p["parts"].as_array().unwrap() {
            let text = part["disasm"].as_str().unwrap();
            let code: Vec<u8> = text.lines().flat_map(|l| parse(l).1).collect();
            for line in text.lines() {
                let (off, _, mnemonic) = parse(line);
                lines += 1;
                *reached.entry(mnemonic.clone()).or_default() += 1;
                match decode_one(&code, off) {
                    Ok(i) => {
                        let ours = i.disasm(off);
                        if ours.trim_end() == line.trim_end() {
                            matched += 1;
                            decoded.insert(mnemonic);
                        } else {
                            failures.push(format!("{case}: ours  {ours}\n  Mesa's {line}"));
                        }
                    }
                    Err(e) => {
                        complete = false;
                        if !LATER.contains(&mnemonic.as_str()) {
                            failures.push(format!("{case}: refused {line}: {e}"));
                        }
                        *refused.entry(mnemonic).or_default() += 1;
                    }
                }
            }
            parts.push((part["preamble"].as_bool().unwrap(), code));
        }
        if !complete || p["stage"] != "FRAGMENT" {
            continue;
        }
        whole += 1;
        // A whole program in the table: its parts as one binary, the
        // preamble after the main program at 128 bytes, as Mesa places it.
        let main = parts.iter().find(|(pre, _)| !pre).map(|(_, c)| c.clone());
        let pre = parts.iter().find(|(pre, _)| *pre).map(|(_, c)| c.clone());
        let Some(mut code) = main else { continue };
        let pre_off = pre.map(|c| {
            let at = code.len().next_multiple_of(128);
            code.resize(at, 0);
            code.extend(c);
            at
        });
        let result = decode_program(&code, pre_off, 0)
            .map_err(|e| e.to_string())
            .and_then(|program| {
                let bindings = Bindings {
                    textures: vec![],
                    tile: vec![(0, 0)],
                    samples: 1,
                };
                translate(&program, Stage::Fragment, &bindings).map_err(|e| e.to_string())
            });
        match result {
            Ok(t) => {
                translated += 1;
                if validator {
                    let path = dir.join(format!("m{translated}.spv"));
                    let bytes: Vec<u8> = t.spirv.iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(&path, bytes).unwrap();
                    let out = Command::new("spirv-val")
                        .args(["--target-env", "vulkan1.0"])
                        .arg(&path)
                        .output()
                        .unwrap();
                    if !out.status.success() {
                        failures.push(format!(
                            "{case}: spirv-val: {}",
                            String::from_utf8_lossy(&out.stderr)
                        ));
                    }
                }
            }
            Err(e) => failures.push(format!("{case}: translate: {e}")),
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "GZ8 dEQP corpus: {} distinct programs of {cases} compiled shaders, {lines} instructions, {matched} decoded and matched to Mesa's line",
        corpus.len()
    );
    println!(
        "GU6: {} distinct instructions (by Mesa's mnemonic) reached: {reached:?}",
        reached.len()
    );
    println!(
        "GU6: {} of them decoded by the table: {decoded:?}",
        decoded.len()
    );
    println!("refused, of later slices: {refused:?}");
    println!("fragment programs wholly in the table: {whole}, translated: {translated}");
    let shown: Vec<&String> = failures.iter().take(40).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    assert_eq!(corpus.len(), PROGRAMS);
}

