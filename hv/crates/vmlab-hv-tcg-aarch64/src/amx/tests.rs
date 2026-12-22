//! The operations of AMX on made-up registers. Each expected value is
//! worked out by hand from the rules of A1 (`amx.rs`).

use super::*;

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
