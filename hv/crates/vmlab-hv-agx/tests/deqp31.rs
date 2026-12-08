//! The compute corpus of GZ15 (`hv/docs/plans/phase-asahi/GS1-GPU.md`,
//! GU8, GU10): the kernels Mesa's GL driver for the AGX writes for the
//! compute groups of the GLES 3.1 conformance suite,
//! `dEQP-GLES31.functional.compute.*` (`basic`, `shared_var`,
//! `indirect_dispatch`), made by `hv/scripts/agx-deqp.sh` with
//! `AGX_DEQP_SUITE=gles31-compute` and kept, one distinct part of a kernel
//! a line, in `tests/corpus/deqp31cs.jsonl.gz`.
//!
//! The drm-shim runs no dispatch, so the corpus holds what Mesa wrote and
//! not what the kernels compute: the harness here is D, T and the count.
//! D: every instruction the table decodes prints as Mesa printed it, and an
//! instruction the table refuses is one of a later card. T: every part
//! whose instructions all decode translates as a kernel, or is refused by
//! name for a later card. The instructions reached are counted by Mesa's
//! mnemonic (GU8), and a call or the stack would be counted apart (GU10).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use serde_json::Value;
use vmlab_hv_agx::isa::decode_one;
use vmlab_hv_agx::program::from_parts;
use vmlab_hv_agx::translate::{Bindings, Stage, translate};

/// The distinct parts of the run at the pins of `agx-deqp.sh`: Mesa
/// mesa-26.3.1 and VK-GL-CTS opengl-es-cts-3.2.14.1.
const PARTS: usize = 107;
/// The main parts of them that translate as kernels today.
const TRANSLATED: usize = 64;

/// Mesa's mnemonics of the instructions of later cards that the run
/// reaches: the subgroup instructions of GZ17 (GD13), which Mesa writes for
/// an atomic whose result every thread uses (`nir_opt_uniform_atomics`).
const LATER: &[(&str, &str)] = &[("ballot", "GZ17"), ("shuffle", "GZ17"), ("simd", "GZ17")];

/// The translation's refusals of a later card, by the refused instruction
/// and a word of the reason: a sample in a kernel (GZ16); an image write,
/// which this test binds no image for (GZ16, whose bindings the device
/// makes from the descriptors); the loop of an image atomic, a backward
/// `jmp_none` (GZ16's access by address); and a register of the subgroup
/// (GZ17).
const LATER_WHY: &[(&str, &str, &str)] = &[
    ("smpi", "", "GZ16"),
    ("smpf", "", "GZ16"),
    ("imgw", "no image binding", "GZ16"),
    ("jmp_none", "not forward", "GZ16"),
    ("mfsr", "GZ17", "GZ17"),
];

/// The mnemonics of a call or the stack (GU10).
const CALLS: &[&str] = &[
    "call",
    "ret",
    "jmp_incomplete",
    "stack_load",
    "stack_store",
    "stack_adjust",
];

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
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/deqp31cs.jsonl.gz"
    );
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut text = String::new();
    flate2::read::GzDecoder::new(file)
        .read_to_string(&mut text)
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    text.lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

#[test]
fn the_conformance_kernels_decode_as_mesa_prints_them_and_translate_up_to_later_cards() {
    let corpus = corpus();
    let mut reached: BTreeMap<String, usize> = BTreeMap::new();
    let mut later: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut calls = 0;
    let (mut lines, mut matched, mut shaders, mut whole, mut translated) = (0, 0, 0, 0, 0);
    let mut failures = Vec::new();
    for p in &corpus {
        let case = p["case"].as_str().unwrap();
        assert_eq!(p["stage"], "COMPUTE", "{case}");
        shaders += p["shaders"].as_u64().unwrap();
        let text = p["disasm"].as_str().unwrap();
        let code: Vec<u8> = text.lines().flat_map(|l| parse(l).1).collect();
        let mut needs: Option<&str> = None;
        for line in text.lines() {
            let (off, _, mnemonic) = parse(line);
            lines += 1;
            if CALLS.contains(&mnemonic.as_str()) {
                calls += 1;
            }
            match decode_one(&code, off) {
                Ok(i) => {
                    let ours = i.disasm(off);
                    if ours.trim_end() == line.trim_end() {
                        matched += 1;
                    } else {
                        failures.push(format!("{case}: ours  {ours}\n  Mesa's {line}"));
                    }
                }
                Err(e) => match LATER.iter().find(|(m, _)| *m == mnemonic) {
                    Some((_, card)) => needs = Some(card),
                    None => failures.push(format!("{case}: refused {line}: {e}")),
                },
            }
            *reached.entry(mnemonic).or_default() += 1;
        }
        if let Some(card) = needs {
            later.entry(card).or_default().insert(case.to_string());
            continue;
        }
        whole += 1;
        if p["preamble"].as_bool().unwrap() {
            // A preamble is straight code of uniform registers, which a
            // kernel translates in front of its main part (GZ14b).
            continue;
        }
        let program = from_parts(&code, None).unwrap_or_else(|e| panic!("{case}: {e}"));
        let bindings = Bindings {
            local_size: [64, 1, 1],
            local_bytes: 65536,
            ..Bindings::default()
        };
        match translate(&program, Stage::Kernel, &bindings) {
            Ok(_) => translated += 1,
            Err(e) => match LATER_WHY
                .iter()
                .find(|(op, why, _)| e.op == *op && e.why.contains(why))
            {
                Some((_, _, card)) => {
                    later.entry(card).or_default().insert(case.to_string());
                }
                None => failures.push(format!("{case}: translation: {e}")),
            },
        }
    }
    println!(
        "GZ15 dEQP compute corpus: {} distinct parts ({shaders} as compiled), {lines} instructions, {matched} decoded and matched to Mesa's line",
        corpus.len()
    );
    println!("parts wholly in the table: {whole}, main parts translated as kernels: {translated}");
    for (card, cases) in &later {
        println!(
            "parts of a later card, {card}: {} cases: {cases:?}",
            cases.len()
        );
    }
    println!(
        "GU8: {} distinct instructions (by Mesa's mnemonic) reached: {reached:?}",
        reached.len()
    );
    println!("GU10: {calls} calls or stack instructions");
    let shown: Vec<&String> = failures.iter().take(40).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    assert_eq!(calls, 0, "GU10: a call or the stack in a kernel");
    assert_eq!(corpus.len(), PARTS);
    assert_eq!(translated, TRANSLATED);
}
