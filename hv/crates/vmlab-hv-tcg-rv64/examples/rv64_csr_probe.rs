//! The probes of the CSR table of card C4 against the Sail C model (`just
//! tcg-rv64-csr-probe`): each probe of `privileged::PROBES` in lockstep with
//! the model, every CSR of `PRIVILEGED_CSRS` compared after each step, and
//! the end state of each written to the file that `tests/csrs.rs` replays.
//!
//! Environment: VMLAB_SAIL_ORACLE (the adapter library) and
//! VMLAB_SAIL_CONFIG (`oracle/rv64-3b.json`).
use std::time::Instant;
use vmlab_hv_lockstep::sail::Sail;
use vmlab_hv_lockstep::{Memory, StepCpu};
use vmlab_hv_tcg_rv64::oracle::corpus::{ProbeCase, render_probes};
use vmlab_hv_tcg_rv64::oracle::privileged::{PROBES, probe};
use vmlab_hv_tcg_rv64::oracle::stream::Stream;
use vmlab_hv_tcg_rv64::oracle::{Compared, Rv64, executed};

fn main() {
    let out = std::env::args().nth(1).expect("the output file");
    let library = std::env::var_os("VMLAB_SAIL_ORACLE").expect("VMLAB_SAIL_ORACLE");
    let config = std::env::var_os("VMLAB_SAIL_CONFIG").expect("VMLAB_SAIL_CONFIG");
    let memory = Memory::new(0x8000_0000, vec![0; 4096]).unwrap();
    let mut oracle = Compared::new(
        Sail::open(library.as_ref(), config.as_ref(), memory).expect("open the Sail oracle"),
    );
    let started = Instant::now();
    let mut cases = Vec::new();
    for p in PROBES {
        let (memory, initial, end) = probe(*p);
        let stream = Stream {
            memory: memory.clone(),
            initial: initial.clone(),
            end,
            forms: Default::default(),
        };
        let steps = executed(&stream, 1 << 22)
            .unwrap_or_else(|error| panic!("{p:?}: {error}"))
            .steps;
        let mut core = Rv64::new(memory.clone());
        if let Err(error) = vmlab_hv_lockstep::run(&mut core, &mut oracle, &initial, &memory, steps)
        {
            eprintln!("{p:?}: {error}");
            std::process::exit(1);
        }
        let end = oracle.state().unwrap();
        println!(
            "{p:?}: {steps} steps in lockstep, no difference; {} traps",
            end.gpr[6]
        );
        cases.push(ProbeCase {
            probe: *p,
            steps,
            end,
        });
    }
    let header = "# The probes of the CSR table (card C4), made by `just tcg-rv64-csr-probe`\n# against the Sail C model with rv64-3b.json: the end state of each.\n";
    std::fs::write(&out, header.to_string() + &render_probes(&cases)).expect("write the probes");
    println!(
        "wrote {} probes to {out}, {:.1} s",
        cases.len(),
        started.elapsed().as_secs_f64()
    );
}
