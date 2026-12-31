//! The requests of the kernel that have no answer yet. A program waits for each
//! of them, for as long as the client is only slow. One that waits for long gets a
//! line in the log, so that a lost answer leaves a sign.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use tracing::warn;

/// A request that waits for longer than this is told about, one time.
const LATE: Duration = Duration::from_secs(60);

/// How often somebody looks for them.
const LOOK: Duration = Duration::from_secs(5);

struct Waiting {
    kind: &'static str,
    since: Instant,
    is_told: bool,
}

/// By the number that the kernel gave each one.
#[derive(Default)]
pub(super) struct Pending(Mutex<HashMap<u64, Waiting>>);

/// A request waits while this value lives.
pub(super) struct Place {
    pending: Arc<Pending>,
    number: u64,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.pending.lock().remove(&self.number);
    }
}

impl Pending {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Waiting>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(self: &Arc<Self>, number: u64, kind: &'static str) -> Place {
        let waiting = Waiting {
            kind,
            since: Instant::now(),
            is_told: false,
        };
        self.lock().insert(number, waiting);
        Place {
            pending: self.clone(),
            number,
        }
    }

    /// The kind, the number and the age of those that nobody was told about yet
    /// and that wait for too long.
    fn late(&self, now: Instant) -> Vec<(&'static str, u64, Duration)> {
        let mut late = Vec::new();
        for (number, waiting) in self.lock().iter_mut() {
            let age = now.saturating_duration_since(waiting.since);
            if age >= LATE && !std::mem::replace(&mut waiting.is_told, true) {
                late.push((waiting.kind, *number, age));
            }
        }
        late
    }

    /// The same of all.
    #[cfg(test)]
    pub fn all(&self) -> Vec<(&'static str, u64, Duration)> {
        let waiting = self.lock();
        let all = waiting.iter();
        all.map(|(number, of)| (of.kind, *number, of.since.elapsed()))
            .collect()
    }
}

/// Tells about late requests until the mount is gone.
pub(super) async fn watch(pending: Weak<Pending>) {
    loop {
        tokio::time::sleep(LOOK).await;
        let Some(pending) = pending.upgrade() else {
            return;
        };
        for (kind, number, age) in pending.late(Instant::now()) {
            // No path and no content: the log is no place for them.
            warn!(
                "a program has waited for {} s for the files of a client: {kind}, request {number}",
                age.as_secs()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_request_is_told_about_one_time() {
        let pending = Arc::<Pending>::default();
        let read = pending.add(4, "read");
        let open = pending.add(6, "open");
        let start = Instant::now();
        assert_eq!(pending.late(start + LATE / 2), []);
        drop(open);
        let late = pending.late(start + LATE);
        assert!(
            matches!(late[..], [("read", 4, age)] if age >= LATE),
            "{late:?}"
        );
        assert_eq!(pending.late(start + LATE * 2), []);
        assert_eq!(pending.all().len(), 1);
        drop(read);
        assert!(pending.all().is_empty());
    }
}
