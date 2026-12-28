//! A debug switch that holds one GPU job back (card #3220, stop G1301), to
//! see what a guest does when a job takes too long. It is off by default:
//! the machine turns it on when [`HOLD_ENV`] names a file as the machine is
//! made.
//!
//! Before each job the renderer looks for that file. Its text is an order: a
//! pipe (`vertex`, `fragment` or `compute`) and a time in milliseconds, for
//! example `compute 8000`. The next job of that pipe takes the order, which
//! removes the file, and starts that much later. To the guest it is a job
//! that runs that long. Past [`JOB_DEADLINE_NS`] it ends as every late job.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::queue::{JOB_DEADLINE_NS, Job, RenderError, Renderer, Stop};
use super::uat::UserVm;

/// The environment variable of vmlab-hv that names the file of the order.
pub const HOLD_ENV: &str = "VMLAB_HV_AGX_HOLD";

/// How often a job that is held looks whether it goes on.
const STEP: Duration = Duration::from_millis(1);

/// A renderer whose jobs wait for the orders in a file.
pub struct Held {
    inner: Box<dyn Renderer>,
    order: PathBuf,
    stop: Stop,
    /// [`JOB_DEADLINE_NS`], less in a test.
    pub(super) deadline: Duration,
}

/// The pipe and the time of an order.
fn parse(order: &str) -> Option<(u32, Duration)> {
    let (name, ms) = order.trim().split_once(' ')?;
    let pipe = ["vertex", "fragment", "compute"]
        .iter()
        .position(|n| *n == name)?;
    Some((pipe as u32, Duration::from_millis(ms.trim().parse().ok()?)))
}

impl Held {
    pub fn new(inner: Box<dyn Renderer>, order: PathBuf) -> Self {
        Self {
            inner,
            order,
            stop: Stop::default(),
            deadline: Duration::from_nanos(JOB_DEADLINE_NS),
        }
    }

    /// The time of the order for a job of `pipe`, which takes the order.
    fn take(&self, pipe: u32) -> Option<Duration> {
        let order = std::fs::read_to_string(&self.order).ok()?;
        let (_, time) = parse(&order).filter(|(of, _)| *of == pipe)?;
        std::fs::remove_file(&self.order).ok()?;
        Some(time)
    }

    fn wait(&self, time: Duration) -> Result<(), RenderError> {
        let started = Instant::now();
        while started.elapsed() < time {
            if self.stop.load(Ordering::SeqCst) {
                return Err(RenderError::Stopped(format!(
                    "a job that {HOLD_ENV} held, stopped by the halt of the firmware"
                )));
            }
            if started.elapsed() >= self.deadline {
                return Err(RenderError::Late(format!(
                    "a job that {HOLD_ENV} held past its deadline"
                )));
            }
            std::thread::sleep(STEP);
        }
        Ok(())
    }
}

impl Held {
    /// Hold `job` back when the file says so.
    fn holds(&mut self, job: &Job) -> Result<(), RenderError> {
        if let Some(time) = self.take(job.pipe) {
            log::warn!(
                "apple/agx: {HOLD_ENV} holds a job of pipe {} for {} ms",
                job.pipe,
                time.as_millis()
            );
            self.wait(time)?;
        }
        Ok(())
    }
}

impl Renderer for Held {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        self.holds(job)?;
        self.inner.run(job, users)
    }

    fn run_beside(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        self.holds(job)?;
        self.inner.run_beside(job, users)
    }

    fn stop_by(&mut self, stop: Stop) {
        self.stop = stop.clone();
        self.inner.stop_by(stop);
    }

    fn prepare(&mut self) {
        self.inner.prepare();
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}
