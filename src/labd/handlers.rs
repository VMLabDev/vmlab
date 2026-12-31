//! Bounded event handler dispatch (PRD §8.2).
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio::task::{Id, JoinSet};
use tokio_util::sync::CancellationToken;

use super::provisioning::OutputLines;
use super::{LabRuntime, matching_handler_runs};
use crate::proto::Event;

const MAX_RUNS: usize = 8;

#[derive(PartialEq, Eq)]
struct Binding {
    script: PathBuf,
    event: String,
    machine: String,
}

#[derive(Default)]
struct Dispatch {
    running: HashMap<Id, Binding>,
    // A restart can finish before we read the start event it emitted.
    // Keep its binding guarded through the current broadcast backlog.
    queued: Vec<(u64, Binding)>,
    cursor: u64,
}

impl Dispatch {
    fn finished(&mut self, id: Id, backlog: usize) {
        if let Some(binding) = self.running.remove(&id)
            && backlog != 0
        {
            self.queued.push((self.cursor + backlog as u64, binding));
        }
    }

    fn advance(&mut self, count: u64) {
        self.cursor += count;
        self.queued.retain(|(end, _)| *end >= self.cursor);
    }

    fn lagged(&mut self, skipped: u64) {
        tracing::warn!(skipped, "handler dispatch lagged, events lost");
        self.advance(skipped);
    }

    fn refusal(&self, binding: &Binding) -> Option<&'static str> {
        if self.running.values().any(|b| b == binding)
            || self.queued.iter().any(|(_, b)| b == binding)
        {
            Some("handler already running for this event and machine")
        } else if self.running.len() >= MAX_RUNS {
            Some("handler concurrency limit reached")
        } else {
            None
        }
    }
}

pub(super) async fn dispatch(
    runtime: Arc<LabRuntime>,
    mut rx: Receiver<Event>,
    cancel: CancellationToken,
) {
    let mut runs = JoinSet::<()>::new();
    let mut state = Dispatch::default();
    loop {
        let event = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            Some(result) = runs.join_next_with_id(), if !runs.is_empty() => {
                let id = match result {
                    Ok((id, ())) => id,
                    Err(error) => {
                        tracing::warn!(%error, "handler task failed");
                        error.id()
                    }
                };
                state.finished(id, rx.len());
                continue;
            }
            result = rx.recv() => match result {
                Ok(event) => event,
                Err(RecvError::Lagged(skipped)) => {
                    state.lagged(skipped);
                    continue;
                }
                Err(RecvError::Closed) => break,
            },
        };
        state.advance(1);
        for (script, event) in matching_handler_runs(&runtime, &event) {
            let binding = Binding {
                script: script.clone(),
                event: event.name.clone(),
                machine: event.vm.clone(),
            };
            if let Some(reason) = state.refusal(&binding) {
                tracing::warn!(
                    %reason, script = %script.display(), event = %event.name, machine = %event.vm,
                    "skipping handler run"
                );
                continue;
            }
            let lab = runtime.clone();
            let task = runs.spawn(async move {
                let lines = OutputLines::new(Arc::new(|line| {
                    tracing::info!(target: "handler", "{}", line.trim_end_matches(['\r', '\n']));
                }));
                crate::scripting::run_event_handler(lab, &script, event, lines.sink()).await;
                lines.flush();
            });
            state.running.insert(task.id(), binding);
        }
    }
    // Share the dispatch task's shutdown grace. Aborting it drops the set
    // and aborts any stragglers.
    while runs.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(machine: usize) -> Binding {
        Binding {
            script: "hook.jrh".into(),
            event: "vm.started".into(),
            machine: machine.to_string(),
        }
    }

    #[tokio::test]
    async fn concurrent_runs_are_bounded_across_machines() {
        let mut state = Dispatch::default();
        let mut runs = JoinSet::new();
        for machine in 0..MAX_RUNS {
            assert_eq!(state.refusal(&binding(machine)), None);
            let task = runs.spawn(std::future::pending::<()>());
            state.running.insert(task.id(), binding(machine));
        }
        assert!(state.refusal(&binding(MAX_RUNS)).is_some());
        let id = *state.running.keys().next().unwrap();
        state.finished(id, 0);
        assert_eq!(state.refusal(&binding(MAX_RUNS)), None);
    }

    #[tokio::test]
    async fn restart_cannot_reenter_even_when_dispatch_lags() {
        let mut state = Dispatch::default();
        let task = tokio::spawn(async {});
        state.running.insert(task.id(), binding(1));
        assert!(state.refusal(&binding(1)).is_some());
        assert_eq!(state.refusal(&binding(2)), None);

        let (tx, mut rx) = tokio::sync::broadcast::channel(1);
        tx.send(()).unwrap();
        tx.send(()).unwrap();
        state.finished(task.id(), rx.len());
        task.await.unwrap();
        let Err(RecvError::Lagged(skipped)) = rx.recv().await else {
            panic!("expected broadcast lag");
        };
        state.lagged(skipped);
        rx.recv().await.unwrap();
        state.advance(1);
        assert!(state.refusal(&binding(1)).is_some());
        state.advance(1);
        assert_eq!(state.refusal(&binding(1)), None);
    }
}
