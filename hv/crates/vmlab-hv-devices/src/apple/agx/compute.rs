//! A compute job (phase asahi GS2, card GZ14 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-e, GD9): the CDM stream of
//! the job walked at its start operation ([`super::cdm`]), and for each
//! launch its grid and its kernel, the USC word list and the code it names
//! read as GP-b reads a shader's. The renderer runs the launches one after
//! the other, and the job's stamp is written after the last (GD9).
//!
//! Before GZ14 a compute job completed with nothing done (GF31). Now a job
//! with a launch that runs threads fails by name (GD8), until the kernels
//! are translated and dispatched; a job whose stream has no such launch
//! completes, because it has nothing to do.

use vmlab_hv_agx::program::Program;

use super::background;
use super::cdm::{self, Grid, Launch};
use super::queue::Job;
use super::target::{self, UscList};
use super::uat::UserVm;

/// One launch, ready to run: its grid and its kernel.
#[derive(Clone, Debug)]
pub struct Kernel {
    pub launch: Launch,
    pub grid: Grid,
    pub list: UscList,
    pub program: Program,
}

/// The launches of a compute job's stream, walked through its context.
pub fn launches(job: &Job, users: &mut UserVm) -> Result<Vec<Launch>, String> {
    let slot = job.vm_slot;
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    };
    cdm::walk(&mut read, job.stream)
        .map_err(|e| format!("the CDM stream at {:#x}: {e}", job.stream))
}

/// The grid of `launch`, an indirect launch's words read now: the caller
/// calls it after the dispatches before it have finished (GD10).
pub fn grid(job: &Job, users: &mut UserVm, launch: &Launch) -> Result<Grid, String> {
    let slot = job.vm_slot;
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    };
    cdm::grid(&mut read, launch)
}

/// The kernel of `launch`: its USC word list at the job's USC base, and
/// the code that list names.
pub fn kernel(
    job: &Job,
    users: &mut UserVm,
    launch: &Launch,
    grid: Grid,
) -> Result<Kernel, String> {
    let what = format!("the kernel of the launch at {:#x}", launch.at);
    let va = target::usc_words(job.usc_base, launch.pipeline as u32);
    let list = background::usc(users, job.vm_slot, va, &what)?;
    let program = background::program(users, job.vm_slot, job.usc_base, &list, &what)?;
    Ok(Kernel {
        launch: *launch,
        grid,
        list,
        program,
    })
}

/// Run a compute job: each launch with threads is read, and refused by
/// name, because no kernel is dispatched yet (GF31, GD8).
pub fn run(job: &Job, users: &mut UserVm) -> Result<(), String> {
    for launch in launches(job, users)? {
        let grid = grid(job, users, &launch)?;
        if grid.is_empty() {
            continue;
        }
        let kernel = kernel(job, users, &launch, grid)?;
        return Err(format!(
            "the compute launch at {:#x} of {:?} groups of {:?} threads: kernels are not run yet",
            kernel.launch.at,
            kernel.grid.groups(),
            kernel.grid.local
        ));
    }
    Ok(())
}
