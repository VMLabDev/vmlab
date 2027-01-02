//! **Lab status** — the typed projection every surface renders (ADR-0004).
//!
//! The lab daemon produces one [`LabStatus`] per `status` call; every consumer
//! reads *this* value rather than keys out of a hand-built JSON object. Two
//! rules keep it honest:
//!
//! - **Kind-specific fields are modelled, not mapped.** A VM's template and a
//!   container's health live in [`MachineDetail`]'s variants, so a field
//!   belonging to one kind cannot be read from the other and a rename is a
//!   compile error at every consumer — the failure that once rendered the CLI's
//!   status table as nothing.
//! - **Surfaces render, they do not derive.** The step from raw power state,
//!   readiness and health to the words a user sees happens once, in
//!   [`MachineLabel::derive`], so no two surfaces can describe the same lab
//!   differently.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

// ---- vocabulary -------------------------------------------------------------

/// A machine's raw power state, as the daemon tracks it.
///
/// Reported in the projection for detail views and `vmlab status --verbose`;
/// what a surface shows by default is the derived [`MachineLabel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    Stopped,
    Starting,
    Running,
    Stopping,
    /// The guest put itself to sleep (ACPI S3): the emulator is alive and
    /// holding the guest's memory, its vCPUs are stopped, and nothing in the
    /// guest — the agent included — answers until it is woken. VMs only; a
    /// container micro-VM never sleeps.
    Suspended,
}

impl fmt::Display for PowerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Suspended => "suspended",
        })
    }
}

/// Which of the two kinds a machine is.
///
/// Reported, so a caller can *say* what it is holding — an icon in a UI, the
/// word in an error, the filter behind `lab.vms()`. Never so a caller can pick
/// a code path for driving it: that difference belongs on
/// [`Machine`](crate::labd::machine::Machine), as a capability or as
/// implementation behind it (ADR-0002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineKind {
    Vm,
    Container,
}

impl fmt::Display for MachineKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Vm => "vm",
            Self::Container => "container",
        })
    }
}

/// How much attention a [`MachineLabel`] deserves, derived with it so a badge
/// colour is not a second opinion about what the state means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Up and doing its job.
    Success,
    /// On its way somewhere: worth watching, not worth acting on.
    Warning,
    /// Wrong: a failing healthcheck, a non-zero exit.
    Danger,
    /// Deliberately not running.
    Neutral,
}

/// What a machine is doing, in the words every surface uses for it.
///
/// The vocabulary is deliberately richer than [`PowerState`]: "running" and
/// "booting" are the same power state, and the difference is the one users ask
/// about. Carries the exit code where it has one, so the console can style
/// `exited (1)` without re-deriving the sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LabelState {
    /// Running, ready, and not failing a healthcheck.
    Running,
    /// A VM whose guest is up but that is not ready yet: its agent has not
    /// answered, or a first-boot script or a deferred agent refresh (§19.4)
    /// is still running.
    Booting,
    /// Mid-start, or a container whose entrypoint has not signalled ready —
    /// which is genuinely not "booting".
    Starting,
    /// Running, but its healthcheck is failing.
    Unhealthy,
    /// Mid-shutdown. Not in the vocabulary table on issue #7, which enumerates
    /// the six labels the CLI and console disagreed about; a machine on the
    /// stop ladder still has a live QEMU process, and calling that "stopped"
    /// would say it is down while it is not.
    Stopping,
    /// Stopped, having exited non-zero. Containers only: a VM reports no exit
    /// status, so a crashed one reads `stopped` — giving VMs one would be a new
    /// status field, which issue #7 puts out of scope.
    Exited { code: i32 },
    /// Stopped cleanly.
    Stopped,
    /// The guest went to sleep (ACPI S3). Not stopped — QEMU is alive and the
    /// guest resumes exactly where it was — and not running either, since
    /// nothing in it answers: `vmlab vm start` wakes it, and `prevent_sleep`
    /// keeps it from staying asleep at all.
    Suspended,
}

impl LabelState {
    fn severity(&self) -> Severity {
        match self {
            Self::Running => Severity::Success,
            Self::Booting | Self::Starting | Self::Stopping | Self::Suspended => Severity::Warning,
            Self::Unhealthy | Self::Exited { .. } => Severity::Danger,
            Self::Stopped => Severity::Neutral,
        }
    }
}

impl fmt::Display for LabelState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Running => f.write_str("running"),
            Self::Booting => f.write_str("booting"),
            Self::Starting => f.write_str("starting"),
            Self::Unhealthy => f.write_str("unhealthy"),
            Self::Stopping => f.write_str("stopping"),
            Self::Exited { code } => write!(f, "exited ({code})"),
            Self::Stopped => f.write_str("stopped"),
            Self::Suspended => f.write_str("suspended"),
        }
    }
}

/// A machine's derived status: the state, the sentence for it, and how alarming
/// it is.
///
/// `text` travels on the wire already rendered rather than being rebuilt per
/// surface — that is what stops `vmlab status` and the console from wording the
/// same machine differently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineLabel {
    #[serde(flatten)]
    pub state: LabelState,
    pub text: String,
    pub severity: Severity,
}

impl MachineLabel {
    /// **The** derivation (ADR-0004): raw power state plus readiness plus
    /// whatever the kind knows about health and exit codes, in one place.
    ///
    /// Order matters where the inputs overlap. A machine that is running but
    /// not ready is reported as on its way up even if a healthcheck has already
    /// failed once — a probe against an entrypoint that has not finished
    /// starting says nothing yet.
    pub fn derive(state: PowerState, ready: bool, detail: &MachineDetail) -> Self {
        let state = match state {
            PowerState::Starting => LabelState::Starting,
            PowerState::Running if !ready => match detail {
                MachineDetail::Vm(_) => LabelState::Booting,
                MachineDetail::Container(_) => LabelState::Starting,
            },
            PowerState::Running => match detail.health() {
                Some(false) => LabelState::Unhealthy,
                _ => LabelState::Running,
            },
            PowerState::Stopping => LabelState::Stopping,
            // Before readiness and health: a sleeping guest answers neither,
            // and whatever they last said is not what it is doing now.
            PowerState::Suspended => LabelState::Suspended,
            PowerState::Stopped => match detail.exit_code() {
                Some(code) if code != 0 => LabelState::Exited { code },
                _ => LabelState::Stopped,
            },
        };
        Self::from(state)
    }
}

impl From<LabelState> for MachineLabel {
    fn from(state: LabelState) -> Self {
        Self {
            text: state.to_string(),
            severity: state.severity(),
            state,
        }
    }
}

impl fmt::Display for MachineLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

// ---- machines ---------------------------------------------------------------

/// One NIC's addressing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NicStatus {
    /// `None` on a NAT-only NIC that joins no segment.
    pub segment: Option<String>,
    pub mac: Option<String>,
    pub static_ip: Option<String>,
    /// Live address reported by the agent; `None` until the guest is ready.
    pub ip: Option<String>,
}

/// Live guest RAM and the last virtio balloon driver sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BalloonStatus {
    pub target_mib: u64,
    pub actual_bytes: u64,
    pub released_bytes: u64,
    pub stats: Vec<(u16, u64)>,
}

/// What a VM has and a container does not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmStatus {
    pub template: String,
    /// The template variant the clone is backed on (§6.6) — what a reference
    /// with no `#` resolved to, too. `None` for a base-only template, scratch,
    /// and a registry template not yet pulled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    pub arch: Option<String>,
    pub cpus: Option<u32>,
    /// Bytes.
    pub memory: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balloon: Option<BalloonStatus>,
    /// The vmlab-agent stamp of the agent running in the guest: what its last
    /// handshake since this start reported, which after an agent refresh or
    /// repair (§19.4) is not the stamp the template sealed. Before an agent
    /// has answered — and while the machine is stopped — the template's
    /// sealed stamp instead. `None` on vintage guests and pre-agent templates,
    /// which have no interactive terminal.
    ///
    /// One field, not two: the sealed stamp belongs to the template (its
    /// metadata carries it), and a machine running an agent other than that
    /// one is marked by `agent_diverged`.
    pub agent_version: Option<String>,
    /// The declared host GPU (§5.2) the last start picked for the VM's
    /// `gpu {}`; `None` with no `gpu {}`, before a start, or when no host
    /// GPU resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_gpu: Option<String>,
    /// Whether the supervisor holds that host GPU out of runtime suspend
    /// (ADR-0018): `on`, `off`, `lost` (the helper has exited) or `failed`
    /// (it never started). `None` with no render GPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepawake: Option<String>,
    /// The host GPU's own QEMU the last start ran in place of the stock
    /// emulator (§5.2); `None` for the stock one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qemu_binary: Option<String>,
    /// The variables vmlab set in that QEMU's own environment at the last
    /// start (§5.2): the derived `VK_*`/`VMLAB_*` loader filter and the host
    /// GPU's `qemu_env` laid over it — what `qemu.log`'s `vmlab: env:` line
    /// records, by name. Recorded at start, so a host config edited since
    /// does not change what a running VM reports. Empty with no `gpu {}` or
    /// before a start.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub qemu_env: BTreeMap<String, String>,
}

/// What a container has and a VM does not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerStatus {
    pub image: String,
    /// The digest actually running, pinned at first start.
    pub digest: Option<String>,
    /// Latest healthcheck verdict; `None` = no check declared, or no report yet.
    pub health: Option<bool>,
    /// The last exit status, once it has one.
    pub exit_code: Option<i32>,
}

/// The kind-specific half of a machine's status: a tagged union over machine
/// kind, and the reason there is no overflow map here.
///
/// The tag is `kind`, so a surface narrows on the same field it would use to
/// pick an icon. Capabilities — a display, a clipboard, an event log — are
/// probed and reported through `machine.capabilities`; they never add a variant
/// (**CONTEXT.md**).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MachineDetail {
    Vm(VmStatus),
    Container(ContainerStatus),
}

impl MachineDetail {
    pub fn kind(&self) -> MachineKind {
        match self {
            Self::Vm(_) => MachineKind::Vm,
            Self::Container(_) => MachineKind::Container,
        }
    }

    /// The registry artefact this machine runs: a VM's template, a container's
    /// image. The one thing both kinds have that lives in different fields, so
    /// a surface that wants to print it does not match on the kind to find it.
    pub fn artefact(&self) -> &str {
        match self {
            Self::Vm(vm) => &vm.template,
            Self::Container(c) => &c.image,
        }
    }

    /// The healthcheck verdict, for kinds that have one.
    fn health(&self) -> Option<bool> {
        match self {
            Self::Vm(_) => None,
            Self::Container(c) => c.health,
        }
    }

    /// The last exit status, for kinds that report one.
    fn exit_code(&self) -> Option<i32> {
        match self {
            Self::Vm(_) => None,
            Self::Container(c) => c.exit_code,
        }
    }
}

/// A machine's `@dev` declaration, resolved (PRD §19.1).
///
/// Widening the machine projection rather than standing up a second status
/// verb is the whole point of ADR-0004: `vmlab status`, the REST endpoint and
/// the console all learn which machine is the dev machine from the value they
/// already read, with no second code path to keep in step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevStatus {
    /// This is the lab's **default** dev machine — declared `default = true`,
    /// or the only machine carrying `@dev` (§19.1). At most one machine in a
    /// lab reports `true`; `vmlab validate` rejects a second.
    pub default: bool,
    /// Host directory the workspace syncs from, as declared — relative to the
    /// lab root (§19.6). `None` = this dev machine declares no workspace.
    pub workspace: Option<String>,
    /// Guest path the workspace lands at, resolved `@dev` > profile > floor.
    /// Always answered: a dev machine has a workspace path even where nothing
    /// declared one.
    pub workspace_guest: String,
    /// What this machine's workspace syncer last decided (§19.6). `None` where
    /// no syncer is running — the machine is down, or declares no workspace.
    pub sync: Option<WorkspaceSyncStatus>,
}

/// One machine's workspace syncer, as every surface reads it (PRD §19.6).
///
/// **The console displays the halt and offers no resolution.** That is not a
/// gap in the console: resolution is host-side *necessarily* — ADR-0013's
/// invariant leaves no guest→host control path — and it is a per-path judgement
/// about a developer's own working copy, made next to the two directories in
/// question. So the projection carries everything needed to *show* a halt and
/// nothing that acts on one; `vmlab dev sync resolve` is the only way to pick a
/// side, from a terminal in the lab directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSyncStatus {
    /// The one line that says what happened, naming the machine — two dev
    /// machines may share one host workspace, and one halting must not read
    /// as the other's.
    ///
    /// Present *is* halted: a separate `halted` flag beside it would be a
    /// second copy of the same fact, and two fields that can disagree about
    /// whether a workspace is stopped is worse than either answer.
    pub halt: Option<String>,
    /// Every halted path with the sentence that explains it, capped — see
    /// `total` for how many there really are.
    pub conflicts: Vec<WorkspaceConflictStatus>,
    /// How many paths the halt covers, whether or not they all fit above.
    pub conflicts_total: usize,
    /// SHA-256 over the full ordered halt, including paths omitted above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halt_digest: Option<String>,
    /// The routes out, in words. Carried so a surface never has to compose
    /// them and the console can *show* the remedy it does not offer.
    pub resolve: Option<String>,
    /// The last pass carried an unusual amount of work under one subtree. A
    /// warning: everything it counted was still carried.
    pub volume: Option<String>,
    /// Both directions are waiting on a stat-walk, and why — the overflow
    /// symptom, as a state rather than as a pause.
    pub rescan: Option<String>,
    /// Both directions are waiting on the bracket's re-seed after a snapshot
    /// restore (§19.6). Apart from `rescan` because the two are opposite
    /// answers to the same pause: a rescan means vmlab does not know what the
    /// guest did, a re-seed means it knows exactly, because it did it.
    pub reseed: Option<String>,
    /// The guest's watch did not answer a flush, so its unreported writes
    /// are unknown to the host and snapshot capture refuses.
    pub unanswered: Option<String>,
    /// How many watch discontinuities this syncer has answered with a walk.
    /// Repeated ones are the symptom a single lost event is not.
    pub rescans: u64,
    /// Paths neither direction touched, by name — special files, and anything
    /// the syncer's login could not open. Loud by design: a `.sock` in the
    /// tree must not stop a dev machine, and must not vanish quietly either.
    pub skipped: Vec<WorkspaceSkipStatus>,
    /// `.git`'s mutable set, waiting on a lock held on one side. Timing, not a
    /// conflict: nothing needs resolving and it clears itself.
    pub deferred: Vec<String>,
    /// Changes the last pass did not carry across, by name. What a snapshot
    /// capture refuses on (§19.6), and what answers "how far behind is my
    /// workspace" without the workspace having to be halted to say so.
    pub unsynced: Vec<String>,
    /// The last pass could not finish. Not a halt — nothing was agreed, so the
    /// next pass starts over.
    pub trouble: Option<String>,
    /// Passes completed, so a surface can tell "in step" from "has never
    /// managed one".
    pub passes: u64,
}

/// One halted path and why it is halted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceConflictStatus {
    pub path: String,
    pub reason: String,
}

/// One path neither direction touched, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSkipStatus {
    pub path: String,
    pub reason: String,
}

/// One machine's line in `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineStatus {
    pub name: String,
    /// The derived label — what a surface shows.
    pub label: MachineLabel,
    /// The raw power state behind `label`, for detail views and `--verbose`.
    pub state: PowerState,
    pub ready: bool,
    /// First live address, across all NICs.
    pub ip: Option<String>,
    pub nics: Vec<NicStatus>,
    /// Selectable identities, excluding passwords.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<LoginStatus>,
    /// Whether this machine's template or image is already local. False while a
    /// registry download is still pending — lab-level knowledge, filled in by
    /// the lab runtime rather than by the machine itself.
    pub cached: bool,
    /// The `@dev` declaration this machine carries, resolved (§19.1). `None`
    /// on an ordinary machine, which is most of them — zero dev machines is
    /// normal. Lab-level, like `cached`: whether this is *the* dev machine
    /// depends on what the other machines declare.
    pub dev: Option<DevStatus>,
    /// A vmlab verb deliberately changed this machine's guest content in
    /// place, so the template's sealed metadata no longer describes what is
    /// running (§19.4). Today only `vmlab machine repair-agent` sets it, and
    /// nothing sets it by itself.
    ///
    /// Lab-level, like `cached`: divergence is recorded in the lab's own
    /// state beside the machine's MACs and snapshot records, and is forgotten
    /// with the artefacts a `destroy` removes.
    pub agent_diverged: bool,
    /// The console recording this machine is in the middle of (§11.1), if
    /// any — path, start, elapsed, options. Lab-level, like `dev`: the lab
    /// daemon owns recordings, so `LabRuntime::status` fills it in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<crate::record::RecordingStatus>,
    /// The hypervisor the machine runs on (PRD §22): its own `hypervisor`,
    /// else the host config's default for its kind. A status from a daemon
    /// that predates the field reads as QEMU, which is all it could run.
    #[serde(default)]
    pub hypervisor: crate::config::hypervisor::HypervisorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hypervisor_fallback: Option<String>,
    #[serde(flatten)]
    pub detail: MachineDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginStatus {
    pub label: String,
    pub user: String,
    pub origin: crate::config::model::LoginOrigin,
    pub default: bool,
}

impl LoginStatus {
    pub fn from_logins(logins: &[crate::config::model::Login]) -> Vec<Self> {
        let default = crate::config::model::default_login(logins);
        logins
            .iter()
            .map(|login| Self {
                label: login.label.clone(),
                user: login.user.clone(),
                origin: login.origin,
                default: default.is_some_and(|d| std::ptr::eq(d, login)),
            })
            .collect()
    }
}

impl MachineStatus {
    pub fn kind(&self) -> MachineKind {
        self.detail.kind()
    }

    /// The VM-only fields, if this is a VM.
    pub fn vm(&self) -> Option<&VmStatus> {
        match &self.detail {
            MachineDetail::Vm(vm) => Some(vm),
            MachineDetail::Container(_) => None,
        }
    }

    /// The container-only fields, if this is a container.
    pub fn container(&self) -> Option<&ContainerStatus> {
        match &self.detail {
            MachineDetail::Container(c) => Some(c),
            MachineDetail::Vm(_) => None,
        }
    }
}

impl LabStatus {
    /// Every dev machine in the lab, in the order `machines` reports them.
    pub fn dev_machines(&self) -> impl Iterator<Item = (&MachineStatus, &DevStatus)> {
        self.machines
            .iter()
            .filter_map(|m| m.dev.as_ref().map(|dev| (m, dev)))
    }

    /// The lab's default dev machine (§19.1), or `None` — no dev machine, or
    /// several with none declared the default.
    pub fn default_dev(&self) -> Option<&MachineStatus> {
        self.dev_machines()
            .find(|(_, dev)| dev.default)
            .map(|m| m.0)
    }
}

// ---- network ----------------------------------------------------------------

/// A segment's switch counters.
///
/// `dropped` is the one worth surfacing: anything other than zero means the
/// fabric is shedding frames under load — the thing that makes guest transfers
/// mysteriously slow, and which the daemon has always measured but only the CLI
/// ever showed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentFrames {
    pub forwarded: u64,
    pub flooded: u64,
    pub dropped: u64,
    /// Forwarded in-kernel by the fast path (already counted in `forwarded`);
    /// 0 on a pure-userspace switch.
    pub offloaded: u64,
}

/// One virtual segment's line in `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentStatus {
    pub name: String,
    pub subnet: String,
    pub gateway: String,
    pub nat: bool,
    pub dhcp: bool,
    pub global: bool,
    /// The cross-host trunk target (`connect { host }`), when declared.
    pub connect: Option<String>,
    /// Live trunk state, keyed by segment name in the supervisor, so the accept
    /// side (which has no local `connect`) lights up too. `None` = not a global
    /// segment, or the supervisor is unreachable.
    pub peer_connected: Option<bool>,
    pub frames: SegmentFrames,
}

// ---- port forwards -----------------------------------------------------------

/// One host→guest port forward the lab daemon has installed (PRD §9.8,
/// §18): a segment `forward {}` or a container `port {}`, as bound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardStatus {
    pub machine: String,
    /// The segment whose NAT engine carries it.
    pub segment: String,
    /// The host address it listens on, when that is not every interface
    /// (`0.0.0.0`): a declared `bind`, or `127.0.0.1` under worktree
    /// isolation (PRD §9.8, §21.4). Absent from a daemon that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    /// The host port actually listening — the kernel's pick for an `auto` one.
    pub host_port: u16,
    /// The guest end, `ip:port` (the machine's lease when it was installed).
    pub guest: String,
    /// `tcp` | `udp` | `both` as declared (`both` listens on TCP).
    pub proto: String,
    /// vmlab picked `host_port`: the declaration left it out.
    pub auto: bool,
    /// The guest port, as declared. Absent from a daemon that predates the
    /// field; `guest` carries it too.
    #[serde(default)]
    pub guest_port: u16,
    /// The declared `host_port`, when the lab bound another one: a worktree
    /// lab's port slot shifted it, or it was taken (PRD §21.7). `None` when
    /// `host_port` is what the file declared, or the port is automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_port: Option<u16>,
    /// The client that has started the lab over a server (PRD §23.8). The
    /// forward opens there and not on this host. `host_port` is the port there,
    /// or 0 while the client has not chosen a free one yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<AtClient>,
    /// On WSL, when Windows programs do not reach the forward, or nobody knows yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<AtWindows>,
}

/// The port of a forward on WSL, as Windows programs see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtWindows {
    /// vmlab asks Windows who answers there.
    Asking,
    /// A program of Windows answers there, and not the machine.
    Taken,
}

/// A port forward at the client of a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtClient {
    /// The name that the server has for the client.
    pub name: String,
    pub state: ClientPortState,
    /// Why it is closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientPortState {
    Open,
    /// The client has not answered yet.
    Opening,
    /// It cannot open, for the reason beside it. The client tries again.
    Closed,
    /// The client is not connected.
    Away,
}

impl AtClient {
    /// Why nobody reaches the port, as the rest of a sentence. `None` when it is
    /// open.
    pub fn why_not(&self) -> Option<String> {
        let Self { name, reason, .. } = self;
        match self.state {
            ClientPortState::Open => None,
            ClientPortState::Opening => Some(format!("is not open on the client \"{name}\" yet")),
            ClientPortState::Closed => Some(format!(
                "is not open on the client \"{name}\": {}",
                reason.as_deref().unwrap_or("it gave no reason")
            )),
            ClientPortState::Away => Some(format!(
                "cannot be used now, because the client \"{name}\" is not connected"
            )),
        }
    }
}

/// Worktree isolation as the lab daemon decided it at start (PRD §21.4,
/// ADR-0019): the lab is the frozen main lab or a worktree lab built on it,
/// so NAT refuses host addresses, forwards bind `forward_bind`, and its
/// global segments join the names in `globals`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationStatus {
    /// `main` | `worktree`.
    pub role: String,
    /// The linked worktree's name; `None` for the main lab.
    pub worktree: Option<String>,
    /// The family's newest generation and the snapshot it was frozen at.
    pub generation: u32,
    pub snapshot: String,
    /// The address every port forward binds: `127.0.0.1`.
    pub forward_bind: String,
    /// Each global segment and the name it joins in the supervisor.
    pub globals: Vec<IsolatedGlobal>,
}

/// One global segment under worktree isolation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolatedGlobal {
    pub segment: String,
    /// `<segment>@<worktree>` in a worktree lab, `<segment>` in the main lab.
    pub joined: String,
}

// ---- downloads --------------------------------------------------------------

/// Which artefact a download is fetching.
///
/// Also the prefix of the events it emits (`template.pull.start`,
/// `container.pull.progress`), so the two cannot name the same download
/// differently — the console's hand-written copy of this had drifted to
/// `"template" | "image"` and would never have matched a container's pull.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullKind {
    /// A VM disk template from a registry.
    Template,
    /// A container image.
    Container,
}

impl PullKind {
    /// The name this kind goes by on the wire: the event prefix, and the JSON
    /// value `PullStatus::kind` serialises to.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Template => "template",
            Self::Container => "container",
        }
    }

    /// What a pull's events call the machine they are about: a template belongs
    /// to a `vm`, an image to a `container`.
    pub fn subject(&self) -> &'static str {
        match self {
            Self::Template => "vm",
            Self::Container => "container",
        }
    }
}

impl fmt::Display for PullKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A registry download running right now.
///
/// Reported in `status` as well as through events, so a surface that connects
/// mid-pull still shows progress rather than a machine that looks stuck.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullStatus {
    pub machine: String,
    pub kind: PullKind,
    pub reference: String,
    pub bytes_done: u64,
    /// 0 until the registry has told us how big the artefact is.
    pub bytes_total: u64,
    pub percent: u32,
}

// ---- the lab ----------------------------------------------------------------

/// Everything `status` reports about one lab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabStatus {
    pub lab: String,
    /// VMs and containers in one collection, in declaration order. A surface
    /// that groups by kind filters this on the `kind` tag rather than reading
    /// a second list the daemon would have to keep consistent with the first.
    pub machines: Vec<MachineStatus>,
    pub segments: Vec<SegmentStatus>,
    /// The lab has clones, container overlays or named volumes on disk — i.e.
    /// `destroy` has something to remove.
    pub provisioned: bool,
    pub pulls: Vec<PullStatus>,
    /// [`crate::config::digest`] of the lab file this daemon loaded when it
    /// started. A daemon outlives `down`, so this is how a verb that boots a
    /// machine tells a daemon still running an edited-away configuration
    /// from one running the file on disk. Empty from a daemon that predates
    /// the field, which never matches a digest and so reads as stale.
    #[serde(default)]
    pub config_digest: String,
    /// Host settings or profiles differ from startup or cannot be read.
    /// Keep the settings and any secret-derived digest off the wire.
    #[serde(default)]
    pub host_stale: bool,
    /// Every installed port forward, ordered by machine then declaration.
    /// Absent from a daemon that predates the field.
    #[serde(default)]
    pub forwards: Vec<ForwardStatus>,
    /// Worktree isolation (PRD §21.4), when the lab is in a frozen family.
    /// `None` outside one, and from a daemon that predates the field.
    #[serde(default)]
    pub isolation: Option<IsolationStatus>,
    /// The daemon planned which machines clone from the main checkout's
    /// freeze (§21.2) against a freeze that has since moved — frozen,
    /// refrozen or thawed — or before a machine lost its disk. A boot verb
    /// replaces it, as it does a daemon whose `config_digest` is stale.
    #[serde(default)]
    pub freeze_stale: bool,
    /// The pid of the daemon that answered. A restart names it, so that the
    /// supervisor replaces the daemon this status came from and no other
    /// (`lab.restart`). Zero from a daemon that predates the field.
    #[serde(default)]
    pub daemon_pid: u32,
    /// Machines not on the declaration `config_digest` names (PRD §7.1): a
    /// reload found each changed or removed while it could not be rebuilt,
    /// and says why. Every other machine runs the file as loaded. Empty from
    /// a daemon that predates the field.
    #[serde(default)]
    pub pending: Vec<PendingMachine>,
    /// What the daemon is doing now that ends wrong if the daemon is ended:
    /// a snapshot capture, a restore, a freeze or a thaw, an `up`, a script.
    /// One phrase each, to follow "is busy with". Most of it happens on
    /// stopped machines, where no machine state shows it, so a daemon is
    /// replaced only while this is empty. Empty from a daemon that predates
    /// the field.
    #[serde(default)]
    pub working: Vec<String>,
}

/// One machine a reload could not rebuild yet (PRD §7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMachine {
    pub machine: String,
    pub reason: PendingReason,
}

/// Why a machine is still on an older declaration than its lab's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingReason {
    /// Its block changed while it ran; it keeps running on the declaration
    /// it was started with until it next boots.
    Running,
    /// Its block changed while it ran, and it has stopped since: its next
    /// boot rebuilds it first.
    Stopped,
    /// A download for it was in flight; its next boot rebuilds it first.
    Downloading,
    /// It left the lab file while it ran; it is dropped once it stops.
    Removed,
}

impl PendingMachine {
    /// The line every surface says it in.
    pub fn line(&self) -> String {
        let m = &self.machine;
        match self.reason {
            PendingReason::Running => format!(
                "{m}: pending — still running the declaration it was started with; \
                 restart it (`vmlab vm restart {m}`, or a stop and a start) to pick up the change"
            ),
            PendingReason::Stopped => {
                format!("{m}: pending — its next boot rebuilds it from the new declaration")
            }
            PendingReason::Downloading => format!(
                "{m}: pending — a download for it is in flight; its next boot rebuilds it \
                 from the new declaration"
            ),
            PendingReason::Removed => format!(
                "{m}: pending — removed from vmlab.wcl while running; dropped once it stops"
            ),
        }
    }
}

/// What one machine's reload did (PRD §7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "change")]
pub enum MachineReload {
    /// Rebuilt in place from the new declaration; disks, state and MACs kept.
    Rebuilt { machine: String },
    /// Declared afresh and built.
    Added { machine: String },
    /// Removed from the file while stopped; its disks stay.
    Dropped { machine: String },
    /// Not rebuilt yet, and why.
    Pending(PendingMachine),
}

impl MachineReload {
    pub fn machine(&self) -> &str {
        match self {
            Self::Rebuilt { machine } | Self::Added { machine } | Self::Dropped { machine } => {
                machine
            }
            Self::Pending(p) => &p.machine,
        }
    }

    /// The line the boot verbs print for it.
    pub fn line(&self) -> String {
        match self {
            Self::Rebuilt { machine } => format!("{machine}: rebuilt from the new declaration"),
            Self::Added { machine } => format!("{machine}: added to the lab"),
            Self::Dropped { machine } => {
                format!("{machine}: dropped from the lab (its disks stay until `vmlab destroy`)")
            }
            Self::Pending(p) => p.line(),
        }
    }
}

/// The reply to `lab.reload` (PRD §7.1): one entry per machine rebuilt,
/// added, dropped or left pending, in name order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadReport {
    pub machines: Vec<MachineReload>,
    /// The `on {}` handlers changed and were swapped.
    #[serde(default)]
    pub handlers: bool,
    /// What reinstalling the forwards of the running machines said.
    #[serde(default)]
    pub forwards: Vec<String>,
}

impl LabStatus {
    /// Whether nothing in this lab is running — the question a daemon restart
    /// guard asks, since the daemon cannot re-adopt a live QEMU process across
    /// a restart.
    ///
    /// Every non-stopped state blocks, not just `Running`: a machine mid-boot
    /// has a process the restart would orphan just the same.
    pub fn all_stopped(&self) -> bool {
        self.machines.iter().all(|m| m.state == PowerState::Stopped)
    }
}

/// Projection values to assert against, for every test in this crate that
/// renders or reads a status — the point of the projection being a value is
/// that a surface can be exercised without a lab (ADR-0004).
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub(crate) fn vm() -> MachineDetail {
        MachineDetail::Vm(VmStatus {
            variant: None,
            template: "x86_64/win11".into(),
            arch: Some("x86_64".into()),
            cpus: Some(4),
            memory: Some(8 << 30),
            balloon: None,
            agent_version: Some("0.1.0".into()),
            host_gpu: None,
            keepawake: None,
            qemu_binary: None,
            qemu_env: BTreeMap::new(),
        })
    }

    pub(crate) fn container(health: Option<bool>, exit_code: Option<i32>) -> MachineDetail {
        MachineDetail::Container(ContainerStatus {
            image: "docker.io/library/nginx:latest".into(),
            digest: Some("sha256:abc".into()),
            health,
            exit_code,
        })
    }

    /// One machine, with the label its inputs derive to. `ip` is `None`; a test
    /// that needs an address sets it with struct-update syntax.
    pub(crate) fn machine(
        name: &str,
        state: PowerState,
        ready: bool,
        detail: MachineDetail,
    ) -> MachineStatus {
        MachineStatus {
            name: name.into(),
            label: MachineLabel::derive(state, ready, &detail),
            state,
            ready,
            ip: None,
            nics: Vec::new(),
            logins: Vec::new(),
            cached: true,
            dev: None,
            agent_diverged: false,
            recording: None,
            hypervisor: Default::default(),
            hypervisor_fallback: None,
            detail,
        }
    }

    /// The same machine, designated a dev machine (§19.1) — `default` says
    /// whether it is *the* one.
    pub(crate) fn dev(machine: MachineStatus, default: bool) -> MachineStatus {
        MachineStatus {
            dev: Some(DevStatus {
                default,
                workspace: Some("./src".into()),
                workspace_guest: "C:\\src".into(),
                sync: None,
            }),
            ..machine
        }
    }

    /// The same dev machine, with its workspace halted on `paths` (§19.6).
    pub(crate) fn halted(machine: MachineStatus, paths: &[&str]) -> MachineStatus {
        let dev = machine
            .dev
            .clone()
            .expect("a workspace needs a dev machine");
        MachineStatus {
            dev: Some(DevStatus {
                sync: Some(WorkspaceSyncStatus {
                    halt: Some(format!(
                        "the workspace on \"{}\" has stopped, both directions, on {} conflicting \
                         paths",
                        machine.name,
                        paths.len(),
                    )),
                    conflicts: paths
                        .iter()
                        .map(|path| WorkspaceConflictStatus {
                            path: (*path).to_string(),
                            reason: "both sides changed it since they last agreed".into(),
                        })
                        .collect(),
                    conflicts_total: paths.len(),
                    halt_digest: None,
                    resolve: Some("`vmlab dev sync resolve <path> --host` or `--guest`".into()),
                    volume: None,
                    rescan: None,
                    reseed: None,
                    unanswered: None,
                    rescans: 0,
                    skipped: Vec::new(),
                    deferred: Vec::new(),
                    unsynced: Vec::new(),
                    trouble: None,
                    passes: 4,
                }),
                ..dev
            }),
            ..machine
        }
    }

    /// A lab of `machines`, with no segments and no downloads running.
    pub(crate) fn lab(machines: Vec<MachineStatus>) -> LabStatus {
        LabStatus {
            lab: "demo".into(),
            machines,
            segments: Vec::new(),
            provisioned: true,
            pulls: Vec::new(),
            config_digest: String::new(),
            host_stale: false,
            forwards: Vec::new(),
            isolation: None,
            freeze_stale: false,
            daemon_pid: 0,
            working: Vec::new(),
            pending: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    fn label(state: PowerState, ready: bool, detail: &MachineDetail) -> String {
        MachineLabel::derive(state, ready, detail).text
    }

    /// A VM that is up but whose agent has not answered is booting, not
    /// running: the power state alone cannot tell those apart, and "running"
    /// for a guest still on its login screen is the report users query.
    #[test]
    fn a_running_but_not_ready_vm_is_booting() {
        assert_eq!(label(PowerState::Running, false, &vm()), "booting");
        assert_eq!(label(PowerState::Running, true, &vm()), "running");
    }

    /// A container that is up but not ready is *starting*, not booting — there
    /// is no guest OS coming up, only an entrypoint that has not signalled.
    #[test]
    fn a_running_but_not_ready_container_is_starting() {
        let c = container(None, None);
        assert_eq!(label(PowerState::Running, false, &c), "starting");
        assert_eq!(label(PowerState::Running, true, &c), "running");
    }

    /// A failing healthcheck is the whole point of declaring one, so it beats
    /// the plain "running" a ready container would otherwise get.
    #[test]
    fn a_container_failing_its_healthcheck_is_unhealthy() {
        let sick = container(Some(false), None);
        assert_eq!(label(PowerState::Running, true, &sick), "unhealthy");
        assert_eq!(
            MachineLabel::derive(PowerState::Running, true, &sick).severity,
            Severity::Danger
        );
        // A check that has not reported yet is not a failing one.
        assert_eq!(
            label(PowerState::Running, true, &container(None, None)),
            "running"
        );
    }

    /// Before the healthcheck can mean anything the entrypoint has to finish
    /// starting, so the not-ready wording wins while both are true.
    #[test]
    fn a_starting_container_is_not_called_unhealthy() {
        assert_eq!(
            label(PowerState::Running, false, &container(Some(false), None)),
            "starting"
        );
    }

    /// A crashed container has to say so and carry the code: "stopped" reads
    /// as deliberate, which is exactly the wrong impression.
    #[test]
    fn a_non_zero_exit_is_reported_with_its_code() {
        assert_eq!(
            label(PowerState::Stopped, false, &container(None, Some(1))),
            "exited (1)"
        );
        // Exit 0 is an ordinary stop, and so is a machine that never ran.
        assert_eq!(
            label(PowerState::Stopped, false, &container(None, Some(0))),
            "stopped"
        );
        assert_eq!(
            label(PowerState::Stopped, false, &container(None, None)),
            "stopped"
        );
        assert_eq!(label(PowerState::Stopped, false, &vm()), "stopped");
    }

    /// Mid-start is `starting` for both kinds — the machine exists but nothing
    /// inside it has been asked to do anything yet.
    #[test]
    fn a_machine_mid_start_is_starting() {
        assert_eq!(label(PowerState::Starting, false, &vm()), "starting");
        assert_eq!(
            label(PowerState::Starting, false, &container(None, None)),
            "starting"
        );
    }

    /// A machine on the stop ladder still has a live process; calling that
    /// "stopped" would tell a user it is down while it is not.
    #[test]
    fn a_machine_mid_stop_says_so() {
        assert_eq!(label(PowerState::Stopping, false, &vm()), "stopping");
        assert_eq!(
            MachineLabel::derive(PowerState::Stopping, false, &vm()).severity,
            Severity::Warning
        );
    }

    /// A sleeping guest is neither stopped nor running: QEMU is alive and
    /// nothing in the guest answers. Reading it as either is the bug this
    /// state exists for — a sleeping Windows guest read as a hung build — so
    /// it wins over a readiness flag that was set before the guest slept.
    #[test]
    fn a_sleeping_guest_is_suspended() {
        assert_eq!(label(PowerState::Suspended, true, &vm()), "suspended");
        assert_eq!(label(PowerState::Suspended, false, &vm()), "suspended");
        let l = MachineLabel::derive(PowerState::Suspended, true, &vm());
        assert_eq!(l.state, LabelState::Suspended);
        assert_eq!(l.severity, Severity::Warning);
        // On the wire the raw state and the label both say so.
        assert_eq!(
            serde_json::to_value(PowerState::Suspended).unwrap(),
            serde_json::json!("suspended")
        );
        assert_eq!(serde_json::to_value(&l).unwrap()["state"], "suspended");
    }

    /// The rendered text and the badge tone travel with the state, so a surface
    /// never has to rebuild either.
    #[test]
    fn the_label_carries_its_own_rendering() {
        let running = MachineLabel::from(LabelState::Running);
        assert_eq!(running.text, "running");
        assert_eq!(running.severity, Severity::Success);
        let stopped = MachineLabel::from(LabelState::Stopped);
        assert_eq!(stopped.severity, Severity::Neutral);
    }

    /// Kind-specific fields are reachable only through the matching variant —
    /// the property the overflow map could not give us.
    #[test]
    fn a_machines_fields_belong_to_its_kind() {
        let machine = machine("web", PowerState::Running, true, vm());
        assert!(machine.container().is_none());
        assert_eq!(machine.vm().unwrap().cpus, Some(4));
        assert_eq!(machine.kind(), MachineKind::Vm);
    }

    /// Both kinds report the artefact they run, in one call — so a surface
    /// printing that column does not match on the kind to find the field.
    #[test]
    fn both_kinds_report_the_artefact_they_run() {
        assert_eq!(vm().artefact(), "x86_64/win11");
        assert_eq!(
            container(None, None).artefact(),
            "docker.io/library/nginx:latest"
        );
    }

    /// Every non-stopped state is evidence a reload would orphan a process.
    #[test]
    fn a_lab_is_only_all_stopped_when_every_machine_is() {
        assert!(lab(Vec::new()).all_stopped());
        assert!(lab(vec![machine("dc01", PowerState::Stopped, false, vm())]).all_stopped());
        for state in [
            PowerState::Running,
            PowerState::Starting,
            PowerState::Stopping,
        ] {
            let status = lab(vec![
                machine("dc01", PowerState::Stopped, false, vm()),
                machine("web", state, false, container(None, None)),
            ]);
            assert!(!status.all_stopped(), "state {state:?}");
        }
    }

    /// Which machine is the dev machine is answered by the projection every
    /// surface already reads (§19.1), so nothing re-derives it from a lab
    /// file — and a machine carrying no `@dev` simply says nothing.
    #[test]
    fn the_projection_names_the_dev_machine() {
        let status = lab(vec![
            machine("dc01", PowerState::Running, true, vm()),
            dev(machine("dev01", PowerState::Running, true, vm()), true),
            dev(
                machine(
                    "buildbox",
                    PowerState::Stopped,
                    false,
                    container(None, None),
                ),
                false,
            ),
        ]);
        assert_eq!(
            status
                .dev_machines()
                .map(|(m, _)| m.name.as_str())
                .collect::<Vec<_>>(),
            ["dev01", "buildbox"]
        );
        assert_eq!(
            status
                .dev_machines()
                .find(|(_, d)| d.default)
                .map(|(m, _)| m.name.as_str()),
            Some("dev01")
        );
        assert_eq!(
            status.machines[1].dev.as_ref().unwrap().workspace_guest,
            "C:\\src"
        );
        assert!(status.machines[0].dev.is_none());

        // No dev machine at all is the ordinary case, and answers cleanly.
        let plain = lab(vec![machine("dc01", PowerState::Running, true, vm())]);
        assert_eq!(plain.dev_machines().count(), 0);
    }

    /// Divergence is reported wherever machine state is (§19.4), and defaults
    /// to the ordinary answer: nothing has changed this machine in place.
    #[test]
    fn the_projection_reports_a_diverged_machine() {
        let mut diverged = machine("dev01", PowerState::Running, true, vm());
        assert!(!diverged.agent_diverged, "nothing diverges by itself");
        diverged.agent_diverged = true;
        let status = lab(vec![diverged]);
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["machines"][0]["agent_diverged"], true);
        let back: LabStatus = serde_json::from_value(json).unwrap();
        assert!(back.machines[0].agent_diverged);
    }

    /// A VM carries the variables its start set in QEMU's environment (§5.2)
    /// as one object by name, so a script reads a key straight out of
    /// `status --json`; a VM that set none carries no key at all rather than
    /// an empty object on every row, and reads back as none.
    #[test]
    fn the_projection_carries_the_qemu_environment_a_vm_started_with() {
        let MachineDetail::Vm(mut detail) = vm() else {
            unreachable!()
        };
        detail.qemu_env = BTreeMap::from([
            (
                "VK_LOADER_DRIVERS_SELECT".to_string(),
                "*nvidia*".to_string(),
            ),
            ("RENDER_SERVER_EXEC_PATH".to_string(), "/x".to_string()),
        ]);
        let status = lab(vec![
            machine("gl01", PowerState::Running, true, MachineDetail::Vm(detail)),
            machine("dc01", PowerState::Running, true, vm()),
        ]);
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["machines"][0]["qemu_env"]["RENDER_SERVER_EXEC_PATH"],
            "/x"
        );
        assert_eq!(
            json["machines"][0]["qemu_env"]["VK_LOADER_DRIVERS_SELECT"],
            "*nvidia*"
        );
        assert!(json["machines"][1].get("qemu_env").is_none());
        let back: LabStatus = serde_json::from_value(json).unwrap();
        assert_eq!(back, status);
    }

    /// The wire shape: kind-specific fields sit alongside the common ones under
    /// a `kind` tag, and the whole thing survives the round trip a surface makes
    /// when it reads the daemon's reply.
    #[test]
    fn the_projection_round_trips_through_json() {
        let status = lab(vec![
            machine("dc01", PowerState::Running, false, vm()),
            machine("web", PowerState::Stopped, false, container(None, Some(3))),
        ]);
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["machines"][0]["kind"], "vm");
        assert_eq!(json["machines"][0]["template"], "x86_64/win11");
        assert_eq!(json["machines"][0]["label"]["state"], "booting");
        assert_eq!(json["machines"][1]["label"]["text"], "exited (3)");
        assert_eq!(json["machines"][1]["label"]["code"], 3);
        assert!(json["machines"][1].get("template").is_none());

        let back: LabStatus = serde_json::from_value(json).unwrap();
        assert_eq!(back, status);
    }

    #[test]
    fn hypervisor_status_is_additive_and_serializes_both_hypervisors() {
        use crate::config::hypervisor::HypervisorKind;
        let mut native = machine("native", PowerState::Running, true, vm());
        native.hypervisor = HypervisorKind::Vmlab;
        let status = lab(vec![
            machine("qemu", PowerState::Running, true, vm()),
            native,
        ]);
        let mut json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["machines"][0]["hypervisor"], "qemu");
        assert_eq!(json["machines"][1]["hypervisor"], "vmlab");
        assert_eq!(
            serde_json::from_value::<LabStatus>(json.clone()).unwrap(),
            status
        );
        json["machines"][0]
            .as_object_mut()
            .unwrap()
            .remove("hypervisor");
        assert_eq!(
            serde_json::from_value::<LabStatus>(json).unwrap().machines[0].hypervisor,
            HypervisorKind::Qemu
        );
    }
}
