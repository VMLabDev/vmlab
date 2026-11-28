//! The lifters of F and D (DESIGN.md G3c, R7), with the compressed FP loads
//! and stores that `compressed.rs` expands to `fld` and `fsd`, and the
//! accesses of `fflags`, `frm` and `fcsr`.
//!
//! The values live NaN-boxed in 64-bit slots. A single is read through the
//! model's `nan_unbox` (a register that does not hold a boxed single reads
//! as the canonical NaN) except by `fsw` and `fmv.x.w`, and written through
//! `nan_box`. The operations are helper calls (`helpers::fp`). FS follows
//! the model exactly: a write of an FP register sets it to Dirty, an
//! accrual of flags sets it only when `fflags` changes (the
//! `Fflags_Dirty_Precise` policy of `rv64-3b.json`), and a write of an FP
//! CSR always. The model decodes an FP instruction only while FS is not
//! Off, and makes a dynamic rounding mode with a reserved `frm` an Illegal
//! Instruction: both are guards here.
//!
//! Sources read: L1 (`fext_insts.sail`, `dext_insts.sail`,
//! `fdext_regs.sail`, `fdext_control.sail`, `zcd_insts.sail` of the pinned
//! sail-riscv), L2 (volume I, "F" and "D" Standard Extensions, "Zicsr").

use super::builder::{Builder, Stop};
use crate::decode::{Instruction, Mnemonic};
use crate::helpers::fp::{self as helpers, FLAGGED};
use crate::state::{MSTATUS_FP_DIRTY, MSTATUS_FS};
use vmlab_hv_tcg_ir::native::{Binary, ScalarId, ScalarType, Unary};

const SIGN_S: u64 = 1 << 31;
const SIGN_D: u64 = 1 << 63;
const CANONICAL_S: u64 = 0x7fc0_0000;
const BOX: u64 = 0xffff_ffff_0000_0000;

/// The rounding mode field that names the dynamic mode, `frm`.
const DYNAMIC: u32 = 7;

/// Stop at this instruction with an Illegal Instruction unless FS is on:
/// once per block (`Builder::fp_checked`).
fn enabled(b: &mut Builder, raw: u32) {
    if b.fp_checked {
        return;
    }
    let status = b.mstatus();
    let fs_mask = b.constant(MSTATUS_FS);
    let fs = b.bin(Binary::And, status, fs_mask);
    let zero = b.constant(0);
    let on = b.compare(Binary::NotEqual, fs, zero);
    b.guard(on, Stop::Illegal(raw));
    b.fp_checked = true;
}

/// The rounding mode of `insn`: its field, or `frm` for the dynamic mode,
/// which must name a mode.
fn rounding(b: &mut Builder, insn: &Instruction, raw: u32) -> ScalarId {
    if insn.extra != DYNAMIC {
        return b.constant(u64::from(insn.extra));
    }
    let fcsr = b.fcsr();
    let five = b.constant(5);
    let shifted = b.bin(Binary::ShiftRight, fcsr, five);
    let seven = b.constant(7);
    let frm = b.bin(Binary::And, shifted, seven);
    let four = b.constant(4);
    let valid = b.compare(Binary::LessEqualUnsigned, frm, four);
    b.guard(valid, Stop::Illegal(raw));
    frm
}

/// The single in `fn`: its low 32 bits where the high 32 are all ones,
/// else the canonical NaN.
fn single(b: &mut Builder, n: u8) -> ScalarId {
    let value = b.f(n);
    let thirty_two = b.constant(32);
    let high = b.bin(Binary::ShiftRight, value, thirty_two);
    let ones = b.constant(0xffff_ffff);
    let boxed = b.compare(Binary::Equal, high, ones);
    let low = b.zext32(value);
    let canonical = b.constant(CANONICAL_S);
    b.select(boxed, low, canonical)
}

/// Set FS to Dirty.
fn dirty(b: &mut Builder) {
    let status = b.mstatus();
    let bits = b.constant(MSTATUS_FP_DIRTY);
    let status = b.bin(Binary::Or, status, bits);
    b.set_mstatus(status);
}

/// Write the single `value` (zero-extended) to `fd`, boxed.
fn set_single(b: &mut Builder, n: u8, value: ScalarId) {
    let ones = b.constant(BOX);
    let boxed = b.bin(Binary::Or, value, ones);
    b.set_f(n, boxed);
    dirty(b);
}

fn set_double(b: &mut Builder, n: u8, value: ScalarId) {
    b.set_f(n, value);
    dirty(b);
}

/// OR `flags` into `fflags`; FS becomes Dirty where that changes `fflags`.
fn accrue(b: &mut Builder, flags: ScalarId) {
    let old = b.fcsr();
    let new = b.bin(Binary::Or, old, flags);
    b.set_fcsr(new);
    let changed = b.compare(Binary::NotEqual, new, old);
    let status = b.mstatus();
    let bits = b.constant(MSTATUS_FP_DIRTY);
    let set = b.bin(Binary::Or, status, bits);
    let status = b.select(changed, set, status);
    b.set_mstatus(status);
}

/// The value and the flags of a `FLAGGED` result.
fn split(b: &mut Builder, result: ScalarId) -> (ScalarId, ScalarId) {
    let value = b.block.graph.slice(result, 0, 64);
    let flags = b.block.graph.slice(result, 64, 5);
    let flags = b.unary(Unary::Truncate(64), flags);
    (value, flags)
}

/// The SoftFloat operation `name` on the words of `words` (`SOFTFLOAT`).
fn softfloat(b: &mut Builder, name: &str, words: [ScalarId; 4]) -> (ScalarId, ScalarId) {
    let operation = b.constant(helpers::operation(name));
    let [w0, w1, w2, w3] = words;
    let result = b.call(FLAGGED, &helpers::SOFTFLOAT, &[operation, w0, w1, w2, w3]);
    split(b, result)
}

fn negate(b: &mut Builder, value: ScalarId, sign: u64) -> ScalarId {
    let sign = b.constant(sign);
    b.bin(Binary::Xor, value, sign)
}

pub fn lift(b: &mut Builder, insn: &Instruction, raw: u32) {
    use Mnemonic::*;
    enabled(b, raw);
    let m = insn.mnemonic;
    let double = matches!(
        m,
        Fld | Fsd
            | FmaddD
            | FmsubD
            | FnmsubD
            | FnmaddD
            | FaddD
            | FsubD
            | FmulD
            | FdivD
            | FsqrtD
            | FsgnjD
            | FsgnjnD
            | FsgnjxD
            | FminD
            | FmaxD
            | FeqD
            | FltD
            | FleD
            | FclassD
            | FcvtWD
            | FcvtWuD
            | FcvtLD
            | FcvtLuD
            | FmvXD
            | FcvtDW
            | FcvtDWu
            | FcvtDL
            | FcvtDLu
            | FmvDX
    );
    // The operand `fn` in the format of the instruction.
    let operand = |b: &mut Builder, n: u8| if double { b.f(n) } else { single(b, n) };
    let set = |b: &mut Builder, n: u8, value: ScalarId| {
        if double {
            set_double(b, n, value);
        } else {
            set_single(b, n, value);
        }
    };
    let width = if double { "f64" } else { "f32" };
    let sign = if double { SIGN_D } else { SIGN_S };
    let zero = b.constant(0);
    match m {
        Flw | Fld => {
            let base = b.x(insn.rs1);
            let offset = b.constant(insn.imm as u64);
            let address = b.bin(Binary::Add, base, offset);
            let raw_value = b.load(address, if double { 8 } else { 4 });
            let value = b.unary(Unary::Truncate(64), raw_value);
            set(b, insn.rd, value);
        }
        Fsw | Fsd => {
            let base = b.x(insn.rs1);
            let offset = b.constant(insn.imm as u64);
            let address = b.bin(Binary::Add, base, offset);
            // The raw bits of the register: `fsw` does not unbox.
            let value = b.f(insn.rs2);
            b.store(address, value, if double { 8 } else { 4 });
            // A store ends its block, as an integer store does (R6).
            let next = b.fall_through();
            b.jump(next);
        }
        FaddS | FsubS | FmulS | FdivS | FaddD | FsubD | FmulD | FdivD => {
            let operation = match m {
                FaddS | FaddD => "Add",
                FsubS | FsubD => "Sub",
                FmulS | FmulD => "Mul",
                _ => "Div",
            };
            let a = operand(b, insn.rs1);
            let c = operand(b, insn.rs2);
            let rm = rounding(b, insn, raw);
            let (value, flags) =
                softfloat(b, &format!("zriscv_{width}{operation}"), [rm, a, c, zero]);
            accrue(b, flags);
            set(b, insn.rd, value);
        }
        FmaddS | FmsubS | FnmsubS | FnmaddS | FmaddD | FmsubD | FnmsubD | FnmaddD => {
            let mut a = operand(b, insn.rs1);
            let c = operand(b, insn.rs2);
            let mut d = operand(b, insn.rs3);
            if matches!(m, FnmsubS | FnmaddS | FnmsubD | FnmaddD) {
                a = negate(b, a, sign);
            }
            if matches!(m, FmsubS | FnmaddS | FmsubD | FnmaddD) {
                d = negate(b, d, sign);
            }
            let rm = rounding(b, insn, raw);
            let (value, flags) = softfloat(b, &format!("zriscv_{width}MulAdd"), [rm, a, c, d]);
            accrue(b, flags);
            set(b, insn.rd, value);
        }
        FsqrtS | FsqrtD => {
            let a = operand(b, insn.rs1);
            let rm = rounding(b, insn, raw);
            let (value, flags) = softfloat(b, &format!("zriscv_{width}Sqrt"), [rm, a, zero, zero]);
            accrue(b, flags);
            set(b, insn.rd, value);
        }
        FcvtWS | FcvtWuS | FcvtLS | FcvtLuS | FcvtWD | FcvtWuD | FcvtLD | FcvtLuD => {
            let (to, word) = match m {
                FcvtWS | FcvtWD => ("I32", true),
                FcvtWuS | FcvtWuD => ("Ui32", true),
                FcvtLS | FcvtLD => ("I64", false),
                _ => ("Ui64", false),
            };
            let a = operand(b, insn.rs1);
            let rm = rounding(b, insn, raw);
            let (value, flags) =
                softfloat(b, &format!("zriscv_{width}To{to}"), [rm, a, zero, zero]);
            accrue(b, flags);
            // The 32-bit results, unsigned ones too, are sign-extended.
            let value = if word { b.sext32(value) } else { value };
            b.set_x(insn.rd, value);
        }
        FcvtSW | FcvtSWu | FcvtSL | FcvtSLu | FcvtDW | FcvtDWu | FcvtDL | FcvtDLu => {
            let from = match m {
                FcvtSW | FcvtDW => "i32",
                FcvtSWu | FcvtDWu => "ui32",
                FcvtSL | FcvtDL => "i64",
                _ => "ui64",
            };
            let to = if double { "F64" } else { "F32" };
            // The wrapper takes the low 32 bits of a 32-bit source itself.
            let a = b.x(insn.rs1);
            let rm = rounding(b, insn, raw);
            let (value, flags) = softfloat(b, &format!("zriscv_{from}To{to}"), [rm, a, zero, zero]);
            accrue(b, flags);
            set(b, insn.rd, value);
        }
        FcvtSD => {
            let a = b.f(insn.rs1);
            let rm = rounding(b, insn, raw);
            let (value, flags) = softfloat(b, "zriscv_f64ToF32", [rm, a, zero, zero]);
            accrue(b, flags);
            set_single(b, insn.rd, value);
        }
        FcvtDS => {
            let a = single(b, insn.rs1);
            let rm = rounding(b, insn, raw);
            let (value, flags) = softfloat(b, "zriscv_f32ToF64", [rm, a, zero, zero]);
            accrue(b, flags);
            set_double(b, insn.rd, value);
        }
        FeqS | FltS | FleS | FeqD | FltD | FleD => {
            let operation = match m {
                FeqS | FeqD => "Eq",
                FltS | FltD => "Lt",
                _ => "Le",
            };
            let a = operand(b, insn.rs1);
            let c = operand(b, insn.rs2);
            let (value, flags) =
                softfloat(b, &format!("zriscv_{width}{operation}"), [a, c, zero, zero]);
            accrue(b, flags);
            b.set_x(insn.rd, value);
        }
        FminS | FmaxS | FminD | FmaxD => {
            let a = operand(b, insn.rs1);
            let c = operand(b, insn.rs2);
            let kind = u64::from(matches!(m, FmaxS | FmaxD)) | u64::from(double) << 1;
            let kind = b.constant(kind);
            let result = b.call(FLAGGED, &helpers::MIN_MAX, &[kind, a, c]);
            let (value, flags) = split(b, result);
            accrue(b, flags);
            set(b, insn.rd, value);
        }
        FclassS | FclassD => {
            let a = operand(b, insn.rs1);
            let kind = b.constant(u64::from(double));
            let class = b.call(ScalarType::Bits(64), &helpers::CLASS, &[kind, a]);
            b.set_x(insn.rd, class);
        }
        FsgnjS | FsgnjnS | FsgnjxS | FsgnjD | FsgnjnD | FsgnjxD => {
            let a = operand(b, insn.rs1);
            let c = operand(b, insn.rs2);
            let sign_bit = b.constant(sign);
            let value = match m {
                FsgnjxS | FsgnjxD => {
                    let s = b.bin(Binary::And, c, sign_bit);
                    b.bin(Binary::Xor, a, s)
                }
                _ => {
                    let c = if matches!(m, FsgnjnS | FsgnjnD) {
                        negate(b, c, sign)
                    } else {
                        c
                    };
                    let s = b.bin(Binary::And, c, sign_bit);
                    let rest = b.constant(!sign & if double { u64::MAX } else { 0xffff_ffff });
                    let magnitude = b.bin(Binary::And, a, rest);
                    b.bin(Binary::Or, magnitude, s)
                }
            };
            set(b, insn.rd, value);
        }
        // The raw low 32 bits: `fmv.x.w` does not unbox.
        FmvXW => {
            let value = b.f(insn.rs1);
            let value = b.sext32(value);
            b.set_x(insn.rd, value);
        }
        FmvXD => {
            let value = b.f(insn.rs1);
            b.set_x(insn.rd, value);
        }
        FmvWX => {
            let value = b.x(insn.rs1);
            let value = b.zext32(value);
            set_single(b, insn.rd, value);
        }
        FmvDX => {
            let value = b.x(insn.rs1);
            set_double(b, insn.rd, value);
        }
        other => unreachable!("not an instruction of F or D: {other:?}"),
    }
}

/// `csrrw`, `csrrs`, `csrrc` and their immediate forms on `fflags` (1),
/// `frm` (2) and `fcsr` (3). They end their block (G3d). The model writes
/// a CSR for `csrrw` always, and for the set and clear forms when their
/// source is not `x0` or the immediate 0; a write of an FP CSR sets FS to
/// Dirty even where it changes nothing.
pub fn csr(b: &mut Builder, insn: &Instruction, raw: u32) {
    use Mnemonic::*;
    enabled(b, raw);
    let fcsr = b.fcsr();
    let read = match insn.extra {
        1 => {
            let mask = b.constant(0x1f);
            b.bin(Binary::And, fcsr, mask)
        }
        2 => {
            let five = b.constant(5);
            let shifted = b.bin(Binary::ShiftRight, fcsr, five);
            let seven = b.constant(7);
            b.bin(Binary::And, shifted, seven)
        }
        _ => fcsr,
    };
    let source = match insn.mnemonic {
        Csrrw | Csrrs | Csrrc => b.x(insn.rs1),
        _ => b.constant(insn.imm as u64),
    };
    let writes = match insn.mnemonic {
        Csrrw | Csrrwi => true,
        Csrrs | Csrrc => insn.rs1 != 0,
        _ => insn.imm != 0,
    };
    if writes {
        let value = match insn.mnemonic {
            Csrrw | Csrrwi => source,
            Csrrs | Csrrsi => b.bin(Binary::Or, read, source),
            _ => {
                let clear = b.unary(Unary::BitNot, source);
                b.bin(Binary::And, read, clear)
            }
        };
        let new = match insn.extra {
            1 => {
                let high = b.constant(0xe0);
                let kept = b.bin(Binary::And, fcsr, high);
                let low = b.constant(0x1f);
                let flags = b.bin(Binary::And, value, low);
                b.bin(Binary::Or, kept, flags)
            }
            2 => {
                let seven = b.constant(7);
                let mode = b.bin(Binary::And, value, seven);
                let five = b.constant(5);
                let mode = b.bin(Binary::ShiftLeft, mode, five);
                let low = b.constant(0x1f);
                let kept = b.bin(Binary::And, fcsr, low);
                b.bin(Binary::Or, mode, kept)
            }
            _ => {
                let byte = b.constant(0xff);
                b.bin(Binary::And, value, byte)
            }
        };
        b.set_fcsr(new);
        dirty(b);
    }
    b.set_x(insn.rd, read);
    let next = b.fall_through();
    b.jump(next);
}
