//! What a GPU job leaves for a later one (card #3455): it stays within its
//! limits, and no later job sees what an earlier one left in it.

use super::kept_texture_tests::{Bench, textures};
use super::queue::Renderer;
use super::spares::{MAX_SPARE_BUFFER, Spares, buffer_size};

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
    for read_back in [false, true] {
        for size in [16, 5000, 100_000] {
            // Once for a new buffer to be left, and once to take that.
            b.kept.taken_buffer(size, read_back);
            b.kept.fill_spare_buffers(0xa5);
            let bytes = b.kept.taken_buffer(size, read_back);
            assert!(bytes.iter().all(|b| *b == 0), "{size} {read_back}");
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
