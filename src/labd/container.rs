//! Per-container runtime (PRD §18): scratch/config preparation, the micro-VM
//! QEMU spawn, the ctl-channel lifecycle, readiness with the
//! healthcheck gate, and the stop ladder. Mirrors [`super::vm`] — a container
//! is "a VM whose OS is the guest asset and whose workload is one OCI image".

// This runtime is consumed by labd's orchestration wiring, which lands in
// the next stage; until then only the tests reach parts of it.
#![allow(clippy::too_many_arguments)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use tokio::sync::{Mutex, RwLock};

use vmlab_cinit_proto::{
    ContainerSpec, CtlCommand, CtlEvent, HealthSpec, RuntimeMode, SmbInfo, VolumeMount,
};

use super::container_ctl::CtlHandle;
use super::hypervisor::{Control, Hypervisor, Process};
use super::vm::{PowerState, Startup, StopReason};
use crate::config::hypervisor::{HypervisorKind, SelectionSource};
use crate::config::model::{self, MacAddr, VolumeSource};
use crate::oci::image::model::{ImageConfig, ImageHealthcheck};
use crate::oci::image::pull::PulledImage;
use crate::qemu::container::ContainerVmPaths;
use crate::qemu::{self, ResolvedContainer};
use crate::sync::LockRecover as _;

/// Scratch (overlay upper layer) qcow2 virtual size. Sparse — real usage is
/// whatever the container writes.
pub(crate) const SCRATCH_SIZE: u64 = 2 << 30;

/// What to tell a user whose container has no answering vmlab-agent. Every
/// boot asset vmlab ships runs one, so a micro-VM that has not answered yet
/// is far more likely still booting than built without it.
fn no_agent_hint(answered_before: bool) -> String {
    if answered_before {
        "the container's vmlab-agent answered earlier but does not now — the micro-VM may be \
         restarting or shutting down; retry once it is back"
            .to_string()
    } else {
        "the container's vmlab-agent has not answered yet — the micro-VM is likely still \
         booting; retry once `vmlab status` shows it ready (if it never answers, the guest boot \
         asset may predate the agent: rebuild with guest/build-asset.sh and reinstall)"
            .to_string()
    }
}

pub struct ContainerDirs {
    /// `.vmlab/containers/<name>` — scratch qcow2, cfg/ (container.json).
    pub local: PathBuf,
    /// `$XDG_RUNTIME_DIR/vmlab/labs/<lab>/containers/<name>` — sockets.
    pub run: PathBuf,
    /// `~/.local/state/vmlab/labs/<lab>/containers/<name>` — logs.
    pub logs: PathBuf,
}

impl ContainerDirs {
    /// Mirrors [`super::vm::VmDirs`]; the lab-local base honours
    /// `VMLAB_WORK_DIR` via [`crate::paths::lab_local_dir`].
    pub fn new(lab_root: &Path, lab: &str, name: &str) -> Self {
        Self {
            local: crate::paths::lab_local_dir(lab_root)
                .join("containers")
                .join(name),
            run: crate::paths::machine_runtime_dir(lab, crate::paths::MachineKind::Container, name),
            logs: crate::paths::state_dir()
                .join("labs")
                .join(lab)
                .join("containers")
                .join(name),
        }
    }

    pub fn qmp_sock(&self) -> PathBuf {
        self.run.join("qmp.sock")
    }

    /// The socket the micro-VM's hypervisor is controlled on: QMP for QEMU,
    /// vmlab-hv's own protocol beside it (§22).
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
    pub fn ctl_sock(&self) -> PathBuf {
        self.run.join("ctl.sock")
    }
    /// The `vmlab.agent.0` channel socket (terminals/exec/files).
    pub fn agent_sock(&self) -> PathBuf {
        self.run.join("agent.sock")
    }
    /// Host-side unix socket re-exposing one agent terminal session as a
    /// raw byte pipe (what `vmlab container shell` and the web terminal
    /// attach to).
    pub fn term_session_sock(&self, id: u32) -> PathBuf {
        self.run.join(format!("term-{id}.sock"))
    }
    /// vhost-user socket of the i-th volume's virtiofsd.
    pub fn vfs_sock(&self, i: usize) -> PathBuf {
        self.run.join(format!("vfs{i}.sock"))
    }
    pub fn nic_sock(&self, i: usize) -> PathBuf {
        self.run.join(format!("nic{i}.sock"))
    }
    /// Overlay upper-layer disk (formatted ext4 by cinit on first boot).
    pub fn scratch_disk(&self) -> PathBuf {
        self.local.join("scratch.qcow2")
    }

    /// The manifest digest of the image the scratch layer was made over (see
    /// [`scratch_image_refusal`]). Kept beside the layer, so it goes wherever
    /// the layer goes and is deleted with it.
    pub fn scratch_image(&self) -> PathBuf {
        self.local.join("scratch-image")
    }

    /// Publish the disk last. A digest alone is ignored and replaced on retry,
    /// whereas a disk alone is a legacy layer adopted by the next image (§18).
    async fn prepare_scratch(
        &self,
        digest: &str,
        create: impl AsyncFnOnce(&Path, u64) -> Result<()>,
    ) -> Result<()> {
        let disk = self.scratch_disk();
        let record = self.scratch_image();
        let existing = disk.try_exists()?;
        if existing && record.try_exists()? {
            return Ok(());
        }

        let stage = tempfile::tempdir_in(&self.local)?;
        let staged_disk = stage.path().join("scratch.qcow2");
        if !existing {
            create(&staged_disk, SCRATCH_SIZE).await?;
        }
        let staged_record = stage.path().join("scratch-image");
        std::fs::write(&staged_record, digest)?;
        std::fs::rename(staged_record, &record)
            .with_context(|| format!("publishing {}", record.display()))?;
        if !existing {
            std::fs::rename(staged_disk, &disk)
                .with_context(|| format!("publishing {}", disk.display()))?;
        }
        Ok(())
    }
    /// Debug copy of the merged spec. The guest receives the spec over the
    /// ctl channel (plus the SMB credential, which this copy omits) — this
    /// file exists purely for humans troubleshooting a container.
    pub fn container_json(&self) -> PathBuf {
        self.local.join("container.json")
    }
    /// Serial console log: kernel messages + container stdout/stderr.
    pub fn console_log(&self) -> PathBuf {
        self.logs.join("console.log")
    }
}

/// Host directory backing a named volume. LAB-scoped — `.vmlab/volumes/<name>`
/// under the lab work root ([`crate::paths::lab_local_dir`]) — so containers
/// naming the same volume share data; retained until lab destroy.
pub fn named_volume_dir(lab_local: &Path, volume: &str) -> PathBuf {
    lab_local.join("volumes").join(volume)
}

/// SMB share name for a container's i-th volume. Deterministic from the
/// container name alone, so [`build_spec`] (guest mount source) and
/// [`resolve_volume_hosts`] (host export) agree without plumbing.
pub fn volume_share_name(container: &str, i: usize) -> String {
    format!("vol-{container}-{i}")
}

/// The virtio-fs mount tag of a container volume, from its share name. The
/// device takes at most 36 bytes and a share name carries the container's
/// name, a DNS label of up to 63, so the one that goes to the hypervisor and
/// the one cinit mounts both come from here.
pub fn volume_mount_tag(share: &str) -> String {
    crate::qemu::virtiofsd::mount_tag(share)
}

/// Resolve the config's volume list to concrete exports in declaration
/// order: (share name, host dir, read-only). Relative host binds resolve
/// against the lab root; named volumes land under the lab work dir. Each
/// export is served by a per-volume virtiofsd (vhost-user-fs device,
/// snapshot-safe via its migration mode) or, when the host has no
/// virtiofsd, by the lab's `smbd` at the segment gateway (PRD §18; volume
/// contents stay outside snapshot scope either way).
pub fn resolve_volume_hosts(
    cfg: &model::Container,
    lab_root: &Path,
) -> Vec<(String, PathBuf, bool)> {
    let lab_local = crate::paths::lab_local_dir(lab_root);
    cfg.volumes
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let host = match &v.source {
                VolumeSource::Host(p) if p.is_absolute() => p.clone(),
                VolumeSource::Host(p) => lab_root.join(p),
                VolumeSource::Named(name) => named_volume_dir(&lab_local, name),
            };
            (volume_share_name(&cfg.name, i), host, v.read_only)
        })
        .collect()
}

/// Why `container` cannot start on the scratch layer it has: the layer was
/// made over the image `recorded`, and the image pinned now is `pinned`
/// (both manifest digests). `None` when they agree.
///
/// The layer is an overlayfs upper directory (§18). Its files shadow the
/// image's and its whiteouts hide them, so over another image the container
/// would run a mix of the two, and replacing the layer would silently
/// destroy what the container wrote. As for a VM's clone (§7.1), the way
/// forward is to say so. Compared by digest, not by the `image =` line, so a
/// tag that was pulled again to another digest is refused too.
pub fn scratch_image_refusal(
    container: &str,
    recorded: &str,
    declared: &str,
    pinned: &str,
) -> Option<String> {
    (recorded != pinned).then(|| {
        format!(
            "container \"{container}\": its writable layer was made over image {recorded}, \
             but vmlab.wcl now declares \"{declared}\", pinned at {pinned} — a writable \
             layer is only valid over the image it was made on. Run `vmlab container \
             destroy {container}` (or `vmlab destroy`) to discard the layer and its \
             snapshots and start from \"{declared}\", or put the image line back"
        )
    })
}

/// Merge the image config with the lab overrides into the `container.json`
/// document cinit applies verbatim.
///
/// Docker semantics throughout: env overrides replace by key (image order
/// preserved, new keys appended in override order); an entrypoint override
/// with no cmd override *clears* the image cmd rather than inheriting it.
pub fn build_spec(cfg: &model::Container, image: &ImageConfig, hostname: &str) -> ContainerSpec {
    let img = &image.config;

    let entrypoint = cfg
        .entrypoint
        .clone()
        .unwrap_or_else(|| img.entrypoint.clone());
    let cmd = match (&cfg.command, &cfg.entrypoint) {
        (Some(command), _) => command.clone(),
        // Docker: a new entrypoint invalidates the image's cmd.
        (None, Some(_)) => Vec::new(),
        (None, None) => img.cmd.clone(),
    };

    let mut env: Vec<(String, String)> = img
        .env
        .iter()
        .map(|e| match e.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (e.clone(), String::new()),
        })
        .collect();
    for o in &cfg.env {
        match env.iter_mut().find(|(k, _)| *k == o.name) {
            Some(slot) => slot.1 = o.value.clone(),
            None => env.push((o.name.clone(), o.value.clone())),
        }
    }

    let workdir = cfg
        .workdir
        .clone()
        .or_else(|| (!img.working_dir.is_empty()).then(|| img.working_dir.clone()));
    let user = cfg
        .user
        .clone()
        .or_else(|| (!img.user.is_empty()).then(|| img.user.clone()));

    let healthcheck = match &cfg.healthcheck {
        Some(h) => Some(HealthSpec {
            command: h.command.clone(),
            interval_secs: h.interval.as_secs().max(1),
            timeout_secs: h.timeout.as_secs().max(1),
            retries: h.retries,
            start_period_secs: h.start_period.as_secs(),
        }),
        None => img.healthcheck.as_ref().and_then(health_from_image),
    };
    let mode = match cfg.mode {
        model::ContainerMode::Workload => RuntimeMode::Workload,
        model::ContainerMode::Idle => RuntimeMode::Idle,
    };

    ContainerSpec {
        hostname: hostname.to_string(),
        mode,
        entrypoint,
        cmd,
        env,
        workdir,
        user,
        // The config has no stop_signal knob; the image's StopSignal wins,
        // None lets cinit default to SIGTERM.
        stop_signal: img.stop_signal.clone(),
        stop_grace_secs: 10,
        volumes: cfg
            .volumes
            .iter()
            .enumerate()
            .map(|(i, v)| VolumeMount {
                share: volume_share_name(&cfg.name, i),
                target: v.target.clone(),
                read_only: v.read_only,
                // Filled per send when the volumes ride virtiofs (see
                // `ContainerInstance::spec_for_guest`) — the transport is a
                // start-time host decision, not part of the merged spec.
                tag: None,
            })
            .collect(),
        // Filled per send from the lab's live SMB server (see
        // `ContainerInstance::spec_for_guest`) — never persisted.
        smb: None,
        nics: cfg.nics.len() as u32,
        healthcheck: (mode == RuntimeMode::Workload)
            .then_some(healthcheck)
            .flatten(),
    }
}

/// Convert an image-baked `HEALTHCHECK` (Go-duration nanoseconds, docker
/// defaults) to a [`HealthSpec`]. `["NONE"]`, an empty test, or an unknown
/// probe kind disable the check.
fn health_from_image(hc: &ImageHealthcheck) -> Option<HealthSpec> {
    let command = match hc.test.first().map(String::as_str) {
        Some("CMD") => hc.test[1..].to_vec(),
        Some("CMD-SHELL") => vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            hc.test.get(1).cloned().unwrap_or_default(),
        ],
        _ => return None,
    };
    if command.is_empty() {
        return None;
    }
    // Docker treats 0 (and absence) as "use the default"; sub-second values
    // round up so a positive setting never becomes zero.
    let secs = |ns: Option<i64>, default: u64| match ns {
        Some(n) if n > 0 => (n as u64).div_ceil(1_000_000_000),
        _ => default,
    };
    Some(HealthSpec {
        command,
        interval_secs: secs(hc.interval, 30),
        timeout_secs: secs(hc.timeout, 30),
        retries: hc.retries.filter(|r| *r > 0).unwrap_or(3),
        start_period_secs: secs(hc.start_period, 0),
    })
}

/// The lifecycle callbacks a `start` installs.
/// `on_exit(reason, exit_code)` fires on every QEMU exit;
/// `on_ready` at most once per `start`; `on_health` on every health
/// transition.
struct Callbacks {
    on_exit: Box<dyn Fn(StopReason, Option<i32>) + Send + Sync>,
    on_ready: Box<dyn Fn() + Send + Sync>,
    on_health: Box<dyn Fn(bool) + Send + Sync>,
    ready_fired: AtomicBool,
}

/// The image-derived half of a container: the pulled image (rootfs squashfs
/// and config) plus the pre-merged spec ([`build_spec`]) cinit receives over
/// the ctl channel. Behind a lock on [`ContainerInstance`] so a deferred
/// registry pull can bind it after the daemon is already up (`None` until
/// then).
pub struct ImageParts {
    pub image: PulledImage,
    pub spec: ContainerSpec,
}

pub struct ContainerInstance {
    pub lab: String,
    pub cfg: model::Container,
    /// Micro-VM hardware from the one resolver, for both machine kinds
    /// (ADR-0008) — including the arch, which is the lab's and must match
    /// the pulled image.
    pub resolved: ResolvedContainer,
    pub dirs: ContainerDirs,
    pub macs: Vec<MacAddr>,
    /// Effective MTU of each NIC's segment, in declaration order.
    pub nic_mtus: Vec<u16>,
    /// See [`ImageParts`] — std lock (never held across await); `None` while
    /// the deferred image pull is still pending.
    image: std::sync::RwLock<Option<Arc<ImageParts>>>,
    /// SMB volume exports in declaration order: (share name, host dir,
    /// read-only) — see [`resolve_volume_hosts`].
    pub volumes: Vec<(String, PathBuf, bool)>,
    /// How the guest reaches the lab's SMB server for volume mounts —
    /// set by the lab once its `smbd` is up, before any volume-declaring
    /// start. Only consulted when the volumes ride CIFS (no virtiofsd).
    smb: RwLock<Option<SmbInfo>>,
    /// The per-volume virtiofsd daemons of the current run (empty when the
    /// volumes ride CIFS). Killed on teardown; respawned by every start
    /// attempt.
    virtiofsd: Mutex<Vec<Arc<dyn Process>>>,
    /// This run's volumes are vhost-user-fs devices (virtiofsd found and
    /// spawned) rather than CIFS mounts. Decided per start attempt;
    /// `spec_for_guest` tags the volumes accordingly.
    virtiofs_active: AtomicBool,
    /// Why this run cannot be snapshotted online: its volumes are served by
    /// a virtiofsd that cannot carry their state. Recorded as the daemons
    /// start. Std lock: never held across an await.
    snapshot_refusal: std::sync::Mutex<Option<String>>,

    state: RwLock<PowerState>,
    /// Keeps WSL running from the start of this machine to its end.
    wsl: std::sync::Mutex<Option<crate::wsl::hold::Lease>>,
    snapshot_gate: Arc<Mutex<()>>,
    /// The bundled vmlab-agent answers its handshake.
    agent_up: RwLock<bool>,
    /// cinit reported the container process running (ctl `started`).
    started: RwLock<bool>,
    /// Started, agent up, and past the healthcheck gate (first healthy, or
    /// no healthcheck). Gates dependents and provisions.
    ready: RwLock<bool>,
    stop_requested: RwLock<bool>,
    /// Latest healthcheck verdict; `None` until the first report (or when
    /// there is no healthcheck).
    healthy: RwLock<Option<bool>>,
    /// Exit code from the ctl `exited` event of the last run.
    last_exit: RwLock<Option<i32>>,
    qemu: Mutex<Option<Arc<dyn Process>>>,
    /// The running micro-VM's control channel (see [`Control`]); `None` while
    /// stopped.
    control: Mutex<Option<Arc<dyn Control>>>,
    ctl: Mutex<Option<CtlHandle>>,
    /// Lazy vmlab-agent connection (terminals/exec/files — same channel as
    /// full VMs; the agent is spawned by cinit inside the micro-VM).
    agent: super::machine::AgentSlot,
    /// How this micro-VM reaches the host to actually run — see
    /// [`super::hypervisor`]. QEMU or vmlab-hv in production (§22); a fake
    /// in tests, which is what makes the start ladder and the readiness gate
    /// testable.
    hv: Arc<dyn Hypervisor>,
    /// Which hypervisor `hv` is, as the machine reports it and its snapshots
    /// record it (§22).
    hypervisor: HypervisorKind,
    hypervisor_fallback: Option<String>,
    /// The rung of the selection ladder the lab builder chose `hypervisor`
    /// on. `None` on a container nothing selected a hypervisor for.
    selection_source: Option<crate::config::hypervisor::SelectionSource>,
    /// Probe the host in production; fake-driven tests inject their own
    /// facts so container starts do not depend on the test host's KVM.
    host_facts: Arc<dyn Fn() -> crate::config::hypervisor::HostFacts + Send + Sync>,
}

impl ContainerInstance {
    pub fn new(
        lab: &str,
        cfg: model::Container,
        resolved: ResolvedContainer,
        dirs: ContainerDirs,
        macs: Vec<MacAddr>,
        nic_mtus: Vec<u16>,
        image: Option<PulledImage>,
        volumes: Vec<(String, PathBuf, bool)>,
        hypervisor: HypervisorKind,
        hv: Arc<dyn Hypervisor>,
    ) -> Arc<Self> {
        let parts = image.map(|image| {
            let spec = build_spec(&cfg, &image.config, &cfg.name);
            Arc::new(ImageParts { image, spec })
        });
        Arc::new(Self {
            lab: lab.to_string(),
            cfg,
            resolved,
            dirs,
            macs,
            nic_mtus,
            image: std::sync::RwLock::new(parts),
            volumes,
            smb: RwLock::new(None),
            virtiofsd: Mutex::new(Vec::new()),
            virtiofs_active: AtomicBool::new(false),
            snapshot_refusal: std::sync::Mutex::new(None),
            state: RwLock::new(PowerState::Stopped),
            wsl: std::sync::Mutex::default(),
            snapshot_gate: Arc::default(),
            agent_up: RwLock::new(false),
            started: RwLock::new(false),
            ready: RwLock::new(false),
            stop_requested: RwLock::new(false),
            healthy: RwLock::new(None),
            last_exit: RwLock::new(None),
            qemu: Mutex::new(None),
            control: Mutex::new(None),
            ctl: Mutex::new(None),
            agent: super::machine::AgentSlot::default(),
            hv,
            hypervisor,
            hypervisor_fallback: None,
            selection_source: None,
            host_facts: Arc::new(crate::config::hypervisor::HostFacts::probe),
        })
    }

    pub(super) fn with_hypervisor_fallback(
        mut self: Arc<Self>,
        reason: Option<String>,
    ) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("new container is unshared")
            .hypervisor_fallback = reason;
        self
    }

    pub(super) fn with_selection_source(
        mut self: Arc<Self>,
        source: crate::config::hypervisor::SelectionSource,
    ) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("new container is unshared")
            .selection_source = Some(source);
        self
    }

    #[cfg(test)]
    pub(crate) fn set_host_facts(
        self: &mut Arc<Self>,
        facts: crate::config::hypervisor::HostFacts,
    ) {
        Arc::get_mut(self).expect("sole owner").host_facts = Arc::new(move || facts.clone());
    }

    /// The pulled image + merged spec, or an error while the deferred pull
    /// is still pending (`vmlab pull` / `up` binds it).
    pub fn image_parts(&self) -> Result<Arc<ImageParts>> {
        self.image
            .read()
            .expect("image lock")
            .clone()
            .ok_or_else(|| {
                anyhow!(
                    "{}: image not pulled yet — run `vmlab pull` or `vmlab up`",
                    self.cfg.name
                )
            })
    }

    /// The pinned manifest digest, when the image is bound.
    pub fn image_digest(&self) -> Option<String> {
        self.image
            .read()
            .expect("image lock")
            .as_ref()
            .map(|p| p.image.manifest_digest.clone())
    }

    /// Refuse when the scratch layer this container already has was made over
    /// another image than the one pinned now (see [`scratch_image_refusal`]).
    ///
    /// Checked by `up` before it starts anything, for a container whose image
    /// is bound by then, and again by every start, which is the first point a
    /// freshly pulled image's digest is known.
    pub fn check_scratch_image(&self) -> Result<()> {
        let Some(pinned) = self.image_digest() else {
            return Ok(());
        };
        if !self.dirs.scratch_disk().try_exists()? {
            return Ok(());
        }
        let recorded = match std::fs::read_to_string(self.dirs.scratch_image()) {
            Ok(recorded) => recorded,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(anyhow::Error::from(e))
                    .with_context(|| format!("reading {}", self.dirs.scratch_image().display()));
            }
        };
        let declared = self.cfg.image.reference.as_str();
        match scratch_image_refusal(&self.cfg.name, recorded.trim(), declared, &pinned) {
            Some(why) => bail!(why),
            None => Ok(()),
        }
    }

    /// Bind the image resolved by a deferred pull (re-merges the spec).
    pub fn set_image(&self, image: PulledImage) {
        let spec = build_spec(&self.cfg, &image.config, &self.cfg.name);
        *self.image.write().expect("image lock") = Some(Arc::new(ImageParts { image, spec }));
    }

    async fn power_state(&self) -> PowerState {
        *self.state.read().await
    }

    async fn ready_flag(&self) -> bool {
        *self.ready.read().await
    }

    async fn agent_up_flag(&self) -> bool {
        *self.agent_up.read().await
    }

    /// Latest healthcheck verdict (`None`: no check, or no report yet).
    async fn health_verdict(&self) -> Option<bool> {
        *self.healthy.read().await
    }

    /// Exit code of the last completed run, from the ctl `exited` event.
    pub async fn last_exit(&self) -> Option<i32> {
        *self.last_exit.read().await
    }

    /// One of the running micro-VM's capabilities (ADR-0020) — the
    /// scratch-disk snapshots are the only ones a container uses. Absent both
    /// when the container is stopped and when its hypervisor does not report
    /// it — an in-memory adapter reports none — and either way the answer is
    /// that it is not running, as it always has been.
    async fn capability<T>(&self, pick: impl FnOnce(&dyn Control) -> Option<T>) -> Result<T> {
        self.control
            .lock()
            .await
            .as_deref()
            .and_then(pick)
            .ok_or_else(|| anyhow!("{}: not running", self.cfg.name))
    }

    /// The running micro-VM's control channel itself, for the pause and
    /// resume an online restore brackets its load with.
    async fn running_control(&self) -> Result<Arc<dyn Control>> {
        self.control
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("{}: not running", self.cfg.name))
    }

    pub async fn ctl(&self) -> Result<CtlHandle> {
        self.ctl
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("{}: not running", self.cfg.name))
    }

    /// The vmlab-agent channel, connecting (with the token handshake) on
    /// first use — the same discipline as `VmInstance::agent`.
    async fn agent_handle(&self) -> Result<super::vm_agent::AgentHandle> {
        if self.power_state().await != PowerState::Running {
            return Err(super::machine::AgentUnavailable::NotRunning(self.cfg.name.clone()).into());
        }
        let hint = no_agent_hint(self.agent_up_flag().await);
        self.agent
            .connect(&self.cfg.name, &self.dirs.agent_sock(), &hint)
            .await
    }

    /// Whether the vmlab-agent answers right now, sharing (and populating)
    /// the cached handle.
    async fn agent_probe(&self) -> bool {
        if self.power_state().await != PowerState::Running {
            return false;
        }
        self.agent.probe(&self.dirs.agent_sock()).await
    }

    /// Record how the guest reaches the lab's SMB server (volume mounts).
    pub async fn set_smb(&self, info: SmbInfo) {
        *self.smb.write().await = Some(info);
    }

    /// The spec as cinit receives it: the pre-merged document plus this
    /// run's volume transport — virtiofs tags when the daemons are up, else
    /// the SMB coordinates for the CIFS fallback.
    async fn spec_for_guest(&self) -> Result<ContainerSpec> {
        let mut spec = self.image_parts()?.spec.clone();
        if !spec.volumes.is_empty() {
            if self.virtiofs_active.load(Ordering::SeqCst) {
                for v in &mut spec.volumes {
                    v.tag = Some(volume_mount_tag(&v.share));
                }
            } else {
                spec.smb = Some(self.smb.read().await.clone().ok_or_else(|| {
                    anyhow!(
                        "{}: volumes declared but the lab SMB server is not up",
                        self.cfg.name
                    )
                })?);
            }
        }
        Ok(spec)
    }

    async fn send_spec(&self, ctl: &CtlHandle) -> Result<()> {
        let spec = self.spec_for_guest().await?;
        ctl.send(&CtlCommand::Spec {
            spec: Box::new(spec),
        })
        .await
    }

    fn build_paths(
        &self,
        asset: &crate::guest_asset::GuestAsset,
        parts: &ImageParts,
        volumes: Vec<(String, PathBuf)>,
    ) -> ContainerVmPaths {
        ContainerVmPaths {
            kernel: asset.kernel.clone(),
            initrd: asset.initrd.clone(),
            rootfs_image: parts.image.rootfs_image.clone(),
            scratch_disk: self.dirs.scratch_disk(),
            nics: self
                .macs
                .iter()
                .enumerate()
                .map(|(i, mac)| (*mac, self.dirs.nic_sock(i), self.nic_mtus.get(i).copied()))
                .collect(),
            ctl_sock: self.dirs.ctl_sock(),
            agent_sock: self.dirs.agent_sock(),
            serial_log: self.dirs.console_log(),
            volumes,
        }
    }

    /// Whether this container's volumes ride virtiofs on a host with `vfsd`
    /// (none when it has no volumes).
    fn volumes_on_virtiofs(&self, vfsd: Option<&crate::qemu::virtiofsd::Virtiofsd>) -> bool {
        use crate::labd::share_plan::{HostVirtiofsd, Transport, container_volume_transport};
        let any_readonly = self.volumes.iter().any(|(_, _, ro)| *ro);
        !self.volumes.is_empty()
            && container_volume_transport(HostVirtiofsd::of(vfsd), any_readonly)
                == Transport::Virtiofs
    }

    /// Why an online snapshot of this container cannot be taken or loaded
    /// right now — `None` when it can. A live micro-VM answers with the
    /// virtiofsd its run started; a stopped one, which an online restore
    /// boots first, with the virtiofsd it would start.
    async fn online_snapshot_refusal(&self) -> Option<String> {
        if self.power_state().await != PowerState::Stopped {
            return self.snapshot_refusal.lock().expect("refusal lock").clone();
        }
        let vfsd = self.hv.virtiofsd()?;
        if !self.volumes_on_virtiofs(Some(&vfsd)) {
            return None;
        }
        vfsd.snapshot_refusal(&self.cfg.name)
    }

    /// Spawn one virtiofsd per volume (listening before QEMU starts) and
    /// return the (tag, socket) list for the argv builder. With no
    /// virtiofsd on the host, or a read-only volume it cannot export, the
    /// volumes fall back to CIFS — empty list,
    /// `virtiofs_active` false — and the lab's smbd serves them as before.
    ///
    /// The choice itself is
    /// [`share_plan::container_volume_transport`](crate::labd::share_plan::container_volume_transport)
    /// over this machine's hypervisor, which is the rule and the host fact
    /// the share plan reads too — so what this attaches and what the plan
    /// says it attaches cannot disagree.
    async fn start_virtiofsds(&self) -> Result<Vec<(String, PathBuf)>> {
        let vfsd = self.hv.virtiofsd();
        let on_virtiofs = self.volumes_on_virtiofs(vfsd.as_ref());
        *self.snapshot_refusal.lock().expect("refusal lock") = match &vfsd {
            Some(v) if on_virtiofs => v.snapshot_refusal(&self.cfg.name),
            _ => None,
        };
        if self.volumes.is_empty() || !on_virtiofs {
            if !self.volumes.is_empty() {
                tracing::warn!(
                    "{}: {} — volumes fall back to CIFS",
                    self.cfg.name,
                    match &vfsd {
                        None => "no virtiofsd on this host".to_string(),
                        Some(v) => format!("{} cannot export a read-only volume", v.describe()),
                    }
                );
            }
            self.virtiofs_active.store(false, Ordering::SeqCst);
            return Ok(Vec::new());
        }
        let mut devices = Vec::new();
        for (i, (share, host, ro)) in self.volumes.iter().enumerate() {
            let sock = self.dirs.vfs_sock(i);
            let proc = self
                .hv
                .start_virtiofsd(
                    &format!("{}/{share}", self.cfg.name),
                    &sock,
                    host,
                    *ro,
                    &self.dirs.logs.join(format!("virtiofsd{i}.log")),
                )
                .await?;
            // Register each daemon so teardown can stop it if a later volume fails.
            self.virtiofsd.lock().await.push(proc);
            devices.push((volume_mount_tag(share), sock));
        }
        self.virtiofs_active.store(true, Ordering::SeqCst);
        Ok(devices)
    }

    /// Spawn the micro-VM paused, connect QMP, release the CPUs, then attach
    /// the ctl channel and guest agent. The caller has already wired the NIC
    /// listener sockets on the segment switches.
    ///
    /// `on_exit(reason, exit_code)` runs on every QEMU exit.
    /// `on_ready` fires at most once, when the container is started, the
    /// agent answers, and the healthcheck (if any) first passes. `on_health`
    /// fires on every healthcheck transition for the container's lifetime.
    ///
    /// [`Machine::start`](super::machine::Machine::start) wraps the
    /// callback-level [`boot_with`](Self::boot_with) this is with the CPUs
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
        on_exit: impl Fn(StopReason, Option<i32>) + Send + Sync + 'static,
        on_ready: impl Fn() + Send + Sync + 'static,
        on_health: impl Fn(bool) + Send + Sync + 'static,
    ) -> Result<()> {
        self.boot_with(on_exit, on_ready, on_health, Startup::Run)
            .await
    }

    /// [`boot`](Self::boot), with the CPUs released or left paused for an
    /// online restore to load into.
    async fn boot_with(
        self: &Arc<Self>,
        on_exit: impl Fn(StopReason, Option<i32>) + Send + Sync + 'static,
        on_ready: impl Fn() + Send + Sync + 'static,
        on_health: impl Fn(bool) + Send + Sync + 'static,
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
        *self.stop_requested.write().await = false;

        let cbs = Arc::new(Callbacks {
            on_exit: Box::new(on_exit),
            on_ready: Box::new(on_ready),
            on_health: Box::new(on_health),
            ready_fired: AtomicBool::new(false),
        });
        // In a task of its own, as a VM's boot is: a caller that is dropped
        // part-way would otherwise leave `Starting` set and a hypervisor
        // nothing owns. An abandoned start runs to its end and is stopped.
        let me = self.clone();
        super::machine::finish_start(move |abandoned| async move {
            me.clone().start_attempt(cbs, startup).await?;
            if abandoned.get() {
                tracing::info!("{}: its start was abandoned, stopping it", me.cfg.name);
                me.stop_ladder(true).await?;
                bail!("{}: its start was abandoned", me.cfg.name);
            }
            Ok(())
        })
        .await
    }

    /// One run of the start sequence. The state must already be `Starting`;
    /// on failure the state reverts to `Stopped` and handles are torn down.
    ///
    /// A quiescent start leaves the CPUs paused and cinit unspoken to: no
    /// boot to wait for and no spec, so the image's entrypoint does not run
    /// against the host volumes before the load (snapshots-2 N17). The load
    /// puts the snapshot's cinit in its place, and the restore's `Resync`
    /// makes that one report its state.
    async fn start_attempt(self: Arc<Self>, cbs: Arc<Callbacks>, startup: Startup) -> Result<()> {
        *self.last_exit.write().await = None;
        *self.healthy.write().await = None;
        let lease = crate::wsl::hold::Lease::take().await;
        *self.wsl.lock_recover() = lease;

        // Snapshot the image parts for the whole start sequence; errors out
        // while the deferred pull is still pending.
        let parts = match self.image_parts() {
            Ok(p) => p,
            Err(e) => {
                *self.state.write().await = PowerState::Stopped;
                self.wsl.lock_recover().take();
                return Err(e);
            }
        };
        let run = async {
            anyhow::ensure!(
                (self.host_facts)().kvm,
                "{}: KVM is required for containers",
                self.cfg.name
            );
            std::fs::create_dir_all(&self.dirs.local)?;
            std::fs::create_dir_all(&self.dirs.run)?;
            std::fs::create_dir_all(&self.dirs.logs)?;
            // Host dirs behind the SMB volume exports must exist before the
            // guest tries to mount them.
            for (_, host, _) in &self.volumes {
                std::fs::create_dir_all(host)
                    .with_context(|| format!("creating volume dir {}", host.display()))?;
            }
            // Debug copy only (no credential); the guest gets the spec over
            // the ctl channel.
            write_json_atomic(&self.dirs.container_json(), &parts.spec)?;

            self.check_scratch_image()?;
            self.dirs
                .prepare_scratch(&parts.image.manifest_digest, async |path, size| {
                    crate::template::qimg::create_blank(path, size).await?;
                    Ok(())
                })
                .await?;

            // virtiofsd daemons must be listening before QEMU spawns (its
            // vhost-user chardevs connect at startup).
            let vfs_devices = self.start_virtiofsds().await?;

            let asset = self.hv.guest_asset(&self.resolved.arch)?;
            let machine = super::hypervisor::Launch::Container {
                lab: self.lab.clone(),
                resolved: Box::new(self.resolved.clone()),
                paths: Box::new(self.build_paths(&asset, &parts, vfs_devices)),
            };
            // The machine answers control shortly after spawn (-S leaves
            // CPUs paused); the hypervisor returns once it does.
            let hv_log = self.dirs.hypervisor_log(self.hypervisor);
            let log_from = crate::qemu::process::log_offset(&hv_log);
            let super::hypervisor::Running { proc, control } = self
                .hv
                .start_emulator(super::hypervisor::LaunchSpec {
                    ksm: self.cfg.ksm,
                    label: format!("{}:{}", hypervisor_label(self.hypervisor), self.cfg.name),
                    machine,
                    // A micro-VM has no GPU, but its emulator still starts
                    // with the Vulkan loader variables cleared.
                    env: qemu::hostgpu::emulator_env(false, None, None, None),
                    log: hv_log.clone(),
                    control_sock: self.dirs.control_sock(self.hypervisor),
                    fds: Vec::new(),
                    channels: super::hypervisor::GuestChannels {
                        agent: self.dirs.agent_sock(),
                        ctl: Some(self.dirs.ctl_sock()),
                    },
                })
                .await?;
            *self.qemu.lock().await = Some(proc.clone());
            if startup == Startup::Run {
                control.resume().await?;
            }
            *self.control.lock().await = Some(control);

            // QEMU creates the ctl socket at startup; retry briefly in
            // case we won the race.
            let ctl = connect_ctl_retry(
                hypervisor_name(self.hypervisor),
                &self.dirs.ctl_sock(),
                &proc,
                &hv_log,
                log_from,
            )
            .await?;
            *self.ctl.lock().await = Some(ctl.clone());
            if startup == Startup::Quiescent {
                let events = ctl.subscribe();
                return Ok((proc, ctl, events));
            }
            // cinit blocks its boot on the spec. Check its protocol before
            // sending one. The ctl watcher re-answers later announcements.
            ctl.wait_boot(super::machine::DEFAULT_READY_TIMEOUT).await?;
            // Subscribe before the spec lets cinit start the workload and
            // report its first health verdict.
            let events = ctl.subscribe();
            self.send_spec(&ctl).await?;

            Ok::<_, anyhow::Error>((proc, ctl, events))
        };

        let (proc, ctl, events) = match run.await {
            Ok(v) => v,
            Err(e) => {
                self.teardown().await;
                *self.state.write().await = PowerState::Stopped;
                self.wsl.lock_recover().take();
                return Err(e);
            }
        };

        *self.state.write().await = PowerState::Running;

        let watcher = self.spawn_ctl_watcher(&ctl, events, &cbs);
        let [readiness, agent_poller] = self.spawn_readiness(&cbs);
        self.spawn_exit_monitor(proc, ctl, cbs, [watcher, readiness, agent_poller]);
        Ok(())
    }

    /// Track ctl events for the run: `started`/`idle`, health transitions
    /// (with the `on_health` callback).
    fn spawn_ctl_watcher(
        self: &Arc<Self>,
        ctl: &CtlHandle,
        mut rx: tokio::sync::broadcast::Receiver<CtlEvent>,
        cbs: &Arc<Callbacks>,
    ) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        let cbs = cbs.clone();
        let ctl = ctl.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    // cinit announces boot every second until the spec lands
                    // (a send can race the guest opening its port, and a
                    // snapshot-restore resync replays `boot` too) — answer
                    // every announcement; cinit ignores duplicates.
                    Ok(CtlEvent::Boot { .. }) => {
                        if let Err(e) = me.send_spec(&ctl).await {
                            tracing::warn!("{}: spec send failed: {e:#}", me.cfg.name);
                        }
                    }
                    Ok(CtlEvent::Started { .. } | CtlEvent::Idle) => {
                        *me.started.write().await = true
                    }
                    Ok(CtlEvent::Health { healthy }) => {
                        let prev = me.healthy.write().await.replace(healthy);
                        if prev != Some(healthy) {
                            (cbs.on_health)(healthy);
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return, // channel gone: QEMU exited
                }
            }
        })
    }

    /// Readiness (PRD §7.4 shape): ctl `started`/`idle`, then the applicable
    /// healthcheck or guest-agent gate —
    /// ready when the container process runs and (no healthcheck || first
    /// healthy report). Deliberately NOT gated on the bundled agent: the
    /// entrypoint runs regardless (docker semantics), and an agent hiccup
    /// must not wedge readiness. The agent is polled separately below; it
    /// only gates `exec`/`cp`.
    fn spawn_readiness(self: &Arc<Self>, cbs: &Arc<Callbacks>) -> [tokio::task::JoinHandle<()>; 2] {
        let me = self.clone();
        let cbs = cbs.clone();
        let readiness = tokio::spawn(async move {
            // Phase 1: the container process is running.
            loop {
                if me.power_state().await != PowerState::Running {
                    return;
                }
                if *me.started.read().await {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            // Idle mode has no workload to prove liveness. Its control plane
            // is the useful service, so readiness waits for the vmlab-agent
            // instead.
            if me.cfg.mode == model::ContainerMode::Idle {
                loop {
                    if me.power_state().await != PowerState::Running {
                        return;
                    }
                    if *me.agent_up.read().await {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            // Phase 2: the healthcheck gate.
            if super::machine::Machine::has_healthcheck(me.as_ref()) {
                loop {
                    if me.power_state().await != PowerState::Running {
                        return;
                    }
                    if *me.healthy.read().await == Some(true) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            *me.ready.write().await = true;
            if !cbs.ready_fired.swap(true, Ordering::SeqCst) {
                (cbs.on_ready)();
            }
        });

        // Agent poller (mirrors the VM poller): tracks `agent_up` for
        // exec/cp availability without holding readiness hostage.
        let me = self.clone();
        let agent_poller = tokio::spawn(async move {
            loop {
                if me.power_state().await != PowerState::Running {
                    return;
                }
                if me.agent_probe().await {
                    *me.agent_up.write().await = true;
                    return;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        [readiness, agent_poller]
    }

    /// Classify why the micro-VM ended and report it after teardown completes.
    fn spawn_exit_monitor(
        self: &Arc<Self>,
        proc: Arc<dyn Process>,
        ctl: CtlHandle,
        cbs: Arc<Callbacks>,
        run_tasks: [tokio::task::JoinHandle<()>; 3],
    ) {
        let me = self.clone();
        tokio::spawn(async move {
            let _ = proc
                .wait_exit(Duration::from_secs(60 * 60 * 24 * 365))
                .await;
            let requested = *me.stop_requested.read().await;
            // Process exit can beat the final ctl read. Wait for this run's
            // reader to see `exited` or EOF, independent of broadcast lag.
            // Bound a stuck socket within the stop ladder's 10s settle time.
            let exit_code = ctl.wait_exited(Duration::from_secs(5)).await.ok();
            *me.last_exit.write().await = exit_code;
            let reason = if requested {
                StopReason::Requested
            } else if exit_code == Some(0) {
                StopReason::GuestInitiated
            } else {
                StopReason::Crashed
            };
            me.teardown().await;
            // Stop run-scoped writers before clearing their flags and allowing a restart.
            for task in &run_tasks {
                task.abort();
            }
            for task in run_tasks {
                let _ = task.await;
            }
            *me.agent_up.write().await = false;
            *me.started.write().await = false;
            *me.ready.write().await = false;
            *me.healthy.write().await = None;
            *me.state.write().await = PowerState::Stopped;
            me.wsl.lock_recover().take();
            (cbs.on_exit)(reason, exit_code);
        });
    }

    async fn teardown(&self) {
        *self.ctl.lock().await = None;
        *self.control.lock().await = None;
        self.agent.drop().await;
        if let Some(proc) = self.qemu.lock().await.take()
            && proc.is_running()
        {
            proc.kill().await;
        }
        // virtiofsd usually exits on its own once QEMU disconnects; kill
        // covers daemons that never got a connection (failed start).
        for proc in self.virtiofsd.lock().await.drain(..) {
            if proc.is_running() {
                proc.kill().await;
            }
        }
        *self.snapshot_refusal.lock().expect("refusal lock") = None;
    }

    /// Graceful stop ladder (PRD §7.2 shape): ctl `stop` (in-guest signal +
    /// grace) → guest-agent shutdown → hard kill, each with a timeout.
    /// Setting `stop_requested` first tells the exit monitor that shutdown was
    /// operator-requested.
    async fn stop_ladder(&self, force: bool) -> Result<()> {
        *self.stop_requested.write().await = true;
        let proc = { self.qemu.lock().await.clone() };
        let Some(proc) = proc else {
            return Ok(()); // already stopped
        };
        *self.state.write().await = PowerState::Stopping;

        if force {
            proc.kill().await;
            let _ = proc.wait_exit(Duration::from_secs(10)).await;
            return self.settle_stopped(Duration::from_secs(10)).await;
        }

        // Rung 1: the ctl channel — cinit signals the container and powers
        // off once it exits (SIGKILL after the grace). A running container
        // always has its image bound; the fallback grace is cinit's default.
        let grace = self
            .image_parts()
            .map(|p| p.spec.stop_grace_secs)
            .unwrap_or(10);
        if let Ok(ctl) = self.ctl().await
            && ctl
                .send(&CtlCommand::Stop { grace_secs: grace })
                .await
                .is_ok()
            && proc
                .wait_exit(Duration::from_secs(grace + 15))
                .await
                .is_ok()
        {
            return self.settle_stopped(Duration::from_secs(10)).await;
        }

        // Rung 2: guest-agent shutdown. The state is already Stopping so
        // `agent()`'s Running gate can't be used: take the cached handle, or
        // make one quick connect attempt. The agent's initramfs fallback is
        // the raw reboot(2) syscall — exactly what a micro-VM needs.
        {
            let agent = self.agent.cached().await;
            let agent = match agent {
                Some(a) => Some(a),
                None => super::vm_agent::AgentHandle::connect(
                    &self.dirs.agent_sock(),
                    Duration::from_secs(2),
                )
                .await
                .ok(),
            };
            if let Some(agent) = agent
                && agent
                    .shutdown_guest(
                        super::vm_agent::ShutdownMode::Powerdown,
                        Duration::from_secs(5),
                    )
                    .await
                    .is_ok()
                && proc.wait_exit(Duration::from_secs(15)).await.is_ok()
            {
                return self.settle_stopped(Duration::from_secs(10)).await;
            }
        }

        // Rung 3: ask the emulator itself to go, then the hard kill.
        tracing::warn!("{}: graceful stop timed out, killing", self.cfg.name);
        if let Some(control) = self.control.lock().await.clone() {
            let _ = control.quit().await;
        }
        proc.kill().await;
        let _ = proc.wait_exit(Duration::from_secs(10)).await;
        self.settle_stopped(Duration::from_secs(10)).await
    }

    /// Wait for the exit monitor to settle the power state — the interface's
    /// one implementation, reached explicitly because the inherent method that
    /// used to shadow it is gone.
    async fn settle_stopped(&self, timeout: Duration) -> Result<()> {
        super::machine::Machine::wait_state(self, PowerState::Stopped, timeout).await
    }

    // ---- snapshots (PRD §7.3, §18) ------------------------------------------

    /// Take a snapshot of the scratch disk — the container's only writable
    /// state (the rootfs squashfs is immutable, volume contents are host
    /// state outside snapshot scope, §7.5 semantics). Online captures RAM +
    /// device state into the same qcow2, exactly like a VM; returns whether
    /// the capture was online.
    async fn take_snapshot(
        &self,
        name: &str,
    ) -> Result<bool, super::machine::SnapshotCaptureError> {
        use super::machine::SnapshotCaptureError::Attempted;

        super::vm::validate_snapshot_name(name)?;
        let guard = super::machine::snapshot_guard(&self.snapshot_gate, &self.cfg.name)?;
        match self.power_state().await {
            PowerState::Running => {
                drop(guard);
                if let Some(why) = self.online_snapshot_refusal().await {
                    return Err(anyhow!("{why}").into());
                }
                let snapshots = self.capability(|c| c.snapshots()).await?;
                snapshots
                    .save(name, "scratch", &["scratch"])
                    .await
                    .map_err(super::machine::SnapshotCaptureError::of_save)?;
                Ok(true)
            }
            PowerState::Stopped => {
                let scratch = self.dirs.scratch_disk();
                if !scratch.exists() {
                    return Err(anyhow!(
                        "{}: no scratch disk yet — the container has never started",
                        self.cfg.name
                    )
                    .into());
                }
                let name = name.to_owned();
                super::machine::finish_offline_snapshot(guard, async move {
                    crate::template::qimg::snapshot_create(&scratch, &name).await?;
                    Ok(())
                })
                .await
                .map_err(Attempted)?;
                Ok(false)
            }
            other => {
                Err(anyhow!("{} is {:?} — wait for it to settle", self.cfg.name, other).into())
            }
        }
    }

    /// [`Machine::start`](super::machine::Machine::start), and the start an
    /// online restore of a stopped container makes with `startup` quiescent:
    /// the same NIC wiring and lifecycle events, the CPUs left paused.
    async fn launch(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        output: Option<&crate::scripting::OutputSink>,
        startup: Startup,
    ) -> Result<()> {
        if self.power_state().await != PowerState::Stopped {
            return Ok(());
        }
        // Safety net (see the VM's start): no-op unless the image is pending.
        lab.ensure_pulled(&self.cfg.name).await?;
        if self.selection_source == Some(SelectionSource::QemuMigration) {
            super::machine::Machine::check_host_config(&*self)?;
            lab.record_hypervisor(&self.cfg.name, self.hypervisor, true, output)
                .await?;
        }
        // Volumes mount from the lab's SMB server; make sure it is serving
        // (idempotent — a no-op when `up` already started it).
        if !self.volumes.is_empty() {
            lab.ensure_shares().await;
        }
        let events = lab.events().clone();
        events.emit(
            "container.starting",
            serde_json::json!({"container": self.cfg.name}),
        );
        self.agent.set_handshake_hook(super::boot_clock::lab_hook(
            &self.cfg.name,
            self.cfg.clock,
            events.clone(),
        ));

        std::fs::create_dir_all(&self.dirs.run)?;
        // The micro-VM connects to the sockets itself, so the attachments are
        // the lab's to hold, not this machine's.
        lab.attach_nics(&*self).await?;

        let events_exit = events.clone();
        let events_health = events.clone();
        let n_exit = self.cfg.name.clone();
        let n_ready = self.cfg.name.clone();
        let n_health = self.cfg.name.clone();
        let n_fwd = self.cfg.name.clone();
        let ready_lab = Arc::clone(&lab);
        self.boot_with(
            move |reason, exit_code| {
                let payload = serde_json::json!({
                    "container": n_exit,
                    "reason": reason,
                    "exit_code": exit_code,
                });
                if reason == StopReason::Crashed {
                    events_exit.emit("container.crashed", payload.clone());
                }
                events_exit.emit("container.stopped", payload);
            },
            move || {
                events.emit("container.ready", serde_json::json!({"container": n_ready}));
                // Forwards target the container's lease; install them once it
                // is ready.
                let lab = Arc::clone(&ready_lab);
                let n = n_fwd.clone();
                tokio::spawn(async move { lab.machine_ready(&n).await });
            },
            move |healthy| {
                if !healthy {
                    events_health.emit(
                        "container.unhealthy",
                        serde_json::json!({"container": n_health}),
                    );
                }
            },
            startup,
        )
        .await
    }

    /// Ensure a micro-VM to load an online snapshot into. A stopped one is
    /// started through the normal start, which wires the NIC listeners and
    /// the event callbacks, but quiescent: its CPUs stay paused and cinit
    /// gets no spec, so the image's entrypoint never runs against the host
    /// volumes, which the load does not roll back (snapshots N4,
    /// snapshots-2 N17). Whether it started one.
    async fn start_for_load(
        self: Arc<Self>,
        lab: &Arc<dyn super::machine::LabServices>,
    ) -> Result<bool> {
        if self.power_state().await != PowerState::Stopped {
            return Ok(false);
        }
        self.launch(Arc::clone(lab), None, Startup::Quiescent)
            .await?;
        Ok(true)
    }

    /// Load an online snapshot into the (already running) micro-VM and
    /// resume it exactly where it was, then ask cinit to replay lifecycle
    /// events — the resumed guest never re-emits `net_up`/`started`/`health`
    /// on its own, and host-side caches need them after a fresh boot.
    ///
    /// `hold` stops after the load with the guest paused, for a lab-wide
    /// restore that lets every machine run only once the last one is
    /// loaded; [`Self::resume_after_load`] is the rest.
    ///
    /// `fresh` says [`Self::start_for_load`] started the micro-VM paused for
    /// this load: a failed load then stops it rather than let it boot.
    async fn restore_online(&self, name: &str, hold: bool, fresh: bool) -> Result<()> {
        let loaded = self.load_online(name, hold, fresh).await;
        if fresh && let Err(error) = loaded {
            let stopped = self.stop_ladder(true).await;
            return Err(error.context(format!(
                "{}: started paused for the load and stopped again: {stopped:?}",
                self.cfg.name
            )));
        }
        loaded
    }

    /// The load of [`Self::restore_online`].
    async fn load_online(&self, name: &str, hold: bool, fresh: bool) -> Result<()> {
        let snapshots = self.capability(|c| c.snapshots()).await?;
        let control = self.running_control().await?;
        control.pause().await?;
        if let Err(error) = snapshots.load(name, "scratch", &["scratch"]).await {
            if fresh {
                return Err(error);
            }
            let resume = control.resume().await;
            return Err(error.context(format!("snapshot load failed, resume: {resume:?}")));
        }
        // A snapshot taken before the first probe has no verdict to replay.
        // Clear the old one before the resumed guest can report a new one.
        *self.healthy.write().await = None;
        if hold {
            return Ok(());
        }
        self.resume_after_load().await
    }

    /// Let a guest whose snapshot is loaded run, and bring the host side
    /// back to it.
    async fn resume_after_load(&self) -> Result<()> {
        let control = self.running_control().await?;
        // Drop the agent connection BEFORE resuming: the rewound guest
        // replays virtio-serial response bytes the host already consumed.
        // With no client attached, QEMU discards the replayed bytes; the
        // reconnect below re-handshakes with a fresh token, and the frame
        // magic resyncs any mid-frame garbage (guest/agent-proto). Shutdown,
        // not drop: live sessions hold handle clones, and a lingering
        // connection blocks QEMU's one-client chardev slot.
        self.agent.drop().await;
        control.resume().await?;
        self.reconnect_agent_after_load().await;
        // The guest is running. A failed replay request must not trigger
        // the failed-load cleanup in restore_online.
        let resync = match self.ctl().await {
            Ok(ctl) => ctl.send(&CtlCommand::Resync).await,
            Err(error) => Err(error),
        };
        if let Err(error) = resync {
            tracing::warn!(
                "{}: snapshot restored, but could not request cinit resync: {error:#}",
                self.cfg.name
            );
        }
        Ok(())
    }

    /// Re-establish the vmlab-agent connection after an online restore
    /// (see [`Self::restore_online`] for why it was dropped), giving the
    /// resumed guest a moment to flush its replayed output into the void
    /// first, then probing (bounded) so restore hands back a container
    /// whose exec/cp surface demonstrably works.
    async fn reconnect_agent_after_load(&self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if self.agent_probe().await {
                return;
            }
            if tokio::time::Instant::now() > deadline {
                tracing::warn!("{}: agent not answering after restore", self.cfg.name);
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Apply an offline snapshot: power off if needed, revert the scratch
    /// disk, stay off (PRD §7.3 restore semantics). The stop sets
    /// `stop_requested`, so the exit is classified as requested.
    ///
    /// A restore that cannot be done leaves a running container running, so
    /// the scratch disk is asked for the snapshot before the stop, as a VM's
    /// disks are.
    async fn restore_offline(&self, name: &str) -> Result<()> {
        let guard = super::machine::snapshot_guard(&self.snapshot_gate, &self.cfg.name)?;
        let scratch = self.dirs.scratch_disk();
        if !scratch.exists() {
            bail!(
                "{}: no scratch disk to restore {name:?} on — the container has never started",
                self.cfg.name
            );
        }
        let info = crate::template::qimg::image_info(&scratch)
            .await
            .with_context(|| format!("checking {} for snapshot {name:?}", scratch.display()))?;
        if !info.snapshots.iter().any(|snapshot| snapshot.name == name) {
            bail!("{}: snapshot {name:?} is missing", scratch.display());
        }
        if self.power_state().await != PowerState::Stopped {
            self.stop_ladder(false).await?;
            self.settle_stopped(Duration::from_secs(60)).await?;
        }
        let name = name.to_owned();
        super::machine::finish_offline_snapshot(guard, async move {
            crate::template::qimg::snapshot_apply(&scratch, &name).await?;
            Ok(())
        })
        .await
    }

    async fn drop_snapshot(&self, name: &str) -> Result<()> {
        let guard = super::machine::snapshot_guard(&self.snapshot_gate, &self.cfg.name)?;
        match self.power_state().await {
            PowerState::Running => {
                drop(guard);
                let snapshots = self.capability(|c| c.snapshots()).await?;
                snapshots.delete(name, &["scratch"]).await?;
            }
            PowerState::Stopped => {
                let scratch = self.dirs.scratch_disk();
                let name = name.to_owned();
                super::machine::finish_offline_snapshot(guard, async move {
                    if scratch.try_exists()?
                        && crate::template::qimg::image_info(&scratch)
                            .await?
                            .snapshots
                            .iter()
                            .any(|snapshot| snapshot.name == name)
                    {
                        crate::template::qimg::snapshot_delete(&scratch, &name).await?;
                    }
                    Ok(())
                })
                .await?;
            }
            other => bail!("{} is {:?} — wait for it to settle", self.cfg.name, other),
        }
        Ok(())
    }

    /// The last `lines` lines of the container's console log (kernel
    /// messages + the container's stdout/stderr).
    fn tail_console(&self, lines: usize) -> Result<String> {
        super::vm::tail_file(&self.dirs.console_log(), lines)
    }
}

#[async_trait::async_trait]
impl super::machine::Machine for ContainerInstance {
    /// [`Self::stop_ladder`]'s waits: the ctl rung's grace and margin, the
    /// agent's connect, answer and exit, then the kill's exit and settle.
    async fn stop_wait(&self) -> Duration {
        if self.qemu.lock().await.is_none() {
            return Duration::ZERO;
        }
        let grace = self
            .image_parts()
            .map(|p| p.spec.stop_grace_secs)
            .unwrap_or(10);
        Duration::from_secs(grace + 15 + 2 + 5 + 15 + 10 + 10)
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
        self.hv.virtiofsd()
    }

    fn as_machine(&self) -> &dyn super::machine::Machine {
        self
    }

    fn name(&self) -> &str {
        &self.cfg.name
    }

    fn kind(&self) -> super::machine::MachineKind {
        super::machine::MachineKind::Container
    }

    fn arch(&self) -> String {
        self.resolved.arch.clone()
    }

    /// A container micro-VM always runs vmlab's own Alpine guest.
    fn guest_os(&self) -> super::guest_os::GuestOs {
        super::guest_os::GuestOs::Linux
    }

    /// A container has no template layer, so its own block is the only place
    /// a profile can come from (§18).
    fn profile(&self) -> Option<String> {
        self.cfg.profile.clone()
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
        self.cfg.logins.clone()
    }

    fn term_session_sock(&self, id: u32) -> PathBuf {
        self.dirs.term_session_sock(id)
    }

    fn nic_sock(&self, i: usize) -> PathBuf {
        self.dirs.nic_sock(i)
    }

    fn net_framing(&self) -> crate::net::framing::FramingMode {
        if self.hypervisor == HypervisorKind::Vmlab {
            crate::net::framing::FramingMode::Vnet {
                queue_pairs: crate::net::framing::queue_pairs(self.resolved.cpus),
            }
        } else {
            crate::net::framing::FramingMode::Raw
        }
    }

    fn event_subject(&self) -> &'static str {
        "container"
    }

    fn local_dir(&self) -> &Path {
        &self.dirs.local
    }

    fn run_dir(&self) -> &Path {
        &self.dirs.run
    }

    fn disk_paths(&self) -> Vec<PathBuf> {
        vec![self.dirs.scratch_disk()]
    }

    fn check_host_config(&self) -> Result<()> {
        if self.selection_source == Some(SelectionSource::QemuMigration) {
            let why = crate::config::hypervisor::vmlab_refusals(
                model::MachineCfg::Container(&self.cfg),
                &(self.host_facts)(),
                None,
            );
            if !why.is_empty() {
                bail!("{}", why.join("\n"));
            }
        }
        Ok(())
    }

    /// A micro-VM needs vmlab-hv, and `qemu-img` when it is the image tool
    /// (`VMLAB_IMAGE_TOOL`): the image tool makes the scratch disk and takes
    /// the offline snapshots.
    fn required_binaries(&self) -> Vec<String> {
        super::machine::boot_binaries(self.hv.emulator_binary(&self.resolved.arch), false)
    }

    fn hypervisor(&self) -> HypervisorKind {
        self.hypervisor
    }

    fn hypervisor_fallback(&self) -> Option<String> {
        self.hypervisor_fallback.clone()
    }

    fn description_digest(&self) -> Option<String> {
        let hv = HypervisorKind::Vmlab;
        (self.hypervisor() == hv)
            .then(|| super::hypervisor::vmlab_hv::launched_digest(&self.dirs.control_sock(hv)))?
    }

    async fn state(&self) -> PowerState {
        self.power_state().await
    }

    async fn reset_watch(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        self.running_control().await.ok()?.reset_watch()
    }

    async fn is_ready(&self) -> bool {
        self.ready_flag().await
    }

    async fn stop(&self, force: bool) -> Result<()> {
        self.stop_ladder(force).await
    }

    async fn poweroff(&self) -> Result<()> {
        // Taken out first: the exit monitor clears this slot, so the lock
        // must not be held through the settle.
        let control = self.control.lock().await.clone();
        super::machine::quit_and_settle(self, control).await
    }

    /// Wire this container's NICs into the lab fabric — stream sockets only,
    /// since the micro-VM argv carries no pre-opened descriptors — then boot
    /// the micro-VM with event-emitting callbacks.
    async fn start(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        output: Option<&crate::scripting::OutputSink>,
    ) -> Result<()> {
        self.launch(lab, output, Startup::Run).await
    }

    /// The refusals [`restore`](Self::restore) makes that need nothing to
    /// have moved, as for a VM: the online refusal, an offline snapshot
    /// operation in progress, and a scratch disk that lacks the snapshot.
    /// A running micro-VM's online snapshot is in the hypervisor's hands.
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
        super::vm::check_disks_hold_snapshot(&[self.dirs.scratch_disk()], snap).await
    }

    /// Full VM semantics (PRD §18): an online record boots the micro-VM if
    /// needed, loads the snapshot and resumes exactly where it was; an offline
    /// record reverts the scratch disk and leaves the container stopped.
    /// Volume contents are host state and never roll back.
    async fn restore(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        snap: &str,
        online: bool,
    ) -> Result<()> {
        // The image must be bound before anything else: a daemon restarted
        // after a cache wipe re-pends the pull.
        lab.ensure_pulled(&self.cfg.name).await?;
        // Refused before anything moves: a load the virtiofs devices cannot
        // take fails after the scratch disk has been rewound.
        if online && let Some(why) = self.online_snapshot_refusal().await {
            bail!("{why}");
        }
        if online {
            let fresh = Arc::clone(&self).start_for_load(&lab).await?;
            self.restore_online(snap, false, fresh).await?;
            // Re-point forwards / re-prime the NAT MAC at the restored lease.
            lab.machine_ready(&self.cfg.name).await;
            Ok(())
        } else {
            self.restore_offline(snap).await
        }
    }

    /// The online restore of [`restore`](Self::restore), with the guest left
    /// paused after its load (snapshots-2 N15).
    async fn restore_paused(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
        snap: &str,
    ) -> Result<bool> {
        lab.ensure_pulled(&self.cfg.name).await?;
        if let Some(why) = self.online_snapshot_refusal().await {
            bail!("{why}");
        }
        let fresh = Arc::clone(&self).start_for_load(&lab).await?;
        self.restore_online(snap, true, fresh).await?;
        Ok(true)
    }

    async fn resume_restored(
        self: Arc<Self>,
        lab: Arc<dyn super::machine::LabServices>,
    ) -> Result<()> {
        self.resume_after_load().await?;
        lab.machine_ready(&self.cfg.name).await;
        Ok(())
    }

    async fn agent(&self) -> Result<super::vm_agent::AgentHandle> {
        self.agent_handle().await
    }

    async fn emulator_pid(&self) -> Option<u32> {
        self.qemu.lock().await.as_ref().and_then(|p| p.pid())
    }

    async fn agent_answering(&self) -> bool {
        self.agent_probe().await
    }

    async fn is_agent_up(&self) -> bool {
        self.agent_up_flag().await
    }

    async fn clear_agent_failure(&self) {
        self.agent.clear_failure().await;
    }

    /// A container micro-VM's agent is in the initramfs guest asset this host
    /// installed, not in the image the container declares — so it tracks the
    /// host's vmlab and cannot go stale (§19.4).
    fn agent_origin(&self) -> super::machine::AgentOrigin {
        super::machine::AgentOrigin::HostAsset
    }

    async fn snapshot(&self, name: &str) -> Result<bool, super::machine::SnapshotCaptureError> {
        self.take_snapshot(name).await
    }

    async fn delete_snapshot(&self, name: &str) -> Result<()> {
        self.drop_snapshot(name).await
    }

    fn snapshot_pin(&self) -> Option<String> {
        self.image_digest()
    }

    /// A writable layer made over another image than the one pinned now (§18).
    fn check_disks(&self) -> Result<()> {
        self.check_scratch_image()
    }

    fn console_log(&self, lines: usize) -> Option<Result<String>> {
        Some(self.tail_console(lines))
    }

    fn console_log_file(&self) -> Option<PathBuf> {
        Some(self.dirs.console_log())
    }

    async fn health(&self) -> Option<bool> {
        self.health_verdict().await
    }

    fn has_healthcheck(&self) -> bool {
        self.image_parts().map_or(
            self.cfg.mode != model::ContainerMode::Idle && self.cfg.healthcheck.is_some(),
            |parts| parts.spec.healthcheck.is_some(),
        )
    }

    /// cinit mounts the CIFS volumes itself after net-up, from the spec sent
    /// over the ctl channel — so the credentials go into the spec rather than
    /// being driven from the host.
    async fn smb_ready(&self, gateway: std::net::Ipv4Addr, username: &str, password: &str) {
        self.set_smb(SmbInfo {
            gateway: gateway.to_string(),
            username: username.to_string(),
            password: password.to_string(),
        })
        .await;
    }

    /// The scratch qcow2 that held the snapshot data is gone with the local
    /// dir, and the image pin is re-resolved fresh on the next `up`.
    async fn forget_artefacts(&self, state: &mut super::state::MachineState) {
        state.image_digest = None;
        state.image_ref = None;
        state.snapshots.clear();
    }

    /// Per-NIC IPv4 addresses. Prefer the agent's MAC-addressed interface
    /// list; cinit's net-up report remains a first-NIC fallback during early
    /// boot, before the agent is answering.
    async fn guest_ips(&self) -> Result<Vec<Option<String>>> {
        let mut ips = match self.agent_handle().await {
            Ok(agent) => match agent.net_interfaces(Duration::from_secs(5)).await {
                Ok(ifaces) => {
                    let macs: Vec<String> = self.macs.iter().map(ToString::to_string).collect();
                    super::vm_agent::ipv4_by_mac(&ifaces, &macs)
                }
                Err(_) => vec![None; self.macs.len()],
            },
            Err(_) => vec![None; self.macs.len()],
        };
        if ips.first().is_some_and(Option::is_none)
            && let Some(ctl) = self.ctl.lock().await.clone()
            && let Some(ip) = ctl.ip().await
        {
            ips[0] = Some(ip);
        }
        if ips.iter().any(Option::is_some) {
            Ok(ips)
        } else {
            bail!("{}: no IPv4 address reported by agent", self.cfg.name)
        }
    }

    async fn status_detail(&self) -> super::machine::MachineDetail {
        super::machine::MachineDetail::Container(crate::status::ContainerStatus {
            image: self.cfg.image.reference.clone(),
            digest: self.image_digest(),
            health: self.health_verdict().await,
            exit_code: self.last_exit().await,
        })
    }
}

/// Write a JSON document atomically (temp file + rename) so cinit can never
/// read a torn `container.json`.
fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(value)?;
    std::fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .with_context(|| format!("renaming into place: {}", path.display()))?;
    Ok(())
}

/// How a hypervisor's process is labelled (`qemu:web`, `vmlab-hv:web`).
fn hypervisor_label(hypervisor: HypervisorKind) -> &'static str {
    match hypervisor {
        HypervisorKind::Qemu => "qemu",
        HypervisorKind::Vmlab => "vmlab-hv",
    }
}

/// How a startup failure names the hypervisor that failed.
fn hypervisor_name(hypervisor: HypervisorKind) -> &'static str {
    match hypervisor {
        HypervisorKind::Qemu => "QEMU",
        HypervisorKind::Vmlab => "vmlab-hv",
    }
}

async fn connect_ctl_retry(
    hypervisor: &str,
    sock: &Path,
    proc: &Arc<dyn Process>,
    log: &Path,
    log_from: u64,
) -> Result<CtlHandle> {
    for _ in 0..100 {
        if !proc.is_running() {
            return Err(crate::qemu::process::exited_during_startup(
                hypervisor,
                &proc.exit_status().unwrap_or_default(),
                log,
                log_from,
            ));
        }
        match CtlHandle::connect(sock).await {
            Ok(c) => return Ok(c),
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    bail!("ctl socket {} never came up", sock.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::model::{EnvVar, Healthcheck, ImageRef, Volume};
    use crate::oci::image::model::RuntimeDefaults;

    #[test]
    fn a_booting_container_is_told_it_is_booting() {
        let booting = no_agent_hint(false);
        assert!(booting.starts_with("the container's vmlab-agent has not answered yet"));
        assert!(booting.contains("still booting"), "{booting}");
        assert!(no_agent_hint(true).contains("answered earlier"));
    }

    fn container(name: &str) -> model::Container {
        model::Container {
            name: name.into(),
            span: (0, 0),
            image: ImageRef {
                reference: "nginx".into(),
            },
            image_span: (0, 0),
            mode: model::ContainerMode::Workload,
            clock: Default::default(),
            entrypoint: None,
            command: None,
            workdir: None,
            user: None,
            profile: Some("container".into()),
            cpus: None,
            memory: None,
            ksm: false,
            hypervisor: None,
            depends_on: vec![],
            depends_on_provision: vec![],
            nics: vec![],
            env: vec![],
            volumes: vec![],
            ports: vec![],
            healthcheck: None,
            logins: vec![],
            provisions: vec![],
            playbooks: vec![],
            dev: None,
        }
    }

    fn image(defaults: RuntimeDefaults) -> ImageConfig {
        ImageConfig {
            architecture: "amd64".into(),
            os: "linux".into(),
            config: defaults,
            rootfs: Default::default(),
        }
    }

    fn env_var(name: &str, value: &str) -> EnvVar {
        EnvVar {
            name: name.into(),
            value: value.into(),
            span: (0, 0),
        }
    }

    // ---- the Machine interface ---------------------------------------------

    fn instance(name: &str) -> Arc<ContainerInstance> {
        instance_in(Path::new("/tmp/vmlab-test"), name)
    }

    fn instance_in(root: &Path, name: &str) -> Arc<ContainerInstance> {
        let dirs = ContainerDirs::new(root, "lab", name);
        let cfg = container(name);
        let resolved = crate::qemu::resolve_container(
            &cfg,
            "x86_64",
            &crate::profiles::ProfileSet::shipped().unwrap(),
        )
        .unwrap();
        ContainerInstance::new(
            "lab",
            cfg,
            resolved,
            dirs,
            vec![],
            vec![],
            None,
            vec![],
            HypervisorKind::Vmlab,
            Arc::new(crate::labd::hypervisor::VmlabHv::new(None)),
        )
    }

    /// A container has no display device at all, so asking for one is a hard
    /// no rather than a transient failure — the console reads this from
    /// `capabilities` instead of branching on the kind.
    #[test]
    fn container_reports_no_display_but_keeps_a_console_log() {
        use super::super::machine::{Machine, MachineKind};
        let c = instance("web");
        assert_eq!(c.kind(), MachineKind::Container);
        assert!(
            c.clone().display().is_none(),
            "containers boot with no -vnc device"
        );
        assert!(
            c.console_log(10).is_some(),
            "a container's console log is its entrypoint's stdout"
        );
        assert!(
            !c.can_reboot(),
            "a micro-VM restart comes up from a fresh rootfs"
        );
    }

    /// The refusal names the reason, not the kind — a user reading it should
    /// learn why, not just that it did not work.
    #[tokio::test]
    async fn container_reboot_refusal_explains_itself() {
        use super::super::machine::Machine;
        let msg = format!("{:#}", instance("web").reboot_guest().await.unwrap_err());
        assert!(msg.contains("web"), "names the machine: {msg}");
        assert!(msg.contains("fresh rootfs"), "explains why: {msg}");
    }

    /// A container's snapshots are only valid against the rootfs they were
    /// taken on, so it pins its image digest; a VM pins nothing.
    #[test]
    fn container_snapshot_pins_the_image() {
        use super::super::machine::Machine;
        let c = instance("web");
        // No image bound yet (deferred pull) — nothing to pin.
        assert_eq!(c.snapshot_pin(), None);
    }

    #[tokio::test]
    async fn partial_scratch_creation_leaves_a_clean_retry() {
        let root = tempfile::tempdir().unwrap();
        let dirs = ContainerDirs::new(root.path(), "lab", "web");
        std::fs::create_dir_all(&dirs.local).unwrap();
        let err = dirs
            .prepare_scratch("sha256:aa", async |path, _| {
                std::fs::write(path, "partial")?;
                bail!("create failed")
            })
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "create failed");
        assert_eq!(std::fs::read_dir(&dirs.local).unwrap().count(), 0);

        dirs.prepare_scratch("sha256:bb", async |path, _| {
            std::fs::write(path, "complete")?;
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(dirs.scratch_disk()).unwrap(), b"complete");
        assert_eq!(std::fs::read(dirs.scratch_image()).unwrap(), b"sha256:bb");
    }

    #[tokio::test]
    async fn scratch_digest_is_replaced_before_the_disk_appears() {
        let root = tempfile::tempdir().unwrap();
        let dirs = ContainerDirs::new(root.path(), "lab", "web");
        std::fs::create_dir_all(&dirs.local).unwrap();
        let record = dirs.scratch_image();
        std::fs::create_dir(&record).unwrap();
        async fn create(path: &Path, _: u64) -> Result<()> {
            std::fs::write(path, "complete")?;
            Ok(())
        }
        dirs.prepare_scratch("sha256:aa", create).await.unwrap_err();
        assert!(!dirs.scratch_disk().exists());
        std::fs::remove_dir(&record).unwrap();

        // A previous attempt stopped between renames. Readers holding the
        // old inode must still see its original contents after replacement.
        let old = root.path().join("old");
        std::fs::write(&record, "sha256:aa").unwrap();
        std::fs::hard_link(&record, &old).unwrap();
        dirs.prepare_scratch("sha256:bb", create).await.unwrap();
        assert_eq!(std::fs::read(old).unwrap(), b"sha256:aa");
        assert_eq!(std::fs::read(record).unwrap(), b"sha256:bb");

        std::fs::remove_file(dirs.scratch_image()).unwrap();
        dirs.prepare_scratch("sha256:bb", async |_, _| {
            panic!("must preserve the legacy disk")
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(dirs.scratch_image()).unwrap(), b"sha256:bb");
    }

    #[tokio::test]
    async fn drop_snapshot_accepts_absent_scratch_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let c = instance_in(dir.path(), "web");
        let scratch = c.dirs.scratch_disk();
        std::fs::create_dir_all(scratch.parent().unwrap()).unwrap();
        crate::template::qimg::create_blank(&scratch, 1024 * 1024)
            .await
            .unwrap();
        c.drop_snapshot("missing").await.unwrap();
        std::fs::remove_file(&scratch).unwrap();
        c.drop_snapshot("missing").await.unwrap();
    }

    /// G3 of `docs/reviews/containers-2.md`: a virtio-fs tag holds 36 bytes,
    /// and a container's name alone may have 63.
    #[tokio::test]
    async fn a_long_container_name_keeps_its_volume_tags_mountable() {
        use crate::labd::hypervisor::fake::{FakeHypervisor, Script};
        let dir = tempfile::tempdir().unwrap();
        let name = "c".repeat(40);
        let mut cfg = container(&name);
        cfg.volumes = ["/data", "/cache"]
            .iter()
            .map(|target| Volume {
                source: VolumeSource::Named(target[1..].into()),
                target: (*target).into(),
                read_only: false,
                span: (0, 0),
            })
            .collect();
        let volumes = resolve_volume_hosts(&cfg, dir.path());
        let resolved = crate::qemu::resolve_container(
            &cfg,
            "x86_64",
            &crate::profiles::ProfileSet::shipped().unwrap(),
        )
        .unwrap();
        let c = ContainerInstance::new(
            "lab",
            cfg,
            resolved,
            ContainerDirs::new(dir.path(), "lab", &name),
            vec![],
            vec![],
            Some(PulledImage {
                manifest_digest: "sha256:0".into(),
                config: image(RuntimeDefaults::default()),
                rootfs_image: dir.path().join("rootfs.sqfs"),
            }),
            volumes,
            HypervisorKind::Qemu,
            FakeHypervisor::new(Script::default()),
        );

        let devices = c.start_virtiofsds().await.unwrap();
        assert!(c.virtiofs_active.load(Ordering::SeqCst));
        let handed: Vec<String> = devices.into_iter().map(|(tag, _)| tag).collect();
        let mounted: Vec<String> = c
            .spec_for_guest()
            .await
            .unwrap()
            .volumes
            .into_iter()
            .map(|v| v.tag.expect("a virtiofs volume carries its tag"))
            .collect();
        assert_eq!(mounted.len(), 2);
        for tag in &mounted {
            assert!(tag.len() <= 36, "{tag}: {} bytes", tag.len());
        }
        assert_ne!(mounted[0], mounted[1]);
        assert_eq!(mounted, handed, "cinit mounts what the hypervisor serves");
    }

    // ---- build_spec: entrypoint/cmd matrix (docker semantics) --------------

    #[test]
    fn spec_entrypoint_cmd_matrix() {
        let img = image(RuntimeDefaults {
            entrypoint: vec!["/entry.sh".into()],
            cmd: vec!["serve".into(), "--all".into()],
            ..Default::default()
        });

        // No overrides: image entrypoint + image cmd.
        let cfg = container("c");
        let spec = build_spec(&cfg, &img, "c");
        assert_eq!(spec.entrypoint, vec!["/entry.sh"]);
        assert_eq!(spec.cmd, vec!["serve", "--all"]);

        // Cmd override only: image entrypoint + new cmd.
        let mut cfg = container("c");
        cfg.command = Some(vec!["debug".into()]);
        let spec = build_spec(&cfg, &img, "c");
        assert_eq!(spec.entrypoint, vec!["/entry.sh"]);
        assert_eq!(spec.cmd, vec!["debug"]);

        // Entrypoint override only: docker CLEARS the image cmd.
        let mut cfg = container("c");
        cfg.entrypoint = Some(vec!["/bin/sh".into(), "-c".into(), "sleep 1".into()]);
        let spec = build_spec(&cfg, &img, "c");
        assert_eq!(spec.entrypoint, vec!["/bin/sh", "-c", "sleep 1"]);
        assert!(spec.cmd.is_empty(), "image cmd must not survive: {spec:?}");

        // Both overridden.
        let mut cfg = container("c");
        cfg.entrypoint = Some(vec!["/e".into()]);
        cfg.command = Some(vec!["run".into()]);
        let spec = build_spec(&cfg, &img, "c");
        assert_eq!(spec.entrypoint, vec!["/e"]);
        assert_eq!(spec.cmd, vec!["run"]);
    }

    #[test]
    fn idle_spec_disables_image_healthcheck() {
        let img = image(RuntimeDefaults {
            entrypoint: vec!["/entry.sh".into()],
            cmd: vec!["serve".into()],
            healthcheck: Some(crate::oci::image::model::ImageHealthcheck {
                test: vec!["CMD".into(), "true".into()],
                interval: Some(30_000_000_000),
                timeout: Some(30_000_000_000),
                retries: Some(3),
                start_period: Some(0),
            }),
            ..Default::default()
        });
        let mut cfg = container("c");
        cfg.mode = model::ContainerMode::Idle;
        let spec = build_spec(&cfg, &img, "c");
        assert_eq!(spec.mode, RuntimeMode::Idle);
        assert!(spec.healthcheck.is_none());
    }

    // ---- build_spec: env merge ----------------------------------------------

    #[test]
    fn spec_env_overrides_by_key_in_order() {
        let img = image(RuntimeDefaults {
            env: vec![
                "PATH=/usr/bin".into(),
                "LANG=C.UTF-8".into(),
                "FLAGLIKE".into(), // no '=' — key with empty value
            ],
            ..Default::default()
        });
        let mut cfg = container("c");
        cfg.env = vec![env_var("LANG", "en_AU.UTF-8"), env_var("EXTRA", "1")];
        let spec = build_spec(&cfg, &img, "c");
        assert_eq!(
            spec.env,
            vec![
                ("PATH".to_string(), "/usr/bin".to_string()),
                // Overridden in place — image position preserved.
                ("LANG".to_string(), "en_AU.UTF-8".to_string()),
                ("FLAGLIKE".to_string(), String::new()),
                // New keys appended in override order.
                ("EXTRA".to_string(), "1".to_string()),
            ]
        );
    }

    // ---- build_spec: workdir/user/stop_signal/volumes/nics ------------------

    #[test]
    fn spec_scalar_overrides_and_image_fallbacks() {
        let img = image(RuntimeDefaults {
            working_dir: "/srv".into(),
            user: "nginx".into(),
            stop_signal: Some("SIGQUIT".into()),
            ..Default::default()
        });

        let cfg = container("web1");
        let spec = build_spec(&cfg, &img, "web1");
        assert_eq!(spec.hostname, "web1");
        assert_eq!(spec.workdir.as_deref(), Some("/srv"));
        assert_eq!(spec.user.as_deref(), Some("nginx"));
        assert_eq!(spec.stop_signal.as_deref(), Some("SIGQUIT"));
        assert_eq!(spec.stop_grace_secs, 10);

        let mut cfg = container("web1");
        cfg.workdir = Some("/app".into());
        cfg.user = Some("1000:1000".into());
        let spec = build_spec(&cfg, &img, "web1");
        assert_eq!(spec.workdir.as_deref(), Some("/app"));
        assert_eq!(spec.user.as_deref(), Some("1000:1000"));

        // Empty image fields mean "unset", and no StopSignal leaves the
        // spec's None (cinit defaults SIGTERM).
        let spec = build_spec(&container("c"), &image(Default::default()), "c");
        assert!(spec.workdir.is_none());
        assert!(spec.user.is_none());
        assert!(spec.stop_signal.is_none());
    }

    #[test]
    fn spec_volumes_and_nics() {
        let mut cfg = container("db");
        cfg.volumes = vec![
            Volume {
                source: VolumeSource::Host("./data".into()),
                target: "/var/lib/db".into(),
                read_only: false,
                span: (0, 0),
            },
            Volume {
                source: VolumeSource::Named("shared".into()),
                target: "/shared".into(),
                read_only: true,
                span: (0, 0),
            },
        ];
        cfg.nics = vec![
            model::Nic {
                span: (0, 0),
                segment: Some("lan".into()),
                nat: false,
                ip: None,
                gateway: false,
                mac: None,
                isolated: false,
            },
            model::Nic {
                span: (0, 0),
                segment: Some("dmz".into()),
                nat: false,
                ip: None,
                gateway: false,
                mac: None,
                isolated: false,
            },
        ];
        let spec = build_spec(&cfg, &image(Default::default()), "db");
        assert_eq!(spec.nics, 2);
        assert_eq!(
            spec.volumes,
            vec![
                VolumeMount {
                    share: "vol-db-0".into(),
                    target: "/var/lib/db".into(),
                    read_only: false,
                    tag: None,
                },
                VolumeMount {
                    share: "vol-db-1".into(),
                    target: "/shared".into(),
                    read_only: true,
                    tag: None,
                },
            ]
        );
        // The credential is injected per send, never baked into the spec.
        assert!(spec.smb.is_none());
    }

    // ---- build_spec: healthchecks -------------------------------------------

    #[test]
    fn an_image_healthcheck_counts_as_a_healthcheck() {
        use super::super::machine::Machine;
        let c = instance("web");
        assert!(c.cfg.healthcheck.is_none());
        c.set_image(PulledImage {
            manifest_digest: String::new(),
            config: image(RuntimeDefaults {
                healthcheck: Some(ImageHealthcheck {
                    test: vec!["CMD".into(), "/check".into()],
                    interval: None,
                    timeout: None,
                    retries: None,
                    start_period: None,
                }),
                ..Default::default()
            }),
            rootfs_image: PathBuf::new(),
        });
        assert!(c.has_healthcheck());
    }

    #[test]
    fn spec_healthcheck_config_wins_over_image() {
        let img = image(RuntimeDefaults {
            healthcheck: Some(ImageHealthcheck {
                test: vec!["CMD".into(), "/img-check".into()],
                ..Default::default()
            }),
            ..Default::default()
        });
        let mut cfg = container("c");
        cfg.healthcheck = Some(Healthcheck {
            command: vec!["/my-check".into(), "-q".into()],
            interval: Duration::from_secs(5),
            timeout: Duration::from_secs(2),
            retries: 4,
            start_period: Duration::from_secs(30),
            span: (0, 0),
        });
        let hc = build_spec(&cfg, &img, "c").healthcheck.unwrap();
        assert_eq!(hc.command, vec!["/my-check", "-q"]);
        assert_eq!(hc.interval_secs, 5);
        assert_eq!(hc.timeout_secs, 2);
        assert_eq!(hc.retries, 4);
        assert_eq!(hc.start_period_secs, 30);
    }

    #[test]
    fn spec_image_healthcheck_conversion() {
        // CMD: argv as-is; nanoseconds → seconds; docker defaults fill gaps.
        let img = image(RuntimeDefaults {
            healthcheck: Some(ImageHealthcheck {
                test: vec!["CMD".into(), "curl".into(), "-f".into(), "http://x/".into()],
                interval: Some(10_000_000_000),
                timeout: None,
                retries: None,
                start_period: Some(5_000_000_000),
            }),
            ..Default::default()
        });
        let hc = build_spec(&container("c"), &img, "c").healthcheck.unwrap();
        assert_eq!(hc.command, vec!["curl", "-f", "http://x/"]);
        assert_eq!(hc.interval_secs, 10);
        assert_eq!(hc.timeout_secs, 30, "docker default");
        assert_eq!(hc.retries, 3, "docker default");
        assert_eq!(hc.start_period_secs, 5);

        // CMD-SHELL wraps in /bin/sh -c.
        let img = image(RuntimeDefaults {
            healthcheck: Some(ImageHealthcheck {
                test: vec!["CMD-SHELL".into(), "curl -f http://x/ || exit 1".into()],
                ..Default::default()
            }),
            ..Default::default()
        });
        let hc = build_spec(&container("c"), &img, "c").healthcheck.unwrap();
        assert_eq!(
            hc.command,
            vec!["/bin/sh", "-c", "curl -f http://x/ || exit 1"]
        );
        assert_eq!(hc.interval_secs, 30);

        // NONE (and empty/unknown) disable the check.
        for test in [vec!["NONE".to_string()], vec![], vec!["WEIRD".to_string()]] {
            let img = image(RuntimeDefaults {
                healthcheck: Some(ImageHealthcheck {
                    test,
                    ..Default::default()
                }),
                ..Default::default()
            });
            assert!(build_spec(&container("c"), &img, "c").healthcheck.is_none());
        }

        // No healthcheck anywhere.
        assert!(
            build_spec(&container("c"), &image(Default::default()), "c")
                .healthcheck
                .is_none()
        );
    }

    #[test]
    fn image_healthcheck_subsecond_rounds_up() {
        let hc = health_from_image(&ImageHealthcheck {
            test: vec!["CMD".into(), "/c".into()],
            interval: Some(500_000_000), // 0.5s
            timeout: Some(1_500_000_000),
            retries: Some(0), // 0 = docker default
            start_period: Some(0),
        })
        .unwrap();
        assert_eq!(hc.interval_secs, 1, "never rounds a positive value to 0");
        assert_eq!(hc.timeout_secs, 2);
        assert_eq!(hc.retries, 3);
        assert_eq!(hc.start_period_secs, 0);
    }

    // ---- dirs & volumes -------------------------------------------------------

    #[test]
    fn container_dirs_layout() {
        let dirs = ContainerDirs::new(Path::new("/labs/demo"), "demo", "web");
        // The lab-local base honours VMLAB_WORK_DIR (untestable without env
        // mutation) but always ends with containers/<name>.
        assert!(dirs.local.ends_with("containers/web"), "{:?}", dirs.local);
        assert!(
            dirs.run
                .to_string_lossy()
                .contains("vmlab/labs/demo/containers/web")
                || dirs
                    .run
                    .to_string_lossy()
                    .contains("labs/demo/containers/web"),
            "{:?}",
            dirs.run
        );
        assert!(
            dirs.logs.ends_with("vmlab/labs/demo/containers/web")
                || dirs.logs.ends_with("labs/demo/containers/web"),
            "{:?}",
            dirs.logs
        );
        assert_eq!(dirs.qmp_sock(), dirs.run.join("qmp.sock"));
        assert_eq!(dirs.ctl_sock(), dirs.run.join("ctl.sock"));
        assert_eq!(dirs.nic_sock(1), dirs.run.join("nic1.sock"));
        assert_eq!(dirs.vfs_sock(0), dirs.run.join("vfs0.sock"));
        assert_eq!(dirs.scratch_disk(), dirs.local.join("scratch.qcow2"));
        assert_eq!(dirs.container_json(), dirs.local.join("container.json"));
        assert_eq!(dirs.console_log(), dirs.logs.join("console.log"));
    }

    #[test]
    fn volume_hosts_resolve_binds_and_named() {
        let mut cfg = container("c");
        cfg.volumes = vec![
            Volume {
                source: VolumeSource::Host("./html".into()),
                target: "/usr/share/nginx/html".into(),
                read_only: true,
                span: (0, 0),
            },
            Volume {
                source: VolumeSource::Host("/abs/certs".into()),
                target: "/etc/certs".into(),
                read_only: true,
                span: (0, 0),
            },
            Volume {
                source: VolumeSource::Named("pgdata".into()),
                target: "/var/lib/postgresql".into(),
                read_only: false,
                span: (0, 0),
            },
        ];
        let vols = resolve_volume_hosts(&cfg, Path::new("/labs/demo"));
        assert_eq!(vols[0].0, "vol-c-0");
        assert_eq!(vols[0].1, PathBuf::from("/labs/demo/./html"));
        assert!(vols[0].2);
        assert_eq!(vols[1].1, PathBuf::from("/abs/certs"));
        assert_eq!(vols[2].0, "vol-c-2");
        // Named volumes are LAB-scoped: under the lab work dir, not the
        // container's own dir.
        assert!(vols[2].1.ends_with("volumes/pgdata"), "{:?}", vols[2].1);
        assert!(!vols[2].2);
    }

    // ---- misc ------------------------------------------------------------------

    #[test]
    fn json_writes_are_atomic_and_readable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("container.json");
        let spec = build_spec(&container("c"), &image(Default::default()), "c");
        write_json_atomic(&path, &spec).unwrap();
        let read: ContainerSpec =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read, spec);
        assert!(!path.with_extension("json.tmp").exists());
    }
}
