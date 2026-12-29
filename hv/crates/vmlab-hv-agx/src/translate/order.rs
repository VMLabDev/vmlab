//! GD25 (GZ17d): the memory order of a SIMD group, in a kernel of at most
//! 32 threads.
//!
//! The 32 threads of an AGX SIMD group run each instruction together, so an
//! access to memory by one thread comes after every access of the group's
//! earlier instructions and before every access of its later ones. Mesa's
//! kernels of one SIMD group lean on that and write no barrier
//! (`compression.cl`: "Matching the warp size eliminates cross-warp
//! barriers"). One host invocation is one thread (GD10), and neither a
//! host's work group nor the executor gives that order. So the translator
//! puts a thread group barrier where two accesses of different instructions
//! could meet out of order: before an access when, since the group's last
//! barrier, the same memory was accessed and one of the two writes it. The
//! barrier is taken out of the selection on the execution flag as a
//! barrier of the kernel is (GD13, [`super::flow`]), and a loop that holds
//! one repeats while any thread of the group is active.
//!
//! The memories are the device memory by address (`load`, `store`,
//! `atomic`) and the local memory (`lload`, `lstore`, `latomic`); an atomic
//! writes. A barrier of the kernel orders both and starts again from
//! nothing; an exchange of GD13 orders only work group memory, so it starts
//! the local memory again. A loop's body is entered with what came before
//! and what the body itself accesses, because its end comes before its
//! start on the next pass. Images are not in the rule: a kernel reads and
//! writes them through host copies (GD14), and no kernel of the corpora
//! reads a texel another thread of its group writes.
//!
//! The rule is for a group of 2 to 32 threads: a group of one thread has no
//! other thread to meet. A group past 32 threads is several SIMD groups,
//! whose order Mesa's kernels order with their own barriers, and it takes
//! the rule only where its program has an exchange of GD13 (GZ33g): a
//! kernel that reads its SIMD group's other threads leans on their order
//! too. dEQP's `memory_model` kernels of 961 threads pair a thread with the
//! one at its lane XOR 31 and order the two by a barrier of subgroup scope,
//! which Mesa writes as nothing (`agx_compile.c`: "Nothing to do for
//! subgroup barriers"), so a thread read its partner's local memory before
//! the partner set it. The host's barrier orders the whole group, more than
//! one SIMD group needs, which is correct and costs only time. The probe
//! form of a program (GZ24) writes nothing and is left alone.

use std::collections::BTreeSet;

use super::computed::Computed;
use super::flow::{self, Node};
use super::{Bindings, Stage, TranslateError, subgroup};
use crate::isa::{Instr, Op};
use crate::program::Program;

/// What a memory has seen since the group's last barrier.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Seen {
    #[default]
    Nothing,
    Read,
    Write,
}

/// The two memories: device memory by address, and local memory.
#[derive(Clone, Copy, Default)]
struct State([Seen; 2]);

const DEVICE: usize = 0;
const LOCAL: usize = 1;

impl State {
    fn join(self, other: State) -> State {
        State([self.0[0].max(other.0[0]), self.0[1].max(other.0[1])])
    }
}

/// The memory an instruction accesses and whether it writes.
fn access(ins: &Instr) -> Option<(usize, bool)> {
    Some(match ins.op {
        Op::Load => (DEVICE, false),
        Op::Store | Op::Atomic => (DEVICE, true),
        Op::Lload => (LOCAL, false),
        Op::Lstore | Op::Latomic => (LOCAL, true),
        _ => return None,
    })
}

/// The instructions before which a barrier orders the group, by part
/// (whether the preamble) and offset.
#[derive(Default)]
pub(super) struct Order(BTreeSet<(bool, usize)>);

impl Order {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether a barrier comes before `ins` of the preamble or the main
    /// part.
    pub(super) fn before(&self, preamble: bool, ins: &Instr) -> bool {
        self.0.contains(&(preamble, ins.offset))
    }

    /// Whether a tree holds, at any depth, an instruction with a barrier
    /// before it.
    pub(super) fn holds(&self, preamble: bool, nodes: &[Node]) -> bool {
        nodes.iter().any(|n| match n {
            Node::Run(run) => run.iter().any(|i| self.before(preamble, i)),
            Node::Flow(_) | Node::Active(_) => false,
            Node::Loop(body) | Node::Skip { body, .. } => self.holds(preamble, body),
            Node::Shared(s) => {
                self.holds(preamble, &s.body) || s.before.iter().any(|b| self.holds(preamble, b))
            }
        })
    }
}

/// Whether a kernel of `bindings` takes the order of its SIMD group: a
/// group of 2 to 32 threads, and a wider group whose program has an
/// exchange of GD13 (GZ33g).
fn ordered(program: &Program, stage: Stage, bindings: &Bindings) -> bool {
    let threads = subgroup::group_threads(bindings.local_size);
    let simd = match threads {
        0 | 1 => false,
        2..=32 => true,
        _ => subgroup::has_exchange(program),
    };
    stage == Stage::Kernel && simd && bindings.computed != Computed::Probe
}

/// The barriers of GD25 for a program, as a value computed before the
/// translation (ADR-0003).
pub(super) fn order(
    program: &Program,
    stage: Stage,
    bindings: &Bindings,
) -> Result<Order, TranslateError> {
    let mut out = Order::default();
    if !ordered(program, stage, bindings) {
        return Ok(out);
    }
    let structured = flow::has_control_flow(program);
    let mut state = State::default();
    for (code, preamble, part) in [
        (program.preamble.as_deref(), true, "preamble"),
        (Some(&program.main[..]), false, "main"),
    ] {
        let Some(code) = code else { continue };
        if structured {
            let nodes = flow::structure(code, part)?;
            state = walk(&nodes, preamble, state, &mut out);
        } else {
            for ins in code {
                state = step(ins, preamble, state, &mut out);
            }
        }
    }
    Ok(out)
}

fn step(ins: &Instr, preamble: bool, mut state: State, out: &mut Order) -> State {
    if ins.op == Op::Barrier {
        return State::default();
    }
    if subgroup::is_exchange(ins) {
        state.0[LOCAL] = Seen::Nothing;
        return state;
    }
    let Some((memory, write)) = access(ins) else {
        return state;
    };
    let seen = state.0[memory];
    if seen == Seen::Write || (write && seen == Seen::Read) {
        out.0.insert((preamble, ins.offset));
        state = State::default();
    }
    state.0[memory] = if write { Seen::Write } else { Seen::Read };
    state
}

fn walk(nodes: &[Node], preamble: bool, mut state: State, out: &mut Order) -> State {
    for node in nodes {
        match node {
            Node::Run(run) => {
                for ins in run {
                    state = step(ins, preamble, state, out);
                }
            }
            Node::Flow(_) | Node::Active(_) => {}
            Node::Skip { body, .. } => state = walk(body, preamble, state, out),
            Node::Loop(body) => {
                let entry = state.join(accesses(body));
                state = walk(body, preamble, entry, out);
            }
            // The order is of a tree with every copy of a function.
            Node::Shared(_) => unreachable!("structure() shares no function"),
        }
    }
    state
}

/// Every access of a tree, as if no barrier came between them.
fn accesses(nodes: &[Node]) -> State {
    let mut state = State::default();
    for node in nodes {
        match node {
            Node::Run(run) => {
                for (memory, write) in run.iter().filter_map(|i| access(i)) {
                    let seen = if write { Seen::Write } else { Seen::Read };
                    state.0[memory] = state.0[memory].max(seen);
                }
            }
            Node::Flow(_) | Node::Active(_) => {}
            Node::Loop(body) | Node::Skip { body, .. } => state = state.join(accesses(body)),
            Node::Shared(_) => unreachable!("structure() shares no function"),
        }
    }
    state
}

#[cfg(test)]
#[path = "order_tests.rs"]
mod tests;
