//! Tests of GP-f step 3 (GZ17) on instructions as Mesa's compiler wrote
//! them for the kernels of `tests/corpus/sg.jsonl`, and on edits of their
//! bits for the forms no corpus reaches. What the exchanges compute is the
//! harness of `tests/cs.rs`.

use super::*;
use crate::program::from_parts;
use crate::translate::{Bindings, TranslateError, Translation, translate};

const STOP: [u8; 2] = [0x88, 0x00];
/// `shuffle $r2, r2, r0h` of `sg_broadcast`.
const SHUFFLE: [u8; 6] = [0xef, 0x09, 0x44, 0x16, 0x04, 0x00];
/// `ballot $r2, ^r2l, 0, ine` of `sg_ballot_float`.
const BALLOT: [u8; 8] = [0xb2, 0x09, 0xc4, 0x00, 0x00, 0x80, 0x01, 0x00];
/// `quad $r2, r2, iadd` of `sg_clustered`.
const QUAD: [u8; 6] = [0xef, 0x89, 0x44, 0x02, 0x00, 0x80];
/// `simd $r5, $r4, prefix, umin` of the dEQP compute corpus.
const SIMD_PREFIX: [u8; 6] = [0xef, 0x95, 0x88, 0x62, 0x80, 0x81];

fn translate_code(code: &[u8], stage: Stage) -> Result<Translation, TranslateError> {
    let mut code = code.to_vec();
    code.extend(STOP);
    let program = from_parts(&code, None).expect("decodes");
    let bindings = Bindings {
        local_size: [64, 1, 1],
        ..Bindings::default()
    };
    translate(&program, stage, &bindings)
}

fn line(code: &[u8]) -> String {
    crate::isa::decode_one(code, 0).unwrap().disasm(0)[28..].to_string()
}

#[test]
fn an_exchange_takes_the_hidden_array_of_its_group() {
    for code in [&SHUFFLE[..], &BALLOT, &QUAD, &SIMD_PREFIX] {
        let t = translate_code(code, Stage::Kernel).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(t.interface.exchange_bytes, (3 * 64 + 1) * 4, "{code:02x?}");
    }
    // A kernel without one takes none.
    let t = translate_code(&[], Stage::Kernel).unwrap();
    assert_eq!(t.interface.exchange_bytes, 0);
}

#[test]
fn the_forms_mesa_lowers_are_refused_by_name() {
    // The SIMD shuffle up (op 2, bits 38 and 39) and down (op 3).
    for (op, name) in [(0x80u8, "up"), (0xc0, "down"), (0x40, "xor")] {
        let mut code = SHUFFLE;
        code[4] |= op;
        let e = translate_code(&code, Stage::Kernel).unwrap_err();
        assert_eq!(e.op, "shuffle");
        assert!(e.why.contains(name) && e.why.contains("lowers"), "{e}");
    }
    // rotate, bit 47.
    let mut code = SHUFFLE;
    code[5] |= 0x80;
    let e = translate_code(&code, Stage::Kernel).unwrap_err();
    assert!(e.why.contains("rotate"), "{e}");
}

#[test]
fn a_subgroup_instruction_outside_a_kernel_is_refused_by_name() {
    for stage in [Stage::Fragment, Stage::Compute] {
        let e = translate_code(&BALLOT, stage).unwrap_err();
        assert!(e.why.contains("outside a kernel"), "{stage:?}: {e}");
    }
}

#[test]
fn a_float_ballot_decodes_as_agx2_prints_it() {
    // fcmp_ballot: bits 0 to 6 are 0100010. Its sources are the float
    // encoding, so the immediate prints as a float.
    let mut code = BALLOT;
    code[0] = 0xa2;
    assert_eq!(line(&code), " ballot   $r2, ^r2l, 0.0, ine");
    let t = translate_code(&code, Stage::Kernel).unwrap_or_else(|e| panic!("{e}"));
    assert!(t.interface.exchange_bytes > 0);
    // The quad form, bit 48 clear.
    let mut quad = code;
    quad[6] &= !1;
    assert_eq!(line(&quad), " ballot   $r2, ^r2l, 0.0, quad, ine");
    translate_code(&quad, Stage::Kernel).unwrap_or_else(|e| panic!("{e}"));
    // Bit 42, which AGX2 reads as `abs` and Mesa's packer writes as the
    // high bits of the register, is refused by name.
    let mut abs = code;
    abs[5] |= 0x04;
    assert!(line(&abs).contains(".abs"), "{}", line(&abs));
    let e = translate_code(&abs, Stage::Kernel).unwrap_err();
    assert!(e.why.contains("abs or neg"), "{e}");
}

#[test]
fn the_quad_prefix_translates() {
    // `quad` with prefix, bit 30, which no corpus reaches.
    let mut code = QUAD;
    code[3] |= 0x40;
    assert_eq!(line(&code), " quad     $r2, r2, prefix, iadd");
    translate_code(&code, Stage::Kernel).unwrap_or_else(|e| panic!("{e}"));
}

/// `mov r1, total_active_threads_in_simdgroup` and `mov r0h,
/// active_thread_index_in_simdgroup` of the corpus of `tests/vk_sg.rs`.
const TOTAL: [u8; 4] = [0x72, 0x05, 0x3b, 0x00];
const INDEX: [u8; 4] = [0x72, 0x02, 0x3a, 0x00];

#[test]
fn the_two_registers_of_mesas_rewrite_translate_in_a_vertex_or_fragment_program() {
    for code in [&TOTAL, &INDEX] {
        for stage in [Stage::Vertex, Stage::Fragment] {
            let t = translate_code(code, stage).unwrap_or_else(|e| panic!("{stage:?}: {e}"));
            // GD26 takes no exchange.
            assert_eq!(t.interface.exchange_bytes, 0, "{stage:?}");
        }
    }
}

#[test]
fn the_other_subgroup_registers_stay_refused_outside_a_kernel() {
    // thread_index_in_simdgroup (52), simdgroup_index_in_threadgroup (53)
    // and the quad's two (56, 57): the register field's low bits, 16 to 21.
    for sr in [52u8, 53, 56, 57] {
        let mut code = TOTAL;
        code[2] = sr;
        for stage in [Stage::Vertex, Stage::Fragment] {
            let e = translate_code(&code, stage).unwrap_err();
            assert_eq!(e.op, "mfsr", "{sr} {stage:?}: {e}");
        }
    }
}
