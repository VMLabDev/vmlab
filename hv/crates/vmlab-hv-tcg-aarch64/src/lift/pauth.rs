//! Pointer authentication (I16 of phase-aarch64-v8x, card Y13): the eight
//! format classes of the set `PAuth` and the PAC instructions of the hint
//! space. Each computes through the ordered helper `PAUTH`, which reads the
//! keys, SCTLR and TCR from the state of the CPU: a block needs no key for
//! them. A check that fails on a CPU with FPAC (or FPACCOMBINE, for a
//! branch, a return and a load) leaves the block before the instruction
//! with the exception of class 0x1C (`Builder::require_checked`).
//!
//! On `apple-m1` the `PAC*` and `AUT*` hint forms sign and check in the
//! scalar operations of the block instead (card 1528, `inline`): a Fedora
//! kernel runs one at the entry and one at the return of nearly every
//! function, and the call of the helper cost a fifth of its boot.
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
use crate::state::slot;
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
    let result = match operation {
        Operation::Add | Operation::Auth if b.inline_pac() => {
            inline(b, operation, key, value, modifier)
        }
        _ => run(b, operation, key, value, modifier),
    };
    b.set_x(pointer, 64, result);
    Some(Lifted::Next)
}

// --- inline (card 1528) ------------------------------------------------------

/// `PAC*` (`Operation::Add`) or `AUT*` (`Operation::Auth`) with the
/// instruction key `key` on `pointer` and `modifier`, in scalar operations
/// of the block and not through `PAUTH`: what a hint form does on a model
/// that `helpers::pauth::inline_instruction_keys` names (FEAT_PAuth
/// without PAuth2 or FPAC, the function `folded_multiply`). The keys and
/// the code field of the half of the pointer come from the register slots
/// that `State::refresh` copies them into (`slot::PAC_IA_LO` on), so the
/// block needs no key for them. A key that SCTLR does not enable has the
/// field zero, and each step below then leaves the pointer as it is. The
/// result is that of `helpers::pauth::Controls::add` and `auth` for that
/// level, which the test of the inline forms checks against the helper.
fn inline(
    b: &mut Builder,
    operation: Operation,
    key: Key,
    pointer: ScalarId,
    modifier: ScalarId,
) -> ScalarId {
    let (lo, hi, field) = match key {
        Key::Ib => (slot::PAC_IB_LO, slot::PAC_IB_HI, slot::PAC_IB_FIELD),
        _ => (slot::PAC_IA_LO, slot::PAC_IA_HI, slot::PAC_IA_FIELD),
    };
    let key_lo = b.read(lo);
    let key_hi = b.read(hi);
    // The field of the half that bit 55 of the pointer names.
    let lower = b.read(field);
    let upper = b.read(field + 1);
    let bit55 = b.bit(pointer, 55);
    let half = b.to_bool(bit55);
    let field = b.select(64, half, upper, lower);
    // Its top bit: 55 with a tag, else 63; zero for a key not enabled.
    let below = b.lsr(64, field, 1);
    let not_below = b.not(64, below);
    let top = b.binary(64, Binary::And, field, not_below);
    let zero = b.imm(64, 0);
    let ones = b.imm(64, u64::MAX);
    let outside = b.not(64, field);
    let kept = b.binary(64, Binary::And, pointer, outside);
    // The pointer with the field the extension of its sign bit: the bit
    // at the top of the field for AddPAC, bit 55 for Auth.
    let sign = match operation {
        Operation::Add => {
            let at_top = b.binary(64, Binary::And, pointer, top);
            let clear = b.is_zero(64, at_top);
            b.bool_not(clear)
        }
        _ => half,
    };
    let extension = b.select(64, sign, field, zero);
    let extended = b.binary(64, Binary::Or, kept, extension);
    let code = folded_multiply(b, extended, modifier, key_hi, key_lo);
    let not_55 = b.imm(64, !(1 << 55));
    let code_bits = b.binary(64, Binary::And, field, not_55);
    match operation {
        Operation::Add => {
            // FEAT_PAuth: a field that is not an extension gets a code
            // that cannot check, its bit below the top flipped.
            let bits = b.binary(64, Binary::And, pointer, field);
            let some = b.is_zero(64, bits);
            let all = b.compare(Binary::Equal, bits, field);
            let below_top = b.lsr(64, top, 1);
            let flip = b.select(64, all, zero, below_top);
            let flip = b.select(64, some, zero, flip);
            let code = b.binary(64, Binary::Xor, code, flip);
            let code = b.binary(64, Binary::And, code, code_bits);
            let select = b.select(64, sign, ones, zero);
            let bit55 = b.imm(64, 1 << 55);
            let select = b.binary(64, Binary::And, select, bit55);
            let result = b.binary(64, Binary::Or, kept, code);
            b.binary(64, Binary::Or, result, select)
        }
        _ => {
            // Checked where the code agrees with the pointer in the bits
            // of the field but bit 55; else the two bits below the top
            // hold the error code, 1 for key A and 2 for key B.
            let differ = b.binary(64, Binary::Xor, code, pointer);
            let differ = b.binary(64, Binary::And, differ, code_bits);
            let checked = b.is_zero(64, differ);
            let one_below = b.lsr(64, top, 1);
            let two_below = b.lsr(64, top, 2);
            let error_bits = b.binary(64, Binary::Or, one_below, two_below);
            let keep = b.not(64, error_bits);
            let failed = b.binary(64, Binary::And, extended, keep);
            let error = if key == Key::Ib { one_below } else { two_below };
            let failed = b.binary(64, Binary::Or, failed, error);
            b.select(64, checked, extended, failed)
        }
    }
}

/// `helpers::pauth::folded_multiply` in scalar operations.
fn folded_multiply(
    b: &mut Builder,
    data: ScalarId,
    modifier: ScalarId,
    key_hi: ScalarId,
    key_lo: ScalarId,
) -> ScalarId {
    use crate::helpers::pauth::FOLDED_MULTIPLY_CONSTANTS as P;
    let xor = |b: &mut Builder, a: ScalarId, c: ScalarId| b.binary(64, Binary::Xor, a, c);
    let xor_imm = |b: &mut Builder, a: ScalarId, value: u64| {
        let value = b.imm(64, value);
        b.binary(64, Binary::Xor, a, value)
    };
    // The 128-bit product folded to 64 bits by XOR.
    let fold = |b: &mut Builder, x: ScalarId, y: ScalarId| {
        let x = b.zero_extend(x, 128);
        let y = b.zero_extend(y, 128);
        let product = b.binary(128, Binary::Mul, x, y);
        let low = b.slice(product, 0, 64);
        let high = b.slice(product, 64, 64);
        b.binary(64, Binary::Xor, low, high)
    };
    let x = xor(b, data, key_lo);
    let y = xor(b, modifier, key_hi);
    let x0 = xor_imm(b, x, P[0]);
    let y1 = xor_imm(b, y, P[1]);
    let a = fold(b, x0, y1);
    let ay = xor(b, a, y);
    let ay2 = xor_imm(b, ay, P[2]);
    let x1 = xor_imm(b, x, P[1]);
    let first = fold(b, ay2, x1);
    let second = xor(b, first, x);
    let left = xor(b, second, key_hi);
    let left = xor_imm(b, left, P[0]);
    let right = xor(b, y, key_lo);
    let right = xor_imm(b, right, P[2]);
    let last = fold(b, left, right);
    xor(b, last, second)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::State;
    use crate::sysreg::{APPLE_M1_ICESTORM, V8_5_PAUTH};
    use vmlab_hv_tcg_ir::native::block::Event;

    /// The helper calls of a block of one hint form lifted for `model`.
    fn calls(model: &'static crate::sysreg::CpuModel, record: Record) -> usize {
        let state = State::reset_as(0x4000_0000, model);
        let mut b = Builder::new(state.context, 0x4000_0000);
        b.set_features(model.features);
        b.set_inline_pac(crate::helpers::pauth::inline_instruction_keys(&state));
        b.begin(0x4000_0000);
        assert_eq!(hint(&mut b, record), Some(Lifted::Next));
        b.finish(0x4000_0004)
            .events
            .iter()
            .filter(|event| matches!(event, Event::Call { .. }))
            .count()
    }

    #[test]
    fn the_hint_forms_call_no_helper_on_apple_m1_and_the_helper_elsewhere() {
        use Record::*;
        for record in [
            PACIASP, PACIBSP, AUTIASP, AUTIBSP, PACIAZ, PACIBZ, AUTIAZ, AUTIBZ, PACIA1716,
            PACIB1716, AUTIA1716, AUTIB1716,
        ] {
            assert_eq!(calls(&APPLE_M1_ICESTORM, record), 0, "{record:?}");
            assert_eq!(calls(&V8_5_PAUTH, record), 1, "{record:?}");
        }
        // `XPACLRI` keeps the helper.
        assert_eq!(calls(&APPLE_M1_ICESTORM, XPACLRI), 1);
    }
}
