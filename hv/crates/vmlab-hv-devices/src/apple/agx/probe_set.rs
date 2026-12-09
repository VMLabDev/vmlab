//! The probe's set read back (asahi GZ24, rung 2 of GD18, GR21): the
//! buffer a probe draw wrote, read as its keys and its lost count, and the
//! keys made a draw's table.
//!
//! The buffer is written by the guest's program: a probe stores the
//! address it computes, so the set holds any 64-bit values the guest
//! chooses. The reader takes the buffer whole ([`PROBE_BYTES`]), drops the
//! empty slot's 0 and the padding key, sorts the rest, keeps each once, and
//! refuses a set of more than [`MAX_TABLE_IMAGES`] keys by name. It reads
//! no guest memory: the descriptor at each key is read later through the
//! context's tables, which refuse an address the context does not map.
//! `fuzz/fuzz_targets/apple_agx_probe_set.rs` compiles this file by its
//! path.

use vmlab_hv_agx::translate::{
    EMPTY_KEY, MAX_TABLE_IMAGES, PROBE_BYTES, PROBE_LOST, PROBE_SLOTS_AT,
};

/// The keys of a probe's set as a table: sorted, each once, without the
/// empty slot's 0 or [`EMPTY_KEY`], refused past [`MAX_TABLE_IMAGES`].
pub fn table_keys(set: &[u64]) -> Result<Vec<u64>, String> {
    let mut keys: Vec<u64> = set
        .iter()
        .copied()
        .filter(|k| *k != 0 && *k != EMPTY_KEY)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    if keys.len() > MAX_TABLE_IMAGES as usize {
        return Err(format!(
            "{} textures at computed offsets in one draw, past the {MAX_TABLE_IMAGES} one table holds",
            keys.len()
        ));
    }
    Ok(keys)
}

/// The keys of the probe's buffer `bytes`, [`PROBE_BYTES`] of them, as a
/// table ([`table_keys`]), and its lost count.
pub fn read_set(bytes: &[u8]) -> Result<(Vec<u64>, u32), String> {
    if bytes.len() as u64 != PROBE_BYTES {
        return Err(format!(
            "a probe's buffer of {} bytes, not {PROBE_BYTES}",
            bytes.len()
        ));
    }
    let at = PROBE_LOST as usize;
    let lost = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    let set: Vec<u64> = bytes[PROBE_SLOTS_AT as usize..]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|w| u64::from_le_bytes(*w))
        .collect();
    Ok((table_keys(&set)?, lost))
}
