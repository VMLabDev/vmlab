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
    // G2833 (card #3680): with bit 67 clear the field of the register is the
    // offset, here 8, in both readings of the program.
    let held = program(&format!(
        "{}8800",
        imgwblk(1, 0x05).replacen("b180", "b190", 1)
    ));
    let want = [store(8, 1, "srgba8")];
    assert_eq!(background::tile_stores(&held, &none()).unwrap(), want);
    let mut nothing = |_: u64, _: &mut [u8]| panic!("no read");
    let run = super::eot::run(&held, &none(), &mut nothing).unwrap();
    assert_eq!(run.stores, want);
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
            dropped: Vec::new(),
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

/// G2713: the places of the tile that no attachment is stored from have the
/// same numbers in every order in which the programs of a pass use them.
#[test]
fn an_unstored_place_has_the_number_of_its_offset() {
    use background::{TileAccess, TileKind, unstored_map};
    let mut targets = [at(0, Format::Rgba8Unorm)];
    let tile = target::tilebuffer(&mut targets, &[store(0, 0, "u8norm")]).unwrap();
    let numbers = |offsets: &[u32]| {
        let mut places = Vec::new();
        for offset in offsets {
            let access = TileAccess {
                offset: *offset,
                kind: TileKind::Unorm8,
                bytes: 4,
                reads: false,
                writes: true,
                mixed: false,
            };
            unstored_map(&[access], &targets, &tile, &mut places).unwrap();
        }
        let mut of: Vec<(u32, u32)> = places.iter().map(|p| (p.offset, p.rt)).collect();
        of.sort_unstable();
        of
    };
    for (one, other) in [([4, 12], [12, 4]), ([8, 16], [16, 8])] {
        assert_eq!(numbers(&one), numbers(&other));
    }
    // Two places of one number: the second takes the next one.
    assert_eq!(numbers(&[4, 6]), [(4, 1), (6, 2)]);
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

// ---------------------------------------------------------------------
// Card #2897, GPU YC7, stop G15b: the generic end-of-tile program.

/// An instruction of `len` bytes, whose long form has `long` bytes, from
/// its fields in the notation of `vmlab_hv_agx::isa`'s table (bit ranges
/// gathered low first, a negative bound counted back from the end of the
/// long form) and their values. Our own encoder of that table, so that a
/// test program is written from the table and not taken from a program
/// of Apple's (YS2); each test decodes what it wrote and checks it.
pub(super) fn encode(len: usize, long: usize, fields: &[(&str, u64)]) -> Vec<u8> {
    let mut word = 0u128;
    for (spec, value) in fields {
        let mut n = 0;
        for range in spec.split(' ') {
            let (a, b) = range.split_once(':').unwrap_or((range, range));
            let at = |s: &str| s.parse::<i32>().unwrap().rem_euclid(long as i32 * 8) as u32;
            let (a, b) = (at(a), at(b));
            let size = b - a + 1;
            word |= u128::from((value >> n) & ((1u64 << size) - 1)) << a;
            n += size;
        }
    }
    word.to_le_bytes()[..len].to_vec()
}

/// The table at the address in uniform halves 0 to 3: the tile offset and
/// the texture state slot of each render target, 32 bits each.
pub(super) const GENERIC_TABLE: [u32; 4] = [0, 0, 4, 1];

/// A generic end-of-tile program of our own in the form of G15b: the
/// offsets and slots loaded from memory in a loop over the targets, and
/// the store through a texture slot in a register. Uniform halves 0 to 3
/// hold the table's address ([`GENERIC_TABLE`]), half 4 the count of
/// targets.
///
/// ```text
///  0: ldimm   r1, 0
///  6: load    r2_r3, u0_u1, r1, i32, xy, lsl 1   ; table + 8 * r1
/// 14: imgwblk r2l, r3l (a texture slot in a register), 2d, u8norm
/// 24: iadd    r1, r1, 1
/// 32: while   ult r1, u2l, nest 1
/// 38: jmp_any 6
/// 44: pop_exec 1
/// 50: stop
/// ```
pub(super) fn generic_eot() -> Vec<u8> {
    // A 32-bit register `r<half / 2>` in the encodings `alu` and `add`:
    // the low bits, the hint "none" (1) in bits 6 and 7, 32 bits in bit 9.
    let reg32 = |half: u64| half | 1 << 6 | 1 << 9;
    let mut code = Vec::new();
    // ldimm32 (6 bytes): r1 is half 2, 32 bits (bit 1 of the dalu field).
    code.extend(encode(
        6,
        8,
        &[
            ("0:6 8", 0b1110_0010),
            ("7:14 -4:-3", 2 << 2 | 2),
            ("16:47", 0),
        ],
    ));
    // load (8 bytes, the length bit 47): into halves 4 to 7, 32 bits, mask
    // xy; base uniform half 0 (bit 8 of membase); index half 2 zero-extended
    // (bit 17 of memindex); format i32 (2); lsl 1.
    code.extend(encode(
        8,
        8,
        &[
            ("0:6", 0b000_0101),
            ("26 46", 0b11),
            ("10:15 40:41 49 52:55", 4 | 1 << 8 | 0b0011 << 9),
            ("16:19 36:39 27", 1 << 8),
            ("20:23 32:35 56:63 24 25", 2 | 1 << 17),
            ("42:43", 1),
            ("7:9 48", 2),
            ("47", 1),
        ],
    ));
    // imgwblk (10 bytes, the length bit 15): offset half 4, the texture a
    // 16-bit register (kind 0b01) half 6, lod an immediate 0 (bit 31),
    // 2d (2), u8norm (4).
    code.extend(encode(
        10,
        10,
        &[
            ("0:7", 0b1011_0001),
            ("43 46 67", 0b111),
            ("15", 1),
            ("9:14 56:57", 4),
            ("32:37 62:63 38:39", 6 | 0b01 << 8),
            ("31", 1),
            ("40:42 55", 2),
            ("8 64:66", 4),
        ],
    ));
    // iadd (8 bytes): r1 = r1 + 1, 32 bits (dalu64 0b01 in bits 1 and 2).
    code.extend(encode(
        8,
        8,
        &[
            ("0:5 15", 0b000_1110),
            ("7:14 44:45", 1 << 3 | 0b01 << 1),
            ("16:26 42:43", reg32(2)),
            ("28:38 40:41", 1),
        ],
    ));
    // while ult (1) r1, u2l (a 16-bit uniform: 0b01 in bits 8 and 9), nest 1.
    code.extend(encode(
        6,
        6,
        &[
            ("0:6", 0b101_0010),
            ("9:10", 0b10),
            ("11:12", 1),
            ("13:15 8", 1),
            ("16:25 -6:-5", reg32(2)),
            ("28:37 -8:-7", 4 | 1 << 8),
        ],
    ));
    // jmp_any back to the load.
    code.extend(encode(
        6,
        6,
        &[("0:15", 0xc000), ("16:47", (-32i32) as u32 as u64)],
    ));
    // pop_exec 1.
    code.extend(encode(
        6,
        6,
        &[("0:6", 0b101_0010), ("9:10", 0b11), ("11:12", 1)],
    ));
    code.extend(encode(2, 2, &[("0:15", 0x88)]));
    code
}

/// The uniform halves of [`generic_eot`]: the table at `table`, `count`
/// targets.
pub(super) fn generic_uniforms(table: u64, count: u16) -> HashMap<u16, u16> {
    let mut u: HashMap<u16, u16> = (0..4).map(|k| (k, (table >> (16 * k)) as u16)).collect();
    u.insert(4, count);
    u
}

/// The table of [`GENERIC_TABLE`] at `TABLE` in a memory of our own.
const TABLE: u64 = 0x1_2345_6700;

fn table_memory(va: u64, buf: &mut [u8]) -> Result<(), String> {
    let bytes: Vec<u8> = GENERIC_TABLE.iter().flat_map(|w| w.to_le_bytes()).collect();
    let at = va
        .checked_sub(TABLE)
        .map(|a| a as usize)
        .filter(|a| a + buf.len() <= bytes.len())
        .ok_or_else(|| format!("nothing maps {va:#x}"))?;
    buf.copy_from_slice(&bytes[at..at + buf.len()]);
    Ok(())
}

/// G15b: the generic end-of-tile program of our own, its offsets loaded
/// from memory in a loop over two targets and its texture slot in a
/// register, decodes as written; the constant reading refuses it, and run
/// as a program it stores each target once, from the offset and into the
/// slot its table gives.
#[test]
fn the_generic_end_of_tile_program_runs_as_a_program_and_stores_both_targets() {
    use vmlab_hv_agx::isa::{Kind, Op};
    let code = program(
        &generic_eot()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    );
    let ops: Vec<(usize, Op)> = code.main.iter().map(|i| (i.offset, i.op)).collect();
    assert_eq!(
        ops,
        [
            (0, Op::Ldimm32),
            (6, Op::Load),
            (14, Op::Imgwblk),
            (24, Op::Iadd),
            (32, Op::WhileIcmp),
            (38, Op::JmpAny),
            (44, Op::PopExec),
            (50, Op::Stop)
        ]
    );
    let load = &code.main[1];
    assert_eq!(
        (load.dests[0].value, load.dests[0].size, load.dests[0].count),
        (4, 32, 2)
    );
    assert_eq!(
        (load.srcs[0].kind, load.srcs[0].value, load.srcs[0].size),
        (Kind::Uniform, 0, 64)
    );
    assert_eq!(
        (load.srcs[1].kind, load.srcs[1].value, load.srcs[1].sx),
        (Kind::Reg, 2, false)
    );
    assert_eq!(load.modifier("shift"), Some(1));
    let wb = &code.main[2];
    assert_eq!((wb.srcs[0].kind, wb.srcs[0].value), (Kind::Reg, 4));
    assert_eq!(wb.srcs[1].kind, Kind::None);
    assert_eq!(
        (wb.srcs[2].kind, wb.srcs[2].value, wb.srcs[2].size),
        (Kind::Reg, 6, 16)
    );
    assert_eq!((wb.srcs[4].kind, wb.srcs[4].value), (Kind::Imm, 0));
    let w = &code.main[4];
    assert_eq!(w.immediate("nest"), Some(1));
    assert_eq!(
        (w.srcs[0].kind, w.srcs[0].value, w.srcs[0].size),
        (Kind::Reg, 2, 32)
    );
    assert_eq!(
        (w.srcs[1].kind, w.srcs[1].value, w.srcs[1].size),
        (Kind::Uniform, 4, 16)
    );

    let uniforms = generic_uniforms(TABLE, 2);
    let why = background::tile_stores(&code, &uniforms).unwrap_err();
    assert!(why.contains("Load at +0x6 wrote it"), "{why}");
    let run = super::eot::run(&code, &uniforms, &mut table_memory).unwrap();
    assert_eq!(run.stores, [store(0, 0, "u8norm"), store(4, 1, "u8norm")]);
    assert_eq!((run.loads, run.reached), (2, 2));
    // The stores give the tilebuffer of the two targets.
    let mut targets = [at(0, Format::Rgba8Unorm), at(1, Format::Bgra8Unorm)];
    let tile = target::tilebuffer(&mut targets, &run.stores).unwrap();
    assert_eq!(tile.offsets, [(0, 0), (4, 1)]);
    // One target: the loop runs once.
    let run = super::eot::run(&code, &generic_uniforms(TABLE, 1), &mut table_memory).unwrap();
    assert_eq!(run.stores, [store(0, 0, "u8norm")]);
}

/// What a run of the generic program refuses by name: a table that does
/// not read, and a loop whose count is a uniform half that no word fills,
/// which the thread cannot know before it runs.
#[test]
fn a_run_of_the_generic_end_of_tile_program_refuses_what_it_cannot_know() {
    let code = program(
        &generic_eot()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    );
    let why = super::eot::run(
        &code,
        &generic_uniforms(TABLE + 0x100, 2),
        &mut table_memory,
    )
    .unwrap_err();
    assert!(
        why.starts_with("the main at +0x6: load: a read of 4 byte(s) at "),
        "{why}"
    );
    let mut uniforms = generic_uniforms(TABLE, 2);
    uniforms.remove(&4);
    let why = super::eot::run(&code, &uniforms, &mut table_memory).unwrap_err();
    assert!(
        why.starts_with("the main at +0x20: while_icmp: a condition on a value"),
        "{why}"
    );
}

/// Run m1 of card #2897: the generic program of Apple's driver branches on
/// a float condition before its stores. The run takes `if` on a float
/// comparison where both sources are known, as the translation compares
/// them, and refuses it, naming the source, where one is not. Our own
/// program: the offset 8, then 4 only where the 16-bit float of uniform
/// half 0 is below 0.0.
///
/// ```text
///  0: ldimm   r2, 8
///  6: if      flt u0l, 0.0, nest 1
/// 12: ldimm   r2, 4
/// 18: pop_exec 1
/// 24: imgwblk r2l, ts0, 2d, u8norm
/// 34: stop
/// ```
#[test]
fn a_run_takes_a_float_condition_on_known_values() {
    use vmlab_hv_agx::isa::{Kind, Op};
    let ldimm_r2 = |v: u64| {
        encode(
            6,
            8,
            &[
                ("0:6 8", 0b1110_0010),
                ("7:14 -4:-3", 4 << 2 | 2),
                ("16:47", v),
            ],
        )
    };
    let mut code = ldimm_r2(8);
    // if_fcmp: the first source a 16-bit uniform (0b01 in bits 8 and 9 of
    // the float encoding), the second the minifloat immediate 0.
    code.extend(encode(
        6,
        6,
        &[
            ("0:6", 0b100_0010),
            ("9:10", 0b00),
            ("11:12", 1),
            ("13:15 8", 1),
            ("16:27 -6:-5", 1 << 8),
            ("28:39 -8:-7", 0),
        ],
    ));
    code.extend(ldimm_r2(4));
    code.extend(encode(
        6,
        6,
        &[("0:6", 0b101_0010), ("9:10", 0b11), ("11:12", 1)],
    ));
    code.extend(encode(
        10,
        10,
        &[
            ("0:7", 0b1011_0001),
            ("43 46 67", 0b111),
            ("15", 1),
            ("9:14 56:57", 4),
            ("31", 1),
            ("40:42 55", 2),
            ("8 64:66", 4),
        ],
    ));
    code.extend(encode(2, 2, &[("0:15", 0x88)]));
    let code = program(&code.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let f = &code.main[1];
    assert_eq!((f.op, f.offset), (Op::IfFcmp, 6));
    assert_eq!(
        (f.srcs[0].kind, f.srcs[0].value, f.srcs[0].size),
        (Kind::Uniform, 0, 16)
    );
    assert_eq!((f.srcs[1].kind, f.srcs[1].value), (Kind::Fimm, 0));
    assert_eq!(vmlab_hv_agx::isa::minifloat(0), 0.0);
    let mut nothing =
        |va: u64, _: &mut [u8]| -> Result<(), String> { Err(format!("nothing maps {va:#x}")) };
    // -1.0 and 1.0 as halves.
    for (half, offset) in [(0xbc00u16, 4u32), (0x3c00, 8)] {
        let run = super::eot::run(&code, &HashMap::from([(0, half)]), &mut nothing).unwrap();
        assert_eq!(run.stores, [store(offset, 0, "u8norm")], "{half:#x}");
    }
    let why = super::eot::run(&code, &none(), &mut nothing).unwrap_err();
    assert_eq!(
        why,
        "the main at +0x6: if_fcmp: a float condition on a value the thread cannot know before it runs (uniform half 0, which no uniform word fills)"
    );
}

/// Run m2 of card #2897: a refusal of a value the thread cannot know
/// names where it came from through the instructions that carried it, so
/// that a stop of Apple's program is named by what it reads. Our own
/// program: a special register, moved, then used as the tile offset.
///
/// ```text
///  0: mov     r3l, thread_in_grid_x
///  4: mov     r2l, r3l
/// 10: imgwblk r2l, ts0, 2d, u8norm
/// 20: stop
/// ```
#[test]
fn a_refusal_of_an_unknown_value_names_where_it_came_from() {
    use vmlab_hv_agx::isa::Op;
    // mfsr: r3l (half 6, 16 bits) from special register 80.
    let mut code = encode(
        4,
        4,
        &[
            ("0:6 15", 0b0111_0010),
            ("7:14 -4:-3", 6 << 2),
            ("16:21 26:27", 80),
        ],
    );
    // mov (16 bits): r2l (half 4) from r3l, hint "none".
    code.extend(encode(
        6,
        6,
        &[
            ("0:6", 0b111_1110),
            ("26:27 38:39", 0b1010),
            ("7:14 -4:-3", 4 << 2),
            ("16:25 -6:-5", 6 | 1 << 6),
        ],
    ));
    code.extend(encode(
        10,
        10,
        &[
            ("0:7", 0b1011_0001),
            ("43 46 67", 0b111),
            ("15", 1),
            ("9:14 56:57", 4),
            ("31", 1),
            ("40:42 55", 2),
            ("8 64:66", 4),
        ],
    ));
    code.extend(encode(2, 2, &[("0:15", 0x88)]));
    let code = program(&code.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let ops: Vec<(usize, Op)> = code.main.iter().map(|i| (i.offset, i.op)).collect();
    assert_eq!(
        ops,
        [
            (0, Op::Mfsr),
            (4, Op::Mov),
            (10, Op::Imgwblk),
            (20, Op::Stop)
        ]
    );
    let mut nothing =
        |va: u64, _: &mut [u8]| -> Result<(), String> { Err(format!("nothing maps {va:#x}")) };
    let why = super::eot::run(&code, &none(), &mut nothing).unwrap_err();
    assert_eq!(
        why,
        "the main at +0xa: imgwblk: a tile offset of a value the thread cannot know before it runs (register half 4, written by mov at +0x4, from the special register thread_in_grid_x read at +0x0)"
    );
}

/// Run m4 of card #2897: the generic program of Apple's driver counts with
/// `popcnt` before its first branch. The run computes `popcnt`, `ffs`,
/// `bitrev` and `intl` as the translation does. Our own program: three
/// stores whose offsets are the count of the set bits of uniform half 0,
/// the index of its highest set bit, and the interleave of halves 0 and 2.
///
/// ```text
///  0: popcnt  r2l, u0l
///  6: ffs     r3l, u0l
/// 12: intl    r4l, u0l, u1l
/// 18: imgwblk r2l, ts0
/// 28: imgwblk r3l, ts1
/// 38: imgwblk r4l, ts2
/// 48: stop
/// ```
#[test]
fn a_run_counts_bits_as_the_translation_does() {
    use vmlab_hv_agx::isa::Op;
    let unary = |kind: u64, dest: u64| {
        encode(
            6,
            6,
            &[
                ("0:6", 0b011_1110),
                ("26:27", kind),
                ("7:14 -4:-3", dest << 2),
                ("16:25 42:43", 1 << 8),
            ],
        )
    };
    let wb = |half: u64, slot: u64| {
        encode(
            10,
            10,
            &[
                ("0:7", 0b1011_0001),
                ("43 46 67", 0b111),
                ("15", 1),
                ("9:14 56:57", half),
                ("32:37 62:63 38:39", slot),
                ("31", 1),
                ("40:42 55", 2),
                ("8 64:66", 4),
            ],
        )
    };
    let mut code = unary(0b10, 4);
    code.extend(unary(0b11, 6));
    code.extend(encode(
        6,
        6,
        &[
            ("0:6", 0b011_1110),
            ("7:14 -4:-3", 8 << 2),
            ("16:25 42:43", 1 << 8),
            ("28:37 40:41", 2 | 1 << 8),
        ],
    ));
    code.extend(wb(4, 0));
    code.extend(wb(6, 1));
    code.extend(wb(8, 2));
    code.extend(encode(2, 2, &[("0:15", 0x88)]));
    let code = program(&code.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let ops: Vec<Op> = code.main.iter().map(|i| i.op).collect();
    assert_eq!(
        ops,
        [
            Op::Popcnt,
            Op::Ffs,
            Op::Intl,
            Op::Imgwblk,
            Op::Imgwblk,
            Op::Imgwblk,
            Op::Stop
        ]
    );
    let mut nothing =
        |va: u64, _: &mut [u8]| -> Result<(), String> { Err(format!("nothing maps {va:#x}")) };
    let run = super::eot::run(&code, &HashMap::from([(0, 0x00f0), (2, 1)]), &mut nothing).unwrap();
    assert_eq!(
        run.stores,
        [
            store(4, 0, "u8norm"),
            store(7, 1, "u8norm"),
            store(0x5502, 2, "u8norm")
        ]
    );
    // No bit set: `ffs` gives -1, whose low half is the offset.
    let run = super::eot::run(&code, &HashMap::from([(0, 0), (2, 0)]), &mut nothing).unwrap();
    assert_eq!(
        run.stores,
        [
            store(0, 0, "u8norm"),
            store(0xffff, 1, "u8norm"),
            store(0, 2, "u8norm")
        ]
    );
}

/// G445 (card #3028): in a pass of 4 samples an image of one sample takes a
/// resolve, stored through slot 8 or slot 0, and one target is stored once.
#[test]
fn a_target_of_one_sample_takes_the_resolve_of_a_pass_of_several() {
    assert_eq!(target::target_of_slot(0, 1), Some(0));
    assert_eq!(target::target_of_slot(8, 1), None);
    assert_eq!(target::target_of_slot(8, 4), Some(0));
    assert_eq!(target::target_of_slot(15, 4), Some(7));
    assert_eq!(target::target_of_slot(16, 4), None);
    let resolve = at(0, Format::Rgba8Srgb).resolving(4).unwrap();
    assert_eq!(resolve.tile_samples(), 4);
    assert_eq!(resolve.attachment().view.samples, 4);
    assert_eq!(
        resolve.packed_size() * 4,
        resolve.attachment().packed_size()
    );
    for slot in [0, 8] {
        let tile = target::tilebuffer(&mut [resolve], &[store(0, slot, "srgba8")]).unwrap();
        assert_eq!(tile.samples, 4);
    }
    let twice = [store(0, 0, "srgba8"), store(0, 8, "srgba8")];
    let why = target::tilebuffer(&mut [resolve], &twice).unwrap_err();
    assert!(why.contains("stores it twice"), "{why}");
    let ms = TileStore {
        ms: true,
        ..store(0, 0, "srgba8")
    };
    let why = target::tilebuffer(&mut [resolve], &[ms]).unwrap_err();
    assert!(why.contains("dimension 2d_ms in a job of 4"), "{why}");
    for (format, what) in [
        (Format::R32Uint, "whose mean no run showed"),
        (Format::Rgba32Float, ""),
    ] {
        match at(0, format).resolving(4) {
            Err(why) => assert!(!what.is_empty() && why.contains(what), "{why}"),
            Ok(_) => assert!(what.is_empty()),
        }
    }
}

/// G445: the mean of a pixel's samples in each kind of format, and an sRGB
/// colour averaged as light.
#[test]
fn a_resolve_is_the_mean_of_the_samples() {
    let mean = |format, packed: &[u8]| at(0, format).resolving(2).unwrap().resolved(packed);
    let pair = [0, 255, 10, 0, 255, 255, 13, 255];
    assert_eq!(mean(Format::Rgba8Unorm, &pair), [128, 255, 12, 128]);
    // The light 0.5 is 188 in sRGB; alpha is no light.
    assert_eq!(mean(Format::Rgba8Srgb, &pair)[..2], [188, 255]);
    assert_eq!(mean(Format::Rgba8Srgb, &pair)[3], 128);
    for v in 0..=255u8 {
        assert_eq!(mean(Format::Rgba8Srgb, &[v; 8]), [v; 4]);
    }
    let ten = |r: u32, a: u32| (r | r << 10 | r << 20 | a << 30).to_le_bytes();
    let got = mean(Format::Rgb10A2Unorm, &[ten(1023, 3), ten(1, 3)].concat());
    assert_eq!(got, ten(512, 3));
    let halves = |v: u16| [v; 4].map(u16::to_le_bytes).concat();
    let got = mean(
        Format::Rgba16Float,
        &[halves(0x3c00), halves(0x4200)].concat(),
    );
    assert_eq!(got, halves(0x4000));
    let got = mean(
        Format::R32Float,
        &[1f32, 4.0].map(f32::to_le_bytes).concat(),
    );
    assert_eq!(got, 2.5f32.to_le_bytes());
}

/// G445 with G461: the packed form of the 32-bit extended range format has
/// four half floats a pixel, twice the bytes of guest memory. A resolve takes
/// the mean of those, and the copy of a part moves whole pixels.
#[test]
fn a_resolve_of_the_32_bit_extended_range_format_works_on_its_half_floats() {
    let t = at(0, Format::Bgr10Xr).resolving(2).unwrap();
    let halves = |v: u16| [v; 4].map(u16::to_le_bytes).concat();
    // The samples 1 and 3, then 0 and 1.
    let drawn = [0x3c00, 0x4200, 0, 0x3c00].map(halves).concat();
    assert_eq!(
        t.resolved(&drawn),
        [halves(0x4000), halves(0x3800)].concat()
    );

    let (width, height) = (t.width as usize, t.height as usize);
    let from = vec![1u8; t.packed_size()];
    let mut to = vec![0u8; t.packed_size()];
    assert_eq!(to.len(), width * height * 8);
    t.copy_area(&from, (3, 2), 1, &mut to);
    for (n, pixel) in to.as_chunks::<8>().0.iter().enumerate() {
        let inside = n % width < 3 && n / width < 2;
        assert_eq!(*pixel, [u8::from(inside); 8], "pixel {n}");
    }
}

/// G445: the samples of a pass, as the kernel driver writes `utile_config`.
#[test]
fn the_samples_of_a_pass_are_in_its_tile_configuration() {
    use super::queue::pass_samples;
    let tile = 1 << 12 | 1 << 14;
    assert_eq!([0, 1, 2, 3].map(|n| pass_samples(tile | n)), [1, 2, 4, 1]);
}

/// G2558 (card #3640): the preamble of `bag_texel` of #3630 on 13.5 adds u4 to
/// the address in du0, over the 32 bits of its low half, into du6. The uniform
/// halves after it hold the sum, and a base that the word list does not fill
/// leaves them unknown.
#[test]
fn the_uniforms_after_a_preamble_hold_the_address_that_it_adds_up() {
    let words = "8e058081180000009200420218010130\
                 0e01c02018000000c508c03d00803000c500e03d008030008800";
    let code = Program {
        preamble: Some(decode_run(&hex(words), "preamble").unwrap()),
        main: decode_run(&hex("8800"), "main").unwrap(),
    };
    let mut nothing = |_: u64, _: &mut [u8]| Err("nothing is mapped".to_string());
    let sum = |uniforms: &HashMap<u16, u16>, nothing: &mut super::eot::Read| {
        let left = super::eot::after_preamble(&code, uniforms, nothing).unwrap();
        (0..4).try_fold(0u64, |v, n| {
            let half = left.get(&(12 + n)).copied().flatten()?;
            Some(v | u64::from(half) << (16 * n))
        })
    };
    // u0 0xffff_fff0, u1 2 and u4 0x30.
    let mut uniforms = HashMap::from([(0, 0xfff0), (1, 0xffff), (2, 2), (3, 0), (8, 0x30), (9, 0)]);
    assert_eq!(sum(&uniforms, &mut nothing), Some(0x3_0000_0020));
    uniforms.insert(8, 0);
    assert_eq!(sum(&uniforms, &mut nothing), Some(0x2_ffff_fff0));
    uniforms.remove(&3);
    assert_eq!(sum(&uniforms, &mut nothing), None);
}
