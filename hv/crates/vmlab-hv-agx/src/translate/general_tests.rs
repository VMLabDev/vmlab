//! Tests of the records of the general shader. What the records do is tested on a
//! device, against the translator, in `vmlab-hv-devices`.

use super::*;
use crate::program::{decode_program, from_parts};

/// `and r0, ^r1, ^r2` with the truth table of each operation.
const LOGIC: [(&str, u32); 5] = [
    ("7e01c242ac00", 0),
    ("7e01c24a2c00", 1),
    ("7e01c2426c00", 2),
    ("7e01c24aec00", 3),
    ("7e01c24a6c00", 4),
];
/// `pixwait 12, 0`, `st_tile r4_r5_r6_r7, 0, 255, 0, u8norm, xyzw`, `stop`.
const STORE: &str = "480c000009110004f0fc00038800";
/// `mov r4, u10` and `smpf r0.., du2, r4, ss0, ..`: the texture is at the address
/// in `du2` plus `r4`.
const SAMPLE: &str = "7e119409800031814000c8620f4a01000000";

fn unhex(s: &str) -> Vec<u8> {
    let byte = |i| u8::from_str_radix(&s[i..i + 2], 16).unwrap();
    (0..s.len()).step_by(2).map(byte).collect()
}

fn program(parts: &[&str]) -> Program {
    from_parts(&unhex(&parts.concat()), None).unwrap()
}

/// A draw of one target, as the renderer has it.
fn bindings(computed: Computed) -> Bindings {
    Bindings {
        samples: 1,
        tile: vec![(0, 0)],
        uvs_varyings: true,
        planes: true,
        quads: true,
        count_steps: true,
        heap_samplers: 16,
        computed,
        ..Bindings::default()
    }
}

fn table() -> Computed {
    Computed::Table {
        images: 2,
        samplers: 0,
        class: Class::Float,
    }
}

/// What both must say of a program: the renderer binds the general shader by it.
fn same_interface(program: &Program, b: &Bindings, what: &str) {
    let ours = lower(program, b).unwrap_or_else(|e| panic!("{what}: {e}"));
    let theirs = translate(program, Stage::Fragment, b).unwrap().interface;
    let ours = ours.interface;
    let part = |i: &Interface| {
        let samplers: Vec<u32> = i.samplers.iter().map(|s| s.slot).collect();
        let inputs: Vec<_> = i.inputs.iter().map(|x| (x.location, x.component)).collect();
        let tags: Vec<_> = i.table_tags.iter().map(|t| (t.tag, t.load)).collect();
        (
            (i.uniform_halves, samplers, inputs, tags),
            (i.descriptors.clone(), i.computed),
            (i.call_words, i.load_words, i.probe_word),
            (i.heap_samplers, i.heap_slots, i.heap_bound),
            (i.counts_steps, i.checks_calls),
            // The general shader has planes in every draw.
            i.planes.as_ref().map_or(Vec::new(), |p| p.of.clone()),
        )
    };
    assert_eq!(part(&ours), part(&theirs), "{what}");
}

#[test]
fn the_interface_is_that_of_the_translator() {
    let sample = program(&[SAMPLE, STORE]);
    for computed in [Computed::Probe, table()] {
        same_interface(&sample, &bindings(computed), "a sample");
    }
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/alu.jsonl"
    ));
    let (mut same, mut refused) = (0, Vec::new());
    for line in text.lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        // The store of `i32` becomes one of `u8norm`: a target of floats.
        let code = p["code"].as_str().unwrap().replace("0002f0fc", "0004f0fc");
        let at = |k: &str| p[k].as_u64().unwrap() as usize;
        let preamble = (p["has_preamble"] == true).then(|| at("preamble_offset"));
        let program = decode_program(&unhex(&code), preamble, at("main_offset")).unwrap();
        let what = format!("{} {}", p["name"], p["bits"]);
        let b = bindings(Computed::Refused);
        match lower(&program, &b) {
            Ok(_) => {
                same_interface(&program, &b, &what);
                same += 1;
            }
            Err(why) => refused.push(format!("{what}: {why}")),
        }
    }
    println!("{same} programs, refused:\n{}", refused.join("\n"));
    assert!(same >= 100, "{same}");
}

/// The two that were exchanged in the first version (card #3736).
#[test]
fn each_logic_instruction_has_its_own_operation() {
    // The first record is the end of the preamble, which the program does not have.
    for (code, op) in LOGIC {
        let g = lower(&program(&[code, STORE]), &bindings(Computed::Refused)).unwrap();
        assert_eq!(
            (g.records[WORDS] & 0xff, g.records[WORDS + 6]),
            (o::BITOP, op),
            "{code}"
        );
    }
}

#[test]
fn a_thread_has_the_bound_of_its_instructions() {
    let g = lower(&program(&[LOGIC[0].0, STORE]), &bindings(Computed::Refused)).unwrap();
    assert_eq!(g.head[10], 1 << 17);
    assert_eq!((g.form, g.loops), (2, 0));
}

/// G2851 (card #3730): the sampler of a register counts from the first handle of
/// the heap, and where the pass has no heap it is a slot that the draw binds, which
/// counts from 0.
#[test]
fn a_sampler_of_a_register_says_where_it_counts_from() {
    // After the end of the preamble and the record of the `mov`.
    let sampler = |b: &Bindings| {
        let g = lower(&program(&[SAMPLE, STORE]), b).unwrap();
        (g.records[2 * WORDS + 7] >> 8, g.interface.heap_bound)
    };
    let heap = bindings(table());
    let bound = Bindings {
        heap_samplers: 0,
        bound_samplers: 4,
        ..bindings(table())
    };
    assert_eq!(sampler(&heap), (0b01, false));
    assert_eq!(sampler(&bound), (0b11, true));
}

#[test]
fn what_the_general_shader_does_not_have_is_refused_by_name() {
    let logic = program(&[LOGIC[0].0, STORE]);
    let no = Computed::Refused;
    let of = |change: fn(&mut Bindings)| {
        let mut b = bindings(Computed::Refused);
        change(&mut b);
        b
    };
    for (program, b, want) in [
        (
            &logic,
            of(|b| b.samples = 4),
            "more than one sample a pixel",
        ),
        (&logic, of(|b| b.quads = false), "no exchange in a quad"),
        (
            &logic,
            of(|b| b.tile = vec![(0, 5)]),
            "the render targets 5",
        ),
        (&logic, of(|b| b.tile.clear()), "no render target"),
        // `popcnt r0, ^r2` is an instruction that no record has.
        (&program(&["3e01c40a0000", STORE]), bindings(no), "popcnt"),
    ] {
        let e = lower(program, &b).unwrap_err();
        assert!(e.contains(want), "{want:?} in {e:?}");
    }
}
