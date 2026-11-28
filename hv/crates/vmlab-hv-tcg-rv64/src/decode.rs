//! The opcode map of RV64GC with Zicsr, Zifencei, Zihintpause, Zba, Zbb and
//! Zbs, and the privileged instructions of M, S and U (DESIGN.md G2, G2a).
//!
//! Written by hand from the opcode tables of the RISC-V Instruction Set
//! Manual, volumes I and II (`riscv/riscv-isa-manual`, CC-BY-4.0: the tables
//! are copied as matches on fields, which is the attribution that licence
//! asks for). The generated Sail decoder of phase 3a is the oracle of this
//! file (G2b, `tests/decode_sail.rs`).
//!
//! Sources read: L2 (the opcode tables of volume I, chapters "RV32/64G
//! Instruction Set Listings" and "Bit-Manipulation", and the privileged
//! instruction table of volume II), L1 only through the outcome of the
//! decoder test. Not read: QEMU (X1), any GPL emulator (X2).
//!
//! An encoding outside G2 decodes to `Mnemonic::Illegal` (G3e): there is no
//! partial match.

/// The operation of an instruction. A 16-bit instruction is expanded to its
/// 32-bit form first (`compressed.rs`), so no variant names a compressed
/// instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mnemonic {
    Illegal,
    // RV64I
    Lui,
    Auipc,
    Jal,
    Jalr,
    Beq,
    Bne,
    Blt,
    Bge,
    Bltu,
    Bgeu,
    Lb,
    Lh,
    Lw,
    Ld,
    Lbu,
    Lhu,
    Lwu,
    Sb,
    Sh,
    Sw,
    Sd,
    Addi,
    Slti,
    Sltiu,
    Xori,
    Ori,
    Andi,
    Slli,
    Srli,
    Srai,
    Add,
    Sub,
    Sll,
    Slt,
    Sltu,
    Xor,
    Srl,
    Sra,
    Or,
    And,
    Addiw,
    Slliw,
    Srliw,
    Sraiw,
    Addw,
    Subw,
    Sllw,
    Srlw,
    Sraw,
    Fence,
    FenceTso,
    Pause,
    Ecall,
    Ebreak,
    // Zifencei
    FenceI,
    // Zicsr
    Csrrw,
    Csrrs,
    Csrrc,
    Csrrwi,
    Csrrsi,
    Csrrci,
    // M
    Mul,
    Mulh,
    Mulhsu,
    Mulhu,
    Div,
    Divu,
    Rem,
    Remu,
    Mulw,
    Divw,
    Divuw,
    Remw,
    Remuw,
    // A
    LrW,
    ScW,
    AmoswapW,
    AmoaddW,
    AmoxorW,
    AmoandW,
    AmoorW,
    AmominW,
    AmomaxW,
    AmominuW,
    AmomaxuW,
    LrD,
    ScD,
    AmoswapD,
    AmoaddD,
    AmoxorD,
    AmoandD,
    AmoorD,
    AmominD,
    AmomaxD,
    AmominuD,
    AmomaxuD,
    // F
    Flw,
    Fsw,
    FmaddS,
    FmsubS,
    FnmsubS,
    FnmaddS,
    FaddS,
    FsubS,
    FmulS,
    FdivS,
    FsqrtS,
    FsgnjS,
    FsgnjnS,
    FsgnjxS,
    FminS,
    FmaxS,
    FcvtWS,
    FcvtWuS,
    FcvtLS,
    FcvtLuS,
    FmvXW,
    FeqS,
    FltS,
    FleS,
    FclassS,
    FcvtSW,
    FcvtSWu,
    FcvtSL,
    FcvtSLu,
    FmvWX,
    // D
    Fld,
    Fsd,
    FmaddD,
    FmsubD,
    FnmsubD,
    FnmaddD,
    FaddD,
    FsubD,
    FmulD,
    FdivD,
    FsqrtD,
    FsgnjD,
    FsgnjnD,
    FsgnjxD,
    FminD,
    FmaxD,
    FcvtSD,
    FcvtDS,
    FeqD,
    FltD,
    FleD,
    FclassD,
    FcvtWD,
    FcvtWuD,
    FcvtLD,
    FcvtLuD,
    FmvXD,
    FcvtDW,
    FcvtDWu,
    FcvtDL,
    FcvtDLu,
    FmvDX,
    // Zba
    Sh1add,
    Sh2add,
    Sh3add,
    AddUw,
    Sh1addUw,
    Sh2addUw,
    Sh3addUw,
    SlliUw,
    // Zbb
    Andn,
    Orn,
    Xnor,
    Clz,
    Ctz,
    Cpop,
    Clzw,
    Ctzw,
    Cpopw,
    Max,
    Maxu,
    Min,
    Minu,
    SextB,
    SextH,
    ZextH,
    Rol,
    Ror,
    Rori,
    Rolw,
    Rorw,
    Roriw,
    OrcB,
    Rev8,
    // Zbs
    Bclr,
    Bclri,
    Bext,
    Bexti,
    Binv,
    Binvi,
    Bset,
    Bseti,
    // Privileged
    Sret,
    Mret,
    Wfi,
    SfenceVma,
}

/// The formats of the opcode map: which fields an instruction has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// rd, rs1, rs2.
    R,
    /// rd, rs1, rs2, rs3 and a rounding mode.
    R4,
    /// rd, rs1, a 12-bit signed immediate (or a shift amount).
    I,
    /// rs1, rs2, a 12-bit signed offset.
    S,
    /// rs1, rs2, a 13-bit signed even offset.
    B,
    /// rd and a 32-bit immediate whose low 12 bits are zero.
    U,
    /// rd and a 21-bit signed even offset.
    J,
    /// rd, rs1 and no other operand (the unary operations).
    Unary,
    /// rd, rs1 or a 5-bit immediate, a CSR number.
    Csr,
    /// rd, rs1, rs2 with the aq and rl bits.
    Atomic,
    /// No register operand that the lifter reads.
    System,
}

/// One decoded instruction. Fields that a format does not have are zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub mnemonic: Mnemonic,
    pub rd: u8,
    pub rs1: u8,
    pub rs2: u8,
    pub rs3: u8,
    /// The sign-extended immediate, the shift amount, the zero-extended
    /// immediate of a CSR instruction, or the bit number of Zbs.
    pub imm: i64,
    /// The CSR number, the rounding mode of an FP instruction, the
    /// `fm:pred:succ` bits of a fence, or `aq << 1 | rl` of an atomic.
    pub extra: u32,
    /// The length in bytes: 2 for an expanded compressed instruction, else 4.
    pub len: u8,
}

impl Instruction {
    pub const fn illegal(len: u8) -> Self {
        Self {
            mnemonic: Mnemonic::Illegal,
            rd: 0,
            rs1: 0,
            rs2: 0,
            rs3: 0,
            imm: 0,
            extra: 0,
            len,
        }
    }
}

impl Mnemonic {
    pub fn format(self) -> Format {
        use Mnemonic::*;
        match self {
            Lui | Auipc => Format::U,
            Jal => Format::J,
            Beq | Bne | Blt | Bge | Bltu | Bgeu => Format::B,
            Sb | Sh | Sw | Sd | Fsw | Fsd => Format::S,
            Jalr | Lb | Lh | Lw | Ld | Lbu | Lhu | Lwu | Addi | Slti | Sltiu | Xori | Ori
            | Andi | Slli | Srli | Srai | Addiw | Slliw | Srliw | Sraiw | Flw | Fld | Rori
            | Roriw | SlliUw | Bclri | Bexti | Binvi | Bseti => Format::I,
            Csrrw | Csrrs | Csrrc | Csrrwi | Csrrsi | Csrrci => Format::Csr,
            LrW | ScW | AmoswapW | AmoaddW | AmoxorW | AmoandW | AmoorW | AmominW | AmomaxW
            | AmominuW | AmomaxuW | LrD | ScD | AmoswapD | AmoaddD | AmoxorD | AmoandD | AmoorD
            | AmominD | AmomaxD | AmominuD | AmomaxuD => Format::Atomic,
            FmaddS | FmsubS | FnmsubS | FnmaddS | FmaddD | FmsubD | FnmsubD | FnmaddD => Format::R4,
            Clz | Ctz | Cpop | Clzw | Ctzw | Cpopw | SextB | SextH | ZextH | OrcB | Rev8
            | FsqrtS | FsqrtD | FcvtWS | FcvtWuS | FcvtLS | FcvtLuS | FmvXW | FclassS | FcvtSW
            | FcvtSWu | FcvtSL | FcvtSLu | FmvWX | FcvtSD | FcvtDS | FclassD | FcvtWD | FcvtWuD
            | FcvtLD | FcvtLuD | FmvXD | FcvtDW | FcvtDWu | FcvtDL | FcvtDLu | FmvDX => {
                Format::Unary
            }
            Illegal | Fence | FenceTso | Pause | Ecall | Ebreak | FenceI | Sret | Mret | Wfi => {
                Format::System
            }
            _ => Format::R,
        }
    }

    /// Whether the integer core of card C1 lifts it: RV64I without the
    /// system instructions, M, Zba, Zbb, Zbs, and the loads and stores of
    /// the flat address space.
    pub fn is_integer(self) -> bool {
        !matches!(
            self.format(),
            Format::Csr | Format::Atomic | Format::System | Format::R4
        ) && !self.is_fp()
            && self != Mnemonic::SfenceVma
    }

    /// An instruction of F or D.
    pub fn is_fp(self) -> bool {
        (Mnemonic::Flw as u16..=Mnemonic::FmvDX as u16).contains(&(self as u16))
    }
}

fn bits(word: u32, low: u32, count: u32) -> u32 {
    (word >> low) & ((1 << count) - 1)
}

fn sign(value: u32, width: u32) -> i64 {
    let shift = 64 - width;
    ((u64::from(value) << shift) as i64) >> shift
}

/// The I-type immediate.
pub fn imm_i(word: u32) -> i64 {
    sign(word >> 20, 12)
}

/// The S-type immediate.
pub fn imm_s(word: u32) -> i64 {
    sign((bits(word, 25, 7) << 5) | bits(word, 7, 5), 12)
}

/// The B-type offset.
pub fn imm_b(word: u32) -> i64 {
    sign(
        (bits(word, 31, 1) << 12)
            | (bits(word, 7, 1) << 11)
            | (bits(word, 25, 6) << 5)
            | (bits(word, 8, 4) << 1),
        13,
    )
}

/// The U-type immediate, sign-extended from bit 31.
pub fn imm_u(word: u32) -> i64 {
    i64::from((word & 0xffff_f000) as i32)
}

/// The J-type offset.
pub fn imm_j(word: u32) -> i64 {
    sign(
        (bits(word, 31, 1) << 20)
            | (bits(word, 12, 8) << 12)
            | (bits(word, 20, 1) << 11)
            | (bits(word, 21, 10) << 1),
        21,
    )
}

/// Decode a 32-bit instruction (the low two bits are `11`).
pub fn decode32(word: u32) -> Instruction {
    use Mnemonic::*;
    let rd = bits(word, 7, 5) as u8;
    let rs1 = bits(word, 15, 5) as u8;
    let rs2 = bits(word, 20, 5) as u8;
    let funct3 = bits(word, 12, 3);
    let funct7 = bits(word, 25, 7);
    let mut out = Instruction {
        mnemonic: Illegal,
        rd,
        rs1,
        rs2,
        rs3: 0,
        imm: 0,
        extra: 0,
        len: 4,
    };
    if word & 3 != 3 {
        return Instruction::illegal(4);
    }
    let mnemonic = match bits(word, 2, 5) {
        // LUI, AUIPC
        0b01101 | 0b00101 => {
            out.imm = imm_u(word);
            if bits(word, 2, 5) == 0b01101 {
                Lui
            } else {
                Auipc
            }
        }
        0b11011 => {
            out.imm = imm_j(word);
            Jal
        }
        0b11001 if funct3 == 0 => {
            out.imm = imm_i(word);
            Jalr
        }
        0b11000 => {
            out.imm = imm_b(word);
            match funct3 {
                0 => Beq,
                1 => Bne,
                4 => Blt,
                5 => Bge,
                6 => Bltu,
                7 => Bgeu,
                _ => Illegal,
            }
        }
        // LOAD
        0b00000 => {
            out.imm = imm_i(word);
            match funct3 {
                0 => Lb,
                1 => Lh,
                2 => Lw,
                3 => Ld,
                4 => Lbu,
                5 => Lhu,
                6 => Lwu,
                _ => Illegal,
            }
        }
        // STORE
        0b01000 => {
            out.imm = imm_s(word);
            match funct3 {
                0 => Sb,
                1 => Sh,
                2 => Sw,
                3 => Sd,
                _ => Illegal,
            }
        }
        // OP-IMM
        0b00100 => op_imm(word, &mut out),
        // OP
        0b01100 => op(funct7, funct3, rs2),
        // OP-IMM-32
        0b00110 => op_imm_32(word, &mut out),
        // OP-32
        0b01110 => op_32(funct7, funct3, rs2),
        // MISC-MEM
        0b00011 => match funct3 {
            0 => {
                out.extra = word >> 20;
                let fm = bits(word, 28, 4);
                let pred = bits(word, 24, 4);
                let succ = bits(word, 20, 4);
                if fm == 0b1000 && pred == 0b0011 && succ == 0b0011 && rs1 == 0 && rd == 0 {
                    FenceTso
                } else if fm == 0 && pred == 0b0001 && succ == 0 && rs1 == 0 && rd == 0 {
                    Pause
                } else {
                    Fence
                }
            }
            1 => {
                out.imm = imm_i(word);
                FenceI
            }
            _ => Illegal,
        },
        // SYSTEM
        0b11100 => system(word, &mut out),
        // AMO
        0b01011 => atomic(word, &mut out),
        // LOAD-FP, STORE-FP
        0b00001 => {
            out.imm = imm_i(word);
            match funct3 {
                2 => Flw,
                3 => Fld,
                _ => Illegal,
            }
        }
        0b01001 => {
            out.imm = imm_s(word);
            match funct3 {
                2 => Fsw,
                3 => Fsd,
                _ => Illegal,
            }
        }
        // MADD, MSUB, NMSUB, NMADD
        0b10000..=0b10011 => fused(word, &mut out),
        // OP-FP
        0b10100 => op_fp(word, &mut out),
        _ => Illegal,
    };
    if mnemonic == Illegal {
        return Instruction::illegal(4);
    }
    out.mnemonic = mnemonic;
    clear_unused(&mut out);
    out
}

/// Zero the fields that the format of the instruction does not have, so two
/// decodings of one operation compare equal whatever the unused bits held.
fn clear_unused(out: &mut Instruction) {
    use Mnemonic::*;
    match out.mnemonic.format() {
        Format::U | Format::J => {
            out.rs1 = 0;
            out.rs2 = 0;
        }
        Format::B | Format::S => out.rd = 0,
        Format::I => out.rs2 = 0,
        Format::Unary => out.rs2 = 0,
        // The rs2 field of a CSR instruction is part of the CSR number.
        Format::Csr => out.rs2 = 0,
        Format::R | Format::R4 | Format::Atomic => {}
        // The rs2 field of a fence holds the successor set or the immediate.
        Format::System => match out.mnemonic {
            Fence | FenceTso | FenceI => out.rs2 = 0,
            _ => {
                out.rd = 0;
                out.rs1 = 0;
                out.rs2 = 0;
            }
        },
    }
    if out.mnemonic == SfenceVma {
        out.rd = 0;
    }
}

fn op_imm(word: u32, out: &mut Instruction) -> Mnemonic {
    use Mnemonic::*;
    let funct3 = bits(word, 12, 3);
    let funct6 = bits(word, 26, 6);
    let shamt = bits(word, 20, 6);
    out.imm = imm_i(word);
    match funct3 {
        0 => Addi,
        2 => Slti,
        3 => Sltiu,
        4 => Xori,
        6 => Ori,
        7 => Andi,
        1 => {
            out.imm = i64::from(shamt);
            match funct6 {
                0b000000 => Slli,
                0b010010 => Bclri,
                0b011010 => Binvi,
                0b001010 => Bseti,
                0b011000 => {
                    out.imm = 0;
                    match shamt {
                        0b000000 => Clz,
                        0b000001 => Ctz,
                        0b000010 => Cpop,
                        0b000100 => SextB,
                        0b000101 => SextH,
                        _ => Illegal,
                    }
                }
                _ => Illegal,
            }
        }
        5 => {
            out.imm = i64::from(shamt);
            match funct6 {
                0b000000 => Srli,
                0b010000 => Srai,
                0b010010 => Bexti,
                0b011000 => Rori,
                _ => {
                    out.imm = 0;
                    match bits(word, 20, 12) {
                        0b0010_1000_0111 => OrcB,
                        0b0110_1011_1000 => Rev8,
                        _ => Illegal,
                    }
                }
            }
        }
        _ => Illegal,
    }
}

fn op(funct7: u32, funct3: u32, rs2: u8) -> Mnemonic {
    use Mnemonic::*;
    match (funct7, funct3) {
        (0b0000000, 0) => Add,
        (0b0100000, 0) => Sub,
        (0b0000000, 1) => Sll,
        (0b0000000, 2) => Slt,
        (0b0000000, 3) => Sltu,
        (0b0000000, 4) => Xor,
        (0b0000000, 5) => Srl,
        (0b0100000, 5) => Sra,
        (0b0000000, 6) => Or,
        (0b0000000, 7) => And,
        (0b0000001, 0) => Mul,
        (0b0000001, 1) => Mulh,
        (0b0000001, 2) => Mulhsu,
        (0b0000001, 3) => Mulhu,
        (0b0000001, 4) => Div,
        (0b0000001, 5) => Divu,
        (0b0000001, 6) => Rem,
        (0b0000001, 7) => Remu,
        (0b0010000, 2) => Sh1add,
        (0b0010000, 4) => Sh2add,
        (0b0010000, 6) => Sh3add,
        (0b0100000, 7) => Andn,
        (0b0100000, 6) => Orn,
        (0b0100000, 4) => Xnor,
        (0b0000101, 6) => Max,
        (0b0000101, 7) => Maxu,
        (0b0000101, 4) => Min,
        (0b0000101, 5) => Minu,
        (0b0110000, 1) => Rol,
        (0b0110000, 5) => Ror,
        (0b0100100, 1) => Bclr,
        (0b0100100, 5) => Bext,
        (0b0110100, 1) => Binv,
        (0b0010100, 1) => Bset,
        _ => {
            let _ = rs2;
            Illegal
        }
    }
}

fn op_imm_32(word: u32, out: &mut Instruction) -> Mnemonic {
    use Mnemonic::*;
    let funct3 = bits(word, 12, 3);
    let funct7 = bits(word, 25, 7);
    let shamt5 = bits(word, 20, 5);
    match funct3 {
        0 => {
            out.imm = imm_i(word);
            Addiw
        }
        1 => {
            out.imm = i64::from(shamt5);
            match funct7 {
                0b0000000 => Slliw,
                0b0110000 => {
                    out.imm = 0;
                    match shamt5 {
                        0 => Clzw,
                        1 => Ctzw,
                        2 => Cpopw,
                        _ => Illegal,
                    }
                }
                // slli.uw has a 6-bit shift amount.
                0b0000100 | 0b0000101 => {
                    out.imm = i64::from(bits(word, 20, 6));
                    SlliUw
                }
                _ => Illegal,
            }
        }
        5 => {
            out.imm = i64::from(shamt5);
            match funct7 {
                0b0000000 => Srliw,
                0b0100000 => Sraiw,
                0b0110000 => Roriw,
                _ => Illegal,
            }
        }
        _ => Illegal,
    }
}

fn op_32(funct7: u32, funct3: u32, rs2: u8) -> Mnemonic {
    use Mnemonic::*;
    match (funct7, funct3) {
        (0b0000000, 0) => Addw,
        (0b0100000, 0) => Subw,
        (0b0000000, 1) => Sllw,
        (0b0000000, 5) => Srlw,
        (0b0100000, 5) => Sraw,
        (0b0000001, 0) => Mulw,
        (0b0000001, 4) => Divw,
        (0b0000001, 5) => Divuw,
        (0b0000001, 6) => Remw,
        (0b0000001, 7) => Remuw,
        (0b0000100, 0) => AddUw,
        (0b0010000, 2) => Sh1addUw,
        (0b0010000, 4) => Sh2addUw,
        (0b0010000, 6) => Sh3addUw,
        (0b0000100, 4) if rs2 == 0 => ZextH,
        (0b0110000, 1) => Rolw,
        (0b0110000, 5) => Rorw,
        _ => Illegal,
    }
}

fn system(word: u32, out: &mut Instruction) -> Mnemonic {
    use Mnemonic::*;
    let funct3 = bits(word, 12, 3);
    let rd = bits(word, 7, 5);
    let rs1 = bits(word, 15, 5);
    let funct12 = bits(word, 20, 12);
    out.extra = funct12;
    match funct3 {
        0 => {
            out.extra = 0;
            if bits(word, 25, 7) == 0b0001001 && rd == 0 {
                return SfenceVma;
            }
            if rd != 0 || rs1 != 0 {
                return Illegal;
            }
            match funct12 {
                0x000 => Ecall,
                0x001 => Ebreak,
                0x102 => Sret,
                0x302 => Mret,
                0x105 => Wfi,
                _ => Illegal,
            }
        }
        1 => Csrrw,
        2 => Csrrs,
        3 => Csrrc,
        5 => {
            out.imm = i64::from(rs1);
            Csrrwi
        }
        6 => {
            out.imm = i64::from(rs1);
            Csrrsi
        }
        7 => {
            out.imm = i64::from(rs1);
            Csrrci
        }
        _ => Illegal,
    }
}

fn atomic(word: u32, out: &mut Instruction) -> Mnemonic {
    use Mnemonic::*;
    let funct3 = bits(word, 12, 3);
    let funct5 = bits(word, 27, 5);
    out.extra = bits(word, 25, 2);
    let double = match funct3 {
        2 => false,
        3 => true,
        _ => return Illegal,
    };
    let pick = |w: Mnemonic, d: Mnemonic| if double { d } else { w };
    match funct5 {
        0b00010 if out.rs2 == 0 => pick(LrW, LrD),
        0b00011 => pick(ScW, ScD),
        0b00001 => pick(AmoswapW, AmoswapD),
        0b00000 => pick(AmoaddW, AmoaddD),
        0b00100 => pick(AmoxorW, AmoxorD),
        0b01100 => pick(AmoandW, AmoandD),
        0b01000 => pick(AmoorW, AmoorD),
        0b10000 => pick(AmominW, AmominD),
        0b10100 => pick(AmomaxW, AmomaxD),
        0b11000 => pick(AmominuW, AmominuD),
        0b11100 => pick(AmomaxuW, AmomaxuD),
        _ => Illegal,
    }
}

/// A rounding mode field that names a mode: 0 to 4, and 7 (dynamic).
fn valid_rm(rm: u32) -> bool {
    rm <= 4 || rm == 7
}

fn fused(word: u32, out: &mut Instruction) -> Mnemonic {
    use Mnemonic::*;
    let rm = bits(word, 12, 3);
    out.rs3 = bits(word, 27, 5) as u8;
    out.extra = rm;
    if !valid_rm(rm) {
        return Illegal;
    }
    let double = match bits(word, 25, 2) {
        0 => false,
        1 => true,
        _ => return Illegal,
    };
    match (bits(word, 2, 5), double) {
        (0b10000, false) => FmaddS,
        (0b10001, false) => FmsubS,
        (0b10010, false) => FnmsubS,
        (0b10011, false) => FnmaddS,
        (0b10000, true) => FmaddD,
        (0b10001, true) => FmsubD,
        (0b10010, true) => FnmsubD,
        (0b10011, true) => FnmaddD,
        _ => Illegal,
    }
}

fn op_fp(word: u32, out: &mut Instruction) -> Mnemonic {
    use Mnemonic::*;
    let funct7 = bits(word, 25, 7);
    let rm = bits(word, 12, 3);
    let rs2 = bits(word, 20, 5);
    let rounded = |s: Mnemonic| if valid_rm(rm) { s } else { Illegal };
    let fixed = |s: Mnemonic, want: u32| if rm == want { s } else { Illegal };
    let double = funct7 & 1 == 1;
    let mnemonic = match funct7 {
        0b0000000 => rounded(FaddS),
        0b0000100 => rounded(FsubS),
        0b0001000 => rounded(FmulS),
        0b0001100 => rounded(FdivS),
        0b0000001 => rounded(FaddD),
        0b0000101 => rounded(FsubD),
        0b0001001 => rounded(FmulD),
        0b0001101 => rounded(FdivD),
        0b0101100 if rs2 == 0 => rounded(FsqrtS),
        0b0101101 if rs2 == 0 => rounded(FsqrtD),
        0b0010000 | 0b0010001 => match (rm, double) {
            (0, false) => FsgnjS,
            (1, false) => FsgnjnS,
            (2, false) => FsgnjxS,
            (0, true) => FsgnjD,
            (1, true) => FsgnjnD,
            (2, true) => FsgnjxD,
            _ => Illegal,
        },
        0b0010100 | 0b0010101 => match (rm, double) {
            (0, false) => FminS,
            (1, false) => FmaxS,
            (0, true) => FminD,
            (1, true) => FmaxD,
            _ => Illegal,
        },
        0b0100000 if rs2 == 1 => rounded(FcvtSD),
        0b0100001 if rs2 == 0 => rounded(FcvtDS),
        0b1010000 | 0b1010001 => match (rm, double) {
            (2, false) => FeqS,
            (1, false) => FltS,
            (0, false) => FleS,
            (2, true) => FeqD,
            (1, true) => FltD,
            (0, true) => FleD,
            _ => Illegal,
        },
        0b1100000 => rounded(match rs2 {
            0 => FcvtWS,
            1 => FcvtWuS,
            2 => FcvtLS,
            3 => FcvtLuS,
            _ => Illegal,
        }),
        0b1100001 => rounded(match rs2 {
            0 => FcvtWD,
            1 => FcvtWuD,
            2 => FcvtLD,
            3 => FcvtLuD,
            _ => Illegal,
        }),
        0b1101000 => rounded(match rs2 {
            0 => FcvtSW,
            1 => FcvtSWu,
            2 => FcvtSL,
            3 => FcvtSLu,
            _ => Illegal,
        }),
        0b1101001 => rounded(match rs2 {
            0 => FcvtDW,
            1 => FcvtDWu,
            2 => FcvtDL,
            3 => FcvtDLu,
            _ => Illegal,
        }),
        0b1110000 if rs2 == 0 && rm == 0 => FmvXW,
        0b1110000 if rs2 == 0 => fixed(FclassS, 1),
        0b1110001 if rs2 == 0 && rm == 0 => FmvXD,
        0b1110001 if rs2 == 0 => fixed(FclassD, 1),
        0b1111000 if rs2 == 0 => fixed(FmvWX, 0),
        0b1111001 if rs2 == 0 => fixed(FmvDX, 0),
        _ => Illegal,
    };
    // The rounding mode, for the operations that have one.
    out.extra = if matches!(
        mnemonic,
        FsgnjS
            | FsgnjnS
            | FsgnjxS
            | FsgnjD
            | FsgnjnD
            | FsgnjxD
            | FminS
            | FmaxS
            | FminD
            | FmaxD
            | FeqS
            | FltS
            | FleS
            | FeqD
            | FltD
            | FleD
            | FmvXW
            | FmvXD
            | FclassS
            | FclassD
            | FmvWX
            | FmvDX
    ) {
        0
    } else {
        rm
    };
    mnemonic
}

/// Decode the instruction that starts with the 16-bit parcel `low`; `high`
/// is the parcel after it, read only for a 32-bit instruction.
pub fn decode(low: u16, high: u16) -> Instruction {
    if low & 3 == 3 {
        decode32(u32::from(low) | (u32::from(high) << 16))
    } else {
        crate::compressed::expand(low)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediates_take_their_sign_from_bit_31() {
        assert_eq!(imm_i(0xfff0_0093), -1);
        assert_eq!(imm_s(0xfe00_0fa3), -1);
        // beq x0, x0, -2 has the offset -2... is not encodable; -4:
        assert_eq!(imm_b(0xfe00_0ee3), -4);
        assert_eq!(imm_j(0xffdf_f06f), -4);
        assert_eq!(imm_u(0x8000_0037), -0x8000_0000);
    }

    #[test]
    fn known_encodings() {
        let d = decode32(0x0050_0093); // addi x1, x0, 5
        assert_eq!((d.mnemonic, d.rd, d.rs1, d.imm), (Mnemonic::Addi, 1, 0, 5));
        assert_eq!(decode32(0x4020_d093).mnemonic, Mnemonic::Srai); // srai x1, x1, 2
        assert_eq!(decode32(0x0000_0073).mnemonic, Mnemonic::Ecall);
        assert_eq!(decode32(0x3020_0073).mnemonic, Mnemonic::Mret);
        assert_eq!(decode32(0x0000_0000).mnemonic, Mnemonic::Illegal);
        assert_eq!(decode32(0xffff_ffff).mnemonic, Mnemonic::Illegal);
        assert_eq!(decode32(0x6b80_d093).mnemonic, Mnemonic::Rev8);
        assert_eq!(decode32(0x2870_d093).mnemonic, Mnemonic::OrcB);
        assert_eq!(decode32(0x0800_c0bb).mnemonic, Mnemonic::ZextH);
        assert_eq!(decode32(0x0100_000f).mnemonic, Mnemonic::Pause);
        assert_eq!(decode32(0x8330_000f).mnemonic, Mnemonic::FenceTso);
    }
}
