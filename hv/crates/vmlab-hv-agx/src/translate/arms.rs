//! The `if`s of a fragment shader as selections with two arms (card #3687,
//! G1613).
//!
//! In the flat form of [`super::flow`] each run of instructions has a selection of
//! its own on the execution flag, and the flag comes from the count in `r0l`. So
//! an `if` with an `else` is two selections, one after the other, and the
//! host's compiler does not see that a thread takes only one of them. In the
//! long shaders of macOS 27.3.1 the selections were a third of the work of the
//! driver of an RTX 5090.
//!
//! Code that has only whole `if`s, and in which nothing needs the other
//! threads of the quad, is an [`Active`]: one selection on the flag, in which the
//! thread is active and its count is 0. An `if` in it is a selection on the
//! condition, and its `else` the other arm. It is the flat form exactly:
//!
//! - A thread that is inactive ahead of the code is so behind it, as each `if`
//!   adds its nest to the count and the `pop_exec` of it takes the same away
//!   ([`super::skip`]). It runs no instruction in between.
//! - An active thread that takes the `if` has the count 0 up to the `else`, which
//!   makes it the nest, and a thread that does not has 1, and 0 from the `else` on
//!   where its condition holds. The `pop_exec` leaves 0 of either.
//! - Nothing in the code writes the count, ends the thread or jumps back.
//!
//! What takes a derivative needs the quad ([`needs_derivative`]). The derivative
//! is taken ahead of the selection, from the registers as they are there. So
//! an instruction that does is in the code behind others only where none of
//! them writes what it reads, and never in an `if`.

use super::flow::{Node, is_flow};
use super::live::{Halves, reads, writes};
use super::*;

/// The most `if`s inside one another in one [`Active`], as each is a level of our
/// own stack and of that of the host's compiler.
const MAX_ARMS: usize = 12;

/// Code of whole `if`s, for the threads that are active ahead of it.
pub(super) struct Active<'p> {
    pub(super) acts: Vec<Act<'p>>,
    /// The instructions in `acts`, not in an `if`, that take their quad.
    pub(super) quads: Vec<&'p Instr>,
}

/// A part of an [`Active`].
pub(super) enum Act<'p> {
    Run(Vec<&'p Instr>),
    /// The `if`, and its `else`, each with the code that runs behind it.
    If {
        on: &'p Instr,
        then: Vec<Act<'p>>,
        other: Option<(&'p Instr, Vec<Act<'p>>)>,
    },
}

/// The instructions of `acts`, without those of the control flow.
pub(super) fn instructions<'a, 'p>(acts: &'a [Act<'p>], each: &mut dyn FnMut(&'p Instr)) {
    for act in acts {
        match act {
            Act::Run(run) => run.iter().for_each(|i| each(i)),
            Act::If { then, other, .. } => {
                instructions(then, each);
                if let Some((_, acts)) = other {
                    instructions(acts, each);
                }
            }
        }
    }
}

/// The selections inside one another that `acts` has.
pub(super) fn depth(acts: &[Act]) -> usize {
    let of = |act: &Act| match act {
        Act::Run(_) => 0,
        Act::If { then, other, .. } => {
            1 + depth(then).max(other.as_ref().map_or(0, |(_, acts)| depth(acts)))
        }
    };
    acts.iter().map(of).max().unwrap_or(0)
}

/// What the instructions of a part are here.
pub(super) struct Arms<'a> {
    /// Whether an instruction takes its quad ahead of the selection
    /// ([`needs_derivative`]).
    pub(super) quad: &'a dyn Fn(&Instr) -> bool,
    /// Whether an instruction has to stay in the flat form for another reason.
    pub(super) flat: &'a dyn Fn(&Instr) -> bool,
}

/// An [`Active`] while it is made: also what its instructions write.
#[derive(Default)]
struct Made<'p> {
    acts: Vec<Act<'p>>,
    quads: Vec<&'p Instr>,
    written: Halves,
    uniforms: bool,
}

impl<'p> Made<'p> {
    fn wrote(&mut self, ins: &Instr) {
        self.written = self.written.or(writes(ins));
        self.uniforms |= ins.dests.iter().any(|d| d.kind == Kind::Uniform);
        self.uniforms |= ins.op == Op::UniformStore;
    }

    fn push(&mut self, ins: &'p Instr) {
        self.wrote(ins);
        match self.acts.last_mut() {
            Some(Act::Run(run)) => run.push(ins),
            _ => self.acts.push(Act::Run(vec![ins])),
        }
    }

    /// Whether the registers and uniforms that `ins` reads are those from ahead
    /// of the code.
    fn leaves(&self, ins: &Instr) -> bool {
        let uniform = |o: &Operand| o.kind == Kind::Uniform;
        !self.written.meets(reads(ins)) && !(self.uniforms && ins.srcs.iter().any(uniform))
    }

    /// End the code here. A run alone is the run that it was.
    fn end(&mut self, out: &mut Vec<Node<'p>>) {
        let Made {
            mut acts, quads, ..
        } = std::mem::take(self);
        match acts.as_mut_slice() {
            [] => {}
            [Act::Run(run)] if quads.is_empty() || run.len() == 1 => {
                out.push(Node::Run(std::mem::take(run)))
            }
            _ => out.push(Node::Active(Active { acts, quads })),
        }
    }
}

/// An `if` that is not at its end yet.
struct Open<'p> {
    on: &'p Instr,
    nest: u64,
    then: Vec<Act<'p>>,
    other: Option<(&'p Instr, Vec<Act<'p>>)>,
}

impl<'p> Open<'p> {
    fn acts(&mut self) -> &mut Vec<Act<'p>> {
        match &mut self.other {
            Some((_, acts)) => acts,
            None => &mut self.then,
        }
    }
}

fn nest(ins: &Instr) -> u64 {
    ins.immediate("nest").unwrap_or(0)
}

impl Arms<'_> {
    /// `nodes` with its code of whole `if`s as [`Active`]s.
    pub(super) fn part<'p>(&self, nodes: Vec<Node<'p>>) -> Vec<Node<'p>> {
        let mut out = Vec::with_capacity(nodes.len());
        let mut made = Made::default();
        let mut at = 0;
        while let Some(node) = nodes.get(at) {
            at += 1;
            match node {
                Node::Run(run) => {
                    for ins in run {
                        if !self.stays(ins) {
                            made.end(&mut out);
                            out.push(Node::Run(vec![ins]));
                            continue;
                        }
                        if (self.quad)(ins) {
                            if !made.leaves(ins) {
                                made.end(&mut out);
                            }
                            made.quads.push(ins);
                        }
                        made.push(ins);
                    }
                }
                Node::Flow(ins) => match self.whole(&nodes, at - 1) {
                    Some((act, next)) => {
                        instructions(std::slice::from_ref(&act), &mut |i| made.wrote(i));
                        made.acts.push(act);
                        at = next;
                    }
                    None => {
                        made.end(&mut out);
                        out.push(Node::Flow(ins));
                    }
                },
                // Made of its own parts below.
                _ => {
                    made.end(&mut out);
                    out.push(Node::Run(Vec::new()));
                }
            }
        }
        made.end(&mut out);
        // The loops and shared functions, in their order, in their places.
        let mut inner = nodes.into_iter().filter_map(|node| match node {
            Node::Loop(body) => Some(Node::Loop(self.part(body))),
            Node::Shared(mut s) => {
                s.before = s.before.into_iter().map(|b| self.part(b)).collect();
                s.body = self.part(s.body);
                Some(Node::Shared(s))
            }
            Node::Run(_) | Node::Flow(_) => None,
            made => Some(made),
        });
        for node in &mut out {
            if let Node::Run(run) = node
                && run.is_empty()
                && let Some(own) = inner.next()
            {
                *node = own;
            }
        }
        out
    }

    /// Whether `ins` can be in an [`Active`].
    fn stays(&self, ins: &Instr) -> bool {
        // `r0l`, the count.
        let counts = |o: &Operand| o.kind == Kind::Reg && o.halves().any(|h| h == 0);
        let ends = matches!(
            ins.op,
            Op::Stop | Op::Trap | Op::Call | Op::CallReg | Op::Ret | Op::JmpIncomplete
        );
        let together = matches!(ins.op, Op::Barrier | Op::Imgwblk);
        !(ends || together || is_flow(ins.op) || (self.flat)(ins)) && !ins.dests.iter().any(counts)
    }

    /// The `if` at `at` up to its `pop_exec`, and the place behind that; `None`
    /// where the code between them is not of this form.
    fn whole<'p>(&self, nodes: &[Node<'p>], at: usize) -> Option<(Act<'p>, usize)> {
        let mut open: Vec<Open> = Vec::new();
        for (n, node) in nodes.iter().enumerate().skip(at) {
            match node {
                Node::Run(run) => {
                    if !run.iter().all(|i| self.stays(i) && !(self.quad)(i)) {
                        return None;
                    }
                    open.last_mut()?.acts().push(Act::Run(run.clone()));
                }
                Node::Flow(ins) => match ins.op {
                    Op::IfIcmp | Op::IfFcmp if nest(ins) > 0 && open.len() < MAX_ARMS => {
                        open.push(Open {
                            on: ins,
                            nest: nest(ins),
                            then: Vec::new(),
                            other: None,
                        });
                    }
                    Op::ElseIcmp | Op::ElseFcmp => {
                        let last = open.last_mut()?;
                        // A second one can wake a thread that ran the first arm.
                        if last.other.is_some() || last.nest != nest(ins) {
                            return None;
                        }
                        last.other = Some((ins, Vec::new()));
                    }
                    Op::PopExec => {
                        let mut left = nest(ins);
                        while left > 0 {
                            let Open {
                                on,
                                nest,
                                then,
                                other,
                            } = open.pop()?;
                            left = left.checked_sub(nest)?;
                            let act = Act::If { on, then, other };
                            match open.last_mut() {
                                Some(outer) => outer.acts().push(act),
                                None if left == 0 => return Some((act, n + 1)),
                                None => return None,
                            }
                        }
                    }
                    _ => return None,
                },
                _ => return None,
            }
        }
        None
    }
}

/// The derivatives that the instructions of an [`Active`] take, by the
/// instruction.
type Taken = HashMap<*const Instr, Hoisted>;

impl Tx<'_> {
    /// The code `code` for the threads that are active.
    pub(super) fn active_code(
        &mut self,
        code: &Active,
        part: &'static str,
    ) -> Result<(), TranslateError> {
        let exec = self.exec.expect("a structured part has the flag");
        let mut taken = Taken::new();
        for ins in &code.quads {
            let own = self.hoist(ins).map_err(|w| outside(ins, part, w))?;
            taken.insert(std::ptr::from_ref(*ins), own);
        }
        let active = self.m.emit(op::LOAD, &Type::Bool, &[exec]);
        let end = self.when(active);
        let before = self.known.clone();
        self.known.insert(0, 0);
        self.acts(&code.acts, &mut taken, part)?;
        self.close(end);
        // As for a run: what it writes is known behind it only where every
        // thread that runs on ran it (GZ28).
        if self.loops > 0 || self.ifs != Some(0) {
            self.known = before;
            self.forget_written(&code.acts);
        }
        Ok(())
    }

    /// The constants in the registers that `acts` writes are not known any more.
    fn forget_written(&mut self, acts: &[Act]) {
        instructions(acts, &mut |ins| {
            for d in ins.dests.iter().filter(|d| d.kind == Kind::Reg) {
                for h in d.halves() {
                    self.known.remove(&h);
                }
            }
        });
    }

    fn acts(
        &mut self,
        acts: &[Act],
        taken: &mut Taken,
        part: &'static str,
    ) -> Result<(), TranslateError> {
        for act in acts {
            match act {
                Act::Run(run) => {
                    self.group_loads(run.iter().copied());
                    for ins in run {
                        self.ks.loaded = Halves::default();
                        self.ks.stored = Halves::default();
                        let from = self.m.block();
                        self.hoisted = taken.remove(&std::ptr::from_ref(*ins));
                        let done = self.instr(ins, part);
                        self.hoisted = None;
                        done?;
                        self.settle(from);
                        debug_assert!(
                            writes(ins).holds(self.ks.stored),
                            "{:?} writes a register that it does not name",
                            ins.op
                        );
                    }
                }
                Act::If { on, then, other } => {
                    let holds = self.condition(on).map_err(|w| outside(on, part, w))?;
                    let [first, second, end] = [(); 3].map(|()| self.m.id());
                    let not = if other.is_some() { second } else { end };
                    self.m.emit_void(op::SELECTION_MERGE, &[end, 0]);
                    self.m
                        .emit_void(op::BRANCH_CONDITIONAL, &[holds, first, not]);
                    self.m.label(first);
                    let before = self.known.clone();
                    self.acts(then, taken, part)?;
                    self.m.emit_void(op::BRANCH, &[end]);
                    if let Some((on, acts)) = other {
                        self.m.label(second);
                        self.known.clone_from(&before);
                        let holds = self.condition(on).map_err(|w| outside(on, part, w))?;
                        let wakes = self.when(holds);
                        self.acts(acts, taken, part)?;
                        self.close(wakes);
                        self.m.emit_void(op::BRANCH, &[end]);
                    }
                    self.m.label(end);
                    self.known = before;
                    self.forget_written(std::slice::from_ref(act));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "arms_tests.rs"]
mod tests;
