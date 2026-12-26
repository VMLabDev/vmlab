//! The harness of spilled render targets (card GZ26b3 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GS3, GF40).
//!
//! The corpus `vmlab-hv-agx/tests/corpus/vk_spill.jsonl` holds the two
//! programs of Mesa's Vulkan driver (mesa-26.3.1, fec8830e) that write the
//! spilled render targets of `gs3-vk eight32`, eight RGBA32F attachments of
//! 100 by 70 of which the last four do not fit the 64 bytes of a sample of
//! the tilebuffer: the background program, which clears every attachment,
//! the first four with `st_tile` and the last four as images, and the
//! fragment program of the draw (`gs3-vk-eight.frag` with its epilog),
//! which writes the colour `(n / 8, 1 - n / 8, 0.5, 1)` into attachment
//! `n` the same two ways. Each line is what vmlab-hv's debug log printed
//! for that program in the seam of GZ26b3 (`measure/gz26b3/run.sh debug`):
//! its code, the descriptor table of `hk_usc_upload_spilled_rt_descs` that
//! its uniform pair `u0` names (a texture descriptor and a PBE descriptor
//! for each attachment), and its uniforms.
//!
//! For each program: H, the `imgw`s take their PBE descriptors from the
//! heap at `u0 + (2 n + 1) * 24` for the spilled `n` (the offsets the trace
//! follows through an `ldimm`, or a `mov` of a uniform the preamble fills,
//! after control flow); R, without an image by address for them the
//! translation refuses by name; E, with each PBE descriptor of the table
//! decoded into an image by address as the device does
//! (`draw::spilled_images`), the translation run at pixels of the frame
//! writes the colour of each spilled attachment at the pixel's 16 bytes of
//! its image in guest memory, and no other byte, and gives the first four
//! as its colour outputs, of the float class (`Bindings::float_targets`);
//! a pixel past the image, which Mesa's own bounds check drops, writes no
//! byte.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use serde_json::Value;
use vmlab_hv_agx::exec::{self, Env};
use vmlab_hv_agx::translate::{
    Bindings, Class, HEAP_IMAGE_SLOT, PAGE, PUSH_BYTES, Stage, TABLE_SECOND, TABLE_TOP,
    TexelTiling, heap_images, translate,
};

use super::image::{PBE_SIZE, decode_pbe};
use super::image_atomic_tests::{check_disasm, corpus, program_of};
use super::texture::Dimension;

/// The two programs of the corpus.
const PROGRAMS: usize = 2;
/// The frame of `gs3-vk eight32`.
const WIDTH: u32 = 100;
const HEIGHT: u32 = 70;
/// Attachments 0 to 3 are in the tilebuffer, 4 to 7 spilled.
const IN_TILE: u32 = 4;
const TARGETS: u32 = 8;
/// The device addresses of the address table of GD4 and of its zero bytes,
/// and the offset of a mapped page's device address from its VA.
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE: u64 = 0x4000_0000_0000;

fn bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The colour `gs3-vk eight32` gives attachment `n`: the clear, or the
/// triangle's.
fn colour(n: u32, clear: bool) -> [f32; 4] {
    let f = n as f32 / 8.0;
    if clear {
        [0.25, f, 0.75, 1.0]
    } else {
        [f, 1.0 - f, 0.5, 1.0]
    }
}

/// Guest memory behind the address table: the pages of `pages` (VAs),
/// each at `DEVICE + va`, holding `words` (by device address, zero where
/// absent); the table's two levels and the zero bytes.
struct Memory {
    pages: HashSet<u64>,
    table: HashMap<u64, u64>,
    words: RefCell<HashMap<u64, u32>>,
}

impl Memory {
    fn new(pages: HashSet<u64>) -> Memory {
        let mut table = HashMap::new();
        let mut seconds: HashMap<u64, u64> = HashMap::new();
        for &va in &pages {
            let chunk = va >> 25;
            let next = TABLE + 8 * TABLE_TOP + 8 * TABLE_SECOND * seconds.len() as u64;
            let second = *seconds.entry(chunk).or_insert(next);
            table.insert(TABLE + 8 * chunk, second);
            table.insert(second + 8 * ((va >> 14) & (TABLE_SECOND - 1)), DEVICE + va);
        }
        Memory {
            pages,
            table,
            words: RefCell::default(),
        }
    }

    fn mapped(&self, a: u64) -> bool {
        a >= DEVICE && self.pages.contains(&((a - DEVICE) & !(PAGE - 1)))
    }

    fn word(&self, a: u64) -> Option<u32> {
        if (TABLE..TABLE + 8 * (TABLE_TOP + 64 * TABLE_SECOND)).contains(&a) {
            let e = self.table.get(&(a & !7)).copied().unwrap_or(0);
            return Some(if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (ZERO..ZERO + 16).contains(&a) {
            return Some(0);
        }
        if !self.mapped(a) {
            return None;
        }
        Some(self.words.borrow().get(&a).copied().unwrap_or(0))
    }

    fn put(&self, va: u64, data: &[u8]) {
        for (i, w) in data.chunks(4).enumerate() {
            let mut b = [0u8; 4];
            b[..w.len()].copy_from_slice(w);
            self.words
                .borrow_mut()
                .insert(DEVICE + va + 4 * i as u64, u32::from_le_bytes(b));
        }
    }
}

#[test]
fn mesas_spilled_render_targets_are_written_by_address_as_the_frame_wants() {
    let corpus: Vec<Value> = corpus("vk_spill.jsonl");
    assert_eq!(corpus.len(), PROGRAMS, "the corpus of mesa-26.3.1");
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let clear = name == "background";
        let program = program_of(p);
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);

        // H: the PBE descriptor of each spilled target, from the heap.
        let heap = heap_images(&program).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut offsets: Vec<u32> = heap.iter().map(|h| h.offset).collect();
        offsets.sort_unstable();
        assert_eq!(
            offsets,
            (IN_TILE..TARGETS)
                .map(|n| (2 * n + 1) * PBE_SIZE as u32)
                .collect::<Vec<_>>(),
            "{name}: the PBE descriptors of the spilled targets"
        );
        assert!(heap.iter().all(|h| h.base == 0), "{name}: the table at u0");
        assert!(
            heap.iter().all(|h| h.slot >= HEAP_IMAGE_SLOT),
            "{name}: the slots of images by address"
        );

        // R: no image by address, a refusal by name.
        let mut bindings = Bindings {
            tile: (0..IN_TILE).map(|n| (16 * n, n)).collect(),
            samples: 1,
            float_targets: (0..TARGETS).collect(),
            ..Bindings::default()
        };
        let e = translate(&program, Stage::Fragment, &bindings).expect_err("no image by address");
        assert!(e.to_string().contains("no image by address"), "{name}: {e}");

        // The device's part: each PBE descriptor decoded into an image by
        // address, as `draw::spilled_images` does.
        let table_va = p["table_va"].as_u64().unwrap();
        let table = bytes(p["table"].as_str().unwrap());
        let mut images = Vec::new();
        let mut pages: HashSet<u64> = HashSet::new();
        for va in (table_va & !(PAGE - 1)..table_va + table.len() as u64).step_by(PAGE as usize) {
            pages.insert(va);
        }
        for h in &heap {
            let at = h.offset as usize;
            let image =
                decode_pbe(&table[at..at + PBE_SIZE]).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(image.dimension, Dimension::D2Array, "{name}: an EMRT PBE");
            let a = image
                .address_image(h.slot, [0, 1, 2, 3])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((a.layout.width, a.layout.height), (WIDTH, HEIGHT), "{name}");
            assert_eq!(a.format.bytes, 16, "{name}: RGBA32F");
            let TexelTiling::Linear { stride } = a.layout.tiling else {
                panic!("{name}: the linear images of gs3-vk");
            };
            assert!(stride >= 16 * WIDTH, "{name}: a row of {stride} bytes");
            let end = a.layout.base + u64::from(stride) * u64::from(HEIGHT);
            for va in (a.layout.base & !(PAGE - 1)..end).step_by(PAGE as usize) {
                pages.insert(va);
            }
            let n = h.offset / PBE_SIZE as u32 / 2;
            images.push((n, a.layout.base, stride));
            bindings.address_images.push(a);
        }
        let t = translate(&program, Stage::Fragment, &bindings)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let i = &t.interface;
        assert!(i.stores, "{name}: it writes guest memory");
        assert_eq!(i.push_bytes, PUSH_BYTES, "{name}: the address table only");
        let mut rts: Vec<(u32, Class)> = i.outputs.iter().map(|o| (o.rt, o.class)).collect();
        rts.sort_unstable_by_key(|(rt, _)| *rt);
        assert_eq!(
            rts,
            (0..IN_TILE).map(|n| (n, Class::Float)).collect::<Vec<_>>(),
            "{name}: the targets in the tilebuffer, as floats"
        );

        // E: at each pixel, the spilled colours by address and the others
        // as outputs.
        let uniforms: Vec<u32> = {
            let mut b = bytes(p["uniforms"].as_str().unwrap());
            b.resize(
                (i.uniform_halves as usize * 2)
                    .next_multiple_of(4)
                    .max(b.len()),
                0,
            );
            b.chunks(4)
                .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
                .collect()
        };
        let memory = Memory::new(pages);
        memory.put(table_va, &table);
        let push = [TABLE as u32, 0, ZERO as u32, 0];
        let none =
            |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("{name}: no image access") };
        for (x, y) in [
            (0, 0),
            (50, 49),
            (17, 3),
            (WIDTH - 1, HEIGHT - 1),
            (WIDTH, 3),
        ] {
            let what = format!("{name} at ({x}, {y})");
            let written: RefCell<Vec<u64>> = RefCell::default();
            let read = |a: u64| memory.word(a);
            let store = |a: u64, v: u32| {
                if !memory.mapped(a) {
                    return false;
                }
                written.borrow_mut().push(a);
                memory.words.borrow_mut().insert(a, v);
                true
            };
            let env = Env {
                frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
                sample_id: 0,
                invocation: [x, y, 0],
                uniforms: &uniforms,
                fetch: &none,
                read: &none,
                inputs: &exec::no_inputs,
                sample: &exec::no_samples,
                vertex: [0; 2],
                push: &push,
                memory: &read,
            };
            let fx =
                exec::run_device(&t.spirv, &env, &store).unwrap_or_else(|e| panic!("{what}: {e}"));
            for n in 0..IN_TILE {
                let out = fx
                    .outputs
                    .get(&n)
                    .unwrap_or_else(|| panic!("{what}: no rt {n}"));
                assert_eq!(
                    out.map(f32::from_bits),
                    colour(n, clear),
                    "{what}: rt {n} in the tilebuffer"
                );
            }
            let written = written.into_inner();
            if x >= WIDTH {
                assert!(written.is_empty(), "{what}: past the image, {written:x?}");
                continue;
            }
            let mut want = Vec::new();
            for &(n, base, stride) in &images {
                let at = DEVICE + base + u64::from(y) * u64::from(stride) + 16 * u64::from(x);
                let got: Vec<f32> = (0..4)
                    .map(|c| f32::from_bits(memory.word(at + 4 * c).unwrap()))
                    .collect();
                assert_eq!(got, colour(n, clear), "{what}: spilled rt {n}");
                want.extend((0..4).map(|c| at + 4 * c));
            }
            let mut written = written;
            written.sort_unstable();
            written.dedup();
            want.sort_unstable();
            assert_eq!(written, want, "{what}: the words written");
        }
    }
}

/// F5 of GZ26b3, modelled by GZ26b4: the fragment program of `gs3-vk
/// blend32`, the draw of `eight32` blended `ONE + ONE` into its attachments
/// (the corpus `vk_spill_blend.jsonl`, cut by `measure/gz26b4/cut.py` from
/// the debug log of its seam). It reads the four targets in the tilebuffer
/// with `ld_tile` (input attachments) and each spilled target with an `smpi`
/// of the texture descriptor 24 bytes before that target's PBE descriptor in
/// the table, as Mesa's `load_memory` does. With the image by address of the
/// PBE descriptor named at both slots, as `draw::spilled_images` names them,
/// every pixel of every target ends as the clear colour plus the triangle's:
/// the loads read the words the store then writes, and no other byte is
/// written.
#[test]
fn mesas_blend_into_a_spilled_render_target_loads_it_by_address() {
    use vmlab_hv_agx::translate::{DescriptorKind, INPUT_ATTACHMENT_BINDING, descriptors};
    let corpus: Vec<Value> = corpus("vk_spill_blend.jsonl");
    assert_eq!(corpus.len(), 1, "the blend program of mesa-26.3.1");
    let p = &corpus[0];
    let name = p["name"].as_str().unwrap();
    let program = program_of(p);
    if let Some(pre) = &program.preamble {
        check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
    }
    check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);
    let blended = |n: u32| -> [f32; 4] {
        let (c, t) = (colour(n, true), colour(n, false));
        [c[0] + t[0], c[1] + t[1], c[2] + t[2], c[3] + t[3]]
    };

    // H: a PBE descriptor and a texture descriptor of each spilled target.
    let heap = heap_images(&program).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut offsets: Vec<u32> = heap.iter().map(|h| h.offset).collect();
    offsets.sort_unstable();
    assert_eq!(
        offsets,
        (IN_TILE..TARGETS)
            .map(|n| (2 * n + 1) * PBE_SIZE as u32)
            .collect::<Vec<_>>(),
        "{name}: the PBE descriptors of the spilled targets"
    );
    let loads = descriptors(&program).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut loaded: Vec<u32> = loads
        .iter()
        .filter(|d| d.kind == DescriptorKind::Texture && d.base == 0)
        .map(|d| d.offset)
        .collect();
    loaded.sort_unstable();
    assert_eq!(
        loaded,
        (IN_TILE..TARGETS)
            .map(|n| 2 * n * PBE_SIZE as u32)
            .collect::<Vec<_>>(),
        "{name}: the texture descriptors the loads take"
    );

    // R: without images by address the loads are refused.
    let mut bindings = Bindings {
        tile: (0..IN_TILE).map(|n| (16 * n, n)).collect(),
        samples: 1,
        float_targets: (0..TARGETS).collect(),
        ..Bindings::default()
    };
    translate(&program, Stage::Fragment, &bindings).expect_err("no image by address");

    // The images by address, at the PBE's slot and at the load's.
    let table_va = p["table_va"].as_u64().unwrap();
    let table = bytes(p["table"].as_str().unwrap());
    let mut pages: HashSet<u64> = HashSet::new();
    for va in (table_va & !(PAGE - 1)..table_va + table.len() as u64).step_by(PAGE as usize) {
        pages.insert(va);
    }
    let mut images = Vec::new();
    for h in &heap {
        let at = h.offset as usize;
        let image = decode_pbe(&table[at..at + PBE_SIZE]).unwrap_or_else(|e| panic!("{name}: {e}"));
        let slots = std::iter::once(h.slot).chain(
            loads
                .iter()
                .filter(|d| {
                    d.kind == DescriptorKind::Texture
                        && d.base == h.base
                        && d.offset + PBE_SIZE as u32 == h.offset
                })
                .map(|d| d.slot),
        );
        let mut layout = None;
        for slot in slots {
            let a = image
                .address_image(slot, [0, 1, 2, 3])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            layout = Some(a.layout);
            bindings.address_images.push(a);
        }
        let layout = layout.unwrap();
        let TexelTiling::Linear { stride } = layout.tiling else {
            panic!("{name}: the linear images of gs3-vk");
        };
        let end = layout.base + u64::from(stride) * u64::from(HEIGHT);
        for va in (layout.base & !(PAGE - 1)..end).step_by(PAGE as usize) {
            pages.insert(va);
        }
        images.push((h.offset / PBE_SIZE as u32 / 2, layout.base, stride));
    }
    assert_eq!(
        bindings.address_images.len(),
        2 * images.len(),
        "{name}: two slots of each spilled target"
    );
    let t =
        translate(&program, Stage::Fragment, &bindings).unwrap_or_else(|e| panic!("{name}: {e}"));
    let i = &t.interface;
    assert!(i.stores, "{name}: it writes guest memory");
    let mut read_rts: Vec<u32> = i.attachments.iter().map(|a| a.slot).collect();
    read_rts.sort_unstable();
    assert_eq!(
        read_rts,
        (0..IN_TILE).collect::<Vec<_>>(),
        "{name}: the targets in the tilebuffer are read as input attachments"
    );

    // E: each pixel, the clear colour in place before the draw.
    let uniforms: Vec<u32> = {
        let mut b = bytes(p["uniforms"].as_str().unwrap());
        b.resize(
            (i.uniform_halves as usize * 2)
                .next_multiple_of(4)
                .max(b.len()),
            0,
        );
        b.chunks(4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
            .collect()
    };
    let memory = Memory::new(pages);
    memory.put(table_va, &table);
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("{name}: no texel fetch") };
    let tile = |binding: u32, _: u32, _: u32, _: u32| -> [u32; 4] {
        let rt = binding - INPUT_ATTACHMENT_BINDING;
        assert!(rt < IN_TILE, "{name}: an input attachment of rt {rt}");
        colour(rt, true).map(f32::to_bits)
    };
    for (x, y) in [(0, 0), (50, 49), (17, 3), (WIDTH - 1, HEIGHT - 1)] {
        let what = format!("{name} at ({x}, {y})");
        let mut want = Vec::new();
        for &(n, base, stride) in &images {
            let at = base + u64::from(y) * u64::from(stride) + 16 * u64::from(x);
            let words: Vec<u8> = colour(n, true)
                .iter()
                .flat_map(|c| c.to_le_bytes())
                .collect();
            memory.put(at, &words);
            want.extend((0..4).map(|c| DEVICE + at + 4 * c));
        }
        let written: RefCell<Vec<u64>> = RefCell::default();
        let read = |a: u64| memory.word(a);
        let store = |a: u64, v: u32| {
            if !memory.mapped(a) {
                return false;
            }
            written.borrow_mut().push(a);
            memory.words.borrow_mut().insert(a, v);
            true
        };
        let env = Env {
            frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
            sample_id: 0,
            invocation: [x, y, 0],
            uniforms: &uniforms,
            fetch: &none,
            read: &tile,
            inputs: &exec::no_inputs,
            sample: &exec::no_samples,
            vertex: [0; 2],
            push: &push,
            memory: &read,
        };
        let fx = exec::run_device(&t.spirv, &env, &store).unwrap_or_else(|e| panic!("{what}: {e}"));
        for n in 0..IN_TILE {
            let out = fx
                .outputs
                .get(&n)
                .unwrap_or_else(|| panic!("{what}: no rt {n}"));
            assert_eq!(
                out.map(f32::from_bits),
                blended(n),
                "{what}: rt {n} in the tilebuffer"
            );
        }
        for &(n, base, stride) in &images {
            let at = DEVICE + base + u64::from(y) * u64::from(stride) + 16 * u64::from(x);
            let got: Vec<f32> = (0..4)
                .map(|c| f32::from_bits(memory.word(at + 4 * c).unwrap()))
                .collect();
            assert_eq!(got, blended(n), "{what}: spilled rt {n}");
        }
        let mut written = written.into_inner();
        written.sort_unstable();
        written.dedup();
        want.sort_unstable();
        assert_eq!(written, want, "{what}: the words written");
    }
}

/// The byte of sample `s` of pixel (`x`, `y`) of a multisampled RGBA32F
/// image of 4 samples, `w` pixels across, from its base: elements of 64
/// bytes, the samples side by side, in tiles of 16 by 16 elements in raster
/// order with the bits of x and y in turn inside (`gs3-vk samples32` reads
/// it so).
fn sample32_offset(w: u32, x: u32, y: u32, s: u32) -> u64 {
    let across = w.div_ceil(16);
    let tile = u64::from((y / 16) * across + x / 16);
    let (mut ix, mut iy, mut inside, mut bit) = (x % 16, y % 16, 0u64, 0);
    while ix != 0 || iy != 0 {
        inside |= u64::from(ix & 1) << bit | u64::from(iy & 1) << (bit + 1);
        ix >>= 1;
        iy >>= 1;
        bit += 2;
    }
    (tile * 256 + inside) * 64 + u64::from(s) * 16
}

/// The multisampled case of GZ26b4: the background program and the
/// fragment program of `gs3-vk samples32`, `eight32` with 4 samples (the
/// corpus `vk_spill_ms.jsonl`, cut by `measure/gz26b4/cut.py`). Four samples
/// of RGBA32F fill the 64 bytes of the tilebuffer with attachment 0, so 1
/// to 7 spill. Each program loops over the samples, tests each against
/// `internal_coverage_mask` and stores it with an `imgw` of the buffer form
/// (GZ16e) whose offset in the table it writes inside the loop. Run once
/// for each sample, as the renderer runs a program that writes single
/// samples, each run writes that sample of each spilled target, 16 bytes
/// at its place in the tiling, and no other byte.
#[test]
fn mesas_multisampled_spilled_render_targets_are_written_a_sample_at_a_time() {
    const SAMPLES: u32 = 4;
    const IN_TILE_MS: u32 = 1;
    let corpus: Vec<Value> = corpus("vk_spill_ms.jsonl");
    assert_eq!(corpus.len(), PROGRAMS, "the corpus of mesa-26.3.1");
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let clear = name == "ms_background";
        let program = program_of(p);
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);

        // H: the offsets the trace follows inside the loop of the samples.
        let heap = heap_images(&program).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut offsets: Vec<u32> = heap.iter().map(|h| h.offset).collect();
        offsets.sort_unstable();
        assert_eq!(
            offsets,
            (IN_TILE_MS..TARGETS)
                .map(|n| (2 * n + 1) * PBE_SIZE as u32)
                .collect::<Vec<_>>(),
            "{name}: the PBE descriptors of the spilled targets"
        );

        let mut bindings = Bindings {
            tile: vec![(0, 0)],
            samples: SAMPLES,
            float_targets: (0..TARGETS).collect(),
            ..Bindings::default()
        };
        let e = translate(&program, Stage::Fragment, &bindings).expect_err("no image by address");
        assert!(e.to_string().contains("no image by address"), "{name}: {e}");

        let table_va = p["table_va"].as_u64().unwrap();
        let table = bytes(p["table"].as_str().unwrap());
        let mut pages: HashSet<u64> = HashSet::new();
        for va in (table_va & !(PAGE - 1)..table_va + table.len() as u64).step_by(PAGE as usize) {
            pages.insert(va);
        }
        let mut images = Vec::new();
        for h in &heap {
            let at = h.offset as usize;
            let image =
                decode_pbe(&table[at..at + PBE_SIZE]).unwrap_or_else(|e| panic!("{name}: {e}"));
            let a = image
                .address_image(h.slot, [0, 1, 2, 3])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let size = sample32_offset(WIDTH, 0, HEIGHT.next_multiple_of(16), 0);
            for va in (a.layout.base & !(PAGE - 1)..a.layout.base + size).step_by(PAGE as usize) {
                pages.insert(va);
            }
            images.push((h.offset / PBE_SIZE as u32 / 2, a.layout.base));
            bindings.address_images.push(a);
        }
        let t = translate(&program, Stage::Fragment, &bindings)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let i = &t.interface;
        assert!(i.stores, "{name}: it writes guest memory");
        let uniforms: Vec<u32> = {
            let mut b = bytes(p["uniforms"].as_str().unwrap());
            b.resize(
                (i.uniform_halves as usize * 2)
                    .next_multiple_of(4)
                    .max(b.len()),
                0,
            );
            b.chunks(4)
                .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
                .collect()
        };
        let memory = Memory::new(pages);
        memory.put(table_va, &table);
        let push = [TABLE as u32, 0, ZERO as u32, 0];
        let none =
            |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("{name}: no image access") };
        for (x, y) in [(0, 0), (50, 49), (17, 3), (WIDTH - 1, HEIGHT - 1)] {
            for s in 0..SAMPLES {
                let what = format!("{name} at ({x}, {y}) sample {s}");
                let written: RefCell<Vec<u64>> = RefCell::default();
                let read = |a: u64| memory.word(a);
                let store = |a: u64, v: u32| {
                    if !memory.mapped(a) {
                        return false;
                    }
                    written.borrow_mut().push(a);
                    memory.words.borrow_mut().insert(a, v);
                    true
                };
                let env = Env {
                    frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
                    sample_id: s as i32,
                    invocation: [x, y, 0],
                    uniforms: &uniforms,
                    fetch: &none,
                    read: &none,
                    inputs: &exec::no_inputs,
                    sample: &exec::no_samples,
                    vertex: [0; 2],
                    push: &push,
                    memory: &read,
                };
                exec::run_device(&t.spirv, &env, &store).unwrap_or_else(|e| panic!("{what}: {e}"));
                let mut want = Vec::new();
                for &(n, base) in &images {
                    let at = DEVICE + base + sample32_offset(WIDTH, x, y, s);
                    let got: Vec<f32> = (0..4)
                        .map(|c| f32::from_bits(memory.word(at + 4 * c).unwrap()))
                        .collect();
                    assert_eq!(got, colour(n, clear), "{what}: spilled rt {n}");
                    want.extend((0..4).map(|c| at + 4 * c));
                }
                let mut written = written.into_inner();
                written.sort_unstable();
                written.dedup();
                want.sort_unstable();
                assert_eq!(written, want, "{what}: the words written");
            }
        }
    }
}

/// GZ28e: the fragment shader of dEQP's `geometry.layered.*.
/// secondary_cmd_buffer` loads the storage image's texel at its pixel and
/// layer through state slot 0 (an `smpi` marked `rw`) and stores a texel
/// there through slot 1 (an `imgw`), the two descriptors its preamble
/// copies from the descriptor set. Its instructions as Mesa wrote them
/// (the log of the debug run of GZ28e), the colour arithmetic shortened
/// to halving blue and alpha. Without an image by address it is refused
/// by name; with the images `draw::storage_images` makes of the
/// two descriptors, the pixel's texel of its layer is read and written in
/// guest memory, at the place `Miptree::offset` gives, and no other word.
#[test]
fn a_fragment_shader_loads_and_stores_a_storage_image_by_address() {
    use super::draw::{SlotDescriptors, storage_images};
    use super::image_tests::{pair, shape};
    use super::miptree::{Miptree, Tiling};
    use vmlab_hv_agx::program::from_parts;

    const ADDRESS: u64 = 0x12_3456_0000;
    let main: Vec<u8> = [
        "f2001004",         // mov $r0l, thread_in_grid_x
        "f2021104",         // mov $r0h, thread_in_grid_y
        "fe11c0088000",     // mov $r4, ^r0l
        "fe15c1088000",     // mov $r5, ^r0h
        "f2190200",         // mov $r6, threadgroup_in_grid_z
        "7e21c80a8000",     // mov r8, ^r4
        "7e258a0a8000",     // mov r9, $r5
        "7e298c0a8000",     // mov r10, $r6
        "71015018006b2f00", // smpi r0_r1_r2_r3, ts0, ss0, ^r8, u12l, rw, 2d_array, xyzw, lod_min, a
        "3800",             // wait a
        "9a9dc6020200",     // fmul $r7, ^r3, 0.5
        "9a89c4020200",     // fmul $r2, ^r2, 0.5
        "7e31800a8000",     // mov r12, $r0
        "7e35820a8000",     // mov r13, $r1
        "7e39840a8000",     // mov r14, $r2
        "7e3d4e0a8000",     // mov r15, r7
        "f131d080014b",     // imgw r12_r13_r14_r15, ts1, ^r8, 0, 2d_array
        "8800",             // stop
    ]
    .iter()
    .flat_map(|s| bytes(s))
    .collect();
    let program = from_parts(&main, None).unwrap();
    let image_shape = shape(Tiling::Gpu, 4, 8, 8, 3);
    let (pbe, texture) = pair(image_shape, Dimension::D2Array, 0x28, 0, 0);
    let tree = Miptree::new(image_shape).unwrap();

    // R: no image by address, a refusal by name.
    let mut bindings = Bindings {
        samples: 1,
        ..Bindings::default()
    };
    let e = translate(&program, Stage::Fragment, &bindings).expect_err("no image by address");
    assert!(e.to_string().contains("rw outside a fetch"), "{e}");

    // The device's part: the two descriptors of the state slots.
    let found = SlotDescriptors {
        textures: HashMap::from([
            (0, texture[..].try_into().unwrap()),
            (1, pbe[..].try_into().unwrap()),
        ]),
        sources: HashMap::new(),
        classes: Vec::new(),
        samplers: HashMap::new(),
    };
    let images = storage_images(&found, &program.clone().into(), "the test")
        .unwrap()
        .0;
    assert_eq!(
        images.iter().map(|a| a.slot).collect::<Vec<_>>(),
        [1, 0],
        "the written image, then the loaded one"
    );
    bindings.address_images = images;
    let t = translate(&program, Stage::Fragment, &bindings).unwrap();
    let i = &t.interface;
    assert!(i.stores, "it writes guest memory");
    assert!(
        i.images.is_empty() && i.textures.is_empty(),
        "no host image"
    );
    assert_eq!(i.push_bytes, PUSH_BYTES, "the address table only");

    let pages: HashSet<u64> = (ADDRESS..ADDRESS + tree.size)
        .step_by(PAGE as usize)
        .collect();
    let memory = Memory::new(pages);
    // Each texel distinct, blue and alpha even so that half is exact.
    let texel = |x: u32, y: u32, layer: u32| -> u32 {
        u32::from_le_bytes([
            (x * 16 + y) as u8,
            (layer * 40 + 7) as u8,
            (2 * (x + y) + 100) as u8,
            (2 * layer + 200) as u8,
        ])
    };
    for layer in 0..3 {
        for y in 0..8 {
            for x in 0..8 {
                let at = tree.offset(0, layer, x, y);
                memory.put(ADDRESS + at, &texel(x, y, layer).to_le_bytes());
            }
        }
    }
    let before = memory.words.borrow().clone();
    let uniforms = vec![0u32; (i.uniform_halves as usize).div_ceil(2).max(8)];
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no host image access") };
    for (x, y, layer) in [(0, 0, 0), (3, 5, 1), (7, 7, 2)] {
        let what = format!("({x}, {y}) of layer {layer}");
        let written: RefCell<Vec<u64>> = RefCell::default();
        let read = |a: u64| memory.word(a);
        let store = |a: u64, v: u32| {
            if !memory.mapped(a) {
                return false;
            }
            written.borrow_mut().push(a);
            memory.words.borrow_mut().insert(a, v);
            true
        };
        let env = Env {
            frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
            sample_id: 0,
            invocation: [x, y, layer],
            uniforms: &uniforms,
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            sample: &exec::no_samples,
            vertex: [0; 2],
            push: &push,
            memory: &read,
        };
        exec::run_device(&t.spirv, &env, &store).unwrap_or_else(|e| panic!("{what}: {e}"));
        let at = DEVICE + ADDRESS + tree.offset(0, layer, x, y);
        assert_eq!(*written.borrow(), [at], "{what}: the one word of the texel");
        let [r, g, b, a] = texel(x, y, layer).to_le_bytes();
        assert_eq!(
            memory.word(at).unwrap().to_le_bytes(),
            [r, g, b / 2, a / 2],
            "{what}: the texel loaded, blue and alpha halved"
        );
    }
    // No other word changed.
    let after = memory.words.borrow();
    let changed = after
        .iter()
        .filter(|(a, w)| before.get(a) != Some(w))
        .count();
    assert_eq!(changed, 3, "the three texels only");
}

/// GZ33c: Mesa's program of GZ28e with a `zs_emit` of the depth `depth`
/// in front ([`zs_emit_of`]), translated with the tests `tests` and run at
/// one pixel whose old depth is `old`: whether it stored its texel by
/// address, and the interface of its translation.
fn store_after_zs_emit(
    tests: Option<vmlab_hv_agx::translate::ZsTests>,
    depth: f32,
    old: f32,
) -> (bool, vmlab_hv_agx::translate::Interface) {
    store_after(&zs_emit_of(depth), tests, old)
}

/// The instructions of a `zs_emit` of every sample with the depth `depth`.
fn zs_emit_of(depth: f32) -> Vec<String> {
    vec![
        "62040100".into(),                          // ldimm r1l, 1
        "7e023f20840c".into(),                      // and r0h, 255, r1l
        format!("6209{}", hex_le(depth.to_bits())), // ldimm r2, depth
        "41020420".into(),                          // zs_emit r0h, r2
    ]
}

/// [`store_after_zs_emit`] with the instructions `head` in front of the
/// program, at a pixel whose `FragCoord.z` is 0.25.
fn store_after(
    head: &[String],
    tests: Option<vmlab_hv_agx::translate::ZsTests>,
    old: f32,
) -> (bool, vmlab_hv_agx::translate::Interface) {
    use super::draw::{SlotDescriptors, storage_images};
    use super::image_tests::{pair, shape};
    use super::miptree::{Miptree, Tiling};
    use vmlab_hv_agx::program::from_parts;
    use vmlab_hv_agx::translate::DEPTH_INPUT_BINDING;

    const ADDRESS: u64 = 0x12_3456_0000;
    let main: Vec<u8> = head
        .iter()
        .map(String::as_str)
        .chain([
            "f2001004",         // mov $r0l, thread_in_grid_x
            "f2021104",         // mov $r0h, thread_in_grid_y
            "fe11c0088000",     // mov $r4, ^r0l
            "fe15c1088000",     // mov $r5, ^r0h
            "f2190200",         // mov $r6, threadgroup_in_grid_z
            "7e21c80a8000",     // mov r8, ^r4
            "7e258a0a8000",     // mov r9, $r5
            "7e298c0a8000",     // mov r10, $r6
            "71015018006b2f00", // smpi r0_r1_r2_r3, ts0, ss0, ^r8, u12l, rw, 2d_array, xyzw, lod_min, a
            "3800",             // wait a
            "9a9dc6020200",     // fmul $r7, ^r3, 0.5
            "9a89c4020200",     // fmul $r2, ^r2, 0.5
            "7e31800a8000",     // mov r12, $r0
            "7e35820a8000",     // mov r13, $r1
            "7e39840a8000",     // mov r14, $r2
            "7e3d4e0a8000",     // mov r15, r7
            "f131d080014b",     // imgw r12_r13_r14_r15, ts1, ^r8, 0, 2d_array
            "8800",             // stop
        ])
        .flat_map(bytes)
        .collect();
    let program = from_parts(&main, None).unwrap();
    let image_shape = shape(Tiling::Gpu, 4, 8, 8, 3);
    let (pbe, texture) = pair(image_shape, Dimension::D2Array, 0x28, 0, 0);
    let tree = Miptree::new(image_shape).unwrap();
    let found = SlotDescriptors {
        textures: HashMap::from([
            (0, texture[..].try_into().unwrap()),
            (1, pbe[..].try_into().unwrap()),
        ]),
        sources: HashMap::new(),
        classes: Vec::new(),
        samplers: HashMap::new(),
    };
    let images = storage_images(&found, &program.clone().into(), "the test")
        .unwrap()
        .0;
    let bindings = Bindings {
        samples: 1,
        address_images: images,
        zs_tests: tests,
        ..Bindings::default()
    };

    let pages: HashSet<u64> = (ADDRESS..ADDRESS + tree.size)
        .step_by(PAGE as usize)
        .collect();
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no host image access") };
    let t = translate(&program, Stage::Fragment, &bindings).unwrap();
    let uniforms = vec![0u32; (t.interface.uniform_halves as usize).div_ceil(2).max(8)];
    let memory = Memory::new(pages);
    let written: RefCell<Vec<u64>> = RefCell::default();
    let read = |a: u64| memory.word(a);
    let store = |a: u64, v: u32| {
        if !memory.mapped(a) {
            return false;
        }
        written.borrow_mut().push(a);
        memory.words.borrow_mut().insert(a, v);
        true
    };
    let depth_input = |binding: u32, _: u32, _: u32, _: u32| -> [u32; 4] {
        assert_eq!(binding, DEPTH_INPUT_BINDING, "only the depth input is read");
        [old.to_bits(), 0, 0, 0]
    };
    let env = Env {
        frag_coord: [0.5, 0.5, 0.25, 1.0],
        sample_id: 0,
        invocation: [0, 0, 0],
        uniforms: &uniforms,
        fetch: &none,
        read: &depth_input,
        inputs: &exec::no_inputs,
        sample: &exec::no_samples,
        vertex: [0; 2],
        push: &push,
        memory: &read,
    };
    exec::run_device(&t.spirv, &env, &store).unwrap();
    let written = written.into_inner();
    if !written.is_empty() {
        let at = DEVICE + ADDRESS + tree.offset(0, 0, 0, 0);
        assert_eq!(written, [at], "the one word of the texel");
    }
    (!written.is_empty(), t.interface)
}

/// The bytes of `v`, little-endian, in hex.
fn hex_le(v: u32) -> String {
    v.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// VK_COMPARE_OP_GREATER.
const GREATER: u8 = 4;

/// GZ33c (R6 of GZ32r): a fragment shader that runs its depth test in the
/// program (`zs_emit`) and then stores a spilled render target by address
/// stores only where the test passed. The host tests depth after the
/// shader and cannot stop a store to guest memory, so with the tests in
/// the bindings the program reads the old depth through the depth input
/// (`DEPTH_INPUT_BINDING`) and gates the `imgw` on the comparison.
/// Without them it reads no depth and stores unconditionally, as before.
#[test]
fn a_store_by_address_after_a_zs_emit_waits_for_the_depth_test() {
    use vmlab_hv_agx::translate::ZsTests;

    // The depth of the program before GZ33j: the bits 48, above 0.0.
    let depth = f32::from_bits(48);
    let tested = Some(ZsTests {
        depth: Some(GREATER),
        ..ZsTests::default()
    });
    let (stored, i) = store_after_zs_emit(None, depth, 0.0);
    assert!(!i.depth_input && !i.stencil_input);
    assert!(stored, "no test, a store");
    assert!(
        store_after_zs_emit(None, depth, 0.5).0,
        "no test, a store whatever the depth"
    );

    let (stored, i) = store_after_zs_emit(tested, depth, 0.0);
    assert!(i.depth_input, "the old depth is read");
    assert!(!i.stencil_input, "no stencil test, no stencil read");
    assert!(stored, "the test passes, a store");
    assert!(
        !store_after_zs_emit(tested, depth, 0.5).0,
        "the test fails, no store"
    );
}

/// GZ33j (N2 of #2216): the program's depth test agrees with the host's at
/// the edge of a 16-bit step. A 16-bit unorm depth with a stencil is
/// `D32_SFLOAT_S8_UINT` on the host, which compares the depth unrounded;
/// alone it is `D16_UNORM`, which rounds the depth to 16 bits first. A
/// depth a fifth of a step past the old depth `k / 65535` passes a
/// `GREATER` test unrounded and fails it rounded, and the program takes
/// the host's side in each case.
#[test]
fn the_depth_test_of_a_program_rounds_to_16_bits_only_where_the_host_does() {
    use super::draw::{host_depth_unorm16, zs_tests};
    use super::zs::{self, Compare, DepthFormat};

    let old = 32768.0f32 / 65535.0;
    let depth = (32768.0f32 + 0.2) / 65535.0;
    assert!(depth > old && (depth * 65535.0 + 0.5).floor() == 32768.0);

    let buffers = |depth_format| zs::Buffers {
        depth_format,
        depth: None,
        stencil: None,
        clear_depth: 0.0,
        clear_stencil: 0,
    };
    assert!(host_depth_unorm16(&buffers(DepthFormat::Unorm16), false));
    assert!(!host_depth_unorm16(&buffers(DepthFormat::Unorm16), true));
    assert!(!host_depth_unorm16(&buffers(DepthFormat::Float32), false));

    let state = zs::State {
        depth_compare: Compare::Greater,
        depth_write: true,
        stencil: None,
        scissor: false,
        depth_bias: false,
    };
    for (stencils, unorm16) in [(false, true), (true, false)] {
        let host = host_depth_unorm16(&buffers(DepthFormat::Unorm16), stencils);
        let tests = zs_tests(&state, host).unwrap().expect("a depth test");
        assert_eq!(tests.depth, Some(GREATER));
        assert_eq!(tests.depth_unorm16, unorm16, "stencils {stencils}");
        // D16_UNORM rounds and fails; D32_SFLOAT_S8_UINT does not and passes.
        assert_eq!(
            store_after_zs_emit(Some(tests), depth, old).0,
            !unorm16,
            "stencils {stencils}"
        );
    }
}

/// GZ31j: the vertex shader of dEQP's `memory.pipeline_barrier.all.*`
/// loads a storage image (an `smpi` marked `rw`) through state slot 0.
/// Written here as Mesa writes the fragment shader's load of GZ28e, the
/// texel at (the vertex number, 0) of layer 0 made the position. Without
/// an image by address it is refused by name, as the vertex shader of the
/// case was in GZ31f; with the image [`draw::storage_images`] makes of
/// the descriptor, each vertex reads its texel from guest memory.
#[test]
fn a_vertex_shader_loads_a_storage_image_by_address() {
    use super::draw::{SlotDescriptors, storage_images};
    use super::image_tests::{pair, shape};
    use super::miptree::{Miptree, Tiling};
    use vmlab_hv_agx::program::from_parts;

    const ADDRESS: u64 = 0x12_3456_0000;
    let main: Vec<u8> = [
        "7e218a0a8000",     // mov r8, $r5: the vertex number
        "622500000000",     // ldimm r9, 0
        "622900000000",     // ldimm r10, 0
        "71015018006b2f00", // smpi r0_r1_r2_r3, ts0, ss0, ^r8, u12l, rw, 2d_array, xyzw, lod_min, a
        "3800",             // wait a
        "11008080",         // st_var r0, 0
        "11048180",         // st_var r1, 1
        "11088280",         // st_var r2, 2
        "110c8380",         // st_var r3, 3
        "8800",             // stop
    ]
    .iter()
    .flat_map(|s| bytes(s))
    .collect();
    let program = from_parts(&main, None).unwrap();
    let image_shape = shape(Tiling::Gpu, 4, 8, 8, 3);
    let (_, texture) = pair(image_shape, Dimension::D2Array, 0x28, 0, 0);
    let tree = Miptree::new(image_shape).unwrap();

    let mut bindings = Bindings::default();
    let e = translate(&program, Stage::Vertex, &bindings).expect_err("no image by address");
    assert!(e.to_string().contains("rw outside a fetch"), "{e}");

    let found = SlotDescriptors {
        textures: HashMap::from([(0, texture[..].try_into().unwrap())]),
        sources: HashMap::new(),
        classes: Vec::new(),
        samplers: HashMap::new(),
    };
    let images = storage_images(&found, &program.clone().into(), "the test")
        .unwrap()
        .0;
    assert_eq!(images.iter().map(|a| a.slot).collect::<Vec<_>>(), [0]);
    bindings.address_images = images;
    let t = translate(&program, Stage::Vertex, &bindings).unwrap();
    let i = &t.interface;
    assert!(!i.stores, "it writes no guest memory");
    assert!(
        i.images.is_empty() && i.textures.is_empty(),
        "no host image"
    );
    assert_eq!(i.push_bytes, PUSH_BYTES, "the address table only");

    let pages: HashSet<u64> = (ADDRESS..ADDRESS + tree.size)
        .step_by(PAGE as usize)
        .collect();
    let memory = Memory::new(pages);
    let texel = |x: u32| -> [u8; 4] { [(x * 16) as u8, 40, (2 * x + 100) as u8, 255] };
    for x in 0..8 {
        memory.put(ADDRESS + tree.offset(0, 0, x, 0), &texel(x));
    }
    let uniforms = vec![0u32; (i.uniform_halves as usize).div_ceil(2).max(8)];
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no host image access") };
    for v in [0u32, 3, 7] {
        let read = |a: u64| memory.word(a);
        let env = Env {
            frag_coord: [0.0; 4],
            sample_id: 0,
            invocation: [0; 3],
            uniforms: &uniforms,
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            sample: &exec::no_samples,
            vertex: [v, 0],
            push: &push,
            memory: &read,
        };
        let fx = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("vertex {v}: {e}"));
        let want = texel(v).map(|c| (f32::from(c) / 255.0).to_bits());
        assert_eq!(fx.position, Some(want), "vertex {v}: its texel");
    }
}

/// GZ31t: the fragment shader of dEQP's
/// `binding_model.shader_access.*.storage_image.fragment.*` loads two
/// storage images in its preamble in the memory form (an `smpi` marked
/// `rw` with the base `du8` or `du10` of a descriptor set and an offset
/// the preamble puts in a register), at one texel for every pixel, adds
/// them and passes the sum to the main part in uniforms, which stores it.
/// Its instructions as Mesa wrote them (the log of the debug run of
/// GZ31t), one texel of the four. Without an image by address it is
/// refused by name, as S2 of GZ31h was; with the images
/// [`draw::storage_images`] makes of the two descriptors at their slots of
/// the memory form, the pixel's colour is the sum of the two texels read
/// from guest memory.
#[test]
fn a_fragment_shaders_preamble_loads_storage_images_in_the_memory_form_by_address() {
    use super::draw::{SlotDescriptors, storage_images};
    use super::image_tests::shape;
    use super::miptree::{Miptree, Shape, Tiling};
    use super::texture::{Texture, encode_texture};
    use vmlab_hv_agx::program::from_parts;
    use vmlab_hv_agx::translate::{MEMORY_SLOT, memory_image_loads};

    const FIRST: u64 = 0x12_3456_0000;
    const SECOND: u64 = 0x12_3460_0000;
    let preamble: Vec<u8> = [
        "e20500000000",             // ldimm $r1, 0
        "62000000",                 // ldimm r0l, 0
        "620906000000",             // ldimm r2, 6
        "7e0d820a8000",             // mov r3, $r1
        "71910400c26a6f0004000000", // smpi r4_r5_r6_r7, du8, r1, ss0, r2, r0l, rw, 2d, xyzw, lod_min, a
        "71a14400c26a6f8005000000", // smpi r8_r9_r10_r11, du10, r1, ss0, ^r2, r0l, rw, 2d, xyzw, lod_min, b
        "3800",                     // wait a
        "3801",                     // wait b
        "2a89c8022d00",             // fadd r2, ^r4, ^r8
        "c510a03d01803000",         // mov u13, r2
        "2a89ca222d00",             // fadd r2, ^r5, ^r9
        "c510c03d01803000",         // mov u14, r2
        "2a89cc422d00",             // fadd r2, ^r6, ^r10
        "c510e03d01803000",         // mov u15, r2
        "2a89ce622d00",             // fadd r2, ^r7, ^r11
        "c510003d02803000",         // mov u16, r2
        "8800",                     // stop
    ]
    .iter()
    .flat_map(|s| bytes(s))
    .collect();
    let main: Vec<u8> = [
        "7e119a098000",     // mov r4, u13
        "7e159c098000",     // mov r5, u14
        "7e199e098000",     // mov r6, u15
        "7e1da0098000",     // mov r7, u16
        "480c0000",         // pixwait 12, 0
        "09110004f0fc0003", // st_tile r4_r5_r6_r7, 0, 255, 0, u8norm, xyzw
        "8800",             // stop
    ]
    .iter()
    .flat_map(|s| bytes(s))
    .collect();
    let program = from_parts(&main, Some(&preamble)).unwrap();
    let image_shape = shape(Tiling::Gpu, 4, 8, 8, 1);
    let tree = Miptree::new(image_shape).unwrap();
    let descriptor = |address: u64, acceleration: Option<u64>| -> [u8; 24] {
        encode_texture(&Texture {
            dimension: Dimension::D2,
            channels: 0x28,
            kind: 0,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address,
            acceleration,
            sparse: false,
            // A compressed image is of 16 by 16 or more.
            shape: match acceleration {
                Some(_) => Shape {
                    compressed: true,
                    width: 32,
                    height: 32,
                    ..image_shape
                },
                None => image_shape,
            },
        })[..]
            .try_into()
            .unwrap()
    };
    let texture = |address: u64| descriptor(address, None);

    // The slots of the memory form, one for each base, in the order of
    // the loads.
    let slots = memory_image_loads(&program).unwrap();
    assert_eq!(slots, [MEMORY_SLOT, MEMORY_SLOT + 1]);

    // R: no image by address, a refusal by name.
    let mut bindings = Bindings {
        tile: vec![(0, 0)],
        samples: 1,
        ..Bindings::default()
    };
    let e = translate(&program, Stage::Fragment, &bindings).expect_err("no image by address");
    assert!(e.to_string().contains("rw outside a fetch"), "{e}");

    // The device's part: the two descriptors `slot_descriptors` read at
    // the two slots of the memory form.
    let found = SlotDescriptors {
        textures: HashMap::from([
            (MEMORY_SLOT, texture(FIRST)),
            (MEMORY_SLOT + 1, texture(SECOND)),
        ]),
        sources: HashMap::new(),
        classes: Vec::new(),
        samplers: HashMap::new(),
    };
    let (images, compressed) = storage_images(&found, &program.clone().into(), "the test").unwrap();
    assert_eq!(
        images.iter().map(|a| a.slot).collect::<Vec<_>>(),
        [MEMORY_SLOT, MEMORY_SLOT + 1]
    );
    assert!(compressed.is_empty());
    // GZ32r (B2 of GZ32n): a compressed texture is loaded so too, in the
    // layout of one that is not compressed, and given back with its
    // metadata for the draw to decompress first.
    const META: u64 = 0x7_0000_0000;
    let mut squeezed = found.clone();
    squeezed
        .textures
        .insert(MEMORY_SLOT + 1, descriptor(SECOND, Some(META)));
    let (same, compressed) =
        storage_images(&squeezed, &program.clone().into(), "the test").unwrap();
    assert_eq!(same[0], images[0]);
    assert_eq!(same[1].slot, MEMORY_SLOT + 1);
    assert_eq!(compressed.len(), 1);
    assert_eq!(
        (compressed[0].image.address, compressed[0].meta),
        (SECOND, META)
    );
    assert!(!compressed[0].image.shape.compressed);
    // N2 of GZ31t: a slot of the memory form with no descriptor is named
    // as such, not as a state slot.
    let e = storage_images(
        &SlotDescriptors::default(),
        &program.clone().into(),
        "the test",
    )
    .unwrap_err();
    assert!(
        e.contains(&format!(
            "a storage image loaded in the memory form (slot {MEMORY_SLOT}), whose descriptor no trace read"
        )),
        "{e}"
    );
    assert!(!e.contains("state store"), "{e}");
    bindings.address_images = images;
    let t = translate(&program, Stage::Fragment, &bindings).unwrap();
    let i = &t.interface;
    assert!(!i.stores, "it writes no guest memory");
    assert!(
        i.images.is_empty() && i.textures.is_empty(),
        "no host image"
    );
    assert_eq!(i.push_bytes, PUSH_BYTES, "the address table only");

    let pages: HashSet<u64> = [FIRST, SECOND]
        .iter()
        .flat_map(|&a| (a..a + tree.size).step_by(PAGE as usize))
        .collect();
    let memory = Memory::new(pages);
    // Each texel distinct; the one at (6, 0) is the one the shader loads.
    let texel = |base: u64, x: u32, y: u32| -> [u8; 4] {
        let k = (base == SECOND) as u32;
        [
            (x * 16 + y) as u8,
            (40 + 60 * k) as u8,
            (2 * (x + y) + 100 * k) as u8,
            (200 + 30 * k) as u8,
        ]
    };
    for base in [FIRST, SECOND] {
        for y in 0..8 {
            for x in 0..8 {
                memory.put(base + tree.offset(0, 0, x, y), &texel(base, x, y));
            }
        }
    }
    let unorm = |c: u8| f32::from(c) / 255.0;
    let (a, b) = (texel(FIRST, 6, 0), texel(SECOND, 6, 0));
    let want: Vec<f32> = (0..4).map(|c| unorm(a[c]) + unorm(b[c])).collect();
    let uniforms = vec![0u32; (i.uniform_halves as usize).div_ceil(2).max(32)];
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let none = |_: u32, _: u32, _: u32, _: u32| -> [u32; 4] { panic!("no host image access") };
    for (x, y) in [(0, 0), (3, 5), (7, 7)] {
        let read = |a: u64| memory.word(a);
        let env = Env {
            frag_coord: [x as f32 + 0.5, y as f32 + 0.5, 0.0, 1.0],
            sample_id: 0,
            invocation: [x, y, 0],
            uniforms: &uniforms,
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            sample: &exec::no_samples,
            vertex: [0; 2],
            push: &push,
            memory: &read,
        };
        let fx = exec::run(&t.spirv, &env).unwrap_or_else(|e| panic!("({x}, {y}): {e}"));
        let got: Vec<f32> = fx.outputs[&0].iter().map(|w| f32::from_bits(*w)).collect();
        assert_eq!(got, want, "({x}, {y}): the sum of the two texels at (6, 0)");
    }
}

/// GZ32b (V10 of GZ31v): a storage image that a fragment shader writes
/// (`imgw`) or loads (`smpi` marked `rw`) through a state slot that a
/// state store of the preamble fills at an offset the preamble computes
/// (`mov r4, u10` and `load ts0, du4, r4`, as `descriptorset_random`'s
/// preamble copies an element of an array of storage images) has no
/// descriptor before the draw: it is the probe's key's. So
/// `draw::storage_images` names no image of the slot, where it refused
/// "a storage image of state slot 0, which no state store fills", and the
/// translation takes the probe.
#[test]
fn a_storage_image_through_a_slot_filled_at_a_computed_offset_is_the_probes() {
    use super::draw::{SlotDescriptors, storage_images};
    use vmlab_hv_agx::program::from_parts;
    use vmlab_hv_agx::translate::{Computed, computed_samples, computed_state_slots};

    let pre: Vec<u8> = [
        "7e1194098000",     // mov r4, u10
        "ed00102000000010", // load ts0, du4, r4, a
        "8800",             // stop
    ]
    .iter()
    .flat_map(|s| bytes(s))
    .collect();
    for access in [
        "f1a18c80004a0000",         // imgw r8_r9_r10_r11, ts0, r6, 0, 2d
        "71a10c20006a210000100000", // smpi r8, ts0, ss0, r6, u48l, rw, 2d, x, lod_min, a
    ] {
        let main: Vec<u8> = [access, "8800"].iter().flat_map(|s| bytes(s)).collect();
        let program = from_parts(&main, Some(&pre)).unwrap();
        assert_eq!(computed_state_slots(&program).unwrap(), vec![0], "{access}");
        assert_eq!(computed_samples(&program).unwrap(), 1, "{access}");
        let found = SlotDescriptors {
            textures: HashMap::new(),
            sources: HashMap::new(),
            classes: Vec::new(),
            samplers: HashMap::new(),
        };
        let images = storage_images(&found, &program.clone().into(), "the test")
            .unwrap()
            .0;
        assert!(images.is_empty(), "{access}");
        let bindings = Bindings {
            samples: 1,
            computed: Computed::Probe,
            ..Bindings::default()
        };
        let t = translate(&program, Stage::Fragment, &bindings).unwrap();
        assert!(t.interface.computed, "{access}");
    }
}

/// GZ32h (N2 of #2143): `image_slots` passed a translate error of the
/// trace that finds the computed slots on as no slot at all
/// (`unwrap_or_default`), and named the image of `ts0` as the renderer's.
/// A state store in the main program is such an error: it is passed on by
/// name, and so is it by `storage_images` and `written_images`.
#[test]
fn image_slots_passes_on_an_error_of_the_computed_slots() {
    use super::draw::{SlotDescriptors, storage_images, written_images};
    use vmlab_hv_agx::program::from_parts;

    let pre: Vec<u8> = ["7e1194098000", "8800"] // mov r4, u10; stop
        .iter()
        .flat_map(|s| bytes(s))
        .collect();
    let main: Vec<u8> = [
        "ed00102000000010", // load ts0, du4, r4, a
        "f1a18c80004a0000", // imgw r8_r9_r10_r11, ts0, r6, 0, 2d
        "8800",             // stop
    ]
    .iter()
    .flat_map(|s| bytes(s))
    .collect();
    let program = from_parts(&main, Some(&pre)).unwrap();
    let why = "a state store outside the preamble";
    let e = super::compute::image_slots(&program).unwrap_err();
    assert!(e.contains(why), "{e}");
    let found = SlotDescriptors {
        textures: HashMap::new(),
        sources: HashMap::new(),
        classes: Vec::new(),
        samplers: HashMap::new(),
    };
    let e = storage_images(&found, &program.clone().into(), "the test").unwrap_err();
    assert!(e.starts_with("the test: ") && e.contains(why), "{e}");
    let e = written_images(&Bindings::default(), &program.clone().into()).unwrap_err();
    assert!(e.contains(why), "{e}");
}

/// GZ32r: the texture beside a multisampled spilled render target's PBE
/// is the multisampled image a load reads, where the PBE is the one-sample
/// buffer form the store addresses. A loaded image of more than one sample
/// replaces the spilled image of its slot; one of one sample does not, and
/// the PBE's own slot keeps its image.
#[test]
fn a_multisampled_loaded_image_replaces_the_spilled_image_of_its_slot() {
    use super::draw::with_loaded;
    use super::image::WrittenImage;
    use super::image_tests::shape;
    use super::miptree::{Shape, Tiling};
    let image = |s: Shape| WrittenImage {
        dimension: Dimension::D2Array,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: 0x12_3456_0000,
        shape: s,
    };
    let buffer = image(Shape {
        linear_stride: 16384 * 4,
        ..shape(Tiling::Linear, 4, 16384, 2, 1)
    });
    let buffer = WrittenImage {
        dimension: Dimension::D2,
        ..buffer
    };
    let ms = image(Shape {
        samples: 2,
        ..shape(Tiling::Gpu, 4, 32, 32, 1)
    });
    let one = image(shape(Tiling::Gpu, 4, 32, 32, 1));
    let spilled = vec![
        buffer.address_image(0x48, [0, 1, 2, 3]).unwrap(),
        buffer.address_image(0x30, [0, 1, 2, 3]).unwrap(),
    ];

    let mut with_ms = spilled.clone();
    let loaded = ms.address_image(0x30, [0, 1, 2, 3]).unwrap();
    with_loaded(&mut with_ms, vec![loaded]);
    assert_eq!(with_ms, [spilled[0], loaded]);

    let mut with_one = spilled.clone();
    let plain = one.address_image(0x30, [0, 1, 2, 3]).unwrap();
    with_loaded(&mut with_one, vec![plain]);
    assert_eq!(with_one, [spilled[0], spilled[1], plain]);
}

/// GZ33j (C9 of GZ33c, N1 of #2216): a draw whose fragment shader reads
/// the depth and stencil attachment for its tests is issued one primitive
/// at a time, each in a rendering begun after the one before, so a strip
/// or a fan, whose primitives share vertices, is made the list of its
/// primitives as a draw that stores by address is. Without that it was
/// issued whole and read the depth from before the draw, not from its own
/// earlier primitives. A draw that reads neither stays a strip.
#[test]
fn a_strip_or_a_fan_that_reads_the_depth_for_its_tests_is_drawn_as_a_list() {
    use super::draw::{Topology, split_draws};
    use super::probe_set_tests::{a_draw, shader};

    let mut tests_depth = shader(false, false);
    tests_depth.depth_input = true;
    let mut tests_stencil = shader(false, false);
    tests_stencil.stencil_input = true;
    let of = |fs: usize, topology: Topology, count: u32| {
        let mut d = a_draw(0, fs);
        d.topology = topology;
        d.count = count;
        d
    };
    let mut plan = super::draw::Plan {
        shaders: vec![shader(false, false), tests_depth, tests_stencil],
        draws: vec![
            of(1, Topology::TriangleStrip, 5),
            of(1, Topology::TriangleFan, 5),
            of(2, Topology::LineStrip, 4),
            of(0, Topology::TriangleStrip, 5),
        ],
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    assert!(plan.split(&plan.draws[0]) && plan.split(&plan.draws[2]));
    assert!(!plan.split(&plan.draws[3]));
    split_draws(&mut plan).unwrap();
    let indices = |n: usize| -> Vec<u32> {
        let i = plan.draws[n].indices.as_ref().expect("a list's indices");
        assert!(i.wide && !i.restart);
        i.bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect()
    };
    let (strip, fan, lines, kept) = (
        &plan.draws[0],
        &plan.draws[1],
        &plan.draws[2],
        &plan.draws[3],
    );
    assert_eq!((strip.topology, strip.count), (Topology::Triangles, 9));
    assert_eq!((fan.topology, fan.count), (Topology::Triangles, 9));
    assert_eq!((lines.topology, lines.count), (Topology::Lines, 6));
    assert_eq!(indices(0), [0, 1, 2, 1, 3, 2, 2, 3, 4]);
    assert_eq!(indices(1), [1, 2, 0, 2, 3, 0, 3, 4, 0]);
    assert_eq!(indices(2), [0, 1, 1, 2, 2, 3]);
    assert_eq!((kept.topology, kept.count), (Topology::TriangleStrip, 5));
    assert!(kept.indices.is_none());
    // Each list is issued a primitive at a time, a rendering for each.
    for d in &plan.draws[..3] {
        assert!(plan.reads_zs_of(d));
        assert!(super::draw::primitive_vertices(d.topology).is_some());
    }
}

/// GZ33j (C8 of GZ33c): a program that writes guest memory by address with
/// no `zs_emit` is gated by the draw's tests where the AGX runs them (the
/// comment of Mesa's `agx_nir_lower_sample_mask.c`). A `sample_mask` runs
/// them for the samples it names and keeps live, at `FragCoord.z` (0.25
/// here) when no `zs_emit` wrote a depth; a program with neither is
/// tested before it runs, so a failed sample stores nothing.
#[test]
fn a_store_by_address_without_a_zs_emit_waits_for_the_tests_where_the_agx_runs_them() {
    use vmlab_hv_agx::translate::ZsTests;

    // `sample_mask 255, 255`: every sample is tested.
    let tested_here = vec!["c17fbf0f".to_string()];
    let tests = Some(ZsTests {
        depth: Some(GREATER),
        ..ZsTests::default()
    });
    for (head, what) in [(&tested_here, "sample_mask"), (&Vec::new(), "neither")] {
        let (stored, i) = store_after(head, None, 0.5);
        assert!(stored && !i.depth_input, "{what}: no tests, a store");
        let (stored, i) = store_after(head, tests, 0.0);
        assert!(i.depth_input, "{what}: the old depth is read");
        assert!(stored, "{what}: 0.25 > 0.0 passes, a store");
        assert!(
            !store_after(head, tests, 0.5).0,
            "{what}: 0.25 > 0.5 fails, no store"
        );
    }
}

/// GZ33z (an open point of GZ33r): a program with a `zs_emit` and a
/// `sample_mask` runs the tests for its store by address at the `zs_emit`
/// only, as the AGX does (rule 5 of Mesa's `agx_nir_lower_sample_mask.c`:
/// `zs_emit` triggers the tests, and a `sample_mask` then only
/// discards). A `sample_mask 255, 255` at `FragCoord.z` 0.25 ahead of a
/// `zs_emit` of 0.75 under a `GREATER` test over 0.5 would fail, and the
/// `zs_emit`'s test passes: the store happens. A `zs_emit` of 0.25 fails
/// its test, and no store happens.
#[test]
fn a_store_by_address_in_a_program_with_a_zs_emit_waits_for_its_tests_only() {
    use vmlab_hv_agx::translate::ZsTests;

    let tests = Some(ZsTests {
        depth: Some(GREATER),
        ..ZsTests::default()
    });
    let sample_mask = "c17fbf0f".to_string(); // sample_mask 255, 255
    for (depth, stored) in [(0.75f32, true), (0.25, false)] {
        let mut before = vec![sample_mask.clone()];
        before.extend(zs_emit_of(depth));
        let mut after = zs_emit_of(depth);
        after.push(sample_mask.clone());
        for (head, what) in [
            (&before, "sample_mask, zs_emit"),
            (&after, "zs_emit, sample_mask"),
        ] {
            let (s, i) = store_after(head, tests, 0.5);
            assert!(i.depth_input, "{what}: the old depth is read");
            assert_eq!(s, stored, "{what}: a zs_emit of {depth} over 0.5");
        }
    }
}
