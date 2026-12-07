//! The body of the fuzz target `apple_agx_vdm` (card GZ7, GR8): the reader
//! of the command stream's structures (`cmdbuf.rs`) and the walk of the VDM
//! stream (`vdm.rs`) on a guest's bytes. `fuzz/fuzz_targets/apple_agx_vdm.rs`
//! compiles the three files by their paths and calls [`one`]. The tests of
//! `vdm_tests.rs` run it over a seeded mutator of a stream in the form of
//! Mesa's, so the merge bar fuzzes the readers too, with no wall-clock
//! limit.

use super::cmdbuf::STRUCTS;
use super::vdm;

/// The VA the input is mapped at: the stream starts there, and its PPP
/// records and links point into the same bytes.
pub const BASE: u64 = 0x1_0000_0000;

/// Run one input: every structure of the table read from its start, its
/// bytes as a PPP record, and the walk of the stream at [`BASE`] with the
/// input as the context's only memory. It must neither panic nor hang.
/// The draws, when the walk accepts the stream.
pub fn one(data: &[u8]) -> Option<Vec<vdm::Draw>> {
    for s in &STRUCTS {
        if let Ok(u) = s.unpack(data) {
            for f in s.fields {
                let _ = u.get(f.name);
                let _ = u.float(f.name);
            }
        }
    }
    let _ = vdm::ppp_record(&mut vdm::PppState::default(), data);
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
    let draws = vdm::walk(&mut read, BASE).ok()?;
    assert!(draws.len() <= vdm::MAX_DRAWS);
    Some(draws)
}
