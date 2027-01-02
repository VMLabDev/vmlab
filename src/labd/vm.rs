//! Per-VM runtime: disk preparation, QEMU spawn, the §7.2 stop ladder,
//! readiness, and §7.3 snapshots.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use tokio::sync::{Mutex, RwLock};

use crate::config::hypervisor::{HypervisorKind, SelectionSource};
use crate::config::model::{self, MacAddr};
use crate::net::fastpath::NicAttachment;
use crate::qemu::{self, VmPaths};
use crate::smb::VirtiofsMount;
use crate::sync::LockRecover;

use super::hypervisor::{Control, Frames, Hypervisor, Input, Process};
use super::machine::Machine;

/// How long a VM gets to become ready: it may be running a template first-boot
/// provision through a Windows specialize/OOBE pass and a settle reboot.
pub const VM_READY_TIMEOUT: Duration = Duration::from_secs(600);

/// How long a stop waits for the power state to reach `Stopped` after QEMU has
/// already exited. Nothing is being asked of the guest here — the wait is on
/// vmlab's own exit monitor, which tears the machine's shares, network and
/// smbd down before it publishes the state. Ten seconds was enough on an idle
/// host and not on a busy one, where a template build would seal its image and
/// then fail on `still Stopping after 10s`.
const STOP_SETTLE: Duration = Duration::from_secs(120);

/// How long a wake waits for the guest to report itself running again after
/// `system_wakeup`. QEMU resumes the vCPUs at once; what takes the time is
/// the event arriving, so this is generous rather than tight.
const WAKE_SETTLE: Duration = Duration::from_secs(10);
/// How long a USB detach waits for QEMU's `DEVICE_DELETED`. A USB unplug
/// completes as it is asked for, so this only bounds a wedged emulator.
const USB_DETACH_WAIT: Duration = Duration::from_secs(10);
/// How long the kill rung of a stop gives the hypervisor to hand back every
/// host USB device it holds, all of them together. A hypervisor that is being
/// killed may be wedged, and a stop must end, so this is short.
const USB_KILL_DETACH_WAIT: Duration = Duration::from_secs(5);

/// What to tell a user whose guest has no answering vmlab-agent. A failed
/// handshake alone cannot say why, so the advice leans on what is known:
/// whether the agent has answered since this start, and whether the template
/// recorded baking one in. A guest that is still booting is the common case
/// (`vmlab up` returns before readiness) and must not read as a broken
/// template.
fn no_agent_hint(answered_before: bool, baked: Option<&str>) -> String {
    match (answered_before, baked) {
        (true, _) => "the guest's vmlab-agent answered earlier but does not now — the guest may \
             be rebooting or shutting down; retry once it is back"
            .to_string(),
        (false, Some(version)) => format!(
            "the guest's vmlab-agent ({version}) has not answered yet — the guest is likely \
             still booting; retry once `vmlab status` shows it ready"
        ),
        (false, None) => {
            "the guest's vmlab-agent has not answered, and its template records no agent; \
             use an agent-enabled template for agent commands"
                .to_string()
        }
    }
}

/// A machine's power state. Declared with the status projection, which is what
/// puts it on the wire (ADR-0004), and re-exported here because this is where
/// the daemon's callers reach for it.
pub use crate::status::PowerState;

/// Who woke a sleeping guest — carried on `vm.woken`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeCause {
    /// The VM declares `prevent_sleep`, so the lab daemon woke it the moment
    /// it suspended.
    PreventSleep,
    /// `vmlab vm start` on the suspended machine.
    Start,
    /// A stop: the ladder's agent and ACPI rungs need a guest that runs.
    Stop,
    /// A snapshot restore, which loads into a running machine.
    Restore,
    /// Nothing vmlab asked for: the guest's own wake source (an RTC alarm,
    /// a keypress in a viewer), or a reset.
    Guest,
}

impl WakeCause {
    /// The sentence `vm.woken` carries, so the event log reads without a
    /// lookup table.
    fn message(self) -> &'static str {
        match self {
            Self::PreventSleep => "the guest tried to sleep and was woken (prevent_sleep)",
            Self::Start => "woken by a start",
            Self::Stop => "woken so it could be stopped",
            Self::Restore => "woken for a snapshot restore",
            Self::Guest => "the guest woke up",
        }
    }
}

/// A sleep transition, as [`VmInstance::boot`]'s `on_sleep` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepChange {
    /// The guest suspended to RAM; `prevent_sleep` says whether a wake is
    /// already on its way.
    Suspended { prevent_sleep: bool },
    /// The guest runs again.
    Woken(WakeCause),
}

/// The event log's rendering of a VM's sleep transitions: `vm.suspended` as
/// the guest sleeps, `vm.woken` with who woke it. One function, so a start
/// and a restore cannot word the same transition differently.
pub(super) fn sleep_events(
    events: std::sync::Arc<super::events::EventLog>,
    vm: String,
) -> impl Fn(SleepChange) + Send + Sync + 'static {
    move |change| match change {
        SleepChange::Suspended { prevent_sleep } => {
            events.emit(
                "vm.suspended",
                serde_json::json!({"vm": vm, "prevent_sleep": prevent_sleep}),
            );
        }
        SleepChange::Woken(cause) => {
            if cause == WakeCause::PreventSleep {
                tracing::info!("{vm}: {}", cause.message());
            }
            events.emit(
                "vm.woken",
                serde_json::json!({"vm": vm, "cause": cause, "message": cause.message()}),
            );
        }
    }
}

/// Why a VM left the Running state — carried on `vm.stopped` (PRD §8.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Requested,
    GuestInitiated,
    Crashed,
}

/// Whether a start lets the guest run once the hypervisor is up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Startup {
    /// Release the CPUs: the guest boots from the disks as they are.
    Run,
    /// Leave the CPUs paused for an online restore to load into (snapshots
    /// N4, snapshots-2 N17). No guest instruction runs from the present
    /// disks: the load decides what the guest runs, and a load that fails
    /// stops the machine again.
    Quiescent,
}

/// The callbacks a boot runs with, shared by the tasks the boot spawns.
#[derive(Clone)]
struct BootHooks {
    on_exit: Arc<dyn Fn(StopReason, String) + Send + Sync>,
    on_ready: Arc<dyn Fn() + Send + Sync>,
    on_sleep: Arc<dyn Fn(SleepChange) + Send + Sync>,
}

pub struct VmDirs {
    /// `.vmlab/vms/<vm>` — disks, OVMF VARS, TPM state.
    pub local: PathBuf,
    /// `$XDG_RUNTIME_DIR/vmlab/labs/<lab>/vms/<vm>` — sockets.
    pub run: PathBuf,
    /// `~/.local/state/vmlab/labs/<lab>/vms/<vm>` — logs.
    pub logs: PathBuf,
}

impl VmDirs {
    pub fn new(lab: &str, vm: &str, lab_local: &Path) -> Self {
        Self {
            local: lab_local.join("vms").join(vm),
            run: crate::paths::machine_runtime_dir(lab, crate::paths::MachineKind::Vm, vm),
            logs: crate::paths::state_dir()
                .join("labs")
                .join(lab)
                .join("vms")
                .join(vm),
        }
    }

    pub fn qmp_sock(&self) -> PathBuf {
        self.run.join("qmp.sock")
    }
    /// The socket the VM's hypervisor is controlled on: QMP for QEMU,
    /// vmlab-hv's own protocol beside it (§22). vmlab-hv binds
    /// `display.sock` and `vnc.sock` in the same directory.
    pub fn control_sock(&self, hypervisor: HypervisorKind) -> PathBuf {
        match hypervisor {
            HypervisorKind::Qemu => self.qmp_sock(),
            HypervisorKind::Vmlab => self.run.join("control.sock"),
        }
    }
    /// Where the hypervisor's own stdout/stderr goes.
    pub fn hypervisor_log(&self, hypervisor: HypervisorKind) -> PathBuf {
        self.logs.join(match hypervisor {
            HypervisorKind::Qemu => "qemu.log",
            HypervisorKind::Vmlab => "vmlab-hv.log",
        })
    }
    /// vmlab-hv's native frame socket (§22, phase 2b) — what screenshots,
    /// scripted input and the recorder use on a vmlab-hv VM.
    pub fn display_sock(&self) -> PathBuf {
        self.run.join("display.sock")
    }
    /// vmlab-agent channel (`vmlab.agent.0`): terminals/exec/files/metrics.
    pub fn agent_sock(&self) -> PathBuf {
        self.run.join("agent.sock")
    }
    /// Host-side unix socket re-exposing one agent terminal session as a raw
    /// byte pipe (what `vmlab shell` and the web terminal attach to).
    pub fn term_session_sock(&self, id: u32) -> PathBuf {
        self.run.join(format!("term-{id}.sock"))
    }
    pub fn vnc_sock(&self) -> PathBuf {
        self.run.join("vnc.sock")
    }
    pub fn tpm_sock(&self) -> PathBuf {
        self.run.join("tpm.sock")
    }
    pub fn nic_sock(&self, i: usize) -> PathBuf {
        self.run.join(format!("nic{i}.sock"))
    }
    /// vhost-user socket of the i-th share's virtiofsd (§7.5).
    pub fn vfs_sock(&self, i: usize) -> PathBuf {
        self.run.join(format!("vfs{i}.sock"))
    }
    pub fn primary_disk(&self) -> PathBuf {
        self.local.join("disk0.qcow2")
    }
    /// The template declaration the primary disk was cloned from (see
    /// [`clone_source`]). Kept beside the clone, so it goes wherever the
    /// clone goes — a `destroy`, or a hand deleting the directory.
    pub fn clone_source(&self) -> PathBuf {
        self.local.join("clone-source")
    }
    /// Sentinel marking that the template's first-boot provision has completed
    /// for this clone. Written once first-boot succeeds; gates run-once so a
    /// second boot never waits on a marker that is not re-written (PRD §6.1).
    pub fn firstboot_sentinel(&self) -> PathBuf {
        self.local.join("firstboot.done")
    }
    pub fn extra_disk(&self, name: &str) -> PathBuf {
        self.local.join(format!("disk-{name}.qcow2"))
    }
    pub fn ovmf_vars(&self) -> PathBuf {
        self.local.join("OVMF_VARS.fd")
    }
    /// Whether the variable store's last start had secure boot
    /// ([`super::vars_boot`]).
    pub fn ovmf_vars_boot(&self) -> PathBuf {
        self.local.join(super::vars_boot::FILE)
    }
    pub fn tpm_state(&self) -> PathBuf {
        self.local.join("tpm-state")
    }
    /// The key bags' state of a macOS 27 on the Apple M1 machine
    /// ([`crate::freeze::plan::SEP_STATE`]).
    pub fn sep_state(&self) -> PathBuf {
        self.local.join(crate::freeze::plan::SEP_STATE)
    }
    /// What its SEP gives for the state of a session
    /// ([`crate::freeze::plan::SEP_SESSION`]).
    pub fn sep_session(&self) -> PathBuf {
        self.local.join(crate::freeze::plan::SEP_SESSION)
    }
    /// What each offline snapshot holds beside the disks (§7.3): one
    /// directory per snapshot.
    pub fn snapshot_state(&self) -> PathBuf {
        self.local.join("snapshot-state")
    }
    fn firmware_state(&self) -> super::snapshot_state::FirmwareState {
        super::snapshot_state::FirmwareState::new(
            self.snapshot_state(),
            self.ovmf_vars(),
            self.ovmf_vars_boot(),
            self.tpm_state(),
            self.sep_state(),
            self.sep_session(),
        )
    }
    /// The TSC frequency a `tsc = "host"` VM was pinned at, at its first KVM
    /// start (§5.2) — kept beside its disk, because an online snapshot only
    /// loads into a VM started at the frequency it was taken at
    /// ([`qemu::tsc`]).
    pub fn tsc_pin(&self) -> PathBuf {
        self.local.join("tsc-hz")
    }
}

/// The template-derived half of a VM: hardware resolution, backing disk, and
/// first-boot payload. Held behind a lock on [`VmInstance`] so a deferred
/// registry pull can bind the real parts after the daemon is already up —
/// `build()` installs a meta-less placeholder when the template isn't cached
/// yet, and `LabRuntime::ensure_pulled` swaps in the resolved parts.
#[derive(Clone)]
pub struct TemplateParts {
    pub resolved: qemu::ResolvedVm,
    /// Backing template disk in the store (None for scratch / not yet pulled).
    pub backing: Option<PathBuf>,
    /// Primary disk virtual size (scratch: from config; clone: template's).
    pub disk_size: Option<u64>,
    /// Embedded first-boot provision and its host-surface contract. `None` for
    /// scratch / templates without one. Run on first instantiation before the
    /// VM is reported ready (PRD §6.1).
    pub first_boot: Option<crate::scripting::EmbeddedWscript>,
    /// vmlab-agent stamp the template build baked in (`None` = the template
    /// predates agent support — no terminal, exec, copy or readiness).
    pub agent_version: Option<String>,
    pub logins: Vec<model::Login>,
    /// The template variant the backing disk is (§6.6); `None` for the base
    /// of a base-only template, scratch, or a pull not yet bound.
    pub variant: Option<String>,
    /// The pre-enrolled UEFI VARS file the template carries beside its disk
    /// (§5.2) — what [`qemu::resolve::KeyStore::Template`] starts a clone's
    /// variable store from. `None` when the template carries none.
    pub template_vars: Option<PathBuf>,
    /// The m1n1 Mach-O a `board = "j274"` template carries beside its disk
    /// (card #1676): what a clone that names no `m1n1` of its own boots.
    pub template_m1n1: Option<PathBuf>,
    /// The macOS boot set a `macos-m1` template carries beside its disk
    /// (phase macos-m1, A2): what its clone boots, with no m1n1.
    pub template_macos: Option<crate::template::macos::BootSet>,
    /// The converted boot logo a template carries beside its disk (card
    /// #2887): what a clone that names no `boot_logo` of its own shows.
    pub template_boot_logo: Option<PathBuf>,
}

/// Whether an agent connect waits on a replacement of the agent in progress
/// (every caller) or is the replacement's own (§19.4).
#[derive(Debug, Clone, Copy)]
enum AgentGate {
    Wait,
    Bypass,
}

/// What a VM has in drive A. vmlab-hv opens it writable and takes no lock
/// on it, so which file that is matters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Floppy {
    /// The lab file's own image (`floppy =`), attached as it is.
    Image(PathBuf),
    /// An image built from a `media {}` folder: an entry of the media cache,
    /// which every machine with that folder shares. The machine attaches its
    /// own copy of it, never the entry.
    Built(PathBuf),
}

/// See [`VmInstance::unexplained_resets`].
#[derive(Default)]
struct ResetTally {
    /// Of the runs before this one.
    past: u64,
    run: Option<tokio::sync::watch::Receiver<u64>>,
    explained: u64,
}

impl ResetTally {
    fn new_run(&mut self, resets: Option<tokio::sync::watch::Receiver<u64>>) {
        self.past += self.run.take().map_or(0, |run| *run.borrow());
        self.run = resets;
    }

    fn unexplained(&self) -> u64 {
        let run = self.run.as_ref().map_or(0, |run| *run.borrow());
        self.past + run - self.explained
    }

    fn explain_one(&mut self) {
        self.explained += u64::from(self.unexplained() > 0);
    }
}

pub struct VmInstance {
    pub lab: String,
    /// The folder of the lab file, for the record of the templates that the
    /// disks need. `None` records nothing.
    lab_root: Option<PathBuf>,
    pub cfg: model::Vm,
    pub dirs: VmDirs,
    pub macs: Vec<MacAddr>,
    /// Effective MTU of each NIC's segment, in declaration order. Drives
    /// `host_mtu=` on virtio NICs so the guest matches a jumbo segment.
    pub nic_mtus: Vec<u16>,
    /// Direct CD-ROM attachments precede any ISO built from a folder.
    cdroms: Vec<PathBuf>,
    floppy: Option<Floppy>,
    media_cache_dir: PathBuf,
    /// Absolute host dir per `cfg.shares` entry (relative paths resolved
    /// against the lab root by the lab builder).
    pub share_hosts: Vec<PathBuf>,
    /// See [`TemplateParts`] — std lock (never held across await).
    template: std::sync::RwLock<Arc<TemplateParts>>,
    /// See [`Self::sync_disk_by_the_build`].
    synced_by_build: std::sync::atomic::AtomicBool,
    /// See [`Self::unexplained_resets`].
    resets: std::sync::Mutex<ResetTally>,

    /// Per-NIC segment attachments for the current run, set by `start_vm`
    /// before [`Self::start`]. Cleared in teardown — tap attachments are
    /// RAII, so clearing detaches them.
    nic_attachments: Mutex<Vec<NicAttachment>>,
    state: RwLock<PowerState>,
    /// Keeps WSL running from the start of this machine to its end.
    wsl: std::sync::Mutex<Option<crate::wsl::hold::Lease>>,
    snapshot_gate: Arc<Mutex<()>>,
    /// The guest agent answers `guest-ping`. Set by the readiness poller.
    agent_up: RwLock<bool>,
    /// The VM is fully provisioned and usable: agent up AND the first-boot
    /// provision (if any) has completed. Gates dependents and provisions.
    ready: RwLock<bool>,
    stop_requested: RwLock<bool>,
    /// Who asked for the wake in flight, read by the sleep watch when the
    /// guest reports itself running again. `None` there means the guest woke
    /// by itself. Std lock: never held across an await.
    wake_cause: std::sync::Mutex<Option<WakeCause>>,
    /// The declared host GPU the last start picked (§5.2), for status.
    host_gpu: std::sync::Mutex<Option<String>>,
    /// Whether the supervisor holds that GPU awake (ADR-0018), as the last
    /// start left it; `None` with no render GPU.
    keepawake: std::sync::Mutex<Option<KeepAwake>>,
    /// That host GPU's `qemu_binary`, when the last start ran one (§5.2).
    qemu_binary: std::sync::Mutex<Option<PathBuf>>,
    /// The variables the last start set in QEMU's environment (§5.2): what
    /// `qemu.log`'s `vmlab: env:` line was written from, kept so status
    /// answers from the start and not from a host config edited since.
    qemu_env: std::sync::Mutex<Vec<(String, String)>>,
    qemu: Mutex<Option<Arc<dyn Process>>>,
    swtpm: Mutex<Option<Arc<dyn Process>>>,
    /// Per-share virtiofsd daemons of the current run (§7.5). Killed on
    /// teardown; respawned by every start.
    virtiofsd: Mutex<Vec<Arc<dyn Process>>>,
    /// The shares this run attached over virtiofs, for the ready-time mount
    /// (see `LabRuntime::mount_shares`).
    virtiofs_mounts: Mutex<Vec<VirtiofsMount>>,
    /// Why this run cannot be snapshotted online: its virtiofs devices are
    /// served by a virtiofsd that cannot carry their state. Recorded as the
    /// daemons start, because what they were started with is what a
    /// snapshot meets. Std lock: never held across an await.
    snapshot_refusal: std::sync::Mutex<Option<String>>,
    /// Host USB devices this run holds (§5.2.1). Runtime only — teardown
    /// clears it, since a stopped QEMU holds nothing. Held across the QMP
    /// call of an attach or detach, so two never interleave on one VM.
    usb: Mutex<Vec<(crate::usb::Attachment, super::usb::Reservation)>>,
    /// The running machine's control channel (see [`Control`]); `None` while
    /// stopped.
    control: Mutex<Option<Arc<dyn Control>>>,
    /// Lazy vmlab-agent connection (terminals/exec/files — §"agent channel").
    agent: super::machine::AgentSlot,
    /// How this machine reaches the host to actually run (see
    /// [`super::hypervisor`]). Real QEMU in production; a fake in tests, which
    /// is what makes the start ladder and the exit monitor testable.
    hv: Arc<dyn Hypervisor>,
    /// Which hypervisor `hv` is (§22), as the machine reports it and its
    /// snapshots record it.
    hypervisor: HypervisorKind,
    hypervisor_fallback: Option<String>,
    /// The rung of the selection ladder the lab builder chose `hypervisor`
    /// on. `None` on a machine nothing selected a hypervisor for.
    selection_source: Option<crate::config::hypervisor::SelectionSource>,
    automatic_hypervisor: Option<crate::config::host::HostConfig>,
    pinned_selection: std::sync::OnceLock<crate::config::hypervisor::HypervisorSelection>,
    /// The host facts vmlab-hv's refusals read at each start (§22): this
    /// host, probed, in production; a test's own, so a machine on a fake
    /// hypervisor does not depend on the host running the test.
    host_facts: Arc<dyn Fn() -> crate::config::hypervisor::HostFacts + Send + Sync>,
    host_config: Arc<dyn Fn() -> Result<crate::config::host::HostConfig> + Send + Sync>,
    /// Where the display publishes every input it sends, for a console
    /// recorder (§11.1). Lives as long as the machine, across restarts.
    input_tap: Arc<crate::record::InputTap>,
    /// The last start left out the window device the profile gives by
    /// default (apps console AC11), because the variable store still
    /// enforces Secure Boot.
    window_device_off: std::sync::atomic::AtomicBool,
}

/// What a VM's primary disk is made from, as the lab file declares it: the
/// template reference (`scratch` for a blank disk), plus the arch a registry
/// reference is pulled for.
///
/// The declaration, not the store entry it resolves to: an unpinned
/// `<arch>/<name>` resolves to whatever version is highest in the store, and
/// a newer build of the same template is not a different template — the
/// clone keeps its backing file, which the store refuses to delete (§7.1).
pub fn clone_source(cfg: &model::Vm) -> String {
    match (&cfg.template, &cfg.arch) {
        (model::TemplateRef::Registry { reference, variant }, Some(arch)) => match variant {
            Some(v) => format!("{reference}#{v} (arch {arch})"),
            None => format!("{reference} (arch {arch})"),
        },
        (template, _) => template.to_string(),
    }
}

/// Why `vm` cannot boot the disk it has: its clone was made from `recorded`,
/// and the lab file now declares `declared`. `None` when they agree.
///
/// A linked clone is a qcow2 overlay on its template's image (§7.1). It
/// cannot be rebased onto another template — the guest's blocks are deltas
/// against the old one — so booting it would silently run the old template,
/// and replacing it would silently destroy the guest. §7.1 makes clones
/// disposable by `destroy`, so the way forward is to say so.
pub fn clone_source_refusal(vm: &str, recorded: &str, declared: &str) -> Option<String> {
    (recorded != declared).then(|| {
        format!(
            "vm \"{vm}\": its disk is a clone of \"{recorded}\", but vmlab.wcl now \
             declares \"{declared}\" — a clone cannot move to another template. \
             Run `vmlab vm destroy {vm}` (or `vmlab destroy`) to discard the disk \
             and recreate it from \"{declared}\", or put the template line back"
        )
    })
}

impl VmInstance {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        lab: &str,
        cfg: model::Vm,
        dirs: VmDirs,
        macs: Vec<MacAddr>,
        nic_mtus: Vec<u16>,
        cdroms: Vec<PathBuf>,
        floppy: Option<Floppy>,
        media_cache_dir: PathBuf,
        share_hosts: Vec<PathBuf>,
        template: TemplateParts,
    ) -> Arc<Self> {
        Arc::new(Self {
            lab: lab.to_string(),
            lab_root: None,
            cfg,
            dirs,
            macs,
            nic_mtus,
            cdroms,
            floppy,
            media_cache_dir,
            share_hosts,
            agent: super::machine::AgentSlot::for_transport(template.resolved.agent_transport),
            template: std::sync::RwLock::new(Arc::new(template)),
            synced_by_build: std::sync::atomic::AtomicBool::new(false),
            resets: Default::default(),
            nic_attachments: Mutex::new(Vec::new()),
            state: RwLock::new(PowerState::Stopped),
            wsl: std::sync::Mutex::default(),
            snapshot_gate: Arc::default(),
            agent_up: RwLock::new(false),
            ready: RwLock::new(false),
            stop_requested: RwLock::new(false),
            wake_cause: std::sync::Mutex::new(None),
            host_gpu: std::sync::Mutex::new(None),
            keepawake: std::sync::Mutex::new(None),
            qemu_binary: std::sync::Mutex::new(None),
            qemu_env: std::sync::Mutex::new(Vec::new()),
            qemu: Mutex::new(None),
            swtpm: Mutex::new(None),
            virtiofsd: Mutex::new(Vec::new()),
            virtiofs_mounts: Mutex::new(Vec::new()),
            snapshot_refusal: std::sync::Mutex::new(None),
            usb: Mutex::new(Vec::new()),
            control: Mutex::new(None),
            hv: Arc::new(super::hypervisor::VmlabHv::for_vm(None, None)),
            hypervisor: HypervisorKind::Vmlab,
            hypervisor_fallback: None,
            selection_source: None,
            automatic_hypervisor: None,
            pinned_selection: std::sync::OnceLock::new(),
            host_facts: Arc::new(crate::config::hypervisor::HostFacts::probe),
            host_config: Arc::new(crate::config::host::HostConfig::load_default),
            input_tap: Arc::default(),
            window_device_off: Default::default(),
        })
    }

    /// Run this VM on `kind`, through `hv` (§22). Called once by the lab
    /// builder, before anything else holds the machine.
    pub fn on_hypervisor(
        mut self: Arc<Self>,
        kind: HypervisorKind,
        hv: Arc<dyn Hypervisor>,
    ) -> Arc<Self> {
        let me = Arc::get_mut(&mut self).expect("a freshly built VM has one owner");
        me.hypervisor = kind;
        me.hv = hv;
        self
    }

    pub(super) fn with_hypervisor_fallback(
        mut self: Arc<Self>,
        reason: Option<String>,
    ) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("a freshly built VM has one owner")
            .hypervisor_fallback = reason;
        self
    }

    pub(super) fn with_selection_source(
        mut self: Arc<Self>,
        source: crate::config::hypervisor::SelectionSource,
    ) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("a freshly built VM has one owner")
            .selection_source = Some(source);
        self
    }

    pub(super) fn with_lab_root(mut self: Arc<Self>, root: &Path) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("a freshly built VM has one owner")
            .lab_root = Some(root.to_path_buf());
        self
    }

    /// How the template store is told what the disks of this VM need.
    fn template_uses(&self) -> Result<Option<super::template_uses::TemplateUses>> {
        let (Some(root), Some(data)) = (&self.lab_root, self.dirs.local.ancestors().nth(2)) else {
            return Ok(None);
        };
        Ok(Some(super::template_uses::TemplateUses {
            host: (self.host_config)()?,
            root: root.clone(),
            data: data.to_path_buf(),
        }))
    }

    pub(super) fn with_lab_host(
        mut self: Arc<Self>,
        host: crate::config::host::HostConfig,
    ) -> Arc<Self> {
        Arc::get_mut(&mut self).expect("sole owner").host_config = Arc::new(move || host.current());
        self
    }

    pub(super) fn with_automatic_hypervisor(
        mut self: Arc<Self>,
        host: Option<crate::config::host::HostConfig>,
    ) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("a freshly built VM has one owner")
            .automatic_hypervisor = host;
        self
    }

    fn selection(&self) -> crate::config::hypervisor::HypervisorSelection {
        if let Some(selection) = self.pinned_selection.get() {
            return selection.clone();
        }
        match &self.automatic_hypervisor {
            Some(host) => host.hypervisor.select(
                crate::config::model::MachineCfg::Vm(&self.cfg),
                &(self.host_facts)(),
                Some(&self.template().resolved),
                None,
            ),
            None => crate::config::hypervisor::HypervisorSelection {
                kind: self.hypervisor,
                source: self
                    .selection_source
                    .unwrap_or(crate::config::hypervisor::SelectionSource::Machine),
                fallback_reason: self.hypervisor_fallback.clone(),
            },
        }
    }

    fn emulator(&self) -> Arc<dyn Hypervisor> {
        match &self.automatic_hypervisor {
            Some(host) => super::hypervisor::for_machine(host, true),
            None => self.hv.clone(),
        }
    }

    /// Run this VM against a different hypervisor — the injection point
    /// ADR-0001 introduced so the start ladder and the exit monitor can be
    /// driven without KVM. `labd::lifecycle_tests` drives both kinds through
    /// it; orchestration is driven a level up, against whole-machine doubles
    /// (see `labd::lab`'s tests).
    #[cfg(test)]
    pub(crate) fn set_hypervisor(self: &mut Arc<Self>, hv: Arc<dyn Hypervisor>) {
        Arc::get_mut(self).expect("sole owner").hv = hv;
    }

    /// Answer vmlab-hv's host-fact questions with `facts` instead of probing
    /// this host — the injection point that keeps fake-driven tests off the
    /// test host's `/dev/kvm`.
    #[cfg(test)]
    pub(crate) fn set_host_facts(
        self: &mut Arc<Self>,
        facts: crate::config::hypervisor::HostFacts,
    ) {
        Arc::get_mut(self).expect("sole owner").host_facts = Arc::new(move || facts.clone());
    }

    #[cfg(test)]
    pub(crate) fn set_host_config(self: &mut Arc<Self>, config: crate::config::host::HostConfig) {
        Arc::get_mut(self).expect("sole owner").host_config = Arc::new(move || Ok(config.clone()));
    }

    /// Indices into `cfg.shares` that ride virtiofs (§7.5).
    ///
    /// Both halves of the decision are shared with the share plan: the rule
    /// is [`crate::labd::share_plan::transport_of`], and the host fact comes
    /// from this machine's hypervisor, which is what the plan asks too. So
    /// the plan's complement really is what `smbd` exports, and a share is
    /// served by exactly one transport — under a substituted host as much as
    /// a real one.
    pub fn virtiofs_share_indices(&self) -> Vec<usize> {
        use crate::labd::share_plan::{HostVirtiofsd, Transport, transport_of};
        let host = HostVirtiofsd::of(self.emulator().virtiofsd().as_ref());
        let guest_ok = self.template().resolved.virtiofs;
        self.cfg
            .shares
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                (transport_of(s.transport, host, guest_ok, s.readonly) == Transport::Virtiofs)
                    .then_some(i)
            })
            .collect()
    }

    /// Why an online snapshot of this VM cannot be taken or loaded right
    /// now — `None` when it can. On vmlab-hv a GPU of any mode refuses it
    /// (HV phase-2 D9). A live QEMU answers with the virtiofsd its
    /// run started; a stopped one, which an online restore boots first, with
    /// the virtiofsd it would start.
    async fn online_snapshot_refusal(&self) -> Option<String> {
        if self.hypervisor() == HypervisorKind::Vmlab
            && let Some(why) =
                crate::config::hypervisor::vmlab_online_snapshot_refusal(&self.template().resolved)
        {
            return Some(why);
        }
        if self.power_state().await != PowerState::Stopped {
            return self.snapshot_refusal.lock().expect("refusal lock").clone();
        }
        if self.virtiofs_share_indices().is_empty() {
            return None;
        }
        self.emulator()
            .virtiofsd()
            .and_then(|v| v.snapshot_refusal(&self.cfg.name))
    }

    /// The shares the current run attached over virtiofs (empty when
    /// stopped or all-SMB).
    pub async fn virtiofs_mounts(&self) -> Vec<VirtiofsMount> {
        self.virtiofs_mounts.lock().await.clone()
    }

    /// The current template-derived parts (placeholder until a deferred
    /// registry pull binds the real ones).
    pub fn template(&self) -> Arc<TemplateParts> {
        self.template.read().expect("template lock").clone()
    }

    /// Let the hypervisor answer the flushes of the primary disk before the
    /// host has synced it. Only for the build of a macOS template, which
    /// syncs that disk after the boot and throws it away when anything fails
    /// (phase macos-m1, TB7). No setting of a user reaches this.
    pub(crate) fn sync_disk_by_the_build(&self) {
        self.synced_by_build
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// How often the guest reset itself in all runs of this instance, without
    /// the resets that vmlab asked for and those that a script waited for
    /// with `wait_rebooted`. What is left has no known cause, such as a panic.
    pub(crate) fn unexplained_resets(&self) -> u64 {
        self.resets.lock_recover().unexplained()
    }

    /// Bind the template parts resolved by a deferred pull.
    pub fn set_template(&self, parts: TemplateParts) {
        self.agent.set_transport(parts.resolved.agent_transport);
        *self.template.write().expect("template lock") = Arc::new(parts);
    }

    /// Install this run's NIC attachments (wired by `start_vm` just before
    /// [`Self::start`]), one per configured NIC in declaration order.
    pub async fn set_nic_attachments(&self, attachments: Vec<NicAttachment>) {
        *self.nic_attachments.lock().await = attachments;
    }

    async fn power_state(&self) -> PowerState {
        *self.state.read().await
    }

    async fn ready_flag(&self) -> bool {
        *self.ready.read().await
    }

    /// Whether the guest agent has answered at least once (PRD §2). This is a
    /// weaker signal than [`is_ready`]: it can be true while a first-boot
    /// provision is still running.
    async fn agent_up_flag(&self) -> bool {
        *self.agent_up.read().await
    }

    /// Whether the guest agent answers a ping right now. Unlike the sticky
    /// [`is_agent_up`] flag, this goes false while the guest is down or
    /// mid-reboot — what a first-boot provision needs to watch its own guest
    /// restart (QEMU stays up, so power state never changes).
    async fn agent_is_answering(&self) -> bool {
        self.agent_probe().await
    }

    /// Mark the VM fully ready. Called by the orchestration layer once the
    /// first-boot provision (if any) has completed.
    pub async fn mark_ready(&self) {
        *self.ready.write().await = true;
    }

    /// Whether a first-boot provision still needs to run for this clone: the
    /// template carries one and no completion sentinel exists yet.
    pub fn first_boot_pending(&self) -> bool {
        self.template().first_boot.is_some() && !self.dirs.firstboot_sentinel().exists()
    }

    /// Whether this VM is vmlab-hv's emulated aarch64 or riscv64 `virt`
    /// machine (§22, phases 3d and 3b), whose RAM no vhost backend may write
    /// (#1227).
    fn emulated_virt(&self) -> bool {
        self.hypervisor() == HypervisorKind::Vmlab
            && crate::config::hypervisor::emulated_guest(&self.template().resolved.arch)
    }

    /// Whether this VM is an emulated `virt` machine with no display
    /// device: it runs headless on its serial console.
    fn headless_virt(&self) -> bool {
        // A board always has its firmware's framebuffer (phase raspi RD7).
        let resolved = &self.template().resolved;
        self.emulated_virt() && resolved.board.is_none() && resolved.display_device.is_none()
    }

    /// One of the running machine's capabilities (ADR-0020). Absent both
    /// when the VM is stopped and when its hypervisor does not report it —
    /// an in-memory adapter reports none — and either way the answer is that
    /// it is not running, as it always has been.
    async fn capability<T>(&self, pick: impl FnOnce(&dyn Control) -> Option<T>) -> Result<T> {
        self.control
            .lock()
            .await
            .as_deref()
            .and_then(pick)
            .ok_or_else(|| anyhow!("{}: not running", self.cfg.name))
    }

    /// The running machine's control channel itself, for the lifecycle
    /// operations a capability brackets (an online restore pauses and
    /// resumes around its load).
    async fn running_control(&self) -> Result<Arc<dyn Control>> {
        self.control
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("{}: not running", self.cfg.name))
    }

    /// The vmlab-agent channel, connecting (with the token handshake) on
    /// first use. A failed handshake is remembered briefly so agent-less
    /// guests don't pay the timeout on every exec that would prefer the
    /// agent transport.
    async fn agent_handle(&self) -> Result<super::vm_agent::AgentHandle> {
        self.agent_handle_with(AgentGate::Wait).await
    }

    /// [`agent_handle`](Self::agent_handle), with or without the wait on a
    /// replacement of the agent in progress (§19.4).
    async fn agent_handle_with(&self, gate: AgentGate) -> Result<super::vm_agent::AgentHandle> {
        match self.power_state().await {
            PowerState::Running => {}
            // A guest that keeps itself awake is only asleep for the moment
            // the wake takes, and a caller racing that moment deserves the
            // agent, not an error.
            PowerState::Suspended
                if self.cfg.prevent_sleep
                    && super::machine::Machine::wait_state(
                        self,
                        PowerState::Running,
                        WAKE_SETTLE,
                    )
                    .await
                    .is_ok() => {}
            PowerState::Suspended => {
                return Err(super::machine::suspended_error(&self.cfg.name));
            }
            _ => {
                return Err(
                    super::machine::AgentUnavailable::NotRunning(self.cfg.name.clone()).into(),
                );
            }
        }
        if !self.template().resolved.agent_transport.has_channel() {
            return Err(super::machine::AgentUnavailable::NoChannel(self.cfg.name.clone()).into());
        }
        let hint = no_agent_hint(
            self.agent_up_flag().await,
            self.template().agent_version.as_deref(),
        );
        let (name, sock) = (&self.cfg.name, self.dirs.agent_sock());
        match gate {
            AgentGate::Wait => self.agent.connect(name, &sock, &hint).await,
            AgentGate::Bypass => {
                self.agent
                    .connect_during_replacement(name, &sock, &hint)
                    .await
            }
        }
    }

    /// Whether the vmlab-agent answers right now, sharing (and populating)
    /// the cached handle.
    async fn agent_probe(&self) -> bool {
        if self.power_state().await != PowerState::Running
            || !self.template().resolved.agent_transport.has_channel()
        {
            return false;
        }
        self.agent.probe(&self.dirs.agent_sock()).await
    }

    /// Drop the cached agent connection (teardown, snapshot restore).
    pub async fn drop_agent(&self) {
        self.agent.drop().await;
    }

    /// Refuse when this VM's disk is a clone of a different template from
    /// the one the lab file now declares (see [`clone_source_refusal`]).
    ///
    /// Checked by `up` before it downloads or starts anything, and again by
    /// every boot, so neither a whole-lab `up` nor a single `vm start` boots
    /// a disk the declaration no longer describes.
    pub fn check_clone_source(&self) -> Result<()> {
        if !self.dirs.primary_disk().exists() {
            return Ok(());
        }
        let recorded = match std::fs::read_to_string(self.dirs.clone_source()) {
            Ok(recorded) => recorded,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(anyhow::Error::from(e))
                    .with_context(|| format!("reading {}", self.dirs.clone_source().display()));
            }
        };
        match clone_source_refusal(&self.cfg.name, recorded.trim(), &clone_source(&self.cfg)) {
            Some(why) => bail!(why),
            None => Ok(()),
        }
    }

    /// Before anything starts, what [`Machine::check_first_boot`] checks again
    /// when the script runs.
    pub(super) fn check_pending_first_boot(&self) -> Result<()> {
        match &self.template().first_boot {
            Some(script) if self.first_boot_pending() => {
                Machine::check_first_boot(self, &script.source)
            }
            _ => Ok(()),
        }
    }

    /// Create disks on first use (PRD §7.1): linked clone of the template,
    /// or a blank qcow2 for scratch; extra disks blank or FAT-from-folder.
    pub async fn ensure_disks(&self) -> Result<()> {
        // Validation refuses this too (§5.1); a disk's image is named by its
        // block, so two blocks with one name would be one image as two drives.
        for (i, d) in self.cfg.extra_disks.iter().enumerate() {
            if self.cfg.extra_disks[..i].iter().any(|e| e.name == d.name) {
                bail!(
                    "{}: disk \"{}\" is declared twice; each `disk` block needs its own name",
                    self.cfg.name,
                    d.name
                );
            }
        }
        std::fs::create_dir_all(&self.dirs.local)?;
        self.check_clone_source()?;
        self.check_pending_first_boot()?;
        let uses = self.template_uses()?;
        let primary = self.dirs.primary_disk();
        if primary.exists() {
            // A clone made before the source was recorded is taken to be of
            // the template declared now: nothing on disk says otherwise.
            if !self.dirs.clone_source().exists() {
                std::fs::write(self.dirs.clone_source(), clone_source(&self.cfg))?;
            }
        } else {
            let t = self.template();
            // The key bags on the template's disk open under its root key.
            if let Some(set) = &t.template_macos {
                set.copy_sep_files(&self.dirs.sep_state())?;
            }
            match (&t.backing, t.disk_size) {
                (Some(backing), _) => {
                    let _held = match &uses {
                        Some(uses) => uses.hold(vec![(primary.clone(), backing.clone())]).await?,
                        None => None,
                    };
                    clone_template_disk(
                        crate::template::TemplateStore::open_default()?,
                        backing.clone(),
                        primary.clone(),
                    )
                    .await?;
                }
                (None, Some(size)) => {
                    crate::template::qimg::create_blank(&primary, size).await?;
                }
                (None, None) => bail!("{}: no backing template and no disk size", self.cfg.name),
            }
            std::fs::write(self.dirs.clone_source(), clone_source(&self.cfg))?;
        }
        for d in &self.cfg.extra_disks {
            let path = self.dirs.extra_disk(&d.name);
            if path.exists() {
                continue;
            }
            match (&d.from, d.size) {
                (Some(_), _) => {
                    let folder = &d.from.as_ref().expect("checked");
                    fat_disk_from_folder(folder, &path, d.size).await?;
                }
                (None, Some(size)) => {
                    crate::template::qimg::create_blank(&path, size).await?;
                }
                (None, None) => bail!("disk \"{}\": no size and no source folder", d.name),
            }
        }
        // Also for disks that were there: the folder of the lab can have come
        // back from a copy.
        if let Some(uses) = uses {
            uses.note(self.all_disk_paths()).await?;
        }
        Ok(())
    }

    fn all_disk_paths(&self) -> Vec<PathBuf> {
        let mut v = vec![self.dirs.primary_disk()];
        for d in &self.cfg.extra_disks {
            v.push(self.dirs.extra_disk(&d.name));
        }
        v
    }

    /// The UEFI CODE/VARS pair for this VM, or `None` under SeaBIOS: the
    /// host config's `firmware_dir`, else vmlab's bundled firmware, else the
    /// host's (PRD §5.2). A VM whose VARS copy already exists keeps a CODE
    /// build of that store's layout, and is refused the secure-boot build
    /// where nothing vouches for the store ([`super::vars_boot`]). Firmware
    /// discovery probes the host
    /// filesystem, so it happens here — where the runtime paths are
    /// assembled — rather than inside the argv builder, which is a pure
    /// function of what it is handed (ADR-0008).
    fn uefi_firmware(&self, t: &TemplateParts) -> Result<Option<qemu::firmware::UefiFirmware>> {
        if t.resolved.firmware != Some(crate::profiles::FirmwareKind::Ovmf) {
            return Ok(None);
        }
        let arch = qemu::qemu_arch(&t.resolved.arch);
        let firmware_dir = (self.host_config)()?.firmware_dir;
        let sources = qemu::firmware::Sources::installed(firmware_dir);
        let pairing = qemu::firmware::Pairing::of(&t.resolved);
        let context = || format!("{}: UEFI firmware", self.cfg.name);
        // vmlab-hv's x86 flash takes one OVMF layout; its aarch64 `virt`
        // takes AAVMF's 64 MiB banks, as QEMU's does.
        let vmlab = self.hypervisor() == HypervisorKind::Vmlab && arch == "x86_64";
        let store = self.dirs.ovmf_vars();
        if let Ok(m) = std::fs::metadata(&store) {
            if vmlab && m.len() != OVMF_VARS_SIZE {
                bail!(
                    "{}: OVMF variable store {} is {:#x} bytes. vmlab-hv requires +                     {OVMF_CODE_SIZE:#x}-byte CODE and {OVMF_VARS_SIZE:#x}-byte VARS. Back up this +                     store and move it aside to create a fresh one with compatible firmware. +                     The fresh store will lack the old UEFI boot entries and enrolled keys.",
                    self.cfg.name,
                    store.display(),
                    m.len(),
                );
            }
            // The VM's own store exists: it is never replaced, whatever the
            // key store says now — it holds what the guest enrolled. Which
            // is why secure boot does not start on one that was booted
            // without it: its size says nothing of what it holds.
            if t.resolved.secure_boot {
                let blank = (pairing == qemu::firmware::Pairing::Enrolled)
                    .then(|| sources.lookup_for_vars(arch, qemu::firmware::Pairing::Plain, m.len()))
                    .and_then(Result::ok)
                    .map(|fw| fw.vars_template);
                let record = super::vars_boot::read(&self.dirs.ovmf_vars_boot())?;
                if let Some(why) =
                    super::vars_boot::refusal(&self.cfg.name, &store, record, blank.as_deref())?
                {
                    bail!("{why}");
                }
            }
            let fw = sources
                .lookup_for_vars(arch, pairing, m.len())
                .with_context(context)?
                .with_network_stack(self.cfg.firmware_network_stack)?
                .with_debug(self.cfg.firmware_debug)?;
            if vmlab {
                check_vmlab_ovmf_layout(&fw).with_context(context)?;
            }
            return Ok(Some(fw));
        }
        let fw = sources
            .lookup(arch, pairing)
            .with_context(context)?
            .with_network_stack(self.cfg.firmware_network_stack)?
            .with_debug(self.cfg.firmware_debug)?;
        if vmlab {
            check_vmlab_ovmf_layout(&fw).with_context(context)?;
        }
        // A pre-enrolled store replaces the VARS template at the first start.
        let vars_file = match (&t.resolved.key_store, t.resolved.secure_boot) {
            (_, false) => None,
            // The lab builder roots the vm block's path against the lab.
            (qemu::resolve::KeyStore::File(declared), true) => Some(
                self.cfg
                    .secure_boot_vars
                    .clone()
                    .unwrap_or_else(|| declared.clone()),
            ),
            (qemu::resolve::KeyStore::Template, true) => {
                Some(t.template_vars.clone().ok_or_else(|| {
                    anyhow::anyhow!(
                        "{}: its template records a pre-enrolled VARS file \
                         (secure_boot_keys = \"vars\") that the store does not hold",
                        self.cfg.name
                    )
                })?)
            }
            _ => None,
        };
        Ok(Some(match vars_file {
            Some(path) => qemu::firmware::with_vars_file(fw, &path).with_context(context)?,
            None => fw,
        }))
    }

    /// Resolve folder media against the current source contents (PRD §6.3).
    /// Hashing and building both do blocking I/O.
    async fn media_images(&self) -> Result<(Vec<PathBuf>, Option<Floppy>)> {
        use model::MediaKind;

        let mut cdroms = self.cdroms.clone();
        let mut floppy = self.floppy.clone();
        if self.cfg.media.is_empty() {
            return Ok((cdroms, floppy));
        }
        let media = self.cfg.media.clone();
        let cache_dir = self.media_cache_dir.clone();
        let name = self.cfg.name.clone();
        tokio::task::spawn_blocking(move || {
            let cache = crate::media::MediaCache::new(cache_dir);
            for source in media {
                let built = cache
                    .ensure(source.kind, &source.from, source.label.as_deref())
                    .with_context(|| format!("building media for vm \"{name}\""))?;
                match source.kind {
                    MediaKind::Iso => cdroms.push(built),
                    MediaKind::Floppy => {
                        if floppy.is_some() {
                            bail!(
                                "vm \"{name}\": both a floppy attachment and floppy media declared — \
                                 a VM has one floppy drive"
                            );
                        }
                        floppy = Some(Floppy::Built(built));
                    }
                }
            }
            Ok((cdroms, floppy))
        })
        .await
        .context("media build task")?
    }

    /// The image this start puts in drive A. A built floppy is the machine's
    /// own copy of the cache entry, beside its disks: a guest write reaches
    /// neither the cache nor another machine, and `destroy` takes the copy
    /// with the disks.
    fn floppy_image(&self, floppy: Option<Floppy>) -> Result<Option<PathBuf>> {
        match floppy {
            None => Ok(None),
            Some(Floppy::Image(path)) => Ok(Some(path)),
            Some(Floppy::Built(entry)) => crate::media::private_floppy(&entry, &self.dirs.local)
                .with_context(|| format!("{}: floppy media", self.cfg.name))
                .map(Some),
        }
    }

    /// Which firmware shows this VM's boot logo, and so the form it is
    /// staged in: SeaBIOS on x86_64 (card #2887), vmlab's EDK2 builds on
    /// x86_64 OVMF, aarch64 AAVMF and riscv64 RISCV_VIRT (card #2888).
    /// `None` for a board machine, whose boot stage draws its own: the
    /// Raspberry Pi's firmware and the Apple M1's m1n1, which the user
    /// supplies and vmlab does not build.
    fn boot_logo_kind(&self, t: &TemplateParts) -> Option<qemu::bootsplash::Kind> {
        use qemu::bootsplash::Kind;
        if t.resolved.board.is_some() {
            return None;
        }
        match qemu::qemu_arch(&t.resolved.arch) {
            "x86_64" if t.resolved.firmware == Some(crate::profiles::FirmwareKind::Ovmf) => {
                Some(Kind::Edk2)
            }
            "x86_64" => Some(Kind::Seabios),
            "aarch64" | "riscv64" => Some(Kind::Edk2),
            _ => None,
        }
    }

    /// The logo this VM's settings ask for, in `kind`'s form (cards #2887,
    /// #2888): its own `boot_logo` converted, else the splash its template
    /// sealed (converted again for EDK2); `None` for this build's vmlab logo.
    fn wanted_boot_logo(
        &self,
        t: &TemplateParts,
        kind: qemu::bootsplash::Kind,
    ) -> Result<Option<Vec<u8>>> {
        let owner = format!("vm \"{}\"", self.cfg.name);
        if let Some(path) = &self.cfg.boot_logo {
            return qemu::bootsplash::convert_file_for(kind, &owner, path).map(Some);
        }
        let Some(path) = &t.template_boot_logo else {
            return Ok(None);
        };
        let sealed = vmlab_disk::shared::read(path).with_context(|| {
            format!(
                "{owner}: reading its template's boot logo {}",
                path.display()
            )
        })?;
        match kind {
            qemu::bootsplash::Kind::Seabios => Ok(Some(sealed)),
            qemu::bootsplash::Kind::Edk2 => kind.convert(&sealed).map(Some).map_err(|why| {
                anyhow::anyhow!("{owner}: its template's boot logo {} {why}", path.display())
            }),
        }
    }

    /// The logo a restore of snapshot `snap` puts back, when it has one to
    /// put back (card #2887): `Some(Some(logo))` the one the snapshot kept,
    /// `Some(None)` vmlab's for a snapshot that kept none of a VM that has
    /// since shown its own.
    fn restored_boot_logo(&self, snap: &str) -> Option<(qemu::bootsplash::Kind, Option<Vec<u8>>)> {
        let kind = self.boot_logo_kind(&self.template())?;
        qemu::bootsplash::for_restore(
            kind,
            &self.dirs.local,
            self.dirs.firmware_state().kept_logo(snap, kind),
        )
        .map(|logo| (kind, logo))
    }

    /// Whether the logo the VM runs differs from `logo` (`None`: this
    /// build's), so that a snapshot of `logo` cannot be loaded into it.
    fn runs_another_boot_logo(&self, kind: qemu::bootsplash::Kind, logo: Option<&[u8]>) -> bool {
        qemu::bootsplash::staged(kind, &self.dirs.local).as_deref() != logo.or(kind.default_logo())
    }

    /// Stage `logo` (`None`: this build's) as the logo the VM boots next,
    /// kept until its settings ask for another logo than they do now (card
    /// #2887).
    fn pin_boot_logo(&self, kind: qemu::bootsplash::Kind, logo: Option<&[u8]>) -> Result<()> {
        let wanted = match self.wanted_boot_logo(&self.template(), kind) {
            Ok(wanted) => wanted,
            Err(error) => {
                // The next start reports it; the restore still puts the
                // snapshot's logo back.
                tracing::warn!(vm = %self.cfg.name, "{error:#}");
                logo.map(<[u8]>::to_vec)
            }
        };
        qemu::bootsplash::pin(kind, &self.dirs.local, logo, wanted.as_deref())
            .with_context(|| format!("{}: putting back the snapshot's boot logo", self.cfg.name))
    }

    /// Keep the logo the VM boots with snapshot `name` (card #2887).
    fn keep_boot_logo(&self, name: &str) {
        let Some(kind) = self.boot_logo_kind(&self.template()) else {
            return;
        };
        let logo = qemu::bootsplash::custom(kind, &self.dirs.local);
        if let Err(error) = self
            .dirs
            .firmware_state()
            .keep_logo(name, kind, logo.as_deref())
        {
            tracing::warn!(vm = %self.cfg.name, snapshot = name, "{error:#}");
        }
    }

    /// The logo a start stages, as (SeaBIOS splash, EDK2 BMP): at most one
    /// of them (cards #2887, #2888). A `boot_logo` on a machine no firmware
    /// of vmlab's shows it on is refused (lab load refuses a declared
    /// `board`; this is the board a template brings).
    fn stage_boot_logo(&self, t: &TemplateParts) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
        let Some(kind) = self.boot_logo_kind(t) else {
            if self.cfg.boot_logo.is_some() {
                bail!(
                    "vm \"{}\": {}",
                    self.cfg.name,
                    crate::qemu::bootsplash::BOARD_REFUSAL
                );
            }
            return Ok((None, None));
        };
        let staged = qemu::bootsplash::stage(
            kind,
            &self.dirs.local,
            self.wanted_boot_logo(t, kind)?.as_deref(),
        )?;
        Ok(match kind {
            qemu::bootsplash::Kind::Seabios => (staged, None),
            qemu::bootsplash::Kind::Edk2 => (None, staged),
        })
    }

    fn build_paths(
        &self,
        t: &TemplateParts,
        firmware: Option<&qemu::firmware::UefiFirmware>,
        nics: Vec<qemu::NicSpec>,
        (_, hypervisor_shares): (Vec<(String, PathBuf)>, Vec<qemu::HypervisorShare>),
        (render, tsc_hz): (&qemu::hostgpu::RenderPlan, Option<u64>),
        (cdroms, floppy): (Vec<PathBuf>, Option<Floppy>),
    ) -> Result<VmPaths> {
        let firmware_features = firmware
            .map(|fw| fw.features())
            .transpose()?
            .unwrap_or_default();
        if self.cfg.firmware_width.is_some() && !firmware_features.gop_resolution {
            anyhow::bail!(
                "{}: selected firmware does not advertise fw_cfg GOP resolution support",
                self.cfg.name
            );
        }
        let (bootsplash, boot_logo) = self.stage_boot_logo(t)?;
        // Read at each launch, a restore's included (cards #2915, #3267).
        let macos = model::is_macos_m1(t.resolved.board, t.resolved.profile.as_deref());
        let (apple_pmp_clpc_name, apple_dcp_interface) = if macos {
            let apple = (self.host_config)()?.apple;
            (apple.pmp_clpc_name, apple.dcp_interface)
        } else {
            (None, None)
        };
        let key_bags = t
            .template_macos
            .as_ref()
            .is_some_and(|set| set.has_key_bags());
        // The VM's own file takes the place of the one its disk came with
        // (card #3694), and goes with the disk from then on.
        if let Some(path) = &self.cfg.sep_session {
            if !key_bags {
                bail!(
                    "vm \"{}\": sep_session is a setting of macOS 27.3.1 on the Apple M1 \
                     machine only — remove it",
                    self.cfg.name
                );
            }
            crate::template::macos::keep_sep_session(path, &self.dirs.sep_session())
                .with_context(|| format!("vm \"{}\"", self.cfg.name))?;
        }
        Ok(VmPaths {
            apple_smc_osk: if t.resolved.apple_smc {
                (self.host_config)()?.apple.smc_osk
            } else {
                None
            },
            apple_pmp_clpc_name,
            apple_dcp_interface,
            apple_sep_state: key_bags.then(|| self.dirs.sep_state()),
            apple_sep_session: Some(self.dirs.sep_session())
                .filter(|session| key_bags && session.is_file()),
            agent_sock: self.dirs.agent_sock(),
            vnc_sock: self.dirs.vnc_sock(),
            display_sock: self.dirs.display_sock(),
            primary_disk: self.dirs.primary_disk(),
            synced_by_build: self
                .synced_by_build
                .load(std::sync::atomic::Ordering::Relaxed),
            extra_disks: self
                .cfg
                .extra_disks
                .iter()
                .map(|d| (d.name.clone(), self.dirs.extra_disk(&d.name)))
                .collect(),
            cdroms,
            floppy: self.floppy_image(floppy)?,
            nics,
            firmware_code: firmware.map(|fw| fw.code.clone()),
            firmware_resolution: self.cfg.firmware_width.zip(self.cfg.firmware_height),
            seabios_code: if firmware.is_none() && qemu::qemu_arch(&t.resolved.arch) == "x86_64" {
                qemu::firmware::seabios(
                    (self.host_config)()?.firmware_dir.as_deref(),
                    &t.resolved.machine,
                )
            } else {
                None
            },
            firmware_boot_hints: firmware_features.boot_hints,
            ovmf_vars: firmware.map(|_| self.dirs.ovmf_vars()),
            // The vm block's own, else the one its template stored.
            m1n1: self.cfg.m1n1.clone().or_else(|| t.template_m1n1.clone()),
            macos_boot: t.template_macos.clone(),
            // OpenSBI before EDK2 on vmlab-hv's riscv64 `virt` (phase 3b F4).
            sbi_firmware: if self.hypervisor() == HypervisorKind::Vmlab
                && crate::config::hypervisor::riscv_guest(&t.resolved.arch)
            {
                Some(
                    qemu::firmware::Sources::installed((self.host_config)()?.firmware_dir)
                        .sbi()
                        .with_context(|| format!("{}: SBI firmware", self.cfg.name))?,
                )
            } else {
                None
            },
            bootsplash,
            boot_logo,
            tpm_sock: t.resolved.tpm.then(|| self.dirs.tpm_sock()),
            serial_log: Some(self.dirs.logs.join("serial.log")),
            hypervisor_shares,
            gpu_render_node: render.gpu.as_ref().map(|g| g.render_node.clone()),
            gpu_passthrough: render.passthrough.clone(),
            gpu_passthrough_functions: render.passthrough_functions.clone(),
            tsc_hz,
            apic_virtualization: qemu::host_apic_virtualization(),
        })
    }

    /// The TSC frequency a `tsc = "host"` VM runs at under KVM (§5.2): the
    /// one pinned at its first start, else the host's, read through
    /// `emulator` and pinned now. A host probe, so it happens here rather
    /// than in the argv builder (ADR-0008). `None` when the VM asks for no
    /// pinned TSC, or runs where none applies.
    async fn pinned_tsc_hz(
        &self,
        t: &TemplateParts,
        accel: qemu::Accel,
        emulator: &str,
    ) -> Result<Option<u64>> {
        if t.resolved.tsc.is_none() || accel != qemu::Accel::Kvm {
            return Ok(None);
        }
        let pin = self.dirs.tsc_pin();
        if let Some(hz) = qemu::tsc::read_pin(&pin)? {
            return Ok(Some(hz));
        }
        let hz = super::hypervisor::vmlab_hv::tsc::probe_host_hz(Path::new(emulator))
            .await
            .with_context(|| format!("{}: tsc = \"host\"", self.cfg.name))?;
        std::fs::create_dir_all(&self.dirs.local)?;
        qemu::tsc::write_pin(&pin, hz)?;
        Ok(Some(hz))
    }

    /// Say, once per start, that this host no longer offers the stable
    /// invariant TSC an existing pin was taken under (§5.2): its TSC became
    /// unstable, or the lab moved to another host. A warning and not a
    /// refusal, and the pin stays, because a lab that worked must not stop. A
    /// first start has no pin yet, and [`pinned_tsc_hz`](Self::pinned_tsc_hz)
    /// refuses there.
    async fn warn_unsteady_tsc(&self, output: Option<&crate::scripting::OutputSink>) {
        let t = self.template();
        let pinned = t.resolved.tsc.is_some()
            && qemu::Accel::for_guest(&t.resolved.arch) == qemu::Accel::Kvm
            && self.dirs.tsc_pin().exists();
        if !pinned {
            return;
        }
        let emulator = self.hv.emulator_binary(&t.resolved.arch);
        let Some(problem) =
            super::hypervisor::vmlab_hv::tsc::pinned_problem(Path::new(&emulator)).await
        else {
            return;
        };
        let line = format!(
            "vm \"{}\": tsc = \"host\": {problem}. The VM starts with the TSC frequency it was \
             pinned at (PRD §5.2)",
            self.cfg.name
        );
        match output {
            Some(output) => output(format!("warning: {line}\n")),
            None => tracing::warn!("{line}"),
        }
    }

    fn pick_gpu(
        &self,
        t: &TemplateParts,
        host: &crate::config::host::HostConfig,
    ) -> Result<qemu::hostgpu::RenderPlan> {
        qemu::hostgpu::render_plan(
            t.resolved.gpu.as_ref(),
            Some(&t.resolved.arch),
            host,
            &qemu::hostgpu::Sysfs::host(),
            &crate::paths::data_dir(),
            self.hypervisor(),
        )
        .with_context(|| format!("{}: gpu", self.cfg.name))
    }

    /// Refuse a macOS machine whose RAM the host GPU cannot import, and say
    /// it once per start of a Linux one, which lives with copies (card
    /// #3272).
    async fn check_gpu_ram(&self, output: Option<&crate::scripting::OutputSink>) -> Result<()> {
        use qemu::gpu_ram::{Machine, Verdict};
        let t = self.template();
        let Some(machine) = Machine::of(&t.resolved) else {
            return Ok(());
        };
        let render = (self.host_config)().and_then(|host| self.pick_gpu(&t, &host));
        let hv = self.hv.clone();
        let verdict = tokio::task::spawn_blocking(move || hv.gpu_ram(&machine, render)).await?;
        match (verdict, output) {
            (Verdict::Imports, _) => {}
            (Verdict::Refused(why), _) => bail!("{why}"),
            (Verdict::Warned(why), Some(output)) => output(format!("warning: {why}\n")),
            (Verdict::Warned(why), None) => tracing::warn!("{why}"),
        }
        Ok(())
    }

    /// The host GPU a `gpu {}` gets and the emulator environment that
    /// follows from it (PRD §5.2): the host config's GPU the lab's
    /// `host_gpu` names, else the host's default, resolved through sysfs. A
    /// host probe, so it happens here rather than in the argv builder
    /// (ADR-0008). A name this host lacks warns here, once per start.
    fn render_plan(&self, t: &TemplateParts) -> Result<qemu::hostgpu::RenderPlan> {
        let host = (self.host_config)()?;
        let plan = self.pick_gpu(t, &host)?;
        if let Some(policy) = &plan.uncached_memory_policy {
            tracing::info!("{}: {policy}", self.cfg.name);
        }
        for warning in &plan.warnings {
            tracing::warn!("{}: {warning}", self.cfg.name);
        }
        // The Venus render server this start gets, when it is not the one
        // of vmlab-hv's bundle (card #447): this process's environment is
        // the one the launcher inherits.
        let venus = t
            .resolved
            .gpu
            .as_ref()
            .is_some_and(|g| g.mode == crate::config::model::GpuMode::Vulkan);
        if venus && self.hypervisor() == HypervisorKind::Vmlab {
            let binary = crate::own_parts::hypervisor(&host);
            let inherited = std::env::var(qemu::hostgpu::RENDER_SERVER_VAR).ok();
            if let Some(warning) =
                qemu::hostgpu::find_binary(&binary, std::env::var_os("PATH").as_deref())
                    .and_then(|b| qemu::hostgpu::render_server_warning(&b, inherited.as_deref()))
            {
                tracing::warn!("{}: {warning}", self.cfg.name);
            }
        }
        *self.host_gpu.lock_recover() = plan.name.clone();
        *self.qemu_binary.lock_recover() = plan.qemu_binary.clone();
        *self.qemu_env.lock_recover() = plan.env.set.clone();
        Ok(plan)
    }

    /// Ask the supervisor to hold the render GPU awake when the plan wants
    /// it (ADR-0018), before the emulator opens it. A keeper that cannot
    /// start is a warning, not a refusal: it narrows a window, and the VM
    /// renders without it.
    async fn hold_gpu_awake(&self, plan: &qemu::hostgpu::RenderPlan) -> Option<KeepAwake> {
        let gpu = plan.gpu.as_ref()?;
        if !plan.keepawake {
            return Some(KeepAwake::Off);
        }
        let name = plan.name.clone().unwrap_or_else(|| gpu.address.clone());
        let ask = async {
            let client =
                crate::proto::client::SupClient::connect(&crate::paths::supervisor_socket())
                    .await
                    .map_err(|e| format!("{e:#}"))?;
            client
                .send(crate::proto::SupRequest::GpuKeepAwake {
                    gpu: name.clone(),
                    address: gpu.address.clone(),
                })
                .await
                .map_err(|e| format!("{e:#}"))
        };
        let answer = tokio::time::timeout(std::time::Duration::from_secs(20), ask)
            .await
            .unwrap_or_else(|_| Err("the supervisor did not answer".into()));
        match answer.map(|v| v["pid"].as_u64()) {
            Ok(Some(pid)) => Some(KeepAwake::Held(pid as u32)),
            Ok(None) => Some(KeepAwake::Failed),
            Err(e) => {
                tracing::warn!(
                    "{}: host GPU {name} is not held awake, so it can runtime-suspend between \
                     labs: {e}",
                    self.cfg.name
                );
                Some(KeepAwake::Failed)
            }
        }
    }

    /// Spawn one virtiofsd per virtiofs share (listening before QEMU
    /// starts) and return the (tag, socket) device list — or, on a
    /// hypervisor that serves virtio-fs itself, spawn nothing and return the
    /// shares it is to serve; also records the ready-time mount plan and
    /// whether the run can be snapshotted online. Explicit `transport =
    /// "virtiofs"` with no host virtiofsd, or a read-only one on a virtiofsd
    /// with no `--readonly`, is a start error.
    async fn start_virtiofsds(
        &self,
    ) -> Result<(Vec<(String, PathBuf)>, Vec<qemu::HypervisorShare>)> {
        let in_process = self.emulator().virtiofs_in_process();
        let mut served = Vec::new();
        let mut devices = Vec::new();
        let mut mounts = Vec::new();
        let vfsd = self.emulator().virtiofsd();
        let indices = self.virtiofs_share_indices();
        *self.snapshot_refusal.lock().expect("refusal lock") = match &vfsd {
            Some(v) if !indices.is_empty() => v.snapshot_refusal(&self.cfg.name),
            _ => None,
        };
        for i in indices {
            let share = &self.cfg.shares[i];
            let Some(vfsd) = &vfsd else {
                bail!(
                    "{}: share \"{}\" demands transport = \"virtiofs\" but no usable \
                     virtiofsd was found on this host (install one or set VMLAB_VIRTIOFSD)",
                    self.cfg.name,
                    share.name
                );
            };
            if share.readonly
                && let Some(why) =
                    vfsd.readonly_refusal(&format!("{}: share \"{}\"", self.cfg.name, share.name))
            {
                bail!("{why}");
            }
            let host = self
                .share_hosts
                .get(i)
                .cloned()
                .unwrap_or_else(|| share.host.clone());
            let tag = crate::qemu::virtiofsd::mount_tag(&share.name);
            mounts.push(VirtiofsMount {
                tag: tag.clone(),
                guest: share.guest.clone(),
                readonly: share.readonly,
            });
            if in_process {
                served.push(qemu::HypervisorShare {
                    tag,
                    host,
                    readonly: share.readonly,
                });
                continue;
            }
            let sock = self.dirs.vfs_sock(i);
            let proc = self
                .emulator()
                .start_virtiofsd(
                    &format!("{}/{}", self.cfg.name, share.name),
                    &sock,
                    &host,
                    share.readonly,
                    &self.dirs.logs.join(format!("virtiofsd{i}.log")),
                )
                .await?;
            // Register each daemon so teardown can stop it if a later share fails.
            self.virtiofsd.lock().await.push(proc);
            devices.push((tag, sock));
        }
        *self.virtiofs_mounts.lock().await = mounts;
        Ok((devices, served))
    }

    /// Per-NIC argv specs + the child fd mappings tap attachments need,
    /// derived from the attachments `start_vm` installed for this run.
    async fn nic_specs(&self) -> Result<(Vec<qemu::NicSpec>, Vec<qemu::process::ChildFd>)> {
        let attachments = self.nic_attachments.lock().await;
        if attachments.len() != self.macs.len() {
            bail!(
                "{}: {} nic attachment(s) wired for {} configured nic(s)",
                self.cfg.name,
                attachments.len(),
                self.macs.len()
            );
        }
        let mut specs = Vec::with_capacity(attachments.len());
        let mut fds = Vec::new();
        let mut next_fd = 10;
        for (i, (mac, att)) in self.macs.iter().zip(attachments.iter()).enumerate() {
            let mtu = self.nic_mtus.get(i).copied();
            let backend = match att {
                NicAttachment::Stream { sock } => qemu::NicBackend::Stream { sock: sock.clone() },
                NicAttachment::Tap(tap) => {
                    let mut map = |queues: Vec<std::os::fd::OwnedFd>| {
                        queues
                            .into_iter()
                            .map(|parent| {
                                let child = next_fd;
                                next_fd += 1;
                                fds.push(qemu::process::ChildFd { parent, child });
                                child
                            })
                            .collect()
                    };
                    // The kernel's vhost-net writes guest RAM past the
                    // translated-code tracking of an emulated machine,
                    // whose queues vmlab-hv serves in userspace (#1227).
                    let vhost = if self.emulated_virt() {
                        Vec::new()
                    } else {
                        tap.vhost_fds().context("cloning vhost-net queues")?
                    };
                    qemu::NicBackend::TapQueues {
                        tap_fds: map(tap.queue_fds().context("cloning TAP queues")?),
                        vhost_fds: map(vhost),
                    }
                }
            };
            specs.push(qemu::NicSpec {
                mac: *mac,
                mtu,
                backend,
            });
        }
        Ok((specs, fds))
    }

    /// Spawn QEMU paused, connect QMP, then release the CPUs. The caller has
    /// already wired the NIC listener sockets on the segment switches.
    /// `on_exit` runs when the QEMU process ends (reason classified).
    /// `before_ready` is awaited between the agent's handshake and `ready`
    /// flipping (with `on_ready` firing): whatever the lab owes this boot
    /// before anyone may use it — a deferred agent refresh (§19.4) — runs
    /// there, so readiness means the agent a caller reaches is the one that
    /// stays.
    ///
    /// [`Machine::start`](super::machine::Machine::start) wraps the
    /// callback-level [`boot_hooked`](Self::boot_hooked) this is with the CPUs
    /// released: it turns these callbacks into the lab's lifecycle events
    /// and wires the NICs first. `labd::lifecycle_tests` drives this directly,
    /// because what it asserts on — the classified exit reason, how many times
    /// readiness fired, every healthcheck transition — is exactly what the
    /// callbacks carry and the event projection flattens. Not a second route
    /// for consumers: `pub(super)`, and nothing outside this module tree can
    /// reach it (ADR-0002).
    #[cfg(test)]
    pub(super) async fn boot(
        self: &Arc<Self>,
        on_exit: impl Fn(StopReason, String) + Send + Sync + 'static,
        on_ready: impl Fn() + Send + Sync + 'static,
        before_ready: impl std::future::Future<Output = ()> + Send + 'static,
        before_resume: impl std::future::Future<Output = Result<()>> + Send + 'static,
        on_sleep: impl Fn(SleepChange) + Send + Sync + 'static,
    ) -> Result<()> {
        self.boot_hooked(
            on_exit,
            on_ready,
            before_ready,
            before_resume,
            on_sleep,
            Startup::Run,
        )
        .await
    }

    /// [`boot`](Self::boot), with the CPUs released or left paused.
    async fn boot_hooked(
        self: &Arc<Self>,
        on_exit: impl Fn(StopReason, String) + Send + Sync + 'static,
        on_ready: impl Fn() + Send + Sync + 'static,
        before_ready: impl std::future::Future<Output = ()> + Send + 'static,
        before_resume: impl std::future::Future<Output = Result<()>> + Send + 'static,
        on_sleep: impl Fn(SleepChange) + Send + Sync + 'static,
        startup: Startup,
    ) -> Result<()> {
        let hooks = BootHooks {
            on_exit: Arc::new(on_exit),
            on_ready: Arc::new(on_ready),
            on_sleep: Arc::new(on_sleep),
        };
        Arc::clone(self)
            .boot_with(
                hooks,
                Box::pin(before_ready),
                Box::pin(before_resume),
                startup,
            )
            .await
    }

    /// [`boot`](Self::boot) with its callbacks shared by the tasks it spawns.
    fn boot_with(
        self: Arc<Self>,
        hooks: BootHooks,
        before_ready: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
        before_resume: std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>,
        startup: Startup,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>> {
        // In a task of its own (F17 of the second lab-lifecycle review): a
        // caller that is dropped part-way would otherwise leave `Starting`
        // set, and a hypervisor and helpers that nothing owns. The boot runs
        // to its end instead, and an abandoned one is stopped again.
        Box::pin(super::machine::finish_start(move |abandoned| async move {
            self.boot_inner(hooks, before_ready, before_resume, startup)
                .await?;
            if abandoned.get() {
                tracing::info!("{}: its start was abandoned, stopping it", self.cfg.name);
                self.stop_ladder(true).await?;
                bail!("{}: its start was abandoned", self.cfg.name);
            }
            Ok(())
        }))
    }

    fn check_apple_smc_osk(&self) -> Result<()> {
        if self.template().resolved.apple_smc {
            anyhow::ensure!(
                (self.host_config)()?.apple.smc_osk.is_some(),
                crate::config::host::APPLE_SMC_OSK_REQUIRED
            );
        }
        Ok(())
    }

    async fn boot_inner(
        self: &Arc<Self>,
        hooks: BootHooks,
        before_ready: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
        before_resume: std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>,
        startup: Startup,
    ) -> Result<()> {
        {
            let _snapshot = super::machine::snapshot_guard(&self.snapshot_gate, &self.cfg.name)?;
            let mut st = self.state.write().await;
            if *st != PowerState::Stopped {
                bail!("{} is {:?}", self.cfg.name, *st);
            }
            *st = PowerState::Starting;
        }
        let lease = crate::wsl::hold::Lease::take().await;
        *self.wsl.lock_recover() = lease;
        *self.stop_requested.write().await = false;

        // Snapshot the template parts for the whole start sequence (a deferred
        // pull can't swap them mid-boot under us).
        let t = self.template();
        let run = async {
            // Before anything is created or spawned, and before the checks
            // of the host: a folder that cannot be built is refused the same
            // way on every host. This is the one place that finds it.
            let media = self.media_images().await?;
            self.check_apple_smc_osk()?;
            // QEMU runs no machine (phase 3d C16): a setting that names it
            // is refused here as validation refused it.
            let why = crate::config::hypervisor::qemu_refusals(
                model::MachineCfg::Vm(&self.cfg),
                &self.selection(),
            );
            if !why.is_empty() {
                bail!("{}", why.join("\n"));
            }
            // A deferred pull binds its template's hardware after the lab
            // builder checked the placeholder, so vmlab-hv's refusals are
            // asked again of what this start will run (§22).
            let host = (self.host_facts)();
            let why = crate::config::hypervisor::vmlab_refusals(
                model::MachineCfg::Vm(&self.cfg),
                &host,
                Some(&t.resolved),
            );
            if !why.is_empty() {
                bail!("{}", why.join("\n"));
            }
            // The same for the shares of a lab of a client: only the template
            // says what guest this is.
            crate::config::validate::check_server_shares(
                &self.cfg,
                t.resolved.guest_os,
                &self.share_hosts,
            )?;
            // The refusals above vouch for the arch and for KVM: an x86
            // guest runs under KVM, and an aarch64 or riscv64 guest on
            // vmlab-hv's emulator, which KVM has no part in (phases 3d and
            // 3b). Decided before anything is created or spawned.
            let accel = qemu::Accel::for_guest(&t.resolved.arch);
            std::fs::create_dir_all(&self.dirs.run)?;
            std::fs::create_dir_all(&self.dirs.logs)?;
            self.ensure_disks().await?;
            remove_stale_restore_snapshots(&self.all_disk_paths()).await?;

            // A profile's `secure_boot_capable` boots the secure-boot build
            // with secure boot off, but an existing store last booted by the
            // plain build keeps it: a new CODE image changes what the TPM
            // measures. Settled before the firmware lookup and the launch,
            // which both read it.
            let record = self.dirs.ovmf_vars_boot();
            let last = super::vars_boot::read(&record)?;
            let store_exists = self.dirs.ovmf_vars().exists();
            let t = if t.resolved.secure_boot_firmware
                && !t.resolved.secure_boot
                && super::vars_boot::keeps_plain_build(store_exists, last)
            {
                let mut plain = TemplateParts::clone(&t);
                plain.resolved.secure_boot_firmware = false;
                Arc::new(plain)
            } else {
                Arc::clone(&t)
            };
            // The window device needs Secure Boot off (apps console D9),
            // and a store that still enforces it is not one vmlab replaces.
            // A declared device refuses the start; one the profile gave by
            // default (AC11) is left off, and the broker refuses `console`.
            let window_device_refused = t.resolved.window_device.is_some()
                && match super::vars_boot::window_device_refusal(
                    &self.cfg.name,
                    &self.dirs.ovmf_vars(),
                    store_exists,
                    t.resolved.secure_boot_firmware,
                    last,
                ) {
                    Some(why) if self.cfg.window_device == Some(true) => bail!("{why}"),
                    Some(_) => {
                        tracing::warn!(
                            "{}: starting without the window device of the apps console: its \
                             UEFI variable store was booted with Secure Boot on and still \
                             enforces it; `vmlab app run` refuses this machine until Secure \
                             Boot is off in it",
                            self.cfg.name
                        );
                        true
                    }
                    None => false,
                };
            self.window_device_off
                .store(window_device_refused, std::sync::atomic::Ordering::Relaxed);
            let t = if window_device_refused {
                let mut off = TemplateParts::clone(&t);
                off.resolved.window_device = None;
                Arc::new(off)
            } else {
                t
            };

            // Per-VM writable OVMF VARS from the firmware template — copied
            // once, at the VM's first start; an existing copy is never
            // replaced, so a VM keeps its enrolled keys and boot entries.
            // Beside it goes how this start boots it. A start without
            // secure boot says so before the store exists or the guest
            // runs; one with it only once the store is in place, so no
            // order of failures leaves a record vouching for a store it
            // never saw.
            let firmware = self.uefi_firmware(&t)?;
            if let Some(fw) = &firmware {
                let boot = super::vars_boot::LastBoot::of(
                    t.resolved.secure_boot,
                    t.resolved.secure_boot_firmware,
                );
                // The secure-boot build without secure boot keeps an existing
                // store as SMM-only flash, as a secure-boot start does: a
                // store enrolled under secure boot keeps its record, and so
                // stays one secure boot may start on again.
                let still_protected = boot == super::vars_boot::LastBoot::Setup
                    && store_exists
                    && last == Some(super::vars_boot::LastBoot::Secure);
                if boot != super::vars_boot::LastBoot::Secure && !still_protected {
                    super::vars_boot::write(&record, boot)?;
                }
                let store = self.dirs.ovmf_vars();
                if !store.exists() {
                    use std::os::unix::fs::PermissionsExt;

                    // Keep failed copies off the path used to detect an existing store.
                    let staged = tempfile::NamedTempFile::new_in(&self.dirs.local)
                        .context("staging OVMF VARS template")?;
                    vmlab_disk::shared::copy(&fw.vars_template, staged.path())
                        .context("copying OVMF VARS template")?;
                    let file = staged.as_file();
                    let mut permissions = file
                        .metadata()
                        .context("reading staged OVMF VARS permissions")?
                        .permissions();
                    permissions.set_mode(permissions.mode() | 0o200);
                    file.set_permissions(permissions)
                        .context("making staged OVMF VARS owner-writable")?;
                    staged.persist_noclobber(&store).with_context(|| {
                        format!("publishing OVMF VARS store {}", store.display())
                    })?;
                }
                if boot == super::vars_boot::LastBoot::Secure {
                    super::vars_boot::write(&record, boot)?;
                }
            }

            if t.resolved.tpm {
                let swtpm = self
                    .emulator()
                    .start_tpm(
                        &self.cfg.name,
                        &self.dirs.tpm_state(),
                        &self.dirs.tpm_sock(),
                        &self.dirs.logs.join("swtpm.log"),
                    )
                    .await?;
                *self.swtpm.lock().await = Some(swtpm);
            }

            if accel == qemu::Accel::Kvm
                && t.resolved.nested
                && let Some(problem) = qemu::host_nested_problem()
            {
                tracing::warn!("{}: {problem}", self.cfg.name);
            }
            // virtiofsd daemons must be listening before the hypervisor
            // spawns (its vhost-user devices connect at startup).
            let vfs_devices = self.start_virtiofsds().await?;

            let (nic_specs, nic_fds) = self.nic_specs().await?;
            let render = self.render_plan(&t)?;
            let keep = self.hold_gpu_awake(&render).await;
            *self.keepawake.lock_recover() = keep;
            if let Some(dir) = &render.shader_cache {
                qemu::hostgpu::make_shader_cache(dir)
                    .with_context(|| format!("making the shader cache {}", dir.display()))?;
            }
            if let Some(dir) = &render.vk_layer {
                qemu::vk_layer::install(dir).with_context(|| {
                    format!("{}: installing the Vulkan PCI-filter layer", self.cfg.name)
                })?;
            }
            // The selected hypervisor's configured binary.
            let emulator = self.hv.emulator_binary(&t.resolved.arch);
            let tsc_hz = self.pinned_tsc_hz(&t, accel, &emulator).await?;
            let machine = super::hypervisor::Launch::Vm {
                lab: self.lab.clone(),
                resolved: Box::new(t.resolved.clone()),
                paths: Box::new(self.build_paths(
                    &t,
                    firmware.as_ref(),
                    nic_specs,
                    vfs_devices,
                    (&render, tsc_hz),
                    media,
                )?),
                accel,
            };
            // The machine answers control shortly after spawn (-S leaves CPUs
            // paused); the hypervisor returns once it does.
            let super::hypervisor::Running { proc, control } = self
                .emulator()
                .start_emulator(super::hypervisor::LaunchSpec {
                    ksm: self.cfg.ksm,
                    label: format!("vmlab-hv:{}", self.cfg.name),
                    machine,
                    env: render.env,
                    log: self.dirs.hypervisor_log(self.hypervisor()),
                    control_sock: self.dirs.control_sock(self.hypervisor()),
                    fds: nic_fds,
                    channels: super::hypervisor::GuestChannels {
                        agent: self.dirs.agent_sock(),
                        ctl: None,
                    },
                })
                .await?;
            *self.qemu.lock().await = Some(proc.clone());
            self.resets
                .lock_recover()
                .new_run(control.guest_resets().map(|resets| resets.subscribe()));

            // The paused window (D20): QEMU is up, its VNC socket answers,
            // and no guest instruction has run. Whatever must catch the
            // first frame attaches here, then the CPUs go.
            before_resume.await?;
            // A start for an online restore leaves the CPUs where they are:
            // the load decides what the guest runs (snapshots N4, N17).
            if startup == Startup::Run {
                control.resume().await?;
            }
            *self.control.lock().await = Some(control.clone());

            Ok::<_, anyhow::Error>((proc, control))
        };

        let (proc, control) = match run.await {
            Ok(v) => v,
            Err(e) => {
                self.teardown().await;
                *self.state.write().await = PowerState::Stopped;
                self.wsl.lock_recover().take();
                return Err(e);
            }
        };

        *self.state.write().await = PowerState::Running;
        *self.wake_cause.lock_recover() = None;

        // Sleep watch: the guest suspending to RAM leaves QEMU alive and the
        // guest unreachable, which is neither Running nor Stopped — so it gets
        // its own state, and a VM that declares `prevent_sleep` is woken on
        // the spot. Only Running and Suspended trade places here: a guest
        // that sleeps while the stop ladder has it stays Stopping.
        if let Some(asleep) = control.sleep_watch() {
            let on_sleep = hooks.on_sleep.clone();
            tokio::spawn(Arc::clone(self).watch_sleep(asleep, move |change| on_sleep(change)));
        }

        // In-place resets: the machine runs on and the guest boots again
        // behind sockets that stayed open (PRD §22).
        if let Some(resets) = control.reset_watch() {
            tokio::spawn(Arc::clone(self).watch_resets(resets));
        }

        // Exit monitor: classify why QEMU ended (PRD §8.1 stop reasons).
        let me = self.clone();
        let exit_hooks = hooks.clone();
        tokio::spawn(async move {
            let status = proc
                .wait_exit(Duration::from_secs(60 * 60 * 24 * 365))
                .await
                .unwrap_or_else(|_| "unknown".to_string());
            let on_exit = exit_hooks.on_exit;
            let reason = super::hypervisor::classify_exit(
                *me.stop_requested.read().await,
                control.guest_shutdown(),
                &status,
            );
            me.teardown().await;
            *me.state.write().await = PowerState::Stopped;
            me.wsl.lock_recover().take();
            *me.agent_up.write().await = false;
            *me.ready.write().await = false;
            on_exit(reason, status);
        });

        // Readiness poller: the vmlab-agent answering its handshake makes the
        // VM "agent up" (PRD §2, §7.4). When the template has no pending
        // first-boot provision, agent-up is also full readiness, so set both
        // and fire on_ready. Otherwise leave `ready` for the orchestration
        // layer to flip once the first-boot provision completes.
        //
        // Between the two, `before_ready` runs whatever the lab owes this boot
        // first — the agent refresh a deferred `up` or `vm start` left to the
        // handshake (§19.4). It restarts the agent, so a machine reported
        // ready before it finished would hand callers a channel about to
        // close. The lab owes nothing for most machines and returns at once;
        // where it does, it returns success or failure, bounded, so the
        // machine always ends ready.
        let me = self.clone();
        let on_ready = hooks.on_ready;
        tokio::spawn(async move {
            let defer_ready = me.first_boot_pending();
            loop {
                match me.power_state().await {
                    PowerState::Running => {}
                    // Asleep before it ever answered: keep waiting, since
                    // the machine is still up and will answer once woken.
                    PowerState::Suspended => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                    _ => return,
                }
                if me.agent_probe().await {
                    *me.agent_up.write().await = true;
                    if !defer_ready {
                        before_ready.await;
                        // Stopped while the lab was busy: the exit monitor
                        // has already cleared readiness, and must win.
                        if !matches!(
                            me.power_state().await,
                            PowerState::Running | PowerState::Suspended
                        ) {
                            return;
                        }
                        *me.ready.write().await = true;
                        on_ready();
                    }
                    return;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });

        Ok(())
    }

    /// Follow the guest's in-place resets for the life of this run (see
    /// [`Control::reset_watch`]). A reset is one run going on, as QEMU's is
    /// to the lab: no stop, no second `ready`. But the guest behind the
    /// sockets has booted again, so each reset drops the agent connection —
    /// the next use re-handshakes with the new agent — and readiness with
    /// it, and readiness comes back once that agent answers. A machine that
    /// was not ready yet (still booting, or a first-boot provision running)
    /// gets back its agent and nothing more: whoever owed it readiness still
    /// does. Ends when the run's control channel goes.
    async fn watch_resets(self: Arc<Self>, mut resets: tokio::sync::watch::Receiver<u64>) {
        if *resets.borrow() != 0 {
            resets.mark_changed();
        }
        // Readiness a reset took away, kept across a second reset that comes
        // before the agent answers.
        let mut owed = false;
        while resets.changed().await.is_ok() {
            resets.borrow_and_update();
            owed |= std::mem::replace(&mut *self.ready.write().await, false);
            *self.agent_up.write().await = false;
            self.drop_agent().await;
            tracing::info!(
                "{}: the guest reset itself; waiting for its agent again",
                self.cfg.name
            );
            loop {
                if !matches!(
                    self.power_state().await,
                    PowerState::Running | PowerState::Suspended
                ) {
                    return;
                }
                // Another reset before the agent answered starts over.
                if resets.has_changed().unwrap_or(true) {
                    break;
                }
                if self.agent_probe().await {
                    let mut agent_up = self.agent_up.write().await;
                    let mut ready = self.ready.write().await;
                    if resets.has_changed().unwrap_or(true) {
                        break;
                    }
                    *agent_up = true;
                    if std::mem::take(&mut owed) {
                        *ready = true;
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }

    /// Follow the guest's sleep transitions for the life of this run (see
    /// [`Control::sleep_watch`]). Ends when the run's control channel goes,
    /// which is what closes the watch.
    ///
    /// Holds no handle on the control channel itself: a wake goes through
    /// the one the machine holds, which teardown clears — holding a clone
    /// here would keep the watch's sender, and so this task, alive forever.
    async fn watch_sleep(
        self: Arc<Self>,
        mut asleep: tokio::sync::watch::Receiver<bool>,
        on_sleep: impl Fn(SleepChange) + Send + Sync + 'static,
    ) {
        // A guest that slept between the resume and the subscribe.
        let mut now = *asleep.borrow_and_update();
        loop {
            // The agent slot hears first: a connect that already passed the
            // power-state check must not take the sleeping guest's silence
            // for a dead connection (see `AgentSlot::note_sleep`).
            self.agent.note_sleep(now).await;
            if now {
                {
                    let mut st = self.state.write().await;
                    if *st == PowerState::Running {
                        *st = PowerState::Suspended;
                        drop(st);
                        let prevent_sleep = self.cfg.prevent_sleep;
                        on_sleep(SleepChange::Suspended { prevent_sleep });
                        if prevent_sleep {
                            *self.wake_cause.lock_recover() = Some(WakeCause::PreventSleep);
                            let control = self.control.lock().await.clone();
                            if let Some(control) = control
                                && let Err(e) = control.wakeup().await
                            {
                                tracing::warn!(
                                    "{}: the guest went to sleep and could not be woken \
                                     (prevent_sleep): {e:#}",
                                    self.cfg.name
                                );
                            }
                        }
                    }
                }
            } else {
                let cause = self
                    .wake_cause
                    .lock_recover()
                    .take()
                    .unwrap_or(WakeCause::Guest);
                let mut st = self.state.write().await;
                if *st == PowerState::Suspended {
                    *st = PowerState::Running;
                    drop(st);
                    on_sleep(SleepChange::Woken(cause));
                }
            }
            if asleep.changed().await.is_err() {
                return;
            }
            now = *asleep.borrow_and_update();
        }
    }

    /// Wake a sleeping guest and wait until it reports itself running.
    /// `cause` is what `vm.woken` will say. A no-op on a guest that is not
    /// asleep — including one a wake already in flight got to first.
    async fn wake(&self, cause: WakeCause) -> Result<()> {
        if self.power_state().await != PowerState::Suspended {
            return Ok(());
        }
        let control = self
            .control
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("{}: not running", self.cfg.name))?;
        *self.wake_cause.lock_recover() = Some(cause);
        if let Err(e) = control.wakeup().await
            && self.power_state().await == PowerState::Suspended
        {
            return Err(e.context(format!("waking {}", self.cfg.name)));
        }
        super::machine::Machine::wait_state(self, PowerState::Running, WAKE_SETTLE)
            .await
            .with_context(|| format!("{} did not wake from suspend", self.cfg.name))
    }

    async fn teardown(&self) {
        if let Some(tpm) = self.swtpm.lock().await.take() {
            tpm.kill().await;
        }
        // virtiofsd usually exits on its own once QEMU disconnects; kill
        // covers daemons that never got a connection (failed start).
        for proc in self.virtiofsd.lock().await.drain(..) {
            if proc.is_running() {
                proc.kill().await;
            }
        }
        self.virtiofs_mounts.lock().await.clear();
        self.usb.lock().await.clear();
        *self.snapshot_refusal.lock().expect("refusal lock") = None;
        // RAII: dropping tap attachments detaches their switch ports and
        // XDP state; with QEMU gone, the kernel then destroys the taps.
        self.nic_attachments.lock().await.clear();
        *self.control.lock().await = None;
        self.drop_agent().await;
        *self.qemu.lock().await = None;
    }

    /// What this machine's stop plan is made from, read now.
    async fn stop_facts(&self, force: bool) -> super::stop_plan::StopFacts {
        let t = self.template();
        super::stop_plan::StopFacts {
            force,
            agent_channel: t.resolved.agent_transport.has_channel(),
            // The readiness poller sets the flag up to a second after the
            // agent's first handshake. A caller that handshook itself (a
            // template build's verification) can stop the machine in that
            // second: the handshake recorded on the slot counts too, or the
            // plan has no agent rung for a build template, which records no
            // sealed agent, and a board without ACPI goes to the quit rung.
            agent_answered: self.agent_up_flag().await || self.agent.answered_version().is_some(),
            agent_sealed: t.agent_version.is_some(),
            acpi_shutdown: t.resolved.acpi_shutdown,
            ready_timeout: super::machine::Machine::ready_timeout(self),
        }
    }

    /// Graceful stop ladder (PRD §7.2): guest-agent shutdown → ACPI
    /// powerdown → emulator quit → hard kill, each with a timeout. Which
    /// rungs, and how long each waits, is [`super::stop_plan`]'s. Returns the
    /// rung that ended the process, or `None` when it was already stopped.
    pub(crate) async fn stop_ladder(&self, force: bool) -> Result<Option<super::stop_plan::Rung>> {
        use super::stop_plan::{Rung, plan_stop};
        let proc = { self.qemu.lock().await.clone() };
        let Some(proc) = proc else {
            return Ok(None); // already stopped
        };
        // A sleeping guest answers neither the agent nor ACPI, so a graceful
        // stop wakes it first. Failing to is not fatal: the kill still works.
        if !force && let Err(e) = self.wake(WakeCause::Stop).await {
            tracing::warn!("{e:#}");
        }
        let plan = plan_stop(&self.stop_facts(force).await);
        *self.stop_requested.write().await = true;
        *self.state.write().await = PowerState::Stopping;
        let began = std::time::Instant::now();

        // The handle is taken out of the lock first: the exit monitor's
        // teardown clears `control`, so a guard held across a wait below
        // would keep the machine from ever settling at Stopped.
        let control = self.control.lock().await.clone();
        let mut stopped_at = None;
        for rung in plan {
            let ended = match rung {
                // The state is already Stopping, so `agent()`'s Running gate
                // can't be used, and the readiness poller has stopped looking:
                // the ladder dials the agent itself, until it answers or the
                // guest powers off on its own.
                Rung::Agent {
                    answer_within,
                    exit_within,
                } => match self.agent_for_stop(proc.as_ref(), answer_within).await {
                    Some(agent) => {
                        agent
                            .shutdown_guest(
                                super::vm_agent::ShutdownMode::Powerdown,
                                Duration::from_secs(5),
                            )
                            .await
                            .is_ok()
                            && proc.wait_exit(exit_within).await.is_ok()
                    }
                    None => !proc.is_running(),
                },
                // Delivery succeeding says nothing about the guest acting on
                // it — a guest with no ACPI daemon, or one sitting at a
                // "really shut down?" dialog, ignores it entirely.
                Rung::Acpi { exit_within } => match &control {
                    Some(control) => {
                        let _ = control.powerdown().await;
                        proc.wait_exit(exit_within).await.is_ok()
                    }
                    None => false,
                },
                // The guest is not shut down, but QEMU flushes its block
                // caches on the way out; a SIGKILL drops the qcow2 metadata it
                // still holds, and the disk then reads as empty or unbootable.
                // A guest that halts at "It's now safe to turn off your
                // computer" (Windows 9x, DOS) ends every graceful stop here.
                Rung::Quit { exit_within } => match &control {
                    Some(control) => {
                        tracing::warn!(
                            "{}: guest ignored shutdown, quitting the emulator",
                            self.cfg.name
                        );
                        let _ = control.quit().await;
                        proc.wait_exit(exit_within).await.is_ok()
                    }
                    None => false,
                },
                Rung::Kill => {
                    if !force {
                        tracing::warn!("{}: graceful stop timed out, killing", self.cfg.name);
                    }
                    if proc.is_running() {
                        self.usb_return_before_kill(control.as_deref()).await;
                    }
                    proc.kill().await;
                    let _ = proc.wait_exit(Duration::from_secs(10)).await;
                    true
                }
            };
            if ended {
                tracing::info!(
                    "{}: stopped at the {} rung after {:.1}s",
                    self.cfg.name,
                    rung.name(),
                    began.elapsed().as_secs_f64()
                );
                stopped_at = Some(rung);
                break;
            }
        }
        self.settle_stopped(STOP_SETTLE).await?;
        Ok(stopped_at)
    }

    /// Hand every host USB device this machine holds back to the host while
    /// the hypervisor still runs (PRD §5.2.1: a stop releases everything it
    /// held). The hypervisor returns a device to its host driver when it
    /// drops the backend. A killed process drops nothing: the kernel releases
    /// the claims on close and binds no driver, and the host then has a
    /// device it cannot use until a replug. So the kill rung asks for each
    /// detach first, within [`USB_KILL_DETACH_WAIT`] for the lock and all
    /// detaches. The tracking is `teardown`'s.
    async fn usb_return_before_kill(&self, control: Option<&dyn Control>) {
        let deadline = tokio::time::Instant::now() + USB_KILL_DETACH_WAIT;
        let held = match tokio::time::timeout_at(deadline, self.usb.lock()).await {
            Ok(attached) => attached.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>(),
            Err(_) => {
                tracing::warn!(
                    "{}: a USB operation is still pending before the kill; attached devices \
                     may have no host driver until they are replugged",
                    self.cfg.name
                );
                return;
            }
        };
        if held.is_empty() {
            return;
        }
        let hotplug = control.and_then(|c| c.hotplug());
        for a in held {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let outcome = match &hotplug {
                // The outer limit covers a hypervisor that does not answer
                // the command at all. The inner one covers the event.
                Some(hotplug) => {
                    match tokio::time::timeout(left, hotplug.detach(&a.qdev_id, left)).await {
                        Ok(outcome) => outcome,
                        Err(_) => Err(anyhow!("the hypervisor did not answer in time")),
                    }
                }
                None => Err(anyhow!("the hypervisor has no hot-plug control")),
            };
            if let Err(e) = outcome {
                tracing::warn!(
                    "{}: {} was not detached before the kill ({e:#}); it may have no host \
                     driver until it is replugged",
                    self.cfg.name,
                    a.device.describe()
                );
            }
        }
    }

    /// The agent the stop ladder's first rung asks, dialled until it answers
    /// or `within` runs out — one attempt when `within` is zero. When the
    /// time is up, the connection of an agent that is only slow to answer:
    /// its ping went unanswered but its channel is open, as on an emulated
    /// guest busy with its first boot on a loaded host (card #1577), and it
    /// reads the shutdown when it catches up. `None` when there is no such
    /// connection, or as soon as the guest has powered off by itself.
    async fn agent_for_stop(
        &self,
        proc: &dyn Process,
        within: Duration,
    ) -> Option<super::vm_agent::AgentHandle> {
        let deadline = tokio::time::Instant::now() + within;
        let sock = self.dirs.agent_sock();
        loop {
            if self.agent.probe(&sock).await
                && let Some(agent) = self.agent.cached().await
            {
                return Some(agent);
            }
            if tokio::time::Instant::now() >= deadline {
                if self.agent.replacing() {
                    return None;
                }
                let slow = self.agent.cached().await.filter(|agent| agent.is_open());
                if slow.is_some() {
                    tracing::info!(
                        "{}: the agent did not answer its ping; asking it to shut down on its \
                         open connection",
                        self.cfg.name
                    );
                }
                return slow;
            }
            // Doubles as the pause between attempts.
            if proc.wait_exit(Duration::from_secs(1)).await.is_ok() {
                return None;
            }
        }
    }

    /// Wait for the exit monitor to settle the power state — the interface's
    /// one implementation, reached explicitly because the inherent method that
    /// used to shadow it is gone.
    async fn settle_stopped(&self, timeout: Duration) -> Result<()> {
        super::machine::Machine::wait_state(self, PowerState::Stopped, timeout).await
    }

    // ---- snapshots (PRD §7.3) ---------------------------------------------

    /// Take a snapshot; returns whether it was online (running) or offline.
    async fn take_snapshot(
        &self,
        name: &str,
    ) -> Result<bool, super::machine::SnapshotCaptureError> {
        use super::machine::SnapshotCaptureError::Attempted;

        validate_snapshot_name(name)?;
        let guard = super::machine::snapshot_guard(&self.snapshot_gate, &self.cfg.name)?;
        match self.power_state().await {
            PowerState::Running => {
                drop(guard);
                if let Some(why) = self.online_snapshot_refusal().await {
                    return Err(anyhow!("{why}").into());
                }
                // See `usb::snapshot_refusal` for why, and PRD §5.2.1.
                let attached = self.usb_attached().await;
                if !attached.is_empty() {
                    return Err(
                        anyhow!(crate::usb::snapshot_refusal(&self.cfg.name, &attached)).into(),
                    );
                }
                let snapshots = self.capability(|c| c.snapshots()).await?;
                let nodes = disk_nodes(self.all_disk_paths().len());
                let refs: Vec<&str> = nodes.iter().map(String::as_str).collect();
                snapshots
                    .save(name, "disk0", &refs)
                    .await
                    .map_err(super::machine::SnapshotCaptureError::of_save)?;
                self.keep_boot_logo(name);
                Ok(true)
            }
            PowerState::Stopped => {
                let disks = self.all_disk_paths();
                // The disks are made at the first start, so before it there
                // is nothing to capture, and nothing was written.
                if let Some(missing) = disks.iter().find(|disk| !disk.exists()) {
                    return Err(anyhow!(
                        "{}: no disk {} yet — the VM has never started",
                        self.cfg.name,
                        missing.display()
                    )
                    .into());
                }
                let state = self.dirs.firmware_state();
                let snap = name.to_owned();
                super::machine::finish_offline_snapshot(guard, async move {
                    // Read-only, so what it refuses is no attempt: a pending
                    // entry would ask for a delete, and the delete of a name
                    // a disk already holds removes that older snapshot.
                    if let Err(refusal) = refuse_held_name(&disks, &snap).await {
                        return Ok(Err(refusal));
                    }
                    capture_offline(&disks, &state, &snap).await.map(Ok)
                })
                .await
                .map_err(Attempted)??;
                self.keep_boot_logo(name);
                Ok(false)
            }
            // Capturing must not change the guest, and waking it would.
            PowerState::Suspended => Err(super::machine::suspended_error(&self.cfg.name).into()),
            other => {
                Err(anyhow!("{} is {:?} — wait for it to settle", self.cfg.name, other).into())
            }
        }
    }

    /// The rewind of [`Machine::restore`](super::machine::Machine::restore)
    /// up to the load, with `hold` leaving an online load paused.
    async fn restore_with(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        snap: &str,
        online: bool,
        hold: bool,
    ) -> Result<()> {
        // Refused before anything moves: a load the virtiofs devices cannot
        // take fails after the disks have been rewound.
        if online && let Some(why) = self.online_snapshot_refusal().await {
            bail!("{why}");
        }
        // The boot logo is a firmware input the snapshot holds by digest, so
        // a machine running another one cannot load it (card #2887): it is
        // stopped, and started again on the snapshot's for the load.
        let logo = self.restored_boot_logo(snap);
        if online
            && let Some((kind, logo)) = &logo
            && self.power_state().await != PowerState::Stopped
            && self.runs_another_boot_logo(*kind, logo.as_deref())
        {
            self.stop_ladder(true).await?;
            self.settle_stopped(Duration::from_secs(60))
                .await
                .with_context(|| format!("{} did not stop for restore", self.cfg.name))?;
        }
        // A stopped VM is started for the load through the normal start, so
        // the NIC wiring and the lifecycle events stay in one place, but
        // quiescent: its CPUs stay paused until the load has replaced what
        // they would run, so no guest boots from the present disks and goes
        // on the lab network first (snapshots N4, snapshots-2 N17).
        let fresh = online && self.power_state().await == PowerState::Stopped;
        if online && let Some((kind, logo)) = &logo {
            self.pin_boot_logo(*kind, logo.as_deref())?;
        }
        if fresh {
            Arc::clone(&self)
                .launch(Arc::clone(&lab), None, Startup::Quiescent)
                .await?;
        }
        let loaded = self.load_snapshot(snap, online, hold, fresh).await;
        if !online
            && loaded.is_ok()
            && let Some((kind, logo)) = &logo
        {
            self.pin_boot_logo(*kind, logo.as_deref())?;
        }
        if fresh && let Err(error) = loaded {
            // It was stopped, and the guest it was started for never ran:
            // it goes back to stopped rather than boot the present disks.
            let stopped = self.stop_ladder(true).await;
            return Err(error.context(format!(
                "{}: started paused for the load and stopped again: {stopped:?}",
                self.cfg.name
            )));
        }
        loaded
    }

    /// [`Machine::start`](super::machine::Machine::start), and the start an
    /// online restore of a stopped VM makes with `startup` quiescent: the
    /// same NIC wiring and lifecycle events, the CPUs left paused.
    async fn launch(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        output: Option<&crate::scripting::OutputSink>,
        startup: Startup,
    ) -> Result<()> {
        match self.power_state().await {
            PowerState::Stopped => {}
            // Starting a sleeping machine means waking it: QEMU is already
            // running it, and a second one would fight it for the disks.
            PowerState::Suspended => return self.wake(WakeCause::Start).await,
            _ => return Ok(()),
        }
        // Safety net for paths that don't pull explicitly (restore, Jarrah):
        // a no-op unless this VM's template download is still pending.
        lab.ensure_pulled(&self.cfg.name).await?;
        self.check_gpu_ram(output).await?;
        let selection = self.pinned_selection.get_or_init(|| self.selection());
        let migrating = selection.source == SelectionSource::QemuMigration;
        if migrating {
            self.check_host_config()?;
        }
        lab.record_hypervisor(&self.cfg.name, selection.kind, migrating, output)
            .await?;
        self.warn_unsteady_tsc(output).await;
        if !self.cfg.shares.is_empty() {
            lab.ensure_shares().await;
        }
        let events = lab.events().clone();
        events.emit("vm.starting", serde_json::json!({"vm": self.cfg.name}));
        let mut hook = super::boot_clock::lab_hook(&self.cfg.name, self.cfg.clock, events.clone());
        let hw = &self.template().resolved;
        if super::macos_network::needed(hw.board, hw.profile.as_deref(), self.cfg.nics.len()) {
            hook = super::macos_network::after(hook, self.cfg.name.clone());
        }
        self.agent.set_handshake_hook(hook);

        // The host speaks first on COM1 only to an agent sealed before
        // guest-first, so only where the template records an agent.
        self.agent
            .arm_fallback_hello(lab.fallback_hello() && self.template().agent_version.is_some());

        std::fs::create_dir_all(&self.dirs.run)?;
        let attachments = lab.attach_nics(&*self).await?;
        self.set_nic_attachments(attachments).await;

        let events_exit = events.clone();
        let vm_name = self.cfg.name.clone();
        let vm_name2 = self.cfg.name.clone();
        let ready_lab = Arc::clone(&lab);
        let gate_lab = Arc::clone(&lab);
        let gate_name = self.cfg.name.clone();
        let resume_lab = Arc::clone(&lab);
        let resume_name = self.cfg.name.clone();
        self.boot_hooked(
            move |reason, status| {
                let payload =
                    serde_json::json!({"vm": vm_name, "reason": reason, "status": status});
                match reason {
                    StopReason::Crashed => {
                        events_exit.emit("vm.crashed", payload.clone());
                        events_exit.emit("vm.stopped", payload);
                    }
                    _ => events_exit.emit("vm.stopped", payload),
                }
            },
            move || {
                events.emit("vm.ready", serde_json::json!({"vm": vm_name2}));
                // Forwards target the VM's lease; install them once it is
                // ready, as a container does.
                let lab = Arc::clone(&ready_lab);
                let n = vm_name2.clone();
                tokio::spawn(async move { lab.machine_ready(&n).await });
            },
            async move { gate_lab.before_ready(&gate_name).await },
            async move { resume_lab.before_resume(&resume_name).await },
            sleep_events(lab.events().clone(), self.cfg.name.clone()),
            startup,
        )
        .await
    }

    /// Restore must do the right thing (PRD §7.3): online snapshots resume
    /// running exactly where they were; offline snapshots leave the VM off.
    /// `was_online` comes from the recorded power state at capture. `hold`
    /// leaves an online load paused, for a lab-wide restore that lets every
    /// machine run only once the last one is loaded
    /// ([`Machine::resume_restored`](super::machine::Machine::resume_restored)).
    /// An online load needs a running hypervisor; `fresh` says the caller
    /// started it paused for this load, so a failed load does not let its
    /// CPUs run the present disks: the caller stops it.
    async fn load_snapshot(
        self: &Arc<Self>,
        name: &str,
        was_online: bool,
        hold: bool,
        fresh: bool,
    ) -> Result<()> {
        if was_online {
            // QEMU loads a snapshot into a running machine; one that is
            // asleep is woken first, and the snapshot decides what it runs.
            self.wake(WakeCause::Restore).await?;
            let snapshots = self.capability(|c| c.snapshots()).await?;
            let control = self.running_control().await?;
            let nodes = disk_nodes(self.all_disk_paths().len());
            let refs: Vec<&str> = nodes.iter().map(String::as_str).collect();
            // Connecting during the pause can reuse the pre-restore agent
            // or start a handshake on a guest that cannot answer yet.
            self.agent
                .rewind(control.pause(), async {
                    if let Err(error) = snapshots.load(name, "disk0", &refs).await {
                        if fresh {
                            return Err(error);
                        }
                        // A failed load must not strand a running VM.
                        let resume = control.resume().await;
                        return Err(
                            error.context(format!("snapshot load failed, resume: {resume:?}"))
                        );
                    }
                    if hold {
                        return Ok(());
                    }
                    control.resume().await
                })
                .await
        } else {
            let guard = super::machine::snapshot_guard(&self.snapshot_gate, &self.cfg.name)?;
            let vm = Arc::clone(self);
            let name = name.to_owned();
            super::machine::finish_offline_snapshot(guard, async move {
                let state = vm.dirs.firmware_state();
                restore_offline(&vm.all_disk_paths(), &state, &name, async {
                    if vm.power_state().await != PowerState::Stopped {
                        vm.stop_ladder(false).await?;
                        vm.settle_stopped(Duration::from_secs(60))
                            .await
                            .with_context(|| format!("{} did not stop for restore", vm.cfg.name))?;
                    }
                    Ok(())
                })
                .await
            })
            .await
        }
    }

    async fn drop_snapshot(&self, name: &str) -> Result<()> {
        let guard = super::machine::snapshot_guard(&self.snapshot_gate, &self.cfg.name)?;
        match self.power_state().await {
            // Asleep is still a live QEMU holding the disks open, so the
            // offline path's qemu-img must not touch them.
            PowerState::Running | PowerState::Suspended => {
                drop(guard);
                let snapshots = self.capability(|c| c.snapshots()).await?;
                let nodes = disk_nodes(self.all_disk_paths().len());
                let refs: Vec<&str> = nodes.iter().map(String::as_str).collect();
                let deleted = snapshots.delete(name, &refs).await;
                // An offline snapshot can be deleted while the VM runs. What
                // it held beside the disks is not in use by the emulator.
                // "No disk holds it" still leaves that state to remove: the
                // lab drops the record on that answer.
                let missing = deleted.as_ref().is_err_and(|error| {
                    error
                        .downcast_ref::<crate::proto::CommandError>()
                        .is_some_and(|error| error.code == crate::proto::ErrorCode::NotFound)
                });
                if deleted.is_ok() || missing {
                    self.dirs.firmware_state().delete(name)?;
                }
                deleted?;
            }
            PowerState::Stopped => {
                let disks = self.all_disk_paths();
                let state = self.dirs.firmware_state();
                let name = name.to_owned();
                super::machine::finish_offline_snapshot(guard, async move {
                    for disk in disks {
                        // Capture rollback may already have removed this disk's
                        // entry. Pending-intent cleanup is idempotent.
                        if disk.try_exists()?
                            && crate::template::qimg::image_info(&disk)
                                .await?
                                .snapshots
                                .iter()
                                .any(|snapshot| snapshot.name == name)
                        {
                            crate::template::qimg::snapshot_delete(&disk, &name).await?;
                        }
                    }
                    state.delete(&name)
                })
                .await?;
            }
            other => bail!("{} is {:?} — wait for it to settle", self.cfg.name, other),
        }
        Ok(())
    }
}

/// A VM uses the native display socket for both captures and input (§22).
#[async_trait::async_trait]
impl super::display::DisplayHost for VmInstance {
    fn name(&self) -> &str {
        &self.cfg.name
    }

    async fn input(&self) -> Result<Arc<dyn Input>> {
        self.capability(|c| c.input()).await
    }

    async fn frames(&self) -> Result<Arc<dyn Frames>> {
        self.capability(|c| c.frames()).await
    }

    fn vnc_sock(&self) -> PathBuf {
        self.dirs.vnc_sock()
    }

    fn stream_source(&self) -> crate::record::StreamSource {
        crate::record::StreamSource::Native(self.dirs.display_sock())
    }

    fn has_sound(&self) -> bool {
        self.cfg.audio
    }

    fn input_transport(&self) -> crate::profiles::InputTransport {
        self.template().resolved.input_transport
    }

    fn gl_display(&self) -> bool {
        self.template()
            .resolved
            .gpu
            .as_ref()
            .is_some_and(|g| g.mode.gl_display())
    }

    fn input_tap(&self) -> Arc<crate::record::InputTap> {
        self.input_tap.clone()
    }
}

#[async_trait::async_trait]
impl super::machine::Machine for VmInstance {
    async fn stop_wait(&self) -> Duration {
        if self.qemu.lock().await.is_none() {
            return Duration::ZERO;
        }
        use super::stop_plan::{plan_stop, plan_wait};
        plan_wait(&plan_stop(&self.stop_facts(false).await))
    }

    async fn set_balloon_target(&self, target_mib: u64) -> Result<()> {
        let control = self.running_control().await?;
        let balloon = control.balloon().ok_or_else(|| {
            crate::proto::CommandError::unsupported("VM has no balloon, set balloon = true")
        })?;
        let ram = self.template().resolved.memory;
        check_balloon_target(self.cfg.memory_min, ram, target_mib)?;
        balloon.set_target(target_mib).await
    }

    async fn debug_available(&self) -> bool {
        self.control
            .lock()
            .await
            .as_ref()
            .is_some_and(|control| control.debugger().is_some())
    }

    async fn debug(
        &self,
        request: vmlab_hv_proto::debug::DebugRequest,
    ) -> Result<vmlab_hv_proto::debug::DebugResponse> {
        self.running_control()
            .await?
            .debugger()
            .ok_or_else(|| {
                crate::proto::CommandError::unsupported(
                    "this machine does not provide the debug feature",
                )
            })?
            .request(request)
            .await
    }

    fn virtiofsd(&self) -> Option<crate::qemu::virtiofsd::Virtiofsd> {
        self.emulator().virtiofsd()
    }

    fn virtiofs_in_process(&self) -> bool {
        self.emulator().virtiofs_in_process()
    }

    fn as_machine(&self) -> &dyn super::machine::Machine {
        self
    }

    fn name(&self) -> &str {
        &self.cfg.name
    }

    fn kind(&self) -> super::machine::MachineKind {
        super::machine::MachineKind::Vm
    }

    fn arch(&self) -> String {
        self.template().resolved.arch.clone()
    }

    fn guest_os(&self) -> super::guest_os::GuestOs {
        self.template().resolved.guest_os
    }

    /// Resolved rather than declared: a VM naming no `profile` of its own
    /// inherits its template's (§5.2).
    fn profile(&self) -> Option<String> {
        self.template().resolved.profile.clone()
    }

    fn clock(&self) -> model::Clock {
        self.cfg.clock
    }

    fn nics(&self) -> &[model::Nic] {
        &self.cfg.nics
    }

    fn macs(&self) -> &[MacAddr] {
        &self.macs
    }

    fn logins(&self) -> Vec<model::Login> {
        model::effective_logins(&self.cfg.logins, &self.template().logins)
    }

    fn term_session_sock(&self, id: u32) -> PathBuf {
        self.dirs.term_session_sock(id)
    }

    fn nic_sock(&self, i: usize) -> PathBuf {
        self.dirs.nic_sock(i)
    }

    /// Whether this VM's NICs take pre-opened TAP descriptors, which the
    /// afxdp tap fast path needs.
    /// QEMU inherits a descriptor. vmlab-hv receives its queue descriptors
    /// over the control socket while the VM remains paused.
    /// QEMU takes a TAP for any NIC, and vmlab-hv takes TAP queues for
    /// virtio-net. vmlab-hv's emulated pc NICs (e1000, PCnet) have one queue
    /// and attach by stream socket only, so they take no TAP.
    /// A macOS guest's transitional, single-queue virtio-net takes the plain
    /// stream on vmlab-hv too (describe.rs), so it takes no TAP either.
    fn takes_tap_fds(&self) -> bool {
        let resolved = &self.template().resolved;
        // vmlab-hv's emulated aarch64 machine takes TAP queues too, served in
        // userspace: `nic_specs` hands it no vhost-net file (#1227).
        // A board's NIC (GENET, a LAN95xx) attaches by stream socket only.
        self.hypervisor() != HypervisorKind::Vmlab
            || (resolved.nic_model.starts_with("virtio-net")
                && resolved.board.is_none()
                && !crate::config::hypervisor::is_macos(resolved))
    }

    fn net_framing(&self) -> crate::net::framing::FramingMode {
        let resolved = &self.template().resolved;
        // A macOS guest's virtio-net is transitional and single-queue on
        // vmlab-hv (describe.rs): its port carries plain frames.
        if self.hypervisor() == HypervisorKind::Vmlab
            && resolved.nic_model.starts_with("virtio-net")
            && resolved.board.is_none()
            && !crate::config::hypervisor::is_macos(resolved)
        {
            crate::net::framing::FramingMode::Vnet {
                queue_pairs: crate::net::framing::queue_pairs(resolved.cpus),
            }
        } else {
            crate::net::framing::FramingMode::Raw
        }
    }

    fn hypervisor(&self) -> HypervisorKind {
        self.selection().kind
    }

    fn hypervisor_fallback(&self) -> Option<String> {
        self.selection().fallback_reason
    }

    fn description_digest(&self) -> Option<String> {
        let hv = HypervisorKind::Vmlab;
        (self.hypervisor() == hv)
            .then(|| super::hypervisor::vmlab_hv::launched_digest(&self.dirs.control_sock(hv)))?
    }

    fn window_device(&self) -> bool {
        self.template().resolved.window_device.is_some()
            && !self
                .window_device_off
                .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn event_subject(&self) -> &'static str {
        "vm"
    }

    fn local_dir(&self) -> &Path {
        &self.dirs.local
    }

    fn disk_paths(&self) -> Vec<PathBuf> {
        self.all_disk_paths()
    }

    fn run_dir(&self) -> &Path {
        &self.dirs.run
    }

    /// A clone made from a template the lab file no longer declares (§7.1).
    fn check_disks(&self) -> Result<()> {
        self.check_clone_source()?;
        self.check_pending_first_boot()
    }

    /// vmlab-hv, `qemu-img` for the clone when it is the image tool
    /// (`VMLAB_IMAGE_TOOL`), and `swtpm` when the resolved hardware wants a
    /// TPM.
    fn check_host_config(&self) -> Result<()> {
        (self.host_config)().context("the host config is unreadable")?;
        if self.selection().source == SelectionSource::QemuMigration {
            let why = crate::config::hypervisor::vmlab_refusals(
                model::MachineCfg::Vm(&self.cfg),
                &(self.host_facts)(),
                Some(&self.template().resolved),
            );
            if !why.is_empty() {
                bail!("{}", why.join("\n"));
            }
        }
        self.check_apple_smc_osk()
    }

    fn required_binaries(&self) -> Vec<String> {
        let t = self.template();
        super::machine::boot_binaries(
            self.emulator().emulator_binary(&t.resolved.arch),
            t.resolved.tpm,
        )
    }

    async fn state(&self) -> PowerState {
        self.power_state().await
    }

    async fn reset_watch(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(
            self.running_control()
                .await
                .ok()?
                .guest_resets()?
                .subscribe(),
        )
    }

    async fn is_ready(&self) -> bool {
        if self.ready_flag().await {
            return true;
        }
        // A guest that can never answer a handshake — no agent channel at all,
        // or a clone of a template that baked no agent — is as ready as it is
        // going to get once it is running. Reporting otherwise would make
        // every caller wait out its whole budget for a signal nothing can
        // send. A pending first-boot provision still defers readiness: that
        // one runs before the clone is usable, whatever the agent situation.
        if self.first_boot_pending() {
            return false;
        }
        let parts = self.template();
        let agentless = !parts.resolved.agent_transport.has_channel()
            || (parts.backing.is_some() && parts.agent_version.is_none());
        agentless && self.power_state().await == PowerState::Running
    }

    async fn stop(&self, force: bool) -> Result<()> {
        self.stop_ladder(force).await?;
        Ok(())
    }

    async fn poweroff(&self) -> Result<()> {
        // Taken out first: the exit monitor clears this slot, so the lock
        // must not be held through the settle.
        let control = self.control.lock().await.clone();
        super::machine::quit_and_settle(self, control).await
    }

    async fn eject_cdrom(&self) -> Result<()> {
        if self.cfg.cdrom.is_none() {
            return Err(super::machine::no_install_cdrom(&self.cfg.name));
        }
        self.capability(|c| c.media())
            .await?
            .eject_install_cdrom()
            .await
            .with_context(|| format!("vm \"{}\": ejecting the install CD-ROM", self.cfg.name))
    }

    /// Wire this VM's NICs into the lab fabric — taps on the fast path where
    /// available, since a VM's argv can carry pre-opened descriptors — then
    /// spawn QEMU with event-emitting callbacks.
    async fn start(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        self.launch(lab, output, Startup::Run).await
    }

    /// The refusals [`restore`](Self::restore) makes that need nothing to
    /// have moved: the online refusal, an offline snapshot operation in
    /// progress, and a disk that lacks the snapshot. The disks of a machine
    /// that runs are asked for an offline snapshot only, as the restore
    /// itself asks them; an online one is then in the hypervisor's hands,
    /// and what it refuses at the load (a changed machine description) only
    /// the load finds out.
    async fn check_restore(&self, snap: &str, online: bool) -> Result<()> {
        if online {
            if let Some(why) = self.online_snapshot_refusal().await {
                bail!("{why}");
            }
            if self.power_state().await != PowerState::Stopped {
                return Ok(());
            }
        } else {
            drop(super::machine::snapshot_guard(
                &self.snapshot_gate,
                &self.cfg.name,
            )?);
        }
        check_disks_hold_snapshot(&self.all_disk_paths(), snap).await
    }

    /// An online snapshot boots the VM (through the normal start path, so the
    /// NIC wiring and event callbacks are the usual ones) and loads into it;
    /// an offline one reverts the qcow2 chain and leaves it stopped.
    async fn restore(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        snap: &str,
        online: bool,
    ) -> Result<()> {
        Arc::clone(&self)
            .restore_with(Arc::clone(&lab), snap, online, false)
            .await?;
        if online {
            // Re-point forwards / re-prime the NAT MAC at the restored lease.
            lab.machine_ready(&self.cfg.name).await;
        }
        Ok(())
    }

    /// The online load of [`restore`](Self::restore), with the guest left
    /// paused for the lab-wide restore (snapshots-2 N15).
    async fn restore_paused(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        snap: &str,
    ) -> Result<bool> {
        self.restore_with(lab, snap, true, true).await?;
        Ok(true)
    }

    /// Let the guest a held load left paused run. The agent connection is
    /// dropped again under its lock first, as [`load_snapshot`](Self::load_snapshot)
    /// does: one made while the guest was paused talks to the guest of
    /// before the load.
    async fn resume_restored(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
    ) -> Result<()> {
        let control = self.running_control().await?;
        self.agent
            .rewind(std::future::ready(Ok(())), control.resume())
            .await?;
        lab.machine_ready(&self.cfg.name).await;
        Ok(())
    }
    /// A VM may be running a template first-boot provision through a Windows
    /// specialize/OOBE pass and a settle reboot.
    fn ready_timeout(&self) -> Duration {
        VM_READY_TIMEOUT
    }

    /// A `hyperv = true` the vm block set that this host's launch drops —
    /// TCG, a named `cpu_model` (§5.2) — and a pinned TSC TCG cannot give.
    /// The accelerator is decided the way [`Self::start`] decides it.
    ///
    /// And, whatever the accelerator, a secure boot whose key store the
    /// guest's own kernel can rewrite (every arch but x86_64).
    fn launch_warnings(&self) -> Vec<String> {
        let t = self.template();
        let mut warnings: Vec<String> = qemu::secure_boot_store_unprotected(&t.resolved)
            .into_iter()
            .collect();
        let accel = qemu::Accel::for_guest(&t.resolved.arch);
        warnings.extend(
            [
                qemu::hyperv_not_applied(self.cfg.hyperv, &t.resolved, accel),
                qemu::tsc_not_applied(&t.resolved, accel),
            ]
            .into_iter()
            .flatten(),
        );
        warnings
    }

    fn pending_first_boot(&self) -> Option<super::machine::FirstBootProvision> {
        if !self.first_boot_pending() {
            return None;
        }
        let template = self.template();
        Some(super::machine::FirstBootProvision {
            template: self.cfg.template.to_string(),
            script: template.first_boot.clone()?,
        })
    }

    fn check_first_boot(&self, script: &str) -> Result<()> {
        match &self.template().backing {
            Some(disk) => crate::template::trust::Agreed::of_account()
                .check(disk, script)
                .with_context(|| format!("vm \"{}\"", self.cfg.name)),
            None => Ok(()),
        }
    }

    async fn first_boot_done(&self) -> Result<()> {
        std::fs::write(self.dirs.firstboot_sentinel(), b"")
            .with_context(|| format!("writing first-boot sentinel for {}", self.cfg.name))?;
        self.mark_ready().await;
        Ok(())
    }

    async fn agent(&self) -> Result<super::vm_agent::AgentHandle> {
        self.agent_handle().await
    }

    async fn emulator_pid(&self) -> Option<u32> {
        self.qemu.lock().await.as_ref().and_then(|p| p.pid())
    }

    async fn begin_agent_replacement(&self) -> super::machine::AgentReplacement {
        self.agent.begin_replacement().await
    }

    async fn agent_during_replacement(&self) -> Result<super::vm_agent::AgentHandle> {
        self.agent_handle_with(AgentGate::Bypass).await
    }

    async fn agent_answering(&self) -> bool {
        self.agent_is_answering().await
    }

    async fn is_agent_up(&self) -> bool {
        self.agent_up_flag().await
    }

    fn has_agent_channel(&self) -> bool {
        self.template().resolved.agent_transport.has_channel()
    }

    fn sealed_agent_version(&self) -> Option<String> {
        self.template().agent_version.clone()
    }

    fn agent_on_legacy_tier(&self) -> bool {
        self.template().resolved.agent_transport == crate::profiles::AgentTransport::IsaSerial
    }

    async fn clear_agent_failure(&self) {
        self.agent.clear_failure().await;
    }

    async fn snapshot(&self, name: &str) -> Result<bool, super::machine::SnapshotCaptureError> {
        self.take_snapshot(name).await
    }

    async fn delete_snapshot(&self, name: &str) -> Result<()> {
        self.drop_snapshot(name).await
    }

    async fn usb_ready(&self) -> Result<()> {
        match self.power_state().await {
            PowerState::Running => {}
            PowerState::Suspended => return Err(super::machine::suspended_error(&self.cfg.name)),
            _ => bail!(
                "\"{}\" is not running — host USB devices attach to a running VM",
                self.cfg.name
            ),
        }
        if !self.template().resolved.usb {
            bail!(crate::usb::no_controller_refusal(&self.cfg.name));
        }
        Ok(())
    }

    async fn typec_plug(&self, port: u8, plugged: bool) -> Result<()> {
        if self.template().resolved.board != Some(model::Board::J274) {
            bail!(
                "{}: Type C USB network adapters require an Apple M1 VM",
                self.cfg.name
            );
        }
        if self.power_state().await != PowerState::Running {
            bail!(
                "{}: Type C adapters can only be hot-plugged on a running VM",
                self.cfg.name
            );
        }
        self.running_control()
            .await?
            .typec_plug(port, plugged)
            .await
    }

    async fn usb_attach(
        &self,
        plan: &crate::usb::AttachPlan,
        reservation: super::usb::Reservation,
    ) -> Result<crate::usb::Attachment> {
        self.usb_ready().await?;
        let mut attached = self.usb.lock().await;
        let hotplug = self.capability(|c| c.hotplug()).await?;
        hotplug.attach_usb(plan).await.with_context(|| {
            format!("attaching {} to {}", plan.device.describe(), self.cfg.name)
        })?;
        let attachment = crate::usb::Attachment {
            machine: self.cfg.name.clone(),
            qdev_id: plan.device.qdev_id(),
            device: plan.device.clone(),
        };
        attached.push((attachment.clone(), reservation));
        Ok(attachment)
    }

    async fn usb_detach(&self, qdev_id: &str) -> Result<crate::usb::Attachment> {
        let mut attached = self.usb.lock().await;
        let i = attached
            .iter()
            .position(|(a, _)| a.qdev_id == qdev_id)
            .ok_or_else(|| anyhow!("\"{}\" holds no USB device {qdev_id}", self.cfg.name))?;
        // The tracking follows the hypervisor. Both adapters answer a device
        // the hypervisor no longer knows as success, so only a detach that
        // may have left the device held comes back as an error, and then the
        // attachment stays: the device is not free, and the next detach can
        // name it. A machine that has exited loses its tracking in teardown.
        let hotplug = self.capability(|c| c.hotplug()).await;
        let outcome = match hotplug {
            Ok(hotplug) => hotplug.detach(qdev_id, USB_DETACH_WAIT).await,
            Err(e) => Err(e),
        };
        match outcome {
            Ok(()) => Ok(attached.remove(i).0),
            Err(e) => Err(e).with_context(|| {
                format!(
                    "detaching {} from {}",
                    attached[i].0.device.describe(),
                    self.cfg.name
                )
            }),
        }
    }

    async fn usb_take_deleted(&self) -> Vec<crate::usb::Attachment> {
        let mut attached = self.usb.lock().await;
        if attached.is_empty() {
            return Vec::new();
        }
        let Ok(hotplug) = self.capability(|c| c.hotplug()).await else {
            return Vec::new();
        };
        attached
            .extract_if(.., |(a, _)| hotplug.deleted(&a.qdev_id))
            .map(|(a, _)| a)
            .collect()
    }

    async fn usb_attached(&self) -> Vec<crate::usb::Attachment> {
        self.usb
            .lock()
            .await
            .iter()
            .map(|(a, _)| a.clone())
            .collect()
    }

    /// None on vmlab-hv's emulated `virt` machine when it has no display
    /// device and runs headless on its serial console (§22, phases 3d and
    /// 3b): every screen, input and recording verb says the machine has no
    /// display. One with a display device has its virtio GPU and USB input
    /// (aarch64 #1225, riscv64 #1442).
    fn display(self: Arc<Self>) -> Option<super::display::Display> {
        if self.headless_virt() {
            return None;
        }
        Some(super::display::Display::new(self))
    }

    fn can_reboot(&self) -> bool {
        true
    }

    async fn wait_rebooted(&self, since: &str, timeout: Duration) -> Result<String> {
        let (name, poll) = (&self.cfg.name, super::boot_id::POLL);
        let id =
            super::boot_id::wait_changed(name, since, timeout, poll, || self.boot_id()).await?;
        self.resets.lock_recover().explain_one();
        Ok(id)
    }

    async fn reboot_guest(&self) -> Result<Option<Arc<super::hypervisor::RebootRequest>>> {
        let agent = self.agent_handle().await?;
        let control = self.running_control().await?;
        let request = control.guest_resets().map(|resets| resets.request());
        agent
            .shutdown_guest(
                super::vm_agent::ShutdownMode::Reboot,
                Duration::from_secs(10),
            )
            .await
            .map_err(|e| anyhow!("rebooting {}: {e}", self.cfg.name))?;
        Ok(request)
    }

    /// Mount this VM's shares through the guest agent (PRD §7.5).
    ///
    /// What to run is a [`crate::smb::mount_plan`] — this only drives it, and
    /// only knows how to retry. The commands themselves, and every piece of
    /// guest-OS knowledge behind them, live next to the mount-step type.
    ///
    /// Waits for its own readiness rather than making the wave wait on the
    /// retry window — Windows needs minutes before `net use` stops returning
    /// error 67.
    async fn mount_shares(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        report: Arc<super::mount_report::MountReport>,
    ) {
        if self.cfg.shares.is_empty() {
            return;
        }
        let vm_name = &self.cfg.name;
        // Known before readiness, so a share `up` stops waiting for is
        // reported by name even if the guest has not answered yet.
        report.planned(
            self.cfg.shares.iter().map(|s| s.name.as_str()),
            &[],
            crate::smb::steps::RetryPolicy::MOUNT.deadline,
        );
        let os_hint = {
            let hw = &self.template().resolved;
            crate::smb::guest_os_hint(hw.guest_os, hw.profile.as_deref())
        };
        let smb_steps = lab.smb_mount_plan(vm_name, os_hint, &report).await;
        if os_hint == crate::smb::OsHint::Windows {
            for share in smb_steps.iter().filter_map(|step| step.share.as_deref()) {
                report.require_for_provisioning(share);
            }
        }
        if self.wait_ready(self.ready_timeout()).await.is_err() {
            report.abandoned("the guest never became ready");
            return;
        }
        report.ready();
        let plan = crate::smb::mount_plan(os_hint, &self.virtiofs_mounts().await, smb_steps);
        report.planned(
            plan.steps.iter().filter_map(|s| s.share.as_deref()),
            &plan.unsupported,
            plan.retry.deadline,
        );
        // A share the guest cannot mount is the author's to fix, so it goes
        // on the event feed the console watches, not only into the log.
        for note in &plan.unsupported {
            tracing::warn!("{vm_name}: {note}");
            lab.events().emit(
                "share.unmountable",
                serde_json::json!({"vm": vm_name, "reason": note}),
            );
        }
        if plan.is_empty() {
            let reason = if os_hint == crate::smb::OsHint::Windows9x {
                "shares on the windows-9x profile require guest-specific mount setup"
            } else {
                "no mount step applies to this guest"
            };
            report.abandoned(reason);
            return;
        }
        let Ok(agent) = self.agent_handle().await else {
            tracing::warn!("{vm_name}: no agent, cannot auto-mount shares");
            report.abandoned("no guest agent to mount it through");
            return;
        };
        let agent = &agent;
        super::mount_retry::run_plan(
            vm_name,
            &plan,
            &report,
            |argv, stdin, timeout| async move {
                agent
                    .exec(argv, vec![], None, stdin, timeout, None)
                    .await
                    .map(|r| super::mount_retry::Exited {
                        exit_code: r.exit_code,
                        stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
                    })
            },
            |payload| lab.events().emit("share.unmountable", payload),
        )
        .await;
    }

    /// QEMU's serial file, which is where a VM's guest console output lands.
    fn console_log(&self, lines: usize) -> Option<Result<String>> {
        Some(tail_file(&self.dirs.logs.join("serial.log"), lines))
    }

    fn console_log_file(&self) -> Option<PathBuf> {
        Some(self.dirs.logs.join("serial.log"))
    }

    async fn status_detail(&self) -> super::machine::MachineDetail {
        // Hardware as resolved (VM > template > profile, ADR-0008), not as
        // declared: a VM that leaves its arch or size to its template still
        // has one.
        let resolved = &self.template().resolved;
        let balloon = match self.running_control().await {
            Ok(control) => match control.balloon() {
                Some(device) => device.stats().await.ok(),
                None => None,
            },
            Err(_) => None,
        };
        super::machine::MachineDetail::Vm(crate::status::VmStatus {
            balloon,
            template: self.cfg.template.to_string(),
            variant: self.template().variant.clone(),
            arch: Some(resolved.arch.clone()),
            cpus: Some(resolved.cpus),
            memory: Some(resolved.memory),
            // The agent actually running where one has answered — after a
            // refresh or a repair that is not the stamp the template sealed
            // (§19.4) — else the sealed stamp; null on vintage guests and
            // pre-agent templates.
            agent_version: self
                .agent
                .answered_version()
                .or_else(|| self.template().agent_version.clone()),
            host_gpu: self.host_gpu.lock_recover().clone(),
            keepawake: self.keepawake.lock_recover().map(|k| k.label().to_string()),
            qemu_binary: self
                .qemu_binary
                .lock_recover()
                .as_ref()
                .map(|p| p.display().to_string()),
            qemu_env: self.qemu_env.lock_recover().iter().cloned().collect(),
        })
    }
}

/// The last `lines` lines of a log file; a file that was never written is
/// empty rather than an error (the machine may not have started yet).
///
/// The guest writes this file, so it is read as hostile input: from the end,
/// within the bound of [`crate::logs::tail_with_len`] whatever the file's
/// size, and with a byte that is not UTF-8 replaced rather than refused.
pub(crate) fn tail_file(path: &Path, lines: usize) -> Result<String> {
    Ok(tail_file_with_len(path, lines)?.0)
}

/// [`tail_file`] plus the file length the tail was read at, where a follower
/// starts.
pub(super) fn tail_file_with_len(path: &Path, lines: usize) -> Result<(String, u64)> {
    match std::fs::File::open(path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((String::new(), 0)),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    }
    let (tail, len) = crate::logs::tail_with_len(path, lines);
    Ok((tail.join("\n"), len))
}

/// The most one poll of a followed log reads. A log that gained more than
/// this since the last poll is followed from this far before its end.
const FOLLOW_READ_LIMIT: u64 = 1024 * 1024;

/// What a followed log gained since offset `*seen`, which advances past what
/// is returned. Bounded by [`FOLLOW_READ_LIMIT`]; a file that shrank (the
/// hypervisor cut it at its size cap, or a new start replaced it) is followed
/// from its new end. A character cut by the end of the read waits for the
/// next poll.
pub(super) fn read_log_since(path: &Path, seen: &mut u64) -> String {
    use std::io::{Read, Seek, SeekFrom};

    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len < *seen {
        *seen = len;
    }
    let start = (*seen).max(len.saturating_sub(FOLLOW_READ_LIMIT));
    let mut buf = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file.take(len - start).read_to_end(&mut buf).is_err()
    {
        return String::new();
    }
    buf.truncate(buf.len() - cut_character(&buf));
    *seen = start + buf.len() as u64;
    String::from_utf8_lossy(&buf).into_owned()
}

/// How many bytes at the end of `buf` begin a UTF-8 character that `buf`
/// does not finish.
fn cut_character(buf: &[u8]) -> usize {
    for back in 1..=buf.len().min(3) {
        let byte = buf[buf.len() - back];
        if byte & 0xC0 == 0x80 {
            continue; // a continuation byte: its lead is further back
        }
        let width = match byte {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        return if width > back { back } else { 0 };
    }
    0
}

fn disk_nodes(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("disk{i}")).collect()
}

/// An offline capture (§7.3): the disks, and beside them the UEFI variable
/// store and the TPM state as they are now. The firmware state is copied
/// before any disk changes and named only after every disk took the snapshot,
/// so a failure on either side leaves no half of one.
async fn capture_offline(
    disks: &[PathBuf],
    state: &super::snapshot_state::FirmwareState,
    name: &str,
) -> Result<()> {
    let staged = state.stage_capture()?;
    if let Err(error) = snapshot_offline_disks(disks, name).await {
        state.discard_capture(&staged);
        return Err(error);
    }
    if let Err(error) = state.commit_capture(&staged, name) {
        state.discard_capture(&staged);
        let mut failures = Vec::new();
        for disk in disks.iter().rev() {
            if let Err(rollback) = crate::template::qimg::snapshot_delete(disk, name).await {
                failures.push(format!("{}: {rollback}", disk.display()));
            }
        }
        return Err(error.context(format!(
            "offline snapshot failed, rollback errors: {failures:?}"
        )));
    }
    Ok(())
}

/// An offline restore (§7.3): the disks, then the firmware state the capture
/// kept with them. The copies are made before the VM stops and before any
/// disk is rewound, and are renamed into place only once every disk is at the
/// snapshot. A snapshot that holds no firmware state leaves the VM's alone.
async fn restore_offline(
    disks: &[PathBuf],
    state: &super::snapshot_state::FirmwareState,
    name: &str,
    stop: impl Future<Output = Result<()>>,
) -> Result<()> {
    let staged = state.stage_restore(name)?;
    if let Err(error) = restore_offline_disks(disks, name, stop).await {
        if let Some(staged) = staged {
            state.discard_restore(staged);
        }
        return Err(error);
    }
    match staged {
        Some(staged) => state.commit_restore(staged).with_context(|| {
            format!(
                "the disks are at snapshot {name:?} but its UEFI variables and TPM state \
                 were not put back; restore it again"
            )
        }),
        None => Ok(()),
    }
}

/// Refuse unless every one of `disks` holds the snapshot `name`. It reads the
/// image headers only, so it may run on a running machine's disks.
pub(super) async fn check_disks_hold_snapshot(disks: &[PathBuf], name: &str) -> Result<()> {
    for disk in disks {
        let info = crate::template::qimg::image_info(disk)
            .await
            .with_context(|| format!("checking {} for snapshot {name:?}", disk.display()))?;
        if !info.snapshots.iter().any(|snapshot| snapshot.name == name) {
            bail!("{}: snapshot {name:?} is missing", disk.display());
        }
    }
    Ok(())
}

// The colon keeps new recovery snapshots outside the user name grammar.
// Unmarked names from older versions may belong to users.
pub(crate) const RESTORE_RECOVERY_PREFIX: &str = "vmlab-restore-:";

async fn remove_stale_restore_snapshots(disks: &[PathBuf]) -> Result<()> {
    use crate::template::qimg;

    // A daemon can die partway through capture or cleanup, so inspect each
    // writable disk independently before giving it to the hypervisor.
    for disk in disks {
        let info = qimg::image_info(disk).await.with_context(|| {
            format!(
                "checking {} for interrupted restore snapshots",
                disk.display()
            )
        })?;
        for snapshot in info.snapshots {
            if snapshot.name.starts_with(RESTORE_RECOVERY_PREFIX) {
                qimg::snapshot_delete(disk, &snapshot.name)
                    .await
                    .with_context(|| {
                        format!(
                            "removing interrupted restore snapshot {:?} from {}",
                            snapshot.name,
                            disk.display()
                        )
                    })?;
            }
        }
    }
    Ok(())
}

async fn restore_offline_disks(
    disks: &[PathBuf],
    name: &str,
    stop: impl Future<Output = Result<()>>,
) -> Result<()> {
    check_disks_hold_snapshot(disks, name).await?;

    stop.await?;
    let backup = format!("{RESTORE_RECOVERY_PREFIX}{:032x}", rand::random::<u128>());
    snapshot_offline_disks(disks, &backup)
        .await
        .context("saving disk state before offline restore")?;
    apply_offline_snapshot(disks, name, &backup).await
}

async fn apply_offline_snapshot(disks: &[PathBuf], name: &str, backup: &str) -> Result<()> {
    use crate::template::qimg;

    let mut failure = None;
    for (index, disk) in disks.iter().enumerate() {
        if let Err(error) = qimg::snapshot_apply(disk, name).await {
            failure = Some((index, disk, error));
            break;
        }
    }

    let mut rollback_errors = Vec::new();
    for (index, disk) in disks.iter().enumerate().rev() {
        // Include the failed disk: apply can return an error after a write.
        if failure
            .as_ref()
            .is_some_and(|(failed, _, _)| index <= *failed)
            && let Err(error) = qimg::snapshot_apply(disk, backup).await
        {
            rollback_errors.push(format!("{}: {error}", disk.display()));
            continue;
        }
        if let Err(error) = qimg::snapshot_delete(disk, backup).await {
            tracing::warn!(disk = %disk.display(), backup, %error, "could not delete offline restore backup");
        }
    }
    if let Some((_, disk, error)) = failure {
        let error =
            anyhow!(error).context(format!("restoring snapshot {name:?} on {}", disk.display()));
        if rollback_errors.is_empty() {
            return Err(error.context("offline restore failed and disk state was rolled back"));
        }
        return Err(error.context(format!(
            "offline restore rollback failed; recovery snapshot {backup:?} retained on affected disks: {}",
            rollback_errors.join(", ")
        )));
    }
    Ok(())
}

/// Refuse `name` while any of `disks` holds a snapshot of it. Reads only.
async fn refuse_held_name(disks: &[PathBuf], name: &str) -> Result<()> {
    for disk in disks {
        if crate::template::qimg::image_info(disk)
            .await?
            .snapshots
            .iter()
            .any(|snapshot| snapshot.name == name)
        {
            bail!("{}: snapshot {name:?} already exists", disk.display());
        }
    }
    Ok(())
}

pub(super) async fn snapshot_offline_disks(disks: &[PathBuf], name: &str) -> Result<()> {
    // Refuse duplicate names before changing any disk, so rollback never
    // removes a snapshot that predates this operation.
    refuse_held_name(disks, name).await?;
    for (index, disk) in disks.iter().enumerate() {
        if let Err(error) = crate::template::qimg::snapshot_create(disk, name).await {
            let mut failures = Vec::new();
            for earlier in disks[..index].iter().rev() {
                if let Err(rollback) = crate::template::qimg::snapshot_delete(earlier, name).await {
                    failures.push(format!("{}: {rollback}", earlier.display()));
                }
            }
            return Err(anyhow!(error).context(format!(
                "offline snapshot failed, rollback errors: {failures:?}"
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_snapshot_name(name: &str) -> Result<()> {
    if name == crate::freeze::plan::HOLD_SNAPSHOT {
        bail!("snapshot name `{name}` is reserved for worktree operations");
    }
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        bail!("invalid snapshot name `{name}` (alphanumeric, '-', '_', '.')");
    }
    Ok(())
}

/// Build a FAT-formatted qcow2 disk pre-populated from a folder (PRD §5.2).
async fn fat_disk_from_folder(folder: &Path, dest: &Path, size: Option<u64>) -> Result<()> {
    let folder = crate::client_paths::followed(folder)?;
    let folder = folder.path();
    let bytes = fat_disk_size(folder, size)?;
    let tmp = dest.with_extension("raw.tmp");
    let _ = std::fs::remove_file(&tmp);

    let kb = bytes.div_ceil(1024);
    run_tool(
        "mkfs.vfat",
        &["-C".into(), tmp.display().to_string(), kb.to_string()],
    )
    .await?;
    let mut entries: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        entries.push(entry?.path().display().to_string());
    }
    if !entries.is_empty() {
        let mut args = vec![
            "-i".to_string(),
            tmp.display().to_string(),
            "-s".to_string(),
        ];
        args.extend(entries);
        args.push("::/".into());
        run_tool("mcopy", &args).await?;
    }
    crate::template::qimg::convert_to_qcow2(&tmp, dest).await?;
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

pub(crate) fn fat_disk_size(folder: &Path, size: Option<u64>) -> Result<u64> {
    // FAT32 floor is ~33 MiB; add slack for tables.
    Ok(size.unwrap_or(0).max(walk_size(folder)? * 2).max(64 << 20))
}

fn walk_size(dir: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let md = entry.metadata()?;
        total += if md.is_dir() {
            walk_size(&entry.path())?
        } else {
            md.len()
        };
    }
    Ok(total)
}

async fn run_tool(bin: &str, args: &[String]) -> Result<()> {
    let out = tokio::process::Command::new(bin)
        .args(args)
        .output()
        .await
        .with_context(|| format!("running {bin}"))?;
    if !out.status.success() {
        bail!("{bin} failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}

/// Whether the supervisor holds a VM's render GPU awake (ADR-0018).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeepAwake {
    /// The GPU's `keepawake` does not want it.
    Off,
    /// The helper the supervisor answered with.
    Held(u32),
    /// The supervisor could not start one.
    Failed,
}

impl KeepAwake {
    /// What `status -v` says: `on` while the helper runs, `lost` once it
    /// has gone, `off`, or `failed`.
    fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Held(pid) if crate::supervisor::process_running(pid) => "on",
            Self::Held(_) => "lost",
            Self::Failed => "failed",
        }
    }
}

fn check_balloon_target(memory_min: Option<u64>, ram: u64, target_mib: u64) -> Result<()> {
    let min = memory_min.unwrap_or(1 << 20) >> 20;
    let max = ram >> 20;
    if !(min..=max).contains(&target_mib) {
        return Err(crate::proto::CommandError::invalid(format!(
            "balloon target must be between {min}MiB and {max}MiB"
        ))
        .into());
    }
    Ok(())
}

// The x86 flash layout enforced by vmlab-hv-devices' pflash.
const OVMF_CODE_SIZE: u64 = 0x37c000;
const OVMF_VARS_SIZE: u64 = 0x84000;

fn check_vmlab_ovmf_layout(fw: &qemu::firmware::UefiFirmware) -> Result<()> {
    let size = |path: &Path| {
        std::fs::metadata(path)
            .with_context(|| format!("reading firmware size for {}", path.display()))
            .map(|metadata| metadata.len())
    };
    let code = size(&fw.code)?;
    let vars = size(&fw.vars_template)?;
    if code != OVMF_CODE_SIZE || vars != OVMF_VARS_SIZE {
        bail!(
            "OVMF CODE {} is {code:#x} bytes and VARS template {} is {vars:#x} bytes. +             vmlab-hv requires {OVMF_CODE_SIZE:#x}-byte CODE and {OVMF_VARS_SIZE:#x}-byte VARS. +             Install the vmlab firmware bundle or point the host's firmware_dir at a compatible pair.",
            fw.code.display(),
            fw.vars_template.display(),
        );
    }
    Ok(())
}

/// Make `dest` a linked clone of `backing`. A backing in the template store
/// is cloned under the store's shared lock, from before the
/// backing is read until the overlay is on disk, so a `template remove` or
/// `prune` either waits for the clone and sees it in its scan, or finishes
/// first and the clone fails on the missing disk (review templates-registry
/// N7).
async fn clone_template_disk(
    store: crate::template::TemplateStore,
    backing: PathBuf,
    dest: PathBuf,
) -> Result<()> {
    let locking = backing.clone();
    let held = tokio::task::spawn_blocking(move || store.lock_for_clone_of(&locking))
        .await
        .context("template store lock task")??;
    let made = crate::template::qimg::create_linked_clone(&backing, &dest).await;
    drop(held);
    Ok(made?)
}

#[cfg(test)]
mod tests {
    use super::{clone_source, clone_source_refusal, no_agent_hint};

    #[test]
    fn balloon_targets_are_bounded_by_the_floor_and_boot_ram() {
        let check = |target| super::check_balloon_target(Some(512 << 20), 2 << 30, target);
        assert!(check(511).is_err());
        assert!(check(512).is_ok());
        assert!(check(2048).is_ok());
        assert!(check(2049).is_err());
        assert!(super::check_balloon_target(None, 2 << 30, 0).is_err());
    }

    fn write_disk_pattern(path: &std::path::Path) {
        let mut image = vmlab_disk::open(path, vmlab_disk::Format::Qcow2, false).unwrap();
        image.write_at(0, &[0x42; 512]).unwrap();
        image.flush().unwrap();
    }

    fn assert_disk_pattern(path: &std::path::Path) {
        let mut data = [0; 512];
        vmlab_disk::open(path, vmlab_disk::Format::Qcow2, true)
            .unwrap()
            .read_at(0, &mut data)
            .unwrap();
        assert_eq!(
            data,
            [0x42; 512],
            "post-snapshot data on {}",
            path.display()
        );
    }

    /// A clone of a store disk waits while a removal holds the store's
    /// exclusive lock, so the removal's clone scan and its deletion see the
    /// same clones (review templates-registry N7). A backing outside the
    /// store takes no lock.
    #[tokio::test]
    async fn a_clone_of_a_store_disk_waits_for_a_removal_holding_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("templates");
        let disk = root.join("x86_64/t/1/disk.qcow2");
        std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
        crate::template::qimg::create_blank(&disk, 1 << 20)
            .await
            .unwrap();
        let store = crate::template::store::TemplateStore::new(root.clone());
        let dest = dir.path().join("disk0.qcow2");

        let removing = store.lock_exclusive().unwrap();
        let mut clone = tokio::spawn(super::clone_template_disk(
            store.clone(),
            disk.clone(),
            dest.clone(),
        ));
        let early = tokio::time::timeout(std::time::Duration::from_millis(300), &mut clone).await;
        assert!(early.is_err(), "the clone did not wait for the store lock");
        assert!(!dest.exists());
        drop(removing);
        clone.await.unwrap().unwrap();
        assert!(dest.is_file());

        // Outside the store: no lock, even while the store is held.
        let _removing = store.lock_exclusive().unwrap();
        let outside = dir.path().join("outside.qcow2");
        crate::template::qimg::create_blank(&outside, 1 << 20)
            .await
            .unwrap();
        let other = dir.path().join("other.qcow2");
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            super::clone_template_disk(store.clone(), outside, other.clone()),
        )
        .await
        .expect("no store lock for a backing outside the store")
        .unwrap();
        assert!(other.is_file());
    }

    /// One byte that is not UTF-8 (binary or Latin-1 output of a workload)
    /// must not take the whole log away (containers review F4).
    #[test]
    fn tail_file_survives_bytes_that_are_not_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console.log");
        std::fs::write(&log, b"first\n\xffsecond\nthird\n").unwrap();
        let tail = super::tail_file(&log, 2).expect("a log with a bad byte still reads");
        assert_eq!(tail, "\u{fffd}second\nthird");
    }

    /// The tail reads the end of the file, not the file: a sparse 8 GiB log
    /// costs what its last lines cost (containers review F4).
    #[test]
    fn tail_file_reads_only_the_end() {
        use std::io::{Seek, SeekFrom, Write};

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console.log");
        let mut file = std::fs::File::create(&log).unwrap();
        file.seek(SeekFrom::Start(8 << 30)).unwrap();
        file.write_all(b"\none\ntwo\nthree\n").unwrap();
        drop(file);
        assert_eq!(super::tail_file(&log, 2).unwrap(), "two\nthree");
    }

    /// A follower reads what the log gained, by offset: never the file
    /// again, never a character in two halves, and from the new end when the
    /// file was cut.
    #[test]
    fn a_followed_log_is_read_by_offset() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console.log");
        std::fs::write(&log, b"one\ntwo\n").unwrap();
        let (tail, mut seen) = super::tail_file_with_len(&log, 1).unwrap();
        assert_eq!((tail.as_str(), seen), ("two", 8));
        assert_eq!(super::read_log_since(&log, &mut seen), "");

        // "é" arrives in two writes: the first half waits for the second.
        let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        file.write_all(b"caf\xc3").unwrap();
        assert_eq!(super::read_log_since(&log, &mut seen), "caf");
        file.write_all(b"\xa9\n\xff\n").unwrap();
        assert_eq!(super::read_log_since(&log, &mut seen), "\u{e9}\n\u{fffd}\n");

        // Cut to nothing and written again: followed from the new end.
        file.set_len(0).unwrap();
        assert_eq!(super::read_log_since(&log, &mut seen), "");
        file.write_all(b"again\n").unwrap();
        assert_eq!(super::read_log_since(&log, &mut seen), "again\n");

        // More than one poll's worth: the follower skips to the end of it.
        let flood = vec![b'x'; super::FOLLOW_READ_LIMIT as usize + 10];
        file.write_all(&flood).unwrap();
        let got = super::read_log_since(&log, &mut seen);
        assert_eq!(got.len() as u64, super::FOLLOW_READ_LIMIT);
        assert_eq!(seen, std::fs::metadata(&log).unwrap().len());
    }

    #[test]
    fn a_name_vmlab_keeps_for_itself_is_refused() {
        assert!(super::validate_snapshot_name(crate::freeze::plan::HOLD_SNAPSHOT).is_err());
    }

    #[tokio::test]
    async fn an_offline_restore_checks_every_disk_first() {
        use crate::template::qimg;

        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.qcow2");
        let second = dir.path().join("second.qcow2");
        qimg::create_blank(&first, 1 << 20).await.unwrap();
        qimg::create_blank(&second, 1 << 20).await.unwrap();
        qimg::snapshot_create(&first, "capture").await.unwrap();
        write_disk_pattern(&first);

        let disks = [first.clone(), second.clone()];
        let error = super::restore_offline_disks(&disks, "capture", async {
            panic!("the VM should not stop when a disk lacks the snapshot");
        })
        .await
        .unwrap_err();
        assert_disk_pattern(&first);
        assert!(format!("{error:#}").contains(second.to_str().unwrap()));
    }

    #[tokio::test]
    async fn offline_restore_rolls_back_when_a_later_apply_fails() {
        use crate::template::qimg;

        let dir = tempfile::tempdir().unwrap();
        let disks = [
            dir.path().join("first.qcow2"),
            dir.path().join("second.qcow2"),
        ];
        for disk in &disks {
            qimg::create_blank(disk, 1 << 20).await.unwrap();
            qimg::snapshot_create(disk, "capture").await.unwrap();
            write_disk_pattern(disk);
        }
        super::snapshot_offline_disks(&disks, "backup")
            .await
            .unwrap();
        // Simulate the target becoming unavailable after the preflight.
        qimg::snapshot_delete(&disks[1], "capture").await.unwrap();

        let error = super::apply_offline_snapshot(&disks, "capture", "backup")
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("disk state was rolled back"));
        for disk in &disks {
            assert_disk_pattern(disk);
            assert!(
                qimg::image_info(disk)
                    .await
                    .unwrap()
                    .snapshots
                    .iter()
                    .all(|snapshot| snapshot.name != "backup")
            );
        }
    }

    #[tokio::test]
    async fn offline_capture_rolls_back_an_earlier_disk_when_a_later_disk_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.qcow2");
        let second = dir.path().join("second.raw");
        crate::template::qimg::create_blank(&first, 1 << 20)
            .await
            .unwrap();
        std::fs::write(&second, [0; 512]).unwrap();
        let error = super::snapshot_offline_disks(&[first.clone(), second], "capture")
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("rollback errors: []"));
        assert!(
            crate::template::qimg::image_info(&first)
                .await
                .unwrap()
                .snapshots
                .is_empty()
        );
        crate::template::qimg::snapshot_create(&first, "capture")
            .await
            .unwrap();
        assert!(
            super::snapshot_offline_disks(std::slice::from_ref(&first), "capture")
                .await
                .is_err()
        );
        assert_eq!(
            crate::template::qimg::image_info(&first)
                .await
                .unwrap()
                .snapshots
                .len(),
            1
        );
    }

    fn vm(decl: &str) -> crate::config::model::Vm {
        crate::qemu::resolve::testing::vm(decl)
    }

    /// The source is the declaration: a store reference as written (so an
    /// unpinned one survives a newer build of the same template), `scratch`,
    /// and a registry reference with the arch it is pulled for.
    #[test]
    fn a_clone_source_is_the_template_as_declared() {
        assert_eq!(
            clone_source(&vm(r#"vm "a" { template = "x86_64/alpine-3.23" }"#)),
            "x86_64/alpine-3.23"
        );
        assert_eq!(
            clone_source(&vm(
                r#"vm "a" { template = "scratch" arch = "x86_64" profile = "linux-generic" disk = 1GiB }"#
            )),
            "scratch"
        );
        assert_eq!(
            clone_source(&vm(
                r#"vm "a" { template = "ghcr.io/o/alpine:3" arch = "aarch64" }"#
            )),
            "ghcr.io/o/alpine:3 (arch aarch64)"
        );
    }

    /// The source carries the `#<variant>` as written (§6.6), so changing
    /// the variant a clone was made from refuses reuse exactly as a changed
    /// pin does — and so does adding a `#` that names the default.
    #[test]
    fn a_clone_source_records_the_variant() {
        let extra = clone_source(&vm(r#"vm "a" { template = "x86_64/win@1#extra" }"#));
        assert_eq!(extra, "x86_64/win@1#extra");
        let standard = clone_source(&vm(r#"vm "a" { template = "x86_64/win@1#standard" }"#));
        let bare = clone_source(&vm(r#"vm "a" { template = "x86_64/win@1" }"#));
        assert_eq!(clone_source_refusal("a", &extra, &extra), None);
        let why = clone_source_refusal("a", &standard, &extra).expect("refuses");
        assert!(why.contains("\"x86_64/win@1#standard\""), "{why}");
        assert!(why.contains("\"x86_64/win@1#extra\""), "{why}");
        assert!(clone_source_refusal("a", &bare, &standard).is_some());
        assert_eq!(
            clone_source(&vm(
                r#"vm "a" { template = "ghcr.io/o/win:1#extra" arch = "x86_64" }"#
            )),
            "ghcr.io/o/win:1#extra (arch x86_64)"
        );
    }

    /// Only a changed declaration refuses, and the refusal names both
    /// templates and both ways forward.
    #[test]
    fn a_changed_template_refuses_with_the_way_out() {
        assert_eq!(clone_source_refusal("web", "x86_64/a", "x86_64/a"), None);
        let why = clone_source_refusal("web", "x86_64/a", "x86_64/b").expect("refuses");
        assert!(why.contains("\"x86_64/a\""), "{why}");
        assert!(why.contains("\"x86_64/b\""), "{why}");
        assert!(why.contains("vmlab vm destroy web"), "{why}");
        assert!(why.contains("vmlab destroy"), "{why}");
    }

    #[test]
    fn a_booting_guest_is_not_told_its_template_lacks_an_agent() {
        let booting = no_agent_hint(false, Some("agent=12858e1"));
        assert!(booting.contains("still booting"), "{booting}");
        assert!(!booting.contains("predates"), "{booting}");

        let gone = no_agent_hint(true, Some("agent=12858e1"));
        assert!(gone.contains("answered earlier"), "{gone}");
        assert!(!gone.contains("predates"), "{gone}");
    }

    #[test]
    fn a_template_with_no_recorded_agent_is_not_assumed_to_be_old() {
        let none = no_agent_hint(false, None);
        assert!(none.contains("template records no agent"), "{none}");
        assert!(!none.contains("predates"), "{none}");
        assert!(none.contains("agent-enabled template"), "{none}");
        assert!(!none.contains("vmlab template build"), "{none}");
    }
}
