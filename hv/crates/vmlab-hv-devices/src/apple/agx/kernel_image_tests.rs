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
use super::queue::Renderer;
use super::render_tests::{
    CS_USC, OUT_L0, OUT_VA, compute_job, compute_scene, memfd_memory, node, open, put_stream,
};
use super::target;
use super::texture::{Dimension, Texture, encode_texture};
use super::uat::{self, UserVm};
use super::vulkan::{KernelParts, MAX_KEPT_IMAGES, VulkanRenderer};

/// The image's VA, and the RAM behind it: its pages in reverse order, so that
/// no two of them are adjacent.
const IMAGE_VA: u64 = OUT_VA + 64 * uat::PAGE;
const IMAGE_BACKING: u64 = fuzzing::RAM + 0x120_0000;
const IMAGE_PAGES: u64 = 1100;

fn image_phys(va: u64) -> u64 {
    let page = (va - IMAGE_VA) / uat::PAGE;
    IMAGE_BACKING + (IMAGE_PAGES - 1 - page) * uat::PAGE + va % uat::PAGE
}

/// A pattern whose neighbouring bytes differ and that holds no half that is
/// a NaN, whose bits a host may change.
fn pattern(len: usize, seed: u32) -> Vec<u8> {
    (0..len)
        .map(|n| ((n as u32 ^ seed).wrapping_mul(0x9e37_79b1) >> 24) as u8 & 0x3b)
        .collect()
}

/// A compute job of one launch that loads and stores one image.
struct Job {
    scene: Scene,
    users: UserVm,
    tree: Miptree,
    image: WrittenImage,
}

impl Job {
    /// An image of `bytes` a pixel, 4 (rgba8) or 8 (rgba16f).
    fn new(tiling: Tiling, bytes: u32, width: u32, height: u32) -> Self {
        let (scene, _) = compute_scene(memfd_memory(), &[]);
        let index = |va: u64| (va >> 14) & 0x7ff;
        for page in 0..IMAGE_PAGES {
            let va = IMAGE_VA + page * uat::PAGE;
            scene
                .memory
                .write_obj(
                    image_phys(va) | 3 | (1 << 10),
                    GuestAddress(OUT_L0 + index(va) * 8),
                )
                .unwrap();
        }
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
        let tree = Miptree::new(shape).unwrap();
        assert!(tree.size <= IMAGE_PAGES * uat::PAGE);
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
        let users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        let job = Self {
            scene,
            users,
            tree,
            image,
        };
        job.view(&image);
        let (code, main) = img_program("read_write");
        let code_va = CS_USC + 0x40;
        let mut list = vec![target::usc::SHADER, 0];
        list.extend(((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend(target::encode_texture_word(0, 2, OUT_VA + uat::PAGE));
        list.extend([target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend([target::usc::NO_PRESHADER, 0]);
        job.write_user(CS_USC, &list);
        job.write_user(code_va, &code);
        job.write(0, &pattern(job.tree.size as usize, 0));
        job.launch([256, 512, 1]);
        job
    }

    /// Make `image` the one that the kernel loads and stores: image 0 of the
    /// GL driver, its texture descriptor at slot 0 and its PBE descriptor at
    /// slot 1, in `OUT`'s second page.
    fn view(&self, image: &WrittenImage) {
        let texture = encode_texture(&Texture {
            dimension: image.dimension,
            channels: image.channels,
            kind: image.kind,
            swizzle: image.swizzle,
            srgb: false,
            first_level: 0,
            last_level: 0,
            address: image.address,
            acceleration: None,
            sparse: false,
            shape: image.shape,
        });
        let descriptors = [texture, encode_pbe(image)].concat();
        self.write_user(OUT_VA + uat::PAGE, &descriptors);
    }

    /// Write `bytes` at `va` of the job's context.
    fn write_user(&self, va: u64, bytes: &[u8]) {
        let mut users = UserVm::new(self.scene.memory.clone(), fuzzing::TTBS);
        users.write(fuzzing::VM_SLOT, va, bytes).unwrap();
    }

    /// The threads of the launch, in groups of 8 by 8.
    fn launch(&self, threads: [u32; 3]) {
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct(threads, [8, 8, 1]).barrier().terminate();
        put_stream(&self.scene, s.words.clone(), &[(a, CS_USC - fuzzing::UVA)]);
    }

    /// Write guest memory from byte `at` of the image, as the guest's CPU
    /// does: not through the GPU, and with no word to the renderer.
    fn write(&self, at: usize, bytes: &[u8]) {
        self.write_user(IMAGE_VA + at as u64, bytes);
    }

    /// The image's bytes in guest memory.
    fn read(&mut self) -> Vec<u8> {
        self.users.begin_job(fuzzing::VM_SLOT).unwrap();
        let mut out = vec![0u8; self.tree.size as usize];
        self.users
            .read(fuzzing::VM_SLOT, IMAGE_VA, &mut out)
            .unwrap();
        out
    }

    /// A renderer of this job's guest memory, or none where the host has no
    /// device.
    fn renderer(&self) -> Option<VulkanRenderer> {
        let mut renderer = VulkanRenderer::new(self.scene.memory.clone(), node());
        open(&mut renderer)?;
        Some(renderer)
    }

    fn run(&mut self, renderer: &mut VulkanRenderer) -> (std::time::Duration, KernelParts) {
        self.users.begin_job(fuzzing::VM_SLOT).unwrap();
        let started = std::time::Instant::now();
        renderer
            .run(&compute_job(), &mut self.users)
            .unwrap_or_else(|e| panic!("{e}"));
        (started.elapsed(), renderer.kernel_parts())
    }

    /// Run the job on `renderer`, and once more on a new one that has kept
    /// nothing, from the same guest memory: both leave the same bytes there.
    fn check(&mut self, renderer: &mut VulkanRenderer, what: &str) -> KernelParts {
        let before = self.read();
        let (_, parts) = self.run(renderer);
        let got = self.read();
        self.write(0, &before);
        let mut fresh = self.renderer().unwrap();
        let (_, all) = self.run(&mut fresh);
        assert_eq!(all.kept, 0);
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
    let one = 3 * job.tree.host_size() as usize + job.tree.size as usize;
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

/// What a compute job costs by part, at the size of the display and of the
/// launch of the window server's most frequent kernel. Run by hand, with
/// `--release -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_a_compute_job_by_part() {
    for bytes in [4, 8] {
        let mut job = Job::new(Tiling::Gpu, bytes, 1920, 1080);
        let Some(mut renderer) = job.renderer() else {
            return;
        };
        for _ in 0..3 {
            job.run(&mut renderer);
        }
        let mut runs: Vec<_> = (0..15).map(|_| job.run(&mut renderer)).collect();
        runs.sort_by_key(|(took, _)| *took);
        let (took, parts) = &runs[runs.len() / 2];
        eprintln!(
            "{bytes} bytes a pixel: median {} us, longest {} us: {parts}",
            took.as_micros(),
            runs.last().unwrap().0.as_micros()
        );
    }
}
