//! Pointer authentication (I16 of phase-aarch64-v8x, card Y13): the PAC
//! function that a CPU model picks (3d:A2), the insertion, the check and
//! the removal of a pointer authentication code, and the one ordered helper
//! that every PAC instruction calls.
//!
//! The PAC function of the architecture is QARMA5 with 64-bit blocks and
//! Arm's constants. A CPU of another vendor may have its own (the Apple
//! cores do), so the function is a value of the model and not a constant of
//! the core: `apple-m1` computes `folded_multiply`, a function of ours
//! (phase asahi C4, card Z22).
//!
//! Sources read (3d DESIGN.md "Sources"): gem5 `src/arch/arm/qarma.cc` and
//! `src/arch/arm/pauth_helpers.cc` (S2, BSD-3-Clause, copyright Arm Limited
//! and Metempsy Technology Consulting; the header of both files checked):
//! the cell operations and the rounds of QARMA5, the bits of the code field
//! and the check of FEAT_PAuth. gem5 has no FEAT_PAuth2, FPAC or
//! FPACCOMBINE: what this file does for them (the code XORed into the
//! field, the check of the extension, the exception) is from the published
//! descriptions of those features as general knowledge, and S6, the
//! lockstep against QEMU's `max` with `pauth-qarma5=on`, settles it. The
//! QARMA paper (Avanzi, ToSC 2017) for the structure of the cipher. Not
//! read: QEMU's source, Arm's ASL, XML or pseudocode (X1, X2).

use crate::state::State;
use crate::sysreg::{self, reg};
use vmlab_hv_tcg_ir::native::{Effects, Helper, HelperFn};
use vmlab_hv_tcg_jit::{RegisterFn, Words};

/// The PAC function of a CPU model (3d:A2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacFunction {
    /// QARMA5 with 64-bit blocks, the architected algorithm (APA, GPA).
    Qarma5,
    /// vmlab's own function, [`folded_multiply`], which `apple-m1` has in
    /// place of Apple's IMPLEMENTATION DEFINED one (phase asahi C4, X1;
    /// card Z22, F3).
    FoldedMultiply,
}

impl PacFunction {
    /// The code of `data` under `modifier` and the key whose high half is
    /// `key_hi` and low half `key_lo`.
    pub fn compute(self, data: u64, modifier: u64, key_hi: u64, key_lo: u64) -> u64 {
        match self {
            Self::Qarma5 => qarma5(data, modifier, key_hi, key_lo),
            Self::FoldedMultiply => folded_multiply(data, modifier, key_hi, key_lo),
        }
    }
}

/// The three constants of [`folded_multiply`].
const FOLDED_MULTIPLY_CONSTANTS: [u64; 3] = [
    0xa076_1d64_78bd_642f,
    0xe703_7ed1_a0b4_28db,
    0x8ebc_6af0_9c88_c6e3,
];

/// The PAC function of `apple-m1` (phase asahi C4, card Z22, F3): three
/// 64-by-64-bit multiplications whose 128-bit products are folded to 64
/// bits by XOR, over the pointer and the modifier mixed with both halves of
/// the key. The algorithm of the real chip is Apple's and not documented
/// (X1). A guest cannot tell which function the CPU computes, since it makes
/// and checks its codes on the same CPU, so the model has a function of
/// ours, chosen for its cost: a Fedora kernel signs and checks the return
/// address of nearly every function, and QARMA5 in software made its boot
/// to agent ready twice as long (Z22-REPORT.md, F3). Each step XORs its
/// input back in, so no value of the modifier or the key makes the code
/// independent of the pointer. It is keyed but it is not a cipher: an
/// attacker in the guest who collects signed pointers faces a weaker
/// function than QARMA5. Ours entirely; the constants are odd numbers with
/// mixed bits and no other meaning.
pub fn folded_multiply(data: u64, modifier: u64, key_hi: u64, key_lo: u64) -> u64 {
    let [p0, p1, p2] = FOLDED_MULTIPLY_CONSTANTS;
    let fold = |a: u64, b: u64| {
        let product = u128::from(a) * u128::from(b);
        product as u64 ^ (product >> 64) as u64
    };
    let x = data ^ key_lo;
    let y = modifier ^ key_hi;
    let a = fold(x ^ p0, y ^ p1);
    let b = fold(a ^ y ^ p2, x ^ p1) ^ x;
    fold(b ^ key_hi ^ p0, y ^ key_lo ^ p2) ^ b
}

/// What the ID field of the model says beyond FEAT_PAuth
/// (ID_AA64ISAR1_EL1.APA, or API).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    /// FEAT_PAuth2: the code is XORed into the field of the pointer, and a
    /// failed check leaves the XOR in place of an error code.
    pub pauth2: bool,
    /// FEAT_FPAC: a failed check of an `AUT*` instruction takes the
    /// exception of class 0x1C.
    pub fpac: bool,
    /// FEAT_FPACCOMBINE: also a failed check of a branch, a return or a
    /// load that authenticates.
    pub combine: bool,
}

impl Level {
    /// The level of the value of APA.
    pub fn of(apa: u64) -> Self {
        Self {
            pauth2: apa >= 3,
            fpac: apa >= 4,
            combine: apa >= 5,
        }
    }
}

// --- QARMA5 ------------------------------------------------------------------

/// The cell `i` of the result is the cell `from[i]` of `value`.
#[inline(always)]
fn permute(value: u64, from: &[u32; 16]) -> u64 {
    let mut result = 0;
    let mut i = 0;
    while i < 16 {
        result |= ((value >> (4 * from[i])) & 15) << (4 * i);
        i += 1;
    }
    result
}

const SHUFFLE: [u32; 16] = [13, 6, 11, 0, 7, 12, 1, 10, 8, 3, 14, 5, 2, 9, 4, 15];
const UNSHUFFLE: [u32; 16] = [3, 6, 12, 9, 14, 11, 1, 4, 8, 13, 7, 2, 5, 0, 10, 15];
/// The S-box of the PRINCE family that QARMA uses, and its inverse.
const SBOX: [u8; 16] = [
    0xb, 0x6, 0x8, 0xf, 0xc, 0x0, 0x9, 0xe, 0x3, 0x7, 0x4, 0x5, 0xd, 0x2, 0x1, 0xa,
];
const SBOX_INVERSE: [u8; 16] = [
    0x5, 0xe, 0xd, 0x8, 0xa, 0xb, 0x1, 0x9, 0x2, 0x6, 0xf, 0x0, 0x4, 0xc, 0x7, 0x3,
];

/// A box on two cells at once: the byte `b` of a word goes through it.
const fn byte_table(table: &[u8; 16]) -> [u8; 256] {
    let mut bytes = [0u8; 256];
    let mut b = 0;
    while b < 256 {
        bytes[b] = table[b & 15] | table[b >> 4] << 4;
        b += 1;
    }
    bytes
}
const SBOX_BYTES: [u8; 256] = byte_table(&SBOX);
const SBOX_INVERSE_BYTES: [u8; 256] = byte_table(&SBOX_INVERSE);

#[inline(always)]
fn substitute(value: u64, table: &[u8; 256]) -> u64 {
    u64::from_le_bytes(value.to_le_bytes().map(|byte| table[usize::from(byte)]))
}

/// Every cell of `value` rotated left by one or two bits.
#[inline(always)]
fn rotate_cells_1(value: u64) -> u64 {
    (value << 1) & 0xeeee_eeee_eeee_eeee | (value >> 3) & 0x1111_1111_1111_1111
}

#[inline(always)]
fn rotate_cells_2(value: u64) -> u64 {
    (value << 2) & 0xcccc_cccc_cccc_cccc | (value >> 2) & 0x3333_3333_3333_3333
}

/// The multiplication of the state by the involutory matrix of QARMA: the
/// cells `i`, `i + 4`, `i + 8` and `i + 12` are a column, so each group of
/// 16 bits is a row of four cells.
#[inline(always)]
fn mix(value: u64) -> u64 {
    let row = |n: u32| (value >> (16 * n)) & 0xffff;
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let o3 = rotate_cells_1(r2) ^ rotate_cells_2(r1) ^ rotate_cells_1(r0);
    let o2 = rotate_cells_1(r3) ^ rotate_cells_1(r1) ^ rotate_cells_2(r0);
    let o1 = rotate_cells_2(r3) ^ rotate_cells_1(r2) ^ rotate_cells_1(r0);
    let o0 = rotate_cells_1(r3) ^ rotate_cells_2(r2) ^ rotate_cells_1(r1);
    (o0 & 0xffff) | (o1 & 0xffff) << 16 | (o2 & 0xffff) << 32 | (o3 & 0xffff) << 48
}

/// The LFSR of the tweak on the cells of `mask`, and its inverse.
#[inline(always)]
fn tweak_cells(value: u64, mask: u64) -> u64 {
    let low = 0x1111_1111_1111_1111 & mask;
    let lfsr = (value >> 1) & 0x7777_7777_7777_7777 | ((value ^ value >> 1) & low) << 3;
    value & !mask | lfsr & mask
}

#[inline(always)]
fn tweak_cells_inverse(value: u64, mask: u64) -> u64 {
    let low = 0x1111_1111_1111_1111 & mask;
    let lfsr = (value << 1) & 0xeeee_eeee_eeee_eeee | (value ^ value >> 3) & low;
    value & !mask | lfsr & mask
}

/// The cells of the tweak that the LFSR steps after the permutation of a
/// forward round (the cells 2, 4, 7, 11, 12, 14 and 15 of its result), and
/// after the permutation back (the cells 0, 6, 8, 9, 10, 11 and 15).
const TWEAK_FORWARD: [u32; 16] = [4, 5, 6, 7, 11, 2, 3, 8, 12, 13, 14, 15, 0, 1, 10, 9];
const TWEAK_FORWARD_LFSR: u64 = cell_mask(&[2, 4, 7, 11, 12, 14, 15]);
const TWEAK_BACKWARD: [u32; 16] = [12, 13, 5, 6, 0, 1, 2, 3, 7, 15, 14, 4, 8, 9, 10, 11];
const TWEAK_BACKWARD_LFSR: u64 = cell_mask(&[0, 6, 8, 9, 10, 11, 15]);

const fn cell_mask(cells: &[u32]) -> u64 {
    let mut mask = 0;
    let mut i = 0;
    while i < cells.len() {
        mask |= 15 << (4 * cells[i]);
        i += 1;
    }
    mask
}

#[inline(always)]
fn tweak_forward(value: u64) -> u64 {
    tweak_cells(permute(value, &TWEAK_FORWARD), TWEAK_FORWARD_LFSR)
}

#[inline(always)]
fn tweak_backward(value: u64) -> u64 {
    tweak_cells_inverse(permute(value, &TWEAK_BACKWARD), TWEAK_BACKWARD_LFSR)
}

/// The round constants: the digits of pi, as in PRINCE and QARMA.
const ROUND: [u64; 5] = [
    0,
    0x1319_8a2e_0370_7344,
    0xa409_3822_299f_31d0,
    0x082e_fa98_ec4e_6c89,
    0x4528_21e6_38d0_1377,
];
const ALPHA: u64 = 0xc0ac_29b7_c97c_50dd;

/// QARMA5-64 of `data` under the tweak `modifier`, with the key `key_hi`
/// (w0, the whitening key) and `key_lo` (k0, the core key). Each step works
/// on the whole block; `tests::reference` is the same cipher cell by cell.
pub fn qarma5(data: u64, modifier: u64, key_hi: u64, key_lo: u64) -> u64 {
    let w0 = key_hi;
    let k0 = key_lo;
    // w1 = w0 rotated right by one, with the bit 63 of w0 XORed into the
    // lowest bit: w0<0>:w0<63:2>:(w0<63> XOR w0<1>).
    let w1 = (w0 & 1) << 63 | (w0 & !3) >> 1 | ((w0 >> 63) ^ (w0 >> 1)) & 1;
    let mut tweak = modifier;
    let mut state = data ^ w0;
    for (i, constant) in ROUND.iter().enumerate() {
        state ^= k0 ^ tweak ^ constant;
        if i > 0 {
            state = mix(permute(state, &SHUFFLE));
        }
        state = substitute(state, &SBOX_BYTES);
        tweak = tweak_forward(tweak);
    }
    state ^= w1 ^ tweak;
    // The reflector.
    state = mix(permute(state, &SHUFFLE));
    state = substitute(state, &SBOX_BYTES);
    state = mix(permute(state, &SHUFFLE));
    state ^= k0;
    state = permute(state, &UNSHUFFLE);
    state = mix(substitute(state, &SBOX_INVERSE_BYTES));
    state = permute(state, &UNSHUFFLE);
    state ^= w0 ^ tweak;
    for i in 0..5 {
        state = substitute(state, &SBOX_INVERSE_BYTES);
        if i < 4 {
            state = permute(mix(state), &UNSHUFFLE);
        }
        tweak = tweak_backward(tweak);
        state ^= k0 ^ tweak ^ ROUND[4 - i] ^ ALPHA;
    }
    state ^ w1
}

// --- the pointer -------------------------------------------------------------

/// The five keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Key {
    Ia = 0,
    Ib = 1,
    Da = 2,
    Db = 3,
    Ga = 4,
}

impl Key {
    const ALL: [Self; 5] = [Self::Ia, Self::Ib, Self::Da, Self::Db, Self::Ga];

    /// A key of data addresses: TCR.TBID does not apply.
    pub fn data(self) -> bool {
        matches!(self, Self::Da | Self::Db)
    }

    /// Key B of its pair.
    pub fn b(self) -> bool {
        matches!(self, Self::Ib | Self::Db)
    }

    /// The bit of SCTLR that enables the key: EnIA, EnIB, EnDA and EnDB.
    /// The generic key has none.
    fn enable(self) -> Option<u32> {
        match self {
            Self::Ia => Some(31),
            Self::Ib => Some(30),
            Self::Da => Some(27),
            Self::Db => Some(13),
            Self::Ga => None,
        }
    }

    /// The rows of its low and its high half.
    fn rows(self) -> (usize, usize) {
        KEY_ROWS[self as usize]
    }

    /// The ISS of the exception of a failed check (FPAC): bit 1 for a data
    /// key, bit 0 for key B.
    pub fn iss(self) -> u8 {
        u8::from(self.data()) << 1 | u8::from(self.b())
    }
}

/// The rows of the low and the high half of each key, in the order of
/// `Key`.
const KEY_ROWS: [(usize, usize); 5] = [
    (
        sysreg::index("APIAKeyLo_EL1"),
        sysreg::index("APIAKeyHi_EL1"),
    ),
    (
        sysreg::index("APIBKeyLo_EL1"),
        sysreg::index("APIBKeyHi_EL1"),
    ),
    (
        sysreg::index("APDAKeyLo_EL1"),
        sysreg::index("APDAKeyHi_EL1"),
    ),
    (
        sysreg::index("APDBKeyLo_EL1"),
        sysreg::index("APDBKeyHi_EL1"),
    ),
    (
        sysreg::index("APGAKeyLo_EL1"),
        sysreg::index("APGAKeyHi_EL1"),
    ),
];
const ISAR1: usize = sysreg::index("ID_AA64ISAR1_EL1");

/// The controls that a pointer is signed and checked under: the TCR of the
/// regime, for the size of the code field and the top byte.
#[derive(Clone, Copy, Debug)]
pub struct Controls {
    pub tcr: u64,
    pub level: Level,
    pub function: PacFunction,
}

impl Controls {
    /// Whether the top byte of `pointer` is a tag for a key of data or of
    /// instruction addresses: TCR.TBI of its half, without TBID for an
    /// instruction address.
    fn tbi(&self, pointer: u64, data: bool) -> bool {
        let half = u32::from(pointer & 1 << 55 != 0);
        let tbi = self.tcr >> (37 + half) & 1 != 0;
        let tbid = self.tcr >> (51 + half) & 1 != 0;
        tbi && (data || !tbid)
    }

    /// The lowest bit of the code field in the half `upper`: the input size
    /// of the half, TCR.TxSZ in the range that this CPU translates (16 to
    /// 39: no FEAT_TTST and no FEAT_LVA).
    fn bottom(&self, upper: bool) -> u32 {
        let tsz = (self.tcr >> if upper { 16 } else { 0 }) as u32 & 63;
        64 - tsz.clamp(16, 39)
    }

    /// The pointer with the bits `top` to `bottom` the bit `upper`
    /// repeated.
    fn extended(pointer: u64, top: u32, bottom: u32, upper: bool) -> u64 {
        let field = field_mask(top, bottom);
        if upper {
            pointer | field
        } else {
            pointer & !field
        }
    }

    /// `pointer` with its code under `modifier` and the key `key` (hi, lo)
    /// in the field (AddPAC).
    pub fn add(&self, pointer: u64, modifier: u64, key: (u64, u64), data: bool) -> u64 {
        let tbi = self.tbi(pointer, data);
        let top = if tbi { 55 } else { 63 };
        // With a tag in the half of the pointer (by its bit 55) the bit 55
        // is kept, else the bit 63 goes into it, as QEMU's `max` does (the
        // lockstep of card Y13; gem5 looks at the tags of both halves).
        let upper = pointer >> if tbi { 55 } else { 63 } & 1 != 0;
        // The size of the half that the bit 55 selects, as QEMU's `max`
        // takes it (the lockstep of card Y13).
        let bottom = self.bottom(pointer & 1 << 55 != 0);
        let extended = Self::extended(pointer, top, bottom, upper);
        let mut code = self.function.compute(extended, modifier, key.0, key.1);
        let low = pointer & ((1 << bottom) - 1);
        let middle = field_mask(54, bottom);
        let select = u64::from(upper) << 55;
        if self.level.pauth2 {
            let mixed = pointer ^ code;
            let high = (if tbi { pointer } else { mixed }) & 0xff << 56;
            return high | select | (mixed & middle) | low;
        }
        // FEAT_PAuth: a pointer whose field is not an extension gets a code
        // that cannot check.
        let field = (pointer & field_mask(top, bottom)) >> bottom;
        if field != 0 && field != field_mask(top - bottom, 0) {
            code ^= 1 << (top - 1);
        }
        let high = (if tbi { pointer } else { code }) & 0xff << 56;
        high | select | (code & middle) | low
    }

    /// `pointer` checked against its code under `modifier` and `key`
    /// (Auth): the pointer without the code, and whether it checked. A
    /// failed check of FEAT_PAuth puts `error` in the two bits below the
    /// top of the field; of FEAT_PAuth2 it leaves the field XORed.
    pub fn auth(
        &self,
        pointer: u64,
        modifier: u64,
        key: (u64, u64),
        data: bool,
        error: u64,
    ) -> (u64, bool) {
        let tbi = self.tbi(pointer, data);
        let upper = pointer & 1 << 55 != 0;
        let bottom = self.bottom(upper);
        let top = if tbi { 55 } else { 63 };
        let original = Self::extended(pointer, top, bottom, upper);
        let code = self.function.compute(original, modifier, key.0, key.1);
        let middle = field_mask(54, bottom);
        if self.level.pauth2 {
            let mixed = pointer ^ code;
            let mut result = pointer & !middle | mixed & middle;
            if !tbi {
                result = result & !(0xff << 56) | mixed & 0xff << 56;
            }
            let checked = Self::extended(result, top, bottom, upper) == result;
            return (result, checked);
        }
        let checked = code & middle == pointer & middle && (tbi || code >> 56 == pointer >> 56);
        if checked {
            return (original, true);
        }
        let at = if tbi { 53 } else { 61 };
        (original & !(3 << at) | error << at, false)
    }

    /// `pointer` without its code (Strip).
    pub fn strip(&self, pointer: u64, data: bool) -> u64 {
        let tbi = self.tbi(pointer, data);
        let upper = pointer & 1 << 55 != 0;
        let top = if tbi { 55 } else { 63 };
        Self::extended(pointer, top, self.bottom(upper), upper)
    }
}

/// The bits `top` to `bottom`, both included.
fn field_mask(top: u32, bottom: u32) -> u64 {
    (u64::MAX >> (63 - top)) & !((1u64 << bottom) - 1)
}

// --- the helper --------------------------------------------------------------

/// What a PAC instruction does with its pointer: the operation of the
/// helper, in the bits 6 to 4 of its first argument, the key in the bits 2
/// to 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Operation {
    /// `PAC*`: insert the code.
    Add = 0,
    /// `AUT*`: check and remove it.
    Auth = 1,
    /// A branch, a return or a load that authenticates (FPACCOMBINE).
    Combined = 2,
    /// `XPAC*`: remove it unchecked.
    Strip = 3,
    /// `PACGA`: the code in the top 32 bits.
    Generic = 4,
}

/// The first argument of `PAUTH`.
pub fn argument(operation: Operation, key: Key) -> u64 {
    u64::from(operation as u8) << 4 | u64::from(key as u8)
}

/// The controls of the regime of the current level of `state`, `None` on a
/// model without pointer authentication.
pub fn controls(state: &State) -> Option<Controls> {
    let function = state.system.model.pac?;
    // APA, or API on a model that names an IMPLEMENTATION DEFINED
    // algorithm (`apple-m1`, phase asahi C4, card Z22): their values say
    // the same of PAuth2, FPAC and FPACCOMBINE.
    let isar1 = state.system.regs[ISAR1];
    let apa = (isar1 >> 4 & 15).max(isar1 >> 8 & 15);
    let tcr = state.system.regs[if state.host() {
        reg::TCR_EL2
    } else {
        reg::TCR_EL1
    }];
    Some(Controls {
        tcr,
        level: Level::of(apa),
        function,
    })
}

/// EnIA, EnIB, EnDA and EnDB of SCTLR.
const ENABLES: u64 = 1 << 31 | 1 << 30 | 1 << 27 | 1 << 13;
/// EnIA, EnDA and EnDB: the three that are enables of EL0 alone while
/// `State::pac_el0_enables` is set. EnIB is an enable of every level.
const EL0_ENABLES: u64 = 1 << 31 | 1 << 27 | 1 << 13;

/// The four enable bits as the level now has them: those of the SCTLR of
/// its regime, and above EL0 with `State::pac_el0_enables` set EnIA, EnDA
/// and EnDB on beside them (phase macos-m1, card #2836, S27). XNU
/// 6153.141.1 says so for the chips with `APSTS_EL1` (`osfmk/arm64/
/// start.s`, `locore.s`): the kernel clears the three bits for a user
/// address space without them and does not set them again when it enters
/// the kernel, which signs and checks on with the keys A and DB.
pub fn enables(state: &State) -> u64 {
    let sctlr = state.sctlr() & ENABLES;
    if state.pac_el0_enables && state.context.el != 0 {
        sctlr | EL0_ENABLES
    } else {
        sctlr
    }
}

/// Whether `key` is on at the level now. The generic key always is.
pub fn enabled(state: &State, key: Key) -> bool {
    key.enable()
        .is_none_or(|bit| enables(state) >> bit & 1 != 0)
}

/// What the register slots from `slot::PAC_IA_LO` on copy (card 1528, the
/// data keys and the strips since card #2916), in their order: the low and
/// the high half of APIAKey and of APIBKey, then for each of the two keys
/// its code field in the half of the address space with bit 55 clear and in
/// the one with bit 55 set, in the regime of the level now; the same for
/// APDAKey and APDBKey; and the fields that `XPACI` and `XPACD` clear. A
/// field is its bits, from the top (55 where TCR has a tag for the addresses
/// of the key, instruction or data, in the half, else 63) down to the bottom
/// (64 - TxSZ of the half). It is zero where SCTLR does not enable the key,
/// for a strip where it enables none of the four, and all is zero on a model
/// without pointer authentication. An instruction that signs, checks or
/// strips needs nothing else of the state.
pub fn key_copies(state: &State) -> [u64; 20] {
    let Some(controls) = controls(state) else {
        return [0; 20];
    };
    let on = enables(state);
    let field = |data: bool, upper: bool| {
        let top = if controls.tbi(u64::from(upper) << 55, data) {
            55
        } else {
            63
        };
        field_mask(top, controls.bottom(upper))
    };
    let instruction = [field(false, false), field(false, true)];
    let data = [field(true, false), field(true, true)];
    let mut copies = [0; 20];
    for (n, key) in [Key::Ia, Key::Ib, Key::Da, Key::Db].into_iter().enumerate() {
        // Two keys to a group of eight: their halves, then their fields.
        let (group, n) = (n / 2 * 8, n % 2);
        let (lo, hi) = key.rows();
        copies[group + 2 * n] = state.system.regs[lo];
        copies[group + 2 * n + 1] = state.system.regs[hi];
        if key.enable().is_none_or(|bit| on >> bit & 1 != 0) {
            let fields = if key.data() { data } else { instruction };
            copies[group + 4 + 2 * n..][..2].copy_from_slice(&fields);
        }
    }
    if on != 0 {
        copies[16..18].copy_from_slice(&instruction);
        copies[18..].copy_from_slice(&data);
    }
    copies
}

/// Whether a block signs, checks and strips inline (card 1528,
/// `lift::pauth`): the model computes `folded_multiply` and
/// has FEAT_PAuth without PAuth2 or FPAC (`apple-m1`). Its ID registers
/// do not change, so neither does the answer for a CPU.
pub fn inline_keys(state: &State) -> bool {
    controls(state).is_some_and(|controls| {
        controls.function == PacFunction::FoldedMultiply
            && !controls.level.pauth2
            && !controls.level.fpac
    })
}

/// One PAC instruction on `pointer` with `modifier`, as the state of the
/// CPU says: its keys, the enable bit of the key in the SCTLR of the
/// regime, and its TCR. The result and whether a check that the model
/// faults on failed (false: the instruction takes the exception of class
/// 0x1C).
pub fn run(
    state: &State,
    operation: Operation,
    key: Key,
    pointer: u64,
    modifier: u64,
) -> (u64, bool) {
    let Some(controls) = controls(state) else {
        return (pointer, true);
    };
    let (lo, hi) = key.rows();
    let pair = (state.system.regs[hi], state.system.regs[lo]);
    if operation == Operation::Generic {
        let code = controls.function.compute(pointer, modifier, pair.0, pair.1);
        return (code & 0xffff_ffff_0000_0000, true);
    }
    // `XPACI`, `XPACD` and `XPACLRI` leave the pointer as it is while the
    // SCTLR of the regime enables none of the four keys, as QEMU's `max`
    // does (the lockstep of card Y13; we follow QEMU, 3d:P2, U1).
    if operation == Operation::Strip {
        if enables(state) == 0 {
            return (pointer, true);
        }
        return (controls.strip(pointer, key.data()), true);
    }
    // A key that is not on leaves the pointer as it is.
    if !enabled(state, key) {
        return (pointer, true);
    }
    match operation {
        Operation::Add => (controls.add(pointer, modifier, pair, key.data()), true),
        _ => {
            let error = if key.b() { 2 } else { 1 };
            let (result, checked) = controls.auth(pointer, modifier, pair, key.data(), error);
            let faults = if operation == Operation::Combined {
                controls.level.combine
            } else {
                controls.level.fpac
            };
            (result, checked || !faults)
        }
    }
}

fn helper(context: &mut dyn std::any::Any, args: &[u128], results: &mut [u128]) {
    let state = context
        .downcast_ref::<State>()
        .expect("the context of an aarch64 helper is the state");
    let operation = match (args[0] >> 4) & 7 {
        0 => Operation::Add,
        1 => Operation::Auth,
        2 => Operation::Combined,
        3 => Operation::Strip,
        _ => Operation::Generic,
    };
    let key = Key::ALL[(args[0] & 7).min(4) as usize];
    let (value, ok) = run(state, operation, key, args[1] as u64, args[2] as u64);
    results[0] = value.into();
    if let Some(second) = results.get_mut(1) {
        *second = u128::from(ok);
    }
}

/// The helper of every PAC instruction: arguments the operation and key
/// (`argument`), the pointer and the modifier; results the value and 1
/// where no check failed that the model faults on.
pub static PAUTH: Helper = Helper {
    name: "pauth",
    args: 3,
    results: 2,
    effects: Effects::READS_STATE,
    function: HelperFn::Ordered(helper),
};

// --- the pure functions of the inline forms (card 1528, #3133) ---------------

/// `Controls::add` on a model that [`inline_keys`] names, from the pointer,
/// the modifier and four words of the state: the key, and `lower` and `upper` are the code field for a pointer with the
/// bit 55 clear and set, in that order of the arguments. A key that SCTLR does not enable has the field
/// zero, which leaves the pointer as it is.
fn sign([pointer, modifier, key_lo, key_hi, lower, upper]: [u64; 6]) -> u64 {
    let field = if pointer >> 55 & 1 != 0 { upper } else { lower };
    // The top bit of the field: 55 with a tag, else 63. It is extended.
    let top = field & !(field >> 1);
    let sign = pointer & top != 0;
    let kept = pointer & !field;
    let extended = kept | if sign { field } else { 0 };
    let mut code = folded_multiply(extended, modifier, key_hi, key_lo);
    // FEAT_PAuth: a field that is not an extension gets a code that cannot
    // check, its bit below the top flipped.
    let bits = pointer & field;
    if bits != 0 && bits != field {
        code ^= top >> 1;
    }
    let select = u64::from(sign) << 55;
    kept | code & field & !(1 << 55) | select
}

/// `Controls::auth` on such a model, as [`sign`]. A check that fails puts
/// the error code in the two bits below the top of the field: 2 for a key B
/// (`KEY_B`), else 1.
fn check<const KEY_B: bool>(
    [pointer, modifier, key_lo, key_hi, lower, upper]: [u64; 6],
) -> u64 {
    let half = pointer >> 55 & 1 != 0;
    let field = if half { upper } else { lower };
    let extended = pointer & !field | if half { field } else { 0 };
    let code = folded_multiply(extended, modifier, key_hi, key_lo);
    if (code ^ pointer) & field & !(1 << 55) == 0 {
        return extended;
    }
    let top = field & !(field >> 1);
    let (two, one) = (top >> 1, top >> 2);
    extended & !(two | one) | if KEY_B { two } else { one }
}

/// `sign` or `check` by its place in `IN_WORDS`.
#[inline(always)]
fn compute<const PLACE: usize>(words: [u64; 6]) -> u64 {
    match PLACE {
        0 => sign(words),
        1 => check::<false>(words),
        _ => check::<true>(words),
    }
}

/// The function of a helper of `IN_WORDS`, whose arguments are values of 64
/// bits.
fn of_values<const PLACE: usize>(args: &[u128]) -> u128 {
    compute::<PLACE>(std::array::from_fn(|n| args[n] as u64)).into()
}

/// The same with the six words in the argument registers, for compiled code
/// (card #3170).
extern "sysv64" fn in_registers<const PLACE: usize>(
    pointer: u64,
    modifier: u64,
    key_lo: u64,
    key_hi: u64,
    lower: u64,
    upper: u64,
) -> Words {
    Words {
        low: compute::<PLACE>([pointer, modifier, key_lo, key_hi, lower, upper]),
        high: 0,
    }
}

/// The pure helpers in the order of `in_words`: the arguments are those of
/// [`sign`].
static IN_WORDS: [Helper; 3] = [
    in_words_of("pauth-sign", of_values::<0>),
    in_words_of("pauth-check-a", of_values::<1>),
    in_words_of("pauth-check-b", of_values::<2>),
];

/// The functions with their words in registers, as `IN_WORDS`.
static IN_REGISTERS: [RegisterFn; 3] = [in_registers::<0>, in_registers::<1>, in_registers::<2>];

/// The function that compiled code calls for `helper` with its words in
/// registers, when it is one of `IN_WORDS`.
pub fn in_registers_of(helper: &Helper) -> Option<RegisterFn> {
    IN_WORDS
        .iter()
        .position(|one| std::ptr::eq(one, helper))
        .map(|at| IN_REGISTERS[at])
}

const fn in_words_of(name: &'static str, function: fn(&[u128]) -> u128) -> Helper {
    Helper {
        name,
        args: 6,
        results: 1,
        effects: Effects::NONE,
        function: HelperFn::Pure(function),
    }
}

/// The pure helper of `Operation::Add`, or of a check, with `key` on a model
/// that [`inline_keys`] names.
pub fn in_words(operation: Operation, key: Key) -> &'static Helper {
    let index = match operation {
        Operation::Add => 0,
        _ => 1 + usize::from(key.b()),
    };
    &IN_WORDS[index]
}

#[cfg(test)]
mod reference {
    //! QARMA5 cell by cell, as the cipher is described: the reference of
    //! the word-wise `qarma5`.

    /// The four-bit cells of a block, cell 0 the lowest bits.
    pub(super) fn cells(value: u64) -> [u8; 16] {
        std::array::from_fn(|i| (value >> (4 * i)) as u8 & 15)
    }

    pub(super) fn block(cells: [u8; 16]) -> u64 {
        cells
            .iter()
            .enumerate()
            .fold(0, |value, (i, cell)| value | u64::from(*cell) << (4 * i))
    }

    /// The cell `i` of the result is the cell `from[i]` of `value`.
    pub(super) fn permute(value: u64, from: &[usize; 16]) -> u64 {
        let input = cells(value);
        block(std::array::from_fn(|i| input[from[i]]))
    }

    const SHUFFLE: [usize; 16] = [13, 6, 11, 0, 7, 12, 1, 10, 8, 3, 14, 5, 2, 9, 4, 15];
    const UNSHUFFLE: [usize; 16] = [3, 6, 12, 9, 14, 11, 1, 4, 8, 13, 7, 2, 5, 0, 10, 15];
    /// The S-box of the PRINCE family that QARMA uses, and its inverse.
    const SBOX: [u8; 16] = [
        0xb, 0x6, 0x8, 0xf, 0xc, 0x0, 0x9, 0xe, 0x3, 0x7, 0x4, 0x5, 0xd, 0x2, 0x1, 0xa,
    ];
    const SBOX_INVERSE: [u8; 16] = [
        0x5, 0xe, 0xd, 0x8, 0xa, 0xb, 0x1, 0x9, 0x2, 0x6, 0xf, 0x0, 0x4, 0xc, 0x7, 0x3,
    ];

    pub(super) fn substitute(value: u64, table: &[u8; 16]) -> u64 {
        block(cells(value).map(|cell| table[usize::from(cell)]))
    }

    pub(super) fn rotate_cell(cell: u8, amount: u32) -> u8 {
        (cell << amount | cell >> (4 - amount)) & 15
    }

    /// The multiplication of the state by the involutory matrix of QARMA, a
    /// column of four cells at a time.
    pub(super) fn mix(value: u64) -> u64 {
        let input = cells(value);
        let mut output = [0u8; 16];
        for i in 0..4 {
            let (b0, b4, b8, b12) = (input[i], input[i + 4], input[i + 8], input[i + 12]);
            output[i + 12] = rotate_cell(b8, 1) ^ rotate_cell(b4, 2) ^ rotate_cell(b0, 1);
            output[i + 8] = rotate_cell(b12, 1) ^ rotate_cell(b4, 1) ^ rotate_cell(b0, 2);
            output[i + 4] = rotate_cell(b12, 2) ^ rotate_cell(b8, 1) ^ rotate_cell(b0, 1);
            output[i] = rotate_cell(b12, 1) ^ rotate_cell(b8, 2) ^ rotate_cell(b4, 1);
        }
        block(output)
    }

    /// The LFSR of a tweak cell, and its inverse.
    pub(super) fn tweak_cell(cell: u8) -> u8 {
        cell >> 1 | ((cell ^ cell >> 1) & 1) << 3
    }

    pub(super) fn tweak_cell_inverse(cell: u8) -> u8 {
        (cell << 1) & 15 | ((cell ^ cell >> 3) & 1)
    }

    /// The update of the tweak between two forward rounds: a permutation of
    /// the cells, and the LFSR on seven of them.
    pub(super) fn tweak_forward(value: u64) -> u64 {
        let c = cells(value);
        let r = tweak_cell;
        block([
            c[4],
            c[5],
            r(c[6]),
            c[7],
            r(c[11]),
            c[2],
            c[3],
            r(c[8]),
            c[12],
            c[13],
            c[14],
            r(c[15]),
            r(c[0]),
            c[1],
            r(c[10]),
            r(c[9]),
        ])
    }

    pub(super) fn tweak_backward(value: u64) -> u64 {
        let c = cells(value);
        let r = tweak_cell_inverse;
        block([
            r(c[12]),
            c[13],
            c[5],
            c[6],
            c[0],
            c[1],
            r(c[2]),
            c[3],
            r(c[7]),
            r(c[15]),
            r(c[14]),
            r(c[4]),
            c[8],
            c[9],
            c[10],
            r(c[11]),
        ])
    }

    /// The round constants: the digits of pi, as in PRINCE and QARMA.
    const ROUND: [u64; 5] = [
        0,
        0x1319_8a2e_0370_7344,
        0xa409_3822_299f_31d0,
        0x082e_fa98_ec4e_6c89,
        0x4528_21e6_38d0_1377,
    ];
    const ALPHA: u64 = 0xc0ac_29b7_c97c_50dd;

    /// QARMA5-64 of `data` under the tweak `modifier`, with the key `key_hi`
    /// (w0, the whitening key) and `key_lo` (k0, the core key).
    pub fn qarma5(data: u64, modifier: u64, key_hi: u64, key_lo: u64) -> u64 {
        let w0 = key_hi;
        let k0 = key_lo;
        // w1 = w0 rotated right by one, with the bit 63 of w0 XORed into the
        // lowest bit: w0<0>:w0<63:2>:(w0<63> XOR w0<1>).
        let w1 = (w0 & 1) << 63 | (w0 & !3) >> 1 | ((w0 >> 63) ^ (w0 >> 1)) & 1;
        let mut tweak = modifier;
        let mut state = data ^ w0;
        for (i, constant) in ROUND.iter().enumerate() {
            state ^= k0 ^ tweak ^ constant;
            if i > 0 {
                state = mix(permute(state, &SHUFFLE));
            }
            state = substitute(state, &SBOX);
            tweak = tweak_forward(tweak);
        }
        state ^= w1 ^ tweak;
        // The reflector.
        state = mix(permute(state, &SHUFFLE));
        state = substitute(state, &SBOX);
        state = mix(permute(state, &SHUFFLE));
        state ^= k0;
        state = permute(state, &UNSHUFFLE);
        state = mix(substitute(state, &SBOX_INVERSE));
        state = permute(state, &UNSHUFFLE);
        state ^= w0 ^ tweak;
        for i in 0..5 {
            state = substitute(state, &SBOX_INVERSE);
            if i < 4 {
                state = permute(mix(state), &UNSHUFFLE);
            }
            tweak = tweak_backward(tweak);
            state ^= k0 ^ tweak ^ ROUND[4 - i] ^ ALPHA;
        }
        state ^ w1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_wise_cipher_is_the_cell_wise_one() {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..20_000 {
            let (data, modifier, hi, lo) = (next(), next(), next(), next());
            assert_eq!(
                qarma5(data, modifier, hi, lo),
                reference::qarma5(data, modifier, hi, lo)
            );
        }
        for value in [0, u64::MAX, 0x0123_4567_89ab_cdef] {
            assert_eq!(mix(value), reference::mix(value));
            assert_eq!(tweak_forward(value), reference::tweak_forward(value));
            assert_eq!(tweak_backward(value), reference::tweak_backward(value));
        }
    }

    #[test]
    fn the_cell_operations_undo_each_other() {
        let value = 0x0123_4567_89ab_cdef;
        assert_eq!(permute(permute(value, &SHUFFLE), &UNSHUFFLE), value);
        assert_eq!(
            substitute(substitute(value, &SBOX_BYTES), &SBOX_INVERSE_BYTES),
            value
        );
        assert_eq!(tweak_backward(tweak_forward(value)), value);
        // The matrix of QARMA is an involution.
        assert_eq!(mix(mix(value)), value);
    }

    #[test]
    fn a_field_is_its_bits() {
        assert_eq!(field_mask(54, 48), 0x007f_0000_0000_0000);
        assert_eq!(field_mask(63, 0), u64::MAX);
        assert_eq!(field_mask(55, 55), 1 << 55);
    }

    fn controls(level: u64, tcr: u64) -> Controls {
        Controls {
            tcr,
            level: Level::of(level),
            function: PacFunction::Qarma5,
        }
    }

    #[test]
    fn a_signed_pointer_checks_and_another_modifier_does_not() {
        let key = (0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210);
        // T0SZ and T1SZ 16: 48 bits, the field 54 to 48 and 63 to 56.
        let tcr = 16 | 16 << 16;
        for level in [1, 3, 5] {
            let c = controls(level, tcr);
            for pointer in [0x0000_7fff_1234_5678u64, 0xffff_8000_0000_1000] {
                for data in [false, true] {
                    let signed = c.add(pointer, 7, key, data);
                    assert_eq!(signed & 0xffff_ffff_ffff, pointer & 0xffff_ffff_ffff);
                    assert_eq!(c.strip(signed, data), pointer);
                    assert_eq!(c.auth(signed, 7, key, data, 1), (pointer, true));
                    let (wrong, checked) = c.auth(signed, 8, key, data, 1);
                    assert!(!checked);
                    assert_ne!(wrong, pointer);
                }
            }
        }
    }

    /// `apple-m1`'s function (card Z22, F3): a code checks under its own
    /// modifier and key, and each of the pointer, the modifier and both
    /// halves of the key changes it.
    #[test]
    fn the_folded_multiply_function_signs_and_checks_and_depends_on_each_input() {
        let tcr = 16 | 16 << 16;
        let c = Controls {
            tcr,
            level: Level::of(1),
            function: PacFunction::FoldedMultiply,
        };
        let key = (0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210);
        let pointer = 0xffff_8000_0012_3450u64;
        let signed = c.add(pointer, 7, key, false);
        assert_ne!(signed, pointer);
        assert_eq!(c.auth(signed, 7, key, false, 1), (pointer, true));
        assert!(!c.auth(signed, 8, key, false, 1).1);
        assert!(!c.auth(signed, 7, (key.0 ^ 1, key.1), false, 1).1);
        assert!(!c.auth(signed, 7, (key.0, key.1 ^ 1), false, 1).1);
        let f = |d, m, hi, lo| folded_multiply(d, m, hi, lo);
        let base = f(pointer, 7, key.0, key.1);
        for (changed, what) in [
            (f(pointer ^ 0x10, 7, key.0, key.1), "the pointer"),
            (f(pointer, 6, key.0, key.1), "the modifier"),
            (f(pointer, 7, key.0 ^ 1 << 63, key.1), "the high key"),
            (f(pointer, 7, key.0, key.1 ^ 1 << 40), "the low key"),
        ] {
            assert_ne!(changed, base, "{what}");
        }
        // A modifier or a key of 0 leaves the code a function of the
        // pointer.
        assert_ne!(f(1, 0, 0, 0), f(2, 0, 0, 0));
    }

    #[test]
    fn a_tag_stays_and_only_the_field_below_it_holds_the_code() {
        let key = (1, 2);
        // TBI0, and T0SZ 25: 39 bits.
        let tcr = 25 | 16 << 16 | 1 << 37;
        let c = controls(5, tcr);
        let pointer = 0x5a00_0000_1234_5678u64;
        let signed = c.add(pointer, 0, key, true);
        assert_eq!(signed >> 56, 0x5a);
        assert_eq!(c.auth(signed, 0, key, true, 1), (pointer, true));
        // TBID0 takes the tag away from instruction addresses: the code
        // fills the top byte too.
        let c = controls(5, tcr | 1 << 51);
        let instruction = 0x0000_0000_1234_5678u64;
        assert!(!c.tbi(instruction, false));
        assert!(c.tbi(instruction, true));
    }

    #[test]
    fn a_failed_check_of_pauth_writes_the_error_code() {
        let key = (3, 4);
        let tcr = 16 | 16 << 16;
        let c = controls(1, tcr);
        let pointer = 0x0000_0000_4000_0000u64;
        let signed = c.add(pointer, 1, key, false);
        let (result, checked) = c.auth(signed, 2, key, false, 2);
        assert!(!checked);
        assert_eq!(result, pointer | 2 << 61);
    }
}
