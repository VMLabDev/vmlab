//! Host process management for vmlab-hv and its helpers (swtpm, virtiofsd):
//! spawn with logs, watch for exit, kill. The orphan reaping below still
//! recognises a QEMU a release before the removal of QEMU (phase 3d C16)
//! left running, so an upgrade does not leave one holding a lab's disks. Graceful-stop policy lives in the lab daemon's lifecycle (§7.2);
//! this layer is mechanics only.
//!
//! The waiter task owns the `Child` exclusively (holding a lock across
//! `child.wait()` would deadlock `kill()`); killing goes through a signal to
//! the recorded pid instead.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, Result};
use nix::sys::signal::Signal;
use tokio::process::Command;
use tokio::sync::watch;

/// Conservatively hide the remainder of any argv element carrying an OSK.
pub fn redact_args(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|arg| match arg.split_once("osk=") {
            Some((prefix, _)) => format!("{prefix}osk=[REDACTED]"),
            None => arg.clone(),
        })
        .collect()
}

fn osk_secrets(args: &[String]) -> Vec<String> {
    args.iter()
        .filter_map(|arg| arg.split_once("osk=").map(|(_, value)| value))
        .filter(|value| !value.is_empty())
        .flat_map(|value| [value.to_string(), value.replace(",,", ",")])
        .collect()
}

async fn copy_redacted(
    stream: impl tokio::io::AsyncRead + Unpin,
    log: std::fs::File,
    secrets: Vec<String>,
) -> std::io::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut reader = BufReader::new(stream);
    let mut log = tokio::fs::File::from_std(log);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).await? != 0 {
        let mut text = String::from_utf8_lossy(&line).into_owned();
        for secret in &secrets {
            text = text.replace(secret, "[REDACTED]");
        }
        log.write_all(text.as_bytes()).await?;
        line.clear();
    }
    log.flush().await
}

/// The size at which an emulator's log is rotated: at the next launch it is
/// renamed to `<name>.1`, replacing the previous one, and a fresh log is
/// started. Inside one run vmlab-hv caps its own output (its stderr cap), so
/// a guest cannot grow the pair past about twice this.
pub const LOG_ROTATE_BYTES: u64 = 64 << 20;

/// Rotate `log` to `<log>.1` when it has reached `limit` bytes.
pub fn rotate_log(log: &Path, limit: u64) -> Result<()> {
    match std::fs::metadata(log) {
        Ok(meta) if meta.len() >= limit => {
            let mut rotated = log.as_os_str().to_owned();
            rotated.push(".1");
            std::fs::rename(log, &rotated).with_context(|| format!("rotating {}", log.display()))
        }
        _ => Ok(()),
    }
}

/// A spawned VM (or helper) process.
pub struct Proc {
    pub name: String,
    /// 0 once the process has been reaped.
    pid: AtomicU32,
    /// Becomes Some(status_string) when the process exits.
    exited: watch::Receiver<Option<String>>,
}

/// A parent-held fd installed at a fixed descriptor number in the child —
/// how pre-opened tap netdevs reach QEMU (`-netdev tap,fd=N`).
pub struct ChildFd {
    pub parent: std::os::fd::OwnedFd,
    pub child: i32,
}

/// Changes to the environment a child inherits from this process: `remove`
/// is applied first, then `set`. The default leaves it untouched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildEnv {
    pub remove: Vec<String>,
    pub set: Vec<(String, String)>,
}

impl Proc {
    /// Spawn `binary` with `args` under `env`, stdout+stderr appended to
    /// `log_path`.
    pub async fn spawn(
        name: &str,
        binary: &str,
        args: &[String],
        env: &ChildEnv,
        log_path: &Path,
    ) -> Result<Arc<Proc>> {
        Self::spawn_with_fds(name, binary, args, env, log_path, Vec::new(), Vec::new()).await
    }

    /// [`Proc::spawn`], additionally installing `fds` at their fixed
    /// descriptor numbers in the child, and hiding `secrets` — values the
    /// child holds that are not in its argv — in its output.
    pub async fn spawn_with_fds(
        name: &str,
        binary: &str,
        args: &[String],
        env: &ChildEnv,
        log_path: &Path,
        fds: Vec<ChildFd>,
        mut secrets: Vec<String>,
    ) -> Result<Arc<Proc>> {
        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        rotate_log(log_path, LOG_ROTATE_BYTES)?;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .with_context(|| format!("opening {}", log_path.display()))?;
        let log_err = log.try_clone()?;
        secrets.retain(|secret| !secret.is_empty());
        secrets.extend(osk_secrets(args));
        let filter_output = !secrets.is_empty();

        let mut cmd = Command::new(binary);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(if filter_output {
                Stdio::piped()
            } else {
                Stdio::from(log.try_clone()?)
            })
            .stderr(if filter_output {
                Stdio::piped()
            } else {
                Stdio::from(log_err.try_clone()?)
            })
            .kill_on_drop(false);
        for var in &env.remove {
            cmd.env_remove(var);
        }
        cmd.envs(env.set.iter().map(|(k, v)| (k, v)));
        #[cfg(feature = "ebpf")]
        if !fds.is_empty() {
            use command_fds::CommandFdExt as _;
            let mappings = fds
                .into_iter()
                .map(|f| command_fds::FdMapping {
                    parent_fd: f.parent,
                    child_fd: f.child,
                })
                .collect();
            cmd.as_std_mut()
                .fd_mappings(mappings)
                .map_err(|e| anyhow::anyhow!("child fd mapping: {e:?}"))?;
        }
        #[cfg(not(feature = "ebpf"))]
        anyhow::ensure!(
            fds.is_empty(),
            "pre-opened netdev fds need the `ebpf` feature"
        );

        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawning {binary} for {name}"))?;

        let output = if filter_output {
            let stdout = child.stdout.take().expect("piped stdout");
            let stderr = child.stderr.take().expect("piped stderr");
            Some((
                tokio::spawn(copy_redacted(stdout, log, secrets.clone())),
                tokio::spawn(copy_redacted(stderr, log_err, secrets)),
            ))
        } else {
            None
        };

        let (tx, rx) = watch::channel(None);
        let proc = Arc::new(Proc {
            name: name.to_string(),
            pid: AtomicU32::new(child.id().unwrap_or(0)),
            exited: rx,
        });

        // Waiter task: sole owner of the Child; reaps and publishes the
        // exit status.
        let watcher = proc.clone();
        tokio::spawn(async move {
            let status = child.wait().await;
            if let Some((stdout, stderr)) = output {
                for task in [stdout, stderr] {
                    if !matches!(task.await, Ok(Ok(()))) {
                        tracing::warn!("emulator output could not be written to its log");
                    }
                }
            }
            let s = match status {
                Ok(st) => st.to_string(),
                Err(e) => format!("wait failed: {e}"),
            };
            watcher.pid.store(0, Ordering::SeqCst);
            let _ = tx.send(Some(s));
        });

        Ok(proc)
    }

    pub fn pid(&self) -> Option<u32> {
        match self.pid.load(Ordering::SeqCst) {
            0 => None,
            p => Some(p),
        }
    }

    pub fn is_running(&self) -> bool {
        self.exited.borrow().is_none()
    }

    /// Exit status string, if the process has exited.
    pub fn exit_status(&self) -> Option<String> {
        self.exited.borrow().clone()
    }

    /// Wait for exit with a timeout. Ok(status) on exit, Err on timeout.
    pub async fn wait_exit(&self, timeout: std::time::Duration) -> Result<String> {
        let mut rx = self.exited.clone();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(s) = rx.borrow().clone() {
                return Ok(s);
            }
            tokio::time::timeout_at(deadline, rx.changed())
                .await
                .map_err(|_| anyhow::anyhow!("{} did not exit within {timeout:?}", self.name))?
                .map_err(|_| anyhow::anyhow!("process watcher gone"))?;
        }
    }

    /// SIGKILL the process (the hard end of the §7.2 stop ladder).
    pub async fn kill(&self) {
        if let Some(pid) = self.pid() {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}

/// How many of its last lines a process that died during startup is quoted
/// by. QEMU says why in one or two; the rest is margin for a warning or two
/// printed ahead of the fatal line.
pub const STARTUP_TAIL_LINES: usize = 8;

/// The length of `log` now: where the next run's output will start, since
/// every run appends to the same file.
pub fn log_offset(log: &Path) -> u64 {
    std::fs::metadata(log).map(|m| m.len()).unwrap_or(0)
}

/// What starts the lines vmlab itself writes into an emulator's log, so a
/// startup-failure tail can leave them out.
pub const LAUNCH_LOG_PREFIX: &str = "vmlab: ";

/// Append the emulator's argv and the variables vmlab set in its environment
/// to `log`, ahead of anything the emulator writes there: the first thing
/// anyone debugging a device line or a GPU pick needs, and otherwise only
/// recoverable from `/proc` while it runs.
pub fn write_launch_header(
    log: &Path,
    binary: &str,
    args: &[String],
    env: &ChildEnv,
) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    rotate_log(log, LOG_ROTATE_BYTES)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("opening {}", log.display()))?;
    let set: Vec<String> = env.set.iter().map(|(k, v)| format!("{k}={v}")).collect();
    writeln!(
        f,
        "{LAUNCH_LOG_PREFIX}argv: {binary} {}\n{LAUNCH_LOG_PREFIX}env: {}",
        redact_args(args).join(" "),
        if set.is_empty() {
            "(none set)".to_string()
        } else {
            set.join(" ")
        }
    )?;
    Ok(())
}

/// The error for a process that exited before it answered: its exit status,
/// plus the last lines it wrote to `log` past `from`. The status alone
/// (`exit status: 1`) never says why, and the reason otherwise only lives in
/// `vmlab logs`.
pub fn exited_during_startup(what: &str, status: &str, log: &Path, from: u64) -> anyhow::Error {
    let tail = log_tail_since(log, from, STARTUP_TAIL_LINES);
    if tail.is_empty() {
        return anyhow::anyhow!("{what} exited during startup: {status}");
    }
    anyhow::anyhow!(
        "{what} exited during startup: {status}\n{}",
        tail.iter()
            .map(|l| format!("  {l}"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// The last `max` non-blank lines written to `log` past byte `from` — one
/// run's output, when the file is appended to across runs. Reads at most the
/// final 64 KiB; an unreadable log yields nothing.
pub fn log_tail_since(log: &Path, from: u64, max: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    const WINDOW: u64 = 64 * 1024;
    let Ok(mut file) = std::fs::File::open(log) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = from.max(len.saturating_sub(WINDOW)).min(len);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with(LAUNCH_LOG_PREFIX))
        .collect();
    lines[lines.len().saturating_sub(max)..]
        .iter()
        .map(|l| l.to_string())
        .collect()
}

/// Is `bin` on PATH? Used by the lab daemon's pre-`up` binary check so a
/// missing package is one clear error instead of a spawn failure mid-boot.
pub fn binary_on_path(bin: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|d| d.join(bin).is_file())
}

/// Spawn swtpm for a VM (PRD §5.3): TPM 2.0 emulator on a unix control
/// socket, state under `state_dir`.
pub async fn spawn_swtpm(
    vm_name: &str,
    state_dir: &Path,
    ctrl_sock: &Path,
    log_path: &Path,
) -> Result<Arc<Proc>> {
    std::fs::create_dir_all(state_dir)?;
    let args = vec![
        "socket".to_string(),
        "--tpm2".to_string(),
        "--tpmstate".to_string(),
        format!("dir={}", state_dir.display()),
        "--ctrl".to_string(),
        format!("type=unixio,path={}", ctrl_sock.display()),
        "--terminate".to_string(),
    ];
    Proc::spawn(
        &format!("swtpm:{vm_name}"),
        "swtpm",
        &args,
        &ChildEnv::default(),
        log_path,
    )
    .await
}

/// What marks one lab's processes in an argv. Each prefix ends in `/`, so
/// lab `foo` never matches `foobar`'s processes:
///
/// - `name`: our QEMU/micro-VM `-name vmlab:<lab>/<machine>` value (see
///   cmdline.rs),
/// - `runtime`: the lab's runtime directory, where QEMU's QMP socket
///   (`-qmp unix:…/qmp.sock`, which tells the lab apart from a lab of the
///   same name in another vmlab environment) and every helper's socket
///   live (`swtpm --ctrl type=unixio,path=…/swtpm.sock`, `virtiofsd
///   --socket-path …/virtiofs0.sock`) and vmlab-hv's machine file and control
///   socket (`--machine …/machine.json --control …/control.sock`, PRD §22),
/// - `smb`: the lab's SMB state directory, which is how each machine's
///   `smbd -s <…>/smb/machines/<machine>/smb.conf` is recognised. It carries
///   no runtime-dir path, and it needs the lab's `root`.
struct LabIdentity {
    name: String,
    runtime: String,
    smb: Option<String>,
}

/// The programs vmlab starts for a lab, known by the basename of `argv[0]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LabExecutable {
    Qemu,
    VmlabHv,
    Swtpm,
    Virtiofsd,
    Smbd,
}

impl LabExecutable {
    /// `qemu-system-<arch>` and `qemu-kvm`, `vmlab-hv`, `swtpm`, `virtiofsd`,
    /// `smbd`. A host GPU's `qemu_binary` can have any other name; see
    /// [`LabIdentity::started`] for how its QEMU is still known.
    fn of(argv0: &[u8]) -> Option<Self> {
        let base = argv0.rsplit(|b| *b == b'/').next().unwrap_or(argv0);
        match base {
            b"vmlab-hv" => Some(Self::VmlabHv),
            b"swtpm" => Some(Self::Swtpm),
            b"virtiofsd" => Some(Self::Virtiofsd),
            b"smbd" => Some(Self::Smbd),
            b"qemu-kvm" => Some(Self::Qemu),
            b if b.starts_with(b"qemu-system-") => Some(Self::Qemu),
            _ => None,
        }
    }
}

/// During account upgrade we know the runtime directory but may have no
/// daemon left to tell us the lab names. Match the same launch options as
/// the orphan sweep, across all labs in that directory.
pub(crate) fn runs_in_labs(cmdline: &[u8], runtime: &Path) -> bool {
    LabIdentity {
        name: "vmlab:".into(),
        runtime: format!("{}/", runtime.join("labs").display()),
        smb: None,
    }
    .started(cmdline)
}

impl LabIdentity {
    fn new(lab: &str, root: Option<&Path>) -> Self {
        Self::in_runtime(lab, root, &crate::paths::runtime_dir())
    }

    fn in_runtime(lab: &str, root: Option<&Path>, runtime: &Path) -> Self {
        Self {
            name: format!("vmlab:{lab}/"),
            runtime: format!(
                "{}/",
                crate::paths::lab_runtime_dir_in(runtime, lab).display()
            ),
            smb: root.map(|root| {
                format!(
                    "{}/",
                    crate::paths::lab_local_dir(root).join("smb").display()
                )
            }),
        }
    }

    /// Whether a raw `/proc/<pid>/cmdline` (NUL-separated argv) is a process
    /// vmlab starts for this lab: a known executable carrying the lab's
    /// marker in the option vmlab passes it in. A path that merely appears in
    /// an argument (an editor, `tail`, `grep` on a file under the lab's
    /// directories) does not match.
    fn started(&self, cmdline: &[u8]) -> bool {
        let argv = split_cmdline(cmdline);
        let Some((argv0, args)) = argv.split_first() else {
            return false;
        };
        let under = |prefix: &str, value: &[u8]| value.starts_with(prefix.as_bytes());
        match LabExecutable::of(argv0) {
            Some(LabExecutable::Qemu) => {
                option_values(args, "-name")
                    .into_iter()
                    .any(|v| under(&self.name, v))
                    && self.qmp_under_runtime(args)
            }
            Some(LabExecutable::VmlabHv) => option_values(args, "--machine")
                .into_iter()
                .chain(option_values(args, "--control"))
                .any(|v| under(&self.runtime, v)),
            Some(LabExecutable::Swtpm) => {
                args.first() == Some(&&b"socket"[..])
                    && option_values(args, "--ctrl").into_iter().any(|v| {
                        v.split(|b| *b == b',').any(|field| {
                            field
                                .strip_prefix(b"path=")
                                .is_some_and(|path| under(&self.runtime, path))
                        })
                    })
            }
            Some(LabExecutable::Virtiofsd) => option_values(args, "--socket-path")
                .into_iter()
                .any(|v| under(&self.runtime, v)),
            Some(LabExecutable::Smbd) => self.smb.as_deref().is_some_and(|smb| {
                option_values(args, "-s")
                    .into_iter()
                    .chain(option_values(args, "--configfile"))
                    .any(|v| under(smb, v))
            }),
            // A host GPU's `qemu_binary` under another name, left running by
            // a release before the removal: its argv started
            // `-name vmlab:<lab>/<machine>` and always had a `-machine`.
            None => {
                args.first() == Some(&&b"-name"[..])
                    && args.get(1).is_some_and(|v| under(&self.name, v))
                    && !option_values(args, "-machine").is_empty()
                    && self.qmp_under_runtime(args)
            }
        }
    }

    /// The machine a hypervisor of this lab runs, from the raw cmdline
    /// [`Self::started`] accepted: QEMU's `-name vmlab:<lab>/<machine>`, or
    /// the machine's runtime directory vmlab-hv's `--control` lies in (whose
    /// name is the machine's, or a digest of a name too long for a socket
    /// path). `None` for a helper.
    fn guest(&self, cmdline: &[u8]) -> Option<String> {
        let argv = split_cmdline(cmdline);
        let (argv0, args) = argv.split_first()?;
        let name = match LabExecutable::of(argv0) {
            Some(LabExecutable::Qemu) | None => {
                let value = option_values(args, "-name")
                    .into_iter()
                    .find_map(|v| v.strip_prefix(self.name.as_bytes()))?;
                // `-name` takes suboptions after a comma.
                value.split(|b| *b == b',').next()?
            }
            Some(LabExecutable::VmlabHv) => {
                let control = option_values(args, "--control")
                    .into_iter()
                    .find_map(|v| v.strip_prefix(self.runtime.as_bytes()))?;
                // `<vms|containers>/<machine>/control.sock`
                control.split(|b| *b == b'/').nth(1)?
            }
            Some(_) => return None,
        };
        (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned())
    }

    /// Whether a QEMU argv's `-qmp unix:<path>` lies under this lab's runtime
    /// directory. The `-name` marker carries only the lab name, which another
    /// vmlab environment (another `XDG_RUNTIME_DIR`) can use too (F5); every
    /// QEMU a release before the removal started has its QMP socket in the
    /// machine's runtime directory.
    fn qmp_under_runtime(&self, args: &[&[u8]]) -> bool {
        option_values(args, "-qmp").into_iter().any(|v| {
            // A VM's argv carried the path with its commas doubled; a
            // container's did not.
            let escaped = self.runtime.replace(',', ",,");
            v.strip_prefix(b"unix:").is_some_and(|path| {
                path.starts_with(self.runtime.as_bytes()) || path.starts_with(escaped.as_bytes())
            })
        })
    }
}

/// The argv of a raw `/proc/<pid>/cmdline`, without the empty element after
/// the final NUL.
fn split_cmdline(cmdline: &[u8]) -> Vec<&[u8]> {
    let cmdline = cmdline.strip_suffix(b"\0").unwrap_or(cmdline);
    if cmdline.is_empty() {
        return Vec::new();
    }
    cmdline.split(|b| *b == 0).collect()
}

/// Every value `args` gives `option`, as `option value` or `option=value`.
fn option_values<'a>(args: &[&'a [u8]], option: &str) -> Vec<&'a [u8]> {
    let option = option.as_bytes();
    let mut values = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if *arg == option {
            if let Some(value) = args.get(i + 1) {
                values.push(*value);
            }
        } else if let Some(value) = arg
            .strip_prefix(option)
            .and_then(|rest| rest.strip_prefix(b"="))
        {
            values.push(value);
        }
    }
    values
}

/// Whether a raw `/proc/<pid>/cmdline` is one [`kill_lab_orphans`] would
/// reap for `lab` — for the tests of argvs composed elsewhere (vmlab-hv's).
#[cfg(test)]
pub(crate) fn cmdline_belongs_to(cmdline: &[u8], lab: &str) -> bool {
    LabIdentity::new(lab, None).started(cmdline)
}

/// Does this raw `/proc/<pid>/cmdline` carry one of `markers` anywhere in any
/// argument? Broad on purpose, and only for refusing (see [`lab_processes`]):
/// it also matches an editor or `tail` holding a file under a marker path.
fn cmdline_mentions(cmdline: &[u8], markers: &[String]) -> bool {
    cmdline.split(|b| *b == 0).any(|arg| {
        markers
            .iter()
            .any(|m| arg.windows(m.len()).any(|w| w == m.as_bytes()))
    })
}

/// SIGKILL every process vmlab started for `lab` — QEMU or vmlab-hv **and**
/// their helpers (swtpm, virtiofsd, smbd). Returns how many were signalled.
///
/// For a template build's leftovers, whose disks are thrown away with the
/// build: there is no `Proc` handle left, so we scan `/proc` for argvs
/// `LabIdentity::started` recognises. A lab's own processes hold disks that
/// are kept and go through [`reap_lab_orphans`], which asks first.
pub fn kill_lab_orphans(lab: &str, root: Option<&Path>) -> usize {
    signal_lab_orphans(&LabIdentity::new(lab, root), Signal::SIGKILL)
        .0
        .len()
}

/// How long a reaped process gets to end by itself after SIGTERM: what the
/// stop ladder gives a hypervisor that was asked to quit (`RUNG_EXIT_WAIT`).
const ORPHAN_TERM_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a reap waits for the processes it sent SIGKILL.
const ORPHAN_KILL_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A guest a reap ended: the machine's name as its hypervisor's argv gives
/// it, and why and how it was ended, for the `up` that did it to print
/// (docs/reviews/lab-lifecycle-2.md F16).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EndedGuest {
    pub name: String,
    pub reason: String,
}

/// The line a command prints for a guest a reap ended.
pub fn ended_guest_line(guest: &EndedGuest) -> String {
    format!("ended orphaned guest \"{}\": {}", guest.name, guest.reason)
}

/// End what a lab daemon orphaned by dying without stopping anything, and
/// wait for it to exit before a successor opens the same disks or a release
/// reports success. Pass the lab's `root` when known so the lab's `smbd` is
/// covered too — an orphaned smbd holds its port against the next `up`.
/// Returns each guest it ended; helpers (swtpm, virtiofsd, smbd) are ended
/// too and not listed.
///
/// Each process is **asked first**: an orphan can be a guest that runs, and a
/// hypervisor that gets SIGKILL drops the disk metadata it still holds, where
/// one that gets SIGTERM quits and flushes (QEMU and vmlab-hv both). SIGKILL
/// is for what still runs after [`ORPHAN_TERM_WAIT`].
pub(crate) async fn reap_lab_orphans(
    lab: &str,
    root: Option<&Path>,
) -> Result<Vec<EndedGuest>, String> {
    reap_orphans(lab, &LabIdentity::new(lab, root), ORPHAN_TERM_WAIT).await
}

async fn reap_orphans(
    lab: &str,
    identity: &LabIdentity,
    term_wait: std::time::Duration,
) -> Result<Vec<EndedGuest>, String> {
    const WHY: &str = "it ran with no lab daemon";
    let (asked, _) = signal_lab_orphans(identity, Signal::SIGTERM);
    let mut ended = Vec::new();
    if !asked.is_empty() {
        // Nothing else tells the user that guests of the lab were ended.
        tracing::warn!(
            "lab {lab}: {} process(es) ran with no lab daemon; asked each to end (SIGTERM)",
            asked.len()
        );
        let left = wait_orphans_gone(asked.clone(), term_wait).await;
        if !left.is_empty() {
            tracing::warn!(
                "lab {lab}: {} process(es) still ran {}s after SIGTERM; killing them",
                left.len(),
                term_wait.as_secs()
            );
        }
        for orphan in &asked {
            let Some(name) = &orphan.guest else { continue };
            let how = if left.contains(orphan) {
                format!(
                    "it was asked to end (SIGTERM), still ran {}s later and was killed (SIGKILL)",
                    term_wait.as_secs()
                )
            } else {
                "it was asked to end (SIGTERM) and quit".to_string()
            };
            ended.push(EndedGuest {
                name: name.clone(),
                reason: format!("{WHY}; {how}"),
            });
        }
    }
    // A second scan: what ignored the request, what could not be asked, and
    // what was started meanwhile.
    let (killed, all_signalled) = signal_lab_orphans(identity, Signal::SIGKILL);
    for orphan in &killed {
        if let Some(name) = &orphan.guest
            && !asked.contains(orphan)
        {
            ended.push(EndedGuest {
                name: name.clone(),
                reason: format!("{WHY}; it was killed (SIGKILL)"),
            });
        }
    }
    if !all_signalled {
        return Err(format!(
            "could not kill all orphaned processes for lab {lab}"
        ));
    }
    if wait_orphans_gone(killed, ORPHAN_KILL_WAIT).await.is_empty() {
        Ok(ended)
    } else {
        Err(format!(
            "orphaned processes for lab {lab} did not exit after SIGKILL"
        ))
    }
}

/// One process a reap signalled: its pid and start time, which tell it from
/// a later process under the same pid, and the guest it runs when it is a
/// hypervisor.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Orphan {
    pid: u32,
    started: u64,
    guest: Option<String>,
}

/// Wait up to `within` for `processes` to exit. Returns those that still run.
async fn wait_orphans_gone(mut processes: Vec<Orphan>, within: std::time::Duration) -> Vec<Orphan> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        processes.retain(|o| crate::supervisor::daemon_running(o.pid, Some(o.started)));
        if processes.is_empty() || tokio::time::Instant::now() >= deadline {
            return processes;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// Reap a build in the runtime where it started. A failed signal leaves the
/// workdir available for another cleanup attempt.
pub(crate) fn kill_build_orphans(lab: &str, runtime: &Path) -> bool {
    signal_lab_orphans(
        &LabIdentity::in_runtime(lab, None, runtime),
        Signal::SIGKILL,
    )
    .1
}

/// Send `signal` to every process of the lab. Returns those it reached, and
/// whether it reached every one.
fn signal_lab_orphans(identity: &LabIdentity, signal: Signal) -> (Vec<Orphan>, bool) {
    let pids = crate::supervisor::blocking_lab_io(|| lab_orphans(&process_table(), identity));
    let mut processes = Vec::new();
    let mut all_signalled = true;
    for pid in pids {
        let Some(started) = crate::supervisor::process_start_time(pid as u32) else {
            continue;
        };
        // A process from the scan may have exited and its PID been reused.
        let Some(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline"))
            .ok()
            .filter(|cmdline| identity.started(cmdline))
        else {
            continue;
        };
        if !crate::supervisor::daemon_running(pid as u32, Some(started)) {
            continue;
        }
        let signal = reap_signal(&cmdline, signal);
        if let Err(error) = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), signal)
            && error != nix::errno::Errno::ESRCH
        {
            tracing::warn!("could not send {signal} to orphaned process {pid}: {error}");
            all_signalled = false;
        } else {
            processes.push(Orphan {
                pid: pid as u32,
                started,
                guest: identity.guest(&cmdline),
            });
        }
    }
    (processes, all_signalled)
}

/// The signal a reap sends the process of `cmdline` when it would send
/// `signal`. An smbd takes SIGKILL in place of SIGTERM: it holds no guest disk
/// to flush, and it answers SIGTERM by signalling its whole process group. An
/// smbd spawned before issue #2507 was fixed is in the group of vmlabd and
/// every lab daemon, so a SIGTERM to it ended vmlabd and the machines of
/// every lab.
fn reap_signal(cmdline: &[u8], signal: Signal) -> Signal {
    let smbd = split_cmdline(cmdline)
        .first()
        .is_some_and(|argv0| LabExecutable::of(argv0) == Some(LabExecutable::Smbd));
    if smbd && signal == Signal::SIGTERM {
        Signal::SIGKILL
    } else {
        signal
    }
}

/// The pids in `table` that vmlab started for the lab `identity` names.
fn lab_orphans(table: &[(i32, Vec<u8>)], identity: &LabIdentity) -> Vec<i32> {
    table
        .iter()
        .filter(|(_, cmdline)| identity.started(cmdline))
        .map(|(pid, _)| *pid)
        .collect()
}

/// Every process still running for `lab` — QEMU and its helpers — or with
/// the lab's `-name` marker, runtime directory or working data `lab_local`
/// anywhere in its argv.
///
/// For `vmlab lab move`, which must not move a disk out from under a process
/// that has it open, and has no daemon left to ask once the name is released.
/// It only refuses, so it matches broadly: an editor on a lab file counts.
pub fn lab_processes(lab: &str, lab_local: &Path) -> Vec<i32> {
    let identity = LabIdentity::new(lab, None);
    let markers = [
        identity.name.clone(),
        identity.runtime.clone(),
        format!("{}/", lab_local.display()),
    ];
    process_table()
        .into_iter()
        .filter(|(_, cmdline)| cmdline_mentions(cmdline, &markers))
        .map(|(pid, _)| pid)
        .collect()
}

/// `(pid, raw cmdline)` of every process in `/proc` other than this one —
/// our own argv can name the lab (`vmlab __labd --lab …`).
fn process_table() -> Vec<(i32, Vec<u8>)> {
    let us = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut table = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
        else {
            continue;
        };
        if pid as u32 == us {
            continue;
        }
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        table.push((pid, cmdline));
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_at_its_limit_is_rotated_and_a_smaller_one_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("vmlab-hv.log");
        let rotated = tmp.path().join("vmlab-hv.log.1");

        rotate_log(&log, 10).unwrap();
        assert!(!log.exists() && !rotated.exists());

        std::fs::write(&log, "123456789").unwrap();
        rotate_log(&log, 10).unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "123456789");
        assert!(!rotated.exists());

        std::fs::write(&log, "0123456789").unwrap();
        rotate_log(&log, 10).unwrap();
        assert!(!log.exists());
        assert_eq!(std::fs::read_to_string(&rotated).unwrap(), "0123456789");

        std::fs::write(&log, "newer run, also full").unwrap();
        rotate_log(&log, 10).unwrap();
        assert_eq!(
            std::fs::read_to_string(&rotated).unwrap(),
            "newer run, also full"
        );
    }

    #[tokio::test]
    async fn a_full_log_is_rotated_before_the_launch_header() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("vmlab-hv.log");
        let file = std::fs::File::create(&log).unwrap();
        file.set_len(LOG_ROTATE_BYTES).unwrap();
        drop(file);

        write_launch_header(&log, "/bin/true", &[], &Default::default()).unwrap();
        let header_len = log_offset(&log);
        assert!(header_len > 0 && header_len < 4096, "{header_len}");
        let proc = Proc::spawn("t", "/bin/true", &[], &Default::default(), &log)
            .await
            .unwrap();
        proc.wait_exit(std::time::Duration::from_secs(10))
            .await
            .unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.starts_with(LAUNCH_LOG_PREFIX), "{text}");
        assert_eq!(
            std::fs::metadata(tmp.path().join("vmlab-hv.log.1"))
                .unwrap()
                .len(),
            LOG_ROTATE_BYTES
        );
    }

    #[tokio::test]
    async fn apple_smc_osk_is_redacted_in_headers_output_and_startup_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("qemu.log");
        let key = "TEST".repeat(16);
        let args = vec![
            "-c".into(),
            "printf '%s\\n' \"$0\"; printf '%s\\n' \"$0\" >&2; exit 1".into(),
            format!("isa-applesmc,osk={key}"),
        ];
        super::write_launch_header(&log, "/bin/sh", &args, &Default::default()).unwrap();
        let proc = super::Proc::spawn("redaction", "/bin/sh", &args, &Default::default(), &log)
            .await
            .unwrap();
        let status = proc
            .wait_exit(std::time::Duration::from_secs(5))
            .await
            .unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains(&key));
        assert_eq!(text.matches("osk=[REDACTED]").count(), 3);
        let error = super::exited_during_startup("QEMU", &status, &log, 0).to_string();
        assert!(error.contains("[REDACTED]"));
        assert!(!error.contains(&key));
    }
    /// A key the child got from a file is in no argv element, and its
    /// output is filtered all the same.
    #[tokio::test]
    async fn a_secret_outside_the_argv_is_redacted_in_output() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("qemu.log");
        let key = "TEST".repeat(16);
        let key_file = tmp.path().join("key");
        std::fs::write(&key_file, format!("{key}\n")).unwrap();
        let args = vec![
            "-c".into(),
            "cat \"$0\"; cat \"$0\" >&2".into(),
            key_file.to_str().unwrap().to_string(),
        ];
        let proc = super::Proc::spawn_with_fds(
            "redaction",
            "/bin/sh",
            &args,
            &Default::default(),
            &log,
            Vec::new(),
            vec![key.clone()],
        )
        .await
        .unwrap();
        // No time limit: the waiter publishes the exit after the output is copied.
        let mut exited = proc.exited.clone();
        exited.wait_for(|status| status.is_some()).await.unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains(&key), "{text}");
        assert_eq!(text.matches("[REDACTED]").count(), 2, "{text}");
    }

    #[tokio::test]
    async fn redaction_hides_both_qemu_escaped_and_raw_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("qemu.log");
        let key = "T, ".repeat(21) + "~";
        let escaped = key.replace(',', ",,");
        let args = vec![format!("isa-applesmc,osk={escaped}")];
        let output = format!("device option: {}\nraw key: {key}", args[0]);
        copy_redacted(
            output.as_bytes(),
            std::fs::File::create(&log).unwrap(),
            osk_secrets(&args),
        )
        .await
        .unwrap();
        let text = std::fs::read_to_string(log).unwrap();
        assert!(!text.contains(&key));
        assert!(!text.contains(&escaped));
        assert_eq!(text.matches("[REDACTED]").count(), 2);
    }

    /// Only this run's output is quoted: the log is appended to across runs,
    /// and an earlier run's failure must not be passed off as this one's.
    #[test]
    fn a_startup_failure_quotes_only_this_runs_output() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("qemu.log");
        std::fs::write(&log, "qemu: an older run's complaint\n").unwrap();
        let from = log_offset(&log);
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        std::io::Write::write_all(
            &mut f,
            b"\nqemu-system-x86_64: -drive file=/x.qcow2: Could not open '/x.qcow2'\n",
        )
        .unwrap();

        let err = exited_during_startup("QEMU", "exit status: 1", &log, from).to_string();
        assert!(
            err.starts_with("QEMU exited during startup: exit status: 1\n"),
            "{err}"
        );
        assert!(err.contains("Could not open '/x.qcow2'"), "{err}");
        assert!(!err.contains("older run"), "{err}");

        // Nothing written this run: the status alone.
        let quiet = exited_during_startup("QEMU", "signal: 6", &log, log_offset(&log));
        assert_eq!(quiet.to_string(), "QEMU exited during startup: signal: 6");
    }

    /// The launch header records the argv and what vmlab set, and a
    /// startup-failure tail leaves it out.
    #[test]
    fn the_launch_header_leads_the_log_and_stays_out_of_the_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("qemu.log");
        let env = ChildEnv {
            remove: vec!["VK_DRIVER_FILES".into()],
            set: vec![("VK_LOADER_DRIVERS_SELECT".into(), "*radeon*".into())],
        };
        write_launch_header(&log, "qemu-system-x86_64", &["-S".into()], &env).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"qemu: boom\n"))
            .unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "vmlab: argv: qemu-system-x86_64 -S");
        assert_eq!(lines[1], "vmlab: env: VK_LOADER_DRIVERS_SELECT=*radeon*");
        assert_eq!(log_tail_since(&log, 0, 5), vec!["qemu: boom"]);
    }

    #[test]
    fn the_tail_keeps_the_last_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("qemu.log");
        let body: String = (0..20).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&log, body).unwrap();
        let tail = log_tail_since(&log, 0, 3);
        assert_eq!(tail, vec!["line 17", "line 18", "line 19"]);
        assert!(log_tail_since(&tmp.path().join("missing.log"), 0, 3).is_empty());
    }

    #[tokio::test]
    async fn spawn_watch_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("p.log");
        let p = Proc::spawn(
            "t",
            "sh",
            &["-c".into(), "echo hi; exit 3".into()],
            &ChildEnv::default(),
            &log,
        )
        .await
        .unwrap();
        let status = p
            .wait_exit(std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(status.contains('3'), "{status}");
        assert!(!p.is_running());
        assert!(p.pid().is_none());
        let logged = std::fs::read_to_string(&log).unwrap();
        assert_eq!(logged.trim(), "hi");
    }

    /// A child sees `remove`d variables gone even when this process has
    /// them, and `set` ones with their value.
    #[tokio::test]
    async fn a_child_env_removes_then_sets_variables() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("p.log");
        // PATH is always in the test's environment, so its removal shows.
        let env = ChildEnv {
            remove: vec!["PATH".into()],
            set: vec![("VMLAB_SPAWN_TEST".into(), "*radeon*".into())],
        };
        let p = Proc::spawn("t", "/usr/bin/env", &[], &env, &log)
            .await
            .unwrap();
        p.wait_exit(std::time::Duration::from_secs(5))
            .await
            .unwrap();
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(!logged.lines().any(|l| l.starts_with("PATH=")), "{logged}");
        assert!(
            logged.lines().any(|l| l == "VMLAB_SPAWN_TEST=*radeon*"),
            "{logged}"
        );
    }

    #[tokio::test]
    async fn kill_terminates_even_after_waiter_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Proc::spawn(
            "t",
            "sleep",
            &["30".into()],
            &ChildEnv::default(),
            &tmp.path().join("p.log"),
        )
        .await
        .unwrap();
        assert!(p.is_running());
        // Let the waiter task start waiting first — this order used to
        // deadlock when the waiter held a lock across child.wait().
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        p.kill().await;
        let status = p
            .wait_exit(std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(status.contains("signal"), "{status}");
    }

    #[test]
    fn binary_on_path_probes_path() {
        assert!(binary_on_path("sh"));
        assert!(!binary_on_path("definitely-not-a-real-binary-1a2b3c"));
    }

    /// The `-qmp` option vmlab gives a QEMU of `lab`'s machine `web`.
    fn qmp_arg(lab: &str) -> String {
        format!(
            "-qmp\0unix:{}/vms/web/qmp.sock,server=on,wait=off\0",
            crate::paths::lab_runtime_dir(lab).display()
        )
    }

    #[test]
    fn lab_qemu_cmdline_matching() {
        let lab = LabIdentity::new("mylab", None);
        let qmp = qmp_arg("mylab");
        // Real-ish argv: NUL-separated, with the -name marker and the QMP
        // socket under the lab's runtime directory.
        let cmd = format!("qemu-system-x86_64\0-name\0vmlab:mylab/web\0-machine\0q35\0{qmp}");
        let cmd = cmd.as_bytes();
        assert!(lab.started(cmd));
        // A host GPU's `qemu_binary` is an absolute path to the same name.
        assert!(
            lab.started(
                format!("/opt/qemu-vmlab/bin/qemu-system-x86_64\0-name\0vmlab:mylab/web\0{qmp}")
                    .as_bytes()
            )
        );
        // A different lab must not match.
        assert!(!LabIdentity::new("other", None).started(cmd));
        // Prefix collision: `my` must not match `mylab`'s VMs.
        assert!(!LabIdentity::new("my", None).started(cmd));
        // No marker at all.
        assert!(!lab.started(b"sleep\x0030\x00"));
        // The marker outside `-name` is not ours.
        assert!(!lab.started(
            format!("qemu-system-x86_64\0-name\0other\0-L\0vmlab:mylab/web\0{qmp}").as_bytes()
        ));
        // The marker without a QMP socket under the runtime directory (F5).
        assert!(!lab.started(b"qemu-system-x86_64\0-name\0vmlab:mylab/web\0-machine\0q35\0"));
        assert!(!lab.started(b""));
    }

    /// A host GPU's `qemu_binary` may have any name: its QEMU is known by
    /// `-name vmlab:<lab>/…` as the first option plus a `-machine` and the
    /// lab's QMP socket.
    #[test]
    fn a_renamed_qemu_binary_is_matched_by_its_argv_form() {
        let lab = LabIdentity::new("mylab", None);
        let qmp = qmp_arg("mylab");
        let gpu_qemu =
            format!("/opt/gpu/bin/qemu-nv\0-name\0vmlab:mylab/web\0-machine\0q35\0{qmp}");
        let gpu_qemu = gpu_qemu.as_bytes();
        assert!(lab.started(gpu_qemu));
        assert!(!LabIdentity::new("other", None).started(gpu_qemu));
        assert!(!LabIdentity::new("my", None).started(gpu_qemu));
        // No `-machine`: not our QEMU.
        assert!(!lab.started(format!("qemu-nv\0-name\0vmlab:mylab/web\0{qmp}").as_bytes()));
        // `-name` not first: not our argv.
        assert!(
            !lab.started(
                format!("tool\0-v\0-name\0vmlab:mylab/web\0-machine\0q35\0{qmp}").as_bytes()
            )
        );
        // The marker as a free argument, not `-name`'s value.
        assert!(!lab.started(format!("tool\0vmlab:mylab/web\0-machine\0q35\0{qmp}").as_bytes()));
        // No QMP socket under the lab's runtime directory (F5).
        assert!(!lab.started(b"qemu-nv\0-name\0vmlab:mylab/web\0-machine\0q35\0"));
    }

    /// The argvs vmlab composes for one lab's machines, with the lab's root.
    fn lab_argvs(lab: &str, root: &Path) -> Vec<(&'static str, String)> {
        let run = crate::paths::lab_runtime_dir(lab);
        let smb = crate::paths::lab_local_dir(root).join("smb");
        vec![
            (
                "qemu",
                format!(
                    "qemu-system-x86_64\0-name\0vmlab:{lab}/web\0-machine\0q35\0{}",
                    qmp_arg(lab)
                ),
            ),
            (
                "vmlab-hv",
                format!(
                    "/opt/vmlab-hv/bin/vmlab-hv\0--machine\0{0}/vms/web/machine.json\0\
                     --control\0{0}/vms/web/control.sock\0--paused\0",
                    run.display()
                ),
            ),
            (
                "swtpm",
                format!(
                    "swtpm\0socket\0--tpm2\0--tpmstate\0dir=/labs/state/tpm\0\
                     --ctrl\0type=unixio,path={}/vms/web/swtpm.sock\0--terminate\0",
                    run.display()
                ),
            ),
            (
                "virtiofsd",
                format!(
                    "/usr/libexec/virtiofsd\0--socket-path\0{}/vms/web/virtiofs0.sock\0\
                     --shared-dir\0/srv\0--cache\0auto\0",
                    run.display()
                ),
            ),
            (
                "smbd",
                format!(
                    "smbd\0-F\0--no-process-group\0-s\0{0}/smb.conf\0-l\0{0}\0",
                    smb.join("machines/web").display()
                ),
            ),
        ]
    }

    /// QEMU, vmlab-hv and the helpers a crashed daemon orphans are known by
    /// their executable and the option vmlab passes the lab's path in.
    #[test]
    fn helper_cmdline_matching() {
        let root = Path::new("/labs/mylab");
        let lab = LabIdentity::new("mylab", Some(root));
        for (what, argv) in lab_argvs("mylab", root) {
            assert!(lab.started(argv.as_bytes()), "{what}: {argv:?}");
        }

        // Another lab's processes are untouched.
        let other = LabIdentity::new("otherlab", Some(Path::new("/labs/otherlab")));
        for (what, argv) in lab_argvs("mylab", root) {
            assert!(!other.started(argv.as_bytes()), "{what}: {argv:?}");
        }

        // Without the lab's root its smbd is not known, the rest still are.
        let rootless = LabIdentity::new("mylab", None);
        for (what, argv) in lab_argvs("mylab", root) {
            assert_eq!(rootless.started(argv.as_bytes()), what != "smbd", "{what}");
        }

        // `--option=value` is the same option.
        let run = crate::paths::lab_runtime_dir("mylab");
        let vfsd = format!(
            "virtiofsd\0--socket-path={}/vms/web/v.sock\0",
            run.display()
        );
        assert!(lab.started(vfsd.as_bytes()));
    }

    /// F7: a process that only mentions a lab path in an argument — an
    /// editor, a pager, `tail`, `grep` — is not one vmlab started.
    #[test]
    fn processes_that_only_mention_a_lab_path_are_not_matched() {
        let root = Path::new("/labs/mylab");
        let lab = LabIdentity::new("mylab", Some(root));
        let run = crate::paths::lab_runtime_dir("mylab").display().to_string();
        let smb = crate::paths::lab_local_dir(root)
            .join("smb")
            .display()
            .to_string();
        let argvs = [
            format!("vim\0{smb}/smb.conf\0"),
            format!("/usr/bin/nvim\0{run}/vms/web/machine.json\0"),
            format!("tail\0-F\0{run}/vms/web/qemu.log\0"),
            format!("less\0{smb}/log.smbd\0"),
            format!("grep\0-r\0vmlab:mylab/\0{run}/\0"),
            "grep\0-name\0vmlab:mylab/web\0".to_string(),
            format!("find\0{run}\0-name\0vmlab:mylab/web\0"),
            format!("bash\0-c\0cat {run}/vms/web/swtpm.sock\0"),
            format!("socat\0-\0UNIX-CONNECT:{run}/vms/web/control.sock\0"),
            // Our helper names with the path in an option vmlab never uses.
            format!("swtpm\0socket\0--tpmstate\0dir={run}/tpm\0"),
            format!("swtpm\0ioctl\0--unix\0{run}/vms/web/swtpm.sock\0"),
            format!("virtiofsd\0--shared-dir\0{run}/share\0"),
            format!("smbd\0-l\0{smb}/\0"),
            format!("vmlab-hv\0--probe\0{run}/\0"),
            format!("qemu-img\0info\0{run}/vms/web/disk.qcow2\0"),
        ];
        for argv in &argvs {
            assert!(!lab.started(argv.as_bytes()), "{argv:?}");
        }
    }

    /// The reap picks its pids from a process table, so the selection is
    /// tested on a fake one; no test signals a real process.
    #[test]
    fn lab_orphans_picks_only_the_labs_vmlab_processes() {
        let root = Path::new("/labs/mylab");
        let run = crate::paths::lab_runtime_dir("mylab").display().to_string();
        let mut table: Vec<(i32, Vec<u8>)> = lab_argvs("mylab", root)
            .into_iter()
            .zip(100..)
            .map(|((_, argv), pid)| (pid, argv.into_bytes()))
            .collect();
        table.extend(
            lab_argvs("otherlab", Path::new("/labs/otherlab"))
                .into_iter()
                .zip(200..)
                .map(|((_, argv), pid)| (pid, argv.into_bytes())),
        );
        table.push((
            300,
            format!("vim\0{run}/vms/web/machine.json\0").into_bytes(),
        ));
        table.push((
            301,
            format!("tail\0-f\0{run}/vms/web/qemu.log\0").into_bytes(),
        ));
        table.push((302, Vec::new())); // a kernel thread's empty cmdline

        let picked = lab_orphans(&table, &LabIdentity::new("mylab", Some(root)));
        assert_eq!(picked, vec![100, 101, 102, 103, 104]);
        assert!(lab_orphans(&table, &LabIdentity::new("some-other-lab", None)).is_empty());
    }

    /// Issue #2507: the start of lab `demo-b` beside a running `demo` (two
    /// instances of one lab file) takes no process of `demo`, nor vmlabd or a
    /// lab daemon, whose argv names the lab too. With long names the runtime
    /// directories are hashed, and still told apart.
    #[test]
    fn a_lab_start_takes_no_process_of_another_instance() {
        let long_a = format!("{}-a", "x".repeat(55));
        let long_b = format!("{}-b", "x".repeat(55));
        for (a, b) in [("demo", "demo-b"), ("demo-b", "demo"), (&*long_a, &*long_b)] {
            let (root_a, root_b) = (Path::new("/src/demo"), Path::new("/src/demo-b"));
            let mut table: Vec<(i32, Vec<u8>)> = lab_argvs(a, root_a)
                .into_iter()
                .zip(100..)
                .map(|((_, argv), pid)| (pid, argv.into_bytes()))
                .collect();
            let first_b = 200;
            table.extend(
                lab_argvs(b, root_b)
                    .into_iter()
                    .zip(first_b..)
                    .map(|((_, argv), pid)| (pid, argv.into_bytes())),
            );
            for (pid, lab, root) in [(300, a, root_a), (301, b, root_b)] {
                table.push((
                    pid,
                    format!(
                        "/usr/bin/vmlab\0__labd\0--lab\0{lab}\0--root\0{}\0",
                        root.display()
                    )
                    .into_bytes(),
                ));
            }
            table.push((302, b"/usr/bin/vmlab\0__supervisord\0".to_vec()));

            let of_b: Vec<i32> = (first_b..).take(lab_argvs(b, root_b).len()).collect();
            assert_eq!(
                lab_orphans(&table, &LabIdentity::new(b, Some(root_b))),
                of_b,
                "{b} beside {a}"
            );
            let of_a: Vec<i32> = (100..).take(lab_argvs(a, root_a).len()).collect();
            assert_eq!(
                lab_orphans(&table, &LabIdentity::new(a, Some(root_a))),
                of_a,
                "{a} beside {b}"
            );
        }
    }

    /// Two instances run from one directory share its smb state directory,
    /// so an smbd there cannot be told to be one lab's: the supervisor reaps
    /// such a lab without its root, which takes no smbd at all.
    #[test]
    fn without_its_root_a_reap_takes_no_smbd() {
        let root = Path::new("/src/demo");
        let table: Vec<(i32, Vec<u8>)> = lab_argvs("demo", root)
            .into_iter()
            .chain(lab_argvs("demo-b", root))
            .zip(100..)
            .map(|((_, argv), pid)| (pid, argv.into_bytes()))
            .collect();
        let picked = lab_orphans(&table, &LabIdentity::new("demo-b", None));
        assert!(!picked.is_empty());
        for pid in picked {
            let argv = &table.iter().find(|(p, _)| *p == pid).unwrap().1;
            assert!(
                !argv.starts_with(b"smbd"),
                "{}",
                String::from_utf8_lossy(argv)
            );
            assert!(LabIdentity::new("demo-b", None).started(argv));
            assert!(!LabIdentity::new("demo", None).started(argv));
        }
    }

    /// An smbd answers SIGTERM by signalling its process group, so a reap
    /// never asks one with SIGTERM: it is killed. Everything else is asked.
    #[test]
    fn a_reap_kills_an_smbd_rather_than_asking_it() {
        let root = Path::new("/labs/mylab");
        for (what, argv) in lab_argvs("mylab", root) {
            let expected = if what == "smbd" {
                Signal::SIGKILL
            } else {
                Signal::SIGTERM
            };
            assert_eq!(
                reap_signal(argv.as_bytes(), Signal::SIGTERM),
                expected,
                "{what}"
            );
            assert_eq!(
                reap_signal(argv.as_bytes(), Signal::SIGKILL),
                Signal::SIGKILL
            );
        }
    }

    /// F5: the lab name is unique only inside one environment. A QEMU of a
    /// lab of the same name in another vmlab environment (another
    /// `XDG_RUNTIME_DIR`) has its QMP and serial sockets under that
    /// environment's runtime directory, and is not this lab's orphan.
    #[test]
    fn a_qemu_of_another_runtime_directory_is_not_an_orphan() {
        let other =
            crate::paths::lab_runtime_dir_in(Path::new("/run/user/elsewhere/vmlab"), "demo");
        let other = other.display();
        let table = vec![
            (
                400,
                format!(
                    "qemu-system-x86_64\0-name\0vmlab:demo/a\0-machine\0q35\0\
                     -qmp\0unix:{other}/vms/a/qmp.sock,server=on,wait=off\0\
                     -chardev\0socket,id=vagent0,path={other}/vms/a/agent.sock,server=on,wait=off\0"
                )
                .into_bytes(),
            ),
            (
                401,
                format!(
                    "/opt/gpu/bin/qemu-nv\0-name\0vmlab:demo/a\0-machine\0q35\0\
                     -qmp\0unix:{other}/vms/a/qmp.sock,server=on,wait=off\0"
                )
                .into_bytes(),
            ),
        ];
        assert!(lab_orphans(&table, &LabIdentity::new("demo", None)).is_empty());
    }

    /// A reap asks first and kills what still runs after the wait: an orphan
    /// that ignores SIGTERM does not outlive it. The wait is zero here, so
    /// the test waits on no clock.
    #[tokio::test]
    async fn a_reap_kills_what_does_not_end_when_asked() {
        use std::os::unix::process::ExitStatusExt;
        use tokio::io::AsyncReadExt;

        let runtime = tempfile::tempdir().unwrap();
        let lab = "reap-deaf";
        let qmp = crate::paths::lab_runtime_dir_in(runtime.path(), lab).join("a/qmp.sock");
        let mut orphan = Command::new("bash")
            .args([
                "-c",
                "set -eu; exec -a qemu-system-x86_64 bash -c \
                 'set -eu; trap \"\" TERM; printf R; read -r line' -- \"$@\"",
                "--",
                "-name",
                &format!("vmlab:{lab}/a"),
                "-machine",
                "virt",
                "-qmp",
                &format!("unix:{}", qmp.display()),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        assert_eq!(orphan.stdout.take().unwrap().read_u8().await.unwrap(), b'R');

        let identity = LabIdentity::in_runtime(lab, None, runtime.path());
        let ended = reap_orphans(lab, &identity, std::time::Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(
            ended,
            vec![EndedGuest {
                name: "a".into(),
                reason: "it ran with no lab daemon; it was asked to end (SIGTERM), still ran 0s \
                         later and was killed (SIGKILL)"
                    .into(),
            }]
        );
        assert_eq!(
            orphan.wait().await.unwrap().signal(),
            Some(nix::libc::SIGKILL)
        );
    }

    /// A reap names the guest each hypervisor runs, and no guest for a
    /// helper.
    #[test]
    fn a_reaped_hypervisor_names_its_guest() {
        let runtime = Path::new("/run/user/1000/vmlab");
        let identity = LabIdentity::in_runtime("demo", None, runtime);
        let run = crate::paths::lab_runtime_dir_in(runtime, "demo");
        let run = run.display();
        let qemu = format!(
            "qemu-system-x86_64\0-name\0vmlab:demo/web,debug-threads=on\0-machine\0q35\0\
             -qmp\0unix:{run}/vms/web/qmp.sock,server=on,wait=off\0"
        );
        let hv = format!(
            "/usr/lib/vmlab/vmlab-hv\0--machine\0{run}/containers/db/machine.json\0\
             --control\0{run}/containers/db/control.sock\0--paused\0"
        );
        let tpm = format!("swtpm\0socket\0--ctrl\0type=unixio,path={run}/vms/web/swtpm.sock\0");
        for (cmdline, guest) in [(qemu, Some("web")), (hv, Some("db")), (tpm, None)] {
            assert!(identity.started(cmdline.as_bytes()), "{cmdline}");
            assert_eq!(identity.guest(cmdline.as_bytes()).as_deref(), guest);
        }
    }

    /// `lab move` only refuses, so it still counts a process that mentions
    /// the lab's paths.
    #[test]
    fn lab_move_counts_any_mention() {
        let markers = ["/labs/mylab/.vmlab/".to_string()];
        assert!(cmdline_mentions(
            b"vim\0/labs/mylab/.vmlab/disk.qcow2\0",
            &markers
        ));
        assert!(cmdline_mentions(
            b"qemu\0-drive\0file=/labs/mylab/.vmlab/d\0",
            &markers
        ));
        assert!(!cmdline_mentions(b"vim\0/labs/other/.vmlab/d\0", &markers));
    }
}
