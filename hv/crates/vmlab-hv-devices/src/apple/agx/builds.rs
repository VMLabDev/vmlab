//! The host pipelines that are built beside the jobs (G2670, card #3645).
//!
//! The host's compiler takes 10 to 20 s for a shader of 700,000 words when its
//! own cache does not have it. The guest has other work in that time, and a
//! job has [`JOB_DEADLINE_NS`](super::cdm::JOB_DEADLINE_NS) alone. So the job
//! that needs such a pipeline does not start: a thread builds the pipeline, the
//! firmware runs the jobs of the other queues, and starts the job again when
//! the pipeline is there ([`RenderError::Builds`](super::queue::RenderError)).

use std::collections::HashSet;
use std::hash::Hash;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::queue::Built;

/// A pipeline that is built, or why not, and the time that it took.
type Made<P> = (Result<P, String>, Duration);

struct Running<K, P> {
    key: K,
    built: Built,
    thread: JoinHandle<Made<P>>,
}

/// The pipelines `P` in the making, by their keys `K`.
pub(super) struct Builds<K, P> {
    running: Vec<Running<K, P>>,
    refused: HashSet<K>,
}

impl<K, P> Default for Builds<K, P> {
    fn default() -> Self {
        Self {
            running: Vec::new(),
            refused: HashSet::new(),
        }
    }
}

/// The word to the waiting job, also after a panic of the thread.
struct Over(Built);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.over();
    }
}

impl<K: Clone + Eq + Hash, P: Send + 'static> Builds<K, P> {
    /// Build the pipeline of `key` on a thread of its own, with `most` of them
    /// at once. `None` when there is no room, or no thread.
    pub fn start(
        &mut self,
        key: &K,
        most: usize,
        stack: usize,
        make: impl FnOnce() -> Result<P, String> + Send + 'static,
    ) -> Option<Built> {
        if self.running.len() >= most {
            return None;
        }
        let built = Built::default();
        let over = Over(built.clone());
        let thread = std::thread::Builder::new()
            .name("agx-build".into())
            .stack_size(stack)
            .spawn(move || {
                let _over = over;
                let started = Instant::now();
                (make(), started.elapsed())
            })
            .ok()?;
        self.running.push(Running {
            key: key.clone(),
            built: built.clone(),
            thread,
        });
        Some(built)
    }

    /// What says that the pipeline of `key` is there, while it is built.
    pub fn of(&self, key: &K) -> Option<Built> {
        let mut running = self.running.iter();
        running.find(|r| r.key == *key).map(|r| r.built.clone())
    }

    /// The one that was started first.
    pub fn first(&self) -> Option<Built> {
        self.running.first().map(|r| r.built.clone())
    }

    /// Whether the host refused the pipeline of `key`. The draw then builds it
    /// itself, and gives the refusal; the next one tries again.
    pub fn was_refused(&mut self, key: &K) -> bool {
        self.refused.remove(key)
    }

    /// The pipelines that are there since the last call, or with `all` each
    /// one, which waits for the last.
    pub fn take(&mut self, all: bool) -> Vec<(K, P, Duration)> {
        let mut out = Vec::new();
        for at in (0..self.running.len()).rev() {
            if !all && !self.running[at].built.is_over() {
                continue;
            }
            let Running { key, thread, .. } = self.running.remove(at);
            match thread.join() {
                Ok((Ok(made), took)) => out.push((key, made, took)),
                Ok((Err(why), _)) => {
                    log::debug!("apple/agx: a pipeline is not built beside the jobs: {why}");
                    self.refused.insert(key);
                }
                Err(_) => {
                    self.refused.insert(key);
                }
            }
        }
        out
    }
}
