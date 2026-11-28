//! The decoder of the Sail model as the oracle of `decode.rs` (DESIGN.md
//! G2b): the 3a interpreter decodes a word with the generated
//! `ext_decode` or `ext_decode_compressed`, and this file turns the AST
//! value it returns into the `Instruction` that `decode.rs` must give.
//!
//! The model of 3a is built with more extensions than G2 (H, V, Zfh, Zcb,
//! Zbkb and others, `toolchain/sail/pins.env`). A constructor outside G2
//! maps to `None`: the core must decode the word as Illegal. Three
//! constructors of other extensions name encodings that G2 holds as a
//! plain instruction, a HINT: `NTL` and `C_NTL` (Zihintntl, an `add` to
//! `x0`), `LPAD` (Zicfilp, an `auipc` to `x0`) and `ZICBOP` (Zicbop, an
//! `ori` to `x0`). They map to that instruction.
//!
//! Sources read: L1 (the `ast` clauses of the pinned sail-riscv, for the
//! order of the fields of each constructor).

use vmlab_hv_tcg::{FlatMemory, Riscv64, Value};
use vmlab_hv_tcg_rv64::decode::{Instruction, Mnemonic};

pub struct SailDecoder {
    cpu: Riscv64<FlatMemory>,
}

impl SailDecoder {
    pub fn new() -> Self {
        let mut cpu = Riscv64::new(FlatMemory::new(0x8000_0000, vec![0; 4096])).unwrap();
        // FS on: the model decodes F and D only where the FP unit is on.
        let status = cpu.read_csr(0x300).unwrap();
        cpu.write_csr(0x300, status | 0x2000).unwrap();
        Self { cpu }
    }

    /// The AST that the model decodes the instruction bits `word` to: 16
    /// bits when the low two are not `11`, else 32.
    pub fn decode(&mut self, word: u32) -> Value {
        self.cpu.interpreter.arm_operation_budget(10_000_000);
        if word & 3 == 3 {
            self.cpu
                .interpreter
                .call("zext_decode", vec![Value::bits(32, word)])
                .unwrap()
        } else {
            self.cpu
                .interpreter
                .call(
                    "zext_decode_compressed",
                    vec![Value::bits(16, word & 0xffff)],
                )
                .unwrap()
        }
    }
}

fn fields(value: &Value) -> Vec<&Value> {
    match value {
        Value::Struct(map) => map.values().collect(),
        other => vec![other],
    }
}

fn u(value: &Value) -> u64 {
    value
        .u64()
        .unwrap_or_else(|_| panic!("not a number: {value:?}"))
}

fn r(value: &Value) -> u8 {
    u(value) as u8
}

fn sx(value: u64, width: u32) -> i64 {
    let shift = 64 - width;
    ((value << shift) as i64) >> shift
}

fn flag(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        other => panic!("not a bool: {other:?}"),
    }
}

/// The name of an enum value of the model as the name of a `Mnemonic`:
/// `zFCVT_WU_S` is `fcvtwus`.
fn op_name(value: &Value) -> String {
    match value {
        Value::Enum(name) => name.trim_start_matches('z').replace('_', "").to_lowercase(),
        other => panic!("not an enum: {other:?}"),
    }
}

/// The `Mnemonic` whose name, lower case, is `name`.
fn mnemonic(name: &str) -> Option<Mnemonic> {
    all_mnemonics()
        .iter()
        .copied()
        .find(|m| format!("{m:?}").to_lowercase() == name)
}

fn all_mnemonics() -> &'static [Mnemonic] {
    use std::sync::OnceLock;
    static ALL: OnceLock<Vec<Mnemonic>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all: Vec<Mnemonic> = vmlab_hv_tcg_rv64::oracle::stream::templates()
            .keys()
            .copied()
            .collect();
        all.sort();
        all
    })
}

/// The rounding mode of the model's `rounding_mode` enum, as its field.
fn rm(value: &Value) -> u32 {
    match op_name(value).as_str() {
        "rmrne" => 0,
        "rmrtz" => 1,
        "rmrdn" => 2,
        "rmrup" => 3,
        "rmrmm" => 4,
        "rmdyn" => 7,
        other => panic!("rounding mode {other}"),
    }
}

fn make(m: Mnemonic, rd: u8, rs1: u8, rs2: u8, imm: i64, len: u8) -> Instruction {
    Instruction {
        mnemonic: m,
        rd,
        rs1,
        rs2,
        rs3: 0,
        imm,
        extra: 0,
        len,
    }
}

/// The instruction that `decode.rs` must give for the AST `value`, or
/// `None` where it must give Illegal.
pub fn expected(value: &Value) -> Option<Instruction> {
    let Value::Union(tag, payload) = value else {
        panic!("not an AST: {value:?}");
    };
    let f = fields(payload);
    let tag = tag.trim_start_matches('z');
    if let Some(compressed) = tag.strip_prefix("C_") {
        return expected_compressed(compressed, &f);
    }
    use Mnemonic::*;
    let named = |i: usize| mnemonic(&op_name(f[i]));
    let insn = match tag {
        "ILLEGAL" => return None,
        "UTYPE" => make(named(2)?, r(f[1]), 0, 0, sx(u(f[0]) << 12, 32), 4),
        "LPAD" => make(Auipc, 0, 0, 0, sx(u(f[0]) << 12, 32), 4),
        "JAL" => make(Jal, r(f[1]), 0, 0, sx(u(f[0]), 21), 4),
        "JALR" => make(Jalr, r(f[2]), r(f[1]), 0, sx(u(f[0]), 12), 4),
        "BTYPE" => make(named(3)?, 0, r(f[2]), r(f[1]), sx(u(f[0]), 13), 4),
        "ITYPE" => make(named(3)?, r(f[2]), r(f[1]), 0, sx(u(f[0]), 12), 4),
        "ZICBOP" => {
            // (op, rs1, offset[11:5]): `ori x0, rs1, offset`.
            let offset = f
                .iter()
                .rev()
                .find(|v| matches!(v, Value::Bits { width: 12 | 7, .. }));
            let (rs1, imm) = match offset {
                Some(Value::Bits { width: 7, .. }) => (r(f[1]), sx(u(offset.unwrap()) << 5, 12)),
                Some(v) => (r(f[1]), sx(u(v), 12)),
                None => panic!("ZICBOP {f:?}"),
            };
            make(Ori, 0, rs1, 0, imm, 4)
        }
        "SHIFTIOP" | "SHIFTIWOP" | "ZBS_IOP" => {
            make(named(3)?, r(f[2]), r(f[1]), 0, u(f[0]) as i64, 4)
        }
        "RTYPE" | "RTYPEW" | "ZBB_RTYPE" | "ZBB_RTYPEW" | "ZBS_RTYPE" => {
            make(named(3)?, r(f[2]), r(f[1]), r(f[0]), 0, 4)
        }
        "NTL" => {
            let rs2 = match op_name(f[0]).as_str() {
                "ntlp1" => 2,
                "ntlpall" => 3,
                "ntls1" => 4,
                "ntlall" => 5,
                other => panic!("NTL {other}"),
            };
            make(Add, 0, 0, rs2, 0, 4)
        }
        "LOAD" => {
            let unsigned = flag(f[3]);
            let m = match (u(f[4]), unsigned) {
                (1, false) => Lb,
                (2, false) => Lh,
                (4, false) => Lw,
                (8, false) => Ld,
                (1, true) => Lbu,
                (2, true) => Lhu,
                (4, true) => Lwu,
                _ => return None,
            };
            make(m, r(f[2]), r(f[1]), 0, sx(u(f[0]), 12), 4)
        }
        "STORE" => {
            let m = match u(f[3]) {
                1 => Sb,
                2 => Sh,
                4 => Sw,
                8 => Sd,
                _ => return None,
            };
            make(m, 0, r(f[2]), r(f[1]), sx(u(f[0]), 12), 4)
        }
        "ADDIW" => make(Addiw, r(f[2]), r(f[1]), 0, sx(u(f[0]), 12), 4),
        "FENCE" => {
            // (fm, pred, succ, rs1, rd).
            let mut insn = make(Fence, r(f[4]), r(f[3]), 0, 0, 4);
            insn.extra = ((u(f[0]) << 8) | (u(f[1]) << 4) | u(f[2])) as u32;
            insn
        }
        "FENCE_TSO" => {
            let mut insn = make(FenceTso, 0, 0, 0, 0, 4);
            // The model keeps rs1 and rd of the TSO fence as fields.
            let regs: Vec<u8> = f
                .iter()
                .filter(|v| matches!(v, Value::Bits { width: 5, .. }))
                .map(|v| r(v))
                .collect();
            if let [rs1, rd] = regs[..] {
                insn.rs1 = rs1;
                insn.rd = rd;
            }
            insn.extra = 0x833;
            insn
        }
        "PAUSE" => {
            let mut insn = make(Pause, 0, 0, 0, 0, 4);
            insn.extra = 0x010;
            insn
        }
        "FENCEI" => make(FenceI, r(f[2]), r(f[1]), 0, sx(u(f[0]), 12), 4),
        "ECALL" => make(Ecall, 0, 0, 0, 0, 4),
        "EBREAK" => make(Ebreak, 0, 0, 0, 0, 4),
        "MRET" => make(Mret, 0, 0, 0, 0, 4),
        "SRET" => make(Sret, 0, 0, 0, 0, 4),
        "WFI" => make(Wfi, 0, 0, 0, 0, 4),
        "SFENCE_VMA" => make(SfenceVma, 0, r(f[0]), r(f[1]), 0, 4),
        "MUL" => {
            let Value::Struct(op) = f[3] else {
                panic!("mul_op {f:?}")
            };
            let get =
                |name: &str| op_name(op.get(name).unwrap_or_else(|| panic!("{name} in {op:?}")));
            let m = match (
                get("zresult_part").as_str(),
                get("zsigned_rs1").as_str(),
                get("zsigned_rs2").as_str(),
            ) {
                ("low", _, _) => Mul,
                ("high", "signed", "signed") => Mulh,
                ("high", "signed", "unsigned") => Mulhsu,
                ("high", "unsigned", "unsigned") => Mulhu,
                other => panic!("mul_op {other:?}"),
            };
            make(m, r(f[2]), r(f[1]), r(f[0]), 0, 4)
        }
        "DIV" | "REM" | "DIVW" | "REMW" => {
            let name = format!(
                "{}{}",
                tag.to_lowercase().trim_end_matches('w'),
                if flag(f[3]) { "u" } else { "" }
            );
            let name = if tag.ends_with('W') {
                format!("{name}w")
            } else {
                name
            };
            make(
                mnemonic(&name).expect("div"),
                r(f[2]),
                r(f[1]),
                r(f[0]),
                0,
                4,
            )
        }
        "MULW" => make(Mulw, r(f[2]), r(f[1]), r(f[0]), 0, 4),
        "ZBA_RTYPE" => {
            let m = match u(f[3]) {
                1 => Sh1add,
                2 => Sh2add,
                3 => Sh3add,
                _ => return None,
            };
            make(m, r(f[2]), r(f[1]), r(f[0]), 0, 4)
        }
        "ZBA_RTYPEUW" => {
            let m = match u(f[3]) {
                0 => AddUw,
                1 => Sh1addUw,
                2 => Sh2addUw,
                _ => Sh3addUw,
            };
            make(m, r(f[2]), r(f[1]), r(f[0]), 0, 4)
        }
        "SLLIUW" => make(SlliUw, r(f[2]), r(f[1]), 0, u(f[0]) as i64, 4),
        "RORI" => make(Rori, r(f[2]), r(f[1]), 0, u(f[0]) as i64, 4),
        "RORIW" => make(Roriw, r(f[2]), r(f[1]), 0, u(f[0]) as i64, 4),
        "ZBB_EXTOP" => make(named(2)?, r(f[1]), r(f[0]), 0, 0, 4),
        "CLZ" | "CTZ" | "CPOP" | "CLZW" | "CTZW" | "CPOPW" | "REV8" | "ORCB" => {
            make(mnemonic(&tag.to_lowercase())?, r(f[1]), r(f[0]), 0, 0, 4)
        }
        "CSRReg" => {
            let mut insn = make(named(3)?, r(f[2]), r(f[1]), 0, 0, 4);
            insn.extra = u(f[0]) as u32;
            insn
        }
        "CSRImm" => {
            let m = mnemonic(&format!("{}i", op_name(f[3])))?;
            let mut insn = make(m, r(f[2]), r(f[1]), 0, u(f[1]) as i64, 4);
            insn.extra = u(f[0]) as u32;
            insn
        }
        "LOADRES" => {
            // (aq, rl, rs1, width, rd)
            let m = match u(f[3]) {
                4 => LrW,
                8 => LrD,
                _ => return None,
            };
            let mut insn = make(m, r(f[4]), r(f[2]), 0, 0, 4);
            insn.extra = (u32::from(flag(f[0])) << 1) | u32::from(flag(f[1]));
            insn
        }
        "STORECON" => {
            // (aq, rl, rs2, rs1, width, rd)
            let m = match u(f[4]) {
                4 => ScW,
                8 => ScD,
                _ => return None,
            };
            let mut insn = make(m, r(f[5]), r(f[3]), r(f[2]), 0, 4);
            insn.extra = (u32::from(flag(f[0])) << 1) | u32::from(flag(f[1]));
            insn
        }
        "AMO" => {
            // (op, aq, rl, rs2, rs1, width, rd)
            let suffix = match u(f[5]) {
                4 => "w",
                8 => "d",
                _ => return None,
            };
            let m = mnemonic(&format!("{}{suffix}", op_name(f[0])))?;
            let mut insn = make(m, r(f[6]), r(f[4]), r(f[3]), 0, 4);
            insn.extra = (u32::from(flag(f[1])) << 1) | u32::from(flag(f[2]));
            insn
        }
        "LOAD_FP" => {
            let m = match u(f[3]) {
                4 => Flw,
                8 => Fld,
                _ => return None,
            };
            make(m, r(f[2]), r(f[1]), 0, sx(u(f[0]), 12), 4)
        }
        "STORE_FP" => {
            let m = match u(f[3]) {
                4 => Fsw,
                8 => Fsd,
                _ => return None,
            };
            make(m, 0, r(f[2]), r(f[1]), sx(u(f[0]), 12), 4)
        }
        "F_BIN_RM_TYPE_S" | "F_BIN_RM_TYPE_D" => {
            // (rs2, rs1, rm, rd, op)
            let mut insn = make(named(4)?, r(f[3]), r(f[1]), r(f[0]), 0, 4);
            insn.extra = rm(f[2]);
            insn
        }
        "F_MADD_TYPE_S" | "F_MADD_TYPE_D" => {
            // (rs3, rs2, rs1, rm, rd, op)
            let mut insn = make(named(5)?, r(f[4]), r(f[2]), r(f[1]), 0, 4);
            insn.rs3 = r(f[0]);
            insn.extra = rm(f[3]);
            insn
        }
        "F_UN_RM_FF_TYPE_S" | "F_UN_RM_FF_TYPE_D" | "F_UN_RM_FX_TYPE_S" | "F_UN_RM_FX_TYPE_D"
        | "F_UN_RM_XF_TYPE_S" | "F_UN_RM_XF_TYPE_D" => {
            // (rs1, rm, rd, op)
            let mut insn = make(named(3)?, r(f[2]), r(f[0]), 0, 0, 4);
            insn.extra = rm(f[1]);
            insn
        }
        "F_BIN_TYPE_F_S" | "F_BIN_TYPE_X_S" | "F_BIN_F_TYPE_D" | "F_BIN_X_TYPE_D" => {
            // (rs2, rs1, rd, op)
            make(named(3)?, r(f[2]), r(f[1]), r(f[0]), 0, 4)
        }
        "F_UN_TYPE_F_S" | "F_UN_TYPE_X_S" | "F_UN_F_TYPE_D" | "F_UN_X_TYPE_D" => {
            // (rs1, rd, op)
            make(named(2)?, r(f[1]), r(f[0]), 0, 0, 4)
        }
        _ => return None,
    };
    Some(insn)
}

fn expected_compressed(tag: &str, f: &[&Value]) -> Option<Instruction> {
    use Mnemonic::*;
    let c = |v: &Value| 8 + r(v);
    let insn = match tag {
        "ILLEGAL" => return None,
        // (rdc, nzimm[9:2])
        "ADDI4SPN" => make(Addi, c(f[0]), 2, 0, (u(f[1]) << 2) as i64, 2),
        // (uimm, rs1c, rdc)
        "LW" => make(Lw, c(f[2]), c(f[1]), 0, (u(f[0]) << 2) as i64, 2),
        "LD" => make(Ld, c(f[2]), c(f[1]), 0, (u(f[0]) << 3) as i64, 2),
        "FLD" => make(Fld, c(f[2]), c(f[1]), 0, (u(f[0]) << 3) as i64, 2),
        // (uimm, rs1c, rs2c)
        "SW" => make(Sw, 0, c(f[1]), c(f[2]), (u(f[0]) << 2) as i64, 2),
        "SD" => make(Sd, 0, c(f[1]), c(f[2]), (u(f[0]) << 3) as i64, 2),
        "FSD" => make(Fsd, 0, c(f[1]), c(f[2]), (u(f[0]) << 3) as i64, 2),
        "NOP" => make(Addi, 0, 0, 0, sx(u(f[0]), 6), 2),
        // (imm, rsd)
        "ADDI" => make(Addi, r(f[1]), r(f[1]), 0, sx(u(f[0]), 6), 2),
        "ADDIW" => make(Addiw, r(f[1]), r(f[1]), 0, sx(u(f[0]), 6), 2),
        "LI" => make(Addi, r(f[1]), 0, 0, sx(u(f[0]), 6), 2),
        "ADDI16SP" => make(Addi, 2, 2, 0, sx(u(f[0]), 6) << 4, 2),
        "LUI" => make(Lui, r(f[1]), 0, 0, sx(u(f[0]), 6) << 12, 2),
        // (shamt, rsdc)
        "SRLI" => make(Srli, c(f[1]), c(f[1]), 0, u(f[0]) as i64, 2),
        "SRAI" => make(Srai, c(f[1]), c(f[1]), 0, u(f[0]) as i64, 2),
        "ANDI" => make(Andi, c(f[1]), c(f[1]), 0, sx(u(f[0]), 6), 2),
        // (rsdc, rs2c)
        "SUB" | "XOR" | "OR" | "AND" | "SUBW" | "ADDW" => make(
            mnemonic(&tag.to_lowercase())?,
            c(f[0]),
            c(f[0]),
            c(f[1]),
            0,
            2,
        ),
        "J" => make(Jal, 0, 0, 0, sx(u(f[0]) << 1, 12), 2),
        // (imm, rs1c)
        "BEQZ" => make(Beq, 0, c(f[1]), 0, sx(u(f[0]) << 1, 9), 2),
        "BNEZ" => make(Bne, 0, c(f[1]), 0, sx(u(f[0]) << 1, 9), 2),
        "SLLI" => make(Slli, r(f[1]), r(f[1]), 0, u(f[0]) as i64, 2),
        // (uimm, rd)
        "LWSP" => make(Lw, r(f[1]), 2, 0, (u(f[0]) << 2) as i64, 2),
        "LDSP" => make(Ld, r(f[1]), 2, 0, (u(f[0]) << 3) as i64, 2),
        "FLDSP" => make(Fld, r(f[1]), 2, 0, (u(f[0]) << 3) as i64, 2),
        // (uimm, rs2)
        "SWSP" => make(Sw, 0, 2, r(f[1]), (u(f[0]) << 2) as i64, 2),
        "SDSP" => make(Sd, 0, 2, r(f[1]), (u(f[0]) << 3) as i64, 2),
        "FSDSP" => make(Fsd, 0, 2, r(f[1]), (u(f[0]) << 3) as i64, 2),
        "JR" => make(Jalr, 0, r(f[0]), 0, 0, 2),
        "JALR" => make(Jalr, 1, r(f[0]), 0, 0, 2),
        "EBREAK" => make(Ebreak, 0, 0, 0, 0, 2),
        // (rd, rs2)
        "MV" => make(Add, r(f[0]), 0, r(f[1]), 0, 2),
        "ADD" => make(Add, r(f[0]), r(f[0]), r(f[1]), 0, 2),
        "NTL" => {
            let rs2 = match op_name(f[0]).as_str() {
                "ntlp1" => 2,
                "ntlpall" => 3,
                "ntls1" => 4,
                "ntlall" => 5,
                other => panic!("C.NTL {other}"),
            };
            make(Add, 0, 0, rs2, 0, 2)
        }
        _ => return None,
    };
    Some(insn)
}
