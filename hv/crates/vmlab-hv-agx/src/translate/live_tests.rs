//! Tests of card #3206: which registers a saved thread takes along. That it
//! then computes what a thread that never stopped computes is the test
//! `a_kernel_that_saves_its_threads_at_every_pass_computes_the_same` of
//! `tests/cs.rs`.

use super::*;
use crate::isa::Hint;

fn reg(half: i64) -> Operand {
    Operand {
        kind: Kind::Reg,
        value: half,
        size: 16,
        count: 1,
        hint: Hint::None,
        cache: false,
        lu: false,
        abs: false,
        neg: false,
        sx: false,
    }
}

fn ins(op: Op, dests: &[i64], srcs: &[i64]) -> Instr {
    Instr {
        op,
        offset: 0,
        bytes: Vec::new(),
        dests: dests.iter().map(|&h| reg(h)).collect(),
        srcs: srcs.iter().map(|&h| reg(h)).collect(),
        imms: Vec::new(),
        mods: Vec::new(),
    }
}

fn set(halves: Halves) -> Vec<u16> {
    (0..256).filter(|&h| halves.has(h)).collect()
}

#[test]
fn a_loop_keeps_what_a_later_pass_or_the_code_after_it_reads() {
    // Half 10 is a value of one pass, 20 a sum of the passes, 30 is read
    // after the loop, and 40 is written after it before it is read.
    let body = [ins(Op::Iadd, &[10], &[12]), ins(Op::Iadd, &[20], &[20, 10])];
    let after = [ins(Op::Iadd, &[40], &[30]), ins(Op::Iadd, &[50], &[40, 20])];
    let end = ins(Op::WhileIcmp, &[], &[14]);
    let pop = ins(Op::PopExec, &[], &[]);
    let nodes = [
        Node::Loop(vec![Node::Run(body.iter().collect()), Node::Flow(&end)]),
        Node::Flow(&pop),
        Node::Run(after.iter().collect()),
    ];
    assert_eq!(set(at_loops(&nodes)[0]), [0, 12, 14, 20, 30]);
}

#[test]
fn a_write_of_some_threads_does_not_end_what_the_others_read() {
    // Half 10 is written inside an `if` and read after it: a thread that
    // skipped the `if` reads what the half held at the top of the pass.
    // Half 11 is written and read inside the `if`.
    let start = ins(Op::IfIcmp, &[], &[14]);
    let pop = ins(Op::PopExec, &[], &[]);
    let inside = [ins(Op::Iadd, &[10, 11], &[12]), ins(Op::Iadd, &[13], &[11])];
    let after = ins(Op::Iadd, &[15], &[10]);
    let nodes = [Node::Loop(vec![
        Node::Flow(&start),
        Node::Run(inside.iter().collect()),
        Node::Flow(&pop),
        Node::Run(vec![&after]),
    ])];
    assert_eq!(set(at_loops(&nodes)[0]), [0, 10, 12, 14]);
}

#[test]
fn the_loops_are_in_the_order_the_translation_meets_them() {
    // The outer loop reads 20 in its next pass, after its inner loop; the
    // inner loop reads 21; the last loop reads 22.
    let (a, b, c) = (
        ins(Op::Iadd, &[30], &[20]),
        ins(Op::Iadd, &[31], &[21]),
        ins(Op::Iadd, &[32], &[22]),
    );
    let first = ins(Op::Iadd, &[21], &[23]);
    let end = ins(Op::WhileIcmp, &[], &[]);
    let pop = ins(Op::PopExec, &[], &[]);
    let nodes = [
        Node::Loop(vec![
            Node::Run(vec![&a, &first]),
            Node::Loop(vec![Node::Run(vec![&b]), Node::Flow(&end)]),
            Node::Flow(&pop),
            Node::Flow(&end),
        ]),
        Node::Flow(&pop),
        Node::Loop(vec![Node::Run(vec![&c])]),
    ];
    let sets: Vec<_> = at_loops(&nodes).into_iter().map(set).collect();
    assert_eq!(sets[0], [0, 20, 22, 23]);
    assert_eq!(sets[1], [0, 20, 21, 22, 23]);
    assert_eq!(sets[2], [0, 22]);
}

#[test]
fn a_sample_reads_past_the_one_element_that_its_operand_names() {
    let kept = set(reads(&ins(Op::Smpf, &[60], &[100])));
    assert_eq!(kept, (100..116).collect::<Vec<u16>>());
}

/// Card #3221: a translation that does not keep to the sets is refused by
/// name, in a release build too.
#[test]
fn an_instruction_that_uses_other_registers_than_its_operands_is_refused() {
    let of = |halves: &[u16]| {
        let mut out = Halves::default();
        halves.iter().for_each(|&h| out.insert(h));
        out
    };
    let add = ins(Op::Iadd, &[10], &[12]);
    assert_eq!(checked(&add, of(&[12]), of(&[10])), Ok(()));
    // An immediate in the place of a register reads less, and a `stop`
    // names no destination.
    assert_eq!(checked(&add, of(&[]), of(&[10, 0])), Ok(()));
    let e = checked(&add, of(&[12, 13]), of(&[10])).unwrap_err();
    assert!(
        e.starts_with("reads a register") && e.contains("G1430"),
        "{e}"
    );
    let e = checked(&add, of(&[12]), of(&[])).unwrap_err();
    assert!(
        e.starts_with("leaves a register") && e.contains("G1430"),
        "{e}"
    );
}
