//! The conversion of a texture between guest memory and the host's packed
//! form (card #2998): what it costs at the sizes of a desktop, and that the
//! walk by rows gives the bytes that the offset of each element gives.

use std::time::{Duration, Instant};

use super::miptree::{Element, Miptree, Shape, Tiling};

/// One image of one level, layer and sample.
fn plain(tiling: Tiling, bytes: u32, width: u32, height: u32) -> Shape {
    Shape {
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
            Tiling::Linear => (width * bytes).next_multiple_of(16),
            _ => 0,
        },
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    }
}

/// A pattern that no two neighbouring texels share.
fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|n| ((n as u32).wrapping_mul(0x9e37_79b1) >> 23) as u8)
        .collect()
}

/// The best of five runs.
fn best(mut run: impl FnMut()) -> Duration {
    let one = |_| {
        let started = Instant::now();
        run();
        started.elapsed()
    };
    (0..5).map(one).min().unwrap()
}

/// What `Miptree::to_host` and `Miptree::to_guest` take. Run by hand, with
/// `--release -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_the_conversion() {
    for (tiling, name) in [
        (Tiling::Gpu, "GPU-tiled"),
        (Tiling::Twiddled, "twiddled"),
        (Tiling::Linear, "linear"),
    ] {
        for (width, height) in [(256, 256), (1024, 768), (1920, 1080)] {
            for bytes in [4, 8] {
                let tree = Miptree::new(plain(tiling, bytes, width, height)).unwrap();
                let mut guest = pattern(tree.size as usize);
                let mut host = Vec::new();
                let to_host = best(|| host = tree.to_host(&guest));
                let to_guest = best(|| tree.to_guest(&host, &mut guest));
                eprintln!(
                    "{name} {width}x{height}, {bytes} bytes a pixel: to_host {:.2} ms, to_guest {:.2} ms",
                    to_host.as_secs_f64() * 1e3,
                    to_guest.as_secs_f64() * 1e3
                );
            }
        }
    }
}

/// `Miptree::to_host` as it was before card #2998: every element at the
/// offset that `Miptree::offset` gives it.
fn by_element(tree: &Miptree, guest: &[u8]) -> Vec<u8> {
    let bytes = tree.shape.pixel_bytes() as usize;
    let mut out = Vec::with_capacity(tree.host_size() as usize);
    for (l, level) in tree.levels.iter().enumerate() {
        for z in 0..level.layers {
            for y in 0..level.height_el {
                for x in 0..level.width_el {
                    let at = tree.offset(l as u32, z, x, y) as usize;
                    out.extend_from_slice(&guest[at..at + bytes]);
                }
            }
        }
    }
    out
}

/// Both conversions by rows give the bytes that the offset of each element
/// gives, and leave the padding as it was: for each element size and block,
/// the three layouts, sizes that fill a tile and sizes that do not, one
/// level and all of them, layers and slices, samples, and compressed images.
#[test]
fn the_conversion_by_rows_is_the_conversion_by_elements() {
    let elements = [1, 2, 4, 8, 16]
        .map(Element::pixel)
        .into_iter()
        .chain([Element::block(8, 4, 4), Element::block(16, 4, 4)])
        .chain([Element::block(16, 8, 5), Element::block(8, 8, 4)]);
    let sizes = [
        (1, 1),
        (3, 70),
        (16, 16),
        (33, 17),
        (64, 64),
        (100, 37),
        (130, 257),
        (256, 128),
    ];
    let mut converted = 0;
    let mut check = |shape: Shape| {
        // A shape that no descriptor can name is refused as before.
        let Ok(tree) = Miptree::new(shape) else {
            return;
        };
        let guest = pattern(tree.size as usize);
        let host = by_element(&tree, &guest);
        assert!(tree.to_host(&guest) == host, "{shape:?}: to_host");
        // Only the padding of the span is taken from what was there.
        let mut back: Vec<u8> = guest.iter().map(|b| !b).collect();
        let padding = back.clone();
        tree.to_guest(&host, &mut back);
        assert!(by_element(&tree, &back) == host, "{shape:?}: to_guest");
        let kept = back.iter().zip(&padding).filter(|(a, b)| a == b).count();
        assert_eq!(kept, back.len() - host.len(), "{shape:?}: the padding");
        converted += 1;
    };
    for element in elements {
        for (width, height) in sizes {
            for tiling in [Tiling::Gpu, Tiling::Twiddled, Tiling::Linear] {
                let one = Shape {
                    element,
                    ..plain(tiling, element.bytes, width, height)
                };
                check(one);
                check(Shape { layers: 3, ..one });
                for (mipmapped_z, layers) in [(false, 1), (false, 2), (true, 5)] {
                    let all = Shape {
                        mipmapped: true,
                        mipmapped_z,
                        layers,
                        ..one
                    };
                    check(all);
                    check(Shape {
                        page_aligned_layers: true,
                        ..all
                    });
                    check(Shape {
                        compressed: true,
                        ..all
                    });
                }
                for samples in [2, 4] {
                    check(Shape { samples, ..one });
                }
                check(Shape {
                    linear_stride: one.linear_stride + 64,
                    ..one
                });
            }
        }
    }
    assert!(converted > 1000, "{converted} shapes");
}
