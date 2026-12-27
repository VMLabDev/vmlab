//! G25 of YC8 (card #2906, GPU YC9, Q5 = O1 of the operator, mark TR):
//! `iterproj` with its `kill` flag (bit 52) in a draw's fragment shader is
//! taken as `iterproj` without it. Seen in the fragment shaders of the
//! window server's draws in the YC8 runs m4 and m5, and counted in the YC9
//! run f1 (2,670 command streams, each with one such draw).
//!
//! The words are our own: the 8-byte `iter r0l_r0h_r1l_r1h, r0l, cf0` of
//! Mesa's `varying_array` program (`vmlab_hv_agx`'s `frag_tests.rs`,
//! opcode bits 0:7 `01100001`), with and without bit 52 (bit 4 of byte
//! 6), and `iter` (opcode `00100001`) with that bit. They are not taken
//! from a program of Apple's (YS2).

use vmlab_hv_agx::isa::Op;
use vmlab_hv_agx::program::{Program, decode_run};
use vmlab_hv_agx::translate::{Bindings, Stage, translate};

use super::draw;

const ITERPROJ: &str = "6180800000000000";
const ITERPROJ_KILL: &str = "6180800000001000";
const ITER: &str = "2180800000000000";
const ITER_KILL: &str = "2180800000001000";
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
fn iterproj_with_kill_in_a_draw_is_iterproj_without_it() {
    let mut killing = program(&format!("{ITERPROJ_KILL}{STOP}"));
    let plain = program(&format!("{ITERPROJ}{STOP}"));
    assert_eq!(killing.main[0].op, Op::Iterproj);
    assert_eq!(killing.main[0].modifier("kill"), Some(1));
    assert_eq!(plain.main[0].modifier("kill"), Some(0));
    // Untaken, the translation refuses it by name.
    let e = translate(&killing, Stage::Fragment, &bindings()).unwrap_err();
    assert!(e.to_string().contains("kill"), "{e}");
    // Taken: one flag cleared, and the instruction reads as the plain one.
    assert_eq!(draw::iterproj_kill_unread(&mut killing), 1);
    let (a, b) = (&killing.main[0], &plain.main[0]);
    assert_eq!(
        (a.op, &a.dests, &a.srcs, &a.imms, &a.mods),
        (b.op, &b.dests, &b.srcs, &b.imms, &b.mods)
    );
    // The translation no longer stops at the flag (it stops later, at the
    // projection these bindings do not give, as the plain one does).
    let e = translate(&killing, Stage::Fragment, &bindings()).unwrap_err();
    assert!(!e.to_string().contains("kill"), "{e}");
    assert_eq!(
        e.to_string(),
        translate(&plain, Stage::Fragment, &bindings())
            .unwrap_err()
            .to_string()
    );
    // A second pass finds nothing left.
    assert_eq!(draw::iterproj_kill_unread(&mut killing), 0);
}

/// G469 (card #3027), mark TR: `iter` with its `kill` flag (bit 52) in a
/// draw's fragment shader is taken as `iter` without it, by a call of its own:
/// that of `iterproj` leaves it.
#[test]
fn iter_with_kill_in_a_draw_is_iter_without_it() {
    let mut killing = program(&format!("{ITER_KILL}{STOP}"));
    let plain = program(&format!("{ITER}{STOP}"));
    assert_eq!(killing.main[0].op, Op::Iter);
    assert_eq!(draw::iterproj_kill_unread(&mut killing), 0);
    assert_eq!(killing.main[0].modifier("kill"), Some(1));
    // Untaken, the translation refuses it by name.
    let e = translate(&killing, Stage::Fragment, &bindings()).unwrap_err();
    assert!(e.to_string().contains("kill"), "{e}");
    assert_eq!(draw::iter_kill_unread(&mut killing), 1);
    let (a, b) = (&killing.main[0], &plain.main[0]);
    assert_eq!(
        (a.op, &a.dests, &a.srcs, &a.imms, &a.mods),
        (b.op, &b.dests, &b.srcs, &b.imms, &b.mods)
    );
    let of = |p: &Program| {
        translate(p, Stage::Fragment, &bindings())
            .map(|t| t.spirv)
            .map_err(|e| e.to_string())
    };
    assert_eq!(of(&killing), of(&plain));
    assert_eq!(draw::iter_kill_unread(&mut killing), 0);
    // `iterproj` is not this call's.
    let mut other = program(&format!("{ITERPROJ_KILL}{STOP}"));
    assert_eq!(draw::iter_kill_unread(&mut other), 0);
}

/// G370 (card #3002, GPU YC26, question 29 = O1 of the operator), mark TR:
/// `dfdx` and `dfdy` with their `kill` flag (bit 46) in a draw's fragment
/// shader are taken without it. The words are `dfdx r0l, u0l.neg` and
/// `dfdy r0l, $r0l, sat` of Mesa's corpus in their 6-byte form (bit 15),
/// with and without that bit.
#[test]
fn a_derivative_with_kill_in_a_draw_is_that_derivative_without_it() {
    for (plain, kill, op) in [
        ("0a8000490000", "0a8000490040", Op::Dfdx),
        ("4a8080600000", "4a8080600040", Op::Dfdy),
    ] {
        let mut killing = program(&format!("{kill}{STOP}"));
        let plain = program(&format!("{plain}{STOP}"));
        assert_eq!(killing.main[0].op, op);
        assert_eq!(killing.main[0].modifier("kill"), Some(1));
        assert_eq!(plain.main[0].modifier("kill"), Some(0));
        // Untaken, the translation refuses it by name.
        let e = translate(&killing, Stage::Fragment, &bindings()).unwrap_err();
        assert!(e.to_string().contains("kill"), "{e}");
        assert_eq!(draw::derivative_kill_unread(&mut killing), 1);
        let (a, b) = (&killing.main[0], &plain.main[0]);
        assert_eq!(
            (a.op, &a.dests, &a.srcs, &a.imms, &a.mods),
            (b.op, &b.dests, &b.srcs, &b.imms, &b.mods)
        );
        let of = |p: &Program| translate(p, Stage::Fragment, &bindings()).map(|t| t.spirv);
        assert_eq!(of(&killing).unwrap(), of(&plain).unwrap());
        assert_eq!(draw::derivative_kill_unread(&mut killing), 0);
    }
}

/// G2397 (card #3580, decided under question 29 = G370), mark TR: `ldimm32`
/// with its `kill` flag (bit 62) in a draw's fragment shader is taken without
/// it. The words are our own: `wait 0` and `ldimm r0, 65535` in its 8-byte
/// form, with and without that bit. As the first instruction the flag is taken
/// in every program (G20).
#[test]
fn ldimm32_with_kill_in_a_draw_is_ldimm32_without_it() {
    let (plain, kill) = ("e281ffff00000000", "e281ffff00000040");
    let mut killing = program(&format!("3800{kill}{STOP}"));
    let plain = program(&format!("3800{plain}{STOP}"));
    assert_eq!(killing.main[1].op, Op::Ldimm32);
    assert_eq!(killing.main[1].modifier("kill"), Some(1));
    let kernel = Bindings {
        local_size: [1; 3],
        ..bindings()
    };
    for (stage, bindings) in [(Stage::Fragment, bindings()), (Stage::Kernel, kernel)] {
        let e = translate(&killing, stage, &bindings).unwrap_err();
        assert!(e.to_string().contains("kill"), "{e}");
    }
    assert_eq!(draw::ldimm32_kill_unread(&mut killing), 1);
    assert_eq!(killing.main[1].mods, plain.main[1].mods);
    let of = |p: &Program| translate(p, Stage::Fragment, &bindings()).map(|t| t.spirv);
    assert_eq!(of(&killing).unwrap(), of(&plain).unwrap());
    assert_eq!(draw::ldimm32_kill_unread(&mut killing), 0);
    let first = program(&format!("{kill}{STOP}"));
    assert_eq!(
        of(&first).unwrap(),
        of(&program(&format!("e281ffff00000000{STOP}"))).unwrap()
    );
}
