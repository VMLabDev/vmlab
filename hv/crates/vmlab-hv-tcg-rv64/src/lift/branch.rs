//! The jumps and the conditional branches (RV64I). Each ends its block
//! (DESIGN.md G3a: a conditional branch compares two registers and is one
//! select of the next PC).
//!
//! Sources read: L2 (volume I, "Control Transfer Instructions"). The
//! lockstep against the Sail model (O1) checks every case.

use super::builder::Builder;
use crate::decode::{Instruction, Mnemonic};
use vmlab_hv_tcg_ir::native::Binary;

pub fn lift(b: &mut Builder, insn: &Instruction) {
    use Mnemonic::*;
    let link = b.fall_through();
    match insn.mnemonic {
        Jal => {
            let target = b.constant(b.pc.wrapping_add(insn.imm as u64));
            b.set_x(insn.rd, link);
            b.jump(target);
        }
        Jalr => {
            // The target is read before the link is written: rd may be rs1.
            let base = b.x(insn.rs1);
            let offset = b.constant(insn.imm as u64);
            let sum = b.bin(Binary::Add, base, offset);
            let clear = b.constant(!1);
            let target = b.bin(Binary::And, sum, clear);
            b.set_x(insn.rd, link);
            b.jump(target);
        }
        _ => {
            let x = b.x(insn.rs1);
            let y = b.x(insn.rs2);
            let taken = match insn.mnemonic {
                Beq => b.compare(Binary::Equal, x, y),
                Bne => b.compare(Binary::NotEqual, x, y),
                Blt => b.less_signed(x, y),
                Bge => {
                    let less = b.less_signed(x, y);
                    b.unary_ty(
                        vmlab_hv_tcg_ir::native::ScalarType::Bool,
                        vmlab_hv_tcg_ir::native::Unary::BoolNot,
                        less,
                    )
                }
                Bltu => b.compare(Binary::LessUnsigned, x, y),
                Bgeu => b.compare(Binary::LessEqualUnsigned, y, x),
                other => unreachable!("not a branch: {other:?}"),
            };
            let target = b.constant(b.pc.wrapping_add(insn.imm as u64));
            let next = b.select(taken, target, link);
            b.jump(next);
        }
    }
}
