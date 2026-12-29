//! The images of a compute job at the size of a desktop (card #3001): what
//! each part of a job costs, and that a job gives the bytes in guest memory
//! that a renderer which has kept nothing gives.
//!
//! The kernel is Mesa's `read_write` of `vmlab-hv-agx/tests/corpus/img.jsonl`:
//! each thread loads the texel at its position, and stores twice that plus
//! (x, y, 0.5, 1). The sizes of the image and of the launch are those that the
//! renderer's own time log gave: they are structural numbers and come from no
//! file of a guest.

use vm_memory::{Bytes, GuestAddress};

use super::cdm_tests::{Stream, img_program};
use super::fuzzing::{self, Scene};
use super::image::{WrittenImage, encode_pbe};
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::queue::{self, Renderer};
use super::render_tests::{
    CS_USC, OUT_L0, OUT_VA, compute_job, compute_scene, memfd_memory, node, open, put_stream,
};
use super::target;
use super::texture::{Dimension, Texture, encode_texture};
use super::uat::{self, UserVm};
use super::vulkan::{KernelParts, MAX_KEPT_IMAGES, VulkanRenderer};

/// The image's VA, and the RAM behind it: its pages in reverse order, so that
/// no two of them are adjacent.
pub(super) const IMAGE_VA: u64 = OUT_VA + 64 * uat::PAGE;
const IMAGE_BACKING: u64 = fuzzing::RAM + 0x120_0000;
pub(super) const IMAGE_PAGES: u64 = 1100;

fn image_phys(va: u64) -> u64 {
    let page = (va - IMAGE_VA) / uat::PAGE;
    IMAGE_BACKING + (IMAGE_PAGES - 1 - page) * uat::PAGE + va % uat::PAGE
}

/// A pattern whose neighbouring bytes differ and that holds no half that is
/// a NaN, whose bits a host may change.
pub(super) fn pattern(len: usize, seed: u32) -> Vec<u8> {
    (0..len)
        .map(|n| ((n as u32 ^ seed).wrapping_mul(0x9e37_79b1) >> 24) as u8 & 0x3b)
        .collect()
}

/// A compute job of one launch that loads and stores one image.
pub(super) struct Job {
    pub(super) scene: Scene,
    users: UserVm,
    pub(super) tree: Miptree,
    pub(super) image: WrittenImage,
}

impl Job {
    /// An image of `bytes` a pixel, 4 (rgba8) or 8 (rgba16f).
    fn new(tiling: Tiling, bytes: u32, width: u32, height: u32) -> Self {
        let shape = Shape {
            tiling,
            element: Element::pixel(bytes),
            width,
            height,
            layers: 1,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: match tiling {
                Tiling::Linear => (width * bytes).next_multiple_of(16) + 64,
                _ => 0,
            },
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        };
        let (channels, kind) = match bytes {
            4 => (0x28, 0),
            8 => (0x32, 4),
            n => panic!("{n} bytes a pixel"),
        };
        let image = WrittenImage {
            dimension: Dimension::D2,
            channels,
            kind,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            level: 0,
            address: IMAGE_VA,
            shape,
        };
        let job = Self::of(image);
        job.view(&image);
        job.program(img_program("read_write"), 2);
        job.launch([256, 512, 1]);
        job
    }

    /// Guest memory with `image` in it, a pattern in all its bytes, and no
    /// kernel.
    pub(super) fn of(image: WrittenImage) -> Self {
        Self::in_memory(memfd_memory(), IMAGE_PAGES, image_phys, image)
    }

    /// [`Job::of`] in `memory`, the `pages` of the image where `phys` says.
    fn in_memory(
        memory: crate::GuestMemory,
        pages: u64,
        phys: impl Fn(u64) -> u64,
        image: WrittenImage,
    ) -> Self {
        let (scene, _) = compute_scene(memory, &[]);
        let index = |va: u64, level: u32| (va >> (14 + 11 * level)) & 0x7ff;
        let first = index(OUT_VA, 1);
        for page in 0..pages {
            let va = IMAGE_VA + page * uat::PAGE;
            // The tables after `OUT`'s own are at the end of the first 64 MiB.
            let table = match index(va, 1) - first {
                0 => OUT_L0,
                n => fuzzing::RAM + fuzzing::RAM_BYTES as u64 - n * uat::PAGE,
            };
            let entries = [
                (OUT_L0 - uat::PAGE + index(va, 1) * 8, table | 3),
                (table + index(va, 0) * 8, phys(va) | 3 | (1 << 10)),
            ];
            for (at, entry) in entries {
                scene.memory.write_obj(entry, GuestAddress(at)).unwrap();
            }
        }
        let tree = image.miptree().unwrap();
        assert!(tree.size <= pages * uat::PAGE);
        let users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        let job = Self {
            scene,
            users,
            tree,
            image,
        };
        job.write(0, &pattern(job.tree.size as usize, 0));
        job
    }

    /// Make `code`, its main part at `main`, the kernel: its `slots` state
    /// slots are the descriptors in `OUT`'s second page.
    pub(super) fn program(&self, (code, main): (Vec<u8>, u64), slots: u32) {
        let code_va = CS_USC + 0x40;
        let mut list = vec![target::usc::SHADER, 0];
        list.extend(((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend(target::encode_texture_word(0, slots, OUT_VA + uat::PAGE));
        list.extend([target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend([target::usc::NO_PRESHADER, 0]);
        self.write_user(CS_USC, &list);
        self.write_user(code_va, &code);
    }

    /// Make `image` the one that the kernel loads and stores: image 0 of the
    /// GL driver, its texture descriptor at slot 0 and its PBE descriptor at
    /// slot 1, in `OUT`'s second page.
    pub(super) fn view(&self, image: &WrittenImage) {
        self.write_user(OUT_VA + uat::PAGE, &Self::descriptors(image));
    }

    /// The texture descriptor of `image` and its PBE descriptor.
    pub(super) fn descriptors(image: &WrittenImage) -> Vec<u8> {
        let texture = encode_texture(&Texture {
            dimension: image.dimension,
            channels: image.channels,
            kind: image.kind,
            swizzle: image.swizzle,
            srgb: false,
            first_level: image.level,
            last_level: image.level,
            address: image.address,
            acceleration: None,
            sparse: false,
            shape: image.shape,
        });
        [texture, encode_pbe(image)].concat()
    }

    /// Write `bytes` at `va` of the job's context.
    pub(super) fn write_user(&self, va: u64, bytes: &[u8]) {
        let mut users = UserVm::new(self.scene.memory.clone(), fuzzing::TTBS);
        users.write(fuzzing::VM_SLOT, va, bytes).unwrap();
    }

    /// The threads of the launch, in groups of 8 by 8.
    fn launch(&self, threads: [u32; 3]) {
        self.launch_in(threads, [8, 8, 1]);
    }

    /// The threads of the launch, in groups of `local`.
    pub(super) fn launch_in(&self, threads: [u32; 3], local: [u32; 3]) {
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct(threads, local).barrier().terminate();
        put_stream(&self.scene, s.words.clone(), &[(a, CS_USC - fuzzing::UVA)]);
    }

    /// Write guest memory from byte `at` of the image, as the guest's CPU
    /// does: not through the GPU, and with no word to the renderer.
    pub(super) fn write(&self, at: usize, bytes: &[u8]) {
        self.write_user(IMAGE_VA + at as u64, bytes);
    }

    /// The page tables of a new job of this guest memory.
    pub(super) fn begin(&self) -> UserVm {
        let mut users = UserVm::new(self.scene.memory.clone(), fuzzing::TTBS);
        users.begin_job(fuzzing::VM_SLOT).unwrap();
        users
    }

    /// The image's bytes in guest memory.
    pub(super) fn read(&mut self) -> Vec<u8> {
        self.users.begin_job(fuzzing::VM_SLOT).unwrap();
        let mut out = vec![0u8; self.tree.size as usize];
        self.users
            .read(fuzzing::VM_SLOT, IMAGE_VA, &mut out)
            .unwrap();
        out
    }

    /// A renderer of this job's guest memory, or none where the host has no
    /// device. It records the rows that a kernel writes of every image, and
    /// [`Job::check`] compares it with one that copies all of each (card #3010).
    pub(super) fn renderer(&self) -> Option<VulkanRenderer> {
        let mut renderer = VulkanRenderer::new(self.scene.memory.clone(), node());
        open(&mut renderer)?;
        renderer.record_from(Some(0));
        Some(renderer)
    }

    pub(super) fn run(
        &mut self,
        renderer: &mut VulkanRenderer,
    ) -> (std::time::Duration, KernelParts) {
        let started = std::time::Instant::now();
        self.try_run(renderer).unwrap_or_else(|e| panic!("{e}"));
        (started.elapsed(), renderer.kernel_parts())
    }

    pub(super) fn try_run(&mut self, renderer: &mut VulkanRenderer) -> Result<(), String> {
        self.users.begin_job(fuzzing::VM_SLOT).unwrap();
        let ran = renderer.run(&compute_job(), &mut self.users);
        ran.map_err(|e| e.to_string())
    }

    /// Run the job on `renderer`, and once more on a new one that has kept
    /// nothing and copies the whole image back, from the same guest memory:
    /// both leave the same bytes there.
    pub(super) fn check(&mut self, renderer: &mut VulkanRenderer, what: &str) -> KernelParts {
        let before = self.read();
        let (_, parts) = self.run(renderer);
        let got = self.read();
        self.write(0, &before);
        let mut fresh = self.renderer().unwrap();
        fresh.record_from(None);
        let (_, all) = self.run(&mut fresh);
        assert_eq!(all.kept, 0);
        assert!(all.copied >= parts.copied, "{what}: {all}");
        assert!(
            self.read() == got,
            "{what}: not the bytes of a new renderer"
        );
        assert!(got != before, "{what}: the job changed nothing");
        eprintln!("{what}: {parts}");
        parts
    }
}

/// Guest RAM of `mib` MiB from a memfd, none of it written.
fn ram(mib: usize) -> crate::GuestMemory {
    use std::os::fd::FromRawFd;
    // SAFETY: memfd_create with a NUL-terminated name; the fd is owned by the
    // File from here.
    let file = unsafe {
        let fd = libc::memfd_create(
            c"agx-first".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        );
        assert!(fd >= 0, "memfd_create: {}", std::io::Error::last_os_error());
        std::fs::File::from_raw_fd(fd)
    };
    file.set_len((mib as u64) << 20).unwrap();
    let at = GuestAddress(fuzzing::RAM);
    let file = vm_memory::FileOffset::new(file, 0);
    crate::GuestMemory::from_ranges_with_files([(at, mib << 20, Some(file))]).unwrap()
}

/// The open makes the first submission, so that the first job does not: its
/// time, and that of the next. The time grows with the RAM: run
/// `time_of_the_first_submission` by hand for that.
#[test]
fn the_open_makes_the_first_submission() {
    let mut renderer = VulkanRenderer::new(ram(64), node());
    if open(&mut renderer).is_none() {
        return;
    }
    let (first, again) = renderer.empty_submissions().unwrap();
    assert!(first > 0 && again > 0);
}

/// Card #3698: a kernel with a texture and an image is in the list of pipelines,
/// and another device builds it from there: the job then needs no other one.
#[test]
fn the_list_gives_the_pipeline_of_a_kernel_again() {
    let dir = tempfile::tempdir().unwrap();
    let list = super::shader_list::List::open(dir.path()).unwrap();
    let mut before = Vec::new();
    for filled in [0, 1] {
        let (mut memory, job) = sampling(64);
        let mut renderer = VulkanRenderer::new(memory.scene.memory.clone(), node())
            .with_list(Some(dir.path().into()))
            .lists_all();
        if open(&mut renderer).is_none() {
            return;
        }
        assert_eq!(renderer.wait_for_fill(), filled);
        parts_of(&mut memory, &job, &mut renderer);
        drop(renderer);
        let paths = list.paths();
        assert_eq!(paths.len(), 1);
        assert!(filled == 0 || paths == before);
        before = paths;
    }
}

#[test]
#[ignore = "a measurement, not a check"]
fn time_of_the_first_submission() {
    for mib in [512, 1024, 2048] {
        let mut renderer = VulkanRenderer::new(ram(mib), node());
        if open(&mut renderer).is_none() {
            return;
        }
        let (first, again) = renderer.empty_submissions().unwrap();
        eprintln!(
            "{mib} MiB of RAM: the first submission {} us, the next {} us",
            first / 1000,
            again / 1000
        );
    }
}

/// A job whose kernel samples a texture of `side` by `side` pixels and stores
/// into an image of that size behind it.
fn sampling(side: u32) -> (Job, queue::Job) {
    use super::cdm_tests::{blit_job, blit_main_of, blit_shape};
    let image = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: IMAGE_VA,
        shape: blit_shape(side, 1),
    };
    let memory = Job::of(image);
    let behind = memory.tree.size.next_multiple_of(uat::PAGE);
    assert!(2 * behind <= IMAGE_PAGES * uat::PAGE);
    let main = blit_main_of("2d_array", 0);
    let images = [IMAGE_VA, IMAGE_VA + behind];
    let view = (Dimension::D2Array, 1);
    let local = [32, 32, 1];
    let job = blit_job(&memory.scene, &main, 0x2f, local, images, side, view, true);
    (memory, job)
}

/// The parts of `job`'s time.
fn parts_of(memory: &mut Job, job: &queue::Job, renderer: &mut VulkanRenderer) -> KernelParts {
    memory.users.begin_job(fuzzing::VM_SLOT).unwrap();
    renderer.run(job, &mut memory.users).unwrap();
    renderer.kernel_parts()
}

/// Card #3581: the log of a job says what its textures were and where their
/// time went.
#[test]
fn a_job_tells_what_the_textures_of_its_kernel_took() {
    let (mut memory, job) = sampling(320);
    let Some(mut renderer) = memory.renderer() else {
        return;
    };
    let parts = parts_of(&mut memory, &job, &mut renderer);
    assert_eq!((parts.sampled, parts.sampled_bytes), (1, memory.tree.size));
    let of = parts.sampled_read + parts.sampled_convert + parts.sampled_make;
    assert!(!of.is_zero() && of <= parts.textures, "{parts}");
    let line = parts.to_string();
    let texture = format!("(1 of {} KiB: read", memory.tree.size >> 10);
    assert!(line.contains(&texture), "{line}");
}

/// The textures of G2273 (card #3581): the same job again and again, with a
/// texture of 8 MiB. In one boot the textures of a job took 5.45 s.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_the_textures_of_a_kernel() {
    let (mut memory, job) = sampling(1472);
    let Some(mut renderer) = memory.renderer() else {
        return;
    };
    let started = std::time::Instant::now();
    let mut all: Vec<KernelParts> = Vec::new();
    while started.elapsed() < std::time::Duration::from_secs(40) {
        all.push(parts_of(&mut memory, &job, &mut renderer));
    }
    all.sort_by_key(|parts| parts.textures);
    eprintln!("{} jobs", all.len());
    for (what, parts) in [
        ("the fastest", &all[0]),
        ("the median", &all[all.len() / 2]),
        ("the slowest", &all[all.len() - 1]),
    ] {
        eprintln!("{what}: {parts}");
    }
}

/// The layouts of the image, and its size: past the tiles of a page and past
/// the rows of a band, small enough for a build with no optimisation.
const LAYOUTS: [Tiling; 3] = [Tiling::Gpu, Tiling::Linear, Tiling::Twiddled];
const SIDES: (u32, u32) = (150, 170);

fn small(tiling: Tiling) -> Job {
    let job = Job::new(tiling, 8, SIDES.0, SIDES.1);
    job.launch([64, 48, 1]);
    job
}

/// A second job takes the image that the first left, uploads nothing where no
/// one wrote the image between them, and gives the same bytes.
#[test]
fn a_job_takes_the_image_that_the_job_before_it_left() {
    for tiling in LAYOUTS {
        let mut job = small(tiling);
        let Some(mut renderer) = job.renderer() else {
            return;
        };
        let first = job.check(&mut renderer, "the first job");
        assert_eq!((first.images, first.kept), (1, 0));
        assert_eq!(first.uploaded, job.tree.host_size() as usize);
        for _ in 0..2 {
            let next = job.check(&mut renderer, "a later job");
            assert_eq!((next.images, next.kept, next.uploaded), (1, 1, 0));
            // The 48 rows that the launch writes, and no other.
            assert_eq!(next.stored, 48 * SIDES.0 as usize * 8);
        }
        // A launch of fewer rows stores fewer.
        job.launch([64, 8, 1]);
        let few = job.check(&mut renderer, "a job of 8 rows");
        assert_eq!(few.stored, 8 * SIDES.0 as usize * 8);
        // GD7: nothing is kept across a reset.
        assert_eq!(renderer.kept_images(), Some(1));
        renderer.reset();
        assert_eq!(renderer.kept_images(), Some(0));
        assert_eq!(job.check(&mut renderer, "after a reset").kept, 0);
    }
}

/// A write of the guest's CPU between two jobs is seen, whichever byte of the
/// image it changes: no one tells the renderer of it.
#[test]
fn a_write_of_the_guests_cpu_between_two_jobs_is_seen() {
    for tiling in LAYOUTS {
        let mut job = small(tiling);
        let Some(mut renderer) = job.renderer() else {
            return;
        };
        job.check(&mut renderer, "the first job");
        // One byte of the first and the last pixel that the launch loads, and
        // of one in the middle.
        for (x, y) in [(0, 0), (63, 47), (30, 20)] {
            let at = job.tree.offset(0, 0, x, y) as usize;
            let byte = job.read()[at];
            job.write(at, &[byte ^ 1]);
            let parts = job.check(&mut renderer, &format!("{tiling:?}: a byte of ({x}, {y})"));
            assert_eq!(parts.kept, 1);
            assert!(parts.uploaded > 0);
        }
        // The last pixel, which no launch loads: it stays as the CPU wrote it.
        let last = job.tree.offset(0, 0, SIDES.0 - 1, SIDES.1 - 1) as usize;
        job.write(last, &[0x11; 8]);
        job.check(&mut renderer, "the last pixel");
        assert_eq!(job.read()[last..last + 8], [0x11; 8]);
        // All of it.
        let all = pattern(job.tree.size as usize, 77);
        job.write(0, &all);
        let parts = job.check(&mut renderer, "every byte");
        assert_eq!(parts.uploaded, job.tree.host_size() as usize);
    }
}

/// A write by another mapping of guest RAM than the renderer's own, as a
/// device in another process or the display would make it, is seen too.
#[test]
fn a_write_by_another_mapping_of_the_ram_between_two_jobs_is_seen() {
    use std::os::unix::fs::FileExt;
    use vm_memory::{GuestMemoryBackend, GuestMemoryRegion};
    let mut job = small(Tiling::Gpu);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    job.check(&mut renderer, "the first job");
    let at = job.tree.offset(0, 0, 9, 33);
    let phys = image_phys(IMAGE_VA + at);
    let region = job.scene.memory.find_region(GuestAddress(phys)).unwrap();
    let file = region.file_offset().unwrap();
    let place = file.start() + phys - region.start_addr().0;
    file.file().write_all_at(&[0x21; 8], place).unwrap();
    assert_eq!(job.read()[at as usize..at as usize + 8], [0x21; 8]);
    let parts = job.check(&mut renderer, "a write through the file");
    assert!(parts.kept == 1 && parts.uploaded > 0);
}

/// What another job of the GPU wrote is seen: a compute job through a view of
/// another format, whose image is kept beside the first, and a render pass
/// with the image as its target.
#[test]
fn a_write_of_another_job_between_two_jobs_is_seen() {
    use super::target::{Format, Layout, Target};
    use super::vulkan::Program;
    let mut job = small(Tiling::Gpu);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    let first = job.image;
    // The same texels as two floats of 32 bits.
    let other = WrittenImage {
        channels: 0x31,
        ..first
    };
    job.check(&mut renderer, "the first view");
    for (view, what) in [(other, "the other view"), (first, "the first view again")] {
        job.view(&view);
        job.check(&mut renderer, what);
    }
    assert_eq!(renderer.kept_images(), Some(2));
    for (view, what) in [(other, "the other view"), (first, "the first view")] {
        job.view(&view);
        let parts = job.check(&mut renderer, what);
        assert!(parts.kept == 1 && parts.uploaded > 0, "{what}: {parts}");
    }
    // The render pass draws over the whole target.
    let (width, height) = SIDES;
    let format = Format::Rgba16Float;
    let target = Target::plain(0, format, Layout::GpuTiled, width, height, IMAGE_VA);
    let before = job.read();
    job.users.begin_job(fuzzing::VM_SLOT).unwrap();
    let program = Program::Test { word: IMAGE_VA };
    renderer
        .render_with(&mut job.users, fuzzing::VM_SLOT, &[target], program)
        .unwrap();
    assert!(job.read() != before);
    let parts = job.check(&mut renderer, "after a render pass");
    assert!(parts.kept == 1 && parts.uploaded > 0);
}

/// A page of the image that the guest maps to other memory between two jobs
/// is read from there, and an image with a page that no longer maps fails the
/// job as before, and is not kept.
#[test]
fn a_page_that_moves_between_two_jobs_is_seen() {
    let mut job = small(Tiling::Gpu);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    job.check(&mut renderer, "the first job");
    let entry = GuestAddress(OUT_L0 + ((IMAGE_VA >> 14) & 0x7ff) * 8);
    let old: u64 = job.scene.memory.read_obj(entry).unwrap();
    // The first page, to one behind the image that holds other bytes.
    let moved = image_phys(IMAGE_VA + 200 * uat::PAGE);
    let bytes = pattern(uat::PAGE as usize, 5);
    let memory = job.scene.memory.clone();
    memory.write_slice(&bytes, GuestAddress(moved)).unwrap();
    memory.write_obj(moved | 3 | (1 << 10), entry).unwrap();
    let parts = job.check(&mut renderer, "a page elsewhere");
    assert!(parts.kept == 1 && parts.uploaded > 0);
    memory.write_obj(0u64, entry).unwrap();
    job.users.begin_job(fuzzing::VM_SLOT).unwrap();
    renderer.run(&compute_job(), &mut job.users).unwrap_err();
    assert_eq!(renderer.kept_images(), Some(0));
    memory.write_obj(old, entry).unwrap();
    assert_eq!(job.check(&mut renderer, "mapped again").kept, 0);
}

/// The images kept have a limit (GR8): the ones used last stay.
#[test]
fn the_kept_images_have_a_limit() {
    let mut job = Job::new(Tiling::Linear, 8, 16, 8);
    job.launch([16, 8, 1]);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    let views = MAX_KEPT_IMAGES as u64 + 3;
    let at = |n: u64| WrittenImage {
        address: IMAGE_VA + n * uat::PAGE,
        ..job.image
    };
    let views: Vec<_> = (0..views).map(at).collect();
    for (n, view) in views.iter().enumerate() {
        job.view(view);
        assert_eq!(job.run(&mut renderer).1.kept, 0);
        let kept = (n + 1).min(MAX_KEPT_IMAGES);
        assert_eq!(renderer.kept_images(), Some(kept));
    }
    job.view(views.last().unwrap());
    assert_eq!(job.run(&mut renderer).1.kept, 1);
    job.view(&views[0]);
    assert_eq!(job.run(&mut renderer).1.kept, 0);
}

/// The host's bytes behind the kept images have a limit too: the image, its
/// two buffers and the copy of guest memory count, two views that fit stay in
/// turn, and past the limit the one not used for longest goes.
#[test]
fn the_bytes_of_the_kept_images_have_a_limit() {
    let mut job = small(Tiling::Linear);
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    let at = |n: u64| WrittenImage {
        address: IMAGE_VA + n * 32 * uat::PAGE,
        ..job.image
    };
    let views = [at(0), at(1), at(2)];
    job.run(&mut renderer);
    // The flags of the rows too: one of 4 bytes for 8 rows.
    let flags = 4 * SIDES.1.div_ceil(8) as usize;
    let one = 3 * job.tree.host_size() as usize + job.tree.size as usize + flags;
    assert_eq!(renderer.limit_kept_images(2 * one), Some(one));
    let mut kept = |n: usize| {
        job.view(&views[n]);
        job.run(&mut renderer).1.kept
    };
    assert_eq!([1, 0, 1, 0, 1].map(&mut kept), [0, 1, 1, 1, 1]);
    // The third takes the place of the first.
    assert_eq!([2, 1, 2, 0].map(&mut kept), [0, 1, 1, 0]);
    assert_eq!(renderer.limit_kept_images(0), Some(2 * one));
}

/// `UserVm::refresh` reads every byte again and names the pieces of pages
/// that changed, those that follow one another as one.
#[test]
fn a_refresh_names_what_changed() {
    let mut job = small(Tiling::Gpu);
    let page = uat::PAGE as usize;
    let va = IMAGE_VA + 100;
    let mut kept = vec![0; 4 * page];
    job.users.read(fuzzing::VM_SLOT, va, &mut kept).unwrap();
    let mut refresh = |job: &mut Job| {
        let changed = job.users.refresh(fuzzing::VM_SLOT, va, &mut kept).unwrap();
        let mut now = vec![0; 4 * page];
        job.users.read(fuzzing::VM_SLOT, va, &mut now).unwrap();
        assert!(kept == now);
        changed
    };
    assert_eq!(refresh(&mut job), []);
    // Outside: the byte before, and the one after.
    job.write(99, &[0xff]);
    job.write(100 + 4 * page, &[0xff]);
    assert_eq!(refresh(&mut job), []);
    job.write(100, &[0xff]);
    job.write(100 + 4 * page - 1, &[0xff]);
    let (first, last) = (0..page - 100, 4 * page - 100..4 * page);
    assert_eq!(refresh(&mut job), [first, last]);
    // Two pages that follow one another.
    job.write(2 * page - 1, &[0xfe, 0xfd]);
    let both = page - 100..3 * page - 100;
    assert_eq!(refresh(&mut job), [both]);
}

/// Run `job` 3 times and then 15, from the same bytes for each call, and print
/// the median by the time of the job, and the least time, which a loaded host
/// changes less.
fn measure(job: &mut Job, what: &str, set: impl Fn(&mut VulkanRenderer)) {
    let Some(mut renderer) = job.renderer() else {
        return;
    };
    set(&mut renderer);
    job.write(0, &pattern(job.tree.size as usize, 0));
    for _ in 0..3 {
        job.run(&mut renderer);
    }
    let mut runs: Vec<_> = (0..15).map(|_| job.run(&mut renderer)).collect();
    runs.sort_by_key(|(took, _)| *took);
    let (took, parts) = &runs[runs.len() / 2];
    eprintln!(
        "{what}: median {} us, least {} us: {parts}",
        took.as_micros(),
        runs[0].0.as_micros(),
    );
}

/// What a compute job costs by part, at the size of the display and of the
/// launch of the window server's most frequent kernel. Run by hand, with
/// `--release -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_a_compute_job_by_part() {
    for bytes in [4, 8] {
        let mut job = Job::new(Tiling::Gpu, bytes, 1920, 1080);
        measure(&mut job, &format!("{bytes} bytes a pixel"), |_| ());
    }
}

/// The same at the size of the image of that kernel: 1504 by 5264 pixels of 16
/// bytes in rows, 121 MiB, of which the launch writes 1024 rows here (card
/// #3010; the sizes are of the renderer's own log). With the record, and with
/// the whole copy.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_a_compute_job_on_a_large_image() {
    const PAGES: u64 = 7800;
    let small = Job::new(Tiling::Linear, 8, 16, 8).image;
    let image = WrittenImage {
        channels: 0x38,
        shape: Shape {
            element: Element::pixel(16),
            width: 1504,
            height: 5264,
            linear_stride: 1504 * 16,
            ..small.shape
        },
        ..small
    };
    let end = fuzzing::RAM + (256 << 20);
    let phys = |va: u64| end - ((va - IMAGE_VA) / uat::PAGE + 1) * uat::PAGE;
    let mut job = Job::in_memory(ram(256), PAGES, phys, image);
    job.view(&image);
    job.program(img_program("read_write"), 2);
    job.launch([256, 1024, 1]);
    for (from, what) in [(Some(0), "recorded"), (None, "whole copy")] {
        measure(&mut job, what, |r| r.record_from(from));
    }
}

/// From which size the record pays (`RECORD_FROM_BYTES`): square images of 8
/// bytes a pixel whose every row, and whose first 8 rows, the launch writes.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_a_compute_job_on_small_images() {
    for side in [64, 128, 256, 512, 1024] {
        let mut job = Job::new(Tiling::Gpu, 8, side, side);
        for rows in [side, 8] {
            job.launch([side, rows, 1]);
            for (from, how) in [(Some(0), "recorded"), (None, "whole copy")] {
                let what = format!("{side}x{side}, {rows} rows, {how}");
                measure(&mut job, &what, |r| r.record_from(from));
            }
        }
    }
}
