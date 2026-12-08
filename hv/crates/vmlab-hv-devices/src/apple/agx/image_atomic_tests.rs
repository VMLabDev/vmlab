//! The harness of image atomics (card GZ16b of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GF25, GD14), and the address of
//! a texel in each layout of GF16 against [`Miptree::offset`].
//!
//! The corpus `vmlab-hv-agx/tests/corpus/imga.jsonl` is made by
//! `hv/scripts/agx-oracle.sh` from the GLSL of `agx-oracle/imga/`, each
//! image atomic made bindless as Mesa's GL driver makes it: the handle is
//! the byte offset of the image's PBE descriptor (state slot `2n + 1`, 24
//! bytes a slot) in the stage's texture table, whose 64-bit address is in
//! the uniform `heap_uniform` (`agx-oracle/cs.c`, `bind_images`). Mesa
//! lowers the atomic to a load of that descriptor from guest memory, the
//! address arithmetic of `libagx_image_texel_address` over the sideband the
//! driver writes into the descriptor (the level's offset, its tile, the
//! layer stride: [`super::image::encode_pbe`]), and a global `atomic` at
//! the texel's address, followed by `flush_memory_to_texture`.
//!
//! For each kernel: D, every instruction's line in Mesa's syntax equals Mesa's
//! disassembler's line; T, the AGX code translates as a kernel; E, for each
//! layout of the image, the guest memory the two ways leave is the same word
//! for word. The first way runs the SPIR-V of the GLSL on the executor, with
//! the image a storage image whose texel `(x, y, layer)` is the word at
//! `Miptree::offset` of the view's level from the image's address. The
//! second runs the translation over the same guest memory reached by
//! address, the texture table in it. So a texel that Mesa's arithmetic
//! puts anywhere but at `Miptree::offset` makes the two differ, and each
//! word the second way changes is checked to be a texel the first way
//! wrote. A kernel that also loads or stores an image through a state slot
//! is refused by name: its images are guest memory, and a host copy of one
//! would not see the atomics (GD14).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::isa::{Instr, Kind, Op};
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, Class, KERNEL_PUSH_BYTES, PAGE, Stage, TABLE_SECOND, TABLE_TOP, translate,
};

use super::image::{WrittenImage, encode_pbe};
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::texture::Dimension;

/// The kernels of the corpus of mesa-26.3.1 (fec8830e).
const KERNELS: usize = 13;

/// Where the translation's memory keeps the address table and the zero
/// bytes; guest memory is reached through the table at its own address.
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x3000_0000;
/// The kernel of one texel a thread that runs over the whole of the views
/// of more than one page tile across and down, not its GLSL's global size.
const FULL: &str = "atomic_add_2d_r32ui";
/// The layout [`FULL`] runs over whole: two by two page tiles.
const FULL_LAYOUT: &str = "GPU-tiled 65x65";
/// The 2D kernels of the other operations run in these layouts only, a
/// twiddled one and a level of a mipmapped GPU-tiled one: the address is
/// the same arithmetic for every operation, and the executor of the tests
/// is slow.
const OPERATION_LAYOUTS: [&str; 2] = ["twiddled 32x8", "GPU-tiled 256x64 level 1"];
/// The texture table and the images, as GPU addresses.
const HEAP: u64 = 0x11_0000_0000;
const IMAGE: u64 = 0x12_0000_0000;

fn lines() -> Vec<Value> {
    let path = format!(
        "{}/../vmlab-hv-agx/tests/corpus/imga.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn words(s: &str) -> Vec<u32> {
    (0..s.len())
        .step_by(8)
        .map(|i| u32::from_str_radix(&s[i..i + 8], 16).unwrap())
        .collect()
}

fn program_of(p: &Value) -> Program {
    let code = hex(p["code"].as_str().unwrap());
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| p["preamble_offset"].as_u64().unwrap() as usize);
    decode_program(&code, preamble, p["main_offset"].as_u64().unwrap() as usize)
        .unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
}

fn check_disasm(program: &[Instr], mesa: &str, what: &str) {
    let ours: Vec<String> = program.iter().map(|i| i.disasm(i.offset)).collect();
    let theirs: Vec<&str> = mesa.lines().collect();
    assert_eq!(
        ours.len(),
        theirs.len(),
        "{what}: ours\n{}\nMesa's\n{mesa}",
        ours.join("\n")
    );
    for (o, t) in ours.iter().zip(&theirs) {
        assert_eq!(o.trim_end(), t.trim_end(), "{what}");
    }
}

fn global(glsl: &str) -> [u32; 3] {
    let line = glsl
        .lines()
        .find_map(|l| l.strip_prefix("// global: "))
        .expect("a global size");
    let v: Vec<u32> = line
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    [v[0], v[1], v[2]]
}

/// The atomic image of the GLSL: binding 0 or 1, its dimension and its
/// class, from `layout(r32ui|r32i, binding = <n>) uniform <type> img;`.
fn atomic_image(glsl: &str) -> (u32, Dimension, Class) {
    let line = glsl
        .lines()
        .find(|l| l.contains(" img;"))
        .expect("an image named img");
    let binding = line
        .split("binding = ")
        .nth(1)
        .unwrap()
        .chars()
        .next()
        .unwrap()
        .to_digit(10)
        .unwrap();
    let ty = line.split_whitespace().rev().nth(1).unwrap();
    let dimension = match &ty[1..] {
        "image2D" => Dimension::D2,
        "image2DArray" => Dimension::D2Array,
        "image3D" => Dimension::D3,
        "imageCube" => Dimension::Cube,
        t => panic!("an image type {t}"),
    };
    let class = if line.contains("r32i,") {
        Class::Sint
    } else {
        Class::Uint
    };
    (binding, dimension, class)
}

/// One layout of the atomic image: its shape and the view's level.
struct Layout {
    what: &'static str,
    shape: Shape,
    level: u32,
}

fn shape(tiling: Tiling, width: u32, height: u32, layers: u32) -> Shape {
    Shape {
        tiling,
        element: Element::pixel(4),
        width,
        height,
        layers,
        mipmapped: false,
        mipmapped_z: false,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
    }
}

fn mipmapped(mut s: Shape) -> Shape {
    s.mipmapped = true;
    s
}

fn page_aligned(mut s: Shape) -> Shape {
    s.page_aligned_layers = true;
    s
}

/// The layouts each kind of image is run in: every view holds the global
/// size of the kernels of its dimension (32 by 8 for 2D, 16 by 8 by 3 for
/// an array, 8 by 8 by 4 for 3D, 8 by 8 by 6 for a cube), and the
/// GPU-tiled one of two page tiles (64 by 64 texels of 4 bytes) across and
/// down, [`FULL_LAYOUT`], is reached whole by [`FULL`]. A twiddled image
/// has one row or one column of square tiles.
fn layouts(dimension: Dimension) -> Vec<Layout> {
    let l = |what, shape, level| Layout { what, shape, level };
    match dimension {
        Dimension::D2 => vec![
            l("twiddled 32x8", shape(Tiling::Twiddled, 32, 8, 1), 0),
            l("twiddled 40x8", shape(Tiling::Twiddled, 40, 8, 1), 0),
            l(
                "twiddled 128x32 level 2",
                mipmapped(shape(Tiling::Twiddled, 128, 32, 1)),
                2,
            ),
            l("GPU-tiled 32x8", shape(Tiling::Gpu, 32, 8, 1), 0),
            l("GPU-tiled 160x72", shape(Tiling::Gpu, 160, 72, 1), 0),
            l("GPU-tiled 65x65", shape(Tiling::Gpu, 65, 65, 1), 0),
            l(
                "GPU-tiled 256x64 level 1",
                mipmapped(shape(Tiling::Gpu, 256, 64, 1)),
                1,
            ),
            l(
                "GPU-tiled 256x64 level 3",
                mipmapped(shape(Tiling::Gpu, 256, 64, 1)),
                3,
            ),
        ],
        Dimension::D2Array => vec![
            l(
                "twiddled 16x8, 3 layers",
                shape(Tiling::Twiddled, 16, 8, 3),
                0,
            ),
            l(
                "GPU-tiled 70x8, 3 page-aligned layers",
                page_aligned(shape(Tiling::Gpu, 70, 8, 3)),
                0,
            ),
            l(
                "GPU-tiled 64x32, 3 layers, level 1",
                mipmapped(shape(Tiling::Gpu, 64, 32, 3)),
                1,
            ),
        ],
        Dimension::D3 => {
            let mut t = shape(Tiling::Twiddled, 8, 8, 4);
            t.mipmapped_z = true;
            let mut g = shape(Tiling::Gpu, 8, 8, 4);
            g.mipmapped_z = true;
            vec![l("twiddled 8x8x4", t, 0), l("GPU-tiled 8x8x4", g, 0)]
        }
        Dimension::Cube => vec![
            l("twiddled cube 8x8", shape(Tiling::Twiddled, 8, 8, 6), 0),
            l(
                "GPU-tiled cube 8x8, page-aligned faces",
                page_aligned(shape(Tiling::Gpu, 8, 8, 6)),
                0,
            ),
        ],
        d => panic!("no layouts of {d:?}"),
    }
}

/// Guest memory by GPU address, a word at each multiple of 4, and the
/// atomic image as the first way's storage image.
#[derive(Clone)]
struct Guest {
    words: BTreeMap<u64, u32>,
    image: Option<(u32, Miptree, u32, u64)>,
    /// The texels the first way wrote: their guest addresses.
    texels: RefCell<BTreeSet<u64>>,
}

impl Guest {
    /// The guest address of texel `coord` of the storage image at
    /// `binding`: the layer is z of a 3D image and the layer or face of
    /// the others.
    fn texel_address(&self, binding: u32, coord: [u32; 3]) -> Option<u64> {
        let (b, tree, level, address) = self.image.as_ref()?;
        if *b != binding {
            return None;
        }
        let lv = tree.levels.get(*level as usize)?;
        if coord[0] >= lv.width || coord[1] >= lv.height || coord[2] >= lv.layers {
            return None;
        }
        Some(address + tree.offset(*level, coord[2], coord[0], coord[1]))
    }
}

impl DeviceMemory for Guest {
    fn read(&self, a: u64) -> Option<u32> {
        let seconds = TABLE + 8 * TABLE_TOP;
        if (TABLE..seconds).contains(&a) {
            // The top level: entry `i` names the `i`th second level.
            let i = (a - TABLE) / 8;
            let e = seconds + 8 * TABLE_SECOND * i;
            return Some(if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (seconds..seconds + 8 * TABLE_SECOND * TABLE_TOP).contains(&a) {
            // A second level: every page is at its own GPU address.
            let n = (a - seconds) / 8;
            let (i, j) = (n / TABLE_SECOND, n % TABLE_SECOND);
            let e = (i << 25) | (j * PAGE);
            return Some(if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (ZERO..ZERO + 16).contains(&a) {
            return Some(0);
        }
        self.words.get(&a).copied()
    }

    fn write(&mut self, a: u64, v: u32) -> bool {
        match self.words.get_mut(&a) {
            Some(w) => {
                *w = v;
                true
            }
            None => false,
        }
    }

    fn texel(&self, binding: u32, coord: [u32; 3]) -> Option<[u32; 4]> {
        let a = self.texel_address(binding, coord)?;
        Some([*self.words.get(&a)?, 0, 0, 1])
    }

    fn write_texel(&mut self, binding: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        let Some(a) = self.texel_address(binding, coord) else {
            return false;
        };
        self.texels.borrow_mut().insert(a);
        self.write(a, texel[0])
    }
}

/// The bytes `n` from a seed, none alike in a run.
fn noise(n: usize, seed: u64) -> Vec<u32> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            // Small values, so that adds and min and max stay apart from
            // the wrap.
            (x as u32) & 0x00ff_ffff
        })
        .collect()
}

fn push(global: [u32; 3]) -> Vec<u32> {
    let mut p = vec![TABLE as u32, 0, ZERO as u32, 0];
    for g in global {
        p.extend([g, 0]);
    }
    assert_eq!(p.len() * 4, KERNEL_PUSH_BYTES as usize);
    p
}

/// The images of `program` through state slots, as the device binds them
/// (`compute::translate`): each `imgw` slot written, and each `rw` load
/// slot its own storage image.
fn state_slot_images(program: &Program, bindings: &mut Bindings) {
    for ins in program.preamble.iter().flatten().chain(&program.main) {
        match ins.op {
            Op::Imgw if ins.srcs[2].kind == Kind::Ts => {
                bindings
                    .images
                    .push((ins.srcs[2].value as u32, Class::Uint));
            }
            Op::Smpi if ins.modifier("rw") == Some(1) && ins.srcs[1].kind == Kind::Ts => {
                let ts = ins.srcs[1].value as u32;
                bindings.images.push((ts, Class::Uint));
                bindings.image_loads.push((ts, ts));
            }
            _ => {}
        }
    }
}

#[test]
fn image_atomics_land_where_their_glsl_puts_them_in_every_layout() {
    let corpus = lines();
    assert_eq!(corpus.len(), KERNELS, "the corpus of mesa-26.3.1");
    let mut table = Vec::new();
    let mut refused = Vec::new();
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let glsl = p["glsl"].as_str().unwrap();
        let program = program_of(p);
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);
        let all = || program.preamble.iter().flatten().chain(&program.main);
        assert!(
            all().any(|i| i.op == Op::Atomic),
            "{name}: Mesa writes an image atomic as a global atomic"
        );
        assert!(
            all().any(|i| i.op == Op::FlushMemoryToTexture),
            "{name}: and marks it with flush_memory_to_texture"
        );
        assert_eq!(p["heap_uniform"], 0, "{name}: the texture table's uniform");

        let local: Vec<u32> = p["local"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        let local = [local[0], local[1], local[2]];
        let kernel_global = global(glsl);
        let mut bindings = Bindings {
            local_size: local,
            ..Bindings::default()
        };
        state_slot_images(&program, &mut bindings);
        let t = match translate(&program, Stage::Kernel, &bindings) {
            Ok(t) => t,
            Err(e) => {
                // GD14: an image of the kernel through a state slot would
                // be a host copy, which the atomics do not see.
                assert!(
                    !bindings.images.is_empty(),
                    "{name}: refused with no image through a state slot: {e}"
                );
                assert!(
                    e.to_string()
                        .contains("in a kernel with an image atomic, which GD14 runs by address"),
                    "{name}: {e}"
                );
                refused.push(name.to_string());
                continue;
            }
        };
        let halves = t.interface.uniform_halves;
        assert!(halves >= 4, "{name}: the texture table's address is read");
        let mut uniforms = vec![0u32; halves.div_ceil(2) as usize];
        uniforms[0] = HEAP as u32;
        uniforms[1] = (HEAP >> 32) as u32;

        let (binding, dimension, class) = atomic_image(glsl);
        let kind = if class == Class::Sint { 3 } else { 2 };
        for layout in layouts(dimension) {
            if dimension == Dimension::D2
                && name != FULL
                && !OPERATION_LAYOUTS.contains(&layout.what)
            {
                continue;
            }
            let what = format!("{name}, {}", layout.what);
            let image = WrittenImage {
                dimension,
                channels: 0x21,
                kind,
                swizzle: [0, 1, 2, 3],
                srgb: false,
                level: layout.level,
                address: IMAGE,
                shape: layout.shape,
            };
            let tree = Miptree::new(layout.shape).unwrap_or_else(|e| panic!("{what}: {e}"));
            let lv = &tree.levels[layout.level as usize];
            // The adds of one texel a thread run over the whole view, so
            // that every tile of it, across and down, is reached.
            let global = if name == FULL && layout.what == FULL_LAYOUT {
                [lv.width, lv.height, lv.layers]
            } else {
                kernel_global
            };
            let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
            assert!(
                lv.width >= global[0] && lv.height >= global[1] && lv.layers >= global[2],
                "{what}: a view of {}x{}x{} for a global size of {global:?}",
                lv.width,
                lv.height,
                lv.layers
            );
            // The texture table: four images' pairs of descriptors, the
            // unused ones zero, as the driver uploads null descriptors.
            let mut mem: BTreeMap<u64, u32> = (0..8 * 6).map(|i| (HEAP + 4 * i, 0)).collect();
            let pbe = encode_pbe(&image);
            let at = HEAP + u64::from(2 * binding + 1) * 24;
            for (i, w) in pbe.chunks(4).enumerate() {
                mem.insert(at + 4 * i as u64, u32::from_le_bytes(w.try_into().unwrap()));
            }
            let span = tree.size.div_ceil(4) as usize;
            for (i, w) in noise(span, tree.size ^ u64::from(layout.level))
                .into_iter()
                .enumerate()
            {
                mem.insert(IMAGE + 4 * i as u64, w);
            }
            let before = Guest {
                words: mem,
                image: Some((binding, tree.clone(), layout.level, IMAGE)),
                texels: RefCell::default(),
            };

            let mut theirs = before.clone();
            let reference = words(p["spirv"].as_str().unwrap());
            exec::dispatch(
                &reference,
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
            ours.image = None;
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

            let written = theirs.texels.borrow().clone();
            assert!(!written.is_empty(), "{what}: the GLSL wrote no texel");
            for (a, w) in &ours.words {
                let old = before.words[a];
                if *w != old {
                    assert!(
                        written.contains(a),
                        "{what}: the translation changed {a:#x}, which is no texel the GLSL wrote"
                    );
                }
                assert_eq!(
                    *w,
                    theirs.words[a],
                    "{what}: the word at {a:#x} (texel of the GLSL: {})",
                    written.contains(a)
                );
            }
            table.push(format!("{what}: {} texels", written.len()));
        }
    }
    eprintln!("GZ16b image atomics:\n{}", table.join("\n"));
    eprintln!("refused by name (GD14): {refused:?}");
    assert_eq!(
        refused,
        ["atomic_load_2d_r32ui", "atomic_store_2d_r32ui"],
        "the kernels with an image through a state slot beside the atomic"
    );
}
