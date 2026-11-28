//! O1 of cards C1 to C4 against the Sail C model (`just
//! tcg-rv64-lockstep`): streams of a group (`integer`, `memory`, `fp` or
//! `privileged`, whose `--length` counts items)
//! until every form has run `--per-form` times, in lockstep with the
//! physical writes compared, and optionally the cases of the regression
//! corpus that `just ci::check` replays. For `fp` every one of the five
//! rounding modes must also have run `--per-form` times in the field and
//! under `frm` each.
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
    let mut length = 0usize;
    let mut encodings = None;
    let mut group = Group::Integer;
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
            "--group" => {
                group = match value().as_str() {
                    "integer" => Group::Integer,
                    "memory" => Group::Memory,
                    "fp" => Group::Fp,
                    "privileged" => Group::Privileged,
                    other => panic!("no group {other}: integer, memory, fp or privileged"),
                }
            }
            other => panic!("unknown argument {other}"),
        }
    }
    let library = std::env::var_os("VMLAB_SAIL_ORACLE").expect("VMLAB_SAIL_ORACLE");
    let config = std::env::var_os("VMLAB_SAIL_CONFIG").expect("VMLAB_SAIL_CONFIG");
    let memory = Memory::new(stream::BASE, vec![0; stream::IMAGE]).unwrap();
    let mut oracle = Compared::new(
        Sail::open(library.as_ref(), config.as_ref(), memory).expect("open the Sail oracle"),
    );
    let name = match group {
        Group::Integer => "integer",
        Group::Fp => "fp",
        Group::Privileged => "privileged",
        _ => "memory",
    };
    if length == 0 {
        length = if group == Group::Privileged { 24 } else { 512 };
    }
    if let Some(path) = encodings {
        match group {
            Group::Integer => boot_encodings(&mut oracle, &path, seed),
            Group::Fp => fp_boot_encodings(&mut oracle, &path, seed),
            Group::Privileged => privileged_boot_encodings(&mut oracle, &path, seed),
            _ => boot_encodings_memory(&mut oracle, &path, seed),
        }
        return;
    }
    let forms_wanted: Vec<String> = if group == Group::Privileged {
        vmlab_hv_tcg_rv64::oracle::privileged::FORMS
            .iter()
            .map(|form| form.to_string())
            .collect()
    } else {
        stream::mnemonics(group)
            .iter()
            .map(|m| format!("{m:?}").to_lowercase())
            .collect()
    };
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let mut modes: BTreeMap<u8, u64> = BTreeMap::new();
    let modes_wanted: &[u8] = match group {
        Group::Fp => &[0, 1, 2, 3, 4, 8, 9, 10, 11, 12],
        _ => &[],
    };
    let mut cases = Vec::new();
    let mut seed_cases = Vec::new();
    let mut steps = 0u64;
    let mut streams = 0u64;
    let started = Instant::now();
    loop {
        let done = forms_wanted
            .iter()
            .all(|form| forms.get(form).copied().unwrap_or(0) >= per_form)
            && (group == Group::Privileged
                || forms
                    .iter()
                    .filter(|(name, _)| name.starts_with("c."))
                    .all(|(_, count)| *count >= per_form))
            && modes_wanted
                .iter()
                .all(|mode| modes.get(mode).copied().unwrap_or(0) >= per_form);
        if done && (corpus_out.is_none() || cases.len().max(seed_cases.len()) >= corpus_cases) {
            break;
        }
        let stream_seed = seed.wrapping_mul(1_000_003).wrapping_add(streams);
        let stream = stream::stream(group, stream_seed, length);
        let executed = match lockstep_stream(&mut oracle, &stream) {
            Ok(executed) => executed,
            Err(error) => {
                eprintln!("stream seed {stream_seed}: {error}");
                std::process::exit(1);
            }
        };
        if group == Group::Privileged && seed_cases.len() < corpus_cases && corpus_out.is_some() {
            oracle.reset(&stream.initial, &stream.memory).unwrap();
            let mut writes = Vec::new();
            for _ in 0..executed.steps {
                writes.extend(oracle.step().unwrap());
            }
            seed_cases.push(corpus::SeedCase {
                seed: stream_seed,
                items: length,
                steps: executed.steps,
                end: oracle.state().unwrap(),
                writes,
            });
        } else if group != Group::Privileged && cases.len() < corpus_cases {
            oracle.reset(&stream.initial, &stream.memory).unwrap();
            let mut writes = Vec::new();
            for _ in 0..executed.steps {
                writes.extend(oracle.step().unwrap());
            }
            cases.push(Case {
                name: format!("{name}-{stream_seed}"),
                steps: executed.steps,
                memory: stream.memory.clone(),
                start: stream.initial.clone(),
                end: oracle.state().unwrap(),
                writes,
            });
        }
        steps += executed.steps;
        streams += 1;
        for (form, count) in executed.forms {
            *forms.entry(form).or_insert(0) += count;
        }
        for (mode, count) in executed.modes {
            *modes.entry(mode).or_insert(0) += count;
        }
        if streams.is_multiple_of(200) {
            let least = forms
                .iter()
                .filter(|(n, _)| forms_wanted.contains(n) || group != Group::Privileged)
                .min_by_key(|(_, c)| **c)
                .map(|(n, c)| format!("{n} {c}"));
            eprintln!("{streams} streams, {steps} instructions, least: {least:?}");
        }
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "group {name} seed {seed} per-form {per_form}: {streams} streams, {steps} instructions, no difference, {seconds:.1} s"
    );
    println!(
        "lockstep rate: {:.0} instructions/s (both sides and the comparison)",
        steps as f64 / seconds
    );
    for (form, count) in &forms {
        println!("  {form} {count}");
    }
    for (mode, count) in &modes {
        let how = if *mode >= 8 { "frm" } else { "field" };
        println!("  rounding mode {} by {how}: {count}", mode & 7);
    }
    if let Some(path) = corpus_out {
        let card = match group {
            Group::Integer => "C1",
            Group::Fp => "C3",
            Group::Privileged => "C4",
            _ => "C2",
        };
        let header = format!(
            "# The regression corpus of the {name} group (card {card}), made by\n# `just tcg-rv64-lockstep` against the Sail C model with rv64-3b.json, seed {seed}.\n"
        );
        let body = if group == Group::Privileged {
            corpus::render_seeds(&seed_cases)
        } else {
            corpus::render(&cases)
        };
        std::fs::write(&path, header + &body).expect("write the corpus");
        println!(
            "wrote {} cases to {path}",
            cases.len().max(seed_cases.len())
        );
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

/// The executed encodings of the template boots that fall in the memory
/// group, each as one step from random registers with its base register
/// pointing it into a data window of random bytes, aligned for an
/// instruction of A. An `sc` runs after an `lr` of its address, `lr x0`,
/// so that it can store: two steps.
fn boot_encodings_memory(oracle: &mut impl StepCpu, path: &str, seed: u64) {
    use vmlab_hv_lockstep::State;
    use vmlab_hv_tcg_rv64::decode::{Format, Mnemonic, decode};
    use vmlab_hv_tcg_rv64::oracle::{COMPARED_CSRS, Rv64};
    let text = std::fs::read_to_string(path).expect("read the encodings");
    let names: std::collections::BTreeSet<Mnemonic> =
        stream::mnemonics(Group::Memory).into_iter().collect();
    let mut rng = stream::Rng::new(seed);
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let (mut steps, mut count, mut outside, mut through_x0) = (0u64, 0u64, 0u64, 0u64);
    let started = Instant::now();
    let code = stream::IMAGE / 2;
    let window = 0x1000usize;
    for line in text.lines() {
        let Ok(word) = u32::from_str_radix(line.trim(), 16) else {
            continue;
        };
        let insn = decode(word as u16, (word >> 16) as u16);
        if !names.contains(&insn.mnemonic) {
            outside += 1;
            continue;
        }
        if insn.rs1 == 0 && insn.mnemonic.format() != Format::System {
            // An access through x0 reaches no RAM in one step.
            through_x0 += 1;
            continue;
        }
        count += 1;
        *forms.entry(stream::form(&insn)).or_insert(0) += 1;
        let mut image = vec![0u8; stream::IMAGE];
        for byte in &mut image[window..window + stream::WINDOW as usize] {
            *byte = rng.next_u64() as u8;
        }
        let mut state = State {
            pc: stream::BASE + code as u64,
            ..State::default()
        };
        for r in 1..32 {
            state.gpr[r] = stream::value(&mut rng);
        }
        for csr in COMPARED_CSRS {
            state.csrs.insert(*csr, 0);
        }
        let mut at = code;
        let mut n = 1;
        if matches!(insn.mnemonic, Mnemonic::ScW | Mnemonic::ScD) {
            let lr = if insn.mnemonic == Mnemonic::ScW {
                Mnemonic::LrW
            } else {
                Mnemonic::LrD
            };
            let lr = stream::encode(lr, 0, insn.rs1, 0, 0).expect("lr");
            image[at..at + 4].copy_from_slice(&lr.to_le_bytes());
            at += 4;
            n = 2;
        }
        let bytes = if insn.len == 2 {
            (word as u16).to_le_bytes().to_vec()
        } else {
            word.to_le_bytes().to_vec()
        };
        image[at..at + bytes.len()].copy_from_slice(&bytes);
        if insn.mnemonic.format() == Format::System {
            // A fence names no register.
        } else {
            let size = stream::access_bytes(insn.mnemonic);
            let atomic = insn.mnemonic.format() == Format::Atomic;
            let offset = if atomic || rng.below(2) == 0 {
                rng.below(stream::WINDOW / size) * size
            } else {
                rng.below(stream::WINDOW - size + 1)
            };
            let address = stream::BASE + (window as u64) + offset;
            state.gpr[usize::from(insn.rs1)] = address.wrapping_sub(insn.imm as u64);
        }
        let memory = Memory::new(stream::BASE, image).unwrap();
        let mut core = Rv64::new(memory.clone());
        if let Err(error) = vmlab_hv_lockstep::run(&mut core, oracle, &state, &memory, n) {
            eprintln!("boot encodings: {word:08x}: {error}");
            std::process::exit(1);
        }
        steps += n;
    }
    println!(
        "boot encodings {path}: {count} of the memory group ({through_x0} more through x0, not run), {outside} outside it; {steps} instructions in lockstep, no difference, {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for (form, count) in &forms {
        println!("  {form} {count}");
    }
}

/// The executed encodings of the template boots that fall in the FP group,
/// F and D and the accesses of `fflags`, `frm` and `fcsr`: each one step
/// from random registers, random FP registers, a random `fcsr` with a mode
/// in `frm` and FS on. The base register of a load or a store points so
/// that the access lands inside the image.
fn fp_boot_encodings(oracle: &mut impl StepCpu, path: &str, seed: u64) {
    use vmlab_hv_lockstep::State;
    use vmlab_hv_tcg_rv64::decode::{Mnemonic, decode};
    use vmlab_hv_tcg_rv64::oracle::FP_CSRS;
    use vmlab_hv_tcg_rv64::oracle::Rv64;
    use vmlab_hv_tcg_rv64::state::{FCSR, FFLAGS, FRM, MSTATUS, MSTATUS_RESET};
    let text = std::fs::read_to_string(path).expect("read the encodings");
    let mut rng = stream::Rng::new(seed);
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let (mut steps, mut outside) = (0u64, 0u64);
    let started = Instant::now();
    let at = stream::IMAGE / 2;
    for line in text.lines() {
        let Ok(word) = u32::from_str_radix(line.trim(), 16) else {
            continue;
        };
        let insn = decode(word as u16, (word >> 16) as u16);
        let csr = matches!(
            insn.mnemonic,
            Mnemonic::Csrrw
                | Mnemonic::Csrrs
                | Mnemonic::Csrrc
                | Mnemonic::Csrrwi
                | Mnemonic::Csrrsi
                | Mnemonic::Csrrci
        ) && matches!(insn.extra, 1..=3);
        if !insn.mnemonic.is_fp() && !csr {
            outside += 1;
            continue;
        }
        *forms.entry(stream::form(&insn)).or_insert(0) += 1;
        let mut image = vec![0u8; stream::IMAGE];
        for chunk in (0..stream::IMAGE).step_by(8) {
            if chunk != at {
                image[chunk..chunk + 8].copy_from_slice(&stream::fp_value(&mut rng).to_le_bytes());
            }
        }
        let bytes = if insn.len == 2 {
            (word as u16).to_le_bytes().to_vec()
        } else {
            word.to_le_bytes().to_vec()
        };
        image[at..at + 8].fill(0);
        image[at..at + bytes.len()].copy_from_slice(&bytes);
        let memory = Memory::new(stream::BASE, image).unwrap();
        let mut state = State {
            pc: stream::BASE + at as u64,
            ..State::default()
        };
        for r in 1..32 {
            state.gpr[r] = stream::value(&mut rng);
        }
        if matches!(
            insn.mnemonic,
            Mnemonic::Flw | Mnemonic::Fld | Mnemonic::Fsw | Mnemonic::Fsd
        ) && insn.rs1 != 0
        {
            // An access at a quarter of the image, aligned.
            let target = stream::BASE + (stream::IMAGE / 4) as u64;
            state.gpr[usize::from(insn.rs1)] = target.wrapping_sub(insn.imm as u64);
        }
        for f in state.fpr.iter_mut() {
            *f = stream::fp_value(&mut rng);
        }
        let fcsr = rng.below(5) << 5 | rng.below(32);
        let fs = 1 + rng.below(3);
        let mstatus = MSTATUS_RESET | fs << 13 | if fs == 3 { 1 << 63 } else { 0 };
        for csr in FP_CSRS {
            state.csrs.insert(*csr, 0);
        }
        state.csrs.insert(FFLAGS, fcsr & 0x1f);
        state.csrs.insert(FRM, fcsr >> 5);
        state.csrs.insert(FCSR, fcsr);
        state.csrs.insert(MSTATUS, mstatus);
        let mut core = Rv64::new(memory.clone());
        if let Err(error) = vmlab_hv_lockstep::run(&mut core, oracle, &state, &memory, 1) {
            eprintln!("boot encodings: {error}");
            std::process::exit(1);
        }
        steps += 1;
    }
    println!(
        "boot encodings {path}: {steps} of the FP group, {outside} outside it; {steps} instructions in lockstep, no difference, {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for (form, count) in &forms {
        println!("  {form} {count}");
    }
}

/// The executed encodings of the template boots that fall in the
/// privileged group (card C4): every SYSTEM instruction but the accesses of
/// the FP CSRs (card C3's), each run one step in M, S and U from random
/// registers and random legal CSRs, with PMP open and `satp` Bare so that
/// the fetch succeeds, and no interrupt enabled.
fn privileged_boot_encodings(oracle: &mut impl StepCpu, path: &str, seed: u64) {
    use vmlab_hv_lockstep::State;
    use vmlab_hv_tcg_rv64::decode::decode;
    use vmlab_hv_tcg_rv64::oracle::{PRIVILEGED_CSRS, Rv64, legalized};
    let text = std::fs::read_to_string(path).expect("read the encodings");
    let mut rng = stream::Rng::new(seed);
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let (mut steps, mut outside, mut encodings) = (0u64, 0u64, 0u64);
    let started = Instant::now();
    let at = 0x1000usize;
    for line in text.lines() {
        let Ok(word) = u32::from_str_radix(line.trim(), 16) else {
            continue;
        };
        let compressed = word & 3 != 3;
        let fp_csr = word & 0x7f == 0x73 && (word >> 12) & 3 != 0 && matches!(word >> 20, 1..=3);
        if (compressed && word as u16 != 0x9002) || (!compressed && word & 0x7f != 0x73) || fp_csr {
            outside += 1;
            continue;
        }
        encodings += 1;
        let insn = decode(word as u16, (word >> 16) as u16);
        *forms.entry(stream::form(&insn)).or_insert(0) += 1;
        let mut image = vec![0u8; stream::IMAGE];
        let bytes = if compressed {
            (word as u16).to_le_bytes().to_vec()
        } else {
            word.to_le_bytes().to_vec()
        };
        image[at..at + bytes.len()].copy_from_slice(&bytes);
        let memory = Memory::new(stream::BASE, image).unwrap();
        for privilege in [3u8, 1, 0] {
            let mut state = State {
                pc: stream::BASE + at as u64,
                privilege,
                ..State::default()
            };
            for r in 1..32 {
                state.gpr[r] = stream::value(&mut rng);
            }
            for &csr in PRIVILEGED_CSRS {
                state.csrs.insert(csr, stream::value(&mut rng));
            }
            // PMP open to S and U through entry 0 alone, `satp` Bare, no
            // interrupt enabled, MPRV off.
            state.csrs.insert(0x3a0, 0x1f);
            state.csrs.insert(0x3a2, 0);
            state.csrs.insert(0x3b0, (1 << 54) - 1);
            state.csrs.insert(0x180, rng.below(0x10000) << 44);
            state.csrs.insert(0x304, 0);
            let status = state.csrs[&0x300] & !(1 << 17);
            state.csrs.insert(0x300, status);
            state.csrs.insert(0x100, status);
            let state = legalized(&state);
            let mut core = Rv64::new(memory.clone());
            if let Err(error) = vmlab_hv_lockstep::run(&mut core, oracle, &state, &memory, 1) {
                eprintln!("boot encoding {word:08x} at privilege {privilege}: {error}");
                std::process::exit(1);
            }
            steps += 1;
        }
    }
    println!(
        "boot encodings {path}: {encodings} of the privileged group, {outside} outside it; {steps} steps in lockstep (M, S and U each), no difference, {:.1} s",
        started.elapsed().as_secs_f64()
    );
    for (form, count) in &forms {
        println!("  {form} {count}");
    }
}
