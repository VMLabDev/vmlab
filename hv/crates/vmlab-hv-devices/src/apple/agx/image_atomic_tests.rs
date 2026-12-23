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
//! reaches it by address too (GZ16c): the device makes each such slot an
//! `AddressImage` from its descriptor (`WrittenImage::address_image`), and
//! the translation loads and stores the texel at that place in guest
//! memory, converting the format in the shader. Without one the slot is
//! refused by name: a host copy of the image would not see the atomics
//! (GD14). `atomic_load_2d_r32ui` loads the image its atomic changed, and
//! `atomic_store_2d_r32ui` stores rgba8 into a second image, packed for
//! the first way here, not by the translator's model.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::isa::{Instr, Kind, Op};
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, Class, KERNEL_PUSH_BYTES, PAGE, SWIZZLE_ONE, SWIZZLE_ZERO, Stage, TABLE_SECOND,
    TABLE_TOP, TexelFormat, translate,
};

use super::image::{WrittenImage, encode_pbe};
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::texture::Dimension;

/// The kernels of the corpus of mesa-26.3.1 (fec8830e).
const KERNELS: usize = 13;

/// Where the translation's memory keeps the address table and the zero
/// bytes; guest memory is reached through the table at its own address.
pub(super) const TABLE: u64 = 0x1000_0000;
pub(super) const ZERO: u64 = 0x3000_0000;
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
/// The second image of a kernel that stores into one beside its atomic.
const DST: u64 = 0x13_0000_0000;

fn lines() -> Vec<Value> {
    corpus("imga.jsonl")
}

/// The lines of a corpus of `vmlab-hv-agx/tests/corpus`.
pub(super) fn corpus(file: &str) -> Vec<Value> {
    let path = format!(
        "{}/../vmlab-hv-agx/tests/corpus/{file}",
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

pub(super) fn words(s: &str) -> Vec<u32> {
    (0..s.len())
        .step_by(8)
        .map(|i| u32::from_str_radix(&s[i..i + 8], 16).unwrap())
        .collect()
}

pub(super) fn program_of(p: &Value) -> Program {
    let code = hex(p["code"].as_str().unwrap());
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| p["preamble_offset"].as_u64().unwrap() as usize);
    decode_program(&code, preamble, p["main_offset"].as_u64().unwrap() as usize)
        .unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
}

pub(super) fn check_disasm(program: &[Instr], mesa: &str, what: &str) {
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

pub(super) fn global(glsl: &str) -> [u32; 3] {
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
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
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

/// How the first way's storage image of a binding holds a texel: one
/// 32-bit integer, or four 8-bit unorm channels (the `dst` of
/// `atomic_store_2d_r32ui`), packed here without the translator's model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pack {
    R32,
    Rgba8,
    /// A texel of a format by address (GZ16c), through the translator's
    /// model of its conversion (`TexelFormat`, pinned by its own tests).
    Format(TexelFormat),
}

/// A storage image of the first way: its binding, its layout, the view's
/// level, its address and how a texel is packed.
#[derive(Clone)]
pub(super) struct GuestImage {
    pub(super) binding: u32,
    pub(super) tree: Miptree,
    pub(super) level: u32,
    pub(super) address: u64,
    pub(super) pack: Pack,
}

/// Guest memory by GPU address, a word at each multiple of 4, and the
/// images as the first way's storage images.
#[derive(Clone)]
pub(super) struct Guest {
    pub(super) words: BTreeMap<u64, u32>,
    pub(super) images: Vec<GuestImage>,
    /// The texels the first way wrote: their guest addresses.
    pub(super) texels: RefCell<BTreeSet<u64>>,
}

impl Guest {
    /// The guest address of texel `coord` of the storage image at
    /// `binding`, and how it is packed: the layer is z of a 3D image and
    /// the layer or face of the others.
    fn texel_address(&self, binding: u32, coord: [u32; 3]) -> Option<(u64, Pack)> {
        self.sample_address(binding, coord, 0)
    }

    /// The guest address of sample `sample` of texel `coord` (GZ16e), at
    /// [`Miptree::sample_offset`].
    fn sample_address(&self, binding: u32, coord: [u32; 3], sample: u32) -> Option<(u64, Pack)> {
        let g = self.images.iter().find(|g| g.binding == binding)?;
        let lv = g.tree.levels.get(g.level as usize)?;
        if coord[0] >= lv.width
            || coord[1] >= lv.height
            || coord[2] >= lv.layers
            || sample >= g.tree.shape.samples
        {
            return None;
        }
        Some((
            g.address
                + g.tree
                    .sample_offset(g.level, coord[2], coord[0], coord[1], sample),
            g.pack,
        ))
    }
}

/// Four unorm 8-bit channels of the float bits `texel`.
pub(super) fn rgba8(texel: [u32; 4]) -> u32 {
    texel
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let f = f32::from_bits(*b).clamp(0.0, 1.0);
            ((f * 255.0).round_ties_even() as u32) << (8 * i)
        })
        .fold(0, |a, b| a | b)
}

impl Guest {
    /// The words of the texel of `bytes` at `a`: a texel of one or two
    /// bytes in the low bits of the first.
    fn texel_words(&self, a: u64, bytes: u32) -> Option<[u32; 4]> {
        let mut out = [0u32; 4];
        if bytes < 4 {
            let w = *self.words.get(&(a & !3))?;
            out[0] = (w >> (8 * (a & 3))) & ((1u32 << (8 * bytes)) - 1);
        } else {
            for (i, o) in out.iter_mut().take(bytes as usize / 4).enumerate() {
                *o = *self.words.get(&(a + 4 * i as u64))?;
            }
        }
        Some(out)
    }

    fn write_texel_words(&mut self, a: u64, bytes: u32, words: [u32; 4]) -> bool {
        if bytes < 4 {
            let Some(w) = self.words.get_mut(&(a & !3)) else {
                return false;
            };
            let sh = 8 * (a & 3);
            let m = ((1u32 << (8 * bytes)) - 1) << sh;
            *w = (*w & !m) | ((words[0] << sh) & m);
            return true;
        }
        (0..bytes as usize / 4).all(|i| self.write(a + 4 * i as u64, words[i]))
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
        let (a, pack) = self.texel_address(binding, coord)?;
        match pack {
            Pack::Format(f) => Some(f.decode(self.texel_words(a, f.bytes)?)),
            Pack::R32 => Some([*self.words.get(&a)?, 0, 0, 1]),
            Pack::Rgba8 => panic!("a load of an rgba8 image"),
        }
    }

    fn write_texel(&mut self, binding: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        self.write_sample(binding, coord, 0, texel)
    }

    fn write_sample(
        &mut self,
        binding: u32,
        coord: [u32; 3],
        sample: u32,
        texel: [u32; 4],
    ) -> bool {
        let Some((a, pack)) = self.sample_address(binding, coord, sample) else {
            // GZ16e: a store past a multisampled image or its samples is
            // dropped, as Mesa's bounds check of such a store drops it
            // (`agx_nir_lower_texture_early`, robustness2); past any other
            // image it is an error of the test.
            return self
                .images
                .iter()
                .any(|g| g.binding == binding && g.tree.shape.samples > 1);
        };
        self.texels.borrow_mut().insert(a);
        let w = match pack {
            Pack::R32 => texel[0],
            Pack::Rgba8 => rgba8(texel),
            Pack::Format(f) => return self.write_texel_words(a, f.bytes, f.encode(texel)),
        };
        self.write(a, w)
    }
}

/// The bytes `n` from a seed, none alike in a run.
pub(super) fn noise(n: usize, seed: u64) -> Vec<u32> {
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

pub(super) fn push(global: [u32; 3]) -> Vec<u32> {
    let mut p = vec![TABLE as u32, 0, ZERO as u32, 0];
    for g in global {
        p.extend([g, 0]);
    }
    // No bound of the steps of a thread, and no status word (#1882); no
    // save area, and no resumption (#1912).
    // GZ28v: no computed texture. GZ28y: the part's first group is 0.
    p.extend([u32::MAX, u32::MAX, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    p.extend([0; 6]);
    // No record of the rows written (card #3010).
    p.extend([0; 2]);
    assert_eq!(p.len() * 4, KERNEL_PUSH_BYTES as usize);
    p
}

/// The second image of a GLSL, `dst`, written only: its binding and how
/// its texel is packed.
fn dst_image(glsl: &str) -> Option<(u32, Pack)> {
    let line = glsl.lines().find(|l| l.contains(" dst;"))?;
    let binding = line
        .split("binding = ")
        .nth(1)?
        .chars()
        .next()?
        .to_digit(10)?;
    let pack = if line.contains("rgba8,") {
        Pack::Rgba8
    } else {
        Pack::R32
    };
    Some((binding, pack))
}

/// The state slots of `program`'s `imgw` and `rw` loads: Mesa's GL
/// driver's texture slot `2n` and PBE slot `2n + 1` of image `n`.
fn state_slots(program: &Program) -> BTreeSet<u32> {
    let mut slots = BTreeSet::new();
    for ins in program.preamble.iter().flatten().chain(&program.main) {
        match ins.op {
            Op::Imgw if ins.srcs[2].kind == Kind::Ts => {
                slots.insert(ins.srcs[2].value as u32);
            }
            Op::Smpi if ins.modifier("rw") == Some(1) && ins.srcs[1].kind == Kind::Ts => {
                slots.insert(ins.srcs[1].value as u32);
            }
            _ => {}
        }
    }
    slots
}

/// The texture descriptor's swizzle of an r32 image as Mesa writes it: red,
/// then zero, zero and one.
const R001: [u8; 4] = [0, SWIZZLE_ZERO, SWIZZLE_ZERO, SWIZZLE_ONE];

#[test]
fn image_atomics_land_where_their_glsl_puts_them_in_every_layout() {
    let corpus = lines();
    assert_eq!(corpus.len(), KERNELS, "the corpus of mesa-26.3.1");
    let mut table = Vec::new();
    let mut by_slot = Vec::new();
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
        let plain = Bindings {
            local_size: local,
            ..Bindings::default()
        };
        let slots = state_slots(&program);
        if !slots.is_empty() {
            // GD14: without an image by address for each slot, an image of
            // the kernel through a state slot is refused by name.
            let e = translate(&program, Stage::Kernel, &plain)
                .expect_err("a state slot with no image by address");
            assert!(
                e.to_string().contains(
                    "in a kernel with an image atomic, of a slot with no image by address"
                ),
                "{name}: {e}"
            );
            by_slot.push(name.to_string());
        }

        let (binding, dimension, class) = atomic_image(glsl);
        let dst = dst_image(glsl);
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
            // `dst` has the same layout at its own address.
            let dst_written = dst.map(|(b, pack)| {
                let (channels, kind) = match pack {
                    Pack::Rgba8 => (0x28, 0),
                    _ => (0x21, 2),
                };
                (
                    b,
                    pack,
                    WrittenImage {
                        channels,
                        kind,
                        address: DST,
                        ..image
                    },
                )
            });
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

            // GZ16c: each state slot an image by address, as the device
            // makes it from the descriptor (`compute::translate`).
            let mut bindings = plain.clone();
            for &ts in &slots {
                let (img, load) = if ts / 2 == binding {
                    (image, R001)
                } else {
                    let (b, _, d) = dst_written.expect("a second image");
                    assert_eq!(ts / 2, b, "{what}: slot {ts}");
                    (d, [0, 1, 2, 3])
                };
                let a = img
                    .address_image(ts, load)
                    .unwrap_or_else(|e| panic!("{what}: slot {ts}: {e}"));
                assert_eq!(
                    a.layout.base,
                    img.address + tree.levels[layout.level as usize].offset,
                    "{what}: the level's address"
                );
                bindings.address_images.push(a);
            }
            let t = translate(&program, Stage::Kernel, &bindings)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            let halves = t.interface.uniform_halves;
            assert!(halves >= 4, "{name}: the texture table's address is read");
            assert!(t.interface.images.is_empty(), "{what}: no storage image");
            let mut uniforms = vec![0u32; halves.div_ceil(2) as usize];
            uniforms[0] = HEAP as u32;
            uniforms[1] = (HEAP >> 32) as u32;

            // The texture table: four images' pairs of descriptors, the
            // unused ones zero, as the driver uploads null descriptors.
            let mut mem: BTreeMap<u64, u32> = (0..8 * 6).map(|i| (HEAP + 4 * i, 0)).collect();
            let pbe = encode_pbe(&image);
            let at = HEAP + u64::from(2 * binding + 1) * 24;
            for (i, w) in pbe.chunks(4).enumerate() {
                mem.insert(at + 4 * i as u64, u32::from_le_bytes(w.try_into().unwrap()));
            }
            let span = tree.size.div_ceil(4) as usize;
            let mut images = vec![GuestImage {
                binding,
                tree: tree.clone(),
                level: layout.level,
                address: IMAGE,
                pack: Pack::R32,
            }];
            for (base, seed) in [(IMAGE, 0), (DST, 0x5a5a)] {
                if base == DST && dst.is_none() {
                    continue;
                }
                for (i, w) in noise(span, tree.size ^ u64::from(layout.level) ^ seed)
                    .into_iter()
                    .enumerate()
                {
                    mem.insert(base + 4 * i as u64, w);
                }
            }
            if let Some((b, pack, _)) = dst_written {
                images.push(GuestImage {
                    binding: b,
                    tree: tree.clone(),
                    level: layout.level,
                    address: DST,
                    pack,
                });
            }
            let before = Guest {
                words: mem,
                images,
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
    eprintln!("GZ16b and GZ16c image atomics:\n{}", table.join("\n"));
    eprintln!("with images through state slots, by address (GZ16c): {by_slot:?}");
    assert_eq!(
        by_slot,
        ["atomic_load_2d_r32ui", "atomic_store_2d_r32ui"],
        "the kernels with an image through a state slot beside the atomic"
    );
}
