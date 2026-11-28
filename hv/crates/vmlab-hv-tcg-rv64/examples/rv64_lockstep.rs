//! O1 of card C1 against the Sail C model (`just tcg-rv64-lockstep`):
//! streams of a group until every form has run `--per-form` times, in
//! lockstep, and optionally the cases of the regression corpus that
//! `just ci::check` replays.
//!
//! Environment: VMLAB_SAIL_ORACLE (the adapter library) and
//! VMLAB_SAIL_CONFIG (`oracle/rv64-3b.json`).
use std::collections::BTreeMap;
use std::time::Instant;
use vmlab_hv_lockstep::sail::Sail;
use vmlab_hv_lockstep::{Memory, StepCpu};
use vmlab_hv_tcg_rv64::oracle::corpus::{self, Case};
use vmlab_hv_tcg_rv64::oracle::stream::{self, Group};
use vmlab_hv_tcg_rv64::oracle::{Compared, lockstep_stream};

fn main() {
    let mut per_form = 1000u64;
    let mut seed = 1u64;
    let mut corpus_out = None;
    let mut corpus_cases = 64usize;
    let mut length = 512usize;
    let mut encodings = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().expect("a value");
        match arg.as_str() {
            "--per-form" => per_form = value().parse().expect("a count"),
            "--seed" => seed = value().parse().expect("a seed"),
            "--length" => length = value().parse().expect("a length"),
            "--corpus-out" => corpus_out = Some(value()),
            "--corpus-cases" => corpus_cases = value().parse().expect("a count"),
            "--encodings" => encodings = Some(value()),
            "--group" => assert_eq!(value(), "integer", "card C1 has the integer group"),
            other => panic!("unknown argument {other}"),
        }
    }
    let library = std::env::var_os("VMLAB_SAIL_ORACLE").expect("VMLAB_SAIL_ORACLE");
    let config = std::env::var_os("VMLAB_SAIL_CONFIG").expect("VMLAB_SAIL_CONFIG");
    let memory = Memory::new(stream::BASE, vec![0; stream::IMAGE]).unwrap();
    let mut oracle = Compared::new(
        Sail::open(library.as_ref(), config.as_ref(), memory).expect("open the Sail oracle"),
    );
    if let Some(path) = encodings {
        boot_encodings(&mut oracle, &path, seed);
        return;
    }
    let forms_wanted: Vec<String> = stream::mnemonics(Group::Integer)
        .iter()
        .map(|m| format!("{m:?}").to_lowercase())
        .collect();
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let mut cases = Vec::new();
    let mut steps = 0u64;
    let mut streams = 0u64;
    let started = Instant::now();
    loop {
        let done = forms_wanted
            .iter()
            .all(|form| forms.get(form).copied().unwrap_or(0) >= per_form)
            && forms
                .iter()
                .filter(|(name, _)| name.starts_with("c."))
                .all(|(_, count)| *count >= per_form);
        if done && (corpus_out.is_none() || cases.len() >= corpus_cases) {
            break;
        }
        let stream_seed = seed.wrapping_mul(1_000_003).wrapping_add(streams);
        let stream = stream::stream(Group::Integer, stream_seed, length);
        let executed = match lockstep_stream(&mut oracle, &stream) {
            Ok(executed) => executed,
            Err(error) => {
                eprintln!("stream seed {stream_seed}: {error}");
                std::process::exit(1);
            }
        };
        if cases.len() < corpus_cases {
            oracle.reset(&stream.initial, &stream.memory).unwrap();
            for _ in 0..executed.steps {
                oracle.step().unwrap();
            }
            cases.push(Case {
                name: format!("integer-{stream_seed}"),
                steps: executed.steps,
                memory: stream.memory.clone(),
                start: stream.initial.clone(),
                end: oracle.state().unwrap(),
            });
        }
        steps += executed.steps;
        streams += 1;
        for (form, count) in executed.forms {
            *forms.entry(form).or_insert(0) += count;
        }
        if streams.is_multiple_of(200) {
            let least = forms
                .iter()
                .min_by_key(|(_, c)| **c)
                .map(|(n, c)| format!("{n} {c}"));
            eprintln!("{streams} streams, {steps} instructions, least: {least:?}");
        }
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "group integer seed {seed} per-form {per_form}: {streams} streams, {steps} instructions, no difference, {seconds:.1} s"
    );
    println!(
        "lockstep rate: {:.0} instructions/s (both sides and the comparison)",
        steps as f64 / seconds
    );
    for (form, count) in &forms {
        println!("  {form} {count}");
    }
    if let Some(path) = corpus_out {
        let header = format!(
            "# The regression corpus of the integer group (card C1), made by\n# `just tcg-rv64-lockstep` against the Sail C model with rv64-3b.json, seed {seed}.\n"
        );
        std::fs::write(&path, header + &corpus::render(&cases)).expect("write the corpus");
        println!("wrote {} cases to {path}", cases.len());
    }
}

/// The executed encodings of the template boots (DESIGN.md M2, one hex word
/// a line) that fall in the integer group: the straight-line ones in
/// streams of 400 from random registers, each jump and branch as one step
/// from random registers (its target is not fetched in one step).
fn boot_encodings(oracle: &mut impl StepCpu, path: &str, seed: u64) {
    use vmlab_hv_lockstep::State;
    use vmlab_hv_tcg_rv64::decode::{Format, Mnemonic, decode};
    use vmlab_hv_tcg_rv64::oracle::{COMPARED_CSRS, Rv64};
    let text = std::fs::read_to_string(path).expect("read the encodings");
    let names: std::collections::BTreeSet<Mnemonic> =
        stream::mnemonics(Group::Integer).into_iter().collect();
    let (mut straight, mut control) = (Vec::new(), Vec::new());
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let mut outside = 0u64;
    for line in text.lines() {
        let Ok(word) = u32::from_str_radix(line.trim(), 16) else {
            continue;
        };
        let insn = decode(word as u16, (word >> 16) as u16);
        if !names.contains(&insn.mnemonic) {
            outside += 1;
            continue;
        }
        *forms.entry(stream::form(&insn)).or_insert(0) += 1;
        let bytes = if insn.len == 2 {
            (word as u16).to_le_bytes().to_vec()
        } else {
            word.to_le_bytes().to_vec()
        };
        if matches!(insn.mnemonic.format(), Format::B | Format::J)
            || insn.mnemonic == Mnemonic::Jalr
        {
            control.push(bytes);
        } else {
            straight.push(bytes);
        }
    }
    let mut rng = stream::Rng::new(seed);
    let random_state = |rng: &mut stream::Rng| {
        let mut state = State {
            pc: stream::BASE,
            ..State::default()
        };
        for r in 1..32 {
            state.gpr[r] = stream::value(rng);
        }
        for csr in COMPARED_CSRS {
            state.csrs.insert(*csr, 0);
        }
        state
    };
    let mut steps = 0u64;
    let started = Instant::now();
    for chunk in straight.chunks(400) {
        let mut image: Vec<u8> = chunk.concat();
        let n = chunk.len() as u64;
        image.resize(stream::IMAGE, 0);
        let memory = Memory::new(stream::BASE, image).unwrap();
        let state = random_state(&mut rng);
        let mut core = Rv64::new(memory.clone());
        if let Err(error) = vmlab_hv_lockstep::run(&mut core, oracle, &state, &memory, n) {
            eprintln!("boot encodings: {error}");
            std::process::exit(1);
        }
        steps += n;
    }
    for bytes in &control {
        let mut image = vec![0u8; stream::IMAGE];
        let at = stream::IMAGE / 2;
        image[at..at + bytes.len()].copy_from_slice(bytes);
        let memory = Memory::new(stream::BASE, image).unwrap();
        let mut state = random_state(&mut rng);
        state.pc = stream::BASE + at as u64;
        let mut core = Rv64::new(memory.clone());
        if let Err(error) = vmlab_hv_lockstep::run(&mut core, oracle, &state, &memory, 1) {
            eprintln!("boot encodings: {error}");
            std::process::exit(1);
        }
        steps += 1;
    }
    println!(
        "boot encodings {path}: {} of the integer group ({} straight-line, {} jumps and branches), {outside} outside it; {steps} instructions in lockstep, no difference, {:.1} s",
        straight.len() + control.len(),
        straight.len(),
        control.len(),
        started.elapsed().as_secs_f64()
    );
    for (form, count) in &forms {
        println!("  {form} {count}");
    }
}
