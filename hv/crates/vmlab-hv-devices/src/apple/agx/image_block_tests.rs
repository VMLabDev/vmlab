//! The block of Mesa's compute blit written into an image by address (card
//! GZ28n of `hv/docs/plans/phase-asahi/GS1-GPU.md`, K5 of
//! `GZ28k-REPORT.md`).
//!
//! The GL driver blits with a kernel whose threads put their texels into
//! an imageblock and whose first thread writes the block with `imgwblk`
//! through state slot 2 (GZ18c). When the device names that slot by address
//! (GZ16c: a format with no host storage image, such as sRGB), the block is
//! written in guest memory, converted in the shader.
//!
//! The blit of `vmlab-hv-agx`'s `block_tests.rs` runs two ways over the same
//! guest memory: with a storage image whose texel `(x, y)` is the element
//! at [`Miptree::offset`], packed by the translator's Rust model of the
//! format (`TexelFormat::encode`), and with the image by address
//! (`WrittenImage::address_image`). Their guest memory must be equal word
//! for word, and the block must reach every texel of the image past the
//! grid's place and none before it or past the image.

use std::cell::RefCell;
use std::collections::BTreeMap;

use vmlab_hv_agx::exec::{self, DeviceMemory, Grid, Sample};
use vmlab_hv_agx::program::from_parts;
use vmlab_hv_agx::translate::{
    Bindings, Class, Imageblock, Stage, TEXTURE_BINDING, TexelFormat, translate,
};

use super::image::{WrittenImage, decode_written, store_swizzle};
use super::image_atomic_tests::{Guest, GuestImage, Pack, noise, push};
use super::miptree::{Element, Miptree, Shape, Tiling};
use super::texture::Dimension;

/// The main part of the blit, as the guest's Mesa 26.3.1 wrote it (the
/// program of `block_tests.rs`): each thread samples ts0 at its place,
/// stores the texel into the block (`st_tile`, u8norm), and thread (0, 0)
/// writes the block into the image of ts2 at `u2`, `u3` (`imgwblk`).
const BLIT: &str = "f2051004 f2091104 0e05c28658000000 0e09c4a658000000 be8d0a242400 \
                    3a91c602198c0100 be8d0a442400 3a95c622198e0100 3111480000620f01 \
                    f20d3000 f2213100 7e2486088000 7e2690088000 3800 09111204f8048000 \
                    6800 1202d0600cd0604c 62000000 5208c1000000 0e0d446658000000 \
                    0e09424658000000 620500000000 b1848480024a00000a00 520e00000000 8800";

/// The image, as a GPU address.
const IMAGE: u64 = 0x12_0000_0000;
/// The image: 40 by 30, so that part of each block is past it.
const EXTENT: [u32; 2] = [40, 30];
/// `u2`, `u3`: where the grid's first pixel lands in the image.
const AT: [u32; 2] = [16, 8];

fn hex(program: &str) -> Vec<u8> {
    program
        .split_whitespace()
        .flat_map(|w| {
            (0..w.len())
                .step_by(2)
                .map(move |i| u8::from_str_radix(&w[i..i + 2], 16).unwrap())
        })
        .collect()
}

/// Guest memory that also answers the blit's sample: a colour from the
/// coordinate it was asked, inside 0 to 1.
#[derive(Clone)]
struct Blit(Guest);

impl DeviceMemory for Blit {
    fn read(&self, a: u64) -> Option<u32> {
        self.0.read(a)
    }
    fn write(&mut self, a: u64, v: u32) -> bool {
        self.0.write(a, v)
    }
    fn texel(&self, binding: u32, coord: [u32; 3]) -> Option<[u32; 4]> {
        self.0.texel(binding, coord)
    }
    fn write_texel(&mut self, binding: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        self.0.write_texel(binding, coord, texel)
    }
    fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
        Some([
            (q.coord[0] / 64.0).to_bits(),
            (q.coord[1] / 32.0).to_bits(),
            0.25f32.to_bits(),
            1.0f32.to_bits(),
        ])
    }
}

/// The 40 by 30 image in `tiling`, of four-byte elements.
fn shape(tiling: Tiling) -> Shape {
    Shape {
        tiling,
        element: Element::pixel(4),
        width: EXTENT[0],
        height: EXTENT[1],
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: if tiling == Tiling::Linear { 192 } else { 0 },
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    }
}

/// The blit translated with the image of ts2 a storage image (`by_address`
/// false) or by address, and run over `guest`.
fn run(image: &WrittenImage, by_address: bool, guest: &mut Blit) {
    let program = from_parts(&hex(BLIT), None).unwrap();
    let mut bindings = Bindings {
        local_size: [32, 32, 1],
        textures: vec![(0, Class::Float)],
        imageblock: Some(Imageblock {
            extents: vec![(2, EXTENT)],
        }),
        ..Bindings::default()
    };
    if by_address {
        bindings
            .address_images
            .push(image.address_image(2, [0, 1, 2, 3]).unwrap());
    } else {
        bindings.images.push((2, image.class()));
        bindings
            .normalised
            .extend(image.normalised().map(|c| (2, c)));
    }
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    assert_eq!(
        t.interface.images.is_empty(),
        by_address,
        "a storage image only when the slot is not by address"
    );
    let mut uniforms = vec![0u32; 10];
    uniforms[2] = AT[0];
    uniforms[3] = AT[1];
    uniforms[6] = 0.5f32.to_bits();
    uniforms[7] = 0.5f32.to_bits();
    uniforms[8] = 1.0f32.to_bits();
    uniforms[9] = 1.0f32.to_bits();
    let grid = Grid {
        groups: [2, 1, 1],
        local: [32, 32, 1],
        limit: None,
    };
    exec::dispatch(&t.spirv, &grid, &uniforms, &push([64, 32, 1]), guest)
        .unwrap_or_else(|e| panic!("by address {by_address}: {e}"));
}

/// The PBE of state slot 2 of the blit that `texture.vertex` of dEQP's
/// GLES 3 cases launched (`GZ28n` of `phase-asahi`): a GPU-tiled 128 by 128
/// rgba8 unorm image of 8 levels, level 0, whose swizzle is that of
/// `R8G8B8X8_UNORM`: R, G, B into memory channels 0 to 2, and channel 3, the
/// X, left at component R.
const RGBX_PBE: &str = "220a247fc01f0004000cffff020700100000003003180000";

#[test]
fn the_pbe_swizzle_names_the_component_each_memory_channel_takes() {
    assert_eq!(store_swizzle([0, 1, 2, 3]), [0, 1, 2, 3]);
    assert_eq!(store_swizzle([2, 1, 0, 3]), [2, 1, 0, 3], "BGRA");
    // A rotation tells the two readings apart: channel 0 takes A.
    assert_eq!(store_swizzle([3, 0, 1, 2]), [1, 2, 3, 0]);
    assert_eq!(store_swizzle([0, 1, 2, 0]), [0, 1, 2, 4], "RGBX drops A");
    assert_eq!(store_swizzle([0, 0, 0, 0]), [0, 4, 4, 4], "R8");

    let (image, compressed) = decode_written(&hex(RGBX_PBE)).unwrap();
    assert!(compressed.is_none());
    assert_eq!(image.swizzle, [0, 1, 2, 4]);
    assert_eq!((image.channels, image.kind, image.srgb), (0x28, 0, false));
    assert_eq!((image.shape.width, image.shape.height), (128, 128));
    assert_eq!(image.shape.tiling, Tiling::Gpu);
    // No host storage image takes the swizzle, so the device names the
    // slot by address (GZ16c), which is what `imgwblk` refused.
    let e = image.storage_format().unwrap_err();
    assert!(e.contains("swizzle"), "{e}");
    let a = image.address_image(2, [0, 1, 2, 3]).unwrap();
    // A store puts R, G and B into their channels and leaves the X.
    let one = 1.0f32.to_bits();
    let words = a.format.encode([one, 0, one, 0x3f00_0000]);
    assert_eq!(words[0] & 0x00ff_ffff, 0x00ff_00ff);
}

#[test]
fn a_block_written_into_an_image_by_address_lands_where_a_storage_image_puts_it() {
    // rgba8 sRGB, which no host storage image holds (GH10), rgba8, and
    // the RGBX of `texture.vertex`, whose X the block leaves.
    for (what, srgb, swizzle) in [
        ("rgba8 sRGB", true, [0, 1, 2, 3]),
        ("rgba8", false, [0, 1, 2, 3]),
        ("rgbx8", false, [0, 1, 2, 4]),
    ] {
        for tiling in [Tiling::Linear, Tiling::Twiddled, Tiling::Gpu] {
            let what = format!("{what}, {tiling:?}");
            let image = WrittenImage {
                dimension: Dimension::D2,
                channels: 0x28,
                kind: 0,
                swizzle,
                srgb,
                level: 0,
                address: IMAGE,
                shape: shape(tiling),
            };
            let tree = Miptree::new(image.shape).unwrap();
            let format = image.address_image(2, [0, 1, 2, 3]).unwrap().format;
            let span = tree.size.div_ceil(4) as usize + 16;
            let words: BTreeMap<u64, u32> = noise(span, tree.size ^ u64::from(srgb))
                .into_iter()
                .enumerate()
                .map(|(i, w)| (IMAGE + 4 * i as u64, w))
                .collect();
            let before = Blit(Guest {
                words,
                images: vec![GuestImage {
                    binding: TEXTURE_BINDING + 2,
                    tree: tree.clone(),
                    level: 0,
                    address: IMAGE,
                    pack: Pack::Format(format),
                }],
                texels: RefCell::default(),
            });
            let mut theirs = before.clone();
            run(&image, false, &mut theirs);
            let mut ours = before.clone();
            ours.0.images.clear();
            run(&image, true, &mut ours);

            // The storage image's texels: every one past the grid's place.
            let mut want = std::collections::BTreeSet::new();
            for y in AT[1]..EXTENT[1] {
                for x in AT[0]..EXTENT[0] {
                    want.insert(IMAGE + tree.offset(0, 0, x, y));
                }
            }
            assert_eq!(*theirs.0.texels.borrow(), want, "{what}: the texels");
            let mut changed = 0;
            for (a, w) in &ours.0.words {
                if *w != before.0.words[a] {
                    changed += 1;
                    assert!(
                        want.contains(a),
                        "{what}: {a:#x} holds no texel of the block"
                    );
                }
                assert_eq!(
                    *w, theirs.0.words[a],
                    "{what}: the word at {a:#x}: by address {w:#010x}, the storage image {:#010x}",
                    theirs.0.words[a]
                );
            }
            assert!(changed > 0, "{what}: the block wrote nothing");
            if swizzle[3] == 4 {
                for a in &want {
                    assert_eq!(
                        ours.0.words[a] >> 24,
                        before.0.words[a] >> 24,
                        "{what}: the X of the texel at {a:#x}"
                    );
                }
            }
        }
    }
}

/// Stop G490 (card #3036): the M1 stores the number nearest to a value into a
/// normalised image, as our scenes `kernel_image_*` show on a real one. A
/// host whose image write cuts off, as an AMD GPU's does, has the same words
/// in guest memory as the write by address, which rounds.
#[test]
fn a_host_that_cuts_off_stores_the_nearest_number_of_a_normalised_image() {
    for (what, channels, kind, swizzle) in [
        ("rgba8", 0x28, 0, [0, 1, 2, 3]),
        ("bgra8", 0x28, 0, [2, 1, 0, 3]),
        ("rgba8 snorm", 0x28, 1, [0, 1, 2, 3]),
        ("rgb10a2", 0x26, 0, [0, 1, 2, 3]),
    ] {
        let image = WrittenImage {
            dimension: Dimension::D2,
            channels,
            kind,
            swizzle,
            srgb: false,
            level: 0,
            address: IMAGE,
            shape: shape(Tiling::Linear),
        };
        let tree = Miptree::new(image.shape).unwrap();
        let nearest = image.address_image(2, [0, 1, 2, 3]).unwrap().format;
        let words = (0..tree.size.div_ceil(4) + 16).map(|i| (IMAGE + 4 * i, 0));
        let host = Blit(Guest {
            words: words.collect(),
            images: vec![GuestImage {
                binding: TEXTURE_BINDING + 2,
                tree,
                level: 0,
                address: IMAGE,
                pack: Pack::Format(TexelFormat {
                    toward_zero: true,
                    ..nearest
                }),
            }],
            texels: RefCell::default(),
        });
        let (mut theirs, mut ours) = (host.clone(), host);
        run(&image, false, &mut theirs);
        ours.0.images.clear();
        run(&image, true, &mut ours);
        assert!(ours.0.words.values().any(|w| *w != 0), "{what}");
        assert!(ours.0.words == theirs.0.words, "{what}");
    }
}
