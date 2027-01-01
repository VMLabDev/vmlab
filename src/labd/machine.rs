//! The Machine seam: one interface over the two things a lab can boot.
//!
//! A machine is a VM or a container ([`CONTEXT.md`]). Both attach to segments,
//! both answer on the same `vmlab.agent.0` channel, both snapshot, and both
//! report the same power states — so callers (the lab runtime, the Jarrah
//! runtime, playbooks, and the whole `machine.*` command surface) address them
//! through [`Machine`] and never branch on which kind they hold.
//!
//! **There is no second route.** `start` and `restore` are on this interface
//! too: booting a VM needs a template clone and segment attachments, booting a
//! container needs an image spec, and that difference is implementation — not
//! a branch in a caller. The lab runtime supplies what both need through
//! [`LabServices`], and asks the machine to do the rest.
//!
//! What genuinely differs is expressed as a **capability**, not as a kind:
//!
//! - a framebuffer is [`Machine::display`] — the screen/keyboard/pointer/
//!   vision operations live on the concrete [`Display`], and absence is
//!   *reported*, never inferred: no container reports one today, and one
//!   running a display server would report one without a line changing here;
//! - a console log is [`Machine::console_log`];
//! - a healthcheck verdict is [`Machine::health`];
//! - in-place reboot is [`Machine::reboot_guest`], gated by
//!   [`Machine::can_reboot`];
//! - clipboard and Windows event log are agent features, already negotiated at
//!   handshake time and reported through [`Capabilities::agent`].
//!
//! This module used to claim the lab runtime "owns `start` and `restore`, and
//! they are the only places left that know a machine's kind". That decayed to
//! seven further branches before anyone noticed, because nothing enforced it
//! (ADR-0002). The claim is now enforced rather than asserted:
//! `orchestration_never_branches_on_machine_kind` in [`super::lab`] fails the
//! build if the lab runtime learns to ask what kind it is holding.

/// External tools shared by startup preflight and the offline doctor.
pub(crate) fn boot_binaries(emulator: String, tpm: bool) -> Vec<String> {
    let mut needed = Vec::new();
    if let Some(tool) = crate::template::qimg::backend().required_binary() {
        needed.push(tool.to_string());
    }
    needed.push(emulator);
    if tpm {
        needed.push("swtpm".to_string());
    }
    needed
}

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::config::model::{self, MacAddr};
use crate::net::fastpath::NicAttachment;

pub use super::display::Display;
use super::events::EventLog;
use super::guest_os::GuestOs;
use super::state::MachineState;
use super::vm::PowerState;
use super::vm_agent::{AgentHandle, Greeting};
use crate::sync::LockRecover;

/// The status vocabulary this seam reports in. Declared with the projection
/// (ADR-0004) because it is what reaches the CLI, the REST surface and the
/// console; re-exported here because this is where machines produce it.
pub use crate::status::{MachineDetail, MachineKind, MachineLabel, MachineStatus, NicStatus};

/// Whether a failed capture reached a backend that could have created artifacts.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotCaptureError {
    #[error(transparent)]
    Refused(#[from] anyhow::Error),
    #[error(transparent)]
    Attempted(anyhow::Error),
}

impl SnapshotCaptureError {
    /// What a failed [`Snapshots::save`](super::hypervisor::Snapshots::save)
    /// is: a refusal when the hypervisor says it wrote nothing, an attempt
    /// otherwise.
    pub(super) fn of_save(error: anyhow::Error) -> Self {
        if error.is::<super::hypervisor::SaveRefused>() {
            Self::Refused(error)
        } else {
            Self::Attempted(error)
        }
    }
}

/// Boot reserves only the transition out of Stopped. Offline snapshot work
/// reserves the power-state check and every disk operation together.
pub(super) fn snapshot_guard(gate: &Arc<Mutex<()>>, name: &str) -> Result<OwnedMutexGuard<()>> {
    Arc::clone(gate).try_lock_owned().map_err(|_| {
        crate::proto::CommandError::conflict(format!(
            "{name}: an offline snapshot operation is in progress"
        ))
        .into()
    })
}

/// Keep the machine reserved if the caller is cancelled while an image
/// tool's blocking disk operation is still running.
pub(super) async fn finish_offline_snapshot<T: Send + 'static>(
    guard: OwnedMutexGuard<()>,
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    tokio::spawn(async move {
        let _guard = guard;
        work.await
    })
    .await?
}

/// Whether the caller of a [`finish_start`] was dropped before the start
/// ended: nobody waits for the machine it makes.
pub(super) struct Abandoned(Arc<std::sync::atomic::AtomicBool>);

impl Abandoned {
    pub(super) fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Run a start to its end in a task of its own, whatever becomes of the
/// caller. A start sets `Starting` first and spawns a hypervisor and its
/// helpers on the way. Dropped at one of its awaits it would leave the state
/// and whichever of those processes no field holds yet, for the life of the
/// daemon. So a caller that goes away (an `up` that aborts its wave, a
/// cancelled build) only sets [`Abandoned`]: `work` runs on, and stops what
/// it started once it reads the flag.
pub(super) async fn finish_start<T, F>(work: impl FnOnce(Abandoned) -> F) -> Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T>> + Send + 'static,
{
    /// Sets the flag when it is dropped while the task is still awaited.
    struct OnDrop(Option<Arc<std::sync::atomic::AtomicBool>>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            if let Some(flag) = &self.0 {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task = tokio::spawn(work(Abandoned(Arc::clone(&flag))));
    let mut on_drop = OnDrop(Some(flag));
    let joined = task.await;
    on_drop.0 = None;
    match joined {
        Ok(out) => out,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(anyhow!("the start was cancelled: {e}")),
    }
}

/// How long [`Machine::poweroff`] waits for the emulator to actually go.
pub(super) const POWEROFF_SETTLE: Duration = Duration::from_secs(30);

/// How long a machine that does not say otherwise gets to become ready. A
/// container's entrypoint starts fast and its healthcheck governs the rest.
pub const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(300);

/// What a machine can do beyond the universal operations, probed rather than
/// inferred. Drives `machine.capabilities`, which is how a surface decides
/// whether to offer a console, a clipboard or a log view.
///
/// `Deserialize` because a client reads it back, and reading it as the
/// producer's own type is what stops a field renamed here from silently
/// becoming an empty answer there (ADR-0004's lesson).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    #[serde(default)]
    pub debug: bool,
    pub kind: MachineKind,
    /// A framebuffer: screenshots, key/pointer input, OCR, image matching.
    pub display: bool,
    /// A console log readable from the host.
    pub console_log: bool,
    /// The guest can reboot in place and come back.
    pub reboot: bool,
    /// The machine declares a healthcheck, so [`Machine::health`] carries a
    /// verdict rather than only "is it ready".
    pub healthcheck: bool,
    /// Agent features negotiated at handshake (`terminal`, `exec`, `fileops`,
    /// `tail`, `metrics`, `clipboard`, `eventlog`, `watch`). Empty
    /// when no agent is answering — which is a live fact, not a property of
    /// the kind.
    pub agent: Vec<String>,
}

/// Where a machine's vmlab-agent came from — and so whether pushing the
/// host's shipped binary into it means anything (PRD §19.4).
///
/// A capability, not a kind: the repair verb asks this rather than asking
/// whether it is holding a container, so a future machine whose agent also
/// ships with the host is answered correctly without a line changing in the
/// verb (ADR-0002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOrigin {
    /// Sealed into the machine's own artefact at build time (§6.1, §7.4). It
    /// is whatever that build baked, it *can* go stale, and the repair verb
    /// exists so picking up an agent change does not cost a 15–45 minute
    /// Windows rebuild.
    Image,
    /// Shipped with this host's vmlab and loaded at boot — a container
    /// micro-VM's agent lives in the initramfs guest asset. It tracks the
    /// host's installed vmlab and cannot go stale, so there is nothing to
    /// repair: refreshing it means reinstalling the guest asset.
    HostAsset,
}

/// What booting a machine needs from the lab around it.
///
/// Deliberately narrow. [`super::lab::LabRuntime`] implements it, but a
/// machine implementation is handed this and not the runtime, so it cannot
/// reach for the rest of the lab — and a test can boot a machine against a
/// stub instead of a fabric.
#[async_trait::async_trait]
pub trait LabServices: Send + Sync + 'static {
    /// The event log lifecycle transitions are reported on.
    fn events(&self) -> &Arc<EventLog>;

    /// Download this machine's template or image if it is not cached yet. A
    /// no-op once cached, so a fully-cached lab stays offline.
    async fn ensure_pulled(&self, machine: &str) -> Result<()>;

    /// Save the disk owner's identity before boot can materialise disks.
    async fn record_hypervisor(
        &self,
        _machine: &str,
        _kind: crate::config::hypervisor::HypervisorKind,
        _migrating: bool,
        _output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        Ok(())
    }

    /// Whether a silent ISA-serial guest of this lab may get the fallback
    /// hello at all ([`AgentSlot::arm_fallback_hello`]). A template build
    /// answers no: its guest runs an installer, and the agent it installs
    /// announces itself.
    fn fallback_hello(&self) -> bool {
        true
    }

    /// Make sure the lab's shared-folder server is serving. Idempotent.
    async fn ensure_shares(&self);

    /// Wire all of a machine's NICs into the lab fabric in declaration order.
    async fn attach_nics(&self, machine: &dyn Machine) -> Result<Vec<NicAttachment>>;

    /// This machine's agent has answered and it is about to be reported
    /// ready: finish whatever a caller must not race before that happens.
    /// Today that is the agent refresh `up` or `vm start` deferred to this
    /// handshake (§19.4), which restarts the agent a caller would otherwise
    /// already be using.
    ///
    /// Returns when readiness may be reported, success or not, and is bounded:
    /// a machine is never held unready forever on the lab's account. The
    /// default owes nothing.
    async fn before_ready(&self, _machine: &str) {}

    /// The emulator is up with its CPUs still paused and nothing yet drawn
    /// (D20): the one moment a console recorder can attach and be sure of
    /// the first frame. An error here fails the start. The default owes
    /// nothing.
    async fn before_resume(&self, _machine: &str) -> Result<()> {
        Ok(())
    }

    /// This machine reached readiness — (re-)install anything keyed on its
    /// network lease, which moves across restarts.
    async fn machine_ready(&self, machine: &str);

    /// The guest-side commands that mount whatever the lab's smbd exports for
    /// `machine`. Record any shares deferred by reload in the mount report.
    async fn smb_mount_plan(
        &self,
        machine: &str,
        os: crate::smb::OsHint,
        report: &super::mount_report::MountReport,
    ) -> Vec<crate::smb::MountStep>;
}

/// Everything a lab can boot, attach to a segment, and drive through the
/// agent.
///
/// Implemented by [`super::vm::VmInstance`] and
/// [`super::container::ContainerInstance`]; obtained from
/// [`super::lab::LabRuntime::machine`].
#[async_trait::async_trait]
pub trait Machine: Send + Sync + 'static {
    async fn set_balloon_target(&self, _target_mib: u64) -> Result<()> {
        Err(crate::proto::CommandError::unsupported("balloon requires a VM").into())
    }

    async fn debug_available(&self) -> bool {
        false
    }

    async fn debug(
        &self,
        _request: vmlab_hv_proto::debug::DebugRequest,
    ) -> Result<vmlab_hv_proto::debug::DebugResponse> {
        Err(crate::proto::CommandError::unsupported(
            "this machine does not provide the debug feature",
        )
        .into())
    }
    // ---- identity ---------------------------------------------------------

    fn name(&self) -> &str;
    fn kind(&self) -> MachineKind;
    /// CPU architecture the machine runs (`x86_64`, `aarch64`, `riscv64`).
    fn arch(&self) -> String;
    /// Guest OS family, for callers that must shape a command line for it.
    fn guest_os(&self) -> GuestOs;
    /// The guest OS profile this machine effectively runs (§5.3) — a VM's may
    /// have come from its template rather than from its own block, which only
    /// the machine can answer. `None` when nothing named one.
    ///
    /// Asked for by the profile-sourced layer of a resolution the machine
    /// itself takes no part in — the dev defaults in [`crate::dev`] are the
    /// first — so the answer is the profile, not the thing resolved from it.
    fn profile(&self) -> Option<String>;
    /// What the guest clock does across a restore (§7.3): the machine's own
    /// declaration, never inherited.
    fn clock(&self) -> model::Clock {
        model::Clock::default()
    }
    fn nics(&self) -> &[model::Nic];
    fn macs(&self) -> &[MacAddr];
    /// The machine's declared identities, else its template's (§19.2), in order.
    /// Reported by the machine and not looked up in the lab file: a caller
    /// holding a machine has everything about it.
    fn logins(&self) -> Vec<model::Login>;
    /// Host socket re-exposing one agent terminal session as a raw byte pipe.
    fn term_session_sock(&self, id: u32) -> PathBuf;

    /// The virtiofsd the host running this machine serves shares with
    /// ([`Hypervisor::virtiofsd`](super::hypervisor::Hypervisor::virtiofsd)).
    ///
    /// Exposed here because the decision it feeds is taken twice: once per
    /// machine as it starts (a vhost-user-fs device cannot hotplug, so the
    /// transport is fixed then) and once for the lab, when the share plan
    /// works out what `smbd` must export. Both must read the same host, or a
    /// substituted one disagrees with itself.
    fn virtiofsd(&self) -> Option<crate::qemu::virtiofsd::Virtiofsd>;

    /// Whether this machine's hypervisor serves its virtio-fs itself, in
    /// which case [`virtiofsd`](Machine::virtiofsd) describes that device and
    /// not the host's daemon.
    fn virtiofs_in_process(&self) -> bool {
        false
    }

    /// Host socket for the i-th NIC of the current run.
    fn nic_sock(&self, i: usize) -> PathBuf;

    /// Whether this machine can consume a pre-opened tap fd (the afxdp fast
    /// path), or only a stream socket. A hardware fact about how its command
    /// line is built, not a preference.
    fn takes_tap_fds(&self) -> bool {
        false
    }

    /// Wire format selected before attachment, without an in-band handshake.
    fn net_framing(&self) -> crate::net::framing::FramingMode {
        crate::net::framing::FramingMode::Raw
    }

    /// The word this machine's events name it under (`vm.stopped` vs
    /// `container.stopped`). Reported, like [`kind`](Machine::kind), so the
    /// event vocabulary stays what clients already parse without a caller
    /// asking what it is holding.
    fn event_subject(&self) -> &'static str;

    /// `.vmlab/<kind>s/<name>` — the disks, overlays and firmware state a
    /// destroy removes.
    fn local_dir(&self) -> &Path;
    /// `$XDG_RUNTIME_DIR/...` — this run's sockets.
    fn run_dir(&self) -> &Path;
    /// Every qcow2 the machine writes, in the order its snapshots address
    /// them: a VM's `disk0.qcow2` then each `disk-<name>.qcow2`, a
    /// container's `scratch.qcow2`. What a freeze freezes (§21.1).
    fn disk_paths(&self) -> Vec<PathBuf>;

    /// External binaries that must be on PATH before this machine can boot,
    /// so a missing package surfaces as one clear error rather than a spawn
    /// failure mid-`up`.
    fn required_binaries(&self) -> Vec<String>;

    /// Host settings required by resolved hardware, checked for every target
    /// after pulls and before any machine boots.
    fn check_host_config(&self) -> Result<()> {
        Ok(())
    }

    /// Refuse when the disks this machine already has cannot boot under its
    /// declaration — a VM's clone of a template the lab file no longer names
    /// (§7.1). `up` asks every target before anything downloads or boots, so
    /// the refusal is the whole of what it did. A container refuses a writable
    /// layer made over another image than the one pinned now (§18).
    fn check_disks(&self) -> Result<()> {
        Ok(())
    }

    /// This machine as the interface, so the default methods can share one
    /// polling loop. `impl Machine for T { fn as_machine(&self) -> &dyn Machine { self } }`
    /// — trait upcasting would make it unnecessary, and this goes when it lands.
    fn as_machine(&self) -> &dyn Machine;

    // ---- power ------------------------------------------------------------

    async fn state(&self) -> PowerState;
    async fn is_ready(&self) -> bool;
    /// Graceful stop ladder, or an immediate kill when `force`.
    async fn stop(&self, force: bool) -> Result<()>;
    /// The longest a graceful [`stop`](Self::stop) begun now can take: the
    /// sum of every wait its ladder may run out. Zero for a machine with
    /// nothing running. The default is the longest ladder a VM that acts on
    /// ACPI climbs.
    async fn stop_wait(&self) -> Duration {
        use super::stop_plan::{BOOTING_AGENT_WAIT, RUNG_EXIT_WAIT};
        BOOTING_AGENT_WAIT + RUNG_EXIT_WAIT * 3
    }

    /// Exit the emulator *gracefully*, flushing block-device caches first.
    ///
    /// The direct seal for guests with no ACPI (DOS, Win 3.x): it skips the
    /// ladder's agent and ACPI rungs, which such a guest ignores, and goes
    /// straight to the clean quit the ladder only reaches after their
    /// timeouts. The default falls back to the
    /// ladder for a machine with no such control channel.
    async fn poweroff(&self) -> Result<()> {
        self.stop(false).await?;
        self.wait_state(PowerState::Stopped, POWEROFF_SETTLE).await
    }

    /// Eject the medium from this machine's install CD-ROM — the drive a
    /// VM's `cdrom =` (or a template build's `source "iso"`) attaches — and
    /// no other drive. Forced, since an installer locks the tray. The medium
    /// stays out until the emulator restarts; a guest reboot inside the same
    /// run keeps it out, which is the point: an installer that reboots from
    /// CD falls through to the disk. Ejecting twice is not an error.
    ///
    /// The default is the refusal for a machine with no such drive.
    async fn eject_cdrom(&self) -> Result<()> {
        Err(no_install_cdrom(self.name()))
    }

    /// Boot this machine, wiring its NICs into the lab fabric and reporting
    /// its lifecycle on the lab's event log. A no-op when it is already up.
    ///
    /// The kind-specific work — a template clone and segment attachments for a
    /// VM, an image spec for a container — is implementation. What both need
    /// from the lab arrives through [`LabServices`].
    async fn start(
        self: Arc<Self>,
        lab: Arc<dyn LabServices>,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()>;

    /// Roll this machine back to `snap` (PRD §7.3).
    ///
    /// `online` is the power state recorded at capture, and it is the whole
    /// contract: an online snapshot resumes running exactly where it was
    /// (booting the machine first if it is off), an offline one leaves it
    /// stopped. The caller has already checked [`snapshot_pin`](Machine::snapshot_pin).
    async fn restore(
        self: Arc<Self>,
        lab: Arc<dyn LabServices>,
        snap: &str,
        online: bool,
    ) -> Result<()>;

    /// The restore of an online snapshot, with the guest left paused after
    /// its load (PRD §7.3). A lab-wide restore loads every machine this way
    /// and lets them run together through
    /// [`resume_restored`](Machine::resume_restored), so no restored guest
    /// talks on the lab network to one that is still at the present.
    ///
    /// Answers whether the guest was left paused. A machine that cannot hold
    /// its guest restores as [`restore`](Machine::restore) does, running, and
    /// answers `false`.
    async fn restore_paused(
        self: Arc<Self>,
        lab: Arc<dyn LabServices>,
        snap: &str,
    ) -> Result<bool> {
        self.restore(lab, snap, true).await.map(|()| false)
    }

    /// Let a guest that [`restore_paused`](Machine::restore_paused) left
    /// paused run, and do what [`restore`](Machine::restore) does after its
    /// guest runs again.
    async fn resume_restored(self: Arc<Self>, _lab: Arc<dyn LabServices>) -> Result<()> {
        Ok(())
    }

    /// Whether a restore of `snap` can run on this machine as it is now,
    /// asked before anything moves (PRD §7.3). `online` is the record's, as
    /// for [`restore`](Machine::restore). It reads and changes nothing: no
    /// stop, no boot, no write to a disk.
    ///
    /// A lab-wide restore asks every machine before it rewinds the first, so
    /// that one machine's refusal does not leave the lab at two points in
    /// time. What only the rewind itself can find out is not asked here.
    async fn check_restore(&self, _snap: &str, _online: bool) -> Result<()> {
        Ok(())
    }

    /// Wait for the exit monitor to settle the power state.
    async fn wait_state(&self, want: PowerState, timeout: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        while self.state().await != want {
            if tokio::time::Instant::now() > deadline {
                bail!(
                    "{}: still {:?} after {timeout:?}",
                    self.name(),
                    self.state().await
                );
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }

    /// How long a caller waits for this machine to become ready before giving
    /// up. A container's entrypoint starts fast and its healthcheck governs
    /// the rest; a VM may be running a first-boot provision through a Windows
    /// settle reboot.
    ///
    /// Readiness policy lives here and nowhere else: callers pass
    /// `m.ready_timeout()`, never a literal, so a VM cannot wait one budget
    /// through one path and another through the next.
    fn ready_timeout(&self) -> Duration {
        DEFAULT_READY_TIMEOUT
    }

    /// What `up` says about this machine before it boots: something it was
    /// declared with that this launch will not give it, said rather than
    /// refused (§5.2). Nothing, unless the kind has a reason.
    fn launch_warnings(&self) -> Vec<String> {
        Vec::new()
    }

    /// Guest-initiated resets on the current run, even before the
    /// first agent handshake. Absent without a supporting control channel.
    async fn reset_watch(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }

    /// Wait until the machine is fully usable: agent up and any first-boot
    /// work complete (PRD §10.3).
    ///
    /// The only implementation. There used to be four, with three different
    /// timeout budgets, and which one ran depended on whether the caller held
    /// a concrete machine or this interface — see [`ready_timeout`](Machine::ready_timeout).
    async fn wait_ready(&self, timeout: Duration) -> Result<()> {
        wait_until(self.as_machine(), timeout, "ready", |m| {
            Box::pin(m.is_ready())
        })
        .await
    }

    // ---- first boot (PRD §6.1) ---------------------------------------------

    /// The provision script this machine must run once, before it can be
    /// reported ready. `None` when it carries none, or when it already ran for
    /// this instantiation.
    fn pending_first_boot(&self) -> Option<FirstBootProvision> {
        None
    }

    /// Fail unless the account agreed to run this script on the host, when it
    /// is from a template store that members share (T4 of
    /// `docs/plans/machine-install/DESIGN.md`).
    fn check_first_boot(&self, _script: &str) -> Result<()> {
        Ok(())
    }

    /// Record that the first-boot provision completed and report ready.
    async fn first_boot_done(&self) -> Result<()> {
        Ok(())
    }

    // ---- agent ------------------------------------------------------------

    /// The vmlab-agent channel, connecting on first use.
    async fn agent(&self) -> Result<AgentHandle>;
    /// The emulator's host process id while it runs — what `machine.stats`
    /// reads the host CPU figure from ([`super::host_cpu`]).
    async fn emulator_pid(&self) -> Option<u32> {
        None
    }
    /// Whether this machine has an agent channel at all. `false` for a
    /// vintage guest whose profile predates virtio-serial — no terminal, exec,
    /// copy or readiness is possible, and no amount of waiting changes that.
    fn has_agent_channel(&self) -> bool {
        true
    }

    /// Forget a recently failed handshake so the next [`agent`](Machine::agent)
    /// call reconnects immediately — used right after installing or starting an
    /// agent. Unlike dropping the connection this never touches a live handle
    /// another task may be using.
    async fn clear_agent_failure(&self) {}

    /// Where this machine's agent came from (§19.4). The default is the
    /// ordinary case — an agent sealed into whatever the machine boots — so a
    /// machine whose agent ships with the host says so rather than every other
    /// machine having to say it does not.
    fn agent_origin(&self) -> AgentOrigin {
        AgentOrigin::Image
    }

    /// The agent stamp this machine's artefact sealed at build (§6.1) —
    /// `None` where it sealed none: a scratch machine, a template built with
    /// `agent = false`, or one whose agent is not sealed into anything it
    /// boots. What `up`'s agent refresh (§19.4) falls back on for an agent
    /// whose handshake carries no stamp.
    fn sealed_agent_version(&self) -> Option<String> {
        None
    }

    /// Whether this machine's agent rides the legacy tier's ISA serial
    /// channel (§7.4) — the C or HolyC agent, which nothing can replace over
    /// its own channel.
    fn agent_on_legacy_tier(&self) -> bool {
        false
    }

    /// Whether the agent answers a ping *right now* — unlike the sticky
    /// [`is_agent_up`](Machine::is_agent_up) this goes false mid-reboot.
    async fn agent_answering(&self) -> bool;

    /// Whether the agent has answered at least once since this machine
    /// started. Weaker than [`is_ready`](Machine::is_ready), which also waits
    /// for first-boot work, and stickier than
    /// [`agent_answering`](Machine::agent_answering), which drops mid-reboot.
    async fn is_agent_up(&self) -> bool {
        self.agent_answering().await
    }

    /// Wait until the agent has answered at least once.
    async fn wait_agent_up(&self, timeout: Duration) -> Result<()> {
        wait_until(self.as_machine(), timeout, "agent-up", |m| {
            Box::pin(m.is_agent_up())
        })
        .await
    }

    /// Wait until the agent answers a live ping — what a first-boot script
    /// that rebooted its own guest waits on, since QEMU never left `Running`
    /// and the sticky flags never dropped.
    async fn wait_agent_answering(&self, timeout: Duration) -> Result<()> {
        wait_until(self.as_machine(), timeout, "agent-answering", |m| {
            Box::pin(m.agent_answering())
        })
        .await
    }

    /// An opaque string that is the same for the whole of one guest boot and
    /// different after any reboot ([`super::boot_id`]). Read over the agent's
    /// `exec`, so it needs the agent answering, and fails by name on a family
    /// with no boot identity to read.
    async fn boot_id(&self) -> Result<String> {
        super::boot_id::read(self.as_machine()).await
    }

    /// Wait until [`boot_id`](Machine::boot_id) answers something other than
    /// `since`, and return it — the reboot signal [`agent_answering`]
    /// (Machine::agent_answering) cannot give, since a guest that reboots
    /// between two pings answers the next one through the new boot's agent.
    /// Failed probes while the guest is down are expected and tolerated.
    async fn wait_rebooted(&self, since: &str, timeout: Duration) -> Result<String> {
        super::boot_id::wait_changed(self.name(), since, timeout, super::boot_id::POLL, || {
            self.boot_id()
        })
        .await
    }

    /// Ask the guest to reboot in place, leaving the machine running.
    ///
    /// Not every machine can: a container micro-VM restarts from a fresh
    /// rootfs, so anything the reboot was meant to make stick would be lost.
    /// The default refuses, and [`Capabilities::reboot`] reports it, so a
    /// caller learns this from the machine rather than from its kind.
    /// Keep the returned request alive through the reboot wait.
    async fn reboot_guest(&self) -> Result<Option<Arc<super::hypervisor::RebootRequest>>> {
        bail!(
            "{}: this machine cannot reboot in place (a container micro-VM \
             restarts from a fresh rootfs)",
            self.name()
        )
    }

    /// Whether [`reboot_guest`](Machine::reboot_guest) is available.
    fn can_reboot(&self) -> bool {
        false
    }

    /// [`agent`](Machine::agent), retrying transient handshake failures until
    /// `timeout`. A machine can be momentarily agent-less while claiming to be
    /// up — Windows first-boot ends in a settle reboot, and readiness is sticky
    /// across guest reboots — so one failed handshake must not fail a caller.
    /// Hard failures (stopped, or a vintage guest with no agent channel)
    /// surface immediately.
    async fn wait_agent(&self, timeout: Duration) -> Result<AgentHandle> {
        retry_handshake(timeout, || self.agent()).await
    }

    // ---- replacing the agent (§19.4) --------------------------------------

    /// Hold this machine's agent channel for a replacement of the agent
    /// itself (§19.4): from here until the returned guard drops, every other
    /// caller of [`agent`](Machine::agent) waits — bounded by
    /// [`AGENT_REPLACEMENT_WAIT`] — instead of being handed a channel the
    /// replacement is about to restart out from under it, or a handshake
    /// with the agent being replaced. The push holds it from before the
    /// binary is sent until the new agent has answered a handshake under its
    /// own instance, so what a waiter gets afterwards is the new agent.
    ///
    /// A second replacement asked for while one is held waits for the first.
    /// The default holds nothing: a machine whose agent is never replaced
    /// (a container's ships with the host) has nothing to gate.
    async fn begin_agent_replacement(&self) -> AgentReplacement {
        AgentReplacement::none()
    }

    /// [`agent`](Machine::agent) for the holder of an [`AgentReplacement`],
    /// which does not wait on the gate it holds. The replacement reaches the
    /// agent it is replacing, and then the one that replaced it, through
    /// this and nothing else.
    async fn agent_during_replacement(&self) -> Result<AgentHandle> {
        self.agent().await
    }

    /// [`wait_agent`](Machine::wait_agent) over
    /// [`agent_during_replacement`](Machine::agent_during_replacement).
    async fn wait_agent_during_replacement(&self, timeout: Duration) -> Result<AgentHandle> {
        retry_handshake(timeout, || self.agent_during_replacement()).await
    }

    /// Per-NIC IPv4 addresses reported by the agent, matched to the configured
    /// NIC order by resolved MAC in one request.
    async fn guest_ips(&self) -> Result<Vec<Option<String>>> {
        let agent = self.agent().await?;
        let ifaces = agent.net_interfaces(Duration::from_secs(5)).await?;
        let macs: Vec<String> = self.macs().iter().map(ToString::to_string).collect();
        Ok(super::vm_agent::ipv4_by_mac(&ifaces, &macs))
    }

    /// First IPv4 address, or the address of a specific NIC (PRD §10.3).
    async fn guest_ip(&self, nic: Option<usize>) -> Result<String> {
        let ips = self.guest_ips().await?;
        let ip = match nic {
            Some(index) => ips.get(index).and_then(Clone::clone),
            None => ips.into_iter().flatten().next(),
        };
        ip.ok_or_else(|| anyhow!("{}: no IPv4 address reported by agent", self.name()))
    }

    // ---- snapshots (PRD §7.3) ---------------------------------------------

    /// Take a snapshot; returns whether it was online (running) or offline.
    async fn snapshot(&self, name: &str) -> Result<bool, SnapshotCaptureError>;
    async fn delete_snapshot(&self, name: &str) -> Result<()>;

    /// The artefact identity a snapshot of this machine is only valid
    /// against, recorded at capture and re-checked on restore.
    ///
    /// A container's scratch overlay (and any vmstate) means nothing without
    /// the same read-only rootfs, so it pins the image digest. A VM's
    /// snapshots live inside its own qcow2 chain and are always
    /// self-consistent, so it pins nothing.
    fn snapshot_pin(&self) -> Option<String> {
        None
    }

    /// The hypervisor this machine runs on (PRD §22): its own `hypervisor`,
    /// else the host config's default for its kind. Recorded on every
    /// snapshot, because an online one restores only under the hypervisor
    /// that took it. QEMU unless the machine says otherwise.
    fn hypervisor(&self) -> crate::config::hypervisor::HypervisorKind {
        crate::config::hypervisor::HypervisorKind::Qemu
    }

    fn hypervisor_fallback(&self) -> Option<String> {
        None
    }

    /// The snapshot digest of the machine description this machine was
    /// last started with under vmlab-hv, as hex (D32): what an online
    /// snapshot taken now is bound to, and what `vmlab snapshot list`
    /// compares a recorded one with. `None` when it has not started there.
    fn description_digest(&self) -> Option<String> {
        None
    }

    /// Whether the machine declares the window device (apps console AC4),
    /// which a shared app of the mode `console` needs. A container has none.
    fn window_device(&self) -> bool {
        false
    }

    /// Plug or unplug the emulated USB network adapter on an Apple M1 Type C port.
    async fn typec_plug(&self, _port: u8, _plugged: bool) -> Result<()> {
        anyhow::bail!("Type C USB network adapters require an Apple M1 VM")
    }

    // ---- host USB passthrough (PRD §5.2.1) ---------------------------------

    /// Whether this machine can take a host USB device now: running, and
    /// booted with the controller one attaches to. The default is the
    /// container's answer — a micro-VM has no USB bus to offer.
    async fn usb_ready(&self) -> Result<()> {
        bail!(crate::usb::container_refusal(self.name()))
    }

    /// Hot-plug the device `plan` decided on, and track it.
    async fn usb_attach(
        &self,
        plan: &crate::usb::AttachPlan,
        reservation: super::usb::Reservation,
    ) -> Result<crate::usb::Attachment> {
        let _ = (plan, reservation);
        bail!(crate::usb::container_refusal(self.name()))
    }

    /// Unplug the attachment with qdev id `qdev_id` and stop tracking it —
    /// tracking goes even when QEMU no longer knows the device, so a removal
    /// that cannot complete never leaves a phantom attachment behind.
    async fn usb_detach(&self, qdev_id: &str) -> Result<crate::usb::Attachment> {
        let _ = qdev_id;
        bail!(crate::usb::container_refusal(self.name()))
    }

    /// Remove tracked attachments already returned by the hypervisor.
    async fn usb_take_deleted(&self) -> Vec<crate::usb::Attachment> {
        Vec::new()
    }

    /// The host devices this machine holds now. Runtime only: a stop clears
    /// them.
    async fn usb_attached(&self) -> Vec<crate::usb::Attachment> {
        Vec::new()
    }

    // ---- capability surfaces ----------------------------------------------

    /// The machine's framebuffer, if it reports one.
    ///
    /// Absence is a fact about this machine, not about its kind: no container
    /// reports a display today because QEMU starts container micro-VMs with no
    /// display device, and one running a display server would report one by
    /// overriding this — with every screen operation working unchanged. The
    /// default is `None`, so a new machine kind is display-less until it says
    /// otherwise.
    fn display(self: Arc<Self>) -> Option<Display> {
        None
    }

    /// The last `lines` lines of the machine's console log.
    fn console_log(&self, lines: usize) -> Option<Result<String>> {
        let _ = lines;
        None
    }

    /// The file [`Machine::console_log`] reads, for a follower that reads it
    /// by offset.
    fn console_log_file(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// The latest healthcheck verdict, when the machine declares one.
    /// `None` means "no check, or no report yet" — a machine with no
    /// healthcheck is healthy once it is ready.
    async fn health(&self) -> Option<bool> {
        None
    }

    /// Whether this machine declares a healthcheck at all. Distinct from
    /// [`health`](Machine::health) returning `None`, which also covers "declared,
    /// but has not reported yet".
    fn has_healthcheck(&self) -> bool {
        false
    }

    /// Whether this machine is healthy right now: its healthcheck's latest
    /// verdict, or plain readiness when it declares none.
    ///
    /// A machine with no healthcheck answers `true` once it is ready rather
    /// than reporting the capability missing. That is deliberate and predates
    /// this interface: `is_healthy` is a gate lab authors write `if
    /// m.is_healthy()` around, and failing it on every machine that declares
    /// no check would break every script that does. [`Capabilities::healthcheck`]
    /// is how a caller learns whether the answer means anything.
    async fn is_healthy(&self) -> bool {
        match self.health().await {
            Some(healthy) => healthy,
            None if self.has_healthcheck() => false,
            None => self.is_ready().await,
        }
    }

    // ---- shared folders (PRD §7.5, §18) -------------------------------------

    /// Hand the machine the credentials its guest mounts the lab's SMB server
    /// with. Called once smbd is up, for machines whose guest does the mount
    /// itself rather than being driven from the host.
    async fn smb_ready(&self, gateway: std::net::Ipv4Addr, username: &str, password: &str) {
        let _ = (gateway, username, password);
    }

    /// Mount this machine's shares from inside the guest, once it is ready.
    ///
    /// Spawned per machine by `up` and expected to take its time — Windows
    /// needs minutes before `net use` stops returning error 67 — so it waits
    /// for readiness itself rather than making the wave wait on the retry
    /// window, recording how far it got in `report` for `up` to print. A
    /// no-op for machines whose guest mounts its own folders (a container's
    /// init does it from the spec it was handed).
    async fn mount_shares(
        self: Arc<Self>,
        lab: Arc<dyn LabServices>,
        report: Arc<super::mount_report::MountReport>,
    ) {
        let _ = (lab, report);
    }

    // ---- teardown ------------------------------------------------------------

    /// Forget the persisted artefacts a destroy invalidated. The lab has
    /// already removed this machine's directories; anything it recorded about
    /// them in lab state is the machine's to clear.
    async fn forget_artefacts(&self, state: &mut MachineState) {
        let _ = state;
    }

    // ---- projection --------------------------------------------------------

    /// This machine's kind-specific half of [`MachineStatus`] — the variant
    /// only this adapter can fill (ADR-0004).
    async fn status_detail(&self) -> MachineDetail;
}

/// Template payload compiled by the host before a machine becomes ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstBootProvision {
    pub(crate) template: String,
    pub(crate) script: crate::scripting::EmbeddedWscript,
}

/// Blanket helpers that need `Arc<dyn Machine>` rather than `&dyn Machine`.
impl dyn Machine {
    /// Everything this machine can do beyond the universal operations.
    /// Agent features come from a live handshake, so a machine that is up but
    /// not yet answering reports an empty list rather than a guess.
    pub async fn capabilities(self: &Arc<Self>) -> Capabilities {
        Capabilities {
            debug: self.debug_available().await,
            kind: self.kind(),
            display: self.clone().display().is_some(),
            console_log: self.console_log(1).is_some(),
            reboot: self.can_reboot(),
            healthcheck: self.has_healthcheck(),
            agent: self.agent_features().await,
        }
    }

    /// What this machine's agent advertised at handshake, or nothing at all
    /// when none is answering — which is a live fact about the machine, not a
    /// property of its kind.
    pub async fn agent_features(self: &Arc<Self>) -> Vec<String> {
        match self.agent().await {
            Ok(handle) => handle.info().features,
            Err(_) => Vec::new(),
        }
    }

    /// This machine's line in `status`.
    ///
    /// `cached` and `dev` are left empty here: whether a registry download is
    /// still pending, and which machine is the lab's dev machine, are both
    /// lab-level knowledge, and [`super::lab::LabRuntime::status`] fills them
    /// in.
    pub async fn status(self: &Arc<Self>) -> MachineStatus {
        let ready = self.is_ready().await;
        let state = self.state().await;
        let assigned = if ready {
            self.guest_ips()
                .await
                .unwrap_or_else(|_| vec![None; self.nics().len()])
        } else {
            vec![None; self.nics().len()]
        };
        // After the address lookup, which asks the agent: an agent that
        // restarted in the guest is handshaken again on the way, so the stamp
        // this line reports is the one answering now.
        let detail = self.status_detail().await;
        // An in-place reset can clear readiness during the agent lookup.
        let ready = ready && self.is_ready().await;
        let nics = self
            .nics()
            .iter()
            .enumerate()
            .map(|(i, nic)| NicStatus {
                segment: nic.segment.clone(),
                mac: self.macs().get(i).map(ToString::to_string),
                static_ip: nic.ip.map(|a| a.to_string()),
                ip: assigned.get(i).and_then(Clone::clone),
            })
            .collect();
        MachineStatus {
            name: self.name().to_string(),
            label: MachineLabel::derive(state, ready, &detail),
            state,
            ready,
            ip: assigned.iter().flatten().next().cloned(),
            nics,
            logins: crate::status::LoginStatus::from_logins(&self.logins()),
            cached: true,
            // Lab-level, like `cached`: `@dev` is per-machine but *the*
            // default dev machine depends on what the rest of the lab
            // declares, so `LabRuntime::status` fills this in (§19.1).
            dev: None,
            // Lab-level too: divergence is recorded in the lab's persisted
            // state, which the machine does not hold (§19.4).
            agent_diverged: false,
            // And the recording: the lab daemon owns it (§11.1).
            recording: None,
            hypervisor: self.hypervisor(),
            hypervisor_fallback: self.hypervisor_fallback(),
            detail,
        }
    }
}

// ---- shared implementation details -----------------------------------------

/// [`Machine::eject_cdrom`]'s refusal for a machine that has no install
/// CD-ROM, naming it and saying which machines do.
/// Named by capability, like every other refusal on the interface.
pub(super) fn no_install_cdrom(name: &str) -> anyhow::Error {
    anyhow!(
        "machine `{name}` has no install CD-ROM to eject — only a VM with a \
         `cdrom` attachment, or a template build from `source \"iso\"`, has one"
    )
}

/// [`Machine::poweroff`] for a machine a hypervisor is running: a clean
/// [`Control::quit`](super::hypervisor::Control::quit), then wait for the exit
/// monitor to settle.
///
/// The quit is expected to fail — QEMU exits, so the connection drops
/// mid-request — and a machine that is already down has no channel at all. The
/// power state is the only answer that matters, so it is the only thing
/// checked.
pub(super) async fn quit_and_settle(
    m: &dyn Machine,
    control: Option<Arc<dyn super::hypervisor::Control>>,
) -> Result<()> {
    if let Some(control) = control {
        let _ = control.quit().await;
    }
    m.wait_state(PowerState::Stopped, POWEROFF_SETTLE).await
}

/// One polling wait, behind every "wait until …" on this interface: settle at
/// 250ms, give up early when the machine stopped underneath (nothing it is
/// waiting on can happen now), and name the machine and the budget on
/// timeout.
async fn wait_until(
    m: &dyn Machine,
    timeout: Duration,
    what: &str,
    probe: impl for<'a> Fn(&'a dyn Machine) -> futures::future::BoxFuture<'a, bool>,
) -> Result<()> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if probe(m).await {
            return Ok(());
        }
        if m.state().await == PowerState::Stopped {
            bail!("{} stopped while waiting for {what}", m.name());
        }
        if tokio::time::Instant::now() >= deadline {
            bail!("{}: not {what} after {timeout:?}", m.name());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// How long a caller of [`Machine::agent`] waits for a replacement of the
/// agent in progress ([`Machine::begin_agent_replacement`]) before giving up.
/// A push stages the binary, swaps it, restarts the service and waits up to
/// two minutes for the new agent's handshake; this is that, with room, so a
/// waiter outlasts a slow guest and still fails by name on a wedged one.
pub const AGENT_REPLACEMENT_WAIT: Duration = Duration::from_secs(240);

/// The agent of one machine is being replaced (§19.4) — what
/// [`Machine::begin_agent_replacement`] hands the push, and what every
/// other [`Machine::agent`] call waits on until it drops. A guard rather
/// than a flag: a push that fails, or whose task is gone, reopens the
/// channel by dropping it, so nothing can leave the machine gated for good.
#[must_use = "the agent channel is held only while this is alive"]
pub struct AgentReplacement {
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl AgentReplacement {
    /// Holds nothing — the gate of a machine whose agent is never replaced.
    pub fn none() -> Self {
        Self { _permit: None }
    }
}

/// `connect` retried on transient handshake failures until `timeout` — the
/// loop behind [`Machine::wait_agent`], shared with the replacement's own
/// reconnect so the two cannot drift.
async fn retry_handshake<F, Fut>(timeout: Duration, mut connect: F) -> Result<AgentHandle>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<AgentHandle>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match connect().await {
            Ok(agent) => return Ok(agent),
            Err(e) => {
                // A permanent reason will not improve with waiting.
                // Anything untyped is treated as permanent too: guessing
                // that an unknown failure is retryable is how a caller
                // ends up blocked for the whole timeout on a real fault.
                let transient =
                    AgentUnavailable::of(&e).is_some_and(AgentUnavailable::is_transient);
                if !transient || tokio::time::Instant::now() >= deadline {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

/// What an operation that needs the guest says when the guest is asleep
/// (ACPI S3, or the system sleep of the Apple M1): the state by name, how to
/// wake it, and how to stop it sleeping.
///
/// A [`Conflict`](crate::proto::ErrorCode::Conflict) — the machine exists and
/// its state forbids the request — carried as a `CommandError` so a plain `?`
/// in a handler keeps the code. Deliberately not an [`AgentUnavailable`]:
/// waiting does not wake a sleeping guest, so nothing should retry it, and
/// [`Machine::wait_agent`] treats what it cannot classify as permanent.
pub fn suspended_error(machine: &str) -> anyhow::Error {
    crate::proto::CommandError::conflict(format!(
        "{machine} is suspended: the guest went to sleep and nothing in it answers \
         until it is woken — wake it with `vmlab vm start {machine}`, or set \
         `prevent_sleep = true` on the VM to keep it awake"
    ))
    .into()
}

/// Why a machine's agent channel could not be reached.
///
/// The distinction that matters to a caller is whether waiting could change
/// the answer. A stopped machine and a vintage guest with no agent channel
/// will never answer; a failed handshake often will, because a machine can be
/// briefly agent-less while claiming to be up — Windows first-boot ends in a
/// settle reboot, and readiness is sticky across guest reboots.
///
/// Carried inside `anyhow::Error`, so the 21 call sites that only want a
/// message are untouched and the few that must branch use
/// [`AgentUnavailable::of`].
#[derive(Debug, thiserror::Error)]
pub enum AgentUnavailable {
    #[error("{0}: not running")]
    NotRunning(String),
    #[error(
        "{0}: this guest profile has no agent channel (vintage guest) — \
         no interactive terminal is possible"
    )]
    NoChannel(String),
    #[error("{machine}: {message}")]
    Handshake { machine: String, message: String },
}

impl AgentUnavailable {
    /// Whether retrying could succeed.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Handshake { .. })
    }

    /// Recover the typed reason from an error returned by
    /// [`Machine::agent`], if that is what it is.
    pub fn of(err: &anyhow::Error) -> Option<&AgentUnavailable> {
        err.downcast_ref::<AgentUnavailable>()
    }
}

/// Whether a connect honours the failed-handshake backoff
/// ([`AgentSlot::dial`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backoff {
    /// Answer from a failure in the last 30 s without dialling: spares a
    /// guest with no agent the handshake timeout on every call.
    Honour,
    /// Always dial: a replacement expects its own restart to fail a
    /// handshake, and must see the new agent the moment it answers.
    Skip,
}

/// The cached-connection half of a machine's agent channel, shared by both
/// adapters: one live handle, plus when the last handshake failed so
/// agent-less guests don't pay the timeout on every call.
///
/// The "no agent answering" advice stays with the adapter — a VM wants a
/// template rebuild, a container wants its guest boot asset rebuilt — so
/// [`connect`](Self::connect) takes the hint rather than owning one.
pub(super) struct AgentSlot {
    /// Whether the channel is ISA serial, where the guest speaks first
    /// ([`Greeting::GuestFirst`]).
    guest_first: std::sync::atomic::AtomicBool,
    /// What is left of the fallback hellos a silent ISA-serial guest may
    /// get ([`FallbackHello`]). Unarmed until the machine's start arms it.
    fallback: std::sync::Mutex<FallbackHello>,
    handle: tokio::sync::Mutex<Option<AgentHandle>>,
    failed_at: tokio::sync::Mutex<Option<std::time::Instant>>,
    /// The version the last successful handshake reported, kept apart from
    /// `handle` so a status read never waits behind a connect in progress.
    answered: std::sync::Mutex<Option<String>>,
    /// One permit, held by a replacement of the agent (§19.4) for as long as
    /// it runs. [`connect`](Self::connect) waits for it to be free before it
    /// hands a channel out, so nobody lands on the agent being replaced or on
    /// the connection the replacement is about to shut down; the replacement
    /// itself reconnects through
    /// [`connect_during_replacement`](Self::connect_during_replacement).
    replacing: Arc<tokio::sync::Semaphore>,
    /// Run on every fresh handshake before the handle is handed out: the
    /// guest-clock check of §7.3 ([`super::boot_clock`]), installed by the
    /// machine at each start.
    on_handshake: std::sync::Mutex<Option<super::boot_clock::HandshakeHook>>,
    /// How long a connect waits on a cached connection that missed its first
    /// ping ([`PING_GRACE`]; shorter in tests).
    grace: Duration,
    /// Whether the guest is asleep (ACPI S3), as the machine's sleep watch
    /// last said ([`note_sleep`](Self::note_sleep)). A sleeping guest answers
    /// no ping, and its silence says nothing about its connection.
    asleep: std::sync::atomic::AtomicBool,
    /// Counts the guest's sleep transitions, so a ping or a handshake can
    /// tell that the guest slept or woke while it was in flight.
    sleep_changes: std::sync::atomic::AtomicU64,
}

impl Default for AgentSlot {
    fn default() -> Self {
        Self {
            guest_first: std::sync::atomic::AtomicBool::new(false),
            fallback: std::sync::Mutex::new(FallbackHello::default()),
            handle: tokio::sync::Mutex::new(None),
            failed_at: tokio::sync::Mutex::new(None),
            answered: std::sync::Mutex::new(None),
            replacing: Arc::new(tokio::sync::Semaphore::new(1)),
            on_handshake: std::sync::Mutex::new(None),
            grace: PING_GRACE,
            asleep: std::sync::atomic::AtomicBool::new(false),
            sleep_changes: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

/// What [`AgentSlot::check_cached`] found.
enum Checked<'a> {
    /// The cached connection can be reused.
    Live(AgentHandle),
    /// The cached connection is open but its agent has not answered yet; kept.
    Slow,
    /// The cached connection is open and silent because the guest is asleep
    /// (ACPI S3); kept, for the agent that answers on it after the wake.
    Asleep,
    /// Nothing usable was cached, or the dead connection is gone now: the
    /// slot, locked, for the caller's handshake. It may hold a connection
    /// another caller made meanwhile.
    Empty(tokio::sync::MutexGuard<'a, Option<AgentHandle>>),
}

impl AgentSlot {
    pub fn for_transport(transport: crate::profiles::AgentTransport) -> Self {
        let slot = Self::default();
        slot.set_transport(transport);
        slot
    }

    pub fn set_transport(&self, transport: crate::profiles::AgentTransport) {
        self.guest_first
            .store(transport.is_uart(), std::sync::atomic::Ordering::Relaxed);
    }

    /// Arm the fallback hello for the boot that starts now
    /// ([`FallbackHello`]). `agent_expected` is whether this guest is known
    /// to hold an agent: its template records one, and it is not the VM of
    /// a template build. Without it the host never speaks first on COM1.
    pub fn arm_fallback_hello(&self, agent_expected: bool) {
        *self.fallback.lock_recover() = FallbackHello::armed(agent_expected);
    }

    /// [`arm_fallback_hello`](Self::arm_fallback_hello) for an expected
    /// agent, as if the boot had started at `start`.
    #[cfg(test)]
    pub(super) fn arm_fallback_hello_since(&self, start: std::time::Instant) {
        *self.fallback.lock_recover() = FallbackHello::armed_since(true, start);
    }

    /// The fallback hellos this boot has left.
    #[cfg(test)]
    pub(super) fn fallback_hellos_left(&self) -> u32 {
        self.fallback.lock_recover().tries_left
    }

    /// How this handshake may greet the guest. On ISA serial the host waits
    /// for a NUL announcement, which every current agent sends about
    /// once a second. An agent sealed into a template before that never
    /// speaks first, so a silent guest that is expected to hold an agent
    /// still gets a hello after the wait, from the budget of
    /// [`FallbackHello`]. A guest with no agent yet (Windows 9x Setup
    /// probing COM1 for a mouse) never gets one.
    fn greeting(&self) -> Greeting {
        if !self.guest_first.load(std::sync::atomic::Ordering::Relaxed) {
            return Greeting::HostFirst;
        }
        let fallback = self
            .fallback
            .lock_recover()
            .take_try(std::time::Instant::now());
        Greeting::GuestFirst { fallback }
    }

    async fn handshake(&self, sock: &Path, timeout: Duration) -> Result<AgentHandle> {
        AgentHandle::connect_serial(sock, timeout, self.greeting()).await
    }

    /// A slot whose connects wait `grace` on a silent connection, so tests
    /// need not wait out [`PING_GRACE`].
    #[cfg(test)]
    fn with_grace(grace: Duration) -> Self {
        Self {
            grace,
            ..Self::default()
        }
    }

    /// The guest went to sleep (ACPI S3) or woke, as the machine's sleep
    /// watch saw it. While it sleeps a connect neither replaces a silent
    /// connection nor records a failed handshake, and a wake forgets the
    /// failure a connect recorded before the daemon knew of the sleep: the
    /// agent that went silent is the one that answers after the wake, on the
    /// connection it had, so the next connect must reach it at once.
    pub async fn note_sleep(&self, asleep: bool) {
        use std::sync::atomic::Ordering;
        if self.asleep.swap(asleep, Ordering::SeqCst) != asleep {
            self.sleep_changes.fetch_add(1, Ordering::SeqCst);
        }
        if !asleep {
            *self.failed_at.lock().await = None;
        }
    }

    fn asleep(&self) -> bool {
        self.asleep.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn sleep_changes(&self) -> u64 {
        self.sleep_changes.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Install what every fresh handshake runs from now on (see
    /// `on_handshake`), replacing the last start's.
    pub fn set_handshake_hook(&self, hook: super::boot_clock::HandshakeHook) {
        *self.on_handshake.lock_recover() = Some(hook);
    }

    /// Run the handshake hook on a handle that just handshook. Called with
    /// the slot's handle lock held, so a concurrent caller waits for it
    /// rather than racing a clock step; the hook talks to the handle it is
    /// given and never back through the slot.
    async fn handshook(&self, handle: &AgentHandle) {
        let hook = self.on_handshake.lock_recover().clone();
        if let Some(hook) = hook {
            hook(handle.clone()).await;
        }
    }

    /// Connect (or reuse), with the token handshake. A guest reboot or an
    /// agent restart leaves the old connection open but talking to a fresh
    /// agent instance, so a live handle is pinged before it is handed out, and
    /// a ping answered by another instance counts as no answer (see
    /// [`AgentHandle::ping`]): the handle is re-handshaken, so the version and
    /// features it reports are the running agent's. A dead one is shut down
    /// explicitly, because QEMU's chardev serves exactly one client and a
    /// half-dead connection would block every future connect.
    ///
    /// Waits first for any replacement of the agent in progress, so what it
    /// hands out afterwards is the agent that replaced it.
    pub async fn connect(&self, name: &str, sock: &Path, hint: &str) -> Result<AgentHandle> {
        self.wait_replaced(name).await?;
        self.dial(name, sock, hint, Backoff::Honour).await
    }

    /// Take the gate every other [`connect`](Self::connect) waits on, for a
    /// replacement of the agent (§19.4). Waits for a replacement already in
    /// progress rather than running beside it.
    pub async fn begin_replacement(&self) -> AgentReplacement {
        let permit = Arc::clone(&self.replacing)
            .acquire_owned()
            .await
            .expect("the replacement semaphore is never closed");
        AgentReplacement {
            _permit: Some(permit),
        }
    }

    /// Whether a replacement of the agent holds the gate right now.
    pub fn replacing(&self) -> bool {
        self.replacing.available_permits() == 0
    }

    /// Wait for a replacement in progress to finish, up to
    /// [`AGENT_REPLACEMENT_WAIT`]; past that, a handshake failure naming
    /// the replacement, which is transient (the replacement may yet end).
    async fn wait_replaced(&self, name: &str) -> Result<()> {
        if !self.replacing() {
            return Ok(());
        }
        match tokio::time::timeout(AGENT_REPLACEMENT_WAIT, self.replacing.acquire()).await {
            Ok(permit) => {
                drop(permit);
                Ok(())
            }
            Err(_) => Err(AgentUnavailable::Handshake {
                machine: name.to_string(),
                message: format!(
                    "its agent is still being replaced after {}s; the replacement did not \
                     come back (`vmlab vm restart {name}` loads whatever is installed)",
                    AGENT_REPLACEMENT_WAIT.as_secs()
                ),
            }
            .into()),
        }
    }

    /// [`connect`](Self::connect) without the wait on the replacement gate:
    /// what the holder of an [`AgentReplacement`] reconnects through.
    ///
    /// It also skips the failed-handshake backoff. A replacement restarts the
    /// agent on purpose, so a handshake that lands in the restart's gap is
    /// expected to fail, and the next one must actually dial: answering it
    /// from the backoff would hold the push on a failure that stopped being
    /// true the moment the new agent came up, until its wait ran out.
    pub async fn connect_during_replacement(
        &self,
        name: &str,
        sock: &Path,
        hint: &str,
    ) -> Result<AgentHandle> {
        self.dial(name, sock, hint, Backoff::Skip).await
    }

    /// Reuse the cached handle if it still answers or a synchronous exec
    /// occupies it, else handshake afresh unless backoff applies.
    async fn dial(
        &self,
        name: &str,
        sock: &Path,
        hint: &str,
        backoff: Backoff,
    ) -> Result<AgentHandle> {
        let sleep_changes = self.sleep_changes();
        let mut agent = match self.check_cached(name, self.grace, false).await {
            Checked::Live(handle) => return Ok(handle),
            Checked::Slow => unreachable!("only probes report a slow connection"),
            Checked::Asleep => return Err(suspended_error(name)),
            Checked::Empty(agent) => agent,
        };
        if let Some(handle) = agent.as_ref() {
            return Ok(handle.clone());
        }
        if backoff == Backoff::Honour {
            let failed = self.failed_at.lock().await;
            if let Some(at) = *failed
                && at.elapsed() < Duration::from_secs(30)
            {
                return Err(AgentUnavailable::Handshake {
                    machine: name.to_string(),
                    message: hint.to_string(),
                }
                .into());
            }
        }
        match self.handshake(sock, Duration::from_secs(5)).await {
            Ok(handle) => {
                *self.failed_at.lock().await = None;
                self.note_answered(&handle);
                *agent = Some(handle.clone());
                self.handshook(&handle).await;
                Ok(handle)
            }
            // A handshake that ran into the guest's sleep says nothing
            // about its agent: no backoff for the connects after the wake.
            Err(_) if self.asleep() => Err(suspended_error(name)),
            Err(e) => {
                tracing::warn!(machine = name, "agent: handshake failed: {e:#}");
                if self.sleep_changes() == sleep_changes {
                    *self.failed_at.lock().await = Some(std::time::Instant::now());
                }
                Err(AgentUnavailable::Handshake {
                    machine: name.to_string(),
                    message: format!("{e:#} — {hint}"),
                }
                .into())
            }
        }
    }

    /// Whether the agent answers right now, sharing (and populating) the
    /// cached handle. Bypasses the failed-handshake cache — pollers need
    /// prompt discovery, not exec-path backoff — with a shorter timeout.
    pub async fn probe(&self, sock: &Path) -> bool {
        // Not while it is being replaced: a probe that handshook with the
        // agent on its way out would cache a handle the replacement's own
        // reconnect then mistook for the agent that came back.
        if self.replacing() {
            return false;
        }
        let mut agent = match self
            .check_cached(&sock.display().to_string(), Duration::ZERO, true)
            .await
        {
            Checked::Live(_) => return true,
            // Not now, but nothing a new connection would do better: keep its
            // sessions for when the agent catches up.
            Checked::Slow | Checked::Asleep => return false,
            Checked::Empty(agent) => agent,
        };
        if agent.is_some() {
            return true;
        }
        match self.handshake(sock, Duration::from_secs(2)).await {
            Ok(handle) => {
                *self.failed_at.lock().await = None;
                self.note_answered(&handle);
                *agent = Some(handle.clone());
                self.handshook(&handle).await;
                true
            }
            Err(e) => {
                tracing::debug!(sock = %sock.display(), "agent: probe handshake failed: {e:#}");
                false
            }
        }
    }

    /// Ping the cached connection **without holding the slot's lock**, then
    /// act on the verdict only if that connection is still the cached one.
    ///
    /// The ping can take [`PING_GRACE`] on a silent guest, and the lock is
    /// what `drop` (an online restore, with the micro-VM paused), `cached`
    /// (the stop ladder) and every other caller take: none of them may wait
    /// out another caller's grace. A connection dropped or replaced while
    /// its ping was in flight is left alone, and the slot is looked at again
    /// (a shutdown also ends that ping at once).
    async fn check_cached(&self, who: &str, grace: Duration, keep_slow: bool) -> Checked<'_> {
        for _ in 0..3 {
            let Some(handle) = self.handle.lock().await.clone() else {
                break;
            };
            let sleep_changes = self.sleep_changes();
            let verdict = cached_verdict(&handle, who, grace, keep_slow).await;
            let mut agent = self.handle.lock().await;
            if !agent.as_ref().is_some_and(|h| h.same_connection(&handle)) {
                continue;
            }
            match verdict {
                Cached::Reuse => return Checked::Live(handle),
                Cached::Slow => return Checked::Slow,
                // The guest went to sleep under the ping (a caller checks
                // the power state before it connects, and the guest freezes
                // before the daemon hears of it). Its agent answers on this
                // connection after the wake, with its sessions.
                Cached::Gone if handle.is_open() && self.asleep() => {
                    tracing::info!(
                        agent = who,
                        "agent: silent because the guest is asleep; kept the connection"
                    );
                    return Checked::Asleep;
                }
                // It slept and woke under the ping: ask the woken guest.
                Cached::Gone if handle.is_open() && self.sleep_changes() != sleep_changes => {
                    continue;
                }
                Cached::Gone => {
                    if let Some(dead) = agent.take() {
                        dead.shutdown().await;
                    }
                    return Checked::Empty(agent);
                }
            }
        }
        Checked::Empty(self.handle.lock().await)
    }

    fn note_answered(&self, handle: &AgentHandle) {
        if handle.answered_fallback_hello() {
            self.fallback.lock_recover().answered();
        }
        *self.answered.lock_recover() = Some(handle.info().agent_version);
    }

    /// The version the agent reported at the last handshake since this
    /// machine started — the agent actually running, which after a refresh or
    /// a repair is not the one its template sealed (§19.4). `None` until an
    /// agent has answered. Never waits.
    pub fn answered_version(&self) -> Option<String> {
        self.answered.lock_recover().clone()
    }

    /// The cached handle without connecting — what the stop ladder uses once
    /// the state has already left `Running`.
    pub async fn cached(&self) -> Option<AgentHandle> {
        self.handle.lock().await.clone()
    }

    /// Forget a recently failed handshake so the next connect retries at once
    /// — used right after installing or starting an agent. Unlike
    /// [`drop`](Self::drop) this never touches a live handle.
    pub async fn clear_failure(&self) {
        *self.failed_at.lock().await = None;
    }

    /// Keep callers off the agent socket during the rewind. Close the old
    /// connection while paused, before the load can resume the restored guest.
    pub async fn rewind(
        &self,
        pause: impl std::future::Future<Output = Result<()>>,
        load: impl std::future::Future<Output = Result<()>>,
    ) -> Result<()> {
        let mut handle = self.handle.lock().await;
        pause.await?;
        self.disconnect(&mut handle).await;
        load.await
    }

    /// Drop the cached connection with an explicit shutdown: live sessions
    /// hold handle clones, and a half-dead connection blocks the one-client
    /// chardev slot.
    pub async fn drop(&self) {
        self.disconnect(&mut *self.handle.lock().await).await;
    }

    async fn disconnect(&self, handle: &mut Option<AgentHandle>) {
        if let Some(handle) = handle.take() {
            handle.shutdown().await;
        }
        *self.failed_at.lock().await = None;
        *self.answered.lock_recover() = None;
    }
}

/// The least time between two fallback hellos to a silent ISA-serial guest
/// ([`FallbackHello`]).
pub const LEGACY_HELLO_INTERVAL: Duration = Duration::from_secs(30);

/// How long after a machine's start the first fallback hello may go out:
/// before that the guest is in its firmware and boot loader, and no agent
/// can be there to read it.
pub const LEGACY_HELLO_BOOT_DELAY: Duration = Duration::from_secs(30);

/// How many fallback hellos one boot gets. With the delay and the interval
/// they span the first minutes after a start, which is when a sealed agent
/// comes up, and then the host is silent on COM1 again.
pub const LEGACY_HELLO_TRIES: u32 = 6;

/// The fallback hellos a silent ISA-serial guest may still get.
///
/// On ISA serial the guest speaks first, so the host leaves nothing in COM1
/// for a serial mouse probe to read ("VMLB" holds the `M` a Microsoft mouse
/// answers with; Windows 9x Setup installs a mouse driver or faults on it).
/// An agent sealed into a template before the announcement never speaks
/// first and needs the host's hello. So the hello goes out only where such
/// an agent can be: the guest is expected to hold an agent, the boot is at
/// least [`LEGACY_HELLO_BOOT_DELAY`] old, at most [`LEGACY_HELLO_TRIES`]
/// times, [`LEGACY_HELLO_INTERVAL`] apart. An agent that answered one has
/// shown what it is, and gets a fresh budget for its next reconnect (a
/// guest reboot, a snapshot restore).
#[derive(Debug, Default)]
struct FallbackHello {
    /// When the boot this budget belongs to started, if a hello may go out
    /// in it at all.
    armed_at: Option<std::time::Instant>,
    tries_left: u32,
    last: Option<std::time::Instant>,
}

impl FallbackHello {
    fn armed(agent_expected: bool) -> Self {
        Self::armed_since(agent_expected, std::time::Instant::now())
    }

    fn armed_since(agent_expected: bool, start: std::time::Instant) -> Self {
        Self {
            armed_at: agent_expected.then_some(start),
            tries_left: LEGACY_HELLO_TRIES,
            last: None,
        }
    }

    /// Whether the handshake dialled at `now` may end its wait with a
    /// hello, taking one try if so.
    fn take_try(&mut self, now: std::time::Instant) -> bool {
        let Some(armed_at) = self.armed_at else {
            return false;
        };
        let due = now.saturating_duration_since(armed_at) >= LEGACY_HELLO_BOOT_DELAY
            && self
                .last
                .is_none_or(|at| now.saturating_duration_since(at) >= LEGACY_HELLO_INTERVAL);
        if !due || self.tries_left == 0 {
            return false;
        }
        self.tries_left -= 1;
        self.last = Some(now);
        true
    }

    /// An agent answered a fallback hello: it is one that never speaks
    /// first, so its next reconnect needs the hello again.
    fn answered(&mut self) {
        self.tries_left = LEGACY_HELLO_TRIES;
    }
}

/// How long a cached connection that missed its first ping still gets to
/// answer, while it stays open, before a connect replaces it.
pub const PING_GRACE: Duration = Duration::from_secs(20);

/// What a ping says about a cached agent connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cached {
    /// The connection is usable: hand it out.
    Reuse,
    /// Its agent has not answered yet, but the connection is open and no other
    /// agent instance answered on it, so a new one would do no better: keep it.
    Slow,
    /// The connection must be replaced.
    Gone,
}

/// DOS and TempleOS run commands on the same thread that reads pings.
/// A pending exec open counts too: DOS may send `opened` after the command.
async fn synchronous_exec_in_flight(handle: &AgentHandle) -> bool {
    matches!(handle.info().os.as_str(), "dos" | "templeos")
        && handle.open_sessions().await != 0
        && handle.is_open()
}

/// A connect reuses a busy DOS or TempleOS connection without pinging it.
/// Otherwise ping for 2 s, then up to `grace` more while the socket stays
/// open. The grace gives a slow guest time to answer and preserve its
/// sessions (VML-106). A probe (`keep_slow`) reports an open but silent
/// connection as [`Cached::Slow`], leaving it in the slot.
async fn cached_verdict(
    handle: &AgentHandle,
    who: &str,
    grace: Duration,
    keep_slow: bool,
) -> Cached {
    use super::vm_agent::Pong;
    if !keep_slow && synchronous_exec_in_flight(handle).await {
        return Cached::Reuse;
    }
    let asked = std::time::Instant::now();
    let mut outcome = handle.ping_outcome(Duration::from_secs(2)).await;
    let silent_ms = handle.silent_for().as_millis() as u64;
    if outcome == Pong::Silent && handle.is_open() && !grace.is_zero() {
        outcome = handle.ping_outcome(grace).await;
        if outcome == Pong::Same {
            tracing::info!(
                agent = who,
                waited_ms = asked.elapsed().as_millis() as u64,
                silent_ms,
                "agent: answered late; kept the connection and its sessions"
            );
        }
    }
    let verdict = match outcome {
        Pong::Same => return Cached::Reuse,
        Pong::Silent if handle.is_open() && keep_slow => Cached::Slow,
        // Another caller can open an exec while this ping is in flight.
        Pong::Silent if synchronous_exec_in_flight(handle).await => return Cached::Reuse,
        _ => Cached::Gone,
    };
    let sessions = handle.open_sessions().await;
    let waited_ms = asked.elapsed().as_millis() as u64;
    if verdict == Cached::Slow {
        tracing::debug!(
            agent = who,
            waited_ms,
            silent_ms,
            sessions,
            "agent: not answering yet; kept the connection"
        );
    } else {
        tracing::warn!(
            agent = who,
            ?outcome,
            open = handle.is_open(),
            waited_ms,
            silent_ms,
            sessions,
            "agent: the cached connection does not answer; reconnecting"
        );
    }
    verdict
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mock agent socket for the slot: answers the hello as instance `i1`,
    /// or `i2` once `restarted` is set, holds back the pongs to the first
    /// `late` pings for `delay`, and counts the connections it accepted.
    async fn slow_agent(
        late: usize,
        delay: Duration,
        restarted: Arc<std::sync::atomic::AtomicBool>,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        mock_agent(late, delay, restarted, false, None).await
    }

    /// [`slow_agent`], and with `hang_up_first` the agent side closes the
    /// first connection right after its hello. A synchronous agent opens
    /// an exec session and then withholds pongs while it runs.
    async fn mock_agent(
        late: usize,
        delay: Duration,
        restarted: Arc<std::sync::atomic::AtomicBool>,
        hang_up_first: bool,
        synchronous_agent: Option<(&'static str, &'static str)>,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use vmlab_agent_proto::{AgentMsg, FrameDecoder, HostMsg, PROTO_VERSION, encode_ctrl};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("agent.sock");
        let listener = tokio::net::UnixListener::bind(&path).expect("bind");
        let accepted = Arc::new(AtomicUsize::new(0));
        let pings = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&accepted);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let nth = count.fetch_add(1, Ordering::SeqCst);
                let hang_up = hang_up_first && nth == 0;
                let (pings, restarted) = (Arc::clone(&pings), Arc::clone(&restarted));
                tokio::spawn(async move {
                    let (mut rd, wr) = stream.into_split();
                    let wr = Arc::new(tokio::sync::Mutex::new(wr));
                    let mut dec = FrameDecoder::new();
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = rd.read(&mut buf).await {
                        if n == 0 {
                            return;
                        }
                        dec.push(&buf[..n]);
                        while let Some(f) = dec.next_frame() {
                            let instance = Some(
                                if restarted.load(Ordering::SeqCst) {
                                    "i2"
                                } else {
                                    "i1"
                                }
                                .to_string(),
                            );
                            let (reply, wait) = match serde_json::from_slice::<HostMsg>(&f.payload)
                            {
                                Ok(HostMsg::Hello { token, .. }) => (
                                    AgentMsg::Hello {
                                        proto_version: PROTO_VERSION,
                                        agent_version: synchronous_agent
                                            .map_or("slow-mock", |(version, _)| version)
                                            .into(),
                                        os: synchronous_agent.map_or("linux", |(_, os)| os).into(),
                                        features: vec![],
                                        token,
                                        instance,
                                    },
                                    Duration::ZERO,
                                ),
                                Ok(HostMsg::OpenExec { id, .. }) if synchronous_agent.is_some() => {
                                    (AgentMsg::Opened { id }, Duration::ZERO)
                                }
                                Ok(HostMsg::Ping) => {
                                    let nth = pings.fetch_add(1, Ordering::SeqCst);
                                    (
                                        AgentMsg::Pong { instance },
                                        if nth < late { delay } else { Duration::ZERO },
                                    )
                                }
                                _ => continue,
                            };
                            let hello = matches!(reply, AgentMsg::Hello { .. });
                            let wr = Arc::clone(&wr);
                            let replied = tokio::spawn(async move {
                                tokio::time::sleep(wait).await;
                                let _ = wr
                                    .lock()
                                    .await
                                    .write_all(&encode_ctrl(&reply).unwrap())
                                    .await;
                            });
                            if hello && hang_up {
                                let _ = replied.await;
                                return; // drops both halves: the socket ends
                            }
                        }
                    }
                });
            }
        });
        (dir, path, accepted)
    }

    /// **No host bytes before the guest is there, or in a build** (#678).
    /// A slot nobody armed, and one armed for a guest with no agent
    /// expected (a template build, an install from an ISO), never allow
    /// the fallback hello, however long the guest stays silent.
    #[test]
    fn isa_serial_never_offers_a_hello_where_no_agent_is_expected() {
        use crate::profiles::AgentTransport;
        let late = std::time::Instant::now() + Duration::from_secs(24 * 3600);
        let slot = AgentSlot::for_transport(AgentTransport::IsaSerial);
        assert_eq!(slot.greeting(), Greeting::GuestFirst { fallback: false });
        slot.arm_fallback_hello(false);
        assert_eq!(slot.greeting(), Greeting::GuestFirst { fallback: false });
        assert!(!slot.fallback.lock_recover().take_try(late));
        assert!(!FallbackHello::default().take_try(late));
        assert_eq!(
            AgentSlot::for_transport(AgentTransport::VirtioSerial).greeting(),
            Greeting::HostFirst
        );
    }

    /// **A sealed silent agent still gets its hello after boot, a limited
    /// number of times** (#678): none inside the boot delay, then one per
    /// interval until the tries are gone, and a fresh budget only once an
    /// agent answered one.
    #[test]
    fn isa_serial_offers_an_expected_agent_a_bounded_number_of_hellos_after_boot() {
        let start = std::time::Instant::now();
        let mut budget = FallbackHello::armed_since(true, start);
        assert!(!budget.take_try(start));
        assert!(!budget.take_try(start + LEGACY_HELLO_BOOT_DELAY - Duration::from_secs(1)));
        let mut now = start + LEGACY_HELLO_BOOT_DELAY;
        for _ in 0..LEGACY_HELLO_TRIES {
            assert!(budget.take_try(now));
            // Every probe inside the interval waits for the guest and gives up.
            assert!(!budget.take_try(now + Duration::from_secs(1)));
            now += LEGACY_HELLO_INTERVAL;
        }
        assert!(!budget.take_try(now + Duration::from_secs(3600)));
        budget.answered();
        assert!(budget.take_try(now + Duration::from_secs(3600)));
    }

    #[tokio::test]
    async fn an_agent_open_waits_for_the_rewind_and_gets_a_fresh_connection() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let restored = Arc::new(AtomicBool::new(false));
        let (_dir, sock, accepted) = slow_agent(0, Duration::ZERO, restored.clone()).await;
        let slot = AgentSlot::default();
        let old = slot.connect("win", &sock, "hint").await.unwrap();
        let (paused, pause_seen) = tokio::sync::oneshot::channel();
        let (finish_load, loaded) = tokio::sync::oneshot::channel();
        let rewind = slot.rewind(
            async {
                paused.send(()).unwrap();
                loaded.await.unwrap();
                Ok(())
            },
            async {
                assert!(!old.is_open());
                restored.store(true, Ordering::SeqCst);
                Ok(())
            },
        );
        let open = async {
            pause_seen.await.unwrap();
            let mut connect = std::pin::pin!(slot.connect("win", &sock, "hint"));
            assert!(futures::poll!(&mut connect).is_pending());
            finish_load.send(()).unwrap();
            connect.await.unwrap()
        };
        let (rewound, fresh) = tokio::join!(rewind, open);
        rewound.unwrap();
        assert!(!old.same_connection(&fresh));
        assert_eq!(fresh.info().instance.as_deref(), Some("i2"));
        assert_eq!(accepted.load(Ordering::SeqCst), 2);
    }

    /// **A slow agent keeps its connection** (VML-106). A connect whose
    /// cached connection's agent answers its ping only after 3 s hands out
    /// that same connection — its sessions intact — instead of replacing it
    /// at the 2 s mark.
    #[tokio::test]
    async fn a_connect_keeps_a_slow_agents_connection() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_dir, sock, accepted) =
            slow_agent(1, Duration::from_secs(3), Arc::new(AtomicBool::new(false))).await;
        let slot = AgentSlot::default();
        let first = slot
            .connect("m1", &sock, "hint")
            .await
            .expect("first connect");
        let started = std::time::Instant::now();
        slot.connect("m1", &sock, "hint")
            .await
            .expect("the slow agent answered within the grace");
        assert!(
            started.elapsed() >= Duration::from_secs(2),
            "the first ping was not the late one"
        );
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            1,
            "a slow agent's connection was replaced"
        );
        assert!(first.is_open(), "a slow agent's connection was shut down");
    }

    /// A probe of a slow agent says "not now" and leaves the connection,
    /// and its sessions, for when the agent catches up.
    #[tokio::test]
    async fn a_probe_leaves_a_slow_agents_connection() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_dir, sock, accepted) =
            slow_agent(1, Duration::from_secs(3), Arc::new(AtomicBool::new(false))).await;
        let slot = AgentSlot::default();
        let first = slot
            .connect("m1", &sock, "hint")
            .await
            .expect("first connect");
        assert!(
            !slot.probe(&sock).await,
            "the first ping is 3 s late: not answering right now"
        );
        assert!(first.is_open(), "a probe cut a slow agent's connection");
        assert!(slot.probe(&sock).await, "answers promptly again");
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            1,
            "a slow agent's connection was replaced"
        );
    }

    /// An open connection that stays silent past the grace is replaced, and
    /// the connect returns within the 2 s ping plus the grace plus the
    /// handshake.
    #[tokio::test]
    async fn a_connect_replaces_a_connection_silent_past_the_grace() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_dir, sock, accepted) = slow_agent(
            usize::MAX,
            Duration::from_secs(600),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
        let slot = AgentSlot::with_grace(Duration::from_secs(1));
        let first = slot
            .connect("m1", &sock, "hint")
            .await
            .expect("first connect");
        let started = std::time::Instant::now();
        let second = slot.connect("m1", &sock, "hint").await.expect("replaced");
        let took = started.elapsed();
        assert!(
            (Duration::from_secs(3)..Duration::from_secs(5)).contains(&took),
            "2 s ping + 1 s grace + handshake, took {took:?}"
        );
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            2,
            "the silent connection was kept"
        );
        assert!(!first.is_open() && second.is_open());
    }

    /// **A guest that goes to sleep under a ping keeps its connection**
    /// (#1003). A connect checks the power state before it pings, and the
    /// guest freezes before the daemon hears of the suspend, so the ping of
    /// the cached connection goes unanswered past the grace. The connection
    /// is neither shut down nor replaced, the connect says the guest is
    /// suspended, and after the wake the next connect gets the same
    /// connection at once.
    #[tokio::test]
    async fn a_connect_keeps_the_connection_of_a_guest_that_went_to_sleep() {
        use std::sync::atomic::{AtomicBool, Ordering};
        // The two pings of the racing connect (2 s, then the grace) are
        // never answered; the ping after the wake is.
        let (_dir, sock, accepted) = slow_agent(
            2,
            Duration::from_secs(600),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
        let slot = Arc::new(AgentSlot::with_grace(Duration::from_secs(1)));
        let first = slot
            .connect("m1", &sock, "hint")
            .await
            .expect("first connect");
        let watch = Arc::clone(&slot);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            watch.note_sleep(true).await;
        });
        let err = slot
            .connect("m1", &sock, "hint")
            .await
            .err()
            .expect("the guest is asleep");
        assert!(
            format!("{err:#}").contains("is suspended"),
            "not the suspended refusal: {err:#}"
        );
        assert!(first.is_open(), "the sleeping guest's connection was cut");
        assert_eq!(accepted.load(Ordering::SeqCst), 1);
        assert!(
            slot.failed_at.lock().await.is_none(),
            "a sleeping guest left a handshake backoff behind"
        );

        slot.note_sleep(false).await;
        let started = std::time::Instant::now();
        let again = slot
            .connect("m1", &sock, "hint")
            .await
            .expect("the woken guest answers");
        assert!(again.same_connection(&first));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            1,
            "the woken guest's connection was replaced"
        );
    }

    /// **A wake ends the failed-handshake backoff** (#1003). A handshake
    /// that failed just before the daemon heard of the suspend answers every
    /// connect for 30 s without dialling; a guest that woke meanwhile is
    /// dialled at once. A handshake that fails while the guest is known to
    /// be asleep records no failure at all.
    #[tokio::test]
    async fn a_wake_forgets_the_handshake_that_failed_into_the_sleep() {
        use std::sync::atomic::AtomicBool;
        let (dir, sock, _accepted) =
            slow_agent(0, Duration::ZERO, Arc::new(AtomicBool::new(false))).await;
        let nobody = dir.path().join("nobody.sock");
        let slot = AgentSlot::default();
        slot.connect("m1", &nobody, "hint")
            .await
            .err()
            .expect("nothing listens");
        let started = std::time::Instant::now();
        slot.connect("m1", &sock, "hint")
            .await
            .err()
            .expect("the backoff answers without dialling");
        assert!(started.elapsed() < Duration::from_secs(1));

        slot.note_sleep(true).await;
        slot.note_sleep(false).await;
        slot.connect("m1", &sock, "hint")
            .await
            .expect("the woken guest is dialled at once");

        let slot = AgentSlot::default();
        slot.note_sleep(true).await;
        let err = slot
            .connect("m1", &nobody, "hint")
            .await
            .err()
            .expect("nothing listens");
        assert!(
            format!("{err:#}").contains("is suspended"),
            "not the suspended refusal: {err:#}"
        );
        assert!(slot.failed_at.lock().await.is_none());
    }

    #[tokio::test]
    async fn a_connect_keeps_a_legacy_connection_that_runs_a_command() {
        use std::sync::atomic::{AtomicBool, Ordering};
        for (version, os) in [
            ("agent-legacy=test", "dos"),
            ("agent-templeos=test", "templeos"),
        ] {
            let (_dir, sock, accepted) = mock_agent(
                usize::MAX,
                Duration::from_secs(600),
                Arc::new(AtomicBool::new(false)),
                false,
                Some((version, os)),
            )
            .await;
            let slot = Arc::new(AgentSlot::with_grace(Duration::from_secs(1)));
            let first = slot
                .connect("m1", &sock, "hint")
                .await
                .expect("first connect");
            let _session = first
                .open_exec(vec!["command".into()], vec![], None, None)
                .await
                .expect("open exec");
            let second = tokio::spawn(async move { slot.connect("m1", &sock, "hint").await })
                .await
                .expect("connect task")
                .expect("second connect");
            assert!(
                first.is_open(),
                "{os}: the running command lost its connection"
            );
            assert!(second.same_connection(&first));
            assert_eq!(first.open_sessions().await, 1);
            assert_eq!(accepted.load(Ordering::SeqCst), 1);
        }
    }

    /// A connection whose socket ended is replaced at once: no grace for a
    /// connection that cannot answer.
    #[tokio::test]
    async fn a_closed_connection_is_replaced_without_a_grace() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_dir, sock, accepted) = mock_agent(
            0,
            Duration::ZERO,
            Arc::new(AtomicBool::new(false)),
            true,
            None,
        )
        .await;
        let slot = AgentSlot::default();
        let first = slot
            .connect("m1", &sock, "hint")
            .await
            .expect("first connect");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while first.is_open() {
            assert!(
                std::time::Instant::now() < deadline,
                "the agent side never hung up"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let started = std::time::Instant::now();
        slot.connect("m1", &sock, "hint").await.expect("replaced");
        let took = started.elapsed();
        assert!(
            took < Duration::from_secs(1),
            "waited on a closed connection: {took:?}"
        );
        assert_eq!(accepted.load(Ordering::SeqCst), 2);
    }

    /// **Nobody waits out another caller's grace** (VML-106 review). While a
    /// connect sits in its grace on a silent agent, a probe answers in its
    /// own 2 s, `cached` and `drop` return at once — `drop` is what an online
    /// restore calls with the micro-VM paused — and the drop ends that grace,
    /// so the connect goes on to a fresh handshake promptly.
    #[tokio::test]
    async fn nobody_waits_out_a_grace_in_flight() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_dir, sock, accepted) = slow_agent(
            usize::MAX,
            Duration::from_secs(600),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
        let slot = Arc::new(AgentSlot::with_grace(Duration::from_secs(60)));
        slot.connect("m1", &sock, "hint")
            .await
            .expect("first connect");
        let connecting = tokio::spawn({
            let (slot, sock) = (Arc::clone(&slot), sock.clone());
            async move { slot.connect("m1", &sock, "hint").await }
        });
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!connecting.is_finished(), "the connect is in its grace");

        let t = std::time::Instant::now();
        assert!(!slot.probe(&sock).await, "the agent is silent");
        assert!(
            t.elapsed() < Duration::from_secs(3),
            "a probe waited on the grace: {:?}",
            t.elapsed()
        );
        let t = std::time::Instant::now();
        assert!(slot.cached().await.is_some());
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "cached() waited: {:?}",
            t.elapsed()
        );
        let t = std::time::Instant::now();
        AgentSlot::drop(&slot).await;
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "drop() waited: {:?}",
            t.elapsed()
        );

        let replaced = tokio::time::timeout(Duration::from_secs(3), connecting)
            .await
            .expect("the dropped connection's grace did not end")
            .expect("task")
            .expect("a fresh handshake");
        assert!(replaced.is_open());
        assert_eq!(accepted.load(Ordering::SeqCst), 2);
    }

    /// An agent that restarted answers on the same connection as another
    /// instance: that connection is replaced at once, grace or not.
    #[tokio::test]
    async fn a_restarted_agent_is_still_replaced() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let restarted = Arc::new(AtomicBool::new(false));
        let (_dir, sock, accepted) = slow_agent(0, Duration::ZERO, Arc::clone(&restarted)).await;
        let slot = AgentSlot::default();
        let first = slot
            .connect("m1", &sock, "hint")
            .await
            .expect("first connect");
        restarted.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let second = slot.connect("m1", &sock, "hint").await.expect("reconnect");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "waited out a grace for a restarted agent"
        );
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            2,
            "the stale connection was kept"
        );
        assert!(!first.is_open(), "the stale connection was not shut down");
        assert_eq!(second.info().instance.as_deref(), Some("i2"));
    }

    /// **The failed-handshake backoff spares ordinary callers, never a
    /// replacement.** After a failed handshake, a plain connect inside the
    /// backoff answers with the hint alone and does not dial; a reconnect
    /// during a replacement dials anyway, which its error shows by naming
    /// the socket it tried.
    #[tokio::test]
    async fn a_replacement_reconnect_dials_through_the_handshake_backoff() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = dir.path().join("absent.sock");
        let slot = AgentSlot::default();
        let hint = "no agent here";

        let first = slot
            .connect("m1", &sock, hint)
            .await
            .err()
            .expect("nothing listens");
        assert!(
            format!("{first:#}").contains("connecting agent socket"),
            "{first:#}"
        );

        let backed_off = slot
            .connect("m1", &sock, hint)
            .await
            .err()
            .expect("backed off");
        assert_eq!(
            format!("{backed_off:#}"),
            format!("m1: {hint}"),
            "answered from the backoff"
        );

        let dialled = slot
            .connect_during_replacement("m1", &sock, hint)
            .await
            .err()
            .expect("still nothing listens");
        assert!(
            format!("{dialled:#}").contains("connecting agent socket"),
            "a replacement dials past the backoff: {dialled:#}"
        );
    }

    /// A caller held by a replacement that never ends is not held for ever:
    /// past [`AGENT_REPLACEMENT_WAIT`] it fails by name, as a handshake
    /// failure — transient, because the replacement may yet come back — that
    /// says what it waited on and what to do about it.
    #[tokio::test(start_paused = true)]
    async fn a_replacement_that_never_ends_fails_its_waiters_by_name() {
        let slot = AgentSlot::default();
        let held = slot.begin_replacement().await;
        assert!(slot.replacing());
        let sock = std::env::temp_dir().join("vmlab-no-such-agent.sock");
        let err = match slot.connect("dc01", &sock, "hint").await {
            Ok(_) => panic!("held past the wait"),
            Err(e) => e,
        };
        let reason = AgentUnavailable::of(&err).expect("typed");
        assert!(reason.is_transient(), "{reason}");
        let msg = format!("{err:#}");
        assert!(msg.contains("dc01"), "{msg}");
        assert!(msg.contains("still being replaced"), "{msg}");
        assert!(msg.contains("vmlab vm restart dc01"), "{msg}");
        drop(held);
        assert!(!slot.replacing(), "released with the guard");
    }

    /// A second replacement asked for while one is held waits for the first
    /// rather than running beside it — two pushes into one guest would race
    /// each other's swap and restart.
    #[tokio::test]
    async fn replacements_of_one_agent_take_turns() {
        let slot = Arc::new(AgentSlot::default());
        let first = slot.begin_replacement().await;
        let second = tokio::spawn({
            let slot = Arc::clone(&slot);
            async move { slot.begin_replacement().await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!second.is_finished(), "waits for the first");
        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .expect("takes its turn")
            .expect("task");
        assert!(slot.replacing(), "and holds the gate in turn");
        drop(second);
        assert!(!slot.replacing());
    }

    /// `wait_agent` retries a handshake and gives up immediately on a reason
    /// that will never improve. Before this was typed it decided by searching
    /// the error's text for "not running" — so rewording a message, or an
    /// unrelated error that happened to contain the phrase, silently changed
    /// whether callers blocked for the full timeout.
    #[test]
    fn only_a_failed_handshake_is_worth_retrying() {
        let stopped = AgentUnavailable::NotRunning("dc01".into());
        let vintage = AgentUnavailable::NoChannel("dos622".into());
        let handshake = AgentUnavailable::Handshake {
            machine: "dc01".into(),
            message: "timed out".into(),
        };
        assert!(!stopped.is_transient(), "a stopped machine never answers");
        assert!(
            !vintage.is_transient(),
            "a vintage guest has no agent at all"
        );
        assert!(
            handshake.is_transient(),
            "a machine can be briefly agent-less across a settle reboot"
        );
    }

    /// The reason survives the trip through `anyhow`, which is how it reaches
    /// `wait_agent` without changing 21 call sites that only want a message.
    #[test]
    fn the_reason_survives_anyhow() {
        let err: anyhow::Error = AgentUnavailable::NotRunning("dc01".into()).into();
        let found = AgentUnavailable::of(&err).expect("recoverable");
        assert!(matches!(found, AgentUnavailable::NotRunning(n) if n == "dc01"));
        assert!(!found.is_transient());
        // And it still reads well for a human.
        assert_eq!(format!("{err}"), "dc01: not running");
    }

    /// An error from somewhere else must not be mistaken for a retryable
    /// handshake — treating unknown failures as transient would block a
    /// caller for the whole timeout on a real fault.
    #[test]
    fn an_unrelated_error_is_not_transient() {
        let err = anyhow::anyhow!("disk full while creating the clone");
        assert!(AgentUnavailable::of(&err).is_none());
    }
}
