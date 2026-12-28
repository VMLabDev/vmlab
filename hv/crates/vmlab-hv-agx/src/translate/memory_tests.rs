//! Tests of GP-f step 2 (GZ15) on instructions as Mesa's compiler wrote
//! them for the kernels of `tests/corpus/cs.jsonl`. What the atomics, local
//! memory and barriers compute is the harness of `tests/cs.rs`.

use super::*;
use crate::program::from_parts;
use crate::translate::{Bindings, translate};

const BARRIER: [u8; 2] = [0x68, 0x00];
const STOP: [u8; 2] = [0x88, 0x00];
/// The memory barriers of `barrier_device`, in the order Mesa wrote them.
const SEQUENCE: [[u8; 2]; 7] = [
    [0xf5, 0x96],
    [0xf5, 0x33],
    [0xf5, 0x9a],
    [0xf5, 0x9e],
    [0xf5, 0x03],
    [0xf5, 0x99],
    [0xf5, 0x9d],
];
/// `latomic _, r2, r4l, 0, add` of `latomic_add`.
const LATOMIC: [u8; 10] = [0x19, 0x80, 0x08, 0x00, 0x14, 0x80, 0x00, 0x00, 0x04, 0x00];
/// `atomic _, r0, dr2, r1.sx, add, coherent1, a` of `atomic_noreturn`.
const ATOMIC: [u8; 8] = [0x15, 0x00, 0x24, 0x84, 0x00, 0x50, 0x00, 0x00];
/// `ldimm r2, 0` and `ldimm r3, 16`: the base `0x10_0000_0000` in `dr2`.
const BASE_LO: [u8; 6] = [0x62, 0x09, 0x00, 0x00, 0x00, 0x00];
const BASE_HI: [u8; 6] = [0x62, 0x0d, 0x10, 0x00, 0x00, 0x00];
/// `lload r2, r2l, 0, i32, x` of `barrier_ragged`.
const LLOAD: [u8; 8] = [0x69, 0x89, 0x04, 0x02, 0x14, 0x00, 0x00, 0x00];

fn translate_code(code: &[u8], stage: Stage) -> Result<Vec<u32>, String> {
    let program = from_parts(code, None).map_err(|e| e.to_string())?;
    let bindings = Bindings {
        local_size: [64, 1, 1],
        local_bytes: 256,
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

fn code(parts: &[&[u8]]) -> Vec<u8> {
    parts.iter().flat_map(|p| p.iter().copied()).collect()
}

#[test]
fn a_barrier_is_a_control_barrier_and_the_guard_a_flag() {
    let with = translate_code(&code(&[&BARRIER, &STOP]), Stage::Kernel).unwrap();
    assert_eq!(count(&with, OP_CONTROL_BARRIER), 1);
    // The one return is the end of the function: the guard returns early
    // only in a kernel without a barrier.
    assert_eq!(count(&with, op::RETURN), 1);
    let without = translate_code(&code(&[&LLOAD, &STOP]), Stage::Kernel).unwrap();
    assert_eq!(count(&without, OP_CONTROL_BARRIER), 0);
    assert_eq!(count(&without, op::RETURN), 2);
}

#[test]
fn the_memory_barriers_become_nothing_in_mesas_sequence() {
    let mut parts: Vec<&[u8]> = SEQUENCE.iter().map(|b| &b[..]).collect();
    parts.push(&BARRIER);
    parts.push(&STOP);
    let words = translate_code(&code(&parts), Stage::Kernel).unwrap();
    assert_eq!(count(&words, OP_CONTROL_BARRIER), 1);
}

#[test]
fn an_unknown_barrier_outside_mesas_sequence_is_refused_by_name() {
    for stray in [&SEQUENCE[1], &SEQUENCE[4]] {
        let e = translate_code(&code(&[stray, &BARRIER, &STOP]), Stage::Kernel).unwrap_err();
        assert!(e.contains("unknown barrier"), "{e}");
    }
    // The sequence cut short is refused too.
    let parts: Vec<&[u8]> = SEQUENCE[..5]
        .iter()
        .map(|b| &b[..])
        .chain([&STOP[..]])
        .collect();
    let e = translate_code(&code(&parts), Stage::Kernel).unwrap_err();
    assert!(e.contains("unknown barrier"), "{e}");
}

#[test]
fn local_memory_atomics_and_barriers_are_refused_outside_a_kernel() {
    for part in [&BARRIER[..], &LATOMIC[..], &LLOAD[..]] {
        let e = translate_code(&code(&[part, &STOP]), Stage::Fragment).unwrap_err();
        assert!(e.contains("outside a kernel"), "{e}");
    }
    let e = translate_code(&code(&[&SEQUENCE[0], &STOP]), Stage::Vertex).unwrap_err();
    assert!(e.contains("outside a kernel or a fragment shader"), "{e}");
}

/// GZ31p (M4): a fragment shader's memory barriers, Mesa's device-wide
/// sequence of `device_scope_access.comp_draw`, are each the host's
/// `OpMemoryBarrier` of the device's scope; a kernel's stay nothing.
#[test]
fn a_fragment_shaders_memory_barrier_is_the_hosts() {
    let mut parts: Vec<&[u8]> = SEQUENCE.iter().map(|b| &b[..]).collect();
    parts.push(&STOP);
    let words = translate_code(&code(&parts), Stage::Fragment).unwrap();
    assert_eq!(count(&words, OP_MEMORY_BARRIER), SEQUENCE.len());
    let words = translate_code(&code(&parts), Stage::Kernel).unwrap();
    assert_eq!(count(&words, OP_MEMORY_BARRIER), 0);
}

/// G2051 (card #3484), mark TR: the barrier that no public table names is
/// the strongest there is: in a kernel the host's barrier of the device's
/// scope over buffers, images and the group's memory, in a fragment shader
/// that and the atomic of `memory_barrier`.
#[test]
fn the_unnamed_barrier_is_the_strongest() {
    // The fields 0, 2 and 10 of the group, on their own.
    let parts: [&[u8]; 2] = [&[0xf5, 0xa2], &STOP];
    let kernel = translate_code(&code(&parts), Stage::Kernel).unwrap();
    assert_eq!(count(&kernel, OP_MEMORY_BARRIER), 1);
    // The constants of its scope and of its semantics.
    for value in [SCOPE_DEVICE, ALL_MEMORY_SEMANTICS] {
        assert!(kernel.contains(&value), "{value:#x}");
    }
    let fragment = translate_code(&code(&parts), Stage::Fragment).unwrap();
    assert_eq!(count(&fragment, OP_MEMORY_BARRIER), 1);
    assert_eq!(count(&fragment, OP_ATOMIC_OR), 1);
    let e = translate_code(&code(&parts), Stage::Vertex).unwrap_err();
    assert!(e.contains("outside a kernel or a fragment shader"), "{e}");
    // Its neighbour with another field stays unknown.
    let parts: [&[u8]; 2] = [&[0xf5, 0xb2], &STOP];
    assert!(from_parts(&code(&parts), None).is_err());
}

/// GZ33g (C4 of GZ33d): a fragment shader's `memory_barrier`, the first of
/// Mesa's sequence, is also one atomic OR of 0 on the zero bytes, which a
/// host keeps where it drops `OpMemoryBarrier` (lavapipe in a fragment
/// shader), and is a draw's write. A kernel's barriers stay nothing.
#[test]
fn a_fragment_shaders_memory_barrier_is_an_atomic_on_the_zero_bytes_too() {
    let mut parts: Vec<&[u8]> = SEQUENCE.iter().map(|b| &b[..]).collect();
    parts.push(&STOP);
    let program = from_parts(&code(&parts), None).unwrap();
    let t = translate(&program, Stage::Fragment, &Bindings::default()).unwrap();
    assert_eq!(count(&t.spirv, OP_ATOMIC_OR), 1);
    assert_eq!(count(&t.spirv, OP_MEMORY_BARRIER), SEQUENCE.len());
    assert!(t.interface.stores, "the atomic is a draw's write");
    // G2395 (card #3597): of bytes that stay zero, so a pass may run again.
    assert!(!t.interface.writes);
    let program = from_parts(&code(&[&BASE_LO, &BASE_HI, &ATOMIC, &STOP]), None).unwrap();
    let real = translate(&program, Stage::Fragment, &Bindings::default()).unwrap();
    assert!(real.interface.stores && real.interface.writes);
    assert_eq!(t.interface.push_bytes, crate::translate::PUSH_BYTES);
    let words = translate_code(&code(&parts), Stage::Kernel).unwrap();
    assert_eq!(count(&words, OP_ATOMIC_OR), 0);

    // The executor runs it as an invocation of a draw: it reads and writes
    // the one word at the zero bytes, which stays zero.
    let zero_at: u64 = 0x2000_0000;
    let push = [0, 0, zero_at as u32, 0];
    let memory = |a: u64| (a == zero_at).then_some(0);
    let writes = std::cell::RefCell::new(Vec::new());
    let store = |a: u64, v: u32| {
        writes.borrow_mut().push((a, v));
        a == zero_at
    };
    let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
    let env = crate::exec::Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &[0; 4],
        fetch: &none,
        read: &none,
        inputs: &crate::exec::no_inputs,
        vertex: [0, 0],
        push: &push,
        memory: &memory,
        sample: &crate::exec::no_samples,
    };
    crate::exec::run_device(&t.spirv, &env, &store).unwrap();
    assert_eq!(writes.into_inner(), [(zero_at, 0)]);
}

/// GZ28w: a fragment shader's atomic on a storage buffer is a draw's
/// write, as its stores are; a vertex shader's and a compute program's
/// stay refused by name.
#[test]
fn a_device_atomic_runs_in_a_kernel_and_a_fragment_shader() {
    let program = from_parts(&code(&[&BASE_LO, &BASE_HI, &ATOMIC, &STOP]), None).unwrap();
    let bindings = Bindings {
        local_size: [64, 1, 1],
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Fragment, &bindings).unwrap();
    assert_eq!(count(&t.spirv, 234), 1, "one OpAtomicIAdd");
    assert!(
        t.interface.stores,
        "a fragment shader's atomics are a draw's writes"
    );
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    assert_eq!(count(&t.spirv, 234), 1, "one OpAtomicIAdd");
    assert!(!t.interface.stores, "a kernel's atomics are not a draw's");
    for stage in [Stage::Vertex, Stage::Compute] {
        let e = translate(&program, stage, &bindings).unwrap_err();
        assert_eq!(e.op, "atomic", "{stage:?}");
        assert!(
            e.why.contains("outside a kernel or a fragment shader"),
            "{stage:?}: {e}"
        );
    }
}

#[test]
fn a_local_atomic_reads_the_array_of_the_launchs_size() {
    let words = translate_code(&code(&[&LATOMIC, &STOP]), Stage::Kernel).unwrap();
    assert_eq!(count(&words, 234), 1, "one OpAtomicIAdd");
}
