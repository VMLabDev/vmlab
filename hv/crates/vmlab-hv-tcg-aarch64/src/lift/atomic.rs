//! The LSE atomics of Armv8.1 (phase-aarch64-v8x, L1 of card Y4): the
//! format classes `BaseCAS`, `BaseCASP`, `BaseLDOPregister` and `BaseSWP`.
//! Each is one access that reads and writes (`Builder::atomic`), which the
//! memory makes as one operation against every other CPU
//! (`vmlab_hv_tcg::Memory::atomic`). The acquire and release forms are the
//! plain ones: the one access is a locked instruction of an x86 host, which
//! no other access of the CPU passes.
//!
//! What an instruction does is from the encoding classes of the LLVM tables
//! (S1) and general knowledge of the instruction set, checked against the
//! leader `neoverse-n1` in the lockstep (S6). An access is aligned to its
//! whole size, the pair of `CASP` too: the model has no LSE2 (N10).

use super::{Builder, Lifted};
use crate::generated::decode::{BaseCAS, BaseCASP, BaseLDOPregister, BaseSWP, Record};
use vmlab_hv_tcg::Rmw;
use vmlab_hv_tcg_ir::native::ScalarId;

/// The code of `ADD` of `Event::AtomicMemory`. The codes 0 to 7 are the
/// bits 14 to 12 of `LDADD` to `LDUMIN`, in that order.
pub const ADD: u8 = 0;
/// `SWP`.
pub const SWAP: u8 = 8;
/// `CAS` and `CASP`: the second operand is the value expected.
pub const COMPARE: u8 = 9;

/// The operation of a code, with the value that a compare expects.
pub fn rmw(op: u8, expected: u128) -> Rmw {
    match op {
        0 => Rmw::Add,
        1 => Rmw::Clear,
        2 => Rmw::Xor,
        3 => Rmw::Set,
        4 => Rmw::SignedMax,
        5 => Rmw::SignedMin,
        6 => Rmw::UnsignedMax,
        7 => Rmw::UnsignedMin,
        SWAP => Rmw::Swap,
        _ => Rmw::Compare { expected },
    }
}

/// The size in bytes of the access of `CAS`, `LDADD` and `SWP`: the bits 31
/// to 30.
fn size(record: Record) -> u8 {
    1 << (record.info().value >> 30)
}

/// The width of the register that gets the old value: 64 for an access of
/// 8 bytes, else a W register.
fn register(bytes: u8) -> u16 {
    if bytes == 8 { 64 } else { 32 }
}

/// The old value into `n`, zero-extended.
fn set_old(b: &mut Builder, n: u32, bytes: u8, old: ScalarId) {
    let width = register(bytes);
    let old = b.zero_extend(old, width);
    b.set_x(n, width, old);
}

/// `CAS`, `CASA`, `CASL`, `CASAL` of a byte, a halfword, a word and a
/// doubleword: where the memory holds Rs, it gets Rt. Rs gets what the
/// memory held either way.
pub fn cas(b: &mut Builder, record: Record, f: &BaseCAS) -> Lifted {
    let bytes = size(record);
    let width = u16::from(bytes) * 8;
    let address = b.x_or_sp(f.rn, 64);
    let expected = b.x(f.rs, width);
    let new = b.x(f.rt, width);
    let old = b.atomic(address, bytes, COMPARE, [new, expected]);
    set_old(b, f.rs, bytes, old);
    Lifted::Next
}

/// `CASP` and its ordered forms, of two words or two doublewords (bit 30):
/// one access of both, Rs and Rt at the lower address. Rs and Rt are even
/// (tables/constraints.toml), and register 31 as the second of a pair is
/// the zero register.
pub fn casp(b: &mut Builder, record: Record, f: &BaseCASP) -> Lifted {
    let one: u8 = if record.info().value >> 30 & 1 == 1 {
        8
    } else {
        4
    };
    let width = u16::from(one) * 8;
    let address = b.x_or_sp(f.rn, 64);
    let pair = |b: &mut Builder, n: u32| {
        let low = b.x(n, width);
        let high = b.x(n + 1, width);
        b.concat(high, low, width, width * 2)
    };
    let expected = pair(b, f.rs);
    let new = pair(b, f.rt);
    let old = b.atomic(address, one * 2, COMPARE, [new, expected]);
    let low = b.slice(old, 0, width);
    let high = b.slice(old, width, width);
    b.set_x(f.rs, width, low);
    b.set_x(f.rs + 1, width, high);
    Lifted::Next
}

/// `LDADD`, `LDCLR`, `LDEOR`, `LDSET`, `LDSMAX`, `LDSMIN`, `LDUMAX` and
/// `LDUMIN`, with their ordered forms (and so `STADD` to `STUMIN`, which
/// are these with Rt the zero register): the memory gets the operation of
/// the bits 14 to 12 on what it held and Rs, and Rt gets what it held.
pub fn ldop(b: &mut Builder, record: Record, f: &BaseLDOPregister) -> Lifted {
    let bytes = size(record);
    let op = (record.info().value >> 12 & 7) as u8;
    let address = b.x_or_sp(f.rn, 64);
    let operand = b.x(f.rs, u16::from(bytes) * 8);
    let old = b.atomic(address, bytes, op, [operand, operand]);
    set_old(b, f.rt, bytes, old);
    Lifted::Next
}

/// `SWP` and its ordered forms: the memory gets Rs, and Rt what it held.
pub fn swp(b: &mut Builder, record: Record, f: &BaseSWP) -> Lifted {
    let bytes = size(record);
    let address = b.x_or_sp(f.rn, 64);
    let operand = b.x(f.rs, u16::from(bytes) * 8);
    let old = b.atomic(address, bytes, SWAP, [operand, operand]);
    set_old(b, f.rt, bytes, old);
    Lifted::Next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generated::decode::{FormatClass, RECORDS};

    /// The fixed bits of every record of the four classes say what the
    /// lifters read from them: the size, the operation, and the pair size.
    #[test]
    fn the_fixed_bits_of_each_record_say_what_its_name_says() {
        let mut seen = 0;
        for info in RECORDS.iter() {
            let name = info.name;
            match info.format {
                FormatClass::BaseCAS | FormatClass::BaseLDOPregister | FormatClass::BaseSWP => {
                    let bytes = 1u8 << (info.value >> 30);
                    let suffix = name.chars().last().unwrap();
                    let expected = match suffix {
                        'B' => 1,
                        'H' => 2,
                        'W' => 4,
                        'X' => 8,
                        other => panic!("{name}: {other}"),
                    };
                    assert_eq!(bytes, expected, "{name}");
                    if info.format == FormatClass::BaseLDOPregister {
                        let op = info.value >> 12 & 7;
                        let named = [
                            "LDADD", "LDCLR", "LDEOR", "LDSET", "LDSMAX", "LDSMIN", "LDUMAX",
                            "LDUMIN",
                        ];
                        assert!(name.starts_with(named[op as usize]), "{name}");
                    }
                    seen += 1;
                }
                FormatClass::BaseCASP => {
                    let one = if info.value >> 30 & 1 == 1 { 'X' } else { 'W' };
                    assert!(name.ends_with(one), "{name}");
                    seen += 1;
                }
                _ => {}
            }
        }
        assert_eq!(seen, 168);
    }

    #[test]
    fn the_codes_name_the_operations() {
        assert_eq!(rmw(ADD, 0), Rmw::Add);
        assert_eq!(rmw(SWAP, 0), Rmw::Swap);
        assert_eq!(rmw(COMPARE, 5), Rmw::Compare { expected: 5 });
        // LDCLR clears the bits of the operand, LDSMIN takes the signed least.
        assert_eq!(rmw(1, 0).apply(0xff, 0x0f, 1), Some(0xf0));
        assert_eq!(rmw(5, 0).apply(0x80, 0x01, 1), Some(0x80));
        assert_eq!(rmw(7, 0).apply(0x80, 0x01, 1), Some(0x01));
        assert_eq!(
            rmw(4, 0).apply(0x7fff_ffff, 0x8000_0000, 4),
            Some(0x7fff_ffff)
        );
        assert_eq!(rmw(0, 0).apply(0xffff, 1, 2), Some(0));
        assert_eq!(rmw(COMPARE, 3).apply(4, 9, 8), None);
        assert_eq!(rmw(COMPARE, 4).apply(4, 9, 8), Some(9));
    }
}
