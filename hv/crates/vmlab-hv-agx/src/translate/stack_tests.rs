//! Tests of the thread's stack (GZ28f) on instructions in the encoding of
//! Mesa's `agx_pack.c`. What a spilling kernel computes is the harness of
//! `tests/stack.rs`.

use super::*;
use crate::isa::decode_one;
use crate::program::from_parts;
use crate::translate::{Bindings, Stage, translate};

const STOP: [u8; 2] = [0x88, 0x00];

/// The index of a stack access: a byte offset, or the 32-bit register at a
/// half.
enum Ix {
    Imm(u16),
    Reg(u64),
}

/// `stack_load` or `stack_store` of the register at half `reg`, long.
fn stack_op(
    load: bool,
    reg: u64,
    reg32: bool,
    index: Ix,
    format: u64,
    mask: u64,
    shift: u64,
) -> [u8; 8] {
    let (o, ot) = match index {
        Ix::Imm(v) => (u64::from(v), 1),
        Ix::Reg(h) => (h, 0),
    };
    let raw: u64 = if load { 0x35 } else { 0xb5 }
        | (format & 3) << 8
        | (reg & 0x3f) << 10
        | (o & 0xf) << 20
        | ot << 24
        | 1 << 26
        | ((o >> 4) & 0xf) << 32
        | ((reg >> 6) & 3) << 40
        | shift << 42
        | 1 << 46
        | 1 << 47
        | u64::from(reg32) << 49
        | (format >> 2) << 50
        | mask << 52
        | (o >> 8) << 56;
    raw.to_le_bytes()
}

fn adjust(words: i16) -> [u8; 8] {
    let o = u64::from(words as u16);
    let raw: u64 = 0xb5
        | 1 << 16
        | (o & 0xf) << 20
        | 1 << 24
        | 1 << 26
        | ((o >> 4) & 0xf) << 32
        | 1 << 37
        | 1 << 47
        | (o >> 8) << 56;
    raw.to_le_bytes()
}

fn line(bytes: &[u8]) -> String {
    decode_one(bytes, 0).unwrap().disasm(0)[28..]
        .trim()
        .to_string()
}

fn translate_code(parts: &[&[u8]], stage: Stage) -> Result<Vec<u32>, String> {
    let code: Vec<u8> = parts.iter().flat_map(|p| p.iter().copied()).collect();
    let program = from_parts(&code, None).map_err(|e| e.to_string())?;
    let bindings = Bindings {
        local_size: [8, 1, 1],
        ..Bindings::default()
    };
    translate(&program, stage, &bindings)
        .map(|t| t.spirv)
        .map_err(|e| e.to_string())
}

/// The number of instructions of `opcode` in a module.
fn count(words: &[u32], opcode: u16) -> usize {
    let mut i = 5;
    let mut n = 0;
    while i < words.len() {
        if words[i] as u16 == opcode {
            n += 1;
        }
        i += (words[i] >> 16) as usize;
    }
    n
}

#[test]
fn the_encoder_of_the_tests_writes_what_mesa_prints() {
    assert_eq!(line(&adjust(16)), "stack_adjust 16");
    assert_eq!(line(&adjust(-16)), "stack_adjust -16");
    assert_eq!(
        line(&stack_op(false, 2, true, Ix::Imm(4), 2, 1, 0)),
        "stack_store r1, 4, i32, x, a"
    );
    assert_eq!(
        line(&stack_op(true, 4, false, Ix::Imm(2), 1, 1, 0)),
        "stack_load r2l, 2, i16, x, a"
    );
    assert_eq!(
        line(&stack_op(true, 2, true, Ix::Reg(4), 2, 1, 0)),
        "stack_load r1, r2.sx, i32, x, a"
    );
    assert_eq!(
        line(&stack_op(false, 0, false, Ix::Imm(16), 1, 0xf, 0)),
        "stack_store r0l_r0h_r1l_r1h, 16, i16, xyzw, a"
    );
}

#[test]
fn a_stack_is_the_invocations_own_in_every_stage() {
    let store = stack_op(false, 2, true, Ix::Imm(4), 2, 1, 0);
    let load = stack_op(true, 0, false, Ix::Imm(5), 0, 1, 0);
    let byte = stack_op(false, 0, false, Ix::Imm(9), 0, 1, 0);
    for stage in [Stage::Kernel, Stage::Fragment] {
        let words = translate_code(&[&adjust(16), &store, &byte, &load, &STOP], stage)
            .unwrap_or_else(|e| panic!("{stage:?}: {e}"));
        // No atomic and no barrier: the stack is the invocation's alone.
        for opcode in [224, 240, 241] {
            assert_eq!(count(&words, opcode), 0, "{stage:?}: {opcode}");
        }
    }
}

#[test]
fn a_stack_access_mesa_does_not_write_is_refused_by_name() {
    let store = stack_op(false, 2, true, Ix::Imm(4), 2, 1, 0);
    let e = translate_code(&[&store, &STOP], Stage::Kernel).unwrap_err();
    assert!(e.contains("no stack_adjust"), "{e}");
    let shifted = stack_op(false, 2, true, Ix::Reg(4), 2, 1, 1);
    let e = translate_code(&[&adjust(16), &shifted, &STOP], Stage::Kernel).unwrap_err();
    assert!(e.contains("shifted stack index"), "{e}");
    let narrow = stack_op(false, 4, false, Ix::Imm(4), 2, 1, 0);
    let e = translate_code(&[&adjust(16), &narrow, &STOP], Stage::Kernel).unwrap_err();
    assert!(e.contains("16-bit registers"), "{e}");
}

/// The converting formats of the ISA with no rule for a stack access: the
/// half float and the packed floats that round toward zero.
#[test]
fn a_stack_format_with_no_known_rule_is_refused_by_name() {
    for (format, name) in [(3, "f16"), (14, "rg11b10f_rtz"), (15, "rgb9e5_rtz")] {
        for load in [false, true] {
            let ins = stack_op(load, 2, true, Ix::Imm(4), format, 1, 0);
            let e = translate_code(&[&adjust(16), &ins, &STOP], Stage::Kernel).unwrap_err();
            assert!(e.contains(&format!("the format {name} converts")), "{e}");
        }
    }
}

/// G42: a normalised format converts each component once, by the
/// conversions of device memory: a store multiplies by the largest value
/// and a load divides by it, through a half float where the registers
/// have 16 bits.
#[test]
fn a_normalised_stack_format_converts_each_component() {
    use crate::spirv::num;
    let glsl = |words: &[u32], which: u32| {
        let mut i = 5;
        let mut n = 0;
        while i < words.len() {
            if words[i] as u16 == op::EXT_INST && words[i + 4] == which {
                n += 1;
            }
            i += (words[i] >> 16) as usize;
        }
        n
    };
    for (format, name) in [(4, "u8norm"), (5, "s8norm"), (6, "u16norm"), (7, "s16norm")] {
        for (mask, n) in [(1, 1), (0xf, 4)] {
            for wide in [true, false] {
                let halves = usize::from(!wide) * n;
                let case = format!("{name}, mask {mask:#x}, 32-bit {wide}");
                let store = stack_op(false, 2, wide, Ix::Imm(4), format, mask, 0);
                assert!(line(&store).contains(&format!("4, {name}, ")), "{case}");
                let words = translate_code(&[&adjust(16), &store, &STOP], Stage::Kernel).unwrap();
                assert_eq!(glsl(&words, num::GLSL_ROUND_EVEN), n, "{case}");
                assert_eq!(glsl(&words, num::GLSL_UNPACK_HALF_2X16), halves, "{case}");
                let load = stack_op(true, 2, wide, Ix::Imm(4), format, mask, 0);
                // What is loaded is used, as it is: else its conversion goes.
                let raw = if wide { 2 } else { 1 };
                let keep = stack_op(false, 2, wide, Ix::Imm(4), raw, mask, 0);
                let code: [&[u8]; 4] = [&adjust(16), &load, &keep, &STOP];
                let words = translate_code(&code, Stage::Kernel).unwrap();
                assert_eq!(count(&words, op::F_DIV), n, "{case}");
                assert_eq!(glsl(&words, num::GLSL_PACK_HALF_2X16), halves, "{case}");
            }
        }
    }
}

/// G2560 (card #3640): a store in `srgba8` is one word of four numbers of
/// eight bits, the colour in the curve of sRGB and the alpha not, and a load of
/// the word as `i32` gives it to a buffer. A load in `srgba8` takes it back.
#[test]
fn a_colour_goes_through_the_stack_as_one_word_of_srgb() {
    let store = stack_op(false, 2, true, Ix::Imm(4), 10, 0xf, 0);
    assert!(
        line(&store).ends_with("4, srgba8, xyzw, a"),
        "{}",
        line(&store)
    );
    let load = stack_op(true, 2, false, Ix::Imm(4), 10, 0xf, 0);
    // What is loaded is used, as it is: else its conversion goes.
    let keep = stack_op(false, 2, false, Ix::Imm(4), 1, 0xf, 0);
    let code: [&[u8]; 5] = [&adjust(16), &store, &load, &keep, &STOP];
    let words = translate_code(&code, Stage::Kernel).expect("it translates");
    // One word goes in and out: two halves each way.
    let glsl = |which: u32| {
        let mut i = 5;
        let mut n = 0;
        while i < words.len() {
            n += usize::from(words[i] as u16 == op::EXT_INST && words[i + 4] == which);
            i += (words[i] >> 16) as usize;
        }
        n
    };
    use crate::spirv::num;
    assert_eq!(glsl(num::GLSL_ROUND_EVEN), 4);
    // Three colours each way take the curve.
    assert_eq!(glsl(num::GLSL_EXP2), 6);
    // Linear 0.5 is 188 of 255, and alpha 0.5 is 128.
    let f = TexelFormat::isa_packed("srgba8").unwrap();
    let word = f.encode([0.5f32, 0.0, 1.0, 0.5].map(f32::to_bits))[0];
    assert_eq!(word, 0x80ff_00bc);
}

/// G2560 (card #3640), `number_pack` of #3630 in small: each packed format goes
/// through the stack as the one word that device memory has for it.
#[test]
fn every_packed_format_goes_through_the_stack_as_one_word() {
    for (format, name, mask) in [
        (8, "rgb10a2", 0xf),
        (10, "srgba8", 0xf),
        (12, "rg11b10f", 7),
        (13, "rgb9e5", 7),
    ] {
        assert!(TexelFormat::isa_packed(name).is_some(), "{name}");
        for load in [false, true] {
            let ins = stack_op(load, 2, true, Ix::Imm(4), format, mask, 0);
            assert!(line(&ins).contains(&format!("4, {name}, ")), "{name}");
            let words = translate_code(&[&adjust(16), &ins, &STOP], Stage::Kernel);
            assert!(words.is_ok(), "{name}, load {load}: {words:?}");
        }
    }
    let f = TexelFormat::isa_packed("rgb10a2").unwrap();
    let word = f.encode([1.0f32, 0.0, 1.0, 1.0].map(f32::to_bits))[0];
    assert_eq!(word, 0xfff0_03ff);
}

#[test]
fn the_stack_is_as_long_as_the_largest_adjustment() {
    let code: Vec<u8> = [
        &adjust(16)[..],
        &adjust(40)[..],
        &adjust(-40)[..],
        &STOP[..],
    ]
    .concat();
    let program = from_parts(&code, None).unwrap();
    assert_eq!(stack_words(&program), 40);
    let program = from_parts(&STOP, None).unwrap();
    assert_eq!(stack_words(&program), 0);
}
