//! The apps console's capture helper, its portable half (DESIGN.md H1 to H6):
//! the slot writer and the heap of the window device (`region`), the lines of
//! the pipes between the agent and the helper (`lines`), which windows the
//! helper serves (`tracker`), and files dropped on them (`drops`). The Windows half is `windows/appwin`.

// Parts of the writer's API serve the tests here and vmlab-hv's test of the
// same file (`window_writer.rs`), not the helper.
#![allow(dead_code)]

use std::time::{Duration, Instant};

pub mod drops;
pub mod lines;
pub mod region;
pub mod tracker;

#[cfg(test)]
mod tests;

/// How long a newly shown window that Windows.Graphics.Capture refuses is
/// tried again, from its first refusal, and the fewest tries it gets before
/// it is refused for good. A guest that stalls (a fresh logon, a busy disk)
/// runs no tries while it stalls, so the time alone would refuse a window that
/// was never tried again.
pub const CAPTURE_RETRY_FOR: Duration = Duration::from_secs(15);
pub const CAPTURE_RETRY_TRIES: u32 = 40;

/// A newly shown window that the capture refused so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureRetry {
    /// The first refusal.
    pub first: Instant,
    /// The refusals so far.
    pub tries: u32,
}

/// The window's retry after one more refusal at `now`, or `None` when it has
/// had both [`CAPTURE_RETRY_FOR`] and [`CAPTURE_RETRY_TRIES`] and is refused
/// for good.
pub fn capture_retry(previous: Option<CaptureRetry>, now: Instant) -> Option<CaptureRetry> {
    let retry = match previous {
        Some(p) => CaptureRetry {
            first: p.first,
            tries: p.tries.saturating_add(1),
        },
        None => CaptureRetry {
            first: now,
            tries: 1,
        },
    };
    let expired = now.saturating_duration_since(retry.first) >= CAPTURE_RETRY_FOR
        && retry.tries >= CAPTURE_RETRY_TRIES;
    (!expired).then_some(retry)
}
