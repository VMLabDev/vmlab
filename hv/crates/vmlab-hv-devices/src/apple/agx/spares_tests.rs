//! What a GPU job leaves for a later one (card #3455): it stays within its
//! limits, and no later job sees what an earlier one left in it.

use vm_memory::{Bytes, GuestAddress};

use super::cdm_tests::Stream;
use super::fuzzing;
use super::kept_texture_tests::{Bench, textures};
use super::queue::Renderer;
use super::render_tests::{
    OUT_VA, compute_job, compute_scene, memfd_memory, node, open, out_phys, put_stream,
};
use super::spares::{MAX_SPARE_BUFFER, Spares, buffer_size};
use super::target::{Format, Layout, Target};
use super::uat::{PAGE, UserVm};
use super::vulkan::{ImportMode, Program, Reads, VulkanRenderer};
use super::write_back_tests::{SLOT, TTBS, VA, guest, phys};
use crate::GuestMemory;

/// The limits of bytes and of a count, the one given back last first, and the
/// one that waited longest gone first.
#[test]
fn what_waits_for_a_job_stays_within_its_limits() {
    let mut spares = Spares::new(100, 3);
    assert!(spares.keep("a", 1, 40).is_empty());
    assert!(spares.keep("a", 2, 40).is_empty());
    assert_eq!(spares.keep("b", 3, 30), [1], "110 bytes");
    assert_eq!((spares.bytes(), spares.taken), (70, 0));
    assert_eq!(spares.keep("c", 4, 101), [4], "past the limit alone");
    assert!(spares.keep("a", 5, 0).is_empty());
    assert_eq!(spares.keep("a", 6, 0), [2], "four of them");
    assert_eq!(spares.take(&"a"), Some(6));
    assert_eq!(spares.take(&"a"), Some(5));
    assert_eq!(spares.take(&"a"), None);
    assert_eq!((spares.bytes(), spares.taken), (30, 2));
    assert_eq!(spares.clear(), [3]);
    assert_eq!((spares.bytes(), spares.entries().count()), (0, 0));

    assert_eq!(buffer_size(16), Some(4096));
    assert_eq!(buffer_size(4097), Some(8192));
    assert_eq!(buffer_size((1 << 20) - 1), Some(1 << 20));
    // A picture of 840 by 840 texels of 8 bytes, in steps of a megabyte.
    assert_eq!(buffer_size(840 * 840 * 8), Some(6 << 20));
    for size in [
        (1 << 20) + 1,
        3_000_000,
        1920 * 1080 * 8,
        MAX_SPARE_BUFFER - 1,
    ] {
        let taken = buffer_size(size).unwrap();
        assert!(taken >= size && taken <= size + size / 4, "{size}: {taken}");
        assert_eq!(buffer_size(taken), Some(taken), "it is kept again");
    }
    assert_eq!(buffer_size(MAX_SPARE_BUFFER), Some(MAX_SPARE_BUFFER));
    assert_eq!(buffer_size(MAX_SPARE_BUFFER + 1), None);
}

/// Every buffer that waits holds a pattern: a job that takes one finds zeros,
/// the draws give the picture of a renderer that kept nothing, and a reset
/// drops all of them.
#[test]
fn no_job_sees_what_an_earlier_one_left_in_a_buffer() {
    let Some(mut b) = Bench::new() else { return };
    let (_, descriptor, _) = textures().swap_remove(0);
    b.texture(&descriptor);
    let picture = |b: &mut Bench| Bench::picture(&b.scene, &b.driver, &mut b.kept);
    let want = picture(&mut b);
    let (waiting, before) = b.kept.spare_buffers();
    assert!(waiting > 0, "the job left its buffers");
    for reads in [Reads::Device, Reads::Cpu, Reads::Shaders] {
        for size in [16, 5000, 100_000] {
            // Once for a new buffer to be left, and once to take that.
            b.kept.taken_buffer(size, reads);
            b.kept.fill_spare_buffers(0xa5);
            let bytes = b.kept.taken_buffer(size, reads);
            assert!(bytes.iter().all(|b| *b == 0), "{size} {reads:?}");
        }
    }
    b.kept.fill_spare_buffers(0xa5);
    let (_, taken) = b.kept.spare_buffers();
    assert!(taken >= before + 6);
    assert!(picture(&mut b) == want, "a job saw the pattern");
    assert!(b.kept.spare_buffers().1 > taken, "the job took buffers");
    b.kept.reset();
    assert_eq!(b.kept.spare_buffers().0, 0);
    assert!(picture(&mut b) == want);
}

/// A capture needs two buffers. When the host refuses the second, the first is
/// given back.
#[test]
fn a_refused_capture_gives_its_status_buffer_back() {
    let Some(mut b) = Bench::new() else { return };
    let (_, descriptor, _) = textures().swap_remove(0);
    b.texture(&descriptor);
    Bench::picture(&b.scene, &b.driver, &mut b.kept);
    assert_eq!(b.kept.waiting_after_a_refused_capture(), 1);
}

/// The same for the images, which a job takes from the undefined layout: each
/// one that waits is cleared to values that no draw gives.
#[test]
fn no_job_sees_what_an_earlier_one_left_in_an_image() {
    let Some(mut b) = Bench::new() else { return };
    let (_, descriptor, _) = textures().swap_remove(0);
    b.texture(&descriptor);
    let picture = |b: &mut Bench| Bench::picture(&b.scene, &b.driver, &mut b.kept);
    let want = picture(&mut b);
    assert!(b.kept.spare_images().0 > 0, "the job left its images");
    for _ in 0..3 {
        b.kept.fill_spare_images();
        let (_, taken) = b.kept.spare_images();
        assert!(picture(&mut b) == want, "a job saw the pattern");
        assert!(b.kept.spare_images().1 > taken, "the job took images");
    }
    b.kept.reset();
    assert_eq!(b.kept.spare_images().0, 0);
    assert!(picture(&mut b) == want);
}

/// Where the entry of `va` is in the table of `level` (0 the last) under the
/// first table `top`.
fn entry_of(memory: &GuestMemory, top: u64, va: u64, level: u32) -> u64 {
    let at = |table: u64, level: u32| table + (va >> (14 + 11 * level) & 0x7ff) * 8;
    (level..2).rev().fold(at(top, 2), |entry, level| {
        let next: u64 = memory.read_obj(GuestAddress(entry)).unwrap();
        at(next & 0xff_ffff_c000, level)
    })
}

/// One entry of the page tables changes between two jobs, seen by a flush of
/// the driver or by nothing at all: the second job reads the page that it names
/// now, or none. An entry of a table above it changes: the same.
#[test]
fn a_job_reads_the_page_that_an_entry_names_now() {
    // Another page of the guest's memory in the place of the word's, and free
    // pages for other tables.
    const WORD: u64 = VA + 1000 * PAGE;
    let (other, free) = (phys(VA + 1500 * PAGE), TTBS + 8 * PAGE);
    let (memory, mut users) = guest();
    let put = |at: u64, value: u64| memory.write_obj(value, GuestAddress(at)).unwrap();
    put(phys(WORD), 0x1111_0000);
    put(other, 0x2222_0000);
    let mut renderer = VulkanRenderer::new(memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let layout = Layout::Linear { stride: 64 };
    let target = Target::plain(0, Format::Rgba8Unorm, layout, 16, 16, VA);
    let mut draw = |users: &mut UserVm| {
        let program = Program::Test { word: WORD };
        renderer
            .render_with(users, SLOT, &[target], program)
            .unwrap();
        let pixel: u32 = memory.read_obj(GuestAddress(phys(VA))).unwrap();
        (pixel >> 16, renderer.kept_tables())
    };

    users.begin_job(SLOT).unwrap();
    let (first, tables) = draw(&mut users);
    assert_eq!((first, tables), (0x1111, (1, 0)));
    let (same, tables) = draw(&mut users);
    assert_eq!((same, tables), (0x1111, (1, 1)), "the table is taken again");

    let entry = entry_of(&memory, TTBS + PAGE, WORD, 0);
    put(entry, other | 3);
    users.flush(SLOT, WORD, PAGE);
    assert_eq!(draw(&mut users).0, 0x2222, "after a flush of the driver");
    put(entry, phys(WORD) | 3);
    assert_eq!(draw(&mut users).0, 0x1111, "with no sign of the change");
    put(entry, other | 3);
    let (back, tables) = draw(&mut users);
    assert_eq!((back, tables), (0x2222, (1, 4)));

    // Another last table, in which the entry names the first page.
    let mut table = vec![0u8; PAGE as usize];
    let last = GuestAddress(entry - entry % PAGE);
    memory.read_slice(&mut table, last).unwrap();
    memory.write_slice(&table, GuestAddress(free)).unwrap();
    put(free + entry % PAGE, phys(WORD) | 3);
    put(entry_of(&memory, TTBS + PAGE, WORD, 1), free | 3);
    assert_eq!(draw(&mut users).0, 0x1111, "another last table");
    assert_eq!(draw(&mut users).0, 0x1111);

    // Pages that are copied for a job are of that job alone.
    let mut copying = VulkanRenderer::new(memory.clone(), node()).with_import(ImportMode::Copy);
    open(&mut copying).unwrap();
    let program = Program::Test { word: WORD };
    copying
        .render_with(&mut users, SLOT, &[target], program)
        .unwrap();
    assert_eq!(copying.kept_tables(), (0, 0));
}

/// A walk again gives the pages of the last table that changed alone, one that
/// is gone left out, and nothing where a table above it changed.
#[test]
fn the_page_tables_that_changed_are_found() {
    let (memory, users) = guest();
    let (had, pages, complete) = users.tables(SLOT, 1 << 20).unwrap();
    let mut had = had.unwrap();
    assert!(complete);
    assert_eq!(users.changed_tables(&mut had), Some(Vec::new()));
    let gone = pages[7].0;
    let entry = entry_of(&memory, TTBS + PAGE, gone, 0);
    memory.write_obj(0u64, GuestAddress(entry)).unwrap();
    let mut left = pages.clone();
    left.remove(7);
    let changed = users.changed_tables(&mut had).unwrap();
    assert_eq!(changed, [(VA >> 25, left)]);
    assert_eq!(users.changed_tables(&mut had), Some(Vec::new()));
    for (level, free) in [(1, 8), (2, 9)] {
        let above = entry_of(&memory, TTBS + PAGE, gone, level);
        let mut had = users.tables(SLOT, 1 << 20).unwrap().0.unwrap();
        let value = (TTBS + free * PAGE) | 3;
        memory.write_obj(value, GuestAddress(above)).unwrap();
        assert_eq!(users.changed_tables(&mut had), None, "level {level}");
    }
}

/// A kernel stores by address into the page that the entry names now, through
/// a table that waited, and that page is the one it marked.
#[test]
fn a_kernel_stores_into_the_page_that_an_entry_names_now() {
    let (scene, lists) = compute_scene(memfd_memory(), &["linear"]);
    let memory = scene.memory.clone();
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([200, 1, 1], [64, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);
    let mut renderer = VulkanRenderer::new(memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let mut users = UserVm::new(memory.clone(), fuzzing::TTBS);
    let mut run = |renderer: &mut VulkanRenderer| {
        users.begin_job(fuzzing::VM_SLOT).unwrap();
        renderer.stored_before_a_new_table(&compute_job(), &mut users)
    };
    let page = |at: u64| {
        let mut bytes = vec![0u8; PAGE as usize];
        memory.read_slice(&mut bytes, GuestAddress(at)).unwrap();
        bytes
    };
    let (old, new) = (
        out_phys(OUT_VA),
        fuzzing::RAM + fuzzing::RAM_BYTES as u64 - PAGE,
    );
    let before = page(old);
    assert_eq!(run(&mut renderer), [old]);
    let stored = page(old);
    assert!(stored != before);
    memory.write_slice(&before, GuestAddress(old)).unwrap();
    memory.write_slice(&before, GuestAddress(new)).unwrap();
    let entry = entry_of(&memory, fuzzing::USER_L2, OUT_VA, 0);
    memory.write_obj(new | 3, GuestAddress(entry)).unwrap();
    assert_eq!(run(&mut renderer), [new]);
    assert!(page(new) == stored && page(old) == before);
    let (waiting, taken) = renderer.kept_tables();
    assert_eq!((waiting, taken), (1, 1));
    // The marks of this job are in another buffer than those of the job before,
    // and the kept table names the new one.
    assert_eq!(renderer.without_spare_buffers(&mut run), [new]);
    assert_eq!(renderer.kept_tables(), (1, 2));
}
