//! The per-user supervisor `vmlabd` (PRD §3): lab lifecycle, lab registry,
//! global segments, template store writes, host watchdogs, event
//! aggregation. Auto-started by the CLI; runs in the foreground (the CLI
//! detaches it into its own process group).

pub mod backing;
pub mod global;
pub mod keepawake;
pub mod registry;
pub mod store;
pub mod templates;
mod trunk_auth;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::proto::client::LabClient;
use crate::proto::server::{Handler, Server, Streamer};
use crate::proto::{CommandError, Event, LabRequest, SupRequest};
use global::GlobalSegments;
use registry::{LabEntry, LabState, Registry};

pub struct Supervisor {
    registry: Mutex<Registry>,
    events: tokio::sync::broadcast::Sender<Event>,
    globals: Arc<GlobalSegments>,
    /// Per-lab locks serialising `ensure_lab`: without this, concurrent
    /// `lab.ensure` calls (a status poll plus an `up`, say) would each spawn
    /// the same daemon in parallel.
    ensure_locks: Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// In-flight template builds/pushes (web Templates page, PRD §6).
    template_ops: templates::TemplateOps,
    /// Set once a teardown begins, by the `shutdown` request ([`teardown`])
    /// or by a termination signal ([`detach`]). From then on every request is
    /// refused, and a `lab.ensure` accepted earlier spawns nothing: a lab
    /// daemon spawned during teardown would outlive this process, carrying
    /// its environment, and be adopted by the next supervisor as if it were
    /// current.
    shutting_down: std::sync::atomic::AtomicBool,
    /// The helpers holding host GPUs out of runtime suspend (ADR-0018).
    keepers: keepawake::Keepers,
    /// Keeps WSL running while a machine runs.
    wsl: Arc<crate::wsl::hold::Hold>,
}

/// The least a release waits for a lab daemon's teardown before killing it
/// and everything it owns. Teardown stops any machine still running, which is
/// a guest shutdown per machine, so the daemon's `shutdown` reply names how
/// long its machines' stop ladders may take and [`release_deadline`] waits
/// that long when it is longer. This floor covers the longest ladder of one
/// guest that acts on ACPI, for a daemon whose reply names none.
const RELEASE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);

/// What a release adds to the stop wait a lab daemon reports: the rest of its
/// teardown (smbd, the global segments, five seconds for its tasks) and the
/// settle after each kill rung. The last pass of each workspace syncer is in
/// the reported wait.
const RELEASE_MARGIN: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a release waits for the lab daemon that answered `shutdown` with
/// `reply`: its reported stop wait plus [`RELEASE_MARGIN`], never less than
/// [`RELEASE_DEADLINE`]. A kill before then is a power cut in the middle of a
/// guest's shutdown.
fn release_deadline(reply: Option<&serde_json::Value>) -> std::time::Duration {
    let reported = reply
        .and_then(|v| v.get("stop_within_secs"))
        .and_then(serde_json::Value::as_u64)
        .map(std::time::Duration::from_secs)
        .unwrap_or_default();
    RELEASE_DEADLINE.max(reported.saturating_add(RELEASE_MARGIN))
}

/// How long a lab daemon has to answer a `Ping`. Its handler answers from a
/// task of its own, whatever else the daemon does, so one that has accepted
/// the connection and is still silent after this is stopped, held or hung.
const PING_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// What a lab daemon did with a `Ping`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pinged {
    Answered,
    /// Nothing accepts on the socket, or the connection closed unanswered.
    Unreachable,
    /// The connection stood for [`PING_DEADLINE`] without an answer.
    Silent,
}

/// Ask the lab daemon on `sock` whether it is there, for at most
/// [`PING_DEADLINE`]. A request has no deadline of its own
/// ([`crate::proto::client::Client::send`]), and a daemon stopped with
/// SIGSTOP, frozen with its cgroup or hung still accepts connections: the
/// kernel does that for it.
async fn ping_daemon(sock: &Path) -> Pinged {
    let ping = async {
        let client = LabClient::connect(sock).await.ok()?;
        client.send(LabRequest::Ping {}).await.ok()
    };
    match tokio::time::timeout(PING_DEADLINE, ping).await {
        Ok(Some(_)) => Pinged::Answered,
        Ok(None) => Pinged::Unreachable,
        Err(_) => Pinged::Silent,
    }
}

/// How often an adopted lab daemon's process is checked. It is not this
/// supervisor's child, so there is no exit to wait on.
const ADOPTED_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether `pid` is a live process, as opposed to gone or a zombie nobody has
/// reaped yet — an exited daemon this supervisor did not spawn can linger as
/// one where PID 1 does not reap.
pub(crate) fn process_running(pid: u32) -> bool {
    process_start_time(pid).is_some()
}

/// When the live process `pid` started, in clock ticks since boot
/// (`/proc/<pid>/stat` field 22), or `None` when it is gone or a zombie.
///
/// With the pid it names one process for its whole life: a pid is reused
/// once its process is gone, a (pid, start time) pair is not.
pub(crate) fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may hold spaces; the fields
    // after the last `)` start at field 3, the state.
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

/// Whether the lab daemon recorded as `pid`, started at `started`, still runs.
///
/// The start time is what keeps an unrelated process that was given the
/// daemon's pid from being taken for it. An entry written before start times
/// were recorded has none and falls back to the pid.
pub(crate) fn daemon_running(pid: u32, started: Option<u64>) -> bool {
    process_start_time(pid).is_some_and(|now| started.is_none_or(|s| s == now))
}

/// Let Tokio replace a worker during synchronous lab I/O. Keep the work
/// inside the caller's locks even on cancellation (a detached registry
/// write could overwrite a newer one). Synchronous callers and single-thread
/// test runtimes have no worker to hand off.
pub(crate) fn blocking_lab_io<T>(work: impl FnOnce() -> T) -> T {
    if tokio::runtime::Handle::try_current()
        .is_ok_and(|rt| rt.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}

/// Entry point for `vmlab __supervisord`.
pub fn run(started_by: StartedBy) -> Result<()> {
    start_session();
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(run_async(started_by))
}

/// What started this supervisor, for `vmlab daemon status` and `vmlab doctor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartedBy {
    /// `vmlab-daemon.service`.
    Unit,
    /// The first command that needed it.
    Command,
}

/// Leave the session of whoever started us, before anything else runs.
///
/// The CLI auto-starts the supervisor from a terminal, and a process in that
/// terminal's session is sent `SIGHUP` when it closes — a multiplexer pane, an
/// SSH connection, a window. The lab daemons are the supervisor's children and
/// share its session, so they and every machine they own went with it. A new
/// session has no controlling terminal to lose.
///
/// Done here rather than in the spawning CLI's `pre_exec` because the crate
/// denies `unsafe_code`; `setsid` is the first thing the process does, and the
/// CLI spawns it outside any new process group because `setsid` refuses a
/// process-group leader. A supervisor started by hand as a group leader (a
/// shell job) stays where it was: that is what its user asked for.
pub fn start_session() {
    if let Err(e) = nix::unistd::setsid() {
        tracing::debug!("supervisor stays in its session: setsid: {e}");
    }
}

async fn run_async(started_by: StartedBy) -> Result<()> {
    let runtime_dir = crate::paths::runtime_dir();
    // Private: this directory holds every control and VNC socket on the host.
    crate::paths::ensure_private_dir(&runtime_dir)?;
    crate::paths::ensure_dir(&crate::paths::state_dir())?;

    // One supervisor per user. Two CLI commands that both found none each
    // start one; the second ends here, before it loads a registry the first
    // also writes or spawns a lab daemon the first already has.
    let sock = crate::paths::supervisor_socket();
    // Its exit code tells the one that started it that another one has won.
    let guard = crate::proto::server::SocketGuard::acquire(&sock)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AddrInUse => anyhow::Error::new(CommandError::conflict(format!(
                "a supervisor is already running: {error}"
            ))),
            _ => anyhow::Error::new(error).context("taking the lock of the supervisor"),
        })?;

    // An unreadable host config is not the defaults: this process reads it
    // one time and outlives every lab, so it would serve the global segments
    // without the file's PSK, DNS suffix and upstream resolver until it is
    // restarted, whatever the user corrects in between.
    let host_cfg =
        crate::config::host::HostConfig::load_default().context("the host config is unreadable")?;
    // Select the network fast-path tier (PRD §9.1) before any switch exists —
    // the global segments this daemon hosts pick it up from here.
    crate::net::fastpath::init(host_cfg.fastpath);
    // One aggregate event channel, created before the socket binds so the
    // global-segment trunks can emit through it from day one.
    let (events_tx, _) = tokio::sync::broadcast::channel::<Event>(1024);
    // An unreadable registry is not an empty one: starting on it would
    // forget every lab daemon that runs and overwrite the file.
    let registry = Registry::load().context("the lab registry is unreadable")?;

    // Reap abandoned build labs before listening, so a new build cannot
    // start in the runtime directory being reaped.
    let (registry, swept) = tokio::task::spawn_blocking(move || {
        let swept = sweep_leftover_builds(
            &crate::template::build::builds_dir(),
            &runtime_dir,
            &registry,
            crate::qemu::process::kill_build_orphans,
        );
        (registry, swept)
    })
    .await?;
    if swept != 0 {
        tracing::info!("cleared {swept} build working director(y|ies) left by a previous run");
    }
    // A store that the account may not open yet does not keep the daemon from
    // running: each command that needs it says why.
    let store = crate::template::TemplateStore::open(&host_cfg).unwrap_or_else(|error| {
        tracing::warn!("{error:#}");
        crate::template::TemplateStore::new(crate::paths::private_template_store_dir())
    });
    sweep_leftover_staging(
        &store,
        &crate::paths::data_dir().join(crate::template::oci_bridge::PUSH_WORK_SUBDIR),
        &crate::paths::oci_cache_dir(),
        &crate::template::artefact::cache_dir(),
    );
    // A lab on a file system that hangs, or a member who holds the lock of the
    // store, must not keep the daemon from running or from ending.
    std::thread::spawn({
        let store = store.clone();
        move || {
            // A look at each version finishes a move that a break ended (V4).
            if let Err(error) = store.list() {
                tracing::warn!("looking at the templates: {error:#}");
            }
            match store.correct_uses() {
                Ok(0) => {}
                Ok(count) => tracing::info!(count, "corrected which templates this account needs"),
                Err(error) => tracing::warn!("which templates this account needs: {error:#}"),
            }
        }
    });
    let supervisor = Arc::new(Supervisor {
        registry: Mutex::new(registry),
        events: events_tx.clone(),
        globals: GlobalSegments::new(&host_cfg, events_tx.clone()),
        ensure_locks: Mutex::new(std::collections::HashMap::new()),
        template_ops: templates::TemplateOps::default(),
        shutting_down: std::sync::atomic::AtomicBool::new(false),
        keepers: keepawake::Keepers::default(),
        wsl: crate::wsl::hold::Hold::here(),
    });

    // Long-lived background tasks register here so the `shutdown` command
    // can cancel and join them deterministically.
    let tasks = Arc::new(crate::lifecycle::TaskGroup::new());

    let handler: Arc<dyn Handler<SupRequest>> = Arc::new(SupervisorHandler {
        sup: supervisor.clone(),
        tasks: tasks.clone(),
        started_by,
    });
    let server = Server::bind_guarded(guard, handler, events_tx)
        .with_context(|| format!("binding {}", sock.display()))?;

    // Cross-host trunk listener (PRD §9.2): enabled when a PSK is configured.
    // The port comes from host config (`trunk_port`, default 13947) so two
    // instances on one machine can listen side by side; peers address it as
    // `host:port` in their segment `connect {}` blocks.
    if let Some(psk) = &host_cfg.psk {
        let bind: std::net::SocketAddr = ([0, 0, 0, 0], host_cfg.trunk_port).into();
        let psk = psk.expose().to_string();
        match global::bind_peer_listener(supervisor.globals.clone(), bind, psk).await {
            Ok((_addr, _task)) => {}
            Err(e) => tracing::error!("{e:#}"),
        }
    }

    tracing::info!("vmlabd listening on {}", sock.display());
    supervisor.adopt_existing_labs().await;

    // Disk-space watchdog on the filesystem of the template store (PRD §8.1):
    // the data folder's, and that of a store on another one.
    let data_dir = crate::paths::data_dir();
    crate::paths::ensure_dir(&data_dir)?;
    let device = |path: &Path| {
        use std::os::unix::fs::MetadataExt as _;
        std::fs::metadata(path).ok().map(|found| found.dev())
    };
    let store_dir = Some(store.root().to_path_buf())
        .filter(|root| device(root).is_some_and(|dev| Some(dev) != device(&data_dir)));
    for watched in std::iter::once(data_dir).chain(store_dir) {
        let sup_wd = supervisor.clone();
        let watchdog = crate::config::host::spawn_disk_watchdog(
            watched.clone(),
            host_cfg.disk_low_percent,
            std::time::Duration::from_secs(60),
            tasks.cancel_token(),
            move |free| {
                sup_wd.emit(Event::new(
                    "host.disk_low",
                    "",
                    serde_json::json!({"path": watched, "free_percent": free}),
                ));
            },
        );
        tasks.adopt("disk-watchdog", watchdog);
    }

    // A termination signal ends this process and leaves every lab running,
    // for the next supervisor to adopt (issue #2507). `vmlab daemon stop`
    // (the `shutdown` request) is what releases them.
    crate::lifecycle::termination_signal().await;
    tracing::info!("vmlabd caught a termination signal; exiting and leaving the labs running");
    detach(&supervisor, &tasks).await;
    drop(server);
    Ok(())
}

fn sweep_leftover_staging(
    store: &crate::template::TemplateStore,
    push_work: &Path,
    image_cache: &Path,
    artefact_cache: &Path,
) {
    use crate::staging::{STAGING_PREFIX, sweep, sweep_below};
    use crate::template::oci_bridge::WORK_PREFIX;

    let mut roots = vec![
        (push_work.to_path_buf(), WORK_PREFIX),
        (image_cache.to_path_buf(), STAGING_PREFIX),
    ];
    for root in store.roots() {
        roots.push((root.to_path_buf(), STAGING_PREFIX));
    }
    let swept = roots
        .iter()
        .map(|(root, prefix)| (root.clone(), sweep(root, prefix)));
    let pulls = store
        .pull_roots()
        .map(|(top, root)| (root.clone(), sweep_below(&top, &root, WORK_PREFIX)));
    for (root, result) in swept.chain(pulls) {
        match result {
            Ok(0) => {}
            Ok(count) => {
                tracing::info!(path = %root.display(), count, "cleared abandoned staging directories")
            }
            Err(err) => {
                tracing::warn!(path = %root.display(), %err, "could not sweep staging directories")
            }
        }
    }
    for (root, result) in [
        (
            artefact_cache,
            crate::template::artefact::sweep_abandoned_downloads(artefact_cache),
        ),
        (store.root(), store.sweep_abandoned_metadata()),
    ] {
        match result {
            Ok(0) => {}
            Ok(count) => {
                tracing::info!(path = %root.display(), count, "cleared abandoned temporary files")
            }
            Err(err) => {
                tracing::warn!(path = %root.display(), %err, "could not sweep temporary files")
            }
        }
    }
}

fn sweep_leftover_builds(
    builds: &Path,
    runtime: &Path,
    registry: &Registry,
    kill: impl Fn(&str, &Path) -> bool,
) -> usize {
    crate::template::build::sweep_workdirs_with(builds, |work| {
        reap_leftover_build(work, runtime, registry, &kill)
    })
}

/// The sweep holds the workdir lock. The runtime's supervisor socket guard
/// also excludes a live build of a different version with the same lab name.
fn reap_leftover_build(
    work: &Path,
    runtime: &Path,
    registry: &Registry,
    kill: impl FnOnce(&str, &Path) -> bool,
) -> bool {
    use std::os::unix::ffi::OsStringExt as _;

    let saved_runtime = match std::fs::read(work.join(crate::template::build::BUILD_RUNTIME_FILE)) {
        Ok(bytes) => PathBuf::from(std::ffi::OsString::from_vec(bytes)),
        // Older builds used this supervisor's runtime without recording it.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => runtime.to_owned(),
        Err(error) => {
            tracing::warn!("cannot read build runtime in {}: {error}", work.display());
            return false;
        }
    };
    let lab_file = work.join(crate::paths::LAB_FILE);
    match lab_file.try_exists() {
        Ok(false) => return true, // The synthetic lab was never launched.
        Ok(true) => {}
        Err(error) => {
            tracing::warn!("cannot check {}: {error}", lab_file.display());
            return false;
        }
    }
    let lab = match crate::config::load_lab_root(work) {
        Ok(lab) => lab.lab.name,
        Err(error) => {
            tracing::warn!("cannot read build lab in {}: {error}", work.display());
            return false;
        }
    };
    if registry.get(&lab).is_some() {
        tracing::warn!(
            "cannot reap build in {}: {lab} is a registered lab",
            work.display()
        );
        return false;
    }
    if !saved_runtime.is_absolute() {
        tracing::warn!("invalid build runtime in {}", work.display());
        return false;
    }
    let _other_guard = if saved_runtime == runtime {
        None
    } else {
        let sock = saved_runtime.join("vmlabd.sock");
        match crate::proto::server::SocketGuard::acquire_blocking(&sock) {
            Ok(guard) => Some(guard),
            Err(error) => {
                tracing::warn!("cannot reap build in {}: {error}", work.display());
                return false;
            }
        }
    };
    kill(&lab, &saved_runtime)
}

/// How long a supervisor that leaves its labs running waits for a
/// `lab.ensure` in flight, which registers the daemon it spawned so the next
/// supervisor adopts it. A reap after a daemon's exit holds the same lock for
/// up to `ORPHAN_TERM_WAIT` plus its kill wait (35 s).
const DETACH_ENSURE_WAIT: std::time::Duration = std::time::Duration::from_secs(40);

/// What a termination signal does: end this process and leave every lab
/// daemon, and so every machine, running. A lab daemon outlives its
/// supervisor, and the next one adopts it from the registry
/// ([`Supervisor::adopt_existing_labs`]), so a restart of vmlabd stops no
/// guest (issue #2507). A stop of the whole systemd scope signals each lab
/// daemon too, and each one stops its own machines.
///
/// What runs in this process ends with it: template builds, whose machines
/// are its children, are stopped as [`teardown`] stops them, and the GPU
/// keepers with them.
async fn detach(sup: &Arc<Supervisor>, tasks: &crate::lifecycle::TaskGroup) {
    sup.shutting_down
        .store(true, std::sync::atomic::Ordering::SeqCst);
    templates::stop_all(&sup.template_ops, templates::STOP_DEADLINE).await;
    let locks: Vec<_> = sup.ensure_locks.lock().await.values().cloned().collect();
    let settled = tokio::time::timeout(DETACH_ENSURE_WAIT, async {
        for lock in locks {
            drop(lock.lock().await);
        }
    })
    .await;
    if settled.is_err() {
        tracing::warn!(
            "a lab start or reap was still running after {}s; exiting without it",
            DETACH_ENSURE_WAIT.as_secs()
        );
    }
    sup.keepers.stop_all().await;
    tasks.shutdown(std::time::Duration::from_secs(5)).await;
}

/// Stop every template operation (a build stops its own build VM), release
/// every lab daemon (each stops its own machines), then the GPUs held awake
/// for them, and join the supervisor's background tasks.
///
/// It closes the supervisor to requests first, whoever started it: the server
/// keeps serving while this runs.
///
/// What the `shutdown` request (`vmlab daemon stop`) does, before this
/// process exits.
async fn teardown(sup: &Arc<Supervisor>, tasks: &crate::lifecycle::TaskGroup) {
    sup.shutting_down
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Builds run in this process, and their VMs are its children: an exit
    // with a build in flight leaves vmlab-hv/QEMU and swtpm running unowned.
    templates::stop_all(&sup.template_ops, templates::STOP_DEADLINE).await;
    // Snapshot locks first. An ensure that passed the shutdown check either
    // still holds its lock or has registered its daemon by the time we read
    // the registry. A later lock lookup can prune a finished ensure's lock.
    let locked: Vec<_> = sup.ensure_locks.lock().await.keys().cloned().collect();
    let mut names: Vec<String> = {
        let reg = sup.registry.lock().await;
        reg.labs().iter().map(|l| l.name.clone()).collect()
    };
    for name in locked {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    for name in names {
        let _ = sup.release_lab(&name).await;
    }
    sup.keepers.stop_all().await;
    tasks.shutdown(std::time::Duration::from_secs(5)).await;
}

impl Supervisor {
    /// Every USB device on this host, each with the machine holding it
    /// (PRD §5.2.1). The holders are asked of every running lab rather than
    /// tracked here: a lab daemon knows what its VMs hold, survives a
    /// supervisor restart, and takes its devices with it when it goes. A lab
    /// that does not answer in time is left out — its devices list as free,
    /// and an attach to one is refused by the hypervisor, whose claim the
    /// kernel refuses.
    async fn usb_list(&self) -> Result<Vec<crate::usb::Listed>, CommandError> {
        let host = crate::usb::scan(std::path::Path::new(crate::usb::SYSFS_ROOT))
            .map_err(|e| CommandError::failed(format!("reading USB devices: {e}")))?;
        let labs = {
            let reg = self.registry.lock().await;
            reg.labs()
                .iter()
                .filter(|l| l.state == LabState::Running)
                .map(|l| (l.name.clone(), crate::paths::lab_socket(&l.name)))
                .collect()
        };
        let held = Self::usb_holders(labs).await;
        Ok(crate::usb::listing(host, &held))
    }

    /// Run the three-second waits concurrently so two silent labs cannot
    /// exhaust the attaching daemon's five-second deadline.
    async fn usb_holders(labs: Vec<(String, PathBuf)>) -> Vec<(String, String)> {
        let queries = labs.into_iter().map(|(lab, socket)| async move {
            let ask = async {
                let client = LabClient::connect(&socket).await.ok()?;
                let v = client
                    .send(LabRequest::MachineHeldUsb { machine: None })
                    .await
                    .ok()?;
                serde_json::from_value::<Vec<crate::usb::Attachment>>(v).ok()
            };
            let attached = tokio::time::timeout(std::time::Duration::from_secs(3), ask)
                .await
                .ok()
                .flatten()
                .unwrap_or_default();
            attached
                .into_iter()
                .map(move |a| (a.device.port, format!("{lab}/{}", a.machine)))
        });
        futures::future::join_all(queries)
            .await
            .into_iter()
            .flatten()
            .collect()
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Reconnect registry entries from a previous supervisor run: lab
    /// daemons survive a supervisor restart; dead ones are marked failed.
    ///
    /// Also the one place stale entries are pruned. A `failed` entry is kept so
    /// the user sees that the lab crashed, but once its lab file is gone the
    /// entry is only noise in `vmlab status` and the web lab list — those
    /// accumulate forever otherwise.
    async fn adopt_existing_labs(self: &Arc<Self>) {
        // The server answers requests already, so the entries change while
        // this runs: a `lab.ensure` finds a daemon dead and registers its
        // successor. The list is therefore only which daemons to look at.
        // Each is judged from its entry as it is now, under its name's lock,
        // and only while that entry still names the daemon of the list. An
        // entry that names another one was written by this supervisor, which
        // watches what it starts.
        let listed: Vec<LabEntry> = self.registry.lock().await.labs().to_vec();
        for listed in listed {
            let lock = self.ensure_lock(&listed.name).await;
            let _guard = lock.lock().await;
            let entry = {
                let reg = self.registry.lock().await;
                reg.get(&listed.name)
                    .filter(|e| e.pid == listed.pid && e.started == listed.started)
                    .cloned()
            };
            let Some(entry) = entry else {
                continue;
            };
            if entry.state == LabState::Stopping && self.adopt_stopping(&entry).await {
                continue;
            }
            if entry.state == LabState::Failed {
                // To look at the files of a client could wait for it.
                let is_of_client = crate::client_paths::Client::of(&entry.root).is_some();
                if !is_of_client && !entry.root.join(crate::paths::LAB_FILE).is_file() {
                    tracing::info!(
                        "dropping registry entry for {} — {} is gone",
                        entry.name,
                        entry.root.display()
                    );
                    let mut reg = self.registry.lock().await;
                    reg.remove_daemon(&entry.name, entry.pid);
                    reg.save_or_warn();
                }
                continue;
            }
            let sock = crate::paths::lab_socket(&entry.name);
            match ping_daemon(&sock).await {
                Pinged::Answered => {}
                // A daemon that runs and holds its socket open is not gone.
                // It stays `running` and watched: `lab.ensure` says that it
                // does not answer, and a release ends it at its deadline.
                Pinged::Silent if daemon_running(entry.pid, entry.started) => {
                    tracing::warn!(
                        "lab {}: its daemon {} runs and does not answer",
                        entry.name,
                        entry.pid
                    );
                }
                Pinged::Silent | Pinged::Unreachable => {
                    self.mark_crashed(&entry.name, entry.pid).await;
                    continue;
                }
            }
            if !daemon_running(entry.pid, entry.started) {
                tracing::warn!(
                    "lab {} answers, but its daemon {} is gone or its pid now names another \
                     process",
                    entry.name,
                    entry.pid
                );
                self.mark_crashed(&entry.name, entry.pid).await;
                continue;
            }
            // An entry from before start times were recorded gets the one
            // its pid has now, so the monitor below tells it from a reuse.
            let started = entry.started.or_else(|| process_start_time(entry.pid));
            if entry.started.is_none()
                && let Some(started) = started
            {
                let mut reg = self.registry.lock().await;
                reg.record_start(&entry.name, entry.pid, started);
                reg.save_or_warn();
            }
            self.watch_lab_events(entry.name.clone()).await;
            self.watch_adopted_exit(entry.name.clone(), entry.pid, started);
        }
    }

    /// Settle a `stopping` entry an earlier supervisor left. Returns whether
    /// the entry is dealt with; `false` hands it on to be adopted as a
    /// running one.
    ///
    /// `stopping` is written before the daemon is asked to stop, so a
    /// supervisor killed in between leaves it for a daemon that was never
    /// asked and still runs its machines. Nothing tells that daemon from one
    /// in its teardown, which answers too, so a daemon that answers is taken
    /// for running: watched, its events forwarded, and open to `up` and to a
    /// release. One that was in its teardown after all then ends as `failed`,
    /// because an adopted daemon's exit is expected only when this supervisor
    /// saw it asked for or announced. A daemon that runs but does not answer
    /// keeps `stopping` and is watched until it is gone. One that is gone
    /// ended as its entry said it would, and the entry goes.
    async fn adopt_stopping(self: &Arc<Self>, entry: &LabEntry) -> bool {
        if !daemon_running(entry.pid, entry.started) {
            let mut reg = self.registry.lock().await;
            reg.remove_daemon(&entry.name, entry.pid);
            reg.save_or_warn();
            return true;
        }
        let answers = ping_daemon(&crate::paths::lab_socket(&entry.name)).await;
        if answers != Pinged::Answered {
            self.watch_adopted_exit(entry.name.clone(), entry.pid, entry.started);
            return true;
        }
        tracing::warn!(
            "lab {} was left stopping, but its daemon {} runs and answers; adopting it as running",
            entry.name,
            entry.pid
        );
        let mut reg = self.registry.lock().await;
        if reg.get(&entry.name).is_some_and(|e| e.pid == entry.pid) {
            reg.set_state(&entry.name, LabState::Running);
            reg.save_or_warn();
        }
        false
    }

    /// Notice the exit of a daemon adopted from an earlier supervisor and
    /// judge it as the reaper judges a spawned one's. A process that is not
    /// this supervisor's child gives no exit status, so an exit is expected
    /// only when it was asked for or announced (`Stopping`): a daemon that
    /// ends by itself announces it first ([`SupRequest::LabExiting`]).
    fn watch_adopted_exit(self: &Arc<Self>, lab: String, pid: u32, started: Option<u64>) {
        let sup = self.clone();
        tokio::spawn(async move {
            while daemon_running(pid, started) {
                tokio::time::sleep(ADOPTED_POLL).await;
            }
            sup.daemon_exited(&lab, pid, false, "its process is gone")
                .await;
        });
    }

    /// Lab daemon `pid` says it is about to exit by itself: `destroy`, a
    /// `shutdown` nobody here asked for, a termination signal. Its exit is
    /// then expected, which an adopted daemon's monitor could not tell
    /// otherwise. Only a running entry of that very daemon changes.
    async fn daemon_exiting(&self, lab: &str, pid: u32) {
        let mut reg = self.registry.lock().await;
        if reg
            .get(lab)
            .is_some_and(|e| e.pid == pid && e.state == LabState::Running)
        {
            reg.set_state(lab, LabState::Stopping);
            reg.save_or_warn();
        }
    }

    /// The exit of lab daemon `pid` for `lab`, as the reaper or the adopted
    /// daemon's monitor saw it. A clean exit is the daemon's own completed
    /// teardown; any other is expected only when a release asked for it.
    /// An exit nobody asked for is a crash (PRD §3 — no silent restart; mark
    /// failed + event).
    async fn daemon_exited(&self, lab: &str, pid: u32, clean: bool, how: &str) {
        let reap = {
            let reg = self.registry.lock().await;
            let Some(entry) = reg.get(lab).filter(|entry| entry.pid == pid) else {
                return;
            };
            (clean || entry.state == LabState::Stopping).then(|| entry.root.clone())
        };
        if let Some(root) = reap {
            // The reap waits up to 35 s for guests to end, with the registry
            // free: every request reads it, for every lab (lab-lifecycle-2
            // N10). The name's lock keeps a successor from starting meanwhile
            // and having its own processes taken for this daemon's orphans; a
            // release or an `ensure` that holds it now finds this daemon gone
            // by itself and drops the entry.
            let lock = self.ensure_lock(lab).await;
            let _name = lock.lock().await;
            let root = {
                let reg = self.registry.lock().await;
                if reg.get(lab).is_none_or(|entry| entry.pid != pid) {
                    return;
                }
                reg.reap_root(lab, &root)
            };
            let reaped = crate::qemu::process::reap_lab_orphans(lab, root.as_deref()).await;
            let mut reg = self.registry.lock().await;
            if reg.get(lab).is_none_or(|entry| entry.pid != pid) {
                return;
            }
            match reaped {
                Ok(_) => {
                    reg.remove_daemon(lab, pid);
                    reg.save_or_warn();
                    return;
                }
                Err(error) => tracing::warn!("{error}"),
            }
            self.crashed(reg, lab, how);
            return;
        }
        let reg = self.registry.lock().await;
        if reg.get(lab).is_none_or(|entry| entry.pid != pid) {
            return;
        }
        self.crashed(reg, lab, how);
    }

    /// Mark `lab` failed in `reg`, a held registry, and say so.
    fn crashed(&self, mut reg: tokio::sync::MutexGuard<'_, Registry>, lab: &str, how: &str) {
        tracing::warn!("lab daemon {lab} exited: {how}; marked failed");
        reg.set_state(lab, LabState::Failed);
        reg.save_or_warn();
        drop(reg);
        self.emit(Event::new("lab.daemon_crashed", lab, Value::Null));
    }

    /// Mark the entry of lab daemon `pid` failed. An entry that names
    /// another daemon by now is a successor's, and is left alone.
    async fn mark_crashed(&self, lab: &str, pid: u32) {
        let mut reg = self.registry.lock().await;
        if reg.get(lab).is_none_or(|entry| entry.pid != pid) {
            return;
        }
        reg.set_state(lab, LabState::Failed);
        reg.save_or_warn();
        drop(reg);
        self.emit(Event::new("lab.daemon_crashed", lab, Value::Null));
        tracing::warn!("lab daemon for {lab} is gone; marked failed");
    }

    /// The per-lab `ensure` lock, created on first use.
    async fn ensure_lock(&self, lab: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.ensure_locks.lock().await;
        // Every holder and waiter owns a clone. Only the map can hand
        // out a new one, so an entry with no clones is safe to discard.
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        locks
            .entry(lab.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// [`Self::ensure_lab_reporting`], for the tests, which mostly do not
    /// look at what was ended.
    #[cfg(test)]
    async fn ensure_lab(
        self: &Arc<Self>,
        name: &str,
        root: PathBuf,
    ) -> Result<PathBuf, CommandError> {
        self.ensure_lab_reporting(name, root, &mut Vec::new()).await
    }

    /// Spawn the lab daemon for `name` if it isn't running; wait until its
    /// control socket answers. Returns the socket path, and adds to `ended`
    /// each orphaned guest it ended before it started the daemon — also when
    /// the start then fails, since the guests are gone either way.
    async fn ensure_lab_reporting(
        self: &Arc<Self>,
        name: &str,
        root: PathBuf,
        ended: &mut Vec<crate::qemu::process::EndedGuest>,
    ) -> Result<PathBuf, CommandError> {
        let root = registry::canonical_root(&root)?;
        // Serialise per lab: a status poll and an `up` arriving together must
        // not both spawn the daemon in parallel.
        let lock = self.ensure_lock(name).await;
        let _guard = lock.lock().await;

        self.ensure_lab_locked(name, root, ended).await
    }

    /// The already-serialised half of [`Self::ensure_lab_reporting`], also
    /// used after a restart has kept the same name lock across identity
    /// check and release.
    async fn ensure_lab_locked(
        self: &Arc<Self>,
        name: &str,
        root: PathBuf,
        ended: &mut Vec<crate::qemu::process::EndedGuest>,
    ) -> Result<PathBuf, CommandError> {
        // Checked under the name's lock, which the teardown takes for every
        // name locked before it closed the supervisor: a request that passes
        // here is waited for, and one that arrives later spawns nothing.
        if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(CommandError::conflict("vmlabd is shutting down"));
        }
        let sock = crate::paths::lab_socket(name);
        // A daemon still stopping holds the lab's disks, sockets and smbd
        // port; a successor started beside it dies at `vm.starting`. Wait
        // for the release under way rather than racing it.
        let stopping = {
            let reg = self.registry.lock().await;
            reg.get(name)
                .filter(|e| e.state == LabState::Stopping)
                .map(|e| e.pid)
        };
        if let Some(pid) = stopping
            && !self.wait_daemon_gone(name, pid, RELEASE_DEADLINE).await
        {
            return Err(CommandError::conflict(format!(
                "lab daemon for {name} is still stopping; try again once `vmlab lab list` no \
                 longer shows it"
            )));
        }
        let (running, reap_root) = {
            let reg = self.registry.lock().await;
            reg.check_name(name, &root)?;
            if self.template_ops.owns_build_lab(name) {
                return Err(CommandError::conflict(format!(
                    "lab `{name}` belongs to an active template build and serves inspection and \
                     input only; use `vmlab template stop` to stop the build"
                )));
            }
            let running = reg
                .get(name)
                .filter(|entry| entry.state == LabState::Running)
                .map(|entry| (entry.pid, entry.started));
            (running, reg.reap_root(name, &root))
        };
        // Asked with the registry free: every request reads it, for every
        // lab, and this daemon may never answer. The name's lock keeps the
        // entry this daemon's meanwhile.
        if let Some((pid, started)) = running {
            match ping_daemon(&sock).await {
                Pinged::Answered => return Ok(sock),
                Pinged::Silent if daemon_running(pid, started) => {
                    return Err(CommandError::conflict(format!(
                        "lab daemon for {name} (pid {pid}) runs and does not answer: it is \
                         stopped, held by a debugger or hung, and it still owns the lab's \
                         machines, so no second daemon is started beside it. Let it continue, \
                         or end that process, and try again"
                    )));
                }
                Pinged::Silent | Pinged::Unreachable => {}
            }
        }

        // The registry does not prove a daemon dead: a `failed` entry, or
        // none at all, can belong to one that still runs and owns the lab's
        // machines. A successor beside it would start each of them a second
        // time on the same disks, so ask the socket's guard, which a live
        // daemon holds, and refuse rather than spawn.
        let guard = match crate::proto::server::SocketGuard::acquire(&sock).await {
            Ok(free) => free,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                return Err(CommandError::conflict(format!(
                    "lab `{name}` still has a daemon the supervisor lost track of, and a second \
                     one would run the same machines on the same disks: {e}. Stop that process \
                     (a plain `kill` lets it shut its machines down) and try again"
                )));
            }
            Err(e) => {
                return Err(CommandError::failed(format!(
                    "cannot check {} for a running daemon: {e}",
                    sock.display()
                )));
            }
        };
        ended.extend(
            crate::qemu::process::reap_lab_orphans(name, reap_root.as_deref())
                .await
                .map_err(CommandError::failed)?,
        );

        // Note: templates are NOT pre-pulled here. The daemon's build binds
        // cached templates offline and defers missing ones; the lab daemon
        // downloads them at up/start/`pull` time, streaming the same
        // `template.pull.*` progress events through its event log (which
        // `watch_lab_events` below forwards into the aggregate feed).

        crate::paths::ensure_private_dir(sock.parent().expect("lab socket has parent"))
            .map_err(|e| e.to_string())?;
        let exe = crate::paths::self_exe().map_err(|e| e.to_string())?;
        let log_path = crate::paths::state_dir().join(format!("labd-{name}.log"));
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("cannot open {}: {e}", log_path.display()))?;
        let log_err = log.try_clone().map_err(|e| e.to_string())?;

        drop(guard);
        let child = tokio::process::Command::new(&exe)
            .arg("__labd")
            .arg("--lab")
            .arg(name)
            .arg("--root")
            .arg(&root)
            .stdin(std::process::Stdio::null())
            .stdout(log)
            .stderr(log_err)
            .spawn()
            .map_err(|e| format!("cannot spawn lab daemon: {e}"))?;
        self.start_daemon(name, root, child).await
    }

    /// Keep ownership through the first ping. Only a daemon that answered
    /// can subsequently crash (PRD §3).
    async fn start_daemon(
        self: &Arc<Self>,
        name: &str,
        root: PathBuf,
        mut child: tokio::process::Child,
    ) -> Result<PathBuf, CommandError> {
        let sock = crate::paths::lab_socket(name);
        let pid = child.id().expect("just spawned");

        {
            let mut reg = self.registry.lock().await;
            reg.upsert(LabEntry {
                name: name.to_string(),
                root,
                pid,
                started: process_start_time(pid),
                state: LabState::Running,
            })?;
            if let Err(error) = reg.save() {
                drop(reg);
                child.kill().await.map_err(|kill| {
                    CommandError::failed(format!(
                        "cannot register {name}: {error:#}; cannot reap daemon {pid}: {kill}"
                    ))
                })?;
                let mut reg = self.registry.lock().await;
                reg.remove_daemon(name, pid);
                // A directory sync can fail after the rename took effect.
                reg.save_or_warn();
                return Err(CommandError::failed(format!(
                    "cannot register {name}: {error:#}"
                )));
            }
        }

        let ready = async {
            while ping_daemon(&sock).await != Pinged::Answered {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        };
        let failure = tokio::select! {
            biased;
            status = child.wait() => {
                let why = match status {
                    Ok(status) => status.to_string(),
                    Err(error) => error.to_string(),
                };
                Some(format!("failed during startup: {why}"))
            }
            () = tokio::time::sleep(std::time::Duration::from_secs(120)) => {
                // Even if the child exited just as the timer fired, wait
                // for it before releasing the name to another start.
                if let Err(error) = child.start_kill() {
                    tracing::warn!("cannot kill stalled lab daemon {name}: {error}");
                }
                child.wait().await.map_err(|e| {
                    CommandError::failed(format!("cannot reap stalled lab daemon {name}: {e}"))
                })?;
                Some("did not come up".to_string())
            }
            () = ready => None,
        };
        if let Some(reason) = failure {
            let mut reg = self.registry.lock().await;
            reg.remove_daemon(name, pid);
            reg.save_or_warn();
            return Err(CommandError::failed(format!(
                "lab daemon for {name} {reason}"
            )));
        }

        let sup = self.clone();
        let lab_name = name.to_string();
        tokio::spawn(async move {
            let status = child.wait().await;
            // Clean exit code = the daemon completed its own teardown, whether
            // we asked for it (`Stopping`) or a signal did. Only a non-zero or
            // signalled exit is a crash.
            let exited_cleanly = status.as_ref().is_ok_and(|s| s.success());
            sup.daemon_exited(&lab_name, pid, exited_cleanly, &format!("{status:?}"))
                .await;
        });

        self.watch_lab_events(name.to_string()).await;
        Ok(sock)
    }

    /// Forward a lab daemon's events into the host-wide aggregate stream
    /// (PRD §8.2).
    async fn watch_lab_events(self: &Arc<Self>, lab: String) {
        let sock = crate::paths::lab_socket(&lab);
        let sup = self.clone();
        tokio::spawn(async move {
            let Ok(client) = LabClient::connect(&sock).await else {
                return;
            };
            let Ok(mut rx) = client.subscribe().await else {
                return;
            };
            while let Some(ev) = rx.recv().await {
                sup.emit(ev);
            }
        });
    }

    async fn release_lab(self: &Arc<Self>, name: &str) -> Result<(), String> {
        // Serialised with `ensure_lab`: a daemon that is still starting has
        // no socket yet, and must not be taken for a dead one. Waiting for
        // the start to finish gives it a socket that takes `Shutdown`.
        let lock = self.ensure_lock(name).await;
        let _guard = lock.lock().await;
        self.release_lab_locked(name).await
    }

    /// The already-serialised half of [`Self::release_lab`], used by a
    /// restart that holds the name lock across release and start.
    async fn release_lab_locked(self: &Arc<Self>, name: &str) -> Result<(), String> {
        if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name)) {
            return Err(format!("invalid lab name `{name}`"));
        }
        let sock = crate::paths::lab_socket(name);
        // Keep the root even if the daemon's exit removes its registry entry.
        let entry = {
            let mut reg = self.registry.lock().await;
            let entry = reg.get(name).cloned();
            if entry.is_some() {
                reg.set_state(name, LabState::Stopping);
                reg.save_or_warn();
            }
            entry
        };
        if entry.is_none() && self.template_ops.owns_build_lab(name) {
            return Err(format!(
                "lab `{name}` belongs to an active template build; use `vmlab template stop`"
            ));
        }
        if let Some(entry) = &entry {
            let (pid, started) = (entry.pid, entry.started);
            // The deadline starts with the request, not with its answer: a
            // daemon that accepts and never answers is the one the deadline
            // is for. A daemon that works answers at once, with how long its
            // machines may take, and is given that long from then.
            let asked = tokio::time::timeout(RELEASE_DEADLINE, async {
                let client = LabClient::connect(&sock).await.ok()?;
                Some(client.send(LabRequest::Shutdown {}).await.ok())
            })
            .await;
            let (deadline, waited) = match asked {
                Ok(Some(reply)) => {
                    let deadline = release_deadline(reply.as_ref());
                    (deadline, deadline)
                }
                Ok(None) => {
                    // A daemon can still own machines after losing its socket.
                    if daemon_running(pid, started) {
                        let _ = nix::sys::signal::kill(
                            nix::unistd::Pid::from_raw(pid as i32),
                            nix::sys::signal::Signal::SIGTERM,
                        );
                    }
                    (RELEASE_DEADLINE, RELEASE_DEADLINE)
                }
                // Silent for the whole floor already.
                Err(_) => (std::time::Duration::ZERO, RELEASE_DEADLINE),
            };
            if !self.wait_daemon_gone(name, pid, deadline).await {
                tracing::warn!(
                    "lab daemon for {name} did not stop within {}s; killing it",
                    waited.as_secs()
                );
                if daemon_running(pid, started) {
                    let _ = nix::sys::signal::kill(
                        nix::unistd::Pid::from_raw(pid as i32),
                        nix::sys::signal::Signal::SIGKILL,
                    );
                }
                if !self
                    .wait_daemon_gone(name, pid, std::time::Duration::from_secs(5))
                    .await
                {
                    return Err(format!("lab daemon for {name} did not exit after SIGKILL"));
                }
            }
        }
        // A missing entry can also mean the supervisor lost track of a live
        // daemon. Only reap once we can exclude a current owner of the socket.
        let _guard = crate::proto::server::SocketGuard::acquire(&sock)
            .await
            .map_err(|e| format!("cannot reap processes for lab {name}: {e}"))?;
        let root = match &entry {
            Some(entry) => self.registry.lock().await.reap_root(name, &entry.root),
            None => None,
        };
        crate::qemu::process::reap_lab_orphans(name, root.as_deref())
            .await
            .map(|_| ())
    }

    /// Wait until the daemon `pid` no longer runs `name`, up to `deadline`.
    /// Returns whether it went.
    ///
    /// Gone means its entry is gone — the reaper's doing for a daemon this
    /// supervisor spawned — or the process is. A daemon adopted from an
    /// earlier supervisor has no reaper, so its exit is noticed here and its
    /// entry dropped here.
    async fn wait_daemon_gone(&self, name: &str, pid: u32, deadline: std::time::Duration) -> bool {
        let until = tokio::time::Instant::now() + deadline;
        loop {
            {
                let mut reg = self.registry.lock().await;
                let Some(started) = reg.get(name).filter(|e| e.pid == pid).map(|e| e.started)
                else {
                    return true;
                };
                if !daemon_running(pid, started) {
                    reg.remove_daemon(name, pid);
                    reg.save_or_warn();
                    return true;
                }
            }
            if tokio::time::Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// Restart a lab daemon so it re-reads `vmlab.wcl` from disk (the web UI's
    /// "reload" after editing the config). Stop the current daemon, wait for it
    /// to fully exit, then spawn a fresh one. Returns the new control socket.
    ///
    /// The caller is responsible for ensuring the lab is down (no running VMs):
    /// a restart drops the daemon's in-memory state, so a fresh daemon cannot
    /// re-adopt VMs the old one left running.
    ///
    /// That check and this request are two requests, so the caller names the
    /// daemon it checked (`daemon`, its pid). Two commands that both decided
    /// against one daemon then replace it once: the second finds a successor
    /// under the name, which it never checked and which may be booting a
    /// machine for the first, and leaves it in place. Returns the socket and
    /// whether this request replaced a daemon or started one.
    async fn restart_lab(
        self: &Arc<Self>,
        name: &str,
        root: PathBuf,
        daemon: Option<u32>,
        ended: &mut Vec<crate::qemu::process::EndedGuest>,
    ) -> Result<(PathBuf, bool), CommandError> {
        let root = registry::canonical_root(&root)?;
        let lock = self.ensure_lock(name).await;
        let _guard = lock.lock().await;

        let registered = {
            let registry = self.registry.lock().await;
            registry.check_name(name, &root)?;
            registry.get(name).map(|entry| entry.pid)
        };
        if let (Some(registered), Some(named)) = (registered, daemon)
            && registered != named
        {
            // Under the name lock: the successor is up, or `ensure` says
            // what became of it.
            let sock = self.ensure_lab_locked(name, root, ended).await?;
            return Ok((sock, false));
        }
        if registered.is_some() {
            // Returns once the old daemon is gone, so `ensure_lab` cannot
            // see it still alive (state Running + socket up) and hand back
            // the stale socket.
            self.release_lab_locked(name).await?;
        }
        let sock = self.ensure_lab_locked(name, root, ended).await?;
        Ok((sock, true))
    }
}

/// `error` with a line for each guest in `ended` added: a start that failed
/// after it ended orphaned guests still says it ended them.
fn with_ended(mut error: CommandError, ended: &[crate::qemu::process::EndedGuest]) -> CommandError {
    for guest in ended {
        error.message.push_str(&format!(
            "\n{}",
            crate::qemu::process::ended_guest_line(guest)
        ));
    }
    error
}

/// Wrapper giving command handlers access to `Arc<Supervisor>` (needed for
/// the tasks they spawn).
struct SupervisorHandler {
    sup: Arc<Supervisor>,
    /// The daemon's background tasks, cancelled + joined on `shutdown`.
    tasks: Arc<crate::lifecycle::TaskGroup>,
    started_by: StartedBy,
}

#[async_trait::async_trait]
impl Handler<SupRequest> for SupervisorHandler {
    async fn handle(&self, req: SupRequest, stream: &Streamer) -> Result<Value, CommandError> {
        let sup = &self.sup;
        if sup.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return match req {
                SupRequest::Shutdown {} => Ok(json!(true)),
                _ => Err(CommandError::conflict("vmlabd is shutting down")),
            };
        }
        match req {
            SupRequest::Ping {} => Ok(json!("pong")),
            SupRequest::Version {} => Ok(json!(crate::version::BUILD)),
            SupRequest::StartedBy {} => Ok(json!(self.started_by)),
            // Which network fast-path tier this daemon selected (PRD §9.1),
            // plus why the skipped kernel tiers were unavailable.
            SupRequest::FastPath {} => Ok(crate::net::fastpath::status_json()),
            SupRequest::HostDevices {} => Ok(json!(crate::host_devices::inspect())),
            SupRequest::Status {} => {
                let reg = sup.registry.lock().await;
                serde_json::to_value(reg.labs()).map_err(|e| CommandError::internal(e.to_string()))
            }
            // Spawn (or find) the lab daemon for a lab; returns its socket.
            // `ended` names the orphaned guests ended on the way, for the
            // command to print (lab-lifecycle-2 F16).
            SupRequest::LabEnsure { name, root } => {
                let mut ended = Vec::new();
                let sock = sup
                    .ensure_lab_reporting(&name, root, &mut ended)
                    .await
                    .map_err(|e| with_ended(e, &ended))?;
                Ok(json!({"socket": sock, "ended": ended}))
            }
            // Stop a lab daemon (after `down`/`destroy`).
            SupRequest::LabRelease { name } => {
                sup.release_lab(&name).await?;
                Ok(json!(true))
            }
            // Restart a lab daemon so it re-reads its config.
            SupRequest::LabRestart { name, root, daemon } => {
                let mut ended = Vec::new();
                let (sock, replaced) = sup
                    .restart_lab(&name, root, daemon, &mut ended)
                    .await
                    .map_err(|e| with_ended(e, &ended))?;
                Ok(json!({"socket": sock, "replaced": replaced, "ended": ended}))
            }
            // A lab daemon about to exit by itself.
            SupRequest::LabExiting { name, pid } => {
                sup.daemon_exiting(&name, pid).await;
                Ok(json!(true))
            }
            // Global segments (PRD §9.2): attach returns the trunk socket.
            SupRequest::GlobalAttach {
                name,
                subnet,
                peer,
                lab,
                members,
                mtu,
            } => {
                let joining = lab.map(|lab| global::Joining { lab, members, mtu });
                let (sock, warnings, subnet) =
                    sup.globals.attach(&name, subnet, peer, joining).await?;
                Ok(json!({"socket": sock, "warnings": warnings, "subnet": subnet.to_string()}))
            }
            SupRequest::GlobalDetach { name, lab } => {
                sup.globals.detach(&name, lab.as_deref()).await;
                Ok(json!(true))
            }
            SupRequest::GlobalList {} => Ok(json!(sup.globals.list().await)),
            SupRequest::GlobalLease { name, mac, claimed } => {
                let held = sup.globals.lease(&name, mac, claimed).await?;
                Ok(json!({"ip": held}))
            }
            SupRequest::GlobalForwardAdd {
                name,
                lab,
                mac,
                host,
                guest,
                proto,
                socket,
            } => {
                use crate::labd::netservices::Listen;
                let listen = socket.map_or(host.into(), Listen::Socket);
                let (id, port, removed) = sup
                    .globals
                    .add_forward(&name, &lab, mac, listen, guest, proto)
                    .await?;
                tokio::spawn({
                    let (sup, lab) = (sup.clone(), lab.clone());
                    async move {
                        if crate::wsl::ports::is_taken(port).await {
                            let warning = crate::wsl::ports::warning(&lab, port);
                            tracing::warn!("{warning}");
                            sup.emit(Event::new(
                                crate::wsl::ports::TAKEN,
                                lab,
                                json!({"host_port": port}),
                            ));
                            sup.wsl.warn(warning);
                        }
                    }
                });
                let disconnected = stream.disconnect_token();
                let globals = Arc::downgrade(&sup.globals);
                tokio::spawn(async move {
                    tokio::select! {
                        _ = removed.cancelled() => {}
                        _ = disconnected.cancelled() => {
                            if let Some(globals) = globals.upgrade() {
                                globals.remove_forward(&name, &lab, id).await;
                            }
                        }
                    }
                });
                Ok(json!([id, port]))
            }
            SupRequest::GlobalForwardRemove { name, lab, id } => {
                Ok(json!(sup.globals.remove_forward(&name, &lab, id).await))
            }
            SupRequest::UsbList {} => Ok(json!(sup.usb_list().await?)),
            SupRequest::GpuKeepAwake { gpu, address } => {
                let pid = sup.keepers.ensure(&gpu, &address).await?;
                Ok(json!({"pid": pid}))
            }
            SupRequest::WslLease {} => {
                sup.wsl.lease(stream.disconnect_token()).await;
                Ok(json!(true))
            }
            SupRequest::WslProgram {} => {
                sup.wsl.program(stream.disconnect_token()).await;
                Ok(json!(true))
            }
            SupRequest::WslWarnings {} => Ok(json!(sup.wsl.warnings().await)),
            // Template operations on a lab's declarations (PRD §6). All
            // take `lab` + `root` like `lab.ensure`, so the supervisor works
            // for labs it never started.
            SupRequest::TemplateList { lab, root, file } => {
                templates::list(lab, root, file, sup.template_ops.clone()).await
            }
            SupRequest::TemplateBuild {
                lab,
                root,
                template,
                arch,
                version,
                file,
                variants,
                attached,
            } => {
                templates::start_build(
                    sup.clone(),
                    lab,
                    root,
                    template,
                    arch,
                    templates::BuildTarget { version, variants },
                    file,
                    attached.then(|| stream.disconnect_token()),
                )
                .await
            }
            SupRequest::TemplateStopBuild {
                lab,
                arch,
                template,
            } => templates::stop_build(sup.clone(), lab, arch, template),
            SupRequest::TemplateStatus {} => Ok(templates::status(&sup.template_ops)),
            // The template store and its registries (PRD §3, §6): the
            // supervisor is the only thing that opens either.
            SupRequest::StoreList { remote } => store::list(remote).await,
            SupRequest::StoreRemove {
                reference,
                force,
                used_by,
            } => store::remove(reference, force, used_by).await,
            SupRequest::StoreUses {} => store::uses().await,
            SupRequest::StoreForgetUses { lab } => store::forget_uses(lab).await,
            SupRequest::StoreScanUses { folder } => store::scan_uses(folder).await,
            SupRequest::StoreForgetMoved {} => store::forget_moved().await,
            SupRequest::StoreCopyUses {
                from_data,
                to,
                to_data,
            } => store::copy_uses(from_data, to, to_data).await,
            SupRequest::StorePrune {
                filter,
                keep,
                apply,
                force,
            } => store::prune(filter, keep, apply, force).await,
            SupRequest::StoreExport { reference, out } => store::export(reference, out).await,
            SupRequest::StoreImport {
                archive,
                overwrite,
                trust_scripts,
            } => store::import(archive, overwrite, trust_scripts).await,
            SupRequest::StoreTrust { reference, agree } => store::trust(reference, agree).await,
            SupRequest::StorePull {
                target,
                arch,
                overwrite,
                all_variants,
            } => store::pull(target, arch, overwrite, all_variants).await,
            SupRequest::StorePush {
                reference,
                target,
                source,
                prerelease,
                allow_arch_removal,
                lab,
                upload_limit,
            } => {
                let moving_tag = crate::oci::client::MovingTag {
                    name: if prerelease {
                        "latest-prerelease"
                    } else {
                        "latest"
                    },
                    allow_arch_removal,
                };
                store::push(
                    sup.clone(),
                    reference,
                    target,
                    source,
                    moving_tag,
                    lab,
                    upload_limit,
                )
                .await
            }
            SupRequest::StoreStopPush {
                lab,
                arch,
                template,
            } => store::stop_push(sup.clone(), lab, arch, template),
            SupRequest::RegistrySearch {
                query,
                namespace,
                arch,
                containers,
            } => store::search(query, namespace, arch, containers).await,
            SupRequest::RegistryLogin {
                registry,
                username,
                password,
            } => store::login(registry, username, password).await,
            SupRequest::RegistryNamespaces {} => store::namespaces(),
            SupRequest::RegistryNamespaceAdd { namespace, use_for } => {
                store::namespace_add(namespace, use_for)
            }
            SupRequest::RegistryNamespaceRemove { namespace } => store::namespace_remove(namespace),
            SupRequest::Shutdown {} => {
                tracing::info!("supervisor shutdown requested");
                sup.shutting_down
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                let sup = sup.clone();
                let tasks = self.tasks.clone();
                // Spawned so this command's response reaches the caller before
                // the process goes away.
                tokio::spawn(async move {
                    teardown(&sup, &tasks).await;
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    std::process::exit(0);
                });
                Ok(json!(true))
            }
        }
    }
}

/// A supervisor serving `globals` on `sock`, with the production dispatch,
/// for tests outside this module that need one answering a lab daemon.
#[cfg(test)]
pub(crate) async fn serve_for_test(
    sock: &std::path::Path,
    globals: Arc<GlobalSegments>,
) -> crate::proto::server::Server<SupRequest> {
    let (events, _) = tokio::sync::broadcast::channel(64);
    let sup = Arc::new(Supervisor {
        registry: Mutex::new(Registry::default()),
        events,
        globals,
        ensure_locks: Mutex::new(std::collections::HashMap::new()),
        template_ops: templates::TemplateOps::default(),
        shutting_down: std::sync::atomic::AtomicBool::new(false),
        keepers: keepawake::Keepers::default(),
        wsl: crate::wsl::hold::Hold::here(),
    });
    crate::proto::server::Server::<SupRequest>::bind(
        sock,
        Arc::new(SupervisorHandler {
            sup,
            tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
            started_by: StartedBy::Command,
        }),
    )
    .await
    .expect("bind the test supervisor")
}

#[cfg(test)]
mod tests {
    use super::{daemon_running, process_running, process_start_time};

    #[tokio::test(start_paused = true)]
    async fn silent_usb_labs_share_one_timeout_window() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("silent.sock");
        let _listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let labs = vec![("a".into(), socket.clone()), ("b".into(), socket)];
        let deadline = std::time::Duration::from_secs(5);
        tokio::time::timeout(deadline, super::Supervisor::usb_holders(labs))
            .await
            .expect("serial lab queries exceeded the caller's deadline");
    }

    #[test]
    fn a_release_reaps_a_lab_that_has_no_entry() {
        run_orphan_fixture("release");
    }

    #[test]
    fn a_failed_lab_is_reaped_before_its_successor_starts() {
        run_orphan_fixture("restart");
    }

    /// A reap was one SIGKILL to every process of the lab, guests that run
    /// included, and a hypervisor killed that way drops what it had not
    /// flushed (docs/reviews/lab-lifecycle-2.md F16). The orphan here writes
    /// a marker file when it is asked to end, which a SIGKILL never lets it.
    #[test]
    fn a_reap_asks_before_it_kills() {
        run_orphan_fixture("asks");
    }

    /// The `up` that ended orphaned guests printed nothing about them
    /// (lab-lifecycle-2 F16): `lab.ensure` now names each guest it ended and
    /// why, for the command to print.
    #[test]
    fn up_reports_the_orphaned_guests_it_ends() {
        run_orphan_fixture("reports");
    }

    /// `daemon_exited` held the registry lock across the reap, which waits
    /// up to 35 s for the guests to end, and every request reads the
    /// registry (lab-lifecycle-2 N10). The orphan here takes SIGTERM without
    /// ending, so the reap waits for it while the registry is taken.
    #[test]
    fn a_reap_leaves_the_registry_free_while_it_waits() {
        run_orphan_fixture("unlocked");
    }

    const ORPHAN_FIXTURE: &str = "VMLAB_TEST_ORPHAN_FIXTURE";

    fn run_orphan_fixture(operation: &str) {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::orphan_fixture",
                "--ignored",
                "--nocapture",
            ])
            .env(ORPHAN_FIXTURE, operation)
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    #[ignore = "subprocess fixture with isolated registry and sockets"]
    async fn orphan_fixture() {
        use std::os::unix::process::ExitStatusExt;
        use std::sync::Arc;
        use tokio::io::AsyncReadExt;

        let Ok(operation) = std::env::var(ORPHAN_FIXTURE) else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        let name = format!("f10-{}", root.path().file_name().unwrap().to_str().unwrap());
        let qmp = crate::paths::lab_runtime_dir(&name).join("a/qmp.sock");
        // The helper of "asks" ends by itself on SIGTERM, and says so first.
        let marker = root.path().join("asked");
        let script = if operation == "asks" || operation == "reports" {
            "set -eu; trap 'echo asked > \"$ORPHAN_MARKER\"; exit 0' TERM; printf R; read -r line"
        } else if operation == "unlocked" {
            // Says it was asked, and ends only when its stdin closes.
            "trap 'echo asked > \"$ORPHAN_MARKER\"' TERM; printf R; \
             while :; do read -r line; s=$?; [ \"$s\" -gt 128 ] || exit 0; done"
        } else {
            "set -eu; printf R; read -r line"
        };
        let mut orphan = tokio::process::Command::new("bash")
            .args([
                "-c",
                "set -eu; exec -a qemu-system-x86_64 bash -c \"$ORPHAN_SCRIPT\" -- \"$@\"",
                "--",
                "-name",
                &format!("vmlab:{name}/a"),
                "-machine",
                "virt",
                "-qmp",
                &format!("unix:{}", qmp.display()),
            ])
            .env("ORPHAN_SCRIPT", script)
            .env("ORPHAN_MARKER", &marker)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        assert_eq!(orphan.stdout.take().unwrap().read_u8().await.unwrap(), b'R');

        let host = crate::config::host::HostConfig::default();
        let (events, _) = tokio::sync::broadcast::channel(64);
        let supervisor = Arc::new(super::Supervisor {
            registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
            events: events.clone(),
            globals: super::GlobalSegments::new(&host, events),
            ensure_locks: tokio::sync::Mutex::default(),
            template_ops: super::templates::TemplateOps::default(),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            keepers: super::keepawake::Keepers::default(),
            wsl: crate::wsl::hold::Hold::here(),
        });
        if operation == "unlocked" {
            std::fs::create_dir_all(crate::paths::state_dir()).unwrap();
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.clone(),
                    root: root.path().canonicalize().unwrap(),
                    pid: 0,
                    started: None,
                    state: super::registry::LabState::Stopping,
                })
                .unwrap();
            let exited = {
                let supervisor = supervisor.clone();
                let name = name.clone();
                tokio::spawn(async move {
                    supervisor
                        .daemon_exited(&name, 0, false, "its process is gone")
                        .await
                })
            };
            // The marker says the reap is past SIGTERM, in its wait.
            while !marker.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let labs = supervisor
                .registry
                .try_lock()
                .expect("the reap holds the registry while it waits")
                .labs()
                .len();
            assert_eq!(labs, 1);
            // Still waiting when the registry was taken: the reap ends only
            // after its orphan does.
            assert!(orphan.try_wait().unwrap().is_none());
            drop(orphan.stdin.take());
            exited.await.unwrap();
            assert!(orphan.wait().await.unwrap().success());
            assert!(supervisor.registry.lock().await.get(&name).is_none());
            return;
        }
        if operation != "release" {
            std::fs::create_dir_all(crate::paths::state_dir()).unwrap();
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.clone(),
                    root: root.path().canonicalize().unwrap(),
                    pid: 0,
                    started: None,
                    state: super::registry::LabState::Failed,
                })
                .unwrap();
            // The test binary cannot run a lab daemon. Its exit still proves
            // ensure got as far as spawning the replacement.
            let mut ended = Vec::new();
            let _ = supervisor
                .ensure_lab_reporting(&name, root.path().into(), &mut ended)
                .await;
            let reg = supervisor.registry.lock().await;
            assert!(reg.get(&name).is_none_or(|entry| entry.pid != 0));
            if operation == "reports" {
                assert_eq!(
                    ended,
                    vec![crate::qemu::process::EndedGuest {
                        name: "a".into(),
                        reason: "it ran with no lab daemon; it was asked to end (SIGTERM) and \
                                 quit"
                            .into(),
                    }]
                );
                let error = super::with_ended(super::CommandError::failed("no daemon"), &ended);
                assert_eq!(
                    error.message,
                    "no daemon\nended orphaned guest \"a\": it ran with no lab daemon; it was \
                     asked to end (SIGTERM) and quit"
                );
            }
        } else {
            supervisor.release_lab(&name).await.unwrap();
        }
        // wait closes stdin, letting the helper exit normally if it survived.
        let status = orphan.wait().await.unwrap();
        if operation == "asks" || operation == "reports" {
            assert!(
                marker.exists(),
                "the orphan was not asked to end before it was killed: {status:?}"
            );
            return;
        }
        // This helper has no handler, so the request itself ends it.
        assert_eq!(status.signal(), Some(nix::libc::SIGTERM));
    }

    #[test]
    fn a_leftover_pull_work_dir_is_swept() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("templates");
        let pull_work = store.join(".oci-pull");
        let push_work = dir.path().join("cache/oci-push");
        let image_cache = dir.path().join("oci");
        let staging = store.join(".staging-deadbeef");
        let abandoned_pull = pull_work.join("op-dead");
        let abandoned_push = push_work.join("op-dead");
        let abandoned_image = image_cache.join(".staging-deadbeef");
        let live_store =
            crate::staging::StagingDir::create(&store, crate::staging::STAGING_PREFIX, 0o777)
                .unwrap();
        let live_pull = crate::template::oci_bridge::fresh_work_dir(&pull_work).unwrap();
        let live_push = crate::template::oci_bridge::fresh_work_dir(&push_work).unwrap();
        let live_image = crate::oci::image::cache::ImageCache::new(image_cache.clone())
            .staging_dir()
            .unwrap();
        let installed = store.join("x86_64/base/1.0");
        let chunk = "chunks/base/chunk-0000.zst";
        for file in [
            staging.join("disk.qcow2"),
            abandoned_pull.join(chunk),
            abandoned_push.join(chunk),
            abandoned_image.join("layer-0000"),
            live_store.path().join("disk.qcow2"),
            live_pull.path().join(chunk),
            live_push.path().join(chunk),
            live_image.path().join("layer-0000"),
            installed.join("disk.qcow2"),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"partial").unwrap();
        }

        super::sweep_leftover_staging(
            &crate::template::TemplateStore::new(store.clone()),
            &push_work,
            &image_cache,
            &dir.path().join("artefacts"),
        );

        assert!(!staging.exists(), "abandoned template staging survived");
        assert!(!abandoned_pull.exists(), "abandoned pull survived");
        assert!(!abandoned_push.exists(), "abandoned push survived");
        assert!(
            !abandoned_image.exists(),
            "abandoned image staging survived"
        );
        assert!(live_store.path().join("disk.qcow2").is_file());
        assert!(live_pull.path().join(chunk).is_file());
        assert!(live_push.path().join(chunk).is_file());
        assert!(live_image.path().join("layer-0000").is_file());
        assert!(installed.join("disk.qcow2").is_file());
    }

    #[test]
    fn the_startup_sweep_removes_abandoned_artefact_downloads() {
        let data = tempfile::tempdir().unwrap();
        let cache = data.path().join("cache/artefacts");
        let digest = "ab".repeat(32);
        let partial = cache.join(format!(".{digest}.1-0-000000000.part"));
        let published = cache.join(format!("{digest}.artefact"));
        let unrelated = cache.join(".unrelated.part");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(&partial, b"partial").unwrap();
        std::fs::write(&published, b"published").unwrap();
        std::fs::write(&unrelated, b"unrelated").unwrap();

        super::sweep_leftover_staging(
            &crate::template::TemplateStore::new(data.path().join("templates")),
            &data.path().join("oci-push"),
            &data.path().join("oci"),
            &cache,
        );

        assert!(!partial.exists(), "abandoned artefact download survived");
        assert_eq!(std::fs::read(published).unwrap(), b"published");
        assert_eq!(std::fs::read(unrelated).unwrap(), b"unrelated");
    }

    #[test]
    fn the_startup_sweep_removes_abandoned_template_metadata() {
        let data = tempfile::tempdir().unwrap();
        let store = data.path().join("templates");
        let version = store.join("x86_64/base/1.0");
        let partial = version.join(".template.wcl.deadbeef");
        let published = version.join("template.wcl");
        let unrelated = version.join(".template.wcl.backup");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(&partial, b"partial").unwrap();
        std::fs::write(&published, b"published").unwrap();
        std::fs::write(&unrelated, b"unrelated").unwrap();

        super::sweep_leftover_staging(
            &crate::template::TemplateStore::new(store.clone()),
            &data.path().join("oci-push"),
            &data.path().join("oci"),
            &data.path().join("artefacts"),
        );

        assert!(!partial.exists(), "abandoned template metadata survived");
        assert_eq!(std::fs::read(published).unwrap(), b"published");
        assert_eq!(std::fs::read(unrelated).unwrap(), b"unrelated");
    }

    #[test]
    fn a_start_reaps_the_processes_of_a_leftover_build() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("x86_64-base-1.0");
        std::fs::create_dir(&work).unwrap();
        let lab = "build-x86_64-base";
        std::fs::write(
            work.join(crate::paths::LAB_FILE),
            format!("import <vmlab.wcl>\nlab \"{lab}\" {{}}\n"),
        )
        .unwrap();
        let runtime = crate::paths::runtime_dir();
        let lab_runtime = crate::paths::lab_runtime_dir(lab);
        let table = [
            (
                42,
                format!(
                    "vmlab-hv\0--machine\0{}/vms/build/machine.json\0",
                    lab_runtime.display()
                ),
            ),
            (
                43,
                format!(
                    "swtpm\0socket\0--ctrl\0type=unixio,path={}/vms/build/swtpm.sock\0",
                    lab_runtime.display()
                ),
            ),
            (
                44,
                format!("tail\0{}/vms/build/machine.json\0", lab_runtime.display()),
            ),
        ];
        let reaped = std::cell::RefCell::new(Vec::new());
        let swept = super::sweep_leftover_builds(
            dir.path(),
            &runtime,
            &super::Registry::default(),
            |lab, found_runtime| {
                assert!(work.is_dir());
                assert_eq!(found_runtime, runtime);
                reaped
                    .borrow_mut()
                    .extend(table.iter().filter_map(|(pid, cmdline)| {
                        crate::qemu::process::cmdline_belongs_to(cmdline.as_bytes(), lab)
                            .then_some(*pid)
                    }));
                true
            },
        );
        assert_eq!(swept, 1);
        assert_eq!(reaped.into_inner(), [42, 43]);
        assert!(!work.exists());
    }

    /// A release that kills a lab daemon before one guest's graceful stop
    /// could end cuts that guest's power in the middle of its shutdown
    /// (lab-lifecycle review F6). The longest ladder of a guest that acts on
    /// ACPI is one stopped while it boots with a sealed agent: the wait for
    /// that agent, then the agent, ACPI and quit rungs. Constants only, no
    /// clock.
    #[test]
    fn the_release_deadline_covers_the_longest_stop_plan() {
        use crate::labd::stop_plan::{StopFacts, plan_stop, plan_wait};
        let booting = StopFacts {
            force: false,
            agent_channel: true,
            agent_answered: false,
            agent_sealed: true,
            acpi_shutdown: true,
            ready_timeout: std::time::Duration::from_secs(300),
        };
        let longest = plan_wait(&plan_stop(&booting));
        assert!(
            longest < super::RELEASE_DEADLINE,
            "a booting guest's stop takes up to {}s, the release kills after {}s",
            longest.as_secs(),
            super::RELEASE_DEADLINE.as_secs()
        );
    }

    /// A lab daemon's machines can need longer than the floor: a guest that
    /// ignores ACPI waits its whole readiness budget for its agent, and the
    /// waves of a `down` stop one after the other. The release then waits
    /// what the daemon reports, plus the rest of its teardown. A reply that
    /// names nothing gets the floor.
    #[test]
    fn a_release_waits_out_the_stop_wait_its_daemon_reports() {
        use super::{RELEASE_DEADLINE, RELEASE_MARGIN, release_deadline};
        use std::time::Duration;
        let long = serde_json::json!({ "stop_within_secs": 750 });
        assert_eq!(
            release_deadline(Some(&long)),
            Duration::from_secs(750) + RELEASE_MARGIN
        );
        let short = serde_json::json!({ "stop_within_secs": 10 });
        assert_eq!(release_deadline(Some(&short)), RELEASE_DEADLINE);
        assert_eq!(
            release_deadline(Some(&serde_json::json!(true))),
            RELEASE_DEADLINE
        );
        assert_eq!(release_deadline(None), RELEASE_DEADLINE);
    }

    /// A pid is reused once its process is gone; the start time is what
    /// tells the daemon from whatever runs at its pid now.
    #[test]
    fn a_daemon_runs_only_while_its_pid_has_the_recorded_start_time() {
        let me = std::process::id();
        let started = process_start_time(me).expect("this process runs");
        assert_eq!(process_start_time(me), Some(started), "stable for a life");
        assert!(daemon_running(me, Some(started)));
        assert!(
            !daemon_running(me, Some(started + 1)),
            "another life at this pid"
        );
        assert!(
            daemon_running(me, None),
            "an entry without one falls back to the pid"
        );

        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert_eq!(process_start_time(pid), None);
        assert!(!daemon_running(pid, None));
    }

    const SILENT_DAEMON_HELPER: &str = "VMLAB_TEST_SILENT_DAEMON_ROOT";

    /// Review F7 (card #561): a daemon whose socket does not answer can
    /// still run — starting, or with its socket file gone. A release must
    /// stop it or keep its entry, never forget it while it runs.
    #[test]
    fn a_release_does_not_forget_a_live_daemon() {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::silent_daemon_release_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SILENT_DAEMON_HELPER, scratch.path())
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Isolated paths: a supervisor with one `running` entry whose pid and
    /// start time name a live helper process, and no socket at the lab's
    /// path.
    #[test]
    #[ignore = "subprocess helper for a_release_does_not_forget_a_live_daemon"]
    fn silent_daemon_release_helper() {
        use std::sync::Arc;

        let Some(root) = std::env::var_os(SILENT_DAEMON_HELPER) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let name = "f7-silent";
            assert!(!crate::paths::lab_socket(name).exists());
            let mut helper = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = helper.id().unwrap();
            // Reap the helper the moment it exits, as the supervisor's
            // reaper reaps a daemon it spawned.
            let reaper = tokio::spawn(async move {
                let _ = helper.wait().await;
            });

            let host = crate::config::host::HostConfig::default();
            let (events, _) = tokio::sync::broadcast::channel(64);
            let supervisor = Arc::new(super::Supervisor {
                registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
                events: events.clone(),
                globals: super::GlobalSegments::new(&host, events.clone()),
                ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
                template_ops: super::templates::TemplateOps::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                keepers: super::keepawake::Keepers::default(),
                wsl: crate::wsl::hold::Hold::here(),
            });
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.into(),
                    root: root.clone(),
                    pid,
                    started: process_start_time(pid),
                    state: super::registry::LabState::Running,
                })
                .unwrap();

            supervisor.release_lab(name).await.unwrap();

            let registered = supervisor.registry.lock().await.get(name).is_some();
            let running = process_start_time(pid).is_some();
            if running {
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(pid as i32),
                    nix::sys::signal::Signal::SIGKILL,
                );
            }
            let _ = reaper.await;
            assert!(
                !running || registered,
                "the release forgot daemon {pid}, which still runs"
            );
        });
    }

    const BUILD_INSPECTION_HELPER: &str = "VMLAB_TEST_BUILD_INSPECTION_ROOT";

    #[test]
    fn a_script_cannot_shadow_an_active_build_inspection_lab() {
        let scratch = tempfile::tempdir().unwrap();
        let test_exe = std::env::current_exe().unwrap();
        let output = std::process::Command::new(test_exe)
            .args([
                "--exact",
                "supervisor::tests::build_inspection_cli_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(BUILD_INSPECTION_HELPER, scratch.path())
            .env_remove("VMLAB_TEST_CLI")
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        print!("{}", String::from_utf8_lossy(&output.stdout));
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Real empty build and supervisor runtimes, isolated from the test
    /// process's paths. No machine is declared or booted.
    #[test]
    #[ignore = "subprocess helper for a_script_cannot_shadow_an_active_build_inspection_lab"]
    fn build_inspection_cli_helper() {
        use std::os::unix::fs::MetadataExt;
        use std::sync::Arc;
        use std::time::Duration;

        use crate::proto::client::LabClient;
        use crate::proto::server::Server;
        use crate::proto::{LabRequest, SupRequest};

        let Some(root) = std::env::var_os(BUILD_INSPECTION_HELPER) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let name = "build-x86-base";
            let source = format!("import <vmlab.wcl>\nlab \"{name}\" {{ }}\n");
            std::fs::write(root.join("vmlab.wcl"), &source).unwrap();
            std::fs::write(root.join("probe.jrh"), "use vmlab\nfn main(lab: Lab) { }\n")
                .unwrap();
            let config = crate::config::load_lab_source(&source, "vmlab.wcl", &root).unwrap();
            let (events, _) = tokio::sync::broadcast::channel(64);
            let log = Arc::new(crate::labd::events::EventLog::new(name, events.clone()).unwrap());
            let lab = crate::labd::lab::LabRuntime::build(
                config,
                log,
                &crate::profiles::ProfileSet::shipped().unwrap(),
            )
            .await
            .unwrap();
            let _inspection = crate::labd::build_lab::serve(&lab).await.unwrap().unwrap();
            let socket = crate::paths::lab_socket(name);
            let inode_before = std::fs::metadata(&socket).unwrap().ino();

            let host = crate::config::host::HostConfig::default();
            let supervisor = Arc::new(super::Supervisor {
                registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
                events: events.clone(),
                globals: super::GlobalSegments::new(&host, events.clone()),
                ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
                template_ops: super::templates::TemplateOps::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                keepers: super::keepawake::Keepers::default(),
                wsl: crate::wsl::hold::Hold::here(),
            });
            let _build = supervisor
                .template_ops
                .try_begin("source", "x86", "base", "build")
                .unwrap();
            let handler = Arc::new(super::SupervisorHandler {
                sup: supervisor.clone(),
                tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
                started_by: super::StartedBy::Command,
            });
            let _server = Server::<SupRequest>::bind(&crate::paths::supervisor_socket(), handler)
                .await
                .unwrap();

            let output = tokio::time::timeout(
                Duration::from_secs(10),
                tokio::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "supervisor::tests::build_inspection_script_cli_helper",
                        "--include-ignored",
                        "--nocapture",
                        "--test-threads=1",
                    ])
                    .current_dir(&root)
                    .env("VMLAB_INSTANCE", "")
                    .kill_on_drop(true)
                    .output(),
            )
            .await
            .expect("the CLI request must finish")
            .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            let shadow_log = crate::paths::state_dir().join(format!("labd-{name}.log"));
            let entries = supervisor.registry.lock().await.labs().to_vec();
            println!(
                "script helper status={} shadow_log={} registry_entries={} socket_inode_before={} socket_inode_after={} stderr={stderr}",
                output.status,
                shadow_log.exists(),
                entries.len(),
                inode_before,
                std::fs::metadata(&socket).unwrap().ino(),
            );
            // Before the guard, the unwanted __labd child is this test
            // executable and rejects that argument. Let its reaper finish.
            for entry in &entries {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                while process_running(entry.pid) && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(!process_running(entry.pid), "private child did not exit");
            }
            assert!(!shadow_log.exists(), "lab.ensure spawned a shadow daemon");
            assert!(entries.is_empty(), "lab.ensure registered a shadow daemon");
            assert!(
                output.status.success(),
                "CLI helper failed:\n{}\n{stderr}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(stderr.contains("active template build"), "{stderr}");
            assert_eq!(std::fs::metadata(&socket).unwrap().ino(), inode_before);
            let inspection = LabClient::connect(&socket).await.unwrap();
            assert!(inspection.send(LabRequest::Ping {}).await.is_ok());

            let other = root.join("other");
            std::fs::create_dir(&other).unwrap();
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.into(),
                    root: other.clone(),
                    pid: std::process::id(),
                    started: super::process_start_time(std::process::id()),
                    state: super::registry::LabState::Running,
                })
                .unwrap();
            let conflict = supervisor.ensure_lab(name, root.clone()).await.unwrap_err();
            assert!(conflict.message.contains("already registered from"), "{conflict}");
            assert!(conflict.message.contains(&other.display().to_string()), "{conflict}");
            assert!(!conflict.message.contains("active template build"), "{conflict}");
            supervisor.registry.lock().await.remove(name);
        });
    }

    #[test]
    #[ignore = "CLI subprocess for build_inspection_cli_helper"]
    fn build_inspection_script_cli_helper() {
        use clap::Parser;

        if std::env::var_os(BUILD_INSPECTION_HELPER).is_none() {
            return;
        }
        let cli = crate::cli::Cli::parse_from(["vmlab", "script", "probe.jrh"]);
        let exit = crate::cli::run_parsed(cli);
        assert_eq!(
            exit,
            std::process::ExitCode::from(crate::proto::ErrorCode::Conflict.exit_code())
        );
    }

    const LIVE_DAEMON_HELPER: &str = "VMLAB_TEST_LIVE_DAEMON_ROOT";

    /// A `failed` entry does not prove its daemon dead. A successor spawned
    /// beside a live one is a second owner of the lab's disks.
    #[test]
    fn a_failed_entry_with_a_live_daemon_is_not_shadowed() {
        let scratch = tempfile::tempdir().unwrap();
        let test_exe = std::env::current_exe().unwrap();
        let output = std::process::Command::new(test_exe)
            .args([
                "--exact",
                "supervisor::tests::live_daemon_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(LIVE_DAEMON_HELPER, scratch.path())
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// This process stands in for the live lab daemon: it serves the lab's
    /// control socket, and the registry names it in a `failed` entry.
    #[test]
    #[ignore = "subprocess helper for a_failed_entry_with_a_live_daemon_is_not_shadowed"]
    fn live_daemon_helper() {
        use std::sync::Arc;

        use crate::proto::client::LabClient;
        use crate::proto::server::{Handler, Server, Streamer};
        use crate::proto::{CommandError, LabRequest};

        struct Alive;

        #[async_trait::async_trait]
        impl Handler<LabRequest> for Alive {
            async fn handle(
                &self,
                _req: LabRequest,
                _s: &Streamer,
            ) -> Result<serde_json::Value, CommandError> {
                Ok(serde_json::Value::Null)
            }
        }

        let Some(root) = std::env::var_os(LIVE_DAEMON_HELPER) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let name = "shadowed";
            std::fs::write(
                root.join("vmlab.wcl"),
                format!("import <vmlab.wcl>\nlab \"{name}\" {{ }}\n"),
            )
            .unwrap();
            // With the directory there, nothing but the guard stands
            // between `ensure_lab` and the spawn.
            crate::paths::ensure_dir(&crate::paths::state_dir()).unwrap();
            let socket = crate::paths::lab_socket(name);
            let _daemon = Server::<LabRequest>::bind(&socket, Arc::new(Alive))
                .await
                .unwrap();

            let (events, _) = tokio::sync::broadcast::channel(64);
            let host = crate::config::host::HostConfig::default();
            let supervisor = Arc::new(super::Supervisor {
                registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
                events: events.clone(),
                globals: super::GlobalSegments::new(&host, events.clone()),
                ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
                template_ops: super::templates::TemplateOps::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                keepers: super::keepawake::Keepers::default(),
                wsl: crate::wsl::hold::Hold::here(),
            });
            let me = std::process::id();
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.into(),
                    root: super::registry::canonical_root(&root).unwrap(),
                    pid: me,
                    started: process_start_time(me),
                    state: super::registry::LabState::Failed,
                })
                .unwrap();

            let ensured = supervisor.ensure_lab(name, root.clone()).await;

            // Before the guard the unwanted `__labd` child is this test
            // executable, which rejects that argument. Let it finish.
            let entry = supervisor.registry.lock().await.get(name).cloned();
            if let Some(entry) = entry.as_ref().filter(|e| e.pid != me) {
                while process_running(entry.pid) {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            }
            let shadow_log = crate::paths::state_dir().join(format!("labd-{name}.log"));
            assert!(!shadow_log.exists(), "lab.ensure spawned a second daemon");
            let refusal = ensured.expect_err("a live daemon must not be shadowed");
            assert_eq!(refusal.code, crate::proto::ErrorCode::Conflict, "{refusal}");
            assert!(refusal.message.contains(&me.to_string()), "{refusal}");
            let entry = entry.expect("the entry stays");
            assert_eq!(entry.pid, me, "the entry still names the live daemon");

            let client = LabClient::connect(&socket).await.unwrap();
            assert!(client.send(LabRequest::Ping {}).await.is_ok());
        });
    }

    const STOPPING_DAEMON_HELPER: &str = "VMLAB_TEST_STOPPING_DAEMON_ROOT";
    const STOPPING_DAEMON_FAKE: &str = "VMLAB_TEST_STOPPING_DAEMON_FAKE";

    /// Review F13 (card #574): `stopping` is written before the daemon is
    /// asked to stop, so a supervisor killed in between leaves it for a
    /// daemon that still runs its machines. The next supervisor must adopt
    /// that daemon and watch its exit, not leave the lab `stopping` for good.
    #[test]
    fn a_stopping_entry_with_a_live_daemon_is_adopted() {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::stopping_daemon_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(STOPPING_DAEMON_HELPER, scratch.path())
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Isolated paths: a supervisor whose registry has one `stopping` entry
    /// for a child process that serves the lab's control socket, and a
    /// second one for a daemon that is gone.
    #[test]
    #[ignore = "subprocess helper for a_stopping_entry_with_a_live_daemon_is_adopted"]
    fn stopping_daemon_helper() {
        use std::sync::Arc;

        use super::registry::{LabEntry, LabState};
        use crate::proto::LabRequest;
        use crate::proto::client::LabClient;

        let Some(root) = std::env::var_os(STOPPING_DAEMON_HELPER) else {
            return;
        };
        let root = super::registry::canonical_root(std::path::Path::new(&root)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let name = "f13-stopping";
            let gone_name = "f13-gone";
            std::fs::write(
                root.join("vmlab.wcl"),
                format!("import <vmlab.wcl>\nlab \"{name}\" {{ }}\n"),
            )
            .unwrap();
            crate::paths::ensure_private_dir(&crate::paths::runtime_dir()).unwrap();
            crate::paths::ensure_dir(&crate::paths::state_dir()).unwrap();

            let mut daemon = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "supervisor::tests::stopping_daemon_fake",
                    "--include-ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(STOPPING_DAEMON_FAKE, name)
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = daemon.id().unwrap();
            let socket = crate::paths::lab_socket(name);
            loop {
                if let Ok(client) = LabClient::connect(&socket).await
                    && client.send(LabRequest::Ping {}).await.is_ok()
                {
                    break;
                }
                assert!(
                    daemon.try_wait().unwrap().is_none(),
                    "the fake lab daemon exited before it served"
                );
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }

            let mut exited = std::process::Command::new("true").spawn().unwrap();
            let gone_pid = exited.id();
            exited.wait().unwrap();

            let host = crate::config::host::HostConfig::default();
            let (events, _) = tokio::sync::broadcast::channel(64);
            let supervisor = Arc::new(super::Supervisor {
                registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
                events: events.clone(),
                globals: super::GlobalSegments::new(&host, events.clone()),
                ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
                template_ops: super::templates::TemplateOps::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                keepers: super::keepawake::Keepers::default(),
                wsl: crate::wsl::hold::Hold::here(),
            });
            {
                let mut reg = supervisor.registry.lock().await;
                reg.upsert(LabEntry {
                    name: name.into(),
                    root: root.clone(),
                    pid,
                    started: process_start_time(pid),
                    state: LabState::Stopping,
                })
                .unwrap();
                reg.upsert(LabEntry {
                    name: gone_name.into(),
                    root: root.clone(),
                    pid: gone_pid,
                    started: None,
                    state: LabState::Stopping,
                })
                .unwrap();
            }

            supervisor.adopt_existing_labs().await;

            let state = |lab: &'static str| {
                let supervisor = supervisor.clone();
                async move { supervisor.registry.lock().await.get(lab).map(|e| e.state) }
            };
            assert_eq!(
                state(name).await,
                Some(LabState::Running),
                "a daemon that runs and answers is adopted as running"
            );
            assert_eq!(
                state(gone_name).await,
                None,
                "a stopping entry whose daemon is gone is dropped"
            );
            // The daemon was not asked to stop.
            let client = LabClient::connect(&socket).await.unwrap();
            assert!(client.send(LabRequest::Ping {}).await.is_ok());
            drop(client);

            // Its exit is watched: nobody asked for this one, so the entry
            // leaves `running` for `failed`. An unwatched entry stays
            // `running` and this waits without end.
            daemon.kill().await.unwrap();
            while state(name).await == Some(LabState::Running) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert_eq!(state(name).await, Some(LabState::Failed));
        });
    }

    /// The live lab daemon of [`stopping_daemon_helper`]: it serves the
    /// lab's control socket until it is killed.
    #[test]
    #[ignore = "subprocess helper for stopping_daemon_helper"]
    fn stopping_daemon_fake() {
        use std::sync::Arc;

        use crate::proto::server::{Handler, Server, Streamer};
        use crate::proto::{CommandError, LabRequest};

        struct Alive;

        #[async_trait::async_trait]
        impl Handler<LabRequest> for Alive {
            async fn handle(
                &self,
                _req: LabRequest,
                _s: &Streamer,
            ) -> Result<serde_json::Value, CommandError> {
                Ok(serde_json::Value::Null)
            }
        }

        let Some(name) = std::env::var_os(STOPPING_DAEMON_FAKE) else {
            return;
        };
        let name = name.into_string().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let _daemon =
                Server::<LabRequest>::bind(&crate::paths::lab_socket(&name), Arc::new(Alive))
                    .await
                    .unwrap();
            std::future::pending::<()>().await;
        });
    }

    const SIGNALLED_TEARDOWN_HELPER: &str = "VMLAB_TEST_SIGNALLED_TEARDOWN_ROOT";

    /// Review F11 (card #572): the teardown a termination signal runs must
    /// close the supervisor to requests, as the `shutdown` request does. A
    /// lab daemon spawned or registered once the teardown has read its list
    /// of labs outlives the supervisor.
    #[test]
    fn a_signalled_teardown_refuses_requests() {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::signalled_teardown_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SIGNALLED_TEARDOWN_HELPER, scratch.path())
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Isolated paths. This process serves the control socket of the lab
    /// `f11-held`, whose registry entry names a helper process: the teardown
    /// sends it `Shutdown` and then waits for that process, so the arrival of
    /// `Shutdown` proves the teardown has read its list of labs and is inside
    /// a release. Two things then happen that no teardown may let through: a
    /// `lab.ensure` for another name arrives, and a `lab.ensure` that was
    /// accepted before the teardown began registers its daemon.
    #[test]
    #[ignore = "subprocess helper for a_signalled_teardown_refuses_requests"]
    fn signalled_teardown_helper() {
        use std::sync::Arc;

        use crate::proto::client::SupClient;
        use crate::proto::server::{Handler, Server, Streamer};
        use crate::proto::{CommandError, ErrorCode, LabRequest, ProtoError, SupRequest};

        /// Answers every request and reports each `Shutdown` it is sent.
        struct Held(tokio::sync::mpsc::UnboundedSender<()>);

        #[async_trait::async_trait]
        impl Handler<LabRequest> for Held {
            async fn handle(
                &self,
                req: LabRequest,
                _s: &Streamer,
            ) -> Result<serde_json::Value, CommandError> {
                if matches!(req, LabRequest::Shutdown {}) {
                    let _ = self.0.send(());
                }
                Ok(serde_json::Value::Null)
            }
        }

        let Some(root) = std::env::var_os(SIGNALLED_TEARDOWN_HELPER) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let (held, late, inflight) = ("f11-held", "f11-late", "f11-inflight");
            crate::paths::ensure_dir(&crate::paths::state_dir()).unwrap();
            let root = super::registry::canonical_root(&root).unwrap();

            let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::unbounded_channel();
            let _daemon = Server::<LabRequest>::bind(
                &crate::paths::lab_socket(held),
                Arc::new(Held(shutdown_tx)),
            )
            .await
            .unwrap();
            // The process the held lab's entry names. The release waits for
            // it, so the teardown stays inside that release until it is
            // killed below.
            let mut helper = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let held_pid = helper.id().unwrap();
            let reaper = tokio::spawn(async move {
                let _ = helper.wait().await;
            });
            // A pid no process has: the daemon the in-flight `lab.ensure`
            // registers. Its release needs no process to wait for.
            let mut gone = std::process::Command::new("true").spawn().unwrap();
            let gone_pid = gone.id();
            gone.wait().unwrap();

            let host = crate::config::host::HostConfig::default();
            let (events, _) = tokio::sync::broadcast::channel(64);
            let supervisor = Arc::new(super::Supervisor {
                registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
                events: events.clone(),
                globals: super::GlobalSegments::new(&host, events.clone()),
                ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
                template_ops: super::templates::TemplateOps::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                keepers: super::keepawake::Keepers::default(),
                wsl: crate::wsl::hold::Hold::here(),
            });
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: held.into(),
                    root: root.join(held),
                    pid: held_pid,
                    started: process_start_time(held_pid),
                    state: super::registry::LabState::Running,
                })
                .unwrap();
            let tasks = Arc::new(crate::lifecycle::TaskGroup::new());
            let handler = Arc::new(super::SupervisorHandler {
                sup: supervisor.clone(),
                tasks: tasks.clone(),
                started_by: super::StartedBy::Command,
            });
            let _server = Server::<SupRequest>::bind(&crate::paths::supervisor_socket(), handler)
                .await
                .unwrap();
            let client = SupClient::connect(&crate::paths::supervisor_socket())
                .await
                .unwrap();

            // A `lab.ensure` accepted before the teardown: it holds the
            // name's lock, as `ensure_lab` does until its daemon answers.
            let inflight_lock = supervisor.ensure_lock(inflight).await;
            let inflight_guard = inflight_lock.lock().await;

            // What the `shutdown` request does.
            let teardown = tokio::spawn({
                let (supervisor, tasks) = (supervisor.clone(), tasks.clone());
                async move { super::teardown(&supervisor, &tasks).await }
            });
            shutdown_rx.recv().await.expect("the held lab is released");

            let ensured = client
                .send(SupRequest::LabEnsure {
                    name: late.into(),
                    root: root.clone(),
                })
                .await;
            // Before the fix the unwanted `__labd` child is this test
            // executable, which rejects that argument, and `lab.ensure`
            // answers only once its reaper has marked the entry failed.
            let late_log = crate::paths::state_dir().join(format!("labd-{late}.log"));
            let late_registered = supervisor.registry.lock().await.get(late).is_some();

            // The in-flight `lab.ensure` registers its daemon and returns.
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: inflight.into(),
                    root: root.join(inflight),
                    pid: gone_pid,
                    started: None,
                    state: super::registry::LabState::Running,
                })
                .unwrap();
            drop(inflight_guard);

            // End the held daemon, so its release and the teardown finish.
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(held_pid as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
            let _ = reaper.await;
            teardown.await.unwrap();

            let left: Vec<String> = {
                let registry = supervisor.registry.lock().await;
                registry.labs().iter().map(|l| l.name.clone()).collect()
            };
            let mut faults = Vec::new();
            match &ensured {
                Err(ProtoError::Remote(e))
                    if e.code == ErrorCode::Conflict && e.message.contains("shutting down") => {}
                other => faults.push(format!(
                    "lab.ensure during the teardown was not refused as shutting down: {other:?}"
                )),
            }
            if late_log.exists() || late_registered {
                faults.push(format!(
                    "lab.ensure during the teardown spawned a lab daemon (log: {}, entry: \
                     {late_registered})",
                    late_log.exists()
                ));
            }
            if !left.is_empty() {
                faults.push(format!("the teardown left lab(s) registered: {left:?}"));
            }
            assert!(faults.is_empty(), "{}", faults.join("\n"));
        });
    }

    const SUPERSEDED_RESTART_HELPER: &str = "VMLAB_TEST_SUPERSEDED_RESTART_ROOT";

    /// Review F12 (card #573): two commands read one daemon's status after
    /// an edit and both ask for `lab.restart`. The first restart replaces
    /// that daemon and boots a machine on the successor. The second names
    /// the daemon it decided against, so it must leave the successor, and
    /// the machine, alone.
    #[test]
    fn a_restart_names_the_daemon_it_replaces() {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::superseded_restart_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SUPERSEDED_RESTART_HELPER, scratch.path())
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Isolated paths: the state after the first of the two restarts. The
    /// registry names the successor, a fake lab daemon whose control socket
    /// this process serves and whose pid is a helper process, and a machine
    /// was started on it. The second `lab.restart` arrives over the
    /// supervisor's socket and names the first daemon, which is gone.
    #[test]
    #[ignore = "subprocess helper for a_restart_names_the_daemon_it_replaces"]
    fn superseded_restart_helper() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

        use crate::proto::client::{LabClient, SupClient};
        use crate::proto::server::{Handler, Server, Streamer};
        use crate::proto::{CommandError, LabRequest, SupRequest};

        /// A lab daemon as far as a restart goes: it answers, it runs a
        /// machine, and a `shutdown` stops that machine and ends the
        /// daemon's process.
        struct Successor {
            pid: u32,
            machine_running: AtomicBool,
            shutdowns: AtomicU32,
        }

        #[async_trait::async_trait]
        impl Handler<LabRequest> for Successor {
            async fn handle(
                &self,
                req: LabRequest,
                _s: &Streamer,
            ) -> Result<serde_json::Value, CommandError> {
                if let LabRequest::Shutdown {} = req {
                    self.shutdowns.fetch_add(1, Ordering::SeqCst);
                    self.machine_running.store(false, Ordering::SeqCst);
                    let _ = nix::sys::signal::kill(
                        nix::unistd::Pid::from_raw(self.pid as i32),
                        nix::sys::signal::Signal::SIGKILL,
                    );
                }
                Ok(serde_json::json!(true))
            }
        }

        let Some(root) = std::env::var_os(SUPERSEDED_RESTART_HELPER) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let name = "f12-restarted";
            std::fs::write(
                root.join("vmlab.wcl"),
                format!("import <vmlab.wcl>\nlab \"{name}\" {{ }}\n"),
            )
            .unwrap();
            crate::paths::ensure_dir(&crate::paths::state_dir()).unwrap();

            // The successor's process. It lives while the first daemon's
            // pid is taken, so the two pids differ.
            let mut process = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let successor_pid = process.id().unwrap();
            // Reaped the moment it exits, as the supervisor's reaper reaps
            // a daemon it spawned.
            let reaper = tokio::spawn(async move {
                let _ = process.wait().await;
            });
            // The daemon both commands read their status from: replaced by
            // the first restart, so gone.
            let mut first = std::process::Command::new("true").spawn().unwrap();
            let first_pid = first.id();
            first.wait().unwrap();
            assert_ne!(first_pid, successor_pid);

            let successor = Arc::new(Successor {
                pid: successor_pid,
                machine_running: AtomicBool::new(false),
                shutdowns: AtomicU32::new(0),
            });
            let socket = crate::paths::lab_socket(name);
            let _daemon = Server::<LabRequest>::bind(&socket, successor.clone())
                .await
                .unwrap();

            let (events, _) = tokio::sync::broadcast::channel(64);
            let host = crate::config::host::HostConfig::default();
            let supervisor = Arc::new(super::Supervisor {
                registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
                events: events.clone(),
                globals: super::GlobalSegments::new(&host, events.clone()),
                ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
                template_ops: super::templates::TemplateOps::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                keepers: super::keepawake::Keepers::default(),
                wsl: crate::wsl::hold::Hold::here(),
            });
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.into(),
                    root: super::registry::canonical_root(&root).unwrap(),
                    pid: successor_pid,
                    started: process_start_time(successor_pid),
                    state: super::registry::LabState::Running,
                })
                .unwrap();
            let handler = Arc::new(super::SupervisorHandler {
                sup: supervisor.clone(),
                tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
                started_by: super::StartedBy::Command,
            });
            let _server = Server::<SupRequest>::bind(&crate::paths::supervisor_socket(), handler)
                .await
                .unwrap();

            // The first command's `up` boots its machine on the successor.
            // Set here and not sent as `machine.start`: the protocol report
            // would list the supervisor as a caller of that command.
            successor.machine_running.store(true, Ordering::SeqCst);
            assert!(
                LabClient::connect(&socket)
                    .await
                    .unwrap()
                    .send(LabRequest::Ping {})
                    .await
                    .is_ok()
            );

            // The second command's restart, decided against the first daemon.
            let reply = SupClient::connect(&crate::paths::supervisor_socket())
                .await
                .unwrap()
                .send(SupRequest::LabRestart {
                    name: name.into(),
                    root: root.clone(),
                    daemon: Some(first_pid),
                })
                .await;

            let shutdowns = successor.shutdowns.load(Ordering::SeqCst);
            let machine_running = successor.machine_running.load(Ordering::SeqCst);
            let entry = supervisor.registry.lock().await.get(name).cloned();
            let alive = process_start_time(successor_pid).is_some();
            if alive {
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(successor_pid as i32),
                    nix::sys::signal::Signal::SIGKILL,
                );
            }
            let _ = reaper.await;

            assert_eq!(
                shutdowns, 0,
                "the second restart shut the successor down (reply: {reply:?})"
            );
            assert!(machine_running, "the second restart stopped the machine");
            assert!(alive, "the successor's process is gone");
            let entry = entry.expect("the successor stays registered");
            assert_eq!(entry.pid, successor_pid, "the same daemon runs the lab");
            assert_eq!(entry.state, super::registry::LabState::Running);
            let reply = reply.expect("the restart answers with the successor");
            assert_eq!(reply["socket"], serde_json::json!(socket));
            assert_eq!(reply["replaced"], false, "nothing was replaced");
        });
    }

    #[test]
    fn an_exited_child_is_not_running_before_it_is_reaped() {
        assert!(process_running(std::process::id()));
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        // Exited but not yet waited on: a zombie, which a release must treat
        // as gone.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while process_running(pid) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!process_running(pid));
        child.wait().unwrap();
        assert!(!process_running(pid));
    }

    /// Answers `global.attach` with a trunk socket the test holds, as a
    /// supervisor that is about to be killed would.
    struct DoomedSupervisor {
        trunk: std::path::PathBuf,
    }

    #[async_trait::async_trait]
    impl crate::proto::server::Handler<crate::proto::SupRequest> for DoomedSupervisor {
        async fn handle(
            &self,
            req: crate::proto::SupRequest,
            _stream: &crate::proto::server::Streamer,
        ) -> Result<serde_json::Value, crate::proto::CommandError> {
            match req {
                crate::proto::SupRequest::GlobalAttach { .. } => Ok(serde_json::json!({
                    "socket": self.trunk,
                    "warnings": [],
                    "subnet": "10.214.3.0/24",
                })),
                _ => Err(crate::proto::CommandError::internal("not served here")),
            }
        }
    }

    /// Issue #2507: a termination signal ends vmlabd and leaves its labs
    /// running. The lab daemon here is a process that has no socket, which a
    /// release would end with SIGTERM: after the detach it still runs, and
    /// its entry stays for the next supervisor to adopt.
    #[tokio::test]
    async fn a_termination_signal_leaves_the_labs_running() {
        let mut daemon = tokio::process::Command::new("sleep")
            .arg("1000")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = daemon.id().unwrap();
        let (supervisor, _) = bare_supervisor();
        let name = "detach-2507";
        supervisor
            .registry
            .lock()
            .await
            .upsert(super::registry::LabEntry {
                name: name.into(),
                root: std::path::PathBuf::from("/labs/detach-2507"),
                pid,
                started: process_start_time(pid),
                state: super::registry::LabState::Running,
            })
            .unwrap();
        // A start that finishes while the detach waits for it.
        let lock = supervisor.ensure_lock("starting").await;
        let held = lock.clone().lock_owned().await;
        let release = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            drop(held);
        });

        let tasks = crate::lifecycle::TaskGroup::new();
        super::detach(&supervisor, &tasks).await;
        release.await.unwrap();

        assert!(
            supervisor
                .shutting_down
                .load(std::sync::atomic::Ordering::SeqCst)
        );
        assert!(
            daemon.try_wait().unwrap().is_none(),
            "the lab daemon was ended"
        );
        let reg = supervisor.registry.lock().await;
        let entry = reg.get(name).expect("the lab stays registered");
        assert_eq!(entry.state, super::registry::LabState::Running);
        assert_eq!(entry.pid, pid);
    }

    /// F9 (docs/reviews/lab-lifecycle.md): two labs share the global
    /// segment `corp`. The supervisor they attached to dies, and its
    /// segments with it. The supervisor that replaces it must hold `corp`
    /// again with both labs as members, on the subnet their guests have
    /// leases in, and a frame from one lab must reach the other.
    #[tokio::test]
    async fn adopted_labs_attach_their_global_segments_again() {
        use crate::net::frame::{MAC_BROADCAST, eth_build};
        use crate::net::switch::PortClass;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let sup_sock = dir.path().join("vmlabd.sock");
        let trunk = dir.path().join("doomed-corp.sock");
        let network = |lab: &str| {
            let src = format!(
                "import <vmlab.wcl>\nlab \"{lab}\" {{ segment \"corp\" {{ global = true }} }}"
            );
            let lab = crate::config::load_lab_source(&src, "<t>", std::path::Path::new("/tmp"))
                .unwrap()
                .lab;
            let host = crate::config::host::HostConfig::default();
            crate::labd::network::LabNetwork::build(&lab, host.subnet_pool).unwrap()
        };
        let (mut a, mut b) = (network("a"), network("b"));

        // The first supervisor: both labs attach and bridge their trunks.
        let doomed = crate::proto::server::Server::<crate::proto::SupRequest>::bind(
            &sup_sock,
            Arc::new(DoomedSupervisor {
                trunk: trunk.clone(),
            }),
        )
        .await
        .unwrap();
        let trunks = tokio::net::UnixListener::bind(&trunk).unwrap();
        a.attach_globals_via(&sup_sock, "a").await;
        b.attach_globals_via(&sup_sock, "b").await;
        assert!(a.global_warnings().is_empty());
        assert!(b.global_warnings().is_empty());
        let held = [
            trunks.accept().await.unwrap().0,
            trunks.accept().await.unwrap().0,
        ];

        // It dies: its socket, its trunk listener and both trunks go.
        drop(doomed);
        drop(trunks);
        drop(held);

        // Its successor starts with no segments, as a new vmlabd does.
        let (events, _) = tokio::sync::broadcast::channel(64);
        let globals = super::GlobalSegments::new_at(
            dir.path().join("global"),
            "test.internal".into(),
            None,
            None,
            events.clone(),
        );
        let supervisor = Arc::new(super::Supervisor {
            registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
            events,
            globals: globals.clone(),
            ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            template_ops: super::templates::TemplateOps::default(),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            keepers: super::keepawake::Keepers::default(),
            wsl: crate::wsl::hold::Hold::here(),
        });
        let _successor = crate::proto::server::Server::<crate::proto::SupRequest>::bind(
            &sup_sock,
            Arc::new(super::SupervisorHandler {
                sup: supervisor,
                tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
                started_by: super::StartedBy::Command,
            }),
        )
        .await
        .unwrap();

        // A frame from lab a's side of `corp` reaches lab b's side once both
        // have attached again; resend until it does.
        let from_a = a
            .segment_mut("corp")
            .unwrap()
            .switch
            .add_channel_port(PortClass::Service);
        let mut at_b = b
            .segment_mut("corp")
            .unwrap()
            .switch
            .add_channel_port(PortClass::Service);
        let frame = bytes::Bytes::from(eth_build(
            MAC_BROADCAST,
            crate::config::model::MacAddr([0x02, 0, 0, 0, 0, 0x0a]),
            0x88b5,
            b"from lab a",
        ));
        'delivered: loop {
            from_a.tx.send(frame.clone()).await.unwrap();
            let resend = tokio::time::sleep(std::time::Duration::from_millis(50));
            tokio::pin!(resend);
            loop {
                tokio::select! {
                    got = at_b.rx.recv() => {
                        if got.unwrap() == frame {
                            break 'delivered;
                        }
                    }
                    () = &mut resend => break,
                }
            }
        }

        let list = globals.list().await;
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0]["name"], "corp");
        assert_eq!(list[0]["labs"], serde_json::json!(["a", "b"]));
        assert_eq!(list[0]["refcount"], 2);
        assert_eq!(list[0]["subnet"], "10.214.3.0/24");
    }

    const UNREADABLE_HOST_CONFIG_HELPER: &str = "VMLAB_TEST_UNREADABLE_HOST_CONFIG";

    /// Review finding F17: the supervisor reads the host config one time and
    /// outlives every lab. Started on a file that does not load, it must not
    /// serve on the defaults: it exits and names the mistake.
    #[test]
    fn a_supervisor_does_not_start_on_an_unreadable_host_config() {
        let scratch = tempfile::tempdir().unwrap();
        let config = scratch.path().join("config/vmlab");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.wcl"),
            "import <vmlab-host.wcl>\nhost { psk = \"k\" trunk_port = 0 }\n",
        )
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::unreadable_host_config_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(UNREADABLE_HOST_CONFIG_HELPER, "1")
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Isolated paths: the supervisor's own start, raced against its socket
    /// answering. The start must end first, with the error.
    #[test]
    #[ignore = "subprocess helper for a_supervisor_does_not_start_on_an_unreadable_host_config"]
    fn unreadable_host_config_helper() {
        if std::env::var_os(UNREADABLE_HOST_CONFIG_HELPER).is_none() {
            return;
        }
        assert!(
            crate::paths::config_dir().join("config.wcl").is_file(),
            "the fixture's host config is not where the supervisor reads it"
        );
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let serves = async {
                let sock = crate::paths::supervisor_socket();
                loop {
                    if let Ok(client) = crate::proto::client::SupClient::connect(&sock).await
                        && client.send(crate::proto::SupRequest::Ping {}).await.is_ok()
                    {
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            };
            tokio::select! {
                ended = super::run_async(super::StartedBy::Command) => {
                    let error = format!("{:#}", ended.expect_err("the start is refused"));
                    assert!(error.contains("host config"), "{error}");
                    assert!(error.contains("trunk_port"), "{error}");
                }
                () = serves => panic!("the supervisor serves on the defaults"),
            }
        });
        // A started supervisor leaves tasks that never end: do not wait for
        // the runtime to drop them.
        std::process::exit(0);
    }

    /// Run the ignored test `helper` of this module in a process of its own,
    /// under isolated XDG paths in a scratch directory it is told through
    /// the variable `env`.
    fn run_isolated_helper(helper: &str, env: &str) {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("supervisor::tests::{helper}"),
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(env, scratch.path())
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A supervisor with an empty registry, and its event channel.
    fn bare_supervisor() -> (
        std::sync::Arc<super::Supervisor>,
        tokio::sync::broadcast::Sender<crate::proto::Event>,
    ) {
        let host = crate::config::host::HostConfig::default();
        let (events, _) = tokio::sync::broadcast::channel(64);
        let supervisor = std::sync::Arc::new(super::Supervisor {
            registry: tokio::sync::Mutex::new(super::registry::Registry::default()),
            events: events.clone(),
            globals: super::GlobalSegments::new(&host, events.clone()),
            ensure_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            template_ops: super::templates::TemplateOps::default(),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            keepers: super::keepawake::Keepers::default(),
            wsl: crate::wsl::hold::Hold::here(),
        });
        (supervisor, events)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn ping_during_blocking_lab_io() {
        use crate::proto::{SupRequest, client::SupClient, server::Server};
        use std::sync::Arc;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("sup.sock");
        let (sup, _) = bare_supervisor();
        let handler = super::SupervisorHandler {
            sup: sup.clone(),
            tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
            started_by: super::StartedBy::Command,
        };
        let _server = Server::<SupRequest>::bind(&socket, Arc::new(handler))
            .await
            .unwrap();
        let (started, waiting) = tokio::sync::oneshot::channel();
        let (finish, stalled) = std::sync::mpsc::channel();
        let lab = tokio::spawn(async move {
            let _registry = sup.registry.lock().await;
            super::blocking_lab_io(|| {
                started.send(()).unwrap();
                stalled.recv_timeout(Duration::from_secs(5)).unwrap();
            });
        });
        waiting.await.unwrap();
        let client = SupClient::connect(&socket).await.unwrap();
        let pong = client.send(SupRequest::Ping {}).await.unwrap();
        assert_eq!(pong, "pong");
        finish.send(()).unwrap();
        lab.await.unwrap();
    }

    /// A lab daemon that accepts every connection on `socket` and never
    /// writes: one stopped with SIGSTOP, held by a debugger, or hung. Each
    /// accepted connection is reported on the channel and kept open.
    fn silent_daemon(socket: &std::path::Path) -> tokio::sync::mpsc::UnboundedReceiver<()> {
        crate::paths::ensure_private_dir(socket.parent().unwrap()).unwrap();
        let listener = tokio::net::UnixListener::bind(socket).unwrap();
        let (accepted_tx, accepted_rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                open.push(stream);
                let _ = accepted_tx.send(());
            }
        });
        accepted_rx
    }

    /// The clock of these fixtures moves only when every task waits, and
    /// then straight to the next timer: a wait that never ends shows as the
    /// fixture's own bound passing, at no cost in real time.
    fn paused_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn ensure_locks_keep_active_names_and_forget_idle_ones() {
        let (supervisor, _) = bare_supervisor();
        let active = supervisor.ensure_lock("active").await;
        let _guard = active.lock().await;
        for i in 0..100 {
            supervisor.ensure_lock(&format!("temporary-{i}")).await;
        }
        let same = supervisor.ensure_lock("active").await;
        assert!(same.try_lock().is_err());
        assert_eq!(supervisor.ensure_locks.lock().await.len(), 1);
    }

    const STARTUP_HELPER: &str = "VMLAB_TEST_STARTUP_ROOT";

    #[test]
    fn registry_write_failure_reaps_the_child_and_releases_the_name() {
        run_isolated_helper("registry_write_failure_helper", STARTUP_HELPER);
    }

    #[test]
    #[ignore = "subprocess helper with isolated registry and paused clock"]
    fn registry_write_failure_helper() {
        let Some(root) = std::env::var_os(STARTUP_HELPER) else {
            return;
        };
        paused_runtime().block_on(async {
            let (supervisor, _) = bare_supervisor();
            let path = crate::paths::state_dir().join("labs.json");
            std::fs::create_dir_all(&path).unwrap();
            let child = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = child.id().unwrap();
            let name = "registry-failure";
            let error = supervisor
                .start_daemon(name, root.into(), child)
                .await
                .unwrap_err();
            assert!(error.message.contains("labs.json"), "{error}");
            assert!(path.is_dir());
            assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
            assert!(supervisor.registry.lock().await.get(name).is_none());
        });
    }

    #[test]
    fn startup_timeout_reaps_the_child_and_releases_the_name() {
        run_isolated_helper("startup_timeout_helper", STARTUP_HELPER);
    }

    #[test]
    #[ignore = "subprocess helper with isolated registry and paused clock"]
    fn startup_timeout_helper() {
        let Some(root) = std::env::var_os(STARTUP_HELPER) else {
            return;
        };
        paused_runtime().block_on(async {
            let (supervisor, events) = bare_supervisor();
            let mut rx = events.subscribe();
            let child = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = child.id().unwrap();
            let name = "startup-timeout";
            let error = supervisor
                .start_daemon(name, root.into(), child)
                .await
                .unwrap_err();
            assert!(error.message.contains("did not come up"), "{error}");
            assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
            assert!(supervisor.registry.lock().await.get(name).is_none());
            assert!(super::Registry::load().unwrap().get(name).is_none());
            assert!(rx.try_recv().is_err());
        });
    }

    #[test]
    fn startup_exit_is_not_a_crash() {
        run_isolated_helper("startup_exit_helper", STARTUP_HELPER);
    }

    #[tokio::test]
    #[ignore = "subprocess helper with isolated registry"]
    async fn startup_exit_helper() {
        let Some(root) = std::env::var_os(STARTUP_HELPER) else {
            return;
        };
        let (supervisor, events) = bare_supervisor();
        let mut rx = events.subscribe();
        crate::paths::ensure_dir(&crate::paths::state_dir()).unwrap();
        // The test executable rejects __labd and exits nonzero.
        let name = "startup-exit";
        let error = supervisor.ensure_lab(name, root.into()).await.unwrap_err();
        assert!(error.message.contains("failed during startup"), "{error}");
        assert!(supervisor.registry.lock().await.get(name).is_none());
        assert!(super::Registry::load().unwrap().get(name).is_none());
        assert!(rx.try_recv().is_err());
    }

    const SILENT_RELEASE_HELPER: &str = "VMLAB_TEST_SILENT_RELEASE_ROOT";

    /// Review lab-lifecycle-2 F19: a release waited for the reply to
    /// `Shutdown` before it had a deadline, so a daemon that accepts and
    /// never answers was never killed and the release never returned.
    #[test]
    fn a_release_reaches_its_deadline_on_a_silent_daemon() {
        run_isolated_helper("silent_release_helper", SILENT_RELEASE_HELPER);
    }

    /// Isolated paths, paused clock: one `running` entry whose pid and start
    /// time name a live helper process and whose socket accepts and never
    /// answers.
    #[test]
    #[ignore = "subprocess helper for a_release_reaches_its_deadline_on_a_silent_daemon"]
    fn silent_release_helper() {
        let Some(root) = std::env::var_os(SILENT_RELEASE_HELPER) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        paused_runtime().block_on(async {
            let name = "f19-release";
            let mut accepted = silent_daemon(&crate::paths::lab_socket(name));
            let mut helper = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = helper.id().unwrap();
            let reaper = tokio::spawn(async move {
                let _ = helper.wait().await;
            });
            let (supervisor, _events) = bare_supervisor();
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.into(),
                    root: root.clone(),
                    pid,
                    started: process_start_time(pid),
                    state: super::registry::LabState::Running,
                })
                .unwrap();

            let began = tokio::time::Instant::now();
            let mut release = tokio::spawn({
                let supervisor = supervisor.clone();
                async move { supervisor.release_lab(name).await }
            });
            // The bound is set only once the daemon has the connection.
            // The paused clock jumps to the next timer whenever every task
            // waits, also while a connect is being answered, so a bound set
            // earlier could pass before the release has sent anything.
            accepted.recv().await.expect("the release asks the daemon");
            let bound = super::RELEASE_DEADLINE * 2;
            let Ok(released) = tokio::time::timeout(bound, &mut release).await else {
                panic!(
                    "the release of a silent daemon had not returned after {}s",
                    bound.as_secs()
                );
            };
            let released = released.unwrap();
            assert!(
                began.elapsed() >= super::RELEASE_DEADLINE,
                "the daemon was killed {}s into its release, before the deadline",
                began.elapsed().as_secs()
            );
            // The release saw the daemon gone, or it says it sent the kill
            // and stopped waiting. A killed process ends, so that wait does.
            if let Err(why) = &released
                && why.contains("did not exit after SIGKILL")
            {
                let _ = reaper.await;
            }
            assert!(
                !process_running(pid),
                "the release returned ({released:?}) and daemon {pid} still runs"
            );
        });
    }

    const SILENT_ENSURE_HELPER: &str = "VMLAB_TEST_SILENT_ENSURE_ROOT";

    /// Review lab-lifecycle-2 F19: `lab.ensure` pinged a `running` entry's
    /// daemon with the registry locked, so one silent lab daemon stopped
    /// every request that reads the registry, for every lab.
    #[test]
    fn a_silent_daemon_does_not_hold_the_registry() {
        run_isolated_helper("silent_ensure_helper", SILENT_ENSURE_HELPER);
    }

    /// Isolated paths, paused clock: the same silent daemon, a `lab.ensure`
    /// for it under way, and a `status` request behind it.
    #[test]
    #[ignore = "subprocess helper for a_silent_daemon_does_not_hold_the_registry"]
    fn silent_ensure_helper() {
        use std::sync::Arc;

        use crate::proto::server::{Handler as _, Streamer};
        use crate::proto::{ErrorCode, SupRequest};

        let Some(root) = std::env::var_os(SILENT_ENSURE_HELPER) else {
            return;
        };
        let root = super::registry::canonical_root(std::path::Path::new(&root)).unwrap();
        paused_runtime().block_on(async {
            let name = "f19-ensure";
            std::fs::write(
                root.join("vmlab.wcl"),
                format!("import <vmlab.wcl>\nlab \"{name}\" {{ }}\n"),
            )
            .unwrap();
            crate::paths::ensure_dir(&crate::paths::state_dir()).unwrap();
            let mut accepted = silent_daemon(&crate::paths::lab_socket(name));
            let helper = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = helper.id().unwrap();
            let (supervisor, _events) = bare_supervisor();
            supervisor
                .registry
                .lock()
                .await
                .upsert(super::registry::LabEntry {
                    name: name.into(),
                    root: root.clone(),
                    pid,
                    started: process_start_time(pid),
                    state: super::registry::LabState::Running,
                })
                .unwrap();
            let handler = super::SupervisorHandler {
                sup: supervisor.clone(),
                tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
                started_by: super::StartedBy::Command,
            };

            let ensure = tokio::spawn({
                let (supervisor, root) = (supervisor.clone(), root.clone());
                async move { supervisor.ensure_lab(name, root).await }
            });
            // The daemon has the ping's connection: `lab.ensure` waits for
            // an answer that does not come.
            accepted.recv().await.expect("lab.ensure asks the daemon");

            // `status` needs the registry and nothing else, so it answers at
            // its first poll or it waits on the lock `lab.ensure` holds.
            let (stream, _chunks) = Streamer::test_channel();
            let mut status = std::pin::pin!(handler.handle(SupRequest::Status {}, &stream));
            let std::task::Poll::Ready(status) = futures::poll!(&mut status) else {
                panic!("`status` waits behind a lab.ensure for a silent daemon");
            };
            let labs = status.expect("status answers");
            assert_eq!(labs[0]["name"], name, "{labs}");

            // And the `lab.ensure` ends by its own deadline, with the daemon
            // left as it is.
            let refusal = ensure
                .await
                .unwrap()
                .expect_err("a daemon that does not answer is not handed out");
            assert_eq!(refusal.code, ErrorCode::Conflict, "{refusal}");
            assert!(refusal.message.contains("does not answer"), "{refusal}");
            assert!(refusal.message.contains(&pid.to_string()), "{refusal}");
            let log = crate::paths::state_dir().join(format!("labd-{name}.log"));
            assert!(!log.exists(), "lab.ensure spawned a second daemon");
            assert!(process_running(pid), "lab.ensure ended the silent daemon");
            drop(helper);
        });
    }

    const ADOPTED_SUCCESSOR_HELPER: &str = "VMLAB_TEST_ADOPTED_SUCCESSOR_ROOT";

    /// Review lab-lifecycle-2 F20: adoption judged a copy of each entry
    /// taken before its first ping. A `lab.ensure` served meanwhile replaced
    /// a dead daemon, and adoption then marked the successor's entry failed
    /// by name.
    #[test]
    fn adoption_does_not_fail_a_successor() {
        run_isolated_helper("adopted_successor_helper", ADOPTED_SUCCESSOR_HELPER);
    }

    /// Isolated paths: entries `a` and `b`, both `running`, `b` with a pid
    /// that is gone. While adoption pings `a`, `b` gets a successor: a live
    /// process under a new pid, with `b`'s socket served.
    #[test]
    #[ignore = "subprocess helper for adoption_does_not_fail_a_successor"]
    fn adopted_successor_helper() {
        use std::sync::Arc;

        use super::registry::{LabEntry, LabState};
        use crate::proto::server::{Handler, Server, Streamer};
        use crate::proto::{CommandError, LabRequest};

        /// The daemon of `a`. Before its first answer to `Ping` it does to
        /// the registry what a `lab.ensure` for `b` does once it has spawned
        /// `b`'s daemon.
        struct WhileAdopting {
            supervisor: Arc<super::Supervisor>,
            successor: std::sync::Mutex<Option<LabEntry>>,
        }

        #[async_trait::async_trait]
        impl Handler<LabRequest> for WhileAdopting {
            async fn handle(
                &self,
                req: LabRequest,
                _s: &Streamer,
            ) -> Result<serde_json::Value, CommandError> {
                let successor = match req {
                    LabRequest::Ping {} => self.successor.lock().unwrap().take(),
                    _ => None,
                };
                if let Some(successor) = successor {
                    let mut registry = self.supervisor.registry.lock().await;
                    registry.upsert(successor).unwrap();
                    registry.save().unwrap();
                }
                Ok(serde_json::Value::Null)
            }
        }

        struct Alive;

        #[async_trait::async_trait]
        impl Handler<LabRequest> for Alive {
            async fn handle(
                &self,
                _req: LabRequest,
                _s: &Streamer,
            ) -> Result<serde_json::Value, CommandError> {
                Ok(serde_json::Value::Null)
            }
        }

        let Some(root) = std::env::var_os(ADOPTED_SUCCESSOR_HELPER) else {
            return;
        };
        let root = super::registry::canonical_root(std::path::Path::new(&root)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let (a, b) = ("f20-a", "f20-b");
            crate::paths::ensure_dir(&crate::paths::state_dir()).unwrap();
            let mut exited = std::process::Command::new("true").spawn().unwrap();
            let gone_pid = exited.id();
            exited.wait().unwrap();
            let successor = tokio::process::Command::new("sleep")
                .arg("1000")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let successor_pid = successor.id().unwrap();
            let me = std::process::id();

            let (supervisor, events) = bare_supervisor();
            let mut seen = events.subscribe();
            {
                let mut registry = supervisor.registry.lock().await;
                registry
                    .upsert(LabEntry {
                        name: a.into(),
                        root: root.join(a),
                        pid: me,
                        started: process_start_time(me),
                        state: LabState::Running,
                    })
                    .unwrap();
                registry
                    .upsert(LabEntry {
                        name: b.into(),
                        root: root.join(b),
                        pid: gone_pid,
                        started: None,
                        state: LabState::Running,
                    })
                    .unwrap();
            }
            let _daemon_a = Server::<LabRequest>::bind(
                &crate::paths::lab_socket(a),
                Arc::new(WhileAdopting {
                    supervisor: supervisor.clone(),
                    successor: std::sync::Mutex::new(Some(LabEntry {
                        name: b.into(),
                        root: root.join(b),
                        pid: successor_pid,
                        started: process_start_time(successor_pid),
                        state: LabState::Running,
                    })),
                }),
            )
            .await
            .unwrap();
            let _daemon_b =
                Server::<LabRequest>::bind(&crate::paths::lab_socket(b), Arc::new(Alive))
                    .await
                    .unwrap();

            supervisor.adopt_existing_labs().await;

            let entry = supervisor.registry.lock().await.get(b).cloned();
            let entry = entry.expect("the successor's entry stays");
            let mut crashed = Vec::new();
            while let Ok(event) = seen.try_recv() {
                if event.event == "lab.daemon_crashed" {
                    crashed.push(event.lab);
                }
            }
            assert_eq!(entry.pid, successor_pid);
            assert_eq!(
                entry.state,
                LabState::Running,
                "adoption marked the successor of a dead daemon failed"
            );
            assert!(
                !crashed.iter().any(|lab| lab == b),
                "adoption announced a crash of the successor: {crashed:?}"
            );
            assert!(crashed.is_empty(), "{crashed:?}");
            let state_a = supervisor.registry.lock().await.get(a).map(|e| e.state);
            assert_eq!(state_a, Some(LabState::Running), "`a` is adopted");
            drop(successor);
        });
    }
}
