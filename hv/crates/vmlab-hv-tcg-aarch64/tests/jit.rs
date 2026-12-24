//! K2 and K3 of 3e DESIGN.md in the merge bar: the block differential of
//! the JIT on a bounded number of rounds with a fixed seed, the same
//! streams with K3 checking every compiled block, and a defect seeded into
//! the emitter that each of the two must catch (J2). `just
//! tcg-a64-jit-diff` runs K2 longer.

use vmlab_hv_tcg_aarch64::exec::JitDefect;
use vmlab_hv_tcg_aarch64::oracle::jitdiff::{self, Options};

const SEED: u64 = 0x3e_0001;

#[test]
fn compiled_blocks_leave_what_the_interpreter_leaves() {
    match jitdiff::run(SEED, 3_000) {
        Ok(report) => {
            eprintln!("K2: seed {SEED:#x}: {report:?}");
            assert!(report.compiled_blocks > report.refused_blocks);
            // The inlined loads and stores hit the fast TLB, and miss it.
            assert!(report.tlb_accesses > report.tlb_misses && report.tlb_misses > 0);
        }
        Err(difference) => panic!("{difference}"),
    }
}

/// K2 with the operands at the edges (card J5): the flags that compiled
/// code keeps in host flags, or reads from the lazy record inline, are the
/// flags of the interpreter.
#[test]
fn compiled_flags_on_edge_operands_are_the_interpreters() {
    let seed = 0x3e_0005;
    match jitdiff::run_flags(seed, 3_000) {
        Ok(report) => {
            eprintln!("K2 flags: seed {seed:#x}: {report:?}");
            assert!(report.compiled_blocks > report.refused_blocks);
            assert!(report.fused > 0 && report.lazy > 0, "{report:?}");
        }
        Err(difference) => panic!("{difference}"),
    }
}

/// K2 for the sets of card Y3 of phase-aarch64-v8x on `vmlab-v8.5`: the
/// ordered loads and stores of LOR, LRCPC and LRCPC2, the flag
/// manipulation and `SB`, plain and with K3.
#[test]
fn compiled_blocks_of_the_y3_sets_leave_what_the_interpreter_leaves() {
    let seed = 0x3e_0a53;
    for check in [false, true] {
        let options = Options {
            check,
            ..Options::default()
        };
        match jitdiff::run_v8x(seed, if check { 1_000 } else { 3_000 }, options) {
            Ok(report) => {
                eprintln!("K2 v8x (K3 {check}): seed {seed:#x}: {report:?}");
                assert!(report.compiled_blocks > report.refused_blocks);
                assert!(!check || report.checked_blocks > 0);
            }
            Err(difference) => panic!("{difference}"),
        }
    }
}

#[test]
fn the_replay_check_finds_no_difference_on_the_streams() {
    let options = Options {
        check: true,
        ..Options::default()
    };
    match jitdiff::run_with(SEED, 1_000, options) {
        Ok(report) => {
            eprintln!("K3: seed {SEED:#x}: {report:?}");
            assert!(report.checked_blocks > 0);
        }
        Err(difference) => panic!("{difference}"),
    }
}

#[test]
fn the_differential_catches_a_seeded_defect() {
    let options = Options {
        defect: JitDefect::AddSubtracts,
        ..Options::default()
    };
    let difference =
        jitdiff::run_with(SEED, 1_000, options).expect_err("K2 does not see an ADD that subtracts");
    eprintln!("K2 with the defect: {difference}");
}

#[test]
fn the_replay_check_catches_a_seeded_defect() {
    let options = Options {
        check: true,
        defect: JitDefect::AddSubtracts,
        ..Options::default()
    };
    let difference =
        jitdiff::run_with(SEED, 1_000, options).expect_err("K3 does not see an ADD that subtracts");
    // The compiled side stopped with the report of K3; what it kept is what
    // the interpreter did.
    assert!(
        difference.what.contains("K3: the compiled block"),
        "{difference}"
    );
    eprintln!("K3 with the defect: {difference}");
}

/// K2 with blocks that join (card J14): direct branches inside each image,
/// so that the compiled side makes superblocks and leaves through their
/// side exits, against the interpreter, which makes none.
#[test]
fn superblocks_leave_what_the_interpreter_leaves() {
    let seed = 0x3e_0014;
    match jitdiff::run_joins(seed, 3_000, Options::default()) {
        Ok(report) => {
            eprintln!("K2 joins: seed {seed:#x}: {report:?}");
            assert!(report.compiled_blocks > report.refused_blocks);
            assert!(
                report.joins > 1_000 && report.side_exits > 500,
                "{report:?}"
            );
        }
        Err(difference) => panic!("{difference}"),
    }
}

/// Rule L1 of card #3124: a link is one store that a CPU which runs the jump
/// sees whole. The plain rounds of K2 have the jumps at the end of a block,
/// and those with joins the side exits too, which are in the cold section.
/// Without the alignment some of the same jumps cross, so the count sees them.
#[test]
fn every_jump_that_links_is_inside_eight_aligned_bytes() {
    for (seed, joins) in [(SEED, false), (0x3e_0014, true)] {
        for unaligned in [false, true] {
            let options = Options {
                unaligned,
                ..Options::default()
            };
            let report = if joins {
                jitdiff::run_joins(seed, 1_000, options)
            } else {
                jitdiff::run_with(seed, 1_000, options)
            };
            let report = report.unwrap_or_else(|difference| panic!("{difference}"));
            eprintln!("K2 links: seed {seed:#x}, unaligned {unaligned}: {report:?}");
            assert!(report.linkable > 500, "{report:?}");
            assert!(!joins || report.side_exits > 100, "{report:?}");
            assert_eq!(report.crossing > 0, unaligned, "{report:?}");
        }
    }
}

/// K3 on the same rounds: the replay check of every superblock.
#[test]
fn the_replay_check_finds_no_difference_on_superblocks() {
    let seed = 0x3e_0014;
    let options = Options {
        check: true,
        ..Options::default()
    };
    match jitdiff::run_joins(seed, 1_000, options) {
        Ok(report) => {
            eprintln!("K3 joins: seed {seed:#x}: {report:?}");
            assert!(
                report.checked_blocks > 0 && report.side_exits > 0,
                "{report:?}"
            );
        }
        Err(difference) => panic!("{difference}"),
    }
}

/// K2 on the model `vmlab-v8.5` (card Y8 of phase-aarch64-v8x): the FP,
/// AdvSIMD and crypto classes with half precision, RDM, DotProd, FHM, FCMA,
/// FRINTTS, JSCVT, SHA3 and SHA512 run compiled as they run interpreted.
#[test]
fn compiled_v8x_sets_leave_what_the_interpreter_leaves() {
    let seed = 0x3e_0008;
    match jitdiff::run_v8x(seed, 3_000, Options::default()) {
        Ok(report) => {
            eprintln!("K2 v8x: seed {seed:#x}: {report:?}");
            assert!(report.compiled_blocks > report.refused_blocks);
        }
        Err(difference) => panic!("{difference}"),
    }
}

/// K2 at EL2 and at EL0 under TGE on `vmlab-v8.5-el2` (card Z4 of phase
/// asahi): the context and the regime of EL2&0 in the keys of the caches.
#[test]
fn compiled_blocks_at_el2_leave_what_the_interpreter_leaves() {
    let seed = 0x5a_0004;
    match jitdiff::run_el2(seed, 3_000, Options::default()) {
        Ok(report) => {
            eprintln!("K2 el2: seed {seed:#x}: {report:?}");
            assert!(report.compiled_blocks > report.refused_blocks);
        }
        Err(difference) => panic!("{difference}"),
    }
}
