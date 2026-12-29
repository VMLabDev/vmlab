//! Tests of the selects and the arithmetic of halves (card #3687).

use super::*;
use crate::isa::Operand;
use crate::translate::loads::tests::{one, run_with};

/// Halves of every kind: zeros, subnormal and normal ones, the largest, the
/// infinities and NaNs.
const HALVES: [u16; 12] = [
    0, 0x8000, 1, 0x8001, 0x3ff, 0x400, 0x3c00, 0xbc00, 0x7bff, 0x7c00, 0xfc00, 0x7e01,
];

/// The half uniform `half`.
fn uniform(half: i64) -> Operand {
    let mut o = Operand::immediate(half as u32);
    (o.kind, o.size) = (Kind::Uniform, 16);
    o
}

/// A float immediate of the bits `bits`.
fn float(bits: i64) -> Operand {
    let mut o = uniform(bits);
    o.kind = Kind::Fimm;
    o
}

/// `ldimm r{r}, 0` for the four registers of the target, then `ins`.
fn over_zeros(ins: Instr) -> Vec<Instr> {
    let mut main = [
        "620100000000",
        "620500000000",
        "620900000000",
        "620d00000000",
    ]
    .map(one)
    .to_vec();
    main.push(ins);
    main
}

/// `fcsel r{to}, a, b, c, d` of the condition `cond` on halves.
fn fcsel(to: i64, cond: u32, sources: [Operand; 4]) -> Instr {
    let mut ins = one("028084f10384f1333003");
    assert_eq!((ins.op, ins.dests[0].size), (Op::Fcsel, 16));
    ins.dests[0].value = to;
    ins.srcs = sources.to_vec();
    ins.mods.iter_mut().find(|m| m.0 == "condition").unwrap().1 = cond;
    ins
}

/// What the condition `name` gives.
fn holds(name: &str, a: f32, b: f32) -> bool {
    let (negate, name) = match name.strip_prefix("fn") {
        Some(rest) => (true, rest),
        None => (false, &name[1..]),
    };
    negate
        != match name {
            "eq" => a == b,
            "lt" => a < b,
            "gt" => a > b,
            "gte" => a >= b,
            "lte" => a <= b,
            "ltn" => a < b || b.is_nan(),
            "gtn" => a > b || b.is_nan(),
            _ => panic!("{name}"),
        }
}

#[test]
fn a_select_of_halves_compares_and_moves_16_bits() {
    let [x, y] = [0x1234u16, 0xfedc];
    let signs = |mut o: Operand, k: usize| {
        (o.abs, o.neg) = (k & 1 != 0, k & 2 != 0);
        o
    };
    let value = |h: u16, k: usize| {
        let f = f16_to_f32(h);
        let f = if k & 1 != 0 { f.abs() } else { f };
        if k & 2 != 0 { -f } else { f }
    };
    // 1.0 as an immediate of the ISA.
    let imm = (0..256).find(|i| minifloat(*i as u8) == 1.0).unwrap();
    for &(cond, name) in FCOND {
        for (i, a) in HALVES.into_iter().enumerate() {
            for (j, b) in HALVES.into_iter().enumerate() {
                // Each pair of signs at some place of the table.
                let (ka, kb) = ((i + j) % 4, (i + j / 4) % 4);
                let u = [
                    u32::from(a) | u32::from(b) << 16,
                    u32::from(x) | u32::from(y) << 16,
                ];
                // Into the high half of r1.
                let pair = fcsel(
                    3,
                    cond,
                    [
                        signs(uniform(0), ka),
                        signs(uniform(1), kb),
                        uniform(2),
                        uniform(3),
                    ],
                );
                let chosen = |c: bool| [0, u32::from(if c { x } else { y }) << 16, 0, 0];
                let with = fcsel(
                    3,
                    cond,
                    [
                        signs(uniform(0), ka),
                        signs(float(imm), kb),
                        uniform(2),
                        uniform(3),
                    ],
                );
                let one = if kb & 2 != 0 { -1.0 } else { 1.0 };
                for (ins, right) in [(pair, value(b, kb)), (with, one)] {
                    let want = chosen(holds(name, value(a, ka), right));
                    for native in [false, true] {
                        let ran = run_with(over_zeros(ins.clone()), &u, native);
                        assert_eq!(ran.out, want, "{name} {a:#x} {b:#x} {ka} {kb} {native}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_select_of_halves_takes_immediates_and_leaves_the_other_half() {
    let equal = [
        uniform(0),
        uniform(0),
        Operand::immediate(0xabcd),
        uniform(1),
    ];
    let ran = run_with(over_zeros(fcsel(0, 0, equal)), &[0x5678_3c00], true);
    assert_eq!(ran.out, [0xabcd, 0, 0, 0]);
    let ran = run_with(over_zeros(fcsel(5, 8, equal)), &[0x5678_3c00], true);
    assert_eq!(ran.out, [0, 0, 0x5678_0000, 0]);
}

#[test]
fn arithmetic_of_halves_is_that_of_the_written_out_form() {
    // `hadd r0l, ...`: its words of the corpus, with other operands.
    let hadd = one("2680c4000c00");
    assert_eq!((hadd.op, hadd.dests[0].size), (Op::Hadd, 16));
    let imm = (0..256).find(|i| minifloat(*i as u8) == 0.5).unwrap();
    let more = [0x3555u16, 0x3c01, 0x1400, 0x5bff, 0xb8cd];
    let halves = || HALVES.into_iter().chain(more);
    let nan = |h: u32| h & 0x7fff > 0x7c00;
    for (op, count) in [(Op::Hadd, 2), (Op::Hmul, 2), (Op::Hfma, 3)] {
        for (i, a) in halves().enumerate() {
            for (j, b) in halves().enumerate() {
                let c = halves().nth((i * 5 + j * 3) % 17).unwrap();
                let u = [u32::from(a) | u32::from(b) << 16, u32::from(c)];
                let mut ins = hadd.clone();
                ins.op = op;
                ins.mods = vec![("sat", u32::from((i + j) % 5 == 0))];
                ins.srcs = vec![uniform(0), uniform(1), uniform(2)];
                ins.srcs[j % 2].neg = i % 3 == 0;
                ins.srcs[i % 2].abs = j % 3 == 0;
                if (i + 2 * j) % 7 == 0 {
                    ins.srcs[count - 1] = float(imm);
                }
                ins.srcs.truncate(count);
                let [written, native] =
                    [false, true].map(|n| run_with(over_zeros(ins.clone()), &u, n).out[0]);
                assert!(
                    written == native || nan(written) && nan(native),
                    "{op:?} {a:#x} {b:#x} {c:#x}: {written:#x} and {native:#x}"
                );
            }
        }
    }
}

/// G2831 (card #3680): the clamp of a source, after its signs, is also in the
/// form that computes with halves.
#[test]
fn halves_computed_as_halves_clamp_their_sources() {
    let hadd = one("2680c4000c00");
    let clamp = |v: f32| if v > 0.0 { v.min(1.0) } else { 0.0 };
    let imms: Vec<i64> = [0.5f32, 2.0]
        .map(|v| (0..256).find(|i| minifloat(*i as u8) == v).unwrap())
        .to_vec();
    let more = [0x3555u16, 0x3c01, 0x3bff, 0x4200, 0xc200];
    for a in HALVES.into_iter().chain(more) {
        for k in 0..4 {
            for (n, right) in [uniform(1), float(imms[0]), float(imms[1])]
                .into_iter()
                .enumerate()
            {
                for op in [Op::Hadd, Op::Hmul] {
                    let mut ins = hadd.clone();
                    ins.op = op;
                    ins.mods = vec![("sat", 0)];
                    ins.srcs = vec![uniform(0), right];
                    let (abs, neg) = (k & 1 != 0, k & 2 != 0);
                    (ins.srcs[0].abs, ins.srcs[0].neg) = (abs, neg);
                    ins.srcs[0].sat = true;
                    ins.srcs[1].sat = true;
                    let v = f16_to_f32(a);
                    let v = if abs { v.abs() } else { v };
                    let v = clamp(if neg { -v } else { v });
                    // The uniform on the right is -0.25, or the immediate.
                    let w = [0.0, 0.5, 1.0][n];
                    let want = f32_to_f16(if op == Op::Hadd { v + w } else { v * w });
                    for native in [false, true] {
                        let u = [u32::from(a) | 0xb400 << 16];
                        let ran = run_with(over_zeros(ins.clone()), &u, native);
                        assert_eq!(
                            ran.out[0],
                            u32::from(want),
                            "{op:?} {a:#x} {k} {n} {native}"
                        );
                    }
                }
            }
        }
    }
}
