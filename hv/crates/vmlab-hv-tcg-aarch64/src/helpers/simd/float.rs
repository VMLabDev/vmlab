//! The vector arithmetic of floats and doubles on the FMA unit of the host
//! (card #3409, G1893): `FADD`, `FSUB`, `FMUL`, `FMLA` and `FMLS`, in place
//! of Berkeley SoftFloat lane by lane. macOS filters each frame that it
//! plays with some hundred of these, and SoftFloat was slower than the
//! sound.
//!
//! `run` gives what `super::eval` gives, or `None`. It answers only where
//! IEEE 754 leaves one result and where the two architectures agree on the
//! exceptions: the rounding mode is to nearest, no operand is a denormal, and
//! each lane of the result is zero or a normal number above the smallest
//! one, with no exception but the inexact one. Everything else goes to
//! `eval`: the NaNs, of which each architecture takes its own, the
//! infinities, the denormals, which FPCR can flush, and a result near the
//! smallest normal number, which A64 calls tiny before it rounds and x86
//! after.
//!
//! Sources read: Intel's SDM, volume 1, 11.5 (the SIMD floating-point
//! exceptions) and the documentation of `std::arch`.

use std::arch::asm;
use std::arch::x86_64::*;

use super::{Code, Op};
use crate::helpers::fp::{fpcr, fpsr};

/// Whether this host has what the functions of this module use.
fn host_has() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
    })
}

/// MXCSR with every exception masked, no flag, rounding to nearest, and no
/// flush of denormals.
const CONTROL: u32 = 0x1f80;
/// The flag of MXCSR for an inexact result, and all six.
const INEXACT: u32 = 1 << 5;
const FLAGS: u32 = 0x3f;

/// Run `code` on `a`, `b` and `c`, as `super::eval`, where the host gives the
/// same result and the same bits for FPSR.
pub fn run(code: Code, a: u128, b: u128, c: u128, control: u32) -> Option<(u128, u8)> {
    use Op::*;
    let double = match code.size {
        2 => false,
        3 => true,
        _ => return None,
    };
    if !matches!(code.op, FAdd | FSub | FMul | FMla | FMls)
        || code.pairwise
        || (control >> fpcr::RMODE_SHIFT) & 3 != 0
        || !host_has()
    {
        return None;
    }
    // The lanes past the last one are zero, and stay so in the result.
    let bits = (8u32 << code.size) * u32::from(code.lanes);
    let used = if bits < 128 {
        (1 << bits) - 1
    } else {
        u128::MAX
    };
    // SAFETY: `host_has` found AVX2 and FMA on this host.
    unsafe { lanes(code.op, double, a & used, b & used, c & used) }
}

#[target_feature(enable = "avx2,fma")]
fn lanes(op: Op, double: bool, a: u128, b: u128, c: u128) -> Option<(u128, u8)> {
    let vector = |x: u128| _mm_set_epi64x((x >> 64) as i64, x as i64);
    let (x, y, z) = (vector(a), vector(b), vector(c));
    let third = matches!(op, Op::FMla | Op::FMls);
    if any(denormal(double, x))
        || any(denormal(double, y))
        || (third && any(denormal(double, z)))
    {
        return None;
    }
    let mut result = z;
    let mut flags = 0u32;
    // The flags of MXCSR are read and put back in the same block, so that
    // no other operation of the compiler comes between.
    macro_rules! compute {
        ($name:literal) => {{
            let mut kept = 0u32;
            // SAFETY: the block reads and writes the three words named, and
            // leaves MXCSR as it was. The caller has the features.
            unsafe {
                asm!(
                    "stmxcsr [{kept}]",
                    "ldmxcsr [{control}]",
                    $name,
                    "stmxcsr [{flags}]",
                    "ldmxcsr [{kept}]",
                    kept = in(reg) &raw mut kept,
                    control = in(reg) &raw const CONTROL_WORD,
                    flags = in(reg) &raw mut flags,
                    z = inout(xmm_reg) result,
                    x = in(xmm_reg) x,
                    y = in(xmm_reg) y,
                    options(nostack, preserves_flags),
                );
            }
        }};
    }
    match (op, double) {
        (Op::FAdd, false) => compute!("vaddps {z}, {x}, {y}"),
        (Op::FAdd, true) => compute!("vaddpd {z}, {x}, {y}"),
        (Op::FSub, false) => compute!("vsubps {z}, {x}, {y}"),
        (Op::FSub, true) => compute!("vsubpd {z}, {x}, {y}"),
        (Op::FMul, false) => compute!("vmulps {z}, {x}, {y}"),
        (Op::FMul, true) => compute!("vmulpd {z}, {x}, {y}"),
        (Op::FMla, false) => compute!("vfmadd231ps {z}, {x}, {y}"),
        (Op::FMla, true) => compute!("vfmadd231pd {z}, {x}, {y}"),
        (Op::FMls, false) => compute!("vfnmadd231ps {z}, {x}, {y}"),
        (Op::FMls, true) => compute!("vfnmadd231pd {z}, {x}, {y}"),
        _ => return None,
    }
    if flags & FLAGS & !INEXACT != 0 || any(unsure(double, result)) {
        return None;
    }
    let low = _mm_cvtsi128_si64(result) as u64;
    let high = _mm_extract_epi64::<1>(result) as u64;
    let raised = if flags & INEXACT != 0 { fpsr::IXC } else { 0 };
    Some((u128::from(low) | u128::from(high) << 64, raised))
}

static CONTROL_WORD: u32 = CONTROL;

#[target_feature(enable = "avx2")]
fn any(mask: __m128i) -> bool {
    _mm_testz_si128(mask, mask) == 0
}

/// The lanes of `x` with the smallest normal number and the infinity of
/// their format, each without a sign.
#[target_feature(enable = "avx2")]
fn magnitudes(double: bool, x: __m128i) -> (__m128i, __m128i, __m128i) {
    let sign = if double {
        _mm_set1_epi64x(i64::MIN)
    } else {
        _mm_set1_epi32(i32::MIN)
    };
    let (smallest, infinity) = if double {
        (
            _mm_set1_epi64x(f64::MIN_POSITIVE.to_bits() as i64),
            _mm_set1_epi64x(f64::INFINITY.to_bits() as i64),
        )
    } else {
        (
            _mm_set1_epi32(f32::MIN_POSITIVE.to_bits() as i32),
            _mm_set1_epi32(f32::INFINITY.to_bits() as i32),
        )
    };
    (_mm_andnot_si128(sign, x), smallest, infinity)
}

/// `x > y` in each lane. Both have no sign.
#[target_feature(enable = "avx2")]
fn above(double: bool, x: __m128i, y: __m128i) -> __m128i {
    if double {
        _mm_cmpgt_epi64(x, y)
    } else {
        _mm_cmpgt_epi32(x, y)
    }
}

/// The lanes of `x` that are denormal.
#[target_feature(enable = "avx2")]
fn denormal(double: bool, x: __m128i) -> __m128i {
    let (x, smallest, _) = magnitudes(double, x);
    _mm_and_si128(
        above(double, x, _mm_setzero_si128()),
        above(double, smallest, x),
    )
}

/// The lanes of the result `x` that are neither zero nor a normal number
/// above the smallest one.
#[target_feature(enable = "avx2")]
fn unsure(double: bool, x: __m128i) -> __m128i {
    let (x, smallest, infinity) = magnitudes(double, x);
    let zero = _mm_setzero_si128();
    let good = _mm_and_si128(above(double, x, smallest), above(double, infinity, x));
    // A lane that is not zero and not good.
    _mm_andnot_si128(good, above(double, x, zero))
}

#[cfg(test)]
mod tests {
    use super::super::eval;
    use super::*;

    fn random(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// A lane of `bits`: any bits, a number near one, or a number of the
    /// ends of the format with its last places.
    fn number(seed: &mut u64, double: bool, plain: bool) -> u64 {
        let (fraction, one, top) = if double {
            (52, 1023u64, 0x7ffu64)
        } else {
            (23, 127, 0xff)
        };
        let bits = random(seed);
        let sign = (bits >> 63) << (fraction + if double { 11 } else { 8 });
        let field = bits & ((1 << fraction) - 1);
        let kind = random(seed) % if plain { 3 } else { 8 };
        sign | match kind {
            0 => (one - 4 + random(seed) % 8) << fraction | field,
            1 => (one - 1 + random(seed) % 3) << fraction,
            2 => 0,
            // The ends: denormals, the smallest normals, the largest, the
            // infinities and the NaNs.
            3 => [0, 1, 2, top - 1, top][(random(seed) % 5) as usize] << fraction | field,
            4 => [0, 1, 2, top - 1, top][(random(seed) % 5) as usize] << fraction,
            5 => ((1 << fraction) - 1) | [0, 1, top - 1][(random(seed) % 3) as usize] << fraction,
            // Half of the smallest exponent: products near the smallest
            // normal number.
            6 => (one / 2 - 2 + random(seed) % 5) << fraction | field & 7,
            _ => (random(seed) % (top + 1)) << fraction | field,
        }
    }

    fn operand(seed: &mut u64, double: bool, plain: bool) -> u128 {
        let bits = if double { 64 } else { 32 };
        (0..128 / bits).fold(0, |v, lane| {
            v | u128::from(number(seed, double, plain)) << (lane * bits)
        })
    }

    /// Every operation, size and number of lanes gives what SoftFloat gives,
    /// result and flags, under each rounding mode and with and without the
    /// flush to zero and the default NaN. For plain numbers and zeros the
    /// host answers always.
    #[test]
    fn the_host_gives_what_softfloat_gives() {
        if !host_has() {
            eprintln!("this host has no AVX2 and FMA: nothing to check");
            return;
        }
        let mut seed = 0x3409_u64;
        let (mut answered, mut asked) = (0, 0);
        for op in [Op::FAdd, Op::FSub, Op::FMul, Op::FMla, Op::FMls] {
            for (size, lanes) in [(2, 1), (2, 2), (2, 4), (3, 1), (3, 2)] {
                let code = Code::new(op, size, lanes);
                for control in [0, fpcr::FZ, fpcr::DN, fpcr::FZ | fpcr::DN, 1 << 22, 3 << 22] {
                    for round in 0..4000 {
                        let plain = round % 2 == 0;
                        let [a, b, c] =
                            [(); 3].map(|()| operand(&mut seed, size == 3, plain));
                        let host = run(code, a, b, c, control);
                        if control >> 22 & 3 != 0 {
                            assert_eq!(host, None);
                            continue;
                        }
                        if plain {
                            assert!(host.is_some(), "{code:?} {a:#034x} {b:#034x} {c:#034x}");
                        } else {
                            asked += 1;
                            answered += usize::from(host.is_some());
                        }
                        if let Some(host) = host {
                            assert_eq!(
                                host,
                                eval(code, a, b, c, control),
                                "{code:?} {control:#x} of {a:#034x}, {b:#034x} and {c:#034x}"
                            );
                        }
                    }
                }
            }
        }
        // The operands of the ends are not all refused.
        assert!(answered * 10 > asked, "{answered} of {asked}");
    }

    /// What the host does not answer: another width, a pairwise form and
    /// another operation.
    #[test]
    fn other_operations_stay_with_softfloat() {
        let one = 0x3c00_3c00_3c00_3c00_3c00_3c00_3c00_3c00;
        assert_eq!(run(Code::new(Op::FAdd, 1, 8), one, one, 0, 0), None);
        assert_eq!(run(Code::new(Op::FDiv, 2, 4), one, one, 0, 0), None);
        let mut pairs = Code::new(Op::FAdd, 2, 4);
        pairs.pairwise = true;
        assert_eq!(run(pairs, one, one, 0, 0), None);
    }
}
