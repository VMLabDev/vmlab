//! The decoder against `llvm-mc --show-inst` (DESIGN.md G1, M1): LLVM prints
//! the record name of an encoding, so it is an exact oracle for the decoder.
//!
//! Usage:
//!   a64_mc --llvm-mc <bin> [--set S] [--count N] [--seed S] [--jobs J]
//!       compare `--count` random words of the records of the set.
//!   a64_mc --llvm-mc <bin> [--set S] --vectors-out <file>
//!       write a committed vector file: words of every record of the set,
//!       and random words, each with the name that LLVM gives.
//!   a64_mc --llvm-mc <bin> [--set S] --vectors-check <file>
//!       make the vector file again in memory and compare.
//!
//! `--set` names a selected set of `tables/sets.toml`, or `all` (the
//! default) for the union of them. Both sides then have the features of that
//! set alone: `llvm-mc` its `-mattr`, and our decoder `decode_for` with them
//! (phase-aarch64-v8x, E1 and E2). The vector file of the base set
//! (`tests/vectors.txt`) holds the records of the base set. The file of
//! `all` (`tests/vectors-v8x.txt`) holds the records of the other sets.
//!
//! A word where LLVM names a record and our decoder says Undefined is
//! allowed only where an entry of `tables/constraints.toml` refuses that
//! record (G1d). The run counts those per record. Any other difference fails.

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use vmlab_hv_tcg_aarch64::generated::decode::{FEATURE_ATTRIBUTES, RECORDS, SETS};
use vmlab_hv_tcg_aarch64::oracle::stream::Rng;
use vmlab_hv_tcg_aarch64::{Features, decode_for, decode_unconstrained_for};

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// The record names that `llvm-mc` gives for `words`. `None`: LLVM calls the
/// encoding invalid.
fn llvm_names(
    llvm_mc: &str,
    features: Features,
    words: &[u32],
) -> Result<Vec<Option<String>>, Failure> {
    let mut input = String::with_capacity(words.len() * 20);
    for word in words {
        let [a, b, c, d] = word.to_le_bytes();
        input.push_str(&format!("{a:#04x} {b:#04x} {c:#04x} {d:#04x}\n"));
    }
    let attributes: Vec<String> = FEATURE_ATTRIBUTES
        .iter()
        .enumerate()
        .filter(|(bit, _)| features.contains(Features(1 << bit)))
        .map(|(_, name)| format!("+{name}"))
        .collect();
    let mut child = Command::new(llvm_mc)
        .args(["--disassemble", "--show-inst", "--triple=aarch64"])
        .arg(format!("-mattr={}", attributes.join(",")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("llvm-mc has no stdin")?;
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output()?;
    writer
        .join()
        .map_err(|_| "the writer of llvm-mc's input panicked")??;
    if !output.status.success() {
        return Err(format!(
            "llvm-mc failed: {}",
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("")
        )
        .into());
    }
    // A warning names the line of an invalid encoding: `<stdin>:LINE:COL: warning: invalid ...`.
    let mut invalid = vec![false; words.len()];
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        if !line.contains("invalid instruction encoding") {
            continue;
        }
        let number: usize = line
            .split(':')
            .nth(1)
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| format!("a warning of llvm-mc without a line number: {line}"))?;
        *invalid
            .get_mut(number.wrapping_sub(1))
            .ok_or("a warning of llvm-mc for a line that was not sent")? = true;
    }
    // Each valid word gives one `<MCInst #number NAME` in the order of the input.
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut names = stdout.lines().filter_map(|line| {
        let rest = line.split("<MCInst #").nth(1)?;
        rest.split_whitespace()
            .nth(1)
            .map(|name| name.trim_end_matches('>').to_string())
    });
    let mut result = Vec::with_capacity(words.len());
    for bad in invalid {
        if bad {
            result.push(None);
        } else {
            result.push(Some(names.next().ok_or(
                "llvm-mc printed fewer instructions than it took valid words",
            )?));
        }
    }
    if names.next().is_some() {
        return Err("llvm-mc printed more instructions than it took words".into());
    }
    Ok(result)
}

/// The fixed bits of a record with random free bits.
fn of_record(rng: &mut Rng, index: usize) -> u32 {
    let info = &RECORDS[index];
    info.value | (rng.next_u64() as u32 & !info.mask)
}

/// The features of `--set`.
fn set_features(name: &str) -> Result<Features, Failure> {
    if name == "all" {
        return Ok(Features::ALL);
    }
    SETS.iter()
        .find(|(set, _)| *set == name)
        .map(|(_, features)| features.union(Features::SET_3D))
        .ok_or_else(|| format!("sets.toml selects no set {name:?}").into())
}

/// The records that a model with `features` decodes.
fn records_for(features: Features) -> Vec<usize> {
    (0..RECORDS.len())
        .filter(|index| features.contains(RECORDS[*index].features))
        .collect()
}

#[derive(Default)]
struct Tally {
    words: u64,
    same_record: u64,
    both_undefined: u64,
    /// Our constraint refuses what LLVM names, by record.
    constrained: BTreeMap<&'static str, u64>,
    different: u64,
    /// The differences by the two names, with a count and one word each.
    pairs: BTreeMap<(&'static str, String), (u64, u32)>,
}

impl Tally {
    fn add(&mut self, features: Features, word: u32, llvm: Option<&str>) {
        self.words += 1;
        let ours = decode_for(word, features).map(|decoded| decoded.record.name());
        match (ours, llvm) {
            (Some(a), Some(b)) if a == b => self.same_record += 1,
            (None, None) => self.both_undefined += 1,
            _ => {
                // LLVM names a record that one of our constraints refuses.
                let refused = decode_unconstrained_for(word, features)
                    .filter(|record| record.info().constrained && Some(record.name()) == llvm);
                if let (None, Some(record)) = (ours, refused) {
                    *self.constrained.entry(record.name()).or_default() += 1;
                    return;
                }
                self.different += 1;
                let pair = (
                    ours.unwrap_or("(undefined)"),
                    llvm.unwrap_or("(undefined)").to_string(),
                );
                self.pairs.entry(pair).or_insert((0, word)).0 += 1;
            }
        }
    }

    fn merge(&mut self, other: Tally) {
        self.words += other.words;
        self.same_record += other.same_record;
        self.both_undefined += other.both_undefined;
        self.different += other.different;
        for (record, count) in other.constrained {
            *self.constrained.entry(record).or_default() += count;
        }
        for (pair, (count, word)) in other.pairs {
            self.pairs.entry(pair).or_insert((0, word)).0 += count;
        }
    }

    fn report(&self) {
        println!(
            "words={} same_record={} both_undefined={} refused_by_a_constraint={} different={}",
            self.words,
            self.same_record,
            self.both_undefined,
            self.constrained.values().sum::<u64>(),
            self.different
        );
        for (record, count) in &self.constrained {
            println!("  constraint refuses {record}: {count} words that llvm-mc names");
        }
        for ((ours, llvm), (count, word)) in &self.pairs {
            println!(
                "  different: ours {ours} / llvm-mc {llvm}: {count} words, for example {word:08x}"
            );
        }
    }
}

/// The words of a vector file: for each of `records` its fixed bits with
/// the free bits zero, all ones, and twice random, and one word that decodes
/// to it with `features`. Then random words.
fn vector_words(seed: u64, features: Features, records: &[usize]) -> Vec<u32> {
    let mut rng = Rng(seed);
    let mut words = Vec::new();
    for &index in records {
        let info = &RECORDS[index];
        words.push(info.value);
        words.push(info.value | !info.mask);
        words.push(of_record(&mut rng, index));
        words.push(of_record(&mut rng, index));
        // One word that decodes to the record, where the constraints allow
        // one: random free bits rarely satisfy a narrow constraint.
        if let Some(word) = (0..5000)
            .map(|_| of_record(&mut rng, index))
            .find(|word| {
                decode_for(*word, features).is_some_and(|decoded| decoded.record as usize == index)
            })
        {
            words.push(word);
        }
    }
    for _ in 0..2000 {
        words.push(rng.next_u64() as u32);
    }
    words
}

fn vector_file(llvm_mc: &str, features: Features) -> Result<String, Failure> {
    // The file of the base set keeps the words, the seed and the header that
    // the decoder of phase 3d made, so the base decodes unchanged (E2). The
    // file of a larger model holds the records that the base lacks.
    let base = features == Features::SET_3D;
    let records: Vec<usize> = records_for(features)
        .into_iter()
        .filter(|index| base || !Features::SET_3D.contains(RECORDS[*index].features))
        .collect();
    let words = vector_words(
        if base { VECTOR_SEED } else { VECTOR_SEED_V8X },
        features,
        &records,
    );
    let names = llvm_names(llvm_mc, features, &words)?;
    let mut text = String::from(if base {
        "# Encodings with the record name that `llvm-mc --show-inst` of the pinned LLVM\n\
         # gives, or `-` for an encoding that it calls invalid. Made by\n\
         # `just tcg-a64-generate` (examples/a64_mc.rs). Do not edit.\n"
    } else {
        "# Encodings of the records outside the base set, with the record name that\n\
         # `llvm-mc --show-inst` of the pinned LLVM gives with every selected set on,\n\
         # or `-` for an encoding that it calls invalid. Made by\n\
         # `just tcg-a64-generate` (examples/a64_mc.rs --set all). Do not edit.\n"
    });
    text.push_str(
        "#\n\
         # Derived from the LLVM Project, under the Apache License v2.0 with LLVM\n\
         # Exceptions. SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n",
    );
    for (word, name) in words.iter().zip(&names) {
        text.push_str(&format!("{word:08x} {}\n", name.as_deref().unwrap_or("-")));
    }
    Ok(text)
}

/// The seed of the vector file. A change of it changes the committed file.
const VECTOR_SEED: u64 = 0x6136_3476_6563;

/// The seed of the vector file of the sets after the base.
const VECTOR_SEED_V8X: u64 = 0x6136_3476_3878;

fn compare(
    llvm_mc: &str,
    features: Features,
    count: u64,
    seed: u64,
    jobs: u64,
) -> Result<Tally, Failure> {
    let records = records_for(features);
    const CHUNK: u64 = 250_000;
    let chunks = count.div_ceil(CHUNK);
    let next = std::sync::atomic::AtomicU64::new(0);
    let total = std::sync::Mutex::new(Tally::default());
    let failure = std::sync::Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1) {
            scope.spawn(|| {
                loop {
                    let chunk = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if chunk >= chunks {
                        return;
                    }
                    // Each chunk has a seed of its own, so the words do not
                    // depend on the count of jobs.
                    let mut rng = Rng(seed ^ chunk.wrapping_mul(0x9e37_79b9_7f4a_7c15));
                    let size = CHUNK.min(count - chunk * CHUNK);
                    let words: Vec<u32> = (0..size)
                        .map(|_| {
                            // Nine words in ten are of a record of the set.
                            if rng.below(10) == 0 {
                                rng.next_u64() as u32
                            } else {
                                let index = records[rng.below(records.len() as u64) as usize];
                                of_record(&mut rng, index)
                            }
                        })
                        .collect();
                    match llvm_names(llvm_mc, features, &words) {
                        Ok(names) => {
                            let mut tally = Tally::default();
                            for (word, name) in words.iter().zip(&names) {
                                tally.add(features, *word, name.as_deref());
                            }
                            if let Ok(mut total) = total.lock() {
                                total.merge(tally);
                            }
                        }
                        Err(error) => {
                            if let Ok(mut failure) = failure.lock() {
                                *failure = Some(error.to_string());
                            }
                            return;
                        }
                    }
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().map_err(|_| "a worker panicked")? {
        return Err(error.into());
    }
    Ok(total.into_inner().map_err(|_| "a worker panicked")?)
}

fn main() -> Result<(), Failure> {
    let mut llvm_mc = String::from("llvm-mc");
    let (mut count, mut seed, mut jobs) = (10_000_000u64, 1u64, 8u64);
    let (mut vectors_out, mut vectors_check) = (None, None);
    let mut set = String::from("all");
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "--llvm-mc" => llvm_mc = value()?,
            "--set" => set = value()?,
            "--count" => count = value()?.parse()?,
            "--seed" => seed = value()?.parse()?,
            "--jobs" => jobs = value()?.parse()?,
            "--vectors-out" => vectors_out = Some(value()?),
            "--vectors-check" => vectors_check = Some(value()?),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let features = set_features(&set)?;
    if let Some(path) = vectors_out {
        let text = vector_file(&llvm_mc, features)?;
        std::fs::write(&path, &text)?;
        let count = text.lines().filter(|line| !line.starts_with('#')).count();
        println!("wrote {count} vectors to {path}");
        return Ok(());
    }
    if let Some(path) = vectors_check {
        if std::fs::read_to_string(&path)? != vector_file(&llvm_mc, features)? {
            return Err(format!(
                "{path} differs from what llvm-mc gives: run `just tcg-a64-generate`"
            )
            .into());
        }
        println!("{path} is what llvm-mc gives");
        return Ok(());
    }
    let tally = compare(&llvm_mc, features, count, seed, jobs)?;
    println!(
        "set={set} seed={seed} records={}",
        records_for(features).len()
    );
    tally.report();
    if tally.different != 0 {
        return Err(format!(
            "{} words decode to another record than llvm-mc names",
            tally.different
        )
        .into());
    }
    Ok(())
}
