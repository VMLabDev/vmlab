//! Tests of rung 1 of GD18 and of the heap of GD19 (GZ23), on instructions
//! encoded from the facts of `AGX2.xml` and edits of the sample of
//! `tests/corpus/sample.jsonl`. The programs of the Vulkan driver itself
//! are the harness of `tests/vk_sample.rs`.

use super::*;
use crate::isa::decode_one;
use crate::program::from_parts;
use crate::translate::{Bindings, Class, Stage, translate};

/// `load ts0, du2, 48, a`: the texture of a sampled image descriptor at
/// byte 48 of the set in `du2`.
const TS0: &str = "ed0010c00000000c";
/// `load ss1, du2, 72, a`: its sampler, 24 bytes further.
const SS1: &str = "ad0110200100000c";
/// `smpf r0_r1_r2_r3, ts0, ss1, ^r0, 0, 2d, xyzw, auto_lod, a`.
const SMPF: &str = "3101400000620f01";
/// The same in the memory form, with the offset in `r4` and the sampler a
/// heap index in `r5l`.
const SMPF_MEMORY: &str = "31814000c8620f4a01000000";
/// `ldimm r0, 112`.
const LDIMM_R0: &str = "620170000000";
/// `mov u10, r0` (a `uniform_store`).
const MOV_U10: &str = "c500403d01803000";
/// `mov u2, r0`: a write of the base.
const MOV_U2: &str = "c500403d00803000";
/// `mov r4, u10`.
const MOV_R4: &str = "7e1194098000";
const STOP: &str = "8800";

fn hex(parts: &[&str]) -> Vec<u8> {
    let s: String = parts.concat();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn program(pre: &[&str], main: &[&str]) -> crate::program::Program {
    let pre = hex(pre);
    let main = hex(main);
    from_parts(&main, (!pre.is_empty()).then_some(pre.as_slice())).unwrap()
}

fn bindings(textures: &[u32], heap: u32) -> Bindings {
    Bindings {
        textures: textures.iter().map(|t| (*t, Class::Float)).collect(),
        samples: 1,
        heap_samplers: heap,
        ..Bindings::default()
    }
}

#[test]
fn the_state_stores_and_the_memory_form_print_as_mesa_prints_them() {
    let line = |code: &str| {
        let bytes = hex(&[code]);
        let ins = decode_one(&bytes, 0).unwrap();
        assert_eq!(ins.len(), bytes.len(), "{code}");
        // Past the offset and the bytes.
        let d = ins.disasm(0);
        let mut words = d.split_whitespace();
        words.next();
        words.next();
        format!(" {}", words.collect::<Vec<_>>().join(" "))
    };
    assert_eq!(line(TS0), " load ts0, du2, 48, a");
    assert_eq!(line(SS1), " load ss1, du2, 72, a");
    assert_eq!(
        line(SMPF_MEMORY),
        " smpf r0_r1_r2_r3, du2, r4, r5l, ^r0, 0, 2d, xyzw, auto_lod, a"
    );
    assert_eq!(line(MOV_U10), " mov u10, r0");
    assert_eq!(line(MOV_R4), " mov r4, u10");
}

#[test]
fn a_state_store_of_the_preamble_names_its_descriptor() {
    let p = program(&[TS0, SS1, STOP], &[SMPF, STOP]);
    let d = descriptors(&p).unwrap();
    assert_eq!(
        d,
        vec![
            Descriptor {
                kind: DescriptorKind::Texture,
                slot: 0,
                base: 4,
                offset: 48
            },
            Descriptor {
                kind: DescriptorKind::Sampler,
                slot: 1,
                base: 4,
                offset: 72
            },
        ]
    );
    let t = translate(&p, Stage::Fragment, &bindings(&[0], 0)).unwrap();
    assert_eq!(t.interface.descriptors, d);
    assert_eq!(
        t.interface.textures[0].binding,
        super::super::TEXTURE_BINDING
    );
    assert_eq!(t.interface.samplers[0].slot, 1);
    assert_eq!(t.interface.heap_samplers, 0);
}

#[test]
fn an_offset_the_preamble_puts_in_a_uniform_is_traced() {
    // Class C of GZ21: the preamble writes the constant into u10, the main
    // part moves it into r4 and samples du2 at r4.
    let p = program(&[LDIMM_R0, MOV_U10, STOP], &[MOV_R4, SMPF_MEMORY, STOP]);
    let d = descriptors(&p).unwrap();
    assert_eq!(
        d,
        vec![Descriptor {
            kind: DescriptorKind::Texture,
            slot: MEMORY_SLOT,
            base: 4,
            offset: 112
        }]
    );
    let t = translate(&p, Stage::Fragment, &bindings(&[MEMORY_SLOT], 8)).unwrap();
    assert_eq!(t.interface.textures[0].binding, MEMORY_SLOT);
    assert_eq!(t.interface.heap_samplers, 8);
    assert!(t.interface.samplers.is_empty());
}

#[test]
fn a_sampler_in_a_register_needs_the_jobs_heap() {
    let p = program(&[LDIMM_R0, MOV_U10, STOP], &[MOV_R4, SMPF_MEMORY, STOP]);
    let e = translate(&p, Stage::Fragment, &bindings(&[MEMORY_SLOT], 0)).unwrap_err();
    assert!(e.why.contains("no sampler heap"), "{e}");
    let e = translate(
        &p,
        Stage::Fragment,
        &bindings(&[MEMORY_SLOT], MAX_HEAP_SAMPLERS + 1),
    )
    .unwrap_err();
    assert!(e.why.contains("past the"), "{e}");
}

/// GZ24: in a job with no heap whose words bind sampler slots (Mesa's GL
/// driver, an array of samplers indexed by a uniform), a sampler in a
/// register indexes the bound slots, with nothing subtracted; with a heap
/// it stays the heap's handle.
#[test]
fn a_sampler_in_a_register_of_a_job_with_no_heap_is_a_bound_slot() {
    let p = program(&[LDIMM_R0, MOV_U10, STOP], &[MOV_R4, SMPF_MEMORY, STOP]);
    let bound = Bindings {
        bound_samplers: 9,
        ..bindings(&[MEMORY_SLOT], 0)
    };
    let t = translate(&p, Stage::Fragment, &bound).unwrap();
    assert_eq!(t.interface.heap_samplers, 9);
    assert!(t.interface.heap_bound);
    let heap = Bindings {
        bound_samplers: 9,
        ..bindings(&[MEMORY_SLOT], 8)
    };
    let t = translate(&p, Stage::Fragment, &heap).unwrap();
    assert_eq!(t.interface.heap_samplers, 8);
    assert!(!t.interface.heap_bound);
}

#[test]
fn an_offset_the_thread_computes_is_rung_2() {
    // r4 is never written: its value is the thread's (GZ24).
    let p = program(&[], &[SMPF_MEMORY, STOP]);
    assert!(descriptors(&p).unwrap().is_empty());
    assert_eq!(computed_samples(&p).unwrap(), 1);
    // u10 from r0, which the preamble never set.
    let p = program(&[MOV_U10, STOP], &[MOV_R4, SMPF_MEMORY, STOP]);
    assert_eq!(computed_samples(&p).unwrap(), 1);
    // The last write before the read is what counts.
    let p = program(
        &[MOV_U10, LDIMM_R0, MOV_U10, STOP],
        &[MOV_R4, SMPF_MEMORY, STOP],
    );
    assert_eq!(descriptors(&p).unwrap()[0].offset, 112);
    assert_eq!(computed_samples(&p).unwrap(), 0);
    // u10 is the word list's, and the ldimm after the sample is late.
    let p = program(&[STOP], &[MOV_R4, SMPF_MEMORY, LDIMM_R0, STOP]);
    assert_eq!(computed_samples(&p).unwrap(), 1);
}

#[test]
fn a_state_store_at_an_offset_the_preamble_computes_is_refused() {
    // `load ts0, du2, r4`-like: the offset of a state store in a register
    // the preamble never wrote (class B of GZ21) has no rung yet. The
    // trace refuses it by name; the immediate form is the one Mesa writes
    // for class A, so this is checked through the memory form in the
    // preamble, which is not rung 2.
    let p = program(&[SMPF_MEMORY, STOP], &[STOP]);
    let e = descriptors(&p).unwrap_err();
    assert!(e.why.contains("no rung of GD18"), "{e}");
}

#[test]
fn a_base_the_program_writes_is_refused() {
    let p = program(&[LDIMM_R0, MOV_U2, TS0, STOP], &[SMPF, STOP]);
    let e = descriptors(&p).unwrap_err();
    assert!(e.why.contains("which the program writes"), "{e}");
}

#[test]
fn a_state_store_outside_the_preamble_is_refused() {
    let p = program(&[], &[TS0, SMPF, STOP]);
    assert!(descriptors(&p).is_err());
    assert!(translate(&p, Stage::Fragment, &bindings(&[0], 0)).is_err());
}

#[test]
fn two_descriptors_for_one_slot_are_refused() {
    // ts0 from byte 48, then ss1's bytes copied into ts0 too.
    let other_ts0 = "ed0010200100000c";
    let p = program(&[TS0, other_ts0, STOP], &[SMPF, STOP]);
    let e = descriptors(&p).unwrap_err();
    assert!(e.why.contains("two descriptors"), "{e}");
}

/// `ldimm r0, 200`.
const LDIMM_R0_200: &str = "6201c8000000";
/// `mov u12, r0`.
const MOV_U12: &str = "c500803d01803000";
/// `mov r4, u12`.
const MOV_R4_U12: &str = "7e1198098000";
/// `jmp_any -18`: back over a `mov` (6 bytes) and `SMPF_MEMORY` (12).
const JMP_ANY_BACK_18: &str = "00c0eeffffff";
/// `jmp_any -24`: back over `MOV_R4` too.
const JMP_ANY_BACK_24: &str = "00c0e8ffffff";

#[test]
fn a_constant_does_not_reach_a_read_in_a_loop_that_does_not_hold_its_write() {
    assert_eq!(
        decode_one(&hex(&[JMP_ANY_BACK_18]), 0).unwrap().op,
        crate::isa::Op::JmpAny
    );
    // u10 is 112 and u12 200. r4 is 112 before the loop, whose body
    // samples at r4 and then moves 200 into it: the second pass samples at
    // 200, so the offset is the thread's (rung 2), not 112.
    let pre = [LDIMM_R0, MOV_U10, LDIMM_R0_200, MOV_U12, STOP];
    let p = program(
        &pre,
        &[MOV_R4, SMPF_MEMORY, MOV_R4_U12, JMP_ANY_BACK_18, STOP],
    );
    assert!(descriptors(&p).unwrap().is_empty(), "{:?}", descriptors(&p));
    assert_eq!(computed_samples(&p).unwrap(), 1);
    // The same with the write inside the body: every pass samples at 112.
    let p = program(
        &pre,
        &[MOV_R4, SMPF_MEMORY, MOV_R4_U12, JMP_ANY_BACK_24, STOP],
    );
    assert_eq!(descriptors(&p).unwrap()[0].offset, 112);
    assert_eq!(computed_samples(&p).unwrap(), 0);
}
