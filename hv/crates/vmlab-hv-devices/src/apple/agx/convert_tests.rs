//! The conversion of a texture between guest memory and the host's packed
//! form (card #2998): what it costs at the sizes of a desktop, and that the
//! walk by rows gives the bytes that the offset of each element gives.

use std::time::{Duration, Instant};

use super::miptree::{Element, Miptree, Shape, Tiling, page_tile};
use super::texcache;
use super::uat::{self, UserVm};
use super::write_back_tests::{SLOT, VA, guest};
use super::xr;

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

/// Where `Miptree::offset` puts every element, in the order of the host
/// form: the conversions before card #2998 went by these.
fn offsets(tree: &Miptree) -> Vec<usize> {
    let mut out = Vec::new();
    for (l, level) in tree.levels.iter().enumerate() {
        for z in 0..level.layers {
            for y in 0..level.height_el {
                for x in 0..level.width_el {
                    out.push(tree.offset(l as u32, z, x, y) as usize);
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
    let sizes = [(1, 1), (3, 70), (16, 16), (33, 17), (64, 64), (100, 37)];
    let mut converted = 0;
    // The bytes of every image, and what is in guest memory before it is
    // written back: each byte differs. Made once and no byte is looked at
    // alone (card #3001): a build with no optimisation takes most of its time
    // for that, and not for the shapes.
    let mut image = Vec::new();
    let mut other = Vec::new();
    let mut check = |shape: Shape| {
        // A shape that no descriptor can name is refused as before.
        let Ok(tree) = Miptree::new(shape) else {
            return;
        };
        let size = tree.size as usize;
        if image.len() < size {
            image = pattern(size);
            other = image.iter().map(|b| !b).collect();
        }
        let guest = &image[..size];
        let bytes = shape.pixel_bytes() as usize;
        let offsets = offsets(&tree);
        let mut host = Vec::with_capacity(offsets.len() * bytes);
        // What is there after the write-back: only the padding of the span
        // is taken from what was there.
        let mut want = other[..size].to_vec();
        for at in offsets {
            let element = &guest[at..at + bytes];
            assert!(
                want[at..at + bytes] != *element,
                "{shape:?}: two elements at {at:#x}"
            );
            host.extend_from_slice(element);
            want[at..at + bytes].copy_from_slice(element);
        }
        assert!(tree.to_host(guest) == host, "{shape:?}: to_host");
        let mut back = other[..size].to_vec();
        tree.to_guest(&host, &mut back);
        assert!(back == want, "{shape:?}: to_guest, or the padding");
        // The bands of each level hold its rows, each once, their elements in
        // the bytes that the band names (card #3001).
        let mut back = other[..size].to_vec();
        for level in 0..tree.levels.len() as u32 {
            let bands = tree.bands(level);
            let mut end = 0;
            for band in &bands.list {
                assert_eq!(band.host.start, end, "{shape:?}");
                end = band.host.end;
                let from = tree.host_offset(level) as usize;
                let part = &host[from + band.host.start..from + band.host.end];
                // Nothing outside the band's bytes is read or written.
                let mut only = vec![0u8; band.guest.end];
                only[band.guest.clone()].copy_from_slice(&guest[band.guest.clone()]);
                let mut rows = vec![0u8; part.len()];
                tree.band_to_host(&bands, band, &only, &mut rows);
                assert!(rows == part, "{shape:?}: level {level}, {band:?}");
                for (y, row) in band.rows.clone().zip(part.chunks_exact(bands.row)) {
                    tree.row_to_guest(&bands, band, y, row, &mut back[..band.guest.end]);
                }
            }
            let next = tree.host_offset(level) as usize + end;
            let level_end = match level as usize + 1 < tree.levels.len() {
                true => tree.host_offset(level + 1) as usize,
                false => host.len(),
            };
            assert_eq!(next, level_end, "{shape:?}: level {level}");
        }
        assert!(back == want, "{shape:?}: the rows of the bands");
        converted += 1;
    };
    for element in elements {
        // Past the tiles of a page in both directions, and two whole ones: as
        // large as the tile of the element asks for (card #3001).
        let (tw, th) = page_tile(element.bytes).unwrap();
        let tiles = [(tw + 2, 2 * th + 1), (2 * tw, th)]
            .map(|(w, h)| (w * element.width, h * element.height));
        for (width, height) in sizes.into_iter().chain(tiles) {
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
    eprintln!("{converted} shapes");
    assert!(converted > 1000, "{converted} shapes");
}

/// The write-back of an image as it was before: one write for each run of
/// changed bytes, each with its own translation and its own look for the
/// RAM that holds it.
fn write_runs(users: &mut UserVm, va: u64, old: &[u8], new: &[u8]) {
    let mut i = 0;
    while i < new.len() {
        let start = i;
        while i < new.len() && new[i] != old[i] {
            i += 1;
        }
        if start == i {
            i += 1;
        } else {
            users
                .write(SLOT, va + start as u64, &new[start..i])
                .unwrap();
        }
    }
}

/// `UserVm::write_changed` writes the bytes that changed and no other: a
/// byte that the guest wrote after it was read stays, whatever the place of
/// the change in its page.
#[test]
fn only_the_changed_bytes_are_written() {
    let page = uat::PAGE as usize;
    let len = 3 * page + 100;
    for at in [VA, VA + 1, VA + page as u64 - 3] {
        let old = pattern(len);
        let mut new = old.clone();
        // Runs of 1 to 7 bytes, one across each page's end, none in the
        // second page's middle.
        for (i, b) in new.iter_mut().enumerate() {
            let place = i % page;
            if (i / 7) % 3 == 0 && !(page / 2..page / 2 + 900).contains(&place) {
                *b ^= 0x5a;
            }
        }
        for i in [0, page - 1, page, 2 * page - 1, 2 * page, len - 1] {
            new[i] = !old[i];
        }
        // What the guest has there now differs from what was read.
        let now: Vec<u8> = old.iter().map(|b| b.wrapping_add(3)).collect();
        let mut results = Vec::new();
        for by_runs in [true, false] {
            let (_, mut users) = guest();
            users.write(SLOT, at, &now).unwrap();
            if by_runs {
                write_runs(&mut users, at, &old, &new);
            } else {
                users.write_changed(SLOT, at, &old, &new).unwrap();
            }
            let mut ram = vec![0; len];
            users.read(SLOT, at, &mut ram).unwrap();
            results.push(ram);
        }
        assert!(results[0] == results[1]);
        for i in 0..len {
            let want = if new[i] == old[i] { now[i] } else { new[i] };
            assert_eq!(results[1][i], want, "byte {i}");
        }
    }
}

/// What the write-back of a kernel's image and the join of two planes take
/// at 1920x1080. Run by hand, as `time_of_the_conversion`.
#[test]
#[ignore = "a measurement, not a check"]
fn time_of_the_write_back_of_an_image() {
    for bytes in [4usize, 8] {
        let len = 1920 * 1088 * bytes;
        let old = pattern(len);
        // Every pixel changes, but for its last channel.
        let new: Vec<u8> = old
            .iter()
            .enumerate()
            .map(|(i, b)| if i % bytes < bytes * 3 / 4 { !b } else { *b })
            .collect();
        let (_, mut users) = guest();
        let runs = best(|| write_runs(&mut users, VA, &old, &new));
        let changed = best(|| users.write_changed(SLOT, VA, &old, &new).unwrap());
        eprintln!(
            "{bytes} bytes a pixel: by runs {:.2} ms, by pages {:.2} ms",
            runs.as_secs_f64() * 1e3,
            changed.as_secs_f64() * 1e3
        );
    }
    let planes = pattern(1920 * 1080 * 5);
    let floats = best(|| drop(join_by_floats(&planes)));
    let tables = best(|| drop(super::sampling::join_xr_planes(&planes)));
    eprintln!(
        "two planes: by floats {:.2} ms, by tables {:.2} ms",
        floats.as_secs_f64() * 1e3,
        tables.as_secs_f64() * 1e3
    );
}

/// `sampling::join_xr_planes` as it was before.
fn join_by_floats(host: &[u8]) -> Vec<u8> {
    let (colour, alpha) = host.split_at(host.len() / 5 * 4);
    let mut out = Vec::with_capacity(alpha.len() * 8);
    for (word, a) in colour.as_chunks::<4>().0.iter().zip(alpha) {
        let [r, g, b, a] = xr::rgba(*word, *a);
        out.extend_from_slice(&xr::halves([b, g, r, a]));
    }
    out
}

/// The join by tables gives the texels of the join by floats.
#[test]
fn the_join_by_tables_is_the_join_by_floats() {
    let planes: Vec<u8> = (0..1024u32)
        .flat_map(|n| (n | (1023 - n) << 10 | ((n * 7) & 0x3ff) << 20).to_le_bytes())
        .chain((0..1024).map(|n| n as u8))
        .collect();
    assert!(super::sampling::join_xr_planes(&planes) == join_by_floats(&planes));
}

/// Card #3729: an image made on several threads is the one that one thread
/// makes, and the hashes of its pieces are those of each piece.
#[test]
fn an_image_made_on_several_threads_is_the_same() {
    for (tiling, bytes, width, height, layers, mipmapped) in [
        (Tiling::Gpu, 8, 840, 841, 1, false),
        (Tiling::Twiddled, 4, 1000, 333, 1, true),
        (Tiling::Gpu, 4, 300, 70, 5, true),
        (Tiling::Linear, 4, 1023, 401, 1, false),
        (Tiling::Gpu, 1, 3, 2, 1, false),
    ] {
        let shape = Shape {
            layers,
            mipmapped,
            ..plain(tiling, bytes, width, height)
        };
        let tree = Miptree::new(shape).unwrap();
        let guest = pattern(tree.size as usize);
        let one = tree.to_host_on(&guest, 1);
        for threads in [2, 3, 8, 64] {
            assert!(
                tree.to_host_on(&guest, threads) == one,
                "{shape:?}: {threads} threads"
            );
        }
        assert!(tree.to_host(&guest) == one, "{shape:?}");
    }
    let bytes = pattern(4 << 20);
    let pieces: Vec<&[u8]> = bytes.chunks(4096).chain([&bytes[..7]]).collect();
    let each: Vec<u64> = pieces.iter().map(|p| texcache::hash(p)).collect();
    assert_eq!(texcache::hashes(&pieces), each);
    assert_eq!(texcache::hashes(&[]), [0u64; 0]);
}
