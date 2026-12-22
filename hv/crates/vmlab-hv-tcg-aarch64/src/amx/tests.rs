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
