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
fn parts(code: &[Instr]) -> String {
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
    let code = |from| [flow(IF, 1), sum(), flow(POP, 1), slope(from), sum()];
    assert_eq!(parts(&code(40)), "(?[.]..)");
    // The `if` writes half 20: the derivative begins the next code.
    assert_eq!(parts(&code(20)), "(?[.])(..)");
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
