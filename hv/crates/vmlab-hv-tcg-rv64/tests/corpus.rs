//! O1 inside `just ci::check` without the oracle library: the regression
//! corpus that `just tcg-rv64-lockstep ... corpus_out=...` wrote from the
//! Sail C model, replayed on this core. Each case must end in the state that
//! the model ended in.
use std::collections::BTreeSet;
use vmlab_hv_tcg_rv64::decode::decode;
use vmlab_hv_tcg_rv64::oracle::corpus::{parse, replay};
use vmlab_hv_tcg_rv64::oracle::stream::{Group, form, mnemonics};

#[test]
fn the_regression_corpus_of_the_sail_model_replays() {
    let cases = parse(include_str!("../oracle/corpus.txt")).unwrap();
    assert!(cases.len() >= 48, "{} cases", cases.len());
    let steps: u64 = cases.iter().map(|case| case.steps).sum();
    let failures: Vec<String> = cases.iter().filter_map(|case| replay(case).err()).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The corpus holds every mnemonic of the group, 32-bit and 16-bit.
    let mut held = BTreeSet::new();
    for case in &cases {
        let bytes = case.memory.bytes();
        let mut at = 0;
        while at + 4 <= bytes.len() && bytes[at..at + 4] != [0; 4] {
            let insn = decode(
                u16::from_le_bytes([bytes[at], bytes[at + 1]]),
                u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]),
            );
            held.insert(form(&insn));
            at += usize::from(insn.len);
        }
    }
    for m in mnemonics(Group::Integer) {
        let name = format!("{m:?}").to_lowercase();
        assert!(held.contains(&name), "the corpus holds no {name}");
    }
    assert!(
        held.iter().filter(|name| name.starts_with("c.")).count() >= 17,
        "{held:?}"
    );
    eprintln!(
        "{} cases, {steps} instructions, {} forms",
        cases.len(),
        held.len()
    );
}
