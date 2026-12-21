//! G24 of YC6 (card #2903, GPU YC8, Q4 = O1 of the operator, mark TR):
//! `smpf` with its `kill` flag (bit 69) in a background program is taken
//! as `smpf` without it, and refused in any other program. Seen in the
//! background program of the window server's second launch in the YC6 run
//! a2, and again in the YC7 run m5 (4,105 refusals in its boot b1).
//!
//! The words are our own, written from the table of `vmlab_hv_agx::isa`:
//! the 12-byte `smpf r0, ts0, ss0, ^r0l, 0, 2d, x, auto_lod` (opcode bits
//! 0:5 and 7 `0110001`, bit 6 clear for `smpf`, bits 45:46 set, the length
//! bit 15 set), with and without bit 69 (bit 5 of byte 8). They are not
//! taken from a program of Apple's (YS2).

use vmlab_hv_agx::isa::Op;
use vmlab_hv_agx::program::{Program, decode_run};
use vmlab_hv_agx::translate::{Bindings, Class, Stage, translate};

use super::background;

const SMPF: &str = "3181400000e2010000000000";
const SMPF_KILL: &str = "3181400000e2010020000000";
const SMPI_KILL: &str = "7181400000e2010020000000";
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
        textures: vec![(0, Class::Float)],
        samples: 1,
        ..Bindings::default()
    }
}

#[test]
fn smpf_with_kill_in_a_background_program_is_smpf_without_it() {
    let mut killing = program(&format!("{SMPF_KILL}{STOP}"));
    let plain = program(&format!("{SMPF}{STOP}"));
    assert_eq!(killing.main[0].op, Op::Smpf);
    assert_eq!(killing.main[0].modifier("kill"), Some(1));
    assert_eq!(plain.main[0].modifier("kill"), Some(0));
    // Untaken, the translation refuses it by name, as in a draw's fragment
    // shader, where it stays refused.
    let e = translate(&killing, Stage::Fragment, &bindings()).unwrap_err();
    assert!(e.to_string().contains("kill"), "{e}");
    // Taken: one flag cleared, and the instruction reads as the plain one.
    assert_eq!(background::smpf_kill_unread(&mut killing), 1);
    let (a, b) = (&killing.main[0], &plain.main[0]);
    assert_eq!(
        (a.op, &a.dests, &a.srcs, &a.imms, &a.mods),
        (b.op, &b.dests, &b.srcs, &b.imms, &b.mods)
    );
    translate(&killing, Stage::Fragment, &bindings()).expect("smpf without kill");
    // A second pass finds nothing left.
    assert_eq!(background::smpf_kill_unread(&mut killing), 0);
}

#[test]
fn smpi_with_kill_is_not_taken() {
    let mut p = program(&format!("{SMPI_KILL}{STOP}"));
    assert_eq!(p.main[0].op, Op::Smpi);
    assert_eq!(background::smpf_kill_unread(&mut p), 0);
    assert_eq!(p.main[0].modifier("kill"), Some(1));
}
