//! Lab runtime: owns the VM instances, network fabric, persisted state, and
//! the lifecycle verbs (PRD §7). Lives inside the lab daemon.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::client_ports::ClientPorts;
use super::container::{ContainerDirs, ContainerInstance};
use super::events::EventLog;
use super::forward_plan::{self, ForwardPlan, ForwardRule, InstalledForward};
use super::freeze_clone;
use super::machine::{AgentOrigin, Machine, SnapshotCaptureError};
use super::machine_build::{self, BuildContext, Built, MachineSet};
use super::mount_report::{MOUNT_REPORT_HOLD, MountReport, SettleOnDrop};
use super::network::LabNetwork;
use super::network::nic_segment_name;
use super::plan;
use super::pull_ledger::{
    Cancellation, PullBatch, PullEvent, PullJob, PullLedger, PullOutcome, PullProgress,
};
use super::share_plan;
use super::state::{LabState, SnapshotRecord};
use super::vm::{PowerState, VmDirs, VmInstance};
use super::workspace::syncer::Bracket;
use crate::config::LabFile;
use crate::profiles::ProfileSet;
use crate::status::{LabStatus, SegmentFrames, SegmentStatus};
use crate::sync::LockRecover;
use crate::template::TemplateStore;
use crate::template::store::Purpose;

mod reload;

/// One observer per machine for the lifetime of this up --wait, including
/// time spent waiting for other machines in the wave or provisioning.
#[derive(Default)]
struct UpRestarts {
    machines: std::sync::Mutex<HashMap<String, Arc<RestartProgress>>>,
    tasks: std::sync::Mutex<tokio::task::JoinSet<()>>,
}

struct RestartProgress {
    start: tokio::time::Instant,
    resets: tokio::sync::watch::Receiver<u64>,
    counts: std::sync::Mutex<RestartCounts>,
    output: crate::scripting::OutputSink,
}

struct RestartCounts {
    // None while this machine's script may be rebooting it through exec.
    last: Option<u64>,
    reported: u64,
}

struct ScriptResets(Arc<RestartProgress>);

impl Drop for ScriptResets {
    fn drop(&mut self) {
        let mut counts = self.0.counts.lock_recover();
        counts.last = Some(*self.0.resets.borrow());
    }
}

impl RestartProgress {
    fn report(&self, name: &str, counts: &mut RestartCounts) {
        let Some(last) = counts.last else {
            return;
        };
        let current = *self.resets.borrow();
        // A watch may coalesce several resets between polls.
        for _ in last..current {
            counts.reported += 1;
            (self.output)(format!(
                "{name}: guest restart #{} after {}s\n",
                counts.reported,
                self.start.elapsed().as_secs()
            ));
        }
        counts.last = Some(current);
    }

    fn drain(&self, name: &str) -> u64 {
        let mut counts = self.counts.lock_recover();
        self.report(name, &mut counts);
        counts.reported
    }
}

impl UpRestarts {
    // Drain events up to the script boundary under the same lock as the
    // watcher. On return, skip even resets the watcher has yet to process.
    fn script(&self, name: &str) -> Option<ScriptResets> {
        let progress = self.machines.lock_recover().get(name)?.clone();
        {
            let mut counts = progress.counts.lock_recover();
            progress.report(name, &mut counts);
            counts.last = None;
        }
        Some(ScriptResets(progress))
    }

    fn track(
        &self,
        name: String,
        start: tokio::time::Instant,
        mut resets: tokio::sync::watch::Receiver<u64>,
        baseline: u64,
        output: crate::scripting::OutputSink,
    ) {
        let progress = Arc::new(RestartProgress {
            start,
            resets: resets.clone(),
            counts: std::sync::Mutex::new(RestartCounts {
                last: Some(baseline),
                reported: 0,
            }),
            output,
        });
        self.machines
            .lock_recover()
            .insert(name.clone(), progress.clone());
        self.tasks.lock_recover().spawn(async move {
            progress.drain(&name);
            while resets.changed().await.is_ok() {
                progress.drain(&name);
            }
        });
    }

    // Drain a reset racing the last probe without restarting the wait.
    fn finish(&self, name: &str, result: Result<()>) -> Result<()> {
        let progress = self.machines.lock_recover().get(name).cloned();
        let count = progress.map_or(0, |p| p.drain(name));
        match result {
            Err(e) if count > 0 => Err(anyhow!("{e:#} (guest restarts: {count})")),
            other => other,
        }
    }
}

/// [`share_plan::BindProbe`] with the ports a test holds reported taken.
#[cfg(test)]
struct HeldOrBound(BTreeSet<u16>);

#[cfg(test)]
impl share_plan::PortProbe for HeldOrBound {
    fn is_free(&self, port: u16) -> bool {
        !self.0.contains(&port) && share_plan::BindProbe.is_free(port)
    }
}

struct RunningSmb {
    // Drop access before stopping the children.
    routes: HashMap<String, SmbRoute>,
    servers: crate::smb::LabSmb,
    volume_gateways: Vec<(String, std::net::Ipv4Addr)>,
    // Compare against the plan originally served, even after a child exits.
    exports: String,
    // SMB shares for machines missing from the servers retained on reload.
    deferred: BTreeMap<String, Vec<String>>,
}

struct SmbRoute {
    services: Arc<super::netservices::SegmentServices>,
    segment: String,
    gateway: std::net::Ipv4Addr,
    mac: Option<crate::config::model::MacAddr>,
    active: Option<(crate::net::rules::RuleId, u16)>,
}

impl SmbRoute {
    fn install(&mut self, port: u16) {
        use crate::config::model::{HostPort, RedirectRule};
        let Some(mac) = self.mac else {
            return;
        };
        let id = self.services.rules.lock_recover().add_redirect_from(
            mac,
            RedirectRule {
                from: HostPort {
                    ip: self.gateway,
                    port: Some(445),
                },
                to: HostPort {
                    ip: std::net::Ipv4Addr::LOCALHOST,
                    port: Some(port),
                },
                proto: Some(crate::config::model::L4Proto::Tcp),
                span: (0, 0),
            },
        );
        self.services.expose_host_service(mac, port);
        self.active = Some((id, port));
    }

    fn withdraw(&mut self) {
        if let Some((id, port)) = self.active.take() {
            self.services.rules.lock_recover().remove(id);
            self.services.withdraw_host_service(port);
        }
    }
}

impl Drop for SmbRoute {
    fn drop(&mut self) {
        self.withdraw();
    }
}

pub struct LabRuntime {
    pub name: String,
    pub root: PathBuf,
    pub lab_local: PathBuf,
    /// The lab file as this daemon last loaded it: at start, then at each
    /// reload (PRD §7.1). Read through [`Self::config`], a snapshot a caller
    /// keeps for as long as it needs one consistent declaration.
    config: std::sync::RwLock<Arc<LabFile>>,
    /// Every machine in the lab, and the declaration each was built from. A
    /// reload rebuilds, adds and drops entries; std lock — read for a
    /// lookup, never held across an await.
    machines: std::sync::RwLock<MachineSet>,
    /// What a reload builds a machine as, in a runtime whose machines are
    /// test doubles.
    #[cfg(test)]
    doubles: std::sync::Mutex<Option<reload::MachineDoubles>>,
    /// Localhost ports a test says another process holds, which
    /// [`Self::smb_port_probe`] reports taken.
    #[cfg(test)]
    smb_ports_held: std::sync::Mutex<BTreeSet<u16>>,
    /// Held for writing while a reload rebuilds machines, and for reading by
    /// every start across looking its machine up and starting it (PRD §7.1):
    /// a start never boots an instance a reload has just replaced.
    rebuild_gate: tokio::sync::RwLock<()>,
    /// What keeps a start from running behind a stop or a destroy: a `down`
    /// makes the starts before it stale, a destroy holds the machine until
    /// its disks are gone, and a lab that is going away takes no start.
    starts: super::start_gate::StartGate,
    /// Cancels every script when this lab daemon starts shutting down.
    pub(crate) script_shutdown: tokio_util::sync::CancellationToken,
    pub network: Mutex<LabNetwork>,
    pub state: Mutex<LabState>,
    /// Freeze and thaw replace disks and records together. Deletes take a
    /// shared guard before reading state and keep it through the record save.
    pub(super) freeze_delete: tokio::sync::RwLock<()>,
    pub events: Arc<EventLog>,
    /// SMB servers and their gateway access (PRD §7.5), when the lab serves shares.
    smb: Arc<Mutex<Option<RunningSmb>>>,
    /// Forwards installed for each machine — segment `forward {}` blocks
    /// and container `port {}` blocks alike — removed and re-installed when
    /// a restart brings a new lease, so a forward never points at a stale IP.
    /// Each records the port it bound, so an automatic one asks for the same
    /// port again on re-install, and `vmlab status` can say where it is.
    machine_forwards: Mutex<std::collections::HashMap<String, Vec<InstalledForward>>>,
    /// The forwards at the client that has started this lab. `None` for a lab of
    /// this host, whose forwards are ports here.
    pub(crate) client_ports: Option<Arc<ClientPorts>>,
    global_forward_watches:
        std::sync::Mutex<HashMap<(String, String), tokio::task::JoinHandle<()>>>,
    /// A failed stop can leave a running guest. Its listeners stay closed
    /// until another boot, including when a readiness callback was queued.
    stopped_forwards: std::sync::Mutex<BTreeSet<String>>,
    /// Kept for post-pull re-resolution (deferred templates fold their meta
    /// into the hardware resolution only once pulled).
    profiles: ProfileSet,
    /// Deferred template/image downloads: what is still to fetch and what is
    /// fetching right now (see [`pull_ledger`]). Std lock — the progress
    /// callback is sync, and nothing awaits while it is held.
    pulls: std::sync::Mutex<PullLedger>,
    /// Serialises pull runs (concurrent `up` + `pull` + `vm.start` must not
    /// double-download); the loser re-checks the ledger and no-ops.
    pull_lock: Mutex<()>,
    /// Runs per machine after boot but before any provision script — template
    /// builds install the vmlab-agent here, so it lands even when the last
    /// provision generalizes/shuts the guest down (Windows sysprep). Std
    /// lock: set once before `up`, cloned out, never held across await.
    pub pre_provision: std::sync::RwLock<Option<PreProvisionHook>>,
    /// Whether a provision step waits for its machine to report ready first.
    /// A template build turns this off: its provisions ARE the installer, so
    /// the agent whose handshake readiness means only exists once they have
    /// run — waiting first is a deadlock the machine cannot break. The build
    /// verifies the agent itself either way (`template::build`): blocking
    /// through `pre_provision` for a source that boots an installed OS,
    /// concurrently for one that installs from an ISO.
    pub provisions_wait_ready: std::sync::atomic::AtomicBool,
    /// Whether `up` and `vm start` may refresh a machine's out-of-date guest
    /// agent (§19.4). A template build turns this off: it installs and
    /// verifies the agent itself, and the artefact it seals must carry the
    /// agent the build staged, not one pushed over it mid-build.
    pub agent_updates: std::sync::atomic::AtomicBool,
    /// Whether a silent ISA-serial guest may get the host's fallback hello
    /// on COM1 (#678). A template build turns this off: Windows 9x Setup
    /// probes COM1 for a serial mouse and takes the hello for one, and the
    /// agent a build installs speaks first, so it needs none.
    pub fallback_hello: std::sync::atomic::AtomicBool,
    /// Machines whose readiness waits on an agent refresh (§19.4), and who
    /// runs it: the machine's own
    /// [`before_ready`](super::machine::LabServices::before_ready) when
    /// nothing in the `up` (or `vm start`) that booted it waits on its agent,
    /// else the `up` that does, with `before_ready` holding readiness until
    /// it is done. Claimed — removed — by whichever comes first, the
    /// machine's `before_ready` or the starter seeing the machine already
    /// ready (or, inline, finishing), so a refresh runs at most once per
    /// start. Only eligible machines are ever entered.
    deferred_refresh: std::sync::Mutex<HashMap<String, OwedRefresh>>,
    /// Machines whose template first boot (§6.1) is running now. `up`, `vm
    /// start`, `vm restart` and Jarrah's `start()`/`restart()` each run a
    /// pending one, so this is what keeps it to one run at a time: a second
    /// starter, or a first-boot script restarting its own guest, finds it
    /// claimed and leaves it to the run that holds it.
    first_boots: std::sync::Mutex<std::collections::HashSet<String>>,
    active_captures: std::sync::Mutex<BTreeSet<(String, String)>>,
    /// Each machine's share-mount task (§7.5), so a stop can end it. `up`
    /// keeps its handle only for its report hold; after that the task would
    /// otherwise retry against a guest that has gone until its window ends.
    /// Only ever aborted, never joined: a stop must not wait on it.
    mount_tasks: std::sync::Mutex<HashMap<String, tokio::task::AbortHandle>>,
    /// Host USB passthrough's lab-wide half (§5.2.1): where the host's
    /// devices are read from, the lock serialising attaches, and the
    /// unplug watch.
    pub(super) usb: super::usb::UsbHost,
    /// Where a refresh finds the agent asset this host ships for a machine —
    /// [`agent_repair::shipped_asset`](super::agent_repair::shipped_asset),
    /// replaced only by tests, which must not depend on this host's installed
    /// agent.
    pub(super) shipped_agent: std::sync::RwLock<ShippedAgent>,
    /// Host config loaded once at build (config-weave binary dir, …).
    pub host_cfg: crate::config::host::HostConfig,
    /// In-flight config-weave runs, one per machine (`up` and on-demand
    /// check/apply claim through the same registry).
    pub playbook_ops: crate::labd::playbook::PlaybookOps,
    /// The workspace syncers, one per `@dev` machine carrying a workspace
    /// (§19.6). Owned here rather than by the client that asked for the `up`:
    /// a developer's source tree must not stop syncing because a terminal
    /// closed.
    pub workspaces: crate::labd::workspace::WorkspaceSyncers,
    /// The machines an `up` is bringing up now, counted per `up`. That `up`
    /// starts their syncers itself, after provisioning (§19.6), so a start
    /// made inside it — a provision's `m.start()` — starts none.
    ups: std::sync::Mutex<HashMap<String, usize>>,
    /// What the daemon is doing now that must run to its end, as `status`
    /// reports it ([`LabStatus::working`]).
    work: std::sync::Mutex<WorkInFlight>,
    /// The console recordings this lab owns, one per machine (§11.1).
    pub recordings: super::record::Recordings,
    /// Worktree isolation (§21.4), decided once when the daemon starts:
    /// `Some` for the frozen main lab and every worktree lab built on it.
    pub isolation: Option<super::isolation::IsolationPlan>,
    /// Every machine as the freeze planner compares it against the main
    /// checkout's freeze (§21.2), kept so `status` can plan again and say
    /// whether this daemon's plan still holds.
    pub(super) freeze_declared: Vec<freeze_clone::Declared>,
    /// Which machines this daemon builds from the main checkout's freeze, as
    /// planned when it was built (§21.2): their MACs and image pins are the
    /// frozen ones already. A clone, once made, is marked built. Held across
    /// a clone, so two starts never clone at once. `None` outside a worktree
    /// lab of a frozen family.
    freeze: Mutex<Option<freeze_clone::FreezePlan>>,
    /// This runtime as its own `Arc`. [`crate::labd::machine::LabServices`] is
    /// a `&self` interface (it has to be, to be object-safe), and the work
    /// behind two of its methods spawns tasks that outlive the call.
    me: std::sync::Weak<LabRuntime>,
}

/// The workspace syncer's route to one machine (§19.6).
///
/// A fresh file session per pass, opened as the machine's **default login** —
/// the one named exception to vmlab's machinery running as the agent identity,
/// because the syncer's whole output is the developer's own source tree, and
/// files it wrote as `SYSTEM` or `root` would leave the developer owning none
/// of it. No flag and no Jarrah override reaches here: this is not a person
/// invoking a command, so the ladder starts and ends at the declaration.
struct WorkspaceSessions {
    machine: Arc<dyn Machine>,
}

impl WorkspaceSessions {
    /// Who the syncer is: the machine's **default login** (§19.2), the one
    /// named exception to vmlab's machinery running as the agent identity.
    fn logon(&self) -> Result<Option<vmlab_agent_proto::Logon>> {
        crate::labd::identity::resolve(
            self.machine.name(),
            &self.machine.logins(),
            self.machine.guest_os(),
            None,
            None,
        )
    }
}

#[async_trait::async_trait]
impl crate::labd::workspace::syncer::GuestSessions for WorkspaceSessions {
    async fn open(&self) -> Result<Box<dyn crate::labd::workspace::guest::GuestFs>> {
        let logon = self.logon()?;
        let agent = self.machine.agent().await?;
        Ok(Box::new(agent.open_fileops(logon).await?))
    }

    /// The one open that carries **no** logon (§19.5): a watcher observes and
    /// produces none of the developer's files, so it runs as the agent
    /// identity — which also makes its coverage a superset of what the login
    /// can traverse, rather than a subtree that silently stops reporting.
    async fn watch(
        &self,
        root: &str,
        prune: Vec<String>,
    ) -> Result<Box<dyn crate::labd::workspace::guest::GuestWatch>> {
        let agent = self.machine.agent().await?;
        Ok(Box::new(agent.open_watch(root.to_string(), prune).await?))
    }

    /// On a Linux-family guest the default root (`/src`) sits under a
    /// root-owned `/`, so the agent identity makes it and hands it to the
    /// login — and on macOS, whose agent is root too, wherever the workspace
    /// was put (BSD `chown` reads `user:` as the owner alone). A Windows login can create `C:\src` itself, and a machine with
    /// no login writes as the agent identity anyway.
    async fn claim_root(&self, root: &str) -> Result<()> {
        if self.machine.guest_os() == crate::labd::guest_os::GuestOs::Windows {
            return Ok(());
        }
        let Some(logon) = self.logon()? else {
            return Ok(());
        };
        let agent = self.machine.agent().await?;
        let argv = [
            "/bin/sh",
            "-c",
            r#"mkdir -p -- "$1" && chown -- "$2:" "$1""#,
            "sh",
            root,
            &logon.user,
        ]
        .map(str::to_string)
        .to_vec();
        let out = agent
            .exec(argv, Vec::new(), None, None, Duration::from_secs(60), None)
            .await?;
        if out.exit_code != 0 {
            anyhow::bail!(
                "creating {root} for {}: exited {}: {}",
                logon.user,
                out.exit_code,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl crate::labd::workspace::windows::GuestRun for WorkspaceSessions {
    /// The Windows preconditions' one command, as the same login the syncer
    /// writes as — because it is that login's `--global` git config a
    /// guest-side checkout will read.
    async fn run(&self, argv: Vec<String>) -> Result<crate::labd::workspace::windows::Ran> {
        let logon = self.logon()?;
        let agent = self.machine.agent().await?;
        let out = agent
            .exec(argv, Vec::new(), None, None, Duration::from_secs(60), logon)
            .await?;
        Ok(crate::labd::workspace::windows::Ran {
            exit_code: out.exit_code,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// See [`LabRuntime::pre_provision`].
pub type PreProvisionHook = Arc<
    dyn Fn(
            Arc<dyn Machine>,
            crate::scripting::OutputSink,
        ) -> futures::future::BoxFuture<'static, Result<()>>
        + Send
        + Sync,
>;

/// Where a refresh finds the agent asset to push — see
/// [`LabRuntime::shipped_agent`].
pub(super) type ShippedAgent =
    Arc<dyn Fn(&dyn Machine) -> Result<crate::agent_asset::AgentAsset> + Send + Sync>;

/// Where a deferred refresh's words go: nobody is reading the `up` or
/// `vm start` that owed it any more.
fn daemon_log(machine: &str) -> crate::scripting::OutputSink {
    let name = machine.to_string();
    Arc::new(move |line: String| {
        tracing::info!(machine = %name, "{}", line.trim_end());
    })
}

/// How long a restore waits for the restored guest's agent before giving up
/// on setting its clock (§7.3). The guest was running when it was captured,
/// so its agent answers within seconds of the load.
const CLOCK_AGENT_WAIT: Duration = Duration::from_secs(60);
/// How long the agent has to answer `set_time`.
pub(super) const CLOCK_SET_WAIT: Duration = Duration::from_secs(10);

/// One machine's restore after its rewind ([`LabRuntime::rewind`]), before
/// [`LabRuntime::finish_restore`].
struct Rewound {
    m: Arc<dyn Machine>,
    name: String,
    snap: String,
    record: SnapshotRecord,
    /// The guest is loaded and paused, and its workspace syncer is off.
    paused: bool,
    /// The syncer taken off a paused guest's workspace, if one ran.
    bracket: Option<Bracket>,
}

/// What an online restore did with the guest clock (§7.3).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ClockAfterRestore {
    /// Set to the host's time.
    Set,
    /// Left at capture time: the machine declares `clock = "snapshot"`.
    Kept,
    /// Left alone: the machine declares a fixed clock.
    Fixed,
    /// Should have been set and was not, for this reason.
    NotSet(String),
}

impl ClockAfterRestore {
    /// The `clock` field of the `snapshot.restored` event.
    fn as_str(&self) -> &'static str {
        match self {
            Self::Set => "set",
            Self::Kept => "kept",
            Self::Fixed => "fixed",
            Self::NotSet(_) => "not_set",
        }
    }
}

/// What `up`'s join loop heard back: a machine finished starting, or a
/// machine's provisioning finished (§7.2).
enum Joined {
    Started(Result<String>),
    Provisioned(Result<()>),
}

/// A joined task's own result, a panic or abort folded into the error.
fn flatten_join<T>(joined: std::result::Result<Result<T>, tokio::task::JoinError>) -> Result<T> {
    joined.unwrap_or_else(|e| Err(anyhow!("join: {e}")))
}

/// `fut`, abandoned with [`super::provisioning::ProvisionCancelled`] the
/// moment `cancel` fires.
async fn until_cancelled<F: std::future::Future>(
    cancel: &tokio_util::sync::CancellationToken,
    fut: F,
) -> Result<F::Output> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(anyhow::Error::new(super::provisioning::ProvisionCancelled)),
        out = fut => Ok(out),
    }
}

/// Fail `up` with `first` (§7.2): abort the machines still starting, cancel
/// every step still running and wait for each to stop, then report the first
/// real failure — never a cancellation it caused. A start that is under way
/// is abandoned and not dropped: it runs to its end and stops its machine
/// again, under the machine's start lock
/// ([`finish_start`](super::machine::finish_start)).
async fn abandon_up<T: 'static>(
    first: anyhow::Error,
    mut starting: tokio::task::JoinSet<Result<T>>,
    mut provisioning: tokio::task::JoinSet<Result<()>>,
    cancel: &tokio_util::sync::CancellationToken,
) -> anyhow::Error {
    cancel.cancel();
    starting.abort_all();
    while starting.join_next().await.is_some() {}
    let mut held = first;
    while let Some(joined) = provisioning.join_next().await {
        if let Err(e) = flatten_join(joined) {
            held = super::provisioning::first_failure(held, e);
        }
    }
    held
}

/// One machine's share-mount task and its report for a waiting caller.
pub(super) struct ShareMounts {
    machine: String,
    report: Arc<MountReport>,
    task: tokio::task::JoinHandle<()>,
}

/// Wait up to `hold` for every mount task to finish, then say what did not
/// mount (§7.5). A task still running at the deadline keeps running; what it
/// has not settled yet is said as still being tried. A machine whose report
/// a provision or playbook already waited for and printed is not repeated.
///
/// A machine with a share mounting without a fault when the hold runs out
/// ([`MountReport::mounting_without_fault`]: Windows' SMB client still
/// starting, or a step in flight that has not failed) is waited for until
/// its mount task ends, whatever its steps meet after that: each step's
/// retry window bounds the wait, and at its end every share is mounted or
/// named with its reason, never left unmounted with no word (#2300).
async fn report_share_mounts(
    mounts: Vec<ShareMounts>,
    hold: Duration,
    output: &crate::scripting::OutputSink,
) {
    let deadline = tokio::time::Instant::now() + hold;
    for mut m in mounts {
        if !m.report.take_report() {
            continue;
        }
        let mut finished = tokio::time::timeout_at(deadline, &mut m.task).await.is_ok();
        if !finished && m.report.mounting_without_fault() {
            output(format!(
                "\"{}\": waiting for its shares to mount; a Windows guest's SMB client can \
                 take minutes to start after its first boot\n",
                m.machine
            ));
            // An abort (the machine stopped) ends the wait as well.
            let _ = (&mut m.task).await;
            finished = true;
            if m.report.lines(&m.machine, true).is_empty() {
                output(format!("\"{}\": shares mounted\n", m.machine));
            }
        }
        for line in m.report.lines(&m.machine, finished) {
            output(line);
        }
    }
}

/// The error a cancelled download fails with. A distinct type so the pull
/// paths can tell a cancellation from a transport failure and report the
/// right [`PullOutcome`].
#[derive(Debug)]
struct PullCancelled;

impl std::fmt::Display for PullCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("download cancelled")
    }
}

impl std::error::Error for PullCancelled {}

/// Every machine of the lab file as the freeze planner compares it against
/// the main checkout's freeze (§21.2): what its disk is made from, where it
/// keeps its disks, and which disks and named volumes it uses.
fn freeze_declared(
    config: &LabFile,
    lab: &str,
    lab_local: &std::path::Path,
) -> Vec<freeze_clone::Declared> {
    let vms = config.lab.vms.iter().map(|vm| freeze_clone::Declared {
        name: vm.name.clone(),
        kind: freeze_clone::Kind::Vm,
        source: crate::labd::vm::clone_source(vm),
        local: VmDirs::new(lab, &vm.name, lab_local).local,
        disks: std::iter::once("disk0.qcow2".to_string())
            .chain(
                vm.extra_disks
                    .iter()
                    .map(|d| format!("disk-{}.qcow2", d.name)),
            )
            .collect(),
        volumes: Vec::new(),
    });
    let containers = config
        .lab
        .containers
        .iter()
        .map(|c| freeze_clone::Declared {
            name: c.name.clone(),
            kind: freeze_clone::Kind::Container,
            source: c.image.reference.clone(),
            local: ContainerDirs::new(&config.root, lab, &c.name).local,
            disks: vec!["scratch.qcow2".to_string()],
            volumes: c
                .volumes
                .iter()
                .filter_map(|v| match &v.source {
                    crate::config::model::VolumeSource::Named(n) => Some(n.clone()),
                    crate::config::model::VolumeSource::Host(_) => None,
                })
                .collect(),
        });
    vms.chain(containers).collect()
}

/// `path` with its longest existing ancestor canonicalised and the missing
/// rest appended as written: where a directory that is away now will resolve
/// once it is back.
fn resolved_as_far_as_it_exists(path: &std::path::Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut held = path;
    loop {
        if let Ok(root) = held.canonicalize() {
            return missing.iter().rev().fold(root, |at, name| at.join(name));
        }
        match (held.parent(), held.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                held = parent;
            }
            // `..` or a root that does not resolve: nothing better to say.
            _ => return path.to_path_buf(),
        }
    }
}

fn missing_snapshot(machine: &str, snap: &str) -> crate::proto::CommandError {
    crate::proto::CommandError::not_found(format!("no snapshot {snap:?} on {machine}"))
}

impl LabRuntime {
    pub(super) fn check_host_inputs(&self) -> Result<()> {
        self.host_cfg.current()?;
        if self.profiles != ProfileSet::load_default()? {
            anyhow::bail!("guest profiles changed. Run `vmlab down`, then `vmlab up`");
        }
        Ok(())
    }

    pub async fn build(
        config: LabFile,
        events: Arc<EventLog>,
        profiles: &ProfileSet,
    ) -> Result<Arc<LabRuntime>> {
        let host = crate::config::host::HostConfig::load_default()?;
        Self::build_with_host(config, events, profiles, host).await
    }

    pub(super) async fn build_with_host(
        config: LabFile,
        events: Arc<EventLog>,
        profiles: &ProfileSet,
        host_cfg: crate::config::host::HostConfig,
    ) -> Result<Arc<LabRuntime>> {
        let name = config.lab.name.clone();
        let root = config.root.clone();
        let lab_local = crate::paths::lab_local_dir(&root);
        std::fs::create_dir_all(&lab_local)?;

        let mut state = LabState::load(&lab_local)?;
        // Before any machine is built: a machine cloned from the main
        // checkout's freeze carries the frozen MACs and image pin (§21.2).
        let freeze_declared = freeze_declared(&config, &name, &lab_local);
        let freeze = freeze_clone::plan(
            &freeze_declared,
            &freeze_clone::observe(&root, &lab_local, &freeze_declared)?,
        );
        let store = TemplateStore::open(&host_cfg)?;
        let mut network = LabNetwork::build(&config.lab, host_cfg.subnet_pool)?;
        // Before any gateway is wired: isolation changes what each NAT
        // engine admits and which global segments the lab joins (§21.4).
        let isolation = super::isolation::decide(&root, &config.lab)?;
        if let Some(plan) = &isolation {
            network.isolate(plan);
        }
        let mut pending: BTreeMap<String, PullJob> = BTreeMap::new();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let config = Arc::new(config);
        let mtus = network.mtus();
        let mut set = MachineSet::default();
        {
            let cx = BuildContext {
                lab: &name,
                root: &root,
                lab_local: &lab_local,
                template_build: events.is_build(),
                profiles,
                store: &store,
                home: home.as_deref(),
                mtus: &mtus,
                freeze: freeze.as_ref(),
                host: &host_cfg,
            };
            for vm_cfg in &config.lab.vms {
                let (vm, pull) = machine_build::build_vm(&cx, vm_cfg, &mut state).await?;
                if let Some(job) = pull {
                    pending.insert(vm_cfg.name.clone(), job);
                }
                set.insert(Built::Vm(vm), config.clone());
            }
            for c_cfg in &config.lab.containers {
                let (container, pull) = machine_build::build_container(&cx, c_cfg, &mut state)?;
                if let Some(job) = pull {
                    pending.insert(c_cfg.name.clone(), job);
                }
                set.insert(Built::Container(container), config.clone());
            }
        }
        state.save(&lab_local)?;

        for (owner, nics) in config
            .lab
            .vms
            .iter()
            .map(|v| (&v.name, &v.nics))
            .chain(config.lab.containers.iter().map(|c| (&c.name, &c.nics)))
        {
            for nic in nics {
                let seg_name = nic_segment_name(nic);
                if network.segment_mut(seg_name).is_none() {
                    bail!("\"{owner}\": nic references unknown segment {seg_name}");
                }
            }
        }

        // Phase 2: gateways with DHCP (reservations from persisted MACs),
        // DNS (auto-registration + statics + sinkholes) per segment. The MAC
        // map spans VMs and containers (one name namespace), so container
        // static IPs and lease-DNS registrations work identically.
        let mut macs_by_vm: std::collections::HashMap<String, Vec<crate::config::model::MacAddr>> =
            state
                .machines
                .iter()
                .map(|(n, m)| (n.clone(), m.macs.clone()))
                .collect();
        // A machine still to be cloned from the freeze reserves the MACs it
        // was built with, not whatever its record here says.
        for m in set.all() {
            if freeze.as_ref().and_then(|f| f.record(m.name())).is_some() {
                macs_by_vm.insert(m.name().to_string(), m.macs().to_vec());
            }
        }
        network.wire_gateways(&config.lab, &macs_by_vm, &host_cfg);

        let client_ports = ClientPorts::of(&root, &name);
        Ok(Arc::new_cyclic(|me| LabRuntime {
            me: me.clone(),
            name,
            root,
            lab_local,
            config: std::sync::RwLock::new(config),
            machines: std::sync::RwLock::new(set),
            #[cfg(test)]
            doubles: std::sync::Mutex::new(None),
            #[cfg(test)]
            smb_ports_held: Default::default(),
            rebuild_gate: tokio::sync::RwLock::new(()),
            starts: Default::default(),
            script_shutdown: Default::default(),
            network: Mutex::new(network),
            state: Mutex::new(state),
            events,
            smb: Arc::new(Mutex::new(None)),
            machine_forwards: Mutex::new(std::collections::HashMap::new()),
            client_ports,
            global_forward_watches: Default::default(),
            stopped_forwards: Default::default(),
            profiles: profiles.clone(),
            pulls: std::sync::Mutex::new(PullLedger::new(pending)),
            pull_lock: Mutex::new(()),
            pre_provision: std::sync::RwLock::new(None),
            provisions_wait_ready: std::sync::atomic::AtomicBool::new(true),
            agent_updates: std::sync::atomic::AtomicBool::new(true),
            fallback_hello: std::sync::atomic::AtomicBool::new(true),
            deferred_refresh: std::sync::Mutex::new(HashMap::new()),
            first_boots: std::sync::Mutex::default(),
            active_captures: std::sync::Mutex::default(),
            freeze_delete: tokio::sync::RwLock::new(()),
            mount_tasks: std::sync::Mutex::default(),
            shipped_agent: std::sync::RwLock::new(Arc::new(super::agent_repair::shipped_asset)),
            host_cfg,
            playbook_ops: crate::labd::playbook::PlaybookOps::default(),
            workspaces: crate::labd::workspace::WorkspaceSyncers::default(),
            ups: std::sync::Mutex::default(),
            work: std::sync::Mutex::default(),
            recordings: super::record::Recordings::default(),
            usb: super::usb::UsbHost::default(),
            isolation,
            freeze_declared,
            freeze: Mutex::new(freeze),
        }))
    }

    /// A runtime whose machines are supplied rather than built from the lab
    /// config — the seam that lets orchestration (waves, readiness gating,
    /// teardown) be driven against doubles, with no hypervisor, template or
    /// network in sight (ADR-0002).
    #[cfg(test)]
    pub(super) fn with_machines(
        config: LabFile,
        machines: Vec<Arc<dyn Machine>>,
    ) -> Result<Arc<LabRuntime>> {
        Self::with_machines_on(config, machines, super::usb::UsbHost::default())
    }

    /// [`Self::with_machines`] reading host USB devices from `usb` — a fake
    /// sysfs tree.
    #[cfg(test)]
    pub(super) fn with_machines_on(
        config: LabFile,
        machines: Vec<Arc<dyn Machine>>,
        usb: super::usb::UsbHost,
    ) -> Result<Arc<LabRuntime>> {
        let name = config.lab.name.clone();
        let root = config.root.clone();
        let lab_local = crate::paths::lab_local_dir(&root);
        std::fs::create_dir_all(&lab_local)?;
        let host_cfg = crate::config::host::HostConfig::default();
        let mut network = LabNetwork::build(&config.lab, host_cfg.subnet_pool)?;
        let isolation = super::isolation::decide(&root, &config.lab)?;
        if let Some(plan) = &isolation {
            network.isolate(plan);
        }
        let (tx, _rx) = tokio::sync::broadcast::channel(64);
        let events = Arc::new(super::events::EventLog::new(&name, tx)?);
        let profiles = ProfileSet::shipped()?;
        let declared = freeze_declared(&config, &name, &lab_local);
        let config = Arc::new(config);
        let mut set = MachineSet::default();
        for m in machines {
            set.insert(Built::Double(m), config.clone());
        }
        let client_ports = ClientPorts::of(&root, &name);
        Ok(Arc::new_cyclic(|me| LabRuntime {
            me: me.clone(),
            name,
            root,
            lab_local: lab_local.clone(),
            config: std::sync::RwLock::new(config),
            machines: std::sync::RwLock::new(set),
            doubles: std::sync::Mutex::new(None),
            smb_ports_held: Default::default(),
            rebuild_gate: tokio::sync::RwLock::new(()),
            starts: Default::default(),
            script_shutdown: Default::default(),
            network: Mutex::new(network),
            state: Mutex::new(LabState::load(&lab_local).unwrap_or_default()),
            events,
            smb: Arc::new(Mutex::new(None)),
            machine_forwards: Mutex::new(std::collections::HashMap::new()),
            client_ports,
            global_forward_watches: Default::default(),
            stopped_forwards: Default::default(),
            profiles,
            pulls: std::sync::Mutex::new(PullLedger::new(BTreeMap::new())),
            pull_lock: Mutex::new(()),
            pre_provision: std::sync::RwLock::new(None),
            provisions_wait_ready: std::sync::atomic::AtomicBool::new(true),
            // Off: the real asset lookup reads this host's installed agent,
            // which a test must not depend on. The tests of the refresh turn
            // it on and supply their own asset.
            agent_updates: std::sync::atomic::AtomicBool::new(false),
            fallback_hello: std::sync::atomic::AtomicBool::new(true),
            deferred_refresh: std::sync::Mutex::new(HashMap::new()),
            first_boots: std::sync::Mutex::default(),
            active_captures: std::sync::Mutex::default(),
            freeze_delete: tokio::sync::RwLock::new(()),
            mount_tasks: std::sync::Mutex::default(),
            shipped_agent: std::sync::RwLock::new(Arc::new(super::agent_repair::shipped_asset)),
            host_cfg,
            playbook_ops: crate::labd::playbook::PlaybookOps::default(),
            workspaces: crate::labd::workspace::WorkspaceSyncers::default(),
            ups: std::sync::Mutex::default(),
            work: std::sync::Mutex::default(),
            recordings: super::record::Recordings::default(),
            usb,
            isolation,
            freeze_declared: declared,
            freeze: Mutex::new(None),
        }))
    }

    /// Download every pending registry template / container image among
    /// `targets` (empty = the whole lab), emitting the same
    /// `template.pull.{start,progress,done,error}` / `container.pull.*`
    /// events the supervisor pre-pull used to stream, so the web UI's
    /// download panel works unchanged (issue #1). Called from `up`, from the
    /// individual start paths, and from the `pull` command — a no-op once
    /// everything is cached, so a fully-cached lab stays offline.
    ///
    /// Serialised by `pull_lock`; the work list is re-read from the ledger
    /// under the lock so a concurrent caller that lost the race finds nothing
    /// left to do. A failed download emits `.error` and fails the caller; the
    /// ledger keeps the job pending for retry.
    pub async fn ensure_pulled(
        self: &Arc<Self>,
        targets: &[String],
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        // Not a download: a store template the store lacked at build time
        // may be there now (#2712).
        self.bind_store_templates(targets)?;
        self.rebind_refused_templates(targets)?;
        // Cheap common case: nothing pending anywhere.
        if self.pulls.lock_recover().nothing_pending() {
            return Ok(());
        }
        let _guard = self.pull_lock.lock().await;
        let batches = self.pulls.lock_recover().batches(targets);
        for batch in batches {
            match &batch.job {
                PullJob::Template { .. } => self.pull_template(&batch, output).await?,
                PullJob::Image { .. } => self.pull_image(&batch, output).await?,
            }
        }
        Ok(())
    }

    /// Abort the download `machine` is waiting on; false when it isn't
    /// downloading (queued but not started, already finished, or never
    /// declared). The ledger keeps the job pending, so a later `up`/`pull`
    /// retries from scratch — chunks already fetched live in the pull's own
    /// work dir under the store's `.oci-pull`, which goes with the pull.
    ///
    /// Cancelling only interrupts the download, and takes down every machine
    /// sharing it. The final assemble+install runs on a blocking thread that
    /// cannot be interrupted and that holds the work dir until it ends, so a
    /// cancel that lands during install still leaves a fully verified
    /// template behind.
    pub fn cancel_pull(&self, machine: &str) -> bool {
        let ledger = self.pulls.lock_recover();
        match ledger.cancel(machine) {
            Cancellation::Active { handle, .. } => {
                handle.abort();
                true
            }
            Cancellation::Pending | Cancellation::Unknown => false,
        }
    }

    fn emit_pulls(&self, events: Vec<PullEvent>) {
        for e in events {
            self.events.emit(&e.name, e.payload);
        }
    }

    /// Keep the ledger's progress snapshot current (`status` resyncs the web
    /// UI from it) and stream the progress event.
    fn note_pull_progress(&self, batch: &PullBatch, progress: PullProgress) {
        let events = self.pulls.lock_recover().progress(batch, progress);
        self.emit_pulls(events);
    }

    /// Retire a batch in the ledger and emit whatever it says about it.
    fn finish_pull(&self, batch: &PullBatch, outcome: PullOutcome) {
        let events = self.pulls.lock_recover().finish(batch, outcome);
        self.emit_pulls(events);
    }

    /// Register `task` as `batch`'s download, announce it, and await it. An
    /// abort from [`Self::cancel_pull`] surfaces as [`PullCancelled`], so
    /// whatever needed the download fails with a reason the caller can show.
    async fn join_pull<T>(
        self: &Arc<Self>,
        batch: &PullBatch,
        task: tokio::task::JoinHandle<Result<T>>,
    ) -> Result<T> {
        let started = self.pulls.lock_recover().begin(batch, task.abort_handle());
        self.emit_pulls(started);
        match task.await {
            Ok(result) => result,
            Err(e) if e.is_cancelled() => Err(anyhow::Error::new(PullCancelled)),
            Err(e) => bail!("{} download task: {e}", batch.job.kind()),
        }
    }

    /// How a download's error maps onto the ledger: a cancellation already
    /// knows what it is, anything else is a transport failure to report.
    fn pull_outcome(e: &anyhow::Error) -> PullOutcome {
        if e.is::<PullCancelled>() {
            PullOutcome::Cancelled
        } else {
            PullOutcome::Failed(format!("{e:#}"))
        }
    }

    /// Pull one registry template, then bind the resolved parts (hardware
    /// re-resolution with the template meta, backing disk, first-boot script)
    /// into every VM instance waiting on it.
    async fn pull_template(
        self: &Arc<Self>,
        batch: &PullBatch,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        let store = TemplateStore::open(&self.host_cfg)?;
        let reference = batch.job.reference().to_string();
        let arch = batch.job.arch().to_string();
        if let Some(out) = output {
            out(format!("pull: {reference} ({arch})\n"));
        }
        // The batch is keyed by the bare reference; it fetches every variant
        // its machines name between them (§6.6).
        let mut want = crate::oci::client::VariantWant::default();
        for vm_name in &batch.machines {
            if let Some(vm_cfg) = self.config().lab.vms.iter().find(|v| &v.name == vm_name) {
                want.add(vm_cfg.template.variant());
            }
        }
        // The download runs as its own task so `cancel_pull` can abort it.
        let me = Arc::clone(self);
        let owned = batch.clone();
        let ref_s = reference.clone();
        let arch_s = arch.clone();
        let task = tokio::spawn(async move {
            let mut progress = |p: crate::oci::PullProgress| {
                me.note_pull_progress(
                    &owned,
                    PullProgress {
                        unit: p.chunk,
                        units: p.chunks,
                        bytes_done: p.bytes_done,
                        bytes_total: p.bytes_total,
                    },
                );
            };
            // A pull that brings a rebuilt variant asks every registered lab
            // whether a clone is backed by the overlay it would replace.
            crate::oci::ensure_registry_template(
                &ref_s,
                &arch_s,
                &store,
                &want,
                &me.host_cfg,
                crate::supervisor::store::in_use_check(),
                &mut progress,
            )
            .await
        });
        match self.join_pull(batch, task).await {
            Ok(resolved) => match self.bind_template(batch, &resolved) {
                Ok(()) => {
                    self.finish_pull(batch, PullOutcome::Done);
                    if let Some(out) = output {
                        out(format!("pull: {reference} done\n"));
                    }
                    Ok(())
                }
                Err(e) => {
                    self.finish_pull(batch, Self::pull_outcome(&e));
                    Err(e)
                }
            },
            Err(e) => {
                self.finish_pull(batch, Self::pull_outcome(&e));
                Err(e.context(format!(
                    "pulling template for vm(s) {}",
                    batch.machines.join(", ")
                )))
            }
        }
    }

    /// Bind a freshly pulled template into each VM waiting on it: the
    /// hardware re-resolves against the template meta the pull just made
    /// available.
    ///
    /// The pull fetched a version; each machine selects its own variant of it
    /// (§6.6), since the batch is keyed by the bare registry reference.
    fn bind_template(
        &self,
        batch: &PullBatch,
        version: &crate::template::store::TemplateVersion,
    ) -> Result<()> {
        for vm_name in &batch.machines {
            // Against the declaration the waiting instance was built from,
            // which a reload may have left behind the lab's (§7.1); a machine
            // a reload dropped has nothing waiting.
            let Some(from) = self
                .machines
                .read()
                .expect("machine set lock")
                .built_from(vm_name)
            else {
                continue;
            };
            let Some(vm_cfg) = from.lab.vms.iter().find(|v| &v.name == vm_name) else {
                continue;
            };
            let resolved = version
                .select(vm_cfg.template.variant(), Purpose::Lab)
                .with_context(|| format!("vm \"{vm_name}\""))?;
            // kind-aware: binding a downloaded template needs the concrete
            // type that holds one. Not a decision — this path only ever runs
            // for a machine whose artefact is a template.
            self.vm(vm_name)?
                .set_template(self.template_parts(vm_cfg, &resolved)?);
        }
        Ok(())
    }

    /// Bind its store template into each VM among `targets` (empty: every
    /// VM) that was built while the store held none of it (#2712), or
    /// refuse naming the template when the store still holds none.
    fn bind_store_templates(&self, targets: &[String]) -> Result<()> {
        let vms = self.machines.read().expect("machine set lock").vms();
        let store = TemplateStore::open(&self.host_cfg)?;
        for (name, vm) in vms {
            if !targets.is_empty() && !targets.contains(&name) {
                continue;
            }
            // A store template's VM is bound when its backing disk is set.
            if vm.template().backing.is_some() {
                continue;
            }
            let Some(from) = self
                .machines
                .read()
                .expect("machine set lock")
                .built_from(&name)
            else {
                continue;
            };
            let Some(vm_cfg) = from.lab.vms.iter().find(|v| v.name == name) else {
                continue;
            };
            if !matches!(
                vm_cfg.template,
                crate::config::model::TemplateRef::Store { .. }
            ) {
                continue;
            }
            if machine_build::store_template_absent(vm_cfg, &store) {
                return Err(machine_build::missing_store_template(vm_cfg));
            }
            let resolved = machine_build::local_template(vm_cfg, &store)
                .with_context(|| format!("vm \"{name}\""))?
                .context("a store template resolves to a disk")?;
            vm.set_template(self.template_parts(vm_cfg, &resolved)?);
            tracing::info!("{name}: bound template {} from the store", vm_cfg.template);
        }
        Ok(())
    }

    /// Bind its template again into each VM among `targets` (empty: every VM)
    /// whose first-boot script the account did not agree to (T4 of
    /// `docs/plans/machine-install/DESIGN.md`). The template can be another
    /// one since this lab read it, and the script of now is what counts.
    fn rebind_refused_templates(&self, targets: &[String]) -> Result<()> {
        let vms = self.machines.read().expect("machine set lock").vms();
        let refused = vms.into_iter().filter(|(name, vm)| {
            (targets.is_empty() || targets.contains(name)) && vm.check_pending_first_boot().is_err()
        });
        for (name, vm) in refused {
            let from = self
                .machines
                .read()
                .expect("machine set lock")
                .built_from(&name);
            let vm_cfg = from
                .as_ref()
                .and_then(|from| from.lab.vms.iter().find(|v| v.name == name));
            let Some(vm_cfg) = vm_cfg else { continue };
            let store = TemplateStore::open(&self.host_cfg)?;
            if let Some(resolved) = machine_build::local_template(vm_cfg, &store)
                .with_context(|| format!("vm \"{name}\""))?
            {
                vm.set_template(self.template_parts(vm_cfg, &resolved)?);
            }
        }
        Ok(())
    }

    /// A VM's template-derived parts from the template it now resolves to.
    fn template_parts(
        &self,
        vm_cfg: &crate::config::model::Vm,
        resolved: &crate::template::store::ResolvedTemplate,
    ) -> Result<super::vm::TemplateParts> {
        Ok(super::vm::TemplateParts {
            resolved: crate::qemu::resolve_vm(vm_cfg, Some(&resolved.meta), &self.profiles)?,
            backing: Some(resolved.disk_path.clone()),
            disk_size: None,
            first_boot: resolved.meta.first_boot(),
            agent_version: resolved.meta.agent_version.clone(),
            logins: resolved.meta.logins.clone(),
            variant: resolved.variant.clone(),
            template_vars: crate::template::store::template_vars(&resolved.dir, &resolved.meta),
            template_m1n1: crate::template::store::template_m1n1(&resolved.dir, &resolved.meta),
            template_macos: crate::template::store::template_macos(&resolved.dir, &resolved.meta),
            template_boot_logo: crate::template::store::template_boot_logo(&resolved.dir),
        })
    }

    /// Pull one container image, pin its digest into the lab state, and bind
    /// it (re-merging the cinit spec) into every container waiting on it.
    async fn pull_image(
        self: &Arc<Self>,
        batch: &PullBatch,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        let cache = crate::oci::image::ImageCache::new(crate::paths::oci_cache_dir());
        let reference = batch.job.reference().to_string();
        let arch = batch.job.arch().to_string();
        if let Some(out) = output {
            out(format!("pull: {reference}\n"));
        }
        // As in `pull_template`: a task of its own, so it can be cancelled.
        let me = Arc::clone(self);
        let owned = batch.clone();
        let ref_s = reference.clone();
        let arch_s = arch.clone();
        let task = tokio::spawn(async move {
            let mut progress = |p: crate::oci::image::ImagePullProgress| {
                me.note_pull_progress(
                    &owned,
                    PullProgress {
                        unit: p.layer,
                        units: p.layers,
                        bytes_done: p.bytes_done,
                        bytes_total: p.bytes_total,
                    },
                );
            };
            crate::oci::image::ensure_container_image(&ref_s, &arch_s, &cache, &mut progress).await
        });
        match self.join_pull(batch, task).await {
            Ok(image) => match self.bind_image(batch, image).await {
                Ok(()) => {
                    self.finish_pull(batch, PullOutcome::Done);
                    if let Some(out) = output {
                        out(format!("pull: {reference} done\n"));
                    }
                    Ok(())
                }
                Err(e) => {
                    self.finish_pull(batch, Self::pull_outcome(&e));
                    Err(e)
                }
            },
            Err(e) => {
                self.finish_pull(batch, Self::pull_outcome(&e));
                Err(e.context(format!(
                    "pulling image for container(s) {}",
                    batch.machines.join(", ")
                )))
            }
        }
    }

    /// Pin a freshly pulled image's digest into the lab state and bind it
    /// into each container waiting on it.
    async fn bind_image(
        &self,
        batch: &PullBatch,
        image: crate::oci::image::PulledImage,
    ) -> Result<()> {
        for name in &batch.machines {
            // kind-aware: as in `bind_template` — binding a downloaded image
            // needs the concrete type that holds one; one a reload dropped
            // has nothing waiting.
            let Ok(container) = self.container(name) else {
                continue;
            };
            {
                let mut state = self.state.lock().await;
                let c_state = state.machine_mut(name);
                c_state.image_digest = Some(image.manifest_digest.clone());
                c_state.image_ref = Some(container.cfg.image.reference.clone());
                state.save(&self.lab_local)?;
            }
            container.set_image(image.clone());
        }
        Ok(())
    }

    /// Start the SMB servers for the lab's shares — VM `share {}` blocks and
    /// container volumes that fall back to CIFS (PRD §18: volumes ride
    /// virtiofs when the host has a virtiofsd, smbd otherwise) — one per
    /// sharing machine, and DNAT port 445 of that machine's segment gateway
    /// to its own server (PRD §7.5).
    ///
    /// Which shares those are, which segments need the rule and which host
    /// ports the servers take are all decided first, as a [`share_plan`]. This
    /// only carries it out. Best-effort: a failure is logged and the rest of
    /// the lab still works. Called from `up` and individual machine starts
    /// that may need SMB.
    async fn ensure_smb(
        self: &Arc<Self>,
        output: &crate::scripting::OutputSink,
        ticket: Option<super::start_gate::Ticket>,
    ) {
        let mut current = self.smb.clone().lock_owned().await;
        // Individual boots already hold their machine's admission. An up
        // may have spent its entire download waiting across a full down.
        if ticket.is_some_and(|ticket| !self.starts.allows_lab_setup(ticket)) {
            return;
        }
        if let Some(smb) = current.as_mut() {
            self.refresh_smb_routes(smb);
            self.publish_smb_coordinates(smb).await;
            self.recover_smb(current, output).await;
            return;
        }
        let plan = match self.share_plan().await {
            Ok(plan) => plan,
            Err(e) => {
                tracing::warn!("share plan: {e}");
                output(format!("WARNING: shares will not mount: {e}\n"));
                self.events
                    .emit("smb.failed", json!({"error": e.to_string()}));
                return;
            }
        };
        for skip in &plan.skipped {
            tracing::warn!("{}: {}", skip.what, skip.why);
            output(format!("WARNING: {}: {}\n", skip.what, skip.why));
        }
        for warning in &plan.warnings {
            tracing::warn!("{warning}");
            output(format!("WARNING: {warning}\n"));
        }
        // "Why did my share not arrive over virtiofs?" is a support question,
        // and the plan is the only place that knows.
        for placed in plan.placements() {
            tracing::debug!(
                "share {}/{} rides {:?}",
                placed.machine,
                placed.share,
                placed.transport
            );
        }
        let Some(smb) = plan.smb else {
            return; // everything rides virtiofs, or there is nothing to share
        };

        let sharing: Vec<(String, std::net::Ipv4Addr, Vec<crate::config::model::Share>)> = smb
            .exports
            .iter()
            .map(|e| (e.machine.clone(), e.gateway, e.shares.clone()))
            .collect();
        // One smbd per sharing machine, each with a password of its own
        // (§7.5). The servers work down the plan's free ports: one can be
        // taken between the probe and the bind.
        let lab_local = self.lab_local.clone();
        let host_ports = smb.host_ports.clone();
        // Keep the guard with the job so cancellation cannot race another
        // start or shutdown against the child processes it is creating.
        let started = tokio::task::spawn_blocking(move || {
            let started = crate::smb::LabSmb::plan(&lab_local, &sharing).and_then(|mut lab| {
                lab.start(&host_ports)?;
                Ok(lab)
            });
            (started, current)
        })
        .await
        .context("SMB startup task")
        .and_then(|(started, current)| Ok((started?, current)));
        let (labsmb, mut current) = match started {
            Ok(started) => started,
            Err(e) => {
                tracing::warn!("SMB server failed to start: {e}");
                output(format!(
                    "WARNING: SMB server failed to start — shares will not mount: {e}\n"
                ));
                self.events
                    .emit("smb.failed", json!({"error": e.to_string()}));
                return;
            }
        };
        // DNAT gateway:445 → 127.0.0.1:<its smbd> for each sharing machine's
        // NIC, so a guest mounting \\<gateway>\<share> reaches its own
        // server and no other machine's. A segment without `nat` gets no
        // egress, but still gets this.
        let routes = {
            let net = self.network.lock().await;
            smb.exports
                .iter()
                .filter_map(|export| {
                    let seg = net.segments.get(&export.segment)?;
                    let route = SmbRoute {
                        services: seg.services.as_ref()?.clone(),
                        segment: export.segment.clone(),
                        gateway: seg.service_ip,
                        mac: None,
                        active: None,
                    };
                    Some((export.machine.clone(), route))
                })
                .collect()
        };
        let mut running = RunningSmb {
            routes,
            servers: labsmb,
            exports: reload::smb_exports(&smb),
            deferred: BTreeMap::new(),
            volume_gateways: smb.volume_gateways,
        };
        self.refresh_smb_routes(&mut running);
        for (machine, port) in running.servers.listen_ports() {
            self.smb_started(&machine, port, output);
        }
        self.publish_smb_coordinates(&running).await;
        *current = Some(running);
    }

    async fn publish_smb_coordinates(&self, smb: &RunningSmb) {
        // CIFS mounts are driven by the container instance, including after
        // a rebuild that keeps the same running server.
        for (name, gateway) in &smb.volume_gateways {
            let Some(creds) = smb.servers.credentials(name) else {
                continue;
            };
            if let Ok(m) = self.machine(name) {
                m.smb_ready(*gateway, &creds.username, &creds.password)
                    .await;
            }
        }
    }

    fn refresh_smb_routes(&self, smb: &mut RunningSmb) {
        {
            let machines = self.machines.read().expect("machine set lock");
            // Withdraw every old binding before installing new ones. A
            // reload can reassign one machine's old MAC to another machine.
            for (name, route) in &mut smb.routes {
                let mac = machines.get(name).and_then(|machine| {
                    // A retained export is reachable on its original segment.
                    let nic = machine.nics().first()?;
                    if super::network::nic_segment_name(nic) != route.segment {
                        return None;
                    }
                    machine.macs().first().copied()
                });
                if route.mac != mac {
                    route.withdraw();
                    route.mac = mac;
                }
            }
        }
        for (name, route) in &mut smb.routes {
            if route.active.is_none()
                && let Some(port) = smb.servers.listen_port(name)
            {
                route.install(port);
            }
        }
    }

    fn smb_started(&self, machine: &str, port: u16, output: &crate::scripting::OutputSink) {
        tracing::info!(
            "SMB server for {machine} of lab {} on 127.0.0.1:{port}",
            self.name
        );
        output(format!(
            "smb: serving the shares of {machine} on 127.0.0.1:{port} (guest mounts \\\\<gateway>\\<share>; credentials in {})\n",
            crate::smb::LabSmb::creds_hint()
        ));
        self.events
            .emit("smb.started", json!({"machine": machine, "port": port}));
    }

    fn reap_smb(&self, smb: &mut RunningSmb) {
        for (machine, status) in smb.servers.exited_servers() {
            if let Some(route) = smb.routes.get_mut(&machine) {
                route.withdraw();
            }
            smb.servers.remove_server(&machine);
            tracing::warn!(%machine, %status, "SMB server exited");
            self.events.emit(
                "smb.exited",
                json!({"machine": machine, "status": status.to_string()}),
            );
        }
    }

    async fn recover_smb(
        self: &Arc<Self>,
        mut current: OwnedMutexGuard<Option<RunningSmb>>,
        output: &crate::scripting::OutputSink,
    ) {
        let Some(smb) = current.as_mut() else {
            return;
        };
        self.reap_smb(smb);
        let missing = smb.servers.missing_server_count();
        if missing == 0 {
            return;
        }
        let lab = self.clone();
        let output = output.clone();
        // Commit the replacement routes before releasing the guard, even if
        // the caller stops waiting for the blocking task.
        let result = tokio::task::spawn_blocking(move || {
            let smb = current.as_mut().expect("SMB state is locked");
            let ports = share_plan::available_smb_ports(&lab.smb_port_probe(), missing);
            for (machine, result) in smb.servers.restart_missing(&ports) {
                match result {
                    Ok(port) => {
                        if let Some(route) = smb.routes.get_mut(&machine) {
                            route.install(port);
                        }
                        lab.smb_started(&machine, port, &output);
                    }
                    Err(error) => {
                        tracing::warn!(%machine, %error, "SMB server failed to restart");
                        output(format!(
                            "WARNING: SMB server for {machine} failed to restart: {error}\n"
                        ));
                        lab.events.emit(
                            "smb.failed",
                            json!({"machine": machine, "error": error.to_string()}),
                        );
                    }
                }
            }
        })
        .await;
        if let Err(error) = result {
            tracing::error!(%error, "SMB recovery task failed");
        }
    }

    /// Whether an SMB server can take a localhost port: bind it and see.
    #[cfg(not(test))]
    fn smb_port_probe(&self) -> impl share_plan::PortProbe {
        share_plan::BindProbe
    }

    #[cfg(test)]
    fn smb_port_probe(&self) -> impl share_plan::PortProbe {
        HeldOrBound(
            self.smb_ports_held
                .lock()
                .expect("held SMB ports lock")
                .clone(),
        )
    }

    /// Have the SMB port probe report `port` taken, as if another process
    /// held it. A test cannot hold a killed server's port with a socket of
    /// its own: every test process walks the same port range, and another
    /// one's `smbd` can take the port between the kill and that bind.
    #[cfg(test)]
    fn hold_smb_port_for_test(&self, port: u16) {
        self.smb_ports_held
            .lock()
            .expect("held SMB ports lock")
            .insert(port);
    }

    pub(super) async fn watch_smb(self: &Arc<Self>, cancel: tokio_util::sync::CancellationToken) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let quiet: crate::scripting::OutputSink = Arc::new(|_| {});
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = tick.tick() => {
                    let current = self.smb.clone().lock_owned().await;
                    self.recover_smb(current, &quiet).await;
                }
            }
        }
    }

    /// Whether this lab's host can serve virtiofs, asked through the same
    /// [`Hypervisor`](super::hypervisor::Hypervisor) the machines start
    /// against rather than probed again here — every machine in a lab runs on
    /// one host, so any whose hypervisor uses the host's virtiofsd answers
    /// for all. A lab with no machines has no shares either, so the fallback
    /// never decides anything.
    fn host_virtiofsd(&self) -> Option<crate::qemu::virtiofsd::Virtiofsd> {
        self.machines()
            .find(|m| !m.virtiofs_in_process())
            .map_or_else(crate::qemu::virtiofsd::found, |m| m.virtiofsd())
    }

    /// Where every share in this lab goes, computed against the host as it is
    /// right now: the segment gateways the network assembly wired, each VM's
    /// resolved virtiofs capability, and whether the host has a virtiofsd and
    /// a free port at all.
    async fn share_plan(&self) -> Result<share_plan::SharePlan, share_plan::SharePlanError> {
        let gateways: BTreeMap<String, std::net::Ipv4Addr> = {
            let net = self.network.lock().await;
            net.segments
                .iter()
                .map(|(name, seg)| (name.clone(), seg.service_ip))
                .collect()
        };
        // The resolved profile (which folds in template metadata) says whether
        // the guest mounts virtiofs natively.
        let vms = self.machines.read().expect("machine set lock").vms();
        let guest_virtiofs: BTreeMap<String, bool> = vms
            .iter()
            .map(|(name, vm)| (name.clone(), vm.template().resolved.virtiofs))
            .collect();
        let windows_guests: BTreeSet<String> = vms
            .iter()
            .filter(|(_, vm)| {
                let hw = &vm.template().resolved;
                crate::smb::guest_os_hint(hw.guest_os, hw.profile.as_deref())
                    == crate::smb::OsHint::Windows
            })
            .map(|(name, _)| name.clone())
            .collect();
        // A machine whose hypervisor serves virtio-fs itself answers for
        // itself; the rest share the host's virtiofsd.
        let machine_virtiofsd: BTreeMap<String, share_plan::HostVirtiofsd> = self
            .machines()
            .filter(|m| m.virtiofs_in_process())
            .map(|m| {
                (
                    m.name().to_string(),
                    share_plan::HostVirtiofsd::of(m.virtiofsd().as_ref()),
                )
            })
            .collect();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        share_plan::plan(
            &share_plan::ShareInputs {
                lab: &self.config().lab,
                root: &self.root,
                home: home.as_deref(),
                host_virtiofsd: share_plan::HostVirtiofsd::of(self.host_virtiofsd().as_ref()),
                machine_virtiofsd: &machine_virtiofsd,
                guest_virtiofs: &guest_virtiofs,
                windows_guests: &windows_guests,
                gateways: &gateways,
            },
            &self.smb_port_probe(),
        )
    }

    // ---- BEGIN kind-aware accessors (ADR-0002 exemption) --------------------
    //
    // The two places the lab runtime is allowed to name a kind, and the reason
    // `orchestration_never_branches_on_machine_kind` skips this block:
    //
    //   * they exist *to* reject the other kind's name, so the error a user
    //     reads says "that's a container" rather than "no such machine";
    //   * a deferred pull has to reach a concrete type to bind the template or
    //     image it just downloaded, and the Jarrah `poweroff` rung needs a
    //     VM's QMP channel.
    //
    // Nothing here decides *behaviour* by kind. If a caller wants one of these
    // to pick a code path, the difference belongs on `Machine` instead.

    pub fn vm(&self, name: &str) -> Result<Arc<VmInstance>> {
        let set = self.machines.read().expect("machine set lock");
        set.vm(name).ok_or_else(|| {
            if set.container(name).is_some() {
                anyhow!("\"{name}\" is a container — use `vmlab container ...`")
            } else {
                anyhow!("no vm \"{name}\" in lab \"{}\"", self.name)
            }
        })
    }

    pub fn container(&self, name: &str) -> Result<Arc<ContainerInstance>> {
        let set = self.machines.read().expect("machine set lock");
        set.container(name).ok_or_else(|| {
            if set.vm(name).is_some() {
                anyhow!("\"{name}\" is a vm — use `vmlab vm ...`")
            } else {
                anyhow!("no container \"{name}\" in lab \"{}\"", self.name)
            }
        })
    }

    // ---- END kind-aware accessors -------------------------------------------

    /// The lab file as this daemon last loaded it (PRD §7.1). A snapshot: a
    /// reload swaps in a new one without disturbing whoever holds this.
    pub fn config(&self) -> Arc<LabFile> {
        self.config.read().expect("config lock").clone()
    }

    /// One machine by name — the only accessor orchestration needs. Machine
    /// names are unique across both kinds, so there is one namespace to look
    /// in.
    pub fn machine(&self, name: &str) -> Result<Arc<dyn Machine>> {
        self.machines
            .read()
            .expect("machine set lock")
            .get(name)
            .ok_or_else(|| anyhow!("no vm or container \"{name}\" in lab \"{}\"", self.name))
    }

    /// The longest stopping every machine can take, each running out its whole
    /// stop ladder: the sum over machines, since a `down` stops its waves one
    /// after the other. Ahead of the machines a `down` gives each workspace
    /// syncer that runs a last pass (§19.6), so their bounds are in the sum.
    pub async fn stop_wait(&self) -> std::time::Duration {
        let mut total = self.workspaces.stop_wait().await;
        for m in self.machines() {
            total += m.stop_wait().await;
        }
        total
    }

    /// Every machine in the lab, in name order, as the set held them when
    /// asked.
    pub fn machines(&self) -> impl Iterator<Item = Arc<dyn Machine>> + use<> {
        self.machines
            .read()
            .expect("machine set lock")
            .all()
            .into_iter()
    }

    /// This runtime as the narrow interface a machine boots against.
    fn services(&self) -> Arc<dyn crate::labd::machine::LabServices> {
        self.arc() as Arc<dyn crate::labd::machine::LabServices>
    }

    /// This runtime's own `Arc`. Infallible in practice: every path that can
    /// reach a `LabRuntime` reached it through one.
    fn arc(&self) -> Arc<Self> {
        self.me.upgrade().expect("lab runtime outlived its Arc")
    }

    /// Something in the lab waits on this machine's readiness.
    fn has_dependents(&self, name: &str) -> bool {
        self.config()
            .lab
            .machines()
            .any(|m| m.depends_on().iter().any(|d| d == name))
    }

    /// Verify the external binaries starting `targets` will need are on PATH
    /// (the per-arch QEMU emulator, `qemu-img` when it is the image tool,
    /// `swtpm` when a VM wants a TPM), so a missing package surfaces as one clear error before
    /// any clone or boot work begins instead of a spawn failure mid-`up`.
    pub fn preflight_binaries(&self, targets: &[String]) -> Result<()> {
        let mut needed: Vec<String> = Vec::new();
        for name in targets {
            self.machine(name)?.check_host_config()?;
            for binary in self.machine(name)?.required_binaries() {
                if !needed.contains(&binary) {
                    needed.push(binary);
                }
            }
        }
        let missing: Vec<String> = needed
            .into_iter()
            .filter(|b| !crate::qemu::process::binary_on_path(b))
            .collect();
        if !missing.is_empty() {
            let hv_binary = crate::own_parts::hypervisor(&self.host_cfg);
            let install_hint = if missing
                .iter()
                .any(|binary| std::path::Path::new(binary) == hv_binary)
            {
                crate::own_parts::OwnParts::of_this_vmlab().missing_hypervisor(&self.host_cfg)
            } else {
                "Install the QEMU/swtpm packages (PRD §14 lists the runtime dependencies)."
            };
            bail!(
                "missing required binaries on PATH: {}. {}",
                missing.join(", "),
                install_hint
            );
        }
        self.preflight_playbooks(targets)
    }

    /// Say that `vmlab_hv` names a vmlab-hv of another version: to who asked
    /// for the start, or into the log of the daemon when nobody listens.
    async fn warn_of_other_hypervisor(&self, output: Option<&crate::scripting::OutputSink>) {
        let Some(warning) = crate::own_parts::other_hypervisor(&self.host_cfg).await else {
            return;
        };
        match output {
            Some(output) => output(format!("warning: {warning}\n")),
            None => tracing::warn!("{warning}"),
        }
    }

    /// The config-weave guest binaries every playbook-targeted machine in
    /// `targets` will need must exist on the host before anything boots.
    /// Also the runtime arch gate for machines whose arch validation could
    /// not see statically (registry templates, containers). A block naming
    /// a guest-resident `guest_bin` needs no host binary, so a machine whose
    /// every block does is not checked.
    fn preflight_playbooks(&self, targets: &[String]) -> Result<()> {
        use crate::labd::playbook;
        let lab = &self.config().lab;
        let dir = playbook::default_bin_dir(self.host_cfg.config_weave_bin_dir.as_deref());
        let mut errs: Vec<String> = Vec::new();
        for name in targets {
            if !playbook::needs_binary(lab, name) {
                continue;
            }
            let m = self.machine(name)?;
            if let Err(e) = playbook::weave_binary(&dir, m.guest_os(), &m.arch()) {
                let msg = format!("\"{name}\": {e}");
                if !errs.contains(&msg) {
                    errs.push(msg);
                }
            }
        }
        if !errs.is_empty() {
            bail!("playbook preflight: {}", errs.join("; "));
        }
        Ok(())
    }

    /// Whether a start, a destroy or a restore holds `name`'s start lock now.
    #[cfg(test)]
    pub(super) fn start_lock_held(&self, name: &str) -> bool {
        self.starts.lock_of(name).try_lock().is_err()
    }

    /// Boot one machine, whichever kind it is.
    pub async fn start_machine(self: &Arc<Self>, name: &str) -> Result<()> {
        self.start_machine_with_output(name, None).await
    }

    pub(super) async fn start_machine_with_output(
        self: &Arc<Self>,
        name: &str,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        let ticket = self.starts.ticket()?;
        self.warn_of_other_hypervisor(output).await;
        self.start_machine_at(name, output, ticket, StartRefresh::None)
            .await?;
        Ok(())
    }

    /// [`start_machine_with_output`](Self::start_machine_with_output) for a
    /// start that was asked for at `ticket`: refused when the lab is closed
    /// to starts, or when a `down` or a destroy of `name` came after the
    /// ticket. `up` takes one ticket for all its waves, so a `down` that
    /// crosses it stops the later waves too.
    async fn start_machine_at(
        self: &Arc<Self>,
        name: &str,
        output: Option<&crate::scripting::OutputSink>,
        ticket: super::start_gate::Ticket,
        refresh: StartRefresh,
    ) -> Result<Option<tokio::sync::oneshot::Sender<()>>> {
        // A start makes the machine's disks before the machine leaves
        // `stopped`: a clone from a template, or from the freeze (§21.2).
        let _working = self.working(format!("the start of {name}"));
        {
            // What makes disks is held against a destroy of this machine,
            // which removes them.
            let _admitted = self.starts.admit(name, ticket).await?;
            self.settle_pending(name).await?;
            self.prepare_disk_dir(name, None)?;
            self.clone_from_freeze(name).await?;
        }
        // A download is the one long wait a start can make: outside the
        // gate, so a reload is not held up behind it (§7.1), and outside the
        // machine's start lock, so a stop is not either. A stop that comes
        // meanwhile makes the ticket stale.
        self.ensure_pulled(&[name.to_string()], None).await?;
        // The start itself runs to its end whatever becomes of this caller:
        // dropped part-way it would leave the machine `Starting` and a
        // hypervisor nothing owns. An `up` that gives up on its wave, or a
        // caller that goes away, abandons it instead, and what it started is
        // then stopped again.
        let me = Arc::clone(self);
        let name = name.to_string();
        let output = output.cloned();
        super::machine::finish_start(move |abandoned| async move {
            // Held until the machine has started, and until an abandoned
            // start has stopped it again: a stop that arrives now waits and
            // then has an emulator to stop.
            let _admitted = me.starts.admit(&name, ticket).await?;
            if abandoned.get() {
                bail!("the start of \"{name}\" was abandoned, and it was not started");
            }
            let _gate = me.rebuild_gate.read().await;
            let m = me.machine(&name)?;
            // A start of a machine that is already up starts nothing, so
            // there is nothing of this start's to stop.
            let was_stopped = m.state().await == PowerState::Stopped;
            if was_stopped {
                me.stopped_forwards.lock_recover().remove(&name);
            }
            // Only the admitted boot can owe a refresh. Register it before
            // start, since the handshake can race the return from start.
            let mut hold = None;
            let deferred =
                matches!(refresh, StartRefresh::Deferred) && me.refresh_could_be_owed(m.as_ref());
            if deferred {
                me.deferred_refresh
                    .lock_recover()
                    .insert(name.clone(), OwedRefresh::AtHandshake);
            } else if matches!(refresh, StartRefresh::Inline) {
                hold = me.hold_for_inline_refresh(m.as_ref());
            }
            let started = Arc::clone(&m).start(me.services(), output.as_ref()).await;
            let abandoned = was_stopped && abandoned.get();
            if (started.is_err() || abandoned) && (deferred || hold.is_some()) {
                me.deferred_refresh.lock_recover().remove(&name);
            }
            started?;
            if abandoned {
                tracing::info!("{name}: its start was abandoned, stopping it");
                if let Err(e) = me.stop_with_forwards(m.as_ref(), true).await {
                    tracing::warn!("{name}: stopping it after an abandoned start: {e:#}");
                }
                wait_settled(&*m).await;
            } else {
                // An already ready machine has no handshake coming.
                if deferred
                    && m.is_ready().await
                    && me.deferred_refresh.lock_recover().remove(&name).is_some()
                {
                    let lab = me.clone();
                    let machine = m.clone();
                    let log = daemon_log(&name);
                    tokio::spawn(async move { lab.refresh_agent(&machine, &log).await });
                }
                me.ensure_workspace(&name, output.as_ref()).await;
            }
            Ok(hold)
        })
        .await
    }

    /// Set NOCOW on `name`'s disk directory when it is on btrfs, before the
    /// first disk is made in it (PRD §7.1, `crate::nocow`), and say so
    /// through `output` — the log when there is none. Silent once set, so a
    /// caller that streams says it first and the boot after finds it done.
    pub fn prepare_disk_dir(
        &self,
        name: &str,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        let m = self.machine(name)?;
        if let Some(line) = crate::nocow::prepare(name, m.local_dir(), self.host_cfg.btrfs_nocow) {
            match output {
                Some(output) => output(format!("{line}\n")),
                None => tracing::info!("{line}"),
            }
        }
        Ok(())
    }

    /// Build `name` from the main checkout's freeze when this daemon planned
    /// it so and it has no disk yet (§21.2), and copy in the frozen named
    /// volumes it mounts that this lab has not got. Refuses when the freeze
    /// it would come from cannot be read; never falls back to the template.
    /// A no-op for every other machine, and for this one once it is built.
    ///
    /// Before the machine's first boot, so that boot finds a disk to keep,
    /// and the copies a fresh VM would otherwise make from its firmware's
    /// templates already in place.
    async fn clone_from_freeze(self: &Arc<Self>, name: &str) -> Result<()> {
        let mut guard = self.freeze.lock().await;
        let Some(plan) = guard.as_mut() else {
            return Ok(());
        };
        match plan.machines.get(name) {
            Some(freeze_clone::Source::Refused(why)) => {
                bail!("\"{name}\" cannot be built: {why}")
            }
            Some(freeze_clone::Source::Freeze(clone)) => {
                let clone = clone.as_ref().clone();
                self.make_clone(name, &clone, plan).await?;
                plan.machines
                    .insert(name.to_string(), freeze_clone::Source::Built);
            }
            _ => {}
        }
        let (copy, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut plan.volumes)
            .into_iter()
            .partition(|v| v.used_by.iter().any(|m| m == name));
        plan.volumes = keep;
        for v in copy {
            if !v.copy.to.exists() {
                v.run()
                    .await
                    .with_context(|| format!("copying volume \"{}\" from the freeze", v.name))?;
            }
        }
        Ok(())
    }

    /// How the template store is told what the disks of this lab need.
    pub(super) fn template_uses(&self) -> super::template_uses::TemplateUses {
        super::template_uses::TemplateUses {
            host: self.host_cfg.clone(),
            root: self.root.clone(),
            data: self.lab_local.clone(),
        }
    }

    /// Execute one machine's part of the freeze plan. Its record is merged
    /// into the lab's state before its primary disk exists, because the
    /// primary disk is what marks it built: interrupted anywhere, the next
    /// `up` plans the same clone again and finishes it.
    async fn make_clone(
        &self,
        name: &str,
        clone: &freeze_clone::MachineClone,
        plan: &freeze_clone::FreezePlan,
    ) -> Result<()> {
        let m = self.machine(name)?;
        let disks = clone.overlays.iter();
        let disks = disks.map(|o| (o.dest.clone(), o.backing.clone())).collect();
        let _held = self.template_uses().hold(disks).await?;
        clone.stage().await.with_context(|| {
            format!(
                "\"{name}\": cloning from freeze generation {} of {}",
                plan.generation,
                plan.main_root.display()
            )
        })?;
        // An `@dev` machine's guest tree is the main checkout's, as of the
        // freeze: the re-seed carries this worktree's tree in before its
        // watch opens (§19.6), exactly as after a restore.
        if let Some(workspace) = self.ledger_workspace_of(name) {
            crate::labd::workspace::ledger::Ledger::mark_rewound(
                &workspace.ledger_path,
                &workspace.host_root,
                &workspace.guest_root,
            )
            .with_context(|| format!("\"{name}\": noting the re-seed its workspace owes"))?;
        }
        {
            let mut state = self.state.lock().await;
            let mut record = clone.record.clone();
            // The MACs this machine was built with: the frozen ones, unless
            // the lab file pins a NIC's MAC itself.
            record.macs = m.macs().to_vec();
            state.machines.insert(name.to_string(), record);
            state.save(&self.lab_local)?;
        }
        clone.finish().await.with_context(|| {
            format!(
                "\"{name}\": cloning from freeze generation {} of {}",
                plan.generation,
                plan.main_root.display()
            )
        })?;
        self.events.emit(
            "machine.cloned_from_freeze",
            json!({
                "machine": name,
                "generation": plan.generation,
                "snapshot": plan.snapshot,
                "main": plan.main_root.display().to_string(),
            }),
        );
        Ok(())
    }

    /// Whether this daemon would build some machine differently, or decide
    /// worktree isolation differently, if it were built now (§21.2, §21.4):
    /// the main checkout was frozen, refrozen or thawed since, or a machine
    /// has lost its disk. A boot verb replaces such a daemon first, as it
    /// does one running an edited lab file. Isolation is decided once, when
    /// the network is assembled, and a freeze or thaw runs inside the main
    /// lab's own daemon, so without this the main lab would keep running
    /// unisolated after its freeze.
    fn freeze_stale(&self, planned: Option<&freeze_clone::FreezePlan>) -> bool {
        let now = freeze_clone::observe(&self.root, &self.lab_local, &self.freeze_declared)
            .ok()
            .and_then(|o| freeze_clone::plan(&self.freeze_declared, &o));
        // An unreadable `worktree.json` counts as stale: the rebuild then
        // fails loudly rather than this daemon running on its old decision.
        let isolation_moved = super::isolation::decide(&self.root, &self.config().lab)
            .map_or(true, |now| now != self.isolation);
        freeze_clone::stale(planned, now.as_ref()) || isolation_moved
    }

    /// Stop one machine, finalising its recording first (D6: unlike the
    /// workspace syncer, a recording ends with the machine it shows).
    pub async fn stop_machine(self: &Arc<Self>, name: &str, force: bool) -> Result<()> {
        self.machine(name)?;
        // Marked before anything else, as `down` does: a start asked for
        // before this stop boots nothing after it.
        self.starts.stop_requested([name]);
        self.stop_mounting(name);
        self.record_finalise_machine(name, "machine stopped").await;
        self.stop_behind_starts(name, force).await
    }

    /// Stop `name` alone, leaving what rides on it (Jarrah's `stop()`). No
    /// start of it crosses this stop: one asked for earlier is stale from
    /// here on, and one under way finishes first, so that there is an
    /// emulator to stop.
    pub async fn stop_machine_alone(self: &Arc<Self>, name: &str, force: bool) -> Result<()> {
        self.machine(name)?;
        self.starts.stop_requested([name]);
        self.stop_behind_starts(name, force).await
    }

    // An admitted start may still be installing its syncer. Wait for it
    // before deciding whether there is a last pass to take.
    async fn stop_workspace_after_start(&self, name: &str, force: bool) {
        let _hold = self.starts.hold(name).await;
        self.workspaces.stop_before_machine(name, !force).await;
    }

    /// The stop of a machine whose earlier starts are already stale: wait
    /// for a start of it that is under way, then stop the instance that
    /// start made, which may have rebuilt the machine (§7.1).
    async fn stop_behind_starts(&self, name: &str, force: bool) -> Result<()> {
        let _hold = self.starts.hold(name).await;
        self.stop_with_forwards(self.machine(name)?.as_ref(), force)
            .await
    }

    /// Called with the machine's start lock, which also excludes lease
    /// installs. Keep the port records so a restart can reuse its auto ports.
    pub(super) async fn stop_with_forwards(
        &self,
        machine: &dyn Machine,
        force: bool,
    ) -> Result<()> {
        self.stop_forwarding(machine.name()).await;
        machine.stop(force).await
    }

    async fn stop_forwarding(&self, name: &str) {
        let net = self.network.lock().await;
        self.stopped_forwards
            .lock_recover()
            .insert(name.to_string());
        self.global_forward_watches
            .lock_recover()
            .retain(|(machine, _), watch| {
                if machine == name {
                    watch.abort();
                    false
                } else {
                    true
                }
            });
        let mut tracked = self.machine_forwards.lock().await;
        if let Some(forwards) = tracked.get_mut(name) {
            for forward in forwards {
                self.close_forward(&net, forward).await;
            }
        }
        self.tell_client(&tracked);
    }

    /// Gives the client the list of the forwards that are installed now.
    fn tell_client(&self, tracked: &HashMap<String, Vec<InstalledForward>>) {
        let Some(ports) = &self.client_ports else {
            return;
        };
        let mut wanted: Vec<_> = tracked
            .values()
            .flatten()
            .filter(|forward| forward.id.is_some())
            .filter_map(InstalledForward::wanted)
            .collect();
        wanted.sort_by(|a, b| (&a.machine, a.guest_port).cmp(&(&b.machine, b.guest_port)));
        ports.set(wanted);
    }

    /// Start after first boot, which can reboot the guest. The task waits
    /// for readiness itself, so a single-machine start can return at once.
    pub(super) fn start_mounting(&self, m: Arc<dyn Machine>) -> ShareMounts {
        let machine = m.name().to_owned();
        let report = Arc::new(MountReport::default());
        let services = self.services();
        let guard = SettleOnDrop(Arc::clone(&report));
        let task = tokio::spawn(async move {
            m.mount_shares(services, Arc::clone(&guard.0)).await;
        });
        if let Some(earlier) = self
            .mount_tasks
            .lock_recover()
            .insert(machine.clone(), task.abort_handle())
        {
            earlier.abort();
        }
        ShareMounts {
            machine,
            report,
            task,
        }
    }

    /// End `name`'s share-mount task, if one is still running (§7.5). The
    /// abort drops the task's future mid-attempt or mid-sleep, and its
    /// `SettleOnDrop` settles the report, so nothing waiting on the mounts
    /// is left waiting. Called before the machine stops: a mount retried
    /// against a guest that is going away only logs failures for it.
    fn stop_mounting(&self, name: &str) {
        if let Some(task) = self.mount_tasks.lock_recover().remove(name) {
            task.abort();
        }
    }

    /// Stop one machine and delete everything it materialised, leaving the
    /// rest of the lab running. It stays in the lab config, so a later
    /// `up <name>` re-materialises it (per-machine analogue of [`destroy`]).
    ///
    /// The guest working copy of a dev machine goes with the clone, so this
    /// refuses while that copy holds work the host has not taken, unless
    /// `discard` says to lose it (§19.6).
    pub async fn destroy_machine(self: &Arc<Self>, name: &str, discard: bool) -> Result<()> {
        self.machine(name)?;
        // Asked before anything is stopped, so a refusal changes nothing.
        self.check_destroy(name, discard).await?;
        // No start of this machine from here to the removal of its disks: a
        // start under way finishes first and is stopped below, one asked for
        // earlier is refused, and a later one waits for the removal.
        self.starts.stop_requested([name]);
        let _no_start = self.starts.hold(name).await;
        // The instance as it is now: a start that was under way may have
        // rebuilt it (§7.1).
        let m = self.machine(name)?;
        self.stop_mounting(name);
        self.workspaces.stop(name).await;
        self.record_finalise_machine(name, "machine destroyed")
            .await;
        self.stop_with_forwards(m.as_ref(), true).await?;
        // Settle before removing disks out from under a still-running QEMU.
        wait_settled(&*m).await;
        // Unlink first. An interrupted destroy may leave a clone needing a
        // first sync, but a new clone must never inherit old agreements.
        let ledger = crate::labd::workspace::ledger::Ledger::path(&self.lab_local, name);
        if let Err(error) = std::fs::remove_file(&ledger)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error).with_context(|| format!("removing {}", ledger.display()));
        }
        remove_tree(m.local_dir()).await?;
        self.template_uses().removed(m.local_dir()).await;
        let _ = remove_tree(m.run_dir()).await;
        {
            let mut state = self.state.lock().await;
            let entry = state.machine_mut(name);
            // The disks a repair changed in place are gone, so the divergence
            // they carried goes with them: what comes back is the artefact's
            // own agent again (§19.4).
            entry.repaired_agent = None;
            entry.hypervisor = None;
            entry.snapshots.clear();
            entry.pending_snapshots.clear();
            m.forget_artefacts(entry).await;
            state.save(&self.lab_local)?;
        }
        self.events.emit(
            &format!("{}.destroyed", m.event_subject()),
            json!({ m.event_subject(): name.to_string() }),
        );
        // A sticky QEMU instance must be resolved again even when its lab
        // declaration did not change. Destroy releases its disk identity.
        if m.hypervisor_fallback().is_some() {
            let _gate = self.rebuild_gate.write().await;
            let config = self.config();
            if let Some(cfg) = config.lab.machine(name) {
                let (machine, pull) = self
                    .build_machines(&[cfg])
                    .await?
                    .pop()
                    .expect("one machine built");
                self.pulls.lock_recover().set_pending(name, pull);
                self.machines
                    .write()
                    .expect("machine set lock")
                    .insert(machine, config.clone());
                self.rebind_workspace(name).await;
            }
        }
        Ok(())
    }

    /// Record that a machine now runs an agent this host pushed into it, which
    /// is what makes it a **diverged machine** (§19.4).
    ///
    /// Persisted, because divergence outlives this daemon and the machine's
    /// next boot: the template's sealed `agent_version` no longer describes
    /// what is inside the clone, and every surface reporting that machine's
    /// state says so until its disks are destroyed.
    pub async fn record_agent_repair(&self, machine: &str, agent_version: &str) -> Result<()> {
        self.mark_diverged(machine, agent_version).await?;
        self.events.emit(
            "machine.agent_repaired",
            json!({"vm": machine, "machine": machine, "agent_version": agent_version}),
        );
        Ok(())
    }

    /// The one record both a repair and `up`'s refresh leave: `machine` now
    /// runs `agent_version`, pushed by this host, and is diverged until its
    /// disks are destroyed.
    async fn mark_diverged(&self, machine: &str, agent_version: &str) -> Result<()> {
        let mut state = self.state.lock().await;
        state.machine_mut(machine).repaired_agent = Some(agent_version.to_string());
        state.save(&self.lab_local)
    }

    /// `up`'s agent refresh (§19.4): once `m`'s agent has answered and before
    /// any provision runs, push the host's shipped agent where the stamps
    /// differ, and mark the machine diverged exactly as the repair verb does.
    ///
    /// **Never fails the caller.** A machine that is not eligible — opted
    /// out, a host-shipped agent, the legacy tier, nothing sealed — is passed
    /// over silently, as is one with no asset to push; a refresh that fails
    /// says `warning:` with the machine and the reason, emits
    /// `machine.agent_updated` carrying the error, and `up` goes on. The push
    /// stages the binary beside the installed one, so a failure before the
    /// swap leaves the old agent installed and running.
    pub async fn refresh_agent(
        self: &Arc<Self>,
        m: &Arc<dyn Machine>,
        output: &crate::scripting::OutputSink,
    ) {
        let shipped = self
            .shipped_agent
            .read()
            .expect("shipped_agent lock")
            .clone();
        self.refresh_agent_with(m, output, |m: &dyn Machine| shipped(m))
            .await
    }

    /// Start `m` with its agent refresh deferred to its handshake, so the
    /// caller waits on nothing it did not wait on before (§19.4). A machine
    /// that never answers — a guest that cannot — is never refreshed and
    /// never waited for.
    ///
    /// The refresh runs between the handshake and readiness (the machine's
    /// [`before_ready`](super::machine::LabServices::before_ready)), so the
    /// machine is not reported ready — and nothing waiting on its readiness
    /// proceeds — while its agent is being swapped and restarted. A machine
    /// that is not eligible is never entered, so its readiness waits on
    /// nothing; one that is eligible but already current is held only for the
    /// one handshake it takes to find out.
    pub async fn start_with_deferred_refresh(
        self: &Arc<Self>,
        name: &str,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        let ticket = self.starts.ticket()?;
        self.warn_of_other_hypervisor(output).await;
        self.start_machine_at(name, output, ticket, StartRefresh::Deferred)
            .await?;
        Ok(())
    }

    /// Whether a refresh of `m` is worth deferring at all — everything that
    /// can be decided without asking its agent: refreshes on, and the machine
    /// eligible (§19.4). The rest — the asset, the handshake, the stamps —
    /// is decided at the handshake.
    fn refresh_could_be_owed(&self, m: &dyn Machine) -> bool {
        self.agent_updates
            .load(std::sync::atomic::Ordering::Relaxed)
            && super::agent_repair::eligible(m, self.config().lab.agent_update_for(m.name()))
                .is_ok()
    }

    /// Hold `m`'s readiness for the agent refresh the caller is about to run
    /// inline (§19.4), when one could be owed: `up` refreshes a machine it
    /// waits on itself, so what the refresh says reaches `up`'s output, and
    /// the machine's handshake must not report it ready while that refresh
    /// is restarting its agent. The hold ends when the returned sender is
    /// dropped — once the refresh is done, or with the task that was running
    /// it — and [`release_inline_refresh`](Self::release_inline_refresh)
    /// clears what the handshake did not claim.
    fn hold_for_inline_refresh(&self, m: &dyn Machine) -> Option<tokio::sync::oneshot::Sender<()>> {
        if !self.refresh_could_be_owed(m) {
            return None;
        }
        let (done, held) = tokio::sync::oneshot::channel();
        self.deferred_refresh
            .lock_recover()
            .insert(m.name().to_string(), OwedRefresh::Inline(held));
        Some(done)
    }

    /// The inline refresh behind a
    /// [`hold_for_inline_refresh`](Self::hold_for_inline_refresh) is done:
    /// readiness may go ahead, and a hold the handshake never claimed — a
    /// machine that was already ready — is not left for its next start.
    fn release_inline_refresh(
        &self,
        machine: &str,
        done: Option<tokio::sync::oneshot::Sender<()>>,
    ) {
        let Some(done) = done else { return };
        drop(done);
        let mut owed = self.deferred_refresh.lock_recover();
        if matches!(owed.get(machine), Some(OwedRefresh::Inline(_))) {
            owed.remove(machine);
        }
    }

    /// Settle the refresh owed to `machine`'s handshake, if one is, and return
    /// once readiness may be reported: when the refresh has finished,
    /// succeeded or failed, or after [`REFRESH_HOLD`] at the latest, the
    /// refresh then carrying on in the background. One owed to the handshake
    /// is run here; nobody is reading an `up`'s output by now, so what it says
    /// goes to the daemon log, and the event and the diverged mark are the
    /// same as an inline refresh's. One `up` is running inline is waited for.
    async fn run_deferred_refresh(&self, machine: &str) {
        let Some(owed) = self.deferred_refresh.lock_recover().remove(machine) else {
            return;
        };
        let finished = match owed {
            OwedRefresh::AtHandshake => {
                let me = self.arc();
                let Ok(m) = me.machine(machine) else {
                    return;
                };
                let log = daemon_log(machine);
                let refresh = tokio::spawn(async move { me.refresh_agent(&m, &log).await });
                tokio::time::timeout(REFRESH_HOLD, refresh).await.is_ok()
            }
            // Resolves when the inline refresh is done, or its task is gone.
            OwedRefresh::Inline(held) => tokio::time::timeout(REFRESH_HOLD, held).await.is_ok(),
        };
        if !finished {
            tracing::warn!(
                machine,
                "agent refresh still running after {}s; reporting the machine ready anyway",
                REFRESH_HOLD.as_secs()
            );
        }
    }

    /// [`refresh_agent`](Self::refresh_agent) with the asset lookup supplied,
    /// which is the seam the tests run through.
    pub(super) async fn refresh_agent_with(
        self: &Arc<Self>,
        m: &Arc<dyn Machine>,
        output: &crate::scripting::OutputSink,
        shipped: impl Fn(&dyn Machine) -> Result<crate::agent_asset::AgentAsset>,
    ) {
        use super::agent_repair::{Refresh, decide, eligible, push_under};
        if !self
            .agent_updates
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        let name = m.name().to_string();
        if let Err(why) = eligible(m.as_ref(), self.config().lab.agent_update_for(&name)) {
            tracing::debug!(machine = %name, ?why, "agent refresh: not eligible");
            return;
        }
        let asset = match shipped(m.as_ref()) {
            Ok(asset) => asset,
            Err(e) => {
                tracing::debug!(machine = %name, error = %format!("{e:#}"), "agent refresh: no asset to push");
                return;
            }
        };
        // Only once the agent is up — never while a guest boots, which would
        // hold every `exec` for the boot — but from that moment: the gate is
        // taken before this refresh's own handshake and comparison, so an
        // `exec` arriving the instant `up` returns waits for the decision
        // instead of being handed the channel the push then restarts. A
        // machine found current releases it a handshake later.
        if let Err(e) = m.wait_agent_up(m.ready_timeout()).await {
            self.agent_update_unreached(m.as_ref(), &asset.version, &e, output)
                .await;
            return;
        }
        let replacing = m.begin_agent_replacement().await;
        let handshake = match m
            .wait_agent_during_replacement(Duration::from_secs(60))
            .await
        {
            Ok(agent) => agent.info().agent_version.clone(),
            Err(e) => {
                self.agent_update_unreached(m.as_ref(), &asset.version, &e, output)
                    .await;
                return;
            }
        };
        let recorded = self
            .state
            .lock()
            .await
            .machines
            .get(&name)
            .and_then(|s| s.repaired_agent.clone());
        let sealed = m.sealed_agent_version();
        let (from, to) = match decide(
            &handshake,
            recorded.as_deref(),
            sealed.as_deref(),
            &asset.version,
        ) {
            Refresh::Current => {
                tracing::debug!(machine = %name, stamp = %asset.version, "agent refresh: current");
                return;
            }
            Refresh::Skip(why) => {
                tracing::debug!(machine = %name, %why, "agent refresh: skipped");
                return;
            }
            Refresh::Update { from, to } => (from, to),
        };
        let pushed = match push_under(m, &asset, replacing).await {
            Ok(report) => report.pushed,
            Err(e) => {
                self.agent_update_failed(&name, Some(&from), &to, &e, output);
                return;
            }
        };
        if let Err(e) = self.mark_diverged(&name, &pushed).await {
            // The new agent is running; only the record of it failed.
            output(format!(
                "warning: agent: \"{name}\" runs {pushed} now, but recording it as diverged failed: {e:#}\n"
            ));
        }
        self.events.emit(
            "machine.agent_updated",
            json!({"vm": name, "machine": name, "from": from, "to": pushed, "ok": true}),
        );
        output(format!("agent: updated \"{name}\" ({from} → {pushed})\n"));
    }

    /// A refresh that gave up waiting for the agent, before anything was
    /// pushed: a failure where the machine is still up, but a quiet,
    /// accurate event where it was stopped under the refresh — `ok = false`
    /// with `stopped = true`, nothing on the caller's output, and a line in
    /// the daemon log.
    async fn agent_update_unreached(
        &self,
        m: &dyn Machine,
        to: &str,
        e: &anyhow::Error,
        output: &crate::scripting::OutputSink,
    ) {
        use super::agent_repair::{Unreached, unreached};
        let name = m.name();
        match unreached(m.state().await) {
            Unreached::Failed => self.agent_update_failed(name, None, to, e, output),
            Unreached::Stopped => {
                tracing::info!(machine = %name, "agent refresh: the machine stopped before its agent answered; nothing was pushed");
                self.events.emit(
                    "machine.agent_updated",
                    json!({"vm": name, "machine": name, "from": null, "to": to, "ok": false, "stopped": true,
                           "error": format!("{name} stopped before its agent answered; nothing was pushed")}),
                );
            }
        }
    }

    /// The failed refresh: said, evented, and survived.
    fn agent_update_failed(
        &self,
        name: &str,
        from: Option<&str>,
        to: &str,
        e: &anyhow::Error,
        output: &crate::scripting::OutputSink,
    ) {
        let what = match from {
            Some(from) => format!("({from} → {to})"),
            None => format!("(to {to})"),
        };
        output(format!(
            "warning: agent: could not update \"{name}\" {what}: {e:#}; set agent_update = false \
             on the vm to stop trying\n"
        ));
        self.events.emit(
            "machine.agent_updated",
            json!({"vm": name, "machine": name, "from": from, "to": to, "ok": false, "error": format!("{e:#}")}),
        );
    }

    /// Stop a machine, wait for the exit monitor to settle, and boot it again,
    /// running its template's first boot when one is still owed (§6.1).
    pub async fn restart_machine(
        self: &Arc<Self>,
        name: &str,
        force: bool,
        output: &crate::scripting::OutputSink,
    ) -> Result<()> {
        self.machine(name)?;
        // The restart's own stop makes the earlier starts stale, and its
        // start is asked for here, before that stop and not after it: a
        // `down` that runs to its end while the machine stops is later than
        // this ticket, and the restart then boots nothing behind it.
        self.starts.stop_requested([name]);
        let ticket = self.starts.ticket()?;
        // Cancelling a script drops its host call. Keep the stop and the
        // subsequent boot together even if the caller stops waiting.
        let lab = Arc::clone(self);
        let name = name.to_owned();
        let output = Arc::clone(output);
        let restart = tokio::spawn(async move {
            lab.warn_of_other_hypervisor(Some(&output)).await;
            lab.stop_behind_starts(&name, force).await?;
            lab.machine(&name)?
                .wait_state(PowerState::Stopped, Duration::from_secs(60))
                .await
                .map_err(|_| anyhow!("{name} did not stop for restart"))?;
            lab.start_machine_at(&name, Some(&output), ticket, StartRefresh::None)
                .await?;
            lab.run_owed_first_boot(&name, &output).await?;
            lab.start_mounting(lab.machine(&name)?);
            Ok(())
        });
        match restart.await {
            Ok(result) => result,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(anyhow!("the restart did not run to its end: {e}")),
        }
    }

    /// Run `name`'s template first boot if it still owes one — the clone's
    /// `firstboot.done` marker is missing — the way `up` does: the script,
    /// then the agent refresh, then readiness (§6.1). For the starts outside
    /// `up`: `vm start`, `vm restart` and Jarrah's `start()`/`restart()`.
    /// Without it such a machine never reports ready, since only a finished
    /// first boot can make it so. A no-op for every other machine.
    pub async fn run_owed_first_boot(
        self: &Arc<Self>,
        name: &str,
        output: &crate::scripting::OutputSink,
    ) -> Result<()> {
        // The instance that booted: a reload may have rebuilt it (§7.1).
        let m = self.machine(name)?;
        self.run_first_boot(&m, output, &UpRestarts::default())
            .await
    }

    /// What the running network knows about `scope`'s machines — the only
    /// runtime state the [`forward_plan`] needs, gathered once so the plan
    /// itself touches no network. `scope` empty means the whole lab.
    ///
    /// Each NIC is recorded under the segment it is on: a forward goes to the
    /// machine's NIC on the forward's own segment, with that NIC's lease and
    /// hardware address ([`forward_plan::Observed`]). The first NIC with an
    /// address the segment vouches for stands for the segment, so a forward
    /// of a lab segment never goes to the address of a NIC on a global one,
    /// and the NAT engine is never primed with another NIC's port.
    ///
    /// Local DHCP leases are read directly. For addresses reported by the
    /// guest, the segment's DHCP server vouches for each claim
    /// ([`DhcpServer::vouched`](crate::net::dhcp::DhcpServer::vouched)): a
    /// guest that claims another machine's address gets no forward aimed at
    /// it and no NAT binding for it (docs/reviews/containers.md F1). A global
    /// segment's DHCP server is the supervisor's, which is asked through
    /// `global.lease` ([`LeaseAuthority`]). A claim no server vouches for is
    /// logged and recorded nowhere.
    async fn forward_observations(&self, scope: &[String]) -> forward_plan::Observed {
        let mut observed = forward_plan::Observed::default();
        let machines: Vec<_> = self
            .machines()
            .filter(|m| scope.is_empty() || scope.iter().any(|name| name == m.name()))
            .collect();
        // Taken before any guest is asked: an agent may take seconds to
        // answer, and the network is not held for that.
        let authorities: HashMap<String, LeaseAuthority> = {
            let net = self.network.lock().await;
            for m in &machines {
                Self::observe_local_leases(&net, m.as_ref(), None, &mut observed);
            }
            net.segments
                .iter()
                .filter_map(|(name, seg)| Some((name.clone(), LeaseAuthority::of(&net, seg)?)))
                .collect()
        };
        for m in machines {
            let name = m.name().to_string();
            let mut ips = None;
            let macs = m.macs();
            for (nic, n) in m.nics().iter().enumerate() {
                let key = (name.clone(), nic_segment_name(n).to_string());
                if observed.leases.contains_key(&key) {
                    continue;
                }
                if ips.is_none() {
                    ips = Some(m.guest_ips().await.unwrap_or_default());
                }
                let ips = ips.as_ref().expect("guest addresses queried");
                let Some(ip) = ips.get(nic).and_then(Option::as_deref) else {
                    continue;
                };
                let Ok(ip) = ip.parse::<std::net::Ipv4Addr>() else {
                    continue;
                };
                let mac = macs.get(nic).copied();
                let ip = match (mac, authorities.get(&key.1)) {
                    (Some(mac), Some(authority)) => match authority.address(mac, Some(ip)).await {
                        Ok(Some(held)) => held,
                        Ok(None) => {
                            tracing::warn!(
                                "\"{name}\": its guest reports {ip} on {mac}, an address that \
                                 NIC does not hold; no forward follows it"
                            );
                            continue;
                        }
                        Err(e) => {
                            tracing::warn!(
                                "\"{name}\": its guest reports {ip} on {mac}, and no DHCP \
                                 server vouches for it ({e:#}); no forward follows it"
                            );
                            continue;
                        }
                    },
                    _ => ip,
                };
                if let Some(mac) = mac {
                    observed.macs.insert(key.clone(), mac);
                }
                observed.leases.insert(key, ip);
            }
        }
        observed
    }

    fn observe_local_leases(
        net: &LabNetwork,
        machine: &dyn Machine,
        only_segment: Option<&str>,
        observed: &mut forward_plan::Observed,
    ) {
        let mut seen = BTreeSet::new();
        for (nic, &mac) in machine.nics().iter().zip(machine.macs()) {
            let segment = nic_segment_name(nic);
            if only_segment.is_some_and(|only| only != segment) || seen.contains(segment) {
                continue;
            }
            let Some(server) = net
                .segments
                .get(segment)
                .and_then(|seg| seg.gateway.as_ref())
                .and_then(|gateway| gateway.dhcp_server())
            else {
                continue;
            };
            if let Some(ip) = server.lock_recover().granted_lease(mac) {
                seen.insert(segment);
                let key = (machine.name().to_string(), segment.to_string());
                observed.macs.insert(key.clone(), mac);
                observed.leases.insert(key, ip);
            }
        }
    }

    /// Start watching before the daemon accepts boot requests. Each gateway
    /// is wired for the life of the daemon, including across reloads.
    pub(super) async fn start_forward_watchers(&self, tasks: &crate::lifecycle::TaskGroup) {
        let net = self.network.lock().await;
        for (name, segment) in &net.segments {
            let Some(mut grants) = segment
                .gateway
                .as_ref()
                .and_then(|g| g.dhcp_server())
                .map(|server| server.lock_recover().watch_grants())
            else {
                continue;
            };
            let cancel = tasks.cancel_token();
            let lab = self.arc();
            let name = name.clone();
            tasks.spawn("forward-lease-watch", async move {
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        changed = grants.changed() => {
                            if changed.is_err() { break; }
                        }
                    }
                    lab.install_leased_forwards(&name).await;
                }
            });
        }
    }

    async fn install_leased_forwards(&self, segment: &str) {
        let targets = self.forward_plan_without_leases(&[]).missing_leases;
        for (name, target) in targets {
            if target != segment {
                continue;
            }
            // Keep the lock through the listener bind. A stop can only run
            // before this readiness check, or after the bind and then close it.
            let _hold = self.starts.hold(&name).await;
            let Ok(machine) = self.machine(&name) else {
                continue;
            };
            if machine.state().await != PowerState::Running || !machine.is_ready().await {
                continue;
            }
            let mut observed = forward_plan::Observed::default();
            let net = self.network.lock().await;
            Self::observe_local_leases(&net, machine.as_ref(), Some(segment), &mut observed);
            let plan = forward_plan::plan(
                &forward_plan::ForwardInputs {
                    lab: &self.config().lab,
                    observed: &observed,
                    isolated: self.isolation.is_some(),
                },
                &[name],
            );
            for line in self.apply_forward_rules(&net, &plan.rules, &[], true).await {
                tracing::info!("{line}");
            }
        }
    }

    /// Poll only while this machine's global forward is outstanding. Sleeping
    /// outside the start lock lets an explicit stop cancel the wait immediately.
    async fn watch_global_forward(
        lab: std::sync::Weak<Self>,
        cancel: tokio_util::sync::CancellationToken,
        key: (String, String),
        authority: LeaseAuthority,
    ) {
        let mut delay = Duration::from_secs(1);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(delay) => {}
            }
            let Some(lab) = lab.upgrade() else { return };
            if lab.try_global_forward(&key, &authority).await {
                return;
            }
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }

    /// Return true when this target no longer needs polling.
    async fn try_global_forward(&self, key: &(String, String), authority: &LeaseAuthority) -> bool {
        let (name, segment) = key;
        let _hold = self.starts.hold(name).await;
        let Ok(machine) = self.machine(name) else {
            return true;
        };
        let scope = std::slice::from_ref(name);
        let state = machine.state().await;
        if state == PowerState::Stopped
            || self.stopped_forwards.lock_recover().contains(name)
            || !self
                .forward_plan_without_leases(scope)
                .missing_leases
                .contains(key)
        {
            return true;
        }
        if state != PowerState::Running || !machine.is_ready().await {
            return false;
        }
        let mut observed = forward_plan::Observed::default();
        for (nic, &mac) in machine.nics().iter().zip(machine.macs()) {
            if nic_segment_name(nic) != segment {
                continue;
            }
            match tokio::time::timeout(Duration::from_secs(1), authority.address(mac, None)).await {
                Ok(Ok(Some(ip))) => {
                    observed.macs.insert(key.clone(), mac);
                    observed.leases.insert(key.clone(), ip);
                    break;
                }
                Ok(Err(error))
                    if error
                        .downcast_ref::<crate::proto::ProtoError>()
                        .is_some_and(|error| {
                            error.code() == crate::proto::ErrorCode::Unsupported
                        }) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        if observed.leases.is_empty() {
            return false;
        }
        let net = self.network.lock().await;
        let state = machine.state().await;
        if state != PowerState::Running {
            return state == PowerState::Stopped;
        }
        let plan = forward_plan::plan(
            &forward_plan::ForwardInputs {
                lab: &self.config().lab,
                observed: &observed,
                isolated: self.isolation.is_some(),
            },
            scope,
        );
        for line in self.apply_forward_rules(&net, &plan.rules, &[], true).await {
            tracing::info!("{line}");
        }
        let tracked = self.machine_forwards.lock().await;
        plan.rules
            .iter()
            .all(|rule| Self::forward_installed(&tracked, rule))
    }

    fn forward_installed(
        tracked: &HashMap<String, Vec<InstalledForward>>,
        rule: &ForwardRule,
    ) -> bool {
        tracked.get(&rule.machine).is_some_and(|forwards| {
            forwards
                .iter()
                .any(|f| f.id.is_some() && f.key == rule.key() && f.guest_ip == rule.guest_ip)
        })
    }

    /// Where a script's `seg.forward(host_port, vm, guest_port)` on `segment`
    /// aims: the address of `vm`'s NIC on that segment, and the NIC's
    /// hardware address for the NAT engine to bind it to.
    ///
    /// The rule is [`Self::forward_observations`]'s, for the one NIC the
    /// segment names: the guest's report says that the NIC carries an
    /// address, and the segment's DHCP server says which
    /// ([`DhcpServer::vouched`](crate::net::dhcp::DhcpServer::vouched)). A
    /// guest that reports another machine's address gets the forward on its
    /// own lease, or an error naming the claim where it holds none
    /// (docs/reviews/wscript.md F1). A NIC on another segment is never the
    /// target, whatever it reports.
    pub(crate) async fn script_forward_target(
        &self,
        segment: &str,
        vm: &str,
    ) -> Result<(std::net::Ipv4Addr, Option<crate::config::model::MacAddr>), String> {
        let m = self.machine(vm).map_err(|e| format!("{e:#}"))?;
        let on_segment: Vec<usize> = m
            .nics()
            .iter()
            .enumerate()
            .filter(|(_, n)| nic_segment_name(n) == segment)
            .map(|(i, _)| i)
            .collect();
        if on_segment.is_empty() {
            return Err(format!("vm {vm} has no NIC on segment \"{segment}\""));
        }
        // Taken before the guest is asked: an agent may take seconds to
        // answer, and the network is not held for that.
        let authority = {
            let net = self.network.lock().await;
            net.segments
                .get(segment)
                .and_then(|seg| LeaseAuthority::of(&net, seg))
        };
        let ips = m.guest_ips().await.map_err(|e| format!("{e:#}"))?;
        let macs = m.macs();
        let mut refused = None;
        for nic in on_segment {
            let Some(ip) = ips.get(nic).and_then(Option::as_deref) else {
                continue;
            };
            let Ok(ip) = ip.parse::<std::net::Ipv4Addr>() else {
                continue;
            };
            let mac = macs.get(nic).copied();
            match (mac, &authority) {
                (Some(mac), Some(authority)) => match authority.address(mac, Some(ip)).await {
                    Ok(Some(held)) => return Ok((held, Some(mac))),
                    Ok(None) => {
                        refused = Some(format!(
                            "vm {vm}: its guest reports {ip} on {mac}, an address that \
                             NIC does not hold; no forward follows it"
                        ));
                    }
                    Err(e) => {
                        refused = Some(format!(
                            "vm {vm}: its guest reports {ip} on {mac}, and no DHCP server \
                             vouches for it ({e:#}); no forward follows it"
                        ));
                    }
                },
                _ => return Ok((ip, mac)),
            }
        }
        Err(refused
            .unwrap_or_else(|| format!("vm {vm} has no IPv4 lease on segment \"{segment}\" yet")))
    }

    /// Install one planned forward on the address it binds
    /// ([`ForwardRule::bind`], which worktree isolation has already made
    /// `127.0.0.1`), returning its id and the host port it bound.
    ///
    /// The single executor behind every forward the lab installs, whether it
    /// came from a segment `forward {}` or a container `port {}`. Priming the
    /// NAT engine with the lease MAC happens for both: a machine that never
    /// originates egress is otherwise unreachable.
    ///
    /// `ports` are tried in order ([`forward_plan::bind_candidates`]): a
    /// fixed rule's one port, or an automatic rule's previous port then 0.
    async fn install_forward(
        &self,
        net: &LabNetwork,
        rule: &ForwardRule,
        ports: &[u16],
    ) -> Result<InstalledForward, String> {
        let segment = net.segments.get(&rule.segment).ok_or_else(|| {
            format!(
                "segment \"{}\" has no services — is the lab up?",
                rule.segment
            )
        })?;
        let services = segment.services.as_ref();
        if let (Some(services), Some(mac)) = (services, rule.prime_mac) {
            services.learn_mac(rule.guest_ip, mac);
        }
        let supervisor = if segment.global {
            Some(
                crate::proto::client::SupClient::connect(&net.supervisor_socket())
                    .await
                    .map_err(|e| format!("connecting to supervisor: {e}"))?,
            )
        } else {
            None
        };
        // On the client it is a port, and here a socket. The client chooses a
        // free port, so there is only one try.
        let at_client = self.client_ports.as_ref().map(|_| rand::random::<u64>());
        let socket = self.client_ports.as_ref().zip(at_client);
        let socket = socket.map(|(ports, id)| ports.socket(id));
        let ports = if socket.is_some() { &[0][..] } else { ports };
        let mut last = String::from("no host port to bind");
        for &port in ports {
            let host = std::net::SocketAddrV4::new(rule.bind, port);
            let result = if let Some(client) = &supervisor {
                let mac = rule.prime_mac.ok_or("global forward has no target NIC")?;
                let reply = client
                    .send(crate::proto::SupRequest::GlobalForwardAdd {
                        name: segment.global_name.clone(),
                        lab: self.config().lab.name.clone(),
                        mac,
                        host,
                        guest: std::net::SocketAddrV4::new(rule.guest_ip, rule.guest_port),
                        proto: rule.proto,
                        socket: socket.clone(),
                    })
                    .await
                    .map_err(|e| e.to_string());
                reply.and_then(|reply| serde_json::from_value(reply).map_err(|e| e.to_string()))
            } else {
                let services = services.ok_or_else(|| {
                    format!(
                        "segment \"{}\" has no services — is the lab up?",
                        rule.segment
                    )
                })?;
                let listen = socket
                    .clone()
                    .map_or(host.into(), super::netservices::Listen::Socket);
                services.add_forward(listen, rule.guest_ip, rule.guest_port, rule.proto)
            };
            match result {
                Ok((id, host_port)) => {
                    return Ok(InstalledForward {
                        key: rule.key(),
                        id: Some(id),
                        supervisor,
                        bind: rule.bind,
                        host_port,
                        auto: rule.host.is_auto(),
                        declared: rule.declared_port(),
                        guest_ip: rule.guest_ip,
                        at_client,
                    });
                }
                Err(e) => {
                    tracing::debug!("{}: {e}; trying the next candidate", rule.machine);
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// Says it when a program of Windows has the port of a new forward.
    pub(crate) fn tell_if_taken_on_windows(&self, runtime: &tokio::runtime::Handle, port: u16) {
        use crate::wsl::ports;

        if ports::state(port).is_none() {
            return;
        }
        let events = self.events.clone();
        let lab = self.config().lab.name.clone();
        runtime.spawn(async move {
            if ports::is_taken(port).await {
                tracing::warn!("{}", ports::warning(&lab, port));
                events.emit(ports::TAKEN, json!({"host_port": port}));
            }
        });
    }

    async fn close_forward(&self, net: &LabNetwork, forward: &mut InstalledForward) {
        let Some(id) = forward.id else { return };
        if let Some(segment) = net.segments.get(&forward.key.segment) {
            if let Some(client) = forward.supervisor.take() {
                let result = client
                    .send(crate::proto::SupRequest::GlobalForwardRemove {
                        name: segment.global_name.clone(),
                        lab: self.config().lab.name.clone(),
                        id,
                    })
                    .await;
                if let Err(e) = result {
                    tracing::warn!("closing global forward {}: {e}", forward.host_port);
                }
            } else if let Some(services) = &segment.services {
                services.remove_forward(id).await;
            }
        }
        forward.id = None;
    }

    /// Announce everything a plan left out, and every host port it found
    /// claimed twice. Best-effort installation means these are the only
    /// record that a forward the lab author asked for is not there.
    fn announce_forward_plan(&self, plan: &ForwardPlan) {
        for skip in &plan.skipped {
            tracing::warn!("{}: {}", skip.what, skip.why);
            self.events.emit(
                "forward.skipped",
                json!({"what": skip.what, "reason": skip.why}),
            );
        }
        for conflict in &plan.conflicts {
            tracing::warn!(
                "host port {} claimed by {}",
                conflict.host_port,
                conflict.claimants.join(" and ")
            );
            self.events.emit(
                "forward.conflict",
                json!({"host_port": conflict.host_port, "claimants": conflict.claimants}),
            );
        }
    }

    /// `vmlab up [vm...]` (PRD §7.2, §10.4): start in `depends_on` waves —
    /// a dependency is satisfied once it is ready, never waiting for its
    /// provisioning — and provision every machine in parallel once it has
    /// started, each running its own steps in declaration order after the
    /// machines its `depends_on_provision` names have finished theirs.
    ///
    /// Returns without waiting on a machine nothing waits on (§7.2); see
    /// [`up_with`](Self::up_with) for `vmlab up --wait`.
    pub async fn up(
        self: &Arc<Self>,
        subset: &[String],
        output: crate::scripting::OutputSink,
    ) -> Result<()> {
        self.up_with(subset, false, output).await
    }

    /// [`up`](Self::up), and with `wait_ready` (`vmlab up --wait`, §7.2)
    /// it also waits, before it calls the lab up, until every machine it
    /// brought up is ready — each within its own ready timeout — so an
    /// `exec` straight after it finds the agent answering. A machine that
    /// cannot become ready in that time fails `up`.
    pub async fn up_with(
        self: &Arc<Self>,
        subset: &[String],
        wait_ready: bool,
        output: crate::scripting::OutputSink,
    ) -> Result<()> {
        // One ticket for every wave: a `down` or a destroy that crosses this
        // `up` refuses the starts it has not made yet.
        let ticket = self.starts.ticket()?;
        // An `up` clones, provisions and runs scripts between boots, with
        // every machine stopped for part of it.
        let _working = self.working("an `up`");
        // Decide the whole schedule before touching anything: which
        // machines a subset drags in, which wave each lands in, and which
        // configuration steps are in scope (see `labd::plan`).
        let plan =
            plan::plan(&self.config().lab, subset, plan::Direction::Up).map_err(|e| anyhow!(e))?;
        // Worktree isolation (§21.4) refuses a worktree lab that peers a
        // global segment with another host, before anything boots.
        if let Some(isolation) = &self.isolation {
            if let Some(why) = isolation.refusal() {
                bail!("{why}");
            }
            output(format!("{}\n", isolation.describe()));
            for warning in &isolation.warnings {
                output(format!("warning: {warning}\n"));
            }
        }
        for skip in &plan.skipped {
            output(format!("{}: {}\n", skip.what, skip.why));
        }
        // Report attach failures and declarations the supervisor refused (§9.2).
        for warning in self.network.lock().await.global_warnings() {
            output(format!("warning: {warning}\n"));
        }
        let targets: Vec<String> = plan.machines().cloned().collect();
        // Until this `up` ends, a start of one of its machines leaves the
        // syncer to it: it starts them after provisioning.
        let _syncers_are_ours = UpInFlight::over(&self.ups, &targets);

        // `nested = true` asks for VMX/SVM the host may not have to give
        // (§5.2): the machine still boots, so this is said, not refused.
        let config = self.config();
        let nested: Vec<&str> = config
            .lab
            .vms
            .iter()
            .filter(|vm| vm.nested && targets.contains(&vm.name))
            .map(|vm| vm.name.as_str())
            .collect();
        if !nested.is_empty()
            && let Some(problem) = crate::qemu::host_nested_problem()
        {
            output(format!("warning: {}: {problem}\n", nested.join(", ")));
        }

        // A machine an earlier reload left pending, stopped since, boots on
        // the declaration as it is now (§7.1): rebuilt before anything below
        // asks it what it needs.
        for name in &targets {
            self.settle_pending(name).await?;
        }
        // A VM whose clone was made from a template the lab file no longer
        // declares cannot boot it either way — refuse before downloading the
        // new template or starting anything else, so the refusal is the
        // whole of what `up` did.
        self.rebind_refused_templates(&targets)?;
        for name in &targets {
            self.machine(name)?.check_disks()?;
        }
        // Likewise a machine the main checkout's freeze cannot build (§21.2).
        if let Some(plan) = self.freeze.lock().await.as_ref() {
            for name in &targets {
                if let Some(freeze_clone::Source::Refused(why)) = plan.machines.get(name) {
                    bail!("\"{name}\" cannot be built: {why}");
                }
            }
            for (name, _) in plan
                .clones()
                .filter(|(n, _)| targets.iter().any(|t| t == n))
            {
                output(format!(
                    "{name}: cloning from freeze generation {} (snapshot \"{}\") of {}\n",
                    plan.generation,
                    plan.snapshot,
                    plan.main_root.display()
                ));
            }
        }
        // Before any disk exists to miss it: NOCOW reaches only files made
        // after it is set (PRD §7.1).
        for name in &targets {
            let _admitted = self.starts.admit(name, ticket).await?;
            self.prepare_disk_dir(name, Some(&output))?;
        }
        // Before anything downloads or boots, so the waves below see each
        // clone's first-boot marker and the pull its image pin.
        for name in &targets {
            let _admitted = self.starts.admit(name, ticket).await?;
            self.clone_from_freeze(name).await?;
        }

        // Deferred template/image downloads happen here — before the binary
        // preflight (pulled meta can change the resolved firmware/TPM needs)
        // and before any clone or boot work, streaming progress to both the
        // CLI sink and the event feed.
        self.ensure_pulled(&targets, Some(&output)).await?;

        // Hardware a machine was declared with that this launch drops — a
        // vm block's `hyperv = true` under TCG or a named `cpu_model` — is
        // said, not refused (§5.2). After the pull, which binds the template
        // layer a model may come from.
        for name in &targets {
            let m = self.machine(name)?;
            if let Some(reason) = m.hypervisor_fallback() {
                output(format!("info: {name}: using QEMU: {reason}\n"));
            }
            for warning in m.launch_warnings() {
                output(format!("warning: {warning}\n"));
            }
        }

        self.preflight_binaries(&targets)?;
        self.warn_of_other_hypervisor(Some(&output)).await;

        // Start the SMB server before guests boot so shares are reachable
        // during provisioning (PRD §7.5).
        self.ensure_smb(&output, Some(ticket)).await;

        // Every machine's mount task and what it has done so far, reported
        // before the lab is called up (§7.5).
        let mounts: Arc<std::sync::Mutex<Vec<ShareMounts>>> = Arc::default();
        // Provisioning (§7.2) runs beside the waves, not between them: each
        // machine's steps are a task of their own, spawned the moment it has
        // started, gated only on the machines its `depends_on_provision`
        // names. `finished` is each machine's signal that all of its steps
        // are done; `cancel` stops every step still running once one fails.
        let cancel = tokio_util::sync::CancellationToken::new();
        // A caller that drops `up` mid-flight (a cancelled template build)
        // drops the provisioning set with it; the guard stops the scripts
        // that set cannot abort.
        let _cancel_on_drop = cancel.clone().drop_guard();
        let finished: HashMap<String, tokio::sync::watch::Sender<bool>> = plan
            .provisioning
            .iter()
            .map(|p| (p.machine.clone(), tokio::sync::watch::channel(false).0))
            .collect();
        let restarts = Arc::new(UpRestarts::default());
        let mut provisioning: tokio::task::JoinSet<Result<()>> = tokio::task::JoinSet::new();
        for wave in &plan.waves {
            let wave = wave.clone();

            // A JoinSet, not loose handles: when one machine in the wave fails
            // the rest are aborted on the spot. Detached tasks used to keep
            // booting VMs and running first-boot scripts long after `up`
            // returned its error, so the reported state and the real state
            // diverged.
            let mut wave_tasks = tokio::task::JoinSet::new();
            for name in &wave {
                let me = self.clone();
                let n = name.clone();
                let out = output.clone();
                let mounts = Arc::clone(&mounts);
                // Whether `up` waits on this machine's agent anyway: a
                // first-boot runs on it, a provision or playbook is scoped to
                // it, another machine's steps wait for its provisioning, or a
                // later wave depends on it. Only those get the agent
                // refresh inline (§19.4); `up` must not start waiting on a
                // machine nothing waits for — one whose guest can never answer
                // would hold it for the whole ready timeout.
                let restarts = restarts.clone();
                let first_boot = me.machine(&n)?.pending_first_boot().is_some();
                // Autologon of the default login waits on the agent too
                // (apps console H7).
                let autologon = super::autologon::wanted(&me.machine(&n)?.logins()).is_some();
                let waited = first_boot
                    || autologon
                    || plan
                        .provisioning_of(&n)
                        .is_some_and(|p| !p.steps.is_empty())
                    || plan.provision_awaited(&n)
                    || me.has_dependents(&n);
                wave_tasks.spawn(async move {
                    // First boot handles its own refresh before readiness.
                    let refresh = if !waited {
                        StartRefresh::Deferred
                    } else if first_boot {
                        StartRefresh::None
                    } else {
                        StartRefresh::Inline
                    };
                    let start = tokio::time::Instant::now();
                    // Exclude the history of an already running machine.
                    let previous = if wait_ready {
                        me.machine(&n)?
                            .reset_watch()
                            .await
                            .map(|rx| (*rx.borrow(), rx.clone()))
                    } else {
                        None
                    };
                    let hold = me.start_machine_at(&n, Some(&out), ticket, refresh).await?;
                    // The instance that booted: a reload may have rebuilt the
                    // one looked up above while it was still stopped (§7.1).
                    let m = me.machine(&n)?;
                    // Before this machine can be considered ready (§6.1). A
                    // no-op for machines carrying no first-boot script, so
                    // leaf timing is unchanged. It refreshes the agent itself,
                    // between the script and readiness.
                    if wait_ready && let Some(rx) = m.reset_watch().await {
                        let baseline = previous
                            .filter(|(_, old)| old.same_channel(&rx))
                            .map_or(0, |(count, _)| count);
                        restarts.track(n.clone(), start, rx, baseline, out.clone());
                    }
                    me.run_first_boot(&m, &out, &restarts).await?;
                    // Detached, so the wave does not block on the mount
                    // retry window; this machine's provisions and playbooks
                    // wait for it instead, and `up` reports what it did before
                    // it returns (§7.5). Only now: a first-boot script may run
                    // for as long as half an hour, past the mount task's own
                    // wait for readiness, and may reboot the guest under a
                    // mount made before it. A machine whose guest mounts for
                    // itself does nothing here.
                    let mount = me.start_mounting(Arc::clone(&m));
                    mounts.lock_recover().push(mount);
                    // After first-boot, before any provision (§19.4): the
                    // first-boot script is the template's and runs under the
                    // agent the template sealed; every provision after it
                    // sees the current one. Never fails the wave.
                    if waited && !first_boot {
                        me.refresh_agent(&m, &out).await;
                        me.release_inline_refresh(&n, hold);
                    }
                    // See `LabRuntime::pre_provision`.
                    let hook = me.pre_provision.read().expect("pre_provision lock").clone();
                    if let Some(hook) = hook {
                        hook(Arc::clone(&m), out.clone()).await?;
                    }
                    // Only gate the wave on readiness when something later
                    // depends on this machine.
                    if me.has_dependents(&n) {
                        restarts.finish(&n, m.wait_ready(m.ready_timeout()).await)?;
                    }
                    Ok::<_, anyhow::Error>(n)
                });
            }
            // The wave is done when every machine in it has started. Meanwhile
            // the provisioning already under way may fail, which fails `up`
            // there and then rather than after the boots.
            loop {
                let next = tokio::select! {
                    joined = wave_tasks.join_next() => match joined {
                        None => break,
                        Some(joined) => Joined::Started(flatten_join(joined)),
                    },
                    Some(joined) = provisioning.join_next(), if !provisioning.is_empty() => {
                        Joined::Provisioned(flatten_join(joined))
                    }
                };
                match next {
                    Joined::Started(Ok(started)) => {
                        if let Some(work) = plan.provisioning_of(&started) {
                            self.spawn_provisioning(
                                &mut provisioning,
                                work,
                                plan.provision_awaited(&started),
                                &finished,
                                &mounts,
                                &output,
                                &cancel,
                                restarts.clone(),
                            );
                        }
                    }
                    Joined::Started(Err(e)) | Joined::Provisioned(Err(e)) => {
                        return Err(abandon_up(e, wave_tasks, provisioning, &cancel).await);
                    }
                    Joined::Provisioned(Ok(())) => {}
                }
            }
        }
        // `up` returns once every step has finished (§7.2).
        while let Some(joined) = provisioning.join_next().await {
            if let Err(e) = flatten_join(joined) {
                return Err(abandon_up(
                    e,
                    tokio::task::JoinSet::<Result<String>>::new(),
                    provisioning,
                    &cancel,
                )
                .await);
            }
        }

        // `--wait`: nothing above waited on a machine nothing depends on,
        // so wait for each one here, all at once. A guest that can never
        // answer (no agent channel, or a template that sealed no agent)
        // is ready once it runs, so it does not hold this (§7.4).
        if wait_ready {
            self.wait_all_ready(&targets, &output, &restarts).await?;
        }

        for line in self.install_forwards(&targets).await {
            output(format!("{line}\n"));
        }

        // After provisioning, and only now: the syncer writes as the
        // machine's default login, which the provisioning is what creates
        // (§19.6). The task belongs to this daemon, so the `vmlab` process
        // that asked for the `up` may exit without stopping it.
        for dev in self.dev_machines() {
            if dev.workspace.is_some() && targets.contains(&dev.name) {
                let _admitted = self.starts.admit(&dev.name, ticket).await?;
                self.start_workspace(&dev.name, &output).await;
            }
        }

        let mounts = std::mem::take(&mut *mounts.lock_recover());
        report_share_mounts(mounts, MOUNT_REPORT_HOLD, &output).await;

        self.events.emit("lab.up", json!({"vms": targets}));
        Ok(())
    }

    /// Wait, in parallel, until every machine in `targets` is ready, each
    /// within its own [`ready_timeout`](Machine::ready_timeout). Says which
    /// machines it waits for; fails naming every machine that did not
    /// become ready.
    async fn wait_all_ready(
        &self,
        targets: &[String],
        output: &crate::scripting::OutputSink,
        restarts: &UpRestarts,
    ) -> Result<()> {
        let mut pending = Vec::new();
        for name in targets {
            let m = self.machine(name)?;
            if !m.is_ready().await {
                pending.push(m);
            } else {
                restarts.finish(name, Ok(()))?;
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let names: Vec<&str> = pending.iter().map(|m| m.name()).collect();
        output(format!("waiting for {} to be ready\n", names.join(", ")));
        let results =
            futures::future::join_all(pending.iter().map(|m| async {
                restarts.finish(m.name(), m.wait_ready(m.ready_timeout()).await)
            }))
            .await;
        let failed: Vec<String> = results
            .into_iter()
            .filter_map(|r| r.err().map(|e| format!("{e:#}")))
            .collect();
        if !failed.is_empty() {
            bail!("--wait: {}", failed.join("; "));
        }
        Ok(())
    }

    /// Whether any forward — a segment `forward {}` or a container
    /// `port {}` — targets `machine`.
    fn has_forwards(&self, machine: &str) -> bool {
        !self
            .forward_plan_without_leases(&[machine.to_string()])
            .skipped
            .is_empty()
    }

    fn forward_plan_without_leases(&self, scope: &[String]) -> ForwardPlan {
        forward_plan::plan(
            &forward_plan::ForwardInputs {
                lab: &self.config().lab,
                observed: &forward_plan::Observed::default(),
                isolated: self.isolation.is_some(),
            },
            scope,
        )
    }

    /// Wire up every forward `scope` requires — segment `forward {}` blocks
    /// aimed at those machines and their container `port {}` blocks alike
    /// (PRD §9.8, §18). An empty `scope` means the whole lab.
    ///
    /// Forwards target a machine's lease, so a restart that brings a new one
    /// must drop the old rules first: they are tracked per machine and
    /// removed before re-installing, so a forward never points at a stale IP.
    /// Best-effort — a forward that cannot be installed is announced on the
    /// event feed and the rest of the lab still works.
    ///
    /// Returns a line for each forward a frozen family's port slot bound off
    /// its declared port (§21.7), for `up` to print.
    async fn install_forwards(self: &Arc<Self>, scope: &[String]) -> Vec<String> {
        let mut lines = self
            .install_observed_forwards(scope, self.forward_observations(scope).await, false)
            .await;
        if let Some(ports) = &self.client_ports {
            let is_asked = |name: &str| scope.is_empty() || scope.iter().any(|m| m == name);
            lines.extend(ports.report(is_asked).await);
        }
        lines
    }

    async fn install_observed_forwards(
        &self,
        scope: &[String],
        mut observed: forward_plan::Observed,
        from_ready: bool,
    ) -> Vec<String> {
        let net = self.network.lock().await;
        if from_ready {
            let Ok(machine) = self.machine(&scope[0]) else {
                return Vec::new();
            };
            if machine.state().await != PowerState::Running {
                return Vec::new();
            }
        }
        // A grant can arrive while a guest is answering. Read the live
        // leases before deciding which existing listeners to replace.
        for machine in self.machines() {
            if scope.is_empty() || scope.iter().any(|name| name == machine.name()) {
                Self::observe_local_leases(&net, machine.as_ref(), None, &mut observed);
            }
        }
        let plan = forward_plan::plan(
            &forward_plan::ForwardInputs {
                lab: &self.config().lab,
                observed: &observed,
                isolated: self.isolation.is_some(),
            },
            scope,
        );
        self.announce_forward_plan(&plan);
        let shifted = self
            .apply_forward_rules(&net, &plan.rules, scope, false)
            .await;
        self.update_global_forward_watches(&net, scope, plan).await;
        shifted
    }

    /// Reconcile the waiters after readiness, up or reload installs its rules.
    /// The caller holds the network lock through the bind and this update.
    async fn update_global_forward_watches(
        &self,
        net: &LabNetwork,
        scope: &[String],
        plan: ForwardPlan,
    ) {
        let tracked = self.machine_forwards.lock().await;
        let mut pending = plan.missing_leases;
        for rule in &plan.rules {
            if !Self::forward_installed(&tracked, rule) {
                pending.insert((rule.machine.clone(), rule.segment.clone()));
            }
        }
        let mut watches = self.global_forward_watches.lock_recover();
        watches.retain(|key, task| {
            if (scope.is_empty() || scope.contains(&key.0)) && !pending.contains(key) {
                task.abort();
                false
            } else {
                !task.is_finished()
            }
        });
        let stopped = self.stopped_forwards.lock_recover();
        for key in pending {
            if stopped.contains(&key.0) || watches.contains_key(&key) {
                continue;
            }
            let Some(authority @ LeaseAuthority::Global { .. }) = net
                .segments
                .get(&key.1)
                .and_then(|segment| LeaseAuthority::of(net, segment))
            else {
                continue;
            };
            let watch = tokio::spawn(Self::watch_global_forward(
                Arc::downgrade(&self.arc()),
                self.script_shutdown.clone(),
                key.clone(),
                authority,
            ));
            watches.insert(key, watch);
        }
    }

    async fn apply_forward_rules(
        &self,
        net: &LabNetwork,
        rules: &[ForwardRule],
        scope: &[String],
        lease_update: bool,
    ) -> Vec<String> {
        let mut installable: BTreeMap<&str, Vec<&ForwardRule>> = BTreeMap::new();
        let stopped = self.stopped_forwards.lock_recover().clone();
        for rule in rules {
            if stopped.contains(&rule.machine) {
                continue;
            }
            installable
                .entry(rule.machine.as_str())
                .or_default()
                .push(rule);
        }
        let mut tracked = self.machine_forwards.lock().await;
        // A machine in scope the lab file declares no forward to any more —
        // a reload took its last one away (§7.1) — has what it had removed.
        let bare: Vec<String> = tracked
            .keys()
            .filter(|m| scope.contains(m) && !self.has_forwards(m))
            .cloned()
            .collect();
        for machine in bare {
            for mut old in tracked.remove(&machine).unwrap_or_default() {
                self.close_forward(net, &mut old).await;
            }
        }
        let mut shifted = Vec::new();
        for (machine, mut rules) in installable {
            let installed = tracked.entry(machine.to_string()).or_default();
            if lease_update {
                // A grant on one segment leaves other listeners alone.
                // An unchanged target may already have been installed by
                // readiness or an overlapping up.
                rules.retain(|rule| {
                    !installed.iter().any(|old| {
                        old.id.is_some() && old.key == rule.key() && old.guest_ip == rule.guest_ip
                    })
                });
                if rules.is_empty() {
                    continue;
                }
            }
            // Drop this machine's forwards from a previous run/lease. Their
            // listeners are closed by the time `remove_forward` returns, so
            // an automatic rule can ask for its old port straight back.
            let (previous, kept) = std::mem::take(installed)
                .into_iter()
                .partition(|old| !lease_update || rules.iter().any(|rule| old.key == rule.key()));
            *installed = kept;
            let mut previous: Vec<InstalledForward> = previous;
            for old in &mut previous {
                self.close_forward(net, old).await;
            }
            // In a frozen family a fixed port is shifted by the lab's port
            // slot (§21.7), chosen and recorded under the family record's
            // lock, which is held until this machine's binds are done.
            let mut family = match self.family_ports(&rules) {
                Ok(f) => f,
                Err(e) => {
                    tracing::warn!("\"{machine}\": {e:#}");
                    self.events.emit(
                        "forward.skipped",
                        json!({"what": format!("\"{machine}\": forwards"), "reason": format!("{e:#}")}),
                    );
                    continue;
                }
            };
            let mut is_free = crate::freeze::ports::host_free;
            let candidates = {
                let mut fam =
                    family
                        .as_mut()
                        .map(|(_, ports, worktree, slot)| forward_plan::FamilyBind {
                            ports,
                            worktree: worktree.clone(),
                            slot: *slot,
                            is_free: &mut is_free,
                        });
                forward_plan::bind_candidates(&previous, &rules, fam.as_mut())
            };
            for (rule, ports) in rules.into_iter().zip(candidates) {
                let what = format!("\"{machine}\": {}", rule.source.describe());
                let bound = match ports {
                    Ok(ports) => self.install_forward(net, rule, &ports).await,
                    Err(e) => Err(e),
                };
                match bound {
                    Ok(forward) => {
                        // The client says it when the port is open there.
                        if forward.at_client.is_some() {
                            installed.push(forward);
                            continue;
                        }
                        let host_port = forward.host_port;
                        if let Some(declared) = forward.shifted_from() {
                            shifted.push(format!(
                                "{what} declared on host port {declared} is bound on {host_port} \
                                 (worktree port slot, PRD §21.7)"
                            ));
                        }
                        self.events.emit(
                            "forward.installed",
                            json!({
                                "what": what,
                                "bind": rule.bind.to_string(),
                                "host_port": host_port,
                                "auto": rule.host.is_auto(),
                                "declared_port": forward.shifted_from(),
                                "guest": format!("{}:{}", rule.guest_ip, rule.guest_port),
                            }),
                        );
                        // The supervisor tells it of a global segment.
                        if forward.supervisor.is_none() {
                            let runtime = tokio::runtime::Handle::current();
                            self.tell_if_taken_on_windows(&runtime, host_port);
                        }
                        installed.push(forward);
                    }
                    Err(e) => {
                        tracing::warn!("{what}: {e}");
                        self.events
                            .emit("forward.skipped", json!({"what": what, "reason": e}));
                    }
                }
            }
            if let Some((locked, ports, _, _)) = family
                && let Err(e) = locked.save(&ports)
            {
                tracing::warn!("\"{machine}\": recording its ports: {e:#}");
            }
        }
        self.tell_client(&tracked);
        shifted
    }

    /// The frozen family's port record, locked and loaded, with this lab's
    /// name in it and its slot (allocated now if it has none), when the lab
    /// is in a family and `rules` hold a fixed port (§21.7). `None` outside
    /// a family, or when every rule is automatic.
    #[allow(clippy::type_complexity)]
    fn family_ports(
        &self,
        rules: &[&ForwardRule],
    ) -> Result<
        Option<(
            crate::freeze::ports::Locked,
            crate::freeze::ports::FamilyPorts,
            Option<String>,
            u16,
        )>,
    > {
        let Some(isolation) = &self.isolation else {
            return Ok(None);
        };
        if rules.iter().all(|r| r.host.is_auto()) {
            return Ok(None);
        }
        let mut locked = crate::freeze::ports::lock(&isolation.family_local)?;
        let mut ports = locked.load()?;
        let worktree = isolation.port_owner().map(str::to_string);
        let slot = ports.slot(worktree.as_deref());
        Ok(Some((locked, ports, worktree, slot)))
    }

    /// Spawn `work`'s provisioning into `set`, its machine having started.
    /// A machine with no steps that nobody's provisioning waits for needs no
    /// task: it is finished as it starts.
    #[allow(clippy::too_many_arguments)]
    fn spawn_provisioning(
        self: &Arc<Self>,
        set: &mut tokio::task::JoinSet<Result<()>>,
        work: &plan::Provisioning,
        awaited: bool,
        finished: &HashMap<String, tokio::sync::watch::Sender<bool>>,
        mounts: &Arc<std::sync::Mutex<Vec<ShareMounts>>>,
        output: &crate::scripting::OutputSink,
        cancel: &tokio_util::sync::CancellationToken,
        restarts: Arc<UpRestarts>,
    ) {
        let Some(done) = finished.get(&work.machine).cloned() else {
            return;
        };
        // Autologon runs once the machine's own steps are done, so a step
        // can create the account it logs on (apps console H7).
        let autologon = self
            .machine(&work.machine)
            .is_ok_and(|m| super::autologon::wanted(&m.logins()).is_some());
        if work.steps.is_empty() && !awaited && !autologon {
            done.send_replace(true);
            return;
        }
        let after: Vec<(String, tokio::sync::watch::Receiver<bool>)> = work
            .after
            .iter()
            .filter_map(|a| finished.get(a).map(|tx| (a.clone(), tx.subscribe())))
            .collect();
        let me = Arc::clone(self);
        let work = work.clone();
        let mounts = Arc::clone(mounts);
        let output = output.clone();
        let cancel = cancel.clone();
        set.spawn(async move {
            let name = work.machine.clone();
            let mut result = me
                .provision_machine(&work, after, &mounts, &output, &cancel, &restarts)
                .await;
            if result.is_ok() && autologon {
                result = until_cancelled(&cancel, me.apply_autologon(&name, &output))
                    .await
                    .and_then(|r| r);
            }
            match &result {
                Ok(()) => {
                    done.send_replace(true);
                }
                Err(e) if super::provisioning::is_cancelled(e) => {
                    output(format!(
                        "{name}: provisioning cancelled — another machine's step failed\n"
                    ));
                }
                Err(_) => {}
            }
            result
        });
    }

    /// Autologon of `name`'s default login (apps console H7). When it had to
    /// restart the guest, the shares the agent mounted before the restart
    /// are mounted again before `up` goes on.
    async fn apply_autologon(
        self: &Arc<Self>,
        name: &str,
        output: &crate::scripting::OutputSink,
    ) -> Result<()> {
        let m = self.machine(name)?;
        if super::autologon::apply(&m, output).await? {
            let report = Arc::new(MountReport::default());
            let _settle = SettleOnDrop(Arc::clone(&report));
            Arc::clone(&m)
                .mount_shares(self.services(), Arc::clone(&report))
                .await;
            if report.take_report() {
                for line in report.lines(name, true) {
                    output(line);
                }
            }
        }
        Ok(())
    }

    /// One machine's configuration (§7.2): once it is ready, and once every
    /// machine in `after` has finished its own, its provision and playbook
    /// steps in declaration order, each line of their output led by its name.
    async fn provision_machine(
        self: &Arc<Self>,
        work: &plan::Provisioning,
        after: Vec<(String, tokio::sync::watch::Receiver<bool>)>,
        mounts: &std::sync::Mutex<Vec<ShareMounts>>,
        output: &crate::scripting::OutputSink,
        cancel: &tokio_util::sync::CancellationToken,
        restarts: &UpRestarts,
    ) -> Result<()> {
        let m = &work.machine;
        // A step may read the machine's shares, so it starts once they
        // have mounted or given up, and says which (§7.5).
        let report = mounts
            .lock_recover()
            .iter()
            .find(|s| s.machine == *m)
            .map(|s| Arc::clone(&s.report));
        if let Some(report) = report.filter(|_| !work.steps.is_empty()) {
            if !report.is_settled() {
                output(format!(
                    "\"{m}\": waiting for its shares to mount before its provisions and \
                     playbooks\n"
                ));
            }
            until_cancelled(cancel, report.settled()).await?;
            if report.take_report() {
                for line in report.lines(m, true) {
                    output(line);
                }
            }
            report.check_provisioning_mounts(m)?;
        }
        let machine = self.machine(m)?;
        // The machine's own budget, never a literal: a VM may still be
        // running a first-boot provision, a container's entrypoint starts
        // fast and its healthcheck governs the rest. A build waives the
        // wait entirely — see `provisions_wait_ready`.
        if self
            .provisions_wait_ready
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            let ready =
                until_cancelled(cancel, machine.wait_ready(machine.ready_timeout())).await?;
            restarts.finish(m, ready)?;
            // A Windows clone can be ready while specialize or OOBE still
            // runs; a step or autologon's restart then breaks setup (#1472).
            let autologon = super::autologon::wanted(&machine.logins()).is_some();
            if !work.steps.is_empty() || autologon {
                until_cancelled(cancel, super::windows_setup::wait(&machine, output)).await??;
            }
        }
        let pending: Vec<&str> = after
            .iter()
            .filter(|(_, rx)| !*rx.borrow())
            .map(|(a, _)| a.as_str())
            .collect();
        if !pending.is_empty() {
            output(format!(
                "{m}: waiting for the provisioning of {} (depends_on_provision)\n",
                pending.join(", ")
            ));
        }
        for (_, mut rx) in after {
            // A sender dropped unfinished is a machine whose provisioning
            // failed; `up` is failing for it already.
            until_cancelled(cancel, rx.wait_for(|done| *done))
                .await?
                .map_err(|_| anyhow::Error::new(super::provisioning::ProvisionCancelled))?;
        }
        let lines = super::provisioning::OutputLines::prefixed(m, output.clone());
        let out = lines.sink();
        for step in &work.steps {
            let ran = self.run_step(step, &out, cancel, restarts).await;
            lines.flush();
            ran?;
        }
        Ok(())
    }

    /// One provision or playbook step on its own machine. A cancelled script
    /// is awaited until it stops. A playbook apply is abandoned where it stands.
    async fn run_step(
        self: &Arc<Self>,
        step: &plan::Step,
        output: &crate::scripting::OutputSink,
        cancel: &tokio_util::sync::CancellationToken,
        restarts: &UpRestarts,
    ) -> Result<()> {
        let m = &step.machine;
        output(format!("{}\n", step.describe()));
        match &step.kind {
            plan::StepKind::Provision(p) => {
                let _script = restarts.script(m);
                let script = self.root.join(&p.script);
                // The script reaches its own machine with `lab.this_vm()`.
                let owner =
                    crate::scripting::ScriptOwner::provision(m).cancelled_by(cancel.clone());
                crate::scripting::run_script_file(
                    self.clone(),
                    &script,
                    Some(owner),
                    None,
                    None,
                    output.clone(),
                )
                .await
                .with_context(|| format!("{m}: provision {}", p.script.display()))
            }
            plan::StepKind::Playbook(p) => {
                let outcome = until_cancelled(
                    cancel,
                    crate::labd::playbook::run_playbook(
                        self,
                        m,
                        p,
                        crate::labd::playbook::PlaybookMode::Apply,
                        output,
                    ),
                )
                .await?
                .with_context(|| format!("playbook {} play {} on {m}", p.path.display(), p.play))?;
                if outcome.exit_code != 0 {
                    bail!(
                        "playbook {} play {} on {m}: config-weave exited {}",
                        p.path.display(),
                        p.play,
                        outcome.exit_code
                    );
                }
                Ok(())
            }
        }
    }

    /// Run the machine's first-boot provision the first time it is
    /// instantiated, before it is reported ready (PRD §6.1).
    ///
    /// For a machine with nothing pending the readiness poller already flips
    /// `ready` (and emits the ready event), so this returns immediately without
    /// blocking — preserving the timing of everything that carries no
    /// first-boot script.
    ///
    /// For a pending first-boot it waits for the guest agent, runs the embedded
    /// script scoped to this machine (reached via `lab.this_vm()`), then marks
    /// the machine ready and emits the ready event. Any error or the overall
    /// timeout fails the caller — `up`, `vm start`, `vm restart` — and leaves
    /// the machine running for inspection; the marker is not written, so the
    /// next start runs it again.
    ///
    /// A first boot already running for this machine is that run's to finish
    /// (see [`first_boots`](Self::first_boots)): this returns at once.
    async fn run_first_boot(
        self: &Arc<Self>,
        m: &Arc<dyn Machine>,
        output: &crate::scripting::OutputSink,
        restarts: &UpRestarts,
    ) -> Result<()> {
        let name = m.name();
        // Claimed before it is asked for, so a run that has just finished
        // is seen to have.
        let Some(claim) = FirstBootClaim::take(self, name) else {
            return Ok(());
        };
        let Some(first_boot) = m.pending_first_boot() else {
            return Ok(());
        };

        crate::scripting::ensure_wscript_surface_supported(
            &first_boot.template,
            first_boot.script.surface_version,
        )
        .map_err(anyhow::Error::msg)?;
        // The text in hand, which is the one that runs.
        m.check_first_boot(&first_boot.script.source)?;

        output(format!("first-boot: provisioning {name}...\n"));
        let ready = m
            .wait_agent_up(m.ready_timeout())
            .await
            .with_context(|| format!("first-boot {name}: agent did not come up"));
        restarts.finish(name, ready)?;

        // Windows specialize/OOBE can be slow. At the deadline, cancel the
        // script and wait for it and its recordings to finish.
        let label = format!("first-boot:{name}");
        let cancel = tokio_util::sync::CancellationToken::new();
        let _cancel_on_drop = cancel.clone().drop_guard();
        let owner = crate::scripting::ScriptOwner::first_boot(name).cancelled_by(cancel.clone());
        let runtime = self.clone();
        let ref_base = m.local_dir().to_path_buf();
        let script_output = output.clone();
        // If up abandons this start, the task still owns the claim while
        // cancellation unwinds the script and the runner finalises recordings.
        let script_resets = restarts.script(name);
        let mut run = tokio::spawn(async move {
            let _script = script_resets;
            let result = crate::scripting::run_script_source(
                runtime,
                first_boot.script.source,
                &label,
                ref_base,
                Some(owner),
                None,
                script_output,
            )
            .await;
            (claim, result)
        });
        let (_claim, result) = match tokio::time::timeout(Duration::from_secs(1800), &mut run).await
        {
            Ok(joined) => joined?,
            Err(_) => {
                cancel.cancel();
                let _ = run.await?;
                bail!("first-boot {name}: timed out after 1800s");
            }
        };
        result.with_context(|| format!("first-boot provision for {name}"))?;

        // The refresh `up` owes a machine it waits on (§19.4), here so the
        // machine is not reported ready while it restarts the agent. Never
        // fails the first-boot.
        self.refresh_agent(m, output).await;

        m.first_boot_done().await?;
        self.events.emit(
            &format!("{}.ready", m.event_subject()),
            json!({ m.event_subject(): name }),
        );
        super::machine::LabServices::machine_ready(self.as_ref(), name).await;
        output(format!("first-boot: {name} ready\n"));
        Ok(())
    }

    /// Graceful stop; clones retained (PRD §12).
    /// Stop machines in reverse dependency order.
    ///
    /// The mirror of [`up`](Self::up): a subset pulls in its *dependents*, and
    /// the waves run leaves-first, so a domain controller outlives the members
    /// that need it to shut down cleanly. `vmlab down dc01` therefore stops
    /// everything that depends on dc01 as well — before this it stopped dc01
    /// alone and left them running against a dead dependency.
    pub async fn down(self: &Arc<Self>, subset: &[String], force: bool) -> Result<()> {
        // A machine the lab file has dropped while it ran is still this
        // daemon's to stop (§7.1), though no plan over the file names it: a
        // full `down` stops it first, and naming it stops it alone.
        let config = self.config();
        let (declared, dropped): (Vec<String>, Vec<String>) = if subset.is_empty() {
            let dropped = self
                .machines()
                .map(|m| m.name().to_string())
                .filter(|n| config.lab.machine(n).is_none())
                .collect();
            (Vec::new(), dropped)
        } else {
            subset
                .iter()
                .cloned()
                .partition(|n| config.lab.machine(n).is_some() || self.machine(n).is_err())
        };
        let plan = if subset.is_empty() || !declared.is_empty() {
            plan::plan(&config.lab, &declared, plan::Direction::Down).map_err(|e| anyhow!(e))?
        } else {
            plan::LabPlan {
                waves: Vec::new(),
                provisioning: Vec::new(),
                skipped: Vec::new(),
            }
        };
        for skip in &plan.skipped {
            tracing::info!("{}: {}", skip.what, skip.why);
        }
        // Every start asked for before this point is stale for the machines
        // this stops: an `up` under way boots none of them afterwards.
        if subset.is_empty() {
            self.starts.lab_stop_requested();
        } else {
            self.starts
                .stop_requested(plan.machines().chain(&dropped).map(String::as_str));
        }
        for name in &dropped {
            self.stop_mounting(name);
            self.stop_workspace_after_start(name, force).await;
            self.record_finalise_machine(name, "machine stopped").await;
            // A start under way finishes first, so there is something to stop.
            self.stop_behind_starts(name, force).await?;
        }

        // Before the machines go: a syncer whose guest has gone would spend
        // its retry window failing to reach one, and a recording is
        // finalised while its last frame is still the machine's (D6). The
        // syncer takes a last pass while the guest still answers, and writes
        // what that pass left owed on its ledger (§19.6); a forced stop does
        // not wait on the guest, and its record says so.
        for name in plan.machines() {
            self.stop_mounting(name);
            self.stop_workspace_after_start(name, force).await;
            self.record_finalise_machine(name, "machine stopped").await;
        }

        for wave in &plan.waves {
            let mut handles = Vec::new();
            for name in wave {
                // A machine the config declares but this runtime never built
                // is nothing to stop.
                if self.machine(name).is_err() {
                    continue;
                }
                let me = self.clone();
                let name = name.clone();
                handles.push(tokio::spawn(async move {
                    // A start under way finishes first: before it has an
                    // emulator a stop finds nothing to stop, and the machine
                    // would boot behind this `down`.
                    me.stop_behind_starts(&name, force).await
                }));
            }
            for h in handles {
                h.await.map_err(|e| anyhow!("join: {e}"))??;
            }
        }

        // Full lab down: reap smbd too, or it outlives the daemon and holds
        // its port against the next `up`. Partial downs keep shares served.
        if subset.is_empty() {
            *self.smb.lock().await = None;
        }
        self.events.emit("lab.down", Value::Null);
        Ok(())
    }

    /// Stop the lab because its daemon is about to exit, and take no start
    /// from here on: a machine that booted after this would outlive the
    /// daemon, with nothing left to manage it. A `down` that fails is
    /// followed by a forced stop of every machine, for the same reason.
    pub async fn stop_for_exit(self: &Arc<Self>) {
        self.starts.close("shutting down");
        self.script_shutdown.cancel();
        let Err(e) = self.down(&[], false).await else {
            return;
        };
        tracing::warn!("stopping the lab: {e:#}; stopping every machine by force");
        for m in self.machines() {
            if let Err(e) = self.stop_behind_starts(m.name(), true).await {
                tracing::warn!("{}: {e:#}", m.name());
            }
        }
        *self.smb.lock().await = None;
    }

    /// Stop everything and delete clones, lab-local state, and dynamic net
    /// config (PRD §12).
    ///
    /// Every dev machine is asked about its workspace first, and one refusal
    /// stops the whole destroy before anything is stopped (§19.6); `discard`
    /// is the flag that skips the question.
    pub async fn destroy(self: &Arc<Self>, discard: bool) -> Result<()> {
        // Worktree overlays name the frozen files by absolute path (§21.5).
        // With none depending, the freeze goes with the rest of `.vmlab/`.
        self.refuse_while_depended_on("cannot destroy the main lab")
            .await?;
        let names: Vec<String> = self.machines().map(|m| m.name().to_string()).collect();
        for name in &names {
            self.check_destroy(name, discard).await?;
        }
        // Nothing starts between the stop below and the removal: every start
        // is refused from here on. A destroy that fails leaves a lab, which
        // takes starts again.
        self.starts.close("being destroyed");
        let destroyed = self.destroy_closed().await;
        if destroyed.is_err() {
            self.starts.reopen();
        }
        destroyed
    }

    /// What a destroy of `name` asks first: whether its workspace holds guest
    /// work the host has not taken (§19.6). A running workspace gets a last
    /// pass, and a stopped one answers from its ledger.
    async fn check_destroy(&self, name: &str, discard: bool) -> Result<()> {
        if discard {
            return Ok(());
        }
        let workspace = self.ledger_workspace_of(name);
        self.workspaces
            .before_destroy(name, discard, workspace.as_ref())
            .await
    }

    /// [`destroy`](Self::destroy), once the lab is closed to starts.
    async fn destroy_closed(self: &Arc<Self>) -> Result<()> {
        self.workspaces.stop_all().await;
        self.record_finalise_all("lab destroyed").await;
        self.down(&[], true).await?;
        // Wait for the exit monitors to settle before removing disks.
        for m in self.machines() {
            wait_settled(&*m).await;
        }
        // Removes clones, container overlays, AND named volumes — destroy is
        // the lab-scoped volume lifecycle boundary (PRD §12).
        remove_tree(&self.lab_local).await?;
        self.template_uses().removed(&self.lab_local).await;
        // A worktree lab gives its port slot back to the family (§21.7).
        crate::freeze::ports::release_worktree(&self.root)?;
        // Each machine's run dir, asked for rather than guessed at: the lab's
        // runtime dir also holds the daemon's own control socket, so it is not
        // ours to remove wholesale.
        for m in self.machines() {
            let _ = remove_tree(m.run_dir()).await;
        }
        Ok(())
    }

    /// The lab's dev machines, resolved (§19.1).
    ///
    /// The profile a machine's dev defaults fall back to is its **effective**
    /// one, which for a VM may have come from its template — so it is read off
    /// the already-resolved hardware rather than off the declaration, where a
    /// VM naming no `profile` of its own would land on the floor instead of on
    /// its guest OS's path.
    fn dev_machines(&self) -> Vec<crate::dev::ResolvedDev> {
        crate::dev::machines(&self.config().lab, |cfg| self.effective_profile(cfg.name()))
    }

    /// The guest OS profile `machine` effectively runs, read off its resolved
    /// hardware (a VM's may have come from its template). `None` when the
    /// machine is unknown, names no profile, or names one this host lacks —
    /// every profile-sourced default then falls through to its floor.
    pub(crate) fn effective_profile(&self, machine: &str) -> Option<crate::profiles::Profile> {
        self.machine(machine)
            .ok()
            .and_then(|m| m.profile())
            .and_then(|name| self.profiles.get(&name).cloned())
    }

    /// Start `name`'s workspace syncer when the machine runs and has none
    /// (docs/reviews/dev-machines.md F3): what every start outside `up`
    /// calls, because only `up` used to start one, and a dev machine booted
    /// by `vm start`, `vm restart`, a Jarrah `start()` or a restore then ran
    /// with a workspace that did not sync and nothing that said so.
    ///
    /// A syncer that is already there is kept: it outlives a `vm stop`, and
    /// replacing it would lose what its last pass knew. A machine an `up` is
    /// bringing up now is left to that `up`, which starts the syncer after
    /// provisioning has made the login it writes as. Outside `up` nothing
    /// says whether provisioning ever ran, and a syncer whose login is not
    /// there fails its passes and says so, which the brackets refuse on.
    async fn ensure_workspace(
        self: &Arc<Self>,
        name: &str,
        output: Option<&crate::scripting::OutputSink>,
    ) {
        let in_an_up = self.ups.lock_recover().contains_key(name);
        if in_an_up || self.workspaces.get(name).await.is_some() {
            return;
        }
        let Ok(machine) = self.machine(name) else {
            return;
        };
        if machine.state().await == PowerState::Stopped {
            return;
        }
        let logged: crate::scripting::OutputSink =
            Arc::new(|line: String| tracing::warn!("{}", line.trim_end()));
        self.start_workspace(name, output.unwrap_or(&logged)).await;
    }

    /// Called under the machine's start lock. During `up` this waits until
    /// provisioning has created the default login (§19.6).
    async fn start_workspace(self: &Arc<Self>, name: &str, output: &crate::scripting::OutputSink) {
        let (Some(workspace), Ok(machine)) = (self.workspace_of(name), self.machine(name)) else {
            return;
        };
        // The syncer is the one piece of vmlab's machinery that runs as
        // the machine's default login (§19.6). With none declared it can
        // only run as the agent identity, and the whole tree lands owned
        // by `root` or `SYSTEM` — which surfaces hours later as
        // permission errors nobody can place, unless it is said here.
        if crate::config::model::default_login(&machine.logins()).is_none() {
            self.events.emit(
                "workspace.identity",
                json!({
                    "machine": name,
                    "reason": "no login {} is declared, so the workspace is written as the \
                               agent identity and the tree will not be owned by a developer \
                               account",
                }),
            );
        }
        // **Up front, on the terminal that asked for the `up`.** The
        // event log alone would only reach someone already watching it,
        // and the whole point is that both degradations otherwise fail at
        // a random path hours in, looking like a vmlab bug. The syncer
        // emits them too, for whoever attaches later.
        for degradation in workspace.preconditions.degradations() {
            output(format!("warning: {name}: {degradation}\n"));
        }
        self.workspaces
            .start(
                workspace,
                Arc::new(WorkspaceSessions { machine }),
                self.events.clone(),
            )
            .await;
    }

    /// One machine's workspace as declared, resolved against this host — or
    /// `None` for a machine that is not a dev machine carrying one, or whose
    /// canonical directory is not there.
    ///
    /// Ledger operations use [`Self::ledger_workspace_of`] even when sync cannot start.
    /// A workspace whose host directory is not there does not resolve, loudly.
    /// Creating it would be worse than refusing: an empty canonical tree is a
    /// tree the syncer would then propagate *as* empty.
    fn workspace_of(&self, machine: &str) -> Option<crate::labd::workspace::Workspace> {
        let dev = self
            .dev_machines()
            .into_iter()
            .find(|d| d.name == machine)?;
        let workspace = dev.workspace.as_ref()?;
        let host_root = match crate::dev::workspace_root(&self.root, workspace, &self.lab_local) {
            Ok(root) => root,
            Err(problem) => {
                self.events.emit(
                    "workspace.unavailable",
                    json!({
                        "machine": machine,
                        "workspace": self.root.join(workspace).display().to_string(),
                        "reason": problem,
                    }),
                );
                return None;
            }
        };
        self.workspace_at(machine, host_root, &dev.workspace_guest)
    }

    /// The workspace of `machine` over a host root that is already decided.
    fn workspace_at(
        &self,
        machine: &str,
        host_root: PathBuf,
        guest_root: &str,
    ) -> Option<crate::labd::workspace::Workspace> {
        // §19.6, resolved from the declaration alone (ADR-0003): the guest
        // family and the default login's elevation are what decide the three
        // Windows actions, and the syncer should never have to ask.
        let handle = self.machine(machine).ok()?;
        Some(crate::labd::workspace::Workspace {
            machine: machine.to_string(),
            ledger_path: crate::labd::workspace::ledger::Ledger::path(&self.lab_local, machine),
            host_root,
            guest_root: guest_root.to_string(),
            max_file_bytes: self.host_cfg.workspace_max_file,
            preconditions: crate::labd::workspace::preconditions(
                handle.guest_os(),
                &handle.logins(),
            ),
        })
    }

    /// Capture, destroy, restore and worktree clone need the ledger even
    /// when the host directory is away (§19.6). Resolve the current declaration
    /// as far as possible so a changed path cannot inherit an old agreement.
    /// Only `workspace_of` may supply a root for starting a syncer.
    pub(super) fn ledger_workspace_of(
        &self,
        machine: &str,
    ) -> Option<crate::labd::workspace::Workspace> {
        let dev = self
            .dev_machines()
            .into_iter()
            .find(|d| d.name == machine)?;
        let declared = self.root.join(dev.workspace.as_ref()?);
        let host_root = resolved_as_far_as_it_exists(&declared);
        if !host_root.is_dir() {
            self.events.emit(
                "workspace.unavailable",
                json!({
                    "machine": machine,
                    "workspace": declared.display().to_string(),
                    "reason": "the host workspace directory is unavailable, its sync ledger still applies",
                }),
            );
        }
        self.workspace_at(machine, host_root, &dev.workspace_guest)
    }

    /// Run one machine's sync pass now and answer with what it decided
    /// (§19.6) — `vmlab dev sync flush`.
    pub async fn workspace_flush(
        &self,
        machine: &str,
    ) -> Result<crate::status::WorkspaceSyncStatus> {
        let syncer = self.workspaces.expect(machine).await?;
        Ok(syncer.pass_now().await?.project())
    }

    /// Say which side wins at halted paths and carry it out (§19.6).
    pub async fn workspace_resolve(
        &self,
        machine: &str,
        paths: Vec<String>,
        all: bool,
        halt_digest: Option<&str>,
        winner: &str,
    ) -> Result<crate::status::WorkspaceSyncStatus> {
        let winner = crate::labd::workspace::plan::Winner::parse(winner).ok_or_else(|| {
            anyhow::anyhow!(
                "a workspace conflict is resolved toward `host` or `guest`, not {winner:?}"
            )
        })?;
        let syncer = self.workspaces.expect(machine).await?;
        if all != halt_digest.is_some() || (all && !paths.is_empty()) {
            anyhow::bail!("`--all` requires the preview digest and no named paths");
        }
        Ok(syncer.resolve(paths, halt_digest, winner).await?.project())
    }

    /// Bring the guest's copy of workspace paths to the host (§19.6).
    ///
    /// Both sides come back together, read by the daemon, because the daemon is
    /// the one thing that knows a workspace's two roots without being told —
    /// which keeps `dev sync diff` from doing path arithmetic a `@dev` edit
    /// could invalidate.
    pub async fn workspace_diff(
        &self,
        machine: &str,
        paths: Vec<String>,
    ) -> Result<crate::labd::workspace::diff::Diff> {
        let syncer = self.workspaces.expect(machine).await?;
        let paths = match paths.is_empty() {
            true => syncer.halted_paths(),
            false => paths,
        };
        if paths.is_empty() {
            anyhow::bail!(
                "\"{machine}\"'s workspace is not halted, so there is nothing to diff — name a \
                 path to compare one anyway"
            );
        }
        // The one thing this layer contributes: the session, as the machine's
        // own default login, so a diff reads what the syncer would write.
        let sessions = WorkspaceSessions {
            machine: self.machine(machine)?,
        };
        let guest = crate::labd::workspace::syncer::GuestSessions::open(&sessions)
            .await
            .context("opening a file session as the machine's default login")?;
        crate::labd::workspace::diff::all(guest.as_ref(), &syncer.workspace, &paths).await
    }

    /// Say that `what` is under way until the answer is dropped, so that
    /// nothing replaces this daemon in the middle of it. `what` follows "is
    /// busy with" in the refusal a boot verb prints.
    pub(crate) fn working(&self, what: impl Into<String>) -> Working<'_> {
        let mut work = self.work.lock_recover();
        let id = work.next;
        work.next += 1;
        work.held.insert(id, what.into());
        Working {
            work: &self.work,
            id,
        }
    }

    /// The lab status projection (ADR-0004) — produced here, rendered unchanged
    /// by the CLI, the REST surface and the console.
    pub async fn status(&self) -> LabStatus {
        // One projection for both kinds: each adapter fills its own variant
        // (see `Machine::status_detail`), so a machine is described in exactly
        // one place.
        // Which machines carry `@dev`, and which of them is *the* dev machine
        // (§19.1) — a lab-scoped answer, so it is resolved once here rather
        // than asked of each machine.
        let devs = self.dev_machines();
        // Which machines a repair verb changed in place (§19.4) — recorded in
        // the lab's persisted state, so it is read once here rather than
        // asked of each machine, which does not hold it.
        let diverged: Vec<String> = {
            let state = self.state.lock().await;
            state
                .machines
                .iter()
                .filter(|(_, s)| s.repaired_agent.is_some())
                .map(|(name, _)| name.clone())
                .collect()
        };
        // What each machine's workspace syncer last decided (§19.6) — read
        // once here for the same reason as the two above: a syncer belongs to
        // the lab, not to the machine it writes into.
        let syncing = self.workspaces.reports().await;
        // And what each machine is recording (§11.1), owned by the lab too.
        let recording = self.record_status(None).await;
        let mut machines = Vec::new();
        for m in self.machines() {
            let mut status = m.status().await;
            status.recording = recording.iter().find(|r| r.machine == status.name).cloned();
            // Lab-level, not machine-level: is this machine's template/image
            // download still pending? Drives the "Download" button.
            status.cached = !self.pulls.lock_recover().is_pending(&status.name);
            status.dev = devs
                .iter()
                .find(|d| d.name == status.name)
                .cloned()
                .map(crate::status::DevStatus::from)
                .map(|dev| crate::status::DevStatus {
                    sync: syncing.get(&status.name).map(|report| report.project()),
                    ..dev
                });
            status.agent_diverged = diverged.contains(&status.name);
            machines.push(status);
        }

        let net = self.network.lock().await;
        // Cross-host trunk state lives in the supervisor (it owns the global
        // switches); one best-effort RPC per status when the lab has global
        // segments. None = supervisor unreachable → peer state reads null.
        let trunk_states: Option<std::collections::HashMap<String, bool>> =
            if net.segments.values().any(|s| s.global) {
                fetch_global_peer_states().await
            } else {
                Some(Default::default())
            };
        let mut segments = Vec::new();
        for seg in net.segments.values() {
            // None = not a global segment (no trunk possible) or supervisor
            // unreachable; bool = live trunk state keyed by segment name, so
            // the accept side (no local `connect`) lights up too.
            let peer_connected = if seg.global {
                trunk_states
                    .as_ref()
                    .map(|m| m.get(&seg.global_name).copied().unwrap_or(false))
            } else {
                None
            };
            // Switch counters ride along: a non-zero drop count is the signal
            // that a segment is shedding frames under load (a port's egress
            // queue filling), which otherwise only shows up as mysteriously
            // slow guest transfers.
            let sw = seg.switch.stats();
            segments.push(SegmentStatus {
                name: seg.name.clone(),
                subnet: seg.subnet.to_string(),
                gateway: seg.gateway_ip.to_string(),
                nat: seg.nat,
                dhcp: seg.dhcp,
                global: seg.global,
                connect: seg.peer.clone(),
                peer_connected,
                frames: SegmentFrames {
                    forwarded: sw.frames_forwarded,
                    flooded: sw.frames_flooded,
                    dropped: sw.frames_dropped,
                    offloaded: sw.frames_offloaded,
                },
            });
        }
        let forwards = self.forward_statuses().await;
        let freeze_stale = self.freeze_stale(self.freeze.lock().await.as_ref());
        let pending = self.pending().await;
        // In-flight downloads, so a page load mid-pull still shows progress
        // (the events only reach clients that were already connected).
        LabStatus {
            lab: self.name.clone(),
            machines,
            segments,
            provisioned: self.provisioned(),
            pulls: self.pulls.lock_recover().snapshot(),
            config_digest: crate::config::digest(&self.config()),
            host_stale: self.check_host_inputs().is_err(),
            pending,
            forwards,
            isolation: self.isolation.as_ref().map(|p| p.status()),
            freeze_stale,
            daemon_pid: std::process::id(),
            working: self.work.lock_recover().held.values().cloned().collect(),
        }
    }

    /// The installed forwards as `status` reports them: by machine, then in
    /// the order they were installed.
    async fn forward_statuses(&self) -> Vec<crate::status::ForwardStatus> {
        let tracked = self.machine_forwards.lock().await;
        let mut machines: Vec<&String> = tracked.keys().collect();
        machines.sort();
        machines
            .into_iter()
            .flat_map(|m| &tracked[m])
            .filter(|f| f.id.is_some())
            .map(|f| {
                let ports = self.client_ports.as_ref().zip(f.at_client);
                let (client, port) = match ports.map(|(ports, id)| ports.state(id)) {
                    Some((client, port)) => (Some(client), port.unwrap_or(0)),
                    None => (None, f.host_port),
                };
                (f, client, port)
            })
            .map(|(f, client, host_port)| crate::status::ForwardStatus {
                machine: f.key.machine.clone(),
                segment: f.key.segment.clone(),
                bind: Some(f.bind)
                    .filter(|b| !b.is_unspecified())
                    .map(|b| b.to_string()),
                host_port,
                guest: format!("{}:{}", f.guest_ip, f.key.guest_port),
                proto: match f.key.proto {
                    crate::config::model::Proto::Tcp => "tcp",
                    crate::config::model::Proto::Udp => "udp",
                    crate::config::model::Proto::Both => "both",
                }
                .to_string(),
                auto: f.auto,
                guest_port: f.key.guest_port,
                declared_port: f.shifted_from().filter(|_| client.is_none()),
                windows: crate::wsl::ports::state(host_port).filter(|_| client.is_none()),
                client,
            })
            .collect()
    }

    /// Whether this lab has materialised anything a destroy would remove:
    /// clones, container overlays or named volumes. Not `.vmlab` itself —
    /// that directory is created the moment the daemon opens the lab, so it
    /// says nothing; the per-machine dirs appear only once a machine starts.
    fn provisioned(&self) -> bool {
        self.machines().any(|m| m.local_dir().exists()) || self.lab_local.join("volumes").exists()
    }

    /// Live per-segment DNS zone snapshots (`dns.table`). Segments without a
    /// local DNS zone — global (supervisor-gatewayed) or `dns { enabled =
    /// false }` — are omitted.
    pub async fn dns_table(&self) -> Value {
        let net = self.network.lock().await;
        let mut segments: Vec<(String, Value)> = Vec::new();
        for seg in net.segments.values() {
            let Some(zone) = seg.gateway.as_ref().and_then(|g| g.dns_zone()) else {
                continue;
            };
            let snapshot = zone.lock_recover().snapshot();
            segments.push((seg.name.clone(), json!(snapshot)));
        }
        segments.sort_by(|(a, _), (b, _)| a.cmp(b));
        let segments: Vec<Value> = segments
            .into_iter()
            .map(|(name, zone)| json!({ "segment": name, "zone": zone }))
            .collect();
        json!({ "segments": segments })
    }

    // ---- snapshots (PRD §7.3; containers §18) --------------------------------

    /// Snapshot one machine — VM or container, same contract. The event and
    /// state record note which; container records also pin the image digest
    /// the capture is valid against.
    ///
    /// **A pre-flight flush brackets capture** (§19.6). A dev machine's
    /// workspace is flushed first, so the snapshot is coherent with the
    /// canonical tree and restoring it later lands somewhere meaningful rather
    /// than mid-transfer — and if the guest is holding work the host has never
    /// seen, this refuses. **With no escape flag**: a snapshot of a tree that
    /// exists nowhere else is not a thing to take against a warning. Every
    /// other machine passes straight through.
    pub async fn snapshot(self: &Arc<Self>, vm_name: &str, snap: &str) -> Result<bool> {
        super::vm::validate_snapshot_name(snap)?;
        let ticket = self.starts.ticket()?;
        let lab = Arc::clone(self);
        let (vm_name, snap) = (vm_name.to_owned(), snap.to_owned());
        // The caller can stop waiting while the disk operation is still
        // running. Keep the machine reserved through the record save.
        let capture = tokio::spawn(async move {
            let _admitted = lab.starts.admit(&vm_name, ticket).await?;
            lab.snapshot_to_its_end(&vm_name, &snap).await
        });
        match capture.await {
            Ok(captured) => captured,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(anyhow!("the capture did not run to its end: {e}")),
        }
    }

    async fn snapshot_to_its_end(&self, vm_name: &str, snap: &str) -> Result<bool> {
        let m = self.machine(vm_name)?;
        let _working = self.working(format!("the snapshot `{snap}` of {vm_name}"));
        if let Some(why) = super::worktree::take_refusal(&*self.state.lock().await, vm_name, snap) {
            return Err(crate::proto::CommandError::conflict(why).into());
        }
        let running = m.state().await != PowerState::Stopped;
        self.workspaces
            .before_capture(vm_name, self.ledger_workspace_of(vm_name).as_ref(), running)
            .await?;
        let _active = {
            let mut state = self.state.lock().await;
            let machine = state.machine_mut(vm_name);
            if machine.snapshots.contains_key(snap) || machine.pending_snapshots.contains(snap) {
                bail!("{vm_name}: snapshot {snap:?} already exists or is pending cleanup");
            }
            let key = (vm_name.to_owned(), snap.to_owned());
            if !self.active_captures.lock_recover().insert(key.clone()) {
                bail!("{vm_name}: snapshot {snap:?} is still being captured");
            }
            let active = ActiveCapture { lab: self, key };
            machine.pending_snapshots.insert(snap.to_string());
            if let Err(error) = state.save(&self.lab_local) {
                state.machine_mut(vm_name).pending_snapshots.remove(snap);
                return Err(error);
            }
            active
        };
        let online = match m.snapshot(snap).await {
            Ok(online) => online,
            Err(SnapshotCaptureError::Refused(error)) => {
                let mut state = self.state.lock().await;
                state.machine_mut(vm_name).pending_snapshots.remove(snap);
                if let Err(save) = state.save(&self.lab_local) {
                    state
                        .machine_mut(vm_name)
                        .pending_snapshots
                        .insert(snap.to_owned());
                    return Err(error.context(format!("could not clear pending capture: {save:#}")));
                }
                return Err(error);
            }
            Err(SnapshotCaptureError::Attempted(error)) => {
                // The backend rolls back artifacts it created. Keep the
                // intent visible because it may report a rollback failure.
                // Do not blindly delete here: a backend may have refused
                // an existing, previously unrecorded disk snapshot.
                return Err(error.context(format!(
                    "{vm_name}: snapshot capture failed, pending intent retained for cleanup"
                )));
            }
        };
        {
            let mut state = self.state.lock().await;
            state.machine_mut(vm_name).snapshots.insert(
                snap.to_string(),
                SnapshotRecord {
                    online,
                    taken_at: chrono::Utc::now(),
                    image_digest: m.snapshot_pin(),
                    freeze_point: None,
                    frozen_in: None,
                    hypervisor: m.hypervisor(),
                    machine_digest: online.then(|| m.description_digest()).flatten(),
                },
            );
            state.machine_mut(vm_name).pending_snapshots.remove(snap);
            if let Err(error) = state.save(&self.lab_local) {
                state.machine_mut(vm_name).snapshots.remove(snap);
                state
                    .machine_mut(vm_name)
                    .pending_snapshots
                    .insert(snap.to_string());
                drop(state);
                let cleanup = m.delete_snapshot(snap).await;
                if cleanup.is_ok() {
                    let mut state = self.state.lock().await;
                    state.machine_mut(vm_name).pending_snapshots.remove(snap);
                    state.save(&self.lab_local)?;
                }
                return Err(
                    error.context(format!("capture record save failed, cleanup: {cleanup:?}"))
                );
            }
        }
        self.events.emit(
            "snapshot.created",
            json!({"vm": vm_name, "name": snap, "online": online}),
        );
        Ok(online)
    }

    /// Lab-wide capture rolls back earlier machines if a later one fails.
    /// Capture times remain uncoordinated across guests (PRD §7.3).
    pub async fn snapshot_all(self: &Arc<Self>, snap: &str) -> Result<Value> {
        // Held over the whole lab, the gaps between two machines included.
        let _working = self.working(format!("the snapshot `{snap}` of every machine"));
        let mut results = Vec::new();
        let mut captured: Vec<String> = Vec::new();
        for m in self.machines() {
            let online = match self.snapshot(m.name(), snap).await {
                Ok(online) => online,
                Err(error) => {
                    let mut failures = Vec::new();
                    for name in captured.iter().rev() {
                        if let Err(rollback) = self.delete_snapshot(name, snap).await {
                            failures.push(format!("{name}: {rollback:#}"));
                        }
                    }
                    return Err(error.context(format!(
                        "lab capture rolled back earlier machines, rollback errors: {failures:?}"
                    )));
                }
            };
            captured.push(m.name().to_string());
            results.push(json!({"vm": m.name(), "online": online}));
        }
        Ok(json!(results))
    }

    /// Run daemon preflight for every machine before any rewind (PRD §7.3):
    /// the records, and each machine's own answer ([`Machine::check_restore`],
    /// the freeze-point plan), so a refusal that needs nothing to have moved
    /// is made before the first machine is rewound.
    ///
    /// **No restored guest runs before the last one is loaded** (snapshots-2
    /// N15). Each online snapshot is loaded with its guest left paused
    /// ([`Machine::restore_paused`]), and the guests run again together once
    /// every machine is rewound, so none talks on the lab network at the
    /// snapshot's time to a machine that is still at the present. A machine
    /// that fails stops the restore there, and the guests loaded before it
    /// run all the same: a guest left paused helps nobody.
    ///
    /// It runs to its end whoever stops waiting for it, as
    /// [`restore`](Self::restore) does, and for one more reason: a caller
    /// that went away between two loads would leave the loaded guests paused.
    pub async fn restore_all(self: &Arc<Self>, snap: &str, discard: bool) -> Result<Vec<String>> {
        let lab = Arc::clone(self);
        let snap = snap.to_string();
        let restore = tokio::spawn(async move { lab.restore_all_to_its_end(&snap, discard).await });
        match restore.await {
            Ok(restored) => restored,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(anyhow!("the restore did not run to its end: {e}")),
        }
    }

    async fn restore_all_to_its_end(
        self: &Arc<Self>,
        snap: &str,
        discard: bool,
    ) -> Result<Vec<String>> {
        // Held over the whole lab, the gaps between two machines included.
        let _working = self.working(format!("the restore of every machine to snapshot `{snap}`"));
        let machines: Vec<_> = self.machines().collect();
        for m in &machines {
            self.check_restore(m.as_ref(), snap).await?;
            let workspace = self.ledger_workspace_of(m.name());
            let running = m.state().await != PowerState::Stopped;
            self.workspaces
                .before_restore(m.name(), discard, workspace.as_ref(), running)
                .await?;
        }

        let mut warnings = Vec::new();
        let mut paused = Vec::new();
        let mut failed = None;
        for m in machines {
            // Records and workspace halts can change while earlier machines restore.
            match self.rewind(m.name(), snap, discard, true).await {
                Ok(rewound) if rewound.paused => paused.push(rewound),
                Ok(rewound) => warnings.extend(self.finish_restore(rewound).await),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        let resumed = futures::future::join_all(
            paused
                .into_iter()
                .map(|rewound| self.finish_restore(rewound)),
        )
        .await;
        warnings.extend(resumed.into_iter().flatten());
        match failed {
            Some(e) => Err(e),
            None => Ok(warnings),
        }
    }

    /// Roll one machine back to a snapshot (PRD §7.3; containers §18).
    ///
    /// The pin rule has one home: a record that names an artefact identity is
    /// only valid against a machine still reporting it
    /// ([`Machine::snapshot_pin`]). A container's scratch overlay means
    /// nothing without the same read-only rootfs; a VM's snapshots live inside
    /// its own qcow2 chain, pin nothing, and pass this untouched.
    ///
    /// **Restore brackets the syncer** (§19.6). A restore rewinds the guest by
    /// hundreds of files at once, which a bidirectional syncer cannot tell from
    /// the developer having edited them — and it would carry them onto the
    /// canonical copy, silently. vmlab performs the restore, so it can bracket
    /// it: the syncer comes off the workspace before the rewind and goes back
    /// on owing a **re-seed**, which carries the tree back host→guest and lets
    /// nothing flow the other way.
    ///
    /// The pre-flight flush carries pending guest work to the host and
    /// refuses if it cannot. `discard` explicitly allows the rewind to
    /// throw away pending guest work.
    /// Restore `snap` on machine `name` (§7.3). Answers with what the
    /// restore could not do but did not fail over: the warnings to show.
    ///
    /// **A restore runs to its end, whoever stops waiting for it.** A
    /// cancelled provision stops at its host call by dropping that call's
    /// future (`scripting/cancel.rs`), and a restore dropped between taking
    /// the syncer off and putting it back leaves the workspace with none,
    /// and the machine between two steps of its rewind. So the restore is a
    /// task of its own: a caller that goes away stops waiting and nothing
    /// else.
    pub async fn restore(
        self: &Arc<Self>,
        name: &str,
        snap: &str,
        discard: bool,
    ) -> Result<Vec<String>> {
        let lab = Arc::clone(self);
        let (name, snap) = (name.to_string(), snap.to_string());
        let restore =
            tokio::spawn(async move { lab.restore_to_its_end(&name, &snap, discard).await });
        match restore.await {
            Ok(restored) => restored,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(anyhow!("the restore did not run to its end: {e}")),
        }
    }

    async fn restore_to_its_end(
        self: &Arc<Self>,
        name: &str,
        snap: &str,
        discard: bool,
    ) -> Result<Vec<String>> {
        let rewound = self.rewind(name, snap, discard, false).await?;
        Ok(self.finish_restore(rewound).await)
    }

    /// The rewind of one machine's restore, up to its guest running again.
    /// With `hold`, an online snapshot's guest is left paused after its load
    /// and its workspace syncer off, and [`finish_restore`](Self::finish_restore)
    /// lets it run.
    async fn rewind(
        self: &Arc<Self>,
        name: &str,
        snap: &str,
        discard: bool,
        hold: bool,
    ) -> Result<Rewound> {
        let m = self
            .machine(name)
            .map_err(|_| missing_snapshot(name, snap))?;
        let _working = self.working(format!("the restore of {name} to snapshot `{snap}`"));
        let record = self.check_restore(m.as_ref(), snap).await?;

        // Keep watching while waiting for the machine. Take locks in start
        // order and exclude reload until the syncer is back on its machine.
        let reserved = self.reserve_restore(&m, snap, &record).await?;
        let gate = self.rebuild_gate.read().await;
        let current = self.machine(name)?;
        let workspace = self.ledger_workspace_of(name);
        if !Arc::ptr_eq(&m, &current) {
            bail!("{name} was rebuilt during restore preflight, retry the restore");
        }
        // Flush before unplugging devices or writing the re-seed note.
        let running = m.state().await != PowerState::Stopped;
        let bracket = self
            .workspaces
            .suspend_for_restore(name, discard, workspace.as_ref(), running)
            .await?;

        // An online restore rewinds the guest to a moment it held none of
        // the host USB devices it holds now (capture refuses while any are
        // attached), so they are unplugged first rather than left on a bus
        // the restored device state knows nothing of (§5.2.1). An offline
        // restore stops the machine, which releases them anyway.
        if record.online {
            self.usb_release_for(name, "restore").await;
        }

        // **Daemon preflight has already run**, so the note goes on
        // before the rewind and stays on if the rewind fails. That ordering is
        // the bracket's whole safety argument: after this point nobody can
        // tell whether the guest was rolled back or not, and the two mistakes
        // are not equally expensive — an unwanted re-seed costs unsynced guest
        // work the developer just asked to roll back, where a missed one costs
        // the canonical copy, which is the thing nothing re-derives. It is
        // also why the note is on the ledger rather than in this process: a
        // daemon that dies mid-restore must not lose it.
        let noted = match &workspace {
            None => Ok(()),
            Some(workspace) => self.workspaces.mark_rewound(workspace).await,
        };
        // The note is the rewind's **precondition**, so a note that could not
        // be written stops the restore rather than being carried on without:
        // a syncer coming back to a rolled-back tree it was never told about
        // is exactly the propagation this bracket exists to prevent.
        let restored = match noted {
            // A freeze point is no internal snapshot of the machine's own
            // disks but the state of the frozen files under them (§21.3).
            Ok(()) => match record.freeze_point {
                Some(generation) => self
                    .restore_freeze_point(&m, snap, generation)
                    .await
                    .map(|()| false),
                None => {
                    if !record.online {
                        self.stop_forwarding(name).await;
                    } else if m.state().await == PowerState::Stopped {
                        self.stopped_forwards.lock_recover().remove(name);
                    }
                    if hold && record.online {
                        Arc::clone(&m).restore_paused(self.services(), snap).await
                    } else {
                        Arc::clone(&m)
                            .restore(self.services(), snap, record.online)
                            .await
                            .map(|()| false)
                    }
                }
            },
            Err(e) => Err(e),
        };
        let paused = matches!(restored, Ok(true));
        // Put back on **both** paths. A workspace whose syncer quietly never
        // came back looks exactly like a machine with nothing to sync, which
        // is the silent-divergence failure ADR-0014 exists to rule out. A
        // paused guest gets its syncer back when it runs again.
        let bracket = if paused {
            bracket
        } else {
            self.resume_workspace(name, bracket).await;
            None
        };
        drop(gate);
        drop(reserved);
        if let (Err(e), Some(workspace)) = (&restored, &workspace) {
            // Said rather than silently undone, for the reason above: the
            // re-seed is still owed, and a developer whose restore failed
            // should hear that their guest tree is about to be re-converged
            // anyway rather than discover it.
            self.events.emit(
                "workspace.reseed_owed",
                json!({
                    "machine": name,
                    "workspace": workspace.host_root.display().to_string(),
                    "reason": format!(
                        "the restore failed ({e:#}) after the workspace was already marked as \
                         rewound, so the re-seed still runs: whether the guest tree was rolled \
                         back is no longer knowable, and re-converging a tree that was not is \
                         cheaper than propagating one that was"
                    ),
                }),
            );
        }
        restored?;
        Ok(Rewound {
            m,
            name: name.to_string(),
            snap: snap.to_string(),
            record,
            paused,
            bracket,
        })
    }

    /// Put a restored machine's workspace syncer back on (§19.6).
    async fn resume_workspace(self: &Arc<Self>, name: &str, bracket: Option<Bracket>) {
        match bracket {
            Some(bracket) => self.workspaces.resume(bracket).await,
            // None was taken off, and the machine may run now all the same:
            // an online restore boots a stopped one, and a discard restore
            // goes ahead on one that ran with no syncer. Either way the
            // syncer starts here, owing the re-seed noted above.
            None => self.ensure_workspace(name, None).await,
        }
    }

    /// The end of one machine's restore: a guest [`rewind`](Self::rewind)
    /// left paused runs again and gets its syncer back, an online guest's
    /// clock is set, and the restore is announced. Answers with the warnings
    /// to show.
    async fn finish_restore(self: &Arc<Self>, rewound: Rewound) -> Vec<String> {
        let Rewound {
            m,
            name,
            snap,
            record,
            paused,
            bracket,
        } = rewound;
        let name = name.as_str();
        let mut warnings = Vec::new();
        let mut resumed = true;
        if paused {
            let gate = self.rebuild_gate.read().await;
            if let Err(e) = Arc::clone(&m).resume_restored(self.services()).await {
                tracing::warn!("{name}: the restored guest did not run again: {e:#}");
                warnings.push(format!(
                    "\"{name}\": the guest was restored but did not run again: {e:#}"
                ));
                resumed = false;
            }
            // A machine rebuilt while it was paused has a syncer of its own.
            match self.machine(name) {
                Ok(current) if Arc::ptr_eq(&m, &current) => {
                    self.resume_workspace(name, bracket).await;
                }
                _ => self.ensure_workspace(name, None).await,
            }
            drop(gate);
        }
        let mut event = json!({"vm": name, "name": snap, "online": record.online});
        if record.online && resumed {
            let clock = self.set_clock_after_restore(&m).await;
            event["clock"] = json!(clock.as_str());
            if let ClockAfterRestore::NotSet(why) = &clock {
                tracing::warn!("{name}: guest clock not set after restore: {why}");
                warnings.push(format!(
                    "\"{name}\": the guest clock was not set to the host's time, so it \
                     resumes at the time the snapshot was taken: {why}"
                ));
            }
        }
        self.events.emit("snapshot.restored", event);
        warnings
    }

    /// Take what a restore of `m` runs under, and ask everything that can
    /// refuse it while nothing has moved. The guard is the machine's start
    /// lock.
    async fn reserve_restore(
        &self,
        m: &Arc<dyn Machine>,
        snap: &str,
        record: &SnapshotRecord,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        // A freeze-point restore replaces disks without booting. An online
        // restore can boot a stopped machine, so it needs a start ticket.
        let reserved = if record.freeze_point.is_some() {
            self.starts.hold(m.name()).await
        } else {
            self.starts.admit(m.name(), self.starts.ticket()?).await?
        };
        // A delete can finish while this restore waits for the machine.
        {
            let state = self.state.lock().await;
            let current = state
                .machines
                .get(m.name())
                .and_then(|machine| machine.snapshots.get(snap));
            if current != Some(record) {
                return Err(missing_snapshot(m.name(), snap).into());
            }
        }
        match record.freeze_point {
            Some(generation) => {
                // Check the plan before stopping the machine.
                self.plan_freeze_point_restore(m.as_ref(), snap, generation)
                    .await?;
            }
            None => {
                // Repeat preflight now that we hold the machine lock.
                m.check_restore(snap, record.online).await?;
            }
        }
        Ok(reserved)
    }

    async fn check_restore(
        self: &Arc<Self>,
        m: &dyn Machine,
        snap: &str,
    ) -> Result<SnapshotRecord> {
        let name = m.name();
        let record = {
            let state = self.state.lock().await;
            let machine = state
                .machines
                .get(name)
                .ok_or_else(|| missing_snapshot(name, snap))?;
            if machine.pending_snapshots.contains(snap) {
                bail!("{name}: snapshot {snap:?} is pending cleanup after an interrupted capture");
            }
            machine
                .snapshots
                .get(snap)
                .cloned()
                .ok_or_else(|| missing_snapshot(name, snap))?
        };
        // Online state is bound to its capture hypervisor, including when
        // it is stored in a frozen generation.
        if let Some(why) = record.hypervisor_refusal(name, snap, m.hypervisor()) {
            return Err(crate::proto::CommandError::conflict(why).into());
        }
        if let Some(g) = record.frozen_in {
            return Err(
                crate::proto::CommandError::conflict(super::worktree::locked_refusal(
                    name,
                    snap,
                    g,
                    "restoring",
                ))
                .into(),
            );
        }

        // Bind any deferred artefact before comparing the snapshot pin.
        self.ensure_pulled(std::slice::from_ref(&name.to_string()), None)
            .await?;
        if let Some(want) = &record.image_digest {
            let current = m.snapshot_pin();
            if Some(want) != current.as_ref() {
                bail!(
                    "\"{name}\": snapshot \"{snap}\" was taken against {want}, but the pinned \
                     artefact is now {} — destroy the machine (clearing its snapshots) or \
                     restore the original pin",
                    current.as_deref().unwrap_or("<not pulled>")
                );
            }
        }
        // Ask the machine itself, before the flush and before any machine of
        // a lab-wide restore is rewound: the records do not know what its
        // disks hold or what its hypervisor can load.
        match record.freeze_point {
            Some(generation) => {
                self.plan_freeze_point_restore(m, snap, generation).await?;
            }
            None => m.check_restore(snap, record.online).await?,
        }
        Ok(record)
    }

    /// Bring a guest restored from an online snapshot back to the host's
    /// time (§7.3): it resumes with the clock it was captured with. Never
    /// fails the restore, which has already happened; a clock that could not
    /// be set is said instead.
    async fn set_clock_after_restore(&self, m: &Arc<dyn Machine>) -> ClockAfterRestore {
        use crate::config::model::Clock;
        match m.clock() {
            Clock::Snapshot => return ClockAfterRestore::Kept,
            Clock::Fixed(_) => return ClockAfterRestore::Fixed,
            Clock::Host => {}
        }
        // An unstamped VM may have a manually installed agent. Give it one
        // handshake, but reserve retries for guests with evidence of an agent.
        let handshake = if m.agent_origin() == AgentOrigin::Image
            && m.sealed_agent_version().is_none()
            && !m.is_agent_up().await
        {
            m.agent().await
        } else {
            m.wait_agent(CLOCK_AGENT_WAIT).await
        };
        let agent = match handshake {
            Ok(agent) => agent,
            Err(e) => {
                return ClockAfterRestore::NotSet(format!("its agent did not answer: {e:#}"));
            }
        };
        match agent
            .set_time(std::time::SystemTime::now(), CLOCK_SET_WAIT)
            .await
        {
            Ok(()) => ClockAfterRestore::Set,
            Err(e) => ClockAfterRestore::NotSet(format!("{e:#}")),
        }
    }

    /// None means an interrupted capture that can be cleaned up. Read the
    /// pending and active markers together, as capture publishes them.
    async fn delete_target(&self, vm_name: &str, snap: &str) -> Result<Option<SnapshotRecord>> {
        let state = self.state.lock().await;
        let machine = state
            .machines
            .get(vm_name)
            .ok_or_else(|| missing_snapshot(vm_name, snap))?;
        let record = machine.snapshots.get(snap);
        if record.is_none() && !machine.pending_snapshots.contains(snap) {
            return Err(missing_snapshot(vm_name, snap).into());
        }
        if self
            .active_captures
            .lock_recover()
            .contains(&(vm_name.to_owned(), snap.to_owned()))
        {
            return Err(crate::proto::CommandError::conflict(format!(
                "{vm_name}: snapshot {snap:?} is still being captured"
            ))
            .into());
        }
        if let Some(g) = record.and_then(|r| r.frozen_in) {
            return Err(
                crate::proto::CommandError::conflict(super::worktree::locked_refusal(
                    vm_name, snap, g, "deleting",
                ))
                .into(),
            );
        }
        Ok(record.cloned())
    }

    /// Delete one machine's snapshot. A locked one refuses (§21.3), and a
    /// freeze point is a record alone: its state is the frozen files', which
    /// nothing deletes but a thaw, and the overlay's empty mark of it (when a
    /// restore left one) goes with it.
    pub async fn delete_snapshot(&self, vm_name: &str, snap: &str) -> Result<()> {
        let _working = self.working(format!("the removal of snapshot `{snap}` of {vm_name}"));
        // Refuse an active capture immediately. After waiting, never apply
        // the request to a replacement snapshot with the same name.
        let target = self.delete_target(vm_name, snap).await?;
        let _reserved = self.starts.hold(vm_name).await;
        let _layout = self.freeze_delete.read().await;
        let m = self
            .machine(vm_name)
            .map_err(|_| missing_snapshot(vm_name, snap))?;
        if self.delete_target(vm_name, snap).await? != target {
            return Err(crate::proto::CommandError::conflict(format!(
                "{vm_name}: snapshot {snap:?} changed while waiting to delete it"
            ))
            .into());
        }
        if target.is_some_and(|r| r.freeze_point.is_some()) {
            for disk in m.disk_paths() {
                let marked = crate::freeze::inspect::disk_facts(&disk)
                    .await?
                    .is_some_and(|f| f.snapshots.iter().any(|s| s.name == snap));
                if marked {
                    crate::template::qimg::snapshot_delete(&disk, snap).await?;
                }
            }
        } else if let Err(error) = m.delete_snapshot(snap).await {
            // A stale record can be cleared when no disk holds the name.
            let missing = error
                .downcast_ref::<crate::proto::CommandError>()
                .is_some_and(|error| error.code == crate::proto::ErrorCode::NotFound);
            if !missing {
                return Err(error);
            }
        }
        let mut state = self.state.lock().await;
        let machine = state.machine_mut(vm_name);
        machine.snapshots.remove(snap);
        let pending = machine.pending_snapshots.remove(snap);
        if let Err(error) = state.save(&self.lab_local) {
            if pending {
                state
                    .machine_mut(vm_name)
                    .pending_snapshots
                    .insert(snap.to_owned());
            }
            return Err(error);
        }
        Ok(())
    }

    pub async fn snapshots(&self, vm_name: &str) -> Result<Value> {
        let machine = self.machine(vm_name)?;
        let hypervisor = machine.hypervisor();
        let description = machine.description_digest();
        let state = self.state.lock().await;
        let snaps = state
            .machines
            .get(vm_name)
            .map(|m| m.snapshots.clone())
            .unwrap_or_default();
        let mut listed = snaps
            .into_iter()
            .map(|(name, r)| {
                let mut entry = json!({
                    "name": name,
                    "online": r.online,
                    "taken_at": r.taken_at,
                    // §21.3: stored in a frozen file, so restore and delete
                    // refuse until `vmlab worktree thaw`.
                    "locked": r.frozen_in.is_some(),
                    "frozen_in": r.frozen_in,
                    "freeze_point": r.freeze_point,
                });
                if let Some(why) = r
                    .hypervisor_refusal(vm_name, &name, hypervisor)
                    .or_else(|| r.description_refusal(vm_name, &name, description.as_deref()))
                {
                    entry["unrestorable"] = Value::String(why);
                }
                entry
            })
            .collect::<Vec<_>>();
        if let Some(machine) = state.machines.get(vm_name) {
            listed.extend(machine.pending_snapshots.iter().map(|name| {
                json!({
                    "name": name, "pending": true,
                    "reason": "interrupted capture, delete to clean up before retrying",
                })
            }));
        }
        Ok(json!(listed))
    }
}

/// How long teardown waits for a machine's exit monitor to settle before
/// removing what the machine was using.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Prevent a delete from clearing the durable intent while capture is active.
struct ActiveCapture<'a> {
    lab: &'a LabRuntime,
    key: (String, String),
}

impl Drop for ActiveCapture<'_> {
    fn drop(&mut self) {
        self.lab.active_captures.lock_recover().remove(&self.key);
    }
}

/// A machine's place in [`LabRuntime::first_boots`], held for as long as its
/// first boot runs and given back on drop, however that run ends.
struct FirstBootClaim {
    lab: Arc<LabRuntime>,
    machine: String,
}

impl FirstBootClaim {
    /// The claim on `machine`'s first boot, or `None` when a run already
    /// holds it.
    fn take(lab: &Arc<LabRuntime>, machine: &str) -> Option<Self> {
        lab.first_boots
            .lock_recover()
            .insert(machine.to_string())
            .then(|| Self {
                lab: lab.clone(),
                machine: machine.to_string(),
            })
    }
}

impl Drop for FirstBootClaim {
    fn drop(&mut self) {
        self.lab.first_boots.lock_recover().remove(&self.machine);
    }
}

enum StartRefresh {
    None,
    Deferred,
    Inline,
}

/// Who runs the agent refresh a machine's readiness waits on (§19.4).
enum OwedRefresh {
    /// The machine's `before_ready`, because nothing in the `up` or
    /// `vm start` that booted it waits on its agent.
    AtHandshake,
    /// The `up` that waits on it, inline; `before_ready` waits for this to
    /// resolve, which it does when that refresh is done or abandoned.
    Inline(tokio::sync::oneshot::Receiver<()>),
}

/// The longest a deferred agent refresh holds its machine unready (§19.4).
/// A backstop only: every step of the refresh carries its own timeout, and
/// together they come to a little over four minutes on a guest that answers
/// none of them. Past this the machine is reported ready on whatever agent
/// answers, and the refresh finishes — or fails — in the background.
const REFRESH_HOLD: Duration = Duration::from_secs(300);

/// How long to wait for a machine's first address before planning its
/// forwards. Grants after this wait are handled by the lease watchers.
const LEASE_WAIT: Duration = Duration::from_secs(60);

/// Wait for one machine to come to rest before deleting its disks.
///
/// Best-effort, and deliberately: a machine that will not settle must not
/// wedge a `destroy` forever. It is announced rather than waited on further,
/// because the removal goes ahead either way.
async fn wait_settled(m: &dyn Machine) {
    if let Err(e) = m.wait_state(PowerState::Stopped, SETTLE_TIMEOUT).await {
        tracing::warn!("{e} — tearing it down anyway");
    }
}

/// The lab runtime as the narrow interface a machine boots against.
///
/// Everything here is lab-level work a machine cannot do for itself — reaching
/// the fabric, the event log, the shared-folder server. Nothing here knows
/// what kind of machine is asking.
#[async_trait::async_trait]
impl crate::labd::machine::LabServices for LabRuntime {
    async fn record_hypervisor(
        &self,
        machine: &str,
        kind: crate::config::hypervisor::HypervisorKind,
        migrating: bool,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        let mut state = self.state.lock().await;
        let previous = state.machine_mut(machine).hypervisor;
        if previous == Some(kind) {
            return Ok(());
        }
        state.machine_mut(machine).hypervisor = Some(kind);
        if let Err(error) = state.save(&self.lab_local) {
            state.machine_mut(machine).hypervisor = previous;
            return Err(error);
        }
        drop(state);
        if migrating {
            let line = format!("info: {machine}: migrated from QEMU to vmlab-hv\n");
            match output {
                Some(output) => output(line),
                None => daemon_log(machine)(line),
            }
        }
        Ok(())
    }

    fn events(&self) -> &Arc<EventLog> {
        &self.events
    }

    async fn ensure_pulled(&self, machine: &str) -> Result<()> {
        // The inherent `ensure_pulled` needs `Arc<Self>` — it spawns
        // cancellable download tasks that outlive the call — which a `&self`
        // trait method cannot produce; hence [`LabRuntime::arc`].
        self.arc().ensure_pulled(&[machine.to_string()], None).await
    }

    fn fallback_hello(&self) -> bool {
        self.fallback_hello
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    async fn ensure_shares(&self) {
        let quiet: crate::scripting::OutputSink = Arc::new(|_| {});
        self.arc().ensure_smb(&quiet, None).await;
    }

    async fn attach_nics(
        &self,
        machine: &dyn Machine,
    ) -> Result<Vec<crate::net::fastpath::NicAttachment>> {
        let nics = machine.nics();
        let macs = machine.macs();
        if macs.len() < nics.len() {
            let i = macs.len();
            bail!("{}: no persisted MAC for nic {i}", machine.name());
        }
        self.network
            .lock()
            .await
            .attach_nics(
                nics,
                &macs[..nics.len()],
                |i| machine.nic_sock(i),
                machine.takes_tap_fds(),
                machine.net_framing(),
            )
            .await
    }

    async fn before_resume(&self, machine: &str) -> Result<()> {
        // A `--record` armed for this boot attaches now, while the CPUs are
        // still paused, so the video starts at the firmware's first frame.
        self.record_at_resume(machine).await
    }

    async fn before_ready(&self, machine: &str) {
        // An agent refresh `up` or `vm start` deferred because nothing waited
        // on this machine (§19.4). Held here, not run beside readiness: the
        // refresh restarts the agent, and a caller let in by `ready` would
        // land on the channel as it closes.
        self.run_deferred_refresh(machine).await;
    }

    async fn machine_ready(&self, machine: &str) {
        let scope = [machine.to_string()];
        let mut observed = self.forward_observations(&scope).await;
        // Give a machine with valid forward targets time for its first
        // address. Each forward still needs its own segment's address.
        let targets = self.forward_plan_without_leases(&scope).missing_leases;
        if !targets.is_empty() && observed.leases.is_empty() {
            let mut grants = Vec::new();
            if let Ok(m) = self.machine(machine) {
                let net = self.network.lock().await;
                for nic in m.nics() {
                    if let Some(server) = net
                        .segments
                        .get(nic_segment_name(nic))
                        .and_then(|seg| seg.gateway.as_ref())
                        .and_then(|g| g.dhcp_server())
                    {
                        grants.push(server.lock_recover().watch_grants());
                    }
                }
            }
            let deadline = tokio::time::Instant::now() + LEASE_WAIT;
            while tokio::time::Instant::now() < deadline {
                // Subscribe before reading again so a grant during the
                // observation can wake us. Poll for static/global addresses.
                let Ok(current) =
                    tokio::time::timeout_at(deadline, self.forward_observations(&scope)).await
                else {
                    break;
                };
                observed = current;
                if !observed.leases.is_empty() {
                    break;
                }
                let retry_at = deadline.min(tokio::time::Instant::now() + Duration::from_secs(1));
                tokio::select! {
                    _ = tokio::time::sleep_until(retry_at) => {}
                    _ = async {
                        let changes: Vec<_> = grants.iter_mut().map(|rx| Box::pin(rx.changed())).collect();
                        let _ = futures::future::select_all(changes).await;
                    }, if !grants.is_empty() => {}
                }
            }
        }
        // `up` may have returned before this machine took its lease, so a
        // shifted port is announced here too; `status` and the
        // `forward.installed` event carry it either way (§21.7).
        for line in self.install_observed_forwards(&scope, observed, true).await {
            tracing::info!("{line}");
        }
    }

    async fn smb_mount_plan(
        &self,
        machine: &str,
        os: crate::smb::OsHint,
        report: &MountReport,
    ) -> Vec<crate::smb::MountStep> {
        let current = self.smb.lock().await;
        let Some(smb) = current.as_ref() else {
            return Vec::new();
        };
        if let Some(shares) = smb.deferred.get(machine) {
            for share in shares {
                report.gave_up(
                    Some(share),
                    "reload kept the previous SMB exports while a machine was running. \
                     Run `vmlab down`, then `vmlab up` to serve this share",
                );
            }
        }
        smb.servers.mount_plan(machine, os)
    }
}

/// Delete a directory tree off the runtime. A lab's clones are tens of GB of
/// qcow2; doing this inline froze the daemon's whole reactor — the network
/// fabric, QMP and agent channels, and the protocol server with it — for as
/// long as the unlink took. Missing is success.
async fn remove_tree(dir: &std::path::Path) -> Result<()> {
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if !dir.exists() {
            return Ok(());
        }
        std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))
    })
    .await
    .map_err(|e| anyhow!("remove task: {e}"))?
}

/// Cross-host trunk state per global segment name, from the supervisor's
/// `global.list` (PRD §9.2). `None` = supervisor unreachable; used by
/// [`LabRuntime::status`] to report `peer_connected` per segment.
async fn fetch_global_peer_states() -> Option<std::collections::HashMap<String, bool>> {
    let client = crate::proto::client::SupClient::connect(&crate::paths::supervisor_socket())
        .await
        .ok()?;
    let list = client
        .send(crate::proto::SupRequest::GlobalList {})
        .await
        .ok()?;
    Some(
        list.as_array()?
            .iter()
            .filter_map(|e| {
                Some((
                    e["name"].as_str()?.to_string(),
                    e["peer_connected"].as_bool().unwrap_or(false),
                ))
            })
            .collect(),
    )
}

/// Who says which address a NIC holds on a segment, when its guest reports
/// one (docs/reviews/containers.md F1): the lab segment's own DHCP server, or
/// for a global segment the supervisor's, asked through `global.lease`. A
/// segment with neither (no DHCP) has none, and the report stands, as a
/// frame from that NIC does.
enum LeaseAuthority {
    Local(Arc<std::sync::Mutex<crate::net::dhcp::DhcpServer>>),
    Global {
        supervisor: PathBuf,
        /// The name the supervisor knows the segment by (§21.4).
        name: String,
    },
}

impl LeaseAuthority {
    fn of(net: &LabNetwork, seg: &super::network::SegmentNet) -> Option<Self> {
        if seg.global {
            return Some(Self::Global {
                supervisor: net.supervisor_socket(),
                name: seg.global_name.clone(),
            });
        }
        Some(Self::Local(seg.gateway.as_ref()?.dhcp_server()?))
    }

    /// The address the NIC `mac` holds when its guest says `claimed`:
    /// `Ok(None)` for a claim to refuse, an error when the supervisor cannot
    /// say, which vouches for nothing either.
    async fn address(
        &self,
        mac: crate::config::model::MacAddr,
        claimed: Option<std::net::Ipv4Addr>,
    ) -> Result<Option<std::net::Ipv4Addr>> {
        match self {
            Self::Local(server) => {
                let server = server.lock_recover();
                Ok(match claimed {
                    Some(ip) => server.vouched(mac, ip),
                    None => server.granted_lease(mac),
                })
            }
            Self::Global { supervisor, name } => {
                super::network::global_lease(supervisor, name, mac, claimed).await
            }
        }
    }
}

/// The operations a daemon has under way that its machines' states do not
/// show, each as a phrase to follow "is busy with". A boot verb reads them
/// from `status` before it replaces the daemon: an offline restore, a freeze
/// or the clone at the head of an `up` runs on stopped machines, and a daemon
/// ended in the middle of one leaves disks half rewound or half rebased.
#[derive(Default)]
struct WorkInFlight {
    next: u64,
    held: std::collections::BTreeMap<u64, String>,
}

/// One operation in [`LabRuntime::work`], there until this is dropped: when
/// the operation returns, fails, or is dropped where it waited.
pub(crate) struct Working<'a> {
    work: &'a std::sync::Mutex<WorkInFlight>,
    id: u64,
}

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.work.lock_recover().held.remove(&self.id);
    }
}

/// The machines one `up` is bringing up, held in [`LabRuntime::ups`] until
/// that `up` ends, however it ends.
struct UpInFlight<'a> {
    ups: &'a std::sync::Mutex<HashMap<String, usize>>,
    machines: Vec<String>,
}

impl<'a> UpInFlight<'a> {
    fn over(ups: &'a std::sync::Mutex<HashMap<String, usize>>, machines: &[String]) -> Self {
        let mut held = ups.lock_recover();
        for machine in machines {
            *held.entry(machine.clone()).or_default() += 1;
        }
        Self {
            ups,
            machines: machines.to_vec(),
        }
    }
}

impl Drop for UpInFlight<'_> {
    fn drop(&mut self) {
        let mut held = self.ups.lock_recover();
        for machine in &self.machines {
            if let Some(count) = held.get_mut(machine) {
                *count -= 1;
                if *count == 0 {
                    held.remove(machine);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::labd::machine::{Capabilities, LabServices, MachineKind, MachineStatus};
    use crate::labd::usb::Reservation;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

    /// The property ADR-0002 exists to hold, checked against the source rather
    /// than asserted in a comment.
    ///
    /// The last time this was a comment ("`start` and `restore` … are the only
    /// places left that know a machine's kind") it decayed to seven further
    /// branches before anyone noticed. Orchestration addresses machines through
    /// [`Machine`]; when it needs to know *what a machine can do* it probes a
    /// capability. Asking *what kind it is* is how the duplication came back.
    ///
    /// Reaching a concrete type counts: `if let Ok(vm) = self.vm(n)` decides by
    /// kind just as surely as a match does.
    ///
    /// Two exemptions, both explicit and greppable in the source:
    /// `LabRuntime::vm`/`container` themselves, between `BEGIN`/`END
    /// kind-aware accessors` markers — they exist *to* reject the other kind's
    /// name; and single statements preceded by a `// kind-aware:` comment
    /// giving the reason, for the deferred-pull paths that must reach a
    /// concrete type to bind the artefact they just downloaded. Neither
    /// decides *behaviour* by kind.
    #[test]
    fn orchestration_never_branches_on_machine_kind() {
        let source = include_str!("lab.rs");
        let body = &source[..source
            .find("#[cfg(test)]\nmod tests {")
            .expect("this test module")];
        // One explicit, greppable exemption — see the block it delimits.
        let (before, rest) = body
            .split_once("// ---- BEGIN kind-aware accessors")
            .expect("the exemption markers");
        let (_, after) = rest
            .split_once("// ---- END kind-aware accessors")
            .expect("the exemption end marker");
        let scanned = format!("{before}{after}");
        // Isolated statements that must reach a concrete type to bind an
        // artefact they just downloaded carry a `kind-aware:` marker on the
        // line above, with the reason. Skip those.
        let scanned: String = scanned
            .lines()
            .scan(false, |exempt_next, line| {
                let exempt = *exempt_next;
                *exempt_next = line.contains("// kind-aware:") || (exempt && line.contains("//"));
                Some(if exempt { "" } else { line })
            })
            .collect::<Vec<_>>()
            .join("\n");
        let banned = [
            // A match or comparison on the reported kind.
            "MachineKind::",
            // "is this name a container?" — the shape every one of the seven
            // branches took.
            "containers.contains_key",
            "vms.contains_key",
            "containers.get(",
            "vms.get(",
            // Reaching a concrete type *is* a kind branch: `if let Ok(vm) =
            // self.vm(n)` decides by kind just as surely as a match does, and
            // that is exactly how the `pre_provision` hook stayed VM-only
            // through the first draft of this test.
            "self.vm(",
            "self.container(",
            "me.vm(",
            "me.container(",
        ];
        let offenders: Vec<(usize, &str, &str)> = scanned
            .lines()
            .enumerate()
            .flat_map(|(i, line)| {
                banned
                    .iter()
                    .filter(move |b| line.contains(**b))
                    .map(move |b| (i + 1, *b, line.trim()))
            })
            .collect();
        assert!(
            offenders.is_empty(),
            "the lab runtime branches on machine kind again — express the difference \
             as a capability on `Machine`, or as implementation behind it (ADR-0002):\n{}",
            offenders
                .iter()
                .map(|(n, b, l)| format!("  src/labd/lab.rs:{n}: {b} in `{l}`"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    // ---- machine doubles -----------------------------------------------------

    /// A machine that boots instantly and records what happened to it, so
    /// wave ordering, readiness gating and teardown can be driven without a
    /// hypervisor, a template or a network.
    struct FakeMachine {
        name: String,
        resets: Arc<super::super::hypervisor::GuestResets>,
        binaries: Vec<String>,
        kind: MachineKind,
        ready_timeout: Duration,
        /// How long `start` takes, so a wave's overlap is observable.
        boot: Duration,
        /// How long after `start` returns this machine reports ready.
        settle: Duration,
        state: tokio::sync::RwLock<PowerState>,
        /// The agent has answered — set just before the lab's `before_ready`
        /// runs, as both real adapters do.
        agent_up: tokio::sync::RwLock<bool>,
        ready: tokio::sync::RwLock<bool>,
        starts: AtomicU32,
        stops: AtomicU32,
        /// Global order of events, shared by every machine in the lab.
        log: Arc<Mutex<Vec<String>>>,
        seq: Arc<AtomicUsize>,
        dir: PathBuf,
        /// A guest agent answering on this machine's behalf, for the
        /// questions that are about what the agent said (§19.4). `None` — the
        /// usual case for a double — is a machine with no agent at all.
        agent: Option<super::super::vm_agent::AgentHandle>,
        agent_stamped: bool,
        /// A first-boot script still to run; until it has, the machine is
        /// not ready, as a real one is not (§6.1).
        first_boot: std::sync::Mutex<Option<String>>,
        /// The NICs this double sits on, their hardware addresses, and the
        /// address its guest claims on each: what a real machine's agent
        /// reports, which the guest writes. Empty for a double off the
        /// network.
        nics: Vec<crate::config::model::Nic>,
        macs: Vec<crate::config::model::MacAddr>,
        claims: Vec<Option<String>>,
        on_guest_ips: std::sync::OnceLock<GuestIpHook>,
        smb_gateway: Mutex<Option<std::net::Ipv4Addr>>,
        /// A share "data" that takes this long to mount once the machine is
        /// ready, under the same wait for readiness a VM's mount task makes.
        mount: Option<Duration>,
        /// A share "data" whose mount step fails on every attempt, run by
        /// the real retry loop; counts the attempts.
        failing_mount: Option<Arc<AtomicU32>>,
        /// Snapshots it takes are online ones (RAM included).
        online_snapshots: bool,
        snapshot_failure: bool,
        snapshot_refused: bool,
        snapshot_cleanup_failure: bool,
        snapshot_missing: bool,
        clock: crate::config::model::Clock,
        /// What `boot_id` answers, in turn; the last answer repeats. Empty is
        /// a machine with no boot identity to read.
        boot_ids: std::sync::Mutex<Vec<Result<&'static str, &'static str>>>,
        /// Host USB devices it holds, when it is a VM booted with
        /// `usb = true`; `None` keeps the trait's refusal.
        usb: Option<std::sync::Mutex<Vec<(crate::usb::Attachment, Reservation)>>>,
        /// The hypervisor refuses each detach and keeps the device.
        usb_detach_fails: AtomicBool,
        usb_deleted: AtomicBool,
        /// A display whose VNC socket is a fake RFB server, for the console
        /// recording tests (§11.1); `None` is a machine with no display.
        display: Option<Arc<FakeDisplayHost>>,
        /// Stop inside `start`, before the machine leaves `Stopped`, until
        /// the test lets it go: the window in which a real adapter has no
        /// emulator yet and a stop finds nothing to stop.
        hold_start: Option<Hold>,
        /// Stop inside `start` once the machine is `Starting`, until the
        /// test lets it go: the seconds a real adapter spends on its disks,
        /// its helpers and its hypervisor.
        hold_starting: Option<Hold>,
        /// Stop inside `start` until the test lets it go, and then fail it.
        fail_start: Option<Hold>,
        /// Stop inside the first `stop` until the test lets it go.
        hold_first_stop: Option<Hold>,
        stop_failure: bool,
        /// Stop inside `wait_state`, once the machine has settled, until the
        /// test lets it go: the gap between a destroy's stop and its removal.
        hold_settle: Option<Hold>,
        /// Stop inside `restore` until the test lets it go.
        hold_restore: Option<HeldRestore>,
        hold_capture: Option<Hold>,
        /// Why this machine cannot restore, as a real one finds out from its
        /// own disks and hypervisor: said when asked, and again by a
        /// `restore` that was not asked first.
        restore_refused: Option<&'static str>,
        /// Why the load itself fails, which no question asked before can
        /// find out.
        load_fails: Option<&'static str>,
        /// `start` makes `disk0.qcow2`, as a real machine makes its clone.
        makes_disk: bool,
    }

    type GuestIpHook = Box<dyn Fn(&mut [Option<String>]) + Send + Sync>;

    /// A point a double stops at until the test lets it go, so a test orders
    /// two operations by events and never by a clock.
    #[derive(Clone)]
    struct Hold {
        reached: Arc<tokio::sync::Semaphore>,
        go: Arc<tokio::sync::Semaphore>,
    }

    impl Hold {
        fn new() -> Self {
            Self {
                reached: Arc::new(tokio::sync::Semaphore::new(0)),
                go: Arc::new(tokio::sync::Semaphore::new(0)),
            }
        }
        /// The double's side: say it got here, then wait to be let go.
        async fn pass(&self) {
            self.reached.add_permits(1);
            self.go.acquire().await.expect("hold").forget();
        }
        /// The test's side: wait until the double got here.
        async fn reached(&self) {
            self.reached.acquire().await.expect("hold").forget();
        }
        fn release(&self) {
            self.go.add_permits(1);
        }
    }

    /// A [`Hold`] inside a double's `restore`, which also says how the
    /// restore left it: by returning, or by being dropped where it waited.
    #[derive(Clone)]
    struct HeldRestore {
        hold: Hold,
        returned: Arc<std::sync::atomic::AtomicBool>,
        left: Arc<tokio::sync::Semaphore>,
    }

    impl HeldRestore {
        fn new() -> Self {
            Self {
                hold: Hold::new(),
                returned: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                left: Arc::new(tokio::sync::Semaphore::new(0)),
            }
        }
        /// The double's side.
        async fn pass(&self) {
            struct Left(Arc<tokio::sync::Semaphore>);
            impl Drop for Left {
                fn drop(&mut self) {
                    self.0.add_permits(1);
                }
            }
            let _left = Left(self.left.clone());
            self.hold.pass().await;
            self.returned.store(true, Ordering::SeqCst);
        }
        /// The test's side: wait until the restore is over, and say whether
        /// it ran to its end.
        async fn returned(&self) -> bool {
            self.left.acquire().await.expect("hold").forget();
            self.returned.load(Ordering::SeqCst)
        }
    }

    /// Let every task that can run do so, as far as it gets without the
    /// test's help. No clock: a task that is still blocked afterwards is
    /// blocked on something only the test releases.
    async fn run_until_stalled() {
        for _ in 0..2000 {
            tokio::task::yield_now().await;
        }
    }

    /// What a displayed double tells its [`Display`]: a VNC socket (a fake
    /// server's) and an input tap. Its input and frames capabilities are
    /// never reached.
    struct FakeDisplayHost {
        name: String,
        vnc: PathBuf,
        tap: Arc<crate::record::InputTap>,
    }

    #[async_trait::async_trait]
    impl super::super::display::DisplayHost for FakeDisplayHost {
        fn name(&self) -> &str {
            &self.name
        }
        async fn input(&self) -> Result<Arc<dyn super::super::hypervisor::Input>> {
            Err(anyhow!("fake display has no input capability"))
        }
        async fn frames(&self) -> Result<Arc<dyn super::super::hypervisor::Frames>> {
            Err(anyhow!("fake display has no frames capability"))
        }
        fn vnc_sock(&self) -> PathBuf {
            self.vnc.clone()
        }
        fn input_transport(&self) -> crate::profiles::InputTransport {
            crate::profiles::InputTransport::Vnc
        }
        fn gl_display(&self) -> bool {
            false
        }
        fn input_tap(&self) -> Arc<crate::record::InputTap> {
            self.tap.clone()
        }
    }

    impl FakeMachine {
        /// A VM double with a display served by the fake RFB server at `vnc`.
        fn displayed(name: &str, shared: &Shared, vnc: &std::path::Path) -> Arc<Self> {
            let mut m =
                Arc::into_inner(Self::new(name, MachineKind::Vm, shared)).expect("sole owner");
            m.display = Some(Arc::new(FakeDisplayHost {
                name: name.to_string(),
                vnc: vnc.to_path_buf(),
                tap: Arc::default(),
            }));
            Arc::new(m)
        }

        fn new(name: &str, kind: MachineKind, shared: &Shared) -> Arc<Self> {
            Arc::new(Self {
                name: name.to_string(),
                binaries: vec!["sh".to_string()],
                kind,
                ready_timeout: Duration::from_secs(300),
                resets: Arc::default(),
                boot: Duration::from_millis(0),
                settle: Duration::from_millis(0),
                state: tokio::sync::RwLock::new(PowerState::Stopped),
                agent_up: tokio::sync::RwLock::new(false),
                ready: tokio::sync::RwLock::new(false),
                starts: AtomicU32::new(0),
                stops: AtomicU32::new(0),
                log: shared.log.clone(),
                seq: shared.seq.clone(),
                dir: shared.dir.join(name),
                agent: None,
                agent_stamped: true,
                first_boot: std::sync::Mutex::new(None),
                nics: Vec::new(),
                macs: Vec::new(),
                claims: Vec::new(),
                on_guest_ips: std::sync::OnceLock::new(),
                smb_gateway: Mutex::new(None),
                mount: None,
                failing_mount: None,
                online_snapshots: false,
                snapshot_failure: false,
                snapshot_refused: false,
                snapshot_cleanup_failure: false,
                snapshot_missing: false,
                usb_detach_fails: AtomicBool::new(false),
                usb_deleted: AtomicBool::new(false),
                clock: crate::config::model::Clock::Host,
                boot_ids: std::sync::Mutex::new(Vec::new()),
                usb: None,
                display: None,
                hold_start: None,
                hold_starting: None,
                fail_start: None,
                hold_first_stop: None,
                stop_failure: false,
                hold_settle: None,
                hold_restore: None,
                hold_capture: None,
                restore_refused: None,
                load_fails: None,
                makes_disk: false,
            })
        }

        /// A container double with a disk, held at one of its two points.
        fn held(
            name: &str,
            shared: &Shared,
            start: Option<&Hold>,
            settle: Option<&Hold>,
        ) -> Arc<Self> {
            let mut m = Arc::into_inner(Self::new(name, MachineKind::Container, shared))
                .expect("sole owner");
            m.hold_start = start.cloned();
            m.hold_settle = settle.cloned();
            m.makes_disk = true;
            Arc::new(m)
        }

        /// A container double changed by `with` before it is shared.
        fn with(name: &str, shared: &Shared, with: impl FnOnce(&mut Self)) -> Arc<Self> {
            let mut m = Arc::into_inner(Self::new(name, MachineKind::Container, shared))
                .expect("sole owner");
            with(&mut m);
            Arc::new(m)
        }

        /// A container double on the network: `nics` from the lab file, one
        /// hardware address, and the address its guest claims to carry.
        fn networked(
            name: &str,
            shared: &Shared,
            nics: &[crate::config::model::Nic],
            mac: crate::config::model::MacAddr,
            claim: &str,
        ) -> Arc<Self> {
            let mut m = Arc::into_inner(Self::new(name, MachineKind::Container, shared))
                .expect("sole owner");
            m.nics = nics.to_vec();
            m.macs = vec![mac];
            m.claims = vec![Some(claim.to_string())];
            Arc::new(m)
        }

        /// [`Self::networked`] with a hardware address and a claimed address
        /// for each NIC, in NIC order.
        fn multi_networked(
            name: &str,
            shared: &Shared,
            nics: &[crate::config::model::Nic],
            macs: &[crate::config::model::MacAddr],
            claims: &[&str],
        ) -> Arc<Self> {
            let mut m = Arc::into_inner(Self::new(name, MachineKind::Container, shared))
                .expect("sole owner");
            m.nics = nics.to_vec();
            m.macs = macs.to_vec();
            m.claims = claims.iter().map(|c| Some(c.to_string())).collect();
            Arc::new(m)
        }

        /// A running VM double with a USB controller.
        fn usb_vm(name: &str, shared: &Shared) -> Arc<Self> {
            let mut m =
                Arc::into_inner(Self::new(name, MachineKind::Vm, shared)).expect("sole owner");
            m.usb = Some(std::sync::Mutex::new(Vec::new()));
            *m.state.get_mut() = PowerState::Running;
            Arc::new(m)
        }

        /// A running double whose snapshots are online, declaring `clock`.
        fn clocked(name: &str, shared: &Shared, clock: crate::config::model::Clock) -> Arc<Self> {
            let mut m =
                Arc::into_inner(Self::new(name, MachineKind::Vm, shared)).expect("sole owner");
            m.online_snapshots = true;
            m.clock = clock;
            Arc::new(m)
        }

        /// A double with a share that takes `mount` to mount, a readiness
        /// budget of `ready_timeout`, and optionally a first-boot script.
        fn sharing(
            name: &str,
            shared: &Shared,
            mount: Duration,
            ready_timeout: Duration,
            first_boot: Option<&str>,
        ) -> Arc<Self> {
            let mut m =
                Arc::into_inner(Self::new(name, MachineKind::Vm, shared)).expect("sole owner");
            m.mount = Some(mount);
            m.ready_timeout = ready_timeout;
            m.first_boot = std::sync::Mutex::new(first_boot.map(str::to_string));
            Arc::new(m)
        }

        /// A double whose share "data" never mounts: every attempt of its
        /// step fails, under the real retry loop, and is counted in `calls`.
        fn failing_mount(name: &str, shared: &Shared, calls: Arc<AtomicU32>) -> Arc<Self> {
            let mut m =
                Arc::into_inner(Self::new(name, MachineKind::Vm, shared)).expect("sole owner");
            m.failing_mount = Some(calls);
            Arc::new(m)
        }

        /// A double that starts but never reports ready — the guest of an
        /// installer-driven build, which cannot answer a handshake until the
        /// provision that installs the OS has run.
        fn never_ready(name: &str, kind: MachineKind, shared: &Shared) -> Arc<Self> {
            let mut m = Arc::into_inner(Self::new(name, kind, shared)).expect("sole owner");
            m.settle = Duration::from_secs(86_400);
            Arc::new(m)
        }

        async fn note(&self, what: &str) {
            let n = self.seq.fetch_add(1, Ordering::SeqCst);
            self.log
                .lock()
                .await
                .push(format!("{n}:{}:{what}", self.name));
        }
    }

    #[derive(Clone)]
    struct Shared {
        log: Arc<Mutex<Vec<String>>>,
        seq: Arc<AtomicUsize>,
        dir: PathBuf,
    }

    #[async_trait::async_trait]
    impl Machine for FakeMachine {
        fn as_machine(&self) -> &dyn Machine {
            self
        }
        fn name(&self) -> &str {
            &self.name
        }
        fn kind(&self) -> MachineKind {
            self.kind
        }
        fn arch(&self) -> String {
            "x86_64".into()
        }
        fn guest_os(&self) -> super::super::guest_os::GuestOs {
            super::super::guest_os::GuestOs::Linux
        }
        /// A double runs no guest, so it names no profile and anything
        /// resolved through one lands on its floor.
        fn profile(&self) -> Option<String> {
            None
        }
        fn nics(&self) -> &[crate::config::model::Nic] {
            &self.nics
        }
        fn macs(&self) -> &[crate::config::model::MacAddr] {
            &self.macs
        }
        async fn smb_ready(&self, gateway: std::net::Ipv4Addr, _: &str, _: &str) {
            *self.smb_gateway.lock().await = Some(gateway);
        }
        /// What the guest says its NICs carry. A double off the network
        /// answers as a machine with no agent does.
        async fn guest_ips(&self) -> Result<Vec<Option<String>>> {
            if !self.claims.is_empty() {
                let mut claims = self.claims.clone();
                if let Some(on_guest_ips) = self.on_guest_ips.get() {
                    on_guest_ips(&mut claims);
                }
                return Ok(claims);
            }
            let agent = self.agent().await?;
            let ifaces = agent.net_interfaces(Duration::from_secs(5)).await?;
            let macs: Vec<String> = self.macs.iter().map(ToString::to_string).collect();
            Ok(super::super::vm_agent::ipv4_by_mac(&ifaces, &macs))
        }
        fn logins(&self) -> Vec<crate::config::model::Login> {
            Vec::new()
        }
        fn term_session_sock(&self, _id: u32) -> PathBuf {
            self.dir.join("term.sock")
        }
        fn nic_sock(&self, i: usize) -> PathBuf {
            self.dir.join(format!("nic{i}.sock"))
        }
        /// A double has no host behind it, and no shares to place either.
        fn virtiofsd(&self) -> Option<crate::qemu::virtiofsd::Virtiofsd> {
            None
        }
        fn event_subject(&self) -> &'static str {
            match self.kind {
                MachineKind::Vm => "vm",
                MachineKind::Container => "container",
            }
        }
        fn local_dir(&self) -> &std::path::Path {
            &self.dir
        }
        fn run_dir(&self) -> &std::path::Path {
            &self.dir
        }
        fn disk_paths(&self) -> Vec<PathBuf> {
            vec![self.dir.join("disk0.qcow2")]
        }
        fn required_binaries(&self) -> Vec<String> {
            // Something every host running the test suite has, so preflight is
            // exercised rather than skipped.
            self.binaries.clone()
        }
        fn ready_timeout(&self) -> Duration {
            self.ready_timeout
        }

        async fn reset_watch(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
            Some(self.resets.subscribe())
        }
        async fn reboot_guest(
            &self,
        ) -> Result<Option<Arc<super::super::hypervisor::RebootRequest>>> {
            let request = self.resets.request();
            let resets = self.resets.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                resets.observe();
            });
            Ok(Some(request))
        }

        async fn state(&self) -> PowerState {
            *self.state.read().await
        }
        async fn is_ready(&self) -> bool {
            *self.ready.read().await && self.first_boot.lock().unwrap().is_none()
        }
        fn pending_first_boot(&self) -> Option<super::super::machine::FirstBootProvision> {
            let source = self.first_boot.lock().unwrap().clone()?;
            Some(super::super::machine::FirstBootProvision {
                template: "t".into(),
                script: crate::scripting::EmbeddedWscript {
                    source,
                    surface_version: Some(crate::scripting::WSCRIPT_SURFACE_VERSION),
                },
            })
        }
        async fn first_boot_done(&self) -> Result<()> {
            *self.first_boot.lock().unwrap() = None;
            Ok(())
        }
        async fn mount_shares(
            self: Arc<Self>,
            _lab: Arc<dyn LabServices>,
            report: Arc<MountReport>,
        ) {
            if let Some(calls) = self.failing_mount.clone() {
                let retry = crate::smb::steps::RetryPolicy::MOUNT;
                report.planned(["data"], &[], retry.deadline);
                report.require_for_provisioning("data");
                if self.wait_ready(self.ready_timeout).await.is_err() {
                    report.abandoned("the guest never became ready");
                    return;
                }
                report.ready();
                let plan = crate::smb::steps::MountPlan {
                    steps: vec![crate::smb::MountStep {
                        os_hint: crate::smb::OsHint::Windows,
                        command: "net".into(),
                        args: vec!["use".into()],
                        share: Some("data".into()),
                        refused_exit: None,
                        secret: None,
                    }],
                    retry,
                    unsupported: Vec::new(),
                };
                super::super::mount_retry::run_plan(
                    &self.name,
                    &plan,
                    &report,
                    |_argv, _stdin, _timeout| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        async {
                            Ok(super::super::mount_retry::Exited {
                                exit_code: 32,
                                stderr: "Access is denied.\n".into(),
                            })
                        }
                    },
                    |_| {},
                )
                .await;
                return;
            }
            let Some(mount) = self.mount else { return };
            report.planned(
                ["data"],
                &[],
                crate::smb::steps::RetryPolicy::MOUNT.deadline,
            );
            if self.wait_ready(self.ready_timeout).await.is_err() {
                report.abandoned("the guest never became ready");
                return;
            }
            report.ready();
            tokio::time::sleep(mount).await;
            self.note("mounted").await;
            report.mounted("data");
        }
        async fn stop(&self, _force: bool) -> Result<()> {
            let earlier = self.stops.fetch_add(1, Ordering::SeqCst);
            if earlier == 0
                && let Some(hold) = &self.hold_first_stop
            {
                hold.pass().await;
            }
            self.note("stop").await;
            if self.stop_failure {
                bail!("injected stop failure");
            }
            *self.state.write().await = PowerState::Stopped;
            *self.agent_up.write().await = false;
            *self.ready.write().await = false;
            Ok(())
        }

        async fn wait_state(&self, want: PowerState, timeout: Duration) -> Result<()> {
            if let Some(hold) = &self.hold_settle {
                hold.pass().await;
            }
            let deadline = tokio::time::Instant::now() + timeout;
            while self.state().await != want {
                if tokio::time::Instant::now() > deadline {
                    bail!("{}: not {want:?} after {timeout:?}", self.name);
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Ok(())
        }

        /// Readiness the way both adapters give it: the agent answers, the
        /// lab's `before_ready` settles what it owes the boot, then ready.
        async fn start(
            self: Arc<Self>,
            lab: Arc<dyn LabServices>,
            _output: Option<&crate::scripting::OutputSink>,
        ) -> Result<()> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            self.note("start").await;
            if let Some(hold) = &self.hold_start {
                hold.pass().await;
            }
            if let Some(hold) = &self.fail_start {
                hold.pass().await;
                bail!("{}: the hypervisor refused it", self.name);
            }
            if self.makes_disk {
                std::fs::create_dir_all(&self.dir)?;
                std::fs::write(self.dir.join("disk0.qcow2"), b"disk")?;
            }
            *self.state.write().await = PowerState::Starting;
            if let Some(hold) = &self.hold_starting {
                hold.pass().await;
            }
            tokio::time::sleep(self.boot).await;
            // The paused window a real VM offers before its CPUs run (D20).
            if let Err(e) = lab.before_resume(&self.name).await {
                *self.state.write().await = PowerState::Stopped;
                return Err(e);
            }
            let recording = self.display.as_ref().is_some_and(|d| d.tap.attached());
            self.note(&format!("resume:recording={recording}")).await;
            *self.state.write().await = PowerState::Running;
            let me = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(me.settle).await;
                *me.agent_up.write().await = true;
                lab.before_ready(&me.name).await;
                *me.ready.write().await = true;
                me.note("ready").await;
            });
            Ok(())
        }

        async fn restore(
            self: Arc<Self>,
            _lab: Arc<dyn LabServices>,
            snap: &str,
            _online: bool,
        ) -> Result<()> {
            self.note(&format!("restore:{snap}")).await;
            if let Some(why) = self.restore_refused {
                bail!("{}: {why}", self.name);
            }
            if let Some(held) = &self.hold_restore {
                held.pass().await;
            }
            if let Some(why) = self.load_fails {
                bail!("{}: {why}", self.name);
            }
            Ok(())
        }

        /// Loads as `restore` does and leaves the guest paused.
        async fn restore_paused(
            self: Arc<Self>,
            lab: Arc<dyn LabServices>,
            snap: &str,
        ) -> Result<bool> {
            Arc::clone(&self).restore(lab, snap, true).await?;
            Ok(true)
        }

        async fn resume_restored(self: Arc<Self>, _lab: Arc<dyn LabServices>) -> Result<()> {
            self.note("run").await;
            Ok(())
        }

        async fn check_restore(&self, _snap: &str, _online: bool) -> Result<()> {
            match self.restore_refused {
                Some(why) => bail!("{}: {why}", self.name),
                None => Ok(()),
            }
        }

        fn display(self: Arc<Self>) -> Option<super::super::display::Display> {
            let host = self.display.as_ref()?.clone();
            Some(super::super::display::Display::new(host))
        }

        /// A VM double seals an agent, as a template built with one does; a
        /// container double's agent ships with the host, as a real one's.
        fn sealed_agent_version(&self) -> Option<String> {
            (self.kind == MachineKind::Vm && self.agent_stamped).then(|| "agent=sealed".to_string())
        }
        fn agent_origin(&self) -> crate::labd::machine::AgentOrigin {
            match self.kind {
                MachineKind::Vm => crate::labd::machine::AgentOrigin::Image,
                MachineKind::Container => crate::labd::machine::AgentOrigin::HostAsset,
            }
        }
        async fn agent(&self) -> Result<super::super::vm_agent::AgentHandle> {
            if !self.agent_stamped && self.agent.is_none() {
                return Err(super::super::machine::AgentUnavailable::Handshake {
                    machine: self.name.clone(),
                    message: "no agent in an unstamped template".into(),
                }
                .into());
            }
            self.agent
                .clone()
                .ok_or_else(|| anyhow!("{}: no agent in a double", self.name))
        }
        async fn agent_answering(&self) -> bool {
            *self.agent_up.read().await
        }
        async fn boot_id(&self) -> Result<String> {
            let mut ids = self.boot_ids.lock().unwrap();
            let next = match ids.len() {
                0 => Err("no boot identity in a double"),
                1 => ids[0],
                _ => ids.remove(0),
            };
            next.map(String::from).map_err(|e| anyhow!(e))
        }
        async fn snapshot(&self, name: &str) -> Result<bool, SnapshotCaptureError> {
            super::super::vm::validate_snapshot_name(name)?;
            self.note(&format!("snapshot:{name}")).await;
            if let Some(hold) = &self.hold_capture {
                hold.pass().await;
            }
            if self.snapshot_refused {
                return Err(anyhow!("injected capture refusal").into());
            }
            if self.snapshot_failure {
                return Err(SnapshotCaptureError::Attempted(anyhow!(
                    "injected snapshot failure"
                )));
            }
            Ok(self.online_snapshots)
        }
        async fn usb_ready(&self) -> Result<()> {
            if self.usb.is_none() {
                bail!(crate::usb::container_refusal(&self.name));
            }
            if *self.state.read().await != PowerState::Running {
                bail!("\"{}\" is not running", self.name);
            }
            Ok(())
        }
        async fn usb_attach(
            &self,
            plan: &crate::usb::AttachPlan,
            reservation: Reservation,
        ) -> Result<crate::usb::Attachment> {
            self.usb_ready().await?;
            let a = crate::usb::Attachment {
                machine: self.name.clone(),
                qdev_id: plan.device.qdev_id(),
                device: plan.device.clone(),
            };
            self.usb
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .push((a.clone(), reservation));
            self.note(&format!("usb_attach:{}", a.device.port)).await;
            Ok(a)
        }
        async fn usb_detach(&self, qdev_id: &str) -> Result<crate::usb::Attachment> {
            if self.usb_detach_fails.load(Ordering::SeqCst) {
                bail!("detaching {qdev_id}: the control connection closed");
            }
            let gone = {
                let mut held = self.usb.as_ref().unwrap().lock().unwrap();
                let i = held
                    .iter()
                    .position(|(a, _)| a.qdev_id == qdev_id)
                    .ok_or_else(|| anyhow!("no {qdev_id}"))?;
                held.remove(i).0
            };
            self.note(&format!("usb_detach:{}", gone.device.port)).await;
            Ok(gone)
        }
        async fn usb_take_deleted(&self) -> Vec<crate::usb::Attachment> {
            if self.usb_deleted.swap(false, Ordering::SeqCst) {
                let mut attached = self.usb.as_ref().unwrap().lock().unwrap();
                return attached.drain(..).map(|(a, _)| a).collect();
            }
            Vec::new()
        }
        async fn usb_attached(&self) -> Vec<crate::usb::Attachment> {
            self.usb
                .as_ref()
                .map(|u| u.lock().unwrap().iter().map(|(a, _)| a.clone()).collect())
                .unwrap_or_default()
        }
        fn clock(&self) -> crate::config::model::Clock {
            self.clock
        }
        async fn delete_snapshot(&self, name: &str) -> Result<()> {
            self.note(&format!("delete_snapshot:{name}")).await;
            if self.snapshot_missing {
                return Err(missing_snapshot(&self.name, name).into());
            }
            if self.snapshot_cleanup_failure {
                bail!("injected snapshot cleanup failure");
            }
            Ok(())
        }
        async fn status_detail(&self) -> crate::status::MachineDetail {
            crate::status::MachineDetail::Container(crate::status::ContainerStatus {
                image: "double:1".into(),
                digest: None,
                health: None,
                exit_code: None,
            })
        }
    }

    fn shared(dir: &std::path::Path) -> Shared {
        Shared {
            log: Arc::new(Mutex::new(Vec::new())),
            seq: Arc::new(AtomicUsize::new(0)),
            dir: dir.to_path_buf(),
        }
    }

    /// A lab runtime whose machines are doubles. Everything else is real: the
    /// plan, the waves, the readiness gate, the teardown.
    fn lab_of(
        dir: &std::path::Path,
        src: &str,
        machines: Vec<Arc<dyn Machine>>,
    ) -> Arc<LabRuntime> {
        let config = crate::config::load_lab_source(src, "<test>", dir).expect("lab source");
        LabRuntime::with_machines(config, machines).expect("runtime")
    }

    fn lab_with_failing_capture(sh: &Shared) -> Arc<LabRuntime> {
        let first = FakeMachine::new("a", MachineKind::Vm, sh);
        let mut last = Arc::into_inner(FakeMachine::new("b", MachineKind::Vm, sh)).unwrap();
        last.snapshot_failure = true;
        lab_of(
            &sh.dir,
            r#"import <vmlab.wcl>
lab "t" {
 vm "a" { template = "x86_64/t" }
 vm "b" { template = "x86_64/t" }
}"#,
            vec![first, Arc::new(last)],
        )
    }

    #[tokio::test]
    async fn failed_lab_capture_rolls_back_prior_machines_and_keeps_pending_visible() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_with_failing_capture(&sh);
        let error = lab.snapshot_all("capture").await.unwrap_err();
        assert!(format!("{error:#}").contains("rolled back"));
        let state = lab.state.lock().await;
        assert!(state.machines["a"].snapshots.is_empty());
        assert!(state.machines["a"].pending_snapshots.is_empty());
        assert!(state.machines["b"].pending_snapshots.contains("capture"));
        drop(state);
        let listed = lab.snapshots("b").await.unwrap();
        assert_eq!(listed[0]["pending"], true);
        let log = sh.log.lock().await;
        assert!(
            log.iter()
                .any(|line| line.contains("delete_snapshot:capture"))
        );
    }

    #[tokio::test]
    async fn a_script_does_not_list_a_pending_capture() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_with_failing_capture(&shared(dir.path()));
        lab.snapshot_all("capture").await.unwrap_err();
        assert_eq!(lab.snapshots("b").await.unwrap()[0]["pending"], true);

        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        crate::scripting::run_script_source(
            lab,
            r#"use vmlab
fn main(lab: Lab) {
    for n in lab.vm("b").expect("b").snapshots().expect("list") {
        lab.log(n)
    }
}"#
            .into(),
            "snapshots.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(move |line| output.send(line).unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(lines.try_recv().ok(), None);
    }

    #[tokio::test]
    async fn a_queued_delete_cannot_remove_a_new_capture_of_the_same_name() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut machine = Arc::into_inner(FakeMachine::new("a", MachineKind::Vm, &sh)).unwrap();
        let held = Hold::new();
        machine.hold_capture = Some(held.clone());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![Arc::new(machine)],
        );
        // A second cleanup queues while the first still owns the machine.
        let guard = lab.starts.hold("a").await;
        lab.state
            .lock()
            .await
            .machine_mut("a")
            .pending_snapshots
            .insert("s".into());
        let mut delete = std::pin::pin!(lab.delete_snapshot("a", "s"));
        assert!(futures::poll!(&mut delete).is_pending());
        lab.state
            .lock()
            .await
            .machine_mut("a")
            .pending_snapshots
            .remove("s");

        // Run the new capture under the machine reservation. A fresh delete
        // must refuse immediately, even while the backend is blocked.
        let mut capture = std::pin::pin!(lab.snapshot_to_its_end("a", "s"));
        assert!(futures::poll!(&mut capture).is_pending());
        held.reached().await;
        let mut fresh = std::pin::pin!(lab.delete_snapshot("a", "s"));
        let std::task::Poll::Ready(Err(error)) = futures::poll!(&mut fresh) else {
            panic!("delete did not refuse the active capture");
        };
        assert_eq!(code_of(&error), Some(crate::proto::ErrorCode::Conflict));
        held.release();
        capture.await.unwrap();
        drop(guard);

        let error = delete.await.unwrap_err();
        assert_eq!(code_of(&error), Some(crate::proto::ErrorCode::Conflict));
        let state = lab.state.lock().await;
        assert!(state.machines["a"].snapshots.contains_key("s"));
        drop(state);
        assert_eq!(sh.log.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn a_blocked_delete_reserves_the_machine_but_releases_lab_state() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![FakeMachine::new("a", MachineKind::Vm, &sh)],
        );
        lab.snapshot("a", "s").await.unwrap();
        let m = lab.machine("a").unwrap();
        let record = lab.state.lock().await.machines["a"].snapshots["s"].clone();

        // The double increments seq before waiting for the log in delete_snapshot.
        let log = sh.log.lock().await;
        let before = sh.seq.load(Ordering::SeqCst);
        let delete = lab.delete_snapshot("a", "s");
        tokio::pin!(delete);
        tokio::select! {
            biased;
            result = &mut delete => panic!("delete did not wait: {result:?}"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(sh.seq.load(Ordering::SeqCst), before + 1);
        assert!(lab.state.try_lock().is_ok());
        assert!(lab.start_lock_held("a"));
        assert!(lab.freeze_delete.try_write().is_err());
        drop(log);
        delete.await.unwrap();
        assert!(!lab.start_lock_held("a"));
        assert!(lab.reserve_restore(&m, "s", &record).await.is_err());
    }

    #[tokio::test]
    async fn missing_snapshot_returns_not_found_without_calling_the_backend() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![FakeMachine::new("a", MachineKind::Vm, &sh)],
        );

        for machine in ["a", "unknown"] {
            let delete = lab.delete_snapshot(machine, "missing").await.unwrap_err();
            let restore = lab.restore(machine, "missing", false).await.unwrap_err();
            for error in [delete, restore] {
                assert_eq!(code_of(&error), Some(crate::proto::ErrorCode::NotFound));
                assert_eq!(
                    error.to_string(),
                    format!("no snapshot \"missing\" on {machine}")
                );
            }
        }
        assert!(sh.log.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_lab_wide_restore_refuses_before_any_machine_moves() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
 vm "a" { template = "x86_64/t" }
 vm "b" { template = "x86_64/t" }
}"#,
            vec![
                FakeMachine::new("a", MachineKind::Vm, &sh),
                FakeMachine::new("b", MachineKind::Vm, &sh),
            ],
        );
        lab.snapshot("a", "s").await.unwrap();
        sh.log.lock().await.clear();

        let sock = dir.path().join("lab.sock");
        let _server = crate::proto::server::Server::bind(
            &sock,
            Arc::new(super::super::LabdHandler {
                lab,
                tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
            }),
        )
        .await
        .unwrap();
        let client = crate::proto::client::LabClient::connect(&sock)
            .await
            .unwrap();
        let error = client
            .send(crate::proto::LabRequest::SnapshotRestore {
                name: "s".into(),
                machine: None,
                discard: false,
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no snapshot \"s\" on b"));
        let log = sh.log.lock().await;
        assert!(log.is_empty(), "restore called the backend: {log:?}");
    }

    /// Review snapshots-2 F13: the records of both machines hold the
    /// snapshot, and one machine cannot restore it. The lab-wide restore
    /// asks every machine before it rewinds the first.
    #[tokio::test]
    async fn a_lab_wide_restore_asks_every_machine_before_any_moves() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut last = Arc::into_inner(FakeMachine::new("b", MachineKind::Vm, &sh)).unwrap();
        last.restore_refused = Some("disk1.qcow2: snapshot \"s\" is missing");
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
 vm "a" { template = "x86_64/t" }
 vm "b" { template = "x86_64/t" }
}"#,
            vec![FakeMachine::new("a", MachineKind::Vm, &sh), Arc::new(last)],
        );
        lab.snapshot_all("s").await.unwrap();
        sh.log.lock().await.clear();

        let error = lab.restore_all("s", false).await.unwrap_err();
        assert!(format!("{error:#}").contains("b: disk1.qcow2"), "{error:#}");
        let log = sh.log.lock().await;
        assert!(
            !log.iter().any(|line| line.contains("restore:s")),
            "a machine was rewound before every machine was asked: {log:?}"
        );
    }

    /// Review snapshots-2 N15: a lab-wide restore lets no restored guest run
    /// before the last machine is loaded, so none talks at the snapshot's
    /// time to a machine still at the present.
    #[tokio::test]
    async fn a_lab_wide_restore_runs_no_guest_before_the_last_load() {
        use crate::config::model::Clock;
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
 vm "a" { template = "x86_64/t" clock = "snapshot" }
 vm "b" { template = "x86_64/t" clock = "snapshot" }
 vm "c" { template = "x86_64/t" clock = "snapshot" }
}"#,
            vec![
                FakeMachine::clocked("a", &sh, Clock::Snapshot),
                FakeMachine::clocked("b", &sh, Clock::Snapshot),
                FakeMachine::clocked("c", &sh, Clock::Snapshot),
            ],
        );
        lab.snapshot_all("s").await.unwrap();
        sh.log.lock().await.clear();

        let warnings = lab.restore_all("s", false).await.unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let log = sh.log.lock().await;
        let last_load = log.iter().rposition(|l| l.ends_with(":restore:s"));
        let first_run = log.iter().position(|l| l.ends_with(":run"));
        assert_eq!(
            log.iter().filter(|l| l.ends_with(":restore:s")).count(),
            3,
            "{log:?}"
        );
        assert_eq!(
            log.iter().filter(|l| l.ends_with(":run")).count(),
            3,
            "{log:?}"
        );
        assert!(
            last_load < first_run,
            "a guest ran before the last machine was loaded: {log:?}"
        );
    }

    /// The same, where a later machine's load fails: the guests loaded
    /// before it run again, and the restore fails naming it.
    #[tokio::test]
    async fn a_failed_lab_wide_restore_runs_the_guests_it_loaded() {
        use crate::config::model::Clock;
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut last = Arc::into_inner(FakeMachine::clocked("b", &sh, Clock::Snapshot)).unwrap();
        last.load_fails = Some("the load was refused");
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
 vm "a" { template = "x86_64/t" clock = "snapshot" }
 vm "b" { template = "x86_64/t" clock = "snapshot" }
}"#,
            vec![
                FakeMachine::clocked("a", &sh, Clock::Snapshot),
                Arc::new(last),
            ],
        );
        lab.snapshot_all("s").await.unwrap();
        sh.log.lock().await.clear();

        let error = lab.restore_all("s", false).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("b: the load was refused"),
            "{error:#}"
        );
        let log = sh.log.lock().await;
        assert!(log.iter().any(|l| l.ends_with(":a:run")), "{log:?}");
        assert!(!log.iter().any(|l| l.ends_with(":b:run")), "{log:?}");
    }

    #[tokio::test]
    async fn a_destroy_waits_for_a_capture_under_way() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut machine = Arc::into_inner(FakeMachine::new("a", MachineKind::Vm, &sh)).unwrap();
        let held = Hold::new();
        machine.hold_capture = Some(held.clone());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![Arc::new(machine)],
        );
        let mut capture = std::pin::pin!(lab.snapshot("a", "capture"));
        assert!(futures::poll!(&mut capture).is_pending());
        held.reached().await;
        let mut destroy = std::pin::pin!(lab.destroy_machine("a", false));
        assert!(futures::poll!(&mut destroy).is_pending());
        assert!(
            !sh.log
                .lock()
                .await
                .iter()
                .any(|line| line.ends_with(":a:stop")),
            "destroy stopped the machine during capture"
        );
        held.release();
        capture.await.unwrap();
        destroy.await.unwrap();
        assert!(lab.state.lock().await.machines["a"].snapshots.is_empty());
    }

    #[tokio::test]
    async fn a_destroy_clears_the_pending_captures() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![FakeMachine::new("a", MachineKind::Vm, &sh)],
        );
        lab.state
            .lock()
            .await
            .machine_mut("a")
            .pending_snapshots
            .insert("interrupted".into());
        lab.destroy_machine("a", false).await.unwrap();
        assert!(
            lab.state.lock().await.machines["a"]
                .pending_snapshots
                .is_empty()
        );
        lab.snapshot("a", "interrupted").await.unwrap();
    }

    #[tokio::test]
    async fn pending_capture_is_durable_and_cannot_be_replaced_or_restored() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![FakeMachine::new("a", MachineKind::Vm, &sh)],
        );
        {
            let mut state = lab.state.lock().await;
            state
                .machine_mut("a")
                .pending_snapshots
                .insert("interrupted".into());
            state.save(&lab.lab_local).unwrap();
        }
        assert!(lab.snapshot("a", "interrupted").await.is_err());
        assert!(lab.restore("a", "interrupted", false).await.is_err());
        let disk = std::fs::read_to_string(lab.lab_local.join("state.json")).unwrap();
        assert!(disk.contains("interrupted"));
        lab.delete_snapshot("a", "interrupted").await.unwrap();
        assert!(
            lab.state.lock().await.machines["a"]
                .pending_snapshots
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_refused_capture_leaves_no_pending_entry() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut machine = Arc::into_inner(FakeMachine::new("a", MachineKind::Vm, &sh)).unwrap();
        machine.snapshot_refused = true;
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![Arc::new(machine)],
        );
        let error = lab.snapshot("a", "capture").await.unwrap_err();
        assert_eq!(error.to_string(), "injected capture refusal");
        lab.snapshot("a", "invalid/name").await.unwrap_err();
        assert!(
            lab.snapshots("a")
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
        let disk = std::fs::read_to_string(lab.lab_local.join("state.json")).unwrap();
        assert!(!disk.contains("\"capture\""));
    }

    #[tokio::test]
    async fn a_pending_entry_is_cleared_when_no_disk_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut machine = Arc::into_inner(FakeMachine::new("a", MachineKind::Vm, &sh)).unwrap();
        machine.snapshot_missing = true;
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![Arc::new(machine)],
        );
        {
            let mut state = lab.state.lock().await;
            state
                .machine_mut("a")
                .pending_snapshots
                .insert("interrupted".into());
            state.save(&lab.lab_local).unwrap();
        }
        lab.delete_snapshot("a", "interrupted").await.unwrap();
        assert!(
            lab.snapshots("a")
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(lab.snapshot("a", "interrupted").await.is_ok());
    }

    /// F15: vmlab-hv answers `snapshot_not_found` for a snapshot its disks
    /// do not hold. With a record that answer used to be returned and the
    /// record kept, so the snapshot stayed listed and no delete could clear it.
    #[tokio::test]
    async fn a_delete_that_finds_no_snapshot_on_one_disk_removes_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut machine = Arc::into_inner(FakeMachine::new("a", MachineKind::Vm, &sh)).unwrap();
        machine.snapshot_missing = true;
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![Arc::new(machine)],
        );
        lab.snapshot("a", "s").await.unwrap();
        assert!(
            lab.state.lock().await.machines["a"]
                .snapshots
                .contains_key("s")
        );
        lab.delete_snapshot("a", "s").await.unwrap();
        assert!(
            lab.snapshots("a")
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
        let disk = std::fs::read_to_string(lab.lab_local.join("state.json")).unwrap();
        assert!(!disk.contains("\"s\""), "{disk}");
    }

    fn quiet() -> crate::scripting::OutputSink {
        Arc::new(|_| {})
    }

    #[test]
    fn missing_hypervisor_preflight_names_the_release_bundle_and_host_key() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = shared(tmp.path());
        let mut machine =
            Arc::into_inner(FakeMachine::new("web", MachineKind::Vm, &shared)).expect("sole owner");
        let binary = tmp.path().join("missing/vmlab-hv");
        machine.binaries = vec![binary.display().to_string()];
        let mut lab = Arc::into_inner(lab_of(
            tmp.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "web" { template = "scratch" arch = "x86_64" } }"#,
            vec![Arc::new(machine)],
        ))
        .expect("sole owner");
        lab.host_cfg.vmlab_hv = Some(binary.clone());
        let error = lab
            .preflight_binaries(&["web".into()])
            .unwrap_err()
            .to_string();
        for expected in [
            binary.to_str().unwrap(),
            "vmlab-hv-<version>-linux-x86_64.tar.gz",
            "host.vmlab_hv",
            "keep its directories together",
        ] {
            assert!(error.contains(expected), "{error}");
        }

        lab.host_cfg.vmlab_hv = None;
        let error = lab
            .preflight_binaries(&["web".into()])
            .unwrap_err()
            .to_string();
        assert!(!error.contains("host.vmlab_hv"), "{error}");
    }

    /// A main checkout at `<tmp>/main` frozen at generation 1, and a linked
    /// worktree `feat-x` beside it, laid out as `git worktree add` leaves
    /// them. Returns the two lab roots.
    fn frozen_family(tmp: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let main = tmp.join("main");
        let wt_git = main.join(".git/worktrees/feat-x");
        let wt = tmp.join("feat-x");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        crate::freeze::WorktreeConfig {
            generation: 1,
            snapshot: "base".into(),
            imported: false,
        }
        .save(&crate::paths::lab_local_dir(&main))
        .unwrap();
        (main, wt)
    }

    /// A worktree lab peering a global segment with another host is refused
    /// at `up`, naming §21.4 (ADR-0019 amending ADR-0011); the frozen main
    /// lab declaring the same peer is not.
    #[tokio::test]
    async fn a_worktree_lab_with_a_global_peer_is_refused_at_up() {
        let tmp = tempfile::tempdir().unwrap();
        let (main, wt) = frozen_family(tmp.path());
        let src = r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { global = true connect { host = "otherhost:13947" } }
}"#;
        let lab = lab_of(&wt, src, Vec::new());
        let err = lab.up(&[], quiet()).await.expect_err("refused");
        assert!(format!("{err:#}").contains("§21.4"), "{err:#}");
        assert!(format!("{err:#}").contains("\"corp\""), "{err:#}");

        let lab = lab_of(&main, src, Vec::new());
        assert_eq!(lab.isolation.as_ref().unwrap().refusal(), None);
    }

    /// The status projection carries the decision: present in both labs of
    /// a frozen family, the worktree's global segment renamed, absent from a
    /// lab that is not frozen.
    #[tokio::test]
    async fn status_reports_worktree_isolation() {
        let tmp = tempfile::tempdir().unwrap();
        let (main, wt) = frozen_family(tmp.path());
        let src = r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { global = true }
}"#;
        let main_status = lab_of(&main, src, Vec::new()).status().await;
        let iso = main_status.isolation.expect("main lab isolated");
        assert_eq!((iso.role.as_str(), iso.worktree), ("main", None));
        assert_eq!(iso.forward_bind, "127.0.0.1");

        let wt_lab = lab_of(&wt, src, Vec::new());
        assert_eq!(
            wt_lab.network.lock().await.segments["corp"].global_name,
            "corp@feat-x"
        );
        let iso = wt_lab.status().await.isolation.expect("worktree isolated");
        assert_eq!(iso.worktree.as_deref(), Some("feat-x"));

        let plain = tempfile::tempdir().unwrap();
        assert_eq!(
            lab_of(plain.path(), src, Vec::new())
                .status()
                .await
                .isolation,
            None
        );
    }

    /// A freeze or thaw runs inside the main lab's own daemon, which decided
    /// isolation when it started. Its status says it is stale, so the next
    /// boot verb replaces it and the main lab comes up isolated (§21.4).
    #[tokio::test]
    async fn a_freeze_or_thaw_after_start_makes_the_daemon_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let (main, _wt) = frozen_family(tmp.path());
        let src = r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { global = true }
}"#;
        let main_local = crate::paths::lab_local_dir(&main);
        let record = crate::freeze::WorktreeConfig::load(&main_local)
            .unwrap()
            .expect("frozen");

        crate::freeze::WorktreeConfig::remove(&main_local).unwrap();
        let lab = lab_of(&main, src, Vec::new());
        assert_eq!(lab.status().await.isolation, None);
        assert!(!lab.status().await.freeze_stale);

        record.save(&main_local).unwrap();
        assert!(lab.status().await.freeze_stale, "frozen since start");

        let lab = lab_of(&main, src, Vec::new());
        assert!(!lab.status().await.freeze_stale);
        crate::freeze::WorktreeConfig::remove(&main_local).unwrap();
        assert!(lab.status().await.freeze_stale, "thawed since start");
    }

    #[tokio::test]
    async fn crash_handler_can_explicitly_start_a_stopped_container() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let container = FakeMachine::new("web", MachineKind::Container, &sh);
        std::fs::write(
            dir.path().join("restart.jrh"),
            r#"use vmlab

fn handle(event: Event, lab: Lab) {
    let Ok(machine) = lab.machine(event.vm) else { return }
    let started = machine.start()
}
"#,
        )
        .unwrap();
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  container "web" { image = "web:1" }
  on "container.crashed" { run = "restart.jrh" targets = ["web"] }
}
"#,
            vec![container.clone()],
        );
        let event = crate::proto::Event::new(
            "container.crashed",
            "t",
            json!({"container": "web", "exit_code": 1}),
        );

        let runs = super::super::matching_handler_runs(&lab, &event);
        assert_eq!(runs.len(), 1, "the declared crash handler must match");
        for (script, event) in runs {
            crate::scripting::run_event_handler(lab.clone(), &script, event, quiet()).await;
        }

        assert_eq!(container.starts.load(Ordering::SeqCst), 1);
        assert_eq!(container.state().await, PowerState::Running);
    }

    /// A running, ready double whose boot identity answers `ids` in turn.
    async fn booted(
        name: &str,
        shared: &Shared,
        ids: Vec<Result<&'static str, &'static str>>,
    ) -> Arc<FakeMachine> {
        let m = FakeMachine::new(name, MachineKind::Vm, shared);
        *m.boot_ids.lock().unwrap() = ids;
        *m.state.write().await = PowerState::Running;
        *m.agent_up.write().await = true;
        *m.ready.write().await = true;
        m
    }

    #[tokio::test]
    async fn card_861_println_reaches_the_script_output() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(dir.path(), "import <vmlab.wcl>\nlab \"t\" {}", vec![]);
        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        crate::scripting::run_script_source(
            lab,
            "fn main(lab: Lab) {\n    print(\"hello\")\n    println(\" world\")\n}".into(),
            "print.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(move |line| output.send(line).unwrap()),
        )
        .await
        .unwrap();
        let mut text = String::new();
        while let Ok(chunk) = lines.try_recv() {
            text.push_str(&chunk);
        }
        assert_eq!(text, "hello world\n");
    }

    #[tokio::test]
    async fn a_script_with_the_wrong_signature_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(dir.path(), "import <vmlab.wcl>\nlab \"t\" {}", vec![]);
        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        let error = crate::scripting::run_script_source(
            lab,
            "fn main(lab: Lab) -> int {\n    lab.log(\"ran\")\n    1\n}".into(),
            "wrong-signature.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(move |line| output.send(line).unwrap()),
        )
        .await
        .unwrap_err();
        while let Ok(line) = lines.try_recv() {
            assert_ne!(line, "ran\n", "invalid script ran: {error:#}");
        }
        let error = format!("{error:#}");
        assert!(
            error.contains("wrong-signature.jrh: main must have signature"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_cancelled_script_stops_without_a_host_call() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(dir.path(), "import <vmlab.wcl>\nlab \"t\" {}", vec![]);
        let token = tokio_util::sync::CancellationToken::new();
        token.cancel();
        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        let result = crate::scripting::run_script_source(
            lab,
            r#"use vmlab
fn main(lab: Lab) {
    let i = 0
    while i < 200000 { i = i + 1 }
    lab.log("done")
}
"#
            .into(),
            "cancel.jrh",
            dir.path().to_path_buf(),
            Some(crate::scripting::ScriptOwner::provision("box").cancelled_by(token)),
            None,
            Arc::new(move |line| {
                let _ = output.send(line);
            }),
        )
        .await;
        assert!(lines.try_recv().is_err(), "cancelled script emitted output");
        let err = result.expect_err("cancelled script completed");
        assert!(err.is::<crate::scripting::ScriptCancelled>(), "{err:#}");
    }

    #[tokio::test]
    async fn a_cancelled_script_logs_nothing_more() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(dir.path(), "import <vmlab.wcl>\nlab \"t\" {}", vec![]);
        let token = tokio_util::sync::CancellationToken::new();
        let owner = crate::scripting::ScriptOwner::provision("box").cancelled_by(token.clone());
        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        let err = crate::scripting::run_script_source(
            lab,
            r#"use vmlab
fn main(lab: Lab) {
    lab.log("first")
    lab.log("second")
}
"#
            .into(),
            "cancel.jrh",
            dir.path().to_path_buf(),
            Some(owner),
            None,
            Arc::new(move |line| {
                if line.trim() == "first" {
                    token.cancel();
                }
                output.send(line).unwrap();
            }),
        )
        .await
        .expect_err("cancelled script completed");
        assert!(err.is::<crate::scripting::ScriptCancelled>(), "{err:#}");
        assert_eq!(lines.try_recv().unwrap().trim(), "first");
        assert_eq!(lines.try_recv().ok(), None);
    }

    #[tokio::test]
    async fn a_running_script_stops_on_fuel_exhaustion_after_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(dir.path(), "import <vmlab.wcl>\nlab \"t\" {}", vec![]);
        let token = tokio_util::sync::CancellationToken::new();
        let owner = crate::scripting::ScriptOwner::provision("box").cancelled_by(token.clone());
        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        let result = crate::scripting::run_script_source(
            lab,
            r#"use vmlab
fn main(lab: Lab) {
    lab.log("started")
    let i = 0
    while i < 200000000 { i = i + 1 }
    lab.log("done")
}
"#
            .into(),
            "cancel.jrh",
            dir.path().to_path_buf(),
            Some(owner),
            None,
            Arc::new(move |line| {
                token.cancel();
                let _ = output.send(line);
            }),
        )
        .await;
        assert_eq!(lines.try_recv().unwrap().trim(), "started");
        assert!(lines.try_recv().is_err(), "cancelled script emitted output");
        let err = result.expect_err("cancelled script completed");
        assert!(err.is::<crate::scripting::ScriptCancelled>(), "{err:#}");
    }

    /// The instruction budget is there to end a script that spins without
    /// the host. A script that keeps calling the host is alive and can be
    /// cancelled, so a long one must reach its end
    /// (docs/reviews/wscript-2.md F17, card #1086). The loop is bounded: the
    /// test ends in both cases.
    #[tokio::test]
    async fn a_long_script_that_calls_the_host_is_not_ended() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(dir.path(), "import <vmlab.wcl>\nlab \"t\" {}", vec![]);
        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        let result = crate::scripting::run_script_source(
            lab,
            r#"use vmlab
fn main(lab: Lab) {
    let i = 0
    while i < 30000000 {
        if i % 10000 == 0 { let n = lab.name() }
        i = i + 1
    }
    lab.log("done")
}
"#
            .into(),
            "long.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(move |line| {
                let _ = output.send(line);
            }),
        )
        .await;
        result.expect("a script that calls the host ran out of budget");
        assert_eq!(lines.try_recv().unwrap().trim(), "done");
    }

    /// A script that spins without a host call still ends, and the fault
    /// says what the limit is, how large it is and whose it is (F17, the
    /// third point: `fuel exhausted` said none of these). A builtin
    /// (`s.len()`) is the script's own work and not a host call.
    #[tokio::test]
    async fn a_script_that_spins_without_the_host_ends_and_names_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(dir.path(), "import <vmlab.wcl>\nlab \"t\" {}", vec![]);
        let result = crate::scripting::run_script_source(
            lab,
            r#"use vmlab
fn main(lab: Lab) {
    let s = "ab"
    let i = 0
    while i < 200000000 { i = i + s.len() - 1 }
    lab.log("done")
}
"#
            .into(),
            "spin.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(|_| {}),
        )
        .await;
        let error = format!("{:#}", result.expect_err("a spinning script completed"));
        assert!(error.contains("100,000,000 instructions"), "{error}");
        assert!(error.contains("host call"), "{error}");
        assert!(!error.contains("fuel"), "{error}");
    }

    const REBOOT_SCRIPT: &str = r#"use vmlab

fn main(lab: Lab) {
    let Ok(m) = lab.machine("box") else { return }
    let before = m.boot_id().expect("boot id")
    lab.log("before " + before)
    match m.wait_rebooted(before, 4) {
        Ok(_) => lab.log("after " + m.boot_id().expect("boot id")),
        Err(e) => lab.log("not rebooted: " + e),
    }
}
"#;

    async fn run_reboot_script(m: Arc<FakeMachine>) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of(
            dir.path(),
            "import <vmlab.wcl>\nlab \"t\" { vm \"box\" { template = \"x86_64/t\" } }",
            vec![m],
        );
        let said = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink: crate::scripting::OutputSink = {
            let said = said.clone();
            Arc::new(move |s: String| said.lock().unwrap().push(s.trim_end().to_string()))
        };
        crate::scripting::run_script_source(
            lab,
            REBOOT_SCRIPT.into(),
            "reboot.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            sink,
        )
        .await
        .expect("script");
        said.lock().unwrap().clone()
    }

    /// `wait_rebooted` rides out a guest still on its old boot and one that
    /// is down, and returns once the identity changes (§10.3).
    #[tokio::test]
    async fn wait_rebooted_sees_the_identity_change_through_a_down_guest() {
        let sh = shared(tempfile::tempdir().unwrap().path());
        let m = booted(
            "box",
            &sh,
            vec![Ok("a"), Ok("a"), Err("agent: not connected"), Ok("b")],
        )
        .await;
        let said = run_reboot_script(m).await;
        assert!(said.iter().any(|s| s == "before a"), "{said:?}");
        assert!(said.iter().any(|s| s == "after b"), "{said:?}");
    }

    /// A guest that never reboots times `wait_rebooted` out, naming the
    /// identity it kept seeing.
    #[tokio::test]
    async fn wait_rebooted_times_out_with_the_last_identity_seen() {
        let sh = shared(tempfile::tempdir().unwrap().path());
        let m = booted("box", &sh, vec![Ok("a")]).await;
        let said = run_reboot_script(m).await;
        assert!(
            said.iter()
                .any(|s| s == "not rebooted: box: no reboot seen within 4s (boot id still `a`)"),
            "{said:?}"
        );
    }

    /// `@dev` reaches every surface through the status projection (§19.1,
    /// ADR-0004): the runtime resolves it once here, for both machine kinds,
    /// and nothing downstream re-reads the lab file to find the dev machine.
    #[tokio::test]
    async fn status_carries_the_dev_machines_and_names_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let dev01 = FakeMachine::new("dev01", MachineKind::Vm, &sh);
        let buildbox = FakeMachine::new("buildbox", MachineKind::Container, &sh);
        let db = FakeMachine::new("db", MachineKind::Container, &sh);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  @dev(default = true, workspace = "./src") vm "dev01" { template = "x86_64/t" }
  @dev container "buildbox" { image = "sdk:9.0" }
  container "db" { image = "db:1" }
}"#,
            vec![dev01, buildbox, db],
        );

        let status = lab.status().await;
        let dev = |name: &str| {
            status
                .machines
                .iter()
                .find(|m| m.name == name)
                .unwrap_or_else(|| panic!("{name} missing"))
                .dev
                .clone()
        };
        let declared = dev("dev01").expect("dev01 carries @dev");
        assert!(declared.default);
        assert_eq!(declared.workspace.as_deref(), Some("./src"));
        // A double names no profile, so the guest path is vmlab's floor.
        assert_eq!(declared.workspace_guest, crate::dev::WORKSPACE_GUEST_FLOOR);

        let bare = dev("buildbox").expect("buildbox carries @dev");
        assert!(!bare.default, "the declared default wins");
        assert!(bare.workspace.is_none());

        assert!(
            dev("db").is_none(),
            "an undecorated machine is not a dev machine"
        );
        assert_eq!(
            status
                .dev_machines()
                .filter(|(_, d)| d.default)
                .map(|(m, _)| m.name.as_str())
                .collect::<Vec<_>>(),
            ["dev01"],
            "exactly one machine is the lab's default"
        );
    }

    const DEV_WORKSPACE_LAB: &str = r#"import <vmlab.wcl>
lab "t" {
  @dev(default = true, workspace = "./src") vm "dev01" { template = "x86_64/t" }
}"#;

    #[tokio::test]
    async fn down_records_the_workspace_of_a_start_already_under_way() {
        use crate::labd::workspace::ledger::Ledger;

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let sh = shared(dir.path());
        let hold = Hold::new();
        let mut vm = Arc::into_inner(FakeMachine::new("dev01", MachineKind::Vm, &sh)).unwrap();
        vm.hold_start = Some(hold.clone());
        let lab = lab_of(dir.path(), DEV_WORKSPACE_LAB, vec![Arc::new(vm)]);
        let start = tokio::spawn({
            let lab = lab.clone();
            async move { lab.start_machine("dev01").await }
        });
        hold.reached().await;
        let down = lab.down(&[], true);
        tokio::pin!(down);
        assert!(futures::poll!(&mut down).is_pending());
        hold.release();
        start.await.unwrap().unwrap();
        down.await.unwrap();

        assert!(!lab.workspaces.is_running("dev01").await);
        let ws = lab.workspace_of("dev01").unwrap();
        let ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        assert!(ledger.left_owed.is_some(), "forced stop went unrecorded");
    }

    #[tokio::test]
    async fn a_refused_start_leaves_no_refresh_for_the_next_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        lab.agent_updates.store(true, Ordering::Relaxed);
        assert!(lab.refresh_could_be_owed(lab.machine("dev01").unwrap().as_ref()));
        let lock = lab.starts.hold("dev01").await;
        let start = lab.start_with_deferred_refresh("dev01", None);
        tokio::pin!(start);
        assert!(futures::poll!(&mut start).is_pending());
        lab.starts.stop_requested(["dev01"]);
        drop(lock);
        assert!(start.await.is_err());
        assert!(!lab.deferred_refresh.lock_recover().contains_key("dev01"));
    }

    /// Only `up` used to start a workspace syncer, so a dev machine booted
    /// any other way ran with a workspace that did not sync and nothing that
    /// said so (docs/reviews/dev-machines.md F3). A start outside `up` starts
    /// the syncer, and one that is already there is kept, not replaced.
    #[tokio::test]
    async fn a_dev_machine_started_outside_up_gets_its_syncer() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            DEV_WORKSPACE_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        );
        assert!(!lab.workspaces.is_running("dev01").await);

        lab.start_machine("dev01").await.unwrap();
        assert_eq!(
            lab.machine("dev01").unwrap().state().await,
            PowerState::Running
        );
        let first = lab
            .workspaces
            .get("dev01")
            .await
            .expect("a start outside `up` starts the syncer");

        // A second start of a running machine keeps the syncer it has: a
        // replaced one would lose what its last pass knew.
        lab.start_machine("dev01").await.unwrap();
        let second = lab.workspaces.get("dev01").await.expect("still syncing");
        assert!(Arc::ptr_eq(&first, &second), "the syncer was replaced");

        // The partial `down` takes the syncer off, and `vm restart` puts one
        // back, as `vm start` does.
        lab.workspaces.stop("dev01").await;
        lab.restart_machine("dev01", true, &quiet()).await.unwrap();
        assert!(lab.workspaces.is_running("dev01").await);
        lab.workspaces.stop_all().await;
    }

    /// A `down` gives each running workspace syncer a last pass before any
    /// machine stops, and the stop wait the daemon reports left that out, so
    /// a release could kill guests in the middle of their shutdown
    /// (docs/reviews/lab-lifecycle-2.md F15).
    #[tokio::test]
    async fn the_reported_stop_wait_covers_a_last_pass() {
        use crate::labd::workspace::syncer::LAST_PASS_BOUND;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            DEV_WORKSPACE_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        );
        lab.start_machine("dev01").await.unwrap();
        assert!(lab.workspaces.is_running("dev01").await);

        let machine = lab.machine("dev01").unwrap().stop_wait().await;
        let reported = lab.stop_wait().await;
        assert!(
            reported >= machine + LAST_PASS_BOUND,
            "the lab reports {reported:?} for a machine that takes {machine:?} and a last pass \
             that takes up to {LAST_PASS_BOUND:?}"
        );

        // A syncer that does not run has no last pass to wait for.
        lab.workspaces.stop_all().await;
        assert_eq!(lab.stop_wait().await, machine);
    }

    /// A machine that runs with no syncer is not a machine that is down: no
    /// flush can run, so nothing knows what its guest holds. Capture refuses
    /// with no escape, and restore refuses without the discard flag (§19.6,
    /// docs/reviews/dev-machines.md F3). An `up` whose provisioning failed
    /// leaves a machine in this state.
    #[tokio::test]
    async fn a_capture_of_a_running_dev_machine_with_no_syncer_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            DEV_WORKSPACE_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        );
        // Control: a stopped machine with nothing on its ledger is captured.
        lab.snapshot("dev01", "s").await.unwrap();

        lab.start_machine("dev01").await.unwrap();
        lab.workspaces.stop("dev01").await;
        assert_eq!(
            lab.machine("dev01").unwrap().state().await,
            PowerState::Running
        );

        let captured = lab
            .snapshot("dev01", "t")
            .await
            .expect_err("a capture of a running dev machine with no syncer is refused");
        let said = format!("{captured:#}");
        assert!(said.contains("workspace syncer is not running"), "{said}");
        assert!(said.contains("vmlab up dev01"), "{said}");
        assert!(!said.contains("--discard-guest-changes"), "{said}");

        let restored = lab
            .restore("dev01", "s", false)
            .await
            .expect_err("a restore without the flag is refused too");
        let said = format!("{restored:#}");
        assert!(said.contains("workspace syncer is not running"), "{said}");
        assert!(said.contains("--discard-guest-changes"), "{said}");
        assert!(
            !lab.workspaces.is_running("dev01").await,
            "a refusal starts nothing"
        );

        // The flag is the developer's word that the guest copy may go. The
        // machine still runs afterwards, so its syncer is started, and the
        // ledger owes the re-seed that carries the host tree back.
        lab.restore("dev01", "s", true).await.unwrap();
        assert!(lab.workspaces.is_running("dev01").await);
        lab.workspaces.stop_all().await;
        let ws = lab.workspace_of("dev01").expect("the workspace resolves");
        let ledger = crate::labd::workspace::ledger::Ledger::load(
            &ws.ledger_path,
            &ws.host_root,
            &ws.guest_root,
        );
        assert!(ledger.reseed_owed, "the restore left its note");
    }

    #[tokio::test]
    async fn destroy_requires_ledger_removal_before_deleting_the_clone() {
        use crate::labd::workspace::ledger::Ledger;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            DEV_WORKSPACE_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        );
        let ws = lab.workspace_of("dev01").unwrap();
        let disk = lab.machine("dev01").unwrap().disk_paths().remove(0);
        std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
        std::fs::write(&disk, b"clone").unwrap();
        std::fs::create_dir_all(&ws.ledger_path).unwrap();
        let error = lab.destroy_machine("dev01", false).await.unwrap_err();
        assert!(error.to_string().contains("dev01.json"));
        assert!(disk.exists());

        std::fs::remove_dir(&ws.ledger_path).unwrap();
        Ledger::new(&ws.host_root, &ws.guest_root)
            .save(&ws.ledger_path)
            .unwrap();
        lab.destroy_machine("dev01", false).await.unwrap();
        assert!(!ws.ledger_path.exists());
        assert!(!disk.exists());
    }

    #[tokio::test]
    async fn a_workspace_redirected_outside_the_lab_cannot_start() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            DEV_WORKSPACE_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        );
        assert!(lab.workspace_of("dev01").is_some());
        std::fs::remove_dir(&src).unwrap();
        std::os::unix::fs::symlink(outside.path(), src).unwrap();
        assert!(lab.workspace_of("dev01").is_none());
    }

    #[tokio::test]
    async fn capture_and_destroy_still_read_a_halt_with_the_host_workspace_away() {
        use crate::labd::workspace::ledger::Ledger;
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let ws = lab.workspace_of("dev01").unwrap();
        let mut ledger = Ledger::new(&ws.host_root, &ws.guest_root);
        ledger.halted = vec!["main.rs".into()];
        ledger.save(&ws.ledger_path).unwrap();
        std::fs::rename(&ws.host_root, dir.path().join("away")).unwrap();

        let capture = lab.snapshot("dev01", "s").await.unwrap_err();
        assert!(format!("{capture:#}").contains("main.rs"));
        let destroy = lab.destroy_machine("dev01", false).await.unwrap_err();
        assert!(format!("{destroy:#}").contains("main.rs"));
        assert!(ws.ledger_path.exists());
        assert!(!ws.host_root.exists());
        lab.destroy_machine("dev01", true).await.unwrap();
    }

    #[tokio::test]
    async fn restore_marks_the_new_missing_root_even_with_an_old_ledger() {
        use crate::labd::workspace::ledger::Ledger;
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        lab.snapshot("dev01", "s").await.unwrap();
        let ws = lab.workspace_of("dev01").unwrap();
        Ledger::new(&dir.path().join("old"), &ws.guest_root)
            .save(&ws.ledger_path)
            .unwrap();
        std::fs::rename(&ws.host_root, dir.path().join("away")).unwrap();

        lab.restore("dev01", "s", false).await.unwrap();
        std::fs::rename(dir.path().join("away"), &ws.host_root).unwrap();
        assert!(Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed);
    }

    /// A restore brackets the workspace from the **ledger**, which does not
    /// live in the host directory (docs/reviews/dev-machines.md F2). With that
    /// directory away — another branch, an unmounted volume — the halt the
    /// ledger records still refuses, and a restore that goes ahead still
    /// leaves the note that a re-seed is owed, where the syncer that starts
    /// once the directory is back reads it.
    #[tokio::test]
    async fn a_restore_with_the_host_workspace_away_still_refuses_and_still_notes_the_re_seed() {
        use crate::labd::workspace::ledger::Ledger;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            DEV_WORKSPACE_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        );
        lab.snapshot("dev01", "s").await.unwrap();
        let ws = lab.workspace_of("dev01").expect("the workspace resolves");
        let mut ledger = Ledger::new(&ws.host_root, &ws.guest_root);
        ledger.halted = vec!["main.rs".into()];
        ledger.save(&ws.ledger_path).unwrap();

        std::fs::rename(dir.path().join("src"), dir.path().join("src.away")).unwrap();
        let refused = lab.restore("dev01", "s", false).await;
        let before = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        let discarded = lab.restore("dev01", "s", true).await;
        std::fs::rename(dir.path().join("src.away"), dir.path().join("src")).unwrap();
        let after = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);

        let refusal = format!("{:#}", refused.expect_err("the recorded halt refuses"));
        assert!(refusal.contains("main.rs"), "{refusal}");
        assert!(!before.reseed_owed, "a refused restore rewinds nothing");
        discarded.expect("the discard flag lets the restore through");
        assert!(after.reseed_owed, "the re-seed is owed after the rewind");
        assert_eq!(after.halted, ["main.rs"], "the note keeps the ledger");
    }

    /// The same with no ledger on disk yet: the note is written about the
    /// directory as it resolves once it is back.
    #[tokio::test]
    async fn a_restore_with_the_host_workspace_away_and_no_ledger_notes_the_re_seed() {
        use crate::labd::workspace::ledger::Ledger;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            DEV_WORKSPACE_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        );
        lab.snapshot("dev01", "s").await.unwrap();
        let ws = lab.workspace_of("dev01").expect("the workspace resolves");

        std::fs::rename(dir.path().join("src"), dir.path().join("src.away")).unwrap();
        let restored = lab.restore("dev01", "s", false).await;
        std::fs::rename(dir.path().join("src.away"), dir.path().join("src")).unwrap();
        let after = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);

        restored.expect("nothing is recorded to refuse on");
        assert!(after.reseed_owed, "the re-seed is owed after the rewind");
    }

    /// Who `up`'s agent refresh asks at all (§19.4), through the real `up`:
    /// a VM double seals an agent but has none answering, so a refresh that
    /// is attempted ends in a warning — and one that is not says nothing.
    /// `agent_update` on the `vm` beats the `lab`'s, a container is never
    /// asked, and `up` succeeds either way.
    #[tokio::test]
    async fn up_refreshes_the_agents_the_lab_file_lets_it_and_never_fails() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let src = r#"import <vmlab.wcl>
lab "t" {
  agent_update = false
  vm "inherits" { template = "x86_64/t" }
  vm "insists" { template = "x86_64/t" agent_update = true }
  container "web" { image = "web:1" }
}"#;
        let lab = lab_of(
            dir.path(),
            src,
            vec![
                FakeMachine::new("inherits", MachineKind::Vm, &sh),
                FakeMachine::new("insists", MachineKind::Vm, &sh),
                FakeMachine::new("web", MachineKind::Container, &sh),
            ],
        );
        lab.agent_updates
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let said = Arc::new(std::sync::Mutex::new(String::new()));
        let sink: crate::scripting::OutputSink = {
            let said = said.clone();
            Arc::new(move |s: String| said.lock().unwrap().push_str(&s))
        };
        let asset = dir.path().join("vmlab-agent");
        std::fs::write(&asset, b"agent").unwrap();
        let shipped = move |_: &dyn Machine| {
            Ok(crate::agent_asset::AgentAsset {
                path: asset.clone(),
                version: "agent=shipped".into(),
            })
        };

        for m in lab.machines().collect::<Vec<_>>() {
            Arc::clone(&m).start(lab.services(), None).await.unwrap();
            lab.refresh_agent_with(&m, &sink, &shipped).await;
        }
        let out = said.lock().unwrap().clone();
        assert!(
            out.contains("warning: agent: could not update \"insists\""),
            "the vm's own `agent_update = true` beats the lab's: {out}"
        );
        assert!(!out.contains("\"inherits\""), "the lab's opt-out: {out}");
        assert!(
            !out.contains("\"web\""),
            "a container is never asked: {out}"
        );

        // A template build turns the refresh off for everything.
        said.lock().unwrap().clear();
        lab.agent_updates
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let insists = lab.machine("insists").unwrap();
        lab.refresh_agent_with(&insists, &sink, &shipped).await;
        assert_eq!(*said.lock().unwrap(), "");

        // No asset for the guest's os/arch is passed over silently.
        lab.agent_updates
            .store(true, std::sync::atomic::Ordering::Relaxed);
        lab.refresh_agent_with(&insists, &sink, |_: &dyn Machine| {
            Err(anyhow!("no agent asset"))
        })
        .await;
        assert_eq!(*said.lock().unwrap(), "");

        // And the real `up` survives the failed refresh.
        lab.up(&[], sink.clone())
            .await
            .expect("up never fails on a refresh");
    }

    /// `up` does not start waiting on a machine nothing waits for just to
    /// refresh its agent (§19.4): a guest that can never answer — an unsigned
    /// bootloader under secure boot — would otherwise hold `up` for the whole
    /// ready timeout. Its refresh is owed to its handshake instead, and the
    /// machine's `before_ready` claims it. A machine that cannot be refreshed
    /// at all — here a container, whose agent ships with the host — is never
    /// owed one, so nothing ever holds its readiness.
    #[tokio::test]
    async fn a_machine_nothing_waits_on_is_refreshed_at_its_ready_not_by_blocking_up() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "silent" { template = "x86_64/t" }
  container "web" { image = "nginx:1" }
}"#,
            vec![
                FakeMachine::never_ready("silent", MachineKind::Vm, &sh),
                FakeMachine::never_ready("web", MachineKind::Container, &sh),
            ],
        );
        lab.agent_updates
            .store(true, std::sync::atomic::Ordering::Relaxed);
        *lab.shipped_agent.write().unwrap() = Arc::new(|_: &dyn Machine| Err(anyhow!("no asset")));

        tokio::time::timeout(Duration::from_secs(10), lab.up(&[], quiet()))
            .await
            .expect("up returns without waiting on the agent")
            .expect("up");
        assert!(
            lab.deferred_refresh.lock_recover().contains_key("silent"),
            "the refresh is owed to the machine's handshake"
        );
        assert!(
            !lab.deferred_refresh.lock_recover().contains_key("web"),
            "a container is never owed a refresh"
        );

        tokio::time::timeout(
            Duration::from_secs(10),
            super::super::machine::LabServices::before_ready(lab.as_ref(), "silent"),
        )
        .await
        .expect("a refresh that cannot run does not hold readiness");
        assert!(
            !lab.deferred_refresh.lock_recover().contains_key("silent"),
            "the handshake claims it, once"
        );
    }

    /// A lab of one VM nothing waits on, whose agent answers `settle` after
    /// it starts (VML-91: the alpine guest took 7-31 s).
    fn lab_of_one_slow_vm(dir: &std::path::Path, settle: Duration) -> Arc<LabRuntime> {
        let sh = shared(dir);
        let mut m = Arc::into_inner(FakeMachine::new("t", MachineKind::Vm, &sh)).expect("sole");
        m.settle = settle;
        lab_of(
            dir,
            r#"import <vmlab.wcl>
lab "t" {
  vm "t" { template = "x86_64/t" }
}"#,
            vec![Arc::new(m)],
        )
    }

    /// VML-91: plain `up` returns before a VM nothing waits on is ready
    /// (§7.2), so an `exec` straight after it can find no agent. `up --wait`
    /// returns only once that VM is ready, and says what it waits for.
    #[tokio::test]
    async fn up_wait_returns_only_once_every_machine_is_ready() {
        let settle = Duration::from_millis(1500);

        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of_one_slow_vm(dir.path(), settle);
        lab.up(&[], quiet()).await.expect("up");
        assert!(
            !lab.machine("t").unwrap().is_ready().await,
            "plain up returns before the agent answers"
        );

        let dir = tempfile::tempdir().unwrap();
        let lab = lab_of_one_slow_vm(dir.path(), settle);
        let said = Arc::new(std::sync::Mutex::new(String::new()));
        let sink: crate::scripting::OutputSink = {
            let said = said.clone();
            Arc::new(move |s| said.lock().unwrap().push_str(&s))
        };
        tokio::time::timeout(Duration::from_secs(20), lab.up_with(&[], true, sink))
            .await
            .expect("up --wait returns within the settle time")
            .expect("up --wait");
        assert!(
            lab.machine("t").unwrap().is_ready().await,
            "up --wait returned before the agent answered"
        );
        assert!(
            said.lock().unwrap().contains("waiting for t to be ready\n"),
            "{:?}",
            said.lock().unwrap()
        );
    }

    async fn wait_with_resets(settle: Duration, resets: u64) -> (String, Result<()>) {
        wait_during_setup(settle, resets, "", false).await
    }

    async fn wait_during_setup(
        settle: Duration,
        resets: u64,
        setup: &str,
        first_boot: bool,
    ) -> (String, Result<()>) {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut m = Arc::into_inner(FakeMachine::new("t", MachineKind::Vm, &sh)).expect("sole");
        m.settle = settle;
        m.ready_timeout = Duration::from_secs(3);
        if first_boot {
            *m.first_boot.lock().unwrap() = Some("fn main(lab: Lab) { }".into());
        }
        std::fs::write(dir.path().join("setup.jrh"), "fn main(lab: Lab) { }\n").unwrap();
        let events = m.resets.clone();
        let lab = lab_of(
            dir.path(),
            &format!(
                r#"import <vmlab.wcl>
lab "t" {{
  vm "t" {{ template = "x86_64/t" {setup} }}
}}"#
            ),
            vec![Arc::new(m)],
        );
        // A requested reset arrives after the hook returns, during the wait.
        *lab.pre_provision.write().unwrap() = Some(Arc::new(|m, _| {
            Box::pin(async move {
                let request = m.reboot_guest().await?;
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    drop(request);
                });
                Ok(())
            })
        }));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            for _ in 0..resets {
                events.observe();
            }
        });
        let said = Arc::new(std::sync::Mutex::new(String::new()));
        let lines = said.clone();
        let sink = Arc::new(move |line: String| lines.lock().unwrap().push_str(&line));
        let result = lab.up_with(&[], true, sink).await;
        let output = said.lock().unwrap().clone();
        (output, result)
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_reports_a_restart_before_ready() {
        let (out, result) = wait_with_resets(Duration::from_secs(2), 1).await;
        result.unwrap();
        assert!(out.contains("t: guest restart #1 after 1s\n"), "{out}");
        assert_eq!(out.matches("guest restart").count(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_counts_coalesced_restarts_without_extending_the_timeout() {
        let (out, result) = wait_with_resets(Duration::from_millis(3500), 2).await;
        assert!(out.contains("t: guest restart #1 after 1s\n"), "{out}");
        assert!(out.contains("t: guest restart #2 after 1s\n"), "{out}");
        let error = result.unwrap_err().to_string();
        assert_eq!(error, "--wait: t: not ready after 3s (guest restarts: 2)");
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_excludes_setup_reboot() {
        let (out, result) = wait_with_resets(Duration::from_secs(60), 0).await;
        assert!(!out.contains("restart"), "{out}");
        assert_eq!(
            result.unwrap_err().to_string(),
            "--wait: t: not ready after 3s"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_reports_restart_before_provisioning() {
        let (out, result) = wait_during_setup(
            Duration::from_secs(2),
            1,
            r#"provision "setup.jrh" { }"#,
            false,
        )
        .await;
        result.unwrap();
        assert!(out.contains("t: guest restart #1 after 1s\n"), "{out}");
        assert_eq!(out.matches("guest restart").count(), 1);
        assert!(!out.contains("waiting for t to be ready"), "{out}");
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_counts_restarts_when_provisioning_never_starts() {
        let (out, result) = wait_during_setup(
            Duration::from_secs(60),
            2,
            r#"provision "setup.jrh" { }"#,
            false,
        )
        .await;
        assert_eq!(out.matches("guest restart").count(), 2);
        assert_eq!(
            result.unwrap_err().to_string(),
            "t: not ready after 3s (guest restarts: 2)"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_counts_restarts_before_first_boot_agent() {
        let (out, result) = wait_during_setup(Duration::from_secs(60), 1, "", true).await;
        assert_eq!(out.matches("guest restart").count(), 1);
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains("first-boot t: agent did not come up"),
            "{error}"
        );
        assert!(error.contains("guest restarts: 1"), "{error}");
    }

    // Drive the guest's reset event from the script's "before" line,
    // bypassing reboot_guest just as an in-guest reboot command does.
    async fn script_reboot(first_boot: bool, surrounding_resets: bool) -> (String, String) {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut m = Arc::into_inner(FakeMachine::new("box", MachineKind::Vm, &sh)).unwrap();
        m.ready_timeout = Duration::from_secs(1);
        *m.boot_ids.lock().unwrap() = vec![Ok("a"), Ok("b")];
        let setup = if first_boot {
            *m.first_boot.lock().unwrap() = Some(REBOOT_SCRIPT.into());
            ""
        } else {
            std::fs::write(dir.path().join("setup.jrh"), REBOOT_SCRIPT).unwrap();
            r#"provision "setup.jrh" { }"#
        };
        let m = Arc::new(m);
        let lab = lab_of(
            dir.path(),
            &format!(
                r#"import <vmlab.wcl>
lab "t" {{
  vm "box" {{ template = "x86_64/t" {setup} }}
}}"#
            ),
            vec![m.clone()],
        );
        if surrounding_resets {
            let events = m.resets.clone();
            *lab.pre_provision.write().unwrap() = Some(Arc::new(move |_, _| {
                events.observe();
                Box::pin(async { Ok(()) })
            }));
        }
        let said = Arc::new(std::sync::Mutex::new(String::new()));
        let lines = said.clone();
        let sink = Arc::new(move |line: String| {
            if line.contains("before a") {
                m.resets.observe();
            }
            if line.contains("after b") {
                // Fail the final wait after the script has verified the reboot.
                *m.ready.try_write().unwrap() = false;
            }
            if surrounding_resets && line.contains("waiting for box to be ready") {
                m.resets.observe();
            }
            lines.lock().unwrap().push_str(&line);
        });
        let err = lab.up_with(&[], true, sink).await.unwrap_err();
        let out = said.lock().unwrap().clone();
        assert!(out.contains("before a") && out.contains("after b"), "{out}");
        (out, err.to_string())
    }

    #[tokio::test]
    async fn up_wait_excludes_first_boot_script_reboot() {
        let (out, err) = script_reboot(true, false).await;
        assert!(!out.contains("guest restart"), "{out}");
        assert_eq!(err, "--wait: box: not ready after 1s");
    }

    #[tokio::test]
    async fn up_wait_excludes_provision_script_reboot() {
        let (out, err) = script_reboot(false, false).await;
        assert!(!out.contains("guest restart"), "{out}");
        assert_eq!(err, "--wait: box: not ready after 1s");
    }

    #[tokio::test]
    async fn up_wait_keeps_resets_on_both_sides_of_a_provision_script() {
        let (out, err) = script_reboot(false, true).await;
        assert_eq!(out.matches("guest restart").count(), 2, "{out}");
        assert!(out.contains("box: guest restart #2"), "{out}");
        assert_eq!(err, "--wait: box: not ready after 1s (guest restarts: 2)");
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_counts_resets_while_another_machine_provisions() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut a = Arc::into_inner(FakeMachine::never_ready("a", MachineKind::Vm, &sh)).unwrap();
        a.ready_timeout = Duration::from_secs(3);
        let events = a.resets.clone();
        timed_script(dir.path(), "b", 0);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "a" { template = "x86_64/t" }
  vm "b" { template = "x86_64/t" provision "b.jrh" { } }
}"#,
            vec![Arc::new(a), FakeMachine::new("b", MachineKind::Vm, &sh)],
        );
        let started = Arc::new(tokio::sync::Barrier::new(2));
        *lab.pre_provision.write().unwrap() = Some(Arc::new(move |_, _| {
            let started = started.clone();
            Box::pin(async move {
                started.wait().await;
                Ok(())
            })
        }));
        let (sink, said) = numbered(&sh);
        let output = Arc::new(move |line: String| {
            if line.contains("b-begin") || line.contains("waiting for a to be ready") {
                events.observe();
            }
            sink(line);
        });
        let err = lab.up_with(&[], true, output).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "--wait: a: not ready after 3s (guest restarts: 2)"
        );
        assert!(said_at(&said, "a: guest restart #1") < said_at(&said, "a: guest restart #2"));
    }

    #[tokio::test(start_paused = true)]
    async fn up_wait_counts_resets_before_a_dependent_starts() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let db = FakeMachine::never_ready("db", MachineKind::Vm, &sh);
        let events = db.resets.clone();
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "db" { template = "x86_64/t" }
  vm "app" { template = "x86_64/t" depends_on = ["db"] }
}"#,
            vec![db, FakeMachine::new("app", MachineKind::Vm, &sh)],
        );
        *lab.pre_provision.write().unwrap() = Some(Arc::new(move |_, _| {
            events.observe();
            Box::pin(async { Ok(()) })
        }));
        let (sink, said) = numbered(&sh);
        let err = lab.up_with(&[], true, sink).await.unwrap_err();
        assert!(err.to_string().contains("guest restarts: 1"), "{err}");
        said_at(&said, "db: guest restart #1");
    }

    /// `up --wait` fails, naming the machine, when a guest does not become
    /// ready within its ready timeout.
    #[tokio::test]
    async fn up_wait_fails_naming_a_machine_that_is_never_ready() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let mut m =
            Arc::into_inner(FakeMachine::never_ready("t", MachineKind::Vm, &sh)).expect("sole");
        m.ready_timeout = Duration::from_millis(300);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "t" { template = "x86_64/t" }
}"#,
            vec![Arc::new(m)],
        );
        let err = tokio::time::timeout(Duration::from_secs(10), lab.up_with(&[], true, quiet()))
            .await
            .expect("the wait is bounded by the ready timeout")
            .expect_err("up --wait fails");
        let msg = format!("{err:#}");
        assert!(msg.contains("--wait: t: not ready after"), "{msg}");
    }

    /// `up` refreshes the agent of a machine it waits on itself, inline, so
    /// what the refresh says reaches `up`'s output (§19.4). The machine's
    /// handshake must still not report it ready until that refresh is done:
    /// a status poll or a second `exec` let in early lands on the agent the
    /// refresh is restarting.
    #[tokio::test]
    async fn a_machine_up_waits_on_is_not_ready_before_its_inline_refresh_is_done() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "db" { template = "x86_64/t" }
  vm "app" { template = "x86_64/t" depends_on = ["db"] }
}"#,
            vec![
                FakeMachine::new("db", MachineKind::Vm, &sh),
                FakeMachine::new("app", MachineKind::Vm, &sh),
            ],
        );
        lab.agent_updates
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let asset = dir.path().join("vmlab-agent");
        std::fs::write(&asset, b"agent").unwrap();
        *lab.shipped_agent.write().unwrap() = Arc::new(move |_: &dyn Machine| {
            Ok(crate::agent_asset::AgentAsset {
                path: asset.clone(),
                version: "agent=shipped".into(),
            })
        });
        // What `up` says, numbered on the same clock as the machines' log.
        let said = Arc::new(std::sync::Mutex::new(Vec::<(usize, String)>::new()));
        let sink: crate::scripting::OutputSink = {
            let said = said.clone();
            let seq = sh.seq.clone();
            Arc::new(move |s: String| {
                let n = seq.fetch_add(1, Ordering::SeqCst);
                said.lock().unwrap().push((n, s));
            })
        };

        tokio::time::timeout(Duration::from_secs(30), lab.up(&[], sink))
            .await
            .expect("up finishes")
            .expect("up never fails on a refresh");

        // The double has no agent to push into, so the refresh ends in its
        // warning — which is as finished as a refresh gets.
        let refreshed = said
            .lock()
            .unwrap()
            .iter()
            .find(|(_, s)| s.contains("could not update \"db\""))
            .map(|(n, _)| *n)
            .expect("up refreshed db inline, into its own output");
        let ready = sh
            .log
            .lock()
            .await
            .iter()
            .find_map(|l| {
                l.strip_suffix(":db:ready")
                    .and_then(|n| n.parse::<usize>().ok())
            })
            .expect("db became ready");
        assert!(
            refreshed < ready,
            "db was reported ready (#{ready}) before its refresh finished (#{refreshed})"
        );
        assert!(
            !lab.deferred_refresh.lock_recover().contains_key("db"),
            "the hold is released once the refresh is done"
        );
    }

    /// The `vm` block's `agent_update` beats the `lab` block's, and the floor
    /// is on.
    #[test]
    fn agent_update_resolves_vm_then_lab_then_on() {
        let cfg = |src: &str| {
            crate::config::load_lab_source(src, "<test>", std::path::Path::new("/tmp"))
                .expect("lab source")
                .lab
        };
        let lab = cfg(r#"import <vmlab.wcl>
lab "t" {
  vm "a" { template = "x86_64/t" }
  vm "b" { template = "x86_64/t" agent_update = false }
}"#);
        assert!(lab.agent_update_for("a"));
        assert!(!lab.agent_update_for("b"));
        let lab = cfg(r#"import <vmlab.wcl>
lab "t" {
  agent_update = false
  vm "a" { template = "x86_64/t" }
  vm "b" { template = "x86_64/t" agent_update = true }
}"#);
        assert!(!lab.agent_update_for("a"));
        assert!(lab.agent_update_for("b"));
    }

    /// A machine the repair verb changed in place is reported diverged
    /// wherever machine state is (§19.4), and the record survives a daemon
    /// that reloads the lab's state — divergence outlives the process that
    /// caused it.
    ///
    /// Destroying the machine's disks forgets it, because the divergence
    /// *was* those disks: what comes back is a clone of the sealed template
    /// again, running the agent that template baked.
    #[tokio::test]
    async fn a_repaired_machine_is_diverged_until_its_disks_are_destroyed() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let dev01 = FakeMachine::new("dev01", MachineKind::Vm, &sh);
        let db = FakeMachine::new("db", MachineKind::Container, &sh);
        let src = r#"import <vmlab.wcl>
lab "t" {
  container "dev01" { image = "a:1" }
  container "db" { image = "b:1" }
}"#;
        let lab = lab_of(dir.path(), src, vec![dev01.clone(), db.clone()]);

        let diverged = |status: &LabStatus, name: &str| {
            status
                .machines
                .iter()
                .find(|m| m.name == name)
                .unwrap_or_else(|| panic!("{name} missing"))
                .agent_diverged
        };
        assert!(
            !diverged(&lab.status().await, "dev01"),
            "nothing diverges by itself"
        );

        lab.record_agent_repair("dev01", "agent=abc")
            .await
            .expect("record the repair");
        let status = lab.status().await;
        assert!(diverged(&status, "dev01"));
        assert!(!diverged(&status, "db"), "one machine, not the lab");

        // A second daemon over the same lab directory reads the same answer.
        let reopened = lab_of(
            dir.path(),
            src,
            vec![
                FakeMachine::new("dev01", MachineKind::Vm, &sh),
                FakeMachine::new("db", MachineKind::Container, &sh),
            ],
        );
        assert!(diverged(&reopened.status().await, "dev01"));

        lab.destroy_machine("dev01", false).await.expect("destroy");
        assert!(!diverged(&lab.status().await, "dev01"));
    }

    /// `depends_on` gates on readiness identically for both kinds. `web`
    /// depends on `db`, so `db` must be *ready* — not merely started — before
    /// `web` starts, whether `db` is a VM or a container.
    #[tokio::test]
    async fn depends_on_gates_on_readiness_for_both_kinds() {
        for kind in [MachineKind::Vm, MachineKind::Container] {
            let dir = tempfile::tempdir().unwrap();
            let sh = shared(dir.path());
            let db = FakeMachine::new("db", kind, &sh);
            let web = FakeMachine::new("web", MachineKind::Container, &sh);
            let lab = lab_of(
                dir.path(),
                r#"import <vmlab.wcl>
lab "t" {
  container "db" { image = "db:1" }
  container "web" { image = "web:1" depends_on = ["db"] }
}"#,
                vec![db.clone(), web.clone()],
            );
            lab.up(&[], quiet()).await.expect("up");

            let log = sh.log.lock().await.clone();
            let idx = |needle: &str| {
                log.iter()
                    .position(|l| l.ends_with(needle))
                    .unwrap_or_else(|| panic!("{needle} missing from {log:?}"))
            };
            assert!(
                idx("db:ready") < idx("web:start"),
                "web started before db was ready: {log:?}"
            );
            assert_eq!(db.starts.load(Ordering::SeqCst), 1);
            assert_eq!(web.starts.load(Ordering::SeqCst), 1);
        }
    }

    /// A build's provisions ARE the installer, so the build waives the
    /// readiness gate in front of them (`provisions_wait_ready`): the agent
    /// whose handshake readiness means only exists once they have run. With
    /// the gate left on, the same lab waits out the machine's whole budget
    /// and fails — which is what every ISO-installed template used to do.
    #[tokio::test(start_paused = true)]
    async fn a_build_does_not_gate_its_provisions_on_readiness() {
        let src = r#"import <vmlab.wcl>
lab "t" { container "build" { image = "x:1" provision "install.jrh" { } } }"#;

        for waived in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("install.jrh"), "fn main(lab: Lab) { }\n")
                .expect("provision script");
            let sh = shared(dir.path());
            // Never reports ready — an installer's guest, before the install.
            let build = FakeMachine::never_ready("build", MachineKind::Vm, &sh);
            let lab = lab_of(dir.path(), src, vec![build.clone()]);
            if waived {
                lab.provisions_wait_ready
                    .store(false, std::sync::atomic::Ordering::Relaxed);
            }
            let result = lab.up(&[], quiet()).await;
            if waived {
                result.expect("the provision runs against a guest that is not ready");
            } else {
                let err = result.expect_err("the gate holds a never-ready machine");
                assert!(format!("{err:#}").contains("not ready"), "{err:#}");
            }
        }
    }

    /// A machine nothing depends on does not gate its wave: `up` returns
    /// without waiting out its readiness budget. Before the interface carried
    /// `ready_timeout` this was the difference between a 300s and a 600s
    /// literal at the call site.
    #[tokio::test(start_paused = true)]
    async fn a_leaf_machine_does_not_gate_its_wave() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let leaf = FakeMachine::new("leaf", MachineKind::Vm, &sh);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { container "leaf" { image = "x:1" } }"#,
            vec![leaf.clone()],
        );
        let start = tokio::time::Instant::now();
        lab.up(&[], quiet()).await.expect("up");
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "up waited on a machine nothing depends on"
        );
    }

    /// A provision script that says `<tag>-begin`, holds for `hold_ms`, then
    /// says `<tag>-end`.
    fn timed_script(dir: &std::path::Path, tag: &str, hold_ms: u64) {
        std::fs::write(
            dir.join(format!("{tag}.jrh")),
            format!(
                "use vmlab\n\nfn main(lab: Lab) {{\n    lab.log(\"{tag}-begin\")\n    \
                 vmlab::sleep_ms({hold_ms})\n    lab.log(\"{tag}-end\")\n}}\n"
            ),
        )
        .unwrap();
    }

    /// Where `needle` first appears in what `up` said, by the shared clock.
    fn said_at(said: &Said, needle: &str) -> usize {
        let said = said.lock().unwrap();
        said.iter()
            .find(|(_, s)| s.contains(needle))
            .map(|(n, _)| *n)
            .unwrap_or_else(|| panic!("{needle} missing from {said:?}"))
    }

    /// Machines nothing orders provision in parallel (§7.2), and every line
    /// of their output is led by the machine's name.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn independent_machines_provision_in_parallel() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        timed_script(dir.path(), "a", 400);
        timed_script(dir.path(), "b", 400);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  container "a" { image = "x:1" provision "a.jrh" { } }
  container "b" { image = "x:1" provision "b.jrh" { } }
}"#,
            vec![
                FakeMachine::new("a", MachineKind::Container, &sh),
                FakeMachine::new("b", MachineKind::Container, &sh),
            ],
        );
        let (sink, said) = numbered(&sh);
        lab.up(&[], sink).await.expect("up");
        assert!(
            said_at(&said, "a: a-begin") < said_at(&said, "b: b-end")
                && said_at(&said, "b: b-begin") < said_at(&said, "a: a-end"),
            "the two provisions did not overlap: {:?}",
            said.lock().unwrap()
        );
        assert!(said_at(&said, "a: provision a.jrh") < said_at(&said, "a: a-begin"));
    }

    /// The F12 defect, regressed: a dependent declared *above* its
    /// dependency. The one file-ordered queue stalled at the dependent's step
    /// (its machine not started yet), so the dependency's provision ran only
    /// after the dependent had started — and then after the dependent's own.
    /// `depends_on_provision` now orders them whatever the file order.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dependency_declared_below_provisions_first_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        timed_script(dir.path(), "join", 50);
        timed_script(dir.path(), "dc", 300);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  container "member" {
    image = "x:1"
    depends_on = ["dc"]
    depends_on_provision = ["dc"]
    provision "join.jrh" { }
  }
  container "dc" { image = "x:1" provision "dc.jrh" { } }
}"#,
            vec![
                FakeMachine::new("member", MachineKind::Container, &sh),
                FakeMachine::new("dc", MachineKind::Container, &sh),
            ],
        );
        let (sink, said) = numbered(&sh);
        lab.up(&[], sink).await.expect("up");
        assert!(
            said_at(&said, "dc: dc-end") < said_at(&said, "member: join-begin"),
            "member's step ran before dc's had finished: {:?}",
            said.lock().unwrap()
        );
        assert!(
            said_at(&said, "member: waiting for the provisioning of dc")
                < said_at(&said, "dc: dc-end"),
            "the wait was not announced: {:?}",
            said.lock().unwrap()
        );
    }

    /// `depends_on` is start order only (§7.2): the dependent starts once its
    /// dependency is ready, while the dependency is still provisioning.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn depends_on_does_not_wait_for_provisioning() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        timed_script(dir.path(), "dc", 500);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  container "dc" { image = "x:1" provision "dc.jrh" { } }
  container "app" { image = "x:1" depends_on = ["dc"] }
}"#,
            vec![
                FakeMachine::new("dc", MachineKind::Container, &sh),
                FakeMachine::new("app", MachineKind::Container, &sh),
            ],
        );
        let (sink, said) = numbered(&sh);
        lab.up(&[], sink).await.expect("up");
        let started = sh
            .log
            .lock()
            .await
            .iter()
            .find(|l| l.ends_with(":app:start"))
            .and_then(|l| l.split(':').next()?.parse::<usize>().ok())
            .expect("app never started");
        assert!(
            started < said_at(&said, "dc: dc-end"),
            "app waited for dc's provisioning: {:?}",
            said.lock().unwrap()
        );
    }

    /// The first failed step fails `up` with its own error, cancels the steps
    /// still running — a script stops at its next host call — and never
    /// starts the ones waiting on the failed machine; `up` returns once all
    /// of them have stopped (§7.2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_first_failed_step_cancels_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        std::fs::write(
            dir.path().join("bad.jrh"),
            "use vmlab\n\nfn main(lab: Lab) {\n    lab.log(\"bad-waits\")\n    \
             let _m = lab.machine(\"nope\").expect(\"bad-step-failed\")\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("slow.jrh"),
            "use vmlab\n\nfn main(lab: Lab) {\n    lab.log(\"slow-begin\")\n    \
             vmlab::sleep_ms(60000)\n    lab.log(\"slow-end\")\n}\n",
        )
        .unwrap();
        timed_script(dir.path(), "after", 0);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  container "bad" { image = "x:1" provision "bad.jrh" { } }
  container "slow" { image = "x:1" provision "slow.jrh" { } }
  container "after" { image = "x:1" depends_on_provision = ["bad"] provision "after.jrh" { } }
}"#,
            vec![
                FakeMachine::new("bad", MachineKind::Container, &sh),
                FakeMachine::new("slow", MachineKind::Container, &sh),
                FakeMachine::new("after", MachineKind::Container, &sh),
            ],
        );
        // "bad" fails only once "slow" has begun: a fixed sleep in bad.jrh
        // lost that race on a loaded host. The gate holds bad's script
        // thread in its `lab.log("bad-waits")` until "slow-begin" is said,
        // for at most 10 s, so a slow that never begins still fails the
        // assert below rather than hanging.
        let (numbered_sink, said) = numbered(&sh);
        let began_slow = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let sink: crate::scripting::OutputSink = {
            let began_slow = began_slow.clone();
            Arc::new(move |s: String| {
                let (flag, cv) = &*began_slow;
                if s.contains("bad: bad-waits") {
                    numbered_sink(s);
                    let guard = flag.lock().unwrap();
                    let _ = cv
                        .wait_timeout_while(guard, Duration::from_secs(10), |b| !*b)
                        .unwrap();
                    return;
                }
                let begins = s.contains("slow: slow-begin");
                numbered_sink(s);
                if begins {
                    *flag.lock().unwrap() = true;
                    cv.notify_all();
                }
            })
        };
        let began = std::time::Instant::now();
        let err = tokio::time::timeout(Duration::from_secs(20), lab.up(&[], sink))
            .await
            .expect("up returned once the steps stopped")
            .expect_err("a failed step fails up");
        assert!(began.elapsed() < Duration::from_secs(20));
        let err = format!("{err:#}");
        assert!(err.contains("bad: provision bad.jrh"), "{err}");
        assert!(err.contains("bad-step-failed"), "{err}");
        let said = said.lock().unwrap();
        let has = |needle: &str| said.iter().any(|(_, s)| s.contains(needle));
        assert!(has("slow: slow-begin") && !has("slow-end"), "{said:?}");
        assert!(has("slow: provisioning cancelled"), "{said:?}");
        assert!(
            !has("after-begin"),
            "a step waiting on the failure ran: {said:?}"
        );
    }

    /// `down` runs the waves leaves-first: a dependency outlives the machines
    /// that need it to shut down cleanly.
    #[tokio::test]
    async fn down_stops_dependents_before_their_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let db = FakeMachine::new("db", MachineKind::Vm, &sh);
        let web = FakeMachine::new("web", MachineKind::Container, &sh);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  container "db" { image = "db:1" }
  container "web" { image = "web:1" depends_on = ["db"] }
}"#,
            vec![db.clone(), web.clone()],
        );
        lab.down(&[], false).await.expect("down");

        let log = sh.log.lock().await.clone();
        let idx = |needle: &str| log.iter().position(|l| l.ends_with(needle)).unwrap();
        assert!(
            idx("web:stop") < idx("db:stop"),
            "the dependency was stopped first: {log:?}"
        );
    }

    const TWO_DEPENDENT: &str = r#"import <vmlab.wcl>
lab "t" {
  container "a" { image = "a:1" }
  container "b" { image = "b:1" depends_on = ["a"] }
}"#;

    /// Review lab-lifecycle F2 (card #547). A full `down` that arrives while
    /// an `up` is starting a machine must leave nothing running: the start
    /// under way is stopped once it has something to stop, and the `up` boots
    /// no later wave. Before the fix `down` found "a" with nothing to stop
    /// and returned, "a" then booted, and "b" booted after it.
    #[tokio::test]
    async fn a_down_leaves_no_machine_running_behind_an_up_under_way() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let hold = Hold::new();
        let a = FakeMachine::held("a", &sh, Some(&hold), None);
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b.clone()]);

        let up = tokio::spawn({
            let lab = lab.clone();
            async move { lab.up(&[], quiet()).await }
        });
        hold.reached().await;
        let down = tokio::spawn({
            let lab = lab.clone();
            async move { lab.down(&[], false).await }
        });
        run_until_stalled().await;
        hold.release();
        down.await.unwrap().expect("down");
        let up = up.await.unwrap();

        assert_eq!(
            a.state().await,
            PowerState::Stopped,
            "\"a\" outlived the down"
        );
        assert_eq!(
            b.state().await,
            PowerState::Stopped,
            "\"b\" outlived the down"
        );
        assert_eq!(
            b.starts.load(Ordering::SeqCst),
            0,
            "the up booted a later wave after the down"
        );
        assert!(up.is_err(), "the up reported a lab it did not bring up");
    }

    const TWO_SIBLINGS: &str = r#"import <vmlab.wcl>
lab "t" {
  container "a" { image = "a:1" }
  container "b" { image = "b:1" }
}"#;

    /// Review lab-lifecycle-2 F17 (card #980). When one machine of a wave
    /// fails its start, `up` gives up on the rest of the wave. A sibling
    /// whose start is under way must not be left `Starting` for the life of
    /// the daemon: it ends `Stopped`, and it keeps its start lock until it
    /// has, so no stop or start acts on it half-made. Before the fix the
    /// start was dropped where it stood and "a" stayed `Starting`.
    #[tokio::test]
    async fn a_failed_sibling_leaves_no_machine_starting() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let starting = Hold::new();
        let failing = Hold::new();
        let a = FakeMachine::with("a", &sh, |m| m.hold_starting = Some(starting.clone()));
        let b = FakeMachine::with("b", &sh, |m| m.fail_start = Some(failing.clone()));
        let lab = lab_of(dir.path(), TWO_SIBLINGS, vec![a.clone(), b.clone()]);

        let up = tokio::spawn({
            let lab = lab.clone();
            async move { lab.up(&[], quiet()).await }
        });
        starting.reached().await;
        failing.reached().await;
        failing.release();
        let failed = up.await.unwrap().expect_err("\"b\" failed its start");
        assert!(
            format!("{failed:#}").contains("b: the hypervisor refused it"),
            "{failed:#}"
        );
        starting.release();
        // A start that outlived its `up` holds the lock to its end.
        drop(lab.starts.hold("a").await);

        assert_eq!(
            a.state().await,
            PowerState::Stopped,
            "the up that failed left \"a\" in this state"
        );
    }

    /// Review lab-lifecycle-2 F21 (card #980). A `vm stop` that arrives
    /// while a start of the machine has no emulator yet waits for the start
    /// and then stops what it made. Before the fix it found nothing to stop,
    /// answered success, and the machine booted behind it.
    #[tokio::test]
    async fn a_vm_stop_stops_a_start_under_way() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let hold = Hold::new();
        let a = FakeMachine::held("a", &sh, Some(&hold), None);
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b]);

        let start = tokio::spawn({
            let lab = lab.clone();
            async move { lab.start_machine("a").await }
        });
        hold.reached().await;
        let stop = tokio::spawn({
            let lab = lab.clone();
            async move { lab.stop_machine("a", false).await }
        });
        run_until_stalled().await;
        hold.release();
        stop.await.unwrap().expect("stop");
        let _ = start.await.unwrap();

        assert_eq!(
            a.state().await,
            PowerState::Stopped,
            "\"a\" runs after its stop answered success"
        );
    }

    #[tokio::test]
    async fn cancelling_a_script_after_stop_still_finishes_the_restart() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let settle = Hold::new();
        let a = FakeMachine::held("a", &sh, None, Some(&settle));
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b]);
        lab.start_machine("a").await.expect("start");

        let token = tokio_util::sync::CancellationToken::new();
        let run = tokio::spawn(crate::scripting::run_script_source(
            lab.clone(),
            r#"use vmlab
fn main(lab: Lab) { let r = lab.container("a").expect("container").restart() }
"#
            .into(),
            "restart.jrh",
            dir.path().to_path_buf(),
            Some(crate::scripting::ScriptOwner::provision("a").cancelled_by(token.clone())),
            None,
            Arc::new(|_| {}),
        ));
        let timeout = Duration::from_secs(5);
        tokio::time::timeout(timeout, settle.reached())
            .await
            .expect("restart reached the wait after stop");
        assert_eq!(a.state().await, PowerState::Stopped);
        token.cancel();
        let err = tokio::time::timeout(timeout, run)
            .await
            .expect("script stopped waiting")
            .expect("script task")
            .expect_err("cancelled script completed");
        assert!(err.is::<crate::scripting::ScriptCancelled>(), "{err:#}");

        settle.release();
        // The double also pauses our own wait_state call.
        settle.release();
        a.wait_state(PowerState::Running, timeout).await.unwrap();
        assert_eq!(a.starts.load(Ordering::SeqCst), 2);
    }

    /// F21's second half. A `down` requested while a restart is still
    /// stopping the machine invalidates the restart's start ticket, even
    /// while the two stops wait for the same machine lock.
    #[tokio::test]
    async fn a_restart_boots_nothing_behind_a_down() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let hold = Hold::new();
        let a = FakeMachine::with("a", &sh, |m| m.hold_first_stop = Some(hold.clone()));
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b]);
        lab.start_machine("a").await.expect("start");

        let restart = tokio::spawn({
            let lab = lab.clone();
            async move { lab.restart_machine("a", false, &quiet()).await }
        });
        hold.reached().await;
        let subset = ["a".to_string()];
        let down = lab.down(&subset, false);
        tokio::pin!(down);
        assert!(futures::poll!(&mut down).is_pending());
        hold.release();
        down.await.expect("down");
        let restarted = restart.await.unwrap();

        assert_eq!(
            a.state().await,
            PowerState::Stopped,
            "the restart booted \"a\" after its down answered success"
        );
        assert_eq!(a.starts.load(Ordering::SeqCst), 1);
        assert!(
            restarted.is_err(),
            "the restart reported a machine it did not boot"
        );
    }

    /// Review lab-lifecycle F4 (card #547). A start of the machine that
    /// arrives between a destroy's stop and its removal waits for the
    /// removal (or is refused), so the machine never runs on unlinked disks.
    /// Before the fix it booted at once and its directory was removed under
    /// it.
    #[tokio::test]
    async fn a_machine_destroy_excludes_a_concurrent_start() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let hold = Hold::new();
        let a = FakeMachine::held("a", &sh, None, Some(&hold));
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b]);
        let disk = a.dir.join("disk0.qcow2");
        std::fs::create_dir_all(&a.dir).unwrap();
        std::fs::write(&disk, b"disk").unwrap();

        let destroy = tokio::spawn({
            let lab = lab.clone();
            async move { lab.destroy_machine("a", false).await }
        });
        hold.reached().await;
        let start = tokio::spawn({
            let lab = lab.clone();
            async move { lab.start_machine("a").await }
        });
        run_until_stalled().await;
        hold.release();
        destroy.await.unwrap().expect("destroy");
        let started = start.await.unwrap();

        let running = a.state().await != PowerState::Stopped;
        match started {
            Ok(()) => assert!(
                running && disk.exists(),
                "the start succeeded, so \"a\" runs with its disk: running {running}, disk {}",
                disk.exists()
            ),
            Err(_) => assert!(
                !running && !a.dir.exists(),
                "the start was refused, so \"a\" is stopped and gone"
            ),
        }
    }

    /// The other order of F4: the start is under way when the destroy
    /// arrives. The destroy waits until the start has something to stop,
    /// stops it, and only then removes the disks.
    #[tokio::test]
    async fn a_machine_destroy_stops_a_start_under_way_before_it_removes_the_disks() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let hold = Hold::new();
        let a = FakeMachine::held("a", &sh, Some(&hold), None);
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b]);

        let start = tokio::spawn({
            let lab = lab.clone();
            async move { lab.start_machine("a").await }
        });
        hold.reached().await;
        let destroy = tokio::spawn({
            let lab = lab.clone();
            async move { lab.destroy_machine("a", false).await }
        });
        run_until_stalled().await;
        hold.release();
        destroy.await.unwrap().expect("destroy");
        let _ = start.await.unwrap();

        assert_eq!(
            a.state().await,
            PowerState::Stopped,
            "\"a\" runs after its destroy returned"
        );
        assert!(!a.dir.exists(), "the destroy left the directory");
    }

    /// F4 for the whole lab: once `destroy` has begun, a start is refused,
    /// so nothing boots between its stop and the removal of `.vmlab/`.
    #[tokio::test]
    async fn a_lab_destroy_refuses_a_start() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let hold = Hold::new();
        let a = FakeMachine::held("a", &sh, None, Some(&hold));
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b]);

        let destroy = tokio::spawn({
            let lab = lab.clone();
            async move { lab.destroy(false).await }
        });
        hold.reached().await;
        let started = lab.start_machine("a").await;
        hold.release();
        destroy.await.unwrap().expect("destroy");

        assert!(started.is_err(), "a start was accepted during the destroy");
        assert_eq!(a.starts.load(Ordering::SeqCst), 0);
        assert_eq!(a.state().await, PowerState::Stopped);
    }

    /// F2's teardown: a daemon that stops its lab to exit takes no start
    /// afterwards, from `up`, from a single start or from a handler.
    #[tokio::test]
    async fn a_lab_stopped_for_exit_takes_no_start() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let a = FakeMachine::new("a", MachineKind::Container, &sh);
        let b = FakeMachine::new("b", MachineKind::Container, &sh);
        let lab = lab_of(dir.path(), TWO_DEPENDENT, vec![a.clone(), b.clone()]);
        lab.start_machine("a").await.expect("start");

        lab.stop_for_exit().await;

        assert_eq!(a.state().await, PowerState::Stopped);
        let refused = lab.start_machine("a").await.unwrap_err();
        assert!(
            refused.to_string().contains("shutting down"),
            "the refusal names the reason: {refused}"
        );
        assert!(lab.up(&[], quiet()).await.is_err());
        assert!(lab.restart_machine("b", true, &quiet()).await.is_err());
        assert_eq!(a.starts.load(Ordering::SeqCst), 1);
        assert_eq!(b.starts.load(Ordering::SeqCst), 0);
    }

    /// Teardown iterates machines once: both kinds are stopped, and neither
    /// needs the runtime to know which it is holding.
    #[tokio::test]
    async fn destroy_stops_and_clears_every_kind() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let vm = FakeMachine::new("dc01", MachineKind::Vm, &sh);
        let ct = FakeMachine::new("web", MachineKind::Container, &sh);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  container "dc01" { image = "a:1" }
  container "web" { image = "b:1" }
}"#,
            vec![vm.clone(), ct.clone()],
        );
        lab.destroy_machine("dc01", false)
            .await
            .expect("destroy dc01");
        lab.destroy_machine("web", false)
            .await
            .expect("destroy web");
        assert_eq!(vm.stops.load(Ordering::SeqCst), 1);
        assert_eq!(ct.stops.load(Ordering::SeqCst), 1);
    }

    /// The budgets the four "wait until ready" implementations used to
    /// disagree about, pinned to the values they converged on. A VM waits 600s
    /// because it may be running a Windows first-boot through a settle reboot;
    /// a container waits 300s because its entrypoint starts fast and its
    /// healthcheck governs the rest.
    #[test]
    fn readiness_budgets_are_per_machine_and_pinned() {
        assert_eq!(
            crate::labd::machine::DEFAULT_READY_TIMEOUT,
            Duration::from_secs(300),
            "a container (and any machine that does not override) waits 300s"
        );
        assert_eq!(
            crate::labd::vm::VM_READY_TIMEOUT,
            Duration::from_secs(600),
            "a VM waits 600s"
        );
    }

    /// A relative `disk { from }` names a folder under the lab root, not the
    /// daemon's working directory; an absolute one is left as written.
    #[test]
    fn disk_from_folders_resolve_against_the_lab_root() {
        let root = std::path::Path::new("/labs/demo");
        let lab = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
            lab "l" {
                vm "v" {
                    template = "scratch"
                    arch = "x86_64"
                    disk = 1GiB
                    disk "rel" { from = "./payload/" }
                    disk "abs" { from = "/srv/payload" }
                    disk "blank" { size = 1GiB }
                }
            }"#,
            "<test>",
            root,
        )
        .expect("parse")
        .lab;
        let cfg = crate::labd::machine_build::rooted_vm_config(&lab.vms[0], root);
        let from: Vec<_> = cfg.extra_disks.iter().map(|d| d.from.clone()).collect();
        assert_eq!(
            from,
            [
                Some(PathBuf::from("/labs/demo/payload/")),
                Some(PathBuf::from("/srv/payload")),
                None,
            ]
        );
    }

    /// Capabilities are probed, and a machine that reports none still answers
    /// the probe — nothing infers them from the kind.
    #[tokio::test]
    async fn capabilities_are_probed_not_inferred() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let m: Arc<dyn Machine> = FakeMachine::new("plain", MachineKind::Vm, &sh);
        let caps: Capabilities = m.capabilities().await;
        assert_eq!(caps.kind, MachineKind::Vm, "kind is reported…");
        assert!(!caps.display, "…but a VM double reports no display");
        assert!(!caps.console_log);
        assert!(!caps.reboot);
        assert!(!caps.healthcheck);
        assert!(caps.agent.is_empty());
        let status: MachineStatus = m.status().await;
        assert_eq!(status.name, "plain");
    }

    /// Every line `up` said, with its place on the machines' clock.
    type Said = Arc<std::sync::Mutex<Vec<(usize, String)>>>;

    /// What `up` says, numbered on the same clock as the machines' log.
    fn numbered(sh: &Shared) -> (crate::scripting::OutputSink, Said) {
        let said = Arc::new(std::sync::Mutex::new(Vec::<(usize, String)>::new()));
        let sink: crate::scripting::OutputSink = {
            let said = said.clone();
            let seq = sh.seq.clone();
            Arc::new(move |s: String| {
                let n = seq.fetch_add(1, Ordering::SeqCst);
                said.lock().unwrap().push((n, s));
            })
        };
        (sink, said)
    }

    /// A lab of one VM, "win", whose clone still owes the first boot
    /// `script` (its `firstboot.done` marker missing).
    fn owing_first_boot(dir: &std::path::Path, sh: &Shared, script: &str) -> Arc<LabRuntime> {
        lab_of(
            dir,
            r#"import <vmlab.wcl>
lab "t" {
  vm "win" { template = "x86_64/t" }
}"#,
            vec![FakeMachine::sharing(
                "win",
                sh,
                Duration::from_millis(0),
                Duration::from_secs(10),
                Some(script),
            )],
        )
    }

    /// How many times `said` reports a first boot starting.
    fn first_boots_run(said: &Said) -> usize {
        said.lock()
            .unwrap()
            .iter()
            .filter(|(_, s)| s.starts_with("first-boot: provisioning win"))
            .count()
    }

    const FIRST_BOOT: &str = "use vmlab\n\nfn main(lab: Lab) {\n    vmlab::sleep_ms(300)\n}\n";

    #[tokio::test(start_paused = true)]
    async fn a_first_boot_past_its_timeout_stops_its_script() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = owing_first_boot(
            dir.path(),
            &sh,
            r#"use vmlab
fn main(lab: Lab) {
    let m = lab.this_vm().expect("vm")
    lab.log("at the gate")
    let w = m.wait_shutdown(100000)
    lab.log("still here")
    let s = m.start()
}
"#,
        );
        lab.start_machine("win").await.unwrap();
        let m = lab.machine("win").unwrap();
        m.wait_agent_up(m.ready_timeout()).await.unwrap();

        let (sink, said) = numbered(&sh);
        let (entered, at_gate) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let gate = std::sync::Mutex::new(Some((entered, held)));
        let output: crate::scripting::OutputSink = Arc::new(move |line| {
            if line == "at the gate\n" {
                let (entered, held) = gate.lock().unwrap().take().unwrap();
                entered.send(()).unwrap();
                let _ = held.recv();
            }
            sink(line);
        });
        let restarts = UpRestarts::default();
        let mut run = std::pin::pin!(lab.run_first_boot(&m, &output, &restarts));
        tokio::select! {
            result = &mut run => panic!("first boot finished before reaching the gate: {result:?}"),
            entered = at_gate => entered.unwrap(),
        }
        // The output sink holds the blocking thread while Tokio delivers the deadline.
        let mut deadline = std::pin::pin!(tokio::time::sleep(Duration::from_secs(1800)));
        assert!(futures::poll!(&mut deadline).is_pending());
        tokio::time::advance(Duration::from_secs(1801)).await;
        deadline.await;
        let at_deadline = futures::poll!(&mut run);
        let claimed = lab.first_boots.lock_recover().contains("win");
        release.send(()).unwrap();

        assert!(
            at_deadline.is_pending(),
            "timeout returned with a live script"
        );
        assert!(claimed, "first-boot claim released with a live script");
        let err = run.await.unwrap_err();
        assert_eq!(err.to_string(), "first-boot win: timed out after 1800s");
        assert!(m.pending_first_boot().is_some());
        assert!(lab.first_boots.lock_recover().is_empty());
        assert!(
            !said
                .lock()
                .unwrap()
                .iter()
                .any(|(_, s)| s == "still here\n")
        );
        assert_eq!(
            sh.log
                .lock()
                .await
                .iter()
                .filter(|s| s.ends_with(":win:start"))
                .count(),
            1
        );
    }

    /// A start outside `up` runs a first boot the clone still owes, as `up`
    /// would, and the machine ends ready; once run, it is not run again (V6).
    #[tokio::test]
    async fn a_start_outside_up_runs_an_owed_first_boot() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = owing_first_boot(dir.path(), &sh, FIRST_BOOT);
        let (sink, said) = numbered(&sh);
        lab.start_machine("win").await.unwrap();
        let m = lab.machine("win").unwrap();
        assert!(!m.is_ready().await, "ready before its first boot ran");
        tokio::time::timeout(
            Duration::from_secs(30),
            lab.run_owed_first_boot("win", &sink),
        )
        .await
        .expect("first boot finishes")
        .unwrap();
        assert!(m.pending_first_boot().is_none());
        assert!(m.is_ready().await, "not ready after its first boot");
        assert_eq!(first_boots_run(&said), 1);

        lab.restart_machine("win", false, &sink).await.unwrap();
        assert_eq!(first_boots_run(&said), 1, "the first boot ran twice");
    }

    /// `vm restart` of a machine still owing its first boot runs it (V6).
    #[tokio::test]
    async fn a_restart_runs_an_owed_first_boot() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = owing_first_boot(dir.path(), &sh, FIRST_BOOT);
        let (sink, said) = numbered(&sh);
        lab.start_machine("win").await.unwrap();
        tokio::time::timeout(
            Duration::from_secs(30),
            lab.restart_machine("win", false, &sink),
        )
        .await
        .expect("restart finishes")
        .unwrap();
        let m = lab.machine("win").unwrap();
        assert!(m.pending_first_boot().is_none());
        assert!(m.is_ready().await);
        assert_eq!(first_boots_run(&said), 1);
    }

    /// Two starters at once run one first boot between them: the second
    /// finds it claimed and leaves it to the first (V6).
    #[tokio::test]
    async fn concurrent_starters_run_one_first_boot() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = owing_first_boot(dir.path(), &sh, FIRST_BOOT);
        let (sink, said) = numbered(&sh);
        lab.start_machine("win").await.unwrap();
        let (a, b) = tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(
                lab.run_owed_first_boot("win", &sink),
                lab.run_owed_first_boot("win", &sink)
            )
        })
        .await
        .expect("both return");
        a.unwrap();
        b.unwrap();
        assert_eq!(first_boots_run(&said), 1);
        assert!(lab.machine("win").unwrap().pending_first_boot().is_none());
        assert!(lab.first_boots.lock_recover().is_empty(), "claim kept");
    }

    /// A first-boot script that restarts its own guest — a rename, a domain
    /// join — does not start its own first boot again from inside itself (V6).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_first_boot_restarting_its_guest_does_not_run_itself_again() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = owing_first_boot(
            dir.path(),
            &sh,
            "use vmlab\n\nfn main(lab: Lab) {\n    let vm = lab.this_vm().expect(\"no target vm\")\n    vm.restart().expect(\"restart\")\n}\n",
        );
        let (sink, said) = numbered(&sh);
        tokio::time::timeout(Duration::from_secs(30), lab.up(&[], sink))
            .await
            .expect("up finishes")
            .expect("up");
        assert_eq!(first_boots_run(&said), 1);
        let m = lab.machine("win").unwrap();
        assert!(m.pending_first_boot().is_none());
        assert!(m.is_ready().await);
    }

    /// A first-boot script outlasting the mount task's wait for readiness no
    /// longer costs the machine its shares (#153): the mounts start once the
    /// script is done, so a slow first boot mounts them like any other.
    #[tokio::test]
    async fn a_first_boot_longer_than_the_ready_wait_still_mounts_its_shares() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "win" { template = "x86_64/t" }
}"#,
            vec![FakeMachine::sharing(
                "win",
                &sh,
                Duration::from_millis(100),
                Duration::from_millis(500),
                Some("use vmlab\n\nfn main(lab: Lab) {\n    vmlab::sleep_ms(1500)\n}\n"),
            )],
        );
        let (sink, said) = numbered(&sh);
        tokio::time::timeout(Duration::from_secs(30), lab.up(&[], sink))
            .await
            .expect("up finishes")
            .expect("up");
        assert!(
            sh.log
                .lock()
                .await
                .iter()
                .any(|l| l.ends_with(":win:mounted")),
            "the share never mounted"
        );
        let said = said.lock().unwrap();
        assert!(
            !said.iter().any(|(_, s)| s.contains("will not mount")),
            "{said:?}"
        );
    }

    /// A machine's provisions start once its shares have mounted, not while
    /// the mount is still running (#153): a step may read the share.
    #[tokio::test]
    async fn a_machines_provisions_wait_for_its_shares_to_mount() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        std::fs::write(
            dir.path().join("p.jrh"),
            "use vmlab\n\nfn main(lab: Lab) {\n}\n",
        )
        .unwrap();
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "win" {
    template = "x86_64/t"
    provision "p.jrh" { }
  }
}"#,
            vec![FakeMachine::sharing(
                "win",
                &sh,
                Duration::from_millis(1500),
                Duration::from_secs(10),
                None,
            )],
        );
        let (sink, said) = numbered(&sh);
        tokio::time::timeout(Duration::from_secs(30), lab.up(&[], sink))
            .await
            .expect("up finishes")
            .expect("up");
        let mounted = sh
            .log
            .lock()
            .await
            .iter()
            .find(|l| l.ends_with(":win:mounted"))
            .and_then(|l| l.split(':').next()?.parse::<usize>().ok())
            .expect("the share never mounted");
        let said = said.lock().unwrap();
        let provision = said
            .iter()
            .find(|(_, s)| s.starts_with("win: provision p.jrh"))
            .map(|(n, _)| *n)
            .expect("the provision never ran");
        assert!(
            mounted < provision,
            "the provision started before the share mounted: {said:?}"
        );
        assert!(
            said.iter()
                .any(|(_, s)| s.contains("waiting for its shares to mount")),
            "{said:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_windows_smb_mount_blocks_provisioning() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        std::fs::write(
            dir.path().join("p.jrh"),
            "use vmlab\n\nfn main(lab: Lab) {\n}\n",
        )
        .unwrap();
        let calls = Arc::new(AtomicU32::new(0));
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "win" {
    template = "x86_64/t"
    provision "p.jrh" { }
  }
}"#,
            vec![FakeMachine::failing_mount("win", &sh, Arc::clone(&calls))],
        );
        let (sink, said) = numbered(&sh);
        let error = format!("{:#}", lab.up(&[], sink).await.unwrap_err());
        assert!(error.contains("\"win\""), "{error}");
        assert!(
            error.contains("SMB share \"data\" did not mount"),
            "{error}"
        );
        assert!(error.contains("Access is denied"), "{error}");
        assert!(calls.load(Ordering::SeqCst) > 1);
        assert!(
            !said
                .lock()
                .unwrap()
                .iter()
                .any(|(_, line)| line.contains("provision p.jrh"))
        );
    }

    /// An online restore sets the guest clock unless the machine declares it
    /// should not (#157); one it should set but cannot is a warning the
    /// restore answers with, never a failed restore.
    #[tokio::test(start_paused = true)]
    async fn an_online_restore_sets_the_clock_or_says_why_not() {
        use crate::config::model::Clock;
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let fixed = Clock::Fixed(chrono::DateTime::UNIX_EPOCH);
        let mut host = FakeMachine::clocked("host", &sh, Clock::Host);
        Arc::get_mut(&mut host).unwrap().agent_stamped = false;
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "host" { template = "x86_64/t" }
  vm "kept" { template = "x86_64/t" }
  vm "pinned" { template = "x86_64/t" }
}"#,
            vec![
                host,
                FakeMachine::clocked("kept", &sh, Clock::Snapshot),
                FakeMachine::clocked("pinned", &sh, fixed),
            ],
        );
        for name in ["host", "kept", "pinned"] {
            assert!(lab.snapshot(name, "s1").await.unwrap(), "{name}: online");
        }
        // An unstamped guest's failed handshake must not use the retry budget.
        let warnings =
            tokio::time::timeout(Duration::from_secs(1), lab.restore("host", "s1", false))
                .await
                .expect("restore returns")
                .expect("restore succeeds without the clock");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("\"host\": the guest clock was not set")
                && warnings[0].contains("no agent in an unstamped template"),
            "{warnings:?}"
        );
        for name in ["kept", "pinned"] {
            let warnings = lab.restore(name, "s1", false).await.unwrap();
            assert!(warnings.is_empty(), "{name}: {warnings:?}");
        }
    }

    /// A snapshot records the hypervisor that took it, and an online one
    /// refuses to restore under another, naming the one that took it; an
    /// offline one restores under either (§22, D31).
    #[tokio::test]
    async fn an_online_snapshot_restores_only_under_the_hypervisor_that_took_it() {
        use crate::config::hypervisor::HypervisorKind;
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" {
  vm "warm" { template = "x86_64/t" clock = "snapshot" }
  vm "cold" { template = "x86_64/t" }
}"#,
            vec![
                FakeMachine::clocked("warm", &sh, crate::config::model::Clock::Snapshot),
                FakeMachine::new("cold", MachineKind::Vm, &sh),
            ],
        );
        assert!(lab.snapshot("warm", "s1").await.unwrap());
        assert!(!lab.snapshot("cold", "s1").await.unwrap());
        // Recorded as the machine's own hypervisor at capture.
        assert_eq!(
            lab.state.lock().await.machines["warm"].snapshots["s1"].hypervisor,
            HypervisorKind::Qemu
        );
        // As if both had been taken while the machines ran on vmlab-hv.
        {
            let mut state = lab.state.lock().await;
            for m in ["warm", "cold"] {
                state
                    .machine_mut(m)
                    .snapshots
                    .get_mut("s1")
                    .unwrap()
                    .hypervisor = HypervisorKind::Vmlab;
            }
        }
        let err = lab.restore("warm", "s1", false).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("taken online under vmlab"), "{msg}");
        assert!(msg.contains("now runs on qemu"), "{msg}");
        assert!(
            err.downcast_ref::<crate::proto::CommandError>().is_some(),
            "a conflict, not an internal error: {msg}"
        );
        lab.restore("cold", "s1", false)
            .await
            .expect("offline restores across");
    }

    /// `up` reports a share that gave up, and one still retrying when its
    /// wait ran out, without waiting for the retrying one to finish.
    #[tokio::test(start_paused = true)]
    async fn up_reports_unmountable_and_still_retrying_shares_within_its_hold() {
        let gave_up = Arc::new(MountReport::default());
        gave_up.planned(
            ["data"],
            &[],
            crate::smb::steps::RetryPolicy::MOUNT.deadline,
        );
        gave_up.ready();
        gave_up.gave_up(Some("data"), "`mount` refused: exited 64: not empty");
        let retrying = Arc::new(MountReport::default());
        retrying.planned(["src"], &[], crate::smb::steps::RetryPolicy::MOUNT.deadline);
        retrying.ready();
        retrying.attempt_failed(
            Some("src"),
            0,
            Duration::from_secs(1),
            "exited 1: no such device",
        );
        let mounts = vec![
            ShareMounts {
                machine: "win".into(),
                report: gave_up,
                task: tokio::spawn(async {}),
            },
            ShareMounts {
                machine: "lin".into(),
                report: retrying,
                task: tokio::spawn(std::future::pending()),
            },
        ];
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink: crate::scripting::OutputSink = {
            let lines = Arc::clone(&lines);
            Arc::new(move |l| lines.lock().unwrap().push(l))
        };
        let started = tokio::time::Instant::now();
        report_share_mounts(mounts, MOUNT_REPORT_HOLD, &sink).await;
        assert_eq!(
            started.elapsed(),
            MOUNT_REPORT_HOLD,
            "the hold bounds the wait"
        );
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].contains("\"win\": share \"data\" will not mount: `mount` refused"),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("\"lin\": share \"src\" not mounted yet, still retrying"),
            "{lines:?}"
        );
    }

    /// A lab of one VM, "lin", whose share never mounts, brought up: `up`
    /// returns after its report hold with the mount task still retrying.
    async fn up_with_a_mount_that_never_succeeds(
        dir: &std::path::Path,
    ) -> (Arc<LabRuntime>, Arc<AtomicU32>) {
        let sh = shared(dir);
        let calls = Arc::new(AtomicU32::new(0));
        let lab = lab_of(
            dir,
            r#"import <vmlab.wcl>
lab "t" {
  vm "lin" { template = "x86_64/t" }
}"#,
            vec![FakeMachine::failing_mount("lin", &sh, Arc::clone(&calls))],
        );
        let (sink, _said) = numbered(&sh);
        lab.up(&[], sink).await.expect("up");
        assert!(calls.load(Ordering::SeqCst) > 1, "the mount is retrying");
        let task = lab.mount_tasks.lock_recover().get("lin").cloned();
        assert!(
            task.is_some_and(|t| !t.is_finished()),
            "still mounting after up"
        );
        (lab, calls)
    }

    /// The mount task stops with its machine (VML-32): within one tick of
    /// the stop it has ended, and no attempt runs after it.
    async fn assert_mounting_ended(lab: &LabRuntime, calls: &AtomicU32) {
        assert!(lab.mount_tasks.lock_recover().get("lin").is_none());
        tokio::task::yield_now().await;
        let seen = calls.load(Ordering::SeqCst);
        tokio::time::sleep(crate::smb::steps::RetryPolicy::MOUNT.deadline).await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            seen,
            "an attempt ran after the stop"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn vm_restart_resumes_mounting() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, calls) = up_with_a_mount_that_never_succeeds(dir.path()).await;
        let before = calls.load(Ordering::SeqCst);
        lab.restart_machine("lin", false, &daemon_log("lin"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(lab.mount_tasks.lock_recover().contains_key("lin"));
        assert!(calls.load(Ordering::SeqCst) > before);
        lab.stop_machine("lin", false).await.unwrap();
        assert_mounting_ended(&lab, &calls).await;
    }

    #[tokio::test(start_paused = true)]
    async fn vm_start_resumes_mounting_after_a_stop() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, calls) = up_with_a_mount_that_never_succeeds(dir.path()).await;
        lab.stop_machine("lin", false).await.unwrap();
        let before = calls.load(Ordering::SeqCst);
        super::super::start_machine_request(&lab, "lin", &daemon_log("lin"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(calls.load(Ordering::SeqCst) > before);
        lab.stop_machine("lin", false).await.unwrap();
        assert_mounting_ended(&lab, &calls).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_stop_ends_its_mount_task() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, calls) = up_with_a_mount_that_never_succeeds(dir.path()).await;
        let handle = lab.mount_tasks.lock_recover().get("lin").cloned().unwrap();
        lab.stop_machine("lin", false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(
            handle.is_finished(),
            "the task outlived its machine's stop by a tick"
        );
        assert_mounting_ended(&lab, &calls).await;
    }

    #[tokio::test(start_paused = true)]
    async fn down_ends_every_mount_task() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, calls) = up_with_a_mount_that_never_succeeds(dir.path()).await;
        let handle = lab.mount_tasks.lock_recover().get("lin").cloned().unwrap();
        lab.down(&[], false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(handle.is_finished(), "the task outlived down by a tick");
        assert_mounting_ended(&lab, &calls).await;
    }

    /// A mount task an earlier `up` left running is replaced by the next
    /// one rather than left beside it on the same guest.
    #[tokio::test(start_paused = true)]
    async fn the_next_up_replaces_a_mount_task_still_running() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, calls) = up_with_a_mount_that_never_succeeds(dir.path()).await;
        // Stand in a task of our own for the first `up`'s, so its end is
        // the replacement's doing and not a stop's. The real one is ended
        // here, since the registry no longer reaches it.
        let earlier = tokio::spawn(std::future::pending::<()>());
        let first = lab
            .mount_tasks
            .lock_recover()
            .insert("lin".into(), earlier.abort_handle())
            .expect("the first up's task");
        first.abort();
        let (sink, _said) = numbered(&shared(dir.path()));
        lab.up(&[], sink).await.expect("second up");
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(earlier.is_finished(), "the earlier task still runs");
        lab.down(&[], false).await.unwrap();
        assert_mounting_ended(&lab, &calls).await;
    }

    /// When every mount finishes, `up` does not wait out the hold.
    #[tokio::test(start_paused = true)]
    async fn up_does_not_wait_out_the_hold_once_mounts_finish() {
        let report = Arc::new(MountReport::default());
        report.planned(["src"], &[], crate::smb::steps::RetryPolicy::MOUNT.deadline);
        let task = {
            let report = Arc::clone(&report);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                report.ready();
                report.mounted("src");
            })
        };
        let started = tokio::time::Instant::now();
        let mounts = vec![ShareMounts {
            machine: "lin".into(),
            report,
            task,
        }];
        let said = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sink: crate::scripting::OutputSink = {
            let said = Arc::clone(&said);
            Arc::new(move |_| said.store(true, std::sync::atomic::Ordering::Relaxed))
        };
        report_share_mounts(mounts, MOUNT_REPORT_HOLD, &sink).await;
        assert_eq!(started.elapsed(), Duration::from_secs(2));
        assert!(
            !said.load(std::sync::atomic::Ordering::Relaxed),
            "all mounted says nothing"
        );
    }

    /// A machine whose share is waiting for Windows' SMB client at the end of
    /// the hold, under a task that ends after `after` with `end` done to the
    /// report, reported by `up`: what it printed and how long it took.
    async fn report_past_a_warm_up(
        after: Duration,
        end: impl FnOnce(&MountReport) + Send + 'static,
    ) -> (Vec<String>, Duration) {
        let report = Arc::new(MountReport::default());
        report.planned(
            ["data"],
            &[],
            crate::smb::steps::RetryPolicy::MOUNT.deadline,
        );
        report.ready();
        let task = {
            let report = Arc::clone(&report);
            tokio::spawn(async move {
                report.attempt_failed(
                    Some("data"),
                    0,
                    Duration::ZERO,
                    &format!("exited 1: {}", crate::smb::mount::CLIENT_NOT_RUNNING),
                );
                tokio::time::sleep(after).await;
                end(&report);
            })
        };
        let mounts = vec![ShareMounts {
            machine: "win".into(),
            report,
            task,
        }];
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink: crate::scripting::OutputSink = {
            let lines = Arc::clone(&lines);
            Arc::new(move |l| lines.lock().unwrap().push(l))
        };
        let started = tokio::time::Instant::now();
        report_share_mounts(mounts, MOUNT_REPORT_HOLD, &sink).await;
        let lines = lines.lock().unwrap().clone();
        (lines, started.elapsed())
    }

    /// #2300: on a first boot Windows' SMB client can start minutes after
    /// the guest is ready, past `up`'s hold. `up` waits for the share rather
    /// than returning with it unmounted and a later failure said nowhere but
    /// the log.
    #[tokio::test(start_paused = true)]
    async fn up_waits_past_its_hold_for_a_windows_smb_client_to_start() {
        let after = Duration::from_secs(150);
        let (lines, took) = report_past_a_warm_up(after, |r| r.mounted("data")).await;
        assert!(took >= after, "returned after {took:?}, before the mount");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("\"win\": waiting for its shares to mount"));
        assert_eq!(lines[1], "\"win\": shares mounted\n");
    }

    /// Once `up` waits, it waits for the end of the mount task, through a
    /// failure after the client started too. Seen live on helios: the first
    /// `cmdkey` after the Workstation service started timed out, the next
    /// attempt passed, and the share mounted 70 seconds later.
    #[tokio::test(start_paused = true)]
    async fn up_waits_through_a_failure_after_the_smb_client_started() {
        let (lines, took) = report_past_a_warm_up(Duration::from_secs(120), |r| {
            r.attempt_failed(
                Some("data"),
                0,
                Duration::from_secs(30),
                "exec `cmdkey /add:10.0.0.1` timed out after 30s",
            );
        })
        .await;
        assert!(took >= Duration::from_secs(120), "returned after {took:?}");
        assert!(lines[0].contains("\"win\": waiting for its shares to mount"));
        // The task here ends at that failure, so the share is reported as
        // the task left it, never as still being tried.
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].starts_with("WARNING: \"win\": share \"data\" was not mounted"),
            "{lines:?}"
        );
        assert!(!lines[1].contains("still retrying"), "{lines:?}");
    }

    /// And when the share never mounts, `up` ends naming it and the reason.
    #[tokio::test(start_paused = true)]
    async fn up_names_a_share_that_gave_up_after_its_wait_for_the_smb_client() {
        let after = Duration::from_secs(300);
        let reason = format!(
            "`cmd` still failing after 5m00s of retries (31 attempts): {}",
            crate::smb::mount::CLIENT_NOT_RUNNING
        );
        let gave_up = reason.clone();
        let (lines, took) =
            report_past_a_warm_up(after, move |r| r.gave_up(Some("data"), &gave_up)).await;
        assert!(took >= after, "returned after {took:?}, before the give-up");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(
            lines[1],
            format!("WARNING: \"win\": share \"data\" will not mount: {reason}\n")
        );
    }

    // ---- host USB passthrough (§5.2.1) ---------------------------------------

    /// A lab of two USB-capable VM doubles `a` and `b` and a container `web`,
    /// reading the fake sysfs of `usb::tests::fake_sysfs`, with device nodes
    /// for both flash drives this process can open and a receiver node it
    /// cannot.
    fn usb_lab(dir: &std::path::Path) -> (Arc<LabRuntime>, tempfile::TempDir, Arc<FakeMachine>) {
        usb_lab_with_supervisor(dir, None)
    }

    fn usb_lab_with_supervisor(
        dir: &std::path::Path,
        supervisor: Option<std::path::PathBuf>,
    ) -> (Arc<LabRuntime>, tempfile::TempDir, Arc<FakeMachine>) {
        use std::os::unix::fs::PermissionsExt;
        let sh = shared(dir);
        let sys = crate::usb::tests::fake_sysfs();
        let dev = dir.join("dev");
        std::fs::create_dir_all(dev.join("001")).unwrap();
        for (n, mode) in [("006", 0o666), ("007", 0o666), ("015", 0o444)] {
            let node = dev.join("001").join(n);
            // A second lab can share this tree, including the read-only receiver.
            if !node.exists() {
                std::fs::write(&node, b"").unwrap();
                std::fs::set_permissions(&node, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        }
        let a = FakeMachine::usb_vm("a", &sh);
        let b = FakeMachine::usb_vm("b", &sh);
        let web = FakeMachine::new("web", MachineKind::Container, &sh);
        let config = crate::config::load_lab_source(
            "import <vmlab.wcl>\nlab \"t\" {\n  vm \"a\" { template = \"x86_64/t\" usb = true }\n  \
             vm \"b\" { template = \"x86_64/t\" usb = true }\n  container \"web\" { image = \"web:1\" }\n}\n",
            "<test>",
            dir,
        )
        .expect("lab source");
        let mut usb = super::super::usb::UsbHost::fake(sys.path().to_path_buf(), dev);
        usb.supervisor = supervisor;
        let lab =
            LabRuntime::with_machines_on(config, vec![a.clone(), b, web], usb).expect("runtime");
        (lab, sys, a)
    }

    /// A lab whose running dev machine `dev01` declares the workspace
    /// `./src`, holds the host USB device on port 1-10 and has the online
    /// record `s`. `refusal` is what the machine refuses an online restore
    /// with.
    async fn usb_dev_lab_with_an_online_record(
        dir: &std::path::Path,
        refusal: Option<&'static str>,
    ) -> (Arc<LabRuntime>, tempfile::TempDir, Arc<FakeMachine>) {
        std::fs::create_dir(dir.join("src")).unwrap();
        let sh = shared(dir);
        let sys = crate::usb::tests::fake_sysfs();
        let dev = dir.join("dev");
        std::fs::create_dir_all(dev.join("001")).unwrap();
        for n in ["006", "007", "015"] {
            std::fs::write(dev.join("001").join(n), b"").unwrap();
        }
        let mut machine = Arc::into_inner(FakeMachine::usb_vm("dev01", &sh)).unwrap();
        machine.restore_refused = refusal;
        let machine = Arc::new(machine);
        let config = crate::config::load_lab_source(
            "import <vmlab.wcl>\nlab \"t\" {\n  @dev(default = true, workspace = \"./src\") \
             vm \"dev01\" { template = \"x86_64/t\" usb = true }\n}\n",
            "<test>",
            dir,
        )
        .expect("lab source");
        let lab = LabRuntime::with_machines_on(
            config,
            vec![machine.clone()],
            super::super::usb::UsbHost::fake(sys.path().to_path_buf(), dev),
        )
        .expect("runtime");
        lab.state
            .lock()
            .await
            .machine_mut("dev01")
            .snapshots
            .insert(
                "s".into(),
                SnapshotRecord {
                    online: true,
                    taken_at: chrono::Utc::now(),
                    image_digest: None,
                    freeze_point: None,
                    frozen_in: None,
                    hypervisor: Machine::hypervisor(&*machine),
                    machine_digest: None,
                },
            );
        lab.usb_attach("dev01", "port:1-10", false).await.unwrap();
        (lab, sys, machine)
    }

    /// What a refused online restore must have left alone: the USB device on
    /// the machine, the workspace ledger without a re-seed note, no syncer
    /// started, and the machine's `restore` never reached.
    async fn assert_the_refused_restore_changed_nothing(lab: &Arc<LabRuntime>, sh_log: &[String]) {
        use crate::labd::workspace::ledger::Ledger;
        assert_eq!(
            lab.usb_attached(Some("dev01")).await.unwrap().len(),
            1,
            "a refused restore unplugged the machine's USB device"
        );
        let started = lab.workspaces.is_running("dev01").await;
        lab.workspaces.stop_all().await;
        let ws = lab.workspace_of("dev01").expect("the workspace resolves");
        let ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        assert!(
            !ledger.reseed_owed,
            "a refused restore rewound nothing, and still ordered a re-seed"
        );
        assert!(!started, "a refused restore started a syncer");
        assert!(
            !sh_log.iter().any(|line| line.contains("restore:")),
            "{sh_log:?}"
        );
    }

    /// Review snapshots-2 F14: an online restore the machine refuses has
    /// moved nothing, so the lab must have moved nothing either. It used to
    /// unplug every host USB device and mark the workspace as rewound first,
    /// and with `--discard-guest-changes` the re-seed that followed
    /// overwrote guest work for a snapshot that was never restored.
    #[tokio::test]
    async fn a_refused_online_restore_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sys, machine) =
            usb_dev_lab_with_an_online_record(dir.path(), Some("injected online refusal")).await;

        let error = lab.restore("dev01", "s", true).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("injected online refusal"),
            "{error:#}"
        );
        let log = machine.log.lock().await.clone();
        assert_the_refused_restore_changed_nothing(&lab, &log).await;
    }

    /// Review snapshots-2 F14, the start gate: an online restore boots a
    /// stopped machine, so a lab that is going away refuses it. That refusal
    /// moves nothing either.
    #[tokio::test]
    async fn an_online_restore_the_start_gate_refuses_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sys, machine) = usb_dev_lab_with_an_online_record(dir.path(), None).await;
        lab.starts.close("shutting down");

        let error = lab.restore("dev01", "s", true).await.unwrap_err();
        assert!(format!("{error:#}").contains("shutting down"), "{error:#}");
        let log = machine.log.lock().await.clone();
        assert_the_refused_restore_changed_nothing(&lab, &log).await;
    }

    /// Review snapshots-2 F17, the freeze point: a restore of a freeze point
    /// that must refuse leaves a running machine running. It used to stop
    /// the machine first and read the disks second.
    #[tokio::test]
    async fn a_freeze_point_restore_that_must_refuse_does_not_stop_the_machine() {
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        // Running, and with no disk file: the plan has nothing to restore.
        let machine = FakeMachine::usb_vm("a", &sh);
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![machine.clone()],
        );
        lab.state.lock().await.machine_mut("a").snapshots.insert(
            "base".into(),
            SnapshotRecord {
                online: false,
                taken_at: chrono::Utc::now(),
                image_digest: None,
                freeze_point: Some(1),
                frozen_in: None,
                hypervisor: Machine::hypervisor(&*machine),
                machine_digest: None,
            },
        );

        let error = lab.restore("a", "base", false).await.unwrap_err();
        assert!(format!("{error:#}").contains("has no disk"), "{error:#}");
        assert_eq!(
            machine.stops.load(Ordering::SeqCst),
            0,
            "the machine was stopped for a restore that was then refused"
        );
        assert_eq!(machine.state().await, PowerState::Running);
    }

    #[tokio::test]
    async fn independent_labs_reserve_the_same_node_until_detach() {
        let dir = tempfile::tempdir().unwrap();
        let (first, _sys1, a) = usb_lab(dir.path());
        let (second, _sys2, _) = usb_lab(dir.path());
        // Neither lab can see the other through the supervisor.
        let log = a.log.lock().await;
        let mut attach = std::pin::pin!(first.usb_attach("a", "port:1-9", false));
        assert!(futures::poll!(&mut attach).is_pending());
        let err = second
            .usb_attach("b", "0781:5581@BB22", true)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already attached"), "{err}");
        assert!(second.usb_attached(None).await.unwrap().is_empty());
        drop(log);
        let held = attach.await.unwrap();
        second.usb_attach("b", "port:1-10", false).await.unwrap();
        a.usb_detach_fails.store(true, Ordering::SeqCst);
        assert!(first.usb_detach("a", None).await.is_err());
        assert!(second.usb_attach("b", "port:1-9", false).await.is_err());
        a.usb_detach_fails.store(false, Ordering::SeqCst);
        first.usb_detach("a", None).await.unwrap();
        // A caller retaining the returned metadata must not keep the lock.
        second.usb_attach("b", "port:1-9", false).await.unwrap();
        assert_eq!(held.device.port, "1-9");
    }

    #[tokio::test]
    async fn usb_mutations_wait_for_an_in_progress_attach() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sys, a) = usb_lab(dir.path());
        // Stop the fake just before it returns from device_add. The other
        // VM has no devices, so only the lab lock can delay its detach.
        let log = a.log.lock().await;
        let mut attach = std::pin::pin!(lab.usb_attach("a", "port:1-9", false));
        assert!(futures::poll!(&mut attach).is_pending());
        assert_eq!(a.usb_attached().await.len(), 1);
        let mut detach = std::pin::pin!(lab.usb_detach("b", None));
        let mut release = std::pin::pin!(lab.usb_release_for("b", "restore"));
        let mut sweep = std::pin::pin!(lab.usb_sweep());
        assert!(futures::poll!(&mut detach).is_pending());
        assert!(futures::poll!(&mut release).is_pending());
        assert!(futures::poll!(&mut sweep).is_pending());
        drop(log);
        attach.await.unwrap();
        assert!(detach.await.unwrap().is_empty());
        release.await;
        assert!(sweep.await);
    }

    #[tokio::test]
    async fn usb_attach_allows_detach_during_lookup_and_ignores_stale_local_holder() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("supervisor.sock");
        let (lab, _sys, _) = usb_lab_with_supervisor(dir.path(), Some(socket.clone()));
        let old = lab.usb_attach("a", "port:1-9", false).await.unwrap();
        let listener = tokio::net::UnixListener::bind(socket).unwrap();
        let mut attach = std::pin::pin!(lab.usb_attach("b", "port:1-9", false));
        let mut peer = tokio::select! {
            conn = listener.accept() => BufReader::new(conn.unwrap().0),
            result = &mut attach => panic!("attach skipped lookup: {result:?}"),
        };
        let mut line = String::new();
        tokio::select! {
            read = peer.read_line(&mut line) => assert!(read.unwrap() > 0),
            result = &mut attach => panic!("attach skipped reply: {result:?}"),
        }
        let mut detach = std::pin::pin!(lab.usb_detach("a", None));
        assert!(matches!(
            futures::poll!(&mut detach),
            std::task::Poll::Ready(Ok(_))
        ));

        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        let reply = crate::proto::Message::Resp {
            id: request["id"].as_u64().unwrap(),
            ok: Some(serde_json::json!([crate::usb::Listed {
                device: old.device,
                attached_to: Some("t/a".into()),
            }])),
            err: None,
            code: None,
        };
        let mut bytes = serde_json::to_vec(&reply).unwrap();
        bytes.push(b'\n');
        peer.get_mut().write_all(&bytes).await.unwrap();
        assert_eq!(attach.await.unwrap().machine, "b");
    }

    #[tokio::test]
    async fn usb_attach_refusals_and_detach() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sys, _a) = usb_lab(dir.path());
        let mut events = lab.events.subscribe();

        let got = lab.usb_attach("a", "0781:5581@BB22", false).await.unwrap();
        assert_eq!(got.device.port, "1-9");
        assert_eq!(got.qdev_id, "usbhost-1-9");
        let ev = events.recv().await.unwrap();
        assert_eq!(ev.event, "usb.attached");
        assert_eq!(ev.data["vm"], "a");
        assert_eq!(ev.data["port"], "1-9");

        let err = |r: Result<crate::usb::Attachment>| format!("{:#}", r.unwrap_err());
        // Held by another machine of this lab, named as lab/vm.
        let e = err(lab.usb_attach("b", "port:1-9", false).await);
        assert!(e.contains("already attached to t/a"), "{e}");
        // Ambiguous: both drives match.
        let e = err(lab.usb_attach("b", "0781:5581", false).await);
        assert!(e.contains("matches 2 USB devices"), "{e}");
        // A HID receiver wants --force, then a node this process can open.
        let e = err(lab.usb_attach("b", "046d:c547", false).await);
        assert!(e.contains("is a HID keyboard"), "{e}");
        if !nix::unistd::getuid().is_root() {
            let e = err(lab.usb_attach("b", "046d:c547", true).await);
            assert!(e.contains("cannot open") && e.contains("001/015"), "{e}");
            assert!(e.contains("sudo setfacl -m u:"), "{e}");
        }
        let e = err(lab.usb_attach("web", "port:1-10", false).await);
        assert!(e.contains("USB passthrough is for VMs"), "{e}");
        let e = err(lab.usb_attach("b", "mouse", false).await);
        assert!(e.contains("is not a USB selector"), "{e}");

        lab.usb_attach("b", "port:1-10", false).await.unwrap();
        assert_eq!(lab.usb_attached(None).await.unwrap().len(), 2);
        // The container holds nothing, and says so without refusing: the
        // supervisor asks every machine.
        assert!(lab.usb_attached(Some("web")).await.unwrap().is_empty());

        let gone = lab.usb_detach("a", Some("port:1-9")).await.unwrap();
        assert_eq!(gone.len(), 1);
        let e = format!(
            "{:#}",
            lab.usb_detach("a", Some("port:1-9")).await.unwrap_err()
        );
        assert!(e.contains("attached to \"a\""), "{e}");
        let gone = lab.usb_detach("b", None).await.unwrap();
        assert_eq!(gone[0].device.port, "1-10");
        assert!(lab.usb_attached(None).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn hypervisor_deletion_frees_an_unchanged_sysfs_device_once() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sys, a) = usb_lab(dir.path());
        let held = lab.usb_attach("a", "port:1-9", false).await.unwrap();
        let mut events = lab.events.subscribe();
        a.usb_detach_fails.store(true, Ordering::SeqCst);
        a.usb_deleted.store(true, Ordering::SeqCst);
        assert!(!lab.usb_sweep().await);
        assert!(a.usb_attached().await.is_empty());
        let ev = events.try_recv().unwrap();
        assert_eq!(ev.event, "usb.detached");
        assert_eq!(ev.data["reason"], "unplugged");
        assert_eq!(ev.data["qdev_id"], held.qdev_id);
        assert!(!lab.usb_sweep().await);
        assert!(events.try_recv().is_err());
        lab.usb_attach("a", "port:1-9", false).await.unwrap();
    }

    /// A device unplugged from the host while a VM holds it leaves the
    /// tracking, with a `usb.detached` that says why; the rest stay.
    #[tokio::test]
    async fn an_unplugged_device_is_swept_out_of_the_tracking() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, sys, a) = usb_lab(dir.path());
        lab.usb_attach("a", "port:1-9", false).await.unwrap();
        lab.usb_attach("b", "port:1-10", false).await.unwrap();
        let mut events = lab.events.subscribe();

        assert!(lab.usb_sweep().await, "nothing has left");
        std::fs::remove_dir_all(sys.path().join("1-9")).unwrap();
        assert!(lab.usb_sweep().await, "b still holds one");
        assert!(a.usb_attached().await.is_empty());
        let ev = events.recv().await.unwrap();
        assert_eq!(ev.event, "usb.detached");
        assert_eq!(ev.data["reason"], "unplugged");
        assert_eq!(ev.data["port"], "1-9");

        // Replugged into the same socket: a new device number, so it is not
        // the device b was given.
        std::fs::write(sys.path().join("1-10").join("devnum"), "8\n").unwrap();
        assert!(!lab.usb_sweep().await, "nothing attached any more");
        assert!(lab.usb_attached(None).await.unwrap().is_empty());
    }

    /// An unplugged device the hypervisor will not let go of stays in the
    /// tracking, unannounced, and the watch goes on until a pass detaches it
    /// (usb review F10).
    #[tokio::test]
    async fn a_sweep_whose_detach_fails_keeps_the_device_and_the_watch() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, sys, a) = usb_lab(dir.path());
        let held = lab.usb_attach("a", "port:1-9", false).await.unwrap();
        let mut events = lab.events.subscribe();
        std::fs::remove_dir_all(sys.path().join("1-9")).unwrap();

        a.usb_detach_fails.store(true, Ordering::SeqCst);
        assert!(lab.usb_sweep().await, "the watch has a detach to ask again");
        assert_eq!(a.usb_attached().await, vec![held]);
        assert!(events.try_recv().is_err(), "nothing left, nothing said");

        a.usb_detach_fails.store(false, Ordering::SeqCst);
        assert!(!lab.usb_sweep().await, "nothing attached any more");
        assert!(a.usb_attached().await.is_empty());
        let ev = events.recv().await.unwrap();
        assert_eq!(ev.event, "usb.detached");
        assert_eq!(ev.data["reason"], "unplugged");
    }

    #[tokio::test]
    async fn template_first_boot_cannot_attach_host_usb_to_any_vm() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sys, _a) = usb_lab(dir.path());
        let (sink, said) = numbered(&shared(dir.path()));
        let script = r#"use vmlab

fn main(lab: Lab) {
    let own = lab.this_vm().expect("owner")
    let other = lab.vm("b").expect("other")
    match own.usb_attach("port:1-9") {
        Ok(_) => lab.log("unexpected attach"),
        Err(e) => lab.log(e),
    }
    match other.usb_attach_force("port:1-10") {
        Ok(_) => lab.log("unexpected forced attach"),
        Err(e) => lab.log(e),
    }
}
"#;
        crate::scripting::run_script_source(
            lab.clone(),
            script.into(),
            "first-boot.jrh",
            dir.path().to_path_buf(),
            Some(crate::scripting::ScriptOwner::first_boot("a")),
            None,
            sink,
        )
        .await
        .expect("script");
        assert!(lab.usb_attached(None).await.unwrap().is_empty());
        for vm in ["a", "b"] {
            said_at(
                &said,
                &format!("template first-boot scripts cannot attach host USB devices to \"{vm}\""),
            );
        }
    }

    /// The Jarrah surface (§5.2.1) over the same runtime calls.
    #[tokio::test]
    async fn usb_from_jarrah() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sys, _a) = usb_lab(dir.path());
        let said = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink: crate::scripting::OutputSink = {
            let said = said.clone();
            Arc::new(move |s: String| said.lock().unwrap().push(s.trim_end().to_string()))
        };
        let script = r#"use vmlab

fn main(lab: Lab) {
    let Ok(a) = lab.machine("a") else { return }
    match a.usb_attach("046d:c547") {
        Ok(_) => lab.log("hid attached unforced"),
        Err(e) => lab.log("refused: " + e),
    }
    let d = a.usb_attach("0781:5581@AA11").expect("attach")
    lab.log("attached " + d.id + " " + d.vendor_id + ":" + d.product_id)
    for dev in lab.usb_devices().expect("list") {
        match dev.attached_to {
            Some(h) => lab.log("held " + dev.port + " by " + h),
            None => lab.log("free " + dev.port),
        }
    }
    lab.log("a holds " + fmt("{}", a.usb_attached().expect("attached").len()))
    a.usb_detach("port:1-10").expect("detach")
    lab.log("a holds " + fmt("{}", a.usb_attached().expect("attached").len()))
}
"#;
        crate::scripting::run_script_source(
            lab,
            script.into(),
            "usb.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            sink,
        )
        .await
        .expect("script");
        let said = said.lock().unwrap().clone();
        let has = |line: &str| said.iter().any(|s| s == line);
        assert!(
            said.iter()
                .any(|s| s.starts_with("refused: ") && s.contains("HID keyboard")),
            "{said:?}"
        );
        assert!(has("attached port:1-10 0781:5581"), "{said:?}");
        assert!(has("held 1-10 by t/a"), "{said:?}");
        assert!(has("free 1-9"), "{said:?}");
        assert!(has("a holds 1"), "{said:?}");
        assert!(has("a holds 0"), "{said:?}");
    }

    /// A lab with a displayed VM `a` (its VNC socket a fake RFB server), a
    /// VM `b` the same way, and a container `web` with no display.
    fn display_lab(dir: &std::path::Path) -> (Arc<LabRuntime>, Shared, crate::vnc::fake::FakeRfb) {
        let img = crate::vnc::fake::pattern(16, 8);
        let rfb = crate::vnc::fake::spawn(
            16,
            8,
            vec![crate::vnc::fake::update(&[crate::vnc::fake::raw_rect(
                &img, 0, 0, 16, 8,
            )])],
        );
        let sh = shared(dir);
        let a = FakeMachine::displayed("a", &sh, &rfb.path);
        let b = FakeMachine::displayed("b", &sh, &rfb.path);
        let web = FakeMachine::new("web", MachineKind::Container, &sh);
        let lab = lab_of(
            dir,
            r#"import <vmlab.wcl>
lab "t" {
  vm "a" { template = "x86_64/t" }
  vm "b" { template = "x86_64/t" }
  container "web" { image = "web:1" }
}"#,
            vec![a, b, web],
        );
        (lab, sh, rfb)
    }

    #[tokio::test]
    async fn script_clicks_reuse_moves_and_drags_by_machine() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sh, _rfb) = display_lab(dir.path());
        let tap = lab.machine("a").unwrap().display().unwrap().input_tap();
        let mut inputs = tap.attach();
        let script = r#"use vmlab
fn main(lab: Lab) {
    lab.vm("a").expect("a").mouse_move(5, 6).expect("move")
    lab.vm("b").expect("b").mouse_move(1, 2).expect("other move")
    lab.machine("a").expect("a").mouse_click("left").expect("click")
    lab.vm("a").expect("a").mouse_drag(5, 6, 9, 3).expect("drag")
    lab.vm("a").expect("a").mouse_click("right").expect("click")
}
"#;
        crate::scripting::run_script_source(
            lab,
            script.into(),
            "pointer.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(|_| {}),
        )
        .await
        .unwrap();
        let mut clicks = Vec::new();
        while let Ok(input) = inputs.try_recv() {
            if let crate::record::InputEvent::Click { x, y, .. } = input.event {
                clicks.push((x, y));
            }
        }
        assert_eq!(clicks, [(Some(5), Some(6)), (Some(9), Some(3))]);
    }

    #[tokio::test]
    async fn paced_typing_checks_delay_before_input() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, sh, _rfb) = display_lab(dir.path());
        let tap = lab.machine("a").unwrap().display().unwrap().input_tap();
        let mut inputs = tap.attach();
        let (sink, said) = numbered(&sh);
        // Empty text keeps this fast even if the bound regresses.
        let script = r#"use vmlab
fn main(lab: Lab) {
    let a = lab.vm("a").expect("a")
    match a.type_text_paced("", 31536000001) {
        Ok(_) => lab.log("unexpected success"),
        Err(e) => lab.log(e),
    }
}
"#;
        crate::scripting::run_script_source(
            lab,
            script.into(),
            "delay.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            sink,
        )
        .await
        .unwrap();
        assert!(inputs.try_recv().is_err());
        said_at(&said, "delay_ms");
        said_at(&said, "365 days");
    }

    // ---- console recordings (§11.1) -------------------------------------

    async fn record_lab(
        dir: &std::path::Path,
    ) -> Option<(Arc<LabRuntime>, Shared, crate::vnc::fake::FakeRfb)> {
        let avail = crate::record::encoder::probe(None).await;
        if crate::record::encoder::check(&avail, crate::record::Format::Mp4).is_err() {
            eprintln!("skipping: no ffmpeg with libx264 on this host");
            return None;
        }
        Some(display_lab(dir))
    }

    fn code_of(e: &anyhow::Error) -> Option<crate::proto::ErrorCode> {
        e.downcast_ref::<crate::proto::CommandError>()
            .map(|c| c.code)
    }

    fn small() -> crate::record::RecordOptions {
        crate::record::RecordOptions {
            fps: Some(10),
            size: Some(crate::record::Size::new(32, 16)),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn stalled_recording_handshake_does_not_block_status_or_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, _sh, rfb)) = record_lab(dir.path()).await else {
            return;
        };
        lab.record_start("b", None, &small(), None).await.unwrap();
        // Redirect new connections only. Keep b on the original server.
        std::fs::remove_file(&rfb.path).unwrap();
        let listener = tokio::net::UnixListener::bind(&rfb.path).unwrap();
        let tap = lab.machine("a").unwrap().display().unwrap().input_tap();
        let start = tokio::spawn({
            let lab = lab.clone();
            async move { lab.record_start("a", None, &small(), None).await }
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            let (_silent, _) = listener.accept().await.unwrap();
            assert!(tap.attached());
            let status = lab.record_status(None).await;
            assert_eq!(status.len(), 1);
            assert_eq!(status[0].machine, "b");
            let err = lab
                .record_start("a", None, &small(), None)
                .await
                .unwrap_err();
            assert_eq!(code_of(&err), Some(crate::proto::ErrorCode::Conflict));
            lab.record_finalise_all("lab destroyed").await;
            assert!(start.await.unwrap().is_err());
            assert!(!tap.attached());
            assert!(lab.recordings.live_machines().await.is_empty());
        })
        .await
        .expect("shutdown waited for the silent display");
    }

    #[tokio::test]
    async fn duration_limit_emits_stopped_without_a_status_request() {
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, _sh, _rfb)) = record_lab(dir.path()).await else {
            return;
        };
        let mut events = lab.events.subscribe();
        let mut options = small();
        options.max_duration = Some(0.2);
        lab.record_start("a", None, &options, None).await.unwrap();
        assert_eq!(events.recv().await.unwrap().event, "record.started");
        let stopped = tokio::time::timeout(Duration::from_secs(30), events.recv())
            .await
            .expect("no spontaneous stop event")
            .unwrap();
        assert_eq!(stopped.event, "record.stopped");
        assert_eq!(stopped.data["vm"], "a");
        assert_eq!(
            stopped.data["reason"],
            "reached the maximum duration of 0.2 s"
        );
        assert!(lab.recordings.live_machines().await.is_empty());
        assert!(lab.record_stop("a").await.is_err());
        assert!(events.try_recv().is_err());
    }

    /// Start, status and stop; the second start is a `conflict` naming the
    /// live file, a container is `unsupported`, a bad path or figure is
    /// `invalid_argument`, and stopping what is not recording is `not_found`.
    #[tokio::test]
    async fn recordings_start_report_stop_and_refuse_by_code() {
        use crate::proto::ErrorCode;
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, _sh, _rfb)) = record_lab(dir.path()).await else {
            return;
        };
        let out = dir.path().join("a.mp4");
        let started = lab
            .record_start("a", Some(out.to_str().unwrap()), &small(), None)
            .await
            .expect("start");
        assert_eq!(started.path, out);
        assert_eq!(started.options.fps, Some(10));

        let status = lab.record_status(None).await;
        assert_eq!(status.len(), 1);
        assert_eq!(status[0].machine, "a");
        let lab_status = lab.status().await;
        let a = lab_status.machines.iter().find(|m| m.name == "a").unwrap();
        assert_eq!(
            a.recording.as_ref().map(|r| r.path.clone()),
            Some(out.clone())
        );
        assert!(
            lab_status
                .machines
                .iter()
                .find(|m| m.name == "b")
                .unwrap()
                .recording
                .is_none()
        );

        let again = lab
            .record_start("a", Some(out.to_str().unwrap()), &small(), None)
            .await
            .unwrap_err();
        assert_eq!(code_of(&again), Some(ErrorCode::Conflict));
        assert!(format!("{again:#}").contains("a.mp4"), "{again:#}");

        let web = lab
            .record_start("web", None, &small(), None)
            .await
            .unwrap_err();
        assert_eq!(code_of(&web), Some(ErrorCode::Unsupported));
        assert!(format!("{web:#}").contains("no display"), "{web:#}");

        let gif = lab
            .record_start("b", Some("/tmp/x.gif"), &small(), None)
            .await
            .unwrap_err();
        assert_eq!(code_of(&gif), Some(ErrorCode::InvalidArgument));
        let rel = lab
            .record_start("b", Some("rel.mp4"), &small(), None)
            .await
            .unwrap_err();
        assert_eq!(code_of(&rel), Some(ErrorCode::InvalidArgument));
        let odd = lab
            .record_start(
                "b",
                None,
                &crate::record::RecordOptions {
                    size: Some(crate::record::Size::new(33, 16)),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(code_of(&odd), Some(ErrorCode::InvalidArgument));

        tokio::time::sleep(Duration::from_millis(300)).await;
        let stopped = lab.record_stop("a").await.expect("stop");
        assert_eq!(stopped.path, out);
        assert!(out.exists());
        assert!(stopped.duration_secs > 0.0);
        assert!(lab.record_status(None).await.is_empty());
        let none = lab.record_stop("a").await.unwrap_err();
        assert_eq!(code_of(&none), Some(ErrorCode::NotFound));

        // The default path lands under the lab's recordings directory.
        let defaulted = lab
            .record_start("b", None, &small(), None)
            .await
            .expect("start");
        assert!(
            defaulted.path.starts_with(lab.lab_local.join("recordings")),
            "{:?}",
            defaulted.path
        );
        lab.record_stop("b").await.expect("stop");
    }

    /// `vm stop`, `down`, a machine's destroy and the lab's destroy finalise
    /// what the machine was recording; nothing is left live.
    #[tokio::test]
    async fn stopping_a_machine_finalises_its_recording() {
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, _sh, _rfb)) = record_lab(dir.path()).await else {
            return;
        };
        let mut events = lab.events.subscribe();
        for (ender, wait) in [
            ("stop", 0),
            ("down", 1),
            ("destroy_machine", 2),
            ("destroy", 3),
        ] {
            let out = dir.path().join(format!("{ender}.mp4"));
            lab.record_start("a", Some(out.to_str().unwrap()), &small(), None)
                .await
                .expect("start");
            assert_eq!(lab.recordings.live_machines().await, vec!["a".to_string()]);
            match wait {
                0 => lab.stop_machine("a", false).await.expect("stop"),
                1 => lab.down(&[], false).await.expect("down"),
                2 => lab.destroy_machine("a", false).await.expect("destroy a"),
                _ => lab.destroy(false).await.expect("destroy"),
            }
            assert!(lab.recordings.live_machines().await.is_empty(), "{ender}");
            assert!(out.exists(), "{ender} left a file");
        }
        let mut seen = Vec::new();
        while let Ok(ev) = events.try_recv() {
            seen.push(ev.event.clone());
        }
        assert_eq!(seen.iter().filter(|k| *k == "record.started").count(), 4);
        assert_eq!(seen.iter().filter(|k| *k == "record.stopped").count(), 4);
    }

    /// Recordings a script run started are finalised when the run ends,
    /// whether the script returned or failed.
    #[tokio::test]
    async fn a_run_finalises_the_recordings_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, _sh, _rfb)) = record_lab(dir.path()).await else {
            return;
        };
        for (script, ok) in [
            ("use vmlab\nfn main(lab: Lab) { lab.log(\"fine\") }\n", true),
            (
                "use vmlab\nfn main(lab: Lab) { lab.machine(\"nope\").expect(\"boom\") }\n",
                false,
            ),
        ] {
            let run = lab.recordings.new_run();
            let out = dir.path().join(format!("run-{ok}.mp4"));
            lab.record_start("a", Some(out.to_str().unwrap()), &small(), Some(run))
                .await
                .expect("start");
            // Another run's recording is not this run's to finalise.
            let other = dir.path().join(format!("other-{ok}.mp4"));
            lab.record_start(
                "b",
                Some(other.to_str().unwrap()),
                &small(),
                Some(lab.recordings.new_run()),
            )
            .await
            .expect("start b");
            let result = crate::scripting::run_script_source(
                lab.clone(),
                script.to_string(),
                "<test>",
                dir.path().to_path_buf(),
                None,
                Some(run),
                quiet(),
            )
            .await;
            assert_eq!(result.is_ok(), ok);
            assert_eq!(lab.recordings.live_machines().await, vec!["b".to_string()]);
            assert!(out.exists());
            lab.record_stop("b").await.expect("stop b");
        }
    }

    #[tokio::test]
    async fn a_script_run_that_cannot_start_a_recording_leaves_none() {
        use crate::proto::server::{Handler, Streamer};
        use crate::proto::{ErrorCode, LabRequest};
        use crate::record::RecordRequest;

        let dir = tempfile::tempdir().unwrap();
        let Some((lab, _sh, _rfb)) = record_lab(dir.path()).await else {
            return;
        };
        let handler = super::super::LabdHandler {
            lab: lab.clone(),
            tasks: Arc::new(crate::lifecycle::TaskGroup::new()),
        };
        let (stream, _messages) = Streamer::test_channel();
        let error = handler
            .handle(
                LabRequest::Run {
                    script: "unused.jrh".into(),
                    record: ["a", "web"]
                        .map(|machine| RecordRequest {
                            machine: machine.into(),
                            options: small(),
                            ..Default::default()
                        })
                        .to_vec(),
                },
                &stream,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert_eq!(error.message, "machine `web` has no display");
        assert!(lab.recordings.live_machines().await.is_empty());
    }

    /// `m.record` from a script: a relative path lands under the lab root, the
    /// handle's `stop` finalises, and a recording left open is finalised when
    /// the run ends.
    #[tokio::test]
    async fn a_script_records_through_the_machine_handle() {
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, _sh, _rfb)) = record_lab(dir.path()).await else {
            return;
        };
        let said = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let sink: crate::scripting::OutputSink = {
            let said = said.clone();
            Arc::new(move |s: String| said.lock().unwrap().push(s.trim_end().to_string()))
        };
        let script = r#"use vmlab

fn main(lab: Lab) {
    let Ok(a) = lab.machine("a") else { return }
    let r = a.record("out/a.mp4", #{ "fps": "10", "size": "32x16" }).expect("record")
    lab.log("path " + r.path())
    let stopped = r.stop().expect("stop")
    lab.log("stopped " + stopped)
    match r.stop() {
        Ok(_) => lab.log("stopped twice?"),
        Err(e) => lab.log("again: " + e),
    }
    let Ok(b) = lab.machine("b") else { return }
    let open = b.record("", #{ "fps": "10", "size": "32x16" }).expect("record b")
    lab.log("b " + open.path())
    match a.record("x.gif", #{}) {
        Ok(_) => lab.log("gif?"),
        Err(e) => lab.log("refused: " + e),
    }
}
"#;
        crate::scripting::run_script_source(
            lab.clone(),
            script.to_string(),
            "<test>",
            dir.path().to_path_buf(),
            None,
            None,
            sink,
        )
        .await
        .expect("script");
        let said = said.lock().unwrap().clone();
        let expected = lab.root.join("out/a.mp4").display().to_string();
        assert!(
            said.iter().any(|l| *l == format!("path {expected}")),
            "{said:?}"
        );
        assert!(
            said.iter().any(|l| *l == format!("stopped {expected}")),
            "{said:?}"
        );
        assert!(
            said.iter()
                .any(|l| l.starts_with("again: ") && l.contains("not recording")),
            "{said:?}"
        );
        assert!(
            said.iter()
                .any(|l| l.starts_with("refused: ") && l.contains(".gif")),
            "{said:?}"
        );
        assert!(
            lab.recordings.live_machines().await.is_empty(),
            "the run finalised b's"
        );
        let b_path = said.iter().find(|l| l.starts_with("b ")).unwrap();
        assert!(std::path::Path::new(&b_path[2..]).exists(), "{b_path}");
    }

    /// `--record` on a start verb: checked and armed first, started in the
    /// machine's paused window (the recorder is attached before the CPUs
    /// run), and a second request for a machine already recording refused.
    #[tokio::test]
    async fn an_armed_recording_starts_before_the_machine_resumes() {
        use crate::proto::ErrorCode;
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, sh, _rfb)) = record_lab(dir.path()).await else {
            return;
        };
        let out = dir.path().join("boot.mp4");
        let req = crate::record::RecordRequest {
            machine: "a".into(),
            path: Some(out.to_str().unwrap().into()),
            options: small(),
        };
        lab.record_arm(std::slice::from_ref(&req), None)
            .await
            .expect("arm");
        assert!(lab.recordings.is_pending("a"));
        lab.up(&["a".into()], quiet()).await.expect("up");
        lab.record_settle(&["a".into()]).await.expect("settle");
        let log = sh.log.lock().await.clone();
        assert!(
            log.iter().any(|l| l.ends_with("a:resume:recording=true")),
            "the recorder was attached before the CPUs ran: {log:?}"
        );
        assert_eq!(lab.recordings.live_machines().await, vec!["a".to_string()]);

        let again = lab
            .record_arm(std::slice::from_ref(&req), None)
            .await
            .unwrap_err();
        assert_eq!(code_of(&again), Some(ErrorCode::Conflict));

        // A request still armed after the verb — its machine was already
        // running, so nothing booted to consume it — is settled by recording
        // the machine from now.
        lab.record_stop("a").await.expect("stop");
        lab.record_arm(std::slice::from_ref(&req), None)
            .await
            .expect("arm");
        assert!(lab.recordings.is_pending("a"));
        lab.record_settle(&["a".into()]).await.expect("settle");
        assert_eq!(lab.recordings.live_machines().await, vec!["a".to_string()]);
        lab.record_stop("a").await.expect("stop");

        // An arm that fails for one machine arms none.
        let bad = crate::record::RecordRequest {
            machine: "web".into(),
            path: None,
            options: small(),
        };
        let err = lab.record_arm(&[req.clone(), bad], None).await.unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::Unsupported));
        assert!(!lab.recordings.is_pending("a"));
    }

    /// F16: a freeze copies the UEFI variables, their boot record and the TPM
    /// state beside the frozen disks, and a freeze-point restore used to
    /// rewind the disks alone. Real disks, so the real plan runs.
    #[tokio::test]
    async fn a_freeze_point_restore_returns_the_firmware_variables() {
        let have = std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|dir| dir.join("qemu-img").is_file())
        });
        if !have {
            eprintln!("skipping: qemu-img not found on PATH");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // The double keeps its disk and its directory at `<root>/<name>`.
        let dir = root.join("a");
        let frozen = crate::freeze::machine_dir(&root.join(".vmlab"), 1, "a");
        std::fs::create_dir_all(&frozen).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        crate::template::qimg::create_blank(&frozen.join("disk0.qcow2"), 1 << 20)
            .await
            .unwrap();
        crate::template::qimg::create_linked_clone(
            &frozen.join("disk0.qcow2"),
            &dir.join("disk0.qcow2"),
        )
        .await
        .unwrap();
        // The freeze's copy, and the machine's own as the guest has left it
        // since: a changed store, a record of another boot, a TPM with one
        // file changed and one added.
        for (at, word, boot) in [(&frozen, "then", "secure\n"), (&dir, "now", "plain\n")] {
            std::fs::write(at.join("OVMF_VARS.fd"), word).unwrap();
            std::fs::write(at.join("OVMF_VARS.boot"), boot).unwrap();
            std::fs::create_dir(at.join("tpm-state")).unwrap();
            std::fs::write(at.join("tpm-state/tpm2-00.permall"), word).unwrap();
        }
        std::fs::write(dir.join("tpm-state/sealed-since"), "now").unwrap();

        let sh = shared(&root);
        let lab = lab_of(
            &root,
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![FakeMachine::new("a", MachineKind::Vm, &sh)],
        );
        let m = lab.machine("a").unwrap();
        lab.restore_freeze_point(&m, "base", 1).await.unwrap();

        let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap();
        assert_eq!(read("OVMF_VARS.fd"), "then");
        assert_eq!(read("OVMF_VARS.boot"), "secure\n");
        assert_eq!(read("tpm-state/tpm2-00.permall"), "then");
        assert!(!dir.join("tpm-state/sealed-since").exists());
        // The freeze keeps its copy, and nothing is left staged or set aside.
        assert_eq!(
            std::fs::read_to_string(frozen.join("OVMF_VARS.fd")).unwrap(),
            "then"
        );
        let litter: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".old") || name.ends_with(".restore"))
            .collect();
        assert!(litter.is_empty(), "{litter:?}");

        // A machine that had none at the freeze loses what it has made since.
        for name in ["OVMF_VARS.fd", "OVMF_VARS.boot"] {
            std::fs::remove_file(frozen.join(name)).unwrap();
        }
        std::fs::remove_dir_all(frozen.join("tpm-state")).unwrap();
        lab.restore_freeze_point(&m, "base", 1).await.unwrap();
        for name in ["OVMF_VARS.fd", "OVMF_VARS.boot", "tpm-state"] {
            assert!(!dir.join(name).exists(), "{name}");
        }
    }

    /// The made-up template store, image cache and lab an import test runs
    /// against (#2690): `x86_64/tiny@1.0` installed with a blank disk.
    fn import_env(
        root: &std::path::Path,
    ) -> (crate::template::store::TemplateStore, PathBuf, String) {
        use crate::template::meta::TemplateMeta;
        let store = crate::template::store::TemplateStore::new(root.join("templates"));
        std::fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
        let disk = staging.join("disk.qcow2");
        crate::template::qimg::tool()
            .create_blank(&disk, crate::freeze::base::testing::VM_DISK)
            .unwrap();
        let sha = crate::template::store::sha256_file(&disk).unwrap();
        let meta = TemplateMeta {
            name: "tiny".into(),
            arch: "x86_64".into(),
            version: "1.0".into(),
            profile: Some("linux-generic".into()),
            cpus: Some(1),
            memory: Some(256 << 20),
            disk: Some(crate::freeze::base::testing::VM_DISK),
            firmware: None,
            tpm: None,
            secure_boot: None,
            secure_boot_keys: None,
            display: None,
            cpu_model: None,
            hyperv: None,
            apple_smc: None,
            input: None,
            tsc: None,
            accel: None,
            board: None,
            created: "2026-12-17T00:00:00Z".parse().unwrap(),
            origin: None,
            registry: None,
            pulled_from: None,
            sha256: Some(sha.clone()),
            first_boot_script: None,
            agent_version: None,
            wscript_surface: None,
            variants_expected: false,
            apple_derived: false,
            logins: Vec::new(),
            variants: Vec::new(),
        };
        store.install(&staging, &meta, false).unwrap();
        let installed = store.installed("x86_64", "tiny", "1.0").unwrap().unwrap();
        (store, installed.disk_path, sha)
    }

    const IMPORT_LAB: &str = r#"import <vmlab.wcl>
lab "l" {
  vm "dc" { template = "x86_64/tiny@1.0" }
  container "web" {
    image = "registry.example/web:1"
    volume { name = "shared" target = "/srv" }
  }
}"#;

    fn kvm_host() -> crate::config::hypervisor::HostFacts {
        crate::config::hypervisor::HostFacts {
            arch: "x86_64".into(),
            kvm: true,
        }
    }

    const MISSING_TEMPLATE_HELPER: &str = "VMLAB_TEST_MISSING_TEMPLATE_ROOT";

    /// #2712: the lab daemon of a lab whose VM names a store template the
    /// store lacks still starts, so `worktree import` reaches K5 and names
    /// the template and the remedy; the VM's start refuses naming it too,
    /// and binds it once the store holds it. The runtime reads the real
    /// store path, so the body runs in a child with its own XDG dirs.
    #[test]
    fn a_lab_whose_store_template_is_missing_starts_and_its_import_names_it() {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "labd::lab::tests::missing_template_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(MISSING_TEMPLATE_HELPER, scratch.path())
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .env("XDG_CACHE_HOME", scratch.path().join("cache"))
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && out.contains("1 passed"),
            "helper failed:\n{out}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    #[ignore = "subprocess helper for a_lab_whose_store_template_is_missing_starts_and_its_import_names_it"]
    fn missing_template_helper() {
        let Some(scratch) = std::env::var_os(MISSING_TEMPLATE_HELPER) else {
            return;
        };
        let scratch = PathBuf::from(scratch).canonicalize().unwrap();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            // The archive's template lives in a store of its own; the
            // lab's store, under XDG_DATA_HOME, starts empty.
            let elsewhere = scratch.join("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            let (_, template, sha) = import_env(&elsewhere);
            let archive =
                crate::freeze::base::testing::Base::new(&elsewhere, Some((&template, &sha)))
                    .write(&elsewhere);
            let root = scratch.join("lab");
            std::fs::create_dir_all(&root).unwrap();
            // A container built for real needs its hardware.
            let source = IMPORT_LAB.replace(
                "image = \"registry.example/web:1\"",
                "image = \"registry.example/web:1\"\n    profile = \"container\"",
            );
            let config =
                crate::config::load_lab_source(&source, "<test>", &root).expect("lab source");
            let (tx, _rx) = tokio::sync::broadcast::channel(64);
            let events = Arc::new(super::super::events::EventLog::new("l", tx).unwrap());
            let lab = LabRuntime::build(config, events, &ProfileSet::shipped().unwrap())
                .await
                .expect("the daemon starts without the template");

            let err = lab.worktree_import(&archive).await.unwrap_err();
            let text = format!("{err:#}");
            assert!(
                text.contains("x86_64/tiny@1.0") && text.contains("vmlab template import"),
                "{text}"
            );
            assert!(
                crate::freeze::WorktreeConfig::load(&lab.lab_local)
                    .unwrap()
                    .is_none()
            );

            let err = lab.ensure_pulled(&["dc".into()], None).await.unwrap_err();
            let text = format!("{err:#}");
            assert!(
                text.contains("x86_64/tiny@1.0") && text.contains("vmlab template import"),
                "{text}"
            );
            assert!(lab.vm("dc").unwrap().template().backing.is_none());

            let (_, installed, _) = import_env(&crate::paths::data_dir());
            lab.ensure_pulled(&["dc".into()], None).await.unwrap();
            assert_eq!(
                lab.vm("dc").unwrap().template().backing.as_deref(),
                Some(installed.as_path())
            );
        });
    }

    #[tokio::test]
    async fn bundled_base_verifies_the_template_before_installing_in_an_empty_store() {
        use crate::freeze::base::testing::{Base, Entry};
        use crate::template::store::TemplateStore;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (source, template, sha) = import_env(&root);
        let nested = root.join("template.tar.zst");
        source
            .export("x86_64", "tiny", Some("1.0"), &nested)
            .unwrap();
        let mut base = Base::new(&root, Some((&template, &sha)));
        base.manifest.with_templates = true;
        let name = "template-0.tar.zst";
        base.entries
            .push((name.into(), Entry::File(std::fs::read(nested).unwrap())));
        base.manifest.unpacked_bytes = base.payload_bytes();
        let sh = shared(&root.join("fakes"));
        let lab = lab_of(
            &root,
            IMPORT_LAB,
            vec![
                FakeMachine::new("dc", MachineKind::Vm, &sh),
                FakeMachine::new("web", MachineKind::Container, &sh),
            ],
        );
        let store = TemplateStore::new(root.join("destination"));
        let cache = crate::oci::image::ImageCache::new(root.join("oci"));
        let mut damaged = base.clone();
        damaged.file_mut(name)[0] ^= 1;
        let archive = damaged.write(&root);
        let err = lab
            .worktree_import_with(&archive, store.clone(), cache.clone(), kvm_host())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("store verification"));
        assert!(store.installed("x86_64", "tiny", "1.0").unwrap().is_none());
        let archive = base.write(&root);
        lab.worktree_import_with(&archive, store.clone(), cache, kvm_host())
            .await
            .unwrap();
        let installed = store.installed("x86_64", "tiny", "1.0").unwrap().unwrap();
        assert!(crate::template::store::sha256_file(&installed.disk_path).unwrap() == sha);
        assert!(
            !crate::freeze::generation_dir(&lab.lab_local, 1)
                .join(name)
                .exists()
        );
    }

    /// An exported base installs as generation 1, marked imported, and the
    /// main lab is built from it as a worktree lab's `up` builds a clone
    /// (D7, #2690): the frozen disks read-only, the VM's rebound to the
    /// local template, an overlay on each, the carried files, the volume
    /// and the records with the archive's MACs and the freeze point alone.
    #[tokio::test]
    async fn a_worktree_base_imports_as_generation_one_and_builds_the_main_lab() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (store, template, sha) = import_env(&root);
        let scratch = root.join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let base = crate::freeze::base::testing::Base::new(&scratch, Some((&template, &sha)));
        let archive = base.write(&scratch);
        let sh = shared(&root.join("fakes"));
        let lab = lab_of(
            &root,
            IMPORT_LAB,
            vec![
                FakeMachine::new("dc", MachineKind::Vm, &sh),
                FakeMachine::new("web", MachineKind::Container, &sh),
            ],
        );
        let cache = crate::oci::image::ImageCache::new(root.join("oci"));
        let out = lab
            .worktree_import_with(&archive, store.clone(), cache.clone(), kvm_host())
            .await
            .unwrap();
        assert_eq!(out["generation"], 1);
        assert_eq!(out["machines"], json!(["dc", "web"]));

        let config = crate::freeze::WorktreeConfig::load(&lab.lab_local)
            .unwrap()
            .unwrap();
        assert!(config.imported);
        assert_eq!((config.generation, config.snapshot.as_str()), (1, "base"));
        let generation = crate::freeze::generation_dir(&lab.lab_local, 1);
        let frozen = generation.join("dc/disk0.qcow2");
        assert_eq!(
            crate::template::store::qcow2_backing_file(&frozen)
                .unwrap()
                .as_deref(),
            Some(template.to_str().unwrap())
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            frozen.metadata().unwrap().permissions().mode() & 0o777,
            0o444
        );
        assert!(
            !generation
                .join("dc/state.json")
                .metadata()
                .unwrap()
                .permissions()
                .readonly()
        );

        let local = |name: &str| {
            lab.freeze_declared
                .iter()
                .find(|d| d.name == name)
                .unwrap()
                .local
                .clone()
        };
        let backing = |p: PathBuf| crate::template::store::qcow2_backing_file(&p).unwrap();
        assert_eq!(
            backing(local("dc").join("disk0.qcow2")),
            Some(frozen.display().to_string())
        );
        assert_eq!(
            backing(local("web").join("scratch.qcow2")),
            Some(generation.join("web/scratch.qcow2").display().to_string())
        );
        for carried in [
            "OVMF_VARS.fd",
            "tpm-state/tpm2-00.permall",
            "clone-source",
            "firstboot.done",
        ] {
            assert!(local("dc").join(carried).exists(), "{carried}");
        }
        assert_eq!(
            std::fs::read_to_string(local("dc").join("freeze-generation")).unwrap(),
            "1\n"
        );
        assert!(lab.lab_local.join("volumes/shared/note.txt").is_file());

        let state = LabState::load(&lab.lab_local).unwrap();
        let reduced = crate::freeze::base::testing::reduced(1, None);
        assert_eq!(state.machines["dc"].macs, reduced.macs);
        assert_eq!(
            state.machines["dc"].snapshots.keys().collect::<Vec<_>>(),
            ["base"]
        );
        assert_eq!(
            state.machines["web"].image_digest.as_deref(),
            Some(crate::freeze::base::testing::IMAGE_DIGEST)
        );
        let plan = super::super::isolation::decide(&root, &lab.config().lab)
            .unwrap()
            .expect("the lab is in a family now");
        assert_eq!(plan.role, super::super::isolation::Role::Main);
        assert!(
            std::fs::read_dir(&lab.lab_local)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(".staging-")),
            "no staging directory is left"
        );

        // A second import finds the lab frozen and built (K2).
        let again = lab
            .worktree_import_with(&archive, store, cache, kvm_host())
            .await
            .unwrap_err();
        let why = format!("{again:#}");
        assert!(
            why.contains("K2") && why.contains("frozen already"),
            "{why}"
        );
    }

    /// A refused import writes nothing (D7, Q2 O2a): here the lab file runs
    /// another image, and the archive is damaged too late to matter.
    #[tokio::test]
    async fn a_refused_worktree_base_import_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (store, template, sha) = import_env(&root);
        let scratch = root.join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let base = crate::freeze::base::testing::Base::new(&scratch, Some((&template, &sha)));
        let archive = base.write(&scratch);
        let sh = shared(&root.join("fakes"));
        let lab = lab_of(
            &root,
            &IMPORT_LAB.replace("registry.example/web:1", "registry.example/web:2"),
            vec![
                FakeMachine::new("dc", MachineKind::Vm, &sh),
                FakeMachine::new("web", MachineKind::Container, &sh),
            ],
        );
        let cache = crate::oci::image::ImageCache::new(root.join("oci"));
        let why = format!(
            "{:#}",
            lab.worktree_import_with(&archive, store.clone(), cache.clone(), kvm_host())
                .await
                .unwrap_err()
        );
        assert!(
            why.contains("K3") && why.contains("registry.example/web:2"),
            "{why}"
        );
        let nothing = |lab: &LabRuntime| {
            assert!(
                crate::freeze::WorktreeConfig::load(&lab.lab_local)
                    .unwrap()
                    .is_none()
            );
            assert!(!crate::freeze::freeze_root(&lab.lab_local).exists());
            assert!(!lab.lab_local.join("volumes").exists());
        };
        nothing(&lab);

        // A damaged entry is refused by K8 after the unpack, and the staging
        // directory goes with the refusal.
        let lab = lab_of(
            &root,
            IMPORT_LAB,
            vec![
                FakeMachine::new("dc", MachineKind::Vm, &sh),
                FakeMachine::new("web", MachineKind::Container, &sh),
            ],
        );
        let mut damaged = base.clone();
        let digests = damaged.digests();
        damaged.file_mut("volumes/shared/note.txt")[0] ^= 1;
        let mut entries = damaged.archive_entries();
        *entries.last_mut().unwrap() = (
            "digests.json".into(),
            crate::freeze::base::testing::Entry::File(digests),
        );
        crate::freeze::base::testing::write_archive(&archive, &entries);
        let why = format!(
            "{:#}",
            lab.worktree_import_with(&archive, store, cache, kvm_host())
                .await
                .unwrap_err()
        );
        assert!(why.contains("K8"), "{why}");
        nothing(&lab);
        assert!(
            std::fs::read_dir(&lab.lab_local)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(".staging-")),
            "the staging directory is removed"
        );
    }

    /// A worktree lab of a frozen main checkout (§21.2), built for real: the
    /// machine in the freeze is built with the frozen MACs, its record is
    /// written only when the clone is made, and the clone keeps the freeze
    /// point as its one snapshot; a machine new in the branch keeps the MACs
    /// its effective name generates.
    #[tokio::test]
    async fn a_worktree_lab_clones_from_the_freeze_with_the_frozen_macs() {
        let have = std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|dir| dir.join("qemu-img").is_file())
        });
        if !have {
            eprintln!("skipping: qemu-img not found on PATH");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let tmp = tmp.path().canonicalize().unwrap();
        let (main, wt) = (tmp.join("main"), tmp.join("wt"));
        let wt_git = main.join(".git/worktrees/wt");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        let src = r#"import <vmlab.wcl>
            lab "l" {
                segment "lan" { subnet = "10.71.0.0/24" }
                @dev(workspace = "./src") vm "dc01" {
                    template = "scratch"
                    arch = "x86_64"
                    disk = 1MiB
                    nic { segment = "lan" }
                }
                vm "web" {
                    template = "scratch"
                    arch = "x86_64"
                    disk = 1MiB
                    nic { segment = "lan" }
                }
            }"#;
        std::fs::create_dir(wt.join("src")).unwrap();
        std::fs::write(wt.join("vmlab.wcl"), src).unwrap();

        let main_local = crate::paths::lab_local_dir(&main);
        let frozen = crate::freeze::machine_dir(&main_local, 1, "dc01");
        std::fs::create_dir_all(&frozen).unwrap();
        crate::template::qimg::create_blank(&frozen.join("disk0.qcow2"), 1 << 20)
            .await
            .unwrap();
        std::fs::write(frozen.join("clone-source"), "scratch\n").unwrap();
        let mac = crate::config::model::MacAddr([0x52, 0x54, 0, 0xfe, 0xed, 0x01]);
        let mut record = crate::labd::state::MachineState {
            macs: vec![mac],
            ..Default::default()
        };
        for (name, freeze_point) in [("base", Some(1)), ("early", None)] {
            record.snapshots.insert(
                name.into(),
                SnapshotRecord {
                    online: false,
                    taken_at: chrono::Utc::now(),
                    image_digest: None,
                    freeze_point,
                    frozen_in: freeze_point.xor(Some(1)),
                    hypervisor: Default::default(),
                    machine_digest: None,
                },
            );
        }
        std::fs::write(
            frozen.join("state.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        crate::freeze::WorktreeConfig {
            generation: 1,
            snapshot: "base".into(),
            imported: false,
        }
        .save(&main_local)
        .unwrap();

        let config = crate::config::load_lab_source(src, "<test>", &wt).expect("lab source");
        let (tx, _rx) = tokio::sync::broadcast::channel(64);
        let events = Arc::new(super::super::events::EventLog::new("l-wt", tx).unwrap());
        let lab = LabRuntime::build(config, events, &ProfileSet::shipped().unwrap())
            .await
            .unwrap();
        assert_eq!(lab.vm("dc01").unwrap().macs, vec![mac]);
        assert_eq!(
            lab.machine("dc01").unwrap().hypervisor(),
            crate::config::hypervisor::HypervisorKind::Vmlab
        );
        assert_eq!(
            lab.vm("web").unwrap().macs,
            vec![crate::labd::state::generate_mac("l", "web", 0)]
        );
        assert!(
            !lab.state.lock().await.machines.contains_key("dc01"),
            "nothing is written for the clone before it is made"
        );
        assert!(!lab.status().await.freeze_stale);

        let ws = lab.workspace_of("dc01").unwrap();
        std::fs::remove_dir(&ws.host_root).unwrap();
        lab.clone_from_freeze("dc01").await.unwrap();
        std::fs::create_dir(&ws.host_root).unwrap();
        let ledger = crate::labd::workspace::ledger::Ledger::load(
            &ws.ledger_path,
            &ws.host_root,
            &ws.guest_root,
        );
        assert!(ledger.reseed_owed);
        lab.clone_from_freeze("web").await.unwrap();
        let local = &lab.vm("dc01").unwrap().dirs.local;
        let info = crate::template::qimg::image_info(&local.join("disk0.qcow2"))
            .await
            .unwrap();
        assert_eq!(info.backing_file, Some(frozen.join("disk0.qcow2")));
        assert_eq!(
            std::fs::read_to_string(local.join("freeze-generation")).unwrap(),
            "1\n"
        );
        assert!(!lab.vm("web").unwrap().dirs.primary_disk().exists());
        let state = LabState::load(&lab.lab_local).unwrap();
        assert_eq!(state.machines["dc01"].macs, vec![mac]);
        assert_eq!(
            state.machines["dc01"].snapshots.keys().collect::<Vec<_>>(),
            ["base"]
        );
        // The disk the boot keeps is the clone, and the daemon's plan holds.
        lab.vm("dc01").unwrap().ensure_disks().await.unwrap();
        assert_eq!(
            crate::template::qimg::image_info(&local.join("disk0.qcow2"))
                .await
                .unwrap()
                .backing_file,
            Some(frozen.join("disk0.qcow2"))
        );
        assert!(!lab.status().await.freeze_stale);

        // A missing generation refuses the machine still to be built.
        std::fs::remove_dir_all(crate::freeze::freeze_root(&main_local)).unwrap();
        let config = crate::config::load_lab_source(src, "<test>", &wt).expect("lab source");
        let (tx, _rx) = tokio::sync::broadcast::channel(64);
        let events = Arc::new(super::super::events::EventLog::new("l-wt", tx).unwrap());
        let lab = LabRuntime::build(config, events, &ProfileSet::shipped().unwrap())
            .await
            .unwrap();
        let err = lab.clone_from_freeze("web").await.unwrap_err().to_string();
        assert!(err.contains("vmlab worktree freeze"), "{err}");
        lab.clone_from_freeze("dc01").await.unwrap();
    }

    /// F6 (docs/reviews/appshare-media.md): a `media {}` folder that cannot
    /// be built is the fault of the one machine that has it, found when that
    /// machine starts. The lab loads, so every verb that needs the daemon
    /// still works on it and on the other machines.
    #[tokio::test]
    async fn a_lab_loads_with_an_unbuildable_media_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // More than a 1.44 MB floppy holds: refused before any tool runs. A
        // floppy needs a profile on the pc machine.
        std::fs::create_dir_all(root.join("answers")).unwrap();
        std::fs::write(root.join("answers/big.bin"), vec![0u8; 2 << 20]).unwrap();
        let src = r#"import <vmlab.wcl>
            lab "l" {
                vm "plain" {
                    template = "scratch"
                    arch = "x86_64"
                    disk = 1MiB
                }
                vm "answered" {
                    template = "scratch"
                    arch = "x86_64"
                    profile = "windows-xp"
                    disk = 1MiB
                    media { kind = "floppy" from = "answers" }
                }
            }"#;
        std::fs::write(root.join("vmlab.wcl"), src).unwrap();
        let config = crate::config::load_lab_source(src, "<test>", &root).expect("lab source");
        let (tx, _rx) = tokio::sync::broadcast::channel(64);
        let events = Arc::new(super::super::events::EventLog::new("l-media", tx).unwrap());

        let lab = LabRuntime::build(config, events, &ProfileSet::shipped().unwrap())
            .await
            .expect("the lab loads");
        assert!(lab.vm("plain").is_ok());

        let err = lab
            .vm("answered")
            .unwrap()
            .boot(
                |_, _| {},
                || {},
                std::future::ready(()),
                std::future::ready(Ok(())),
                |_| {},
            )
            .await
            .expect_err("the machine with the folder does not start");
        let err = format!("{err:#}");
        assert!(err.contains("over capacity"), "{err}");
        assert!(err.contains("answered"), "{err}");
        assert_eq!(
            lab.machine("answered").unwrap().state().await,
            PowerState::Stopped
        );
    }

    // ---- reload (PRD §7.1) ----------------------------------------------------

    /// F4 (docs/reviews/appshare-media.md): folder edits reach the next boot
    /// even when reloading the unchanged lab file leaves the VM in place.
    #[tokio::test]
    async fn a_changed_media_folder_reaches_the_next_start() {
        use super::super::hypervisor::fake::{FakeHypervisor, Script};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let src = r#"import <vmlab.wcl>
lab "t" {
    vm "a" {
        template = "scratch"
        arch = "aarch64"
        profile = "linux-modern"
        hypervisor = "vmlab"
        disk = 1MiB
        media { kind = "iso" from = "./payload" }
    }
}"#;
        std::fs::write(root.join("vmlab.wcl"), src).unwrap();
        let payload = root.join("payload");
        std::fs::create_dir(&payload).unwrap();
        let file = payload.join("data.txt");
        std::fs::write(&file, b"before").unwrap();
        let config = crate::config::load_lab_root(root).unwrap();
        let (events, _rx) = EventLog::recording("t", root.join("events.jsonl"));
        let lab = LabRuntime::build(config, events, &ProfileSet::shipped().unwrap())
            .await
            .unwrap();

        let config = lab.config();
        let (Built::Vm(mut vm), None) = lab
            .build_machines(&[config.lab.machine("a").unwrap()])
            .await
            .unwrap()
            .pop()
            .unwrap()
        else {
            panic!("expected a scratch VM");
        };
        let hv = FakeHypervisor::new(Script::healthy());
        vm.set_hypervisor(hv.clone());
        // vmlab-hv's aarch64 `virt` boots UEFI: a firmware pair of its own,
        // so the test reads nothing of the host's.
        let firmware = root.join("firmware");
        std::fs::create_dir_all(firmware.join("aarch64")).unwrap();
        for name in ["AAVMF_CODE.fd", "AAVMF_VARS.fd"] {
            std::fs::write(firmware.join("aarch64").join(name), b"fw").unwrap();
        }
        vm.set_host_config(crate::config::host::HostConfig {
            firmware_dir: Some(firmware),
            ..Default::default()
        });
        let dirs = &mut Arc::get_mut(&mut vm).unwrap().dirs;
        dirs.run = root.join("run");
        dirs.logs = root.join("logs");
        std::fs::create_dir_all(&vm.dirs.local).unwrap();
        std::fs::write(vm.dirs.primary_disk(), b"").unwrap();
        lab.machines.write().unwrap().insert(Built::Vm(vm), config);

        lab.start_machine("a").await.unwrap();
        lab.stop_machine("a", true).await.unwrap();
        std::fs::write(file, b"after").unwrap();
        assert!(lab.reload().await.unwrap().machines.is_empty());
        lab.start_machine("a").await.unwrap();
        lab.stop_machine("a", true).await.unwrap();

        let launches = hv.launched_cdroms();
        let [before, after] = launches.as_slice() else {
            panic!("expected two launches, got {launches:?}");
        };
        assert_eq!(before.len(), 1);
        assert_eq!(after.len(), 1);
        assert_ne!(before, after);
    }

    const RELOAD_BASE: &str = r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { }
  container "web" { image = "web:1" nic { segment = "corp" } }
  container "db" { image = "db:1" nic { segment = "corp" } }
}"#;

    /// A lab of two container doubles, `web` and `db`, whose reloads build
    /// fresh doubles — so a machine's instance changing is a rebuild.
    fn reload_lab(dir: &std::path::Path) -> (Arc<LabRuntime>, Shared) {
        let sh = shared(dir);
        let lab = lab_of(
            dir,
            RELOAD_BASE,
            vec![
                FakeMachine::new("web", MachineKind::Container, &sh),
                FakeMachine::new("db", MachineKind::Container, &sh),
            ],
        );
        let doubles = sh.clone();
        *lab.doubles.lock().unwrap() = Some(Arc::new(move |cfg| {
            FakeMachine::new(cfg.name(), MachineKind::Container, &doubles) as Arc<dyn Machine>
        }));
        (lab, sh)
    }

    #[tokio::test]
    async fn status_detects_host_and_profile_changes_without_changing_the_lab_digest() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _) = reload_lab(dir.path());
        let mut lab = Arc::into_inner(lab).expect("sole owner");
        // Vary the retained copy so the test never writes the user's files.
        lab.host_cfg = crate::config::host::HostConfig::load_default().unwrap();
        lab.profiles = ProfileSet::load_default().unwrap();
        let before = lab.status().await;
        assert!(!before.host_stale);

        lab.host_cfg.btrfs_nocow = !lab.host_cfg.btrfs_nocow;
        let host_edit = lab.status().await;
        assert!(host_edit.host_stale);
        assert_eq!(before.config_digest, host_edit.config_digest);

        lab.host_cfg.btrfs_nocow = !lab.host_cfg.btrfs_nocow;
        lab.profiles = ProfileSet::of([]);
        let profile_edit = lab.status().await;
        assert!(profile_edit.host_stale);
        assert_eq!(before.config_digest, profile_edit.config_digest);
    }

    fn edited(dir: &std::path::Path, src: &str) -> LabFile {
        crate::config::load_lab_source(src, "<test>", dir).expect("lab source")
    }

    // These tests use the same localhost port range.
    static SMB_TEST_PORTS: Mutex<()> = Mutex::const_new(());

    const SMB_LAB: &str = r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { }
  vm "web" {
    template = "x86_64/t"
    nic { segment = "corp" }
    share { name = "data" host = "data" guest = "/mnt/data" transport = "smb" }
  }
}"#;

    async fn smb_lab_unstarted(dir: &std::path::Path) -> Option<Arc<LabRuntime>> {
        Some(smb_test_lab(dir, SMB_LAB).await?.0)
    }

    type RebuiltSmbMachine = Arc<std::sync::Mutex<Option<Arc<FakeMachine>>>>;

    async fn smb_test_lab(
        dir: &std::path::Path,
        source: &str,
    ) -> Option<(Arc<LabRuntime>, Arc<FakeMachine>, RebuiltSmbMachine)> {
        if ["smbd", "pdbedit"].iter().any(|bin| {
            std::process::Command::new(bin)
                .arg("--version")
                .output()
                .is_err()
        }) {
            eprintln!("SKIP: smbd or pdbedit not found");
            return None;
        }
        std::fs::create_dir(dir.join("data")).unwrap();
        let sh = shared(dir);
        let build = move |cfg: crate::config::model::MachineCfg<'_>| {
            let kind = match cfg {
                crate::config::model::MachineCfg::Vm(_) => MachineKind::Vm,
                crate::config::model::MachineCfg::Container(_) => MachineKind::Container,
            };
            let mut machine = Arc::into_inner(FakeMachine::new(cfg.name(), kind, &sh)).unwrap();
            machine.nics = cfg.nics().to_vec();
            machine.macs = cfg
                .nics()
                .iter()
                .enumerate()
                .map(|(index, nic)| {
                    nic.mac
                        .unwrap_or_else(|| crate::labd::state::generate_mac("t", cfg.name(), index))
                })
                .collect();
            Arc::new(machine)
        };
        let file = edited(dir, source);
        let web = build(file.lab.machine("web").unwrap());
        let macs = HashMap::from([("web".to_string(), web.macs.clone())]);
        let mut machines: Vec<Arc<dyn Machine>> = vec![web.clone()];
        if let Some(cfg) = file.lab.machine("keeper") {
            let mut machine = Arc::into_inner(build(cfg)).unwrap();
            *machine.state.get_mut() = PowerState::Running;
            machines.push(Arc::new(machine));
        }
        let lab = lab_of(dir, source, machines);
        lab.network.lock().await.wire_gateways(
            &lab.config().lab,
            &macs,
            &crate::config::host::HostConfig::default(),
        );
        let rebuilt = Arc::new(std::sync::Mutex::new(None));
        let record = rebuilt.clone();
        *lab.doubles.lock().unwrap() = Some(Arc::new(move |cfg| {
            let machine = build(cfg);
            *record.lock().unwrap() = Some(machine.clone());
            machine as Arc<dyn Machine>
        }));
        Some((lab, web, rebuilt))
    }

    async fn smb_lab(dir: &std::path::Path) -> Option<Arc<LabRuntime>> {
        let lab = smb_lab_unstarted(dir).await?;
        crate::labd::machine::LabServices::ensure_shares(lab.as_ref()).await;
        Some(lab)
    }

    #[tokio::test]
    async fn smb_lifecycle_rebuilt_container_receives_coordinates() {
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let source = r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { }
  container "web" {
    image = "alpine"
    nic { segment = "corp" }
    volume { host = "./data" target = "/data" }
  }
}"#;
        let Some((lab, original, rebuilt)) = smb_test_lab(dir.path(), source).await else {
            return;
        };
        crate::labd::machine::LabServices::ensure_shares(lab.as_ref()).await;
        let gateway = original
            .smb_gateway
            .lock()
            .await
            .expect("initial SMB gateway");
        let changed = source.replace("image = \"alpine\"", "image = \"alpine\" cpus = 2");
        lab.reload_with(edited(dir.path(), &changed)).await.unwrap();
        let new = rebuilt.lock().unwrap().clone().expect("rebuilt container");
        assert!(new.smb_gateway.lock().await.is_none());
        crate::labd::machine::LabServices::ensure_shares(lab.as_ref()).await;
        assert_eq!(*new.smb_gateway.lock().await, Some(gateway));
    }

    #[tokio::test]
    async fn smb_lifecycle_reload_names_shares_missing_from_retained_servers() {
        use crate::labd::machine::LabServices;
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let Some((lab, web, _)) = smb_test_lab(dir.path(), SMB_LAB).await else {
            return;
        };
        lab.ensure_shares().await;
        *web.state.write().await = PowerState::Running;
        let added = SMB_LAB.replace(
            "  vm \"web\"",
            r#"  vm "new" {
    template = "x86_64/t"
    nic { segment = "corp" }
    share { name = "files" host = "data" guest = "/mnt/files" transport = "smb" }
  }
  vm "web""#,
        );
        lab.reload_with(edited(dir.path(), &added)).await.unwrap();
        lab.ensure_shares().await;
        let report = MountReport::default();
        let window = crate::smb::steps::RetryPolicy::MOUNT.deadline;
        report.planned(["files"], &[], window);
        let steps = lab
            .smb_mount_plan("new", crate::smb::OsHint::Linux, &report)
            .await;
        assert!(steps.is_empty());
        report.ready();
        report.planned([], &[], window);
        report.abandoned("no mount step applies to this guest");
        let lines = report.lines("new", true);
        assert_eq!(lines.len(), 1, "{lines:?}");
        for expected in ["files", "reload", "SMB", "vmlab down", "vmlab up"] {
            assert!(lines[0].contains(expected), "{lines:?}");
        }
    }

    #[tokio::test]
    async fn smb_lifecycle_reload_routes_the_rebuilt_machine_mac() {
        use crate::net::frame::{self, TcpFields};
        use crate::net::rules::Verdict;
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let source = SMB_LAB
            .replace(
                "  vm \"web\"",
                "  container \"keeper\" { image = \"alpine\" }\n  vm \"web\"",
            )
            .replace(
                "segment = \"corp\"",
                "segment = \"corp\" mac = \"02:00:00:00:00:01\"",
            );
        let Some((lab, original, rebuilt)) = smb_test_lab(dir.path(), &source).await else {
            return;
        };
        crate::labd::machine::LabServices::ensure_shares(lab.as_ref()).await;
        let (services, gateway) = {
            let net = lab.network.lock().await;
            let segment = &net.segments["corp"];
            (segment.services.clone().unwrap(), segment.service_ip)
        };
        // Direct NIC edits require a fresh daemon. Removing and re-adding
        // this stopped VM is allowed, and the running keeper retains SMB.
        let (without_web, _) = source.split_once("  vm \"web\"").unwrap();
        lab.reload_with(edited(dir.path(), &format!("{without_web}}}")))
            .await
            .unwrap();
        let changed = source.replace("02:00:00:00:00:01", "02:00:00:00:00:02");
        lab.reload_with(edited(dir.path(), &changed)).await.unwrap();
        let new = rebuilt.lock().unwrap().clone().expect("rebuilt VM");
        crate::labd::machine::LabServices::ensure_shares(lab.as_ref()).await;

        let guest = std::net::Ipv4Addr::new(10, 0, 0, 2);
        let tcp = frame::tcp_build(
            guest,
            gateway,
            TcpFields {
                src_port: 12345,
                dst_port: 445,
                seq: 1,
                ack: 0,
                flags: frame::TCP_SYN,
                window: 1024,
                options: &[],
            },
            &[],
        )
        .unwrap();
        let packet = frame::ipv4_build(guest, gateway, frame::IPPROTO_TCP, 64, &tcp, 0).unwrap();
        let rules = services.rules.lock().unwrap();
        assert!(matches!(
            rules.eval_from(Some(new.macs[0]), &packet),
            Verdict::Rewrite(_)
        ));
        assert_eq!(
            rules.eval_from(Some(original.macs[0]), &packet),
            Verdict::Pass
        );
    }

    #[tokio::test]
    async fn a_stale_up_cannot_restart_smb_after_down() {
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let Some(lab) = smb_lab_unstarted(dir.path()).await else {
            return;
        };
        // Model a full down holding the SMB lock when up finishes pulling.
        let lock = lab.smb.lock().await;
        let up = lab.up(&[], quiet());
        tokio::pin!(up);
        assert!(futures::poll!(&mut up).is_pending());
        lab.starts.lab_stop_requested();
        drop(lock);
        assert!(up.await.is_err());
        assert!(lab.smb.lock().await.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn smb_lifecycle_start_yields_while_holding_the_smb_lock() {
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let Some(lab) = smb_lab_unstarted(dir.path()).await else {
            return;
        };
        let observer = tokio::spawn({
            let lab = lab.clone();
            async move { lab.smb.try_lock().is_err() }
        });
        crate::labd::machine::LabServices::ensure_shares(lab.as_ref()).await;
        assert!(
            observer.await.unwrap(),
            "startup did not yield with the SMB lock held"
        );
        assert!(
            lab.smb
                .lock()
                .await
                .as_ref()
                .unwrap()
                .servers
                .listen_port("web")
                .is_some()
        );
    }

    #[tokio::test]
    async fn smb_lifecycle_reload_with_changed_shares_withdraws_gateway_access() {
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let Some(lab) = smb_lab(dir.path()).await else {
            return;
        };
        let services = lab.network.lock().await.segments["corp"]
            .services
            .clone()
            .unwrap();
        let ports = services.host_service_ports();
        assert_eq!(ports.len(), 1);
        let port = ports[0];
        assert!(smb_redirects_to(&services, port));
        let renamed = SMB_LAB.replace("name = \"data\"", "name = \"renamed\"");
        lab.reload_with(edited(dir.path(), &renamed)).await.unwrap();
        assert!(!smb_redirects_to(&services, port));
        assert!(services.host_service_ports().is_empty());
    }

    fn smb_redirects_to(services: &super::super::netservices::SegmentServices, port: u16) -> bool {
        services
            .rules
            .lock()
            .unwrap()
            .has_sourced_target(std::net::Ipv4Addr::LOCALHOST, port)
    }

    #[tokio::test]
    async fn smb_lifecycle_ensure_shares_restarts_a_killed_server() {
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let Some(lab) = smb_lab(dir.path()).await else {
            return;
        };
        let old_port = {
            let mut smb = lab.smb.lock().await;
            let smb = &mut smb.as_mut().unwrap().servers;
            let port = smb.listen_port("web").unwrap();
            smb.kill_for_test("web");
            port
        };
        let loopback = std::net::Ipv4Addr::LOCALHOST;
        lab.hold_smb_port_for_test(old_port);
        crate::labd::machine::LabServices::ensure_shares(lab.as_ref()).await;
        let new_port = lab
            .smb
            .lock()
            .await
            .as_ref()
            .unwrap()
            .servers
            .listen_port("web")
            .unwrap();
        assert_ne!(new_port, old_port);
        std::net::TcpStream::connect((loopback, new_port)).unwrap();
        let services = lab.network.lock().await.segments["corp"]
            .services
            .clone()
            .unwrap();
        assert!(!smb_redirects_to(&services, old_port));
        assert!(smb_redirects_to(&services, new_port));
        assert_eq!(services.host_service_ports(), vec![new_port]);
        lab.down(&[], false).await.unwrap();
        assert!(!smb_redirects_to(&services, new_port));
        assert!(services.host_service_ports().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn smb_lifecycle_watchdog_withdraws_access_after_an_exit() {
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let Some(lab) = smb_lab(dir.path()).await else {
            return;
        };
        let services = lab.network.lock().await.segments["corp"]
            .services
            .clone()
            .unwrap();
        let port = {
            let mut smb = lab.smb.lock().await;
            let smb = &mut smb.as_mut().unwrap().servers;
            let port = smb.listen_port("web").unwrap();
            smb.kill_for_test("web");
            port
        };
        // Another process holds the freed port, so a restart cannot reinstall it.
        lab.hold_smb_port_for_test(port);
        let mut events = lab.events.subscribe();
        let cancel = tokio_util::sync::CancellationToken::new();
        let watch = tokio::spawn({
            let lab = lab.clone();
            let cancel = cancel.clone();
            async move { lab.watch_smb(cancel).await }
        });
        let event = events.recv().await.unwrap();
        assert_eq!(event.event, "smb.exited");
        assert_eq!(event.data["machine"], "web");
        assert!(!smb_redirects_to(&services, port));
        assert!(!services.host_service_ports().contains(&port));
        cancel.cancel();
        watch.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn smb_lifecycle_watchdog_restarts_without_a_machine_start() {
        let _ports = SMB_TEST_PORTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let Some(lab) = smb_lab(dir.path()).await else {
            return;
        };
        let old_port = {
            let mut smb = lab.smb.lock().await;
            let servers = &mut smb.as_mut().unwrap().servers;
            let port = servers.listen_port("web").unwrap();
            servers.kill_for_test("web");
            port
        };
        let loopback = std::net::Ipv4Addr::LOCALHOST;
        lab.hold_smb_port_for_test(old_port);
        let services = lab.network.lock().await.segments["corp"]
            .services
            .clone()
            .unwrap();
        let mut events = lab.events.subscribe();
        let cancel = tokio_util::sync::CancellationToken::new();
        let watch = tokio::spawn({
            let lab = lab.clone();
            let cancel = cancel.clone();
            async move { lab.watch_smb(cancel).await }
        });
        assert_eq!(events.recv().await.unwrap().event, "smb.exited");
        tokio::time::advance(Duration::from_secs(2)).await;
        cancel.cancel();
        watch.await.unwrap();

        let smb = lab.smb.lock().await;
        let port = smb
            .as_ref()
            .unwrap()
            .servers
            .listen_port("web")
            .expect("watchdog restarted smbd");
        std::net::TcpStream::connect((loopback, port)).unwrap();
        assert!(smb_redirects_to(&services, port));
        assert_eq!(services.host_service_ports(), vec![port]);
        assert!(!smb_redirects_to(&services, old_port));
    }

    fn same(a: &Arc<dyn Machine>, b: &Arc<dyn Machine>) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
    }

    /// A stopped machine whose block changed is rebuilt from the new one; a
    /// running one keeps its instance and is pending, named by `status`,
    /// until its next boot rebuilds it — the stop and start of a restart.
    #[tokio::test]
    async fn a_reload_rebuilds_what_is_stopped_and_leaves_what_runs_pending() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sh) = reload_lab(dir.path());
        lab.start_machine("web").await.unwrap();
        let (web, db) = (lab.machine("web").unwrap(), lab.machine("db").unwrap());

        let new = RELOAD_BASE
            .replace("\"web:1\"", "\"web:2\"")
            .replace("\"db:1\"", "\"db:2\"");
        let report = lab.reload_with(edited(dir.path(), &new)).await.unwrap();
        assert_eq!(
            report.machines,
            [
                crate::status::MachineReload::Rebuilt {
                    machine: "db".into()
                },
                crate::status::MachineReload::Pending(crate::status::PendingMachine {
                    machine: "web".into(),
                    reason: crate::status::PendingReason::Running,
                }),
            ]
        );
        assert!(same(&lab.machine("web").unwrap(), &web), "web was replaced");
        assert!(
            !same(&lab.machine("db").unwrap(), &db),
            "db was not rebuilt"
        );

        let status = lab.status().await;
        assert_eq!(
            status.config_digest,
            crate::config::digest(&edited(dir.path(), &new))
        );
        assert_eq!(
            status.pending,
            [crate::status::PendingMachine {
                machine: "web".into(),
                reason: crate::status::PendingReason::Running,
            }]
        );

        lab.restart_machine("web", false, &quiet()).await.unwrap();
        let rebuilt = lab.machine("web").unwrap();
        assert!(!same(&rebuilt, &web), "web was not rebuilt by its restart");
        assert_eq!(rebuilt.state().await, PowerState::Running);
        assert_eq!(web.state().await, PowerState::Stopped);
        assert!(lab.status().await.pending.is_empty());
    }

    #[tokio::test]
    async fn a_script_handle_follows_a_rebuilt_machine() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sh) = reload_lab(dir.path());
        lab.start_machine("web").await.unwrap();
        let web = lab.machine("web").unwrap();
        let new = RELOAD_BASE.replace("\"web:1\"", "\"web:2\"");
        lab.reload_with(edited(dir.path(), &new)).await.unwrap();

        let (output, mut lines) = tokio::sync::mpsc::unbounded_channel();
        crate::scripting::run_script_source(
            lab.clone(),
            r#"use vmlab
fn main(lab: Lab) {
    let m = lab.machine("web").expect("web")
    let r = m.restart()
    lab.log(m.state())
}
"#
            .into(),
            "restart.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(move |line| output.send(line).unwrap()),
        )
        .await
        .unwrap();

        let rebuilt = lab.machine("web").unwrap();
        assert!(!same(&rebuilt, &web), "web was not rebuilt");
        assert_eq!(rebuilt.state().await, PowerState::Running);
        assert_eq!(lines.try_recv().unwrap().trim(), "running");
    }

    /// A pending machine that stops by any route — here a guest shutdown,
    /// which no lab verb sees — is named as such, and rebuilt by the next
    /// `up` before it boots.
    #[tokio::test]
    async fn a_pending_machine_that_stopped_is_rebuilt_by_its_next_boot() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sh) = reload_lab(dir.path());
        lab.start_machine("web").await.unwrap();
        let web = lab.machine("web").unwrap();
        let new = RELOAD_BASE.replace("\"web:1\"", "\"web:2\"");
        lab.reload_with(edited(dir.path(), &new)).await.unwrap();

        web.stop(false).await.unwrap();
        assert_eq!(
            lab.status().await.pending[0].reason,
            crate::status::PendingReason::Stopped
        );
        lab.up(&["web".to_string()], quiet()).await.unwrap();
        let now = lab.machine("web").unwrap();
        assert!(!same(&now, &web), "booted the old instance");
        assert_eq!(now.state().await, PowerState::Running);
        assert!(lab.status().await.pending.is_empty());
    }

    /// Added machines join; a removed one is dropped while stopped, pending
    /// while running, and still stopped by a full `down`.
    #[tokio::test]
    async fn a_reload_adds_and_drops_machines() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sh) = reload_lab(dir.path());
        let new = r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { }
  container "cache" { image = "cache:1" nic { segment = "corp" } }
}"#;
        lab.start_machine("web").await.unwrap();
        let web = lab.machine("web").unwrap();
        let report = lab.reload_with(edited(dir.path(), new)).await.unwrap();
        let lines: Vec<String> = report.machines.iter().map(|m| m.line()).collect();
        assert!(lines[0].starts_with("cache: added"), "{lines:?}");
        assert!(lines[1].starts_with("db: dropped"), "{lines:?}");
        assert!(lines[2].starts_with("web: pending"), "{lines:?}");
        assert!(lab.machine("cache").is_ok());
        assert!(lab.machine("db").is_err());
        assert_eq!(
            lab.status().await.pending[0].reason,
            crate::status::PendingReason::Removed
        );

        lab.down(&[], false).await.unwrap();
        assert_eq!(web.state().await, PowerState::Stopped);
        assert!(lab.status().await.pending.is_empty());
        assert!(lab.machine("web").is_err(), "web outlived its stop");
    }

    /// A network change applies nothing: the declaration, the instances and
    /// the status are the ones from before, and the refusal names the change
    /// and `vmlab down`.
    #[tokio::test]
    async fn a_network_change_is_refused_and_applies_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sh) = reload_lab(dir.path());
        lab.start_machine("web").await.unwrap();
        let db = lab.machine("db").unwrap();
        let before = lab.status().await.config_digest;
        let new = RELOAD_BASE
            .replace("segment \"corp\" { }", "segment \"corp\" { mtu = 9000 }")
            .replace("\"db:1\"", "\"db:2\"");
        let err = lab
            .reload_with(edited(dir.path(), &new))
            .await
            .expect_err("refused");
        assert_eq!(err.code, crate::proto::ErrorCode::Conflict);
        assert!(
            err.message.contains("segment \"corp\" changed (mtu)"),
            "{}",
            err.message
        );
        assert!(err.message.contains("vmlab down"), "{}", err.message);
        assert!(same(&lab.machine("db").unwrap(), &db), "db was rebuilt");
        assert_eq!(lab.status().await.config_digest, before);
    }

    /// Handlers added by a reload are the ones the next event runs.
    #[tokio::test]
    async fn a_reload_swaps_the_handlers() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _sh) = reload_lab(dir.path());
        let new = RELOAD_BASE.replace(
            "  segment \"corp\" { }",
            "  segment \"corp\" { }\n  on \"container.started\" { run = \"hook.jrh\" }",
        );
        let report = lab.reload_with(edited(dir.path(), &new)).await.unwrap();
        assert!(report.handlers);
        assert!(report.machines.is_empty());
        let event = crate::proto::Event::new("container.started", "t", json!({"container": "web"}));
        let runs = super::super::matching_handler_runs(&lab, &event);
        assert_eq!(runs.len(), 1);
        assert!(runs[0].0.ends_with("hook.jrh"));
    }

    const VICTIM_MAC: crate::config::model::MacAddr =
        crate::config::model::MacAddr([0x52, 0x54, 0, 0, 0, 10]);
    const ROGUE_MAC: crate::config::model::MacAddr =
        crate::config::model::MacAddr([0x52, 0x54, 0, 0, 0, 11]);
    const VICTIM_IP: std::net::Ipv4Addr = std::net::Ipv4Addr::new(10, 0, 0, 10);
    const ROGUE_IP: std::net::Ipv4Addr = std::net::Ipv4Addr::new(10, 0, 0, 11);

    async fn two_forward_nics(
        root: &std::path::Path,
        configure: impl FnOnce(&mut FakeMachine),
    ) -> Arc<LabRuntime> {
        let config = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "t" {
  segment "first" { subnet = "10.0.0.0/24" nat = true
    forward { to = "web:80" }
  }
  segment "second" { subnet = "10.0.1.0/24" nat = true
    forward { to = "web:90" }
  }
  container "web" { image = "nginx"
    nic { segment = "first" }
    nic { segment = "second" }
  }
}"#,
            "<test>",
            root,
        )
        .unwrap();
        let sh = shared(root);
        let machine = FakeMachine::with("web", &sh, |m| {
            m.nics = config.lab.containers[0].nics.clone();
            m.macs = vec![VICTIM_MAC, ROGUE_MAC];
            // DHCP observations must work even when the agent never reports
            // any address, regardless of when it is queried.
            m.claims = vec![None, None];
            *m.state.get_mut() = PowerState::Running;
            *m.ready.get_mut() = true;
            configure(m);
        });
        let lab_cfg = config.lab.clone();
        let lab = LabRuntime::with_machines(config, vec![machine]).unwrap();
        let macs = HashMap::from([("web".to_string(), vec![VICTIM_MAC, ROGUE_MAC])]);
        lab.network
            .lock()
            .await
            .wire_gateways(&lab_cfg, &macs, &lab.host_cfg);
        lab
    }

    #[tokio::test(start_paused = true)]
    async fn readiness_waits_for_the_first_lease_and_warns_about_the_missing_second() {
        let dir = tempfile::tempdir().unwrap();
        let lab = two_forward_nics(dir.path(), |_| {}).await;
        let mut events = lab.events.subscribe();
        let dhcp = lab.network.lock().await.segments["first"]
            .gateway
            .as_ref()
            .unwrap()
            .dhcp_server()
            .unwrap();
        let ready = super::super::machine::LabServices::machine_ready(lab.as_ref(), "web");
        tokio::pin!(ready);
        assert!(futures::poll!(&mut ready).is_pending());
        dhcp.lock_recover().grant(VICTIM_MAC, VICTIM_IP);
        let now = tokio::time::Instant::now();
        ready.await;
        assert_eq!(tokio::time::Instant::now(), now);
        let skipped = events.try_recv().unwrap();
        assert_eq!(skipped.event, "forward.skipped");
        assert!(skipped.data["reason"].as_str().unwrap().contains("second"));
        assert_eq!(events.try_recv().unwrap().event, "forward.installed");
        let tracked = lab.machine_forwards.lock().await;
        assert_eq!(tracked["web"].len(), 1);
        assert_eq!(tracked["web"][0].guest_ip, VICTIM_IP);
    }

    #[tokio::test(start_paused = true)]
    async fn a_lease_after_the_ready_wait_installs_its_forward() {
        let dir = tempfile::tempdir().unwrap();
        let lab = two_forward_nics(dir.path(), |_| {}).await;
        let tasks = crate::lifecycle::TaskGroup::new();
        lab.start_forward_watchers(&tasks).await;
        super::super::machine::LabServices::machine_ready(lab.as_ref(), "web").await;
        assert!(lab.machine_forwards.lock().await.is_empty());
        let mut events = lab.events.subscribe();
        let dhcp = lab.network.lock().await.segments["second"]
            .gateway
            .as_ref()
            .unwrap()
            .dhcp_server()
            .unwrap();
        let ip = std::net::Ipv4Addr::new(10, 0, 1, 20);
        dhcp.lock_recover().grant(ROGUE_MAC, ip);
        let event = events.recv().await.unwrap();
        assert_eq!(event.event, "forward.installed");
        assert_eq!(event.data["guest"], "10.0.1.20:90");
        let tracked = lab.machine_forwards.lock().await;
        assert_eq!(tracked["web"].len(), 1);
        assert_eq!(tracked["web"][0].key.segment, "second");
        drop(tracked);
        tasks.shutdown(Duration::from_secs(1)).await;
    }

    #[tokio::test]
    async fn a_lease_arriving_during_stop_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let stop_hold = Hold::new();
        let lab =
            two_forward_nics(dir.path(), |m| m.hold_first_stop = Some(stop_hold.clone())).await;
        let mut events = lab.events.subscribe();
        let stop = lab.stop_machine("web", false);
        tokio::pin!(stop);
        assert!(futures::poll!(&mut stop).is_pending());
        stop_hold.reached().await;

        let dhcp = lab.network.lock().await.segments["first"]
            .gateway
            .as_ref()
            .unwrap()
            .dhcp_server()
            .unwrap();
        dhcp.lock_recover().grant(VICTIM_MAC, VICTIM_IP);
        let install = lab.install_leased_forwards("first");
        tokio::pin!(install);
        assert!(futures::poll!(&mut install).is_pending());
        assert!(lab.forward_statuses().await.is_empty());

        stop_hold.release();
        stop.await.unwrap();
        install.await;
        assert!(lab.forward_statuses().await.is_empty());
        assert!(
            events.try_recv().is_err(),
            "the watcher announced a forward"
        );
    }

    /// Install the forward of segment `first` and connect to it once. Gives
    /// the host port and the inode of the forward's listener.
    async fn bind_first_forward(lab: &Arc<LabRuntime>) -> (u16, u64) {
        lab.network.lock().await.segments["first"]
            .gateway
            .as_ref()
            .unwrap()
            .dhcp_server()
            .unwrap()
            .lock_recover()
            .grant(VICTIM_MAC, VICTIM_IP);
        lab.install_forwards(&["web".into()]).await;
        let forwards = lab.forward_statuses().await;
        assert_eq!(forwards.len(), 1);
        let port = forwards[0].host_port;
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        let listener = crate::labd::netservices::tests::own_listener(port).unwrap();
        (port, listener)
    }

    /// Assert that the forward's listener is closed. A freed port is free for
    /// every program on the host, and on a loaded one another program takes
    /// it now and then (VML-61), so a connection to the port proves nothing:
    /// the forward's own socket must be gone.
    fn assert_forward_closed(port: u16, listener: u64) {
        assert_ne!(
            crate::labd::netservices::tests::own_listener(port),
            Some(listener),
            "the forward still listens on port {port}"
        );
    }

    #[tokio::test]
    async fn a_failed_stop_closes_forwards_and_late_grants_do_not_reopen_them() {
        let dir = tempfile::tempdir().unwrap();
        let stop_hold = Hold::new();
        let lab = two_forward_nics(dir.path(), |m| {
            m.hold_first_stop = Some(stop_hold.clone());
            m.stop_failure = true;
        })
        .await;
        let (port, listener) = bind_first_forward(&lab).await;
        let stop = tokio::spawn({
            let lab = lab.clone();
            async move { lab.stop_machine("web", false).await }
        });
        stop_hold.reached().await;
        stop_hold.release();
        let error = stop.await.unwrap().unwrap_err();
        assert_eq!(error.to_string(), "injected stop failure");
        assert_eq!(
            lab.machine("web").unwrap().state().await,
            PowerState::Running
        );
        lab.install_leased_forwards("first").await;
        assert!(lab.forward_statuses().await.is_empty());
        assert_forward_closed(port, listener);
    }

    #[tokio::test]
    async fn an_offline_restore_closes_forwards_before_rewinding() {
        let dir = tempfile::tempdir().unwrap();
        let held = HeldRestore::new();
        let lab = two_forward_nics(dir.path(), |m| m.hold_restore = Some(held.clone())).await;
        assert!(!lab.snapshot("web", "offline").await.unwrap());
        let (port, listener) = bind_first_forward(&lab).await;
        let restore = lab.restore("web", "offline", false);
        tokio::pin!(restore);
        assert!(futures::poll!(&mut restore).is_pending());
        held.hold.reached().await;
        assert!(lab.forward_statuses().await.is_empty());
        assert_forward_closed(port, listener);
        held.hold.release();
        restore.await.unwrap();
    }

    /// A lab whose segment `lan` leased [`VICTIM_IP`] to `victim` and
    /// [`ROGUE_IP`] to `rogue`, where `rogue`'s guest reports `victim`'s
    /// address as its own. With it, the segment's NAT engine.
    async fn claimed_lease_lab(
        dir: &std::path::Path,
    ) -> (Arc<LabRuntime>, Arc<crate::net::nat::NatEngine>) {
        let sh = shared(dir);
        let config = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "t" {
  segment "lan" { subnet = "10.0.0.0/24" nat = true }
  container "victim" { image = "nginx" nic { segment = "lan" }
    port { container = 80 }
  }
  container "rogue" { image = "nginx" nic { segment = "lan" }
    port { container = 80 }
  }
}"#,
            "<test>",
            dir,
        )
        .expect("lab source");
        let nics = |name: &str| {
            let c = config.lab.containers.iter().find(|c| c.name == name);
            c.expect("declared").nics.clone()
        };
        // `victim` reports its lease. `rogue` reports `victim`'s address.
        let machines: Vec<Arc<dyn Machine>> = vec![
            FakeMachine::networked("victim", &sh, &nics("victim"), VICTIM_MAC, "10.0.0.10"),
            FakeMachine::networked("rogue", &sh, &nics("rogue"), ROGUE_MAC, "10.0.0.10"),
        ];
        let lab_cfg = config.lab.clone();
        let lab = LabRuntime::with_machines(config, machines).expect("runtime");
        let macs = HashMap::from([
            ("victim".to_string(), vec![VICTIM_MAC]),
            ("rogue".to_string(), vec![ROGUE_MAC]),
        ]);
        let engine = {
            let mut net = lab.network.lock().await;
            net.wire_gateways(&lab_cfg, &macs, &lab.host_cfg);
            let seg = &net.segments["lan"];
            let dhcp = seg.gateway.as_ref().unwrap().dhcp_server().unwrap();
            let mut dhcp = dhcp.lock_recover();
            dhcp.grant(VICTIM_MAC, VICTIM_IP);
            dhcp.grant(ROGUE_MAC, ROGUE_IP);
            seg.services.as_ref().unwrap().nat.clone().expect("nat")
        };
        (lab, engine)
    }

    /// A forward and the NAT engine's binding go to the address the segment's
    /// DHCP server leased to the machine's NIC, whatever address the guest
    /// says that NIC carries (docs/reviews/containers.md F1). `rogue` claims
    /// `victim`'s leased address: its forward still targets its own lease, and
    /// the engine still sends what it originates toward `victim`'s address to
    /// `victim`'s NIC.
    #[tokio::test]
    async fn a_forward_targets_the_dhcp_lease_not_the_guest_claim() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, engine) = claimed_lease_lab(dir.path()).await;
        let (victim_mac, victim_ip, rogue_ip) = (VICTIM_MAC, VICTIM_IP, ROGUE_IP);

        // The smaller form: the address `rogue` claims is another NIC's
        // lease, so it is not what the network is said to know of `rogue`.
        let observed = lab.forward_observations(&[]).await;
        assert_eq!(observed.lease("victim", "lan"), Some(victim_ip));
        assert_ne!(
            observed.lease("rogue", "lan"),
            Some(victim_ip),
            "rogue's claim of victim's leased address was recorded"
        );

        // `victim` first, then `rogue`: the later install is the one whose
        // binding would stand.
        lab.install_forwards(&["victim".to_string()]).await;
        lab.install_forwards(&["rogue".to_string()]).await;

        let tracked = lab.machine_forwards.lock().await;
        assert_eq!(tracked["victim"].len(), 1);
        assert_eq!(tracked["victim"][0].guest_ip, victim_ip);
        for forward in tracked.get("rogue").into_iter().flatten() {
            assert_eq!(
                forward.guest_ip, rogue_ip,
                "rogue's forward targets an address it does not hold"
            );
        }
        // What a connection through `victim`'s forward is framed to.
        assert_eq!(
            engine.guest_mac(victim_ip),
            victim_mac,
            "the engine sends victim's address to another NIC"
        );
    }

    /// On a global segment the address a forward and the NAT binding follow
    /// is the supervisor's DHCP lease, asked through `global.lease`, and not
    /// what the guest says (docs/reviews/containers.md F1, the global part).
    /// `victim` and `rogue` sit on the global segment `corp`, and each is the
    /// target of a forward on `corp`. `rogue` claims `victim`'s lease on
    /// `corp`: its forward is planned on its own lease.
    #[tokio::test]
    async fn a_global_forward_targets_the_supervisors_lease_not_the_guest_claim() {
        use crate::supervisor::global::GlobalSegments;
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let sup_sock = dir.path().join("vmlabd.sock");
        let (events, _) = tokio::sync::broadcast::channel(64);
        let globals = GlobalSegments::new_at(
            dir.path().join("global"),
            "test.internal".into(),
            None,
            None,
            events,
        );
        let _supervisor = crate::supervisor::serve_for_test(&sup_sock, globals.clone()).await;
        // The supervisor numbers `corp` from its own pool; the first /24.
        let corp = |n: u8| std::net::Ipv4Addr::new(10, 214, 0, n);
        let (victim_ip, rogue_ip) = (corp(10), corp(11));

        let config = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { global = true
    forward { to = "victim:80" }
    forward { to = "rogue:80" }
  }
  container "victim" { image = "nginx" nic { segment = "corp" } }
  container "rogue" { image = "nginx" nic { segment = "corp" } }
}"#,
            "<test>",
            dir.path(),
        )
        .expect("lab source");
        let nics = |name: &str| {
            let c = config.lab.containers.iter().find(|c| c.name == name);
            c.expect("declared").nics.clone()
        };
        let claim = victim_ip.to_string();
        let machines: Vec<Arc<dyn Machine>> = vec![
            FakeMachine::networked("victim", &sh, &nics("victim"), VICTIM_MAC, &claim),
            FakeMachine::networked("rogue", &sh, &nics("rogue"), ROGUE_MAC, &claim),
        ];
        let lab_cfg = config.lab.clone();
        let lab = LabRuntime::with_machines(config, machines).expect("runtime");
        let macs = HashMap::from([
            ("victim".to_string(), vec![VICTIM_MAC]),
            ("rogue".to_string(), vec![ROGUE_MAC]),
        ]);
        {
            let mut net = lab.network.lock().await;
            net.wire_gateways(&lab_cfg, &macs, &lab.host_cfg);
            net.attach_globals_via(&sup_sock, "t").await;
            assert!(
                net.global_warnings().is_empty(),
                "{:?}",
                net.global_warnings()
            );
        }
        {
            let dhcp = globals.dhcp_server("corp").await.expect("served here");
            let mut dhcp = dhcp.lock_recover();
            dhcp.grant(VICTIM_MAC, victim_ip);
            dhcp.grant(ROGUE_MAC, rogue_ip);
        }

        let observed = lab.forward_observations(&[]).await;
        assert_eq!(observed.lease("victim", "corp"), Some(victim_ip));
        assert_eq!(
            observed.lease("rogue", "corp"),
            Some(rogue_ip),
            "rogue is recorded with something other than its own lease"
        );
        let plan = forward_plan::plan(
            &forward_plan::ForwardInputs {
                lab: &lab.config().lab,
                observed: &observed,
                isolated: false,
            },
            &[],
        );
        assert!(plan.skipped.is_empty(), "{:#?}", plan.skipped);
        let target = |m: &str| {
            let r = plan.rules.iter().find(|r| r.machine == m);
            r.unwrap_or_else(|| panic!("no rule for {m}: {plan:#?}"))
        };
        assert_eq!(target("victim").guest_ip, victim_ip);
        assert_eq!(target("victim").prime_mac, Some(VICTIM_MAC));
        assert_eq!(
            target("rogue").guest_ip,
            rogue_ip,
            "rogue's forward targets an address it does not hold"
        );

        // A supervisor that cannot be asked vouches for nothing.
        lab.network.lock().await.supervisor = Some(dir.path().join("gone.sock"));
        let observed = lab.forward_observations(&[]).await;
        assert!(observed.leases.is_empty(), "{observed:?}");
    }

    /// Readiness installs the LAN forward first. The delayed global lease
    /// installs the global forward and ends its watcher. Both plans use the
    /// address and MAC of the NIC on their own segment (containers review F1).
    #[tokio::test]
    async fn a_late_global_lease_installs_the_forward_for_its_own_nic() {
        use crate::supervisor::global::GlobalSegments;
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let sup_sock = dir.path().join("vmlabd.sock");
        let (events, _) = tokio::sync::broadcast::channel(64);
        let globals = GlobalSegments::new_at(
            dir.path().join("global"),
            "test.internal".into(),
            None,
            None,
            events,
        );
        let _supervisor = crate::supervisor::serve_for_test(&sup_sock, globals.clone()).await;
        let corp_ip = std::net::Ipv4Addr::new(10, 214, 0, 20);
        let lan_ip = std::net::Ipv4Addr::new(10, 0, 0, 20);
        let (corp_mac, lan_mac) = (VICTIM_MAC, ROGUE_MAC);

        let config = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "t" {
  segment "corp" { global = true
    forward { to = "web:90" }
  }
  segment "lan" { subnet = "10.0.0.0/24" nat = true
    forward { to = "web:80" }
  }
  container "web" { image = "nginx"
    nic { segment = "corp" }
    nic { segment = "lan" }
  }
}"#,
            "<test>",
            dir.path(),
        )
        .expect("lab source");
        let nics = config.lab.containers[0].nics.clone();
        let (corp_claim, lan_claim) = (corp_ip.to_string(), lan_ip.to_string());
        let machine = FakeMachine::multi_networked(
            "web",
            &sh,
            &nics,
            &[corp_mac, lan_mac],
            &[&corp_claim, &lan_claim],
        );
        let lab_cfg = config.lab.clone();
        let lab = LabRuntime::with_machines(config, vec![machine.clone()]).expect("runtime");
        let macs = HashMap::from([("web".to_string(), vec![corp_mac, lan_mac])]);
        let (dhcp, engine) = {
            let mut net = lab.network.lock().await;
            net.wire_gateways(&lab_cfg, &macs, &lab.host_cfg);
            net.attach_globals_via(&sup_sock, "t").await;
            assert!(
                net.global_warnings().is_empty(),
                "{:?}",
                net.global_warnings()
            );
            let lan = &net.segments["lan"];
            let dhcp = lan.gateway.as_ref().unwrap().dhcp_server().unwrap();
            (
                dhcp,
                lan.services.as_ref().unwrap().nat.clone().expect("nat"),
            )
        };
        // The global NIC reports no address at readiness. Its DHCP lease arrives
        // after readiness has already installed the LAN listener.
        let hide_corp = Arc::new(AtomicBool::new(true));
        assert!(
            machine
                .on_guest_ips
                .set(Box::new({
                    let hide_corp = hide_corp.clone();
                    move |claims| {
                        if hide_corp.load(Ordering::SeqCst) {
                            claims[0] = None;
                        }
                    }
                }))
                .is_ok()
        );
        dhcp.lock_recover().grant(lan_mac, lan_ip);
        *machine.state.write().await = PowerState::Running;
        *machine.ready.write().await = true;
        let tasks = crate::lifecycle::TaskGroup::new();
        lab.start_forward_watchers(&tasks).await;
        lab.machine_ready("web").await;
        assert_eq!(lab.forward_statuses().await.len(), 1);
        let mut events = lab.events.subscribe();
        globals
            .dhcp_server("corp")
            .await
            .expect("served here")
            .lock_recover()
            .grant(corp_mac, corp_ip);
        let event = events.recv().await.unwrap();
        assert_eq!(event.event, "forward.installed");
        assert_eq!(event.data["guest"], "10.214.0.20:90");
        let watch = lab
            .global_forward_watches
            .lock_recover()
            .remove(&("web".into(), "corp".into()))
            .expect("global watcher");
        watch.await.unwrap();

        hide_corp.store(false, Ordering::SeqCst);
        let observed = lab.forward_observations(&[]).await;
        let plan = forward_plan::plan(
            &forward_plan::ForwardInputs {
                lab: &lab.config().lab,
                observed: &observed,
                isolated: false,
            },
            &[],
        );
        assert_eq!(plan.rules.len(), 2);
        for (segment, ip, mac) in [("corp", corp_ip, corp_mac), ("lan", lan_ip, lan_mac)] {
            let rule = plan
                .rules
                .iter()
                .find(|rule| rule.segment == segment)
                .unwrap();
            assert_eq!(rule.guest_ip, ip);
            assert_eq!(rule.prime_mac, Some(mac));
        }
        let installed = lab.forward_statuses().await;
        assert_eq!(installed.len(), 2);
        assert_eq!(installed[1].segment, "corp");
        let host = (std::net::Ipv4Addr::LOCALHOST, installed[1].host_port);
        let connection = tokio::net::TcpStream::connect(host).await.unwrap();
        assert_eq!(engine.guest_mac(lan_ip), lan_mac);
        drop(connection);
        let forward_id = lab.machine_forwards.lock().await["web"]
            .iter()
            .find(|forward| forward.key.segment == "corp")
            .and_then(|forward| forward.id)
            .expect("installed corp forward");
        assert_eq!(
            globals.forward_presence("corp", forward_id).await,
            Some((true, true))
        );
        lab.stop_machine("web", false).await.unwrap();
        assert!(lab.forward_statuses().await.is_empty());
        // The kernel can reuse the listener's port as soon as it closes.
        assert_eq!(
            globals.forward_presence("corp", forward_id).await,
            Some((false, false))
        );
        tasks.cancel_token().cancel();
        lab.network.lock().await.detach_globals("t").await;
    }

    #[tokio::test]
    async fn a_global_forward_watch_ends_on_peer_refusal_or_guest_exit() {
        use crate::proto::{
            CommandError, SupRequest,
            server::{Handler, Server, Streamer},
        };

        struct LeaseReplies {
            attempts: tokio::sync::mpsc::UnboundedSender<()>,
            peer_serves: bool,
        }

        #[async_trait::async_trait]
        impl Handler<SupRequest> for LeaseReplies {
            async fn handle(
                &self,
                request: SupRequest,
                _: &Streamer,
            ) -> Result<Value, CommandError> {
                assert!(matches!(
                    request,
                    SupRequest::GlobalLease { claimed: None, .. }
                ));
                self.attempts.send(()).unwrap();
                if self.peer_serves {
                    Err(CommandError::unsupported(
                        "segment is served by a peer host",
                    ))
                } else {
                    Ok(json!({"ip": null}))
                }
            }
        }

        for peer_serves in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let lab = two_forward_nics(dir.path(), |_| {}).await;
            let supervisor = dir.path().join("vmlabd.sock");
            let (attempts, mut requests) = tokio::sync::mpsc::unbounded_channel();
            let _server = Server::bind(
                &supervisor,
                Arc::new(LeaseReplies {
                    attempts,
                    peer_serves,
                }),
            )
            .await
            .unwrap();
            let watch = tokio::spawn(LabRuntime::watch_global_forward(
                Arc::downgrade(&lab),
                lab.script_shutdown.clone(),
                ("web".into(), "first".into()),
                LeaseAuthority::Global {
                    supervisor,
                    name: "first".into(),
                },
            ));
            requests.recv().await.unwrap();
            if !peer_serves {
                requests.recv().await.unwrap();
                lab.machine("web").unwrap().stop(false).await.unwrap();
            }
            watch.await.unwrap();
            assert!(requests.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn script_block_port_accepts_tcp_and_udp_but_rejects_icmp() {
        let dir = tempfile::tempdir().unwrap();
        let (lab, _engine) = claimed_lease_lab(dir.path()).await;
        let script = r#"use vmlab

fn main(lab: Lab) {
    let lan = lab.segment("lan").expect("segment")
    let tcp = lan.block_port("192.0.2.0/24", "tcp", 80).expect("tcp")
    let udp = lan.block_port("192.0.2.0/24", "udp", 80).expect("udp")
    let icmp = lan.block_port("192.0.2.0/24", "icmp", 80).expect("icmp")
}
"#;
        let error = crate::scripting::run_script_source(
            lab,
            script.into(),
            "block-port.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            Arc::new(|_| {}),
        )
        .await
        .unwrap_err();
        let error = format!("{error:#}");
        assert!(
            error.contains("icmp: `port` requires `proto` to be `tcp` or `udp`"),
            "{error}"
        );
    }

    /// A script's `seg.forward()` goes to the address the segment's DHCP
    /// server leased to the machine's NIC, as a declared forward does
    /// (docs/reviews/wscript.md F1). `rogue` reports `victim`'s leased
    /// address: a connection to the host port the script forwarded to
    /// `rogue` opens toward `rogue`'s lease, framed to `rogue`'s NIC.
    #[tokio::test]
    async fn a_script_forward_targets_the_dhcp_lease_not_the_guest_claim() {
        use crate::net::frame::{EthView, Ipv4View, TcpView};
        use crate::net::switch::PortClass;
        let dir = tempfile::tempdir().unwrap();
        let (lab, engine) = claimed_lease_lab(dir.path()).await;
        // `victim` is up with its own forward, so the engine knows its NIC.
        engine.learn_mac(VICTIM_IP, VICTIM_MAC);
        // A NIC on the segment that has taught the switch no address: it is
        // sent what the switch floods, so every frame for a NIC that has not
        // spoken either.
        let mut tap = {
            let net = lab.network.lock().await;
            net.segments["lan"]
                .switch
                .add_channel_port(PortClass::Guest { isolated: false })
        };
        // Ask for an automatic port and connect using only the value
        // reported to the script (docs/reviews/wscript.md N5).
        let script = r#"use vmlab

fn main(lab: Lab) {
    let lan = lab.segment("lan").expect("segment")
    let port = lan.forward(0, "rogue", 80).expect("forward")
    lab.log(fmt("{}", port))
}
"#
        .to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        let sink: crate::scripting::OutputSink = Arc::new(move |line| tx.send(line).unwrap());
        crate::scripting::run_script_source(
            lab.clone(),
            script,
            "forward.jrh",
            dir.path().to_path_buf(),
            None,
            None,
            sink,
        )
        .await
        .expect("script");

        let host_port: u16 = rx.try_recv().unwrap().trim().parse().unwrap();
        assert_ne!(host_port, 0);
        // Held open: the forward opens toward the guest once it accepts.
        let _client = tokio::net::TcpStream::connect(("127.0.0.1", host_port))
            .await
            .expect("the forwarded port accepts");
        let (to_mac, to_ip) = loop {
            let frame = tap.rx.recv().await.expect("the segment's switch is up");
            let Some(eth) = EthView::parse(&frame) else {
                continue;
            };
            let Some(ip) = Ipv4View::parse(eth.payload()) else {
                continue;
            };
            match TcpView::parse(ip.payload()) {
                Some(tcp) if tcp.dst_port() == 80 => break (eth.dst_mac(), ip.dst()),
                _ => {}
            }
        };
        assert_eq!(
            to_ip, ROGUE_IP,
            "the script's forward to rogue opens toward another machine's address"
        );
        assert_eq!(
            to_mac, ROGUE_MAC,
            "the script's forward to rogue is framed to another machine's NIC"
        );
    }

    /// A script forward is aimed at the machine's NIC on the segment the
    /// handle names, not at the first NIC that reports an address
    /// (docs/reviews/wscript.md F1, the second fault), and a machine with no
    /// NIC there is refused by name.
    #[tokio::test]
    async fn a_script_forward_targets_the_nic_on_its_own_segment() {
        use crate::config::model::MacAddr;
        use std::net::Ipv4Addr;
        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let config = crate::config::load_lab_source(
            r#"import <vmlab.wcl>
lab "t" {
  segment "a" { subnet = "10.0.1.0/24" nat = true }
  segment "b" { subnet = "10.0.2.0/24" nat = true }
  segment "c" { subnet = "10.0.3.0/24" nat = true }
  container "two" { image = "nginx"
    nic { segment = "a" }
    nic { segment = "b" }
  }
}"#,
            "<test>",
            dir.path(),
        )
        .expect("lab source");
        let nics = config.lab.containers[0].nics.clone();
        let mac_a = MacAddr([0x52, 0x54, 0, 0, 1, 5]);
        let mac_b = MacAddr([0x52, 0x54, 0, 0, 2, 5]);
        let two = {
            let mut m =
                Arc::into_inner(FakeMachine::networked("two", &sh, &nics, mac_a, "10.0.1.5"))
                    .expect("sole owner");
            m.macs = vec![mac_a, mac_b];
            m.claims = vec![Some("10.0.1.5".into()), Some("10.0.2.5".into())];
            Arc::new(m)
        };
        let lab_cfg = config.lab.clone();
        let lab =
            LabRuntime::with_machines(config, vec![two as Arc<dyn Machine>]).expect("runtime");
        let macs = HashMap::from([("two".to_string(), vec![mac_a, mac_b])]);
        lab.network
            .lock()
            .await
            .wire_gateways(&lab_cfg, &macs, &lab.host_cfg);

        assert_eq!(
            lab.script_forward_target("b", "two").await,
            Ok((Ipv4Addr::new(10, 0, 2, 5), Some(mac_b)))
        );
        assert_eq!(
            lab.script_forward_target("a", "two").await,
            Ok((Ipv4Addr::new(10, 0, 1, 5), Some(mac_a)))
        );
        let none = lab.script_forward_target("c", "two").await.unwrap_err();
        assert!(none.contains("no NIC on segment \"c\""), "{none}");
    }

    // ---- dev machines review F4 and F5 (card 695) ----

    /// A dev machine's guest as the syncer reaches it: the in-memory guest
    /// and its watch behind the sessions seam, with no machine under them.
    struct DevGuest {
        guest: Arc<crate::labd::workspace::guest::fake::FakeGuest>,
        watcher: Arc<crate::labd::workspace::guest::fake::FakeWatcher>,
    }

    #[async_trait::async_trait]
    impl crate::labd::workspace::syncer::GuestSessions for DevGuest {
        async fn open(&self) -> Result<Box<dyn crate::labd::workspace::guest::GuestFs>> {
            Ok(Box::new(self.guest.clone()))
        }
        async fn watch(
            &self,
            _root: &str,
            _prune: Vec<String>,
        ) -> Result<Box<dyn crate::labd::workspace::guest::GuestWatch>> {
            Ok(self.watcher.session())
        }
        async fn claim_root(&self, root: &str) -> Result<()> {
            self.guest.dir(root);
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl crate::labd::workspace::windows::GuestRun for DevGuest {
        async fn run(&self, _argv: Vec<String>) -> Result<crate::labd::workspace::windows::Ran> {
            Ok(crate::labd::workspace::windows::Ran {
                exit_code: 0,
                stderr: String::new(),
            })
        }
    }

    const DEV_LAB: &str = r#"import <vmlab.wcl>
lab "t" {
  @dev(default = true, workspace = "./src") vm "dev01" { template = "x86_64/t" }
}"#;

    /// A lab whose `dev01` declares the workspace `./src`, holding `main.rs`.
    fn dev_lab(dir: &std::path::Path) -> Arc<LabRuntime> {
        std::fs::create_dir(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "agreed").unwrap();
        let sh = shared(dir);
        lab_of(
            dir,
            DEV_LAB,
            vec![FakeMachine::new("dev01", MachineKind::Vm, &sh)],
        )
    }

    /// Start `dev01`'s syncer over an in-memory guest and wait for the pass
    /// that seeds it, so every test below starts from an agreed workspace.
    async fn dev_lab_syncing(
        lab: &Arc<LabRuntime>,
    ) -> (
        crate::labd::workspace::Workspace,
        Arc<crate::labd::workspace::guest::fake::FakeGuest>,
        Arc<crate::labd::workspace::guest::fake::FakeWatcher>,
    ) {
        use crate::labd::workspace::guest::fake::{FakeGuest, FakeWatcher};
        let ws = lab.workspace_of("dev01").expect("the workspace resolves");
        let guest = Arc::new(FakeGuest::new());
        let watcher = FakeWatcher::new(guest.clone(), &ws.guest_root);
        lab.workspaces
            .start(
                ws.clone(),
                Arc::new(DevGuest {
                    guest: guest.clone(),
                    watcher: watcher.clone(),
                }),
                lab.events.clone(),
            )
            .await;
        let syncer = lab.workspaces.get("dev01").await.expect("the syncer");
        let seeded = syncer.pass_now().await.expect("the seeding pass");
        assert!(seeded.trouble.is_none(), "{:?}", seeded.trouble);
        assert_eq!(
            guest.text(&format!("{}/main.rs", ws.guest_root)).as_deref(),
            Some("agreed")
        );
        (ws, guest, watcher)
    }

    /// The guest writes `new.rs`, and no pull of it succeeds: guest work that
    /// no pass can carry to the host, however many run.
    fn guest_work_no_pass_can_carry(
        ws: &crate::labd::workspace::Workspace,
        guest: &crate::labd::workspace::guest::fake::FakeGuest,
        watcher: &crate::labd::workspace::guest::fake::FakeWatcher,
    ) {
        let path = format!("{}/new.rs", ws.guest_root);
        guest.file(&path, "guest work", 901);
        for _ in 0..64 {
            guest.fail_pull(&path);
        }
        watcher.mark("new.rs");
    }

    /// Review dev-machines F4: `down` stops the syncer ahead of the machine,
    /// and a guest write the watch has just reported is carried to the host
    /// by a last pass first. Without one it stays in the guest only.
    #[tokio::test]
    async fn a_down_takes_a_last_pass_that_carries_guest_work_to_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let (ws, guest, watcher) = dev_lab_syncing(&lab).await;

        guest.file(&format!("{}/main.rs", ws.guest_root), "guest work", 900);
        guest.file(&format!("{}/new.rs", ws.guest_root), "new", 901);
        watcher.mark("main.rs");
        watcher.mark("new.rs");
        lab.down(&[], false).await.expect("down");

        assert!(lab.workspaces.get("dev01").await.is_none());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/main.rs")).unwrap(),
            "guest work",
            "the stop took no last pass"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/new.rs"))
                .ok()
                .as_deref(),
            Some("new")
        );
        // In step at the stop, so nothing stands in a restore's way.
        lab.snapshot("dev01", "s").await.expect("snapshot");
        lab.restore("dev01", "s", false).await.expect("restore");
    }

    /// Review dev-machines F4: what the last pass before a stop could not
    /// carry is written on the ledger, and an offline restore refuses on it
    /// by name until the discard flag says to lose it.
    #[tokio::test]
    async fn a_restore_of_a_stopped_machine_refuses_on_work_its_last_pass_left_owed() {
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let (ws, guest, watcher) = dev_lab_syncing(&lab).await;
        lab.snapshot("dev01", "s").await.expect("snapshot");

        guest_work_no_pass_can_carry(&ws, &guest, &watcher);
        lab.down(&[], false).await.expect("down");
        assert!(!dir.path().join("src/new.rs").exists());

        let refused = lab
            .restore("dev01", "s", false)
            .await
            .expect_err("the restore discards guest work the host never took");
        let said = format!("{refused:#}");
        assert!(said.contains("new.rs"), "{said}");
        assert!(said.contains("--discard-guest-changes"), "{said}");

        lab.restore("dev01", "s", true).await.expect("discarding");
        let ledger = crate::labd::workspace::ledger::Ledger::load(
            &ws.ledger_path,
            &ws.host_root,
            &ws.guest_root,
        );
        assert!(ledger.reseed_owed);
        assert_eq!(ledger.left_owed, None, "the rewind discarded what was owed");
    }

    /// Review dev-machines F5: `destroy` deletes the guest working copy, and
    /// a halted workspace holds guest versions the host never took. The
    /// machine is down here, so the halt is the one its ledger records.
    #[tokio::test]
    async fn a_destroy_of_a_halted_workspace_refuses_without_the_discard_flag() {
        use crate::labd::workspace::ledger::Ledger;
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let ws = lab.workspace_of("dev01").expect("the workspace resolves");
        let mut ledger = Ledger::new(&ws.host_root, &ws.guest_root);
        ledger.halted = vec!["main.rs".into()];
        ledger.save(&ws.ledger_path).unwrap();

        let refused = lab
            .destroy_machine("dev01", false)
            .await
            .expect_err("the destroy deletes the guest copy of a halted path");
        let said = format!("{refused:#}");
        assert!(said.contains("main.rs"), "{said}");
        assert!(said.contains("--discard-guest-changes"), "{said}");
        assert!(ws.ledger_path.exists(), "a refused destroy removes nothing");

        lab.destroy_machine("dev01", true)
            .await
            .expect("discarding");
        assert!(!ws.ledger_path.exists());
    }

    /// Review dev-machines F5, for a running machine: the destroy takes a
    /// last pass, and refuses on the path that pass could not carry.
    #[tokio::test]
    async fn a_destroy_of_a_workspace_with_unsynced_paths_refuses_without_the_discard_flag() {
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let (ws, guest, watcher) = dev_lab_syncing(&lab).await;
        guest_work_no_pass_can_carry(&ws, &guest, &watcher);

        let refused = lab
            .destroy_machine("dev01", false)
            .await
            .expect_err("the destroy deletes guest work the host never took");
        let said = format!("{refused:#}");
        assert!(said.contains("new.rs"), "{said}");
        assert!(said.contains("--discard-guest-changes"), "{said}");
        assert!(
            lab.workspaces.get("dev01").await.is_some(),
            "a refused destroy stops nothing"
        );

        lab.destroy_machine("dev01", true)
            .await
            .expect("discarding");
        assert!(lab.workspaces.get("dev01").await.is_none());
        assert!(!ws.ledger_path.exists());
    }

    #[tokio::test]
    async fn restore_refuses_an_edit_after_the_flush_drain() {
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let (ws, guest, watcher) = dev_lab_syncing(&lab).await;
        lab.snapshot("dev01", "s").await.unwrap();
        watcher.mute();
        let drains = watcher.drains();
        let edit = async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while watcher.drains() == drains {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("restore did not flush");
            // Queue the clean answer first, then a save outside that batch.
            watcher.unmute();
            guest_work_no_pass_can_carry(&ws, &guest, &watcher);
        };
        let (result, ()) = tokio::join!(lab.restore("dev01", "s", false), edit);
        let err = result.expect_err("restore lost the late save");
        assert!(format!("{err:#}").contains("new.rs"), "{err:#}");
        assert!(lab.workspaces.is_running("dev01").await);
        lab.workspaces.stop_all().await;
    }

    /// Review wscript F3: `up` cancels a provision by dropping the future of
    /// the host call it waits in. A restore dropped there had taken the
    /// syncer off the workspace and never put it back, and nothing said so.
    /// The restore runs to its end whoever stops waiting for it.
    #[tokio::test]
    async fn a_cancelled_restore_puts_the_syncer_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "agreed").unwrap();
        let sh = shared(dir.path());
        let held = HeldRestore::new();
        let mut m =
            Arc::into_inner(FakeMachine::new("dev01", MachineKind::Vm, &sh)).expect("sole owner");
        m.hold_restore = Some(held.clone());
        let lab = lab_of(dir.path(), DEV_LAB, vec![Arc::new(m)]);
        dev_lab_syncing(&lab).await;
        lab.snapshot("dev01", "s").await.expect("snapshot");
        assert!(lab.workspaces.get("dev01").await.is_some());

        let token = tokio_util::sync::CancellationToken::new();
        let run = tokio::spawn(crate::scripting::run_script_source(
            lab.clone(),
            r#"use vmlab
fn main(lab: Lab) { let r = lab.this_vm().expect("vm").restore("s") }
"#
            .into(),
            "restore.jrh",
            dir.path().to_path_buf(),
            Some(crate::scripting::ScriptOwner::provision("dev01").cancelled_by(token.clone())),
            None,
            Arc::new(|_| {}),
        ));
        held.hold.reached().await;
        assert!(
            lab.workspaces.get("dev01").await.is_none(),
            "the restore rewinds under a running syncer"
        );
        // Dev-machines N4: reload must wait until it can see the syncer
        // again, even when the restore's caller goes away.
        let reload = lab.reload_with(edited(dir.path(), DEV_LAB));
        tokio::pin!(reload);
        tokio::select! {
            biased;
            _ = &mut reload => panic!("reload missed the suspended syncer"),
            _ = std::future::ready(()) => {}
        }
        token.cancel();
        let err = run
            .await
            .expect("the script run")
            .expect_err("the cancelled script completed");
        assert!(err.is::<crate::scripting::ScriptCancelled>(), "{err:#}");

        held.hold.release();
        assert!(
            held.returned().await,
            "the restore was dropped at the machine's restore, between suspend and resume"
        );
        reload.await.expect("reload after resume");
        run_until_stalled().await;
        assert!(
            lab.workspaces.get("dev01").await.is_some(),
            "the cancelled restore left the workspace with no syncer"
        );
        lab.workspaces.stop_all().await;
    }

    /// Review dev-machines F4 and F5 together: a `down` leaves work owed, and
    /// the lab's `destroy` refuses on the record that stop wrote.
    #[tokio::test]
    async fn a_lab_destroy_refuses_on_work_a_stop_left_owed() {
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let (ws, guest, watcher) = dev_lab_syncing(&lab).await;
        guest_work_no_pass_can_carry(&ws, &guest, &watcher);
        lab.down(&[], false).await.expect("down");

        let refused = lab
            .destroy(false)
            .await
            .expect_err("the destroy deletes guest work the host never took");
        let said = format!("{refused:#}");
        assert!(said.contains("new.rs"), "{said}");
        assert!(said.contains("--discard-guest-changes"), "{said}");
        assert!(ws.ledger_path.exists(), "a refused destroy removes nothing");

        std::fs::rename(&ws.host_root, dir.path().join("away")).unwrap();
        let refused = lab.destroy(false).await.unwrap_err();
        assert!(format!("{refused:#}").contains("new.rs"));
        lab.destroy(true).await.expect("discarding");
        assert!(!ws.ledger_path.exists());
    }

    /// A forced `down` does not wait on the guest, so it takes no last pass.
    /// Its record says so, and a restore of the stopped machine refuses.
    #[tokio::test]
    async fn a_forced_down_records_that_no_last_pass_ran() {
        let dir = tempfile::tempdir().unwrap();
        let lab = dev_lab(dir.path());
        let (ws, _guest, _watcher) = dev_lab_syncing(&lab).await;
        lab.snapshot("dev01", "s").await.expect("snapshot");
        lab.down(&[], true).await.expect("down");

        let ledger = crate::labd::workspace::ledger::Ledger::load(
            &ws.ledger_path,
            &ws.host_root,
            &ws.guest_root,
        );
        let left = ledger.left_owed.expect("the forced stop left a record");
        assert!(left.why.contains("by force"), "{}", left.why);
        let refused = lab
            .restore("dev01", "s", false)
            .await
            .expect_err("nothing asked the guest before the stop");
        let said = format!("{refused:#}");
        assert!(said.contains("by force"), "{said}");
        assert!(said.contains("vmlab up dev01"), "{said}");
    }

    /// Review lab-lifecycle-2 F18: a boot verb replaces the lab daemon after
    /// an edit when "nothing would be lost", and it asked only whether a
    /// machine runs or a download is under way. An offline restore is neither,
    /// and the replacement cut it where it stood.
    #[tokio::test]
    async fn a_daemon_at_work_on_stopped_machines_is_not_restarted() {
        use crate::cli::lab::{DaemonFreshness, daemon_freshness};

        let dir = tempfile::tempdir().unwrap();
        let sh = shared(dir.path());
        let held = HeldRestore::new();
        let mut machine = Arc::into_inner(FakeMachine::new("a", MachineKind::Vm, &sh)).unwrap();
        machine.hold_restore = Some(held.clone());
        let lab = lab_of(
            dir.path(),
            r#"import <vmlab.wcl>
lab "t" { vm "a" { template = "x86_64/t" } }"#,
            vec![Arc::new(machine)],
        );
        lab.snapshot("a", "s").await.expect("snapshot");

        let restore = tokio::spawn({
            let lab = lab.clone();
            async move { lab.restore("a", "s", false).await }
        });
        // The restore is inside the machine's image step.
        held.hold.reached().await;
        let status = lab.status().await;
        assert!(status.all_stopped(), "the restore is an offline one");
        assert!(status.pulls.is_empty());
        let during = daemon_freshness("t", &status, "the digest of an edited file");

        held.hold.release();
        restore.await.unwrap().expect("restore");
        let after = daemon_freshness("t", &lab.status().await, "the digest of an edited file");

        assert_ne!(
            during,
            DaemonFreshness::Restart,
            "the daemon would be replaced in the middle of its restore"
        );
        let DaemonFreshness::Refuse(why) = during else {
            panic!("a restore under way is not reloaded over: {during:?}");
        };
        assert!(why.contains("the restore of a"), "{why}");
        assert_eq!(
            after,
            DaemonFreshness::Restart,
            "an idle daemon is replaced as before"
        );
    }
}
