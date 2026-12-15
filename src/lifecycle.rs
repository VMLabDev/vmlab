//! Cooperative shutdown for daemon background tasks.
//!
//! A [`TaskGroup`] owns a [`CancellationToken`] and the join handles of the
//! long-lived tasks a daemon spawns (disk watchdog, event→handler dispatch,
//! in-flight handler scripts). Shutdown cancels the token and then joins
//! every registered task under one grace deadline, aborting stragglers — so
//! daemon exit is deterministic instead of racing detached tasks.
//!
//! Tasks owned by droppable structures keep their existing semantics
//! (gateway tasks abort when their handle drops, switch ports exit on
//! socket EOF, NAT pumps end when their channel closes); the group is for
//! tasks that would otherwise only stop at `process::exit`.

use std::sync::Mutex;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::sync::LockRecover;

type Tasks = Vec<(&'static str, JoinHandle<()>)>;

pub struct TaskGroup {
    cancel: CancellationToken,
    // Taking the handles permanently closes registration.
    tasks: Mutex<Option<Tasks>>,
}

impl TaskGroup {
    pub fn new() -> Self {
        Self {
            cancel: CancellationToken::new(),
            tasks: Mutex::new(Some(Vec::new())),
        }
    }

    /// The group's cancellation signal, for tasks that need to select on it
    /// without being registered here.
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Spawn a task and register it for joined shutdown. The future should
    /// watch [`Self::cancel_token`] if it loops. After shutdown begins the
    /// future is dropped without polling it.
    pub fn spawn<F>(&self, name: &'static str, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        // Hold the lock across spawn so a late handler cannot start running
        // on another worker before we decide whether to admit it.
        if let Some(tasks) = self.tasks.lock_recover().as_mut() {
            Self::register(tasks, name, tokio::spawn(fut));
        }
    }

    /// Register an already-spawned task or abort it if shutdown has begun.
    pub fn adopt(&self, name: &'static str, handle: JoinHandle<()>) {
        if let Some(tasks) = self.tasks.lock_recover().as_mut() {
            Self::register(tasks, name, handle);
        } else {
            handle.abort();
        }
    }

    fn register(tasks: &mut Tasks, name: &'static str, handle: JoinHandle<()>) {
        // Registrations accumulate over the daemon's lifetime (one per
        // handler run); shed finished entries as we go.
        tasks.retain(|(_, h)| !h.is_finished());
        tasks.push((name, handle));
    }

    /// Close registration, cancel the group and join every task within `grace`.
    /// Tasks still running at the deadline are aborted (and logged), so the
    /// caller can exit knowing nothing useful was left mid-flight silently.
    pub async fn shutdown(&self, grace: Duration) {
        let tasks = self.tasks.lock_recover().take().unwrap_or_default();
        self.cancel.cancel();
        let deadline = tokio::time::Instant::now() + grace;
        for (name, handle) in tasks {
            let abort = handle.abort_handle();
            if tokio::time::timeout_at(deadline, handle).await.is_err() {
                tracing::warn!(task = name, "shutdown grace expired; aborting task");
                abort.abort();
            }
        }
    }
}

impl Default for TaskGroup {
    fn default() -> Self {
        Self::new()
    }
}

/// Resolve on the first SIGTERM, SIGINT or SIGHUP.
///
/// Both daemons used to run until the `shutdown` command called
/// `process::exit`, so a `systemctl stop`, a host shutdown, a `pkill vmlab` or
/// a closed terminal skipped every bit of teardown and left QEMU, swtpm,
/// virtiofsd and smbd running with nothing managing them. Awaiting this instead
/// of `future::pending()` routes those signals through the same teardown.
///
/// If a handler cannot be installed at all, this never resolves — the daemon
/// then behaves exactly as it did before, exiting only via `shutdown`.
pub async fn termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut streams = Vec::new();
        for kind in [
            SignalKind::terminate(),
            SignalKind::interrupt(),
            SignalKind::hangup(),
        ] {
            match signal(kind) {
                Ok(s) => streams.push(s),
                Err(e) => tracing::warn!("cannot install {kind:?} handler: {e}"),
            }
        }
        if streams.is_empty() {
            std::future::pending::<()>().await;
            return;
        }
        let waits: Vec<_> = streams
            .iter_mut()
            .map(|s| {
                Box::pin(s.recv()) as std::pin::Pin<Box<dyn Future<Output = Option<()>> + Send>>
            })
            .collect();
        futures::future::select_all(waits).await;
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_joins_cooperative_tasks() {
        let group = TaskGroup::new();
        let token = group.cancel_token();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        group.spawn("looper", async move {
            token.cancelled().await;
            let _ = tx.send(());
        });
        group.shutdown(Duration::from_secs(5)).await;
        rx.await.expect("task observed cancellation before exit");
    }

    #[tokio::test]
    async fn shutdown_rejects_handlers_spawned_by_the_exiting_dispatcher() {
        let group = std::sync::Arc::new(TaskGroup::new());
        let dispatcher = group.clone();
        let token = group.cancel_token();
        let (tx, rx) = tokio::sync::oneshot::channel();
        group.spawn("handler-dispatch", async move {
            token.cancelled().await;
            dispatcher.spawn("handler-run", async move {
                let _ = tx.send(());
            });
        });
        group.shutdown(Duration::from_secs(5)).await;
        assert!(rx.await.is_err(), "late handler ran");
    }

    #[tokio::test]
    async fn shutdown_aborts_late_adoptions() {
        let group = TaskGroup::new();
        group.shutdown(Duration::ZERO).await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let handle = tokio::spawn(async move {
            let _ = tx.send(());
        });
        group.adopt("late", handle);
        assert!(rx.await.is_err(), "late task was detached");
    }

    #[tokio::test]
    async fn shutdown_survives_a_stuck_task() {
        let group = TaskGroup::new();
        group.spawn("stuck", async {
            futures::future::pending::<()>().await;
        });
        // Must return despite the task never finishing.
        group.shutdown(Duration::from_millis(50)).await;
    }
}
