//! The loads and stores of RV64I on the flat address space of card C1: the
//! physical address is the register plus the offset. Translation, PMP and
//! the misaligned cases of the model come with cards C2 and C4.
//!
//! Sources read: L2 (volume I, "Load and Store Instructions").

use super::builder::Builder;
use crate::decode::{Instruction, Mnemonic};
use vmlab_hv_tcg_ir::native::{Binary, Unary};

pub fn lift(b: &mut Builder, insn: &Instruction) {
    use Mnemonic::*;
    let base = b.x(insn.rs1);
    let offset = b.constant(insn.imm as u64);
    let address = b.bin(Binary::Add, base, offset);
    let (bytes, signed) = match insn.mnemonic {
        Lb => (1, true),
        Lh => (2, true),
        Lw => (4, true),
        Ld => (8, false),
        Lbu => (1, false),
        Lhu => (2, false),
        Lwu => (4, false),
        Sb => (1, false),
        Sh => (2, false),
        Sw => (4, false),
        Sd => (8, false),
        other => unreachable!("not a load or a store: {other:?}"),
    };
    if matches!(insn.mnemonic, Sb | Sh | Sw | Sd) {
        let value = b.x(insn.rs2);
        b.store(address, value, bytes);
        // A store ends its block, so that a store into the code of the block
        // is seen by the code stamps of the next one (R6).
        let next = b.fall_through();
        b.jump(next);
        return;
    }
    let raw = b.load(address, bytes);
    let value = if signed {
        b.unary(Unary::SignExtend(u16::from(bytes) * 8), raw)
    } else {
        b.unary(Unary::Truncate(64), raw)
    };
    b.set_x(insn.rd, value);
}
