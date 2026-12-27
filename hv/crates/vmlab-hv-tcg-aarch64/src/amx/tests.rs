//! The operations of AMX on made-up registers. Each expected value is
//! worked out by hand from the rules of A1 (`amx.rs`).

use super::*;
use crate::sysreg::{APPLE_M1_FIRESTORM, APPLE_M1_ICESTORM, V8_5_EL2};

/// Registers in which each byte says where it is.
fn marked() -> Box<File> {
    let mut file = File::zero();
    for (at, byte) in file.x.iter_mut().enumerate() {
        *byte = (at % 251) as u8;
    }
    for (at, byte) in file.y.iter_mut().enumerate() {
        *byte = (at * 3 % 253) as u8;
    }
    for (at, byte) in file.z.iter_mut().enumerate() {
        *byte = (at * 7 % 241) as u8;
    }
    file
}

fn put_f32(bank: &mut [u8], values: &[f32]) {
    for (at, value) in values.iter().enumerate() {
        put(bank, at * 4, 4, value.to_bits().into());
    }
}

fn f32_at(file: &File, row: usize, lane: usize) -> f32 {
    f32::from_bits(get(&file.z, row * ROW + lane * 4, 4) as u32)
}

fn u16_at(file: &File, row: usize, lane: usize) -> u64 {
    get(&file.z, row * ROW + lane * 2, 2)
}

// --- the state ----------------------------------------------------------------

#[test]
fn the_forms_are_the_operations_0_to_22_with_set_and_clr_under_17() {
    assert!(is(0x0020_1000) && is(0x0020_13ff));
    assert!(!is(0x0020_1400), "gexit is the first word after the range");
    assert!(!is(0x0020_0fff));
    assert_eq!(form(0x0020_1220), Form::Set);
    assert_eq!(form(0x0020_1221), Form::Clr);
    assert_eq!(form(0x0020_1222), Form::Undefined);
    assert_eq!(form(0x0020_1003), Form::Memory(0, 3));
    assert_eq!(form(0x0020_10ff), Form::Memory(7, 31));
    assert_eq!(form(0x0020_1100), Form::Data(8, 0));
    assert_eq!(form(0x0020_12c1), Form::Data(22, 1));
    assert_eq!(form(0x0020_12e0), Form::Undefined);
    assert_eq!(form(0x0020_13ff), Form::Undefined);
}

#[test]
fn the_control_registers_of_each_level_decide_who_takes_the_exception() {
    use crate::sysreg::{HCR_E2H, HCR_RW, HCR_TGE, reg};
    let mut state = State::reset_at_el2(0, &APPLE_M1_FIRESTORM);
    assert_eq!(access(&mut state, CTL_EL1, None), Some(0x100));
    assert_eq!(access(&mut state, CTL_EL12, None), Some(0));
    let refused = |state: &State, form| match check(state, form) {
        Ok(()) => None,
        Err(Exception::AppleAmx { iss, el2 }) => Some((iss, el2)),
        Err(other) => panic!("{other:?}"),
    };
    let data = Form::Data(12, 0);
    assert_eq!(refused(&state, Form::Set), Some((iss::OFF, false)));
    assert_eq!(refused(&state, data), Some((iss::OFF, false)));
    // The _EL1 name at EL2 is the EL2 copy.
    access(&mut state, CTL_EL1, Some(ctl::EN | ctl::SET_ONCE));
    assert_eq!(access(&mut state, CTL_EL2, None), Some(ctl::EN | 0x100));
    assert_eq!(refused(&state, data), Some((iss::NOT_SET, false)));
    assert_eq!(refused(&state, Form::Clr), Some((iss::TOGGLE, false)));
    assert_eq!(access(&mut state, STATE_T, None), Some(0));
    toggle(&mut state, true);
    assert_eq!(access(&mut state, STATE_T, None), Some(1));
    assert_eq!(refused(&state, Form::Set), Some((iss::TOGGLE, false)));
    assert_eq!(
        (refused(&state, data), refused(&state, Form::Clr)),
        (None, None)
    );
    // Without bit 8 a second SET is let through, and the registers stay.
    access(&mut state, CTL_EL2, Some(ctl::EN));
    assert_eq!(refused(&state, Form::Set), None);
    state.amx.file.as_mut().unwrap().x[0] = 9;
    toggle(&mut state, true);
    assert_eq!(state.amx.file.as_ref().unwrap().x[0], 9);
    // A guest at EL1: its own copy first, then the bit of EL2.
    state.system.regs[reg::HCR_EL2] = HCR_RW | HCR_E2H;
    assert!(state.set_cpsr(0x3c5));
    assert_eq!(refused(&state, data), Some((iss::OFF, false)));
    assert_eq!(access(&mut state, CTL_EL2, None), None);
    assert_eq!(access(&mut state, CTL_EL12, None), None);
    access(&mut state, CTL_EL1, Some(ctl::EN));
    assert_eq!(state.amx.ctl, [ctl::EN, ctl::EN]);
    assert_eq!(refused(&state, data), Some((iss::OFF, true)));
    state.amx.ctl[1] = ctl::EN_EL1;
    assert_eq!(refused(&state, data), None);
    // EL0 of a host at EL2 is under the copy of EL2.
    state.system.regs[reg::HCR_EL2] = HCR_RW | HCR_E2H | HCR_TGE;
    assert!(state.set_cpsr(0x3c0));
    assert_eq!(refused(&state, data), Some((iss::OFF, false)));
    assert_eq!(access(&mut state, STATE_T, None), None, "EL0 has no name");
    let exception = check(&state, data).unwrap_err();
    assert_eq!(exception.syndrome_to(0, 2), 0xfe00_0003);
}

#[test]
fn only_the_cores_of_the_m1_have_amx_and_their_id_register_says_so() {
    for model in [&APPLE_M1_ICESTORM, &APPLE_M1_FIRESTORM] {
        let state = State::reset_as(0, model);
        assert!(present(&state));
        let aidr = state.system.regs[crate::sysreg::index("AIDR_EL1")];
        assert_eq!(
            aidr,
            crate::gxf::AIDR_GXF | AIDR_AMX | crate::wkdm::AIDR_WKDM
        );
    }
    let mut other = State::reset_at_el2(0, &V8_5_EL2);
    assert!(!present(&other));
    assert_eq!(access(&mut other, CTL_EL1, None), None);
}

#[test]
fn the_state_comes_back_from_its_words() {
    let mut amx = Amx::default();
    assert_eq!(amx.words(), [0, 0x100]);
    assert_eq!(Amx::of_words(&amx.words()), Some(amx.clone()));
    amx.ctl = [1, ctl::EN];
    amx.file = Some(marked());
    let words = amx.words();
    // 5120 bytes and the two control registers.
    assert_eq!(words.len(), 2 + 640);
    assert_eq!(Amx::of_words(&words), Some(amx));
    assert_eq!(Amx::of_words(&words[..641]), None);
    assert_eq!(Amx::of_words(&[]), None);
}

// --- loads and stores ----------------------------------------------------------

#[test]
fn a_transfer_takes_its_row_and_its_address_from_the_operand() {
    let memory: Vec<u8> = (0..128).collect();
    let mut file = File::zero();
    // ldx of a pair at X7: the second register is X0. The bits 59 to 61 and
    // 63 do nothing.
    let pair = Transfer::of(0, 0xff << 56 | 0x1000);
    assert_eq!((pair.address, pair.bytes, pair.write), (0x1000, 128, false));
    pair.load(&mut file, &memory);
    assert_eq!(file.x[448..], memory[..64]);
    assert_eq!(file.x[..64], memory[64..]);
    assert!(file.x[64..448].iter().all(|byte| *byte == 0));
    // ldz of a pair at row 63 wraps to row 0, and stz takes them back.
    Transfer::of(4, 0x7f << 56).load(&mut file, &memory);
    assert_eq!(file.z[63 * ROW..], memory[..64]);
    assert_eq!(file.z[..64], memory[64..]);
    let mut out = [0; 128];
    let store = Transfer::of(5, 0x7f << 56);
    assert!(store.write);
    store.store(&mut file, &mut out);
    assert_eq!(out[..], memory[..]);
    // sty of one register.
    file.y[2 * ROW..3 * ROW].copy_from_slice(&memory[..64]);
    let mut out = [0; 128];
    let store = Transfer::of(3, 2 << 56);
    assert_eq!(store.bytes, 64);
    store.store(&mut file, &mut out);
    assert_eq!(out[..64], memory[..64]);
    // The address extends its bit 55.
    let high = Transfer::of(2, 1 << 56 | 0x80_0000_0000_1000);
    assert_eq!(high.address, 0xff80_0000_0000_1000);
}

#[test]
fn ldzi_puts_the_even_words_in_the_even_row_and_the_odd_ones_in_the_odd_row() {
    let memory: Vec<u8> = (0u32..16).flat_map(u32::to_le_bytes).collect();
    let mut file = File::zero();
    // Row pair 4 and 5, right half (bit 56). Bit 62 makes no pair.
    let load = Transfer::of(6, 1 << 62 | 5 << 56);
    assert_eq!(load.bytes, 64);
    load.load(&mut file, &memory);
    let words = |row: usize| -> Vec<u64> {
        (0..16)
            .map(|lane| get(&file.z, row * ROW + lane * 4, 4))
            .collect()
    };
    assert_eq!(words(4)[..8], [0; 8]);
    assert_eq!(words(4)[8..], [0, 2, 4, 6, 8, 10, 12, 14]);
    assert_eq!(words(5)[8..], [1, 3, 5, 7, 9, 11, 13, 15]);
    let mut out = [0; 64];
    Transfer::of(7, 5 << 56).store(&mut file, &mut out);
    assert_eq!(out[..], memory[..]);
}

// --- masks, windows and shuffles -------------------------------------------------

#[test]
fn a_window_into_x_or_y_wraps_at_its_end() {
    let file = marked();
    let read = window(&file.x, 510);
    assert_eq!(read[..4], [file.x[510], file.x[511], file.x[0], file.x[1]]);
}

#[test]
fn the_masks_name_lanes_by_their_mode() {
    let all = u64::MAX;
    // (mode, value), for lanes of 4 bytes.
    for (mode, value, mask) in [
        (0, 0, all),
        (0, 1, 0xf0f0_f0f0_f0f0_f0f0),
        (0, 2, 0x0f0f_0f0f_0f0f_0f0f),
        (1, 3, 0xf000),
        (1, 19, 0xf000), // the lane number wraps at 16
        (2, 0, all),
        (2, 3, 0xfff),
        (3, 0, all),
        (3, 1, 0xf000_0000_0000_0000),
    ] {
        assert_eq!(mask7(mode << 5 | value, 0, 4), mask, "{mode} {value}");
        assert_eq!(mask9(mode, value, 4), mask, "{mode} {value}");
    }
    // Value 3 of mode 0 is nothing in 7 bits, and everything in 9.
    assert_eq!((mask7(3, 0, 4), mask9(0, 3, 4)), (0, all));
    assert_eq!(mask9(0, 6, 4), 0);
    assert_eq!((mask9(4, 0, 4), mask9(4, 2, 4)), (0, 0xff));
    assert_eq!((mask9(5, 0, 4), mask9(5, 1, 4)), (0, 0xf << 60));
    assert_eq!((mask9(6, 1, 4), mask9(7, 1, 4)), (0, 0));
    assert_eq!(mask9(1, 63, 1), 1 << 63);
}

#[test]
fn a_shuffle_takes_lanes_from_each_part_in_turn() {
    let from: [u8; ROW] = std::array::from_fn(|at| at as u8);
    let lanes = |kind, lane: usize| -> Vec<u8> {
        shuffle(from, kind, lane)
            .iter()
            .step_by(lane)
            .map(|byte| byte / lane as u8)
            .collect()
    };
    assert_eq!(lanes(0, 8), [0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(lanes(1, 8), [0, 4, 1, 5, 2, 6, 3, 7]);
    assert_eq!(lanes(2, 8), [0, 2, 4, 6, 1, 3, 5, 7]);
    assert_eq!(lanes(3, 8), [0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(
        lanes(2, 4),
        [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15]
    );
    assert_eq!(lanes(3, 1)[..10], [0, 8, 16, 24, 32, 40, 48, 56, 1, 9]);
}

// --- extractions -----------------------------------------------------------------

#[test]
fn extractions_copy_rows_columns_and_registers() {
    let before = marked();
    // extrx: Y3 to X5.
    let mut file = before.clone();
    data(&mut file, 8, 1 << 27 | 3 << 20 | 5 << 16);
    assert_eq!(file.x[5 * ROW..6 * ROW], before.y[3 * ROW..4 * ROW]);
    // extry: X3 to Y5.
    let mut file = before.clone();
    data(&mut file, 9, 1 << 27 | 3 << 20 | 5 << 6);
    assert_eq!(file.y[5 * ROW..6 * ROW], before.x[3 * ROW..4 * ROW]);
    // Row 9 of Z, lanes of 32 bits (width 1), the first two lanes (mask mode
    // 2, value 2), to X at the byte 508, which wraps.
    let mut file = before.clone();
    data(
        &mut file,
        8,
        2 << 46 | 2 << 41 | 1 << 28 | 9 << 20 | 508 << 10,
    );
    assert_eq!(file.x[508..], before.z[9 * ROW..9 * ROW + 4]);
    assert_eq!(file.x[..4], before.z[9 * ROW + 4..9 * ROW + 8]);
    assert_eq!(file.x[4..508], before.x[4..508]);
    // Width 3: lanes of 16 bits of which only the low byte is written.
    let mut file = before.clone();
    data(&mut file, 8, 3 << 28 | 9 << 20);
    assert_eq!((file.x[0], file.x[1]), (before.z[9 * ROW], before.x[1]));
    // Column 5 in lanes of 64 bits: the lane of byte 0 of the rows 5, 13...
    let mut file = before.clone();
    data(&mut file, 9, 5 << 20 | 128);
    for lane in 0..8 {
        let row = lane * 8 + 5;
        assert_eq!(
            file.y[128 + lane * 8..136 + lane * 8],
            before.z[row * ROW..row * ROW + 8]
        );
    }
}

#[test]
fn a_narrowing_extraction_shifts_rounds_and_saturates() {
    let mut file = File::zero();
    // Rows 4 and 5 hold lanes of 32 bits. Width 9 takes them in turn.
    for (lane, value) in [40_000i32, -40_000, 24, -24].into_iter().enumerate() {
        put(&mut file.z, 4 * ROW + lane * 4, 4, value as u64);
        put(&mut file.z, 5 * ROW + lane * 4, 4, (value + 1) as u64);
    }
    let general = 1 << 26 | 9 << 11 | 4 << 20;
    let lanes = |file: &File| -> Vec<i64> {
        (0..8)
            .map(|lane| number(get(&file.x, lane * 2, 2), 2, true))
            .collect()
    };
    // Signed in and out, saturated, no shift.
    let mut out = file.clone();
    data(&mut out, 8, general | 7 << 55);
    assert_eq!(
        lanes(&out),
        [32767, 32767, -32768, -32768, 24, 25, -24, -23]
    );
    // Shifted by 4 with rounding: 24 is 1.5, which goes up to 2, and -24 is
    // -1.5, which goes up to -1.
    let mut out = file.clone();
    data(&mut out, 8, general | 7 << 55 | 1 << 54 | 4 << 58);
    assert_eq!(lanes(&out), [2500, 2500, -2500, -2500, 2, 2, -1, -1]);
    // An unsigned result holds a negative value at 0.
    let mut out = file.clone();
    data(&mut out, 8, general | 1 << 57 | 1 << 55);
    assert_eq!(lanes(&out)[2..5], [0, 0, 24]);
    // Without bit 55 the low half is kept.
    let mut out = file.clone();
    data(&mut out, 8, general);
    assert_eq!(lanes(&out)[0], 40_000 - 65_536);
    // Mask value 3 in mode 0 writes zeros.
    file.x.fill(1);
    data(&mut file, 8, general | 3 << 32);
    assert!(file.x[..64].iter().all(|byte| *byte == 0));
    assert!(file.x[64..].iter().all(|byte| *byte == 1));
}

// --- integers --------------------------------------------------------------------

#[test]
fn mac16_adds_products_to_a_row_a_grid_or_a_wide_grid() {
    let mut file = File::zero();
    for lane in 0..32 {
        put(&mut file.x, lane * 2, 2, lane as u64 + 1);
        put(&mut file.y, lane * 2, 2, (-3i64 * (lane as i64 + 1)) as u64);
        put(&mut file.z, 7 * ROW + lane * 2, 2, 1000);
    }
    let start = file.clone();
    // Vector: z[7][i] += x[i] * y[i].
    data(&mut file, 14, 1 << 63 | 7 << 20);
    for lane in 0..32 {
        let n = lane as i64 + 1;
        assert_eq!(u16_at(&file, 7, lane), (1000 - 3 * n * n) as u64 & 0xffff);
    }
    // Matrix, rows of the parity of 7, Y lane 2 alone, shifted by 1.
    let mut file = start.clone();
    data(&mut file, 14, 7 << 20 | 1 << 37 | 2 << 32 | 1 << 55);
    assert_eq!(u16_at(&file, 5, 3), ((4 * -9i64) >> 1) as u64 & 0xffff);
    assert_eq!(file.z[7 * ROW..], start.z[7 * ROW..]);
    // Matrix with Z of 32 bits: x[3] goes to lane 1 of the odd row.
    let mut file = start.clone();
    data(&mut file, 14, 1 << 62);
    assert_eq!(get(&file.z, 5 * ROW + 4, 4) as u32 as i32, 4 * -9);
    // X as the low byte with its sign, Y left out, Z left out.
    let mut file = start;
    put(&mut file.x, 0, 2, 0x12ff);
    data(&mut file, 14, 1 << 63 | 1 << 61 | 3 << 27);
    assert_eq!(u16_at(&file, 0, 0), 0xffff);
}

#[test]
fn vecint_multiplies_sums_shifts_and_saturates() {
    let mut file = File::zero();
    for lane in 0..32 {
        put(&mut file.x, lane * 2, 2, 0x8000);
        put(&mut file.y, lane * 2, 2, lane as u64);
    }
    put(&mut file.z, 0, 2, 5);
    let signed = 1 << 63 | 1 << 26;
    // Mode 0, 16 bits: 5 + (-32768 * 1 >> 4) in lane 1.
    let mut out = file.clone();
    data(&mut out, 18, signed | 4 << 58);
    assert_eq!((u16_at(&out, 0, 0), u16_at(&out, 0, 1)), (5, 0xf800));
    // Unsigned X: 32768 * 1 >> 4.
    let mut out = file.clone();
    data(&mut out, 18, 4 << 58);
    assert_eq!(u16_at(&out, 0, 1), 0x800);
    // Width 3: Z of 32 bits in two rows, lane 3 in the odd one; mode 1
    // takes the product away.
    let mut out = file.clone();
    data(&mut out, 18, signed | 1 << 47 | 3 << 42 | 6 << 20);
    assert_eq!(get(&out.z, 7 * ROW + 4, 4), 3 * 32768);
    // Y lane 2 for every lane (mask mode 1), mode 2 for the sum.
    let mut out = file.clone();
    data(&mut out, 18, signed | 2 << 47 | 1 << 38 | 2 << 32);
    assert_eq!(u16_at(&out, 0, 9), 0x8002);
    // Mode 5: 0x8000 * 0x8000 doubled saturates.
    let mut out = file.clone();
    put(&mut out.y, 0, 2, 0x8000);
    data(&mut out, 18, signed | 5 << 47);
    assert_eq!(u16_at(&out, 0, 0), 0x7fff);
    // Mode 4 in place, 16 bits held in 8 (width 11), rounded by 2 bits.
    let mut out = file.clone();
    put(&mut out.z, 0, 2, 0x7ff);
    put(&mut out.z, 2, 2, 6);
    put(&mut out.z, 4, 2, 0xfff0);
    data(
        &mut out,
        18,
        signed | 4 << 47 | 11 << 42 | 1 << 30 | 1 << 29 | 2 << 58,
    );
    assert_eq!(get(&out.z, 0, 6), 0xfffc_0002_007f);
    // Bits 54 to 56, and a mode that the M1 lacks, do nothing.
    for operand in [1 << 54, 1 << 56, 7 << 47, 10 << 47] {
        let mut out = file.clone();
        data(&mut out, 18, signed | operand);
        assert_eq!(out, file, "{operand:#x}");
    }
}

#[test]
fn matint_fills_a_grid_with_one_mask() {
    let mut file = File::zero();
    for lane in 0..64 {
        file.x[lane] = lane as u8;
        file.y[lane] = 0xf0;
    }
    // Mode 9, 16 bits: the equal bits of x[i] and y[j].
    let mut out = file.clone();
    data(&mut out, 20, 9 << 47 | 1 << 20);
    // x[1] is 0x0302 against 0xf0f0: 16 less the set bits of 0xf3f2.
    assert_eq!(u16_at(&out, 3, 1), 16 - 11);
    assert_eq!(u16_at(&out, 2, 1), 0, "the rows of the other parity stay");
    // The mask on Y (bit 25), lane 2 alone.
    let mut out = file.clone();
    data(&mut out, 20, 9 << 47 | 1 << 25 | 1 << 38 | 2 << 32);
    assert_ne!(u16_at(&out, 4, 0), 0);
    assert!(out.z[..4 * ROW].iter().all(|byte| *byte == 0));
    // Mode 8 is an indexed load with bit 54, with lanes of 8 bits: here X1
    // is the table, the indices of 2 bits in X at byte 0 are 0.
    let mut out = file.clone();
    out.x[ROW..ROW + 2].copy_from_slice(&[7, 9]);
    out.x[0] = 0b01;
    data(&mut out, 20, 3 << 53 | 1 << 49 | 1 << 26 | 1 << 63);
    // Lanes 0 and 1 of X are 9 and 7, times -16, in the even and odd row.
    assert_eq!(u16_at(&out, 0, 0), (9 * -16i64) as u64 & 0xffff);
    assert_eq!(u16_at(&out, 1, 0), (7 * -16i64) as u64 & 0xffff);
    // Bit 54 alone, and bit 55, do nothing.
    for operand in [1 << 54, 1 << 55] {
        let mut out = file.clone();
        data(&mut out, 20, operand);
        assert_eq!(out, file);
    }
}

// --- floats ----------------------------------------------------------------------

#[test]
fn fma32_and_fms32_fill_a_grid_or_a_row() {
    let mut file = File::zero();
    put_f32(&mut file.x, &[1.0, 2.0, 3.0]);
    put_f32(&mut file.y, &[10.0, 0.5]);
    for row in 0..64 {
        put_f32(&mut file.z[row * ROW..], &[100.0, 100.0]);
    }
    let start = file.clone();
    data(&mut file, 12, 2 << 20);
    // z[4 * j + 2][i] += x[i] * y[j].
    assert_eq!(f32_at(&file, 2, 0), 110.0);
    assert_eq!(f32_at(&file, 2, 2), 30.0);
    assert_eq!(f32_at(&file, 6, 1), 101.0);
    assert_eq!(f32_at(&file, 3, 0), 100.0);
    let mut file = start.clone();
    data(&mut file, 13, 1 << 63 | 9 << 20);
    assert_eq!((f32_at(&file, 9, 0), f32_at(&file, 9, 1)), (90.0, 99.0));
    // The bits 27 to 29 leave out Z, Y and X.
    for (skip, plus, minus) in [
        (1, 1.0, -1.0),
        (2, 102.0, 98.0),
        (3, 2.0, -2.0),
        (4, 100.5, 99.5),
        (5, 0.5, -0.5),
        (6, 100.0, 100.0),
        (7, 0.0, -0.0),
    ] {
        for (operation, expected) in [(12, plus), (13, minus)] {
            let mut file = start.clone();
            data(&mut file, operation, 1 << 63 | skip << 27);
            let found = f32_at(&file, 0, 1);
            assert_eq!(
                found.to_bits(),
                f32::to_bits(expected),
                "{operation} {skip}"
            );
        }
    }
    // X as halves (bit 61): the low half of each lane, 1.5 here.
    let mut file = start;
    put(&mut file.x, 0, 4, 0xffff_3e00);
    data(&mut file, 12, 1 << 63 | 1 << 61);
    assert_eq!(f32_at(&file, 0, 0), 115.0);
}

#[test]
fn a_computed_nan_is_the_default_one_and_a_moved_one_keeps_its_bits() {
    let mut file = File::zero();
    put(&mut file.x, 0, 4, 0xff81_2345);
    put_f32(&mut file.y, &[1.0]);
    let run = |operation, operand: u64| {
        let mut file = file.clone();
        data(&mut file, operation, 1 << 63 | operand);
        get(&file.z, 0, 4)
    };
    assert_eq!(run(12, 0), 0x7fc0_0000);
    assert_eq!(run(12, 3 << 27), 0xff81_2345);
    assert_eq!(run(13, 3 << 27), 0x7f81_2345);
    // A half that is a NaN becomes the default one, for fms32 too.
    file.x[..4].copy_from_slice(&[0x01, 0xfc, 0, 0]);
    let run = |operation| {
        let mut file = file.clone();
        data(&mut file, operation, 1 << 63 | 1 << 61 | 3 << 27);
        get(&file.z, 0, 4)
    };
    assert_eq!((run(12), run(13)), (0x7fc0_0000, 0x7fc0_0000));
}

#[test]
fn the_other_widths_of_fma_have_one_rounding_and_keep_denormals() {
    let mut file = File::zero();
    // (1 + 2^-52)^2 - 1 with one rounding is 2^-51 + 2^-104.
    let near = 1.0 + f64::EPSILON;
    put(&mut file.x, 8, 8, near.to_bits());
    put(&mut file.y, 8, 8, near.to_bits());
    put(&mut file.z, 3 * ROW + 8, 8, (-1.0f64).to_bits());
    data(&mut file, 10, 1 << 63 | 3 << 20);
    assert_eq!(
        f64::from_bits(get(&file.z, 3 * ROW + 8, 8)),
        2f64.powi(-51) + 2f64.powi(-104)
    );
    // Halves: the smallest denormal times 1, taken away from 0.
    let mut file = File::zero();
    put(&mut file.x, 0, 2, 1);
    put(&mut file.y, 0, 2, 0x3c00);
    data(&mut file, 16, 1 << 63);
    assert_eq!(u16_at(&file, 0, 0), 0x8001);
    // The wide grid (bit 62): x[1] * y[2] in row 5, lane 0, as a single.
    let mut file = File::zero();
    put(&mut file.x, 2, 2, 0x4000); // 2.0
    put(&mut file.y, 4, 2, 0x4200); // 3.0
    data(&mut file, 15, 1 << 62);
    assert_eq!(f32_at(&file, 5, 0), 6.0);
    assert_eq!(f32_at(&file, 4, 0), 0.0);
}

#[test]
fn vecfp_and_matfp_select_least_greatest_and_positive() {
    let mut file = File::zero();
    put_f32(&mut file.x, &[-1.0, 2.0, f32::NAN, 0.0]);
    put_f32(&mut file.y, &[7.0, 8.0, 9.0, 10.0]);
    put_f32(&mut file.z, &[0.5, 0.5, 0.5, -0.0]);
    let run = |operation, operand: u64| {
        let mut file = file.clone();
        data(&mut file, operation, 4 << 42 | operand);
        [0, 1, 2, 3].map(|lane| f32_at(&file, 0, lane).to_bits())
    };
    let bits = |values: [f32; 4]| values.map(f32::to_bits);
    let nan = f32::from_bits(0x7fc0_0000);
    assert_eq!(run(19, 4 << 47), bits([0.0, 8.0, 9.0, 0.0]));
    assert_eq!(run(19, 5 << 47), bits([-1.0, 0.5, nan, -0.0]));
    assert_eq!(run(19, 7 << 47), bits([0.5, 2.0, nan, 0.0]));
    assert_eq!(run(19, 1 << 47), bits([7.5, -15.5, nan, -0.0]));
    // Y lane 1 for every lane, and value 3 that writes zeros.
    assert_eq!(run(19, 1 << 38 | 1 << 32)[0], (-7.5f32).to_bits());
    assert_eq!(run(19, 3 << 32), [0; 4]);
    // An indexed load takes the mode 0: the table is Y0 and the indices of 2
    // bits are the bytes of Y at 32, which are 0: y[0] for every lane.
    assert_eq!(run(19, 1 << 53 | 1 << 47 | 32)[1], 14.5f32.to_bits());
    // matfp: x lane 1 with every y, and y lane 2 alone (bits 23 and 58).
    let mut out = file.clone();
    data(
        &mut out,
        21,
        4 << 42 | 1 << 38 | 1 << 32 | 1 << 23 | 2 << 58,
    );
    assert_eq!(f32_at(&out, 8, 1), 18.0);
    assert_eq!(out.z[..8 * ROW], file.z[..8 * ROW]);
    // Mode 5 is none of matfp's.
    let mut out = file.clone();
    data(&mut out, 21, 4 << 42 | 5 << 47);
    assert_eq!(out, file);
}

// --- tables ----------------------------------------------------------------------

#[test]
fn genlut_finds_the_place_in_a_table_and_a_look_up_reads_it() {
    let mut file = File::zero();
    // Table X1: 0, 10, ..., 150. Values at X0: below the table, on an entry,
    // between two, and above the last.
    let table: [f32; 16] = std::array::from_fn(|n| n as f32 * 10.0);
    put_f32(&mut file.x[ROW..], &table);
    put_f32(&mut file.x, &[-1.0, 10.0, 25.0, 999.0]);
    // Indices to Y2 (bit 25). Bit 26 does nothing when indices are made.
    data(&mut file, 22, 1 << 60 | 1 << 26 | 1 << 25 | 2 << 20);
    // -1 becomes 15 in 4 bits, then 1, 2 and 15; the other values are 0.
    assert_eq!(get(&file.y, 2 * ROW, 8), 0xf21f);
    assert!(file.y[2 * ROW + 8..3 * ROW].iter().all(|byte| *byte == 0));
    // Look them up (mode 11: 4 bits, lanes of 32) into Z row 40.
    let look = 11 << 53 | 1 << 60 | 1 << 26 | 40 << 20 | 1 << 10 | 128;
    data(&mut file, 22, look);
    let row = [0, 1, 2, 3, 4].map(|lane| f32_at(&file, 40, lane));
    assert_eq!(row, [150.0, 10.0, 20.0, 150.0, 0.0]);
    // Indices of 5 bits cross bytes: mode 15, lanes of 8 bits.
    let mut file = File::zero();
    for (at, byte) in file.y[..64].iter_mut().enumerate() {
        *byte = at as u8 + 100;
    }
    file.x[0] = 0b0110_0010; // the indices 2 and 0b.011
    file.x[1] = 0b0000_0010; // ... with 0b10 above: 0b10011
    data(&mut file, 22, 15 << 53 | 1 << 59 | 3 << 20);
    assert_eq!(file.x[3 * ROW..3 * ROW + 3], [102, 119, 100]);
    // Lanes of 64 bits: an index above 7 wraps.
    let mut file = File::zero();
    file.y[8] = 0xaa;
    file.x[0] = 9;
    data(&mut file, 22, 10 << 53 | 1 << 59 | 3 << 20);
    assert_eq!(file.x[3 * ROW], 0xaa);
}
