//! Draws whose fragment shader calls functions through a register (G2210, card
//! #3571), with programs of our own on a host device. The calls themselves are
//! tested in `vmlab-hv-agx`'s `calls_tests.rs`, against the executor; here the
//! probe of the draw finds the functions, and the four pixels of a quad call
//! four of them.

use vm_memory::{Bytes, GuestAddress};

use vmlab_hv_agx::exec::{f16_to_f32, f32_to_f16};

use super::fuzzing;
use super::register_texture_tests::{
    NUMBER, SAMPLE, SIDE, STORE, check, coordinates, drawn, ldimm, number, sampled, scaled,
    scene_of, texture, write,
};
use super::render_tests::{
    FS_WORDS, LINEAR, PICK_CODE, PICK_HEAP, PICK_SET, STRIDE, node, open, program_words, read,
    run_job_to,
};
use super::target;
use super::texture::{TEXTURE_SIZE, encode_texture};
use super::vulkan::VulkanRenderer;

/// The offset of the code from the USC base, from which the address of a
/// function counts.
pub(super) const BASE: u32 = (PICK_CODE - fuzzing::UVA) as u32;
/// The room of each function.
const EACH: usize = 0x80;
const STOP: [u8; 2] = [0x88, 0];
/// `pop_exec r0l, 1`.
pub(super) const POP1: [u8; 6] = [0x52, 0x0e, 0, 0, 0, 0];
/// `adjust` of the stack by 16 words, by 8, and by -8, and the store of `r1` at
/// 4 bytes below the top with the load of it.
const FRAME16: [u8; 8] = stack_adjust(16);
const FRAME8: [u8; 8] = stack_adjust(8);
const UNFRAME8: [u8; 8] = stack_adjust(-8);

const fn stack_adjust(words: i16) -> [u8; 8] {
    let o = words as u16 as u64;
    let raw = 0xb5
        | 1 << 16
        | (o & 0xf) << 20
        | 1 << 24
        | 1 << 26
        | ((o >> 4) & 0xf) << 32
        | 1 << 37
        | 1 << 47
        | (o >> 8) << 56;
    raw.to_le_bytes()
}

/// `stack_load` or `stack_store` of `r1` at 4 bytes below the top.
const fn kept(load: bool) -> [u8; 8] {
    let o = -4i16 as u16 as u64;
    let raw = if load { 0x35 } else { 0xb5 }
        | 2 << 8
        | 2 << 10
        | (o & 0xf) << 20
        | 1 << 24
        | 1 << 26
        | ((o >> 4) & 0xf) << 32
        | 1 << 46
        | 1 << 47
        | 1 << 49
        | 1 << 52
        | (o >> 8) << 56;
    raw.to_le_bytes()
}

pub(super) fn mov(d: u8, s: u8) -> Vec<u8> {
    vec![0x7e, 1 | (4 * d), 0x40 | (2 * s), 0x0a, 0x80, 0]
}

/// `if r<r>l, 0, 1, seq`.
fn if_zero(r: u8) -> Vec<u8> {
    vec![0x52, 0x88, 0x40 | (2 * r), 0, 0, 0]
}

/// `call r<r>`, then the `jmp_incomplete` back to it.
fn call_register(r: u8) -> Vec<u8> {
    vec![0x04, 2 * r, 0, 0, 0xfe, 0]
}

pub(super) const RET: [u8; 2] = [0x14, 0x02];

/// `smpf r4_r5_r6_r7, ts<n>, ss0, r10, 0, 2d, xyzw, auto_lod`, and the return.
fn sample(n: u8) -> Vec<u8> {
    let mut code = SAMPLE.to_vec();
    code[4] = n;
    [&code[..], &RET].concat()
}

/// A function that calls the one at `at` through `r14`, with its own return
/// address on the stack.
pub(super) fn calls(at: u32) -> Vec<u8> {
    [
        FRAME8.to_vec(),
        kept(false).to_vec(),
        ldimm(14, at),
        call_register(14),
        kept(true).to_vec(),
        UNFRAME8.to_vec(),
        RET.to_vec(),
    ]
    .concat()
}

/// A function that ends its thread: in the row 0 with nothing written, and in
/// the others after a store of its own to the tile.
fn ends() -> Vec<u8> {
    let colour = OWN.iter().zip(4..);
    [
        if_zero(3),
        STOP.to_vec(),
        POP1.to_vec(),
        // A selection that every thread enters: a function has its return
        // after the last `stop`.
        ldimm(15, 0),
        if_zero(15),
        colour
            .flat_map(|(v, r)| ldimm(r, (f32::from(*v) / 255.0).to_bits()))
            .collect(),
        STORE.to_vec(),
        POP1.to_vec(),
        RET.to_vec(),
    ]
    .concat()
}

/// The colour that [`ends`] writes.
const OWN: [u8; 4] = [255, 0, 255, 51];

/// The functions of a quad's four pixels, by their numbers.
fn four() -> [Vec<u8>; 4] {
    [sample(0), sample(1), calls(BASE + EACH as u32), ends()]
}

/// The main part: it calls the function at `first` plus `each` times the
/// pixel's number, and stores `r4` to `r7`.
pub(super) fn main(first: u32, each: u32) -> Vec<u8> {
    [
        FRAME16.to_vec(),
        ldimm(1, 0),
        NUMBER.to_vec(),
        coordinates(),
        ldimm(8, each),
        ldimm(9, first),
        scaled(12, 1),
        ldimm(0, 0),
        call_register(12),
        STORE.to_vec(),
    ]
    .concat()
}

/// `functions`, each in its room, and `main` after them, with its place.
pub(super) fn program(functions: &[Vec<u8>], main: &[u8]) -> (Vec<u8>, usize) {
    let mut code = Vec::new();
    for f in functions {
        assert!(f.len() <= EACH, "{} bytes", f.len());
        code.extend(f);
        code.resize(code.len().next_multiple_of(EACH), 0);
    }
    let at = code.len();
    code.extend(main);
    (code, at)
}

/// A conversion of [`converts`].
#[derive(Clone, Copy)]
pub(super) enum Convert {
    /// A half to a float.
    Widen,
    /// A float to a half.
    Narrow,
    /// A float to a half, and that to a float.
    Round,
}

/// A function that converts each of `values` between a half and a float, and
/// gives [`OWN`] in `r4` to `r7` when every result has the bits it should. A
/// value counts from `r13`, which has the number `n` of the pixel, so no
/// compiler does the conversion.
pub(super) fn converts(n: u32, how: Convert, values: &[u32]) -> Vec<u8> {
    let mut code: Vec<u8> = (4..8).flat_map(|r| ldimm(r, 0)).collect();
    // The number of the pixel from `r2` and `r3`, in `r13`.
    let mut of_pixel = NUMBER[8..].to_vec();
    of_pixel[9] = 4 * 13;
    code.extend(ldimm(13, 0));
    code.extend(of_pixel);
    code.extend(ldimm(8, 1));
    for v in values {
        // `fadd r11, r10l, -0.0`, `fadd r11l, r10, -0.0`, `fadd r11, r11l, -0.0`.
        const WIDEN: [u8; 6] = [0x2a, 0xad, 0x54, 0, 0, 2];
        const NARROW: [u8; 6] = [0xaa, 0xac, 0x54, 2, 0, 2];
        const BACK: [u8; 6] = [0x2a, 0xad, 0x56, 0, 0, 2];
        let half = f32_to_f16(f32::from_bits(*v));
        let (convert, want) = match how {
            Convert::Widen => (WIDEN.to_vec(), f16_to_f32(*v as u16).to_bits()),
            Convert::Narrow => (NARROW.to_vec(), u32::from(half)),
            Convert::Round => ([NARROW, BACK].concat(), f16_to_f32(half).to_bits()),
        };
        // `r12` is 0 for the right bits: a selection by each half of it.
        let mut high = if_zero(12);
        high[2] += 1;
        code.extend(
            [
                ldimm(9, v.wrapping_sub(n)),
                scaled(10, 13),
                ldimm(11, 0),
                convert,
                ldimm(9, want.wrapping_neg()),
                scaled(12, 11),
                if_zero(12),
                high,
            ]
            .concat(),
        );
    }
    for (v, r) in OWN.iter().zip(4..) {
        code.extend(ldimm(r, (f32::from(*v) / 255.0).to_bits()));
    }
    code.extend(POP1.repeat(2 * values.len()));
    code.extend(RET);
    code
}

/// The pixel of the function `n`, or `None` where it writes nothing.
fn pixel(n: usize, x: u32, y: u32) -> Option<[u8; 4]> {
    match n {
        0 => Some(sampled(0, x, y)),
        1 | 2 => Some(sampled(1, x, y)),
        _ => (y != 0).then_some(OWN),
    }
}

/// The four pixels of a quad call four functions: two that sample textures of
/// their own at the level of the quad, one that calls another with a frame on
/// the stack, and one that stores to the tile and ends the thread, or ends it
/// with nothing written. Then the guest changes what is at the four places, and
/// no byte of the main part.
#[test]
fn each_pixel_of_a_quad_calls_its_own_function() {
    let main = main(BASE, EACH as u32);
    let (code, at) = program(&four(), &main);
    let scene = scene_of(&code, at, 4);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    // The queues as they were before the first job.
    let start = GuestAddress(fuzzing::RAM);
    let mut ram = vec![0u8; fuzzing::RAM_BYTES];
    scene.memory.read_slice(&mut ram, start).unwrap();
    let under = read(&scene, LINEAR, (STRIDE * SIDE) as usize);
    let texel = |x: u32, y: u32| {
        let at = (y * STRIDE + 4 * x) as usize;
        [0, 1, 2, 3].map(|i| under[at + i])
    };
    let notes = run_job_to(&scene, &mut renderer, true);
    assert!(notes.is_empty(), "{notes:?}");
    // What the tile holds where nothing is written: the clear of the job.
    let got = read(&scene, LINEAR, 16);
    let clear: [u8; 4] = got[12..].try_into().unwrap();
    assert_ne!(clear, texel(3, 0), "the job did not store the tile");
    check(&scene, |x, y| pixel(number(x, y), x, y).unwrap_or(clear));

    // The number 0 now ends its threads, and the number 3 samples.
    let [a, b, c, d] = four();
    let (code, _) = program(&[d, b, c, a], &main);
    scene.memory.write_slice(&ram, start).unwrap();
    write(&scene, PICK_CODE, &code);
    let notes = run_job_to(&scene, &mut renderer, true);
    assert!(notes.is_empty(), "{notes:?}");
    check(&scene, |x, y| {
        let n = [3, 1, 2, 0][number(x, y)];
        pixel(n, x, y).unwrap_or(clear)
    });
}

/// G2680 (card #3652): one pixel calls a function that no other calls, in a quad
/// that the probe leaves out. The shader is made without it, so the job starts
/// again with a probe of every quad, and nothing of the first try is written.
#[test]
fn a_function_that_a_probe_of_a_few_quads_left_out_is_found() {
    let main = [
        FRAME16.to_vec(),
        // The pixel in `r2` and `r3`.
        NUMBER[..8].to_vec(),
        coordinates(),
        ldimm(0, 0),
        ldimm(12, BASE),
        // `r13` is 0 where x is 2, and `r3` where y is 0.
        ldimm(8, 1),
        ldimm(9, 2u32.wrapping_neg()),
        scaled(13, 2),
        if_zero(13),
        if_zero(3),
        ldimm(12, BASE + EACH as u32),
        POP1.repeat(2),
        call_register(12),
        STORE.to_vec(),
    ]
    .concat();
    let (code, at) = program(&[sample(0), sample(1)], &main);
    let scene = scene_of(&code, at, 4);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job_to(&scene, &mut renderer, true);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.probes, (1, 1), "of a few quads, of every quad");
    check(&scene, |x, y| sampled(((x, y) == (2, 0)).into(), x, y));
}

/// G2670 (card #3645): a render whose pipelines are missing starts none of its
/// submissions and leaves guest memory as it is. A thread builds each pipeline,
/// the probe's first, and the render that starts again draws what a render that
/// builds in place draws.
#[test]
fn a_render_waits_for_the_pipelines_that_are_built_beside_it() {
    let main = main(BASE, EACH as u32);
    let (code, at) = program(&four(), &main);
    let scene = scene_of(&code, at, 4);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    assert!(run_job_to(&scene, &mut renderer, true).is_empty());
    assert_eq!(renderer.waited, 0, "no shader is long enough");
    let want = read(&scene, LINEAR, (STRIDE * SIDE) as usize);

    let scene = scene_of(&code, at, 4);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).builds_beside_from(1);
    open(&mut renderer).unwrap();
    let notes = run_job_to(&scene, &mut renderer, true);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(renderer.waited >= 2, "for the probe and for the draw");
    let got = read(&scene, LINEAR, (STRIDE * SIDE) as usize);
    assert!(got == want, "the picture");
}

/// Card #3698: the list has what a render needed. A new device builds all of it
/// before a job comes, and the render then needs nothing that is not in the list:
/// the programs are decoded and translated to the same modules again. The picture
/// is that of a render without a list. An entry that another render left in the
/// list makes no other picture. Card #3729: the render takes the translations
/// that were made for the list, and makes itself only one that is in none of
/// its pipelines.
#[test]
fn the_list_gives_the_pipelines_of_a_render_again() {
    let main = main(BASE, EACH as u32);
    let (code, at) = program(&four(), &main);
    let dir = tempfile::tempdir().unwrap();
    let list = super::shader_list::List::open(dir.path()).unwrap();
    let render_with = |listed: bool, dir: &std::path::Path, beside: bool| {
        let scene = scene_of(&code, at, 4);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if listed {
            renderer = renderer.with_list(Some(dir.into())).lists_all();
        }
        if beside {
            renderer = renderer.builds_beside_from(1);
        }
        open(&mut renderer)?;
        let filled = listed.then(|| renderer.wait_for_fill());
        assert!(run_job_to(&scene, &mut renderer, true).is_empty());
        assert!(!beside || renderer.waited >= 2);
        let counts = renderer.shader_counts();
        let own = counts.translated - counts.ahead;
        // The threads write what they were told of before the device goes.
        drop(renderer);
        let picture = read(&scene, LINEAR, (STRIDE * SIDE) as usize);
        let mut paths = list.paths();
        paths.sort();
        Some((picture, filled, paths, own))
    };
    let render = |listed: bool| render_with(listed, dir.path(), false);
    let Some((want, ..)) = render(false) else {
        return;
    };
    let (first, filled, listed, all) = render(true).unwrap();
    assert!(first == want && filled == Some(0));
    assert!(listed.len() >= 2, "of the probe and of the draw");
    let (second, filled, after, own) = render(true).unwrap();
    assert!(second == want);
    assert!(
        all >= 3 && own <= 1,
        "{own} of {all} translations made again"
    );
    assert_eq!(filled, Some(listed.len()));
    assert_eq!(after, listed);

    // A damaged entry goes, and the render writes it again.
    std::fs::write(&listed[0], "vmlab agx pipeline 1\n{}").unwrap();
    let (third, filled, after, _) = render(true).unwrap();
    assert!(third == want);
    assert_eq!(filled, Some(listed.len() - 1));
    assert_eq!(after, listed);

    // An entry with the mark of a VM that died on it is not built. The render
    // builds its pipeline itself, and then it is in the list again.
    let name = listed[0].file_name().unwrap().to_str().unwrap();
    let mark = dir.path().join(format!("work-{name}-7"));
    std::fs::write(&mark, "").unwrap();
    let (fourth, filled, after, _) = render(true).unwrap();
    assert!(fourth == want && !mark.exists());
    assert_eq!(filled, Some(listed.len() - 1));
    assert_eq!(after, listed);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), listed.len());

    // The pipelines that were built beside the job are in the list too.
    let other = tempfile::tempdir().unwrap();
    let (fifth, ..) = render_with(true, other.path(), true).unwrap();
    assert!(fifth == want);
    let names = |dir: &std::path::Path| {
        let files = std::fs::read_dir(dir).unwrap();
        let mut names: Vec<_> = files.map(|f| f.unwrap().file_name()).collect();
        names.sort();
        names
    };
    assert_eq!(names(other.path()), names(dir.path()));
}

/// N1 of card #3598: a function that samples at the offset in `r13` is called
/// two times by each pixel, for a texture of floats and for one of integers.
/// Its sample has one name for both calls, which no table holds: so the job
/// starts again with a name for each call. It did not draw before.
#[test]
fn two_calls_of_a_function_sample_textures_of_two_classes() {
    // `smpf r4_r5_r6_r7, du2, r13, ss0, r10, 0, 2d, xyzw, auto_lod`.
    let smpf = [
        0x31, 0x91, 0x14, 0x00, 0xda, 0x62, 0x0f, 0x4a, 0x01, 0x00, 0x00, 0x00,
    ];
    let text = vmlab_hv_agx::isa::decode_one(&smpf, 0).unwrap().disasm(0);
    for want in ["r4_r5_r6_r7", "du2", "r13", "r10"] {
        assert!(text.contains(want), "{want} in {text}");
    }
    let call = |offset: usize| {
        [
            ldimm(12, BASE),
            ldimm(0, 0),
            // The offset plus 0 times the column of the pixel, which the
            // translator does not know.
            ldimm(8, 0),
            ldimm(9, offset as u32),
            scaled(13, 2),
            call_register(12),
        ]
        .concat()
    };
    // Red and green are of the first call. Blue and alpha are the integers 0
    // and 1 of the second one, times the bits of 1.0.
    let main = [
        FRAME16.to_vec(),
        ldimm(1, 0),
        NUMBER.to_vec(),
        coordinates(),
        call(TEXTURE_SIZE),
        mov(16, 4),
        mov(17, 5),
        call(2 * TEXTURE_SIZE),
        ldimm(8, 1.0f32.to_bits()),
        ldimm(9, 0),
        scaled(6, 6),
        scaled(7, 7),
        mov(4, 16),
        mov(5, 17),
        STORE.to_vec(),
    ]
    .concat();
    let (code, at) = program(&[[&smpf[..], &RET].concat()], &main);
    let scene = scene_of(&code, at, 4);
    let mut whole = texture(2);
    whole.kind = 3;
    let tree = whole.miptree().unwrap();
    let mut host = Vec::new();
    for level in &tree.levels {
        for (y, x) in (0..level.height).flat_map(|y| (0..level.width).map(move |x| (y, x))) {
            host.extend([0, 0, x as u8 & 1, 1 - (y as u8 & 1)]);
        }
    }
    let mut guest = vec![0u8; tree.size as usize];
    tree.to_guest(&host, &mut guest);
    write(&scene, whole.address, &guest);
    let set = 2 * TEXTURE_SIZE as u64;
    write(&scene, PICK_SET + set, &encode_texture(&whole));
    // The address of the set in `du2`, behind the four descriptors.
    let uniforms = PICK_SET + 0x100;
    write(&scene, uniforms + 8, &PICK_SET.to_le_bytes());
    let mut sampler = target::encode_texture_word(0, 1, PICK_HEAP);
    sampler[0] = target::usc::SAMPLER;
    let words = [target::encode_uniform_word(0, 8, uniforms), sampler];
    write(
        &scene,
        FS_WORDS,
        &program_words(&words, PICK_CODE, at, None),
    );

    let Some(notes) = drawn(&scene, true) else {
        return;
    };
    assert!(notes.is_empty(), "{notes:?}");
    check(&scene, |x, y| {
        let [r, g, ..] = sampled(1, x, y);
        let at = |i: u32| (2 * i + 1) * 8 / (2 * SIDE);
        let bit = |on: bool| if on { 255 } else { 0 };
        [r, g, bit(at(x) & 1 == 1), bit(at(y) & 1 == 0)]
    });
}

/// G2271: a shader that calls through a register has the host's own conversion
/// between a half and a float, and its results are those of the written-out one
/// at every edge: the subnormal halves, the ties, the largest half and the
/// infinity. Card #3598: and the host does not leave out a conversion to a half
/// and back, which rounds.
#[test]
fn the_functions_of_a_shader_convert_halves_exactly() {
    let floats = [
        0,
        0x3300_0000,
        0x3300_0001,
        0x3380_0000,
        0x33c0_0000,
        0x387f_c000,
        0x387f_e000,
        0x3f80_1000,
        0x3f80_3000,
        0x477f_e000,
        0x477f_efff,
        0x477f_f000,
        0x7f80_0000,
    ];
    let halves = [
        0, 1, 2, 3, 0x200, 0x3ff, 0x400, 0x401, 0x3c00, 0x3c01, 0x7bfe, 0x7bff, 0x7c00,
    ];
    let negative = |values: [u32; 13], sign: u32| values.map(|v| v | sign);
    let below = negative(floats, 1 << 31);
    let edges = [
        converts(0, Convert::Narrow, &floats),
        converts(1, Convert::Narrow, &below),
        converts(2, Convert::Widen, &halves),
        converts(3, Convert::Widen, &negative(halves, 1 << 15)),
    ];
    let rounded = [
        converts(0, Convert::Round, &floats[..7]),
        converts(1, Convert::Round, &floats[7..]),
        converts(2, Convert::Round, &below[..7]),
        converts(3, Convert::Round, &below[7..]),
    ];
    for functions in [edges, rounded] {
        let mut code = Vec::new();
        for f in &functions {
            code.extend(f);
            code.resize(code.len().next_multiple_of(0x400), 0);
        }
        let at = code.len();
        assert_eq!(at, 4 * 0x400);
        code.extend(main(BASE, 0x400));
        let scene = scene_of(&code, at, 4);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        println!("the host's own conversion: {}", renderer.converts_halves());
        let notes = run_job_to(&scene, &mut renderer, true);
        assert!(notes.is_empty(), "{notes:?}");
        check(&scene, |_, _| OWN);
    }
}

/// What a guest can put into the register is refused by name, and the job
/// writes nothing.
#[test]
fn a_call_through_a_register_that_cannot_be_made_is_refused_by_name() {
    let each = EACH as u32;
    let wide = ldimm(4, u32::MAX);
    // 256 functions, each a return, and a number of its own for each pixel.
    let many = [
        FRAME16.to_vec(),
        vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04],
        ldimm(8, SIDE),
        mov(9, 2),
        scaled(12, 3),
        ldimm(8, 2),
        ldimm(9, BASE),
        scaled(12, 12),
        ldimm(0, 0),
        call_register(12),
        STORE.to_vec(),
    ]
    .concat();
    let rets = RET.repeat(64).to_vec();
    let itself = calls(BASE);
    let of = |f: Vec<u8>, first: u32| program(&[f], &main(first, 0));
    for (what, (code, at), name) in [
        ("no page", of(sample(0), 0x3000_0000), "a function"),
        ("inside an instruction", of(wide, BASE + 2), "function"),
        (
            "itself",
            of(itself, BASE),
            "calls itself, through a register",
        ),
        (
            "a circle",
            program(&[calls(BASE + each), calls(BASE)], &main(BASE, 0)),
            "calls itself",
        ),
        ("too many", program(&vec![rets; 4], &many), "64 functions"),
    ] {
        let scene = scene_of(&code, at, 4);
        let before = read(&scene, LINEAR, (STRIDE * SIDE) as usize);
        let Some(notes) = drawn(&scene, false) else {
            return;
        };
        println!("{what}: {notes:?}");
        assert!(notes.iter().any(|n| n.contains(name)), "{what}: {notes:?}");
        let after = read(&scene, LINEAR, (STRIDE * SIDE) as usize);
        assert_eq!(after, before, "{what}");
    }
}
