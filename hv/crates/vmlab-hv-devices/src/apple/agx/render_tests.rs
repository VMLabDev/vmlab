//! The host renderer as a script (P3 of phase asahi, card GZ5): the render
//! targets that a fragment job's end-of-tile program names, the two guest
//! layouts, the address table from the UAT, and the render pass of the
//! driver's render job of [`fuzzing::Scene`] through the job engine, on
//! a Vulkan device, with its attachments written back to guest RAM.
//!
//! The tests of the layouts, the descriptors and the table need no
//! device. The render tests run on the software Vulkan (a device of type
//! CPU, lavapipe in CI), or on the render node in
//! `VMLAB_HV_TEST_AGX_RENDER_NODE` (by hand, under C2). Where the host has
//! neither they print `SKIP` and pass, unless
//! `VMLAB_HV_TEST_REQUIRE_VULKAN` is set, which makes a missing device a
//! failure.

use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::{Arc, Mutex};

use vm_memory::{Bytes, FileOffset, GuestAddress, GuestMemoryBackend, GuestMemoryRegion};

use super::background;
use super::fuzzing::{self, Scene};
use super::initdata;
use super::queue::{Job, QueueState, RenderError, Renderer, layout, pipe};
use super::target::{self, Format, Layout, Target, TextureWord, values};
use super::uat::{self, KernelVm, UserVm};
use super::vulkan::{self, ImportMode, Imported, Node, Program, VulkanRenderer};
use crate::GuestMemory;

// ---------------------------------------------------------------------
// The GPU-tiled layout.

/// Pixel (`x`, `y`)'s offset in a GPU-tiled image, written as the layout
/// is described (GF16): which tile in raster order, then the bits of `x`
/// and `y` taken in turn, `x` first, from the lowest.
fn reference_offset(bytes: usize, width: u32, height: u32, x: u32, y: u32) -> usize {
    let (tw, th) = target::tile(bytes, width, height);
    let tiles_across = width.div_ceil(tw);
    let tile = (y / th) * tiles_across + x / tw;
    let (mut ix, mut iy) = (x % tw, y % th);
    let mut inside = 0usize;
    let mut bit = 0;
    while ix != 0 || iy != 0 {
        inside |= ((ix & 1) as usize) << bit;
        inside |= ((iy & 1) as usize) << (bit + 1);
        ix >>= 1;
        iy >>= 1;
        bit += 2;
    }
    (tile as usize * (tw * th) as usize + inside) * bytes
}

fn tiled(format: Format, width: u32, height: u32) -> Target {
    Target {
        index: 0,
        format,
        layout: Layout::GpuTiled,
        width,
        height,
        address: 0,
        view: target::View::PLAIN,
    }
}

/// A tile is one page; in it the pixels go in Morton order, x in the even
/// bits; the tiles go in raster order. Numbers of Mesa's `ail`.
#[test]
fn the_gpu_tiled_layout_is_page_tiles_in_raster_order_with_morton_inside() {
    assert_eq!(target::tile(1, 300, 300), (128, 128));
    assert_eq!(target::tile(2, 300, 300), (128, 64));
    assert_eq!(target::tile(4, 300, 300), (64, 64));
    assert_eq!(target::tile(8, 300, 300), (64, 32));
    assert_eq!(target::tile(16, 300, 300), (32, 32));
    // Smaller than a page tile: the square of its smaller side's power of
    // two.
    assert_eq!(target::tile(4, 20, 10), (16, 16));
    assert_eq!(target::tile(4, 63, 1000), (64, 64));

    let image = tiled(Format::Rgba8Unorm, 100, 70);
    assert_eq!(image.offset(0, 0), 0);
    assert_eq!(image.offset(1, 0), 4);
    assert_eq!(image.offset(0, 1), 8);
    assert_eq!(image.offset(1, 1), 12);
    assert_eq!(image.offset(2, 0), 16);
    assert_eq!(image.offset(63, 63), 4095 * 4);
    // The second tile of the first row, then the first of the second.
    assert_eq!(image.offset(64, 0), target::PAGE);
    assert_eq!(image.offset(0, 64), 2 * target::PAGE);
    assert_eq!(
        image.offset(99, 69),
        3 * target::PAGE + reference_offset(4, 100, 70, 35, 5)
    );
    assert_eq!(image.span(), 4 * target::PAGE);

    // Two bytes: tiles of 128 by 64, x's seventh bit above y's sixth.
    let wide = tiled(Format::R8G8Unorm, 300, 100);
    assert_eq!(wide.offset(127, 0), 0x1555 * 2);
    assert_eq!(wide.offset(0, 63), 0xaaa * 2);
    assert_eq!(wide.offset(128, 0), target::PAGE);
    assert_eq!(wide.offset(0, 64), 3 * target::PAGE);

    for (format, w, h) in [
        (Format::R8Unorm, 200, 150),
        (Format::R8G8Unorm, 300, 100),
        (Format::Rgba8Unorm, 100, 70),
        (Format::Rgba16Float, 70, 40),
        (Format::Rgba32Float, 33, 90),
        (Format::Rgba8Unorm, 20, 10),
    ] {
        let image = tiled(format, w, h);
        for y in 0..h {
            for x in 0..w {
                assert_eq!(
                    image.offset(x, y),
                    reference_offset(format.bytes(), w, h, x, y),
                    "{format:?} {w}x{h} at ({x}, {y})"
                );
            }
        }
    }
}

/// The store into a guest layout and the load out of it are inverse,
/// and the store leaves the bytes that are no pixel as they were.
#[test]
fn a_store_and_a_load_are_inverse_and_keep_the_padding() {
    for layout in [Layout::Linear { stride: 432 }, Layout::GpuTiled] {
        let image = Target {
            index: 0,
            format: Format::Rgba8Unorm,
            layout,
            width: 100,
            height: 70,
            address: 0,
            view: target::View::PLAIN,
        };
        let packed: Vec<u8> = (0..image.packed_size())
            .map(|n| (n * 7 + 3) as u8)
            .collect();
        let mut guest = vec![0xee; image.span()];
        image.store(&packed, &mut guest);
        let mut back = vec![0; image.packed_size()];
        image.load(&guest, &mut back);
        assert_eq!(back, packed, "{layout:?}");
        let pixels: std::collections::BTreeSet<usize> = (0..70)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let at = image.offset(x, y);
                at..at + 4
            })
            .collect();
        for (at, byte) in guest.iter().enumerate() {
            if !pixels.contains(&at) {
                assert_eq!(*byte, 0xee, "{layout:?}: padding at {at}");
            }
        }
    }
}

// ---------------------------------------------------------------------
// The descriptors.

const BGRA: [u32; 4] = [2, 1, 0, 3];
const RGBA: [u32; 4] = [0, 1, 2, 3];

#[test]
fn a_pbe_decodes_to_the_render_target_it_names() {
    let pbe = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        RGBA,
        100,
        70,
        0x1_2345_6780,
        Layout::Linear { stride: 512 },
    );
    assert_eq!(
        target::decode_pbe(3, &pbe),
        Ok(Target {
            index: 3,
            format: Format::Rgba8Unorm,
            layout: Layout::Linear { stride: 512 },
            width: 100,
            height: 70,
            address: 0x1_2345_6780,
            view: target::View::PLAIN,
        })
    );
    let pbe = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        BGRA,
        16384,
        1,
        0x7f_ffff_fff0,
        Layout::GpuTiled,
    );
    let decoded = target::decode_pbe(0, &pbe).unwrap();
    assert_eq!(decoded.format, Format::Bgra8Unorm);
    assert_eq!(decoded.layout, Layout::GpuTiled);
    assert_eq!((decoded.width, decoded.height), (16384, 1));
    assert_eq!(decoded.address, 0x7f_ffff_fff0);
    let pbe = target::encode_pbe(values::R32, values::FLOAT, RGBA, 8, 8, 0, Layout::GpuTiled);
    assert_eq!(
        target::decode_pbe(0, &pbe).unwrap().format,
        Format::R32Float
    );
    let pbe = target::encode_pbe(values::R32, values::UINT, RGBA, 8, 8, 0, Layout::GpuTiled);
    assert_eq!(target::decode_pbe(0, &pbe).unwrap().format, Format::R32Uint);
}

/// weston's default `xrgb8888` is R8G8B8A8 with the swizzle `[2, 1, 0, x]`:
/// a BGRA target whose fourth byte has no channel (GZ11c F8, L4).
#[test]
fn an_xrgb_pbe_is_a_bgra_target() {
    for x in 0..3 {
        let pbe = target::encode_pbe(
            values::R8G8B8A8,
            values::UNORM,
            [2, 1, 0, x],
            1024,
            768,
            0x1_0000,
            Layout::GpuTiled,
        );
        assert_eq!(
            target::decode_pbe(0, &pbe).unwrap().format,
            Format::Bgra8Unorm,
            "the swizzle [2, 1, 0, {x}]"
        );
    }
    let mut pbe = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        [2, 1, 0, 0],
        64,
        64,
        0,
        Layout::GpuTiled,
    );
    pbe[15] |= 1 << 5;
    assert_eq!(
        target::decode_pbe(0, &pbe).unwrap().format,
        Format::Bgra8Srgb
    );
    let other = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        [2, 0, 1, 3],
        64,
        64,
        0,
        Layout::GpuTiled,
    );
    assert!(
        target::decode_pbe(0, &other)
            .unwrap_err()
            .contains("a swizzle the renderer does not store")
    );
}

/// What GZ5 does not write back is refused by name (GD8).
#[test]
fn a_pbe_that_gz5_does_not_render_is_refused_by_name() {
    let good = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        RGBA,
        64,
        64,
        0,
        Layout::GpuTiled,
    );
    let with = |start: u32, size: u32, value: u128| {
        let mut raw = u128::from_le_bytes(good[..16].try_into().unwrap());
        raw &= !(((1u128 << size) - 1) << start);
        raw |= value << start;
        let mut out = good;
        out[..16].copy_from_slice(&raw.to_le_bytes());
        out
    };
    for (pbe, says) in [
        (with(4, 2, 1), "twiddled"),
        (with(59, 1, 1), "compressed"),
        (with(60, 2, 3), "image mode 3"),
        (with(0, 4, 5), "dimension 5"),
        (with(56, 1, 1), "multisampled"),
        (with(100, 4, 2), "level 2"),
        (with(104, 4, 3), "4 levels"),
        (with(6, 7, 0x40), "channels 0x40"),
        (with(16, 2, 3), "swizzle"),
        (
            target::encode_pbe(
                values::R8G8B8A8,
                values::UNORM,
                RGBA,
                100,
                2,
                0,
                Layout::Linear { stride: 96 },
            ),
            "a stride of 96 bytes",
        ),
    ] {
        let why = target::decode_pbe(1, &pbe).unwrap_err();
        assert!(why.starts_with("render target 1: "), "{why}");
        assert!(why.contains(says), "{why} does not say {says}");
    }
}

/// Mesa's end-of-tile program's USC words for two stored render targets,
/// in the order of `agx_build_bg_eot`.
fn eot_words(pbes: &[u64]) -> Vec<u8> {
    let mut words = Vec::new();
    for (rt, pbe) in pbes.iter().enumerate() {
        words.extend_from_slice(&target::encode_texture_word(rt as u32, 1, *pbe));
    }
    // Shared, Shader, Registers, No preshader.
    words.extend_from_slice(&[target::usc::SHARED, 0x01, 0xbc, 0x10]);
    words.extend_from_slice(&[target::usc::SHADER, 0, 0x40, 0x12, 0, 0]);
    words.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
    words.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
    words
}

#[test]
fn the_texture_words_of_an_end_of_tile_program_name_its_pbes() {
    let words = eot_words(&[0x1_0002_0100, 0x1_0002_0200]);
    assert_eq!(
        target::texture_words(&words),
        Ok(vec![
            TextureWord {
                start: 0,
                count: 1,
                buffer: 0x1_0002_0100
            },
            TextureWord {
                start: 1,
                count: 1,
                buffer: 0x1_0002_0200
            },
        ])
    );
    // A word Mesa does not emit, and a list with no end.
    let mut bad = words.clone();
    bad[8] = 0x77;
    assert!(target::texture_words(&bad).unwrap_err().contains("0x77"));
    let cut = &words[..words.len() - 2];
    assert!(target::texture_words(cut).unwrap_err().contains("no end"));
    // Mesa's flag bits are not part of the address.
    assert_eq!(
        target::usc_words(0x1_0000_0000, 0x2_0040 | 4),
        0x1_0002_0040
    );
}

// ---------------------------------------------------------------------
// The address table.

/// GD4's table: the first level by 32 MiB, the second by page, and 0
/// where nothing maps or the page has no device address.
#[test]
fn the_address_table_maps_each_page_to_its_device_address() {
    let pages = [
        (0x1_0000_0000, 0x8_0040_0000),
        (0x1_0000_4000, 0x8_0090_0000),
        (0x1_0200_0000, 0x8_0041_0000),
        (0x2_0000_0000, 0x9_0000_0000),
        (0x7f_ffff_c000, 0x8_0042_0000),
    ];
    let base = 0xdead_0000;
    let table = vulkan::address_table(&pages, base, 0xfeed_0000, |_, pa| {
        (pa < 0x9_0000_0000).then_some(pa - 0x8_0000_0000 + 0x40_0000_0000)
    });
    // Three chunks have a page with a device address.
    let first = vulkan::TABLE_TOP + vulkan::TABLE_HEAD;
    assert_eq!(table.len(), first + 3 * vulkan::TABLE_SECOND);
    assert_eq!(table[vulkan::TABLE_TOP], 0xfeed_0000, "where the marks are");
    assert_eq!(
        vulkan::look_up(&table, base, 0x1_0000_0123),
        Some(0x40_0040_0123)
    );
    assert_eq!(
        vulkan::look_up(&table, base, 0x1_0000_7ffc),
        Some(0x40_0090_3ffc)
    );
    assert_eq!(
        vulkan::look_up(&table, base, 0x1_0200_0010),
        Some(0x40_0041_0010)
    );
    assert_eq!(
        vulkan::look_up(&table, base, 0x7f_ffff_c008),
        Some(0x40_0042_0008)
    );
    assert_eq!(vulkan::look_up(&table, base, 0x1_0000_8000), None);
    assert_eq!(vulkan::look_up(&table, base, 0x2_0000_0000), None);
    assert_eq!(vulkan::look_up(&table, base, 0x3_0000_0000), None);
    // Card #3215: the marks of the entries that a shader set, as its pages.
    let mut marks = vec![0u32; 3 * vulkan::TABLE_SECOND / 32];
    let stored = |marks: &[u32]| vulkan::marked_pages(&table, base, &pages, marks);
    assert!(stored(&marks).is_empty());
    for (va, pa) in [
        (0x1_0000_4000, 0x8_0090_0000),
        (0x1_0200_0000, 0x8_0041_0000),
        (0x7f_ffff_c000u64, 0x8_0042_0000u64),
    ] {
        let second = table[(va >> 25) as usize];
        let entry = (second - base) as usize / 8 - first + (va >> 14 & 0x7ff) as usize;
        marks[entry / 32] |= 1 << (entry % 32);
        assert_eq!(stored(&marks).last(), Some(&pa));
    }
    assert_eq!(stored(&marks).len(), 3);
}

/// The walk behind the table reads every page of a context that maps,
/// and stops at the limit (GR8).
#[test]
fn the_walk_of_a_context_lists_its_pages() {
    let scene = Scene::new();
    let users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let (pages, complete) = users.pages(fuzzing::VM_SLOT, 1000).unwrap();
    assert!(complete);
    let want: Vec<(u64, u64)> = (0..fuzzing::USER_PAGES)
        .map(|n| {
            (
                fuzzing::UVA + n * uat::PAGE,
                fuzzing::USER_BACKING + n * uat::PAGE,
            )
        })
        .collect();
    assert_eq!(pages, want);
    let (pages, complete) = users.pages(fuzzing::VM_SLOT, 3).unwrap();
    assert_eq!((pages.len(), complete), (3, false));
    assert!(users.pages(2, 10).is_err(), "context 2 has no table");
}

/// The fields of a fragment job's parameters that GZ5 reads, counted from
/// the driver's names: `usc_exec_base_isp` follows `unk_108`, an array of
/// six, named by its offset before `AuxFBInfo::unk3` came in; the second
/// parameter block follows the first, which is 0x348.
#[test]
fn the_fragment_parameters_of_g13_at_13_5_match_the_driver() {
    use layout::fragment::*;
    assert_eq!(USC_EXEC_BASE, 0x108 + 8 + 6 * 8);
    assert_eq!(WIDTH, 0x30 + 8);
    assert_eq!(HEIGHT, WIDTH + 4);
    // G86: `utile_config` as the kernel driver writes it, its sides in 16
    // pixels, for the three tiles of the hardware and a word of none.
    let config = |w: u32, h: u32| (w / 16) << 12 | (h / 16) << 14 | 1;
    for size in [(32, 32), (32, 16), (16, 16)] {
        assert_eq!(super::queue::tile_size(config(size.0, size.1)), Some(size));
    }
    assert_eq!(super::queue::tile_size(1), None);
    // The start operation of the scene points at the second block.
    let scene = Scene::new();
    let mut op = [0u8; 8];
    scene
        .memory
        .read_slice(
            &mut op,
            GuestAddress(fuzzing::phys(fuzzing::FRAG_MICROSEQ) + 4),
        )
        .unwrap();
    assert_eq!(
        u64::from_le_bytes(op),
        fuzzing::RUN_FRAGMENT + JOB_PARAMS1 + 0x348
    );
}

// ---------------------------------------------------------------------
// The render pass, on a device.

/// The framebuffer of the script's job, and its two render targets: the
/// first linear, the second GPU-tiled, both of 100 by 70 (partial tiles
/// on the right and at the bottom).
const WIDTH: u32 = 100;
pub(super) const HEIGHT: u32 = 70;
pub(super) const STRIDE: u32 = 512;
/// The pages of the job past the scene's eight, mapped in reverse order
/// onto RAM past the scene's, so that each write-back goes page by page.
const FIRST: u64 = fuzzing::USER_PAGES;
const MORE: u64 = 8;
const MORE_BACKING: u64 = fuzzing::RAM + 0x80_0000;
const USC_PAGE: u64 = fuzzing::UVA + FIRST * uat::PAGE;
const EOT_USC: u32 = (FIRST * uat::PAGE) as u32 + 0x40;
const PBE0: u64 = USC_PAGE + 0x100;
const PBE1: u64 = USC_PAGE + 0x200;
const WORD: u64 = USC_PAGE + 0x400;
pub(super) const LINEAR: u64 = USC_PAGE + uat::PAGE;
const TILED: u64 = USC_PAGE + 4 * uat::PAGE;
/// The test shader's word: bytes 2 and 3 are its blue and alpha.
const WORD_VALUE: u32 = 0xc35a_2211;

pub(super) fn more_phys(va: u64) -> u64 {
    let page = (va - fuzzing::UVA) / uat::PAGE - FIRST;
    MORE_BACKING + (MORE - 1 - page) * uat::PAGE + (va & (uat::PAGE - 1))
}

/// Guest RAM of the script from a memfd that allows sealing, as the apple
/// machine's (`GuestRam::shared_memfd`).
pub(super) fn memfd_memory() -> GuestMemory {
    // SAFETY: memfd_create with a NUL-terminated name; the fd is owned by
    // the File from here.
    let fd = unsafe {
        libc::memfd_create(
            c"agx-gz5".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    assert!(fd >= 0, "memfd_create: {}", std::io::Error::last_os_error());
    // SAFETY: fd is a fresh descriptor that nothing else owns.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(fuzzing::RAM_BYTES as u64).unwrap();
    GuestMemory::from_ranges_with_files([(
        GuestAddress(fuzzing::RAM),
        fuzzing::RAM_BYTES,
        Some(FileOffset::new(file, 0)),
    )])
    .unwrap()
}

/// The driver's render job of the scene, with a framebuffer, the
/// end-of-tile program's USC words, two PBEs, the word, and render targets
/// whose every byte is 0xee.
fn render_scene(memory: GuestMemory) -> Scene {
    render_scene_of(memory, &[PBE0, PBE1])
}

/// The same with the end-of-tile program storing the render targets of
/// `pbes` only.
fn render_scene_of(memory: GuestMemory, pbes: &[u64]) -> Scene {
    let scene = Scene::with_memory(memory);
    let index = |va: u64| (va >> 14) & 0x7ff;
    for n in 0..MORE {
        let va = USC_PAGE + n * uat::PAGE;
        scene
            .memory
            .write_obj(
                (more_phys(va) & !(uat::PAGE - 1)) | 3 | (1 << 10),
                GuestAddress(fuzzing::USER_L0 + index(va) * 8),
            )
            .unwrap();
    }
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    for n in 1..MORE {
        write(USC_PAGE + n * uat::PAGE, &[0xee; uat::PAGE as usize]);
    }
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(params + layout::fragment::WIDTH, WIDTH);
    scene.kwrite32(params + layout::fragment::HEIGHT, HEIGHT);
    scene.kwrite64(params + layout::fragment::USC_EXEC_BASE, fuzzing::UVA);
    // Mesa's `eot.usc = pipeline_store.usc | 4`.
    scene.kwrite32(params + 0x348 + layout::fragment::EOT_USC, EOT_USC | 4);
    write(USC_PAGE + 0x40, &eot_words(pbes));
    write(
        PBE0,
        &target::encode_pbe(
            values::R8G8B8A8,
            values::UNORM,
            RGBA,
            WIDTH,
            HEIGHT,
            LINEAR,
            Layout::Linear { stride: STRIDE },
        ),
    );
    write(
        PBE1,
        &target::encode_pbe(
            values::R8G8B8A8,
            values::UNORM,
            BGRA,
            WIDTH,
            HEIGHT,
            TILED,
            Layout::GpuTiled,
        ),
    );
    write(WORD, &WORD_VALUE.to_le_bytes());
    scene
}

pub(super) fn read(scene: &Scene, va: u64, len: usize) -> Vec<u8> {
    // Page by page, through the scene's own mapping.
    let mut out = vec![0u8; len];
    let mut done = 0;
    while done < len {
        let at = va + done as u64;
        let take = ((uat::PAGE - (at & (uat::PAGE - 1))) as usize).min(len - done);
        scene
            .memory
            .read_slice(&mut out[done..done + take], GuestAddress(more_phys(at)))
            .unwrap();
        done += take;
    }
    out
}

pub(super) fn write(scene: &Scene, va: u64, bytes: &[u8]) {
    // Page by page, through the scene's own mapping.
    let mut done = 0;
    while done < bytes.len() {
        let at = va + done as u64;
        let take = ((uat::PAGE - (at & (uat::PAGE - 1))) as usize).min(bytes.len() - done);
        scene
            .memory
            .write_slice(&bytes[done..done + take], GuestAddress(more_phys(at)))
            .unwrap();
        done += take;
    }
}

/// The device of the render tests, or `None` with a `SKIP` line.
pub(super) fn node() -> Node {
    match std::env::var_os("VMLAB_HV_TEST_AGX_RENDER_NODE") {
        Some(path) => Node::Render(path.into()),
        None => Node::Software,
    }
}

pub(super) fn open(renderer: &mut VulkanRenderer) -> Option<Vec<Imported>> {
    match renderer.open() {
        Ok(gpu) => {
            eprintln!("agx render test on {}", gpu.describe());
            Some(gpu.imported().to_vec())
        }
        Err(why) if std::env::var_os("VMLAB_HV_TEST_REQUIRE_VULKAN").is_none() => {
            eprintln!("SKIP: AGX render test needs Vulkan: {why}");
            None
        }
        Err(why) => panic!("VMLAB_HV_TEST_REQUIRE_VULKAN is set: {why}"),
    }
}

/// Card #2980: a prepared renderer opens its device off the thread that
/// asks, once, and the first use takes that device.
#[test]
fn a_prepared_renderer_takes_the_device_that_its_thread_opened() {
    let scene = Scene::new();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    assert!(!renderer.is_opening());
    renderer.prepare();
    assert!(renderer.is_opening());
    renderer.prepare();
    if open(&mut renderer).is_none() {
        return;
    }
    // The device is open: nothing is left to prepare.
    assert!(!renderer.is_opening());
    renderer.prepare();
    assert!(!renderer.is_opening());
}

/// Card #2980: a device that does not open on its thread is refused at the
/// first use by the same line, and is not tried again.
#[test]
fn a_prepared_device_that_does_not_open_is_refused_at_its_first_use() {
    let scene = Scene::new();
    let missing = Node::Render("/nonexistent/renderD0".into());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), missing);
    renderer.prepare();
    let why = renderer.open().err().expect("no such node");
    assert!(
        why.starts_with("the Vulkan device does not open: "),
        "{why}"
    );
    renderer.prepare();
    assert!(!renderer.is_opening());
    assert_eq!(renderer.open().err(), Some(why));
}

/// Run the scene's render job through the job engine with `renderer`:
/// the fragment queue's kick, then the vertex queue's, as the driver
/// kicks them. The engine's notes, which hold every refusal.
fn run_job(scene: &Scene, renderer: &mut VulkanRenderer) -> Vec<String> {
    run_job_to(scene, renderer, true)
}

/// The same; `done` says whether the fragment job completes, or the
/// renderer refuses it and its queue takes a channel error (GZ4) while the
/// vertex job completes.
pub(super) fn run_job_to(scene: &Scene, renderer: &mut VulkanRenderer, done: bool) -> Vec<String> {
    let (notes, ran) = run_kicks(scene, renderer, Some(done));
    assert_eq!(ran, done);
    notes
}

/// A renderer that its owner takes back.
struct Lent(Arc<Mutex<VulkanRenderer>>);

impl Renderer for Lent {
    /// A job that waits for a pipeline starts again when it is there (G2670).
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        let mut renderer = self.0.lock().unwrap();
        loop {
            let result = renderer.run_beside(job, users);
            let Err(RenderError::Builds(built)) = result else {
                return result;
            };
            while !built.is_over() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

/// The two kicks of the scene's render job, and whether both jobs ran.
/// With `want`, whether they ran is checked: both ran with no queue left,
/// or the fragment job alone was refused.
pub(super) fn run_kicks(
    scene: &Scene,
    renderer: &mut VulkanRenderer,
    want: Option<bool>,
) -> (Vec<String>, bool) {
    let vm = KernelVm::new(scene.memory.clone(), fuzzing::TTBS);
    let init = initdata::read(&vm, fuzzing::INIT, initdata::Version::V13_5).unwrap();
    // The engine owns its renderer: the caller's goes in and comes back.
    let empty = VulkanRenderer::new(scene.memory.clone(), node());
    let lent = Arc::new(Mutex::new(std::mem::replace(renderer, empty)));
    let mut parts = fuzzing::EngineParts::new(&scene.memory, Box::new(Lent(lent.clone())));
    let mut engine = parts.engine(&vm, &init);
    let mut state = QueueState::default();
    let frag = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    engine.pipe_doorbell(&init.pipes, &mut state, frag);
    engine.run(&mut state);
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    engine.pipe_doorbell(&init.pipes, &mut state, vtx);
    engine.run(&mut state);
    match want {
        Some(true) => {
            assert_eq!(engine.jobs, [1, 1, 0], "both jobs ran: {:?}", engine.notes);
            assert!(state.queues.is_empty());
        }
        Some(false) => {
            assert_eq!(
                engine.jobs,
                [1, 0, 0],
                "the fragment job is refused: {:?}",
                engine.notes
            );
            assert_eq!(state.errored.len(), 1, "{:?}", engine.said);
        }
        None => {}
    }
    let (ran, notes) = (engine.jobs == [1, 1, 0], engine.notes);
    drop(parts);
    *renderer = Arc::into_inner(lent).unwrap().into_inner().unwrap();
    (notes, ran)
}

/// What the test shader writes at pixel (`x`, `y`), in memory order: RGBA
/// for the linear target, BGRA for the tiled one.
fn expected(x: u32, y: u32, bgra: bool) -> [u8; 4] {
    let [_, _, b, a] = WORD_VALUE.to_le_bytes();
    if bgra {
        [b, y as u8, x as u8, a]
    } else {
        [x as u8, y as u8, b, a]
    }
}

fn check_targets(scene: &Scene, pixel: impl Fn(u32, u32, bool) -> [u8; 4]) {
    check_targets_of(scene, &[0, 1], pixel)
}

fn check_targets_of(scene: &Scene, which: &[usize], pixel: impl Fn(u32, u32, bool) -> [u8; 4]) {
    let linear = Target {
        index: 0,
        format: Format::Rgba8Unorm,
        layout: Layout::Linear { stride: STRIDE },
        width: WIDTH,
        height: HEIGHT,
        address: LINEAR,
        view: target::View::PLAIN,
    };
    let tiled = Target {
        index: 1,
        format: Format::Bgra8Unorm,
        layout: Layout::GpuTiled,
        address: TILED,
        ..linear
    };
    let all = [(linear, false), (tiled, true)];
    for (image, bgra) in which.iter().map(|n| all[*n]) {
        let bytes = read(scene, image.address, image.span());
        let mut pixels = std::collections::BTreeSet::new();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = image.offset(x, y);
                assert_eq!(
                    bytes[at..at + 4],
                    pixel(x, y, bgra),
                    "{:?} at ({x}, {y})",
                    image.layout
                );
                pixels.extend(at..at + 4);
            }
        }
        for (at, byte) in bytes.iter().enumerate() {
            if !pixels.contains(&at) {
                assert_eq!(
                    *byte, 0xee,
                    "{:?}: padding at {at} was written",
                    image.layout
                );
            }
        }
    }
}

/// P3 of GZ5: the driver's render job, with an end-of-tile program that
/// stores two render targets, runs on the software Vulkan with the fixed
/// test shader, and both attachments arrive in guest RAM, the first in the
/// linear layout and the second GPU-tiled, every pixel where its layout
/// puts it, and no byte of padding written. The shader's word comes
/// through the address table from guest RAM, imported each way of GZ1 or
/// copied (GD4's fallback).
#[test]
fn p3_an_attachment_filled_by_the_test_shader_arrives_in_guest_ram_in_both_layouts() {
    for mode in [ImportMode::Auto, ImportMode::HostPointer, ImportMode::Copy] {
        let scene = render_scene(memfd_memory());
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node())
            .with_import(mode)
            .with_program(Program::Test { word: WORD });
        let Some(imported) = open(&mut renderer) else {
            return;
        };
        match mode {
            ImportMode::Copy => assert_eq!(imported, [Imported::Copy]),
            ImportMode::HostPointer => {
                assert_ne!(imported, [Imported::Udmabuf]);
            }
            ImportMode::Auto => {}
        }
        eprintln!("{mode:?}: guest RAM {imported:?}");
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{mode:?}: {notes:?}");
        check_targets(&scene, expected);
        // The stamps of both jobs hold their values.
        assert_eq!(
            scene.kread32(fuzzing::FW_STAMPS + 4 * u64::from(fuzzing::FRAG_SLOT)),
            fuzzing::FRAG_VALUE
        );
    }
}

/// Card #3272: with a made-up udmabuf limit under the size of guest RAM the
/// import falls to the host pointer. A device that takes it (the software
/// Vulkan, NVIDIA's) is no refusal. One that does not (RADV, Intel's) is
/// refused for macOS by name, with the limit, the need and the command. The
/// same holds with no device and with one that this user may not open.
#[test]
fn a_low_udmabuf_limit_refuses_only_a_device_that_takes_no_host_pointer() {
    use vmlab_hv_proto::udmabuf::{Device, Udmabuf};
    let needs = fuzzing::RAM_BYTES.div_ceil(1 << 20) as u64;
    let host = |device, limit_mib| Udmabuf {
        device,
        limit_mib: Some(limit_mib),
    };
    for (facts, says) in [
        (host(Device::Opens, 1), "for one udmabuf is 1 MiB"),
        (host(Device::Missing, needs), "no /dev/udmabuf"),
        (host(Device::Denied, needs), "may not open /dev/udmabuf"),
    ] {
        let mut renderer = VulkanRenderer::new(memfd_memory(), node()).with_udmabuf(facts.clone());
        let Some(imported) = open(&mut renderer) else {
            return;
        };
        assert_ne!(imported, [Imported::Udmabuf], "{facts:?}");
        let refused = renderer.require_imported_ram();
        eprintln!("{facts:?}: guest RAM {imported:?}, {refused:?}");
        if imported == [Imported::HostPointer] {
            assert_eq!(refused, Ok(()));
            continue;
        }
        let why = refused.unwrap_err();
        assert!(why.contains(says), "{why}");
        assert!(why.contains("by host pointer: "), "{why}");
        assert!(!why.contains('\n'), "a start quotes one line: {why}");
        if facts.device == Device::Opens {
            let command = format!("echo {needs} | sudo tee");
            assert!(why.contains(&command), "{why}");
        }
    }
}

/// The line `key` of what the host says of the mapping of the RAM.
fn mapping_line(memory: &GuestMemory, key: &str) -> String {
    let at = memory.iter().next().unwrap().as_ptr() as u64;
    let mut inside = false;
    for line in std::fs::read_to_string("/proc/self/smaps").unwrap().lines() {
        let first = line.split_ascii_whitespace().next().unwrap_or_default();
        if let Some((from, to)) = first.split_once('-') {
            let hex = |text| u64::from_str_radix(text, 16).unwrap();
            inside = (hex(from)..hex(to)).contains(&at);
        } else if inside && first == key {
            return line[key.len()..].into();
        }
    }
    panic!("no {key} of a mapping at {at:#x}");
}

/// The KiB of the RAM that this process has as huge pages.
fn huge_kib(memory: &GuestMemory) -> u64 {
    let line = mapping_line(memory, "ShmemPmdMapped:");
    line.trim().trim_end_matches(" kB").parse().unwrap()
}

/// Card #3695: the host tried to swap the pinned RAM out, and took its pages
/// out of the mapping for that.
#[test]
fn the_host_does_not_swap_the_ram_of_a_udmabuf_out() {
    let memory = memfd_memory();
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the argument is a live struct of the right type.
    unsafe { libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) };
    if limit.rlim_cur < 1 << 30 {
        eprintln!("SKIP: the limit of locked memory is {}", limit.rlim_cur);
        return;
    }
    assert!(!mapping_line(&memory, "VmFlags:").contains(" lo"));
    vulkan::make_huge(memory.iter().next().unwrap());
    assert!(mapping_line(&memory, "VmFlags:").contains(" lo"));
}

/// Card #3695 (G2370): the RAM that a udmabuf pins is on huge pages, which
/// the host does not move under a vCPU. With the udmabuf first there is not
/// one. A host with little free memory gives fewer than all, so one is
/// enough.
#[test]
fn the_ram_of_a_udmabuf_is_on_huge_pages() {
    let huge = std::fs::read_to_string("/sys/kernel/mm/transparent_hugepage/shmem_enabled")
        .is_ok_and(|text| !text.contains("[never]") && !text.contains("[deny]"));
    if !huge || File::open(vmlab_hv_proto::udmabuf::DEVICE).is_err() {
        eprintln!("SKIP: no huge pages for a memfd, or no udmabuf");
        return;
    }
    let made = |ahead: bool| {
        let memory = memfd_memory();
        let region = memory.iter().next().unwrap();
        if ahead {
            vulkan::make_huge(region);
        }
        let file = region.file_offset().unwrap();
        let _pins = vulkan::udmabuf(file.file().as_raw_fd(), file.start(), region.len()).unwrap();
        // The mapping takes the pages that are there.
        vulkan::make_huge(region);
        huge_kib(&memory)
    };
    assert_eq!(made(false), 0, "the udmabuf made huge pages by itself");
    let kib = made(true);
    eprintln!("{kib} KiB of {} on huge pages", fuzzing::RAM_BYTES >> 10);
    assert!(kib >= 2048, "{kib} KiB on huge pages");
}

/// Card #3272: the probe of `vmlab-hv --probe-gpu-ram` gives the answer that
/// the import of guest RAM by the host pointer gives.
#[test]
fn the_host_pointer_probe_agrees_with_the_import() {
    let mut renderer =
        VulkanRenderer::new(memfd_memory(), node()).with_import(ImportMode::HostPointer);
    let Some(imported) = open(&mut renderer) else {
        return;
    };
    let facts = vulkan::Gpu::probe_host_pointer(&node()).unwrap();
    eprintln!("{facts:?}");
    assert_eq!(facts.host_pointer, imported == [Imported::HostPointer]);
    assert_eq!(facts.why.is_none(), facts.host_pointer);
}

/// With the program `Preserve` the render pass loads each attachment and
/// stores it again: guest RAM is as it was, padding and pixels.
#[test]
fn the_preserve_program_writes_every_attachment_back_unchanged() {
    let scene = render_scene(memfd_memory());
    let pattern = |x: u32, y: u32, bgra: bool| [x as u8 ^ 0x5a, y as u8, (x + y) as u8, bgra as u8];
    // Fill the pixels with a pattern; the padding stays 0xee.
    for (address, layout, bgra) in [
        (LINEAR, Layout::Linear { stride: STRIDE }, false),
        (TILED, Layout::GpuTiled, true),
    ] {
        let image = Target {
            index: 0,
            format: Format::Rgba8Unorm,
            layout,
            width: WIDTH,
            height: HEIGHT,
            address,
            view: target::View::PLAIN,
        };
        let mut bytes = read(&scene, address, image.span());
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = image.offset(x, y);
                bytes[at..at + 4].copy_from_slice(&pattern(x, y, bgra));
            }
        }
        let mut done = 0;
        while done < bytes.len() {
            let at = address + done as u64;
            let take = ((uat::PAGE - (at & (uat::PAGE - 1))) as usize).min(bytes.len() - done);
            scene
                .memory
                .write_slice(&bytes[done..done + take], GuestAddress(more_phys(at)))
                .unwrap();
            done += take;
        }
    }
    let mut renderer =
        VulkanRenderer::new(scene.memory.clone(), node()).with_program(Program::Preserve);
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    check_targets(&scene, pattern);
}

/// A render target that GZ5 does not write back is refused by name (GD8):
/// the fragment queue takes a channel error (GZ4), and guest RAM is
/// untouched.
#[test]
fn a_twiddled_render_target_is_refused_and_nothing_is_written() {
    let scene = render_scene(memfd_memory());
    let mut pbe = [0u8; 24];
    scene
        .memory
        .read_slice(&mut pbe, GuestAddress(more_phys(PBE1)))
        .unwrap();
    pbe[0] = (pbe[0] & !0x30) | 0x10;
    scene
        .memory
        .write_slice(&pbe, GuestAddress(more_phys(PBE1)))
        .unwrap();
    // No device is opened for a refused job: this runs on every host.
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node())
        .with_program(Program::Test { word: WORD });
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("the renderer: render target 1: the twiddled layout")),
        "{notes:?}"
    );
    check_targets(&scene, |_, _, _| [0xee; 4]);
}

/// Each render target alone, with the test shader: the linear one as
/// render target 0, and the tiled one as render target 0 too.
#[test]
fn each_layout_alone_arrives_in_guest_ram() {
    for (pbes, which) in [(&[PBE0][..], 0usize), (&[PBE1][..], 1)] {
        let scene = render_scene_of(memfd_memory(), pbes);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node())
            .with_program(Program::Test { word: WORD });
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{notes:?}");
        check_targets_of(&scene, &[which], expected);
    }
}

/// GR8: a guest's PBE names a target's stride and size, so the bytes the
/// model allocates for it have a limit. The largest stride of the field on
/// the largest height (34 GB) and the largest tiled image of 16 bytes
/// (4 GiB) are refused by name; so is a job whose targets together pass
/// the job's limit.
#[test]
fn a_target_or_a_job_past_the_byte_limits_is_refused_by_name() {
    let huge_stride = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        RGBA,
        16384,
        16384,
        0,
        Layout::Linear { stride: 1 << 21 },
    );
    let why = target::decode_pbe(2, &huge_stride).unwrap_err();
    assert!(why.starts_with("render target 2: "), "{why}");
    assert!(why.contains("past the 268435456 of one target"), "{why}");
    let huge_tiled =
        target::encode_pbe(0x38, values::FLOAT, RGBA, 16384, 16384, 0, Layout::GpuTiled);
    let why = target::decode_pbe(0, &huge_tiled).unwrap_err();
    assert!(why.contains("of one target (GR8)"), "{why}");
    // At the limit of one target: 8192 by 8192 of 4 bytes, linear.
    let at_limit = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        RGBA,
        8192,
        8192,
        0,
        Layout::Linear { stride: 8192 * 4 },
    );
    let one = target::decode_pbe(0, &at_limit).unwrap();
    assert_eq!(one.span(), target::MAX_TARGET_BYTES);
    // Two targets of 128 MiB each way fill a job; a third passes it.
    let half = Target {
        width: 8192,
        height: 4096,
        ..one
    };
    assert_eq!(target::job_bytes(&[half, half]), Ok(target::MAX_JOB_BYTES));
    let why = target::job_bytes(&[half, half, half]).unwrap_err();
    assert!(why.contains("past the 536870912 of a job"), "{why}");
}

/// The same through the job engine: a PBE with the largest stride is
/// refused by name, the fragment queue takes a channel error (GZ4), and
/// nothing is allocated or written.
#[test]
fn a_render_target_with_a_huge_stride_is_refused_and_nothing_is_written() {
    let scene = render_scene(memfd_memory());
    let pbe = target::encode_pbe(
        values::R8G8B8A8,
        values::UNORM,
        RGBA,
        WIDTH,
        16384,
        LINEAR,
        Layout::Linear { stride: 1 << 21 },
    );
    scene
        .memory
        .write_slice(&pbe, GuestAddress(more_phys(PBE0)))
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node())
        .with_program(Program::Test { word: WORD });
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("the renderer: render target 0:") && n.contains("(GR8)")),
        "{notes:?}"
    );
    check_targets(&scene, |_, _, _| [0xee; 4]);
}

// ---------------------------------------------------------------------
// GZ6: the guest's background and end-of-tile programs, translated.

/// The USC words of a background program: the uniform words, the code of
/// the main program and of the preamble.
#[test]
fn the_usc_words_of_a_background_program_name_its_code_and_uniforms() {
    let mut words = Vec::new();
    words.extend_from_slice(&target::encode_uniform_word(4, 8, 0x1_0002_0400));
    words.extend_from_slice(&target::encode_uniform_word(12, 64, 0x1_0002_0480));
    words.extend_from_slice(&target::encode_texture_word(0, 1, 0x1_0002_0100));
    words.extend_from_slice(&[target::usc::SHARED, 0x01, 0xbc, 0x10]);
    words.extend_from_slice(&[target::usc::SHADER, 0, 0x40, 0x12, 0x03, 0]);
    words.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
    words.extend_from_slice(&[target::usc::PRESHADER, 0, 0x80, 0xc0, 0x80, 0x12, 0x03, 0]);
    let list = target::usc_list(&words).unwrap();
    assert_eq!(
        list.uniforms,
        [
            target::UniformWord {
                start: 4,
                size: 8,
                buffer: 0x1_0002_0400
            },
            // The field's 0 is 64 halves.
            target::UniformWord {
                start: 12,
                size: 64,
                buffer: 0x1_0002_0480
            },
        ]
    );
    assert_eq!(list.shader, Some(0x0003_1240));
    assert_eq!(list.preshader, Some(0x0003_1280));
    assert_eq!(list.textures.len(), 1);
    // No preshader ends the list too.
    let n = words.len();
    words.truncate(n - 8);
    words.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
    assert_eq!(target::usc_list(&words).unwrap().preshader, None);
}

/// Mesa's tilebuffer layout: the targets in descending order of their
/// pixel size, stable, each after the ones before; past 64 bytes a sample
/// a target would spill, which is refused by name.
#[test]
fn the_tile_offsets_follow_mesas_tilebuffer_layout() {
    let at = |index, format| Target {
        index,
        format,
        layout: Layout::GpuTiled,
        width: 8,
        height: 8,
        address: 0,
        view: target::View::PLAIN,
    };
    let targets = [
        at(0, Format::Rgba8Unorm),
        at(1, Format::Rgba32Float),
        at(2, Format::R8Unorm),
        at(3, Format::R32Uint),
        at(5, Format::Rgba16Float),
    ];
    assert_eq!(
        target::tile_offsets(&targets),
        Ok(vec![(28, 0), (0, 1), (32, 2), (16, 3), (20, 5)])
    );
    let spilled = [
        at(0, Format::Rgba32Float),
        at(1, Format::Rgba32Float),
        at(2, Format::Rgba32Float),
        at(3, Format::Rgba32Float),
        at(4, Format::R8Unorm),
    ];
    let why = target::tile_offsets(&spilled).unwrap_err();
    assert!(why.contains("a spilled render target"), "{why}");
}

/// A program of the corpus of GD5 (`vmlab-hv-agx/tests/corpus`), Mesa's
/// compiler's output for `format`, `op` and one sample: its code, the main
/// program's offset and the preamble's.
fn corpus_program(format: &str, op: &str) -> (Vec<u8>, usize, Option<usize>) {
    // In the test binary: the render tests also run in a container that
    // has the binary alone.
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/bg_eot.jsonl"
    ));
    corpus_program_of(text, format, op, 1)
}

/// The same of `samples` samples (GZ26b2c).
fn ms_corpus_program(format: &str, op: &str, samples: u32) -> (Vec<u8>, usize, Option<usize>) {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/bg_eot.jsonl"
    ));
    corpus_program_of(text, format, op, samples)
}

/// The same from the programs of a layered render pass (GZ26b2b).
fn layered_corpus_program(format: &str, op: &str) -> (Vec<u8>, usize, Option<usize>) {
    layered_ms_corpus_program(format, op, 1)
}

/// The same of `samples` samples (GZ26b2d).
fn layered_ms_corpus_program(
    format: &str,
    op: &str,
    samples: u32,
) -> (Vec<u8>, usize, Option<usize>) {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/bg_eot_layered.jsonl"
    ));
    corpus_program_of(text, format, op, samples)
}

fn corpus_program_of(
    text: &str,
    format: &str,
    op: &str,
    samples: u32,
) -> (Vec<u8>, usize, Option<usize>) {
    for line in text.lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        let hit = p["keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["format"] == format && k["op"] == op && k["samples"] == samples);
        if hit {
            let code = p["code"].as_str().unwrap();
            let code = (0..code.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap())
                .collect();
            let main = p["main_offset"].as_u64().unwrap() as usize;
            let preamble = p["has_preamble"]
                .as_bool()
                .unwrap()
                .then(|| p["preamble_offset"].as_u64().unwrap() as usize);
            return (code, main, preamble);
        }
    }
    panic!("no {format} {op} x{samples} in the corpus");
}

/// Where the guest's programs of [`guest_scene`] are, in the job's USC
/// page (`usc_exec_base_isp` is `fuzzing::UVA`).
const BG_WORDS: u64 = USC_PAGE + 0x800;
const EOT_WORDS: u64 = USC_PAGE + 0x880;
const BG_CODE: u64 = USC_PAGE + 0x900;
const EOT_CODE: u64 = USC_PAGE + 0xc00;
const CLEAR: u64 = USC_PAGE + 0x600;
/// The clear colour, as Mesa uploads it for a normalised format: four
/// 32-bit floats at uniform halves 4 to 11 (`agx_build_bg_eot`).
const COLOUR: [f32; 4] = [0.25, 0.5, 0.75, 1.0];

/// The words of a USC list naming the corpus program at `code`, after
/// `before`.
pub(super) fn program_words(
    before: &[[u8; 8]],
    code: u64,
    main: usize,
    preamble: Option<usize>,
) -> Vec<u8> {
    let mut words: Vec<u8> = before.iter().flatten().copied().collect();
    let rel = |at: usize| ((code - fuzzing::UVA) as u32 + at as u32).to_le_bytes();
    words.extend_from_slice(&[target::usc::SHARED, 0x01, 0xbc, 0x10]);
    words.extend_from_slice(&[target::usc::SHADER, 0]);
    words.extend_from_slice(&rel(main));
    words.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
    match preamble {
        Some(at) => {
            words.extend_from_slice(&[target::usc::PRESHADER, 0, 0x80, 0xc0]);
            words.extend_from_slice(&rel(at));
        }
        None => words.extend_from_slice(&[target::usc::NO_PRESHADER, 0]),
    }
    words
}

/// The scene of the render tests with one stored render target, `pbe`, as
/// render target 0 of `format`, and the guest's programs of Mesa's
/// compiler for it: the background program of `op` (a clear from the
/// uniform colour, or a load from the target's own texture) and the
/// end-of-tile program's store.
fn guest_scene(pbe: u64, format: &str, op: &str) -> Scene {
    let scene = render_scene_of(memfd_memory(), &[pbe]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    // Mesa's `bg.usc = pipeline_clear.usc | 4` for fewer than four
    // targets, as for the store.
    scene.kwrite32(
        params + layout::fragment::BG_USC,
        (BG_WORDS - fuzzing::UVA) as u32 | 4,
    );
    scene.kwrite32(
        params + 0x348 + layout::fragment::EOT_USC,
        (EOT_WORDS - fuzzing::UVA) as u32 | 4,
    );
    let (code, main, preamble) = corpus_program(format, op);
    write(BG_CODE, &code);
    let before = match op {
        "clear" => {
            let colour: Vec<u8> = COLOUR.iter().flat_map(|c| c.to_le_bytes()).collect();
            write(CLEAR, &colour);
            vec![target::encode_uniform_word(4, 8, CLEAR)]
        }
        // The texture is a descriptor of the target's memory in Mesa's
        // driver; the model binds the target's copy, so the descriptor's
        // bytes are not read.
        _ => vec![target::encode_texture_word(0, 1, USC_PAGE + 0x700)],
    };
    write(BG_WORDS, &program_words(&before, BG_CODE, main, preamble));
    let (code, main, preamble) = corpus_program(format, "store");
    write(EOT_CODE, &code);
    let pbe_word = target::encode_texture_word(0, 1, pbe);
    write(
        EOT_WORDS,
        &program_words(&[pbe_word], EOT_CODE, main, preamble),
    );
    scene
}

/// The seam of GZ6 on the host: the driver's render job with the
/// background program of Mesa's compiler that clears an RGBA8 render
/// target, and the end-of-tile program that stores it, runs through the
/// translator on the software Vulkan; every pixel of the target is the
/// clear colour in guest RAM, in the linear layout and in the GPU-tiled
/// one (a BGRA8 target there), and no byte of padding is written.
#[test]
fn a_clear_of_mesas_background_program_arrives_in_guest_ram_in_both_layouts() {
    for (pbe, format, which) in [
        (PBE0, "r8g8b8a8_unorm", 0usize),
        (PBE1, "b8g8r8a8_unorm", 1),
    ] {
        let scene = guest_scene(pbe, format, "clear");
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{format}: {notes:?}");
        let [r, g, b, a] = COLOUR.map(|c| (c * 255.0).round() as u8);
        check_targets_near(&scene, which, |bgra| {
            if bgra { [b, g, r, a] } else { [r, g, b, a] }
        });
    }
}

/// G1978 (card #3444), mark TR: a job whose word of the background program is 0
/// has none. It runs, and with no draw its target keeps what memory had.
#[test]
fn a_job_with_no_background_program_starts_from_guest_memory() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(params + layout::fragment::BG_USC, 0);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    check_targets_of(&scene, &[0], |_, _, _| [0xee; 4]);
}

/// G2551 (card #3640): a job with no background program, whose draw stores its
/// colour as `srgba8` (the scene `srgb_dontcare` of #3630 in small). The tile
/// holds the encoded colour: the linear half arrives as 188, alpha as it is.
#[test]
fn a_draw_in_srgba8_over_a_target_that_starts_with_nothing_is_encoded() {
    let whole = [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]];
    let scene = triangle_scene(&whole, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(params + layout::fragment::BG_USC, 0);
    let mut code = tri_program("uniform").0;
    let at = (0..code.len() - 7)
        .step_by(2)
        .find(|i| code[*i] == 0x09 && code[i + 3] == 0x04 && code[i + 5..i + 7] == [0xfc, 0]);
    // The format is in the low four bits of the byte: 10 is `srgba8`.
    code[at.unwrap() + 3] = 0x0a;
    write(&scene, FS_CODE, &code);
    let colour = [0.5f32, 0.0, 1.0, 0.5].map(f32::to_le_bytes).concat();
    write(&scene, FS_UNIFORMS, &colour);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    for (x, y) in [(0, 0), (WIDTH / 2, HEIGHT / 2), (WIDTH - 1, HEIGHT - 1)] {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, [188.0 / 255.0, 0.0, 1.0, 0.5]), "{got:?}");
    }
}

/// The halves that the raw clear of [`half_float_target`] writes.
const HALVES: [u16; 4] = [0x3c00, 0xc000, 0x3555, 0x7bff];

/// Mesa's `mov r0, u6`, `mov r1, u7`, `st_tile` of `i16`, `stop`: the main
/// part of the clear of `r16g16b16a16_uint` in the corpus. Its preamble only
/// clamps the colour into `u6` and `u7`, which a uniform word fills here.
fn raw_i16_code() -> Vec<u8> {
    use vmlab_hv_agx::isa::Op;
    let (code, main, _) = corpus_program("r16g16b16a16_uint", "clear");
    assert_eq!(main, 0);
    let ops: Vec<Op> = vmlab_hv_agx::program::decode_run(&code, "main")
        .unwrap()
        .iter()
        .map(|i| i.op)
        .collect();
    assert_eq!(ops, [Op::Mov, Op::Mov, Op::StTile, Op::Stop]);
    code
}

/// The scene's linear target made `r16g16b16a16_float`, with Mesa's
/// end-of-tile store of that format and the raw clear of [`HALVES`]
/// ([`raw_i16_code`]). The stride is the row.
fn half_float_target(scene: &Scene) {
    let stride = WIDTH * 8;
    let pbe = target::encode_pbe(
        values::R16G16B16A16,
        values::FLOAT,
        RGBA,
        WIDTH,
        HEIGHT,
        LINEAR,
        Layout::Linear { stride },
    );
    write(scene, PBE0, &pbe);
    let (code, main, preamble) = corpus_program("r16g16b16a16_float", "store");
    write(scene, EOT_CODE, &code);
    let pbe_word = target::encode_texture_word(0, 1, PBE0);
    write(
        scene,
        EOT_WORDS,
        &program_words(&[pbe_word], EOT_CODE, main, preamble),
    );
    write(scene, BG_CODE, &raw_i16_code());
    let colour: Vec<u8> = HALVES.iter().flat_map(|h| h.to_le_bytes()).collect();
    write(scene, CLEAR, &colour);
    let uniform = target::encode_uniform_word(12, 4, CLEAR);
    write(
        scene,
        BG_WORDS,
        &program_words(&[uniform], BG_CODE, 0, None),
    );
}

/// The halves of pixel (`x`, `y`) of the target of [`half_float_target`].
fn halves_at(scene: &Scene, x: u32, y: u32) -> [u16; 4] {
    let bytes = read(scene, LINEAR + u64::from((y * WIDTH + x) * 8), 8);
    std::array::from_fn(|c| u16::from_le_bytes([bytes[2 * c], bytes[2 * c + 1]]))
}

/// G45 of macos-m1 (card #2932): a background program that clears a target
/// of 16-bit floats with a raw `i16` store ([`half_float_target`]) arrives
/// in guest RAM as the halves its registers held.
#[test]
fn a_raw_i16_clear_of_a_half_float_target_arrives_in_guest_ram_as_its_halves() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    half_float_target(&scene);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            assert_eq!(halves_at(&scene, x, y), HALVES, "({x}, {y})");
        }
    }
}

/// G162 (card #2973), mark TR: the same clear into a target of two planes.
/// The colour arrives as a word of ten bits a channel, blue in the low
/// bits, clamped to the range of the format, and the alpha as a byte of the
/// second plane.
#[test]
fn a_clear_of_a_target_of_two_planes_arrives_in_both() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    half_float_target(&scene);
    let row = WIDTH.next_multiple_of(16);
    let alpha = LINEAR + u64::from(row * 4 * HEIGHT).next_multiple_of(16);
    assert!(
        row * 5 * HEIGHT + 16 <= WIDTH * 8 * HEIGHT,
        "inside the scene's target"
    );
    let pbe = super::target_tests::planes_pbe(WIDTH, HEIGHT, LINEAR, alpha);
    write(&scene, PBE0, &pbe);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let (word, a) = super::xr::planes(HALVES.map(super::cmdbuf::half));
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = u64::from(y * row + x);
            assert_eq!(read(&scene, LINEAR + at * 4, 4), word, "({x}, {y})");
            assert_eq!(read(&scene, alpha + at, 1), [a], "({x}, {y})");
        }
    }
}

/// G2053 (card #3484), mark TR: the same clear into the linear form of the
/// two planes. The bytes between the rows stay as they were.
#[test]
fn a_clear_of_a_linear_target_of_two_planes_arrives_in_both() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    half_float_target(&scene);
    let strides = [WIDTH * 4 + 32, WIDTH.next_multiple_of(16) + 16];
    let alpha = LINEAR + u64::from(strides[0] * HEIGHT);
    let end = strides[0] * HEIGHT + strides[1] * HEIGHT;
    assert!(end <= WIDTH * 8 * HEIGHT, "inside the scene's target");
    write(&scene, LINEAR, &vec![0x5a; end as usize]);
    let size = (WIDTH, HEIGHT);
    let pbe = super::target_tests::linear_planes_pbe(size, [LINEAR, alpha], strides);
    write(&scene, PBE0, &pbe);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let (word, a) = super::xr::planes(HALVES.map(super::cmdbuf::half));
    for (va, stride, texel) in [(LINEAR, strides[0], &word[..]), (alpha, strides[1], &[a])] {
        for y in 0..HEIGHT {
            let row = read(&scene, va + u64::from(y * stride), stride as usize);
            let (texels, rest) = row.split_at(WIDTH as usize * texel.len());
            assert!(texels.chunks(texel.len()).all(|t| t == texel), "row {y}");
            assert!(rest.iter().all(|b| *b == 0x5a), "behind row {y}");
        }
    }
}

/// G2057 (card #3484), mark TR: the clear of a target of two planes of one size
/// arrives in both, as the bytes of the colour or as its luma and chroma.
#[test]
fn a_clear_of_a_target_of_two_planes_of_one_size_arrives_in_both() {
    let rows = [WIDTH, WIDTH * 2].map(|r| r.next_multiple_of(32));
    let second = LINEAR + u64::from(rows[0] * HEIGHT);
    let colour = COLOUR.map(|c| (c * 255.0).round() as u8);
    let luma = {
        let layout = Layout::GpuTiled;
        let mut one = target::Target::plain(0, Format::Planes444, layout, 1, 1, 0);
        one.view.ycbcr = super::texture::YCbCr::Full;
        one.split(&colour)
    };
    let bytes = (vec![colour[0]], colour[1..3].to_vec());
    for (linear, value, (first, pair)) in [(true, 0, bytes), (false, 1, luma)] {
        let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
        let size = (WIDTH, HEIGHT);
        let at = [LINEAR, second];
        let pbe = super::target_tests::full_planes_pbe(size, at, rows, linear, value);
        write(&scene, PBE0, &pbe);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{notes:?}");
        for (va, row, texel) in [(LINEAR, rows[0], &first), (second, rows[1], &pair)] {
            for y in 0..HEIGHT {
                let len = WIDTH as usize * texel.len();
                let got = read(&scene, va + u64::from(y * row), len);
                assert!(
                    got.chunks(texel.len()).all(|t| t == texel),
                    "{linear}, row {y}"
                );
            }
        }
    }
}

/// G2060 (card #3484), mark TR: a raw `i16` clear of the same target is one of
/// 16-bit floats, each clamped to the range of a byte.
#[test]
fn a_raw_i16_clear_of_two_planes_of_one_size_is_of_half_floats() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    half_float_target(&scene);
    let rows = [WIDTH, WIDTH * 2].map(|r| r.next_multiple_of(32));
    let second = LINEAR + u64::from(rows[0] * HEIGHT);
    let pbe =
        super::target_tests::full_planes_pbe((WIDTH, HEIGHT), [LINEAR, second], rows, true, 0);
    write(&scene, PBE0, &pbe);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    // 1.0, -2.0 and a third of `HALVES`.
    for y in 0..HEIGHT {
        let first = read(&scene, LINEAR + u64::from(y * rows[0]), WIDTH as usize);
        assert!(first.iter().all(|b| *b == 255), "row {y}");
        let pair = read(&scene, second + u64::from(y * rows[1]), WIDTH as usize * 2);
        assert!(pair.chunks(2).all(|p| p == [0, 85]), "row {y}");
    }
}

/// G281 (card #2997), mark D for the raw halves of the clear: the same
/// clear into a target of the wide extended range format. Each half arrives
/// as the nearest number of ten bits above six zeros, blue first, the
/// colour clamped to the range of the format and the alpha to 1.
#[test]
fn a_clear_of_a_target_of_the_wide_extended_range_format_arrives_as_its_numbers() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    half_float_target(&scene);
    let layout = Layout::Linear { stride: WIDTH * 8 };
    let (channels, bgra) = (values::R16G16B16A16, [2, 1, 0, 3]);
    let pbe = target::encode_pbe(channels, values::XR, bgra, WIDTH, HEIGHT, LINEAR, layout);
    write(&scene, PBE0, &pbe);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    // [`HALVES`] are 1, -2, a third and the largest half: a third of 510 is
    // 170 above the 384 of zero.
    let expected = [554, 0, 894, 894].map(|n: u16| n << 6);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            assert_eq!(halves_at(&scene, x, y), expected, "({x}, {y})");
        }
    }
}

/// G461 (card #3036), mark D for the raw halves of the clear: the same clear
/// into a target of the 32-bit extended range format. The alpha has no place
/// in it, and the padding is ones.
#[test]
fn a_clear_of_a_target_of_the_32_bit_extended_range_format_arrives_as_its_numbers() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    half_float_target(&scene);
    let layout = Layout::Linear { stride: WIDTH * 4 };
    let (channels, bgra) = (values::R10G10B10A2, [2, 1, 0, 3]);
    let pbe = target::encode_pbe(channels, values::XR, bgra, WIDTH, HEIGHT, LINEAR, layout);
    write(&scene, PBE0, &pbe);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    // The numbers of the wide format's test, blue in the low bits.
    let expected = (554 | 894 << 20 | 3u32 << 30).to_le_bytes();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = LINEAR + u64::from((y * WIDTH + x) * 4);
            assert_eq!(read(&scene, at, 4), expected, "({x}, {y})");
        }
    }
}

/// G2554 (card #3640): the raw `i16` clear of the packed formats of 16 bits,
/// whose tile holds half floats too (the scenes `target_b5g6r5` and
/// `target_bgr5a1` of #3630 in small).
#[test]
fn a_raw_i16_clear_of_a_packed_16_bit_target_arrives_as_its_colour() {
    // Red 1, green 0.25, blue 0, alpha 1, blue in the low bits.
    let colour = [0x3c00u16, 0x3400, 0, 0x3c00]
        .map(u16::to_le_bytes)
        .concat();
    for (channels, format, want) in [
        (values::R5G6B5, "b5g6r5_unorm", 31 << 11 | 16 << 5),
        (
            values::R5G5B5A1,
            "b5g5r5a1_unorm",
            1 << 15 | 31 << 10 | 8 << 5,
        ),
    ] {
        let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
        half_float_target(&scene);
        // A row is a whole number of 16 bytes.
        let stride = (WIDTH * 2).next_multiple_of(16);
        let layout = Layout::Linear { stride };
        let pbe = target::encode_pbe(
            channels,
            values::UNORM,
            [2, 1, 0, 3],
            WIDTH,
            HEIGHT,
            LINEAR,
            layout,
        );
        write(&scene, PBE0, &pbe);
        let (code, main, preamble) = corpus_program(format, "store");
        write(&scene, EOT_CODE, &code);
        let word = target::encode_texture_word(0, 1, PBE0);
        let words = program_words(&[word], EOT_CODE, main, preamble);
        write(&scene, EOT_WORDS, &words);
        write(&scene, CLEAR, &colour);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{format}: {notes:?}");
        let bytes = read(&scene, LINEAR, (stride * HEIGHT) as usize);
        let rows = bytes.chunks_exact(stride as usize);
        let texels = rows.flat_map(|r| r[..WIDTH as usize * 2].as_chunks::<2>().0);
        let wrong = texels.filter(|t| u16::from_le_bytes(**t) != want).count();
        assert_eq!(wrong, 0, "{format}: {:?}", &bytes[..2]);
    }
}

/// G2562 (card #3640), `blur_pass_rg11b10f` of #3630 in small: a store into a
/// target of 11, 11 and 10 bits is rounded to the nearest value, a tie to the
/// even one, and what is past the format is its largest value. Measured on an
/// M1 with every half float from 0 to 65504.
#[test]
fn a_store_into_a_packed_float_target_is_rounded_to_the_nearest() {
    let bits = |r: u32, g: u32, b: u32| r | g << 11 | b << 22;
    for (colour, want) in [
        // The step of red and green at 1 is 1/64 and that of blue 1/32.
        (
            [1.0 + 0.6 / 64.0, 1.0 + 0.4 / 64.0, 1.0 + 0.6 / 32.0],
            bits(0x3c1, 0x3c0, 0x1e1),
        ),
        (
            [1.0 + 0.5 / 64.0, 1.0 + 1.5 / 64.0, 1.0 + 0.5 / 32.0],
            bits(0x3c0, 0x3c2, 0x1e0),
        ),
        ([65504.0, 65280.0, 65504.0], bits(0x7bf, 0x7bf, 0x3df)),
        ([0.0, -1.0, 0.25], bits(0, 0, 0x1a0)),
    ] {
        let scene = guest_scene(PBE0, "r11g11b10_float", "clear");
        let stride = WIDTH * 4;
        let pbe = target::encode_pbe(
            values::R11G11B10,
            values::FLOAT,
            RGBA,
            WIDTH,
            HEIGHT,
            LINEAR,
            Layout::Linear { stride },
        );
        write(&scene, PBE0, &pbe);
        let words: Vec<u8> = colour.iter().flat_map(|c: &f32| c.to_le_bytes()).collect();
        write(&scene, CLEAR, &words);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{notes:?}");
        let bytes = read(&scene, LINEAR, (stride * HEIGHT) as usize);
        let texels = bytes.as_chunks::<4>().0.iter();
        let wrong = texels.filter(|t| u32::from_le_bytes(**t) != want).count();
        assert_eq!(wrong, 0, "{colour:?}: {:x?}, not {want:x}", &bytes[..4]);
    }
}

/// G45 in a draw (card #2932): a fragment shader that writes a target of
/// 16-bit floats with a raw `i16` store, over the raw clear. The triangle
/// scene, its fragment shader [`raw_i16_code`] with halves of its own:
/// inside the triangle they arrive in guest RAM, outside the clear's.
#[test]
fn a_raw_i16_store_of_a_draw_into_a_half_float_target_writes_its_halves() {
    const DRAWN: [u16; 4] = [0x3800, 0x4900, 0xbc00, 0x0001];
    let scene = triangle_scene(
        &[[-0.9, -0.8], [0.9, -0.8], [0.0, 0.8]],
        false,
        [0, 0, WIDTH.into(), HEIGHT.into()],
    );
    half_float_target(&scene);
    write(&scene, FS_CODE, &raw_i16_code());
    let colour: Vec<u8> = DRAWN.iter().flat_map(|h| h.to_le_bytes()).collect();
    write(&scene, FS_UNIFORMS, &colour);
    let uniform = target::encode_uniform_word(12, 4, FS_UNIFORMS);
    write(
        &scene,
        FS_WORDS,
        &program_words(&[uniform], FS_CODE, 0, None),
    );
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(halves_at(&scene, WIDTH / 2, HEIGHT / 2), DRAWN);
    for (x, y) in [(0, 0), (WIDTH - 1, 0), (0, HEIGHT - 1)] {
        assert_eq!(halves_at(&scene, x, y), HALVES, "({x}, {y})");
    }
}

/// Where the metadata of the compressed targets of GZ11e L10 is: free
/// bytes of the USC page.
const GL_META: u64 = USC_PAGE + 0x3800;

/// The PBE Mesa's GL driver writes for a window's colour buffer
/// (`agx_batch_upload_pbe` at `mesa-26.3.1`, read for card GZ11e): 2D,
/// GPU-tiled, one level and one layer, the swizzle from the format's
/// description, and, for a compressed buffer, `Compressed` and `Extended`
/// with the metadata's address as the acceleration buffer.
fn gl_window_pbe(channels: u32, swizzle: [u32; 4], meta: Option<u64>) -> [u8; 24] {
    let mut pbe = target::encode_pbe(
        channels,
        values::UNORM,
        swizzle,
        WIDTH,
        HEIGHT,
        TILED,
        Layout::GpuTiled,
    );
    if let Some(meta) = meta {
        pbe[7] |= 1 << 3;
        pbe[15] |= 1 << 7;
        pbe[16..].copy_from_slice(&(meta >> 4).to_le_bytes());
    }
    pbe
}

/// GZ11e L10 and L11 (F13 and F14 of `GZ11-REPORT.md`): the two forms
/// GZ11d's run refused decode as the render targets GZ26 writes back. A
/// 10-bit window of `eglChooseConfig`'s first config, `XRGB2101010`, is
/// R10G10B10A2 with the swizzle `[2, 1, 0, 0]` (the X has no channel): an
/// `A2R10G10B10` attachment, blue in the low bits. A compressed colour
/// buffer of Mesa's GL driver names its metadata as the acceleration
/// buffer, which the renderer writes back in the form of GD6. This needs
/// no device.
#[test]
fn the_gl_drivers_ten_bit_and_compressed_window_targets_decode() {
    for x in 0..3 {
        let t =
            target::decode_pbe(0, &gl_window_pbe(values::R10G10B10A2, [2, 1, 0, x], None)).unwrap();
        assert!(t.format.bgra, "the swizzle [2, 1, 0, {x}]");
        assert_eq!(t.format.channels, values::R10G10B10A2);
        assert_eq!(
            vulkan::host_format(t.format),
            Some(ash::vk::Format::A2R10G10B10_UNORM_PACK32)
        );
        assert_eq!(t.view.meta, None);
    }
    let rgb = target::decode_pbe(0, &gl_window_pbe(values::R10G10B10A2, RGBA, None)).unwrap();
    assert_eq!(rgb.format, Format::Rgb10A2Unorm);
    assert_eq!(
        vulkan::host_format(rgb.format),
        Some(ash::vk::Format::A2B10G10R10_UNORM_PACK32)
    );
    for (channels, swizzle) in [
        (values::R8G8B8A8, BGRA),
        (values::R10G10B10A2, [2, 1, 0, 0]),
    ] {
        let t = target::decode_pbe(0, &gl_window_pbe(channels, swizzle, Some(GL_META))).unwrap();
        assert_eq!(t.view.meta, Some(GL_META), "{channels:#x}");
        assert!(t.meta_bytes() > 0);
        let mut meta = vec![0u8; t.meta_bytes()];
        t.mark_meta(&mut meta);
        // One word for each 16 by 16 tile of the level, marked
        // uncompressed.
        let plain = super::miptree::uncompressed_tile_word(4).unwrap();
        let marked = meta
            .as_chunks::<8>()
            .0
            .iter()
            .filter(|w| u64::from_le_bytes(**w) == plain)
            .count();
        assert_eq!(marked, (WIDTH.div_ceil(16) * HEIGHT.div_ceil(16)) as usize);
    }
    // Compressed with no acceleration buffer stays refused by name.
    let mut bare = gl_window_pbe(values::R8G8B8A8, BGRA, None);
    bare[7] |= 1 << 3;
    let why = target::decode_pbe(0, &bare).unwrap_err();
    assert!(why.contains("no acceleration buffer"), "{why}");
}

/// The same on the host: Mesa's background program clears each of the GL
/// driver's window targets of L10 and L11 and its end-of-tile program
/// stores it. Every pixel arrives in guest RAM as the clear colour within
/// one step (a 10-bit target's red, green and blue fields, blue in the low
/// bits), and a compressed target's metadata marks each tile uncompressed.
#[test]
fn the_gl_drivers_ten_bit_and_compressed_window_targets_are_written_back() {
    for (channels, swizzle, format, meta) in [
        (values::R10G10B10A2, [2, 1, 0, 0], "b10g10r10x2_unorm", None),
        (values::R8G8B8A8, BGRA, "b8g8r8a8_unorm", Some(GL_META)),
        (
            values::R10G10B10A2,
            [2, 1, 0, 0],
            "b10g10r10x2_unorm",
            Some(GL_META),
        ),
    ] {
        let scene = guest_scene(PBE1, format, "clear");
        let pbe = gl_window_pbe(channels, swizzle, meta);
        let t = target::decode_pbe(0, &pbe).unwrap();
        scene
            .memory
            .write_slice(&pbe, GuestAddress(more_phys(PBE1)))
            .unwrap();
        // The metadata of a buffer Mesa takes back from its cache: the
        // modes its earlier use left, which a clear does not read (GZ11e
        // run, glmark2: `0xff000000ff000000`).
        let stale = STALE_MODES.to_le_bytes().repeat(t.meta_bytes() / 8);
        if meta.is_some() {
            scene
                .memory
                .write_slice(&stale, GuestAddress(more_phys(GL_META)))
                .unwrap();
        }
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{format}: {notes:?}");
        let bytes = read(&scene, t.address, t.span());
        let ten = channels == values::R10G10B10A2;
        let want: Vec<u32> = if ten {
            [COLOUR[2], COLOUR[1], COLOUR[0]]
                .iter()
                .map(|c| (c * 1023.0).round() as u32)
                .collect()
        } else {
            [COLOUR[2], COLOUR[1], COLOUR[0], COLOUR[3]]
                .iter()
                .map(|c| (c * 255.0).round() as u32)
                .collect()
        };
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = t.offset(x, y);
                let px = &bytes[at..at + 4];
                let got: Vec<u32> = if ten {
                    let v = u32::from_le_bytes(px.try_into().unwrap());
                    vec![v & 0x3ff, (v >> 10) & 0x3ff, (v >> 20) & 0x3ff]
                } else {
                    px.iter().map(|b| u32::from(*b)).collect()
                };
                assert!(
                    got.iter().zip(&want).all(|(g, w)| g.abs_diff(*w) <= 1),
                    "{format}, meta {meta:?}: ({x}, {y}) is {got:?}, not {want:?}"
                );
            }
        }
        if meta.is_some() {
            let mut marked = stale.clone();
            t.mark_meta(&mut marked);
            assert!(
                read(&scene, GL_META, t.meta_bytes()) == marked,
                "{format}: the metadata is not marked uncompressed"
            );
        }
        eprintln!("GZ11e: {format}, meta {meta:?}: every pixel written back");
    }
    // A background program that loads the target reads its metadata. The
    // stale modes are neither plain nor solid: memory the image never
    // wrote, loaded as plain (GZ28l, F10), so every pixel comes back as
    // guest RAM holds it and the metadata is marked uncompressed. GZ30d:
    // this case expected the refusal GZ28l removed.
    let scene = guest_scene(PBE1, "b8g8r8a8_unorm", "load");
    let pbe = gl_window_pbe(values::R8G8B8A8, BGRA, Some(GL_META));
    let t = target::decode_pbe(0, &pbe).unwrap();
    scene
        .memory
        .write_slice(&pbe, GuestAddress(more_phys(PBE1)))
        .unwrap();
    let stale = STALE_MODES.to_le_bytes().repeat(t.meta_bytes() / 8);
    scene
        .memory
        .write_slice(&stale, GuestAddress(more_phys(GL_META)))
        .unwrap();
    let pattern = |x: u32, y: u32| [x as u8, y as u8 ^ 0x5a, (x * y) as u8, 0xc3];
    let mut bytes = read(&scene, t.address, t.span());
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = t.offset(x, y);
            bytes[at..at + 4].copy_from_slice(&pattern(x, y));
        }
    }
    write(&scene, t.address, &bytes);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let back = read(&scene, t.address, t.span());
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = t.offset(x, y);
            assert_eq!(back[at..at + 4], pattern(x, y), "({x}, {y})");
        }
    }
    let mut marked = stale;
    t.mark_meta(&mut marked);
    assert!(
        read(&scene, GL_META, t.meta_bytes()) == marked,
        "the loaded target's metadata is not marked uncompressed"
    );
}

/// The modes GZ11e's run found in the metadata of a window buffer of
/// glmark2's before its first clear: no mode of Mesa's layout.
const STALE_MODES: u64 = 0xff00_0000_ff00_0000;

/// The background programs whose target's metadata is not read (GZ11e
/// L10): one that writes the target, samples no copy of it, over a render
/// area of the whole target.
#[test]
fn a_background_that_overwrites_a_target_does_not_read_its_metadata() {
    let t = target::decode_pbe(0, &gl_window_pbe(values::R8G8B8A8, BGRA, Some(GL_META))).unwrap();
    let clear = background::Background {
        spirv: Arc::default(),
        uniforms: Vec::new(),
        outputs: vec![0],
        textures: Vec::new(),
        samplers: Vec::new(),
        discarded: Vec::new(),
        places: Vec::new(),
        accesses: Vec::new(),
        push: false,
        srgb: Vec::new(),
    };
    assert!(clear.overwrites(&t, (WIDTH, HEIGHT)));
    assert!(clear.overwrites(&t, (WIDTH + 8, HEIGHT + 8)));
    assert!(!clear.overwrites(&t, (WIDTH - 1, HEIGHT)));
    assert!(!clear.overwrites(&t, (WIDTH, HEIGHT - 1)));
    let load = background::Background {
        textures: vec![(0, 0)],
        ..clear.clone()
    };
    assert!(!load.overwrites(&t, (WIDTH, HEIGHT)));
    let other = background::Background {
        outputs: vec![1],
        ..clear
    };
    assert!(!other.overwrites(&t, (WIDTH, HEIGHT)));
}

/// The background program of a load samples the target's own texture: the
/// render pass binds a copy of the target as guest RAM holds it, so every
/// pixel comes back as it was.
#[test]
fn a_load_of_mesas_background_program_keeps_every_pixel() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "load");
    let image = Target {
        index: 0,
        format: Format::Rgba8Unorm,
        layout: Layout::Linear { stride: STRIDE },
        width: WIDTH,
        height: HEIGHT,
        address: LINEAR,
        view: target::View::PLAIN,
    };
    let pattern = |x: u32, y: u32| [x as u8, y as u8 ^ 0x33, (x * y) as u8, 0x81];
    let mut bytes = read(&scene, LINEAR, image.span());
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = image.offset(x, y);
            bytes[at..at + 4].copy_from_slice(&pattern(x, y));
        }
    }
    let mut done = 0;
    while done < bytes.len() {
        let at = LINEAR + done as u64;
        let take = ((uat::PAGE - (at & (uat::PAGE - 1))) as usize).min(bytes.len() - done);
        scene
            .memory
            .write_slice(&bytes[done..done + take], GuestAddress(more_phys(at)))
            .unwrap();
        done += take;
    }
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    check_targets_of(&scene, &[0], |x, y, _| pattern(x, y));
}

/// Card #3205: the copy of the target that a background program loads stays on
/// the device too. Each job loads what the guest wrote before it, or what the
/// job before left where the guest wrote nothing: here loads, and a clear.
#[test]
fn a_background_program_loads_what_changed_since_the_job_before() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "load");
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let watch = super::kept_tests::Watch::on(&scene.memory);
    assert!(renderer.watch_slot().set(watch).is_ok());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.stays_from(0);
    let start = GuestAddress(fuzzing::RAM);
    let mut ram = vec![0u8; fuzzing::RAM_BYTES];
    scene.memory.read_slice(&mut ram, start).unwrap();
    // The programs of the two jobs, on one page.
    let programs = |scene: &Scene| {
        let mut page = vec![0u8; uat::PAGE as usize];
        let at = GuestAddress(more_phys(USC_PAGE));
        scene.memory.read_slice(&mut page, at).unwrap();
        page
    };
    let clear = programs(&guest_scene(PBE0, "r8g8b8a8_unorm", "clear"));
    let load = programs(&scene);
    let mut want = vec![[0u8; 4]; (WIDTH * HEIGHT) as usize];
    let whole = u64::from(4 * WIDTH * HEIGHT);
    // The rows that the guest writes before each job, the job, and the bytes
    // that go into the attachment and the copy at least.
    let jobs = [
        (0..HEIGHT, &load, 2 * whole),
        (0..0, &load, 0),
        (3..4, &load, u64::from(2 * 4 * WIDTH)),
        (0..0, &load, 0),
        (0..0, &clear, 0),
        // The attachment has the colour, and the copy takes it.
        (0..0, &load, whole),
        (60..HEIGHT, &load, u64::from(2 * 4 * WIDTH * (HEIGHT - 60))),
        (0..0, &load, 0),
    ];
    for (job, (rows, program, least)) in jobs.into_iter().enumerate() {
        for y in rows.clone() {
            for x in 0..WIDTH {
                want[(y * WIDTH + x) as usize] = [x as u8, y as u8 ^ 0x33, job as u8, 0x81];
            }
        }
        // The queues as they were before the first job.
        scene.memory.write_slice(&ram, start).unwrap();
        write_pages(&scene, USC_PAGE, program);
        for (y, row) in (0..).zip(want.chunks(WIDTH as usize)) {
            write_pages(&scene, LINEAR + y * u64::from(STRIDE), row.as_flattened());
        }
        if program == &clear {
            want.fill(COLOUR.map(|c| (c * 255.0).round() as u8));
        }
        let before = renderer.target_counts().unwrap();
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "job {job}: {notes:?}");
        check_targets_of(&scene, &[0], |x, y, _| want[(y * WIDTH + x) as usize]);
        let now = renderer.target_counts().unwrap();
        // Both are made by the first job alone.
        assert_eq!(now.images - before.images, if job == 0 { 2 } else { 0 });
        // More only for the rows on the pages of the watch of those rows.
        let page = match rows.len() {
            0 => 0,
            _ => u64::from(2 * 4 * WIDTH) * 2 * crate::WATCH_PAGE.div_ceil(u64::from(STRIDE)),
        };
        let uploaded = now.uploaded - before.uploaded;
        assert!(
            (least..=least + page).contains(&uploaded),
            "job {job}: {uploaded} of {least}"
        );
    }
}

/// The linear target of [`guest_scene`] as `pattern` fills it.
fn fill_linear(scene: &Scene, pattern: impl Fn(u32, u32) -> [u8; 4]) {
    let mut bytes = read(scene, LINEAR, (STRIDE * HEIGHT) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = (y * STRIDE + 4 * x) as usize;
            bytes[at..at + 4].copy_from_slice(&pattern(x, y));
        }
    }
    write_pages(scene, LINEAR, &bytes);
}

/// G41 (card #2929): a background program of our own that loads its target
/// through a sampler of unnormalised coordinates in state slot 1, where
/// Mesa's reads the image without one: the centre of the pixel, Mesa's
/// `smpf` at `auto_lod` and Mesa's store. `compare`: the sampler's
/// comparison.
fn sampled_load_scene(compare: Option<u64>) -> Scene {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "load");
    let mut code = lod_main(2);
    let smpf = code.len() - 10;
    code[smpf - 12 + 4] = 0x03;
    code[smpf - 6 + 4] = 0x03;
    code[smpf..smpf + 8].copy_from_slice(&[0x31, 0x11, 0x04, 0x00, 0x00, 0x62, 0x0f, 0x01]);
    code.extend([0x48, 0x0c, 0, 0]);
    code.extend([0x09, 0x11, 0x00, 0x04, 0xf0, 0xfc, 0x00, 0x03]);
    code.extend([0x88, 0x00]);
    write_pages(&scene, BG_CODE, &code);
    let sampler = super::cmdbuf::by_name("Sampler").pack(&[
        ("Maximum anisotropy", 1),
        ("Magnify", 1),
        ("Minify", 1),
        ("Pixel coordinates", 1),
        ("Compare func", compare.unwrap_or(0)),
        ("Compare enable", u64::from(compare.is_some())),
    ]);
    write_pages(&scene, USC_PAGE + 0x740, &sampler);
    let mut word = target::encode_texture_word(1, 1, USC_PAGE + 0x740);
    word[0] = target::usc::SAMPLER;
    let before = [target::encode_texture_word(0, 1, USC_PAGE + 0x700), word];
    write_pages(&scene, BG_WORDS, &program_words(&before, BG_CODE, 0, None));
    scene
}

/// The cause of G41 (card #2929): the pipeline of a background program had
/// no sampler in its layout and its descriptor set, so one that samples
/// through a sampler read a descriptor that is not there, on which RADV ran
/// 122 s until the host reset the GPU. Its sampler is now bound, and the
/// load gives every pixel back.
#[test]
fn a_background_program_that_loads_through_a_sampler_keeps_every_pixel() {
    // The comparison `Never` that no sample of the program asks for too.
    for compare in [None, Some(7)] {
        let scene = sampled_load_scene(compare);
        let pattern = |x: u32, y: u32| [x as u8, y as u8 ^ 0x33, (x * y) as u8, 0x81];
        fill_linear(&scene, pattern);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{compare:?}: {notes:?}");
        check_targets_of(&scene, &[0], |x, y, _| pattern(x, y));
    }
}

/// A background program's sampler that no word of its list names is
/// refused by name before the device opens, with nothing written (GD8).
#[test]
fn a_background_program_whose_sampler_no_word_names_is_refused() {
    let scene = sampled_load_scene(None);
    let texture = target::encode_texture_word(0, 1, USC_PAGE + 0x700);
    write_pages(
        &scene,
        BG_WORDS,
        &program_words(&[texture], BG_CODE, 0, None),
    );
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("the background program, sampler 1: no word names it")),
        "{notes:?}"
    );
    check_targets_of(&scene, &[0], |_, _, _| [0xee; 4]);
}

/// F2 of card #2929: every translated module declares `Int64` and `Int16`
/// (`VUID-VkShaderModuleCreateInfo-pCode-08740`), so both features are
/// enabled, and a device that lacks one is refused by the feature's name.
#[test]
fn the_device_is_asked_for_the_integers_that_every_module_declares() {
    use ash::vk::PhysicalDeviceFeatures;
    let all = PhysicalDeviceFeatures::default()
        .shader_int64(true)
        .shader_int16(true);
    let enabled = vulkan::module_features(&all).unwrap();
    assert_eq!((enabled.shader_int64, enabled.shader_int16), (1, 1));
    for (base, name) in [
        (all.shader_int16(false), "shaderInt16"),
        (all.shader_int64(false), "shaderInt64"),
    ] {
        let why = vulkan::module_features(&base).unwrap_err();
        assert!(why.contains(name), "{why}");
    }
}

/// Found with G41 (card #2929): the first barrier of a render, of the
/// colour aspect, held the depth and stencil attachment too, which is not
/// valid Vulkan for a stencil buffer alone. The attachment follows the
/// colour attachments and the loads' copies, and is in neither range.
#[test]
fn the_colour_barrier_of_a_render_leaves_out_the_depth_and_stencil_attachment() {
    // Two attachments and a load's copy, the depth and stencil attachment
    // at 3, and two one-sample images of a multisampled render.
    for (wide_at, raw_at) in [(4, 4), (4, 6)] {
        let copied: Vec<usize> = vulkan::colour_copies(3, wide_at, raw_at)
            .into_iter()
            .flatten()
            .collect();
        assert!(!copied.contains(&3), "{copied:?}");
        assert_eq!(copied.len(), 3 + raw_at - wide_at);
    }
}

/// The guest's programs are translated before the device opens: a
/// background program the translation refuses fails the job by name (GD8),
/// the fragment queue takes a channel error (GZ4), and nothing is written.
/// This needs no device.
#[test]
fn a_background_program_outside_the_translation_is_refused_and_nothing_is_written() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    // jmp_any 634 bytes back, out of the part, then stop: a jump that is
    // neither a loop nor a skip is outside the translation (GX6).
    scene
        .memory
        .write_slice(
            &[0x00, 0xc0, 0x86, 0xfd, 0xff, 0xff, 0x88, 0x00],
            GuestAddress(more_phys(BG_CODE)),
        )
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes
            .iter()
            .any(|n| n.starts_with("the renderer: the background program: ")
                && n.contains("jmp_any")),
        "{notes:?}"
    );
    check_targets_of(&scene, &[0], |_, _, _| [0xee; 4]);
}

/// The end-of-tile program must be the store of the targets it names: one
/// whose `imgwblk` names another texture slot is refused by name.
#[test]
fn an_end_of_tile_program_that_is_not_the_store_is_refused() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let fragment = super::queue::Fragment {
        width: WIDTH,
        height: HEIGHT,
        usc_base: fuzzing::UVA,
        eot_usc: (EOT_WORDS - fuzzing::UVA) as u32 | 4,
        bg_usc: (BG_WORDS - fuzzing::UVA) as u32 | 4,
        zs: Default::default(),
        sampler_heap: 0,
        sampler_count: 0,
        multisamplectl: 0,
        oclqry_base: 0,
        tile_size: None,
        samples: 1,
    };
    let linear = Target {
        index: 0,
        format: Format::Rgba8Unorm,
        layout: Layout::Linear { stride: STRIDE },
        width: WIDTH,
        height: HEIGHT,
        address: LINEAR,
        view: target::View::PLAIN,
    };
    let slot = fuzzing::VM_SLOT;
    let mut targets = [linear];
    let tile = background::tilebuffer(&mut users, slot, &fragment, &mut targets).unwrap();
    assert_eq!(tile.offsets, [(0, 0)]);
    assert_eq!(tile.samples, 1);
    background::end_of_tile(
        &mut users,
        slot,
        &fragment,
        &[linear],
        &tile,
        &mut Default::default(),
    )
    .unwrap();
    let bg = background::background(
        &mut users,
        slot,
        &fragment,
        &[linear],
        &tile,
        &mut Default::default(),
    )
    .unwrap();
    assert_eq!(bg.outputs, [0]);
    assert!(bg.textures.is_empty());
    // Halves 4 to 11 hold the colour.
    let colour: Vec<u8> = COLOUR.iter().flat_map(|c| c.to_le_bytes()).collect();
    assert_eq!(bg.uniforms[8..24], colour[..]);
    // The store of render target 0 checked against render target 1.
    let other = Target { index: 1, ..linear };
    let why = background::end_of_tile(
        &mut users,
        slot,
        &fragment,
        &[other],
        &tile,
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(why.starts_with("the end-of-tile program: "), "{why}");
    // And the tilebuffer of render target 1 alone: the program stores slot
    // 0, which names no target.
    let why = background::tilebuffer(&mut users, slot, &fragment, &mut [other]).unwrap_err();
    assert!(why.contains("names no stored render target"), "{why}");
}

/// Where the table and the uniforms of the generic end-of-tile program of
/// [`the_generic_end_of_tile_program_stores_both_targets_from_offsets_it_loads`]
/// are: free bytes of the USC page.
const GENERIC_TABLE_AT: u64 = USC_PAGE + 0x2800;
const GENERIC_UNIFORMS: u64 = USC_PAGE + 0x2840;

/// Card #2897, GPU YC7, stop G15b: the driver's render job of two targets,
/// RGBA8 linear and BGRA8 GPU-tiled, whose background program clears both
/// (two `st_tile`s of our own after the corpus's clear) and whose
/// end-of-tile program is the generic form of our own
/// (`tilebuffer_tests::generic_eot`): the offsets and slots loaded from a
/// table in guest memory in a loop over the targets, the texture slot in a
/// register. The model runs it as a program, takes the tilebuffer and the
/// targets from the stores it reaches, and on the software Vulkan both
/// targets arrive in guest RAM cleared, every pixel, no padding written.
#[test]
fn the_generic_end_of_tile_program_stores_both_targets_from_offsets_it_loads() {
    use super::tilebuffer_tests::{GENERIC_TABLE, generic_eot};
    use vmlab_hv_agx::isa::Op;
    let scene = render_scene(memfd_memory());
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(
        params + layout::fragment::BG_USC,
        (BG_WORDS - fuzzing::UVA) as u32 | 4,
    );
    scene.kwrite32(
        params + 0x348 + layout::fragment::EOT_USC,
        (EOT_WORDS - fuzzing::UVA) as u32 | 4,
    );
    // The corpus's clear of an RGBA8 target from the uniform colour, with
    // a second `st_tile` of the same registers at tile offset 4 (bit 30,
    // the third bit of the offset field 28:34 40:41) before its `stop`.
    let (clear, main, preamble) = corpus_program("r8g8b8a8_unorm", "clear");
    assert_eq!((main, preamble), (0, None));
    let mut bg = clear[..0x20].to_vec();
    let mut second = bg[0x18..0x20].to_vec();
    second[3] |= 0x40;
    bg.extend(second);
    bg.extend([0x88, 0x00]);
    let decoded = vmlab_hv_agx::program::decode_run(&bg, "main").unwrap();
    let tiles: Vec<(Op, Option<u64>)> = decoded
        .iter()
        .filter(|i| i.op == Op::StTile)
        .map(|i| (i.op, i.immediate("offset")))
        .collect();
    assert_eq!(tiles, [(Op::StTile, Some(0)), (Op::StTile, Some(4))]);
    write(&scene, BG_CODE, &bg);
    let colour: Vec<u8> = COLOUR.iter().flat_map(|c| c.to_le_bytes()).collect();
    write(&scene, CLEAR, &colour);
    write(
        &scene,
        BG_WORDS,
        &program_words(
            &[target::encode_uniform_word(4, 8, CLEAR)],
            BG_CODE,
            0,
            None,
        ),
    );
    // The generic end-of-tile program: halves 0 to 3 the table's address,
    // half 4 the count of targets.
    write(&scene, EOT_CODE, &generic_eot());
    let table: Vec<u8> = GENERIC_TABLE.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(&scene, GENERIC_TABLE_AT, &table);
    let mut uniforms = GENERIC_TABLE_AT.to_le_bytes().to_vec();
    uniforms.extend(2u16.to_le_bytes());
    write(&scene, GENERIC_UNIFORMS, &uniforms);
    write(
        &scene,
        EOT_WORDS,
        &program_words(
            &[
                target::encode_texture_word(0, 1, PBE0),
                target::encode_texture_word(1, 1, PBE1),
                target::encode_uniform_word(0, 5, GENERIC_UNIFORMS),
            ],
            EOT_CODE,
            0,
            None,
        ),
    );

    // The model's half, with no device: the tilebuffer from the stores
    // the run reaches, and the check of the end-of-tile program.
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let fragment = super::queue::Fragment {
        width: WIDTH,
        height: HEIGHT,
        usc_base: fuzzing::UVA,
        eot_usc: (EOT_WORDS - fuzzing::UVA) as u32 | 4,
        bg_usc: (BG_WORDS - fuzzing::UVA) as u32 | 4,
        zs: Default::default(),
        sampler_heap: 0,
        sampler_count: 0,
        multisamplectl: 0,
        oclqry_base: 0,
        tile_size: None,
        samples: 1,
    };
    let linear = Target {
        index: 0,
        format: Format::Rgba8Unorm,
        layout: Layout::Linear { stride: STRIDE },
        width: WIDTH,
        height: HEIGHT,
        address: LINEAR,
        view: target::View::PLAIN,
    };
    let tiled = Target {
        index: 1,
        format: Format::Bgra8Unorm,
        layout: Layout::GpuTiled,
        address: TILED,
        ..linear
    };
    let slot = fuzzing::VM_SLOT;
    let mut targets = [linear, tiled];
    let tile = background::tilebuffer(&mut users, slot, &fragment, &mut targets).unwrap();
    assert_eq!(tile.offsets, [(0, 0), (4, 1)]);
    background::end_of_tile(
        &mut users,
        slot,
        &fragment,
        &targets,
        &tile,
        &mut Default::default(),
    )
    .unwrap();
    // Checked against the targets swapped, the stores are not theirs.
    let swapped = [Target { index: 1, ..linear }, Target { index: 0, ..tiled }];
    let wrong = target::Tilebuffer {
        offsets: vec![(0, 1), (4, 0)],
        ..tile.clone()
    };
    let why = background::end_of_tile(
        &mut users,
        slot,
        &fragment,
        &swapped,
        &wrong,
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(
        why.contains("run as a program, it stores tile offset 0"),
        "{why}"
    );

    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let [r, g, b, a] = COLOUR.map(|c| (c * 255.0).round() as u8);
    for which in [0, 1] {
        check_targets_near(&scene, which, |bgra| {
            if bgra { [b, g, r, a] } else { [r, g, b, a] }
        });
    }
}

/// F3 of `GZ26b-REPORT.md`: the background program's clear or load of an
/// attachment that the end-of-tile program does not store writes a tile
/// offset that the job's map does not name. That write goes to a render
/// target number that no target has, which the host gives no attachment,
/// so it is discarded; a load of such an attachment samples an image of
/// no contents. This needs no device.
#[test]
fn a_clear_or_load_of_an_attachment_that_is_not_stored_is_discarded() {
    for op in ["clear", "load"] {
        let scene = guest_scene(PBE0, "r8g8b8a8_unorm", op);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        let fragment = super::queue::Fragment {
            width: WIDTH,
            height: HEIGHT,
            usc_base: fuzzing::UVA,
            eot_usc: (EOT_WORDS - fuzzing::UVA) as u32 | 4,
            bg_usc: (BG_WORDS - fuzzing::UVA) as u32 | 4,
            zs: Default::default(),
            sampler_heap: 0,
            sampler_count: 0,
            multisamplectl: 0,
            oclqry_base: 0,
            tile_size: None,
            samples: 1,
        };
        // Render target 1 is stored at offset 8; render target 0, which
        // the program clears or loads at offset 0, is not stored.
        let stored = Target {
            index: 1,
            format: Format::Rgba8Unorm,
            layout: Layout::Linear { stride: STRIDE },
            width: WIDTH,
            height: HEIGHT,
            address: LINEAR,
            view: target::View::PLAIN,
        };
        let tile = target::Tilebuffer {
            offsets: vec![(8, 1)],
            samples: 1,
            layered: false,
            dropped: Vec::new(),
        };
        let slot = fuzzing::VM_SLOT;
        let bg = background::background(
            &mut users,
            slot,
            &fragment,
            &[stored],
            &tile,
            &mut Default::default(),
        )
        .unwrap_or_else(|why| panic!("{op}: {why}"));
        assert_eq!(bg.outputs, [0], "{op}");
        assert_eq!(
            bg.discarded,
            [(0, vmlab_hv_agx::translate::Class::Float)],
            "{op}"
        );
        match op {
            "clear" => assert!(bg.textures.is_empty()),
            _ => assert_eq!(bg.textures.iter().map(|t| t.1).collect::<Vec<_>>(), [0]),
        }
        // With all eight numbers stored, none at offset 0, there is no
        // number to discard the write to.
        let all: Vec<Target> = (0..8).map(|index| Target { index, ..stored }).collect();
        let tile = target::Tilebuffer {
            offsets: (0..8).map(|rt| (4 + 4 * rt, rt)).collect(),
            samples: 1,
            layered: false,
            dropped: Vec::new(),
        };
        let why = background::background(
            &mut users,
            slot,
            &fragment,
            &all,
            &tile,
            &mut Default::default(),
        )
        .unwrap_err();
        assert!(why.contains("every render target number"), "{op}: {why}");
    }
}

/// S3 of GZ31h (GZ31u): the background program loads two attachments that
/// the job does not store, of different classes: an `r32_uint` one from
/// texture slot 0 into tile offset 0 and an `r8g8b8a8_unorm` one from
/// slot 2 into offset 4, as Mesa's `hk_build_bg_eot` builds it for a
/// render pass that loads both and stores neither. Each load samples an
/// image of no contents of the class its discarded write has, and the
/// program is not refused. This needs no device.
#[test]
fn loads_of_two_unstored_attachments_of_different_classes_are_discarded() {
    use vmlab_hv_agx::translate::Class;
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "load");
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    // Two of the corpus's load programs one after the other: the second's
    // `smpi` names ts2 (bits 32:37) and its `st_tile` offset 4 (bits
    // 28:34), then one `stop`.
    let code: Vec<u8> = [
        "72001004",
        "72021104",
        "7101400000e20100",
        "3800",
        "0901000210fc0003",
        "72001004",
        "72021104",
        "7101400002e20f00",
        "3800",
        "09010044f0fc0003",
        "8800",
        "08000800080008000800080008000800",
    ]
    .concat()
    .as_bytes()
    .chunks(2)
    .map(|h| u8::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap())
    .collect();
    write(BG_CODE, &code);
    let before = [
        target::encode_texture_word(0, 1, USC_PAGE + 0x700),
        target::encode_texture_word(2, 1, USC_PAGE + 0x700),
    ];
    write(BG_WORDS, &program_words(&before, BG_CODE, 0, None));
    let fragment = super::queue::Fragment {
        width: WIDTH,
        height: HEIGHT,
        usc_base: fuzzing::UVA,
        eot_usc: (EOT_WORDS - fuzzing::UVA) as u32 | 4,
        bg_usc: (BG_WORDS - fuzzing::UVA) as u32 | 4,
        zs: Default::default(),
        sampler_heap: 0,
        sampler_count: 0,
        multisamplectl: 0,
        oclqry_base: 0,
        tile_size: None,
        samples: 1,
    };
    // Render target 2 is the one stored, at offset 8.
    let stored = Target {
        index: 2,
        format: Format::Rgba8Unorm,
        layout: Layout::Linear { stride: STRIDE },
        width: WIDTH,
        height: HEIGHT,
        address: LINEAR,
        view: target::View::PLAIN,
    };
    let tile = target::Tilebuffer {
        offsets: vec![(8, 2)],
        samples: 1,
        layered: false,
        dropped: Vec::new(),
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let bg = background::background(
        &mut users,
        fuzzing::VM_SLOT,
        &fragment,
        &[stored],
        &tile,
        &mut Default::default(),
    )
    .unwrap_or_else(|why| panic!("{why}"));
    // Offset 0 goes to number 0 and offset 4 to number 1, the free ones;
    // each texture is bound to the number its slot names, of the class
    // its write has.
    assert_eq!(bg.discarded, [(0, Class::Uint), (1, Class::Float)]);
    let mut outputs = bg.outputs.clone();
    outputs.sort_unstable();
    assert_eq!(outputs, [0, 1]);
    let mut loaded: Vec<u32> = bg.textures.iter().map(|t| t.1).collect();
    loaded.sort_unstable();
    assert_eq!(loaded, [0, 1]);
}

/// Every pixel of target `which` of the scene is `pixel` (by whether the
/// target is BGRA) within one step of each channel, and no byte of padding
/// is written.
fn check_targets_near(scene: &Scene, which: usize, pixel: impl Fn(bool) -> [u8; 4]) {
    let image = if which == 0 {
        Target {
            index: 0,
            format: Format::Rgba8Unorm,
            layout: Layout::Linear { stride: STRIDE },
            width: WIDTH,
            height: HEIGHT,
            address: LINEAR,
            view: target::View::PLAIN,
        }
    } else {
        Target {
            index: 0,
            format: Format::Bgra8Unorm,
            layout: Layout::GpuTiled,
            width: WIDTH,
            height: HEIGHT,
            address: TILED,
            view: target::View::PLAIN,
        }
    };
    let bgra = which == 1;
    let bytes = read(scene, image.address, image.span());
    let mut pixels = std::collections::BTreeSet::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = image.offset(x, y);
            let want = pixel(bgra);
            for c in 0..4 {
                assert!(
                    bytes[at + c].abs_diff(want[c]) <= 1,
                    "{:?} at ({x}, {y}): {:?} for {want:?}",
                    image.layout,
                    &bytes[at..at + 4]
                );
            }
            pixels.extend(at..at + 4);
        }
    }
    for (at, byte) in bytes.iter().enumerate() {
        if !pixels.contains(&at) {
            assert_eq!(
                *byte, 0xee,
                "{:?}: padding at {at} was written",
                image.layout
            );
        }
    }
}

/// Write `bytes` at `va` of the scene's job pages, page by page (the pages
/// past the scene's map in reverse order).
fn write_pages(scene: &Scene, va: u64, bytes: &[u8]) {
    let mut done = 0;
    while done < bytes.len() {
        let at = va + done as u64;
        let take = ((uat::PAGE - (at & (uat::PAGE - 1))) as usize).min(bytes.len() - done);
        scene
            .memory
            .write_slice(&bytes[done..done + take], GuestAddress(more_phys(at)))
            .unwrap();
        done += take;
    }
}

/// The layered render target of GZ26b2b: RGBA8, GPU-tiled, 32 by 32, a 2D
/// array view of `layers` layers at `TILED`.
fn layered_target(layers: u32) -> Target {
    Target {
        index: 0,
        format: Format::Rgba8Unorm,
        layout: Layout::GpuTiled,
        width: 32,
        height: 32,
        address: TILED,
        view: target::View {
            layers,
            ..target::View::PLAIN
        },
    }
}

/// The scene of a layered render pass (GZ26b2b): render target 0 is
/// [`layered_target`] of `view` layers, the background program of `op` and
/// the end-of-tile program's store are Mesa's for a layered render pass
/// (`corpus.c --layered`) or, with `layered_programs` false, for one
/// layer, and the vertex job's tiling parameters give the render `render`
/// layers (`TA_RENDER_TARGET_MAX`).
fn layered_scene(op: &str, view: u32, render: u32, layered_programs: bool) -> Scene {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", op);
    let write = |va: u64, bytes: &[u8]| write_pages(&scene, va, bytes);
    write(PBE0, &target::encode_target_pbe(&layered_target(view)));
    if layered_programs {
        let (code, main, preamble) = layered_corpus_program("r8g8b8a8_unorm", op);
        write(BG_CODE, &code);
        let before = match op {
            "clear" => vec![target::encode_uniform_word(4, 8, CLEAR)],
            _ => vec![target::encode_texture_word(0, 1, USC_PAGE + 0x700)],
        };
        write(BG_WORDS, &program_words(&before, BG_CODE, main, preamble));
        let (code, main, preamble) = layered_corpus_program("r8g8b8a8_unorm", "store");
        write(EOT_CODE, &code);
        let pbe_word = target::encode_texture_word(0, 1, PBE0);
        write(
            EOT_WORDS,
            &program_words(&[pbe_word], EOT_CODE, main, preamble),
        );
    }
    let ta = if render > 1 {
        0xe000 | (render - 1)
    } else {
        0x8000
    };
    scene.kwrite32(
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::TA_RENDER_TARGET_MAX,
        ta,
    );
    scene
}

/// A pixel of layer `z` of the layered load's pattern.
fn layer_pattern(x: u32, y: u32, z: u32) -> [u8; 4] {
    [x as u8 * 7, y as u8 ^ 0x33, 0x40 * z as u8 + 1, 0x81]
}

/// The pixels of every layer of [`layered_target`] in the scene, layer
/// after layer, and the bytes of its span.
fn layered_pixels(scene: &Scene, image: &Target) -> (Vec<[u8; 4]>, Vec<u8>) {
    let span = read(scene, image.address, image.span());
    let mut packed = vec![0u8; image.packed_size()];
    image.load(&span, &mut packed);
    let pixels = packed.chunks(4).map(|p| p.try_into().unwrap()).collect();
    (pixels, span)
}

/// GZ26b2b on the host: Mesa's background program of a layered render pass
/// runs once for each layer of the render (the instance's `Layer`), and the
/// host image of the view's layers is uploaded and read back layer after
/// layer. A clear of a render of three layers clears every layer of the
/// view; a render of two layers into a view of three clears the two and
/// writes the third back as it was; a load of the layer of the tile
/// (`threadgroup_in_grid_z`, a 2D array texture) keeps every pixel of
/// every layer.
#[test]
fn a_layered_render_pass_clears_and_loads_every_layer_of_its_view() {
    let [r, g, b, a] = COLOUR.map(|c| (c * 255.0).round() as u8);
    for (view, render) in [(3u32, 3u32), (3, 2)] {
        let scene = layered_scene("clear", view, render, true);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(
            notes.is_empty(),
            "{view} layers, {render} rendered: {notes:?}"
        );
        let image = layered_target(view);
        let (pixels, _) = layered_pixels(&scene, &image);
        let per_layer = (image.width * image.height) as usize;
        for (n, got) in pixels.iter().enumerate() {
            let z = (n / per_layer) as u32;
            if z < render {
                for (c, want) in [r, g, b, a].iter().enumerate() {
                    assert!(
                        got[c].abs_diff(*want) <= 1,
                        "{render} of {view}: layer {z}, pixel {}: {got:?}",
                        n % per_layer
                    );
                }
            } else {
                assert_eq!(*got, [0xee; 4], "{render} of {view}: layer {z} was written");
            }
        }
    }
    // The load: each layer its own pattern, which comes back unchanged.
    let scene = layered_scene("load", 3, 3, true);
    let image = layered_target(3);
    let mut span = read(&scene, image.address, image.span());
    let mut packed = Vec::with_capacity(image.packed_size());
    for z in 0..3 {
        for y in 0..image.height {
            for x in 0..image.width {
                packed.extend(layer_pattern(x, y, z));
            }
        }
    }
    image.store(&packed, &mut span);
    write_pages(&scene, image.address, &span);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let (pixels, after) = layered_pixels(&scene, &image);
    assert_eq!(pixels.concat(), packed, "every layer kept every pixel");
    assert_eq!(after, span, "no byte of the span changed");
}

/// GZ26b2b: what a layered render pass refuses by name, before the device
/// opens: a render of more layers than its view holds, a render of layers
/// whose end-of-tile program stores one layer, and a view of layers whose
/// store is of one layer. Nothing is written.
#[test]
fn a_layered_render_pass_past_its_views_or_programs_is_refused_by_name() {
    for (view, render, layered, want) in [
        (
            3u32,
            4u32,
            true,
            "a render of 4 layers into a render target view of 3",
        ),
        (
            1,
            3,
            false,
            "a render of 3 layers whose end-of-tile program stores one layer",
        ),
        (
            3,
            3,
            false,
            "a view of 3 layer(s) stored with the dimension 2d",
        ),
    ] {
        let scene = layered_scene("clear", view, render, layered);
        let image = layered_target(view);
        let before = read(&scene, image.address, image.span());
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        let notes = run_job_to(&scene, &mut renderer, false);
        assert!(
            notes.iter().any(|n| n.contains(want)),
            "{view} {render} {layered}: {notes:?}"
        );
        assert_eq!(read(&scene, image.address, image.span()), before);
    }
}

/// The multisampled render target of GZ26b2c: RGBA8, GPU-tiled, 32 by
/// 32, one layer of `samples` samples at `TILED`.
fn ms_target(samples: u32) -> Target {
    Target {
        view: target::View {
            samples,
            ..target::View::PLAIN
        },
        ..layered_target(1)
    }
}

/// The scene of a multisampled render pass (GZ26b2c): render target 0 is
/// [`ms_target`] of `samples` samples, the background program of `op` and
/// the end-of-tile program's store are Mesa's for `samples` samples, or,
/// with `load_samples`, the load is Mesa's of that many samples.
fn ms_scene(op: &str, samples: u32, load_samples: u32) -> Scene {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", op);
    ms_programs(&scene, op, samples, load_samples);
    scene
}

/// What makes `scene` the multisampled render pass of [`ms_scene`]: render
/// target 0 and the background and end-of-tile programs.
fn ms_programs(scene: &Scene, op: &str, samples: u32, load_samples: u32) {
    let write = |va: u64, bytes: &[u8]| write_pages(scene, va, bytes);
    write(PBE0, &target::encode_target_pbe(&ms_target(samples)));
    let (code, main, preamble) = ms_corpus_program("r8g8b8a8_unorm", op, load_samples);
    write(BG_CODE, &code);
    let before = match op {
        "clear" => vec![target::encode_uniform_word(4, 8, CLEAR)],
        _ => vec![target::encode_texture_word(0, 1, USC_PAGE + 0x700)],
    };
    write(BG_WORDS, &program_words(&before, BG_CODE, main, preamble));
    let (code, main, preamble) = ms_corpus_program("r8g8b8a8_unorm", "store", samples);
    write(EOT_CODE, &code);
    let pbe_word = target::encode_texture_word(0, 1, PBE0);
    write(
        EOT_WORDS,
        &program_words(&[pbe_word], EOT_CODE, main, preamble),
    );
}

/// Sample `s` of pixel (`x`, `y`) of the multisampled load's pattern: no
/// two samples of a pixel alike.
fn sample_pattern(x: u32, y: u32, s: u32) -> [u8; 4] {
    [
        x as u8 * 7 + s as u8,
        y as u8 ^ 0x33,
        0x40 * s as u8 + 1,
        0x81 ^ (x * y) as u8,
    ]
}

/// Run `scene` on a device, or `None` with no device, or when the device
/// does not render `samples` samples (lavapipe has 1 and 4).
fn run_ms(scene: &Scene, samples: u32) -> Option<Vec<String>> {
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer)?;
    let (notes, _) = run_kicks(scene, &mut renderer, None);
    if notes
        .iter()
        .any(|n| n.contains(&format!("a render pass of {samples} samples, which")))
    {
        println!("SKIP: {notes:?}");
        return None;
    }
    Some(notes)
}

/// GZ26b2c on the host: a multisampled attachment is a host image of its
/// samples, uploaded from guest RAM and read back to it sample by sample
/// through the one-sample image of its packed form. Mesa's background
/// program of a clear of 2 and of 4 samples writes every sample of every
/// pixel; its load of a multisampled target fetches each pixel's samples
/// from a multisampled copy and writes each back into its own sample, so a
/// pattern of distinct samples comes back unchanged, byte for byte.
#[test]
fn a_multisampled_render_pass_clears_and_loads_every_sample() {
    let [r, g, b, a] = COLOUR.map(|c| (c * 255.0).round() as u8);
    for samples in [2u32, 4] {
        let scene = ms_scene("clear", samples, samples);
        let Some(notes) = run_ms(&scene, samples) else {
            continue;
        };
        assert!(notes.is_empty(), "x{samples}: {notes:?}");
        let image = ms_target(samples);
        let (pixels, _) = layered_pixels(&scene, &image);
        assert_eq!(pixels.len(), (32 * 32 * samples) as usize);
        for (n, got) in pixels.iter().enumerate() {
            for (c, want) in [r, g, b, a].iter().enumerate() {
                assert!(
                    got[c].abs_diff(*want) <= 1,
                    "x{samples}: sample {} of pixel {}: {got:?}",
                    n as u32 % samples,
                    n as u32 / samples
                );
            }
        }
        let scene = ms_scene("load", samples, samples);
        let mut span = read(&scene, image.address, image.span());
        let mut packed = Vec::with_capacity(image.packed_size());
        for y in 0..image.height {
            for x in 0..image.width {
                for s in 0..samples {
                    packed.extend(sample_pattern(x, y, s));
                }
            }
        }
        image.store(&packed, &mut span);
        write_pages(&scene, image.address, &span);
        let Some(notes) = run_ms(&scene, samples) else {
            continue;
        };
        assert!(notes.is_empty(), "x{samples}: {notes:?}");
        let (pixels, after) = layered_pixels(&scene, &image);
        assert_eq!(pixels.concat(), packed, "x{samples}: every sample kept");
        assert_eq!(after, span, "x{samples}: no byte of the span changed");
    }
}

/// The scene of one triangle in a render pass of 4 samples (G445): render
/// target 0 is [`ms_target`] of `samples` samples, and the end-of-tile
/// program is Mesa's store of as many. With 1 the target takes the resolve.
fn resolve_scene(samples: u32) -> Scene {
    let triangle = [[-1.0, -1.0], [-0.3, -1.0], [-1.0, 0.2]];
    let scene = triangle_scene(&triangle, false, [0, 0, 32, 32]);
    ms_programs(&scene, "clear", samples, 4);
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(params + layout::fragment::WIDTH, 32);
    scene.kwrite32(params + layout::fragment::HEIGHT, 32);
    // The log2 of the samples, as the kernel driver writes them.
    scene.kwrite32(params + layout::fragment::UTILE_CONFIG, 2);
    scene.kwrite64(
        params + layout::fragment::PPP_MULTISAMPLECTL,
        target::default_sample_locations(4).unwrap(),
    );
    scene
}

/// G445 (card #3028) on the host: a render pass of 4 samples stored into an
/// image of one sample leaves there the mean of each pixel's samples. The
/// same draw into a target of 4 samples gives the samples, and pixels on the
/// triangle's edge have samples of both colours.
#[test]
fn a_pass_of_several_samples_is_resolved_into_a_target_of_one() {
    let (all, one) = (resolve_scene(4), resolve_scene(1));
    let (Some(notes), Some(resolved)) = (run_ms(&all, 4), run_ms(&one, 4)) else {
        return;
    };
    assert!(notes.is_empty(), "{notes:?}");
    assert!(resolved.is_empty(), "{resolved:?}");
    let (samples, _) = layered_pixels(&all, &ms_target(4));
    let (pixels, _) = layered_pixels(&one, &ms_target(1));
    assert_eq!(samples.len(), 4 * pixels.len());
    let mut edges = 0;
    for (n, (four, got)) in samples.as_chunks::<4>().0.iter().zip(&pixels).enumerate() {
        edges += u32::from(four.iter().any(|s| s != &four[0]));
        for c in 0..4 {
            let sum: u32 = four.iter().map(|s| u32::from(s[c])).sum();
            assert_eq!(
                u32::from(got[c]),
                (sum + 2) / 4,
                "pixel {n}: {four:?} {got:?}"
            );
        }
    }
    assert!(edges > 4, "{edges} pixels on the edge");
}

/// G445 on the host: a render pass smaller than its resolve target changes
/// only the pixels it covers. The others keep the bytes that guest memory
/// held, and the covered ones are those of the full pass.
#[test]
fn a_resolve_keeps_the_pixels_outside_the_render_pass() {
    let (full, part) = (resolve_scene(1), resolve_scene(1));
    let (width, height) = (20u32, 12u32);
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    part.kwrite32(params + layout::fragment::WIDTH, width);
    part.kwrite32(params + layout::fragment::HEIGHT, height);
    let image = ms_target(1);
    let mut span = read(&part, image.address, image.span());
    let held: Vec<u8> = (0..image.height)
        .flat_map(|y| (0..image.width).flat_map(move |x| sample_pattern(x, y, 0)))
        .collect();
    image.store(&held, &mut span);
    write_pages(&part, image.address, &span);
    let (Some(a), Some(b)) = (run_ms(&full, 4), run_ms(&part, 4)) else {
        return;
    };
    assert!(a.is_empty() && b.is_empty(), "{a:?} {b:?}");
    let (whole, _) = layered_pixels(&full, &image);
    let (pixels, _) = layered_pixels(&part, &image);
    for (n, got) in pixels.iter().enumerate() {
        let (x, y) = (n as u32 % image.width, n as u32 / image.width);
        if x < width && y < height {
            assert_eq!(got, &whole[n], "pixel {x},{y} inside the pass");
        } else {
            assert_eq!(got, &held[n * 4..n * 4 + 4], "pixel {x},{y} outside it");
        }
    }
}

/// The layered multisampled render target of GZ26b2d: [`layered_target`]
/// of 3 layers, of `samples` samples.
fn layered_ms_target(samples: u32) -> Target {
    let mut t = layered_target(3);
    t.view.samples = samples;
    t
}

/// The scene of a layered multisampled render pass (GZ26b2d): render
/// target 0 is [`layered_ms_target`], rendered in its 3 layers, and the
/// background program of `op` and the end-of-tile program's store are
/// Mesa's for a layered render pass of `samples` samples.
fn layered_ms_scene(op: &str, samples: u32) -> Scene {
    let scene = layered_scene(op, 3, 3, false);
    let write = |va: u64, bytes: &[u8]| write_pages(&scene, va, bytes);
    write(
        PBE0,
        &target::encode_target_pbe(&layered_ms_target(samples)),
    );
    let (code, main, preamble) = layered_ms_corpus_program("r8g8b8a8_unorm", op, samples);
    write(BG_CODE, &code);
    let before = match op {
        "clear" => vec![target::encode_uniform_word(4, 8, CLEAR)],
        _ => vec![target::encode_texture_word(0, 1, USC_PAGE + 0x700)],
    };
    write(BG_WORDS, &program_words(&before, BG_CODE, main, preamble));
    let (code, main, preamble) = layered_ms_corpus_program("r8g8b8a8_unorm", "store", samples);
    write(EOT_CODE, &code);
    let pbe_word = target::encode_texture_word(0, 1, PBE0);
    write(
        EOT_WORDS,
        &program_words(&[pbe_word], EOT_CODE, main, preamble),
    );
    scene
}

/// GZ26b2d on the host: a layered multisampled target is uploaded and read
/// back layer by layer and sample by sample, through a view of each layer
/// of the host image of its samples and of the one-sample image of its
/// packed form. Mesa's clear of a layered render pass of 2 and of 4 samples
/// writes every sample of every pixel of every layer; its load fetches each
/// sample of the layer of the tile, so a pattern of distinct samples and
/// layers comes back unchanged, byte for byte.
#[test]
fn a_layered_multisampled_render_pass_clears_and_loads_every_sample_of_every_layer() {
    let [r, g, b, a] = COLOUR.map(|c| (c * 255.0).round() as u8);
    for samples in [2u32, 4] {
        let image = layered_ms_target(samples);
        let scene = layered_ms_scene("clear", samples);
        let Some(notes) = run_ms(&scene, samples) else {
            continue;
        };
        assert!(notes.is_empty(), "x{samples}: {notes:?}");
        let (pixels, _) = layered_pixels(&scene, &image);
        assert_eq!(pixels.len(), (32 * 32 * 3 * samples) as usize);
        for (n, got) in pixels.iter().enumerate() {
            for (c, want) in [r, g, b, a].iter().enumerate() {
                assert!(
                    got[c].abs_diff(*want) <= 1,
                    "x{samples}: sample {} of pixel {} of the layers: {got:?}",
                    n as u32 % samples,
                    n as u32 / samples
                );
            }
        }
        let scene = layered_ms_scene("load", samples);
        let mut span = read(&scene, image.address, image.span());
        let mut packed = Vec::with_capacity(image.packed_size());
        for z in 0..3 {
            for y in 0..image.height {
                for x in 0..image.width {
                    for s in 0..samples {
                        let mut p = sample_pattern(x, y, s);
                        p[3] = layer_pattern(x, y, z)[2];
                        packed.extend(p);
                    }
                }
            }
        }
        image.store(&packed, &mut span);
        write_pages(&scene, image.address, &span);
        let Some(notes) = run_ms(&scene, samples) else {
            continue;
        };
        assert!(notes.is_empty(), "x{samples}: {notes:?}");
        let (pixels, after) = layered_pixels(&scene, &image);
        assert_eq!(
            pixels.concat(),
            packed,
            "x{samples}: every sample of every layer kept"
        );
        assert_eq!(after, span, "x{samples}: no byte of the span changed");
    }
}

/// GZ26b2c: a load of one sample in a render pass of 4 is refused by name
/// before the device opens, as the host binds a multisampled copy exactly
/// when the render pass is multisampled. Nothing is written.
#[test]
fn a_load_of_one_sample_in_a_multisampled_render_pass_is_refused_by_name() {
    let scene = ms_scene("load", 4, 1);
    let image = ms_target(4);
    let before = read(&scene, image.address, image.span());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("is not multisampled in a render pass of 4 sample(s)")),
        "{notes:?}"
    );
    assert_eq!(read(&scene, image.address, image.span()), before);
}

/// GR8: a guest can make each job's background program differ, so the
/// cache of translated pipelines has a limit. Jobs whose clears load a
/// different immediate (`ldimm r0, n` in place of `mov r0, u2`) each add a
/// program; past [`vulkan::MAX_GUEST_PIPELINES`] the cache is dropped and
/// starts again, and every job still clears.
#[test]
fn the_cache_of_translated_programs_has_a_limit() {
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    let job = Job {
        pipe: pipe::FRAGMENT,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream: 0,
        usc_base: 0,
        attachments: Vec::new(),
        fragment: Some(super::queue::Fragment {
            width: WIDTH,
            height: HEIGHT,
            usc_base: fuzzing::UVA,
            eot_usc: (EOT_WORDS - fuzzing::UVA) as u32 | 4,
            bg_usc: (BG_WORDS - fuzzing::UVA) as u32 | 4,
            zs: Default::default(),
            sampler_heap: 0,
            sampler_count: 0,
            multisamplectl: 0,
            oclqry_base: 0,
            tile_size: None,
            samples: 1,
        }),
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut most = 0;
    for n in 0..vulkan::MAX_GUEST_PIPELINES as u32 + 6 {
        let mut ldimm = vec![0x62, 0x01];
        ldimm.extend_from_slice(&(0x3f80_0000u32 ^ n).to_le_bytes());
        scene
            .memory
            .write_slice(&ldimm, GuestAddress(more_phys(BG_CODE)))
            .unwrap();
        renderer
            .run(&job, &mut users)
            .unwrap_or_else(|e| panic!("job {n}: {e}"));
        let cached = renderer.cached_programs().unwrap();
        assert!(cached <= vulkan::MAX_GUEST_PIPELINES, "job {n}: {cached}");
        most = most.max(cached);
    }
    assert_eq!(most, vulkan::MAX_GUEST_PIPELINES);
    // The last job's red channel is the float of its immediate, near 1.0.
    let pixel = read(&scene, LINEAR, 4);
    assert!(pixel[0] >= 0xfe, "{pixel:?}");
}

// ---------------------------------------------------------------------
// GZ7c: the draws of the vertex job's stream in the render pass.

/// Where the triangle scene's stream, records, programs and buffers are, in
/// the job's USC page past the clear's.
const STREAM: u64 = USC_PAGE + 0x1000;
const RECORDS: u64 = USC_PAGE + 0x1400;
const VS_WORDS: u64 = USC_PAGE + 0x1800;
pub(super) const FS_WORDS: u64 = USC_PAGE + 0x1880;
const VS_CODE: u64 = USC_PAGE + 0x1900;
pub(super) const FS_CODE: u64 = USC_PAGE + 0x1a00;
const VS_UNIFORMS: u64 = USC_PAGE + 0x1c00;
pub(super) const FS_UNIFORMS: u64 = USC_PAGE + 0x1d00;
const VERTICES: u64 = USC_PAGE + 0x2000;
const SCISSORS: u64 = USC_PAGE + 0x2100;
/// The triangle's colour, the uniform colour of the fragment shader.
const TRI_COLOUR: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// A shader of the corpus of the triangle (`vmlab-hv-agx/tests/corpus/
/// tri.jsonl`), by name: its code and the corpus line.
fn tri_program(name: &str) -> (Vec<u8>, serde_json::Value) {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/tri.jsonl"
    ));
    for line in text.lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        if p["name"] == name {
            assert_eq!(p["has_preamble"], false, "{name}");
            let code = p["code"].as_str().unwrap();
            let code = (0..code.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap())
                .collect();
            return (code, p);
        }
    }
    panic!("no {name} in the triangle corpus");
}

/// The clear scene of an RGBA8 linear target with a vertex job whose stream
/// draws `vertices` (clip-space x and y, two floats each) as triangles, in
/// draws of three from vertex 0, with Mesa's shaders of the corpus (the
/// position of two floats, the uniform colour), back faces culled when
/// `cull_back`, GL's counter-clockwise the front as Mesa writes it for an
/// FBO, and the scissor `scissor`
/// (min x, min y, max x, max y).
pub(super) fn triangle_scene(vertices: &[[f32; 2]], cull_back: bool, scissor: [u64; 4]) -> Scene {
    triangle_scene_drawn(vertices, cull_back, scissor, false)
}

/// The triangle scene, its triangles in one draw of every vertex when
/// `one_draw` holds, else in a draw each (#1908).
fn triangle_scene_drawn(
    vertices: &[[f32; 2]],
    cull_back: bool,
    scissor: [u64; 4],
    one_draw: bool,
) -> Scene {
    triangle_scene_with(vertices, cull_back, scissor, one_draw, None, None, None)
}

/// The triangle scene's vertices drawn as points of `size` pixels, in one
/// draw of points (N3 of GZ33o, #2254).
fn points_scene(vertices: &[[f32; 2]], size: f32) -> Scene {
    triangle_scene_with(
        vertices,
        false,
        [0, 0, WIDTH.into(), HEIGHT.into()],
        true,
        Some(size),
        None,
        None,
    )
}

/// GZ34a: the triangle scene's vertices as one draw of Bresenham lines
/// (the `Cull` word's `Primitive MSAA`, as Mesa's Vulkan driver writes a
/// pipeline of `VK_LINE_RASTERIZATION_MODE_BRESENHAM`), each pair a line,
/// with the front `Fragment face` word's `Line width` `width`.
fn lines_scene(vertices: &[[f32; 2]], width: u64) -> Scene {
    triangle_scene_with(
        vertices,
        false,
        [0, 0, WIDTH.into(), HEIGHT.into()],
        true,
        None,
        Some(width),
        None,
    )
}

/// G44 and G61 (card #2943): the triangle scene's vertices as one draw of
/// primitive 13 of `count` vertices, both faces of the object type
/// `object`, back faces culled when `cull_back`.
fn rectangles_scene(vertices: &[[f32; 2]], cull_back: bool, object: u64, count: u64) -> Scene {
    triangle_scene_with(
        vertices,
        cull_back,
        [0, 0, WIDTH.into(), HEIGHT.into()],
        true,
        None,
        None,
        Some((object, count)),
    )
}

/// The triangle scene, its triangles in one draw when `one_draw` holds,
/// and with `points` one draw of points of that size instead.
fn triangle_scene_with(
    vertices: &[[f32; 2]],
    cull_back: bool,
    scissor: [u64; 4],
    one_draw: bool,
    points: Option<f32>,
    lines: Option<u64>,
    rects: Option<(u64, u64)>,
) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let rel = |va: u64| va - fuzzing::UVA;
    // The vertex shader: its code, and its uniforms as Mesa's GL driver
    // lays them out (GZ7b F5, F9): the vertex buffer at halves 0 to 3, the
    // clamp of the vertex number at 4, the clip control coefficient and the
    // point size.
    let (code, p) = tri_program("pos2");
    write(VS_CODE, &code);
    let mut halves = [0u16; 32];
    let mut put32 = |half: u64, v: u32| {
        halves[half as usize] = v as u16;
        halves[half as usize + 1] = (v >> 16) as u16;
    };
    put32(p["vbo_base"].as_u64().unwrap(), VERTICES as u32);
    put32(p["vbo_base"].as_u64().unwrap() + 2, (VERTICES >> 32) as u32);
    put32(
        p["vbo_base"].as_u64().unwrap() + 4,
        vertices.len() as u32 - 1,
    );
    put32(p["clip_z"].as_u64().unwrap(), 0.0f32.to_bits());
    put32(
        p["point_size"].as_u64().unwrap(),
        points.unwrap_or(1.0).to_bits(),
    );
    let bytes: Vec<u8> = halves.iter().flat_map(|h| h.to_le_bytes()).collect();
    write(VS_UNIFORMS, &bytes);
    write(
        VS_WORDS,
        &program_words(
            &[target::encode_uniform_word(0, 32, VS_UNIFORMS)],
            VS_CODE,
            0,
            None,
        ),
    );
    let floats: Vec<u8> = vertices
        .iter()
        .flatten()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    write(VERTICES, &floats);
    // The fragment shader: the uniform colour into the tile.
    let (code, p) = tri_program("uniform");
    write(FS_CODE, &code);
    let colour: Vec<u8> = TRI_COLOUR.iter().flat_map(|c| c.to_le_bytes()).collect();
    write(FS_UNIFORMS, &colour);
    let start = p["colour"].as_u64().unwrap() as u32;
    write(
        FS_WORDS,
        &program_words(
            &[target::encode_uniform_word(start, 8, FS_UNIFORMS)],
            FS_CODE,
            0,
            None,
        ),
    );
    // The scissor array of the fragment job.
    let [min_x, min_y, max_x, max_y] = scissor;
    write(
        SCISSORS,
        &pack(
            "Scissor",
            &[
                ("Min X", min_x),
                ("Min Y", min_y),
                ("Max X", max_x),
                ("Max Y", max_y),
                ("Max Z", 1.0f32.to_bits().into()),
            ],
        ),
    );
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::SCISSOR_BASE, SCISSORS);
    // One PPP record of the state of the draw: the fragment control and
    // faces of no depth test, the viewport of the framebuffer, the cull
    // word and the fragment shader.
    let f = |v: f32| u64::from(v.to_bits());
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    // The second word of a face, of a draw of rectangles only.
    let face2 = rects.map_or(Vec::new(), |(object, _)| {
        pack("Fragment face 2", &[("Object type", object)])
    });
    let record = [
        header(&[
            ("Fragment control", 1),
            ("Fragment front face", 1),
            ("Fragment front face 2", u64::from(rects.is_some())),
            ("Fragment back face", 1),
            ("Fragment back face 2", u64::from(rects.is_some())),
            ("Depth bias/scissor", 1),
            ("Viewport", 1),
            ("Viewport count", 1),
            ("Cull", 1),
            ("Fragment shader", 1),
        ]),
        pack("Fragment control", &[("Scissor enable", 1)]),
        pack(
            "Fragment face",
            &[
                ("Depth function", 7),
                ("Disable depth write", 1),
                ("Line width", lines.unwrap_or(15)),
            ],
        ),
        face2.clone(),
        pack(
            "Fragment face",
            &[("Depth function", 7), ("Disable depth write", 1)],
        ),
        face2,
        pack("Depth bias/Scissor", &[("Scissor", 0)]),
        pack("Viewport control", &[]),
        pack(
            "Viewport",
            &[
                ("Translate X", f(w / 2.0)),
                ("Scale X", f(w / 2.0)),
                ("Translate Y", f(h / 2.0)),
                ("Scale Y", f(h / 2.0)),
                ("Translate Z", f(0.5)),
                ("Scale Z", f(0.5)),
            ],
        ),
        pack(
            "Cull",
            &[
                // Mesa's state tracker flips GL's counter-clockwise for an
                // FBO (`st_atom_rasterizer.c`): the front face is clockwise
                // in gallium's terms.
                ("Front face CCW", 0),
                ("Cull back", u64::from(cull_back)),
                ("Flat shading vertex", 3),
                ("Primitive MSAA", u64::from(lines.is_some())),
            ],
        ),
        pack("Fragment Shader Word 0", &[("Uniform register count", 64)]),
        pack("Fragment Shader Word 1", &[("Pipeline", rel(FS_WORDS))]),
        pack("Fragment Shader Word 2", &[]),
        pack("Fragment Shader Word 3", &[]),
    ]
    .concat();
    write(RECORDS, &record);
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(rel(VS_WORDS), 5)
        .ppp((RECORDS, record.len() as u64 / 4));
    if let Some((_, count)) = rects {
        s.draw(13, count, 0);
    } else if points.is_some() {
        s.draw(0, vertices.len() as u64, 0);
    } else if lines.is_some() {
        s.draw(1, vertices.len() as u64 / 2 * 2, 0);
    } else if one_draw {
        s.draw(6, vertices.len() as u64 / 3 * 3, 0);
    } else {
        for n in 0..vertices.len() as u64 / 3 {
            s.draw(6, 3, 3 * n);
        }
    }
    s.terminate();
    write(STREAM, &s.words);
    scene.kwrite64(
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::VDM_CTRL_STREAM_BASE,
        STREAM,
    );
    scene
}

/// Pixel (`x`, `y`) of the scene's linear target.
fn pixel_at(scene: &Scene, x: u32, y: u32) -> [u8; 4] {
    let bytes = read(scene, LINEAR + u64::from(y * STRIDE + 4 * x), 4);
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

fn near(got: [u8; 4], want: [f32; 4]) -> bool {
    got.iter()
        .zip(want)
        .all(|(g, w)| g.abs_diff((w * 255.0).round() as u8) <= 1)
}

/// The seam of GZ7c on the host: the vertex job's stream draws one
/// triangle, with Mesa's vertex shader reading its positions from guest
/// memory through the address table and Mesa's fragment shader writing the
/// uniform colour, between the clear and the store. Inside the triangle the
/// pixels are its colour, outside they are the clear colour, at points away
/// from the edges (GX5). A second triangle of the other winding is culled
/// as a back face, and the time of the job by part is printed (GU3).
#[test]
fn a_triangle_of_the_vertex_jobs_stream_is_drawn_between_the_clear_and_the_store() {
    // Left: counter-clockwise in GL's clip space, the front. Right: the
    // same shape clockwise, a back face.
    let vertices = [
        [-0.9, -0.8],
        [-0.1, -0.8],
        [-0.5, 0.8],
        [0.1, -0.8],
        [0.5, 0.8],
        [0.9, -0.8],
    ];
    let scene = triangle_scene(&vertices, true, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let timing = renderer.timing().unwrap();
    assert_eq!(timing.draws, 2);
    eprintln!(
        "GU3: {} draws, walk and translation {} us, conversion {} us, render pass and write-back {} us, of it the write-back {} us",
        timing.draws,
        timing.translate_ns / 1000,
        timing.convert_ns / 1000,
        timing.render_ns / 1000,
        timing.write_back_ns / 1000
    );
    assert!(timing.write_back_ns <= timing.render_ns, "{timing:?}");
    // Clip (x, y) to the pixel: row y counts from the start of memory, as
    // the viewport's translate and scale give it.
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let inside = [
        at(-0.5, -0.3),
        at(-0.5, 0.2),
        at(-0.7, -0.6),
        at(-0.3, -0.6),
    ];
    let culled = [at(0.5, -0.3), at(0.5, 0.2)];
    let outside = [
        at(-0.95, 0.9),
        at(0.0, 0.0),
        at(-0.5, -0.95),
        at(0.95, -0.95),
        at(-0.8, 0.6),
    ];
    for (x, y) in inside {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, TRI_COLOUR), "inside at ({x}, {y}): {got:?}");
    }
    for (x, y) in outside.into_iter().chain(culled) {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, COLOUR), "outside at ({x}, {y}): {got:?}");
    }
    // Without culling the second triangle is drawn too.
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    for (x, y) in culled {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, TRI_COLOUR), "not culled at ({x}, {y}): {got:?}");
    }
    assert_eq!(renderer.cached_draws(), Some(1));
}

/// G44 and G61 (card #2943, GPU YC18), mark TR: primitive 13 with the
/// object type 7 is a list of rectangles of three corners each. The first
/// vertex joins the two sides, and the fourth corner is across from it.
/// Every pixel of the target is read back: inside a rectangle the colour of
/// the draw, outside the clear colour. The rectangles are our own: one in
/// the order of corners that the count of card #2943 gave (the joint, along
/// x, along y), one that takes its corners the other way round and is
/// culled as a back face, on whole pixels.
#[test]
fn a_draw_of_rectangles_fills_the_box_of_each_three_corners() {
    // A corner in pixels, as clip space.
    let at = |x: u32, y: u32| {
        [
            x as f32 / WIDTH as f32 * 2.0 - 1.0,
            y as f32 / HEIGHT as f32 * 2.0 - 1.0,
        ]
    };
    let first = [4, 3, WIDTH / 2 - 5, HEIGHT - 7];
    let second = [WIDTH / 2 + 3, 8, WIDTH - 2, HEIGHT / 2];
    let [x0, y0, x1, y1] = first;
    let [u0, v0, u1, v1] = second;
    let vertices = [
        at(x0, y0),
        at(x1, y0),
        at(x0, y1),
        at(u0, v0),
        at(u0, v1),
        at(u1, v0),
    ];
    let within =
        |[x0, y0, x1, y1]: [u32; 4], x: u32, y: u32| (x0..x1).contains(&x) && (y0..y1).contains(&y);
    let mut renderer = None;
    for cull in [false, true] {
        let scene = rectangles_scene(&vertices, cull, 7, 6);
        let mut r = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut r).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut r);
        assert!(notes.is_empty(), "{notes:?}");
        let mut filled = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let inside = within(first, x, y) || (!cull && within(second, x, y));
                let want = if inside { TRI_COLOUR } else { COLOUR };
                let got = pixel_at(&scene, x, y);
                assert!(near(got, want), "cull {cull} at ({x}, {y}): {got:?}");
                filled += u32::from(inside);
            }
        }
        assert!(filled > 0);
        renderer = Some(r);
    }
    drop(renderer);
}

/// The PPP record `old` with the second word of each face, of the object
/// type 7, behind the face: the header, the fragment control and the two
/// faces are its first four words. The header's bits 3 and 6 name the
/// second words.
fn rectangle_record(old: &[u8]) -> Vec<u8> {
    let face2 = super::vdm_tests::pack("Fragment face 2", &[("Object type", 7)]);
    let mut record = old[..12].to_vec();
    record[0] |= 1 << 3 | 1 << 6;
    record.extend(&face2);
    record.extend(&old[12..16]);
    record.extend(&face2);
    record.extend(&old[16..]);
    record
}

/// G61 (card #2943), mark TR: a draw of rectangles whose vertex shader
/// writes the layer and viewport word draws in the viewport that the word
/// names, with that viewport's scissor, all four corners.
#[test]
fn a_rectangle_lands_in_the_viewport_its_vertex_shader_names() {
    use super::vdm_tests::Stream;
    for (word, right) in [(0, false), (0x0001_0000, true)] {
        let scene = two_viewport_scene(Some(word));
        let write = |va: u64, bytes: &[u8]| {
            scene
                .memory
                .write_slice(bytes, GuestAddress(more_phys(va)))
                .unwrap();
        };
        // No edge of the rectangle is on a pixel's centre.
        let corners: Vec<u8> = [-0.48f32, -0.48, 0.48, -0.48, -0.48, 0.48]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        write(VERTICES, &corners);
        // The scene's record: its words, and the two.
        let words = 1 + 1 + 1 + 1 + 1 + 1 + 2 * 6 + 1 + 1 + 4 + 2;
        let record = rectangle_record(&read(&scene, RECORDS, 4 * (words - 2)));
        write(RECORDS, &record);
        let mut s = Stream::new();
        s.barrier(false)
            .vertex_shader(VS_WORDS - fuzzing::UVA, 6)
            .ppp((RECORDS, words as u64))
            .draw(13, 3, 0)
            .terminate();
        write(STREAM, &s.words);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{word:#x}: {notes:?}");
        // The middle of a viewport half the framebuffer wide; the
        // right one's scissor keeps the top half of the rows.
        let half = WIDTH / 2;
        let x0 = if right { half } else { 0 };
        let bottom = if right { HEIGHT / 2 } else { HEIGHT };
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (px, py) = (x as f32 + 0.5 - x0 as f32, y as f32 + 0.5);
                let within = |p: f32, side: u32| {
                    let side = side as f32;
                    p > side * 0.26 && p < side * 0.74
                };
                let inside = within(px, half) && within(py, HEIGHT) && y < bottom;
                let want = if inside { TRI_COLOUR } else { COLOUR };
                let got = pixel_at(&scene, x, y);
                assert!(near(got, want), "{word:#x} at ({x}, {y}): {got:?}");
            }
        }
    }
}

/// G61 (card #2943), mark TR: the values that a rectangle's vertices give
/// out are linear over it, the fourth corner too. One rectangle of our own
/// in the blended scene, opaque, a colour at each of its three corners.
#[test]
fn the_varyings_of_a_rectangle_are_linear_to_its_fourth_corner() {
    use super::vdm_tests::Stream;
    let scene = blend_scene(false);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let [x0, y0, x1, y1] = [10u32, 6, WIDTH - 10, HEIGHT - 4];
    let at = |x: u32, y: u32| {
        [
            x as f32 / WIDTH as f32 * 2.0 - 1.0,
            y as f32 / HEIGHT as f32 * 2.0 - 1.0,
        ]
    };
    let corners = [
        (at(x0, y0), [0.0, 0.5, 0.2, 1.0]),
        (at(x1, y0), [0.4, 0.5, 0.0, 1.0]),
        (at(x0, y1), [0.5, 0.1, 0.8, 1.0]),
    ];
    let bytes: Vec<u8> = corners
        .iter()
        .flat_map(|(p, c)| p.iter().chain(c).copied().collect::<Vec<f32>>())
        .flat_map(f32::to_le_bytes)
        .collect();
    write(COLOURED, &bytes);
    let record = rectangle_record(&read(&scene, RECORDS, 4 * 32));
    // The words of the record: the scene's, to the end of its fragment
    // shader (GZ9b), and the two.
    let words = 1 + 1 + 2 + 2 + 1 + 6 + 1 + 4;
    write(RECORDS, &record[..4 * words]);
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(VS_WORDS - fuzzing::UVA, p_uvs_size())
        .ppp((RECORDS, words as u64))
        .draw(13, 3, 0)
        .terminate();
    write(STREAM, &s.words);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let inside = (x0..x1).contains(&x) && (y0..y1).contains(&y);
            let u = (x as f32 + 0.5 - x0 as f32) / (x1 - x0) as f32;
            let v = (y as f32 + 0.5 - y0 as f32) / (y1 - y0) as f32;
            let [a, b, c] = corners.map(|(_, c)| c);
            let want = [0, 1, 2, 3].map(|i| match inside {
                true => a[i] + (b[i] - a[i]) * u + (c[i] - a[i]) * v,
                false => COLOUR[i],
            });
            let got = pixel_at(&scene, x, y);
            assert!(near(got, want), "({x}, {y}): {got:?}, want {want:?}");
        }
    }
}

/// The value at pixel (`x`, `y`) of a varying that is `values` at `corners`
/// (in pixels), as the M1 finds it (card #3183): a plane from the corner
/// that is the topmost and then the leftmost, its slopes (by the reciprocal
/// of the area in 25 bits, G2564) and its value at the origin of the pixel's
/// tile of 32 by 32 (by the slopes before their rounding) the nearest floats,
/// summed once and rounded toward zero. The sum of these three fits a double.
fn m1_plane(corners: [[f64; 2]; 3], values: [f32; 3], x: u32, y: u32) -> f32 {
    let v = values.map(f64::from);
    let side = |n: usize, axis: usize| corners[n][axis] - corners[0][axis];
    let area = side(1, 0) * side(2, 1) - side(2, 0) * side(1, 1);
    let reciprocal = {
        let (whole, split) = (area.recip(), f64::from((1 << 28) + 1));
        let wide = whole * split;
        wide - (wide - whole)
    };
    let a = ((v[1] - v[0]) * side(2, 1) - (v[2] - v[0]) * side(1, 1)) * reciprocal;
    let b = ((v[2] - v[0]) * side(1, 0) - (v[1] - v[0]) * side(2, 0)) * reciprocal;
    let from = (0..3)
        .min_by(|p, q| {
            let key = |n: &usize| (corners[*n][1], corners[*n][0]);
            key(p).partial_cmp(&key(q)).unwrap()
        })
        .unwrap();
    let tile = [x, y].map(|p| f64::from(p / 32 * 32));
    let c = v[from] + a * (tile[0] - corners[from][0]) + b * (tile[1] - corners[from][1]);
    let c = f64::from(c as f32);
    let [a, b] = [a, b].map(|slope| f64::from(slope as f32));
    let sum = a * (f64::from(x % 32) + 0.5) + b * (f64::from(y % 32) + 0.5) + c;
    let near = sum as f32;
    if f64::from(near).abs() > sum.abs() {
        f32::from_bits(near.to_bits() - 1)
    } else {
        near
    }
}

/// G1180 and G1004 (card #3183), mark TR: the varyings of a quad of two
/// triangles are those of the M1's planes, to the last bit. The colour of
/// the blended scene's shaders, opaque, runs from about -2^20 to 2^20 over
/// the quad, along x in red, along y in green and along both in blue, so
/// that a pixel where it is near a half shows the rounding of its sum in
/// eight bits. The weights of the host's rasteriser give other values, and
/// another one in each row.
#[test]
fn the_varyings_of_two_triangles_are_the_planes_of_the_m1() {
    the_varyings_are_planes([7, 5, 90, 64], 1.0);
}

/// G2564 (card #3640), the scene `between_1000` of #3630 in small: the same of
/// a quad whose slopes are the next float of the exact ones, because the M1
/// rounds the reciprocal of the area.
#[test]
fn the_slopes_of_two_triangles_have_the_rounding_of_the_m1() {
    the_varyings_are_planes([7, 5, 74, 61], 3.0);
}

/// The colours of the quad `[x0, y0, x1, y1]`, whose slopes are the `part`th
/// part of those of the first test, are those of [`m1_plane`].
fn the_varyings_are_planes([x0, y0, x1, y1]: [u32; 4], part: f64) {
    use super::vdm_tests::Stream;
    let scene = blend_scene(false);
    let colour = |x: u32, y: u32| {
        let r = (f64::from(x) - 41.5) * (25_000.0 / part) + 0.5;
        let g = (f64::from(y) - 37.5) * (35_000.0 / part) + 0.5;
        let b = (f64::from(x) - f64::from(y) - 4.0) * (21_000.0 / part) + 0.5;
        [r as f32, g as f32, b as f32, 1.0]
    };
    let quad = [
        [(x0, y0), (x1, y0), (x0, y1)],
        [(x1, y0), (x1, y1), (x0, y1)],
    ];
    let bytes: Vec<u8> = quad
        .iter()
        .flatten()
        .flat_map(|&(x, y)| {
            let at = [
                x as f32 / WIDTH as f32 * 2.0 - 1.0,
                y as f32 / HEIGHT as f32 * 2.0 - 1.0,
            ];
            at.into_iter().chain(colour(x, y))
        })
        .flat_map(f32::to_le_bytes)
        .collect();
    write(&scene, COLOURED, &bytes);
    // The scene's record: as `blend_scene_with` counts it.
    let words = 1 + 1 + 1 + 1 + 1 + 6 + 1 + 4;
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(VS_WORDS - fuzzing::UVA, p_uvs_size())
        .ppp((RECORDS, words))
        .draw(6, 6, 0)
        .terminate();
    write(&scene, STREAM, &s.words);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let mut wrong = Vec::new();
    let mut between = [0; 3];
    for y in y0..y1 {
        for x in x0..x1 {
            // Which side of the diagonal from (x1, y0) to (x0, y1) the
            // centre is on. None is on it: twice the sum is odd.
            let (dx, dy) = (2 * (x - x0) + 1, 2 * (y - y0) + 1);
            let far = dx * (y1 - y0) + dy * (x1 - x0) > 2 * (x1 - x0) * (y1 - y0);
            let t = quad[usize::from(far)];
            let corners = t.map(|(x, y)| [f64::from(x), f64::from(y)]);
            let got = pixel_at(&scene, x, y);
            for c in 0..3 {
                let v = m1_plane(corners, t.map(|(x, y)| colour(x, y)[c]), x, y);
                between[c] += usize::from(v > 0.0 && v < 1.0);
                let want = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                if got[c].abs_diff(want) > 1 {
                    wrong.push(format!("({x}, {y}) component {c}: {}, not {want}", got[c]));
                }
            }
        }
    }
    assert!(between.iter().all(|n| *n > 40), "{between:?}");
    assert!(
        wrong.is_empty(),
        "{} wrong, the first: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
}

/// A scene of our own (card #3183): a strip of four triangles in the blended
/// scene, of six vertices [`strip_vertex`], whose red and green are flat of the last
/// vertex and whose blue and alpha are smooth: `smooth` is the components and
/// the first word, counted from the red's, of each entry of the binding table
/// for them. The program is Mesa's `flat_and_smooth` of the corpus of
/// varyings, its store of 32-bit integers made one of `u8norm`.
fn flat_and_smooth_scene(smooth: &[(u64, u64)]) -> Scene {
    use super::cmdbuf::by_name;
    use super::vdm_tests::{Stream, pack};
    let scene = blend_scene(false);
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/vary.jsonl"
    ));
    let p: serde_json::Value = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .find(|p: &serde_json::Value| p["name"] == "flat_and_smooth")
        .unwrap();
    let hex = p["code"].as_str().unwrap();
    let mut code: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    // `st_tile r0_r1_r2_r3, 0, 255, 0`, at 0x2c of the main part: `i32` is 2
    // in its fourth byte, and `u8norm` 4.
    assert_eq!(code[0x2c..0x34], [9, 1, 0, 2, 0xf0, 0xfc, 0, 3]);
    code[0x2f] = 4;
    write(&scene, FS_CODE, &code);
    // The preamble reads the uniform of a fan, which is 0.
    write(&scene, FS_UNIFORMS, &[0; 64]);
    let uniforms = target::encode_uniform_word(0, 32, FS_UNIFORMS);
    let preamble = p["preamble_offset"].as_u64().unwrap() as usize;
    let list = program_words(&[uniforms], FS_CODE, 0, Some(preamble));
    write(&scene, FS_WORDS, &list);
    // W, then red and green of the shade model 2, flat of the last vertex,
    // then the smooth words, for the blue and the alpha.
    let raw = [1, 2].map(|n| read(&scene, CF_TABLE + 4 * n, 4));
    let colour = raw
        .iter()
        .map(|raw| by_name("CF binding").unpack(raw).unwrap())
        .find(|e| e.get("Base slot") != 0)
        .unwrap();
    let base = colour.get("Base slot");
    let mut table = vec![(1, 3, 0, 0), (2, 2, base, 1)];
    for &(components, word) in smooth {
        let register = 1 + table.iter().skip(1).map(|e| e.0).sum::<u64>();
        table.push((components, colour.get("Shade model"), base + word, register));
    }
    for (n, (components, shade, slot, register)) in (1..).zip(&table) {
        let entry = pack(
            "CF binding",
            &[
                ("Components", *components),
                ("Shade model", *shade),
                ("Base slot", *slot),
                ("Base coefficient register", *register),
            ],
        );
        write(&scene, CF_TABLE + 4 * n, &entry);
    }
    let word = pack(
        "Fragment Shader Word 0",
        &[
            ("Uniform register count", 64),
            ("CF binding count", table.len() as u64),
        ],
    );
    let words = 1 + 1 + 1 + 1 + 1 + 6 + 1 + 4;
    write(&scene, RECORDS + 4 * (words - 4), &word);
    let bytes: Vec<u8> = (0..6)
        .map(strip_vertex)
        .flat_map(|(p, c)| p.into_iter().chain(c))
        .flat_map(f32::to_le_bytes)
        .collect();
    write(&scene, COLOURED, &bytes);
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(VS_WORDS - fuzzing::UVA, p_uvs_size())
        .ppp((RECORDS, words))
        .draw(9, 6, 0)
        .terminate();
    write(&scene, STREAM, &s.words);
    scene
}

/// The vertices of [`flat_and_smooth_scene`]: a strip over the target, and
/// four values that differ at each.
fn strip_vertex(n: usize) -> Vertex {
    let (x, y) = (
        n as f32 * 0.35 - 0.9,
        if n.is_multiple_of(2) { -0.8 } else { 0.8 },
    );
    let k = n as f32;
    let blue = if n.is_multiple_of(2) { 0.1 } else { 0.9 };
    ([x, y], [k * 0.2, 1.0 - k * 0.2, blue, 1.0 - k * 0.15])
}

/// Draws `scene` and holds each pixel within the triangles of the strip to
/// the flat red and green of its last vertex and to `smooth` of its weights
/// for the blue and the alpha.
fn check_flat_and_smooth(scene: &Scene, smooth: impl Fn(&[Vertex; 3], [f32; 3]) -> [f32; 2]) {
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    for n in 0..4 {
        let t = [0, 1, 2].map(|k| strip_vertex(n + k));
        let mut inside = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if let Some(Some(weights)) = cover(&t, x, y) {
                    inside += 1;
                    let got = pixel_at(scene, x, y);
                    let [red, green, ..] = t[2].1;
                    let [blue, alpha] = smooth(&t, weights);
                    let want = [red, green, blue, alpha];
                    assert!(
                        near(got, want),
                        "triangle {n}, ({x}, {y}): {got:?}, want {want:?}"
                    );
                }
            }
        }
        assert!(inside > 100, "triangle {n}: {inside}");
    }
}

/// Card #3183: a draw whose varyings are planes has a geometry shader, and a
/// flat varying is still that of the provoking vertex GL names, the last,
/// in the triangles of a strip whose winding is turned too. The smooth ones
/// are the word of the point size, a uniform, in a location of its own.
#[test]
fn a_flat_varying_beside_a_smooth_one_is_the_last_vertexs_in_a_strip() {
    const BLUE: f32 = 0.25;
    let scene = flat_and_smooth_scene(&[(1, 4), (1, 4)]);
    let half = tri_program("pos2_colour").1["point_size"].as_u64().unwrap();
    let at = VS_UNIFORMS + 2 * half;
    write(&scene, at, &BLUE.to_bits().to_le_bytes());
    check_flat_and_smooth(&scene, |_, _| [BLUE; 2]);
}

/// G1181 (card #3195): two flat and two smooth values in the same four words
/// of a vertex. Each pixel has the flat ones of the last vertex and the smooth
/// ones weighed.
#[test]
fn flat_and_smooth_varyings_of_the_same_four_words_keep_their_kinds() {
    let scene = flat_and_smooth_scene(&[(2, 2)]);
    check_flat_and_smooth(&scene, |t, weights| {
        [2, 3].map(|c| (0..3).map(|k| weights[k] * t[k].1[c]).sum())
    });
}

/// The bits of `v`, 0 or from 2^-14 to below 2, as a half float, cut off.
fn half_bits(v: f32) -> u32 {
    assert!(v == 0.0 || (2.0f32.powi(-14)..2.0).contains(&v), "{v}");
    (v.to_bits() >> 13).saturating_sub(112 << 10)
}

/// G1241 (card #3207): three smooth 16-bit values take two words of a vertex, and
/// the two flat ones start on the third. The high half of the second word is
/// a value that no pixel may show.
#[test]
fn an_odd_count_of_16_bit_varyings_leaves_half_a_word_before_the_next_kind() {
    use super::cmdbuf::by_name;
    use super::vdm_tests::{Stream, header, pack};
    const NOBODYS: f32 = 0.5;
    let scene = flat_and_smooth_scene(&[(2, 1)]);
    let bytes: Vec<u8> = (0..6)
        .map(strip_vertex)
        .flat_map(|([x, y], [red, green, blue, alpha])| {
            let word = |low, high| half_bits(low) | half_bits(high) << 16;
            [
                x.to_bits(),
                y.to_bits(),
                word(NOBODYS, blue),
                word(alpha, NOBODYS),
                word(red, green),
                0,
            ]
        })
        .flat_map(u32::to_le_bytes)
        .collect();
    write(&scene, COLOURED, &bytes);
    // One 32-bit slot, the position's w. The smooth values are of the slots 1
    // to 3, of which the program reads the last two, and the flat ones 4 and 5.
    let table = pack(
        "CF binding header",
        &[
            ("Number of 32-bit slots", 1),
            ("Number of coefficient registers", 5),
        ],
    );
    write(&scene, CF_TABLE, &table);
    let flat = read(&scene, CF_TABLE + 8, 4);
    let flat = by_name("CF binding").unpack(&flat).unwrap();
    let entry = [
        ("Components", 2),
        ("Shade model", flat.get("Shade model")),
        ("Base slot", 4),
        (
            "Base coefficient register",
            flat.get("Base coefficient register"),
        ),
    ];
    write(&scene, CF_TABLE + 8, &pack("CF binding", &entry));
    // The scene's own record, then one of the counts.
    let counts = RECORDS + 0x200;
    let record = [
        header(&[("Varying counts 16", 1)]),
        pack("Varying Counts", &[("Smooth", 3), ("Flat", 2)]),
    ]
    .concat();
    write(&scene, counts, &record);
    let words = 1 + 1 + 1 + 1 + 1 + 6 + 1 + 4;
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(VS_WORDS - fuzzing::UVA, p_uvs_size())
        .ppp((RECORDS, words))
        .ppp((counts, record.len() as u64 / 4))
        .draw(9, 6, 0)
        .terminate();
    write(&scene, STREAM, &s.words);
    check_flat_and_smooth(&scene, |t, weights| {
        [2, 3].map(|c| (0..3).map(|k| weights[k] * t[k].1[c]).sum())
    });
}

/// G85 (card #2957), mark TR: in a draw of triangles the UVS word where
/// Mesa puts the point size is a varying as any other. The blended scene's
/// shaders of Mesa's, with our own coefficient binding of four components
/// one UVS index further on: the fragment shader reads the green, blue and
/// alpha that the vertices give out and, as its alpha, the word of the point
/// size, a uniform that the test sets to a half.
#[test]
fn a_triangle_reads_the_word_of_the_point_size_as_a_varying() {
    use super::cmdbuf::by_name;
    use super::vdm_tests::{Stream, pack};
    const SIZE: f32 = 0.5;
    let scene = blend_scene(false);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let half = tri_program("pos2_colour").1["point_size"].as_u64().unwrap();
    write(VS_UNIFORMS + 2 * half, &SIZE.to_bits().to_le_bytes());
    // The header of the table, then the entry of each binding.
    let mut moved = 0;
    for n in 1..=2 {
        let at = CF_TABLE + 4 * n;
        let raw = read(&scene, at, 4);
        let e = by_name("CF binding").unpack(&raw).unwrap();
        if e.get("Base slot") != 0 {
            assert_eq!(e.get("Components"), 4);
            let entry = [
                "Components",
                "Shade model",
                "Base slot",
                "Base coefficient register",
            ]
            .map(|f| (f, e.get(f) + u64::from(f == "Base slot")));
            write(at, &pack("CF binding", &entry));
            moved += 1;
        }
    }
    assert_eq!(moved, 1);
    // The words of the record: the scene's, to the end of its fragment
    // shader (GZ9b).
    let words = 1 + 1 + 1 + 1 + 1 + 6 + 1 + 4;
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(VS_WORDS - fuzzing::UVA, p_uvs_size())
        .ppp((RECORDS, words))
        .draw(6, 3, 0)
        .terminate();
    write(STREAM, &s.words);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let (mut inside, mut outside) = (0, 0);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let want = match cover(&A[0], x, y) {
                None => continue,
                Some(None) => {
                    outside += 1;
                    COLOUR
                }
                Some(Some(w)) => {
                    inside += 1;
                    let varying = |c: usize| (0..3).map(|v| w[v] * A[0][v].1[c]).sum::<f32>();
                    let src = [varying(1), varying(2), varying(3), SIZE];
                    [0, 1, 2, 3].map(|c| src[c] * SIZE + COLOUR[c] * (1.0 - SIZE))
                }
            };
            let got = pixel_at(&scene, x, y);
            assert!(near(got, want), "({x}, {y}): {got:?}, want {want:?}");
        }
    }
    assert!(inside > 100 && outside > 100, "{inside}, {outside}");
}

/// G86 (card #2957), mark TR: the scene of a fragment shader that reads
/// places of the tile. The render pass has two targets, RGBA8 at tile
/// offset 0 and BGRA8 at tile offset 4, and its background program loads
/// both. One rectangle covers it. The words of the shader are our own, on
/// Mesa's forms: `mfsr` of `thread_in_threadgroup_x` and `_y` (the pair at
/// `r0`), the tile load at that place with the bits `x1` and `y1` added,
/// and the store of what it loaded at the tile offset `store`.
/// With `grid`, the pair is the place of the tile, `threadgroup_in_grid_x`
/// and `_y` (G100).
fn tile_place_scene(utile_config: u32, grid: bool, x1: bool, y1: bool, store: u8) -> Scene {
    // The first corner, the next on x and the last on y: the whole target.
    let corners = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]];
    let scene = rectangles_scene(&corners, false, 7, 3);
    tile_place_scene_of(scene, utile_config, grid, x1, y1, store)
}

/// [`tile_place_scene`] with the draw of `scene`.
fn tile_place_scene_of(
    scene: Scene,
    utile_config: u32,
    grid: bool,
    x1: bool,
    y1: bool,
    store: u8,
) -> Scene {
    use super::tilebuffer_tests::{GENERIC_TABLE, generic_eot};
    let bytes = |parts: &[&str]| -> Vec<u8> {
        let hex = parts.concat();
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    };
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(params + layout::fragment::UTILE_CONFIG, utile_config);
    // The corpus's load, once for each target: ts0 into tile offset 0 and
    // ts2 (bits 32:37), the slot of target 1, into tile offset 4 (bits
    // 28:34).
    let background = bytes(&[
        "72001004",
        "72021104",
        "7101400000e20f00",
        "3800",
        "09010004f0fc0003",
        "72001004",
        "72021104",
        "7101400002e20f00",
        "3800",
        "09010044f0fc0003",
        "8800",
    ]);
    write(&scene, BG_CODE, &background);
    let textures = [
        target::encode_texture_word(0, 1, USC_PAGE + 0x700),
        target::encode_texture_word(2, 1, USC_PAGE + 0x700),
    ];
    write(
        &scene,
        BG_WORDS,
        &program_words(&textures, BG_CODE, 0, None),
    );
    // The generic end-of-tile program, which stores both targets.
    write(&scene, EOT_CODE, &generic_eot());
    let table: Vec<u8> = GENERIC_TABLE.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(&scene, GENERIC_TABLE_AT, &table);
    let mut uniforms = GENERIC_TABLE_AT.to_le_bytes().to_vec();
    uniforms.extend(2u16.to_le_bytes());
    write(&scene, GENERIC_UNIFORMS, &uniforms);
    let before = [
        target::encode_texture_word(0, 1, PBE0),
        target::encode_texture_word(1, 1, PBE1),
        target::encode_uniform_word(0, 5, GENERIC_UNIFORMS),
    ];
    write(
        &scene,
        EOT_WORDS,
        &program_words(&before, EOT_CODE, 0, None),
    );
    let mut code = bytes(&[
        "480c0000", // pixwait 12, 0
        // mfsr r0l, sr0 or sr48, and mfsr r0h, sr1 or sr49
        if grid { "72000000" } else { "72003000" },
        if grid { "72020100" } else { "72023100" },
        "49900004fc048000", // ld_tile r4l_r4h_r5l_r5h, r0l_r0h, 1, 64, u8norm, xyzw
    ]);
    code.extend([u8::from(x1), u8::from(y1)]);
    // `st_tile r4l_r4h_r5l_r5h, 0, 255, store, u8norm, xyzw`.
    let mut st = bytes(&["09100004f0fc0003"]);
    st[3] |= store << 4;
    code.extend(st);
    code.extend([0x88, 0x00]);
    write(&scene, FS_CODE, &code);
    fill_linear(&scene, place_pattern);
    scene
}

/// A colour for each pixel, another one on each side of it.
fn place_pattern(x: u32, y: u32) -> [u8; 4] {
    [(x * 2) as u8, (y * 3) as u8, (x ^ y) as u8, 0xff]
}

/// G86 (card #2957), mark TR: an `ld_tile` with bit 34, the 64 of its tile
/// offset, reads the pixel of the tile that its register pair names, plus
/// one on x for bit 64 and plus one on y for bit 72, and
/// `thread_in_threadgroup` is the pixel in its tile. A tile here is 32
/// pixels by 16. Every pixel of the second target is the one that the four
/// loads name in the first, and the first holds what it held.
#[test]
fn a_fragment_shader_reads_the_places_of_the_tile_that_it_names() {
    for (x1, y1) in [(false, false), (true, false), (false, true), (true, true)] {
        let scene = tile_place_scene(2 << 12 | 1 << 14, false, x1, y1, 4);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{notes:?}");
        check_targets_of(&scene, &[1], |x, y, _| {
            let at = |v: u32, tile: u32, add: bool, size: u32| {
                (v / tile * tile + (v % tile + u32::from(add)).min(tile - 1)).min(size - 1)
            };
            let [r, g, b, a] = place_pattern(at(x, 32, x1, WIDTH), at(y, 16, y1, HEIGHT));
            [b, g, r, a]
        });
        check_targets_of(&scene, &[0], |x, y, _| place_pattern(x, y));
    }
}

/// G377 (card #3018, question 32): `shuffle` in the quad with `xor` and a
/// constant lane gives each pixel the value of its neighbour: in x for 1, in
/// y for 2, in both for 3, and two swaps after each other give that of the
/// diagonal. The reference is the pattern of the first target, read by the
/// shader at its own pixel and swapped as the two 32-bit registers `r4` and
/// `r5`, at the other place of each pair of even and odd. The words are
/// `quad_swap` of `subgroup_tests.rs` with those registers.
#[test]
fn a_shuffle_swaps_the_pixels_of_its_quad() {
    for (lanes, x1, y1) in [
        (&[1u8][..], 1, 0),
        (&[2], 0, 1),
        (&[3], 1, 1),
        (&[2, 1], 1, 1),
    ] {
        let scene = tile_place_scene(2 << 12 | 1 << 14, false, false, false, 4);
        // `pixwait`, and `ld_tile r4l_r4h_r5l_r5h` at the own pixel.
        let mut code = vec![
            0x48, 0x0c, 0x00, 0x00, 0x49, 0x10, 0x00, 0x04, 0xf8, 0xfc, 0x00, 0x03,
        ];
        for lane in lanes {
            // `shuffle r4, r4, lane, quad, xor` and the same of r5.
            code.extend([0xef, 0x11, 0x48, 0x02 | lane << 4, 0x40, 0x00]);
            code.extend([0xef, 0x15, 0x4a, 0x02 | lane << 4, 0x40, 0x00]);
        }
        // `st_tile r4l_r4h_r5l_r5h` at tile offset 4, and `stop`.
        code.extend([0x09, 0x10, 0x00, 0x44, 0xf0, 0xfc, 0x00, 0x03, 0x88, 0x00]);
        write(&scene, FS_CODE, &code);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{lanes:?}: {notes:?}");
        check_targets_of(&scene, &[1], |x, y, _| {
            let [r, g, b, a] = place_pattern(x ^ x1, y ^ y1);
            [b, g, r, a]
        });
    }
}

/// G2755 (card #3656), mark TR: a shader that takes the difference of the tile
/// between the pixels of a quad and stores into the same target, drawn as two
/// triangles that make a rectangle. Each pixel gets the pattern of its
/// neighbour as it was before the draw, also along the seam, where the
/// neighbour is a helper invocation inside the other triangle.
#[test]
fn a_difference_of_the_tile_has_no_seam_between_two_triangles() {
    let (a, b, c, d) = ([-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]);
    let whole = [0, 0, WIDTH.into(), HEIGHT.into()];
    let scene = triangle_scene_with(&[a, b, d, a, d, c], false, whole, true, None, None, None);
    let scene = tile_place_scene_of(scene, 2 << 12 | 1 << 14, false, false, false, 0);
    // `pixwait`, `ld_tile r4l_r4h_r5l_r5h` at the own pixel, the swap in x of
    // the two registers, `st_tile` at tile offset 0, and `stop`.
    write(
        &scene,
        FS_CODE,
        &[
            0x48, 0x0c, 0x00, 0x00, 0x49, 0x10, 0x00, 0x04, 0xf8, 0xfc, 0x00, 0x03, 0xef, 0x11,
            0x48, 0x12, 0x40, 0x00, 0xef, 0x15, 0x4a, 0x12, 0x40, 0x00, 0x09, 0x10, 0x00, 0x04,
            0xf0, 0xfc, 0x00, 0x03, 0x88, 0x00,
        ],
    );
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    check_targets_of(&scene, &[0], |x, y, _| place_pattern(x ^ 1, y));
}

/// G100 (card #2957), mark TR: `threadgroup_in_grid_x` and `_y` in a
/// fragment program are the place of the tile, in tiles. The shader reads
/// the pixel of its tile that the two name, so each tile of the second
/// target has the colour of one pixel, another in each tile.
#[test]
fn a_fragment_shader_reads_the_place_of_its_tile() {
    let scene = tile_place_scene(2 << 12 | 1 << 14, true, false, false, 4);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    check_targets_of(&scene, &[1], |x, y, _| {
        let (tx, ty) = (x / 32, y / 16);
        let [r, g, b, a] = place_pattern(tx * 32 + tx, ty * 16 + ty);
        [b, g, r, a]
    });
}

/// G86: a read of places of the tile is refused by name, with nothing
/// written, when the job names no tile size, and when the program stores
/// the target that it reads, at a place that is not its own pixel (G2556).
#[test]
fn a_read_of_the_tile_outside_the_model_is_refused_by_name() {
    for (utile_config, store, why) in [
        (0, 4, "tile size is not known"),
        (2 << 12 | 2 << 14, 0, "which the program stores"),
    ] {
        let scene = tile_place_scene(utile_config, false, true, false, store);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        let notes = run_job_to(&scene, &mut renderer, false);
        assert!(notes.iter().any(|n| n.contains(why)), "{why}: {notes:?}");
        assert_eq!(read(&scene, LINEAR, 4), place_pattern(0, 0));
    }
}

/// G2556 (card #3640), the tile function of the scene of #3630 that swaps
/// colours, in small: it loads the first target at the place that
/// `thread_in_threadgroup` names, its own pixel, and stores both targets there.
/// The first target holds what it stored.
#[test]
fn a_tile_function_reads_and_writes_the_pixel_that_it_runs_for() {
    let scene = tile_place_scene(2 << 12 | 1 << 14, false, false, false, 4);
    let mut code = vec![0x48, 0x0c, 0x00, 0x00]; // pixwait 12, 0
    // mfsr r0l, sr48; mfsr r0h, sr49
    code.extend([0x72, 0x00, 0x30, 0x00, 0x72, 0x02, 0x31, 0x00]);
    // ld_tile r4l_r4h_r5l_r5h, r0l_r0h, 1, 64, u8norm, xyzw
    code.extend([0x49, 0x90, 0x00, 0x04, 0xfc, 0x04, 0x80, 0x00, 0x00, 0x00]);
    // ldimm r6l, 1.0h; ldimm r6h, 1.0h
    code.extend([0x62, 0x18, 0x00, 0x3c, 0x62, 0x1a, 0x00, 0x3c]);
    // st_tile r5l_r5h_r6l_r6h, r0l_r0h, 255, 0, explicit_coords, u8norm, xyzw
    code.extend([0x09, 0x14, 0x00, 0x04, 0xf8, 0xfc, 0x80, 0x03]);
    // st_tile r4l_r4h_r5l_r5h, r0l_r0h, 255, 4, explicit_coords, u8norm, xyzw
    code.extend([0x09, 0x10, 0x00, 0x44, 0xf8, 0xfc, 0x80, 0x03]);
    code.extend([0x88, 0x00]);
    write(&scene, FS_CODE, &code);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    check_targets_of(&scene, &[1], |x, y, _| {
        let [r, g, b, a] = place_pattern(x, y);
        [b, g, r, a]
    });
    check_targets_of(&scene, &[0], |x, y, _| {
        let [_, _, b, a] = place_pattern(x, y);
        [b, a, 0xff, 0xff]
    });
}

/// G44 and G61 (card #2943): a draw of primitive 13 that the rectangle of
/// three corners does not model is refused by name, with nothing written:
/// a count of vertices that is not three a rectangle, and another object
/// type than theirs.
#[test]
fn a_draw_of_rectangles_that_does_not_fit_the_model_is_refused_by_name() {
    let vertices = [[-0.9, -0.9], [0.9, -0.9], [-0.9, 0.9], [0.0, 0.0]];
    for (object, count, why) in [
        (7, 4, "a draw of rectangles of 4 vertices"),
        (0, 3, "without the object type of rectangles"),
    ] {
        let scene = rectangles_scene(&vertices, false, object, count);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        let notes = run_job_to(&scene, &mut renderer, false);
        assert!(notes.iter().any(|n| n.contains(why)), "{why}: {notes:?}");
        assert_eq!(read(&scene, LINEAR, 4), [0xee; 4], "nothing is written");
    }
}

/// N3 of GZ33o (#2254): a point within the host's largest point is drawn
/// at its size; a point past it, which the host would clamp without a
/// word (llvmpipe's largest is 256 pixels, the guest's driver states
/// 511.9375), is refused by name, with the size and the host's limit.
#[test]
fn a_point_past_the_hosts_largest_point_is_refused_by_name() {
    let centre = [[0.0f32, 0.0]];
    let scene = points_scene(&centre, 9.0);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let most = renderer.largest_point().unwrap();
    eprintln!("the host's largest point: {most}");
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    // A point of 9 pixels at the centre: 4 pixels either side of it are
    // the point's, 6 are not.
    let (cx, cy) = (WIDTH / 2, HEIGHT / 2);
    for (x, y) in [(cx, cy), (cx - 4, cy), (cx + 3, cy + 3)] {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, TRI_COLOUR), "inside at ({x}, {y}): {got:?}");
    }
    for (x, y) in [(cx - 6, cy), (cx, cy + 6)] {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, COLOUR), "outside at ({x}, {y}): {got:?}");
    }
    let size = most * 2.0;
    let scene = points_scene(&centre, size);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer).unwrap();
    let notes = run_job_to(&scene, &mut renderer, false);
    let want = format!("wrote a point size of {size}, past {most}, the largest point of");
    assert!(
        notes
            .iter()
            .any(|n| n.contains(&want) && n.contains("N3 of GZ33o")),
        "{notes:?}"
    );
}

/// GZ28d: the triangle scene's one triangle (clip x -0.5 to 0.5, y -0.5
/// to 0.5) drawn with two viewports, the left half of the framebuffer and
/// the right, each with its scissor of the job's array: entry 0 the
/// framebuffer, entry 1 the top half of the right (rows 0 to `HEIGHT / 2`).
/// With `word`, Mesa's vertex shader first writes the layer and viewport
/// word, `st_var` at the UVS index after the point size, and the `Output
/// Select` names it; without, the shader writes none.
fn two_viewport_scene(word: Option<u32>) -> Scene {
    two_viewport_scene_of(word, None)
}

/// GZ34d: [`two_viewport_scene`], or with `lines` (the `Line width`
/// word) its draw two Bresenham lines across each half instead of the
/// triangle: a shallow one and a steep one.
fn two_viewport_scene_of(word: Option<u32>, lines: Option<u64>) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let (scene, vertices) = match lines {
        None => {
            let vertices = vec![[-0.5, -0.5], [0.5, -0.5], [0.0, 0.5]];
            let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
            (scene, vertices)
        }
        Some(width) => {
            let vertices = vec![
                [-0.613, -0.307],
                [0.587, 0.091],
                [0.109, -0.693],
                [-0.203, 0.611],
            ];
            (lines_scene(&vertices, width), vertices)
        }
    };
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let rel = |va: u64| va - fuzzing::UVA;
    if let Some(word) = word {
        let (code, _) = tri_program("pos2");
        let mut prefixed = vec![0x62, 0x01]; // ldimm r0, word
        prefixed.extend(word.to_le_bytes());
        prefixed.extend([0x11, 0x00, 0x85, 0x80]); // st_var r0, 5
        prefixed.extend(code);
        assert!(prefixed.len() as u64 <= FS_CODE - VS_CODE);
        write(VS_CODE, &prefixed);
    }
    let half = WIDTH / 2;
    let scissor = |min_x: u32, min_y: u32, max_x: u32, max_y: u32| {
        pack(
            "Scissor",
            &[
                ("Min X", min_x.into()),
                ("Min Y", min_y.into()),
                ("Max X", max_x.into()),
                ("Max Y", max_y.into()),
                ("Max Z", 1.0f32.to_bits().into()),
            ],
        )
    };
    write(
        SCISSORS,
        &[
            scissor(0, 0, WIDTH, HEIGHT),
            scissor(half, 0, WIDTH, HEIGHT / 2),
        ]
        .concat(),
    );
    let f = |v: f32| u64::from(v.to_bits());
    let (w, h) = (half as f32, HEIGHT as f32);
    let viewport = |x: f32| {
        pack(
            "Viewport",
            &[
                ("Translate X", f(x + w / 2.0)),
                ("Scale X", f(w / 2.0)),
                ("Translate Y", f(h / 2.0)),
                ("Scale Y", f(h / 2.0)),
                ("Translate Z", f(0.5)),
                ("Scale Z", f(0.5)),
            ],
        )
    };
    let layered = word.is_some();
    let mut flags = vec![
        ("Fragment control", 1),
        ("Fragment front face", 1),
        ("Fragment back face", 1),
        ("Depth bias/scissor", 1),
        ("Viewport", 1),
        ("Viewport count", 2),
        ("Cull", 1),
        ("Fragment shader", 1),
    ];
    if layered {
        flags.push(("Output select", 1));
    }
    let mut record = vec![
        header(&flags),
        pack("Fragment control", &[("Scissor enable", 1)]),
        pack(
            "Fragment face",
            &[
                ("Depth function", 7),
                ("Disable depth write", 1),
                ("Line width", lines.unwrap_or(15)),
            ],
        ),
        pack(
            "Fragment face",
            &[("Depth function", 7), ("Disable depth write", 1)],
        ),
        pack("Depth bias/Scissor", &[("Scissor", 0)]),
        pack("Viewport control", &[]),
        viewport(0.0),
        viewport(half as f32),
    ];
    if layered {
        record.push(pack(
            "Output Select",
            &[
                ("Point size", 1),
                ("Viewport target", 1),
                ("Render target", 1),
            ],
        ));
    }
    record.extend([
        pack(
            "Cull",
            &[
                ("Flat shading vertex", 3),
                ("Primitive MSAA", u64::from(lines.is_some())),
            ],
        ),
        pack("Fragment Shader Word 0", &[("Uniform register count", 64)]),
        pack("Fragment Shader Word 1", &[("Pipeline", rel(FS_WORDS))]),
        pack("Fragment Shader Word 2", &[]),
        pack("Fragment Shader Word 3", &[]),
    ]);
    let record = record.concat();
    write(RECORDS, &record);
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(rel(VS_WORDS), if layered { 6 } else { 5 })
        .ppp((RECORDS, record.len() as u64 / 4));
    if lines.is_some() {
        s.draw(1, vertices.len() as u64, 0);
    } else {
        s.draw(6, 3, 0);
    }
    s.terminate();
    write(STREAM, &s.words);
    scene
}

/// GZ31k: the triangle scene's one triangle (clip x -0.5 to 0.5, y -0.5
/// to 0.5), its vertex shader Mesa's `pos2` with `st_var r8, 5` after the
/// position's x: the x of each vertex is the distance of user clip plane
/// 0, the UVS index after the point size, which the `Output Select` names
/// when `clip` holds. Without it, index 5 is outside the UVS of 5 and the
/// shader is Mesa's own.
fn clip_distance_scene(clip: bool) -> Scene {
    raster_scene(clip, 0, 15, (0, 0), 0.0)
}

/// [`clip_distance_scene`] with the front `Fragment face` word's `Polygon
/// mode` `polygon` and `Line width` `width`, the `Cull` word's `Depth
/// clip` and `Depth clamp` `depth`, and every vertex at clip z `z`
/// (GZ31k).
fn raster_scene(clip: bool, polygon: u64, width: u64, depth: (u64, u64), z: f32) -> Scene {
    let vertices = [[-0.5, -0.5], [0.5, -0.5], [0.0, 0.5]];
    if !clip && polygon == 0 && width == 15 && depth == (0, 0) && z == 0.0 {
        return triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    }
    let cull = [("Depth clip", depth.0), ("Depth clamp", depth.1)];
    cull_scene(&vertices, clip, (polygon, width), &cull, None, z)
}

/// The triangle `vertices` drawn once under a `Cull` word of the fields
/// `cull`, with a `W Clamp` word of `w_clamp` when one is given; the rest
/// as [`raster_scene`]'s, with `face` its polygon mode and line width.
fn cull_scene(
    vertices: &[[f32; 2]; 3],
    clip: bool,
    (polygon, width): (u64, u64),
    cull: &[(&str, u64)],
    w_clamp: Option<f32>,
    z: f32,
) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let scene = triangle_scene(vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let rel = |va: u64| va - fuzzing::UVA;
    // Mesa's `pos2` writes the clip z from its uniform `clip_z`.
    let (_, p) = tri_program("pos2");
    let half = p["clip_z"].as_u64().unwrap();
    write(VS_UNIFORMS + 2 * half, &z.to_bits().to_le_bytes());
    if clip {
        let (code, p) = tri_program("pos2");
        assert!(p["main_disasm"].as_str().unwrap().contains("12: 11208080"));
        // `st_var r8, 0` ends at byte 0x16.
        let mut code = code;
        code.splice(0x16..0x16, [0x11, 0x20, 0x85, 0x80]); // st_var r8, 5
        assert!(code.len() as u64 <= FS_CODE - VS_CODE);
        write(VS_CODE, &code);
    }
    let f = |v: f32| u64::from(v.to_bits());
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    let mut flags = vec![
        ("Fragment control", 1),
        ("Fragment front face", 1),
        ("Fragment back face", 1),
        ("Depth bias/scissor", 1),
        ("Viewport", 1),
        ("Viewport count", 1),
        ("Cull", 1),
        ("Fragment shader", 1),
    ];
    if clip {
        flags.push(("Output select", 1));
    }
    if w_clamp.is_some() {
        flags.push(("W clamp", 1));
    }
    let mut record = vec![
        header(&flags),
        pack("Fragment control", &[("Scissor enable", 1)]),
        pack(
            "Fragment face",
            &[
                ("Depth function", 7),
                ("Disable depth write", 1),
                ("Polygon mode", polygon),
                ("Line width", width),
            ],
        ),
        pack(
            "Fragment face",
            &[("Depth function", 7), ("Disable depth write", 1)],
        ),
        pack("Depth bias/Scissor", &[("Scissor", 0)]),
        pack("Viewport control", &[]),
        pack(
            "Viewport",
            &[
                ("Translate X", f(w / 2.0)),
                ("Scale X", f(w / 2.0)),
                ("Translate Y", f(h / 2.0)),
                ("Scale Y", f(h / 2.0)),
                ("Translate Z", f(0.5)),
                ("Scale Z", f(0.5)),
            ],
        ),
    ];
    if let Some(least) = w_clamp {
        record.push(pack("W Clamp", &[("W Clamp", f(least))]));
    }
    if clip {
        record.push(pack(
            "Output Select",
            &[("Point size", 1), ("Clip distance plane 0", 1)],
        ));
    }
    record.extend([
        pack("Cull", &[&[("Flat shading vertex", 3)], cull].concat()),
        pack("Fragment Shader Word 0", &[("Uniform register count", 64)]),
        pack("Fragment Shader Word 1", &[("Pipeline", rel(FS_WORDS))]),
        pack("Fragment Shader Word 2", &[]),
        pack("Fragment Shader Word 3", &[]),
    ]);
    let record = record.concat();
    write(RECORDS, &record);
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(rel(VS_WORDS), if clip { 6 } else { 5 })
        .ppp((RECORDS, record.len() as u64 / 4));
    s.draw(6, 3, 0);
    s.terminate();
    write(STREAM, &s.words);
    scene
}

/// Whether the pixel at (`x`, `y`) of `scene`, a triangle in the scene's
/// uniform colour, is the triangle's; it is the clear colour if not.
fn drawn_at(scene: &Scene, (x, y): (u32, u32)) -> bool {
    let got = pixel_at(scene, x, y);
    let drawn = near(got, TRI_COLOUR);
    assert!(drawn || near(got, COLOUR), "({x}, {y}): {got:?}");
    drawn
}

/// G51 (card #2938, Q17 = O1), TR: bit 5 of the `Cull` word clamps the w
/// that enters the viewport transform to the `W Clamp` word (PowerVR's
/// `wclampen`). Every vertex of our own triangle has a w of 1, so a clamp
/// to 2 halves it about the viewport's centre, and a clamp to 0.5, or the
/// word without the bit, leaves it.
#[test]
fn bit_5_of_the_cull_word_clamps_the_w_of_the_viewport_transform() {
    let vertices = [[-0.8, -0.8], [0.8, -0.8], [0.0, 0.8]];
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    for (bit, least, halved) in [(1, 2.0, true), (1, 0.5, false), (0, 2.0, false)] {
        let cull = [("Clamp W", bit)];
        let scene = cull_scene(&vertices, false, (0, 15), &cull, Some(least), 0.0);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{notes:?}");
        let what = format!("bit {bit}, clamp {least}");
        assert!(drawn_at(&scene, at(0.0, 0.0)), "{what}");
        assert!(drawn_at(&scene, at(0.0, -0.3)), "{what}");
        assert_eq!(drawn_at(&scene, at(0.0, -0.65)), !halved, "{what}");
        assert_eq!(drawn_at(&scene, at(-0.6, -0.7)), !halved, "{what}");
        assert!(!drawn_at(&scene, at(0.0, 0.9)), "{what}");
    }
}

/// G51 (card #2938, Q17 = O1), TR: bit 6 of the `Cull` word takes the
/// positions as screen space (PowerVR's `pretransform`): each vertex of
/// our own triangle is the pixel it names whatever the viewport, its
/// corners lie outside the framebuffer, and a z past the depth range is not clipped.
/// Without the bit the same positions are clip coordinates, whose z is
/// clipped away.
#[test]
fn bit_6_of_the_cull_word_draws_positions_in_screen_space() {
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    // The half of the framebuffer on one side of its diagonal, by a
    // triangle whose corners all lie outside it.
    let vertices = [[-w, -h], [2.0 * w, -h], [2.0 * w, 2.0 * h]];
    for (bit, clamp) in [(1, 0), (1, 1), (0, 0)] {
        let cull = [("Pretransform", bit), ("Clamp W", clamp)];
        let least = (clamp == 1).then_some(1e-10);
        let scene = cull_scene(&vertices, false, (0, 15), &cull, least, 1.5);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{notes:?}");
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                // Inside where the centre is on the side of (w, 0).
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let edge = cx * h - cy * w;
                if edge.abs() < w {
                    continue;
                }
                assert_eq!(
                    drawn_at(&scene, (x, y)),
                    bit == 1 && edge > 0.0,
                    "bit {bit}, clamp {clamp}, ({x}, {y})"
                );
            }
        }
    }
}

/// GZ31k: a draw of a user clip distance on the host. The distance of
/// plane 0 is each vertex's x, so the host clips away the half of the
/// triangle left of x = 0 and draws the right; without the `Output
/// Select` the whole triangle is drawn.
#[test]
fn a_user_clip_distance_clips_the_triangle_where_it_is_negative() {
    let mut renderer = VulkanRenderer::new(clip_distance_scene(false).memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let (left, right, outside) = (at(-0.2, -0.25), at(0.2, -0.25), at(0.9, 0.9));
    for (clip, drawn, clear) in [
        (false, vec![left, right], vec![outside]),
        (true, vec![right], vec![left, outside]),
    ] {
        let scene = clip_distance_scene(clip);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "clip {clip}: {notes:?}");
        for (x, y) in drawn {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, TRI_COLOUR),
                "clip {clip}: drawn at ({x}, {y}): {got:?}"
            );
        }
        for (x, y) in clear {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, COLOUR),
                "clip {clip}: clear at ({x}, {y}): {got:?}"
            );
        }
    }
}

/// GZ31k: a draw of triangles in the polygon mode `Line` on the host
/// draws the triangle's edges, as wide as the `Line width` names, and
/// leaves its inside; in `Fill` the inside is drawn too.
#[test]
fn a_draw_in_the_polygon_mode_line_draws_the_edges_of_its_triangles() {
    let mut renderer = VulkanRenderer::new(
        raster_scene(false, 0, 15, (0, 0), 0.0).memory.clone(),
        node(),
    );
    if open(&mut renderer).is_none() {
        return;
    }
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    // The middle of the bottom edge, a pixel row inside it, the inside and
    // a point outside the triangle.
    let (edge, near_edge, inside, outside) =
        (at(0.0, -0.5), at(0.0, -0.47), at(0.0, -0.1), at(0.9, 0.9));
    // Fill; Line 4 pixels wide (63); Line 1 pixel wide.
    for (polygon, width, drawn, clear) in [
        (0, 15, vec![near_edge, inside], vec![outside]),
        (1, 63, vec![edge, near_edge], vec![inside, outside]),
        (1, 15, vec![], vec![near_edge, inside, outside]),
    ] {
        let scene = raster_scene(false, polygon, width, (0, 0), 0.0);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "mode {polygon}: {notes:?}");
        for (x, y) in drawn {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, TRI_COLOUR),
                "mode {polygon}, width {width}: drawn at ({x}, {y}): {got:?}"
            );
        }
        for (x, y) in clear {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, COLOUR),
                "mode {polygon}, width {width}: clear at ({x}, {y}): {got:?}"
            );
        }
    }
}

/// GZ31k: a triangle in front of the near plane (clip z -0.5) on the
/// host: a draw that clips its depth (the `Cull` word's `Depth clip`, and
/// a word of neither) draws none of it, and one that clamps instead
/// (`Depth clamp`, as Mesa writes a pipeline of `depthClipEnable` false)
/// draws it. Inside the planes both draw it.
#[test]
fn a_draw_that_clamps_its_depth_draws_what_a_depth_clip_removes() {
    let mut renderer = VulkanRenderer::new(
        raster_scene(false, 0, 15, (0, 0), 0.0).memory.clone(),
        node(),
    );
    if open(&mut renderer).is_none() {
        return;
    }
    let inside = (WIDTH / 2, 3 * HEIGHT / 8);
    for (depth, z, drawn) in [
        ((1, 0), -0.5, false),
        ((0, 0), -0.5, false),
        ((0, 1), -0.5, true),
        ((1, 0), 0.5, true),
        ((0, 1), 0.5, true),
    ] {
        let scene = raster_scene(false, 0, 15, depth, z);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{depth:?} at {z}: {notes:?}");
        let got = pixel_at(&scene, inside.0, inside.1);
        let want = if drawn { TRI_COLOUR } else { COLOUR };
        assert!(near(got, want), "{depth:?} at {z}: {got:?}");
    }
}

/// GZ28d: a draw of two viewports on the host. Its vertex shader's
/// viewport index (the high half of the layer and viewport word) picks
/// the viewport and with it the scissor, entry `index + 1` of the job's
/// array for viewport 1; a vertex shader that writes no such word draws
/// into viewport 0, as a draw of one viewport does.
#[test]
fn a_draw_of_two_viewports_lands_in_the_one_its_vertex_shader_names() {
    let mut renderer = VulkanRenderer::new(two_viewport_scene(None).memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    // The centre of the triangle in each half, a point of it in the
    // bottom half of the right, and a point outside it.
    let left = (WIDTH / 4, 3 * HEIGHT / 8);
    let right = (3 * WIDTH / 4, 3 * HEIGHT / 8);
    let right_low = (3 * WIDTH / 4, 5 * HEIGHT / 8);
    let corner = (WIDTH - 2, 2);
    for (word, drawn, clear) in [
        (None, vec![left], vec![right, right_low, corner]),
        // Layer 0, viewport 0.
        (Some(0), vec![left], vec![right, right_low, corner]),
        // Layer 0, viewport 1: scissored by entry 1 to the top half.
        (
            Some(0x0001_0000),
            vec![right],
            vec![left, right_low, corner],
        ),
        // GZ28l: viewport 2 of a draw of two, and viewport 64, past the 16
        // of the guest's drivers, both draw into viewport 0.
        (
            Some(0x0002_0000),
            vec![left],
            vec![right, right_low, corner],
        ),
        (
            Some(0x0040_0000),
            vec![left],
            vec![right, right_low, corner],
        ),
    ] {
        let scene = two_viewport_scene(word);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{word:?}: {notes:?}");
        for (x, y) in drawn {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, TRI_COLOUR),
                "{word:?}: drawn at ({x}, {y}): {got:?}"
            );
        }
        for (x, y) in clear {
            let got = pixel_at(&scene, x, y);
            assert!(near(got, COLOUR), "{word:?}: clear at ({x}, {y}): {got:?}");
        }
    }
}

/// GZ28l (N3 of #1948): the host's viewports of a draw whose vertex shader
/// writes the viewport are the draw's, then copies of its first viewport
/// and scissor up to 16, on a host with `multiViewport`; any other draw,
/// and a host without it, takes the draw's own.
#[test]
fn a_draw_that_writes_the_viewport_gives_the_host_its_first_past_its_count() {
    use super::draw::{MAX_VIEWPORTS, Viewport, pad_views};
    let vp = |x: f32| Viewport {
        x,
        y: 0.0,
        width: 8.0,
        height: 8.0,
        min_depth: 0.0,
        max_depth: 1.0,
    };
    let viewports = [vp(0.0), vp(8.0)];
    let scissors = [(0, 0, 8, 8), (8, 0, 4, 8)];
    let (v, s) = pad_views(&viewports, &scissors, true, Some(16));
    assert_eq!((v.len(), s.len()), (MAX_VIEWPORTS, MAX_VIEWPORTS));
    assert_eq!(v[..2], viewports);
    assert_eq!(s[..2], scissors);
    assert!(v[2..].iter().all(|x| *x == viewports[0]));
    assert!(s[2..].iter().all(|x| *x == scissors[0]));
    // A host of more than 16 takes 16, and the draw's count is kept when
    // it writes no viewport or the host has no multiViewport.
    assert_eq!(pad_views(&viewports, &scissors, true, Some(32)).0.len(), 16);
    for (writes, most) in [(false, Some(16)), (true, None)] {
        let (v, s) = pad_views(&viewports, &scissors, writes, most);
        assert_eq!((v, s), (viewports.to_vec(), scissors.to_vec()));
    }
}

/// GZ28d: the viewports and scissors of a draw as [`draw::views`] gives
/// them, with no host: viewport `i` reads scissor entry `index + i`, a
/// viewport of no area is one pixel under an empty scissor, and a draw
/// whose every scissor is empty draws nothing.
#[test]
fn the_views_of_a_draw_take_one_scissor_each_from_the_first_entry() {
    use super::{draw, vdm, zs};
    let vp = |x: f32, w: f32| vdm::Viewport {
        translate: [x + w / 2.0, 10.0, 0.0],
        scale: [w / 2.0, 10.0, 1.0],
    };
    let scissor = |i: u32| zs::Scissor {
        min_x: 10 * i,
        max_x: 10 * i + 5,
        min_y: 0,
        max_y: 20,
        min_z: 0.0,
        max_z: 1.0,
    };
    let mut asked = Vec::new();
    let (viewports, scissors) = draw::views(
        &[vp(0.0, 8.0), vp(8.0, 0.0), vp(16.0, 8.0)],
        Some(Some(3)),
        |i| {
            asked.push(i);
            Ok(scissor(i))
        },
        (100, 100),
    )
    .unwrap()
    .unwrap();
    assert_eq!(asked, vec![3, 5], "the no-area viewport reads no entry");
    assert_eq!(scissors, vec![(30, 0, 5, 20), (0, 0, 0, 0), (50, 0, 5, 20)]);
    assert_eq!(viewports.len(), 3);
    assert_eq!((viewports[0].x, viewports[0].width), (0.0, 8.0));
    assert_eq!((viewports[1].width, viewports[1].height), (1.0, 1.0));
    assert_eq!((viewports[2].x, viewports[2].width), (16.0, 8.0));
    // Without `Scissor enable`, each scissor is the framebuffer.
    let (_, scissors) = draw::views(
        &[vp(0.0, 8.0), vp(8.0, 8.0)],
        None,
        |_| unreachable!(),
        (40, 30),
    )
    .unwrap()
    .unwrap();
    assert_eq!(scissors, vec![(0, 0, 40, 30); 2]);
    // Every viewport of no area: nothing drawn.
    assert_eq!(
        draw::views(&[vp(0.0, 0.0)], None, |_| unreachable!(), (40, 30)).unwrap(),
        None
    );
    // `Scissor enable` with no index is refused by name.
    let err = draw::views(&[vp(0.0, 8.0)], Some(None), |_| unreachable!(), (40, 30)).unwrap_err();
    assert!(err.contains("no scissor index"), "{err}");
}

/// The loop of dEQP-GLES2's `for_constant_iterations.101_iterations_fragment`
/// as Mesa's compiler wrote it (the same bytes as `LOOP_101` of
/// `vmlab-hv-agx`'s `translate/kernel_tests.rs`): 101 passes of 9 steps,
/// over registers `r1` to `r5`, which leave `r2` to `r5` at zero.
const LOOP_101: [&[u8]; 12] = [
    &[0x62, 0x05, 0x00, 0x00, 0x00, 0x00],
    &[0x0e, 0x05, 0x42, 0x16, 0x00, 0x00, 0x00, 0x00],
    &[0x52, 0xac, 0x42, 0x52, 0x02, 0x01],
    &[0xfe, 0x08, 0x44, 0x88, 0x48, 0x00],
    &[0xfe, 0x10, 0x84, 0x88, 0x44, 0x00],
    &[0x7e, 0x08, 0x44, 0x88, 0x48, 0x00],
    &[0x2e, 0x11, 0x48, 0x86, 0x24, 0x10, 0x00, 0x00],
    &[0xfe, 0x12, 0x49, 0xa8, 0x48, 0x00],
    &[0xfe, 0x14, 0x89, 0xa8, 0x44, 0x00],
    &[0x7e, 0x12, 0x49, 0xa8, 0x44, 0x00],
    &[0x00, 0xc0, 0xc6, 0xff, 0xff, 0xff],
    &[0x52, 0x0e, 0x00, 0x00, 0x00, 0x00],
];

/// The triangle scene with [`LOOP_101`] ahead of Mesa's fragment shader of
/// the uniform colour, which then writes its colour as before.
fn looping_triangle_scene() -> Scene {
    looping_layers_scene(1)
}

/// The looping triangle drawn `layers` times over the same pixels in one
/// draw (#1908): overdraw of `layers` that the share of the render's
/// budget, which counts each pixel once a draw, does not see.
fn looping_layers_scene(layers: usize) -> Scene {
    let vertices: Vec<[f32; 2]> = [[-0.9, -0.8], [-0.1, -0.8], [-0.5, 0.8]].repeat(layers);
    let scene = triangle_scene_drawn(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()], true);
    let (code, _) = tri_program("uniform");
    let mut looped = LOOP_101.concat();
    looped.extend(code);
    scene
        .memory
        .write_slice(&looped, GuestAddress(more_phys(FS_CODE)))
        .unwrap();
    scene
}

/// #1889 on a device: a draw's fragment shader with a loop counts its
/// steps against its thread's budget. Under the first budgets the loop's
/// 909 steps fit, and the triangle is drawn in its colour. Under a budget
/// of 500 steps a thread (GD28 of GZ31y: set only by a test, a thread's
/// budget is otherwise a kernel thread's most) the loop's thread stops,
/// sets the status word, and the job is refused by name.
#[test]
fn a_draw_whose_fragment_shader_loops_past_its_budget_is_refused_by_name() {
    let scene = looping_triangle_scene();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let started = std::time::Instant::now();
    let notes = run_job(&scene, &mut renderer);
    eprintln!(
        "the looping draw's job took {:?} on the host",
        started.elapsed()
    );
    assert!(notes.is_empty(), "{notes:?}");
    let (x, y) = (
        ((-0.5f32 + 1.0) / 2.0 * WIDTH as f32) as u32,
        ((-0.3f32 + 1.0) / 2.0 * HEIGHT as f32) as u32,
    );
    let got = pixel_at(&scene, x, y);
    assert!(near(got, TRI_COLOUR), "inside at ({x}, {y}): {got:?}");
    renderer.set_draw_thread_steps(500);
    let scene = looping_triangle_scene();
    let started = std::time::Instant::now();
    let notes = run_job_to(&scene, &mut renderer, false);
    eprintln!("the refused job took {:?} on the host", started.elapsed());
    assert!(
        notes
            .iter()
            .any(|n| n
                .contains("a thread of draw 0 ran past its 500 steps of one submission (#1889)")),
        "{notes:?}"
    );
}

/// The bytes of the linear target of [`looping_layers_scene`] of
/// `layers` drawn under the whole budget of a render, pinned, in one run:
/// what a render of the same layers in parts must give (GD33 of GS1).
/// `None` with no device.
fn looping_layers_whole(layers: usize) -> Option<Vec<u8>> {
    let scene = looping_layers_scene(layers);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer)?;
    renderer.pin_render_steps(super::cdm::MAX_RENDER_STEPS);
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.last_render_runs(), Some(1));
    assert_eq!(
        renderer.last_render_parts(),
        None,
        "the whole render ran in parts"
    );
    Some(read(&scene, LINEAR, (STRIDE * HEIGHT) as usize))
}

/// [`looping_layers_scene`] of `layers` under the pinned `budget` of a
/// render (GD33 of GS1 on a device): the engine's notes, how many times
/// the render ran its draws, and the bytes of its linear target.
fn looping_layers_under(layers: usize, budget: u64, done: bool) -> (Vec<String>, u32, Vec<u8>) {
    let scene = looping_layers_scene(layers);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer).expect("the device opened once");
    renderer.pin_render_steps(budget);
    let notes = run_job_to(&scene, &mut renderer, done);
    let runs = renderer.last_render_runs().expect("the device is open");
    eprintln!(
        "GZ32v: {layers} layers under {budget} steps: {runs} runs, {:?} parts in the last",
        renderer.last_render_parts()
    );
    (
        notes,
        runs,
        read(&scene, LINEAR, (STRIDE * HEIGHT) as usize),
    )
}

/// GD28 of GZ31y on a device: a draw of few fragments whose loop passes
/// the old share of the render's budget by pixels and fits the render is
/// drawn. Under a render budget of 500 steps a pixel (3.5 million steps),
/// the share of a pixel was 500 steps, under the loop's 909, and refused
/// the job. Each thread now takes a kernel thread's most, and the one
/// layer of the looping triangle (about 1,100 pixels, 512 counted steps
/// each, under a million) is drawn in its colour. Sixteen layers over the
/// same pixels count about 9 million steps, past the render's budget,
/// and the count refuses the whole render. GZ32l: the render, which stores
/// nothing, then runs in parts (GD30), each sized for twice the steps of
/// one thread, which the overdraw of 16 passes: a part of rows across the
/// triangle is refused by the count (GR26). GZ32v (GD33 of GS1): the
/// render then starts again in smaller parts, and is drawn with the bytes
/// of the whole budget. The budget is pinned, so that the parts do not
/// depend on the host's speed.
#[test]
fn a_draw_of_few_fragments_past_the_old_share_is_drawn_and_one_past_the_count_is_drawn_in_smaller_parts()
 {
    let scene = looping_layers_scene(1);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let budget = u64::from(WIDTH * HEIGHT) * 500;
    renderer.set_render_steps(budget);
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let (x, y) = (
        ((-0.5f32 + 1.0) / 2.0 * WIDTH as f32) as u32,
        ((-0.3f32 + 1.0) / 2.0 * HEIGHT as f32) as u32,
    );
    let got = pixel_at(&scene, x, y);
    assert!(near(got, TRI_COLOUR), "inside at ({x}, {y}): {got:?}");
    let whole = looping_layers_whole(16).expect("the device opened once");
    let (notes, runs, bytes) = looping_layers_under(16, budget, true);
    assert!(notes.is_empty(), "{notes:?}");
    // The whole render, its first start in parts refused in a part, and
    // at least one start after it.
    assert!(
        (3..=1 + super::cdm::MAX_RENDER_STARTS).contains(&runs),
        "{runs} runs"
    );
    assert!(
        bytes == whole,
        "the sixteen layers in parts differ from the whole render"
    );
}

/// GD30 of GZ32l (design row GZ31t) on a device: a looping draw that
/// stores nothing and is past its render's budget runs whole, is refused
/// by the count, and runs again in parts by screen regions, each sized
/// from the most steps of one thread, and is drawn. Under a pinned budget
/// of 400,000 steps the one layer of the looping triangle (about 1,100
/// pixels of 512 counted steps, 560,000 in all) is past it whole, and a
/// part of rows holds it.
#[test]
fn a_looping_draw_past_its_renders_budget_is_drawn_in_parts_after_the_refusal() {
    let scene = looping_layers_scene(1);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.pin_render_steps(400_000);
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.last_render_runs(), Some(2));
    let parts = renderer.last_render_parts().expect("a render in parts");
    eprintln!("GZ32l: the looping triangle in {parts} parts");
    assert!(parts > 1 && parts < super::cdm::MAX_RENDER_PARTS, "{parts}");
    for (x, y) in [(-0.5f32, -0.3f32), (-0.3, -0.7), (-0.7, -0.7)] {
        let (px, py) = (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        );
        let got = pixel_at(&scene, px, py);
        assert!(near(got, TRI_COLOUR), "inside at ({px}, {py}): {got:?}");
    }
    let got = pixel_at(&scene, WIDTH - 2, HEIGHT - 2);
    assert!(near(got, COLOUR), "outside: {got:?}");
}

/// [`LOOP_101`] with its count's `iadd r1, r1.sx, 1` made `iadd r1,
/// r1.sx, 0` (the immediate of its second source, bit 28, cleared): `r1`
/// stays 0, under the `while`'s 101, and the loop never ends. A thread of
/// it runs until its budget of steps stops it.
fn endless_loop() -> Vec<u8> {
    let mut code = LOOP_101.concat();
    let iadd = LOOP_101[0].len();
    assert_eq!(&code[iadd..iadd + 4], &[0x0e, 0x05, 0x42, 0x16]);
    code[iadd + 3] = 0x06;
    code
}

/// The triangle of [`looping_triangle_scene`] with [`endless_loop`] in
/// its fragment shader, drawn under the scissor `[min x, min y, max x,
/// max y]`.
fn endless_triangle_scene(scissor: [u64; 4]) -> Scene {
    let vertices = [[-0.9, -0.8], [-0.1, -0.8], [-0.5, 0.8]];
    let scene = triangle_scene_drawn(&vertices, false, scissor, true);
    let (code, _) = tri_program("uniform");
    let mut looped = endless_loop();
    looped.extend(code);
    scene
        .memory
        .write_slice(&looped, GuestAddress(more_phys(FS_CODE)))
        .unwrap();
    scene
}

/// GZ32i (GU25's second half): one thread of a draw at up to a thread's
/// most steps, [`super::cdm::MAX_THREAD_STEPS`] (2^23). The fragment
/// shader loops forever, so each thread runs until its budget stops it:
/// under a scissor of one pixel and of 8 by 8 pixels inside the triangle,
/// at a tenth of 2^23 and then 2, 4, 6, 8 and 10 tenths, each job is
/// refused by one thread's budget, by name, and never by the render's
/// count, which the few fragments stay under. Each render's time on the
/// host and on the device is printed (`GZ32i` lines); the raising stops
/// after a render past [`super::cdm::SUBMISSION_BOUND_NS`]. No time is
/// asserted.
#[test]
fn one_thread_of_a_draw_at_up_to_a_threads_most_steps_is_stopped_by_its_own_budget() {
    one_thread_of_a_draw_at_its_budgets("GZ32i", endless_triangle_scene);
}

/// The loop of [`endless_loads_scene`] ahead of Mesa's fragment shader of
/// the uniform colour: `ldimm r1, 0`, then `r2` the index of the first
/// word of [`CHAIN`] and `dr4` the address [`USC_PAGE`], and a loop whose
/// head is [`endless_loop`]'s `iadd r1, r1.sx, 0`, whose `while r2, 0,
/// 1, ine` holds while the word loaded last is not 0, and whose body is
/// [`CHAIN_LOADS`] times `load r2, dr4, r2, i32, x`: each load's address
/// is the word the load before it read. The loop's `jmp_exec_any` goes
/// back to its head and `pop_exec` ends it, as in [`LOOP_101`].
fn chain_loop() -> Vec<u8> {
    let ldimm = |n: u8, bits: u32| {
        let b = bits.to_le_bytes();
        vec![0x62, 1 | (4 * n), b[0], b[1], b[2], b[3]]
    };
    let mut code = ldimm(1, 0);
    code.extend(ldimm(2, (CHAIN[0].0 / 4) as u32));
    code.extend(ldimm(4, USC_PAGE as u32));
    code.extend(ldimm(5, (USC_PAGE >> 32) as u32));
    let head = code.len();
    let endless = endless_loop();
    code.extend(&endless[LOOP_101[0].len()..LOOP_101[0].len() + LOOP_101[1].len()]);
    code.extend(WHILE_R2_NOT_ZERO);
    for _ in 0..CHAIN_LOADS {
        code.extend(LOAD_R2_AT_R2);
    }
    let back = (head as i64 - code.len() as i64) as i32;
    code.extend([0x00, 0xc0]);
    code.extend(back.to_le_bytes());
    code.extend(LOOP_101[11]);
    code
}

/// `while r2, 0, 1, ine`: [`LOOP_101`]'s `while r1, 101, 1, slt` with
/// its first source `r2` (bits 16 to 25), its second the immediate 0
/// (bits 28 to 37 and 40 and 41) and its condition `ine` (bits 13 to 15
/// and 8).
const WHILE_R2_NOT_ZERO: [u8; 6] = [0x52, 0x0d, 0x44, 0x02, 0x00, 0x00];

/// `load r2, dr4, r2, i32, x`: the word at `dr4 + 4 * r2`, the index
/// zero-extended, into `r2` (the layout of `vmlab-hv-agx`'s
/// `kernel_tests::STORE` with the opcode of a load).
const LOAD_R2_AT_R2: [u8; 8] = [0x05, 0x11, 0x48, 0x06, 0x00, 0xc0, 0x12, 0x00];

/// The loads of a pass of [`chain_loop`]: three, each with a place of its
/// own of `vmlab-hv-agx`'s `KEPT_PAGES` (four), and an odd count, so that
/// each load reads the other page of [`CHAIN`] than in the pass before
/// and walks the address table at every pass.
const CHAIN_LOADS: usize = 3;

/// The words of the chain (offset from [`USC_PAGE`], value): two words in
/// two pages, each the index (in words from [`USC_PAGE`]) of the other.
/// The first is past the scene's programs and buffers in the USC page, the
/// second at the end of the eighth page, past the tiled target, which
/// starts in the fifth.
const CHAIN: [(u64, u32); 2] = [(0x3f00, 0x7fc0), (7 * uat::PAGE + 0x3f00, 0xfc0)];

/// [`chain_loop`] decodes as its doc says: the four `ldimm`s, the head's
/// `iadd`, `while r2, 0, 1, ine`, the loads of `r2` at `dr4 + 4 * r2`, a
/// jump back to the head and `pop_exec`.
#[test]
fn the_chain_loop_decodes_as_its_doc_says() {
    use vmlab_hv_agx::isa::{Kind, Op, decode_one};
    let code = chain_loop();
    let mut at = 0;
    let mut ops = Vec::new();
    while at < code.len() {
        let ins = decode_one(&code, at).unwrap();
        eprintln!("{}", ins.disasm(at));
        match ins.op {
            Op::Load => {
                let (dest, base, index) = (ins.dests[0], ins.srcs[0], ins.srcs[1]);
                assert_eq!((dest.kind, dest.value, dest.size), (Kind::Reg, 4, 32));
                assert_eq!((base.kind, base.value, base.size), (Kind::Reg, 8, 64));
                assert_eq!((index.kind, index.value, index.sx), (Kind::Reg, 4, false));
                assert_eq!(ins.modifier("mask"), Some(1));
                assert_eq!(ins.modifier("shift"), Some(0));
                assert!(ins.disasm(at).contains("i32, x"), "{}", ins.disasm(at));
            }
            Op::WhileIcmp => {
                assert_eq!((ins.srcs[0].kind, ins.srcs[0].value), (Kind::Reg, 4));
                assert_eq!((ins.srcs[1].kind, ins.srcs[1].value), (Kind::Imm, 0));
                assert!(ins.disasm(at).ends_with("ine"), "{}", ins.disasm(at));
            }
            Op::JmpAny => {
                let offset = ins.immediate("offset").unwrap() as u32 as i32;
                assert_eq!(at as i64 + i64::from(offset), 24, "the head");
            }
            _ => {}
        }
        ops.push(ins.op);
        at += ins.len();
    }
    let mut want = vec![Op::Ldimm32; 4];
    want.extend([Op::Iadd, Op::WhileIcmp]);
    want.extend([Op::Load; CHAIN_LOADS]);
    want.extend([Op::JmpAny, Op::PopExec]);
    assert_eq!(ops, want);
}

/// The triangle of [`endless_triangle_scene`] with [`chain_loop`] in its
/// fragment shader in place of [`endless_loop`] (GZ32j), and the words of
/// [`CHAIN`] in guest memory.
fn endless_loads_scene(scissor: [u64; 4]) -> Scene {
    assert_eq!(uat::PAGE, 0x4000);
    assert_eq!(u64::from(CHAIN[0].1) * 4, CHAIN[1].0);
    assert_eq!(u64::from(CHAIN[1].1) * 4, CHAIN[0].0);
    let vertices = [[-0.9, -0.8], [-0.1, -0.8], [-0.5, 0.8]];
    let scene = triangle_scene_drawn(&vertices, false, scissor, true);
    let (code, _) = tri_program("uniform");
    let mut looped = chain_loop();
    looped.extend(code);
    write(&scene, FS_CODE, &looped);
    for (offset, value) in CHAIN {
        write(&scene, USC_PAGE + offset, &value.to_le_bytes());
    }
    scene
}

/// GZ32j (the open point of GZ32i): the same as
/// [`one_thread_of_a_draw_at_up_to_a_threads_most_steps_is_stopped_by_its_own_budget`]
/// with a fragment shader whose every step but two of a pass is a load
/// through the address table ([`chain_loop`]): each load's address is the
/// word the one before read, in the other page, so every load walks the
/// table and none can start before the one before it ends. The words
/// never read 0, so the loop ends only by the thread's budget; a chain
/// that broke would end it, and the job would not be refused. `GZ32j`
/// lines; no time is asserted. On RADV most renders of such a loop ended
/// at once with their pixel 0 (L5 of
/// `hv/docs/plans/phase-asahi/gz31-report/GZ32j.md`): the loop
/// read `r0l` before anything wrote it, which GZ32k (#2164) fixed in the
/// translation.
#[test]
fn one_thread_of_a_draw_whose_steps_load_through_the_address_table_is_stopped_by_its_own_budget() {
    one_thread_of_a_draw_at_its_budgets("GZ32j", endless_loads_scene);
}

/// The draw of `scene` under a scissor of one pixel and of 8 by 8 pixels
/// inside the triangle, at a tenth of [`super::cdm::MAX_THREAD_STEPS`] and
/// then 2, 4, 6, 8 and 10 tenths, each refused by one thread's budget, by
/// name, and never by the render's count; a line `label` a render with
/// its time, and the raising stops after a render past
/// [`super::cdm::SUBMISSION_BOUND_NS`].
fn one_thread_of_a_draw_at_its_budgets(label: &str, scene: fn([u64; 4]) -> Scene) {
    let (x, y) = (
        u64::from(((-0.5f32 + 1.0) / 2.0 * WIDTH as f32) as u32),
        u64::from(((-0.3f32 + 1.0) / 2.0 * HEIGHT as f32) as u32),
    );
    for side in [1u64, 8] {
        for tenths in [1u64, 2, 4, 6, 8, 10] {
            let steps = super::cdm::MAX_THREAD_STEPS * tenths / 10;
            let (left, top) = (x - side / 2, y - side / 2);
            let scene = scene([left, top, left + side, top + side]);
            let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
            if open(&mut renderer).is_none() {
                return;
            }
            renderer.set_render_steps(super::cdm::MAX_RENDER_STEPS);
            renderer.set_draw_thread_steps(steps);
            let notes = run_job_to(&scene, &mut renderer, false);
            let took = renderer.last_render_time().expect("the render ran");
            eprintln!(
                "{label}: {} fragments, a thread's budget of {steps} steps ({tenths} tenths of 2^23): {} us on the host, {} us on the device",
                side * side,
                took.host_ns / 1000,
                took.device_ns
                    .map_or_else(|| "no time".to_string(), |ns| (ns / 1000).to_string())
            );
            assert!(
                notes.iter().any(|n| n.contains(&format!(
                    "a thread of draw 0 ran past its {steps} steps of one submission (#1889)"
                ))),
                "{notes:?}"
            );
            assert!(!notes.iter().any(|n| n.contains("(#1908)")), "{notes:?}");
            if took.budget_ns() > super::cdm::SUBMISSION_BOUND_NS {
                break;
            }
        }
    }
}

/// #1908 on a device: overdraw. Under a render budget of 1,000 steps a
/// pixel, a thread's budget (a kernel thread's most since GD28 of GZ31y)
/// is past the loop's 909 steps, so no thread stops by its own budget. One
/// layer of the looping triangle (about 1,100 of the 7,000 pixels, 512
/// counted steps each) is drawn in its colour. 24 layers over the
/// same pixels in one draw count about 13.8 million steps, past the
/// render's 7 million, and the count refuses the whole render. GZ32l: it
/// then runs in parts, sized for one thread's steps and not for the
/// overdraw, and a part of rows across the triangle is refused by the
/// count (GR26). GZ32v (GD33 of GS1): the render starts again in smaller
/// parts, at most four starts, and the 24 layers are drawn with the
/// bytes of the whole budget. 96 layers pass even the parts of
/// the fourth start, sized for sixteen: the job is refused by the count
/// by name, after the whole render and four starts. The budgets are
/// pinned, so that they do not grow between the parts.
#[test]
fn overdraw_of_a_looping_draw_starts_again_in_smaller_parts_up_to_its_last_start() {
    let scene = looping_layers_scene(1);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let budget = u64::from(WIDTH * HEIGHT) * 1000;
    renderer.set_render_steps(budget);
    let started = std::time::Instant::now();
    let notes = run_job(&scene, &mut renderer);
    eprintln!("one layer took {:?} on the host", started.elapsed());
    assert!(notes.is_empty(), "{notes:?}");
    let (x, y) = (
        ((-0.5f32 + 1.0) / 2.0 * WIDTH as f32) as u32,
        ((-0.3f32 + 1.0) / 2.0 * HEIGHT as f32) as u32,
    );
    let got = pixel_at(&scene, x, y);
    assert!(near(got, TRI_COLOUR), "inside at ({x}, {y}): {got:?}");
    // The renderer reads the memory it was made with: the 24 layers
    // have a renderer of their own.
    let whole = looping_layers_whole(24).expect("the device opened once");
    let started = std::time::Instant::now();
    let (notes, runs, bytes) = looping_layers_under(24, budget, true);
    eprintln!("24 layers took {:?} on the host", started.elapsed());
    assert!(notes.is_empty(), "{notes:?}");
    assert!(
        (3..=1 + super::cdm::MAX_RENDER_STARTS).contains(&runs),
        "{runs} runs"
    );
    assert!(
        bytes == whole,
        "the 24 layers in parts differ from the whole render"
    );
    let (notes, runs, _) = looping_layers_under(96, budget, false);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("the threads of draw 0 ran past the")
                && n.contains("(#1908) in part")
                && n.contains("at the last of its 4 starts in parts (MAX_RENDER_STARTS, GD33)")),
        "{notes:?}"
    );
    assert!(!notes.iter().any(|n| n.contains("(#1889)")), "{notes:?}");
    assert_eq!(runs, 1 + super::cdm::MAX_RENDER_STARTS);
}

/// The scissor that the draw names clips it: the left half of the
/// framebuffer only.
#[test]
fn the_scissor_of_a_draw_clips_it() {
    let vertices = [[-0.9, -0.9], [0.9, -0.9], [0.0, 0.9]];
    let scene = triangle_scene(
        &vertices,
        false,
        [0, 0, u64::from(WIDTH / 2), HEIGHT.into()],
    );
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let y = HEIGHT / 4;
    let got = pixel_at(&scene, WIDTH / 2 - 8, y);
    assert!(near(got, TRI_COLOUR), "left: {got:?}");
    let got = pixel_at(&scene, WIDTH / 2 + 8, y);
    assert!(near(got, COLOUR), "right: {got:?}");
}

/// GZ18, GD15: the triangle scene's two triangles drawn by indirect index
/// lists, whose words the walk reads from guest memory when the fragment job
/// runs: the left one by a direct draw of four words, the right one by an
/// indexed draw of five whose first index moves past a word, from 32-bit
/// indices with restart in a list as Mesa's geometry kernels write them,
/// the vertices before each restart dropped; and a third draw of no
/// instances, which draws nothing. Both triangles are drawn, the middle
/// stays the clear colour, and the job has two host draws.
#[test]
fn indirect_index_lists_draw_from_the_words_they_name() {
    const WORDS: u64 = USC_PAGE + 0x2300;
    const INDICES: u64 = USC_PAGE + 0x2400;
    const R: u32 = u32::MAX;
    use super::vdm_tests::{Stream, pack};
    let vertices = [
        [-0.9, -0.8],
        [-0.1, -0.8],
        [-0.5, 0.8],
        [0.1, -0.8],
        [0.5, 0.8],
        [0.9, -0.8],
    ];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let words = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|v| v.to_le_bytes()).collect() };
    write(WORDS, &words(&[3, 1, 0, 7]));
    write(WORDS + 0x10, &words(&[8, 1, 1, 0, 7]));
    write(WORDS + 0x30, &words(&[3, 0, 0, 7]));
    write(INDICES, &words(&[9, 0, 1, R, 3, 4, 5, 2, R]));
    // The stream of `triangle_scene` up to its draws: the barrier, the
    // vertex shader's state of 24 bytes and the PPP state.
    let mut s = Stream::new();
    s.push(&read(&scene, STREAM, 36));
    let indirect = |s: &mut Stream, va: u64, indexed: bool| {
        let mut head = vec![("Primitive", 6), ("Indirect buffer present", 1)];
        if indexed {
            head.extend([
                ("Index buffer hi", INDICES >> 32),
                ("Restart enable", 1),
                ("Index size", 2),
                ("Index buffer size present", 1),
                ("Index buffer present", 1),
            ]);
        }
        s.push(&pack("Index List", &head));
        if indexed {
            s.push(&pack(
                "Index List: Buffer lo",
                &[("Buffer lo", INDICES & 0xffff_ffff)],
            ));
        }
        s.push(&pack(
            "Index List: Indirect buffer",
            &[("Address hi", va >> 32), ("Address lo", va & 0xffff_ffff)],
        ));
        if indexed {
            s.push(&pack("Index List: Buffer size", &[("Size", 36)]));
        }
    };
    s.push(
        &[
            pack("VDM State", &[("Restart index present", 1)]),
            pack("VDM State Restart Index", &[("Value", R.into())]),
        ]
        .concat(),
    );
    indirect(&mut s, WORDS, false);
    indirect(&mut s, WORDS + 0x10, true);
    indirect(&mut s, WORDS + 0x30, false);
    s.terminate();
    write(STREAM, &s.words);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let timing = renderer.timing().unwrap();
    assert_eq!(timing.draws, 2);
    eprintln!(
        "GU12: {} indirect draws, walk and translation {} us, render pass and write-back {} us",
        timing.draws,
        timing.translate_ns / 1000,
        timing.render_ns / 1000
    );
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    for (x, y) in [at(-0.5, -0.3), at(-0.5, 0.2), at(0.5, -0.3), at(0.5, 0.2)] {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, TRI_COLOUR), "inside at ({x}, {y}): {got:?}");
    }
    for (x, y) in [at(0.0, 0.0), at(-0.95, 0.9), at(0.95, 0.9)] {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, COLOUR), "outside at ({x}, {y}): {got:?}");
    }
}

/// What the renderer does not draw yet is refused by name before the device
/// opens, and the job takes a channel error with nothing written (GD8): a
/// quad, which has no host topology.
#[test]
fn a_draw_outside_gz7c_is_refused_by_name() {
    let vertices = [[-0.9, -0.9], [0.9, -0.9], [0.0, 0.9]];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    // The draw's primitive: quads.
    let index_list = super::vdm_tests::pack(
        "Index List",
        &[
            ("Primitive", 0xe),
            ("Index count present", 1),
            ("Instance count present", 1),
            ("Start present", 1),
        ],
    );
    let mut s = super::vdm_tests::Stream::new();
    s.barrier(false).vertex_shader(VS_WORDS - fuzzing::UVA, 5);
    // The index list follows the VDM state and the PPP block of 8 bytes.
    let at = STREAM + s.words.len() as u64 + 8;
    scene
        .memory
        .write_slice(&index_list, GuestAddress(more_phys(at)))
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes.iter().any(|n| n.contains("draw 0: a draw of quads")),
        "{notes:?}"
    );
    let image = read(&scene, LINEAR, 4);
    assert_eq!(image, [0xee; 4], "nothing is written");
}

// ---------------------------------------------------------------------
// GZ9b: varyings, depth and blending in the draws.

/// Where the blended scene's second vertex shader, its uniforms, the
/// coefficient binding table and the interleaved vertex buffer are, past
/// the triangle scene's; the depth buffer is in the pages of the tiled
/// target, which the scene does not store.
const VS2_WORDS: u64 = USC_PAGE + 0x2200;
const VS2_UNIFORMS: u64 = USC_PAGE + 0x2300;
const CF_TABLE: u64 = USC_PAGE + 0x2400;
const COLOURED: u64 = USC_PAGE + 0x2800;
const DEPTH: u64 = TILED;

/// A vertex of the blended scene: clip-space x and y, and its colour.
pub(super) type Vertex = ([f32; 2], [f32; 4]);

/// The blended scene's triangles: two of draw A at depth 0.25 that overlap
/// in the middle, each over the clear colour and the second over the
/// first, and one of draw B at depth 0.75 across the top of both and the
/// clear colour beside them. Colours change across each triangle, and are
/// half (A) or three quarters (B) opaque.
const A: [[Vertex; 3]; 2] = [
    [
        ([-0.9, -0.8], [1.0, 0.0, 0.0, 0.5]),
        ([0.3, -0.8], [1.0, 0.5, 0.0, 0.5]),
        ([-0.3, 0.8], [1.0, 0.0, 0.5, 0.5]),
    ],
    [
        ([-0.3, -0.8], [0.0, 1.0, 0.0, 0.5]),
        ([0.9, -0.8], [0.0, 1.0, 0.5, 0.5]),
        ([0.3, 0.8], [0.5, 1.0, 0.0, 0.5]),
    ],
];
const B: [Vertex; 3] = [
    ([-1.0, 0.1], [0.0, 0.0, 1.0, 0.75]),
    ([1.0, 0.1], [0.0, 0.25, 1.0, 0.75]),
    ([0.0, 0.98], [0.25, 0.0, 1.0, 0.75]),
];
const DEPTH_A: f32 = 0.25;
/// Draw A as a folded triangle strip (GZ11e L9): the first triangle of
/// [`A`], then the triangle of its second and third vertices and a fourth
/// inside it, which blends over the first. Its fragment shader reads the
/// tile, so the strip is drawn as its list.
const A_STRIP: [Vertex; 4] = [
    A[0][0],
    A[0][1],
    A[0][2],
    ([-0.3, -0.2], [0.0, 1.0, 0.0, 0.5]),
];

/// The triangles of the blended scene in the order they are drawn, each
/// with its depth: draw A as two triangles, or as [`A_STRIP`], then B.
fn blend_triangles(strip: bool) -> Vec<([Vertex; 3], f32)> {
    let a: Vec<[Vertex; 3]> = if strip {
        vec![
            [A_STRIP[0], A_STRIP[1], A_STRIP[2]],
            [A_STRIP[1], A_STRIP[2], A_STRIP[3]],
        ]
    } else {
        A.to_vec()
    };
    a.into_iter()
        .map(|t| (t, DEPTH_A))
        .chain([(B, DEPTH_B)])
        .collect()
}
const DEPTH_B: f32 = 0.75;

/// The scene of an RGBA8 linear target cleared by Mesa's background
/// program, with a vertex job whose stream draws [`A`] and then [`B`] with
/// Mesa's shaders of the corpus (`pos2_colour`, `smooth_blend`): the
/// colour a varying, blended over the tile by the epilog, under a depth
/// test of `LessOrEqual` that writes. The depth buffer is GPU-tiled 32-bit
/// float at [`DEPTH`], stored, and loaded when `load` (else cleared to 1).
fn blend_scene(load: bool) -> Scene {
    blend_scene_of(load, false)
}

/// [`blend_scene`] with draw A as the triangle strip [`A_STRIP`] when
/// `strip`.
fn blend_scene_of(load: bool, strip: bool) -> Scene {
    blend_scene_with(load, strip, None, true)
}

/// [`blend_scene_of`] with, when `bias` is given, a depth bias on both
/// draws: the one entry of the job's array, at [`SCISSORS`], whose
/// constant, slope scale and clamp `bias` gives (GZ25d); and with no
/// fragment shader in the PPP state unless `fragment_shader`.
fn blend_scene_with(
    load: bool,
    strip: bool,
    bias: Option<[f32; 3]>,
    fragment_shader: bool,
) -> Scene {
    let a: Vec<Vertex> = match strip {
        true => A_STRIP.to_vec(),
        false => A.iter().flatten().copied().collect(),
    };
    let primitive = if strip { 9 } else { 6 };
    blend_scene_drawn(load, &a, (primitive, 1), bias, fragment_shader)
}

/// [`blend_scene_with`] with the vertices `a` as draw A, a list (6) or a strip
/// (9) drawn as so many instances.
fn blend_scene_drawn(
    load: bool,
    a: &[Vertex],
    (primitive, instances): (u64, u64),
    bias: Option<[f32; 3]>,
    fragment_shader: bool,
) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let rel = |va: u64| va - fuzzing::UVA;
    let floats = |f: &[f32]| -> Vec<u8> { f.iter().flat_map(|v| v.to_le_bytes()).collect() };
    // The vertex buffer: x, y, r, g, b, a, 24 bytes a vertex.
    let vertices: Vec<Vertex> = a.iter().chain(&B).copied().collect();
    let a_count = a.len() as u64;
    let bytes: Vec<u8> = vertices
        .iter()
        .flat_map(|(p, c)| floats(&[p[0], p[1], c[0], c[1], c[2], c[3]]))
        .collect();
    write(COLOURED, &bytes);
    // The vertex shader of the corpus, and its uniforms for each draw (GZ7b
    // F5, F9; the oracle's line names the halves): the two vertex buffers,
    // the position's and the colour's bytes of the same buffer, their
    // clamps, the clip control coefficient, which is the depth of every
    // vertex (z 0, w 1), and the point size.
    let (code, p) = tri_program("pos2_colour");
    write(VS_CODE, &code);
    for (words, uniforms, depth) in [
        (VS_WORDS, VS_UNIFORMS, DEPTH_A),
        (VS2_WORDS, VS2_UNIFORMS, DEPTH_B),
    ] {
        let mut halves = [0u16; 32];
        let mut put32 = |half: u64, v: u32| {
            halves[half as usize] = v as u16;
            halves[half as usize + 1] = (v >> 16) as u16;
        };
        let base = p["vbo_base"].as_u64().unwrap();
        put32(base, COLOURED as u32);
        put32(base + 2, (COLOURED >> 32) as u32);
        let colour = p["colour_vbo_base"].as_u64().unwrap();
        put32(colour, (COLOURED + 8) as u32);
        put32(colour + 2, ((COLOURED + 8) >> 32) as u32);
        for c in p["clamp"].as_array().unwrap() {
            put32(c.as_u64().unwrap(), vertices.len() as u32 - 1);
        }
        put32(p["clip_z"].as_u64().unwrap(), depth.to_bits());
        put32(p["point_size"].as_u64().unwrap(), 1.0f32.to_bits());
        let bytes: Vec<u8> = halves.iter().flat_map(|h| h.to_le_bytes()).collect();
        write(uniforms, &bytes);
        write(
            words,
            &program_words(
                &[target::encode_uniform_word(0, 32, uniforms)],
                VS_CODE,
                0,
                None,
            ),
        );
    }
    // The fragment shader: no uniforms.
    let (code, p) = tri_program("smooth_blend");
    write(FS_CODE, &code);
    write(FS_WORDS, &program_words(&[], FS_CODE, 0, None));
    // The coefficient binding table as Mesa's GL driver links it
    // (`agx_link_varyings_vs_fs`): slot 0 is W, and the colour, at UVS
    // index 4, the first user slot, 1 when Z is not read.
    let cf = p["cf"].as_array().unwrap();
    assert_eq!(cf.len(), 2, "{cf:?}");
    let uvs = tri_program("pos2_colour").1["uvs_varyings"]
        .as_u64()
        .unwrap();
    let mut table = pack(
        "CF binding header",
        &[
            ("Number of 32-bit slots", 1 + 5),
            (
                "Number of coefficient registers",
                p["nr_cf"].as_u64().unwrap(),
            ),
        ],
    );
    for b in cf {
        let pos = b["slot"] == 0;
        table.extend(pack(
            "CF binding",
            &[
                ("Components", b["count"].as_u64().unwrap()),
                ("Shade model", if b["perspective"] == true { 7 } else { 3 }),
                ("Base slot", if pos { 0 } else { 1 + uvs - 4 }),
                ("Base coefficient register", b["cf_base"].as_u64().unwrap()),
            ],
        ));
    }
    write(CF_TABLE, &table);
    // The depth buffer: 0.5 everywhere when loaded, else a pattern the
    // store must replace.
    let fill = if load { 0.5f32.to_bits() } else { 0xeeee_eeee };
    // Page by page: the job's pages are in reverse order in RAM.
    for page in 0..4 {
        write(
            DEPTH + page * uat::PAGE,
            &fill.to_le_bytes().repeat(uat::PAGE as usize / 4),
        );
    }
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    let zls = pack(
        "ZLS Control",
        &[("Z Store", 1), ("Z Load", u64::from(load))],
    );
    scene.kwrite64(
        params + layout::fragment::ZLS_CTRL,
        u64::from_le_bytes(zls.try_into().unwrap()),
    );
    scene.kwrite64(params + layout::fragment::Z_STORE, DEPTH);
    if load {
        scene.kwrite64(params + layout::fragment::Z_LOAD, DEPTH);
    }
    scene.kwrite32(
        params + 0x348 + layout::fragment::BG_DEPTH,
        1.0f32.to_bits(),
    );
    // One PPP record: the depth test, no scissor, the viewport of the
    // framebuffer with depth = z, no culling, and the fragment shader with
    // its bindings.
    let f = |v: f32| u64::from(v.to_bits());
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    let face = pack("Fragment face", &[("Depth function", 3)]);
    if let Some([constant, slope, clamp]) = bias {
        write(
            SCISSORS,
            &pack(
                "Depth bias",
                &[
                    ("Depth bias", f(constant)),
                    ("Slope scale", f(slope)),
                    ("Clamp", f(clamp)),
                ],
            ),
        );
        scene.kwrite64(params + layout::fragment::DBIAS_BASE, SCISSORS);
    }
    let biased = u64::from(bias.is_some());
    let record = [
        header(&[
            ("Fragment control", 1),
            ("Fragment front face", 1),
            ("Fragment back face", 1),
            ("Depth bias/scissor", biased),
            ("Viewport", 1),
            ("Viewport count", 1),
            ("Cull", 1),
            ("Fragment shader", u64::from(fragment_shader)),
        ]),
        pack("Fragment control", &[("Depth bias enable", biased)]),
        face.clone(),
        face,
        if bias.is_some() {
            pack("Depth bias/Scissor", &[("Depth bias", 0)])
        } else {
            Vec::new()
        },
        pack("Viewport control", &[]),
        pack(
            "Viewport",
            &[
                ("Translate X", f(w / 2.0)),
                ("Scale X", f(w / 2.0)),
                ("Translate Y", f(h / 2.0)),
                ("Scale Y", f(h / 2.0)),
                ("Translate Z", f(0.0)),
                ("Scale Z", f(1.0)),
            ],
        ),
        pack("Cull", &[("Flat shading vertex", 3)]),
    ]
    .concat();
    let fragment_words = [
        pack(
            "Fragment Shader Word 0",
            &[
                ("Uniform register count", 64),
                ("CF binding count", cf.len() as u64),
            ],
        ),
        pack("Fragment Shader Word 1", &[("Pipeline", rel(FS_WORDS))]),
        pack("Fragment Shader Word 2", &[("CF bindings", rel(CF_TABLE))]),
        pack("Fragment Shader Word 3", &[]),
    ]
    .concat();
    let record = if fragment_shader {
        [record, fragment_words].concat()
    } else {
        record
    };
    write(RECORDS, &record);
    let outputs = p_uvs_size();
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(rel(VS_WORDS), outputs)
        .ppp((RECORDS, record.len() as u64 / 4))
        .draw_instances(primitive, a_count, 0, instances)
        .vertex_shader(rel(VS2_WORDS), outputs)
        .draw(6, 3, a_count)
        .terminate();
    write(STREAM, &s.words);
    scene.kwrite64(
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::VDM_CTRL_STREAM_BASE,
        STREAM,
    );
    scene
}

/// The outputs of `pos2_colour`'s UVS: the position, the colour and the
/// point size.
fn p_uvs_size() -> u64 {
    tri_program("pos2_colour").1["uvs_size"].as_u64().unwrap()
}

/// What a triangle covers at a pixel's centre: its barycentric weights,
/// `None` where the centre is too near an edge to say (GX5).
fn cover(t: &[Vertex; 3], x: u32, y: u32) -> Option<Option<[f32; 3]>> {
    let at = |v: &Vertex| {
        (
            (v.0[0] + 1.0) / 2.0 * WIDTH as f32,
            (v.0[1] + 1.0) / 2.0 * HEIGHT as f32,
        )
    };
    let (a, b, c) = (at(&t[0]), at(&t[1]), at(&t[2]));
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    let area = (b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1);
    let edge =
        |p: (f32, f32), q: (f32, f32)| ((q.0 - p.0) * (py - p.1) - (px - p.0) * (q.1 - p.1)) / area;
    let w = [edge(b, c), edge(c, a), edge(a, b)];
    // A pixel's distance from an edge, as a weight: within a pixel and a
    // half of an edge is too near.
    let near = w.iter().any(|wi| wi.abs() < 0.04);
    if near {
        None
    } else if w.iter().all(|wi| *wi > 0.0) {
        Some(Some(w))
    } else {
        Some(None)
    }
}

/// The reference of the blended scene (GX5): for each pixel whose centre
/// is away from every edge, the colour (rounded to 8 bits after each
/// blend, as the target holds it) and the depth, each triangle in order
/// under `LessOrEqual` from `depth`, the depth buffer's start.
fn blend_reference(depth: f32, strip: bool) -> Vec<Option<([f32; 4], f32)>> {
    let tris = blend_triangles(strip);
    let mut out = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let mut colour = COLOUR.map(|c| (c * 255.0).round() / 255.0);
            let mut z = depth;
            let mut sure = true;
            for (t, d) in &tris {
                match cover(t, x, y) {
                    None => sure = false,
                    Some(None) => {}
                    Some(Some(w)) if *d <= z => {
                        z = *d;
                        let mut src = [0.0; 4];
                        for (wk, v) in w.iter().zip(t.iter()) {
                            for (s, c) in src.iter_mut().zip(v.1) {
                                *s += wk * c;
                            }
                        }
                        let a = src[3];
                        for (c, s) in colour.iter_mut().zip(src) {
                            let v = s * a + *c * (1.0 - a);
                            *c = (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
                        }
                    }
                    Some(Some(_)) => {}
                }
            }
            out.push(sure.then_some((colour, z)));
        }
    }
    out
}

/// Check the blended scene against its reference: every sure pixel's colour
/// within two steps of each channel, and its stored depth exact. Returns
/// the pixels checked.
fn check_blend(scene: &Scene, depth: f32) -> usize {
    check_blend_of(scene, depth, false)
}

/// [`check_blend`] of [`blend_scene_of`].
fn check_blend_of(scene: &Scene, depth: f32, strip: bool) -> usize {
    let reference = blend_reference(depth, strip);
    let image = Target {
        index: 0,
        format: Format::R32Float,
        layout: Layout::GpuTiled,
        width: WIDTH,
        height: HEIGHT,
        address: DEPTH,
        view: target::View::PLAIN,
    };
    let zs = read(scene, DEPTH, image.span());
    let mut checked = 0;
    let mut wrong = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let Some((colour, z)) = reference[(y * WIDTH + x) as usize] else {
                continue;
            };
            checked += 1;
            let got = pixel_at(scene, x, y);
            let want = colour.map(|c| (c * 255.0).round() as u8);
            if got.iter().zip(want).any(|(g, w)| g.abs_diff(w) > 2) {
                wrong.push(format!("colour at ({x}, {y}): {got:?}, not {want:?}"));
            }
            let at = image.offset(x, y);
            let stored = f32::from_le_bytes(zs[at..at + 4].try_into().unwrap());
            if stored != z {
                wrong.push(format!("depth at ({x}, {y}): {stored}, not {z}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {checked} pixels wrong, the first: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
    checked
}

/// The seam of GZ9b on the host: Mesa's vertex shader writes a colour
/// varying that Mesa's fragment shader reads, smoothly interpolated, and
/// blends over the tile in its epilog (`ld_tile` through the input
/// attachment); two overlapping triangles of one draw blend over each
/// other (a primitive at a time), and a later, farther draw fails the
/// depth test over them and blends over the clear colour beside them. The
/// colours read back match the reference within two steps (GX5), and the
/// depth buffer stored in guest memory, cleared to the background's 1.0,
/// holds each triangle's depth.
#[test]
fn blended_depth_tested_triangles_of_smooth_colours_match_the_reference() {
    let scene = blend_scene(false);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    let checked = check_blend(&scene, 1.0);
    assert!(checked > (WIDTH * HEIGHT / 2) as usize, "{checked} pixels");
    eprintln!("GZ9b: {checked} pixels match the reference");
}

/// GZ11e L9 (F12 of `GZ11-REPORT.md`, weston's shell): draw A as a
/// folded triangle strip whose fragment shader reads the tile. The strip
/// is drawn as its list, a primitive at a time, so its second triangle
/// blends over its first, and the colours match the reference within two
/// steps.
#[test]
fn a_triangle_strip_that_reads_the_tile_blends_a_primitive_at_a_time() {
    let scene = blend_scene_of(false, true);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    let checked = check_blend_of(&scene, 1.0, true);
    assert!(checked > (WIDTH * HEIGHT / 2) as usize, "{checked} pixels");
    eprintln!("GZ11e L9: {checked} pixels match the reference");
}

/// The two triangles of a square with its corner at `x`, `y` and sides of
/// `side`, all in clip space, in the colours of the square's number `n`.
pub(super) fn blended_square(n: usize, x: f32, y: f32, side: f32) -> [Vertex; 6] {
    let k = |m: usize| ((n * 5 + m * 3) % 8) as f32 / 7.0;
    let [a, b, c, d] = [(0.0, 0.0), (side, 0.0), (0.0, side), (side, side)]
        .map(|(dx, dy)| ([x + dx, y + dy], [k(1), k(2) * (dx / side), k(3), 0.6]));
    [a, b, c, b, d, c]
}

/// The blended scene (card #3851) whose colours are linear on the screen, which is
/// what the general shader has: `vertices` in `instances` copies, then the
/// scene's second draw, or as `rectangles` of three corners each alone.
pub(super) fn linear_blend_scene(vertices: &[Vertex], instances: u64, rectangles: bool) -> Scene {
    use super::cmdbuf::by_name;
    use super::vdm_tests::{Stream, pack};
    let scene = blend_scene_drawn(false, vertices, (6, instances), None, true);
    // `iter r4_r5_r6_r7, cf1` in the place of that by the W in `cf0`.
    write(&scene, FS_CODE, &[0x21, 0x91, 0x01, 0, 0, 0, 0, 0]);
    let at = CF_TABLE + 8;
    let binding = read(&scene, at, 4);
    let entry = by_name("CF binding").unpack(&binding).unwrap();
    let kept = ["Components", "Base slot", "Base coefficient register"];
    let mut fields: Vec<_> = kept.iter().map(|f| (*f, entry.get(f))).collect();
    fields.push(("Shade model", 3));
    write(&scene, at, &pack("CF binding", &fields));
    if rectangles {
        let record = rectangle_record(&read(&scene, RECORDS, 4 * 32));
        let words = 1 + 1 + 2 + 2 + 1 + 6 + 1 + 4;
        write(&scene, RECORDS, &record[..4 * words]);
        let mut s = Stream::new();
        s.barrier(false)
            .vertex_shader(VS_WORDS - fuzzing::UVA, p_uvs_size())
            .ppp((RECORDS, words as u64))
            .draw(13, vertices.len() as u64, 0)
            .terminate();
        write(&scene, STREAM, &s.words);
    }
    scene
}

/// Card #3864: how the draw of [`blended_lines`] takes its varyings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LineColours {
    /// Linear on the screen, blended over the tile.
    Linear,
    /// The same, stored without a read of the tile.
    Stored,
    /// By the W of the vertices, blended.
    Perspective,
    /// Of the first vertex alone, stored.
    Flat,
}

/// The blended scene (card #3864) with `vertices` as lines, one by one or as a
/// `strip`, in `instances` copies and `width` sixteenths of a pixel wide, then the
/// scene's second draw.
pub(super) fn blended_lines(
    vertices: &[Vertex],
    (strip, instances, width): (bool, u64, u64),
    colours: LineColours,
) -> Scene {
    use super::cmdbuf::by_name;
    use super::vdm_tests::pack;
    let primitive = if strip { 3 } else { 1 };
    let scene = blend_scene_drawn(false, vertices, (primitive, instances), None, true);
    // Both faces, after the header and the fragment control.
    let face = [("Depth function", 3), ("Line width", width - 1)];
    write(&scene, RECORDS + 8, &pack("Fragment face", &face).repeat(2));
    // `iter r4_r5_r6_r7, cf1`, as in `linear_blend_scene`.
    let linear = [0x21, 0x91, 0x01, 0, 0, 0, 0, 0];
    let store = super::register_texture_tests::STORE;
    let (code, shade) = match colours {
        LineColours::Perspective => return scene,
        LineColours::Linear => (linear.to_vec(), 3),
        LineColours::Stored => ([&linear[..], &store].concat(), 3),
        LineColours::Flat => {
            // `ldcf r0_r1_r2, cf<1 + n>`, and the last of them as component `n`.
            let one = |n: u8| {
                let mov = super::register_call_tests::mov(4 + n, 2);
                [&[0xa1, 0x81, 1 + n, 0x40, 0, 0, 0, 0][..], &mov].concat()
            };
            let all = (0..4).flat_map(one).chain(store).collect();
            (all, 0)
        }
    };
    write(&scene, FS_CODE, &code);
    let at = CF_TABLE + 8;
    let binding = read(&scene, at, 4);
    let entry = by_name("CF binding").unpack(&binding).unwrap();
    let kept = ["Components", "Base slot", "Base coefficient register"];
    let mut fields: Vec<_> = kept.iter().map(|f| (*f, entry.get(f))).collect();
    fields.push(("Shade model", shade));
    write(&scene, at, &pack("CF binding", &fields));
    scene
}

/// G2654 (card #3682) on a device: the picture with a barrier only between
/// triangles that may touch is that with one before each triangle, for
/// triangles that lie apart, on each other, along a shared edge, at a shared
/// corner, less than a quad from each other, in several instances, and in a
/// strip over itself. The groups show that the triangles were not drawn one by
/// one where they need not be, and were where they must.
#[test]
fn triangles_without_a_barrier_between_them_give_the_same_picture() {
    let squares = |places: &[(f32, f32)], side: f32| -> Vec<Vertex> {
        let square = |(n, (x, y)): (usize, &(f32, f32))| blended_square(n, *x, *y, side);
        places.iter().enumerate().flat_map(square).collect()
    };
    let grid = |step: f32, side: f32| {
        let at = |n: usize| (-0.9 + step * (n % 4) as f32, -0.9 + step * (n / 4) as f32);
        squares(&(0..16).map(at).collect::<Vec<_>>(), side)
    };
    let pixel = 2.0 / WIDTH as f32;
    let apart = grid(0.45, 0.45 - 8.0 * pixel);
    let folded: Vec<Vertex> = (0..14)
        .map(|n| {
            let x = [-0.8, 0.8, 0.0][n % 3] + 0.01 * n as f32;
            let y = [-0.8, -0.7, 0.8][n % 3];
            let c = (n % 5) as f32 / 4.0;
            ([x, y], [c, 1.0 - c, 0.5, 0.5])
        })
        .collect();
    // The vertices of draw A, its primitive, its instances, and its groups
    // where the scene fixes them.
    type Scene = (&'static str, Vec<Vertex>, u64, u64, Option<usize>);
    let scenes: [Scene; 8] = [
        ("apart", apart.clone(), 6, 1, Some(2)),
        ("three instances", apart, 6, 3, Some(6)),
        ("a shared edge", grid(0.4, 0.4), 6, 1, None),
        (
            "a shared corner",
            squares(&[(-0.8, -0.8), (-0.4, -0.4), (0.0, 0.0), (0.4, 0.4)], 0.4),
            6,
            1,
            None,
        ),
        ("a pixel between", grid(0.4, 0.4 - pixel), 6, 1, None),
        ("half on each other", grid(0.2, 0.4), 6, 1, None),
        (
            "one place",
            squares(&[(-0.5, -0.5); 6], 1.0),
            6,
            1,
            Some(12),
        ),
        ("a strip over itself", folded, 9, 1, Some(12)),
    ];
    for (what, vertices, primitive, instances, groups) in scenes {
        let run = |few: u32| {
            let scene = blend_scene_drawn(false, &vertices, (primitive, instances), None, true);
            let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
            open(&mut renderer)?;
            renderer.set_few_triangles(few);
            let notes = run_job(&scene, &mut renderer);
            assert!(notes.is_empty(), "{what}: {notes:?}");
            let picture = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
            Some((picture, renderer.last_groups()))
        };
        let Some((want, _)) = run(u32::MAX) else {
            return;
        };
        let (got, measured) = run(0).expect("the device opened once");
        eprintln!("G2654: {what}: groups and triangles {measured:?}");
        assert!(want == got, "{what}: the picture is another one");
        let Some(measured) = measured else {
            continue;
        };
        let (made, triangles) = measured.expect("a measured render");
        // Draw B is one triangle more.
        let of_a = match primitive {
            6 => vertices.len() / 3 * instances as usize,
            _ => vertices.len() - 2,
        };
        assert_eq!(triangles, of_a + 1, "{what}");
        if let Some(groups) = groups {
            assert_eq!(made, groups + 1, "{what}");
        }
    }
}

/// A depth buffer the job loads: 0.5 everywhere, so draw A (0.25) passes
/// and draw B (0.75) fails everywhere, and the stored buffer keeps 0.5
/// where A did not draw.
#[test]
fn a_loaded_depth_buffer_tests_the_draws_and_is_stored_back() {
    let scene = blend_scene(true);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    check_blend(&scene, 0.5);
}

/// A compressed depth buffer whose metadata has no address is refused by
/// name before the device opens, with nothing written (GD8).
#[test]
fn a_compressed_depth_buffer_with_no_metadata_is_refused_by_name() {
    let scene = blend_scene(false);
    let zls = super::vdm_tests::pack(
        "ZLS Control",
        &[
            ("Z Store", 1),
            ("Z Store Compress", 1),
            ("Z Load Compress", 1),
        ],
    );
    scene.kwrite64(
        fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1 + layout::fragment::ZLS_CTRL,
        u64::from_le_bytes(zls.try_into().unwrap()),
    );
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("a compressed depth buffer whose metadata is at address 0")),
        "{notes:?}"
    );
    assert_eq!(read(&scene, LINEAR, 4), [0xee; 4], "nothing is written");
}

// ---------------------------------------------------------------------
// GZ14c: the dispatches of a compute job.

/// The GPU address of the buffer the kernels of the compute corpus write
/// (`vmlab-hv-agx/tests/corpus/cs.jsonl`, `OUT`), mapped onto two pages of
/// RAM in reverse order, so that a kernel's stores go page by page through
/// the address table.
pub(super) const OUT_VA: u64 = 0x10_0000_0000;
const OUT_PAGES: u64 = 2;
const OUT_L1: u64 = fuzzing::RAM + 0x100_0000;
pub(super) const OUT_L0: u64 = OUT_L1 + uat::PAGE;
const OUT_BACKING: u64 = fuzzing::RAM + 0x110_0000;
/// A word no kernel wrote.
pub(super) const UNWRITTEN: u32 = 0xdead_beef;
/// The compute job's stream, and its kernels' word lists and code, one
/// kernel to [`CS_KERNEL`] bytes, all in the scene's user pages.
const CS_STREAM: u64 = fuzzing::UVA + 2 * uat::PAGE;
pub(super) const CS_USC: u64 = fuzzing::UVA + 4 * uat::PAGE;
const CS_KERNEL: u64 = 0x400;

pub(super) fn out_phys(va: u64) -> u64 {
    let page = (va - OUT_VA) / uat::PAGE;
    OUT_BACKING + (OUT_PAGES - 1 - page) * uat::PAGE + (va & (uat::PAGE - 1))
}

/// A kernel of the compute corpus by name: its code and main offset.
fn cs_program(name: &str) -> (Vec<u8>, u64) {
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/cs.jsonl"
    ));
    for line in text.lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        if p["name"] == name {
            assert_eq!(p["has_preamble"], false, "{name}");
            let code = p["code"].as_str().unwrap();
            let code = (0..code.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap())
                .collect();
            return (code, p["main_offset"].as_u64().unwrap());
        }
    }
    panic!("no {name} in the compute corpus");
}

/// The scene with `OUT` mapped and filled with [`UNWRITTEN`], and the
/// kernels of `names` each with its word list and code; the word list of
/// each, relative to the USC base, the context's first page.
pub(super) fn compute_scene(memory: GuestMemory, names: &[&str]) -> (Scene, Vec<u64>) {
    let scene = Scene::with_memory(memory);
    let lists = compute_into(&scene, names);
    (scene, lists)
}

/// [`compute_scene`]'s `OUT` and kernels in `scene`; the word lists.
pub(super) fn compute_into(scene: &Scene, names: &[&str]) -> Vec<u64> {
    let kernels: Vec<(String, Vec<u8>, u64)> = names
        .iter()
        .map(|name| {
            let (code, main) = cs_program(name);
            (name.to_string(), code, main)
        })
        .collect();
    compute_code_into(scene, &kernels)
}

/// [`compute_into`] of kernels given by their code and main offset.
pub(super) fn compute_code_into(scene: &Scene, kernels: &[(String, Vec<u8>, u64)]) -> Vec<u64> {
    let index = |va: u64, level: u32| (va >> (14 + 11 * level)) & 0x7ff;
    let entry = |at: u64, value: u64| scene.memory.write_obj(value, GuestAddress(at)).unwrap();
    entry(fuzzing::USER_L2 + index(OUT_VA, 2) * 8, OUT_L1 | 3);
    entry(OUT_L1 + index(OUT_VA, 1) * 8, OUT_L0 | 3);
    for page in 0..OUT_PAGES {
        let va = OUT_VA + page * uat::PAGE;
        entry(
            OUT_L0 + index(va, 0) * 8,
            (out_phys(va) & !(uat::PAGE - 1)) | 3 | (1 << 10),
        );
        let fill: Vec<u8> = (0..uat::PAGE / 4)
            .flat_map(|_| UNWRITTEN.to_le_bytes())
            .collect();
        scene
            .memory
            .write_slice(&fill, GuestAddress(out_phys(va)))
            .unwrap();
    }
    let mut lists = Vec::new();
    for (n, (name, code, main)) in kernels.iter().enumerate() {
        let (code, main) = (code.clone(), *main);
        let list_va = CS_USC + n as u64 * CS_KERNEL;
        let code_va = list_va + 0x40;
        assert!(code.len() as u64 <= CS_KERNEL - 0x40, "{name}");
        let mut list = vec![target::usc::SHADER, 0];
        list.extend_from_slice(&((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
        for (va, bytes) in [(list_va, &list), (code_va, &code)] {
            scene
                .memory
                .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
                .unwrap();
        }
        lists.push(list_va - fuzzing::UVA);
    }
    lists
}

/// Write `stream` as the compute job's stream, each launch at the offsets
/// `launches` pointed at the word list of its kernel.
pub(super) fn put_stream(scene: &Scene, mut stream: Vec<u8>, launches: &[(usize, u64)]) {
    use super::cdm_tests::pack;
    for (at, list) in launches {
        stream[at + 4..at + 8].copy_from_slice(&pack("CDM Launch Word 1", &[("Pipeline", *list)]));
    }
    scene
        .memory
        .write_slice(&stream, GuestAddress(fuzzing::user_phys(CS_STREAM)))
        .unwrap();
}

pub(super) fn compute_job() -> Job {
    Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream: CS_STREAM,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    }
}

/// The words of `OUT` as guest RAM holds them.
pub(super) fn out_words(scene: &Scene, n: usize) -> Vec<u32> {
    (0..n)
        .map(|i| {
            scene
                .memory
                .read_obj(GuestAddress(out_phys(OUT_VA + 4 * i as u64)))
                .unwrap()
        })
        .collect()
}

/// GD9, GD10 and GD4 on a device: a compute job of a direct launch of
/// Mesa's `two_stores` (`OUT[i] = i`, `OUT[65 + 2i] = i + 256` for 40
/// threads in groups of 8), its barrier, and an indirect launch of Mesa's
/// `single` whose three group counts are `OUT[1..4]`, the first launch's
/// stores. The second launch runs one group of one thread for each of 1 by
/// 2 by 3, each writing its group's number at its place in a grid of 5 by 3
/// by 2: so it ran only if its words were read after the first dispatch
/// finished, and its stores are over the first's only if it ran after it.
/// The stores reach guest RAM through each way of GZ1 and through the
/// copies of GD4's fallback, and no other word of the buffer is written.
#[test]
fn a_compute_job_dispatches_each_launch_and_an_indirect_one_reads_the_stores_before_it() {
    use super::cdm_tests::Stream;
    for mode in [ImportMode::Auto, ImportMode::HostPointer, ImportMode::Copy] {
        let (scene, lists) = compute_scene(memfd_memory(), &["two_stores", "single"]);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        let Some(imported) = open(&mut renderer) else {
            return;
        };
        eprintln!("{mode:?}: guest RAM {imported:?}");
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([40, 1, 1], [8, 1, 1]).barrier();
        let b = s.words.len();
        s.indirect_global(OUT_VA + 4, [1, 1, 1])
            .barrier()
            .terminate();
        put_stream(&scene, s.words.clone(), &[(a, lists[0]), (b, lists[1])]);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|e| panic!("{mode:?}: {e}"));
        let mut want = vec![UNWRITTEN; 2 * (uat::PAGE / 4) as usize];
        for i in 0..40u32 {
            want[i as usize] = i;
            want[65 + 2 * i as usize] = i + 0x100;
        }
        for (place, value) in [(0, 0), (5, 10), (15, 100), (20, 110), (30, 200), (35, 210)] {
            want[place] = value;
        }
        let got = out_words(&scene, want.len());
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            assert_eq!(g, w, "{mode:?}: OUT[{i}]");
        }
        assert_eq!(renderer.cached_kernels(), Some(2), "{mode:?}");
        // The same job again takes both pipelines from the cache (GD7).
        renderer.run(&compute_job(), &mut users).unwrap();
        assert_eq!(renderer.cached_kernels(), Some(2), "{mode:?}");
    }
}

/// GD10's guard on a device: a direct launch of Mesa's `linear` with a
/// global size of 200 threads in groups of 64 runs four groups, and the 56
/// threads past the global size store nothing.
#[test]
fn a_ragged_launch_stores_nothing_past_its_global_size() {
    use super::cdm_tests::Stream;
    let (scene, lists) = compute_scene(memfd_memory(), &["linear"]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([200, 1, 1], [64, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut users).unwrap();
    let got = out_words(&scene, 300);
    for (i, g) in got.iter().enumerate() {
        let want = if i < 200 { 3 * i as u32 + 7 } else { UNWRITTEN };
        assert_eq!(*g, want, "OUT[{i}]");
    }
}

/// A kernel of our own with `steps` selections, each with a store and a load
/// by address (card #3180), in words of Mesa's compiler: r4 starts at
/// `3 * x + 7` and r5 at `limit`, and each step is `if r4 < r5 { OUT[x] = r4;
/// r1 = OUT[x]; r5 += 32 * r1 }; r4 += 32 * r5`. The last r4 goes to `OUT[x]`.
/// x is in r6: the low half of r0 is the count of the control flow.
fn branches(steps: usize, limit: u32) -> Vec<u8> {
    // imadd r<d>, ^r<a>.sx, 32, ^r<d>.sx
    let add32 = |d: u8, a: u8| {
        let (to, from, add) = (1 | (4 * d), 0xc0 | (2 * a), 0xc0 | (2 * d));
        [0x1e, to, from, 6, 2, add, 6, 0]
    };
    let ldimm = |n: u8, v: u32| [&[0x62, 1 | (4 * n)][..], &v.to_le_bytes()].concat();
    let store_r4 = [0x45, 0x21, 0xc4, 0x04, 0x00, 0xc0, 0x12, 0x00];
    let step = [
        &[0x52, 0x28, 0x48, 0xa2, 0x24, 0x00][..], // if r4, r5, 1, ult
        &store_r4,                                 // store r4, dr2, r6.sx, i32, x, a
        &[0x05, 0x09, 0xc4, 0x04, 0x00, 0xc0, 0x12, 0x00], // load r1, dr2, r6.sx, i32, x, a
        &[0x38, 0x00],                             // wait a
        &add32(5, 1),
        &[0x52, 0x0e, 0, 0, 0, 0], // pop_exec 1
        &add32(4, 5),
    ]
    .concat();
    [
        &[0xf2, 0x19, 0x10, 0x04][..], // mov $r6, thread_in_grid_x
        &[0x1e, 0x11, 0x4c, 0x36, 0x00, 0x07, 0x00, 0x00], // imadd r4, r6.sx, 3, 7
        &ldimm(5, limit),
        &ldimm(2, OUT_VA as u32),
        &ldimm(3, (OUT_VA >> 32) as u32),
        &step.repeat(steps),
        &store_r4,
        &[0x88, 0x00], // stop
    ]
    .concat()
}

/// What thread `x` of [`branches`] stores last.
fn branched(x: u32, steps: usize, mut limit: u32) -> u32 {
    let mut v = 3 * x + 7;
    for _ in 0..steps {
        if v < limit {
            limit = limit.wrapping_add(v.wrapping_mul(32));
        }
        v = v.wrapping_add(limit.wrapping_mul(32));
    }
    v
}

/// G2577 (card #3731), on a device: a kernel of our own stores the word `u2` that
/// its word list gives: a constant alone, the later of two constants, and a uniform
/// word in front of a constant or behind it. A real M1 stores the same.
#[test]
fn a_kernel_reads_the_constant_of_its_word_list() {
    use super::cdm_tests::Stream;
    use super::target_tests::constant;
    const CONSTANT: u32 = 0x1234_5678;
    const MEMORY: u32 = 0x9abc_def0;
    let ldimm = |n: u8, v: u32| [&[0x62, 1 | (4 * n)][..], &v.to_le_bytes()].concat();
    let code = [
        &[0xf2, 0x19, 0x10, 0x04][..], // mov $r6, thread_in_grid_x
        &ldimm(2, OUT_VA as u32),
        &ldimm(3, (OUT_VA >> 32) as u32),
        &[0x7e, 0x11, 0x84, 0x09, 0x80, 0x00], // mov r4, u2
        &[0x45, 0x21, 0xc4, 0x04, 0x00, 0xc0, 0x12, 0x00], // store r4, dr2, r6.sx, i32, x
        &[0x88, 0x00],                         // stop
    ]
    .concat();
    let scene = Scene::with_memory(memfd_memory());
    let lists = compute_code_into(&scene, &[("constant".to_string(), code, 0)]);
    let list = GuestAddress(fuzzing::user_phys(CS_USC));
    let mut head = [0u8; 10];
    scene.memory.read_slice(&mut head, list).unwrap();
    let at = CS_USC + CS_KERNEL;
    let memory = GuestAddress(fuzzing::user_phys(at));
    scene.memory.write_obj(MEMORY, memory).unwrap();
    let uniform = target::encode_uniform_word(4, 2, at).to_vec();
    let (constant, other) = (constant(4, CONSTANT), constant(4, !CONSTANT));
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let end = vec![target::usc::NO_PRESHADER, 0];
    for (words, want) in [
        (vec![&constant], CONSTANT),
        (vec![&other, &constant], CONSTANT),
        (vec![&uniform, &constant], MEMORY),
        (vec![&constant, &uniform], MEMORY),
    ] {
        let words: Vec<u8> = words.into_iter().flatten().copied().collect();
        let all = [&head[..], &words, &end].concat();
        scene.memory.write_slice(&all, list).unwrap();
        let mut s = Stream::new();
        s.first_barrier();
        let launch = s.words.len();
        s.direct([8, 1, 1], [8, 1, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(launch, lists[0])]);
        renderer.run(&compute_job(), &mut users).unwrap();
        assert_eq!(out_words(&scene, 8), [want; 8]);
    }
}

/// Stop G3121 (card #3731), on a device: two groups of 1x1x320, which each device
/// runs. Each thread stores its place in its group and its group.
#[test]
fn a_group_of_320_threads_in_z_runs_on_the_device() {
    use super::cdm_tests::Stream;
    let ldimm = |n: u8, v: u32| [&[0x62, 1 | (4 * n)][..], &v.to_le_bytes()].concat();
    let code = |special: u8| {
        [
            &[0xf2, 0x19, 0x12, 0x04][..], // mov $r6, thread_in_grid_z
            &ldimm(2, OUT_VA as u32),
            &ldimm(3, (OUT_VA >> 32) as u32),
            &[0xf2, 0x11, special, 0x00], // mov $r4, the register
            &[0x45, 0x21, 0xc4, 0x04, 0x00, 0xc0, 0x12, 0x00], // store r4, dr2, r6.sx, i32, x
            &[0x88, 0x00],                // stop
        ]
        .concat()
    };
    // thread_in_threadgroup_z and threadgroup_in_grid_z.
    let kernels = [50, 2].map(|sr| (format!("register {sr}"), code(sr), 0));
    let scene = Scene::with_memory(memfd_memory());
    let lists = compute_code_into(&scene, &kernels);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    for (list, want) in lists.into_iter().zip([|z: u32| z % 320, |z: u32| z / 320]) {
        let mut s = Stream::new();
        s.first_barrier();
        let launch = s.words.len();
        s.direct([1, 1, 640], [1, 1, 320]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(launch, list)]);
        renderer.run(&compute_job(), &mut users).unwrap();
        let out = out_words(&scene, 641);
        let places: Vec<u32> = (0..640).map(want).collect();
        assert_eq!(out[..640], places[..]);
        assert_eq!(out[640], UNWRITTEN);
    }
}

/// Card #3180, on a device: one job of three launches with a kernel each that
/// the renderer has not built, all three built at the first launch, and each
/// launch stores what its own kernel computes from the stores before it. The
/// last launch takes the first kernel again.
#[test]
fn the_new_kernels_of_one_job_store_what_they_compute() {
    use super::cdm_tests::Stream;
    let kernels = [(3, 60), (18, 60), (7, 1000)];
    let code: Vec<_> = kernels
        .iter()
        .map(|&(steps, limit)| (format!("branches {steps}"), branches(steps, limit), 0))
        .collect();
    let scene = Scene::with_memory(memfd_memory());
    let lists = compute_code_into(&scene, &code);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    for order in [&[0, 1, 2][..], &[0, 1, 2, 0]] {
        let mut s = Stream::new();
        s.first_barrier();
        let mut at = Vec::new();
        for &k in order {
            at.push((s.words.len(), lists[k]));
            // Fewer threads each time: a part of each launch's stores stays.
            s.direct([40 - 8 * at.len() as u32, 1, 1], [8, 1, 1])
                .barrier();
        }
        s.terminate();
        put_stream(&scene, s.words.clone(), &at);
        renderer.run(&compute_job(), &mut users).unwrap();
        assert_eq!(renderer.cached_kernels(), Some(3));
        for (x, got) in out_words(&scene, 32).into_iter().enumerate() {
            let last = order[(3 - x / 8).min(order.len() - 1)];
            let (steps, limit) = kernels[last];
            assert_eq!(got, branched(x as u32, steps, limit), "thread {x}");
        }
    }
}

/// Card #3942: one job with `launches` launches of each of 112 kernels, which are
/// one program in 112 sizes of thread group. Returns the scene, the renderer and
/// the translations.
fn job_of_many_kernels(program: &str, launches: usize) -> (Scene, VulkanRenderer, UserVm) {
    use super::cdm_tests::Stream;
    let (scene, lists) = compute_scene(memfd_memory(), &[program]);
    let renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut s = Stream::new();
    s.first_barrier();
    let mut at = Vec::new();
    for _ in 0..launches {
        for local in 1..=112 {
            at.push((s.words.len(), lists[0]));
            s.direct([8000, 1, 1], [local, 1, 1]).barrier();
        }
    }
    s.terminate();
    assert!(s.words.len() as u64 <= CS_USC - CS_STREAM);
    put_stream(&scene, s.words.clone(), &at);
    (scene, renderer, users)
}

/// Stop G3120, on a device: the first launches of such a job run while the
/// kernels of the others are not built yet, and every kernel is kept.
#[test]
fn the_launches_of_a_job_do_not_wait_for_all_of_its_kernels() {
    let (scene, mut renderer, mut users) = job_of_many_kernels("single", 1);
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.slow_kernels(std::time::Duration::from_millis(5));
    renderer.run(&compute_job(), &mut users).unwrap();
    assert!(renderer.kernels_left() > 0, "no launch ran before the rest");
    assert_eq!(renderer.cached_kernels(), Some(112));
    let first = out_words(&scene, 8000);
    renderer.run(&compute_job(), &mut users).unwrap();
    assert_eq!(out_words(&scene, 8000), first);
    assert_eq!(renderer.cached_kernels(), Some(112));
}

/// Stop G3120: the 112 launches of a job share the pools of their descriptor
/// sets, 32 in one, until the job waits, both where they run in one submission
/// and where each has its own as its threads can save themselves. The next job
/// stores the same.
#[test]
fn the_launches_of_a_job_share_their_descriptor_pools() {
    for (program, threads) in [("single", 112), ("loop", 8000)] {
        let (scene, mut renderer, mut users) = job_of_many_kernels(program, 1);
        if open(&mut renderer).is_none() {
            return;
        }
        for job in 1..=2 {
            renderer.run(&compute_job(), &mut users).unwrap();
            assert_eq!(renderer.set_pools(), Some(4 * job), "{program}");
            for (x, got) in (0..).zip(out_words(&scene, threads)) {
                let want = match program {
                    "loop" => (0..x & 15).map(|k| k ^ x).sum::<u32>(),
                    _ => x,
                };
                assert_eq!(got, want, "{program}: thread {x}");
            }
        }
    }
}

/// Stop G3120: the submissions of a job are recorded into one command buffer, one
/// after the other, where the launches are waited for together and where a launch
/// takes several submissions, as its threads save themselves.
#[test]
fn the_submissions_of_a_job_share_their_command_buffer() {
    for program in ["single", "loop"] {
        let (scene, mut renderer, mut users) = job_of_many_kernels(program, 1);
        if open(&mut renderer).is_none() {
            return;
        }
        renderer.set_step_budget(9);
        for job in 1..=2 {
            renderer.run(&compute_job(), &mut users).unwrap();
            assert_eq!(renderer.kernel_commands(), Some(job), "{program}");
            for (x, got) in (0..).zip(out_words(&scene, 112)) {
                let want = match program {
                    "loop" => (0..x & 15).map(|k| k ^ x).sum::<u32>(),
                    _ => x,
                };
                assert_eq!(got, want, "{program}: thread {x}");
            }
        }
        let resumed = renderer.resumed_submissions().unwrap();
        assert_eq!(resumed > 0, program == "loop", "{resumed} resumed");
    }
}

/// Card #3942: the time of such a job by part, with kernels that are new to the
/// renderer and again with them built: `loop` has a loop, so its threads can save
/// themselves, and `single` has none.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_a_job_of_many_kernels() {
    for program in ["single", "loop"] {
        let (_scene, mut renderer, mut users) = job_of_many_kernels(program, 4);
        if open(&mut renderer).is_none() {
            return;
        }
        for what in ["new kernels", "built", "built"] {
            let spent = super::spent::Spent::now();
            let started = std::time::Instant::now();
            renderer.run(&compute_job(), &mut users).unwrap();
            let (took, spent) = (started.elapsed(), spent.since());
            eprintln!(
                "{program}, {what}: {took:?}: {spent}; {}",
                renderer.kernel_parts()
            );
        }
    }
}

/// Card #3180: the time to translate and build kernels full of branches, the
/// shape whose build took 16 s at 128 branches of the Metal compiler's. Each
/// limit is a new module for the driver's cache on disk.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_the_build_of_a_kernel_full_of_branches() {
    use vmlab_hv_agx::{program::from_parts, translate};
    let scene = Scene::with_memory(memfd_memory());
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let now = std::time::SystemTime::now();
    let now = now.duration_since(std::time::UNIX_EPOCH).unwrap();
    for steps in [64, 128, 256] {
        let program = from_parts(&branches(steps, now.subsec_nanos()), None).unwrap();
        let bindings = translate::Bindings {
            local_size: [8, 1, 1],
            ..translate::Bindings::default()
        };
        let started = std::time::Instant::now();
        let t = translate::translate(&program, translate::Stage::Kernel, &bindings).unwrap();
        eprintln!(
            "{steps} steps, {} words: translated in {:?}, built in {:?}",
            t.spirv.len(),
            started.elapsed(),
            renderer.time_of_build(&t.spirv)
        );
    }
}

/// GZ28f on a device: Mesa's `linear` (`OUT[i] = 3i + 7`) with its value
/// taken through the thread's stack, the kernel of `vmlab-hv-agx`'s
/// `tests/stack.rs` in the encoding of Mesa's `agx_pack.c`: `stack_adjust
/// 16`, the value spilled as an `i32` at byte 4 and the place as an `i16`
/// at byte 2, both registers overwritten, the value filled from the offset
/// in a register and the place from the immediate, and their sum stored.
/// 16 threads in groups of 8 each store `4i + 7` only if their fills read
/// what their own spills wrote, in the stack of the host's private memory.
#[test]
fn a_kernel_that_spills_to_its_stack_stores_what_it_filled() {
    use super::cdm_tests::Stream;
    let code: Vec<u8> = [
        "b500010521800000", // stack_adjust 16
        "f2011004",         // mov $r0, thread_in_grid_x
        "f2051104",         // mov $r1, thread_in_grid_y
        "f2091204",         // mov $r2, thread_in_grid_z
        "8e05c2466c000000", // iadd $r1, ^r1.sx, ^r2.sx
        "9e01c28600c00603", // imadd $r0, ^r1.sx, 200, ^r0.sx
        "1e05403600070000", // imadd r1, r0.sx, 3, 7
        "b50a400500c01200", // stack_store r1, 4, i32, x, a
        "b501200500c01000", // stack_store r0l, 2, i16, x, a
        "620500000000",     // ldimm r1, 0
        "620904000000",     // ldimm r2, 4
        "350a400400c01200", // stack_load r1, r2.sx, i32, x, a
        "3511200500c01000", // stack_load r2l, 2, i16, x, a
        "8e05c2466c000000", // iadd $r1, ^r1.sx, ^r2.sx
        "620900000000",     // ldimm r2, 0
        "620d10000000",     // ldimm r3, 16
        "4509040400c01200", // store r1, dr2, r0.sx, i32, x, a
        "8800",             // stop
    ]
    .concat()
    .as_bytes()
    .chunks(2)
    .map(|h| u8::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap())
    .collect();
    let scene = Scene::with_memory(memfd_memory());
    let lists = compute_code_into(&scene, &[("spill".to_string(), code, 0)]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([16, 1, 1], [8, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut users).unwrap();
    let got = out_words(&scene, 64);
    for (i, g) in got.iter().enumerate() {
        let want = if i < 16 { 4 * i as u32 + 7 } else { UNWRITTEN };
        assert_eq!(*g, want, "OUT[{i}]");
    }
}

/// G42 on a device: the stack's `u8norm`, the kernel of `vmlab-hv-agx`'s
/// `tests/stack.rs` in short, on words of our own in the encoding of
/// Mesa's `agx_pack.c`. For each of 0, 1, a middle value, one below 0 and
/// one above 1, one thread fills a word of its stack, stores the float
/// into byte 1 of it as `u8norm`, and stores to `OUT` the word as an `i32`
/// (the byte, its three neighbours kept) and byte 1 loaded as `u8norm`.
/// That the stack converts as device memory does is inferred (TR).
#[test]
fn a_kernel_that_stores_u8norm_to_its_stack_converts_the_float_and_its_byte() {
    use super::cdm_tests::Stream;
    const FILL: u32 = 0xa5a5_a5a5;
    let bytes = |s: &str| -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    // `ldimm r<n>, <bits>`.
    let ldimm = |n: u8, bits: u32| {
        let mut code = vec![0x62, 1 | (4 * n)];
        code.extend(bits.to_le_bytes());
        code
    };
    let cases = [
        (0.0f32, 0u32),
        (1.0, 255),
        (0.25, 64),
        (-1.0, 0),
        (2.0, 255),
    ];
    let mut code = bytes("b500010521800000"); // stack_adjust 16
    code.extend(ldimm(2, 0));
    code.extend(ldimm(3, 16)); // dr2, the address of `OUT`
    for (k, (f, _)) in cases.iter().enumerate() {
        code.extend(ldimm(1, FILL));
        code.extend(bytes("b50a400500c01200")); // stack_store r1, 4, i32, x, a
        code.extend(ldimm(1, f.to_bits()));
        code.extend(bytes("b508500500c01600")); // stack_store r1, 5, u8norm, x, a
        code.extend(bytes("350a400500c01200")); // stack_load r1, 4, i32, x, a
        code.extend(ldimm(0, 2 * k as u32));
        code.extend(bytes("4509040400c01200")); // store r1, dr2, r0.sx, i32, x, a
        code.extend(bytes("3508500500c01600")); // stack_load r1, 5, u8norm, x, a
        code.extend(ldimm(0, 2 * k as u32 + 1));
        code.extend(bytes("4509040400c01200")); // store r1, dr2, r0.sx, i32, x, a
    }
    code.extend(bytes("8800")); // stop
    let scene = Scene::with_memory(memfd_memory());
    let lists = compute_code_into(&scene, &[("u8norm".to_string(), code, 0)]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([1, 1, 1], [1, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut users).unwrap();
    let got = out_words(&scene, 2 * cases.len() + 1);
    for (k, (f, byte)) in cases.iter().enumerate() {
        assert_eq!(got[2 * k], (FILL & !0xff00) | byte << 8, "{f}");
        // Vulkan's division is within 2.5 units in the last place.
        let back = f32::from_bits(got[2 * k + 1]);
        assert!((back - *byte as f32 / 255.0).abs() < 1e-6, "{f}: {back}");
    }
    assert_eq!(got[2 * cases.len()], UNWRITTEN);
}

/// #1882 on a device: a launch of more thread groups than
/// `cdm::first_part` gives runs as several submissions, each part from its
/// own first group. Mesa's `linear` (`OUT[i] = 3i + 7`) over 8,000 threads
/// in groups of 4 is 2,000 groups: every place is written once, by the
/// group that holds it, and no place past the global size.
#[test]
fn a_launch_of_many_groups_runs_in_parts_that_each_start_at_their_own_group() {
    use super::cdm_tests::Stream;
    let (scene, lists) = compute_scene(memfd_memory(), &["linear"]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    const THREADS: u32 = 8000;
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([THREADS, 1, 1], [4, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    assert!(u64::from(THREADS / 4) > super::cdm::first_part(4));
    renderer.run(&compute_job(), &mut users).unwrap();
    let words = (OUT_PAGES * uat::PAGE / 4) as usize;
    let got = out_words(&scene, words);
    for (i, g) in got.iter().enumerate() {
        let want = if i < THREADS as usize {
            3 * i as u32 + 7
        } else {
            UNWRITTEN
        };
        assert_eq!(*g, want, "OUT[{i}]");
    }
}

/// GZ28y on a device: a launch of more thread groups on an axis than the
/// host's `maxComputeWorkGroupCount` minimum of 65,535 (dEQP's
/// `precision_fconvert.f16_to_f32_size_1` launches 66,264 on axis 0) runs
/// in parts of at most that many on each axis, each from group 0 on the
/// host and from its own group in the kernel. Mesa's `atomic_noreturn`
/// (`OUT[i % 5] += i + 1`, `i` the thread's place `x + 200 y`) over groups
/// of one thread, 66,300 on axis x, then 2 by 66,000: each of the five
/// words holds the sum of its threads, so every thread ran once at its
/// own place.
#[test]
fn a_launch_of_more_groups_on_an_axis_than_the_host_runs_in_parts() {
    use super::cdm_tests::Stream;
    for global in [[66_300u32, 1, 1], [2, 66_000, 1]] {
        let (scene, lists) = compute_scene(memfd_memory(), &["atomic_noreturn"]);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct(global, [1, 1, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        assert!(global.iter().any(|&g| g > super::cdm::MAX_GROUPS));
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|e| panic!("{global:?}: {e}"));
        let mut want = [UNWRITTEN; 5];
        for y in 0..global[1] {
            for x in 0..global[0] {
                let i = x + 200 * y;
                want[(i % 5) as usize] = want[(i % 5) as usize].wrapping_add(i + 1);
            }
        }
        let got = out_words(&scene, 6);
        assert_eq!(got[..5], want, "{global:?}");
        assert_eq!(got[5], UNWRITTEN, "{global:?}");
    }
}

/// #1912 on a device: a thread whose loop runs past its budget of steps
/// saves itself and goes on in the next submission, where before the job
/// was refused (#1882). Mesa's `loop` of the compute corpus (thread `x`
/// sums `k ^ x` for `k` below `x & 15`, a pass of 9 steps) over 50 threads
/// in groups of 16, under a budget of 9 steps that does not grow: a thread
/// takes two passes a submission, so thread 15's loop of 16 passes, the
/// last the one that leaves it, goes on over eight submissions. Every place holds what the loop computes, no
/// place past the global size is written, and no job is refused.
/// GZ31o (M2): the same with `OUT` in GD4's copies, which the job's last
/// wait writes back though the launch left no command buffer to submit.
#[test]
fn a_loop_past_its_budget_of_steps_goes_on_in_the_next_submission() {
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        a_loop_goes_on_in_the_next_submission(mode);
    }
}

fn a_loop_goes_on_in_the_next_submission(mode: ImportMode) {
    use super::cdm_tests::Stream;
    let (scene, lists) = compute_scene(memfd_memory(), &["loop"]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.set_step_budget(9);
    const THREADS: u32 = 50;
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([THREADS, 1, 1], [16, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let started = std::time::Instant::now();
    renderer
        .run(&compute_job(), &mut users)
        .unwrap_or_else(|e| panic!("{e}"));
    let resumed = renderer.resumed_submissions().unwrap();
    eprintln!(
        "the job took {:?} on the host, {resumed} submissions resumed",
        started.elapsed()
    );
    assert!(resumed >= 7, "{mode:?}: {resumed} submissions resumed");
    let got = out_words(&scene, 64);
    for (i, g) in got.iter().enumerate() {
        let x = i as u32;
        let want = if x < THREADS {
            (0..x & 15).map(|k| k ^ x).sum()
        } else {
            UNWRITTEN
        };
        assert_eq!(*g, want, "{mode:?}: OUT[{i}]");
    }
}

/// Stop G3120: the launches of a job whose threads can save themselves share one
/// save area, which a larger launch alone makes anew, and a launch whose
/// threads did save themselves leaves it zeros for the next.
#[test]
fn the_launches_of_a_job_share_their_save_area() {
    use super::cdm_tests::Stream;
    let (scene, lists) = compute_scene(memfd_memory(), &["loop"]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    // The steps of a submission, and whether threads save themselves under them.
    for (steps, saves) in [(1 << 20, false), (9, true)] {
        renderer.set_step_budget(steps);
        let before = renderer.save_areas().unwrap().0;
        let resumed = renderer.resumed_submissions().unwrap();
        let mut s = Stream::new();
        s.first_barrier();
        let mut at = Vec::new();
        for threads in [50, 50, 33, 6400, 50] {
            at.push((s.words.len(), lists[0]));
            s.direct([threads, 1, 1], [16, 1, 1]).barrier();
        }
        s.terminate();
        put_stream(&scene, s.words.clone(), &at);
        renderer.run(&compute_job(), &mut users).unwrap();
        assert_eq!(renderer.resumed_submissions().unwrap() > resumed, saves);
        let (made, zeros) = renderer.save_areas().unwrap();
        assert_eq!((made - before, zeros), (2, true), "{steps} steps");
        for (x, got) in (0..).zip(out_words(&scene, 6400)) {
            assert_eq!(got, (0..x & 15).map(|k| k ^ x).sum::<u32>(), "thread {x}");
        }
    }
}

/// The cache of kernel pipelines has a limit (GR8, GD7): one kernel of as
/// many local sizes is as many pipelines, and past the limit the cache is
/// dropped and the job still runs.
#[test]
fn the_cache_of_kernel_pipelines_has_a_limit() {
    use super::cdm_tests::Stream;
    let (scene, lists) = compute_scene(memfd_memory(), &["single"]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut most = 0;
    for n in 1..=vulkan::MAX_KERNEL_PIPELINES as u32 + 6 {
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([n, 1, 1], [n, 1, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|e| panic!("job {n}: {e}"));
        let cached = renderer.cached_kernels().unwrap();
        assert!(cached <= vulkan::MAX_KERNEL_PIPELINES, "job {n}: {cached}");
        most = most.max(cached);
        // The one group of `n` threads: thread x writes its index at
        // place x.
        let got = out_words(&scene, n as usize);
        assert_eq!(got[n as usize - 1], n - 1, "job {n}");
    }
    assert_eq!(most, vulkan::MAX_KERNEL_PIPELINES);
}

/// GZ16 and GD14 on a device: Mesa's `read_write` kernel (`imgw` and an
/// `rw` load of one rgba32f image, `vmlab-hv-agx/tests/corpus/img.jsonl`)
/// over a 16 by 8 image in guest memory, GPU-tiled and imported, then
/// linear and through the copies of GD4's fallback. The kernel loads each
/// texel through the storage image it writes, so every texel comes back as
/// twice what the guest put there plus (x, y, 0.5, 1), read through GZ10's
/// conversion of the image's layout, and no byte of the page past the
/// image changes. GZ31o (M2): the same where the launch has a save area
/// (#1912) and so is submitted as it is recorded: the wait after it still
/// writes the image back.
#[test]
fn a_kernel_writes_an_image_back_in_its_layout() {
    use super::cdm_tests::{Stream, img_program};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Miptree, Shape, Tiling};
    use super::texture::{Dimension, Texture, encode_texture};
    for (tiling, mode, save) in [
        (Tiling::Gpu, ImportMode::Auto, false),
        (Tiling::Linear, ImportMode::Copy, false),
        (Tiling::Gpu, ImportMode::Auto, true),
        (Tiling::Linear, ImportMode::Copy, true),
    ] {
        let (scene, _) = compute_scene(memfd_memory(), &[]);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        if open(&mut renderer).is_none() {
            return;
        }
        if save {
            renderer.set_save_always();
        }
        let shape = Shape {
            tiling,
            element: Element::pixel(16),
            width: 16,
            height: 8,
            layers: 1,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: if tiling == Tiling::Linear {
                16 * 16 + 64
            } else {
                0
            },
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        };
        let tree = Miptree::new(shape).unwrap();
        assert!(tree.size <= uat::PAGE, "{tiling:?}");
        let texel = |x: u32, y: u32| [x as f32 + 0.25, y as f32, 1.0, 2.0];
        let mut host = vec![0u8; tree.host_size() as usize];
        for y in 0..8 {
            for x in 0..16 {
                let at = ((y * 16 + x) * 16) as usize;
                for (c, v) in texel(x, y).iter().enumerate() {
                    host[at + 4 * c..at + 4 * c + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        let read_page = |scene: &Scene| {
            let mut page = vec![0u8; uat::PAGE as usize];
            scene
                .memory
                .read_slice(&mut page, GuestAddress(out_phys(OUT_VA)))
                .unwrap();
            page
        };
        let mut page = read_page(&scene);
        tree.to_guest(&host, &mut page[..tree.size as usize]);
        scene
            .memory
            .write_slice(&page, GuestAddress(out_phys(OUT_VA)))
            .unwrap();
        let before = page.clone();
        // Image 0 of the GL driver: its texture descriptor at slot 0 and
        // its PBE descriptor at slot 1, in OUT's second page.
        let heap = OUT_VA + uat::PAGE;
        let tex = encode_texture(&Texture {
            dimension: Dimension::D2,
            channels: 0x38,
            kind: 4,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address: OUT_VA,
            acceleration: None,
            sparse: false,
            shape,
        });
        let pbe = encode_pbe(&WrittenImage {
            dimension: Dimension::D2,
            channels: 0x38,
            kind: 4,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            level: 0,
            address: OUT_VA,
            shape,
        });
        scene
            .memory
            .write_slice(&[tex, pbe].concat(), GuestAddress(out_phys(heap)))
            .unwrap();
        let (code, main) = img_program("read_write");
        let code_va = CS_USC + 0x40;
        let mut list = vec![target::usc::SHADER, 0];
        list.extend_from_slice(&((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&target::encode_texture_word(0, 2, heap));
        list.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
        for (va, bytes) in [(CS_USC, &list), (code_va, &code)] {
            scene
                .memory
                .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
                .unwrap();
        }
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([16, 8, 1], [8, 8, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(a, CS_USC - fuzzing::UVA)]);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|e| panic!("{tiling:?}: {e}"));

        let after = read_page(&scene);
        let got = tree.to_host(&after[..tree.size as usize]);
        for y in 0..8u32 {
            for x in 0..16u32 {
                let at = ((y * 16 + x) * 16) as usize;
                let add = [x as f32, y as f32, 0.5, 1.0];
                for c in 0..4 {
                    let want = texel(x, y)[c] * 2.0 + add[c];
                    let v = f32::from_le_bytes(got[at + 4 * c..at + 4 * c + 4].try_into().unwrap());
                    assert_eq!(
                        v, want,
                        "{tiling:?}, save {save}: texel ({x}, {y}) component {c}"
                    );
                }
            }
        }
        let changed = after.iter().zip(&before).filter(|(a, b)| a != b).count();
        assert!(
            changed > 0 && changed <= 16 * 8 * 16,
            "{tiling:?}: {changed} bytes"
        );
        assert_eq!(
            &after[tree.size as usize..],
            &before[tree.size as usize..],
            "{tiling:?}: the page past the image"
        );
        eprintln!("{tiling:?} in {mode:?}: {changed} bytes written back");
    }
}

/// G523 of macos-m1 (card #3046) on a device: a kernel that samples an array
/// and a 3D picture with coordinates in texels copies the layer that it names,
/// through a linear filter at the middle of each texel.
#[test]
fn a_kernel_copies_a_layer_that_it_samples_in_texels() {
    use super::cdm_tests::{BLIT_IMAGES, blit_job, blit_main_of, blit_shape};
    use super::miptree::Miptree;
    use super::texture::Dimension;
    const SIZE: u32 = 16;
    const LAYERS: u32 = 4;
    let [src, dst] = BLIT_IMAGES.map(|va| GuestAddress(fuzzing::user_phys(va)));
    for (dim, dimension, third) in [
        ("2d_array", Dimension::D2Array, 2),
        ("3d", Dimension::D3, 2.5f32.to_bits()),
    ] {
        let scene = Scene::with_memory(memfd_memory());
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let main = blit_main_of(dim, third);
        let view = (dimension, LAYERS);
        let job = blit_job(
            &scene,
            &main,
            0x2f,
            [32, 32, 1],
            BLIT_IMAGES,
            SIZE,
            view,
            true,
        );
        let texel = |x: u32, y: u32, z: u32| [16 * x + z, 15 * y + 2 * z, 60 * z, 255 - x * y];
        let from = Miptree::new(blit_shape(SIZE, LAYERS)).unwrap();
        let to = Miptree::new(blit_shape(SIZE, 1)).unwrap();
        assert!(from.size <= uat::PAGE && to.size <= uat::PAGE);
        let host: Vec<u8> = (0..LAYERS * SIZE * SIZE)
            .flat_map(|i| texel(i % SIZE, i / SIZE % SIZE, i / (SIZE * SIZE)))
            .map(|v| v as u8)
            .collect();
        let mut guest = vec![0u8; from.size as usize];
        from.to_guest(&host, &mut guest);
        scene.memory.write_slice(&guest, src).unwrap();
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        renderer
            .run(&job, &mut users)
            .unwrap_or_else(|e| panic!("{dim}: {e}"));
        let mut guest = vec![0u8; to.size as usize];
        scene.memory.read_slice(&mut guest, dst).unwrap();
        let got = to.to_host(&guest);
        for i in 0..SIZE * SIZE {
            for (c, want) in texel(i % SIZE, i / SIZE, 2).into_iter().enumerate() {
                let v = got[4 * i as usize + c];
                assert!(
                    v.abs_diff(want as u8) <= 1,
                    "{dim}: texel {i} component {c} is {v}, want {want}"
                );
            }
        }
    }
}

/// The side and the layers of the picture of the tests of G2274, and the layer
/// that they sample. The side is no power of two, so a coordinate over it is
/// rounded.
const TWO_VIEWS: (u32, u32, u32) = (13, 4, 2);

/// The red and green of the picture's texel, `None` outside.
fn two_views_texel(x: i64, y: i64, layer: u32) -> Option<[f32; 2]> {
    let side = i64::from(TWO_VIEWS.0);
    let inside = (0..side).contains(&x) && (0..side).contains(&y);
    inside.then(|| {
        let z = 50.0 * layer as f32;
        [7.0 * x as f32 + z, 8.0 * y as f32 + z]
    })
}

/// What a sample of the picture's `layer` at `at` texels gives, by the
/// definition of the filters: past the edge the texel there, or zero with
/// `border`.
fn two_views_sample(at: [f32; 2], layer: u32, linear: bool, border: bool) -> [f32; 2] {
    let last = i64::from(TWO_VIEWS.0) - 1;
    let texel = |x: i64, y: i64| match border {
        true => two_views_texel(x, y, layer).unwrap_or([0.0; 2]),
        false => two_views_texel(x.clamp(0, last), y.clamp(0, last), layer).unwrap(),
    };
    if !linear {
        return texel(at[0].floor() as i64, at[1].floor() as i64);
    }
    let [x, y] = at.map(|c| (c - 0.5).floor());
    let (u, v) = (at[0] - 0.5 - x, at[1] - 0.5 - y);
    let mut out = [0.0; 2];
    for (i, j, w) in [
        (0, 0, (1.0 - u) * (1.0 - v)),
        (1, 0, u * (1.0 - v)),
        (0, 1, (1.0 - u) * v),
        (1, 1, u * v),
    ] {
        let t = texel(x as i64 + i, y as i64 + j);
        out[0] += w * t[0];
        out[1] += w * t[1];
    }
    out
}

/// The picture in the guest's GPU-tiled layout.
fn two_views_picture() -> Vec<u8> {
    let (side, layers, _) = TWO_VIEWS;
    let tree = super::miptree::Miptree::new(super::cdm_tests::blit_shape(side, layers)).unwrap();
    assert!(tree.size <= uat::PAGE);
    let host: Vec<u8> = (0..layers * side * side)
        .flat_map(|i| {
            let (x, y) = (i64::from(i % side), i64::from(i / side % side));
            let [r, g] = two_views_texel(x, y, i / (side * side)).unwrap();
            [r as u8, g as u8, 0, 255]
        })
        .collect();
    let mut guest = vec![0u8; tree.size as usize];
    tree.to_guest(&host, &mut guest);
    guest
}

/// The sampler of the tests of G2274, of coordinates in texels.
fn two_views_sampler(linear: bool, border: bool) -> Vec<u8> {
    let wrap = if border { 3 } else { 0 };
    super::cmdbuf::by_name("Sampler").pack(&[
        ("Maximum anisotropy", 1),
        ("Magnify", linear.into()),
        ("Minify", linear.into()),
        ("Wrap S", wrap),
        ("Wrap T", wrap),
        ("Wrap R", wrap),
        ("Pixel coordinates", 1),
    ])
}

/// Whether the pixel `got` at `at` texels has the layer 0 in red and green and
/// the sampled layer in blue and alpha.
fn check_two_views(got: &[u8], at: [f32; 2], linear: bool, border: bool, what: &str) {
    let flat = two_views_sample(at, 0, linear, border);
    let layer = two_views_sample(at, TWO_VIEWS.2, linear, border);
    for (c, want) in flat.into_iter().chain(layer).enumerate() {
        assert!(
            (f32::from(got[c]) - want).abs() <= if linear { 1.0 } else { 0.0 },
            "{what} linear {linear} border {border}: component {c} at {at:?} is {}, want {want}",
            got[c]
        );
    }
}

/// The third coordinate of a sample of the layer: its number, or its place in a
/// 3D picture.
fn two_views_third(dim: u8, linear: bool) -> u32 {
    let layer = TWO_VIEWS.2;
    match dim {
        5 if linear => (layer as f32 + 0.5).to_bits(),
        5 => (layer as f32).to_bits(),
        _ => layer,
    }
}

/// G2274 (card #3580) on a device: a kernel samples a 2D view and an array or a
/// 3D one through one sampler slot of coordinates in texels, inside the picture,
/// at its edges and outside.
#[test]
fn a_kernel_samples_two_kinds_of_view_through_one_slot() {
    use super::cdm_tests::{BLIT_IMAGES, blit_main_of_two, blit_shape, two_views_job};
    use super::miptree::Miptree;
    use super::texture::Dimension;
    let (side, layers, _) = TWO_VIEWS;
    let [src, dst] = BLIT_IMAGES.map(|va| GuestAddress(fuzzing::user_phys(va)));
    let picture = two_views_picture();
    let to = Miptree::new(blit_shape(side, 1)).unwrap();
    for (dim, dimension) in [(3, Dimension::D2Array), (5, Dimension::D3)] {
        for (linear, offset) in [
            (false, -3.5),
            (false, 5.5),
            // On the border of two texels (G2390).
            (false, -3.0),
            (false, 5.0),
            (true, -3.5),
            (true, -2.75),
            (true, 5.25),
        ] {
            for border in [false, true] {
                let scene = Scene::with_memory(memfd_memory());
                let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
                if open(&mut renderer).is_none() {
                    return;
                }
                let main = blit_main_of_two(dim, two_views_third(dim, linear));
                let sampler = two_views_sampler(linear, border);
                let view = (dimension, layers);
                let job = two_views_job(&scene, &main, BLIT_IMAGES, side, view, &sampler, offset);
                scene.memory.write_slice(&picture, src).unwrap();
                let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
                users.bind(fuzzing::VM_SLOT).unwrap();
                let what = format!("dim {dim}");
                renderer
                    .run(&job, &mut users)
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                let mut guest = vec![0u8; to.size as usize];
                scene.memory.read_slice(&mut guest, dst).unwrap();
                for (i, got) in to.to_host(&guest).chunks(4).enumerate() {
                    let (x, y) = (i as u32 % side, i as u32 / side);
                    let at = [x as f32 + offset, y as f32 + offset];
                    check_two_views(got, at, linear, border, &what);
                }
            }
        }
    }
}

/// G2559 (card #3640) on a device, `bag_kernel` of #3630 in small: a kernel takes
/// the numbers of its texture and its sampler from registers. `ts1` is `ts0` with
/// red and blue changed over. A number with no texture has its job refused.
#[test]
fn a_kernel_samples_the_texture_and_the_sampler_that_registers_name() {
    use super::cdm_tests::{BLIT_IMAGES, blit_main_by_register, blit_shape, two_views_job};
    use super::miptree::Miptree;
    use super::texture::{Dimension, TEXTURE_SIZE, decode_texture, encode_texture};
    let (side, layers, _) = TWO_VIEWS;
    let [src, dst] = BLIT_IMAGES.map(|va| GuestAddress(fuzzing::user_phys(va)));
    let to = Miptree::new(blit_shape(side, 1)).unwrap();
    for number in [0u8, 1, 9] {
        let scene = Scene::with_memory(memfd_memory());
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let main = blit_main_by_register(number);
        let sampler = two_views_sampler(false, false);
        let view = (Dimension::D2Array, layers);
        let job = two_views_job(&scene, &main, BLIT_IMAGES, side, view, &sampler, 0.5);
        let set = GuestAddress(fuzzing::user_phys(fuzzing::UVA + 4 * uat::PAGE));
        let mut first = [0u8; TEXTURE_SIZE];
        scene.memory.read_slice(&mut first, set).unwrap();
        let mut other = decode_texture(&first).unwrap();
        other.swizzle = [2, 1, 0, 3];
        let at = GuestAddress(set.0 + TEXTURE_SIZE as u64);
        scene
            .memory
            .write_slice(&encode_texture(&other), at)
            .unwrap();
        scene.memory.write_slice(&two_views_picture(), src).unwrap();
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        let done = renderer.run(&job, &mut users);
        if number == 9 {
            let why = done.unwrap_err().to_string();
            assert!(why.contains("took texture 9 from a register"), "{why}");
            continue;
        }
        done.unwrap_or_else(|e| panic!("{number}: {e}"));
        let read = |at| {
            let mut guest = vec![0u8; to.size as usize];
            scene.memory.read_slice(&mut guest, at).unwrap();
            to.to_host(&guest)
        };
        let (picture, drawn) = (read(src), read(dst));
        assert!(picture.iter().any(|b| *b != 0));
        for (from, got) in picture.chunks(4).zip(drawn.chunks(4)) {
            let [r, g, b, a] = from.try_into().unwrap();
            let want = if number == 0 {
                [r, g, b, a]
            } else {
                [b, g, r, a]
            };
            assert_eq!(got, want, "texture {number}");
        }
    }
}

/// G3100 (card #3730) on a device: a kernel takes from a register the handle of
/// a sampler of the job's heap, whose coordinates are in texels and which has a
/// comparison (`Never`) that no sample of the kernel asks for. Each thread gets
/// its own texel, not the one that the first entry of the heap gives, whose
/// coordinates are normalised. The handle 1 is the bound slot 1 and no entry of
/// the heap (G3102): with the texel sampler there the picture is the same, and
/// with a sampler of normalised coordinates it is not.
#[test]
fn a_kernel_samples_in_texels_through_a_heap_sampler_that_compares() {
    use super::cdm_tests::{BLIT_IMAGES, blit_main_by_register, blit_shape, two_views_job};
    use super::cmdbuf::by_name;
    use super::miptree::Miptree;
    use super::texture::Dimension;
    use vmlab_hv_agx::translate::HEAP_FIRST_HANDLE;
    let (side, layers, _) = TWO_VIEWS;
    let [src, dst] = BLIT_IMAGES.map(|va| GuestAddress(fuzzing::user_phys(va)));
    let to = Miptree::new(blit_shape(side, 1)).unwrap();
    let entry = |linear: u64, texels| {
        by_name("Sampler").pack(&[
            ("Maximum anisotropy", 1),
            ("Magnify", linear),
            ("Minify", linear),
            ("Pixel coordinates", texels),
            ("Compare func", 7),
            ("Compare enable", 1),
        ])
    };
    let entries = [entry(0, 0), entry(0, 1), entry(1, 1)];
    let first = HEAP_FIRST_HANDLE as u8;
    let texels = two_views_sampler(false, false);
    for (number, bound, own) in [
        (first + 1, &texels, true),
        (first + 2, &texels, true),
        (1, &texels, true),
        (1, &entries[0], false),
    ] {
        let scene = Scene::with_memory(memfd_memory());
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        // The `ldimm r6h, 1` of the sampler, with the handle.
        let mut main = blit_main_by_register(0);
        let at = main.windows(4).position(|w| w == [0x62, 0x1a, 1, 0]);
        main[at.unwrap() + 2] = number;
        let view = (Dimension::D2Array, layers);
        let mut job = two_views_job(&scene, &main, BLIT_IMAGES, side, view, bound, 0.5);
        job.sampler_heap = fuzzing::UVA + 4 * uat::PAGE + 0x400;
        job.sampler_count = entries.len() as u32;
        let heap = GuestAddress(fuzzing::user_phys(job.sampler_heap));
        scene.memory.write_slice(&entries.concat(), heap).unwrap();
        scene.memory.write_slice(&two_views_picture(), src).unwrap();
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        let done = renderer.run(&job, &mut users);
        done.unwrap_or_else(|e| panic!("handle {number}: {e}"));
        let read = |at| {
            let mut guest = vec![0u8; to.size as usize];
            scene.memory.read_slice(&mut guest, at).unwrap();
            to.to_host(&guest)
        };
        let (picture, drawn) = (read(src), read(dst));
        assert!(picture.chunks(4).any(|t| *t != picture[..4]));
        // As normalised ones, the coordinates 0.5, 1.5, 2.5 and so on are the
        // middle of the picture and places past its end.
        let texel = |v: usize| match v {
            _ if own => v,
            0 => side as usize / 2,
            _ => side as usize - 1,
        };
        for (i, got) in drawn.chunks(4).enumerate() {
            let (x, y) = (i % side as usize, i / side as usize);
            let at = 4 * (texel(y) * side as usize + texel(x));
            assert_eq!(got, &picture[at..at + 4], "handle {number}: thread {i}");
        }
    }
}

/// G2274 (card #3580) on a device: a fragment shader samples a 2D view and an
/// array or a 3D one through one sampler slot of coordinates in texels, over a
/// target that is larger than the picture. The program is [`lod_main`]'s with
/// another offset and scale, and the two samples for its one.
#[test]
fn a_fragment_shader_samples_two_kinds_of_view_through_one_slot() {
    use super::texture::{Dimension, Texture, encode_texture};
    use super::vdm_tests::pack;
    let (side, layers, _) = TWO_VIEWS;
    let picture = two_views_picture();
    for (dim, dimension) in [(3u8, Dimension::D2Array), (5, Dimension::D3)] {
        for (linear, scale, offset) in [
            (false, 1.0, 0.5),
            // On the border of two texels (G2390).
            (false, 1.0, 1.0),
            (true, 1.0, 0.5),
            (true, 0.5, 0.5),
        ] {
            for border in [false, true] {
                let mut code = lod_main(2);
                let smpf = code.len() - 10;
                // The exponent of the immediates 0.5: of the two `fadd`, then of
                // the two `fmul`.
                let exponent = |v: f32| if v == 1.0 { 3 } else { 2 };
                for (back, v) in [(30, offset), (18, offset), (12, scale), (6, scale)] {
                    assert_eq!(code[smpf - back + 4], 2);
                    code[smpf - back + 4] = exponent(v);
                }
                // `ldimm r4, third`, then `smpf r6_r7, ts1, ss1, r2` and
                // `smpf r4_r5, ts0, ss1, r2`, both `xy`.
                let mut two = vec![0x62, 0x11];
                two.extend(two_views_third(dim, linear).to_le_bytes());
                two.extend([0x31, 0x19, 0x04, 0, 1, 0x60 | dim, 0x03, 0x01]);
                two.extend([0x31, 0x11, 0x04, 0, 0, 0x62, 0x03, 0x01]);
                code.splice(smpf..smpf + 8, two);
                let view = |dimension, layers| {
                    encode_texture(&Texture {
                        dimension,
                        channels: 0x28,
                        last_level: 0,
                        shape: super::cdm_tests::blit_shape(side, layers),
                        ..lod_texture(2)
                    })
                };
                let scene = lod_scene(2, 0.0, 0);
                let put = |va: u64, bytes: &[u8]| {
                    let at = GuestAddress(more_phys(va));
                    scene.memory.write_slice(bytes, at).unwrap();
                };
                put(MS_TEXELS, &picture);
                put(PICK_SET, &view(Dimension::D2, 1));
                put(PICK_SET + 24, &two_views_sampler(linear, border));
                put(PICK_SET + 64, &view(dimension, layers));
                put(PICK_CODE, &vk_program_with("tex2d", Some(&code)));
                let words = [
                    target::encode_uniform_word(0, 32, PICK_UNIFORMS),
                    target::encode_texture_word(1, 1, PICK_SET + 64),
                ];
                put(FS_WORDS, &program_words(&words, PICK_CODE, 0x100, Some(0)));
                let area = [
                    ("Max X", WIDTH.into()),
                    ("Max Y", HEIGHT.into()),
                    ("Max Z", 1.0f32.to_bits().into()),
                ];
                put(SCISSORS, &pack("Scissor", &area));
                let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
                if open(&mut renderer).is_none() {
                    return;
                }
                let (notes, _) = run_kicks(&scene, &mut renderer, None);
                assert!(notes.is_empty(), "dim {dim}: {notes:?}");
                let bytes = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
                let what = format!("dim {dim} scale {scale} offset {offset}");
                for y in 0..HEIGHT {
                    for x in 0..WIDTH {
                        let at = [x, y].map(|c| (c as f32 + offset) * scale);
                        let pixel = &bytes[(y * STRIDE + 4 * x) as usize..][..4];
                        check_two_views(pixel, at, linear, border, &what);
                    }
                }
            }
        }
    }
}

/// GZ33e (C1 of GZ33d) on a device: one launch reads and writes one
/// mutable-format image through views of two formats of one texel size,
/// as dEQP's `image_sparse_residency.mutable.*` do. Mesa's `load_store`
/// kernel (`vmlab-hv-agx/tests/corpus/img.jsonl`) loads `.x` of texture
/// slot 0 and stores it through PBE slot 3. Both name the same 16 by 16
/// GPU-tiled image of 4-byte texels: slot 0 as `r16g16_uint`, slot 3 as
/// `r32_uint`. Each texel comes back as the low half of what the guest put
/// there, read through the load's format. Before GZ33e the load was served
/// by the written view and read the whole word as `r32_uint`; with the two
/// uses apart the renderer refused the launch ("two descriptors of one
/// launch name it with two layouts or formats").
#[test]
fn a_kernel_reads_and_writes_one_image_through_views_of_two_formats() {
    use super::cdm_tests::{Stream, img_program};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Miptree, Shape, Tiling};
    use super::texture::{Dimension, Texture, encode_texture};
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        let (scene, _) = compute_scene(memfd_memory(), &[]);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        if open(&mut renderer).is_none() {
            return;
        }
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
            samples: 1,
        };
        let tree = Miptree::new(shape).unwrap();
        assert!(tree.size <= uat::PAGE);
        let texel = |x: u32, y: u32| 0xabcd_0000u32 | (x + 16 * y + 1);
        let mut host = vec![0u8; tree.host_size() as usize];
        for y in 0..16 {
            for x in 0..16 {
                let at = ((y * 16 + x) * 4) as usize;
                host[at..at + 4].copy_from_slice(&texel(x, y).to_le_bytes());
            }
        }
        let read_page = |scene: &Scene| {
            let mut page = vec![0u8; uat::PAGE as usize];
            scene
                .memory
                .read_slice(&mut page, GuestAddress(out_phys(OUT_VA)))
                .unwrap();
            page
        };
        let mut page = read_page(&scene);
        tree.to_guest(&host, &mut page[..tree.size as usize]);
        scene
            .memory
            .write_slice(&page, GuestAddress(out_phys(OUT_VA)))
            .unwrap();
        let before = page.clone();
        // Image 0 at slots 0 and 1 in `r16g16_uint`, image 1 at slots 2
        // and 3 in `r32_uint`, both at `OUT_VA`, in OUT's second page.
        let heap = OUT_VA + uat::PAGE;
        let texture = |channels: u64| {
            encode_texture(&Texture {
                dimension: Dimension::D2,
                channels,
                kind: 2,
                swizzle: [0, 1, 2, 3],
                srgb: false,
                first_level: 0,
                last_level: 0,
                address: OUT_VA,
                acceleration: None,
                sparse: false,
                shape,
            })
        };
        let pbe = |channels: u64| {
            encode_pbe(&WrittenImage {
                dimension: Dimension::D2,
                channels,
                kind: 2,
                swizzle: [0, 1, 2, 3],
                srgb: false,
                level: 0,
                address: OUT_VA,
                shape,
            })
        };
        let (rg16, r32) = (
            u64::from(target::values::R16G16),
            u64::from(target::values::R32),
        );
        scene
            .memory
            .write_slice(
                &[texture(rg16), pbe(rg16), texture(r32), pbe(r32)].concat(),
                GuestAddress(out_phys(heap)),
            )
            .unwrap();
        let (code, main) = img_program("load_store");
        let code_va = CS_USC + 0x40;
        let mut list = vec![target::usc::SHADER, 0];
        list.extend_from_slice(&((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&target::encode_texture_word(0, 4, heap));
        list.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
        for (va, bytes) in [(CS_USC, &list), (code_va, &code)] {
            scene
                .memory
                .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
                .unwrap();
        }
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([16, 16, 1], [8, 8, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(a, CS_USC - fuzzing::UVA)]);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|e| panic!("{mode:?}: {e}"));

        let after = read_page(&scene);
        let got = tree.to_host(&after[..tree.size as usize]);
        for y in 0..16u32 {
            for x in 0..16u32 {
                let at = ((y * 16 + x) * 4) as usize;
                let v = u32::from_le_bytes(got[at..at + 4].try_into().unwrap());
                assert_eq!(v, texel(x, y) & 0xffff, "{mode:?}: texel ({x}, {y})");
            }
        }
        assert_eq!(
            &after[tree.size as usize..],
            &before[tree.size as usize..],
            "{mode:?}: the page past the image"
        );
    }
}

/// GZ31p (M3) on a device: a storage texel buffer, the linear 2D image of
/// `TEXTURE_BUFFER_WIDTH` rgba32f elements a row Mesa's Vulkan driver makes
/// of one, whose row runs 256 KiB past its address where only `OUT`'s two
/// pages map. Mesa's `read_write` kernel over its first 16 elements runs:
/// the image is read and written back up to the last page that maps, each
/// element comes back as twice what the guest put there plus (x, 0, 0.5,
/// 1), and no other byte of the two pages changes (the second holds the
/// descriptors, inside the row but past the buffer). Before GZ31p the read
/// of the whole row failed on its first unmapped page. GZ31r: the count of
/// 16 elements is the texture descriptor's, beside the PBE, as Mesa's
/// driver writes a storage texel buffer's (`hk_buffer_view.c`).
#[test]
fn a_kernel_reads_and_writes_a_texel_buffer_whose_last_row_does_not_map() {
    let Some((run, before, after)) = read_write_over_a_long_row(16) else {
        return;
    };
    run.unwrap_or_else(|e| panic!("{e}"));
    for x in 0..16u32 {
        let add = [x as f32, 0.0, 0.5, 1.0];
        for (c, (t, add)) in long_row_texel(x).iter().zip(add).enumerate() {
            let at = 16 * x as usize + 4 * c;
            let v = f32::from_le_bytes(after[at..at + 4].try_into().unwrap());
            assert_eq!(v, t * 2.0 + add, "element {x} component {c}");
        }
    }
    assert_eq!(
        &after[16 * 16..],
        &before[16 * 16..],
        "the pages past the buffer"
    );
}

/// GZ31r on a device: the image of GZ31p's texel buffer test, its width
/// `TEXTURE_BUFFER_WIDTH`, but a real image: its texture descriptor names
/// no count of elements, as Mesa's driver writes an image view's
/// (`hk_image_view.c`). Its width does not make it a texel buffer: it is
/// read whole, and its first page that does not map fails the job by name,
/// and no byte of guest memory changes.
#[test]
fn a_real_image_as_wide_as_a_texel_buffer_is_read_whole() {
    let Some((run, before, after)) = read_write_over_a_long_row(0) else {
        return;
    };
    let e = run.expect_err("a real image past the mapped pages");
    assert!(e.contains(&format!("the image at {OUT_VA:#x}")), "{e}");
    assert_eq!(after, before, "guest memory");
}

/// GZ31p's element `x` of the texel buffer.
fn long_row_texel(x: u32) -> [f32; 4] {
    [x as f32 + 0.25, 3.0, 1.0, 2.0]
}

/// Mesa's `read_write` kernel over the first 16 elements of a linear rgba32f
/// image of `TEXTURE_BUFFER_WIDTH` a row at `OUT`, its texture descriptor
/// naming `elements` (`Buffer size (sw)`, 0 for none) and its PBE beside
/// it in `OUT`'s second page: the job's result and `OUT`'s pages before
/// and after it. `None` without a device.
#[allow(clippy::type_complexity)]
fn read_write_over_a_long_row(elements: u64) -> Option<(Result<(), String>, Vec<u8>, Vec<u8>)> {
    use super::cdm_tests::{Stream, img_program};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Miptree, Shape, Tiling};
    use super::texture::{Dimension, TEXTURE_BUFFER_WIDTH, Texture, encode_texture};
    let (scene, _) = compute_scene(memfd_memory(), &[]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer)?;
    let shape = Shape {
        tiling: Tiling::Linear,
        element: Element::pixel(16),
        width: TEXTURE_BUFFER_WIDTH,
        height: 1,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 16 * TEXTURE_BUFFER_WIDTH,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let tree = Miptree::new(shape).unwrap();
    assert!(tree.size > OUT_PAGES * uat::PAGE, "{}", tree.size);
    let texel = long_row_texel;
    let read_pages = |scene: &Scene| {
        (0..OUT_PAGES)
            .flat_map(|p| {
                let mut page = vec![0u8; uat::PAGE as usize];
                scene
                    .memory
                    .read_slice(&mut page, GuestAddress(out_phys(OUT_VA + p * uat::PAGE)))
                    .unwrap();
                page
            })
            .collect::<Vec<u8>>()
    };
    let mut first = vec![0u8; 16 * 16];
    for x in 0..16u32 {
        for (c, v) in texel(x).iter().enumerate() {
            let at = (16 * x + 4 * c as u32) as usize;
            first[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    scene
        .memory
        .write_slice(&first, GuestAddress(out_phys(OUT_VA)))
        .unwrap();
    // The buffer's texture descriptor at slot 0 and its PBE at slot 1, in
    // OUT's second page.
    let heap = OUT_VA + uat::PAGE;
    let mut tex = encode_texture(&Texture {
        dimension: Dimension::D2,
        channels: 0x38,
        kind: 4,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: OUT_VA,
        acceleration: None,
        sparse: false,
        shape,
    });
    super::cmdbuf::set_bits(&mut tex, 128, 32, elements);
    let pbe = encode_pbe(&WrittenImage {
        dimension: Dimension::D2,
        channels: 0x38,
        kind: 4,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: OUT_VA,
        shape,
    });
    scene
        .memory
        .write_slice(&[tex, pbe].concat(), GuestAddress(out_phys(heap)))
        .unwrap();
    let before = read_pages(&scene);
    let (code, main) = img_program("read_write");
    let code_va = CS_USC + 0x40;
    let mut list = vec![target::usc::SHADER, 0];
    list.extend_from_slice(&((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&target::encode_texture_word(0, 2, heap));
    list.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
    list.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
    for (va, bytes) in [(CS_USC, &list), (code_va, &code)] {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    }
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([16, 1, 1], [8, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, CS_USC - fuzzing::UVA)]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let run = renderer
        .run(&compute_job(), &mut users)
        .map_err(|e| e.to_string());
    Some((run, before, read_pages(&scene)))
}

/// GR11 and GD14 on a device (GZ16b): a compute job of two launches over
/// one GPU-tiled 16 by 16 image of r32ui in guest RAM, Mesa's
/// `store_2d_r32ui` through the image's PBE slot (a host copy, written
/// back) and then Mesa's `atomic_add_2d_r32ui`, which reaches the image by
/// address through the texture table in its uniforms. Each texel of the 16
/// by 8 the two launches cover comes back as the store's `x` plus the
/// atomic's `3x + y + 1`, read through GZ10's conversion of the layout, and
/// the rest of the page keeps its bytes: a stale copy in either direction
/// would lose the store or the atomic. Run with guest RAM imported and
/// through the copies of GD4's fallback, which the atomic's launch takes
/// again after the write-back.
#[test]
fn a_kernel_changes_an_image_by_an_image_atomic_after_a_store() {
    use super::cdm_tests::{Stream, img_program, imga_program};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Miptree, Shape, Tiling};
    use super::texture::{Dimension, Texture, encode_texture};
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        let (scene, _) = compute_scene(memfd_memory(), &[]);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        if open(&mut renderer).is_none() {
            return;
        }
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
            samples: 1,
        };
        let tree = Miptree::new(shape).unwrap();
        let read_page = |scene: &Scene| {
            let mut page = vec![0u8; uat::PAGE as usize];
            scene
                .memory
                .read_slice(&mut page, GuestAddress(out_phys(OUT_VA)))
                .unwrap();
            page
        };
        let before = read_page(&scene);
        // The texture table in OUT's second page: image 0's pair, null
        // descriptors after it, and the table's address for the uniform
        // word of the atomic's kernel.
        let heap = OUT_VA + uat::PAGE;
        let tex = encode_texture(&Texture {
            dimension: Dimension::D2,
            channels: 0x21,
            kind: 2,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address: OUT_VA,
            acceleration: None,
            sparse: false,
            shape,
        });
        let pbe = encode_pbe(&WrittenImage {
            dimension: Dimension::D2,
            channels: 0x21,
            kind: 2,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            level: 0,
            address: OUT_VA,
            shape,
        });
        let mut table = [tex, pbe].concat();
        table.resize(8 * 24, 0);
        let uniforms = heap + 0x100;
        scene
            .memory
            .write_slice(&table, GuestAddress(out_phys(heap)))
            .unwrap();
        scene
            .memory
            .write_slice(&heap.to_le_bytes(), GuestAddress(out_phys(uniforms)))
            .unwrap();

        let (store, main) = img_program("store_2d_r32ui");
        let store_code = CS_USC + 0x40;
        let mut list = vec![target::usc::SHADER, 0];
        list.extend_from_slice(&((store_code + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&target::encode_texture_word(0, 2, heap));
        list.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend_from_slice(&[target::usc::NO_PRESHADER, 0]);
        let (atomic, main, preamble) = imga_program("atomic_add_2d_r32ui");
        let atomic_list = CS_USC + CS_KERNEL;
        let atomic_code = atomic_list + 0x40;
        assert!(atomic.len() as u64 <= CS_KERNEL - 0x40);
        let mut list2 = vec![target::usc::SHADER, 0];
        list2.extend_from_slice(&((atomic_code + main - fuzzing::UVA) as u32).to_le_bytes());
        list2.extend_from_slice(&target::encode_uniform_word(0, 4, uniforms));
        list2.extend_from_slice(&target::encode_texture_word(0, 2, heap));
        list2.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
        list2.extend_from_slice(&[target::usc::PRESHADER, 0, 0, 0]);
        list2.extend_from_slice(&((atomic_code + preamble - fuzzing::UVA) as u32).to_le_bytes());
        for (va, bytes) in [
            (CS_USC, &list),
            (store_code, &store),
            (atomic_list, &list2),
            (atomic_code, &atomic),
        ] {
            scene
                .memory
                .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
                .unwrap();
        }
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([16, 8, 1], [8, 8, 1]).barrier();
        let b = s.words.len();
        s.direct([16, 8, 1], [8, 8, 1]).barrier().terminate();
        put_stream(
            &scene,
            s.words.clone(),
            &[(a, CS_USC - fuzzing::UVA), (b, atomic_list - fuzzing::UVA)],
        );
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|e| panic!("{mode:?}: {e}"));

        let after = read_page(&scene);
        let old = tree.to_host(&before[..tree.size as usize]);
        let got = tree.to_host(&after[..tree.size as usize]);
        let word = |v: &[u8], x: u32, y: u32| {
            let at = ((y * 16 + x) * 4) as usize;
            u32::from_le_bytes(v[at..at + 4].try_into().unwrap())
        };
        for y in 0..16u32 {
            for x in 0..16u32 {
                let want = if y < 8 {
                    x + 3 * x + y + 1
                } else {
                    word(&old, x, y)
                };
                assert_eq!(word(&got, x, y), want, "{mode:?}: texel ({x}, {y})");
            }
        }
        assert_eq!(
            &after[tree.size as usize..],
            &before[tree.size as usize..],
            "{mode:?}: the page past the image"
        );
        eprintln!("{mode:?}: the store and the image atomic are both in guest RAM");
    }
}

/// The metadata of the compressed depth buffer of the GZ9c tests: 512
/// bytes for 100 by 70, 8 by 8 tiles of 16 by 16 after the padding to
/// powers of two, of which 7 by 5 cover the buffer.
const META: u64 = USC_PAGE + 0x3000;

/// The scene of [`blend_scene`] with a stream of no draws, its depth buffer
/// cleared to `clear` by the background unless `load`, and compressed with
/// its metadata at [`META`] when `compressed`.
fn no_draw_scene(load: bool, clear: f32, compressed: bool) -> Scene {
    use super::vdm_tests::{Stream, pack};
    let scene = blend_scene(load);
    let mut s = Stream::new();
    s.terminate();
    scene
        .memory
        .write_slice(&s.words, GuestAddress(more_phys(STREAM)))
        .unwrap();
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(params + 0x348 + layout::fragment::BG_DEPTH, clear.to_bits());
    let c = u64::from(compressed);
    let zls = pack(
        "ZLS Control",
        &[
            ("Z Store", 1),
            ("Z Load", u64::from(load)),
            ("Z Store Compress", c),
            ("Z Load Compress", c),
        ],
    );
    scene.kwrite64(
        params + layout::fragment::ZLS_CTRL,
        u64::from_le_bytes(zls.try_into().unwrap()),
    );
    if compressed {
        scene.kwrite64(params + layout::fragment::Z_STORE_COMP, META);
        if load {
            scene.kwrite64(params + layout::fragment::Z_LOAD_COMP, META);
        }
        scene
            .memory
            .write_slice(&[0u8; 512], GuestAddress(more_phys(META)))
            .unwrap();
    }
    scene
}

/// Every pixel of the stored depth buffer of a GZ9c scene.
fn stored_depths(scene: &Scene) -> Vec<f32> {
    let image = Target {
        index: 0,
        format: Format::R32Float,
        layout: Layout::GpuTiled,
        width: WIDTH,
        height: HEIGHT,
        address: DEPTH,
        view: target::View::PLAIN,
    };
    let zs = read(scene, DEPTH, image.span());
    let mut out = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = image.offset(x, y);
            out.push(f32::from_le_bytes(zs[at..at + 4].try_into().unwrap()));
        }
    }
    out
}

/// GZ9c: a job with no draws stores its depth buffer, which the render
/// pass takes only for draws: cleared, it holds the background's depth
/// everywhere; loaded, what it held. Without the device: these move no
/// pixel through it.
#[test]
fn a_job_with_no_draws_stores_its_cleared_or_loaded_depth_buffer() {
    let scene = no_draw_scene(false, 0.375, false);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let depths = stored_depths(&scene);
    assert!(depths.iter().all(|d| *d == 0.375), "{:?}", &depths[..8]);
    let scene = no_draw_scene(true, 0.375, false);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(stored_depths(&scene).iter().all(|d| *d == 0.5));
}

/// GZ9c: a compressed depth buffer is stored in the form of GD6, its values
/// in the GPU tiling and every tile of its metadata marked uncompressed, and
/// loaded back from that form or from fresh metadata; a solid tile is
/// decoded (GZ31l), and (GZ28l, F10) a tile in another mode, memory the
/// buffer never wrote, is loaded as plain.
#[test]
fn a_compressed_depth_buffer_is_stored_marked_uncompressed_and_a_solid_tile_is_decoded() {
    let scene = no_draw_scene(false, 0.25, true);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(stored_depths(&scene).iter().all(|d| *d == 0.25));
    // The 7 by 5 tiles of 100 by 70 are marked, the rest of the 8 by 8
    // the metadata pads to stays as it was.
    let meta = read(&scene, META, 512);
    let plain = 0x7f7f_7f7f_7f7f_7f7fu64.to_le_bytes();
    let marked = meta.chunks(8).filter(|w| *w == plain).count();
    assert_eq!(marked, 7 * 5, "{:x?}", &meta[..16]);
    assert!(meta.chunks(8).all(|w| w == plain || w == [0; 8]));
    // Loaded from fresh metadata: plain values.
    let scene = no_draw_scene(true, 0.25, true);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(stored_depths(&scene).iter().all(|d| *d == 0.5));
    // A tile in a mode neither plain nor solid: loaded as plain.
    let scene = no_draw_scene(true, 0.25, true);
    scene
        .memory
        .write_slice(&[0x11u8; 8], GuestAddress(more_phys(META + 8)))
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(stored_depths(&scene).iter().all(|d| *d == 0.5));
    // GZ31l: a solid tile, its depth eight times at its start, is that
    // depth in each of its pixels.
    let scene = no_draw_scene(true, 0.25, true);
    scene
        .memory
        .write_slice(&[0x03u8; 8], GuestAddress(more_phys(META + 8)))
        .unwrap();
    let image = Target {
        index: 0,
        format: Format::R32Float,
        layout: Layout::GpuTiled,
        width: WIDTH,
        height: HEIGHT,
        address: DEPTH,
        view: target::View::PLAIN,
    };
    let tree = super::zs::meta_tree(4, WIDTH, HEIGHT).unwrap();
    let (tx, ty) = (0..8)
        .flat_map(|y| (0..8).map(move |x| (x, y)))
        .find(|&(x, y)| tree.metadata_offset(0, 0, x, y) == Some(8))
        .unwrap();
    let first = image.offset(tx * 16, ty * 16);
    scene
        .memory
        .write_slice(
            &0.75f32.to_le_bytes().repeat(8),
            GuestAddress(more_phys(DEPTH + first as u64)),
        )
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let depths = stored_depths(&scene);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let solid = x / 16 == tx && y / 16 == ty;
            let want = if solid { 0.75 } else { 0.5 };
            assert_eq!(depths[(y * WIDTH + x) as usize], want, "({x}, {y})");
        }
    }
}

/// GZ25d (R2 of `GZ25c-REPORT.md`): a depth bias on a 16-bit depth buffer
/// takes the hardware's integer formula, whose constant is an offset in
/// depth units (`hk_depth_bias_factor`: Mesa's Vulkan driver writes the
/// application's constant factor over 2^15, and sets
/// `DRM_ASAHI_RENDER_DBIAS_IS_INT`, the job's `isp_ctl` bit 18). The
/// blended scene into a 16-bit depth buffer cleared to 1, both draws biased
/// by an entry of 4096 / 2^15 = 0.125: every sure pixel stores its
/// triangle's depth plus 0.125, within one step of the 16-bit buffer, and
/// the cleared ones 1. The reference is the formula: the depth of the flat
/// triangles moved by the constant, with no slope. Mesa's GL driver writes
/// the same entry for `glPolygonOffset(0, 1 / 16)` (GL's units times two,
/// `agx_upload_depth_bias`) and the same bit (`agx_pipe.c`).
#[test]
fn a_depth_bias_on_a_16_bit_depth_buffer_moves_the_depth_by_its_constant() {
    biased_depth_case(true, true, 0.125, 0.125);
}

/// GZ25e (N1 of #1911): the bit, not the format, chooses the formula. Mesa's
/// Vulkan driver sets `DRM_ASAHI_RENDER_DBIAS_IS_INT` for
/// `LEAST_REPRESENTABLE_VALUE_FORCE_UNORM_EXT` on a float depth buffer and
/// writes the constant factor over 2^23 (`hk_depth_bias_factor`): an entry
/// of 0.125 on the 32-bit float buffer is an offset of 0.125 there too.
#[test]
fn a_forced_unorm_depth_bias_on_a_float_depth_buffer_moves_the_depth_by_its_constant() {
    biased_depth_case(false, true, 0.125, 0.125);
}

/// GZ25e: without the bit a 16-bit depth buffer's entry is a factor of the
/// format's least representable value, as Vulkan's `vkCmdSetDepthBias`: an
/// entry of 0.125 moves no depth by a step of 16 bits.
#[test]
fn a_depth_bias_without_the_integer_bit_is_a_factor_on_a_16_bit_depth_buffer() {
    biased_depth_case(true, false, 0.125, 0.0);
}

/// The blended scene with both draws biased by an entry of constant `entry`
/// into a 16-bit depth buffer when `unorm16`, else the 32-bit float one,
/// with `isp_ctl`'s [`super::zs::DBIAS_IS_INT`] when `integer`: every sure pixel
/// stores its triangle's depth plus `offset` (one step of a 16-bit buffer,
/// or 2^-20 of a float one, either way), and the cleared ones 1.
fn biased_depth_case(unorm16: bool, integer: bool, entry: f32, offset: f32) {
    use super::vdm_tests::pack;
    let scene = blend_scene_with(false, false, Some([entry, 0.0, 0.0]), true);
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    if unorm16 {
        let zls = pack("ZLS Control", &[("Z Store", 1), ("Z Format", 2)]);
        scene.kwrite64(
            params + layout::fragment::ZLS_CTRL,
            u64::from_le_bytes(zls.try_into().unwrap()),
        );
        // A 16-bit depth's clear is its integer (`agx_pipe.c`).
        scene.kwrite32(params + 0x348 + layout::fragment::BG_DEPTH, 0xffff);
    }
    if integer {
        scene.kwrite32(
            params + layout::fragment::ISP_CTL,
            0xc000 | super::zs::DBIAS_IS_INT,
        );
    }
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    let image = Target {
        index: 0,
        format: if unorm16 {
            Format::R8G8Unorm
        } else {
            Format::R32Float
        },
        layout: Layout::GpuTiled,
        width: WIDTH,
        height: HEIGHT,
        address: DEPTH,
        view: target::View::PLAIN,
    };
    let zs = read(&scene, DEPTH, image.span());
    let reference = blend_reference(1.0, false);
    let (mut checked, mut biased) = (0, 0);
    let mut wrong = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let Some((_, z)) = reference[(y * WIDTH + x) as usize] else {
                continue;
            };
            checked += 1;
            let want = if z < 1.0 {
                biased += 1;
                (z + offset).min(1.0)
            } else {
                1.0
            };
            let at = image.offset(x, y);
            if unorm16 {
                let want = (want * 65535.0).round() as i32;
                let got = i32::from(u16::from_le_bytes([zs[at], zs[at + 1]]));
                if got.abs_diff(want) > 1 {
                    wrong.push(format!("depth at ({x}, {y}): {got}, not {want}"));
                }
            } else {
                let got = f32::from_le_bytes(zs[at..at + 4].try_into().unwrap());
                if (got - want).abs() > 1.0 / (1 << 20) as f32 {
                    wrong.push(format!("depth at ({x}, {y}): {got}, not {want}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {checked} pixels wrong, the first: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
    assert!(biased > (WIDTH * HEIGHT / 4) as usize, "{biased} pixels");
    eprintln!(
        "GZ25e: {biased} depths of {checked} biased by {offset} (16-bit {unorm16}, integer {integer}) match the reference"
    );
}

// ---------------------------------------------------------------------
// GZ24: a texture at an offset the thread computes, through the probe
// and the table of the renderer.

/// Where the pick scene puts its guest data, in the pages of the GPU-tiled
/// target, which the triangle scene does not store: the descriptor set,
/// the 64 textures, the sampler heap, and the fragment shader's uniforms
/// and code (its words replace the triangle's at `FS_WORDS`).
pub(super) const PICK_SET: u64 = TILED;
const PICK_TEXTURES: u64 = TILED + 0x4000;
pub(super) const PICK_HEAP: u64 = TILED + 0x6000;
const PICK_UNIFORMS: u64 = TILED + 0x7100;
const PICK_SAMPLERS: u64 = TILED + 0x7200;
pub(super) const PICK_CODE: u64 = TILED + 0x8000;
/// The set as the Vulkan driver lays out `pick.frag`'s (GZ24-REPORT.md):
/// binding 4, 64 combined image samplers of 64 bytes, at 256; binding 5,
/// the storage buffer's address and size, at 4352. The buffer is in the
/// set's page.
const PICK_COMBINED: u64 = 256;
const PICK_SSBO: u64 = 4352;
const PICK_BUFFER: u64 = 0x3000;
/// The words of the buffer: block index `(y & !7) + x / 8` reaches 76 in
/// the framebuffer of 100 by 70.
const PICK_WORDS_COUNT: u32 = 128;
/// The heap handle of every element's sampler: entry 3 (the chip numbers
/// the heap from 28).
const PICK_HANDLE: u16 = 31;

/// A program of the Vulkan driver's sampling corpus
/// (`vmlab-hv-agx/tests/corpus/vk_sample.jsonl`): its code, the main part
/// at 0x100 with an epilog behind it, and the preamble at 0. The epilog is
/// the one Mesa links for an RGBA8 unorm target, as in the triangle
/// corpus: `pixwait 12, 0`, `st_tile r4_r5_r6_r7, 0, 255, 0, u8norm, xyzw`
/// (the driver's programs leave render target 0 in `r4` to `r7`) and
/// `stop`.
fn vk_program(name: &str) -> Vec<u8> {
    vk_program_with(name, None)
}

/// [`vk_program`] with the main part `main` in place of the corpus's, the
/// preamble the corpus's (GZ26b2d).
pub(super) fn vk_program_with(name: &str, main: Option<&[u8]>) -> Vec<u8> {
    const EPILOG: [u8; 14] = [
        0x48, 0x0c, 0x00, 0x00, 0x09, 0x11, 0x00, 0x04, 0xf0, 0xfc, 0x00, 0x03, 0x88, 0x00,
    ];
    let text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vmlab-hv-agx/tests/corpus/vk_sample.jsonl"
    ));
    let code = |disasm: &str| -> Vec<u8> {
        disasm
            .lines()
            .filter_map(|l| l.split_whitespace().nth(1))
            .flat_map(|hex| {
                (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    for line in text.lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        if p["name"] == name {
            let mut out = code(p["preamble"].as_str().unwrap());
            assert!(out.len() <= 0x100, "{name}: a preamble of {}", out.len());
            out.resize(0x100, 0);
            match main {
                Some(main) => out.extend(main),
                None => out.extend(code(p["main"].as_str().unwrap())),
            }
            out.extend(EPILOG);
            return out;
        }
    }
    panic!("no {name} in the Vulkan sampling corpus");
}

/// The texel of the one-texel texture of element `i`.
fn pick_texel(i: u32) -> [u8; 4] {
    [
        4 * i as u8,
        255 - 4 * i as u8,
        (i * 37) as u8,
        255 - i as u8,
    ]
}

/// The element block `b` picks in round `round`: 48 distinct elements in
/// each round, with high bits the program's `& 63` drops.
fn pick_value(b: u32, round: u32) -> u32 {
    (b * 37 + 5 + 11 * round) % 48 + 64 * (b % 3)
}

/// The element pixel (`x`, `y`) samples in round `round`.
fn pick_element(x: u32, y: u32, round: u32) -> u32 {
    pick_value((y & !7) + x / 8, round) & 63
}

/// Write the pick buffer of round `round`.
pub(super) fn pick_buffer(scene: &Scene, round: u32) {
    let words: Vec<u8> = (0..PICK_WORDS_COUNT)
        .flat_map(|b| pick_value(b, round).to_le_bytes())
        .collect();
    scene
        .memory
        .write_slice(&words, GuestAddress(more_phys(PICK_SET + PICK_BUFFER)))
        .unwrap();
}

/// The triangle scene with two triangles over the whole framebuffer and
/// the fragment shader `name` of the Vulkan driver's corpus in place of
/// the uniform colour: `pick` picks one of 64 one-texel textures for each
/// 8 by 8 block by a value from a storage buffer (GZ24), and `tex2d`
/// samples the texture of the set's element `fixed`, a descriptor the
/// preamble loads at a constant offset (GZ23, rung 1). The set's elements
/// are those of the driver: the texture at 0, a zero sampler (nearest,
/// clamped to the edge) at 24, the heap handle at 32, no emulated border
/// (-1) at 34 and no LOD bias at 36.
pub(super) fn pick_scene(name: &str, fixed: u32) -> Scene {
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::{Dimension, Texture, encode_texture};
    let full = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
    ];
    let scene = triangle_scene(&full, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let shape = Shape {
        tiling: Tiling::Linear,
        element: Element::pixel(4),
        width: 1,
        height: 1,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 16,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let mut set = vec![0u8; PICK_BUFFER as usize];
    for i in 0..64u32 {
        let texels = PICK_TEXTURES + 128 * u64::from(i);
        write(texels, &pick_texel(i));
        let tex = encode_texture(&Texture {
            dimension: Dimension::D2,
            channels: 0x28,
            kind: 0,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address: texels,
            acceleration: None,
            sparse: false,
            shape,
        });
        let at = (PICK_COMBINED + 64 * u64::from(i)) as usize;
        set[at..at + tex.len()].copy_from_slice(&tex);
        set[at + 32..at + 34].copy_from_slice(&PICK_HANDLE.to_le_bytes());
        set[at + 34..at + 36].copy_from_slice(&(-1i16).to_le_bytes());
    }
    let ssbo = PICK_SET + PICK_BUFFER;
    let at = PICK_SSBO as usize;
    set[at..at + 8].copy_from_slice(&ssbo.to_le_bytes());
    set[at + 8..at + 12].copy_from_slice(&(4 * PICK_WORDS_COUNT).to_le_bytes());
    write(PICK_SET, &set);
    pick_buffer(&scene, 0);
    // The sampler heap of the render pass: four zero samplers.
    write(PICK_HEAP, &[0u8; 32]);
    scene.kwrite64(
        fuzzing::RUN_FRAGMENT + layout::fragment::SAMPLER_ARRAY,
        PICK_HEAP,
    );
    scene.kwrite32(fuzzing::RUN_FRAGMENT + layout::fragment::SAMPLER_COUNT, 4);
    // The word list: the set in du8, and for `pick` the constants of the
    // driver (the offsets of the array's sampler index and of the array,
    // and the mask of `b.y * 8`).
    let mut u = [0u32; 16];
    let base = match name {
        "pick" => PICK_SET,
        _ => PICK_SET + PICK_COMBINED + 64 * u64::from(fixed),
    };
    u[8] = base as u32;
    u[9] = (base >> 32) as u32;
    if name == "pick" {
        u[12] = PICK_COMBINED as u32 + 32;
        u[13] = PICK_COMBINED as u32;
        u[14] = !7;
    }
    let bytes: Vec<u8> = u.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(PICK_UNIFORMS, &bytes);
    write(PICK_CODE, &vk_program(name));
    write(
        FS_WORDS,
        &program_words(
            &[target::encode_uniform_word(0, 32, PICK_UNIFORMS)],
            PICK_CODE,
            0x100,
            Some(0),
        ),
    );
    scene
}

/// The pixels of the scene's linear target that differ from `want`, as
/// (x, y, got, want), the first twelve.
fn pick_wrong(scene: &Scene, want: impl Fn(u32, u32) -> [u8; 4]) -> (usize, Vec<String>) {
    let bytes = read(scene, LINEAR, (STRIDE * HEIGHT) as usize);
    let mut wrong = Vec::new();
    let mut count = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = (y * STRIDE + 4 * x) as usize;
            let w = want(x, y);
            if bytes[at..at + 4] != w {
                count += 1;
                if wrong.len() < 12 {
                    wrong.push(format!("({x}, {y}): {:?}, want {w:?}", &bytes[at..at + 4]));
                }
            }
        }
    }
    (count, wrong)
}

/// The device test of GZ24: Mesa's Vulkan driver's `pick.frag` (one of 64
/// textures for each 8 by 8 block, by a value from a storage buffer) draws
/// the whole framebuffer through the renderer's probe and table. The probe
/// runs, the real draw samples the element of each pixel's block, and
/// every pixel is the texel of that element. A second frame with other
/// values in the buffer is right too. The same frame drawn by `tex2d`, one
/// texture by a descriptor at a constant offset, runs no probe, and the
/// time of both is printed (the probe's share of a draw). Each frame is a
/// scene of its own, as a job's kick is one use of the scene's rings, and
/// so a renderer of its own, which imports that scene's guest RAM.
#[test]
fn a_pick_of_64_textures_runs_the_probe_and_the_table_on_the_device() {
    let mut times = Vec::new();
    for round in 0..2 {
        let scene = pick_scene("pick", 0);
        pick_buffer(&scene, round);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        eprintln!("GZ24: pick, round {round}");
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "round {round}: {notes:?}");
        let timing = renderer.timing().unwrap();
        assert_eq!(timing.draws, 2, "round {round}");
        assert!(timing.probe_ns > 0, "round {round}: no probe ran");
        let (count, wrong) = pick_wrong(&scene, |x, y| pick_texel(pick_element(x, y, round)));
        assert_eq!(count, 0, "round {round}: {count} pixels wrong: {wrong:#?}");
        times.push(("pick", timing));
    }
    for round in 0..2 {
        let scene = pick_scene("tex2d", 9);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        open(&mut renderer).unwrap();
        eprintln!("GZ24: tex2d, round {round}");
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "tex2d: {notes:?}");
        let timing = renderer.timing().unwrap();
        assert_eq!(timing.probe_ns, 0, "tex2d ran a probe");
        let (count, wrong) = pick_wrong(&scene, |_, _| pick_texel(9));
        assert_eq!(count, 0, "tex2d: {count} pixels wrong: {wrong:#?}");
        times.push(("tex2d", timing));
    }
    for (n, (what, t)) in times.iter().enumerate() {
        eprintln!(
            "GZ24 timing: {what} frame {}: {} draws, translation {} us, conversion {} us, probe {} us, render pass and write-back {} us",
            n % 2,
            t.draws,
            t.translate_ns / 1000,
            t.convert_ns / 1000,
            t.probe_ns / 1000,
            t.render_ns / 1000
        );
    }
}

/// G2680 (card #3652): the probe runs in one quad of eight. The texture 9 is
/// picked by one block of 8 by 2 pixels, whose four quads are all left out: the
/// real pass misses it and runs again before anything is written, so its picture
/// is that of a probe of every quad.
#[test]
fn a_texture_that_a_probe_of_a_few_quads_left_out_is_drawn() {
    let scene = pick_scene("pick", 0);
    // The block of a pixel is `(y & !1) + x / 8`: only the pixels from (8, 0) to
    // (15, 1) have the block 1.
    let mask = GuestAddress(more_phys(PICK_UNIFORMS + 4 * 14));
    scene.memory.write_obj(!1u32, mask).unwrap();
    let element = |b: u32| if b == 1 { 9u32 } else { 3 };
    let words: Vec<u8> = (0..PICK_WORDS_COUNT)
        .flat_map(|b| element(b).to_le_bytes())
        .collect();
    let at = GuestAddress(more_phys(PICK_SET + PICK_BUFFER));
    scene.memory.write_slice(&words, at).unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.probes, (1, 0), "of a few quads, of every quad");
    let (count, wrong) = pick_wrong(&scene, |x, y| pick_texel(element((y & !1) + x / 8)));
    assert_eq!(count, 0, "{count} pixels wrong: {wrong:#?}");
}

/// G2711 (card #3652): the host compiles a long fragment shader one time, for
/// each pipeline that has it. The same draws come a second time as strips of one
/// triangle, which are pipelines of their own, and both pictures are right.
#[test]
fn pipelines_share_their_long_fragment_shader() {
    use super::vdm_tests::pack;
    let scene = pick_scene("pick", 0);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.parts_from(1);
    let ram = GuestAddress(fuzzing::RAM);
    let mut before = vec![0u8; fuzzing::RAM_BYTES];
    scene.memory.read_slice(&mut before, ram).unwrap();
    let mut made = Vec::new();
    for primitive in [6, 9] {
        scene.memory.write_slice(&before, ram).unwrap();
        let draw = |primitive| {
            let on = |name| (name, 1);
            let counts = [
                "Index count present",
                "Instance count present",
                "Start present",
            ];
            let fields = [("Primitive", primitive)].into_iter().chain(counts.map(on));
            pack("Index List", &fields.collect::<Vec<_>>())
        };
        let mut stream = read(&scene, STREAM, 0x100);
        for word in stream
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .filter(|w| **w == *draw(6))
        {
            word.copy_from_slice(&draw(primitive));
        }
        let at = GuestAddress(more_phys(STREAM));
        scene.memory.write_slice(&stream, at).unwrap();
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{primitive}: {notes:?}");
        let (count, wrong) = pick_wrong(&scene, |x, y| pick_texel(pick_element(x, y, 0)));
        assert_eq!(count, 0, "{primitive}: {count} pixels wrong: {wrong:#?}");
        made.push(renderer.shared_parts());
    }
    let [(pipelines, parts), second] = made[..] else {
        panic!("{made:?}")
    };
    // The probe and the draw have a shader each.
    assert!(parts >= 2 && pipelines == parts, "{made:?}");
    assert_eq!(second, (2 * pipelines, parts));
}

/// G2676 (card #3645): a card with a memory of its own has the set of a probe
/// there and copies it for the CPU, any other device has it in the host's. The
/// keys are the same, so the picture is.
#[test]
fn the_set_of_a_probe_is_in_the_memory_of_a_card_that_has_its_own() {
    for own in [true, false] {
        let scene = pick_scene("pick", 0);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        renderer.own_memory(own);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{own}: {notes:?}");
        assert_eq!(renderer.copied_sets() > 0, own);
        let (count, wrong) = pick_wrong(&scene, |x, y| pick_texel(pick_element(x, y, 0)));
        assert_eq!(count, 0, "{own}: {count} pixels wrong: {wrong:#?}");
    }
}

/// G3080 (card #3729): the sets and the keys of a pass of many draws are in a
/// buffer each. With buffers for each draw the pass had more than what waits
/// for a job, and the second frame of the same draws made most of them again.
#[test]
fn a_pass_of_many_probed_draws_makes_no_buffer_again() {
    const LONG_STREAM: u64 = TILED + 0xc000;
    let more = |va: u64| GuestAddress(more_phys(va));
    for own in [false, true] {
        let scene = pick_scene("pick", 0);
        let stream = read(&scene, STREAM, 0x100);
        let draw = super::vdm_tests::Stream::new().draw(6, 3, 0).words.clone();
        let at = stream
            .windows(draw.len())
            .position(|w| *w == draw[..])
            .expect("the first draw");
        let (before, rest) = stream.split_at(at);
        let (both, after) = rest.split_at(2 * draw.len());
        let long = [before, &both.repeat(MANY / 2), after].concat();
        scene.memory.write_slice(&long, more(LONG_STREAM)).unwrap();
        let params = fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1;
        scene.kwrite64(params + layout::vertex::VDM_CTRL_STREAM_BASE, LONG_STREAM);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        renderer.own_memory(own);
        let start = GuestAddress(fuzzing::RAM);
        let mut driver = vec![0u8; super::kept_texture_tests::DRIVER];
        scene.memory.read_slice(&mut driver, start).unwrap();
        for frame in 0..3 {
            scene.memory.write_slice(&driver, start).unwrap();
            pick_buffer(&scene, frame);
            let notes = run_job(&scene, &mut renderer);
            assert!(notes.is_empty(), "{own}, frame {frame}: {notes:?}");
            assert_eq!(renderer.timing().unwrap().draws, MANY);
            let (count, wrong) = pick_wrong(&scene, |x, y| pick_texel(pick_element(x, y, frame)));
            assert_eq!(count, 0, "{own}, frame {frame}: {count} wrong: {wrong:#?}");
            let made = renderer.costs().made.get();
            assert!(frame == 0 || made.n == 0, "{own}, frame {frame}: {made:?}");
        }
    }
}

/// The draws of that pass.
const MANY: usize = 140;

/// G3021 (card #3707): the barrier of a fragment shader is an atomic operation
/// on one word, for each pixel. A card with a memory of its own has the word
/// there and not behind the bus, any other device in the host's. The picture is
/// the same.
#[test]
fn the_word_of_a_draws_barrier_is_in_the_memory_of_a_card_that_has_its_own() {
    use super::vulkan::Reads;
    for (own, reads) in [(true, Reads::Shaders), (false, Reads::Device)] {
        let scene = pick_scene("pick", 0);
        let at = GuestAddress(more_phys(PICK_CODE));
        scene.memory.write_slice(&chained_pick(0), at).unwrap();
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        renderer.own_memory(own);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{own}: {notes:?}");
        assert_eq!(renderer.barrier_word(), Some(reads));
        let (count, wrong) = pick_wrong(&scene, |x, y| pick_texel(pick_element(x, y, 0)));
        assert_eq!(count, 0, "{own}: {count} pixels wrong: {wrong:#?}");
    }
}

/// `pick`'s main part with `links` more samples behind its first: each of the
/// element that six bits of the red of the texel before name.
/// `shr r10, r12, 17`, `and r10, r10, 63`, `shl r11, r10, 6`,
/// `iadd r11, r11, u13` and the first sample again, at `r11`. Then a memory
/// barrier, as the guest's programs have one.
fn chained_pick(links: usize) -> Vec<u8> {
    const LINK: [u8; 44] = [
        0xae, 0xa9, 0x00, 0x80, 0x29, 0x11, 0x00, 0x00, 0xfe, 0x29, 0xd4, 0xf2, 0x83, 0x00, 0xae,
        0x2d, 0x00, 0x40, 0x29, 0x06, 0x00, 0x00, 0x0e, 0x2d, 0xd6, 0xa6, 0x59, 0x00, 0x00, 0x00,
        0x31, 0xb1, 0x10, 0x0a, 0xd6, 0x62, 0x5f, 0x43, 0x04, 0x00, 0x00, 0x00, 0x38, 0x00,
    ];
    let mut code = vk_program("pick");
    // The main part is at 0x100 and the `if` behind its first sample at 0xd0.
    let tail = code.split_off(0x100 + 0xd0);
    for _ in 0..links {
        code.extend(LINK);
    }
    // `memory_barrier`, which changes no guest memory.
    code.extend([0xf5, 0x96]);
    code.extend(tail);
    code
}

/// G2395 (card #3597): a draw whose texel names the next texture. The probe
/// gives zero for each sample, so it sees no texture past the first; the real
/// pass finds the others, one link in each pass, and only the last pass, which
/// misses none, is written.
#[test]
fn textures_that_the_texels_of_others_name_are_drawn() {
    let program = vmlab_hv_agx::program::from_parts(&chained_pick(1)[0x100..], None).unwrap();
    let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
    let text = text.join("\n");
    for want in ["r12, 17", "r10, 63", "r10, 6", "du8, r11, r1h, r8, r5l"] {
        assert!(text.contains(want), "{want} in\n{text}");
    }
    let next = |i: u32| (f32::from(pick_texel(i)[0]) / 255.0).to_bits() >> 17 & 63;
    for links in 1..3 {
        let scene = pick_scene("pick", 0);
        let code = chained_pick(links);
        let at = GuestAddress(more_phys(PICK_CODE));
        scene.memory.write_slice(&code, at).unwrap();
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{links}: {notes:?}");
        let (count, wrong) = pick_wrong(&scene, |x, y| {
            let first = pick_element(x, y, 0);
            pick_texel((0..links).fold(first, |i, _| next(i)))
        });
        assert_eq!(count, 0, "{links}: {count} pixels wrong: {wrong:#?}");
    }
}

/// G2395 (card #3597): a pass that runs again starts from what guest memory
/// holds, not from what the pass before it drew. The target stays on the device,
/// the job has no background program, and the draw of
/// [`textures_that_the_texels_of_others_name_are_drawn`] adds its texel to the
/// tile: each pixel has the texel added one time. With two links the first pass
/// adds the texel of element 0 to the pixels whose second texture it misses.
#[test]
fn a_pass_that_runs_again_starts_from_guest_memory() {
    // `ld_tile r12..r15, 0, 255, 0, u8norm, xyzw`, and `fadd` of r12 to r4, r13
    // to r5, r14 to r6 and r15 to r7.
    const ADD: [u8; 32] = [
        0x49, 0x31, 0x00, 0x04, 0xf8, 0xfc, 0x00, 0x03, 0xaa, 0x91, 0xc8, 0x82, 0x2d, 0x00, 0xaa,
        0x95, 0xca, 0xa2, 0x2d, 0x00, 0xaa, 0x99, 0xcc, 0xc2, 0x2d, 0x00, 0xaa, 0x9d, 0xce, 0xe2,
        0x2d, 0x00,
    ];
    let pattern = |x: u32, y: u32| [x as u8, y as u8 ^ 0x33, 0x11, 0x07];
    let next = |i: u32| (f32::from(pick_texel(i)[0]) / 255.0).to_bits() >> 17 & 63;
    for links in 1..3 {
        let scene = pick_scene("pick", 0);
        let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
        scene.kwrite32(params + layout::fragment::BG_USC, 0);
        let mut code = chained_pick(links);
        // Before the `st_tile` and the `stop` at the end.
        let tail = code.split_off(code.len() - 10);
        code.extend(ADD);
        code.extend(tail);
        let program = vmlab_hv_agx::program::from_parts(&code[0x100..], None).unwrap();
        let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
        let text = text.join("\n");
        for want in ["r12_r13_r14_r15, 0, 255", "r4, ^r4, ^r12", "r7, ^r7, ^r15"] {
            assert!(text.contains(want), "{want} in\n{text}");
        }
        let at = GuestAddress(more_phys(PICK_CODE));
        scene.memory.write_slice(&code, at).unwrap();
        fill_linear(&scene, pattern);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        // Without a watch each pass reads the whole target again.
        let watch = super::kept_tests::Watch::on(&scene.memory);
        assert!(renderer.watch_slot().set(watch).is_ok());
        if open(&mut renderer).is_none() {
            return;
        }
        renderer.stays_from(0);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{links}: {notes:?}");
        let (count, wrong) = pick_wrong(&scene, |x, y| {
            let first = pick_element(x, y, 0);
            let texel = pick_texel((0..links).fold(first, |i, _| next(i)));
            let held = pattern(x, y);
            std::array::from_fn(|c| held[c].saturating_add(texel[c]))
        });
        assert_eq!(count, 0, "{links}: {count} pixels wrong: {wrong:#?}");
    }
}

/// GZ31a (C1) on the host: the `tex2d` frame of
/// [`a_pick_of_64_textures_runs_the_probe_and_the_table_on_the_device`],
/// its texture named as Mesa's Vulkan driver names the view of one level
/// of a block-compressed image in a format of its blocks: levels 0 to 1
/// of sides that give one level (`pack_texture` of `hk_image_view.c`).
/// Of a linear image of one level, and of a GPU-tiled mipmapped one of 1
/// by 1, as the last level of an image is. The draw samples its level 0,
/// and every pixel is the texel.
#[test]
fn a_view_of_one_level_named_as_levels_0_to_1_samples_its_level() {
    use super::miptree::{Element, Miptree, Shape, Tiling};
    use super::texture::{Dimension, Texture, encode_texture};
    for (what, tiling, mipmapped) in [
        ("linear, one level", Tiling::Linear, false),
        ("GPU-tiled, mipmapped 1 by 1", Tiling::Gpu, true),
    ] {
        let fixed = 0;
        let scene = pick_scene("tex2d", fixed);
        let shape = Shape {
            tiling,
            element: Element::pixel(4),
            width: 1,
            height: 1,
            layers: 1,
            mipmapped,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: if tiling == Tiling::Linear { 16 } else { 0 },
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        };
        let tree = Miptree::new(shape).unwrap();
        assert_eq!(tree.levels.len(), 1, "{what}");
        let texels = PICK_TEXTURES + 128 * u64::from(fixed);
        assert!(
            texels + tree.size <= PICK_HEAP,
            "{what}: {} bytes",
            tree.size
        );
        let mut guest = vec![0u8; tree.size as usize];
        tree.to_guest(&pick_texel(50), &mut guest);
        scene
            .memory
            .write_slice(&guest, GuestAddress(more_phys(texels)))
            .unwrap();
        let tex = encode_texture(&Texture {
            dimension: Dimension::D2,
            channels: 0x28,
            kind: 0,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 1,
            address: texels,
            acceleration: None,
            sparse: false,
            shape,
        });
        scene
            .memory
            .write_slice(
                &tex,
                GuestAddress(more_phys(PICK_SET + PICK_COMBINED + 64 * u64::from(fixed))),
            )
            .unwrap();
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{what}: {notes:?}");
        let (count, wrong) = pick_wrong(&scene, |_, _| pick_texel(50));
        assert_eq!(count, 0, "{what}: {count} pixels wrong: {wrong:#?}");
    }
}

// ---------------------------------------------------------------------
// GZ25: occlusion queries, and draws that kernels write.

/// The job's buffer of occlusion results (`isp_oclqry_base`), eight slots.
const QUERIES: u64 = USC_PAGE + 0x2600;

/// The occlusion slot `n` of the scene.
fn query_slot(scene: &Scene, n: u64) -> u64 {
    u64::from_le_bytes(read(scene, QUERIES + 8 * n, 8).try_into().unwrap())
}

/// A PPP record that sets the visibility mode (0 none, 2 counting, 3
/// boolean) and the occlusion slot, with the scissor enable of the
/// triangle scene's fragment control, at `va`; the stream's PPP block.
fn query_record(scene: &Scene, va: u64, mode: u64, index: u64) -> (u64, u64) {
    use super::vdm_tests::{header, pack};
    let record = [
        header(&[("Fragment control", 1), ("Occlusion query", 1)]),
        pack(
            "Fragment control",
            &[("Scissor enable", 1), ("Visibility mode", mode)],
        ),
        pack("Fragment occlusion query", &[("Index", index)]),
    ]
    .concat();
    scene
        .memory
        .write_slice(&record, GuestAddress(more_phys(va)))
        .unwrap();
    (va, record.len() as u64 / 4)
}

/// GD21 and GU17 on the host: the triangle scene draws a quad that covers
/// the left half of the 100 by 70 framebuffer, as two triangles, under each
/// visibility mode of `Fragment control` with the slot of `Fragment
/// occlusion query`. The counting query adds exactly the 3,500 samples of
/// the half to what its slot held; the boolean one sets its slot to 1; the
/// quad drawn again with the mode `None` counts nothing though the slot
/// index stays in the PPP state; a triangle outside the framebuffer leaves
/// its counting slot as it was; and the slots no draw names are not
/// written.
#[test]
fn an_occlusion_query_counts_the_samples_of_a_half_covered_quad_exactly() {
    use super::vdm_tests::Stream;
    let vertices = [
        [-1.0, -1.0],
        [0.0, -1.0],
        [0.0, 1.0],
        [-1.0, -1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
        [2.0, 2.0],
        [3.0, 2.0],
        [2.0, 3.0],
    ];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::OCLQRY_BASE, QUERIES);
    let before: [u64; 8] = [1000, 0, 77, 9, 0xaaaa, 0xbbbb, 0xcccc, 0xdddd];
    let bytes: Vec<u8> = before.iter().flat_map(|v| v.to_le_bytes()).collect();
    scene
        .memory
        .write_slice(&bytes, GuestAddress(more_phys(QUERIES)))
        .unwrap();
    // The stream of `triangle_scene` up to its draws, then a PPP update
    // in front of each draw.
    let mut s = Stream::new();
    s.push(&read(&scene, STREAM, 36));
    let records = RECORDS + 0x100;
    s.ppp(query_record(&scene, records, 2, 0)).draw(6, 6, 0);
    s.ppp(query_record(&scene, records + 0x20, 3, 1))
        .draw(6, 6, 0);
    s.ppp(query_record(&scene, records + 0x40, 0, 0))
        .draw(6, 6, 0);
    s.ppp(query_record(&scene, records + 0x60, 2, 2))
        .draw(6, 3, 6);
    s.terminate();
    scene
        .memory
        .write_slice(&s.words, GuestAddress(more_phys(STREAM)))
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 4);
    let half = u64::from(WIDTH / 2 * HEIGHT);
    assert_eq!(half, 3500);
    let got: Vec<u64> = (0..8).map(|n| query_slot(&scene, n)).collect();
    let mut want = before;
    want[0] += half;
    want[1] = 1;
    assert_eq!(got, want);
    // The quad is drawn: its colour left, the clear colour right.
    assert!(near(pixel_at(&scene, 10, 10), TRI_COLOUR));
    assert!(near(pixel_at(&scene, 90, 10), COLOUR));
}

/// Where the end-of-tile program of [`a_job_that_stores_no_render_target_runs_its_draws_and_counts_their_samples`]
/// is: a `stop` alone.
const EMPTY_EOT_CODE: u64 = USC_PAGE + 0x2700;

/// R1 of GZ25b on the host: the render pass of dEQP's occlusion cases,
/// whose colour attachment has `storeOp` DONT_CARE, so that its end-of-tile
/// program stores no render target and names no PBE. The job still runs
/// its draws: the counting query of the quad on the left half of the frame
/// adds its 3,500 samples, the one of the triangle outside the frame adds
/// none, and the background program's clear and the draws' colour, which
/// go to a render target number with no host attachment, write no byte of
/// the target's memory.
#[test]
fn a_job_that_stores_no_render_target_runs_its_draws_and_counts_their_samples() {
    use super::vdm_tests::Stream;
    let vertices = [
        [-1.0, -1.0],
        [0.0, -1.0],
        [0.0, 1.0],
        [-1.0, -1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
        [2.0, 2.0],
        [3.0, 2.0],
        [2.0, 3.0],
    ];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    // The end-of-tile program of a pass that stores nothing: no Texture
    // word, and a `stop`.
    write(EMPTY_EOT_CODE, &[0x88, 0x00]);
    write(EOT_WORDS, &program_words(&[], EMPTY_EOT_CODE, 0, None));
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::OCLQRY_BASE, QUERIES);
    write(QUERIES, &[0u8; 16]);
    let mut s = Stream::new();
    s.push(&read(&scene, STREAM, 36));
    let records = RECORDS + 0x100;
    s.ppp(query_record(&scene, records, 2, 0)).draw(6, 6, 0);
    s.ppp(query_record(&scene, records + 0x20, 2, 1))
        .draw(6, 3, 6);
    s.terminate();
    write(STREAM, &s.words);
    let before = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    assert_eq!(query_slot(&scene, 0), u64::from(WIDTH / 2 * HEIGHT));
    assert_eq!(query_slot(&scene, 1), 0);
    assert!(
        read(&scene, LINEAR, (STRIDE * HEIGHT) as usize) == before,
        "the target's memory is not written"
    );
}

/// GZ25d: a draw that blends into an attachment the job does not store,
/// as dEQP's passes whose colour attachment has `storeOp` DONT_CARE. The
/// blended scene with an end-of-tile program that is a `stop` alone: the
/// fragment shader's `ld_tile` of render target 0's offset reads a host
/// attachment that is not written back. The job runs both draws, the
/// depth buffer it stores holds each front triangle's depth, and no byte
/// of the target's memory changes.
#[test]
fn a_draw_that_blends_into_an_unstored_attachment_runs_and_stores_its_depth() {
    let scene = blend_scene(false);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    write(EMPTY_EOT_CODE, &[0x88, 0x00]);
    write(EOT_WORDS, &program_words(&[], EMPTY_EOT_CODE, 0, None));
    let before = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    let reference = blend_reference(1.0, false);
    let stored = stored_depths(&scene);
    let (mut checked, mut wrong) = (0, Vec::new());
    for (at, r) in reference.iter().enumerate() {
        let Some((_, z)) = r else { continue };
        checked += 1;
        if stored[at] != *z {
            wrong.push(format!("depth at {at}: {}, not {z}", stored[at]));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {checked} wrong: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
    assert!(
        read(&scene, LINEAR, (STRIDE * HEIGHT) as usize) == before,
        "the target's memory is not written"
    );
}

/// Where the second fragment shader of [`layer_scene`] and its words are.
const FS2_CODE: u64 = USC_PAGE + 0x2700;
const FS2_WORDS: u64 = USC_PAGE + 0x2780;

/// G376 (card #3018): a pass of one RGBA8 target at tile offset 0 whose
/// first draw writes its colour at tile offset 8 as `u8norm`, which the job
/// does not store, over a part of the target, and whose second draw, over
/// all of it, runs the words `second`.
fn layer_scene(second: &[&str]) -> Scene {
    layer_scene_at(0x84, second)
}

/// [`layer_scene`], whose first draw writes its colour as the byte `place` of
/// its `st_tile` says: the format in the low four bits, and the tile offset
/// from bit 4 up.
fn layer_scene_at(place: u8, second: &[&str]) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let vertices = [
        [-1.0, -1.0],
        [0.9, -1.0],
        [-1.0, 0.9],
        [-1.0, -1.0],
        [3.0, -1.0],
        [-1.0, 3.0],
    ];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    // The one `st_tile` of the first shader (its offset is in bits 28:34).
    let mut code = tri_program("uniform").0;
    let at: Vec<usize> = (0..code.len() - 7)
        .step_by(2)
        .filter(|i| code[*i] == 0x09 && code[i + 3] == 0x04 && code[i + 5..i + 7] == [0xfc, 0])
        .collect();
    assert_eq!(at.len(), 1, "{at:?}");
    code[at[0] + 3] = place;
    write(&scene, FS_CODE, &code);
    let hex = second.concat();
    let second: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    write(&scene, FS2_CODE, &second);
    write(&scene, FS2_WORDS, &program_words(&[], FS2_CODE, 0, None));
    let record = [
        header(&[("Fragment shader", 1)]),
        pack("Fragment Shader Word 0", &[("Uniform register count", 64)]),
        pack(
            "Fragment Shader Word 1",
            &[("Pipeline", FS2_WORDS - fuzzing::UVA)],
        ),
        pack("Fragment Shader Word 2", &[]),
        pack("Fragment Shader Word 3", &[]),
    ]
    .concat();
    let records = RECORDS + 0x200;
    write(&scene, records, &record);
    let mut s = Stream::new();
    s.push(&read(&scene, STREAM, 36));
    s.draw(6, 3, 0)
        .ppp((records, record.len() as u64 / 4))
        .draw(6, 3, 3);
    s.terminate();
    write(&scene, STREAM, &s.words);
    scene
}

/// G376 (card #3018): a draw reads the tile at an offset that the job does
/// not store and that its own program does not write: it gets what a draw
/// before it wrote there, and zero where none did. The second program loads
/// tile offset 8 as `u8norm` and stores it at offset 0.
#[test]
fn a_draw_reads_what_a_draw_before_it_wrote_at_an_offset_that_is_not_stored() {
    let scene = layer_scene(&["480c0000", "49100084f8fc0003", "09100004f0fc0003", "8800"]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(near(pixel_at(&scene, 10, 10), TRI_COLOUR));
    assert_eq!(pixel_at(&scene, 90, 60), [0; 4]);
}

/// G2557 (card #3638): a target of the 32-bit extended range format has six
/// bytes in the tile, so a second target of four half floats that the job does
/// not store is at tile offset 6. The first draw writes it, and the second one
/// loads it as `f16` and stores its colour into the target at offset 0.
#[test]
fn a_target_that_is_not_stored_is_behind_the_six_bytes_of_an_extended_range_one() {
    let scene = layer_scene_at(
        0x63,
        &["480c0000", "49100063f8fc0003", "09100003f0fc0003", "8800"],
    );
    half_float_target(&scene);
    let layout = Layout::Linear { stride: WIDTH * 4 };
    let (channels, bgra) = (values::R10G10B10A2, [2, 1, 0, 3]);
    let pbe = target::encode_pbe(channels, values::XR, bgra, WIDTH, HEIGHT, LINEAR, layout);
    write(&scene, PBE0, &pbe);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let number = |[r, g, b]: [u32; 3]| b | g << 10 | r << 20 | 3 << 30;
    // The red of the first draw where it drew, and zeros where it did not.
    for ((x, y), want) in [((10, 10), [894, 384, 384]), ((90, 60), [384; 3])] {
        let at = LINEAR + u64::from((y * WIDTH + x) * 4);
        assert_eq!(
            read(&scene, at, 4),
            number(want).to_le_bytes(),
            "({x}, {y})"
        );
    }
}

/// G2757 (card #3656): the same behind a target of four halves, of which the
/// second draw stores the colour alone: the wide extended range format and
/// plain half floats.
#[test]
fn a_target_that_is_not_stored_is_behind_the_colour_of_four_halves() {
    // The red of the first draw where it drew, and zeros where it did not. The
    // extended range format holds them blue first, in the upper ten bits of
    // each 16.
    let xr = (
        values::XR,
        [2, 1, 0, 3],
        [384 << 6, 384 << 6, 894 << 6],
        384 << 6,
    );
    let float = (values::FLOAT, RGBA, [0x3c00, 0, 0], 0);
    for (kind, order, drawn, zero) in [xr, float] {
        let scene = layer_scene_at(
            0x63,
            &["480c0000", "49100063f8fc0003", "0910000370fc0003", "8800"],
        );
        half_float_target(&scene);
        let layout = Layout::Linear { stride: WIDTH * 8 };
        let channels = values::R16G16B16A16;
        let pbe = target::encode_pbe(channels, kind, order, WIDTH, HEIGHT, LINEAR, layout);
        write(&scene, PBE0, &pbe);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{kind}: {notes:?}");
        for ((x, y), want) in [((10, 10), drawn), ((90, 60), [zero; 3])] {
            let at = LINEAR + u64::from((y * WIDTH + x) * 8);
            let want: Vec<u8> = want.iter().flat_map(|c: &u16| c.to_le_bytes()).collect();
            assert_eq!(read(&scene, at, 6), want, "{kind}: ({x}, {y})");
        }
    }
}

/// G376: a draw that reads that place in another layout than the one it was
/// written in is refused by name, with nothing written. The second program
/// loads tile offset 8 as `f16`.
#[test]
fn a_read_of_a_place_written_in_another_layout_is_refused_by_name() {
    let scene = layer_scene(&["480c0000", "49100083f8fc0003", "09100004f0fc0003", "8800"]);
    let before = read(&scene, LINEAR, 4);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    let why = "a read of tile offset 8 as Half, whose bytes a program of the pass wrote at tile offset 8 as Unorm8 (G376)";
    assert!(notes.iter().any(|n| n.contains(why)), "{notes:?}");
    assert_eq!(read(&scene, LINEAR, 4), before);
}

/// N1 of the review of card #3028: a draw's fragment shader whose tile store
/// a register places (bit 23 of `st_tile`, G473) is refused by name, with
/// nothing written.
#[test]
fn a_draw_whose_tile_store_a_register_places_is_refused_by_name() {
    let scene = layer_scene(&["480c0000", "49100084f8fc0003", "09108004f0fc0003", "8800"]);
    let before = read(&scene, LINEAR, 4);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    let why = "a tile store placed by a register in a draw's fragment shader (G473)";
    assert!(notes.iter().any(|n| n.contains(why)), "{notes:?}");
    assert_eq!(read(&scene, LINEAR, 4), before);
}

/// G376: the places of a pass keep one render target number each, whatever
/// program names them first, and a read is right only of bytes last written
/// in its layout and at its offset, outside every stored target.
#[test]
fn the_places_of_the_tile_that_are_not_stored_are_those_of_the_whole_pass() {
    use background::{Contents, TileAccess, TileKind};
    let targets = [Target {
        index: 1,
        format: Format::Rgba8Unorm,
        layout: Layout::Linear { stride: STRIDE },
        width: WIDTH,
        height: HEIGHT,
        address: LINEAR,
        view: target::View::PLAIN,
    }];
    let tile = target::Tilebuffer {
        offsets: vec![(0, 1)],
        samples: 1,
        layered: false,
        dropped: Vec::new(),
    };
    let access = |offset, kind, bytes, reads| TileAccess {
        offset,
        kind,
        bytes,
        reads,
        writes: !reads,
        mixed: false,
    };
    let mut places = Vec::new();
    let mut map = |accesses: &[TileAccess]| {
        background::unstored_map(accesses, &targets, &tile, &mut places)
            .unwrap()
            .0
    };
    let half = |offset, reads| access(offset, TileKind::Half, 8, reads);
    let small = |offset, reads| access(offset, TileKind::Unorm8, 4, reads);
    assert_eq!(map(&[half(8, false)]), [(0, 1), (8, 2)]);
    assert_eq!(map(&[small(4, false)]), [(0, 1), (4, 3)]);
    assert_eq!(map(&[small(8, false)]), [(0, 1), (8, 4)]);
    assert_eq!(
        map(&[small(4, true), half(8, true)]),
        [(0, 1), (4, 3), (8, 2)]
    );

    let mut contents = Contents::default();
    let mut follow = |a: TileAccess| contents.follow(&[a], &targets, &tile);
    follow(half(8, false)).unwrap();
    follow(small(4, false)).unwrap();
    follow(half(8, true)).unwrap();
    follow(small(4, true)).unwrap();
    // The bytes 12 to 15 are another layer now, so the halves are gone.
    follow(small(12, false)).unwrap();
    assert!(follow(half(8, true)).unwrap_err().contains("offset 12"));
    follow(small(12, true)).unwrap();
    let e = follow(small(2, true)).unwrap_err();
    assert!(e.contains("inside render target 1"), "{e}");
}

/// N2 of the review of #3018 (card #3028): one program writes an offset that
/// is not stored in two layouts and does not read it. It is taken, but
/// neither it nor a later draw may read the offset, in either layout. The
/// programs are the words of [`layer_scene`]'s tests: `st_tile` at offset 8
/// as `u8norm` and as `f16`, then `ld_tile` there.
#[test]
fn a_place_that_one_program_wrote_in_two_layouts_is_not_read() {
    use background::{Contents, TileKind, unstored_accesses};
    let (small, half) = ("09100084f0fc0003", "09100083f0fc0003");
    let (read_small, read_half) = ("49100084f8fc0003", "49100083f8fc0003");
    let tile = target::Tilebuffer::default();
    let accesses = |words: &[&str]| {
        let hex = [words.concat().as_str(), "8800"].concat();
        let code: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
        unstored_accesses(&program, &tile)
    };
    let both = accesses(&[small, half]).unwrap();
    assert_eq!(both.len(), 1);
    assert!(both[0].mixed && both[0].writes && !both[0].reads);
    assert_eq!((both[0].kind, both[0].bytes), (TileKind::Unorm8, 8));
    for (read, kind) in [(read_small, "Unorm8"), (read_half, "Half")] {
        let mut contents = Contents::default();
        contents.follow(&both, &[], &tile).unwrap();
        let why = contents
            .follow(&accesses(&[read]).unwrap(), &[], &tile)
            .unwrap_err();
        let want = format!("offset 8 as {kind}, whose bytes");
        assert!(why.contains(&want), "{why}");
        assert!(why.contains("and in another layout"), "{why}");
        // A later write in one layout makes the place whole again.
        let again = if kind == "Half" { half } else { small };
        contents
            .follow(&accesses(&[again]).unwrap(), &[], &tile)
            .unwrap();
        contents
            .follow(&accesses(&[read]).unwrap(), &[], &tile)
            .unwrap();
        // Its own read after both writes.
        assert!(accesses(&[small, half, read]).is_err());
    }
}

/// The triangle scene's stream with the PPP record of its state written
/// again with no fragment shader (GZ25d): its header without the
/// `Fragment shader` bit and the record without the four words of it,
/// which are last. The stream up to its draws: the barrier, the vertex
/// shader and that record.
fn without_fragment_shader(scene: &Scene) -> super::vdm_tests::Stream {
    use super::vdm_tests::{Stream, header};
    let bytes = read(scene, RECORDS, 0x100);
    let mut h = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let fs = u32::from_le_bytes(header(&[("Fragment shader", 1)]).try_into().unwrap());
    assert_ne!(h & fs, 0);
    h &= !fs;
    // Header, fragment control, two faces, depth bias/scissor, viewport
    // control, six words of viewport, cull: then the shader's four.
    let len = 4 * (1 + 1 + 2 + 1 + 1 + 6 + 1);
    let mut record = h.to_le_bytes().to_vec();
    record.extend_from_slice(&bytes[4..len]);
    let records = RECORDS + 0x200;
    scene
        .memory
        .write_slice(&record, GuestAddress(more_phys(records)))
        .unwrap();
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(VS_WORDS - fuzzing::UVA, 5)
        .ppp((records, record.len() as u64 / 4));
    s
}

/// R3 of `GZ25c-REPORT.md` on the host (GZ25d): dEQP's
/// `draw_points_no_color_attachments` and `no_attachments_*` draw with no
/// fragment shader in the PPP state. The draw runs as a host pipeline of
/// the vertex stage alone: the counting query of the quad on the left half
/// adds its 3,500 samples, the triangle outside the frame adds none, and
/// the draws write no colour, so the target holds the clear colour.
#[test]
fn a_draw_with_no_fragment_shader_counts_its_samples_and_writes_no_colour() {
    let vertices = [
        [-1.0, -1.0],
        [0.0, -1.0],
        [0.0, 1.0],
        [-1.0, -1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
        [2.0, 2.0],
        [3.0, 2.0],
        [2.0, 3.0],
    ];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::OCLQRY_BASE, QUERIES);
    scene
        .memory
        .write_slice(&[0u8; 16], GuestAddress(more_phys(QUERIES)))
        .unwrap();
    let mut s = without_fragment_shader(&scene);
    let records = RECORDS + 0x100;
    s.ppp(query_record(&scene, records, 2, 0)).draw(6, 6, 0);
    s.ppp(query_record(&scene, records + 0x20, 2, 1))
        .draw(6, 3, 6);
    s.terminate();
    scene
        .memory
        .write_slice(&s.words, GuestAddress(more_phys(STREAM)))
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    assert_eq!(query_slot(&scene, 0), u64::from(WIDTH / 2 * HEIGHT));
    assert_eq!(query_slot(&scene, 1), 0);
    for (x, y) in [(10, 10), (40, 60), (90, 10)] {
        assert!(near(pixel_at(&scene, x, y), COLOUR), "({x}, {y})");
    }
}

/// R3 with the depth test (GZ25d): the blended scene with no fragment
/// shader. The depth buffer stored in guest memory holds each front
/// triangle's depth where the reference is sure of it, exactly, as with
/// the fragment shader, and every pixel keeps the clear colour.
#[test]
fn a_draw_with_no_fragment_shader_writes_its_depth() {
    let scene = blend_scene_with(false, false, None, false);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    let reference = blend_reference(1.0, false);
    let stored = stored_depths(&scene);
    let mut wrong = Vec::new();
    let mut drawn = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if !near(pixel_at(&scene, x, y), COLOUR) {
                wrong.push(format!(
                    "colour at ({x}, {y}): {:?}",
                    pixel_at(&scene, x, y)
                ));
            }
            let Some((_, z)) = reference[(y * WIDTH + x) as usize] else {
                continue;
            };
            drawn += usize::from(z < 1.0);
            let got = stored[(y * WIDTH + x) as usize];
            if got != z {
                wrong.push(format!("depth at ({x}, {y}): {got}, not {z}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong, the first: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
    assert!(drawn > (WIDTH * HEIGHT / 4) as usize, "{drawn} pixels");
}

/// A visibility mode in a job that names no result buffer is refused by
/// name, before the device opens, and nothing is written (GD8).
#[test]
fn an_occlusion_query_with_no_result_buffer_is_refused_by_name() {
    use super::vdm_tests::Stream;
    let vertices = [[-0.9, -0.9], [0.9, -0.9], [0.0, 0.9]];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let mut s = Stream::new();
    s.push(&read(&scene, STREAM, 36));
    s.ppp(query_record(&scene, RECORDS + 0x100, 3, 0))
        .draw(6, 3, 0)
        .terminate();
    scene
        .memory
        .write_slice(&s.words, GuestAddress(more_phys(STREAM)))
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("draw 0: an occlusion query in a job whose isp_oclqry_base is 0")),
        "{notes:?}"
    );
    assert_eq!(read(&scene, LINEAR, 4), [0xee; 4], "nothing is written");
}

/// The render job of the triangle scene run straight through `renderer`:
/// the vertex job, then the fragment job with its stream.
fn run_render_direct(renderer: &mut VulkanRenderer, users: &mut UserVm) {
    let vertex = Job {
        pipe: pipe::VERTEX,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream: STREAM,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    renderer.run(&vertex, users).unwrap();
    let fragment = Job {
        pipe: pipe::FRAGMENT,
        fragment: Some(super::queue::Fragment {
            width: WIDTH,
            height: HEIGHT,
            usc_base: fuzzing::UVA,
            eot_usc: (EOT_WORDS - fuzzing::UVA) as u32 | 4,
            bg_usc: (BG_WORDS - fuzzing::UVA) as u32 | 4,
            zs: super::queue::ZsWords {
                scissor_base: SCISSORS,
                ..Default::default()
            },
            ..Default::default()
        }),
        ..vertex
    };
    renderer.run(&fragment, users).unwrap();
}

/// GF33's two proofs (GP-k), on the host. GD9: a compute job of Mesa's
/// `two_stores` writes `OUT[i] = i`, and the render job after it has an
/// indirect index list that names `OUT[3..7]`, so its draw is the words
/// the kernel wrote: 3 vertices from vertex 5, 4 instances, the right
/// triangle. Before the kernel the words are all `0xdeadbeef`, so the draw
/// is right only if the fragment job walked its stream after the compute
/// job's stores reached guest RAM. GD7: the same words then changed to a
/// draw from vertex 0, as a later kernel would write them, and the same
/// stream at the same address run again draws the left triangle and not
/// the right one: nothing parsed is kept across jobs by its address.
#[test]
fn a_draw_that_a_kernel_writes_is_read_after_the_kernel_and_never_kept_by_its_address() {
    use super::cdm_tests::Stream as Cdm;
    use super::vdm_tests::{Stream, pack};
    let vertices = [
        [-0.9, -0.8],
        [-0.1, -0.8],
        [-0.5, 0.8],
        [0.0, 0.0],
        [0.0, 0.0],
        [0.1, -0.8],
        [0.5, 0.8],
        [0.9, -0.8],
    ];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    let lists = compute_into(&scene, &["two_stores"]);
    let words = OUT_VA + 12;
    let mut s = Stream::new();
    s.push(&read(&scene, STREAM, 36));
    s.push(
        &[
            pack(
                "Index List",
                &[("Primitive", 6), ("Indirect buffer present", 1)],
            ),
            pack(
                "Index List: Indirect buffer",
                &[
                    ("Address hi", words >> 32),
                    ("Address lo", words & 0xffff_ffff),
                ],
            ),
        ]
        .concat(),
    );
    s.terminate();
    scene
        .memory
        .write_slice(&s.words, GuestAddress(more_phys(STREAM)))
        .unwrap();
    let mut c = Cdm::new();
    c.first_barrier();
    let a = c.words.len();
    c.direct([40, 1, 1], [8, 1, 1]).barrier().terminate();
    put_stream(&scene, c.words.clone(), &[(a, lists[0])]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    assert_eq!(out_words(&scene, 7)[3..], [UNWRITTEN; 4]);
    renderer.run(&compute_job(), &mut users).unwrap();
    assert_eq!(out_words(&scene, 7)[3..], [3, 4, 5, 6]);
    run_render_direct(&mut renderer, &mut users);
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let (left, right) = (
        [at(-0.5, -0.3), at(-0.5, 0.2)],
        [at(0.5, -0.3), at(0.5, 0.2)],
    );
    for (x, y) in right {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, TRI_COLOUR), "right at ({x}, {y}): {got:?}");
    }
    for (x, y) in left {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, COLOUR), "left at ({x}, {y}): {got:?}");
    }
    assert_eq!(renderer.timing().unwrap().draws, 1);
    let draw: Vec<u8> = [3u32, 1, 0, 0]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    scene
        .memory
        .write_slice(&draw, GuestAddress(out_phys(words)))
        .unwrap();
    run_render_direct(&mut renderer, &mut users);
    for (x, y) in left {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, TRI_COLOUR), "left at ({x}, {y}): {got:?}");
    }
    for (x, y) in right {
        let got = pixel_at(&scene, x, y);
        assert!(near(got, COLOUR), "right at ({x}, {y}): {got:?}");
    }
}

// ---------------------------------------------------------------------
// GZ26b4: the order and the write-back of a spilled render target.

/// The spilled render target of the scenes of GZ26b4: an RGBA8 image of
/// the framebuffer's size in the pages of the tiled target, which the
/// scenes do not store, and the table of `hk_usc_upload_spilled_rt_descs`
/// that names it as attachment 7, its PBE descriptor at `(2 * 7 + 1) * 24`.
const SPILLED: u64 = TILED;
const SPILLED_STRIDE: u32 = 4 * WIDTH;
const SPILL_TABLE: u64 = USC_PAGE + 0x2c00;
/// The words of each draw's fragment program, 0x40 bytes apart.
const SPILL_WORDS: u64 = USC_PAGE + 0x2e00;
const SPILL_PBE_AT: u64 = (2 * 7 + 1) * 24;

/// A fragment program that writes only the spilled attachment 7, its
/// colour from its uniforms, in the instructions of Mesa's epilog of the
/// corpus `vk_spill.jsonl` for that attachment (the store of the
/// fragment program at 0x192 to 0x1a0, 0xea, 0x460 to 0x484), less the
/// bounds check, with the colour of `u11`, `u13`, `u8` and `u9` as the
/// corpus program writes attachment 4, `imgw` from the PBE descriptor at
/// `u0 + 360`.
const SPILL_FS: &str = "f2021004 f2101104 7e2588088000 7e2181088000 72190200 7e294c0a8000 \
    7e0196098010 7e059a098010 7e0990098010 7e0d92098010 620568010000 f1819080c24b0001 \
    f5aa f5ae f5a9 f5ad f5aa f5ae f540 f5a9 8800";

fn spill_fs_code() -> Vec<u8> {
    let hex: String = SPILL_FS.split_whitespace().collect();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// The PBE descriptor of the spilled target, as the Vulkan driver writes
/// an EMRT one: a 2D array of one layer.
fn spill_pbe() -> Vec<u8> {
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::Dimension;
    encode_pbe(&WrittenImage {
        dimension: Dimension::D2Array,
        channels: values::R8G8B8A8.into(),
        kind: values::UNORM.into(),
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: SPILLED,
        shape: Shape {
            tiling: Tiling::Linear,
            element: Element::pixel(4),
            width: WIDTH,
            height: HEIGHT,
            layers: 1,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: SPILLED_STRIDE,
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        },
    })
}

/// The clear scene of the RGBA8 linear target with a vertex job whose
/// stream has one draw of a triangle for each of `draws`, in their order,
/// with Mesa's vertex shader of the triangle corpus and [`SPILL_FS`] of the
/// draw's colour; no face is culled.
fn spill_scene(draws: &[([[f32; 2]; 3], [f32; 4])]) -> Scene {
    spill_scene_with(draws, &spill_fs_code(), &spill_pbe())
}

/// [`spill_scene`] with the fragment program `fs_code` and the PBE
/// descriptor `pbe` of attachment 7 in the table.
fn spill_scene_with(draws: &[([[f32; 2]; 3], [f32; 4])], fs_code: &[u8], pbe: &[u8]) -> Scene {
    let draws: Vec<SpillDraw> = draws
        .iter()
        .map(|(t, colour)| (t.to_vec(), *colour, None))
        .collect();
    spill_scene_of(&draws, fs_code, pbe)
}

/// A draw of [`spill_scene_of`]: its triangles as a list, its colour, and
/// the visibility mode (2 counting, 3 boolean) and slot of its occlusion
/// query, if any.
type SpillDraw = (Vec<[f32; 2]>, [f32; 4], Option<(u64, u64)>);

/// [`spill_scene_with`] with draws of any number of triangles, each with
/// its occlusion query, if any (GZ33i).
fn spill_scene_of(draws: &[SpillDraw], fs_code: &[u8], pbe: &[u8]) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let rel = |va: u64| va - fuzzing::UVA;
    let vertices: Vec<[f32; 2]> = draws.iter().flat_map(|(t, _, _)| t.clone()).collect();
    let (code, p) = tri_program("pos2");
    write(VS_CODE, &code);
    let mut halves = [0u16; 32];
    let mut put32 = |half: u64, v: u32| {
        halves[half as usize] = v as u16;
        halves[half as usize + 1] = (v >> 16) as u16;
    };
    let vbo = p["vbo_base"].as_u64().unwrap();
    put32(vbo, VERTICES as u32);
    put32(vbo + 2, (VERTICES >> 32) as u32);
    put32(vbo + 4, vertices.len() as u32 - 1);
    put32(p["clip_z"].as_u64().unwrap(), 0.0f32.to_bits());
    put32(p["point_size"].as_u64().unwrap(), 1.0f32.to_bits());
    let bytes: Vec<u8> = halves.iter().flat_map(|h| h.to_le_bytes()).collect();
    write(VS_UNIFORMS, &bytes);
    write(
        VS_WORDS,
        &program_words(
            &[target::encode_uniform_word(0, 32, VS_UNIFORMS)],
            VS_CODE,
            0,
            None,
        ),
    );
    let floats: Vec<u8> = vertices
        .iter()
        .flatten()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    write(VERTICES, &floats);
    write(FS_CODE, fs_code);
    let mut table = vec![0u8; SPILL_PBE_AT as usize + 24];
    table[SPILL_PBE_AT as usize..].copy_from_slice(pbe);
    write(SPILL_TABLE, &table);
    write(
        SCISSORS,
        &pack(
            "Scissor",
            &[
                ("Max X", WIDTH.into()),
                ("Max Y", HEIGHT.into()),
                ("Max Z", 1.0f32.to_bits().into()),
            ],
        ),
    );
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::SCISSOR_BASE, SCISSORS);
    let f = |v: f32| u64::from(v.to_bits());
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    let mut s = Stream::new();
    s.barrier(false).vertex_shader(rel(VS_WORDS), 5);
    let mut records = RECORDS;
    let mut first = 0u64;
    for (n, (triangles, colour, query)) in draws.iter().enumerate() {
        // The draw's uniforms: the table at u0, its colour at u11, u13, u8
        // and u9 (the program's red, green, blue and alpha).
        let uniforms = FS_UNIFORMS + 0x80 * n as u64;
        let mut u = [0u8; 64];
        u[..8].copy_from_slice(&SPILL_TABLE.to_le_bytes());
        for (at, c) in [
            (44, colour[0]),
            (52, colour[1]),
            (32, colour[2]),
            (36, colour[3]),
        ] {
            u[at..at + 4].copy_from_slice(&c.to_le_bytes());
        }
        write(uniforms, &u);
        let words = SPILL_WORDS + 0x40 * n as u64;
        write(
            words,
            &program_words(
                &[target::encode_uniform_word(0, 28, uniforms)],
                FS_CODE,
                0,
                None,
            ),
        );
        let (mode, index) = query.unwrap_or((0, 0));
        let mut record = [
            header(&[
                ("Fragment control", 1),
                ("Fragment front face", 1),
                ("Fragment back face", 1),
                ("Depth bias/scissor", 1),
                ("Viewport", 1),
                ("Viewport count", 1),
                ("Cull", 1),
                ("Fragment shader", 1),
                ("Occlusion query", u64::from(query.is_some())),
            ]),
            pack(
                "Fragment control",
                &[("Scissor enable", 1), ("Visibility mode", mode)],
            ),
            pack(
                "Fragment face",
                &[("Depth function", 7), ("Disable depth write", 1)],
            ),
            pack(
                "Fragment face",
                &[("Depth function", 7), ("Disable depth write", 1)],
            ),
            pack("Depth bias/Scissor", &[("Scissor", 0)]),
            pack("Viewport control", &[]),
            pack(
                "Viewport",
                &[
                    ("Translate X", f(w / 2.0)),
                    ("Scale X", f(w / 2.0)),
                    ("Translate Y", f(h / 2.0)),
                    ("Scale Y", f(h / 2.0)),
                    ("Translate Z", f(0.5)),
                    ("Scale Z", f(0.5)),
                ],
            ),
            pack("Cull", &[("Front face CCW", 0), ("Flat shading vertex", 3)]),
            pack("Fragment Shader Word 0", &[("Uniform register count", 64)]),
            pack("Fragment Shader Word 1", &[("Pipeline", rel(words))]),
            pack("Fragment Shader Word 2", &[]),
            pack("Fragment Shader Word 3", &[]),
        ]
        .concat();
        if query.is_some() {
            record.extend(pack("Fragment occlusion query", &[("Index", index)]));
        }
        write(records, &record);
        let count = triangles.len() as u64;
        s.ppp((records, record.len() as u64 / 4))
            .draw(6, count, first);
        first += count;
        records += (record.len() as u64).next_multiple_of(16);
    }
    s.terminate();
    write(STREAM, &s.words);
    scene.kwrite64(
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::VDM_CTRL_STREAM_BASE,
        STREAM,
    );
    scene
}

/// Pixel (`x`, `y`) of the spilled target in guest memory.
fn spilled_at(scene: &Scene, x: u32, y: u32) -> [u8; 4] {
    let bytes = read(scene, SPILLED + u64::from(y * SPILLED_STRIDE + 4 * x), 4);
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

/// F3 and F4 of `GZ26b3-REPORT.md`: two overlapping draws whose fragment
/// shader writes only a spilled render target, by address. Where they
/// overlap the pixel is the colour of the later draw, in either order of
/// the two, so the second draw's stores come after the first's; where one
/// alone covers the pixel it is that draw's colour, and elsewhere the
/// image is as guest memory held it. The same with guest RAM imported and
/// with GD4's fallback, where the job reads its vertices from copies of
/// the pages and the stores into the copies are written back.
#[test]
fn overlapping_draws_into_a_spilled_render_target_keep_their_order_in_each_import_mode() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let left = [[-0.9, -0.9], [0.5, -0.9], [-0.2, 0.9]];
    let right = [[-0.5, -0.9], [0.9, -0.9], [0.2, 0.9]];
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let both = [at(0.0, -0.5), at(0.0, 0.2), at(-0.1, -0.8)];
    let left_only = [at(-0.6, -0.7), at(-0.7, -0.85)];
    let right_only = [at(0.6, -0.7), at(0.7, -0.85)];
    let neither = [at(0.0, 0.95), at(-0.95, 0.5), at(0.95, 0.5)];
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        for (first, second) in [((left, RED), (right, BLUE)), ((right, BLUE), (left, RED))] {
            let scene = spill_scene(&[first, second]);
            let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
            let Some(imported) = open(&mut renderer) else {
                return;
            };
            if mode == ImportMode::Copy {
                assert_eq!(imported, [Imported::Copy]);
            }
            let notes = run_job(&scene, &mut renderer);
            assert!(notes.is_empty(), "{mode:?}: {notes:?}");
            let what = |x: u32, y: u32| format!("{mode:?}, {:?} last, at ({x}, {y})", second.1);
            for (x, y) in both {
                let got = spilled_at(&scene, x, y);
                assert!(near(got, second.1), "{}: {got:?}", what(x, y));
            }
            for (x, y) in left_only {
                let got = spilled_at(&scene, x, y);
                assert!(near(got, RED), "{}: {got:?}", what(x, y));
            }
            for (x, y) in right_only {
                let got = spilled_at(&scene, x, y);
                assert!(near(got, BLUE), "{}: {got:?}", what(x, y));
            }
            for (x, y) in neither {
                assert_eq!(spilled_at(&scene, x, y), [0xee; 4], "{}", what(x, y));
            }
            // The target in the tilebuffer is the clear: the draws write
            // no output.
            for (x, y) in both.into_iter().chain(neither) {
                let got = pixel_at(&scene, x, y);
                assert!(
                    near(got, COLOUR),
                    "{}: the stored target {got:?}",
                    what(x, y)
                );
            }
        }
    }
}

/// G448 (card #3028): a draw samples an image that an earlier draw of its
/// pass stored by address, and sees that store and no later one, as on the
/// M1, where the texture is the memory. In one pass a triangle stores red,
/// two triangles over the framebuffer copy the image to the target, the
/// whole image is stored blue, and the left half is copied again. The
/// right half of the target is red in the triangle and what memory held
/// before the pass outside it, the left half is blue. The same with guest
/// RAM imported and with GD4's fallback.
#[test]
fn a_draw_samples_what_an_earlier_draw_of_its_pass_stored() {
    use super::miptree::Tiling;
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    const SET: u64 = MS_TEXELS;
    let quad = |right: f32| {
        vec![
            [-1.0, -1.0],
            [right, -1.0],
            [-1.0, 1.0],
            [right, -1.0],
            [right, 1.0],
            [-1.0, 1.0],
        ]
    };
    let triangle = vec![[-0.9, -0.9], [0.9, -0.9], [0.0, 0.9]];
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        let scene = spill_scene_of(
            &[
                (triangle.clone(), RED, None),
                (quad(1.0), RED, None),
                (quad(1.0), BLUE, None),
                (quad(0.0), RED, None),
            ],
            &spill_fs_code(),
            &spill_pbe(),
        );
        let write = |va: u64, bytes: &[u8]| {
            scene
                .memory
                .write_slice(bytes, GuestAddress(more_phys(va)))
                .unwrap();
        };
        // The stored image as a texture, and the program that copies it.
        let mut t = ms_texture(1);
        t.address = SPILLED;
        t.shape.tiling = Tiling::Linear;
        t.shape.width = WIDTH;
        t.shape.height = HEIGHT;
        t.shape.linear_stride = SPILLED_STRIDE;
        write(SET, &super::texture::encode_texture(&t));
        let mut u = [0u8; 64];
        u[32..40].copy_from_slice(&SET.to_le_bytes());
        write(PICK_UNIFORMS, &u);
        let mut main = vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04];
        main.extend(FETCH_2D);
        write(PICK_CODE, &vk_program_with("fetch", Some(&main)));
        for n in [1, 3] {
            write(
                SPILL_WORDS + 0x40 * n,
                &program_words(
                    &[target::encode_uniform_word(0, 32, PICK_UNIFORMS)],
                    PICK_CODE,
                    0x100,
                    Some(0),
                ),
            );
        }
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        // Card #3169: with the page watch the renderer keeps what it can.
        let watch = super::kept_tests::Watch::on(&scene.memory);
        assert!(renderer.watch_slot().set(watch).is_ok());
        if open(&mut renderer).is_none() {
            return;
        }
        let mut ram = vec![0u8; fuzzing::RAM_BYTES];
        let start = GuestAddress(fuzzing::RAM);
        scene.memory.read_slice(&mut ram, start).unwrap();
        // The same job again, from the same memory, gives the same pixels.
        for _ in 0..2 {
            scene.memory.write_slice(&ram, start).unwrap();
            let notes = run_job(&scene, &mut renderer);
            assert!(notes.is_empty(), "{mode:?}: {notes:?}");
            for (x, y, want) in [(0.3, -0.5, RED), (-0.3, -0.5, BLUE), (-0.9, 0.8, BLUE)] {
                let (x, y) = at(x, y);
                let got = pixel_at(&scene, x, y);
                assert!(near(got, want), "{mode:?}, ({x}, {y}): {got:?}");
            }
            let (x, y) = at(0.9, 0.8);
            assert_eq!(pixel_at(&scene, x, y), [0xee; 4], "{mode:?}, ({x}, {y})");
        }
    }
}

/// G2680 (card #3652): only left-out quads of the probe reach an image write
/// through a computed descriptor, so the draw stores as soon as the real pass
/// names its key. The job starts again with a probe of every quad, and the pages
/// that it stored count as changed: the next job, which only copies the image,
/// samples what was stored and not the texture that the first one kept.
#[test]
fn an_image_write_that_a_probe_of_a_few_quads_left_out_is_stored() {
    an_image_write_with_a_missing_key(None);
}

/// N5 of card #3652 (card #3641): the probe of every quad misses the key too. The
/// real pass names it and has stored nothing, so the pass after it stores.
#[test]
fn an_image_write_that_a_probe_of_every_quad_misses_is_stored() {
    an_image_write_with_a_missing_key(Some(0));
}

/// The job of the two tests above, with the count of keys that the probe of every
/// quad forgets, or without.
fn an_image_write_with_a_missing_key(forgotten: Option<usize>) {
    use super::miptree::Tiling;
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const SET: u64 = MS_TEXELS;
    let point = |x: f32, y: f32| [2.0 * x / WIDTH as f32 - 1.0, 2.0 * y / HEIGHT as f32 - 1.0];
    let all = vec![
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
    ];
    // Pixels of the quads 1 to 6 of the first row, which the probe leaves out.
    let small = vec![point(2.0, 0.0), point(14.0, 0.0), point(8.0, 2.0)];
    // `ldimm r1, 360`, the offset of the PBE descriptor, becomes `mov r1, u12`.
    let mut code = spill_fs_code();
    let ldimm = [0x62, 0x05, 0x68, 0x01, 0x00, 0x00];
    let at = code.windows(6).position(|w| w == ldimm).unwrap();
    code[at..at + 6].copy_from_slice(&[0x7e, 0x05, 0x98, 0x09, 0x80, 0x00]);
    let scene = spill_scene_of(&[(all, RED, None), (small, RED, None)], &code, &spill_pbe());
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    write(
        FS_UNIFORMS + 0x80 + 48,
        &(SPILL_PBE_AT as u32).to_le_bytes(),
    );
    // The first draw copies the image to the target.
    let mut t = ms_texture(1);
    t.address = SPILLED;
    t.shape.tiling = Tiling::Linear;
    t.shape.width = WIDTH;
    t.shape.height = HEIGHT;
    t.shape.linear_stride = SPILLED_STRIDE;
    write(SET, &super::texture::encode_texture(&t));
    let mut u = [0u8; 64];
    u[32..40].copy_from_slice(&SET.to_le_bytes());
    write(PICK_UNIFORMS, &u);
    let mut main = vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04];
    main.extend(FETCH_2D);
    write(PICK_CODE, &vk_program_with("fetch", Some(&main)));
    let copy = program_words(
        &[target::encode_uniform_word(0, 32, PICK_UNIFORMS)],
        PICK_CODE,
        0x100,
        Some(0),
    );
    write(SPILL_WORDS, &copy);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    let watch = super::kept_tests::Watch::on(&scene.memory);
    assert!(renderer.watch_slot().set(watch).is_ok());
    renderer.forgotten = forgotten;
    if open(&mut renderer).is_none() {
        return;
    }
    let mut ram = vec![0u8; fuzzing::RAM_BYTES];
    let start = GuestAddress(fuzzing::RAM);
    scene.memory.read_slice(&mut ram, start).unwrap();

    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.probes, (1, 1), "of a few quads, of every quad");
    assert_ne!(renderer.forgotten, Some(0), "no key was forgotten");
    for (x, y) in [(8, 0), (5, 0), (8, 1)] {
        let got = spilled_at(&scene, x, y);
        assert!(near(got, RED), "the image at ({x}, {y}): {got:?}");
        let got = pixel_at(&scene, x, y);
        assert_eq!(got, [0xee; 4], "the target before the store, ({x}, {y})");
    }
    for (x, y) in [(0, 0), (15, 0), (8, 2), (50, 40)] {
        assert_eq!(spilled_at(&scene, x, y), [0xee; 4], "({x}, {y})");
    }

    // The same job with two copies, from the same memory. The pages of the image
    // are not written here, as the watch would see that.
    let image = (more_phys(SPILLED) - fuzzing::RAM) as usize;
    let end = image + 2 * uat::PAGE as usize;
    scene.memory.write_slice(&ram[..image], start).unwrap();
    scene
        .memory
        .write_slice(&ram[end..], GuestAddress(fuzzing::RAM + end as u64))
        .unwrap();
    write(SPILL_WORDS + 0x40, &copy);
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    for (x, y) in [(8, 0), (5, 0), (8, 1)] {
        let got = pixel_at(&scene, x, y);
        assert!(
            near(got, RED),
            "the target of the next job, ({x}, {y}): {got:?}"
        );
    }
    assert_eq!(pixel_at(&scene, 50, 40), [0xee; 4]);
}

/// GZ33i (C9 of GZ33d, dEQP's `query_pool.concurrent_queries`): an
/// occlusion query of a draw whose fragment shader writes a spilled render
/// target by address, which the renderer draws a primitive at a time in
/// renderings of their own. The counting query of a quad of two triangles
/// on the left half of the frame adds exactly its 3,500 samples, the sum
/// of a host query for each triangle, and the boolean query of a triangle
/// on the right sets its slot to 1. Two draws: the scene has the words of
/// two fragment programs. The colours reach the spilled target.
#[test]
fn an_occlusion_query_of_a_draw_into_a_spilled_render_target_sums_its_primitives() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let quad = vec![
        [-1.0, -1.0],
        [0.0, -1.0],
        [0.0, 1.0],
        [-1.0, -1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
    ];
    let inside = vec![[0.5, -0.5], [0.9, -0.5], [0.7, 0.5]];
    let scene = spill_scene_of(
        &[(quad, RED, Some((2, 0))), (inside, BLUE, Some((3, 1)))],
        &spill_fs_code(),
        &spill_pbe(),
    );
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::OCLQRY_BASE, QUERIES);
    let before: [u64; 3] = [1000, 0, 0xaaaa];
    let bytes: Vec<u8> = before.iter().flat_map(|v| v.to_le_bytes()).collect();
    scene
        .memory
        .write_slice(&bytes, GuestAddress(more_phys(QUERIES)))
        .unwrap();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.timing().unwrap().draws, 2);
    let got: Vec<u64> = (0..3).map(|n| query_slot(&scene, n)).collect();
    assert_eq!(got, [1000 + u64::from(WIDTH / 2 * HEIGHT), 1, 0xaaaa]);
    assert!(near(spilled_at(&scene, 10, 10), RED));
    assert!(near(spilled_at(&scene, 10, HEIGHT - 10), RED));
    assert!(near(spilled_at(&scene, WIDTH * 17 / 20, HEIGHT / 2), BLUE));
    assert_eq!(spilled_at(&scene, WIDTH - 5, 5), [0xee; 4]);
}

/// GZ33i: the host queries of a draw. None without an occlusion query;
/// one for each primitive of each instance of a draw whose fragment shader
/// stores or reads the depth and stencil attachment, of a list topology,
/// and at least one; else one.
#[test]
fn a_draw_drawn_a_primitive_at_a_time_has_a_host_query_for_each_primitive() {
    use super::draw::{Occlusion, Plan, Topology};
    use super::probe_set_tests::{a_draw, shader};
    let mut storing = shader(false, false);
    storing.stores = true;
    storing.writes_memory = true;
    let mut reading = shader(false, false);
    reading.depth_input = true;
    let plan = Plan {
        shaders: vec![shader(false, false), storing, reading],
        draws: Vec::new(),
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    let query = Some(Occlusion {
        counting: true,
        index: 0,
    });
    let draw = |fs: usize, topology: Topology, count: u32, instances: u32, q: bool| {
        let mut d = a_draw(0, fs);
        d.topology = topology;
        d.count = count;
        d.instances = instances;
        d.occlusion = if q { query } else { None };
        d
    };
    // (fragment shader, topology, vertices, instances, query, host queries)
    for (fs, topology, count, instances, q, want) in [
        (1, Topology::Triangles, 6, 1, false, 0),
        (0, Topology::Triangles, 6, 2, true, 1),
        (1, Topology::Triangles, 6, 1, true, 2),
        (1, Topology::Triangles, 7, 3, true, 6),
        (2, Topology::Lines, 8, 1, true, 4),
        (1, Topology::Points, 0, 1, true, 1),
        (1, Topology::TriangleStrip, 6, 1, true, 1),
    ] {
        let d = draw(fs, topology, count, instances, q);
        assert_eq!(plan.host_queries(&d), want, "{fs} {topology:?} {count}");
    }
    assert!(plan.renders_apart(&draw(1, Topology::Triangles, 3, 1, false)));
    assert!(!plan.renders_apart(&draw(1, Topology::TriangleStrip, 3, 1, false)));
    assert!(!plan.renders_apart(&draw(0, Topology::Triangles, 3, 1, false)));
}

/// N1 of #2228: the host queries of a job are summed in 64 bits. Two draws
/// whose counts each saturate at `u32::MAX` are refused by name, where a
/// 32-bit sum wraps and sizes the query pool too small; a job at
/// [`MAX_HOST_QUERIES`] is taken, one past it refused.
#[test]
fn a_job_whose_host_queries_wrap_32_bits_is_refused_by_name() {
    use super::draw::{MAX_HOST_QUERIES, Occlusion, Plan, Topology};
    use super::probe_set_tests::{a_draw, shader};
    let mut reading = shader(false, false);
    reading.depth_input = true;
    let draw = |count: u32, instances: u32| {
        let mut d = a_draw(0, 1);
        d.topology = Topology::Points;
        d.count = count;
        d.instances = instances;
        d.occlusion = Some(Occlusion {
            counting: true,
            index: 0,
        });
        d
    };
    let plan = |draws| Plan {
        shaders: vec![shader(false, false), reading.clone()],
        draws,
        zs: None,
        occlusion_base: 0x1000,
        places: Vec::new(),
    };
    // Each draw's own count saturates at u32::MAX; with the 2 of the
    // second, their 32-bit sum wraps to 1.
    let hostile = plan(vec![draw(u32::MAX, u32::MAX), draw(2, 1)]);
    assert_eq!(hostile.host_queries(&hostile.draws[0]), u32::MAX);
    let why = hostile.host_query_ranges().unwrap_err();
    assert!(
        why.contains(&format!(
            "draw 0: more than the {MAX_HOST_QUERIES} host occlusion queries one job makes"
        )),
        "{why}"
    );
    let half = u32::try_from(MAX_HOST_QUERIES / 2).unwrap();
    let wrap = plan(vec![draw(1 << 31, 1), draw(1 << 31, 1)]);
    assert!(wrap.host_query_ranges().unwrap_err().contains("draw 0:"));
    // At the bound: taken, the ranges back to back.
    let at = plan(vec![draw(half, 1), draw(half, 1)]);
    assert_eq!(
        at.host_query_ranges().unwrap(),
        [Some((0, half)), Some((half, half))]
    );
    // One past: refused, naming the draw that passes it.
    let past = plan(vec![draw(half, 1), draw(half + 1, 1)]);
    let why = past.host_query_ranges().unwrap_err();
    assert!(why.starts_with("draw 1: more than the"), "{why}");
}

// ---------------------------------------------------------------------
// GZ26b4b (#1938): a draw into a multisampled spilled render target.

/// Where the scenes of GZ26b4b put the multisampled spilled target: the
/// third page of the GPU-tiled target's, past [`ms_target`] at `TILED`.
const SPILLED_MS: u64 = TILED + 2 * uat::PAGE;
/// The sample the fragment program of [`spill_ms_fs_code`] writes.
const SPILLED_MS_SAMPLE: u32 = 2;

/// The multisampled spilled target: RGBA8, GPU-tiled, 32 by 32, one layer
/// of 4 samples at [`SPILLED_MS`], a 2D image or a 2D array.
fn spill_ms_image(dimension: super::texture::Dimension) -> super::image::WrittenImage {
    use super::miptree::{Element, Shape, Tiling};
    super::image::WrittenImage {
        dimension,
        channels: values::R8G8B8A8.into(),
        kind: values::UNORM.into(),
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: SPILLED_MS,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(4),
            width: 32,
            height: 32,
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
        },
    }
}

/// [`SPILL_FS`] with its `imgw` of dimension `dim` (`DIM` of the ISA, in
/// bits 40 to 42 and 55) and the element of its coordinate after the pixel
/// `word`, an `ldimm r10` in place of the layer: the sample of a
/// multisampled dimension in its low 16 bits, and of an array the layer in
/// its high 16 bits.
fn spill_ms_fs_code(dim: u8, word: u32) -> Vec<u8> {
    let hex = |s: &str| -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let mut code = hex("f2021004 f2101104 7e2588088000 7e2181088000 6229");
    code.extend(word.to_le_bytes());
    code.extend(hex(
        "7e0196098010 7e059a098010 7e0990098010 7e0d92098010 620568010000",
    ));
    let mut imgw = hex("f1819080c24b0001");
    imgw[5] = (imgw[5] & !7) | (dim & 7);
    imgw[6] = (imgw[6] & 0x7f) | ((dim >> 3) << 7);
    code.extend(imgw);
    code.extend(hex("f5aa f5ae f5a9 f5ad f5aa f5ae f540 f5a9 8800"));
    let main = vmlab_hv_agx::program::decode_part(&code, "main").unwrap();
    let store = main
        .iter()
        .find(|i| i.op == vmlab_hv_agx::isa::Op::Imgw)
        .expect("an imgw");
    assert_eq!(store.modifier("dim"), Some(u32::from(dim)));
    code
}

/// The 4-sample render pass of [`ms_scene`]'s clear with the draw of a
/// triangle over every pixel of [`spill_ms_image`] of `dimension`, whose
/// fragment program is [`spill_ms_fs_code`] of `dim` and `word`, its colour
/// `colour`. Every byte of the spilled target is 0xee before the job.
fn spill_ms_scene(
    dimension: super::texture::Dimension,
    dim: u8,
    word: u32,
    colour: [f32; 4],
) -> Scene {
    use super::image::encode_pbe;
    // In pixels (0, 0), (75, 0) and (0, 66.5): x / 75 + y / 66.5 is under
    // 1 at each pixel of the 32 by 32 image.
    let triangle = [[-1.0, -1.0], [0.5, -1.0], [-1.0, 0.9]];
    let image = spill_ms_image(dimension);
    let scene = spill_scene_with(
        &[(triangle, colour)],
        &spill_ms_fs_code(dim, word),
        &encode_pbe(&image),
    );
    ms_programs(&scene, "clear", 4, 4);
    let size = image.miptree().unwrap().size;
    assert!(size <= uat::PAGE, "{size} bytes");
    write_pages(&scene, SPILLED_MS, &[0xee; uat::PAGE as usize]);
    scene
}

/// Each sample of each pixel of [`spill_ms_image`] in guest memory, by
/// pixel and then sample, and the page it is in.
fn spilled_ms_samples(scene: &Scene) -> (Vec<[u8; 4]>, Vec<u8>) {
    let image = spill_ms_image(super::texture::Dimension::D2);
    let tree = image.miptree().unwrap();
    let page = read(scene, SPILLED_MS, uat::PAGE as usize);
    let mut out = Vec::new();
    for y in 0..32 {
        for x in 0..32 {
            for s in 0..4 {
                let at = tree.sample_offset(0, 0, x, y, s) as usize;
                out.push([page[at], page[at + 1], page[at + 2], page[at + 3]]);
            }
        }
    }
    (out, page)
}

/// N1 of #1917: a draw whose fragment program writes a spilled render
/// target whose PBE descriptor is multisampled, in a render pass of 4
/// samples. Its `imgw` of the multisampled dimension, 2D array or 2D,
/// writes the sample its coordinate names at that sample's place in the
/// image, at every pixel the triangle covers, and no other byte: here
/// sample 2 of every pixel. N2: the element of a 2D one is the sample in
/// its low 16 bits, as in the array form, so `0x0001_0002` is sample 2
/// too; the same word of the array form is layer 1, past the image's one
/// layer, and writes nothing.
#[test]
fn a_draw_writes_the_sample_it_names_of_a_multisampled_spilled_render_target() {
    use super::texture::Dimension;
    const D2_MS: u8 = 4;
    const D2_MS_ARRAY: u8 = 8;
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    let s = SPILLED_MS_SAMPLE;
    for (what, dimension, dim, word, writes) in [
        ("2d_ms_array", Dimension::D2Array, D2_MS_ARRAY, s, true),
        ("2d_ms", Dimension::D2, D2_MS, s, true),
        ("2d_ms, high bits", Dimension::D2, D2_MS, 0x1_0000 | s, true),
        (
            "2d_ms_array, layer 1",
            Dimension::D2Array,
            D2_MS_ARRAY,
            0x1_0000 | s,
            false,
        ),
    ] {
        let scene = spill_ms_scene(dimension, dim, word, GREEN);
        let Some(notes) = run_ms(&scene, 4) else {
            return;
        };
        assert!(notes.is_empty(), "{what}: {notes:?}");
        let (samples, page) = spilled_ms_samples(&scene);
        for (n, got) in samples.iter().enumerate() {
            let (pixel, sample) = (n as u32 / 4, n as u32 % 4);
            let at = format!("{what}: sample {sample} of pixel {pixel}");
            if writes && sample == s {
                assert!(near(*got, GREEN), "{at}: {got:?}");
            } else {
                assert_eq!(*got, [0xee; 4], "{at}");
            }
        }
        let size = spill_ms_image(dimension).miptree().unwrap().size as usize;
        assert!(
            page[size..].iter().all(|b| *b == 0xee),
            "{what}: a byte past the image"
        );
    }
}

/// N1 of #1917: Mesa writes a spilled render target as a 2D array
/// (`store_memory`), and lowers a multisampled store to a 2D store of the
/// buffer form before it reaches the hardware
/// (`agx_nir_lower_multisampled_image_store`), whose image is then not
/// multisampled. A draw whose `imgw` of a dimension that is not
/// multisampled meets a multisampled spilled target is refused by name,
/// and writes no byte of it.
#[test]
fn a_draw_into_a_multisampled_spilled_render_target_as_a_2d_array_is_refused_by_name() {
    use super::texture::Dimension;
    const D2_ARRAY: u8 = 3;
    let scene = spill_ms_scene(Dimension::D2Array, D2_ARRAY, 0, [0.0, 1.0, 0.0, 1.0]);
    let (_, before) = spilled_ms_samples(&scene);
    let Some(notes) = run_ms(&scene, 4) else {
        return;
    };
    assert!(
        notes.iter().any(|n| n
            .contains("an image of 4 sample(s) reached with a dimension that is not multisampled")),
        "{notes:?}"
    );
    let (_, after) = spilled_ms_samples(&scene);
    assert!(after == before, "a byte of the spilled target changed");
}

// ---------------------------------------------------------------------
// GZ26b2d: a multisampled texture in a draw.

/// Where the scene of a multisampled texture puts it: the last page of the
/// GPU-tiled target's, which the triangle scene does not store, one tile.
pub(super) const MS_TEXELS: u64 = TILED + 0xc000;
/// The side of the multisampled texture, and of the scissor of its draw.
pub(super) const MS_SIDE: u32 = 32;

/// The main part of the fetch of sample `sample` of a multisampled texture
/// at the pixel, by Mesa's encodings (the fetch of `txf_ms` in
/// `sample.jsonl` and of `fetch` in `vk_sample.jsonl`): the pixel in `r2`
/// and `r3`, the sample in `r4`, and the fetch of texture state 0 into
/// `r4` to `r7`, which the epilog of [`vk_program`] stores.
fn ms_fetch_main(sample: u8) -> Vec<u8> {
    let mut code = vec![0xf2, 0x09, 0x10, 0x04];
    code.extend([0xf2, 0x0d, 0x11, 0x04]);
    code.extend([0x62, 0x11, sample, 0x00, 0x00, 0x00]);
    code.extend([0x71, 0x11, 0x44, 0x00, 0x00, 0x64, 0x0f, 0x00]);
    code.extend([0x38, 0x00]);
    code
}

/// The multisampled texture of the scene: RGBA8, GPU-tiled, [`MS_SIDE`]
/// square, of `samples` samples at [`MS_TEXELS`].
fn ms_texture(samples: u32) -> super::texture::Texture {
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::{Dimension, Texture};
    Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: MS_TEXELS,
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(4),
            width: MS_SIDE,
            height: MS_SIDE,
            layers: 1,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: 0,
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples,
        },
    }
}

/// The triangle scene with two triangles over the framebuffer, scissored
/// to [`MS_SIDE`] square, whose fragment shader fetches sample `sample` of
/// [`ms_texture`] of `samples` samples at the pixel, the texture's samples
/// [`sample_pattern`]. The descriptor is the set's first element, which
/// the preamble of `fetch` loads at a constant offset (GZ23, rung 1).
pub(super) fn ms_texture_scene(samples: u32, sample: u8) -> Scene {
    use super::texture::encode_texture;
    let full = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
    ];
    let side = u64::from(MS_SIDE);
    let scene = triangle_scene(&full, false, [0, 0, side, side]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let t = ms_texture(samples);
    let tree = t.miptree().unwrap();
    assert!(tree.size <= uat::PAGE, "{} bytes", tree.size);
    let mut packed = Vec::with_capacity(tree.host_size() as usize);
    for y in 0..MS_SIDE {
        for x in 0..MS_SIDE {
            for s in 0..samples {
                packed.extend(sample_pattern(x, y, s));
            }
        }
    }
    let mut guest = vec![0u8; tree.size as usize];
    tree.to_guest(&packed, &mut guest);
    write(MS_TEXELS, &guest);
    write(PICK_SET, &encode_texture(&t));
    let mut u = [0u32; 16];
    u[8] = PICK_SET as u32;
    u[9] = (PICK_SET >> 32) as u32;
    let bytes: Vec<u8> = u.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(PICK_UNIFORMS, &bytes);
    write(
        PICK_CODE,
        &vk_program_with("fetch", Some(&ms_fetch_main(sample))),
    );
    write(
        FS_WORDS,
        &program_words(
            &[target::encode_uniform_word(0, 32, PICK_UNIFORMS)],
            PICK_CODE,
            0x100,
            Some(0),
        ),
    );
    scene
}

/// The fetch of [`ms_fetch_main`] is the instructions it is said to be.
#[test]
fn the_fetch_of_a_sample_of_a_multisampled_texture_disassembles_as_mesas() {
    let mut code = ms_fetch_main(3);
    code.extend([0x88, 0x00]);
    let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
    let mut at = 0;
    let lines: Vec<String> = program
        .main
        .iter()
        .map(|i| {
            let line = i.disasm(at);
            at += i.len();
            line
        })
        .collect();
    let text = lines.join("\n");
    for want in [
        "mov      $r2, thread_in_grid_x",
        "mov      $r3, thread_in_grid_y",
        "ldimm    r4, 3",
        "smpi     r4_r5_r6_r7, ts0, ss0, ^r2, 0, 2d_ms, xyzw, auto_lod, a",
        "wait     a",
    ] {
        assert!(text.contains(want), "no {want:?} in\n{text}");
    }
}

/// GZ26b2d on the host: a draw fetches each sample of a multisampled
/// texture, of 2 and of 4 samples (lavapipe has 4, and 2 is skipped there
/// by name). The texture is a host image of its samples, filled sample by
/// sample from the one-sample image of its packed form (as a multisampled
/// target is, GZ26b2c), and each pixel of the draw is the fetched sample
/// of [`sample_pattern`], byte for byte.
#[test]
fn a_draw_fetches_every_sample_of_a_multisampled_texture() {
    for samples in [2u32, 4] {
        for sample in 0..samples {
            let scene = ms_texture_scene(samples, sample as u8);
            let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
            if open(&mut renderer).is_none() {
                return;
            }
            let (notes, _) = run_kicks(&scene, &mut renderer, None);
            if notes
                .iter()
                .any(|n| n.contains(&format!("of {samples} samples, which")))
            {
                println!("SKIP x{samples}: {notes:?}");
                break;
            }
            assert!(notes.is_empty(), "x{samples}, sample {sample}: {notes:?}");
            let bytes = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
            let mut wrong = Vec::new();
            for y in 0..MS_SIDE {
                for x in 0..MS_SIDE {
                    let at = (y * STRIDE + 4 * x) as usize;
                    let want = sample_pattern(x, y, sample);
                    if bytes[at..at + 4] != want && wrong.len() < 12 {
                        wrong.push(format!(
                            "({x}, {y}): {:?}, want {want:?}",
                            &bytes[at..at + 4]
                        ));
                    }
                }
            }
            assert!(wrong.is_empty(), "x{samples}, sample {sample}: {wrong:#?}");
        }
    }
}

/// The bytes of the two planes of [`super::texture_tests::two_planes`],
/// packed with their strides, and the pixel that a fetch of it gives at
/// (`x`, `y`): R from the second byte of the second plane, G from the
/// first plane, B from the first byte of the second plane, A one.
fn two_planes_bytes() -> (Vec<u8>, Vec<u8>) {
    let mut first = vec![0xeeu8; 32 * 6];
    let mut second = vec![0xeeu8; 48 * 3];
    for y in 0..6 {
        for x in 0..16 {
            first[y * 32 + x] = (y * 16 + x) as u8;
        }
    }
    for y in 0..3 {
        for x in 0..8 {
            second[y * 48 + 2 * x] = (100 + y * 8 + x) as u8;
            second[y * 48 + 2 * x + 1] = (200 + y * 8 + x) as u8;
        }
    }
    (first, second)
}

fn two_planes_pixel(x: u32, y: u32) -> [u8; 4] {
    let pair = (y / 2 * 8 + x / 2) as u8;
    [200 + pair, (y * 16 + x) as u8, 100 + pair, 255]
}

/// The fetch of [`ms_fetch_main`] with the dimension `2d`: texture state 0
/// at (`r2`, `r3`) into `r4` to `r7`.
pub(super) const FETCH_2D: [u8; 10] = [0x71, 0x11, 0x44, 0x00, 0x00, 0x62, 0x0f, 0x00, 0x38, 0x00];

/// G52 (card #2943, GPU YC18), mark TR: a draw fetches each pixel of a
/// texture of two planes of our own, the second at another place than
/// behind the first and with another stride, and the target is read back.
#[test]
fn a_draw_fetches_both_planes_of_a_texture() {
    let scene = ms_texture_scene(4, 0);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let (first, second) = two_planes_bytes();
    write(MS_TEXELS, &first);
    write(MS_TEXELS + 0x1000, &second);
    let raw = super::texture_tests::two_planes(MS_TEXELS, MS_TEXELS + 0x1000);
    write(PICK_SET, &raw);
    let mut main = vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04];
    main.extend(FETCH_2D);
    write(PICK_CODE, &vk_program_with("fetch", Some(&main)));
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let (notes, _) = run_kicks(&scene, &mut renderer, None);
    assert!(notes.is_empty(), "{notes:?}");
    for y in 0..6 {
        for x in 0..16 {
            assert_eq!(pixel_at(&scene, x, y), two_planes_pixel(x, y), "({x}, {y})");
        }
    }
}

/// G162 (card #2973), mark TR: a draw fetches each pixel of a texture of an
/// extended range colour plane and an alpha plane: the values from 0 to 1
/// of its channels, through the swizzle.
#[test]
fn a_draw_fetches_the_colour_and_the_alpha_plane_of_a_texture() {
    let raw = super::texture_tests::xr_planes(16, 6, MS_TEXELS, MS_TEXELS + 0x1000);
    check_xr_planes_fetch(&raw, [64, 16]);
}

/// G2053 (card #3484), mark TR: the same of the linear form, with bytes
/// between the rows of both planes.
#[test]
fn a_draw_fetches_both_linear_planes_of_a_texture() {
    let (at, strides) = ([MS_TEXELS, MS_TEXELS + 0x1000], [96, 48]);
    let raw = super::texture_tests::linear_xr_planes((16, 6), at, strides);
    check_xr_planes_fetch(&raw, strides);
}

/// G2394 (card #3580), mark TR: the same of the 32-bit extended range form,
/// linear and twiddled, whose two bits of padding are an alpha of 1.
#[test]
fn a_draw_fetches_a_texture_of_the_32_bit_extended_range_form() {
    use super::miptree::Tiling;
    let (width, height) = (16, 6);
    let mut t = ms_texture(1);
    (t.channels, t.kind, t.swizzle) = (0x26, 5, [2, 1, 0, 3]);
    (t.shape.width, t.shape.height) = (width, height);
    // The channels of 8 bits, each two numbers of the ten bits.
    let pixel = |x: u32, y: u32| [x * 16, y * 40, 255 - x, 255];
    for (tiling, stride) in [(Tiling::Linear, 96), (Tiling::Twiddled, 0)] {
        (t.shape.tiling, t.shape.linear_stride) = (tiling, stride);
        let mut packed = Vec::new();
        for (y, x) in (0..height).flat_map(|y| (0..width).map(move |x| (y, x))) {
            let [r, g, b, _] = pixel(x, y).map(|v| v * 2 + 384);
            packed.extend(((x % 4) << 30 | r << 20 | g << 10 | b).to_le_bytes());
        }
        let tree = t.miptree().unwrap();
        let mut guest = vec![0xeeu8; tree.size as usize];
        tree.to_guest(&packed, &mut guest);
        let raw = super::texture::encode_texture(&t);
        let Some(got) = fetched(&raw, [guest, Vec::new()]) else {
            return;
        };
        for (at, got) in got.into_iter().enumerate() {
            let (x, y) = (at as u32 % width, at as u32 / width);
            assert_eq!(got, pixel(x, y), "{tiling:?}: ({x}, {y})");
        }
    }
}

/// Fetches the 16 by 6 pixels of the texture `raw`, whose planes are at
/// [`MS_TEXELS`] and 0x1000 behind it with the strides `strides`.
fn check_xr_planes_fetch(raw: &[u8], strides: [u32; 2]) {
    // The channels of 8 bits, each two numbers of the ten bits.
    let pixel = |x: u32, y: u32| [x * 16, y * 40, 255 - x, 200 + x + y];
    let (mut colour, mut alpha) = (Vec::new(), Vec::new());
    for y in 0..6 {
        for x in 0..16 {
            let [r, g, b, a] = pixel(x, y);
            let word = (r * 2 + 384) << 20 | (g * 2 + 384) << 10 | (b * 2 + 384);
            colour.extend_from_slice(&word.to_le_bytes());
            alpha.push(a as u8);
        }
        colour.resize(((y + 1) * strides[0]) as usize, 0xee);
        alpha.resize(((y + 1) * strides[1]) as usize, 0xee);
    }
    let Some(got) = fetched(raw, [colour, alpha]) else {
        return;
    };
    for (at, got) in got.into_iter().enumerate() {
        let (x, y) = (at as u32 % 16, at as u32 / 16);
        assert_eq!(got, pixel(x, y), "({x}, {y})");
    }
}

/// The 16 by 6 pixels that a draw fetches of the texture `raw`, row by row,
/// with `planes` at [`MS_TEXELS`] and 0x1000 behind it, or `None` with no
/// device.
fn fetched(raw: &[u8], planes: [Vec<u8>; 2]) -> Option<Vec<[u32; 4]>> {
    let scene = ms_texture_scene(4, 0);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    write(MS_TEXELS, &planes[0]);
    write(MS_TEXELS + 0x1000, &planes[1]);
    write(PICK_SET, raw);
    let mut main = vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04];
    main.extend(FETCH_2D);
    write(PICK_CODE, &vk_program_with("fetch", Some(&main)));
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer)?;
    let (notes, _) = run_kicks(&scene, &mut renderer, None);
    assert!(notes.is_empty(), "{notes:?}");
    let places = (0..6).flat_map(|y| (0..16).map(move |x| (x, y)));
    Some(
        places
            .map(|(x, y)| pixel_at(&scene, x, y).map(u32::from))
            .collect(),
    )
}

/// G52 (card #2943, GPU YC18), mark TR: a kernel of our own fetches each
/// pixel of the texture of two planes and stores its four channels as
/// floats, which guest memory then holds.
#[test]
fn a_kernel_fetches_both_planes_of_a_texture() {
    let raw = super::texture_tests::two_planes;
    check_kernel_planes(raw, two_planes_bytes(), |x, y| {
        two_planes_pixel(x, y).map(|c| f32::from(c) / 255.0)
    });
}

/// The bytes of two planes of ten bits a channel, 16 by 6 pixels in rows of 32
/// and 48 bytes, of the values that `luma` and `chroma` give.
fn ten_bit_planes_bytes(
    luma: impl Fn(u32, u32) -> u16,
    chroma: impl Fn(u32, u32, u32) -> u16,
) -> (Vec<u8>, Vec<u8>) {
    let rows = |stride: usize, rows: u32, words: &dyn Fn(u32) -> Vec<u16>| -> Vec<u8> {
        let row = |y| {
            let mut row: Vec<u8> = words(y)
                .iter()
                .flat_map(|w| (w << 6).to_le_bytes())
                .collect();
            row.resize(stride, 0xee);
            row
        };
        (0..rows).flat_map(row).collect()
    };
    let first = rows(32, 6, &|y| (0..16).map(|x| luma(x, y)).collect());
    let second = rows(48, 3, &|y| {
        (0..16).map(|k| chroma(k / 2, y, k % 2)).collect()
    });
    (first, second)
}

/// G2399 (card #3580), mark TR: the same with ten bits a channel, in the high
/// bits of 16-bit words, as the kernels of the setup of 27.3.1 sample it.
#[test]
fn a_kernel_fetches_both_planes_of_ten_bits_of_a_texture() {
    let raw = super::texture_tests::ten_bit_planes;
    let luma = |x: u32, y: u32| (y * 16 + x) as u16 * 10 + 7;
    let chroma = |x: u32, y: u32, c: u32| (y * 8 + x) as u16 * 40 + 11 + c as u16 * 25;
    check_kernel_planes(raw, ten_bit_planes_bytes(luma, chroma), |x, y| {
        let pair = [0, 1].map(|c| chroma(x / 2, y / 2, c));
        [pair[1], luma(x, y), pair[0], 1023].map(|c| f32::from(c) / 1023.0)
    });
}

/// G2403 (card #3597), mark TR: the same planes with the conversion of BT.709 in
/// video range give RGB. The chroma is one for the image, so the place between
/// the pixels of the second plane does not count here. The descriptor gives the
/// kernel the three channels in the order blue, red and green, which it undoes.
#[test]
fn a_kernel_fetches_the_rgb_of_two_planes_of_ten_bits() {
    let raw = |first, second| {
        let mut raw = super::texture_tests::ten_bit_planes(first, second);
        super::cmdbuf::set_bits(&mut raw, 180, 6, 0x1d);
        raw
    };
    let luma = |x: u32, y: u32| (y * 16 + x) as u16 * 9 + 60;
    let planes = ten_bit_planes_bytes(luma, |_, _, c| [440, 610][c as usize]);
    check_kernel_planes(raw, planes, |x, y| {
        let [r, g, b] = super::sampling_tests::bt709(luma(x, y).into(), 440., 610.);
        [b, r, g, 1.0].map(|c| c as f32)
    });
}

/// The kernel of the three tests above on the texture that `raw` describes at the
/// places of its two `planes`: each pixel is `want` of it.
fn check_kernel_planes(
    raw: fn(u64, u64) -> Vec<u8>,
    planes: (Vec<u8>, Vec<u8>),
    want: impl Fn(u32, u32) -> [f32; 4],
) {
    use super::cdm_tests::Stream;
    // `mov r2, thread_in_grid_x`, `mov r3, thread_in_grid_y`,
    // `imadd r0, r3, 16, r2`, the fetch, `ldimm r2, 0`, `ldimm r3, 16` (the
    // address of `OUT`), `store r4_r5_r6_r7, dr2, r0, lsl 2, i32, xyzw` and
    // `stop`.
    let mut code = vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04];
    code.extend([0x9e, 0x01, 0xc6, 0x06, 0x01, 0xc4, 0x06, 0x00]);
    code.extend(FETCH_2D);
    code.extend([0x62, 0x09, 0, 0, 0, 0, 0x62, 0x0d, 0x10, 0, 0, 0]);
    code.extend([0x45, 0x21, 0x04, 0x04, 0x00, 0xc8, 0xf2, 0x00]);
    code.extend([0x88, 0x00]);
    let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
    let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
    let text = text.join("\n");
    for want in ["r3.sx, 16, ", "2d, xyzw", "r0.sx, lsl 2, i32, xyzw"] {
        assert!(text.contains(want), "no {want:?} in\n{text}");
    }
    let scene = Scene::with_memory(memfd_memory());
    let lists = compute_code_into(&scene, &[("two planes".into(), code, 0)]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    // The word list again, with the word of texture state 0 before it.
    let (table, texels) = (CS_USC + 0x1000, CS_USC + 0x2000);
    let list_va = CS_USC;
    let mut list = target::encode_texture_word(0, 1, table).to_vec();
    list.extend([target::usc::SHADER, 0]);
    list.extend(((list_va + 0x40 - fuzzing::UVA) as u32).to_le_bytes());
    list.extend([target::usc::REGISTERS, 0x01, 0, 0]);
    list.extend([target::usc::NO_PRESHADER, 0]);
    write(list_va, &list);
    let (first, second) = planes;
    write(texels, &first);
    write(texels + 0x800, &second);
    write(table, &raw(texels, texels + 0x800));
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut s = Stream::new();
    s.first_barrier();
    let at = s.words.len();
    s.direct([16, 6, 1], [1, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(at, lists[0])]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut users).unwrap();
    let got = out_words(&scene, 4 * 16 * 6);
    for y in 0..6 {
        for x in 0..16 {
            let at = 4 * (y * 16 + x) as usize;
            let pixel = [0, 1, 2, 3].map(|c| f32::from_bits(got[at + c]));
            let far = pixel
                .iter()
                .zip(want(x, y))
                .any(|(a, b)| (a - b).abs() > 2e-5);
            assert!(!far, "({x}, {y}): {pixel:?}");
        }
    }
}

/// GZ26b2d: a multisampled texture that a program fetches as one of one
/// sample is refused by name, and so is the reverse.
#[test]
fn a_texture_of_the_wrong_samples_for_its_fetch_is_refused_by_name() {
    use super::sampling::host_image;
    use vmlab_hv_agx::translate::{Class, Image};
    let image = |ms: bool| Image {
        binding: 0,
        slot: 0,
        class: Class::Float,
        // SPIR-V Dim2D.
        dim: 1,
        arrayed: false,
        ms,
        depth: false,
    };
    let t = ms_texture(4);
    let tree = t.miptree().unwrap();
    let h = host_image(&t, &tree, &image(true)).unwrap();
    assert_eq!(h.samples, 4);
    assert_eq!(h.extent, (MS_SIDE, MS_SIDE, 1));
    let copies = super::sampling::copies(&tree, &h);
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].extent, (4 * MS_SIDE, MS_SIDE, 1));
    let why = host_image(&t, &tree, &image(false)).unwrap_err();
    assert!(why.contains("multisampled texture of 4 samples"), "{why}");
    let one = ms_texture(1);
    let tree = one.miptree().unwrap();
    let why = host_image(&one, &tree, &image(true)).unwrap_err();
    assert!(why.contains("fetched as a multisampled texture"), "{why}");
}

// ---------------------------------------------------------------------
// GZ28k: the depth comparison of a shadow sample.

/// The side of the depth texture of [`shadow_scene`], whose texel `i` (x
/// plus [`SHADOW_SIDE`] times y) is [`shadow_texel`]; the scene's pixel
/// (x, y) of the [`SHADOW_SIDE`] * 2 square samples texel (x / 2, y / 2).
const SHADOW_SIDE: u32 = 32;

/// The main part of [`shadow_scene`]'s fragment shader: the coordinate of
/// [`tex2d`'s corpus program](vk_program) (the pixel's centre over 64) in
/// `r0` and `r1`, the reference from uniform word 4 in `r2`, the shadow
/// sample of `shadow_2d` in `sample.jsonl` (texture state 0, sampler
/// state 1, an implicit level), and its one value in `r4` to `r7`, which
/// the epilog of [`vk_program`] stores as unorm 8.
fn shadow_main() -> Vec<u8> {
    let mut code = Vec::new();
    for hex in [
        "72021004",
        "72041104",
        "be8906140c00",
        "aa89c4020200",
        "be8d06240c00",
        "aa85c6020200",
        "1a09c412",
        "1a0dc212",
        "7e01440a8000",
        "7e05460a8000",
        "7e0988098000",
        "3181c0000062010100000400",
        "3800",
        "7e11400a8000",
        "7e15400a8000",
        "7e19400a8000",
        "7e1d400a8000",
    ] {
        code.extend(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
        );
    }
    code
}

/// The depth texture of [`shadow_scene`]: [`SHADOW_SIDE`] square,
/// GPU-tiled, a 32-bit float (`d16` false) or a 16-bit unorm channel.
fn shadow_texture(d16: bool) -> super::texture::Texture {
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::{Dimension, Texture};
    Texture {
        dimension: Dimension::D2,
        channels: if d16 { 0x09 } else { 0x21 },
        kind: if d16 { 0 } else { 4 },
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: MS_TEXELS,
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(if d16 { 2 } else { 4 }),
            width: SHADOW_SIDE,
            height: SHADOW_SIDE,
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
        },
    }
}

/// The depth of texel `i` of [`shadow_texture`]: `(i + 0.5) / 1024` as a
/// float, or `64 i + 32` as a 16-bit unorm, so that no reference of
/// [`a_shadow_sample_compares_its_reference_with_the_depth_texel`] but
/// the one meant to is near a texel.
fn shadow_texel(i: u32, d16: bool) -> f64 {
    if d16 {
        f64::from(64 * i + 32) / 65535.0
    } else {
        f64::from((i as f32 + 0.5) / 1024.0)
    }
}

/// The triangle scene with two triangles over the framebuffer, scissored
/// to [`SHADOW_SIDE`] * 2 square, whose fragment shader is
/// [`shadow_main`] with the preamble of `tex2d` of the Vulkan driver's
/// corpus: the depth texture of the set's first element, its sampler at
/// 24 with `Compare func` `func`, nearest and clamped, and the reference
/// `reference` in uniform word 4.
fn shadow_scene(d16: bool, func: u64, reference: f32) -> Scene {
    use super::cmdbuf::by_name;
    use super::texture::encode_texture;
    let full = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
    ];
    let side = u64::from(2 * SHADOW_SIDE);
    let scene = triangle_scene(&full, false, [0, 0, side, side]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let t = shadow_texture(d16);
    let tree = t.miptree().unwrap();
    assert!(tree.size <= uat::PAGE, "{} bytes", tree.size);
    let mut packed = Vec::with_capacity(tree.host_size() as usize);
    for i in 0..SHADOW_SIDE * SHADOW_SIDE {
        if d16 {
            packed.extend(((64 * i + 32) as u16).to_le_bytes());
        } else {
            packed.extend((shadow_texel(i, false) as f32).to_le_bytes());
        }
    }
    let mut guest = vec![0u8; tree.size as usize];
    tree.to_guest(&packed, &mut guest);
    write(MS_TEXELS, &guest);
    write(PICK_SET, &encode_texture(&t));
    let sampler = by_name("Sampler").pack(&[
        ("Maximum anisotropy", 1),
        ("Compare func", func),
        ("Compare enable", 1),
    ]);
    write(PICK_SET + 24, &sampler);
    let mut u = [0u32; 16];
    u[4] = reference.to_bits();
    u[8] = PICK_SET as u32;
    u[9] = (PICK_SET >> 32) as u32;
    let bytes: Vec<u8> = u.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(PICK_UNIFORMS, &bytes);
    write(PICK_CODE, &vk_program_with("tex2d", Some(&shadow_main())));
    write(
        FS_WORDS,
        &program_words(
            &[target::encode_uniform_word(0, 32, PICK_UNIFORMS)],
            PICK_CODE,
            0x100,
            Some(0),
        ),
    );
    scene
}

/// The main part of [`shadow_scene`] is the instructions it is said to be.
#[test]
fn the_shadow_sample_of_the_depth_comparison_scene_disassembles_as_mesas() {
    let mut code = shadow_main();
    code.extend([0x88, 0x00]);
    let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
    let mut at = 0;
    let lines: Vec<String> = program
        .main
        .iter()
        .map(|i| {
            let line = i.disasm(at);
            at += i.len();
            line
        })
        .collect();
    let text = lines.join("\n");
    for want in [
        "fmul     r3, ^r1, 0.015625",
        "mov      r0, r2",
        "mov      r1, r3",
        "mov      r2, u4",
        "smpf     r0, ts0, ss1, ^r0, 0, r2, shadow, 2d, x, auto_lod, a",
        "mov      r4, r0",
        "mov      r7, r0",
    ] {
        assert!(text.contains(want), "no {want:?} in\n{text}");
    }
}

/// GZ28k on the host: a shadow sample of a depth texture, of a 32-bit
/// float and of a 16-bit unorm channel, through a sampler of each compare
/// function. Each pixel is 255 where the reference passes the function
/// against its texel (the reference on the left, as Vulkan and GL compare)
/// and 0 where it fails, byte for byte; `Equal` and `Not Equal` of the
/// float texture at a reference that equals one texel exactly too.
#[test]
fn a_shadow_sample_compares_its_reference_with_the_depth_texel() {
    let half = |d16: bool| -> f32 {
        if d16 {
            // Between texels 511 and 512.
            (512.0 * 64.0 / 65535.0) as f32
        } else {
            0.5
        }
    };
    let mut cases = Vec::new();
    for d16 in [false, true] {
        for func in 0..8u64 {
            cases.push((d16, func, half(d16)));
        }
    }
    // A 16-bit unorm texel is a float only within the host's precision.
    cases.push((false, 4, shadow_texel(300, false) as f32));
    cases.push((false, 5, shadow_texel(300, false) as f32));
    for (d16, func, reference) in cases {
        let what = format!("d16 {d16}, func {func}, reference {reference}");
        let scene = shadow_scene(d16, func, reference);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let (notes, _) = run_kicks(&scene, &mut renderer, None);
        assert!(notes.is_empty(), "{what}: {notes:?}");
        let bytes = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
        let mut wrong = Vec::new();
        let mut passed = 0;
        for y in 0..2 * SHADOW_SIDE {
            for x in 0..2 * SHADOW_SIDE {
                let i = x / 2 + SHADOW_SIDE * (y / 2);
                let r = f64::from(reference);
                let d = shadow_texel(i, d16);
                let pass = match func {
                    0 => r <= d,
                    1 => r >= d,
                    2 => r < d,
                    3 => r > d,
                    4 => r == d,
                    5 => r != d,
                    6 => true,
                    _ => false,
                };
                passed += usize::from(pass);
                let want = if pass { [255u8; 4] } else { [0u8; 4] };
                let at = (y * STRIDE + 4 * x) as usize;
                if bytes[at..at + 4] != want && wrong.len() < 12 {
                    wrong.push(format!(
                        "({x}, {y}), texel {i}: {:?}, want {want:?}",
                        &bytes[at..at + 4]
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{what}: {wrong:#?}");
        eprintln!("GZ28k: {what}: {passed} pixels pass, all match");
    }
}

// ---------------------------------------------------------------------
// GZ28t: the level query of `textureQueryLod`.

/// The main part of [`lod_scene`]'s fragment shader: the coordinate of
/// [`tex2d`'s corpus program](vk_program) with half a pixel's step (the
/// pixel's centre over 2) in `r2` and `r3`, for a cube 1.0 in `r4`, and
/// the level query (`query_lod`) of the corpus's `smpf` at its
/// `auto_lod_bias` (the sampler's LOD bias of the descriptor, `u10l`) of
/// dimension `dim` (2 for 2D, 3 for a 2D array, 6 for a cube) into `r4`
/// to `r7`, which the epilog stores as unorm 8: the level the sample would
/// use in red and the level it computed in green.
fn lod_main(dim: u8) -> Vec<u8> {
    let mut lines = vec![
        "72021004",
        "72041104",
        "be8906140c00",
        "aa89c4020200",
        "be8d06240c00",
        "aa85c6020200",
        "9a89c4020200",
        "9a8dc2020200",
    ];
    if dim == 6 {
        lines.push("62110000803f");
    }
    let smpf = format!("31110494006{dim:x}1f01");
    let mut code = Vec::new();
    for hex in lines.into_iter().chain([smpf.as_str(), "3800"]) {
        code.extend(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
        );
    }
    code
}

/// The R8 texture of [`lod_scene`], GPU-tiled and mipmapped down to 1 by
/// 1: 3 by 3 (2 levels) for 2D, the same of 2 layers for a 2D array, and
/// faces of 6 by 6 (3 levels) for a cube. Its texels are not read.
fn lod_texture(dim: u8) -> super::texture::Texture {
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::{Dimension, Texture};
    let (dimension, side, layers, levels) = match dim {
        2 => (Dimension::D2, 3, 1, 2),
        3 => (Dimension::D2Array, 3, 2, 2),
        _ => (Dimension::Cube, 6, 6, 3),
    };
    Texture {
        dimension,
        channels: 0x00,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: levels - 1,
        address: MS_TEXELS,
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(1),
            width: side,
            height: side,
            layers,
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

/// The triangle scene scissored to one quad, 2 by 2 pixels, whose fragment
/// shader is [`lod_main`] with the preamble of `tex2d` of the Vulkan
/// driver's corpus: [`lod_texture`] as the set's first element, its
/// sampler at 24, linear in every filter, of minimum level `min_lod` and
/// maximum 15, and the sampler's LOD bias, the half `bias`, at 36, where
/// the driver's descriptor keeps it.
fn lod_scene(dim: u8, min_lod: f32, bias: u16) -> Scene {
    use super::cmdbuf::by_name;
    use super::texture::encode_texture;
    let full = [
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
    ];
    let scene = triangle_scene(&full, false, [0, 0, 2, 2]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let t = lod_texture(dim);
    let tree = t.miptree().unwrap();
    assert!(tree.size <= uat::PAGE, "{} bytes", tree.size);
    write(MS_TEXELS, &vec![0x80u8; tree.size as usize]);
    let mut set = encode_texture(&t);
    let sampler = by_name("Sampler").pack(&[
        ("Minimum LOD", (min_lod * 64.0) as u64),
        ("Maximum LOD", 15 * 64),
        ("Maximum anisotropy", 1),
        ("Magnify", 1),
        ("Minify", 1),
        ("Mip filter", 2),
    ]);
    set.resize(24, 0);
    set.extend(sampler);
    set.resize(64, 0);
    set[36..38].copy_from_slice(&bias.to_le_bytes());
    write(PICK_SET, &set);
    let mut u = [0u32; 16];
    u[8] = PICK_SET as u32;
    u[9] = (PICK_SET >> 32) as u32;
    let bytes: Vec<u8> = u.iter().flat_map(|w| w.to_le_bytes()).collect();
    write(PICK_UNIFORMS, &bytes);
    write(PICK_CODE, &vk_program_with("tex2d", Some(&lod_main(dim))));
    write(
        FS_WORDS,
        &program_words(
            &[target::encode_uniform_word(0, 32, PICK_UNIFORMS)],
            PICK_CODE,
            0x100,
            Some(0),
        ),
    );
    scene
}

/// The main part of [`lod_scene`] is the instructions it is said to be.
#[test]
fn the_level_query_of_the_lod_scene_disassembles_as_meant() {
    for (dim, name) in [(2, "2d"), (3, "2d_array"), (6, "cube")] {
        let mut code = lod_main(dim);
        code.extend([0x88, 0x00]);
        let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
        let mut at = 0;
        let lines: Vec<String> = program
            .main
            .iter()
            .map(|i| {
                let line = i.disasm(at);
                at += i.len();
                line
            })
            .collect();
        let text = lines.join("\n");
        let dims = format!(", {name}, xyzw, auto_lod_bias");
        let mut want = vec![
            "fmul     $r2, ^r2, 0.5",
            "fmul     $r3, ^r1, 0.5",
            "smpf     r4_r5_r6_r7, ts0, ss1, r2, u10l",
            "query_lod",
            dims.as_str(),
        ];
        if dim == 6 {
            want.push("ldimm    r4, 1065353216");
        }
        for w in want {
            assert!(text.contains(w), "no {w:?} in\n{text}");
        }
    }
}

/// GZ28t on the host: `textureQueryLod` of a mipmapped 2D, 2D array and
/// cube texture in one quad whose coordinate steps half a unit a pixel
/// (a quarter of a unit of a cube's face, whose coordinate is the step
/// over a major axis of 1 mapped to 0 to 1). The level the host computes
/// is log2 of the step in texels, 0.585 for each texture: the side 3 by
/// 0.5, and the face's 6 by 0.25. Each pixel's green is that level plus
/// the sampler's LOD bias, and its red the same clamped to the sampler's
/// minimum level and to the last level, each within 3 of 255 times it
/// (the host's precision of a level is its own).
#[test]
fn a_level_query_gives_the_level_the_host_computes_from_the_derivatives() {
    let computed = 1.5f32.log2();
    let mut cases = Vec::new();
    for dim in [2u8, 3, 6] {
        cases.push((dim, 0.0, 0.0, 0x0000u16));
        cases.push((dim, 0.0, -0.5, 0xb800));
        cases.push((dim, 0.75, 0.0, 0x0000));
    }
    for (dim, min_lod, bias, bits) in cases {
        let what = format!("dim {dim}, minimum level {min_lod}, bias {bias}");
        let last = if dim == 6 { 2.0 } else { 1.0 };
        let y = computed + bias;
        let x = y.clamp(min_lod, last);
        let unorm = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as i32;
        let scene = lod_scene(dim, min_lod, bits);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let (notes, _) = run_kicks(&scene, &mut renderer, None);
        assert!(notes.is_empty(), "{what}: {notes:?}");
        let bytes = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
        for py in 0..2u32 {
            for px in 0..2u32 {
                let at = (py * STRIDE + 4 * px) as usize;
                let got = &bytes[at..at + 4];
                let near = |b: u8, v: f32| (i32::from(b) - unorm(v)).abs() <= 3;
                assert!(
                    near(got[0], x) && near(got[1], y),
                    "{what}: ({px}, {py}) is {got:?}, want about [{}, {}, ..]",
                    unorm(x),
                    unorm(y)
                );
            }
        }
        eprintln!(
            "GZ28t: {what}: [{}, {}], want about [{}, {}]",
            bytes[0],
            bytes[1],
            unorm(x),
            unorm(y)
        );
    }
}

/// G33 (card #2918, GPU YC12, Q10 = O1), mark TR: `smpf` with its `kill`
/// flag (bit 69) in a draw's fragment shader draws what the same `smpf`
/// draws without it. Seen in the fragment shaders of the window server's
/// draws in the YC10 run q1. The program is [`lod_main`]'s, its `smpf`
/// Mesa's 8 bytes made the 12-byte form (bit 15 and 4 more bytes), with
/// and without the flag.
#[test]
fn smpf_with_kill_in_a_draw_draws_as_smpf_without_it() {
    let mut drawn = Vec::new();
    for kill in [0x00u8, 0x20] {
        let mut code = lod_main(2);
        // The `smpf` is followed by the 2 bytes of its `wait`.
        let smpf = code.len() - 10;
        code[smpf + 1] |= 0x80;
        code.splice(smpf + 8..smpf + 8, [kill, 0, 0, 0]);
        let ins = vmlab_hv_agx::isa::decode_one(&code, smpf).unwrap();
        assert_eq!((ins.op, ins.len()), (vmlab_hv_agx::isa::Op::Smpf, 12));
        assert_eq!(ins.modifier("kill"), Some(u32::from(kill != 0)));
        let scene = lod_scene(2, 0.0, 0);
        scene
            .memory
            .write_slice(
                &vk_program_with("tex2d", Some(&code)),
                GuestAddress(more_phys(PICK_CODE)),
            )
            .unwrap();
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let (notes, _) = run_kicks(&scene, &mut renderer, None);
        assert!(notes.is_empty(), "kill {kill:#x}: {notes:?}");
        drawn.push(read(&scene, LINEAR, (STRIDE * HEIGHT) as usize));
    }
    // The quad holds the level query's green, not the clear.
    let unorm = (1.5f32.log2() * 255.0).round() as i32;
    assert!(
        (i32::from(drawn[0][1]) - unorm).abs() <= 3,
        "{}",
        drawn[0][1]
    );
    assert!(drawn[0] == drawn[1], "the flag changed a pixel");
}

/// G40 (card #2928, GPU YC14): a draw whose fragment shader is past
/// `MAX_CODE` is drawn as the case its uniforms reach. The shader is the
/// dispatch of our own of `dispatch_tests` (1,400 cases of 56 bytes, each
/// Mesa's clear from uniform halves 4 to 11 into the tile), which the
/// low half of the red channel chooses: 1.0 and 1,250 steps of its last
/// bit, which the 8-bit target takes as 1. The code is past the linear
/// target in the scene's pages, up to their end.
#[test]
fn a_draw_with_a_fragment_shader_past_max_code_draws_the_case_it_reaches() {
    use super::dispatch_tests::{REACHED, dispatch_code};
    const LONG_CODE: u64 = LINEAR + STRIDE as u64 * HEIGHT as u64;
    let code = dispatch_code();
    assert!(code.len() > super::background::MAX_CODE);
    assert!(LONG_CODE + code.len() as u64 <= USC_PAGE + MORE * uat::PAGE);
    let vertices = [[-0.9, -0.8], [0.9, -0.8], [0.0, 0.9]];
    let scene = triangle_scene(&vertices, false, [0, 0, WIDTH.into(), HEIGHT.into()]);
    write_pages(&scene, LONG_CODE, &code);
    let red = f32::from_bits(1.0f32.to_bits() + REACHED);
    let colour = [red, 0.0, 1.0, 1.0];
    let bytes: Vec<u8> = colour.iter().flat_map(|c| c.to_le_bytes()).collect();
    write_pages(&scene, FS_UNIFORMS, &bytes);
    write_pages(
        &scene,
        FS_WORDS,
        &program_words(
            &[target::encode_uniform_word(4, 8, FS_UNIFORMS)],
            LONG_CODE,
            0,
            None,
        ),
    );
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let (inside, outside) = (
        pixel_at(&scene, WIDTH / 2, HEIGHT / 3),
        pixel_at(&scene, 1, HEIGHT - 2),
    );
    assert!(near(inside, [1.0, 0.0, 1.0, 1.0]), "{inside:?}");
    assert!(near(outside, COLOUR), "{outside:?}");
}

/// Card #2918 (GPU YC12): a sample at an implicit level through a sampler
/// of unnormalised coordinates, which has the base level alone: each pixel
/// reads the texel its centre names, at `auto_lod` and at `auto_lod_bias`
/// with a bias of 2, the form Mesa's GL driver gives a rectangle texture.
/// The program is [`lod_main`]'s with its scale 1 for 0.5, and Mesa's
/// `smpf` with no level query; the texture is 3 by 3, R8,
/// linear, each texel another value.
#[test]
fn unnormalised_coordinates_at_an_implicit_level_read_the_texel_they_name() {
    use super::cmdbuf::by_name;
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::encode_texture;
    const HALF_X: [u8; 6] = [0x9a, 0x89, 0xc4, 0x02, 0x02, 0x00];
    const HALF_Y: [u8; 6] = [0x9a, 0x8d, 0xc2, 0x02, 0x02, 0x00];
    const AUTO: [u8; 8] = [0x31, 0x11, 0x04, 0x00, 0x00, 0x62, 0x0f, 0x01];
    const BIAS: [u8; 8] = [0x31, 0x11, 0x04, 0x14, 0x00, 0x62, 0x1f, 0x01];
    let mut code = lod_main(2);
    let smpf = code.len() - 10;
    assert_eq!(code[smpf - 12..smpf - 6], HALF_X);
    assert_eq!(code[smpf - 6..smpf], HALF_Y);
    // The immediates 0.5 made 1.
    code[smpf - 12 + 4] = 0x03;
    code[smpf - 6 + 4] = 0x03;
    let mut t = lod_texture(2);
    t.last_level = 0;
    t.shape = Shape {
        tiling: Tiling::Linear,
        element: Element::pixel(1),
        mipmapped: false,
        linear_stride: 16,
        ..t.shape
    };
    let texel = |x: u32, y: u32| (40 + 60 * x + 90 * y).min(255) as u8;
    let mut texels = vec![0u8; 16 * 3];
    for y in 0..3u32 {
        for x in 0..3u32 {
            texels[(16 * y + x) as usize] = texel(x, y);
        }
    }
    let sampler = by_name("Sampler").pack(&[
        ("Maximum LOD", 0),
        ("Maximum anisotropy", 1),
        ("Pixel coordinates", 1),
    ]);
    for word in [AUTO, BIAS] {
        code[smpf..smpf + 8].copy_from_slice(&word);
        let scene = lod_scene(2, 0.0, 0x4000);
        let put = |va: u64, bytes: &[u8]| {
            scene
                .memory
                .write_slice(bytes, GuestAddress(more_phys(va)))
                .unwrap();
        };
        put(MS_TEXELS, &texels);
        put(PICK_SET, &encode_texture(&t));
        put(PICK_SET + 24, &sampler);
        put(PICK_CODE, &vk_program_with("tex2d", Some(&code)));
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let (notes, _) = run_kicks(&scene, &mut renderer, None);
        assert!(notes.is_empty(), "{word:02x?}: {notes:?}");
        let bytes = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
        for y in 0..2u32 {
            for x in 0..2u32 {
                let at = (y * STRIDE + 4 * x) as usize;
                assert_eq!(bytes[at], texel(x, y), "{word:02x?}: pixel ({x}, {y})");
            }
        }
    }
}

/// Card #2929: the shape of the draw of G41, with a program of our own:
/// one `smpf` of a linear filter through a sampler of unnormalised
/// coordinates, whose comparison is enabled as `compare` says, over the
/// whole framebuffer. The program is [`lod_main`]'s with its scale 1 for
/// 0.5 and Mesa's `smpf` at `auto_lod`; the texture is R8, linear, of
/// `size`, each texel another value than its neighbours.
fn pixel_strip_scene(
    size: (u32, u32),
    compare: Option<u64>,
    layered: bool,
) -> (Scene, impl Fn(u32, u32) -> u8) {
    use super::cmdbuf::by_name;
    use super::miptree::{Element, Shape, Tiling};
    use super::texture::encode_texture;
    use super::vdm_tests::pack;
    let mut code = lod_main(2);
    let smpf = code.len() - 10;
    code[smpf - 12 + 4] = 0x03;
    code[smpf - 6 + 4] = 0x03;
    code[smpf..smpf + 8].copy_from_slice(&[0x31, 0x11, 0x04, 0x00, 0x00, 0x62, 0x0f, 0x01]);
    if layered {
        // `2d_array`, and `ldimm r4, 1` before it: the layer.
        code[smpf + 5] = 0x63;
        code.splice(smpf..smpf, [0x62, 0x11, 0x01, 0x00, 0x00, 0x00]);
    }
    let stride = size.0.next_multiple_of(16);
    // The sample is of the layer 1, and the layer 0 is 0.
    let first = if layered {
        (stride * size.1).next_multiple_of(128)
    } else {
        0
    };
    assert!(u64::from(first + stride * size.1) <= uat::PAGE);
    let mut t = lod_texture(if layered { 3 } else { 2 });
    t.last_level = 0;
    t.shape = Shape {
        tiling: Tiling::Linear,
        element: Element::pixel(1),
        width: size.0,
        height: size.1,
        mipmapped: false,
        linear_stride: stride,
        linear_layer_stride: first.into(),
        ..t.shape
    };
    let texel = |x: u32, y: u32| (17 * x + 59 * y) as u8;
    let mut texels = vec![0u8; (first + stride * size.1) as usize];
    for y in 0..size.1 {
        for x in 0..size.0 {
            texels[(first + stride * y + x) as usize] = texel(x, y);
        }
    }
    let sampler = by_name("Sampler").pack(&[
        ("Maximum LOD", 0),
        ("Maximum anisotropy", 1),
        ("Magnify", 1),
        ("Minify", 1),
        ("Pixel coordinates", 1),
        ("Compare func", compare.unwrap_or(0)),
        ("Compare enable", u64::from(compare.is_some())),
    ]);
    let scene = lod_scene(2, 0.0, 0);
    let put = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    put(MS_TEXELS, &texels);
    put(PICK_SET, &encode_texture(&t));
    put(PICK_SET + 24, &sampler);
    put(PICK_CODE, &vk_program_with("tex2d", Some(&code)));
    put(
        SCISSORS,
        &pack(
            "Scissor",
            &[
                ("Max X", WIDTH.into()),
                ("Max Y", HEIGHT.into()),
                ("Max Z", 1.0f32.to_bits().into()),
            ],
        ),
    );
    (scene, texel)
}

#[test]
fn a_linear_sample_at_unnormalised_coordinates_over_a_whole_target_ends() {
    // G523 (card #3046): the last one samples a layer of an array.
    for (size, compare, layered) in [
        ((100, 70), None, false),
        ((1024, 15), None, false),
        ((1024, 15), Some(7), false),
        ((100, 70), None, true),
    ] {
        let (scene, texel) = pixel_strip_scene(size, compare, layered);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let (notes, _) = run_kicks(&scene, &mut renderer, None);
        assert!(notes.is_empty(), "{size:?}: {notes:?}");
        let bytes = read(&scene, LINEAR, (STRIDE * HEIGHT) as usize);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = (y * STRIDE + 4 * x) as usize;
                let want = texel(x.min(size.0 - 1), y.min(size.1 - 1));
                assert!(
                    bytes[at].abs_diff(want) <= 1,
                    "{size:?}: pixel ({x}, {y}) is {}, want {want}",
                    bytes[at]
                );
            }
        }
    }
}

/// Where the nearest filter of the M1 takes a texel, measured on the Mac with
/// the scenes `tie_wrap_*` of `hv/scripts/macos-m1-pictures` (card #3196):
/// a wrap (its `Wrap S`), an axis (0 to 2) and its size, and coordinates as the
/// bits of their floats with the texel of each. For all but the last two of
/// a list (for the depth, all of `clamp`), the exact product names the
/// neighbour.
type NearestRows = (u64, usize, u32, &'static [(u32, u32)]);
const NEAREST_OF_THE_M1: [NearestRows; 9] = [
    (
        0,
        0,
        201,
        &[
            (0x3ebf_0b76, 75),
            (0x3f39_f343, 146),
            (0xbfe9_b61a, 0),
            (0x3fbf_ae7b, 200),
        ],
    ),
    (
        1,
        0,
        201,
        &[
            (0xc01d_4b25, 109),
            (0xbfc8_98d6, 87),
            (0xbe55_f85c, 159),
            (0x3ebf_0b76, 75),
            (0x4032_4ef7, 158),
            (0xbfec_e53a, 30),
            (0x3fc2_dd95, 104),
        ],
    ),
    (
        2,
        0,
        201,
        &[
            (0xc01e_e2b5, 96),
            (0xbfc8_98d6, 87),
            (0xbecb_c7f8, 79),
            (0x3ebf_0b76, 75),
            (0x3fc5_69b6, 91),
            (0x4032_4ef7, 158),
            (0xbfec_e543, 29),
            (0x3fc5_69b2, 92),
        ],
    ),
    (
        0,
        1,
        173,
        &[
            (0x3e8e_0ecc, 48),
            (0x3f0f_899e, 97),
            (0xbfe9_cdab, 0),
            (0x3fbf_a14b, 172),
        ],
    ),
    (
        1,
        1,
        173,
        &[
            (0xc011_6325, 126),
            (0xbfb9_b603, 95),
            (0xbe55_1634, 137),
            (0x3e8e_0ecc, 48),
            (0x3fe9_cdb0, 143),
            (0x402f_5a44, 128),
            (0x3fc2_96f0, 90),
        ],
    ),
    (
        2,
        1,
        173,
        &[
            (0xc02c_64a0, 119),
            (0xbfb9_b603, 95),
            (0xbec9_3fa5, 67),
            (0x3e8e_0ecc, 48),
            (0x3fbc_aba7, 90),
            (0x402f_5a44, 128),
            (0x3fc5_8c94, 78),
        ],
    ),
    (
        0,
        2,
        13,
        &[(0xbf44_ec52, 0), (0x3f31_3b18, 9), (0x400e_c4e9, 12)],
    ),
    (
        1,
        2,
        13,
        &[
            (0xbe1d_89d9, 11),
            (0xb300_0000, 0),
            (0xbfec_4ec9, 1),
            (0x3fbb_13b8, 6),
        ],
    ),
    (
        2,
        2,
        13,
        &[
            (0xc018_9d8a, 4),
            (0xbec4_ec51, 4),
            (0x3fe2_7627, 2),
            (0xbfec_4ecb, 1),
            (0x3fc4_ec49, 6),
        ],
    ),
];

/// G1182 (card #3196) on a device: the nearest filter takes the texel of the
/// M1 at the border of two, for each wrap, in a 2D picture, a layer of an array
/// and a 3D picture. A quad of 2 by 2 pixels samples at one coordinate,
/// which the uniforms `u12` to `u14` hold, that the preamble loads from 48 on
/// in the set: `mov r2, u12`, `mov r3, u13`, `mov r4, u14` and Mesa's `smpf` of
/// `ts0` through `ss1` at `auto_lod`. The picture is as long as the axis asks and 3 wide on the others, and a texel
/// is its place on that axis.
#[test]
fn a_nearest_sample_at_the_border_of_two_texels_takes_the_one_of_the_m1() {
    use super::cmdbuf::by_name;
    use super::miptree::{Element, Miptree, Shape};
    use super::texture::{Dimension, encode_texture};
    for (dim, layer) in [(2u8, 0u32), (3, 1), (5, 0)] {
        for (wrap, axis, n, rows) in NEAREST_OF_THE_M1 {
            if (axis == 2) != (dim == 5) {
                continue;
            }
            let mut size = [3, 3, 1];
            size[axis] = n;
            let layers = if dim == 3 { 2 } else { size[2] };
            let base = lod_texture(2);
            let t = super::texture::Texture {
                dimension: match dim {
                    2 => Dimension::D2,
                    3 => Dimension::D2Array,
                    _ => Dimension::D3,
                },
                last_level: 0,
                shape: Shape {
                    element: Element::pixel(1),
                    width: size[0],
                    height: size[1],
                    layers,
                    mipmapped: false,
                    ..base.shape
                },
                ..base
            };
            let tree = Miptree::new(t.shape).unwrap();
            // A layer the sample does not name is 255.
            let host: Vec<u8> = (0..size[0] * size[1] * layers)
                .map(|i| {
                    let at = [i % size[0], i / size[0] % size[1], i / (size[0] * size[1])];
                    if dim == 3 && at[2] != layer {
                        255
                    } else {
                        at[axis] as u8
                    }
                })
                .collect();
            let mut texels = vec![0u8; tree.size as usize];
            tree.to_guest(&host, &mut texels);
            let sampler = by_name("Sampler").pack(&[
                ("Maximum LOD", 15 * 64),
                ("Maximum anisotropy", 1),
                ("Wrap S", wrap),
                ("Wrap T", wrap),
                ("Wrap R", wrap),
            ]);
            let code = [
                &[0x7e, 0x09, 0x98, 0x09, 0x80, 0x00][..],
                &[0x7e, 0x0d, 0x9a, 0x09, 0x80, 0x00],
                &[0x7e, 0x11, 0x9c, 0x09, 0x80, 0x00],
                &[0x31, 0x11, 0x04, 0x00, 0x00, 0x60 | dim, 0x0f, 0x01],
                &[0x38, 0x00],
            ]
            .concat();
            assert!(tree.size <= uat::PAGE, "{} bytes", tree.size);
            // An array does with a coordinate what one picture does.
            let count = if dim == 3 { 2 } else { rows.len() };
            for &(u, texel) in &rows[..count] {
                let mut at = [0.5f32.to_bits(); 3];
                at[axis] = u;
                if dim == 3 {
                    at[2] = layer;
                }
                let at: Vec<u8> = at.iter().flat_map(|w| w.to_le_bytes()).collect();
                let scene = lod_scene(2, 0.0, 0);
                for (va, bytes) in [
                    (MS_TEXELS, &texels),
                    (PICK_SET, &encode_texture(&t)),
                    (PICK_SET + 24, &sampler),
                    (PICK_SET + 48, &at),
                    (PICK_CODE, &vk_program_with("tex2d", Some(&code))),
                ] {
                    scene
                        .memory
                        .write_slice(bytes, GuestAddress(more_phys(va)))
                        .unwrap();
                }
                let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
                if open(&mut renderer).is_none() {
                    return;
                }
                let (notes, _) = run_kicks(&scene, &mut renderer, Some(true));
                assert!(notes.is_empty(), "dim {dim}: {notes:?}");
                assert_eq!(
                    u32::from(read(&scene, LINEAR, 1)[0]),
                    texel,
                    "dim {dim}, axis {axis} of {n}, wrap {wrap}: {} ({u:#010x})",
                    f32::from_bits(u)
                );
            }
        }
    }
}

/// The picture of the test of G2398, 5 by 4 texels of 8 bits. Its steps are
/// steep, so the weights below zero show, and the sum leaves the range.
const CUBIC: [[u8; 5]; 4] = [
    [0, 255, 40, 200, 90],
    [255, 255, 0, 10, 130],
    [30, 0, 0, 255, 255],
    [180, 70, 220, 255, 60],
];

/// What a bicubic sample of [`CUBIC`] at `at` gives, by the public definition
/// of Catmull and Rom's weights at a place in steps of 1/256.
fn cubic_sample(at: [f32; 2], wrap: u64) -> f64 {
    let axis = |u: f32, n: i64| {
        let place = f64::from(u) * n as f64 - 0.5;
        let t = ((place - place.floor()) * 256.0).round() / 256.0;
        let (t2, t3) = (t * t, t * t * t);
        let weights = [
            (-t + 2.0 * t2 - t3) / 2.0,
            (2.0 - 5.0 * t2 + 3.0 * t3) / 2.0,
            (t + 4.0 * t2 - 3.0 * t3) / 2.0,
            (t3 - t2) / 2.0,
        ];
        let first = place.floor() as i64 - 1;
        weights.into_iter().zip(first..).map(move |(w, texel)| {
            let inside = match wrap {
                0 => Some(texel.clamp(0, n - 1)),
                1 => Some(texel.rem_euclid(n)),
                _ => (0..n).contains(&texel).then_some(texel),
            };
            (w, inside)
        })
    };
    let mut sum = 0.0;
    for (wy, y) in axis(at[1], 4) {
        for (wx, x) in axis(at[0], 5) {
            // Past a border that is transparent black.
            let texel = x.zip(y).map_or(0, |(x, y)| CUBIC[y as usize][x as usize]);
            sum += wx * wy * f64::from(texel) / 255.0;
        }
    }
    sum.clamp(0.0, 1.0)
}

/// G2398 (card #3580) on a device: a sample through a sampler of two bicubic
/// filters is the sum of 16 texels, for each wrap that is taken. The program is
/// that of the test above, and the sampler has the comparison `Never` that
/// Apple's driver writes.
#[test]
fn a_bicubic_sample_is_the_weighted_sum_of_16_texels() {
    use super::cmdbuf::by_name;
    use super::miptree::{Miptree, Shape};
    use super::texture::encode_texture;
    let base = lod_texture(2);
    let t = super::texture::Texture {
        last_level: 0,
        shape: Shape {
            width: 5,
            height: 4,
            mipmapped: false,
            ..base.shape
        },
        ..base
    };
    let tree = Miptree::new(t.shape).unwrap();
    let mut texels = vec![0u8; tree.size as usize];
    tree.to_guest(&CUBIC.concat(), &mut texels);
    // `mov r2, u12`, `mov r3, u13` and the sample.
    let code = [
        &[0x7e, 0x09, 0x98, 0x09, 0x80, 0x00][..],
        &[0x7e, 0x0d, 0x9a, 0x09, 0x80, 0x00],
        &[0x31, 0x11, 0x04, 0x00, 0x00, 0x62, 0x0f, 0x01],
        &[0x38, 0x00],
    ]
    .concat();
    let mut clamped = [false; 2];
    for wrap in [0u64, 1, 3] {
        let sampler = by_name("Sampler").pack(&[
            ("Maximum LOD", 14 * 64),
            ("Maximum anisotropy", 1),
            ("Magnify", 2),
            ("Minify", 2),
            ("Wrap S", wrap),
            ("Wrap T", wrap),
            ("Wrap R", wrap),
            ("Compare func", 7),
            ("Compare enable", 1),
        ]);
        for at in [
            // The centre of a texel, and places between four of them.
            [0.5f32, 0.375],
            [0.41, 0.44],
            [0.337, 0.61],
            [0.63, 0.5],
            [0.72, 0.8],
            [0.22, 0.27],
            // At the edges and outside.
            [0.03, 0.96],
            [0.98, 0.02],
            [-0.07, 0.4],
            [1.13, 1.09],
        ] {
            let scene = lod_scene(2, 0.0, 0);
            let place: Vec<u8> = at.iter().flat_map(|c| c.to_le_bytes()).collect();
            for (va, bytes) in [
                (MS_TEXELS, &texels),
                (PICK_SET, &encode_texture(&t)),
                (PICK_SET + 24, &sampler),
                (PICK_SET + 48, &place),
                (PICK_CODE, &vk_program_with("tex2d", Some(&code))),
            ] {
                scene
                    .memory
                    .write_slice(bytes, GuestAddress(more_phys(va)))
                    .unwrap();
            }
            let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
            if open(&mut renderer).is_none() {
                return;
            }
            let (notes, _) = run_kicks(&scene, &mut renderer, Some(true));
            assert!(notes.is_empty(), "wrap {wrap}: {notes:?}");
            let got = f64::from(read(&scene, LINEAR, 1)[0]);
            let want = cubic_sample(at, wrap) * 255.0;
            assert!(
                (got - want).abs() <= 0.6,
                "wrap {wrap} at {at:?}: {got}, want {want}"
            );
            clamped[0] |= want == 0.0;
            clamped[1] |= want == 255.0;
        }
    }
    assert_eq!(clamped, [true; 2], "no sum left the range");
}

/// What a linear sample of [`CUBIC`] at `at` gives, clamped to the edge.
fn linear_sample(at: [f32; 2]) -> f64 {
    let axis = |u: f32, n: i64| {
        let place = f64::from(u) * n as f64 - 0.5;
        let (first, t) = (place.floor() as i64, place - place.floor());
        [(1.0 - t, first), (t, first + 1)].map(|(w, texel)| (w, texel.clamp(0, n - 1) as usize))
    };
    let mut sum = 0.0;
    for (wy, y) in axis(at[1], 4) {
        for (wx, x) in axis(at[0], 5) {
            sum += wx * wy * f64::from(CUBIC[y][x]) / 255.0;
        }
    }
    sum
}

/// [`CUBIC`] as a texture at [`MS_TEXELS`], and its bytes there.
pub(super) fn cubic_texture() -> (super::texture::Texture, Vec<u8>) {
    use super::miptree::{Miptree, Shape};
    let base = lod_texture(2);
    let t = super::texture::Texture {
        last_level: 0,
        shape: Shape {
            width: 5,
            height: 4,
            mipmapped: false,
            ..base.shape
        },
        ..base
    };
    let tree = Miptree::new(t.shape).unwrap();
    let mut texels = vec![0u8; tree.size as usize];
    tree.to_guest(&CUBIC.concat(), &mut texels);
    (t, texels)
}

/// A linear sampler and a bicubic one, both clamped to the edge.
fn linear_and_cubic() -> [Vec<u8>; 2] {
    use super::cmdbuf::by_name;
    [1u64, 2].map(|filter| {
        by_name("Sampler").pack(&[
            ("Maximum LOD", 14 * 64),
            ("Maximum anisotropy", 1),
            ("Magnify", filter),
            ("Minify", filter),
            ("Compare func", 7),
            ("Compare enable", 1),
        ])
    })
}

/// G2470 (card #3597) on a device: a sample whose sampler number is in a
/// register takes the 16 texels where the slot that the register names is
/// bicubic, and the host's linear filter where it is linear.
#[test]
fn a_bicubic_sampler_that_a_register_names_takes_16_texels() {
    use super::target;
    use super::texture::encode_texture;
    let (t, texels) = cubic_texture();
    // Slot 0 is linear and slot 1 bicubic, both clamped to the edge.
    let samplers = linear_and_cubic();
    for (named, sampler) in samplers.iter().enumerate() {
        // `mov r2, u12`, `mov r3, u13`, `ldimm r4, named` and
        // `smpf r4..r7, ts0, r4l, r2`.
        let code = [
            &[0x7e, 0x09, 0x98, 0x09, 0x80, 0x00][..],
            &[0x7e, 0x0d, 0x9a, 0x09, 0x80, 0x00],
            &[0x62, 0x11, named as u8, 0x00, 0x00, 0x00],
            &[0x31, 0x11, 0x04, 0x00, 0x00, 0x62, 0x0f, 0x48],
            &[0x38, 0x00],
        ]
        .concat();
        for at in [
            // Places between four texels, where the two filters differ.
            [0.41f32, 0.44],
            [0.337, 0.61],
            [0.63, 0.5],
            [0.72, 0.8],
            [0.22, 0.27],
        ] {
            let scene = lod_scene(2, 0.0, 0);
            let mut slots = target::encode_texture_word(0, 2, PICK_SAMPLERS);
            slots[0] = target::usc::SAMPLER;
            let words = program_words(
                &[target::encode_uniform_word(0, 32, PICK_UNIFORMS), slots],
                PICK_CODE,
                0x100,
                Some(0),
            );
            let place: Vec<u8> = at.iter().flat_map(|c| c.to_le_bytes()).collect();
            for (va, bytes) in [
                (MS_TEXELS, &texels),
                (PICK_SET, &encode_texture(&t)),
                (PICK_SET + 24, sampler),
                (PICK_SAMPLERS, &samplers.concat()),
                (FS_WORDS, &words),
                (PICK_SET + 48, &place),
                (PICK_CODE, &vk_program_with("tex2d", Some(&code))),
            ] {
                scene
                    .memory
                    .write_slice(bytes, GuestAddress(more_phys(va)))
                    .unwrap();
            }
            let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
            if open(&mut renderer).is_none() {
                return;
            }
            let (notes, _) = run_kicks(&scene, &mut renderer, Some(true));
            assert!(notes.is_empty(), "slot {named}: {notes:?}");
            let got = f64::from(read(&scene, LINEAR, 1)[0]);
            let want = [linear_sample(at), cubic_sample(at, 0)].map(|v| v * 255.0);
            assert!((want[0] - want[1]).abs() > 2.0, "{at:?} tells them apart");
            assert!(
                (got - want[named]).abs() <= 1.0,
                "slot {named} at {at:?}: {got}, want {want:?}"
            );
        }
    }
}

/// What the scene of [`pick_filtered_scene`] draws; `None` with no device.
fn pick_filtered(
    t: &super::texture::Texture,
    texels: &[u8],
    at: [f32; 2],
    code: &[u8],
) -> Option<u8> {
    let scene = pick_filtered_scene(t, texels, at, code);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer)?;
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(renderer.timing().unwrap().probe_ns > 0, "no probe ran");
    Some(read(&scene, LINEAR, 1)[0])
}

/// `code` in place of `pick`'s main part: `t`, which holds `texels`, is element
/// 9 of the set, at the offset in `u14`, and `at` is in `u12` and `u13`. The
/// register's samplers are [`linear_and_cubic`].
pub(super) fn pick_filtered_scene(
    t: &super::texture::Texture,
    texels: &[u8],
    at: [f32; 2],
    code: &[u8],
) -> Scene {
    use super::target;
    use super::texture::encode_texture;
    let place = PICK_COMBINED + 64 * 9;
    let scene = pick_scene("pick", 0);
    // No heap: the register names one of the bound samplers.
    let run = fuzzing::RUN_FRAGMENT;
    scene.kwrite64(run + layout::fragment::SAMPLER_ARRAY, 0);
    scene.kwrite32(run + layout::fragment::SAMPLER_COUNT, 0);
    let mut slots = target::encode_texture_word(0, 2, PICK_SAMPLERS);
    slots[0] = target::usc::SAMPLER;
    let words = program_words(
        &[target::encode_uniform_word(0, 32, PICK_UNIFORMS), slots],
        PICK_CODE,
        0x100,
        Some(0),
    );
    let uniforms = [at[0].to_bits(), at[1].to_bits(), place as u32];
    let uniforms: Vec<u8> = uniforms.iter().flat_map(|w| w.to_le_bytes()).collect();
    for (va, bytes) in [
        (MS_TEXELS, texels),
        (PICK_SET + place, &encode_texture(t)),
        (PICK_SAMPLERS, &linear_and_cubic().concat()),
        (PICK_UNIFORMS + 4 * 12, &uniforms),
        (FS_WORDS, &words),
        (PICK_CODE, &vk_program_with("pick", Some(code))),
    ] {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    }
    scene
}

/// The program of [`pick_filtered`] that samples through sampler `named`:
/// `mov r8, u12`, `mov r9, u13`, `mov r11, u14`, `ldimm r1, named << 16`,
/// `ldimm r5, 0` and `smpf r4..r7, du8, r11, r1h, r8, r5l`.
pub(super) fn pick_filter(named: u8) -> Vec<u8> {
    [
        &[0x7e, 0x21, 0x98, 0x09, 0x80, 0x00][..],
        &[0x7e, 0x25, 0x9a, 0x09, 0x80, 0x00],
        &[0x7e, 0x2d, 0x9c, 0x09, 0x80, 0x00],
        &[0x62, 0x05, 0x00, 0x00, named, 0x00],
        &[0x62, 0x15, 0x00, 0x00, 0x00, 0x00],
        &[
            0x31, 0x91, 0x10, 0x0a, 0xd6, 0x62, 0x5f, 0x43, 0x04, 0x00, 0x00, 0x00,
        ],
        &[0x38, 0x00],
    ]
    .concat()
}

/// G2470 (card #3638) on a device: the same of a texture whose descriptor is
/// at an offset that the thread computes, which the module takes from the table
/// of the draw. The other textures of the set have one texel each.
#[test]
fn a_bicubic_sampler_takes_16_texels_of_a_texture_at_a_computed_offset() {
    let (t, texels) = cubic_texture();
    for named in [0, 1] {
        for at in [[0.41f32, 0.44], [0.337, 0.61], [0.63, 0.5], [0.72, 0.8]] {
            let Some(got) = pick_filtered(&t, &texels, at, &pick_filter(named)) else {
                return;
            };
            let want = [linear_sample(at), cubic_sample(at, 0)].map(|v| v * 255.0);
            assert!((want[0] - want[1]).abs() > 2.0, "{at:?} tells them apart");
            assert!(
                (f64::from(got) - want[usize::from(named)]).abs() <= 1.0,
                "slot {named} at {at:?}: {got}, want {want:?}"
            );
        }
    }
}

/// G2470 (card #3638) on a device: the sum keeps to the range of the texture
/// that the thread took from the table. The texture has one texel among others
/// of one value, the place is beside it, and the program adds a number to the
/// sum, which leaves the range there: a normalised texture gives 0 for it, and
/// one of halves keeps it. G2563 (card #3640): an extended range one gives its
/// largest number. G2555: one of 32-bit floats gives the texel at the place.
#[test]
fn a_bicubic_sum_keeps_to_the_range_of_the_texture_of_the_table() {
    use super::miptree::{Element, Miptree, Shape};
    let (t, _) = cubic_texture();
    // A place one and a half texels to the right of the texel (2, 1), at the
    // left side of the texel (4, 1).
    let at = [4.0f32 / 5.0, 1.5 / 4.0];
    let half = |v: u16| v.to_le_bytes().to_vec();
    let word = |v: u32| v.to_le_bytes().to_vec();
    // -1/16 is Catmull and Rom's weight of the texel (2, 1) there.
    for (channels, kind, x, one, others, add, want) in [
        (0x00, 0, 2, vec![0xffu8], vec![0], 0.5f32, 0.5),
        (0x09, 4, 2, half(0x3c00), half(0), 0.5, 0.5 - 0.0625),
        // The sum is 1.25 + 0.125, or the largest number, 639/510.
        (
            0x26,
            5,
            2,
            word(0),
            word(0x3fff_ffff),
            -0.75,
            639.0 / 510.0 - 0.75,
        ),
        (0x21, 4, 4, word(0x3f80_0000), word(0), -0.75, 0.25),
    ] {
        // `ldimm r12, add` and `fadd r4, r4, r12`, after the wait.
        let mut code = pick_filter(1);
        code.extend([0x62, 0x31]);
        code.extend(add.to_le_bytes());
        code.extend([0xaa, 0x91, 0xc8, 0x82, 0x2d, 0x00]);
        let whole = vk_program_with("pick", Some(&code));
        let program = vmlab_hv_agx::program::from_parts(&whole[0x100..], None).unwrap();
        let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
        assert!(text.join("\n").contains("r4, ^r4, ^r12"), "{text:?}");
        let t = super::texture::Texture {
            channels,
            kind,
            shape: Shape {
                element: Element::pixel(one.len() as u32),
                ..t.shape
            },
            ..t
        };
        let mut rows = others.repeat(20);
        rows[(5 + x) * one.len()..(6 + x) * one.len()].copy_from_slice(&one);
        let tree = Miptree::new(t.shape).unwrap();
        let mut texels = vec![0u8; tree.size as usize];
        tree.to_guest(&rows, &mut texels);
        let Some(got) = pick_filtered(&t, &texels, at, &code) else {
            return;
        };
        assert!(
            (f64::from(got) - want * 255.0).abs() <= 1.0,
            "channels {channels:#x}: {got}, want {}",
            want * 255.0
        );
    }
}

// ---------------------------------------------------------------------
// GZ26b2d: a multisampled depth and stencil buffer.

/// Where the depth and the stencil buffer of [`ms_zs_scene`] are: a page
/// each, of 32 by 32 pixels of up to 4 samples.
const MS_DEPTH: u64 = TILED;
const MS_STENCIL: u64 = TILED + uat::PAGE;
/// The side of the framebuffer of [`ms_zs_scene`].
const MS_ZS_SIDE: u32 = 32;
/// The stencil reference that the draw of [`ms_zs_scene`] writes.
const MS_ZS_REFERENCE: u8 = 0x5a;

/// The depth (`stencil` false) or the stencil buffer of [`ms_zs_scene`]
/// as an image of `samples` samples, as the renderer lays it out.
fn ms_zs_image(stencil: bool, samples: u32) -> Target {
    Target {
        index: 0,
        format: if stencil {
            Format::R8Unorm
        } else {
            Format::R32Float
        },
        layout: Layout::GpuTiled,
        width: MS_ZS_SIDE,
        height: MS_ZS_SIDE,
        address: if stencil { MS_STENCIL } else { MS_DEPTH },
        view: target::View {
            samples,
            ..target::View::PLAIN
        },
    }
}

/// The depth of sample `s` of pixel (`x`, `y`) before the draw: no two
/// samples of the buffer alike, each exact in a float and inside [0, 1].
fn ms_zs_depth(x: u32, y: u32, s: u32) -> f32 {
    ((y * MS_ZS_SIDE + x) * 4 + s + 1) as f32 / 8192.0
}

/// The stencil of sample `s` of pixel (`x`, `y`) before the draw: the
/// samples of a pixel unlike, and never the draw's reference.
fn ms_zs_stencil(x: u32, y: u32, s: u32) -> u8 {
    let v = (x * 7 + y * 3 + s * 61) as u8 ^ 0x15;
    if v == MS_ZS_REFERENCE { v ^ 1 } else { v }
}

/// The scene of a multisampled render pass of `samples` samples with a
/// float depth buffer and a stencil buffer, of no render target (R1 of
/// GZ25b): the framebuffer is [`MS_ZS_SIDE`] square, the sample locations
/// the standard ones of `samples`, and both buffers are loaded from their
/// patterns and stored back in place. One draw of the triangle scene's
/// quad over the left half, at depth 0.5, with a depth test that always
/// passes and writes and a stencil test that always passes and replaces
/// with [`MS_ZS_REFERENCE`].
fn ms_zs_scene(samples: u32) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let quad = [
        [-1.0, -1.0],
        [0.0, -1.0],
        [0.0, 1.0],
        [-1.0, -1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
    ];
    let side = u64::from(MS_ZS_SIDE);
    let scene = triangle_scene(&quad, false, [0, 0, side, side]);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let rel = |va: u64| va - fuzzing::UVA;
    // The background program: Mesa's clear of `samples` samples; the
    // end-of-tile program stores no render target.
    let (code, main, preamble) = ms_corpus_program("r8g8b8a8_unorm", "clear", samples);
    write(BG_CODE, &code);
    write(
        BG_WORDS,
        &program_words(
            &[target::encode_uniform_word(4, 8, CLEAR)],
            BG_CODE,
            main,
            preamble,
        ),
    );
    write(EMPTY_EOT_CODE, &[0x88, 0x00]);
    write(EOT_WORDS, &program_words(&[], EMPTY_EOT_CODE, 0, None));
    // The buffers, each sample its own value.
    for stencil in [false, true] {
        let image = ms_zs_image(stencil, samples);
        assert!(image.span() as u64 <= uat::PAGE, "{} bytes", image.span());
        let mut packed = Vec::with_capacity(image.packed_size());
        for y in 0..MS_ZS_SIDE {
            for x in 0..MS_ZS_SIDE {
                for s in 0..samples {
                    if stencil {
                        packed.push(ms_zs_stencil(x, y, s));
                    } else {
                        packed.extend(ms_zs_depth(x, y, s).to_le_bytes());
                    }
                }
            }
        }
        let mut span = vec![0xeeu8; image.span()];
        image.store(&packed, &mut span);
        write(image.address, &span);
    }
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite32(params + layout::fragment::WIDTH, MS_ZS_SIDE);
    scene.kwrite32(params + layout::fragment::HEIGHT, MS_ZS_SIDE);
    scene.kwrite64(
        params + layout::fragment::PPP_MULTISAMPLECTL,
        target::default_sample_locations(samples).unwrap(),
    );
    let zls = pack(
        "ZLS Control",
        &[("Z Store", 1), ("Z Load", 1), ("S Store", 1), ("S Load", 1)],
    );
    scene.kwrite64(
        params + layout::fragment::ZLS_CTRL,
        u64::from_le_bytes(zls.try_into().unwrap()),
    );
    scene.kwrite64(params + layout::fragment::Z_LOAD, MS_DEPTH);
    scene.kwrite64(params + layout::fragment::Z_STORE, MS_DEPTH);
    scene.kwrite64(params + layout::fragment::S_LOAD, MS_STENCIL);
    scene.kwrite64(params + layout::fragment::S_STORE, MS_STENCIL);
    // The draw's state: the triangle scene's, of the framebuffer of
    // `MS_ZS_SIDE`, with the depth and stencil tests.
    let f = |v: f32| u64::from(v.to_bits());
    let w = MS_ZS_SIDE as f32;
    let face = pack(
        "Fragment face",
        &[
            ("Depth function", 7),
            ("Stencil reference", u64::from(MS_ZS_REFERENCE)),
        ],
    );
    let record = [
        header(&[
            ("Fragment control", 1),
            ("Fragment front face", 1),
            ("Fragment front stencil", 1),
            ("Fragment back face", 1),
            ("Depth bias/scissor", 1),
            ("Viewport", 1),
            ("Viewport count", 1),
            ("Cull", 1),
            ("Fragment shader", 1),
        ]),
        pack(
            "Fragment control",
            &[("Scissor enable", 1), ("Stencil test enable", 1)],
        ),
        face.clone(),
        pack(
            "Fragment stencil",
            &[
                ("Write mask", 0xff),
                ("Read mask", 0xff),
                ("Depth pass", 2),
                ("Depth fail", 0),
                ("Stencil fail", 0),
                ("Compare", 7),
            ],
        ),
        face,
        pack("Depth bias/Scissor", &[("Scissor", 0)]),
        pack("Viewport control", &[]),
        pack(
            "Viewport",
            &[
                ("Translate X", f(w / 2.0)),
                ("Scale X", f(w / 2.0)),
                ("Translate Y", f(w / 2.0)),
                ("Scale Y", f(w / 2.0)),
                ("Translate Z", f(0.5)),
                ("Scale Z", f(0.5)),
            ],
        ),
        pack("Cull", &[("Front face CCW", 0), ("Flat shading vertex", 3)]),
        pack("Fragment Shader Word 0", &[("Uniform register count", 64)]),
        pack("Fragment Shader Word 1", &[("Pipeline", rel(FS_WORDS))]),
        pack("Fragment Shader Word 2", &[]),
        pack("Fragment Shader Word 3", &[]),
    ]
    .concat();
    let records = RECORDS + 0x200;
    write(records, &record);
    let mut s = Stream::new();
    s.barrier(false)
        .vertex_shader(rel(VS_WORDS), 5)
        .ppp((records, record.len() as u64 / 4))
        .draw(6, 6, 0)
        .terminate();
    write(STREAM, &s.words);
    scene
}

/// GZ26b2d on the host (F3 of `GZ26b2c-REPORT.md`): a multisampled render
/// pass with a depth and a stencil buffer, of 2 and of 4 samples (lavapipe
/// has 4, and 2 is skipped there by name). Each buffer is a host image of
/// its samples, uploaded from guest RAM and read back sample by sample
/// through a one-sample image of its packed form: the upload writes each
/// sample's depth from a shader and its stencil through the shader's
/// stencil reference. The draw over the left half writes the depth 0.5
/// and the stencil reference into every sample there, and every sample on
/// the right keeps its own value of the pattern, exactly, with no byte of
/// either buffer's span past its values changed.
#[test]
fn a_multisampled_depth_and_stencil_buffer_is_loaded_drawn_and_stored_sample_by_sample() {
    for samples in [2u32, 4] {
        let scene = ms_zs_scene(samples);
        let before: Vec<Vec<u8>> = [false, true]
            .iter()
            .map(|&st| {
                let image = ms_zs_image(st, samples);
                read(&scene, image.address, image.span())
            })
            .collect();
        let Some(notes) = run_ms(&scene, samples) else {
            continue;
        };
        assert!(notes.is_empty(), "x{samples}: {notes:?}");
        let mut wrong = Vec::new();
        let mut drawn = 0;
        for (stencil, before) in [false, true].into_iter().zip(&before) {
            let image = ms_zs_image(stencil, samples);
            let span = read(&scene, image.address, image.span());
            let mut values = vec![0u8; image.packed_size()];
            image.load(&span, &mut values);
            let bytes = if stencil { 1 } else { 4 };
            for y in 0..MS_ZS_SIDE {
                for x in 0..MS_ZS_SIDE {
                    for s in 0..samples {
                        let at = (((y * MS_ZS_SIDE + x) * samples + s) * bytes) as usize;
                        let inside = x < MS_ZS_SIDE / 2;
                        drawn += usize::from(inside);
                        let (got, want) = if stencil {
                            let want = if inside {
                                MS_ZS_REFERENCE
                            } else {
                                ms_zs_stencil(x, y, s)
                            };
                            (format!("{}", values[at]), format!("{want}"))
                        } else {
                            let got = f32::from_le_bytes(values[at..at + 4].try_into().unwrap());
                            let want = if inside { 0.5 } else { ms_zs_depth(x, y, s) };
                            (format!("{got}"), format!("{want}"))
                        };
                        if got != want && wrong.len() < 12 {
                            wrong.push(format!(
                                "x{samples} {}: ({x}, {y}) sample {s}: {got}, not {want}",
                                if stencil { "stencil" } else { "depth" }
                            ));
                        }
                    }
                }
            }
            // The span is the values and nothing else to change: storing
            // the values read into the span read before gives the span.
            let mut kept = before.clone();
            image.store(&values, &mut kept);
            assert_eq!(kept, span, "x{samples}: a byte past the values changed");
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(drawn, (MS_ZS_SIDE * MS_ZS_SIDE * samples) as usize);
    }
}

/// GZ31e: a fragment shader that writes the stencil reference (the 4
/// `attachment_feedback_loop_layout` cases of GZ31, which GZ9b refused).
/// The scene of [`ms_zs_scene`] of one sample, its fragment shader Mesa's
/// `zs_emit` of the stencil from the uniform `u5l` (the program `stencil`
/// of `vmlab-hv-agx/tests/corpus/vary.jsonl`) ahead of the uniform colour.
/// The stencil test replaces with the reference, so every pixel of the
/// left half takes the value the shader writes and not the draw's
/// [`MS_ZS_REFERENCE`], and every pixel on the right keeps its own.
#[test]
fn a_fragment_shader_that_writes_the_stencil_reference_replaces_with_its_value() {
    const WRITTEN: u8 = 0xc3;
    let scene = ms_zs_scene(1);
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    // mov r0l, u5l; pixwait 1, 0; zs_emit 255, r0l (Mesa's, as above).
    let mut code = vec![
        0x7e, 0x00, 0x0a, 0x09, 0x80, 0x00, 0x48, 0x01, 0x00, 0x00, 0x41, 0x7f, 0x00, 0x43,
    ];
    let (colour, p) = tri_program("uniform");
    code.extend_from_slice(&colour);
    write(FS_CODE, &code);
    let reference = FS_UNIFORMS + 0x80;
    write(reference, &u32::from(WRITTEN).to_le_bytes());
    let start = p["colour"].as_u64().unwrap() as u32;
    write(
        FS_WORDS,
        &program_words(
            &[
                target::encode_uniform_word(start, 8, FS_UNIFORMS),
                target::encode_uniform_word(10, 2, reference),
            ],
            FS_CODE,
            0,
            None,
        ),
    );
    let Some(notes) = run_ms(&scene, 1) else {
        return;
    };
    if notes
        .iter()
        .any(|n| n.contains("needs VK_EXT_shader_stencil_export"))
    {
        println!("SKIP: {notes:?}");
        return;
    }
    assert!(notes.is_empty(), "{notes:?}");
    let image = ms_zs_image(true, 1);
    let span = read(&scene, image.address, image.span());
    let mut values = vec![0u8; image.packed_size()];
    image.load(&span, &mut values);
    let mut wrong = Vec::new();
    for y in 0..MS_ZS_SIDE {
        for x in 0..MS_ZS_SIDE {
            let got = values[(y * MS_ZS_SIDE + x) as usize];
            let want = if x < MS_ZS_SIDE / 2 {
                WRITTEN
            } else {
                ms_zs_stencil(x, y, 0)
            };
            if got != want && wrong.len() < 12 {
                wrong.push(format!("({x}, {y}): {got:#x}, not {want:#x}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// GZ26b2d: the depth and stencil buffer of a multisampled render pass is
/// laid out as a multisampled render target is, a pixel's samples side by
/// side, its metadata in samples; and its host buffer holds every sample.
#[test]
fn a_multisampled_depth_and_stencil_plan_lays_out_every_sample() {
    use super::draw::ZsPlan;
    use super::zs::{Buffers, DepthFormat};
    for samples in [1u32, 2, 4] {
        let z = ZsPlan {
            depth: true,
            stencil: true,
            buffers: Buffers {
                depth_format: DepthFormat::Float32,
                depth: None,
                stencil: None,
                clear_depth: 1.0,
                clear_stencil: 0,
            },
            width: 64,
            height: 32,
            samples,
            layers: 1,
        };
        let depth = z.image(false, MS_DEPTH);
        assert_eq!(depth.packed_size(), (64 * 32 * 4 * samples) as usize);
        assert_eq!(
            z.image(true, MS_STENCIL).packed_size(),
            (64 * 32 * samples) as usize
        );
        let (sx, sy) = match samples {
            4 => (2, 2),
            2 => (1, 2),
            _ => (1, 1),
        };
        let tree = z.meta_tree(false).unwrap();
        assert_eq!((tree.shape.width, tree.shape.height), (64 * sx, 32 * sy));
    }
}

// GZ32q: a layered render with a depth and a stencil buffer.

/// The layers of [`layered_zs_scene`], and the bytes from one layer of a
/// buffer to the next: two pages, so that the depth and the stencil
/// buffer of [`ms_zs_scene`] take turns over the four pages from
/// [`MS_DEPTH`].
const ZS_LAYERS: u32 = 2;
const ZS_LAYER_STRIDE: u64 = 2 * uat::PAGE;
/// The background's depth and stencil of [`layered_zs_scene`]'s clear.
const ZS_CLEAR_DEPTH: f32 = 0.75;
const ZS_CLEAR_STENCIL: u8 = 0x33;

/// The depth of pixel (`x`, `y`) of layer `z` before the draw: exact in a
/// float, inside [0, 1], and no two layers alike.
fn layered_zs_depth(x: u32, y: u32, z: u32) -> f32 {
    ms_zs_depth(x, y, 0) / 2.0 + z as f32 * 0.25
}

/// The stencil of pixel (`x`, `y`) of layer `z` before the draw: no two
/// layers alike, and never the draw's reference.
fn layered_zs_stencil(x: u32, y: u32, z: u32) -> u8 {
    let v = ms_zs_stencil(x, y, 0) ^ (0x40 * z as u8);
    if v == MS_ZS_REFERENCE { v ^ 1 } else { v }
}

/// Layer `z` of the depth (`stencil` false) or the stencil buffer of
/// [`layered_zs_scene`].
fn layered_zs_image(stencil: bool, z: u32) -> Target {
    let mut image = ms_zs_image(stencil, 1);
    image.address += ZS_LAYER_STRIDE * u64::from(z);
    image
}

/// The scene of [`ms_zs_scene`] of one sample made a render of
/// [`ZS_LAYERS`] layers (`TA_RENDER_TARGET_MAX`, GZ26b2b): each buffer's
/// layers [`ZS_LAYER_STRIDE`] apart, as Mesa's stride word names them.
/// With `load` each layer of both buffers is loaded from a pattern of its
/// own; without it the job only stores them, so every layer starts as the
/// background's [`ZS_CLEAR_DEPTH`] and [`ZS_CLEAR_STENCIL`]. The draw, whose
/// vertex shader writes no layer, is of layer 0.
fn layered_zs_scene(load: bool) -> Scene {
    use super::vdm_tests::pack;
    let scene = ms_zs_scene(1);
    for z in 0..ZS_LAYERS {
        for stencil in [false, true] {
            let image = layered_zs_image(stencil, z);
            let mut packed = Vec::with_capacity(image.packed_size());
            for y in 0..MS_ZS_SIDE {
                for x in 0..MS_ZS_SIDE {
                    if stencil {
                        packed.push(layered_zs_stencil(x, y, z));
                    } else {
                        packed.extend(layered_zs_depth(x, y, z).to_le_bytes());
                    }
                }
            }
            let mut span = vec![0xeeu8; image.span()];
            image.store(&packed, &mut span);
            write_pages(&scene, image.address, &span);
        }
    }
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    let stride = (((ZS_LAYER_STRIDE / uat::PAGE) - 1) << 14) | 1;
    for at in [
        layout::fragment::Z_LOAD_STRIDE,
        layout::fragment::Z_LOAD_STRIDE + 8,
        layout::fragment::S_LOAD_STRIDE,
        layout::fragment::S_LOAD_STRIDE + 8,
    ] {
        scene.kwrite64(params + at, stride);
    }
    if !load {
        let zls = pack("ZLS Control", &[("Z Store", 1), ("S Store", 1)]);
        scene.kwrite64(
            params + layout::fragment::ZLS_CTRL,
            u64::from_le_bytes(zls.try_into().unwrap()),
        );
        scene.kwrite32(
            params + 0x348 + layout::fragment::BG_DEPTH,
            ZS_CLEAR_DEPTH.to_bits(),
        );
        scene.kwrite32(
            params + 0x348 + layout::fragment::BG_VALS,
            u32::from(ZS_CLEAR_STENCIL),
        );
    }
    scene.kwrite32(
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::TA_RENDER_TARGET_MAX,
        0xe000 | (ZS_LAYERS - 1),
    );
    scene
}

/// GZ32q (B3 of GZ32n, Q4 of GZ32o, F3 of GZ26b2b): a render of two
/// layers with a depth and a stencil buffer, which the renderer refused
/// by name before. The host attachment has a layer for each layer of the
/// render, each uploaded from and read back into its own buffer in guest
/// memory, the stride word's bytes apart. Loaded, each layer keeps its
/// own pattern but where the draw wrote layer 0 (the left half, the depth
/// 0.5 and the stencil reference); cleared, every layer of both buffers is
/// the background's value but there. No byte past the values changes.
#[test]
fn a_layered_render_with_a_depth_and_a_stencil_buffer_keeps_each_layer_apart() {
    for load in [true, false] {
        let scene = layered_zs_scene(load);
        let before: Vec<Vec<u8>> = (0..ZS_LAYERS)
            .flat_map(|z| [false, true].map(|st| (st, z)))
            .map(|(st, z)| {
                let image = layered_zs_image(st, z);
                read(&scene, image.address, image.span())
            })
            .collect();
        let Some(notes) = run_ms(&scene, 1) else {
            return;
        };
        assert!(notes.is_empty(), "load {load}: {notes:?}");
        let mut wrong = Vec::new();
        let layers = (0..ZS_LAYERS).flat_map(|z| [false, true].map(|st| (st, z)));
        for ((stencil, z), before) in layers.zip(&before) {
            let image = layered_zs_image(stencil, z);
            let span = read(&scene, image.address, image.span());
            let mut values = vec![0u8; image.packed_size()];
            image.load(&span, &mut values);
            for y in 0..MS_ZS_SIDE {
                for x in 0..MS_ZS_SIDE {
                    let drawn = z == 0 && x < MS_ZS_SIDE / 2;
                    let at = (y * MS_ZS_SIDE + x) as usize;
                    let (got, want) = if stencil {
                        let want = match (drawn, load) {
                            (true, _) => MS_ZS_REFERENCE,
                            (false, true) => layered_zs_stencil(x, y, z),
                            (false, false) => ZS_CLEAR_STENCIL,
                        };
                        (format!("{}", values[at]), format!("{want}"))
                    } else {
                        let got =
                            f32::from_le_bytes(values[4 * at..4 * at + 4].try_into().unwrap());
                        let want = match (drawn, load) {
                            (true, _) => 0.5,
                            (false, true) => layered_zs_depth(x, y, z),
                            (false, false) => ZS_CLEAR_DEPTH,
                        };
                        (format!("{got}"), format!("{want}"))
                    };
                    if got != want && wrong.len() < 12 {
                        wrong.push(format!(
                            "load {load}, layer {z} {}: ({x}, {y}): {got}, not {want}",
                            if stencil { "stencil" } else { "depth" }
                        ));
                    }
                }
            }
            let mut kept = before.clone();
            image.store(&values, &mut kept);
            assert_eq!(
                kept, span,
                "load {load}, layer {z}: a byte past the values changed"
            );
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

/// GZ32q: what a layered depth or stencil buffer refuses by name: layers
/// of several samples, layers closer than a layer's values, and layers of
/// a compressed buffer whose metadata is closer than a layer's metadata.
/// One layer takes any stride.
#[test]
fn a_layered_depth_buffer_of_samples_or_overlapping_layers_is_refused_by_name() {
    use super::draw::ZsPlan;
    use super::zs::{Buffer, Buffers, DepthFormat, Tiling};
    let buffer = Buffer {
        load: Some(MS_DEPTH),
        store: Some(MS_DEPTH),
        load_tiling: Tiling::Gpu,
        store_tiling: Tiling::Gpu,
        compressed: false,
        meta_load: None,
        meta_store: None,
        layer_stride: ZS_LAYER_STRIDE,
        meta_layer_stride: 0,
    };
    let plan = |samples: u32, depth: Buffer| ZsPlan {
        depth: true,
        stencil: false,
        buffers: Buffers {
            depth_format: DepthFormat::Float32,
            depth: Some(depth),
            stencil: None,
            clear_depth: 1.0,
            clear_stencil: 0,
        },
        width: 256,
        height: 256,
        samples,
        layers: 1,
    };
    let buffer = Buffer {
        layer_stride: 1 << 18,
        ..buffer
    };
    assert_eq!(plan(1, buffer).of_layers(3).unwrap().layers, 3);
    assert_eq!(plan(4, buffer).of_layers(1).unwrap().layers, 1);
    let close = Buffer {
        layer_stride: 0,
        ..buffer
    };
    assert_eq!(plan(1, close).of_layers(1).unwrap().layers, 1);
    let compressed = Buffer {
        compressed: true,
        meta_load: Some(MS_STENCIL),
        meta_store: Some(MS_STENCIL),
        meta_layer_stride: 0x80,
        layer_stride: 1 << 20,
        ..buffer
    };
    for (samples, depth, want) in [
        (
            4,
            buffer,
            "a render of 3 layers with a depth or stencil buffer of 4 samples",
        ),
        (1, close, "a depth buffer of 3 layers 0x0 bytes apart"),
        (
            1,
            compressed,
            "a compressed depth buffer of 3 layers whose metadata is 0x80 bytes apart",
        ),
    ] {
        let e = plan(samples, depth).of_layers(3).unwrap_err();
        assert!(e.contains(want), "{e}");
    }
}

// GZ26b2e: Mesa's decompress kernel over a multisampled image.

/// The VAs of the decompress test: the image the kernel reads (its texture
/// descriptor's), the image it writes (its PBE descriptor's), the metadata
/// buffer, and the page of the descriptor table and the uniforms; all on
/// one table of the last level, backed from [`DEC_BACKING`] on.
const DEC_VA: u64 = 0x20_0000_0000;
const DEC_SRC: u64 = DEC_VA;
const DEC_DST: u64 = DEC_VA + 0x10_0000;
const DEC_META: u64 = DEC_VA + 0x20_0000;
const DEC_TABLE: u64 = DEC_VA + 0x20_4000;
const DEC_PAGES: u64 = 0x20_8000 / uat::PAGE;
const DEC_L1: u64 = fuzzing::RAM + 0x1f0_0000;
const DEC_L0: u64 = DEC_L1 + uat::PAGE;
const DEC_BACKING: u64 = fuzzing::RAM + 0x200_0000;

fn dec_phys(va: u64) -> u64 {
    DEC_BACKING + (va - DEC_VA)
}

/// Component `c` of sample `s` of pixel (`x`, `y`) of the image the kernel
/// reads (`src`) or of the one it writes before it runs: normal floats,
/// no two alike.
fn dec_value(src: bool, x: u32, y: u32, s: u32, c: u32) -> f32 {
    let v = 1.0 + x as f32 * 1000.0 + y as f32 * 8.0 + s as f32 + c as f32 * 0.125;
    if src { v } else { -v - 0.5 }
}

/// GZ26b2e on a device: `libagx_decompress` of Mesa's Vulkan driver
/// (mesa-26.3.1, fec8830e), as the seam of `gs3-vk samples32` ran it on a
/// 4-sample RGBA32F attachment of 100 by 70 (`vmlab-hv-agx/tests/corpus/
/// vk_decompress_ms.jsonl`, cut by `measure/gz26b2e/cut.py`), with its
/// texture descriptor (`2d_ms_array`, compressed) and the PBE descriptor of
/// the linear buffer form (GZ16e) moved onto two images of their own. For
/// each 16 by 16 tile of samples whose metadata is not the uncompressed
/// word, the kernel loads each sample by address (`smpi ... rw`, the
/// sample in the low half of the coordinate's third word) and stores it at
/// the index the PBE's sideband gives, then marks the tile uncompressed.
/// The reference is the CPU's, by `Miptree::sample_offset`: every sample of
/// each marked tile's pixels is the read image's, every other byte of the
/// written image keeps its value, the marked tiles' metadata is the
/// uncompressed word and the rest of the metadata and the read image do
/// not change. Run with guest RAM imported and through GD4's copies.
#[test]
fn mesas_decompress_kernel_moves_every_sample_of_a_marked_tile_by_address() {
    use super::cdm_tests::Stream;
    use super::cmdbuf::set_bits;
    use super::image_atomic_tests::corpus;
    use super::miptree::{Miptree, uncompressed_tile_word};
    use super::texture::decode_texture;
    let entry = corpus("vk_decompress_ms.jsonl")
        .into_iter()
        .find(|p| p["name"] == "decompress_ms4_rgba32f")
        .expect("the corpus of mesa-26.3.1");
    let hex = |s: &str| -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let code = hex(entry["code"].as_str().unwrap());
    let main = entry["main_offset"].as_u64().unwrap();
    let mut tex = hex(entry["slots"]["0"].as_str().unwrap());
    let mut pbe = hex(entry["slots"]["1"].as_str().unwrap());
    let mut uniforms = hex(entry["uniforms"].as_str().unwrap());
    // The seam's descriptors, each image moved: the texture's body and
    // its metadata, and the PBE's buffer.
    set_bits(&mut tex, 66, 36, DEC_SRC >> 4);
    set_bits(&mut tex, 128, 64, DEC_META >> 4);
    set_bits(&mut pbe, 64, 36, DEC_DST >> 4);
    let t = decode_texture(&tex).unwrap();
    assert_eq!(
        (
            t.shape.width,
            t.shape.height,
            t.shape.samples,
            t.shape.compressed
        ),
        (100, 70, 4, true)
    );
    let tree = Miptree::new(t.shape).unwrap();
    assert!(tree.size <= 0x10_0000);
    // The uniforms: the descriptor table at du0, the metadata at du2, the
    // uncompressed word at u4 and u5, the metadata's layer stride and its
    // width and height in tiles at u6 and u7.
    uniforms[0..8].copy_from_slice(&DEC_TABLE.to_le_bytes());
    uniforms[8..16].copy_from_slice(&DEC_META.to_le_bytes());
    let word = uncompressed_tile_word(16).unwrap();
    assert_eq!(uniforms[16..24], word.to_le_bytes());
    let (wt, ht) = (
        u32::from(u16::from_le_bytes([uniforms[28], uniforms[29]])),
        u32::from(u16::from_le_bytes([uniforms[30], uniforms[31]])),
    );
    assert_eq!((wt, ht), (13, 9), "tiles of 16 by 16 samples");
    // The tiles the kernel moves: inside the image, so that no sample it
    // loads is past it.
    let marked = [(0u32, 0u32), (3, 2), (11, 7), (6, 0), (0, 5)];
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        let scene = Scene::with_memory(memfd_memory());
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        if open(&mut renderer).is_none() {
            return;
        }
        let index = |va: u64, level: u32| (va >> (14 + 11 * level)) & 0x7ff;
        let entry_at =
            |at: u64, value: u64| scene.memory.write_obj(value, GuestAddress(at)).unwrap();
        entry_at(fuzzing::USER_L2 + index(DEC_VA, 2) * 8, DEC_L1 | 3);
        entry_at(DEC_L1 + index(DEC_VA, 1) * 8, DEC_L0 | 3);
        for page in 0..DEC_PAGES {
            let va = DEC_VA + page * uat::PAGE;
            entry_at(DEC_L0 + index(va, 0) * 8, dec_phys(va) | 3 | (1 << 10));
        }
        let put = |va: u64, bytes: &[u8]| {
            scene
                .memory
                .write_slice(bytes, GuestAddress(dec_phys(va)))
                .unwrap()
        };
        let get = |va: u64, n: u64| {
            let mut b = vec![0u8; n as usize];
            scene
                .memory
                .read_slice(&mut b, GuestAddress(dec_phys(va)))
                .unwrap();
            b
        };
        // The two images, and the metadata with every tile uncompressed
        // but the marked ones.
        for (va, src) in [(DEC_SRC, true), (DEC_DST, false)] {
            let mut body = vec![0u8; tree.size as usize];
            for y in 0..70 {
                for x in 0..100 {
                    for s in 0..4 {
                        let at = tree.sample_offset(0, 0, x, y, s) as usize;
                        for c in 0..4 {
                            let v = dec_value(src, x, y, s, c).to_le_bytes();
                            body[at + 4 * c as usize..at + 4 * c as usize + 4].copy_from_slice(&v);
                        }
                    }
                }
            }
            put(va, &body);
        }
        let meta_size = tree.metadata.as_ref().unwrap().size;
        let mut meta = vec![0u8; meta_size as usize];
        tree.mark_uncompressed(&mut meta);
        for &(x, y) in &marked {
            let at = tree.metadata_offset(0, 0, x, y).unwrap() as usize;
            meta[at..at + 8].copy_from_slice(&0x1234_5678_0000_0000u64.to_le_bytes());
        }
        put(DEC_META, &meta);
        put(DEC_TABLE, &[tex.clone(), pbe.clone()].concat());
        let uniform_va = DEC_TABLE + 0x100;
        put(uniform_va, &uniforms);
        let src_before = get(DEC_SRC, tree.size);
        let dst_before = get(DEC_DST, 0xc_0000);
        // The kernel: its word list with the uniforms and its preamble.
        let code_va = CS_USC + 0x40;
        let mut list = vec![target::usc::SHADER, 0];
        list.extend_from_slice(&((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&target::encode_uniform_word(0, 28, uniform_va));
        list.extend_from_slice(&[target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend_from_slice(&[target::usc::PRESHADER, 0, 0, 0]);
        list.extend_from_slice(&((code_va - fuzzing::UVA) as u32).to_le_bytes());
        for (va, bytes) in [(CS_USC, &list), (code_va, &code)] {
            scene
                .memory
                .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
                .unwrap();
        }
        // A work group of 32 for each tile, as the driver launches it.
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([wt * 32, ht, 1], [32, 1, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(a, CS_USC - fuzzing::UVA)]);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|e| panic!("{mode:?}: {e}"));

        // The reference.
        let mut want = dst_before.clone();
        for &(tx, ty) in &marked {
            for y in ty * 8..ty * 8 + 8 {
                for x in tx * 8..tx * 8 + 8 {
                    for s in 0..4 {
                        let at = tree.sample_offset(0, 0, x, y, s) as usize;
                        want[at..at + 16].copy_from_slice(&src_before[at..at + 16]);
                    }
                }
            }
        }
        let got = get(DEC_DST, 0xc_0000);
        let wrong: Vec<usize> = (0..got.len())
            .step_by(4)
            .filter(|&i| got[i..i + 4] != want[i..i + 4])
            .take(8)
            .collect();
        assert!(
            wrong.is_empty(),
            "{mode:?}: words of the written image at {wrong:x?}: {:x?}, not {:x?}",
            wrong
                .iter()
                .map(|&i| u32::from_le_bytes(got[i..i + 4].try_into().unwrap()))
                .collect::<Vec<_>>(),
            wrong
                .iter()
                .map(|&i| u32::from_le_bytes(want[i..i + 4].try_into().unwrap()))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            get(DEC_SRC, tree.size),
            src_before,
            "{mode:?}: the read image"
        );
        let mut meta_want = vec![0u8; meta_size as usize];
        tree.mark_uncompressed(&mut meta_want);
        assert_eq!(
            get(DEC_META, meta_size),
            meta_want,
            "{mode:?}: the metadata"
        );
        // Every sample of the marked tiles changed sign.
        let moved = got
            .chunks(16)
            .zip(dst_before.chunks(16))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(moved, marked.len() * 64 * 4, "{mode:?}: samples moved");
        eprintln!("{mode:?}: {moved} samples of {} tiles moved", marked.len());
    }
}

// ---------------------------------------------------------------------
// GZ30a: a captured buffer drawn again in the job that captured it.

/// Where the capture scene keeps the buffer that its first draw's vertex
/// shader writes, and the second draw's vertex shader program.
const CAPTURED: u64 = USC_PAGE + 0x2400;
const REPLAY_WORDS: u64 = USC_PAGE + 0x2500;
const REPLAY_CODE: u64 = USC_PAGE + 0x2600;
const REPLAY_UNIFORMS: u64 = USC_PAGE + 0x2700;
/// The half of the capture shader's uniforms where the captured buffer's
/// address is, past those of the triangle corpus's vertex shader.
const CAPTURE_HALF: usize = 20;

/// `store r8_r9, du10, r0, lsl 1, i32, xy, a`: the `load` of `pos2` as a
/// store, its base the uniform pair at half [`CAPTURE_HALF`].
const CAPTURE_STORE: [u8; 8] = [0x45, 0x41, 0x04, 0x0e, 0x10, 0xc4, 0x32, 0x00];

/// The scene of GZ20's F1 in small: the clear of the RGBA8 linear target,
/// then in one vertex job two draws of three vertices from vertex 0. The
/// first draws `triangle` in `first` with a vertex shader that also stores
/// each vertex's position at [`CAPTURED`] (Mesa's `pos2` with
/// [`CAPTURE_STORE`] after its load), as the rasterization shader of
/// Mesa's GL driver writes the transform feedback. The second draws in
/// `second` with `pos2` reading its vertices from [`CAPTURED`], which
/// holds zeros before the job: drawn from what the first draw stored it
/// covers the first, drawn from what was there before it is a point and
/// covers nothing. GZ33h: `discard` sets the `Cull` word's `Rasterizer
/// discard` of each draw, and gives a draw that discards a viewport of
/// zeros; `positionless` makes the first draw's program the load and the
/// store alone, which writes no position.
fn capture_scene(
    triangle: [[f32; 2]; 3],
    first: [f32; 4],
    second: [f32; 4],
    discard: [bool; 2],
    positionless: bool,
) -> Scene {
    capture_scene_of(&triangle, first, second, discard, positionless, None, false)
}

/// Where [`capture_scene_of`] keeps the indices of a first draw of a strip.
const STRIP_INDICES: u64 = USC_PAGE + 0x2e00;

/// [`capture_scene`] of the vertices `vertices`, the first three of which
/// the second draw replays. GZ33m: with `strip`, a primitive and its 32-bit
/// indices with the all-ones restart, the first draw is that indexed draw,
/// as the rasterization shader of Mesa's geometry shader is drawn
/// (`poly_nir_lower_gs.c`), and its scissor is entry 1 of the job's
/// scissor array, which is empty, as Mesa's Vulkan driver gives a draw in a
/// render pass with no attachment (`hk_flush_vp_state`). G2055: with
/// `by_vertex`, a draw that discards says so in the vertex state word alone
/// and names no viewport.
fn capture_scene_of(
    vertices: &[[f32; 2]],
    first: [f32; 4],
    second: [f32; 4],
    discard: [bool; 2],
    positionless: bool,
    strip: Option<(u64, &[u32])>,
    by_vertex: bool,
) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let scene = guest_scene(PBE0, "r8g8b8a8_unorm", "clear");
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(more_phys(va)))
            .unwrap();
    };
    let rel = |va: u64| va - fuzzing::UVA;
    let (pos2, p) = tri_program("pos2");
    assert_eq!(
        &pos2[8..16],
        &[0x05, 0x41, 0x00, 0x0e, 0x00, 0xc4, 0x32, 0x00]
    );
    // The load and its wait, the store, then the rest of `pos2`; GZ33h:
    // with `positionless`, the `stop` at 0x38 and its padding instead, a
    // program that writes no output at all.
    let mut capture = pos2[..0x12].to_vec();
    capture.extend(CAPTURE_STORE);
    if positionless {
        assert_eq!(&pos2[0x38..0x3a], &[0x88, 0x00]);
        if by_vertex {
            // `no_var`, the mark of a vertex shader with no outputs.
            capture.extend([0x51, 0x00, 0x00, 0x80]);
        }
        capture.extend(&pos2[0x38..]);
    } else {
        capture.extend(&pos2[0x12..]);
    }
    let vertex = |code_at: u64, code: &[u8], uniforms: u64, words: u64, vbo: u64, last: u32| {
        write(code_at, code);
        let mut halves = [0u16; 32];
        let mut put32 = |half: usize, v: u32| {
            halves[half] = v as u16;
            halves[half + 1] = (v >> 16) as u16;
        };
        let base = p["vbo_base"].as_u64().unwrap() as usize;
        put32(base, vbo as u32);
        put32(base + 2, (vbo >> 32) as u32);
        put32(base + 4, last);
        put32(p["clip_z"].as_u64().unwrap() as usize, 0.0f32.to_bits());
        put32(p["point_size"].as_u64().unwrap() as usize, 1.0f32.to_bits());
        put32(CAPTURE_HALF, CAPTURED as u32);
        put32(CAPTURE_HALF + 2, (CAPTURED >> 32) as u32);
        let bytes: Vec<u8> = halves.iter().flat_map(|h| h.to_le_bytes()).collect();
        write(uniforms, &bytes);
        write(
            words,
            &program_words(
                &[target::encode_uniform_word(0, 32, uniforms)],
                code_at,
                0,
                None,
            ),
        );
    };
    // The last vertex each draw's loads reach: the replay reads three.
    let last = vertices.len() as u32 - 1;
    vertex(VS_CODE, &capture, VS_UNIFORMS, VS_WORDS, VERTICES, last);
    vertex(
        REPLAY_CODE,
        &pos2,
        REPLAY_UNIFORMS,
        REPLAY_WORDS,
        CAPTURED,
        2,
    );
    let floats: Vec<u8> = vertices
        .iter()
        .flatten()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    write(VERTICES, &floats);
    write(CAPTURED, &vec![0u8; 8 * vertices.len().max(3)]);
    let (code, fp) = tri_program("uniform");
    write(FS_CODE, &code);
    let start = fp["colour"].as_u64().unwrap() as u32;
    write(
        SCISSORS,
        &pack(
            "Scissor",
            &[
                ("Max X", WIDTH.into()),
                ("Max Y", HEIGHT.into()),
                ("Max Z", 1.0f32.to_bits().into()),
            ],
        ),
    );
    // GZ33m: entry 1, empty.
    let entry = pack("Scissor", &[]).len() as u64;
    write(
        SCISSORS + entry,
        &pack("Scissor", &[("Max Z", 1.0f32.to_bits().into())]),
    );
    if let Some((_, indices)) = strip {
        let bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        write(STRIP_INDICES, &bytes);
    }
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::SCISSOR_BASE, SCISSORS);
    let f = |v: f32| u64::from(v.to_bits());
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    let mut s = Stream::new();
    s.barrier(false);
    let mut records = RECORDS;
    for (n, (vs, colour)) in [(VS_WORDS, first), (REPLAY_WORDS, second)]
        .into_iter()
        .enumerate()
    {
        let uniforms = FS_UNIFORMS + 0x80 * n as u64;
        let bytes: Vec<u8> = colour.iter().flat_map(|c| c.to_le_bytes()).collect();
        write(uniforms, &bytes);
        let words = FS_WORDS + 0x40 * n as u64;
        write(
            words,
            &program_words(
                &[target::encode_uniform_word(start, 8, uniforms)],
                FS_CODE,
                0,
                None,
            ),
        );
        let unnamed = discard[n] && by_vertex;
        let record = [
            header(&[
                ("Fragment control", 1),
                ("Fragment front face", 1),
                ("Fragment back face", 1),
                ("Depth bias/scissor", 1),
                ("Viewport", u64::from(!unnamed)),
                ("Viewport count", 1),
                ("Cull", 1),
                ("Fragment shader", 1),
            ]),
            pack("Fragment control", &[("Scissor enable", 1)]),
            pack(
                "Fragment face",
                &[("Depth function", 7), ("Disable depth write", 1)],
            ),
            pack(
                "Fragment face",
                &[("Depth function", 7), ("Disable depth write", 1)],
            ),
            pack(
                "Depth bias/Scissor",
                &[("Scissor", u64::from(n == 0 && strip.is_some()))],
            ),
            if unnamed {
                Vec::new()
            } else {
                pack("Viewport control", &[])
            },
            // GZ33h: a draw that discards has the viewport of zeros that
            // Mesa's Vulkan driver programs for a pipeline with none.
            if unnamed {
                Vec::new()
            } else if discard[n] {
                pack("Viewport", &[])
            } else {
                pack(
                    "Viewport",
                    &[
                        ("Translate X", f(w / 2.0)),
                        ("Scale X", f(w / 2.0)),
                        ("Translate Y", f(h / 2.0)),
                        ("Scale Y", f(h / 2.0)),
                        ("Translate Z", f(0.5)),
                        ("Scale Z", f(0.5)),
                    ],
                )
            },
            pack(
                "Cull",
                &[
                    ("Front face CCW", 0),
                    ("Flat shading vertex", 3),
                    ("Rasterizer discard", u64::from(discard[n] && !by_vertex)),
                ],
            ),
            pack("Fragment Shader Word 0", &[("Uniform register count", 64)]),
            pack("Fragment Shader Word 1", &[("Pipeline", rel(words))]),
            pack("Fragment Shader Word 2", &[]),
            pack("Fragment Shader Word 3", &[]),
        ]
        .concat();
        write(records, &record);
        s.vertex_shader(rel(vs), 5);
        if unnamed {
            // The word before the 4 bytes of padding, bits 2, 4 and 5.
            let at = s.words.len() - 8;
            s.words[at] |= 0x34;
        }
        s.ppp((records, record.len() as u64 / 4));
        match strip {
            Some((primitive, indices)) if n == 0 => {
                s.push(
                    &[
                        pack("VDM State", &[("Restart index present", 1)]),
                        pack("VDM State Restart Index", &[("Value", u32::MAX.into())]),
                        pack(
                            "Index List",
                            &[
                                ("Index buffer hi", STRIP_INDICES >> 32),
                                ("Primitive", primitive),
                                ("Restart enable", 1),
                                ("Index size", 2),
                                ("Index buffer size present", 1),
                                ("Index buffer present", 1),
                                ("Index count present", 1),
                                ("Instance count present", 1),
                                ("Start present", 1),
                            ],
                        ),
                        pack(
                            "Index List: Buffer lo",
                            &[("Buffer lo", STRIP_INDICES & 0xffff_ffff)],
                        ),
                        pack("Index List: Count", &[("Count", indices.len() as u64)]),
                        pack("Index List: Instances", &[("Count", 1)]),
                        pack("Index List: Start", &[("Start", 0)]),
                        pack(
                            "Index List: Buffer size",
                            &[("Size", 4 * indices.len() as u64)],
                        ),
                    ]
                    .concat(),
                );
            }
            _ => {
                s.draw(6, 3, 0);
            }
        }
        records += (record.len() as u64).next_multiple_of(16);
    }
    s.terminate();
    write(STREAM, &s.words);
    scene.kwrite64(
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::VDM_CTRL_STREAM_BASE,
        STREAM,
    );
    scene
}

/// F1 of `GZ30-REPORT.md` (GZ20's F1): the GL driver captures a quad by
/// transform feedback in a draw's vertex shader and draws the captured
/// buffer again as the vertices of a later draw of the same job. The
/// second draw covers the first in its own colour, so it read what the
/// first stored, and the captured buffer holds the positions after the
/// job; with guest RAM imported and with GD4's fallback. On lavapipe the
/// draws run one after the other with or without a barrier; on a device
/// that overlaps them only the barrier of [`draw::Plan::resumes_before`]
/// gives the order.
#[test]
fn a_buffer_that_a_vertex_shader_captures_is_drawn_again_in_the_same_job() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    let triangle = [[-0.8, -0.8], [0.6, -0.8], [-0.1, 0.8]];
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let inside = [at(-0.1, -0.3), at(-0.5, -0.7), at(0.3, -0.7), at(-0.1, 0.4)];
    let outside = [at(-0.9, 0.9), at(0.9, 0.9), at(0.8, -0.3)];
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        let scene = capture_scene(triangle, RED, GREEN, [false; 2], false);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        let Some(imported) = open(&mut renderer) else {
            return;
        };
        if mode == ImportMode::Copy {
            assert_eq!(imported, [Imported::Copy]);
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{mode:?}: {notes:?}");
        assert_eq!(renderer.timing().unwrap().draws, 2, "{mode:?}");
        let captured: Vec<f32> = read(&scene, CAPTURED, 24)
            .chunks(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        assert_eq!(captured, triangle.concat(), "{mode:?}: the captured buffer");
        for (x, y) in inside {
            let got = pixel_at(&scene, x, y);
            assert!(near(got, GREEN), "{mode:?}: inside at ({x}, {y}): {got:?}");
        }
        for (x, y) in outside {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, COLOUR),
                "{mode:?}: outside at ({x}, {y}): {got:?}"
            );
        }
    }
}

/// GZ33h (C7 of GZ33d): a draw under `Rasterizer discard` still runs its
/// vertex shader when that shader stores, as Mesa's Vulkan driver writes
/// the transform feedback in the vertex shader of a draw that may
/// rasterize nothing. Both draws of the capture scene discard: the
/// captured buffer holds the triangle, no pixel changes, and the second
/// draw, whose vertex shader stores nothing, is not drawn at all. With
/// the first draw alone discarding, the second draws the captured
/// triangle in its colour, and the first's colour is nowhere. A first
/// draw whose program writes no position, as Mesa's rasterization shader
/// of a draw that discards may not, still captures under the discard, and
/// is refused by name when it rasterizes.
#[test]
fn a_draw_under_rasterizer_discard_runs_the_stores_of_its_vertex_shader() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    let triangle = [[-0.8, -0.8], [0.6, -0.8], [-0.1, 0.8]];
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let inside = [at(-0.1, -0.3), at(-0.5, -0.7), at(0.3, -0.7), at(-0.1, 0.4)];
    let cases = [
        ([true, true], false, 1, COLOUR),
        ([true, false], false, 2, GREEN),
        ([true, true], true, 1, COLOUR),
    ];
    for (discard, positionless, draws, colour) in cases {
        let scene = capture_scene(triangle, RED, GREEN, discard, positionless);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{discard:?} {positionless}: {notes:?}");
        assert_eq!(renderer.timing().unwrap().draws, draws, "{discard:?}");
        let captured: Vec<f32> = read(&scene, CAPTURED, 24)
            .chunks(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        assert_eq!(
            captured,
            triangle.concat(),
            "{discard:?}: the captured buffer"
        );
        for (x, y) in inside {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, colour),
                "{discard:?}: inside at ({x}, {y}): {got:?}"
            );
        }
    }
    let scene = capture_scene(triangle, RED, GREEN, [false; 2], true);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job_to(&scene, &mut renderer, false);
    assert!(
        notes.iter().any(|n| n.contains("writes no position")),
        "{notes:?}"
    );
}

/// G2055 (card #3484), mark TR: a draw whose vertex state word has bits 2, 4
/// and 5, and that names no viewport, rasterizes nothing and runs the stores
/// of its vertex shader, as one under the `Cull` word's flag. The second draw
/// of the scene draws what the first captured. So it is with a shader that
/// writes no output and ends with `no_var`.
#[test]
fn a_draw_that_discards_by_its_vertex_state_runs_the_stores_of_its_vertex_shader() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    let triangle = [[-0.8, -0.8], [0.6, -0.8], [-0.1, 0.8]];
    for silent in [false, true] {
        let discard = [true, false];
        let scene = capture_scene_of(&triangle, RED, GREEN, discard, silent, None, true);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{silent}: {notes:?}");
        assert_eq!(renderer.timing().unwrap().draws, 2, "{silent}");
        let captured: Vec<f32> = read(&scene, CAPTURED, 24)
            .chunks(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        assert_eq!(captured, triangle.concat(), "{silent}: the captured buffer");
        let inside = pixel_at(&scene, WIDTH * 45 / 100, HEIGHT * 35 / 100);
        assert!(near(inside, GREEN), "{silent}: {inside:?}");
    }
}

/// G2062 (card #3484), mark TR: a pass with no background program whose draws
/// rasterize nothing leaves each tile empty, so its end-of-tile program does
/// not run: the descriptor of the target, here bytes of nothing, is not read,
/// the target's memory stays, and the vertex shaders store. With a background
/// program or with a draw that rasterizes, the descriptor is refused.
#[test]
fn a_pass_of_empty_tiles_does_not_read_its_target() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    let triangle = [[-0.8, -0.8], [0.6, -0.8], [-0.1, 0.8]];
    for (discard, background, refused) in [
        ([true, true], false, false),
        ([true, true], true, true),
        ([true, false], false, true),
    ] {
        let scene = capture_scene_of(&triangle, RED, RED, discard, false, None, true);
        write(&scene, PBE0, &[0xa0; target::PBE_SIZE as usize]);
        if !background {
            let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
            scene.kwrite32(params + layout::fragment::BG_USC, 0);
        }
        let before = read(&scene, LINEAR, 4096);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job_to(&scene, &mut renderer, !refused);
        if refused {
            let named = notes.iter().any(|n| n.contains("dimension 0"));
            assert!(named, "{discard:?}, {background}: {notes:?}");
            continue;
        }
        assert!(notes.is_empty(), "{notes:?}");
        let captured: Vec<f32> = read(&scene, CAPTURED, 24)
            .chunks(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        assert_eq!(captured, triangle.concat());
        assert_eq!(read(&scene, LINEAR, 4096), before);
    }
}

/// GZ33m (T8 of GZ33h): the transform feedback of a geometry shader that
/// writes strips. Mesa's Vulkan driver draws the rasterization shader of
/// such a shader as an indexed strip with the all-ones restart between
/// the strips, and that shader stores each vertex of each strip to the
/// transform feedback buffer. With a multistream shader whose
/// rasterization stream is not 0 the draw does not discard, and in a
/// render pass with no attachment its every scissor is empty: the
/// hardware still runs its vertex stage. The first draw of the capture
/// scene is such a draw, of a triangle strip of four vertices and one of
/// three, or of a line strip of three and one of four: every vertex is
/// captured, the draw itself colours no pixel, and the second draw, which
/// replays the first three captured vertices, draws them in its colour.
#[test]
fn a_strip_draw_whose_every_scissor_is_empty_runs_the_stores_of_its_vertex_shader() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    const R: u32 = u32::MAX;
    let vertices = [
        [-0.8, -0.8],
        [0.6, -0.8],
        [-0.1, 0.8],
        [0.7, 0.7],
        [-0.9, 0.9],
        [0.9, 0.9],
        [0.0, -0.95],
    ];
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let inside = [at(-0.1, -0.3), at(-0.5, -0.7), at(0.3, -0.7), at(-0.1, 0.4)];
    let outside = [at(0.6, 0.3), at(-0.7, 0.6), at(0.0, 0.85)];
    let strips: [(u64, &[u32]); 2] = [
        (0x9, &[0, 1, 2, 3, R, 4, 5, 6]),
        (0x3, &[0, 1, 2, R, 3, 4, 5, 6]),
    ];
    for (primitive, indices) in strips {
        let scene = capture_scene_of(
            &vertices,
            RED,
            GREEN,
            [false; 2],
            false,
            Some((primitive, indices)),
            false,
        );
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{primitive:#x}: {notes:?}");
        assert_eq!(renderer.timing().unwrap().draws, 2, "{primitive:#x}");
        let captured: Vec<f32> = read(&scene, CAPTURED, 8 * vertices.len())
            .chunks(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        assert_eq!(
            captured,
            vertices.concat(),
            "{primitive:#x}: the captured buffer"
        );
        for (x, y) in inside {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, GREEN),
                "{primitive:#x}: inside at ({x}, {y}): {got:?}"
            );
        }
        for (x, y) in outside {
            let got = pixel_at(&scene, x, y);
            assert!(
                near(got, COLOUR),
                "{primitive:#x}: outside at ({x}, {y}): {got:?}"
            );
        }
    }
}

/// GZ30a: the draws of a job begin a new rendering after a draw whose
/// vertex shader stores, and only there; a fragment shader that stores
/// is split by its primitives instead (GZ26b4).
#[test]
fn a_rendering_ends_after_each_draw_whose_vertex_shader_stores() {
    use super::draw::Plan;
    use super::probe_set_tests::{a_draw, shader};
    let mut storing = shader(true, false);
    storing.stores = true;
    let plan = Plan {
        shaders: vec![shader(true, false), storing, shader(false, false)],
        // A plain draw, the capture, the replay, a fragment shader that
        // stores, then two captures in a row and a last draw.
        draws: vec![
            a_draw(0, 2),
            a_draw(1, 2),
            a_draw(0, 2),
            a_draw(0, 1),
            a_draw(1, 2),
            a_draw(1, 2),
            a_draw(0, 2),
        ],
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    let resumes: Vec<usize> = (0..=plan.draws.len())
        .filter(|&n| plan.resumes_before(n))
        .collect();
    assert_eq!(resumes, vec![2, 5, 6]);
    assert!(plan.stores());
    let plain = Plan {
        shaders: vec![shader(true, false), shader(false, false)],
        draws: vec![a_draw(0, 1), a_draw(0, 1)],
        zs: None,
        occlusion_base: 0,
        places: Vec::new(),
    };
    assert!(!(0..=2).any(|n| plain.resumes_before(n)));
    assert!(!plain.stores());
}

/// GZ31v (S5): a host device bounds image accesses as the AGX does, with
/// `robustImageAccess2` where it has `VK_EXT_robustness2` and the feature,
/// else with `robustImageAccess`, and with neither only where it has
/// neither.
#[test]
fn the_host_device_bounds_image_accesses_with_the_strongest_robustness_it_has() {
    use vulkan::{RobustImages, robust_images};
    assert_eq!(robust_images(true, true, true), RobustImages::Access2);
    assert_eq!(robust_images(true, true, false), RobustImages::Access2);
    // The feature without the extension, or the extension without the
    // feature, is not robustness2.
    assert_eq!(robust_images(false, true, true), RobustImages::Access);
    assert_eq!(robust_images(true, false, true), RobustImages::Access);
    assert_eq!(robust_images(true, false, false), RobustImages::None);
    assert_eq!(robust_images(false, false, false), RobustImages::None);
}

/// GZ32d (N1 of #2130): a translated module keeps `SignedZeroInfNanPreserve`
/// on a host that has `shaderSignedZeroInfNanPreserveFloat32` and goes
/// without it on one that does not, where a module whose result depends
/// on the mode is refused by name.
#[test]
fn a_module_has_the_preserve_mode_only_on_a_host_with_the_feature() {
    use vmlab_hv_agx::spirv::{Module, Type, num, op};
    let module = |nan_check: bool| {
        let mut m = Module::new();
        m.capability(num::CAP_SHADER);
        m.capability(num::CAP_SIGNED_ZERO_INF_NAN_PRESERVE);
        m.extension("SPV_KHR_float_controls");
        let var = m.variable(num::SC_INPUT, &Type::Float);
        let x = m.emit(op::LOAD, &Type::Float, &[var]);
        let two = m.constant_f32(2.0);
        let mut last = m.emit(op::F_MUL, &Type::Float, &[x, two]);
        if nan_check {
            let nan = m.emit(op::IS_NAN, &Type::Bool, &[x]);
            last = m.emit(op::SELECT, &Type::Float, &[nan, two, last]);
        }
        // A result that nothing uses is not in the finished module (card #3687).
        let out = m.variable(num::SC_OUTPUT, &Type::Float);
        m.emit_void(op::STORE, &[out, last]);
        m.finish(
            num::MODEL_GL_COMPUTE,
            &[],
            &[
                vec![num::MODE_LOCAL_SIZE, 1, 1, 1],
                vec![num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE, 32],
            ],
        )
    };
    let has_mode = |words: &[u32]| {
        let mut i = 5;
        let mut found = false;
        while i < words.len() {
            let n = (words[i] >> 16) as usize;
            let w = &words[i..i + n];
            found |= (w[0] & 0xffff) as u16 == op::EXECUTION_MODE
                && w[2] == num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE;
            i += n;
        }
        found
    };
    for nan_check in [false, true] {
        let words = module(nan_check);
        for fused_fma in [false, true] {
            let host = vulkan::host_module(&words, fused_fma, true).unwrap();
            assert!(has_mode(&host));
            assert_eq!(&*host, &words[..]);
        }
    }
    let words = module(false);
    let plain = vulkan::host_module(&words, false, false).unwrap();
    assert!(!has_mode(&plain));
    let why = vulkan::host_module(&module(true), false, false).unwrap_err();
    assert!(why.contains("an OpIsNan"), "{why}");
    assert!(
        why.contains("shaderSignedZeroInfNanPreserveFloat32"),
        "{why}"
    );
}

/// GZ32c (V12): a kernel takes a null descriptor (Mesa's
/// `agx_set_null_texture`) of a multisampled binding: an image of four
/// samples whose view reads 0 in every channel, made on the device with no
/// texel written and no read of guest memory. A multisampled texture that
/// is not a null descriptor is still refused by name, as a kernel's job
/// records no pass to fill it (GZ26b2d).
#[test]
fn a_kernel_takes_a_null_descriptor_of_a_multisampled_texture_and_refuses_another() {
    use super::draw::TextureUse;
    use super::miptree::{Element, Shape, Tiling};
    use super::sampling::{self, ZERO_PAGE};
    use super::texture::{Dimension, Texture, encode_texture};
    use ash::vk;
    use vmlab_hv_agx::translate::{Class, Image};

    let scene = Scene::new();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    // What Mesa writes: one twiddled R8 texel at the zero page, every
    // channel the constant 0, 1D.
    let null = Texture {
        dimension: Dimension::D1,
        channels: 0x00,
        kind: 0,
        swizzle: [5; 4],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: ZERO_PAGE,
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling: Tiling::Twiddled,
            element: Element::pixel(1),
            width: 1,
            height: 1,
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
        },
    };
    let use_of = |t: &Texture, declared: &Image| {
        let tree = t.miptree().unwrap();
        let image = sampling::host_image(t, &tree, declared).unwrap();
        let mut descriptor = [0u8; super::texture::TEXTURE_SIZE];
        descriptor.copy_from_slice(&encode_texture(t));
        TextureUse {
            binding: declared.binding,
            descriptor,
            texture: *t,
            image,
        }
    };
    for class in [Class::Float, Class::Uint, Class::Sint] {
        let declared = Image {
            slot: 0,
            binding: 1,
            class,
            ms: true,
            dim: 1,
            arrayed: false,
            depth: false,
        };
        let shaped = sampling::null_texture(&null, &declared).unwrap();
        let t = use_of(&shaped, &declared);
        assert_eq!(t.image.samples, 4);
        assert_eq!(t.image.components, [vk::ComponentSwizzle::ZERO; 4]);
        renderer
            .kernel_texture(&mut users, fuzzing::VM_SLOT, &t)
            .unwrap_or_else(|e| panic!("{class:?}: {e}"));
        // The same image of four samples, at another address and with its
        // channels, is not a null descriptor.
        let mut other = shaped;
        other.address = 0x15_0000_0000;
        other.swizzle = [0, 1, 2, 3];
        let t = use_of(&other, &declared);
        let err = renderer
            .kernel_texture(&mut users, fuzzing::VM_SLOT, &t)
            .unwrap_err();
        assert_eq!(
            err, "the texture at 0x1500000000: a multisampled texture in a kernel",
            "{class:?}"
        );
    }
}

// ---------------------------------------------------------------------
// GZ32l (design row GZ31t): a render in parts by screen regions.

/// The job of `make`'s scene on a device, its render in parts of at most
/// `parts` pixels each or whole: the bytes of the scene's pages past the
/// USC page, where its targets are, and the parts it ran in. `None` with
/// no device, or one that does not render the scene's samples.
fn rendered_bytes(make: fn() -> Scene, parts: Option<u64>) -> Option<(Vec<u8>, Option<u32>)> {
    let scene = make();
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    open(&mut renderer)?;
    renderer.set_render_part_pixels(parts);
    let (notes, _) = run_kicks(&scene, &mut renderer, None);
    if notes
        .iter()
        .any(|n| n.contains("a render pass of 4 samples, which"))
    {
        println!("SKIP: {notes:?}");
        return None;
    }
    assert!(notes.is_empty(), "{parts:?}: {notes:?}");
    let bytes = read(&scene, LINEAR, ((MORE - 1) * uat::PAGE) as usize);
    Some((bytes, renderer.last_render_parts()))
}

/// GU26 of GZ32l on a device: a render in parts gives the bytes of the
/// whole render, for a quad that a part's edge cuts (the derivatives of
/// the level of detail of [`lod_scene`], one 2-by-2 quad that parts of a
/// run within a row or of whole rows cut in two), a multisampled colour
/// target ([`spill_ms_scene`]), a multisampled depth and stencil target
/// ([`ms_zs_scene`]) and a line 4 pixels wide ([`raster_scene`]). Parts of
/// 37 pixels are runs within a row, parts of one row and of three rows and
/// 11 pixels mix rows and runs.
#[test]
fn a_render_in_parts_gives_the_bytes_of_the_whole_render() {
    use super::texture::Dimension;
    type Named = (&'static str, fn() -> Scene);
    let scenes: [Named; 5] = [
        // G2511: its probe runs in parts too.
        ("a texture by a computed offset", || {
            let scene = pick_scene("pick", 0);
            pick_buffer(&scene, 0);
            scene
        }),
        ("a cut quad of derivatives", || lod_scene(2, 0.0, 0)),
        ("a multisampled colour target", || {
            spill_ms_scene(Dimension::D2, 4, SPILLED_MS_SAMPLE, [0.0, 1.0, 0.0, 1.0])
        }),
        ("a multisampled depth and stencil target", || ms_zs_scene(4)),
        ("a wide line", || raster_scene(false, 1, 63, (0, 0), 0.0)),
    ];
    for (what, make) in scenes {
        let Some((whole, none)) = rendered_bytes(make, None) else {
            continue;
        };
        assert_eq!(none, None, "{what}: the whole render ran in parts");
        for pixels in [37, u64::from(WIDTH), 3 * u64::from(WIDTH) + 11] {
            let (parted, parts) = rendered_bytes(make, Some(pixels)).expect("the device again");
            let parts = parts.expect("a render in parts");
            let differ: Vec<usize> = (0..whole.len())
                .filter(|&i| whole[i] != parted[i])
                .collect();
            eprintln!(
                "GZ32l: {what}, parts of {pixels} pixels: {parts} parts, {} bytes differ",
                differ.len()
            );
            assert!(parts > 1, "{what}: {parts} parts");
            assert!(
                differ.is_empty(),
                "{what}, parts of {pixels} pixels: {} bytes differ, the first at {:#x}: {:#04x} whole, {:#04x} in parts",
                differ.len(),
                LINEAR + differ[0] as u64,
                whole[differ[0]],
                parted[differ[0]]
            );
        }
    }
}

/// [`spill_scene`]'s fragment program after [`LOOP_101`]: a loop of 909
/// steps (512 counted, two of its three chunks), then the store of the draw's colour
/// into the spilled target, by address.
fn looping_spill_scene(draws: &[([[f32; 2]; 3], [f32; 4])]) -> Scene {
    let mut code = LOOP_101.concat();
    code.extend(spill_fs_code());
    spill_scene_with(draws, &code, &spill_pbe())
}

/// GD30 of GZ32l on a device: a fragment loop that stores, past the
/// budget of its render, runs in parts from the start and no part runs
/// twice: the job runs its draws once (no whole render first), in more
/// than one part, and each element of the spilled target holds the
/// colour of the last draw that covers it, red alone, blue alone, blue
/// over red, and elsewhere the bytes guest memory held. Two overlapping
/// triangles of about 2,200 pixels each (3.4 million counted steps) under
/// a pinned budget of 2 million steps: a part is at most 976 pixels, nine
/// rows, once a thread's three chunks are known, about 107,000 steps a
/// row where the two overlap. Under 200,000 steps the parts that grew on
/// the empty rows at the top reach the rows where the two overlap and are
/// refused by the count (GR26), which this budget stays clear of.
#[test]
fn a_storing_fragment_loop_past_its_budget_stores_each_element_once_in_parts() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let left = [[-0.9, -0.9], [0.5, -0.9], [-0.2, 0.9]];
    let right = [[-0.5, -0.9], [0.9, -0.9], [0.2, 0.9]];
    let at = |x: f32, y: f32| {
        (
            ((x + 1.0) / 2.0 * WIDTH as f32) as u32,
            ((y + 1.0) / 2.0 * HEIGHT as f32) as u32,
        )
    };
    let scene = looping_spill_scene(&[(left, RED), (right, BLUE)]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.pin_render_steps(2_000_000);
    let notes = run_job(&scene, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(
        renderer.last_render_runs(),
        Some(1),
        "a storing render ran twice"
    );
    let parts = renderer.last_render_parts().expect("a render in parts");
    eprintln!("GZ32l: the storing loop in {parts} parts");
    assert!(parts > 1, "{parts}");
    // G2120 (card #3561): several parts in a submission where the device can
    // check between them, which stops at the first rows that loop.
    let (submissions, checked) = renderer.last_render_submissions().unwrap();
    eprintln!("G2120: {submissions} submissions before the last, checked: {checked}");
    assert_eq!(submissions + 1 < parts, checked, "{submissions} of {parts}");
    for (x, y) in [at(0.0, -0.5), at(0.0, 0.2), at(-0.1, -0.8)] {
        let got = spilled_at(&scene, x, y);
        assert!(near(got, BLUE), "both at ({x}, {y}): {got:?}");
    }
    for (x, y) in [at(-0.6, -0.7), at(-0.7, -0.85)] {
        let got = spilled_at(&scene, x, y);
        assert!(near(got, RED), "left at ({x}, {y}): {got:?}");
    }
    for (x, y) in [at(0.6, -0.7), at(0.7, -0.85)] {
        let got = spilled_at(&scene, x, y);
        assert!(near(got, BLUE), "right at ({x}, {y}): {got:?}");
    }
    for (x, y) in [at(0.0, 0.95), at(-0.95, 0.5), at(0.95, 0.5)] {
        assert_eq!(spilled_at(&scene, x, y), [0xee; 4], "neither at ({x}, {y})");
    }
    // The same job under the whole budget: in parts from the start too,
    // and the same bytes of the spilled target.
    let whole = looping_spill_scene(&[(left, RED), (right, BLUE)]);
    let mut renderer = VulkanRenderer::new(whole.memory.clone(), node());
    open(&mut renderer).expect("the device opened once");
    let notes = run_job(&whole, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(renderer.last_render_runs(), Some(1));
    let span = (SPILLED_STRIDE * HEIGHT) as usize;
    assert!(
        read(&whole, SPILLED, span) == read(&scene, SPILLED, span),
        "the spilled target differs from the render under the whole budget"
    );
}

/// Two triangles that share the diagonal from the top left to the bottom right
/// of a rectangle, which covers the middle of the target.
const RECTANGLE: [[f32; 2]; 6] = [
    [-0.8, -0.8],
    [0.8, -0.8],
    [0.8, 0.8],
    [-0.8, -0.8],
    [0.8, 0.8],
    [-0.8, 0.8],
];

/// Card #3574 on a device: both triangles of a rectangle are drawn in every
/// part of a render, however the parts share submissions: a storing loop, drawn
/// a primitive at a time, and a loop that writes the tile. Each is one part,
/// then parts of several sizes, each in a submission of its own and many
/// together, with a budget that stops a submission before its last part and
/// without one. The third scene is a rectangle of three corners (G61).
#[test]
fn both_triangles_of_a_rectangle_are_drawn_in_every_part() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let stores = || {
        let code = [LOOP_101.concat(), spill_fs_code()].concat();
        let draws = [
            (RECTANGLE.to_vec(), BLUE, None),
            (RECTANGLE.to_vec(), RED, None),
        ];
        spill_scene_of(&draws, &code, &spill_pbe())
    };
    let looping = |scene: Scene| {
        let looped = [LOOP_101.concat(), tri_program("uniform").0].concat();
        let at = GuestAddress(more_phys(FS_CODE));
        scene.memory.write_slice(&looped, at).unwrap();
        scene
    };
    let area = [0, 0, WIDTH.into(), HEIGHT.into()];
    let tile = || looping(triangle_scene_drawn(&RECTANGLE, false, area, true));
    // One rectangle of three corners, which a geometry shader completes.
    let corners = || {
        let [joint, across, _, _, _, down] = RECTANGLE;
        looping(rectangles_scene(&[joint, across, down], false, 7, 3))
    };
    let run = |make: &dyn Fn() -> Scene, pixels: u64, alone: bool, budget: u64| {
        let scene = make();
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        open(&mut renderer)?;
        renderer.pin_render_steps(budget);
        renderer.set_render_part_pixels(Some(pixels));
        renderer.set_parts_alone(alone);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{pixels} {alone} {budget}: {notes:?}");
        let bytes = read(&scene, LINEAR, ((MORE - 1) * uat::PAGE) as usize);
        let parts = renderer.last_render_parts().unwrap();
        Some((
            bytes,
            parts,
            renderer.last_render_submissions().unwrap().0 + 1,
        ))
    };
    let all = u64::from(WIDTH * HEIGHT);
    let mut wrong = Vec::new();
    let scenes: [(&str, &dyn Fn() -> Scene); 3] =
        [("stores", &stores), ("tile", &tile), ("corners", &corners)];
    for (what, make) in scenes {
        let Some((whole, 1, _)) = run(make, all, true, super::cdm::MAX_RENDER_STEPS) else {
            return;
        };
        for pixels in [64, 100, 700, 1700] {
            for alone in [true, false] {
                for budget in [super::cdm::MAX_RENDER_STEPS, 8_000_000] {
                    let (bytes, parts, submissions) = run(make, pixels, alone, budget).unwrap();
                    let differ = whole.iter().zip(&bytes).filter(|(a, b)| a != b).count();
                    eprintln!(
                        "#3574: {what}, {pixels} pixels, alone {alone}, budget {budget}: {parts} parts, {submissions} submissions, {differ} bytes differ"
                    );
                    if differ != 0 {
                        wrong.push((what, pixels, alone, budget, differ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A rectangle in one colour, then a draw of its lower left half with the
/// shaders of [`blend_scene`], which reads the tile and blends its colour over
/// it. With `stores` the program of the second draw alone also stores by
/// address, as [`SPILL_FS`] does, before it blends.
fn blend_over_a_rectangle(stores: bool) -> Scene {
    use super::vdm_tests::{Stream, header, pack};
    let scene = blend_scene(false);
    let put = |va: u64, bytes: &[u8]| {
        let at = GuestAddress(more_phys(va));
        scene.memory.write_slice(bytes, at).unwrap();
    };
    // Draw A is the rectangle, draw B one of its triangles, at the same depth.
    let below = [RECTANGLE[3], RECTANGLE[4], RECTANGLE[5]];
    let coloured = |t: &[[f32; 2]], colour: [f32; 4]| -> Vec<u8> {
        t.iter()
            .flat_map(|p| p.iter().chain(&colour).flat_map(|v| v.to_le_bytes()))
            .collect()
    };
    let mut vertices = coloured(&RECTANGLE, [1.0, 1.0, 0.0, 1.0]);
    vertices.extend(coloured(&below, [0.0, 0.0, 1.0, 0.5]));
    put(COLOURED, &vertices);
    put(VS2_UNIFORMS, &read(&scene, VS_UNIFORMS, 64));
    // No depth buffer is stored, so its pages are the spilled target's.
    let params = fuzzing::RUN_FRAGMENT + layout::fragment::JOB_PARAMS1;
    scene.kwrite64(params + layout::fragment::ZLS_CTRL, 0);
    // Draw A takes long, so that draw B starts before A's colour is written.
    let (blend, p) = tri_program("smooth_blend");
    put(FS_CODE, &[LOOP_101.concat(), blend.clone()].concat());
    let mut table = vec![0u8; SPILL_PBE_AT as usize];
    table.extend(spill_pbe());
    put(SPILL_TABLE, &table);
    // The table, and the stored colour at u11, u13, u8 and u9.
    let mut uniforms = [0u8; 64];
    uniforms[..8].copy_from_slice(&SPILL_TABLE.to_le_bytes());
    uniforms[32..56].copy_from_slice(&1.0f32.to_le_bytes().repeat(6));
    put(FS_UNIFORMS, &uniforms);
    // The spill's code up to its `stop`, then the blend's.
    const CODE: u64 = USC_PAGE + 0x3000;
    let spill = match stores {
        true => spill_fs_code(),
        false => vec![0; 2],
    };
    put(CODE, &[&spill[..spill.len() - 2], &blend].concat());
    let words = [target::encode_uniform_word(0, 28, FS_UNIFORMS)];
    put(SPILL_WORDS, &program_words(&words, CODE, 0, None));
    // Draw B again, with a record of its own that names this program and no
    // depth test, for which the host would read the depth buffer.
    let always = [("Depth function", 7), ("Disable depth write", 1)];
    let face = pack("Fragment face", &always);
    let rel = |va: u64| va - fuzzing::UVA;
    let bindings = p["cf"].as_array().unwrap().len() as u64;
    let record = [
        header(&[
            ("Fragment front face", 1),
            ("Fragment back face", 1),
            ("Fragment shader", 1),
        ]),
        face.clone(),
        face,
        pack(
            "Fragment Shader Word 0",
            &[
                ("Uniform register count", 64),
                ("CF binding count", bindings),
            ],
        ),
        pack("Fragment Shader Word 1", &[("Pipeline", rel(SPILL_WORDS))]),
        pack("Fragment Shader Word 2", &[("CF bindings", rel(CF_TABLE))]),
        pack("Fragment Shader Word 3", &[]),
    ]
    .concat();
    let own = RECORDS + 0x200;
    put(own, &record);
    let draw_b = |own_record: bool| {
        let mut s = Stream::new();
        s.vertex_shader(rel(VS2_WORDS), p_uvs_size());
        if own_record {
            s.ppp((own, record.len() as u64 / 4));
        }
        s.draw(6, 3, 6).terminate();
        s.words
    };
    let stream = read(&scene, STREAM, 0x400);
    let old = draw_b(false);
    let at = stream.windows(old.len()).position(|w| w == old).unwrap();
    put(STREAM + at as u64, &draw_b(true));
    scene
}

/// Card #3574 on a device: a draw whose fragment shader reads the tile and also
/// stores by address reads what the draw before it wrote, for its first
/// primitive too. It gives the picture of the same draw without its store, in
/// one part and in many.
#[test]
fn the_first_primitive_of_a_storing_draw_reads_the_tile_of_the_draw_before() {
    let run = |stores: bool, pixels: Option<u64>| {
        let scene = blend_over_a_rectangle(stores);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        open(&mut renderer)?;
        renderer.set_render_part_pixels(pixels);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "stores {stores}, {pixels:?}: {notes:?}");
        // In the half of the second draw, which stored there or did not.
        let stored = spilled_at(&scene, WIDTH / 4, HEIGHT / 2);
        assert_eq!(stored == [0xff; 4], stores, "{stored:?}");
        Some(read(&scene, LINEAR, (STRIDE * HEIGHT) as usize))
    };
    let Some(want) = run(false, None) else {
        return;
    };
    let mut wrong = Vec::new();
    // In the parts that the renderer sizes, in one part, and in smaller ones.
    let all = u64::from(WIDTH * HEIGHT);
    for pixels in [None, Some(all), Some(64), Some(700), Some(1700)] {
        let got = run(true, pixels).unwrap();
        let differ = want.iter().zip(&got).filter(|(a, b)| a != b).count();
        eprintln!("#3574: parts of {pixels:?} pixels: {differ} bytes differ");
        if differ != 0 {
            wrong.push((pixels, differ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// G2211 (card #3561) on a device: a storing loop in parts of one pixel each,
/// 7,000 of them, is drawn where the device checks between the parts of a
/// submission, because `cdm::MAX_RENDER_PARTS` bounds the submissions. Where
/// each part is a submission of its own the render is refused by name.
#[test]
fn a_render_of_more_parts_than_the_limit_is_drawn_in_fewer_submissions() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    let scene = || looping_spill_scene(&[([[-0.9, -0.9], [0.5, -0.9], [-0.2, 0.9]], RED)]);
    let span = (SPILLED_STRIDE * HEIGHT) as usize;
    let whole = scene();
    let mut renderer = VulkanRenderer::new(whole.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let notes = run_job(&whole, &mut renderer);
    assert!(notes.is_empty(), "{notes:?}");
    let parted = scene();
    let mut renderer = VulkanRenderer::new(parted.memory.clone(), node());
    open(&mut renderer).expect("the device opened once");
    renderer.set_render_part_pixels(Some(1));
    let (_, checked) = renderer.last_render_submissions().unwrap();
    let notes = run_job_to(&parted, &mut renderer, checked);
    if !checked {
        assert!(
            notes.iter().any(|n| n.contains("(MAX_RENDER_PARTS")),
            "{notes:?}"
        );
        return;
    }
    assert!(notes.is_empty(), "{notes:?}");
    let parts = renderer.last_render_parts().expect("a render in parts");
    let (submissions, _) = renderer.last_render_submissions().unwrap();
    eprintln!("G2211: {parts} parts in {} submissions", submissions + 1);
    assert_eq!(parts, WIDTH * HEIGHT);
    assert!(parts > super::cdm::MAX_RENDER_PARTS);
    assert!(
        submissions < super::cdm::MAX_RENDER_PARTS / 8,
        "{submissions}"
    );
    assert!(
        read(&whole, SPILLED, span) == read(&parted, SPILLED, span),
        "the spilled target differs from the render in larger parts"
    );
}

/// GZ32v (GD34 of GS1) on a device: the two overlapping storing loops of
/// [`a_storing_fragment_loop_past_its_budget_stores_each_element_once_in_parts`]
/// under a pinned budget of 200,000 steps, a tenth of that test's. (The
/// spilled scene holds two draws: a third's words would reach the vertex
/// shader's code.) The render runs in parts from the start (GD30 of
/// GZ32l). The test holds them at three rows of pixels, more than the
/// budget where the two overlap, because parts that the renderer sizes stay
/// under it (G2120): one is refused by the count (GR26). A
/// fragment that has stored cannot run again, so the render does not
/// start again: it ran once, and the refusal names the parts that ran
/// and stored before the refused one.
#[test]
fn a_storing_fragment_loop_refused_in_a_part_keeps_the_refusal_and_names_the_parts_that_stored() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let left = [[-0.9, -0.9], [0.5, -0.9], [-0.2, 0.9]];
    let right = [[-0.5, -0.9], [0.9, -0.9], [0.2, 0.9]];
    let scene = looping_spill_scene(&[(left, RED), (right, BLUE)]);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.pin_render_steps(200_000);
    renderer.set_render_part_pixels(Some(3 * u64::from(WIDTH)));
    let notes = run_job_to(&scene, &mut renderer, false);
    eprintln!("GZ32v: the storing loop refused in a part: {notes:?}");
    assert_eq!(
        renderer.last_render_runs(),
        Some(1),
        "a storing render ran twice"
    );
    let parts = renderer.last_render_parts().expect("a render in parts");
    assert!(parts > 1, "refused in its first part: {notes:?}");
    let named = format!(
        "{}of the render ran before it, and {} stores are in guest RAM (GD34)",
        if parts == 2 {
            "part 0 ".to_string()
        } else {
            format!("parts 0 to {} ", parts - 2)
        },
        if parts == 2 { "its" } else { "their" }
    );
    assert!(
        notes.iter().any(|n| n.contains("the threads of draw")
            && n.contains(&format!("(#1908) in part {} of their render", parts - 1))
            && n.contains(&named)),
        "{named}: {notes:?}"
    );
    assert!(!notes.iter().any(|n| n.contains("(#1889)")), "{notes:?}");
}

// ---------------------------------------------------------------------
// GZ32w (design row GZ32n of GS1, GD32): a job's deadline in host time.

/// GD32 on a device: with the deadline pinned to zero, a render in parts
/// stops after its first part, before the submission of the second: the
/// engine answers the job `Timeout` (a note names the deadline and part
/// 1), and nothing of the render is in guest RAM, because the write-back
/// runs after the last part. A wide line in parts of 37 pixels, which
/// runs in more than one part with no deadline
/// ([`a_render_in_parts_gives_the_bytes_of_the_whole_render`]).
#[test]
fn a_render_in_parts_past_its_deadline_stops_after_its_first_part() {
    let scene = raster_scene(false, 1, 63, (0, 0), 0.0);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.set_render_part_pixels(Some(37));
    renderer.set_job_deadline(0);
    let len = ((MORE - 1) * uat::PAGE) as usize;
    let before = read(&scene, LINEAR, len);
    let (notes, ran) = run_kicks(&scene, &mut renderer, None);
    eprintln!("GZ32w: {notes:?}");
    assert!(!ran, "the late job completed: {notes:?}");
    assert!(
        notes
            .iter()
            .any(|n| vulkan::late(n) && n.contains("before part 1 of the render")),
        "{notes:?}"
    );
    assert!(
        read(&scene, LINEAR, len) == before,
        "a render stopped at its deadline wrote guest RAM"
    );
}

/// Card #3220 on a device: a job that the firmware stops runs no submission.
/// A launch ends with `RenderError::Stopped` and a render in parts after its
/// first part, both with nothing in guest RAM. With the word taken back the
/// same launch runs.
#[test]
fn a_stopped_job_runs_no_further_submission() {
    use super::cdm_tests::Stream;
    use super::queue::{RenderError, Stop};
    use std::sync::atomic::Ordering;
    let stop = Stop::default();
    let (scene, lists) = compute_scene(memfd_memory(), &["loop"]);
    let mut renderer =
        VulkanRenderer::new(scene.memory.clone(), node()).with_import(ImportMode::Copy);
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.stop_by(stop.clone());
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([50, 1, 1], [16, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    stop.store(true, Ordering::SeqCst);
    match renderer.run(&compute_job(), &mut users) {
        Err(RenderError::Stopped(why)) => assert!(why.contains("the first submission"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(out_words(&scene, 64), vec![UNWRITTEN; 64]);
    stop.store(false, Ordering::SeqCst);
    renderer.run(&compute_job(), &mut users).unwrap();
    assert_ne!(out_words(&scene, 64), vec![UNWRITTEN; 64]);

    let scene = raster_scene(false, 1, 63, (0, 0), 0.0);
    let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.stop_by(stop.clone());
    renderer.set_render_part_pixels(Some(37));
    let len = ((MORE - 1) * uat::PAGE) as usize;
    let before = read(&scene, LINEAR, len);
    stop.store(true, Ordering::SeqCst);
    let (notes, ran) = run_kicks(&scene, &mut renderer, None);
    assert!(!ran, "the stopped job completed: {notes:?}");
    assert!(
        read(&scene, LINEAR, len) == before,
        "a stopped render wrote guest RAM"
    );
}

/// GD32 on a device: with the deadline pinned to zero, a launch whose
/// threads resume ([`a_loop_past_its_budget_of_steps_goes_on_in_the_next_submission`])
/// stops after its first submission with `RenderError::Late`: no
/// submission resumed. With GD4's copies no word of `OUT` reached guest
/// RAM, because the copies are written back at the job's last wait.
#[test]
fn a_launch_that_resumes_past_its_deadline_stops_after_its_first_submission() {
    use super::cdm_tests::Stream;
    use super::queue::RenderError;
    for mode in [ImportMode::Auto, ImportMode::Copy] {
        let (scene, lists) = compute_scene(memfd_memory(), &["loop"]);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node()).with_import(mode);
        if open(&mut renderer).is_none() {
            return;
        }
        renderer.set_step_budget(9);
        renderer.set_job_deadline(0);
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([50, 1, 1], [16, 1, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        let got = renderer.run(&compute_job(), &mut users);
        eprintln!("GZ32w: {mode:?}: {got:?}");
        match got {
            Err(RenderError::Late(why)) => {
                assert!(
                    why.contains("before submission 1 of the job's launches"),
                    "{why}"
                )
            }
            other => panic!("{mode:?}: {other:?}"),
        }
        assert_eq!(renderer.resumed_submissions(), Some(0), "{mode:?}");
        if mode == ImportMode::Copy {
            assert_eq!(out_words(&scene, 64), vec![UNWRITTEN; 64]);
        }
    }
}

type Lose = fn(&mut VulkanRenderer);

/// The two ways in which the host ends no submission of a job (G2511): its
/// driver stops the work and signals the fence all the same, or nothing comes
/// back in the time that a submission has.
const LOSSES: [(&str, Lose); 2] = [
    ("without its results", VulkanRenderer::end_without_results),
    ("did not end", |renderer| renderer.set_wait(0)),
];

/// Every byte of guest RAM.
fn guest_ram(memory: &GuestMemory) -> Vec<(GuestAddress, Vec<u8>)> {
    use vm_memory::{GuestMemoryBackend as _, GuestMemoryRegion as _};
    memory
        .iter()
        .map(|region| {
            let mut bytes = vec![0; region.len() as usize];
            memory.read_slice(&mut bytes, region.start_addr()).unwrap();
            (region.start_addr(), bytes)
        })
        .collect()
}

/// G2511 (card #3648): a render that the host does not finish is a lost device
/// at once. Its job ends with the firmware's `Timeout`, nothing of the render
/// is in guest RAM, and the same job on the next device is drawn. Before, the
/// read of the missing timestamp stood for two minutes on RADV, and the guest
/// ended with a panic.
#[test]
fn a_render_that_the_host_does_not_finish_is_lost_and_the_next_is_drawn() {
    // Loops of 2^23 steps in 64 fragments: work that is still on the device
    // when the wait for it ends.
    let scene = || endless_triangle_scene([21, 20, 29, 28]);
    let image = |scene: &Scene| read(scene, LINEAR, (STRIDE * HEIGHT) as usize);
    // The shader with a loop that ends in place of the endless one.
    let end_loop = |scene: &Scene| {
        let code = LOOP_101.concat();
        let at = GuestAddress(more_phys(FS_CODE));
        scene.memory.write_slice(&code, at).unwrap();
    };
    let whole = {
        let scene = scene();
        end_loop(&scene);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        run_job(&scene, &mut renderer);
        image(&scene)
    };
    for (said, lose) in LOSSES {
        let scene = scene();
        let before = image(&scene);
        let fresh = guest_ram(&scene.memory);
        assert!(before != whole);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        open(&mut renderer).expect("the device opened once");
        lose(&mut renderer);
        let started = std::time::Instant::now();
        let (notes, ran) = run_kicks(&scene, &mut renderer, None);
        eprintln!("G2511: {said}: {:?}, {notes:?}", started.elapsed());
        assert!(!ran);
        assert!(
            notes
                .iter()
                .any(|n| n.contains("the host lost the device") && n.contains(said)),
            "{notes:?}"
        );
        assert!(
            image(&scene) == before,
            "{said}: a render that was lost wrote guest RAM"
        );
        // The next job, with the rings as the first one found them.
        for (at, bytes) in &fresh {
            scene.memory.write_slice(bytes, *at).unwrap();
        }
        end_loop(&scene);
        let notes = run_job(&scene, &mut renderer);
        assert!(notes.is_empty(), "{said}: {notes:?}");
        assert!(image(&scene) == whole, "{said}: the next render differs");
    }
}

/// The same for a job of kernels.
#[test]
fn a_kernel_that_the_host_does_not_finish_is_lost_and_the_next_runs() {
    use super::cdm_tests::Stream;
    use super::queue::RenderError;
    for (said, lose) in LOSSES {
        let (scene, lists) = compute_scene(memfd_memory(), &["loop"]);
        let mut renderer = VulkanRenderer::new(scene.memory.clone(), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([50, 1, 1], [16, 1, 1]).barrier().terminate();
        put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        lose(&mut renderer);
        match renderer.run(&compute_job(), &mut users) {
            Err(RenderError::Lost(why)) => assert!(why.contains(said), "{why}"),
            other => panic!("{said}: {other:?}"),
        }
        renderer
            .run(&compute_job(), &mut users)
            .unwrap_or_else(|why| panic!("{said}: the next job: {why}"));
    }
}

/// GZ34a (T8 of GZ33t, K6 of GZ33n): a Bresenham line 16 pixels wide (the
/// `Line width` 255) drawn in parts, on the host limited to a widest of 8
/// (RADV's) and of 5, gives the same pixels as the host draws it whole,
/// where its widest is 16 or more (lavapipe's 255): horizontal, vertical,
/// shallow and steep diagonal lines, the diagonal, and their ends, each
/// line in both directions. Without such a host the whole draw is itself
/// in parts, and the test only checks that the parts draw the line.
#[test]
fn a_wide_bresenham_line_drawn_in_parts_is_the_line_the_host_draws_whole() {
    // No end on a pixel's centre or edge: lavapipe rounds a position
    // behind a geometry shader differently from one without it (GZ34a
    // report), and an end exactly on such a tie lands on its other side.
    let lines: [[f32; 2]; 16] = [
        [-0.803, -0.047],
        [0.757, -0.047], // horizontal
        [0.023, -0.853],
        [0.023, 0.817], // vertical
        [-0.907, -0.611],
        [0.853, 0.097], // shallow
        [0.307, 0.761],
        [-0.443, -0.887], // steep, the other way
        [-0.703, -0.697],
        [0.611, 0.603], // diagonal in clip space, shallow in pixels
        [0.553, 0.409],
        [-0.607, 0.853], // shallow, the other way
        [-0.247, -0.813],
        [-0.053, 0.907], // steep
        [0.893, -0.897],
        [0.451, -0.203], // steep downward
    ];
    let image = |scene: &Scene| read(scene, LINEAR, (HEIGHT * STRIDE) as usize);
    let whole_scene = lines_scene(&lines, 255);
    let mut whole = VulkanRenderer::new(whole_scene.memory.clone(), node());
    if open(&mut whole).is_none() {
        return;
    }
    let widest = whole.limit_line_width(f32::MAX);
    let notes = run_job(&whole_scene, &mut whole);
    assert!(notes.is_empty(), "whole: {notes:?}");
    let reference = image(&whole_scene);
    // The middle of the horizontal line is drawn, 8 rows to either side.
    let mid = WIDTH / 2;
    let row = ((-0.047 + 1.0) / 2.0 * HEIGHT as f32) as u32;
    for y in [row - 6, row, row + 6] {
        let got = pixel_at(&whole_scene, mid - 20, y);
        assert!(
            near(got, TRI_COLOUR),
            "whole at ({}, {y}): {got:?}",
            mid - 20
        );
    }
    for most in [8.0, 5.0] {
        let scene = lines_scene(&lines, 255);
        let mut parts = VulkanRenderer::new(scene.memory.clone(), node());
        open(&mut parts).expect("the device opened once");
        parts.limit_line_width(most);
        let notes = run_job(&scene, &mut parts);
        assert!(notes.is_empty(), "parts of {most}: {notes:?}");
        let got = image(&scene);
        if widest.is_some_and(|w| w >= 16.0) {
            let differ: Vec<(u32, u32)> = (0..HEIGHT)
                .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let at = (y * STRIDE + 4 * x) as usize;
                    got[at..at + 4] != reference[at..at + 4]
                })
                .collect();
            for &(x, y) in &differ {
                let at = (y * STRIDE + 4 * x) as usize;
                eprintln!(
                    "parts of {most}: ({x}, {y}) whole {:?} parts {:?}",
                    &reference[at..at + 4],
                    &got[at..at + 4]
                );
            }
            assert!(
                differ.is_empty(),
                "parts of {most}: {} pixels differ from the whole line, first {:?}",
                differ.len(),
                &differ[..differ.len().min(8)]
            );
        }
        for y in [row - 6, row, row + 6] {
            let got = pixel_at(&scene, mid - 20, y);
            assert!(
                near(got, TRI_COLOUR),
                "parts of {most} at ({}, {y}): {got:?}",
                mid - 20
            );
        }
    }
}

/// GZ34d: each line of `lines` (pairs of clip coordinates) drawn as a
/// Bresenham line `width` pixels wide, alone in a scene, once whole on the
/// host's own widest and again in parts on the host limited to each of
/// `limits`. For each limit and line, the pixels where the parts differ
/// from the whole line, where the host's widest is `width` or more, else
/// `None`; and the host's name. `None` without a device.
#[allow(clippy::type_complexity)]
fn lines_in_parts(
    lines: &[[f32; 2]],
    width: u32,
    limits: &[f32],
) -> Option<(String, Vec<(f32, usize, Option<Vec<(u32, u32)>>)>)> {
    let word = u64::from(width * 16 - 1);
    let image = |scene: &Scene| read(scene, LINEAR, (HEIGHT * STRIDE) as usize);
    let mut name = String::new();
    let mut out = Vec::new();
    for (at, line) in lines.chunks(2).enumerate() {
        let scene = lines_scene(line, word);
        let mut whole = VulkanRenderer::new(scene.memory.clone(), node());
        match whole.open() {
            Ok(gpu) => name = gpu.describe(),
            Err(_) => {
                open(&mut whole)?;
            }
        }
        let widest = whole.limit_line_width(f32::MAX);
        let notes = run_job(&scene, &mut whole);
        assert!(notes.is_empty(), "whole {line:?}: {notes:?}");
        let reference = image(&scene);
        assert!(
            reference
                .chunks(4)
                .any(|p| near([p[0], p[1], p[2], p[3]], TRI_COLOUR)),
            "the whole line {line:?} draws nothing"
        );
        for &most in limits {
            let scene = lines_scene(line, word);
            let mut parts = VulkanRenderer::new(scene.memory.clone(), node());
            open(&mut parts).expect("the device opened once");
            parts.limit_line_width(most);
            let notes = run_job(&scene, &mut parts);
            assert!(notes.is_empty(), "parts of {most}, {line:?}: {notes:?}");
            let got = image(&scene);
            let differ = widest.is_some_and(|w| w >= width as f32).then(|| {
                (0..HEIGHT)
                    .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                    .filter(|&(x, y)| {
                        let at = (y * STRIDE + 4 * x) as usize;
                        got[at..at + 4] != reference[at..at + 4]
                    })
                    .collect::<Vec<_>>()
            });
            if differ.is_none() {
                // No whole line to compare with: the parts draw something.
                assert!(
                    got.chunks(4)
                        .any(|p| near([p[0], p[1], p[2], p[3]], TRI_COLOUR)),
                    "parts of {most}, {line:?} draw nothing"
                );
            }
            out.push((most, at, differ));
        }
    }
    Some((name, out))
}

/// The window position of clip coordinates `c` in the scene's viewport,
/// the framebuffer, rows down as the host counts them.
fn window_of(c: [f32; 2]) -> (f32, f32) {
    (
        (c[0] + 1.0) * WIDTH as f32 / 2.0,
        (c[1] + 1.0) * HEIGHT as f32 / 2.0,
    )
}

/// GZ34d: `lines_in_parts` with every compared limit giving the whole
/// line's pixels.
fn assert_lines_in_parts(lines: &[[f32; 2]], width: u32, limits: &[f32]) {
    let Some((name, runs)) = lines_in_parts(lines, width, limits) else {
        return;
    };
    for (most, at, differ) in runs {
        if let Some(differ) = differ {
            assert!(
                differ.is_empty(),
                "{name}: a line {width} wide in parts of {most}, {:?}: {} pixels differ from the whole line, first {:?}",
                &lines[2 * at..2 * at + 2],
                differ.len(),
                &differ[..differ.len().min(8)]
            );
        }
    }
}

/// GZ34d (N2 of #2268): a line whose parts are an odd number of pixels
/// wide, each moved a whole and a half pixels across the minor axis, gives
/// the pixels of the line the host draws whole: 6 pixels on a widest of 4
/// and of 5 (two parts of 3 at -1.5 and 1.5, which RADV draws whole too),
/// 10 on RADV's 8 (two of 5 at -2.5 and 2.5), 14 (two of 7) and 9 on a
/// widest of 4 (three of 3), compared where the host draws the width whole.
#[test]
fn a_wide_line_in_parts_of_an_odd_width_is_the_line_the_host_draws_whole() {
    let lines: [[f32; 2]; 10] = [
        [-0.803, -0.047],
        [0.757, -0.047], // horizontal
        [0.023, -0.853],
        [0.023, 0.817], // vertical
        [-0.907, -0.611],
        [0.853, 0.097], // shallow
        [0.307, 0.761],
        [-0.443, -0.887], // steep, the other way
        [0.553, 0.409],
        [-0.607, 0.853], // shallow, the other way
    ];
    assert_lines_in_parts(&lines, 6, &[4.0, 5.0]);
    assert_lines_in_parts(&lines, 10, &[8.0]);
    assert_lines_in_parts(&lines, 14, &[8.0]);
    assert_lines_in_parts(&lines, 9, &[4.0]);
}

/// GZ34d (N3 of #2268, A7 of GZ34a): lines whose ends lie exactly on a
/// pixel's centre or edge, in clip coordinates that a float holds exactly
/// (the viewport is 100 by 70 pixels: an x of 0.25 is the centre 62.5, a
/// y of 0.5 the centre 52.5, 0 the edges 50 and 35), drawn in parts give
/// the pixels of the line the host draws whole: 16 pixels wide on a widest
/// of 8 and 5, 8 on 4 and 6 on 4, which RADV compares too.
#[test]
fn a_wide_line_in_parts_with_its_ends_on_a_pixel_centre_or_edge_is_the_whole_line() {
    let lines: [[f32; 2]; 14] = [
        [-0.25, -0.5],
        [0.25, 0.5], // steep, ends on centres
        [0.5, 0.5],
        [0.25, -0.5], // steep the other way, centres
        [0.0, -0.5],
        [0.0, 0.5], // vertical on a column's edge, ends on centres
        [-0.5, 0.0],
        [-0.25, -0.5], // steep, from an edge to a centre
        [-0.75, 0.0],
        [0.75, 0.5], // shallow, ends on centres across
        [0.5, -0.5],
        [-0.5, 0.0], // shallow the other way, ends on edges across
        [-0.75, 0.0],
        [0.5, 0.0], // horizontal on a row's edge
    ];
    assert_lines_in_parts(&lines, 16, &[8.0, 5.0]);
    assert_lines_in_parts(&lines, 8, &[4.0]);
    assert_lines_in_parts(&lines, 6, &[4.0]);
}

/// GZ34d (A7 of GZ34a): lines whose ends lie within a rounding of a
/// pixel's centre or edge, in clip coordinates a float does not hold
/// exactly (-0.9 of 70 rows is 3.5, -0.8 is 7.0). A host that maps the
/// position to the window the same way with and without a geometry shader
/// draws the parts as the whole line. Lavapipe does not: without a
/// geometry shader its vertex program does the mapping as one fused
/// multiply-add (`generate_viewport` in Mesa's `draw_llvm.c`), behind one
/// it is a multiply and then an add in C (`draw_cliptest_tmp.h`), and an
/// end a rounding from such a tie lands on its other side. There the parts
/// may differ from the whole line only in the run of pixels at an end.
#[test]
fn a_wide_line_in_parts_with_its_ends_near_a_tie_differs_at_most_at_an_end() {
    let lines: [[f32; 2]; 8] = [
        [0.3, 0.75],
        [-0.45, -0.9], // steep, an end at 3.5
        [-0.25, -0.8],
        [-0.05, 0.9], // steep, an end at 7.0
        [-0.9, -0.6],
        [0.85, 0.1], // shallow
        [0.9, -0.9],
        [0.45, -0.2], // steep downward
    ];
    for (width, limits) in [(16, &[8.0, 5.0][..]), (8, &[4.0][..])] {
        let Some((name, runs)) = lines_in_parts(&lines, width, limits) else {
            return;
        };
        let fused = name.contains("llvmpipe");
        for (most, at, differ) in runs {
            let Some(differ) = differ else { continue };
            let line = &lines[2 * at..2 * at + 2];
            eprintln!(
                "{name}: {line:?} {width} wide in parts of {most}: {} pixels differ, {:?}",
                differ.len(),
                &differ[..differ.len().min(4)]
            );
            if !fused {
                assert!(differ.is_empty(), "{name}: {line:?} in parts of {most}");
                continue;
            }
            let (a, b) = (window_of(line[0]), window_of(line[1]));
            let x_major = (b.0 - a.0).abs() >= (b.1 - a.1).abs();
            for &(x, y) in &differ {
                let c = if x_major {
                    x as f32 + 0.5
                } else {
                    y as f32 + 0.5
                };
                let near_end = [a, b].iter().any(|e| {
                    let e = if x_major { e.0 } else { e.1 };
                    (c - e).abs() <= 1.0
                });
                assert!(
                    near_end,
                    "{name}: {line:?} in parts of {most} differs at ({x}, {y}), not at an end"
                );
            }
        }
    }
}

/// GZ34d (refused by name in GZ34a): a draw of two viewports, its wide
/// Bresenham lines drawn in parts, gives the pixels of the lines the host
/// draws whole: with a vertex shader that picks no viewport (the lines in
/// the first), and with one that writes the layer and viewport word for
/// viewport 0 and for viewport 1 (the right half, scissored to its top),
/// whose layer and viewport the geometry shader of the parts carries. 16
/// pixels on a widest of 8 and 5, and 8 on 4, which RADV compares too.
#[test]
fn a_draw_of_two_viewports_draws_its_wide_lines_in_parts() {
    for word in [None, Some(0), Some(0x0001_0000)] {
        for (width, limits) in [(16u64, &[8.0, 5.0][..]), (8, &[4.0][..])] {
            let w = width * 16 - 1;
            let scene = two_viewport_scene_of(word, Some(w));
            let mut whole = VulkanRenderer::new(scene.memory.clone(), node());
            if open(&mut whole).is_none() {
                return;
            }
            let widest = whole.limit_line_width(f32::MAX);
            let notes = run_job(&scene, &mut whole);
            assert!(notes.is_empty(), "whole {word:?} {width}: {notes:?}");
            let reference = read(&scene, LINEAR, (HEIGHT * STRIDE) as usize);
            // The lines land in the half the word names.
            let drawn = |image: &[u8], left: bool| {
                (0..HEIGHT).any(|y| {
                    (0..WIDTH).filter(|x| (*x < WIDTH / 2) == left).any(|x| {
                        let at = (y * STRIDE + 4 * x) as usize;
                        near(
                            [image[at], image[at + 1], image[at + 2], image[at + 3]],
                            TRI_COLOUR,
                        )
                    })
                })
            };
            let right = word == Some(0x0001_0000);
            for most in limits {
                let scene = two_viewport_scene_of(word, Some(w));
                let mut parts = VulkanRenderer::new(scene.memory.clone(), node());
                open(&mut parts).expect("the device opened once");
                parts.limit_line_width(*most);
                let notes = run_job(&scene, &mut parts);
                assert!(
                    notes.is_empty(),
                    "parts of {most}, {word:?} {width}: {notes:?}"
                );
                let got = read(&scene, LINEAR, (HEIGHT * STRIDE) as usize);
                assert!(
                    drawn(&got, !right),
                    "{word:?} {width} in parts of {most}: not drawn"
                );
                assert!(
                    !drawn(&got, right),
                    "{word:?} {width} in parts of {most}: the other half"
                );
                if widest.is_some_and(|w| w >= width as f32) {
                    let differ = (0..HEIGHT)
                        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                        .filter(|&(x, y)| {
                            let at = (y * STRIDE + 4 * x) as usize;
                            got[at..at + 4] != reference[at..at + 4]
                        })
                        .collect::<Vec<_>>();
                    assert!(
                        differ.is_empty(),
                        "{word:?} {width} in parts of {most}: {} pixels differ, first {:?}",
                        differ.len(),
                        &differ[..differ.len().min(8)]
                    );
                }
            }
        }
    }
}
