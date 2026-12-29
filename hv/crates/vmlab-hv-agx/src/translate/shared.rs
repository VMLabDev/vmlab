//! A function whose code is in the module once (G2120, card #3562).
//!
//! [`crate::calls::place`] puts the code of a function in the place of each
//! of its calls, so every pass of the translation sees a program with no
//! call. The module would have that code as often. The time in which the
//! host's driver builds a pipeline grows with the module: RADV took 14 to
//! 18 s for a fragment shader of macOS 27.3.1 whose main part has 612
//! instructions and calls one function of 5760 four times.
//!
//! So a function with much code that is called more than once becomes a loop
//! ([`Shared`]). Pass `k` runs what the program has between the call before
//! and call `k`, chosen by `k`, and then the function. The count of passes is
//! a constant, the same in each thread, so the threads of a quad and of a
//! group stay together as they do in the code one after the other: a thread
//! that does not make a call goes through the function with its execution flag
//! clear. All that a thread keeps is in variables (the registers, the stack,
//! the flag), so nothing else goes from one pass to the next.
//!
//! The copies of a function must be the same code, and so must be what the
//! translation knows of each of their instructions by its offset
//! ([`super::bindless::Found::alike`]). A constant of the code before a
//! call is known in the function only where it is the same for each call
//! ([`Tx::constant`]). A program that this refuses is translated with every
//! copy, as before.

use super::flow::Node;
use super::*;
use crate::calls::PLACED;

/// The fewest instructions of a function that is shared, and the fewest that
/// a loop over its calls leaves out. A smaller program is built fast enough,
/// and keeps its module.
const MIN_FUNCTION: usize = 256;
const MIN_LEFT_OUT: usize = 1024;
/// The most calls of one loop: each pass compares its count with every call.
const MAX_CALLS: usize = 32;

/// A run of code with several calls of one function.
pub(super) struct Shared<'p> {
    /// The code ahead of each call, from the end of the call before it.
    pub before: Vec<Vec<Node<'p>>>,
    /// The function, as its first copy.
    pub body: Vec<Node<'p>>,
    /// The bytes from the first copy to each other one.
    pub copies: Vec<usize>,
}

/// The code of a function in the place of a call: its first instruction and
/// the one after it, by their index in the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Copy {
    function: u64,
    pub start: usize,
    pub end: usize,
}

/// The functions of a part that may be shared, in the order of the code.
pub(super) fn copies(code: &[Instr]) -> Vec<Copy> {
    copies_from(code, MIN_FUNCTION)
}

/// The placed functions of a part of `least` instructions or more, in the
/// order of the code.
fn copies_from(code: &[Instr], least: usize) -> Vec<Copy> {
    let copy = |(n, ins): (usize, &Instr)| {
        let packed = ins.immediate(PLACED)?;
        let len = (packed & u64::from(u32::MAX)) as usize;
        (len >= least).then_some(Copy {
            function: packed >> 32,
            start: n + 1,
            end: n + 1 + len,
        })
    };
    code.iter().enumerate().filter_map(copy).collect()
}

/// Whether two copies are the same code.
fn same(code: &[Instr], a: Copy, b: Copy) -> bool {
    let (Some(a), Some(b)) = (code.get(a.start..a.end), code.get(b.start..b.end)) else {
        return false;
    };
    let by = b[0].offset - a[0].offset;
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.op == b.op
                && a.offset + by == b.offset
                && a.bytes == b.bytes
                && a.dests == b.dests
                && a.srcs == b.srcs
                && a.imms == b.imms
                && a.mods == b.mods
        })
}

/// The offset that each instruction in a further copy of a function has in the
/// first copy of it, by its own offset (G1613, card #3598).
///
/// The key of a texture at a computed place names its sample by the offset
/// ([`super::computed`]). The probe and the real draw are two translations, and
/// one of them can have a function once where the other has every copy. So a
/// sample of a function has the same name in each copy.
pub(super) fn first_places(code: &[Instr]) -> HashMap<usize, usize> {
    let mut first: HashMap<u64, Copy> = HashMap::new();
    let mut out = HashMap::new();
    for c in copies_from(code, 1) {
        let f = *first.entry(c.function).or_insert(c);
        if f == c || !same(code, f, c) {
            continue;
        }
        // The first copy is before this one, so its own places are known.
        for (a, b) in code[f.start..f.end].iter().zip(&code[c.start..c.end]) {
            let place = out.get(&a.offset).copied().unwrap_or(a.offset);
            out.insert(b.offset, place);
        }
    }
    out
}

/// The calls of the one function in `code[start..end]` whose sharing leaves
/// out the most, where no loop of the program goes over the start or the end
/// of a copy: such a loop holds the calls, and its own body is looked at next.
pub(super) fn choose(
    code: &[Instr],
    (start, end): (usize, usize),
    loops: &[(usize, usize)],
    copies: &[Copy],
    alike: &dyn Fn(std::ops::Range<usize>, usize) -> bool,
) -> Option<Vec<Copy>> {
    let from = copies.partition_point(|c| c.start <= start);
    let here = &copies[from..copies.partition_point(|c| c.start < end).max(from)];
    let mut functions: BTreeMap<u64, Vec<Copy>> = BTreeMap::new();
    for c in here.iter().filter(|c| c.end <= end) {
        functions.entry(c.function).or_default().push(*c);
    }
    let left_out = |of: &Vec<Copy>| (of[0].end - of[0].start) * (of.len() - 1);
    let mut functions: Vec<_> = functions.into_values().collect();
    for of in &mut functions {
        of.truncate(MAX_CALLS);
    }
    functions.retain(|of| left_out(of) >= MIN_LEFT_OUT);
    functions.sort_by_key(|of| std::cmp::Reverse(left_out(of)));
    functions.into_iter().find(|of| {
        let crosses = |cut: usize| {
            loops
                .iter()
                .any(|&(t, j)| t >= start && j < end && t < cut && cut <= j)
        };
        let first = of[0];
        let bytes = code[first.start].offset..code[first.end - 1].offset + 1;
        of.iter().all(|c| {
            !crosses(c.start)
                && !crosses(c.end)
                && same(code, first, *c)
                && alike(
                    bytes.clone(),
                    code[c.start].offset - code[first.start].offset,
                )
        })
    })
}

impl Tx<'_> {
    /// Whether what the translation knows by offset of the main part's
    /// instructions in `bytes` is the same `by` bytes on.
    pub(super) fn copy_alike(&self, bytes: std::ops::Range<usize>, by: usize) -> bool {
        let late = |at: usize| self.ks.late_samples.contains(&(false, at));
        self.found.alike(bytes.clone(), by) && bytes.into_iter().all(|at| late(at) == late(at + by))
    }

    /// Whether the functions of `part` can be shared: a kernel whose threads
    /// save themselves names its loops by their order in the program (#1912),
    /// and a barrier of GD25 comes before one offset.
    pub(super) fn shares(&self, part: &str) -> bool {
        self.share && part == "main" && self.ks.resume.is_none() && self.order.is_empty()
    }

    /// The constant that the operand `o` has at the instruction being
    /// translated: in a shared function the one of every call.
    pub(super) fn constant(&self, o: &Operand) -> Option<u64> {
        let at = |by: usize| {
            self.found
                .constant(o, self.in_preamble, self.current.wrapping_add(by))
        };
        let first = at(0)?;
        self.copies
            .iter()
            .all(|&by| at(by) == Some(first))
            .then_some(first)
    }

    /// The loop over the calls of a shared function.
    pub(super) fn shared(&mut self, s: &Shared, part: &'static str) -> Result<(), TranslateError> {
        let u = u32_type();
        let count = self.m.variable(num::SC_PRIVATE, &u);
        let zero = self.m.constant_u32(0);
        self.m.emit_void(op::STORE, &[count, zero]);
        let [header, start, latch, merge] = std::array::from_fn(|_| self.m.id());
        self.m.emit_void(op::BRANCH, &[header]);
        self.m.label(header);
        self.m.emit_void(op::LOOP_MERGE, &[merge, latch, 0]);
        self.m.emit_void(op::BRANCH, &[start]);
        self.m.label(start);
        // What one pass knows need not be so in the next, and a value of
        // SPIR-V from the code ahead of one call is none in the function.
        self.forget();
        let pass = self.m.emit(op::LOAD, &u, &[count]);
        for (k, before) in s.before.iter().enumerate() {
            let k = self.m.constant_u32(k as u32);
            let this = self.m.emit(op::I_EQUAL, &Type::Bool, &[pass, k]);
            let end = self.when(this);
            self.nodes(before, part)?;
            self.forget();
            self.close(end);
        }
        let around = self.copies.clone();
        let passes = self.noted.passes;
        self.noted.passes = passes.saturating_mul(s.before.len() as u32);
        for by in &s.copies {
            self.copies.push(*by);
            self.copies.extend(around.iter().map(|a| a + by));
        }
        self.nodes(&s.body, part)?;
        self.copies = around;
        self.noted.passes = passes;
        self.forget();
        let one = self.m.constant_u32(1);
        let next = self.m.emit(op::I_ADD, &u, &[pass, one]);
        self.m.emit_void(op::STORE, &[count, next]);
        let calls = self.m.constant_u32(s.before.len() as u32);
        let more = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[next, calls]);
        self.m.emit_void(op::BRANCH, &[latch]);
        self.m.label(latch);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[more, header, merge]);
        self.m.label(merge);
        Ok(())
    }

    fn forget(&mut self) {
        self.known.clear();
        self.counts.clear();
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
