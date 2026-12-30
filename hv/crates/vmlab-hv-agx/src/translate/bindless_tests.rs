//! Tests of rung 1 of GD18 and of the heap of GD19 (GZ23), on instructions
//! encoded from the facts of `AGX2.xml` and edits of the sample of
//! `tests/corpus/sample.jsonl`. The programs of the Vulkan driver itself
//! are the harness of `tests/vk_sample.rs`.

use super::*;
use crate::isa::decode_one;
use crate::program::from_parts;
use crate::translate::cubic::Range;
use crate::translate::{Bindings, Class, Cubic, Stage, sampler_in_register, translate};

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
                offset: 48,
                written: false,
            },
            Descriptor {
                kind: DescriptorKind::Sampler,
                slot: 1,
                base: 4,
                offset: 72,
                written: false,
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
            offset: 112,
            written: false,
        }]
    );
    let t = translate(&p, Stage::Fragment, &bindings(&[MEMORY_SLOT], 8)).unwrap();
    assert_eq!(t.interface.textures[0].binding, MEMORY_SLOT);
    assert_eq!(t.interface.heap_samplers, 8);
    assert!(t.interface.samplers.is_empty());
}

/// G2558 (card #3640), the shader of the scene `bag_texel` of #3630 on 13.5: the
/// preamble adds the number in u4 to the address in du0, and the main part
/// samples the texture at that address. The descriptor says that the program
/// writes its base. The same sample in the preamble is refused by name.
#[test]
fn a_base_that_the_preamble_computes_is_named_as_written() {
    const ADD: [&str; 5] = [
        // iadd r1, u0, u4; csel r0l, r1, u0, 1, 0, ult; iadd r0, r0l, u1
        "8e05808118000000",
        "9200420218010130",
        "0e01c02018000000",
        // mov u6, r1; mov u7, r0
        "c508c03d00803000",
        "c500e03d00803000",
    ];
    // smpf r0_r1_r2_r3, du6, 0, r2l, r0_r1
    const SAMPLE: &str = "3181400080620f4403000000";
    let p = program(&[&ADD[..], &[STOP]].concat(), &[SAMPLE, STOP]);
    let d = descriptors(&p).unwrap();
    assert_eq!(
        d,
        vec![Descriptor {
            kind: DescriptorKind::Texture,
            slot: MEMORY_SLOT,
            base: 12,
            offset: 0,
            written: true,
        }]
    );
    let t = translate(&p, Stage::Fragment, &bindings(&[MEMORY_SLOT], 8)).unwrap();
    assert_eq!(t.interface.descriptors, d);
    let early = program(&[&ADD[..], &[SAMPLE, STOP]].concat(), &[STOP]);
    let e = descriptors(&early).unwrap_err();
    assert!(e.why.contains("which the program writes"), "{e}");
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
/// it is a handle, and the bound slots follow the heap's entries (G3102).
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
    assert_eq!((t.interface.heap_samplers, t.interface.heap_slots), (8, 9));
    assert!(!t.interface.heap_bound);
}

/// G2470 (card #3597): the module takes the texels itself where the element
/// that the register names is bicubic, and tells the renderer which elements
/// those are. A sample with no bicubic form is refused by name.
#[test]
fn a_bicubic_sampler_among_those_a_register_names_is_the_modules() {
    // `smpf r4..r7, ts0, r4l, r2, 2d`, and of an array.
    let (flat, array) = ("3111040000620f48", "3111040000630f48");
    let of = |code: &str, bound: &[u32], textures: &[u32]| {
        let p = program(&[], &[code, STOP]);
        assert!(sampler_in_register(&p));
        let b = Bindings {
            bound_samplers: 7,
            cubic: Cubic {
                samplers: vec![],
                bound: bound.to_vec(),
                textures: textures.iter().map(|t| (*t, Range::Unorm)).collect(),
            },
            ..bindings(&[0], 0)
        };
        translate(&p, Stage::Fragment, &b)
    };
    let none = of(flat, &[], &[]).unwrap();
    assert!(none.interface.heap_cubic.is_empty());
    let one = of(flat, &[6], &[0]).unwrap();
    assert_eq!(one.interface.heap_cubic, [6]);
    assert!(one.interface.heap_bound && one.spirv.len() > none.spirv.len());
    assert!(of(array, &[], &[]).is_ok());
    let e = of(array, &[6], &[0]).unwrap_err();
    assert!(e.why.contains("G2470"), "{e}");
    let e = of(flat, &[6], &[]).unwrap_err();
    assert!(e.why.contains("a bicubic sample of ts0"), "{e}");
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
fn a_sample_in_memory_at_an_offset_the_preamble_computes_takes_the_probe() {
    // GZ31s: the memory form in the preamble at an offset no trace knows
    // takes rung 2 as a state store at such an offset does (GZ28v,
    // `computed_tests.rs`).
    let p = program(&[SMPF_MEMORY, STOP], &[STOP]);
    assert!(descriptors(&p).unwrap().is_empty());
    assert_eq!(computed_samples(&p).unwrap(), 1);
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

// GD38 (GZ33w): the trace of a dependent descriptor offset.

/// The memory form of `SMPF_MEMORY` on a 2D array: a second sample at
/// the offset in `r4`.
const SMPF_MEMORY_ARRAY: &str = "31814000c8630f4a01000000";
/// `iadd r4, ^r4.sx, ^r0.sx`: the texel's first word added to the offset.
const IADD_R4_R0: &str = "0e11c8066c000000";
/// `if r0, 0, 1, ieq`: a branch on the texel.
const IF_R0: &str = "520840020000";
/// `pop_exec 1`.
const POP_EXEC: &str = "520e00000000";
/// `atomic r2, r2, du0, 2, add, coherent1, a`.
const ATOMIC_R2: &str = "1510208d00d00400";
/// `mov r4, r2`.
const MOV_R4_R2: &str = "7e11440a8000";

#[test]
fn the_instructions_of_the_trace_print_as_mesa_prints_them() {
    let line = |code: &str| {
        let bytes = hex(&[code]);
        let ins = decode_one(&bytes, 0).unwrap();
        assert_eq!(ins.len(), bytes.len(), "{code}");
        let d = ins.disasm(0);
        let mut words = d.split_whitespace();
        words.next();
        words.next();
        words.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(line(IADD_R4_R0), "iadd r4, ^r4.sx, ^r0.sx");
    assert_eq!(line(IF_R0), "if r0, 0, 1, ieq");
    assert_eq!(line(POP_EXEC), "pop_exec 1");
    assert_eq!(line(ATOMIC_R2), "atomic r2, r2, du0, 2, add, coherent1, a");
    assert_eq!(line(MOV_R4_R2), "mov r4, r2");
}

#[test]
fn two_independent_computed_samples_are_not_dependent() {
    let p = program(&[], &[MOV_R4, SMPF_MEMORY, SMPF_MEMORY_ARRAY, STOP]);
    assert_eq!(computed_samples(&p).unwrap(), 2);
    let d = dependent_keys(&p).unwrap();
    assert!(!d.dependent(), "{d:?}");
    // No computed offset at all: nothing to trace.
    let p = program(&[TS0, SS1, STOP], &[SMPF, STOP]);
    assert_eq!(dependent_keys(&p).unwrap(), Dependence::default());
}

#[test]
fn a_texel_added_to_the_offset_of_the_next_sample_is_dependent_with_2_places() {
    let p = program(
        &[],
        &[MOV_R4, SMPF_MEMORY, IADD_R4_R0, SMPF_MEMORY_ARRAY, STOP],
    );
    let d = dependent_keys(&p).unwrap();
    assert_eq!(
        d,
        Dependence {
            places: 2,
            atomic: 0,
            looped: false,
        }
    );
    assert!(d.name().starts_with("rung 3 of GD18"), "{}", d.name());
    assert!(d.name().contains("2 dependent place(s)"), "{}", d.name());
    // A third sample at the same offset is on the chain too.
    let p = program(
        &[],
        &[
            MOV_R4,
            SMPF_MEMORY,
            IADD_R4_R0,
            SMPF_MEMORY_ARRAY,
            IADD_R4_R0,
            SMPF_MEMORY,
            STOP,
        ],
    );
    assert_eq!(dependent_keys(&p).unwrap().places, 3);
    // The texel written over before the offset takes it: not dependent.
    let p = program(&[], &[SMPF_MEMORY, MOV_R4, SMPF_MEMORY_ARRAY, STOP]);
    assert!(!dependent_keys(&p).unwrap().dependent());
}

#[test]
fn a_texel_through_a_uniform_the_preamble_writes_is_dependent() {
    // The preamble samples at an offset it computes (GZ31s), puts the
    // texel into u10, and the main part samples at u10.
    let p = program(&[SMPF_MEMORY, MOV_U10, STOP], &[MOV_R4, SMPF_MEMORY, STOP]);
    assert_eq!(computed_samples(&p).unwrap(), 2);
    assert_eq!(dependent_keys(&p).unwrap().places, 2);
}

#[test]
fn a_sample_behind_a_branch_on_a_texel_is_dependent() {
    let p = program(
        &[],
        &[
            MOV_R4,
            SMPF_MEMORY,
            IF_R0,
            SMPF_MEMORY_ARRAY,
            POP_EXEC,
            STOP,
        ],
    );
    assert_eq!(dependent_keys(&p).unwrap().places, 2);
}

#[test]
fn an_atomics_result_marks_rung_4() {
    let p = program(&[], &[ATOMIC_R2, MOV_R4_R2, SMPF_MEMORY, STOP]);
    let d = dependent_keys(&p).unwrap();
    assert_eq!(
        d,
        Dependence {
            places: 0,
            atomic: 1,
            looped: false,
        }
    );
    assert!(d.dependent());
    assert!(d.name().starts_with("rung 4 of GD18"), "{}", d.name());
}

#[test]
fn a_chain_in_a_loop_is_marked_as_one_place_may_be_many_links() {
    // The loop's body samples at r4 and adds the texel to r4: one place,
    // each pass a link. `jmp_any -20`: back over the iadd (8 bytes) and
    // the sample (12).
    let p = program(
        &[],
        &[MOV_R4, SMPF_MEMORY, IADD_R4_R0, "00c0ecffffff", STOP],
    );
    let d = dependent_keys(&p).unwrap();
    assert_eq!(d.places, 1, "{d:?}");
    assert!(d.looped);
    assert!(d.name().contains(", in a loop)"), "{}", d.name());
}

/// N1 of #2944: the interface says whether a sample whose sampler a register
/// chooses is of a view that is not a plain 2D one. The second word is
/// [`SMPF_MEMORY`] with its `dim` made `cube`.
#[test]
fn a_sampler_in_a_register_says_whether_its_views_are_plain_2d() {
    const CUBE: &str = "31814000c8660f4a01000000";
    for (sample, other) in [(SMPF_MEMORY, false), (CUBE, true)] {
        let p = program(&[LDIMM_R0, MOV_U10, STOP], &[MOV_R4, sample, STOP]);
        let t = translate(&p, Stage::Fragment, &bindings(&[MEMORY_SLOT], 8)).unwrap();
        assert_eq!(t.interface.heap_other_views, other);
    }
}
