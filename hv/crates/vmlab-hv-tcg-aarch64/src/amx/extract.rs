//! The operations 8 and 9 of AMX (A1: `extrh`, `extrx`, `extrv` and
//! `extry`): a row or a column of Z into X or Y, and a register of one into
//! the other.

use super::{File, ROW, XY, bit, bits, get, mask7, mask9, number, put, window};

/// The bytes of a lane of Z and of the result, and for a narrower result how
/// many rows (or columns) of Z apart its lanes start.
struct Lanes {
    z: usize,
    out: usize,
    stride: usize,
}

impl Lanes {
    /// The width field of the general form: bit 63 and the bits 14 to 11.
    fn of(operand: u64) -> Self {
        let (z, out, stride) = match (bit(operand, 63), bits(operand, 11, 4)) {
            (false, 0) => (1, 1, 0),
            (_, 8) => (4, 4, 0),
            (false, 9) => (4, 2, 1),
            (false, 10) => (4, 2, 2),
            (false, 11) => (4, 1, 1),
            (false, 13) => (2, 1, 1),
            (true, 1) => (8, 8, 0),
            _ => (2, 2, 0),
        };
        Self { z, out, stride }
    }
}

/// A lane of Z shifted right by the bits 62 to 58 and made to fit `out`
/// bytes: bit 57 a signed input, bit 56 a signed result, bit 55 saturates,
/// bit 54 rounds.
pub(super) fn narrow(value: i64, operand: u64, out: usize) -> u64 {
    let shift = bits(operand, 58, 5) as u32;
    fit(
        value,
        shift,
        bit(operand, 54),
        bit(operand, 55).then_some((bit(operand, 57), bit(operand, 56))),
        8 * out as u32,
    )
}

/// `value >> shift`, rounded to the nearest with ties up when `round`, and
/// held in `width` bits by `saturate`: whether the value and the result have
/// a sign.
pub(super) fn fit(
    value: i64,
    shift: u32,
    round: bool,
    saturate: Option<(bool, bool)>,
    width: u32,
) -> u64 {
    let half = if round && shift > 0 {
        1 << (shift - 1)
    } else {
        0
    };
    let value = value.wrapping_add(half) >> shift;
    let Some((signed, signed_result)) = saturate else {
        return value as u64;
    };
    let top = 1i64 << (width - u32::from(signed_result));
    if signed {
        let bottom = if signed_result { -top } else { 0 };
        value.clamp(bottom, top - 1) as u64
    } else {
        // A value without a sign is never below 0 here: a lane of Z has 32
        // bits at most.
        value.min(top - 1) as u64
    }
}

/// The two forms of an extraction from Z.
struct Extract {
    lanes: Lanes,
    /// The result goes to Y, else to X.
    to_y: bool,
    offset: u64,
    enable: u64,
    zero: bool,
}

impl Extract {
    /// The general form, bit 26 set.
    fn general(operand: u64) -> Self {
        let lanes = Lanes::of(operand);
        let (mode, value) = (bits(operand, 38, 3), bits(operand, 32, 6));
        Self {
            enable: mask9(mode, value, lanes.out),
            zero: (mode, value) == (0, 3),
            lanes,
            to_y: bit(operand, 10),
            offset: operand,
        }
    }

    /// The short form: lanes of one width, with the mask of 7 bits at `mask`.
    fn short(operand: u64, to_y: bool, offset: u64, mask: u32) -> Self {
        // Width 3 is 16 bits with the low byte of each lane alone.
        let (lane, bytes) = match bits(operand, 28, 2) {
            3 => (2, 0x5555_5555_5555_5555),
            width => (8 >> width, u64::MAX),
        };
        Self {
            lanes: Lanes {
                z: lane,
                out: lane,
                stride: 0,
            },
            to_y,
            offset,
            enable: mask7(operand, mask, lane) & bytes,
            zero: false,
        }
    }

    /// Write the result, with `lane` giving its lane at a byte.
    fn write(&self, file: &mut File, operand: u64, lane: impl Fn(&File, usize) -> u64) {
        let Lanes { z, out, stride } = self.lanes;
        let mut result = [0; ROW];
        for at in (0..ROW).step_by(out) {
            if !self.zero {
                let mut value = lane(file, at);
                if stride != 0 {
                    value = narrow(number(value, z, bit(operand, 57)), operand, out);
                }
                put(&mut result, at, out, value);
            }
        }
        let bank = if self.to_y { &mut file.y } else { &mut file.x };
        for (at, byte) in result.iter().enumerate() {
            if self.enable >> at & 1 == 1 {
                bank[(self.offset as usize + at) % XY] = *byte;
            }
        }
    }

    /// The row (or column) of Z that the lane at the byte `at` comes from:
    /// `first`, with its low bits moved on by the place in a lane of Z.
    fn place(&self, first: usize, at: usize) -> usize {
        let Lanes { z, out, stride } = self.lanes;
        let low = first + at % z / out * stride;
        first & !(z - 1) | low & (z - 1)
    }
}

/// Copy the register `from` of one bank to `to` of the other.
fn copy(from: &[u8; XY], from_row: u64, to: &mut [u8; XY], to_row: u64) {
    let row = window(from, from_row * ROW as u64);
    to[to_row as usize * ROW..][..ROW].copy_from_slice(&row);
}

/// Operation 8: a row of Z to X or Y, or a register of Y to X.
pub(super) fn rows(file: &mut File, operand: u64) {
    let extract = if bit(operand, 26) {
        Extract::general(operand)
    } else if bit(operand, 27) {
        return copy(
            &file.y,
            bits(operand, 20, 3),
            &mut file.x,
            bits(operand, 16, 3),
        );
    } else {
        Extract::short(operand, false, operand >> 10, 41)
    };
    let extract = extract.in_bank();
    let first = bits(operand, 20, 6) as usize;
    extract.write(file, operand, |file, at| {
        let z = extract.lanes.z;
        get(&file.z, extract.place(first, at) * ROW + (at & !(z - 1)), z)
    });
}

/// Operation 9: a column of Z to X or Y, or a register of X to Y.
pub(super) fn columns(file: &mut File, operand: u64) {
    let extract = if bit(operand, 26) {
        Extract::general(operand)
    } else if bit(operand, 27) {
        return copy(
            &file.x,
            bits(operand, 20, 3),
            &mut file.y,
            bits(operand, 6, 3),
        );
    } else {
        Extract::short(operand, true, operand, 32)
    };
    let extract = extract.in_bank();
    let column = bits(operand, 20, 6) as usize;
    extract.write(file, operand, |file, at| {
        let z = extract.lanes.z;
        let row = at & !(z - 1) | extract.place(column, at) & (z - 1);
        get(&file.z, row * ROW + (column & !(z - 1)), z)
    });
}

impl Extract {
    /// With the offset inside the bank.
    fn in_bank(mut self) -> Self {
        self.offset %= XY as u64;
        self
    }
}
