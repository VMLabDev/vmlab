//! Functions of a shader (card #3483, mark TR): a program that calls is
//! made one with no call before the translation, so that every pass of
//! [`crate::translate`] sees code as it always did. A program with no call
//! is not changed at all.
//!
//! - **A call** (`call`, applegpu's documentation) jumps by a signed offset
//!   and leaves the address after it in `r1`; `ret` jumps to the address in
//!   its register. [`place`] puts the instructions of the function where the
//!   call is, and gives every instruction a new offset, by which the later
//!   passes know it. The threads that do not run the call do not run what
//!   is in its place, as the execution mask of the caller says.
//! - **A call through a register** (`call_reg`) jumps to the address in its
//!   register. The functions it may reach are not in the code: the caller of
//!   [`place`] names them (`chosen`), and the call becomes a chain of `if` and
//!   `else` over their addresses, each with its function in it. The register
//!   says in each thread which one runs, so a function that the guest took
//!   off its list is not called. Two marks stay in the code ([`MARK`]), which
//!   the translation takes: one ahead of the chain, by which the probe form
//!   of a kernel or of a draw's fragment shader tells the device each address
//!   ([`crate::translate`]'s `CALL_KEY`), and one in the last `else`, where a
//!   thread is that calls none of them: it ends, and the job is refused.
//! - **In a fragment shader** (G2210, card #3571) the threads of a quad can
//!   call different functions. Each runs in the place of the call for its own
//!   threads, so a function that ends a thread, stores to the tile or uses the
//!   stack does so for them alone, and what it samples with an implicit level
//!   takes the gradients of the quad, as code under an `if` does. The probe
//!   runs with helper threads, whose atomics do nothing, so each thread also
//!   names the functions of the three others of its quad.
//! - The `jmp_incomplete` right after such a call goes back to it. The chip
//!   calls for the threads of a group that have one address at a time, until
//!   every thread has made its call. One thread makes it once, so that jump is
//!   left out. TR: the one kernel seen has it so, and any other
//!   `jmp_incomplete` is refused.
//! - **The return address** is followed through the function: from `r1`, by
//!   plain moves and by the stack, to the register of its `ret`. A `ret` to
//!   anything else is refused, and so is one that not every thread of the
//!   function reaches. The value that `r1` holds in the translation is the
//!   place after the call in the caller's code, which only a `ret` may use.
//! - **The stack** is one for the caller and what it calls. `stack_adjust`
//!   moves the top, and an access is relative to the top: the functions
//!   of the guest reach their own frame below it, and some of its shaders keep
//!   values above it over a call (TR). The top is known at each instruction,
//!   so each access gets its place from the bottom, and the stack is as long
//!   as the furthest of them.
//! - **The limits** (the guest is hostile): [`MAX_FUNCTIONS`],
//!   [`MAX_DEPTH`], [`MAX_PLACED_BYTES`] and [`MAX_STACK_WORDS`]. A function
//!   that calls itself, also by way of another, is refused: by name where the
//!   call names it, and as an address that is not in the chain where a
//!   register does.
//!
//! An address of code is a 32-bit offset from the USC base, as the word that
//! names a shader is.

use std::collections::{BTreeMap, HashMap};

use crate::isa::{FORMAT, ICOND, Instr, Kind, Op, Operand, enum_name};
use crate::program::selections;

/// The most functions of one program.
pub const MAX_FUNCTIONS: usize = 64;
/// The most calls inside one another.
pub const MAX_DEPTH: usize = 8;
/// The most bytes of code after each function is in the place of its calls.
pub const MAX_PLACED_BYTES: usize = 0x4_0000;
/// The most 32-bit words of the stack of a program that calls.
pub const MAX_STACK_WORDS: i64 = 4096;

/// The register that a call leaves the return address in, its first half.
const LINK: u16 = 2;
/// The immediate of a stack access whose index is a register: the byte of
/// the stack that the index counts from.
pub const STACK_BASE: &str = "stack_base";

/// The modifier of a `call_reg` that [`place`] left as a mark: [`MARK_CALL`]
/// ahead of the functions, [`MARK_NONE`] where a thread calls none of them.
pub const MARK: &str = "mark";
pub const MARK_CALL: u32 = 0;
pub const MARK_NONE: u32 = 1;
/// The immediate of the instruction that [`place`] leaves for a call, right
/// ahead of the function: how many instructions are the function's, and in the
/// high word which function it is, by the order of the first calls.
pub const PLACED: &str = "placed";

/// The immediate of the `if` or `else` that [`place`] leaves for a function
/// called through a register, whose address it compares with: the place of the
/// function among those that the program was made with (G1613).
pub const CALLED: &str = "called";

/// The functions of a program, by their addresses.
pub type Functions = BTreeMap<u32, Vec<Instr>>;

/// Why a program with calls is refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{} at {at:#x}: {why}", op.name())]
pub struct CallError {
    pub op: Op,
    /// The address of the instruction.
    pub at: u32,
    pub why: String,
}

fn refuse(ins: &Instr, base: u32, why: impl Into<String>) -> CallError {
    CallError {
        op: ins.op,
        at: base.wrapping_add(ins.offset as u32),
        why: why.into(),
    }
}

/// Whether `code` calls a function.
pub fn has_calls(code: &[Instr]) -> bool {
    code.iter().any(|i| matches!(i.op, Op::Call | Op::CallReg))
}

/// Whether `code` calls a function through a register.
pub fn by_register(code: &[Instr]) -> bool {
    code.iter().any(|i| i.op == Op::CallReg)
}

/// How many words [`Bindings::call_words`](crate::translate::Bindings) of
/// `code` are: the functions that it was made with, up to the last that a call
/// through a register reaches.
pub fn call_words(code: &[Instr]) -> u32 {
    let called = code.iter().filter_map(|i| i.immediate(CALLED));
    called.max().map_or(0, |n| n as u32 + 1)
}

/// The addresses of those functions, in their order, for the uniform buffer. A
/// function that no call reaches has the address 0, which none compares with.
pub fn call_addresses(code: &[Instr]) -> Vec<u32> {
    let mut out = vec![0; call_words(code) as usize];
    for ins in code {
        if let Some(n) = ins.immediate(CALLED) {
            out[n as usize] = ins.srcs[1].value as u32;
        }
    }
    out
}

/// The most [`load_offsets`] of a program; those after them are constants.
const MAX_LOAD_OFFSETS: usize = 64;

/// The numbers of `code` that only say where in its memory a program loads
/// (G2712, card #3652): each `ldimm` of a register whose next reader, in the
/// same straight line, is a load that takes it as its index. By the offset of
/// the `ldimm`, with the number. The guest makes one long shader with another
/// such number from time to time, and is given one module for all of them.
pub fn load_offsets(code: &[Instr]) -> Vec<(usize, u32)> {
    let index_of_load = |at: usize| {
        let d = &code[at].dests[0];
        let meets =
            |o: &Operand| o.kind == Kind::Reg && o.halves().any(|h| d.halves().any(|x| x == h));
        for ins in &code[at + 1..] {
            if ins.immediate("nest").is_some() || ins.immediate("offset").is_some() {
                return false;
            }
            if ins.srcs.iter().any(meets) {
                let load = ins.op == Op::Load && ins.srcs.len() == 2;
                return load && meets(&ins.srcs[1]) && !meets(&ins.srcs[0]);
            }
            if ins.dests.iter().any(meets) {
                return false;
            }
        }
        false
    };
    let numbers = code.iter().enumerate().filter_map(|(at, ins)| {
        let plain = ins.op == Op::Ldimm32 && !ins.is_ldimm32_with_kill();
        let register = plain && ins.dests[0].kind == Kind::Reg;
        let value = ins.immediate("imm").filter(|_| register)?;
        index_of_load(at).then_some((ins.offset, value as u32))
    });
    numbers.take(MAX_LOAD_OFFSETS).collect()
}

/// The address that the `call` `ins` of code at `base` names.
fn target(ins: &Instr, base: u32) -> Result<u32, CallError> {
    let offset = i64::from(ins.immediate("offset").unwrap_or(0) as u32 as i32);
    u32::try_from(i64::from(base) + ins.offset as i64 + offset)
        .map_err(|_| refuse(ins, base, "an address outside the code of the guest"))
}

/// The addresses that the `call`s of `code`, which is at `base`, name.
pub fn targets(code: &[Instr], base: u32) -> Result<Vec<u32>, CallError> {
    code.iter()
        .filter(|i| i.op == Op::Call)
        .map(|i| target(i, base))
        .collect()
}

/// `main`, which is at `base`, with each function in the place of its calls.
/// A call through a register may reach the functions at `chosen`.
pub fn place(
    main: Vec<Instr>,
    base: u32,
    functions: &Functions,
    chosen: &[u32],
) -> Result<Vec<Instr>, CallError> {
    if !has_calls(&main) {
        return Ok(main);
    }
    let mut p = Placer::new(functions, chosen);
    p.body(&main, base, None)?;
    // The stack is as long as its top was high, or an access above it.
    if let Some(n) = p.adjust {
        p.out[n].srcs[0].value = p.most.max((p.reach + 3) / 4);
    }
    Ok(p.out)
}

/// One half of the return address of a call: the call, and whether it is the
/// high half.
type Link = (usize, bool);

struct Placer<'a> {
    functions: &'a Functions,
    chosen: &'a [u32],
    out: Vec<Instr>,
    /// The offset of the next instruction.
    at: usize,
    /// The bytes of the instructions of the guest that were gone through, once
    /// for each call: also of those that leave nothing in the program.
    walked: usize,
    /// The functions around the one that is placed, and itself.
    inside: Vec<u32>,
    /// The top of the stack and the highest it was, in words.
    top: i64,
    most: i64,
    /// The end of the furthest access from the bottom of the stack, in bytes.
    reach: i64,
    /// The one `stack_adjust` that is kept, which says the stack's length.
    adjust: Option<usize>,
    /// How many selections and loops are open around the next instruction.
    conditions: u32,
    /// The conditions around the body of each call.
    links: Vec<u32>,
    /// The functions placed so far, by their addresses.
    order: HashMap<u32, u64>,
    /// The halves of the registers and of the stack that hold a return
    /// address in every thread that will return to it.
    regs: HashMap<u16, Link>,
    stack: HashMap<i64, Link>,
}

impl<'a> Placer<'a> {
    fn new(functions: &'a Functions, chosen: &'a [u32]) -> Placer<'a> {
        Placer {
            functions,
            chosen,
            out: Vec::new(),
            at: 0,
            walked: 0,
            inside: Vec::new(),
            top: 0,
            most: 0,
            reach: 0,
            adjust: None,
            conditions: 0,
            links: Vec::new(),
            order: HashMap::new(),
            regs: HashMap::new(),
            stack: HashMap::new(),
        }
    }

    fn push(&mut self, mut ins: Instr, from: &Instr, base: u32) -> Result<(), CallError> {
        ins.offset = self.at;
        self.at += ins.len();
        if self.at > MAX_PLACED_BYTES {
            return Err(too_long(from, base));
        }
        self.out.push(ins);
        Ok(())
    }

    /// Place `code`, which is at `base`: the main part, or the function of
    /// the call `link`.
    fn body(&mut self, code: &[Instr], base: u32, link: Option<usize>) -> Result<(), CallError> {
        let (around, top) = (self.conditions, self.top);
        self.walked += code.iter().map(Instr::len).sum::<usize>();
        if self.walked > MAX_PLACED_BYTES
            && let Some(first) = code.first()
        {
            return Err(too_long(first, base));
        }
        // Where the loops start and end, each in order: a guest can have
        // thousands of them.
        let (mut starts, mut ends): (Vec<i64>, Vec<i64>) = code
            .iter()
            .filter(|i| i.op == Op::JmpAny && jump(i) <= i.offset as i64)
            .map(|i| (jump(i), i.offset as i64))
            .unzip();
        starts.sort_unstable();
        ends.sort_unstable();
        // Where each instruction went, and the jumps to set by it.
        let mut placed = HashMap::new();
        let mut jumps = Vec::new();
        let mut open = 0;
        for (n, ins) in code.iter().enumerate() {
            let here = ins.offset as i64;
            placed.insert(here, self.at);
            open = selections(open, ins);
            let looped =
                starts.partition_point(|s| *s <= here) - ends.partition_point(|e| *e < here);
            let inner = open + looped as u32;
            self.conditions = around + inner;
            match ins.op {
                Op::Call => {
                    let to = target(ins, base)?;
                    self.call(ins, base, to)?;
                }
                Op::CallReg => self.call_register(ins, base)?,
                // The way back to the call before it, for the threads of the
                // group that have not made it yet.
                Op::JmpIncomplete
                    if n.checked_sub(1).is_some_and(|p| {
                        code[p].op == Op::CallReg && back(ins) == code[p].offset as i64
                    }) => {}
                Op::Ret => {
                    let Some(link) = link else {
                        return Err(refuse(ins, base, "a return outside a function"));
                    };
                    if inner != 0 || n + 1 != code.len() {
                        return Err(refuse(
                            ins,
                            base,
                            "a return that is not the end of its function",
                        ));
                    }
                    let to = ins.srcs[0];
                    let own = to.kind == Kind::Reg
                        && to.size == 32
                        && [false, true]
                            .iter()
                            .zip(to.halves())
                            .all(|(high, h)| self.regs.get(&h) == Some(&(link, *high)));
                    if !own {
                        return Err(refuse(
                            ins,
                            base,
                            "a return to another address than that after its call",
                        ));
                    }
                    if self.top != top {
                        return Err(refuse(
                            ins,
                            base,
                            "a return with another stack than its caller had",
                        ));
                    }
                }
                Op::StackAdjust => self.adjust(ins, base, inner)?,
                Op::StackLoad | Op::StackStore => {
                    let ins = self.access(ins, base)?;
                    self.follow_stack(&ins);
                    self.push(ins.clone(), &ins, base)?;
                }
                _ => {
                    if matches!(ins.op, Op::JmpAny | Op::JmpNone) {
                        jumps.push((self.out.len(), n));
                    }
                    self.follow(ins);
                    self.push(ins.clone(), ins, base)?;
                }
            }
        }
        let end = code.last().map_or(0, |i| i.offset + i.len());
        placed.insert(end as i64, self.at);
        for (at, n) in jumps {
            let to = placed.get(&jump(&code[n])).ok_or_else(|| {
                refuse(
                    &code[n],
                    base,
                    "a jump out of its function or between instructions",
                )
            })?;
            let offset = *to as i64 - self.out[at].offset as i64;
            for (name, value) in &mut self.out[at].imms {
                if *name == "offset" {
                    *value = u64::from(offset as i32 as u32);
                }
            }
        }
        self.conditions = around;
        Ok(())
    }

    /// The function at `to` in the place of the call `ins`.
    fn call(&mut self, ins: &Instr, base: u32, to: u32) -> Result<(), CallError> {
        let no = |why: String| Err(refuse(ins, base, why));
        if self.inside.contains(&to) {
            return no(format!("the function at {to:#x} calls itself"));
        }
        if self.inside.len() >= MAX_DEPTH {
            return no(format!("more than {MAX_DEPTH} calls inside one another"));
        }
        let functions = self.functions;
        let Some(code) = functions.get(&to) else {
            return no(format!("no function was read at {to:#x}"));
        };
        // Counted from the start of the caller, so that the same code at
        // another address is the same program.
        let back = (ins.offset + ins.len()) as u32;
        let ahead = self.out.len();
        self.push(ldimm32(LINK, back), ins, base)?;
        let first = self.order.len() as u64;
        let function = *self.order.entry(to).or_insert(first);
        let link = self.links.len();
        self.links.push(self.conditions);
        self.forget(LINK..LINK + 2);
        self.regs.insert(LINK, (link, false));
        self.regs.insert(LINK + 1, (link, true));
        self.inside.push(to);
        self.body(code, to, Some(link))?;
        self.inside.pop();
        let placed = (self.out.len() - ahead - 1) as u64;
        self.out[ahead].imms.push((PLACED, function << 32 | placed));
        // The address is of use to nobody after the return.
        self.regs.retain(|_, l| l.0 != link);
        self.stack.retain(|_, l| l.0 != link);
        Ok(())
    }

    /// The functions that the call `ins` through a register may reach, each
    /// where the register holds its address. The nest of the chain is 2, as
    /// an `else` leaves a thread that ran a function at the nest, and wakes
    /// only those at 1.
    fn call_register(&mut self, ins: &Instr, base: u32) -> Result<(), CallError> {
        let register = ins.srcs[0];
        let mark = |mark: u32| Instr {
            mods: vec![(MARK, mark)],
            ..ins.clone()
        };
        self.push(mark(MARK_CALL), ins, base)?;
        self.conditions += 1;
        let mut op = Op::IfIcmp;
        for (n, &to) in self.chosen.iter().enumerate() {
            if self.inside.contains(&to) {
                continue;
            }
            let mut called = select(op, register, to);
            called.imms.push((CALLED, n as u64));
            self.push(called, ins, base)?;
            op = Op::ElseIcmp;
            self.call(ins, base, to)?;
        }
        // The threads that are left: 0 is 0 in each of them.
        self.push(select(op, Operand::immediate(0), 0), ins, base)?;
        self.push(mark(MARK_NONE), ins, base)?;
        self.push(flow(Op::PopExec, Vec::new(), Vec::new()), ins, base)?;
        self.conditions -= 1;
        self.forget(LINK..LINK + 2);
        self.forget([0]);
        Ok(())
    }

    /// A `stack_adjust`: the top moves, and the first of them stays, to say
    /// how long the stack is.
    fn adjust(&mut self, ins: &Instr, base: u32, inner: u32) -> Result<(), CallError> {
        if ins.srcs[0].kind != Kind::Imm || inner != 0 {
            return Err(refuse(
                ins,
                base,
                "a stack whose size is not the same in every thread",
            ));
        }
        self.top += ins.srcs[0].value;
        if !(0..=MAX_STACK_WORDS).contains(&self.top) {
            return Err(refuse(
                ins,
                base,
                format!(
                    "a stack of {} words, outside 0 to {MAX_STACK_WORDS}",
                    self.top
                ),
            ));
        }
        self.most = self.most.max(self.top);
        if self.adjust.is_none() {
            self.adjust = Some(self.out.len());
            self.push(ins.clone(), ins, base)?;
        }
        Ok(())
    }

    /// The stack access `ins` with its index from the bottom of the stack.
    fn access(&mut self, ins: &Instr, base: u32) -> Result<Instr, CallError> {
        let mut out = ins.clone();
        let index = out.srcs.last_mut().expect("the index");
        if index.kind == Kind::Imm {
            index.value += self.top * 4;
            let (first, size) = (index.value, element(ins));
            let mask = ins.modifier("mask").unwrap_or(0);
            let end = first + i64::from(mask.count_ones()) * size;
            if first < 0 || end > MAX_STACK_WORDS * 4 || self.adjust.is_none() {
                return Err(refuse(ins, base, "an access outside the stack"));
            }
            self.reach = self.reach.max(end);
        } else {
            // Only the thread knows the place: it has a frame of the same
            // length above the top. Past the stack it reads 0.
            self.reach = self.reach.max((self.top * 8).min(MAX_STACK_WORDS * 4));
            out.imms.push((STACK_BASE, (self.top * 4) as u64));
        }
        Ok(out)
    }

    /// The return address of `link` is kept by a copy here: every thread
    /// that returns to it makes the copy.
    fn kept(&self, link: Option<&Link>) -> Option<Link> {
        link.copied().filter(|l| self.links[l.0] == self.conditions)
    }

    fn forget(&mut self, halves: impl IntoIterator<Item = u16>) {
        for h in halves {
            self.regs.remove(&h);
        }
    }

    /// What `ins`, which is no stack access, does to the return addresses in
    /// the registers.
    fn follow(&mut self, ins: &Instr) {
        let moved: Vec<(u16, Option<Link>)> = match (ins.op, &ins.dests[..], &ins.srcs[..]) {
            (Op::Mov, [d], [s, ..])
                if d.kind == Kind::Reg && s.kind == Kind::Reg && d.size == s.size =>
            {
                let links = s.halves().map(|h| self.kept(self.regs.get(&h)));
                d.halves().zip(links).collect()
            }
            _ => Vec::new(),
        };
        for d in ins.dests.iter().filter(|d| d.kind == Kind::Reg) {
            self.forget(d.halves());
        }
        for (h, link) in moved {
            if let Some(link) = link {
                self.regs.insert(h, link);
            }
        }
    }

    /// The same of a stack access with its index from the bottom.
    fn follow_stack(&mut self, ins: &Instr) {
        let store = ins.op == Op::StackStore;
        let value = if store { ins.srcs[0] } else { ins.dests[0] };
        let index = *ins.srcs.last().expect("the index");
        let first = (index.kind == Kind::Imm).then_some(index.value);
        let size = element(ins);
        // The halves of the register and of the stack, one to one, where the
        // access copies them as they are.
        let halves: Vec<(u16, i64)> = match first {
            Some(at) if at % 2 == 0 && size >= 2 && i64::from(value.size) == 8 * size => {
                value.halves().zip(at / 2..).collect()
            }
            _ => Vec::new(),
        };
        if !store {
            let links: Vec<(u16, Option<Link>)> = halves
                .iter()
                .map(|(r, s)| (*r, self.kept(self.stack.get(s))))
                .collect();
            self.forget(value.halves());
            for (r, link) in links {
                if let Some(link) = link {
                    self.regs.insert(r, link);
                }
            }
            return;
        }
        match first {
            Some(at) => {
                let end = at + size * i64::from(value.count.max(1));
                self.stack.retain(|h, _| h * 2 + 2 <= at || h * 2 >= end);
            }
            // It may write any place of the stack.
            None => self.stack.clear(),
        }
        for (r, s) in halves {
            if let Some(link) = self.kept(self.regs.get(&r)) {
                self.stack.insert(s, link);
            }
        }
    }
}

/// The place that the jump `ins` names, in the code that holds it.
fn jump(ins: &Instr) -> i64 {
    ins.offset as i64 + i64::from(ins.immediate("offset").unwrap_or(0) as u32 as i32)
}

/// The refusal of a program past [`MAX_PLACED_BYTES`].
fn too_long(ins: &Instr, base: u32) -> CallError {
    refuse(
        ins,
        base,
        format!(
            "more than {MAX_PLACED_BYTES:#x} bytes of code with the functions in the place of their calls"
        ),
    )
}

/// The place that the `jmp_incomplete` `ins` names: a signed byte on.
fn back(ins: &Instr) -> i64 {
    ins.offset as i64 + i64::from(ins.immediate("offset").unwrap_or(0) as u8 as i8)
}

/// The bytes of an element of a stack access; 4 for a format that the
/// translation refuses.
fn element(ins: &Instr) -> i64 {
    match enum_name(FORMAT, ins.modifier("format").unwrap_or(0)) {
        Some("i8" | "u8norm" | "s8norm") => 1,
        Some("i16" | "u16norm" | "s16norm") => 2,
        _ => 4,
    }
}

/// `ldimm` of `value` into the 32-bit register at half `half`.
fn ldimm32(half: u16, value: u32) -> Instr {
    Instr {
        op: Op::Ldimm32,
        offset: 0,
        bytes: vec![0; 6],
        dests: vec![Operand::register32(half)],
        srcs: Vec::new(),
        imms: vec![("imm", u64::from(value))],
        mods: Vec::new(),
    }
}

/// A control flow instruction of the nest 2.
fn flow(op: Op, srcs: Vec<Operand>, mods: Vec<(&'static str, u32)>) -> Instr {
    Instr {
        op,
        offset: 0,
        bytes: vec![0; 6],
        dests: Vec::new(),
        srcs,
        imms: vec![("nest", 2)],
        mods,
    }
}

/// The `if` or `else` `op` for the threads whose `register` holds `value`.
fn select(op: Op, register: Operand, value: u32) -> Instr {
    let equal = ICOND.iter().find(|(_, n)| *n == "ieq").expect("ieq").0;
    let srcs = vec![register, Operand::immediate(value)];
    flow(op, srcs, vec![("cond", equal)])
}

#[cfg(test)]
#[path = "calls_tests.rs"]
mod tests;
