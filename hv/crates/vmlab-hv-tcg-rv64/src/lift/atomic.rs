//! The instructions of A inside a block (phase 3c C2, DESIGN.md H1a): `lr`,
//! `sc` and the AMOs as one effect each (`Builder::atomic`), which the
//! interpreter runs and compiled code calls directly (`exec::atomic`, the
//! same Rust function). A refused or misaligned access stops the block at
//! its instruction. `sc` and the AMOs write memory, so they end their block
//! after them, as a store does (R6); `lr` does not.
//!
//! Sources read: L2 (volume I, "A" Extension for Atomic Instructions).
//! This file holds no instruction semantics beyond the operands.

use super::builder::Builder;
use crate::decode::{Instruction, Mnemonic};

/// The instructions of A, by the code of their effect (`Event::AtomicMemory`'s
/// `op`).
pub const MNEMONICS: [Mnemonic; 22] = {
    use Mnemonic::*;
    [
        LrW, LrD, ScW, ScD, AmoswapW, AmoswapD, AmoaddW, AmoaddD, AmoxorW, AmoxorD, AmoandW,
        AmoandD, AmoorW, AmoorD, AmominW, AmominD, AmomaxW, AmomaxD, AmominuW, AmominuD, AmomaxuW,
        AmomaxuD,
    ]
};

/// The code of the instruction of A `m`.
fn code(m: Mnemonic) -> u8 {
    MNEMONICS
        .iter()
        .position(|known| *known == m)
        .unwrap_or_else(|| unreachable!("not an instruction of A: {m:?}")) as u8
}

/// The bytes of the access of the instruction of A `m`.
pub fn bytes(m: Mnemonic) -> u8 {
    // The `.w` forms are the even codes.
    if code(m).is_multiple_of(2) { 4 } else { 8 }
}

pub fn lift(b: &mut Builder, insn: &Instruction) {
    use Mnemonic::*;
    let address = b.x(insn.rs1);
    let source = b.x(insn.rs2);
    let lr = matches!(insn.mnemonic, LrW | LrD);
    let value = b.atomic(
        address,
        source,
        bytes(insn.mnemonic),
        code(insn.mnemonic),
        !lr,
    );
    b.set_x(insn.rd, value);
    if !lr {
        let next = b.fall_through();
        b.jump(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_w_forms_are_four_bytes_and_the_d_forms_eight() {
        for m in MNEMONICS {
            let name = format!("{m:?}");
            let expected = if name.ends_with('W') { 4 } else { 8 };
            assert_eq!(bytes(m), expected, "{name}");
            assert_eq!(MNEMONICS[usize::from(code(m))], m);
        }
    }
}
