//! Console recordings a lab daemon owns (§11.1, D5–D7, D14, D20): one per
//! machine, started from the CLI or a script, finalised by whoever ends the
//! machine or the run that started it.
//!
//! The daemon, not the CLI, owns a recording, so it outlives the verb that
//! started it. An orderly shutdown finalises the file. [`Recordings`] is
//! the registry — shaped like the workspace syncers, one live entry per
//! machine — and the `impl LabRuntime` below is every verb over it. The
//! recorder itself knows nothing of a lab ([`crate::record`]); what this
//! module adds is who may record what, where the file goes by default, which
//! `ffmpeg` to run, and when a recording ends on the lab's account.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use serde_json::json;
use tokio::sync::oneshot;

use super::lab::LabRuntime;
use crate::proto::CommandError;
use crate::record::{
    InputTap, RecordOptions, RecordRequest, RecordStopped, Recorder, RecorderSpec, RecordingStatus,
    Settings, default_output, encoder,
};
use crate::sync::LockRecover;

/// A script run, so the recordings it started can be finalised when it ends
/// (D7). Allocated per run by [`Recordings::new_run`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunId(u64);

/// A recording checked and ready to start: everything decided, no socket
/// opened yet. What `--record` on a start verb holds until the emulator is
/// up and paused (D20).
#[derive(Debug)]
pub struct Prepared {
    pub machine: String,
    pub output: PathBuf,
    pub settings: Settings,
    pub ffmpeg: PathBuf,
    pub owner: Option<RunId>,
    pub no_audio: bool,
    /// The VM has sound, and it goes into the file.
    pub sound: bool,
}

struct Live {
    path: PathBuf,
    owner: Option<RunId>,
    status: Option<RecordingStatus>,
    stop: Option<Stop>,
}

struct Stop {
    reason: oneshot::Sender<String>,
    result: oneshot::Receiver<Result<RecordStopped>>,
}

type Registry = Arc<Mutex<HashMap<String, Live>>>;

#[cfg(test)]
#[tokio::test]
async fn cancellation_interrupts_recording_stop_before_the_trailer() {
    use crate::scripting::{Cancelled, enter, record::RecordingHandle};
    use tokio_util::sync::CancellationToken;

    let dir = tempfile::tempdir().unwrap();
    let config = crate::config::load_lab_source(
        "import <vmlab.wcl>\nlab \"t\" { vm \"a\" { template = \"x86_64/t\" } }",
        "<test>",
        dir.path(),
    )
    .unwrap();
    let runtime = LabRuntime::with_machines(config, vec![]).unwrap();
    let (reason, requested) = oneshot::channel();
    let (trailer, result) = oneshot::channel();
    runtime.recordings.live.lock().unwrap().insert(
        "a".into(),
        Live {
            path: "a.mp4".into(),
            owner: None,
            status: None,
            stop: Some(Stop { reason, result }),
        },
    );
    let recording = RecordingHandle {
        machine: "a".into(),
        path: "a.mp4".into(),
        runtime,
        rt: tokio::runtime::Handle::current(),
    };
    let token = CancellationToken::new();
    let request = token.clone();
    let script = tokio::task::spawn_blocking(move || {
        let _entered = enter(CancellationToken::new(), Some(request));
        recording.stop()
    });
    assert_eq!(requested.await.unwrap(), "stopped");
    token.cancel();
    let error = tokio::time::timeout(std::time::Duration::from_secs(5), script)
        .await
        .expect("script still waiting for trailer")
        .unwrap_err();
    assert!(error.into_panic().is::<Cancelled>());
    drop(trailer);
}

/// Own the slot through startup and recording. Even cancellation during
/// the handshake detaches the tap before another recording can attach.
struct Reservation {
    registry: Registry,
    machine: String,
    tap: Arc<InputTap>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut live = self.registry.lock_recover();
        self.tap.detach();
        live.remove(&self.machine);
    }
}

/// The lab's live recordings, keyed by machine, plus the ones armed for a
/// machine about to boot.
#[derive(Default)]
pub struct Recordings {
    live: Registry,
    pending: std::sync::Mutex<HashMap<String, Prepared>>,
    runs: AtomicU64,
}

impl Recordings {
    pub fn new_run(&self) -> RunId {
        RunId(self.runs.fetch_add(1, Ordering::SeqCst) + 1)
    }

    fn is_live(&self, machine: &str) -> Option<PathBuf> {
        self.live
            .lock_recover()
            .get(machine)
            .map(|l| l.path.clone())
    }

    #[cfg(test)]
    pub async fn live_machines(&self) -> Vec<String> {
        self.live.lock_recover().keys().cloned().collect()
    }

    /// Whether a recording is armed for `machine`'s next boot.
    pub fn is_pending(&self, machine: &str) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(machine)
    }
}

impl LabRuntime {
    /// Decide everything a recording needs before touching the machine:
    /// that it has a display (a container refuses, `unsupported`), that it is
    /// not already recording (`conflict`, naming the live file), that the
    /// path, size and rate are acceptable (`invalid_argument`), and that an
    /// ffmpeg with the format's encoder, and with that for the sound of a VM
    /// that has it, is on this host (`failed`).
    pub async fn record_prepare(
        &self,
        machine: &str,
        path: Option<&str>,
        options: &RecordOptions,
        owner: Option<RunId>,
    ) -> Result<Prepared> {
        let m = self.machine(machine)?;
        let Some(display) = m.display() else {
            return Err(
                CommandError::unsupported(format!("machine `{machine}` has no display")).into(),
            );
        };
        let has_sound = display.has_sound();
        if let Some(live) = self.recordings.is_live(machine) {
            return Err(CommandError::conflict(format!(
                "machine `{machine}` is already recording to {}; stop it first (`vmlab record stop {machine}`)",
                live.display()
            ))
            .into());
        }
        if self.recordings.is_pending(machine) {
            return Err(CommandError::conflict(format!(
                "machine `{machine}` already has a recording waiting to start with it"
            ))
            .into());
        }
        let output = match path {
            Some(p) => {
                let p = PathBuf::from(p);
                if !p.is_absolute() {
                    return Err(CommandError::invalid(format!(
                        "recording path `{}` must be absolute by the time it reaches the daemon",
                        p.display()
                    ))
                    .into());
                }
                p
            }
            None => default_output(
                &crate::client_paths::results(&self.root, &self.lab_local),
                machine,
            ),
        };
        let settings =
            Settings::resolve(&output, options).map_err(|e| anyhow!(CommandError::invalid(e)))?;
        let avail = encoder::probe(self.host_cfg.ffmpeg.as_deref()).await;
        let ffmpeg = encoder::check(&avail, settings.format)
            .map_err(|e| anyhow!(CommandError::failed(e)))?;
        let sound = has_sound && !options.no_audio;
        if sound {
            encoder::check_sound(&avail, settings.format)
                .map_err(|e| anyhow!(CommandError::failed(e)))?;
        }
        Ok(Prepared {
            machine: machine.to_string(),
            output,
            settings,
            ffmpeg,
            owner,
            no_audio: options.no_audio,
            sound,
        })
    }

    /// Start a recording on a running machine now.
    pub async fn record_start(
        &self,
        machine: &str,
        path: Option<&str>,
        options: &RecordOptions,
        owner: Option<RunId>,
    ) -> Result<RecordingStatus> {
        let prepared = self.record_prepare(machine, path, options, owner).await?;
        self.record_launch(prepared).await
    }

    /// Start a prepared recording: connect to the machine's VNC socket, run
    /// ffmpeg, register the entry.
    async fn record_launch(&self, prepared: Prepared) -> Result<RecordingStatus> {
        let Prepared {
            machine,
            output,
            settings,
            ffmpeg,
            owner,
            no_audio,
            sound,
        } = prepared;
        let display = self.machine(&machine)?.display().ok_or_else(|| {
            CommandError::unsupported(format!("machine `{machine}` has no display"))
        })?;
        let tap = display.input_tap();
        let (reason, mut requested) = oneshot::channel();
        let (finished, result) = oneshot::channel();
        let slot = {
            let mut live = self.recordings.live.lock_recover();
            if let Some(existing) = live.get(&machine) {
                return Err(CommandError::conflict(format!(
                    "machine `{machine}` is already recording to {}",
                    existing.path.display()
                ))
                .into());
            }
            live.insert(
                machine.clone(),
                Live {
                    path: output.clone(),
                    owner,
                    status: None,
                    stop: Some(Stop { reason, result }),
                },
            );
            Reservation {
                registry: self.recordings.live.clone(),
                machine: machine.clone(),
                tap,
            }
        };
        let client = crate::client_paths::Client::of(&self.root)
            .or_else(|| crate::client_paths::Client::of(&output));
        let capture = if let Some(client) = client {
            let root = self.root.clone();
            let target = output.clone();
            let capture = tokio::task::spawn_blocking(move || {
                crate::record::delivery::Capture::new(&client, &root, &target)
            })
            .await??;
            Some(capture)
        } else {
            None
        };
        let spec = RecorderSpec {
            source: display.stream_source(),
            output: capture.as_ref().map_or(&output, |c| &c.video).clone(),
            settings: settings.clone(),
            ffmpeg,
            inputs: slot.tap.attach(),
        };
        let start = async {
            if sound {
                Recorder::start_with_sound(spec).await
            } else {
                Recorder::start(spec).await
            }
        };
        let mut recorder = tokio::select! {
            biased;
            _ = &mut requested => {
                return Err(CommandError::failed(format!(
                    "starting the recording of `{machine}` was cancelled"
                )).into());
            }
            started = start => started.map_err(|e| {
                anyhow!(CommandError::failed(format!(
                    "starting the recording of `{machine}`: {e:#}"
                )))
            })?,
        };
        let output = crate::client_paths::visible(&output);
        let status = RecordingStatus {
            machine: machine.clone(),
            path: output.clone(),
            started_at: chrono::Utc::now(),
            elapsed_secs: 0.0,
            options: RecordOptions {
                no_audio,
                ..settings.options()
            },
        };
        self.recordings
            .live
            .lock_recover()
            .get_mut(&machine)
            .expect("reserved recording")
            .status = Some(status.clone());
        self.events.emit(
            "record.started",
            json!({"vm": machine, "path": output, "options": status.options}),
        );

        // A single task joins the encoder and reports the outcome even if
        // a stop races completion or the requesting client disconnects.
        let events = self.events.clone();
        tokio::spawn(async move {
            let (result, why) = tokio::select! {
                reason = requested => (recorder.stop().await, reason.unwrap_or_default()),
                result = recorder.wait() => (result, "ended".to_string()),
            };
            let result = match (capture, result) {
                (Some(capture), Ok(done)) => {
                    tokio::task::spawn_blocking(move || capture.finish(done))
                        .await
                        .unwrap_or_else(|error| Err(error.into()))
                }
                (Some(capture), Err(error)) => {
                    Err(tokio::task::spawn_blocking(move || capture.failed(error))
                        .await
                        .unwrap_or_else(Into::into))
                }
                (None, result) => result,
            };
            drop(slot);
            let result = Self::record_finished(&events, &machine, output, result, why);
            let _ = finished.send(result);
        });
        Ok(status)
    }

    fn record_finished(
        events: &super::events::EventLog,
        machine: &str,
        path: PathBuf,
        result: Result<crate::record::Finished>,
        why: String,
    ) -> Result<RecordStopped> {
        match result {
            Ok(done) => {
                events.emit(
                    "record.stopped",
                    json!({
                        "vm": machine,
                        "path": done.path,
                        "duration_secs": done.duration.as_secs_f64(),
                        "reason": done.ended_by.clone().unwrap_or(why),
                    }),
                );
                Ok(RecordStopped {
                    machine: machine.to_string(),
                    path: done.path,
                    duration_secs: done.duration.as_secs_f64(),
                    timeline: done.timeline,
                    ended_by: done.ended_by,
                })
            }
            Err(e) => {
                events.emit(
                    "record.stopped",
                    json!({"vm": machine, "path": path, "error": format!("{e:#}")}),
                );
                Err(anyhow!(CommandError::failed(format!(
                    "finalising the recording of `{machine}` ({}): {e:#}",
                    path.display()
                ))))
            }
        }
    }

    pub async fn record_stop(&self, machine: &str) -> Result<RecordStopped> {
        let stop = self
            .recordings
            .live
            .lock_recover()
            .get_mut(machine)
            .and_then(|l| l.stop.take());
        if let Some(stop) = stop {
            let _ = stop.reason.send("stopped".into());
            if let Ok(result) = stop.result.await {
                return result;
            }
        }
        Err(CommandError::not_found(format!("machine `{machine}` is not recording")).into())
    }

    // Claim the exact recordings selected and signal all of them before
    // waiting for any trailer. A cancelled handshake has no file to report.
    async fn record_finalise_matching(&self, why: &str, matches: impl Fn(&str, &Live) -> bool) {
        let results: Vec<_> = self
            .recordings
            .live
            .lock_recover()
            .iter_mut()
            .filter(|(m, l)| matches(m, l))
            .filter_map(|(_, l)| l.stop.take())
            .map(|stop| {
                let _ = stop.reason.send(why.to_string());
                stop.result
            })
            .collect();
        for result in results {
            if let Ok(Err(e)) = result.await {
                tracing::warn!("{e:#}");
            }
        }
    }

    pub async fn record_finalise_machine(&self, machine: &str, why: &str) {
        self.record_finalise_matching(why, |m, _| m == machine)
            .await;
    }

    pub async fn record_finalise_all(&self, why: &str) {
        self.record_finalise_matching(why, |_, _| true).await;
    }

    pub async fn record_finalise_run(&self, run: RunId) {
        self.record_finalise_matching("script run ended", |_, l| l.owner == Some(run))
            .await;
    }

    pub async fn record_status(&self, machine: Option<&str>) -> Vec<RecordingStatus> {
        let now = chrono::Utc::now();
        let mut out: Vec<_> = self
            .recordings
            .live
            .lock_recover()
            .values()
            .filter_map(|l| l.status.clone())
            .filter(|s| machine.is_none_or(|want| want == s.machine))
            .collect();
        for status in &mut out {
            status.elapsed_secs = (now - status.started_at)
                .to_std()
                .unwrap_or_default()
                .as_secs_f64();
        }
        out.sort_by(|a, b| a.machine.cmp(&b.machine));
        out
    }

    /// Check every `--record` a start verb carries and hold each until its
    /// machine boots (D20). All or nothing: one refusal arms none.
    pub async fn record_arm(&self, requests: &[RecordRequest], owner: Option<RunId>) -> Result<()> {
        let mut prepared = Vec::with_capacity(requests.len());
        for r in requests {
            if prepared.iter().any(|p: &Prepared| p.machine == r.machine) {
                return Err(CommandError::invalid(format!(
                    "machine `{}` is named by more than one --record",
                    r.machine
                ))
                .into());
            }
            prepared.push(
                self.record_prepare(&r.machine, r.path.as_deref(), &r.options, owner)
                    .await?,
            );
        }
        let mut pending = self
            .recordings
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for p in prepared {
            pending.insert(p.machine.clone(), p);
        }
        Ok(())
    }

    /// The paused-window hook (D20): a recording armed for `machine` starts
    /// now, before its CPUs run.
    pub(super) async fn record_at_resume(&self, machine: &str) -> Result<()> {
        let prepared = self
            .recordings
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(machine);
        if let Some(p) = prepared {
            self.record_launch(p).await?;
        }
        Ok(())
    }

    /// After a start verb returns: anything still armed belongs to a machine
    /// that did not boot (it was already running, or the start failed). A
    /// running machine is recorded from now; otherwise the request is dropped
    /// and reported.
    pub async fn record_settle(&self, machines: &[String]) -> Result<()> {
        let leftovers: Vec<Prepared> = {
            let mut pending = self
                .recordings
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            machines.iter().filter_map(|m| pending.remove(m)).collect()
        };
        for p in leftovers {
            let running = match self.machine(&p.machine) {
                Ok(m) => m.state().await == super::vm::PowerState::Running,
                Err(_) => false,
            };
            if running {
                self.record_launch(p).await?;
            } else {
                return Err(CommandError::failed(format!(
                    "machine `{}` did not start, so its recording was not started",
                    p.machine
                ))
                .into());
            }
        }
        Ok(())
    }
}
