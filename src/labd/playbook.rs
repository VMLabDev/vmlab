//! config-weave playbook runs against lab machines: guest-binary discovery,
//! the per-machine run engine behind `playbook.check` / `playbook.apply`
//! and the `up`-time apply steps, and the in-flight op registry.
//!
//! Guest layout: one guest directory per block ([`resolve_guest_dir`] —
//! `/var/lib/vmlab/weave` on Linux and `C:/weave` on Windows unless the block
//! or the profile names another) holding the binary (`config-weave`, or
//! `config-weave.exe`) and the playbooks under `playbooks/`, forward slashes
//! throughout. A block naming `guest_bin` runs that guest-resident binary
//! instead of pushing one.

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::config::model::{Lab, Playbook};
use crate::labd::lab::LabRuntime;
use crate::labd::playbook_vars::{
    Redactor, SecretVarFile, VarFiles, secret_var_file_by_help, secret_var_file_by_version,
    secret_var_file_notice, split_vars, var_file_source, windows_private_dir_argv,
};
use crate::labd::state::TimedOutRun;
use crate::labd::vm_agent::{AgentHandle, SessionEvent};
use crate::proto::CommandError;
use crate::scripting::OutputSink;
use crate::sync::LockRecover;

/// Guest OS family — picks the config-weave binary and path scheme. Owned by
/// [`super::guest_os`], because [`super::machine::Machine`] reports it and an
/// interface must not take its vocabulary from one of its consumers.
pub use super::guest_os::GuestOs;

/// Env var overriding the config-weave binary directory (between the host
/// config setting and the XDG default).
pub const ENV_BIN_DIR: &str = "VMLAB_CONFIG_WEAVE_DIR";

/// Where the config-weave guest binaries live. Precedence: host config
/// `config_weave_bin_dir` → `$VMLAB_CONFIG_WEAVE_DIR` → `own`, those of this vmlab's
/// install ([`crate::own_parts`]) → where config-weave's `just install` puts
/// them. Pure on its inputs so tests need no real env.
fn resolve_bin_dir(cfg: Option<&Path>, env: Option<&str>, own: Option<PathBuf>) -> PathBuf {
    if let Some(d) = cfg {
        return d.to_path_buf();
    }
    if let Some(d) = env.filter(|s| !s.is_empty()) {
        return PathBuf::from(d);
    }
    own.unwrap_or_else(crate::paths::config_weave_bin_dir)
}

/// [`resolve_bin_dir`] with the real environment.
pub fn default_bin_dir(cfg: Option<&Path>) -> PathBuf {
    let env = std::env::var(ENV_BIN_DIR).ok();
    let own = crate::own_parts::OwnParts::of_this_vmlab().config_weave();
    resolve_bin_dir(cfg, env.as_deref(), own)
}

/// The host-side config-weave binary for one guest (OS, arch). config-weave
/// cross-builds exactly two targets, both x86_64 — neither of them macOS, so
/// a macOS playbook runs a binary the guest already holds (`guest_bin`).
pub fn weave_binary(dir: &Path, os: GuestOs, arch: &str) -> Result<PathBuf> {
    let name = match os {
        GuestOs::Linux => "config-weave-linux-x86_64",
        GuestOs::Windows => "config-weave-windows-x86_64.exe",
        GuestOs::Macos => bail!(
            "config-weave ships no macOS binary to push — install one in the guest and name it \
             with `guest_bin` on the playbook block"
        ),
    };
    if arch != "x86_64" {
        bail!("config-weave ships guest binaries only for x86_64 (guest is {arch})");
    }
    let path = dir.join(name);
    if !path.is_file() {
        bail!(
            "config-weave binary {} not found — run `just install` in the config-weave \
             repo, or point `config_weave_bin_dir` in ~/.config/vmlab/config.wcl (or \
             ${ENV_BIN_DIR}) at a directory holding the release binaries",
            path.display()
        );
    }
    Ok(path)
}

pub(crate) fn needs_binary(lab: &Lab, name: &str) -> bool {
    playbooks_of(lab, name).is_some_and(|p| p.iter().any(|pb| pb.guest_bin.is_none()))
}

/// The `playbook {}` blocks declared inside `machine`, in declaration order.
/// `None` when the lab has no such VM or container.
pub fn playbooks_of<'a>(lab: &'a Lab, machine: &str) -> Option<&'a [Playbook]> {
    if let Some(vm) = lab.vms.iter().find(|v| v.name == machine) {
        return Some(&vm.playbooks);
    }
    lab.containers
        .iter()
        .find(|c| c.name == machine)
        .map(|c| c.playbooks.as_slice())
}

/// The single playbook block `machine` declares, optionally narrowed by
/// playbook path and/or play name. Errors name the candidates so callers
/// can disambiguate.
pub fn resolve_playbook<'a>(
    lab: &'a Lab,
    machine: &str,
    playbook: Option<&str>,
    play: Option<&str>,
) -> Result<&'a Playbook, String> {
    let declared =
        playbooks_of(lab, machine).ok_or_else(|| format!("no vm or container \"{machine}\""))?;
    let matches: Vec<&Playbook> = declared
        .iter()
        .filter(|p| playbook.is_none_or(|f| p.path.display().to_string() == f))
        .filter(|p| play.is_none_or(|f| p.play == f))
        .collect();
    match matches.len() {
        0 => Err(format!("\"{machine}\" declares no matching playbook")),
        1 => Ok(matches[0]),
        _ => {
            let candidates: Vec<String> = matches
                .iter()
                .map(|p| format!("{} play {}", p.path.display(), p.play))
                .collect();
            Err(format!(
                "machine \"{machine}\" declares {} playbooks — pass playbook/play \
                 to pick one (candidates: {})",
                matches.len(),
                candidates.join(", ")
            ))
        }
    }
}

// ---- guest layout ----------------------------------------------------------

const MAX_REBOOTS: u32 = 3;
/// Attempts for the guest push steps (binary + playbook folder). Windows can
/// hold files briefly — a lingering config-weave process or the antivirus
/// scanning a freshly written binary shows up as a "file in use" sharing
/// violation — and the pushes are idempotent, so ride it out.
const PUSH_ATTEMPTS: u32 = 5;

/// Run an idempotent guest operation, retrying failures with backoff
/// (3s → 6s → 12s → 15s, ~36s total across [`PUSH_ATTEMPTS`] attempts).
/// Every retry is announced through `log` so streamed output shows what is
/// being waited on. `op` returns owning futures (plain `FnMut`, not an async
/// closure — lending closures trip rustc's higher-ranked `Send` inference
/// and poison the whole `up` future at unrelated spawn sites).
async fn retry_push<T, F>(what: &str, log: &impl Fn(&str), mut op: impl FnMut() -> F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    let mut delay = Duration::from_secs(3);
    for attempt in 1..PUSH_ATTEMPTS {
        match op().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                log(&format!(
                    "{what} failed ({e:#}) — retrying ({attempt}/{})",
                    PUSH_ATTEMPTS - 1
                ));
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(15));
            }
        }
    }
    op().await
}

/// Where the playbook machinery lands in a Linux guest when neither the block
/// nor the profile says otherwise. Under `/var` because that is writable on
/// read-only-root systems (image-based, verity, NixOS) and persists across
/// reboots, which the pushed-binary cache relies on.
pub const LINUX_GUEST_DIR: &str = "/var/lib/vmlab/weave";
/// The Windows counterpart, forward slashes like every guest path here.
pub const WINDOWS_GUEST_DIR: &str = "C:/weave";

/// The guest directory one `playbook {}` block uses: its own `guest_dir`,
/// else the machine's profile's `playbook_dir`, else the family default.
/// Windows backslashes become forward slashes, which the agent and
/// config-weave accept and which keep path joins uniform.
pub fn resolve_guest_dir(block: Option<&str>, profile: Option<&str>, os: GuestOs) -> String {
    let dir = block.or(profile).unwrap_or(match os {
        // `/var` is `/private/var` on macOS, writable by the root agent.
        GuestOs::Linux | GuestOs::Macos => LINUX_GUEST_DIR,
        GuestOs::Windows => WINDOWS_GUEST_DIR,
    });
    match os {
        GuestOs::Linux | GuestOs::Macos => dir.to_string(),
        GuestOs::Windows => dir.replace('\\', "/"),
    }
}

/// `leaf` under the guest directory `dir`, never doubling the separator
/// (`/` + `config-weave` is `/config-weave`).
fn guest_join(dir: &str, leaf: &str) -> String {
    format!("{}/{leaf}", dir.trim_end_matches('/'))
}

/// Where a pushed config-weave binary lives under the guest directory.
fn guest_binary_path(dir: &str, os: GuestOs) -> String {
    match os {
        GuestOs::Linux | GuestOs::Macos => guest_join(dir, "config-weave"),
        GuestOs::Windows => guest_join(dir, "config-weave.exe"),
    }
}

/// The private directory a run's variables file is written into, under the
/// guest directory: made fresh (`0700`, or SYSTEM and Administrators only on
/// Windows) for each run that has variables, and removed after it.
fn guest_vars_dir(dir: &str) -> String {
    guest_join(dir, "vars")
}

/// The variables file inside [`guest_vars_dir`], handed to config-weave as
/// `--var-file`.
fn guest_vars_file(dir: &str) -> String {
    guest_join(&guest_vars_dir(dir), "vars.wcl")
}

/// The secret variables' file beside [`guest_vars_file`], handed to
/// config-weave as `--secret-var-file`.
fn guest_secret_vars_file(dir: &str) -> String {
    guest_join(&guest_vars_dir(dir), "secret-vars.wcl")
}

/// The guest paths of the var files a run was handed, if any.
#[derive(Debug, Default, Clone)]
struct StagedVars {
    plain: Option<String>,
    secret: Option<String>,
}

impl StagedVars {
    fn is_empty(&self) -> bool {
        self.plain.is_none() && self.secret.is_none()
    }
}

/// Where one playbook folder lives under the guest directory.
fn guest_playbook_path(dir: &str, playbook: &Path) -> String {
    guest_join(dir, &format!("playbooks/{}", sanitize_guest_dir(playbook)))
}

/// Flatten a lab-relative playbook path into one guest directory name
/// (`playbooks/baseline` → `playbooks__baseline`), collision-free per lab.
pub fn sanitize_guest_dir(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        "playbook".to_string()
    } else {
        parts.join("__")
    }
}

// ---- config-weave output handling ------------------------------------------

/// Line-split a stderr chunk, carrying a trailing partial line in `carry`
/// for the next chunk.
pub fn split_ndjson_lines(carry: &mut String, chunk: &[u8]) -> Vec<String> {
    carry.push_str(&String::from_utf8_lossy(chunk));
    let mut lines = Vec::new();
    while let Some(pos) = carry.find('\n') {
        let line: String = carry.drain(..=pos).collect();
        let line = line.trim_end_matches(['\n', '\r']);
        if !line.is_empty() {
            lines.push(line.to_string());
        }
    }
    lines
}

/// Human line for one config-weave `--events-ndjson` event (None = too noisy
/// to surface — step start/phase churn).
pub fn render_cw_event(ev: &Value) -> Option<String> {
    match ev["event"].as_str()? {
        "run_started" => Some(format!(
            "play {} ({}): {} step(s)",
            ev["play"].as_str().unwrap_or("?"),
            ev["mode"].as_str().unwrap_or("?"),
            ev["steps"].as_array().map_or(0, |s| s.len()),
        )),
        "gather_started" => Some(format!(
            "gathering {} fact set(s)",
            ev["unique"].as_u64().unwrap_or(0)
        )),
        "step_finished" => {
            let mut line = format!(
                "  [{}] {} ({:.1}s)",
                ev["status"].as_str().unwrap_or("?"),
                ev["name"].as_str().unwrap_or("?"),
                ev["duration_secs"].as_f64().unwrap_or(0.0),
            );
            if let Some(msg) = ev["message"].as_str().filter(|m| !m.is_empty()) {
                line.push_str(&format!(" — {msg}"));
            }
            Some(line)
        }
        "step_resolved" => Some(format!(
            "  [{}] {} (resolved)",
            ev["status"].as_str().unwrap_or("?"),
            ev["name"].as_str().unwrap_or("?"),
        )),
        _ => None,
    }
}

/// Best-effort parse of the `--json` final report from collected stdout.
/// Resource scripts may leak stray text onto stdout; fall back to the
/// outermost `{…}` slice, and to None when there is no report at all
/// (exit 2 validation failures print diagnostics instead).
pub fn parse_report(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && v.is_object()
    {
        return Some(v);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    serde_json::from_str::<Value>(&trimmed[start..=end])
        .ok()
        .filter(Value::is_object)
}

// ---- op registry -------------------------------------------------------------

const LOG_CAP: usize = 500;

struct OpState {
    kind: &'static str,
    playbook: String,
    play: String,
    op_id: u64,
    started: chrono::DateTime<chrono::Utc>,
    log: VecDeque<String>,
    /// "running" while config-weave executes, "rebooting" while the guest
    /// restarts between apply attempts (the UI's phase indicator).
    phase: &'static str,
    /// Reboot attempt this run is on (0 until the first reboot).
    reboot_attempt: u32,
}

/// One machine's entry in the pushed-binary cache.
struct PushedBinary {
    guest_path: String,
    sha256: String,
}

#[derive(Default)]
struct OpsInner {
    /// In-flight runs keyed by machine — one per machine at a time.
    ops: HashMap<String, OpState>,
    /// The config-weave binary last pushed to each machine: where it went and
    /// its sha256. The path is part of the answer, so a block whose guest
    /// directory changed pushes again rather than trusting the old location.
    pushed: HashMap<String, PushedBinary>,
    next_op: u64,
}

/// Registry of in-flight config-weave runs (`playbook.op_status` resync
/// source) plus the per-machine pushed-binary cache. Std mutex, never held
/// across await.
#[derive(Clone, Default)]
pub struct PlaybookOps {
    inner: Arc<Mutex<OpsInner>>,
}

impl PlaybookOps {
    /// Claim `machine` for one run; the guard releases on drop so error and
    /// panic paths cannot wedge the machine.
    fn try_begin(
        &self,
        machine: &str,
        playbook: &str,
        play: &str,
        kind: &'static str,
    ) -> Result<(OpGuard, u64), CommandError> {
        let mut inner = self.inner.lock_recover();
        if let Some(op) = inner.ops.get(machine) {
            return Err(CommandError::conflict(format!(
                "{} of {} play {} already running for \"{machine}\"",
                op.kind, op.playbook, op.play
            )));
        }
        inner.next_op += 1;
        let op_id = inner.next_op;
        inner.ops.insert(
            machine.to_string(),
            OpState {
                kind,
                playbook: playbook.to_string(),
                play: play.to_string(),
                op_id,
                started: chrono::Utc::now(),
                log: VecDeque::new(),
                phase: "running",
                reboot_attempt: 0,
            },
        );
        Ok((
            OpGuard {
                ops: self.clone(),
                machine: machine.to_string(),
            },
            op_id,
        ))
    }

    fn set_phase(&self, machine: &str, phase: &'static str, reboot_attempt: u32) {
        let mut inner = self.inner.lock_recover();
        if let Some(op) = inner.ops.get_mut(machine) {
            op.phase = phase;
            op.reboot_attempt = reboot_attempt;
        }
    }

    fn append_log(&self, machine: &str, line: &str) {
        let mut inner = self.inner.lock_recover();
        if let Some(op) = inner.ops.get_mut(machine) {
            if op.log.len() == LOG_CAP {
                op.log.pop_front();
            }
            op.log.push_back(line.to_string());
        }
    }

    /// Whether the binary with `sha` was last pushed to `machine` at
    /// `guest_path`. Either differing means a push is owed.
    fn pushed_matches(&self, machine: &str, guest_path: &str, sha: &str) -> bool {
        self.inner
            .lock_recover()
            .pushed
            .get(machine)
            .is_some_and(|p| p.guest_path == guest_path && p.sha256 == sha)
    }

    fn set_pushed(&self, machine: &str, guest_path: &str, sha: &str) {
        self.inner.lock_recover().pushed.insert(
            machine.to_string(),
            PushedBinary {
                guest_path: guest_path.to_string(),
                sha256: sha.to_string(),
            },
        );
    }

    /// The running op for `machine` (`playbook.list` decoration).
    pub fn op_of(&self, machine: &str) -> Value {
        let inner = self.inner.lock_recover();
        match inner.ops.get(machine) {
            Some(op) => json!({
                "machine": machine,
                "kind": op.kind,
                "op_id": op.op_id,
                "started": op.started.to_rfc3339(),
            }),
            None => Value::Null,
        }
    }
}

/// Releases a [`PlaybookOps`] claim on drop.
struct OpGuard {
    ops: PlaybookOps,
    machine: String,
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        self.ops.inner.lock_recover().ops.remove(&self.machine);
    }
}

// ---- run engine ---------------------------------------------------------------

/// Which config-weave verb to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybookMode {
    Check,
    Apply,
}

impl PlaybookMode {
    pub fn verb(&self) -> &'static str {
        match self {
            PlaybookMode::Check => "check",
            PlaybookMode::Apply => "apply",
        }
    }
}

/// What one run produced. `exit_code` is config-weave's (0 ok, 1 step error,
/// 2 validation, 3 reboot still required after retries); `report` is the
/// parsed `--json` run report when stdout carried one.
#[derive(Debug)]
pub struct PlaybookOutcome {
    pub exit_code: i32,
    pub reboots: u32,
    pub report: Option<Value>,
}

/// Run one config-weave play against one machine: ensure the guest binary,
/// re-push the playbook folder (always — the whole point is a fast edit→run
/// loop), execute with `--json --events-ndjson`, stream progress to `output`
/// and the `playbook.op.*` events, and on apply exit 3 reboot the guest and
/// re-run (bounded). Infrastructure failures are `Err`; config-weave's own
/// verdict comes back as [`PlaybookOutcome::exit_code`].
pub async fn run_playbook(
    lab: &Arc<LabRuntime>,
    machine: &str,
    pb: &Playbook,
    mode: PlaybookMode,
    output: &OutputSink,
) -> Result<PlaybookOutcome> {
    let pb_path = pb.path.display().to_string();
    let (_guard, op_id) = lab
        .playbook_ops
        .try_begin(machine, &pb_path, &pb.play, mode.verb())
        .map_err(anyhow::Error::new)?;

    let base = json!({
        "machine": machine, "playbook": pb_path, "play": pb.play, "op_id": op_id,
    });
    let emit = |event: &str, extra: Value| {
        let mut payload = base.clone();
        if let (Some(p), Some(e)) = (payload.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                p.insert(k.clone(), v.clone());
            }
        }
        lab.events.emit(event, payload);
    };
    emit("playbook.op.start", json!({"mode": mode.verb()}));

    // The one place a secret variable could leave the run is past here: the
    // lines, step events and report `run_inner` emits go through `redact`
    // there, and its outcome and error through it here.
    let redact = Redactor::for_vars(&pb.vars);
    let result = run_inner(lab, machine, pb, mode, output, op_id, &redact)
        .await
        .map(|outcome| PlaybookOutcome {
            report: outcome.report.map(|r| redact.scrub_json(r)),
            ..outcome
        })
        .map_err(|e| redact.scrub_error(e));
    match &result {
        Ok(outcome) => {
            emit(
                "playbook.op.done",
                json!({
                    "exit_code": outcome.exit_code,
                    "reboots": outcome.reboots,
                    "report": outcome.report.clone().unwrap_or(Value::Null),
                }),
            );
            if outcome.exit_code == 0 && mode == PlaybookMode::Apply {
                lab.events.emit(
                    "playbook.applied",
                    json!({"machine": machine, "playbook": pb_path, "play": pb.play}),
                );
            } else if outcome.exit_code != 0 {
                lab.events.emit(
                    "playbook.failed",
                    json!({
                        "machine": machine, "playbook": pb_path, "play": pb.play,
                        "mode": mode.verb(), "exit_code": outcome.exit_code,
                    }),
                );
            }
        }
        Err(e) => {
            emit("playbook.op.error", json!({"error": format!("{e:#}")}));
            lab.events.emit(
                "playbook.failed",
                json!({
                    "machine": machine, "playbook": pb_path, "play": pb.play,
                    "mode": mode.verb(),
                }),
            );
        }
    }
    result
}

async fn run_inner(
    lab: &Arc<LabRuntime>,
    machine: &str,
    pb: &Playbook,
    mode: PlaybookMode,
    output: &OutputSink,
    op_id: u64,
    redact: &Redactor,
) -> Result<PlaybookOutcome> {
    let pb_path = pb.path.display().to_string();
    let m = lab.machine(machine)?;
    let arch = m.arch();

    // A line to everything watching: CLI stream / lab log, the op registry's
    // resync tail, and the event bus.
    let base = json!({
        "machine": machine, "playbook": pb_path, "play": pb.play, "op_id": op_id,
    });
    let log_line = |line: &str| {
        let line = redact.scrub(line);
        output(format!("{line}\n"));
        lab.playbook_ops.append_log(machine, &line);
        let mut payload = base.clone();
        payload["line"] = Value::String(line);
        lab.events.emit("playbook.op.log", payload);
    };
    // Explicit run phase ("running" ↔ "rebooting") so UIs can show a reboot
    // as a reboot instead of a silent stall; mirrored into the op registry
    // for reconnect resync.
    let set_phase = |phase: &'static str, attempt: u32| {
        lab.playbook_ops.set_phase(machine, phase, attempt);
        let mut payload = base.clone();
        payload["phase"] = Value::String(phase.to_string());
        payload["attempt"] = attempt.into();
        payload["max"] = MAX_REBOOTS.into();
        lab.events.emit("playbook.op.phase", payload);
    };

    let agent = m.wait_agent(Duration::from_secs(300)).await?;
    refuse_while_timed_out_run_lives(lab, machine, &agent, &log_line).await?;
    // The profile-name heuristic decides before boot; the agent's handshake
    // is authoritative once connected.
    let os = match agent.info().os.as_str() {
        "windows" => GuestOs::Windows,
        "macos" => GuestOs::Macos,
        // The agent names neither: believe it over a profile that does.
        _ => GuestOs::Linux,
    };

    // The guest directory: the block's, else the profile's, else the
    // family's. Made up front so a read-only location fails here, naming
    // the directory and the knob that moves it, rather than mid-push.
    let profile_dir = lab.effective_profile(machine).and_then(|p| p.playbook_dir);
    let base_dir = resolve_guest_dir(pb.guest_dir.as_deref(), profile_dir.as_deref(), os);
    agent
        .open_fileops(None)
        .await?
        .mkdir_p(&base_dir)
        .await
        .with_context(|| {
            format!(
                "creating the playbook directory {base_dir} in {machine} — set `guest_dir` on \
                 the playbook block (or `playbook_dir` on the profile) to a writable path"
            )
        })?;

    // `version` answers either way, so the binary's own word on what it is
    // comes back with it at no extra round trip.
    let (guest_bin, version_out) = match &pb.guest_bin {
        // A guest-resident binary: nothing to push, but it has to answer.
        Some(bin) => (
            bin.clone(),
            probe_guest_resident(&agent, machine, bin).await?,
        ),
        None => push_binary(lab, machine, &agent, os, &arch, &base_dir, &log_line).await?,
    };
    // Whether secret variables can have a file of their own, decided once
    // for the run and only when it has some.
    let support = if pb.vars.iter().any(|v| v.secret) {
        match secret_var_file_by_version(&version_out) {
            Some(support) => support,
            None => secret_var_file_by_help(probe_help(&agent, &guest_bin).await.as_deref()),
        }
    } else {
        SecretVarFile::Unsupported { found: None }
    };

    // Playbook folder: pre-clean then push fresh every run, so deleted
    // source files never linger in the guest.
    let guest_dir = guest_playbook_path(&base_dir, &pb.path);
    let rm: Vec<String> = match os {
        GuestOs::Linux | GuestOs::Macos => vec!["rm".into(), "-rf".into(), guest_dir.clone()],
        GuestOs::Windows => vec![
            "cmd".into(),
            "/c".into(),
            "rmdir".into(),
            "/s".into(),
            "/q".into(),
            guest_dir.replace('/', "\\"),
        ],
    };
    let src = lab.root.join(&pb.path);
    // The pre-clean rides inside the retry so a locked file that survived
    // one rmdir gets another sweep before the next push attempt.
    let (files, bytes) = retry_push("playbook folder push", &log_line, || {
        let agent = agent.clone();
        let rm = rm.clone();
        let src = src.clone();
        let guest_dir = guest_dir.clone();
        async move {
            let _ = agent
                .exec(rm, Vec::new(), None, None, Duration::from_secs(60), None)
                .await; // absent dir is fine
            agent.push_tree(&src, &guest_dir).await
        }
    })
    .await
    .with_context(|| format!("pushing playbook {} into {machine}", pb.path.display()))?;
    log_line(&format!(
        "pushed {} ({files} files, {bytes} bytes)",
        pb.path.display()
    ));

    // Variables travel in files, never on the command line, where the
    // guest's process list and every error quoting the command would show
    // them — the secret ones in their own, which config-weave scrubs from
    // its own output. The line names them only; their values stay out of
    // the log.
    let staged = if pb.vars.is_empty() {
        StagedVars::default()
    } else {
        let staged =
            stage_var_files(&agent, os, &base_dir, &split_vars(&pb.vars, &support)).await?;
        log_line(&format!(
            "variables: {}",
            pb.vars
                .iter()
                .map(|v| v.name.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        ));
        if let Some(notice) = secret_var_file_notice(&pb.vars, &support) {
            log_line(&notice);
        }
        staged
    };

    // Run, rebooting and re-running while apply says "reboot required".
    let argv = run_argv(&guest_bin, &guest_dir, &pb.play, &staged, mode);
    let rounds: Result<PlaybookOutcome> = async {
        let mut reboots = 0u32;
        loop {
            let agent = m.wait_agent(Duration::from_secs(300)).await?;
            let on_line = |line: String| match serde_json::from_str::<Value>(&line) {
                Ok(cw) => {
                    let cw = redact.scrub_json(cw);
                    if let Some(human) = render_cw_event(&cw) {
                        output(format!("{human}\n"));
                        lab.playbook_ops.append_log(machine, &human);
                    }
                    let mut payload = base.clone();
                    payload["cw"] = cw;
                    lab.events.emit("playbook.op.step", payload);
                }
                Err(_) => log_line(&line),
            };
            // Each run gets its own process tree, so a timed-out run is
            // recognisable after the fact and a run that finished never is.
            let tree = agent
                .has_feature(vmlab_agent_proto::features::TREE)
                .then(|| format!("pb-{}-{op_id}", chrono::Utc::now().timestamp_millis()));
            let (exit_code, stdout) =
                match exec_streaming(&agent, argv.clone(), tree.as_deref(), pb.timeout, on_line).await?
                {
                    Streamed::Exited { code, stdout } => (code, stdout),
                    Streamed::TimedOut => {
                        return Err(timed_out(lab, machine, pb, &argv, tree).await);
                    }
                };
            let report = parse_report(&stdout);

            if exit_code == 3 && mode == PlaybookMode::Apply {
                {
                    if !m.can_reboot() {
                        bail!(
                            "playbook {} play {} on {machine}: reboot required, but this \
                             machine cannot reboot in place (a container micro-VM restarts \
                             from a fresh rootfs)",
                            pb.path.display(),
                            pb.play
                        );
                    }
                    {
                        if reboots >= MAX_REBOOTS {
                            log_line(&format!(
                                "still reboot-required after {MAX_REBOOTS} reboots — giving up"
                            ));
                            return Ok(PlaybookOutcome {
                                exit_code,
                                reboots,
                                report,
                            });
                        }
                        reboots += 1;
                        log_line(&format!(
                            "reboot required — restarting {machine} (attempt {reboots}/{MAX_REBOOTS})"
                        ));
                        set_phase("rebooting", reboots);
                        let request = m.reboot_guest().await?;
                        // Wait for the agent to actually drop before waiting for
                        // it to come back; some guests keep answering briefly.
                        let grace = tokio::time::Instant::now() + Duration::from_secs(120);
                        while m.agent_answering().await && tokio::time::Instant::now() < grace {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                        // Narrated come-back wait: a DC's first post-promotion
                        // boot can be quiet for many minutes, which reads as a
                        // hang without periodic output.
                        let started = tokio::time::Instant::now();
                        let deadline = started + Duration::from_secs(600);
                        let mut next_note = started + Duration::from_secs(30);
                        loop {
                            if m.agent_answering().await {
                                break;
                            }
                            if m.state().await == crate::labd::vm::PowerState::Stopped {
                                bail!("{machine} stopped while rebooting for the playbook");
                            }
                            let now = tokio::time::Instant::now();
                            if now >= deadline {
                                bail!("{machine}: guest did not come back within 600s of the reboot");
                            }
                            if now >= next_note {
                                log_line(&format!(
                                    "waiting for {machine} to come back ({}s)… — Windows can \
                                     take a while here",
                                    started.elapsed().as_secs()
                                ));
                                next_note = now + Duration::from_secs(30);
                            }
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                        drop(request);
                        log_line(&format!(
                            "{machine} is back after {}s — re-running {}",
                            started.elapsed().as_secs(),
                            mode.verb()
                        ));
                        set_phase("running", reboots);
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        continue;
                    }
                }
            }
            return Ok(PlaybookOutcome {
                exit_code,
                reboots,
                report,
            });
        }
    }
    .await;

    // Whatever became of the run — a timed-out config-weave read its files
    // at start and needs them no longer — the variables do not stay in the
    // guest.
    if !staged.is_empty() {
        let dir = guest_vars_dir(&base_dir);
        let removed = async {
            let ops = m
                .wait_agent(Duration::from_secs(60))
                .await?
                .open_fileops(None)
                .await?;
            ops.remove(&guest_vars_file(&base_dir)).await?;
            ops.remove(&guest_secret_vars_file(&base_dir)).await?;
            ops.rmdir(&dir).await
        }
        .await;
        if let Err(e) = removed {
            log_line(&format!(
                "could not remove the variables directory {dir} from {machine}: {e:#}; \
                 the next playbook run there replaces it"
            ));
        }
    }
    rounds
}

/// Write the run's var files — `--var-file`, and `--secret-var-file` when
/// `files` has secrets of their own — into a fresh private directory under
/// the guest directory, returning their guest paths. Anything left there by
/// a run that never cleaned up — a daemon killed mid-run — is replaced, not
/// reused.
async fn stage_var_files(
    agent: &AgentHandle,
    os: GuestOs,
    base_dir: &str,
    files: &VarFiles<'_>,
) -> Result<StagedVars> {
    let dir = guest_vars_dir(base_dir);
    let ops = agent.open_fileops(None).await?;
    ops.remove(&guest_vars_file(base_dir)).await?;
    ops.remove(&guest_secret_vars_file(base_dir)).await?;
    ops.rmdir(&dir)
        .await
        .with_context(|| format!("clearing the variables directory {dir}"))?;
    ops.mkdir_private(&dir).await?;
    if os == GuestOs::Windows {
        let out = agent
            .exec(
                windows_private_dir_argv(&dir),
                Vec::new(),
                None,
                None,
                Duration::from_secs(60),
                None,
            )
            .await?;
        if out.exit_code != 0 {
            let _ = ops.rmdir(&dir).await;
            bail!(
                "making the variables directory {dir} private (icacls exited {}): {}",
                out.exit_code,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }
    let mut staged = StagedVars::default();
    for (vars, file, slot) in [
        (&files.plain, guest_vars_file(base_dir), &mut staged.plain),
        (
            &files.secret,
            guest_secret_vars_file(base_dir),
            &mut staged.secret,
        ),
    ] {
        if vars.is_empty() {
            continue;
        }
        let written = ops
            .push_bytes(
                var_file_source(vars.iter().copied()).as_bytes(),
                &file,
                Some(0o600),
            )
            .await
            .with_context(|| format!("writing the variables file {file}"));
        if let Err(e) = written {
            // The run's own cleanup is not armed yet: a file written before
            // this one must not wait for the next run to be removed.
            let _ = ops.remove(&guest_vars_file(base_dir)).await;
            let _ = ops.remove(&guest_secret_vars_file(base_dir)).await;
            let _ = ops.rmdir(&dir).await;
            return Err(e);
        }
        *slot = Some(file);
    }
    Ok(staged)
}

/// `<bin> version` in the guest — the probe every config-weave binary has to
/// pass before vmlab runs a play with it. Its stdout, which names the
/// version; `Err` when the binary cannot be started or does not exit 0.
async fn probe_version(agent: &AgentHandle, bin: &str) -> Result<String> {
    let out = agent
        .exec(
            vec![bin.to_string(), "version".to_string()],
            Vec::new(),
            None,
            None,
            Duration::from_secs(30),
            None,
        )
        .await?;
    if out.exit_code != 0 {
        bail!(
            "version probe exited {}: {}",
            out.exit_code,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `<bin> --help` in the guest, asked only when `version` named nothing
/// vmlab could read. `None` when it would not answer.
async fn probe_help(agent: &AgentHandle, bin: &str) -> Option<String> {
    let out = agent
        .exec(
            vec![bin.to_string(), "--help".to_string()],
            Vec::new(),
            None,
            None,
            Duration::from_secs(30),
            None,
        )
        .await
        .ok()?;
    (out.exit_code == 0).then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A `guest_bin` the block names: vmlab pushes nothing, so the only thing to
/// establish is that the binary is there and answers. Its `version` output.
async fn probe_guest_resident(agent: &AgentHandle, machine: &str, bin: &str) -> Result<String> {
    probe_version(agent, bin).await.map_err(|e| {
        anyhow!("guest_bin {bin} on {machine} is missing or did not answer `version`: {e:#}")
    })
}

/// Ensure the host's config-weave binary is at its place under `base_dir`,
/// returning that guest path and its `version` output. Re-pushes when the cache has no entry for this
/// (path, sha256) — the host binary changed, or the guest directory moved —
/// or when a probe says the guest lost it (a snapshot restore rolls the disk
/// back under a warm cache).
async fn push_binary(
    lab: &LabRuntime,
    machine: &str,
    agent: &AgentHandle,
    os: GuestOs,
    arch: &str,
    base_dir: &str,
    log_line: &impl Fn(&str),
) -> Result<(String, String)> {
    let bin_dir = default_bin_dir(lab.host_cfg.config_weave_bin_dir.as_deref());
    let host_bin = weave_binary(&bin_dir, os, arch)?;
    let host_sha = crate::template::store::sha256_file(&host_bin)?;
    let guest_bin = guest_binary_path(base_dir, os);
    let in_place = if lab
        .playbook_ops
        .pushed_matches(machine, &guest_bin, &host_sha)
    {
        probe_version(agent, &guest_bin).await.ok()
    } else {
        None
    };
    if let Some(version_out) = in_place {
        return Ok((guest_bin, version_out));
    }
    log_line(&format!("pushing config-weave to {machine}:{guest_bin}"));
    let version_out = retry_push("config-weave binary push", log_line, || {
        let agent = agent.clone();
        let host_bin = host_bin.clone();
        let guest_bin = guest_bin.clone();
        async move {
            agent.push_file(&host_bin, &guest_bin, Some(0o755)).await?;
            probe_version(&agent, &guest_bin).await
        }
    })
    .await
    .with_context(|| format!("pushing config-weave into {machine} at {guest_bin}"))?;
    lab.playbook_ops.set_pushed(machine, &guest_bin, &host_sha);
    Ok((guest_bin, version_out))
}

/// The guest command line for one run. The block's variables, if it has
/// any, are in the files `staged` names ([`stage_var_files`]) — never on
/// the command line, which the guest's process list shows and errors quote.
fn run_argv(
    guest_bin: &str,
    guest_dir: &str,
    play: &str,
    staged: &StagedVars,
    mode: PlaybookMode,
) -> Vec<String> {
    let mut argv = vec![
        guest_bin.to_string(),
        mode.verb().to_string(),
        guest_dir.to_string(),
        play.to_string(),
        "--json".to_string(),
        "--events-ndjson".to_string(),
    ];
    if let Some(file) = &staged.plain {
        argv.push("--var-file".to_string());
        argv.push(file.clone());
    }
    if let Some(file) = &staged.secret {
        argv.push("--secret-var-file".to_string());
        argv.push(file.clone());
    }
    argv
}

/// The error a timed-out run fails with. Where the run had a process tree,
/// the timeout is recorded against the machine first, so the next run is
/// refused while anything it started is still alive in the guest
/// ([`refuse_while_timed_out_run_lives`]).
async fn timed_out(
    lab: &LabRuntime,
    machine: &str,
    pb: &Playbook,
    argv: &[String],
    tree: Option<String>,
) -> anyhow::Error {
    let what = format!("`{}` timed out after {:?}", argv.join(" "), pb.timeout);
    let raise = format!(
        "raise `timeout` on playbook \"{}\" to allow a longer run",
        pb.path.display()
    );
    let Some(tree) = tree else {
        return anyhow!("{what}; {raise}");
    };
    let record = TimedOutRun {
        tree,
        playbook: pb.path.display().to_string(),
        play: pb.play.clone(),
        at: chrono::Utc::now(),
    };
    let saved = {
        let mut state = lab.state.lock().await;
        state.machine_mut(machine).timed_out_run = Some(record);
        state.save(&lab.lab_local)
    };
    if let Err(e) = saved {
        tracing::warn!("recording the timed-out run on {machine}: {e:#}");
    }
    anyhow!(
        "{what}. What it started is still running in the guest, and the next playbook \
         run on \"{machine}\" is refused until that has finished; {raise}"
    )
}

/// Refuse to start a run on `machine` while a timed-out run's processes
/// are still alive in the guest. A new run would repeat the step they are
/// part of, and two installers over one product do not end well. Once the
/// tree has drained the record is cleared and the run goes ahead.
async fn refuse_while_timed_out_run_lives(
    lab: &LabRuntime,
    machine: &str,
    agent: &AgentHandle,
    log_line: &impl Fn(&str),
) -> Result<()> {
    let Some(run) = timed_out_run(lab, machine).await else {
        return Ok(());
    };
    match agent.tree_alive(&run.tree, Duration::from_secs(30)).await {
        Ok(0) => {}
        Ok(alive) => {
            return Err(anyhow::Error::new(CommandError::conflict(format!(
                "playbook {} play {} timed out on \"{machine}\" at {}, and {alive} \
                 process(es) it started are still running in the guest. A new run would \
                 repeat their work over them; run it again once they have finished \
                 (`vmlab playbook list` shows when)",
                run.playbook,
                run.play,
                run.at.format("%Y-%m-%d %H:%M:%S UTC"),
            ))));
        }
        // The agent was replaced by one that cannot count trees: nothing
        // left to wait on that anyone can see.
        Err(e) => log_line(&format!(
            "cannot tell whether the timed-out run of {} play {} left processes behind: {e:#}",
            run.playbook, run.play
        )),
    }
    let mut state = lab.state.lock().await;
    state.machine_mut(machine).timed_out_run = None;
    state.save(&lab.lab_local)
}

/// `machine`'s timed-out run, if one is on record.
async fn timed_out_run(lab: &LabRuntime, machine: &str) -> Option<TimedOutRun> {
    let state = lab.state.lock().await;
    state.machines.get(machine)?.timed_out_run.clone()
}

/// `machine`'s timed-out run for `vmlab playbook list`, with how many of its
/// processes are alive: `None` where the guest cannot be asked right now.
pub async fn timed_out_status(
    lab: &LabRuntime,
    machine: &str,
) -> Option<(TimedOutRun, Option<u32>)> {
    let run = timed_out_run(lab, machine).await?;
    let alive = match lab.machine(machine) {
        Ok(m) => match m.wait_agent(Duration::from_secs(2)).await {
            Ok(agent) => agent
                .tree_alive(&run.tree, Duration::from_secs(5))
                .await
                .ok(),
            Err(_) => None,
        },
        Err(_) => None,
    };
    Some((run, alive))
}

/// How one config-weave invocation ended.
enum Streamed {
    Exited {
        code: i32,
        stdout: String,
    },
    /// `timeout` passed first. The session is closed, which ends
    /// config-weave and nothing it started.
    TimedOut,
}

/// Streaming exec: stderr lines go to `on_line` as they arrive (the ndjson
/// progress feed), stdout accumulates (the final `--json` report). Bounded by
/// the playbook's `timeout` so a hung guest cannot wedge `up` forever. Runs
/// inside the process tree `tree` where the agent has them.
async fn exec_streaming(
    agent: &AgentHandle,
    argv: Vec<String>,
    tree: Option<&str>,
    timeout: Duration,
    mut on_line: impl FnMut(String),
) -> Result<Streamed> {
    let display = argv.join(" ");
    let mut session = match tree {
        Some(tree) => agent.open_exec_in_tree(argv, tree).await?,
        None => agent.open_exec(argv, Vec::new(), None, None).await?,
    };
    session.eof().await?;
    let mut stdout = Vec::new();
    let mut carry = String::new();
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let Ok(ev) = tokio::time::timeout_at(deadline, session.recv()).await else {
            return Ok(Streamed::TimedOut);
        };
        match ev {
            Some(SessionEvent::Data(b)) => stdout.extend(b),
            Some(SessionEvent::Stderr(b)) => {
                for line in split_ndjson_lines(&mut carry, &b) {
                    on_line(line);
                }
            }
            Some(SessionEvent::Exited(code)) => {
                let tail = carry.trim();
                if !tail.is_empty() {
                    on_line(tail.to_string());
                }
                return Ok(Streamed::Exited {
                    code,
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                });
            }
            Some(SessionEvent::Error(msg)) => bail!("`{display}`: {msg}"),
            // The exit code is what ends this loop; the output EOF that
            // precedes it adds nothing here.
            Some(SessionEvent::Eof) => {}
            None => bail!("agent channel closed during `{display}`"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second run on a busy machine is a conflict, and stays one all the
    /// way to the surface: the code has to survive the `anyhow` that
    /// `run_playbook` returns, or the console shows a bad gateway.
    #[test]
    fn a_second_run_on_one_machine_is_a_conflict() {
        use crate::proto::ErrorCode;

        let ops = PlaybookOps::default();
        let _claim = ops
            .try_begin("dc01", "playbooks/web", "main", "apply")
            .unwrap();

        let Err(err) = ops.try_begin("dc01", "playbooks/web", "main", "check") else {
            panic!("a second claim on one machine should be rejected");
        };
        assert_eq!(err.code, ErrorCode::Conflict);
        assert!(err.message.contains("already running"), "{err}");

        // The trip `run_playbook` puts it through.
        let surfaced: CommandError = anyhow::Error::new(err).into();
        assert_eq!(surfaced.code, ErrorCode::Conflict);

        // Another machine is unaffected.
        ops.try_begin("dc02", "playbooks/web", "main", "check")
            .unwrap();
    }

    #[test]
    fn bin_dir_precedence() {
        let cfg = PathBuf::from("/from/config");
        let own = || Some(PathBuf::from("/own"));
        assert_eq!(
            resolve_bin_dir(Some(&cfg), Some("/from/env"), own()),
            PathBuf::from("/from/config")
        );
        assert_eq!(
            resolve_bin_dir(None, Some("/from/env"), own()),
            PathBuf::from("/from/env")
        );
        assert_eq!(
            resolve_bin_dir(None, Some(""), own()),
            PathBuf::from("/own")
        );
        assert_eq!(
            resolve_bin_dir(None, None, None),
            crate::paths::config_weave_bin_dir()
        );
    }

    #[test]
    fn weave_binary_naming_and_errors() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config-weave-linux-x86_64"), "").unwrap();
        std::fs::write(dir.path().join("config-weave-windows-x86_64.exe"), "").unwrap();

        let linux = weave_binary(dir.path(), GuestOs::Linux, "x86_64").unwrap();
        assert!(linux.ends_with("config-weave-linux-x86_64"));
        let win = weave_binary(dir.path(), GuestOs::Windows, "x86_64").unwrap();
        assert!(win.ends_with("config-weave-windows-x86_64.exe"));

        let err = weave_binary(dir.path(), GuestOs::Linux, "aarch64").unwrap_err();
        assert!(err.to_string().contains("only for x86_64"), "{err}");

        let empty = tempfile::tempdir().unwrap();
        let err = weave_binary(empty.path(), GuestOs::Linux, "x86_64").unwrap_err();
        assert!(err.to_string().contains("just install"), "{err}");
    }

    #[tokio::test(start_paused = true)]
    async fn retry_push_retries_then_succeeds() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let attempts = AtomicU32::new(0);
        let logged = std::sync::Mutex::new(Vec::<String>::new());
        let log = |line: &str| logged.lock().unwrap().push(line.to_string());
        let result = retry_push("test op", &log, || async {
            let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
            if n < 3 {
                bail!("file in use")
            }
            Ok(n)
        })
        .await
        .unwrap();
        assert_eq!(result, 3);
        {
            let lines = logged.lock().unwrap();
            assert_eq!(lines.len(), 2, "{lines:#?}");
            assert!(
                lines[0].contains("test op failed") && lines[0].contains("1/4"),
                "{lines:#?}"
            );
        }

        // Exhausted attempts surface the final error.
        let log2 = |_: &str| {};
        let err = retry_push("test op", &log2, || async {
            Err::<(), _>(anyhow!("still locked"))
        })
        .await
        .unwrap_err();
        assert!(err.to_string().contains("still locked"), "{err}");
    }

    /// #169: the block's `guest_dir` beats the profile's `playbook_dir`,
    /// which beats the family default — `/var/lib/vmlab/weave`, writable on
    /// a read-only root, and `C:/weave`.
    #[test]
    fn guest_dir_precedence() {
        use GuestOs::{Linux, Windows};
        assert_eq!(resolve_guest_dir(None, None, Linux), "/var/lib/vmlab/weave");
        assert_eq!(resolve_guest_dir(None, None, Windows), "C:/weave");
        assert_eq!(
            resolve_guest_dir(None, Some("/var/opt/weave"), Linux),
            "/var/opt/weave"
        );
        assert_eq!(
            resolve_guest_dir(Some("/tmp/w"), Some("/var/opt/weave"), Linux),
            "/tmp/w"
        );
        // Windows backslashes are normalised; Linux paths are left alone.
        assert_eq!(
            resolve_guest_dir(None, Some("D:\\tools\\weave"), Windows),
            "D:/tools/weave"
        );
        assert_eq!(
            resolve_guest_dir(Some("E:\\w"), Some("D:\\x"), Windows),
            "E:/w"
        );
    }

    #[test]
    fn guest_paths_join_under_the_dir() {
        let pb = Path::new("playbooks/baseline");
        assert_eq!(
            guest_binary_path(LINUX_GUEST_DIR, GuestOs::Linux),
            "/var/lib/vmlab/weave/config-weave"
        );
        assert_eq!(
            guest_playbook_path(LINUX_GUEST_DIR, pb),
            "/var/lib/vmlab/weave/playbooks/playbooks__baseline"
        );
        assert_eq!(
            guest_binary_path(WINDOWS_GUEST_DIR, GuestOs::Windows),
            "C:/weave/config-weave.exe"
        );
        assert_eq!(
            guest_playbook_path("C:/weave/", pb),
            "C:/weave/playbooks/playbooks__baseline"
        );
        // A root or trailing-slash dir never doubles the separator.
        assert_eq!(guest_binary_path("/", GuestOs::Linux), "/config-weave");
        assert_eq!(
            guest_binary_path("/opt/w/", GuestOs::Linux),
            "/opt/w/config-weave"
        );
    }

    /// The push cache is keyed on where the binary went as well as what it
    /// was: a moved `guest_dir` must push again, not trust the old place.
    #[test]
    fn push_cache_follows_the_guest_path() {
        let ops = PlaybookOps::default();
        let old = "/weave/config-weave";
        let new = "/var/lib/vmlab/weave/config-weave";
        assert!(!ops.pushed_matches("m", old, "sha1"), "empty cache");
        ops.set_pushed("m", old, "sha1");
        assert!(ops.pushed_matches("m", old, "sha1"));
        assert!(!ops.pushed_matches("m", new, "sha1"), "moved dir");
        assert!(!ops.pushed_matches("m", old, "sha2"), "new binary");
        assert!(!ops.pushed_matches("other", old, "sha1"), "other machine");
        ops.set_pushed("m", new, "sha1");
        assert!(ops.pushed_matches("m", new, "sha1"));
        assert!(!ops.pushed_matches("m", old, "sha1"));
    }

    #[test]
    fn sanitize_flattens_paths() {
        assert_eq!(
            sanitize_guest_dir(Path::new("playbooks/baseline")),
            "playbooks__baseline"
        );
        assert_eq!(sanitize_guest_dir(Path::new("pb")), "pb");
        assert_eq!(
            sanitize_guest_dir(Path::new("./a/../b")),
            "a__b" // lexical only; the dot components drop out
        );
        assert_eq!(sanitize_guest_dir(Path::new("")), "playbook");
    }

    #[test]
    fn ndjson_lines_carry_partials_across_chunks() {
        let mut carry = String::new();
        let lines = split_ndjson_lines(&mut carry, b"{\"a\":1}\n{\"b\"");
        assert_eq!(lines, vec!["{\"a\":1}"]);
        let lines = split_ndjson_lines(&mut carry, b":2}\r\n\n{\"c\":3}\n");
        assert_eq!(lines, vec!["{\"b\":2}", "{\"c\":3}"]);
        assert!(carry.is_empty());
    }

    #[test]
    fn renders_cw_events() {
        let ev = json!({"event": "run_started", "play": "base", "mode": "apply",
                        "steps": [{"name": "a"}, {"name": "b"}]});
        assert_eq!(
            render_cw_event(&ev).unwrap(),
            "play base (apply): 2 step(s)"
        );

        let ev = json!({"event": "step_finished", "name": "hostname", "status": "configured",
                        "duration_secs": 0.25, "message": null});
        assert_eq!(
            render_cw_event(&ev).unwrap(),
            "  [configured] hostname (0.2s)"
        );

        let ev = json!({"event": "step_finished", "name": "pkg", "status": "error",
                        "duration_secs": 1.0, "message": "boom"});
        assert_eq!(render_cw_event(&ev).unwrap(), "  [error] pkg (1.0s) — boom");

        // Churny events stay quiet.
        let ev = json!({"event": "step_phase", "idx": 0, "name": "x", "phase": "checking"});
        assert_eq!(render_cw_event(&ev), None);
        let ev = json!({"event": "step_started", "idx": 0, "name": "x"});
        assert_eq!(render_cw_event(&ev), None);
    }

    #[test]
    fn report_parses_with_stray_stdout() {
        let clean = r#"{"playbook":"p","exit_code":0,"steps":[]}"#;
        assert!(parse_report(clean).is_some());
        let noisy = format!("resource echoed this\n{clean}");
        // Leading noise before the outermost object still parses.
        assert_eq!(parse_report(&noisy).unwrap()["playbook"], "p");
        assert!(parse_report("no json here").is_none());
        assert!(parse_report("").is_none());
    }

    fn lab(src: &str) -> Lab {
        crate::config::load_lab_source(src, "<test>", Path::new("/tmp"))
            .expect("parse")
            .lab
    }

    #[test]
    fn resolve_playbook_scoping_and_ambiguity() {
        let lab = lab(r#"import <vmlab.wcl>
lab "l" {
  vm "web01" {
    template = "x86_64/t"
    playbook "pb/a" { play = "base" }
    playbook "pb/b" { play = "base" }
  }
  vm "db01" {
    template = "x86_64/t"
    playbook "pb/b" { play = "base" }
  }
  container "cache" {
    image = "redis"
    playbook "pb/c" { play = "base" }
  }
}"#);
        // One block, no filter needed.
        let p = resolve_playbook(&lab, "db01", None, None).unwrap();
        assert_eq!(p.path.display().to_string(), "pb/b");
        // Containers declare theirs the same way.
        let p = resolve_playbook(&lab, "cache", None, None).unwrap();
        assert_eq!(p.path.display().to_string(), "pb/c");
        // web01 declares two → ambiguous without a filter…
        let err = resolve_playbook(&lab, "web01", None, None).unwrap_err();
        assert!(err.contains("declares 2 playbooks"), "{err}");
        // …and unambiguous with one.
        let p = resolve_playbook(&lab, "web01", Some("pb/a"), None).unwrap();
        assert_eq!(p.path.display().to_string(), "pb/a");
        // A machine with no blocks, and a machine that doesn't exist.
        let err = resolve_playbook(&lab, "ghost", None, None).unwrap_err();
        assert!(err.contains("no vm or container"), "{err}");
    }

    #[test]
    fn resolve_playbook_needs_a_declared_block() {
        let lab = lab(r#"import <vmlab.wcl>
lab "l" { vm "web01" { template = "x86_64/t" } }"#);
        let err = resolve_playbook(&lab, "web01", None, None).unwrap_err();
        assert!(err.contains("declares no matching playbook"), "{err}");
    }

    /// Variables reach config-weave as one `--var-file` after the flags, so
    /// no value — a secret least of all — is on the guest command line.
    #[test]
    fn argv_carries_vars_in_a_file_not_on_the_command_line() {
        let lab = lab(r#"import <vmlab.wcl>
lab "l" {
  vm "srv01" {
    template = "x86_64/t"
    playbook "pb/ad" {
      play = "member-server"
      var "domain"   { value = "corp.example.com" }
      var "join_pw"  { value = "S3cr3t-pw" secret = true }
    }
  }
}"#);
        let pb = resolve_playbook(&lab, "srv01", None, None).unwrap();
        assert!(pb.vars[1].secret && !pb.vars[0].secret);
        let base = "/var/lib/vmlab/weave";
        let argv = |staged: &StagedVars| {
            run_argv(
                "/var/lib/vmlab/weave/config-weave",
                "/var/lib/vmlab/weave/playbooks/pb__ad",
                &pb.play,
                staged,
                PlaybookMode::Apply,
            )
        };
        let head = [
            "/var/lib/vmlab/weave/config-weave",
            "apply",
            "/var/lib/vmlab/weave/playbooks/pb__ad",
            "member-server",
            "--json",
            "--events-ndjson",
        ];
        // An older config-weave: one file for everything.
        let one = argv(&StagedVars {
            plain: Some(guest_vars_file(base)),
            secret: None,
        });
        assert_eq!(
            one,
            [
                &head[..],
                &["--var-file", "/var/lib/vmlab/weave/vars/vars.wcl"]
            ]
            .concat()
        );
        // One that takes `--secret-var-file`: the secret its own.
        let two = argv(&StagedVars {
            plain: Some(guest_vars_file(base)),
            secret: Some(guest_secret_vars_file(base)),
        });
        assert_eq!(
            two,
            [
                &head[..],
                &[
                    "--var-file",
                    "/var/lib/vmlab/weave/vars/vars.wcl",
                    "--secret-var-file",
                    "/var/lib/vmlab/weave/vars/secret-vars.wcl",
                ]
            ]
            .concat()
        );
        // Every variable secret: no ordinary file at all.
        let secret_only = argv(&StagedVars {
            plain: None,
            secret: Some(guest_secret_vars_file(base)),
        });
        assert_eq!(
            secret_only,
            [
                &head[..],
                &[
                    "--secret-var-file",
                    "/var/lib/vmlab/weave/vars/secret-vars.wcl"
                ]
            ]
            .concat()
        );
        for argv in [one, two, secret_only] {
            assert!(
                !argv
                    .iter()
                    .any(|a| a.contains("S3cr3t") || a.contains("corp"))
            );
        }
        assert_eq!(guest_vars_dir("C:/weave/"), "C:/weave/vars");
        assert_eq!(
            guest_secret_vars_file("C:/weave/"),
            "C:/weave/vars/secret-vars.wcl"
        );
    }

    /// The block's `guest_dir` and `guest_bin` reach the model; leaving them
    /// out leaves the profile and the push in charge.
    #[test]
    fn block_carries_guest_dir_and_guest_bin() {
        let lab = lab(r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    playbook "pb/x" { play = "base" guest_dir = "/var/opt/w" guest_bin = "/usr/bin/config-weave" }
  }
  vm "b" { template = "x86_64/t" playbook "pb/x" { play = "base" } }
}"#);
        let pb = resolve_playbook(&lab, "a", None, None).unwrap();
        assert_eq!(pb.guest_dir.as_deref(), Some("/var/opt/w"));
        assert_eq!(pb.guest_bin.as_deref(), Some("/usr/bin/config-weave"));
        let pb = resolve_playbook(&lab, "b", None, None).unwrap();
        assert!(pb.guest_dir.is_none() && pb.guest_bin.is_none());
    }

    #[test]
    fn argv_without_vars_is_unchanged() {
        let lab = lab(r#"import <vmlab.wcl>
lab "l" {
  vm "srv01" { template = "x86_64/t" playbook "pb/ad" { play = "base" } }
}"#);
        let pb = resolve_playbook(&lab, "srv01", None, None).unwrap();
        let argv = run_argv(
            "cw",
            "/d",
            &pb.play,
            &StagedVars::default(),
            PlaybookMode::Check,
        );
        assert_eq!(
            argv,
            vec!["cw", "check", "/d", "base", "--json", "--events-ndjson"]
        );
    }
}
