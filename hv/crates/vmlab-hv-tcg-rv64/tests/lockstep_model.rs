//! O1 inside `just ci::check`: streams of the integer group in lockstep
//! against the Sail model as the 3a interpreter runs it (the same pinned
//! model as the C oracle of `just tcg-rv64-lockstep`, interpreted from its
//! IR). The large runs against the Sail C model are the recipe; this test
//! keeps every form of the group under the merge bar.
use std::collections::BTreeMap;
use vmlab_hv_lockstep::Memory;
use vmlab_hv_tcg::lockstep::LockstepCpu;
use vmlab_hv_tcg_rv64::oracle::stream::{self, Group};
use vmlab_hv_tcg_rv64::oracle::{Compared, lockstep_stream};

#[test]
fn integer_streams_agree_with_the_interpreted_sail_model() {
    let mut model = Compared::new(
        LockstepCpu::for_lockstep(Memory::new(stream::BASE, vec![0; 4096]).unwrap()).unwrap(),
    );
    let mut forms: BTreeMap<String, u64> = BTreeMap::new();
    let mut steps = 0;
    for seed in 0..12u64 {
        let stream = stream::stream(Group::Integer, 0xc1_0000 + seed, 160);
        let executed = lockstep_stream(&mut model, &stream)
            .unwrap_or_else(|error| panic!("seed {:#x}: {error}", 0xc1_0000 + seed));
        steps += executed.steps;
        for (form, count) in executed.forms {
            *forms.entry(form).or_insert(0) += count;
        }
    }
    // Every 32-bit mnemonic of the group ran at least once.
    for m in stream::mnemonics(Group::Integer) {
        let name = format!("{m:?}").to_lowercase();
        assert!(forms.contains_key(&name), "{name} never ran; ran {forms:?}");
    }
    eprintln!("{steps} instructions in lockstep, {} forms", forms.len());
}
