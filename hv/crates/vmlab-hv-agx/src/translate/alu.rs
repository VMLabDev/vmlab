//! Slice 3 of GP-c: the integer, bit, conversion and float operations.
//!
//! The semantics are those of the applegpu documentation (Dougall Johnson,
//! `docs.html`) and of the forms Mesa's compiler writes (`agx_compile.c`,
//! `agx_lower_pseudo.c` at the pin of GW2), read for facts under D3:
//!
//! - `iadd`, `isub`, `imadd`, `imsub` and `imul`: a 16-bit or 32-bit source
//!   is sign-extended when it has `sx`, else zero-extended, the added source
//!   is negated and shifted left by `lsl n`, and `sat` clamps the result to
//!   the destination's width, signed when a source is signed. A 64-bit
//!   destination takes the whole product.
//! - The conversions: the low 8, 16 or 32 bits of an integer to a float,
//!   rounded to nearest; a float to an integer rounded toward zero (`rtz`)
//!   or to nearest even (`rte`), saturated to the destination type, and a
//!   NaN to 0 (GR2: the chip's own choice for a NaN is not known).
//! - `shl`, `shr`, `bfi`, `bfeil`, `extr`, `shlhi`, `shrhi`, `asr` and
//!   `asrh`: shifts by the low 7 bits of the shift, with the field mask of
//!   `bitmask` (0 is all 32 bits); `shl` and `shr` are `bfi` and `bfeil` of
//!   a zero base.
//! - The bit operations by their truth table, `bitrev`, `popcnt`, and
//!   `ffs`, which is the index of the highest set bit (-1 for none).
//! - The float operations: a 16-bit source is a half, `abs` then `neg`
//!   apply to a source, `sat` clamps the result to [0, 1] (a NaN to 0), and
//!   a 16-bit destination is the half of the result, rounded to nearest
//!   even. `sinr` and `sinc` are the two halves of a sine of a quadrant
//!   angle in [0, 4): their product is the sine (Mesa's `fsin_agx`); the
//!   split between them here is ours, as the chip's is not known (GR2).
//!   `rsqrts` is the reciprocal square root that makes `x * rsqrts(x)` the
//!   square root, 0 at 0 and infinite at infinity (Mesa's `fsqrt`).
//!
//! The exact rounding of the chip's functions (`rcp`, `rsqrt`, `exp2`,
//! `log2` and the sine) is not known to any source (GR2): the host's is
//! used.

use super::*;
use crate::exec::{f16_to_f32, f32_to_f16};
use crate::isa::{FCOND, ROUND, minifloat};

pub(super) fn u64_type() -> Type {
    Type::Int {
        width: 64,
        signed: false,
    }
}

/// The bits of a half.
fn half_bits() -> Type {
    Type::Int {
        width: 16,
        signed: false,
    }
}

impl Tx<'_> {
    pub(super) fn ext(&mut self, inst: u32, args: &[Id]) -> Id {
        let glsl = self.m.glsl();
        let mut operands = vec![glsl, inst];
        operands.extend_from_slice(args);
        self.m.emit(op::EXT_INST, &Type::Float, &operands)
    }

    /// The host's conversion of `x` to `t`, a half or a float. Without
    /// `NoContraction` RADV leaves out a conversion to a half and back, so that
    /// the result of a half operation keeps the bits of a float in the next one
    /// (card #3598: 9 of 10 values were not rounded).
    fn convert_half(&mut self, t: &Type, x: Id) -> Id {
        let v = self.m.emit(op::F_CONVERT, t, &[x]);
        self.m.decorate(v, num::DEC_NO_CONTRACTION, &[]);
        v
    }

    /// The half in the low 16 bits of `bits` as a 32-bit float, exactly.
    /// GZ28y: in integer operations, not `unpackHalf2x16`, whose
    /// treatment of a subnormal half the host chooses: the AGX keeps
    /// subnormal halves (Mesa's `hk` names 16-bit denormals preserved),
    /// and a host that flushed one made `atan2` of a subnormal `y` zero.
    /// With [`Bindings::native_halves`] the host does it, under the modes of
    /// the module.
    pub(super) fn half_to_float(&mut self, bits: Id) -> Id {
        if self.bindings.native_halves {
            let low = self.m.emit(op::U_CONVERT, &half_bits(), &[bits]);
            let half = self.m.emit(op::BITCAST, &Type::Half, &[low]);
            return self.convert_half(&Type::Float, half);
        }
        let u = u32_type();
        let b = Type::Bool;
        let c = |tx: &mut Self, v: u32| tx.m.constant_u32(v);
        let (c10, c13, c16, c31, c112) = (
            c(self, 10),
            c(self, 13),
            c(self, 16),
            c(self, 31),
            c(self, 112),
        );
        let (c23, x8000, x3ff, x1f) = (c(self, 23), c(self, 0x8000), c(self, 0x3ff), c(self, 0x1f));
        let zero = c(self, 0);
        let sign = self.m.emit(op::BITWISE_AND, &u, &[bits, x8000]);
        let sign = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[sign, c16]);
        let e = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[bits, c10]);
        let e = self.m.emit(op::BITWISE_AND, &u, &[e, x1f]);
        let m = self.m.emit(op::BITWISE_AND, &u, &[bits, x3ff]);
        let m13 = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[m, c13]);
        // A normal half: the exponent rebiased by 112.
        let e32 = self.m.emit(op::I_ADD, &u, &[e, c112]);
        let e32 = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[e32, c23]);
        let normal = self.m.emit(op::BITWISE_OR, &u, &[e32, m13]);
        // An infinity or a NaN: the exponent all ones, the payload kept.
        let x7f8 = c(self, 0x7f80_0000);
        let special = self.m.emit(op::BITWISE_OR, &u, &[x7f8, m13]);
        let top = self.m.emit(op::I_EQUAL, &b, &[e, c31]);
        let value = self.m.emit(op::SELECT, &u, &[top, special, normal]);
        // A zero or a subnormal half, m times 2^-24: a normal float, and
        // the product exact.
        let mf = self.m.emit(op::CONVERT_U_TO_F, &Type::Float, &[m]);
        let scale = self.m.constant_f32(f32::from_bits(0x3380_0000));
        let small = self.m.emit(op::F_MUL, &Type::Float, &[mf, scale]);
        let small = self.m.emit(op::BITCAST, &u, &[small]);
        let low = self.m.emit(op::I_EQUAL, &b, &[e, zero]);
        let value = self.m.emit(op::SELECT, &u, &[low, small, value]);
        let value = self.m.emit(op::BITWISE_OR, &u, &[value, sign]);
        self.m.emit(op::BITCAST, &Type::Float, &[value])
    }

    /// The 32-bit float `f` as a half in the low 16 bits, rounded to
    /// nearest even, a result under the smallest normal half a subnormal
    /// half and one past the largest an infinity. GZ28y: in integer
    /// operations, not `packHalf2x16`, whose rounding and subnormal results
    /// the host chooses. A NaN is a quiet NaN of its sign and payload.
    /// With [`Bindings::native_halves`] the host does it, under the modes of
    /// the module.
    pub(super) fn float_to_half(&mut self, f: Id) -> Id {
        if self.bindings.native_halves {
            let half = self.convert_half(&Type::Half, f);
            let low = self.m.emit(op::BITCAST, &half_bits(), &[half]);
            return self.m.emit(op::U_CONVERT, &u32_type(), &[low]);
        }
        let u = u32_type();
        let b = Type::Bool;
        let x = self.m.emit(op::BITCAST, &u, &[f]);
        let c = |tx: &mut Self, v: u32| tx.m.constant_u32(v);
        let (one, c13, c16, c23) = (c(self, 1), c(self, 13), c(self, 16), c(self, 23));
        let (x8000, xff, x7fffff, x1fff, x1000) = (
            c(self, 0x8000),
            c(self, 0xff),
            c(self, 0x7f_ffff),
            c(self, 0x1fff),
            c(self, 0x1000),
        );
        let sign = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[x, c16]);
        let sign = self.m.emit(op::BITWISE_AND, &u, &[sign, x8000]);
        let e = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[x, c23]);
        let e = self.m.emit(op::BITWISE_AND, &u, &[e, xff]);
        let m = self.m.emit(op::BITWISE_AND, &u, &[x, x7fffff]);
        // A rounding to nearest even of `kept`, whose dropped bits are
        // `rest` of a half way `halfway`.
        let round = |tx: &mut Self, kept: Id, rest: Id, halfway: Id| -> Id {
            let above = tx.m.emit(op::U_GREATER_THAN, &b, &[rest, halfway]);
            let tie = tx.m.emit(op::I_EQUAL, &b, &[rest, halfway]);
            let odd = tx.m.emit(op::BITWISE_AND, &u, &[kept, one]);
            let odd = tx.m.emit(op::I_EQUAL, &b, &[odd, one]);
            let tie_up = tx.m.emit(op::LOGICAL_AND, &b, &[tie, odd]);
            let up = tx.m.emit(op::LOGICAL_OR, &b, &[above, tie_up]);
            let zero = tx.m.constant_u32(0);
            let add = tx.m.emit(op::SELECT, &u, &[up, one, zero]);
            tx.m.emit(op::I_ADD, &u, &[kept, add])
        };
        // A normal half (an exponent of 113 and more): a carry of the
        // rounding goes into the exponent, up to the infinity 0x7c00.
        let c112 = c(self, 112);
        let eh = self.m.emit(op::I_SUB, &u, &[e, c112]);
        let c10 = c(self, 10);
        let eh = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[eh, c10]);
        let top = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[m, c13]);
        let kept = self.m.emit(op::BITWISE_OR, &u, &[eh, top]);
        let rest = self.m.emit(op::BITWISE_AND, &u, &[m, x1fff]);
        let normal = round(self, kept, rest, x1000);
        let inf = c(self, 0x7c00);
        let c143 = c(self, 143);
        let over = self.m.emit(op::U_GREATER_THAN_EQUAL, &b, &[e, c143]);
        let normal = self.m.emit(op::SELECT, &u, &[over, inf, normal]);
        // A subnormal half or zero (an exponent under 113): the whole
        // significand shifted right by 126 - e, at most 31; under 2^-25 it
        // rounds to zero (an exponent under 102).
        let x800000 = c(self, 0x80_0000);
        let whole = self.m.emit(op::BITWISE_OR, &u, &[m, x800000]);
        let c126 = c(self, 126);
        let c102 = c(self, 102);
        let floor = self.m.emit(op::U_LESS_THAN, &b, &[e, c102]);
        let e_low = self.m.emit(op::SELECT, &u, &[floor, c102, e]);
        let shift = self.m.emit(op::I_SUB, &u, &[c126, e_low]);
        let kept = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[whole, shift]);
        let mask = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[one, shift]);
        let halfway = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[mask, one]);
        let mask = self.m.emit(op::I_SUB, &u, &[mask, one]);
        let rest = self.m.emit(op::BITWISE_AND, &u, &[whole, mask]);
        let small = round(self, kept, rest, halfway);
        let zero = c(self, 0);
        let small = self.m.emit(op::SELECT, &u, &[floor, zero, small]);
        let c113 = c(self, 113);
        let is_small = self.m.emit(op::U_LESS_THAN, &b, &[e, c113]);
        let value = self.m.emit(op::SELECT, &u, &[is_small, small, normal]);
        // An infinity, or a NaN made quiet.
        let payload = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[m, c13]);
        let nan = c(self, 0x7e00);
        let nan = self.m.emit(op::BITWISE_OR, &u, &[nan, payload]);
        let is_nan = self.m.emit(op::I_NOT_EQUAL, &b, &[m, zero]);
        let special = self.m.emit(op::SELECT, &u, &[is_nan, nan, inf]);
        let all = self.m.emit(op::I_EQUAL, &b, &[e, xff]);
        let value = self.m.emit(op::SELECT, &u, &[all, special, value]);
        self.m.emit(op::BITWISE_OR, &u, &[value, sign])
    }

    /// A float source as a 32-bit float: a half widened, a minifloat
    /// immediate, then `abs`, `neg` and the clamp (G2831).
    pub(super) fn read_float(&mut self, o: &Operand) -> Option<Id> {
        let f = match o.kind {
            Kind::Fimm => self.m.constant_f32(minifloat(o.value as u8)),
            Kind::Reg | Kind::Uniform => {
                let bits = self.read(o, 0, false)?;
                match o.size {
                    16 => self.half_to_float(bits),
                    32 => self.m.emit(op::BITCAST, &Type::Float, &[bits]),
                    _ => return None,
                }
            }
            _ => return None,
        };
        let f = if o.abs {
            self.ext(num::GLSL_FABS, &[f])
        } else {
            f
        };
        let f = if o.neg {
            self.m.emit(op::F_NEGATE, &Type::Float, &[f])
        } else {
            f
        };
        Some(if o.sat { self.clamped(f) } else { f })
    }

    /// The float `f` clamped to 0 to 1, as `sat` does it: a NaN becomes 0.
    pub(super) fn clamped(&mut self, f: Id) -> Id {
        let zero = self.m.constant_f32(0.0);
        let one = self.m.constant_f32(1.0);
        let above = self.m.emit(op::F_ORD_GREATER_THAN, &Type::Bool, &[f, zero]);
        let below = self.m.emit(op::F_ORD_LESS_THAN, &Type::Bool, &[f, one]);
        let low = self.m.emit(op::SELECT, &Type::Float, &[below, f, one]);
        self.m.emit(op::SELECT, &Type::Float, &[above, low, zero])
    }

    /// Sources that are all halves, as halves (G1613): with
    /// [`Bindings::native_halves`] the host computes with them as they are, and
    /// needs no conversion to a float and back at each one. None where one is
    /// not a half, or all are immediates.
    pub(super) fn half_sources<const N: usize>(
        &mut self,
        sources: [&Operand; N],
    ) -> Option<[Id; N]> {
        let register = |o: &Operand| o.size == 16 && matches!(o.kind, Kind::Reg | Kind::Uniform);
        let fits = |o: &Operand| {
            let v = minifloat(o.value as u8);
            o.kind == Kind::Fimm && f16_to_f32(f32_to_f16(v)).to_bits() == v.to_bits()
        };
        if !self.bindings.native_halves
            || !sources.iter().any(|o| register(o))
            || !sources.iter().all(|o| register(o) || fits(o))
        {
            return None;
        }
        Some(sources.map(|o| {
            // The bits of `abs` and then `neg`, and the clamp (G2831) last.
            let keep = if o.abs { 0x7fff } else { 0xffff };
            let flip = if o.neg { 0x8000 } else { 0 };
            if o.kind == Kind::Fimm {
                let bits = f32_to_f16(minifloat(o.value as u8)) & keep ^ flip;
                let one = 0x3c00;
                return self.m.constant_half(match f16_to_f32(bits) {
                    _ if !o.sat => bits,
                    v if v >= 1.0 => one,
                    v if v > 0.0 => bits,
                    _ => 0,
                });
            }
            let mut bits = self.load_half(o.kind == Kind::Reg, o.value as u16);
            if o.abs {
                let keep = self.m.constant_u16(keep);
                bits = self.m.emit(op::BITWISE_AND, &half_bits(), &[bits, keep]);
            }
            if o.neg {
                let flip = self.m.constant_u16(flip);
                bits = self.m.emit(op::BITWISE_XOR, &half_bits(), &[bits, flip]);
            }
            let h = self.m.emit(op::BITCAST, &Type::Half, &[bits]);
            if o.sat { self.clamped_half(h) } else { h }
        }))
    }

    /// The half `h` clamped to 0 to 1, as [`Tx::clamped`] does it.
    fn clamped_half(&mut self, h: Id) -> Id {
        let [zero, one] = [0, 0x3c00].map(|v| self.m.constant_half(v));
        let above = self.m.emit(op::F_ORD_GREATER_THAN, &Type::Bool, &[h, zero]);
        let below = self.m.emit(op::F_ORD_LESS_THAN, &Type::Bool, &[h, one]);
        let low = self.m.emit(op::SELECT, &Type::Half, &[below, h, one]);
        self.m.emit(op::SELECT, &Type::Half, &[above, low, zero])
    }

    /// `hadd`, `hmul` and `hfma` of halves into a half, computed by the host as
    /// halves: whether `ins` is one. A sum or a product of two halves has the
    /// same nearest half whether it is rounded to a float in between or not.
    fn float_of_halves(&mut self, ins: &Instr, sat: bool) -> bool {
        let d = ins.dests[0];
        if d.size != 16 || !matches!(d.kind, Kind::Reg | Kind::Uniform) {
            return false;
        }
        let [a, b, c] = [0, 1, 2].map(|n| ins.srcs.get(n));
        let (opcode, sources) = match (ins.op, a, b, c) {
            (Op::Hadd, Some(a), Some(b), _) => {
                (op::F_ADD, self.half_sources([a, b]).map(Vec::from))
            }
            (Op::Hmul, Some(a), Some(b), _) => {
                (op::F_MUL, self.half_sources([a, b]).map(Vec::from))
            }
            (Op::Hfma, Some(a), Some(b), Some(c)) if self.bindings.native_half_fma => {
                (op::FMA_KHR, self.half_sources([a, b, c]).map(Vec::from))
            }
            _ => return false,
        };
        let Some(sources) = sources else {
            return false;
        };
        let h = Type::Half;
        let mut r = self.m.emit(opcode, &h, &sources);
        // Else the host may join it with the operations around it.
        self.m.decorate(r, num::DEC_NO_CONTRACTION, &[]);
        if sat {
            r = self.clamped_half(r);
        }
        let bits = self.m.emit(op::BITCAST, &half_bits(), &[r]);
        self.store_half(d.kind == Kind::Reg, d.value as u16, bits);
        true
    }

    /// Write a float result: clamped to [0, 1] by `sat`, a half into a
    /// 16-bit destination.
    fn write_float(&mut self, d: &Operand, f: Id, sat: bool) -> Option<()> {
        let f = if sat { self.clamped(f) } else { f };
        let bits = if d.size == 16 {
            self.float_to_half(f)
        } else {
            self.m.emit(op::BITCAST, &u32_type(), &[f])
        };
        self.write(d, 0, bits)
    }

    /// A float condition on two floats; the `n` forms are negations.
    pub(super) fn fcmp(&mut self, cond: u32, a: Id, b: Id) -> Result<Id, String> {
        let name = enum_name(FCOND, cond).ok_or("condition")?;
        let (negate, base) = match name.strip_prefix("fn") {
            Some(rest) => (true, rest),
            None => (false, &name[1..]),
        };
        let c = match base {
            "eq" => self.m.emit(op::F_ORD_EQUAL, &Type::Bool, &[a, b]),
            "lt" => self.m.emit(op::F_ORD_LESS_THAN, &Type::Bool, &[a, b]),
            "gt" => self.m.emit(op::F_ORD_GREATER_THAN, &Type::Bool, &[a, b]),
            "gte" => self
                .m
                .emit(op::F_ORD_GREATER_THAN_EQUAL, &Type::Bool, &[a, b]),
            "lte" => self.m.emit(op::F_ORD_LESS_THAN_EQUAL, &Type::Bool, &[a, b]),
            "ltn" | "gtn" => {
                // The condition of a minimum or a maximum: true where the
                // second source is a NaN, so the first is chosen.
                let opcode = if base == "ltn" {
                    op::F_ORD_LESS_THAN
                } else {
                    op::F_ORD_GREATER_THAN
                };
                let nan = self.m.emit(op::IS_NAN, &Type::Bool, &[b]);
                let c = self.m.emit(opcode, &Type::Bool, &[a, b]);
                self.m.emit(op::LOGICAL_OR, &Type::Bool, &[nan, c])
            }
            _ => return Err(format!("condition {name}")),
        };
        Ok(if negate {
            self.m.emit(op::LOGICAL_NOT, &Type::Bool, &[c])
        } else {
            c
        })
    }

    /// An integer source as 64 bits: a 64-bit register pair, or a 16-bit
    /// or 32-bit value extended by its `sx`.
    pub(super) fn read_wide(&mut self, o: &Operand) -> Option<Id> {
        let w = u64_type();
        if o.size == 64 && matches!(o.kind, Kind::Reg | Kind::Uniform) {
            let mut low = *o;
            low.size = 32;
            let mut high = low;
            high.value += 2;
            let lo = self.read(&low, 0, false)?;
            let hi = self.read(&high, 0, false)?;
            let lo = self.m.emit(op::U_CONVERT, &w, &[lo]);
            let hi = self.m.emit(op::U_CONVERT, &w, &[hi]);
            let k = self.m.constant_u64(32);
            let hi = self.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[hi, k]);
            return Some(self.m.emit(op::BITWISE_OR, &w, &[lo, hi]));
        }
        let v = self.read(o, 0, o.sx)?;
        let opcode = if o.sx { op::S_CONVERT } else { op::U_CONVERT };
        Some(self.m.emit(opcode, &w, &[v]))
    }

    /// Write 64 bits into a 64-bit destination: four halves.
    pub(super) fn write64(&mut self, d: &Operand, v: Id) -> Option<()> {
        let w = u64_type();
        let lo = self.m.emit(op::U_CONVERT, &u32_type(), &[v]);
        let k = self.m.constant_u64(32);
        let hi = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[v, k]);
        let hi = self.m.emit(op::U_CONVERT, &u32_type(), &[hi]);
        let mut half = *d;
        half.size = 32;
        self.write(&half, 0, lo)?;
        half.value += 2;
        self.write(&half, 0, hi)
    }

    /// `iadd`, `isub`, `imul`, `imadd` and `imsub`.
    pub(super) fn imad(&mut self, ins: &Instr) -> Result<(), String> {
        let d = ins.dests[0];
        let (a, b, c) = match ins.op {
            Op::Iadd | Op::Isub => (ins.srcs[0], None, Some(ins.srcs[1])),
            Op::Imul => (ins.srcs[0], Some(ins.srcs[1]), None),
            _ => (ins.srcs[0], Some(ins.srcs[1]), Some(ins.srcs[2])),
        };
        let negate = matches!(ins.op, Op::Isub | Op::Imsub);
        let shift = ins.modifier("shift").unwrap_or(0);
        let sat = ins.modifier("sat") == Some(1);
        let sources: Vec<Operand> = [Some(a), b, c].into_iter().flatten().collect();
        let wide = d.size == 64 || sat || sources.iter().any(|s| s.size == 64);
        if !wide {
            let u = u32_type();
            let mut r = self.read(&a, 0, a.sx).ok_or("first source")?;
            if let Some(b) = b {
                let vb = self.read(&b, 0, b.sx).ok_or("second source")?;
                r = self.m.emit(op::I_MUL, &u, &[r, vb]);
            }
            if let Some(c) = c {
                let mut vc = self.read(&c, 0, c.sx).ok_or("added source")?;
                if negate {
                    let zero = self.m.constant_u32(0);
                    vc = self.m.emit(op::I_SUB, &u, &[zero, vc]);
                }
                if shift != 0 {
                    let k = self.m.constant_u32(shift);
                    vc = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[vc, k]);
                }
                r = self.m.emit(op::I_ADD, &u, &[r, vc]);
            }
            return self.write(&d, 0, r).ok_or_else(|| "dest".into());
        }
        let w = u64_type();
        self.m.capability(num::CAP_INT64);
        let mut r = self.read_wide(&a).ok_or("first source")?;
        if let Some(b) = b {
            let vb = self.read_wide(&b).ok_or("second source")?;
            r = self.m.emit(op::I_MUL, &w, &[r, vb]);
        }
        if let Some(c) = c {
            let mut vc = self.read_wide(&c).ok_or("added source")?;
            if negate {
                vc = self.m.emit(op::S_NEGATE, &w, &[vc]);
            }
            if shift != 0 {
                let k = self.m.constant_u64(u64::from(shift));
                vc = self.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[vc, k]);
            }
            r = self.m.emit(op::I_ADD, &w, &[r, vc]);
        }
        if sat && shift == 0 && d.size <= 32 && sources.iter().all(|s| s.size <= 32) {
            let bits = u32::from(d.size);
            let signed = sources.iter().any(|s| s.sx);
            if signed {
                let lo = self.m.constant_u64((-(1i64 << (bits - 1))) as u64);
                let hi = self.m.constant_u64((1u64 << (bits - 1)) - 1);
                let under = self.m.emit(op::S_LESS_THAN, &Type::Bool, &[r, lo]);
                let over = self.m.emit(op::S_GREATER_THAN, &Type::Bool, &[r, hi]);
                let r1 = self.m.emit(op::SELECT, &w, &[over, hi, r]);
                r = self.m.emit(op::SELECT, &w, &[under, lo, r1]);
            } else {
                // Unsigned: the sum of extended sources is below 2^63, so a
                // negative 64-bit value is a difference below zero.
                let zero = self.m.constant_u64(0);
                let max = self.m.constant_u64((1u64 << bits) - 1);
                let under = self.m.emit(op::S_LESS_THAN, &Type::Bool, &[r, zero]);
                let over = self.m.emit(op::U_GREATER_THAN, &Type::Bool, &[r, max]);
                let r1 = self.m.emit(op::SELECT, &w, &[over, max, r]);
                r = self.m.emit(op::SELECT, &w, &[under, zero, r1]);
            }
        }
        if d.size == 64 {
            self.write64(&d, r).ok_or_else(|| "dest".into())
        } else {
            let r = self.m.emit(op::U_CONVERT, &u32_type(), &[r]);
            self.write(&d, 0, r).ok_or_else(|| "dest".into())
        }
    }

    /// The conversions between integers and floats.
    pub(super) fn convert(&mut self, ins: &Instr) -> Result<(), String> {
        let (d, s) = (ins.dests[0], ins.srcs[0]);
        let u = u32_type();
        let round = enum_name(ROUND, ins.modifier("round").unwrap_or(0)).ok_or("round")?;
        let to_float = matches!(
            ins.op,
            Op::U8ToF | Op::S8ToF | Op::U16ToF | Op::S16ToF | Op::U32ToF | Op::S32ToF
        );
        if to_float {
            let v = self.read(&s, 0, false).ok_or("source")?;
            let (width, signed) = match ins.op {
                Op::U8ToF => (8, false),
                Op::S8ToF => (8, true),
                Op::U16ToF => (16, false),
                Op::S16ToF => (16, true),
                Op::U32ToF => (32, false),
                _ => (32, true),
            };
            // Only a 32-bit integer can be inexact in a float; Mesa rounds
            // those to nearest.
            if round == "rtz" && (width == 32 || d.size == 16) {
                return Err("an inexact conversion rounded toward zero".into());
            }
            let v = if width < 32 {
                let k = self.m.constant_u32(32 - width);
                let up = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[v, k]);
                let opcode = if signed {
                    op::SHIFT_RIGHT_ARITHMETIC
                } else {
                    op::SHIFT_RIGHT_LOGICAL
                };
                self.m.emit(opcode, &u, &[up, k])
            } else {
                v
            };
            let opcode = if signed {
                op::CONVERT_S_TO_F
            } else {
                op::CONVERT_U_TO_F
            };
            let f = self.m.emit(opcode, &Type::Float, &[v]);
            return self.write_float(&d, f, false).ok_or_else(|| "dest".into());
        }
        if !matches!(s.kind, Kind::Reg | Kind::Uniform) {
            return Err("an immediate float".into());
        }
        let bits = self.read(&s, 0, false).ok_or("source")?;
        let f = match s.size {
            16 => self.half_to_float(bits),
            _ => self.m.emit(op::BITCAST, &Type::Float, &[bits]),
        };
        let f = if round == "rte" {
            self.ext(num::GLSL_ROUND_EVEN, &[f])
        } else {
            self.ext(num::GLSL_TRUNC, &[f])
        };
        let (width, signed) = match ins.op {
            Op::FToU16 => (16u32, false),
            Op::FToS16 => (16, true),
            Op::FToU32 => (32, false),
            _ => (32, true),
        };
        // Saturate: below the range the least value, at or above its top
        // the greatest, a NaN 0.
        let (lo_f, top_f, lo, hi) = if signed {
            let half = 2f64.powi(width as i32 - 1);
            (
                -half as f32,
                half as f32,
                (-(half as i64)) as u32,
                (half as i64 - 1) as u32,
            )
        } else {
            (
                0.0,
                2f64.powi(width as i32) as f32,
                0,
                ((1u64 << width) - 1) as u32,
            )
        };
        let lo_c = self.m.constant_f32(lo_f);
        let top_c = self.m.constant_f32(top_f);
        let lo_i = self.m.constant_u32(lo);
        let hi_i = self.m.constant_u32(hi);
        let zero = self.m.constant_u32(0);
        let opcode = if signed {
            op::CONVERT_F_TO_S
        } else {
            op::CONVERT_F_TO_U
        };
        let ty = if signed {
            Type::Int {
                width: 32,
                signed: true,
            }
        } else {
            u.clone()
        };
        let conv = self.m.emit(opcode, &ty, &[f]);
        let conv = if signed {
            self.m.emit(op::BITCAST, &u, &[conv])
        } else {
            conv
        };
        let under = self
            .m
            .emit(op::F_ORD_LESS_THAN_EQUAL, &Type::Bool, &[f, lo_c]);
        let over = self
            .m
            .emit(op::F_ORD_GREATER_THAN_EQUAL, &Type::Bool, &[f, top_c]);
        let nan = self.m.emit(op::IS_NAN, &Type::Bool, &[f]);
        let r = self.m.emit(op::SELECT, &u, &[over, hi_i, conv]);
        let r = self.m.emit(op::SELECT, &u, &[under, lo_i, r]);
        let r = self.m.emit(op::SELECT, &u, &[nan, zero, r]);
        self.write(&d, 0, r).ok_or_else(|| "dest".into())
    }

    /// The shifts and bit field operations.
    pub(super) fn bitfield(&mut self, ins: &Instr) -> Result<(), String> {
        let d = ins.dests[0];
        let w = u64_type();
        self.m.capability(num::CAP_INT64);
        let (base, value, amount) = match ins.op {
            Op::Shl | Op::Shr => (None, ins.srcs[0], ins.srcs[1]),
            Op::Asr | Op::Asrh => {
                let third = ins.srcs[2];
                if third.kind != Kind::Imm
                    || third.value != 0
                    || ins.immediate("bitmask") != Some(0)
                {
                    return Err("asr with a third source or a mask".into());
                }
                (None, ins.srcs[0], ins.srcs[1])
            }
            _ => (Some(ins.srcs[0]), ins.srcs[1], ins.srcs[2]),
        };
        let m = ins.immediate("bitmask").unwrap_or(0) as u32;
        let mask_v = if m == 0 { 0xffff_ffff } else { (1u64 << m) - 1 };
        let mask = self.m.constant_u64(mask_v);
        let k7f = self.m.constant_u32(0x7f);
        let s = self.read(&amount, 0, false).ok_or("shift")?;
        let s = self.m.emit(op::BITWISE_AND, &u32_type(), &[s, k7f]);
        let s = self.m.emit(op::U_CONVERT, &w, &[s]);
        let zero = self.m.constant_u64(0);
        let k32 = self.m.constant_u64(32);
        let k63 = self.m.constant_u64(63);
        let k64 = self.m.constant_u64(64);
        let a = match base {
            Some(o) => {
                let v = self.read(&o, 0, false).ok_or("base")?;
                self.m.emit(op::U_CONVERT, &w, &[v])
            }
            None => zero,
        };
        let r = if matches!(ins.op, Op::Asr | Op::Asrh) {
            let v = self.read(&value, 0, true).ok_or("value")?;
            let mut sa = self.m.emit(op::S_CONVERT, &w, &[v]);
            if ins.op == Op::Asrh {
                sa = self.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[sa, k32]);
            }
            let big = self.m.emit(op::U_GREATER_THAN, &Type::Bool, &[s, k63]);
            let sm = self.m.emit(op::SELECT, &w, &[big, k63, s]);
            self.m.emit(op::SHIFT_RIGHT_ARITHMETIC, &w, &[sa, sm])
        } else {
            let v = self.read(&value, 0, false).ok_or("value")?;
            let b = self.m.emit(op::U_CONVERT, &w, &[v]);
            // Shifts of 64 or more give 0.
            let shl = |t: &mut Self, x: Id, by: Id| {
                let big = t.m.emit(op::U_GREATER_THAN_EQUAL, &Type::Bool, &[by, k64]);
                let r = t.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[x, by]);
                t.m.emit(op::SELECT, &w, &[big, zero, r])
            };
            let shr = |t: &mut Self, x: Id, by: Id| {
                let big = t.m.emit(op::U_GREATER_THAN_EQUAL, &Type::Bool, &[by, k64]);
                let r = t.m.emit(op::SHIFT_RIGHT_LOGICAL, &w, &[x, by]);
                t.m.emit(op::SELECT, &w, &[big, zero, r])
            };
            let keep = |t: &mut Self, a: Id, field: Id, value: Id| {
                let not = t.m.emit(op::NOT, &w, &[field]);
                let a = t.m.emit(op::BITWISE_AND, &w, &[a, not]);
                let v = t.m.emit(op::BITWISE_AND, &w, &[value, field]);
                t.m.emit(op::BITWISE_OR, &w, &[a, v])
            };
            match ins.op {
                Op::Shl | Op::Bfi => {
                    let field = shl(self, mask, s);
                    let bm = self.m.emit(op::BITWISE_AND, &w, &[b, mask]);
                    let moved = shl(self, bm, s);
                    keep(self, a, field, moved)
                }
                Op::Shr | Op::Bfeil => {
                    let moved = shr(self, b, s);
                    keep(self, a, mask, moved)
                }
                Op::Extr => {
                    let hi = self.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[b, k32]);
                    let pair = self.m.emit(op::BITWISE_OR, &w, &[hi, a]);
                    let moved = shr(self, pair, s);
                    self.m.emit(op::BITWISE_AND, &w, &[moved, mask])
                }
                Op::Shlhi => {
                    let ge = self
                        .m
                        .emit(op::U_GREATER_THAN_EQUAL, &Type::Bool, &[s, k32]);
                    let over = self.m.emit(op::I_SUB, &w, &[s, k32]);
                    let over = self.m.emit(op::SELECT, &w, &[ge, over, zero]);
                    let under = self.m.emit(op::I_SUB, &w, &[k32, s]);
                    let under = self.m.emit(op::SELECT, &w, &[ge, zero, under]);
                    let left = shl(self, b, over);
                    let right = shr(self, b, under);
                    let moved = self.m.emit(op::SELECT, &w, &[ge, left, right]);
                    let field = shl(self, mask, over);
                    keep(self, a, field, moved)
                }
                _ => {
                    // shrhi
                    let lt = self.m.emit(op::U_LESS_THAN, &Type::Bool, &[s, k32]);
                    let capped = self.m.emit(op::SELECT, &w, &[lt, s, k32]);
                    let high_mask = self.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[mask, k32]);
                    let field = shr(self, high_mask, capped);
                    let high = self.m.emit(op::SHIFT_LEFT_LOGICAL, &w, &[b, k32]);
                    let moved = shr(self, high, s);
                    keep(self, a, field, moved)
                }
            }
        };
        let r = self.m.emit(op::U_CONVERT, &u32_type(), &[r]);
        self.write(&d, 0, r).ok_or_else(|| "dest".into())
    }

    /// The two-source bit operations by their truth table.
    pub(super) fn bitop(&mut self, ins: &Instr) -> Result<(), String> {
        let d = ins.dests[0];
        let u = u32_type();
        // The truth table bits: tt0 for neither, tt1 for a alone, tt2 for
        // b alone, tt3 for both.
        let tt: u32 = match ins.op {
            Op::Zero => 0b0000,
            Op::And => 0b1000,
            Op::Andn1 => 0b0100,
            Op::Andn2 => 0b0010,
            Op::Xor => 0b0110,
            Op::Or => 0b1110,
            Op::Nor => 0b0001,
            Op::Xnor => 0b1001,
            Op::Orn1 => 0b1101,
            Op::Orn2 => 0b1011,
            Op::Nand => 0b0111,
            _ => 0b1111,
        };
        let a = self.read(&ins.srcs[0], 0, false).ok_or("first source")?;
        let b = self.read(&ins.srcs[1], 0, false).ok_or("second source")?;
        let na = self.m.emit(op::NOT, &u, &[a]);
        let nb = self.m.emit(op::NOT, &u, &[b]);
        let mut r = self.m.constant_u32(0);
        for (bit, (x, y)) in [(na, nb), (a, nb), (na, b), (a, b)].into_iter().enumerate() {
            if tt & (1 << bit) != 0 {
                let term = self.m.emit(op::BITWISE_AND, &u, &[x, y]);
                r = self.m.emit(op::BITWISE_OR, &u, &[r, term]);
            }
        }
        self.write(&d, 0, r).ok_or_else(|| "dest".into())
    }

    /// `intl`: the low 16 bits of the first source at the even bits of the
    /// result and those of the second at the odd bits, a Morton code
    /// (GZ16b: the offset inside a tile in `libagx_image_texel_address`).
    /// Its meaning is NIR's `interleave` (`nir_opcodes.py`), which Mesa's
    /// compiler writes as `intl` (`agx_compile.c`), read for facts under D3.
    pub(super) fn interleave(&mut self, ins: &Instr) -> Result<(), String> {
        let d = ins.dests[0];
        let u = u32_type();
        let spread = |t: &mut Self, v: Id| {
            let mask = t.m.constant_u32(0xffff);
            let mut v = t.m.emit(op::BITWISE_AND, &u, &[v, mask]);
            for (shift, mask) in [
                (8, 0x00ff_00ff),
                (4, 0x0f0f_0f0f),
                (2, 0x3333_3333),
                (1, 0x5555_5555),
            ] {
                let s = t.m.constant_u32(shift);
                let m = t.m.constant_u32(mask);
                let up = t.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[v, s]);
                let or = t.m.emit(op::BITWISE_OR, &u, &[v, up]);
                v = t.m.emit(op::BITWISE_AND, &u, &[or, m]);
            }
            v
        };
        let a = self.read(&ins.srcs[0], 0, false).ok_or("first source")?;
        let b = self.read(&ins.srcs[1], 0, false).ok_or("second source")?;
        let even = spread(self, a);
        let odd = spread(self, b);
        let one = self.m.constant_u32(1);
        let odd = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[odd, one]);
        let r = self.m.emit(op::BITWISE_OR, &u, &[even, odd]);
        self.write(&d, 0, r).ok_or_else(|| "dest".into())
    }

    /// `bitrev`, `popcnt` and `ffs` of a zero-extended source.
    pub(super) fn unary(&mut self, ins: &Instr) -> Result<(), String> {
        let d = ins.dests[0];
        let u = u32_type();
        let a = self.read(&ins.srcs[0], 0, false).ok_or("source")?;
        let r = match ins.op {
            Op::Bitrev => self.m.emit(op::BIT_REVERSE, &u, &[a]),
            Op::Popcnt => self.m.emit(op::BIT_COUNT, &u, &[a]),
            _ => {
                let glsl = self.m.glsl();
                self.m
                    .emit(op::EXT_INST, &u, &[glsl, num::GLSL_FIND_U_MSB, a])
            }
        };
        self.write(&d, 0, r).ok_or_else(|| "dest".into())
    }

    /// The screen-space derivative of a float in x (`dfdx`) or in y.
    fn derivative(&mut self, x: bool, v: Id) -> Id {
        let opcode = if x { op::DPDX } else { op::DPDY };
        self.m.emit(opcode, &Type::Float, &[v])
    }

    /// What `ins` needs of its quad, computed ahead of the selection on the
    /// execution flag that runs it (GR3): the derivative of `dfdx` and
    /// `dfdy`, or the gradients of the coordinate of a sample at an
    /// implicit level.
    pub(super) fn hoist(&mut self, ins: &Instr) -> Result<Hoisted, String> {
        if self.stage != Stage::Fragment {
            return Err("a derivative outside a fragment program".into());
        }
        // G377: so is a swap of the quad.
        if ins.op == Op::Shuffle {
            return Ok(Hoisted::Value(self.quad_swap(ins)?));
        }
        // GZ28t: a level query is taken whole where the quad runs.
        if ins.op == Op::Smpf && ins.modifier("query_lod") == Some(1) {
            return Ok(Hoisted::Value(self.query_lod(ins)?));
        }
        if ins.op == Op::Smpf {
            let (dx, dy) = self.coordinate_gradients(ins)?;
            return Ok(Hoisted::Grad(dx, dy));
        }
        let v = self.read_float(&ins.srcs[0]).ok_or("source")?;
        Ok(Hoisted::Value(self.derivative(ins.op == Op::Dfdx, v)))
    }

    /// `dfdx` and `dfdy`: `OpDPdx` and `OpDPdy` of the source. In a
    /// structured part the derivative was taken ahead of the selection
    /// ([`Tx::hoist`]), and only the write runs under the flag.
    ///
    /// The `kill` flag is refused by name: a draw takes it off before the
    /// translation (G370).
    pub(super) fn dfdx(&mut self, ins: &Instr) -> Result<(), String> {
        if ins.modifier("kill") != Some(0) {
            return Err("kill, which Mesa's compiler does not set".into());
        }
        let v = match self.hoisted.take() {
            Some(Hoisted::Value(v)) => v,
            Some(Hoisted::Grad(..)) => return Err("gradients for a derivative".into()),
            None => match self.hoist(ins)? {
                Hoisted::Value(v) => v,
                Hoisted::Grad(..) => return Err("gradients for a derivative".into()),
            },
        };
        let sat = ins.modifier("sat") == Some(1);
        self.write_float(&ins.dests[0], v, sat)
            .ok_or_else(|| "dest".into())
    }

    /// The float operations.
    pub(super) fn float(&mut self, ins: &Instr) -> Result<(), String> {
        let d = ins.dests[0];
        let sat = ins.modifier("sat") == Some(1);
        let f = Type::Float;
        if self.float_of_halves(ins, sat) {
            return Ok(());
        }
        let mut src = Vec::new();
        for (n, s) in ins.srcs.iter().enumerate() {
            src.push(self.read_float(s).ok_or(format!("source {n}"))?);
        }
        let r = match ins.op {
            Op::Fadd | Op::Hadd => self.m.emit(op::F_ADD, &f, &[src[0], src[1]]),
            Op::Fmul if ins.modifier("quotient") == Some(1) && d.size == 16 => {
                self.quotient(src[0], src[1])
            }
            Op::Fmul | Op::Hmul => self.m.emit(op::F_MUL, &f, &[src[0], src[1]]),
            // GZ31p (M5): a half fma of half sources rounds once, to the
            // half (`half_fma`).
            Op::Hfma
                if ins
                    .srcs
                    .iter()
                    .all(|s| s.kind == Kind::Fimm || s.size == 16) =>
            {
                self.half_fma(src[0], src[1], src[2])
            }
            Op::Ffma if ins.modifier("pow") == Some(1) => self.power(src[0], src[1], src[2]),
            Op::Ffma | Op::Hfma => self.ext(num::GLSL_FMA, &[src[0], src[1], src[2]]),
            Op::Floor => self.ext(num::GLSL_FLOOR, &[src[0]]),
            Op::Ceil => self.ext(num::GLSL_CEIL, &[src[0]]),
            Op::Trunc => self.ext(num::GLSL_TRUNC, &[src[0]]),
            Op::Rint => self.ext(num::GLSL_ROUND_EVEN, &[src[0]]),
            Op::Log2 => self.ext(num::GLSL_LOG2, &[src[0]]),
            Op::Exp2 => self.ext(num::GLSL_EXP2, &[src[0]]),
            Op::Rsqrt => self.ext(num::GLSL_INVERSE_SQRT, &[src[0]]),
            Op::Rcp => {
                let one = self.m.constant_f32(1.0);
                self.m.emit(op::F_DIV, &f, &[one, src[0]])
            }
            Op::Rsqrts => {
                let x = src[0];
                let zero = self.m.constant_f32(0.0);
                let inf = self.m.constant_f32(f32::INFINITY);
                let is_zero = self.m.emit(op::F_ORD_EQUAL, &Type::Bool, &[x, zero]);
                let is_inf = self.m.emit(op::F_ORD_EQUAL, &Type::Bool, &[x, inf]);
                let r = self.ext(num::GLSL_INVERSE_SQRT, &[x]);
                let r = self.m.emit(op::SELECT, &f, &[is_inf, inf, r]);
                self.m.emit(op::SELECT, &f, &[is_zero, zero, r])
            }
            Op::Sinr => {
                // The quadrant angle q in [0, 4) folded to y in [-1, 1]
                // with sin(y quadrants) = sin(q quadrants).
                let q = src[0];
                let one = self.m.constant_f32(1.0);
                let two = self.m.constant_f32(2.0);
                let three = self.m.constant_f32(3.0);
                let four = self.m.constant_f32(4.0);
                let first = self
                    .m
                    .emit(op::F_ORD_LESS_THAN_EQUAL, &Type::Bool, &[q, one]);
                let middle = self
                    .m
                    .emit(op::F_ORD_LESS_THAN_EQUAL, &Type::Bool, &[q, three]);
                let back = self.m.emit(op::F_SUB, &f, &[two, q]);
                let last = self.m.emit(op::F_SUB, &f, &[q, four]);
                let r = self.m.emit(op::SELECT, &f, &[middle, back, last]);
                self.m.emit(op::SELECT, &f, &[first, q, r])
            }
            Op::Sinc => {
                // sin(y quadrants) / y, pi/2 at 0.
                let y = src[0];
                let quarter = self.m.constant_f32(std::f32::consts::FRAC_PI_2);
                let zero = self.m.constant_f32(0.0);
                let angle = self.m.emit(op::F_MUL, &f, &[y, quarter]);
                let s = self.ext(num::GLSL_SIN, &[angle]);
                let div = self.m.emit(op::F_DIV, &f, &[s, y]);
                let at_zero = self.m.emit(op::F_ORD_EQUAL, &Type::Bool, &[y, zero]);
                self.m.emit(op::SELECT, &f, &[at_zero, quarter, div])
            }
            _ => return Err("not a float operation of slice 3".into()),
        };
        // GZ31w (R3): a 32-bit result flushes its denormals.
        let r = if d.size == 32 {
            self.flush_denormal(r)
        } else {
            r
        };
        self.write_float(&d, r, sat).ok_or_else(|| "dest".into())
    }

    /// G2832 (card #3680): the second step of a division of halves, `a` times
    /// the reciprocal `b`, for a result of 16 bits. The Metal compiler sets bit
    /// 47 of that `fmul`. The instruction clears the last bit of the 32-bit
    /// product before it rounds to the half, so a product one step above the
    /// middle of two halves goes to the even one. Measured on a real M1 with
    /// `tie` of `hv/scripts/macos-m1-bits`: 3,003 products next to a middle, all
    /// of them so. A result of 32 bits is the plain product.
    fn quotient(&mut self, a: Id, b: Id) -> Id {
        let u = u32_type();
        let p = self.m.emit(op::F_MUL, &Type::Float, &[a, b]);
        let bits = self.m.emit(op::BITCAST, &u, &[p]);
        let kept = self.m.constant_u32(!1);
        let bits = self.m.emit(op::BITWISE_AND, &u, &[bits, kept]);
        self.m.emit(op::BITCAST, &Type::Float, &[bits])
    }

    /// G2830 (card #3680): the last step of `pow(x, y)`, where `z` is
    /// `exp2(y * log2(|x|))`. The Metal compiler ends each `pow` of two
    /// variables with an `ffma` whose bit 52 is set. That instruction does not
    /// add: it gives `z` the sign and the special values of a power. Measured
    /// on a real M1 with `pow_*` of `hv/scripts/macos-m1-bits`, over all
    /// combinations of 16 values of `x`, 24 of `y` and 6 of `z`:
    ///
    /// - 1 for an `x` of 1, a `y` of 0 (a denormal is 0) and -1 to an
    ///   infinite power, whatever the other source is
    /// - `x` for a `y` of 1
    /// - for an `x` with its sign set, `-z` where `y` is an odd whole number,
    ///   and a NaN where `y` is finite and not whole and `x` is finite and not 0
    /// - else `z`, also where `x` or `y` is a NaN.
    fn power(&mut self, x: Id, y: Id, z: Id) -> Id {
        let (u, b, f) = (u32_type(), Type::Bool, Type::Float);
        let [x_bits, y_bits] = [x, y].map(|v| self.m.emit(op::BITCAST, &u, &[v]));
        let magnitude = self.m.constant_u32(0x7fff_ffff);
        let [x_size, y_size] =
            [x_bits, y_bits].map(|v| self.m.emit(op::BITWISE_AND, &u, &[v, magnitude]));
        let [one, half, nan] = [1.0, 0.5, f32::NAN].map(|v| self.m.constant_f32(v));
        let [one_bits, minus_one, least, infinite, sign] = [
            0x3f80_0000,
            0xbf80_0000,
            0x0080_0000,
            0x7f80_0000,
            0x8000_0000,
        ]
        .map(|v| self.m.constant_u32(v));
        let mut is = |opcode: u16, p: Id, q: Id| self.m.emit(opcode, &b, &[p, q]);

        let x_is_one = is(op::I_EQUAL, x_bits, one_bits);
        let y_is_zero = is(op::U_LESS_THAN, y_size, least);
        let x_is_minus_one = is(op::I_EQUAL, x_bits, minus_one);
        let y_is_infinite = is(op::I_EQUAL, y_size, infinite);
        let root = is(op::LOGICAL_AND, x_is_minus_one, y_is_infinite);
        let gives_one = is(op::LOGICAL_OR, x_is_one, y_is_zero);
        let gives_one = is(op::LOGICAL_OR, gives_one, root);

        let x_is_nan = is(op::U_GREATER_THAN, x_size, infinite);
        let y_is_one = is(op::I_EQUAL, y_bits, one_bits);
        let x_is_negative = is(op::U_GREATER_THAN_EQUAL, x_bits, sign);
        let x_is_small = is(op::U_LESS_THAN, x_size, least);
        let x_is_finite = is(op::U_LESS_THAN, x_size, infinite);
        let y_is_finite = is(op::U_LESS_THAN, y_size, infinite);

        let whole = self.ext(num::GLSL_FLOOR, &[y]);
        let halved = self.m.emit(op::F_MUL, &f, &[y, half]);
        let whole_half = self.ext(num::GLSL_FLOOR, &[halved]);
        let y_is_whole = self.m.emit(op::F_ORD_EQUAL, &b, &[whole, y]);
        let y_is_even = self.m.emit(op::F_ORD_EQUAL, &b, &[whole_half, halved]);

        let not_even = self.m.emit(op::LOGICAL_NOT, &b, &[y_is_even]);
        let odd = self.m.emit(op::LOGICAL_AND, &b, &[y_is_whole, not_even]);
        let part = self.m.emit(op::LOGICAL_NOT, &b, &[y_is_whole]);
        let part = self.m.emit(op::LOGICAL_AND, &b, &[part, y_is_finite]);
        let x_not_small = self.m.emit(op::LOGICAL_NOT, &b, &[x_is_small]);
        let plain = self
            .m
            .emit(op::LOGICAL_AND, &b, &[x_not_small, x_is_finite]);
        let no_power = self.m.emit(op::LOGICAL_AND, &b, &[part, plain]);

        let minus_z = self.m.emit(op::F_NEGATE, &f, &[z]);
        let signed = self.m.emit(op::SELECT, &f, &[odd, minus_z, z]);
        let signed = self.m.emit(op::SELECT, &f, &[no_power, nan, signed]);
        let x_is_number = self.m.emit(op::LOGICAL_NOT, &b, &[x_is_nan]);
        let turns = self
            .m
            .emit(op::LOGICAL_AND, &b, &[x_is_negative, x_is_number]);
        let r = self.m.emit(op::SELECT, &f, &[turns, signed, z]);
        let is_x = self.m.emit(op::LOGICAL_AND, &b, &[y_is_one, x_is_number]);
        let r = self.m.emit(op::SELECT, &f, &[is_x, x, r]);
        self.m.emit(op::SELECT, &f, &[gives_one, one, r])
    }

    /// GZ31w (R3): `f` with a denormal as the zero of its sign. The AGX's
    /// float instructions flush 32-bit denormals (Mesa's
    /// `agx_nir_lower_fminmax.c`, read for facts under D3: "AGX generally
    /// flushes FP32 denorms"), and Mesa's compiler relies on it: an `fmin`
    /// or `fmax` is an `fcmpsel`, which does not flush, followed by an
    /// `fadd` of -0.0 that does. The host keeps denormals, so the
    /// translation flushes the result of each float operation of 32 bits.
    /// Its sources are as the host takes them (Vulkan lets a flushing
    /// implementation keep a denormal source).
    pub(super) fn flush_denormal(&mut self, f: Id) -> Id {
        let u = u32_type();
        let bits = self.m.emit(op::BITCAST, &u, &[f]);
        let exp = self.m.constant_u32(0x7f80_0000);
        let sign = self.m.constant_u32(0x8000_0000);
        let zero = self.m.constant_u32(0);
        let e = self.m.emit(op::BITWISE_AND, &u, &[bits, exp]);
        let small = self.m.emit(op::I_EQUAL, &Type::Bool, &[e, zero]);
        let signed_zero = self.m.emit(op::BITWISE_AND, &u, &[bits, sign]);
        let r = self.m.emit(op::SELECT, &u, &[small, signed_zero, bits]);
        self.m.emit(op::BITCAST, &Type::Float, &[r])
    }

    /// GZ31p (M5): `a * b + c` of three halves (as exact floats) as a float
    /// that [`Self::float_to_half`] rounds to the half nearest the exact
    /// value, as the AGX's `hfma` does. The product of two halves is exact
    /// in a float, so a float fma rounds only the sum, but that rounding
    /// and the half's after it are two: a sum just past a half's midpoint
    /// that the float rounds onto the midpoint then rounds to even. The
    /// sum is rounded to odd instead (its error by Knuth's two-sum, the
    /// float moved one place toward the exact value where it is inexact
    /// and even), which a later rounding to 13 bits fewer rounds
    /// correctly. Each operation is `NoContraction`, which keeps the host
    /// from fusing or reordering the two-sum.
    ///
    /// With [`Bindings::native_half_fma`] the host does it in one operation.
    pub(super) fn half_fma(&mut self, a: Id, b: Id, c: Id) -> Id {
        let f = Type::Float;
        if self.bindings.native_halves && self.bindings.native_half_fma {
            let halves = [a, b, c].map(|x| self.convert_half(&Type::Half, x));
            let r = self.m.emit(op::FMA_KHR, &Type::Half, &halves);
            // Else the host may join it with the operations around it.
            self.m.decorate(r, num::DEC_NO_CONTRACTION, &[]);
            return self.convert_half(&f, r);
        }
        let u = u32_type();
        let bool_ = Type::Bool;
        let exact = |tx: &mut Self, opcode: u16, x: Id, y: Id| {
            let r = tx.m.emit(opcode, &f, &[x, y]);
            tx.m.decorate(r, num::DEC_NO_CONTRACTION, &[]);
            r
        };
        let p = exact(self, op::F_MUL, a, b);
        let s = exact(self, op::F_ADD, p, c);
        let bb = exact(self, op::F_SUB, s, p);
        let sa = exact(self, op::F_SUB, s, bb);
        let ea = exact(self, op::F_SUB, p, sa);
        let eb = exact(self, op::F_SUB, c, bb);
        let err = exact(self, op::F_ADD, ea, eb);
        let zero = self.m.constant_f32(0.0);
        let nothing = self.m.emit(op::F_ORD_EQUAL, &bool_, &[err, zero]);
        let inf = self.m.emit(op::IS_INF, &bool_, &[s]);
        let nan = self.m.emit(op::IS_NAN, &bool_, &[s]);
        let special = self.m.emit(op::LOGICAL_OR, &bool_, &[inf, nan]);
        let keep = self.m.emit(op::LOGICAL_OR, &bool_, &[nothing, special]);
        let bits = self.m.emit(op::BITCAST, &u, &[s]);
        let one = self.m.constant_u32(1);
        let low = self.m.emit(op::BITWISE_AND, &u, &[bits, one]);
        let odd = self.m.emit(op::I_EQUAL, &bool_, &[low, one]);
        let keep = self.m.emit(op::LOGICAL_OR, &bool_, &[keep, odd]);
        // Away from zero where the error has the sum's sign.
        let err_bits = self.m.emit(op::BITCAST, &u, &[err]);
        let signs = self.m.emit(op::BITWISE_XOR, &u, &[bits, err_bits]);
        let sign = self.m.constant_u32(0x8000_0000);
        let signs = self.m.emit(op::BITWISE_AND, &u, &[signs, sign]);
        let zero_u = self.m.constant_u32(0);
        let away = self.m.emit(op::I_EQUAL, &bool_, &[signs, zero_u]);
        let up = self.m.emit(op::I_ADD, &u, &[bits, one]);
        let down = self.m.emit(op::I_SUB, &u, &[bits, one]);
        let moved = self.m.emit(op::SELECT, &u, &[away, up, down]);
        let r = self.m.emit(op::SELECT, &u, &[keep, bits, moved]);
        self.m.emit(op::BITCAST, &f, &[r])
    }
}

#[cfg(test)]
#[path = "alu_tests.rs"]
mod tests;
