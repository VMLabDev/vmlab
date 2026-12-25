//! A debug check of the writes into guest memory that come after a job is
//! over (card #3179, stop G1003). It is off by default: the machine turns
//! it on when `VMLAB_HV_LOG` names the log target [`LATE_LOG`] at debug as
//! the machine is made.
//!
//! The kernel of a macOS guest stopped a few times because freed memory was
//! changed, with a time of its own counter as the new value. This check
//! gives the two things that such a stop needs: when each job ended, in
//! ticks of that counter, and each write of the model from then until the
//! next job begins, with its address in RAM. A write that the GPU of the
//! host makes by itself goes through no function here and is not seen.

use std::sync::Arc;

use super::Clock;

/// The log target of the check:
/// `VMLAB_HV_LOG=warn,vmlab_hv_devices::apple::agx::late=debug`.
pub const LATE_LOG: &str = "vmlab_hv_devices::apple::agx::late";

/// The check, or nothing when it is off.
pub type Watch = Option<Arc<LateWrites>>;

/// Where the lines of the check go.
pub type Say = Box<dyn Fn(String) + Send + Sync>;

/// The job that ended last, until the next one begins.
struct Ended {
    job: String,
    tick: u64,
}

pub struct LateWrites {
    /// The counter that the guest reads.
    count: Clock,
    say: Say,
    ended: parking_lot::Mutex<Option<Ended>>,
}

impl LateWrites {
    pub fn new(count: Clock, say: Say) -> Arc<Self> {
        let ended = parking_lot::Mutex::new(None);
        Arc::new(Self { count, say, ended })
    }

    /// The check with its lines in the log. Whether it is on is the
    /// caller's choice: the recorder of vmlab-hv takes every record, so
    /// `log::log_enabled!` is always true there.
    pub fn in_log(count: Clock) -> Arc<Self> {
        Self::new(
            count,
            Box::new(|line| log::debug!(target: LATE_LOG, "{line}")),
        )
    }

    /// A job begins: the writes from here are its own.
    pub fn begins(&self) {
        *self.ended.lock() = None;
    }

    /// The stamps of `job` are in guest memory: the driver may free what
    /// the job used.
    pub fn ends(&self, job: String) {
        let tick = (self.count)();
        (self.say)(format!("{job} ended at tick {tick}"));
        *self.ended.lock() = Some(Ended { job, tick });
    }

    /// The model wrote `bytes` at `phys` of RAM, at `va` in `space`.
    pub fn wrote(&self, space: &str, va: u64, phys: u64, bytes: usize) {
        if let Some(Ended { job, tick }) = &*self.ended.lock() {
            let after = (self.count)().saturating_sub(*tick);
            (self.say)(format!(
                "a late write, {after} ticks after the end of {job}: {bytes} bytes at {va:#x} of {space}, RAM {phys:#x}"
            ));
        }
    }
}
