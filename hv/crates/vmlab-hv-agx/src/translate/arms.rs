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
//! What takes a derivative needs the quad ([`needs_derivative`]). There are two
//! ways:
//!
//! - All four threads of the quad run the code, or none does ([`Quad`]): nothing
//!   before it ended a thread, and the `if`s that are open around it have
//!   conditions with the same value in the four, such as those of uniforms. The
//!   derivative is taken where the instruction is. The compositor's shaders have most of their samples
//!   behind such conditions, one for each kind of layer.
//! - Else the derivative is taken ahead of the selection, from the registers as
//!   they are there. So an instruction that does is in the code behind others
//!   only where none of them writes what it reads, and never in an `if`.

use super::flow::{Node, is_flow};
use super::live::{Halves, reads, writes};
use super::*;

/// The most `if`s inside one another in one [`Active`], as each is a level of our
/// own stack and of that of the host's compiler.
const MAX_ARMS: usize = 12;
/// The most rounds over a loop, and the most loops around it, in which the quad is
/// followed: a guest can have any number of loops inside one another, and each
/// round goes over the inner ones again.
const MAX_ROUNDS: usize = 8;
const MAX_LOOPS: usize = 3;

/// Code of whole `if`s, for the threads that are active ahead of it.
pub(super) struct Active<'p> {
    pub(super) acts: Vec<Act<'p>>,
    /// The instructions in `acts`, not in an `if`, that take their quad ahead of
    /// the selection.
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
    /// Whether an instruction takes its quad ([`needs_derivative`]).
    pub(super) quad: &'a dyn Fn(&Instr) -> bool,
    /// Whether an instruction has to stay in the flat form for another reason.
    pub(super) flat: &'a dyn Fn(&Instr) -> bool,
    /// Whether the part changes no memory, so that two loads of an address give
    /// the same.
    pub(super) steady: bool,
    /// Whether the part leaves the uniform registers as they are, which then have
    /// one value for the draw.
    pub(super) uniform: bool,
}

/// What the four threads of a quad have in common at a place of a part.
///
/// They have the same count, so all or none of them are active, where each `if`
/// that is open around the place has a condition with one value for the quad.
/// An `if` with another condition divides them, up to its `pop_exec`. That gives
/// each thread the count from ahead of the `if` back:
///
/// - One that was active has a count between 0 and the sum of the nests that
///   are open from this `if` on. An `else` and a `while` set such a nest at
///   most, and the `pop_exec`s take the sum away, down to 0.
/// - One that was inactive has that sum and 1 or more. An `else` wakes a thread
///   at 1, and a `while` one below its nest. A `while` with a nest above the sum
///   is one of the `if`s around this one, and divides those too.
///
/// It ends for good with the first instruction that writes the count, or that
/// ends a thread where the quad is divided: elsewhere it ends all four or none.
/// A thread whose loop goes on past the bound of a draw ends
/// too: its draw has failed then.
#[derive(Clone, PartialEq)]
struct Quad {
    /// The registers with the same value in the four.
    same: Halves,
    /// The flat `if`s that are open.
    open: Vec<Level>,
    /// Nothing ended a part of the quad or wrote the count.
    kept: bool,
}

/// A flat `if` that is open.
#[derive(Clone, PartialEq)]
struct Level {
    nest: u64,
    divided: bool,
    /// The registers with the same value in a quad that did not take the `if`, or
    /// left it before this place.
    left: Halves,
}

impl Quad {
    fn new(kept: bool) -> Self {
        Quad {
            same: Halves::default(),
            open: Vec::new(),
            kept,
        }
    }

    /// Whether all four threads are active here, or none.
    fn whole(&self) -> bool {
        self.kept && !self.open.iter().any(|l| l.divided)
    }

    /// Whether the sources of `ins` are the same in the threads.
    fn sources(&self, ins: &Instr) -> bool {
        let known = |o: &Operand| {
            matches!(
                o.kind,
                Kind::None | Kind::Reg | Kind::Uniform | Kind::Imm | Kind::Fimm
            )
        };
        self.same.holds(reads(ins)) && ins.srcs.iter().all(known)
    }

    /// The registers behind `ins`, which all four or none run (`whole`), or
    /// some.
    fn run(&mut self, ins: &Instr, whole: bool, steady: bool) {
        let same = whole && (computes(ins.op) || steady && ins.op == Op::Load) && self.sources(ins);
        self.same = self.same.without(writes(ins));
        if same {
            self.same = self.same.or(writes(ins));
        }
    }

    /// The same for control flow of the flat form.
    fn flow(&mut self, ins: &Instr) {
        let nest = nest(ins);
        let divides = !self.whole() || !self.sources(ins);
        match ins.op {
            Op::IfIcmp | Op::IfFcmp => {
                self.kept &= nest > 0;
                self.open.push(Level {
                    nest,
                    divided: divides,
                    left: self.same,
                });
            }
            Op::ElseIcmp | Op::ElseFcmp | Op::WhileIcmp | Op::WhileFcmp => {
                let before = self.open.last().map(|l| l.left);
                // The `if`s that this can leave.
                let mut sum = 0;
                for level in self.open.iter_mut().rev() {
                    if sum < nest {
                        level.divided |= divides;
                        level.left = level.left.and(self.same);
                    }
                    sum += level.nest;
                }
                self.kept &= nest <= sum;
                if matches!(ins.op, Op::ElseIcmp | Op::ElseFcmp)
                    && let Some(last) = self.open.last()
                {
                    // What some of the quad wrote stays out.
                    self.kept &= last.nest == nest;
                    let before = before.unwrap_or_default();
                    self.same = match last.divided {
                        true => before.and(self.same),
                        false => before,
                    };
                }
            }
            Op::PopExec => {
                let mut left = nest;
                while left > 0 && self.kept {
                    let Some(level) = self.open.pop() else {
                        self.kept = false;
                        break;
                    };
                    self.kept = level.nest <= left;
                    self.same = self.same.and(level.left);
                    left = left.saturating_sub(level.nest);
                }
            }
            _ => self.kept = false,
        }
    }

    /// The nests that are open, for a place that is reached twice.
    fn nests(&self) -> Vec<u64> {
        self.open.iter().map(|l| l.nest).collect()
    }

    /// Whether `next`, the end of a pass that began here, is no less than this.
    /// Else take what the two have in common.
    fn holds_for(&mut self, next: &Quad) -> bool {
        let before = self.clone();
        self.kept &= next.kept && self.nests() == next.nests();
        self.same = self.same.and(next.same);
        for (level, end) in self.open.iter_mut().zip(&next.open) {
            level.divided |= end.divided;
            level.left = level.left.and(end.left);
        }
        *self == before
    }
}

/// Whether an operation makes its result from its sources alone.
fn computes(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Ldimm16
            | Ldimm32
            | Iadd
            | Isub
            | Imul
            | Imadd
            | Imsub
            | U8ToF
            | S8ToF
            | FToU16
            | FToS16
            | U16ToF
            | S16ToF
            | FToU32
            | FToS32
            | U32ToF
            | S32ToF
            | Shl
            | Shr
            | Bfi
            | Bfeil
            | Extr
            | Shlhi
            | Shrhi
            | Asr
            | Asrh
            | Ffma
            | Hfma
            | Fadd
            | Fmul
            | Hadd
            | Hmul
            | NotA
            | Mov
            | Not
            | MovA
            | Zero
            | And
            | Andn1
            | Andn2
            | Xor
            | Or
            | Nor
            | Xnor
            | Orn1
            | Orn2
            | Nand
            | One
            | Bitrev
            | Popcnt
            | Ffs
            | Intl
            | Floor
            | Rsqrts
            | Rcp
            | Rsqrt
            | Sinr
            | Sinc
            | Log2
            | Exp2
            | Ceil
            | Trunc
            | Rint
            | Icsel
            | Fcsel
    )
}

/// Whether an instruction writes a uniform register.
pub(super) fn sets_uniform(ins: &Instr) -> bool {
    ins.op == Op::UniformStore || ins.dests.iter().any(|d| d.kind == Kind::Uniform)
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
        self.uniforms |= sets_uniform(ins);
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
        self.list(nodes, Quad::new(self.uniform))
    }

    fn list<'p>(&self, nodes: Vec<Node<'p>>, mut four: Quad) -> Vec<Node<'p>> {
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
                            four.kept &= self.keeps(ins, &four);
                            let whole = four.whole();
                            four.run(ins, whole, self.steady);
                            continue;
                        }
                        let whole = four.whole();
                        four.run(ins, whole, self.steady);
                        if (self.quad)(ins) && !whole {
                            if !made.leaves(ins) {
                                made.end(&mut out);
                            }
                            made.quads.push(ins);
                        }
                        made.push(ins);
                    }
                }
                Node::Flow(ins) => match self.whole(&nodes, at - 1, &mut four) {
                    Some((act, next)) => {
                        instructions(std::slice::from_ref(&act), &mut |i| made.wrote(i));
                        made.acts.push(act);
                        at = next;
                    }
                    None => {
                        made.end(&mut out);
                        out.push(Node::Flow(ins));
                        four.flow(ins);
                    }
                },
                // Made of its own parts below.
                _ => {
                    made.end(&mut out);
                    out.push(Node::Run(Vec::new()));
                    self.through(std::slice::from_ref(node), &mut four, 0);
                }
            }
        }
        made.end(&mut out);
        // The loops and shared functions, in their order, in their places. The
        // threads of a quad can come to them one without the other.
        let own = |nodes| self.list(nodes, Quad::new(false));
        let mut inner = nodes.into_iter().filter_map(|node| match node {
            Node::Loop(body) => Some(Node::Loop(own(body))),
            Node::Shared(mut s) => {
                s.before = s.before.into_iter().map(own).collect();
                s.body = own(s.body);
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

    /// The quad behind `nodes`, which its threads may run one without the other.
    /// `loops` are around `nodes`.
    fn through(&self, nodes: &[Node], four: &mut Quad, loops: usize) {
        for node in nodes {
            if !four.kept {
                return;
            }
            match node {
                Node::Run(run) => {
                    for ins in run {
                        four.kept &= self.keeps(ins, four);
                        four.run(ins, false, self.steady);
                    }
                }
                Node::Flow(ins) => four.flow(ins),
                Node::Loop(body) => {
                    // What holds at the top of each pass, which is less with each
                    // round.
                    for round in 0.. {
                        let mut end = four.clone();
                        self.through(body, &mut end, loops + 1);
                        if four.holds_for(&end) {
                            *four = end;
                            break;
                        }
                        four.kept &= round < MAX_ROUNDS && loops < MAX_LOOPS;
                    }
                }
                Node::Shared(s) => {
                    for before in &s.before {
                        self.through(before, four, loops);
                        self.through(&s.body, four, loops);
                    }
                }
                Node::Skip { .. } | Node::Active(_) => four.kept = false,
            }
        }
    }

    /// Whether the counts of the four threads are behind `ins` what they were to
    /// one another. The programs start with a write of 0, which the count of an
    /// active thread is.
    fn keeps(&self, ins: &Instr, four: &Quad) -> bool {
        match ins.op {
            Op::Ldimm16 | Op::Ldimm32 if ins.immediate("imm") == Some(0) => true,
            Op::Stop => four.whole(),
            // The mark of a call, or of one of no function of the program,
            // which ends the thread.
            Op::CallReg => match ins.modifier(crate::calls::MARK) {
                Some(crate::calls::MARK_CALL) => true,
                Some(_) => four.whole() && four.sources(ins),
                None => false,
            },
            _ => self.stays(ins),
        }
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
    /// where the code between them is not of this form. `four` is the quad
    /// ahead of it, and behind it then.
    fn whole<'p>(
        &self,
        nodes: &[Node<'p>],
        at: usize,
        four: &mut Quad,
    ) -> Option<(Act<'p>, usize)> {
        let (act, next) = self.arms(nodes, at)?;
        let mut behind = four.clone();
        if !self.quads_are_whole(std::slice::from_ref(&act), four.whole(), &mut behind) {
            return None;
        }
        *four = behind;
        Some((act, next))
    }

    /// Whether all four threads or none run each of `acts` that takes its quad.
    /// All or none run `acts` where `whole` is set; `four` is the quad ahead of them, and
    /// then behind.
    fn quads_are_whole(&self, acts: &[Act], whole: bool, four: &mut Quad) -> bool {
        acts.iter().all(|act| match act {
            Act::Run(run) => run.iter().all(|ins| {
                four.run(ins, whole, self.steady);
                whole || !(self.quad)(ins)
            }),
            Act::If { on, then, other } => {
                let ahead = four.clone();
                let whole = whole && ahead.sources(on);
                if !self.quads_are_whole(then, whole, four) {
                    return false;
                }
                // A thread can also run none of the two.
                four.same = four.same.and(ahead.same);
                let Some((on, acts)) = other else {
                    return true;
                };
                let whole = whole && ahead.sources(on);
                let mut second = ahead;
                let done = self.quads_are_whole(acts, whole, &mut second);
                four.same = four.same.and(second.same);
                done
            }
        })
    }

    /// The `if` at `at` as an [`Act`], and the place behind it.
    fn arms<'p>(&self, nodes: &[Node<'p>], at: usize) -> Option<(Act<'p>, usize)> {
        let mut open: Vec<Open> = Vec::new();
        for (n, node) in nodes.iter().enumerate().skip(at) {
            match node {
                Node::Run(run) => {
                    if !run.iter().all(|i| self.stays(i)) {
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
                        self.hoisted = match taken.remove(&std::ptr::from_ref(*ins)) {
                            // All four threads are here.
                            None if needs_derivative(ins) => {
                                Some(self.hoist(ins).map_err(|w| outside(ins, part, w))?)
                            }
                            ahead => ahead,
                        };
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
