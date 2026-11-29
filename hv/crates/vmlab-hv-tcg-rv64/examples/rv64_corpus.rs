//! O1 of cards C1 to C4 on the test suites (`just tcg-rv64-corpus`): each
//! ELF of `scripts/corpus.py` in lockstep against the Sail C model from its
//! entry until it writes `tohost`, which must be 1. Every run starts with
//! FS Initial and `fcsr` zero, which the environment of C1 does not set,
//! and compares every CSR of `PRIVILEGED_CSRS` after each instruction
//! (card C4: rv64mi and rv64si run under the `p` environment of
//! riscv-tests, which sets them itself).
//!
//! Environment: VMLAB_SAIL_ORACLE and VMLAB_SAIL_CONFIG, as for
//! `rv64_lockstep`.
use vmlab_hv_lockstep::corpus::TestImage;
use vmlab_hv_lockstep::sail::Sail;
use vmlab_hv_lockstep::{Memory, State};
use vmlab_hv_tcg_rv64::oracle::{Compared, PRIVILEGED_CSRS, Rv64};
use vmlab_hv_tcg_rv64::state::{MSTATUS, MSTATUS_RESET};

fn main() {
    let library = std::env::var_os("VMLAB_SAIL_ORACLE").expect("VMLAB_SAIL_ORACLE");
    let config = std::env::var_os("VMLAB_SAIL_CONFIG").expect("VMLAB_SAIL_CONFIG");
    let ram = 2 * 1024 * 1024;
    let mut oracle = Compared::new(
        Sail::open(
            library.as_ref(),
            config.as_ref(),
            Memory::new(0x8000_0000, vec![0; ram]).unwrap(),
        )
        .expect("open the Sail oracle"),
    );
    let mut core = Rv64::new(Memory::new(0x8000_0000, vec![0; 16]).unwrap());
    let mut initial = State::default();
    for csr in PRIVILEGED_CSRS {
        initial.csrs.insert(*csr, 0);
    }
    initial.csrs.insert(MSTATUS, MSTATUS_RESET | 1 << 13);
    let initial = vmlab_hv_tcg_rv64::oracle::legalized(&initial);
    let (mut passed, mut failed, mut total) = (0, 0, 0u64);
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let image = match TestImage::elf(
            &std::fs::read(&path).expect("read the ELF"),
            0x8000_0000,
            ram,
        ) {
            Ok(image) => image,
            Err(error) => {
                println!("{name}: not loaded: {error}");
                failed += 1;
                continue;
            }
        };
        match image.run(&mut core, &mut oracle, &initial, 5_000_000) {
            Ok(steps) => {
                println!("{name}: pass, {steps} instructions in lockstep");
                passed += 1;
                total += steps;
            }
            Err(error) => {
                println!("{name}: FAIL: {error}");
                failed += 1;
            }
        }
    }
    println!("{passed} passed, {failed} failed, {total} instructions in lockstep");
    if failed > 0 {
        std::process::exit(1);
    }
}
