//! The second corpus of GZ8 (`hv/docs/plans/phase-asahi/GS1-GPU.md`, GU6):
//! the programs Mesa's GL driver for the AGX writes for the shader groups of
//! the GLES 2 conformance suite, `dEQP-GLES2.functional.shaders.*`, made by
//! `hv/scripts/agx-deqp.sh` and kept, one distinct part of a program a line,
//! in `tests/corpus/deqp.jsonl.gz`.
//!
//! These are whole shaders: they read vertex attributes and varyings, write
//! varyings, sample textures and spill to the stack, which are instructions
//! of slices 4 and 5 of GP-c (GZ7, GZ9, GZ10), and a fragment main part
//! falls through to the epilog that Mesa's GL driver links at draw time. So
//! the harness here is D and the count, not T: every instruction the table
//! decodes prints as Mesa printed it, address and bytes included; an
//! instruction the table refuses is one of a later slice, never one of the
//! arithmetic or the control flow of slices 2 and 3; and the instructions
//! reached are counted by Mesa's mnemonic (GU6).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use serde_json::Value;
use vmlab_hv_agx::isa::decode_one;

/// The distinct parts of the run at the pins of `agx-deqp.sh`: Mesa
/// mesa-26.3.1 and VK-GL-CTS opengl-es-cts-3.2.14.1.
const PARTS: usize = 5038;

/// Mesa's mnemonics of the instructions of later slices that the run
/// reaches: varyings in and out (slice 4: `iter`, `st_var`), sampling
/// (slice 4: `smpf`), discard and the wait for the pixel's earlier
/// fragments (slice 4: `sample_mask`, `pixwait`, GZ9), memory through the
/// address table (slice 5: `load`) and the spill stack (slice 5:
/// `stack_adjust`, `stack_load`, `stack_store`).
const LATER: &[&str] = &[
    "iter",
    "st_var",
    "smpf",
    "sample_mask",
    "pixwait",
    "load",
    "stack_adjust",
    "stack_load",
    "stack_store",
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
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/deqp.jsonl.gz");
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
fn the_conformance_shaders_decode_as_mesa_prints_them_up_to_later_slices() {
    let corpus = corpus();
    let mut reached: BTreeMap<String, usize> = BTreeMap::new();
    let mut decoded: BTreeSet<String> = BTreeSet::new();
    let mut refused: BTreeMap<String, usize> = BTreeMap::new();
    let (mut lines, mut matched, mut shaders, mut whole) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    for p in &corpus {
        let case = p["case"].as_str().unwrap();
        shaders += p["shaders"].as_u64().unwrap();
        let text = p["disasm"].as_str().unwrap();
        let code: Vec<u8> = text.lines().flat_map(|l| parse(l).1).collect();
        let mut complete = true;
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
        if complete {
            whole += 1;
        }
    }
    println!(
        "GZ8 dEQP corpus: {} distinct parts of programs ({shaders} parts as compiled), {lines} instructions, {matched} decoded and matched to Mesa's line",
        corpus.len()
    );
    println!("parts wholly in the table: {whole}");
    println!(
        "GU6: {} distinct instructions (by Mesa's mnemonic) reached: {reached:?}",
        reached.len()
    );
    println!(
        "GU6: {} of them decoded by the table: {decoded:?}",
        decoded.len()
    );
    println!("refused, of later slices: {refused:?}");
    let shown: Vec<&String> = failures.iter().take(40).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    assert_eq!(corpus.len(), PARTS);
}

/// GR3: how often the conformance shaders need a derivative where the
/// control flow may not be uniform. A derivative is needed by `dfdx`,
/// `dfdy` and a sample at an implicit level (`smpf` with `auto_lod`, with
/// or without a bias or a minimum). It is in a branch when an `if` has
/// pushed and no `pop_exec` has taken it back, and in a loop when it lies
/// between a backward `jmp_any` and its target.
#[test]
fn gr3_derivatives_in_control_flow_are_counted() {
    use vmlab_hv_agx::isa::{Instr, Op};
    let implicit = |i: &Instr| match i.op {
        Op::Dfdx | Op::Dfdy => true,
        Op::Smpf => matches!(i.modifier("lod_type"), Some(0 | 1 | 5 | 9 | 13)),
        _ => false,
    };
    let (mut total, mut in_branch, mut in_loop, mut parts, mut parts_any) = (0, 0, 0, 0, 0);
    let mut cases: BTreeSet<String> = BTreeSet::new();
    for p in &corpus() {
        let text = p["disasm"].as_str().unwrap();
        let code: Vec<u8> = text.lines().flat_map(|l| parse(l).1).collect();
        let decoded: Vec<Instr> = text
            .lines()
            .filter_map(|l| decode_one(&code, parse(l).0).ok())
            .collect();
        // The loops: the ranges a backward jump closes.
        let loops: Vec<(usize, usize)> = decoded
            .iter()
            .filter(|i| i.op == Op::JmpAny)
            .filter_map(|i| {
                let target = i.offset as i64 + i.immediate("offset")? as u32 as i32 as i64;
                (target < i.offset as i64).then_some((target as usize, i.offset))
            })
            .collect();
        let mut depth = 0i64;
        let mut here = 0;
        for i in &decoded {
            match i.op {
                Op::IfIcmp | Op::IfFcmp => depth += i.immediate("nest").unwrap_or(0) as i64,
                Op::PopExec => depth = (depth - i.immediate("nest").unwrap_or(0) as i64).max(0),
                _ => {}
            }
            if implicit(i) {
                total += 1;
                here += 1;
                let looped = loops.iter().any(|(a, b)| (*a..*b).contains(&i.offset));
                if depth > 0 {
                    in_branch += 1;
                }
                if looped {
                    in_loop += 1;
                }
                if depth > 0 || looped {
                    cases.insert(p["case"].as_str().unwrap().to_string());
                }
            }
        }
        parts += 1;
        if here > 0 {
            parts_any += 1;
        }
    }
    println!(
        "GR3: {total} instructions that need a derivative in {parts_any} of {parts} parts; {in_branch} in a branch, {in_loop} in a loop, in {} cases: {:?}",
        cases.len(),
        cases.iter().take(20).collect::<Vec<_>>()
    );
    // The counts of the run at the pins of `agx-deqp.sh`.
    assert_eq!((total, in_branch, in_loop, cases.len()), (165, 8, 1, 8));
}
