//! The renderer on a thread of its own (GD36 of `GS1-GPU.md`, card #3182).
//!
//! The engine of the firmware (`queue.rs`) stays behind the lock of the GPU's
//! ASC. At the start operation of a job it hands the job to this thread with
//! the renderer and the translations ([`Hardware`]), and returns: the vCPU
//! that rang the doorbell goes on. One job is in the air at a time, so the
//! jobs keep the order of the queues. When the job is done, the thread gives
//! the hardware back with the result and calls its waker, which has the
//! firmware end the job: only then the stamps are written and the guest is
//! told.
//!
//! While a job is in the air the firmware has no renderer and no
//! translations, so nothing beside the thread can use them.
//!
//! The waker needs the lock of the ASC, and a call that holds it can wait for
//! jobs ([`super::Firmware::drain`]): it takes the result of the job by itself,
//! gives the thread the next one and waits for that. So the thread never waits
//! for the lock while a job waits for the thread (stop G1164).

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use super::queue::{Job, RenderError, Renderer};
use super::spent::Spent;
use super::uat::UserVm;

/// The name of the thread, which the line of a long job gives.
pub const NAME: &str = "agx-render";

/// How long a waker waits for the lock of the ASC before the thread looks for
/// a next job.
pub const WAKE_WAIT: Duration = Duration::from_micros(200);

/// What runs a job: the renderer, and the user contexts' translations.
pub struct Hardware {
    pub renderer: Box<dyn Renderer>,
    pub users: UserVm,
    /// The GPU lost its state: the thread resets the renderer before its next
    /// job ([`super::Firmware::power_off`]).
    pub lost: bool,
}

/// A job that is done, with the hardware that ran it.
pub struct Landed {
    pub hardware: Hardware,
    pub result: Result<(), RenderError>,
    /// What the thread spent on the job.
    pub spent: Spent,
}

/// The thread. It ends when this is dropped, after the job in the air.
pub struct RenderThread {
    jobs: Option<Sender<(Job, Hardware)>>,
    landed: Receiver<Landed>,
    thread: Option<JoinHandle<()>>,
}

impl RenderThread {
    /// Start the thread, which calls `wake` after each job until it says
    /// `true`: the firmware was told. It says `false` after [`WAKE_WAIT`] when
    /// another call has the firmware.
    pub fn start(wake: impl Fn() -> bool + Send + 'static) -> std::io::Result<Self> {
        let (jobs, taken) = channel::<(Job, Hardware)>();
        let (done, landed) = channel();
        let thread = std::thread::Builder::new()
            .name(NAME.into())
            .spawn(move || {
                let mut next = taken.recv().ok();
                while let Some((job, mut hardware)) = next {
                    let from = Spent::now();
                    if std::mem::take(&mut hardware.lost) {
                        hardware.renderer.reset();
                    }
                    let result = hardware.renderer.run_beside(&job, &mut hardware.users);
                    let spent = from.since();
                    let landed = Landed {
                        hardware,
                        result,
                        spent,
                    };
                    if done.send(landed).is_err() {
                        return;
                    }
                    next = loop {
                        // A next job is here: whoever sent it had the hardware
                        // back, so it knows that this one is done.
                        match taken.try_recv() {
                            Ok(job) => break Some(job),
                            Err(TryRecvError::Disconnected) => return,
                            Err(TryRecvError::Empty) if wake() => break taken.recv().ok(),
                            Err(TryRecvError::Empty) => {}
                        }
                    };
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            landed,
            thread: Some(thread),
        })
    }

    /// Run `job`: [`Self::landed`] or [`Self::wait`] gives the hardware back.
    pub(super) fn fly(&self, job: Job, hardware: Hardware) {
        let jobs = self.jobs.as_ref().expect("the thread runs");
        assert!(
            jobs.send((job, hardware)).is_ok(),
            "the render thread ended"
        );
    }

    /// The job in the air, if it is done.
    pub(super) fn landed(&self) -> Option<Landed> {
        match self.landed.try_recv() {
            Ok(landed) => Some(landed),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => panic!("the render thread ended"),
        }
    }

    /// Wait for the job in the air, `most` at most.
    pub(super) fn wait_for(&self, most: Duration) -> Option<Landed> {
        match self.landed.recv_timeout(most) {
            Ok(landed) => Some(landed),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => panic!("the render thread ended"),
        }
    }

    /// Wait for the job in the air.
    pub(super) fn wait(&self) -> Landed {
        self.landed.recv().expect("the render thread ended")
    }
}

impl Drop for RenderThread {
    fn drop(&mut self) {
        self.jobs = None;
        // The waker can hold the last owner of the GPU, and then this is the
        // thread itself, which ends after it.
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != std::thread::current().id()
        {
            let _ = thread.join();
        }
    }
}
