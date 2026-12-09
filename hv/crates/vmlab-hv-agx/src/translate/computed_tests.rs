//! Tests of rungs 2 and 3 of GD18 (GZ24) on the memory form of
//! `bindless_tests.rs`: `mov r4, u10` and a sample of `du2` at `r4`, whose
//! offset no trace knows. The programs of the Vulkan driver are the
//! harness of `tests/vk_sample.rs`.

use std::cell::RefCell;
use std::collections::HashMap;

use super::*;
use crate::exec::{self, Env, Sample};
use crate::program::from_parts;
use crate::translate::{
    Bindings, Class, HEAP_BINDING, Stage, computed_samples, descriptors, translate,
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
        }
    }

    fn word(&self, a: u64) -> u32 {
        self.words.borrow()[&a]
    }

    fn slots(&self) -> Vec<u64> {
        (0..PROBE_SLOTS)
            .map(|i| PROBE + PROBE_SLOTS_AT + 8 * i)
            .map(|a| u64::from(self.word(a)) | u64::from(self.word(a + 4)) << 32)
            .filter(|k| *k != 0)
            .collect()
    }
}

/// Run the module with `u10` = `offset`, and give the samples it asked
/// for.
fn run(spirv: &[u32], device: &Device, offset: u32) -> Vec<Sample> {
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
fn a_computed_offset_without_a_probe_is_refused_by_name() {
    let e = translate(&program(), Stage::Fragment, &bindings(Computed::Refused)).unwrap_err();
    assert!(e.why.contains("ran no probe"), "{e}");
    assert_eq!(computed_samples(&program()).unwrap(), 1);
    assert!(descriptors(&program()).unwrap().is_empty());
    let e = translate(&program(), Stage::Kernel, &bindings(Computed::Probe)).unwrap_err();
    assert!(e.why.contains("outside a draw"), "{e}");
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

#[test]
fn the_probe_counts_a_key_that_finds_no_slot() {
    let t = translate(&program(), Stage::Fragment, &bindings(Computed::Probe)).unwrap();
    let device = Device::new(&[]);
    // Fill every slot the search for the key tries with another key.
    let key = SET + 0x40;
    let first = probe_slot(key);
    for k in 0..PROBE_TRIES {
        let a = PROBE + PROBE_SLOTS_AT + 8 * ((first + k) % PROBE_SLOTS);
        device.words.borrow_mut().insert(a, 0xdead_0000 + k as u32);
    }
    run(&t.spirv, &device, 0x40);
    assert_eq!(device.word(PROBE + PROBE_LOST), 1);
    assert!(!device.slots().contains(&key));
}

#[test]
fn the_real_draw_samples_the_element_of_its_key_and_counts_a_miss() {
    let images = 5;
    let computed = Computed::Table {
        images,
        class: Class::Float,
    };
    let t = translate(&program(), Stage::Fragment, &bindings(computed)).unwrap();
    assert_eq!(t.interface.table_images, images);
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
    let device = Device::new(&keys);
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

#[test]
fn a_table_outside_its_limits_is_refused() {
    for images in [0, MAX_TABLE_IMAGES + 1] {
        let computed = Computed::Table {
            images,
            class: Class::Float,
        };
        let e = translate(&program(), Stage::Fragment, &bindings(computed)).unwrap_err();
        assert!(e.why.contains("a table of"), "{e}");
    }
}

#[test]
fn the_entries_of_a_table_are_a_power_of_two() {
    assert_eq!(table_entries(0), 1);
    assert_eq!(table_entries(1), 1);
    assert_eq!(table_entries(5), 8);
    assert_eq!(table_entries(64), 64);
    assert!(probe_slot(u64::MAX) < PROBE_SLOTS);
}
