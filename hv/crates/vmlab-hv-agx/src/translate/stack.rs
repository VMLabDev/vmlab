//! GZ28f (S6 of `GZ28-REPORT.md`): the thread's stack, as Mesa's compiler
//! writes it (`agx_lower_spill.c`, `agx_compile.c`, `agx_pack.c`, read for
//! facts under D3).
//!
//! - **The stack** is one `Private` array of 16-bit halves, each in a word
//!   of 32 bits, of each invocation, so no thread sees another's, as the register file is
//!   (`mod.rs`). Mesa's compiler puts one
//!   `stack_adjust` of the stack's size in 32-bit words at the start of a
//!   part that spills or keeps an indexed temporary, and a second one with
//!   the size negated at the end of a fragment program it runs once for
//!   each sample. The array is as long as the largest size either part
//!   asks for, and `stack_adjust` itself is no host code. A stack access in
//!   a program with no `stack_adjust` is refused by name.
//! - **`stack_store` and `stack_load`** address the stack by a byte offset:
//!   an immediate (the spills of `agx_lower_spill`) or a 32-bit register
//!   (an indexed temporary, `load_scratch` and `store_scratch`). A shift
//!   of the index, which Mesa's compiler never writes, is refused. Each
//!   component of the mask is the next element of the format, `i8`, `i16`
//!   or `i32`, as in local memory (`memory.rs`). An element of two or four
//!   bytes is one or two whole halves, so it is stored without reading the
//!   stack; an element of one byte changes only its byte of the half. The
//!   halves of an element of two or four bytes are those of its byte offset
//!   with the low bit cleared, which Mesa's compiler always aligns. An
//!   element past the array reads 0 and is not written.
//! - **The normalised formats** `u8norm`, `s8norm`, `u16norm` and `s16norm`
//!   (G42 of `MS7-REPORT.md`, TR) convert as in device memory, by the same
//!   code ([`TexelFormat::isa_norm`]): each component is an element of 1 or
//!   2 bytes, and the register a float of 32 or 16 bits. A load divides by
//!   the largest value; a store clamps, multiplies and rounds to the
//!   nearest, ties to even. That a stack access converts so is inferred:
//!   `applegpu` gives the rule for `device_load` only, and its
//!   `stack_store` and `stack_load` share the format field with no
//!   semantics; Mesa's compiler writes no converting format on the stack.
//!   `f16`, `srgba8` and the packed formats stay refused by name.
//! - A kernel with a stack does not save itself past its budget of steps
//!   (#1912, `resume.rs`): the record holds the registers, not the stack.

use super::{TexelFormat, Tx};
use crate::isa::{FORMAT, Instr, Kind, Op, Operand, enum_name};
use crate::program::Program;
use crate::spirv::{Id, Type, num, op, u32_type};

/// The words of the stack that `program` asks for: the largest size of a
/// `stack_adjust` of either part, 0 where it has none.
pub(super) fn stack_words(program: &Program) -> u32 {
    program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .filter(|i| i.op == Op::StackAdjust)
        .filter_map(|i| i.srcs.first())
        .filter(|o| o.kind == Kind::Imm && o.value > 0)
        .map(|o| o.value as u32)
        .max()
        .unwrap_or(0)
}

impl Tx<'_> {
    fn stack_var(&mut self) -> Result<Id, String> {
        if let Some(v) = self.stack {
            return Ok(v);
        }
        if self.stack_words == 0 {
            return Err("a stack access in a program with no stack_adjust".into());
        }
        // G2120: a word for each half, as RADV writes an access at an
        // index of the thread as a tree of `if`s over an array of less than
        // 256 bytes, and puts a longer one into memory. Only the low 16 bits
        // of a word are the half: the others have no value of their own, and
        // are undefined before a store, so a load leaves them out.
        let v = self.m.variable(
            num::SC_PRIVATE,
            &Type::Array(Box::new(u32_type()), 2 * self.stack_words),
        );
        self.stack = Some(v);
        Ok(v)
    }

    /// The byte offset of a stack access.
    fn stack_address(&mut self, ins: &Instr, index: &Operand) -> Result<Id, String> {
        if ins.modifier("shift").unwrap_or(0) != 0 {
            return Err("a shifted stack index, which Mesa's compiler never writes".into());
        }
        match index.kind {
            // A negative offset is past the array.
            Kind::Imm => Ok(self.m.constant_u32(index.value as u32)),
            Kind::Reg if index.size == 32 => {
                let at = self.read(index, 0, false).ok_or("index")?;
                // Card #3483: in a program with functions the index counts
                // from the top of the stack where the access is.
                Ok(match ins.immediate(crate::calls::STACK_BASE) {
                    Some(base) => {
                        let base = self.m.constant_u32(base as u32);
                        self.m.emit(op::I_ADD, &u32_type(), &[at, base])
                    }
                    None => at,
                })
            }
            _ => Err("the stack index is not an immediate or a 32-bit register".into()),
        }
    }

    /// The half of the stack at half index `half`, and whether the halves
    /// up to `last` (`half` plus 0 or 1) are inside the array: a pointer to
    /// it, to half 0 when they are not.
    fn stack_half(&mut self, half: Id, last: u32) -> Result<(Id, Id), String> {
        let u = u32_type();
        let var = self.stack_var()?;
        let end = match last {
            0 => half,
            n => {
                let n = self.m.constant_u32(n);
                self.m.emit(op::I_ADD, &u, &[half, n])
            }
        };
        let halves = self.m.constant_u32(2 * self.stack_words);
        let inside = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[end, halves]);
        let zero = self.m.constant_u32(0);
        let at = self.m.emit(op::SELECT, &u, &[inside, half, zero]);
        let ptr = self.half_at(var, at);
        Ok((inside, ptr))
    }

    fn half_at(&mut self, var: Id, half: Id) -> Id {
        self.m.emit(
            op::ACCESS_CHAIN,
            &Type::Pointer(num::SC_PRIVATE, Box::new(u32_type())),
            &[var, half],
        )
    }

    /// The half index of byte offset `at`, and the bit offset of its byte
    /// in the half.
    fn stack_split(&mut self, at: Id) -> (Id, Id) {
        let u = u32_type();
        let one = self.m.constant_u32(1);
        let half = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[at, one]);
        let odd = self.m.emit(op::BITWISE_AND, &u, &[at, one]);
        let three = self.m.constant_u32(3);
        let shift = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[odd, three]);
        (half, shift)
    }

    /// The bytes of an element of a stack access, and its format where it
    /// is a normalised one, which converts.
    fn stack_element(ins: &Instr) -> Result<(u32, Option<TexelFormat>), String> {
        let name = enum_name(FORMAT, ins.modifier("format").unwrap_or(0));
        match name.and_then(TexelFormat::isa_norm) {
            Some(f) => Ok((f.bytes, Some(f))),
            None => Ok((Self::local_size(ins)?, None)),
        }
    }

    /// The element of `size` bytes at byte `at` of the stack, zero past its
    /// end.
    fn stack_get(&mut self, at: Id, size: u32) -> Result<Id, String> {
        let u = u32_type();
        let half_mask = self.m.constant_u32(0xffff);
        let (half, shift) = self.stack_split(at);
        let (inside, ptr) = self.stack_half(half, u32::from(size == 4))?;
        let lo = self.m.emit(op::LOAD, &u, &[ptr]);
        let lo = self.m.emit(op::BITWISE_AND, &u, &[lo, half_mask]);
        let value = match size {
            4 => {
                let var = self.stack_var()?;
                let one = self.m.constant_u32(1);
                let zero = self.m.constant_u32(0);
                let next = self.m.emit(op::I_ADD, &u, &[half, one]);
                let next = self.m.emit(op::SELECT, &u, &[inside, next, zero]);
                let next = self.half_at(var, next);
                let hi = self.m.emit(op::LOAD, &u, &[next]);
                let sixteen = self.m.constant_u32(16);
                let hi = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[hi, sixteen]);
                self.m.emit(op::BITWISE_OR, &u, &[lo, hi])
            }
            2 => lo,
            _ => {
                let v = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[lo, shift]);
                let byte = self.m.constant_u32(0xff);
                self.m.emit(op::BITWISE_AND, &u, &[v, byte])
            }
        };
        let zero = self.m.constant_u32(0);
        Ok(self.m.emit(op::SELECT, &u, &[inside, value, zero]))
    }

    /// Put the element `v` of `size` bytes at byte `at` of the stack, unless
    /// it is past its end.
    fn stack_put(&mut self, at: Id, size: u32, v: Id) -> Result<(), String> {
        let u = u32_type();
        let (half, shift) = self.stack_split(at);
        let (inside, ptr) = self.stack_half(half, u32::from(size == 4))?;
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[inside, then, merge]);
        self.m.label(then);
        match size {
            4 => {
                let var = self.stack_var()?;
                self.m.emit_void(op::STORE, &[ptr, v]);
                let sixteen = self.m.constant_u32(16);
                let hi = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[v, sixteen]);
                let one = self.m.constant_u32(1);
                let next = self.m.emit(op::I_ADD, &u, &[half, one]);
                let next = self.half_at(var, next);
                self.m.emit_void(op::STORE, &[next, hi]);
            }
            2 => self.m.emit_void(op::STORE, &[ptr, v]),
            _ => {
                // The other byte of the half keeps its value.
                let old = self.m.emit(op::LOAD, &u, &[ptr]);
                let byte = self.m.constant_u32(0xff);
                let bits = self.m.emit(op::BITWISE_AND, &u, &[v, byte]);
                let bits = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[bits, shift]);
                let hole = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[byte, shift]);
                let keep = self.m.emit(op::NOT, &u, &[hole]);
                let kept = self.m.emit(op::BITWISE_AND, &u, &[old, keep]);
                let new = self.m.emit(op::BITWISE_OR, &u, &[kept, bits]);
                self.m.emit_void(op::STORE, &[ptr, new]);
            }
        }
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
        Ok(())
    }

    /// G2560 (card #3640): `srgba8`, whose components are one element of four
    /// bytes, by the conversion of device memory ([`TexelFormat::isa_packed`]).
    /// A kernel of our own that packs a colour stores it so.
    fn stack_packed(ins: &Instr) -> Option<TexelFormat> {
        let name = enum_name(FORMAT, ins.modifier("format").unwrap_or(0));
        name.filter(|f| *f == "srgba8")
            .and_then(TexelFormat::isa_packed)
    }

    pub(super) fn stack_load(&mut self, ins: &Instr) -> Result<(), String> {
        let (dest, index) = (ins.dests[0], ins.srcs[0]);
        if let Some(f) = Self::stack_packed(ins) {
            if dest.kind != Kind::Reg {
                return Err("dest".into());
            }
            let n = Self::components(ins, &dest)?;
            let address = self.stack_address(ins, &index)?;
            let word = self.stack_get(address, 4)?;
            let comps = self.decode_texel(&f, &[word]);
            for (c, v) in comps.into_iter().enumerate().take(n as usize) {
                let v = if dest.size == 16 {
                    let v = self.m.emit(op::BITCAST, &Type::Float, &[v]);
                    self.half(v)
                } else {
                    v
                };
                self.write(&dest, c as u16, v).ok_or("dest")?;
            }
            return Ok(());
        }
        let (size, norm) = Self::stack_element(ins)?;
        if dest.kind != Kind::Reg || (dest.size == 16 && size == 4) {
            return Err("a 32-bit element into 16-bit registers".into());
        }
        let n = Self::components(ins, &dest)?;
        let address = self.stack_address(ins, &index)?;
        for c in 0..n {
            let at = self.element(address, c, size);
            let value = self.stack_get(at, size)?;
            let value = match &norm {
                Some(f) => self.norm_to_register(f, value, dest.size),
                None => value,
            };
            self.write(&dest, c as u16, value).ok_or("dest")?;
        }
        Ok(())
    }

    pub(super) fn stack_store(&mut self, ins: &Instr) -> Result<(), String> {
        let (value, index) = (ins.srcs[0], ins.srcs[1]);
        let packed = Self::stack_packed(ins);
        let (size, norm) = match packed {
            Some(_) => (4, None),
            None => Self::stack_element(ins)?,
        };
        if value.kind != Kind::Reg || (value.size == 16 && size == 4 && packed.is_none()) {
            return Err("a 32-bit element from 16-bit registers".into());
        }
        let n = Self::components(ins, &value)?;
        let address = self.stack_address(ins, &index)?;
        if let Some(f) = packed {
            let mut comps = [self.m.constant_u32(0); 4];
            for (c, comp) in comps.iter_mut().enumerate().take(n as usize) {
                let v = self.read(&value, c as u16, false).ok_or("value")?;
                *comp = if value.size == 16 {
                    let v = self.unhalf(v);
                    self.m.emit(op::BITCAST, &u32_type(), &[v])
                } else {
                    v
                };
            }
            let word = self.encode_texel(&f, comps)[0];
            return self.stack_put(address, 4, word);
        }
        for c in 0..n {
            let at = self.element(address, c, size);
            let v = self.read(&value, c as u16, false).ok_or("value")?;
            let v = match &norm {
                Some(f) => self.norm_from_register(f, v, value.size),
                None => v,
            };
            self.stack_put(at, size, v)?;
        }
        Ok(())
    }

    pub(super) fn stack_adjust(&mut self, ins: &Instr) -> Result<(), String> {
        match ins.srcs.first() {
            Some(o) if o.kind == Kind::Imm => Ok(()),
            _ => Err("a stack size that is not an immediate".into()),
        }
    }
}

#[cfg(test)]
#[path = "stack_tests.rs"]
mod tests;
