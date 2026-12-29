//! The code of a branch that a thread does not take (card #3598, G1611 and
//! G1613).
//!
//! The control flow of the GPU is a count in each thread ([`super::flow`]): a
//! thread that an `if` leaves out still goes through every instruction up to the
//! `pop_exec`, and none has an effect but on its count. The hardware jumps over
//! such code with `jmp_exec_none`. A translation that only puts each run of
//! instructions under a selection of its own has the thread go through all the
//! flow instructions and all the selections of all branches. In the shaders of
//! Apple's compositor, which hold the code of every kind of layer, that is most
//! of what a pixel does.
//!
//! So the code between an `if` or `else` and its end becomes one selection
//! ([`Node::Skip`]), and the function of a shared call too. It is exact where the
//! code leaves a thread that is inactive ahead of it as it was:
//!
//! - Each `if` in it adds its nest to the count of such a thread, and the
//!   `pop_exec` that ends it takes the same away.
//! - An `else` wakes a thread at the count 1. The thread is above it, as it has
//!   the nest of the `if` in the code more than the 1 or more it came with.
//! - A `while` with the nest n wakes a thread below n. The thread came with 1 or
//!   more, so n may be 1 more than the nests that are open around the `while` in
//!   the code.
//! - Nothing else changes the count of an inactive thread.
//!
//! What takes a derivative needs the four threads of its quad, also those that
//! are inactive ([`needs_derivative`]). They go into the selection together: the
//! condition is then that one of the four is active. In a loop the threads of a
//! quad need not make the same passes, so there such code stays as it was.

use super::flow::Node;
use super::shared::Shared;
use super::*;

/// The least instructions that a selection of their own is worth.
const MIN_SKIPPED: usize = 16;
/// The most such selections inside one another: a guest can have thousands of
/// `if`s inside one another, and each selection is a level of our own stack and
/// of that of the host's compiler.
const MAX_NESTED: usize = 12;

/// What some code is to a thread that is inactive ahead of it.
#[derive(Clone, Copy)]
struct Code {
    /// It leaves the count of the thread as it was, if that is above `least`.
    kept: bool,
    least: u64,
    /// Its instructions, whether one takes the quad, and the selections inside
    /// one another that it has.
    weight: usize,
    quad: bool,
    nested: usize,
}

impl Code {
    const NONE: Code = Code {
        kept: true,
        least: 0,
        weight: 0,
        quad: false,
        nested: 0,
    };

    /// Add `other`, which runs with `depth` more on the count.
    fn add(&mut self, other: Code, depth: u64) {
        self.kept &= other.kept;
        self.least = self.least.max(other.least.saturating_sub(depth));
        self.weight += other.weight;
        self.quad |= other.quad;
        self.nested = self.nested.max(other.nested);
    }
}

/// The code from an `if` or `else` on, up to now.
struct Open {
    /// Where it starts in the list, and the nest of its `if`.
    at: usize,
    nest: u64,
    code: Code,
}

/// How the bodies of a part become selections.
pub(super) struct Skips<'a> {
    /// Whether an instruction takes its quad.
    pub(super) quad: &'a dyn Fn(&Instr) -> bool,
    /// The host can exchange values in a quad.
    pub(super) quads: bool,
}

impl Skips<'_> {
    /// `nodes` with the bodies in it as selections of their own.
    pub(super) fn part<'p>(&self, nodes: Vec<Node<'p>>) -> Vec<Node<'p>> {
        self.list(nodes, false).0
    }

    fn list<'p>(&self, nodes: Vec<Node<'p>>, looped: bool) -> (Vec<Node<'p>>, Code) {
        let mut out = Vec::with_capacity(nodes.len());
        let mut all = Code::NONE;
        let mut open: Vec<Open> = Vec::new();
        for node in nodes {
            let (node, code) = match node {
                Node::Flow(ins) => {
                    self.flow(ins, &mut out, &mut open, &mut all, looped);
                    continue;
                }
                Node::Run(run) => {
                    let code = Code {
                        weight: run.len(),
                        quad: run.iter().any(|i| (self.quad)(i)),
                        ..Code::NONE
                    };
                    (Node::Run(run), code)
                }
                Node::Loop(body) => {
                    let (body, code) = self.list(body, true);
                    (Node::Loop(body), code)
                }
                Node::Skip { body, quad } => (Node::Skip { body, quad }, Code::NONE),
                Node::Active(a) => {
                    let mut weight = 0;
                    super::arms::instructions(&a.acts, &mut |_| weight += 1);
                    let code = Code {
                        weight,
                        quad: !a.quads.is_empty(),
                        nested: 1 + super::arms::depth(&a.acts),
                        ..Code::NONE
                    };
                    (Node::Active(a), code)
                }
                Node::Shared(s) => self.shared(s, looped),
            };
            out.push(node);
            self.add(code, &mut open, &mut all);
        }
        all.kept &= open.is_empty();
        (out, all)
    }

    /// Add `code` to the code around it.
    fn add(&self, code: Code, open: &mut Vec<Open>, all: &mut Code) {
        if !code.kept {
            // It ends an `if` from ahead of it, or leaves one open.
            open.clear();
        }
        match open.last_mut() {
            Some(o) => o.code.add(code, 0),
            None => all.add(code, 0),
        }
    }

    /// The end of the code from the last `if` or `else` on, which becomes a
    /// selection where that is exact and worth it. It is then a part of the code
    /// around it.
    fn close(&self, out: &mut Vec<Node>, open: &mut Vec<Open>, all: &mut Code, looped: bool) {
        let Some(Open { at, nest, mut code }) = open.pop() else {
            return;
        };
        let takes = !code.quad || (self.quads && !looped);
        let worth = code.weight >= MIN_SKIPPED && out.len() - at > 1 && code.nested < MAX_NESTED;
        if takes && worth && code.kept && code.least == 0 {
            let body = out.split_off(at);
            out.push(Node::Skip {
                body,
                quad: code.quad,
            });
            code.nested += 1;
        }
        match open.last_mut() {
            Some(o) => o.code.add(code, nest),
            None => all.add(code, nest),
        }
    }

    fn flow<'p>(
        &self,
        ins: &'p Instr,
        out: &mut Vec<Node<'p>>,
        open: &mut Vec<Open>,
        all: &mut Code,
        looped: bool,
    ) {
        let nest = ins.immediate("nest").unwrap_or(0);
        let start = |out: &Vec<Node>, nest| Open {
            at: out.len(),
            nest,
            code: Code::NONE,
        };
        let lost = Code {
            kept: false,
            ..Code::NONE
        };
        match ins.op {
            Op::IfIcmp | Op::IfFcmp if nest > 0 => {
                out.push(Node::Flow(ins));
                open.push(start(out, nest));
                return;
            }
            Op::ElseIcmp | Op::ElseFcmp if !open.is_empty() => {
                let nest = open.last().map_or(0, |o| o.nest);
                self.close(out, open, all, looped);
                out.push(Node::Flow(ins));
                open.push(start(out, nest));
                return;
            }
            Op::PopExec if open.last().is_some_and(|o| o.nest <= nest) => {
                let mut left = nest;
                let mut first = true;
                while left > 0
                    && let Some(o) = open.last_mut()
                {
                    if o.nest > left {
                        break;
                    }
                    left -= o.nest;
                    // The `if`s inside it end with it, so an outer one holds an
                    // `if` without its end.
                    o.code.kept &= first;
                    let kept = open.len() > 1 || all.kept;
                    self.close(out, open, all, looped);
                    if !first {
                        // As a whole, up to here, the code is balanced again.
                        match open.last_mut() {
                            Some(o) => o.code.kept = true,
                            None => all.kept = kept,
                        }
                    }
                    first = false;
                }
                out.push(Node::Flow(ins));
                if left > 0 {
                    self.add(lost, open, all);
                }
                return;
            }
            Op::WhileIcmp | Op::WhileFcmp => {
                let code = Code {
                    least: nest.saturating_sub(1),
                    ..Code::NONE
                };
                out.push(Node::Flow(ins));
                self.add(code, open, all);
                return;
            }
            Op::UpdateExec => {}
            _ => self.add(lost, open, all),
        }
        out.push(Node::Flow(ins));
    }

    fn shared<'p>(&self, s: Shared<'p>, looped: bool) -> (Node<'p>, Code) {
        let mut code = Code::NONE;
        let mut before = Vec::with_capacity(s.before.len());
        for b in s.before {
            let (b, c) = self.list(b, looped);
            before.push(b);
            code.add(c, 0);
        }
        let (mut body, mut c) = self.list(s.body, looped);
        let takes = !c.quad || (self.quads && !looped);
        if takes && c.kept && c.least == 0 && c.nested < MAX_NESTED && body.len() > 1 {
            body = vec![Node::Skip { body, quad: c.quad }];
            c.nested += 1;
        }
        code.add(c, 0);
        let copies = s.copies;
        (
            Node::Shared(Shared {
                before,
                body,
                copies,
            }),
            code,
        )
    }
}

impl Tx<'_> {
    /// The code `body` for the threads that are active, or for the quads with one
    /// that is.
    pub(super) fn skip(
        &mut self,
        body: &[Node],
        quad: bool,
        part: &'static str,
    ) -> Result<(), TranslateError> {
        let exec = self.exec.expect("a structured part has the flag");
        let u = u32_type();
        let mut active = self.m.emit(op::LOAD, &Type::Bool, &[exec]);
        if quad {
            let zero = self.m.constant_u32(0);
            let one = self.m.constant_u32(1);
            let own = self.m.emit(op::SELECT, &u, &[active, one, zero]);
            let mut any = own;
            for lane in 1..=3 {
                let other = self.swap_in_quad(own, lane);
                any = self.m.emit(op::BITWISE_OR, &u, &[any, other]);
            }
            active = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[any, zero]);
        }
        let end = self.when(active);
        if !quad {
            // Every thread here is active: the host's compiler sees the count
            // and the flag as constants.
            let set = self.m.constant_bool(true);
            self.m.emit_void(op::STORE, &[exec, set]);
            let none = self.m.constant_u16(0);
            self.store_half(true, 0, none);
        }
        self.nodes(body, part)?;
        self.close(end);
        Ok(())
    }
}
