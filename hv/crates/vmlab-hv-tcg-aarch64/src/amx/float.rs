//! The floating-point operations of AMX: 10 to 13, 15 and 16 (A1: `fma64`,
//! `fms64`, `fma32`, `fms32`, `fma16` and `fms16`), 19 (`vecfp`) and 21
//! (`matfp`).
//!
//! Every result that is computed rounds to the nearest, ties to even, keeps
//! denormals, and is the default NaN where it is a NaN (A1). FPCR changes
//! none of it (M). A value that only moves keeps its bits.

use super::{File, ROW, Zeroed, bit, bits, get, mask7, mask9, operands, put, window};
use crate::helpers::fp::{self, Binary, DOUBLE, Format, HALF, SINGLE, fpcr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Width {
    F16,
    F32,
    F64,
}

impl Width {
    fn bytes(self) -> usize {
        match self {
            Self::F16 => 2,
            Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    fn format(self) -> Format {
        match self {
            Self::F16 => HALF,
            Self::F32 => SINGLE,
            Self::F64 => DOUBLE,
        }
    }

    fn negate(self, value: u64) -> u64 {
        value ^ self.format().sign_bit()
    }

    /// `x * y + z` with one rounding.
    fn mul_add(self, x: u64, y: u64, z: u64) -> u64 {
        match self {
            Self::F16 => fp::mul_add(HALF, z, x, y, false, false, fpcr::DN).0,
            Self::F32 => {
                let [x, y, z] = [x, y, z].map(|v| f32::from_bits(v as u32));
                single(x.mul_add(y, z))
            }
            Self::F64 => {
                let [x, y, z] = [x, y, z].map(f64::from_bits);
                double(x.mul_add(y, z))
            }
        }
    }

    fn add(self, a: u64, b: u64) -> u64 {
        match self {
            Self::F16 => fp::binary(Binary::Add, HALF, a, b, fpcr::DN).0,
            Self::F32 => single(f32::from_bits(a as u32) + f32::from_bits(b as u32)),
            Self::F64 => double(f64::from_bits(a) + f64::from_bits(b)),
        }
    }

    fn mul(self, a: u64, b: u64) -> u64 {
        match self {
            Self::F16 => fp::binary(Binary::Mul, HALF, a, b, fpcr::DN).0,
            Self::F32 => single(f32::from_bits(a as u32) * f32::from_bits(b as u32)),
            Self::F64 => double(f64::from_bits(a) * f64::from_bits(b)),
        }
    }

    /// Whether `value` is a number that is zero or below.
    fn not_positive(self, value: u64) -> bool {
        let format = self.format();
        !format.is_nan(value) && (value & format.sign_bit() != 0 || value == 0)
    }
}

fn single(value: f32) -> u64 {
    if value.is_nan() {
        SINGLE.default_nan()
    } else {
        value.to_bits().into()
    }
}

fn double(value: f64) -> u64 {
    if value.is_nan() {
        DOUBLE.default_nan()
    } else {
        value.to_bits()
    }
}

/// A half as a single, a NaN as the default one.
fn widen(value: u64) -> u64 {
    fp::convert(HALF, SINGLE, value, fpcr::DN).0
}

/// The operations of 10 to 16: `z + x * y`, or `z - x * y` when `negative`,
/// with the inputs that the bits 27 (Z), 28 (Y) and 29 (X) leave out.
#[derive(Clone, Copy)]
struct Fused {
    width: Width,
    negative: bool,
    skip: u64,
}

impl Fused {
    fn run(self, x: u64, y: u64, z: u64) -> u64 {
        let width = self.width;
        let signed = |value| {
            if self.negative {
                width.negate(value)
            } else {
                value
            }
        };
        match self.skip {
            0 => width.mul_add(signed(x), y, z),
            1 if self.negative => width.mul_add(signed(x), y, width.format().zero(true)),
            1 => width.mul(x, y),
            2 => width.add(z, signed(x)),
            3 => signed(x),
            4 => width.add(z, signed(y)),
            5 => signed(y),
            6 => z,
            _ => signed(0),
        }
    }

    /// A half that the operation takes as a single. A NaN is the default one
    /// in its result, so with `negative` it goes in with its sign set.
    fn widen(self, value: u64) -> u64 {
        let value = widen(value);
        if self.negative && SINGLE.is_nan(value) {
            self.width.negate(value)
        } else {
            value
        }
    }
}

/// The operations 10 to 13, 15 and 16 on lanes of `width`: a row of Z from
/// the lanes in pairs (bit 63), or a grid of Z from every lane of X with
/// every lane of Y.
pub(super) fn multiply(file: &mut File, operand: u64, width: Width, negative: bool) {
    let x = window(&file.x, bits(operand, 10, 9));
    let y = window(&file.y, bits(operand, 0, 9));
    let row = bits(operand, 20, 6) as usize;
    let lane = width.bytes();
    let x_enable = mask7(operand, 41, lane);
    let y_enable = mask7(operand, 32, lane);
    let vector = bit(operand, 63);
    // Lanes of 32 bits of Z from every lane of 16 bits of X and Y.
    let wide = width == Width::F16 && bit(operand, 62) && !vector;
    let fused = Fused {
        width: if wide { Width::F32 } else { width },
        negative,
        skip: bits(operand, 27, 3),
    };
    let take = |from: &[u8; ROW], at: usize, half: bool| {
        if half {
            fused.widen(get(from, at, 2))
        } else {
            get(from, at, lane)
        }
    };
    // Operations 12 and 13 can take the low half of a lane as a half.
    let half = |at| wide || width == Width::F32 && bit(operand, at);
    let (x_half, y_half) = (half(61), half(60));
    for i in (0..ROW).step_by(lane).filter(|i| x_enable >> i & 1 == 1) {
        let x = take(&x, i, x_half);
        if vector {
            let at = row * ROW + i;
            let z = get(&file.z, at, lane);
            let value = fused.run(x, take(&y, i, y_half), z);
            put(&mut file.z, at, lane, value);
            continue;
        }
        for j in (0..ROW).step_by(lane).filter(|j| y_enable >> j & 1 == 1) {
            let y = take(&y, j, y_half);
            let (at, z_lane) = if wide {
                ((j + i / 2 % 2) * ROW + (i & !3), 4)
            } else {
                ((j + row % lane) * ROW + i, lane)
            };
            let value = fused.run(x, y, get(&file.z, at, z_lane));
            put(&mut file.z, at, z_lane, value);
        }
    }
}

/// The operations of `vecfp` and `matfp`, by the number of A1.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Alu {
    /// 0 and 1: `z + x * y` and `z - x * y`.
    Fused {
        negative: bool,
    },
    /// 4: 0 where X is zero or below, else Y.
    Positive,
    /// 5 and 7: the smaller and the larger of X and Z.
    Least,
    Greatest,
}

impl Alu {
    fn run(self, width: Width, x: u64, y: u64, z: u64) -> u64 {
        let of_two = |operation| fp::binary(operation, width.format(), x, z, fpcr::DN).0;
        match self {
            Self::Fused { negative } => {
                width.mul_add(if negative { width.negate(x) } else { x }, y, z)
            }
            Self::Positive if width.not_positive(x) => 0,
            Self::Positive => y,
            Self::Least => of_two(Binary::Min),
            Self::Greatest => of_two(Binary::Max),
        }
    }
}

/// The widths of X and Y, and of Z, by the bits 45 to 42.
fn widths(operand: u64) -> (Width, Width) {
    match bits(operand, 42, 4) {
        3 => (Width::F16, Width::F32),
        4 => (Width::F32, Width::F32),
        7 => (Width::F64, Width::F64),
        _ => (Width::F16, Width::F16),
    }
}

/// X and Y of an operation with lanes of `width`, as Z of `z` takes them.
fn lanes(from: &[u8; ROW], at: usize, width: Width, z: Width) -> u64 {
    let value = get(from, at, width.bytes());
    if width == z { value } else { widen(value) }
}

/// Operation 19: one row of Z, or a pair of rows where Z is wider.
pub(super) fn vector(file: &mut File, operand: u64) {
    if bits(operand, 54, 3) != 0 {
        return;
    }
    let alu = match bits(operand, 47, 6) {
        _ if bit(operand, 53) => Alu::Fused { negative: false },
        0 => Alu::Fused { negative: false },
        1 => Alu::Fused { negative: true },
        4 => Alu::Positive,
        5 => Alu::Least,
        7 => Alu::Greatest,
        _ => return,
    };
    let (width, z_width) = widths(operand);
    let (lane, z_lane) = (width.bytes(), z_width.bytes());
    let (mut x, mut y) = operands(file, operand, lane, lane);
    // Bit 37, the top bit of the value, is ignored.
    let (mask_mode, mask_value) = (bits(operand, 38, 3), bits(operand, 32, 5));
    let broadcast = mask_mode == 1;
    let enable = if broadcast {
        u64::MAX
    } else {
        mask9(mask_mode, mask_value, lane)
    };
    let zeroed = Zeroed::of(mask_mode, mask_value);
    match zeroed {
        Zeroed::X => x = [0; ROW],
        Zeroed::Y => y = [0; ROW],
        _ => {}
    }
    let row = bits(operand, 20, 6) as usize;
    let rows = z_lane / lane;
    for i in (0..ROW).step_by(lane).filter(|i| enable >> i & 1 == 1) {
        let j = if broadcast {
            mask_value as usize * lane % ROW
        } else {
            i
        };
        let at = (row & !(rows - 1) | (i / lane) & (rows - 1)) * ROW + (i & !(z_lane - 1));
        let value = match zeroed {
            Zeroed::Result => 0,
            _ => alu.run(
                z_width,
                lanes(&x, i, width, z_width),
                lanes(&y, j, width, z_width),
                get(&file.z, at, z_lane),
            ),
        };
        put(&mut file.z, at, z_lane, value);
    }
}

/// Operation 21: a grid of Z from every lane of X with every lane of Y,
/// each with a mask of its own.
pub(super) fn matrix(file: &mut File, operand: u64) {
    if bits(operand, 54, 3) != 0 {
        return;
    }
    let alu = match bits(operand, 47, 6) {
        _ if bit(operand, 53) => Alu::Fused { negative: false },
        0 => Alu::Fused { negative: false },
        1 => Alu::Fused { negative: true },
        4 => Alu::Positive,
        _ => return,
    };
    let (width, z_width) = widths(operand);
    let (lane, z_lane) = (width.bytes(), z_width.bytes());
    let (mut x, mut y) = operands(file, operand, lane, lane);
    // Each value has 5 bits: the bits 37 and 63 are ignored.
    let (x_mode, x_value) = (bits(operand, 38, 3), bits(operand, 32, 5));
    let (y_mode, y_value) = (bits(operand, 23, 3), bits(operand, 58, 5));
    let zeroed = [Zeroed::of(x_mode, x_value), Zeroed::of(y_mode, y_value)];
    if matches!(zeroed[0], Zeroed::X | Zeroed::Y) {
        x = [0; ROW];
    }
    if matches!(zeroed[1], Zeroed::X | Zeroed::Y) {
        y = [0; ROW];
    }
    let x_enable = mask9(x_mode, x_value, lane);
    let y_enable = mask9(y_mode, y_value, lane);
    let first = bits(operand, 20, 3) as usize;
    for j in (0..ROW).step_by(lane).filter(|j| y_enable >> j & 1 == 1) {
        let y = lanes(&y, j, width, z_width);
        for i in (0..ROW).step_by(lane).filter(|i| x_enable >> i & 1 == 1) {
            let row = if z_lane == lane {
                j + first % lane
            } else {
                j + i / lane % 2
            };
            let at = row * ROW + (i & !(z_lane - 1));
            let value = if zeroed.contains(&Zeroed::Result) {
                0
            } else {
                let z = get(&file.z, at, z_lane);
                alu.run(z_width, lanes(&x, i, width, z_width), y, z)
            };
            put(&mut file.z, at, z_lane, value);
        }
    }
}
