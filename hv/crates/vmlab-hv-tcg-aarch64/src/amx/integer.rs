//! The integer operations of AMX: 14 (A1: `mac16`), 18 (`vecint`) and 20
//! (`matint`).

use super::extract::fit;
use super::{File, ROW, Zeroed, bit, bits, get, mask7, mask9, number, operands, put, window};

/// Operation 14: `z += x * y >> shift` on lanes of 16 bits, or of 8 in X or
/// Y, one row of Z or every other one, or all rows with lanes of 32 bits.
pub(super) fn multiply(file: &mut File, operand: u64) {
    let x = window(&file.x, bits(operand, 10, 9));
    let y = window(&file.y, bits(operand, 0, 9));
    let row = bits(operand, 20, 6) as usize;
    let x_enable = mask7(operand, 41, 2);
    let y_enable = mask7(operand, 32, 2);
    let shift = bits(operand, 55, 5);
    let (skip_z, skip_y, skip_x) = (bit(operand, 27), bit(operand, 28), bit(operand, 29));
    // An operand of 8 bits is the low byte of its lane.
    let x_width = if bit(operand, 61) { 1 } else { 2 };
    let y_width = if bit(operand, 60) { 1 } else { 2 };
    let term = |i: usize, j: usize| {
        let x = number(get(&x, i, x_width), x_width, true);
        let y = number(get(&y, j, y_width), y_width, true);
        let value = match (skip_x, skip_y) {
            (false, false) => x * y,
            (false, true) => x,
            (true, false) => y,
            (true, true) => 0,
        };
        value >> shift
    };
    let mut add = |at: usize, lane: usize, value: i64| {
        let z = if skip_z { 0 } else { get(&file.z, at, lane) };
        put(&mut file.z, at, lane, z.wrapping_add(value as u64));
    };
    for i in (0..ROW).step_by(2).filter(|i| x_enable >> i & 1 == 1) {
        if bit(operand, 63) {
            add(row * ROW + i, 2, term(i, i));
            continue;
        }
        for j in (0..ROW).step_by(2).filter(|j| y_enable >> j & 1 == 1) {
            if bit(operand, 62) {
                // The even lanes of X go to the even row, the odd ones to
                // the odd row.
                add((j + i / 2 % 2) * ROW + (i & !3), 4, term(i, j));
            } else {
                add((j + row % 2) * ROW + i, 2, term(i, j));
            }
        }
    }
}

/// The operations of `vecint` and `matint`, by the number of A1.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Alu {
    /// 0 and 1, and 8 of `matint`: add or take away the shifted product.
    Product { negative: bool },
    /// 2 and 3: the shifted sum.
    Sum { negative: bool },
    /// 4: shift and saturate Z in place.
    Shift,
    /// 5 and 6: the doubled high half of the product, rounded, saturated.
    High { negative: bool },
    /// 9 of `matint`: the count of equal bits.
    EqualBits,
}

impl Alu {
    fn run(self, x: i64, y: i64, z: i64, shift: u32, lane: usize) -> i64 {
        let signed = |value: i64, negative| if negative { -value } else { value };
        match self {
            Self::Product { negative } => z + signed((x * y) >> shift, negative),
            Self::Sum { negative } => z + signed((x + y) >> shift, negative),
            Self::High { negative } => {
                let value = z + signed((x * y + (1 << 14)) >> 15, negative);
                value.clamp(i16::MIN.into(), i16::MAX.into())
            }
            Self::EqualBits => z + i64::from((!(x ^ y) << (64 - 8 * lane)).count_ones()),
            Self::Shift => z,
        }
    }
}

/// Mode 4: a lane of Z shifted right and held in `width` bits. Bit 63 gives
/// Z a sign, bit 26 the result, bit 29 rounds and bit 30 saturates.
fn shifted(value: u64, lane: usize, width: u32, operand: u64) -> u64 {
    let signed = bit(operand, 63);
    fit(
        number(value, lane, signed),
        bits(operand, 58, 5) as u32,
        bit(operand, 29),
        bit(operand, 30).then_some((signed, bit(operand, 26))),
        width,
    )
}

/// Operation 18: one row of Z, or two or four where Z is wider than X and
/// Y, from the lanes of X and Y in pairs.
pub(super) fn vector(file: &mut File, operand: u64) {
    if bits(operand, 54, 3) != 0 {
        return;
    }
    let mode = if bit(operand, 53) {
        0
    } else {
        bits(operand, 47, 6)
    };
    let alu = match mode {
        0 | 1 => Alu::Product {
            negative: mode == 1,
        },
        2 | 3 => Alu::Sum {
            negative: mode == 3,
        },
        4 => Alu::Shift,
        5 | 6 => Alu::High {
            negative: mode == 6,
        },
        _ => return,
    };
    let widths = bits(operand, 42, 4);
    let row = bits(operand, 20, 6) as usize;
    let (mask_mode, mask_value) = (bits(operand, 38, 3), bits(operand, 32, 6));
    let zeroed = Zeroed::of(mask_mode, mask_value);
    let broadcast = mask_mode == 1;
    let enable = |lane| {
        if broadcast {
            u64::MAX
        } else {
            mask9(mask_mode, mask_value, lane)
        }
    };
    if alu == Alu::Shift {
        let (lane, width) = match widths {
            3 => (4, 16),
            4 => (4, 32),
            9 => (1, 8),
            10 => (4, 8),
            11 => (2, 8),
            _ => (2, 16),
        };
        let enable = enable(lane);
        for i in (0..ROW).step_by(lane).filter(|i| enable >> i & 1 == 1) {
            let at = row * ROW + i;
            let value = match zeroed {
                Zeroed::Result => 0,
                _ => shifted(get(&file.z, at, lane), lane, width, operand),
            };
            put(&mut file.z, at, lane, value);
        }
        return;
    }
    let (x_lane, y_lane, z_lane) = match (alu, widths) {
        (Alu::High { .. }, _) => (2, 2, 2),
        (_, 3) => (2, 2, 4),
        (_, 10) => (1, 1, 4),
        (_, 11) => (1, 1, 2),
        (_, 12) => (1, 2, 4),
        (_, 13) => (2, 1, 4),
        _ => (2, 2, 2),
    };
    let shift = bits(operand, 58, 5) as u32;
    let (mut x, mut y) = operands(file, operand, x_lane, y_lane);
    match zeroed {
        Zeroed::X => x = [0; ROW],
        Zeroed::Y => y = [0; ROW],
        _ => {}
    }
    let (x_enable, y_enable) = (enable(x_lane), enable(y_lane));
    let step = x_lane.min(y_lane);
    let rows = z_lane / step;
    for i in (0..ROW).step_by(step) {
        let xi = i & !(x_lane - 1);
        let yi = if broadcast {
            mask_value as usize * y_lane % ROW
        } else {
            i & !(y_lane - 1)
        };
        if x_enable >> xi & 1 == 0 || y_enable >> yi & 1 == 0 {
            continue;
        }
        let at = (row & !(rows - 1) | (i / step) & (rows - 1)) * ROW + (i & !(z_lane - 1));
        let value = match zeroed {
            Zeroed::Result => 0,
            _ => alu.run(
                number(get(&x, xi, x_lane), x_lane, bit(operand, 63)),
                number(get(&y, yi, y_lane), y_lane, bit(operand, 26)),
                number(get(&file.z, at, z_lane), z_lane, true),
                shift,
                x_lane,
            ),
        };
        put(&mut file.z, at, z_lane, value as u64);
    }
}

/// Operation 20: a grid of Z from every lane of X with every lane of Y.
pub(super) fn matrix(file: &mut File, operand: u64) {
    let indexed = bit(operand, 53);
    if bits(operand, 55, 2) != 0 || bit(operand, 54) && !indexed {
        return;
    }
    let mode = match (indexed, bit(operand, 54)) {
        (true, true) => 8,
        (true, false) => 0,
        _ => bits(operand, 47, 6),
    };
    let alu = match mode {
        0 | 1 | 8 => Alu::Product {
            negative: mode == 1,
        },
        2 | 3 => Alu::Sum {
            negative: mode == 3,
        },
        4 => Alu::Shift,
        5 | 6 => Alu::High {
            negative: mode == 6,
        },
        9 => Alu::EqualBits,
        _ => return,
    };
    let widths = bits(operand, 42, 4);
    let first = bits(operand, 20, 2) as usize;
    let (mask_mode, mask_value) = (bits(operand, 38, 3), bits(operand, 32, 6));
    let zeroed = Zeroed::of(mask_mode, mask_value);
    let mask_is_y = bit(operand, 25);
    if alu == Alu::Shift {
        let (lane, width) = match widths {
            3 => (4, 16),
            4 => (4, 32),
            10 => (4, 8),
            11 => (2, 8),
            _ => (2, 16),
        };
        let enable = mask9(mask_mode, mask_value, lane);
        for j in (0..ROW).step_by(lane) {
            for i in (0..ROW).step_by(lane) {
                if enable >> (if mask_is_y { j } else { i }) & 1 == 0 {
                    continue;
                }
                let at = (j | first & (lane - 1)) * ROW + i;
                let value = match zeroed {
                    Zeroed::Result => 0,
                    _ => shifted(get(&file.z, at, lane), lane, width, operand),
                };
                put(&mut file.z, at, lane, value);
            }
        }
        return;
    }
    let (lane, z_lane) = match (mode, widths) {
        (5 | 6, _) => (2, 2),
        (8, 10) => (1, 4),
        (8, _) => (1, 2),
        (_, 3) => (2, 4),
        (9, 4) => (4, 4),
        _ => (2, 2),
    };
    let shift = bits(operand, 58, 5) as u32;
    let (mut x, mut y) = operands(file, operand, lane, lane);
    if matches!(zeroed, Zeroed::X | Zeroed::Y) {
        *(if mask_is_y { &mut y } else { &mut x }) = [0; ROW];
    }
    let enable = mask9(mask_mode, mask_value, lane);
    let (x_enable, y_enable) = if mask_is_y {
        (u64::MAX, enable)
    } else {
        (enable, u64::MAX)
    };
    // Lanes of 8 bits of Y are taken one in each lane of Z.
    let step = if lane == 1 { z_lane } else { lane };
    let rows = z_lane / lane;
    for j in (0..ROW).step_by(step).filter(|j| y_enable >> j & 1 == 1) {
        let y = number(get(&y, j, lane), lane, bit(operand, 26));
        for i in (0..ROW).step_by(lane).filter(|i| x_enable >> i & 1 == 1) {
            let row = j & !(lane - 1) | first & (lane - 1);
            let row = row & !(rows - 1) | (i / lane) & (rows - 1);
            let at = row * ROW + (i & !(z_lane - 1));
            let value = match zeroed {
                Zeroed::Result => 0,
                _ => alu.run(
                    number(get(&x, i, lane), lane, bit(operand, 63)),
                    y,
                    number(get(&file.z, at, z_lane), z_lane, true),
                    shift,
                    lane,
                ),
            };
            put(&mut file.z, at, z_lane, value as u64);
        }
    }
}
