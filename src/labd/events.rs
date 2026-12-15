//! Event emission + JSON-lines event history (PRD §8.1, §8.3). Every event
//! goes three places: the daemon's broadcast stream (CLI subscribers + the
//! supervisor's aggregate), the lab's event-history file, and the tracing
//! log. Synthetic template builds broadcast only.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::Value;

use crate::logs::AppendLog;
use crate::proto::Event;
use crate::sync::LockRecover;

pub struct EventLog {
    lab: String,
    file: Option<Mutex<AppendLog>>,
    tx: tokio::sync::broadcast::Sender<Event>,
}

impl EventLog {
    /// `~/.local/state/vmlab/labs/<lab>/events.jsonl`
    pub fn history_path(lab: &str) -> PathBuf {
        crate::paths::state_dir()
            .join("labs")
            .join(lab)
            .join("events.jsonl")
    }

    pub fn new(lab: &str, tx: tokio::sync::broadcast::Sender<Event>) -> anyhow::Result<Self> {
        Ok(Self {
            lab: lab.to_string(),
            // Rotating: event history is append-only for the life of a lab.
            file: Some(Mutex::new(AppendLog::open(Self::history_path(lab)))),
            tx,
        })
    }

    /// Build events go to live subscribers only. The supervisor's tracing
    /// log would otherwise keep a second copy of every event payload.
    pub(crate) fn for_build(lab: &str, tx: tokio::sync::broadcast::Sender<Event>) -> Self {
        Self {
            lab: lab.to_owned(),
            file: None,
            tx,
        }
    }

    pub(super) fn is_build(&self) -> bool {
        self.file.is_none()
    }

    pub fn emit(&self, event: &str, data: Value) {
        let ev = Event::new(event, self.lab.clone(), data);
        let Some(file) = &self.file else {
            let _ = self.tx.send(ev);
            return;
        };
        tracing::info!(event = %ev.event, data = %ev.data, "event");
        if let Ok(line) = serde_json::to_string(&ev) {
            // `lock_recover`, not `if let Ok(..)`: a panic anywhere else in the
            // daemon while this lock was held would otherwise silently end
            // event history for the rest of the daemon's life.
            file.lock_recover().write_line(&line);
        }
        let _ = self.tx.send(ev);
    }

    /// Every event emitted from now on — what a test asserts on.
    #[cfg(test)]
    pub(super) fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    #[cfg(test)]
    pub(super) fn recording(
        lab: &str,
        path: PathBuf,
    ) -> (
        std::sync::Arc<Self>,
        tokio::sync::broadcast::Receiver<Event>,
    ) {
        let (tx, rx) = tokio::sync::broadcast::channel(16);
        (
            std::sync::Arc::new(Self {
                lab: lab.to_string(),
                file: Some(Mutex::new(AppendLog::open(path))),
                tx,
            }),
            rx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn build_events_are_live_only_and_vm_logs_leave_with_the_workdir() {
        use std::os::unix::fs::PermissionsExt as _;

        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        let guard = crate::template::build::claim_workdir(&work).unwrap();
        assert_eq!(work.metadata().unwrap().permissions().mode() & 0o077, 0);
        let config = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "build-t" {
    vm "build" {
        template = "scratch"
        arch = "aarch64"
        profile = "linux-modern"
        disk = 1MiB
    }
}"#,
            "<build>",
            &work,
        )
        .unwrap();
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let events = std::sync::Arc::new(EventLog::for_build(&config.lab.name, tx));
        events.emit("vm.ready", serde_json::json!({}));
        assert_eq!(rx.try_recv().unwrap().event, "vm.ready");
        assert!(events.file.is_none());

        let profiles = crate::profiles::ProfileSet::shipped().unwrap();
        let runtime = crate::labd::lab::LabRuntime::build(config, events, &profiles)
            .await
            .unwrap();
        let logs = runtime.vm("build").unwrap().dirs.logs.clone();
        assert!(logs.starts_with(&work));
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("serial.log"), b"boot").unwrap();
        std::fs::write(logs.join("vmlab-hv.log"), b"boot").unwrap();
        drop(runtime);
        drop(guard);
        assert!(!logs.exists());
    }

    #[tokio::test]
    async fn emit_writes_history_and_broadcasts() {
        let tmp = tempfile::tempdir().unwrap();
        // Redirect state dir via env is global; instead test the file side
        // through a custom path by constructing manually.
        let path = tmp.path().join("events.jsonl");
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let log = EventLog {
            lab: "t".into(),
            file: Some(Mutex::new(AppendLog::open(path.clone()))),
            tx,
        };
        log.emit("vm.ready", serde_json::json!({"vm": "a"}));
        let ev = rx.recv().await.unwrap();
        assert_eq!(ev.event, "vm.ready");
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("vm.ready"));
        let parsed: Event = serde_json::from_str(content.lines().next().unwrap()).unwrap();
        assert_eq!(parsed.lab, "t");
    }
}
