//! An entirely in-memory hypervisor: no KVM, no subprocess, no disk image.
//!
//! The previous fake handed back a real `Proc` and a real `QmpClient`, so it
//! had to spawn `/bin/sh` and stand up a mock QMP server for every machine —
//! expensive enough that the lifecycle tests it existed for were never
//! written (ADR-0001). Now that the seam owns its handle types, a machine is
//! a `watch` channel and two flags.
//!
//! What it *does* stand up is the guest channels, because those carry real
//! protocols the code under test speaks: a fake cinit on `vmlab.ctl.0` and a
//! fake vmlab-agent on `vmlab.agent.0`, both over unix sockets in a tempdir,
//! following the agent client's own tests. A scenario is then a [`Script`]:
//! what fails, what the guest reports, and how the machine ends.
//!
//! A machine's capabilities (ADR-0020) are scripted too: none by default, so
//! every operation that needs one meets the same refusal a stopped machine
//! gives, and each one a test grants is an in-memory double — snapshots a
//! set of names, hot-plug a set of device ids — rather than a QMP server.
//!
//! Every failure modelled here has been seen against real QEMU — a swtpm that
//! never binds its control socket, a virtiofsd that dies during startup, an
//! emulator that exits before QMP answers, a guest that ignores ACPI, a
//! container entrypoint that exits immediately and keeps doing so.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Result, bail};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, watch};

use vmlab_agent_proto::{
    AgentMsg, Frame, FrameDecoder, FrameKind, HostMsg, PROTO_VERSION as AGENT_PROTO, encode_ctrl,
};
use vmlab_cinit_proto::{CtlCommand, CtlEvent, PROTO_VERSION as CTL_PROTO};

use super::{
    Control, Frames, GuestAsset, GuestChannels, Hotplug, Hypervisor, Input, LaunchSpec, Media,
    Process, Running, Snapshots,
};

/// How a scripted machine ends by itself.
#[derive(Debug, Clone)]
pub struct Exit {
    /// How long after coming up.
    pub after: Duration,
    /// The status string [`Process::exit_status`] reports.
    pub status: String,
    /// The guest powered itself off rather than the emulator dying — what
    /// separates a clean shutdown from a crash in [`super::classify_exit`].
    pub guest_initiated: bool,
}

/// One start attempt, as the fake plays it.
#[derive(Debug, Clone, Default)]
pub struct Run {
    /// The emulator never comes up: `start_emulator` fails with this.
    pub start_fails: Option<String>,
    /// What the guest's init reports on the ctl channel once it has the
    /// spec, each after a delay from the previous one. A scripted
    /// [`CtlEvent::Exited`] also ends the machine, exactly as cinit powers
    /// the micro-VM off once the container process is gone.
    pub ctl: Vec<(Duration, CtlEvent)>,
    /// The machine ends on its own this long after coming up — the emulator
    /// dying out from under the guest.
    pub exits: Option<Exit>,
    /// The guest ignores an ACPI powerdown. The request still succeeds (QEMU
    /// accepts it); nothing happens, which is what forces a stop ladder onto
    /// its next rung.
    pub ignores_powerdown: bool,
    /// The agent acknowledges shutdown but the guest keeps running.
    pub ignores_agent_shutdown: bool,
    /// The agent answers no ping, and everything else: a guest too busy to
    /// answer within a ping's wait, as an emulated board in its first boot
    /// on a loaded host is, whose agent still reads what it is sent.
    pub agent_ignores_pings: bool,
    /// The emulator itself is wedged and ignores a QMP `quit`, which is what
    /// leaves the stop ladder nothing but the kill.
    pub ignores_quit: bool,
    /// The emulator closes the attach connection at exit without replying.
    pub ignores_attach: bool,
    /// The emulator never answers a `detach`: wedged with the device held.
    pub ignores_detach: bool,
    /// The emulator answers a `detach` with this error and keeps the device:
    /// a failure that is not "no such device".
    pub detach_fails: Option<String>,
    /// The guest suspends itself to RAM this long after coming up — the
    /// idle-timeout sleep a Windows client edition takes. It stays asleep
    /// until something wakes it.
    pub sleeps_after: Option<Duration>,
    /// The guest's agent restarts this long after coming up, as a new
    /// process answering on the same channel and reporting this version —
    /// what a service restart, or a guest reboot QEMU outlives, looks like
    /// from the host.
    pub agent_restarts: Option<(Duration, String)>,
    /// How long the restarting agent is gone before the new one answers:
    /// the gap a Windows service bounce leaves, in which the old process has
    /// dropped its connection and every handshake fails. Without it the
    /// restart is instantaneous.
    pub agent_restart_gap: Option<Duration>,
    /// The guest's agent first answers this long after the machine comes
    /// up — a guest still booting. Without it the agent answers at once.
    pub agent_answers_after: Option<Duration>,
    /// The guest resets in place this long after coming up, its agent gone
    /// for the second duration ([`Run::guest_resets`]).
    pub resets: Option<(Duration, Duration)>,
    /// The agent writes each exec (`agent exec <argv>`), each file session
    /// it is asked for (`agent fileops`) and a shutdown it acts on (`agent
    /// shutdown`) into the journal.
    pub agent_journal: bool,
    /// An exec whose argv contains this exits 1 instead of 0.
    pub agent_exec_fails: Option<String>,
    /// Reply to the first exec only after the host closes it.
    pub agent_first_exec_late: bool,
}

impl Run {
    /// Comes up and stays up until something stops it.
    pub fn forever() -> Self {
        Self::default()
    }

    /// Comes up, then the emulator dies with `status`.
    pub fn dies(after: Duration, status: &str) -> Self {
        Self {
            exits: Some(Exit {
                after,
                status: status.to_string(),
                guest_initiated: false,
            }),
            ..Self::default()
        }
    }

    /// Comes up, then the guest powers itself off cleanly.
    pub fn guest_powers_off(after: Duration) -> Self {
        Self {
            exits: Some(Exit {
                after,
                status: "exit status: 0".into(),
                guest_initiated: true,
            }),
            ..Self::default()
        }
    }

    /// Comes up, then the guest resets itself in place after `after`: its
    /// agent goes away, the `reset` event is sent, and a new agent instance
    /// answers `gap` later on the same channel. The in-memory control sends
    /// the event `gap` after the agent went.
    pub fn guest_resets(after: Duration, gap: Duration) -> Self {
        Self {
            resets: Some((after, gap)),
            ..Self::default()
        }
    }

    /// Comes up, then the guest goes to sleep (ACPI S3) after `after`.
    pub fn guest_sleeps(after: Duration) -> Self {
        Self {
            sleeps_after: Some(after),
            ..Self::default()
        }
    }

    /// A container whose entrypoint starts and then exits with `code`.
    pub fn container_exits(after: Duration, code: i32) -> Self {
        Self {
            ctl: vec![
                (Duration::ZERO, CtlEvent::Started { pid: 1 }),
                (after, CtlEvent::Exited { code }),
            ],
            ..Self::default()
        }
    }
}

/// A guest that a test plays, for what a [`Run`] cannot say.
pub trait Guest: Send + Sync {
    /// The machine of `spec` came up.
    fn boot(&self, spec: &LaunchSpec);
    /// The exit code and the output of one command, with all of its
    /// standard input; `None` when the agent gives no answer.
    fn exec(&self, argv: &[String], stdin: &[u8]) -> Option<(i32, String)>;
    /// Keys pressed together.
    fn keys(&self, _keys: &[&str]) {}
    /// Where the pointer moved, without a button press.
    fn moved(&self, _at: (u32, u32)) {}
    /// The first button pressed where the pointer went last.
    fn click(&self, _at: (u32, u32)) {}
    /// The picture of the screen; `None` for a small black one.
    fn screen(&self) -> Option<image::RgbImage> {
        None
    }
    /// Whether the guest resets itself in place after this command: its
    /// agent goes at once, the event comes after the time, and the agent of
    /// the next boot answers after the same time again.
    fn resets_after(&self, _argv: &[String]) -> Option<Duration> {
        None
    }
}

/// The guest of a script.
#[derive(Clone)]
pub struct Played(pub Arc<dyn Guest>);

impl std::fmt::Debug for Played {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Played")
    }
}

/// A scenario, declaratively.
#[derive(Debug, Clone, Default)]
pub struct Script {
    /// Who answers the commands and gets the keys.
    pub guest: Option<Played>,
    /// `start_tpm` fails with this message.
    pub tpm_fails: Option<String>,
    /// `start_virtiofsd` fails with this message.
    pub virtiofsd_fails: Option<String>,
    /// Fail only this numbered (one-based) virtiofsd start.
    pub virtiofsd_fails_on: Option<usize>,
    /// This host has no virtiofsd, so shares and volumes fall back to SMB.
    pub no_virtiofsd: bool,
    /// This host's virtiofsd predates `--migration-mode` and `--readonly`
    /// (Ubuntu 24.04's 1.10.0): it serves shares, but cannot carry their
    /// state through a snapshot or export one read-only.
    pub old_virtiofsd: bool,
    /// No guest boot asset is installed for this architecture.
    pub guest_asset_missing: bool,
    /// The guest runs a vmlab-agent that answers the handshake.
    pub agent: bool,
    /// One entry per start attempt, in order. The last repeats once the list
    /// is exhausted — a crash-looping container keeps crash-looping.
    pub runs: Vec<Run>,
    /// What a running machine can do beyond the lifecycle. None by default.
    pub capabilities: Capabilities,
    /// The machine is controlled the way vmlab-hv is (§22): a control
    /// server built on `vmlab_hv_proto`'s own `Server` on the launch's
    /// control socket, driven by the vmlab-hv adapter's real control client
    /// — so the lifecycle tests run against that adapter's protocol handling
    /// rather than the in-memory [`Control`].
    pub vmlab_hv: bool,
    /// The vmlab-hv control server answers `snapshot_save` with
    /// `unsupported` and this message, as vmlab-hv refuses a save before it
    /// stops the guest. Read only with `vmlab_hv`.
    pub snapshot_save_refused: Option<String>,
    /// `start_emulator` stops here until the test lets it go: the wait of a
    /// real adapter for its hypervisor to answer.
    pub start_hold: Option<StartHold>,
    /// The program that `emulator_binary` names, for a test that needs its
    /// answer to `--probe`. By default a name that no host has.
    pub emulator_binary: Option<PathBuf>,
    /// What the host GPU does with the RAM of a machine with the M1's GPU;
    /// by default it imports it.
    pub gpu_ram: Option<crate::qemu::gpu_ram::Verdict>,
}

/// A point `start_emulator` stops at until the test lets it go, so a test
/// catches a start under way by an event and not by a clock.
#[derive(Debug, Clone)]
pub struct StartHold {
    reached: Arc<tokio::sync::Semaphore>,
    go: Arc<tokio::sync::Semaphore>,
}

impl Default for StartHold {
    fn default() -> Self {
        Self {
            reached: Arc::new(tokio::sync::Semaphore::new(0)),
            go: Arc::new(tokio::sync::Semaphore::new(0)),
        }
    }
}

impl StartHold {
    async fn pass(&self) {
        self.reached.add_permits(1);
        self.go.acquire().await.expect("hold").forget();
    }
    /// Wait until a start got here.
    pub async fn reached(&self) {
        self.reached.acquire().await.expect("hold").forget();
    }
    /// Let one start go on.
    pub fn release(&self) {
        self.go.add_permits(1);
    }
}

/// Which capabilities a running fake machine reports. Each one off is a
/// `None` from [`Control`], which is what an adapter that cannot do it says.
#[derive(Debug, Clone, Copy, Default)]
pub struct Capabilities {
    pub snapshots: bool,
    pub input: bool,
    pub frames: bool,
    pub hotplug: bool,
    pub media: bool,
}

impl Capabilities {
    /// Everything QEMU reports.
    pub fn all() -> Self {
        Self {
            snapshots: true,
            input: true,
            frames: true,
            hotplug: true,
            media: true,
        }
    }
}

impl Script {
    /// A machine that comes up and stays up, with a live guest agent.
    pub fn healthy() -> Self {
        Self {
            agent: true,
            runs: vec![Run::forever()],
            ..Self::default()
        }
    }
}

pub struct FakeHypervisor {
    script: Script,
    paused: Arc<AtomicBool>,
    /// Which start attempt the next `start_emulator` is.
    attempts: AtomicUsize,
    virtiofsd_attempts: AtomicUsize,
    /// Every helper the fake started (TPMs, filesystem daemons), so a test
    /// can assert teardown left nothing behind.
    helpers: Mutex<Vec<Arc<FakeProc>>>,
    /// The extra disk images of every VM launch, in launch order, so a test
    /// can assert what a machine was given.
    launched_disks: std::sync::Mutex<Vec<Vec<PathBuf>>>,
    launched_cdroms: std::sync::Mutex<Vec<Vec<PathBuf>>>,
    launched_floppies: std::sync::Mutex<Vec<Option<PathBuf>>>,
    launched_boot_logos: std::sync::Mutex<Vec<(Option<PathBuf>, Option<PathBuf>)>>,
    launched_apple_values: std::sync::Mutex<Vec<AppleValues>>,
    /// Whether the build of a template syncs the disk of each VM launch so
    /// far, in place of vmlab-hv.
    launched_synced_by_build: std::sync::Mutex<Vec<bool>>,
    /// What happened to every machine's hot-plugged devices and to the
    /// machine itself, in order: `attach <id>`, `detach <id>`, `kill`.
    journal: Journal,
    /// What the guest's CPUs were told and what ran on them, in order:
    /// `resume`, `pause`, `load <snapshot>`, and `spec` when a container's
    /// cinit got its spec and started the image's entrypoint.
    cpu_log: Journal,
    /// Each machine's online snapshots, by its label: they live on its
    /// disks, so a later process of the same machine finds them.
    saved: std::sync::Mutex<std::collections::HashMap<String, SavedSnapshots>>,
}

/// One machine's online snapshot names, shared by its processes.
type SavedSnapshots = Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>;

/// The ordered record a test reads through [`FakeHypervisor::journal`].
/// The PMP device name and the value of the display firmware of one launch.
pub type AppleValues = (
    Option<vmlab_hv_proto::machine::ApplePmpName>,
    Option<vmlab_hv_proto::machine::AppleDcpInterface>,
);
type Journal = Arc<std::sync::Mutex<Vec<String>>>;

impl FakeHypervisor {
    pub fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script,
            paused: Arc::new(AtomicBool::new(false)),
            attempts: AtomicUsize::new(0),
            virtiofsd_attempts: AtomicUsize::new(0),
            helpers: Mutex::new(Vec::new()),
            launched_disks: std::sync::Mutex::new(Vec::new()),
            launched_cdroms: std::sync::Mutex::new(Vec::new()),
            launched_floppies: std::sync::Mutex::new(Vec::new()),
            launched_boot_logos: std::sync::Mutex::new(Vec::new()),
            launched_apple_values: std::sync::Mutex::new(Vec::new()),
            launched_synced_by_build: std::sync::Mutex::new(Vec::new()),
            journal: Journal::default(),
            cpu_log: Journal::default(),
            saved: Default::default(),
        })
    }

    /// The CPU record of every machine, in order (see `cpu_log`).
    pub fn cpu_log(&self) -> Vec<String> {
        self.cpu_log.lock().expect("fake cpu log lock").clone()
    }

    /// Every hot-plug call the machines saw and every kill of a machine, in
    /// the order they happened.
    pub fn journal(&self) -> Vec<String> {
        self.journal.lock().expect("fake journal lock").clone()
    }

    /// The extra disk image paths of each VM launch so far.
    pub fn launched_disks(&self) -> Vec<Vec<PathBuf>> {
        self.launched_disks
            .lock()
            .expect("fake launch lock")
            .clone()
    }

    /// The floppy image of each VM launch so far.
    pub fn launched_floppies(&self) -> Vec<Option<PathBuf>> {
        self.launched_floppies
            .lock()
            .expect("fake launch lock")
            .clone()
    }

    /// Apple's values in the host config that each VM launch so far got.
    pub fn launched_apple_values(&self) -> Vec<AppleValues> {
        self.launched_apple_values
            .lock()
            .expect("fake launch lock")
            .clone()
    }

    /// Whether each VM launch so far left the syncs of its disk to a build.
    pub fn launched_synced_by_build(&self) -> Vec<bool> {
        self.launched_synced_by_build
            .lock()
            .expect("fake launch lock")
            .clone()
    }

    /// The boot logos of each VM launch so far: (SeaBIOS splash, EDK2 BMP).
    pub fn launched_boot_logos(&self) -> Vec<(Option<PathBuf>, Option<PathBuf>)> {
        self.launched_boot_logos
            .lock()
            .expect("fake launch lock")
            .clone()
    }

    /// The CD-ROM images of each VM launch so far.
    pub fn launched_cdroms(&self) -> Vec<Vec<PathBuf>> {
        self.launched_cdroms
            .lock()
            .expect("fake launch lock")
            .clone()
    }

    /// How many times the emulator was started.
    pub fn starts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    /// CPU pause state of the in-memory control adapter.
    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Helper processes this fake started that are still alive. Teardown is
    /// meant to leave none: a leaked virtiofsd holds its vhost-user socket
    /// and a leaked swtpm holds the TPM state directory.
    pub async fn live_helpers(&self) -> Vec<String> {
        self.helpers
            .lock()
            .await
            .iter()
            .filter(|p| p.is_running())
            .map(|p| p.name.clone())
            .collect()
    }

    /// The script entry for this start attempt; the last one repeats.
    fn next_run(&self) -> Run {
        let n = self.attempts.fetch_add(1, Ordering::SeqCst);
        if self.script.runs.is_empty() {
            return Run::forever();
        }
        let i = n.min(self.script.runs.len() - 1);
        self.script.runs[i].clone()
    }

    async fn helper(&self, name: String) -> Arc<dyn Process> {
        let proc = Arc::new(FakeProc::new(name));
        self.helpers.lock().await.push(proc.clone());
        proc
    }
}

#[async_trait::async_trait]
impl Hypervisor for FakeHypervisor {
    async fn start_tpm(
        &self,
        machine: &str,
        _state_dir: &Path,
        ctrl_sock: &Path,
        _log: &Path,
    ) -> Result<Arc<dyn Process>> {
        if let Some(msg) = &self.script.tpm_fails {
            bail!("{machine}: {msg}");
        }
        // A real swtpm binds its socket before the adapter returns Ok.
        if let Some(parent) = ctrl_sock.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(ctrl_sock, b"")?;
        Ok(self.helper(format!("swtpm:{machine}")).await)
    }

    fn virtiofsd(&self) -> Option<crate::qemu::virtiofsd::Virtiofsd> {
        let current = !self.script.old_virtiofsd;
        (!self.script.no_virtiofsd).then(|| crate::qemu::virtiofsd::Virtiofsd {
            path: PathBuf::from("/fake/virtiofsd"),
            version: Some(if current { "1.14.0" } else { "1.10.0" }.to_string()),
            migration: current,
            readonly: current,
        })
    }

    async fn start_virtiofsd(
        &self,
        machine: &str,
        _socket: &Path,
        _shared_dir: &Path,
        _readonly: bool,
        _log: &Path,
    ) -> Result<Arc<dyn Process>> {
        if let Some(msg) = &self.script.virtiofsd_fails {
            bail!("{machine}: {msg}");
        }
        let attempt = self.virtiofsd_attempts.fetch_add(1, Ordering::SeqCst) + 1;
        if self.script.virtiofsd_fails_on == Some(attempt) {
            bail!("{machine}: virtiofsd failed on start {attempt}");
        }
        Ok(self.helper(format!("virtiofsd:{machine}")).await)
    }

    async fn start_emulator(&self, spec: LaunchSpec) -> Result<Running> {
        if let super::Launch::Vm { paths, .. } = &spec.machine {
            self.launched_cdroms
                .lock()
                .expect("fake launch lock")
                .push(paths.cdroms.clone());
            self.launched_disks
                .lock()
                .expect("fake launch lock")
                .push(paths.extra_disks.iter().map(|(_, p)| p.clone()).collect());
            self.launched_floppies
                .lock()
                .expect("fake launch lock")
                .push(paths.floppy.clone());
            self.launched_boot_logos
                .lock()
                .expect("fake launch lock")
                .push((paths.bootsplash.clone(), paths.boot_logo.clone()));
            self.launched_synced_by_build
                .lock()
                .expect("fake launch lock")
                .push(paths.synced_by_build);
            self.launched_apple_values
                .lock()
                .expect("fake launch lock")
                .push((
                    paths.apple_pmp_clpc_name.clone(),
                    paths.apple_dcp_interface.clone(),
                ));
        }
        let run = self.next_run();
        if let Some(hold) = &self.script.start_hold {
            hold.pass().await;
        }
        if let Some(msg) = &run.start_fails {
            bail!("{}: {msg}", spec.label);
        }
        let snapshots = self
            .saved
            .lock()
            .expect("fake snapshots lock")
            .entry(spec.label.clone())
            .or_default()
            .clone();
        let machine = Arc::new(FakeProc {
            journal: self.journal.clone(),
            cpu_log: self.cpu_log.clone(),
            snapshots,
            // A hypervisor spawns with the CPUs paused. The in-memory control
            // releases them; the vmlab-hv one is not modelled.
            cpus: watch::Sender::new(self.script.vmlab_hv),
            ignores_attach: run.ignores_attach,
            ignores_detach: run.ignores_detach,
            detach_fails: run.detach_fails.clone(),
            ignores_agent_shutdown: run.ignores_agent_shutdown,
            agent_ignores_pings: run.agent_ignores_pings,
            agent_journal: run.agent_journal,
            agent_exec_fails: run.agent_exec_fails.clone(),
            agent_first_exec_late: AtomicBool::new(run.agent_first_exec_late),
            guest: self.script.guest.clone(),
            ..FakeProc::new(spec.label.clone())
        });
        serve_guest(&spec.channels, &machine, &run, self.script.agent)?;
        if let Some(Played(guest)) = &self.script.guest {
            guest.boot(&spec);
        }

        if let Some(after) = run.agent_answers_after {
            machine.agent.lock().expect("fake agent lock").down = true;
            let machine = machine.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                machine.agent.lock().expect("fake agent lock").down = false;
            });
        }

        if let Some((after, version)) = run.agent_restarts.clone() {
            let machine = machine.clone();
            let gap = run.agent_restart_gap;
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                if let Some(gap) = gap {
                    machine.agent.lock().expect("fake agent lock").down = true;
                    tokio::time::sleep(gap).await;
                }
                let mut agent = machine.agent.lock().expect("fake agent lock");
                agent.instance += 1;
                agent.version = version;
                agent.down = false;
            });
        }

        if let Some(exit) = run.exits.clone() {
            let machine = machine.clone();
            tokio::spawn(async move {
                tokio::time::sleep(exit.after).await;
                if exit.guest_initiated {
                    machine.guest_shutdown.store(true, Ordering::SeqCst);
                }
                machine.end(&exit.status);
            });
        }

        if let Some(after) = run.sleeps_after {
            let machine = machine.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                if machine.is_running() {
                    machine.asleep.send_replace(true);
                }
            });
        }

        if let Some((after, gap)) = run.resets.filter(|_| !self.script.vmlab_hv) {
            let machine = machine.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                machine.reset_itself(gap);
            });
        }

        if self.script.vmlab_hv {
            let control = serve_vmlab_hv(&spec.control_sock, &machine, &run, &self.script)?;
            return Ok(Running {
                control: Arc::new(control.await?),
                proc: machine,
            });
        }

        Ok(Running {
            control: Arc::new(FakeControl {
                paused: self.paused.clone(),
                machine: machine.clone(),
                ignores_powerdown: run.ignores_powerdown,
                ignores_quit: run.ignores_quit,
                capabilities: self.script.capabilities,
            }),
            proc: machine,
        })
    }

    fn emulator_binary(&self, arch: &str) -> String {
        match &self.script.emulator_binary {
            Some(binary) => binary.display().to_string(),
            None => format!("fake-emulator-{arch}"),
        }
    }

    fn gpu_ram(
        &self,
        _machine: &crate::qemu::gpu_ram::Machine,
        _render: Result<crate::qemu::hostgpu::RenderPlan>,
    ) -> crate::qemu::gpu_ram::Verdict {
        let scripted = self.script.gpu_ram.clone();
        scripted.unwrap_or(crate::qemu::gpu_ram::Verdict::Imports)
    }

    fn guest_asset(&self, arch: &str) -> Result<GuestAsset> {
        if self.script.guest_asset_missing {
            bail!("no micro-VM guest asset for {arch}");
        }
        // Paths only ever reach the argv builder, which the fake never runs.
        Ok(GuestAsset {
            kernel: PathBuf::from("/fake/vmlinuz"),
            initrd: PathBuf::from("/fake/initramfs.img"),
            version: "fake".into(),
        })
    }
}

// ---- the machine itself -----------------------------------------------------

/// An in-memory process: a `watch` channel that goes from "running" to an
/// exit status exactly once, plus the guest-shutdown flag its control channel
/// reports.
pub(crate) struct FakeProc {
    name: String,
    exited: watch::Sender<Option<String>>,
    guest_shutdown: AtomicBool,
    /// The guest is suspended to RAM; what the control channel's sleep watch
    /// reports.
    asleep: watch::Sender<bool>,
    /// The agent process the guest is running right now.
    agent: std::sync::Mutex<FakeAgent>,
    /// The machine's online snapshots, by name, when it reports the
    /// capability.
    snapshots: SavedSnapshots,
    /// The guest's CPUs have been released and run.
    cpus: watch::Sender<bool>,
    /// The hypervisor's `cpu_log`.
    cpu_log: Journal,
    /// The ids of the host devices hot-plugged into it.
    plugged: std::sync::Mutex<Vec<String>>,
    /// Where its hot-plug calls and its kill are written down. A machine
    /// shares the hypervisor's; a helper keeps its own.
    journal: Journal,
    ignores_attach: bool,
    /// A `detach` is written down and then never answered.
    ignores_detach: bool,
    /// A `detach` is written down, refused with this error, and the device
    /// stays plugged.
    detach_fails: Option<String>,
    ignores_agent_shutdown: bool,
    agent_ignores_pings: bool,
    agent_journal: bool,
    agent_exec_fails: Option<String>,
    agent_first_exec_late: AtomicBool,
    guest: Option<Played>,
    /// Where the pointer is.
    pointer: std::sync::Mutex<(u32, u32)>,
    /// The in-place resets that the in-memory control tells of.
    resets: watch::Sender<u64>,
    guest_resets: super::GuestResets,
    /// How a vmlab-hv machine hears that its guest powers off: the event
    /// comes before the exit.
    power_off:
        std::sync::OnceLock<std::sync::mpsc::SyncSender<vmlab_hv_proto::control::ShutdownReason>>,
}

/// Which agent process answers, and what it calls itself.
struct FakeAgent {
    instance: u32,
    version: String,
    /// Between an old process exiting and its replacement answering.
    down: bool,
}

impl FakeProc {
    fn new(name: String) -> Self {
        Self {
            pointer: Default::default(),
            name,
            exited: watch::Sender::new(None),
            guest_shutdown: AtomicBool::new(false),
            asleep: watch::Sender::new(false),
            agent: std::sync::Mutex::new(FakeAgent {
                instance: 1,
                version: "0.0.0-fake".into(),
                down: false,
            }),
            snapshots: Default::default(),
            cpus: watch::Sender::new(true),
            cpu_log: Journal::default(),
            plugged: Default::default(),
            journal: Journal::default(),
            ignores_attach: false,
            ignores_detach: false,
            detach_fails: None,
            ignores_agent_shutdown: false,
            agent_ignores_pings: false,
            agent_journal: false,
            agent_exec_fails: None,
            agent_first_exec_late: AtomicBool::new(false),
            guest: None,
            resets: watch::Sender::new(0),
            guest_resets: Default::default(),
            power_off: std::sync::OnceLock::new(),
        }
    }

    fn note(&self, entry: String) {
        self.journal.lock().expect("fake journal lock").push(entry);
    }

    fn note_cpu(&self, entry: String) {
        self.cpu_log.lock().expect("fake cpu log lock").push(entry);
    }

    /// Resolves once the CPUs have been released, or the machine has ended.
    async fn cpus_released(&self) {
        let mut rx = self.cpus.subscribe();
        tokio::select! {
            _ = rx.wait_for(|released| *released) => {}
            () = self.ended() => {}
        }
    }

    /// The guest resets in place, as [`Guest::resets_after`] says.
    fn reset_itself(self: Arc<Self>, gap: Duration) {
        self.agent.lock().expect("fake agent lock").down = true;
        tokio::spawn(async move {
            tokio::time::sleep(gap).await;
            self.guest_resets.observe();
            self.resets.send_modify(|n| *n += 1);
            tokio::time::sleep(gap).await;
            let mut agent = self.agent.lock().expect("fake agent lock");
            agent.instance += 1;
            agent.down = false;
        });
    }

    /// Whether the agent is mid-restart, with nothing answering.
    fn agent_down(&self) -> bool {
        self.agent.lock().expect("fake agent lock").down
    }

    /// The instance the guest's agent names itself by, and its version.
    fn agent_now(&self) -> (String, String) {
        let agent = self.agent.lock().expect("fake agent lock");
        (format!("fake-{}", agent.instance), agent.version.clone())
    }

    /// End the machine, if it has not already ended. The first status wins,
    /// so a kill racing a scheduled exit cannot rewrite history.
    fn end(&self, status: &str) {
        self.exited.send_if_modified(|slot| {
            if slot.is_some() {
                return false;
            }
            *slot = Some(status.to_string());
            true
        });
    }

    /// The guest powered itself off — a clean exit nobody has to explain.
    fn guest_powers_off(&self) {
        if let Some(events) = self.power_off.get() {
            let _ = events.try_send(vmlab_hv_proto::control::ShutdownReason::GuestShutdown);
            return;
        }
        self.guest_shutdown.store(true, Ordering::SeqCst);
        self.end("exit status: 0");
    }

    /// Resolves once the machine has ended. The guest-channel servers race
    /// their sockets against this so a finished machine's listeners go with
    /// it, rather than parking on `accept` for the rest of the test binary.
    async fn ended(&self) {
        let mut rx = self.exited.subscribe();
        while rx.borrow_and_update().is_none() {
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

#[async_trait::async_trait]
impl Process for FakeProc {
    fn is_running(&self) -> bool {
        self.exited.borrow().is_none()
    }

    fn exit_status(&self) -> Option<String> {
        self.exited.borrow().clone()
    }

    async fn wait_exit(&self, timeout: Duration) -> Result<String> {
        let mut rx = self.exited.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(status) = rx.borrow_and_update().clone() {
                return Ok(status);
            }
            tokio::time::timeout_at(deadline, rx.changed())
                .await
                .map_err(|_| anyhow::anyhow!("{} did not exit within {timeout:?}", self.name))?
                .map_err(|_| anyhow::anyhow!("process watcher gone"))?;
        }
    }

    async fn kill(&self) {
        self.note("kill".into());
        self.end("signal: 9");
    }
}

struct FakeControl {
    paused: Arc<AtomicBool>,
    machine: Arc<FakeProc>,
    ignores_powerdown: bool,
    ignores_quit: bool,
    capabilities: Capabilities,
}

impl FakeControl {
    /// The machine as a capability, when the script grants it.
    fn granted(&self, granted: bool) -> Option<Arc<FakeCapabilities>> {
        granted.then(|| Arc::new(FakeCapabilities(self.machine.clone())))
    }
}

#[async_trait::async_trait]
impl Control for FakeControl {
    async fn resume(&self) -> Result<()> {
        self.paused.store(false, Ordering::SeqCst);
        self.machine.note_cpu("resume".into());
        self.machine.cpus.send_replace(true);
        Ok(())
    }

    async fn pause(&self) -> Result<()> {
        self.paused.store(true, Ordering::SeqCst);
        self.machine.note_cpu("pause".into());
        Ok(())
    }

    async fn powerdown(&self) -> Result<()> {
        // QEMU accepts the request either way; whether the guest acts on it
        // is the guest's business, and a guest that does not is what the
        // next rung of the stop ladder exists for.
        if !self.ignores_powerdown {
            self.machine.guest_powers_off();
        }
        Ok(())
    }

    async fn quit(&self) -> Result<()> {
        if !self.ignores_quit {
            self.machine.end("exit status: 0");
        }
        Ok(())
    }

    fn guest_shutdown(&self) -> bool {
        self.machine.guest_shutdown.load(Ordering::SeqCst)
    }

    fn guest_resets(&self) -> Option<&super::GuestResets> {
        Some(&self.machine.guest_resets)
    }

    fn reset_watch(&self) -> Option<watch::Receiver<u64>> {
        Some(self.machine.resets.subscribe())
    }

    fn sleep_watch(&self) -> Option<watch::Receiver<bool>> {
        Some(self.machine.asleep.subscribe())
    }

    async fn wakeup(&self) -> Result<()> {
        // QEMU refuses `system_wakeup` on a guest that is not asleep; the
        // callers above the seam only ask while the watch says it is.
        self.machine.asleep.send_replace(false);
        Ok(())
    }

    fn snapshots(&self) -> Option<Arc<dyn Snapshots>> {
        self.granted(self.capabilities.snapshots)
            .map(|c| c as Arc<dyn Snapshots>)
    }

    fn input(&self) -> Option<Arc<dyn Input>> {
        self.granted(self.capabilities.input)
            .map(|c| c as Arc<dyn Input>)
    }

    fn frames(&self) -> Option<Arc<dyn Frames>> {
        self.granted(self.capabilities.frames)
            .map(|c| c as Arc<dyn Frames>)
    }

    fn hotplug(&self) -> Option<Arc<dyn Hotplug>> {
        self.granted(self.capabilities.hotplug)
            .map(|c| c as Arc<dyn Hotplug>)
    }

    fn media(&self) -> Option<Arc<dyn Media>> {
        self.granted(self.capabilities.media)
            .map(|c| c as Arc<dyn Media>)
    }
}

/// Every capability, in memory, against the one machine.
struct FakeCapabilities(Arc<FakeProc>);

#[async_trait::async_trait]
impl Snapshots for FakeCapabilities {
    async fn save(&self, name: &str, _vmstate: &str, _devices: &[&str]) -> Result<()> {
        self.0
            .snapshots
            .lock()
            .expect("fake snapshots lock")
            .insert(name.to_string());
        Ok(())
    }

    async fn load(&self, name: &str, _vmstate: &str, _devices: &[&str]) -> Result<()> {
        // QEMU's own answer for a tag the disks do not carry.
        if !self
            .0
            .snapshots
            .lock()
            .expect("fake snapshots lock")
            .contains(name)
        {
            bail!("Snapshot '{name}' does not exist");
        }
        self.0.note_cpu(format!("load {name}"));
        Ok(())
    }

    async fn delete(&self, name: &str, _devices: &[&str]) -> Result<()> {
        self.0
            .snapshots
            .lock()
            .expect("fake snapshots lock")
            .remove(name);
        Ok(())
    }
}

#[async_trait::async_trait]
impl Input for FakeCapabilities {
    async fn send_keys(&self, keys: &[&str]) -> Result<()> {
        if let Some(Played(guest)) = &self.0.guest {
            guest.keys(keys);
        }
        Ok(())
    }

    async fn pointer_to(&self, x: u32, y: u32) -> Result<()> {
        *self.0.pointer.lock().expect("fake pointer lock") = (x, y);
        if let Some(Played(guest)) = &self.0.guest {
            guest.moved((x, y));
        }
        Ok(())
    }

    async fn pointer_in_frame(&self, _x: u32, _y: u32, _width: u32, _height: u32) -> Result<()> {
        Ok(())
    }

    async fn button(&self, _button: &str, down: bool) -> Result<()> {
        if let (Some(Played(guest)), true) = (&self.0.guest, down) {
            guest.click(*self.0.pointer.lock().expect("fake pointer lock"));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl Frames for FakeCapabilities {
    async fn capture(&self) -> Result<image::RgbImage> {
        let played = self.0.guest.as_ref().and_then(|p| p.0.screen());
        Ok(played.unwrap_or_else(|| image::RgbImage::new(4, 3)))
    }
}

#[async_trait::async_trait]
impl Hotplug for FakeCapabilities {
    async fn attach_usb(&self, plan: &crate::usb::AttachPlan) -> Result<()> {
        self.0.note(format!("attach {}", plan.device.qdev_id()));
        if self.0.ignores_attach {
            self.0.ended().await;
            bail!("the control connection closed");
        }
        self.0
            .plugged
            .lock()
            .expect("fake hotplug lock")
            .push(plan.device.qdev_id());
        Ok(())
    }

    async fn detach(&self, id: &str, _wait: Duration) -> Result<()> {
        self.0.note(format!("detach {id}"));
        if self.0.ignores_detach {
            std::future::pending::<()>().await;
        }
        if let Some(msg) = &self.0.detach_fails {
            bail!("{msg}");
        }
        self.0
            .plugged
            .lock()
            .expect("fake hotplug lock")
            .retain(|d| d != id);
        Ok(())
    }
}

#[async_trait::async_trait]
impl Media for FakeCapabilities {
    async fn eject_install_cdrom(&self) -> Result<()> {
        Ok(())
    }
}

// ---- the guest channels -----------------------------------------------------

/// Bind and serve whichever guest channels this machine exposes.
///
/// Bound synchronously, before the caller is told the machine is up: the
/// lifecycle connects to both the moment `start_emulator` returns, exactly as
/// it does against QEMU's `server=on,wait=off` chardevs.
fn serve_guest(
    channels: &GuestChannels,
    machine: &Arc<FakeProc>,
    run: &Run,
    agent: bool,
) -> Result<()> {
    if let Some(ctl) = &channels.ctl {
        let listener = bind(ctl)?;
        serve_ctl(listener, machine.clone(), run.ctl.clone());
    }
    if agent && !channels.agent.as_os_str().is_empty() {
        let listener = bind(&channels.agent)?;
        serve_agent(listener, machine.clone());
    }
    Ok(())
}

/// Bind a guest-channel socket, replacing one left by a previous run — a
/// restarted machine rebinds its ports just as a respawned QEMU does.
/// The machine behind a vmlab-hv control socket: the protocol crate's own
/// server, answering each command the way the in-memory [`FakeControl`]
/// does, and announcing a guest power-off as vmlab-hv does — a `shutdown`
/// event, then the exit. Returns the adapter's client, connected.
fn serve_vmlab_hv(
    socket: &Path,
    machine: &Arc<FakeProc>,
    run: &Run,
    script: &Script,
) -> Result<impl std::future::Future<Output = Result<super::vmlab_hv::control::HvControl>> + use<>>
{
    use vmlab_hv_proto::control::{Capability, Command, ErrorCode, Event, Outcome, ShutdownReason};
    use vmlab_hv_proto::server::Server;

    if let Some(parent) = socket.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(socket);
    let listener = std::os::unix::net::UnixListener::bind(socket)?;
    // A guest power-off is an event and then an exit, from outside the
    // handler, which cannot broadcast through the server that owns it.
    let (power_off, powered_off) = std::sync::mpsc::sync_channel::<ShutdownReason>(4);
    let _ = machine.power_off.set(power_off.clone());
    let capabilities = if script.capabilities.snapshots {
        vec![Capability::Snapshots]
    } else {
        Vec::new()
    };
    let m = machine.clone();
    let (ignores_powerdown, ignores_quit) = (run.ignores_powerdown, run.ignores_quit);
    let tx = std::sync::Mutex::new(power_off.clone());
    let save_refused = script.snapshot_save_refused.clone();
    // S3, as vmlab-hv reports it: `suspend` as the guest sleeps, and a
    // `resume` while it is asleep wakes it with `wakeup`.
    let (wake, woken) = std::sync::mpsc::channel::<Event>();
    let wake_tx = std::sync::Mutex::new(wake.clone());
    let server = Server::new("fake-vmlab-hv", capabilities, move |command: Command| {
        let ok = Outcome::Ok { status: None };
        let mut snapshots = m.snapshots.lock().expect("fake snapshots lock");
        match command {
            Command::Resume if *m.asleep.borrow() => {
                m.asleep.send_replace(false);
                let _ = wake_tx.lock().expect("wake sender").send(Event::Wakeup);
                ok
            }
            Command::Status | Command::Resume | Command::Pause => ok,
            Command::Powerdown => {
                if !ignores_powerdown {
                    let _ = tx
                        .lock()
                        .expect("power-off sender")
                        .send(ShutdownReason::GuestShutdown);
                }
                ok
            }
            Command::Quit => {
                if !ignores_quit {
                    m.end("exit status: 0");
                }
                ok
            }
            Command::SnapshotSave { .. } if save_refused.is_some() => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: save_refused.clone().unwrap_or_default(),
            },
            Command::SnapshotSave { name } => {
                snapshots.insert(name);
                ok
            }
            Command::SnapshotLoad { name } if !snapshots.contains(&name) => Outcome::Error {
                code: ErrorCode::SnapshotNotFound,
                message: format!("no snapshot `{name}`"),
            },
            Command::SnapshotLoad { .. } => ok,
            Command::SnapshotDelete { name } => {
                snapshots.remove(&name);
                ok
            }
            Command::DeviceAdd { .. } => ok,
            Command::Unsupported => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: "unsupported request".into(),
            },
            Command::Debug { .. } => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: "debug feature is not advertised by this fake".into(),
            },
            Command::NetAttach { .. } => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: "passed TAP queues are not advertised by this fake".into(),
            },
            Command::SetBalloonTarget { .. } | Command::BalloonStats => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: "machine has no balloon".into(),
            },
            Command::SetLogFilter { .. } | Command::DumpDiagnostics => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: "diagnostics are not advertised by this fake".into(),
            },
            Command::EjectMedia { .. } | Command::ChangeMedia { .. } => Outcome::Error {
                code: ErrorCode::Unsupported,
                message: "media is not advertised by this fake".into(),
            },
            // A USB unplug completes as it is asked for.
            Command::DeviceDel { id } => {
                let _ = wake_tx
                    .lock()
                    .expect("wake sender")
                    .send(Event::DeviceDeleted { id });
                ok
            }
        }
    });
    let broadcaster = server.clone();
    let sleeps = server.clone();
    std::thread::spawn(move || server.serve(listener));
    std::thread::spawn(move || {
        while let Ok(event) = woken.recv() {
            sleeps.broadcast(event);
        }
    });
    if let Some(after) = run.sleeps_after {
        let m = machine.clone();
        let wake = wake.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            if m.is_running() {
                let _ = wake.send(Event::Suspend);
            }
        });
    }
    // An in-place reset: the old agent goes with the guest, the event is
    // sent, and the rebooted guest's agent answers after the gap.
    if let Some((after, gap)) = run.resets {
        let m = machine.clone();
        let wake = wake.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            if !m.is_running() {
                return;
            }
            m.agent.lock().expect("fake agent lock").down = true;
            let _ = wake.send(Event::Reset);
            tokio::time::sleep(gap).await;
            let mut agent = m.agent.lock().expect("fake agent lock");
            agent.instance += 1;
            agent.down = false;
        });
    }
    let m = machine.clone();
    std::thread::spawn(move || {
        if let Ok(reason) = powered_off.recv() {
            broadcaster.broadcast(Event::Shutdown { reason });
            // The event is on the wire before the exit, as vmlab-hv sends it.
            std::thread::sleep(Duration::from_millis(50));
            m.end("exit status: 0");
        }
    });
    if let Some(exit) = run.exits.clone().filter(|e| e.guest_initiated) {
        // The scheduled exit above already ends the machine; this is the
        // event that precedes it, sent a beat earlier.
        tokio::spawn(async move {
            tokio::time::sleep(exit.after.saturating_sub(Duration::from_millis(40))).await;
            let _ = power_off.send(ShutdownReason::GuestShutdown);
        });
    }
    let socket = socket.to_path_buf();
    Ok(async move { super::vmlab_hv::control::HvControl::connect(&socket).await })
}

fn bind(path: &Path) -> Result<UnixListener> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(path);
    Ok(UnixListener::bind(path)?)
}

/// A fake cinit on `vmlab.ctl.0`: announce boot, block on the spec, then
/// report the scripted lifecycle. A `stop` command signals the container and
/// powers the micro-VM off, which is the whole of the container stop ladder's
/// first rung. The connection goes with the machine, however it ends: a dead
/// emulator closes its side of the socket, and the host's reader sees EOF.
fn serve_ctl(listener: UnixListener, machine: Arc<FakeProc>, timeline: Vec<(Duration, CtlEvent)>) {
    tokio::spawn(async move {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = machine.ended() => return,
        };
        let Ok((stream, _)) = accepted else {
            return;
        };
        let (read_half, write_half) = stream.into_split();
        let out = Arc::new(Mutex::new(write_half));
        let send = |ev: CtlEvent| {
            let out = out.clone();
            async move {
                let mut line = serde_json::to_string(&ev).expect("ctl event");
                line.push('\n');
                let _ = out.lock().await.write_all(line.as_bytes()).await;
            }
        };

        // cinit announces boot until the spec lands, once it runs.
        machine.cpus_released().await;
        send(CtlEvent::Boot {
            proto_version: CTL_PROTO,
        })
        .await;

        let mut specced = false;
        let mut lines = BufReader::new(read_half).lines();
        loop {
            let line = tokio::select! {
                line = lines.next_line() => line,
                () = machine.ended() => return,
            };
            let Ok(Some(line)) = line else {
                return;
            };
            let Ok(cmd) = serde_json::from_str::<CtlCommand>(line.trim()) else {
                continue;
            };
            match cmd {
                // The first spec unblocks the boot; cinit ignores duplicates.
                CtlCommand::Spec { .. } if !specced => {
                    specced = true;
                    machine.note_cpu("spec".into());
                    let machine = machine.clone();
                    let out = out.clone();
                    let timeline = timeline.clone();
                    tokio::spawn(async move {
                        for (delay, ev) in timeline {
                            // A machine that has ended reports nothing more,
                            // and lets go of its side of the socket.
                            tokio::select! {
                                () = tokio::time::sleep(delay) => {}
                                () = machine.ended() => return,
                            }
                            let mut line = serde_json::to_string(&ev).expect("ctl event");
                            line.push('\n');
                            if out.lock().await.write_all(line.as_bytes()).await.is_err() {
                                return;
                            }
                            // cinit powers the micro-VM off once the
                            // container process is gone.
                            if matches!(ev, CtlEvent::Exited { .. }) {
                                machine.end("exit status: 0");
                                return;
                            }
                        }
                    });
                }
                CtlCommand::Stop { .. } => {
                    send(CtlEvent::Exited { code: 0 }).await;
                    machine.end("exit status: 0");
                    return;
                }
                _ => {}
            }
        }
    });
}

/// A fake vmlab-agent on `vmlab.agent.0`: enough of the frame protocol to
/// complete the handshake, answer pings, and act on a shutdown request. Loops
/// on accept because the host reconnects whenever its cached handle dies.
/// Hello and pong both name the agent process running at that moment, so a
/// scripted restart answers the next ping as somebody else.
fn serve_agent(listener: UnixListener, machine: Arc<FakeProc>) {
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                () = machine.ended() => return,
            };
            let Ok((stream, _)) = accepted else {
                return;
            };
            agent_session(stream, machine.clone()).await;
        }
    });
}

async fn agent_session(stream: UnixStream, machine: Arc<FakeProc>) {
    let (mut rx, mut tx) = stream.into_split();
    let mut dec = FrameDecoder::new();
    let mut buf = [0u8; 8192];
    let mut late_exec = None;
    // On a UART the agent speaks first, with a NUL (`AgentHandle`'s
    // `Greeting::GuestFirst`). A played guest can have one.
    if machine.guest.is_some() && !machine.agent_down() && tx.write_all(&[0]).await.is_err() {
        return;
    }
    // The commands of a played guest that wait for the end of their input.
    let mut commands = std::collections::HashMap::<u32, (Vec<String>, Vec<u8>)>::new();
    loop {
        let n = match rx.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        dec.push(&buf[..n]);
        while let Some(Frame {
            kind,
            payload,
            channel,
        }) = dec.next_frame()
        {
            if kind == FrameKind::Data
                && let Some((_, stdin)) = commands.get_mut(&channel)
            {
                stdin.extend_from_slice(&payload);
            }
            if kind != FrameKind::Ctrl {
                continue;
            }
            let Ok(msg) = serde_json::from_slice::<HostMsg>(&payload) else {
                continue;
            };
            // Mid-restart the old process is gone: its connection drops, and
            // nothing answers a new one until the replacement is up.
            if machine.agent_down() {
                return;
            }
            let (instance, agent_version) = machine.agent_now();
            let reply = match msg {
                HostMsg::Hello { token, .. } => AgentMsg::Hello {
                    proto_version: AGENT_PROTO,
                    agent_version,
                    os: "linux".into(),
                    features: vec!["exec".into(), "fileops".into(), "terminal".into()],
                    token,
                    instance: Some(instance),
                },
                HostMsg::Ping if machine.agent_ignores_pings => continue,
                HostMsg::Ping => AgentMsg::Pong {
                    instance: Some(instance),
                },
                HostMsg::NetInfo => AgentMsg::NetInfo {
                    interfaces: Vec::new(),
                },
                HostMsg::OpenExec { id, argv, .. } => {
                    let opened = encode_ctrl(&AgentMsg::Opened { id }).unwrap();
                    if tx.write_all(&opened).await.is_err() {
                        return;
                    }
                    if machine.agent_journal {
                        machine.note(format!("agent exec {}", argv.join(" ")));
                    }
                    if machine.guest.is_some() {
                        commands.insert(id, (argv, Vec::new()));
                        continue;
                    }
                    if machine.agent_first_exec_late.swap(false, Ordering::Relaxed) {
                        late_exec = Some(id);
                        continue;
                    }
                    let fails = machine
                        .agent_exec_fails
                        .as_deref()
                        .is_some_and(|needle| argv.iter().any(|a| a.contains(needle)));
                    AgentMsg::Exited {
                        id,
                        code: i32::from(fails),
                    }
                }
                HostMsg::Eof { id } if commands.contains_key(&id) => {
                    let (argv, stdin) = commands.remove(&id).expect("a waiting command");
                    let Some(Played(guest)) = &machine.guest else {
                        continue;
                    };
                    let Some((code, output)) = guest.exec(&argv, &stdin) else {
                        continue;
                    };
                    if let Some(gap) = guest.resets_after(&argv) {
                        machine.clone().reset_itself(gap);
                    }
                    let output =
                        vmlab_agent_proto::encode_frame(FrameKind::Data, id, output.as_bytes());
                    if tx.write_all(&output).await.is_err() {
                        return;
                    }
                    AgentMsg::Exited { id, code }
                }
                HostMsg::Eof { id } if late_exec == Some(id) => {
                    machine.note("agent late exec stdin closed".into());
                    continue;
                }
                HostMsg::Close { id } if late_exec == Some(id) => {
                    late_exec = None;
                    machine.note("agent late exec reply".into());
                    AgentMsg::Exited { id, code: 1 }
                }
                HostMsg::OpenTail { id, .. } => {
                    let opened = encode_ctrl(&AgentMsg::Opened { id }).unwrap();
                    if tx.write_all(&opened).await.is_err() {
                        return;
                    }
                    for byte in "é".as_bytes() {
                        let frame = vmlab_agent_proto::encode_frame(FrameKind::Data, id, &[*byte]);
                        if tx.write_all(&frame).await.is_err() {
                            return;
                        }
                    }
                    AgentMsg::Exited { id, code: 0 }
                }
                HostMsg::Shutdown { mode } => {
                    if machine.ignores_agent_shutdown {
                        machine.note("agent shutdown ignored".into());
                    } else if machine.agent_journal {
                        machine.note("agent shutdown".into());
                    }
                    AgentMsg::ShuttingDown { mode }
                }
                // Advertised so a caller gets as far as asking, refused so
                // the asking fails the way a real agent's refusal does.
                HostMsg::OpenFileOps { id, .. } => {
                    if machine.agent_journal {
                        machine.note("agent fileops".into());
                    }
                    AgentMsg::Error {
                        id: Some(id),
                        msg: "the fake agent serves no file session".into(),
                    }
                }
                _ => continue,
            };
            let shutting_down = matches!(reply, AgentMsg::ShuttingDown { .. });
            let Ok(frame) = encode_ctrl(&reply) else {
                return;
            };
            if tx.write_all(&frame).await.is_err() {
                return;
            }
            if shutting_down && !machine.ignores_agent_shutdown {
                machine.guest_powers_off();
                return;
            }
        }
    }
}
