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
//! and keeps two sets for each point, since an instruction does nothing for
//! an inactive thread: what a thread reads later that is active here, and
//! what one reads later that is inactive here. An instruction takes what it
//! writes out of the first set and adds what it reads. After a control flow
//! instruction a thread can be either, so both sets become the union. An
//! active thread at the end of a loop's body goes back to its start, an
//! inactive one leaves. `r0l`, the counter that every control flow
//! instruction reads and writes, is always in the set.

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

    /// Whether the two have a half in common.
    pub(super) fn meets(self, other: Self) -> bool {
        self.without(other) != self
    }

    pub(super) fn or(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    pub(super) fn and(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & other.0[i]))
    }

    pub(super) fn without(self, other: Self) -> Self {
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

/// What a thread reads later that is active, and that is inactive, here.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Later {
    active: Halves,
    inactive: Halves,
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
            Node::Run(run) => {
                for ins in run.iter().rev() {
                    later.active = later.active.without(writes(ins)).or(reads(ins));
                }
            }
            Node::Flow(ins) => {
                let both = later.active.or(later.inactive).or(reads(ins));
                later = Later {
                    active: both,
                    inactive: both,
                };
            }
            // A kernel that saves its threads shares no function.
            Node::Shared(_) | Node::Skip { .. } | Node::Active(_) => unreachable!("see Tx::shares"),
            Node::Loop(body) => {
                next -= 1 + super::resume::count_loops(body) as usize;
                loop {
                    let end = Later {
                        active: out[next],
                        inactive: later.inactive,
                    };
                    let start = before(body, next + 1, end, out);
                    let grown = out[next].or(start.active);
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
