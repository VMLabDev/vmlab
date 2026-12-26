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

/// A control flow instruction with its nest.
fn flow(op: Op, nest: u64, srcs: &[i64]) -> Instr {
    Instr {
        imms: vec![("nest", nest)],
        ..ins(op, &[], srcs)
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
    let end = flow(Op::WhileIcmp, 1, &[14]);
    let pop = flow(Op::PopExec, 1, &[]);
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
    let start = flow(Op::IfIcmp, 1, &[14]);
    let pop = flow(Op::PopExec, 1, &[]);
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
    let end = flow(Op::WhileIcmp, 1, &[]);
    let pop = flow(Op::PopExec, 1, &[]);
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

/// Card #3221: halves 10 and 11 are written and read inside the outer `if`,
/// with another `if` between: no thread needs them from the pass before.
#[test]
fn a_value_that_a_nested_if_uses_is_not_kept_for_the_threads_outside_it() {
    let outer = flow(Op::IfIcmp, 1, &[14]);
    let inner = flow(Op::IfIcmp, 1, &[16]);
    let pop = flow(Op::PopExec, 1, &[]);
    let write = ins(Op::Iadd, &[10, 11], &[12]);
    let (read, after) = (ins(Op::Iadd, &[13], &[10]), ins(Op::Iadd, &[15], &[11]));
    let nodes = [Node::Loop(vec![
        Node::Flow(&outer),
        Node::Run(vec![&write]),
        Node::Flow(&inner),
        Node::Run(vec![&read]),
        Node::Flow(&pop),
        Node::Run(vec![&after]),
        Node::Flow(&pop),
    ])];
    assert_eq!(set(at_loops(&nodes)[0]), [0, 12, 14, 16]);
}

/// The numbers of a test, the same in every run.
struct Numbers(u64);

impl Numbers {
    /// One below `end`.
    fn below(&mut self, end: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) % end
    }
}

/// The instructions of a random body: runs, `if` with and without `else`,
/// loops with a `while` or a break, at most `depth` deep, between marks of
/// where a loop starts (`JmpNone`) and ends (`JmpAny`). `counts` is how many
/// counts the innermost loop is outside this place.
fn random_body(n: &mut Numbers, depth: u32, in_loop: Option<u64>, out: &mut Vec<Instr>) {
    for _ in 0..1 + n.below(4) {
        let mut half = || 1 + n.below(12) as i64;
        let run = ins(Op::Iadd, &[half()], &[half(), half()]);
        let test = half();
        out.push(run);
        match n.below(6) {
            0 | 1 if depth > 0 => {
                let deeper = in_loop.map(|c| c + 1);
                out.push(flow(Op::IfIcmp, 1, &[test]));
                random_body(n, depth - 1, deeper, out);
                if n.below(2) == 0 {
                    out.push(flow(Op::ElseIcmp, 1, &[test]));
                    random_body(n, depth - 1, deeper, out);
                }
                out.push(flow(Op::PopExec, 1, &[]));
            }
            2 if depth > 0 => {
                out.push(ins(Op::JmpNone, &[], &[]));
                random_body(n, depth - 1, Some(1), out);
                out.push(flow(Op::WhileIcmp, 1, &[test]));
                out.push(ins(Op::JmpAny, &[], &[]));
                out.push(flow(Op::PopExec, 1, &[]));
            }
            // A break: the thread gets the count that leaves the loop.
            3 if in_loop.is_some_and(|c| c > 1) => {
                out.push(ins(Op::Ldimm16, &[0], &[]));
                out.last_mut().unwrap().imms = vec![("count", in_loop.unwrap())];
                out.push(flow(Op::UpdateExec, 0, &[]));
            }
            _ => {}
        }
    }
}

/// The tree of a random body.
fn tree<'p>(code: &mut std::slice::Iter<'p, Instr>) -> Vec<Node<'p>> {
    let mut out = Vec::new();
    while let Some(i) = code.next() {
        match i.op {
            Op::JmpNone => out.push(Node::Loop(tree(code))),
            Op::JmpAny => break,
            op if super::super::flow::is_flow(op) => out.push(Node::Flow(i)),
            _ => out.push(Node::Run(vec![i])),
        }
    }
    out
}

/// One thread that runs a random body with random conditions. At the start of
/// some passes it saves itself: it keeps the halves of the loop's set alone.
struct Thread<'a> {
    numbers: Numbers,
    count: u64,
    /// The halves that hold what the program left there.
    kept: Halves,
    sets: &'a [Halves],
    saves: usize,
}

impl Thread<'_> {
    fn reads(&self, i: &Instr) {
        assert!(
            self.kept.holds(reads(i)),
            "{:?} reads a lost register",
            i.op
        );
    }

    fn run(&mut self, nodes: &[Node], first: usize) {
        let mut next = first;
        for node in nodes {
            match node {
                Node::Run(run) if self.count == 0 => {
                    for i in run {
                        self.reads(i);
                        self.kept = self.kept.or(writes(i));
                        self.count = i.immediate("count").unwrap_or(0);
                    }
                }
                Node::Run(_) => {}
                Node::Flow(i) => {
                    let nest = i.immediate("nest").unwrap();
                    let holds = self.numbers.below(2) == 0;
                    let looks = match i.op {
                        Op::IfIcmp => self.count == 0,
                        Op::ElseIcmp => self.count == 1,
                        Op::WhileIcmp => self.count < nest,
                        _ => false,
                    };
                    if looks {
                        self.reads(i);
                    }
                    self.count = match (i.op, self.count) {
                        (Op::IfIcmp, 0) => u64::from(!holds),
                        (Op::IfIcmp, c) => c + nest,
                        (Op::ElseIcmp, 0) => nest,
                        (Op::ElseIcmp, 1) => u64::from(!holds),
                        (Op::WhileIcmp, c) if c < nest => nest * u64::from(!holds),
                        (Op::PopExec, c) => c.saturating_sub(nest),
                        (_, c) => c,
                    };
                }
                Node::Loop(body) => {
                    let at = next;
                    next += 1 + super::super::resume::count_loops(body) as usize;
                    for pass in 0.. {
                        if self.count == 0 && self.numbers.below(2) == 0 {
                            self.kept = self.sets[at];
                            self.saves += 1;
                        }
                        self.run(body, at + 1);
                        if self.count != 0 {
                            break;
                        }
                        if pass == 40 {
                            // As a thread past its budget with no save area.
                            self.count = 0x4000;
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Card #3221: over many random programs, a thread that saves itself at some
/// passes with the registers of the loop's set alone never reads one that it
/// lost.
#[test]
fn a_saved_thread_never_reads_a_register_that_it_did_not_take_along() {
    let mut saves = 0;
    for seed in 1..=3000u64 {
        let mut n = Numbers(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut code = Vec::new();
        random_body(&mut n, 4, None, &mut code);
        let nodes = tree(&mut code.iter());
        let sets = at_loops(&nodes);
        for _ in 0..8 {
            let mut all = Halves::default();
            (0..256).for_each(|h| all.insert(h));
            let mut thread = Thread {
                numbers: Numbers(n.below(u64::MAX) | 1),
                count: 0,
                kept: all,
                sets: &sets,
                saves: 0,
            };
            thread.run(&nodes, 0);
            saves += thread.saves;
        }
    }
    assert!(saves > 10_000, "{saves} threads saved themselves");
}
