//! Tests of card #3687: which code is a selection with two arms. That the
//! pixels stay the same is the test
//! `a_branch_that_is_jumped_over_leaves_the_pixels_as_they_are` of
//! `calls_tests.rs`, with random programs.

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
        sat: false,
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

fn flow(op: Op, nest: u64) -> Instr {
    Instr {
        imms: vec![("nest", nest)],
        ..ins(op, &[], &[8])
    }
}

/// The program `code` as text: `(..)` is an [`Active`], `?` an `if`, `:` its
/// `else`, `.` an instruction, and `|` control flow of the flat form.
/// Memory stays the same.
fn parts(code: &[Instr]) -> String {
    parts_in(code, true)
}

fn parts_in(code: &[Instr], steady: bool) -> String {
    fn acts(code: &[Act], text: &mut String) {
        for act in code {
            match act {
                Act::Run(run) => text.push_str(&".".repeat(run.len())),
                Act::If { then, other, .. } => {
                    text.push_str("?[");
                    acts(then, text);
                    if let Some((_, code)) = other {
                        text.push(':');
                        acts(code, text);
                    }
                    text.push(']');
                }
            }
        }
    }
    fn list(nodes: &[Node], text: &mut String) {
        for node in nodes {
            match node {
                Node::Run(run) => text.push_str(&".".repeat(run.len())),
                Node::Flow(_) => text.push('|'),
                Node::Active(code) => {
                    text.push('(');
                    acts(&code.acts, text);
                    text.push(')');
                }
                Node::Loop(body) => {
                    text.push('{');
                    list(body, text);
                    text.push('}');
                }
                Node::Shared(_) | Node::Skip { .. } => unreachable!(),
            }
        }
    }
    let mut nodes = Vec::new();
    let mut top = 0;
    for (n, i) in code.iter().enumerate() {
        // `jmp_any` is the end of a loop of everything ahead of it.
        if i.op == Op::JmpAny {
            top = n + 1;
            nodes = vec![Node::Loop(std::mem::take(&mut nodes))];
        } else if is_flow(i.op) {
            nodes.push(Node::Flow(i));
        } else {
            match nodes.last_mut() {
                Some(Node::Run(run)) if n > top => run.push(i),
                _ => nodes.push(Node::Run(vec![i])),
            }
        }
    }
    let arms = Arms {
        quad: &|i| i.op == Op::Dfdx,
        flat: &|i| i.op == Op::Atomic,
        steady,
        uniform: !code.iter().any(sets_uniform),
    };
    let mut text = String::new();
    list(&arms.part(nodes), &mut text);
    text
}

const IF: Op = Op::IfIcmp;
const ELSE: Op = Op::ElseIcmp;
const POP: Op = Op::PopExec;

fn sum() -> Instr {
    ins(Op::Iadd, &[20], &[21, 22])
}

#[test]
fn whole_ifs_and_the_code_about_them_are_one_selection() {
    let code = [
        sum(),
        flow(IF, 1),
        sum(),
        flow(IF, 2),
        sum(),
        flow(ELSE, 2),
        sum(),
        sum(),
        flow(POP, 2),
        flow(ELSE, 1),
        flow(POP, 1),
        sum(),
    ];
    assert_eq!(parts(&code), "(.?[.?[.:..]:].)");
    // A run alone stays the run that it was.
    assert_eq!(parts(&code[..1]), ".");
    // One `pop_exec` ends two.
    let two = [flow(IF, 1), flow(IF, 2), sum(), flow(POP, 3), sum()];
    assert_eq!(parts(&two), "(?[?[.]].)");
}

#[test]
fn an_if_of_another_form_stays_flat() {
    let second_else = [
        flow(IF, 1),
        flow(ELSE, 1),
        flow(ELSE, 1),
        sum(),
        flow(POP, 1),
    ];
    assert_eq!(parts(&second_else), "|||.|");
    let other_nest = [flow(IF, 2), sum(), flow(ELSE, 1), sum(), flow(POP, 2)];
    assert_eq!(parts(&other_nest), "|.|.|");
    let half_a_pop = [flow(IF, 2), sum(), flow(POP, 1), sum(), flow(POP, 1)];
    assert_eq!(parts(&half_a_pop), "|.|.|");
    assert_eq!(parts(&[flow(IF, 0), sum(), flow(POP, 0)]), "|.|");
    assert_eq!(parts(&[flow(POP, 1), sum()]), "|.");
    assert_eq!(parts(&[flow(IF, 1), sum()]), "|.");
    // The inner `if` is whole also where the outer is not.
    let inner = [
        flow(IF, 1),
        flow(IF, 1),
        sum(),
        flow(POP, 1),
        ins(Op::Stop, &[], &[]),
        flow(POP, 1),
    ];
    assert_eq!(parts(&inner), "|(?[.]).|");
}

#[test]
fn what_ends_a_thread_or_writes_the_count_stays_flat() {
    for op in [Op::Stop, Op::Trap, Op::Barrier, Op::Atomic] {
        let code = [flow(IF, 1), ins(op, &[], &[]), flow(POP, 1)];
        assert_eq!(parts(&code), "|.|", "{op:?}");
    }
    let count = [flow(IF, 1), ins(Op::Iadd, &[0], &[4]), flow(POP, 1)];
    assert_eq!(parts(&count), "|.|");
}

#[test]
fn a_loop_has_its_own_code() {
    let code = [
        flow(IF, 1),
        sum(),
        flow(POP, 1),
        flow(Op::WhileIcmp, 1),
        flow(Op::JmpAny, 0),
        flow(POP, 1),
        flow(IF, 1),
        sum(),
        flow(POP, 1),
    ];
    assert_eq!(parts(&code), "{(?[.])|}|(?[.])");
}

#[test]
fn a_derivative_is_taken_ahead_only_of_registers_that_nothing_wrote() {
    let slope = |from| ins(Op::Dfdx, &[30], &[from]);
    // Behind the sum of this `if` not all of the quad may be active.
    let code = |from| {
        let first = [flow(IF, 1), ins(Op::Stop, &[], &[]), flow(POP, 1)];
        let rest = [flow(IF, 1), sum(), flow(POP, 1), slope(from), sum()];
        [first.to_vec(), rest.to_vec()].concat()
    };
    assert_eq!(parts(&code(40)), "|.|(?[.]..)");
    // The `if` writes half 20: the derivative begins the next code.
    assert_eq!(parts(&code(20)), "|.|(?[.])(..)");
    // In an `if` its threads differ.
    assert_eq!(parts(&[flow(IF, 1), slope(40), flow(POP, 1)]), "|.|");
}

#[test]
fn no_more_ifs_inside_one_another_than_the_limit() {
    let nested = |n: usize| {
        let mut code: Vec<Instr> = (0..n).map(|_| flow(IF, 1)).collect();
        code.push(sum());
        code.extend((0..n).map(|_| flow(POP, 1)));
        parts(&code)
    };
    assert!(nested(MAX_ARMS).starts_with('('));
    assert!(nested(MAX_ARMS + 1).starts_with("|("));
}

#[test]
fn a_derivative_is_in_an_if_that_the_whole_quad_takes() {
    let slope = || ins(Op::Dfdx, &[30], &[20]);
    let set = |half| ins(Op::Ldimm16, &[half], &[]);
    let vary = |half| ins(Op::Iter, &[half], &[]);
    let taken = |ahead: &[Instr], steady| {
        let code = [flow(IF, 1), sum(), slope(), flow(POP, 1)];
        parts_in(&[ahead, &code].concat(), steady)
    };
    // Half 8 is what the `if` tests. Nothing is known of it at the start.
    assert_eq!(taken(&[], true), "|..|");
    assert_eq!(taken(&[set(8)], true), "(.?[..])");
    assert_eq!(taken(&[vary(8)], true), ".|..|");
    let copy = ins(Op::Iadd, &[8], &[9, 10]);
    assert_eq!(taken(&[set(9), set(10), copy.clone()], true), "(...?[..])");
    assert_eq!(taken(&[set(9), vary(10), copy], true), "...|..|");
    // A load gives the same where nothing changes the memory.
    let load = ins(Op::Load, &[8], &[9]);
    assert_eq!(taken(&[set(9), load.clone()], true), "(..?[..])");
    assert_eq!(taken(&[set(9), load], false), "..|..|");
    // An `if` that some of the quad take leaves a value of theirs.
    let other = |then: Instr| {
        let on = Instr {
            srcs: vec![reg(40)],
            ..flow(IF, 1)
        };
        [set(8), on, then, flow(POP, 1)]
    };
    assert_eq!(taken(&other(set(8)), true), "(.?[.])|..|");
    assert_eq!(taken(&other(set(9)), true), "(.?[.]?[..])");
    // One that all or none take does not.
    let all = [set(8), set(11), flow(IF, 1), set(11), flow(POP, 1)];
    assert_eq!(taken(&all, true), "(..?[.]?[..])");
    // Each `if` around it counts.
    let inner = |on: i64| {
        let on = Instr {
            srcs: vec![reg(on)],
            ..flow(IF, 1)
        };
        let [first, last] = [flow(IF, 1), flow(POP, 2)];
        parts(&[set(8), set(9), first, on, slope(), last])
    };
    assert_eq!(inner(9), "(..?[?[.]])");
    assert_eq!(inner(40), "..||.|");
    // The outer one stays flat, and all or none are in the whole `if` there.
    let on = |half| Instr {
        srcs: vec![reg(half)],
        ..flow(IF, 1)
    };
    let pop = || flow(POP, 1);
    let code = |outer| {
        let some = [on(40), slope(), pop()];
        let all = [on(9), slope(), pop(), pop()];
        parts(&[&[set(8), set(9), on(outer)][..], &some, &all].concat())
    };
    assert_eq!(code(8), "..||.|(?[.])|");
    assert_eq!(code(41), "..||.||.||");
    // A uniform is one value, but where the part writes one of them.
    let mut from = ins(Op::Mov, &[8], &[9]);
    from.srcs[0].kind = Kind::Uniform;
    assert_eq!(taken(std::slice::from_ref(&from), true), "(.?[..])");
    let store = ins(Op::UniformStore, &[], &[9]);
    let text = taken(&[store, from], true);
    assert!(text.ends_with("|..|"), "{text}");
    // A program sets the count to 0 at its start, where it is 0.
    let count = |imm| Instr {
        imms: vec![("imm", imm)],
        ..set(0)
    };
    assert_eq!(taken(&[count(0), set(8)], true), ".(.?[..])");
    assert_eq!(taken(&[count(1), set(8)], true), "..|..|");
    // A thread that ended is not there.
    let some = Instr {
        srcs: vec![reg(40)],
        ..flow(IF, 1)
    };
    let ends = [some, ins(Op::Stop, &[], &[]), flow(POP, 1), set(8)];
    assert_eq!(taken(&ends, true), "|.|.|..|");
}

#[test]
fn a_derivative_is_in_an_else_only_where_both_conditions_are_of_the_quad() {
    let slope = || ins(Op::Dfdx, &[30], &[20]);
    let set = |half| ins(Op::Ldimm16, &[half], &[]);
    let code = |on: i64| {
        let other = Instr {
            srcs: vec![reg(on)],
            ..flow(ELSE, 1)
        };
        parts(&[
            set(8),
            set(9),
            flow(IF, 1),
            sum(),
            other,
            slope(),
            flow(POP, 1),
        ])
    };
    assert_eq!(code(9), "(..?[.:.])");
    assert_eq!(code(40), "..|.|.|");
}

/// The quad behind `more` in a flat `if` on half `on`, where the halves 8 to 11
/// were the same.
fn behind(on: i64, more: Vec<Node>, last: &Instr) -> Quad {
    let arms = Arms {
        quad: &|_| false,
        flat: &|_| false,
        steady: true,
        uniform: true,
    };
    let mut four = Quad::new(true);
    (8..12).for_each(|half| four.same.insert(half));
    let first = Instr {
        srcs: vec![reg(on)],
        ..flow(IF, 1)
    };
    arms.through(&[Node::Flow(&first)], &mut four, 0);
    arms.through(&more, &mut four, 0);
    arms.through(&[Node::Flow(last)], &mut four, 0);
    four
}

fn nodes(code: &[Instr]) -> Vec<Node<'_>> {
    let node = |i| match is_flow(Instr::clone(i).op) {
        true => Node::Flow(i),
        false => Node::Run(vec![i]),
    };
    code.iter().map(node).collect()
}

#[test]
fn a_flat_if_divides_the_quad_up_to_its_end() {
    let set = |half| ins(Op::Ldimm16, &[half], &[]);
    let pop = flow(POP, 1);
    let none = flow(IF, 1);
    let code = [set(9), set(40)];
    // All or none take it: half 9 is the same in both cases, half 40 is not
    // known where none does.
    let four = behind(8, nodes(&code), &pop);
    assert!(four.whole() && four.same.has(8) && !four.same.has(40));
    // Inside it, on the way of a quad that takes it.
    let inside = behind(8, nodes(&code), &none);
    assert!(inside.whole());
    // Some take it: they are divided inside, and have different values then.
    assert!(!behind(41, nodes(&code), &none).whole());
    let four = behind(41, nodes(&code), &pop);
    assert!(four.whole() && four.same.has(8) && !four.same.has(9));
    // An end of all or none leaves the rest as it is, one of some does not.
    let stop = [ins(Op::Stop, &[], &[])];
    assert!(behind(8, nodes(&stop), &pop).whole());
    assert!(!behind(41, nodes(&stop), &pop).whole());
    let mark = |mark| {
        [Instr {
            mods: vec![(crate::calls::MARK, mark)],
            ..ins(Op::CallReg, &[], &[9])
        }]
    };
    let [call, none_of] = [crate::calls::MARK_CALL, crate::calls::MARK_NONE].map(mark);
    assert!(behind(41, nodes(&call), &pop).whole());
    assert!(!behind(41, nodes(&none_of), &pop).whole());
    assert!(behind(8, nodes(&none_of), &pop).whole());
    // Nothing that takes a count apart or writes it.
    for bad in [
        set(0),
        flow(ELSE, 2),
        flow(Op::WhileIcmp, 2),
        flow(Op::UpdateExec, 0),
    ] {
        assert!(!behind(8, nodes(std::slice::from_ref(&bad)), &pop).whole());
    }
    assert!(!behind(8, Vec::new(), &flow(POP, 2)).whole());
}

#[test]
fn an_else_and_a_while_divide_the_quad_too() {
    let set = |half| ins(Op::Ldimm16, &[half], &[]);
    let on = |op, nest, half| Instr {
        srcs: vec![reg(half)],
        ..flow(op, nest)
    };
    let none = flow(IF, 1);
    let pop = flow(POP, 1);
    assert!(behind(8, nodes(&[on(ELSE, 1, 9)]), &none).whole());
    assert!(!behind(8, nodes(&[on(ELSE, 1, 41)]), &none).whole());
    assert!(behind(8, nodes(&[on(ELSE, 1, 41)]), &pop).whole());
    // A half that the first arm set is not known in the second one, also where
    // a quad comes to that from the middle of the first.
    let arms = [set(40), on(ELSE, 1, 9)];
    assert!(!behind(8, nodes(&arms), &none).same.has(40));
    let vary = ins(Op::Iter, &[10], &[]);
    let arms = [vary, on(Op::WhileIcmp, 1, 8), set(10), on(ELSE, 1, 9)];
    let four = behind(8, nodes(&arms), &none);
    assert!(four.whole() && four.same.has(11) && !four.same.has(10));
    // A `while` of the outer `if` in an inner one divides both.
    let inner = [
        on(IF, 1, 9),
        on(Op::WhileIcmp, 2, 41),
        flow(POP, 1),
        set(10),
    ];
    assert!(!behind(8, nodes(&inner), &none).whole());
    let four = behind(8, nodes(&inner), &pop);
    assert!(four.whole() && four.same.has(9) && !four.same.has(10));
    // Of the inner one, only that.
    let inner = [on(IF, 1, 9), on(Op::WhileIcmp, 1, 41), flow(POP, 1)];
    assert!(behind(8, nodes(&inner), &none).whole());
}

#[test]
fn behind_a_loop_the_whole_quad_is_there_again() {
    let set = |half| ins(Op::Ldimm16, &[half], &[]);
    let copy = |to, from| ins(Op::Mov, &[to], &[from]);
    let on = |half| Instr {
        srcs: vec![reg(half)],
        ..flow(Op::WhileIcmp, 1)
    };
    let (pop, none) = (flow(POP, 1), flow(IF, 1));
    let four = |body: &[Instr], last| behind(8, vec![Node::Loop(nodes(body))], last);
    let end = four(&[set(9), on(41)], &pop);
    assert!(end.whole() && end.same.has(8));
    // What the loop writes is not the same: the passes differ.
    assert!(!end.same.has(9));
    // The threads leave it one after the other only where its end differs, also
    // where that is so only from the third pass on.
    assert!(four(&[on(9)], &none).whole());
    let later = [on(9), copy(9, 10), copy(10, 41)];
    assert!(!four(&later, &none).whole());
    assert!(four(&later, &pop).whole());
    // One more is open with each pass, an end of some that made one more pass
    // than the others, a write of the count.
    assert!(!four(&[flow(IF, 1), on(9)], &pop).whole());
    let stop = ins(Op::Stop, &[], &[]);
    assert!(!four(&[stop.clone(), on(41)], &pop).whole());
    assert!(four(&[stop, on(9)], &pop).whole());
    assert!(!four(&[set(0), on(9)], &pop).whole());
}
