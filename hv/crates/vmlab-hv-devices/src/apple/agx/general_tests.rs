//! The general shader against the translator, on a host device and with programs
//! of our own (card #3736): the same job, once with the translated modules and
//! once with the general shader for every program that it has, gives the same
//! bytes.

use vm_memory::{Bytes, GuestAddress};

use super::fuzzing::{self, Scene};
use super::register_call_tests::{self as calls, BASE, Convert, converts};
use super::register_texture_tests::{NUMBER, SIDE, STORE, ldimm, scaled, scene_of, write};
use super::render_tests::{
    FS_UNIFORMS, FS_WORDS, HEIGHT, LINEAR, LineColours, PICK_CODE, STRIDE, Vertex, blended_lines,
    blended_square, cubic_texture, linear_blend_scene, node, open, pick_buffer, pick_filter,
    pick_filtered_scene, pick_scene, program_words, read, run_job_to,
};
use super::target;
use super::vulkan::VulkanRenderer;

/// A renderer that gives the general shader every program that it has, or none.
/// `None` where the host has no device.
fn renderer(scene: &Scene, general: bool) -> Option<VulkanRenderer> {
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if general {
        renderer.general_from(1);
    }
    open(&mut renderer)?;
    assert_eq!(renderer.general_compiled(), general);
    Some(renderer)
}

/// The target after the job of `scene`, and how many programs the general shader
/// ran for it.
fn drawn(scene: &Scene, renderer: &mut VulkanRenderer) -> (Vec<u8>, u64) {
    let before = renderer.shader_counts().general;
    let notes = run_job_to(scene, renderer, true);
    assert!(notes.is_empty(), "{notes:?}");
    let bytes = read(scene, LINEAR, (STRIDE * SIDE) as usize);
    (bytes, renderer.shader_counts().general - before)
}

/// Both ways give the same bytes, which are not all the same.
fn same(what: &str, make: impl Fn() -> Scene) {
    let [translated, general] = [false, true].map(|general| {
        let scene = make();
        let mut renderer = renderer(&scene, general)?;
        Some(drawn(&scene, &mut renderer))
    });
    let (Some((want, none)), Some((got, ran))) = (translated, general) else {
        return;
    };
    assert_eq!(none, 0, "{what}: the switch is off");
    assert!(ran >= 1, "{what}: the general shader did not run it");
    assert_eq!(first_difference(&want, &got), None, "{what}");
    assert!(want.iter().any(|b| *b != want[0]), "{what}: one value");
}

/// Where two targets differ first, and what they have there.
fn first_difference(want: &[u8], got: &[u8]) -> Option<(usize, [u8; 4], [u8; 4])> {
    let mut pairs = want.as_chunks().0.iter().zip(got.as_chunks().0).enumerate();
    pairs
        .find(|(_, (a, b))| a != b)
        .map(|(n, (a, b))| (n, *a, *b))
}

/// The four bytes of `r<from>` as the four components of the pixel.
fn epilogue(from: u8) -> Vec<u8> {
    let mut code = calls::mov(20, from);
    for n in 0..4u8 {
        code.extend(calls::mov(1, 20));
        // `shr $r1, ^r1, 8 n`.
        if n != 0 {
            code.extend([0xae, 0x85, 0, 0x20, 0x2c, 8 * n, 0, 0]);
        }
        // `and $r1, ^r1, ^r2` of 255, `u32_to_f $r2, $r1, rte`.
        code.extend(ldimm(2, 255));
        code.extend([0xfe, 0x05, 0xc2, 0x42, 0xac, 0]);
        code.extend([0xbe, 0x89, 0x0a, 0x24, 0x28, 0]);
        // `fmul r2, ^r2, ^r3`, by 1/255.
        code.extend(ldimm(3, (1.0f32 / 255.0).to_bits()));
        code.extend([0x1a, 0x89, 0xc4, 0x62, 0x2c, 0]);
        code.extend(calls::mov(4 + n, 2));
    }
    code.extend(STORE);
    code
}

/// A program of the arithmetic corpus with [`epilogue`] in place of its store of
/// one integer, with its preamble and its main part; `None` for one of another
/// layout.
fn arithmetic(p: &serde_json::Value) -> Option<(Vec<u8>, Option<usize>)> {
    let hex = p["code"].as_str().unwrap();
    let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
    let code: Vec<u8> = (0..hex.len()).step_by(2).map(byte).collect();
    let main = p["main_offset"].as_u64().unwrap() as usize;
    // The store is the last instruction of the main part before its stop.
    let text = p["main_disasm"].as_str().unwrap();
    let store = text.lines().rev().find(|l| l.contains("st_tile"))?;
    let from = store.split_whitespace().nth(3)?;
    let from = from.trim_start_matches('r').split("_r").next()?;
    let from: u8 = from.parse().ok()?;
    let at = usize::from_str_radix(store.trim().split(':').next()?, 16).ok()?;
    if from == 20 || main != 0 {
        return None;
    }
    let mut whole = code[..at].to_vec();
    whole.extend(epilogue(from));
    let preamble = (p["has_preamble"] == true).then(|| {
        let from = p["preamble_offset"].as_u64().unwrap() as usize;
        whole.resize(whole.len().next_multiple_of(0x80), 0);
        let at = whole.len();
        whole.extend(&code[from..]);
        at
    });
    Some((whole, preamble))
}

fn corpus() -> Vec<serde_json::Value> {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/alu.jsonl"
    ));
    let line = |l| serde_json::from_str(l).unwrap();
    text.lines().map(line).collect()
}

/// One scene for many programs, with each way's renderer: the memory is as it was
/// before each job.
struct Pair {
    scenes: [Scene; 2],
    renderers: [VulkanRenderer; 2],
    ram: Vec<u8>,
}

impl Pair {
    fn new() -> Option<Self> {
        let scenes = [(); 2].map(|()| scene_of(&STORE, 0, 4));
        let mut ram = vec![0u8; fuzzing::RAM_BYTES];
        let start = GuestAddress(fuzzing::RAM);
        scenes[0].memory.read_slice(&mut ram, start).unwrap();
        let translated = renderer(&scenes[0], false)?;
        let general = renderer(&scenes[1], true)?;
        Some(Self {
            scenes,
            renderers: [translated, general],
            ram,
        })
    }

    /// The targets of both ways, and whether the general shader ran.
    fn drawn(
        &mut self,
        code: &[u8],
        preamble: Option<usize>,
        uniforms: &[u32; 8],
    ) -> ([Vec<u8>; 2], bool) {
        let mut runs = 0;
        let targets = [0, 1].map(|n| {
            let scene = &self.scenes[n];
            let start = GuestAddress(fuzzing::RAM);
            scene.memory.write_slice(&self.ram, start).unwrap();
            write(scene, PICK_CODE, code);
            let bytes: Vec<u8> = uniforms.iter().flat_map(|w| w.to_le_bytes()).collect();
            write(scene, FS_UNIFORMS, &bytes);
            let word = target::encode_uniform_word(0, 16, FS_UNIFORMS);
            let words = program_words(&[word], PICK_CODE, 0, preamble);
            write(scene, FS_WORDS, &words);
            let (bytes, ran) = drawn(scene, &mut self.renderers[n]);
            assert!(n == 1 || ran == 0, "the switch is off");
            runs += ran;
            bytes
        });
        (targets, runs != 0)
    }
}

/// The uniforms of a run: small numbers, floats, and numbers with the sign bit, of
/// which the first is a NaN. The words 2 to 5 are the sources of the corpus.
const UNIFORMS: [[u32; 8]; 3] = [
    [0, 0, 7, 3, 21, 5, 0, 0],
    [
        0,
        0,
        0x3fc0_0000,
        0x4048_f5c3,
        0x3e80_0000,
        0x4120_0000,
        0,
        0,
    ],
    [
        0,
        0,
        0xffff_fff0,
        0xbf00_0000,
        0x8000_0001,
        0x0001_ffff,
        0,
        0,
    ],
];

/// Every program of the arithmetic corpus that the general shader has gives the
/// bits of its translated module, at 256 pixels for each set of uniforms.
#[test]
fn the_arithmetic_of_the_corpus_is_that_of_the_translator() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    let (mut ran, mut refused, mut wrong) = (0, Vec::new(), Vec::new());
    for p in corpus() {
        let what = format!("{} {}", p["name"], p["bits"]);
        let Some((code, preamble)) = arithmetic(&p) else {
            refused.push(format!("{what} (its registers)"));
            continue;
        };
        for (n, uniforms) in UNIFORMS.iter().enumerate() {
            let ([want, got], general) = pair.drawn(&code, preamble, uniforms);
            if !general {
                refused.push(what.clone());
                break;
            }
            ran += usize::from(n == 0);
            // Every comparison with a NaN is false, so its sign is 0. The driver of
            // the AMD device makes one operation of the two selections, and that
            // one gives -1 (card #3736).
            if n == 2 && what == "\"fsign\" 32" {
                assert_eq!(got[..4], [0; 4]);
                continue;
            }
            if let Some(d) = first_difference(&want, &got) {
                wrong.push(format!("{what}, uniforms {n}: {d:?}"));
            }
        }
    }
    println!("{ran} programs, not run: {refused:?}");
    assert!(ran >= 100, "{ran}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The two logic instructions that the corpus does not have. They were exchanged
/// in the first version of the general shader.
#[test]
fn a_logic_instruction_with_one_source_inverted_is_that_of_the_translator() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    const AND: [u8; 6] = [0x7e, 0x01, 0xc2, 0x42, 0xac, 0];
    let and = |p: &serde_json::Value| {
        let (code, preamble) = arithmetic(p)?;
        let at = code.windows(6).position(|w| w == AND)?;
        Some((code, preamble, at))
    };
    let (mut code, preamble, at) = corpus().iter().find_map(and).unwrap();
    // The truth tables of `and`, `andn1` and `andn2`.
    let mut seen = Vec::new();
    for table in [[0x42, 0xac], [0x42, 0x6c], [0x4a, 0x2c]] {
        code[at + 3..at + 5].copy_from_slice(&table);
        let ([want, got], general) = pair.drawn(&code, preamble, &UNIFORMS[0]);
        assert!(general, "{table:x?}");
        assert_eq!(first_difference(&want, &got), None, "{table:x?}");
        assert!(!seen.contains(&want), "{table:x?} is another one's");
        seen.push(want);
    }
}

/// A texture at an offset that the thread computes, through a sampler of the heap
/// of the pass that a register names.
#[test]
fn a_texture_at_a_computed_offset_is_that_of_the_translator() {
    for round in 0..3 {
        same("pick", || {
            let scene = pick_scene("pick", 0);
            pick_buffer(&scene, round);
            scene
        });
    }
}

/// G2851 (card #3730): a register names one of the slots that the draw binds
/// where the pass has no heap, which does not count from the first handle.
#[test]
fn a_bound_sampler_that_a_register_names_is_that_of_the_translator() {
    let (t, texels) = cubic_texture();
    let mut seen = Vec::new();
    for at in [[0.41f32, 0.44], [0.337, 0.61], [0.72, 0.8]] {
        let [want, got] = [false, true].map(|general| {
            let scene = pick_filtered_scene(&t, &texels, at, &pick_filter(0));
            // Both slots are linear: the general shader leaves a bicubic one to
            // the translator.
            let mut renderer = renderer(&scene, general)?;
            Some(drawn(&scene, &mut renderer))
        });
        let (Some((want, _)), Some((got, ran))) = (want, got) else {
            return;
        };
        println!("{at:?}: the general shader ran {ran} programs");
        assert_eq!(first_difference(&want, &got), None, "{at:?}");
        seen.push(want[0]);
    }
    seen.dedup();
    assert_eq!(seen.len(), 3, "{seen:?}");
}

/// Four functions called through a register, one for each pixel of a quad, which
/// convert halves at every edge.
#[test]
fn functions_called_through_a_register_are_those_of_the_translator() {
    let floats = [0, 0x3300_0001, 0x387f_e000, 0x477f_efff, 0x477f_f000];
    let halves = [1, 0x3ff, 0x400, 0x7bff, 0x7c00];
    let functions = [
        converts(0, Convert::Narrow, &floats),
        converts(1, Convert::Round, &floats),
        converts(2, Convert::Widen, &halves),
        // A value that is wrong, so that the pixel is black.
        converts(0, Convert::Widen, &halves),
    ];
    let mut code = Vec::new();
    for f in &functions {
        code.extend(f);
        code.resize(code.len().next_multiple_of(0x400), 0);
    }
    let at = code.len();
    code.extend(calls::main(BASE, 0x400));
    same("functions", || scene_of(&code, at, 4));
}

/// The whole target of a scene of [`linear_blend_scene`], the groups of its
/// triangles, and how many programs the general shader ran.
fn blended(scene: &Scene, general: bool, few: u32) -> Option<(Vec<u8>, Option<usize>, u64)> {
    let mut renderer = renderer(scene, general)?;
    renderer.set_few_triangles(few);
    let notes = run_job_to(scene, &mut renderer, true);
    assert!(notes.is_empty(), "{notes:?}");
    let bytes = read(scene, LINEAR, (STRIDE * HEIGHT) as usize);
    let groups = renderer.last_groups().flatten().map(|(groups, _)| groups);
    Some((bytes, groups, renderer.shader_counts().general))
}

/// Card #3851: a general vertex shader gives each vertex that the translated one
/// gives, where each triangle has a barrier before it, and where the groups draw
/// the vertices again that were captured. Triangles and rectangles, whose
/// fragment shader reads the tile.
#[test]
fn a_draw_with_the_general_vertex_shader_is_that_of_the_translator() {
    let squares: Vec<Vertex> = (0..16)
        .flat_map(|n| {
            let at = |n: usize| -0.9 + 0.2 * n as f32;
            blended_square(n, at(n % 4), at(n / 4), 0.4)
        })
        .collect();
    // The first three vertices of a square are the corners of a rectangle.
    let corners: Vec<Vertex> = (squares.chunks(6).flat_map(|s| &s[..3])).copied().collect();
    for (what, vertices, instances, rectangles) in [
        ("triangles", &squares, 1, false),
        ("three instances", &squares, 3, false),
        ("rectangles", &corners, 1, true),
    ] {
        let mut pictures = Vec::new();
        for (general, few) in [(false, 0), (true, 0), (true, u32::MAX)] {
            let scene = linear_blend_scene(vertices, instances, rectangles);
            let Some((picture, groups, ran)) = blended(&scene, general, few) else {
                return;
            };
            eprintln!("{what}: general {general}, groups {groups:?}, {ran} programs");
            // The fragment program, and the vertex program with the uniforms of
            // each draw: the triangles have two draws.
            let programs = if rectangles { 2 } else { 3 };
            assert_eq!(ran, if general { programs } else { 0 }, "{what}");
            assert_eq!(groups.is_some(), few == 0, "{what}: {groups:?}");
            pictures.push(picture);
        }
        for got in &pictures[1..] {
            assert_eq!(first_difference(&pictures[0], got), None, "{what}");
        }
        let first = pictures[0][..4].to_vec();
        assert!(
            pictures[0].chunks(4).any(|p| p != first),
            "{what}: one value"
        );
    }
}

/// The lines from `ends`, in clip space, each vertex in a colour of its own.
fn coloured(ends: &[[f32; 2]]) -> Vec<Vertex> {
    let k = |n: usize| (n % 8) as f32 / 7.0;
    let colour = |n: usize| [k(3 * n + 1), k(5 * n + 2), k(7 * n + 4), 0.3 + 0.4 * k(n)];
    let ends = ends.iter().enumerate();
    ends.map(|(n, at)| (*at, colour(n))).collect()
}

/// Card #3864: a draw of lines gives the same bytes with the general shader as
/// with the translated modules: which pixels are covered, and every varying there.
/// The general shader runs both programs where the varyings are linear, and none
/// where they are of another kind, which it refuses for every draw.
#[test]
fn a_draw_of_lines_with_the_general_shader_is_that_of_the_translator() {
    use LineColours::{Flat, Linear, Perspective, Stored};
    // One pixel is 0.02 wide and 0.0286 high.
    let steep = [[-0.5, -0.9], [-0.43, 0.9], [0.31, 0.87], [0.3, -0.93]];
    let flat = [[-0.9, -0.5], [0.9, -0.44], [0.93, 0.33], [-0.91, 0.33]];
    let pixel = [[0.105, 0.11], [0.125, 0.112], [-0.3, -0.31], [-0.3, -0.283]];
    let clipped = [[-3.0, -0.4], [2.0, 0.7], [0.2, -9.0], [-0.1, 7.0]];
    let outside = [[-3.0, 2.0], [3.0, 2.5]];
    let place = [[-0.8, -0.7], [0.75, 0.6]].repeat(6);
    // 48 lines in every direction, through each other.
    let star: Vec<[f32; 2]> = (0..96)
        .map(|n| {
            let (turn, far) = (n as f32 * 1.7, 0.2 + (n * 7 % 11) as f32 / 12.0);
            [far * turn.cos(), far * turn.sin()]
        })
        .collect();
    let cases = [
        ("steep", &steep[..], false, 1, 16, Linear),
        ("flat", &flat, false, 1, 16, Linear),
        ("one pixel", &pixel, false, 1, 16, Linear),
        ("clipped", &clipped, false, 1, 16, Linear),
        ("one place", &place, false, 1, 16, Linear),
        ("star", &star, false, 1, 16, Linear),
        ("two instances", &star, false, 2, 16, Linear),
        ("a strip", &star, true, 1, 16, Linear),
        ("a strip that reads no tile", &star, true, 1, 16, Stored),
        ("lines that read no tile", &star, false, 1, 16, Stored),
        ("2.5 wide", &star, false, 1, 40, Linear),
        ("7.9375 wide", &star, false, 1, 127, Linear),
        ("8 wide", &star, false, 1, 128, Linear),
        ("perspective", &star, false, 1, 16, Perspective),
        ("flat colours", &star, false, 1, 16, Flat),
    ];
    let run = |ends: &[[f32; 2]], how, colours, general| {
        let scene = blended_lines(&coloured(ends), how, colours);
        blended(&scene, general, u32::MAX)
    };
    let Some((empty, ..)) = run(&outside, (false, 1, 16), Linear, false) else {
        return;
    };
    for (what, ends, strip, instances, width, colours) in cases {
        let how = (strip, instances, width);
        let (want, _, none) = run(ends, how, colours, false).unwrap();
        let (got, _, ran) = run(ends, how, colours, true).unwrap();
        let drawn = want.chunks(4).zip(empty.chunks(4)).filter(|(a, b)| a != b);
        println!("{what}: {} pixels, {ran} programs", drawn.count());
        assert_eq!(none, 0, "{what}: the switch is off");
        assert_ne!(want, empty, "{what}: no line is drawn");
        assert_eq!(first_difference(&want, &got), None, "{what}");
        // Both programs of the lines and of the triangle that is drawn after them.
        // Of lines that are too wide only the triangle's are left. Of varyings of
        // another kind the two vertex programs are counted, which are made before the
        // fragment program is refused and then not used.
        let lines = matches!(colours, Linear | Stored) && width < 128;
        assert_eq!(ran, if lines { 4 } else { 2 }, "{what}");
    }
}

/// Without the switch nothing of the general shader is made.
#[test]
fn the_switch_is_off() {
    assert!(std::env::var_os(super::general::GENERAL_ENV).is_none());
    let scene = scene_of(&STORE, 0, 4);
    let Some(mut renderer) = renderer(&scene, false) else {
        return;
    };
    assert_eq!(drawn(&scene, &mut renderer).1, 0);
}

/// A function that adds two floats that count from the number `n` of the pixel into
/// a half, and gives the two bytes of the half in the first two components.
fn half_sum(n: u32, a: f32, b: f32) -> Vec<u8> {
    let mut of_pixel = NUMBER[8..].to_vec();
    of_pixel[9] = 4 * 13;
    let code = [
        // The address of the return.
        calls::mov(21, 1),
        ldimm(13, 0),
        of_pixel,
        ldimm(8, 1),
        ldimm(9, a.to_bits().wrapping_sub(n)),
        scaled(10, 13),
        ldimm(9, b.to_bits().wrapping_sub(n)),
        scaled(12, 13),
        ldimm(11, 0),
        // `fadd r11l, r10, r12`.
        vec![0xaa, 0xac, 0x54, 0x82, 0x2d, 0x00],
        epilogue(11),
    ]
    .concat();
    [
        &code[..code.len() - STORE.len()],
        &calls::mov(1, 21),
        &calls::RET,
    ]
    .concat()
}

/// G3140 (card #3736): a sum of two floats into a half is rounded to a float and
/// then to a half, as the translated module says it. The driver of the AMD device
/// makes one operation of the two, so the translated form gives 0x3c01 there. That
/// is the difference of one unit in 27 pictures of card #3720. Which of the two an
/// M1 gives is not known.
#[test]
fn a_sum_into_a_half_is_rounded_to_a_float_first() {
    let mut code = Vec::new();
    for n in 0..4 {
        code.extend(half_sum(n, 1.0 + 2.0f32.powi(-11), 2.0f32.powi(-30)));
        code.resize(code.len().next_multiple_of(0x400), 0);
    }
    let at = code.len();
    code.extend(calls::main(BASE, 0x400));
    for general in [false, true] {
        let scene = scene_of(&code, at, 4);
        let Some(mut renderer) = renderer(&scene, general) else {
            return;
        };
        let (bytes, ran) = drawn(&scene, &mut renderer);
        println!("general {general}: {:x?}", &bytes[..4]);
        if general {
            assert!(ran >= 1);
            assert_eq!(bytes[..4], [0x00, 0x3c, 0, 0]);
        }
    }
}
