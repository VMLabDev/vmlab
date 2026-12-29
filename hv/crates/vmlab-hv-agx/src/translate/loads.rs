//! The loads of a fragment shader from one structure as one read (card #3687).
//!
//! A program of macOS reads the members of a structure by loads of its own,
//! each at a constant distance from the same base. On its own each load walks
//! the address table (or tests the page that the thread keeps of the base),
//! and has a second form for an address that is not a multiple of four or that
//! is in two pages. In the long programs of macOS 27.3.1 this was a fourth of
//! the work of the host's compiler (G1613).
//!
//! The loads of a run from one base with constant indices are a [`Group`]. The
//! first of them makes the checks for the whole range of the group and reads
//! the words that its members name, and no others. The range is either one
//! page that maps, at an address that is a multiple of four, and then each
//! word is at a constant distance from the first, or each word takes its page
//! by itself: 0 where nothing maps, as for a load alone.
//!
//! A group ends where the values could differ from those of loads one by one:
//! at an instruction that writes a half of the base, and at each instruction
//! that is not known to leave the guest's memory and the order of the threads
//! alone ([`keeps_memory`]). It does not leave its run, so all its members run
//! for the same threads, and a `stop` ends it.
//!
//! A shader with a memory barrier has groups too. The barrier ends them, so no
//! load moves over it, and the reads of a group are `Volatile` as those of a
//! load alone are.

use super::{Stage, Tx, alu::u64_type, vertex::PAGE};
use crate::isa::{Instr, Kind, Op, enum_name};
use crate::spirv::{Id, Type, num, op, u32_type};

/// The most words from the first to the last of a group: they stay in the
/// host's registers from the first load to the last.
const MOST_WORDS: i64 = 32;
/// The most instructions from one member of a group to the next.
const MOST_BETWEEN: usize = 48;

/// Loads of one base that read its bytes from `start` on.
struct Group {
    /// The first byte, a multiple of four, from the base.
    start: i64,
    /// The words from `start` on that a member reads, a bit for each.
    words: u32,
    /// The variable of each word, once the group is read.
    read: Option<Vec<Option<Id>>>,
}

/// The groups of the run being translated.
#[derive(Default)]
pub(super) struct Groups {
    groups: Vec<Group>,
    /// The group of each load that is in one, by its place in the program, and
    /// its first byte from the base.
    members: std::collections::HashMap<*const Instr, (usize, i64)>,
}

/// A group that can still take a load, while the run is read.
struct Open {
    base: (Kind, i64),
    /// The bytes that the loads read, from the base.
    from: i64,
    to: i64,
    last: usize,
    loads: Vec<(*const Instr, i64, i64)>,
}

/// The bytes of one element of the format of the load `ins`, as [`Tx::load`]
/// takes it; `None` for a format that it refuses.
pub(super) fn element_bytes(ins: &Instr) -> Option<u64> {
    let format = enum_name(crate::isa::FORMAT, ins.modifier("format").unwrap_or(0))?;
    match format {
        "i8" => Some(1),
        "i16" => Some(2),
        "i32" => Some(4),
        f if super::TexelFormat::isa_packed(f).is_some() => Some(4),
        f => super::TexelFormat::isa_norm(f).map(|f| u64::from(f.bytes)),
    }
}

/// The bytes that the load `ins` reads, from its base: the first, and the one
/// after the last. `None` where they are not constant.
fn bytes_of(ins: &Instr) -> Option<(i64, i64)> {
    let (base, index) = (ins.srcs[0], ins.srcs[1]);
    let mask = ins.modifier("mask").unwrap_or(0) & 0xf;
    let wide = matches!(base.kind, Kind::Reg | Kind::Uniform) && base.size == 64;
    if !wide || index.kind != Kind::Imm || !(0..=0xffff).contains(&index.value) || mask == 0 {
        return None;
    }
    let size = element_bytes(ins)? as i64;
    let element = index.value * (size << ins.modifier("shift").unwrap_or(0));
    let format = enum_name(crate::isa::FORMAT, ins.modifier("format").unwrap_or(0));
    // Every component of a packed format is of the one element.
    if format.and_then(super::TexelFormat::isa_packed).is_some() {
        return Some((element, element + size));
    }
    let first = i64::from(mask.trailing_zeros());
    let end = i64::from(32 - mask.leading_zeros());
    Some((element + first * size, element + end * size))
}

/// Whether a load behind an instruction of `op` reads what it would read
/// ahead of it. An operation that is not named here ends the groups.
fn keeps_memory(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Ldimm16
            | Ldimm32
            | Mfsr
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
            | Dfdx
            | Dfdy
            | Sinc
            | Log2
            | Exp2
            | Ceil
            | Trunc
            | Rint
            | Icsel
            | Fcsel
            | Wait
            | UniformStore
            | Smpf
            | Smpi
            | Iter
            | Iterproj
            | Ldcf
            | Load
    )
}

/// The groups of `run`: straight code whose instructions all run for the same
/// threads.
fn groups<'a>(run: impl Iterator<Item = &'a Instr>) -> Groups {
    let mut out = Groups::default();
    let mut open: Vec<Open> = Vec::new();
    let mut done: Vec<Open> = Vec::new();
    for (n, ins) in run.enumerate() {
        if !keeps_memory(ins.op) {
            done.append(&mut open);
            continue;
        }
        if ins.op == Op::Load
            && let Some((from, to)) = bytes_of(ins)
        {
            let base = (ins.srcs[0].kind, ins.srcs[0].value);
            let load = (std::ptr::from_ref(ins), from, to);
            let at = open.iter().position(|g| g.base == base);
            let fits = at.is_some_and(|at| {
                let g = &open[at];
                let span = (g.to.max(to) + 3) / 4 - g.from.min(from) / 4;
                span <= MOST_WORDS && n - g.last <= MOST_BETWEEN
            });
            match at {
                Some(at) if fits => {
                    let g = &mut open[at];
                    (g.from, g.to, g.last) = (g.from.min(from), g.to.max(to), n);
                    g.loads.push(load);
                }
                _ => {
                    done.extend(at.map(|at| open.remove(at)));
                    open.push(Open {
                        base,
                        from,
                        to,
                        last: n,
                        loads: vec![load],
                    });
                }
            }
        }
        for d in &ins.dests {
            let written = |g: &Open| {
                let (kind, half) = g.base;
                d.kind == kind && d.halves().any(|h| (half..half + 4).contains(&i64::from(h)))
            };
            while let Some(at) = open.iter().position(&written) {
                done.push(open.remove(at));
            }
        }
    }
    done.append(&mut open);
    for g in done.into_iter().filter(|g| g.loads.len() > 1) {
        let start = g.from / 4 * 4;
        let mut words = 0;
        for &(ins, from, to) in &g.loads {
            for k in (from - start) / 4..(to - start + 3) / 4 {
                words |= 1u32 << k;
            }
            out.members.insert(ins, (out.groups.len(), from));
        }
        out.groups.push(Group {
            start,
            words,
            read: None,
        });
    }
    out
}

impl Tx<'_> {
    /// Find the groups of `run`, the instructions translated next.
    pub(super) fn group_loads<'a>(&mut self, run: impl Iterator<Item = &'a Instr>) {
        self.vs.groups = if self.stage == Stage::Fragment {
            groups(run)
        } else {
            Groups::default()
        };
    }

    /// The words that the load `ins` reads, from the one that holds its first
    /// byte on, and the place of that byte in it; `None` for a load that is in
    /// no group. The first member of a group reads it.
    pub(super) fn grouped(&mut self, ins: &Instr) -> Result<Option<(Vec<Id>, u64)>, String> {
        let Some(&(n, from)) = self.vs.groups.members.get(&std::ptr::from_ref(ins)) else {
            return Ok(None);
        };
        let (_, to) = bytes_of(ins).ok_or("a load of a group")?;
        let g = &self.vs.groups.groups[n];
        let (start, words) = (g.start, g.words);
        if g.read.is_none() {
            let base = self.read_wide(&ins.srcs[0]).ok_or("base")?;
            let from = (ins.srcs[0].kind == Kind::Uniform, ins.srcs[0].value);
            let read = self.read_group(base, start as u64, words, from);
            self.vs.groups.groups[n].read = Some(read);
        }
        let read = self.vs.groups.groups[n].read.clone().ok_or("a group")?;
        let mut span = Vec::new();
        for k in (from - start) / 4..(to - start + 3) / 4 {
            let var = read[k as usize].ok_or("a word of a group")?;
            span.push(self.m.emit(op::LOAD, &u32_type(), &[var]));
        }
        Ok(Some((span, (from % 4) as u64)))
    }

    /// The words `words` from the byte `start` of `base` on, each in a variable.
    fn read_group(
        &mut self,
        base: Id,
        start: u64,
        words: u32,
        from: (bool, i64),
    ) -> Vec<Option<Id>> {
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        let count = 32 - words.leading_zeros();
        let named = |k: u32| words & (1 << k) != 0;
        let out: Vec<Option<Id>> = (0..count)
            .map(|k| named(k).then(|| self.m.variable(num::SC_PRIVATE, &u)))
            .collect();
        let c = self.m.constant_u64(start);
        let start = self.m.emit(op::I_ADD, &w, &[base, c]);
        let start_low = self.m.emit(op::U_CONVERT, &u, &[start]);
        let three = self.m.constant_u32(3);
        let low = self.m.emit(op::BITWISE_AND, &u, &[start_low, three]);
        let not3 = self.m.constant_u64(!3);
        let aligned = self.m.emit(op::BITWISE_AND, &w, &[start, not3]);
        let in_page = self.m.constant_u32(PAGE as u32 - 4);
        let offset = self.m.emit(op::BITWISE_AND, &u, &[start_low, in_page]);
        let (at, maps) = self.base_address(aligned, from);
        // One page that maps holds all of it, at a multiple of four.
        let zero = self.m.constant_u32(0);
        let whole = self.m.emit(op::I_EQUAL, &b, &[low, zero]);
        let last = self.m.constant_u32(PAGE as u32 - 4 * count);
        let same = self.m.emit(op::U_LESS_THAN_EQUAL, &b, &[offset, last]);
        let whole = self.m.emit(op::LOGICAL_AND, &b, &[whole, same]);
        let whole = self.m.emit(op::LOGICAL_AND, &b, &[whole, maps]);
        let [one, each, merge] = [(); 3].map(|()| self.m.id());
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[whole, one, each]);
        self.m.label(one);
        let mut k = 0;
        while k < count {
            let n = (k..count.min(k + 4)).take_while(|k| named(*k)).count() as u32;
            if n == 0 {
                k += 1;
                continue;
            }
            let by = self.m.constant_u64(u64::from(4 * k));
            let from = self.m.emit(op::I_ADD, &w, &[at, by]);
            let t = match n {
                1 => u.clone(),
                n => Type::Vector(Box::new(u.clone()), n),
            };
            let read = self.guest_load(from, &t);
            for i in 0..n {
                let v = match n {
                    1 => read,
                    _ => self.m.emit(op::COMPOSITE_EXTRACT, &u, &[read, i]),
                };
                let var = out[(k + i) as usize].expect("a word of the group");
                self.m.emit_void(op::STORE, &[var, v]);
            }
            k += n;
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(each);
        self.group_by_word(aligned, offset, low, (at, maps), &out);
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        out
    }

    /// The words of a group from the bytes `low` past `aligned`, which is
    /// `offset` in its page; `at` is its device address and whether it maps.
    ///
    /// The group and the word after it are in at most two pages. A word in a
    /// page that does not map is the first of the zero bytes, which are sixteen.
    fn group_by_word(
        &mut self,
        aligned: Id,
        offset: Id,
        low: Id,
        (at, maps): (Id, Id),
        out: &[Option<Id>],
    ) {
        let w = u64_type();
        let u = u32_type();
        let page = self.m.constant_u64(!(PAGE - 1));
        let end = self.m.constant_u64(4 * out.len() as u64);
        let end = self.m.emit(op::I_ADD, &w, &[aligned, end]);
        let end = self.m.emit(op::BITWISE_AND, &w, &[end, page]);
        // The start of the page of the last word.
        let (second, second_maps) = self.device_address(end);
        // Where the first word would be if the second page were behind its page,
        // so that both have the word `k` at `4 * k`.
        let far = self.m.emit(op::U_CONVERT, &w, &[offset]);
        let page = self.m.constant_u64(PAGE);
        let far = self.m.emit(op::I_SUB, &w, &[far, page]);
        let far = self.m.emit(op::I_ADD, &w, &[second, far]);
        let zeros = self.push_word(super::vertex::PUSH_ZERO);
        let word = |tx: &mut Self, k: usize| {
            if k == 0 {
                return tx.guest_load(at, &u);
            }
            let b = Type::Bool;
            let past = tx.m.constant_u32(PAGE as u32 - 4 * k as u32);
            let same = tx.m.emit(op::U_LESS_THAN, &b, &[offset, past]);
            let base = tx.m.emit(op::SELECT, &w, &[same, at, far]);
            let by = tx.m.constant_u64(4 * k as u64);
            let from = tx.m.emit(op::I_ADD, &w, &[base, by]);
            let there = tx.m.emit(op::SELECT, &b, &[same, maps, second_maps]);
            let from = tx.m.emit(op::SELECT, &w, &[there, from, zeros]);
            tx.guest_load(from, &u)
        };
        let mut before = None;
        for (k, var) in out.iter().enumerate() {
            let Some(var) = var else {
                before = None;
                continue;
            };
            let first = match before {
                Some(v) => v,
                None => word(self, k),
            };
            let next = word(self, k + 1);
            let whole = self.funnel(low, first, next);
            self.m.emit_void(op::STORE, &[*var, whole]);
            before = Some(next);
        }
    }
}

#[cfg(test)]
#[path = "loads_tests.rs"]
pub(super) mod tests;
