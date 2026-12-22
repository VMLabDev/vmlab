//! G28 of YC9 (card #2914, GPU YC10, Q8 = O1 of the operator, mark TR):
//! `iterproj` with its `elide` flag (bit 46) in a draw's fragment shader is
//! taken as `iterproj` without it. Seen in the fragment shaders of the
//! window server's draws in the YC9 run n1 (refused by name 742 times).
//!
//! The words are our own: the 8-byte `iter r0l_r0h_r1l_r1h, r0l, cf0` of
//! Mesa's `varying_array` program (`vmlab_hv_agx`'s `frag_tests.rs`,
//! opcode bits 0:7 `01100001`), with and without bit 46 (bit 6 of byte
//! 5), with bit 46 and bit 52 (G25's `kill`), and `iter` (opcode
//! `00100001`) with and without bit 46 and with bit 52. They are not taken from a program of Apple's
//! (YS2).

use vmlab_hv_agx::isa::Op;
use vmlab_hv_agx::program::{Program, decode_run};
use vmlab_hv_agx::translate::{Bindings, Stage, translate};

use super::draw;

const ITERPROJ: &str = "6180800000000000";
const ITERPROJ_ELIDE: &str = "6180800000400000";
const ITERPROJ_ELIDE_KILL: &str = "6180800000401000";
const ITER: &str = "2180800000000000";
const ITER_KILL: &str = "2180800000001000";
const ITER_ELIDE: &str = "2180800000400000";
const STOP: &str = "8800";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn program(main: &str) -> Program {
    Program {
        preamble: None,
        main: decode_run(&hex(main), "main").unwrap(),
    }
}

fn bindings() -> Bindings {
    Bindings {
        tile: vec![(0, 0)],
        samples: 1,
        ..Bindings::default()
    }
}

#[test]
fn iterproj_with_elide_in_a_draw_is_iterproj_without_it() {
    let mut eliding = program(&format!("{ITERPROJ_ELIDE}{STOP}"));
    let plain = program(&format!("{ITERPROJ}{STOP}"));
    assert_eq!(eliding.main[0].op, Op::Iterproj);
    assert_eq!(eliding.main[0].modifier("elide"), Some(1));
    assert_eq!(eliding.main[0].modifier("kill"), Some(0));
    assert_eq!(plain.main[0].modifier("elide"), Some(0));
    // Untaken, the translation refuses it by name.
    let e = translate(&eliding, Stage::Fragment, &bindings()).unwrap_err();
    assert!(e.to_string().contains("elide"), "{e}");
    // Taken: one flag cleared, and the instruction reads as the plain one.
    assert_eq!(draw::elide_unread(&mut eliding), 1);
    let (a, b) = (&eliding.main[0], &plain.main[0]);
    assert_eq!(
        (a.op, &a.dests, &a.srcs, &a.imms, &a.mods),
        (b.op, &b.dests, &b.srcs, &b.imms, &b.mods)
    );
    // The translation no longer stops at the flag, and stops where the
    // plain one does.
    let e = translate(&eliding, Stage::Fragment, &bindings()).unwrap_err();
    assert!(!e.to_string().contains("elide"), "{e}");
    assert_eq!(
        e.to_string(),
        translate(&plain, Stage::Fragment, &bindings())
            .unwrap_err()
            .to_string()
    );
    // A second pass finds nothing left.
    assert_eq!(draw::elide_unread(&mut eliding), 0);
}

#[test]
fn iterproj_with_elide_and_kill_takes_both_flags() {
    // G25 hid G28 in the YC9 runs: the translation checks `kill` first.
    let mut both = program(&format!("{ITERPROJ_ELIDE_KILL}{STOP}"));
    let plain = program(&format!("{ITERPROJ}{STOP}"));
    assert_eq!(draw::iterproj_kill_unread(&mut both), 1);
    assert_eq!(both.main[0].modifier("elide"), Some(1));
    assert_eq!(draw::elide_unread(&mut both), 1);
    assert_eq!(both.main[0].mods, plain.main[0].mods);
}

/// G80 (card #2943, GPU YC18, question 20 = option 1 of the operator, mark
/// TR): seen in the window server's draws in the run c2943p3.
#[test]
fn iter_with_elide_in_a_draw_is_iter_without_it() {
    let mut eliding = program(&format!("{ITER_ELIDE}{STOP}"));
    let plain = program(&format!("{ITER}{STOP}"));
    assert_eq!(eliding.main[0].op, Op::Iter);
    let e = translate(&eliding, Stage::Fragment, &bindings()).unwrap_err();
    assert!(e.to_string().contains("elide"), "{e}");
    assert_eq!(draw::elide_unread(&mut eliding), 1);
    let (a, b) = (&eliding.main[0], &plain.main[0]);
    assert_eq!(
        (a.op, &a.dests, &a.srcs, &a.imms, &a.mods),
        (b.op, &b.dests, &b.srcs, &b.imms, &b.mods)
    );
    // `iter` with `kill` is no part of the answer.
    let mut kill = program(&format!("{ITER_KILL}{STOP}"));
    assert_eq!(draw::iterproj_kill_unread(&mut kill), 0);
    let e = translate(&kill, Stage::Fragment, &bindings()).unwrap_err();
    assert!(e.to_string().contains("kill"), "{e}");
}
