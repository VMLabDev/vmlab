//! The harness of GZ28x and GZ28x2 (GD26 of "GX15 narrowed", asahi
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, MD18: GQ13 O1): the subgroup
//! registers and instructions of a vertex program, and of a fragment
//! program without an instruction of the quad, each with the thread alone
//! as its SIMD group, at lane 0.
//!
//! The corpus is `tests/corpus/vk_sg.jsonl`: the shaders of
//! `hv/scripts/agx-oracle/vk-sg/`, each made into a graphics pipeline on
//! Mesa's Vulkan driver for the AGX at the pin of GW2, on Mesa's drm-shim,
//! by `hv/scripts/agx-vk-oracle.sh` (`SHADERS=vk-sg`). A shader whose name
//! starts with `vs_` is a vertex shader. A fragment and a vertex program
//! for each row of the table of "GX15 narrowed": `elect` (register 58),
//! `count` (59), `sg_index` (52 and the masks Mesa makes from it),
//! `ballot` (`ballot`, `icmp_ballot`, `fcmp_ballot` and the votes),
//! `reduce` (`simd` without `prefix`), `scan` (with `prefix`) and
//! `shuffle` (`shuffle`, the first invocation, a broadcast); `vs_quad` has
//! the quad forms, which are the thread's own in a vertex program, and
//! `quad` is a fragment program with one, which stays refused by name.
//! `atomic_count` and `atomic_samples` are the two programs of GF47 in GLSL:
//! K2's atomic add of 1, and K1's add of the covered samples under "not a
//! helper", which Mesa leaves a `simd` reduction because its operand
//! differs by thread; `atomic_result` uses the atomic's result, which Mesa
//! rewrites with a ballot, the first invocation and an exclusive count.
//!
//! For each program: D, every instruction's line equals Mesa's; T, it
//! translates with no exchange, but for `quad`, which is refused at its
//! quad `shuffle` by name; E, the module, run by the executor, computes
//! what the GLSL means by a reference written here: the colour of a
//! fragment program at four pixels, the position of a vertex program at
//! four vertices, and the word the atomic programs add to, after one run at
//! each of the four pixels.

use std::cell::RefCell;
use std::path::Path;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, Env};
use vmlab_hv_agx::isa::Op;
use vmlab_hv_agx::program::{Program, from_parts};
use vmlab_hv_agx::translate::{Bindings, CfBinding, Stage, TABLE_SECOND, TABLE_TOP, translate};

/// The programs of the corpus at mesa-26.3.1 (fec8830e).
const PROGRAMS: usize = 19;

/// `st_tile r4_r5_r6_r7, 0, 255, 0, i32, xyzw` and `stop`: the epilog the
/// driver links behind a fragment program's main part, as in
/// `tests/vk_sample.rs`.
const EPILOG: [u8; 14] = [
    0x48, 0x0c, 0x00, 0x00, 0x09, 0x11, 0x00, 0x02, 0xf0, 0xfc, 0x00, 0x03, 0x88, 0x00,
];

/// The pixels a fragment program runs at, and the vertices a vertex
/// program runs at.
const PIXELS: [(u32, u32); 4] = [(0, 0), (5, 3), (31, 17), (40, 63)];
const VERTICES: [u32; 4] = [0, 1, 2, 3];

/// The GPU address of the descriptor set, the device addresses of the
/// address table of GD4, of its sixteen zero bytes and of the set's page, as
/// in `tests/vk_sample.rs`.
const SET: u64 = 0x0000_0012_3456_0000;
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE_PAGE: u64 = 0x5000_0000;
/// Binding 5 of `vk_sample.c`'s layout, the storage buffer, as the
/// programs' preambles load it (`du8, 272, lsl 2, i32`): its address, then
/// its size.
const SSBO: usize = 4352;
/// The buffer's words in the set's page, the counter first.
const BUFFER: usize = 0x3000;
/// The driver's root table in the set's page, which `du6` names: the
/// preambles read a 16-bit word at 400 (the API sample mask) and at 404
/// (whether the buffer is robust).
const ROOT: usize = 0x2000;
/// The bytes of the set's page that the runs use.
const PAGE_BYTES: usize = 0x3100;

fn corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vk_sg.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

fn is_vertex(p: &Value) -> bool {
    p["stage"] == "vertex"
}

/// The bytes of a part, from the bytes of each line of Mesa's disassembly.
fn code(disasm: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for line in disasm.lines() {
        let mut words = line.split_whitespace();
        let offset = words.next().unwrap().trim_end_matches(':');
        assert_eq!(
            usize::from_str_radix(offset, 16).unwrap(),
            out.len(),
            "{line}"
        );
        let hex = words.next().unwrap();
        for i in (0..hex.len()).step_by(2) {
            out.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
        }
    }
    out
}

/// The text of a line after its offset and bytes.
fn text(line: &str) -> String {
    let mut words = line.split_whitespace();
    words.next();
    words.next();
    words.collect::<Vec<_>>().join(" ")
}

/// The program: a vertex program as the driver printed it, a fragment
/// program's main part with [`EPILOG`] behind it.
fn program(p: &Value) -> Program {
    let mut main = code(p["main"].as_str().unwrap());
    if !is_vertex(p) {
        main.extend(EPILOG);
    }
    let pre = p["preamble"].as_str().map(code);
    from_parts(&main, pre.as_deref()).unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
}

fn bindings(p: &Value) -> Bindings {
    if is_vertex(p) {
        Bindings {
            uvs_outputs: 4,
            uvs_halves: None,
            ..Bindings::default()
        }
    } else {
        // The atomic programs interpolate one value at `cf0` that no
        // output takes: a binding of a user varying for it.
        Bindings {
            tile: vec![(0, 0)],
            samples: 1,
            varyings: vec![CfBinding {
                cf_base: 0,
                slot: 32,
                offset: 0,
                count: 1,
                smooth: true,
                perspective: false,
            }],
            ..Bindings::default()
        }
    }
}

/// The word at device address `a`: the address table that maps the page
/// of [`SET`], its zero bytes, and the page's bytes.
fn device_word(bytes: &[u8], a: u64) -> Option<u32> {
    let second = TABLE + 8 * TABLE_TOP;
    if (TABLE..TABLE + 8 * (TABLE_TOP + TABLE_SECOND)).contains(&a) {
        let i = (a - TABLE) / 8;
        let e = if i == SET >> 25 {
            second
        } else if i == TABLE_TOP + ((SET >> 14) & (TABLE_SECOND - 1)) {
            DEVICE_PAGE
        } else {
            0
        };
        return Some(if a.is_multiple_of(8) {
            e as u32
        } else {
            (e >> 32) as u32
        });
    }
    if (ZERO..ZERO + 16).contains(&a) {
        return Some(0);
    }
    let i = usize::try_from(a.checked_sub(DEVICE_PAGE)?).ok()?;
    let w = bytes.get(i..i + 4)?;
    Some(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

/// The set's page: the storage buffer's descriptor, the root table with
/// every sample of the API mask on and a robust buffer, and the counter 0.
fn page() -> Vec<u8> {
    let mut b = vec![0u8; PAGE_BYTES];
    let buffer = SET + BUFFER as u64;
    b[SSBO..SSBO + 8].copy_from_slice(&buffer.to_le_bytes());
    b[SSBO + 8..SSBO + 12].copy_from_slice(&256u32.to_le_bytes());
    b[ROOT + 400..ROOT + 402].copy_from_slice(&0xffu16.to_le_bytes());
    b[ROOT + 404..ROOT + 406].copy_from_slice(&1u16.to_le_bytes());
    b
}

/// The uniform words of a run, by 32-bit uniform register: the root table
/// in `du6`, the set in `du8`, and the float constants the driver put in
/// its word list, read from where each program uses them (the GLSL's
/// constants, in the order the compiler promoted them).
fn uniforms(name: &str) -> Vec<u32> {
    let mut u = vec![0u32; 24];
    let root = SET + ROOT as u64;
    u[6] = root as u32;
    u[7] = (root >> 32) as u32;
    u[8] = SET as u32;
    u[9] = (SET >> 32) as u32;
    let constants: &[f32] = match name {
        // u10 blue, u11 and u13 the straight `elect`'s two answers, u14
        // and u12 the branch's.
        "elect" => &[0.0, 1.0, 0.5, 0.25, 0.75],
        "count" => &[0.0],
        // u10 the w of an even vertex, u11 and u12 the z's two answers,
        // u13 and u14 the w's.
        "vs_elect" => &[1.0, 0.5, 0.25, 2.0, 4.0],
        _ => &[],
    };
    for (i, c) in constants.iter().enumerate() {
        u[10 + i] = c.to_bits();
    }
    // GZ28x2: the words of the other programs, read from the NIR constant
    // each promoted uniform replaced (`AGX_MESA_DEBUG=shaders`).
    let words: &[(usize, u32)] = match name {
        // The value of a true vote, 1.0.
        "ballot" | "vs_ballot" => &[(10, 1f32.to_bits())],
        // The mask of a whole subgroup, which the lowered reductions
        // compare a ballot of `true` with, and the mask without lane 0.
        "reduce" | "vs_sg_index" => &[(10, u32::MAX)],
        "vs_quad" => &[(10, u32::MAX), (11, 0xffff_fffe)],
        // The masks `gl_SubgroupLtMask` and `gl_SubgroupGtMask` shift.
        "sg_index" => &[(10, u32::MAX), (11, 0xffff_fffe)],
        // The identity of `smax`, which the GLSL compares with, and 1.0.
        "vs_scan" => &[(10, 0x8000_0000), (11, 1f32.to_bits())],
        // The colour's blue, and the mask the exclusive count shifts.
        "atomic_result" => &[(13, 0), (14, u32::MAX)],
        _ => &[],
    };
    for &(i, w) in words {
        u[i] = w;
    }
    u
}

/// What a fragment program's GLSL makes at (x, y): red, green, blue and,
/// for the programs of GZ28x2, alpha. Each subgroup is the thread alone
/// (GD26): a ballot is bit 0, a reduction the operand, an exclusive scan
/// the identity, a shuffle the operand.
fn colour(name: &str, x: u32, y: u32) -> Vec<f32> {
    let b = |c: bool| f32::from(u8::from(c));
    match name {
        // The thread is its group's only member, so it is elected,
        // straight and in the branch of odd x.
        "elect" => vec![1.0, if x & 1 == 1 { 0.75 } else { 0.0 }, 0.0],
        // One active thread.
        "count" => vec![0.25, (x as f32 + 0.5) / 64.0, 0.0],
        // Lane 0: the index, `1 << 0`, no lane below, and the lanes above
        // in the low 16 bits.
        "sg_index" => vec![0.0, 1.0, 0.0, 0xfffe as f32],
        // The integer ballot, the two votes, the float ballot.
        "ballot" => vec![b(x & 1 == 1), b(y & 1 == 1), b(x > 20), b(y > x)],
        "reduce" => vec![x as f32, y as f32, x as f32 + 0.5, (x * 3) as f32],
        // The identities of `iadd`, `umin` (its high half) and `fmul`; the
        // inclusive scan is the operand.
        "scan" => vec![0.0, y as f32, 65535.0, 1.0],
        "shuffle" => vec![
            (x * 2) as f32,
            (x + y) as f32,
            (y * 5) as f32,
            (x + 9) as f32,
        ],
        _ => panic!("no colour for {name}"),
    }
}

/// What a vertex program's GLSL makes at vertex `v`.
fn position(name: &str, v: u32) -> [f32; 4] {
    let (x, y) = ((v & 1) as f32 * 2.0 - 1.0, (v >> 1) as f32 * 2.0 - 1.0);
    let b = |c: bool| f32::from(u8::from(c));
    let i = v as i32;
    match name {
        "vs_elect" => [x, y, 0.5, if v & 1 == 1 { 2.0 } else { 1.0 }],
        "vs_count" => [x, y, 0.5, 1.0],
        // The index plus v, `1 << 0`, no lane below, and every lane from
        // the thread's in the low 16 bits.
        "vs_sg_index" => [v as f32, 1.0, 0.0, 65535.0],
        "vs_ballot" => [b(v & 1 == 1), b(v > 1), b(v == 2), b(v != 3)],
        "vs_reduce" => [
            (i + 5) as f32,
            (i - 2) as f32,
            v as f32 + 1.5,
            (v << 3) as f32,
        ],
        // The identities of `iadd` and of `smax` (compared with i32::MIN)
        // and of `fadd`; the inclusive `smax` is the operand.
        "vs_scan" => [0.0, (2 * i) as f32, 1.0, 0.0],
        "vs_shuffle" => [
            (2 * v) as f32,
            (v + 4) as f32,
            (5 * v) as f32,
            (v + 9) as f32,
        ],
        // The quad forms are the thread's own in a vertex program.
        "vs_quad" => [
            (2 * v) as f32,
            (v + 7) as f32,
            (v + 3) as f32,
            (v << 2) as f32,
        ],
        _ => panic!("no position for {name}"),
    }
}

fn none(_: u32, _: u32, _: u32, _: u32) -> [u32; 4] {
    [0; 4]
}

/// Run a fragment module at (x, y) over `bytes`, the set's page, which its
/// stores and atomics write.
fn run_fragment(spirv: &[u32], name: &str, bytes: &RefCell<Vec<u8>>, x: u32, y: u32) -> [u32; 4] {
    let words = uniforms(name);
    let memory = |a: u64| device_word(&bytes.borrow(), a);
    let store = |a: u64, v: u32| {
        let Some(i) = a
            .checked_sub(DEVICE_PAGE)
            .and_then(|i| usize::try_from(i).ok())
        else {
            return false;
        };
        match bytes.borrow_mut().get_mut(i..i + 4) {
            Some(w) => {
                w.copy_from_slice(&v.to_le_bytes());
                true
            }
            None => false,
        }
    };
    let env = Env {
        frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [x, y, 0],
        uniforms: &words,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        sample: &exec::no_samples,
        vertex: [0; 2],
        push: &[TABLE as u32, 0, ZERO as u32, 0],
        memory: &memory,
    };
    let e = exec::run_device(spirv, &env, &store).unwrap_or_else(|e| panic!("{name}: {e}"));
    e.outputs.get(&0).copied().unwrap_or([0; 4])
}

fn run_vertex(spirv: &[u32], name: &str, v: u32) -> [u32; 4] {
    let words = uniforms(name);
    let env = Env {
        frag_coord: [0.0; 4],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &words,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        sample: &exec::no_samples,
        vertex: [v, 0],
        push: &[TABLE as u32, 0, ZERO as u32, 0],
        memory: &exec::no_memory,
    };
    let e = exec::run(spirv, &env).unwrap_or_else(|e| panic!("{name}: {e}"));
    e.position.unwrap_or_else(|| panic!("{name}: no position"))
}

/// The special registers a part reads.
fn registers(prog: &Program) -> Vec<String> {
    prog.preamble
        .iter()
        .flatten()
        .chain(&prog.main)
        .filter(|i| i.op == Op::Mfsr)
        .map(|i| text(&i.disasm(i.offset)))
        .collect()
}

#[test]
fn the_subgroup_programs_of_a_draw_are_the_thread_alone() {
    let corpus = corpus();
    assert_eq!(corpus.len(), PROGRAMS, "the corpus of mesa-26.3.1");
    let mut points = 0;
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let prog = program(p);
        // D: every line is Mesa's.
        let ours: Vec<String> = prog
            .main
            .iter()
            .map(|i| text(&i.disasm(i.offset)))
            .collect();
        let theirs: Vec<String> = p["main"].as_str().unwrap().lines().map(text).collect();
        assert_eq!(ours[..theirs.len()], theirs[..], "{name}: D");
        let read = registers(&prog);
        let reads = |sr: &str| read.iter().any(|l| l.ends_with(sr));
        let stage = if is_vertex(p) {
            Stage::Vertex
        } else {
            Stage::Fragment
        };
        // T.
        let t = translate(&prog, stage, &bindings(p));
        if name == "quad" {
            // A fragment program with an instruction of the quad stays
            // refused at it by name (GX15, MD18: GQ13 O1).
            let Err(e) = t else {
                panic!("{name}: translated, not refused at its quad shuffle");
            };
            assert_eq!(e.op, "shuffle", "{name}: {e}");
            assert!(
                e.why.contains("quad") && e.why.contains("GX15"),
                "{name}: {e}"
            );
            points += 1;
            continue;
        }
        let t = t.unwrap_or_else(|e| panic!("{name}: T: {e}"));
        assert_eq!(t.interface.exchange_bytes, 0, "{name}: no exchange");
        // The register or instruction each program is about.
        let about = match name {
            "elect" | "vs_elect" | "atomic_samples" => reads("active_thread_index_in_simdgroup"),
            "count" | "vs_count" | "atomic_count" | "atomic_result" => {
                reads("total_active_threads_in_simdgroup")
            }
            "sg_index" | "vs_sg_index" => reads("thread_index_in_simdgroup"),
            "ballot" | "vs_ballot" => prog
                .main
                .iter()
                .any(|i| matches!(i.op, Op::IcmpBallot | Op::FcmpBallot)),
            "reduce" | "vs_reduce" | "scan" | "vs_scan" => {
                prog.main.iter().any(|i| i.op == Op::Simd)
            }
            "shuffle" | "vs_shuffle" => prog.main.iter().any(|i| i.op == Op::Shuffle),
            "vs_quad" => prog.main.iter().any(|i| i.op == Op::Quad),
            _ => panic!("{name}: not in the corpus's list"),
        };
        assert!(about, "{name}: {read:?}");
        // E.
        if is_vertex(p) {
            for v in VERTICES {
                let got = run_vertex(&t.spirv, name, v);
                let want = position(name, v).map(f32::to_bits);
                assert_eq!(got, want, "{name} at vertex {v}: E");
                points += 1;
            }
        } else if name.starts_with("atomic_") {
            // GF47: K2's form adds 1 and K1's the covered samples (1 at one
            // sample) at each pixel, as the GLSL does, whatever Mesa made of
            // the subgroup; the form that uses the result reads the counter
            // before its own add, one run after another.
            let bytes = RefCell::new(page());
            for (k, &(x, y)) in PIXELS.iter().enumerate() {
                let got = run_fragment(&t.spirv, name, &bytes, x, y);
                if name == "atomic_result" {
                    assert_eq!(got[0], (k as f32).to_bits(), "{name} at ({x}, {y}): E");
                }
                points += 1;
            }
            let counter = device_word(&bytes.borrow(), DEVICE_PAGE + BUFFER as u64);
            assert_eq!(counter, Some(PIXELS.len() as u32), "{name}: the counter");
        } else {
            let bytes = RefCell::new(page());
            for &(x, y) in &PIXELS {
                let got = run_fragment(&t.spirv, name, &bytes, x, y);
                let want: Vec<u32> = colour(name, x, y).iter().map(|c| c.to_bits()).collect();
                assert_eq!(got[..want.len()], want[..], "{name} at ({x}, {y}): E");
                points += 1;
            }
        }
    }
    println!("GZ28x2 E: {PROGRAMS} programs, {points} points checked");
    assert_eq!(points, 18 * 4 + 1);
}
