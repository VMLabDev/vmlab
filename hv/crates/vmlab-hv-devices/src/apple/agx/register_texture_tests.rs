//! Draws whose fragment shader takes the number of its texture from a register
//! (G2031, card #3522), with a program of our own on a host device. The pixels
//! of each quad take four different numbers. The choice itself is tested in
//! `vmlab-hv-agx`'s `by_register_tests.rs`, against the executor.

use vm_memory::{Bytes, GuestAddress};

use super::cmdbuf::by_name;
use super::fuzzing::Scene;
use super::miptree::{Element, Shape, Tiling};
use super::render_tests::{
    FS_WORDS, LINEAR, MS_TEXELS, PICK_CODE, PICK_HEAP, PICK_SET, STRIDE, more_phys, node, open,
    program_words, read, run_job_to, triangle_scene,
};
use super::target;
use super::texture::{Dimension, TEXTURE_SIZE, Texture, encode_texture};
use super::vulkan::VulkanRenderer;

/// The square that is drawn.
pub(super) const SIDE: u32 = 16;
/// The sides of the textures in the slots 0 to 3.
const SIDES: [u32; 4] = [32, 16, 8, 32];
/// Where the texels of each are, from [`MS_TEXELS`].
const AT: [u64; 4] = [0, 0x1800, 0x2000, 0x2800];

/// `mov r2, thread_in_grid_x`, `mov r3, thread_in_grid_y`,
/// `imadd r12, r3, 2, r2`, `and r1l, r12l, 3`: the number `(x + 2 y) & 3`.
pub(super) const NUMBER: [u8; 22] = [
    0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04, 0x9e, 0x31, 0x46, 0x26, 0x00, 0x44, 0x06, 0x00,
    0x7e, 0x04, 0x03, 0x80, 0x85, 0x00,
];
/// `smpf r4_r5_r6_r7, r1l, ss0, r10, 0, 2d, xyzw, auto_lod`.
pub(super) const SAMPLE: [u8; 8] = [0x31, 0x11, 0x14, 0x00, 0x42, 0x62, 0x0f, 0x00];
/// `smpi r4_r5_r6_r7, r1l, ss0, ^r2, 0, 2d, xyzw, auto_lod`.
const FETCH: [u8; 10] = [0x71, 0x11, 0x44, 0x00, 0x42, 0x62, 0x0f, 0x00, 0x38, 0x00];
/// `pixwait 12, 0`, `st_tile r4_r5_r6_r7, 0, 255, 0, u8norm, xyzw`, `stop`.
pub(super) const STORE: [u8; 14] = [
    0x48, 0x0c, 0x00, 0x00, 0x09, 0x11, 0x00, 0x04, 0xf0, 0xfc, 0x00, 0x03, 0x88, 0x00,
];

pub(super) fn ldimm(d: u8, bits: u32) -> Vec<u8> {
    [&[0x62, 1 | (4 * d)][..], &bits.to_le_bytes()].concat()
}

/// `imadd r<d>, r<a>, r8, r9`.
pub(super) fn scaled(d: u8, a: u8) -> Vec<u8> {
    let reg = |r: u8| u64::from(2 * r) | 0x240;
    let word = 0x9e
        | u64::from(1 | (4 * d)) << 8
        | reg(a) << 16
        | 1 << 26
        | reg(8) << 28
        | 1 << 38
        | reg(9) << 40
        | 1 << 50;
    word.to_le_bytes().to_vec()
}

/// The coordinates `1 + (x + 0.5) / 16` in `r10` and the same of `y` in `r11`,
/// as the bits of floats from 1 to 2.
pub(super) fn coordinates() -> Vec<u8> {
    let step = (1 << 23) / SIDE;
    let first = 1.0f32.to_bits() + step / 2;
    [
        ldimm(8, step),
        ldimm(9, first),
        scaled(10, 2),
        scaled(11, 3),
    ]
    .concat()
}

pub(super) fn texture(n: usize) -> Texture {
    let side = SIDES[n];
    Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: side.ilog2(),
        address: MS_TEXELS + AT[n],
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(4),
            width: side,
            height: side,
            layers: 1,
            mipmapped: true,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: 0,
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        },
    }
}

fn texel(n: usize, level: u32, x: u32, y: u32) -> [u8; 4] {
    [x as u8, y as u8, 60 * n as u8 + 10, 40 * level as u8 + 5]
}

pub(super) fn write(scene: &Scene, va: u64, bytes: &[u8]) {
    let at = GuestAddress(more_phys(va));
    scene.memory.write_slice(bytes, at).unwrap();
}

/// The scene of the program that `sample` is in.
fn scene(sample: &[u8], count: u32) -> Scene {
    let code = [&NUMBER[..], &coordinates(), sample, &STORE].concat();
    scene_of(&code, 0, count)
}

/// The scene: the four textures with their levels, bound by one word of
/// `count` slots, and the program `code`, whose main part is at `main`.
pub(super) fn scene_of(code: &[u8], main: usize, count: u32) -> Scene {
    let full = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
    ];
    let scene = triangle_scene(&full, false, [0, 0, SIDE.into(), SIDE.into()]);
    for (n, at) in AT.iter().enumerate() {
        let t = texture(n);
        let tree = t.miptree().unwrap();
        let next = AT.get(n + 1).copied().unwrap_or(0x4000);
        assert!(at + tree.size <= next, "{n}: {:#x} bytes", tree.size);
        let mut host = Vec::new();
        for (l, level) in tree.levels.iter().enumerate() {
            for (y, x) in (0..level.height).flat_map(|y| (0..level.width).map(move |x| (y, x))) {
                host.extend(texel(n, l as u32, x, y));
            }
        }
        let mut guest = vec![0u8; tree.size as usize];
        tree.to_guest(&host, &mut guest);
        write(&scene, t.address, &guest);
        write(
            &scene,
            PICK_SET + (n * TEXTURE_SIZE) as u64,
            &encode_texture(&t),
        );
    }
    let sampler = by_name("Sampler").pack(&[
        ("Maximum LOD", 14 << 6),
        ("Mip filter", 1),
        ("Wrap S", 1),
        ("Wrap T", 1),
    ]);
    write(&scene, PICK_HEAP, &sampler);
    let mut sampler_word = target::encode_texture_word(0, 1, PICK_HEAP);
    sampler_word[0] = target::usc::SAMPLER;
    write(&scene, PICK_CODE, code);
    let words = program_words(
        &[
            target::encode_texture_word(0, count, PICK_SET),
            sampler_word,
        ],
        PICK_CODE,
        main,
        None,
    );
    write(&scene, FS_WORDS, &words);
    scene
}

pub(super) fn number(x: u32, y: u32) -> usize {
    ((x + 2 * y) & 3) as usize
}

/// What the pixel gets from the texture `n` at the level of the quad.
pub(super) fn sampled(n: usize, x: u32, y: u32) -> [u8; 4] {
    let level = u32::from(SIDES[n] == 32);
    let side = SIDES[n] >> level;
    let at = |i: u32| (2 * i + 1) * side / (2 * SIDE);
    texel(n, level, at(x), at(y))
}

/// The notes of the scene's job, or nothing where the host has no device.
pub(super) fn drawn(scene: &Scene, done: bool) -> Option<Vec<String>> {
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer)?;
    Some(run_job_to(scene, &mut renderer, done))
}

pub(super) fn check(scene: &Scene, want: impl Fn(u32, u32) -> [u8; 4]) {
    let got = read(scene, LINEAR, (STRIDE * SIDE) as usize);
    for (y, x) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (y, x))) {
        let at = (y * STRIDE + 4 * x) as usize;
        assert_eq!(got[at..at + 4], want(x, y), "({x}, {y})");
    }
}

#[test]
fn the_program_disassembles_as_it_is_said_to() {
    let code = [&NUMBER[..], &coordinates(), &SAMPLE, &FETCH, &STORE].concat();
    let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
    let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
    let text = text.join("\n");
    for want in [
        "imadd    $r12, r3.sx, 2, r2.sx",
        "imadd    $r10, r2.sx, r8.sx, r9.sx",
        "imadd    $r11, r3.sx, r8.sx, r9.sx",
        "smpf     r4_r5_r6_r7, r1l, ss0, r10, 0, 2d, xyzw, auto_lod",
        "smpi     r4_r5_r6_r7, r1l, ss0, ^r2, 0, 2d, xyzw, auto_lod",
    ] {
        assert!(text.contains(want), "{want} in\n{text}");
    }
}

/// The four pixels of a quad sample four textures, each at the level that the
/// step of the coordinate over the quad gives for its own size: a step of
/// 1/16 is two texels of a side of 32, and one or less of the others.
#[test]
fn each_pixel_of_a_quad_samples_its_own_texture_at_the_level_of_the_quad() {
    let scene = scene(&SAMPLE, 4);
    let Some(notes) = drawn(&scene, true) else {
        return;
    };
    assert!(notes.is_empty(), "{notes:?}");
    check(&scene, |x, y| sampled(number(x, y), x, y));
}

/// A read without a sampler has the same form.
#[test]
fn each_pixel_of_a_quad_fetches_from_its_own_texture() {
    let scene = scene(&FETCH, 4);
    // The smallest texture has a side of 8, so the slot 2 takes the 0's.
    write(
        &scene,
        PICK_SET + 2 * TEXTURE_SIZE as u64,
        &encode_texture(&texture(0)),
    );
    let Some(notes) = drawn(&scene, true) else {
        return;
    };
    assert!(notes.is_empty(), "{notes:?}");
    check(&scene, |x, y| {
        let n = number(x, y);
        texel(if n == 2 { 0 } else { n }, 0, x, y)
    });
}

/// A number that names no slot, an empty slot or a texture of another
/// dimension has the job refused with that number, and nothing is written.
#[test]
fn a_number_that_names_no_texture_of_the_kind_is_refused_by_name() {
    let empty = [0u8; TEXTURE_SIZE];
    let mut volume = texture(3);
    volume.dimension = Dimension::D3;
    volume.last_level = 0;
    volume.shape.mipmapped = false;
    volume.shape.width = 8;
    volume.shape.height = 8;
    let volume = encode_texture(&volume);
    for (what, count, slot) in [
        ("no slot", 3, None),
        ("an empty slot", 4, Some(&empty[..])),
        ("a 3D texture", 4, Some(&volume[..])),
    ] {
        let scene = scene(&SAMPLE, count);
        if let Some(bytes) = slot {
            write(&scene, PICK_SET + 3 * TEXTURE_SIZE as u64, bytes);
        }
        let before = read(&scene, LINEAR, (STRIDE * SIDE) as usize);
        let Some(notes) = drawn(&scene, false) else {
            return;
        };
        assert!(
            notes
                .iter()
                .any(|n| n.contains("the number 3 of a texture") && n.contains("G2031")),
            "{what}: {notes:?}"
        );
        assert_eq!(
            read(&scene, LINEAR, (STRIDE * SIDE) as usize),
            before,
            "{what}"
        );
    }
}
