//! What a thread of the host spent (card #3581, stop G2273), to tell why a GPU
//! job was slow. In one boot of macOS 27.3.1 the textures of a compute job took
//! 5.45 s, and nothing in the log said whether the thread worked or waited, and
//! for what. Time of the thread's own code is work of ours, and time in the
//! kernel is mostly page faults and memory that the host had to free first.
//! Time in the queue is a host with no CPU free. Major page faults are memory
//! that came back from the disk. A thread that has none of it waited for another
//! thread or for the host's driver.

use std::time::Duration;

/// The use of the calling thread since its start, or between two points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    /// CPU time in the thread's own code and in the kernel.
    pub user: Duration,
    pub kernel: Duration,
    /// The time that the thread was ready to run and had no CPU.
    pub queued: Duration,
    /// Page faults that read from the disk, and the others.
    pub major: u64,
    pub minor: u64,
}

impl Spent {
    /// The use of the calling thread so far; nothing where the host does not
    /// tell.
    pub fn now() -> Self {
        // SAFETY: an all-zero rusage is a value of the type.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `usage` is a rusage of this frame that the call writes.
        if unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut usage) } != 0 {
            return Self::default();
        }
        let time = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
        };
        Self {
            user: time(usage.ru_utime),
            kernel: time(usage.ru_stime),
            queued: queued().unwrap_or_default(),
            major: usage.ru_majflt as u64,
            minor: usage.ru_minflt as u64,
        }
    }

    /// The use of the calling thread since `self`.
    pub fn since(self) -> Self {
        let now = Self::now();
        Self {
            user: now.user.saturating_sub(self.user),
            kernel: now.kernel.saturating_sub(self.kernel),
            queued: now.queued.saturating_sub(self.queued),
            major: now.major.saturating_sub(self.major),
            minor: now.minor.saturating_sub(self.minor),
        }
    }
}

/// The second number of the scheduler's line of the calling thread, in
/// nanoseconds. A kernel without it has no such file.
fn queued() -> Option<Duration> {
    let line = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    let ns = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(Duration::from_nanos(ns))
}

impl std::ops::AddAssign for Spent {
    fn add_assign(&mut self, more: Self) {
        self.user += more.user;
        self.kernel += more.kernel;
        self.queued += more.queued;
        self.major += more.major;
        self.minor += more.minor;
    }
}

impl std::fmt::Display for Spent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} us of own code, {} us in the kernel, {} us with no CPU free, {} page faults from the disk and {} others",
            self.user.as_micros(),
            self.kernel.as_micros(),
            self.queued.as_micros(),
            self.major,
            self.minor
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A thread that works has CPU time, and one that waits has none.
    #[test]
    fn work_and_a_wait_are_told_apart() {
        let part = Duration::from_millis(60);
        let from = Spent::now();
        let start = Instant::now();
        let cpu = |spent: Spent| spent.user + spent.kernel;
        while cpu(from.since()) < part && start.elapsed() < Duration::from_secs(20) {
            std::hint::black_box((0..10_000u64).sum::<u64>());
        }
        assert!(cpu(from.since()) >= part);
        let from = Spent::now();
        std::thread::sleep(part);
        assert!(cpu(from.since()) < part / 2, "{}", from.since());
    }

    /// Memory that is touched for the first time gives page faults.
    #[test]
    fn page_faults_are_counted() {
        let from = Spent::now();
        // Past what the allocator keeps, so that the pages are new.
        let size = 256 << 20;
        let mut bytes = vec![0u8; size];
        for at in (0..size).step_by(4096) {
            bytes[at] = 1;
        }
        std::hint::black_box(&bytes);
        let spent = from.since();
        assert!(spent.minor + spent.major >= 128, "{spent}");
    }
}
