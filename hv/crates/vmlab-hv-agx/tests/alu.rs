//! The harness of GD5 for GZ8 (`hv/docs/plans/phase-asahi/GS1-GPU.md`):
//! GP-c slices 2 and 3, the control flow and the arithmetic, against Mesa's
//! compiler at the pin of GW2 as a running program.
//!
//! Two corpora, both made by `hv/scripts/agx-oracle.sh`:
//!
//! - `tests/corpus/alu.jsonl`: generated fragment programs
//!   (`agx-oracle/alu.c`), each one NIR operation of 32 or 16 bits, or one
//!   control flow program, on sources formed from four uniforms and the
//!   pixel, its 32-bit result in component x of render target 0;
//! - `tests/corpus/encodings.jsonl`: instruction words swept through Mesa's
//!   disassembler, with its line for each.
//!
//! For each program: D, every instruction's line in Mesa's syntax equals
//! Mesa's disassembler's line, address and bytes included; S, each part
//! decodes and ends at its `stop`; T, it translates; V, `spirv-val` accepts
//! the module for Vulkan 1.0 where the tool is installed; E, the module,
//! run by the executor at four pixels for each of four sets of uniforms,
//! computes what the operation means, by a reference written here from the
//! meaning of the NIR operation (exact, or within a stated tolerance for the
//! functions whose rounding no source gives, GR2), with every point where
//! the operation is undefined in NIR skipped and counted.
//!
//! For the encodings: every word the table decodes prints as Mesa prints it.
//! Words it refuses are counted by Mesa's mnemonic; the test fails on a
//! refusal of an instruction of the table other than a register source with
//! no hint, which Mesa's compiler never writes.
//!
//! GU6: the instructions of AGX2 that the programs of both corpora reach
//! (`bg_eot.jsonl` and `alu.jsonl`), printed with their counts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, Env};
use vmlab_hv_agx::isa::{Hint, Kind, Op, decode_one};
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{Bindings, Class, Stage, Translation, translate};

/// The counts of the corpus of mesa-26.3.1 (fec8830e).
const PROGRAMS: usize = 192;
/// The instructions of AGX2 (GF12).
const AGX2_INSTRUCTIONS: usize = 136;

fn lines(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn num(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_else(|| panic!("{k}"))
}

fn program_of(p: &Value) -> Result<Program, String> {
    let code = hex(p["code"].as_str().unwrap());
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| num(p, "preamble_offset") as usize);
    decode_program(&code, preamble, num(p, "main_offset") as usize).map_err(|e| e.to_string())
}

fn check_disasm(program: &[vmlab_hv_agx::isa::Instr], mesa: &str, what: &str) {
    let ours: Vec<String> = program.iter().map(|i| i.disasm(i.offset)).collect();
    let theirs: Vec<&str> = mesa.lines().collect();
    assert_eq!(
        ours.len(),
        theirs.len(),
        "{what}: ours\n{}\nMesa's\n{mesa}",
        ours.join("\n")
    );
    for (o, t) in ours.iter().zip(&theirs) {
        assert_eq!(o.trim_end(), t.trim_end(), "{what}");
    }
}

fn spirv_val(words: &[u32], dir: &Path, n: usize) -> Result<(), String> {
    let path = dir.join(format!("m{n}.spv"));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let out = Command::new("spirv-val")
        .args(["--target-env", "vulkan1.0"])
        .arg(&path)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

fn spirv_val_present() -> bool {
    Command::new("spirv-val").arg("--version").output().is_ok()
}

// --- the references -------------------------------------------------------

/// What a point must give.
#[derive(Clone, Copy, Debug)]
enum Want {
    /// These 32 bits.
    Bits(u32),
    /// A float within a relative and an absolute tolerance, in a 32-bit
    /// float or in the low half as a half float; a NaN wants a NaN.
    Float {
        v: f64,
        half: bool,
        rel: f64,
        abs: f64,
    },
    /// The operation is undefined here in NIR.
    Undefined,
}

fn f16_bits(v: f32) -> u16 {
    // Round to nearest even, as the half of a result is.
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let man = b & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = man | 0x80_0000;
        let shift = (14 - e) as u32;
        let h = m >> shift;
        let rest = m & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        let up = rest > mid || (rest == mid && h & 1 == 1);
        return sign | (h + u32::from(up)) as u16;
    }
    let h = ((e as u32) << 10) | (man >> 13);
    let rest = man & 0x1fff;
    let up = rest > 0x1000 || (rest == 0x1000 && h & 1 == 1);
    sign | (h + u32::from(up)) as u16
}

fn f16_value(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let man = f32::from(h & 0x3ff);
    match exp {
        0 => sign * man * 2f32.powi(-24),
        31 if man == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        e => sign * (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    }
}

/// The value of an n-bit float source.
fn fval(bits: u32, n: u32) -> f32 {
    if n == 16 {
        f16_value(bits as u16)
    } else {
        f32::from_bits(bits)
    }
}

fn sx(v: u32, n: u32) -> i64 {
    if n == 16 {
        i64::from(v as u16 as i16)
    } else {
        i64::from(v as i32)
    }
}

fn mask(n: u32) -> u32 {
    if n == 32 { u32::MAX } else { (1 << n) - 1 }
}

/// An exact float result of an n-bit operation.
fn exact(v: f32, n: u32) -> Want {
    if n == 16 {
        Want::Bits(u32::from(f16_bits(v)))
    } else {
        Want::Bits(v.to_bits())
    }
}

/// A float result of a function whose rounding no source gives.
fn approx(v: f64, n: u32, rel: f64, abs: f64) -> Want {
    // Past the largest finite value of the width the result is infinite.
    let largest = if n == 16 {
        65504.0
    } else {
        f64::from(f32::MAX)
    };
    let v = if v.abs() > largest {
        v.signum() * f64::INFINITY
    } else {
        v
    };
    let (rel, abs) = if n == 16 {
        (rel.max(2e-3), abs.max(2e-3))
    } else {
        (rel, abs)
    };
    Want::Float {
        v,
        half: n == 16,
        rel,
        abs,
    }
}

/// The absolute tolerance of a sine or a cosine of an n-bit argument.
fn trig_abs(x: f32, n: u32) -> f64 {
    if n == 16 {
        2e-3 + f64::from(x.abs()) * 2f64.powi(-10)
    } else {
        2e-4
    }
}

/// The meaning of NIR operation `name` of `n` bits on sources `s`.
fn reference(name: &str, n: u32, s: [u32; 4]) -> Want {
    let m = mask(n);
    let [a, b, c] = [s[0] & m, s[1] & m, s[2] & m];
    let (sa, sb) = (sx(a, n), sx(b, n));
    let bits = |v: i64| Want::Bits(v as u32 & m);
    let boolean = |v: bool| Want::Bits(u32::from(v));
    let (fa, fb, fc) = (fval(a, n), fval(b, n), fval(c, n));
    let shift = s[1] & (n - 1);
    let msb = |v: u32| -> u32 {
        if v == 0 {
            u32::MAX
        } else {
            31 - v.leading_zeros()
        }
    };
    let smin = -(1i64 << (n - 1));
    let smax = (1i64 << (n - 1)) - 1;
    match name {
        "iadd" => bits(sa + sb),
        "isub" => bits(sa - sb),
        "imul" => bits(sa.wrapping_mul(sb)),
        "ineg" => bits(-sa),
        "iabs" => bits(sa.abs()),
        "ishl" => bits(i64::from(a) << shift),
        "ishr" => bits(sa >> shift),
        "ushr" => bits(i64::from(a >> shift)),
        "iand" => bits(i64::from(a & b)),
        "ior" => bits(i64::from(a | b)),
        "ixor" => bits(i64::from(a ^ b)),
        "inot" => bits(i64::from(!a)),
        "imin" => bits(sa.min(sb)),
        "imax" => bits(sa.max(sb)),
        "umin" => bits(i64::from(a.min(b))),
        "umax" => bits(i64::from(a.max(b))),
        "ieq" => boolean(a == b),
        "ine" => boolean(a != b),
        "ilt" => boolean(sa < sb),
        "ige" => boolean(sa >= sb),
        "ult" => boolean(a < b),
        "uge" => boolean(a >= b),
        "bcsel" => {
            if s[0] < s[1] {
                Want::Bits(b)
            } else {
                Want::Bits(c)
            }
        }
        "bit_count" => Want::Bits(a.count_ones()),
        "bitfield_reverse" => Want::Bits(a.reverse_bits() >> (32 - n)),
        "ufind_msb" => Want::Bits(msb(a)),
        "ifind_msb" => {
            let v = if sa < 0 { !a & m } else { a };
            Want::Bits(msb(v))
        }
        "find_lsb" => Want::Bits(if a == 0 { u32::MAX } else { a.trailing_zeros() }),
        "ubitfield_extract" | "ibitfield_extract" => {
            let (off, count) = (s[1] as i32, s[2] as i32);
            if count == 0 {
                return Want::Bits(0);
            }
            if off < 0 || count < 0 || off + count > n as i32 {
                return Want::Undefined;
            }
            let field = (u64::from(a) >> off) & ((1u64 << count) - 1);
            if name == "ibitfield_extract" {
                let shifted = (field << (64 - count)) as i64 >> (64 - count);
                bits(shifted)
            } else {
                bits(field as i64)
            }
        }
        "bitfield_insert" => {
            let (off, count) = (s[2] as i32, s[3] as i32);
            if count == 0 {
                return Want::Bits(a);
            }
            if off < 0 || count < 0 || off + count > n as i32 {
                return Want::Undefined;
            }
            let fm = (((1u64 << count) - 1) << off) as u32;
            Want::Bits(((a & !fm) | ((b << off) & fm)) & m)
        }
        "imul_high" => bits((sa * sb) >> n),
        "umul_high" => bits(((u64::from(a) * u64::from(b)) >> n) as i64),
        "iadd_sat" => bits((sa + sb).clamp(smin, smax)),
        "isub_sat" => bits((sa - sb).clamp(smin, smax)),
        "uadd_sat" => bits((i64::from(a) + i64::from(b)).min(i64::from(m))),
        "usub_sat" => bits((i64::from(a) - i64::from(b)).max(0)),
        "udiv" | "umod" if b == 0 => Want::Undefined,
        "udiv" => bits(i64::from(a / b)),
        "umod" => bits(i64::from(a % b)),
        "idiv" | "irem" | "imod" if sb == 0 || (sa == smin && sb == -1) => Want::Undefined,
        "idiv" => bits(sa / sb),
        "irem" => bits(sa % sb),
        "imod" => bits(
            sa.rem_euclid(sb)
                + if sb < 0 && sa.rem_euclid(sb) != 0 {
                    sb
                } else {
                    0
                },
        ),
        "uhadd" => bits((i64::from(a) + i64::from(b)) >> 1),
        "ihadd" => bits((sa + sb) >> 1),
        "urhadd" => bits((i64::from(a) + i64::from(b) + 1) >> 1),
        "irhadd" => bits((sa + sb + 1) >> 1),
        "isign" => bits(sa.signum()),
        "i2f32" => Want::Bits((sa as f32).to_bits()),
        "u2f32" => Want::Bits((a as f32).to_bits()),
        "i2f16" => Want::Bits(u32::from(f16_bits(sa as f32))),
        "u2f16" => Want::Bits(u32::from(f16_bits(a as f32))),
        "i2i16" | "u2u16" => Want::Bits(a & 0xffff),
        "i2i32" => Want::Bits(sa as u32),
        "u2u32" => Want::Bits(a),
        "fadd" => exact(fa + fb, n),
        "fsub" => exact(fa - fb, n),
        "fmul" => exact(fa * fb, n),
        "ffma" if n == 32 => exact(fa.mul_add(fb, fc), n),
        "ffma" => approx(f64::from(fa) * f64::from(fb) + f64::from(fc), n, 1e-3, 1e-3),
        "fneg" => exact(-fa, n),
        "fabs" => exact(fa.abs(), n),
        "fsat" => exact(if fa > 0.0 { fa.min(1.0) } else { 0.0 }, n),
        "fmin" => exact(fa.min(fb), n),
        "fmax" => exact(fa.max(fb), n),
        "feq" => boolean(fa == fb),
        "fneu" => boolean(fa != fb),
        "flt" => boolean(fa < fb),
        "fge" => boolean(fa >= fb),
        "ffloor" => exact(fa.floor(), n),
        "fceil" => exact(fa.ceil(), n),
        "ftrunc" => exact(fa.trunc(), n),
        "fround_even" => exact(fa.round_ties_even(), n),
        "ffract" => exact(fa - fa.floor(), n),
        "fsign" => exact(
            if fa > 0.0 {
                1.0
            } else if fa < 0.0 {
                -1.0
            } else {
                0.0
            },
            n,
        ),
        "frcp" => approx(1.0 / f64::from(fa), n, 4e-6, 0.0),
        "frsq" => approx(1.0 / f64::from(fa).sqrt(), n, 4e-6, 0.0),
        "fsqrt" => approx(f64::from(fa).sqrt(), n, 4e-6, 0.0),
        "fexp2" => approx(f64::from(fa).exp2(), n, 4e-6, 0.0),
        "flog2" => approx(f64::from(fa).log2(), n, 4e-6, 1e-6),
        // In 16 bits the phase x / 2pi has 11 significant bits, so the
        // error grows with the argument: about |x| * 2^-10 radians.
        "fsin" => approx(f64::from(fa).sin(), n, 0.0, trig_abs(fa, n)),
        "fcos" => approx(f64::from(fa).cos(), n, 0.0, trig_abs(fa, n)),
        // GLSL leaves pow undefined for x < 0, and for x = 0 with y <= 0.
        "fpow" if fa < 0.0 || (fa == 0.0 && fb <= 0.0) => Want::Undefined,
        "fpow" => approx(f64::from(fa).powf(f64::from(fb)), n, 1e-4, 1e-6),
        "fdiv" => approx(f64::from(fa) / f64::from(fb), n, 4e-6, 0.0),
        "f2i32" | "f2u32" | "f2i16" | "f2u16" => {
            let t = f64::from(fa).trunc();
            let (lo, hi) = match name {
                "f2i32" => (-2147483648.0, 2147483647.0),
                "f2u32" => (0.0, 4294967295.0),
                "f2i16" => (-32768.0, 32767.0),
                _ => (0.0, 65535.0),
            };
            if fa.is_nan() || t < lo || t > hi {
                Want::Undefined
            } else {
                let width = if name.ends_with("16") { 16 } else { 32 };
                Want::Bits(t as i64 as u32 & mask(width))
            }
        }
        "f2f16" | "f2f16_rtne" => Want::Bits(u32::from(f16_bits(fa))),
        "f2f16_rtz" => {
            let h = f16_bits(fa);
            // Toward zero: one step back where nearest rounded away.
            let h = if f16_value(h).abs() > fa.abs() {
                h - 1
            } else {
                h
            };
            Want::Bits(u32::from(h))
        }
        "f2f32" => Want::Bits(fa.to_bits()),
        "fisfinite" => boolean(fa.is_finite()),
        "fisnormal" => {
            let normal = if n == 16 {
                let e = (a >> 10) & 0x1f;
                e != 0 && e != 31
            } else {
                fa.is_normal()
            };
            boolean(normal)
        }
        _ => panic!("no reference for {name} {n}"),
    }
}

/// The meaning of a control flow program on its sources.
fn reference_cf(name: &str, s: [u32; 4]) -> Want {
    let [a, b, c, _] = s;
    let r = match name {
        "if_else" => {
            if a < b {
                a.wrapping_add(1)
            } else {
                b.wrapping_mul(3)
            }
        }
        "if_only" => {
            if a & 1 != 0 {
                a ^ b
            } else {
                a
            }
        }
        "if_nested" => {
            if a & 1 != 0 {
                if b & 2 != 0 {
                    a.wrapping_add(b)
                } else {
                    a.wrapping_sub(b)
                }
            } else {
                c
            }
        }
        "if_float" => {
            if ((a & 0xffff) as f32) < ((b & 0xffff) as f32) * 0.5 {
                a
            } else {
                b ^ c
            }
        }
        "loop_count" => (0..a & 7).fold(0u32, |r, i| r.wrapping_add(b ^ i)),
        "loop_continue" => (0..a & 15)
            .filter(|i| i & 1 == 0)
            .fold(c, |r, i| r.wrapping_add(i.wrapping_mul(b))),
        "loop_nested" => {
            let mut r = 0u32;
            for i in 0..a & 3 {
                for j in 0..b & 3 {
                    r = r.wrapping_mul(3).wrapping_add(i + 2 * j).wrapping_add(c);
                }
            }
            r
        }
        "loop_in_if" => {
            let mut r = a & 0xffff;
            if b & 1 != 0 {
                while r > 100 {
                    r = (r >> 1) ^ (c & 0xf);
                }
            }
            r
        }
        "loop_break_nested" => {
            let mut r = 0u32;
            for i in 0..16 {
                if i >= a & 15 {
                    if b & 1 != 0 {
                        break;
                    }
                    r += 100;
                }
                r += i;
            }
            r
        }
        _ => panic!("no reference for {name}"),
    };
    Want::Bits(r)
}

/// The uniforms of the points of a program: four sets, chosen for its kind.
fn uniform_sets(kind: &str, name: &str, n: u32) -> Vec<[u32; 4]> {
    let float_op = name.starts_with('f') && name != "find_lsb";
    if kind == "cf" {
        return vec![
            [5, 3, 7, 4],
            [12, 6, 0x1234, 0],
            [0xfff3, 0x8000_0001, 99, 1],
            [0x00ff_00ff, 2, 0xffff, 7],
        ];
    }
    let f = |v: f32| -> u32 {
        if n == 16 {
            u32::from(f16_bits(v))
        } else {
            v.to_bits()
        }
    };
    if float_op {
        // Float sources as bits: the pixel adds a few units in the last
        // place, so every point is a different value.
        return vec![
            [f(1.5), f(-2.25), f(0.75), 0],
            [f(100.0), f(0.0625), f(-3.0), 0],
            [f(-0.5), f(7.0), f(2.5), 0],
            [f(3.0), f(3.0), f(-1.0), 0],
        ];
    }
    match name {
        "ubitfield_extract" | "ibitfield_extract" => {
            vec![
                [0xdead_beef, 3, 5, 0],
                [0x8765_4321, 1, 9, 0],
                [0xffff_0f0f, 0, 0, 0],
                [0x1234_5678, 8, 4, 0],
            ]
        }
        "bitfield_insert" => {
            vec![
                [0xdead_beef, 0x5, 3, 4],
                [0, 0xffff, 1, 6],
                [0xffff_ffff, 0, 0, 0],
                [0x1234_5678, 0x3c, 8, 2],
            ]
        }
        _ if n == 16 => vec![
            [5, 3, 7, 4],
            [0xfff0, 0x8000, 0x7ff0, 9],
            [100, 0x5678, 2, 12],
            [0xbeef, 1, 9, 3],
        ],
        _ => vec![
            [5, 3, 7, 4],
            [0xffff_fff0, 0x8000_0000, 0x7fff_fff0, 9],
            [100, 0x1234_5678, 2, 31],
            [0xdead_beef, 1, 17, 3],
        ],
    }
}

const PIXELS: [(u32, u32); 4] = [(0, 0), (1, 0), (3, 5), (7, 2)];

/// The 32 bits of component x and whether y, z and w are 0.
fn run(t: &Translation, u: [u32; 4], x: u32, y: u32) -> Result<[u32; 4], String> {
    let mut uniforms = vec![0u32; t.interface.uniform_halves.div_ceil(2).max(6) as usize];
    uniforms[2..6].copy_from_slice(&u);
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no image access") };
    let env = Env {
        frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        sample: &exec::no_samples,
        vertex: [0; 2],
        push: &[],
        memory: &exec::no_memory,
    };
    let fx = exec::run(&t.spirv, &env).map_err(|e| e.to_string())?;
    fx.outputs
        .get(&0)
        .copied()
        .ok_or_else(|| "no output for rt 0".into())
}

fn matches(want: Want, got: u32) -> bool {
    match want {
        Want::Bits(b) => b == got,
        Want::Undefined => true,
        Want::Float { v, half, rel, abs } => {
            if half && got >> 16 != 0 {
                return false;
            }
            let g = f64::from(if half {
                f16_value(got as u16)
            } else {
                f32::from_bits(got)
            });
            if v.is_nan() {
                return g.is_nan();
            }
            if v.is_infinite() || g.is_infinite() {
                return v == g;
            }
            (g - v).abs() <= abs + rel * v.abs()
        }
    }
}

/// Check E for one program: the checked and the skipped points.
fn check_result(t: &Translation, p: &Value, what: &str) -> (usize, usize) {
    let kind = p["kind"].as_str().unwrap();
    let name = p["name"].as_str().unwrap();
    let n = num(p, "bits") as u32;
    // What the program computes: NIR's meaning, except where Mesa's compiler
    // writes the 32-bit program for the 16-bit operation.
    let n_meant = if WRITTEN_AS_32.contains(&name) { 32 } else { n };
    let (mut checked, mut skipped) = (0, 0);
    for u in uniform_sets(kind, name, n) {
        for (x, y) in PIXELS {
            let s = [
                u[0].wrapping_add(x),
                u[1].wrapping_add(y),
                u[2].wrapping_add(x).wrapping_add(y),
                u[3],
            ];
            let want = if kind == "cf" {
                reference_cf(name, s)
            } else {
                reference(name, n_meant, s)
            };
            if matches!(want, Want::Undefined) {
                skipped += 1;
                continue;
            }
            let out = run(t, u, x, y).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(
                matches(want, out[0]),
                "{what} at ({x}, {y}) with {u:#x?}: sources {s:#x?}, got {:#x}, want {want:?}",
                out[0]
            );
            assert_eq!(&out[1..], &[0, 0, 0], "{what}: components y, z, w");
            checked += 1;
        }
    }
    (checked, skipped)
}

/// The 16-bit operations for which Mesa's compiler at the pin writes, byte
/// for byte, its 32-bit program: `ifind_msb` of `u2u16(x)` comes out as
/// `ifind_msb(x)`, so a negative 16-bit source whose 32-bit value is positive
/// gives the 32-bit answer (0xfff0 gives 15, where NIR's meaning is 3). The
/// translator is checked against what the code means; the harness asserts
/// that the two programs are the same bytes.
const WRITTEN_AS_32: &[&str] = &["ifind_msb"];

fn bindings() -> Bindings {
    Bindings {
        planes: false,
        tile_place: None,
        tile_before: Vec::new(),
        textures: vec![],
        tile: vec![(0, 0)],
        samples: 1,
        varyings: Vec::new(),
        uvs_point_size: None,
        uvs_layer: None,
        uvs_clip: None,
        position: Default::default(),
        uvs_outputs: 0,
        uvs_halves: None,
        places: None,
        uvs_varyings: false,
        float_targets: Vec::new(),
        half_targets: Vec::new(),
        packed_float_targets: Vec::new(),
        packed_unorm_targets: Vec::new(),
        sint_targets: Vec::new(),
        target_components: Vec::new(),
        local_size: [0; 3],
        heap_samplers: 0,
        pixel_samplers: Vec::new(),
        nearest: Default::default(),
        cubic: Default::default(),
        bound_samplers: 0,
        images: Vec::new(),
        image_loads: Vec::new(),
        local_bytes: 0,
        address_images: Vec::new(),
        computed: Default::default(),
        missed_keys: false,
        table_classes: Vec::new(),
        computed_pbes: Vec::new(),
        call_words: false,
        copies_apart: false,
        tile_threads: false,
        quads: false,
        computed_loads: Vec::new(),
        count_steps: false,
        imageblock: None,
        point_coord: Default::default(),
        null_textures: Vec::new(),
        native_halves: false,
        native_half_fma: false,
        bound_textures: Vec::new(),
        zs_tests: None,
        mark_writes: false,
        image_words: false,
        resumes: false,
        uniform_values: Vec::new(),
    }
}

#[test]
fn every_generated_program_translates_and_computes_its_meaning() {
    let corpus = lines("alu.jsonl");
    let validator = spirv_val_present();
    let dir = std::env::temp_dir().join(format!("vmlab-hv-agx-alu-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mut instructions, mut checked, mut skipped) = (0, 0, 0);
    let mut validated = 0;
    let mut failures = Vec::new();
    let mut flow = 0;

    for name in WRITTEN_AS_32 {
        let code = |bits: u64| {
            corpus
                .iter()
                .find(|p| p["kind"] == "alu" && p["name"] == *name && p["bits"] == bits)
                .map(|p| p["code"].clone())
                .unwrap_or_else(|| panic!("{name} {bits}"))
        };
        assert_eq!(
            code(16),
            code(32),
            "{name}: the 16-bit program is not the 32-bit one"
        );
    }
    for p in &corpus {
        let what = format!(
            "{} {} {}",
            p["kind"].as_str().unwrap(),
            p["name"].as_str().unwrap(),
            num(p, "bits")
        );
        // S and D.
        let program = program_of(p).unwrap_or_else(|e| panic!("{what}: {e}"));
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), &what);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), &what);
        let all: Vec<_> = program
            .preamble
            .iter()
            .flatten()
            .chain(&program.main)
            .collect();
        instructions += all.len();
        if all.iter().any(|i| {
            matches!(
                i.op,
                Op::PopExec
                    | Op::IfIcmp
                    | Op::IfFcmp
                    | Op::ElseIcmp
                    | Op::ElseFcmp
                    | Op::WhileIcmp
                    | Op::WhileFcmp
                    | Op::UpdateExec
                    | Op::JmpAny
                    | Op::JmpNone
            )
        }) {
            flow += 1;
        }
        // T.
        let t = match translate(&program, Stage::Fragment, &bindings()) {
            Ok(t) => t,
            Err(e) => {
                failures.push(format!("{what}: {e}"));
                continue;
            }
        };
        assert_eq!(t.interface.outputs.len(), 1, "{what}");
        assert_eq!(t.interface.outputs[0].class, Class::Uint, "{what}");
        // V.
        if validator {
            validated += 1;
            if let Err(e) = spirv_val(&t.spirv, &dir, validated) {
                failures.push(format!("{what}: spirv-val: {e}"));
                continue;
            }
        }
        // E.
        let (c, s) = check_result(&t, p, &what);
        assert!(c > 0, "{what}: no point checked");
        checked += c;
        skipped += s;
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "GZ8 harness: {} programs ({flow} with loops or branches), {instructions} instructions decoded and matched to Mesa's disassembly",
        corpus.len()
    );
    println!(
        "E: {checked} points checked, {skipped} skipped where NIR leaves the result undefined"
    );
    if validator {
        println!("spirv-val: {validated} modules accepted for Vulkan 1.0");
    } else {
        println!("spirv-val: skipped, the tool is not installed on this host");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(corpus.len(), PROGRAMS);
}

#[test]
fn every_swept_encoding_the_table_decodes_prints_as_mesa_prints_it() {
    let table: BTreeSet<&str> = Op::all().map(display).collect();
    let (mut matched, mut hints) = (0, 0);
    let mut outside: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    for p in lines("encodings.jsonl") {
        let code = hex(p["bytes"].as_str().unwrap());
        let line = p["line"].as_str().unwrap();
        let mnemonic = line[28..]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        match decode_one(&code, 0) {
            Ok(i) => {
                let ours = i.disasm(0);
                if ours.trim_end() != line.trim_end() || i.len() != code.len() {
                    failures.push(format!("ours  {ours}\nMesa's {line}"));
                } else {
                    matched += 1;
                }
            }
            Err(_) if line.contains("# missing hint") => hints += 1,
            Err(e) => {
                if table.contains(mnemonic.as_str()) && !NARROWER.contains(&mnemonic.as_str()) {
                    failures.push(format!("refused {line}: {e}"));
                }
                *outside.entry(mnemonic).or_default() += 1;
            }
        }
    }
    println!(
        "encodings: {matched} matched Mesa's line, {hints} refused for a source with no hint, outside the table: {outside:?}"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(matched > 1500, "{matched}");
}

/// Mnemonics of the table whose rows are narrower than AGX2 on purpose:
/// `imgwblk` takes only the form Mesa's end-of-tile programs write (GZ6),
/// and `mov`, `csel` and `load` share their display with instructions
/// outside it (`load` of a texture or sampler state slot, GZ10).
const NARROWER: &[&str] = &["imgwblk", "mov", "csel", "load"];

fn display(op: Op) -> &'static str {
    match op {
        Op::Ldimm16 | Op::Ldimm32 => "ldimm",
        Op::Mfsr | Op::UniformStore => "mov",
        Op::IfIcmp | Op::IfFcmp => "if",
        Op::ElseIcmp | Op::ElseFcmp => "else",
        Op::WhileIcmp | Op::WhileFcmp => "while",
        Op::Icsel | Op::Fcsel => "csel",
        Op::CallReg => "call",
        o => o.name(),
    }
}

#[test]
fn the_instructions_the_corpora_reach() {
    let mut reached: BTreeMap<&'static str, usize> = BTreeMap::new();
    for (file, kind) in [("bg_eot.jsonl", "bg_eot"), ("alu.jsonl", "alu")] {
        for p in lines(file) {
            let program = program_of(&p).unwrap_or_else(|e| panic!("{kind}: {e}"));
            for i in program.preamble.iter().flatten().chain(&program.main) {
                *reached.entry(i.op.name()).or_default() += 1;
            }
        }
    }
    let table: Vec<&str> = Op::all().map(Op::name).collect();
    let unreached: Vec<&str> = table
        .iter()
        .copied()
        .filter(|n| !reached.contains_key(n))
        .collect();
    println!(
        "GU6: {} of the {AGX2_INSTRUCTIONS} instructions of AGX2 are reached by the programs of Mesa's GL driver in the corpora: {reached:?}",
        reached.len()
    );
    println!(
        "GU6: {} instructions of the table are decoded but reached by no program (D): {unreached:?}",
        unreached.len()
    );
    assert!(reached.len() >= 45, "{}", reached.len());
}

/// E fails for a program that computes something else: the `iadd` program
/// checked as `isub`, and a loop checked as another loop.
#[test]
fn the_result_check_catches_a_program_of_another_operation() {
    let corpus = lines("alu.jsonl");
    let find = |kind: &str, name: &str| {
        corpus
            .iter()
            .find(|p| p["kind"] == kind && p["name"] == name && p["bits"] == 32)
            .unwrap_or_else(|| panic!("{name}"))
            .clone()
    };
    for (kind, real, other) in [
        ("alu", "iadd", "isub"),
        ("cf", "loop_count", "loop_continue"),
    ] {
        let p = find(kind, real);
        let program = program_of(&p).unwrap();
        let t = translate(&program, Stage::Fragment, &bindings()).unwrap();
        let mut mutant = p.clone();
        mutant["name"] = Value::from(other);
        let caught = std::panic::catch_unwind(|| check_result(&t, &mutant, "mutant"));
        assert!(caught.is_err(), "{real} passed as {other}");
    }
}

/// GZ28y: the conversions between a half and a float are exact on every
/// half and round a float to nearest even, subnormal halves included: the
/// translator writes them in integer operations, where `unpackHalf2x16`
/// and `packHalf2x16` left the rounding and the subnormals to the host
/// (dEQP's `precision_fp16_storage16b`, `atan2_y_subnormal` and
/// `inverse`). Mesa's `f2f32` of 16 bits on all 65,536 halves, and its
/// `f2f16` of 32 bits on the floats about every edge of the half: the
/// subnormal halves and the boundary of the normal ones, the ties of
/// each, and the largest finite half and the step to the infinity.
#[test]
fn a_half_converts_exactly_and_a_float_to_the_nearest_even_half() {
    let program = |name: &str, bits: u64| {
        let p = lines("alu.jsonl")
            .into_iter()
            .find(|p| p["name"] == name && num(p, "bits") == bits)
            .unwrap_or_else(|| panic!("no {name} of {bits} bits"));
        let program = program_of(&p).unwrap();
        let native = Bindings {
            native_halves: true,
            ..bindings()
        };
        // G2271: written out, and as the host's own conversion.
        [bindings(), native].map(|b| translate(&program, Stage::Fragment, &b).unwrap())
    };
    let widen = program("f2f32", 16);
    for h in 0..=u16::MAX {
        let want = f16_value(h);
        for widen in &widen {
            let got = run(widen, [u32::from(h), 0, 0, 0], 0, 0).unwrap()[0];
            if want.is_nan() {
                assert!(f32::from_bits(got).is_nan(), "{h:#06x}: {got:#x}");
            } else {
                assert_eq!(got, want.to_bits(), "{h:#06x}");
            }
        }
    }
    let narrow = program("f2f16", 32);
    let mut floats = Vec::new();
    // Every exponent about the halves', each with mantissas at the ties
    // of every shift and beside them.
    for e in 95u32..=145 {
        for m in [
            0u32, 1, 0xfff, 0x1000, 0x1001, 0x2000, 0x3000, 0x40_0000, 0x40_0001, 0x3f_ffff,
            0x7f_ffff, 0x7f_e000, 0x7f_f000, 0x7f_efff,
        ] {
            floats.push((e << 23) | m);
        }
        for shift in 1..24 {
            let tie = 1u32 << (shift - 1);
            for m in [
                tie,
                tie - 1,
                tie + 1,
                (1 << shift) | tie,
                (3 << shift) | tie,
            ] {
                floats.push((e << 23) | (m & 0x7f_ffff));
            }
        }
    }
    // The largest finite half (65504), the last float that rounds to it
    // and the first that rounds to the infinity (65520).
    floats.extend([65504f32, 65519.996, 65520.0, 1e9, f32::INFINITY].map(f32::to_bits));
    // And floats spread over every exponent.
    let mut x = 0x1234_5678u32;
    for _ in 0..20_000 {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        floats.push(x);
    }
    for f in floats {
        for v in [f, f | 0x8000_0000] {
            let value = f32::from_bits(v);
            for narrow in &narrow {
                let got = run(narrow, [v, 0, 0, 0], 0, 0).unwrap()[0];
                if value.is_nan() {
                    assert!(
                        got >> 16 == 0 && f16_value(got as u16).is_nan(),
                        "{v:#x}: {got:#x}"
                    );
                } else {
                    let want = u32::from(f16_bits(value));
                    assert_eq!(got, want, "{v:#x} ({value:e})");
                }
            }
        }
    }
}

/// The translation of Mesa's program of `name` of `bits` bits, as a
/// fragment program.
fn corpus_program(name: &str, bits: u64) -> Translation {
    let p = lines("alu.jsonl")
        .into_iter()
        .find(|p| p["name"] == name && num(p, "bits") == bits)
        .unwrap_or_else(|| panic!("no {name} of {bits} bits"));
    translate(&program_of(&p).unwrap(), Stage::Fragment, &bindings()).unwrap()
}

/// GZ31p (M5): the half nearest `a * b + c` of three halves, rounded once.
/// The product is exact in a double and the sum's error is Knuth's
/// two-sum; the sum rounded to odd in a double and then in a float keeps
/// what a rounding to the nearest half needs.
fn fused_half(a: u16, b: u16, c: u16) -> u16 {
    let (a, b, c) = (
        f64::from(f16_value(a)),
        f64::from(f16_value(b)),
        f64::from(f16_value(c)),
    );
    let p = a * b;
    let s = p + c;
    if !s.is_finite() {
        return f16_bits(s as f32);
    }
    let bb = s - p;
    let err = (p - (s - bb)) + (c - bb);
    let odd64 = |x: f64, err: f64| -> f64 {
        if err == 0.0 || x.to_bits() & 1 == 1 {
            return x;
        }
        let away = (x < 0.0) == (err < 0.0);
        f64::from_bits(if away {
            x.to_bits() + 1
        } else {
            x.to_bits() - 1
        })
    };
    let s = odd64(s, err);
    let f = s as f32;
    let rest = s - f64::from(f);
    let f = if rest == 0.0 || f.to_bits() & 1 == 1 {
        f
    } else if (f < 0.0) == (rest < 0.0) {
        f32::from_bits(f.to_bits() + 1)
    } else {
        f32::from_bits(f.to_bits() - 1)
    };
    f16_bits(f)
}

/// GZ31p (M5): a 16-bit `ffma` (the AGX's `hfma`) rounds the exact
/// `a * b + c` to the nearest half once, as dEQP's `opfma.fp16` of `rte`
/// wants, not the float fma's sum again: the sum of `1 + 2^-10` and the
/// product of `1 + 2^-10` and `(1 - 2^-10) 2^-11` is
/// `1 + 2^-10 + 2^-11 - 2^-31`, just short of the midpoint after
/// `1 + 2^-10`, which a float rounds onto the midpoint and the half then
/// to even, `1 + 2^-9`. Then a sweep of triples by a fixed generator
/// against the reference.
#[test]
fn a_half_fma_rounds_the_exact_value_once() {
    let fma = corpus_program("ffma", 16);
    let h = |v: f32| f16_bits(v);
    let (a, b, c) = (
        h(1.0 + 2f32.powi(-10)),
        h((1.0 - 2f32.powi(-10)) * 2f32.powi(-11)),
        h(1.0 + 2f32.powi(-10)),
    );
    assert_eq!(f16_value(b), (1.0 - 2f32.powi(-10)) * 2f32.powi(-11));
    let float = f16_bits(f16_value(a).mul_add(f16_value(b), f16_value(c)));
    assert_eq!(float, 0x3c02, "through a float fma");
    assert_eq!(fused_half(a, b, c), 0x3c01, "the reference");
    let got = run(&fma, [u32::from(a), u32::from(b), u32::from(c), 0], 0, 0).unwrap()[0];
    assert_eq!(got, 0x3c01, "the translation");
    // G1613: and as the host's own fma of halves, in fewer words.
    let program = program_of(
        &lines("alu.jsonl")
            .into_iter()
            .find(|p| p["name"] == "ffma" && num(p, "bits") == 16)
            .unwrap(),
    );
    let one = Bindings {
        native_halves: true,
        native_half_fma: true,
        ..bindings()
    };
    let one = translate(&program.unwrap(), Stage::Fragment, &one).unwrap();
    assert!(one.spirv.len() < fma.spirv.len());
    let fma_khr = u32::from(vmlab_hv_agx::spirv::op::FMA_KHR);
    let has = |w: &&[u32]| w[0] & 0xffff == fma_khr;
    assert_eq!(
        instructions(&one.spirv).iter().filter(|w| has(w)).count(),
        1
    );
    let mut x = 0x2468_ace1u32;
    let mut next = || {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (x >> 16) as u16
    };
    let mut fixed = 0;
    for _ in 0..20_000 {
        let (a, b, c) = (next(), next(), next());
        let want = fused_half(a, b, c);
        let of = |t| run(t, [u32::from(a), u32::from(b), u32::from(c), 0], 0, 0).unwrap()[0];
        let got = of(&fma);
        if !f16_value(want).is_nan() {
            assert_eq!(
                of(&one),
                u32::from(want),
                "fma({a:#06x}, {b:#06x}, {c:#06x})"
            );
        }
        if f16_value(want).is_nan() {
            assert!(
                f16_value(got as u16).is_nan(),
                "{a:#x} {b:#x} {c:#x}: {got:#x}"
            );
            continue;
        }
        let float = f16_bits(f16_value(a).mul_add(f16_value(b), f16_value(c)));
        fixed += usize::from(float != want);
        assert_eq!(got, u32::from(want), "fma({a:#06x}, {b:#06x}, {c:#06x})");
    }
    eprintln!("{fixed} of the triples round differently through a float fma");
}

/// G2050 (card #3484), mark TR: an `hfma` whose first source is a uniform of
/// 32 bits multiplies by the float it holds, not by its low half. The
/// program is Mesa's, its first source made the uniform that it loads it
/// from. G2396 (card #3580), mark TR: so does one whose second source is such a
/// uniform, here the fourth word of the uniforms, which the program does not
/// load by itself.
#[test]
fn a_half_fma_takes_a_uniform_of_32_bits() {
    let p = lines("alu.jsonl")
        .into_iter()
        .find(|p| p["name"] == "ffma" && num(p, "bits") == 16)
        .unwrap();
    let program = program_of(&p).unwrap();
    let at = program.main.iter().position(|i| i.op == Op::Hfma).unwrap();
    // The lowest uniform that the program loads is its first word.
    let uniform = program.main[..at]
        .iter()
        .flat_map(|i| i.srcs.iter())
        .filter(|s| s.kind == Kind::Uniform)
        .min_by_key(|s| s.value)
        .unwrap()
        .value;
    let with = |source: usize, uniform| {
        let mut program = program.clone();
        let source = &mut program.main[at].srcs[source];
        (source.kind, source.value, source.size) = (Kind::Uniform, uniform, 32);
        source.hint = Hint::None;
        translate(&program, Stage::Fragment, &bindings()).unwrap()
    };
    let (first, second) = (with(0, uniform), with(1, uniform + 6));
    let [b, c] = [2.0f32, 0.5].map(f16_bits);
    for a in [0.4f32, 0.06, 3.0] {
        let u = [a.to_bits(), u32::from(b), u32::from(c), 0];
        let got = f16_value(run(&first, u, 0, 0).unwrap()[0] as u16);
        assert_eq!(got, f16_value(f16_bits(a * 2.0 + 0.5)), "{a}");
        let u = [u32::from(b), 0, u32::from(c), a.to_bits()];
        let got = f16_value(run(&second, u, 0, 0).unwrap()[0] as u16);
        assert_eq!(got, f16_value(f16_bits(a * 2.0 + 0.5)), "second, {a}");
    }
}

/// The program of the corpus for `name` in `bits` bits, with `change` made to
/// its instruction `op`.
fn changed(
    name: &str,
    bits: u64,
    op: Op,
    change: impl Fn(&mut vmlab_hv_agx::isa::Instr),
) -> Translation {
    let p = lines("alu.jsonl")
        .into_iter()
        .find(|p| p["name"] == name && num(p, "bits") == bits)
        .unwrap();
    let mut program = program_of(&p).unwrap();
    change(program.main.iter_mut().find(|i| i.op == op).unwrap());
    translate(&program, Stage::Fragment, &bindings()).unwrap()
}

/// G2831 (card #3680): `hadd`, `hmul` and `hfma` clamp a source whose `sat` is
/// set to 0 to 1, after its sign is changed, and take a NaN as 0. A real M1
/// does so (`clamp_*` of `hv/scripts/macos-m1-bits`).
#[test]
fn a_half_source_with_a_clamp_is_0_to_1() {
    let clamp = |v: f32| if v > 0.0 { v.min(1.0) } else { 0.0 };
    let values = [0.25f32, -0.5, 3.0, -7.0, 0.0, 1.0, f32::INFINITY, f32::NAN];
    for neg in [false, true] {
        let with = |name, op| {
            changed(name, 16, op, |i| {
                for s in &mut i.srcs {
                    (s.neg, s.sat) = (neg, true);
                }
            })
        };
        let (add, mul, fma) = (
            with("fadd", Op::Hadd),
            with("fmul", Op::Hmul),
            with("ffma", Op::Hfma),
        );
        for (a, b, c) in values
            .iter()
            .flat_map(|a| values.iter().map(move |b| (*a, *b, 0.75f32)))
        {
            let u = [a, b, c, 0.0].map(|v| u32::from(f16_bits(v)));
            let [a, b, c] = [a, b, c].map(|v| clamp(if neg { -v } else { v }));
            let of = |t| f16_value(run(t, u, 0, 0).unwrap()[0] as u16);
            assert_eq!(of(&add), a + b, "{a} + {b}");
            assert_eq!(of(&mul), a * b, "{a} * {b}");
            assert_eq!(of(&fma), a * b + c, "{a} * {b} + {c}");
        }
    }
}

/// `ins` with its flag `name` set.
fn set_flag(ins: &mut vmlab_hv_agx::isa::Instr, name: &str) {
    let flag = ins.mods.iter_mut().find(|(n, _)| *n == name);
    flag.unwrap_or_else(|| panic!("no flag {name}")).1 = 1;
}

/// G2830 (card #3680): an `ffma` with its flag `pow` gives the third source the
/// sign and the special values of the power of the first two. The numbers are
/// those that a real M1 gives (`pow_*` of `hv/scripts/macos-m1-bits`).
#[test]
fn an_ffma_with_its_pow_flag_ends_a_power() {
    let t = changed("ffma", 32, Op::Ffma, |i| set_flag(i, "pow"));
    let of = |x: f32, y: f32, z: f32| {
        f32::from_bits(run(&t, [x, y, z, 0.0].map(f32::to_bits), 0, 0).unwrap()[0])
    };
    let (inf, nan, small) = (f32::INFINITY, f32::NAN, f32::from_bits(1000));
    let z = 5.0;
    for (x, y, want) in [
        // One.
        (1.0, nan, 1.0),
        (1.0, 7.0, 1.0),
        (nan, 0.0, 1.0),
        (3.0, -0.0, 1.0),
        (-3.0, small, 1.0),
        (-1.0, inf, 1.0),
        (-1.0, -inf, 1.0),
        // The first source.
        (3.0, 1.0, 3.0),
        (-3.0, 1.0, -3.0),
        (inf, 1.0, inf),
        // The third with the sign of an odd power.
        (-3.0, 3.0, -z),
        (-3.0, -5.0, -z),
        (-0.0, 3.0, -z),
        (-inf, 3.0, -z),
        (-small, 3.0, -z),
        (-3.0, 2.0, z),
        (-3.0, -4.0, z),
        (-3.0, 16_777_216.0, z),
        (3.0, 3.0, z),
        // No power.
        (-3.0, 0.5, nan),
        (-3.0, -2.5, nan),
        // The third.
        (-0.0, 0.5, z),
        (-small, 0.5, z),
        (-inf, 0.5, z),
        (-3.0, inf, z),
        (3.0, 0.5, z),
        (nan, 1.0, z),
        (nan, 3.0, z),
        (-3.0, nan, z),
    ] {
        let got = of(x, y, z);
        assert!(
            got == want || got.is_nan() && want.is_nan(),
            "{x} to the {y}: {got}, not {want}"
        );
    }
    assert_eq!(of(3.0, 2.0, small).to_bits(), 0, "a denormal result");
}

/// G2832 (card #3680): an `fmul` with its flag `quotient` clears the last bit
/// of the product before it rounds it to a half, as a real M1 does (`tie` of
/// `hv/scripts/macos-m1-bits`). A result of 32 bits keeps the bit.
#[test]
fn an_fmul_with_its_quotient_flag_rounds_a_half_without_the_last_bit() {
    let of = |size: u8, flag: bool, a: u32| {
        let t = changed("fmul", 32, Op::Fmul, |i| {
            i.dests[0].size = size;
            if flag {
                set_flag(i, "quotient");
            }
        });
        run(&t, [a, 1.0f32.to_bits(), 0, 0], 0, 0).unwrap()[0]
    };
    // The middle of the halves 0x3c00 and 0x3c01, and that of 0x3c01 and
    // 0x3c02.
    let (first, second) = (0x3f80_1000, 0x3f80_3000);
    for (a, plain, quotient) in [
        (first - 1, 0x3c00, 0x3c00),
        (first, 0x3c00, 0x3c00),
        (first + 1, 0x3c01, 0x3c00),
        (first + 2, 0x3c01, 0x3c01),
        (second - 1, 0x3c01, 0x3c01),
        (second, 0x3c02, 0x3c02),
        (second + 1, 0x3c02, 0x3c02),
    ] {
        assert_eq!(of(16, false, a) & 0xffff, plain, "{a:#x}");
        assert_eq!(of(16, true, a) & 0xffff, quotient, "{a:#x}, a quotient");
        assert_eq!(of(32, true, a), a, "{a:#x} in 32 bits");
    }
}

/// GZ31w (R3): a float operation of 32 bits flushes a denormal result to
/// the zero of its sign, as the AGX does, and Mesa's `fmax` (an `fcmpsel`
/// and then an `fadd` of -0.0, `agx_nir_lower_fminmax.c`) relies on it:
/// dEQP's `denorm_max_denorm_flush_to_zero` wants 0 of the maximum of two
/// denormals. A normal result is kept, the least normal float included,
/// and a 16-bit result keeps a subnormal half.
#[test]
fn a_32_bit_float_result_flushes_its_denormals() {
    let den = 0x0000_03f0u32;
    let one = 1.0f32.to_bits();
    let fmax = corpus_program("fmax", 32);
    let got = run(&fmax, [den, den, 0, 0], 0, 0).unwrap()[0];
    assert_eq!(got & 0x7fff_ffff, 0, "fmax of two denormals: {got:#x}");
    let fmul = corpus_program("fmul", 32);
    let got = run(&fmul, [den, one, 0, 0], 0, 0).unwrap()[0];
    assert_eq!(got & 0x7fff_ffff, 0, "a denormal times 1: {got:#x}");
    let got = run(&fmul, [(-f32::from_bits(den)).to_bits(), one, 0, 0], 0, 0).unwrap()[0];
    assert_eq!(got, 0x8000_0000, "a negative denormal times 1: {got:#x}");
    let least = f32::MIN_POSITIVE.to_bits();
    assert_eq!(run(&fmul, [least, one, 0, 0], 0, 0).unwrap()[0], least);
    let fadd = corpus_program("fadd", 32);
    let got = run(&fadd, [1.5f32.to_bits(), 2.25f32.to_bits(), 0, 0], 0, 0).unwrap()[0];
    assert_eq!(f32::from_bits(got), 3.75);
    let hmul = corpus_program("fmul", 16);
    let half_one = u32::from(f16_bits(1.0));
    assert_eq!(run(&hmul, [1, half_one, 0, 0], 0, 0).unwrap()[0], 1);
}

/// The instructions of a module after its header.
fn instructions(words: &[u32]) -> Vec<&[u32]> {
    let mut out = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let n = (words[i] >> 16) as usize;
        out.push(&words[i..i + n]);
        i += n;
    }
    out
}

/// `words` with each GLSL `Fma` an `OpFMul` and an `OpFAdd`, as a host
/// whose `Fma` is not fused runs it (RADV on a chip that prefers
/// `v_mad_f32`).
fn split_fma(words: &[u32]) -> Vec<u32> {
    use vmlab_hv_agx::spirv::{num, op};
    let mut out = words[..5].to_vec();
    for w in instructions(words) {
        if w[0] & 0xffff == u32::from(op::EXT_INST) && w.len() == 8 && w[4] == num::GLSL_FMA {
            let t = out[3];
            out[3] += 1;
            out.extend([(5 << 16) | u32::from(op::F_MUL), w[1], t, w[5], w[6]]);
            out.extend([(5 << 16) | u32::from(op::F_ADD), w[1], w[2], t, w[7]]);
        } else {
            out.extend_from_slice(w);
        }
    }
    out
}

/// GZ31w (M5): the AGX's `ffma` is fused, and a host whose `Fma` is a
/// multiply and an add rounds the product: dEQP's
/// `opfma.fp32.vec3.undef.denorm_flush.float_controls` failed on RADV with
/// `fma(0x1.fffffep+127, 0x1.fffffep+127, -inf)` a NaN for -inf. Where
/// the host has `VK_KHR_shader_fma`, the device gives it the module with
/// each `Fma` the `OpFmaKHR` (`spirv::fuse_fma`), the ids unchanged, the
/// capability and the extension in front; a module with no `Fma` is kept.
#[test]
fn a_module_takes_the_fused_fma_of_spv_khr_fma() {
    use vmlab_hv_agx::spirv::{fuse_fma, num, op};
    let t = corpus_program("ffma", 32);
    let mut fused = corpus_program("ffma", 32);
    fused.spirv = fuse_fma(&t.spirv).expect("the ffma program has an Fma");
    let mut split = corpus_program("ffma", 32);
    split.spirv = split_fma(&t.spirv);
    let ins = instructions(&fused.spirv);
    let opcode = |w: &[u32]| (w[0] & 0xffff) as u16;
    assert!(ins.iter().any(|w| opcode(w) == op::FMA_KHR));
    assert!(
        !ins.iter()
            .any(|w| opcode(w) == op::EXT_INST && w[4] == num::GLSL_FMA)
    );
    assert!(
        ins.iter()
            .any(|w| opcode(w) == op::CAPABILITY && w[1] == num::CAP_FMA_KHR)
    );
    // The capabilities first, then the extension.
    let first_other = ins
        .iter()
        .position(|w| opcode(w) != op::CAPABILITY)
        .unwrap();
    assert_eq!(opcode(ins[first_other]), op::EXTENSION);
    assert_eq!(fused.spirv[3], t.spirv[3], "the bound");
    assert_eq!(fuse_fma(&corpus_program("fmul", 32).spirv), None);
    let max = f32::MAX;
    let cases = [
        (max, max, f32::NEG_INFINITY, f32::NEG_INFINITY, true),
        (max, -max, f32::INFINITY, f32::INFINITY, true),
        (max, 2.0, -max, max, false),
        (-max, 1.5, max, -max * 0.5, false),
        (1.5, 2.0, 0.25, 3.25, false),
    ];
    let same = |a: f32, b: f32| a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan());
    for (a, b, c, want, nan_split) in cases {
        assert!(
            same(a.mul_add(b, c), want),
            "the reference of fma({a}, {b}, {c})"
        );
        let u = [a.to_bits(), b.to_bits(), c.to_bits(), 0];
        for (t, how) in [(&t, "GLSL"), (&fused, "OpFmaKHR")] {
            let got = f32::from_bits(run(t, u, 0, 0).unwrap()[0]);
            assert!(
                same(got, want),
                "{how}: fma({a:e}, {b:e}, {c:e}) gave {got:e}"
            );
        }
        let got = f32::from_bits(run(&split, u, 0, 0).unwrap()[0]);
        if nan_split {
            assert!(got.is_nan(), "split: fma({a:e}, {b:e}, {c:e}) gave {got:e}");
        }
    }
}

/// GZ31w (R3): every module keeps signed zeros, infinities and NaNs
/// (`SignedZeroInfNanPreserve` of 32 bits), so the host may not fold
/// Mesa's `fmul x, 0.0` to 0: `refract` of an infinite argument is a NaN.
#[test]
fn a_module_preserves_signed_zeros_infinities_and_nans() {
    use vmlab_hv_agx::spirv::{num, op};
    let t = corpus_program("fmul", 32);
    let ins = instructions(&t.spirv);
    let opcode = |w: &[u32]| (w[0] & 0xffff) as u16;
    let cap = num::CAP_SIGNED_ZERO_INF_NAN_PRESERVE;
    let mode = num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE;
    assert!(
        ins.iter()
            .any(|w| opcode(w) == op::CAPABILITY && w[1] == cap)
    );
    assert!(
        ins.iter()
            .any(|w| opcode(w) == op::EXECUTION_MODE && w[2..] == [mode, 32])
    );
    // The executor keeps the NaN of `0 * inf`.
    let got = run(&t, [0, f32::INFINITY.to_bits(), 0, 0], 0, 0).unwrap()[0];
    assert!(f32::from_bits(got).is_nan(), "{got:#x}");
}

/// GZ32d (N1 of #2130): for a host without
/// `shaderSignedZeroInfNanPreserveFloat32` Mesa's `fmul` goes without the
/// mode and computes the same, and Mesa's `fmax`, whose condition takes a
/// NaN source as the one not chosen (`OpIsNan`), is refused by name.
#[test]
fn a_module_for_a_host_without_the_preserve_feature_has_no_preserve_mode() {
    use vmlab_hv_agx::spirv::{num, op, without_float_preserve};
    let t = corpus_program("fmul", 32);
    let opcode = |w: &[u32]| (w[0] & 0xffff) as u16;
    let mode = num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE;
    let has_mode = |words: &[u32]| {
        instructions(words)
            .iter()
            .any(|w| opcode(w) == op::EXECUTION_MODE && w[2] == mode)
    };
    assert!(has_mode(&t.spirv));
    let plain = Translation {
        stage: t.stage,
        spirv: without_float_preserve(&t.spirv).unwrap(),
        interface: t.interface.clone(),
    };
    assert!(!has_mode(&plain.spirv));
    assert!(
        !instructions(&plain.spirv)
            .iter()
            .any(|w| opcode(w) == op::CAPABILITY && w[1] == num::CAP_SIGNED_ZERO_INF_NAN_PRESERVE)
    );
    let u = [3.0f32.to_bits(), (-0.5f32).to_bits(), 0, 0];
    assert_eq!(run(&plain, u, 0, 0), run(&t, u, 0, 0));
    let why = without_float_preserve(&corpus_program("fmax", 32).spirv).unwrap_err();
    assert!(why.contains("an OpIsNan"), "{why}");
}
