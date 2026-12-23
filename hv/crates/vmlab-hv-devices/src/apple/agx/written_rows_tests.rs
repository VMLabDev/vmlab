//! The record of the rows that a kernel writes (card #3010): a job that
//! copies back only the rows that its kernel recorded leaves the bytes in
//! guest memory that one leaves which copies the whole image back.
//!
//! A kernel writes a storage image of the host in two forms: `imgw` through a
//! state slot (2D, 2D array and 3D, of floats, signed and unsigned integers,
//! from registers of 32 and 16 bits), and the `imgwblk` of a kernel with an
//! imageblock (2D and 2D array). Every other store is by address, into guest
//! memory itself. The kernels are Mesa's, of `vmlab-hv-agx/tests/corpus` and of
//! `block_tests.rs`; the sizes are chosen here and come from no file of a
//! guest.

use super::cdm_tests::{Stream, img_program};
use super::fuzzing;
use super::image::WrittenImage;
use super::kernel_image_tests::{IMAGE_VA, Job};
use super::miptree::{Element, Shape, Tiling};
use super::render_tests::{CS_USC, OUT_VA, put_stream};
use super::target::{encode_texture_word, encode_uniform_word, usc};
use super::texture::Dimension;
use super::uat;

/// An image of `layers` layers or slices of `width` by `height`.
fn image(
    dimension: Dimension,
    tiling: Tiling,
    (channels, kind, bytes): Pixel,
    [width, height, layers]: [u32; 3],
) -> WrittenImage {
    let row = match tiling {
        Tiling::Linear => (width * bytes).next_multiple_of(16) + 64,
        _ => 0,
    };
    WrittenImage {
        dimension,
        channels,
        kind,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: IMAGE_VA,
        shape: Shape {
            tiling,
            element: Element::pixel(bytes),
            width,
            height,
            layers,
            mipmapped: false,
            mipmapped_z: dimension == Dimension::D3,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: row,
            linear_layer_stride: match layers {
                1 => 0,
                _ => u64::from(row * height).next_multiple_of(128),
            },
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        },
    }
}

/// The bytes of the packed form of the groups of 8 rows that `rows` rows from
/// row 0 of `layers` layers are in.
fn packed(i: &WrittenImage, rows: u32, layers: u32) -> usize {
    let rows = rows.next_multiple_of(8).min(i.shape.height);
    (i.shape.width * i.shape.element.bytes * rows * layers) as usize
}

/// The channels, the type and the bytes of a pixel of a format.
type Pixel = (u64, u64, u32);

/// Each `imgw` of the corpus: its name, its format and the threads of a group.
const STORES: [(&str, Pixel, [u32; 3]); 21] = [
    ("store_1d_rgba8", (0x28, 0, 4), [16, 1, 1]),
    ("store_1d_array_rgba8", (0x28, 0, 4), [8, 2, 1]),
    ("store_2d_array_rgba8", (0x28, 0, 4), [8, 8, 1]),
    ("store_cube_rgba8", (0x28, 0, 4), [8, 8, 1]),
    ("store_cube_array_rgba8", (0x28, 0, 4), [4, 4, 2]),
    ("store_3d_rgba8", (0x28, 0, 4), [4, 4, 2]),
    ("store_3d_r32ui", (0x21, 2, 4), [8, 4, 1]),
    ("store_2d_r32f", (0x21, 4, 4), [8, 8, 1]),
    ("store_2d_r32i", (0x21, 3, 4), [8, 8, 1]),
    ("store_2d_r32ui", (0x21, 2, 4), [8, 8, 1]),
    ("store_2d_rgba16f", (0x32, 4, 8), [8, 8, 1]),
    ("store_2d_rgba16i", (0x32, 3, 8), [8, 8, 1]),
    ("store_2d_rgba16ui", (0x32, 2, 8), [8, 8, 1]),
    ("store_2d_rgba32f", (0x38, 4, 16), [8, 8, 1]),
    ("store_2d_rgba32i", (0x38, 3, 16), [8, 8, 1]),
    ("store_2d_rgba32ui", (0x38, 2, 16), [8, 8, 1]),
    ("store_2d_rgba8", (0x28, 0, 4), [8, 8, 1]),
    ("store_2d_rgba8_snorm", (0x28, 1, 4), [8, 8, 1]),
    ("store_2d_rgba8i", (0x28, 3, 4), [8, 8, 1]),
    ("store_2d_rgba8ui", (0x28, 2, 4), [8, 8, 1]),
    ("store_binding2_rgba32f", (0x38, 4, 16), [8, 8, 1]),
];

/// Every `imgw` of the corpus, in each layout, with launches that end before,
/// at and after a group of rows and past the image: the same bytes as with
/// the whole copy, and no more rows copied than the launch writes.
#[test]
fn each_form_of_imgw_records_the_rows_it_writes() {
    for (name, format, local) in STORES {
        let (dimension, sides) = match name {
            _ if name.contains("_1d_rgba8") => (Dimension::D2, [70, 1, 1]),
            _ if name.contains("_3d_") => (Dimension::D3, [70, 90, 5]),
            _ if name.contains("array") || name.contains("cube") => {
                (Dimension::D2Array, [70, 90, 12])
            }
            _ => (Dimension::D2, [70, 90, 1]),
        };
        for tiling in [Tiling::Gpu, Tiling::Linear, Tiling::Twiddled] {
            if tiling == Tiling::Linear && dimension == Dimension::D3 {
                continue;
            }
            let i = image(dimension, tiling, format, sides);
            let mut job = Job::of(i);
            let Some(mut renderer) = job.renderer() else {
                return;
            };
            // The descriptors of image 0, and of image 2 for the kernel that
            // names that one.
            let pair = Job::descriptors(&i);
            job.write_user(OUT_VA + uat::PAGE, &[&pair[..]; 3].concat());
            job.program(img_program(name), 6);
            let z = sides[2].min(3);
            for rows in [1, 8, 9, 43, 90, 97] {
                let (threads, wrote) = match name {
                    // The row is y, which the 1D forms have none of: the
                    // array's is its layer.
                    "store_1d_rgba8" => ([40, 1, 1], (1, 1)),
                    "store_1d_array_rgba8" => ([40, rows.min(14), 1], (1, rows.min(12))),
                    _ => ([40, rows, z], (rows.min(90), z)),
                };
                job.write(
                    0,
                    &super::kernel_image_tests::pattern(job.tree.size as usize, rows),
                );
                job.launch_in(threads, local);
                let what = format!("{name}, {tiling:?}, {threads:?}");
                let parts = job.check(&mut renderer, &what);
                assert_eq!(parts.copied, packed(&i, wrote.0, wrote.1), "{what}");
            }
        }
    }
}

/// A level of an image with mipmaps, and an image that a launch loads through
/// a view of another format, whose store is recorded all the same.
#[test]
fn a_store_into_a_level_and_one_beside_a_load_in_another_format_are_recorded() {
    let mut level = image(Dimension::D2, Tiling::Gpu, (0x28, 0, 4), [300, 200, 1]);
    level.shape.mipmapped = true;
    level.level = 1;
    let mut job = Job::of(level);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    job.view(&level);
    job.program(img_program("store_2d_rgba8"), 2);
    job.launch_in([64, 20, 1], [8, 8, 1]);
    let parts = job.check(&mut renderer, "level 1");
    assert_eq!(parts.copied, 150 * 4 * 24);

    // `load_store` loads image 0 and stores image 1.
    let stored = image(Dimension::D2, Tiling::Gpu, (0x21, 2, 4), [70, 90, 1]);
    let loaded = WrittenImage {
        channels: 0x23,
        ..stored
    };
    let mut job = Job::of(stored);
    let mut renderer = job.renderer().unwrap();
    let pairs = [Job::descriptors(&loaded), Job::descriptors(&stored)].concat();
    job.write_user(OUT_VA + uat::PAGE, &pairs);
    job.program(img_program("load_store"), 4);
    job.launch_in([64, 20, 1], [8, 8, 1]);
    let parts = job.check(&mut renderer, "a load and a store of one image");
    assert_eq!(parts.copied, 70 * 4 * 24);
}

/// The main part of Mesa's compute blit, as `block_tests.rs` of
/// `vmlab-hv-agx` has it, and its `imgwblk` made one into layer 3 of a 2D
/// array.
const BLIT: &str = "f2051004 f2091104 0e05c28658000000 0e09c4a658000000 be8d0a242400 \
                    3a91c602198c0100 be8d0a442400 3a95c622198e0100 3111480000620f01 \
                    f20d3000 f2213100 7e2486088000 7e2690088000 3800 09111204f8048000 \
                    6800 1202d0600cd0604c 62000000 5208c1000000 0e0d446658000000 \
                    0e09424658000000 620500000000 b1848480024a00000a00 520e00000000 8800";
const TO_IMAGE: &str = "b1848480024a00000a00";
const TO_LAYER_3: &str = "621103000000 b1848480024b00000a00";

fn hex(program: &str) -> Vec<u8> {
    let digits: String = program.split_whitespace().collect();
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect()
}

/// The `imgwblk` of a kernel with an imageblock records the rows of the block
/// that are inside the image, wherever the block is, in a 2D image and in a
/// layer of an array; a block outside the image writes and copies nothing.
#[test]
fn each_form_of_imgwblk_records_the_rows_it_writes() {
    let (words, set) = (CS_USC, OUT_VA + uat::PAGE);
    for (layers, code) in [(1, BLIT.into()), (5, BLIT.replace(TO_IMAGE, TO_LAYER_3))] {
        for tiling in [Tiling::Gpu, Tiling::Linear, Tiling::Twiddled] {
            let dimension = match layers {
                1 => Dimension::D2,
                _ => Dimension::D2Array,
            };
            let i = image(dimension, tiling, (0x28, 0, 4), [150, 170, layers]);
            let mut job = Job::of(i);
            let Some(mut renderer) = job.renderer() else {
                return;
            };
            // The texture that the blit samples, in the image's pages behind it.
            let from = WrittenImage {
                address: IMAGE_VA + 600 * uat::PAGE,
                ..image(Dimension::D2, Tiling::Gpu, (0x28, 0, 4), [64, 64, 1])
            };
            job.write(
                600 * uat::PAGE as usize,
                &super::kernel_image_tests::pattern(4 * 64 * 64, 9),
            );
            job.write_user(set, &Job::descriptors(&from)[..24]);
            job.write_user(set + 0x40, &Job::descriptors(&i)[24..]);
            let sampler = super::cmdbuf::by_name("Sampler");
            let sampler = sampler.pack(&[("Maximum LOD", 0), ("Maximum anisotropy", 1)]);
            job.write_user(set + 0x100, &sampler);
            let mut samplers = encode_texture_word(1, 1, set + 0x100);
            samplers[0] = usc::SAMPLER;
            // The layout of the 32 by 32 imageblock.
            let mut list = vec![usc::SHARED, 0x01 | (0x2f << 2), 0x10, 0x10];
            list.extend(encode_texture_word(0, 1, set));
            list.extend(encode_texture_word(2, 1, set + 0x40));
            list.extend(samplers);
            list.extend(encode_uniform_word(0, 20, set + 0x200));
            list.extend([usc::SHADER, 0]);
            list.extend(((words + 0x80 - fuzzing::UVA) as u32).to_le_bytes());
            list.extend([usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
            job.write_user(words, &list);
            job.write_user(words + 0x80, &hex(&code));
            job.launch_in([64, 32, 1], [32, 32, 1]);
            // The place of the grid's first pixel, and the groups of 8 rows
            // that the block's 32 rows are in.
            for (x, y, groups) in [
                (0, 0, 4),
                (16, 8, 4),
                (3, 77, 5),
                (120, 150, 20u32.div_ceil(8) + 1),
                (0, 169, 1),
            ] {
                let mut uniforms = [0u32; 10];
                (uniforms[2], uniforms[3]) = (x, y);
                // A move of half a pixel, and the scale of 64 pixels.
                (uniforms[6], uniforms[7]) = (0.0078125f32.to_bits(), 0.0078125f32.to_bits());
                (uniforms[8], uniforms[9]) = (0.015625f32.to_bits(), 0.015625f32.to_bits());
                let uniforms: Vec<u8> = uniforms.iter().flat_map(|w| w.to_le_bytes()).collect();
                job.write_user(set + 0x200, &uniforms);
                let what = format!("imgwblk, {layers} layers, {tiling:?}, at ({x}, {y})");
                let parts = job.check(&mut renderer, &what);
                let last = 170u32.div_ceil(8);
                let first = y / 8;
                let rows = ((first + groups).min(last) * 8).min(170) - first * 8;
                assert_eq!(parts.copied, (150 * 4 * rows) as usize, "{what}");
            }
            // Past the last row.
            let mut uniforms = [0u8; 40];
            uniforms[12..16].copy_from_slice(&170u32.to_le_bytes());
            job.write_user(set + 0x200, &uniforms);
            let before = job.read();
            let (_, parts) = job.run(&mut renderer);
            assert_eq!((parts.copied, parts.stored), (0, 0));
            assert!(job.read() == before);
        }
    }
}

/// Launches of one job before one wait, and launches that run as they are
/// recorded, whose threads can save themselves (#1912): the flags of all
/// count, and are gone in the next job.
#[test]
fn the_rows_of_every_launch_of_a_job_are_copied_back() {
    for save in [false, true] {
        let i = image(Dimension::D2, Tiling::Gpu, (0x32, 4, 8), [150, 170, 1]);
        let mut job = Job::of(i);
        let Some(mut renderer) = job.renderer() else {
            return;
        };
        if save {
            renderer.set_save_always();
        }
        job.view(&i);
        job.program(img_program("read_write"), 2);
        let mut s = Stream::new();
        s.first_barrier();
        let mut launches = Vec::new();
        for rows in [100, 9, 60] {
            launches.push((s.words.len(), CS_USC - fuzzing::UVA));
            s.direct([64, rows, 1], [8, 8, 1]).barrier();
        }
        s.terminate();
        put_stream(&job.scene, s.words.clone(), &launches);
        let parts = job.check(&mut renderer, "three launches");
        assert_eq!(parts.copied, 150 * 8 * 104, "save {save}");
        job.launch_in([64, 3, 1], [8, 8, 1]);
        let parts = job.check(&mut renderer, "one launch after them");
        assert_eq!(parts.copied, 150 * 8 * 8, "save {save}");
    }
}

/// A small image has no record: its whole copy goes behind the launch, in the
/// one submission.
#[test]
fn a_small_image_is_copied_whole() {
    let i = image(Dimension::D2, Tiling::Gpu, (0x28, 0, 4), [70, 90, 1]);
    let mut job = Job::of(i);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    renderer.record_from(Some(super::vulkan::RECORD_FROM_BYTES));
    job.view(&i);
    job.program(img_program("store_2d_rgba8"), 2);
    job.launch_in([64, 8, 1], [8, 8, 1]);
    let parts = job.check(&mut renderer, "a small image");
    assert_eq!(parts.copied, 70 * 90 * 4);
}

/// Note N1 of the review of #3001: a new image that the host has no memory for
/// drops the images kept for later jobs and is tried once more; with none
/// kept, or a second refusal, the job fails, and the next one works.
#[test]
fn an_image_that_the_host_refuses_is_tried_again_without_the_kept_ones() {
    let at = |n: u64| WrittenImage {
        address: IMAGE_VA + n * 32 * uat::PAGE,
        ..image(Dimension::D2, Tiling::Gpu, (0x28, 0, 4), [70, 90, 1])
    };
    let mut job = Job::of(at(0));
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    job.program(img_program("store_2d_rgba8"), 2);
    job.launch_in([64, 40, 1], [8, 8, 1]);
    for n in [1, 2] {
        job.view(&at(n));
        job.run(&mut renderer);
    }
    assert_eq!(renderer.kept_images(), Some(2));
    job.view(&at(0));
    renderer.refuse_images(1);
    job.check(&mut renderer, "the second try");
    assert_eq!(renderer.refuse_images(0), 0, "the first try was refused");
    assert_eq!(renderer.kept_images(), Some(1));

    // Two refusals: the kept image goes, and the job fails by name.
    job.view(&at(1));
    renderer.refuse_images(2);
    let e = job.try_run(&mut renderer).unwrap_err();
    assert!(e.contains("no memory for an image (a test)"), "{e}");
    assert_eq!(renderer.kept_images(), Some(0));
    // One, with none kept: no second try.
    renderer.refuse_images(1);
    job.try_run(&mut renderer).unwrap_err();
    assert_eq!(renderer.refuse_images(0), 0);
    // The image holds what this kernel stored before: give it other bytes.
    job.view(&at(0));
    let other = super::kernel_image_tests::pattern(job.tree.size as usize, 1);
    job.write(0, &other);
    assert_eq!(job.check(&mut renderer, "the job after them").kept, 0);
}

/// A render target whose last tiles run past its last pixel (a leftover of
/// #2973): the pass reads and writes nothing behind that pixel, so it works
/// where the next page does not map, as a texture of the same image does.
#[test]
fn a_render_target_reaches_no_byte_past_its_last_pixel() {
    use super::target::{Format, Layout, Target};
    use super::vulkan::Program;
    let i = image(Dimension::D2, Tiling::Gpu, (0x28, 0, 4), [40, 20, 1]);
    let job = Job::of(i);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    let mut target = Target::plain(0, Format::Rgba8Unorm, Layout::GpuTiled, 40, 20, 0);
    // Two tiles of 32 by 32 pixels, the last pixel in the second.
    assert_eq!((target.span(), target.reach(false)), (8192, 6272));
    let end = IMAGE_VA + super::kernel_image_tests::IMAGE_PAGES * uat::PAGE;
    target.address = end - 6400;
    job.write_user(target.address, &[0x5a; 6400]);
    let mut users = job.begin();
    let mut byte = [0];
    users.read(fuzzing::VM_SLOT, end, &mut byte).unwrap_err();
    let program = Program::Test { word: IMAGE_VA };
    renderer
        .render_with(&mut users, fuzzing::VM_SLOT, &[target], program)
        .unwrap();
    let mut after = [0; 6400];
    users
        .read(fuzzing::VM_SLOT, target.address, &mut after)
        .unwrap();
    assert!(after[..4] != [0x5a; 4] && after[6268..6272] != [0x5a; 4]);
    assert_eq!(after[6272..], [0x5a; 128]);
}
