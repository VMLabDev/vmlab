//! O1 inside `just ci::check`: streams of the integer group in lockstep
//! against the Sail model as the 3a interpreter runs it (the same pinned
//! model as the C oracle of `just tcg-rv64-lockstep`, interpreted from its
//! IR), live under the merge bar. The large runs against the Sail C model
//! are the recipe, and `tests/corpus.rs` replays what they stored.
use std::collections::BTreeMap;
use vmlab_hv_lockstep::Memory;
use vmlab_hv_tcg::lockstep::LockstepCpu;
use vmlab_hv_tcg_rv64::oracle::stream::{self, Group};
use vmlab_hv_tcg_rv64::oracle::{Compared, lockstep_stream_with};

#[test]
fn integer_streams_agree_with_the_interpreted_sail_model() {
    let mut model = Compared::new(
        LockstepCpu::for_lockstep(Memory::new(stream::BASE, vec![0; 4096]).unwrap()).unwrap(),
    );
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let mut steps = 0;
    // O2: the same streams on the interpreter and on the JIT forms.
    for (seed, jit) in (0..4u64).flat_map(|seed| [(seed, false), (seed, true)]) {
        let stream = stream::stream(Group::Integer, 0xc1_0000 + seed, 120);
        let executed = lockstep_stream_with(&mut model, &stream, jit)
            .unwrap_or_else(|error| panic!("seed {:#x}, jit {jit}: {error}", 0xc1_0000 + seed));
        steps += executed.steps;
        for (form, count) in executed.forms {
            *forms.entry(form).or_insert(0) += count;
        }
    }
    assert!(forms.len() > 40, "{forms:?}");
    eprintln!("{steps} instructions in lockstep, {} forms", forms.len());
}

#[test]
fn memory_streams_agree_with_the_interpreted_sail_model() {
    let mut model = Compared::new(
        LockstepCpu::for_lockstep(Memory::new(stream::BASE, vec![0; 4096]).unwrap()).unwrap(),
    );
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let mut steps = 0;
    // O2: the same streams on the interpreter and on the JIT forms.
    for (seed, jit) in (0..4u64).flat_map(|seed| [(seed, false), (seed, true)]) {
        let stream = stream::stream(Group::MemoryExact, 0xc2_0000 + seed, 60);
        let executed = lockstep_stream_with(&mut model, &stream, jit)
            .unwrap_or_else(|error| panic!("seed {:#x}, jit {jit}: {error}", 0xc2_0000 + seed));
        steps += executed.steps;
        for (form, count) in executed.forms {
            *forms.entry(form).or_insert(0) += count;
        }
    }
    assert!(forms.len() > 25, "{forms:?}");
    eprintln!("{steps} instructions in lockstep, {} forms", forms.len());
}

/// O1 for the FP group (card C3) inside `just ci::check`: streams of F and
/// D, with `fflags`, `frm`, `fcsr` and `mstatus` compared after every
/// instruction, against the interpreted model.
#[test]
fn fp_streams_agree_with_the_interpreted_sail_model() {
    let mut model = Compared::new(
        LockstepCpu::for_lockstep(Memory::new(stream::BASE, vec![0; 4096]).unwrap()).unwrap(),
    );
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let mut steps = 0;
    // O2: the same streams on the interpreter and on the JIT forms.
    for (seed, jit) in (0..4u64).flat_map(|seed| [(seed, false), (seed, true)]) {
        let stream = stream::stream(Group::Fp, 0xc3_0000 + seed, 120);
        let executed = lockstep_stream_with(&mut model, &stream, jit)
            .unwrap_or_else(|error| panic!("seed {:#x}, jit {jit}: {error}", 0xc3_0000 + seed));
        steps += executed.steps;
        for (form, count) in executed.forms {
            *forms.entry(form).or_insert(0) += count;
        }
    }
    assert!(forms.len() > 40, "{forms:?}");
    eprintln!("{steps} FP instructions in lockstep, {} forms", forms.len());
}
