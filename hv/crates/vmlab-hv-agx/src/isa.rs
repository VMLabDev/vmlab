//! Slice 1 of GP-c: the instruction table and its decoder.
//!
//! The table is ours, written from the facts of Mesa's instruction set
//! description (`src/asahi/isa/AGX2.xml` at the pin of GW2, MIT) under D3:
//! for each instruction, its lengths, the bits that identify it, and where
//! each operand, immediate and modifier sits. It holds the instructions that
//! the background and end-of-tile programs of Mesa's GL driver use (GZ6) and
//! nothing else, so any other instruction is a decode error (GD8), never a
//! guess.
//!
//! A field is a list of bit ranges of the instruction, gathered low first. A
//! negative bound counts back from the end of the long form of the
//! instruction. Bits past the length that an instruction has are zero.
//!
//! [`Instr::disasm`] prints an instruction the way Mesa's disassembler does,
//! so that the harness can compare the two line by line.

use std::fmt::Write as _;
use std::sync::LazyLock;

/// A decoding failure: the code is outside what this table knows.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("offset {offset:#x}: no instruction of the table matches {bytes}")]
    Unknown { offset: usize, bytes: String },
    #[error("offset {offset:#x}: {name} has bit {bit} set, which the table does not know")]
    UnknownBit {
        offset: usize,
        name: &'static str,
        bit: u32,
    },
    #[error("offset {offset:#x}: {name} has an invalid {encoding} operand {value:#x}")]
    InvalidOperand {
        offset: usize,
        name: &'static str,
        encoding: &'static str,
        value: u64,
    },
    #[error("offset {offset:#x}: {name} has the value {value} of {modifier}, which has no name")]
    InvalidModifier {
        offset: usize,
        name: &'static str,
        modifier: &'static str,
        value: u32,
    },
    #[error("offset {offset:#x}: the code ends inside an instruction")]
    Truncated { offset: usize },
}

/// What an operand names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No operand (an optional source that is absent).
    None,
    /// A general register, numbered in 16-bit halves.
    Reg,
    /// A uniform register, numbered in 16-bit halves.
    Uniform,
    /// A texture state slot.
    Ts,
    /// A sampler state slot.
    Ss,
    /// An integer immediate.
    Imm,
}

/// The register hint of an ALU source: whether the value stays in the
/// register cache or is the last use of the register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    None,
    Cache,
    Discard,
}

/// One decoded operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Operand {
    pub kind: Kind,
    /// The register in 16-bit halves, the slot, or the immediate.
    pub value: i64,
    /// The width of one element: 16, 32 or 64 bits.
    pub size: u8,
    /// Consecutive elements (a vector of registers).
    pub count: u8,
    pub hint: Hint,
    /// The cache bit of a destination.
    pub cache: bool,
    /// The last-use bit of a coordinate source.
    pub lu: bool,
}

impl Operand {
    const NONE: Operand = Operand {
        kind: Kind::None,
        value: 0,
        size: 16,
        count: 1,
        hint: Hint::None,
        cache: false,
        lu: false,
    };

    fn new(kind: Kind, value: u64) -> Operand {
        Operand {
            kind,
            value: value as i64,
            ..Operand::NONE
        }
    }

    fn size(mut self, size: u8) -> Operand {
        self.size = size;
        self
    }

    fn count(mut self, count: u8) -> Operand {
        self.count = count;
        self
    }

    /// The 16-bit halves this operand covers, in order.
    pub fn halves(&self) -> impl Iterator<Item = u16> + '_ {
        let per = u16::from(self.size / 16);
        (0..u16::from(self.count) * per).map(move |i| self.value as u16 + i)
    }

    fn print(&self, out: &mut String, optional: bool, any: &mut bool) {
        if self.kind == Kind::None {
            if !optional {
                introduce(out, any);
                out.push('_');
            }
            return;
        }
        introduce(out, any);
        if self.lu || self.hint == Hint::Discard {
            out.push('^');
        }
        if self.cache || self.hint == Hint::Cache {
            out.push('$');
        }
        match self.kind {
            Kind::Imm => {
                let _ = write!(out, "{}", self.value as i32);
            }
            Kind::Ts => {
                let _ = write!(out, "ts{}", self.value);
            }
            Kind::Ss => {
                let _ = write!(out, "ss{}", self.value);
            }
            Kind::Reg | Kind::Uniform => {
                let (short, long) = if self.kind == Kind::Reg {
                    ("r", "dr")
                } else {
                    ("u", "du")
                };
                let prefix = if self.size == 64 { long } else { short };
                for i in 0..i64::from(self.count.max(1)) {
                    if i > 0 {
                        out.push('_');
                    }
                    let reg = self.value + i * i64::from(self.size / 16);
                    if self.size == 16 {
                        let half = if reg & 1 == 0 { 'l' } else { 'h' };
                        let _ = write!(out, "{prefix}{}{half}", reg >> 1);
                    } else {
                        let _ = write!(out, "{prefix}{}", reg >> 1);
                    }
                }
            }
            Kind::None => {}
        }
    }
}

fn introduce(out: &mut String, any: &mut bool) {
    out.push_str(if *any { ", " } else { " " });
    *any = true;
}

/// The operand encodings of the table (the `encoding` elements of AGX2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enc {
    Dalu,
    Alu,
    Cmpsel,
    UniformDest,
    UniformSrc,
    Memory,
    Tilecoord,
    Samples,
    Heap,
    Texture,
    Sampler,
    Coord,
    Lod,
    Zs,
    Exreg16,
    Uvs,
}

fn bit(v: u64, n: u32) -> u64 {
    (v >> n) & 1
}

fn bits(v: u64, lo: u32, hi: u32) -> u64 {
    (v >> lo) & ((1 << (hi - lo + 1)) - 1)
}

fn size32(flag: u64) -> u8 {
    if flag != 0 { 32 } else { 16 }
}

/// The hint of a register source. Mesa's compiler always writes one, so a
/// missing hint (zero) is refused.
fn hint(v: u64) -> Option<Hint> {
    match v {
        1 => Some(Hint::None),
        2 => Some(Hint::Cache),
        3 => Some(Hint::Discard),
        _ => None,
    }
}

/// The vector case of the uniform encodings: a four-bit mask of halves.
fn uniform_vector(op: Operand, mask: u64, low: u64) -> Option<Operand> {
    match mask {
        0b1111 if low == 0 && op.value & 1 == 0 => Some(op.size(64)),
        0b0011 if op.value & 1 == 0 => Some(op.size(32)),
        0b1111 => Some(op.count(4)),
        0b0111 => Some(op.count(3)),
        0b0011 => Some(op.count(2)),
        0b0001 => Some(op),
        _ => None,
    }
}

impl Enc {
    fn name(self) -> &'static str {
        match self {
            Enc::Dalu => "dalu",
            Enc::Alu => "alu",
            Enc::Cmpsel => "cmpsel",
            Enc::UniformDest => "uniform_dest",
            Enc::UniformSrc => "uniform_src",
            Enc::Memory => "memory",
            Enc::Tilecoord => "tilecoord",
            Enc::Samples => "samples",
            Enc::Heap => "heap",
            Enc::Texture => "texture",
            Enc::Sampler => "sampler",
            Enc::Coord => "coord",
            Enc::Lod => "lod",
            Enc::Zs => "zs",
            Enc::Exreg16 => "exreg16",
            Enc::Uvs => "uvs",
        }
    }

    /// The operand that the field value `v` names, or `None` for a value
    /// that no case of the encoding takes.
    fn decode(self, v: u64) -> Option<Operand> {
        Some(match self {
            Enc::Dalu => {
                let mut op = Operand::new(Kind::Reg, bits(v, 2, 9)).size(size32(bit(v, 1)));
                op.cache = bit(v, 0) != 0;
                op
            }
            Enc::Alu => {
                let low = bits(v, 0, 5) | bits(v, 10, 11) << 6;
                if bits(v, 6, 9) == 0 {
                    Operand::new(Kind::Imm, low)
                } else if bits(v, 8, 9) == 0b01 {
                    Operand::new(Kind::Uniform, low | bit(v, 6) << 8).size(size32(bit(v, 7)))
                } else if bit(v, 8) == 0 {
                    let mut op = Operand::new(Kind::Reg, low).size(size32(bit(v, 9)));
                    op.hint = hint(bits(v, 6, 7))?;
                    op
                } else {
                    return None;
                }
            }
            Enc::Cmpsel => {
                let low = bits(v, 0, 5) | bits(v, 9, 10) << 6;
                if bits(v, 6, 8) == 0b100 {
                    Operand::new(Kind::Imm, low)
                } else if bit(v, 8) == 0 {
                    let mut op = Operand::new(Kind::Reg, low).size(size32(bit(v, 11)));
                    op.hint = hint(bits(v, 6, 7))?;
                    op
                } else if bits(v, 7, 8) == 0b11 {
                    Operand::new(Kind::Uniform, low | bit(v, 6) << 8).size(size32(bit(v, 11)))
                } else {
                    return None;
                }
            }
            Enc::UniformDest => uniform_vector(
                Operand::new(Kind::Uniform, bits(v, 0, 15)),
                bits(v, 16, 19),
                bit(v, 0),
            )?,
            Enc::UniformSrc => uniform_vector(
                Operand::new(Kind::Reg, bits(v, 0, 7)),
                bits(v, 8, 11),
                bit(v, 0),
            )?,
            Enc::Memory => Operand::new(Kind::Reg, bits(v, 0, 7))
                .size(size32(bit(v, 8)))
                .count(bits(v, 9, 12).count_ones() as u8),
            Enc::Tilecoord => {
                if bit(v, 8) == 0 {
                    Operand::new(Kind::Imm, bits(v, 0, 7))
                } else {
                    Operand::new(Kind::Reg, bits(v, 0, 7)).count(2)
                }
            }
            Enc::Samples => {
                if bit(v, 8) == 1 {
                    Operand::new(Kind::Reg, bits(v, 0, 7))
                } else {
                    Operand::new(Kind::Imm, bits(v, 0, 7))
                }
            }
            Enc::Heap => {
                if bits(v, 0, 5) == 0 {
                    Operand::NONE
                } else if bit(v, 5) == 1 {
                    Operand::new(Kind::Uniform, bits(v, 0, 4) << 2).size(64)
                } else {
                    return None;
                }
            }
            Enc::Texture => match bits(v, 8, 9) {
                0b00 => Operand::new(Kind::Ts, bits(v, 0, 7)),
                0b01 => Operand::new(Kind::Reg, bits(v, 0, 7)),
                0b10 => Operand::new(Kind::Imm, bits(v, 0, 7)),
                _ => Operand::new(Kind::Reg, bits(v, 0, 7)).size(32),
            },
            Enc::Sampler => {
                if bit(v, 8) == 0 {
                    Operand::new(Kind::Ss, bits(v, 0, 7))
                } else {
                    Operand::new(Kind::Reg, bits(v, 0, 7))
                }
            }
            Enc::Coord => {
                let mut op = Operand::new(Kind::Reg, bits(v, 0, 7)).size(if bit(v, 9) == 0 {
                    32
                } else {
                    16
                });
                op.lu = bit(v, 8) != 0;
                op
            }
            Enc::Lod => {
                let reg = Operand::new(Kind::Reg, bits(v, 0, 7));
                let uniform = Operand::new(Kind::Uniform, bits(v, 0, 7));
                if bits(v, 0, 11) == 0 {
                    Operand::new(Kind::Imm, 0)
                } else {
                    match bits(v, 8, 11) {
                        0b0100 => reg.size(32).count(2),
                        0b1100 => reg.count(5),
                        0b0010 | 0b0001 => uniform,
                        0b1001 => uniform.count(2),
                        0b1101 => reg.count(2),
                        0b0110 | 0b0101 => reg,
                        _ => return None,
                    }
                }
            }
            Enc::Zs => {
                if bits(v, 0, 9) == 0 {
                    Operand::NONE
                } else {
                    let reg = Operand::new(Kind::Reg, bits(v, 0, 7));
                    match bits(v, 8, 9) {
                        0b01 => reg.size(32),
                        0b10 => reg,
                        0b11 => reg.count(3),
                        _ => return None,
                    }
                }
            }
            Enc::Exreg16 => Operand::new(Kind::Reg, bits(v, 0, 7)),
            Enc::Uvs => {
                if bit(v, 8) == 0 {
                    Operand::new(Kind::Reg, bits(v, 0, 7))
                } else {
                    Operand::new(Kind::Imm, bits(v, 0, 7))
                }
            }
        })
    }
}

/// The value names of an enumerated modifier; `None` is a value that has no
/// name, and `Some("")` a default that prints nothing.
type EnumTable = &'static [(u32, &'static str)];

const SR: EnumTable = &[
    (0, "threadgroup_in_grid_x"),
    (1, "threadgroup_in_grid_y"),
    (2, "threadgroup_in_grid_z"),
    (4, "threads_per_threadgroup_x"),
    (5, "threads_per_threadgroup_y"),
    (6, "threads_per_threadgroup_z"),
    (8, "dispatch_threads_per_threadgroup_x"),
    (9, "dispatch_threads_per_threadgroup_y"),
    (10, "dispatch_threads_per_threadgroup_z"),
    (12, "threadgroup_width"),
    (13, "threadgroup_height"),
    (14, "samples_log2"),
    (20, "core_index"),
    (21, "vm_slot"),
    (48, "thread_in_threadgroup_x"),
    (49, "thread_in_threadgroup_y"),
    (50, "thread_in_threadgroup_z"),
    (51, "thread_index_in_threadgroup"),
    (52, "thread_index_in_simdgroup"),
    (53, "simdgroup_index_in_threadgroup"),
    (56, "active_thread_index_in_quadgroup"),
    (57, "total_active_threads_in_quadgroup"),
    (58, "active_thread_index_in_simdgroup"),
    (59, "total_active_threads_in_simdgroup"),
    (60, "internal_coverage_mask"),
    (62, "backfacing"),
    (63, "is_active_thread"),
    (80, "thread_in_grid_x"),
    (81, "thread_in_grid_y"),
    (82, "thread_in_grid_z"),
    (124, "input_sample_mask"),
    (144, "helper_op"),
    (146, "helper_arg_l"),
    (147, "helper_arg_h"),
];

/// The integer conditions of `csel`.
pub const ICOND: EnumTable = &[
    (0, "ieq"),
    (1, "ult"),
    (2, "ugt"),
    (4, "seq"),
    (5, "slt"),
    (6, "sgt"),
    (8, "ine"),
    (9, "ugte"),
    (10, "ulte"),
    (12, "nseq"),
    (13, "sgte"),
    (14, "slte"),
];

const GROUP: EnumTable = &[(0, "a"), (1, "b")];

/// The formats of tile and image accesses.
pub const FORMAT: EnumTable = &[
    (0, "i8"),
    (1, "i16"),
    (2, "i32"),
    (3, "f16"),
    (4, "u8norm"),
    (5, "s8norm"),
    (6, "u16norm"),
    (7, "s16norm"),
    (8, "rgb10a2"),
    (10, "srgba8"),
    (12, "rg11b10f"),
    (13, "rgb9e5"),
    (14, "rg11b10f_rtz"),
    (15, "rgb9e5_rtz"),
];

const MASK: EnumTable = &[
    (0, "none"),
    (1, "x"),
    (2, "y"),
    (3, "xy"),
    (4, "z"),
    (5, "xz"),
    (6, "yz"),
    (7, "xyz"),
    (8, "w"),
    (9, "xw"),
    (10, "yw"),
    (11, "xyw"),
    (12, "zw"),
    (13, "xzw"),
    (14, "yzw"),
    (15, "xyzw"),
];

/// The texture dimensions.
pub const DIM: EnumTable = &[
    (0, "1d"),
    (1, "1d_array"),
    (2, "2d"),
    (3, "2d_array"),
    (4, "2d_ms"),
    (5, "3d"),
    (6, "cube"),
    (7, "cube_array"),
    (8, "2d_ms_array"),
];

const LOD_TYPE: EnumTable = &[
    (0, "auto_lod"),
    (1, "auto_lod_bias"),
    (2, "lod_min"),
    (4, "lod_grad"),
    (5, "auto_lod_bias"),
    (6, "lod_min"),
    (9, "auto_lod_bias_min"),
    (12, "lod_grad_min"),
    (13, "auto_lod_bias_min"),
];

const GATHER: EnumTable = &[
    (0, ""),
    (1, "gather_r"),
    (3, "gather_g"),
    (5, "gather_b"),
    (7, "gather_a"),
];

/// The name of `value` in `table`.
pub fn enum_name(table: EnumTable, value: u32) -> Option<&'static str> {
    table.iter().find(|(v, _)| *v == value).map(|(_, n)| *n)
}

/// A field: bit ranges of the instruction, gathered low first.
#[derive(Clone, Debug)]
struct Field(Vec<(u32, u32)>);

impl Field {
    fn parse(spec: &str, long_bits: i32) -> Field {
        let resolve = |s: &str| -> u32 {
            let n: i32 = s.parse().expect("a bit number");
            n.rem_euclid(long_bits) as u32
        };
        Field(
            spec.split(' ')
                .map(|r| match r.split_once(':') {
                    Some((a, b)) => (resolve(a), resolve(b)),
                    None => (resolve(r), resolve(r)),
                })
                .collect(),
        )
    }

    fn width(&self) -> u32 {
        self.0.iter().map(|(a, b)| b - a + 1).sum()
    }

    fn mask(&self) -> u128 {
        self.0
            .iter()
            .fold(0, |m, (a, b)| m | (((1u128 << (b - a + 1)) - 1) << a))
    }

    fn extract(&self, word: u128) -> u64 {
        let mut out = 0u64;
        let mut n = 0;
        for (a, b) in &self.0 {
            let size = b - a + 1;
            out |= (((word >> a) & ((1u128 << size) - 1)) as u64) << n;
            n += size;
        }
        out
    }

    /// Spread `value` over the bits of the field, low first.
    fn deposit(&self, value: u64) -> u128 {
        let mut out = 0u128;
        let mut n = 0;
        for (a, b) in &self.0 {
            let size = b - a + 1;
            out |= u128::from((value >> n) & ((1u64 << size) - 1)) << a;
            n += size;
        }
        out
    }
}

/// How a modifier prints.
#[derive(Clone, Copy, Debug)]
enum ModKind {
    /// Printed as its display name when it is not zero.
    Flag(&'static str),
    /// Printed as the name of its value, unless that name is empty.
    Enum(EnumTable),
    /// The length bit, never printed.
    Length,
}

#[derive(Clone, Debug)]
enum Part {
    Dest(Enc, Field),
    Src(Enc, Field),
    Imm(&'static str, Field),
    Mod(&'static str, ModKind, Field),
}

/// The instructions of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Ldimm16,
    Ldimm32,
    Mfsr,
    NotA,
    Mov,
    Not,
    MovA,
    Stop,
    Trap,
    Icsel,
    Wait,
    UniformStore,
    StTile,
    Smpf,
    Smpi,
    Imgwblk,
}

impl Op {
    /// The name of the instruction in AGX2.
    pub fn name(self) -> &'static str {
        match self {
            Op::Ldimm16 => "ldimm16",
            Op::Ldimm32 => "ldimm32",
            Op::Mfsr => "mfsr",
            Op::NotA => "not_a",
            Op::Mov => "mov",
            Op::Not => "not",
            Op::MovA => "mov_a",
            Op::Stop => "stop",
            Op::Trap => "trap",
            Op::Icsel => "icsel",
            Op::Wait => "wait",
            Op::UniformStore => "uniform_store",
            Op::StTile => "st_tile",
            Op::Smpf => "smpf",
            Op::Smpi => "smpi",
            Op::Imgwblk => "imgwblk",
        }
    }

    /// Every instruction of the table, in the order of the table.
    pub fn all() -> impl Iterator<Item = Op> {
        TABLE.iter().map(|s| s.op)
    }
}

/// One row of the table.
#[derive(Clone, Debug)]
struct Spec {
    op: Op,
    display: &'static str,
    short: usize,
    long: usize,
    length_bit: Option<u32>,
    exact_mask: u128,
    exact_value: u128,
    parts: Vec<Part>,
}

impl Spec {
    fn new(op: Op, display: &'static str, lengths: (usize, usize)) -> Spec {
        Spec {
            op,
            display,
            short: lengths.0,
            long: lengths.1,
            length_bit: None,
            exact_mask: 0,
            exact_value: 0,
            parts: Vec::new(),
        }
    }

    fn field(&self, spec: &str) -> Field {
        Field::parse(spec, (self.long * 8) as i32)
    }

    /// Bits that must hold a value: `pattern` is written high bit first.
    fn exact(mut self, spec: &str, pattern: &str) -> Spec {
        let field = self.field(spec);
        assert_eq!(field.width() as usize, pattern.len(), "{spec}");
        let value = u64::from_str_radix(pattern, 2).expect("a bit pattern");
        self.exact_mask |= field.mask();
        self.exact_value |= field.deposit(value);
        self
    }

    fn zero(self, spec: &str) -> Spec {
        let width = self.field(spec).width() as usize;
        self.exact(spec, &"0".repeat(width))
    }

    fn dest(mut self, enc: Enc, spec: &str) -> Spec {
        let field = self.field(spec);
        self.parts.push(Part::Dest(enc, field));
        self
    }

    fn src(mut self, enc: Enc, spec: &str) -> Spec {
        let field = self.field(spec);
        self.parts.push(Part::Src(enc, field));
        self
    }

    fn imm(mut self, name: &'static str, spec: &str) -> Spec {
        let field = self.field(spec);
        self.parts.push(Part::Imm(name, field));
        self
    }

    fn flag(mut self, name: &'static str, spec: &str) -> Spec {
        let field = self.field(spec);
        self.parts.push(Part::Mod(name, ModKind::Flag(name), field));
        self
    }

    fn enumerated(mut self, name: &'static str, table: EnumTable, spec: &str) -> Spec {
        let field = self.field(spec);
        self.parts
            .push(Part::Mod(name, ModKind::Enum(table), field));
        self
    }

    /// The length bit: the instruction is long when it is set. Two lengths
    /// and no explicit bit mean bit 15.
    fn length(mut self, bit: u32) -> Spec {
        let field = self.field(&bit.to_string());
        self.parts.push(Part::Mod("length", ModKind::Length, field));
        self.length_bit = Some(bit);
        self
    }

    fn done(self) -> Spec {
        if self.short != self.long && self.length_bit.is_none() {
            self.length(15)
        } else {
            self
        }
    }

    fn known(&self) -> u128 {
        self.parts.iter().fold(self.exact_mask, |m, p| {
            m | match p {
                Part::Dest(_, f) | Part::Src(_, f) | Part::Imm(_, f) | Part::Mod(_, _, f) => {
                    f.mask()
                }
            }
        })
    }

    fn trivial(&self) -> bool {
        self.parts.is_empty()
    }
}

/// The dest of most ALU instructions (`dest1` of AGX2).
const DEST1: &str = "7:14 -4:-3";
/// The first ALU source (`src1` of AGX2).
const SRC1: &str = "16:25 -6:-5";
const SRC2: &str = "28:37 -8:-7";

static TABLE: LazyLock<Vec<Spec>> = LazyLock::new(|| {
    use Enc::*;
    let mut t = vec![
        Spec::new(Op::Ldimm16, "ldimm", (4, 6))
            .exact("0:6 8", "01100010")
            .dest(Dalu, DEST1)
            .imm("imm", "16:31")
            .done(),
        Spec::new(Op::Ldimm32, "ldimm", (6, 8))
            .exact("0:6 8", "11100010")
            .dest(Dalu, DEST1)
            .imm("imm", "16:47")
            .done(),
        Spec::new(Op::Mfsr, "mov", (4, 4))
            .exact("0:6 15", "01110010")
            .dest(Dalu, DEST1)
            .enumerated("sr", SR, "16:21 26:27")
            .done(),
    ];
    for (op, name, opcode) in [
        (Op::NotA, "not_a", "1100"),
        (Op::Mov, "mov", "1010"),
        (Op::Not, "not", "0101"),
        (Op::MovA, "mov_a", "0011"),
    ] {
        t.push(
            Spec::new(op, name, (6, 6))
                .exact("0:6", "1111110")
                .zero("15")
                .zero("28:37 40:41")
                .exact("26:27 38:39", opcode)
                .dest(Dalu, DEST1)
                .src(Alu, SRC1)
                .done(),
        );
    }
    t.extend([
        Spec::new(Op::Stop, "stop", (2, 2))
            .exact("0:15", "0000000010001000")
            .done(),
        Spec::new(Op::Trap, "trap", (2, 2))
            .exact("0:15", "0000000000001000")
            .done(),
        Spec::new(Op::Icsel, "csel", (8, 10))
            .exact("0:6", "0010010")
            .dest(Dalu, DEST1)
            .src(Alu, SRC1)
            .src(Alu, SRC2)
            .src(Cmpsel, "40:48 -10:-9 8")
            .src(Cmpsel, "52:60 -12:-11 8")
            .enumerated("condition", ICOND, "61:63")
            .done(),
        Spec::new(Op::Wait, "wait", (2, 2))
            .exact("0:7", "00111000")
            .enumerated("group", GROUP, "8")
            .done(),
        Spec::new(Op::UniformStore, "mov", (6, 8))
            .exact("0:6", "1000101")
            .exact("26:27", "11")
            .exact("28:29", "11")
            .zero("16:19 36:39 50:51")
            .exact("7:9 48", "0001")
            .exact("24", "1")
            .zero("25")
            .zero("42:43")
            .zero("30")
            .dest(UniformDest, "20:23 32:35 56:63 52:55")
            .src(UniformSrc, "10:15 40:41 52:55")
            .length(47)
            .done(),
        Spec::new(Op::StTile, "st_tile", (8, 10))
            .exact("0:6", "0001001")
            .src(Memory, "9:14 60:61 8 36:39")
            .src(Tilecoord, "16:21 58:59 55")
            .src(Samples, "42:47 56:57 22")
            .imm("offset", "28:34 40:41")
            .flag("explicit_coords", "35")
            .enumerated("format", FORMAT, "24:27")
            .enumerated("mask", MASK, "36:39")
            .done(),
    ]);
    for (op, name, intcoord) in [(Op::Smpf, "smpf", "0"), (Op::Smpi, "smpi", "1")] {
        t.push(
            Spec::new(op, name, (8, 12))
                .exact("0:5 7", "0110001")
                .exact("6", intcoord)
                .dest(Memory, "9:14 72:73 8 48:51")
                .exact("45:46", "11")
                .src(Heap, "64:68 39")
                .src(Texture, "32:37 78:79 38:39")
                .src(Sampler, "56:61 92:93 62")
                .src(Coord, "16:21 74:75 22 47")
                .src(Lod, "24:29 76:77 52:55")
                .src(Zs, "80:85 94:95 23 91")
                .flag("shadow", "23")
                .flag("query_lod", "31")
                .flag("rw", "43")
                .flag("coherent", "44")
                .flag("sparse", "70")
                .flag("kill", "69")
                .enumerated("dim", DIM, "40:42 71")
                .enumerated("mask", MASK, "48:51")
                .enumerated("lod_type", LOD_TYPE, "52:55")
                .enumerated("gather", GATHER, "87:90")
                .enumerated("group", GROUP, "63")
                .done(),
        );
    }
    t.push(
        Spec::new(Op::Imgwblk, "imgwblk", (6, 10))
            .exact("0:7", "10110001")
            .zero("68:77")
            .exact("43 46 67", "111")
            .src(Exreg16, "9:14 56:57")
            .src(Heap, "48:52 39")
            .src(Texture, "32:37 62:63 38:39")
            .src(Coord, "16:21 58:59 22 47")
            .src(Uvs, "24:29 60:61 31")
            .flag("explicit_coords", "23")
            .enumerated("dim", DIM, "40:42 55")
            .enumerated("format", FORMAT, "8 64:66")
            .flag("rtz", "53")
            .done(),
    );
    t
});

/// One decoded instruction: the typed form of slice 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instr {
    pub op: Op,
    /// The offset of the instruction in the code it was decoded from.
    pub offset: usize,
    pub bytes: Vec<u8>,
    pub dests: Vec<Operand>,
    pub srcs: Vec<Operand>,
    pub imms: Vec<(&'static str, u64)>,
    pub mods: Vec<(&'static str, u32)>,
}

impl Instr {
    /// The value of a modifier, by its AGX2 name.
    pub fn modifier(&self, name: &str) -> Option<u32> {
        self.mods.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }

    /// The value of an immediate, by its AGX2 name.
    pub fn immediate(&self, name: &str) -> Option<u64> {
        self.imms.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }

    /// The length in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the instruction has no bytes (never true of a decoded one).
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The instruction as Mesa's disassembler prints it in verbose mode,
    /// with `offset` as the address, without the line end.
    pub fn disasm(&self, offset: usize) -> String {
        let spec = spec(self.op);
        let mut out = format!("{offset:4x}: ");
        for b in &self.bytes {
            let _ = write!(out, "{b:02x}");
        }
        for _ in self.bytes.len()..11 {
            out.push_str("  ");
        }
        out.push(' ');
        if spec.trivial() {
            out.push_str(spec.display);
            return out;
        }
        let _ = write!(out, "{:<8}", spec.display);
        let mut any = false;
        for d in &self.dests {
            d.print(&mut out, false, &mut any);
        }
        for s in &self.srcs {
            s.print(&mut out, true, &mut any);
        }
        for (_, v) in &self.imms {
            introduce(&mut out, &mut any);
            let _ = write!(out, "{}", *v as u32);
        }
        for part in &spec.parts {
            let Part::Mod(name, kind, _) = part else {
                continue;
            };
            let value = self.modifier(name).unwrap_or(0);
            match kind {
                ModKind::Length => {}
                ModKind::Flag(display) => {
                    if value != 0 {
                        introduce(&mut out, &mut any);
                        out.push_str(display);
                    }
                }
                ModKind::Enum(table) => match enum_name(table, value) {
                    Some("") => {}
                    Some(n) => {
                        introduce(&mut out, &mut any);
                        out.push_str(n);
                    }
                    None => {
                        introduce(&mut out, &mut any);
                        let _ = write!(out, "XXX: Unknown enum value {value}");
                    }
                },
            }
        }
        out
    }
}

fn spec(op: Op) -> &'static Spec {
    TABLE
        .iter()
        .find(|s| s.op == op)
        .expect("every op has a row")
}

/// Decode the instruction at `offset` of `code`.
pub fn decode_one(code: &[u8], offset: usize) -> Result<Instr, DecodeError> {
    let rest = &code[offset..];
    let mut raw = [0u8; 16];
    let n = rest.len().min(16);
    raw[..n].copy_from_slice(&rest[..n]);
    let word = u128::from_le_bytes(raw);
    for s in TABLE.iter() {
        let len = match s.length_bit {
            Some(b) if (word >> b) & 1 == 1 => s.long,
            _ => s.short,
        };
        let masked = if len >= 16 {
            word
        } else {
            word & ((1u128 << (len * 8)) - 1)
        };
        if masked & s.exact_mask != s.exact_value {
            continue;
        }
        if len > rest.len() {
            return Err(DecodeError::Truncated { offset });
        }
        let unknown = masked & !s.known();
        if unknown != 0 {
            return Err(DecodeError::UnknownBit {
                offset,
                name: s.op.name(),
                bit: unknown.trailing_zeros(),
            });
        }
        let mut ins = Instr {
            op: s.op,
            offset,
            bytes: rest[..len].to_vec(),
            dests: Vec::new(),
            srcs: Vec::new(),
            imms: Vec::new(),
            mods: Vec::new(),
        };
        for part in &s.parts {
            match part {
                Part::Dest(enc, f) | Part::Src(enc, f) => {
                    let value = f.extract(masked);
                    let op = enc.decode(value).ok_or(DecodeError::InvalidOperand {
                        offset,
                        name: s.op.name(),
                        encoding: enc.name(),
                        value,
                    })?;
                    if matches!(part, Part::Dest(..)) {
                        ins.dests.push(op);
                    } else {
                        ins.srcs.push(op);
                    }
                }
                Part::Imm(name, f) => ins.imms.push((name, f.extract(masked))),
                Part::Mod(name, kind, f) => {
                    let value = f.extract(masked) as u32;
                    if let ModKind::Enum(table) = kind
                        && enum_name(table, value).is_none()
                    {
                        return Err(DecodeError::InvalidModifier {
                            offset,
                            name: s.op.name(),
                            modifier: name,
                            value,
                        });
                    }
                    ins.mods.push((name, value));
                }
            }
        }
        return Ok(ins);
    }
    Err(DecodeError::Unknown {
        offset,
        bytes: rest[..rest.len().min(2)]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn line(code: &str) -> String {
        let bytes = hex(code);
        let ins = decode_one(&bytes, 0).unwrap();
        assert_eq!(ins.len(), bytes.len(), "{code}");
        ins.disasm(0)[28..].to_string()
    }

    #[test]
    fn decodes_each_instruction_of_the_table() {
        assert_eq!(line("7e0184098000"), " mov      r0, u2");
        assert_eq!(line("72001004"), " mov      r0l, thread_in_grid_x");
        assert_eq!(line("620100000000"), " ldimm    r0, 0");
        assert_eq!(line("e201ffff0000"), " ldimm    $r0, 65535");
        assert_eq!(line("8800"), " stop");
        assert_eq!(line("0800"), " trap");
        assert_eq!(line("3800"), " wait     a");
        assert_eq!(
            line("120184012c84012c"),
            " csel     r0, u2, ^r0, u2, ^r0, ult"
        );
        assert_eq!(
            line("928584f10384f1b31001"),
            " csel     $r1, u2, 127, u2, 127, slt"
        );
        assert_eq!(line("c500c03d00801000"), " mov      u6l, r0l");
        assert_eq!(line("c520c03d0080f000"), " mov      du6, dr4");
        assert_eq!(line("0901000210fc0003"), " st_tile  r0, 0, 255, 0, i32, x");
        assert_eq!(
            line("7101400000e20100"),
            " smpi     r0, ts0, ss0, ^r0l, 0, 2d, x, auto_lod, a"
        );
        assert_eq!(
            line("b1800080004a00000900"),
            " imgwblk  r0l, ts0, r0, 0, 2d, i32"
        );
    }

    #[test]
    fn an_instruction_outside_the_table_is_an_error() {
        // jmp_any, a control flow instruction of AGX2 that is not in GZ6.
        let e = decode_one(&hex("00c086fdffff"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::Unknown { .. }), "{e}");
    }

    #[test]
    fn a_bit_the_table_does_not_know_is_an_error() {
        // wait knows bits 0 to 8; bit 9 is set.
        let e = decode_one(&hex("3802"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 9, .. }), "{e}");
    }

    #[test]
    fn a_cut_instruction_is_an_error() {
        let e = decode_one(&hex("88"), 0).unwrap_err();
        assert_eq!(e, DecodeError::Truncated { offset: 0 });
    }
}
