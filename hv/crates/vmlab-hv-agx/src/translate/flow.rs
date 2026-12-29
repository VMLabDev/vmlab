//! Slice 2 of GP-c: control flow, structured.
//!
//! The semantics are those of the execution mask stack of the applegpu
//! documentation (Dougall Johnson, `docs.html`, read for facts under D3),
//! and the forms are those Mesa's compiler writes (`agx_compile.c`,
//! `agx_lower_pseudo.c` at the pin of GW2): `r0l` counts, for each thread,
//! the pops that would make it active again, 0 for an active thread, and the
//! execution flag is "`r0l` is 0", computed only by the control flow
//! instructions:
//!
//! - `if` with nest n: an inactive thread adds n; an active one whose
//!   condition fails becomes 1.
//! - `else`: an active thread becomes n; a thread at 1 is made active when
//!   the condition holds.
//! - `while`: a thread below n becomes 0 when the condition holds, else n.
//! - `pop_exec n`: subtract n, not below 0. `update_exec` (the all-zero
//!   form of `if` that Mesa calls `push_exec 0`) only recomputes the flag,
//!   after a `csel` or `mov` into `r0l` has written a break.
//!
//! Every other instruction runs only while the flag is set, so a run of
//! them between two control flow instructions becomes one selection on the
//! flag. A backward `jmp_any` (Mesa's `jmp_exec_any`) closes a loop whose
//! body starts at its target: SPIR-V runs one thread, so the loop repeats
//! while that thread is active. This is exact for Mesa's loops, where a
//! thread that is inactive at the jump stays inactive until the loop's
//! closing `pop_exec`: the instructions of the body change its counter by
//! as much as they give back. A forward `jmp_none` (`jmp_exec_none`) skips
//! code in which no thread is active, which changes no thread, so it is
//! translated as nothing. Any other jump, a call and a return are refused
//! (GX6).
//!
//! An instruction that needs its quad (`dfdx`, `dfdy`, a sample at an
//! implicit level: GR3) is not left inside the selection on the flag, where
//! the threads of a quad part and SPIR-V leaves a derivative undefined. Its
//! derivatives are taken before the selection, where the whole quad runs,
//! from the registers as they are, and only its writes run under the flag:
//! an inactive thread's registers keep their values, which is what the
//! chip's quad reads too. A loop repeats per thread, so a derivative in a
//! loop is defined where the quad runs the loop the same number of times,
//! as Mesa's loops of a uniform count do.

use super::live::{self, Halves};
use super::shared::{self, Copy, Shared};
use super::*;

/// A part as the tree the translation emits.
pub(super) enum Node<'p> {
    /// Instructions that run while the execution flag is set.
    Run(Vec<&'p Instr>),
    /// A control flow instruction, which runs for every thread.
    Flow(&'p Instr),
    /// A loop: its body, repeated while the thread is active at its end.
    Loop(Vec<Node<'p>>),
    /// The calls of one function, whose code is there once (G2120).
    Shared(Shared<'p>),
    /// Code that does nothing for a thread which is inactive ahead of it: it
    /// runs where the thread is active, or with `quad` one of its quad
    /// ([`super::skip`]).
    Skip { body: Vec<Node<'p>>, quad: bool },
    /// Code of whole `if`s, for a thread that is active ahead of it
    /// ([`super::arms`]).
    Active(super::arms::Active<'p>),
}

/// Whether an instruction changes the flow of control or the counter.
pub(super) fn is_flow(op: Op) -> bool {
    matches!(
        op,
        Op::PopExec
            | Op::IfIcmp
            | Op::ElseIcmp
            | Op::WhileIcmp
            | Op::UpdateExec
            | Op::IfFcmp
            | Op::ElseFcmp
            | Op::WhileFcmp
            | Op::JmpAny
            | Op::JmpNone
    )
}

/// Whether an instruction can change what a load reads. The stack of a thread
/// is no memory that a load finds.
fn changes_memory(ins: &Instr) -> bool {
    matches!(ins.op, Op::Store | Op::Atomic | Op::Imgw | Op::Imgwblk)
}

/// Whether a program has control flow: then every part is structured.
pub(super) fn has_control_flow(program: &Program) -> bool {
    program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .any(|i| is_flow(i.op))
}

/// Whether a program has a loop (#1889): a backward `jmp_any`, the only
/// jump [`structure`] takes as one.
pub(super) fn has_loop(program: &Program) -> bool {
    program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .any(|i| i.op == Op::JmpAny && jump_target(i) < i.offset as i64)
}

/// Whether a part has a loop (#1912).
pub(super) fn part_has_loop(code: &[Instr]) -> bool {
    code.iter()
        .any(|i| i.op == Op::JmpAny && jump_target(i) < i.offset as i64)
}

/// G71 (card #2944): the samples that a thread can reach after it wrote an
/// image, by their part (whether the preamble) and offset.
pub(super) fn late_samples(program: &Program) -> HashSet<(bool, usize)> {
    let preamble = program.preamble.as_deref().unwrap_or_default();
    [(true, preamble), (false, &program.main)]
        .into_iter()
        .flat_map(|(pre, code)| code.iter().map(move |i| (pre, i)))
        .filter(|(pre, i)| i.op == Op::Smpf && image_written_before(program, *pre, i.offset))
        .map(|(pre, i)| (pre, i.offset))
        .collect()
}

/// Whether a thread can write an image before it runs the instruction at
/// `at` of a part: an `imgw` or `imgwblk` is ahead of it in the part, or in
/// a loop that comes back to it, or in a preamble that runs before it.
fn image_written_before(program: &Program, in_preamble: bool, at: usize) -> bool {
    let writes = |i: &Instr| matches!(i.op, Op::Imgw | Op::Imgwblk);
    let preamble = program.preamble.as_deref().unwrap_or_default();
    let code = if in_preamble { preamble } else { &program.main };
    (!in_preamble && preamble.iter().any(writes))
        || code.iter().filter(|i| writes(i)).any(|w| {
            w.offset < at
                || code.iter().any(|j| {
                    j.op == Op::JmpAny && j.offset > w.offset && jump_target(j) <= at as i64
                })
        })
}

pub(super) fn jump_target(ins: &Instr) -> i64 {
    ins.offset as i64 + i64::from(ins.immediate("offset").unwrap_or(0) as u32 as i32)
}

/// The tree of a part: its loops from the backward jumps, checked to nest.
pub(super) fn structure<'p>(
    code: &'p [Instr],
    part: &'static str,
) -> Result<Vec<Node<'p>>, TranslateError> {
    structure_shared(code, part, &[], &|_, _| false)
}

/// The same tree, in which the calls of a function become one node where that
/// leaves out enough code ([`shared`]). `alike` says whether the instructions
/// in a range of bytes are the same to the translation so many bytes on.
pub(super) fn structure_shared<'p>(
    code: &'p [Instr],
    part: &'static str,
    copies: &[Copy],
    alike: &dyn Fn(std::ops::Range<usize>, usize) -> bool,
) -> Result<Vec<Node<'p>>, TranslateError> {
    let end = code.last().map(|i| i.offset + i.len()).unwrap_or(0);
    let index: HashMap<usize, usize> = code
        .iter()
        .enumerate()
        .map(|(n, i)| (i.offset, n))
        .collect();
    let mut loops = Vec::new();
    for (j, ins) in code.iter().enumerate() {
        let target = jump_target(ins);
        match ins.op {
            Op::JmpAny => {
                if target >= ins.offset as i64 {
                    return Err(outside(ins, part, "a forward jmp_any (GX6)"));
                }
                let t = usize::try_from(target)
                    .ok()
                    .and_then(|t| index.get(&t))
                    .ok_or_else(|| outside(ins, part, "a jump between instructions"))?;
                loops.push((*t, j));
            }
            Op::JmpNone => {
                let lands = usize::try_from(target)
                    .ok()
                    .is_some_and(|t| t == end || index.contains_key(&t));
                if target <= ins.offset as i64 || !lands {
                    return Err(outside(ins, part, "a jmp_none that is not forward (GX6)"));
                }
            }
            _ => {}
        }
    }
    for &(t, j) in &loops {
        for &(t2, j2) in &loops {
            if t < t2 && t2 <= j && j2 > j {
                return Err(outside(&code[j], part, "loops that cross (GX6)"));
            }
        }
    }
    let tree = Tree {
        code,
        loops: &loops,
        copies,
        alike,
    };
    Ok(tree.build(0, code.len()))
}

/// What the tree of a part is made of.
struct Tree<'p, 'a> {
    code: &'p [Instr],
    /// The first and the last instruction of each loop.
    loops: &'a [(usize, usize)],
    copies: &'a [Copy],
    alike: &'a dyn Fn(std::ops::Range<usize>, usize) -> bool,
}

impl<'p> Tree<'p, '_> {
    fn build(&self, start: usize, end: usize) -> Vec<Node<'p>> {
        let calls = shared::choose(self.code, (start, end), self.loops, self.copies, self.alike);
        let Some(calls) = calls else {
            return self.plain(start, end);
        };
        let first = calls[0];
        let mut at = start;
        let mut before = Vec::with_capacity(calls.len());
        for c in &calls {
            before.push(self.build(at, c.start));
            at = c.end;
        }
        let from = self.code[first.start].offset;
        let mut out = vec![Node::Shared(Shared {
            before,
            body: self.build(first.start, first.end),
            copies: calls[1..]
                .iter()
                .map(|c| self.code[c.start].offset - from)
                .collect(),
        })];
        out.extend(self.build(at, end));
        out
    }

    /// The tree of code with no shared function outside its loops.
    fn plain(&self, start: usize, end: usize) -> Vec<Node<'p>> {
        let mut out = Vec::new();
        let mut run = Vec::new();
        let mut i = start;
        while i < end {
            // The outermost loop that starts here and ends inside this range.
            let outer = self
                .loops
                .iter()
                .filter(|(t, j)| *t == i && *j < end)
                .max_by_key(|(_, j)| *j);
            if let Some(&(_, j)) = outer {
                if !run.is_empty() {
                    out.push(Node::Run(std::mem::take(&mut run)));
                }
                out.push(Node::Loop(self.build(i, j)));
                i = j + 1;
                continue;
            }
            let ins = &self.code[i];
            if ins.op == Op::JmpNone {
                // Skips only code where no thread is active: nothing.
            } else if is_flow(ins.op) {
                if !run.is_empty() {
                    out.push(Node::Run(std::mem::take(&mut run)));
                }
                out.push(Node::Flow(ins));
            } else {
                run.push(ins);
            }
            i += 1;
        }
        if !run.is_empty() {
            out.push(Node::Run(run));
        }
        out
    }
}

/// The steps of a load, store, atomic or sample in a pass through a loop
/// (#1882): such an access reads the address table and memory, where any
/// other instruction counts one.
pub const MEMORY_STEPS: u64 = 32;

/// The steps one pass through a loop's body counts (#1882): its
/// instructions outside the loops it holds, at least one; each loop inside
/// counts its own passes.
pub(super) fn steps(body: &[Node]) -> u64 {
    let weight = |i: &Instr| match i.op {
        Op::Load | Op::Store | Op::Atomic | Op::Smpf | Op::Smpi => MEMORY_STEPS,
        _ => 1,
    };
    let n: u64 = body
        .iter()
        .map(|n| match n {
            Node::Run(run) => run.iter().map(|&i| weight(i)).sum(),
            Node::Flow(_) => 1,
            Node::Loop(_) => 0,
            Node::Skip { body, .. } => steps(body),
            Node::Active(a) => {
                let mut n = 0;
                super::arms::instructions(&a.acts, &mut |i| n += weight(i));
                n
            }
            Node::Shared(s) => {
                let before: u64 = s.before.iter().map(|b| steps(b)).sum();
                before + steps(&s.body) * s.before.len() as u64
            }
        })
        .sum();
    n.max(1)
}

/// Whether a tree holds, at any depth, an exchange of GD13 or a thread
/// group barrier.
fn holds_exchange(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Run(run) => run
            .iter()
            .any(|i| i.op == Op::Barrier || subgroup::is_exchange(i)),
        Node::Flow(_) | Node::Active(_) => false,
        Node::Loop(body) | Node::Skip { body, .. } => holds_exchange(body),
        Node::Shared(s) => holds_exchange(&s.body) || s.before.iter().any(|b| holds_exchange(b)),
    })
}

impl Tx<'_> {
    /// A part with control flow: the flag starts set and `r0l` at 0, then
    /// the tree.
    ///
    /// GZ32k (#2164): `r0l` is set here, as Mesa's `begin_cf` sets it
    /// before a program's first control flow (`agx_compile.c`,
    /// `emit_first_cf`). The register file is a `Private` array with no
    /// initializer, whose elements SPIR-V leaves undefined until a store.
    /// A program that reads `r0l` before writing it, as the loops of the
    /// device tests do, then read whatever RADV's compiler left in its
    /// place: in most renders of a fragment shader whose loop holds a live
    /// load it was not 0, so the loop's `while` left the thread inactive,
    /// the loop ended at once, and the thread wrote no colour and set no
    /// status word (L5 of GZ32j). The flag set means `r0l` is 0, so the
    /// two now start in agreement.
    pub(super) fn structured(
        &mut self,
        code: &[Instr],
        part: &'static str,
    ) -> Result<(), TranslateError> {
        let exec = self.exec.expect("a structured part has the flag");
        let set = self.m.constant_bool(true);
        self.m.emit_void(op::STORE, &[exec, set]);
        let r0l = self.m.constant_u16(0);
        self.store_half(true, 0, r0l);
        let copies = if self.shares(part) {
            shared::copies(code)
        } else {
            Vec::new()
        };
        let nodes = structure_shared(code, part, &copies, &|bytes, by| self.copy_alike(bytes, by))?;
        let nodes = if self.skip {
            let names = self.names_calls || self.call_check;
            let marks = |i: &Instr| i.modifier(crate::calls::MARK).is_some();
            // A sparse sample writes the residency code to a register that its
            // operands do not name.
            let sparse = |i: &Instr| i.modifier("sparse").is_some_and(|s| s != 0);
            let nodes = super::arms::Arms {
                quad: &needs_derivative,
                flat: &|i| marks(i) || sparse(i),
                steady: !code.iter().any(changes_memory),
                uniform: !code.iter().any(super::arms::sets_uniform),
            }
            .part(nodes);
            skip::Skips {
                quad: &|i| needs_derivative(i) || (names && marks(i)),
                quads: self.bindings.quads,
            }
            .part(nodes)
        } else {
            nodes
        };
        self.known.clear();
        self.ifs = Some(0);
        self.counts.clear();
        self.part_end = code.last().map(|i| i.offset);
        if part == "main" && self.ks.resume.is_some() {
            self.ks.live = live::at_loops(&nodes);
        }
        self.nodes(&nodes, part)
    }

    pub(super) fn nodes(
        &mut self,
        nodes: &[Node],
        part: &'static str,
    ) -> Result<(), TranslateError> {
        let exec = self.exec.expect("a structured part has the flag");
        // #1912: the main part of a kernel whose threads save themselves.
        let saves = part == "main" && self.ks.resume.is_some();
        for node in nodes {
            // #1912: a thread on its way to the loop it saved itself in
            // runs no node that is not a loop.
            let skip = match node {
                Node::Loop(_) => None,
                _ if saves => self.unless_resuming(),
                _ => None,
            };
            match node {
                Node::Shared(s) => self.shared(s, part)?,
                Node::Skip { body, quad } => self.skip(body, *quad, part)?,
                Node::Active(code) => self.active_code(code, part)?,
                Node::Run(run) => {
                    // An instruction that needs its quad takes it here,
                    // outside the selection, and runs under the flag with
                    // what it took. The flag is the same for every piece
                    // of the run, so what one piece knows the next does.
                    self.group_loads(run.iter().copied());
                    let mut piece: Vec<&Instr> = Vec::new();
                    for ins in run {
                        // GD25: a barrier for the order of a SIMD group,
                        // outside the selection; the access then runs in
                        // the next piece (GZ17d).
                        if self.order.before(part == "preamble", ins) {
                            self.guarded(&std::mem::take(&mut piece), part)?;
                            self.barrier().map_err(|w| outside(ins, part, w))?;
                        }
                        // GD13, GR10: an exchange and a thread group
                        // barrier need every thread of the group, so they
                        // run outside the selection; only the exchange's
                        // write runs under the flag.
                        if self.stage == Stage::Kernel && subgroup::is_exchange(ins) {
                            self.guarded(&std::mem::take(&mut piece), part)?;
                            let v = self.exchange(ins).map_err(|w| outside(ins, part, w))?;
                            self.hoisted = Some(Hoisted::Value(v));
                            self.guarded(&[ins], part)?;
                            self.hoisted = None;
                            continue;
                        }
                        if self.stage == Stage::Kernel && ins.op == Op::Barrier {
                            self.guarded(&std::mem::take(&mut piece), part)?;
                            self.barrier().map_err(|w| outside(ins, part, w))?;
                            continue;
                        }
                        // Card #3641: the group writes a block together,
                        // behind the selection of the thread that asks.
                        if ins.op == Op::Imgwblk && self.writes_together() {
                            self.guarded(&std::mem::take(&mut piece), part)?;
                            self.write_together(
                                |tx| tx.guarded(&[ins], part),
                                |w| outside(ins, part, w),
                            )?;
                            continue;
                        }
                        // G2210: the probe of a draw also names what the
                        // quad's other threads call, and its real form
                        // checks it, outside the selection.
                        if self.names_neighbours(ins) {
                            self.guarded(&std::mem::take(&mut piece), part)?;
                            self.neighbour_calls(ins)
                                .map_err(|w| outside(ins, part, w))?;
                        }
                        // GZ16b: a `stop` clears the flag, which the rest of
                        // the run must read again.
                        if ins.op == Op::Stop {
                            piece.push(ins);
                            self.guarded(&std::mem::take(&mut piece), part)?;
                            continue;
                        }
                        // GZ18c: outside a fragment program there is no
                        // quad to take derivatives in; the instruction
                        // itself refuses an implicit level it cannot take.
                        if !needs_derivative(ins) || self.stage != Stage::Fragment {
                            piece.push(ins);
                            continue;
                        }
                        self.guarded(&std::mem::take(&mut piece), part)?;
                        let taken = self.hoist(ins).map_err(|w| outside(ins, part, w))?;
                        self.hoisted = Some(taken);
                        self.guarded(&[ins], part)?;
                        self.hoisted = None;
                    }
                    self.guarded(&piece, part)?;
                    let counter = |d: &Operand| d.kind == Kind::Reg && d.halves().any(|h| h == 0);
                    // A `stop`, and a call of no function of the program, end
                    // the thread by its counter.
                    let ends = |i: &Instr| matches!(i.op, Op::Stop | Op::CallReg);
                    let writes = |i: &&Instr| ends(i) || i.dests.iter().any(counter);
                    if run.iter().any(writes) {
                        self.counts.clear();
                    }
                    // A value written under the flag is not known after it,
                    // unless every thread that runs on ran it (GZ28): Mesa's
                    // copy kernel sets the tile offset of its `imgwblk`
                    // before the `if`s around both.
                    if self.loops > 0 || self.ifs != Some(0) {
                        for ins in run {
                            for d in ins.dests.iter().filter(|d| d.kind == Kind::Reg) {
                                for h in d.halves() {
                                    self.known.remove(&h);
                                }
                            }
                        }
                    }
                }
                Node::Flow(ins) => {
                    self.flow(ins).map_err(|w| outside(ins, part, w))?;
                    // G519 (card #3046): a thread that runs after it has the
                    // count 0 (see the top of this file). The Metal compiler
                    // of the guest takes `r0l` as the tile offset 0 of an
                    // `imgwblk` inside an `if`.
                    self.known.insert(0, 0);
                    let nest = ins.immediate("nest");
                    self.ifs = match (ins.op, self.ifs, nest) {
                        (Op::IfIcmp | Op::IfFcmp, Some(n), Some(1)) => Some(n + 1),
                        (Op::ElseIcmp | Op::ElseFcmp, Some(n), Some(1)) if n > 0 => Some(n),
                        (Op::PopExec, Some(n), Some(k)) if k <= u64::from(n) => Some(n - k as u32),
                        _ => None,
                    };
                }
                Node::Loop(body) => {
                    // #1912: the loop's order in the main part, and the
                    // selection that enters it on the way to a saved
                    // thread's loop.
                    let index = saves.then(|| {
                        let k = self.ks.next_loop;
                        self.ks.next_loop += 1;
                        k
                    });
                    let entered =
                        index.and_then(|k| self.enter_on_way(k, k + resume::count_loops(body)));
                    let header = self.m.id();
                    let start = self.m.id();
                    let latch = self.m.id();
                    let merge = self.m.id();
                    self.m.emit_void(op::BRANCH, &[header]);
                    self.m.label(header);
                    self.m.emit_void(op::LOOP_MERGE, &[merge, latch, 0]);
                    self.m.emit_void(op::BRANCH, &[start]);
                    self.m.label(start);
                    if let Some(k) = index {
                        self.resume_at(k);
                    }
                    // What the body writes is not known at its top.
                    self.known.clear();
                    self.counts.clear();
                    self.loops += 1;
                    let body_done = self.nodes(body, part);
                    self.loops -= 1;
                    body_done?;
                    // #1882: a kernel's thread counts its steps against the
                    // bound of a submission; #1889: so does a draw's.
                    if self.stage == Stage::Kernel || self.draw_steps {
                        self.count_steps(steps(body), index);
                    }
                    self.m.emit_void(op::BRANCH, &[latch]);
                    self.m.label(latch);
                    // GR10: a loop around an exchange or a barrier repeats
                    // while any thread of the group is active, so that
                    // every thread reaches each of its exchanges. So does
                    // a loop around a barrier of GD25 (GZ17d).
                    let group = holds_exchange(body) || self.order.holds(part == "preamble", body);
                    let active = if self.stage == Stage::Kernel && group {
                        self.group_any()
                    } else {
                        self.m.emit(op::LOAD, &Type::Bool, &[exec])
                    };
                    self.m
                        .emit_void(op::BRANCH_CONDITIONAL, &[active, header, merge]);
                    self.m.label(merge);
                    self.end_unless(entered);
                    self.known.clear();
                    self.counts.clear();
                }
            }
            self.end_unless(skip);
        }
        Ok(())
    }

    /// Instructions under a selection on the execution flag.
    fn guarded(&mut self, run: &[&Instr], part: &'static str) -> Result<(), TranslateError> {
        if run.is_empty() {
            return Ok(());
        }
        let exec = self.exec.expect("a structured part has the flag");
        let active = self.m.emit(op::LOAD, &Type::Bool, &[exec]);
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[active, then, merge]);
        self.m.label(then);
        for ins in run {
            self.ks.loaded = Halves::default();
            self.ks.stored = Halves::default();
            let from = self.m.block();
            self.instr(ins, part)?;
            self.settle(from);
            if self.ks.resume.is_some() {
                live::checked(ins, self.ks.loaded, self.ks.stored)
                    .map_err(|w| outside(ins, part, w))?;
            }
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        Ok(())
    }

    /// The condition of an `if`, `else` or `while`.
    pub(super) fn condition(&mut self, ins: &Instr) -> Result<Id, String> {
        let cond = ins.modifier("cond").unwrap_or(0);
        match ins.op {
            Op::IfIcmp | Op::ElseIcmp | Op::WhileIcmp => {
                // G1613: the address of a function called through a register.
                if let (Some((first, _)), Some(n)) =
                    (self.iface.call_words, ins.immediate(crate::calls::CALLED))
                {
                    let to = self.read(&ins.srcs[0], 0, false).ok_or("register")?;
                    let word = self.m.constant_u32(first + n as u32);
                    let address = self.ubo_word(word);
                    return Ok(self.m.emit(op::I_EQUAL, &Type::Bool, &[to, address]));
                }
                self.icmp(cond, &ins.srcs[0], &ins.srcs[1])
            }
            _ => {
                let a = self.read_float(&ins.srcs[0]).ok_or("first source")?;
                let b = self.read_float(&ins.srcs[1]).ok_or("second source")?;
                self.fcmp(cond, a, b)
            }
        }
    }

    /// The value of `r0l` after `ins`, when it is the one from before an
    /// `if` (card #3180): a `pop_exec` that takes back what the `if`s since
    /// then added gives each thread the count it had, whether the thread was
    /// active, failed the condition or was inactive already.
    ///
    /// The value is the same as the one the `pop_exec` computes. But a
    /// compiler of the host sees that only one `if` at a time: RADV went
    /// through its whole optimisation loop once for each `if` of a part, a
    /// time that grows with the square of their count.
    fn count_back(&mut self, ins: &Instr, before: Id) -> Option<Id> {
        // #1912: in a module with a way back a node is in a selection of its
        // own, and a value of one is not defined in the next.
        if self.ks.resume.is_some_and(|r| r.way.is_some()) {
            return None;
        }
        let nest = ins.immediate("nest").unwrap_or(0) as u32;
        match ins.op {
            Op::IfIcmp | Op::IfFcmp if nest > 0 => self.counts.push((before, nest)),
            Op::ElseIcmp | Op::ElseFcmp if self.counts.last().is_some_and(|c| c.1 == nest) => {}
            Op::PopExec => {
                let mut left = nest;
                let mut value = None;
                while left > 0
                    && let Some((v, n)) = self.counts.pop()
                {
                    if n > left {
                        break;
                    }
                    left -= n;
                    value = Some(v);
                }
                if left == 0 {
                    return value;
                }
                self.counts.clear();
            }
            _ => self.counts.clear(),
        }
        None
    }

    /// One control flow instruction: the new `r0l` and the flag.
    fn flow(&mut self, ins: &Instr) -> Result<(), String> {
        let exec = self.exec.expect("a structured part has the flag");
        let u = u32_type();
        let half = self.load_half(true, 0);
        let back = self.count_back(ins, half);
        let v = self.m.emit(op::U_CONVERT, &u, &[half]);
        let n = self
            .m
            .constant_u32(ins.immediate("nest").unwrap_or(0) as u32);
        let zero = self.m.constant_u32(0);
        let one = self.m.constant_u32(1);
        let new = match ins.op {
            Op::PopExec if let Some(back) = back => self.m.emit(op::U_CONVERT, &u, &[back]),
            Op::PopExec => {
                let ge = self.m.emit(op::U_GREATER_THAN_EQUAL, &Type::Bool, &[v, n]);
                let sub = self.m.emit(op::I_SUB, &u, &[v, n]);
                self.m.emit(op::SELECT, &u, &[ge, sub, zero])
            }
            Op::IfIcmp | Op::IfFcmp => {
                let c = self.condition(ins)?;
                let inactive = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[v, zero]);
                let add = self.m.emit(op::I_ADD, &u, &[v, n]);
                let active = self.m.emit(op::SELECT, &u, &[c, v, one]);
                self.m.emit(op::SELECT, &u, &[inactive, add, active])
            }
            Op::ElseIcmp | Op::ElseFcmp => {
                let c = self.condition(ins)?;
                let active = self.m.emit(op::I_EQUAL, &Type::Bool, &[v, zero]);
                let at_one = self.m.emit(op::I_EQUAL, &Type::Bool, &[v, one]);
                let wake = self.m.emit(op::SELECT, &u, &[c, zero, one]);
                let rest = self.m.emit(op::SELECT, &u, &[at_one, wake, v]);
                self.m.emit(op::SELECT, &u, &[active, n, rest])
            }
            Op::WhileIcmp | Op::WhileFcmp => {
                let c = self.condition(ins)?;
                let below = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[v, n]);
                let set = self.m.emit(op::SELECT, &u, &[c, zero, n]);
                self.m.emit(op::SELECT, &u, &[below, set, v])
            }
            Op::UpdateExec => v,
            _ => return Err("not a control flow instruction of slice 2".into()),
        };
        let h = self.m.emit(op::U_CONVERT, &u16_type(), &[new]);
        self.store_half(true, 0, h);
        let h32 = self.m.emit(op::U_CONVERT, &u, &[h]);
        let active = self.m.emit(op::I_EQUAL, &Type::Bool, &[h32, zero]);
        self.m.emit_void(op::STORE, &[exec, active]);
        Ok(())
    }
}
