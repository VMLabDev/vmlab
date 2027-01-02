//! Supervisor control (`vmlab daemon ...`) and the auto-start path every
//! other verb uses to reach the daemons (PRD §3, §12).

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use tokio::process::{Child, Command};
use tokio::time::Instant;

use crate::paths::RuntimeOfSupervisor;
use crate::proto::client::{LabClient, SupClient};
use crate::proto::server::SocketGuard;
use crate::proto::{LabRequest, ProtoError, SupRequest};
use crate::supervisor::StartedBy;

/// A daemon failure as an `anyhow` error that still carries its code, so
/// [`crate::cli::run`] can pick an exit code a script can branch on.
pub fn remote(e: ProtoError) -> anyhow::Error {
    anyhow::Error::new(crate::proto::CommandError::from(e))
}

/// Make a CLI-supplied path absolute against the cwd.
///
/// A relative path means "beside me" to whoever typed it, and no daemon is
/// standing where they are — each would resolve the same string against its
/// own working directory.
pub fn abs_path(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Ok(std::env::current_dir()?.join(path))
}

/// Connect to the supervisor, auto-starting it if needed (PRD §3: one per
/// user, auto-started by the CLI).
pub async fn ensure_supervisor() -> Result<SupClient> {
    let sock = crate::paths::supervisor_socket();
    if let Some(client) = existing_supervisor(&sock).await? {
        return Ok(client);
    }

    // The supervisor does not start on a host config that does not load.
    // Say why here, at once, and not after the wait for a process that has
    // exited.
    crate::config::host::HostConfig::load_default()
        .context("the host config is unreadable, and vmlabd does not start on it")?;

    start_supervisor(&sock).await
}

/// Start the supervisor. This is the one way: each command, the unit
/// `vmlab-daemon.service` and `vmlab server pair` come here. Many can do so at
/// the same time. Each starts a supervisor, the lock beside the socket lets one
/// of them live, and all wait for that one.
async fn start_supervisor(sock: &Path) -> Result<SupClient> {
    // A busy host, as at its start, can need long.
    let last = Instant::now() + EXISTING_WAIT;
    let mut scoped = true;
    let mut again = 0;
    let mut child = match start_through_systemd(last).await {
        true => None,
        false => Some(launch(&mut scoped)?),
    };
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if let Ok(client) = SupClient::connect(sock).await {
            match tokio::time::timeout_at(last, client.send(SupRequest::Ping {})).await {
                Ok(Ok(_)) => {
                    // The one that won can be of another vmlab.
                    let version = client.send(SupRequest::Version {});
                    let answer = tokio::time::timeout_at(last, version).await;
                    same_build("the running vmlabd", answer.ok().and_then(Result::ok))?;
                    return Ok(client);
                }
                Ok(Err(_)) => {}
                Err(_) => break,
            }
        }
        let status = match &mut child {
            Some(child) => child.try_wait().context("checking on vmlabd")?,
            None => None,
        };
        if let Some(status) = status {
            child = None;
            tracing::debug!(%status, scoped, "vmlabd exited before it served");
            let lost = i32::from(crate::proto::ErrorCode::Conflict.exit_code());
            if status.code() != Some(lost) {
                // `systemd-run` itself fails where no systemd runs for the
                // account. A second failure is that of the supervisor.
                if !scoped {
                    break;
                }
                scoped = false;
                child = Some(launch(&mut scoped)?);
            }
        }
        if child.is_none() && !SocketGuard::is_held(sock) {
            // The one that won is gone again, as at a `vmlab daemon stop`.
            again += 1;
            child = Some(launch(&mut scoped)?);
        }
        if again > MOST_TRIES || Instant::now() >= last {
            break;
        }
    }
    bail!(
        "supervisor did not come up — check {}",
        crate::paths::state_dir().join("vmlabd.log").display()
    )
}

/// In WSL the `/init` of a shell stays as long as a program that was started from
/// the shell, and keeps the distribution running (H4 of
/// `docs/plans/windows-install/DESIGN.md`). So there the systemd of the user runs
/// `vmlab daemon start`, as the unit does. `false` where that is not needed, or did
/// not work, as in a distribution without systemd.
async fn start_through_systemd(last: Instant) -> bool {
    let is_needed = crate::wsl::is_wsl()
        && !super::daemon_unit::is_in_a_service()
        && crate::paths::runtime_of_supervisor() != RuntimeOfSupervisor::BelowTmp;
    let Ok(exe) = crate::paths::vmlab_exe() else {
        return false;
    };
    if !is_needed {
        return false;
    }
    let status = service_command(&exe, std::env::vars_os()).status();
    let status = tokio::time::timeout_at(last, status).await;
    let is_started = matches!(&status, Ok(Ok(status)) if status.success());
    if !is_started {
        tracing::debug!(?status, "systemd did not start vmlabd");
    }
    is_started
}

/// The program gets the environment of this one. Names and values that systemd
/// does not take are left out.
fn service_command(
    exe: &Path,
    variables: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Command {
    let is_name = |name: &str| {
        let good = |c: char| c.is_ascii_alphanumeric() || c == '_';
        !name.is_empty() && name.chars().all(good) && !name.starts_with(|c: char| c.is_numeric())
    };
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--quiet", "--collect", "--wait"]);
    for (name, value) in variables {
        if let (Some(name), Some(value)) = (name.to_str(), value.to_str())
            && is_name(name)
            && !value.contains(char::is_control)
        {
            // Without the value, which would be in the list of processes.
            command.arg(format!("--setenv={name}"));
        }
    }
    command.arg("--").arg(exe).args(["daemon", "start"]);
    if let RuntimeOfSupervisor::Session(dir) = crate::paths::runtime_of_supervisor() {
        command.env("XDG_RUNTIME_DIR", dir);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command.stderr(Stdio::null());
    command
}

/// Spawn a supervisor in a scope of its own, or without one where there is no
/// `systemd-run`.
fn launch(scoped: &mut bool) -> Result<Child> {
    match spawn_supervisor(*scoped) {
        Err(err)
            if *scoped
                && err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
        {
            *scoped = false;
            spawn_supervisor(false).context("spawning vmlabd")
        }
        result => result.context("spawning vmlabd"),
    }
}

/// How often a start that lost to another one begins again.
const MOST_TRIES: u32 = 10;

const EXISTING_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

struct SupervisorWait<F> {
    notice: Instant,
    waiting_shown: bool,
    report: F,
}

impl<F: FnMut(&str)> SupervisorWait<F> {
    fn new(report: F) -> Self {
        Self {
            notice: Instant::now() + SHUTDOWN_NOTICE,
            waiting_shown: false,
            report,
        }
    }

    // Keep protocol errors separate so a ping Conflict can signal shutdown.
    async fn send(
        &mut self,
        client: &SupClient,
        request: SupRequest,
        deadline: Instant,
    ) -> Result<Result<serde_json::Value, ProtoError>> {
        use crate::proto::WireRequest;

        let cmd = request.cmd();
        let reply = tokio::time::timeout_at(deadline, client.send(request));
        tokio::pin!(reply);
        tokio::select! {
            result = &mut reply => result,
            _ = tokio::time::sleep_until(self.notice), if !self.waiting_shown => {
                (self.report)(&format!("waiting for vmlabd to answer {cmd}"));
                self.waiting_shown = true;
                reply.await
            }
        }
        .with_context(|| {
            format!(
                "vmlabd did not answer {cmd} within {}s — check {}",
                EXISTING_WAIT.as_secs(),
                crate::paths::state_dir().join("vmlabd.log").display()
            )
        })
    }
}

/// During teardown the supervisor keeps serving and rejects ping with
/// Conflict. Only that reply warrants waiting for a potentially long stop.
async fn existing_supervisor(sock: &Path) -> Result<Option<SupClient>> {
    probe_supervisor(sock, |line| eprintln!("{line}")).await
}

async fn probe_supervisor(sock: &Path, report: impl FnMut(&str)) -> Result<Option<SupClient>> {
    let mut wait = SupervisorWait::new(report);
    let mut stopping_shown = false;
    let log = crate::paths::state_dir().join("vmlabd.log");
    'connect: while let Ok(client) = SupClient::connect(sock).await {
        let deadline = Instant::now() + EXISTING_WAIT;
        for request in [SupRequest::Ping {}, SupRequest::Version {}] {
            let ping = matches!(request, SupRequest::Ping {});
            let answer = wait.send(&client, request, deadline).await?;
            if !ping {
                same_build("the running vmlabd", answer.ok())?;
            } else if let Err(e) = answer {
                if e.code() != crate::proto::ErrorCode::Conflict {
                    return Err(remote(e))
                        .with_context(|| format!("vmlabd ping failed — check {}", log.display()));
                }
                if !stopping_shown && Instant::now() >= wait.notice {
                    (wait.report)("vmlabd is stopping its labs' machines; waiting for it to exit");
                    stopping_shown = true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue 'connect;
            }
        }
        return Ok(Some(client));
    }
    Ok(None)
}

/// When `vmlab daemon stop` says it is still waiting: the supervisor releases
/// its labs one after the other, each stopping its guests.
const SHUTDOWN_NOTICE: std::time::Duration = std::time::Duration::from_secs(10);

/// Wait until nothing is listening on the supervisor socket.
///
/// No deadline of its own, as `vmlab down` has none: the supervisor bounds
/// each lab's release by the stop wait that lab's daemon reports and kills
/// what outlives it, so a fixed wait here could only call a teardown still
/// in order a failure.
pub(super) async fn wait_supervisor_gone(sock: &std::path::Path) {
    let notice = std::time::Instant::now() + SHUTDOWN_NOTICE;
    let mut noticed = false;
    while SupClient::connect(sock).await.is_ok() {
        if !noticed && std::time::Instant::now() >= notice {
            eprintln!("vmlabd is stopping its labs' machines; waiting for it to exit");
            noticed = true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Stop the supervisor and its labs. `false` when none runs.
async fn stop_supervisor() -> bool {
    let sock = crate::paths::supervisor_socket();
    let Ok(client) = SupClient::connect(&sock).await else {
        return false;
    };
    let _ = client.send(SupRequest::Shutdown {}).await;
    // The reply comes before the teardown, so "stopped" waits for the process
    // to be gone.
    wait_supervisor_gone(&sock).await;
    true
}

/// What started the supervisor that answers, in words. `None` for one of an
/// older build, which does not know.
async fn started_by(client: &SupClient) -> Option<&'static str> {
    let answer = client.send(SupRequest::StartedBy {}).await.ok()?;
    Some(match serde_json::from_value(answer).ok()? {
        StartedBy::Unit => "its systemd unit",
        StartedBy::Command => "a command",
    })
}

/// The lines of `vmlab doctor` about the supervisor. It starts none.
pub(super) async fn start_report() -> Vec<String> {
    let client = SupClient::connect(&crate::paths::supervisor_socket()).await;
    let daemon = match &client {
        Err(_) => "does not run. The next command starts it".to_owned(),
        Ok(client) => {
            let wait = std::time::Duration::from_secs(5);
            match tokio::time::timeout(wait, started_by(client)).await {
                Ok(Some(by)) => format!("runs, started by {by}"),
                Ok(None) => "runs".to_owned(),
                Err(_) => "runs and does not answer".to_owned(),
            }
        }
    };
    vec![
        format!("vmlabd {daemon}"),
        format!(
            "vmlabd starts with the machine: {}",
            super::daemon_unit::at_boot()
        ),
    ]
}

fn spawn_supervisor(scoped: bool) -> Result<Child> {
    // The supervisor + lab daemons live in the `vmlab` binary; resolve that
    // rather than assuming the current executable is it.
    let exe = crate::paths::vmlab_exe()?;
    crate::paths::ensure_dir(&crate::paths::state_dir())?;
    let log_path = crate::paths::state_dir().join("vmlabd.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("opening {}", log_path.display()))?;
    let log_err = log.try_clone()?;
    let runtime = crate::paths::runtime_of_supervisor();
    let mut command = supervisor_command(&exe, log, log_err, scoped, &runtime);
    if super::daemon_unit::runs_this_process() {
        command.arg("--by-unit");
    }
    Ok(command.spawn()?)
}

/// The supervisor's spawn, minus the binary's own location.
///
/// Deliberately *not* `process_group(0)`: the supervisor's first act is
/// [`crate::supervisor::start_session`], and `setsid` refuses a process-group
/// leader. Its own session is what lets it — and the lab daemons it spawns,
/// which inherit that session — outlive the terminal the CLI ran in.
/// A transient scope also lets the process tree outlive the starter's
/// cgroup. Scope mode preserves the caller's environment and working directory.
///
/// `systemd-run` finds the systemd of the account with XDG_RUNTIME_DIR, also
/// from a shell of `su` or `sudo`. A supervisor below /tmp must not get it.
fn supervisor_command(
    exe: &Path,
    log: std::fs::File,
    log_err: std::fs::File,
    scoped: bool,
    runtime: &RuntimeOfSupervisor,
) -> Command {
    let below_tmp = *runtime == RuntimeOfSupervisor::BelowTmp;
    let mut cmd = if scoped {
        let mut cmd = Command::new("systemd-run");
        cmd.args([
            "--user",
            "--scope",
            "--quiet",
            "--description=vmlab supervisor",
        ]);
        // Argument expansion in scope mode arrived with this option in v254.
        // Ordinary paths also work with older systemd releases.
        if exe.as_os_str().as_encoded_bytes().contains(&b'$') {
            cmd.arg("--expand-environment=no");
        }
        cmd.arg("--");
        if below_tmp {
            cmd.args(["env", "-u", "XDG_RUNTIME_DIR"]);
        }
        cmd.arg(exe);
        cmd
    } else {
        Command::new(exe)
    };
    let session = match runtime {
        RuntimeOfSupervisor::Inherited => None,
        RuntimeOfSupervisor::Session(dir) => Some(dir.clone()),
        RuntimeOfSupervisor::BelowTmp if scoped => crate::paths::session_runtime_dir(),
        RuntimeOfSupervisor::BelowTmp => None,
    };
    if let Some(dir) = session {
        cmd.env("XDG_RUNTIME_DIR", dir);
    }
    cmd.arg("__supervisord");
    if below_tmp {
        cmd.arg("--below-tmp");
    }
    cmd.stdin(Stdio::null()).stdout(log).stderr(log_err);
    cmd
}

/// Connect to a lab's daemon, starting the supervisor and lab daemon as
/// needed. Lab-scoped CLI verbs go through here, then talk to the lab
/// daemon directly (PRD §3: no proxying in the hot path).
pub async fn ensure_lab_daemon(name: &str, root: &std::path::Path) -> Result<LabClient> {
    let supervisor = ensure_supervisor().await?;
    let resp = supervisor
        .send(SupRequest::LabEnsure {
            name: name.to_string(),
            root: root.to_path_buf(),
        })
        .await
        .map_err(remote)
        .context("starting lab daemon")?;
    let sock = PathBuf::from(
        resp["socket"]
            .as_str()
            .context("malformed lab.ensure response")?,
    );
    print_ended_guests(name, &resp);
    let client = LabClient::connect(&sock).await?;
    same_build(
        &format!("lab \"{name}\"'s daemon"),
        client.send(LabRequest::Version {}).await.ok(),
    )?;
    Ok(client)
}

/// Print a line, on stderr, for each orphaned guest the supervisor says it
/// ended while it ensured or restarted `name`'s daemon (`ended` of the
/// `lab.ensure` and `lab.restart` replies): nothing else tells the user that
/// guests of the lab were ended (docs/reviews/lab-lifecycle-2.md F16).
pub(super) fn print_ended_guests(name: &str, reply: &serde_json::Value) {
    for line in ended_guest_lines(name, reply) {
        eprintln!("{line}");
    }
}

fn ended_guest_lines(name: &str, reply: &serde_json::Value) -> Vec<String> {
    let ended: Vec<crate::qemu::process::EndedGuest> = reply
        .get("ended")
        .cloned()
        .and_then(|ended| serde_json::from_value(ended).ok())
        .unwrap_or_default();
    ended
        .iter()
        .map(|guest| {
            format!(
                "lab \"{name}\": {}",
                crate::qemu::process::ended_guest_line(guest)
            )
        })
        .collect()
}

/// Refuse a daemon of another build than this binary (`crate::version`):
/// `answer` is what it said to `version`, or `None` where it could not say.
/// The daemons outlive the `vmlab` that started them, so a vmlab installed
/// over a running one meets daemons of the build before — which answered
/// with a `vmlab.wcl` digest that "changed" rather than with the real
/// difference, until this named it.
fn same_build(what: &str, answer: Option<serde_json::Value>) -> Result<()> {
    let theirs = answer.as_ref().and_then(|v| v.as_str());
    match crate::version::mismatch(what, crate::version::BUILD, theirs) {
        Some(why) => bail!(why),
        None => Ok(()),
    }
}

/// Refuse when `name` is registered from a root other than `root` — the same
/// conflict `lab.ensure` answers with (ADR-0011).
///
/// For the verbs that reach a cwd lab's daemon without going through
/// `lab.ensure` (`status`, `down`, `destroy`): a lab daemon's socket is keyed
/// by name, so without this a second checkout declaring the same name would
/// read, stop or destroy the first one's lab as if it were its own. No
/// supervisor running does not mean nothing is registered: a lab daemon
/// outlives a supervisor that crashed or was killed, so the registry the
/// supervisor persisted (`labs.json`) is read instead, as the next supervisor
/// would adopt it.
pub async fn check_registration(name: &str, root: &Path) -> Result<()> {
    check_registration_at(name, root, &crate::paths::supervisor_socket(), |line| {
        eprintln!("{line}")
    })
    .await
}

async fn check_registration_at(
    name: &str,
    root: &Path,
    sock: &Path,
    report: impl FnMut(&str),
) -> Result<()> {
    use crate::supervisor::registry::{LabEntry, Registry};
    let labs: Vec<LabEntry> = match SupClient::connect(sock).await {
        Ok(supervisor) => {
            let deadline = Instant::now() + EXISTING_WAIT;
            let labs = SupervisorWait::new(report)
                .send(&supervisor, SupRequest::Status {}, deadline)
                .await?
                .map_err(remote)?;
            serde_json::from_value(labs)
                .context("the supervisor reported a registry vmlab cannot read")?
        }
        // Unreadable is not empty: the name may be registered from
        // another root, and this verb would then act on that lab.
        Err(_) => Registry::load()
            .context("cannot tell whether this lab's name is registered elsewhere")?
            .labs()
            .to_vec(),
    };
    let root = crate::paths::canonical_root(root).unwrap_or_else(|_| root.to_path_buf());
    match labs.iter().find(|entry| entry.name == name) {
        Some(entry) => entry.claims(name, &root).map_err(anyhow::Error::new),
        None => Ok(()),
    }
}

/// [`try_lab_daemon`] for the lab in the current directory: `None` when its
/// daemon is not running, and the ADR-0011 conflict when the name is
/// registered from another root (see [`check_registration`]).
pub async fn try_own_lab_daemon(name: &str, root: &Path) -> Result<Option<LabClient>> {
    check_registration(name, root).await?;
    try_lab_daemon(name).await
}

/// Connect to a lab daemon only if it is already running: `None` when it is
/// not, and a refusal when one is running but is another build than this
/// `vmlab` (see [`same_build`]).
pub async fn try_lab_daemon(name: &str) -> Result<Option<LabClient>> {
    let sock = crate::paths::lab_socket(name);
    let Ok(client) = LabClient::connect(&sock).await else {
        return Ok(None);
    };
    if client.send(LabRequest::Ping {}).await.is_err() {
        return Ok(None);
    }
    same_build(
        &format!("lab \"{name}\"'s daemon"),
        client.send(LabRequest::Version {}).await.ok(),
    )?;
    Ok(Some(client))
}

/// `vmlab fastpath` — which network fast-path tier the supervisor selected
/// (PRD §9.1's substitutable backend) and why faster tiers were skipped.
/// Auto-starts the supervisor like every other verb: the answer is the
/// probe result of the daemon that will carry the traffic.
pub fn cmd_fastpath() -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let client = ensure_supervisor().await?;
        let v = client
            .send(SupRequest::FastPath {})
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        println!(
            "network fast path: {} (mode {})",
            v["tier"].as_str().unwrap_or("?"),
            v["mode"].as_str().unwrap_or("?"),
        );
        if let Some(reasons) = v["reasons"].as_object() {
            for (tier, reason) in reasons {
                println!("  {tier} unavailable: {}", reason.as_str().unwrap_or("?"));
            }
        }
        Ok(())
    })
}

#[derive(clap::Subcommand)]
pub enum DaemonCmd {
    /// Start the supervisor (normally automatic)
    Start,
    /// Stop the supervisor and all lab daemons
    Stop,
    /// Show supervisor status and lab daemons
    Status,
}

pub fn cmd_daemon(cmd: DaemonCmd) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        match cmd {
            DaemonCmd::Start => {
                ensure_supervisor().await?;
                println!(
                    "vmlabd running at {}",
                    crate::paths::supervisor_socket().display()
                );
                Ok(())
            }
            DaemonCmd::Stop => {
                println!(
                    "{}",
                    match stop_supervisor().await {
                        true => "vmlabd stopped",
                        false => "vmlabd is not running",
                    }
                );
                Ok(())
            }
            DaemonCmd::Status => {
                let sock = crate::paths::supervisor_socket();
                match SupClient::connect(&sock).await {
                    Ok(client) => {
                        let version = client
                            .send(SupRequest::Version {})
                            .await
                            .map_err(|e| anyhow::anyhow!("{e}"))?;
                        let labs = client
                            .send(SupRequest::Status {})
                            .await
                            .map_err(|e| anyhow::anyhow!("{e}"))?;
                        println!(
                            "vmlabd {} at {}",
                            version.as_str().unwrap_or("?"),
                            sock.display()
                        );
                        if let Some(by) = started_by(&client).await {
                            println!("started by {by}");
                        }
                        println!("starts with the machine: {}", super::daemon_unit::at_boot());
                        if let Ok(fp) = client.send(SupRequest::FastPath {}).await {
                            println!("network fast path: {}", fp["tier"].as_str().unwrap_or("?"));
                        }
                        let entries = labs.as_array().cloned().unwrap_or_default();
                        if entries.is_empty() {
                            println!("no lab daemons");
                        } else {
                            for l in entries {
                                println!(
                                    "  {} [{}] pid {} root {}",
                                    l["name"].as_str().unwrap_or("?"),
                                    l["state"].as_str().unwrap_or("?"),
                                    l["pid"],
                                    l["root"].as_str().unwrap_or("?"),
                                );
                            }
                        }
                        Ok(())
                    }
                    Err(_) => {
                        println!("vmlabd is not running");
                        println!("starts with the machine: {}", super::daemon_unit::at_boot());
                        Ok(())
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    // Pause only between receiving the request and writing its reply. Sleep
    // lets the CLI process the notice timer before the fake daemon wakes up.
    async fn delay_reply() {
        tokio::time::pause();
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        tokio::time::resume();
    }

    #[tokio::test]
    async fn silent_supervisor_bounds_registration() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let mut notices = Vec::new();
        let check = check_registration_at("lab", dir.path(), &sock, |line| {
            notices.push(line.to_owned())
        });
        let silent = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut lines = BufReader::new(stream).lines();
            let line = lines.next_line().await.unwrap().unwrap();
            let crate::proto::Message::Req { cmd, .. } = serde_json::from_str(&line).unwrap()
            else {
                panic!("expected status");
            };
            assert_eq!(cmd, "status");
            tokio::time::pause();
            tokio::time::sleep(EXISTING_WAIT * 2).await;
            panic!("silent supervisor blocked registration");
        };
        let began = Instant::now();
        let error = tokio::select! {
            result = check => result.unwrap_err().to_string(),
            () = silent => unreachable!(),
        };
        assert!(began.elapsed() >= EXISTING_WAIT);
        assert!(
            error.contains("did not answer status within 60s"),
            "{error}"
        );
        assert!(error.contains("vmlabd.log"), "{error}");
        assert_eq!(notices, ["waiting for vmlabd to answer status"]);
    }

    #[tokio::test]
    async fn slow_ping_and_version_still_allow_lab_release() {
        use crate::proto::Message;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let daemon = async {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            for (expected, value) in [
                ("ping", json!("pong")),
                ("version", json!(crate::version::BUILD)),
                ("lab.release", json!(true)),
            ] {
                let line = lines.next_line().await.unwrap().unwrap();
                let Message::Req { id, cmd, .. } = serde_json::from_str(&line).unwrap() else {
                    panic!("expected {expected}");
                };
                assert_eq!(cmd, expected);
                if cmd != "lab.release" {
                    delay_reply().await;
                }
                let reply = Message::Resp {
                    id,
                    ok: Some(value),
                    err: None,
                    code: None,
                };
                let line = serde_json::to_string(&reply).unwrap() + "\n";
                write.write_all(line.as_bytes()).await.unwrap();
            }
        };
        let mut notices = Vec::new();
        let teardown = async {
            let client = probe_supervisor(&sock, |line| notices.push(line.to_owned()))
                .await
                .unwrap()
                .unwrap();
            client
                .send(SupRequest::LabRelease { name: "lab".into() })
                .await
                .unwrap();
        };
        tokio::join!(daemon, teardown);
        assert_eq!(notices, ["waiting for vmlabd to answer ping"]);
    }

    #[tokio::test]
    async fn silent_supervisor_has_a_ping_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let probe = existing_supervisor(&sock);
        tokio::pin!(probe);
        // Let real socket I/O finish before allowing virtual time to advance.
        let receive_ping = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut lines = BufReader::new(stream).lines();
            assert!(lines.next_line().await.unwrap().is_some());
            lines
        };
        let _peer = tokio::select! {
            _ = &mut probe => panic!("probe finished without a reply"),
            peer = receive_ping => peer,
        };
        tokio::time::pause();
        let began = tokio::time::Instant::now();
        let result = tokio::time::timeout(EXISTING_WAIT * 2, probe)
            .await
            .expect("silent listener blocked the CLI");
        assert!(began.elapsed() >= std::time::Duration::from_secs(59));
        let error = result.err().expect("expected a ping timeout").to_string();
        assert!(error.contains("did not answer ping"), "{error}");
        assert!(error.contains("vmlabd.log"), "{error}");
    }

    #[tokio::test]
    async fn disconnected_ping_is_not_a_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let disconnect = async {
            let (stream, _) = listener.accept().await.unwrap();
            BufReader::new(stream)
                .lines()
                .next_line()
                .await
                .unwrap()
                .unwrap();
        };
        let probe = tokio::time::timeout(EXISTING_WAIT, existing_supervisor(&sock));
        let ((), result) = tokio::join!(disconnect, probe);
        let error = result.unwrap().err().expect("expected a ping failure");
        assert!(error.to_string().contains("ping failed"), "{error}");
    }

    #[tokio::test]
    async fn supervisor_conflict_waits_for_exit() {
        assert!(conflict_notices(false).await.is_empty());
    }

    #[tokio::test]
    async fn late_conflict_reports_wait_and_shutdown_once_each() {
        assert_eq!(
            conflict_notices(true).await,
            [
                "waiting for vmlabd to answer ping",
                "vmlabd is stopping its labs' machines; waiting for it to exit",
            ]
        );
    }

    async fn conflict_notices(slow: bool) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let shutdown = async move {
            use crate::proto::Message;

            // A second ping proves the client waited and reconnected.
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let Message::Req { id, cmd, .. } = serde_json::from_str(&line).unwrap() else {
                    panic!("expected a ping");
                };
                assert_eq!(cmd, "ping");
                if slow {
                    delay_reply().await;
                }
                let reply = Message::Resp {
                    id,
                    ok: None,
                    err: Some("vmlabd is shutting down".into()),
                    code: Some(crate::proto::ErrorCode::Conflict),
                };
                let line = serde_json::to_string(&reply).unwrap() + "\n";
                stream.write_all(line.as_bytes()).await.unwrap();
            }
        };
        let mut notices = Vec::new();
        let probe = probe_supervisor(&sock, |line| notices.push(line.to_owned()));
        let mut probe = Box::pin(tokio::time::timeout(EXISTING_WAIT * 2, probe));
        tokio::select! {
            _ = &mut probe => panic!("probe finished before shutdown"),
            () = shutdown => {}
        }
        let result = probe.await.expect("probe did not finish after shutdown");
        assert!(result.unwrap().is_none());
        notices
    }

    /// `up` prints one line for each orphaned guest the supervisor ended
    /// (lab-lifecycle-2 F16), and none for a reply of an older supervisor.
    #[test]
    fn ended_guests_are_one_line_each() {
        let reply = serde_json::json!({
            "socket": "/run/x",
            "ended": [
                {"name": "web", "reason": "it ran with no lab daemon; it was killed (SIGKILL)"},
                {"name": "db", "reason": "it ran with no lab daemon; it was asked to end (SIGTERM) and quit"},
            ],
        });
        assert_eq!(
            ended_guest_lines("demo", &reply),
            vec![
                "lab \"demo\": ended orphaned guest \"web\": it ran with no lab daemon; it was \
                 killed (SIGKILL)",
                "lab \"demo\": ended orphaned guest \"db\": it ran with no lab daemon; it was \
                 asked to end (SIGTERM) and quit",
            ]
        );
        assert!(ended_guest_lines("demo", &serde_json::json!({"socket": "/run/x"})).is_empty());
    }

    const HELPER_ENV: &str = "VMLAB_TEST_SESSION_HELPER";

    /// Stand-in for `vmlab __supervisord`: what the supervisor does first,
    /// then the session it ended up in. Only meaningful when spawned by
    /// [`supervisor_leaves_the_spawning_terminals_session`].
    #[test]
    #[ignore = "helper process for supervisor_leaves_the_spawning_terminals_session"]
    fn session_helper() {
        if std::env::var_os(HELPER_ENV).is_none() {
            return;
        }
        crate::supervisor::start_session();
        let sid = nix::unistd::getsid(None).unwrap();
        println!("SID={sid} PID={}", std::process::id());
    }

    /// Field 6 of `/proc/<pid>/stat`: the process's session id.
    fn proc_sid(pid: u32) -> i32 {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        // `comm` (field 2) may hold spaces; everything after its `)` splits.
        let rest = &stat[stat.rfind(')').unwrap() + 2..];
        rest.split(' ').nth(3).unwrap().parse().unwrap()
    }

    /// F23: the supervisor shared the launching terminal's session, so
    /// closing that terminal took every lab down. Spawned exactly as the CLI
    /// spawns it, it must end up leading a session of its own.
    #[test]
    fn supervisor_leaves_the_spawning_terminals_session() {
        let ours = proc_sid(std::process::id());
        let dir = tempfile::tempdir().unwrap();
        let log = std::fs::File::create(dir.path().join("log")).unwrap();
        let log_err = log.try_clone().unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut cmd =
            supervisor_command(&exe, log, log_err, false, &RuntimeOfSupervisor::Inherited);
        cmd.args([
            "--exact",
            "cli::daemon::tests::session_helper",
            "--include-ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HELPER_ENV, "1");
        let status = cmd.as_std_mut().status().unwrap();
        assert!(status.success());
        let out = std::fs::read_to_string(dir.path().join("log")).unwrap();
        let line = out
            .lines()
            .find_map(|l| l.find("SID=").map(|i| &l[i..]))
            .unwrap_or_else(|| panic!("helper printed no session:\n{out}"));
        let (sid, pid) = line.split_once(' ').unwrap();
        let sid: i32 = sid.trim_start_matches("SID=").parse().unwrap();
        let pid: i32 = pid.trim_start_matches("PID=").parse().unwrap();
        assert_ne!(sid, ours, "the supervisor stayed in the spawner's session");
        assert_eq!(sid, pid, "the supervisor leads its own session");
    }

    #[test]
    fn h4_systemd_gets_the_names_of_the_variables_and_never_a_value() {
        let variables = [
            ("XDG_STATE_HOME", "/home/ann/state"),
            ("BASH_FUNC_x%%", "() { :; }"),
            ("TWO_LINES", "a\nb"),
            ("1ST", "a"),
        ];
        let variables = variables.map(|(name, value)| (name.into(), value.into()));
        let command = service_command(Path::new("/usr/local/bin/vmlab"), variables.into_iter());
        let words: Vec<_> = command.as_std().get_args().collect();
        assert_eq!(
            words,
            [
                "--user",
                "--quiet",
                "--collect",
                "--wait",
                "--setenv=XDG_STATE_HOME",
                "--",
                "/usr/local/bin/vmlab",
                "daemon",
                "start",
            ]
        );
    }

    const REGISTRATION_HELPER: &str = "VMLAB_TEST_REGISTRATION_HELPER";

    /// Lab-lifecycle F3: with no supervisor running, `check_registration`
    /// took that for "nothing is registered", so `down` and `destroy` in a
    /// second checkout reached the first checkout's daemon by name. The
    /// registration on disk must still hold. Run in a child with scratch XDG
    /// directories so the paths of this process are untouched.
    #[test]
    fn a_registration_holds_while_no_supervisor_answers() {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::daemon::tests::registration_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(REGISTRATION_HELPER, "1")
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "helper failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// `mylab` registered from `/labs/first` in `labs.json`, no supervisor
    /// socket bound: a check from `/labs/second` is the ADR-0011 conflict,
    /// and a check from `/labs/first` or for another name passes.
    #[test]
    #[ignore = "subprocess helper for a_registration_holds_while_no_supervisor_answers"]
    fn registration_helper() {
        if std::env::var_os(REGISTRATION_HELPER).is_none() {
            return;
        }
        let state = crate::paths::state_dir();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("labs.json"),
            r#"{"labs":[{"name":"mylab","root":"/labs/first","pid":1,"state":"running"}]}"#,
        )
        .unwrap();
        assert!(!crate::paths::supervisor_socket().exists());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let err = rt
            .block_on(check_registration("mylab", Path::new("/labs/second")))
            .expect_err("a second checkout passed while the first holds the name");
        let err = err
            .downcast_ref::<crate::proto::CommandError>()
            .expect("the ADR-0011 conflict");
        assert_eq!(err.code, crate::proto::error::ErrorCode::Conflict);
        assert!(err.message.contains("/labs/first"), "{}", err.message);
        rt.block_on(check_registration("mylab", Path::new("/labs/first")))
            .expect("the registered root holds its own name");
        rt.block_on(check_registration("otherlab", Path::new("/labs/second")))
            .expect("an unregistered name is free");
    }
}
