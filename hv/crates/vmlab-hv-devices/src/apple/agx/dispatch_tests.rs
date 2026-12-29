//! G26 of card #2903 (GPU YC8; Q6 = O2 of the operator, card #2906): the
//! generic background program that Apple's driver gives the first pass of
//! a process is a dispatch over cases, 48,778 instructions to 0x4d12a, a
//! long run of branches with no `stop` within `MAX_CODE`. It is run for
//! one thread on the job's uniforms ([`super::eot::dispatch`]), and only
//! the case it reaches is translated.
//!
//! The program here is our own, in the same form, written from the table
//! of `vmlab_hv_agx::isa` with the encoder of `tilebuffer_tests` and
//! decoded and checked in the test; its case body is the clear of an RGBA8
//! target of Mesa's compiler (the corpus of GD5, as `fuzzing::CLEAR_CODE`),
//! moved off `r0l` and `r1`. Nothing is taken from a program of Apple's
//! (YS2). Each case `k`:
//!
//! ```text
//!  0: ldimm   r1, k
//!  6: if      ieq r1, u2l, nest 1
//! 12: jmp_none 50                ; past the body, to the pop_exec
//! 18: mov     r2, 0 .. mov r5, ..; the clear, from r2
//! 42: st_tile r2_r3_r4_r5, offset 0, u8norm
//! 50: pop_exec 1
//! ```
//!
//! and a `stop` after the last case: 56 bytes a case. Uniform half 4
//! (`u2l`) is the case the job asks for.

use std::collections::HashMap;

use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_agx::isa::{Kind, Op};
use vmlab_hv_agx::program::{Program, decode_run};
use vmlab_hv_agx::translate::{Bindings, Stage, translate};

use super::background::{self, MAX_CODE};
use super::eot::{self, Loads};
use super::fuzzing::{self, Scene};
use super::queue::Fragment;
use super::target::{self, Format, Layout, Target, Tilebuffer, View, usc};
use super::tilebuffer_tests::encode;
use super::uat::UserVm;

/// The bytes of one case.
const CASE: usize = 56;
/// The cases of the long program, and the one its job asks for: case
/// 1,250 starts at 70,000 bytes, past `MAX_CODE`; with every body and no
/// jump, the cases are 70,000 bytes too.
const CASES: u32 = 1400;
pub(super) const REACHED: u32 = 1250;

/// A 32-bit register `r<half / 2>` in the encoding `alu`: the hint "none"
/// (1) in bits 6 and 7, 32 bits in bit 9.
fn reg32(half: u64) -> u64 {
    half | 1 << 6 | 1 << 9
}

/// Mesa's clear of an RGBA8 target (`fuzzing::CLEAR_CODE` without its
/// `stop`), its four `mov`s and its `st_tile` moved from `r0` to `r2`: the
/// destination fields (bits 7 to 14, a half in units of 4) and the source
/// of `st_tile` (bits 9 to 14, a half) each four halves on.
fn body() -> Vec<u8> {
    let mut b = fuzzing::CLEAR_CODE[..32].to_vec();
    for m in 0..4 {
        b[m * 6 + 1] += 8;
    }
    b[25] |= 4 << 1;
    b
}

/// The dispatch of [`CASES`] cases and its `stop`.
pub(super) fn dispatch_code() -> Vec<u8> {
    dispatch_of(CASES, 1)
}

/// The same dispatch of `count` cases, each with its body `times` times.
pub(super) fn dispatch_of(count: u32, times: usize) -> Vec<u8> {
    let mut code = Vec::new();
    cases(&mut code, 4 | 1 << 8, count, times);
    code.extend([0x88, 0x00]);
    code
}

/// The cases, each comparing `r1` with the second source `with`, in the
/// encoding `alu`.
fn cases(code: &mut Vec<u8>, with: u64, count: u32, times: usize) {
    for k in 0..count {
        // ldimm32 r1, k: half 2, 32 bits.
        code.extend(encode(
            6,
            8,
            &[
                ("0:6 8", 0b1110_0010),
                ("7:14 -4:-3", 2 << 2 | 2),
                ("16:47", u64::from(k)),
            ],
        ));
        // if ieq (0) r1, u2l (a 16-bit uniform, half 4), nest 1.
        code.extend(encode(
            6,
            6,
            &[
                ("0:6", 0b101_0010),
                ("9:10", 0b00),
                ("11:12", 1),
                ("13:15 8", 0),
                ("16:25 -6:-5", reg32(2)),
                ("28:37 -8:-7", with),
            ],
        ));
        // jmp_none over the body, to the pop_exec.
        let body = body().repeat(times);
        code.extend(encode(
            6,
            6,
            &[("0:15", 0xc020), ("16:47", (6 + body.len()) as u64)],
        ));
        code.extend(body);
        // pop_exec 1.
        code.extend(encode(
            6,
            6,
            &[("0:6", 0b101_0010), ("9:10", 0b11), ("11:12", 1)],
        ));
    }
}

/// G1970 (card #3444, a made-up program): the driver of 27.3.1 writes the low
/// half of a register and masks the whole with a byte. The upper half that
/// nothing wrote does not count then, so the run knows the case. An `or` does
/// not hide that half, and the run goes both ways.
#[test]
fn a_mask_hides_the_half_that_nothing_wrote() {
    let run = |truth: u64| {
        // ldimm r7l, 0x1c8: half 14. Then r7 = r7 and 255 (or r7 or 255).
        let set = [("0:6 8", 0b0110_0010), ("7:14 -4:-3", 14 << 2)];
        let mut code = encode(4, 6, &set);
        code[2..4].copy_from_slice(&0x1c8u16.to_le_bytes());
        code.extend(encode(
            6,
            6,
            &[
                ("0:6", 0b0111_1110),
                ("7:14 -4:-3", 14 << 2 | 2),
                ("16:25 -6:-5", reg32(14)),
                ("26:27 38:39", truth),
                ("28:37 -8:-7", 0b1100_0011_1111),
            ],
        ));
        cases(&mut code, reg32(14), 300, 1);
        code.extend([0x88, 0x00]);
        let program = Program {
            preamble: None,
            main: decode_run(&code, "main").unwrap(),
        };
        assert!(matches!(program.main[1].op, Op::And | Op::Or));
        let (case, run) =
            eot::dispatch(&program, &HashMap::new(), Loads::Values, &mut nothing).unwrap();
        let stores = case.main.iter().filter(|i| i.op == Op::StTile).count();
        (stores, run.unknown.is_some())
    };
    assert_eq!(run(0b1000), (1, false));
    assert_eq!(run(0b1110), (300, true));
}

/// G2058 (card #3484, a made-up program): a long fragment shader of 27.3.1
/// writes its stack. The program given back keeps the writes, so it
/// translates. G2066: such a shader also reads the value of its dispatch from
/// the stack. The run knows it where it knew what was stored there. At another
/// place, which nothing wrote, it does not, and the dispatch goes both ways.
/// The offset is also in a register, r9 or r10: it is known in the first. In the
/// second it is not, so a store there could be anywhere.
#[test]
fn a_dispatch_passes_the_writes_of_the_stack() {
    // The fields of `vmlab_hv_agx`'s stack_tests: the offset in bytes, the
    // component x as i32, the 32-bit register at half `reg`.
    // An offset in a register is the register's half, with bit 24 clear.
    #[derive(Clone, Copy)]
    enum At {
        Byte(u64),
        Reg(u64),
    }
    let access = |op: u64, reg: u64, at: At| {
        let at = match at {
            At::Byte(at) => at << 20 | 1 << 24,
            At::Reg(half) => half << 20,
        };
        let raw = op | 2 << 8 | reg << 10 | at | 1 << 26;
        (raw | 0b11 << 46 | 1 << 49 | 1 << 52).to_le_bytes()
    };
    // stack_adjust 16 (in 32-bit words).
    let adjust = 0xb5u64 | 1 << 16 | 0b101 << 24 | 1 << 32 | 1 << 37 | 1 << 47;
    // ldimm32 of 32 bits into the register at `half`.
    let ldimm = |half: u64, value: u64| {
        encode(
            6,
            8,
            &[
                ("0:6 8", 0b1110_0010),
                ("7:14 -4:-3", half << 2 | 2),
                ("16:47", value),
            ],
        )
    };
    // r7 is 250 and r6 is 4. The stores put a register at a place, and the load
    // is into r8. The dispatch is on the register at half `with`.
    let run = |with: u64, stores: &[(u64, At)], from: At| {
        let mut code = adjust.to_le_bytes().to_vec();
        code.extend(ldimm(14, 250));
        code.extend(ldimm(12, 4));
        for (reg, at) in stores {
            code.extend(access(0xb5, *reg, *at));
        }
        code.extend(access(0x35, 16, from));
        cases(&mut code, reg32(with), 300, 1);
        code.extend([0x88, 0x00]);
        let program = Program {
            preamble: None,
            main: decode_run(&code, "main").unwrap(),
        };
        let (case, run) =
            eot::dispatch(&program, &HashMap::new(), Loads::Kept, &mut nothing).unwrap();
        let of = |op| case.main.iter().filter(|i| i.op == op).count();
        assert_eq!((of(Op::StackAdjust), of(Op::StackLoad)), (1, 1));
        assert_eq!(of(Op::StackStore), stores.len());
        translate(&case, Stage::Fragment, &bindings()).unwrap();
        (of(Op::StTile), run.unknown)
    };
    use At::{Byte, Reg};
    let known = |stores: &[(u64, At)], from| {
        assert_eq!(run(16, stores, from), (1, None));
    };
    assert_eq!(run(14, &[(14, Byte(4))], Byte(4)), (1, None));
    known(&[(14, Byte(4))], Byte(4));
    known(&[(14, Byte(4))], Reg(12));
    known(&[(14, Reg(12))], Byte(4));
    // Another place, one that no one knows, and a value that no one knows.
    for (stores, from, cause) in [
        (&[(14, Byte(4))][..], Byte(8), "from stack_load"),
        (&[(14, Byte(4))], Reg(10), "from stack_load"),
        (&[(14, Byte(4)), (14, Reg(10))], Byte(4), "from stack_store"),
        (&[(10, Byte(4))], Byte(4), "from register half 10"),
    ] {
        let (tiles, why) = run(16, stores, from);
        assert_eq!(tiles, 300);
        let why = why.unwrap();
        assert!(why.contains(cause), "{why}");
    }
}

fn decoded() -> Program {
    Program {
        preamble: None,
        main: decode_run(&dispatch_code(), "main").unwrap(),
    }
}

fn asking(case: u32) -> HashMap<u16, u16> {
    HashMap::from([(4, case as u16), (5, 0)])
}

fn nothing(va: u64, _: &mut [u8]) -> Result<(), String> {
    Err(format!("nothing maps {va:#x}"))
}

fn bindings() -> Bindings {
    Bindings {
        tile: vec![(0, 0)],
        samples: 1,
        ..Bindings::default()
    }
}

/// The program decodes as written: a case of the form above, the reached
/// one past 64 KiB, the whole past `MAX_CODE`.
#[test]
fn the_dispatch_of_our_own_decodes_as_written() {
    let p = decoded();
    let ops: Vec<(usize, Op)> = p.main[..9].iter().map(|i| (i.offset, i.op)).collect();
    assert_eq!(
        ops,
        [
            (0, Op::Ldimm32),
            (6, Op::IfIcmp),
            (12, Op::JmpNone),
            (18, Op::Mov),
            (24, Op::Mov),
            (30, Op::Mov),
            (36, Op::Mov),
            (42, Op::StTile),
            (50, Op::PopExec)
        ]
    );
    let dests: Vec<i64> = p.main[3..7].iter().map(|i| i.dests[0].value).collect();
    assert_eq!(dests, [4, 6, 8, 10]);
    assert_eq!(p.main[7].srcs[0].value, 4);
    assert_eq!(p.main[7].immediate("offset"), Some(0));
    assert_eq!(p.main[2].immediate("offset"), Some(38));
    let iff = &p.main[1];
    assert_eq!((iff.srcs[0].value, iff.srcs[1].value), (2, 4));
    assert_eq!(p.main.len(), CASES as usize * 9 + 1);
    let end = p.main.last().map(|i| i.offset + i.len()).unwrap();
    assert_eq!(end, CASES as usize * CASE + 2);
    assert!(end > MAX_CODE);
    let reached = &p.main[REACHED as usize * 9 + 7];
    assert_eq!(reached.op, Op::StTile);
    assert!(reached.offset > 0x10000, "{:#x}", reached.offset);
}

/// Run for one thread on the uniforms of a job that asks for case 1,250,
/// the dispatch gives back that case's body and no other: every other jump
/// over a body is taken where no thread is active, and the run does not
/// pass the body it skips. What is given back has no jump, is laid out
/// under 64 KiB, and translates.
#[test]
fn the_dispatch_keeps_only_the_case_it_reaches() {
    let p = decoded();
    let (case, run) = eot::dispatch(&p, &asking(REACHED), Loads::Values, &mut nothing).unwrap();
    assert_eq!(run.unknown, None);
    assert_eq!(run.read, p.main.len());
    // Each case's ldimm, if and pop_exec; the reached one's body; the stop.
    assert_eq!(case.main.len(), CASES as usize * 3 + 5 + 1);
    assert_eq!(run.kept, case.main.len());
    let ops = |op: Op| case.main.iter().filter(|i| i.op == op).count();
    assert_eq!(ops(Op::StTile), 1);
    assert_eq!(ops(Op::JmpNone), 0);
    assert_eq!(ops(Op::Mov), 4);
    assert_eq!(ops(Op::IfIcmp), CASES as usize);
    let s = case.main.iter().position(|i| i.op == Op::StTile).unwrap();
    // The ldimm before its `if` is the case asked for; its pop_exec follows.
    assert_eq!(case.main[s - 6].immediate("imm"), Some(u64::from(REACHED)));
    assert_eq!(case.main[s + 1].op, Op::PopExec);
    // No gap: each offset follows the last.
    let mut at = 0;
    for i in &case.main {
        assert_eq!(i.offset, at);
        at += i.len();
    }
    assert_eq!(run.kept_bytes, at);
    assert!(at < MAX_CODE, "{at:#x}");
    assert_eq!(case.main.last().unwrap().op, Op::Stop);
    let t = translate(&case, Stage::Fragment, &bindings()).unwrap();
    let outputs: Vec<u32> = t.interface.outputs.iter().map(|o| o.rt).collect();
    assert_eq!(outputs, [0]);

    // A job that asks for no case keeps no body.
    let (none, _) = eot::dispatch(&p, &asking(CASES + 5), Loads::Values, &mut nothing).unwrap();
    assert!(none.main.iter().all(|i| i.op != Op::StTile));
}

/// A case the run cannot know (the uniform half no word fills) may be any:
/// every branch is kept both ways, every body with it, and the run names
/// the first condition it could not know.
#[test]
fn a_dispatch_on_a_value_the_run_cannot_know_keeps_every_case() {
    let p = decoded();
    let (case, run) = eot::dispatch(&p, &HashMap::new(), Loads::Values, &mut nothing).unwrap();
    let why = run.unknown.unwrap();
    assert!(
        why.starts_with("the main at +0x6: if_icmp: a condition on a value"),
        "{why}"
    );
    assert!(why.contains("uniform half 4"), "{why}");
    // Every instruction but the jumps.
    assert_eq!(case.main.len(), p.main.len() - CASES as usize);
    assert!(run.kept_bytes > MAX_CODE, "{:#x}", run.kept_bytes);
}

// ---------------------------------------------------------------------
// The device's reading: `background::background` over a job's memory.

/// The user context's layout: the USC words, the uniform, the code.
const WORDS: u64 = fuzzing::UVA;
const UNIFORM: u64 = fuzzing::UVA + 0x100;
const CODE: u64 = fuzzing::UVA + 0x200;

/// A job whose background program is `code`, asking for `case`, whose USC
/// words name texture slot 5, which is no render target's load (G26b);
/// with no case, no uniform word fills the half it is asked by.
fn job(code: &[u8], case: Option<u32>) -> (UserVm, Fragment, Vec<Target>, Tilebuffer) {
    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let mut words = Vec::new();
    if case.is_some() {
        words.extend(target::encode_uniform_word(4, 2, UNIFORM));
    }
    words.extend(target::encode_texture_word(5, 1, UNIFORM));
    words.extend([usc::SHADER, 0]);
    words.extend(((CODE - fuzzing::UVA) as u32).to_le_bytes());
    words.extend([usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(WORDS, &words);
    write(UNIFORM, &(case.unwrap_or(0) as u16).to_le_bytes());
    write(UNIFORM + 2, &[0, 0]);
    write(CODE, code);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let fragment = Fragment {
        width: 8,
        height: 8,
        usc_base: fuzzing::UVA,
        eot_usc: 0,
        bg_usc: (WORDS - fuzzing::UVA) as u32 | 4,
        zs: Default::default(),
        sampler_heap: 0,
        sampler_count: 0,
        multisamplectl: 0,
        oclqry_base: 0,
        tile_size: None,
        samples: 1,
    };
    let targets = vec![Target {
        index: 0,
        format: Format::Rgba8Unorm,
        layout: Layout::GpuTiled,
        width: 8,
        height: 8,
        address: fuzzing::UVA + 0x1_c000,
        view: View::PLAIN,
    }];
    let tile = Tilebuffer {
        offsets: vec![(0, 0)],
        samples: 1,
        layered: false,
        dropped: Vec::new(),
    };
    (users, fragment, targets, tile)
}

/// G26 and G26b in the device: the background program past `MAX_CODE` is
/// read past it, run as a dispatch on the job's uniform, and the case it
/// reaches is the program translated; the texture slot that only the USC
/// words name, and that the case does not sample, is not bound. A program
/// within `MAX_CODE` is read as before, and the same slot is refused.
#[test]
fn the_background_program_past_max_code_is_the_case_its_dispatch_reaches() {
    let (mut users, fragment, targets, tile) = job(&dispatch_code(), Some(REACHED));
    let list = background::usc(
        &mut users,
        fuzzing::VM_SLOT,
        target::usc_words(fragment.usc_base, fragment.bg_usc),
        "the background program",
    )
    .unwrap();
    let short = background::program(
        &mut users,
        fuzzing::VM_SLOT,
        fragment.usc_base,
        &list,
        "the background program",
    )
    .unwrap_err();
    assert!(
        short.contains("the code ends inside an instruction") || short.contains("no stop"),
        "{short}"
    );
    let bg = background::background(
        &mut users,
        fuzzing::VM_SLOT,
        &fragment,
        &targets,
        &tile,
        &mut Default::default(),
    )
    .unwrap();
    assert_eq!(bg.outputs, [0]);
    assert!(bg.textures.is_empty(), "{:?}", bg.textures);

    // Our clear alone, short: the slot is refused as before.
    let mut clear = body();
    clear.extend([0x88, 0x00]);
    let (mut users, fragment, targets, tile) = job(&clear, Some(REACHED));
    let e = background::background(
        &mut users,
        fuzzing::VM_SLOT,
        &fragment,
        &targets,
        &tile,
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(
        e.contains("texture slot 5 is not the load of a stored render target"),
        "{e}"
    );

    // A job with no uniform word: the case is one the run cannot know,
    // every body is kept, past `MAX_CODE`, and refused by name.
    let (mut users, fragment, targets, tile) = job(&dispatch_code(), None);
    let e = background::background(
        &mut users,
        fuzzing::VM_SLOT,
        &fragment,
        &targets,
        &tile,
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(
        e.contains("run as a dispatch, the case it reaches is"),
        "{e}"
    );
    assert!(e.contains("both ways"), "{e}");
}

/// Run m1 of card #2906: the generic background program's preamble stores
/// uniforms, which the run of the dispatch refused as a write of something
/// other than registers. The preamble's `uniform_store` is computed, and
/// the main part's dispatch reads the case it stored. Our own preamble:
/// `ldimm r1, 1250`, `uniform_store u2, r1` (the 8-byte `mov u9, r0` of
/// Mesa's scaled vertex shader in `vmlab-hv-agx`'s `vertex_tests`, its
/// destination moved to uniform half 4 and its source to half 2), `stop`.
#[test]
fn a_dispatch_reads_the_case_its_preamble_stores() {
    let mut pre = encode(
        6,
        8,
        &[
            ("0:6 8", 0b1110_0010),
            ("7:14 -4:-3", 2 << 2 | 2),
            ("16:47", u64::from(REACHED)),
        ],
    );
    pre.extend([0xc5, 0x08, 0x40, 0x3d, 0x00, 0x80, 0x30, 0x00]);
    pre.extend([0x88, 0x00]);
    let preamble = decode_run(&pre, "preamble").unwrap();
    let store = &preamble[1];
    assert_eq!(store.op, Op::UniformStore);
    assert_eq!(
        (store.dests[0].value, store.dests[0].size),
        (4, 32),
        "{store:?}"
    );
    assert_eq!((store.srcs[0].value, store.srcs[0].size), (2, 32));
    let p = Program {
        preamble: Some(preamble),
        main: decoded().main,
    };
    let (case, run) = eot::dispatch(&p, &HashMap::new(), Loads::Values, &mut nothing).unwrap();
    assert_eq!(run.unknown, None);
    assert_eq!(case.preamble.as_ref().map(Vec::len), Some(3));
    let s = case.main.iter().position(|i| i.op == Op::StTile).unwrap();
    assert_eq!(case.main[s - 6].immediate("imm"), Some(u64::from(REACHED)));
    assert_eq!(case.main.iter().filter(|i| i.op == Op::StTile).count(), 1);
}

/// Run m2 of card #2906: the generic background program's first condition
/// reads a uniform half the run does not know, and the refusal named it as
/// one no uniform word fills. A half the preamble stored from a register
/// the run does not know is named by that store and where the register's
/// value came from: our preamble of
/// [`a_dispatch_reads_the_case_its_preamble_stores`] with no `ldimm`.
#[test]
fn a_uniform_the_preamble_stored_unknown_is_named_by_its_store() {
    let mut pre = vec![0xc5, 0x08, 0x40, 0x3d, 0x00, 0x80, 0x30, 0x00];
    pre.extend([0x88, 0x00]);
    let p = Program {
        preamble: Some(decode_run(&pre, "preamble").unwrap()),
        main: decoded().main,
    };
    let (_, run) = eot::dispatch(&p, &HashMap::new(), Loads::Values, &mut nothing).unwrap();
    let why = run.unknown.unwrap();
    assert!(
        why.contains(
            "uniform half 4, stored by the preamble at +0x0 from register half 2, which nothing of the part wrote"
        ),
        "{why}"
    );
}

/// Run m3 of card #2906: the generic background program's preamble, which
/// has no control flow, loads and moves into `r0` as into any register,
/// and the run of the dispatch took that as the thread made inactive: it
/// passed the preamble's `uniform_store`s and the dispatch read uniforms it
/// did not know. The execution flag is recomputed only by a control flow
/// instruction (`translate/flow.rs`): a write of `r0l` changes the counter
/// alone. Our preamble of [`a_dispatch_reads_the_case_its_preamble_stores`]
/// with `ldimm r0, 7` before its `stop`, and its `ldimm` into `r0`.
#[test]
fn a_write_of_r0_in_a_part_with_no_control_flow_leaves_the_thread_active() {
    let ldimm = |half: u64, value: u64| {
        encode(
            6,
            8,
            &[
                ("0:6 8", 0b1110_0010),
                ("7:14 -4:-3", half << 2 | 2),
                ("16:47", value),
            ],
        )
    };
    let mut pre = ldimm(0, 7);
    pre.extend(ldimm(2, u64::from(REACHED)));
    pre.extend([0xc5, 0x08, 0x40, 0x3d, 0x00, 0x80, 0x30, 0x00]);
    pre.extend(ldimm(0, 9));
    pre.extend([0x88, 0x00]);
    let preamble = decode_run(&pre, "preamble").unwrap();
    assert_eq!(preamble[0].dests[0].value, 0);
    let p = Program {
        preamble: Some(preamble),
        main: decoded().main,
    };
    let (case, run) = eot::dispatch(&p, &HashMap::new(), Loads::Values, &mut nothing).unwrap();
    assert_eq!(run.unknown, None);
    assert_eq!(case.preamble.as_ref().map(Vec::len), Some(5));
    let s = case.main.iter().position(|i| i.op == Op::StTile).unwrap();
    assert_eq!(case.main[s - 6].immediate("imm"), Some(u64::from(REACHED)));
}

/// Run m4 of card #2906: the case the generic background program's
/// dispatch reaches keeps the `load`s the dispatch decided on, which the
/// translation of a background program refuses (it reads guest memory by
/// address), and samples a texture whose slot a register holds (`smpf`: a
/// texture in a register). A `load` whose values the run knew becomes
/// `ldimm`s of them, and the sample takes the slot its register held. Our
/// own program: the case and a texture slot loaded from a table at the
/// address in uniform halves 0 to 3 (the `load` of
/// `tilebuffer_tests::generic_eot`), a sample through the slot in `r3l`
/// (the `smpf` of `bg_kill_tests`, its destination moved to `r6` and its
/// texture to register half 18), then the cases of [`dispatch_code`]
/// comparing with `r8`, which no case body writes.
///
/// ```text
///  0: ldimm   r1, 0
///  6: load    r8_r9, u0_u1, r1, i32, xy, lsl 1   ; the case, the slot
/// 14: smpf    r6, r9l, ss0, ^r0, 0, 2d
/// 26: the cases, `if ieq r1, r8`
/// ```
#[test]
fn the_reached_case_takes_the_values_its_loads_and_texture_register_held() {
    const AT: u64 = 0x1_2345_6700;
    let table: Vec<u8> = [REACHED, 3].iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut memory = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        let at = va
            .checked_sub(AT)
            .map(|a| a as usize)
            .filter(|a| a + buf.len() <= table.len())
            .ok_or_else(|| format!("nothing maps {va:#x}"))?;
        buf.copy_from_slice(&table[at..at + buf.len()]);
        Ok(())
    };
    let mut code = encode(
        6,
        8,
        &[
            ("0:6 8", 0b1110_0010),
            ("7:14 -4:-3", 2 << 2 | 2),
            ("16:47", 0),
        ],
    );
    code.extend(encode(
        8,
        8,
        &[
            ("0:6", 0b000_0101),
            ("26 46", 0b11),
            ("10:15 40:41 49 52:55", 16 | 1 << 8 | 0b0011 << 9),
            ("16:19 36:39 27", 1 << 8),
            ("20:23 32:35 56:63 24 25", 2 | 1 << 17),
            ("42:43", 1),
            ("7:9 48", 2),
            ("47", 1),
        ],
    ));
    code.extend([
        0x31,
        0x81 | 12 << 1,
        0x40,
        0x00,
        18 | 0x40,
        0x62,
        0x01,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
    ]);
    cases(&mut code, reg32(16), CASES, 1);
    code.extend([0x88, 0x00]);
    let p = Program {
        preamble: None,
        main: decode_run(&code, "main").unwrap(),
    };
    let ops: Vec<Op> = p.main[..4].iter().map(|i| i.op).collect();
    assert_eq!(ops, [Op::Ldimm32, Op::Load, Op::Smpf, Op::Ldimm32]);
    let smpf = &p.main[2];
    assert_eq!((smpf.srcs[1].kind, smpf.srcs[1].value), (Kind::Reg, 18));
    assert_eq!((smpf.dests[0].value, smpf.dests[0].kind), (12, Kind::Reg));
    let uniforms: HashMap<u16, u16> = (0..4).map(|k| (k, (AT >> (16 * k)) as u16)).collect();
    let (case, run) = eot::dispatch(&p, &uniforms, Loads::Values, &mut memory).unwrap();
    assert_eq!(
        (run.unknown, run.loads_known, run.textures_known),
        (None, 1, 1)
    );
    // Card #3698: with what the run read it gives the same case, and no other
    // read is taken for one of these.
    let mut reads = Vec::new();
    let mut noted = |va: u64, buf: &mut [u8]| {
        memory(va, buf)?;
        reads.push((va, buf.to_vec()));
        Ok(())
    };
    eot::dispatch(&p, &uniforms, Loads::Values, &mut noted).unwrap();
    assert!(!reads.is_empty());
    let mut reached = super::prepared::Reached {
        uniforms: uniforms.clone(),
        loads: Loads::Values,
        reads,
    };
    assert_eq!(reached.case(&p).unwrap(), case);
    reached.reads.push((0, vec![0]));
    assert!(reached.case(&p).is_err());
    reached.reads.pop();
    reached.reads[0].0 += 4;
    assert!(reached.case(&p).is_err());
    reached.reads.clear();
    assert!(reached.case(&p).is_err());
    assert!(case.main.iter().all(|i| i.op != Op::Load));
    let imms: Vec<(i64, Option<u64>)> = case.main[1..5]
        .iter()
        .map(|i| {
            assert_eq!(i.op, Op::Ldimm16);
            (i.dests[0].value, i.immediate("imm"))
        })
        .collect();
    assert_eq!(
        imms,
        [
            (16, Some(u64::from(REACHED))),
            (17, Some(0)),
            (18, Some(3)),
            (19, Some(0))
        ]
    );
    let smpf = &case.main[5];
    assert_eq!(smpf.op, Op::Smpf);
    assert_eq!((smpf.srcs[1].kind, smpf.srcs[1].value), (Kind::Ts, 3));
    let s = case.main.iter().position(|i| i.op == Op::StTile).unwrap();
    assert_eq!(case.main[s - 6].immediate("imm"), Some(u64::from(REACHED)));
    let bindings = Bindings {
        textures: vec![(3, vmlab_hv_agx::translate::Class::Float)],
        ..bindings()
    };
    let t = translate(&case, Stage::Fragment, &bindings).unwrap();
    assert_eq!(t.interface.push_bytes, 0);
    let slots: Vec<u32> = t.interface.textures.iter().map(|i| i.slot).collect();
    assert_eq!(slots, [3]);
}

/// Run m6 of card #2906: the generic background program is one loop, and
/// the loads in its body give a value a pass: a `load` cannot be one
/// value for every pass. The run's passes follow one another in what it
/// gives back (the loop unrolled), each `load` as the values of its pass
/// and each sample with the slot of its pass. Our own loop, in the form of
/// `tilebuffer_tests::generic_eot` (its `ldimm`, `load`, `iadd`, `while`,
/// `jmp_any` and `pop_exec`), a sample in place of its store:
///
/// ```text
///  0: ldimm   r1, 0
///  6: load    r8_r9, u0_u1, r1, i32, xy, lsl 1   ; the slot of the pass
/// 14: smpf    r6, r8l, ss0, ^r0, 0, 2d
/// 26: iadd    r1, r1, 1
/// 34: while   ult r1, u2l, nest 1
/// 40: jmp_any 6
/// 46: pop_exec 1
/// 52: stop
/// ```
#[test]
fn a_loop_of_the_dispatch_is_given_back_a_pass_at_a_time() {
    const AT: u64 = 0x1_2345_6700;
    let table: Vec<u8> = [2u32, 0, 5, 0]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let mut memory = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        let at = va
            .checked_sub(AT)
            .map(|a| a as usize)
            .filter(|a| a + buf.len() <= table.len())
            .ok_or_else(|| format!("nothing maps {va:#x}"))?;
        buf.copy_from_slice(&table[at..at + buf.len()]);
        Ok(())
    };
    let mut code = encode(
        6,
        8,
        &[
            ("0:6 8", 0b1110_0010),
            ("7:14 -4:-3", 2 << 2 | 2),
            ("16:47", 0),
        ],
    );
    code.extend(encode(
        8,
        8,
        &[
            ("0:6", 0b000_0101),
            ("26 46", 0b11),
            ("10:15 40:41 49 52:55", 16 | 1 << 8 | 0b0011 << 9),
            ("16:19 36:39 27", 1 << 8),
            ("20:23 32:35 56:63 24 25", 2 | 1 << 17),
            ("42:43", 1),
            ("7:9 48", 2),
            ("47", 1),
        ],
    ));
    code.extend([
        0x31,
        0x81 | 12 << 1,
        0x40,
        0x00,
        16 | 0x40,
        0x62,
        0x01,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
    ]);
    code.extend(encode(
        8,
        8,
        &[
            ("0:5 15", 0b000_1110),
            ("7:14 44:45", 1 << 3 | 0b01 << 1),
            ("16:26 42:43", reg32(2)),
            ("28:38 40:41", 1),
        ],
    ));
    code.extend(encode(
        6,
        6,
        &[
            ("0:6", 0b101_0010),
            ("9:10", 0b10),
            ("11:12", 1),
            ("13:15 8", 1),
            ("16:25 -6:-5", reg32(2)),
            ("28:37 -8:-7", 4 | 1 << 8),
        ],
    ));
    code.extend(encode(
        6,
        6,
        &[("0:15", 0xc000), ("16:47", (-34i32) as u32 as u64)],
    ));
    code.extend(encode(
        6,
        6,
        &[("0:6", 0b101_0010), ("9:10", 0b11), ("11:12", 1)],
    ));
    code.extend([0x88, 0x00]);
    let p = Program {
        preamble: None,
        main: decode_run(&code, "main").unwrap(),
    };
    let ops: Vec<(usize, Op)> = p.main.iter().map(|i| (i.offset, i.op)).collect();
    assert_eq!(
        ops,
        [
            (0, Op::Ldimm32),
            (6, Op::Load),
            (14, Op::Smpf),
            (26, Op::Iadd),
            (34, Op::WhileIcmp),
            (40, Op::JmpAny),
            (46, Op::PopExec),
            (52, Op::Stop)
        ]
    );
    let mut uniforms: HashMap<u16, u16> = (0..4).map(|k| (k, (AT >> (16 * k)) as u16)).collect();
    uniforms.insert(4, 2);
    let (pass, run) = eot::dispatch(&p, &uniforms, Loads::Values, &mut memory).unwrap();
    assert_eq!(
        (run.unknown, run.loads_known, run.textures_known),
        (None, 2, 2)
    );
    let ops: Vec<Op> = pass.main.iter().map(|i| i.op).collect();
    let one = [
        Op::Ldimm16,
        Op::Ldimm16,
        Op::Ldimm16,
        Op::Ldimm16,
        Op::Smpf,
        Op::Iadd,
        Op::WhileIcmp,
    ];
    let mut want = vec![Op::Ldimm32];
    want.extend(one);
    want.extend(one);
    want.extend([Op::PopExec, Op::Stop]);
    assert_eq!(ops, want);
    let slots: Vec<(Kind, i64)> = pass
        .main
        .iter()
        .filter(|i| i.op == Op::Smpf)
        .map(|i| (i.srcs[1].kind, i.srcs[1].value))
        .collect();
    assert_eq!(slots, [(Kind::Ts, 2), (Kind::Ts, 5)]);
    let bindings = Bindings {
        textures: vec![
            (2, vmlab_hv_agx::translate::Class::Float),
            (5, vmlab_hv_agx::translate::Class::Float),
        ],
        ..bindings()
    };
    let t = translate(&pass, Stage::Fragment, &bindings).unwrap();
    assert_eq!(t.interface.push_bytes, 0);
    let mut slots: Vec<u32> = t.interface.textures.iter().map(|i| i.slot).collect();
    slots.sort_unstable();
    assert_eq!(slots, [2, 5]);
}

/// G473 (card #3028): the clear of [`body`] stored where a register says.
/// Bit 23 of its `st_tile` is set (byte 2, bit 7), and the samples field
/// (bits 42 to 47 and 56 to 57) names half 12 of `words` in turn: the mask of
/// the samples in the low byte, the tile offset in the high one.
fn placed(words: &[Option<u16>]) -> Vec<u8> {
    let mut code = Vec::new();
    for word in words {
        if let Some(word) = word {
            // ldimm r6l, word.
            let [lo, hi] = word.to_le_bytes();
            let mut set = encode(4, 6, &[("0:6 8", 0b0110_0010), ("7:14 -4:-3", 12 << 2)]);
            set[2..4].copy_from_slice(&[lo, hi]);
            code.extend(set);
        }
        let st = code.len() + 24;
        code.extend(body());
        code[st + 2] |= 0x80;
        code[st + 5] = (code[st + 5] & 0x03) | (12 & 0x3f) << 2;
        code[st + 7] &= !0x03;
    }
    code.extend([0x88, 0x00]);
    code
}

/// The samples and the tile offset of each `st_tile` of `code` as the run
/// of the background program gives it.
fn placed_stores(code: &[u8]) -> Result<Vec<(i64, u64)>, String> {
    let program = Program {
        preamble: None,
        main: decode_run(code, "main").unwrap(),
    };
    let (case, _) = eot::dispatch(&program, &HashMap::new(), Loads::Values, &mut nothing)?;
    let stores = case.main.iter().filter(|i| i.op == Op::StTile);
    Ok(stores
        .map(|i| (i.srcs[2].value, i.immediate("offset").unwrap()))
        .collect())
}

/// G473: a store with bit 23 goes to the samples and the tile offset that
/// its register holds: the second target of a pass, and the samples of a
/// pixel one after the other. With a register the run does not know it is
/// refused by name.
#[test]
fn a_tile_store_with_bit_23_goes_where_its_register_says() {
    let code = placed(&[Some(0x00ff), Some(0x04ff), Some(0x0802)]);
    assert_eq!(placed_stores(&code), Ok(vec![(0xff, 0), (0xff, 4), (2, 8)]));
    let why = placed_stores(&placed(&[None])).unwrap_err();
    assert!(why.contains("(G473)"), "{why}");
}

/// G473: a background program of two targets with such stores clears both,
/// though each of its `st_tile`s names tile offset 0, and one whose store
/// goes to an offset past them is not taken for the first.
#[test]
fn a_background_program_places_the_stores_of_two_targets_by_a_register() {
    let run = |words: &[Option<u16>]| {
        let (mut users, fragment, mut targets, mut tile) = job(&placed(words), Some(0));
        targets.push(Target {
            index: 1,
            ..targets[0]
        });
        tile.offsets = vec![(0, 0), (4, 1)];
        background::background(
            &mut users,
            fuzzing::VM_SLOT,
            &fragment,
            &targets,
            &tile,
            &mut Default::default(),
        )
        .map(|b| b.outputs)
    };
    assert_eq!(run(&[Some(0x00ff), Some(0x04ff)]), Ok(vec![0, 1]));
    assert_eq!(run(&[Some(0x04ff)]), Ok(vec![1]));
}

/// G45 of card #2932: the case the generic background program reaches
/// stores the clear of a target of 16-bit floats as raw `i16`, which the
/// model refused as an integer output of a float target. It is taken for a
/// target of 16-bit floats alone, and stays refused by name for any other
/// float or normalised target, and in any other raw format. Our own clear
/// ([`body`]) in the reached case, the format of its `st_tile` (bits 24 to
/// 27) made `i16` and its source (bit 8) made 16-bit registers.
#[test]
fn a_raw_i16_clear_is_taken_for_a_target_of_half_floats_alone() {
    let run = |isa_format: u8, format: Format| {
        let mut code = dispatch_code();
        let st = REACHED as usize * CASE + 18 + 24;
        assert_eq!(code[st..st + 8], body()[24..]);
        code[st + 1] &= !1;
        code[st + 3] = (code[st + 3] & 0xf0) | isa_format;
        let (mut users, fragment, mut targets, tile) = job(&code, Some(REACHED));
        targets[0].format = format;
        background::background(
            &mut users,
            fuzzing::VM_SLOT,
            &fragment,
            &targets,
            &tile,
            &mut Default::default(),
        )
    };
    let (i8_, i16_) = (0, 1);
    use target::values::{FLOAT, R16, R16G16, R16G16B16A16, UNORM};
    for channels in [R16, R16G16, R16G16B16A16] {
        let bg = run(i16_, Format::of(channels, FLOAT, false, false)).unwrap();
        assert_eq!(bg.outputs, [0], "{channels:#x}");
    }
    // G2060 (card #3484), mark TR: the tile of two planes of one size too.
    let bg = run(i16_, Format::Planes444).unwrap();
    assert_eq!(bg.outputs, [0]);
    for (isa_format, format) in [
        (i16_, Format::Rgba8Unorm),
        (i16_, Format::R32Float),
        (i16_, Format::of(R16G16B16A16, UNORM, false, false)),
        (i8_, Format::Rgba16Float),
        (i8_, Format::Rgba8Unorm),
    ] {
        let e = run(isa_format, format).unwrap_err();
        assert!(e.contains("writes render target 0 as Uint"), "{e}");
    }
}

/// G460 (card #3027): a background program that stores `srgba8` makes its
/// target sRGB, which nothing else of the pass says: the tile holds the
/// encoded colour. A target that is sRGB already is not named again, and
/// `u8norm` names none. Our own clear ([`body`]) in the reached case, the
/// format of its `st_tile` made `srgba8` (10 of `isa::FORMAT`).
#[test]
fn a_background_that_stores_srgba8_makes_its_target_srgb() {
    let run = |isa_format: u8, format: Format| {
        let mut code = dispatch_code();
        let st = REACHED as usize * CASE + 18 + 24;
        assert_eq!(code[st..st + 8], body()[24..]);
        code[st + 3] = (code[st + 3] & 0xf0) | isa_format;
        let (mut users, fragment, mut targets, tile) = job(&code, Some(REACHED));
        targets[0].format = format;
        let slot = fuzzing::VM_SLOT;
        let mut cache = Default::default();
        background::background(&mut users, slot, &fragment, &targets, &tile, &mut cache)
            .unwrap()
            .srgb
    };
    let plain = Format::Rgba8Unorm;
    let srgb = plain.with_srgb().unwrap();
    assert!(srgb.srgb && !plain.srgb);
    assert_eq!(run(10, plain), [0]);
    assert!(run(10, srgb).is_empty());
    assert!(run(4, plain).is_empty());
    // A format with no sRGB form has none.
    assert!(Format::R32Float.with_srgb().is_err());
}

/// R2 of card #2932: a raw `i32` clear writes the bits of 32-bit floats.
/// A target that holds none, a normalised one first of all, is refused by
/// name and not given the bits as floats. Our own clear ([`body`]) in the
/// reached case, the format of its `st_tile` made `i32`.
#[test]
fn a_raw_i32_clear_is_taken_for_a_target_of_32_bit_floats_alone() {
    let run = |format: Format| {
        let mut code = dispatch_code();
        let st = REACHED as usize * CASE + 18 + 24;
        assert_eq!(code[st..st + 8], body()[24..]);
        code[st + 3] = (code[st + 3] & 0xf0) | 2;
        let (mut users, fragment, mut targets, tile) = job(&code, Some(REACHED));
        targets[0].format = format;
        background::background(
            &mut users,
            fuzzing::VM_SLOT,
            &fragment,
            &targets,
            &tile,
            &mut Default::default(),
        )
    };
    use target::values::{FLOAT, R16G16, R16G16B16A16, R32, R32G32, R32G32B32A32, UNORM};
    for channels in [R32, R32G32, R32G32B32A32] {
        let bg = run(Format::of(channels, FLOAT, false, false)).unwrap();
        assert_eq!(bg.outputs, [0], "{channels:#x}");
    }
    for format in [
        Format::Rgba8Unorm,
        Format::of(R16G16, UNORM, false, false),
        Format::of(R16G16B16A16, UNORM, false, false),
        Format::Rgba16Float,
    ] {
        let e = run(format).unwrap_err();
        assert!(e.contains("writes render target 0 as Uint"), "{e}");
    }
}

/// G40 (card #2928, GPU YC14, Q12 = O1): a draw's
/// fragment shader past `MAX_CODE` is read as the case that the draw's
/// uniforms reach, by the run of G26. The program is our own dispatch of
/// 1,400 cases. The case holds no jump, so its translation has no loop
/// whose steps the host counts, and a program that fits is given whole.
#[test]
fn a_draws_fragment_shader_past_max_code_is_the_case_its_uniforms_reach() {
    let read = |code: &[u8], case: Option<u32>| {
        let (mut users, fragment, _, _) = job(code, case);
        let what = "the fragment shader";
        let list = background::usc(&mut users, fuzzing::VM_SLOT, WORDS, what).unwrap();
        background::program_or_case(
            &mut users,
            fuzzing::VM_SLOT,
            fragment.usc_base,
            &list,
            what,
            Loads::Kept,
            None,
            &mut Default::default(),
        )
        .map(|t| (t.program, t.case))
    };
    let (case, reached) = read(&dispatch_code(), Some(REACHED)).unwrap();
    assert!(reached);
    let count = |op: Op| case.main.iter().filter(|i| i.op == op).count();
    assert_eq!((count(Op::StTile), count(Op::Mov)), (1, 4));
    assert_eq!((count(Op::JmpAny), count(Op::JmpNone)), (0, 0));
    let s = case.main.iter().position(|i| i.op == Op::StTile).unwrap();
    assert_eq!(case.main[s - 6].immediate("imm"), Some(u64::from(REACHED)));
    let t = translate(
        &case,
        Stage::Fragment,
        &Bindings {
            count_steps: true,
            ..bindings()
        },
    )
    .unwrap();
    assert!(!t.interface.counts_steps);

    // A program that fits is not run: every instruction of it is given.
    let mut clear = body();
    clear.extend([0x88, 0x00]);
    let (whole, reached) = read(&clear, Some(REACHED)).unwrap();
    assert!(!reached);
    assert_eq!(whole.main.len(), 6);

    // A case no uniform decides is every case, past `MAX_CODE`: refused.
    let e = read(&dispatch_code(), None).unwrap_err();
    assert!(e.contains("both ways"), "{e}");
}

/// G40: a draw's fragment shader keeps its loads, whose values the run uses
/// for the control flow alone: the pixel reads what memory holds when the
/// draw runs. The program is `ldimm r1, 0`, the `load r8_r9, u0_u1, r1` of
/// [`the_reached_case_takes_the_values_its_loads_and_texture_register_held`]
/// and our cases, which compare with the word it loaded.
#[test]
fn a_draws_reached_case_keeps_the_loads_that_chose_it() {
    const AT: u64 = 0x1_2345_6700;
    let mut memory = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        let word = if va == AT { REACHED } else { 3 };
        buf.copy_from_slice(&word.to_le_bytes()[..buf.len()]);
        Ok(())
    };
    let mut code = encode(
        6,
        8,
        &[
            ("0:6 8", 0b1110_0010),
            ("7:14 -4:-3", 2 << 2 | 2),
            ("16:47", 0),
        ],
    );
    code.extend(encode(
        8,
        8,
        &[
            ("0:6", 0b000_0101),
            ("26 46", 0b11),
            ("10:15 40:41 49 52:55", 16 | 1 << 8 | 0b0011 << 9),
            ("16:19 36:39 27", 1 << 8),
            ("20:23 32:35 56:63 24 25", 2 | 1 << 17),
            ("42:43", 1),
            ("7:9 48", 2),
            ("47", 1),
        ],
    ));
    cases(&mut code, reg32(16), CASES, 1);
    code.extend([0x88, 0x00]);
    let p = Program {
        preamble: None,
        main: decode_run(&code, "main").unwrap(),
    };
    let uniforms: HashMap<u16, u16> = (0..4).map(|k| (k, (AT >> (16 * k)) as u16)).collect();
    let (case, run) = eot::dispatch(&p, &uniforms, Loads::Kept, &mut memory).unwrap();
    assert_eq!((run.unknown, run.loads, run.loads_known), (None, 1, 0));
    assert_eq!(case.main[1].op, Op::Load);
    assert_eq!(case.main.iter().filter(|i| i.op == Op::StTile).count(), 1);
    let s = case.main.iter().position(|i| i.op == Op::StTile).unwrap();
    assert_eq!(case.main[s - 6].immediate("imm"), Some(u64::from(REACHED)));
    translate(&case, Stage::Fragment, &bindings()).unwrap();
}

/// Card #3698: the case is made again from the bytes of the long program and
/// what the run took from the job, which a file of the shader list holds.
#[test]
fn the_shader_list_gives_the_case_again() {
    use super::prepared::Reached;
    use super::shader_list::{Guest, HostHalves, Recipe, Slots};
    use vmlab_hv_agx::translate::{Stage, translate};
    let (mut users, fragment, _, _) = job(&dispatch_code(), Some(REACHED));
    let words = target::usc_words(fragment.usc_base, fragment.bg_usc);
    let list = background::usc(&mut users, fuzzing::VM_SLOT, words, "the program").unwrap();
    let taken = background::program_or_case(
        &mut users,
        fuzzing::VM_SLOT,
        fragment.usc_base,
        &list,
        "the program",
        Loads::Values,
        None,
        &mut Default::default(),
    )
    .unwrap();
    assert!(taken.case);
    let want = translate(&taken.program, Stage::Fragment, &bindings()).unwrap();
    let recipe = Recipe {
        program: taken.program,
        stage: Stage::Fragment,
        bindings: bindings(),
    };
    let guest = Guest::of(&recipe, Slots::default()).unwrap();
    let file = serde_json::to_vec(&guest).unwrap();
    let read: Guest = serde_json::from_slice(&file).unwrap();
    assert_eq!(read, guest);
    let again = read.translate(HostHalves::default()).unwrap();
    assert!(again.spirv == want.spirv && again.interface == want.interface);

    let long = decoded();
    let mut reached = Reached {
        uniforms: asking(REACHED),
        loads: Loads::Values,
        reads: Vec::new(),
    };
    let (case, _) = eot::dispatch(&long, &asking(REACHED), Loads::Values, &mut nothing).unwrap();
    assert_eq!(reached.case(&long).unwrap(), case);
    // This run reads nothing, so another uniform gives another case.
    reached.uniforms = asking(3);
    assert_ne!(reached.case(&long).unwrap(), case);
}
