//! The tilebuffer of a render pass of the Vulkan driver (phase asahi GS3,
//! card GZ26b of `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-l): the tile
//! offset and the sRGB of each stored attachment from the stores of the
//! end-of-tile program (F4, F5 of `GZ26-REPORT.md`), the samples of the
//! job and its sample locations (GX18). None of them needs a device.

use std::collections::HashMap;

use ash::vk;
use vmlab_hv_agx::program::{Program, decode_run};

use super::background;
use super::target::{self, Format, Layout, Target, TileStore, Tilebuffer, View};

fn at(index: u32, format: Format) -> Target {
    Target::plain(index, format, Layout::GpuTiled, 16, 16, 0x1_0000_0000)
}

fn store(offset: u32, slot: u32, format: &'static str) -> TileStore {
    TileStore {
        offset,
        slot,
        format,
        ms: false,
        layered: false,
    }
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// `ldimm r0, offset`: Mesa's end-of-tile program loads each tile offset
/// this way (the corpus of `tests/bg_eot.rs`).
fn ldimm(offset: u32) -> String {
    format!("6201{}", hex_le(offset))
}

fn hex_le(v: u32) -> String {
    v.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// `imgwblk r0l, ts<slot>, r0, 0, 2d, <format>`, from the corpus's
/// encoding: the slot in the low bits of byte 4, the format's high bits
/// in byte 8 (`i32` 0x09, `srgba8` 0x0d).
fn imgwblk(slot: u8, format: u8) -> String {
    format!("b1800080{slot:02x}4a0000{format:02x}00")
}

/// No uniform half whose value is known.
fn none() -> HashMap<u16, u16> {
    HashMap::new()
}

/// `mov r0l, u2l`: the 16-bit `mov` of `vmlab_hv_agx::isa` (opcode
/// `1111110`, `mov` in bits 26:27 and 38:39) with destination field 0
/// (`r0l`) and source field 0x104 (a 16-bit uniform, half 4), the fields
/// as that table decodes them. Written from our table, not taken from a
/// program of Apple's (YS2).
const MOV_R0L_U2L: &str = "7e0004098000";

fn program(main: &str) -> Program {
    Program {
        preamble: None,
        main: decode_run(&hex(main), "main").unwrap(),
    }
}

/// The stores of an end-of-tile program are its `imgwblk`s, each with the
/// constant its offset register holds and the format it names.
#[test]
fn the_stores_of_an_end_of_tile_program_are_its_offsets_and_formats() {
    let code = format!(
        "{}{}{}{}8800",
        ldimm(0),
        imgwblk(0, 0x09),
        ldimm(8),
        imgwblk(1, 0x0d)
    );
    let stores = background::tile_stores(&program(&code), &none()).unwrap();
    assert_eq!(stores, [store(0, 0, "i32"), store(8, 1, "srgba8")]);
    // An offset that is no constant loaded before the store.
    let why = background::tile_stores(&program(&format!("{}8800", imgwblk(0, 0x09))), &none())
        .unwrap_err();
    assert!(why.contains("not a constant"), "{why}");
}

/// Card #2867, GPU YC5, stop G15: Apple's driver of 13.5 moves the tile
/// offset from a uniform half its USC words fill (`mov r0l, u<n>`, then
/// the store). That half's value is the store's offset; a half no word
/// fills is no constant, and the refusal names what wrote the register.
#[test]
fn a_tile_offset_moved_from_a_known_uniform_half_is_the_stores_offset() {
    let code = program(&format!("{MOV_R0L_U2L}{}8800", imgwblk(0, 0x0d)));
    let mov = &code.main[0];
    assert_eq!(mov.op, vmlab_hv_agx::isa::Op::Mov);
    assert_eq!(
        (mov.srcs[0].kind, mov.srcs[0].value, mov.srcs[0].size),
        (vmlab_hv_agx::isa::Kind::Uniform, 4, 16)
    );
    assert_eq!((mov.dests[0].value, mov.dests[0].size), (0, 16));
    let uniforms = HashMap::from([(4, 8), (5, 0)]);
    let stores = background::tile_stores(&code, &uniforms).unwrap();
    assert_eq!(stores, [store(8, 0, "srgba8")]);
    // The half is not filled by any uniform word.
    let why = background::tile_stores(&code, &HashMap::from([(5, 8)])).unwrap_err();
    assert!(why.contains("not a constant"), "{why}");
    assert!(why.contains("Mov at +0x0 wrote it"), "{why}");
    // A load of the offset from memory is named by its writer too.
    let why = background::tile_stores(&program(&format!("{}8800", imgwblk(0, 0x09))), &none())
        .unwrap_err();
    assert!(
        why.contains("nothing before it in its part wrote it"),
        "{why}"
    );
}

/// G15 in the translation of the end-of-tile program (the check of
/// `background::end_of_tile`): the store whose offset a `mov` from a
/// uniform half gives translates when the bindings give that half's value,
/// to a store of the target behind that offset, and is refused without it.
#[test]
fn an_end_of_tile_store_of_an_offset_from_a_known_uniform_half_translates() {
    use vmlab_hv_agx::translate::{Bindings, Stage, translate};
    let code = program(&format!("{MOV_R0L_U2L}{}8800", imgwblk(0, 0x0d)));
    let mut bindings = Bindings {
        tile: vec![(8, 0)],
        samples: 1,
        ..Bindings::default()
    };
    let why = translate(&code, Stage::Compute, &bindings)
        .unwrap_err()
        .to_string();
    assert!(why.contains("not a known constant"), "{why}");
    bindings.uniform_values = vec![(4, 8)];
    let t = translate(&code, Stage::Compute, &bindings).unwrap();
    let tiles: Vec<u32> = t.interface.tiles.iter().map(|i| i.slot).collect();
    let images: Vec<u32> = t.interface.images.iter().map(|i| i.slot).collect();
    assert_eq!((tiles, images), (vec![0], vec![0]));
    // Another value of the half is another offset, here of no target.
    bindings.uniform_values = vec![(4, 16)];
    let why = translate(&code, Stage::Compute, &bindings)
        .unwrap_err()
        .to_string();
    assert!(why.contains("no render target at tile offset 16"), "{why}");
}

/// Reviewer note F1 of #1845: the main program does not start with the
/// preamble's registers, so a main-program store whose offset register
/// only the preamble loaded is refused by name, and the same store with
/// its own `ldimm` in the main program is taken.
#[test]
fn a_main_program_store_of_an_offset_the_preamble_set_is_refused() {
    let with_preamble = |main: String| Program {
        preamble: Some(decode_run(&hex(&format!("{}8800", ldimm(8))), "preamble").unwrap()),
        main: decode_run(&hex(&main), "main").unwrap(),
    };
    let why = background::tile_stores(&with_preamble(format!("{}8800", imgwblk(0, 0x09))), &none())
        .unwrap_err();
    assert!(why.contains("set only in the preamble"), "{why}");
    let stores = background::tile_stores(
        &with_preamble(format!("{}{}8800", ldimm(4), imgwblk(0, 0x09))),
        &none(),
    )
    .unwrap();
    assert_eq!(stores, [store(4, 0, "i32")]);
}

/// F5: an attachment that the render pass does not store keeps its place
/// in the tilebuffer, so the offsets are the stores', not a layout of the
/// stored targets alone.
#[test]
fn the_offsets_are_the_stores_when_an_attachment_is_not_stored() {
    // Mesa's layout of RGBA16F at 0 and R32F at 8; with render target 0
    // not stored, a layout of render target 1 alone would put it at 0.
    let mut targets = [at(1, Format::R32Float)];
    assert_eq!(target::tile_offsets(&targets).unwrap(), [(0, 1)]);
    let tile = target::tilebuffer(&mut targets, &[store(8, 1, "i32")]).unwrap();
    assert_eq!(
        tile,
        Tilebuffer {
            offsets: vec![(8, 1)],
            samples: 1,
            layered: false,
        }
    );
    // Eight stored attachments, each where its store says.
    let mut eight: Vec<Target> = (0..8).map(|i| at(i, Format::Rgba8Unorm)).collect();
    let stores: Vec<TileStore> = (0..8).map(|i| store(4 * (7 - i), i, "u8norm")).collect();
    let tile = target::tilebuffer(&mut eight, &stores).unwrap();
    assert_eq!(
        tile.offsets,
        (0..8).map(|i| (4 * (7 - i), i)).collect::<Vec<_>>()
    );
}

/// F4: the Vulkan driver's PBE names no sRGB; a store in `srgba8` makes
/// the target sRGB, and its host attachment the sRGB format.
#[test]
fn a_store_in_srgba8_makes_its_target_srgb() {
    let mut targets = [at(0, Format::Rgba8Unorm), at(1, Format::Bgra8Unorm)];
    let tile = target::tilebuffer(
        &mut targets,
        &[store(0, 0, "srgba8"), store(4, 1, "srgba8")],
    )
    .unwrap();
    assert_eq!(tile.offsets, [(0, 0), (4, 1)]);
    assert_eq!(targets[0].format, Format::Rgba8Srgb);
    assert_eq!(targets[1].format, Format::Bgra8Srgb);
    assert_eq!(
        super::vulkan::host_format(targets[0].format),
        Some(vk::Format::R8G8B8A8_SRGB)
    );
    // An sRGB target is 4-aligned in the tile, as Mesa places it.
    assert_eq!(targets[0].format.tile_align(), 4);
}

/// What the tilebuffer refuses by name.
#[test]
fn the_tilebuffer_refuses_stores_that_are_not_the_targets() {
    let refuse = |targets: &mut [Target], stores: &[TileStore], what: &str| {
        let why = target::tilebuffer(targets, stores).unwrap_err();
        assert!(why.contains(what), "{why}");
    };
    let rgba8 = || at(0, Format::Rgba8Unorm);
    refuse(&mut [rgba8()], &[], "does not store it");
    refuse(
        &mut [rgba8()],
        &[store(0, 0, "u8norm"), store(4, 0, "u8norm")],
        "stores it twice",
    );
    refuse(
        &mut [rgba8()],
        &[store(0, 0, "u8norm"), store(4, 3, "u8norm")],
        "names no stored render target",
    );
    refuse(
        &mut [at(0, Format::R32Float)],
        &[store(0, 0, "srgba8")],
        "stored as srgba8",
    );
    refuse(
        &mut [at(0, Format::Rgba8Srgb)],
        &[store(0, 0, "u8norm")],
        "an sRGB target",
    );
    refuse(
        &mut [at(0, Format::R32Float)],
        &[store(2, 0, "i32")],
        "aligned to 4",
    );
    refuse(
        &mut [at(0, Format::Rgba32Float)],
        &[store(56, 0, "i32")],
        "not inside",
    );
    refuse(
        &mut [at(0, Format::Rgba8Unorm), at(1, Format::Rgba8Unorm)],
        &[store(0, 0, "u8norm"), store(2, 1, "u8norm")],
        "overlap",
    );
    let ms = Target {
        view: View {
            samples: 4,
            ..View::PLAIN
        },
        ..rgba8()
    };
    refuse(
        &mut [ms],
        &[store(0, 0, "u8norm")],
        "dimension 2d in a job of 4",
    );
    // 48 bytes a sample at 4 samples pass the bytes of a tile.
    refuse(
        &mut [
            Target {
                format: Format::Rgba32Float,
                ..ms
            },
            Target {
                index: 1,
                format: Format::Rgba32Float,
                ..ms
            },
            Target {
                index: 2,
                format: Format::Rgba32Float,
                ..ms
            },
        ],
        &[
            TileStore {
                ms: true,
                ..store(0, 0, "i32")
            },
            TileStore {
                ms: true,
                ..store(16, 1, "i32")
            },
            TileStore {
                ms: true,
                ..store(32, 2, "i32")
            },
        ],
        "bytes of a tile",
    );
}

/// The samples of a job are its targets', one count for all of them, and
/// Mesa's layout is taken at them.
#[test]
fn the_samples_of_a_job_are_its_targets() {
    let four = |index| Target {
        view: View {
            samples: 4,
            ..View::PLAIN
        },
        ..at(index, Format::Rgba32Float)
    };
    assert_eq!(target::job_samples(&[]).unwrap(), 1);
    assert_eq!(target::job_samples(&[four(0), four(1)]).unwrap(), 4);
    let why = target::job_samples(&[four(0), at(1, Format::R8Unorm)]).unwrap_err();
    assert!(why.contains("two sample counts"), "{why}");
    // Two RGBA32F targets fit a sample at one sample, and the second
    // spills at four (32 bytes by 256 pixels by 4 samples).
    let tile = Tilebuffer::of(&[at(0, Format::Rgba32Float), at(1, Format::Rgba32Float)]).unwrap();
    assert_eq!(tile.offsets, [(0, 0), (16, 1)]);
    let why = Tilebuffer::of(&[four(0), four(1)]).unwrap_err();
    assert!(why.contains("at 4 sample(s)"), "{why}");
}

/// GX18: the standard sample locations, or none, are drawn; locations the
/// program sets are refused by name.
#[test]
fn sample_locations_the_program_sets_are_refused() {
    for samples in [1, 2, 4] {
        let standard = target::default_sample_locations(samples).unwrap();
        target::sample_locations(standard, samples).unwrap();
        target::sample_locations(0, samples).unwrap();
    }
    let why = target::sample_locations(0x88, 4).unwrap_err();
    assert!(why.contains("GX18"), "{why}");
    let why = target::sample_locations(0x1234_5678, 4).unwrap_err();
    assert!(why.contains("VK_EXT_sample_locations"), "{why}");
}

/// GH14: eight colour attachments fit the host's `maxColorAttachments` of
/// 8 (RADV and both lavapipes, GZ21), and a draw that reads the tile of
/// all eight (GH3) fits a host whose shader takes eight input
/// attachments. A ninth attachment, or a host that takes fewer input
/// attachments than a draw reads, is refused by name.
#[test]
fn eight_attachments_with_the_local_read_of_all_eight_fit_the_host_check() {
    use super::vulkan::host_attachments;
    host_attachments("host", 8, [8, 0, 3], 8, 8).unwrap();
    host_attachments("host", 0, [], 8, 8).unwrap();
    let why = host_attachments("host", 9, [], 8, 8).unwrap_err();
    assert!(
        why.contains("maxColorAttachments") && why.contains("GH14"),
        "{why}"
    );
    let why = host_attachments("host", 8, [2, 8], 8, 7).unwrap_err();
    assert!(why.starts_with("draw 1 reads the tile of 8"), "{why}");
}

/// GZ31e: the layers a render draws. A render that stores no render
/// target (the depth-only clears of GZ31's `multiple_layers` and
/// `cube_layers` cases) has no end-of-tile store of one layer, so it
/// draws its vertex job's layers; a render whose end-of-tile program
/// stores one layer of a target is still refused past one.
#[test]
fn a_render_of_no_render_target_draws_the_layers_of_its_vertex_job() {
    use super::vulkan::render_layers;
    assert_eq!(render_layers(&[], false, Some(12)), Ok(12));
    assert_eq!(render_layers(&[], false, None), Ok(1));
    assert_eq!(render_layers(&[], false, Some(0)), Ok(1));
    let one = Target::plain(
        0,
        Format::Rgba8Unorm,
        Layout::Linear { stride: 64 },
        16,
        16,
        0x1_0000_0000,
    );
    let why = render_layers(&[one], false, Some(6)).unwrap_err();
    assert_eq!(
        why,
        "a render of 6 layers whose end-of-tile program stores one layer"
    );
    assert_eq!(render_layers(&[one], false, Some(1)), Ok(1));
}

/// Card #2867, GPU YC5, stop G16: a program whose code goes on past its
/// first page, into a page that does not map, is refused naming why the
/// bytes before it were not a whole program and the page that failed,
/// not the program's start alone. Eight `ldimm r0, 0` end the first page
/// with no `stop`; the next page has no entry.
#[test]
fn a_program_that_runs_into_a_page_that_does_not_map_names_that_page() {
    use vm_memory::{Bytes, GuestAddress};

    use super::uat::{PAGE, UserVm};
    use crate::GuestMemory;

    const RAM: u64 = 0x8_0000_0000;
    const TTBS: u64 = RAM;
    const SLOT: u32 = 1;
    const VALID: u64 = 3;
    const BASE: u64 = 0x2_0000_0000;
    let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), 1 << 20)]).unwrap();
    // The tables: the first at RAM + 1 page, then one table a level, then
    // the code's page.
    let (l2, l1, l0, code) = (RAM + PAGE, RAM + 2 * PAGE, RAM + 3 * PAGE, RAM + 4 * PAGE);
    let at = |table: u64, shift: u32| GuestAddress(table + ((BASE >> shift) & 0x7ff) * 8);
    memory
        .write_obj(l2 | 1, GuestAddress(TTBS + u64::from(SLOT) * 16))
        .unwrap();
    memory.write_obj(l1 | VALID, at(l2, 36)).unwrap();
    memory.write_obj(l0 | VALID, at(l1, 25)).unwrap();
    memory
        .write_obj(code | VALID | (1 << 10), at(l0, 14))
        .unwrap();
    let start = PAGE - 0x30;
    memory
        .write_slice(&hex(&ldimm(0).repeat(8)), GuestAddress(code + start))
        .unwrap();
    let mut users = UserVm::new(memory, TTBS);
    let list = target::UscList {
        shader: Some(start as u32),
        ..Default::default()
    };
    let why = background::program(&mut users, SLOT, BASE, &list, "the background program")
        .err()
        .unwrap();
    assert!(why.contains("the code ends with no stop"), "{why}");
    assert!(
        why.contains(&format!(
            "in its first 0x30 bytes, and the page at {:#x}",
            BASE + PAGE
        )),
        "{why}"
    );
}
