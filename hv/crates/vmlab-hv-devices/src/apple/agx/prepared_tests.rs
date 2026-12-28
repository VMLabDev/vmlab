//! The answers kept with a program are those of the translator, for each of
//! Mesa's programs that the tests have, and a program is taken by a draw
//! without its flags once.

use std::sync::Arc;

use vmlab_hv_agx::isa::{Kind, Op};
use vmlab_hv_agx::program::{Program, from_parts};
use vmlab_hv_agx::translate;

use super::compute::image_slots;
use super::image_atomic_tests::{corpus, program_of};
use super::prepared::{Prepared, Taker};

/// Each answer is that of the function it stands for, the first time and the
/// second.
#[test]
fn a_prepared_program_answers_as_the_translator_does() {
    let mut programs = 0;
    let mut answers = [0; 4];
    for file in [
        "cs.jsonl",
        "img.jsonl",
        "imga.jsonl",
        "imgms.jsonl",
        "sample.jsonl",
        "vk_spill.jsonl",
        "vk_spill_blend.jsonl",
        "vk_spill_ms.jsonl",
    ] {
        for line in corpus(file) {
            let program = program_of(&line);
            let kept = Prepared::from(program.clone());
            let name = &line["name"];
            for turn in 0..2 {
                let what = format!("{file} {name}, turn {turn}");
                let (a, b) = (kept.descriptors(), translate::descriptors(&program));
                assert_eq!(a, b.as_deref(), "{what}");
                let (a, b) = (kept.heap_images(), translate::heap_images(&program));
                assert_eq!(a, b.as_deref(), "{what}");
                let b = translate::memory_image_loads(&program);
                assert_eq!(kept.memory_image_loads(), b.as_deref(), "{what}");
                let b = translate::computed_samples(&program);
                assert_eq!(kept.computed_samples(), b.as_ref().copied(), "{what}");
                let b = translate::dependent_keys(&program);
                assert_eq!(kept.dependent_keys(), b.as_ref().copied(), "{what}");
                let b = image_slots(&program);
                assert_eq!(kept.image_slots(), b.as_ref(), "{what}");
                for (kind, slots) in [
                    (Kind::Ts, kept.texture_slots()),
                    (Kind::Ss, kept.sampler_slots()),
                ] {
                    let code = program.preamble.iter().flatten().chain(&program.main);
                    let named = code.flat_map(|i| &i.srcs).filter(|o| o.kind == kind);
                    let named: std::collections::BTreeSet<u32> =
                        named.map(|o| o.value as u32).collect();
                    assert!(slots.iter().eq(&named), "{what}: {slots:?}, {named:?}");
                }
            }
            programs += 1;
            answers[0] += kept.descriptors().map_or(0, <[_]>::len);
            answers[1] += kept.heap_images().map_or(0, <[_]>::len);
            answers[2] += kept.image_slots().map_or(0, |(w, l)| w.len() + l.len());
            answers[3] += kept.texture_slots().len();
        }
    }
    assert!(programs > 130, "{programs}");
    assert!(answers.iter().all(|n| *n > 0), "{answers:?}");
}

/// `iterproj` with its `kill` flag of `draw_kill_tests`: the draw takes it
/// without the flag, a program of its own that is made once; the background
/// program takes it as it is, and so does the draw a program with no flag.
#[test]
fn a_program_is_taken_without_its_flags_once() {
    let program = |hex: &str| -> Program {
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        from_parts(&bytes, None).unwrap()
    };
    let kills = |p: &Program| {
        let of = |i: &&vmlab_hv_agx::isa::Instr| i.op == Op::Dfdx && i.modifier("kill") == Some(1);
        p.main.iter().filter(of).count()
    };
    // `dfdx r0l, u0l.neg` with and without bit 46, and `stop`.
    let killing = Arc::new(Prepared::from(program("0a80004900408800")));
    assert_eq!(kills(&killing), 1);
    let draw = killing.taken_by(Taker::Draw);
    assert_eq!((kills(&draw), kills(&killing)), (0, 1));
    assert_eq!(draw.main.len(), killing.main.len());
    assert!(Arc::ptr_eq(&draw, &killing.taken_by(Taker::Draw)));
    assert!(Arc::ptr_eq(&killing, &killing.taken_by(Taker::Background)));
    let plain = Arc::new(Prepared::from(program("0a80004900008800")));
    assert!(Arc::ptr_eq(&plain, &plain.taken_by(Taker::Draw)));
}

/// The log takes a program one time (G2677): the recorder of vmlab-hv takes
/// every record, so each draw with the program would print it again.
#[test]
fn the_log_takes_a_program_once() {
    let line = &corpus("cs.jsonl")[0];
    let program = program_of(line);
    let count = program.preamble.as_ref().map_or(0, Vec::len) + program.main.len();
    let kept = Arc::new(Prepared::from(program));
    assert_eq!(super::draw::lines_once(&kept).map(|l| l.len()), Some(count));
    assert_eq!(super::draw::lines_once(&kept), None);
    let taken = kept.taken_by(Taker::Draw);
    assert_eq!(super::draw::lines_once(&taken), None, "the same program");
}
