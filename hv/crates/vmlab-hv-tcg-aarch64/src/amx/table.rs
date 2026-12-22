//! Operation 22 of AMX (A1: `genlut`): indices from a table of rising
//! values, and lanes from a table by indices.

use super::{File, ROW, bit, bits, get, look_up, number, window};

/// How a table compares its lanes.
#[derive(Clone, Copy)]
enum Kind {
    Float,
    Signed,
    Unsigned,
}

/// Whether the lane `a` is above `b`. A comparison with a NaN is false.
fn above(kind: Kind, lane: usize, a: u64, b: u64) -> bool {
    match (kind, lane) {
        (Kind::Float, 8) => f64::from_bits(a) > f64::from_bits(b),
        (Kind::Float, 4) => f32::from_bits(a as u32) > f32::from_bits(b as u32),
        (Kind::Float, _) => {
            let [a, b] = [a, b].map(|half| {
                use crate::helpers::fp::{HALF, SINGLE, convert};
                f32::from_bits(convert(HALF, SINGLE, half, 0).0 as u32)
            });
            a > b
        }
        (Kind::Signed, _) => number(a, lane, true) > number(b, lane, true),
        (Kind::Unsigned, _) => a > b,
    }
}

/// For each lane of `from` the number of lanes of `table` before the first
/// one above it, less one, packed as indices of `width` bits.
fn generate(from: &[u8; ROW], table: &[u8], kind: Kind, lane: usize, width: usize) -> [u8; ROW] {
    let mut packed = [0; ROW];
    for (index, at) in (0..ROW).step_by(lane).enumerate() {
        let value = get(from, at, lane);
        let first = (0..ROW)
            .step_by(lane)
            .position(|entry| above(kind, lane, get(table, entry, lane), value))
            .unwrap_or(ROW / lane);
        // Indices of 64-bit lanes have 3 bits in a place of 4.
        let mask = if lane == 8 { 7 } else { (1 << width) - 1 };
        let entry = first.wrapping_sub(1) & mask;
        let place = index * width;
        let bits = (entry as u16) << (place % 8);
        packed[place / 8] |= bits as u8;
        packed[place / 8 + 1] |= (bits >> 8) as u8;
    }
    packed
}

pub(super) fn run(file: &mut File, operand: u64) {
    let bank = if bit(operand, 59) { &file.y } else { &file.x };
    let table = &bank[bits(operand, 60, 3) as usize * ROW..][..ROW];
    let from = if bit(operand, 10) { &file.y } else { &file.x };
    let from = window(from, bits(operand, 0, 9));
    let mode = bits(operand, 53, 4);
    let result = match mode {
        0 => generate(&from, table, Kind::Float, 4, 4),
        1 => generate(&from, table, Kind::Float, 2, 5),
        2 => generate(&from, table, Kind::Float, 8, 4),
        3 => generate(&from, table, Kind::Signed, 4, 4),
        4 => generate(&from, table, Kind::Signed, 2, 5),
        5 => generate(&from, table, Kind::Unsigned, 4, 4),
        6 => generate(&from, table, Kind::Unsigned, 2, 5),
        7 => look_up(&from, table, 2, 4),
        8 => look_up(&from, table, 2, 2),
        9 => look_up(&from, table, 2, 1),
        10 => look_up(&from, table, 4, 8),
        11 => look_up(&from, table, 4, 4),
        12 => look_up(&from, table, 4, 2),
        13 => look_up(&from, table, 4, 1),
        14 => look_up(&from, table, 5, 2),
        _ => look_up(&from, table, 5, 1),
    };
    let row = bits(operand, 20, 6) as usize;
    // Indices go to X or Y alone.
    let (to, row) = if bit(operand, 26) && mode > 6 {
        (&mut file.z[..], row)
    } else if bit(operand, 25) {
        (&mut file.y[..], row & 7)
    } else {
        (&mut file.x[..], row & 7)
    };
    to[row * ROW..][..ROW].copy_from_slice(&result);
}
