//! The harness of multisampled stores (card GZ16e of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GD14), each sample's address
//! checked against [`Miptree::sample_offset`].
//!
//! The corpus `vmlab-hv-agx/tests/corpus/imgms.jsonl` is made by
//! `hv/scripts/agx-oracle.sh` from the GLSL of `agx-oracle/imgms/`, each
//! multisampled store lowered as Mesa's GL driver lowers it
//! (`agx-oracle/cs.c`): the bounds check of `agx_nir_lower_texture_early`,
//! which reads the image's size and sample count from its texture
//! descriptor (state slot `2n`), the index of the sample from the sideband
//! of its PBE descriptor (slot `2n + 1`, `libagx_image_texel_address`),
//! and an `imgw` of that PBE descriptor, from the texture table at the
//! uniform `heap_uniform`, at the index's place in the linear 2D image
//! 16,384 texels wide that the driver binds for the store
//! (`agx_batch_upload_pbe`). [`ms_pbe`] writes that descriptor as the
//! driver does, and [`ms_texture`] the texture descriptor.
//!
//! For each kernel: D, every instruction's line in Mesa's syntax equals
//! Mesa's disassembler's line; R, without an image by address for the
//! descriptor from the heap the translation refuses by name; E, for each
//! layout of the image, the guest memory the two ways leave is the same
//! word for word. The first way runs the SPIR-V of the GLSL on the
//! executor, with the image a storage image whose sample `s` of texel
//! `(x, y, layer)` is at `Miptree::sample_offset` from the image's address,
//! and a store past the image or its samples dropped, as Mesa's bounds
//! check drops it. The second runs the translation over the same guest
//! memory, the texture table in it: the device's part
//! (`compute::translate`) is played here, the descriptor from the heap
//! read at the offset `heap_images` traces and decoded by `decode_pbe`
//! into an image by address. A sample that Mesa's arithmetic puts anywhere
//! but at `Miptree::sample_offset` makes the two differ, and each word the
//! second way changes is checked to be a sample the first way wrote. The
//! index arithmetic is also checked directly: the sideband read back from
//! the descriptor, the index computed as `libagx_image_texel_address`
//! computes it, against `Miptree::sample_offset`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use vmlab_hv_agx::exec::{self, Grid};
use vmlab_hv_agx::isa::{Kind, Op};
use vmlab_hv_agx::program::Program;
use vmlab_hv_agx::translate::{
    Bindings, HEAP_IMAGE_SLOT, SWIZZLE_ONE, SWIZZLE_ZERO, Stage, heap_images, translate,
};

use super::cmdbuf::by_name;
use super::image::{WrittenImage, decode_pbe, texel_format};
use super::image_atomic_tests::{
    Guest, GuestImage, Pack, check_disasm, corpus, global, noise, program_of, push, words,
};
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::texture::Dimension;

/// The kernels of the corpus of mesa-26.3.1 (fec8830e).
const KERNELS: usize = 6;
/// The texture table, the multisampled image and the second image of
/// `store_ms_binding1_rgba8`, as GPU addresses.
const HEAP: u64 = 0x11_0000_0000;
const IMAGE: u64 = 0x12_0000_0000;
const FLAT: u64 = 0x13_0000_0000;
/// The width of the linear 2D image of a multisampled store
/// (`AGX_TEXTURE_BUFFER_WIDTH`).
const STORE_WIDTH: u64 = 16384;

/// The format of an image of the GLSL: its descriptor's channels and type,
/// and the bytes of a sample.
#[derive(Clone, Copy, Debug)]
struct Format {
    channels: u64,
    kind: u64,
    bytes: u32,
}

fn format(qualifier: &str) -> Format {
    let (channels, kind, bytes) = match qualifier {
        "rgba8" => (0x28, 0, 4),
        "r32ui" => (0x21, 2, 4),
        "rgba16f" => (0x32, 4, 8),
        "rgba32f" => (0x38, 4, 16),
        q => panic!("a format {q}"),
    };
    Format {
        channels,
        kind,
        bytes,
    }
}

/// The image named `name` of the GLSL: its binding, whether it is an
/// array, and its format, from `layout(<format>, binding = <n>) ... <type>
/// <name>;`.
fn image_of(glsl: &str, name: &str) -> Option<(u32, bool, Format)> {
    let line = glsl.lines().find(|l| l.contains(&format!(" {name};")))?;
    let inner = line.split('(').nth(1)?.split(')').next()?;
    let qualifier = inner.split(',').next()?.trim();
    let binding = inner.split("binding = ").nth(1)?.trim().parse().ok()?;
    Some((binding, line.contains("MSArray"), format(qualifier)))
}

/// The layouts a multisampled image is run in: each holds the global size
/// of the kernels (16 by 8, two layers of an array), in 4 and in 2
/// samples, across more than one tile where the element allows it. A
/// twiddled image of more than 16 bytes a pixel, all its samples, has no
/// layout (`Miptree::new`).
fn layouts(arrayed: bool, bytes: u32) -> Vec<(String, Shape)> {
    let s = |tiling, width, height, layers, samples| Shape {
        tiling,
        element: Element::pixel(bytes),
        width,
        height,
        layers,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples,
    };
    let mut out = Vec::new();
    if arrayed {
        out.push((
            "GPU-tiled 16x8, 2 layers, 4 samples",
            s(Tiling::Gpu, 16, 8, 2, 4),
        ));
        let mut p = s(Tiling::Gpu, 20, 9, 2, 2);
        p.page_aligned_layers = true;
        out.push(("GPU-tiled 20x9, 2 page-aligned layers, 2 samples", p));
    } else {
        out.push(("GPU-tiled 16x8, 4 samples", s(Tiling::Gpu, 16, 8, 1, 4)));
        out.push(("GPU-tiled 70x40, 2 samples", s(Tiling::Gpu, 70, 40, 1, 2)));
        out.push(("GPU-tiled 130x9, 4 samples", s(Tiling::Gpu, 130, 9, 1, 4)));
        if bytes * 4 <= 16 {
            out.push(("twiddled 16x8, 4 samples", s(Tiling::Twiddled, 16, 8, 1, 4)));
        }
        if bytes * 2 <= 16 {
            out.push(("twiddled 32x8, 2 samples", s(Tiling::Twiddled, 32, 8, 1, 2)));
        }
    }
    out.into_iter().map(|(w, s)| (w.to_string(), s)).collect()
}

/// The texture descriptor of the multisampled image `tree` at `address`,
/// as the driver writes it for a view of the whole image: what the bounds
/// check reads (`libagx_txs`, `libagx_texture_samples`).
fn ms_texture(tree: &Miptree, f: Format, address: u64, arrayed: bool) -> Vec<u8> {
    let sh = &tree.shape;
    let tiling = match sh.tiling {
        Tiling::Linear => 0,
        Tiling::Twiddled => 1,
        Tiling::Gpu => 2,
    };
    by_name("Texture").pack(&[
        ("Dimension", if arrayed { 8 } else { 4 }),
        ("Layout", tiling),
        ("Channels", f.channels),
        ("Type", f.kind),
        ("Swizzle R", 0),
        ("Swizzle G", 1),
        ("Swizzle B", 2),
        ("Swizzle A", 3),
        ("Width", u64::from(sh.width)),
        ("Height", u64::from(sh.height)),
        ("Samples", u64::from(sh.samples == 4)),
        ("Address", address),
        ("Depth", u64::from(sh.layers)),
        ("Page-aligned layers", u64::from(sh.page_aligned_layers)),
    ])
}

/// The PBE descriptor of a store into the multisampled image `tree` at
/// `address`, as `agx_batch_upload_pbe` writes it: a linear 2D image
/// [`STORE_WIDTH`] samples wide over the image's samples from the view's
/// level, and in the sideband the aligned width of the level in pixels,
/// the log2 of the samples, the tile and the layer stride.
fn ms_pbe(tree: &Miptree, f: Format, address: u64) -> Vec<u8> {
    let lv = &tree.levels[0];
    let samples = tree.size / u64::from(f.bytes);
    by_name("PBE").pack(&[
        ("Dimension", 2),
        ("Layout", 0),
        ("Channels", f.channels),
        ("Type", f.kind),
        ("Swizzle R", 0),
        ("Swizzle G", 1),
        ("Swizzle B", 2),
        ("Swizzle A", 3),
        ("Width", STORE_WIDTH),
        ("Height", samples.div_ceil(STORE_WIDTH)),
        ("Buffer", address + lv.offset),
        ("Stride", STORE_WIDTH * u64::from(f.bytes) - 4),
        (
            "Aligned width MSAA (sw)",
            u64::from(lv.width.next_multiple_of(lv.tile.0)),
        ),
        (
            "Sample count log2 (sw)",
            u64::from(tree.shape.samples.trailing_zeros()),
        ),
        ("Tile width (sw)", u64::from(lv.tile.0)),
        ("Tile height (sw)", u64::from(lv.tile.1)),
        ("Layer stride (sw)", tree.layer_stride),
    ])
}

/// The index of sample `s` of texel (`x`, `y`, `layer`) from the sideband
/// of the PBE descriptor `pbe`, as `libagx_image_texel_address` computes
/// it for a multisampled image (read for facts under D3): the pixel's
/// place in the tiles of the aligned width, the layers' pixels, shifted by
/// the log2 of the samples, plus the sample.
fn sideband_index(pbe: &[u8], bytes: u32, x: u32, y: u32, layer: u32, s: u32) -> u64 {
    let d = by_name("PBE").unpack(pbe).unwrap();
    let (tw, th) = (d.get("Tile width (sw)"), d.get("Tile height (sw)"));
    let aligned = d.get("Aligned width MSAA (sw)");
    let log2 = d.get("Sample count log2 (sw)");
    let (x, y) = (u64::from(x), u64::from(y));
    let spread = |v: u64| (0..16).fold(0, |a, b| a | ((v >> b) & 1) << (2 * b));
    let within = spread(x % tw) | spread(y % th) << 1;
    let mut px = (y - y % th) * aligned + (x - x % tw) * th + within;
    px += u64::from(layer) * ((d.get("Layer stride (sw)") / u64::from(bytes)) >> log2);
    (px << log2) + u64::from(s)
}

/// The state slots of `program`'s `imgw`s through a slot.
fn state_slots(program: &Program) -> BTreeSet<u32> {
    program
        .preamble
        .iter()
        .flatten()
        .chain(&program.main)
        .filter(|i| i.op == Op::Imgw && i.srcs[2].kind == Kind::Ts)
        .map(|i| i.srcs[2].value as u32)
        .collect()
}

#[test]
fn a_multisampled_store_puts_each_sample_at_its_miptree_sample_offset() {
    let corpus = corpus("imgms.jsonl");
    assert_eq!(corpus.len(), KERNELS, "the corpus of mesa-26.3.1");
    let mut table = Vec::new();
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let glsl = p["glsl"].as_str().unwrap();
        let program = program_of(p);
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);
        assert_eq!(p["heap_uniform"], 0, "{name}: the texture table's uniform");
        let local: Vec<u32> = p["local"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        let local = [local[0], local[1], local[2]];
        let global = global(glsl);
        let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
        let (binding, arrayed, f) = image_of(glsl, "img").expect("an image named img");
        let flat = image_of(glsl, "flat_img");

        // The descriptor from the heap: the PBE slot of the image, traced
        // to an offset in the texture table.
        let heap = heap_images(&program).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(heap.len(), 1, "{name}: one PBE descriptor from the heap");
        let h = heap[0];
        assert_eq!(
            (h.base, h.offset, h.slot),
            (0, (2 * binding + 1) * 24, HEAP_IMAGE_SLOT),
            "{name}: the PBE slot of binding {binding}"
        );
        let slots = state_slots(&program);
        assert_eq!(
            slots.iter().copied().collect::<Vec<_>>(),
            flat.map(|(b, _, _)| 2 * b + 1)
                .into_iter()
                .collect::<Vec<_>>(),
            "{name}: the stores through a state slot"
        );
        let plain = Bindings {
            local_size: local,
            ..Bindings::default()
        };
        let e = translate(&program, Stage::Kernel, &plain).expect_err("no image by address");
        assert!(
            e.to_string()
                .contains("a PBE descriptor from the heap with no image by address")
                || !slots.is_empty(),
            "{name}: {e}"
        );

        for (layout, shape) in layouts(arrayed, f.bytes) {
            let what = format!("{name}, {layout}");
            let tree = Miptree::new(shape).unwrap_or_else(|e| panic!("{what}: {e}"));
            let samples = shape.samples;

            // The texture table: four images' pairs of descriptors, the
            // unused ones zero, as the driver uploads null descriptors.
            let mut mem: BTreeMap<u64, u32> = (0..8 * 6).map(|i| (HEAP + 4 * i, 0)).collect();
            let put = |at: u64, bytes: &[u8], mem: &mut BTreeMap<u64, u32>| {
                for (i, w) in bytes.chunks(4).enumerate() {
                    mem.insert(at + 4 * i as u64, u32::from_le_bytes(w.try_into().unwrap()));
                }
            };
            let pbe = ms_pbe(&tree, f, IMAGE);
            put(
                HEAP + u64::from(2 * binding) * 24,
                &ms_texture(&tree, f, IMAGE, arrayed),
                &mut mem,
            );
            put(HEAP + u64::from(h.offset), &pbe, &mut mem);

            // The index from the sideband against the model, directly.
            for (x, y, l, s) in [(0, 0, 0, 0), (0, 0, 0, 1), (1, 0, 0, 1), (5, 3, 0, 0)]
                .into_iter()
                .chain([
                    (15, 7, shape.layers - 1, samples - 1),
                    (3, 6, 0, samples - 1),
                ])
            {
                assert_eq!(
                    sideband_index(&pbe, f.bytes, x, y, l, s) * u64::from(f.bytes),
                    tree.sample_offset(0, l, x, y, s),
                    "{what}: sample {s} of texel ({x}, {y}, {l})"
                );
            }

            // The device's part: the descriptor read and decoded into an
            // image by address, as `compute::translate` does.
            let image = decode_pbe(&pbe).unwrap_or_else(|e| panic!("{what}: {e}"));
            let mut bindings = plain.clone();
            let a = image
                .address_image(h.slot, [0, 1, 2, 3])
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(a.layout.base, IMAGE, "{what}: the level's address");
            bindings.address_images.push(a);
            let flat_image = flat.map(|(b, _, ff)| {
                let fs = Shape {
                    samples: 1,
                    ..layouts(false, ff.bytes)[0].1
                };
                (
                    b,
                    ff,
                    WrittenImage {
                        dimension: Dimension::D2,
                        channels: ff.channels,
                        kind: ff.kind,
                        swizzle: [0, 1, 2, 3],
                        srgb: false,
                        level: 0,
                        address: FLAT,
                        shape: fs,
                    },
                )
            });
            if let Some((b, _, img)) = &flat_image {
                let a = img
                    .address_image(2 * b + 1, [0, SWIZZLE_ZERO, SWIZZLE_ZERO, SWIZZLE_ONE])
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                bindings.address_images.push(a);
            }
            let t = translate(&program, Stage::Kernel, &bindings)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(t.interface.images.is_empty(), "{what}: no storage image");
            let halves = t.interface.uniform_halves;
            assert!(halves >= 4, "{what}: the texture table's address is read");
            let mut uniforms = vec![0u32; halves.div_ceil(2) as usize];
            uniforms[0] = HEAP as u32;
            uniforms[1] = (HEAP >> 32) as u32;

            let span = tree.size.div_ceil(4) as usize;
            for (i, w) in noise(span, tree.size ^ u64::from(samples))
                .into_iter()
                .enumerate()
            {
                mem.insert(IMAGE + 4 * i as u64, w);
            }
            let mut images = vec![GuestImage {
                binding,
                tree: tree.clone(),
                level: 0,
                address: IMAGE,
                pack: Pack::Format(
                    texel_format(f.channels, f.kind, false, [0, 1, 2, 3], [0, 1, 2, 3])
                        .unwrap_or_else(|e| panic!("{what}: {e}")),
                ),
            }];
            if let Some((b, ff, img)) = &flat_image {
                let ft = img.miptree().unwrap();
                for (i, w) in noise(ft.size.div_ceil(4) as usize, 0x5a5a)
                    .into_iter()
                    .enumerate()
                {
                    mem.insert(FLAT + 4 * i as u64, w);
                }
                images.push(GuestImage {
                    binding: *b,
                    tree: ft,
                    level: 0,
                    address: FLAT,
                    pack: Pack::Format(
                        texel_format(ff.channels, ff.kind, false, [0, 1, 2, 3], [0, 1, 2, 3])
                            .unwrap(),
                    ),
                });
            }
            let before = Guest {
                words: mem,
                images,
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
            let mut ours = before.clone();
            ours.images.clear();
            exec::dispatch(
                &t.spirv,
                &Grid {
                    groups,
                    local,
                    limit: None,
                },
                &uniforms,
                &push(global),
                &mut ours,
            )
            .unwrap_or_else(|e| panic!("{what}: the translation: {e}"));

            // A sample for each thread whose sample the image has, and a
            // texel of the second image for each of the first sample.
            let layers = if arrayed { shape.layers } else { 1 };
            let expect = global[0] * global[1] * layers * samples
                + flat.map_or(0, |_| global[0] * global[1]);
            assert_eq!(
                theirs.texels.borrow().len() as u32,
                expect,
                "{what}: the samples the GLSL wrote"
            );
            let written: BTreeSet<u64> = theirs
                .texels
                .borrow()
                .iter()
                .flat_map(|a| (0..u64::from(f.bytes.div_ceil(4))).map(move |i| (a & !3) + 4 * i))
                .collect();
            for (a, w) in &ours.words {
                if *w != before.words[a] {
                    assert!(
                        written.contains(a),
                        "{what}: the translation changed {a:#x}, which holds no sample the GLSL wrote"
                    );
                }
                assert_eq!(
                    *w, theirs.words[a],
                    "{what}: the word at {a:#x}: the translation {w:#010x}, the GLSL {:#010x}",
                    theirs.words[a]
                );
            }
            table.push(format!(
                "{what}: {} samples and texels",
                theirs.texels.borrow().len()
            ));
        }
    }
    eprintln!("GZ16e multisampled stores:\n{}", table.join("\n"));
}

#[test]
fn a_multisampled_layout_is_the_layout_of_its_pixels_with_the_samples_side_by_side() {
    for (tiling, bytes, samples) in [
        (Tiling::Gpu, 4, 4),
        (Tiling::Gpu, 16, 2),
        (Tiling::Gpu, 16, 4),
        (Tiling::Twiddled, 4, 2),
    ] {
        let ms = Shape {
            samples,
            ..layouts(false, bytes)[0].1
        };
        let ms = Shape {
            width: 70,
            height: 40,
            tiling,
            ..ms
        };
        let pixels = Shape {
            element: Element::pixel(bytes * samples),
            samples: 1,
            ..ms
        };
        let (a, b) = (Miptree::new(ms).unwrap(), Miptree::new(pixels).unwrap());
        assert_eq!((a.size, a.layer_stride), (b.size, b.layer_stride));
        assert_eq!(a.host_size(), b.host_size());
        for (x, y) in [(0, 0), (1, 0), (0, 1), (69, 39), (33, 17)] {
            for s in 0..samples {
                assert_eq!(
                    a.sample_offset(0, 0, x, y, s),
                    b.offset(0, 0, x, y) + u64::from(s * bytes),
                    "{tiling:?} {bytes}x{samples}: sample {s} of ({x}, {y})"
                );
            }
        }
    }
    let one = layouts(false, 4)[0].1;
    for (shape, why) in [
        (Shape { samples: 3, ..one }, "3 samples"),
        (
            Shape {
                samples: 2,
                tiling: Tiling::Linear,
                linear_stride: 16 * 8,
                ..one
            },
            "linear",
        ),
    ] {
        assert!(Miptree::new(shape).is_err(), "{why}");
    }
}

/// GZ26b4b (N2 of #1917): the element of a 2D multisampled coordinate is
/// the sample in its low 16 bits, as in the array form. A kernel of one
/// thread stores `(1, 0, 0.5, 1)` by `imgw` of dimension `2d_ms` into pixel
/// (0, 0) of an RGBA8 image of 4 samples by address, the element after the
/// pixel `word`: sample `word & 0xffff` of the pixel is written and no
/// other word; a sample past the 4, high bits or not, writes nothing.
/// Mesa's high half is 0 (`agx_emit_image_load`, `agx_nir_lower_texture`),
/// so the mask is for other programs.
#[test]
fn the_sample_of_a_2d_multisampled_store_is_the_low_16_bits_of_its_word() {
    let hex = |s: &str| -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: 16,
        height: 16,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 4,
    };
    let image = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: IMAGE,
        shape,
    };
    let tree = Miptree::new(shape).unwrap();
    let a = image.address_image(3, [0, 1, 2, 3]).unwrap();
    let bindings = Bindings {
        local_size: [1, 1, 1],
        address_images: vec![a],
        ..Bindings::default()
    };
    for (word, sample) in [
        (0u32, Some(0)),
        (3, Some(3)),
        (0x0001_0002, Some(2)),
        (0xffff_0001, Some(1)),
        (4, None),
        (0x0001_0004, None),
    ] {
        let what = format!("word {word:#x}");
        // The pixel's coordinate in r4 and r5, `word` in r6, the colour's
        // bits in r8 to r11, and `imgw r8_r9_r10_r11, ts3, r4, 0, 2d_ms`.
        let mut code = hex("f2091004 f20d1104 7e11840a8000 7e15860a8000 6219");
        code.extend(word.to_le_bytes());
        code.extend(hex(
            "6221 0000803f 6225 00000000 6229 0000003f 622d 0000803f f121c880034c 8800",
        ));
        let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
        let store = program.main.iter().find(|i| i.op == Op::Imgw).unwrap();
        assert_eq!(
            vmlab_hv_agx::isa::enum_name(vmlab_hv_agx::isa::DIM, store.modifier("dim").unwrap()),
            Some("2d_ms")
        );
        let t =
            translate(&program, Stage::Kernel, &bindings).unwrap_or_else(|e| panic!("{what}: {e}"));
        let words: BTreeMap<u64, u32> = (0..tree.size / 4)
            .map(|i| (IMAGE + 4 * i, 0xeeee_eeee))
            .collect();
        let mut guest = Guest {
            words: words.clone(),
            images: Vec::new(),
            texels: RefCell::default(),
        };
        exec::dispatch(
            &t.spirv,
            &Grid {
                groups: [1, 1, 1],
                local: [1, 1, 1],
                limit: None,
            },
            &[],
            &push([1, 1, 1]),
            &mut guest,
        )
        .unwrap_or_else(|e| panic!("{what}: {e}"));
        let mut want = words;
        if let Some(s) = sample {
            want.insert(IMAGE + tree.sample_offset(0, 0, 0, 0, s), 0xff80_00ff);
        }
        assert!(guest.words == want, "{what}: the words of the image");
    }
}
