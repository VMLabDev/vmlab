//! Slice 1 of GP-c: the instruction table and its decoder.
//!
//! The table is ours, written from the facts of Mesa's instruction set
//! description (`src/asahi/isa/AGX2.xml` at the pin of GW2, MIT) under D3:
//! for each instruction, its lengths, the bits that identify it, and where
//! each operand, immediate and modifier sits. It holds the instructions that
//! the background and end-of-tile programs of Mesa's GL driver use (GZ6),
//! and every instruction of slices 2 and 3, the control flow and the
//! arithmetic (GZ8), and nothing else, so any other instruction is a decode
//! error (GD8), never a guess.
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
    /// A float immediate: an 8-bit minifloat, `value` holds its bits.
    Fimm,
    /// A coefficient register of a fragment program (GF15).
    Cf,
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
    /// The absolute value of a float source, or the zero extension of an
    /// integer source (Mesa's `abs` on an integer).
    pub abs: bool,
    /// The negation of a float source.
    pub neg: bool,
    /// The clamp to 0 to 1 of a half source, after `abs` and `neg` (G2831).
    pub sat: bool,
    /// The sign extension of an integer source of `iadd` and `imadd`.
    pub sx: bool,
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
        abs: false,
        neg: false,
        sat: false,
        sx: false,
    };

    fn new(kind: Kind, value: u64) -> Operand {
        Operand {
            kind,
            value: value as i64,
            ..Operand::NONE
        }
    }

    /// The 32-bit register at half `half`.
    pub(crate) fn register32(half: u16) -> Operand {
        Operand::new(Kind::Reg, u64::from(half)).size(32)
    }

    /// The integer `value`.
    pub(crate) fn immediate(value: u32) -> Operand {
        Operand::new(Kind::Imm, u64::from(value)).size(32)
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
            Kind::Fimm => {
                let f = minifloat(self.value as u8);
                if f == f.trunc() {
                    let _ = write!(out, "{f}.0");
                } else {
                    let _ = write!(out, "{f}");
                }
            }
            Kind::Ts => {
                let _ = write!(out, "ts{}", self.value);
            }
            Kind::Ss => {
                let _ = write!(out, "ss{}", self.value);
            }
            Kind::Cf => {
                let _ = write!(out, "cf{}", self.value);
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
        if self.abs {
            out.push_str(".abs");
        }
        if self.neg {
            out.push_str(".neg");
        }
        if self.sat {
            out.push_str(".sat");
        }
        if self.sx {
            out.push_str(".sx");
        }
    }
}

/// The value of an 8-bit float immediate: a sign, three bits of exponent
/// and four of mantissa, with an exponent of 0 the denormal range.
pub fn minifloat(imm: u8) -> f32 {
    let sign = if imm & 0x80 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((imm >> 4) & 7);
    let man = f32::from(imm & 0xf);
    if exp == 0 {
        sign * man * 2f32.powi(-6)
    } else {
        sign * (man + 16.0) * 2f32.powi(exp - 7)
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
    /// The tile offset of an `imgwblk` in bytes. G2833 (card #3680): with bit
    /// 67 of the instruction a 16-bit register holds it, with bit 68 the first
    /// of three does, before the place and the size of what is written (G2401).
    /// With neither or both the field is the offset. Measured on a real M1 with
    /// `blk_*` of `hv/scripts/macos-m1-bits`. Both bits were taken unread
    /// before (G46), and the field was always read as a register.
    TileOffset,
    Pbesource,
    Uvs,
    Dalu64,
    Dhalf,
    Add,
    Mul,
    Float,
    Half,
    /// [`Enc::Half`] whose uniform may be 32 bits wide (G2050).
    HalfWide,
    Exreg32,
    Diter,
    Dldcf,
    Cf,
    Cfperspective,
    Itersample,
    Discard,
    Membase,
    Memindex,
    StateTs,
    StateSs,
    Ureg64Shift2,
    HeapOffs,
    AtomicDest,
    LocalAtomicDest,
    AtomicSource,
    LocalMembase,
    LocalMemindex,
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
            Enc::TileOffset => "tile_offset",
            Enc::Pbesource => "pbesource",
            Enc::Uvs => "uvs",
            Enc::Dalu64 => "dalu64",
            Enc::Dhalf => "dhalf",
            Enc::Add => "add",
            Enc::Mul => "mul",
            Enc::Float => "float",
            Enc::Half | Enc::HalfWide => "half",
            Enc::Exreg32 => "exreg32",
            Enc::Diter => "diter",
            Enc::Dldcf => "dldcf",
            Enc::Cf => "cf",
            Enc::Cfperspective => "cfperspective",
            Enc::Itersample => "itersample",
            Enc::Discard => "discard",
            Enc::Membase => "membase",
            Enc::Memindex => "memindex",
            Enc::StateTs => "ts",
            Enc::StateSs => "ss",
            Enc::Ureg64Shift2 => "ureg64_shift2",
            Enc::HeapOffs => "heap_offs",
            Enc::AtomicDest => "atomic_dest",
            Enc::LocalAtomicDest => "local_atomic_dest",
            Enc::AtomicSource => "atomic_source",
            Enc::LocalMembase => "localmembase",
            Enc::LocalMemindex => "localmemindex",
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
            Enc::TileOffset => match bits(v, 8, 9) {
                0b01 | 0b10 => Operand::new(Kind::Reg, bits(v, 0, 7)),
                _ => Operand::new(Kind::Imm, bits(v, 0, 7)),
            },
            Enc::Pbesource => Operand::new(Kind::Reg, bits(v, 0, 7))
                .size(size32(bit(v, 8)))
                .count(4),
            Enc::Uvs => {
                if bit(v, 8) == 0 {
                    Operand::new(Kind::Reg, bits(v, 0, 7))
                } else {
                    Operand::new(Kind::Imm, bits(v, 0, 7))
                }
            }
            Enc::Dalu64 => {
                let mut op = if bits(v, 1, 2) == 0b11 {
                    Operand::new(Kind::Reg, bits(v, 3, 9) << 1).size(64)
                } else if bits(v, 1, 2) == 0b01 {
                    Operand::new(Kind::Reg, bits(v, 3, 9) << 1).size(32)
                } else if bit(v, 1) == 0 {
                    Operand::new(Kind::Reg, bits(v, 2, 9))
                } else {
                    return None;
                };
                op.cache = bit(v, 0) != 0;
                op
            }
            Enc::Dhalf => {
                if bit(v, 1) != 0 {
                    return None;
                }
                let mut op = Operand::new(Kind::Reg, bits(v, 2, 9));
                op.cache = bit(v, 0) != 0;
                op
            }
            Enc::Add | Enc::Mul => {
                let low = bits(v, 0, 5) | bits(v, 11, 12) << 6;
                let mut op = if bits(v, 6, 9) == 0 {
                    Operand::new(Kind::Imm, low)
                } else if bits(v, 8, 9) == 0b01 {
                    Operand::new(Kind::Uniform, low | bit(v, 6) << 8).size(size32(bit(v, 7)))
                } else if self == Enc::Add {
                    let size = if bit(v, 8) != 0 {
                        64
                    } else {
                        size32(bit(v, 9))
                    };
                    let mut op = Operand::new(Kind::Reg, low).size(size);
                    op.hint = hint(bits(v, 6, 7))?;
                    op
                } else if bit(v, 8) == 0 {
                    let mut op = Operand::new(Kind::Reg, low).size(size32(bit(v, 9)));
                    op.hint = hint(bits(v, 6, 7))?;
                    op
                } else {
                    return None;
                };
                op.sx = bit(v, 10) != 0;
                op
            }
            Enc::Float => {
                let low = bits(v, 0, 5) | bits(v, 12, 13) << 6;
                let mut op = if bits(v, 6, 9) == 0 {
                    Operand::new(Kind::Fimm, low)
                } else if bits(v, 8, 9) == 0b01 {
                    Operand::new(Kind::Uniform, low | bit(v, 6) << 8).size(size32(bit(v, 7)))
                } else if bit(v, 8) == 0 {
                    let mut op = Operand::new(Kind::Reg, low).size(size32(bit(v, 9)));
                    op.hint = hint(bits(v, 6, 7))?;
                    op
                } else {
                    return None;
                };
                op.abs = bit(v, 10) != 0;
                op.neg = bit(v, 11) != 0;
                op
            }
            Enc::Half | Enc::HalfWide => {
                let low = bits(v, 0, 5) | bits(v, 12, 13) << 6;
                let mut op = if bits(v, 6, 10) == 0 {
                    Operand::new(Kind::Fimm, low)
                } else if bit(v, 8) == 1 {
                    let half = low | bit(v, 6) << 8;
                    // A 32-bit uniform is a pair of halves from an even one.
                    if bit(v, 7) != 0 && (self == Enc::Half || half & 1 != 0) {
                        return None;
                    }
                    Operand::new(Kind::Uniform, half).size(size32(bit(v, 7)))
                } else {
                    let mut op = Operand::new(Kind::Reg, low);
                    op.hint = hint(bits(v, 6, 7))?;
                    op
                };
                op.abs = bit(v, 9) != 0;
                op.neg = bit(v, 10) != 0;
                op.sat = bit(v, 11) != 0;
                op
            }
            Enc::Exreg32 => Operand::new(Kind::Reg, bits(v, 0, 7) << 1).size(32),
            Enc::Diter => {
                let count = match bits(v, 9, 10) {
                    0 => 4,
                    n => n as u8,
                };
                Operand::new(Kind::Reg, bits(v, 1, 8))
                    .size(size32(bit(v, 0)))
                    .count(count)
            }
            Enc::Dldcf => {
                if bits(v, 9, 10) != 0b01 {
                    return None;
                }
                Operand::new(Kind::Reg, bits(v, 1, 8))
                    .size(size32(bit(v, 0)))
                    .count(3)
            }
            Enc::Cf => {
                if bit(v, 8) == 0 {
                    Operand::new(Kind::Cf, bits(v, 0, 7))
                } else {
                    Operand::new(Kind::Reg, bits(v, 0, 7))
                }
            }
            Enc::Cfperspective => Operand::new(Kind::Cf, bits(v, 0, 7)),
            Enc::Itersample => match bits(v, 8, 9) {
                0b11 => Operand::new(Kind::Reg, bits(v, 0, 7)),
                0b01 => Operand::new(Kind::Imm, bits(v, 0, 7)),
                _ if bits(v, 0, 7) == 0 => Operand::NONE,
                _ => return None,
            },
            Enc::Discard => {
                if bit(v, 8) == 0 {
                    Operand::new(Kind::Reg, bits(v, 0, 7))
                } else {
                    Operand::new(Kind::Imm, bits(v, 0, 7))
                }
            }
            // The 64-bit base address of a memory access: a register pair or
            // a uniform pair, at an even half.
            Enc::Membase => {
                if bit(v, 0) != 0 {
                    return None;
                }
                let kind = if bit(v, 8) == 0 {
                    Kind::Reg
                } else {
                    Kind::Uniform
                };
                Operand::new(kind, bits(v, 1, 7) << 1).size(64)
            }
            // The index of a memory access: a 32-bit register, zero-extended
            // (bit 17) or sign-extended (`.sx`), or a 16-bit immediate,
            // sign-extended (bit 17 clear) or zero-extended.
            Enc::Memindex => {
                if bit(v, 16) == 0 {
                    if bit(v, 0) != 0 || bits(v, 8, 15) != 0 {
                        return None;
                    }
                    let mut op = Operand::new(Kind::Reg, bits(v, 1, 7) << 1).size(32);
                    op.sx = bit(v, 17) == 0;
                    op
                } else if bit(v, 17) == 0 {
                    Operand::new(Kind::Imm, bits(v, 0, 15) as u16 as i16 as i64 as u64)
                } else {
                    Operand::new(Kind::Imm, bits(v, 0, 15))
                }
            }
            // GZ23: the state slot a state store of a preamble fills.
            Enc::StateTs => Operand::new(Kind::Ts, bits(v, 0, 6)),
            Enc::StateSs => Operand::new(Kind::Ss, bits(v, 0, 6)),
            // The 64-bit uniform base of a state store, in units of four
            // halves.
            Enc::Ureg64Shift2 => Operand::new(Kind::Uniform, bits(v, 0, 4) << 2).size(64),
            // The byte offset of a state store from its base: a 32-bit
            // register (an even half) or a 31-bit immediate.
            Enc::HeapOffs => {
                if bit(v, 31) == 0 {
                    if bit(v, 0) != 0 || bits(v, 9, 30) != 0 {
                        return None;
                    }
                    Operand::new(Kind::Reg, bits(v, 0, 8)).size(32)
                } else {
                    Operand::new(Kind::Imm, bits(v, 0, 30))
                }
            }
            // GZ15: the old value of an atomic, a 32-bit register, or none
            // where bit 8 is clear (and the register field zero).
            Enc::AtomicDest => {
                if bit(v, 8) == 1 {
                    Operand::new(Kind::Reg, bits(v, 0, 7)).size(32)
                } else if bits(v, 0, 8) == 0 {
                    Operand::NONE
                } else {
                    return None;
                }
            }
            Enc::LocalAtomicDest => {
                if bits(v, 8, 9) == 0b11 {
                    Operand::new(Kind::Reg, bits(v, 0, 7)).size(32)
                } else if bits(v, 0, 8) == 0 {
                    Operand::NONE
                } else {
                    return None;
                }
            }
            // The operand of an atomic: one 32-bit register, two for a
            // compare and exchange (bits 8 to 11 are the operation).
            Enc::AtomicSource => {
                let count = if bits(v, 8, 11) == 0b0011 { 2 } else { 1 };
                Operand::new(Kind::Reg, bits(v, 0, 7)).size(32).count(count)
            }
            // The byte address of a local memory access: a 16-bit
            // register, zero, or a 16-bit uniform.
            Enc::LocalMembase => match (bit(v, 8), bit(v, 9)) {
                (0, 0) => Operand::new(Kind::Reg, bits(v, 0, 7)),
                (0, _) if bits(v, 0, 7) == 0 => Operand::NONE,
                (0, _) => return None,
                _ => Operand::new(Kind::Uniform, bits(v, 0, 7) | bit(v, 9) << 8),
            },
            // The index of a local memory access: a 16-bit register or a
            // signed 16-bit immediate.
            Enc::LocalMemindex => {
                if bit(v, 16) == 1 {
                    Operand::new(Kind::Imm, bits(v, 0, 15) as u16 as i16 as i64 as u64)
                } else if bits(v, 8, 16) == 0 {
                    Operand::new(Kind::Reg, bits(v, 0, 7))
                } else {
                    return None;
                }
            }
        })
    }
}

/// The value names of an enumerated modifier; `None` is a value that has no
/// name, and `Some("")` a default that prints nothing.
type EnumTable = &'static [(u32, &'static str)];

/// The special registers of `mov` from one (GF23).
pub const SR: EnumTable = &[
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

/// The float conditions of `csel` and of the control flow instructions.
/// The `n` forms are the negations; `fltn` and `fgtn` are the conditions of
/// a minimum and a maximum, true where the second source is a NaN.
pub const FCOND: EnumTable = &[
    (0, "feq"),
    (1, "flt"),
    (2, "fgt"),
    (3, "fltn"),
    (5, "fgte"),
    (6, "flte"),
    (7, "fgtn"),
    (8, "fneq"),
    (9, "fnlt"),
    (10, "fngt"),
    (11, "fnltn"),
    (13, "fngte"),
    (14, "fnlte"),
    (15, "fngtn"),
];

/// The left shift of the added source of `iadd` and `imadd`.
const SHIFT: EnumTable = &[
    (0, ""),
    (1, "lsl 1"),
    (2, "lsl 2"),
    (3, "lsl 3"),
    (4, "lsl 4"),
];

/// The rounding of a conversion.
pub const ROUND: EnumTable = &[(0, "rtz"), (1, "rte")];

const GROUP: EnumTable = &[(0, "a"), (1, "b")];

/// The operations of `atomic` and `latomic` (GZ15, GF24).
/// The window of a subgroup instruction: its quad or its whole SIMD
/// group of 32 threads (GZ17).
pub const QUAD: EnumTable = &[(0, "quad"), (1, "")];

/// The lanes a `shuffle` reads: the index itself, or the thread's own lane
/// combined with it.
pub const SHUFFLE_OP: EnumTable = &[(0, ""), (1, "xor"), (2, "up"), (3, "down")];

/// The operations of the subgroup arithmetic `quad` and `simd`.
pub const SUBOP: EnumTable = &[
    (0, "and"),
    (1, "fadd"),
    (2, "or"),
    (3, "fmul"),
    (4, "xor"),
    (5, "fmin"),
    (7, "fmax"),
    (16, "iadd"),
    (20, "smin"),
    (22, "smax"),
    (28, "umin"),
    (30, "umax"),
];

pub const ATOMIC: EnumTable = &[
    (0, "add"),
    (1, "sub"),
    (2, "xchg"),
    (3, "cmpxchg"),
    (4, "umin"),
    (5, "imin"),
    (6, "umax"),
    (7, "imax"),
    (8, "and"),
    (9, "or"),
    (10, "xor"),
];

/// The cache coherency of a memory access; the default prints nothing.
pub const COHERENCY: EnumTable = &[(0, ""), (1, "coherent1"), (2, "coherent2"), (3, "coherent")];

/// The stride of the index of a local memory access, in elements (G1120).
/// Mesa writes 0, with the index 0.
pub const STRIDE: EnumTable = &[(0, ""), (1, "stride1"), (2, "stride2"), (4, "stride4")];

/// Where an iterator interpolates.
pub const INTERPOLATION: EnumTable = &[(0, ""), (1, "sample"), (2, "centroid"), (3, "sample")];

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

pub const MASK: EnumTable = &[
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

/// The level modes of `smpf` and `smpi`.
pub const LOD_TYPE: EnumTable = &[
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
    /// An immediate, printed signed when the flag is set.
    Imm(&'static str, Field, bool),
    Mod(&'static str, ModKind, Field),
}

/// The instructions of the table, in the order of AGX2, which is the order
/// in which an encoding is matched (an alias before the general form).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Ldimm16,
    Ldimm32,
    Mfsr,
    Iadd,
    Isub,
    Imul,
    Imadd,
    Imsub,
    U8ToF,
    S8ToF,
    FToU16,
    FToS16,
    U16ToF,
    S16ToF,
    FToU32,
    FToS32,
    U32ToF,
    S32ToF,
    Shl,
    Shr,
    Bfi,
    Bfeil,
    Extr,
    Shlhi,
    Shrhi,
    Asr,
    Asrh,
    Ffma,
    Hfma,
    Fadd,
    Fmul,
    Hadd,
    Hmul,
    NotA,
    Mov,
    Not,
    MovA,
    Zero,
    And,
    Andn1,
    Andn2,
    Xor,
    Or,
    Nor,
    Xnor,
    Orn1,
    Orn2,
    Nand,
    One,
    Bitrev,
    Popcnt,
    Ffs,
    Intl,
    Floor,
    Rsqrts,
    Rcp,
    Rsqrt,
    Sinr,
    Dfdx,
    Dfdy,
    Sinc,
    Log2,
    Exp2,
    Ceil,
    Trunc,
    Rint,
    Stop,
    Trap,
    JmpIncomplete,
    Ret,
    CallReg,
    JmpAny,
    Call,
    JmpNone,
    PopExec,
    IfIcmp,
    ElseIcmp,
    WhileIcmp,
    UpdateExec,
    IfFcmp,
    ElseFcmp,
    WhileFcmp,
    Icsel,
    Fcsel,
    Wait,
    UniformStore,
    StTile,
    Smpf,
    Smpi,
    Imgwblk,
    Imgw,
    PixWait,
    PixRel,
    NoVar,
    StVar,
    LdTile,
    /// The masks of the samples that share a colour of the pixel (G621).
    /// The name is ours: no public source has one.
    LdColorMasks,
    SampleMask,
    ZsEmit,
    Iter,
    Iterproj,
    Ldcf,
    Load,
    Store,
    TexStateStore,
    SamplerStateStore,
    Atomic,
    Latomic,
    Lload,
    Lstore,
    StackLoad,
    StackStore,
    StackAdjust,
    Barrier,
    MemoryBarrier,
    ImageBarrier1,
    ImageBarrier2,
    ImageBarrier3,
    ImageBarrier4,
    FlushMemoryToTexture,
    MemoryBarrier2,
    MemoryBarrier3,
    UnknownBarrier1,
    UnknownBarrier2,
    UnknownBarrier3,
    DeviceBarrier1,
    DeviceBarrier2,
    Ballot,
    IcmpBallot,
    FcmpBallot,
    Shuffle,
    Quad,
    Simd,
}

/// The memory barriers of GF24: the instructions of AGX2's group "Memory
/// barrier", with their bits `a`, `b` and `c`.
const MEMORY_BARRIERS: [(Op, &str, &str, &str, &str); 13] = [
    (Op::MemoryBarrier, "memory_barrier", "01", "10", "1001"),
    (Op::ImageBarrier1, "image_barrier_1", "10", "10", "1010"),
    (Op::ImageBarrier2, "image_barrier_2", "11", "10", "1010"),
    (Op::ImageBarrier3, "image_barrier_3", "10", "01", "1010"),
    (Op::ImageBarrier4, "image_barrier_4", "11", "01", "1010"),
    (
        Op::FlushMemoryToTexture,
        "flush_memory_to_texture",
        "00",
        "00",
        "0100",
    ),
    (Op::MemoryBarrier2, "memory_barrier_2", "10", "10", "1001"),
    (Op::MemoryBarrier3, "memory_barrier_3", "10", "01", "1001"),
    (Op::UnknownBarrier1, "unknown_barrier_1", "00", "11", "0011"),
    (Op::UnknownBarrier2, "unknown_barrier_2", "00", "11", "0000"),
    // G2051 (card #3484), mark TR: in kernels of the setup window of 27.3.1,
    // behind a block image write. No public table names these three fields
    // together. It is taken as the strongest barrier that the translation
    // has (the operator's answer to question 74).
    (Op::UnknownBarrier3, "unknown_barrier_3", "00", "10", "1010"),
    (Op::DeviceBarrier1, "device_barrier_1", "11", "01", "1001"),
    (Op::DeviceBarrier2, "device_barrier_2", "11", "10", "1001"),
];

impl Op {
    /// The name of the instruction in AGX2.
    pub fn name(self) -> &'static str {
        match self {
            Op::Ldimm16 => "ldimm16",
            Op::Ldimm32 => "ldimm32",
            Op::Mfsr => "mfsr",
            Op::Iadd => "iadd",
            Op::Isub => "isub",
            Op::Imul => "imul",
            Op::Imadd => "imadd",
            Op::Imsub => "imsub",
            Op::U8ToF => "u8_to_f",
            Op::S8ToF => "s8_to_f",
            Op::FToU16 => "f_to_u16",
            Op::FToS16 => "f_to_s16",
            Op::U16ToF => "u16_to_f",
            Op::S16ToF => "s16_to_f",
            Op::FToU32 => "f_to_u32",
            Op::FToS32 => "f_to_s32",
            Op::U32ToF => "u32_to_f",
            Op::S32ToF => "s32_to_f",
            Op::Shl => "shl",
            Op::Shr => "shr",
            Op::Bfi => "bfi",
            Op::Bfeil => "bfeil",
            Op::Extr => "extr",
            Op::Shlhi => "shlhi",
            Op::Shrhi => "shrhi",
            Op::Asr => "asr",
            Op::Asrh => "asrh",
            Op::Ffma => "ffma",
            Op::Hfma => "hfma",
            Op::Fadd => "fadd",
            Op::Fmul => "fmul",
            Op::Hadd => "hadd",
            Op::Hmul => "hmul",
            Op::NotA => "not_a",
            Op::Mov => "mov",
            Op::Not => "not",
            Op::MovA => "mov_a",
            Op::Zero => "zero",
            Op::And => "and",
            Op::Andn1 => "andn1",
            Op::Andn2 => "andn2",
            Op::Xor => "xor",
            Op::Or => "or",
            Op::Nor => "nor",
            Op::Xnor => "xnor",
            Op::Orn1 => "orn1",
            Op::Orn2 => "orn2",
            Op::Nand => "nand",
            Op::One => "one",
            Op::Bitrev => "bitrev",
            Op::Popcnt => "popcnt",
            Op::Ffs => "ffs",
            Op::Intl => "intl",
            Op::Floor => "floor",
            Op::Rsqrts => "rsqrts",
            Op::Rcp => "rcp",
            Op::Rsqrt => "rsqrt",
            Op::Sinr => "sinr",
            Op::Dfdx => "dfdx",
            Op::Dfdy => "dfdy",
            Op::Sinc => "sinc",
            Op::Log2 => "log2",
            Op::Exp2 => "exp2",
            Op::Ceil => "ceil",
            Op::Trunc => "trunc",
            Op::Rint => "rint",
            Op::Stop => "stop",
            Op::Trap => "trap",
            Op::JmpIncomplete => "jmp_incomplete",
            Op::Ret => "ret",
            Op::CallReg => "call_reg",
            Op::JmpAny => "jmp_any",
            Op::Call => "call",
            Op::JmpNone => "jmp_none",
            Op::PopExec => "pop_exec",
            Op::IfIcmp => "if_icmp",
            Op::ElseIcmp => "else_icmp",
            Op::WhileIcmp => "while_icmp",
            Op::UpdateExec => "update_exec",
            Op::IfFcmp => "if_fcmp",
            Op::ElseFcmp => "else_fcmp",
            Op::WhileFcmp => "while_fcmp",
            Op::Icsel => "icsel",
            Op::Fcsel => "fcsel",
            Op::Wait => "wait",
            Op::UniformStore => "uniform_store",
            Op::StTile => "st_tile",
            Op::Smpf => "smpf",
            Op::Smpi => "smpi",
            Op::Imgwblk => "imgwblk",
            Op::Imgw => "imgw",
            Op::PixWait => "pixwait",
            Op::PixRel => "pixrel",
            Op::NoVar => "no_var",
            Op::StVar => "st_var",
            Op::LdTile => "ld_tile",
            Op::LdColorMasks => "ld_color_masks",
            Op::SampleMask => "sample_mask",
            Op::ZsEmit => "zs_emit",
            Op::Iter => "iter",
            Op::Iterproj => "iterproj",
            Op::Ldcf => "ldcf",
            Op::Load => "load",
            Op::Store => "store",
            Op::TexStateStore => "tex_state_store",
            Op::SamplerStateStore => "sampler_state_store",
            Op::Atomic => "atomic",
            Op::Latomic => "latomic",
            Op::Lload => "lload",
            Op::Lstore => "lstore",
            Op::StackLoad => "stack_load",
            Op::StackStore => "stack_store",
            Op::StackAdjust => "stack_adjust",
            Op::Barrier => "barrier",
            Op::Ballot => "ballot",
            Op::IcmpBallot => "icmp_ballot",
            Op::FcmpBallot => "fcmp_ballot",
            Op::Shuffle => "shuffle",
            Op::Quad => "quad",
            Op::Simd => "simd",
            o => MEMORY_BARRIERS
                .iter()
                .find(|b| b.0 == o)
                .map(|b| b.1)
                .expect("a memory barrier"),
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
    /// Bits the decoder takes, unread, at any offset (`Spec::unread`).
    unread: u128,
    /// A flag's bit, and the bits the decoder takes, unread, while that
    /// flag is clear (`Spec::unread_without`).
    unread_without: (u128, u128),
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
            unread: 0,
            unread_without: (0, 0),
        }
    }

    /// A bit that no public source names, seen set in programs of Apple's
    /// driver at offsets other than the first (macos-m1 GPU YC8, Q4 of the
    /// operator, O1). The decoder takes it anywhere and does not read it.
    /// Mark TR (HM4): a guess one trace supports. Where a comment names a
    /// program of `hv/scripts/macos-m1-bits`, a real M1 computes the same with
    /// the bit set and clear in it (card #3680).
    fn unread(mut self, spec: &str) -> Spec {
        self.unread |= self.field(spec).mask();
        self
    }

    /// The bit that ends the helper pixels: the pixels of a quad outside the
    /// triangle take no part in what follows the instruction. The Metal
    /// compiler sets it on the first instruction behind the last derivative,
    /// sample or load of the tile. Measured on a real M1 (card #3680) with
    /// `help_*` and `before_*` of `hv/scripts/macos-m1-bits`: set or clear, the
    /// result of the instruction and each pixel are the same. Only set in front
    /// of a derivative or a sample, where the compiler does not set it, it
    /// changes that one at the edge of the triangle, and by the same pixels in
    /// each instruction. So the decoder does not read it: Vulkan ends its helper
    /// invocations by itself.
    fn helpers_end(self, spec: &str) -> Spec {
        self.unread(spec)
    }

    /// A bit that a public source names as part of a field which acts only
    /// with the flag `flag`, seen set where that flag is clear. The decoder
    /// takes it there and does not read it; with the flag set it stays an
    /// unknown bit. This is no use of the rule for bits that no source
    /// names (Q9 = O1): each bit here has an answer of the operator of its
    /// own. Mark TR (HM4), unproven.
    fn unread_without(mut self, flag: &str, spec: &str) -> Spec {
        self.unread_without = (self.field(flag).mask(), self.field(spec).mask());
        self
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
        self.parts.push(Part::Imm(name, field, false));
        self
    }

    fn signed_imm(mut self, name: &'static str, spec: &str) -> Spec {
        let field = self.field(spec);
        self.parts.push(Part::Imm(name, field, true));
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
                Part::Dest(_, f) | Part::Src(_, f) | Part::Imm(_, f, _) | Part::Mod(_, _, f) => {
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
const SRC3: &str = "40:49 -10:-9";
/// The float sources (`fsrc1` to `fsrc3` of AGX2).
const FSRC1: &str = "16:27 -6:-5";
const FSRC2: &str = "28:39 -8:-7";
const FSRC3: &str = "40:51 -10:-9";
/// The half sources (`hsrc1` to `hsrc3` of AGX2).
///
/// G2831 (card #3680): their last bit (27, 39 and 51) clamps the source to 0
/// to 1, after `abs` and `neg`. Mesa's table and the applegpu documentation
/// end the source one bit earlier. Measured on a real M1 with the programs
/// `half`, `satsrc` and `clamp_*` of `hv/scripts/macos-m1-bits`: the compiler
/// sets the bit for `saturate` of a source, and all 65,536 halves are clamped
/// so, a NaN to 0. The bits were taken unread before (G34, G47 to G49, G373,
/// G374 and G442).
const HSRC1: &str = "16:27 -6:-5";
const HSRC2: &str = "28:39 -8:-7";
const HSRC3: &str = "40:51 -10:-9";

static TABLE: LazyLock<Vec<Spec>> = LazyLock::new(|| {
    use Enc::*;
    let mut t = vec![
        Spec::new(Op::Ldimm16, "ldimm", (4, 6))
            .exact("0:6 8", "01100010")
            .dest(Dalu, DEST1)
            .imm("imm", "16:31")
            // G518 (card #3046, TR, Q9 = O1): bit 46 of the 6-byte form, as
            // that of `mov` is (G39), in our own fragment shaders that write
            // a constant channel. `help_ldimm16`.
            .helpers_end("46")
            .done(),
        Spec::new(Op::Ldimm32, "ldimm", (6, 8))
            .exact("0:6 8", "11100010")
            .dest(Dalu, DEST1)
            .imm("imm", "16:47")
            // G20 (GPU YC5) and G2397 (card #3580): the applegpu
            // documentation names bit 62 of the 8-byte form `kill`, "Kill
            // helper invocations". Mesa's table does not have it. A draw
            // takes it off, as that of the derivatives (G370): it is the bit of
            // `Spec::helpers_end`.
            .flag("kill", "62")
            .done(),
        Spec::new(Op::Mfsr, "mov", (4, 4))
            .exact("0:6 15", "01110010")
            // G463 (card #3027, TR, Q9 = O1): bit 30, the one after the
            // destination as bit 46 of `mov` is, in a fragment program of our
            // own that reads a texture at its own pixel. `help_place`.
            .helpers_end("30")
            .dest(Dalu, DEST1)
            .enumerated("sr", SR, "16:21 26:27")
            .done(),
    ];
    // Slice 3: the integer, bit, conversion and float operations.
    for (op, name, negate) in [(Op::Iadd, "iadd", "0"), (Op::Isub, "isub", "1")] {
        t.push(
            Spec::new(op, name, (8, 8))
                .exact("0:5 15", "0001110")
                .exact("27", negate)
                .dest(Dalu64, "7:14 44:45")
                .src(Add, "16:26 42:43")
                .src(Add, "28:38 40:41")
                .enumerated("shift", SHIFT, "39 52:53")
                .flag("sat", "6")
                .done(),
        );
    }
    t.push(
        Spec::new(Op::Imul, "imul", (8, 8))
            .exact("0:5 15", "0011110")
            .zero("27 40:50 54:55 39 52:53")
            .dest(Dalu64, "7:14 60:61")
            .src(Mul, "16:26 58:59")
            .src(Mul, "28:38 56:57")
            .flag("sat", "6")
            .done(),
    );
    for (op, name, negate) in [(Op::Imadd, "imadd", "0"), (Op::Imsub, "imsub", "1")] {
        t.push(
            Spec::new(op, name, (8, 8))
                .exact("0:5 15", "0011110")
                .exact("27", negate)
                .dest(Dalu64, "7:14 60:61")
                .src(Mul, "16:26 58:59")
                .src(Mul, "28:38 56:57")
                .src(Add, "40:50 54:55")
                .enumerated("shift", SHIFT, "39 52:53")
                .flag("sat", "6")
                .done(),
        );
    }
    for (op, name, mode) in [
        (Op::U8ToF, "u8_to_f", "000000"),
        (Op::S8ToF, "s8_to_f", "000001"),
        (Op::FToU16, "f_to_u16", "000100"),
        (Op::FToS16, "f_to_s16", "000101"),
        (Op::U16ToF, "u16_to_f", "000110"),
        (Op::S16ToF, "s16_to_f", "000111"),
        (Op::FToU32, "f_to_u32", "001000"),
        (Op::FToS32, "f_to_s32", "001001"),
        (Op::U32ToF, "u32_to_f", "001010"),
        (Op::S32ToF, "s32_to_f", "001011"),
    ] {
        t.push(
            Spec::new(op, name, (6, 6))
                .exact("0:6 15", "10111110")
                .exact("16:21", mode)
                .zero("22:25 38:39 42:43")
                .dest(Dalu, DEST1)
                .src(Alu, "28:37 40:41")
                .enumerated("round", ROUND, "26:27")
                .done(),
        );
    }
    for (op, name, opcode) in [(Op::Shl, "shl", "000"), (Op::Shr, "shr", "001")] {
        let spec = Spec::new(op, name, (8, 8));
        t.push(
            // G980 (card #3153, TR, Q9 = O1): bit 62 of `shr`, the one after
            // the destination as bit 46 of `mov` is (G39), on the first
            // instruction that is no wait after a load of the pixel, in
            // fragment shaders of our own with four samples. `help_shr`.
            if op == Op::Shr {
                spec.helpers_end("62")
            } else {
                spec
            }
            .exact("0:6", "0101110")
            .exact("15 26:27", opcode)
            .zero("16:25 58:59 38:39 50:51 63")
            .dest(Dalu, DEST1)
            .src(Alu, SRC2)
            .src(Alu, SRC3)
            .done(),
        );
    }
    for (op, name, opcode) in [
        (Op::Bfi, "bfi", "000"),
        (Op::Bfeil, "bfeil", "001"),
        (Op::Extr, "extr", "010"),
        (Op::Shlhi, "shlhi", "100"),
        (Op::Shrhi, "shrhi", "101"),
        (Op::Asr, "asr", "011"),
        (Op::Asrh, "asrh", "111"),
    ] {
        t.push(
            Spec::new(op, name, (8, 8))
                .exact("0:6", "0101110")
                .exact("15 26:27", opcode)
                .dest(Dalu, DEST1)
                .src(Alu, SRC1)
                .src(Alu, SRC2)
                .src(Alu, SRC3)
                .imm("bitmask", "38:39 50:51 63")
                .done(),
        );
    }
    t.extend([
        Spec::new(Op::Ffma, "ffma", (6, 8))
            .exact("0:5", "111010")
            // G2830 (card #3680): bit 52 of the 8-byte form makes it the last
            // step of `pow` (`Tx::power`). It was taken unread before (G32).
            .flag("pow", "52")
            .dest(Dalu, DEST1)
            .src(Float, FSRC1)
            .src(Float, FSRC2)
            .src(Float, FSRC3)
            .flag("sat", "6")
            .done(),
        Spec::new(Op::Hfma, "hfma", (6, 8))
            .exact("0:5", "110110")
            // G2613 (card #3638, TR, Q9 = O1): bit 62, the one after the
            // destination as bit 46 is in the 6-byte forms of `hadd` and
            // `hmul` (G465), in a fragment shader of the desktop of 27.3.1.
            // `help_hfma`.
            .helpers_end("62")
            .dest(Dhalf, DEST1)
            // G2050 (card #3484), mark TR: bit 23, the size bit of a
            // uniform in the 32-bit float sources, where the first source
            // is a uniform. Both public tables leave it out for a half
            // source. In the fragment shaders of the setup window of
            // 27.3.1 each such uniform holds a plain decimal number as 32
            // bits and nothing sensible as 16, and other instructions of
            // the same shader read it as 32 bits. G2396 (card #3580), mark
            // TR: so has the second source, in a fragment shader of the
            // page after the language window. The third source, and `hadd`
            // and `hmul`, were not seen with it and stay refused.
            .src(HalfWide, HSRC1)
            .src(HalfWide, HSRC2)
            .src(Half, HSRC3)
            .flag("sat", "6")
            .done(),
    ]);
    for (op, name, opcode) in [(Op::Fadd, "fadd", "101010"), (Op::Fmul, "fmul", "011010")] {
        let spec = Spec::new(op, name, (4, 6));
        // G364 (card #3002, TR, Q9 = O1): bit 46 of `fadd`, the one after
        // the destination, in the fragment shaders of the setup. Mesa's
        // table and the applegpu documentation both end it at bit 45.
        // G1979 (card #3444, TR, Q9 = O1): bit 46 of `fmul` as well, in a
        // fragment shader of the setup of 27.3.1. `help_fadd`, `help_dvd`.
        let spec = spec.helpers_end("46");
        // G2832 (card #3680): bit 47 of `fmul` makes it the second step of a
        // division of halves (`Tx::quotient`). It was taken unread before
        // (G30).
        let spec = match op {
            Op::Fmul => spec.flag("quotient", "47"),
            _ => spec,
        };
        t.push(
            spec.exact("0:5", opcode)
                .dest(Dalu, DEST1)
                .src(Float, FSRC1)
                .src(Float, FSRC2)
                .flag("sat", "6")
                .done(),
        );
    }
    for (op, name, opcode) in [(Op::Hadd, "hadd", "100110"), (Op::Hmul, "hmul", "010110")] {
        let spec = Spec::new(op, name, (4, 6));
        t.push(
            // G465 (card #3027, TR, Q9 = O1): bit 46 of both, the one after
            // the destination as in `fadd` (G364), in fragment programs of
            // our own that read the tile. `help_hadd`, `help_hmul`.
            spec.helpers_end("46")
                .exact("0:5", opcode)
                .dest(Dhalf, DEST1)
                .src(Half, HSRC1)
                .src(Half, HSRC2)
                .flag("sat", "6")
                .done(),
        );
    }
    for (op, name, opcode) in [
        (Op::NotA, "not_a", "1100"),
        (Op::Mov, "mov", "1010"),
        (Op::Not, "not", "0101"),
        (Op::MovA, "mov_a", "0011"),
    ] {
        let spec = Spec::new(op, name, (6, 6))
            .exact("0:6", "1111110")
            .zero("15")
            .zero("28:37 40:41")
            .exact("26:27 38:39", opcode)
            .dest(Dalu, DEST1)
            .src(Alu, SRC1);
        // G16 of YC5 and G39 of YC10 (TR): bit 46 of a `mov`, on the first
        // instruction of the background program Apple's driver made for
        // our clear, then on other instructions of the window server's
        // programs (Q9 = O1). `help_mov`.
        let spec = if op == Op::Mov {
            spec.helpers_end("46")
        } else {
            spec
        };
        t.push(spec.done());
    }
    for (op, name, opcode) in [
        (Op::Zero, "zero", "0000"),
        (Op::And, "and", "1000"),
        (Op::Andn1, "andn1", "0100"),
        (Op::Andn2, "andn2", "0010"),
        (Op::Xor, "xor", "0110"),
        (Op::Or, "or", "1110"),
        (Op::Nor, "nor", "0001"),
        (Op::Xnor, "xnor", "1001"),
        (Op::Orn1, "orn1", "1101"),
        (Op::Orn2, "orn2", "1011"),
        (Op::Nand, "nand", "0111"),
        (Op::One, "one", "1111"),
    ] {
        let spec = Spec::new(op, name, (6, 6))
            .exact("0:6", "1111110")
            .zero("15")
            .exact("26:27 38:39", opcode)
            .dest(Dalu, DEST1)
            .src(Alu, SRC1)
            .src(Alu, SRC2);
        // G2063 (card #3484, TR, Q9 = O1): bit 46 of `and`, the one after the
        // destination as bit 46 of `mov` is, in a fragment program of the
        // window server of 27.3.1. G2397 (card #3580, TR, Q9 = O1): the same
        // bit of `andn1`, in a fragment program of its setup. `help_and`,
        // `help_andn`.
        let spec = if matches!(op, Op::And | Op::Andn1) {
            spec.helpers_end("46")
        } else {
            spec
        };
        t.push(spec.done());
    }
    for (op, name, opcode) in [
        (Op::Bitrev, "bitrev", "01"),
        (Op::Popcnt, "popcnt", "10"),
        (Op::Ffs, "ffs", "11"),
    ] {
        t.push(
            Spec::new(op, name, (6, 6))
                .exact("0:6", "0111110")
                .zero("15")
                .exact("26:27", opcode)
                .zero("28:39")
                .dest(Dalu, DEST1)
                .src(Alu, "16:25 42:43")
                .done(),
        );
    }
    t.push(
        Spec::new(Op::Intl, "intl", (6, 6))
            .exact("0:6", "0111110")
            .zero("15")
            .zero("26:27")
            .zero("38:39")
            .dest(Dalu, DEST1)
            .src(Alu, "16:25 42:43")
            .src(Alu, "28:37 40:41")
            .done(),
    );
    for (op, name, opcode) in [
        (Op::Floor, "floor", "000000"),
        (Op::Rsqrts, "rsqrts", "000001"),
        (Op::Rcp, "rcp", "001000"),
        (Op::Rsqrt, "rsqrt", "001001"),
        (Op::Sinr, "sinr", "001010"),
        (Op::Dfdx, "dfdx", "000100"),
        (Op::Dfdy, "dfdy", "000110"),
        (Op::Sinc, "sinc", "001110"),
        (Op::Log2, "log2", "001100"),
        (Op::Exp2, "exp2", "001101"),
        (Op::Ceil, "ceil", "010000"),
        (Op::Trunc, "trunc", "100000"),
        (Op::Rint, "rint", "110000"),
    ] {
        let spec = Spec::new(op, name, (4, 6))
            .exact("0:5", "001010")
            .exact("28:33", opcode)
            .zero("34:41")
            .dest(Dalu, DEST1)
            .src(Float, FSRC1)
            .flag("sat", "6");
        // G370 (card #3002): the applegpu documentation names bit 46 of the
        // derivatives `kill`, "Kill helper invocations". Mesa's table does
        // not have it. It is the bit of `Spec::helpers_end`
        // (`help_derivative`).
        let spec = if matches!(op, Op::Dfdx | Op::Dfdy) {
            spec.flag("kill", "46")
        } else if matches!(op, Op::Rcp | Op::Floor) {
            // G2397 (card #3580, TR, Q9 = O1): bit 46 of `rcp`, the one
            // after the destination as bit 46 of `mov` is, in a fragment
            // program of the setup of 27.3.1. G1614 (card #3262, TR,
            // Q9 = O1): the same bit of `floor`, in a fragment program of
            // the login window of 27.3.1. `help_dvd`, `help_floor`.
            spec.helpers_end("46")
        } else {
            spec
        };
        t.push(spec.done());
    }
    // Slice 2: control flow.
    t.extend([
        Spec::new(Op::Stop, "stop", (2, 2))
            .exact("0:15", "0000000010001000")
            .done(),
        Spec::new(Op::Trap, "trap", (2, 2))
            .exact("0:15", "0000000000001000")
            .done(),
        Spec::new(Op::JmpIncomplete, "jmp_incomplete", (4, 4))
            .zero("0:15 24:31")
            .imm("offset", "16:23")
            .done(),
    ]);
    for (op, name, display, opcode) in [
        (Op::Ret, "ret", "ret", "0010100"),
        (Op::CallReg, "call_reg", "call", "0000100"),
    ] {
        let _ = name;
        t.push(
            Spec::new(op, display, (2, 2))
                .exact("0:6", opcode)
                .src(Exreg32, "9:15")
                .done(),
        );
    }
    for (op, name, opcode) in [
        (Op::JmpAny, "jmp_any", "1100000000000000"),
        (Op::Call, "call", "1100000000010000"),
        (Op::JmpNone, "jmp_none", "1100000000100000"),
    ] {
        t.push(
            Spec::new(op, name, (6, 6))
                .exact("0:15", opcode)
                .signed_imm("offset", "16:47")
                .done(),
        );
    }
    t.push(
        Spec::new(Op::PopExec, "pop_exec", (6, 6))
            .exact("0:6", "1010010")
            .exact("9:10", "11")
            .zero("13:47")
            .imm("nest", "11:12")
            .flag("cache", "7")
            .done(),
    );
    for (op, display, opcode) in [
        (Op::IfIcmp, "if", "00"),
        (Op::ElseIcmp, "else", "01"),
        (Op::WhileIcmp, "while", "10"),
    ] {
        t.push(
            Spec::new(op, display, (6, 6))
                .exact("0:6", "1010010")
                .exact("9:10", opcode)
                .zero("26:27 38:39 44:45")
                .imm("nest", "11:12")
                .flag("cache", "7")
                .enumerated("cond", ICOND, "13:15 8")
                .src(Alu, SRC1)
                .src(Alu, SRC2)
                .done(),
        );
    }
    t.push(
        Spec::new(Op::UpdateExec, "update_exec", (6, 6))
            .exact("0:6", "1000010")
            .zero("8:45")
            .flag("cache", "7")
            .done(),
    );
    for (op, display, opcode) in [
        (Op::IfFcmp, "if", "00"),
        (Op::ElseFcmp, "else", "01"),
        (Op::WhileFcmp, "while", "10"),
    ] {
        t.push(
            Spec::new(op, display, (6, 6))
                .exact("0:6", "1000010")
                .exact("9:10", opcode)
                .zero("44:45")
                .src(Float, FSRC1)
                .src(Float, FSRC2)
                .imm("nest", "11:12")
                .flag("cache", "7")
                .enumerated("cond", FCOND, "13:15 8")
                .done(),
        );
    }
    t.extend([
        Spec::new(Op::Icsel, "csel", (8, 10))
            .exact("0:6", "0010010")
            // G50 of YC14 (card #2928, TR, Q9 = O1): bit 78 of the 10-byte
            // form, the one after the high bits of the destination, in the
            // long fragment shader of G40. Mesa's table and the applegpu
            // documentation both end the destination at bit 77. `help_icsel`.
            .helpers_end("78")
            .dest(Dalu, DEST1)
            .src(Alu, SRC1)
            .src(Alu, SRC2)
            .src(Cmpsel, "40:48 -10:-9 8")
            .src(Cmpsel, "52:60 -12:-11 8")
            .enumerated("condition", ICOND, "61:63")
            .done(),
        Spec::new(Op::Fcsel, "csel", (8, 10))
            .exact("0:6", "0000010")
            // G360 (card #3002, TR, Q9 = O1): bit 78 of the 10-byte form,
            // as G50 has it for `icsel`, in the fragment shaders of the
            // first window. Mesa's table and the applegpu documentation
            // both end the destination at bit 77. `help_fcsel`.
            .helpers_end("78")
            .dest(Dalu, DEST1)
            .src(Float, FSRC1)
            .src(Float, FSRC2)
            .src(Cmpsel, "40:48 -10:-9 8")
            .src(Cmpsel, "52:60 -12:-11 8")
            .enumerated("condition", FCOND, "61:63")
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
            // G23 of YC6 (TR, Q4 = O1): bit 23, between the samples' high
            // bit and the format, in the background programs Apple's
            // driver made for the window server's passes and for ours.
            // What it does is read by the run of such a program, not here
            // (G473, `eot::tile_store_register`).
            // G2056 (card #3484, TR): bit 76, in the 10-byte form of a
            // kernel of the setup window of 27.3.1. Neither Mesa's compiler,
            // which writes 8 bytes only, nor applegpu names it. G2473 (card
            // #3597, TR): at an explicit place it adds 16 to the row, as bit 72
            // of an `ld_tile` adds 1 (G86).
            .unread("23")
            .flag("y16", "76")
            .done(),
    ]);
    for (op, name, intcoord) in [(Op::Smpf, "smpf", "0"), (Op::Smpi, "smpi", "1")] {
        let spec = Spec::new(op, name, (8, 12));
        // G29 of YC10 (TR, Q9 = O1): bit 30 of `smpf`, below `query_lod`,
        // in the fragment shaders of the window server's draws.
        // G36 of YC10 (TR, unproven): bit 86 of `smpf` in a sample with no
        // reference (`shadow`, bit 23, clear), in the same shaders. The
        // applegpu documentation names it, the low bit of its field
        // `compare`, and does not say what it does without a reference, so
        // the rule for unnamed bits (Q9 = O1) does not cover it. The
        // operator's own answer of 2026-12-22 (question 15 of card #2928)
        // is to ignore it. A wrong pixel is the accepted risk.
        // G375 (card #3002, TR, Q9 = O1): bit 46 of `smpf`, which Mesa's
        // table holds at 1 with no name and the applegpu documentation
        // lists in a field `q3`, is clear in fragment shaders of the setup.
        // Measured with `smpf_*` of `hv/scripts/macos-m1-bits` (card #3680):
        // none of the three changes a texel. The Metal compiler sets bit 30 at
        // the last use of the register of the level and bit 86 at the last use
        // of that of the offset, and clears bit 46 where a register comes
        // straight from an `iter`.
        let spec = if op == Op::Smpf {
            spec.unread("30 46").unread_without("23", "86")
        } else {
            spec.exact("46", "1")
        };
        t.push(
            spec.exact("0:5 7", "0110001")
                .exact("6", intcoord)
                .dest(Memory, "9:14 72:73 8 48:51")
                .exact("45", "1")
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
            .zero("69:77")
            .exact("43 46", "11")
            // Only the 10-byte form, as before: neither Mesa's compiler nor
            // a run wrote the 6-byte one.
            .exact("15", "1")
            .src(TileOffset, "9:14 56:57 67:68")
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
    // GZ16: the image write of a kernel, whose format is the PBE
    // descriptor's. The barriers Mesa writes around images are in
    // `MEMORY_BARRIERS`.
    t.push(
        Spec::new(Op::Imgw, "imgw", (6, 8))
            .exact("0:7", "11110001")
            // G550 (card #3058, TR): bit 46, which Mesa's table holds at 1
            // with no name and applegpu lists in an unnamed field. Apple's
            // compiler clears it at the first write of a value of which a
            // component comes from `ld_tile` or `iter`. No effect seen: our
            // own shaders on an M1, with that bit alone flipped both ways,
            // wrote the same texels. 0 of 15,728,640 were wrong in each of
            // eight shaders, all 65,536 half values gave the same rgba16f,
            // rgba8 and rgb10a2, discards and edges the same texels, and
            // overlapping draws came out of order as often in both states.
            // What it is for (a hint, perhaps) is not known. Card #3097: the
            // same word, in a kernel that writes a pixel of its imageblock
            // (G522), gives the same picture in both states too.
            .unread("46")
            .src(Pbesource, "9:14 56:57 8")
            .src(Heap, "48:52 39")
            .src(Texture, "32:37 62:63 38:39")
            .src(Coord, "16:21 58:59 22 47")
            .src(Uvs, "24:29 60:61 31")
            .exact("23 43", "11")
            .enumerated("dim", DIM, "40:42 55")
            .flag("rtz", "53")
            .enumerated("coherency", COHERENCY, "44:45")
            .done(),
    );
    // Slice 4 less sampling (GZ9): the pixel's wait and release, varyings
    // out and in, the tile read, the sample mask and the depth/stencil
    // emit.
    for (op, name, opcode) in [
        (Op::PixWait, "pixwait", "01001000"),
        (Op::PixRel, "pixrel", "01011000"),
    ] {
        t.push(
            Spec::new(op, name, (4, 4))
                .exact("0:7", opcode)
                .imm("i", "8:17")
                .imm("j", "22:23")
                .done(),
        );
    }
    t.extend([
        Spec::new(Op::NoVar, "no_var", (4, 4))
            .exact("0:9 22 31", "100001010001")
            .done(),
        Spec::new(Op::StVar, "st_var", (4, 4))
            .exact("0:6", "0010001")
            .zero("8:9 22")
            .exact("31", "1")
            .src(Exreg32, "10:14 24:25")
            .src(Uvs, "16:21 26:27 23")
            .flag("last", "7")
            .done(),
        Spec::new(Op::LdTile, "ld_tile", (8, 10))
            .exact("0:6", "1001001")
            .exact("35", "1")
            .dest(Memory, "9:14 60:61 8 36:39")
            .src(Tilecoord, "16:21 58:59 55")
            .src(Samples, "42:47 56:57 22")
            .imm("offset", "28:34 40:41")
            .enumerated("format", FORMAT, "24:27")
            .enumerated("mask", MASK, "36:39")
            // G86 (card #2957, TR): with an explicit place in the tile
            // (`TILE_PLACE`), bits 64 and 72 of the 10-byte form are added
            // to the x and the y of the coordinate. They were G62 (card
            // #2938) and G81 (card #2943).
            .flag("x1", "64")
            .flag("y1", "72")
            .done(),
        // G621 (cards #3120 and #3153, question 45): no public description
        // of the instruction set names this instruction: neither Mesa's
        // tables nor applegpu has the opcode. The Metal Shading Language
        // Specification (4.1, section 6.14) describes its value, as
        // `get_num_colors` and `get_color_coverage_mask`. The proof is our
        // own measurement on an M1 (card #3120), with shaders of our own: a
        // 32-bit register gets one byte for each colour of the pixel, the
        // mask of the samples that hold it, and 0 in the other bytes. It is
        // 8 bytes long. Its operands are where `ld_tile` has them. A bit
        // that is not listed here was clear in every word we saw, and is
        // refused by its number. What the translation takes of the listed
        // ones is in `ld_color_masks` of `translate/frag.rs`.
        Spec::new(Op::LdColorMasks, "ld_color_masks", (8, 8))
            .exact("0:7", "01011001")
            .dest(Memory, "9:14 60:61 8 36:39")
            .src(Tilecoord, "16:21 58:59 55")
            .imm("samples", "42:47")
            .flag("place", "34")
            .done(),
        Spec::new(Op::SampleMask, "sample_mask", (4, 4))
            .exact("0:7", "11000001")
            .zero("15")
            .src(Discard, "9:14 24:25 8")
            .src(Discard, "16:21 26:27 23")
            .done(),
        Spec::new(Op::ZsEmit, "zs_emit", (4, 4))
            .exact("0:7", "01000001")
            .zero("15 22:23")
            .src(Discard, "9:14 24:25 8")
            .src(Zs, "16:21 26:27 29 30")
            .done(),
        Spec::new(Op::Iter, "iter", (4, 8))
            .exact("0:7", "00100001")
            .dest(Diter, "8:14 56:57 30:31")
            .src(Cf, "16:21 58:59 23")
            .src(Itersample, "32:39 48:49")
            .flag("fwd", "22")
            .flag("elide", "46")
            .enumerated("interpolation", INTERPOLATION, "48:49")
            // G2758 (card #3656): the values are clamped to 0 to 1. Of two
            // fragment functions of our own, one with `saturate` of the
            // varying and one without, compiled and drawn on a real M1, the
            // iterators differ in this bit alone, and only the one that has
            // it gives clamped pixels. `iterproj` below has it too. Mesa's
            // table has no name for it, and the applegpu documentation lists
            // it in a field `unk3` of value 0 (G362, G2397).
            .flag("sat", "50")
            .flag("kill", "52")
            .done(),
        Spec::new(Op::Iterproj, "iter", (4, 8))
            .exact("0:7", "01100001")
            .dest(Diter, "8:14 56:57 30:31")
            .src(Cf, "16:21 58:59 23")
            .src(Cfperspective, "24:29 60:61")
            .src(Itersample, "32:39 48:49")
            .flag("fwd", "22")
            .flag("elide", "46")
            .enumerated("interpolation", INTERPOLATION, "48:49")
            .flag("sat", "50")
            .flag("kill", "52")
            .done(),
        Spec::new(Op::Ldcf, "ldcf", (4, 8))
            .exact("0:7", "10100001")
            // G361 (card #3002, TR, Q9 = O1): bit 46 of the 8-byte form,
            // in the fragment shaders of the first window. Mesa's table
            // and the applegpu documentation name it for `iter`
            // (`elide`, no change of the result) and not for `ldcf`.
            // G365 (card #3002, TR, Q9 = O1): bit 52, in those of the
            // setup. The tables name it for `iter` too (`kill`, of the
            // helper invocations alone), and not for `ldcf`. They are the same
            // two bits: `elide_flat` and `elide_product`, and `help_*`.
            .unread("46")
            .helpers_end("52")
            .dest(Dldcf, "8:14 56:57 30:31")
            .src(Cf, "16:21 58:59 23")
            .src(Itersample, "32:39 48:49")
            .done(),
        // GZ7b, slice 5: a load from a 64-bit address, as the VS prolog of
        // Mesa's GL driver fetches a vertex attribute (GF13, GF14).
        Spec::new(Op::Load, "load", (6, 8))
            .exact("0:6", "0000101")
            // G368 (card #3002, TR, Q9 = O1): bit 26, which Mesa's table
            // holds at 1 with no name and the applegpu documentation lists
            // as `u1`, is clear in fragment shaders of the setup.
            // G2559 (card #3640), TR: bit 46, which Mesa's table holds at 1
            // with no name, is clear in the loader of a word list of 13.5
            // (`usc_list` of the device). The handles it loads are those of the
            // argument buffer, so the bit changes nothing that shows.
            // `load_*` (card #3680): a load gives the same with each of the two
            // set and clear. The compiler clears bit 26 where the index comes
            // straight from an `ldcf` or an `ld_tile`.
            .unread("26 46")
            .dest(Memory, "10:15 40:41 49 52:55")
            .src(Membase, "16:19 36:39 27")
            .src(Memindex, "20:23 32:35 56:63 24 25")
            .length(47)
            .enumerated("shift", SHIFT, "42:43")
            .enumerated("format", FORMAT, "7:9 48")
            .enumerated("mask", MASK, "52:55")
            .enumerated("coherency", COHERENCY, "44:45")
            .enumerated("group", GROUP, "30")
            .done(),
        // GZ14b, slice 5: a store to a 64-bit address, as Mesa's compiler
        // writes a kernel's store to a buffer (GF14). The layout of `load`,
        // with the registers a source.
        Spec::new(Op::Store, "store", (6, 8))
            .exact("0:6", "1000101")
            .exact("26 46", "11")
            .src(Memory, "10:15 40:41 49 52:55")
            .src(Membase, "16:19 36:39 27")
            .src(Memindex, "20:23 32:35 56:63 24 25")
            .length(47)
            .enumerated("shift", SHIFT, "42:43")
            .enumerated("format", FORMAT, "7:9 48")
            .enumerated("mask", MASK, "52:55")
            .enumerated("coherency", COHERENCY, "44:45")
            .enumerated("group", GROUP, "30")
            .done(),
        // GZ23: the state stores of a preamble (GF35, F1 of GZ21): a copy of
        // a texture or sampler descriptor from memory, at a 64-bit uniform
        // base plus an offset, into a state slot, which Mesa's compiler
        // writes for a handle of the Vulkan driver whose offset is the same
        // for every thread (`agx_emit_store_preamble`). Mesa prints both
        // as `load`.
        Spec::new(Op::TexStateStore, "load", (8, 8))
            .exact("0:7 20", "111101101")
            .dest(StateTs, "8:14")
            .src(Ureg64Shift2, "59:63")
            .src(HeapOffs, "26:56 58")
            .enumerated("group", GROUP, "16")
            .done(),
        Spec::new(Op::SamplerStateStore, "load", (8, 8))
            .exact("0:7 20", "110101101")
            .dest(StateSs, "8:14")
            .src(Ureg64Shift2, "59:63")
            .src(HeapOffs, "26:56 58")
            .enumerated("group", GROUP, "16")
            .done(),
        // GZ15 (GP-f step 2): an atomic on a 64-bit address, the index in
        // 32-bit elements; the operation's bits are also the top of its
        // source field.
        Spec::new(Op::Atomic, "atomic", (8, 8))
            .exact("0:5", "010101")
            .exact("26 31 46", "111")
            .dest(AtomicDest, "10:15 40:41 47")
            .src(AtomicSource, "48:55 6:9")
            .src(Membase, "16:19 36:39 27")
            .src(Memindex, "20:23 32:35 56:63 24 25")
            .enumerated("op", ATOMIC, "6:9")
            .enumerated("coherency", COHERENCY, "44:45")
            .enumerated("group", GROUP, "30")
            .done(),
        // An atomic on local memory: the base a byte address.
        Spec::new(Op::Latomic, "latomic", (6, 10))
            .exact("0:5", "011001")
            .exact("36 47", "11")
            .dest(LocalAtomicDest, "9:14 60:61 38 8")
            .src(AtomicSource, "64:71 24:27")
            .src(LocalMembase, "16:21 58:59 22:23")
            .src(LocalMemindex, "28:33 48:57 34")
            // As in `lstore` below: G1002 and G1120.
            .flag("index_zx", "35")
            .enumerated("stride", STRIDE, "40:42")
            .enumerated("op", ATOMIC, "24:27")
            .done(),
        Spec::new(Op::Lload, "lload", (6, 8))
            .exact("0:6", "1101001")
            // As in `lstore` below: G467, G1002 and G1120.
            .unread("47")
            .flag("index_zx", "35")
            .enumerated("stride", STRIDE, "40:42")
            .dest(Memory, "9:14 60:61 8 36:39")
            .src(LocalMembase, "16:21 58:59 22:23")
            .src(LocalMemindex, "28:33 48:57 34")
            .enumerated("format", FORMAT, "24:27")
            .enumerated("mask", MASK, "36:39")
            .done(),
        Spec::new(Op::Lstore, "lstore", (6, 8))
            .exact("0:6", "0101001")
            // G467 (card #3027, TR, Q9 = O1): bit 47, after the mask and
            // before the index, in a kernel of our own with threadgroup
            // memory. `group_*` (card #3680): the same words with the bit clear.
            .unread("47")
            // G1002 (card #3180): bit 35 is set where the index is a
            // register, and the index is zero-extended. G1120: bits 40 to 42
            // are its stride, 1, 2 or 4 elements. No public source names
            // them. Measured on a real M1 with kernels of our own.
            .flag("index_zx", "35")
            .enumerated("stride", STRIDE, "40:42")
            .src(Memory, "9:14 60:61 8 36:39")
            .src(LocalMembase, "16:21 58:59 22:23")
            .src(LocalMemindex, "28:33 48:57 34")
            .enumerated("format", FORMAT, "24:27")
            .enumerated("mask", MASK, "36:39")
            .done(),
        // GZ28f: the thread's stack, where Mesa's compiler spills
        // registers (`agx_lower_spill`) and keeps a function's temporaries
        // that it indexes (`load_scratch`, `store_scratch`). The index is a
        // byte offset into the stack. `stack_adjust` takes its size in
        // 32-bit words (`agx_compile.c`), an immediate of the index field.
        Spec::new(Op::StackLoad, "stack_load", (6, 8))
            .exact("0:7", "00110101")
            .exact("26", "1")
            .zero("36:38")
            .exact("44:46", "100")
            .dest(Memory, "10:15 40:41 49 52:55")
            .src(Memindex, "20:23 32:35 56:63 24 25")
            .length(47)
            .enumerated("shift", SHIFT, "42:43")
            .enumerated("format", FORMAT, "8:9 50:51")
            .enumerated("mask", MASK, "52:55")
            .enumerated("group", GROUP, "30")
            .done(),
        Spec::new(Op::StackAdjust, "stack_adjust", (6, 8))
            .exact("0:7", "10110101")
            .exact("16 26", "11")
            .exact("36:38", "010")
            .zero("44:46")
            .src(Memindex, "20:23 32:35 56:63 24 25")
            .length(47)
            .done(),
        Spec::new(Op::StackStore, "stack_store", (6, 8))
            .exact("0:7", "10110101")
            .exact("26", "1")
            .zero("36:38")
            .exact("44:46", "100")
            .src(Memory, "10:15 40:41 49 52:55")
            .src(Memindex, "20:23 32:35 56:63 24 25")
            .length(47)
            .enumerated("shift", SHIFT, "42:43")
            .enumerated("format", FORMAT, "8:9 50:51")
            .enumerated("mask", MASK, "52:55")
            .enumerated("group", GROUP, "30")
            .done(),
        // The thread group barrier.
        Spec::new(Op::Barrier, "barrier", (2, 2))
            .exact("0:7", "01101000")
            .done(),
        // GZ17 (GP-f step 3): the subgroup instructions. `ballot` of the
        // constant true, the alias of `icmp_ballot` comparing 1 with 0
        // under `ine`, is the mask of the active threads; it comes first so
        // that it is printed as Mesa prints it.
        Spec::new(Op::Ballot, "ballot", (8, 8))
            .exact("0:6", "0110010")
            .exact("16 47 48", "111")
            .zero("17:25 28:37 49:63")
            .dest(Dalu, "7:14 44:45")
            .done(),
        Spec::new(Op::IcmpBallot, "ballot", (8, 8))
            .exact("0:6", "0110010")
            .zero("49:60")
            .dest(Dalu, "7:14 44:45")
            .src(Alu, "16:25 42:43")
            .src(Alu, "28:37 40:41")
            .enumerated("quad", QUAD, "48")
            .enumerated("condition", ICOND, "61:63 47")
            .done(),
        // The float sources of `fcmp_ballot` are ten bits and two, which
        // AGX2 reads as the float encoding: the two are its `abs` and
        // `neg`. Its condition is an integer condition in AGX2.
        Spec::new(Op::FcmpBallot, "ballot", (8, 8))
            .exact("0:6", "0100010")
            .zero("49:60")
            .dest(Dalu, "7:14 44:45")
            .src(Float, "16:25 42:43")
            .src(Float, "28:37 40:41")
            .enumerated("quad", QUAD, "48")
            .enumerated("condition", ICOND, "61:63 47")
            .done(),
        Spec::new(Op::Shuffle, "shuffle", (6, 6))
            .exact("0:6", "1101111")
            .zero("15 27")
            // G466 (card #3027, TR, Q9 = O1): bit 46, the one after the
            // destination, in a fragment program of our own that swaps in
            // the quad. `help_shuf`.
            .helpers_end("46")
            .dest(Dalu, DEST1)
            .src(Alu, SRC1)
            .src(Alu, SRC2)
            .enumerated("quad", QUAD, "26")
            .flag("rotate", "47")
            .enumerated("op", SHUFFLE_OP, "38:39")
            .done(),
    ]);
    for (op, name, simd) in [(Op::Quad, "quad", "0"), (Op::Simd, "simd", "1")] {
        t.push(
            Spec::new(op, name, (6, 6))
                .exact("0:6", "1101111")
                .exact("15", "1")
                .zero("26:27 31:37 41")
                .exact("29", simd)
                .dest(Dalu, DEST1)
                .src(Alu, SRC1)
                .flag("prefix", "30")
                .enumerated("op", SUBOP, "28 38:40 47")
                .done(),
        );
    }
    for (op, name, a, b, c) in MEMORY_BARRIERS {
        t.push(
            Spec::new(op, name, (2, 2))
                .exact("0:7", "11110101")
                .exact("8:9", b)
                .exact("10:11", a)
                .exact("12:15", c)
                .done(),
        );
    }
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

    /// Whether this is an `ldimm32` with its `kill` flag, which only a draw
    /// takes off (G2397). The first instruction of a program is taken without
    /// it in every program (G20, Q1 of GPU YC5 = O1 of the operator).
    pub fn is_ldimm32_with_kill(&self) -> bool {
        self.op == Op::Ldimm32 && self.offset != 0 && self.modifier("kill") == Some(1)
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
        let signed = spec.parts.iter().filter_map(|p| match p {
            Part::Imm(_, _, signed) => Some(*signed),
            _ => None,
        });
        for ((_, v), signed) in self.imms.iter().zip(signed) {
            introduce(&mut out, &mut any);
            if signed {
                let _ = write!(out, "{}", *v as u32 as i32);
            } else {
                let _ = write!(out, "{}", *v as u32);
            }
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

/// The bits of `ins` that are set and that no part of the table reads: those
/// it takes unread. For the example `bits`.
pub fn unread_bits(ins: &Instr) -> Vec<u32> {
    let mut raw = [0u8; 16];
    raw[..ins.bytes.len()].copy_from_slice(&ins.bytes);
    let left = u128::from_le_bytes(raw) & !spec(ins.op).known();
    (0..128).filter(|b| left >> b & 1 == 1).collect()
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
        let (flag, bits) = s.unread_without;
        let without = if masked & flag == 0 { bits } else { 0 };
        let unknown = masked & !s.known() & !s.unread & !without;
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
                Part::Imm(name, f, _) => ins.imms.push((name, f.extract(masked))),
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
        assert_eq!(line("ed0010c00000000c"), " load     ts0, du2, 48, a");
        assert_eq!(line("ad03112000000010"), " load     ss3, du4, r4, b");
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
        // GZ17: the subgroup instructions, as Mesa printed them for the
        // dEQP compute corpus.
        assert_eq!(line("320d460000000100"), " ballot   r3, r3l, 0, ieq");
        assert_eq!(line("3219010000800100"), " ballot   r6");
        assert_eq!(line("ef0944160400"), " shuffle  $r2, r2, r0h");
        assert_eq!(line("ef9588628081"), " simd     $r5, $r4, prefix, umin");
        assert_eq!(line("6f8944220080"), " simd     r2, r2, iadd");
    }

    #[test]
    fn the_stack_instructions_print_as_mesa_prints_them() {
        // GZ28f: lines of the GLES2 corpus and of GZ21's Vulkan corpus.
        assert_eq!(line("b500c1052a800000"), " stack_adjust 172");
        assert_eq!(line("b500410522800000"), " stack_adjust 36");
        assert_eq!(
            line("b501004501c0f000"),
            " stack_store r0l_r0h_r1l_r1h, 16, i16, xyzw, b"
        );
        assert_eq!(line("b5c2000500c31200"), " stack_store r120, 0, i32, x, a");
        assert_eq!(
            line("3511400400c0f000"),
            " stack_load r2l_r2h_r3l_r3h, r2.sx, i16, xyzw, a"
        );
        assert_eq!(line("3522004500c01200"), " stack_load r4, 0, i32, x, b");
        // A negative adjustment, which gives the stack back.
        assert_eq!(line("b5004105258000ff"), " stack_adjust -172");
    }

    #[test]
    fn an_instruction_outside_the_table_is_an_error() {
        // stack_unmap, an instruction of AGX2 that no corpus reaches.
        let e = decode_one(&hex("7500000000000000"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::Unknown { .. }), "{e}");
    }

    #[test]
    fn a_bit_the_table_does_not_know_is_an_error() {
        // wait knows bits 0 to 8; bit 9 is set.
        let e = decode_one(&hex("3802"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 9, .. }), "{e}");
    }

    #[test]
    fn bit_62_of_ldimm32_is_its_kill_flag() {
        // G20 (GPU YC5) and G2397 (card #3580): the applegpu documentation
        // names the bit. The word is our own: the table's `ldimm $r0, 65535`
        // with it. Bit 63 stays refused.
        for (word, kill) in [("e281ffff00000000", 0), ("e281ffff00000040", 1)] {
            let text = [" ldimm    $r0, 65535", " ldimm    $r0, 65535, kill"][kill as usize];
            assert_eq!(line(word), text);
            let ins = decode_one(&hex(&format!("3800{word}")), 2).unwrap();
            assert_eq!(ins.modifier("kill"), Some(kill), "{word}");
        }
        let e = decode_one(&hex("e281ffff00000080"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 63, .. }), "{e}");
    }

    #[test]
    fn bit_46_of_ldimm16_is_taken_unread_at_any_offset() {
        // G518 (card #3046, Q9 = O1), mark TR: seen on the first instruction
        // of our own fragment shaders `varying_*` and after it in
        // `keep_one_*` (`hv/scripts/macos-m1-pictures`), as Apple's compiler
        // makes them. No public source names it. The word is our own: the
        // 6-byte form of `ldimm r0l, 0` with that bit set. Bit 47 stays
        // refused.
        taken_unread("628000000000", "628000000040", "628000000080", 47);
    }

    #[test]
    fn bit_46_of_and_is_taken_unread_at_any_offset() {
        // G2063 (card #3484, Q9 = O1), mark TR. The word is our own: the
        // table's `mov r0, u2` with the truth table of `and`. Bit 47 stays
        // refused, and so does bit 46 of `or`, in which no run showed it.
        taken_unread("7e0184018000", "7e0184018040", "7e0184018080", 47);
        let plain = "7e018409c000";
        assert!(line(plain).starts_with(" or "), "{}", line(plain));
        let e = decode_one(&hex("7e018409c040"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 46, .. }), "{e}");
    }

    #[test]
    fn bit_46_of_mov_is_taken_unread_at_any_offset() {
        // G39 (card #2918, GPU YC12, Q9 = O1), mark TR: seen in programs
        // of the window server in the YC10 run s2, past the first
        // instruction; on the first one it was G16 (YC5 Q1). The word is
        // our own: the table's `mov r0, u2` with that bit set. Bit 47
        // stays refused.
        taken_unread("7e0184098000", "7e0184098040", "7e0184098080", 47);
        // `not`, in which no run showed the bit, does not take it.
        let plain = "7e0184054000";
        assert!(line(plain).starts_with(" not "), "{}", line(plain));
        let e = decode_one(&hex("7e0184054040"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 46, .. }), "{e}");
    }

    #[test]
    fn bit_76_of_st_tile_adds_16_to_its_row() {
        // G2473 (card #3597), mark TR: seen in a kernel of the setup window
        // of 27.3.1, in the 10-byte form (G2056). No public source names it.
        // The word is our own: the `st_tile` of the test of bit 23, 10 bytes
        // long. Bit 77 stays refused.
        for (word, set) in [("0981000210fc00030000", 0), ("0981000210fc00030010", 1)] {
            let ins = decode_one(&hex(word), 0).unwrap();
            assert_eq!((ins.op, ins.modifier("y16")), (Op::StTile, Some(set)));
        }
        let e = decode_one(&hex("0981000210fc00030020"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 77, .. }), "{e}");
    }

    #[test]
    fn bit_23_of_st_tile_is_taken_unread_at_any_offset() {
        // YC6 Q4 = O1 (operator), mark TR: bit 23 of `st_tile` (G23, seen
        // in the background programs of the window server's passes in the
        // YC6 run a2, and of our own first passes in the YC7 run m5).
        // Neither Mesa's AGX2.xml nor the applegpu documentation names it.
        // The word is our own: the table's `st_tile r0, 0, 255, 0, i32, x`
        // with that one bit set.
        let plain = "0901000210fc0003";
        let set = "0901800210fc0003";
        assert_eq!(line(set), line(plain));
        let code = hex(&format!("3800{set}"));
        let ins = decode_one(&code, 2).unwrap();
        assert_eq!(ins.op, Op::StTile);
        let plain_ins = decode_one(&hex(plain), 0).unwrap();
        assert_eq!(ins.srcs, plain_ins.srcs);
        assert_eq!(ins.imms, plain_ins.imms);
        assert_eq!(ins.mods, plain_ins.mods);
        // Only that bit: another unnamed bit of `st_tile` stays refused,
        // bit 62 of the 8-byte form.
        let e = decode_one(&hex("0901800210fc0043"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 62, .. }), "{e}");
    }

    /// A bit the table takes unread: `set` is `plain` with it, reads as
    /// `plain` does at an offset other than 0, and `other`, `plain` with a
    /// neighbour of it that no source names, stays refused at that bit.
    fn taken_unread(plain: &str, set: &str, other: &str, refused: u32) {
        assert_eq!(line(set), line(plain));
        let a = decode_one(&hex(&format!("3800{set}")), 2).unwrap();
        let b = decode_one(&hex(&format!("3800{plain}")), 2).unwrap();
        assert_eq!(
            (a.op, &a.dests, &a.srcs, &a.imms, &a.mods),
            (b.op, &b.dests, &b.srcs, &b.imms, &b.mods)
        );
        let e = decode_one(&hex(other), 0).unwrap_err();
        assert!(
            matches!(e, DecodeError::UnknownBit { bit, .. } if bit == refused),
            "{e}"
        );
    }

    #[test]
    fn bit_30_of_smpf_is_taken_unread() {
        // G29 (card #2918, GPU YC12, Q9 = O1), mark TR: seen in the
        // fragment shaders of the window server's draws in the YC10 run
        // r3. The word is Mesa's, of the corpus: `smpf r4_r5_r6_r7, ts0,
        // ss1, r2, u10l, 2d, xyzw, auto_lod_bias, a`, with that bit set.
        // Bit 86 of the 12-byte form stays refused in a sample with a
        // reference (G36, below).
        taken_unread(
            "3111041400621f01",
            "3111045400621f01",
            "3181c0000062010000004000",
            86,
        );
        // `smpi`, in which no run showed the bit, does not take it.
        let e = decode_one(&hex("7101404000e20100"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 30, .. }), "{e}");
    }

    #[test]
    fn bit_86_of_smpf_is_taken_unread_without_a_reference() {
        // G36 (card #2928, GPU YC14; question 15, 2026-12-22), mark TR,
        // unproven: seen in the fragment shaders of the window server's
        // draws in the YC12 run kyw1. The words are our own, in the
        // 12-byte form. With a reference the bit stays refused.
        taken_unread(
            "318140000062010000000000",
            "318140000062010000004000",
            "3181c0000062010000004000",
            86,
        );
        // The other bits of applegpu's field are Mesa's `gather`, read as
        // before.
        let gather = |code: &str| decode_one(&hex(code), 0).unwrap().modifier("gather");
        assert_eq!(gather("318140000062010000004000"), Some(0));
        assert_eq!(gather("31814000006201000000c000"), Some(1), "gather_r");
        // `smpi`, in which no run showed the bit, does not take it.
        let e = decode_one(&hex("718140000062010000004000"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 86, .. }), "{e}");
    }

    #[test]
    fn bit_46_of_fmul_is_taken_unread_and_bit_47_is_its_quotient_flag() {
        // The word is Mesa's, of the corpus: `fmul r6, ^r3, 0.25`, with that
        // bit set. G1979 (card #3444, the rule of Q9 = O1), mark TR: bit 46,
        // seen in a fragment shader of the setup in the run c3444j1.
        assert_eq!(line("1a99c6020140"), line("1a99c6020100"));
        // G2832 (card #3680).
        let flag = |word| decode_one(&hex(word), 0).unwrap().modifier("quotient");
        assert_eq!(flag("1a99c6020100"), Some(0));
        assert_eq!(flag("1a99c6020180"), Some(1));
        // `fadd`, in which no run showed the bit, does not take it.
        let e = decode_one(&hex("aa854802a980"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 47, .. }), "{e}");
    }

    #[test]
    fn bit_52_of_ffma_is_its_pow_flag() {
        // G2830 (card #3680). The word is Mesa's, of the corpus: `ffma r4,
        // u11, r1, r8`, with that bit set. Bit 53 stays refused.
        let plain = decode_one(&hex("3a91962124500200"), 0).unwrap();
        let power = decode_one(&hex("3a91962124501200"), 0).unwrap();
        assert_eq!((&plain.dests, &plain.srcs), (&power.dests, &power.srcs));
        assert_eq!(plain.modifier("pow"), Some(0));
        assert_eq!(power.modifier("pow"), Some(1));
        let e = decode_one(&hex("3a91962124502200"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 53, .. }), "{e}");
    }

    /// Mesa's `imgwblk r0l, ts0, r0, 0, 2d, u8norm` of the corpus with
    /// byte 8 (bits 64 to 71) made `byte`: Mesa writes 0x0a, the high bits
    /// of the format and bit 67.
    fn imgwblk(byte: u8) -> Vec<u8> {
        let mut code = hex("b1800080004a00000a00");
        code[8] = byte;
        code
    }

    #[test]
    fn bits_67_and_68_of_imgwblk_say_what_its_tile_offset_is() {
        // G2833 (card #3680). The word is Mesa's, which writes bit 67.
        let offset = |byte| {
            let i = decode_one(&imgwblk(byte), 0).unwrap();
            let rest = decode_one(&imgwblk(0x0a), 0).unwrap();
            assert_eq!((&i.dests, &i.srcs[1..]), (&rest.dests, &rest.srcs[1..]));
            assert_eq!((&i.imms, &i.mods), (&rest.imms, &rest.mods));
            (i.srcs[0].kind, i.srcs[0].value)
        };
        assert_eq!(offset(0x0a), (Kind::Reg, 0));
        assert_eq!(offset(0x12), (Kind::Reg, 0));
        assert_eq!(offset(0x02), (Kind::Imm, 0));
        assert_eq!(offset(0x1a), (Kind::Imm, 0));
        // The offset 8 is the field of the register `r4l`.
        let mut eight = imgwblk(0x02);
        eight[1] |= 8 << 1;
        let i = decode_one(&eight, 0).unwrap();
        assert_eq!((i.srcs[0].kind, i.srcs[0].value), (Kind::Imm, 8));
        // Bit 69 and the 6-byte form stay out of the table.
        let mut short = imgwblk(0x0a);
        short[1] &= 0x7f;
        for code in [imgwblk(0x2a), short] {
            let e = decode_one(&code, 0).unwrap_err();
            assert!(matches!(e, DecodeError::Unknown { .. }), "{e}");
        }
    }

    #[test]
    fn bit_62_of_hfma_is_taken_unread() {
        // G2613 (card #3638, the rule of Q9 = O1), mark TR: seen in a
        // fragment shader of the desktop of 27.3.1. The word is Mesa's, the
        // one above, with that bit set. Bit 52 stays refused.
        taken_unread(
            "3680c0000108c000",
            "3680c0000108c040",
            "3680c0000108d000",
            52,
        );
    }

    #[test]
    fn bit_23_of_hfma_reads_a_uniform_of_32_bits() {
        // G2050 (card #3484), mark TR. The word is Mesa's of the corpus,
        // `hfma r0l, ^r0l, 0.25, -3.0`, with a uniform of our own as its
        // first source.
        let word = |source: u64| {
            let w = u64::from_le_bytes(hex("3680c0000108c000").try_into().unwrap());
            let w = w & !(0x7ff << 16) & !(3 << 58) | (source & 0x7ff) << 16 | (source >> 11) << 58;
            decode_one(&w.to_le_bytes(), 0)
        };
        // Half 6 as 16 bits and as 32, then negated.
        for (source, size, neg) in [(0x106, 16, false), (0x186, 32, false), (0x586, 32, true)] {
            let i = word(source).unwrap();
            let s = &i.srcs[0];
            assert_eq!(
                (i.op, s.kind, s.value, s.size, s.neg),
                (Op::Hfma, Kind::Uniform, 6, size, neg)
            );
        }
        // An odd half has no 32-bit uniform.
        assert!(word(0x187).is_err());
        // The third source keeps the public form.
        let w = u64::from_le_bytes(hex("3680c0000108c000").try_into().unwrap());
        let w = w & !(0x7ff << 40) & !(3 << 54) | 0x186 << 40;
        assert!(decode_one(&w.to_le_bytes(), 0).is_err());
    }

    #[test]
    fn bit_35_of_hfma_reads_a_uniform_of_32_bits() {
        // G2396 (card #3580), mark TR: the size bit of the second source,
        // with the word of the test above. The operand of the refused
        // program is 0x11ae: a uniform, 32 bits, the half 174.
        let word = |source: u64| {
            let w = u64::from_le_bytes(hex("3680c0000108c000").try_into().unwrap());
            let w = w & !(0x7ff << 28) & !(3 << 56) | (source & 0x7ff) << 28 | (source >> 11) << 56;
            decode_one(&w.to_le_bytes(), 0)
        };
        for (source, half, size, neg) in [
            (0x106, 6, 16, false),
            (0x186, 6, 32, false),
            (0x586, 6, 32, true),
            (0x11ae, 174, 32, false),
        ] {
            let i = word(source).unwrap();
            let s = &i.srcs[1];
            assert_eq!(
                (i.op, s.kind, s.value, s.size, s.neg),
                (Op::Hfma, Kind::Uniform, half, size, neg)
            );
        }
        // An odd half has no 32-bit uniform.
        assert!(word(0x187).is_err());
    }

    #[test]
    fn bits_64_and_72_of_ld_tile_are_read() {
        // G86 (card #2957), mark TR. The word is our own: Mesa's
        // `ld_tile r4l_r4h, 0, 255, 0, u8norm, yz` in the 10-byte form,
        // with each of the bits set. Bits 65 and 73 stay refused.
        for (word, x1, y1) in [
            ("4990000468fc00030000", 0, 0),
            ("4990000468fc00030100", 1, 0),
            ("4990000468fc00030001", 0, 1),
            ("4990000468fc00030101", 1, 1),
        ] {
            let i = decode_one(&hex(word), 0).unwrap();
            assert_eq!(i.modifier("x1").unwrap_or(0), x1, "{word}");
            assert_eq!(i.modifier("y1").unwrap_or(0), y1, "{word}");
        }
        for (word, bit) in [("4990000468fc00030200", 65), ("4990000468fc00030002", 73)] {
            let e = decode_one(&hex(word), 0).unwrap_err();
            assert!(
                matches!(e, DecodeError::UnknownBit { bit: b, .. } if b == bit),
                "{e}"
            );
        }
        // `st_tile`, in which no run showed the bit, does not take it.
        let e = decode_one(&hex("0990000460fc00030100"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 64, .. }), "{e}");
    }

    #[test]
    fn bit_62_of_shr_is_taken_unread() {
        // G980 (card #3153, the rule of Q9 = O1), mark TR: seen in fragment
        // shaders of our own with four samples that load their pixel. The
        // word is theirs, `shr r7l, ^r3, 8`, without that bit and with it.
        // `shl`, in which no run showed the bit, does not take it.
        taken_unread(
            "ae9c006008080000",
            "ae9c006008080040",
            "ae1c006008080040",
            62,
        );
    }

    #[test]
    fn ld_color_masks_is_decoded_by_our_own_measurement() {
        // G621 (cards #3120 and #3153). The words are of shaders of our
        // own, compiled by Metal: a fragment function of four samples that
        // loads its pixel, and a tile function (bit 34).
        for (word, half, place) in [
            ("590d0000103c8000", 6, 0),
            ("59050000103c8000", 2, 0),
            ("59010000143c8000", 0, 1),
        ] {
            // The next instruction is `stop`, so the length counts.
            let code = hex(&format!("{word}8800"));
            let i = decode_one(&code, 0).unwrap();
            assert_eq!((i.op, i.len()), (Op::LdColorMasks, 8), "{word}");
            assert_eq!(decode_one(&code, 8).unwrap().op, Op::Stop, "{word}");
            let d = i.dests[0];
            assert_eq!(
                (d.kind, d.value, d.size, d.count),
                (Kind::Reg, half, 32, 1),
                "{word}"
            );
            assert_eq!((i.srcs[0].kind, i.srcs[0].value), (Kind::Reg, 0));
            assert_eq!(i.immediate("samples"), Some(15), "{word}");
            assert_eq!(i.modifier("place"), Some(place), "{word}");
        }
        // Every bit that no word of ours had set is refused by its number.
        let word = u64::from_le_bytes(hex("590d0000103c8000").try_into().unwrap());
        for bit in [15, 22, 23]
            .into_iter()
            .chain(24..34)
            .chain([35, 40, 41])
            .chain(48..55)
            .chain([56, 57, 62, 63])
        {
            let e = decode_one(&(word | 1 << bit).to_le_bytes(), 0).unwrap_err();
            assert!(
                matches!(e, DecodeError::UnknownBit { name: "ld_color_masks", bit: b, .. } if b == bit),
                "{bit}: {e}"
            );
        }
    }

    #[test]
    fn the_last_bit_of_a_half_source_is_its_clamp() {
        // G2831 (card #3680). The words are Mesa's, of the corpus. A real
        // M1 clamps the source whose bit is set.
        for (plain, bits) in [
            ("3680c0000108c000", &[27, 39, 51][..]),
            ("9680c2400c00", &[27, 39]),
            ("2690c4000c00", &[27, 39]),
        ] {
            let sat = |code: &[u8]| -> Vec<bool> {
                let i = decode_one(code, 0).unwrap();
                i.srcs.iter().map(|s| s.sat).collect()
            };
            assert!(sat(&hex(plain)).iter().all(|s| !s), "{plain}");
            for (source, bit) in bits.iter().enumerate() {
                let mut code = hex(plain);
                code[bit / 8] |= 1 << (bit % 8);
                let want: Vec<bool> = (0..bits.len()).map(|n| n == source).collect();
                assert_eq!(sat(&code), want, "{plain} with bit {bit}");
                let i = decode_one(&code, 0).unwrap();
                assert!(i.disasm(0).contains(".sat"), "{}", i.disasm(0));
            }
        }
    }

    #[test]
    fn bit_78_of_icsel_is_taken_unread() {
        // G50 (card #2928, GPU YC14, the rule of Q9 = O1), mark TR: seen in
        // the same shader as G47, in the YC14 run c2928p6. The word is
        // Mesa's, of the corpus: `csel r0, u2, 255, u2, 255, ult`, with
        // that bit set. Bit 79 stays refused.
        taken_unread(
            "128184f10384f1333003",
            "128184f10384f1333043",
            "128184f10384f1333083",
            79,
        );
    }

    #[test]
    fn bit_78_of_fcsel_is_taken_unread() {
        // G360 (card #3002, GPU YC26, the rule of Q9 = O1), mark TR: seen
        // in the fragment shaders of the first window in the run c3002a1.
        // The word is that of G50 with the opcode of `fcsel`, with that
        // bit set. Bit 79 stays refused.
        taken_unread(
            "028184f10384f1333003",
            "028184f10384f1333043",
            "028184f10384f1333083",
            79,
        );
    }

    // G463 and G465 to G467 (card #3027, the rule of Q9 = O1), mark TR: seen in
    // the programs of `hv/scripts/macos-m1-pictures`, which are our own and
    // whose pictures a real M1 gives as the reference. The words are Mesa's, of
    // the corpus, or made from the public tables, with that bit set.

    #[test]
    fn bit_46_of_hadd_and_hmul_is_taken_unread() {
        taken_unread("2690c4000c00", "2690c4000c40", "2690c4000c80", 47);
        taken_unread("9680c2400c00", "9680c2400c40", "9680c2400c80", 47);
    }

    #[test]
    fn bit_30_of_mfsr_is_taken_unread() {
        taken_unread("f2050000", "f2050040", "f2050080", 31);
    }

    #[test]
    fn bit_46_of_shuffle_is_taken_unread() {
        assert_eq!(line("ef0944160440"), line("ef0944160400"));
        // Bit 42 is the source's and 47 the flag `rotate`. Bit 27 stays zero.
        assert!(decode_one(&hex("ef09441e0400"), 0).is_err());
    }

    #[test]
    fn bit_47_of_lload_and_lstore_is_taken_unread() {
        taken_unread("690410004000", "690410004080", "690410004040", 46);
        taken_unread("290410004000", "290410004080", "290410004040", 46);
    }

    #[test]
    fn a_local_memory_access_has_an_index_with_a_stride() {
        // G1002 and G1120 (card #3180): the words of kernels of our own, a
        // store, a load and an atomic at a `ushort` index.
        for (word, stride) in [
            ("290d01421881", 1),
            ("290d01421882", 2),
            ("290d01421884", 4),
            ("690501421881", 1),
            ("19810540188100000200", 1),
        ] {
            let ins = decode_one(&hex(word), 0).unwrap();
            let index = ins.srcs.last().unwrap();
            assert_eq!((index.kind, index.size), (Kind::Reg, 16), "{word}");
            assert_eq!(ins.modifier("index_zx"), Some(1), "{word}");
            assert_eq!(ins.modifier("stride"), Some(stride), "{word}");
        }
        // A stride that no kernel showed, and the bit after the field.
        let e = decode_one(&hex("290d01421883"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::InvalidModifier { value: 3, .. }));
        let e = decode_one(&hex("290d01421889"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 43, .. }), "{e}");
    }

    #[test]
    fn bit_46_of_ldcf_is_taken_unread() {
        // G361 (card #3002, GPU YC26, the rule of Q9 = O1), mark TR: seen
        // in the fragment shaders of the first window in the run c3002a1.
        // The word is Mesa's: `ldcf r0_r1_r2, cf0`, with that bit set. Bit
        // 47 stays refused.
        taken_unread(
            "a181004000000000",
            "a181004000400000",
            "a181004000800000",
            47,
        );
    }

    #[test]
    fn bit_50_of_an_iterator_is_a_clamp() {
        // G2758 (card #3656). The words are Mesa's `iter` and `iterproj`,
        // with that bit set. Bit 51 stays refused.
        for plain in ["2181000000000000", "6180800000000000"] {
            let set = format!("{}0400", &plain[..12]);
            assert_eq!(line(&set), format!("{}, sat", line(plain)));
            let sat = |hex: &str| decode_one(&self::hex(hex), 0).unwrap().modifier("sat");
            assert_eq!((sat(plain), sat(&set)), (Some(0), Some(1)));
            let e = decode_one(&hex(&format!("{}0800", &plain[..12])), 0).unwrap_err();
            assert!(matches!(e, DecodeError::UnknownBit { bit: 51, .. }), "{e}");
        }
    }

    #[test]
    fn bit_46_of_rcp_is_taken_unread() {
        // G2397 (card #3580, the rule of Q9 = O1), mark TR: seen in a
        // fragment program of the setup of 27.3.1. No public source names
        // it. The word is our own: the 6-byte `dfdx` of Mesa's corpus with
        // the opcode of `rcp`. Bit 47 stays refused.
        let plain = "0a8000890000";
        assert!(line(plain).starts_with(" rcp "), "{}", line(plain));
        taken_unread(plain, "0a8000890040", "0a8000890080", 47);
        // `rsqrts`, in which no run showed the bit, does not take it.
        let plain = "0a8000190000";
        assert!(line(plain).starts_with(" rsqrts "), "{}", line(plain));
        let e = decode_one(&hex("0a8000190040"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 46, .. }), "{e}");
    }

    #[test]
    fn bit_46_of_floor_is_taken_unread() {
        // G1614 (card #3262, the rule of Q9 = O1), mark TR: seen in a
        // fragment program of the login window of 27.3.1. No public source
        // names it. The word is our own: that of the test of `rcp` with the
        // opcode of `floor`. Bit 47 stays refused.
        let plain = "0a8000090000";
        assert!(line(plain).starts_with(" floor "), "{}", line(plain));
        taken_unread(plain, "0a8000090040", "0a8000090080", 47);
    }

    #[test]
    fn bit_46_of_andn1_is_taken_unread() {
        // G2397 (card #3580, the rule of Q9 = O1), mark TR: seen in a
        // fragment program of the setup of 27.3.1. No public source names
        // it. The word is our own: that of the test of `and` with the truth
        // table of `andn1`. Bit 47 stays refused, and so does bit 46 of
        // `andn2`, in which no run showed it.
        let plain = "7e0184014000";
        assert!(line(plain).starts_with(" andn1 "), "{}", line(plain));
        taken_unread(plain, "7e0184014040", "7e0184014080", 47);
        let plain = "7e0184090000";
        assert!(line(plain).starts_with(" andn2 "), "{}", line(plain));
        let e = decode_one(&hex("7e0184090040"), 0).unwrap_err();
        assert!(matches!(e, DecodeError::UnknownBit { bit: 46, .. }), "{e}");
    }

    #[test]
    fn bit_46_of_fadd_is_taken_unread() {
        // G364 (card #3002, GPU YC26, the rule of Q9 = O1), mark TR: seen
        // in the fragment shaders of the setup in the run c3002d1. The
        // word is Mesa's, of the corpus, with that bit set. Bit 47 stays
        // refused.
        taken_unread("aa854802a900", "aa854802a940", "aa854802a980", 47);
    }

    #[test]
    fn bit_52_of_ldcf_is_taken_unread() {
        // G365 (card #3002, GPU YC26, the rule of Q9 = O1), mark TR: seen
        // in the fragment shaders of the setup in the run c3002d1. The
        // word is that of G361. Bit 53 stays refused.
        taken_unread(
            "a181004000000000",
            "a181004000001000",
            "a181004000002000",
            53,
        );
    }

    #[test]
    fn a_load_with_bit_26_clear_is_that_load() {
        // G368 (card #3002, GPU YC26, the rule of Q9 = O1), mark TR: seen
        // in the fragment shaders of the setup in the runs c3002e1 and
        // c3002f1. The word is Mesa's, of the corpus, with that bit
        // cleared. Bit 28 stays refused.
        taken_unread(
            "0516080480c10000",
            "0516080080c10000",
            "0516081480c10000",
            28,
        );
        // `store`, in which no run showed the bit clear, does not take it.
        assert!(decode_one(&hex("4516080480c10000"), 0).is_ok());
        assert!(decode_one(&hex("4516080080c10000"), 0).is_err());
    }

    #[test]
    fn an_smpf_with_bit_46_clear_is_that_smpf() {
        // G375 (card #3002, GPU YC26, the rule of Q9 = O1), mark TR: seen
        // in the fragment shaders of the setup in the runs c3002e1 and
        // c3002f1. The word is that of G29, with that bit cleared.
        taken_unread(
            "3111041400621f01",
            "3111041400221f01",
            "3181c0000062010000004000",
            86,
        );
        // `smpi`, in which no run showed the bit clear, does not take it.
        assert!(decode_one(&hex("7101400000e20100"), 0).is_ok());
        assert!(decode_one(&hex("7101400000a20100"), 0).is_err());
    }

    #[test]
    fn an_imgw_with_bit_46_clear_is_that_imgw() {
        // G550 (card #3058), mark TR: `imgw r0l_r0h_r1l_r1h, ts0, r2_r3, 0,
        // 2d, rtz` of our own fragment function that writes the colour of
        // its pixel into a texture. The compiler clears the bit there and
        // sets it for a value that the shader computed. Bit 54 stays
        // refused.
        taken_unread(
            "f1808480004a2000",
            "f1808480000a2000",
            "f1808480004a6000",
            54,
        );
        // Bits 23 and 43 did not change in any shader, so they stay needed.
        assert!(decode_one(&hex("f1800480000a2000"), 0).is_err());
        assert!(decode_one(&hex("f180848000022000"), 0).is_err());
        // `imgwblk`, in which no run showed the bit clear, needs it.
        let mut block = imgwblk(0x0a);
        assert!(decode_one(&block, 0).is_ok());
        block[5] &= !0x40;
        assert!(decode_one(&block, 0).is_err());
    }

    #[test]
    fn a_cut_instruction_is_an_error() {
        let e = decode_one(&hex("88"), 0).unwrap_err();
        assert_eq!(e, DecodeError::Truncated { offset: 0 });
    }
}
