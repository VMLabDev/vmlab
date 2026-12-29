//! Tests of the imageblock of a kernel (GZ18c): the main part of Mesa's
//! compute blit as the GL driver launched it in the guest under dEQP's
//! transform feedback cases (`measure/gz18c/` of `phase-asahi`), run by
//! the executor over two groups of 32 by 32.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::exec::{self, DeviceMemory, Grid, Sample};
use crate::isa::Op;
use crate::program::from_parts;
use crate::translate::{
    Bindings, Class, Imageblock, KERNEL_PUSH_BYTES, Stage, TEXTURE_BINDING, translate,
};

/// The main part of the blit, as the guest's Mesa 26.3.1 wrote it: the
/// pixel at the thread's place in the grid plus `u4`, `u5`, sampled at
/// that place scaled by `u8`, `u9` and moved by `u6`, `u7`, stored into the
/// block at the thread's place in its group (`st_tile` with explicit
/// coordinates, u8norm), a barrier, and from thread (0, 0) the block
/// written into the image of ts2 at the place plus `u2`, `u3` (`imgwblk`).
const BLIT: &str = "f2051004 f2091104 0e05c28658000000 0e09c4a658000000 be8d0a242400 \
                    3a91c602198c0100 be8d0a442400 3a95c622198e0100 3111480000620f01 \
                    f20d3000 f2213100 7e2486088000 7e2690088000 3800 09111204f8048000 \
                    6800 1202d0600cd0604c 62000000 5208c1000000 0e0d446658000000 \
                    0e09424658000000 620500000000 b1848480024a00000a00 520e00000000 8800";

fn code() -> Vec<u8> {
    hex(BLIT)
}

fn hex(program: &str) -> Vec<u8> {
    program
        .split_whitespace()
        .flat_map(|w| {
            (0..w.len())
                .step_by(2)
                .map(move |i| u8::from_str_radix(&w[i..i + 2], 16).unwrap())
        })
        .collect()
}

/// The image the blit writes: 40 by 30, so that part of each block is
/// past it.
const EXTENT: [u32; 2] = [40, 30];
/// `u2`, `u3`: where the grid's first pixel lands in the image.
const AT: [u32; 2] = [16, 8];

fn bindings(imageblock: bool) -> Bindings {
    Bindings {
        local_size: [32, 32, 1],
        textures: vec![(0, Class::Float)],
        images: vec![(2, Class::Float)],
        imageblock: imageblock.then(|| Imageblock {
            size: [32, 32],
            extents: vec![(2, EXTENT)],
            levels: Vec::new(),
        }),
        ..Bindings::default()
    }
}

/// The texture unit's answer: the coordinate it was asked, and two
/// constants.
fn answer(q: &Sample) -> [u32; 4] {
    [
        q.coord[0].to_bits(),
        q.coord[1].to_bits(),
        0.25f32.to_bits(),
        1.0f32.to_bits(),
    ]
}

#[derive(Default)]
struct Device {
    asked: RefCell<Vec<Sample>>,
    writes: HashMap<(u32, u32), [u32; 4]>,
    twice: usize,
    words: Vec<(u64, u32)>,
}

impl DeviceMemory for Device {
    fn read(&self, _: u64) -> Option<u32> {
        None
    }
    fn write(&mut self, at: u64, value: u32) -> bool {
        self.words.push((at, value));
        true
    }
    fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
        self.asked.borrow_mut().push(q.clone());
        Some(answer(q))
    }
    fn write_texel(&mut self, _: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        if self.writes.insert((coord[0], coord[1]), texel).is_some() {
            self.twice += 1;
        }
        true
    }
}

#[test]
fn the_compute_blit_writes_each_block_into_the_image_inside_its_extent() {
    let program = from_parts(&code(), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings(true)).unwrap();
    // u2 to u9: the place in the image, no block offset, a move of half a
    // pixel and a scale of 1.
    let mut uniforms = vec![0u32; 10];
    uniforms[2] = AT[0];
    uniforms[3] = AT[1];
    uniforms[6] = 0.5f32.to_bits();
    uniforms[7] = 0.5f32.to_bits();
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    for (c, g) in [64u32, 32, 1].into_iter().enumerate() {
        push[4 + 2 * c] = g;
    }
    let grid = Grid {
        groups: [2, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    let mut device = Device::default();
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    assert_eq!(device.asked.borrow().len(), 64 * 32, "one sample a thread");
    assert!(
        device.asked.borrow().iter().all(|q| q.lod == Some(0.0)),
        "the blit samples level 0 of its view"
    );
    assert_eq!(device.twice, 0, "no texel written twice");
    for y in 0..EXTENT[1] {
        for x in 0..EXTENT[0] {
            let got = device.writes.get(&(x, y));
            if x < AT[0] || y < AT[1] {
                assert_eq!(got, None, "({x}, {y}) is before the grid");
                continue;
            }
            let (gx, gy) = (x - AT[0], y - AT[1]);
            let want = [
                (gx as f32 + 0.5).to_bits(),
                (gy as f32 + 0.5).to_bits(),
                0.25f32.to_bits(),
                1.0f32.to_bits(),
            ];
            assert_eq!(got, Some(&want), "({x}, {y})");
        }
    }
    // Every write is inside the image: (40 - 16) by (30 - 8) of them.
    assert_eq!(device.writes.len(), 24 * 22);
}

/// G2064 (card #3484): a sampler has the class of the textures sampled through
/// it, and none where they are of two. The blit samples ts0 through ss0. The
/// second sample, of ts1, is our own edit of the first.
#[test]
fn a_sampler_has_the_class_of_its_textures() {
    let mut bindings = bindings(true);
    bindings.textures.push((1, Class::Uint));
    let class = |code: &str| {
        let program = from_parts(&hex(code), None).unwrap();
        let t = translate(&program, Stage::Kernel, &bindings).unwrap();
        assert_eq!(t.interface.samplers.len(), 1);
        t.interface.samplers[0].class
    };
    assert_eq!(class(BLIT), Some(Class::Float));
    let sample = "3111480000620f01";
    let two = BLIT.replace(sample, &format!("{sample} 3800 3111480001620f01"));
    assert_eq!(class(&two), None);
}

#[test]
fn st_tile_and_imgwblk_need_the_imageblock_in_a_kernel() {
    let program = from_parts(&code(), None).unwrap();
    let e = translate(&program, Stage::Kernel, &bindings(false)).unwrap_err();
    assert!(
        e.to_string().contains("implicit level") || e.to_string().contains("no imageblock"),
        "{e}"
    );
}

/// R1 (card #2944): an `imgwblk` of a tile offset at which the kernel stores
/// no block is refused with both offsets. The 64 of an `st_tile` is its bit 34,
/// not a place in the tile (G524, card #3046, and G2561, card #3640): the blit
/// with that bit is the module of the blit without it, whatever bits 67 and 68
/// of the `imgwblk` are. A store at 65 is one at 1. G2833 (card #3680): with bits
/// 67 and 68 clear the `imgwblk` holds its offset.
#[test]
fn an_imgwblk_writes_the_block_whose_st_tile_names_its_pixel_or_not() {
    let run = |st_tile: &str, imgwblk: &str| {
        let blit = BLIT
            .replace("09111204f8048000", st_tile)
            .replace("b1848480024a00000a00", imgwblk);
        let program = from_parts(&hex(&blit), None).unwrap();
        translate(&program, Stage::Kernel, &bindings(true))
            .map(|t| t.spirv)
            .map_err(|e| e.to_string())
    };
    const MESA: [&str; 2] = ["09111204f8048000", "b1848480024a00000a00"];
    const AT_64: &str = "09111204fc048000";
    const AT_65: &str = "09111214fc048000";
    const CHANGED: &str = "b1848480024a00001200";
    const CLEAR: &str = "b1808480024a00000200";
    const CLEAR_AT_2: &str = "b1848480024a00000200";
    let mesa = run(MESA[0], MESA[1]).unwrap();
    assert_eq!(run(AT_64, CLEAR).unwrap(), mesa);
    assert_eq!(run(AT_64, CHANGED), run(MESA[0], CHANGED));
    assert!(run(MESA[0], CHANGED).is_ok());
    assert_eq!(run(AT_64, MESA[1]).unwrap(), mesa);
    let e = run(MESA[0], CLEAR_AT_2).unwrap_err();
    assert!(
        e.contains("tile offset 2, where the kernel stores none"),
        "{e}"
    );
    let e = run(AT_65, CHANGED).unwrap_err();
    let want = "tile offset 0, where the kernel stores none: it stores at [1]";
    assert!(e.contains(want), "{e}");
}

/// G2054, G2059 (card #3484), mark TR: the level of an `imgwblk` in `r5h`,
/// which a `mov` before it copies from `u0h`. A constant is the module's to
/// know. The image of ts2 has a level 1 of half the sides, at a slot of its own:
/// each block goes to the level that the thread names, and at a level past
/// them nothing is written and the thread sets the word
/// [`STATUS_LEVEL`](crate::translate::STATUS_LEVEL) by which the renderer
/// refuses the job.
#[test]
fn a_block_goes_to_the_level_its_thread_names_and_a_level_past_them_refuses_the_job() {
    const STATUS: u64 = 0x5000;
    const LATER: u32 = 3;
    #[derive(Default)]
    struct Watched {
        texels: HashMap<u32, usize>,
        words: Vec<(u64, u32)>,
    }
    impl DeviceMemory for Watched {
        fn read(&self, _: u64) -> Option<u32> {
            None
        }
        fn write(&mut self, at: u64, value: u32) -> bool {
            self.words.push((at, value));
            true
        }
        fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
            Some(answer(q))
        }
        fn write_texel(&mut self, image: u32, _: [u32; 3], _: [u32; 4]) -> bool {
            *self.texels.entry(image).or_default() += 1;
            true
        }
    }
    let mut bindings = bindings(true);
    bindings.images.push((LATER, Class::Float));
    let block = bindings.imageblock.as_mut().unwrap();
    block.extents.push((LATER, EXTENT.map(|n| n / 2)));
    block.levels.push((2, vec![LATER]));
    let grid = Grid {
        groups: [2, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    for (c, g) in [64u32, 32, 1].into_iter().enumerate() {
        push[4 + 2 * c] = g;
    }
    push[(crate::translate::PUSH_STATUS / 4) as usize] = STATUS as u32;
    let first = |n: usize| (2, n);
    let later = |n: usize| (LATER, n);
    // `mov r5h, u0h`, `mov r5h, 0`, `mov r5h, 1`, with the level in `u0h`. The
    // grid starts at 16, 8 of the level: 24 by 22 of level 0 are after it, and
    // 4 by 7 of level 1.
    for (mov, level, written, refused) in [
        ("7e1601098000", 0u32, Some(first(24 * 22)), false),
        ("7e1601098000", 1, Some(later(4 * 7)), false),
        ("7e1601098000", 2, None, true),
        ("7e1601098000", 0x100, None, true),
        ("7e1601098000", 0xffff, None, true),
        ("7e1600088000", 9, Some(first(24 * 22)), false),
        ("7e1601088000", 9, Some(later(4 * 7)), false),
    ] {
        let write = format!("{mov} b184840b024a00000a00");
        let blit = BLIT.replace("b1848480024a00000a00", &write);
        let program = from_parts(&hex(&blit), None).unwrap();
        let t = translate(&program, Stage::Kernel, &bindings).unwrap();
        let mut uniforms = vec![0u32; 10];
        uniforms[0] = level << 16;
        uniforms[2] = AT[0];
        uniforms[3] = AT[1];
        uniforms[8] = 1.0f32.to_bits();
        uniforms[9] = 1.0f32.to_bits();
        let mut device = Watched::default();
        exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
        let word = (STATUS + crate::translate::STATUS_LEVEL, 1);
        assert_eq!(device.words.contains(&word), refused, "{mov}, {level:#x}");
        assert!(
            device.words.iter().all(|w| *w == word),
            "{:?}",
            device.words
        );
        let binding = |slot: u32| {
            let image = t.interface.images.iter().find(|i| i.slot == slot);
            image.unwrap().binding
        };
        let want: HashMap<u32, usize> = written
            .into_iter()
            .map(|(slot, n)| (binding(slot), n))
            .collect();
        assert_eq!(device.texels, want, "{mov}, {level:#x}");
    }
    // The constant level 2, which the image does not have.
    let program = from_parts(
        &hex(&BLIT.replace("b1848480024a00000a00", "b1848482024a00000a00")),
        None,
    )
    .unwrap();
    let e = translate(&program, Stage::Kernel, &bindings).unwrap_err();
    assert!(e.to_string().contains("only level 0 to 1"), "{e}");
}

/// GZ28: the copy kernel of Mesa's Vulkan driver writes its block into a
/// 2D array, the layer in the third register of the coordinate. The blit
/// above with its `imgwblk` made `2d_array` and `r4` (the third register
/// after `r2`, `r3`) set to layer 3 before it writes every texel into that
/// layer at the places of the 2D blit. G2067 (card #3484), mark TR: made `3d`,
/// into that slice.
#[test]
fn a_block_written_into_a_2d_array_lands_in_the_layer_of_its_third_coordinate() {
    lands_in_the_layer("621103000000 b1848480024b00000a00");
}

#[test]
fn a_block_written_into_a_3d_image_lands_in_the_slice_of_its_third_coordinate() {
    lands_in_the_layer("621103000000 b1848480024d00000a00");
}

fn lands_in_the_layer(imgwblk: &str) {
    let code = hex(&BLIT.replace("b1848480024a00000a00", imgwblk));
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings(true)).unwrap();
    let mut uniforms = vec![0u32; 10];
    uniforms[2] = AT[0];
    uniforms[3] = AT[1];
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    for (c, g) in [64u32, 32, 1].into_iter().enumerate() {
        push[4 + 2 * c] = g;
    }
    let grid = Grid {
        groups: [2, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    #[derive(Default)]
    struct Layers {
        writes: HashMap<[u32; 3], [u32; 4]>,
    }
    impl DeviceMemory for Layers {
        fn read(&self, _: u64) -> Option<u32> {
            None
        }
        fn write(&mut self, _: u64, _: u32) -> bool {
            false
        }
        fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
            Some(answer(q))
        }
        fn write_texel(&mut self, _: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
            self.writes.insert(coord, texel);
            true
        }
    }
    let mut device = Layers::default();
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    assert_eq!(device.writes.len(), 24 * 22, "every write inside the image");
    assert!(
        device.writes.keys().all(|c| c[2] == 3),
        "every texel in layer 3: {:?}",
        device.writes.keys().find(|c| c[2] != 3)
    );
    assert!(device.writes.contains_key(&[AT[0], AT[1], 3]));
    let last = [EXTENT[0] - 1, EXTENT[1] - 1, 3];
    assert!(device.writes.contains_key(&last));
}

/// A kernel's block into an image of another dimension is still refused
/// by name.
#[test]
fn a_block_written_into_a_cube_is_refused_by_name() {
    // dim 6 (cube): the low bits of the dimension field are 6.
    let code = hex(&BLIT.replace("b1848480024a00000a00", "b1848480024e00000a00"));
    let program = from_parts(&code, None).unwrap();
    let e = translate(&program, Stage::Kernel, &bindings(true)).unwrap_err();
    assert!(
        e.to_string().contains("other than 2D, a 2D array or 3D"),
        "{e}"
    );
}

/// GZ28: the copy kernel of Mesa's Vulkan driver sets the tile offset of
/// its `imgwblk` before the `if` around it, where every thread runs. The
/// blit above with its coordinate and its `ldimm r1, 0` moved before that
/// `if` translates and writes the same texels; the same `ldimm` inside an
/// `if` of its own is not known after that `if`'s `pop_exec`.
#[test]
fn a_tile_offset_set_before_the_if_around_the_imgwblk_is_known() {
    const TAIL: &str = "62000000 5208c1000000 0e0d446658000000 0e09424658000000 \
                        620500000000 b1848480024a00000a00";
    let tail = TAIL.split_whitespace().collect::<Vec<_>>().join(" ");
    let blit = BLIT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(blit.contains(&tail));
    let moved = blit.replace(
        &tail,
        "62000000 0e0d446658000000 0e09424658000000 620500000000 5208c1000000 \
         b1848480024a00000a00",
    );
    let program = from_parts(&hex(&moved), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings(true)).unwrap();
    let mut uniforms = vec![0u32; 10];
    uniforms[2] = AT[0];
    uniforms[3] = AT[1];
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    for (c, g) in [64u32, 32, 1].into_iter().enumerate() {
        push[4 + 2 * c] = g;
    }
    let grid = Grid {
        groups: [2, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    let mut device = Device::default();
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    assert_eq!(device.twice, 0);
    assert_eq!(device.writes.len(), 24 * 22);
    assert!(device.writes.contains_key(&(AT[0], AT[1])));

    let inside = blit.replace(
        &tail,
        "62000000 5208c1000000 0e0d446658000000 0e09424658000000 620500000000 \
         520e00000000 5208c1000000 b1848480024a00000a00",
    );
    let program = from_parts(&hex(&inside), None).unwrap();
    let e = translate(&program, Stage::Kernel, &bindings(true)).unwrap_err();
    assert!(e.to_string().contains("not a known constant"), "{e}");
}

/// G519 (card #3046): the tile offset of an `imgwblk` in an `if` can be the
/// nesting counter `r0l`, which is 0 in every thread that runs. The blit above
/// with that register writes the same texels. A half that the `if` wrote
/// nothing into and no constant did stays unknown.
#[test]
fn the_nesting_counter_is_the_tile_offset_0_inside_an_if() {
    const AT_R1L: &str = "b1848480024a00000a00";
    let writes = |main: &str| {
        let program = from_parts(&hex(main), None).unwrap();
        let t = translate(&program, Stage::Kernel, &bindings(true)).map_err(|e| e.to_string())?;
        let mut uniforms = vec![0u32; 10];
        uniforms[2] = AT[0];
        uniforms[3] = AT[1];
        uniforms[8] = 1.0f32.to_bits();
        uniforms[9] = 1.0f32.to_bits();
        let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
        for (c, g) in [64u32, 32, 1].into_iter().enumerate() {
            push[4 + 2 * c] = g;
        }
        let grid = Grid {
            groups: [2, 1, 1],
            local: [32, 32, 1],
            limit: None,
        };
        let mut device = Device::default();
        exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
        Ok::<_, String>(device.writes)
    };
    let mesa = writes(BLIT).unwrap();
    assert_eq!(mesa.len(), 24 * 22);
    assert_eq!(
        writes(&BLIT.replace(AT_R1L, "b1808480024a00000a00")),
        Ok(mesa)
    );
    let why = writes(&BLIT.replace(AT_R1L, "b1828480024a00000a00")).unwrap_err();
    assert!(why.contains("not a known constant"), "{why}");
}

/// GZ28n: the blit of a half-float texture, as the guest's Mesa wrote it
/// under dEQP's GLES 3 `texture_functions` (`measure/gz28n/` of
/// `phase-asahi`): the sample into 16-bit registers, the block filled by an
/// `st_tile` of `f16`, and the `imgwblk` of that block named `i16`, its
/// bits as they are.
const BLIT_F16: &str = "f2051004 f2091104 0e05c28658000000 0e09c4a658000000 be8d0a242400 \
                        3a91c602198c0100 be8d0a442400 3a95c622198e0100 3110480000620f01 \
                        f20d3000 f2193100 7e1c86088000 7e1e8c088000 3800 09100e03f8048000 \
                        6800 1202cc600ccc604c 62000000 5208c1000000 0e0d446658000000 \
                        0e09424658000000 620500000000 b1858480024a00000800 520e00000000 8800";

/// The `imgwblk` of a block an `st_tile` filled as `f16` reads it as the
/// floats it holds, though its own format is `i16`: every texel of the
/// image past the grid's place gets the sample at its place.
#[test]
fn an_i16_imgwblk_of_a_block_filled_as_f16_writes_its_floats() {
    writes_the_floats_of_its_block(BLIT_F16);
}

/// G622 (card #3097): the block of Metal's compiler, stored and written as
/// raw `i16`. The `st_tile` of our own `kernel_block_*`
/// (`hv/scripts/macos-m1-pictures`) names that format, and its halves are
/// the floats of the image, as a real M1 shows.
#[test]
fn an_i16_block_of_a_kernel_with_only_float_images_holds_half_floats() {
    writes_the_floats_of_its_block(&BLIT_F16.replace("09100e03f8048000", "09100e01f8048000"));
    // With an integer image the same halves stay integers.
    let code = BLIT_F16.replace("09100e03f8048000", "09100e01f8048000");
    let program = from_parts(&hex(&code), None).unwrap();
    let bindings = Bindings {
        images: vec![(2, Class::Uint)],
        ..bindings(true)
    };
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut device = Device::default();
    run_blit(&t.spirv, &mut device);
    let half = u32::from(0x3400u16); // 0.25
    assert!(device.writes.values().all(|w| w[2] == half));
}

/// G2065 (card #3484), mark TR: the same with raw `i32` of 32-bit registers.
/// The blit's `st_tile` (`u8norm`, bits 24 to 27) and its `imgwblk` (bits 8 and
/// 64 to 66) made `i32`. With an integer image the words stay integers.
#[test]
fn an_i32_block_of_a_kernel_with_only_float_images_holds_floats() {
    let code = BLIT
        .replace("09111204f8048000", "09111202f8048000")
        .replace("b1848480024a00000a00", "b1848480024a00000900");
    writes_the_floats_of_its_block(&code);
    let program = from_parts(&hex(&code), None).unwrap();
    let bindings = Bindings {
        images: vec![(2, Class::Uint)],
        ..bindings(true)
    };
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut device = Device::default();
    run_blit(&t.spirv, &mut device);
    let word = 0.25f32.to_bits();
    assert!(device.writes.values().all(|w| w[2] == word));
}

/// What a kernel wrote, by binding and place.
#[derive(Default)]
struct Images(HashMap<(u32, u32, u32), [u32; 4]>);

impl DeviceMemory for Images {
    fn read(&self, _: u64) -> Option<u32> {
        None
    }
    fn write(&mut self, _: u64, _: u32) -> bool {
        false
    }
    fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
        Some(answer(q))
    }
    fn write_texel(&mut self, binding: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        self.0.insert((binding, coord[0], coord[1]), texel);
        true
    }
}

/// G2392 (card #3580), mark TR: a kernel of 27.3.1 writes images of floats and
/// of integers. Its raw words are the floats of the one and the integers of
/// the other. The second `imgwblk`, into ts5, is our own copy of the blit's.
#[test]
fn a_raw_block_of_a_kernel_with_float_and_integer_images_is_right_in_both() {
    let halves = BLIT_F16.replace("09100e03f8048000", "09100e01f8048000");
    let words = BLIT
        .replace("09111204f8048000", "09111202f8048000")
        .replace("b1848480024a00000a00", "b1848480024a00000900");
    let translated = |code: &str, floats: u32, integers: Class| {
        let mut program = from_parts(&hex(code), None).unwrap();
        let at = program
            .main
            .iter()
            .position(|i| i.op == Op::Imgwblk)
            .unwrap();
        let mut second = program.main[at].clone();
        second.srcs[2].value = 5;
        program.main.insert(at + 1, second);
        let bindings = Bindings {
            images: vec![(floats, Class::Float), (7 - floats, integers)],
            imageblock: Some(Imageblock {
                size: [32, 32],
                extents: vec![(2, EXTENT), (5, EXTENT)],
                levels: Vec::new(),
            }),
            ..bindings(true)
        };
        translate(&program, Stage::Kernel, &bindings)
    };
    for (code, bits) in [
        (&halves, [0x3400, 0x3c00]),
        (&words, [0x3e80_0000, 0x3f80_0000]),
    ] {
        for (floats, integers) in [(2, Class::Uint), (5, Class::Uint), (2, Class::Sint)] {
            let t = translated(code, floats, integers).unwrap();
            let mut device = Images::default();
            run_blit(&t.spirv, &mut device);
            assert_eq!(device.0.len(), 2 * 24 * 22);
            for ((binding, x, y), texel) in &device.0 {
                let place = [(x - AT[0]) as f32 + 0.5, (y - AT[1]) as f32 + 0.5];
                if *binding == TEXTURE_BINDING + floats {
                    let want = [place[0], place[1], 0.25, 1.0].map(f32::to_bits);
                    assert_eq!(*texel, want, "the floats at ({x}, {y})");
                } else {
                    assert_eq!(texel[2..], bits, "the integers at ({x}, {y})");
                }
            }
        }
    }
    // A block that is written in another format than it was stored in.
    let two = words.replace("b1848480024a00000900", "b1848480024a00000800");
    let e = translated(&two, 2, Class::Uint).unwrap_err();
    assert!(
        e.why
            .contains("a block of Uint texels into an image of Float"),
        "{e}"
    );
}

/// The blit `code`, of two groups of 32 by 32 threads, at [`AT`].
fn run_blit(spirv: &[u32], device: &mut impl DeviceMemory) {
    let mut uniforms = vec![0u32; 10];
    uniforms[2] = AT[0];
    uniforms[3] = AT[1];
    uniforms[6] = 0.5f32.to_bits();
    uniforms[7] = 0.5f32.to_bits();
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    for (c, g) in [64u32, 32, 1].into_iter().enumerate() {
        push[4 + 2 * c] = g;
    }
    let grid = Grid {
        groups: [2, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    exec::dispatch(spirv, &grid, &uniforms, &push, device).unwrap();
}

fn writes_the_floats_of_its_block(code: &str) {
    let program = from_parts(&hex(code), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings(true)).unwrap();
    let mut device = Device::default();
    run_blit(&t.spirv, &mut device);
    assert_eq!(device.twice, 0, "no texel written twice");
    assert_eq!(device.writes.len(), 24 * 22, "every write inside the image");
    for y in AT[1]..EXTENT[1] {
        for x in AT[0]..EXTENT[0] {
            let (gx, gy) = (x - AT[0], y - AT[1]);
            let want = [
                (gx as f32 + 0.5).to_bits(),
                (gy as f32 + 0.5).to_bits(),
                0.25f32.to_bits(),
                1.0f32.to_bits(),
            ];
            assert_eq!(device.writes.get(&(x, y)), Some(&want), "({x}, {y})");
        }
    }
}

/// The main part of our own `kernel_block_part`
/// (`hv/scripts/macos-m1-pictures`), as Metal compiled our source: a group of
/// 9 by 18 threads, each storing its colour into the block at its place
/// (`st_tile`, bit 34 set), a barrier, and each loading the colour of the
/// thread across the group (`ld_tile`, bit 34 set) and writing it into the
/// image of ts0 at its place in the grid, at most `u1`. `u0` scales the
/// first three components. Bit 53 of the `imgw`, its rounding toward zero
/// (G101), is cleared here: the image of the test is a host storage image.
const PART: &str = "f2091004 f2051104 be9a0a442800 8e00844088000000 f2143000 be980a242800 \
                    f2163100 0e1008a804000000 8e02822008001000 0e1211b804000000 \
                    8e00c1000c000000 1209c42218c42038 fe01c0f28300 120dc22218c22038 \
                    be840a042c00 1680cd001000 1682cc001000 1684c2001000 62064e3b \
                    09000a01fc048000 6800 49000801fc048000 f1808480000a0000 8800";

fn part_bindings() -> Bindings {
    Bindings {
        local_size: [9, 18, 1],
        images: vec![(0, Class::Float)],
        imageblock: Some(Imageblock {
            size: [16, 32],
            extents: vec![(0, [18, 18])],
            levels: Vec::new(),
        }),
        ..Bindings::default()
    }
}

/// G624 (card #3097): a kernel loads from its block what another thread of
/// its group stored there.
#[test]
fn a_kernel_loads_from_its_block_what_another_thread_stored() {
    let program = from_parts(&hex(PART), None).unwrap();
    let t = translate(&program, Stage::Kernel, &part_bindings()).unwrap();
    // A scale of 1 (a half float), and no place cut.
    let uniforms = [0x3c00, 1000];
    let grid = Grid {
        groups: [2, 1, 1],
        local: [9, 18, 1],
        limit: None,
    };
    let push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    let mut device = Device::default();
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    assert_eq!(device.twice, 0, "no texel written twice");
    assert_eq!(device.writes.len(), 18 * 18);
    for y in 0..18u32 {
        for x in 0..18u32 {
            let (mx, my) = (x / 9 * 9 + 8 - x % 9, 17 - y);
            let sum = (3 * mx + 5 * my) & 63;
            // 0x3b4e, the half of 0.913.
            let w = (1.0 + 846.0 / 1024.0) * 0.5f32;
            let want = [mx as f32, my as f32, sum as f32, w].map(f32::to_bits);
            assert_eq!(device.writes.get(&(x, y)), Some(&want), "({x}, {y})");
        }
    }
}

/// Card #3641: the threads of a group write the texels of a block together,
/// each the ones of its own number, and not the one thread that runs the
/// `imgwblk`. A launch that ends inside a group leaves some of its texels to
/// invocations past the global size, and none is left out.
#[test]
fn the_group_writes_a_block_together() {
    struct ByThread(Vec<(u32, u32)>);
    impl DeviceMemory for ByThread {
        fn read(&self, _: u64) -> Option<u32> {
            None
        }
        fn write(&mut self, _: u64, _: u32) -> bool {
            true
        }
        fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
            Some(answer(q))
        }
        fn write_texel(&mut self, _: u32, coord: [u32; 3], _: [u32; 4]) -> bool {
            self.0.push((coord[0], coord[1]));
            true
        }
    }
    let program = from_parts(&code(), None).unwrap();
    let mut bindings = bindings(true);
    bindings.imageblock.as_mut().unwrap().extents = vec![(2, [32, 32])];
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut uniforms = vec![0u32; 10];
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    // 20 by 9 of the 32 by 32 invocations are threads.
    push[4..10].copy_from_slice(&[20, 0, 9, 0, 1, 0]);
    let grid = Grid {
        groups: [1, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    let mut device = ByThread(Vec::new());
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    // The executor runs the invocations one after the other, so the order of
    // the texels is that of their threads.
    let want: Vec<_> = (0..1024).map(|i| (i % 32, i / 32)).collect();
    assert_eq!(device.0, want);
}

/// Card #3641: each thread that runs the `imgwblk` writes its own block when
/// more than one does: the blit in a group of 2 by 1 with its `imgwblk` behind
/// the `if`, each thread at its own place.
#[test]
fn a_block_that_two_threads_write_goes_to_both_places() {
    let blit = BLIT.split_whitespace().collect::<Vec<_>>().join(" ");
    let all = blit
        .replace("5208c1000000", "5208c1000000 520e00000000")
        .replace("b1848480024a00000a00 520e00000000", "b1848480024a00000a00");
    assert_ne!(all, blit);
    let program = from_parts(&hex(&all), None).unwrap();
    let mut bindings = bindings(true);
    bindings.local_size = [2, 1, 1];
    let block = bindings.imageblock.as_mut().unwrap();
    block.size = [2, 1];
    block.extents = vec![(2, [8, 1])];
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut uniforms = vec![0u32; 10];
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    push[4..10].copy_from_slice(&[2, 0, 1, 0, 1, 0]);
    let grid = Grid {
        groups: [1, 1, 1],
        local: [2, 1, 1],
        limit: None,
    };
    let mut device = Device::default();
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    let mut at: Vec<_> = device.writes.keys().copied().collect();
    at.sort_unstable();
    assert_eq!(at, [(0, 0), (1, 0), (2, 0)]);
    assert_eq!(device.twice, 1, "both write the place between them");
}

/// G2401 (card #3597), mark TR: a thread stores past the size of its group, into
/// a block of the size that the layout names, and an `imgwblk` with bit 68
/// writes the part of the block whose size is behind its tile offset. The
/// program is the blit in a group of 16 by 16 threads, each at twice its column,
/// and a block of 32 by 16. Texels of odd columns are not stored.
#[test]
fn a_block_is_larger_than_its_group_and_its_write_has_the_size_it_names() {
    let run = |size: [u32; 2], imgwblk: &str| {
        let [w, h] = size;
        // `ldimm r4, _` has the tile offset 0 in its low half.
        let named = (w << 12 | h << 22).to_le_bytes();
        let (low, high) = (&named[..2], &named[2..]);
        let size = format!(
            "62110000{:02x}{:02x} 6214{:02x}{:02x} {imgwblk}",
            low[0], low[1], high[0], high[1]
        );
        // `iadd r9l, 0, r3l, lsl 1` for `mov r9l, r3l`.
        let code = BLIT
            .replace("7e2486088000", "0e24006088000000")
            .replace("b1848480024a00000a00", &size);
        let mut bindings = bindings(true);
        bindings.local_size = [16, 16, 1];
        bindings.imageblock.as_mut().unwrap().size = [32, 16];
        let program = from_parts(&hex(&code), None).unwrap();
        let t = translate(&program, Stage::Kernel, &bindings).unwrap();
        let mut uniforms = vec![0u32; 10];
        uniforms[8] = 1.0f32.to_bits();
        uniforms[9] = 1.0f32.to_bits();
        let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
        push[4..10].copy_from_slice(&[16, 0, 16, 0, 1, 0]);
        let grid = Grid {
            groups: [1, 1, 1],
            local: [16, 16, 1],
            limit: None,
        };
        let mut device = Device::default();
        exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
        assert_eq!(device.twice, 0, "no texel written twice");
        device.writes
    };
    const SIZED: &str = "b1908480024a00001200";
    const PLAIN: &str = "b1908480024a00000a00";
    for (size, imgwblk, want) in [
        ([32, 16], SIZED, [32, 16]),
        ([20, 9], SIZED, [20, 9]),
        // More than the block, and none.
        ([64, 40], SIZED, [32, 16]),
        ([0, 0], SIZED, [16, 16]),
        ([20, 9], PLAIN, [16, 16]),
    ] {
        let texels = run(size, imgwblk);
        assert_eq!(texels.len() as u32, want[0] * want[1], "{size:?} {imgwblk}");
        for ((x, y), texel) in &texels {
            assert!(*x < want[0] && *y < want[1], "({x}, {y}) of {want:?}");
            if x % 2 == 0 {
                let place = [(x / 2) as f32, *y as f32].map(f32::to_bits);
                assert_eq!(texel[..2], place, "({x}, {y})");
            }
        }
    }
}

/// G2561 (card #3640), mark TR: the part of a block that an `imgwblk` with bit 68
/// writes starts at the place in front of its size. The kernel of 13.5 for the
/// levels of a texture keeps two levels in one block and writes the second so.
/// The low half of the place comes from the module, or from a uniform, and then
/// it is not known when the module is made. Nothing past the block is written.
#[test]
fn a_part_of_a_block_is_written_from_the_place_that_the_write_names() {
    for known in [true, false] {
        for (from, size, want) in [
            ([6u32, 3u32], [8u32, 4u32], [8, 4]),
            ([28, 14], [8, 4], [4, 2]),
        ] {
            let named = u64::from(from[0]) << 8
                | u64::from(from[1]) << 18
                | u64::from(size[0]) << 28
                | u64::from(size[1]) << 38;
            let b = named.to_le_bytes();
            // `ldimm r4` and `ldimm r5l`, and `mov r4l, u0h` over the low half.
            let (low, mov) = match known {
                true => ([b[0], b[1]], ""),
                false => ([0xff, 0xff], "7e1001098000"),
            };
            let write = format!(
                "6211{:02x}{:02x}{:02x}{:02x} 6214{:02x}{:02x} {mov} b1908480024a00001200",
                low[0], low[1], b[2], b[3], b[4], b[5]
            );
            let code = BLIT
                .replace("7e2486088000", "0e24006088000000")
                .replace("b1848480024a00000a00", &write);
            let mut bindings = bindings(true);
            bindings.local_size = [16, 16, 1];
            bindings.imageblock.as_mut().unwrap().size = [32, 16];
            let program = from_parts(&hex(&code), None).unwrap();
            let t = translate(&program, Stage::Kernel, &bindings).unwrap();
            let mut uniforms = vec![0u32; 10];
            uniforms[0] = u32::from(u16::from_le_bytes([b[0], b[1]])) << 16;
            uniforms[8] = 1.0f32.to_bits();
            uniforms[9] = 1.0f32.to_bits();
            let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
            push[4..10].copy_from_slice(&[16, 0, 16, 0, 1, 0]);
            let grid = Grid {
                groups: [1, 1, 1],
                local: [16, 16, 1],
                limit: None,
            };
            let mut device = Device::default();
            exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
            assert_eq!(device.twice, 0, "no texel written twice");
            let texels = device.writes;
            let case = format!("{from:?} {size:?} {known}");
            assert_eq!(texels.len(), want[0] * want[1], "{case}");
            for ((x, y), texel) in &texels {
                let (bx, by) = (x + from[0], y + from[1]);
                if bx % 2 == 0 {
                    let place = [(bx / 2) as f32, by as f32].map(f32::to_bits);
                    assert_eq!(texel[..2], place, "({x}, {y}) of {case}");
                }
            }
        }
    }
}

/// G2561 (card #3640), mark TR: in a group that is a tile, a store with bit 34
/// clear is at the thread's own pixel, whatever its register holds, and one with
/// the bit is at the place in the register. The blit with `r0`, which is not the
/// thread's place, as the coordinate of its store.
#[test]
fn a_store_without_bit_34_in_a_tile_is_at_the_threads_own_pixel() {
    let writes = |st_tile: &str, tile: bool| {
        let code = BLIT.replace("09111204f8048000", st_tile);
        let program = from_parts(&hex(&code), None).unwrap();
        let mut bindings = bindings(true);
        bindings.tile_threads = tile;
        let t = translate(&program, Stage::Kernel, &bindings).unwrap();
        let mut uniforms = vec![0u32; 10];
        uniforms[8] = 1.0f32.to_bits();
        uniforms[9] = 1.0f32.to_bits();
        let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
        push[4..10].copy_from_slice(&[32, 0, 32, 0, 1, 0]);
        let grid = Grid {
            groups: [1, 1, 1],
            local: [32, 32, 1],
            limit: None,
        };
        let mut device = Device::default();
        exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
        device.writes
    };
    let blit = writes("09111204f8048000", false);
    assert_eq!(writes("09110004f8048000", true), blit);
    // With the bit, and in a kernel of its own size, the register counts.
    assert_eq!(writes("09111204fc048000", true), blit);
    assert_ne!(writes("09110004fc048000", true), blit);
    assert_ne!(writes("09110004f8048000", false), blit);
}

/// G2561 (card #3640), mark TR: the kernel of 13.5 for the levels of a texture
/// stores two blocks and computes the tile offset of the one that it writes. A
/// value where it stores none writes nothing, and the renderer refuses the job.
#[test]
fn a_kernel_writes_the_block_whose_tile_offset_it_computes() {
    const STATUS: u64 = 0x5000;
    // A store of `r5` to `r8` at tile offset 4 behind that of `r4` to `r7` at 0.
    // Then `ldimm r4`, `ldimm r5l`, and `mov r4l, u0h` over the low half.
    let code = BLIT
        .replace("7e2486088000", "0e24006088000000")
        .replace("09111204f8048000", "09111204f8048000 09151244f8048000")
        .replace(
            "b1848480024a00000a00",
            "6211ffff0080 62140002 7e1001098000 b1908480024a00001200",
        );
    let mut bindings = bindings(true);
    bindings.local_size = [16, 16, 1];
    bindings.imageblock.as_mut().unwrap().size = [32, 16];
    let program = from_parts(&hex(&code), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    push[4..10].copy_from_slice(&[16, 0, 16, 0, 1, 0]);
    push[(crate::translate::PUSH_STATUS / 4) as usize] = STATUS as u32;
    let grid = Grid {
        groups: [1, 1, 1],
        local: [16, 16, 1],
        limit: None,
    };
    // Bit 6 is no part of the offset (G524).
    for (offset, stored) in [(0u32, Some(0)), (4, Some(1)), (0x44, Some(1)), (9, None)] {
        let mut uniforms = vec![0u32; 10];
        uniforms[0] = offset << 16;
        uniforms[8] = 1.0f32.to_bits();
        uniforms[9] = 1.0f32.to_bits();
        let mut device = Device::default();
        exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
        // The size is 8 by 8, from the first texel of the block.
        let texels = if stored.is_some() { 64 } else { 0 };
        assert_eq!(device.writes.len(), texels, "{offset:#x}");
        for ((x, y), texel) in &device.writes {
            if x % 2 == 0 {
                let place = [(x / 2) as f32, *y as f32].map(f32::to_bits);
                let first = stored.unwrap();
                assert_eq!(
                    texel[..2 - first],
                    place[first..],
                    "({x}, {y}) of {offset:#x}"
                );
            }
        }
        let word = (
            STATUS + crate::translate::STATUS_LEVEL,
            crate::translate::LEVEL_STATUS_BLOCK,
        );
        assert_eq!(device.words.contains(&word), stored.is_none());
    }
}

/// G2473 (card #3597), mark TR: bit 76 of an `st_tile` adds 16 to the row of its
/// place. The blit in a group of 16 by 16 threads and a block of 16 by 32, with a
/// second `st_tile` that has the bit: the lower half of the block has the texels
/// of the upper half.
#[test]
fn a_tile_store_16_rows_further_down_fills_the_lower_half_of_a_block() {
    // The size 16 by 32 in the halves behind the tile offset 0.
    let [a, b, c, d] = (16u32 << 12 | 32 << 22).to_le_bytes();
    let sized = format!("62110000{a:02x}{b:02x} 6214{c:02x}{d:02x} b1908480024a00001200");
    let code = BLIT
        .replace("09111204f8048000", "09111204f8048000 09911204f80480000010")
        .replace("b1848480024a00000a00", &sized);
    let mut bindings = bindings(true);
    bindings.local_size = [16, 16, 1];
    let block = bindings.imageblock.as_mut().unwrap();
    (block.size, block.extents) = ([16, 32], vec![(2, [40, 40])]);
    let program = from_parts(&hex(&code), None).unwrap();
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut uniforms = vec![0u32; 10];
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    push[4..10].copy_from_slice(&[16, 0, 16, 0, 1, 0]);
    let grid = Grid {
        groups: [1, 1, 1],
        local: [16, 16, 1],
        limit: None,
    };
    let mut device = Device::default();
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    assert_eq!(device.writes.len(), 16 * 32);
    for ((x, y), texel) in &device.writes {
        let place = [*x as f32, (*y % 16) as f32].map(f32::to_bits);
        assert_eq!(texel[..2], place, "({x}, {y})");
    }
}

/// What the measured kernel does not have stays refused by name: a load
/// with bit 34 clear, which names no place, and a kernel with no block.
#[test]
fn a_tile_load_of_a_kernel_needs_its_place_and_its_block() {
    let refused = |code: &str, bindings: &Bindings| {
        let program = from_parts(&hex(code), None).unwrap();
        let e = translate(&program, Stage::Kernel, bindings).unwrap_err();
        e.to_string()
    };
    let clear = PART.replace("49000801fc048000", "49000801f8048000");
    let e = refused(&clear, &part_bindings());
    assert!(e.contains("without a place in its block"), "{e}");
    let alone = PART.replace("09000a01fc048000 6800", "6800");
    let none = Bindings {
        imageblock: None,
        ..part_bindings()
    };
    let e = refused(&alone, &none);
    assert!(e.contains("ld_tile in a kernel with no imageblock"), "{e}");
}

/// GZ28n: the blit into a signed image of 8 bits a channel, as Mesa writes
/// it: the texels in 16-bit registers, their low 16 bits
/// (`asahi_blit_compute_shader`'s `nir_u2u16`), stored by an `st_tile` of
/// `i8`. The blit of [`BLIT_F16`] with its `st_tile` made `i8`.
#[test]
fn a_block_of_16_bit_integers_into_a_signed_image_keeps_their_sign() {
    let code = BLIT_F16.replace("09100e03f8048000", "09100e00f8048000");
    let program = from_parts(&hex(&code), None).unwrap();
    let bindings = Bindings {
        textures: vec![(0, Class::Sint)],
        images: vec![(2, Class::Sint)],
        ..bindings(true)
    };
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut uniforms = vec![0u32; 10];
    uniforms[2] = AT[0];
    uniforms[3] = AT[1];
    uniforms[6] = 0.5f32.to_bits();
    uniforms[7] = 0.5f32.to_bits();
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let mut push = vec![0u32; (KERNEL_PUSH_BYTES / 4) as usize];
    for (c, g) in [64u32, 32, 1].into_iter().enumerate() {
        push[4 + 2 * c] = g;
    }
    let grid = Grid {
        groups: [2, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    /// A texel of negative and positive integers from the place asked.
    fn signed(q: &Sample) -> [i32; 4] {
        let (x, y) = (q.coord[0] as i32, q.coord[1] as i32);
        [-x - 1, -y - 100, -128, 127]
    }
    #[derive(Default)]
    struct Signed {
        writes: HashMap<(u32, u32), [u32; 4]>,
    }
    impl DeviceMemory for Signed {
        fn read(&self, _: u64) -> Option<u32> {
            None
        }
        fn write(&mut self, _: u64, _: u32) -> bool {
            false
        }
        fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
            Some(signed(q).map(|v| v as u32))
        }
        fn write_texel(&mut self, _: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
            self.writes.insert((coord[0], coord[1]), texel);
            true
        }
    }
    let mut device = Signed::default();
    exec::dispatch(&t.spirv, &grid, &uniforms, &push, &mut device).unwrap();
    assert_eq!(device.writes.len(), 24 * 22, "every write inside the image");
    for y in AT[1]..EXTENT[1] {
        for x in AT[0]..EXTENT[0] {
            let (gx, gy) = ((x - AT[0]) as i32, (y - AT[1]) as i32);
            let want = [-gx - 1, -gy - 100, -128, 127].map(|v| v as u32);
            assert_eq!(device.writes.get(&(x, y)), Some(&want), "({x}, {y})");
        }
    }
}
