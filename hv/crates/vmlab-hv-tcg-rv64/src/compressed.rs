//! A 16-bit instruction of RV64C (Zca and Zcd) to the 32-bit instruction it
//! stands for, or Illegal (DESIGN.md G2c).
//!
//! Written by hand from the table "RVC opcode map" and the expansion of each
//! instruction in the chapter on the C extension of the RISC-V Instruction
//! Set Manual, volume I (`riscv/riscv-isa-manual`, CC-BY-4.0). The generated
//! Sail decoder of phase 3a is the oracle (`tests/decode_sail.rs`, every
//! 16-bit word).
//!
//! Sources read: L2. Not read: QEMU (X1), any GPL emulator (X2).
//!
//! A HINT encoding (a destination of `x0`, a zero immediate where the
//! manual names that a hint) expands to the instruction it stands for, which
//! is a no-operation. A reserved encoding is Illegal.

use crate::decode::{Instruction, Mnemonic};

fn bit(word: u16, n: u32) -> u32 {
    u32::from(word >> n) & 1
}

fn field(word: u16, low: u32, count: u32) -> u32 {
    (u32::from(word) >> low) & ((1 << count) - 1)
}

fn sign(value: u32, width: u32) -> i64 {
    let shift = 64 - width;
    ((u64::from(value) << shift) as i64) >> shift
}

/// A register of the compressed set `x8` to `x15`, from the three bits at
/// `low`.
fn creg(word: u16, low: u32) -> u8 {
    8 + field(word, low, 3) as u8
}

fn make(mnemonic: Mnemonic, rd: u8, rs1: u8, rs2: u8, imm: i64) -> Instruction {
    Instruction {
        mnemonic,
        rd,
        rs1,
        rs2,
        rs3: 0,
        imm,
        extra: 0,
        len: 2,
    }
}

/// The 6-bit signed immediate of CI: bit 12 and bits 6:2.
fn ci_imm(word: u16) -> i64 {
    sign((bit(word, 12) << 5) | field(word, 2, 5), 6)
}

/// The 6-bit shift amount of CI.
fn ci_shamt(word: u16) -> i64 {
    i64::from((bit(word, 12) << 5) | field(word, 2, 5))
}

/// The offset of C.LD, C.SD, C.FLD and C.FSD: uimm[5:3] in 12:10, uimm[7:6]
/// in 6:5.
fn cl_double(word: u16) -> i64 {
    i64::from((field(word, 10, 3) << 3) | (field(word, 5, 2) << 6))
}

/// The offset of C.LW and C.SW: uimm[5:3] in 12:10, uimm[2] in 6, uimm[6]
/// in 5.
fn cl_word(word: u16) -> i64 {
    i64::from((field(word, 10, 3) << 3) | (bit(word, 6) << 2) | (bit(word, 5) << 6))
}

/// The offset of C.J and C.JAL: offset[11|4|9:8|10|6|7|3:1|5] in 12:2.
fn cj_offset(word: u16) -> i64 {
    let value = (bit(word, 12) << 11)
        | (bit(word, 11) << 4)
        | (field(word, 9, 2) << 8)
        | (bit(word, 8) << 10)
        | (bit(word, 7) << 6)
        | (bit(word, 6) << 7)
        | (field(word, 3, 3) << 1)
        | (bit(word, 2) << 5);
    sign(value, 12)
}

/// The offset of C.BEQZ and C.BNEZ: offset[8|4:3] in 12:10,
/// offset[7:6|2:1|5] in 6:2.
fn cb_offset(word: u16) -> i64 {
    let value = (bit(word, 12) << 8)
        | (field(word, 10, 2) << 3)
        | (field(word, 5, 2) << 6)
        | (field(word, 3, 2) << 1)
        | (bit(word, 2) << 5);
    sign(value, 9)
}

/// Expand one 16-bit instruction (its low two bits are not `11`).
pub fn expand(word: u16) -> Instruction {
    use Mnemonic::*;
    let funct3 = field(word, 13, 3);
    let rd = field(word, 7, 5) as u8;
    let rs2 = field(word, 2, 5) as u8;
    let illegal = Instruction::illegal(2);
    match (word & 3, funct3) {
        // Quadrant 0
        (0, 0) => {
            // C.ADDI4SPN: nzuimm[5:4|9:6|2|3] in 12:5.
            let imm = (field(word, 11, 2) << 4)
                | (field(word, 7, 4) << 6)
                | (bit(word, 6) << 2)
                | (bit(word, 5) << 3);
            if imm == 0 {
                return illegal;
            }
            make(Addi, creg(word, 2), 2, 0, i64::from(imm))
        }
        (0, 1) => make(Fld, creg(word, 2), creg(word, 7), 0, cl_double(word)),
        (0, 2) => make(Lw, creg(word, 2), creg(word, 7), 0, cl_word(word)),
        (0, 3) => make(Ld, creg(word, 2), creg(word, 7), 0, cl_double(word)),
        (0, 5) => make(Fsd, 0, creg(word, 7), creg(word, 2), cl_double(word)),
        (0, 6) => make(Sw, 0, creg(word, 7), creg(word, 2), cl_word(word)),
        (0, 7) => make(Sd, 0, creg(word, 7), creg(word, 2), cl_double(word)),
        // Quadrant 1
        (1, 0) => make(Addi, rd, rd, 0, ci_imm(word)),
        (1, 1) => {
            if rd == 0 {
                return illegal;
            }
            make(Addiw, rd, rd, 0, ci_imm(word))
        }
        (1, 2) => make(Addi, rd, 0, 0, ci_imm(word)),
        (1, 3) if rd == 2 => {
            // C.ADDI16SP: nzimm[9] in 12, nzimm[4|6|8:7|5] in 6:2.
            let value = (bit(word, 12) << 9)
                | (bit(word, 6) << 4)
                | (bit(word, 5) << 6)
                | (field(word, 3, 2) << 7)
                | (bit(word, 2) << 5);
            if value == 0 {
                return illegal;
            }
            make(Addi, 2, 2, 0, sign(value, 10))
        }
        (1, 3) => {
            let imm = ci_imm(word);
            if imm == 0 {
                return illegal;
            }
            make(Lui, rd, 0, 0, imm << 12)
        }
        (1, 4) => {
            let r = creg(word, 7);
            match field(word, 10, 2) {
                0 => make(Srli, r, r, 0, ci_shamt(word)),
                1 => make(Srai, r, r, 0, ci_shamt(word)),
                2 => make(Andi, r, r, 0, ci_imm(word)),
                _ => {
                    let s = creg(word, 2);
                    let mnemonic = match (bit(word, 12), field(word, 5, 2)) {
                        (0, 0) => Sub,
                        (0, 1) => Xor,
                        (0, 2) => Or,
                        (0, 3) => And,
                        (1, 0) => Subw,
                        (1, 1) => Addw,
                        _ => return illegal,
                    };
                    make(mnemonic, r, r, s, 0)
                }
            }
        }
        (1, 5) => make(Jal, 0, 0, 0, cj_offset(word)),
        (1, 6) => make(Beq, 0, creg(word, 7), 0, cb_offset(word)),
        (1, 7) => make(Bne, 0, creg(word, 7), 0, cb_offset(word)),
        // Quadrant 2
        (2, 0) => make(Slli, rd, rd, 0, ci_shamt(word)),
        (2, 1) => {
            // C.FLDSP: uimm[5] in 12, uimm[4:3|8:6] in 6:2.
            let imm = (bit(word, 12) << 5) | (field(word, 5, 2) << 3) | (field(word, 2, 3) << 6);
            make(Fld, rd, 2, 0, i64::from(imm))
        }
        (2, 2) => {
            if rd == 0 {
                return illegal;
            }
            // C.LWSP: uimm[5] in 12, uimm[4:2|7:6] in 6:2.
            let imm = (bit(word, 12) << 5) | (field(word, 4, 3) << 2) | (field(word, 2, 2) << 6);
            make(Lw, rd, 2, 0, i64::from(imm))
        }
        (2, 3) => {
            if rd == 0 {
                return illegal;
            }
            let imm = (bit(word, 12) << 5) | (field(word, 5, 2) << 3) | (field(word, 2, 3) << 6);
            make(Ld, rd, 2, 0, i64::from(imm))
        }
        (2, 4) => match (bit(word, 12), rd, rs2) {
            (0, 0, 0) => illegal,
            (0, _, 0) => make(Jalr, 0, rd, 0, 0),
            (0, _, _) => make(Add, rd, 0, rs2, 0),
            (1, 0, 0) => make(Ebreak, 0, 0, 0, 0),
            (1, _, 0) => make(Jalr, 1, rd, 0, 0),
            _ => make(Add, rd, rd, rs2, 0),
        },
        (2, 5) => {
            // C.FSDSP: uimm[5:3|8:6] in 12:7.
            let imm = (field(word, 10, 3) << 3) | (field(word, 7, 3) << 6);
            make(Fsd, 0, 2, rs2, i64::from(imm))
        }
        (2, 6) => {
            // C.SWSP: uimm[5:2|7:6] in 12:7.
            let imm = (field(word, 9, 4) << 2) | (field(word, 7, 2) << 6);
            make(Sw, 0, 2, rs2, i64::from(imm))
        }
        (2, 7) => {
            let imm = (field(word, 10, 3) << 3) | (field(word, 7, 3) << 6);
            make(Sd, 0, 2, rs2, i64::from(imm))
        }
        _ => illegal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_expansions() {
        assert_eq!(expand(0x0000).mnemonic, Mnemonic::Illegal);
        let li = expand(0x4515); // c.li a0, 5
        assert_eq!(
            (li.mnemonic, li.rd, li.rs1, li.imm),
            (Mnemonic::Addi, 10, 0, 5)
        );
        let ret = expand(0x8082); // ret
        assert_eq!((ret.mnemonic, ret.rd, ret.rs1), (Mnemonic::Jalr, 0, 1));
        assert_eq!(expand(0x9002).mnemonic, Mnemonic::Ebreak);
        let mv = expand(0x852e); // c.mv a0, a1
        assert_eq!(
            (mv.mnemonic, mv.rd, mv.rs1, mv.rs2),
            (Mnemonic::Add, 10, 0, 11)
        );
        let j = expand(0xbff5); // c.j -4
        assert_eq!((j.mnemonic, j.imm), (Mnemonic::Jal, -4));
        let sp = expand(0x1141); // c.addi sp, -16
        assert_eq!((sp.mnemonic, sp.rd, sp.imm), (Mnemonic::Addi, 2, -16));
        assert_eq!(expand(0x1141).len, 2);
    }
}
