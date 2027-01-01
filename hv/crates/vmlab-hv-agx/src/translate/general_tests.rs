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
    let ours = lower(program, Stage::Fragment, b).unwrap_or_else(|e| panic!("{what}: {e}"));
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
        match lower(&program, Stage::Fragment, &b) {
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
        let g = lower(
            &program(&[code, STORE]),
            Stage::Fragment,
            &bindings(Computed::Refused),
        )
        .unwrap();
        assert_eq!(
            (g.records[WORDS] & 0xff, g.records[WORDS + 6]),
            (o::BITOP, op),
            "{code}"
        );
    }
}

#[test]
fn a_thread_has_the_bound_of_its_instructions() {
    let g = lower(
        &program(&[LOGIC[0].0, STORE]),
        Stage::Fragment,
        &bindings(Computed::Refused),
    )
    .unwrap();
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
        let g = lower(&program(&[SAMPLE, STORE]), Stage::Fragment, b).unwrap();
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
        let e = lower(program, Stage::Fragment, &b).unwrap_err();
        assert!(e.contains(want), "{want:?} in {e:?}");
    }
}

/// `iadd r0, u2.sx, u3.sx`, `mov u6, r0`, `fmul r0, ^r0, r8`, `mov u7l, r0l`.
const AHEAD: [&str; 4] = [
    "0e01846558000000",
    "c500c03d00803000",
    "9a81c0022900",
    "c500e03d00801000",
];

fn with_preamble(preamble: &[&str]) -> Program {
    let main = unhex(&[LOGIC[0].0, STORE].concat());
    let preamble = unhex(&[&preamble.concat(), "8800"].concat());
    from_parts(&main, Some(&preamble)).unwrap()
}

/// Card #3851: the host runs what of a preamble is exact, and the threads the
/// product, what brings its operand, and the store of it.
#[test]
fn the_host_runs_the_exact_part_of_a_preamble() {
    let program = with_preamble(&AHEAD);
    let g = lower(&program, Stage::Fragment, &bindings(Computed::Refused)).unwrap();
    let ops = |records: &[u32]| -> Vec<u32> {
        let all = records.as_chunks::<WORDS>().0.iter();
        all.map(|r| r[0] & 0xff).collect()
    };
    assert_eq!(ops(&g.preamble), [o::I32, o::COPY, o::END]);
    assert_eq!(ops(&g.records)[..4], [o::I32, o::FMUL, o::COPY, o::END]);
    // The threads have a copy of the word that they write, and of no other.
    assert_eq!((g.head[15], g.head[0]), (7, 8));

    let mut uniforms: Vec<u8> = (0..16u32).flat_map(|n| (n * 5).to_le_bytes()).collect();
    let before = uniforms.clone();
    run_preamble(&g.preamble, &mut uniforms, &mut |_| unreachable!()).unwrap();
    assert_eq!(uniforms[24..28], 25u32.to_le_bytes());
    assert_eq!(
        (&uniforms[..24], &uniforms[28..]),
        (&before[..24], &before[28..])
    );
}

/// The threads run all of it where the order of two accesses to a uniform would be
/// another one, and where the code is not straight.
#[test]
fn a_preamble_that_cannot_be_split_stays_with_the_threads() {
    let whole = |change: fn(&mut Vec<Instr>)| {
        let mut code = with_preamble(&AHEAD).preamble.unwrap();
        change(&mut code);
        ahead::split(&code).is_none()
    };
    assert!(!whole(|_| ()));
    // The host would write `u2` before the threads read it for the product.
    assert!(whole(|code| code[1].dests[0].value = 4));
    // Both write `u6l`.
    assert!(whole(|code| code[3].dests[0].value = 12));
    assert!(whole(|code| code[2].op = Op::JmpNone));
    assert!(whole(|code| drop(code.pop())));
}

/// Card #3851: each operation that the host runs for a preamble, with results
/// that are worked out by hand.
#[test]
fn the_host_runs_each_operation_of_a_preamble() {
    const A: u64 = 0x2_0000_1000;
    // Uniform words: 5, -16, a pattern, the address `A`, and two for the result.
    let words = [
        5,
        0xffff_fff0,
        0x1234_8765,
        A as u32,
        (A >> 32) as u32,
        0,
        0,
        0,
    ];
    let mut memory = |va: u64| match va.wrapping_sub(A) as i64 {
        -16 => 0xa7,
        0 => 0x4433_2211,
        4 => 0x8877_6655,
        8 => 0xccbb_aa99,
        _ => 0,
    };
    let end = [o::END, 0, 0, 0, 0, 0, 0, 0];
    let mut run = |record: [u32; WORDS]| -> Option<u64> {
        let mut uniforms: Vec<u8> = words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect();
        // `r0` to `r1` into the uniform words 6 and 7.
        let copy = [o::COPY, 12 | 3 << 16, 1 << 16, 0, 0, 0, 4, 0];
        let records = [record, copy, end].concat();
        run_preamble(&records, &mut uniforms, &mut memory)?;
        Some(u64::from_le_bytes(uniforms[24..32].try_into().unwrap()))
    };
    // A source is an immediate, or a uniform of 16, 32 or 64 bits by its half.
    const SX: u32 = 1 << 23;
    let (half, word, pair) = (
        |at: u32| at | 2 << 16,
        |n: u32| (2 * n) | 2 << 16 | 1 << 18,
        |n: u32| (2 * n) | 2 << 16 | 2 << 18,
    );
    let (r16, r32, r64) = (1 << 16, 1 << 16 | 1 << 18, 1 << 16 | 2 << 18);
    let (five, minus, bits, at) = (word(0), word(1), word(2), pair(3));
    let (one, two, three, four) = (1 << 28, 2 << 28, 3 << 28, 4 << 28);
    let all = u32::MAX;
    let less = 1 << 12;
    let not = 8 << 12;
    for (what, record, want) in [
        ("mov", [o::MOV | one, r32, 7, 0, 0, 0, 0, 0], 7),
        (
            "mov of a signed half",
            [o::MOV | one, r32, half(4) | SX, 0, 0, 0, 0, 0],
            0xffff_8765,
        ),
        (
            "ldimm",
            [o::LDIMM, r32, 0, 0, 0, 0, 0xdead_beef, 0],
            0xdead_beef,
        ),
        (
            "icsel, unsigned",
            [o::ICSEL | four | less, r32, five, minus, 1, 2, 0, 0],
            1,
        ),
        (
            "icsel, not less",
            [o::ICSEL | four | less | not, r32, five, minus, 1, 2, 0, 0],
            2,
        ),
        (
            "icsel, signed",
            [
                o::ICSEL | four | less,
                r32,
                five | SX,
                minus | SX,
                1,
                2,
                0,
                0,
            ],
            2,
        ),
        (
            "and",
            [o::BITOP | two, r32, bits, minus, 0, 0, 0, 0],
            0x1234_8760,
        ),
        ("and not", [o::BITOP | two, r32, bits, minus, 0, 0, 1, 0], 5),
        (
            "not and",
            [o::BITOP | two, r32, bits, minus, 0, 0, 2, 0],
            0xedcb_7890,
        ),
        (
            "or",
            [o::BITOP | two, r32, bits, minus, 0, 0, 3, 0],
            0xffff_fff5,
        ),
        (
            "xor",
            [o::BITOP | two, r32, bits, minus, 0, 0, 4, 0],
            0xedcb_7895,
        ),
        (
            "5 * 7 - (3 << 2)",
            [o::I32 | three | 2 << 16, r32, five, 7, 3, 0, 7, 0],
            23,
        ),
        (
            "A + (-16 << 1)",
            [o::I64 | 1 << 16, r64, at, 0, minus | SX, 0, 2, 0],
            A - 32,
        ),
        (
            "a product of 64 bits",
            [o::I64, r64, minus, minus, 0, 0, 1, 0],
            0xffff_ffe0_0000_0100,
        ),
        (
            "u32 to a float, to the nearest",
            [o::TOFLOAT | one, r32, minus, 0, 0, 0, 0, 0],
            0x4f80_0000,
        ),
        (
            "s32 to a float",
            [o::TOFLOAT | one, r32, minus, 0, 0, 0, 1, 0],
            0xc180_0000,
        ),
        (
            "u16 to a half",
            [o::TOFLOAT | one, r16, five, 0, 0, 0, 2, 0],
            0x4500,
        ),
        (
            "s16 to a float",
            [o::TOFLOAT | one, r32, bits, 0, 0, 0, 3, 0],
            u64::from((-30875f32).to_bits()),
        ),
        (
            "a field into another word",
            [o::BFEIL | three, r32, minus, bits, 4, 0, 0, 0xff],
            0xffff_ff76,
        ),
        (
            "shr by 32",
            [o::BFEIL | three, r32, 0, bits, 32, 0, 0, all],
            0,
        ),
        (
            "extr over two words",
            [o::EXTR | three, r32, bits, five, 16, 0, 0, all],
            0x5_1234,
        ),
        (
            "shl of a field",
            [o::SHL | three, r32, 0, bits, 8, 0, 0, 0xff],
            0x6500,
        ),
        (
            "shl by 40",
            [o::SHL | three, r32, 0, bits, 40, 0, 0, all],
            0,
        ),
        (
            "a load of two words",
            [
                o::LOAD | 2 << 12 | 2 << 16 | 3 << 20,
                r32,
                at,
                0,
                0,
                0,
                1,
                0,
            ],
            0xccbb_aa99_8877_6655,
        ),
        (
            "a load of the first and the third byte",
            [o::LOAD | 5 << 20, r16, at, 0, 0, 0, 0, 0],
            0x33_0011,
        ),
        (
            "a load over the end of a word",
            [o::LOAD | 1 << 12 | 1 << 20, r16, at, 0, 0, 0, 3, 0],
            0x5544,
        ),
        (
            "a load at a signed index",
            [o::LOAD | 1 << 20, r16, at, minus | SX, 0, 0, 0, 2],
            0xa7,
        ),
    ] {
        assert_eq!(run(record), Some(want), "{what}");
    }
    // What the threads keep, and a uniform that there is not.
    assert_eq!(run([o::FMUL | two, r32, five, five, 0, 0, 0, 0]), None);
    assert_eq!(run([o::MOV | one, r32, word(8), 0, 0, 0, 0, 0]), None);
    // Records without an end.
    assert_eq!(run_preamble(&[], &mut [], &mut |_| 0), None);
}
