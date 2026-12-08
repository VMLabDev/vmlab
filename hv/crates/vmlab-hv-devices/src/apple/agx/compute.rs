//! A compute job (phase asahi GS2, card GZ14 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-e, GD9, GD10): the CDM stream
//! of the job walked at its start operation ([`super::cdm`]), and for each
//! launch its grid and its kernel, the USC word list and the code it names
//! read as GP-b reads a shader's, translated as a kernel of the launch's
//! local size (GZ14b) with the uniforms its words fill.
//!
//! [`run`] runs the launches in the order of the stream (GZ14c): each launch
//! with threads is one dispatch of a [`Dispatcher`], recorded after the
//! dispatches before it with a barrier between them (GD9). The words of an
//! indirect launch are read from guest memory after the dispatches before it
//! have finished (GD10): [`run`] asks the dispatcher to wait first. The job's
//! stamp is written by the caller when [`run`] returns, which is after the
//! last dispatch has finished, because it ends with a wait (GD9).
//!
//! A launch the walk, the grid or the translation refuses fails the job by
//! name (GD8). Before GZ14 a compute job completed with nothing done (GF31).

use vmlab_hv_agx::program::Program;
use vmlab_hv_agx::translate::{self, Bindings, Stage};

use super::background;
use super::cdm::{self, Grid, Launch, Size};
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

/// One launch as the device records it: the translated kernel of its local
/// size, the uniforms its USC words fill, and its grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispatch {
    /// Where the launch is in the stream, for the errors.
    pub at: u64,
    pub spirv: Vec<u32>,
    pub uniforms: Vec<u8>,
    pub grid: Grid,
    /// The bytes of local memory of a thread group (GZ15).
    pub local_bytes: u32,
}

impl Dispatch {
    /// The push constants of the kernel after the address table's two
    /// addresses: the global size, one 64-bit word an axis
    /// (`translate::PUSH_GLOBAL`).
    pub fn global_words(&self) -> [u8; 24] {
        let mut out = [0u8; 24];
        for (d, size) in self.grid.global.iter().enumerate() {
            out[8 * d..8 * d + 8].copy_from_slice(&u64::from(*size).to_le_bytes());
        }
        out
    }
}

/// What runs the dispatches of a job: the Vulkan device (`vulkan.rs`), or a
/// recorder in the tests.
pub trait Dispatcher {
    /// Record `dispatch` after the dispatches before it, with a barrier
    /// between them: it sees their stores.
    fn dispatch(&mut self, users: &mut UserVm, dispatch: Dispatch) -> Result<(), String>;
    /// Run what is recorded and wait for it: guest memory then holds every
    /// store of the dispatches so far.
    fn wait(&mut self, users: &mut UserVm) -> Result<(), String>;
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

/// The dispatch of `kernel`: its program translated as a kernel of its
/// launch's local size (GZ14b), and the uniforms its USC words fill. What
/// the translation refuses, and a kernel that names textures or writes an
/// image (GZ16), is refused by name.
pub fn translate(job: &Job, users: &mut UserVm, kernel: &Kernel) -> Result<Dispatch, String> {
    let what = format!("the kernel of the launch at {:#x}", kernel.launch.at);
    if !kernel.list.textures.is_empty() {
        return Err(format!("{what} names textures, which GZ16 binds"));
    }
    let local_bytes = local_bytes(&kernel.list).map_err(|e| format!("{what}: {e}"))?;
    let bindings = Bindings {
        local_size: kernel.grid.local,
        local_bytes,
        ..Bindings::default()
    };
    let t = translate::translate(&kernel.program, Stage::Kernel, &bindings)
        .map_err(|e| format!("{what}: {e}"))?;
    let i = &t.interface;
    if !i.textures.is_empty() || !i.images.is_empty() {
        return Err(format!(
            "{what} samples or writes an image, which GZ16 binds"
        ));
    }
    let uniforms = background::uniforms(users, job.vm_slot, &kernel.list, i.uniform_halves)?;
    Ok(Dispatch {
        at: kernel.launch.at,
        spirv: t.spirv,
        uniforms,
        grid: kernel.grid,
        local_bytes,
    })
}

/// The bytes of local memory a kernel's `USC Shared` word names (GF22,
/// GZ15): none without the word or its flag. A kernel's layout is
/// `Vertex/compute`; an imageblock layout is a fragment program's, and is
/// refused by name.
pub fn local_bytes(list: &UscList) -> Result<u32, String> {
    match list.shared {
        Some(w) if w.uses => {
            if w.layout != target::SHARED_LAYOUT_COMPUTE {
                return Err(format!(
                    "a USC Shared word of layout {:#x}, not the Vertex/compute of a kernel",
                    w.layout
                ));
            }
            Ok(w.bytes)
        }
        _ => Ok(0),
    }
}

/// Run a compute job: each launch with threads is translated and given to
/// `device` in the order of the stream, and the job ends with a wait, so
/// that its stamp follows the last dispatch (GD9).
pub fn run(job: &Job, users: &mut UserVm, device: &mut dyn Dispatcher) -> Result<(), String> {
    let mut pending = false;
    for launch in launches(job, users)? {
        // GD10: an indirect launch's words may be the stores of the
        // dispatches before it.
        if pending && !matches!(launch.size, Size::Direct { .. }) {
            device.wait(users)?;
            pending = false;
        }
        let grid = grid(job, users, &launch)?;
        if grid.is_empty() {
            continue;
        }
        let kernel = kernel(job, users, &launch, grid)?;
        let dispatch = translate(job, users, &kernel)?;
        device.dispatch(users, dispatch)?;
        pending = true;
    }
    if pending {
        device.wait(users)?;
    }
    Ok(())
}

/// The dispatcher of a renderer whose device did not open: the launches
/// are walked and translated, so that a refusal still fails the job by
/// name, and nothing runs.
pub struct NoDevice;

impl Dispatcher for NoDevice {
    fn dispatch(&mut self, _: &mut UserVm, _: Dispatch) -> Result<(), String> {
        Ok(())
    }

    fn wait(&mut self, _: &mut UserVm) -> Result<(), String> {
        Ok(())
    }
}
