//! The decoder against the committed vector files: encodings with the record
//! name that `llvm-mc --show-inst` of the pinned LLVM gave (DESIGN.md G1).
//! `vectors.txt` holds the records of the base set, made with its features
//! alone. `vectors-v8x.txt` holds the records of the other selected sets,
//! made with every selected set on (phase-aarch64-v8x, E1 and E2). This test
//! needs no LLVM.

use std::collections::BTreeSet;
use vmlab_hv_tcg_aarch64::generated::decode::{RECORDS, SETS};
use vmlab_hv_tcg_aarch64::oracle::stream::Rng;
use vmlab_hv_tcg_aarch64::{
    Features, Record, decode, decode_for, decode_linear_for, decode_unconstrained_for,
};

const VECTORS: &str = include_str!("vectors.txt");
const VECTORS_V8X: &str = include_str!("vectors-v8x.txt");
const OUTSIDE: &str = include_str!("outside.txt");

fn vectors() -> Vec<(u32, Option<&'static str>)> {
    parse(VECTORS)
}

fn parse(text: &'static str) -> Vec<(u32, Option<&'static str>)> {
    text.lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let (word, name) = line.split_once(' ').expect("a vector is `word name`");
            (
                u32::from_str_radix(word, 16).expect("a hex word"),
                (name != "-").then_some(name),
            )
        })
        .collect()
}

/// Every vector of `text` decodes with `features` to the record that LLVM
/// names, and the vectors reach every record of `records`.
fn names_the_record_that_llvm_names(
    text: &'static str,
    features: Features,
    records: impl Fn(Features) -> bool,
) {
    let mut refused = 0;
    let mut named = BTreeSet::new();
    let vectors = parse(text);
    for &(word, llvm) in &vectors {
        let ours = decode_for(word, features).map(|decoded| decoded.record.name());
        if ours == llvm {
            named.extend(ours);
            continue;
        }
        // The one allowed difference (G1d): LLVM names a record, and an
        // entry of tables/constraints.toml refuses it. The word is then
        // Undefined, or the record of a fallback takes it (`MSR` for CFINV,
        // SB, AXFLAG and XAFLAG with a CRm that is not zero, card Y3).
        let record = decode_unconstrained_for(word, features);
        let fallback =
            decode_for(word, features).is_none_or(|decoded| decoded.record.info().fallback);
        assert!(
            fallback
                && record
                    .is_some_and(|record| record.info().constrained && Some(record.name()) == llvm),
            "{word:08x}: ours {ours:?}, llvm-mc {llvm:?}"
        );
        refused += 1;
    }
    // The vectors reach every record of the file.
    let missing: Vec<_> = RECORDS
        .iter()
        .filter(|info| records(info.features))
        .map(|info| info.name)
        .filter(|name| !named.contains(name))
        .collect();
    assert!(missing.is_empty(), "no vector decodes to {missing:?}");
    println!(
        "{} vectors, {refused} refused by a constraint",
        vectors.len()
    );
}

/// E2: the union decoder with the features of the base set names the record
/// that the decoder of phase 3d named on its committed vectors, which LLVM
/// made with the base features alone.
#[test]
fn the_decoder_names_the_record_that_llvm_names() {
    names_the_record_that_llvm_names(VECTORS, Features::SET_3D, |features| {
        Features::SET_3D.contains(features)
    });
    for (word, _) in vectors() {
        assert_eq!(decode(word), decode_for(word, Features::SET_3D));
    }
}

/// The records of the sets after the base decode as LLVM names them with
/// every selected set on.
#[test]
fn the_union_decoder_names_the_record_that_llvm_names() {
    names_the_record_that_llvm_names(VECTORS_V8X, Features::ALL, |features| {
        !Features::SET_3D.contains(features)
    });
}

/// The models the tree is checked with besides the base and the union: each
/// selected set on top of the base, and random subsets.
fn other_models(rng: &mut Rng) -> Vec<Features> {
    let mut models: Vec<Features> = SETS
        .iter()
        .map(|(_, features)| features.union(Features::SET_3D))
        .collect();
    for _ in 0..8 {
        models.push(Features(rng.next_u64() as u32 & Features::ALL.0).union(Features::SET_3D));
    }
    models
}

/// Random words, and words of random records with random free bits.
fn random_words(rng: &mut Rng, pairs: usize) -> Vec<u32> {
    let mut words = Vec::new();
    for _ in 0..pairs {
        words.push(rng.next_u64() as u32);
        let info = &RECORDS[rng.below(RECORDS.len() as u64) as usize];
        words.push(info.value | (rng.next_u64() as u32 & !info.mask));
    }
    words
}

fn agree(words: &[u32], features: Features) {
    for &word in words {
        assert_eq!(
            decode_for(word, features),
            decode_linear_for(word, features),
            "{word:08x} with {features:?}"
        );
    }
}

#[test]
fn the_decision_tree_agrees_with_the_linear_decoder() {
    let mut rng = Rng(0xa64);
    let v8x: Vec<u32> = parse(VECTORS_V8X)
        .into_iter()
        .map(|(word, _)| word)
        .collect();
    let mut words: Vec<u32> = vectors().into_iter().map(|(word, _)| word).collect();
    words.extend(&v8x);
    words.extend(random_words(&mut rng, 50_000));
    agree(&words, Features::SET_3D);
    agree(&words, Features::ALL);
    // The other models differ from these two only on the records of the
    // later sets, which the vectors of the union reach.
    let mut words = v8x;
    words.extend(random_words(&mut rng, 1_000));
    for features in other_models(&mut rng) {
        agree(&words, features);
    }
}

/// A model without a set falls through to the record that the base gives
/// the word, never to a record of a set that it lacks (E2).
#[test]
fn a_missing_feature_falls_through() {
    let mut rng = Rng(0xe2);
    for _ in 0..200_000 {
        let info = &RECORDS[rng.below(RECORDS.len() as u64) as usize];
        let word = info.value | (rng.next_u64() as u32 & !info.mask);
        let base = decode(word);
        if let Some(decoded) = base {
            assert!(Features::SET_3D.contains(decoded.record.info().features));
        }
        let all = decode_for(word, Features::ALL);
        match all {
            // The union decodes a record of the base set: the base agrees.
            Some(decoded) if Features::SET_3D.contains(decoded.record.info().features) => {
                assert_eq!(base, all, "{word:08x}")
            }
            // A record of a later set wins in the union: the base gives what
            // it gives without that set, and that record is less specific.
            Some(decoded) => {
                if let Some(fallback) = base {
                    assert!(
                        fallback.record.info().priority > decoded.record.info().priority,
                        "{word:08x}"
                    );
                }
            }
            None => assert_eq!(base, None, "{word:08x}"),
        }
    }
}

/// T3: the records that no selected set reaches, from the same dump. None is
/// a selected record, and each names the features that keep it out.
#[test]
fn the_outside_list_holds_the_records_of_other_features() {
    let selected: BTreeSet<&str> = RECORDS.iter().map(|info| info.name).collect();
    let mut count = 0;
    for line in OUTSIDE.lines().filter(|line| !line.starts_with('#')) {
        let parts: Vec<&str> = line.split(' ').collect();
        let [mask, value, name, features] = parts.as_slice() else {
            panic!("an outside line is `mask value record features`: {line}");
        };
        let mask = u32::from_str_radix(mask, 16).expect("a hex mask");
        let value = u32::from_str_radix(value, 16).expect("a hex value");
        assert_eq!(value & !mask, 0, "{name}");
        assert!(!selected.contains(name), "{name} is selected");
        assert!(!features.is_empty(), "{name}");
        count += 1;
    }
    assert!(count > 0);
    // SVE and SME are outside every model (M1).
    assert!(OUTSIDE.contains(" SVE") || OUTSIDE.contains(",SVE"));
}

#[test]
fn the_record_table_is_consistent() {
    assert_eq!(RECORDS.len(), Record::COUNT);
    let mut priorities = BTreeSet::new();
    for (index, info) in RECORDS.iter().enumerate() {
        let record = Record::from_index(index).expect("a record for each table row");
        assert_eq!(record as usize, index);
        assert_eq!(record.name(), info.name);
        assert_eq!(info.value & !info.mask, 0, "{}", info.name);
        assert!(priorities.insert(info.priority), "{}", info.name);
        // The free bits that a field names do not overlap the fixed bits.
        for field in info.fields {
            for part in field.parts {
                let bits = (((1u64 << part.len) - 1) as u32) << part.word_lsb;
                assert_eq!(bits & info.mask, 0, "{} {}", info.name, field.name);
            }
        }
    }
    assert!(Record::from_index(Record::COUNT).is_none());
}
