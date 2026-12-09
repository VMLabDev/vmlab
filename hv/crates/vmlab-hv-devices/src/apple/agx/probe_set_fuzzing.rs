//! The body of the fuzz target `apple_agx_probe_set` (card GZ24b, GR21):
//! the reader of a probe's set (`probe_set.rs`) on a guest's bytes.
//! `fuzz/fuzz_targets/apple_agx_probe_set.rs` compiles the files by their
//! paths and calls [`one`]. The tests of `probe_set_tests.rs` run it over a
//! seeded mutator of a set, so the merge bar fuzzes the reader too, with
//! no wall-clock limit.

use vmlab_hv_agx::translate::{EMPTY_KEY, MAX_TABLE_IMAGES, PROBE_BYTES};

use super::probe_set;

/// Run one input: the input as a probe's buffer, cut or repeated to
/// [`PROBE_BYTES`], and the input as it is. It must neither panic nor
/// hang, and a table it gives is sorted, each key once, none 0 or
/// [`EMPTY_KEY`], at most [`MAX_TABLE_IMAGES`]. The table's keys, when the
/// whole buffer is one.
pub fn one(data: &[u8]) -> Option<Vec<u64>> {
    let _ = probe_set::read_set(data);
    if data.is_empty() {
        return None;
    }
    let whole: Vec<u8> = data
        .iter()
        .cycle()
        .take(PROBE_BYTES as usize)
        .copied()
        .collect();
    let (keys, _) = probe_set::read_set(&whole).ok()?;
    assert!(keys.len() <= MAX_TABLE_IMAGES as usize);
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
    assert!(keys.iter().all(|k| *k != 0 && *k != EMPTY_KEY));
    Some(keys)
}
