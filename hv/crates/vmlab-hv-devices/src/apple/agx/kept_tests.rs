//! The render targets kept between fragment jobs (card #3169): a test for
//! each way that a target's bytes change behind the model, and the comparison
//! with a renderer that keeps nothing.
//!
//! The test shader writes every pixel. A job that draws what the target held
//! after the job before stores nothing, so a writer in between that the model
//! did not see would keep its bytes there. The sizes are this file's own.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use vm_memory::{Bytes, GuestAddress, GuestMemoryBackend, GuestMemoryRegion};

use super::cdm_tests::Stream;
use super::fuzzing;
use super::kept::{
    Counts, Kept, KeptTargets, MAX_KEPT_TARGETS, PageLog, Reader, Span, apart, bands,
};
use super::queue::Renderer;
use super::render_tests::{
    OUT_VA, compute_job, compute_scene, memfd_memory, node, open, out_phys, put_stream,
};
use super::target::{self, Format, Layout, Target};
use super::uat::{PAGE, UserVm};
use super::vulkan::{Program, STAYS_FROM_BYTES, VulkanRenderer, stays_on_device};
use super::write_back_tests::{SLOT, TTBS, VA, guest, measured, phys, read, write};
use crate::{GuestMemory, PageWatch, WATCH_PAGE};

type OnArm = Box<dyn Fn() + Send>;

/// The page watch as the machine has it: it logs the first write that
/// vm-memory makes into an armed page, the model's own too. A write through
/// the file of the RAM is one that no watch sees.
#[derive(Default)]
pub(super) struct Watch {
    armed: Mutex<BTreeSet<u64>>,
    log: Mutex<Vec<u64>>,
    /// Runs once, when the next arm starts.
    on_arm: Mutex<Option<OnArm>>,
    /// The ranges of each call of `arm_all`.
    calls: Mutex<Vec<Vec<(u64, u64)>>>,
}

impl Watch {
    pub(super) fn on(memory: &GuestMemory) -> Arc<Watch> {
        let watch = Arc::new(Watch::default());
        for region in memory.iter() {
            let (watch, base) = (watch.clone(), region.start_addr().0);
            assert!(region.get_mmap().bitmap().watch(Box::new(move |at, len| {
                watch.written(base + at as u64, len as u64);
            })));
        }
        watch
    }

    /// `write` runs once, when the next arm starts.
    pub(super) fn at_the_next_arm(&self, write: impl Fn() + Send + 'static) {
        *self.on_arm.lock().unwrap() = Some(Box::new(write));
    }

    /// Whether what [`Self::at_the_next_arm`] took ran.
    pub(super) fn armed_since(&self) -> bool {
        self.on_arm.lock().unwrap().is_none()
    }

    fn written(&self, at: u64, len: u64) {
        let mut armed = self.armed.lock().unwrap();
        for page in at / WATCH_PAGE..(at + len).div_ceil(WATCH_PAGE) {
            if armed.remove(&(page * WATCH_PAGE)) {
                self.log.lock().unwrap().push(page * WATCH_PAGE);
            }
        }
    }
}

impl PageWatch for Watch {
    fn arm(&self, address: u64, len: u64) -> bool {
        let first = self.on_arm.lock().unwrap().take();
        if let Some(first) = first {
            first();
        }
        let pages = address / WATCH_PAGE..(address + len).div_ceil(WATCH_PAGE);
        let mut armed = self.armed.lock().unwrap();
        armed.extend(pages.map(|page| page * WATCH_PAGE));
        true
    }

    fn arm_all(&self, ranges: &[(u64, u64)]) -> bool {
        self.calls.lock().unwrap().push(ranges.to_vec());
        ranges.iter().all(|&(at, len)| self.arm(at, len))
    }

    fn take(&self) -> Vec<u64> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }
}

/// A write that no watch sees.
pub(super) fn write_unseen(memory: &GuestMemory, at: u64, bytes: &[u8]) {
    use std::os::unix::fs::FileExt;
    let region = memory.find_region(GuestAddress(at)).unwrap();
    let file = region.file_offset().unwrap();
    let place = file.start() + at - region.start_addr().0;
    file.file().write_all_at(bytes, place).unwrap();
}

/// The word of the test shader, on the last page that [`guest`] maps.
const WORD: u64 = VA + (32 << 20) - PAGE;

fn tiled(format: Format, width: u32, height: u32) -> Target {
    Target::plain(0, format, Layout::GpuTiled, width, height, VA)
}

/// 200 by 100 pixels: two pages of the GPU, eight of the watch and more.
fn small() -> Target {
    tiled(Format::Bgra8Unorm, 200, 100)
}

struct Bench {
    memory: GuestMemory,
    users: UserVm,
    watch: Arc<Watch>,
    renderer: VulkanRenderer,
}

impl Bench {
    /// A renderer with the page watch, `None` where there is no device.
    fn new() -> Option<Bench> {
        let (memory, users) = guest();
        let watch = Watch::on(&memory);
        let mut renderer = VulkanRenderer::new(memory.clone(), node());
        assert!(renderer.watch_slot().set(watch.clone()).is_ok());
        open(&mut renderer)?;
        Some(Bench {
            memory,
            users,
            watch,
            renderer,
        })
    }

    fn run(&mut self, slot: u32, target: &Target, program: Program) -> Counts {
        let before = self.renderer.target_counts().unwrap();
        self.users.begin_job(slot).unwrap();
        self.renderer
            .render_with(&mut self.users, slot, &[*target], program)
            .unwrap();
        let now = self.renderer.target_counts().unwrap();
        Counts {
            loaded: now.loaded - before.loaded,
            taken: now.taken - before.taken,
            read: now.read - before.read,
            found: now.found - before.found,
            uploaded: now.uploaded - before.uploaded,
            images: now.images - before.images,
            written: now.written - before.written,
            pages: now.pages - before.pages,
        }
    }

    /// The test shader with `word` over `target`: what the job did, and the
    /// bytes of the target after it.
    fn draw(&mut self, target: &Target, word: u32) -> (Counts, Vec<u8>) {
        let at = GuestAddress(phys(WORD));
        self.memory.write_obj(word, at).unwrap();
        let counts = self.run(SLOT, target, Program::Test { word: WORD });
        (counts, read(&self.memory, target.span()))
    }
}

/// A CPU or a device writes one page between two jobs that draw the same: the
/// second reads that page again, and its pixels are in guest memory after it.
#[test]
fn a_write_of_the_guest_between_two_jobs_is_seen() {
    let Some(mut b) = Bench::new() else { return };
    let target = small();
    let (first, drawn) = b.draw(&target, 0x1122_3344);
    assert_eq!((first.loaded, first.taken), (1, 0));
    // The model's own stores are in the log: read once more, and then no more.
    let (second, same) = b.draw(&target, 0x1122_3344);
    assert_eq!((second.loaded, second.taken, second.written), (0, 1, 0));
    assert!(same == drawn);
    let (third, _) = b.draw(&target, 0x1122_3344);
    assert_eq!((third.taken, third.read, third.written), (1, 0, 0));
    let at = GuestAddress(phys(VA + PAGE + 64));
    b.memory.write_slice(&[0x5a; 256], at).unwrap();
    let (seen, after) = b.draw(&target, 0x1122_3344);
    assert_eq!((seen.taken, seen.read), (1, WATCH_PAGE));
    assert!(
        seen.written > 0 && seen.written <= 2 * WATCH_PAGE,
        "{seen:?}"
    );
    assert!(after == drawn, "the guest's bytes stayed");
}

/// A write that lands while a page is armed is in what the read after it
/// gets: at the first load, and at the read of a page that the log named.
#[test]
fn a_write_while_a_page_is_armed_is_seen() {
    let Some(mut b) = Bench::new() else { return };
    let target = small();
    let (_, drawn) = b.draw(&target, 7);
    b.renderer.reset();
    for when in ["the first load", "a page read again"] {
        // The first page of the watch is in the log, its bytes the same: a
        // page that differed would be stored whole, the lost write with it.
        let at = GuestAddress(phys(VA));
        b.memory.write_slice(&drawn[..16], at).unwrap();
        let memory = b.memory.clone();
        b.watch.at_the_next_arm(move || {
            let at = GuestAddress(phys(VA + 512));
            memory.write_slice(&[0x77; 64], at).unwrap();
        });
        let (_, after) = b.draw(&target, 7);
        assert!(b.watch.armed_since(), "{when}");
        assert!(after == drawn, "{when}: the write was lost");
    }
}

/// A kernel stores by address, which no watch sees, in another address space
/// that maps the target's memory: the pages that it marked are read again, and
/// a target on another page is not (card #3215). Stop G3120: the same where the
/// marks are in the memory of the card.
#[test]
fn a_store_by_address_between_two_jobs_is_seen() {
    for own in [false, true] {
        a_store_between_two_jobs_is_seen(own);
    }
}

fn a_store_between_two_jobs_is_seen(own: bool) {
    const OTHER: u32 = fuzzing::VM_SLOT + 1;
    let (scene, lists) = compute_scene(memfd_memory(), &["linear"]);
    let memory = scene.memory.clone();
    // The same pages in a second context, by a top table of its own.
    let top = fuzzing::RAM + fuzzing::RAM_BYTES as u64 - PAGE;
    let mut table = vec![0u8; PAGE as usize];
    memory
        .read_slice(&mut table, GuestAddress(fuzzing::USER_L2))
        .unwrap();
    memory.write_slice(&table, GuestAddress(top)).unwrap();
    let ttb = top | 1 | (u64::from(OTHER) << 48);
    let at = GuestAddress(fuzzing::TTBS + u64::from(OTHER) * 16);
    memory.write_obj(ttb, at).unwrap();

    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([200, 1, 1], [64, 1, 1]).barrier().terminate();
    put_stream(&scene, s.words.clone(), &[(a, lists[0])]);

    let watch = Watch::on(&memory);
    let mut renderer = VulkanRenderer::new(memory.clone(), node());
    assert!(renderer.watch_slot().set(watch).is_ok());
    if open(&mut renderer).is_none() {
        return;
    }
    renderer.own_memory(own);
    let mut users = UserVm::new(memory.clone(), fuzzing::TTBS);
    let layout = Layout::Linear { stride: 64 };
    let target = Target::plain(0, Format::Rgba8Unorm, layout, 16, 16, OUT_VA);
    let word = OUT_VA + PAGE;
    let far = Target {
        address: word + WATCH_PAGE,
        ..target
    };
    let held = || {
        let mut bytes = vec![0u8; target.span()];
        let at = GuestAddress(out_phys(OUT_VA));
        memory.read_slice(&mut bytes, at).unwrap();
        bytes
    };
    let mut draw_on = |renderer: &mut VulkanRenderer, target: Target| {
        let before = renderer.target_counts().unwrap().read;
        users.begin_job(OTHER).unwrap();
        let program = Program::Test { word };
        renderer
            .render_with(&mut users, OTHER, &[target], program)
            .unwrap();
        renderer.target_counts().unwrap().read - before
    };
    let mut draw = |renderer: &mut VulkanRenderer| {
        draw_on(renderer, target);
        held()
    };
    let drawn = draw(&mut renderer);
    assert!(draw(&mut renderer) == drawn);
    let mut kernels = UserVm::new(memory.clone(), fuzzing::TTBS);
    kernels.begin_job(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut kernels).unwrap();
    assert!(held() != drawn, "the kernel stored into the target");
    assert!(draw(&mut renderer) == drawn, "the kernel's words stayed");
    assert_eq!(renderer.target_counts().unwrap().loaded, 1);

    // Until the model's own store of each is read.
    for target in [far, far, target] {
        draw_on(&mut renderer, target);
    }
    renderer.run(&compute_job(), &mut kernels).unwrap();
    assert_eq!(draw_on(&mut renderer, far), 0, "no store reached it");
    let read = draw_on(&mut renderer, target);
    assert_eq!(read, target.span() as u64, "the kernel stored into it");
    assert!(held() == drawn, "the kernel's words stayed");

    let pages = renderer.stored_before_a_new_table(&compute_job(), &mut kernels);
    assert_eq!(pages, [out_phys(OUT_VA)]);
    assert_eq!(renderer.copied_marks() > 0, own);
}

/// Two contexts draw into the same memory by turns: the write-back of each is
/// one that the other sees.
#[test]
fn a_write_back_of_another_context_is_seen() {
    const OTHER: u32 = SLOT + 1;
    let Some(mut b) = Bench::new() else { return };
    // A top table of its own, a page that `guest` leaves free.
    let top = TTBS + 8 * PAGE;
    let mut table = vec![0u8; PAGE as usize];
    b.memory
        .read_slice(&mut table, GuestAddress(TTBS + PAGE))
        .unwrap();
    b.memory.write_slice(&table, GuestAddress(top)).unwrap();
    let ttb = top | 1 | (u64::from(OTHER) << 48);
    let at = GuestAddress(TTBS + u64::from(OTHER) * 16);
    b.memory.write_obj(ttb, at).unwrap();
    let target = small();
    let (_, one) = b.draw(&target, 1 << 24);
    let mut two = Vec::new();
    for turn in 0..3 {
        let at = GuestAddress(phys(WORD));
        b.memory.write_obj(2u32 << 24, at).unwrap();
        let program = Program::Test { word: WORD };
        let counts = b.run(OTHER, &target, program);
        assert_eq!(counts.loaded, u64::from(turn == 0), "its own target");
        let bytes = read(&b.memory, target.span());
        assert!(bytes != one);
        assert!(turn == 0 || bytes == two, "turn {turn}");
        two = bytes;
        assert!(b.draw(&target, 1 << 24).1 == one, "turn {turn}");
    }
}

/// The page tables put a page of the target elsewhere: it is read whole from
/// there, and its pixels land there.
#[test]
fn a_page_of_a_target_that_moves_is_seen() {
    let Some(mut b) = Bench::new() else { return };
    let target = small();
    let (_, drawn) = b.draw(&target, 3);
    b.draw(&target, 3);
    let entry = GuestAddress(TTBS + 3 * PAGE + ((VA >> 14) & 0x7ff) * 8);
    let new = phys(VA + 100 * PAGE);
    assert_eq!(b.memory.read_obj::<u64>(entry).unwrap(), phys(VA) | 3);
    b.memory.write_obj(new | 3, entry).unwrap();
    let (counts, _) = b.draw(&target, 3);
    assert_eq!((counts.loaded, counts.taken), (1, 0));
    let mut moved = vec![0u8; PAGE as usize];
    b.memory.read_slice(&mut moved, GuestAddress(new)).unwrap();
    assert!(moved == drawn[..PAGE as usize], "the pixels are elsewhere");
}

/// A reset, which a restored snapshot and the power domain going off make
/// too, drops every target: guest memory changed with no watch to say so.
#[test]
fn a_reset_drops_every_target() {
    let Some(mut b) = Bench::new() else { return };
    let target = small();
    let (_, drawn) = b.draw(&target, 9);
    b.draw(&target, 9);
    write_unseen(&b.memory, phys(VA), &[0xc3; 4096]);
    b.renderer.reset();
    let (counts, after) = b.draw(&target, 9);
    assert_eq!((counts.loaded, counts.taken), (1, 0));
    assert!(after == drawn, "the bytes of the restore stayed");
}

/// Without a watch nothing is kept, and a job that fails keeps nothing.
#[test]
fn nothing_is_kept_without_a_watch_or_after_a_job_that_failed() {
    let Some(mut b) = Bench::new() else { return };
    let target = small();
    let (_, drawn) = b.draw(&target, 5);
    // The second target is on pages that no table maps.
    let mut nowhere = target;
    (nowhere.index, nowhere.address) = (1, VA + (64 << 20));
    b.users.begin_job(SLOT).unwrap();
    let both = [target, nowhere];
    b.renderer.preserve(&mut b.users, SLOT, &both).unwrap_err();
    let (counts, after) = b.draw(&target, 5);
    assert_eq!((counts.loaded, counts.taken), (1, 0));
    assert!(after == drawn);

    let mut none = VulkanRenderer::new(b.memory.clone(), node());
    open(&mut none).unwrap();
    for _ in 0..2 {
        b.users.begin_job(SLOT).unwrap();
        none.preserve(&mut b.users, SLOT, &[target]).unwrap();
    }
    let counts = none.target_counts().unwrap();
    assert_eq!((counts.loaded, counts.taken), (2, 0));
}

/// The forms of a target: linear, tiled, two planes, half floats, compressed,
/// and the mean of the samples of a pass.
fn forms() -> Vec<(&'static str, Target)> {
    let mut planes = tiled(Format::Bgr10A8Planes, 130, 70);
    let mut whole = tiled(Format::Bgra8Unorm, 130, 70);
    let mut large_planes = large(Format::Bgr10A8Planes);
    let plane = 512 * 4 * 160u64;
    large_planes.view.alpha_plane = Some(VA + plane.next_multiple_of(PAGE));
    planes.view.alpha_plane = Some(VA + (whole.span() as u64).next_multiple_of(PAGE));
    whole.view.meta = Some(VA + whole.span() as u64);
    let mut resolved = small();
    resolved.view.resolve = Some(4);
    let strip = Layout::Linear { stride: 832 };
    vec![
        (
            "linear",
            Target::plain(0, Format::Rgba8Unorm, strip, 200, 50, VA + 128),
        ),
        ("tiled", small()),
        ("two planes", planes),
        ("half floats", tiled(Format::Rgba16Float, 90, 100)),
        ("compressed", whole),
        ("resolved", resolved),
        // Card #3205: the device finds the rows of these.
        ("large", large(Format::Bgra8Unorm)),
        ("large, two planes", large_planes),
        ("large, half floats", large(Format::Rgba16Float)),
    ]
}

/// The bytes from [`VA`] through the last of `target`, and where its texels
/// end.
fn reach(target: &Target) -> (usize, usize) {
    let last = target.planes().pop().unwrap();
    let texels = (last.address - VA) as usize + last.span();
    (texels + target.meta_bytes(), texels)
}

/// Jobs and writes in a seeded order over each form: after every job guest
/// memory holds, byte for byte, what a renderer that keeps nothing leaves.
#[test]
fn kept_targets_leave_the_bytes_that_a_renderer_without_them_leaves() {
    let Some(mut kept) = Bench::new() else { return };
    let (memory, mut users) = guest();
    let mut fresh = VulkanRenderer::new(memory.clone(), node());
    open(&mut fresh).unwrap();
    let mut seed = 0x3169u32;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for (what, target) in forms() {
        let (len, texels) = reach(&target);
        let compressed = target.view.meta.is_some();
        let solid = target::solid_tile_word(4).unwrap().to_le_bytes();
        // No half that is a NaN, whose bits a host may change.
        let start: Vec<u8> = (0..texels).map(|_| random(0x3c) as u8).collect();
        let start = [start, vec![0; len - texels]].concat();
        for memory in [&kept.memory, &memory] {
            write(memory, &start);
        }
        let mut taken = 0;
        for step in 0..60 {
            for _ in 0..random(3) {
                let (at, bytes) = if compressed && random(2) == 0 {
                    (texels + random((len - texels) / 8) * 8, solid.to_vec())
                } else {
                    let n = 1 + random(600);
                    let byte = random(0x3c) as u8;
                    (random(texels - n), vec![byte; n])
                };
                // Byte by byte: a run may cross into a page elsewhere.
                for (n, byte) in bytes.iter().enumerate() {
                    let at = GuestAddress(phys(VA + (at + n) as u64));
                    for memory in [&kept.memory, &memory] {
                        memory.write_obj(*byte, at).unwrap();
                    }
                }
            }
            let word = random(3) as u32 * 0x0110_0200;
            // The test shader draws no pass of several samples; without it the
            // pass stores the mean of its cleared samples.
            let program = match random(2) {
                _ if target.view.resolve.is_some() => Program::Preserve,
                0 => Program::Preserve,
                _ => Program::Test { word: WORD },
            };
            for memory in [&kept.memory, &memory] {
                let at = GuestAddress(phys(WORD));
                memory.write_obj(word, at).unwrap();
            }
            let counts = kept.run(SLOT, &target, program);
            taken += counts.taken;
            users.begin_job(SLOT).unwrap();
            fresh
                .render_with(&mut users, SLOT, &[target], program)
                .unwrap();
            let (a, b) = (read(&kept.memory, len), read(&memory, len));
            let differs = a.iter().zip(&b).position(|(a, b)| a != b);
            assert_eq!(differs, None, "{what}: step {step}");
        }
        assert!(taken > 10, "{what}: taken {taken} times");
    }
}

/// Each cache gets every page of the one log, whichever asks first.
#[test]
fn each_reader_of_the_page_log_gets_every_page() {
    let watch = Arc::new(Watch::default());
    let log = PageLog::new(watch.clone());
    let (textures, targets) = (log.of(Reader::Textures), log.of(Reader::Targets));
    assert!(textures.arm(0, 3 * WATCH_PAGE));
    watch.written(0, 1);
    assert_eq!(textures.take(), [0]);
    watch.written(WATCH_PAGE, 1);
    assert_eq!(targets.take(), [0, WATCH_PAGE]);
    assert!(targets.take().is_empty());
    assert_eq!(textures.take(), [WATCH_PAGE]);
}

/// GR8: a page waits once for a reader that does not ask, however often the
/// other one takes it out of the log and arms it again.
#[test]
fn a_page_waits_once_for_a_reader_that_does_not_ask() {
    let watch = Arc::new(Watch::default());
    let log = PageLog::new(watch.clone());
    for (asks, other) in [
        (Reader::Targets, Reader::Textures),
        (Reader::Textures, Reader::Targets),
    ] {
        log.of(other).take();
        for _ in 0..100 {
            assert!(log.of(asks).arm(0, 3 * WATCH_PAGE));
            watch.written(0, 3 * WATCH_PAGE);
            assert_eq!(log.of(asks).take().len(), 3);
            assert_eq!(log.waiting(other), 3, "{other:?}");
        }
        assert_eq!(log.of(other).take(), [0, WATCH_PAGE, 2 * WATCH_PAGE]);
    }
}

/// GR8: a kept target that no job takes holds each of its pages once, however
/// often a target that shares them arms them again.
#[test]
fn a_target_that_no_job_takes_holds_each_stale_page_once() {
    let (memory, mut users) = guest();
    let watch = Watch::on(&memory);
    let mut list = KeptTargets::default();
    let mut counts = Counts::default();
    users.begin_job(SLOT).unwrap();
    let kept = Kept::load(
        &mut users,
        SLOT,
        watch.as_ref(),
        &small(),
        false,
        &mut counts,
    );
    list.keep(kept.unwrap(), (), 0);
    for _ in 0..100 {
        assert!(watch.arm(phys(VA), WATCH_PAGE));
        memory.write_obj(1u32, GuestAddress(phys(VA))).unwrap();
        list.sync(watch.as_ref());
        assert_eq!(list.stale(), 1);
    }
}

/// Card #3181: a target that jobs take again and again has its pages counted
/// once. A write into it is still seen, a page that two targets share stays
/// until both are gone, and nothing is left of a target that goes.
#[test]
fn the_pages_of_a_kept_target_are_counted_once() {
    let (memory, mut users) = guest();
    let watch = Watch::on(&memory);
    let mut list = KeptTargets::default();
    let mut counts = Counts::default();
    let layout = Layout::Linear { stride: 64 };
    // Two targets of 64 rows, a page of guest memory each, and the second
    // starts in the page of the first.
    let of = |n: u64| Target::plain(0, Format::Rgba8Unorm, layout, 16, 64, VA + n * 2048);
    users.begin_job(SLOT).unwrap();
    let context = users.ttb0(SLOT).unwrap();
    for n in 0..2 {
        let kept = Kept::load(&mut users, SLOT, watch.as_ref(), &of(n), false, &mut counts);
        list.keep(kept.unwrap(), n, 0);
    }
    let pages = list.pages().clone();
    let first = phys(VA) / WATCH_PAGE * WATCH_PAGE;
    assert_eq!((pages.len(), pages[&first]), (2, 2), "one page is shared");
    let counted = list.counts.pages;
    assert_eq!(counted, 3);
    assert!(list.holds(&[(0, 8), (first + WATCH_PAGE - 8, 8)]));
    assert!(!list.holds(&[(first + 4 * WATCH_PAGE, 64)]));

    for _ in 0..100 {
        let (kept, buffer) = list.take(context, &of(0)).unwrap();
        list.keep(kept, buffer, 0);
    }
    assert_eq!(list.counts.pages, counted, "no page is counted again");
    assert_eq!(*list.pages(), pages);

    assert!(watch.arm(first, WATCH_PAGE));
    memory.write_obj(1u32, GuestAddress(first)).unwrap();
    list.sync(watch.as_ref());
    assert_eq!(list.stale(), 2, "the write is seen for both");

    let (gone, _) = list.take(context, &of(0)).unwrap();
    list.forget(gone);
    assert_eq!(list.pages()[&first], 1, "the second target still has it");
    let (gone, _) = list.take(context, &of(1)).unwrap();
    list.forget(gone);
    assert!(list.pages().is_empty());
}

/// Card #3215: the stale pages of a target are armed with one call, however
/// they lie, and pages that follow one another as one range. Each page of the
/// call that is written after it is seen again.
#[test]
fn the_stale_pages_of_a_target_are_armed_with_one_call() {
    let (memory, mut users) = guest();
    let watch = Watch::on(&memory);
    let mut list = KeptTargets::default();
    let mut counts = Counts::default();
    // 1024 rows of 64 bytes: 16 pages of the watch.
    let layout = Layout::Linear { stride: 64 };
    let target = Target::plain(0, Format::Rgba8Unorm, layout, 16, 1024, VA);
    users.begin_job(SLOT).unwrap();
    let context = users.ttb0(SLOT).unwrap();
    let kept = Kept::load(
        &mut users,
        SLOT,
        watch.as_ref(),
        &target,
        false,
        &mut counts,
    );
    list.keep(kept.unwrap(), 0, 0);
    let page = |n: u64| phys(VA + n * WATCH_PAGE);
    for round in 1..3u8 {
        for n in [1, 5, 6, 11] {
            let bytes = GuestAddress(page(n) + 8);
            memory.write_slice(&[round; 4], bytes).unwrap();
        }
        list.sync(watch.as_ref());
        assert_eq!(list.stale(), 4, "round {round}");
        watch.calls.lock().unwrap().clear();
        let (mut kept, buffer) = list.take(context, &target).unwrap();
        kept.refresh(&mut users, SLOT, watch.as_ref(), &mut counts)
            .unwrap();
        list.keep(kept, buffer, 0);
        assert_eq!(
            *watch.calls.lock().unwrap(),
            [vec![
                (page(1), WATCH_PAGE),
                (page(5), 2 * WATCH_PAGE),
                (page(11), WATCH_PAGE)
            ]],
            "round {round}"
        );
    }
}

/// The list has a limit: the target used longest ago goes, and its buffer is
/// given back.
#[test]
fn the_target_used_longest_ago_goes_first() {
    let (memory, mut users) = guest();
    let watch = Watch::on(&memory);
    let mut list = KeptTargets::default();
    let mut counts = Counts::default();
    let of = |n: u64| {
        let layout = Layout::Linear { stride: 64 };
        Target::plain(0, Format::Rgba8Unorm, layout, 16, 1, VA + n * PAGE)
    };
    let mut gone = Vec::new();
    for n in 0..MAX_KEPT_TARGETS as u64 + 2 {
        users.begin_job(SLOT).unwrap();
        let kept = Kept::load(&mut users, SLOT, watch.as_ref(), &of(n), false, &mut counts);
        gone.extend(list.keep(kept.unwrap(), n, 0));
    }
    assert_eq!((gone, list.len()), (vec![0, 1], MAX_KEPT_TARGETS));
    let context = users.ttb0(SLOT).unwrap();
    assert!(list.take(context, &of(1)).is_none());
    assert_eq!(list.take(context, &of(2)).unwrap().1, 2);
    assert!(list.take(context + 1, &of(3)).is_none());
    assert_eq!(list.clear().len(), MAX_KEPT_TARGETS - 1);
}

/// A target whose changed rows the device finds: 512 by 160 pixels, just over
/// the least bytes.
fn large(format: Format) -> Target {
    let target = tiled(format, 512, 160);
    assert!(stays_on_device(&target, STAYS_FROM_BYTES));
    target
}

/// Card #3205: a job changes one byte, the last one of a row, and the device
/// finds that texel and no other: its bytes alone are stored. The test shader
/// draws the same picture each time, so only that byte is another after the
/// job.
#[test]
fn a_changed_last_byte_of_a_row_is_found() {
    let Some(mut b) = Bench::new() else { return };
    let stride = 512 * 4;
    let target = Target::plain(
        0,
        Format::Rgba8Unorm,
        Layout::Linear { stride },
        512,
        160,
        VA,
    );
    assert!(stays_on_device(&target, STAYS_FROM_BYTES));
    let (_, drawn) = b.draw(&target, 0x1122_3344);
    let (quiet, _) = b.draw(&target, 0x1122_3344);
    assert_eq!((quiet.found, quiet.written), (1, 0), "no row changed");
    for row in [0, 1, 77, 158, 159] {
        let last = (row + 1) * stride as usize - 1;
        let at = GuestAddress(phys(VA + last as u64));
        b.memory.write_obj(drawn[last] ^ 1, at).unwrap();
        let (counts, after) = b.draw(&target, 0x1122_3344);
        assert_eq!((counts.found, counts.written), (1, 4), "row {row}");
        assert!(after == drawn, "row {row} is in guest memory");
    }
}

/// Card #3205: a target of several samples, one that takes a mean and a
/// compressed one go back whole, and so does a small one.
#[test]
fn a_target_with_samples_and_a_compressed_one_go_back_whole() {
    let mut samples = large(Format::Bgra8Unorm);
    samples.view.samples = 4;
    assert!(!stays_on_device(&samples, STAYS_FROM_BYTES));
    assert!(!stays_on_device(&small(), STAYS_FROM_BYTES));
    let mut resolved = large(Format::Bgra8Unorm);
    resolved.view.resolve = Some(4);
    let mut compressed = large(Format::Bgra8Unorm);
    compressed.view.meta = Some(VA + (compressed.span() as u64).next_multiple_of(PAGE));
    let Some(mut b) = Bench::new() else { return };
    for (what, target, found) in [
        ("plain", large(Format::Bgra8Unorm), 1),
        ("resolved", resolved, 0),
        ("compressed", compressed, 0),
    ] {
        assert_eq!(
            stays_on_device(&target, STAYS_FROM_BYTES),
            found == 1,
            "{what}"
        );
        for _ in 0..2 {
            let counts = b.run(SLOT, &target, Program::Preserve);
            assert_eq!(counts.found, found, "{what}");
        }
    }
}

/// Card #3205: the image of a target stays on the device. A quiet job copies
/// nothing into it, a write of the guest between two jobs brings in its rows
/// and no more, and a reset, which a restored snapshot makes too, drops it. The
/// job draws nothing: it stores what its image holds, so a row that was not
/// brought in would put the old bytes back.
#[test]
fn the_image_of_a_target_stays_and_takes_what_the_guest_wrote() {
    let Some(mut b) = Bench::new() else { return };
    let stride = 512 * 4;
    let layout = Layout::Linear { stride };
    let target = Target::plain(0, Format::Rgba8Unorm, layout, 512, 160, VA);
    let whole = target.packed_size() as u64;
    let image: Vec<u8> = (0..target.span())
        .map(|n| (n * 7 + n / 911) as u8)
        .collect();
    write(&b.memory, &image);
    let first = b.run(SLOT, &target, Program::Preserve);
    assert_eq!((first.images, first.uploaded), (1, whole));
    let quiet = b.run(SLOT, &target, Program::Preserve);
    assert_eq!((quiet.images, quiet.uploaded, quiet.written), (0, 0, 0));
    // The last byte of row 9, all of row 80, and a run over rows 158 and 159.
    let mut want = image;
    for (at, len, rows) in [
        (10 * 2048 - 1, 1, 1),
        (80 * 2048, 2048, 1),
        (159 * 2048 - 5, 9, 2),
    ] {
        want[at..at + len].fill(0xa7);
        let to = GuestAddress(phys(VA + at as u64));
        b.memory.write_slice(&want[at..at + len], to).unwrap();
        let seen = b.run(SLOT, &target, Program::Preserve);
        // A page of the watch has two rows.
        let page = 2 * u64::from(stride);
        assert!(
            seen.images == 0
                && seen.uploaded >= rows * u64::from(stride)
                && seen.uploaded <= rows * page,
            "{at}: {seen:?}"
        );
        assert!(
            read(&b.memory, target.span()) == want,
            "{at}: the write is lost"
        );
    }
    // What the job draws is in the image too: the next one stores it again.
    let (drawn, bytes) = b.draw(&target, 5);
    assert_eq!((drawn.images, drawn.uploaded), (0, 0));
    let after = b.run(SLOT, &target, Program::Preserve);
    assert_eq!((after.images, after.uploaded, after.written), (0, 0, 0));
    assert!(read(&b.memory, target.span()) == bytes);
    write_unseen(&b.memory, phys(VA), &[0xc3; 4096]);
    b.renderer.reset();
    let reset = b.run(SLOT, &target, Program::Preserve);
    assert_eq!((reset.images, reset.uploaded), (1, whole));
    assert!(read(&b.memory, 4096) == [0xc3; 4096]);
}

/// Card #3205: the page tables put a page of a target elsewhere: its image
/// takes the bytes of there. The job draws nothing, so an image that stayed as
/// it was would put the old ones there.
#[test]
fn the_image_of_a_target_that_moves_is_loaded_whole() {
    let Some(mut b) = Bench::new() else { return };
    let target = large(Format::Rgba8Unorm);
    write(&b.memory, &vec![0x51; target.span()]);
    b.run(SLOT, &target, Program::Preserve);
    let entry = GuestAddress(TTBS + 3 * PAGE + ((VA >> 14) & 0x7ff) * 8);
    let new = phys(VA + 100 * PAGE);
    let there = vec![0xa7; PAGE as usize];
    b.memory.write_slice(&there, GuestAddress(new)).unwrap();
    b.memory.write_obj(new | 3, entry).unwrap();
    let counts = b.run(SLOT, &target, Program::Preserve);
    let whole = target.packed_size() as u64;
    assert_eq!((counts.images, counts.uploaded), (0, whole));
    let mut after = vec![0u8; PAGE as usize];
    b.memory.read_slice(&mut after, GuestAddress(new)).unwrap();
    assert!(after == there, "the old bytes are there");
}

/// Card #3205: guest memory rounds what a job drew into a target of fewer bits
/// than its host form. The next job loads the rounded rows, as a job that
/// copies the whole target in does, and the one after it nothing.
#[test]
fn rows_that_guest_memory_rounds_are_loaded_again() {
    let Some(mut b) = Bench::new() else { return };
    let mut target = large(Format::Bgr10A8Planes);
    let plane = 512 * 4 * 160u64;
    target.view.alpha_plane = Some(VA + plane.next_multiple_of(PAGE));
    b.draw(&target, 0x1122_3344);
    let next = b.run(SLOT, &target, Program::Preserve);
    assert!(next.uploaded > 0, "the image kept what was drawn");
    let quiet = b.run(SLOT, &target, Program::Preserve);
    assert_eq!((quiet.uploaded, quiet.written), (0, 0));
}

/// Card #3205: a job changes two texels of some rows of a target that is wide:
/// those texels and the ones between them are stored, and nothing else of the
/// row, in the plain layout and in tiles.
#[test]
fn the_texels_between_the_first_and_the_last_changed_one_are_stored() {
    let Some(mut b) = Bench::new() else { return };
    let mut target = large(Format::Rgba8Unorm);
    for layout in [Layout::Linear { stride: 512 * 4 }, Layout::GpuTiled] {
        target.layout = layout;
        let rows = target.rows();
        let (_, drawn) = b.draw(&target, 0x1122_3344);
        for (row, first, last) in [(0, 0, 0), (77, 100, 163), (78, 5, 511), (159, 511, 511)] {
            for x in [first, last] {
                let at = rows.guest(row, x..x + 1).start;
                let to = GuestAddress(phys(VA + at as u64));
                b.memory.write_obj(drawn[at] ^ 1, to).unwrap();
            }
            let (counts, after) = b.draw(&target, 0x1122_3344);
            assert!(after == drawn, "{layout:?}: row {row} is in guest memory");
            // In tiles the pages of the watch that change are stored whole.
            let most = rows.guest(row, first..last + 1).len() as u64;
            assert!(
                (4..=most).contains(&counts.written),
                "{layout:?}: row {row}: {} of {most}",
                counts.written
            );
        }
    }
}

/// G3022: a target of many changed texels is stored in bands, each on a thread.
/// Guest memory, the host form and the rounded rows are those of the same rows
/// stored a few at a time, which one thread does, in each layout.
#[test]
fn a_store_in_bands_leaves_what_one_thread_leaves() {
    let noise = |seed: u32, len: usize| -> Vec<u8> {
        let of = |n: u32| (n ^ seed).wrapping_mul(0x9e37_79b1).rotate_left(13);
        (0..len as u32).map(|n| (of(n / 3) >> 8) as u8).collect()
    };
    for (what, target) in measured() {
        let whole = 0..target.width as usize;
        let rows = target.height as usize;
        let mut left = Vec::new();
        for at_once in [rows, 64] {
            let (memory, mut users) = guest();
            write(&memory, &noise(1, 24 << 20));
            let watch = Watch::on(&memory);
            let mut counts = Counts::default();
            let mut kept =
                Kept::load(&mut users, SLOT, &*watch, &target, false, &mut counts).unwrap();
            // The first store of a compressed target is of every row.
            let mut drawn = noise(2, kept.packed().len());
            kept.store(&mut users, SLOT, &mut drawn, None, &mut counts)
                .unwrap();
            let mut drawn = noise(3, kept.packed().len());
            let mut rounded = Vec::new();
            let all: Vec<Span> = (0..rows).map(|n| (n, whole.clone())).collect();
            for some in all.chunks(at_once) {
                let some = Some(some.to_vec());
                let stored = kept
                    .store(&mut users, SLOT, &mut drawn, some, &mut counts)
                    .unwrap();
                rounded.extend(stored.rounded);
            }
            assert!(drawn == kept.packed(), "{what}: the job sees what is kept");
            let again = Kept::load(&mut users, SLOT, &*watch, &target, false, &mut counts).unwrap();
            assert!(again.packed() == kept.packed(), "{what}: a load gives it");
            left.push((read(&memory, 24 << 20), drawn, rounded));
        }
        assert!(left[0] == left[1], "{what}: the bands leave other bytes");
    }
}

/// G3022: no byte of guest memory is in two bands, and a target of the size of
/// a wallpaper has as many bands as threads.
#[test]
fn the_bands_of_a_store_share_no_byte() {
    let tiled = tiled(Format::Rgba16Float, 4096, 2560);
    let strip = Layout::Linear { stride: 4096 * 8 };
    let linear = Target::plain(0, Format::Rgba16Float, strip, 4096, 2560, VA);
    for target in [tiled, linear] {
        let rows = target.rows();
        let spans: Vec<Span> = (0..2560).map(|n| (n, 0..4096)).collect();
        let cuts = bands(&spans, apart(&[(&target, &rows)], &spans), 8);
        assert_eq!(cuts.len(), 8, "{:?}", target.layout);
        let mut end = 0;
        let mut next = 0;
        for cut in cuts {
            assert_eq!(cut.start, next);
            next = cut.end;
            let of = spans[cut].iter().map(|(n, at)| rows.guest(*n, at.clone()));
            let (from, to) = of.fold((usize::MAX, 0), |(a, b), r| (a.min(r.start), b.max(r.end)));
            assert!(from >= end, "{:?}", target.layout);
            end = to;
        }
        assert_eq!(next, spans.len());
        // A small change is one band.
        assert_eq!(bands(&spans[..16], |_| true, 8).len(), 1);
    }
}
