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
use super::vulkan::{KernelParts, VulkanRenderer};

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
        let texture = encode_texture(&Texture {
            dimension: Dimension::D2,
            channels,
            kind,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address: IMAGE_VA,
            acceleration: None,
            sparse: false,
            shape,
        });
        let users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        let job = Self { scene, users, tree };
        // Image 0 of the GL driver: its texture descriptor at slot 0 and
        // its PBE descriptor at slot 1, in `OUT`'s second page.
        let heap = OUT_VA + uat::PAGE;
        let descriptors = [texture, encode_pbe(&image)].concat();
        job.write_user(heap, &descriptors);
        let (code, main) = img_program("read_write");
        let code_va = CS_USC + 0x40;
        let mut list = vec![target::usc::SHADER, 0];
        list.extend(((code_va + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend(target::encode_texture_word(0, 2, heap));
        list.extend([target::usc::REGISTERS, 0x01, 0, 0]);
        list.extend([target::usc::NO_PRESHADER, 0]);
        job.write_user(CS_USC, &list);
        job.write_user(code_va, &code);
        job.write(0, &pattern(job.tree.size as usize, 0));
        job.launch([256, 512, 1]);
        job
    }

    /// Write `bytes`, inside one page, at `va` of the job's context.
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
        let mut done = 0;
        while done < bytes.len() {
            let va = IMAGE_VA + (at + done) as u64;
            let take = ((uat::PAGE - va % uat::PAGE) as usize).min(bytes.len() - done);
            self.scene
                .memory
                .write_slice(&bytes[done..done + take], GuestAddress(image_phys(va)))
                .unwrap();
            done += take;
        }
    }

    /// The image's bytes in guest memory.
    fn read(&mut self) -> Vec<u8> {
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
