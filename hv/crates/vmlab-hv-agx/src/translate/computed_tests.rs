//! Tests of rungs 2 and 3 of GD18 (GZ24) on the memory form of
//! `bindless_tests.rs`: `mov r4, u10` and a sample of `du2` at `r4`, whose
//! offset no trace knows. The programs of the Vulkan driver are the
//! harness of `tests/vk_sample.rs`.

use std::cell::RefCell;
use std::collections::HashMap;

use super::*;
use crate::exec::{self, Env, Sample};
use crate::isa::{Kind, Op};
use crate::program::{Program, from_parts};
use crate::translate::{
    AddressImage, Bindings, Channel, ChannelKind, Class, Encoding, HEAP_BINDING, KERNEL_PUSH_BYTES,
    Stage, TexelFormat, TexelLayout, TexelTiling, computed_samples, computed_state_slots,
    descriptors, translate,
};

const SMPF_MEMORY: &str = "31814000c8620f4a01000000";
const MOV_R4: &str = "7e1194098000";
const STOP: &str = "8800";

/// The descriptor set's address in `du2` (uniform words 2 and 3), and
/// the host buffers of the push words.
const SET: u64 = 0x12_3456_0000;
const LOOKUP: u64 = 0x7000_0000;
const PROBE: u64 = 0x8000_0000;

fn program() -> crate::program::Program {
    let s: String = [MOV_R4, SMPF_MEMORY, STOP].concat();
    let main: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    from_parts(&main, None).unwrap()
}

fn bindings(computed: Computed) -> Bindings {
    Bindings {
        samples: 1,
        heap_samplers: 16,
        computed,
        ..Bindings::default()
    }
}

struct Device {
    words: RefCell<HashMap<u64, u32>>,
    /// The addresses of the words that `run` read or wrote, in order.
    touched: RefCell<Vec<u64>>,
}

impl Device {
    fn new(keys: &[u64]) -> Device {
        let mut words = HashMap::new();
        for i in 0..PROBE_BYTES / 4 {
            words.insert(PROBE + 4 * i, 0);
        }
        for (i, k) in keys.iter().enumerate() {
            let at = LOOKUP + 8 * i as u64;
            words.insert(at, *k as u32);
            words.insert(at + 4, (*k >> 32) as u32);
        }
        Device {
            words: RefCell::new(words),
            touched: RefCell::default(),
        }
    }

    fn word(&self, a: u64) -> u32 {
        self.words.borrow()[&a]
    }

    /// The keys of the set, with their tags (GZ31z).
    fn raw_slots(&self) -> Vec<u64> {
        (0..PROBE_SLOTS)
            .map(|i| PROBE + PROBE_SLOTS_AT + 8 * i)
            .map(|a| u64::from(self.word(a)) | u64::from(self.word(a + 4)) << 32)
            .filter(|k| *k != 0)
            .collect()
    }

    /// The keys of the set without their tags.
    fn slots(&self) -> Vec<u64> {
        self.raw_slots()
            .into_iter()
            .map(|k| k & (key_address(k) | SAMPLER_KEY))
            .collect()
    }
}

/// GZ31z: `keys` as the renderer gives them to a module of one computed
/// sample, `t`: each texture's key with the tag of that sample.
fn tagged(keys: &[u64], t: &crate::translate::Translation) -> Vec<u64> {
    let tag = t.interface.table_tags.first().map_or(0, |u| u.tag);
    keys.iter()
        .map(|k| {
            if *k == EMPTY_KEY || k & SAMPLER_KEY != 0 {
                *k
            } else {
                k | u64::from(tag) << 40
            }
        })
        .collect()
}

/// Run the module with `u10` = `offset`, and give the samples it asked
/// for.
fn run(spirv: &[u32], device: &Device, offset: u32) -> Vec<Sample> {
    run_from(spirv, device, SET, offset).unwrap()
}

/// [`run`] with the descriptor set at `set`. A load outside the device's words
/// is an error.
fn run_from(
    spirv: &[u32],
    device: &Device,
    set: u64,
    offset: u32,
) -> Result<Vec<Sample>, exec::ExecError> {
    let mut uniforms = vec![0u32; 12];
    uniforms[2] = set as u32;
    uniforms[3] = (set >> 32) as u32;
    uniforms[10] = offset;
    let push = [
        0,
        0,
        0,
        0,
        LOOKUP as u32,
        (LOOKUP >> 32) as u32,
        PROBE as u32,
        (PROBE >> 32) as u32,
    ];
    let read = |a: u64| {
        device.touched.borrow_mut().push(a);
        device.words.borrow().get(&a).copied()
    };
    let store = |a: u64, v: u32| {
        device.touched.borrow_mut().push(a);
        let mut w = device.words.borrow_mut();
        match w.get_mut(&a) {
            Some(slot) => {
                *slot = v;
                true
            }
            None => false,
        }
    };
    let asked = RefCell::new(Vec::new());
    let sample = |s: &Sample| {
        asked.borrow_mut().push(s.clone());
        [0; 4]
    };
    let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
    let env = Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0; 2],
        push: &push,
        memory: &read,
        sample: &sample,
    };
    exec::run_device(spirv, &env, &store)?;
    Ok(asked.into_inner())
}

#[test]
fn a_computed_offset_without_a_probe_is_refused_by_name() {
    let e = translate(&program(), Stage::Fragment, &bindings(Computed::Refused)).unwrap_err();
    assert!(e.why.contains("ran no probe"), "{e}");
    assert_eq!(computed_samples(&program()).unwrap(), 1);
    assert!(descriptors(&program()).unwrap().is_empty());
    // GZ28v: a kernel takes the probe too, with the words of a kernel.
    let t = translate(&program(), Stage::Kernel, &bindings(Computed::Probe)).unwrap();
    assert!(t.interface.computed);
    assert_eq!(t.interface.push_bytes, KERNEL_PUSH_BYTES);
}

#[test]
fn the_probe_puts_each_key_into_its_set_once_and_samples_nothing() {
    let t = translate(&program(), Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    assert!(t.interface.computed);
    assert_eq!(t.interface.push_bytes, COMPUTED_PUSH_BYTES);
    assert_eq!(t.interface.table_images, 0);
    assert_eq!(t.interface.table_image, None);
    let device = Device::new(&[]);
    // 64 offsets of a 32-byte array element, each reached twice.
    for round in 0..2 {
        for i in 0..64 {
            let asked = run(&t.spirv, &device, 32 * i);
            assert!(asked.is_empty(), "round {round}: the probe sampled");
        }
    }
    let mut keys = device.slots();
    keys.sort_unstable();
    let want: Vec<u64> = (0..64).map(|i| SET + 32 * i).collect();
    assert_eq!(keys, want);
    assert_eq!(device.word(PROBE + PROBE_LOST), 0);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
}

/// G2511: a thread whose key is in the set reads that one slot and does
/// nothing more. With a compare and exchange for each try, all the threads of
/// a draw took the same slots from each other.
#[test]
fn a_probe_that_finds_its_key_reads_one_slot() {
    let t = translate(&program(), Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    run(&t.spirv, &device, 0x40);
    let [key] = device.raw_slots()[..] else {
        panic!("one key")
    };
    let slot = PROBE + PROBE_SLOTS_AT + 8 * probe_slot(key);
    device.touched.borrow_mut().clear();
    run(&t.spirv, &device, 0x40);
    assert_eq!(*device.touched.borrow(), [slot, slot + 4]);
    assert_eq!(device.raw_slots(), [key]);
}

/// The search goes past the slots of other keys, and finds its own there.
#[test]
fn a_probe_puts_its_key_behind_the_keys_of_others_once() {
    let t = translate(&program(), Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    let key = (SET + 0x40) | 3 << 40;
    for k in 0..3 {
        let a = PROBE + PROBE_SLOTS_AT + 8 * ((probe_slot(key) + k) % PROBE_SLOTS);
        device.words.borrow_mut().insert(a, 0xdead_0000 + k as u32);
    }
    for _ in 0..2 {
        run(&t.spirv, &device, 0x40);
        let slots = device.raw_slots();
        assert_eq!(slots.len(), 4);
        assert_eq!(slots.iter().filter(|k| **k == key).count(), 1);
        assert_eq!(device.word(PROBE + PROBE_LOST), 0);
    }
}

#[test]
fn the_probe_counts_a_key_that_finds_no_slot() {
    let t = translate(&program(), Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    // Fill every slot the search for the key tries with another key.
    // The key with the tag of the sample: the main part at byte 6.
    let key = (SET + 0x40) | 3 << 40;
    let first = probe_slot(key);
    for k in 0..PROBE_TRIES {
        let a = PROBE + PROBE_SLOTS_AT + 8 * ((first + k) % PROBE_SLOTS);
        device.words.borrow_mut().insert(a, 0xdead_0000 + k as u32);
    }
    run(&t.spirv, &device, 0x40);
    assert_eq!(device.word(PROBE + PROBE_LOST), 1);
    assert!(!device.raw_slots().contains(&key));
}

/// GZ32t (Q2 of GZ32o): an offset below zero as a signed 32-bit number,
/// as `descriptorset_random`'s `[accum + i]` gives in the probe after a
/// load that gave zero (`accum |= 0 - d`), puts a key 2^32 past the set
/// with [`BELOW_ZERO_KEY`], and [`below_zero`] refuses it as rung 3 by
/// the sample's place; an offset of bit 30 is a key like any other.
#[test]
fn a_probe_key_at_an_offset_below_zero_is_marked_and_refused_as_rung_3() {
    let t = translate(&program(), Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    let below = (-3i32 * 32) as u32;
    run(&t.spirv, &device, below);
    run(&t.spirv, &device, 0x4000_0000);
    let mut keys = device.raw_slots();
    keys.sort_unstable();
    let tag = 3u64 << 40;
    let marked = (SET + u64::from(below)) | tag | BELOW_ZERO_KEY;
    assert_eq!(keys, vec![(SET + 0x4000_0000) | tag, marked]);
    assert_eq!(key_address(marked), SET + u64::from(below));
    assert_eq!(key_tag(marked), 3);
    assert!(below_zero(&keys[..1]).is_none());
    let why = below_zero(&keys).expect("refused");
    assert!(why.starts_with("rung 3 of GD18 (GX16): 1 key(s)"), "{why}");
    assert!(
        why.contains(&format!(
            "{:#x} of the sample at byte 6 of the main part",
            SET + u64::from(below)
        )),
        "{why}"
    );
    assert!(why.contains("loaded at a computed offset"), "{why}");
    assert_eq!(
        tag_place(TAG_VERTEX | TAG_PREAMBLE | TAG_PBE | 5),
        "the imgw at byte 10 of the preamble of the vertex shader"
    );
}

#[test]
fn the_real_draw_samples_the_element_of_its_key_and_counts_a_miss() {
    let images = 5;
    let computed = Computed::Table {
        images,
        samplers: 0,
        class: Class::Float,
    };
    let t = translate(&program(), Stage::Fragment, &bindings(computed)).unwrap();
    assert_eq!(t.interface.table_images, images);
    assert_eq!(t.interface.table_samplers, 0);
    let table = t.interface.table_image.expect("the table's image type");
    assert_eq!(
        (table.binding, table.class, table.dim, table.arrayed),
        (
            TABLE_BINDING,
            Class::Float,
            crate::spirv::num::DIM_2D,
            false
        )
    );
    assert_eq!(t.interface.push_bytes, COMPUTED_PUSH_BYTES);
    let mut keys: Vec<u64> = [0x80, 0x20, 0x200, 0x60, 0x100]
        .iter()
        .map(|o| SET + o)
        .collect();
    keys.sort_unstable();
    keys.resize(table_entries(images) as usize, EMPTY_KEY);
    assert_eq!(keys.len(), 8);
    let device = Device::new(&tagged(&keys, &t));
    for (i, k) in keys.iter().take(images as usize).enumerate() {
        let asked = run(&t.spirv, &device, (k - SET) as u32);
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].image, TABLE_BINDING + i as u32, "key {k:#x}");
        assert_eq!(asked[0].sampler, Some(HEAP_BINDING + 15), "heap");
    }
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    // Below the first key, between two, and past the last.
    for offset in [0x10, 0x70, 0x400] {
        run(&t.spirv, &device, offset);
    }
    assert_eq!(device.word(PROBE + PROBE_MISSES), 3);
}

/// G2395 (card #3597): the real form leaves the keys that missed in the set, as
/// the probe leaves those that it sees, and no key that hit.
#[test]
fn the_real_draw_leaves_the_keys_that_missed_in_the_set() {
    let mut b = bindings(Computed::Table {
        images: 1,
        samplers: 0,
        class: Class::Float,
    });
    b.missed_keys = true;
    let t = translate(&program(), Stage::Fragment, &b).unwrap();
    let device = Device::new(&tagged(&[SET + 0x20], &t));
    for offset in [0x20, 0x40, 0x400, 0x40] {
        run(&t.spirv, &device, offset);
    }
    assert_eq!(device.word(PROBE + PROBE_MISSES), 3);
    let mut left = device.raw_slots();
    left.retain(|k| *k != 0);
    left.sort_unstable();
    assert_eq!(left, tagged(&[SET + 0x40, SET + 0x400], &t));
}

/// `mov r4, u10`, then `count` samples of `du2` at `r4`, each of its own key by
/// its place, in a loop of the program with `looped`.
fn program_of(count: usize, looped: bool) -> Program {
    let mut s = String::new();
    if looped {
        // if r2l, 0, 1, seq: always taken, as r2 is 0 from `ldimm r2, 0`.
        s += "620900000000";
    }
    s += MOV_R4;
    let start = s.len() / 2;
    s += &SMPF_MEMORY.repeat(count);
    if looped {
        // while r2l, 0, 1, nseq: never again, then the jump back and the pop.
        s += "528d44000000";
        let at = s.len() / 2;
        s += "00c0";
        s += &hex(&(start as i32 - at as i32).to_le_bytes());
        s += "520e00000000";
    }
    s += STOP;
    from_parts(&unhex(&s), None).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    let digits = s.as_bytes().as_chunks::<2>().0;
    let byte = |d: &[u8; 2]| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap();
    digits.iter().map(byte).collect()
}

/// How often `opcode` is in the module `words`.
fn count(words: &[u32], opcode: u16) -> usize {
    let all = crate::spirv::instructions(words).unwrap();
    all.iter().filter(|i| i[0] as u16 == opcode).count()
}

/// Card #3687 (G1613): the code that puts a key is in a shader of many samples
/// once, at its end, and every thread still leaves every key.
#[test]
fn a_thread_of_many_samples_puts_the_keys_it_noted_at_its_end() {
    let table = Computed::Table {
        images: 1,
        samplers: 0,
        class: Class::Float,
    };
    for (places, looped, puts) in [(2, false, 2), (9, false, 1), (9, true, 9)] {
        let program = program_of(places, looped);
        let first = program.main.iter().position(|i| i.op == Op::Smpf).unwrap();
        let keys = |offset: u64| {
            let place = |k: usize| program.main[first + k].offset as u64 / 2;
            let mut keys: Vec<u64> = (0..places)
                .map(|k| (SET + offset) | place(k) << 40)
                .collect();
            keys.sort_unstable();
            keys
        };
        let left = |device: &Device| {
            let mut left = device.raw_slots();
            left.sort_unstable();
            left
        };
        // The probe, for two threads of which the second has a key of its own at
        // each place, and one more thread as the first.
        let t = translate(&program, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
        assert_eq!(
            count(&t.spirv, OP_ATOMIC_COMPARE_EXCHANGE),
            puts,
            "{places}"
        );
        let device = Device::new(&[]);
        for offset in [0x40, 0x80, 0x40] {
            run(&t.spirv, &device, offset);
        }
        let mut want = [keys(0x40), keys(0x80)].concat();
        want.sort_unstable();
        assert_eq!(left(&device), want);
        assert_eq!(device.word(PROBE + PROBE_LOST), 0);
        // The real form with the first key of the first thread in its table.
        let mut b = bindings(table);
        b.missed_keys = true;
        let t = translate(&program, Stage::Fragment, &b).unwrap();
        assert_eq!(
            count(&t.spirv, OP_ATOMIC_COMPARE_EXCHANGE),
            puts,
            "{places}"
        );
        let device = Device::new(&keys(0x40)[..1]);
        run(&t.spirv, &device, 0x40);
        assert_eq!(left(&device), keys(0x40)[1..]);
        assert_eq!(device.word(PROBE + PROBE_MISSES), places as u32 - 1);
    }
}

#[test]
fn a_table_outside_its_limits_is_refused() {
    let computed = Computed::Table {
        images: MAX_TABLE_IMAGES + 1,
        samplers: 0,
        class: Class::Float,
    };
    let e = translate(&program(), Stage::Fragment, &bindings(computed)).unwrap_err();
    assert!(e.why.contains("a table of"), "{e}");
    // GZ28v: a table of no texture keys (the probe saw only samplers, or
    // nothing) has one element, which no key reaches.
    let computed = Computed::Table {
        images: 0,
        samplers: 0,
        class: Class::Float,
    };
    let t = translate(&program(), Stage::Fragment, &bindings(computed)).unwrap();
    assert_eq!(t.interface.table_images, 1);
}

#[test]
fn the_entries_of_a_table_are_a_power_of_two() {
    assert_eq!(table_entries(0), 1);
    assert_eq!(table_entries(1), 1);
    assert_eq!(table_entries(5), 8);
    assert_eq!(table_entries(64), 64);
    assert!(probe_slot(u64::MAX) < PROBE_SLOTS);
}

// GZ28v: a state store at an offset the preamble computes (class B of
// GZ21), as Mesa's Vulkan driver writes it for an array of combined image
// samplers indexed by a uniform (`opaque_type_indexing.sampler.uniform`):
// the texture's descriptor at the base in `du4` plus a register, and the
// sampler's 24 bytes after it.

/// `mov r4, u10` in the preamble: the index the word list gives.
const PRE_MOV_R4: &str = "7e1194098000";
/// `load ts0, du4, r4, a`.
const TS0_R4: &str = "ed00102000000010";
/// `iadd r4, ^r4.sx, 24`.
const IADD_R4_24: &str = "0e11c88601000000";
/// `load ss1, du4, r4, b`.
const SS1_R4: &str = "ad01112000000010";
/// `smpf r0_r1_r2_r3, ts0, ss1, ^r0, 0, 2d, xyzw, auto_lod, a`.
const SMPF_TS0_SS1: &str = "3101400000620f01";

fn bytes(parts: &[&str]) -> Vec<u8> {
    let s: String = parts.concat();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn class_b() -> crate::program::Program {
    let pre = bytes(&[PRE_MOV_R4, TS0_R4, IADD_R4_24, SS1_R4, STOP]);
    let main = bytes(&[SMPF_TS0_SS1, STOP]);
    from_parts(&main, Some(&pre)).unwrap()
}

/// The uniform words of a class B run: the set in `du4`, the index in
/// `u10`.
fn class_b_uniforms(offset: u32) -> Vec<u32> {
    let mut uniforms = vec![0u32; 12];
    uniforms[4] = SET as u32;
    uniforms[5] = (SET >> 32) as u32;
    uniforms[10] = offset;
    uniforms
}

/// Run the fragment module of class B with `u10` = `offset`.
fn run_class_b(spirv: &[u32], device: &Device, offset: u32) -> Vec<Sample> {
    let uniforms = class_b_uniforms(offset);
    let push = [
        0,
        0,
        0,
        0,
        LOOKUP as u32,
        (LOOKUP >> 32) as u32,
        PROBE as u32,
        (PROBE >> 32) as u32,
    ];
    let read = |a: u64| device.words.borrow().get(&a).copied();
    let store = |a: u64, v: u32| match device.words.borrow_mut().get_mut(&a) {
        Some(slot) => {
            *slot = v;
            true
        }
        None => false,
    };
    let asked = RefCell::new(Vec::new());
    let sample = |s: &Sample| {
        asked.borrow_mut().push(s.clone());
        [0; 4]
    };
    let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
    let env = Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0; 2],
        push: &push,
        memory: &read,
        sample: &sample,
    };
    exec::run_device(spirv, &env, &store).unwrap();
    asked.into_inner()
}

#[test]
fn a_state_store_at_an_offset_the_preamble_computes_takes_the_probe() {
    let p = class_b();
    assert!(descriptors(&p).unwrap().is_empty());
    assert_eq!(computed_samples(&p).unwrap(), 2);
    let e = translate(&p, Stage::Fragment, &bindings(Computed::Refused)).unwrap_err();
    assert!(e.why.contains("ran no probe"), "{e}");
    assert_eq!((e.part, e.op), ("preamble", "tex_state_store"));
    let t = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    assert!(t.interface.computed);
    assert_eq!(t.interface.push_bytes, COMPUTED_PUSH_BYTES);
    let device = Device::new(&[]);
    for i in 0..4 {
        let asked = run_class_b(&t.spirv, &device, 64 * i);
        assert!(asked.is_empty(), "the probe sampled");
    }
    let mut keys = device.slots();
    keys.sort_unstable();
    let mut want: Vec<u64> = (0..4).map(|i| SET + 64 * i).collect();
    want.extend((0..4).map(|i| (SET + 64 * i + 24) | SAMPLER_KEY));
    assert_eq!(keys, want);
    assert_eq!(device.word(PROBE + PROBE_LOST), 0);
}

#[test]
fn the_real_draw_samples_the_texture_and_the_sampler_of_their_keys() {
    let p = class_b();
    let computed = Computed::Table {
        images: 2,
        samplers: 2,
        class: Class::Float,
    };
    let t = translate(&p, Stage::Fragment, &bindings(computed)).unwrap();
    assert_eq!(t.interface.table_images, 2);
    assert_eq!(t.interface.table_samplers, 2);
    // The textures first, then the samplers, as the renderer sorts them.
    let keys = vec![
        SET + 64,
        SET + 128,
        (SET + 64 + 24) | SAMPLER_KEY,
        (SET + 128 + 24) | SAMPLER_KEY,
    ];
    let device = Device::new(&tagged(&keys, &t));
    for (i, offset) in [64u32, 128].into_iter().enumerate() {
        let asked = run_class_b(&t.spirv, &device, offset);
        assert_eq!(asked.len(), 1, "offset {offset}");
        assert_eq!(asked[0].image, TABLE_BINDING + i as u32);
        assert_eq!(asked[0].sampler, Some(SAMPLER_TABLE_BINDING + i as u32));
    }
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    // A key the probe did not see misses twice: its texture and its
    // sampler (GX16).
    run_class_b(&t.spirv, &device, 192);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 2);
}

/// Card #3687: samples through a slot that the preamble fills at an offset
/// which it computes put keys too, so a shader with many of them notes them.
#[test]
fn a_thread_of_many_samples_through_a_computed_slot_notes_their_keys() {
    let pre = bytes(&[PRE_MOV_R4, TS0_R4, IADD_R4_24, SS1_R4, STOP]);
    let main = bytes(&[&SMPF_TS0_SS1.repeat(NOTED_PLACES), STOP]);
    let p = from_parts(&main, Some(&pre)).unwrap();
    let mut table = bindings(Computed::Table {
        images: 1,
        samplers: 1,
        class: Class::Float,
    });
    table.missed_keys = true;
    for b in [bindings(Computed::Probe), table] {
        let t = translate(&p, Stage::Fragment, &b).unwrap();
        assert_eq!(count(&t.spirv, OP_ATOMIC_COMPARE_EXCHANGE), 1);
        let device = Device::new(&[SET, SET | SAMPLER_KEY]);
        run_class_b(&t.spirv, &device, 64);
        let mut keys = device.slots();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys, [SET + 64, (SET + 64 + 24) | SAMPLER_KEY]);
        assert_eq!(device.word(PROBE + PROBE_LOST), 0);
    }
}

#[test]
fn a_second_store_into_a_computed_slot_is_refused() {
    let pre = bytes(&[PRE_MOV_R4, TS0_R4, TS0_R4, STOP]);
    let main = bytes(&[SMPF_TS0_SS1, STOP]);
    let p = from_parts(&main, Some(&pre)).unwrap();
    let e = descriptors(&p).unwrap_err();
    assert!(e.why.contains("two descriptors"), "{e}");
}

/// The device of a kernel's run: the words of [`Device`], and the samples
/// the kernel asked for.
struct KernelDevice<'a> {
    device: &'a Device,
    asked: RefCell<Vec<Sample>>,
}

impl exec::DeviceMemory for KernelDevice<'_> {
    fn read(&self, address: u64) -> Option<u32> {
        self.device.words.borrow().get(&address).copied()
    }

    fn write(&mut self, address: u64, value: u32) -> bool {
        match self.device.words.borrow_mut().get_mut(&address) {
            Some(w) => {
                *w = value;
                true
            }
            None => false,
        }
    }

    fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
        self.asked.borrow_mut().push(q.clone());
        Some([0; 4])
    }
}

/// [`run_threads`] with one thread.
fn run_kernel(spirv: &[u32], device: &Device, uniforms: &[u32]) -> Vec<Sample> {
    run_threads(spirv, device, uniforms, 1, 1)
}

/// Run a kernel module of `threads` threads in groups of `local` with
/// `uniforms`, its computed push words after the words of a kernel.
fn run_threads(
    spirv: &[u32],
    device: &Device,
    uniforms: &[u32],
    threads: u32,
    local: u32,
) -> Vec<Sample> {
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    // The address table and the zero bytes ([`map_page`]).
    push[0] = ADDRESS_TABLE as u32;
    push[1] = (ADDRESS_TABLE >> 32) as u32;
    push[2] = ZERO_BYTES as u32;
    push[3] = (ZERO_BYTES >> 32) as u32;
    // The global size, and no bound of the steps.
    push[4] = threads;
    push[6] = 1;
    push[8] = 1;
    push[10] = u32::MAX;
    push[11] = u32::MAX;
    let at = |w: u32| (w / 4) as usize;
    push[at(PUSH_KERNEL_LOOKUP)] = LOOKUP as u32;
    push[at(PUSH_KERNEL_LOOKUP) + 1] = (LOOKUP >> 32) as u32;
    push[at(PUSH_KERNEL_PROBE)] = PROBE as u32;
    push[at(PUSH_KERNEL_PROBE) + 1] = (PROBE >> 32) as u32;
    let grid = exec::Grid {
        groups: [threads.div_ceil(local), 1, 1],
        local: [local, 1, 1],
        limit: None,
    };
    let mut memory = KernelDevice {
        device,
        asked: RefCell::new(Vec::new()),
    };
    exec::dispatch(spirv, &grid, uniforms, &push, &mut memory).unwrap();
    memory.asked.into_inner()
}

fn kernel_bindings(computed: Computed) -> Bindings {
    Bindings {
        local_size: [1, 1, 1],
        heap_samplers: 16,
        computed,
        ..Bindings::default()
    }
}

#[test]
fn a_kernel_probes_and_takes_its_table_at_the_words_of_a_kernel() {
    // Rung 2 in a kernel (`opaque_type_indexing.sampler.dynamically_uniform
    // .compute`): the memory form at an offset the thread computes.
    let e = translate(
        &program(),
        Stage::Kernel,
        &kernel_bindings(Computed::Refused),
    )
    .unwrap_err();
    assert!(e.why.contains("ran no probe"), "{e}");
    let t = translate(&program(), Stage::Kernel, &kernel_bindings(Computed::Probe)).unwrap();
    assert_eq!(t.interface.push_bytes, KERNEL_PUSH_BYTES);
    let device = Device::new(&[]);
    let mut uniforms = vec![0u32; 12];
    uniforms[2] = SET as u32;
    uniforms[3] = (SET >> 32) as u32;
    uniforms[10] = 0x60;
    assert!(run_kernel(&t.spirv, &device, &uniforms).is_empty());
    assert_eq!(device.slots(), vec![SET + 0x60]);
    let computed = Computed::Table {
        images: 1,
        samplers: 0,
        class: Class::Float,
    };
    let t = translate(&program(), Stage::Kernel, &kernel_bindings(computed)).unwrap();
    let device = Device::new(&tagged(&[SET + 0x60], &t));
    let asked = run_kernel(&t.spirv, &device, &uniforms);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].image, TABLE_BINDING);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
}

/// O5 of card #3483: a kernel with a barrier also runs the rest of its last
/// group, which is no thread. It puts no key into the probe's set, neither of
/// a texture nor of a sampler or a PBE descriptor, and as the set has no key
/// of it, the real launch counts no miss for it.
#[test]
fn an_invocation_past_the_grid_has_no_key_and_no_miss() {
    /// `mov r4, thread_in_grid_x`, the same into `r1`, and a barrier.
    const R4_THREAD: &str = "f2111004";
    const R1_THREAD: &str = "f2051004";
    const BARRIER: &str = "6800";
    let sample = from_parts(&bytes(&[R4_THREAD, BARRIER, SMPF_MEMORY, STOP]), None).unwrap();
    let imgw = from_parts(&bytes(&[R1_THREAD, BARRIER, IMGW_COMPUTED, STOP]), None).unwrap();
    let slots = from_parts(
        &bytes(&[BARRIER, SMPF_TS0_SS1, STOP]),
        Some(&bytes(&[R4_THREAD, TS0_R4, IADD_R4_24, SS1_R4, STOP])),
    )
    .unwrap();
    let mut uniforms = vec![0u32; 28];
    for pair in [2, 4, 22] {
        uniforms[pair] = SET as u32;
        uniforms[pair + 1] = (SET >> 32) as u32;
    }
    let bindings = |computed| Bindings {
        local_size: [8, 1, 1],
        ..kernel_bindings(computed)
    };
    let threads = 5u32;
    let textures: Vec<u64> = (0..u64::from(threads)).map(|i| SET + i).collect();
    let samplers = textures.iter().map(|k| (k + 24) | SAMPLER_KEY);
    let both: Vec<u64> = textures.iter().copied().chain(samplers).collect();
    for (what, p, want) in [
        ("a texture", &sample, &textures),
        ("a PBE descriptor", &imgw, &textures),
        ("a texture and a sampler", &slots, &both),
    ] {
        let t = translate(p, Stage::Kernel, &bindings(Computed::Probe)).unwrap();
        let device = Device::new(&[]);
        run_threads(&t.spirv, &device, &uniforms, threads, 8);
        let mut keys = device.slots();
        keys.sort_unstable();
        assert_eq!(&keys, want, "{what}");
        assert_eq!(device.word(PROBE + PROBE_LOST), 0, "{what}");
        if std::ptr::eq(p, &imgw) {
            continue;
        }

        // The real launch with every key, and with none: one miss for each
        // texture and sampler of each thread.
        let computed = Computed::Table {
            images: threads,
            samplers: (want.len() - textures.len()) as u32,
            class: Class::Float,
        };
        let t = translate(p, Stage::Kernel, &bindings(computed)).unwrap();
        let mut table = tagged(want, &t);
        table.resize(want.len().next_power_of_two(), EMPTY_KEY);
        for (keys, misses) in [
            (table.clone(), 0),
            (vec![EMPTY_KEY; table.len()], want.len() as u32),
        ] {
            let device = Device::new(&keys);
            run_threads(&t.spirv, &device, &uniforms, threads, 8);
            assert_eq!(device.word(PROBE + PROBE_MISSES), misses, "{what}");
        }
    }
}

#[test]
fn a_kernel_takes_a_state_store_at_an_offset_the_preamble_computes() {
    // Class B in a kernel (`opaque_type_indexing.sampler.uniform.compute`).
    let p = class_b();
    let t = translate(&p, Stage::Kernel, &kernel_bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    assert!(run_kernel(&t.spirv, &device, &class_b_uniforms(128)).is_empty());
    let mut keys = device.slots();
    keys.sort_unstable();
    assert_eq!(keys, vec![SET + 128, (SET + 152) | SAMPLER_KEY]);
    let computed = Computed::Table {
        images: 1,
        samplers: 1,
        class: Class::Float,
    };
    let t = translate(&p, Stage::Kernel, &kernel_bindings(computed)).unwrap();
    let device = Device::new(&tagged(&keys, &t));
    let asked = run_kernel(&t.spirv, &device, &class_b_uniforms(128));
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].image, TABLE_BINDING);
    assert_eq!(asked[0].sampler, Some(SAMPLER_TABLE_BINDING));
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
}

// GZ31s: a sample of the preamble in the memory form at an offset the
// preamble computes, as Mesa's Vulkan driver writes it for a texel buffer
// or a texture whose descriptor index is a uniform
// (`binding_model.shader_access`, `descriptorset_random`,
// `mutable_descriptor`): `mov r4, u10` and the sample of `du2` at `r4`,
// both in the preamble.

/// `smpi r0_r1_r2_r3, du2, r4, ...`: [`SMPF_MEMORY`] as a fetch.
const SMPI_MEMORY: &str = "71814000c8620f4a01000000";

fn preamble_program(sample: &str) -> crate::program::Program {
    let pre = bytes(&[MOV_R4, sample, STOP]);
    let main = bytes(&[STOP]);
    from_parts(&main, Some(&pre)).unwrap()
}

/// Run a fragment module with `u10` = `offset`: the samples and the
/// bindings of the fetches it asked for.
fn run_fetching(spirv: &[u32], device: &Device, offset: u32) -> (Vec<Sample>, Vec<u32>) {
    let mut uniforms = vec![0u32; 12];
    uniforms[2] = SET as u32;
    uniforms[3] = (SET >> 32) as u32;
    uniforms[10] = offset;
    let push = [
        0,
        0,
        0,
        0,
        LOOKUP as u32,
        (LOOKUP >> 32) as u32,
        PROBE as u32,
        (PROBE >> 32) as u32,
    ];
    let read = |a: u64| device.words.borrow().get(&a).copied();
    let store = |a: u64, v: u32| match device.words.borrow_mut().get_mut(&a) {
        Some(slot) => {
            *slot = v;
            true
        }
        None => false,
    };
    let asked = RefCell::new(Vec::new());
    let fetched = RefCell::new(Vec::new());
    let sample = |s: &Sample| {
        asked.borrow_mut().push(s.clone());
        [0; 4]
    };
    let fetch = |binding: u32, _: u32, _: u32, _: u32| {
        fetched.borrow_mut().push(binding);
        [0u32; 4]
    };
    let none = |_: u32, _: u32, _: u32, _: u32| [0u32; 4];
    let env = Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &fetch,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0; 2],
        push: &push,
        memory: &read,
        sample: &sample,
    };
    exec::run_device(spirv, &env, &store).unwrap();
    (asked.into_inner(), fetched.into_inner())
}

#[test]
fn a_sample_of_the_preamble_at_an_offset_the_preamble_computes_takes_the_probe() {
    for (sample, op) in [(SMPF_MEMORY, "smpf"), (SMPI_MEMORY, "smpi")] {
        let p = preamble_program(sample);
        assert!(descriptors(&p).unwrap().is_empty(), "{op}");
        assert_eq!(computed_samples(&p).unwrap(), 1, "{op}");
        for stage in [Stage::Fragment, Stage::Vertex, Stage::Kernel] {
            let b = if stage == Stage::Kernel {
                kernel_bindings(Computed::Refused)
            } else {
                bindings(Computed::Refused)
            };
            let e = translate(&p, stage, &b).unwrap_err();
            assert_eq!((e.part, e.op), ("preamble", op), "{stage:?}: {e}");
            assert!(e.why.contains("preamble computes"), "{e}");
            assert!(e.why.contains("ran no probe"), "{e}");
        }
        let t = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
        assert!(t.interface.computed);
        assert_eq!(t.interface.push_bytes, COMPUTED_PUSH_BYTES);
        let device = Device::new(&[]);
        for i in 0..4 {
            let (asked, fetched) = run_fetching(&t.spirv, &device, 32 * i);
            assert!(
                asked.is_empty() && fetched.is_empty(),
                "{op}: the probe sampled"
            );
        }
        let mut keys = device.slots();
        keys.sort_unstable();
        let want: Vec<u64> = (0..4).map(|i| SET + 32 * i).collect();
        assert_eq!(keys, want, "{op}");
        assert_eq!(device.word(PROBE + PROBE_LOST), 0);
    }
}

#[test]
fn the_real_draw_takes_the_texture_of_a_preamble_sample_from_its_table() {
    let computed = Computed::Table {
        images: 2,
        samplers: 0,
        class: Class::Float,
    };
    let keys = [SET + 0x20, SET + 0x60];
    for (sample, fetch) in [(SMPF_MEMORY, false), (SMPI_MEMORY, true)] {
        let p = preamble_program(sample);
        let t = translate(&p, Stage::Fragment, &bindings(computed)).unwrap();
        assert_eq!(t.interface.table_images, 2);
        let device = Device::new(&tagged(&keys, &t));
        for (i, k) in keys.iter().enumerate() {
            let (asked, fetched) = run_fetching(&t.spirv, &device, (k - SET) as u32);
            let images: Vec<u32> = if fetch {
                assert!(asked.is_empty(), "a fetch sampled");
                fetched
            } else {
                assert!(fetched.is_empty(), "a sample fetched");
                asked.iter().map(|s| s.image).collect()
            };
            assert_eq!(images, vec![TABLE_BINDING + i as u32], "key {k:#x}");
        }
        assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
        // A key the probe did not see samples zero and counts (GX16).
        run_fetching(&t.spirv, &device, 0x40);
        assert_eq!(device.word(PROBE + PROBE_MISSES), 1, "fetch {fetch}");
    }
}

#[test]
fn a_kernel_takes_a_preamble_sample_at_an_offset_the_preamble_computes() {
    let mut uniforms = vec![0u32; 12];
    uniforms[2] = SET as u32;
    uniforms[3] = (SET >> 32) as u32;
    uniforms[10] = 0x60;
    for sample in [SMPF_MEMORY, SMPI_MEMORY] {
        let p = preamble_program(sample);
        let t = translate(&p, Stage::Kernel, &kernel_bindings(Computed::Probe)).unwrap();
        assert_eq!(t.interface.push_bytes, KERNEL_PUSH_BYTES);
        let device = Device::new(&[]);
        assert!(run_kernel(&t.spirv, &device, &uniforms).is_empty());
        assert_eq!(device.slots(), vec![SET + 0x60]);
        let computed = Computed::Table {
            images: 1,
            samplers: 0,
            class: Class::Float,
        };
        let t = translate(&p, Stage::Kernel, &kernel_bindings(computed)).unwrap();
        let device = Device::new(&tagged(&[SET + 0x60], &t));
        let asked = run_kernel(&t.spirv, &device, &uniforms);
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].image, TABLE_BINDING);
        assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    }
}

// GZ31t: a fragment shader's load of a storage image (an `smpi` marked
// `rw`) at an offset the thread computes, as Mesa's Vulkan driver writes
// it for an element of an array of storage images indexed by a dynamic
// value (dEQP's `binding_model.descriptorset_random.*.dynindexed.*`): the
// descriptor at the base in `du8` plus `r5`, the texel at `(r6, r7)`, the
// level the zero in `u48l` that the word list fills.

/// `mov r5, u10`: the offset the thread computes.
const MOV_R5: &str = "7e1594098000";
/// `ldimm r6, 3`.
const LDIMM_R6_3: &str = "621903000000";
/// `ldimm r7, 0`.
const LDIMM_R7_0: &str = "621d00000000";
/// `smpi r8, du8, r5, ss0, r6, u48l, rw, 2d, x, lod_min, a`.
const SMPI_RW_DU8_R5: &str = "71a10c20ca6a210004100000";
/// `wait a`.
const WAIT_A: &str = "3800";

fn computed_load() -> crate::program::Program {
    let main = bytes(&[MOV_R5, LDIMM_R6_3, LDIMM_R7_0, SMPI_RW_DU8_R5, WAIT_A, STOP]);
    from_parts(&main, None).unwrap()
}

/// Run the fragment module of the computed load with `u10` = `offset`,
/// and give the fetches it asked for: binding, x, y and level.
fn run_load(spirv: &[u32], device: &Device, offset: u32) -> Vec<[u32; 4]> {
    let mut uniforms = vec![0u32; 32];
    // The set in `du8` for the memory form, and in `du4` for a state
    // store (GZ32b).
    uniforms[4] = SET as u32;
    uniforms[5] = (SET >> 32) as u32;
    uniforms[8] = SET as u32;
    uniforms[9] = (SET >> 32) as u32;
    uniforms[10] = offset;
    let push = [
        0,
        0,
        0,
        0,
        LOOKUP as u32,
        (LOOKUP >> 32) as u32,
        PROBE as u32,
        (PROBE >> 32) as u32,
    ];
    let read = |a: u64| device.words.borrow().get(&a).copied();
    let store = |a: u64, v: u32| {
        let mut w = device.words.borrow_mut();
        match w.get_mut(&a) {
            Some(slot) => {
                *slot = v;
                true
            }
            None => false,
        }
    };
    let asked = RefCell::new(Vec::new());
    let fetch = |b: u32, x: u32, y: u32, l: u32| {
        asked.borrow_mut().push([b, x, y, l]);
        [0u32; 4]
    };
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no storage image") };
    let env = Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &fetch,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0; 2],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    exec::run_device(spirv, &env, &store).unwrap();
    asked.into_inner()
}

/// The load takes the probe and the table as a sample at a computed
/// offset does: the probe puts its key and loads nothing, and the real
/// draw fetches the texel from the table's element of its key at level
/// 0. Without a probe it is refused by name, as a computed sample is.
#[test]
fn a_fragment_shaders_image_load_at_a_computed_offset_fetches_from_the_table() {
    let p = computed_load();
    assert_eq!(computed_samples(&p).unwrap(), 1);
    let e = translate(&p, Stage::Fragment, &bindings(Computed::Refused)).unwrap_err();
    assert!(e.why.contains("ran no probe"), "{e}");

    let t = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    assert!(t.interface.computed);
    let device = Device::new(&[]);
    for i in [2u32, 0, 5, 2] {
        assert!(
            run_load(&t.spirv, &device, 32 * i).is_empty(),
            "the probe loaded"
        );
    }
    let mut keys = device.slots();
    keys.sort_unstable();
    assert_eq!(keys, [SET, SET + 64, SET + 160]);

    let images = 3;
    let computed = Computed::Table {
        images,
        samplers: 0,
        class: Class::Uint,
    };
    let t = translate(&p, Stage::Fragment, &bindings(computed)).unwrap();
    let table = t.interface.table_image.expect("the table's image type");
    assert_eq!(
        (table.binding, table.class, table.dim),
        (TABLE_BINDING, Class::Uint, crate::spirv::num::DIM_2D)
    );
    let mut keys = vec![SET, SET + 64, SET + 160];
    keys.resize(table_entries(images) as usize, EMPTY_KEY);
    let device = Device::new(&tagged(&keys, &t));
    for (i, offset) in [0u32, 64, 160].into_iter().enumerate() {
        let asked = run_load(&t.spirv, &device, offset);
        assert_eq!(
            asked,
            [[TABLE_BINDING + i as u32, 3, 0, 0]],
            "offset {offset}"
        );
    }
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
}

// GZ31z: two computed samples of one module, of two classes and two image
// types (U2 of GZ31t, N2 of GZ31s): `descriptorset_random` indexes an
// array of `texture2D` and one of `itexture2DArray` by dynamic values in
// one shader. The second sample is the first's in `2d_array`.

/// `smpf` of `du2` at `r4`, as [`SMPF_MEMORY`] but `2d_array`.
const SMPF_MEMORY_ARRAY: &str = "31814000c8630f4a01000000";

/// The keys of a module of the two samples, each with its tag: the main
/// part at byte 6 and at byte 18.
const TAG_2D: Tag = 3;
const TAG_ARRAY: Tag = 9;

fn two_samples() -> crate::program::Program {
    let s: String = [MOV_R4, SMPF_MEMORY, SMPF_MEMORY_ARRAY, STOP].concat();
    let main: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    from_parts(&main, None).unwrap()
}

#[test]
fn one_table_holds_textures_of_two_classes_and_two_image_types() {
    let p = two_samples();
    assert_eq!(computed_samples(&p).unwrap(), 2);
    // The probe puts one key a sample: the same descriptor, two tags.
    let t = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    assert!(run(&t.spirv, &device, 0x40).is_empty());
    let mut keys = device.raw_slots();
    keys.sort_unstable();
    let tagged_key = |tag: Tag| (SET + 0x40) | u64::from(tag) << 40;
    assert_eq!(keys, vec![tagged_key(TAG_2D), tagged_key(TAG_ARRAY)]);
    assert_eq!(key_tag(keys[1]), TAG_ARRAY);
    assert_eq!(key_address(keys[1]), SET + 0x40);

    // The real draw: a float 2D texture for the first sample and a sint
    // 2D array for the second, two arrays at one binding.
    let mut b = bindings(Computed::Table {
        images: 2,
        samplers: 0,
        class: Class::Float,
    });
    b.table_classes = vec![(TAG_2D, Class::Float), (TAG_ARRAY, Class::Sint)];
    let t = translate(&p, Stage::Fragment, &b).unwrap();
    assert_eq!(t.interface.table_images, 2);
    let tags: Vec<(Tag, Class, u32, bool, bool)> = t
        .interface
        .table_tags
        .iter()
        .map(|u| {
            (
                u.tag,
                u.image.class,
                u.image.dim,
                u.image.arrayed,
                u.image.binding == TABLE_BINDING,
            )
        })
        .collect();
    let dim_2d = crate::spirv::num::DIM_2D;
    assert_eq!(
        tags,
        vec![
            (TAG_2D, Class::Float, dim_2d, false, true),
            (TAG_ARRAY, Class::Sint, dim_2d, true, true),
        ]
    );
    assert!(t.interface.table_tags.iter().all(|u| !u.load));
    let device = Device::new(&keys);
    let asked = run(&t.spirv, &device, 0x40);
    // The executor names an element by its binding; the type of each
    // array is in `table_tags` above.
    let got: Vec<u32> = asked.iter().map(|s| s.image).collect();
    assert_eq!(got, vec![TABLE_BINDING, TABLE_BINDING + 1]);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
}

/// Three calls of a function of 600 `iadd r4, r4, r5` and a sample at `r4`,
/// placed at each call, with `r5` of 4, 8 and 12. The `pop_exec` gives the
/// program control flow, as a call through a register does.
fn three_calls_of_a_sample() -> crate::program::Program {
    const FUNCTION: usize = 601;
    let bytes = |s: &str| -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let mut code = bytes("7e1194098000");
    for argument in [4u8, 8, 12] {
        code.extend([0x62, 0x15, argument, 0, 0, 0]);
        code.extend([0x8e, 0x11, 0xc8, 0xa6, 0x6c, 0, 0, 0].repeat(FUNCTION - 1));
        code.extend(bytes(SMPF_MEMORY));
    }
    code.extend([0x52, 0x0e, 0, 0, 0, 0]);
    code.extend(bytes(STOP));
    let mut p = from_parts(&code, None).unwrap();
    for ins in p.main.iter_mut().filter(|i| i.op == Op::Ldimm32) {
        ins.imms.push((crate::calls::PLACED, FUNCTION as u64));
    }
    p
}

/// G1613: a function with a texture at a computed place is in the module once,
/// in the probe and in the real draw, and its sample has one name. The form
/// with every copy takes the same keys and the same elements.
#[test]
fn a_shared_function_samples_at_a_computed_offset_as_its_copies_do() {
    use crate::translate::translate_every_copy;
    let p = three_calls_of_a_sample();
    let both = |computed: Computed| {
        let b = bindings(computed);
        let once = translate(&p, Stage::Fragment, &b).unwrap();
        let copies = translate_every_copy(&p, Stage::Fragment, &b).unwrap();
        let (words, all) = (once.spirv.len(), copies.spirv.len());
        assert!(words * 2 < all, "{words} words, and {all} with every copy");
        [once, copies]
    };
    let offsets = [0u64, 2400, 2400 + 4800, 2400 + 4800 + 7200];
    let want: Vec<u64> = offsets[1..].iter().map(|o| SET + 0x40 + o).collect();
    let mut keys = Vec::new();
    for t in both(Computed::Probe) {
        let device = Device::new(&[]);
        assert!(run(&t.spirv, &device, 0x40).is_empty());
        let mut got = device.raw_slots();
        got.sort_unstable();
        assert_eq!(
            got.iter().map(|k| key_address(*k)).collect::<Vec<_>>(),
            want
        );
        assert!(got.iter().all(|k| key_tag(*k) == key_tag(got[0])));
        keys = got;
    }
    keys.push(EMPTY_KEY);
    for t in both(Computed::Table {
        images: 3,
        samplers: 0,
        class: Class::Float,
    }) {
        assert_eq!(t.interface.table_tags.len(), 1);
        let device = Device::new(&keys);
        let asked = run(&t.spirv, &device, 0x40);
        // The executor starts again for the gradients of a sample, so the
        // last three are those of the whole run.
        let got: Vec<u32> = asked.iter().map(|s| s.image).collect();
        assert!(
            got.ends_with(&[0, 1, 2].map(|i| TABLE_BINDING + i)),
            "{got:?}"
        );
        assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    }
}

/// G1613: how long the module of a shader with many samples is, whose colours
/// take 4000 half multiply-adds. The host builds a module of 700,000 words for
/// seconds, and the job of the guest waits. A change that makes the modules
/// longer fails here.
#[test]
fn the_module_of_a_long_shader_stays_short() {
    const SAMPLES: usize = 40;
    const COLOURS: usize = 100;
    const LOAD: &str = "0541000e00c8f200";
    let mut code = MOV_R4.to_string();
    // Each sample after four loads of the shape `du0[r0]`, four words each.
    code.push_str(&format!("{}{SMPF_MEMORY}", LOAD.repeat(4)).repeat(SAMPLES));
    code.push_str("520e00000000");
    code.push_str(STOP);
    let bytes: Vec<u8> = (0..code.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap())
        .collect();
    let mut p = from_parts(&bytes, None).unwrap();
    let half = |value: i64| Operand {
        kind: Kind::Reg,
        value,
        size: 16,
        count: 1,
        hint: crate::isa::Hint::None,
        cache: false,
        lu: false,
        abs: false,
        neg: false,
        sat: false,
        sx: false,
    };
    let mut main = Vec::new();
    for ins in std::mem::take(&mut p.main) {
        let sample = ins.op == Op::Smpf;
        main.push(ins);
        if sample {
            main.extend((0..COLOURS as i64).map(|n| Instr {
                op: Op::Hfma,
                offset: 0,
                bytes: vec![0; 2],
                dests: vec![half(40 + n % 8)],
                srcs: vec![half(40 + n % 8), half(48), half(49 + n % 4)],
                imms: Vec::new(),
                mods: Vec::new(),
            }));
        }
    }
    let mut at = 0;
    for ins in &mut main {
        ins.offset = at;
        at += ins.len();
    }
    p.main = main;
    let words = |computed: Computed| {
        let b = Bindings {
            native_halves: true,
            native_half_fma: true,
            ..bindings(computed)
        };
        translate(&p, Stage::Fragment, &b).unwrap().spirv.len()
    };
    let real = words(Computed::Table {
        images: 128,
        samplers: 0,
        class: Class::Float,
    });
    let probe = words(Computed::Probe);
    // 802,367 words of the real form when this was written, a seventh of them
    // decorations, which cost the host nothing.
    assert!(real < 830_000, "{real} words");
    assert!(probe < 830_000, "{probe} words of the probe");
}

#[test]
fn a_sample_past_the_bytes_a_tag_holds_is_refused_by_name() {
    let mut s: String = MOV_R4.to_string();
    // `mov r4, u10` again until the sample is past the tag's bytes.
    while s.len() / 2 < TAG_PART_BYTES {
        s.push_str(MOV_R4);
    }
    s.push_str(SMPF_MEMORY);
    s.push_str(STOP);
    let main: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    let p = from_parts(&main, None).unwrap();
    let e = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap_err();
    assert!(e.why.contains("a key's tag holds"), "{e}");
}

/// GZ33b (Q3 of GZ32t): a sample past the 16 KiB a tag held before, as
/// the `smpi` at byte 16,390 of the preamble of `sets8.unifindexed`, takes
/// a tag of its offset, the address below it and no other bit, and the
/// refusal of rung 3 names its place.
#[test]
fn a_sample_past_16_kib_of_its_part_takes_a_tag_of_its_offset() {
    let mut s: String = MOV_R4.to_string();
    while s.len() / 2 <= 16384 {
        s.push_str(MOV_R4);
    }
    let at = s.len() / 2;
    s.push_str(SMPF_MEMORY);
    s.push_str(STOP);
    let main: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    let p = from_parts(&main, None).unwrap();
    let t = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    run(&t.spirv, &device, 0x40);
    let below = (-3i32 * 32) as u32;
    run(&t.spirv, &device, below);
    let mut keys = device.raw_slots();
    keys.sort_unstable();
    let tag = (at / 2) as Tag;
    assert!(at > 16384 && tag > 0x1fff, "{at}");
    assert_eq!(key_tag(keys[0]), tag);
    assert_eq!(keys[0], (SET + 0x40) | u64::from(tag) << 40);
    assert_eq!(key_address(keys[0]), SET + 0x40);
    assert!(!key_below_zero(keys[0]) && !key_is_pbe(keys[0]));
    assert_eq!(key_tag(keys[1]), tag);
    assert!(key_below_zero(keys[1]));
    let why = below_zero(&keys).expect("refused");
    assert!(
        why.contains(&format!("the sample at byte {at} of the main part")),
        "{why}"
    );
}

// GZ31z (U3 of GZ31t): an `imgw` whose PBE descriptor is at the base in
// `du22` plus an offset the program computes, as Mesa's Vulkan driver
// writes a storage image of `descriptorset_random` whose offset the
// preamble computes into `u26`: `mov r1, u26` and the `imgw` of
// `r8_r9_r10_r11` at (`r6`, `r7`) through `du22` plus `r1`.

/// `mov r1, u26`.
const MOV_R1_U26: &str = "7e05b4098000";
/// `imgw r8_r9_r10_r11, du22, r1, r6, 0, 2d`.
const IMGW_COMPUTED: &str = "f1a18c80c24a0b00";
/// The image the PBE descriptor names: 4 by 4 texels of four bytes.
const IMG: u64 = 0x9000_0000;

/// The address table of GD4 a kernel reaches guest memory through, and
/// its sixteen zero bytes.
const ADDRESS_TABLE: u64 = 0x1000_0000;
const ZERO_BYTES: u64 = 0x2000_0000;

/// Map the 16 KiB page of `va` to itself in the address table of
/// `device`, as the renderer maps a page of guest memory to its host copy.
fn map_page(device: &Device, va: u64) {
    use crate::translate::{TABLE_SECOND, TABLE_TOP};
    let mut w = device.words.borrow_mut();
    let mut put = |at: u64, v: u64| {
        w.insert(at, v as u32);
        w.insert(at + 4, (v >> 32) as u32);
    };
    let second = ADDRESS_TABLE + 8 * TABLE_TOP;
    put(ADDRESS_TABLE + 8 * ((va >> 25) & (TABLE_TOP - 1)), second);
    put(second + 8 * ((va >> 14) & (TABLE_SECOND - 1)), va & !0x3fff);
    put(ZERO_BYTES, 0);
}

fn computed_imgw() -> crate::program::Program {
    let s: String = [MOV_R1_U26, IMGW_COMPUTED, STOP].concat();
    let main: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    from_parts(&main, None).unwrap()
}

fn pbe_uniforms(offset: u32) -> Vec<u32> {
    let mut u = vec![0u32; 28];
    u[22] = SET as u32;
    u[23] = (SET >> 32) as u32;
    u[26] = offset;
    u
}

fn pbe_image() -> AddressImage {
    let chan = |shift| {
        Some(Channel {
            kind: ChannelKind::Uint,
            bits: 8,
            shift,
        })
    };
    AddressImage {
        slot: COMPUTED_PBE_SLOT,
        format: TexelFormat {
            bytes: 4,
            encoding: Encoding::Channels([chan(0), chan(8), chan(16), chan(24)]),
            srgb: false,
            store_swizzle: [0, 1, 2, 3],
            toward_zero: false,
            load_swizzle: [0, 1, 2, 3],
        },
        layout: TexelLayout {
            base: IMG,
            layer_stride: 64,
            bytes: 4,
            width: 4,
            height: 4,
            layers: 1,
            tiling: TexelTiling::Linear { stride: 16 },
            samples: 1,
        },
    }
}

#[test]
fn an_imgw_at_an_offset_the_program_computes_takes_the_probe_and_its_image() {
    let p = computed_imgw();
    assert_eq!(computed_samples(&p).unwrap(), 1);
    let e = translate(&p, Stage::Kernel, &kernel_bindings(Computed::Refused)).unwrap_err();
    assert!(
        e.why
            .contains("PBE descriptor at an offset the program computes"),
        "{e}"
    );
    assert!(e.why.contains("ran no probe"), "{e}");

    // The probe puts the key of the PBE descriptor, with the tag of the
    // `imgw` at byte 6 and the PBE bit, and writes nothing.
    let t = translate(&p, Stage::Kernel, &kernel_bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    for i in 0..16 {
        device.words.borrow_mut().insert(IMG + 4 * i, 0xdead_beef);
    }
    run_kernel(&t.spirv, &device, &pbe_uniforms(0x40));
    let keys = device.raw_slots();
    assert_eq!(keys.len(), 1);
    let key = keys[0];
    assert!(key_is_pbe(key), "{key:#x}");
    assert_eq!(key_address(key), SET + 0x40);
    assert_eq!(key_tag(key) & 0x1fff, 3);
    assert_eq!(device.word(IMG), 0xdead_beef, "the probe wrote");

    // The real launch writes the texel at (0, 0) of the key's image by
    // address; another offset writes nothing and counts a miss.
    let mut b = kernel_bindings(Computed::Table {
        images: 0,
        samplers: 0,
        class: Class::Float,
    });
    b.computed_pbes = vec![(key, COMPUTED_PBE_SLOT)];
    b.address_images = vec![pbe_image()];
    let t = translate(&p, Stage::Kernel, &b).unwrap();
    let device = Device::new(&[EMPTY_KEY]);
    map_page(&device, IMG);
    for i in 0..16 {
        device.words.borrow_mut().insert(IMG + 4 * i, 0xdead_beef);
    }
    run_kernel(&t.spirv, &device, &pbe_uniforms(0x40));
    assert_eq!(device.word(IMG), 0, "the texel of the key's image");
    assert_eq!(device.word(IMG + 4), 0xdead_beef);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    device.words.borrow_mut().insert(IMG, 0xdead_beef);
    run_kernel(&t.spirv, &device, &pbe_uniforms(0x80));
    assert_eq!(device.word(IMG), 0xdead_beef, "a key the probe did not see");
    assert_eq!(device.word(PROBE + PROBE_MISSES), 1);
}

// GZ32b (V10 of GZ31v): an `imgw` and an image load (`rw`) through a state
// slot that a state store of the preamble fills at an offset the preamble
// computes, as Mesa's Vulkan driver writes a storage image of
// `descriptorset_random` (`load ts0, du2, r1` after `imul` and `iadd` of an
// index it loads): here `mov r4, u10` and `load ts0, du4, r4` in the
// preamble, as in class B above.

/// `imgw r8_r9_r10_r11, ts0, r6, 0, 2d`: [`IMGW_COMPUTED`] through `ts0`.
const IMGW_TS0: &str = "f1a18c80004a0000";
/// `smpi r8, ts0, ss0, r6, u48l, rw, 2d, x, lod_min, a`:
/// [`SMPI_RW_DU8_R5`] through `ts0`.
const SMPI_RW_TS0: &str = "71a10c20006a210000100000";

fn slot_program(main: &[&str]) -> crate::program::Program {
    let pre = bytes(&[PRE_MOV_R4, TS0_R4, STOP]);
    from_parts(&bytes(main), Some(&pre)).unwrap()
}

/// The probe puts the key of the PBE descriptor the store would copy, with
/// the tag of the `imgw` and the PBE bit, and writes nothing; the real
/// launch writes the texel into the image by address of that key, and a
/// key the probe did not see writes nothing and counts a miss. Without a
/// probe the store is refused by name, as before.
#[test]
fn an_imgw_through_a_slot_filled_at_a_computed_offset_takes_the_probe_and_its_image() {
    let p = slot_program(&[IMGW_TS0, STOP]);
    let main = &p.main[0];
    assert_eq!(
        (main.op, main.srcs[1].kind, main.srcs[2].kind),
        (Op::Imgw, Kind::None, Kind::Ts)
    );
    assert_eq!(computed_samples(&p).unwrap(), 1);
    assert_eq!(computed_state_slots(&p).unwrap(), vec![0]);
    let e = translate(&p, Stage::Kernel, &kernel_bindings(Computed::Refused)).unwrap_err();
    assert!(e.why.contains("ran no probe"), "{e}");

    let t = translate(&p, Stage::Kernel, &kernel_bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    for i in 0..16 {
        device.words.borrow_mut().insert(IMG + 4 * i, 0xdead_beef);
    }
    run_kernel(&t.spirv, &device, &class_b_uniforms(0x40));
    let keys = device.raw_slots();
    assert_eq!(keys.len(), 1);
    let key = keys[0];
    assert!(key_is_pbe(key), "{key:#x}");
    assert_eq!(key_address(key), SET + 0x40);
    assert_eq!(
        key_tag(key) & 0x1fff,
        0,
        "the imgw at byte 0 of the main part"
    );
    assert_eq!(device.word(IMG), 0xdead_beef, "the probe wrote");

    let mut b = kernel_bindings(Computed::Table {
        images: 0,
        samplers: 0,
        class: Class::Float,
    });
    b.computed_pbes = vec![(key, COMPUTED_PBE_SLOT)];
    b.address_images = vec![pbe_image()];
    let t = translate(&p, Stage::Kernel, &b).unwrap();
    let device = Device::new(&[EMPTY_KEY]);
    map_page(&device, IMG);
    for i in 0..16 {
        device.words.borrow_mut().insert(IMG + 4 * i, 0xdead_beef);
    }
    run_kernel(&t.spirv, &device, &class_b_uniforms(0x40));
    assert_eq!(device.word(IMG), 0, "the texel of the key's image");
    assert_eq!(device.word(IMG + 4), 0xdead_beef);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    device.words.borrow_mut().insert(IMG, 0xdead_beef);
    run_kernel(&t.spirv, &device, &class_b_uniforms(0x80));
    assert_eq!(device.word(IMG), 0xdead_beef, "a key the probe did not see");
    assert_eq!(device.word(PROBE + PROBE_MISSES), 1);

    // A fragment program takes the same `imgw`: it was refused as a state
    // slot that the draw names no image of by address (GZ28e).
    translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let mut b = bindings(Computed::Table {
        images: 0,
        samplers: 0,
        class: Class::Float,
    });
    b.computed_pbes = vec![(key, COMPUTED_PBE_SLOT)];
    b.address_images = vec![pbe_image()];
    translate(&p, Stage::Fragment, &b).unwrap();
}

/// GZ32h (N1 of #2143): an `imgw` of the preamble through the slot is
/// refused by name, as a sample of the preamble through it is: it was
/// taken without a word, where the key of the slot is the main
/// program's.
#[test]
fn an_imgw_or_a_sample_in_the_preamble_through_a_slot_filled_at_a_computed_offset_is_refused() {
    for (access, why) in [
        (
            IMGW_TS0,
            "an imgw in the preamble of a slot filled at a computed offset",
        ),
        (
            SMPI_RW_TS0,
            "a sample in the preamble of a slot filled at a computed offset",
        ),
    ] {
        let pre = bytes(&[PRE_MOV_R4, TS0_R4, access, STOP]);
        let p = from_parts(&bytes(&[STOP]), Some(&pre)).unwrap();
        assert_eq!(computed_state_slots(&p).unwrap(), vec![0], "{access}");
        let e = translate(&p, Stage::Kernel, &kernel_bindings(Computed::Probe)).unwrap_err();
        assert!(e.why.contains(why), "{access}: {e}");
        let e = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap_err();
        assert!(e.why.contains(why), "{access}: {e}");
    }
}

/// A fragment program's image load through the slot takes the probe and
/// the table as a load in the memory form at a computed offset does
/// (GZ31t): the probe puts the key and loads nothing, and the real draw
/// fetches the texel from the table's element of its key.
#[test]
fn an_image_load_through_a_slot_filled_at_a_computed_offset_fetches_from_the_table() {
    let p = slot_program(&[LDIMM_R6_3, LDIMM_R7_0, SMPI_RW_TS0, WAIT_A, STOP]);
    assert_eq!(computed_state_slots(&p).unwrap(), vec![0]);
    let t = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    for i in [2u32, 0, 2] {
        assert!(
            run_load(&t.spirv, &device, 32 * i).is_empty(),
            "the probe loaded"
        );
    }
    let mut keys = device.slots();
    keys.sort_unstable();
    assert_eq!(keys, [SET, SET + 64]);

    let computed = Computed::Table {
        images: 2,
        samplers: 0,
        class: Class::Uint,
    };
    let t = translate(&p, Stage::Fragment, &bindings(computed)).unwrap();
    assert!(t.interface.table_tags.iter().all(|u| u.load));
    let device = Device::new(&tagged(&[SET, SET + 64], &t));
    for (i, offset) in [0u32, 64].into_iter().enumerate() {
        let asked = run_load(&t.spirv, &device, offset);
        assert_eq!(
            asked,
            [[TABLE_BINDING + i as u32, 3, 0, 0]],
            "offset {offset}"
        );
    }
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    run_load(&t.spirv, &device, 128);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 1);
}

// GZ32g (N1 of GZ31t, B8 of GZ32b): a fragment program that writes an
// image by an `imgw` at a computed offset and then loads that image at a
// computed offset, as `descriptorset_random`'s storage images do. The
// load read the table's host copy, made before the draw; a key that the
// renderer names by address (`Bindings::computed_loads`) reads the texel
// in guest memory, so it sees the program's own store.

/// `ldimm r8, 7`: the texel the first `imgw` writes.
const LDIMM_R8_7: &str = "622107000000";

/// `mov r1, u26`, `mov r5, u10`, the coordinate (3, 0), the texel 7 in
/// `r8`, its `imgw` at `du22 + r1`, the load of `du8 + r5` into `r8`, and
/// the `imgw` of what it loaded at the same place.
fn write_then_load() -> crate::program::Program {
    let main = bytes(&[
        MOV_R1_U26,
        MOV_R5,
        LDIMM_R6_3,
        LDIMM_R7_0,
        LDIMM_R8_7,
        IMGW_COMPUTED,
        SMPI_RW_DU8_R5,
        WAIT_A,
        IMGW_COMPUTED,
        STOP,
    ]);
    from_parts(&main, None).unwrap()
}

/// Run the fragment module of [`write_then_load`]: the PBE descriptor at
/// `SET + 0x40`, the loaded texture's at `SET + offset`, the address table
/// in the push words, and a fetch of the table that gives 0x55.
fn run_write_then_load(spirv: &[u32], device: &Device, offset: u32) {
    let mut uniforms = pbe_uniforms(0x40);
    uniforms.resize(32, 0);
    uniforms[8] = SET as u32;
    uniforms[9] = (SET >> 32) as u32;
    uniforms[10] = offset;
    let push = [
        ADDRESS_TABLE as u32,
        (ADDRESS_TABLE >> 32) as u32,
        ZERO_BYTES as u32,
        (ZERO_BYTES >> 32) as u32,
        LOOKUP as u32,
        (LOOKUP >> 32) as u32,
        PROBE as u32,
        (PROBE >> 32) as u32,
    ];
    let read = |a: u64| device.words.borrow().get(&a).copied();
    let store = |a: u64, v: u32| {
        let mut w = device.words.borrow_mut();
        match w.get_mut(&a) {
            Some(slot) => {
                *slot = v;
                true
            }
            None => false,
        }
    };
    let fetch = |_: u32, _: u32, _: u32, _: u32| [0x55u32; 4];
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no storage image") };
    let env = Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms,
        fetch: &fetch,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0; 2],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    exec::run_device(spirv, &env, &store).unwrap();
}

/// The texel at (3, 0) of the image at `IMG`, after a run of `t` with the
/// image's words at 0xdeadbeef.
fn written_then_loaded(t: &crate::translate::Translation, keys: &[u64], offset: u32) -> u32 {
    let device = Device::new(keys);
    map_page(&device, IMG);
    for i in 0..16 {
        device.words.borrow_mut().insert(IMG + 4 * i, 0xdead_beef);
    }
    run_write_then_load(&t.spirv, &device, offset);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    device.word(IMG + 12)
}

#[test]
fn a_computed_load_of_an_image_the_program_writes_reads_the_written_texel() {
    let p = write_then_load();
    let t = translate(&p, Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    run_write_then_load(&t.spirv, &device, 0x80);
    let keys = device.raw_slots();
    let pbes: Vec<u64> = keys.iter().copied().filter(|k| key_is_pbe(*k)).collect();
    let loads: Vec<u64> = keys.iter().copied().filter(|k| !key_is_pbe(*k)).collect();
    assert_eq!(pbes.len(), 2, "two imgw, two tags: {keys:#x?}");
    assert_eq!(loads.len(), 1, "{keys:#x?}");
    let load = loads[0];
    assert_eq!(key_address(load), SET + 0x80);

    let mut b = bindings(Computed::Table {
        images: 1,
        samplers: 0,
        class: Class::Uint,
    });
    b.computed_pbes = vec![
        (pbes[0], COMPUTED_PBE_SLOT),
        (pbes[1], COMPUTED_PBE_SLOT + 1),
    ];
    b.address_images = vec![
        pbe_image(),
        AddressImage {
            slot: COMPUTED_PBE_SLOT + 1,
            ..pbe_image()
        },
    ];
    // Before GZ32g: the load fetches the table's copy, 0x55, which the
    // second `imgw` writes.
    let before = translate(&p, Stage::Fragment, &b).unwrap();
    assert_eq!(written_then_loaded(&before, &[load], 0x80) & 0xff, 0x55);

    // The key named by address: the load reads the 7 the first `imgw`
    // wrote, and the second writes it again.
    b.computed_loads = vec![(load, COMPUTED_LOAD_SLOT)];
    b.address_images.push(AddressImage {
        slot: COMPUTED_LOAD_SLOT,
        ..pbe_image()
    });
    let t = translate(&p, Stage::Fragment, &b).unwrap();
    assert_eq!(written_then_loaded(&t, &[load], 0x80) & 0xff, 7);

    // A load of another key of the table reads the table's copy.
    let other = load + 0x40;
    let mut b2 = b.clone();
    b2.computed_loads = vec![(other, COMPUTED_LOAD_SLOT)];
    let t = translate(&p, Stage::Fragment, &b2).unwrap();
    assert_eq!(written_then_loaded(&t, &[load], 0x80) & 0xff, 0x55);
}

/// N1 of #2944: the same of a sampler at an offset the preamble computes. The
/// second word is [`SMPF_TS0_SS1`] with its `dim` made `2d_array`.
#[test]
fn a_computed_sampler_says_whether_its_views_are_plain_2d() {
    for (sample, other) in [(SMPF_TS0_SS1, false), ("3101400000630f01", true)] {
        let pre = bytes(&[PRE_MOV_R4, TS0_R4, IADD_R4_24, SS1_R4, STOP]);
        let p = from_parts(&bytes(&[sample, STOP]), Some(&pre)).unwrap();
        let computed = Computed::Table {
            images: 2,
            samplers: 2,
            class: Class::Float,
        };
        let t = translate(&p, Stage::Fragment, &bindings(computed)).unwrap();
        assert_eq!(t.interface.table_sampler_other_views, other);
    }
}

/// G2470 (card #3638): a sample of a texture at a computed offset, whose
/// sampler is in a register that can name a bicubic one, names its tag, so
/// that the draw gives the range of each texture. A view that is not one 2D
/// image is refused by name.
#[test]
fn a_bicubic_sampler_filters_a_texture_of_the_table() {
    use crate::translate::Cubic;
    let p = two_samples();
    let of = |main: Vec<crate::isa::Instr>, bound: Vec<u32>| {
        let mut b = bindings(Computed::Table {
            images: 1,
            samplers: 0,
            class: Class::Float,
        });
        b.heap_samplers = 0;
        b.bound_samplers = 7;
        b.cubic = Cubic {
            bound,
            ..Cubic::default()
        };
        translate(&Program { main, ..p.clone() }, Stage::Fragment, &b)
    };
    let mut flat = p.main.clone();
    flat.remove(2);
    let plain = of(flat.clone(), vec![]).unwrap().interface;
    assert!(plain.heap_cubic.is_empty() && plain.cubic_tags.is_empty());
    let named = of(flat, vec![6]).unwrap().interface;
    assert_eq!(
        (named.heap_cubic, named.cubic_tags),
        (vec![6], vec![TAG_2D])
    );
    let e = of(p.main.clone(), vec![6]).unwrap_err();
    assert!(e.why.contains("G2470"), "{e}");
}

/// Card #3687: the base of a key is a number of the guest, so the key of a
/// texture can equal an entry of a sampler or of the padding. It takes element 0
/// then, and none outside the array of the images.
#[test]
fn a_texture_key_that_equals_another_entry_stays_inside_the_images() {
    let table = Computed::Table {
        images: 2,
        samplers: 1,
        class: Class::Float,
    };
    let t = translate(&program(), Stage::Fragment, &bindings(table)).unwrap();
    let mut keys = tagged(&[SET + 0x20, SET + 0x40], &t);
    keys.push(keys[0] | SAMPLER_KEY);
    keys.resize(table_entries(3) as usize, EMPTY_KEY);
    let device = Device::new(&keys);
    let element = |set: u64, offset: u32| {
        let asked = run_from(&t.spirv, &device, set, offset).unwrap();
        assert_eq!(asked.len(), 1);
        asked[0].image - TABLE_BINDING
    };
    assert_eq!(element(SET, 0x40), 1);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 0);
    assert_eq!(element(SET | SAMPLER_KEY, 0x20), 0);
    assert_eq!(element(u64::MAX, 0), 0);
    assert_eq!(device.word(PROBE + PROBE_MISSES), 2);
}

/// Review of card #3638: a base of all ones gives the key of the padding, which
/// finds the last entry of a table with more images than keys (G1613). The
/// module loads the range of that entry, so the buffer has a word for it.
#[test]
fn a_key_of_all_ones_reads_no_range_outside_the_buffer_of_the_table() {
    use crate::translate::Cubic;
    use crate::translate::cubic::{Range, table_words};
    let images = 128;
    let mut b = bindings(Computed::Table {
        images,
        samplers: 0,
        class: Class::Float,
    });
    b.heap_samplers = 0;
    b.bound_samplers = 7;
    b.cubic = Cubic {
        bound: vec![6],
        ..Cubic::default()
    };
    let t = translate(&program(), Stage::Fragment, &b).unwrap();
    assert_eq!(t.interface.cubic_tags, [TAG_2D]);
    let mut keys = tagged(&[SET + 0x20], &t);
    keys.resize(table_entries(images) as usize, EMPTY_KEY);
    let ranges = [Range::Any.word()];
    let device = |words: &[u64], first: u64| {
        let device = Device::new(&keys);
        for (i, w) in words.iter().enumerate() {
            let at = LOOKUP - first + 8 * i as u64;
            device.words.borrow_mut().insert(at, *w as u32);
            device.words.borrow_mut().insert(at + 4, (*w >> 32) as u32);
        }
        device
    };
    // With the range of the one texture alone the load is outside.
    let short = device(&ranges, 8);
    assert!(run_from(&t.spirv, &short, SET, 0x20).is_ok());
    let e = run_from(&t.spirv, &short, u64::MAX, 0).unwrap_err();
    assert!(e.0.contains(&format!("{:#x}", LOOKUP - 8 * 128)), "{}", e.0);

    let (words, first) = table_words(&ranges, &keys);
    assert_eq!((words.len(), first), (256, 8 * 128));
    assert_eq!(words[127], ranges[0], "that of the first key is next to it");
    assert_eq!(words[128..], keys);
    let whole = device(&words, first);
    for (set, offset) in [(SET, 0x20), (SET, 0x40), (u64::MAX, 0)] {
        assert!(!run_from(&t.spirv, &whole, set, offset).unwrap().is_empty());
    }
    // A module with no bicubic sample has the keys alone.
    assert_eq!(table_words(&[], &keys), (keys, 0));
}
