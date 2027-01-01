//! The per-lab daemon (PRD §3): owns the lab's QEMU processes, QMP/agent
//! channels, lab-local segments and network services, snapshots, state, and
//! events. One process per running lab, spawned and reaped by the
//! supervisor; the CLI talks to it directly for lab-scoped operations.

pub mod agent_repair;
pub mod app_share;
pub mod autologon;
pub mod boot_clock;
pub mod boot_id;
pub mod build_lab;
pub(crate) mod client_ports;
pub mod container;
pub mod container_ctl;
pub mod display;
pub mod events;
pub mod forward_plan;
pub mod freeze_clone;
pub mod guest_os;
mod handlers;
pub mod host_cpu;
pub mod hypervisor;
pub mod identity;
pub mod isolation;
pub mod lab;
#[cfg(test)]
mod legacy_agent_tests;
#[cfg(test)]
mod lifecycle_tests;
pub mod machine;
mod machine_build;
mod template_uses;
pub(crate) use machine_build::local_template;
pub mod macos_network;
pub mod mount_report;
pub mod mount_retry;
pub mod netservices;
pub mod network;
pub mod one_shot;
pub mod plan;
pub mod playbook;
pub mod playbook_vars;
pub mod provisioning;
pub mod pull_ledger;
pub mod record;
pub mod reload_plan;
pub mod share_plan;
mod snapshot_state;
mod start_gate;
pub mod state;
pub mod stop_plan;
pub mod usb;
mod vars_boot;
pub mod vm;
pub mod vm_agent;
pub mod windows_setup;
pub mod workspace;
pub mod worktree;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::proto::server::{Handler, Server, Streamer};
use crate::proto::{CommandError, LabRequest, Region};
use events::EventLog;
use lab::LabRuntime;

fn handler_matches(handler: &crate::config::model::Handler, event: &str, machine: &str) -> bool {
    handler.event == event
        && (handler.targets.is_empty() || handler.targets.iter().any(|name| name == machine))
}

fn matching_handler_runs(
    runtime: &LabRuntime,
    event: &crate::proto::Event,
) -> Vec<(PathBuf, crate::scripting::EventData)> {
    // Container events carry the name under "container"; handlers read it
    // from `event.vm` either way.
    let machine = event.data["vm"]
        .as_str()
        .or_else(|| event.data["container"].as_str())
        .unwrap_or_default();
    runtime
        .config()
        .lab
        .handlers
        .iter()
        .filter(|handler| handler_matches(handler, &event.event, machine))
        .map(|handler| {
            (
                runtime.root.join(&handler.run),
                crate::scripting::EventData {
                    name: event.event.clone(),
                    vm: machine.to_string(),
                    data: event.data.to_string(),
                },
            )
        })
        .collect()
}

/// Entry point for `vmlab __labd --lab <name> --root <dir>`.
pub fn run(lab: String, root: PathBuf) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(run_async(lab, root))
}

async fn run_async(lab: String, root: PathBuf) -> Result<()> {
    // One daemon per lab. Building the runtime rewrites the lab's state file
    // and treats every machine as stopped, so the guard comes before all of
    // it: a second daemon ends here, having touched nothing.
    let sock = crate::paths::lab_socket(&lab);
    let guard = crate::proto::server::SocketGuard::acquire(&sock)
        .await
        .with_context(|| format!("lab {lab} already has a daemon"))?;

    let mut config = crate::config::load_lab_root(&root).map_err(|e| {
        let text = format!("cannot load lab config: {e}");
        anyhow::anyhow!(crate::client_paths::away(&root, &text).unwrap_or(text))
    })?;
    // The CLI chose the name, an instance of the declared one when this
    // directory runs as one (see crate::instance); everything below keys on it.
    crate::instance::adopt(&mut config, &lab, &root)?;
    crate::config::validate::check_server(&config)?;

    // The broadcast channel is shared between the protocol server (which
    // fans events out to subscribers) and the event log.
    let (events_tx, _) = tokio::sync::broadcast::channel(1024);
    let event_log = Arc::new(EventLog::new(&lab, events_tx.clone())?);

    // Select the network fast-path tier (PRD §9.1) before the runtime builds
    // any switches; the host config is reused for the disk watchdog below.
    let host_cfg =
        crate::config::host::HostConfig::load_default().context("the host config is unreadable")?;
    for warning in crate::config::host::HostConfig::deprecations() {
        tracing::warn!("{warning}");
    }
    crate::net::fastpath::init(host_cfg.fastpath);

    let profiles = crate::profiles::ProfileSet::load_default()?;
    let runtime = LabRuntime::build_with_host(config, event_log, &profiles, host_cfg).await?;

    // Worktree isolation (PRD §21.4) was decided as the runtime was built;
    // say so once, where the lab's history keeps it.
    if let Some(isolation) = &runtime.isolation {
        tracing::info!("{}", isolation.describe());
        for warning in &isolation.warnings {
            tracing::warn!("{warning}");
        }
        runtime.events.emit(
            "lab.isolation",
            serde_json::to_value(isolation.status()).unwrap_or_default(),
        );
    }

    // Bridge any global segments to the supervisor (PRD §9.2). Best-effort:
    // a failure here is logged but doesn't abort the daemon (lab-local
    // segments still work). A worktree lab declaring a peer joins none: its
    // `up` refuses (§21.4), and nothing it starts may reach another host.
    let refusal = runtime.isolation.as_ref().and_then(|i| i.refusal());
    if let Some(why) = refusal {
        tracing::warn!("not attaching global segments: {why}");
    } else {
        runtime
            .network
            .lock()
            .await
            .attach_globals(&runtime.config().lab.name)
            .await;
    }

    // Long-lived background tasks register here so the `shutdown` command
    // can cancel and join them deterministically.
    let tasks = Arc::new(crate::lifecycle::TaskGroup::new());
    if let Some(ports) = &runtime.client_ports {
        let ports = ports.clone();
        ports
            .serve(runtime.events.clone(), tasks.cancel_token())
            .await
            .context("preparing the port forwards for the client")?;
    }
    runtime.start_forward_watchers(&tasks).await;

    let handler: Arc<dyn Handler<LabRequest>> = Arc::new(LabdHandler {
        lab: runtime.clone(),
        tasks: tasks.clone(),
    });
    let server = Server::bind_guarded(guard, handler, events_tx.clone())
        .with_context(|| format!("binding {}", sock.display()))?;

    // Disk-space watchdog on the lab-local filesystem — linked clones grow
    // (PRD §8.1); matters even more on WSL2's growing VHDX (§13).
    let wd_events = runtime.events.clone();
    let wd_path = runtime.lab_local.clone();
    let wd_lab = runtime.clone();
    let watchdog = crate::config::host::spawn_disk_watchdog(
        wd_path.clone(),
        runtime.host_cfg.disk_low_percent,
        std::time::Duration::from_secs(60),
        tasks.cancel_token(),
        move |free| {
            wd_events.emit(
                "host.disk_low",
                json!({"path": wd_path, "free_percent": free}),
            );
            // A recording grows the very filesystem that just ran low: every
            // live one is finalised to a playable file (D14).
            let lab = wd_lab.clone();
            tokio::spawn(async move {
                lab.record_finalise_all("disk space low").await;
            });
        },
    );
    tasks.adopt("disk-watchdog", watchdog);

    let smb_lab = runtime.clone();
    let smb_cancel = tasks.cancel_token();
    tasks.spawn("smb-watchdog", async move {
        smb_lab.watch_smb(smb_cancel).await;
    });

    // A reload can add bindings even when the lab starts without any.
    tasks.spawn(
        "handler-dispatch",
        handlers::dispatch(runtime.clone(), events_tx.subscribe(), tasks.cancel_token()),
    );

    tracing::info!("lab daemon for {lab} listening on {}", sock.display());
    // A termination signal runs the same teardown as the `shutdown` command:
    // the machines this daemon owns have no other manager, so exiting without
    // stopping them would orphan QEMU, swtpm, virtiofsd and smbd.
    crate::lifecycle::termination_signal().await;
    tracing::info!("lab daemon for {lab} caught a termination signal; stopping the lab");
    announce_exit(&lab).await;
    teardown(&runtime, &tasks).await;
    drop(server);
    Ok(())
}

/// Tell the supervisor this daemon is about to exit by itself, so the exit
/// it notices next is not taken for a crash: a supervisor that adopted this
/// daemon after a restart is not its parent and cannot read its exit status.
/// Best effort — with no supervisor answering, the exit goes ahead anyway.
async fn announce_exit(lab: &str) {
    let tell = async {
        let client = crate::proto::client::SupClient::connect(&crate::paths::supervisor_socket())
            .await
            .ok()?;
        client
            .send(crate::proto::SupRequest::LabExiting {
                name: lab.to_string(),
                pid: std::process::id(),
            })
            .await
            .ok()
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), tell).await;
}

/// Everything a lab daemon must do before its process goes away: stop the
/// machines it owns (PRD §3 — nothing else manages them), reap the SMB server,
/// release global-segment references so the supervisor can free shared
/// switches (§9.2), and cancel + join background tasks so nothing dies
/// mid-flight.
async fn teardown(lab: &Arc<LabRuntime>, tasks: &crate::lifecycle::TaskGroup) {
    lab.stop_for_exit().await;
    lab.network
        .lock()
        .await
        .detach_globals(&lab.config().lab.name)
        .await;
    tasks.shutdown(std::time::Duration::from_secs(5)).await;
}

struct LabdHandler {
    lab: Arc<LabRuntime>,
    /// The daemon's background tasks, cancelled + joined on `shutdown`.
    tasks: Arc<crate::lifecycle::TaskGroup>,
}

/// Output sink for provision/script runs: streamed live to the invoking CLI
/// and appended to the lab log (PRD §8.3).
///
/// The lines travel through a task of their own, so the reply could overtake
/// the last of them: the verb awaits the future returned beside the sink,
/// which settles once every line sent before it reached the client's stream,
/// before it replies. [`streamed`] does both.
fn stream_sink(
    lab: &Arc<LabRuntime>,
    stream: &Streamer,
) -> (
    crate::scripting::OutputSink,
    impl std::future::Future<Output = ()> + use<>,
) {
    enum Out {
        Line(String),
        Drained(tokio::sync::oneshot::Sender<()>),
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let streamer = stream.clone();
    let log_path = crate::paths::state_dir()
        .join("labs")
        .join(&lab.name)
        .join("lab.log");
    tokio::spawn(async move {
        // Rotating: provision output is appended for the life of the lab.
        let mut log = crate::logs::AppendLog::open(log_path);
        while let Some(out) = rx.recv().await {
            match out {
                Out::Line(line) => {
                    log.write(&line);
                    streamer.chunk(line).await;
                }
                Out::Drained(done) => {
                    let _ = done.send(());
                }
            }
        }
    });
    let drain_tx = tx.clone();
    let drained = async move {
        let (done, wait) = tokio::sync::oneshot::channel();
        if drain_tx.send(Out::Drained(done)).is_ok() {
            let _ = wait.await;
        }
    };
    let sink: crate::scripting::OutputSink = Arc::new(move |line: String| {
        let _ = tx.send(Out::Line(line));
    });
    (sink, drained)
}

/// Run `op` with a [`stream_sink`] and return once everything it said has
/// reached the client, so its reply is the last thing the client reads.
async fn streamed<T, F>(
    lab: &Arc<LabRuntime>,
    stream: &Streamer,
    op: impl FnOnce(crate::scripting::OutputSink) -> F,
) -> T
where
    F: std::future::Future<Output = T>,
{
    let (output, drained) = stream_sink(lab, stream);
    let result = op(output).await;
    drained.await;
    result
}

/// The start a `machine.start` performs once its pull and preflight are done.
///
/// `vm start` refreshes a stale agent as `up` does (§19.4), in the background
/// at its handshake — holding its readiness until the refresh is done — so the
/// verb still returns as soon as the machine has started. A machine that
/// still owes its template's first boot (§6.1) runs it here as `up` would,
/// streaming its output, and the refresh follows the script inline; the verb
/// returns once the machine is ready. Starting a sleeping machine wakes it,
/// and nothing else: it never stopped, so no handshake is coming to defer a
/// refresh to, and a refresh is not what was asked for.
async fn start_machine_request(
    lab: &Arc<LabRuntime>,
    machine: &str,
    output: &crate::scripting::OutputSink,
) -> Result<(), CommandError> {
    let m = machine_of(lab, machine)?;
    let state = m.state().await;
    if state == vm::PowerState::Suspended {
        lab.start_machine(machine).await?;
        return Ok(());
    }
    if m.pending_first_boot().is_none() {
        lab.start_with_deferred_refresh(machine, Some(output))
            .await?;
    } else {
        lab.start_machine_with_output(machine, Some(output)).await?;
        lab.run_owed_first_boot(machine, output).await?;
    }
    if state == vm::PowerState::Stopped {
        lab.start_mounting(machine_of(lab, machine)?);
    }
    Ok(())
}

/// The addressed machine.
///
/// A name that is not in the lab is a not-found, and says so by code — the
/// surfaces above no longer have to recognise the wording.
fn machine_of(
    lab: &Arc<LabRuntime>,
    name: &str,
) -> Result<Arc<dyn crate::labd::machine::Machine>, CommandError> {
    lab.machine(name)
        .map_err(|e| CommandError::not_found(format!("{e:#}")))
}

/// The framebuffer of the addressed machine, or an error naming the reason a
/// caller cannot have one. Containers run with no display device at all, so
/// this is a hard "no" — unsupported, not a transient failure.
fn display_of(
    lab: &Arc<LabRuntime>,
    name: &str,
) -> Result<crate::labd::machine::Display, CommandError> {
    machine_of(lab, name)?
        .display()
        .ok_or_else(|| CommandError::unsupported(format!("machine `{name}` has no display")))
}

/// Who a person-invoked command on this machine runs as (PRD §19.2).
///
/// Resolved from the machine itself — its declared logins and its guest
/// family — so a caller holding a machine has everything the answer needs,
/// and a refusal names the account and the machine rather than falling back
/// to the agent identity.
fn logon_for(
    m: &dyn crate::labd::machine::Machine,
    user: Option<&str>,
    password: Option<&str>,
) -> Result<Option<vm_agent::Logon>, CommandError> {
    identity::resolve(m.name(), &m.logins(), m.guest_os(), user, password)
        .map_err(|e| CommandError::failed(format!("{e:#}")))
}

/// Name the machine on a failure the guest could only name the account for.
///
/// The other half of §19.2's "fails naming the account **and** the machine":
/// the account that could not be logged on is the agent's to report — only
/// it knows the account does not exist or the secret is wrong — and the
/// machine is the host's, because the agent has never been told which one it
/// serves.
fn on_machine<T>(machine: &str, r: Result<T, CommandError>) -> Result<T, CommandError> {
    r.map_err(|e| e.prefixed(machine))
}

/// The inline form of `machine.push_file`: the caller sent the bytes, not a
/// host path. They go from memory to the guest. They used to pass through
/// `<temp_dir>/vmlab-cp-<pid>-<machine>`, a name two pushes to one machine
/// shared and any local user could plant a symlink at or read.
async fn push_inline(
    agent: &vm_agent::AgentHandle,
    bytes: &[u8],
    to: &str,
    mode: Option<u32>,
    logon: Option<vm_agent::Logon>,
) -> anyhow::Result<(String, u64)> {
    agent.push_bytes_as(bytes, to, mode, logon).await
}

/// A clipboard request that failed, under the machine's name: the agent's
/// own refusal ([`vm_agent::ClipboardRefused`] — nobody is logged on to a
/// Windows guest's desktop) knows why but not where, so the host says which
/// machine it was.
fn clipboard_error(machine: &str, e: anyhow::Error) -> CommandError {
    CommandError::from(e).prefixed(machine)
}

/// The agent channel of the addressed machine.
async fn agent_of(
    lab: &Arc<LabRuntime>,
    name: &str,
) -> Result<vm_agent::AgentHandle, CommandError> {
    Ok(machine_of(lab, name)?.agent().await?)
}

/// Stream an agent session's data to the client until it ends, the machine
/// stops, or the session errors. Shared by `machine.tail` and
/// `machine.eventlog`.
async fn pump_session(
    mut session: vm_agent::AgentSession,
    m: &dyn crate::labd::machine::Machine,
    stream: &Streamer,
) -> Result<Value, CommandError> {
    let mut pending = Vec::new();
    let result = loop {
        tokio::select! {
            ev = session.recv() => match ev {
                Some(vm_agent::SessionEvent::Data(b)) => {
                    let bytes = if pending.is_empty() {
                        b
                    } else {
                        pending.extend_from_slice(&b);
                        std::mem::take(&mut pending)
                    };
                    let mut text = String::with_capacity(bytes.len());
                    let mut chunks = bytes.utf8_chunks().peekable();
                    while let Some(chunk) = chunks.next() {
                        text.push_str(chunk.valid());
                        let invalid = chunk.invalid();
                        if invalid.is_empty() {
                            continue;
                        }
                        // Only an incomplete sequence at the end can continue in the next frame.
                        if chunks.peek().is_none()
                            && std::str::from_utf8(invalid).is_err_and(|e| e.error_len().is_none())
                        {
                            pending.extend_from_slice(invalid);
                        } else {
                            text.push('\u{fffd}');
                        }
                    }
                    if !text.is_empty() {
                        stream.chunk(text).await;
                    }
                }
                Some(vm_agent::SessionEvent::Error(msg)) => break Err(CommandError::failed(msg)),
                None => break Ok(()),
                Some(_) => {}
            },
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {
                // A guest asleep is still up: its session resumes on wake.
                if !matches!(
                    m.state().await,
                    vm::PowerState::Running | vm::PowerState::Suspended
                ) {
                    break Ok(());
                }
            }
        }
    };
    if !pending.is_empty() {
        stream.chunk("\u{fffd}").await;
    }
    result?;
    session.close().await;
    Ok(json!(true))
}

/// Run one playbook against one machine; `check` and `apply` differ only in
/// the mode they pass down.
async fn run_playbook(
    lab: &Arc<LabRuntime>,
    stream: &Streamer,
    machine: String,
    playbook: Option<String>,
    play: Option<String>,
    mode: playbook::PlaybookMode,
) -> Result<Value, CommandError> {
    // It is written as in the lab file, whose paths were resolved for a client.
    let playbook = playbook.map(|path| {
        let path = crate::client_paths::as_in_model(&lab.root, path.as_ref());
        path.display().to_string()
    });
    let pb = playbook::resolve_playbook(
        &lab.config().lab,
        &machine,
        playbook.as_deref(),
        play.as_deref(),
    )
    .map_err(CommandError::not_found)?
    .clone();
    let outcome = streamed(lab, stream, |output| {
        let (machine, pb) = (&machine, &pb);
        async move { playbook::run_playbook(lab, machine, pb, mode, &output).await }
    })
    .await?;
    Ok(json!({
        "machine": machine,
        "playbook": pb.path.display().to_string(),
        "play": pb.play,
        "mode": mode.verb(),
        "exit_code": outcome.exit_code,
        "reboots": outcome.reboots,
        "report": outcome.report.unwrap_or(Value::Null),
    }))
}

/// Whether the request reads the files that the lab file names.
fn uses_files(request: &LabRequest) -> bool {
    matches!(
        request,
        LabRequest::Up { .. }
            | LabRequest::Pull { .. }
            | LabRequest::Reload {}
            | LabRequest::MachineStart { .. }
            | LabRequest::MachineRestart { .. }
    )
}

#[async_trait::async_trait]
impl Handler<LabRequest> for LabdHandler {
    async fn handle(&self, req: LabRequest, stream: &Streamer) -> Result<Value, CommandError> {
        let uses_files = uses_files(&req);
        let mut result = self.answer(req, stream).await;
        if uses_files
            && let Err(error) = &mut result
            && let Some(text) = crate::client_paths::away(&self.lab.root, &error.message)
        {
            // Nobody may be there to read the answer, and the log keeps it.
            self.lab
                .events
                .emit("client.files_lost", json!({"error": text}));
            error.message = text;
        }
        result
    }
}

impl LabdHandler {
    async fn answer(&self, req: LabRequest, stream: &Streamer) -> Result<Value, CommandError> {
        let lab = &self.lab;
        // Also cover direct protocol clients and edits since the CLI read status.
        if uses_files(&req) {
            lab.check_host_inputs()?;
        }
        match req {
            LabRequest::Ping {} => Ok(json!("pong")),
            // The wire form of the status projection (ADR-0004); every surface
            // parses it straight back into `LabStatus`.
            LabRequest::Version {} => Ok(json!(crate::version::BUILD)),
            LabRequest::Status {} => Ok(json!(lab.status().await)),
            LabRequest::DnsTable {} => Ok(lab.dns_table().await),
            LabRequest::Up {
                machines,
                record,
                wait,
            } => {
                // Recordings ride the boot (D20): checked and armed first, so
                // a refusal costs nothing, started in each VM's paused
                // window, and anything left over settled after.
                lab.record_arm(&record, None).await?;
                let targets: Vec<String> = record.iter().map(|r| r.machine.clone()).collect();
                let up = streamed(lab, stream, |output| lab.up_with(&machines, wait, output)).await;
                let settled = lab.record_settle(&targets).await;
                up?;
                settled?;
                Ok(json!(true))
            }
            // Download any pending templates/images without starting anything
            // (`vmlab pull`). The exact code path `up` runs first — same
            // progress events.
            LabRequest::Pull { machines } => {
                streamed(lab, stream, |output| async move {
                    lab.ensure_pulled(&machines, Some(&output)).await
                })
                .await?;
                Ok(json!(true))
            }
            // An edited lab file, applied machine by machine (§7.1).
            LabRequest::Reload {} => Ok(json!(lab.reload().await?)),
            // Abort one machine's running download (Templates page); whatever
            // is waiting on it fails with "download cancelled".
            LabRequest::PullCancel { machine } => Ok(json!(lab.cancel_pull(&machine))),
            // Ad-hoc script against the lab (PRD §12: vmlab script).
            LabRequest::Run { script, record } => {
                // A script stops and starts machines as it goes, and is in
                // the middle of its work while all of them are stopped.
                let _working = lab.working(format!("the script {script}"));
                let path = crate::client_paths::resolve(&lab.root, script.as_ref());
                // `--record` lasts exactly the run (D8): the recordings are
                // the run's own, so the finalise that ends every recording a
                // run started — success or failure — ends these too.
                let run = lab.recordings.new_run();
                for r in &record {
                    if let Err(error) = lab
                        .record_start(&r.machine, r.path.as_deref(), &r.options, Some(run))
                        .await
                    {
                        lab.record_finalise_run(run).await;
                        return Err(error.into());
                    }
                }
                let result = streamed(lab, stream, |output| {
                    crate::scripting::run_script_file(
                        lab.clone(),
                        &path,
                        None,
                        Some(run),
                        Some(stream.disconnect_token()),
                        output,
                    )
                })
                .await;
                lab.record_finalise_run(run).await;
                result?;
                Ok(json!(true))
            }
            LabRequest::Down { machines, force } => {
                lab.down(&machines, force).await?;
                Ok(json!(true))
            }
            LabRequest::Destroy { discard } => {
                lab.destroy(discard).await?;
                // And then go away. This daemon parsed vmlab.wcl once, at
                // startup, and holds the result for its whole life — so a
                // daemon that outlives the lab it was built from serves the
                // old config to whatever comes next. `up` after `destroy`
                // reuses a live daemon, so an edited lab file was silently
                // ignored: a changed `cdrom` kept attaching the ISO the lab
                // was first created with, through destroy and re-up alike.
                //
                // Nothing is left to serve once the clones and lab-local
                // state are gone, so exiting is both correct and the
                // simplest way to guarantee the next `up` re-reads the file.
                let tasks = self.tasks.clone();
                let lab = lab.clone();
                tokio::spawn(async move {
                    announce_exit(&lab.config().lab.name).await;
                    teardown(&lab, &tasks).await;
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    std::process::exit(0);
                });
                Ok(json!(true))
            }
            // ---- machines (PRD §7, §18) ---------------------------------
            //
            // One command set for VMs and containers alike. Where a machine
            // genuinely cannot serve a command it says so through its
            // capabilities (no display, no console log) rather than through
            // its kind — see `labd::machine`.
            LabRequest::MachineStart { machine, record } => {
                // A machine a reload left pending boots on the file as it is
                // now (§7.1), so everything below asks the rebuilt one.
                lab.settle_pending(&machine).await?;
                // Pull with CLI-visible progress before the preflight (the
                // pulled meta can change the resolved firmware/TPM needs);
                // the internal pull in start is then a no-op.
                let only = std::slice::from_ref(&machine);
                streamed(lab, stream, |output| async move {
                    lab.prepare_disk_dir(&only[0], Some(&output))?;
                    lab.ensure_pulled(only, Some(&output)).await
                })
                .await?;
                lab.preflight_binaries(std::slice::from_ref(&machine))?;
                lab.record_arm(&record, None).await?;
                let targets: Vec<String> = record.iter().map(|r| r.machine.clone()).collect();
                let started = streamed(lab, stream, |output| async move {
                    start_machine_request(lab, &machine, &output).await
                })
                .await;
                let settled = lab.record_settle(&targets).await;
                started?;
                settled?;
                Ok(json!(true))
            }
            LabRequest::MachineStop { machine, force } => {
                lab.stop_machine(&machine, force).await?;
                Ok(json!(true))
            }
            LabRequest::MachineRestart {
                machine,
                force,
                record,
            } => {
                lab.record_arm(&record, None).await?;
                let targets: Vec<String> = record.iter().map(|r| r.machine.clone()).collect();
                let restarted = streamed(lab, stream, |output| async move {
                    lab.restart_machine(&machine, force, &output).await
                })
                .await;
                let settled = lab.record_settle(&targets).await;
                restarted?;
                settled?;
                Ok(json!(true))
            }
            LabRequest::MachineRecordStart {
                machine,
                path,
                options,
            } => {
                let status = lab
                    .record_start(&machine, path.as_deref(), &options, None)
                    .await?;
                Ok(json!(status))
            }
            LabRequest::MachineRecordStop { machine } => {
                let stopped = lab.record_stop(&machine).await?;
                Ok(json!(stopped))
            }
            LabRequest::MachineRecordStatus { machine } => {
                Ok(json!(lab.record_status(machine.as_deref()).await))
            }
            LabRequest::MachineDestroy { machine, discard } => {
                lab.destroy_machine(&machine, discard).await?;
                Ok(json!(true))
            }
            // What this machine can do beyond the universal commands, probed
            // live: a display, a console log, in-place reboot, and whichever
            // features its agent negotiated at handshake.
            LabRequest::MachineCapabilities { machine } => {
                Ok(json!(machine_of(lab, &machine)?.capabilities().await))
            }
            LabRequest::MachineDebug { machine, request } => {
                Ok(json!(machine_of(lab, &machine)?.debug(request).await?))
            }
            LabRequest::MachineBalloon {
                machine,
                target_mib,
            } => {
                machine_of(lab, &machine)?
                    .set_balloon_target(target_mib)
                    .await?;
                Ok(json!(true))
            }
            LabRequest::MachineIp { machine, nic } => {
                let ip = machine_of(lab, &machine)?.guest_ip(nic).await?;
                Ok(json!(ip))
            }

            // ---- display (machines with a framebuffer) --------------------
            LabRequest::MachineScreenshot { machine, path } => {
                display_of(lab, &machine)?
                    .screenshot(std::path::Path::new(&path))
                    .await?;
                Ok(json!({"path": path}))
            }
            LabRequest::MachineSendKeys { machine, keys } => {
                display_of(lab, &machine)?.send_keys(&keys).await?;
                Ok(json!(true))
            }
            LabRequest::MachineMouseMove { machine, x, y } => {
                display_of(lab, &machine)?.mouse_move(x, y).await?;
                Ok(json!(true))
            }
            LabRequest::MachineMouseClick {
                machine,
                button,
                x,
                y,
            } => {
                let at = match (x, y) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                };
                display_of(lab, &machine)?.mouse_click(&button, at).await?;
                Ok(json!(true))
            }
            LabRequest::MachineMouseDrag {
                machine,
                x1,
                y1,
                x2,
                y2,
            } => {
                display_of(lab, &machine)?
                    .mouse_drag(x1, y1, x2, y2)
                    .await?;
                Ok(json!(true))
            }
            LabRequest::MachineOcr {
                machine,
                region,
                options,
            } => {
                let text = display_of(lab, &machine)?
                    .ocr(region.map(Region::as_tuple), &options)
                    .await?;
                Ok(json!(text))
            }
            LabRequest::MachineFindImage {
                machine,
                image,
                threshold,
                region,
            } => {
                crate::vision::validate_threshold(threshold).map_err(CommandError::invalid)?;
                let opts = crate::vision::MatchOptions {
                    threshold,
                    region: region.map(Region::as_tuple),
                };
                let found = display_of(lab, &machine)?
                    .find_image(&[PathBuf::from(image)], &opts)
                    .await?;
                Ok(match found {
                    Some(m) => {
                        let (cx, cy) = m.center();
                        json!({"x": m.x, "y": m.y, "w": m.w, "h": m.h,
                               "score": m.score, "cx": cx, "cy": cy})
                    }
                    None => Value::Null,
                })
            }

            // ---- agent-backed commands ------------------------------------
            //
            // All of these ride the one `vmlab.agent.0` channel, so they work
            // on any machine whose agent advertises the feature.
            LabRequest::MachineExec {
                machine,
                cmd,
                args,
                timeout,
                user,
                password,
            } => {
                let m = machine_of(lab, &machine)?;
                let logon = logon_for(m.as_ref(), user.as_deref(), password.as_deref())?;
                let agent = m.agent().await?;
                let mut argv = vec![cmd];
                argv.extend(args);
                let display = argv.join(" ");
                let session = on_machine(
                    &machine,
                    agent
                        .open_exec(argv, vec![], None, logon)
                        .await
                        .map_err(CommandError::from),
                )?;
                let result = on_machine(
                    &machine,
                    agent
                        .collect_exec(
                            session,
                            display,
                            None,
                            std::time::Duration::from_secs(timeout),
                            Some(stream),
                        )
                        .await
                        .map_err(CommandError::from),
                )?;
                Ok(json!({
                    "exit_code": result.exit_code,
                    "stdout": String::from_utf8_lossy(&result.stdout),
                    "stderr": String::from_utf8_lossy(&result.stderr),
                }))
            }
            LabRequest::MachineOsInfo { machine, timeout } => {
                let agent = agent_of(lab, &machine).await?;
                let info = agent
                    .osinfo(std::time::Duration::from_secs(timeout))
                    .await?;
                Ok(json!({
                    "id": info.id,
                    "name": info.name,
                    "version": info.version,
                    "kernel": info.kernel,
                    "arch": info.arch,
                    "hostname": info.hostname,
                }))
            }
            // Interactive terminal: opens a fresh session (multi-session —
            // every attach gets its own shell), re-exposed as a raw-byte unix
            // socket clients connect to directly; resize rides the agent's
            // control channel.
            LabRequest::MachineTtyOpen {
                machine,
                cols,
                rows,
                user,
                password,
            } => {
                let m = machine_of(lab, &machine)?;
                let logon = logon_for(m.as_ref(), user.as_deref(), password.as_deref())?;
                let agent = m.agent().await?;
                let session = on_machine(
                    &machine,
                    agent
                        .open_terminal(cols, rows, None, vec![], logon)
                        .await
                        .map_err(CommandError::from),
                )?;
                let id = session.id;
                let path = m.term_session_sock(id);
                vm_agent::expose_terminal_socket(session, path.clone()).await?;
                Ok(json!({"session": id, "path": path}))
            }
            // Repair is a tool (§19.4): the push on demand, for a machine
            // already running. `up`'s refresh pushes through the same
            // `agent_repair::push`, and a machine either succeeds on is
            // diverged from what it was built from until its disks are
            // destroyed.
            LabRequest::MachineRepairAgent { machine } => {
                let m = machine_of(lab, &machine)?;
                let report = agent_repair::repair(&m)
                    .await
                    .map_err(|e| CommandError::failed(format!("{e:#}")))?;
                lab.record_agent_repair(&machine, &report.pushed)
                    .await
                    .map_err(|e| CommandError::failed(format!("{e:#}")))?;
                Ok(serde_json::to_value(report).unwrap_or_default())
            }
            // ---- host USB passthrough (PRD §5.2.1) -------------------------
            LabRequest::MachineUsbAttach {
                machine,
                selector,
                force,
            } => {
                let a = lab.usb_attach(&machine, &selector, force).await?;
                Ok(json!(a))
            }
            LabRequest::MachineUsbDetach {
                machine,
                selector,
                all,
            } => {
                let selector = match (selector, all) {
                    (Some(_), true) | (None, false) => {
                        return Err(CommandError::invalid(
                            "name one device to detach, or pass `all` — not both, not neither",
                        ));
                    }
                    (selector, _) => selector,
                };
                Ok(json!(lab.usb_detach(&machine, selector.as_deref()).await?))
            }
            LabRequest::MachineTypecPlug {
                machine,
                port,
                plugged,
            } => {
                if port > 1 {
                    return Err(CommandError::invalid("Type C port must be 0 or 1"));
                }
                let m = machine_of(lab, &machine)?;
                m.typec_plug(port, plugged).await?;
                Ok(json!({"machine": machine, "port": port, "plugged": plugged}))
            }
            LabRequest::MachineHeldUsb { machine } => {
                Ok(json!(lab.usb_attached(machine.as_deref()).await?))
            }
            // A shared app (PRD §20.3): the daemon opens the agent session
            // and brokers it as two sockets; the window protocol's host end
            // runs in the CLI, which has the desktop.
            LabRequest::MachineAppOpen {
                machine,
                mode,
                argv,
                cwd,
                cookie,
                user,
                password,
            } => {
                let m = machine_of(lab, &machine)?;
                let agent = if mode == "console" && m.window_device() {
                    match m.wait_agent(std::time::Duration::from_secs(60)).await {
                        Err(e)
                            if machine::AgentUnavailable::of(&e)
                                .is_some_and(machine::AgentUnavailable::is_transient) =>
                        {
                            return Err(CommandError::failed(format!(
                                "{e:#}. If the agent is coming back after a restore or restart, \
                                 wait a moment and run the app again"
                            )));
                        }
                        result => result?,
                    }
                } else {
                    m.agent().await?
                };
                let target = app_share::Target {
                    name: machine.clone(),
                    guest_os: m.guest_os(),
                    run_dir: m.run_dir().to_path_buf(),
                    on_vmlab_hv: m.hypervisor() == crate::config::hypervisor::HypervisorKind::Vmlab,
                    window_device: m.window_device(),
                    state: {
                        let m = Arc::clone(&m);
                        Arc::new(move || {
                            let m = Arc::clone(&m);
                            Box::pin(async move { m.state().await })
                        })
                    },
                };
                let req = app_share::AppRequest {
                    mode,
                    argv,
                    cwd,
                    cookie,
                    user: user.clone(),
                };
                app_share::open(&target, &agent, req, || {
                    identity::resolve(
                        m.name(),
                        &m.logins(),
                        m.guest_os(),
                        user.as_deref(),
                        password.as_deref(),
                    )
                    .map_err(|e| CommandError::failed(format!("{e:#}")))
                })
                .await
            }
            LabRequest::MachineTtyResize {
                machine,
                session,
                cols,
                rows,
            } => {
                agent_of(lab, &machine)
                    .await?
                    .resize(session, cols, rows)
                    .await?;
                Ok(json!(true))
            }
            // Fast binary file transfer over the guest's `fileops` channel
            // (§19.5). `from` is a host path the daemon can see (the CLI
            // resolves it absolute first); `data` is inline base64 for
            // callers that have bytes rather than a file.
            //
            // A copy is something a *person* invokes, so it runs as the
            // machine's declared login (§19.2) — the developer's files get
            // the developer's owner, rather than landing as SYSTEM.
            LabRequest::MachinePushFile {
                machine,
                to,
                from,
                data,
                mode,
                user,
                password,
            } => {
                let m = machine_of(lab, &machine)?;
                let logon = logon_for(m.as_ref(), user.as_deref(), password.as_deref())?;
                let agent = m.agent().await?;
                let (sha256, len) = match data {
                    Some(data) => {
                        use base64::Engine as _;
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(data)
                            .map_err(|e| {
                                CommandError::invalid(format!("invalid base64 data: {e}"))
                            })?;
                        if bytes.len() as u64 > crate::proto::INLINE_FILE_LIMIT {
                            return Err(crate::proto::over_inline_limit(
                                format!("push {to}"),
                                crate::proto::INLINE_FILE_LIMIT,
                            ));
                        }
                        let res = push_inline(&agent, &bytes, &to, mode, logon).await;
                        on_machine(&machine, Ok(res?))?
                    }
                    None => {
                        let from =
                            from.ok_or_else(|| CommandError::invalid("missing from or data"))?;
                        on_machine(
                            &machine,
                            Ok(agent
                                .push_file_as(std::path::Path::new(&from), &to, mode, logon)
                                .await?),
                        )?
                    }
                };
                Ok(json!({"sha256": sha256, "len": len}))
            }
            // The mirror of push: `to` is a host path the daemon writes, and
            // omitting it hands the bytes back inline for a caller — a
            // browser — that has nowhere on this host to put them.
            LabRequest::MachinePullFile { machine, from, to } => {
                let m = machine_of(lab, &machine)?;
                let logon = logon_for(m.as_ref(), None, None)?;
                let agent = m.agent().await?;
                match to {
                    Some(to) => {
                        let (sha256, len) = on_machine(
                            &machine,
                            Ok(agent
                                .pull_file_as(&from, std::path::Path::new(&to), logon)
                                .await?),
                        )?;
                        Ok(json!({"sha256": sha256, "len": len}))
                    }
                    None => {
                        use base64::Engine as _;
                        let (sha256, bytes) = on_machine(
                            &machine,
                            Ok(agent
                                .pull_bytes_as(&from, crate::proto::INLINE_FILE_LIMIT, logon)
                                .await?),
                        )?;
                        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
                        Ok(json!({"sha256": sha256, "len": bytes.len(), "data": data}))
                    }
                }
            }
            // Follow a guest file (tail -F semantics), streamed as chunks
            // until the client hangs up or the machine stops.
            // No logon: §19.2 puts `tail` among the things vmlab does on its
            // own behalf, beside readiness and metrics — it reads a log and
            // produces none of the developer's files. §19.5 still puts the
            // field on the open, for the reads a person makes; this verb is
            // not one of them.
            LabRequest::MachineTail { machine, path } => {
                let m = machine_of(lab, &machine)?;
                let session = m.agent().await?.open_tail(path, None).await?;
                pump_session(session, m.as_ref(), stream).await
            }
            // Windows event log follow (agent `eventlog` feature).
            LabRequest::MachineEventLog { machine, filter } => {
                let m = machine_of(lab, &machine)?;
                let agent = m.agent().await?;
                if !agent.has_feature(vmlab_agent_proto::features::EVENTLOG) {
                    return Err(CommandError::unsupported(format!(
                        "{machine}: the guest agent has no event log (Windows-only feature)"
                    )));
                }
                let session = agent.open_eventlog(filter).await?;
                pump_session(session, m.as_ref(), stream).await
            }
            // Latest guest metrics (subscribes the 2s sampler on first use),
            // beside the emulator's own CPU use on the host over a second
            // measured while the agent answers.
            LabRequest::MachineStats { machine } => {
                let target = machine_of(lab, &machine)?;
                let agent = target.agent().await?;
                let host = async {
                    match target.emulator_pid().await {
                        Some(pid) => host_cpu::sample(pid).await,
                        None => None,
                    }
                };
                let (m, host_cpu_pct) =
                    tokio::join!(agent.stats(std::time::Duration::from_secs(10)), host);
                let m = m?;
                Ok(json!({
                    "cpu_pct": m.cpu_pct,
                    "host_cpu_pct": host_cpu_pct,
                    "mem_used": m.mem_used,
                    "mem_total": m.mem_total,
                    "disks": m.disks.iter().map(|d| json!({
                        "mount": d.mount, "used": d.used, "total": d.total,
                    })).collect::<Vec<_>>(),
                }))
            }
            // Clipboard exists only where the agent reaches a display server;
            // without it both verbs refuse by name rather than claiming a copy
            // or waiting out a reply that will never come. An agent that has
            // one but cannot reach it right now — a Windows guest nobody is
            // logged on to — says why, and that is refused under the machine's
            // name the same way.
            LabRequest::MachineClipboardGet { machine } => {
                let agent = agent_of(lab, &machine).await?;
                if !agent.has_feature(vmlab_agent_proto::features::CLIPBOARD) {
                    return Err(CommandError::unsupported(format!(
                        "{machine}: {}",
                        vm_agent::NO_CLIPBOARD
                    )));
                }
                let text = agent
                    .get_clipboard(std::time::Duration::from_secs(10))
                    .await
                    .map_err(|e| clipboard_error(&machine, e))?;
                Ok(json!(text))
            }
            LabRequest::MachineClipboardSet { machine, text } => {
                let agent = agent_of(lab, &machine).await?;
                if !agent.has_feature(vmlab_agent_proto::features::CLIPBOARD) {
                    return Err(CommandError::unsupported(format!(
                        "{machine}: {}",
                        vm_agent::NO_CLIPBOARD
                    )));
                }
                agent
                    .set_clipboard(text, std::time::Duration::from_secs(10))
                    .await
                    .map_err(|e| clipboard_error(&machine, e))?;
                Ok(json!(true))
            }

            // ---- console log (machines that keep one) ---------------------
            LabRequest::MachineLogs {
                machine,
                lines,
                follow,
            } => {
                let m = machine_of(lab, &machine)?;
                let no_log =
                    || CommandError::unsupported(format!("machine `{machine}` has no console log"));
                if !follow {
                    return Ok(json!(m.console_log(lines).ok_or_else(no_log)??));
                }
                // Follow: stream the tail, then what the file gains after it,
                // by offset, until the client hangs up or the machine stops.
                // The guest writes this file: no poll reads it whole.
                let path = m.console_log_file().ok_or_else(no_log)?;
                let (tail, mut seen) = vm::tail_file_with_len(&path, lines)?;
                stream.chunk(tail).await;
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    let stopped = m.state().await == vm::PowerState::Stopped;
                    let gained = vm::read_log_since(&path, &mut seen);
                    if !gained.is_empty() {
                        stream.chunk(gained).await;
                    }
                    if stopped {
                        break;
                    }
                }
                Ok(json!(true))
            }

            // config-weave playbooks (declared with `playbook {}` blocks):
            // list the lab's assignments, and run check/apply on demand
            // against one machine — the playbook folder is re-pushed each
            // run, so this is the edit→check dev loop. Progress streams as
            // chunks here and as `playbook.op.*` events.
            LabRequest::PlaybookList {} => {
                // One row per (machine, playbook block) — the blocks live
                // inside the machine they configure.
                let cfg = &lab.config().lab;
                let machines: Vec<_> = cfg
                    .vms
                    .iter()
                    .map(|v| (&v.name, &v.playbooks))
                    .chain(cfg.containers.iter().map(|c| (&c.name, &c.playbooks)))
                    .collect();
                // A timed-out run whose processes may still be alive, on the
                // row of the block it came from.
                let mut timed_out = std::collections::HashMap::new();
                for (machine, _) in &machines {
                    if let Some(status) = playbook::timed_out_status(lab, machine).await {
                        timed_out.insert(machine.as_str(), status);
                    }
                }
                let timed_out = &timed_out;
                Ok(Value::Array(
                    machines
                        .into_iter()
                        .flat_map(|(machine, playbooks)| {
                            playbooks.iter().map(move |p| {
                                let path = p.path.display().to_string();
                                let timed_out = timed_out
                                    .get(machine.as_str())
                                    .filter(|(run, _)| run.playbook == path && run.play == p.play)
                                    .map(|(run, alive)| json!({"at": run.at, "alive": alive}));
                                json!({
                                    "machine": machine,
                                    "path": p.path.display().to_string(),
                                    "play": p.play,
                                    "span": p.span,
                                    "vars": playbook_vars::listed(&p.vars),
                                    "running": lab.playbook_ops.op_of(machine),
                                    "timed_out": timed_out,
                                })
                            })
                        })
                        .collect(),
                ))
            }
            LabRequest::PlaybookCheck {
                machine,
                playbook,
                play,
            } => {
                run_playbook(
                    lab,
                    stream,
                    machine,
                    playbook,
                    play,
                    playbook::PlaybookMode::Check,
                )
                .await
            }
            LabRequest::PlaybookApply {
                machine,
                playbook,
                play,
            } => {
                run_playbook(
                    lab,
                    stream,
                    machine,
                    playbook,
                    play,
                    playbook::PlaybookMode::Apply,
                )
                .await
            }
            LabRequest::SnapshotTake { name, machine } => match machine {
                Some(machine) => {
                    let online = lab.snapshot(&machine, &name).await?;
                    Ok(json!({"online": online}))
                }
                None => Ok(lab.snapshot_all(&name).await?),
            },
            LabRequest::SnapshotRestore {
                name,
                machine,
                discard,
            } => {
                let warnings = match machine {
                    Some(machine) => lab.restore(&machine, &name, discard).await?,
                    None => lab.restore_all(&name, discard).await?,
                };
                Ok(json!({"warnings": warnings}))
            }
            LabRequest::SnapshotDelete { machine, name } => {
                lab.delete_snapshot(&machine, &name).await?;
                Ok(json!(true))
            }
            LabRequest::SnapshotList { machine } => Ok(lab.snapshots(&machine).await?),
            LabRequest::WorktreeFreeze { snapshot } => Ok(lab.worktree_freeze(&snapshot).await?),
            LabRequest::WorktreeThaw {
                drop_online_snapshots,
            } => Ok(lab.worktree_thaw(drop_online_snapshots).await?),
            LabRequest::WorktreeExport {
                archive,
                with_templates,
            } => Ok(lab.worktree_export(archive, with_templates).await?),
            LabRequest::WorktreeImport { archive } => Ok(lab.worktree_import(&archive).await?),

            // The three `dev sync` verbs that need the daemon (§19.6).
            // `status` is not among them: a syncer's report is part of the
            // machine's status projection, so asking for it twice would be two
            // answers to keep in step (ADR-0004).
            LabRequest::WorkspaceFlush { machine } => Ok(serde_json::to_value(
                lab.workspace_flush(&machine)
                    .await
                    .map_err(|e| CommandError::failed(format!("{e:#}")))?,
            )
            .unwrap_or_default()),
            LabRequest::WorkspaceResolve {
                machine,
                paths,
                all,
                halt_digest,
                winner,
            } => Ok(serde_json::to_value(
                lab.workspace_resolve(&machine, paths, all, halt_digest.as_deref(), &winner)
                    .await
                    .map_err(|e| CommandError::failed(format!("{e:#}")))?,
            )
            .unwrap_or_default()),
            LabRequest::WorkspaceDiff { machine, paths } => Ok(serde_json::to_value(
                lab.workspace_diff(&machine, paths)
                    .await
                    .map_err(|e| CommandError::failed(format!("{e:#}")))?,
            )
            .unwrap_or_default()),
            LabRequest::Shutdown {} => {
                tracing::info!("lab daemon shutdown requested");
                // Read before the teardown begins: how long the caller must
                // give it before it takes the daemon for hung.
                let stop_within = lab.stop_wait().await;
                let lab = lab.clone();
                let tasks = self.tasks.clone();
                // Spawned so this command's response reaches the caller before
                // the process goes away.
                tokio::spawn(async move {
                    announce_exit(&lab.config().lab.name).await;
                    teardown(&lab, &tasks).await;
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    std::process::exit(0);
                });
                Ok(json!({ "stop_within_secs": stop_within.as_secs() }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::handler_matches;
    use crate::config::model::Handler;
    use std::path::PathBuf;

    #[test]
    fn event_handler_target_filter_is_optional_and_exact() {
        let mut handler = Handler {
            event: "vm.ready".into(),
            run: PathBuf::from("handler.jrh"),
            targets: Vec::new(),
            span: (0, 0),
        };
        assert!(handler_matches(&handler, "vm.ready", "a"));
        handler.targets = vec!["a".into()];
        assert!(handler_matches(&handler, "vm.ready", "a"));
        assert!(!handler_matches(&handler, "vm.ready", "b"));
        assert!(!handler_matches(&handler, "vm.stopped", "a"));
    }
}
