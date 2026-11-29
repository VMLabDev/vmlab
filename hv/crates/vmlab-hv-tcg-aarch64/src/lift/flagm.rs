//! The flag manipulation of Armv8.4 and v8.5 (L3 of phase-aarch64-v8x):
//! `CFINV`, `RMIF`, `SETF8` and `SETF16` of FlagM, `AXFLAG` and `XAFLAG` of
//! FlagM2. Each reads N, Z, C and V as four bits and writes the four bits
//! themselves back, the explicit kind of the lazy flag record (card #1142).
//! Pure IR: no helper and no trap.
//!
//! Sources read: S1, the LLVM tables, for the records and their fields. The
//! meaning of each instruction is general knowledge of the architecture's
//! public instruction descriptions (3d:Q1), and the lockstep against QEMU's
//! `max` (T2) is its proof. Not read: QEMU's source, Arm's ASL or
//! pseudocode (3d:X1, X2).

use super::{Builder, Flags, Lifted};
use crate::generated::decode::{BaseFlagManipulation, FlagRotate, Record};
use vmlab_hv_tcg_ir::native::Binary;

/// The positions of the flags in the four bits of NZCV.
const N: u64 = 8;
const Z: u64 = 4;
const C: u64 = 2;
const V: u64 = 1;

/// `CFINV`: C becomes NOT C.
pub fn cfinv(b: &mut Builder) -> Lifted {
    let nzcv = b.nzcv();
    let c = b.imm(4, C);
    let flags = b.binary(4, Binary::Xor, nzcv, c);
    b.set_flags(Flags::Explicit(flags));
    Lifted::Next
}

/// `RMIF Xn, #shift, #mask`: Xn rotated right by `shift` gives, in its low
/// four bits, the flags that `mask` names. The others stay.
pub fn rmif(b: &mut Builder, _record: Record, f: &FlagRotate) -> Lifted {
    let mask = u64::from(f.mask & 15);
    let value = b.x(f.rn, 64);
    let rotated = b.ror(64, value, f.imm & 63);
    let low = b.low(rotated, 4);
    let nzcv = b.nzcv();
    let keep = b.imm(4, !mask & 15);
    let take = b.imm(4, mask);
    let kept = b.binary(4, Binary::And, nzcv, keep);
    let taken = b.binary(4, Binary::And, low, take);
    let flags = b.binary(4, Binary::Or, kept, taken);
    b.set_flags(Flags::Explicit(flags));
    Lifted::Next
}

/// `SETF8 Wn` and `SETF16 Wn`: N is the top bit of the low byte or
/// halfword, Z says that it is zero, V is the bit above it XOR its top bit,
/// and C stays.
pub fn setf(b: &mut Builder, record: Record, f: &BaseFlagManipulation) -> Lifted {
    let width: u16 = if record == Record::SETF16 { 16 } else { 8 };
    let value = b.x(f.rn, 32);
    let n = b.bit(value, width - 1);
    let part = b.low(value, width);
    let zero = b.is_zero(width, part);
    let z = b.to_bit(zero);
    let shifted = b.lsr(32, value, 1);
    let differ = b.binary(32, Binary::Xor, value, shifted);
    let v = b.bit(differ, width - 1);
    let nzcv = b.nzcv();
    let c = b.bit(nzcv, 1);
    let nz = b.concat(n, z, 1, 2);
    let cv = b.concat(c, v, 1, 2);
    let flags = b.concat(nz, cv, 2, 4);
    b.set_flags(Flags::Explicit(flags));
    Lifted::Next
}

/// `AXFLAG`: the flags of an Arm floating-point compare into the external
/// format. Z becomes Z OR V, C becomes C AND NOT V, N and V clear.
pub fn axflag(b: &mut Builder) -> Lifted {
    let nzcv = b.nzcv();
    // V moved up to Z, and to C.
    let v_at_z = b.shl(4, nzcv, 2);
    let v_at_c = b.shl(4, nzcv, 1);
    let z_or_v = b.binary(4, Binary::Or, nzcv, v_at_z);
    let not_v = b.not(4, v_at_c);
    let c_and_not_v = b.binary(4, Binary::And, nzcv, not_v);
    let z_mask = b.imm(4, Z);
    let c_mask = b.imm(4, C);
    let z = b.binary(4, Binary::And, z_or_v, z_mask);
    let c = b.binary(4, Binary::And, c_and_not_v, c_mask);
    let flags = b.binary(4, Binary::Or, z, c);
    b.set_flags(Flags::Explicit(flags));
    Lifted::Next
}

/// `XAFLAG`: the external format back into the flags of an Arm compare.
/// N becomes NOT C AND NOT Z, Z becomes Z AND C, C becomes C OR Z, and V
/// becomes NOT C AND Z, each from the flags before.
pub fn xaflag(b: &mut Builder) -> Lifted {
    let nzcv = b.nzcv();
    let up1 = b.shl(4, nzcv, 1); // C at Z, Z at N
    let up2 = b.shl(4, nzcv, 2); // C at N
    let down1 = b.lsr(4, nzcv, 1); // Z at C, C at V
    let down2 = b.lsr(4, nzcv, 2); // Z at V
    // N: NOT (C OR Z), in the place of N.
    let c_or_z_at_n = b.binary(4, Binary::Or, up1, up2);
    let n = b.not(4, c_or_z_at_n);
    // Z: Z AND C, in the place of Z.
    let z = b.binary(4, Binary::And, nzcv, up1);
    // C: C OR Z, in the place of C.
    let c = b.binary(4, Binary::Or, nzcv, down1);
    // V: NOT C AND Z, in the place of V.
    let not_c = b.not(4, down1);
    let v = b.binary(4, Binary::And, not_c, down2);
    let parts = [(n, N), (z, Z), (c, C), (v, V)];
    let mut flags = b.imm(4, 0);
    for (part, bit) in parts {
        let mask = b.imm(4, bit);
        let part = b.binary(4, Binary::And, part, mask);
        flags = b.binary(4, Binary::Or, flags, part);
    }
    b.set_flags(Flags::Explicit(flags));
    Lifted::Next
}
