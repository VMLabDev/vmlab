//! The images of textures kept on the host GPU between the fragment jobs
//! (card #3169): a draw samples what guest memory holds, whoever wrote it, and
//! only the rows that changed are made and uploaded again.
//!
//! Two triangles copy a texture of our own, pixel (`x`, `y`) of the target its
//! row `4 y + x`, so that the picture has a pixel of each of its bands.

use std::sync::Arc;

use vm_memory::{Bytes, GuestAddress};

use super::cdm_tests::Stream;
use super::fuzzing::{self, Scene};
use super::kept_tests::{Watch, write_unseen};
use super::miptree::{Element, Shape, Tiling};
use super::queue::Renderer;
use super::render_tests::{
    FETCH_2D, LINEAR, MS_SIDE, OUT_VA, PICK_CODE, PICK_SET, STRIDE, compute_into, compute_job,
    more_phys, ms_texture_scene, node, open, out_phys, put_stream, read, run_kicks,
    vk_program_with,
};
use super::texcache::{self, DeviceCounts};
use super::texture::{Dimension, PLANES_XR10A8, Texture, encode_texture};
use super::uat::UserVm;
use super::vulkan::VulkanRenderer;

const WIDTH: u32 = 32;
const HEIGHT: u32 = 128;
/// The bytes of the largest texture, in the first page of `OUT`.
const BYTES: usize = 0x4000;

fn texture(tiling: Tiling, height: u32) -> Texture {
    Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: OUT_VA,
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling,
            element: Element::pixel(4),
            width: WIDTH,
            height,
            layers: 1,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: match tiling {
                Tiling::Linear => 4 * WIDTH,
                _ => 0,
            },
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        },
    }
}

/// The textures of the test: linear, tiled, and the two planes of G162.
pub(super) fn textures() -> Vec<(&'static str, Vec<u8>, u32)> {
    let planes = super::texture_tests::xr_planes(WIDTH, 80, OUT_VA, OUT_VA + 0x3000);
    assert_eq!(
        super::texture::decode_texture(&planes).unwrap().channels,
        PLANES_XR10A8
    );
    vec![
        (
            "linear",
            encode_texture(&texture(Tiling::Linear, HEIGHT)),
            HEIGHT,
        ),
        ("tiled", encode_texture(&texture(Tiling::Gpu, 96)), 96),
        ("two planes", planes, 80),
    ]
}

/// The main part of the program: the pixel in `r2` and `r3`, `r3` times 4
/// plus `r2` in `r3`, and the fetch.
fn fetch_main() -> Vec<u8> {
    let mut code = vec![0xf2, 0x09, 0x10, 0x04, 0xf2, 0x0d, 0x11, 0x04];
    code.extend([0x9e, 0x0d, 0xc6, 0x46, 0x00, 0xc4, 0x06, 0x00]);
    code.extend(FETCH_2D);
    code
}

#[test]
fn the_program_of_the_kept_textures_disassembles_as_it_is_said_to() {
    let mut code = fetch_main();
    code.extend([0x88, 0x00]);
    let program = vmlab_hv_agx::program::from_parts(&code, None).unwrap();
    let text: Vec<String> = program.main.iter().map(|i| i.disasm(0)).collect();
    let text = text.join("\n");
    assert!(text.contains("imadd    $r3, ^r3.sx, 4, ^r2.sx"), "{text}");
}

pub(super) struct Bench {
    pub(super) scene: Scene,
    watch: Arc<Watch>,
    pub(super) kept: VulkanRenderer,
    /// Without a watch it keeps nothing.
    fresh: VulkanRenderer,
    lists: Vec<u64>,
    /// The queues and the rings of the firmware as the driver left them, for
    /// each job to be the first.
    pub(super) driver: Vec<u8>,
}

/// The bytes at the start of the RAM that hold them.
pub(super) const DRIVER: usize = 0x40_0000;

impl Bench {
    pub(super) fn new() -> Option<Bench> {
        let scene = ms_texture_scene(4, 0);
        const { assert!(MS_SIDE <= WIDTH) };
        let write = |va: u64, bytes: &[u8]| {
            let at = GuestAddress(more_phys(va));
            scene.memory.write_slice(bytes, at).unwrap();
        };
        write(PICK_CODE, &vk_program_with("fetch", Some(&fetch_main())));
        let lists = compute_into(&scene, &["linear"]);
        let watch = Watch::on(&scene.memory);
        let mut kept = VulkanRenderer::new(scene.memory.clone(), node());
        assert!(kept.watch_slot().set(watch.clone()).is_ok());
        open(&mut kept)?;
        let mut fresh = VulkanRenderer::new(scene.memory.clone(), node());
        open(&mut fresh).unwrap();
        let mut driver = vec![0u8; DRIVER];
        let start = GuestAddress(fuzzing::RAM);
        scene.memory.read_slice(&mut driver, start).unwrap();
        Some(Bench {
            driver,
            scene,
            watch,
            kept,
            fresh,
            lists,
        })
    }

    pub(super) fn texture(&self, descriptor: &[u8]) {
        let at = GuestAddress(more_phys(PICK_SET));
        self.scene.memory.write_slice(descriptor, at).unwrap();
    }

    fn write(&self, at: usize, bytes: &[u8]) {
        let at = GuestAddress(out_phys(OUT_VA + at as u64));
        self.scene.memory.write_slice(bytes, at).unwrap();
    }

    pub(super) fn picture(scene: &Scene, driver: &[u8], renderer: &mut VulkanRenderer) -> Vec<u8> {
        let start = GuestAddress(fuzzing::RAM);
        scene.memory.write_slice(driver, start).unwrap();
        let (notes, ran) = run_kicks(scene, renderer, None);
        assert!(ran && notes.is_empty(), "{notes:?}");
        read(scene, LINEAR, (STRIDE * MS_SIDE) as usize)
    }

    /// The draw gives the picture of a renderer that keeps nothing: what the
    /// images on the host GPU and the cache did.
    fn check(&mut self, what: &str) -> (DeviceCounts, texcache::Counts) {
        let of = |r: &VulkanRenderer| {
            let images = r.texture_image_counts().unwrap();
            (images, r.texture_counts())
        };
        let before = of(&self.kept);
        let got = Self::picture(&self.scene, &self.driver, &mut self.kept);
        let now = of(&self.kept);
        let want = Self::picture(&self.scene, &self.driver, &mut self.fresh);
        let differs = got.iter().zip(&want).position(|(a, b)| a != b);
        assert_eq!(differs, None, "{what}");
        let images = DeviceCounts {
            whole: now.0.whole - before.0.whole,
            rows: now.0.rows - before.0.rows,
            same: now.0.same - before.0.same,
            uploaded: now.0.uploaded - before.0.uploaded,
        };
        let cache = texcache::Counts {
            hits: now.1.hits - before.1.hits,
            conversions: now.1.conversions - before.1.conversions,
            patched: now.1.patched - before.1.patched,
            checked: now.1.checked - before.1.checked,
            ..texcache::Counts::default()
        };
        (images, cache)
    }
}

/// Writes of the guest in a seeded order into each texture: every draw samples
/// what guest memory holds, of a texture that is not written nothing is
/// uploaded, and of one that is written less than the whole.
#[test]
fn a_draw_samples_what_the_guest_wrote_into_a_kept_texture() {
    let Some(mut b) = Bench::new() else { return };
    let mut seed = 0x3169u32;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    let all: Vec<u8> = (0..BYTES).map(|_| random(0x100) as u8).collect();
    b.write(0, &all);
    for (what, descriptor, height) in textures() {
        b.texture(&descriptor);
        let (images, cache) = b.check(what);
        assert_eq!((images.whole, cache.conversions), (1, 1), "{what}");
        let (images, _) = b.check(what);
        assert_eq!((images.same, images.uploaded), (1, 0), "{what}");
        let whole = b.check(what).0;
        assert_eq!(whole.uploaded, 0);
        let mut parts = 0;
        for step in 0..12 {
            for _ in 0..random(3) {
                let n = 1 + random(300);
                let at = random(BYTES - n);
                b.write(at, &vec![random(0x100) as u8; n]);
            }
            let (images, cache) = b.check(&format!("{what}, step {step}"));
            assert_eq!((images.whole, cache.conversions), (0, 0), "{what}");
            parts += images.rows;
            assert!(images.uploaded <= u64::from(WIDTH * height * 8), "{what}");
        }
        assert!(parts > 3, "{what}: {parts}");
    }
}

/// Card #3182: the vCPUs run beside a job. What one of them writes into a
/// texture while a job arms its pages is in the picture of the next job, at
/// the first conversion and when a stale page is read again.
#[test]
fn a_draw_samples_what_the_guest_wrote_during_the_job_before() {
    let Some(mut b) = Bench::new() else { return };
    for (what, descriptor, _) in textures() {
        b.kept.reset();
        b.texture(&descriptor);
        for round in 1..4u8 {
            let memory = b.scene.memory.clone();
            b.watch.at_the_next_arm(move || {
                let at = GuestAddress(out_phys(OUT_VA + 0x200));
                memory.write_slice(&[round; 0x100], at).unwrap();
            });
            // The page is stale from the second round on.
            b.write(0x40, &[round; 0x40]);
            Bench::picture(&b.scene, &b.driver, &mut b.kept);
            assert!(b.watch.armed_since(), "{what}, round {round}");
            b.check(&format!("{what}, round {round}"));
        }
    }
}

/// A kernel stores into the texture by address, which no watch sees: the
/// pages that it marked are read again. After a job that failed every page
/// is.
#[test]
fn a_draw_samples_what_a_kernel_stored_into_a_kept_texture() {
    let Some(mut b) = Bench::new() else { return };
    b.write(0, &[0x40; BYTES]);
    b.texture(&encode_texture(&texture(Tiling::Linear, HEIGHT)));
    b.check("before the kernel");
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([200, 1, 1], [64, 1, 1]).barrier().terminate();
    put_stream(&b.scene, s.words.clone(), &[(a, b.lists[0])]);
    let mut users = UserVm::new(b.scene.memory.clone(), fuzzing::TTBS);
    users.begin_job(fuzzing::VM_SLOT).unwrap();
    b.kept.run(&compute_job(), &mut users).unwrap();
    let (images, cache) = b.check("after the kernel");
    assert_eq!((images.rows, cache.checked, cache.patched), (1, 0, 1));

    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([100, 1, 1], [64, 1, 1]).barrier();
    let refused = s.words.len();
    s.direct([1, 1, 1], [1, 1, 1]).barrier().terminate();
    // The word list of the second launch is the first's picture memory: no
    // list, and the job fails with the first launch recorded.
    let launches = [(a, b.lists[0]), (refused, 0x3f_0000)];
    put_stream(&b.scene, s.words.clone(), &launches);
    let mut users = UserVm::new(b.scene.memory.clone(), fuzzing::TTBS);
    users.begin_job(fuzzing::VM_SLOT).unwrap();
    b.kept.run(&compute_job(), &mut users).unwrap_err();
    assert_eq!(b.check("after a job that failed").1.checked, 1);
}

/// Card #3215: the host loses the device while a texture is kept, and the first
/// job on the next one is a kernel that stores into that texture by address.
/// The draw after it samples what the kernel stored.
#[test]
fn a_draw_samples_what_a_kernel_stored_after_the_device_was_lost() {
    let Some(mut b) = Bench::new() else { return };
    b.write(0, &[0x40; BYTES]);
    b.texture(&encode_texture(&texture(Tiling::Linear, HEIGHT)));
    b.check("before the device was lost");
    b.kept.lose_device();
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([200, 1, 1], [64, 1, 1]).barrier().terminate();
    put_stream(&b.scene, s.words.clone(), &[(a, b.lists[0])]);
    let mut users = UserVm::new(b.scene.memory.clone(), fuzzing::TTBS);
    users.begin_job(fuzzing::VM_SLOT).unwrap();
    b.kept.run(&compute_job(), &mut users).unwrap();
    let (_, cache) = b.check("after the kernel on the next device");
    assert_eq!((cache.conversions, cache.patched), (0, 1));
}

/// A restored snapshot changes guest memory with no write that the watch sees,
/// and the reset that goes with it drops every image.
#[test]
fn a_reset_drops_every_kept_texture() {
    let Some(mut b) = Bench::new() else { return };
    b.write(0, &[0x40; BYTES]);
    b.texture(&encode_texture(&texture(Tiling::Linear, HEIGHT)));
    b.check("before the reset");
    write_unseen(&b.scene.memory, out_phys(OUT_VA), &[0x90; 0x1000]);
    b.kept.reset();
    let (images, cache) = b.check("after the reset");
    assert_eq!((images.whole, cache.conversions), (1, 1));
}
