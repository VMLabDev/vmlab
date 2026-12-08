//! The body of the fuzz target `apple_agx_cdm` (card GZ14, GR8): the walk
//! of a compute job's CDM stream (`cdm.rs`) and the grid of each launch on
//! a guest's bytes. `fuzz/fuzz_targets/apple_agx_cdm.rs` compiles the files
//! by their paths and calls [`one`]. The tests of `cdm_tests.rs` run it over
//! a seeded mutator of a stream in the form of Mesa's, so the merge bar
//! fuzzes the walk too, with no wall-clock limit.

use super::cdm;

/// The VA the input is mapped at: the stream starts there, and its links
/// and indirect words point into the same bytes.
pub const BASE: u64 = 0x1_0000_0000;

/// Run one input: the walk of the stream at [`BASE`] with the input as the
/// context's only memory, and the grid of each launch it gives. It must
/// neither panic nor hang. The launches with their grids, when the walk
/// and every grid accept the stream.
pub fn one(data: &[u8]) -> Option<Vec<(cdm::Launch, cdm::Grid)>> {
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        let from = va
            .checked_sub(BASE)
            .and_then(|o| usize::try_from(o).ok())
            .filter(|o| {
                o.checked_add(buf.len())
                    .is_some_and(|end| end <= data.len())
            })
            .ok_or_else(|| format!("{va:#x} is not mapped"))?;
        buf.copy_from_slice(&data[from..from + buf.len()]);
        Ok(())
    };
    let launches = cdm::walk(&mut read, BASE).ok()?;
    assert!(launches.len() <= cdm::MAX_LAUNCHES);
    let mut out = Vec::with_capacity(launches.len());
    for launch in launches {
        let grid = cdm::grid(&mut read, &launch).ok()?;
        assert!(grid.threads_per_group() <= cdm::MAX_LOCAL);
        assert!(grid.groups().iter().all(|&g| g <= cdm::MAX_GROUPS));
        out.push((launch, grid));
    }
    Some(out)
}
