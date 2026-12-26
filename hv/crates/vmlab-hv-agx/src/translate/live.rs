//! Card #3206: the registers a thread still reads at the start of a pass
//! through each loop of a kernel's main part.
//!
//! A thread that saves itself (`resume.rs`) needs only these in its record.
//! A record of all 256 halves kept every half alive through every loop, and
//! the host's compiler then had no register left for the kernel's work: in
//! the text recognition kernels of macOS it spilled some 470 vector
//! registers, and a job of them took three times as long.
//!
//! The analysis runs backwards over the tree of `flow.rs` for one thread
//! and keeps a set for each value of the counter `r0l`: what a thread with
//! that count reads later. An instruction does nothing for an inactive
//! thread, so it changes only the set of count 0: it takes out what it
//! writes and adds what it reads. A control flow instruction gives a thread
//! another count, as the top of `flow.rs` has it, so the set of a count
//! before it is that of the count after it, or the union of the two that its
//! condition chooses from. So a value that a nested `if` alone uses is not
//! kept for the threads that the outer one turned off (card #3221). An
//! active thread at the end of a loop's body goes back to its start, an
//! inactive one leaves. `r0l` itself is always in the set.

use super::flow::Node;
use crate::isa::{Instr, Kind, Op, Operand};

/// A set of the 256 halves of the register file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Halves([u64; 4]);

impl Halves {
    pub(super) fn has(self, half: u16) -> bool {
        self.0
            .get(usize::from(half / 64))
            .is_some_and(|w| w >> (half % 64) & 1 != 0)
    }

    pub(super) fn insert(&mut self, half: u16) {
        if let Some(w) = self.0.get_mut(usize::from(half / 64)) {
            *w |= 1 << (half % 64);
        }
    }

    pub(super) fn holds(self, other: Self) -> bool {
        self.or(other) == self
    }

    fn or(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    fn without(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & !other.0[i]))
    }

    fn of(operands: &[Operand]) -> Self {
        let mut out = Self::default();
        for o in operands.iter().filter(|o| o.kind == Kind::Reg) {
            o.halves().for_each(|h| out.insert(h));
        }
        out
    }
}

/// The most halves that a sample or an image write reads from one operand:
/// the gradients of three coordinates and a level, 13 halves, are the
/// longest. The decoder does not give these operands their length, which
/// the texture's dimensions decide.
const IMAGE_OPERAND_HALVES: u16 = 16;

/// The halves an instruction reads, or more.
pub(super) fn reads(ins: &Instr) -> Halves {
    let mut out = Halves::of(&ins.srcs);
    if matches!(ins.op, Op::Smpf | Op::Smpi | Op::Imgw | Op::Imgwblk) {
        for o in ins.srcs.iter().filter(|o| o.kind == Kind::Reg) {
            let first = o.value as u16;
            (first..first + IMAGE_OPERAND_HALVES).for_each(|h| out.insert(h));
        }
    }
    out
}

/// The halves an instruction that runs surely writes. A `stop` writes the
/// counter, which is in every set anyway.
pub(super) fn writes(ins: &Instr) -> Halves {
    match ins.op {
        Op::Stop => Halves::default(),
        _ => Halves::of(&ins.dests),
    }
}

/// Whether the translation of `ins`, which loaded and stored these halves,
/// kept to [`reads`] and [`writes`]. Where it did not, a saved thread could
/// go on without a register that it reads, so the kernel is refused.
pub(super) fn checked(ins: &Instr, loaded: Halves, stored: Halves) -> Result<(), String> {
    if !reads(ins).holds(loaded) {
        return Err("reads a register that its operands do not name, in a kernel that saves its threads (G1430)".into());
    }
    if !stored.holds(writes(ins)) {
        return Err("leaves a register of its destination unwritten, in a kernel that saves its threads (G1430)".into());
    }
    Ok(())
}

/// The counts of `r0l` with a set of their own. The last one stands for every
/// higher count too: deeper nests keep more registers than they need.
const COUNTS: usize = 24;

/// What a thread reads later, by its count of `r0l` here.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Later([Halves; COUNTS]);

impl Later {
    /// What a thread with one of `counts` reads.
    fn any(&self, counts: std::ops::RangeInclusive<usize>) -> Halves {
        let last = COUNTS - 1;
        let counts = *counts.start().min(&last)..=*counts.end().min(&last);
        self.0[counts].iter().fold(Halves::default(), |a, b| a.or(*b))
    }

    fn at(&self, count: usize) -> Halves {
        self.any(count..=count)
    }

    /// The sets before an instruction that runs for an active thread.
    fn before_run(&mut self, ins: &Instr) {
        // A write of `r0l`, a break, leaves the thread with any count.
        let after = if writes(ins).has(0) {
            self.any(0..=COUNTS - 1)
        } else {
            self.0[0]
        };
        self.0[0] = after.without(writes(ins)).or(reads(ins));
    }

    /// The sets before a control flow instruction.
    fn before_flow(&self, ins: &Instr) -> Later {
        let nest = ins.immediate("nest").unwrap_or(0);
        let nest = usize::try_from(nest).unwrap_or(COUNTS).min(COUNTS);
        let condition = reads(ins);
        let set = |count: usize| match ins.op {
            Op::IfIcmp | Op::IfFcmp if count == 0 => self.any(0..=1).or(condition),
            Op::IfIcmp | Op::IfFcmp => self.at(count + nest),
            Op::ElseIcmp | Op::ElseFcmp if count == 0 => self.at(nest),
            Op::ElseIcmp | Op::ElseFcmp if count == 1 => self.any(0..=1).or(condition),
            Op::WhileIcmp | Op::WhileFcmp if count < nest => {
                self.at(0).or(self.at(nest)).or(condition)
            }
            // The last count stands for all those that the pop leaves there
            // or takes to a lower one.
            Op::PopExec if count == COUNTS - 1 => {
                self.any(count.saturating_sub(nest)..=count)
            }
            Op::PopExec => self.at(count.saturating_sub(nest)),
            Op::ElseIcmp | Op::ElseFcmp | Op::WhileIcmp | Op::WhileFcmp | Op::UpdateExec => {
                self.at(count)
            }
            // No other instruction changes the count: any set is enough.
            _ => self.any(0..=COUNTS - 1).or(condition),
        };
        Later(std::array::from_fn(set))
    }
}

/// The halves that a thread reads after the start of a pass through each
/// loop, in the order in which `flow.rs` meets the loops.
pub(super) fn at_loops(nodes: &[Node]) -> Vec<Halves> {
    let mut out = vec![Halves::default(); super::resume::count_loops(nodes) as usize];
    before(nodes, 0, Later::default(), &mut out);
    for set in &mut out {
        set.insert(0);
    }
    out
}

/// The sets before `nodes`, whose first loop is the `first`th, from those
/// after them. `out` grows until it no longer changes.
fn before(nodes: &[Node], first: usize, after: Later, out: &mut [Halves]) -> Later {
    let mut later = after;
    let mut next = first + super::resume::count_loops(nodes) as usize;
    for node in nodes.iter().rev() {
        match node {
            Node::Run(run) => run.iter().rev().for_each(|ins| later.before_run(ins)),
            Node::Flow(ins) => later = later.before_flow(ins),
            Node::Loop(body) => {
                next -= 1 + super::resume::count_loops(body) as usize;
                loop {
                    let mut end = later;
                    end.0[0] = out[next];
                    let start = before(body, next + 1, end, out);
                    let grown = out[next].or(start.0[0]);
                    if grown == out[next] {
                        later = start;
                        break;
                    }
                    out[next] = grown;
                }
            }
        }
    }
    later
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
