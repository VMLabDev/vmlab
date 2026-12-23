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
fn a_subgroup_instruction_of_an_end_of_tile_program_is_refused_by_name() {
    let e = translate_code(&BALLOT, Stage::Compute).unwrap_err();
    assert!(e.why.contains("outside a kernel"), "{e}");
}

/// The quad forms of [`SHUFFLE`] (bit 26 clear) and of [`BALLOT`] (bit 48
/// clear).
fn quad_shuffle() -> [u8; 6] {
    let mut code = SHUFFLE;
    code[3] &= !0x04;
    code
}

fn quad_ballot() -> [u8; 8] {
    let mut code = BALLOT;
    code[6] &= !1;
    code
}

#[test]
fn the_subgroup_instructions_of_the_thread_alone_translate_without_an_exchange() {
    // GD26: a vertex program and a fragment program without an instruction
    // of the quad. What each computes is the harness of `tests/vk_sg.rs`.
    let mut fcmp = BALLOT;
    fcmp[0] = 0xa2;
    let mut simd = QUAD;
    simd[3] |= 0x20;
    assert_eq!(line(&simd), " simd     $r2, r2, iadd");
    for code in [&SHUFFLE[..], &BALLOT, &fcmp, &simd, &SIMD_PREFIX] {
        for stage in [Stage::Vertex, Stage::Fragment] {
            let t = translate_code(code, stage)
                .unwrap_or_else(|e| panic!("{stage:?} {code:02x?}: {e}"));
            assert_eq!(t.interface.exchange_bytes, 0, "{stage:?} {code:02x?}");
        }
    }
    // The forms Mesa lowers stay refused by name.
    let mut up = SHUFFLE;
    up[4] |= 0x80;
    let e = translate_code(&up, Stage::Fragment).unwrap_err();
    assert!(e.why.contains("lowers"), "{e}");
}

#[test]
fn an_instruction_of_the_quad_is_the_threads_own_in_a_vertex_program_and_refused_in_a_fragment_program()
 {
    assert_eq!(line(&quad_shuffle()), " shuffle  $r2, r2, r0h, quad");
    let mut swap = quad_shuffle();
    swap[4] |= 0x40;
    // The lane of `swap` is in a register, so it is not the swap of G377.
    let quad: [&[u8]; 4] = [&QUAD, &quad_shuffle(), &swap, &quad_ballot()];
    for code in quad {
        let t = translate_code(code, Stage::Vertex).unwrap_or_else(|e| panic!("{code:02x?}: {e}"));
        assert_eq!(t.interface.exchange_bytes, 0);
        let e = translate_code(code, Stage::Fragment).unwrap_err();
        assert!(e.why.contains("quad") && e.why.contains("GX15"), "{e}");
    }
    // The refusal is the program's, ahead of any other instruction: a
    // fragment program whose quad instruction follows a plain ballot.
    let mut code = BALLOT.to_vec();
    code.extend(QUAD);
    let e = translate_code(&code, Stage::Fragment).unwrap_err();
    assert_eq!((e.op, e.offset), ("quad", BALLOT.len()), "{e}");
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
fn the_subgroup_registers_of_the_thread_alone_translate_and_the_group_index_is_refused() {
    // The register field's low bits, 16 to 21.
    let with = |sr: u8| {
        let mut code = TOTAL;
        code[2] = sr;
        code
    };
    // thread_index_in_simdgroup (52) in both stages.
    for stage in [Stage::Vertex, Stage::Fragment] {
        translate_code(&with(52), stage).unwrap_or_else(|e| panic!("{stage:?}: {e}"));
    }
    // simdgroup_index_in_threadgroup (53): no thread group to index.
    for stage in [Stage::Vertex, Stage::Fragment] {
        let e = translate_code(&with(53), stage).unwrap_err();
        assert_eq!(e.op, "mfsr", "{stage:?}: {e}");
        assert!(e.why.contains("simdgroup_index_in_threadgroup"), "{e}");
    }
    // The quad's two (56, 57): the thread's own in a vertex program, an
    // instruction of the quad in a fragment program.
    for sr in [56u8, 57] {
        translate_code(&with(sr), Stage::Vertex).unwrap_or_else(|e| panic!("{sr}: {e}"));
        let e = translate_code(&with(sr), Stage::Fragment).unwrap_err();
        assert_eq!(e.op, "mfsr", "{sr}: {e}");
        assert!(e.why.contains("quad"), "{e}");
    }
}

/// `shuffle r2, r2, lane, quad, xor`: [`quad_shuffle`] with `xor` (bits 38
/// and 39) and an immediate in place of `r0h`.
fn quad_swap(lane: u8) -> [u8; 6] {
    let mut code = quad_shuffle();
    code[3] = code[3] & 0x0f | lane << 4;
    code[4] = 0x40;
    code
}

/// G377 (card #3018, question 32): the swap of a quad with a constant lane
/// is the one instruction of the quad that a fragment program takes, in its
/// main part and outside a loop. Lane 0, which is no other lane, stays
/// refused. What it computes is `a_shuffle_swaps_the_pixels_of_its_quad` of
/// the renderer.
#[test]
fn a_fragment_program_takes_the_swap_of_its_quad_with_a_constant_lane() {
    assert_eq!(line(&quad_swap(2)), " shuffle  $r2, r2, 2, quad, xor");
    for lane in 1..4 {
        let t = translate_code(&quad_swap(lane), Stage::Fragment).unwrap_or_else(|e| panic!("{e}"));
        assert!(t.interface.quad_swaps);
        assert_eq!((t.interface.exchange_bytes, t.spirv[1]), (0, 0x0001_0300));
        let t = translate_code(&quad_swap(lane), Stage::Vertex).unwrap_or_else(|e| panic!("{e}"));
        assert!(!t.interface.quad_swaps);
    }
    let refused = |code: &[u8]| {
        let e = translate_code(code, Stage::Fragment).unwrap_err();
        assert!(e.why.contains("GX15"), "{e}");
    };
    refused(&quad_swap(0));
    // `jmp_any` back over it, 6 bytes.
    let mut looped = quad_swap(1).to_vec();
    looped.extend([0x00, 0xc0, 0xfa, 0xff, 0xff, 0xff]);
    refused(&looped);
}
