//! Pointer authentication (I16 of phase-aarch64-v8x, card Y13): the eight
//! format classes of the set `PAuth` and the PAC instructions of the hint
//! space. Each computes through the ordered helper `PAUTH`, which reads the
//! keys, SCTLR and TCR from the state of the CPU: a block needs no key for
//! them. A check that fails on a CPU with FPAC (or FPACCOMBINE, for a
//! branch, a return and a load) leaves the block before the instruction
//! with the exception of class 0x1C (`Builder::require_checked`).
//!
//! On a model without the set the hint forms stay NOPs (3d:M2), as on
//! `vmlab-v8.0`, and the other records do not decode.
//!
//! Sources read: as `helpers::pauth`. The operands of each instruction (the
//! register of the pointer, of the modifier, SP or zero) are the encodings
//! of the LLVM tables (S1) and general knowledge of the instructions; the
//! lockstep against QEMU's `max` with `pauth-qarma5=on` settles them (S6).
//! Not read: QEMU's source, Arm's ASL, XML or pseudocode (X1, X2).

use super::branch;
use super::builder::{BranchAuth, Builder, Trap};
use super::{Lifted, system};
use crate::generated::decode::{
    AuthBranchTwoOperands, AuthOneOperand, BaseAuthLoad, ClearAuth, Features, Record,
    SignAuthOneData, SignAuthTwoOperand, SignAuthZero,
};
use crate::helpers::pauth::{Key, Operation, PAUTH, argument};
use vmlab_hv_tcg_ir::native::{Binary, ScalarId};

/// The format classes of the set, for the tests and the lockstep group
/// `pauth`.
pub const PAUTH_FORMATS: [crate::FormatClass; 8] = {
    use crate::FormatClass::*;
    [
        SignAuthOneData,
        SignAuthZero,
        ClearAuth,
        SignAuthTwoOperand,
        AuthBranchTwoOperands,
        AuthOneOperand,
        AuthReturn,
        BaseAuthLoad,
    ]
};

/// `operation` with `key` on `pointer` and `modifier`. A check that the
/// model faults on leaves the block with its exception.
fn run(
    b: &mut Builder,
    operation: Operation,
    key: Key,
    pointer: ScalarId,
    modifier: ScalarId,
) -> ScalarId {
    let op = b.imm(64, argument(operation, key));
    let (value, checked) = b.call_ordered_pair(64, &PAUTH, &[op, pointer, modifier]);
    if matches!(operation, Operation::Auth | Operation::Combined) {
        b.require_checked(checked, key.iss());
    }
    value
}

/// The key of a record from the bits of its encoding: bit 10 B, bit 11 a
/// data key, for `PAC*`, `AUT*` and their zero forms.
fn key_of_data_processing(word: u32) -> Key {
    match (word >> 10) & 3 {
        0 => Key::Ia,
        1 => Key::Ib,
        2 => Key::Da,
        _ => Key::Db,
    }
}

/// `PACIA`, `PACIB`, `PACDA`, `PACDB`, `AUTIA`, `AUTIB`, `AUTDA`, `AUTDB`:
/// `Xd` signed or checked with `Xn|SP` as the modifier.
pub fn one_data(b: &mut Builder, record: Record, f: &SignAuthOneData) -> Lifted {
    let word = record.info().value;
    let operation = if word & (1 << 12) != 0 {
        Operation::Auth
    } else {
        Operation::Add
    };
    let pointer = b.x(f.rd, 64);
    let modifier = b.x_or_sp(f.rn, 64);
    let value = run(
        b,
        operation,
        key_of_data_processing(word),
        pointer,
        modifier,
    );
    b.set_x(f.rd, 64, value);
    Lifted::Next
}

/// `PACIZA` to `AUTDZB`: the modifier is zero.
pub fn zero(b: &mut Builder, record: Record, f: &SignAuthZero) -> Lifted {
    let word = record.info().value;
    let operation = if word & (1 << 12) != 0 {
        Operation::Auth
    } else {
        Operation::Add
    };
    let pointer = b.x(f.rd, 64);
    let modifier = b.imm(64, 0);
    let value = run(
        b,
        operation,
        key_of_data_processing(word),
        pointer,
        modifier,
    );
    b.set_x(f.rd, 64, value);
    Lifted::Next
}

/// `XPACI` and `XPACD`.
pub fn clear(b: &mut Builder, record: Record, f: &ClearAuth) -> Lifted {
    let key = if record == Record::XPACD {
        Key::Da
    } else {
        Key::Ia
    };
    let pointer = b.x(f.rd, 64);
    let zero = b.imm(64, 0);
    let value = run(b, Operation::Strip, key, pointer, zero);
    b.set_x(f.rd, 64, value);
    Lifted::Next
}

/// `PACGA Xd, Xn, Xm|SP`: the generic code in the top 32 bits.
pub fn generic(b: &mut Builder, _record: Record, f: &SignAuthTwoOperand) -> Lifted {
    let data = b.x(f.rn, 64);
    let modifier = b.x_or_sp(f.rm, 64);
    let value = run(b, Operation::Generic, Key::Ga, data, modifier);
    b.set_x(f.rd, 64, value);
    Lifted::Next
}

/// Key B for the bit 10 of a branch or a return, else key A.
fn instruction_key(record: Record) -> Key {
    if record.info().value & (1 << 10) != 0 {
        Key::Ib
    } else {
        Key::Ia
    }
}

/// `BRAA`, `BRAB`, `BLRAA`, `BLRAB`: to `Xn` checked with `Xm|SP`.
pub fn branch_two(b: &mut Builder, record: Record, f: &AuthBranchTwoOperands) -> Lifted {
    let link = matches!(record, Record::BLRAA | Record::BLRAB);
    if b.bti() {
        return to_loop(b, record, f.rn, link, Some(f.rm as u8));
    }
    let pointer = b.x(f.rn, 64);
    let modifier = b.x_or_sp(f.rm, 64);
    let target = run(
        b,
        Operation::Combined,
        instruction_key(record),
        pointer,
        modifier,
    );
    branch::to_register(b, target, link)
}

/// `BRAAZ`, `BRABZ`, `BLRAAZ`, `BLRABZ`: the modifier is zero.
pub fn branch_one(b: &mut Builder, record: Record, f: &AuthOneOperand) -> Lifted {
    let link = matches!(record, Record::BLRAAZ | Record::BLRABZ);
    if b.bti() {
        return to_loop(b, record, f.rn, link, None);
    }
    let pointer = b.x(f.rn, 64);
    let modifier = b.imm(64, 0);
    let target = run(
        b,
        Operation::Combined,
        instruction_key(record),
        pointer,
        modifier,
    );
    branch::to_register(b, target, link)
}

/// A branch of pointer authentication on a model with BTI too (N16): like
/// `BR` and `BLR` it sets PSTATE.BTYPE, so the loop runs it, and checks
/// the target before it sets BTYPE (`Trap::BranchRegister`). `RETAA` and
/// `RETAB` set no BTYPE and stay in the block.
fn to_loop(b: &mut Builder, record: Record, rn: u32, link: bool, modifier: Option<u8>) -> Lifted {
    b.trap(Trap::BranchRegister {
        rn: rn as u8,
        link,
        auth: Some(BranchAuth {
            key_b: instruction_key(record) == Key::Ib,
            modifier,
        }),
    });
    Lifted::Branch
}

/// `RETAA` and `RETAB`: to X30 checked with SP. `ERETAA` and `ERETAB`
/// check ELR of the level with SP, which the loop does (`Trap::EretAuth`).
pub fn return_auth(b: &mut Builder, record: Record) -> Lifted {
    let key_b = record.info().value & (1 << 10) != 0;
    match record {
        Record::RETAA | Record::RETAB => {
            let pointer = b.x(30, 64);
            let sp = b.x_or_sp(31, 64);
            let key = if key_b { Key::Ib } else { Key::Ia };
            let target = run(b, Operation::Combined, key, pointer, sp);
            branch::to_register(b, target, false)
        }
        Record::ERETAA | Record::ERETAB => system::trap(b, Trap::EretAuth { key_b }),
        _ => Lifted::Unsupported,
    }
}

/// `LDRAA` and `LDRAB`: a load of 64 bits from `Xn|SP` checked with the
/// data key and a zero modifier, plus a signed offset of ten bits in units
/// of eight bytes; the `writeback` records write the address back.
pub fn load(b: &mut Builder, record: Record, f: &BaseAuthLoad) -> Lifted {
    let key = if matches!(record, Record::LDRABindexed | Record::LDRABwriteback) {
        Key::Db
    } else {
        Key::Da
    };
    let writeback = matches!(record, Record::LDRAAwriteback | Record::LDRABwriteback);
    let base = b.x_or_sp(f.rn, 64);
    let zero = b.imm(64, 0);
    let pointer = run(b, Operation::Combined, key, base, zero);
    // S:imm9, signed, in units of eight bytes.
    let offset = ((u64::from(f.offset & 0x3ff) << 54) as i64 >> 54) * 8;
    let offset = b.imm(64, offset as u64);
    let address = b.binary(64, Binary::Add, pointer, offset);
    let value = b.load(address, 8);
    b.set_x(f.rt, 64, value);
    if writeback {
        b.set_x_or_sp(f.rn, 64, address);
    }
    Lifted::Next
}

/// The PAC instructions of the hint space, on a model with the set: the
/// pointer X17 with the modifier X16 (`1716`), or X30 with SP or zero, or
/// `XPACLRI`. `None`: another record of `SystemNoOperands`.
pub fn hint(b: &mut Builder, record: Record) -> Option<Lifted> {
    if !b.features().contains(Features::SET_PAUTH) {
        return None;
    }
    use Record::*;
    let (operation, key, pointer, modifier) = match record {
        PACIA1716 => (Operation::Add, Key::Ia, 17, Some(16)),
        PACIB1716 => (Operation::Add, Key::Ib, 17, Some(16)),
        AUTIA1716 => (Operation::Auth, Key::Ia, 17, Some(16)),
        AUTIB1716 => (Operation::Auth, Key::Ib, 17, Some(16)),
        PACIAZ => (Operation::Add, Key::Ia, 30, None),
        PACIBZ => (Operation::Add, Key::Ib, 30, None),
        AUTIAZ => (Operation::Auth, Key::Ia, 30, None),
        AUTIBZ => (Operation::Auth, Key::Ib, 30, None),
        PACIASP => (Operation::Add, Key::Ia, 30, Some(31)),
        PACIBSP => (Operation::Add, Key::Ib, 30, Some(31)),
        AUTIASP => (Operation::Auth, Key::Ia, 30, Some(31)),
        AUTIBSP => (Operation::Auth, Key::Ib, 30, Some(31)),
        XPACLRI => (Operation::Strip, Key::Ia, 30, None),
        _ => return None,
    };
    let value = b.x(pointer, 64);
    let modifier = match modifier {
        Some(31) => b.x_or_sp(31, 64),
        Some(n) => b.x(n, 64),
        None => b.imm(64, 0),
    };
    let result = run(b, operation, key, value, modifier);
    b.set_x(pointer, 64, result);
    Some(Lifted::Next)
}
