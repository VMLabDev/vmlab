//! O1 inside `just ci::check` without the oracle library: the regression
//! corpora that `just tcg-rv64-lockstep ... corpus_out=...` wrote from the
//! Sail C model, replayed on this core. Each case must end in the state that
//! the model ended in, and make the physical writes that it made, in their
//! order.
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

#[test]
fn the_memory_corpus_of_the_sail_model_replays() {
    let cases = parse(include_str!("../oracle/corpus-memory.txt")).unwrap();
    assert!(cases.len() >= 40, "{} cases", cases.len());
    let steps: u64 = cases.iter().map(|case| case.steps).sum();
    let writes: usize = cases.iter().map(|case| case.writes.len()).sum();
    let failures: Vec<String> = cases.iter().filter_map(|case| replay(case).err()).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The corpus holds every mnemonic of the group and the eight 16-bit
    // loads and stores. The code of a case ends at its `jal x0, 0`, and the
    // data window follows it.
    let mut held = BTreeSet::new();
    for case in &cases {
        let bytes = case.memory.bytes();
        let mut at = 0;
        while bytes[at..at + 4] != 0x0000_006fu32.to_le_bytes() {
            let insn = decode(
                u16::from_le_bytes([bytes[at], bytes[at + 1]]),
                u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]),
            );
            held.insert(form(&insn));
            at += usize::from(insn.len);
        }
    }
    for m in mnemonics(Group::Memory) {
        let name = format!("{m:?}").to_lowercase();
        assert!(held.contains(&name), "the corpus holds no {name}");
    }
    for name in [
        "c.lw", "c.ld", "c.sw", "c.sd", "c.lwsp", "c.ldsp", "c.swsp", "c.sdsp",
    ] {
        assert!(held.contains(name), "the corpus holds no {name}");
    }
    eprintln!(
        "{} cases, {steps} instructions, {writes} writes, {} forms",
        cases.len(),
        held.len()
    );
}

/// The regression corpus of the FP group (card C3): F and D with `fflags`,
/// `frm`, `fcsr`, `mstatus` and the FP registers in each end state.
#[test]
fn the_fp_regression_corpus_of_the_sail_model_replays() {
    let cases = parse(include_str!("../oracle/corpus-fp.txt")).unwrap();
    assert!(cases.len() >= 32, "{} cases", cases.len());
    let steps: u64 = cases.iter().map(|case| case.steps).sum();
    let failures: Vec<String> = cases.iter().filter_map(|case| replay(case).err()).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let mut held = BTreeSet::new();
    for case in &cases {
        assert!(case.end.csrs.contains_key(&0x300), "case {}", case.name);
        let bytes = case.memory.bytes();
        let mut at = 0;
        while at + 4 <= bytes.len() && bytes[at..at + 4] != 0x0000_006fu32.to_le_bytes() {
            let insn = decode(
                u16::from_le_bytes([bytes[at], bytes[at + 1]]),
                u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]),
            );
            held.insert(form(&insn));
            at += usize::from(insn.len);
        }
    }
    for m in mnemonics(Group::Fp) {
        let name = format!("{m:?}").to_lowercase();
        assert!(held.contains(&name), "the corpus holds no {name}");
    }
    assert!(held.contains("c.fld") && held.contains("c.fsd"), "{held:?}");
    eprintln!(
        "{} cases, {steps} instructions, {} forms",
        cases.len(),
        held.len()
    );
}

/// The corpus of the privileged group (card C4): streams that the generator
/// makes again from their seeds, with the state and the writes of the Sail
/// C model at their end. They hold every form of the group on their path.
#[test]
fn the_privileged_corpus_of_the_sail_model_replays() {
    use vmlab_hv_tcg_rv64::oracle::corpus::{parse_seeds, replay_seed};
    use vmlab_hv_tcg_rv64::oracle::privileged::{FORMS, stream};
    let cases = parse_seeds(include_str!("../oracle/corpus-privileged.txt")).unwrap();
    assert!(cases.len() >= 24, "{} cases", cases.len());
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| replay_seed(case).err())
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let mut forms = std::collections::BTreeMap::new();
    let mut steps = 0;
    for case in &cases {
        let executed = vmlab_hv_tcg_rv64::oracle::executed(&stream(case.seed, case.items), 1 << 20)
            .expect("the stream ends");
        assert_eq!(executed.steps, case.steps, "stream {}", case.seed);
        steps += executed.steps;
        for (form, count) in executed.forms {
            *forms.entry(form).or_insert(0u64) += count;
        }
    }
    for form in FORMS {
        assert!(forms.contains_key(*form), "the corpus runs no {form}");
    }
    eprintln!("{} privileged cases, {steps} instructions", cases.len());
}
