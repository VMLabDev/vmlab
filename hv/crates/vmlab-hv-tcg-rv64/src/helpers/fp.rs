//! The FP helpers of F and D (DESIGN.md G3c, G8d): pure functions of their
//! arguments. The rounding mode is an argument, and the exception flags are
//! bits of the result, so the lifter accrues them into `fcsr` and sets FS
//! in `mstatus` in the graph (R7).
//!
//! The arithmetic, the square root, the conversions and the comparisons are
//! Berkeley SoftFloat 3e with its RISC-V specialisation (L9), the build of
//! `vmlab-hv-tcg` that the Sail model of 3a calls, by the names of the
//! model's `riscv_*` primitives. `fmin`, `fmax` and `fclass` are not
//! SoftFloat operations in the model: they are written here as the model
//! writes them in `fext_insts.sail` and `dext_insts.sail`.
//!
//! Sources read: L1 (`fext_insts.sail`, `dext_insts.sail`,
//! `fdext_regs.sail`, `float_classify.sail`, `softfloat_interface.sail` of
//! the pinned sail-riscv), L2 (volume I, "F" and "D" Standard Extensions),
//! L9.

use vmlab_hv_tcg_ir::native::{Effects, Helper, HelperFn, ScalarType};

/// The type of the result of a helper that sets flags: the value in bits 63
/// to 0, the flags in bits 68 to 64, in the order of `fflags` (NV DZ OF UF
/// NX, high to low), which is the order of SoftFloat's own flags.
pub const FLAGGED: ScalarType = ScalarType::Bits(69);

/// The flag of an invalid operation.
pub const NV: u64 = 0x10;

/// The index of the SoftFloat operation that the model names `name`, for
/// the first argument of `SOFTFLOAT`.
pub fn operation(name: &str) -> u64 {
    u64::from(
        vmlab_hv_tcg::softfloat_index(name)
            .unwrap_or_else(|| panic!("no SoftFloat operation {name}")),
    )
}

fn softfloat(args: &[u128]) -> u128 {
    let inputs = [
        args[1] as u64,
        args[2] as u64,
        args[3] as u64,
        args[4] as u64,
    ];
    let (value, flags) = vmlab_hv_tcg::softfloat_raw(args[0] as u32, inputs)
        .expect("an index of the SoftFloat table");
    u128::from(value) | u128::from(flags) << 64
}

/// One SoftFloat operation: the index of `operation`, then the four words
/// of the wrapper of `vmlab-hv-tcg`. The first word is the rounding mode of
/// an operation that rounds, which takes its operands from the second; a
/// comparison takes its operands from the first. The result is `FLAGGED`.
pub static SOFTFLOAT: Helper = Helper {
    name: "rv64_softfloat",
    args: 5,
    results: 1,
    effects: Effects::NONE,
    function: HelperFn::Pure(softfloat),
};

/// The fields of one format: the width, the bits of the significand.
#[derive(Clone, Copy)]
struct Format {
    width: u32,
    significand: u32,
}

const SINGLE: Format = Format {
    width: 32,
    significand: 23,
};
const DOUBLE: Format = Format {
    width: 64,
    significand: 52,
};

impl Format {
    fn sign(self, v: u64) -> bool {
        v >> (self.width - 1) & 1 == 1
    }

    fn exponent(self, v: u64) -> u64 {
        v >> self.significand & ((1 << (self.width - 1 - self.significand)) - 1)
    }

    fn exponent_ones(self) -> u64 {
        (1 << (self.width - 1 - self.significand)) - 1
    }

    fn mantissa(self, v: u64) -> u64 {
        v & ((1 << self.significand) - 1)
    }

    fn is_nan(self, v: u64) -> bool {
        self.exponent(v) == self.exponent_ones() && self.mantissa(v) != 0
    }

    fn is_snan(self, v: u64) -> bool {
        self.is_nan(v) && v >> (self.significand - 1) & 1 == 0
    }

    fn is_zero(self, v: u64) -> bool {
        self.exponent(v) == 0 && self.mantissa(v) == 0
    }

    fn canonical_nan(self) -> u64 {
        (self.exponent_ones() << self.significand) | 1 << (self.significand - 1)
    }

    /// The model's `fle_S` and `fle_D`, which see no NaN where `fmin` and
    /// `fmax` call them: an order on sign, exponent and significand, with
    /// +0 equal to -0.
    fn le(self, v1: u64, v2: u64) -> bool {
        let (s1, e1, m1) = (self.sign(v1), self.exponent(v1), self.mantissa(v1));
        let (s2, e2, m2) = (self.sign(v2), self.exponent(v2), self.mantissa(v2));
        match (s1, s2) {
            (false, false) => {
                if e1 == e2 {
                    m1 <= m2
                } else {
                    e1 < e2
                }
            }
            (false, true) => self.is_zero(v1) && self.is_zero(v2),
            (true, false) => true,
            (true, true) => {
                if e1 == e2 {
                    m1 >= m2
                } else {
                    e1 > e2
                }
            }
        }
    }

    /// `fmin` (`max` false) or `fmax` of the model: the flags are NV when
    /// either operand is a signalling NaN.
    fn min_max(self, max: bool, a: u64, b: u64) -> (u64, u64) {
        let flags = if self.is_snan(a) || self.is_snan(b) {
            NV
        } else {
            0
        };
        let (a_zero, b_zero) = (self.is_zero(a), self.is_zero(b));
        let value = if self.is_nan(a) && self.is_nan(b) {
            self.canonical_nan()
        } else if self.is_nan(a) {
            b
        } else if self.is_nan(b) {
            a
        } else if a_zero && b_zero && self.sign(a) && !self.sign(b) {
            if max { b } else { a }
        } else if a_zero && b_zero && self.sign(b) && !self.sign(a) {
            if max { a } else { b }
        } else if max {
            if self.le(b, a) { a } else { b }
        } else if self.le(a, b) {
            a
        } else {
            b
        };
        (value, flags)
    }

    /// The one-hot class of `fclass`.
    fn class(self, v: u64) -> u64 {
        let negative = self.sign(v);
        let exponent = self.exponent(v);
        let mantissa = self.mantissa(v);
        let bit = if exponent == self.exponent_ones() {
            if mantissa == 0 {
                if negative { 0 } else { 7 }
            } else if self.is_snan(v) {
                8
            } else {
                9
            }
        } else if exponent == 0 {
            match (mantissa == 0, negative) {
                (true, true) => 3,
                (true, false) => 4,
                (false, true) => 2,
                (false, false) => 5,
            }
        } else if negative {
            1
        } else {
            6
        };
        1 << bit
    }
}

fn format(double: u128) -> Format {
    if double != 0 { DOUBLE } else { SINGLE }
}

fn min_max(args: &[u128]) -> u128 {
    let kind = args[0];
    let (value, flags) = format(kind & 2).min_max(kind & 1 != 0, args[1] as u64, args[2] as u64);
    u128::from(value) | u128::from(flags) << 64
}

/// `fmin` or `fmax`: the kind (bit 0 for `fmax`, bit 1 for D), then the two
/// operands, a single unboxed. The result is `FLAGGED`.
pub static MIN_MAX: Helper = Helper {
    name: "rv64_fmin_fmax",
    args: 3,
    results: 1,
    effects: Effects::NONE,
    function: HelperFn::Pure(min_max),
};

fn class(args: &[u128]) -> u128 {
    u128::from(format(args[0]).class(args[1] as u64))
}

/// `fclass`: 1 for D, then the operand, a single unboxed. The result is
/// the 64-bit one-hot class, and no flags.
pub static CLASS: Helper = Helper {
    name: "rv64_fclass",
    args: 2,
    results: 1,
    effects: Effects::NONE,
    function: HelperFn::Pure(class),
};

#[cfg(test)]
mod tests {
    use super::*;

    fn flagged(value: u128) -> (u64, u64) {
        (value as u64, (value >> 64) as u64)
    }

    #[test]
    fn softfloat_operations_by_their_model_names() {
        let one = u128::from(1f32.to_bits());
        let two = u128::from(2f32.to_bits());
        let add = u128::from(operation("zriscv_f32Add"));
        assert_eq!(
            flagged(softfloat(&[add, 0, one, two, 0])),
            (u64::from(3f32.to_bits()), 0)
        );
        // 1 / 0 sets DZ; a comparison takes its operands from the first word.
        let div = u128::from(operation("zriscv_f64Div"));
        let d1 = u128::from(1f64.to_bits());
        assert_eq!(
            flagged(softfloat(&[div, 0, d1, 0, 0])),
            (f64::INFINITY.to_bits(), 0x08)
        );
        let lt = u128::from(operation("zriscv_f64Lt"));
        assert_eq!(flagged(softfloat(&[lt, 0, d1, 0, 0])), (1, 0));
        // A signalling comparison of a quiet NaN is invalid.
        let nan = u128::from(DOUBLE.canonical_nan());
        assert_eq!(flagged(softfloat(&[lt, nan, d1, 0, 0])), (0, NV));
    }

    #[test]
    fn fmin_and_fmax_as_the_model_writes_them() {
        let s = |x: f32| u128::from(x.to_bits());
        let min = |a, b| flagged(min_max(&[0, a, b]));
        let max = |a, b| flagged(min_max(&[1, a, b]));
        assert_eq!(min(s(1.0), s(2.0)), (1f32.to_bits().into(), 0));
        assert_eq!(max(s(1.0), s(2.0)), (2f32.to_bits().into(), 0));
        assert_eq!(min(s(-0.0), s(0.0)), ((-0f32).to_bits().into(), 0));
        assert_eq!(min(s(0.0), s(-0.0)), ((-0f32).to_bits().into(), 0));
        assert_eq!(max(s(-0.0), s(0.0)), (0f32.to_bits().into(), 0));
        assert_eq!(min(s(-3.0), s(-2.0)), ((-3f32).to_bits().into(), 0));
        // One NaN: the other operand. A signalling one sets NV. Two: the
        // canonical NaN.
        assert_eq!(min(0x7fc0_0000, s(5.0)), (5f32.to_bits().into(), 0));
        assert_eq!(min(0x7f80_0001, s(5.0)), (5f32.to_bits().into(), NV));
        assert_eq!(max(0x7f80_0001, 0xffc0_0000), (0x7fc0_0000, NV));
        let d = |x: f64| u128::from(x.to_bits());
        assert_eq!(
            flagged(min_max(&[3, d(1.0), d(-1.0)])),
            (1f64.to_bits(), 0)
        );
        assert_eq!(
            flagged(min_max(&[2, 0x7ff8_0000_0000_0000, 0x7ff0_0000_0000_0001])),
            (0x7ff8_0000_0000_0000, NV)
        );
    }

    #[test]
    fn fclass_is_one_hot() {
        let c = |v: u32| class(&[0, u128::from(v)]);
        assert_eq!(c(0xff80_0000), 1 << 0);
        assert_eq!(c(0xbf80_0000), 1 << 1);
        assert_eq!(c(0x8000_0001), 1 << 2);
        assert_eq!(c(0x8000_0000), 1 << 3);
        assert_eq!(c(0x0000_0000), 1 << 4);
        assert_eq!(c(0x0000_0001), 1 << 5);
        assert_eq!(c(0x3f80_0000), 1 << 6);
        assert_eq!(c(0x7f80_0000), 1 << 7);
        assert_eq!(c(0x7f80_0001), 1 << 8);
        assert_eq!(c(0x7fc0_0000), 1 << 9);
        assert_eq!(class(&[1, 0x7ff0_0000_0000_0001]), 1 << 8);
        assert_eq!(class(&[1, 0x000f_ffff_ffff_ffff]), 1 << 5);
    }
}
