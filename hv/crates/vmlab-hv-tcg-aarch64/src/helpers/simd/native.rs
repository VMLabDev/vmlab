//! The integer lane operations and the table lookups on the host's vector
//! instructions (card #3119, G780): the functions that compiled code calls
//! with the words of the operands in registers, in place of the generic
//! `super::eval`, which costs a few hundred host instructions for bytes.
//!
//! `function_of` gives the function of a `Code`, or `None` where there is
//! none: the operation then runs through `eval` as before. The interpreter
//! always calls `eval`, so K2 and K3 (3e DESIGN.md) compare the two. No
//! operation here reads FPCR or sets a bit of FPSR.
//!
//! Sources read: the documentation of `std::arch` for the intrinsics. The
//! meaning of each operation is that of `super::eval`.

use std::arch::x86_64::*;
use vmlab_hv_tcg_jit::{RegisterFn, Words};

use super::{Code, Op};

/// Whether this host has what the functions of this module use.
pub fn host_has() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
}

#[target_feature(enable = "avx2")]
fn vector(low: u64, high: u64) -> __m128i {
    _mm_set_epi64x(high as i64, low as i64)
}

#[target_feature(enable = "avx2")]
fn words(value: __m128i) -> Words {
    Words {
        low: _mm_cvtsi128_si64(value) as u64,
        high: _mm_extract_epi64::<1>(value) as u64,
    }
}

/// The even lanes of `a` followed by those of `b`, or the odd ones.
#[target_feature(enable = "avx2")]
fn unzip(size: u8, odd: bool, a: __m128i, b: __m128i) -> __m128i {
    // The wanted lanes of a register in its lower half.
    let order = match (size, odd) {
        (0, false) => _mm_setr_epi8(0, 2, 4, 6, 8, 10, 12, 14, 0, 2, 4, 6, 8, 10, 12, 14),
        (0, true) => _mm_setr_epi8(1, 3, 5, 7, 9, 11, 13, 15, 1, 3, 5, 7, 9, 11, 13, 15),
        (1, false) => _mm_setr_epi8(0, 1, 4, 5, 8, 9, 12, 13, 0, 1, 4, 5, 8, 9, 12, 13),
        (1, true) => _mm_setr_epi8(2, 3, 6, 7, 10, 11, 14, 15, 2, 3, 6, 7, 10, 11, 14, 15),
        (2, false) => _mm_setr_epi8(0, 1, 2, 3, 8, 9, 10, 11, 0, 1, 2, 3, 8, 9, 10, 11),
        (2, true) => _mm_setr_epi8(4, 5, 6, 7, 12, 13, 14, 15, 4, 5, 6, 7, 12, 13, 14, 15),
        (_, false) => return _mm_unpacklo_epi64(a, b),
        (_, true) => return _mm_unpackhi_epi64(a, b),
    };
    _mm_unpacklo_epi64(_mm_shuffle_epi8(a, order), _mm_shuffle_epi8(b, order))
}

/// The lanes of the lower halves of `a` and `b` by turns.
#[target_feature(enable = "avx2")]
fn interleave(size: u8, a: __m128i, b: __m128i) -> __m128i {
    match size {
        0 => _mm_unpacklo_epi8(a, b),
        1 => _mm_unpacklo_epi16(a, b),
        2 => _mm_unpacklo_epi32(a, b),
        _ => _mm_unpacklo_epi64(a, b),
    }
}

/// `x > y` in each lane, signed.
#[target_feature(enable = "avx2")]
fn greater(size: u8, x: __m128i, y: __m128i) -> __m128i {
    match size {
        0 => _mm_cmpgt_epi8(x, y),
        1 => _mm_cmpgt_epi16(x, y),
        2 => _mm_cmpgt_epi32(x, y),
        _ => _mm_cmpgt_epi64(x, y),
    }
}

/// `x` with the top bit of each lane turned over, which puts unsigned lanes
/// in the order of signed ones.
#[target_feature(enable = "avx2")]
fn biased(size: u8, x: __m128i) -> __m128i {
    let top = match size {
        0 => _mm_set1_epi8(i8::MIN),
        1 => _mm_set1_epi16(i16::MIN),
        2 => _mm_set1_epi32(i32::MIN),
        _ => _mm_set1_epi64x(i64::MIN),
    };
    _mm_xor_si128(x, top)
}

#[target_feature(enable = "avx2")]
fn not(x: __m128i) -> __m128i {
    _mm_xor_si128(x, _mm_set1_epi8(-1))
}

#[target_feature(enable = "avx2")]
fn add(size: u8, x: __m128i, y: __m128i) -> __m128i {
    match size {
        0 => _mm_add_epi8(x, y),
        1 => _mm_add_epi16(x, y),
        2 => _mm_add_epi32(x, y),
        _ => _mm_add_epi64(x, y),
    }
}

#[target_feature(enable = "avx2")]
fn sub(size: u8, x: __m128i, y: __m128i) -> __m128i {
    match size {
        0 => _mm_sub_epi8(x, y),
        1 => _mm_sub_epi16(x, y),
        2 => _mm_sub_epi32(x, y),
        _ => _mm_sub_epi64(x, y),
    }
}

/// The larger or the smaller of two lanes of 8, 16 or 32 bits.
#[target_feature(enable = "avx2")]
fn extreme(op: Op, size: u8, x: __m128i, y: __m128i) -> __m128i {
    match (op, size) {
        (Op::SMax, 0) => _mm_max_epi8(x, y),
        (Op::SMax, 1) => _mm_max_epi16(x, y),
        (Op::SMax, _) => _mm_max_epi32(x, y),
        (Op::UMax, 0) => _mm_max_epu8(x, y),
        (Op::UMax, 1) => _mm_max_epu16(x, y),
        (Op::UMax, _) => _mm_max_epu32(x, y),
        (Op::SMin, 0) => _mm_min_epi8(x, y),
        (Op::SMin, 1) => _mm_min_epi16(x, y),
        (Op::SMin, _) => _mm_min_epi32(x, y),
        (_, 0) => _mm_min_epu8(x, y),
        (_, 1) => _mm_min_epu16(x, y),
        (_, _) => _mm_min_epu32(x, y),
    }
}

/// `x` shifted by the signed low byte of each lane of `y`: left, or right
/// when negative, with zeros shifted in.
#[target_feature(enable = "avx2")]
fn shift(size: u8, x: __m128i, y: __m128i) -> __m128i {
    // The host shifts by 32 and by 64 bits give zero for a count past the
    // lane, and a count of the other direction is past it: 128 to 255.
    let zero = _mm_setzero_si128();
    match size {
        0 => {
            // A byte shifted left by `n + 8`, 0 to 15, holds the result in
            // the upper byte of 16 bits. The two bytes of that power of
            // two come from a table, which gives zero past 15.
            let at = _mm_adds_epu8(_mm_add_epi8(y, _mm_set1_epi8(8)), _mm_set1_epi8(0x70));
            let powers = _mm_setr_epi8(1, 2, 4, 8, 16, 32, 64, -128, 0, 0, 0, 0, 0, 0, 0, 0);
            let low = _mm_shuffle_epi8(powers, at);
            let high = _mm_shuffle_epi8(_mm_shuffle_epi32::<0x4e>(powers), at);
            let part = |x: __m128i, by: __m128i| _mm_srli_epi16::<8>(_mm_mullo_epi16(x, by));
            let first = part(_mm_unpacklo_epi8(x, zero), _mm_unpacklo_epi8(low, high));
            let last = part(_mm_unpackhi_epi8(x, zero), _mm_unpackhi_epi8(low, high));
            _mm_packus_epi16(first, last)
        }
        1 => {
            let byte = _mm_set1_epi16(0xff);
            let left = _mm_and_si128(y, byte);
            let right = _mm_and_si128(_mm_sub_epi16(zero, y), byte);
            let part = |x: __m128i, left: __m128i, right: __m128i| {
                let both = _mm_or_si128(_mm_sllv_epi32(x, left), _mm_srlv_epi32(x, right));
                _mm_and_si128(both, _mm_set1_epi32(0xffff))
            };
            let first = part(
                _mm_unpacklo_epi16(x, zero),
                _mm_unpacklo_epi16(left, zero),
                _mm_unpacklo_epi16(right, zero),
            );
            let last = part(
                _mm_unpackhi_epi16(x, zero),
                _mm_unpackhi_epi16(left, zero),
                _mm_unpackhi_epi16(right, zero),
            );
            _mm_packus_epi32(first, last)
        }
        2 => {
            let byte = _mm_set1_epi32(0xff);
            let left = _mm_and_si128(y, byte);
            let right = _mm_and_si128(_mm_sub_epi32(zero, y), byte);
            _mm_or_si128(_mm_sllv_epi32(x, left), _mm_srlv_epi32(x, right))
        }
        _ => {
            let byte = _mm_set1_epi64x(0xff);
            let left = _mm_and_si128(y, byte);
            let right = _mm_and_si128(_mm_sub_epi64(zero, y), byte);
            _mm_or_si128(_mm_sllv_epi64(x, left), _mm_srlv_epi64(x, right))
        }
    }
}

/// The lower half of `x` as lanes of twice the size.
#[target_feature(enable = "avx2")]
fn widen(size: u8, signed: bool, x: __m128i) -> __m128i {
    match (size, signed) {
        (0, false) => _mm_cvtepu8_epi16(x),
        (0, true) => _mm_cvtepi8_epi16(x),
        (1, false) => _mm_cvtepu16_epi32(x),
        (1, true) => _mm_cvtepi16_epi32(x),
        (_, false) => _mm_cvtepu32_epi64(x),
        (_, true) => _mm_cvtepi32_epi64(x),
    }
}

/// Neighbouring unsigned lanes of 8, 16 or 32 bits added to one of twice
/// the size.
#[target_feature(enable = "avx2")]
fn pairs(size: u8, x: __m128i) -> __m128i {
    match size {
        0 => _mm_maddubs_epi16(x, _mm_set1_epi8(1)),
        1 => _mm_add_epi32(
            _mm_and_si128(x, _mm_set1_epi32(0xffff)),
            _mm_srli_epi32::<16>(x),
        ),
        _ => _mm_add_epi64(
            _mm_and_si128(x, _mm_set1_epi64x(0xffff_ffff)),
            _mm_srli_epi64::<32>(x),
        ),
    }
}

/// `op` on lanes of `8 << size` bits, over 128 bits where `full`, else over
/// 64: what `eval` gives, before the bits above the result are cleared.
/// `imm` is the shift amount of a widening or narrowing shift.
#[target_feature(enable = "avx2")]
#[inline]
fn run(op: Op, size: u8, full: bool, a: __m128i, b: __m128i, imm: u64) -> __m128i {
    use Op::*;
    // The operands of 64 bits as one register: pairs and lanes that come
    // from both operands then lie together.
    let joined = |odd: bool| {
        if full {
            unzip(size, odd, a, b)
        } else {
            let both = _mm_unpacklo_epi64(a, b);
            unzip(size, odd, both, both)
        }
    };
    let count = _mm_cvtsi64_si128(imm as i64);
    match op {
        Mul if size == 0 => {
            let byte = _mm_set1_epi16(0xff);
            let even = _mm_and_si128(_mm_mullo_epi16(a, b), byte);
            let odd = _mm_mullo_epi16(_mm_srli_epi16::<8>(a), _mm_srli_epi16::<8>(b));
            _mm_or_si128(even, _mm_slli_epi16::<8>(odd))
        }
        Mul if size == 1 => _mm_mullo_epi16(a, b),
        Mul => _mm_mullo_epi32(a, b),
        CmGt => greater(size, a, b),
        CmGe => not(greater(size, b, a)),
        CmHi => greater(size, biased(size, a), biased(size, b)),
        CmHs => not(greater(size, biased(size, b), biased(size, a))),
        SMax | UMax | SMin | UMin => extreme(op, size, a, b),
        SAbd => sub(
            size,
            extreme(SMax, size, a, b),
            extreme(SMin, size, a, b),
        ),
        UAbd => sub(
            size,
            extreme(UMax, size, a, b),
            extreme(UMin, size, a, b),
        ),
        UShl => shift(size, a, b),
        Neg => sub(size, _mm_setzero_si128(), a),
        Abs => match size {
            0 => _mm_abs_epi8(a),
            1 => _mm_abs_epi16(a),
            2 => _mm_abs_epi32(a),
            _ => {
                let sign = greater(3, _mm_setzero_si128(), a);
                _mm_sub_epi64(_mm_xor_si128(a, sign), sign)
            }
        },
        Cnt | RBit => {
            let nibble = _mm_set1_epi8(0xf);
            let low = _mm_and_si128(a, nibble);
            let high = _mm_and_si128(_mm_srli_epi16::<4>(a), nibble);
            if op == Cnt {
                let ones = _mm_setr_epi8(0, 1, 1, 2, 1, 2, 2, 3, 1, 2, 2, 3, 2, 3, 3, 4);
                _mm_add_epi8(_mm_shuffle_epi8(ones, low), _mm_shuffle_epi8(ones, high))
            } else {
                let turned = _mm_setr_epi8(0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15);
                let low = _mm_shuffle_epi8(turned, low);
                _mm_or_si128(_mm_slli_epi16::<4>(low), _mm_shuffle_epi8(turned, high))
            }
        }
        Uzp1 => joined(false),
        Uzp2 => joined(true),
        Zip1 => interleave(size, a, b),
        Zip2 if full => match size {
            0 => _mm_unpackhi_epi8(a, b),
            1 => _mm_unpackhi_epi16(a, b),
            2 => _mm_unpackhi_epi32(a, b),
            _ => _mm_unpackhi_epi64(a, b),
        },
        Zip2 => interleave(size, _mm_srli_epi64::<32>(a), _mm_srli_epi64::<32>(b)),
        // The wanted lanes of each operand, then by turns.
        Trn1 | Trn2 => {
            let odd = op == Trn2;
            interleave(size, unzip(size, odd, a, a), unzip(size, odd, b, b))
        }
        SAddL | UAddL | SSubL | USubL | SMulL | UMulL | SShlL | UShlL => {
            let signed = matches!(op, SAddL | SSubL | SMulL | SShlL);
            let (x, y) = (widen(size, signed, a), widen(size, signed, b));
            match (op, size) {
                (SAddL | UAddL, _) => add(size + 1, x, y),
                (SSubL | USubL, _) => sub(size + 1, x, y),
                (SShlL | UShlL, 0) => _mm_sll_epi16(x, count),
                (SShlL | UShlL, 1) => _mm_sll_epi32(x, count),
                (SShlL | UShlL, _) => _mm_sll_epi64(x, count),
                (_, 0) => _mm_mullo_epi16(x, y),
                (_, 1) => _mm_mullo_epi32(x, y),
                (SMulL, _) => _mm_mul_epi32(x, y),
                (_, _) => _mm_mul_epu32(x, y),
            }
        }
        // The low lanes of each wide lane, as the even lanes of `UZP1`.
        ShrN => {
            let moved = match size {
                0 => _mm_srl_epi16(a, count),
                1 => _mm_srl_epi32(a, count),
                _ => _mm_srl_epi64(a, count),
            };
            unzip(size, false, moved, moved)
        }
        UAddLP => pairs(size, a),
        AddV | UAddLV => {
            // Bytes add to two sums of 64 bits, and the others in pairs.
            let mut sums = if full { a } else { _mm_move_epi64(a) };
            if size == 0 {
                sums = _mm_sad_epu8(sums, _mm_setzero_si128());
            } else {
                for step in size..3 {
                    sums = pairs(step, sums);
                }
            }
            let sum = _mm_add_epi64(sums, _mm_unpackhi_epi64(sums, sums));
            let bits = (8u32 << size) * if op == AddV { 1 } else { 2 };
            _mm_and_si128(sum, _mm_cvtsi64_si128((u64::MAX >> (64 - bits)) as i64))
        }
        SMaxV | UMaxV | SMinV | UMinV => {
            let op = match op {
                SMaxV => SMax,
                UMaxV => UMax,
                SMinV => SMin,
                _ => UMin,
            };
            let mut one = if full {
                extreme(op, size, a, _mm_unpackhi_epi64(a, a))
            } else {
                a
            };
            one = extreme(op, size, one, _mm_srli_epi64::<32>(one));
            if size < 2 {
                one = extreme(op, size, one, _mm_srli_epi64::<16>(one));
            }
            if size < 1 {
                one = extreme(op, size, one, _mm_srli_epi64::<8>(one));
            }
            let bits = 8u32 << size;
            _mm_and_si128(one, _mm_cvtsi64_si128((u64::MAX >> (64 - bits)) as i64))
        }
        _ => unreachable!("{} has no function here", op.name()),
    }
}

/// Neighbours of `b:a` through `op`: `ADDP` and the maxima and minima.
#[target_feature(enable = "avx2")]
#[inline]
fn run_pairs(op: Op, size: u8, full: bool, a: __m128i, b: __m128i) -> __m128i {
    let x = run(Op::Uzp1, size, full, a, b, 0);
    let y = run(Op::Uzp2, size, full, a, b, 0);
    match op {
        Op::Add => add(size, x, y),
        _ => extreme(op, size, x, y),
    }
}

/// What compiled code calls for `Op::ALL[OP]` on lanes of `8 << SIZE` bits,
/// `WIDTH` bits in all: the words of `x` and `y`, then the encoded `Code`,
/// whose immediate it reads. Handed out only where `host_has` is true.
extern "sysv64" fn lanes<const OP: u16, const SIZE: u8, const FULL: bool, const PAIRS: bool>(
    a_low: u64,
    a_high: u64,
    b_low: u64,
    b_high: u64,
    code: u64,
    _: u64,
) -> Words {
    #[target_feature(enable = "avx2")]
    fn inner<const OP: u16, const SIZE: u8, const FULL: bool, const PAIRS: bool>(
        a: [u64; 2],
        b: [u64; 2],
        code: u64,
    ) -> Words {
        let op = const { Op::ALL[OP as usize] };
        let (a, b) = (vector(a[0], a[1]), vector(b[0], b[1]));
        let result = words(if PAIRS {
            run_pairs(op, SIZE, FULL, a, b)
        } else {
            run(op, SIZE, FULL, a, b, (code >> 24) & 0xff)
        });
        Words {
            low: result.low,
            high: if FULL { result.high } else { 0 },
        }
    }
    // SAFETY: `function_of` hands this function out only when `host_has`
    // found AVX2 on this host.
    unsafe { inner::<OP, SIZE, FULL, PAIRS>([a_low, a_high], [b_low, b_high], code) }
}

/// The function of `code` with the words of the first two operands and the
/// code in registers, or `None`: no such function, or a host without AVX2.
pub fn function_of(code: Code) -> Option<RegisterFn> {
    use Op::*;
    // The largest lane size of each operation, and what its lanes fill.
    let (largest, bits) = match code.op {
        Mul | SMax | UMax | SMin | UMin | SAbd | UAbd => (2, code.result_bits()),
        CmGt | CmGe | CmHi | CmHs | UShl | Neg | Abs => (3, code.result_bits()),
        Uzp1 | Uzp2 | Zip1 | Zip2 | Trn1 | Trn2 => (3, code.result_bits()),
        Cnt | RBit => (0, code.result_bits()),
        Add if code.pairwise => (3, code.result_bits()),
        // The result of a widening operation, and the operand of a
        // narrowing one, fill 128 bits. The scalar forms have no function.
        SAddL | UAddL | SSubL | USubL | SMulL | UMulL | SShlL | UShlL => {
            (2, if code.result_bits() == 128 { 128 } else { 0 })
        }
        ShrN if code.result_bits() == 64 => (2, 64),
        UAddLP => (2, code.result_bits()),
        AddV | UAddLV | SMaxV | UMaxV | SMinV | UMinV => {
            (2, (8u32 << code.size) * u32::from(code.lanes))
        }
        _ => return None,
    };
    let pairs = code.pairwise;
    if !host_has()
        || code.size > largest
        || !(bits == 64 || bits == 128)
        || (pairs && !matches!(code.op, Add | SMax | UMax | SMin | UMin))
        // A pair of 64-bit lanes to one, or one lane from one operand.
        || (code.size == 3 && bits == 64 && (pairs || code.op.shape() == super::Shape::Whole))
        // `ADDLV` of 32-bit lanes exists for four only, and so do the
        // others across lanes: two lanes add as a pair.
        || (code.size == 2 && bits == 64 && code.op.shape() == super::Shape::Reduce)
    {
        return None;
    }
    macro_rules! table {
        ($pairs:literal: $($op:ident),*) => {
            match code.op {
                $($op => {
                    const TABLE: [[RegisterFn; 2]; 4] = [
                        [lanes::<{ $op as u16 }, 0, false, $pairs>, lanes::<{ $op as u16 }, 0, true, $pairs>],
                        [lanes::<{ $op as u16 }, 1, false, $pairs>, lanes::<{ $op as u16 }, 1, true, $pairs>],
                        [lanes::<{ $op as u16 }, 2, false, $pairs>, lanes::<{ $op as u16 }, 2, true, $pairs>],
                        [lanes::<{ $op as u16 }, 3, false, $pairs>, lanes::<{ $op as u16 }, 3, true, $pairs>],
                    ];
                    Some(TABLE[usize::from(code.size)][usize::from(bits == 128)])
                })*
                _ => None,
            }
        };
    }
    if pairs {
        table!(true: Add, SMax, UMax, SMin, UMin)
    } else {
        table!(false: Mul, CmGe, CmGt, CmHi, CmHs, SMax, UMax, SMin, UMin, SAbd, UAbd, UShl,
            Neg, Abs, Cnt, RBit, Uzp1, Uzp2, Zip1, Zip2, Trn1, Trn2, SAddL, UAddL, SSubL, USubL,
            SMulL, UMulL, SShlL, UShlL, ShrN, UAddLP, AddV, UAddLV, SMaxV, UMaxV, SMinV, UMinV)
    }
}

/// `TBL` of one table register: the words of the indices, then of the table.
extern "sysv64" fn table_one<const FULL: bool>(
    index_low: u64,
    index_high: u64,
    low: u64,
    high: u64,
    _: u64,
    _: u64,
) -> Words {
    table_two::<FULL>(index_low, index_high, low, high, 0, 0)
}

/// `TBL` of two table registers: the words of the indices, then of the
/// tables.
extern "sysv64" fn table_two<const FULL: bool>(
    index_low: u64,
    index_high: u64,
    low: u64,
    high: u64,
    next_low: u64,
    next_high: u64,
) -> Words {
    #[target_feature(enable = "avx2")]
    fn inner(index: [u64; 2], first: [u64; 2], second: [u64; 2]) -> Words {
        let index = vector(index[0], index[1]);
        // An index past the register gets its top bit set, which gives
        // zero. The indices of the second register count from 16.
        let past = _mm_set1_epi8(0x70);
        let next = _mm_sub_epi8(index, _mm_set1_epi8(16));
        words(_mm_or_si128(
            _mm_shuffle_epi8(vector(first[0], first[1]), _mm_adds_epu8(index, past)),
            _mm_shuffle_epi8(vector(second[0], second[1]), _mm_adds_epu8(next, past)),
        ))
    }
    // SAFETY: `table_of` hands this function out only when `host_has` found
    // AVX2 on this host.
    let result = unsafe { inner([index_low, index_high], [low, high], [next_low, next_high]) };
    Words {
        low: result.low,
        high: if FULL { result.high } else { 0 },
    }
}

/// The function of `TBL` with one or two table registers, for the constant
/// of `super::table_code`.
pub fn table_of(code: u64) -> Option<RegisterFn> {
    if !host_has() {
        return None;
    }
    let one = super::table_code(1, 8, false);
    let two = super::table_code(2, 8, false);
    let full = super::table_code(0, 16, false) ^ super::table_code(0, 8, false);
    match code {
        _ if code == one => Some(table_one::<false>),
        _ if code == one ^ full => Some(table_one::<true>),
        _ if code == two => Some(table_two::<false>),
        _ if code == two ^ full => Some(table_two::<true>),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Code, Op, eval, table, table_code};
    use super::*;

    fn random(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// A vector of random bits, of the ends of the lanes, or of small
    /// signed bytes, which are the amounts of shifts and the indices.
    fn operand(seed: &mut u64) -> u128 {
        let kind = random(seed) % 4;
        let mut bytes = [0u8; 16];
        for byte in &mut bytes {
            let value = random(seed);
            *byte = match kind {
                0 => value as u8,
                1 => [0, 1, 0x7f, 0x80, 0xff, 0xfe][(value % 6) as usize],
                2 => (value % 72) as u8,
                _ => ((value % 80) as i8 - 40) as u8,
            };
        }
        u128::from_le_bytes(bytes)
    }

    fn call(function: RegisterFn, words: [u64; 6]) -> u128 {
        let [a, b, c, d, e, f] = words;
        let result = function(a, b, c, d, e, f);
        u128::from(result.low) | u128::from(result.high) << 64
    }

    /// Every function of the table on every size, width and immediate gives
    /// what `eval` gives, and the operations of the unpackers have one.
    #[test]
    fn a_function_gives_what_eval_gives() {
        if !host_has() {
            eprintln!("this host has no AVX2: nothing to check");
            return;
        }
        let mut seed = 0x3119_u64;
        let mut found = std::collections::BTreeMap::new();
        for op in Op::ALL {
            for size in 0..4u8 {
                for lanes in [1u8, 2, 4, 8, 16] {
                    for pairwise in [false, true] {
                        let mut code = Code::new(*op, size, lanes);
                        code.pairwise = pairwise;
                        let Some(function) = function_of(code) else {
                            continue;
                        };
                        *found.entry(op.name()).or_insert(0) += 1;
                        for round in 0..400u16 {
                            let bits = 8u16 << size;
                            let code = match op {
                                Op::SShlL | Op::UShlL | Op::ShrN => code.imm(round % (bits + 1)),
                                _ => code,
                            };
                            let (a, b) = (operand(&mut seed), operand(&mut seed));
                            let words = [
                                a as u64,
                                (a >> 64) as u64,
                                b as u64,
                                (b >> 64) as u64,
                                code.encode(),
                                random(&mut seed),
                            ];
                            assert_eq!(
                                call(function, words),
                                eval(code, a, b, 0, 0).0,
                                "{code:?} of {a:#034x} and {b:#034x}"
                            );
                        }
                    }
                }
            }
        }
        for (name, count) in [
            ("Cnt", 2),
            ("UAddLV", 5),
            ("AddV", 5),
            ("UShl", 8),
            ("CmGe", 8),
            ("Uzp2", 7),
            ("ShrN", 3),
            ("UShlL", 3),
            ("Add", 7),
        ] {
            assert_eq!(found.get(name), Some(&count), "{name} in {found:?}");
        }
    }

    #[test]
    fn a_table_function_gives_what_the_table_gives() {
        if !host_has() {
            eprintln!("this host has no AVX2: nothing to check");
            return;
        }
        let mut seed = 0x3120_u64;
        for registers in 1..=4 {
            for bytes in [8, 16] {
                let function = table_of(table_code(registers, bytes, false));
                assert_eq!(function.is_some(), registers <= 2);
                assert!(table_of(table_code(registers, bytes, true)).is_none());
                let Some(function) = function else { continue };
                for _ in 0..2000 {
                    let index = operand(&mut seed);
                    let (one, two) = (operand(&mut seed), operand(&mut seed));
                    let words = [index, one, two].map(|v| [v as u64, (v >> 64) as u64]);
                    let [[a, b], [c, d], [e, f]] = words;
                    assert_eq!(
                        call(function, [a, b, c, d, e, f]),
                        table(registers, bytes, false, 0, index, [one, two, 0, 0]),
                        "{registers} registers, {bytes} bytes, {index:#034x}"
                    );
                }
            }
        }
    }
}
