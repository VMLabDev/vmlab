//! The integer operations: RV64I arithmetic, logic and shifts, M, Zba, Zbb
//! and Zbs, all pure IR (DESIGN.md G3a).
//!
//! Sources read: L2 (volume I, "Integer Computational Instructions", the "M"
//! chapter with its table of division by zero and overflow, and the
//! "Bit-Manipulation" chapter with the operation of each instruction). The
//! lockstep against the Sail model (O1) checks every case, the boundary
//! values among them.

use super::builder::Builder;
use crate::decode::{Instruction, Mnemonic};
use vmlab_hv_tcg_ir::native::{Binary, ScalarId, ScalarType, Unary};

const B128: ScalarType = ScalarType::Bits(128);

pub fn lift(b: &mut Builder, insn: &Instruction) {
    use Mnemonic::*;
    let m = insn.mnemonic;
    let x = b.x(insn.rs1);
    // The second operand: rs2, or the immediate of an I-type instruction.
    let immediate = matches!(
        m,
        Addi | Slti
            | Sltiu
            | Xori
            | Ori
            | Andi
            | Slli
            | Srli
            | Srai
            | Addiw
            | Slliw
            | Srliw
            | Sraiw
            | Rori
            | Roriw
            | SlliUw
            | Bclri
            | Bexti
            | Binvi
            | Bseti
    );
    let y = if immediate {
        b.constant(insn.imm as u64)
    } else if m == Lui || m == Auipc {
        b.constant(0)
    } else {
        b.x(insn.rs2)
    };
    let value = match m {
        Lui => b.constant(insn.imm as u64),
        Auipc => b.code_address(b.pc.wrapping_add(insn.imm as u64)),
        Add | Addi => b.bin(Binary::Add, x, y),
        Sub => b.bin(Binary::Sub, x, y),
        Slt | Slti => {
            let less = b.less_signed(x, y);
            b.from_bool(less)
        }
        Sltu | Sltiu => {
            let less = b.compare(Binary::LessUnsigned, x, y);
            b.from_bool(less)
        }
        Xor | Xori => b.bin(Binary::Xor, x, y),
        Or | Ori => b.bin(Binary::Or, x, y),
        And | Andi => b.bin(Binary::And, x, y),
        Sll | Slli => {
            let s = amount(b, y, 63);
            b.bin(Binary::ShiftLeft, x, s)
        }
        Srl | Srli => {
            let s = amount(b, y, 63);
            b.bin(Binary::ShiftRight, x, s)
        }
        Sra | Srai => {
            let s = amount(b, y, 63);
            b.bin(Binary::ArithmeticShiftRight, x, s)
        }
        Addw | Addiw => {
            let sum = b.bin(Binary::Add, x, y);
            b.sext32(sum)
        }
        Subw => {
            let difference = b.bin(Binary::Sub, x, y);
            b.sext32(difference)
        }
        Sllw | Slliw => {
            let s = amount(b, y, 31);
            let shifted = b.bin(Binary::ShiftLeft, x, s);
            b.sext32(shifted)
        }
        Srlw | Srliw => {
            let s = amount(b, y, 31);
            let low = b.zext32(x);
            let shifted = b.bin(Binary::ShiftRight, low, s);
            b.sext32(shifted)
        }
        Sraw | Sraiw => {
            let s = amount(b, y, 31);
            let low = b.sext32(x);
            b.bin(Binary::ArithmeticShiftRight, low, s)
        }
        // M
        Mul => b.bin(Binary::Mul, x, y),
        Mulw => {
            let product = b.bin(Binary::Mul, x, y);
            b.sext32(product)
        }
        Mulh | Mulhsu | Mulhu => {
            let wide_x = if m == Mulhu {
                zext128(b, x)
            } else {
                sext128(b, x)
            };
            let wide_y = if m == Mulh {
                sext128(b, y)
            } else {
                zext128(b, y)
            };
            let product = b.bin_ty(B128, Binary::Mul, wide_x, wide_y);
            b.block.graph.slice(product, 64, 64)
        }
        Div | Rem => {
            let quotient = m == Div;
            divide_signed(b, x, y, quotient, 64)
        }
        Divw | Remw => {
            let quotient = m == Divw;
            divide_signed(b, x, y, quotient, 32)
        }
        Divu | Remu => divide_unsigned(b, x, y, m == Divu),
        Divuw | Remuw => {
            let lx = b.zext32(x);
            let ly = b.zext32(y);
            let result = divide_unsigned(b, lx, ly, m == Divuw);
            b.sext32(result)
        }
        // Zba
        Sh1add | Sh2add | Sh3add => {
            let n = match m {
                Sh1add => 1,
                Sh2add => 2,
                _ => 3,
            };
            let s = b.constant(n);
            let shifted = b.bin(Binary::ShiftLeft, x, s);
            b.bin(Binary::Add, shifted, y)
        }
        AddUw => {
            let low = b.zext32(x);
            b.bin(Binary::Add, low, y)
        }
        Sh1addUw | Sh2addUw | Sh3addUw => {
            let n = match m {
                Sh1addUw => 1,
                Sh2addUw => 2,
                _ => 3,
            };
            let low = b.zext32(x);
            let s = b.constant(n);
            let shifted = b.bin(Binary::ShiftLeft, low, s);
            b.bin(Binary::Add, shifted, y)
        }
        SlliUw => {
            let low = b.zext32(x);
            b.bin(Binary::ShiftLeft, low, y)
        }
        // Zbb
        Andn => {
            let not = b.unary(Unary::BitNot, y);
            b.bin(Binary::And, x, not)
        }
        Orn => {
            let not = b.unary(Unary::BitNot, y);
            b.bin(Binary::Or, x, not)
        }
        Xnor => {
            let xor = b.bin(Binary::Xor, x, y);
            b.unary(Unary::BitNot, xor)
        }
        Clz => b.unary(Unary::LeadingZeros(64), x),
        Ctz => b.unary(Unary::TrailingZeros(64), x),
        Cpop => b.unary(Unary::PopCount(64), x),
        Clzw => b.unary(Unary::LeadingZeros(32), x),
        Ctzw => b.unary(Unary::TrailingZeros(32), x),
        Cpopw => b.unary(Unary::PopCount(32), x),
        Max | Min | Maxu | Minu => {
            let less = if matches!(m, Max | Min) {
                b.less_signed(x, y)
            } else {
                b.compare(Binary::LessUnsigned, x, y)
            };
            if matches!(m, Min | Minu) {
                b.select(less, x, y)
            } else {
                b.select(less, y, x)
            }
        }
        SextB => b.unary(Unary::SignExtend(8), x),
        SextH => b.unary(Unary::SignExtend(16), x),
        ZextH => {
            let mask = b.constant(0xffff);
            b.bin(Binary::And, x, mask)
        }
        Rol | Ror | Rori => {
            let s = amount(b, y, 63);
            let sixty_four = b.constant(64);
            let back = b.bin(Binary::Sub, sixty_four, s);
            let (first, second) = if m == Rol {
                (Binary::ShiftLeft, Binary::ShiftRight)
            } else {
                (Binary::ShiftRight, Binary::ShiftLeft)
            };
            // A shift by 64 gives zero, so a rotation by zero is `x`.
            let a = b.bin(first, x, s);
            let c = b.bin(second, x, back);
            b.bin(Binary::Or, a, c)
        }
        Rolw | Rorw | Roriw => {
            let s = amount(b, y, 31);
            let low = b.zext32(x);
            let thirty_two = b.constant(32);
            let back = b.bin(Binary::Sub, thirty_two, s);
            let (first, second) = if m == Rolw {
                (Binary::ShiftLeft, Binary::ShiftRight)
            } else {
                (Binary::ShiftRight, Binary::ShiftLeft)
            };
            let a = b.bin(first, low, s);
            let c = b.bin(second, low, back);
            let rotated = b.bin(Binary::Or, a, c);
            b.sext32(rotated)
        }
        OrcB => {
            let mut result = None;
            for byte in 0..8u16 {
                let part = b.block.graph.slice(x, byte * 8, 8);
                let zero = b.block.graph.constant(ScalarType::Bits(8), 0);
                let set = b.compare(Binary::NotEqual, part, zero);
                let ones = b.block.graph.constant(ScalarType::Bits(8), 0xff);
                let value = b
                    .block
                    .graph
                    .select(ScalarType::Bits(8), set, ones, zero)
                    .expect("byte select");
                result = Some(match result {
                    None => value,
                    Some(low) => b.block.graph.concat(value, low, byte * 8, (byte + 1) * 8),
                });
            }
            result.expect("eight bytes")
        }
        Rev8 => b.unary(Unary::ReverseBytes(64), x),
        // Zbs
        Bclr | Bclri | Binv | Binvi | Bset | Bseti => {
            let s = amount(b, y, 63);
            let one = b.constant(1);
            let bit = b.bin(Binary::ShiftLeft, one, s);
            match m {
                Bclr | Bclri => {
                    let not = b.unary(Unary::BitNot, bit);
                    b.bin(Binary::And, x, not)
                }
                Binv | Binvi => b.bin(Binary::Xor, x, bit),
                _ => b.bin(Binary::Or, x, bit),
            }
        }
        Bext | Bexti => {
            let s = amount(b, y, 63);
            let shifted = b.bin(Binary::ShiftRight, x, s);
            let one = b.constant(1);
            b.bin(Binary::And, shifted, one)
        }
        other => unreachable!("not an integer operation: {other:?}"),
    };
    b.set_x(insn.rd, value);
}

/// A shift amount: the low bits of `y` under `mask`.
fn amount(b: &mut Builder, y: ScalarId, mask: u64) -> ScalarId {
    let mask = b.constant(mask);
    b.bin(Binary::And, y, mask)
}

fn sext128(b: &mut Builder, value: ScalarId) -> ScalarId {
    b.unary_ty(B128, Unary::SignExtend(64), value)
}

fn zext128(b: &mut Builder, value: ScalarId) -> ScalarId {
    b.unary_ty(B128, Unary::Truncate(128), value)
}

/// The signed quotient or remainder of the low `width` bits (32 or 64) of
/// `x` and `y`, sign-extended to 64 bits: division by zero gives all ones
/// or `x`, and the overflow of the most negative number by -1 gives that
/// number or zero. The division runs on 128 bits, where the overflow does
/// not happen, and with the divisor 1 in place of 0, which it does not
/// define.
fn divide_signed(
    b: &mut Builder,
    x: ScalarId,
    y: ScalarId,
    quotient: bool,
    width: u16,
) -> ScalarId {
    let wide_x = b.unary_ty(B128, Unary::SignExtend(width), x);
    let wide_y = b.unary_ty(B128, Unary::SignExtend(width), y);
    let zero = b.block.graph.constant(B128, 0);
    let is_zero = b.compare(Binary::Equal, wide_y, zero);
    let one = b.block.graph.constant(B128, 1);
    let divisor = b
        .block
        .graph
        .select(B128, is_zero, one, wide_y)
        .expect("128-bit select");
    let op = if quotient {
        Binary::DivideSigned
    } else {
        Binary::RemainderSigned
    };
    let result = b.bin_ty(B128, op, wide_x, divisor);
    let low = b.block.graph.slice(result, 0, 64);
    let low = if width == 32 { b.sext32(low) } else { low };
    let by_zero = if quotient {
        b.constant(u64::MAX)
    } else if width == 32 {
        b.sext32(x)
    } else {
        x
    };
    b.select(is_zero, by_zero, low)
}

/// The unsigned quotient or remainder of `x` and `y`: division by zero
/// gives all ones or `x`.
fn divide_unsigned(b: &mut Builder, x: ScalarId, y: ScalarId, quotient: bool) -> ScalarId {
    let zero = b.constant(0);
    let is_zero = b.compare(Binary::Equal, y, zero);
    let one = b.constant(1);
    let divisor = b.select(is_zero, one, y);
    let op = if quotient {
        Binary::DivideUnsigned
    } else {
        Binary::RemainderUnsigned
    };
    let result = b.bin(op, x, divisor);
    let by_zero = if quotient { b.constant(u64::MAX) } else { x };
    b.select(is_zero, by_zero, result)
}
