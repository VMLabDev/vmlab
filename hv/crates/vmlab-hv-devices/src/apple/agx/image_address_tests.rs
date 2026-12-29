//! Stores and loads of images by address in each format the shader converts
//! (card GZ16c of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GD14, GH10), each
//! texel's address checked against [`Miptree::offset`].
//!
//! Mesa's own kernels of `vmlab-hv-agx/tests/corpus/img.jsonl` (an `imgw`
//! through PBE slot 1, and `read_write`'s load through texture slot 0 and
//! store through slot 1) run with their image bound as the device binds an
//! image of a format no host storage image holds: an `AddressImage` made
//! from the descriptor's image (`WrittenImage::address_image`). The formats
//! are those GH10 names (sRGB, the packed 16-bit R5G6B5 and R4G4B4A4,
//! E5B9G9R9, and R11G11B10, which a device may not bind either), sRGB with
//! the BGRA swizzle, and formats a host binds, so that the conversion of
//! every kind of channel runs.
//!
//! For each format and layout: the first way runs the SPIR-V of the GLSL on
//! the executor with a storage image whose texel `(x, y)` is the element at
//! [`Miptree::offset`] of the view's level from the image's address,
//! packed and unpacked by the translator's Rust model of the format
//! (`TexelFormat::encode`, `decode`, which its own tests pin to the values
//! of the formats' specifications). The second runs the translation over
//! the same guest memory reached by address. Their guest memory must be
//! equal word for word, and every word the translation changed must hold a
//! texel the GLSL wrote: a texel the translation put anywhere but at
//! `Miptree::offset`, or converted in another way than the model, makes
//! the two differ.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::translate::{
    Bindings, PAGE, Stage, TABLE_HEAD, TABLE_MARKS, TABLE_SECOND, TABLE_TOP, Translation, translate,
};

use super::image::WrittenImage;
use super::image_atomic_tests::{
    Guest, GuestImage, Pack, TABLE, check_disasm, corpus, global, noise, program_of, push, words,
};
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::texture::Dimension;

/// The guest's memory with the words between the levels of its table, as the
/// renderer's has them, and the marks they name (card #3215): one word for 32
/// pages.
struct Marked {
    guest: Guest,
    marks: BTreeMap<u64, u32>,
}

/// Where the marks are.
const MARKS: u64 = 0x40_0000_0000;

impl DeviceMemory for Marked {
    fn read(&self, a: u64) -> Option<u32> {
        let head = TABLE + 8 * TABLE_TOP;
        let seconds = head + 8 * TABLE_HEAD;
        if a >= MARKS {
            return Some(self.marks.get(&a).copied().unwrap_or(0));
        }
        if (TABLE..head).contains(&a) {
            // The second levels are behind the head: a low half has room.
            let moved = if a.is_multiple_of(8) {
                8 * TABLE_HEAD
            } else {
                0
            };
            return Some(self.guest.read(a)? + moved as u32);
        }
        if (head..seconds).contains(&a) {
            let marks = [MARKS as u32, (MARKS >> 32) as u32];
            let word = (a - TABLE - 8 * TABLE_MARKS) / 4;
            return Some(marks.get(word as usize).copied().unwrap_or(0));
        }
        if (seconds..seconds + 8 * TABLE_SECOND * TABLE_TOP).contains(&a) {
            return self.guest.read(a - 8 * TABLE_HEAD);
        }
        self.guest.read(a)
    }

    fn write(&mut self, a: u64, v: u32) -> bool {
        if a >= MARKS {
            self.marks.insert(a, v);
            return true;
        }
        self.guest.write(a, v)
    }
}

/// The image, as a GPU address.
const IMAGE: u64 = 0x12_0000_0000;

/// One format: its name, the descriptor's channels, type, sRGB and
/// swizzle, and whether the host binds a storage image of it.
struct Format {
    what: &'static str,
    channels: u64,
    kind: u64,
    srgb: bool,
    swizzle: [u8; 4],
    bytes: u32,
}

const fn fmt(what: &'static str, channels: u64, kind: u64, srgb: bool, bytes: u32) -> Format {
    Format {
        what,
        channels,
        kind,
        srgb,
        swizzle: [0, 1, 2, 3],
        bytes,
    }
}

/// The float formats: those of GH10, then formats the host binds.
const FLOAT_FORMATS: [Format; 16] = [
    fmt("rgba8 sRGB", 0x28, 0, true, 4),
    fmt("rg8 sRGB", 0x0a, 0, true, 2),
    fmt("r8 sRGB", 0x00, 0, true, 1),
    fmt("r5g6b5", 0x0b, 0, false, 2),
    fmt("r4g4b4a4", 0x0c, 0, false, 2),
    fmt("r5g5b5a1", 0x0e, 0, false, 2),
    fmt("a1r5g5b5", 0x0d, 0, false, 2),
    fmt("e5b9g9r9", 0x27, 4, false, 4),
    fmt("r11g11b10f", 0x25, 4, false, 4),
    fmt("rgba8", 0x28, 0, false, 4),
    fmt("rgba8 snorm", 0x28, 1, false, 4),
    fmt("rgb10a2", 0x26, 0, false, 4),
    fmt("rgba16f", 0x32, 4, false, 8),
    fmt("bgra10 extended range", 0x32, 5, false, 8),
    fmt("bgr10 extended range", 0x26, 5, false, 4),
    fmt("rgba32f", 0x38, 4, false, 16),
];

/// The integer formats, stored by `store_2d_rgba32ui` and `..i`.
const INT_FORMATS: [Format; 3] = [
    fmt("rgba16ui", 0x32, 2, false, 8),
    fmt("rg16i", 0x23, 3, false, 4),
    fmt("r8ui", 0x00, 2, false, 1),
];

/// One layout of the image for elements of `bytes`.
fn layouts(bytes: u32) -> Vec<(String, Shape, u32)> {
    let s = |tiling, width, height| Shape {
        tiling,
        element: Element::pixel(bytes),
        width,
        height,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let mut linear = s(Tiling::Linear, 24, 9);
    linear.linear_stride = (24 * bytes).next_multiple_of(16) + 32;
    let mut mip = s(Tiling::Gpu, 256, 64);
    mip.mipmapped = true;
    vec![
        ("linear 24x9, padded stride".into(), linear, 0),
        ("twiddled 32x8".into(), s(Tiling::Twiddled, 32, 8), 0),
        ("GPU-tiled 160x72".into(), s(Tiling::Gpu, 160, 72), 0),
        ("GPU-tiled 256x64 level 1".into(), mip, 1),
    ]
}

/// Run kernel `name` with its image of format `f` at each layout by
/// address; the texels the GLSL wrote, in all.
fn run(name: &str, f: &Format, table: &mut Vec<String>) -> usize {
    run_edited(name, f, false, false, table)
}

/// The program of `p`, Mesa's `store_2d_rgba32f`, with the coordinate of
/// its `imgw` in 16-bit registers (G102): before it, its place read again
/// into the halves of `r0`, by the two `mfsr` of Mesa's background load,
/// and its bit 47 set.
fn half_coordinate(p: &serde_json::Value) -> vmlab_hv_agx::program::Program {
    let hex = p["code"].as_str().unwrap();
    let imgw = "f111c080014a";
    assert_eq!(hex.matches(imgw).count(), 1);
    let hex = hex.replace(imgw, "7200100472021104f111c08001ca");
    let code: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    vmlab_hv_agx::program::from_parts(&code, None).unwrap()
}

/// The program with each `imgw` rounding toward zero (G101).
fn round_toward_zero(program: &mut vmlab_hv_agx::program::Program) -> usize {
    let mut n = 0;
    for ins in &mut program.main {
        for (name, value) in ins.mods.iter_mut().filter(|(name, _)| *name == "rtz") {
            assert_eq!((*name, *value), ("rtz", 0));
            *value = 1;
            n += 1;
        }
    }
    n
}

/// [`run`], with the stores rounding toward zero when `toward_zero`, and
/// the store at a coordinate in 16-bit registers when `half`.
fn run_edited(
    name: &str,
    f: &Format,
    toward_zero: bool,
    half: bool,
    table: &mut Vec<String>,
) -> usize {
    let p = corpus("img.jsonl")
        .into_iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("{name} in img.jsonl"));
    let mut program = program_of(&p);
    check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);
    if toward_zero {
        assert_eq!(round_toward_zero(&mut program), 1, "{name}");
    }
    if half {
        program = half_coordinate(&p);
    }
    let glsl = p["glsl"].as_str().unwrap();
    let local: Vec<u32> = p["local"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u32)
        .collect();
    let local = [local[0], local[1], local[2]];
    let global = global(glsl);
    let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
    let mut total = 0;
    let mut modules = Vec::new();
    for (layout, shape, level) in layouts(f.bytes) {
        let what = format!("{name}, {}, {layout}", f.what);
        let image = WrittenImage {
            dimension: Dimension::D2,
            channels: f.channels,
            kind: f.kind,
            swizzle: f.swizzle,
            srgb: f.srgb,
            level,
            address: IMAGE,
            shape,
        };
        let tree = Miptree::new(shape).unwrap_or_else(|e| panic!("{what}: {e}"));
        // Every slot the kernel names is the one image, as `read_write`
        // binds its texture and PBE descriptors at one address.
        let mut bindings = Bindings {
            local_size: local,
            mark_writes: true,
            ..Bindings::default()
        };
        let mut format = None;
        for slot in [0, 1] {
            let a = image
                .address_image(slot, f.swizzle)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            // The place of a texel of the module against the model's.
            for (x, y) in [(0, 0), (1, 0), (0, 1), (5, 3), (15, 7), (23, 7)] {
                assert_eq!(
                    a.layout.base - IMAGE + a.layout.offset(x, y, 0),
                    tree.offset(level, 0, x, y),
                    "{what}: texel ({x}, {y})"
                );
            }
            format = Some(a.format);
            bindings.address_images.push(a);
        }
        let mut format = format.expect("a format");
        format.toward_zero = toward_zero;
        let t =
            translate(&program, Stage::Kernel, &bindings).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(t.interface.images.is_empty(), "{what}: no storage image");

        let span = tree.size.div_ceil(4) as usize + 1;
        let mem: BTreeMap<u64, u32> = noise(span, tree.size ^ f.channels)
            .into_iter()
            .enumerate()
            .map(|(i, w)| (IMAGE + 4 * i as u64, w))
            .collect();
        let before = Guest {
            words: mem,
            images: vec![GuestImage {
                binding: 0,
                tree: tree.clone(),
                level,
                address: IMAGE,
                pack: Pack::Format(format),
            }],
            texels: RefCell::default(),
        };
        let mut theirs = before.clone();
        exec::dispatch(
            &words(p["spirv"].as_str().unwrap()),
            &Grid {
                groups,
                local,
                limit: Some(global),
            },
            &[],
            &[],
            &mut theirs,
        )
        .unwrap_or_else(|e| panic!("{what}: the SPIR-V of the GLSL: {e}"));
        let run = |t: &Translation, uniforms: &[u32]| {
            let mut ours = Marked {
                guest: before.clone(),
                marks: BTreeMap::new(),
            };
            ours.guest.images.clear();
            let grid = Grid {
                groups,
                local,
                limit: None,
            };
            exec::dispatch(&t.spirv, &grid, uniforms, &push(global), &mut ours)
                .unwrap_or_else(|e| panic!("{what}: the translation: {e}"));
            ours
        };
        let ours = run(&t, &[]);
        // G3020: with the places of the images in words of the uniform buffer,
        // one module of each form stores the same.
        let places: Vec<u32> = bindings
            .address_images
            .iter()
            .flat_map(|a| a.layout.words().unwrap())
            .collect();
        for a in &mut bindings.address_images {
            *a = a.form();
        }
        bindings.image_words = true;
        let by_words = translate(&program, Stage::Kernel, &bindings).unwrap();
        let first = by_words.interface.image_words.expect("words") as usize;
        let mut uniforms = vec![0; first];
        uniforms.extend(places);
        let same = run(&by_words, &uniforms);
        assert_eq!(same.guest.words, ours.guest.words, "{what}: by words");
        assert_eq!(same.marks, ours.marks, "{what}: by words");
        let form = bindings.address_images[0].layout;
        match modules.iter().find(|(f, _)| *f == form) {
            Some((_, module)) => assert_eq!(*module, by_words.spirv, "{what}: one module"),
            None => modules.push((form, by_words.spirv)),
        }
        let Marked { guest: ours, marks } = ours;

        // The words of each texel the GLSL wrote.
        let written: BTreeSet<u64> = theirs
            .texels
            .borrow()
            .iter()
            .flat_map(|a| (0..u64::from(f.bytes.div_ceil(4))).map(move |i| (a & !3) + 4 * i))
            .collect();
        let marked = |a: u64| {
            let page = a / PAGE;
            let word = marks.get(&(MARKS + 4 * (page / 32))).copied().unwrap_or(0);
            word >> (page % 32) & 1 != 0
        };
        let pages: BTreeSet<u64> = written.iter().map(|a| a / PAGE).collect();
        assert!(
            written.iter().all(|a| marked(*a)),
            "{what}: a page that it wrote has no mark"
        );
        let bits: u32 = marks.values().map(|w| w.count_ones()).sum();
        assert_eq!(bits as usize, pages.len(), "{what}: the pages marked");
        assert_eq!(
            theirs.texels.borrow().len() as u32,
            global[0] * global[1],
            "{what}: a texel for each thread"
        );
        // GZ31w: the AGX flushes a denormal float result of 32 bits, which
        // the GLSL's executor keeps: a 32-bit float channel the GLSL wrote
        // a denormal into holds the zero of its sign.
        let flushes = f.kind == 4 && f.bytes == 16;
        for (a, w) in &ours.words {
            if *w != before.words[a] {
                assert!(
                    written.contains(a),
                    "{what}: the translation changed {a:#x}, which holds no texel the GLSL wrote"
                );
            }
            let mut want = theirs.words[a];
            if flushes && written.contains(a) && want & 0x7f80_0000 == 0 {
                want &= 0x8000_0000;
            }
            assert_eq!(
                *w, want,
                "{what}: the word at {a:#x}: the translation {w:#010x}, the GLSL {:#010x}",
                theirs.words[a]
            );
        }
        total += theirs.texels.borrow().len();
        table.push(format!("{what}: {} texels", theirs.texels.borrow().len()));
    }
    total
}

#[test]
fn a_store_by_address_puts_each_format_at_its_miptree_offset() {
    let mut table = Vec::new();
    for f in &FLOAT_FORMATS {
        assert!(run("store_2d_rgba32f", f, &mut table) > 0);
    }
    let bgra = Format {
        swizzle: [2, 1, 0, 3],
        ..fmt("bgra8 sRGB", 0x28, 0, true, 4)
    };
    run("store_2d_rgba32f", &bgra, &mut table);
    run("store_2d_rgba32ui", &INT_FORMATS[0], &mut table);
    run("store_2d_rgba32i", &INT_FORMATS[1], &mut table);
    run("store_2d_rgba32ui", &INT_FORMATS[2], &mut table);
    eprintln!("GZ16c stores by address:\n{}", table.join("\n"));
}

/// G102 (card #2957): a store whose coordinate is a pair of 16-bit
/// registers puts each texel where the one of 32-bit registers does.
#[test]
fn a_store_by_address_takes_a_coordinate_in_16_bit_registers() {
    let mut table = Vec::new();
    for f in &FLOAT_FORMATS {
        assert!(run_edited("store_2d_rgba32f", f, false, true, &mut table) > 0);
    }
}

/// G2061 (card #3484), mark TR: a 3D image reached at three 16-bit registers
/// has its x, y and z in the halves one after the other. The program is Mesa's
/// `store_3d_rgba8` with its place read again into the halves of `r8` and `r9`
/// before its `imgw`, and the size bit of the coordinate set. It writes each
/// texel where the one of 32-bit registers does.
#[test]
fn a_store_into_a_3d_image_takes_three_coordinates_in_16_bit_registers() {
    three_halves("store_3d_rgba8", Dimension::D3, "4d", "cd", [4, 4, 2]);
}

/// G2573 (card #3633), mark TR: so has a 2D array image its x, y and layer.
/// The program is Mesa's `store_2d_array_rgba8`, changed in the same way.
#[test]
fn a_store_into_a_2d_array_takes_its_layer_in_a_16_bit_register() {
    let array = Dimension::D2Array;
    three_halves("store_2d_array_rgba8", array, "4b", "cb", [8, 8, 1]);
}

/// Runs the store `name` into an image of `dimension` with its coordinate in
/// 32-bit registers and in halves: `word` and `half` are the last bytes of its
/// `imgw` in the two forms, `local` the size of its groups.
fn three_halves(name: &str, dimension: Dimension, word: &str, half: &str, local: [u32; 3]) {
    let p = corpus("img.jsonl")
        .into_iter()
        .find(|p| p["name"] == name)
        .unwrap();
    let hex = p["code"].as_str().unwrap();
    let imgw = format!("f111d08001{word}");
    assert_eq!(hex.matches(&imgw).count(), 1);
    let halves = hex.replace(
        &imgw,
        &format!("722010047222110472241204f111d08001{half}"),
    );
    let image = WrittenImage {
        dimension,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: IMAGE,
        shape: Shape {
            width: 16,
            height: 8,
            layers: 4,
            mipmapped: false,
            mipmapped_z: dimension == Dimension::D3,
            ..layouts(4).remove(2).1
        },
    };
    let run = |hex: &str| {
        let code: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
        let address = image.address_image(1, [0, 1, 2, 3]).unwrap();
        let bindings = Bindings {
            local_size: local,
            address_images: vec![address],
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Kernel, &bindings).unwrap();
        let grid = Grid {
            groups: [16 / local[0], 8 / local[1], 4 / local[2]],
            local,
            limit: None,
        };
        let tree = Miptree::new(image.shape).unwrap();
        let mut guest = Guest {
            words: (0..tree.size / 4).map(|i| (IMAGE + 4 * i, 0)).collect(),
            images: Vec::new(),
            texels: RefCell::default(),
        };
        exec::dispatch(&t.spirv, &grid, &[], &push([16, 8, 4]), &mut guest).unwrap();
        guest.words
    };
    let want = run(hex);
    // The alpha of each texel is 1.
    let written = want.values().filter(|w| **w != 0).count();
    assert_eq!(written, 16 * 8 * 4);
    assert_eq!(run(&halves), want);
}

/// G101 (card #2957): bit 53 of an image write is its rounding, toward
/// zero when set (applegpu's table). A store of the same values into each
/// normalised format, which takes the nearest number all the same (G490,
/// card #3036), into floats of 32 and 16 bits (G443, card #3018) and into
/// the packed floats (G2553, card #3640), against the model's rounding.
#[test]
fn a_store_by_address_rounds_toward_zero_when_the_write_says_so() {
    let mut table = Vec::new();
    for f in &FLOAT_FORMATS {
        assert!(run_edited("store_2d_rgba32f", f, true, false, &mut table) > 0);
    }
    // G490: a normalised channel takes the nearest number all the same.
    let ident = [0, 1, 2, 3];
    let mut rgba8 = super::image::texel_format(0x28, 0, false, ident, ident).unwrap();
    let half = [0.5f32.to_bits(); 4];
    assert_eq!(rgba8.encode(half)[0], 0x8080_8080);
    rgba8.toward_zero = true;
    assert_eq!(rgba8.encode(half)[0], 0x8080_8080);
    let mut snorm = super::image::texel_format(0x28, 1, false, ident, ident).unwrap();
    snorm.toward_zero = true;
    assert_eq!(snorm.encode([(-0.5f32).to_bits(); 4])[0], 0xc0c0_c0c0);
    // Of a half float: a value just below 1, its negative, one past the
    // largest finite half float, and an infinity, which stays one.
    let mut half = super::image::texel_format(0x32, 4, false, ident, ident).unwrap();
    let values = [0.99999f32, -0.99999, 65535.0, f32::INFINITY].map(f32::to_bits);
    assert_eq!(half.encode(values)[..2], [0xbc00_3c00, 0x7c00_7c00]);
    half.toward_zero = true;
    assert_eq!(half.encode(values)[..2], [0xbbff_3bff, 0x7c00_7bff]);
}

/// G2391 (card #3580): a store of integers is the same when it rounds toward
/// zero, against the GLSL's.
#[test]
fn a_store_of_integers_by_address_has_nothing_to_round() {
    let mut table = Vec::new();
    for (name, f) in [
        ("store_2d_rgba32ui", &INT_FORMATS[0]),
        ("store_2d_rgba32i", &INT_FORMATS[1]),
        ("store_2d_rgba32ui", &INT_FORMATS[2]),
        ("store_2d_rgba32ui", &fmt("rgba32ui", 0x38, 2, false, 16)),
        ("store_2d_rgba32i", &fmt("rgba32i", 0x38, 3, false, 16)),
    ] {
        assert!(run_edited(name, f, true, false, &mut table) > 0);
    }
}

/// G2553 (card #3640): the packed floats of a store that rounds toward zero
/// are cut, where the others take the nearest: a value just below 1, one three
/// quarters of the way between two numbers, and one past the largest.
#[test]
fn a_store_that_rounds_toward_zero_cuts_a_packed_float() {
    let ident = [0, 1, 2, 3];
    let step = 1.0 + 0.75 / 64.0;
    for (channels, near, cut) in [
        (
            0x25,
            [1.0, 1.0 + 1.0 / 64.0, 64512.0],
            [1.0 - 1.0 / 128.0, 1.0, 64512.0],
        ),
        (0x27, [65408.0, 0.0, 0.0], [65408.0, 0.0, 0.0]),
    ] {
        let mut f = super::image::texel_format(channels, 4, false, ident, ident).unwrap();
        let values = if channels == 0x25 {
            [0.99999, step, 1.0e6]
        } else {
            [1.0e6, 0.99, step]
        };
        let bits = |v: [f32; 3]| [v[0], v[1], v[2], 1.0].map(f32::to_bits);
        assert_eq!(
            f.decode(f.encode(bits(values))),
            bits(near),
            "{channels:#x}"
        );
        f.toward_zero = true;
        assert_eq!(f.decode(f.encode(bits(values))), bits(cut), "{channels:#x}");
    }
    // A shared exponent: a mantissa just below 512 stays there.
    let mut e5 = super::image::texel_format(0x27, 4, false, ident, ident).unwrap();
    let just_below = [0.999_99f32, 0.501, 0.0, 1.0].map(f32::to_bits);
    assert_eq!(e5.encode(just_below)[0], 256 | 128 << 9 | 16 << 27);
    e5.toward_zero = true;
    assert_eq!(e5.encode(just_below)[0], 511 | 256 << 9 | 15 << 27);
}

/// G2552 (card #3640): the 32-bit extended range format has the numbers of the
/// wide one, blue in the low bits by its swizzle, and the two bits past them set.
#[test]
fn a_store_by_address_into_the_32_bit_extended_range_format() {
    let bgr = [2, 1, 0, 3];
    let f = super::image::texel_format(0x26, 5, false, bgr, bgr).unwrap();
    let values = [-0.5f32, 1.0, 9.0, 0.25].map(f32::to_bits);
    let word = f.encode(values)[0];
    assert_eq!(word, 1023 | 894 << 10 | 129 << 20 | 3 << 30);
    let back = f.decode([word, 0, 0, 0]).map(f32::from_bits);
    assert_eq!(back, [-0.5, 1.0, 639.0 / 510.0, 1.0]);
}

#[test]
fn a_load_by_address_reads_each_format_from_its_miptree_offset() {
    // `read_write` loads its image's texel and stores twice it plus the
    // thread's coordinates into the same texel: the load's conversion and
    // place, then the store's.
    let mut table = Vec::new();
    for f in &FLOAT_FORMATS {
        run("read_write", f, &mut table);
    }
    eprintln!("GZ16c loads by address:\n{}", table.join("\n"));
}

/// GZ28r: the bit order of the 16-bit packed channels with a one-bit
/// alpha, from the low bits up, as Mesa's meta copy formats give it
/// (`B5G5R5A1_UNORM` for 0x0e, `A1R5G5B5_UNORM` for 0x0d): a store of
/// opaque red, then of transparent blue, and the loads of both words.
#[test]
fn the_packed_channels_with_a_one_bit_alpha_put_their_first_channel_in_the_low_bits() {
    let one = 1.0f32.to_bits();
    let ident = [0, 1, 2, 3];
    for (channels, red_opaque, blue_clear) in [(0x0e, 0x801f, 0x7c00), (0x0d, 0x003f, 0xf800)] {
        let f = super::image::texel_format(channels, 0, false, ident, ident).unwrap();
        assert_eq!(f.bytes, 2, "{channels:#x}");
        // Components as memory channels: 0x0e's channel 3 and 0x0d's
        // channel 0 are the one-bit channel.
        let (a, c) = if channels == 0x0e {
            (3, [0, 1, 2])
        } else {
            (0, [1, 2, 3])
        };
        let mut red = [0u32; 4];
        red[c[0]] = one;
        red[a] = one;
        let mut blue = [0u32; 4];
        blue[c[2]] = one;
        assert_eq!(f.encode(red)[0], red_opaque, "{channels:#x}: red");
        assert_eq!(f.encode(blue)[0], blue_clear, "{channels:#x}: blue");
        assert_eq!(f.decode([red_opaque, 0, 0, 0]), red, "{channels:#x}");
        assert_eq!(f.decode([blue_clear, 0, 0, 0]), blue, "{channels:#x}");
    }
}
