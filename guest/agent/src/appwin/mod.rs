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

/// Keep the first failure's deadline across all retries.
pub fn capture_retry_deadline(previous: Option<Instant>, now: Instant) -> Option<Instant> {
    let deadline = previous.unwrap_or_else(|| now + Duration::from_secs(2));
    (now < deadline).then_some(deadline)
}
