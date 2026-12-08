// GZ21 of hv/docs/plans/phase-asahi/GS1-GPU.md (GU15): the corpus of
// count.py through the instruction table of vmlab-hv-agx, counted. Not
// feature code and not a test of the gate: decode.sh copies the crate into
// a work folder, puts this file under its examples/ and runs it there.
//
//   cargo run --release --example gz21decode -- <group>.jsonl ...
//
// For each corpus: the instructions, how many the table decodes and prints
// as Mesa printed them, how many it decodes and prints in other words, and
// how many it refuses, each by Mesa's mnemonic. The body is that of
// tests/deqp.rs without its assertions.
use std::collections::BTreeMap;

use serde_json::Value;
use vmlab_hv_agx::isa::decode_one;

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

fn main() {
    for path in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut matched: BTreeMap<String, usize> = BTreeMap::new();
        let mut differs: BTreeMap<String, usize> = BTreeMap::new();
        let mut refused: BTreeMap<String, usize> = BTreeMap::new();
        let mut example: BTreeMap<String, String> = BTreeMap::new();
        let (mut parts, mut whole, mut lines) = (0usize, 0usize, 0usize);
        for p in text.lines() {
            let p: Value = serde_json::from_str(p).expect("a JSON line");
            let text = p["disasm"].as_str().unwrap();
            if text.is_empty() {
                continue;
            }
            parts += 1;
            let code: Vec<u8> = text.lines().flat_map(|l| parse(l).1).collect();
            let mut complete = true;
            for line in text.lines() {
                let (off, _, mnemonic) = parse(line);
                lines += 1;
                match decode_one(&code, off) {
                    Ok(i) => {
                        let ours = i.disasm(off);
                        if ours.trim_end() == line.trim_end() {
                            *matched.entry(mnemonic).or_default() += 1;
                        } else {
                            complete = false;
                            example
                                .entry(mnemonic.clone())
                                .or_insert_with(|| format!("ours {ours} | Mesa's {line}"));
                            *differs.entry(mnemonic).or_default() += 1;
                        }
                    }
                    Err(e) => {
                        complete = false;
                        example
                            .entry(mnemonic.clone())
                            .or_insert_with(|| format!("{line}: {e}"));
                        *refused.entry(mnemonic).or_default() += 1;
                    }
                }
            }
            if complete {
                whole += 1;
            }
        }
        let sum = |m: &BTreeMap<String, usize>| m.values().sum::<usize>();
        println!("{path}: {parts} distinct parts, {whole} wholly in the table, {lines} instructions");
        println!("  matched to Mesa's line: {} in {} mnemonics", sum(&matched), matched.len());
        println!("  decoded, printed in other words: {} {differs:?}", sum(&differs));
        println!("  refused: {} {refused:?}", sum(&refused));
        for (mnemonic, line) in &example {
            println!("  first {mnemonic}: {line}");
        }
    }
}
