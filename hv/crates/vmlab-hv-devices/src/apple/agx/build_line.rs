//! Pipelines that several threads build in a given order while the job that
//! needs them runs (stop G3120, card #3942).
//!
//! A compute job of macOS 27.3.1 launches 112 kernels that the host's driver has
//! never built. All of them were built before the first launch, which took longer
//! than the 5 s that the guest gives the job. Here the launches start at once, and
//! each one waits for its own kernel alone. The builds of a job that was stopped
//! go on, so the guest finds them when it starts the job again.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A pipeline that is done: its key, what was given for it, and the pipeline or
/// why there is none, with the time of its build.
pub(super) struct Done<K, P> {
    pub key: K,
    pub made: Result<P, String>,
    pub took: Duration,
}

/// Where a pipeline is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// Nobody builds it.
    Nowhere,
    /// No thread has started it yet.
    Waits,
    /// A thread builds it.
    Runs,
    /// It is done and not taken.
    Done,
}

struct State<K, P> {
    waits: VecDeque<Arc<K>>,
    runs: Vec<Arc<K>>,
    done: Vec<Done<Arc<K>, P>>,
    /// The threads that have not ended.
    threads: usize,
}

struct Shared<K, P> {
    state: Mutex<State<K, P>>,
    changed: Condvar,
}

impl<K, P> Shared<K, P> {
    fn state(&self) -> MutexGuard<'_, State<K, P>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The pipelines `P` in the making, by their keys `K`, in the order of their
/// start.
pub(super) struct BuildLine<K, P> {
    shared: Arc<Shared<K, P>>,
    threads: Vec<JoinHandle<()>>,
}

impl<K, P> Default for BuildLine<K, P> {
    fn default() -> Self {
        let state = State {
            waits: VecDeque::new(),
            runs: Vec::new(),
            done: Vec::new(),
            threads: 0,
        };
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                changed: Condvar::new(),
            }),
            threads: Vec::new(),
        }
    }
}

/// A thread that ends, also by a panic: what it built is nowhere then.
struct Over<K, P> {
    shared: Arc<Shared<K, P>>,
    runs: Option<Arc<K>>,
    /// It is not counted any more.
    ended: bool,
}

impl<K, P> Over<K, P> {
    fn leave(&mut self, state: &mut State<K, P>) {
        if let Some(key) = self.runs.take() {
            state.runs.retain(|k| !Arc::ptr_eq(k, &key));
        }
    }
}

impl<K, P> Drop for Over<K, P> {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let shared = self.shared.clone();
        let mut state = shared.state();
        self.leave(&mut state);
        state.threads -= 1;
        drop(state);
        shared.changed.notify_all();
    }
}

impl<K, P> BuildLine<K, P>
where
    K: Send + Sync + 'static,
    P: Send + 'static,
{
    /// Put `keys` behind those that wait, and build them on up to `most` threads
    /// with a stack of `stack` bytes. Each thread makes its own `make`. Where no
    /// thread starts, they wait until [`Self::withdraw`] takes them back.
    pub fn put<M>(&mut self, keys: Vec<K>, most: usize, stack: usize, make: impl Fn() -> M)
    where
        M: Fn(&K) -> Result<P, String> + Send + 'static,
    {
        let missing = {
            let mut state = self.shared.state();
            state.waits.extend(keys.into_iter().map(Arc::new));
            most.min(state.waits.len()).saturating_sub(state.threads)
        };
        self.threads.retain(|t| !t.is_finished());
        for _ in 0..missing {
            self.shared.state().threads += 1;
            // Counts the thread down where it does not start.
            let over = Over {
                shared: self.shared.clone(),
                runs: None,
                ended: false,
            };
            let make = make();
            let named = std::thread::Builder::new().name("agx-build".into());
            let started = named.stack_size(stack).spawn(move || work(over, make));
            self.threads.extend(started.ok());
        }
    }

    pub fn place(&self, is: impl Fn(&K) -> bool) -> Place {
        let state = self.shared.state();
        if state.done.iter().any(|d| is(&d.key)) {
            Place::Done
        } else if state.runs.iter().any(|k| is(k)) {
            Place::Runs
        } else if state.waits.iter().any(|k| is(k)) {
            Place::Waits
        } else {
            Place::Nowhere
        }
    }

    /// Whether a thread is there to build what waits.
    pub fn works(&self) -> bool {
        self.shared.state().threads != 0
    }

    /// How many are not taken, done ones too.
    pub fn len(&self) -> usize {
        let state = self.shared.state();
        state.waits.len() + state.runs.len() + state.done.len()
    }

    /// Nobody builds it any more, if no thread has started it.
    pub fn withdraw(&self, is: impl Fn(&K) -> bool) {
        self.shared.state().waits.retain(|k| !is(k));
    }

    /// Those that are done since the last call.
    pub fn take(&self) -> Vec<Done<Arc<K>, P>> {
        std::mem::take(&mut self.shared.state().done)
    }

    /// Wait until something is done that is not taken, or for `most`.
    pub fn wait(&self, most: Duration) {
        let state = self.shared.state();
        if state.done.is_empty() {
            let waited = self.shared.changed.wait_timeout(state, most);
            drop(waited.unwrap_or_else(PoisonError::into_inner));
        }
    }

    /// Give up what waits, wait for the threads, and give what is done.
    pub fn end(&mut self) -> Vec<Done<Arc<K>, P>> {
        self.shared.state().waits.clear();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        self.take()
    }
}

/// Build one after the other until none waits.
fn work<K, P>(mut over: Over<K, P>, make: impl Fn(&K) -> Result<P, String>) {
    let shared = over.shared.clone();
    let mut state = shared.state();
    while let Some(key) = state.waits.pop_front() {
        state.runs.push(key.clone());
        over.runs = Some(key.clone());
        drop(state);
        let started = Instant::now();
        let made = make(&key);
        let took = started.elapsed();
        state = shared.state();
        over.leave(&mut state);
        state.done.push(Done { key, made, took });
        shared.changed.notify_all();
    }
    // In the same hold of the lock that found nothing: what is put behind it
    // gets a new thread.
    state.threads -= 1;
    over.ended = true;
}
