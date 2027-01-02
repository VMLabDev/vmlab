//! Lab-scoped CLI verbs (PRD §12): up/down/destroy/status, per-VM power
//! ops, snapshots, exec, logs. The CLI resolves the lab from cwd (or an
//! explicit `lab/vm` reference), starts daemons as needed, and talks to the
//! lab daemon directly.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use super::daemon::{self, abs_path, remote};
use super::text::{data, json, report};
use super::{As, yes_no};
use crate::proto::client::{LabClient, SupClient};
use crate::proto::{LabRequest, Region, SupRequest};
use crate::status::{AtWindows, LabStatus, MachineDetail, MachineStatus};

/// Resolve the current lab (name + root) from cwd, like git.
pub fn current_lab() -> Result<(String, std::path::PathBuf)> {
    if let Some(lab) = lab_of_client() {
        return Ok((lab.name.clone(), lab.root.clone()));
    }
    let (file, root) = load_lab_here()?;
    Ok((file.lab.name, root))
}

pub(super) fn load_lab_here() -> Result<(crate::config::LabFile, std::path::PathBuf)> {
    let root = lab_root_here()?;
    let file = match lab_of_client() {
        Some(lab) => load_lab_as(&root, &lab.name)?,
        None => crate::instance::load(&root)?,
    };
    Ok((file, root))
}

/// The directory of the lab file for the present folder, also of the client.
pub(crate) fn lab_root_here() -> Result<std::path::PathBuf> {
    match lab_of_client() {
        Some(lab) => Ok(lab.root.clone()),
        None => crate::paths::find_lab_root(&std::env::current_dir()?),
    }
}

/// Loads the lab file of a lab that has this name.
fn load_lab_as(root: &std::path::Path, name: &str) -> Result<crate::config::LabFile> {
    let mut file = crate::instance::load(root)?;
    if crate::client_paths::Client::of(root).is_some() {
        // The client has found the instance. Nothing here shows it.
        crate::instance::adopt(&mut file, name, root)?;
    }
    Ok(file)
}

/// Resolve a `[lab/]vm` reference (PRD §9.3): with a slash the lab is
/// explicit (daemon must be running); otherwise the cwd's lab.
pub fn split_vm_ref(vm_ref: &str) -> Result<(Option<String>, String)> {
    match vm_ref.split_once('/') {
        Some((lab, vm)) if !lab.is_empty() && !vm.is_empty() => {
            Ok((Some(lab.to_string()), vm.to_string()))
        }
        Some(_) => bail!("malformed reference `{vm_ref}` (expected [lab/]vm)"),
        None => Ok((None, vm_ref.to_string())),
    }
}

/// On a server: the lab that the command of a client is for (§23). Its lab file is
/// on the client, so the present folder says nothing about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LabOfClient {
    /// With its instance.
    pub name: String,
    /// Its folder in the mount of the client.
    pub root: std::path::PathBuf,
    /// The client gives its files to this command. Without them nothing may look
    /// into the folder: that would wait for a client that is away (F20).
    pub has_files: bool,
}

static LAB_OF_CLIENT: std::sync::OnceLock<LabOfClient> = std::sync::OnceLock::new();

pub(crate) fn set_lab_of_client(lab: LabOfClient) {
    let _ = LAB_OF_CLIENT.set(lab);
}

pub(crate) fn lab_of_client() -> Option<&'static LabOfClient> {
    LAB_OF_CLIENT.get()
}

/// The lab of this command, and its daemon when it runs. A lab name registered
/// from another directory is that directory's lab, not this one's, so it is a
/// conflict (ADR-0011).
async fn own_lab() -> Result<(String, Option<LabClient>)> {
    let (name, root) = current_lab()?;
    let client = daemon::try_own_lab_daemon(&name, &root).await?;
    Ok((name, client))
}

/// The directory that a lab is registered from.
async fn registered_root(name: &str) -> Result<std::path::PathBuf> {
    root_for(&registry_labs().await?, name).ok_or_else(|| anyhow!("lab \"{name}\" is not running"))
}

pub(super) async fn lab_client_for(lab: Option<String>) -> Result<(String, LabClient)> {
    let not_running = |name: &str| anyhow!("lab \"{name}\" is not running");
    match lab {
        Some(name) => {
            let client = daemon::try_lab_daemon(&name)
                .await?
                .ok_or_else(|| not_running(&name))?;
            Ok((name, client))
        }
        None if lab_of_client().is_some_and(|lab| !lab.has_files) => {
            let (name, client) = own_lab().await?;
            let client = client.ok_or_else(|| not_running(&name))?;
            Ok((name, client))
        }
        None => {
            let (name, root) = current_lab()?;
            let client = daemon::ensure_lab_daemon(&name, &root).await?;
            Ok((name, client))
        }
    }
}

/// [`lab_client_for`] for a verb that boots machines: the daemon it answers
/// with runs the lab file as it is on disk now (see [`ensure_current_daemon`]).
///
/// A `lab/machine` reference names a lab that must already be running, as
/// it does for every other verb; its file is read from the cwd when the cwd
/// is that lab, else from the root the supervisor registered for it. A client of
/// a server always means the lab that runs (F18): it can have a copy of the lab
/// folder of another client.
async fn current_lab_client_for(lab: Option<String>, targets: &[String]) -> Result<CurrentDaemon> {
    let (name, root) = match lab {
        None => current_lab()?,
        Some(name) => {
            if daemon::try_lab_daemon(&name).await?.is_none() {
                bail!("lab \"{name}\" is not running");
            }
            let here = lab_of_client().is_none().then(current_lab);
            match here {
                Some(Ok((cwd_lab, root))) if cwd_lab == name => (name, root),
                _ => {
                    let root = registered_root(&name).await?;
                    (name, root)
                }
            }
        }
    };
    ensure_current_daemon(&name, &root, targets).await
}

/// What a verb that boots machines does with the lab daemon it found, given
/// that daemon's status and the digest of the lab file on disk now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DaemonFreshness {
    /// The daemon loaded this file: use it.
    Current,
    /// The file changed and nothing would be lost by replacing the daemon.
    Restart,
    /// The file changed, and replacing the daemon would take a running
    /// machine or a download with it: the daemon reloads the file instead,
    /// machine by machine (PRD §7.1).
    Reload,
    /// Something changed that only a fresh daemon can take, and replacing
    /// this one would take something with it; the message says what and how
    /// to proceed.
    Refuse(String),
}

/// Decide whether a lab daemon still runs the lab file on disk (PRD §7.1:
/// `up` runs the lab file as it is on disk now).
///
/// A daemon loads `vmlab.wcl` when it starts and stays up after `down` to
/// serve status — so without this a `down`, an edit and an `up` would boot
/// the machines from the configuration the edit replaced. With nothing
/// running and nothing downloading a fresh daemon is the simplest way to
/// load the new file; otherwise the daemon reloads it in place, since a
/// fresh one cannot adopt a running machine or carry on a download.
///
/// "Nothing running" is not "nothing would be lost": a daemon also works on
/// stopped machines — an offline snapshot or restore, a freeze or a thaw, a
/// clone, a script between two boots — and a replacement cuts that where it
/// stands. A daemon that reports such work with every machine stopped is
/// neither replaced nor reloaded over; the verb refuses and names the work.
///
/// A moved freeze is the exception (§21.2, §21.4): what it changes — which
/// machines clone from the main checkout, and worktree isolation — is decided
/// when the network is assembled, so it needs a fresh daemon and refuses
/// rather than reloads while anything runs.
pub(crate) fn daemon_freshness(name: &str, status: &LabStatus, digest: &str) -> DaemonFreshness {
    let edited = status.config_digest != digest;
    if !edited && !status.freeze_stale && !status.host_stale {
        return DaemonFreshness::Current;
    }
    let running: Vec<&str> = status
        .machines
        .iter()
        .filter(|m| m.state != crate::status::PowerState::Stopped)
        .map(|m| m.name.as_str())
        .collect();
    let mut pulling: Vec<&str> = status.pulls.iter().map(|p| p.reference.as_str()).collect();
    pulling.sort_unstable();
    pulling.dedup();
    if running.is_empty() && pulling.is_empty() {
        if status.working.is_empty() {
            return DaemonFreshness::Restart;
        }
        return DaemonFreshness::Refuse(format!(
            "lab \"{name}\": {changed}, but the lab daemon is busy with {work} — replacing the \
             daemon now would cut that off where it stands. Wait for it to finish, then run \
             this command again",
            changed = if status.host_stale {
                "host configuration or guest profiles changed or could not be read"
            } else if edited {
                "vmlab.wcl changed"
            } else {
                "the main checkout's freeze (or a machine's disk) changed"
            },
            work = status.working.join(", "),
        ));
    }
    if !status.freeze_stale && !status.host_stale {
        return DaemonFreshness::Reload;
    }
    // A worktree lab's daemon planned which machines clone from the main
    // checkout's freeze when it started (§21.2); the freeze moving since is
    // as much a change to what `up` would build as an edit is.
    let changed = if status.host_stale {
        "host configuration or guest profiles changed or could not be read"
    } else {
        "the main checkout's freeze (or a machine's disk) has changed since the lab \
         daemon planned which machines clone from it"
    };
    if !running.is_empty() {
        return DaemonFreshness::Refuse(format!(
            "lab \"{name}\": {changed}, and {running} — the daemon cannot take the \
             change without stopping {them}. Run `vmlab down`, then this command \
             again, to apply it",
            running = match running.as_slice() {
                [one] => format!("{one} is still running"),
                many => format!("{} are still running", many.join(", ")),
            },
            them = if running.len() == 1 { "it" } else { "them" },
        ));
    }
    DaemonFreshness::Refuse(format!(
        "lab \"{name}\": {changed}, but it is still downloading {} — \
         taking the change would abandon the download. Wait for it to finish \
         (or interrupt the `vmlab pull` that started it), then run this \
         command again",
        pulling.join(", ")
    ))
}

/// A lab daemon running the lab file on disk, as a boot verb is handed it.
struct CurrentDaemon {
    client: LabClient,
    /// Machines among the verb's targets (every machine, for none) still on
    /// an older declaration than the file's (PRD §7.1).
    pending: Vec<crate::status::PendingMachine>,
    /// The daemon reloaded the file for this verb, and its lines — pending
    /// machines' among them — were printed.
    reloaded: bool,
}

impl CurrentDaemon {
    /// Say which targets are still pending, unless the reload just did.
    fn say_pending(&self) {
        if !self.reloaded {
            for p in &self.pending {
                println!("{}", p.line());
            }
        }
    }
}

/// Connect to a lab's daemon for a verb that boots machines (`up`, `pull`,
/// `vm start`/`restart`), bringing it onto the lab file as it is now first
/// (PRD §7.1): replacing the daemon when nothing would be lost, else asking
/// it to reload the file, which applies everything but a network change.
///
/// What outlives a replacement is everything on disk — clones, snapshots,
/// `.vmlab/state.json`, the workspace ledgers — because a daemon's restart
/// is not a `destroy`.
async fn ensure_current_daemon(
    name: &str,
    root: &std::path::Path,
    targets: &[String],
) -> Result<CurrentDaemon> {
    let targeted = |machine: &str| targets.is_empty() || targets.iter().any(|t| t == machine);
    // The daemon was handed the canonical root (the supervisor registers it
    // so), and the digest covers it, so load from the same path.
    let canonical = crate::paths::canonical_root(root).unwrap_or_else(|_| root.to_path_buf());
    // A restart that found another command's successor in place of the
    // daemon it named replaced nothing, so that successor is checked like
    // any daemon found here. Once: a second one means the lab's daemon is
    // being replaced again and again under this command.
    let mut superseded = false;
    loop {
        let Some(client) = daemon::try_own_lab_daemon(name, root).await? else {
            // A daemon started now reads the file now.
            return Ok(CurrentDaemon {
                client: daemon::ensure_lab_daemon(name, root).await?,
                pending: Vec::new(),
                reloaded: false,
            });
        };
        let digest = crate::config::digest(&load_lab_as(&canonical, name)?);
        let status = lab_status(&client).await?;
        match daemon_freshness(name, &status, &digest) {
            DaemonFreshness::Current => {
                return Ok(CurrentDaemon {
                    pending: status
                        .pending
                        .into_iter()
                        .filter(|p| targeted(&p.machine))
                        .collect(),
                    client,
                    reloaded: false,
                });
            }
            DaemonFreshness::Refuse(why) => bail!(why),
            DaemonFreshness::Reload => {
                println!("lab \"{name}\": vmlab.wcl changed — reloading it into the running lab");
                let reply = client.send(LabRequest::Reload {}).await.map_err(remote)?;
                let report: crate::status::ReloadReport = serde_json::from_value(reply)
                    .context("the lab daemon sent a reload report vmlab cannot read")?;
                for line in reload_lines(&report) {
                    println!("{line}");
                }
                return Ok(CurrentDaemon {
                    pending: report
                        .machines
                        .into_iter()
                        .filter_map(|m| match m {
                            crate::status::MachineReload::Pending(p) if targeted(&p.machine) => {
                                Some(p)
                            }
                            _ => None,
                        })
                        .collect(),
                    client,
                    reloaded: true,
                });
            }
            DaemonFreshness::Restart => {
                if status.host_stale {
                    println!(
                        "lab \"{name}\": reloading host configuration and guest profiles \
                         — restarting the lab daemon"
                    );
                } else if status.config_digest != digest {
                    println!(
                        "lab \"{name}\": vmlab.wcl changed — restarting the lab daemon to load it"
                    );
                } else {
                    println!(
                        "lab \"{name}\": the main checkout's freeze or a machine's disk changed \
                         — restarting the lab daemon to plan its clones again"
                    );
                }
                let reply = daemon::ensure_supervisor()
                    .await?
                    .send(SupRequest::LabRestart {
                        name: name.to_string(),
                        root: canonical.clone(),
                        daemon: named_daemon(&status),
                    })
                    .await
                    .map_err(remote)?;
                daemon::print_ended_guests(name, &reply);
                if reply["replaced"] == false {
                    if superseded {
                        bail!(
                            "lab \"{name}\": other commands keep replacing the lab daemon — \
                             run this command again once they have finished"
                        );
                    }
                    superseded = true;
                    println!(
                        "lab \"{name}\": another command restarted the lab daemon first — \
                         using that daemon"
                    );
                    continue;
                }
                // The old daemon's socket path is reused, but follow the reply
                // rather than assume it.
                let socket = std::path::PathBuf::from(
                    reply["socket"]
                        .as_str()
                        .context("malformed lab.restart response")?,
                );
                return Ok(CurrentDaemon {
                    client: LabClient::connect(&socket).await?,
                    pending: Vec::new(),
                    reloaded: false,
                });
            }
        }
    }
}

/// The daemon a restart decided from `status` replaces: the one that
/// answered it. `None` for a daemon that predates the field, which is
/// replaced whatever its pid.
fn named_daemon(status: &LabStatus) -> Option<u32> {
    (status.daemon_pid != 0).then_some(status.daemon_pid)
}

/// What a reload did, one line per machine rebuilt, added, dropped or left
/// pending, then the handlers and forwards (PRD §7.1).
fn reload_lines(report: &crate::status::ReloadReport) -> Vec<String> {
    let mut lines: Vec<String> = report.machines.iter().map(|m| m.line()).collect();
    if report.handlers {
        lines.push("handlers: the `on {}` handlers were swapped".to_string());
    }
    lines.extend(report.forwards.iter().cloned());
    lines
}

pub(super) fn rt() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Runtime::new()?)
}

pub fn cmd_up(
    vms: Vec<String>,
    wait: bool,
    record: Vec<crate::record::RecordRequest>,
) -> Result<()> {
    super::record::check_targets(&record)?;
    rt()?.block_on(async {
        // Validate before any side effect (PRD §5.1: implicitly every verb).
        let file = super::validate::validate_current()?;
        let (name, root) = current_lab()?;
        let picked = |vm: &crate::config::model::Vm| vms.is_empty() || vms.contains(&vm.name);
        for warning in crate::config::host::HostConfig::deprecations() {
            eprintln!("WARNING: {warning}");
        }
        for warning in super::validate::gpu_warnings(&file, picked) {
            eprintln!("WARNING: {warning}");
        }
        crate::wsl::words::say_if_on_windows_drive(&root).await;
        let daemon = ensure_current_daemon(&name, &root, &vms).await?;
        daemon.say_pending();
        daemon
            .client
            .send_streaming(
                LabRequest::Up {
                    machines: vms.clone(),
                    record: record.clone(),
                    wait,
                },
                |chunk| print!("{}", report(&chunk)),
            )
            .await
            .map_err(remote)?;
        println!("lab \"{name}\" is up");
        super::wsl_warnings::say_warnings(&daemon.client, Some(&file.lab)).await;
        if let Some(line) = super::record::finished_line(&record) {
            println!("{}", line.replace("recorded", "recording"));
        }

        // `gui = true` VMs get a separate viewer opened from this
        // interactive session (the daemon is headless and can't reach the
        // user's display). Closing the viewer only disconnects; the VM
        // keeps running (§11). Done CLI-side so VMs always boot headless.
        let file = load_lab_as(&root, &name)?;
        let lab_gui = file.lab.gui.unwrap_or(false);
        let gui_vms: Vec<_> = file
            .lab
            .vms
            .iter()
            .filter(|vm| vm.gui.unwrap_or(lab_gui) && picked(vm))
            .collect();
        if crate::client_paths::is_served() {
            // A window here would open on the server.
            for vm in gui_vms {
                println!(
                    "{}: `gui` opens no window for a lab on a server yet",
                    vm.name
                );
            }
        } else if !gui_vms.is_empty() {
            let status = lab_status(&daemon.client).await?;
            for vm in gui_vms {
                let machine = status
                    .machines
                    .iter()
                    .find(|m| m.name == vm.name)
                    .with_context(|| format!("machine {name}/{} not found in status", vm.name))?;
                crate::viewer::open_for(&name, &vm.name, machine.hypervisor)?;
            }
        }
        Ok(())
    })
}

/// `vmlab pull [vms…]`: download missing registry templates/images with
/// streamed progress, without starting anything — the CLI twin of the web
/// UI's "Download templates" button.
///
/// ^C cancels the downloads rather than only abandoning them. The daemon
/// outlives this process, so an interrupt that just walked away would leave
/// the transfers running with nobody watching; there is no separate
/// `pull cancel` verb because interrupting the pull is how a person asks for
/// exactly this (issue #38).
pub fn cmd_pull(vms: Vec<String>) -> Result<()> {
    rt()?.block_on(async {
        super::validate::validate_current()?;
        let (name, root) = current_lab()?;
        let daemon = ensure_current_daemon(&name, &root, &vms).await?;
        daemon.say_pending();
        let client = daemon.client;
        let pull = client.send_streaming(
            LabRequest::Pull {
                machines: vms.clone(),
            },
            |chunk| print!("{}", report(&chunk)),
        );
        tokio::pin!(pull);
        tokio::select! {
            result = &mut pull => {
                result.map_err(remote)?;
                println!("lab \"{name}\": templates ready");
                Ok(())
            }
            _ = tokio::signal::ctrl_c() => {
                // The cancel rides a second request on the same multiplexed
                // connection, so it does not wait on the download it aborts.
                let cancelled = cancel_pulls_in_flight(&client, &vms).await?;
                match cancelled.as_slice() {
                    [] => bail!("interrupted — no download was in flight"),
                    machines => bail!("interrupted — cancelled the download for {}", machines.join(", ")),
                }
            }
        }
    })
}

/// Cancel the downloads this `pull` was waiting on, and answer with the
/// machines whose download was aborted.
///
/// `pull.cancel` names a machine, and the lab's status projection is what
/// knows which machines are downloading — so an interrupted `pull` asks it
/// rather than tracking the fan-out itself.
async fn cancel_pulls_in_flight(client: &LabClient, targets: &[String]) -> Result<Vec<String>> {
    let mut cancelled = Vec::new();
    for machine in pulling_machines(&lab_status(client).await?, targets) {
        let aborted = client
            .send(LabRequest::PullCancel {
                machine: machine.clone(),
            })
            .await
            .map_err(remote)?;
        if aborted.as_bool().unwrap_or(false) {
            cancelled.push(machine);
        }
    }
    Ok(cancelled)
}

/// Which machines have a download in flight, once each: one download can have
/// several machines waiting on it, and `status` reports a row per waiter.
///
/// `targets` is the machine list the interrupted `pull` named, and an empty
/// one means it asked for the whole lab. Cancelling only what this invocation
/// waited on is the difference between `^C` on `vmlab pull web` and taking
/// down a download the console or another terminal started.
fn pulling_machines(status: &LabStatus, targets: &[String]) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    status
        .pulls
        .iter()
        .filter(|p| targets.is_empty() || targets.contains(&p.machine))
        .filter(|p| seen.insert(p.machine.clone()))
        .map(|p| p.machine.clone())
        .collect()
}

/// `vmlab down [vms…]`.
///
/// A full `down` (no machine named) also has the supervisor reap the lab
/// daemon, which releases the lab's name (ADR-0011): the next `up` — from
/// this directory or another declaring the same name — starts a fresh daemon
/// that reads the lab file as it is then (issue #142). A partial `down`
/// leaves the daemon serving the machines still running.
pub fn cmd_down(vms: Vec<String>, force: bool) -> Result<()> {
    rt()?.block_on(async {
        let (name, client) = own_lab().await?;
        let Some(client) = client else {
            // No daemon — but a daemon that died without stopping its machines
            // leaves QEMU (and swtpm/virtiofsd/smbd) running with the guest
            // disks open, and `down` is exactly where a user asks for that to
            // stop. Releasing the lab makes the supervisor reap them.
            let sup = daemon::ensure_supervisor().await?;
            sup.send(SupRequest::LabRelease { name: name.clone() })
                .await
                .map_err(remote)?;
            println!("lab \"{name}\" is not running (any orphaned processes were reaped)");
            return Ok(());
        };
        let full = vms.is_empty();
        client
            .send(LabRequest::Down {
                machines: vms,
                force,
            })
            .await
            .map_err(remote)?;
        if full {
            release(&name).await?;
        }
        println!("lab \"{name}\" is down (clones retained)");
        Ok(())
    })
}

/// Have the supervisor reap a stopped lab's daemon and drop its registration
/// (`lab.release`). Returns once the daemon has gone, so a following `up` —
/// here or in another checkout of the same lab — cannot meet it.
pub(super) async fn release(name: &str) -> Result<()> {
    daemon::ensure_supervisor()
        .await?
        .send(SupRequest::LabRelease {
            name: name.to_string(),
        })
        .await
        .map_err(remote)?;
    Ok(())
}

/// What a destroy with no daemon asks before it removes `.vmlab/` (§19.6):
/// whether a stopped dev machine's ledger records guest work the host has not
/// taken — a halt, or what its stop left owed. The daemon asks the same of a
/// lab it holds.
fn refuse_destroy_over_guest_work(lab_local: &std::path::Path, discard: bool) -> Result<()> {
    use crate::labd::workspace::bracket::{DestroyOutstanding, Outstanding};
    if discard {
        return Ok(());
    }
    let refusals: Vec<String> = crate::labd::workspace::ledger::stopped_work(lab_local)
        .iter()
        .filter_map(Outstanding::of_stopped)
        .map(|found| DestroyOutstanding(found).to_string())
        .collect();
    if refusals.is_empty() {
        return Ok(());
    }
    bail!("{}", refusals.join("\n"))
}

pub fn cmd_destroy(discard: bool) -> Result<()> {
    rt()?.block_on(async {
        let (name, root) = current_lab()?;
        if let Some(client) = daemon::try_own_lab_daemon(&name, &root).await? {
            client
                .send(LabRequest::Destroy { discard })
                .await
                .map_err(remote)?;
            release_for_destroy(&name, None).await?;
        } else {
            destroy_offline(&name, &root, discard).await?;
        }
        println!("lab \"{name}\" destroyed");
        Ok(())
    })
}

async fn destroy_offline(name: &str, root: &std::path::Path, discard: bool) -> Result<()> {
    let lab_local = crate::paths::lab_local_dir(root);
    let materialised = lab_local.try_exists()?;
    if materialised {
        refuse_destroy_under_freeze(root).await?;
        refuse_destroy_over_guest_work(&lab_local, discard)?;
    }
    // A silent daemon may still be starting or have left guests running.
    // Reap them before deleting either their disks or their sockets.
    release_for_destroy(name, materialised.then_some(&lab_local)).await?;
    crate::paths::remove_machine_runtime_dirs(name);
    if materialised {
        std::fs::remove_dir_all(&lab_local)
            .with_context(|| format!("removing {}", lab_local.display()))?;
        forget_templates(root).await;
    }
    crate::freeze::ports::release_worktree(root)
}

/// The disks of the lab at `root` are gone, so they need no template any more.
/// What fails here is corrected when the supervisor starts.
pub(super) async fn forget_templates(root: &std::path::Path) {
    let asked = async {
        let request = SupRequest::StoreForgetUses { lab: root.into() };
        let supervisor = daemon::ensure_supervisor().await?;
        supervisor.send(request).await.map_err(remote)
    };
    if let Err(e) = asked.await {
        eprintln!("warning: the templates of the lab still count as used: {e:#}");
    }
}

/// The release a destroy asks of the supervisor, which reaps the lab's daemon
/// and what it left running. A release that failed stops the destroy: the
/// daemon or its hypervisors may still run on the lab's files.
///
/// `kept` is the lab directory when the release comes before its removal, so
/// the refusal can say it was left in place.
async fn release_for_destroy(name: &str, kept: Option<&std::path::Path>) -> Result<()> {
    release(name).await.with_context(|| match kept {
        Some(dir) => format!(
            "lab \"{name}\" was not destroyed: its daemon and processes could not be \
             released, so {} was left in place",
            dir.display()
        ),
        None => format!(
            "lab \"{name}\"'s state is removed, but its daemon and processes could not be released"
        ),
    })
}

/// The lab daemon's destroy guard (§21.5), for a lab with no daemon running:
/// a main checkout's lab whose freeze a worktree lab backs onto stays.
async fn refuse_destroy_under_freeze(root: &std::path::Path) -> Result<()> {
    if crate::freeze::main_lab_root(root).is_some() {
        return Ok(());
    }
    let deps = crate::freeze::inspect::dependants(root).await;
    if deps.is_empty() {
        return Ok(());
    }
    Err(
        crate::proto::CommandError::conflict(crate::freeze::inspect::dependants_refusal(
            "cannot destroy the main lab",
            &deps,
        ))
        .into(),
    )
}

/// `vmlab status`. A lab name registered from another directory is that
/// directory's lab, not this one's, so it is the same conflict every other
/// lab-scoped verb answers (ADR-0011, issue #148) rather than its status.
pub fn cmd_status(verbose: bool, json: bool) -> Result<()> {
    rt()?.block_on(async {
        let (name, client) = own_lab().await?;
        let Some(client) = client else {
            if json {
                return super::print_json(&not_running_status(&name));
            }
            println!("lab \"{name}\": not running");
            return Ok(());
        };
        let payload = client.send(LabRequest::Status {}).await.map_err(remote)?;
        let status = read_status(payload.clone())?;
        if json {
            // The daemon's projection verbatim, as `lab list --json` does —
            // after the parse above, so a reply this binary cannot read is
            // the same error either way rather than JSON of unknown shape.
            return super::print_json(&payload);
        }
        print!("{}", report(&render_status(&status, verbose)));
        Ok(())
    })
}

/// What `status --json` prints for a lab with no daemon: the name and that
/// nothing runs, so a script reads one shape from both answers rather than
/// parsing a sentence.
fn not_running_status(name: &str) -> Value {
    serde_json::json!({ "lab": name, "running": false })
}

/// Ask a lab daemon for its status projection (ADR-0004).
///
/// A payload that will not parse is an error, not an empty lab: the daemon and
/// this binary disagreeing about the shape is exactly the failure that once
/// printed a status table with no rows in it.
pub(super) async fn lab_status(client: &LabClient) -> Result<LabStatus> {
    let payload = client.send(LabRequest::Status {}).await.map_err(remote)?;
    read_status(payload)
}

/// The daemon's status reply as the typed projection, or the error above.
fn read_status(payload: Value) -> Result<LabStatus> {
    serde_json::from_value(payload).context("the lab daemon reported a status vmlab cannot read")
}

/// The width of a column: its header, or the widest value under it.
fn column_width(header: &str, values: impl Iterator<Item = usize>) -> usize {
    values.max().unwrap_or(0).max(header.len())
}

/// Render the lab status projection as the `vmlab status` report.
///
/// Returns the text instead of printing it so the rendering can be asserted
/// against a projection built in a test — this is the function a producer-side
/// rename once blanked, with nothing to catch it (ADR-0004).
///
/// One table for both kinds, with the derived label under `STATUS`. The raw
/// power state and the kind-specific fields are `--verbose`: to a user "is it
/// up?" is the question, and `booting` answers it in a way `running` plus a
/// separate readiness column did not.
fn render_status(status: &LabStatus, verbose: bool) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "lab \"{}\"", status.lab);
    // Worktree isolation (§21.4) changes what a guest can reach and where a
    // forward listens, so it is said before anything else: a developer
    // wondering why `curl <host-ip>` fails in a worktree guest looks here.
    if let Some(iso) = &status.isolation {
        let whose = match &iso.worktree {
            Some(name) => format!("worktree \"{name}\""),
            None => "frozen main lab".to_string(),
        };
        let _ = writeln!(
            out,
            "worktree isolation: {whose}, generation {} at \"{}\"; NAT refuses host addresses, \
             forwards bind {}",
            iso.generation, iso.snapshot, iso.forward_bind
        );
        for g in iso.globals.iter().filter(|g| g.joined != g.segment) {
            let _ = writeln!(
                out,
                "  global segment \"{}\" joins as \"{}\"",
                g.segment, g.joined
            );
        }
    }

    if !status.machines.is_empty() {
        let name_w = column_width("NAME", status.machines.iter().map(|m| m.name.len()));
        let status_w = column_width("STATUS", status.machines.iter().map(|m| m.label.text.len()));
        let ip_w = column_width(
            "IP",
            status
                .machines
                .iter()
                .map(|m| or_dash(m.ip.as_deref()).len()),
        );
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "  {:<name_w$} {:<9} {:<status_w$} {:<ip_w$} TEMPLATE/IMAGE",
            "NAME", "KIND", "STATUS", "IP"
        );
        for m in &status.machines {
            let _ = writeln!(
                out,
                "  {:<name_w$} {:<9} {:<status_w$} {:<ip_w$} {}",
                m.name,
                m.kind().to_string(),
                m.label.text,
                or_dash(m.ip.as_deref()),
                m.detail.artefact(),
            );
            if verbose {
                let _ = writeln!(out, "      {}", machine_detail(m));
            }
            if let Some(reason) = &m.hypervisor_fallback {
                let _ = writeln!(out, "      hypervisor={} fallback: {reason}", m.hypervisor);
            }
        }
    }

    // Machines still on an older declaration than the file's (§7.1): rare,
    // a sentence each, and what somebody who edited the file looks for.
    if !status.pending.is_empty() {
        let _ = writeln!(out);
        for p in &status.pending {
            let _ = writeln!(out, "  {}", p.line());
        }
    }

    // Recordings (§11.1), in their own section for the same reason as dev
    // machines below: most of the time there are none, and the path and the
    // elapsed time do not fit a shared row.
    let recording: Vec<_> = status
        .machines
        .iter()
        .filter_map(|m| m.recording.as_ref())
        .collect();
    if !recording.is_empty() {
        let name_w = column_width("RECORDING", recording.iter().map(|r| r.machine.len()));
        let _ = writeln!(out);
        let _ = writeln!(out, "  {:<name_w$} {:>8}  PATH", "RECORDING", "ELAPSED");
        for r in recording {
            let _ = writeln!(
                out,
                "  {:<name_w$} {:>7}s  {}",
                r.machine,
                r.elapsed_secs.round() as u64,
                r.path.display()
            );
        }
    }

    // Dev machines (PRD §19.1), in their own section rather than as a column
    // on every machine: most labs have none, and the two things worth naming —
    // which one is *the* dev machine, and where its workspace lands — do not
    // fit a shared row.
    let devs: Vec<_> = status.dev_machines().collect();
    if !devs.is_empty() {
        let name_w = column_width("DEV", devs.iter().map(|(m, _)| m.name.len()));
        let ws_w = column_width(
            "WORKSPACE",
            devs.iter()
                .map(|(_, d)| or_dash(d.workspace.as_deref()).len()),
        );
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "  {:<name_w$} {:<8} {:<ws_w$} GUEST WORKSPACE",
            "DEV", "DEFAULT", "WORKSPACE"
        );
        for (m, dev) in &devs {
            let _ = writeln!(
                out,
                "  {:<name_w$} {:<8} {:<ws_w$} {}",
                m.name,
                yes_no(dev.default),
                or_dash(dev.workspace.as_deref()),
                dev.workspace_guest,
            );
            // A halted workspace is the one thing in this section a developer
            // has to act on, so it goes under its own machine's row rather
            // than into a column: it is a sentence, it is rare, and `vmlab
            // status` is where somebody looks when their editor has stopped
            // seeing their edits (§19.6).
            if let Some(halt) = dev.sync.as_ref().and_then(|sync| sync.halt.as_ref()) {
                let _ = writeln!(out, "      {halt}");
                let _ = writeln!(out, "      `vmlab dev sync status {}` says more", m.name);
            }
        }
    }

    if !status.segments.is_empty() {
        let name_w = column_width("SEGMENT", status.segments.iter().map(|s| s.name.len()));
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "  {:<name_w$} {:<18} {:<15} {:<8} {:<10} PEER",
            "SEGMENT", "SUBNET", "GATEWAY", "NAT/DHCP", "DROPPED"
        );
        for s in &status.segments {
            // PEER: the cross-host trunk state (PRD §9.2) — the configured
            // `connect` target plus whether the trunk is currently up.
            let peer = match (s.connect.as_deref(), s.peer_connected) {
                (Some(host), Some(true)) => format!("{host} (up)"),
                (Some(host), Some(false)) => format!("{host} (down)"),
                (Some(host), None) => host.to_string(),
                (None, Some(true)) => "connected".to_string(),
                _ => "-".to_string(),
            };
            // DROPPED: switch frames shed on this segment. Anything other than
            // 0 means the fabric is losing frames under load — the thing that
            // makes guest transfers mysteriously slow.
            let _ = writeln!(
                out,
                "  {:<name_w$} {:<18} {:<15} {:<8} {:<10} {peer}",
                s.name,
                s.subnet,
                s.gateway,
                format!("{}/{}", on_off(s.nat), on_off(s.dhcp)),
                s.frames.dropped,
            );
        }
    }

    // Port forwards as bound. An automatic one's port is only knowable
    // here (§9.8): the lab file left it out, and it is what a second lab
    // instance of the same file is told to use instead of a fixed port.
    if !status.forwards.is_empty() {
        // A frozen family's port slot may have bound a fixed port off its
        // declared one (§21.7): the declared port follows in brackets, where
        // an automatic one says `(auto)`. A forward on one address rather
        // than every interface leads with it (§9.8).
        let host = |f: &crate::status::ForwardStatus| {
            // The client has not chosen a free one yet.
            let port = match f.host_port {
                0 => "?".to_string(),
                port => port.to_string(),
            };
            let port = match &f.bind {
                Some(bind) => format!("{bind}:{port}"),
                None => port,
            };
            match (f.auto, f.declared_port) {
                (true, _) => format!("{port} (auto)"),
                (false, Some(declared)) => format!("{port} ({declared})"),
                (false, None) => port,
            }
        };
        let name_w = column_width("FORWARD", status.forwards.iter().map(|f| f.machine.len()));
        let host_w = column_width("HOST", status.forwards.iter().map(|f| host(f).len()));
        let guest_w = column_width("GUEST", status.forwards.iter().map(|f| f.guest.len()));
        let _ = writeln!(out);
        // A lab that a client of this server has started: the ports are there.
        let is_at_client = status.forwards.iter().any(|f| f.client.is_some());
        let head = if is_at_client {
            "PROTO OPEN ON"
        } else {
            "PROTO"
        };
        let _ = writeln!(
            out,
            "  {:<name_w$} {:<host_w$} {:<guest_w$} {head}",
            "FORWARD", "HOST", "GUEST"
        );
        for f in &status.forwards {
            let _ = write!(
                out,
                "  {:<name_w$} {:<host_w$} {:<guest_w$} {}",
                f.machine,
                host(f),
                f.guest,
                f.proto,
            );
            if let Some(client) = &f.client {
                let gap = " ".repeat("PROTO ".len().saturating_sub(f.proto.len()));
                let open = client
                    .why_not()
                    .map_or_else(|| client.name.clone(), |why| format!("- ({why})"));
                let _ = write!(out, "{gap}{open}");
            }
            if f.windows == Some(AtWindows::Taken) {
                let _ = write!(out, "  (a program of Windows has this port)");
            }
            let _ = writeln!(out);
        }
    }

    // Downloads in flight, so a lab that looks stuck during `up` can be told
    // apart from one that is merely slow.
    if !status.pulls.is_empty() {
        let name_w = column_width("MACHINE", status.pulls.iter().map(|p| p.machine.len()));
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "  {:<name_w$} {:<9} {:<8} REFERENCE",
            "MACHINE", "PULLING", "PERCENT"
        );
        for p in &status.pulls {
            let _ = writeln!(
                out,
                "  {:<name_w$} {:<9} {:<8} {}",
                p.machine,
                p.kind.as_str(),
                format!("{}%", p.percent),
                p.reference,
            );
        }
    }
    out
}

/// The `--verbose` line under a machine: the raw state the derived label was
/// built from, plus whatever its kind alone can report.
fn machine_detail(m: &MachineStatus) -> String {
    let mut detail = format!(
        "state={} ready={} cached={}",
        m.state,
        yes_no(m.ready),
        yes_no(m.cached),
    );
    // Only where it is true: a machine nothing has changed in place is the
    // ordinary case, and saying so on every line would bury the one that
    // matters (§19.4).
    if m.agent_diverged {
        detail.push_str(" diverged=yes");
    }
    // Likewise a recording (§11.1): only the machine in the middle of one.
    if let Some(r) = &m.recording {
        detail.push_str(&format!(" recording={}", r.path.display()));
    }
    let mut field = |k: &str, v: String| detail.push_str(&format!(" {k}={v}"));
    // Always: which program runs the machine is the first question when it
    // misbehaves, and QEMU is not the only answer any more (§22).
    field("hypervisor", m.hypervisor.to_string());
    match &m.detail {
        MachineDetail::Vm(vm) => {
            // Only for a template with variants (§6.6): which one the clone
            // runs, including the default a bare reference picked.
            if let Some(variant) = &vm.variant {
                field("variant", variant.clone());
            }
            field("arch", or_dash(vm.arch.as_deref()).to_string());
            field("cpus", vm.cpus.map_or("-".into(), |c| c.to_string()));
            field(
                "memory",
                vm.memory
                    .map_or("-".into(), crate::template::meta::format_size),
            );
            if let Some(b) = &vm.balloon {
                field("balloon_target", format!("{}MiB", b.target_mib));
                field("balloon_actual_bytes", b.actual_bytes.to_string());
                field("balloon_released_bytes", b.released_bytes.to_string());
                field("balloon_stats", format!("{:?}", b.stats));
            }
            // The stamp names its own component (`agent=<rev>`,
            // `agent-legacy=<rev>`); the field already says `agent=`.
            let agent = vm
                .agent_version
                .as_deref()
                .map(|v| v.strip_prefix("agent=").unwrap_or(v));
            field("agent", or_dash(agent).to_string());
            // Only with a `gpu {}`: which of the host's declared GPUs the
            // last start picked (§5.2).
            if let Some(gpu) = &vm.host_gpu {
                field("host_gpu", gpu.clone());
            }
            // Only with a render GPU: whether the supervisor holds it out of
            // runtime suspend (ADR-0018).
            if let Some(keep) = &vm.keepawake {
                field("keepawake", keep.clone());
            }
            // Only when that host GPU ran its own QEMU, not the stock one.
            if let Some(qemu) = &vm.qemu_binary {
                field("qemu", qemu.clone());
            }
            // The variables vmlab set in that QEMU's environment at start,
            // `qemu_env` included, by name — what `qemu.log`'s `vmlab: env:`
            // line shows, so the question "did this VM get the host GPU's
            // setting" is answered here without opening the log. Values in
            // full: vmlab is not a security boundary, and a path is the
            // usual answer.
            if !vm.qemu_env.is_empty() {
                let pairs: Vec<String> = vm
                    .qemu_env
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                field("env", pairs.join(","));
            }
        }
        MachineDetail::Container(c) => {
            field(
                "health",
                match c.health {
                    None => "-".into(),
                    Some(true) => "ok".into(),
                    Some(false) => "failing".into(),
                },
            );
            field(
                "exit",
                c.exit_code.map_or("-".into(), |code| code.to_string()),
            );
            field("digest", or_dash(c.digest.as_deref()).to_string());
        }
    }
    detail
}

fn or_dash(value: Option<&str>) -> &str {
    value.unwrap_or("-")
}

fn on_off(flag: bool) -> &'static str {
    if flag { "on" } else { "off" }
}

/// `vmlab dns` — the zones this lab's segments serve, which is what to read
/// when a guest cannot resolve a peer. Segments with no local zone (global
/// ones, and `dns { enabled = false }`) serve nothing and are not listed.
pub fn cmd_dns(json: bool) -> Result<()> {
    rt()?.block_on(async {
        let (_name, client) = lab_client_for(None).await?;
        let table = client.send(LabRequest::DnsTable {}).await.map_err(remote)?;
        super::emit(json, &table, render_dns)
    })
}

/// One table per segment, with the zone's exact records, its wildcards and
/// its sinkholes in one list: a name either resolves or it does not, and
/// which of the three rules decided is the `KIND` column, not a separate
/// table to cross-reference.
fn render_dns(table: &Value) -> String {
    use std::fmt::Write as _;
    let segments = table["segments"].as_array().cloned().unwrap_or_default();
    if segments.is_empty() {
        return "no segment in this lab serves DNS\n".to_string();
    }
    let mut out = String::new();
    for segment in &segments {
        let zone = &segment["zone"];
        let _ = writeln!(
            out,
            "segment \"{}\" — zone {}",
            segment["segment"].as_str().unwrap_or("?"),
            zone["suffix"].as_str().unwrap_or("?"),
        );
        let rows = dns_rows(zone);
        if rows.is_empty() {
            let _ = writeln!(out, "  (no records)");
            continue;
        }
        let name_w = column_width("NAME", rows.iter().map(|(name, _, _)| name.len()));
        let ip_w = column_width("IP", rows.iter().map(|(_, ip, _)| ip.len()));
        let _ = writeln!(out, "  {:<name_w$} {:<ip_w$} KIND", "NAME", "IP");
        for (name, ip, kind) in rows {
            let _ = writeln!(out, "  {name:<name_w$} {ip:<ip_w$} {kind}");
        }
    }
    out
}

/// One zone's rules as `(name, address, kind)` rows: exact records first, then
/// wildcards, then sinkholes — the order the resolver consults them in.
fn dns_rows(zone: &Value) -> Vec<(String, String, String)> {
    let list = |key: &str| zone[key].as_array().cloned().unwrap_or_default();
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or("?").to_string();
    let mut rows: Vec<(String, String, String)> = list("records")
        .iter()
        .map(|r| (text(r, "name"), text(r, "ip"), text(r, "kind")))
        .collect();
    rows.extend(
        list("wildcards")
            .iter()
            .map(|w| (text(w, "pattern"), text(w, "ip"), "wildcard".to_string())),
    );
    // A sinkhole answers with nothing, so it has no address to show; the mode
    // is what a reader needs — NXDOMAIN and 0.0.0.0 fail differently in a
    // guest.
    rows.extend(list("sinkholes").iter().map(|s| {
        (
            text(s, "pattern"),
            "-".to_string(),
            format!("sinkhole/{}", text(s, "mode")),
        )
    }));
    rows
}

/// Manage running labs host-wide, by name (not the cwd's lab).
#[derive(clap::Subcommand)]
pub enum LabCmd {
    /// List every tracked lab: name, state, and directory
    List {
        /// Emit a JSON array instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Show detailed status (machines and segments) of a running lab
    Info {
        lab: String,
        /// Add the raw power state, readiness, and each machine's
        /// kind-specific detail
        #[arg(short, long)]
        verbose: bool,
    },
    /// Gracefully stop a running lab and release its name; clones retained
    Stop {
        lab: String,
        /// Hard kill instead of the graceful ladder
        #[arg(long)]
        force: bool,
    },
    /// Restart a lab's daemon so it re-reads vmlab.wcl.
    ///
    /// Not `down` + `up`: that stops every machine and re-runs provisioning,
    /// whereas this replaces only the daemon. The lab must already be stopped
    /// — a fresh daemon cannot re-adopt running machines — so a running lab
    /// is refused rather than quietly taken down.
    Restart {
        lab: String,
        /// Emit the raw JSON reply instead of a confirmation
        #[arg(long)]
        json: bool,
    },
    /// Stop a lab and delete its clones and local state
    ///
    /// Refuses while a dev machine's workspace holds guest work the host has
    /// not taken (§19.6).
    Destroy {
        lab: String,
        /// Destroy even where a dev machine's workspace holds guest work the host has not taken
        #[arg(long)]
        discard_guest_changes: bool,
    },
    /// Move a stopped lab's working data to the lab in this directory.
    ///
    /// Run from the checkout that should own the lab: its vmlab.wcl must
    /// declare the same name. Releases the name, moves `.vmlab/` (clones,
    /// snapshots, state), carries the paths stored in it over, and registers
    /// the lab from here. Refuses while a machine runs, or when this
    /// directory already holds machine data.
    Move {
        lab: String,
        /// The root to move from, when the lab is not registered (after a
        /// full `vmlab down`, say); defaults to where it is registered
        #[arg(long, value_name = "DIR")]
        from: Option<std::path::PathBuf>,
    },
}

pub fn cmd_lab(cmd: LabCmd) -> Result<()> {
    match cmd {
        LabCmd::List { json } => cmd_lab_list(json),
        LabCmd::Info { lab, verbose } => cmd_lab_info(&lab, verbose),
        LabCmd::Stop { lab, force } => cmd_lab_stop(&lab, force),
        LabCmd::Restart { lab, json } => cmd_lab_restart(&lab, json),
        LabCmd::Destroy {
            lab,
            discard_guest_changes,
        } => cmd_lab_destroy(&lab, discard_guest_changes),
        LabCmd::Move { lab, from } => super::lab_move::cmd_lab_move(&lab, from),
    }
}

/// Ask the supervisor for its lab registry. Returns an empty list when the
/// supervisor isn't running — read-only queries don't auto-start it.
pub(super) async fn registry_labs() -> Result<Vec<Value>> {
    let sock = crate::paths::supervisor_socket();
    let Ok(client) = SupClient::connect(&sock).await else {
        return Ok(Vec::new());
    };
    let labs = client.send(SupRequest::Status {}).await.map_err(remote)?;
    Ok(labs.as_array().cloned().unwrap_or_default())
}

/// Find a registry entry's root directory by lab name.
pub(super) fn root_for(labs: &[Value], name: &str) -> Option<std::path::PathBuf> {
    labs.iter()
        .find(|l| l["name"].as_str() == Some(name))
        .and_then(|l| l["root"].as_str())
        .map(std::path::PathBuf::from)
}

/// The state `lab list` shows for one registry entry.
///
/// The registry knows only about the daemon, and a daemon stays up when its
/// machines were stopped one by one (`vm stop`), or after an `up` that
/// failed, with nothing running under it — so a running daemon whose
/// machines are all stopped is listed `stopped`, as `lab info` would show
/// it. An unreachable daemon keeps the registry's word.
fn listed_state<'a>(registry: &'a str, status: Option<&LabStatus>) -> &'a str {
    match status {
        Some(status) if registry == "running" && status.all_stopped() => "stopped",
        _ => registry,
    }
}

fn cmd_lab_list(json: bool) -> Result<()> {
    rt()?.block_on(async {
        let mut labs = registry_labs().await?;
        for lab in &mut labs {
            let registry = lab["state"].as_str().unwrap_or("?").to_string();
            let status = match lab["name"].as_str() {
                // A listing reads what it can: a daemon of another build
                // is listed from the registry alone, not refused.
                Some(name) if registry == "running" => match daemon::try_lab_daemon(name).await {
                    Ok(Some(client)) => lab_status(&client).await.ok(),
                    _ => None,
                },
                _ => None,
            };
            lab["state"] = Value::from(listed_state(&registry, status.as_ref()));
            if let Some(root) = lab["root"].as_str() {
                lab["root"] = Value::from(crate::client_paths::shown(root));
            }
        }
        if json {
            return super::print_json(&Value::Array(labs));
        }
        if labs.is_empty() {
            println!("no running labs");
            return Ok(());
        }
        let name_w = labs
            .iter()
            .map(|l| l["name"].as_str().unwrap_or("?").len())
            .max()
            .unwrap_or(0)
            .max(4);
        println!("{:<name_w$} {:<10} DIRECTORY", "NAME", "STATE");
        for l in &labs {
            println!(
                "{:<name_w$} {:<10} {}",
                l["name"].as_str().unwrap_or("?"),
                l["state"].as_str().unwrap_or("?"),
                l["root"].as_str().unwrap_or("?"),
            );
        }
        Ok(())
    })
}

fn cmd_lab_info(name: &str, verbose: bool) -> Result<()> {
    rt()?.block_on(async {
        let labs = registry_labs().await?;
        let entry = labs.iter().find(|l| l["name"].as_str() == Some(name));
        match daemon::try_lab_daemon(name).await? {
            Some(client) => {
                if let Some(root) = entry.and_then(|l| l["root"].as_str()) {
                    println!("directory: {}", crate::client_paths::shown(root));
                }
                let status = lab_status(&client).await?;
                print!("{}", report(&render_status(&status, verbose)));
                Ok(())
            }
            // Registered but unreachable (e.g. crashed/Failed): show what the
            // registry knows.
            None => match entry {
                Some(l) => {
                    println!(
                        "lab \"{name}\" [{}] (not reachable) directory {}",
                        l["state"].as_str().unwrap_or("?"),
                        crate::client_paths::shown(l["root"].as_str().unwrap_or("?")),
                    );
                    Ok(())
                }
                None => bail!("lab \"{name}\" is not running"),
            },
        }
    })
}

/// `vmlab lab stop <lab>` — a full `down` by name, from anywhere: the
/// machines stop, the clones stay, and the daemon is reaped so the name is
/// released (#142). It is also how a lab registered from a directory that no
/// longer exists gives its name back.
fn cmd_lab_stop(name: &str, force: bool) -> Result<()> {
    rt()?.block_on(async {
        let Some(client) = daemon::try_lab_daemon(name).await? else {
            // No daemon answering, but a registration (a crashed daemon's,
            // say) still holds the name; releasing it reaps whatever that
            // daemon left running.
            if root_for(&registry_labs().await?, name).is_some() {
                release(name).await?;
                println!(
                    "lab \"{name}\" is not running (released; any orphaned processes were reaped)"
                );
            } else {
                println!("lab \"{name}\" is not running");
            }
            return Ok(());
        };
        client
            .send(LabRequest::Down {
                machines: Vec::new(),
                force,
            })
            .await
            .map_err(remote)?;
        release(name).await?;
        println!("lab \"{name}\" is down (clones retained)");
        Ok(())
    })
}

/// `vmlab lab restart <lab>` — replace a lab's daemon so it re-reads
/// `vmlab.wcl`.
///
/// Not `down` + `up`: that stops the machines and starts them again, running
/// every provision script a second time. This replaces only the daemon. It
/// does still need the lab stopped first — a fresh daemon cannot re-adopt
/// machines the old one was running, and its own shutdown stops them — so a
/// running lab is refused rather than quietly taken down, which is the rule
/// the console's reload button follows too.
fn cmd_lab_restart(name: &str, json: bool) -> Result<()> {
    rt()?.block_on(async {
        let labs = registry_labs().await?;
        // Prefer the cwd when it declares this name. The supervisor must see
        // that requested root so it can reject a collision; substituting the
        // registered root here would make two different labs look identical.
        // Outside that lab, a named restart still uses the registry entry.
        let root = match current_lab() {
            Ok((cwd_lab, root)) if cwd_lab == name => root,
            _ => root_for(&labs, name).ok_or_else(|| anyhow!("lab \"{name}\" is not running"))?,
        };
        // Machines still running is a veto: the restart shuts the old daemon
        // down, and that stops them. A `status` that would not answer or
        // would not parse is *not* — a lab whose `vmlab.wcl` no longer loads
        // is exactly what restart exists to recover from, and blocking there
        // would make the verb useless when it is needed most (the console's
        // reload button reasons the same way).
        //
        // The daemon that answered is the one this restart replaces. The
        // request names it, so a daemon another command started in between,
        // which nothing here checked, is left running.
        let mut checked = None;
        if let Some(client) = daemon::try_lab_daemon(name).await?
            && let Ok(status) = lab_status(&client).await
        {
            if !status.all_stopped() {
                bail!(
                    "lab \"{name}\" still has machines running — stop them first; \
                     a restarted daemon cannot re-adopt them"
                );
            }
            // Work on stopped machines is cut off by the restart just the
            // same: a restore with some disks rewound, a freeze half made.
            if !status.working.is_empty() {
                bail!(
                    "lab \"{name}\": the lab daemon is busy with {} — a restart now would \
                     cut that off where it stands. Wait for it to finish, then run this \
                     command again",
                    status.working.join(", ")
                );
            }
            checked = named_daemon(&status);
        }
        let supervisor = daemon::ensure_supervisor().await?;
        let reply = supervisor
            .send(SupRequest::LabRestart {
                name: name.to_string(),
                root,
                daemon: checked,
            })
            .await
            .map_err(remote)?;
        daemon::print_ended_guests(name, &reply);
        // Follow the socket the supervisor answered with, not the one this
        // process already knew: the daemon that owned that one is gone.
        let socket = std::path::PathBuf::from(
            reply["socket"]
                .as_str()
                .context("malformed lab.restart response")?,
        );
        LabClient::connect(&socket)
            .await?
            .send(LabRequest::Ping {})
            .await
            .map_err(remote)?;
        super::emit(json, &reply, |reply| {
            if reply["replaced"] == false {
                format!(
                    "lab \"{name}\" daemon was already restarted by another command, at {}\n",
                    socket.display()
                )
            } else {
                format!("lab \"{name}\" daemon restarted at {}\n", socket.display())
            }
        })
    })
}

fn cmd_lab_destroy(name: &str, discard: bool) -> Result<()> {
    rt()?.block_on(async {
        let labs = registry_labs().await?;
        let root = root_for(&labs, name);
        if let Some(client) = daemon::try_lab_daemon(name).await? {
            client
                .send(LabRequest::Destroy { discard })
                .await
                .map_err(remote)?;
            release_for_destroy(name, None).await?;
        } else {
            let root = root.ok_or_else(|| anyhow!("lab \"{name}\" is not running"))?;
            destroy_offline(name, &root, discard).await?;
        }
        println!("lab \"{name}\" destroyed");
        Ok(())
    })
}

/// Which power operation a `vm`/`container` verb asked for. The two nouns
/// are two ways to say the same wire request, so they share one path — the
/// noun only decides the wording of what is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerOp {
    Start,
    Stop,
    Restart,
}

impl PowerOp {
    /// The request this operation makes against one machine. `record` is the
    /// `--record` a start or restart carries (§11.1, D20); a stop has none.
    fn request(
        self,
        machine: String,
        force: bool,
        record: Vec<crate::record::RecordRequest>,
    ) -> LabRequest {
        match self {
            PowerOp::Start => LabRequest::MachineStart { machine, record },
            PowerOp::Stop => LabRequest::MachineStop { machine, force },
            PowerOp::Restart => LabRequest::MachineRestart {
                machine,
                force,
                record,
            },
        }
    }
}

/// `vmlab vm start|stop|restart` and `vmlab container start|stop|restart`.
pub fn cmd_machine_power(
    machine_ref: &str,
    op: PowerOp,
    force: bool,
    record: Vec<crate::record::RecordRequest>,
) -> Result<()> {
    super::record::check_targets(&record)?;
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(machine_ref)?;
        // Starting a machine builds it from the daemon's configuration, so
        // start and restart need the file as it is now; a stop does not.
        let targets = std::slice::from_ref(&machine);
        let (client, pending) = match op {
            PowerOp::Start | PowerOp::Restart => {
                let daemon = current_lab_client_for(lab, targets).await?;
                // A restart is how a running pending machine picks up the
                // change, so it is told it will rather than that it has not.
                if op == PowerOp::Start {
                    daemon.say_pending();
                }
                (daemon.client, daemon.pending)
            }
            PowerOp::Stop => (lab_client_for(lab).await?.1, Vec::new()),
        };
        let started = super::record::finished_line(&record);
        // Streamed: a start reports its pull, and a start or restart the
        // first boot it runs for a clone that still owes one (§6.1).
        client
            .send_streaming(op.request(machine.clone(), force, record), |chunk| {
                print!("{}", report(&chunk))
            })
            .await
            .map_err(remote)?;
        // A pending machine that has just booted booted on the new file.
        let rebuilt = pending.iter().any(|p| {
            matches!(
                (op, p.reason),
                (PowerOp::Restart, crate::status::PendingReason::Running)
                    | (_, crate::status::PendingReason::Stopped)
            )
        });
        if rebuilt {
            println!("{machine}: rebuilt from the new declaration");
        }
        if let Some(line) = started {
            println!("{}", line.replace("recorded", "recording"));
        }
        if op != PowerOp::Stop {
            super::wsl_warnings::say_warnings(&client, None).await;
        }
        Ok(())
    })
}

/// `vmlab vm destroy` and `vmlab container destroy`; `noun` is what the
/// confirmation calls the machine.
pub fn cmd_machine_destroy(machine_ref: &str, noun: &str, discard: bool) -> Result<()> {
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(machine_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::MachineDestroy {
                machine: machine.clone(),
                discard,
            })
            .await
            .map_err(remote)?;
        println!("{noun} \"{machine}\" destroyed");
        Ok(())
    })
}

/// `vmlab container exec` — the container spelling of [`cmd_exec`]; `usage`
/// is the invocation the error message suggests.
pub fn cmd_container_exec(
    container_ref: &str,
    timeout: u64,
    cmd: Vec<String>,
    run_as: As,
) -> Result<()> {
    exec_on_machine(
        container_ref,
        timeout,
        cmd,
        run_as,
        "vmlab container exec <container> -- <cmd> [args...]",
    )
}

/// `vmlab container logs <container>` — dump the console log tail, or with
/// `--follow` stream it (the daemon polls the log for growth) until ^C or
/// the container stops.
pub fn cmd_container_logs(container_ref: &str, follow: bool, lines: usize) -> Result<()> {
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(container_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        if !follow {
            let logs = client
                .send(LabRequest::MachineLogs {
                    machine,
                    lines,
                    follow: false,
                })
                .await
                .map_err(remote)?;
            let text = logs.as_str().unwrap_or_default();
            if !text.is_empty() {
                println!("{}", data(text, std::io::stdout()));
            }
            return Ok(());
        }
        // Follow: the first chunk is the tail (no trailing newline — the
        // daemon joins lines); later chunks are raw file bytes.
        let mut first = true;
        client
            .send_streaming(
                LabRequest::MachineLogs {
                    machine,
                    lines,
                    follow: true,
                },
                |chunk| {
                    if std::mem::take(&mut first) {
                        if !chunk.is_empty() {
                            println!("{}", data(&chunk, std::io::stdout()));
                        }
                    } else {
                        print!("{}", data(&chunk, std::io::stdout()));
                    }
                },
            )
            .await
            .map_err(remote)?;
        Ok(())
    })
}

/// Print a machine's IP address. One implementation for both kinds — the
/// address comes from the guest agent either way.
pub fn cmd_machine_ip(machine_ref: &str, nic: Option<usize>) -> Result<()> {
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(machine_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        let ip = client
            .send(LabRequest::MachineIp { machine, nic })
            .await
            .map_err(remote)?;
        println!("{}", report(ip.as_str().unwrap_or_default()));
        Ok(())
    })
}

/// `vmlab container shell` — attach an interactive shell running inside the
/// container (vmlab-agent over the `vmlab.agent.0` port, PRD §18). Every
/// attach opens a fresh session; the local terminal goes raw; `Ctrl-]`
/// detaches, like telnet.
pub fn cmd_container_shell(container_ref: &str, run_as: As) -> Result<()> {
    rt()?.block_on(shell_on_machine(container_ref, run_as))
}

/// `vmlab shell <vm>` — attach an interactive shell inside the VM over the
/// vmlab-agent channel. Every attach opens a fresh session; concurrent
/// shells are independent.
///
/// The shell is the machine's default `login {}` where it declares one, and
/// SYSTEM/root where it does not (PRD §19.2). `--user`/`--password` pick
/// another identity, and `--user SYSTEM` (or `root`) is the agent identity
/// by name.
pub fn cmd_shell(vm_ref: &str, run_as: As) -> Result<()> {
    rt()?.block_on(shell_on_machine(vm_ref, run_as))
}

/// Open an agent terminal on one machine and hand the local terminal over to
/// it. Both shell verbs land here — a VM and a container serve the same
/// request.
async fn shell_on_machine(machine_ref: &str, run_as: As) -> Result<()> {
    let (lab, machine) = split_vm_ref(machine_ref)?;
    let (_name, client) = lab_client_for(lab).await?;
    // Open at the real terminal size so the first prompt lays out right.
    let (cols, rows) = rustix::termios::tcgetwinsize(std::io::stdout())
        .map(|ws| (ws.ws_col, ws.ws_row))
        .unwrap_or((80, 24));
    let opened = client
        .send(LabRequest::MachineTtyOpen {
            machine: machine.clone(),
            cols,
            rows,
            user: run_as.user,
            password: run_as.password,
        })
        .await
        .map_err(remote)?;
    let session = opened["session"].as_u64().unwrap_or(0) as u32;
    let path = std::path::PathBuf::from(opened["path"].as_str().unwrap_or_default());
    let resize: super::tty_attach::ResizeFn = {
        let (client, machine) = (client.clone(), machine.clone());
        std::sync::Arc::new(move |cols, rows| {
            let (client, machine) = (client.clone(), machine.clone());
            Box::pin(async move {
                let _ = client
                    .send(LabRequest::MachineTtyResize {
                        machine,
                        session,
                        cols,
                        rows,
                    })
                    .await;
            })
        })
    };
    let mut status = tokio::net::UnixStream::connect(path.with_extension("exit")).await?;
    super::tty_attach::attach_tty(
        &path,
        &format!("connected to \"{machine}\" — escape character is ^]"),
        resize,
    )
    .await?;
    if let Ok(code) = tokio::io::AsyncReadExt::read_i32(&mut status).await
        && code != 0
    {
        std::process::exit(code);
    }
    Ok(())
}

/// A declared machine's **effective** guest OS profile name, resolved
/// client-side the way `vmlab validate` resolves it: a VM usually names no
/// profile of its own and inherits its template's (§5.2).
///
/// Used by everything the CLI decides from a profile without a daemon in
/// hand, such as the dev defaults §19.1 layers over a profile.
pub(super) fn effective_profile_name(
    machine: crate::config::model::MachineCfg<'_>,
) -> Option<String> {
    use crate::config::model::{MachineCfg, TemplateRef};

    match machine {
        MachineCfg::Container(c) => c.profile.clone(),
        MachineCfg::Vm(vm) => {
            let meta = match &vm.template {
                TemplateRef::Store {
                    arch,
                    name,
                    version,
                    variant,
                } => crate::template::TemplateStore::open_default()
                    .and_then(|store| {
                        store.resolve(
                            arch,
                            name,
                            version.as_deref(),
                            variant.as_ref(),
                            crate::template::store::Purpose::Lab,
                        )
                    })
                    .ok()
                    .map(|t| t.meta),
                // A registry reference not yet pulled, and `scratch`, have no
                // template layer to inherit from; the VM's own word is all
                // there is.
                _ => None,
            };
            crate::qemu::resolve::effective_profile_name(vm, meta.as_ref())
        }
    }
}

/// `vmlab tail <vm> <path>` — follow a file inside the guest (tail -F
/// semantics over the agent channel; no network, no shell required).
pub fn cmd_tail(vm_ref: &str, path: &str) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        client
            .send_streaming(
                LabRequest::MachineTail {
                    machine: vm,
                    path: path.to_string(),
                },
                |chunk| {
                    print!("{}", data(&chunk, std::io::stdout()));
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                },
            )
            .await
            .map_err(remote)?;
        Ok(())
    })
}

/// `vmlab eventlog <vm>` — follow the Windows event log over the agent
/// channel.
pub fn cmd_eventlog(vm_ref: &str, filter: Option<&str>) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        client
            .send_streaming(
                LabRequest::MachineEventLog {
                    machine: vm,
                    filter: filter.map(str::to_string),
                },
                |chunk| {
                    print!("{}", data(&chunk, std::io::stdout()));
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                },
            )
            .await
            .map_err(remote)?;
        Ok(())
    })
}

/// Validate an optional `--region x y w h` flag into the request's rectangle.
fn region_value(region: Option<Vec<i64>>) -> Result<Option<Region>> {
    match region.as_deref() {
        None => Ok(None),
        Some([x, y, w, h]) => {
            let at = |v: i64| v.max(0) as u32;
            Ok(Some(Region {
                x: at(*x),
                y: at(*y),
                w: at(*w),
                h: at(*h),
            }))
        }
        Some(r) => bail!("--region needs 4 values (x y w h), got {}", r.len()),
    }
}

pub fn cmd_vm_screenshot(vm_ref: &str, path: &str) -> Result<()> {
    let out = abs_path(std::path::Path::new(path))?;
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        let result = client
            .send(LabRequest::MachineScreenshot {
                machine: vm,
                path: out.to_string_lossy().into_owned(),
            })
            .await
            .map_err(remote)?;
        println!("{}", report(result["path"].as_str().unwrap_or(path)));
        Ok(())
    })
}

pub fn cmd_vm_balloon(vm_ref: &str, target_mib: u64) -> Result<()> {
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(vm_ref)?;
        let (_, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::MachineBalloon {
                machine,
                target_mib,
            })
            .await
            .map_err(remote)?;
        Ok(())
    })
}

pub fn cmd_vm_sendkeys(vm_ref: &str, chord: &str) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::MachineSendKeys {
                machine: vm,
                keys: chord.to_string(),
            })
            .await
            .map_err(remote)?;
        Ok(())
    })
}

pub fn cmd_vm_mouse_move(vm_ref: &str, x: i64, y: i64) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::MachineMouseMove { machine: vm, x, y })
            .await
            .map_err(remote)?;
        Ok(())
    })
}

pub fn cmd_vm_click(vm_ref: &str, x: Option<i64>, y: Option<i64>, button: &str) -> Result<()> {
    if x.is_some() != y.is_some() {
        bail!("click coordinates need both x and y");
    }
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::MachineMouseClick {
                machine: vm,
                button: button.to_string(),
                x,
                y,
            })
            .await
            .map_err(remote)?;
        Ok(())
    })
}

pub fn cmd_vm_drag(vm_ref: &str, x1: i64, y1: i64, x2: i64, y2: i64) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::MachineMouseDrag {
                machine: vm,
                x1,
                y1,
                x2,
                y2,
            })
            .await
            .map_err(remote)?;
        Ok(())
    })
}

pub fn cmd_vm_ocr(
    vm_ref: &str,
    region: Option<Vec<i64>>,
    scale: Option<u32>,
    layout: Option<&str>,
) -> Result<()> {
    let region = region_value(region)?;
    let options = crate::vision::OcrOptions {
        scale,
        layout: layout
            .map(str::parse::<crate::vision::Layout>)
            .transpose()
            .map_err(|e| anyhow!(e))?,
    };
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        let text = client
            .send(LabRequest::MachineOcr {
                machine: vm,
                region,
                options,
            })
            .await
            .map_err(remote)?;
        let text = text.as_str().unwrap_or_default();
        println!("{}", data(text, std::io::stdout()));
        Ok(())
    })
}

pub fn cmd_vm_find_image(
    vm_ref: &str,
    image: &str,
    threshold: f64,
    region: Option<Vec<i64>>,
) -> Result<()> {
    crate::vision::validate_threshold(threshold).map_err(anyhow::Error::msg)?;
    let img = std::fs::canonicalize(image).with_context(|| format!("reference image {image}"))?;
    let region = region_value(region)?;
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        let m = client
            .send(LabRequest::MachineFindImage {
                machine: vm,
                image: img.to_string_lossy().into_owned(),
                threshold,
                region,
            })
            .await
            .map_err(remote)?;
        if m.is_null() {
            eprintln!("no match");
            std::process::exit(1);
        }
        println!(
            "x={} y={} w={} h={} score={:.3} center={},{}",
            m["x"],
            m["y"],
            m["w"],
            m["h"],
            m["score"].as_f64().unwrap_or(0.0),
            m["cx"],
            m["cy"],
        );
        Ok(())
    })
}

/// `vmlab exec <vm> -- <cmd>` — run one command in the guest and mirror its
/// output and exit code.
///
/// **This stops being SYSTEM/root on a machine that declares a `login {}`**:
/// it runs as that login, so pushing into `C:\Windows\System32` starts
/// failing where it used to work. Only machines that opted in are affected,
/// and it is what makes "I am the dev user on this box" true in every verb
/// rather than in one (PRD §19.2). `--user SYSTEM` (or `root`) asks for the
/// agent identity by name.
pub fn cmd_exec(vm_ref: &str, timeout: u64, cmd: Vec<String>, run_as: As) -> Result<()> {
    exec_on_machine(
        vm_ref,
        timeout,
        cmd,
        run_as,
        "vmlab exec <vm> -- <cmd> [args...]",
    )
}

/// Stream chunks are best effort. Print only a contiguous prefix here,
/// then take the remainder from the complete reply.
fn exec_chunk<'a>(
    chunk: &'a str,
    stdout: &mut usize,
    stderr: &mut usize,
) -> Option<(&'a str, bool)> {
    let mut fields = chunk.splitn(3, ':');
    let name = fields.next()?;
    let offset = fields.next()?.parse::<usize>().ok()?;
    let text = fields.next()?;
    let written = match name {
        "stdout" => stdout,
        "stderr" => stderr,
        _ => return None,
    };
    if offset != *written {
        return None;
    }
    *written += text.len();
    Some((text, name == "stderr"))
}

/// Run a command in one machine's guest and mirror its output and exit code.
/// Both exec verbs land here; `usage` is the invocation to suggest when the
/// caller passed nothing to run.
fn exec_on_machine(
    machine_ref: &str,
    timeout: u64,
    mut cmd: Vec<String>,
    run_as: As,
    usage: &str,
) -> Result<()> {
    if cmd.is_empty() {
        bail!("nothing to execute — usage: {usage}");
    }
    let args = cmd.split_off(1);
    let program = cmd.remove(0);
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(machine_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        use std::io::Write;
        let (mut out, mut err) = (0, 0);
        let result = client
            .send_streaming(
                LabRequest::MachineExec {
                    machine,
                    cmd: program,
                    args,
                    timeout,
                    user: run_as.user,
                    password: run_as.password,
                },
                |chunk| match exec_chunk(&chunk, &mut out, &mut err) {
                    Some((text, false)) => {
                        print!("{}", data(text, std::io::stdout()));
                        let _ = std::io::stdout().flush();
                    }
                    Some((text, true)) => {
                        eprint!("{}", data(text, std::io::stderr()));
                        let _ = std::io::stderr().flush();
                    }
                    None => {}
                },
            )
            .await
            .map_err(remote)?;
        let stdout = result["stdout"].as_str().unwrap_or("");
        print!("{}", data(&stdout[out..], std::io::stdout()));
        std::io::stdout().flush()?;
        let stderr = result["stderr"].as_str().unwrap_or("");
        eprint!("{}", data(&stderr[err..], std::io::stderr()));
        let code = result["exit_code"].as_i64().unwrap_or(0);
        if code != 0 {
            std::process::exit(code as i32);
        }
        Ok(())
    })
}

/// `vmlab osinfo <vm>` — guest OS identification as one JSON object, fit
/// for machine consumption. config-weave's testlab vmlab backend polls this
/// to detect agent readiness and pick the guest binary, so it stays even
/// though it is just a thin wrapper over the vm.osinfo RPC.
pub fn cmd_osinfo(vm_ref: &str) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        let info = client
            .send(LabRequest::MachineOsInfo {
                machine: vm,
                timeout: 30,
            })
            .await
            .map_err(remote)?;
        println!("{}", json(&info.to_string()));
        Ok(())
    })
}

/// `vmlab playbook list` — every machine's playbook blocks, with their
/// variable overrides and any in-flight run.
pub fn cmd_playbook_list() -> Result<()> {
    rt()?.block_on(async {
        let (_name, client) = lab_client_for(None).await?;
        let list = client
            .send(LabRequest::PlaybookList {})
            .await
            .map_err(remote)?;
        let rows = list.as_array().cloned().unwrap_or_default();
        if rows.is_empty() {
            println!("no playbook blocks declared in this lab");
            return Ok(());
        }
        for row in rows {
            println!(
                "{} → {} play {}",
                row["machine"].as_str().unwrap_or("?"),
                crate::client_paths::shown(row["path"].as_str().unwrap_or("?")),
                row["play"].as_str().unwrap_or("?"),
            );
            for var in row["vars"].as_array().unwrap_or(&Vec::new()) {
                println!(
                    "  var {}={}",
                    var["name"].as_str().unwrap_or("?"),
                    var["value"].as_str().unwrap_or(""),
                );
            }
            if let Some(run) = row["running"].as_object() {
                println!(
                    "  {} running since {}",
                    run["kind"].as_str().unwrap_or("?"),
                    run["started"].as_str().unwrap_or("?"),
                );
            }
            if let Some(run) = row["timed_out"].as_object() {
                let at = run["at"].as_str().unwrap_or("?");
                match run["alive"].as_u64() {
                    Some(0) => println!(
                        "  timed out at {at}; everything it started has finished, so the next run can go ahead"
                    ),
                    Some(n) => println!(
                        "  timed out at {at}; {n} process(es) it started are still running, \
                         and a new run is refused until they finish"
                    ),
                    None => println!(
                        "  timed out at {at}; the guest cannot be asked right now whether what it \
                         started is still running"
                    ),
                }
            }
        }
        Ok(())
    })
}

/// `vmlab playbook check|apply <machine>` — stream the run, then print the
/// per-step report and propagate config-weave's exit code (3 = reboot still
/// required, matching config-weave's own convention).
pub fn cmd_playbook_run(
    machine_ref: &str,
    playbook: Option<String>,
    play: Option<String>,
    apply: bool,
) -> Result<()> {
    rt()?.block_on(async {
        let (lab, machine) = split_vm_ref(machine_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        let req = if apply {
            LabRequest::PlaybookApply {
                machine,
                playbook,
                play,
            }
        } else {
            LabRequest::PlaybookCheck {
                machine,
                playbook,
                play,
            }
        };
        let result = client
            .send_streaming(req, |chunk| print!("{}", report(&chunk)))
            .await
            .map_err(remote)?;

        // Step table from the final --json report (when one came back).
        if let Some(steps) = result["report"]["steps"].as_array() {
            let mut counts: std::collections::BTreeMap<&str, usize> =
                std::collections::BTreeMap::new();
            for s in steps {
                *counts
                    .entry(s["status"].as_str().unwrap_or("?"))
                    .or_default() += 1;
            }
            let summary: Vec<String> = counts
                .iter()
                .map(|(status, n)| format!("{n} {}", super::text::shown(status, &[])))
                .collect();
            println!(
                "{}: {}",
                result["mode"].as_str().unwrap_or("?"),
                summary.join(" · ")
            );
        }
        let reboots = result["reboots"].as_u64().unwrap_or(0);
        if reboots > 0 {
            println!("rebooted {reboots} time(s)");
        }
        let code = result["exit_code"].as_i64().unwrap_or(0);
        if code != 0 {
            std::process::exit(code as i32);
        }
        Ok(())
    })
}

/// `vmlab cp <src> <vm>:<dest>` — copy a host file or directory tree into
/// a guest through the agent, creating parent directories.
pub fn cmd_cp(src: &str, dest: &str) -> Result<()> {
    // Split on the *first* colon: VM names contain none, guest paths may
    // (e.g. box:C:/weave). A guest ref on the destination is a push, on the
    // source a pull.
    if let Some((vm_part, guest_dest)) = dest.split_once(':')
        && !vm_part.is_empty()
        && !guest_dest.is_empty()
    {
        return cp_push(src, vm_part, guest_dest);
    }
    if let Some((vm_part, guest_src)) = src.split_once(':')
        && !vm_part.is_empty()
        && !guest_src.is_empty()
    {
        return cp_pull(vm_part, guest_src, dest);
    }
    bail!(
        "one side must be a guest ref — usage: vmlab cp <src> <vm>:<path> | vmlab cp <vm>:<path> <dest>"
    );
}

/// Host → guest. The agent channel moves raw verified bytes.
fn cp_push(src: &str, vm_part: &str, guest_dest: &str) -> Result<()> {
    let src_path = std::path::Path::new(src);
    if !src_path.exists() {
        bail!("source {src} does not exist");
    }
    let (lab, vm) = split_vm_ref(vm_part)?;
    rt()?.block_on(async {
        let (_name, client) = lab_client_for(lab).await?;
        push_via_agent(&client, &vm, src_path, guest_dest, None).await
    })
}

/// Push one file or a tree over the agent channel (parent directories are
/// created by the agent; digests verified end-to-end by the daemon).
pub(super) async fn push_via_agent(
    client: &LabClient,
    vm: &str,
    src: &std::path::Path,
    guest_dest: &str,
    user: Option<&str>,
) -> Result<()> {
    // Keep the resolved tree alive until the daemon has opened every file.
    let tree = crate::client_paths::followed(src)?;
    let entries = crate::labd::vm_agent::walk_tree_for_push(tree.path(), guest_dest)?;
    let single = !src.is_dir();
    let mut total = 0u64;
    let mut files = 0usize;
    for (local, to, mode) in entries {
        // The daemon opens the file itself, so hand it an absolute path.
        let from = abs_path(&local)?;
        let r = client
            .send(LabRequest::MachinePushFile {
                machine: vm.to_string(),
                to,
                from: Some(from.to_string_lossy().into_owned()),
                data: None,
                mode,
                user: user.map(str::to_string),
                password: None,
            })
            .await
            .map_err(remote)?;
        total += r["len"].as_u64().unwrap_or(0);
        files += 1;
    }
    if single {
        println!("pushed {total} bytes to {vm}:{guest_dest}");
    } else {
        println!("pushed {files} file(s), {total} bytes to {vm}:{guest_dest}");
    }
    Ok(())
}

/// Guest → host over the agent channel.
fn cp_pull(vm_part: &str, guest_src: &str, dest: &str) -> Result<()> {
    let (lab, vm) = split_vm_ref(vm_part)?;
    // Into an existing directory: keep the guest file's name.
    let mut dest_path = std::path::PathBuf::from(dest);
    if dest_path.is_dir() {
        let name = guest_src
            .rsplit(['/', '\\'])
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or("pulled");
        dest_path = dest_path.join(name);
    }
    let dest_abs = abs_path(&dest_path)?;
    rt()?.block_on(async {
        let (_name, client) = lab_client_for(lab).await?;
        let r = client
            .send(LabRequest::MachinePullFile {
                machine: vm,
                from: guest_src.to_string(),
                to: Some(dest_abs.to_string_lossy().into_owned()),
            })
            .await
            .map_err(remote)?;
        println!(
            "pulled {} bytes to {}",
            r["len"].as_u64().unwrap_or(0),
            report(&dest_path.display().to_string())
        );
        Ok(())
    })
}

pub fn cmd_run(script: &str, record: Vec<crate::record::RecordRequest>) -> Result<()> {
    super::record::check_targets(&record)?;
    rt()?.block_on(async {
        let (name, root) = current_lab()?;
        let path = crate::client_paths::resolve(&root, script.as_ref());
        if !path.is_file() {
            bail!(
                "script {script} not found under {}{}",
                root.display(),
                crate::scripting::files::rename_hint(&path)
            );
        }
        crate::scripting::files::Warnings::default().warn(&path);
        let client = daemon::ensure_lab_daemon(&name, &root).await?;
        client
            .send_streaming(
                LabRequest::Run {
                    script: script.to_string(),
                    record: record.clone(),
                },
                |chunk| print!("{}", report(&chunk)),
            )
            .await
            .map_err(remote)?;
        if let Some(line) = super::record::finished_line(&record) {
            println!("{line}");
        }
        super::wsl_warnings::say_warnings(&client, None).await;
        Ok(())
    })
}

/// §19.6's sentence, for a snapshot verb that succeeded — `None` unless a
/// machine it touched has a workspace. The refusals already carry it; a
/// success is where a developer is left believing the snapshot holds their
/// source, so it says it there too, and only where there is source to hold.
fn backup_notice(status: &LabStatus, machine: Option<&str>) -> Option<&'static str> {
    status
        .machines
        .iter()
        .filter(|m| machine.is_none_or(|name| m.name == name))
        .any(|m| m.dev.as_ref().is_some_and(|dev| dev.workspace.is_some()))
        .then_some(crate::labd::workspace::bracket::NOT_A_BACKUP)
}

/// Print [`backup_notice`] after a snapshot verb, if it applies. Best-effort:
/// the verb has already succeeded, and a status that cannot be read is not a
/// reason to say it failed.
async fn say_backup_notice(client: &LabClient, machine: Option<&str>) {
    if let Ok(status) = lab_status(client).await
        && let Some(notice) = backup_notice(&status, machine)
    {
        println!("{notice}");
    }
}

pub fn cmd_snapshot(vm_ref: Option<String>, name: String) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = match &vm_ref {
            Some(r) => {
                let (l, v) = split_vm_ref(r)?;
                (l, Some(v))
            }
            None => (None, None),
        };
        let (_lab_name, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::SnapshotTake {
                name: name.clone(),
                machine: vm.clone(),
            })
            .await
            .map_err(remote)?;
        println!("snapshot \"{name}\" created");
        say_backup_notice(&client, vm.as_deref()).await;
        Ok(())
    })
}

/// `vmlab snapshot restore` (§7.3), which for a dev machine is also §19.6's
/// bracket: the workspace is discarded guest-side and re-converged from the
/// canonical copy, and `discard` is the explicit flag a halted one needs.
pub fn cmd_restore(vm_ref: Option<String>, name: String, discard: bool) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = match &vm_ref {
            Some(r) => {
                let (l, v) = split_vm_ref(r)?;
                (l, Some(v))
            }
            None => (None, None),
        };
        let (_lab_name, client) = lab_client_for(lab).await?;
        let reply = client
            .send(LabRequest::SnapshotRestore {
                name: name.clone(),
                machine: vm.clone(),
                discard,
            })
            .await
            .map_err(remote)?;
        println!("snapshot \"{name}\" restored");
        // What the restore did not do but did not fail over, such as a guest
        // clock it could not set (§7.3). An older daemon answers `true`.
        for warning in reply["warnings"].as_array().into_iter().flatten() {
            if let Some(warning) = warning.as_str() {
                eprintln!("WARNING: {}", report(warning));
            }
        }
        say_backup_notice(&client, vm.as_deref()).await;
        super::wsl_warnings::say_warnings(&client, None).await;
        Ok(())
    })
}

pub fn cmd_snapshots(vm_ref: &str) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_name, client) = lab_client_for(lab).await?;
        let snaps = client
            .send(LabRequest::SnapshotList {
                machine: vm.clone(),
            })
            .await
            .map_err(remote)?;
        let list = snaps.as_array().cloned().unwrap_or_default();
        if list.is_empty() {
            println!("no snapshots for {vm}");
            return Ok(());
        }
        print!("{}", render_snapshots(&list));
        Ok(())
    })
}

/// The `snapshot list` table. A freeze point and a locked snapshot (§21.3)
/// say so, since a restore treats each differently from an ordinary one.
fn render_snapshots(list: &[Value]) -> String {
    let mut out = format!("{:<24} {:<8} {:<22} TAKEN\n", "NAME", "KIND", "FREEZE");
    for s in list {
        let freeze = match (s["frozen_in"].as_u64(), s["freeze_point"].as_u64()) {
            (Some(g), _) => format!("locked (gen {g})"),
            (None, Some(g)) => format!("freeze point (gen {g})"),
            (None, None) => "-".to_string(),
        };
        out.push_str(&format!(
            "{:<24} {:<8} {:<22} {}\n",
            s["name"].as_str().unwrap_or("?"),
            if s["online"].as_bool().unwrap_or(false) {
                "online"
            } else {
                "offline"
            },
            freeze,
            s["taken_at"].as_str().unwrap_or("?"),
        ));
    }
    if list.iter().any(|s| s["locked"].as_bool().unwrap_or(false)) {
        out.push_str("locked snapshots live in frozen files; `vmlab worktree thaw` unlocks them\n");
    }
    for why in list.iter().filter_map(|s| s["unrestorable"].as_str()) {
        out.push_str(&format!("{why}\n"));
    }
    out
}

pub fn cmd_snapshot_delete(vm_ref: &str, name: String) -> Result<()> {
    rt()?.block_on(async {
        let (lab, vm) = split_vm_ref(vm_ref)?;
        let (_lab_name, client) = lab_client_for(lab).await?;
        client
            .send(LabRequest::SnapshotDelete {
                machine: vm,
                name: name.clone(),
            })
            .await
            .map_err(remote)?;
        println!("snapshot \"{name}\" deleted");
        Ok(())
    })
}

/// Render one raw log line according to `format`. `is_events` marks lines
/// from a structured `events.jsonl` (worth pretty-printing); plain-text VM
/// logs have no event fields. Add trusted styling only after escaping.
fn format_log_line(
    line: &str,
    is_events: bool,
    format: crate::cli::LogFormat,
    color: bool,
) -> String {
    use crate::cli::LogFormat;
    if format == LogFormat::Jsonl {
        return json(line).into_owned();
    }
    if !is_events {
        return report(line).into_owned();
    }
    let Ok(ev) = serde_json::from_str::<crate::proto::Event>(line) else {
        return report(line).into_owned();
    };
    let ts = ev.ts.with_timezone(&chrono::Local).format("%H:%M:%S");
    // Flatten the event the same way the web log stream does.
    let summary = crate::logs::format_event(&ev);
    let summary = report(&summary);
    let (event, data) = summary.split_once(' ').unwrap_or((&summary, ""));
    if color {
        format!("\x1b[2m{ts}\x1b[0m  \x1b[36m{event:<16}\x1b[0m {data}")
    } else {
        format!("{ts}  {event:<16} {data}")
    }
    .trim_end()
    .to_string()
}

/// Whether the lab has this machine. The file of a lab of a client can be out of
/// reach (F20), but a machine that ran has logs.
fn declares(lab: &str, root: &std::path::Path, machine: &str) -> Result<bool> {
    if crate::client_paths::Client::of(root).is_some() {
        let base = crate::logs::lab_dir(lab);
        return Ok(!crate::logs::machine_files(&base, machine).is_empty());
    }
    let lab = crate::instance::load(root)?.lab;
    Ok(lab.vms.iter().any(|v| v.name == machine)
        || lab.containers.iter().any(|c| c.name == machine))
}

/// `vmlab logs [lab/][vm]` — tail or dump JSON-line logs (PRD §8.3). Reads
/// the state-dir files directly so it works with no daemon running.
pub fn cmd_logs(
    target: Option<String>,
    follow: bool,
    lines: usize,
    format: crate::cli::LogFormat,
) -> Result<()> {
    let (lab, vm) = match &target {
        None => (current_lab()?.0, None),
        Some(t) => match split_vm_ref(t)? {
            (Some(lab), vm) => (lab, Some(vm)),
            // Bare name: it's a machine (VM or container) in the cwd lab if
            // that lab declares it, otherwise a lab name.
            (None, name) => match current_lab() {
                Ok((lab, root)) if declares(&lab, &root, &name)? => (lab, Some(name)),
                _ => (name, None),
            },
        },
    };

    let base = crate::logs::lab_dir(&lab);
    let existing: Vec<std::path::PathBuf> = match &vm {
        Some(vm) => crate::logs::machine_files(&base, vm),
        None => Some(base.join("events.jsonl"))
            .filter(|p| p.exists())
            .into_iter()
            .collect(),
    };
    if existing.is_empty() {
        bail!(
            "no logs found for {}{}",
            lab,
            vm.map(|v| format!("/{v}")).unwrap_or_default()
        );
    }

    let is_events = |p: &std::path::Path| p.file_name().is_some_and(|n| n == "events.jsonl");
    use std::io::IsTerminal;
    let color = format == crate::cli::LogFormat::Pretty && std::io::stdout().is_terminal();

    for path in &existing {
        // Tail from the end — a serial log can be tens of MB and only the last
        // `lines` are wanted.
        let tail = crate::logs::tail(path, lines);
        if existing.len() > 1 {
            println!("==> {} <==", path.display());
        }
        let ev = is_events(path);
        for line in &tail {
            println!("{}", format_log_line(line, ev, format, color));
        }
    }

    if follow {
        // Poll-based tail on the first file (simple, portable).
        let path = existing[0].clone();
        let ev = is_events(&path);
        let mut offset = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if len > offset {
                use std::io::{Read, Seek};
                let mut f = std::fs::File::open(&path)?;
                f.seek(std::io::SeekFrom::Start(offset))?;
                let mut buf = String::new();
                f.read_to_string(&mut buf)?;
                for line in buf.lines() {
                    println!("{}", format_log_line(line, ev, format, color));
                }
                offset = len;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        DaemonFreshness, LabRequest, PowerOp, Region, backup_notice, daemon_freshness,
        format_log_line, listed_state, not_running_status, pulling_machines, region_value,
        reload_lines, render_dns, render_snapshots, render_status, root_for,
    };
    use crate::cli::LogFormat;
    use crate::status::fixtures::{container, lab, vm};
    use crate::status::{MachineDetail, MachineStatus, PowerState, PullKind, PullStatus};
    use crate::status::{SegmentFrames, SegmentStatus};
    use serde_json::json;

    #[tokio::test]
    async fn cp_push_follows_file_and_directory_links_inside_the_client_tree() {
        use crate::proto::server::{Handler, Server, Streamer};
        use std::os::unix::fs::symlink;
        use std::sync::{Arc, Mutex};

        struct Guest(Mutex<Vec<String>>);

        #[async_trait::async_trait]
        impl Handler<LabRequest> for Guest {
            async fn handle(
                &self,
                req: LabRequest,
                _: &Streamer,
            ) -> Result<serde_json::Value, crate::proto::CommandError> {
                let LabRequest::MachinePushFile {
                    from: Some(path),
                    to,
                    ..
                } = req
                else {
                    panic!("expected a file push");
                };
                assert_eq!(std::fs::read(path).unwrap(), b"client");
                self.0.lock().unwrap().push(to);
                Ok(json!({"len": 6}))
            }
        }

        let state = tempfile::tempdir().unwrap();
        let mount = state
            .path()
            .join("clients")
            .join("a".repeat(32))
            .join("root");
        let src = mount.join("lab/tree");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir(mount.join("lab/data")).unwrap();
        std::fs::write(mount.join("lab/data/item"), b"client").unwrap();
        // Absolute links have meaning only inside the simulated client mount.
        symlink("/lab/data", src.join("folder")).unwrap();
        symlink("/lab/data/item", src.join("file")).unwrap();
        let socket = state.path().join("lab.sock");
        let guest = Arc::new(Guest(Mutex::default()));
        let _server = Server::bind(&socket, guest.clone()).await.unwrap();
        let client = super::LabClient::connect(&socket).await.unwrap();
        super::push_via_agent(&client, "a", &src, "/dest", None)
            .await
            .unwrap();
        let mut paths = guest.0.lock().unwrap();
        paths.sort();
        assert_eq!(*paths, ["/dest/file", "/dest/folder/item"]);
    }

    /// §21.3: a freeze point and a locked snapshot say so, and a list
    /// holding a locked one says what unlocks it.
    #[test]
    fn snapshot_list_marks_locks_and_freeze_points() {
        let list = vec![
            json!({"name": "early", "online": true, "taken_at": "t1", "locked": true,
                   "frozen_in": 1, "freeze_point": null}),
            json!({"name": "base", "online": false, "taken_at": "t2", "locked": false,
                   "frozen_in": null, "freeze_point": 1}),
            json!({"name": "after", "online": false, "taken_at": "t3", "locked": false}),
        ];
        let out = render_snapshots(&list);
        assert!(
            out.contains("early                    online   locked (gen 1)"),
            "{out}"
        );
        assert!(
            out.contains("base                     offline  freeze point (gen 1)"),
            "{out}"
        );
        assert!(out.contains("after                    offline  -"), "{out}");
        assert!(out.contains("vmlab worktree thaw"), "{out}");
        assert!(!render_snapshots(&list[2..]).contains("thaw"));
    }

    /// A machine at an address, since every column but `IP` is exercised by the
    /// shared fixture as it stands.
    fn addressed(
        name: &str,
        state: PowerState,
        ready: bool,
        detail: MachineDetail,
    ) -> MachineStatus {
        MachineStatus {
            ip: Some("10.0.0.5".into()),
            ..crate::status::fixtures::machine(name, state, ready, detail)
        }
    }

    /// The success line names §19.6's sentence only where a touched machine
    /// has a workspace.
    #[test]
    fn a_snapshot_success_says_it_is_no_backup_only_over_a_workspace() {
        use crate::status::fixtures::{dev, machine};
        let plain = machine("web", PowerState::Running, true, vm());
        let status = lab(vec![
            dev(machine("dev01", PowerState::Running, true, vm()), true),
            plain,
        ]);
        let notice = crate::labd::workspace::bracket::NOT_A_BACKUP;
        assert_eq!(backup_notice(&status, Some("dev01")), Some(notice));
        assert_eq!(backup_notice(&status, None), Some(notice));
        assert_eq!(backup_notice(&status, Some("web")), None);
        let no_dev = lab(vec![machine("web", PowerState::Running, true, vm())]);
        assert_eq!(backup_notice(&no_dev, None), None);
    }

    #[test]
    fn changed_host_inputs_require_a_fresh_daemon_even_with_an_unchanged_lab() {
        let mut status = lab(vec![]);
        status.host_stale = true;
        assert_eq!(
            daemon_freshness("demo", &status, ""),
            DaemonFreshness::Restart
        );
        status.machines = vec![crate::status::fixtures::machine(
            "web",
            PowerState::Running,
            false,
            vm(),
        )];
        for digest in ["", "edited"] {
            let DaemonFreshness::Refuse(why) = daemon_freshness("demo", &status, digest) else {
                panic!("a live reload would retain stale host settings");
            };
            assert!(why.contains("guest profiles") && why.contains("vmlab down"));
        }
    }

    /// A daemon that loaded the file on disk is used as it is; one that
    /// loaded an earlier file is replaced when nothing runs under it — the
    /// `down`, edit, `up` of the reported bug.
    #[test]
    fn a_daemon_running_an_edited_away_file_is_replaced_once_the_lab_is_down() {
        let m = |state| crate::status::fixtures::machine("web", state, false, vm());
        let mut status = lab(vec![m(PowerState::Stopped)]);
        status.config_digest = "loaded".into();
        assert_eq!(
            daemon_freshness("demo", &status, "loaded"),
            DaemonFreshness::Current
        );
        assert_eq!(
            daemon_freshness("demo", &status, "edited"),
            DaemonFreshness::Restart
        );
        // Unchanged, a running lab is simply used: `up` on a lab that is up.
        let mut running = lab(vec![m(PowerState::Running)]);
        running.config_digest = "loaded".into();
        assert_eq!(
            daemon_freshness("demo", &running, "loaded"),
            DaemonFreshness::Current
        );
        // Work on the stopped machine is not "nothing running": the daemon
        // stays, and the refusal names the work. Unchanged, it is used.
        status.working = vec!["the restore of web to snapshot `clean`".into()];
        let DaemonFreshness::Refuse(why) = daemon_freshness("demo", &status, "edited") else {
            panic!("a daemon at work on stopped machines was not kept");
        };
        assert!(why.contains("vmlab.wcl changed"), "{why}");
        assert!(
            why.contains("busy with the restore of web to snapshot `clean`"),
            "{why}"
        );
        assert_eq!(
            daemon_freshness("demo", &status, "loaded"),
            DaemonFreshness::Current
        );
        // With a machine running the daemon is not replaced anyway, and the
        // reload stays what it was.
        running.working = status.working.clone();
        assert_eq!(
            daemon_freshness("demo", &running, "edited"),
            DaemonFreshness::Reload
        );
    }

    /// A worktree lab's daemon that planned its clones against a freeze that
    /// has since moved is replaced like one running an edited file, but a
    /// reload cannot take a freeze: over a running machine it refuses,
    /// saying what moved.
    #[test]
    fn a_daemon_planned_against_a_moved_freeze_is_replaced() {
        let m = |state| crate::status::fixtures::machine("web", state, false, vm());
        let mut status = lab(vec![m(PowerState::Stopped)]);
        status.config_digest = "loaded".into();
        status.freeze_stale = true;
        assert_eq!(
            daemon_freshness("demo", &status, "loaded"),
            DaemonFreshness::Restart
        );
        let mut running = lab(vec![m(PowerState::Running)]);
        running.config_digest = "loaded".into();
        running.freeze_stale = true;
        let DaemonFreshness::Refuse(why) = daemon_freshness("demo", &running, "loaded") else {
            panic!("did not refuse");
        };
        assert!(why.contains("freeze"), "{why}");
        assert!(!why.contains("vmlab.wcl"), "{why}");
        assert!(why.contains("vmlab down"), "{why}");
    }

    /// A daemon from before the digest existed reports none, and is taken to
    /// be stale rather than trusted.
    #[test]
    fn a_daemon_reporting_no_digest_is_stale() {
        let status = lab(vec![crate::status::fixtures::machine(
            "web",
            PowerState::Stopped,
            false,
            vm(),
        )]);
        assert_eq!(
            daemon_freshness("demo", &status, "edited"),
            DaemonFreshness::Restart
        );
    }

    /// A fresh daemon cannot adopt a machine the old one runs, so an edit
    /// over a machine in any non-stopped state is reloaded into the running
    /// daemon instead (PRD §7.1) — never booting the old configuration, never
    /// stopping anything.
    #[test]
    fn an_edit_over_running_machines_is_reloaded() {
        let m = |name, state| crate::status::fixtures::machine(name, state, false, vm());
        for state in [
            PowerState::Running,
            PowerState::Starting,
            PowerState::Stopping,
            PowerState::Suspended,
        ] {
            let status = lab(vec![m("web", state), m("db", PowerState::Stopped)]);
            assert_eq!(
                daemon_freshness("demo", &status, "edited"),
                DaemonFreshness::Reload,
                "{state:?}"
            );
        }
    }

    /// Replacing the daemon would abandon a download it is doing, so an edit
    /// during one is reloaded too; the machine waiting on it is left pending.
    #[test]
    fn an_edit_during_a_download_is_reloaded() {
        let mut status = lab(vec![crate::status::fixtures::machine(
            "web",
            PowerState::Stopped,
            false,
            vm(),
        )]);
        status.pulls.push(PullStatus {
            machine: "web".into(),
            kind: PullKind::Template,
            reference: "ghcr.io/vmlab/win11:1".into(),
            bytes_done: 0,
            bytes_total: 0,
            percent: 0,
        });
        assert_eq!(
            daemon_freshness("demo", &status, "edited"),
            DaemonFreshness::Reload
        );
    }

    /// A moved freeze decides what the network was assembled with, which a
    /// reload never touches: over a download it refuses, naming the artefact
    /// once however many machines wait on it.
    #[test]
    fn a_moved_freeze_during_a_download_refuses() {
        let mut status = lab(vec![crate::status::fixtures::machine(
            "web",
            PowerState::Stopped,
            false,
            vm(),
        )]);
        status.freeze_stale = true;
        for machine in ["web", "web2"] {
            status.pulls.push(PullStatus {
                machine: machine.into(),
                kind: PullKind::Template,
                reference: "ghcr.io/vmlab/win11:1".into(),
                bytes_done: 0,
                bytes_total: 0,
                percent: 0,
            });
        }
        let DaemonFreshness::Refuse(why) = daemon_freshness("demo", &status, "edited") else {
            panic!("did not refuse");
        };
        assert_eq!(why.matches("ghcr.io/vmlab/win11:1").count(), 1, "{why}");
    }

    /// The lines a reload prints: one per machine, then the handlers and the
    /// forwards, each naming what happened.
    #[test]
    fn a_reload_says_what_happened_to_each_machine() {
        use crate::status::{MachineReload, PendingMachine, PendingReason, ReloadReport};
        let report = ReloadReport {
            machines: vec![
                MachineReload::Rebuilt {
                    machine: "web".into(),
                },
                MachineReload::Added {
                    machine: "cache".into(),
                },
                MachineReload::Dropped {
                    machine: "old".into(),
                },
                MachineReload::Pending(PendingMachine {
                    machine: "db".into(),
                    reason: PendingReason::Running,
                }),
            ],
            handlers: true,
            forwards: Vec::new(),
        };
        let lines = reload_lines(&report);
        assert_eq!(lines.len(), 5, "{lines:?}");
        assert!(lines[0].starts_with("web: rebuilt"), "{lines:?}");
        assert!(lines[1].starts_with("cache: added"), "{lines:?}");
        assert!(lines[2].starts_with("old: dropped"), "{lines:?}");
        assert!(lines[3].starts_with("db: pending"), "{lines:?}");
        assert!(lines[3].contains("vmlab vm restart db"), "{lines:?}");
        assert!(lines[4].contains("handlers"), "{lines:?}");
    }

    /// A daemon left up by `lab stop` is listed by what runs under it.
    #[test]
    fn lab_list_says_stopped_when_no_machine_runs() {
        let m = |state| crate::status::fixtures::machine("vm01", state, false, vm());
        let stopped = lab(vec![m(PowerState::Stopped)]);
        let booting = lab(vec![m(PowerState::Stopped), m(PowerState::Running)]);
        assert_eq!(listed_state("running", Some(&stopped)), "stopped");
        assert_eq!(listed_state("running", Some(&booting)), "running");
        // Unreachable: the registry's word stands.
        assert_eq!(listed_state("running", None), "running");
        assert_eq!(listed_state("failed", Some(&stopped)), "failed");
    }

    /// The table renders straight off a projection value — no lab, no daemon.
    /// Both kinds share one table and one `STATUS` column carrying the label
    /// the daemon derived, so the CLI and the console cannot word a machine
    /// differently.
    #[test]
    fn the_status_table_reports_fallback_reasons_without_verbose() {
        let mut vm = crate::status::fixtures::machine("old", PowerState::Stopped, false, vm());
        vm.hypervisor_fallback = Some("old: `qemu_args` requires QEMU".into());
        let status = lab(vec![vm]);
        assert!(
            render_status(&status, false).contains("hypervisor=qemu fallback: old: `qemu_args`")
        );
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["machines"][0]["hypervisor"], "qemu");
        assert_eq!(
            json["machines"][0]["hypervisor_fallback"],
            "old: `qemu_args` requires QEMU"
        );
    }

    #[test]
    fn the_status_table_reports_the_derived_label_for_both_kinds() {
        let out = render_status(
            &lab(vec![
                addressed("dc01", PowerState::Running, false, vm()),
                addressed(
                    "web",
                    PowerState::Running,
                    true,
                    container(Some(false), None),
                ),
            ]),
            false,
        );
        assert!(out.contains("lab \"demo\""), "got:\n{out}");
        assert!(out.contains("NAME"), "got:\n{out}");
        assert!(out.contains("KIND"), "got:\n{out}");
        assert!(out.contains("STATUS"), "got:\n{out}");
        // A VM that is up but not ready is booting; a container failing its
        // check is unhealthy. Neither wording is built here.
        assert!(out.contains("dc01 vm        booting"), "got:\n{out}");
        assert!(out.contains("web  container unhealthy"), "got:\n{out}");
        // The artefact each kind runs, and its address, stay on the row.
        assert!(out.contains("x86_64/win11"), "got:\n{out}");
        assert!(
            out.contains("docker.io/library/nginx:latest"),
            "got:\n{out}"
        );
        assert!(out.contains("10.0.0.5"), "got:\n{out}");
        // The raw power state is not in the default table.
        assert!(!out.contains("state="), "got:\n{out}");
    }

    /// Installed forwards get their own table, an automatic port marked as
    /// vmlab's pick; a lab with none prints no table at all.
    #[test]
    fn the_status_table_lists_forwards_and_marks_auto_ports() {
        use crate::status::ForwardStatus;
        let fwd = |machine: &str, host_port, auto| ForwardStatus {
            windows: None,
            machine: machine.into(),
            segment: "lan".into(),
            bind: None,
            host_port,
            guest: "10.0.0.5:80".into(),
            proto: "tcp".into(),
            auto,
            guest_port: 80,
            declared_port: None,
            client: None,
        };
        let mut status = lab(vec![addressed("web", PowerState::Running, true, vm())]);
        assert!(!render_status(&status, false).contains("FORWARD"));
        status.forwards = vec![fwd("web", 8080, false), fwd("web", 41234, true)];
        let out = render_status(&status, false);
        assert!(
            out.contains("FORWARD HOST         GUEST       PROTO"),
            "got:\n{out}"
        );
        assert!(
            out.contains("web     8080         10.0.0.5:80 tcp"),
            "got:\n{out}"
        );
        assert!(
            out.contains("web     41234 (auto) 10.0.0.5:80 tcp"),
            "got:\n{out}"
        );
    }

    #[test]
    fn the_status_table_says_on_which_client_a_forward_is_open() {
        use crate::status::{AtClient, ClientPortState, ForwardStatus};
        let fwd = |guest_port, host_port, state, reason: Option<&str>| ForwardStatus {
            windows: None,
            machine: "web".into(),
            segment: "lan".into(),
            bind: Some("127.0.0.1".into()),
            host_port,
            guest: format!("10.0.0.5:{guest_port}"),
            proto: "tcp".into(),
            auto: false,
            guest_port,
            declared_port: None,
            client: Some(AtClient {
                name: "laptop".into(),
                state,
                reason: reason.map(str::to_owned),
            }),
        };
        let mut status = lab(vec![addressed("web", PowerState::Running, true, vm())]);
        let taken = Some("port 8081 is taken by another program");
        status.forwards = vec![
            fwd(80, 8080, ClientPortState::Open, None),
            fwd(81, 8081, ClientPortState::Closed, taken),
            fwd(82, 0, ClientPortState::Away, None),
        ];
        let table = render_status(&status, false);
        for line in [
            "  FORWARD HOST           GUEST       PROTO OPEN ON",
            "  web     127.0.0.1:8080 10.0.0.5:80 tcp   laptop",
            "  web     127.0.0.1:8081 10.0.0.5:81 tcp   - (is not open on the client \"laptop\": \
             port 8081 is taken by another program)",
            "  web     127.0.0.1:?    10.0.0.5:82 tcp   - (cannot be used now, because the client \
             \"laptop\" is not connected)",
        ] {
            assert!(table.contains(line), "{line}\n{table}");
        }
    }

    /// A forward a worktree's port slot shifted shows its declared port in
    /// brackets, where an automatic one says `(auto)` (§21.7).
    #[test]
    fn the_status_table_marks_a_shifted_port_with_the_declared_one() {
        use crate::status::ForwardStatus;
        let mut status = lab(vec![addressed("web", PowerState::Running, true, vm())]);
        status.forwards = vec![ForwardStatus {
            windows: None,
            machine: "web".into(),
            segment: "lan".into(),
            bind: None,
            host_port: 8081,
            guest: "10.0.0.5:80".into(),
            proto: "tcp".into(),
            auto: false,
            guest_port: 80,
            declared_port: Some(8080),
            client: None,
        }];
        let out = render_status(&status, false);
        assert!(
            out.contains("web     8081 (8080) 10.0.0.5:80 tcp"),
            "got:\n{out}"
        );
    }

    /// A forward bound to one address leads its host port with it; one on
    /// every interface shows the port alone (§9.8).
    #[test]
    fn the_status_table_shows_a_forward_s_bind_address() {
        use crate::status::ForwardStatus;
        let fwd = |bind: Option<&str>, host_port, auto| ForwardStatus {
            windows: None,
            machine: "web".into(),
            segment: "lan".into(),
            bind: bind.map(str::to_string),
            host_port,
            guest: "10.0.0.5:80".into(),
            proto: "tcp".into(),
            auto,
            guest_port: 80,
            declared_port: None,
            client: None,
        };
        let mut status = lab(vec![addressed("web", PowerState::Running, true, vm())]);
        status.forwards = vec![
            fwd(Some("127.0.0.1"), 18490, false),
            fwd(Some("127.0.0.1"), 41234, true),
            fwd(None, 18491, false),
        ];
        let out = render_status(&status, false);
        assert!(
            out.contains("web     127.0.0.1:18490        10.0.0.5:80 tcp"),
            "got:\n{out}"
        );
        assert!(
            out.contains("web     127.0.0.1:41234 (auto) 10.0.0.5:80 tcp"),
            "got:\n{out}"
        );
        assert!(
            out.contains("web     18491                  10.0.0.5:80 tcp"),
            "got:\n{out}"
        );
    }

    /// A lab under worktree isolation says so under its name, with the
    /// global segments it joins under another name; any other lab does not.
    #[test]
    fn the_status_table_says_worktree_isolation() {
        use crate::status::{IsolatedGlobal, IsolationStatus};
        let mut status = lab(vec![addressed("web", PowerState::Running, true, vm())]);
        assert!(!render_status(&status, false).contains("isolation"));
        status.isolation = Some(IsolationStatus {
            role: "worktree".into(),
            worktree: Some("feat-x".into()),
            generation: 1,
            snapshot: "base".into(),
            forward_bind: "127.0.0.1".into(),
            globals: vec![IsolatedGlobal {
                segment: "corp".into(),
                joined: "corp@feat-x".into(),
            }],
        });
        let out = render_status(&status, false);
        assert!(
            out.contains(
                "worktree isolation: worktree \"feat-x\", generation 1 at \"base\"; NAT refuses \
                 host addresses, forwards bind 127.0.0.1"
            ),
            "got:\n{out}"
        );
        assert!(
            out.contains("global segment \"corp\" joins as \"corp@feat-x\""),
            "got:\n{out}"
        );
    }

    /// A machine a reload left pending is named under the table, with why
    /// and what picks the change up (PRD §7.1); a lab with none says nothing.
    #[test]
    fn the_status_table_names_pending_machines() {
        use crate::status::{PendingMachine, PendingReason};
        let mut status = lab(vec![addressed("web", PowerState::Running, true, vm())]);
        assert!(!render_status(&status, false).contains("pending"));
        status.pending = vec![PendingMachine {
            machine: "web".into(),
            reason: PendingReason::Running,
        }];
        let out = render_status(&status, false);
        assert!(
            out.contains("web: pending — still running the declaration it was started with"),
            "got:\n{out}"
        );
        assert!(out.contains("vmlab vm restart web"), "got:\n{out}");
    }

    /// `vmlab status` names which machine is the dev machine, off the same
    /// projection the console reads (§19.1) — and says nothing at all about
    /// dev machines in a lab that has none, which is most labs.
    #[test]
    fn the_status_table_names_the_dev_machine() {
        use crate::status::fixtures::dev;
        let out = render_status(
            &lab(vec![
                addressed("dc01", PowerState::Running, true, vm()),
                dev(addressed("dev01", PowerState::Running, true, vm()), true),
                dev(
                    addressed("buildbox", PowerState::Running, true, container(None, None)),
                    false,
                ),
            ]),
            false,
        );
        assert!(out.contains("DEV"), "got:\n{out}");
        assert!(out.contains("GUEST WORKSPACE"), "got:\n{out}");
        assert!(
            out.contains("dev01    yes      ./src     C:\\src"),
            "got:\n{out}"
        );
        assert!(
            out.contains("buildbox no       ./src     C:\\src"),
            "got:\n{out}"
        );

        // A lab with no dev machine gets no section at all.
        let plain = render_status(
            &lab(vec![addressed("dc01", PowerState::Running, true, vm())]),
            false,
        );
        assert!(!plain.contains("DEV"), "got:\n{plain}");
    }

    /// A halted workspace surfaces here, because `vmlab status` is where
    /// somebody looks when their editor has stopped seeing their edits — and
    /// a syncer that stopped quietly is the failure §19.6 exists to rule out.
    /// It halts **one machine**, so the machine beside it says nothing.
    #[test]
    fn a_halted_workspace_is_named_under_its_own_machine() {
        use crate::status::fixtures::{dev, halted};
        let out = render_status(
            &lab(vec![
                halted(
                    dev(addressed("dev01", PowerState::Running, true, vm()), true),
                    &["src/main.rs", ".env"],
                ),
                dev(addressed("dev02", PowerState::Running, true, vm()), false),
            ]),
            false,
        );
        assert!(
            out.contains("the workspace on \"dev01\" has stopped"),
            "got:\n{out}"
        );
        assert!(out.contains("vmlab dev sync status dev01"), "got:\n{out}");
        assert!(!out.contains("dev02\" has stopped"), "got:\n{out}");
    }

    /// `--verbose` is where the raw power state went when `STATE`/`READY`
    /// became one derived column, along with the fields only one kind has.
    #[test]
    fn verbose_adds_the_raw_state_and_the_kind_specific_fields() {
        let mut web = addressed("web", PowerState::Stopping, false, container(None, None));
        web.hypervisor = crate::config::hypervisor::HypervisorKind::Vmlab;
        let out = render_status(
            &lab(vec![
                addressed("dc01", PowerState::Running, false, vm()),
                web,
            ]),
            true,
        );
        assert!(
            out.contains(
                "state=running ready=no cached=yes hypervisor=qemu arch=x86_64 cpus=4 \
                 memory=8GiB agent=0.1.0"
            ),
            "got:\n{out}"
        );
        // Which hypervisor runs the machine (§22).
        assert!(
            out.contains("state=stopping ready=no cached=yes hypervisor=vmlab health=- exit=-"),
            "got:\n{out}"
        );
    }

    #[test]
    fn balloon_status_distinguishes_actual_ram_from_the_target() {
        let MachineDetail::Vm(mut detail) = vm() else {
            unreachable!()
        };
        detail.balloon = Some(crate::status::BalloonStatus {
            target_mib: 512,
            actual_bytes: 768 << 20,
            released_bytes: 4096,
            stats: vec![(4, 123)],
        });
        let m = addressed("vm", PowerState::Running, true, MachineDetail::Vm(detail));
        let out = super::machine_detail(&m);
        assert!(out.contains("balloon_target=512MiB balloon_actual_bytes=805306368"));
        assert!(out.contains("balloon_released_bytes=4096 balloon_stats=[(4, 123)]"));
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(serde_json::from_value::<MachineStatus>(json).unwrap(), m);
    }

    /// The agent stamp already names its component, so it is shown once
    /// rather than as `agent=agent=…`.
    #[test]
    fn verbose_shows_the_agent_stamp_without_doubling_its_prefix() {
        let MachineDetail::Vm(mut detail) = vm() else {
            unreachable!()
        };
        detail.agent_version = Some("agent=12858e1".into());
        let out = render_status(
            &lab(vec![addressed(
                "dc01",
                PowerState::Running,
                true,
                MachineDetail::Vm(detail),
            )]),
            true,
        );
        assert!(out.contains(" agent=12858e1"), "got:\n{out}");
        assert!(!out.contains("agent=agent="), "got:\n{out}");
    }

    /// A VM with a `gpu {}` names the host GPU its start picked (§5.2); a
    /// VM without one says nothing about GPUs.
    #[test]
    fn verbose_names_the_picked_host_gpu() {
        let MachineDetail::Vm(mut detail) = vm() else {
            unreachable!()
        };
        detail.host_gpu = Some("AMD1".into());
        let out = render_status(
            &lab(vec![
                addressed("gl01", PowerState::Running, true, MachineDetail::Vm(detail)),
                addressed("dc01", PowerState::Running, true, vm()),
            ]),
            true,
        );
        let lines: Vec<&str> = out.lines().filter(|l| l.contains("state=")).collect();
        assert!(lines[0].ends_with(" host_gpu=AMD1"), "got:\n{out}");
        assert!(!lines[1].contains("host_gpu"), "got:\n{out}");
        assert!(!out.contains(" qemu="), "got:\n{out}");
    }

    /// A VM on a render GPU says whether the supervisor holds it awake,
    /// right after the GPU's name (ADR-0018).
    #[test]
    fn verbose_says_whether_the_host_gpu_is_held_awake() {
        let MachineDetail::Vm(mut detail) = vm() else {
            unreachable!()
        };
        detail.host_gpu = Some("Nvidia1".into());
        detail.keepawake = Some("on".into());
        let out = render_status(
            &lab(vec![
                addressed("gl01", PowerState::Running, true, MachineDetail::Vm(detail)),
                addressed("dc01", PowerState::Running, true, vm()),
            ]),
            true,
        );
        let lines: Vec<&str> = out.lines().filter(|l| l.contains("state=")).collect();
        assert!(
            lines[0].ends_with(" host_gpu=Nvidia1 keepawake=on"),
            "got:\n{out}"
        );
        assert!(!lines[1].contains("keepawake"), "got:\n{out}");
    }

    /// A VM whose host GPU ran its own QEMU names it beside the GPU (§5.2).
    #[test]
    fn verbose_names_a_host_gpus_own_qemu() {
        let MachineDetail::Vm(mut detail) = vm() else {
            unreachable!()
        };
        detail.host_gpu = Some("Nvidia1".into());
        detail.qemu_binary = Some("/opt/qemu-vmlab/bin/qemu-system-x86_64".into());
        let out = render_status(
            &lab(vec![addressed(
                "gl01",
                PowerState::Running,
                true,
                MachineDetail::Vm(detail),
            )]),
            true,
        );
        let line = out.lines().find(|l| l.contains("state=")).unwrap();
        assert!(
            line.ends_with(" host_gpu=Nvidia1 qemu=/opt/qemu-vmlab/bin/qemu-system-x86_64"),
            "got:\n{out}"
        );
    }

    /// A VM with a `gpu {}` shows the variables its start set in QEMU's
    /// environment after `qemu=` — vmlab's own loader filter and the host
    /// GPU's `qemu_env`, by name, values in full — so whether a running VM
    /// got a host GPU's setting is read here rather than from `qemu.log`
    /// (§5.2). A VM that set none says nothing.
    #[test]
    fn verbose_shows_the_environment_a_vm_was_started_with() {
        let MachineDetail::Vm(mut detail) = vm() else {
            unreachable!()
        };
        detail.host_gpu = Some("Nvidia1".into());
        detail.qemu_binary = Some("/opt/qemu-vmlab/bin/qemu-system-x86_64".into());
        detail.qemu_env = std::collections::BTreeMap::from([
            (
                "VK_LOADER_DRIVERS_SELECT".to_string(),
                "*nvidia*".to_string(),
            ),
            (
                "RENDER_SERVER_EXEC_PATH".to_string(),
                "/opt/virgl/libexec/virgl_render_server".to_string(),
            ),
        ]);
        let out = render_status(
            &lab(vec![
                addressed("gl01", PowerState::Running, true, MachineDetail::Vm(detail)),
                addressed("dc01", PowerState::Running, true, vm()),
            ]),
            true,
        );
        let lines: Vec<&str> = out.lines().filter(|l| l.contains("state=")).collect();
        assert!(
            lines[0].ends_with(
                " qemu=/opt/qemu-vmlab/bin/qemu-system-x86_64 \
                 env=RENDER_SERVER_EXEC_PATH=/opt/virgl/libexec/virgl_render_server,\
                 VK_LOADER_DRIVERS_SELECT=*nvidia*"
            ),
            "got:\n{out}"
        );
        assert!(!lines[1].contains(" env="), "got:\n{out}");
    }

    /// `status --json` on a lab with no daemon answers in JSON too, naming
    /// the lab and that nothing runs, so a script reads one shape from both
    /// answers.
    #[test]
    fn a_lab_that_is_not_running_has_a_json_answer() {
        let v = not_running_status("ad-lab");
        assert_eq!(v["lab"], "ad-lab");
        assert_eq!(v["running"], false);
    }

    /// A machine a repair verb changed in place says so wherever its state is
    /// reported (§19.4) — and a machine nothing has touched, which is every
    /// other machine, says nothing rather than carrying `diverged=no` on every
    /// line.
    #[test]
    fn verbose_names_a_diverged_machine_and_only_that_one() {
        let mut diverged = addressed("dev01", PowerState::Running, true, vm());
        diverged.agent_diverged = true;
        let out = render_status(
            &lab(vec![
                diverged,
                addressed("dc01", PowerState::Running, true, vm()),
            ]),
            true,
        );
        let lines: Vec<&str> = out.lines().filter(|l| l.contains("state=")).collect();
        assert!(lines[0].contains("diverged=yes"), "got:\n{out}");
        assert!(!lines[1].contains("diverged"), "got:\n{out}");
    }

    /// A recording shows as its own section and, under `-v`, on the machine's
    /// detail line; a machine recording nothing says nothing about it.
    #[test]
    fn a_recording_is_named_under_its_own_machine() {
        let mut recording = addressed("vm01", PowerState::Running, true, vm());
        recording.recording = Some(crate::record::RecordingStatus {
            machine: "vm01".into(),
            path: "/r/demo.mp4".into(),
            started_at: chrono::Utc::now(),
            elapsed_secs: 42.0,
            options: crate::record::RecordOptions::default(),
        });
        let out = render_status(
            &lab(vec![
                recording,
                addressed("dc01", PowerState::Running, true, vm()),
            ]),
            true,
        );
        assert!(out.contains("RECORDING"), "got:\n{out}");
        let section = out
            .lines()
            .find(|l| l.contains("42s  /r/demo.mp4"))
            .expect("section row");
        assert!(section.trim_start().starts_with("vm01"), "got:\n{out}");
        let lines: Vec<&str> = out.lines().filter(|l| l.contains("state=")).collect();
        assert!(lines[0].contains("recording=/r/demo.mp4"), "got:\n{out}");
        assert!(!lines[1].contains("recording"), "got:\n{out}");
    }

    /// A machine with no address reads as `-` rather than shifting the columns.
    #[test]
    fn a_machine_without_an_address_still_lines_up() {
        let mut stopped = addressed("dc01", PowerState::Stopped, false, vm());
        stopped.ip = None;
        let out = render_status(&lab(vec![stopped]), false);
        assert!(
            out.contains("dc01 vm        stopped -  x86_64/win11"),
            "got:\n{out}"
        );
    }

    /// The segment table surfaces the drop counter — a non-zero value is the
    /// only warning a user gets that the fabric is shedding frames under load.
    #[test]
    fn the_segment_table_reports_dropped_frames() {
        let mut status = lab(Vec::new());
        status.segments.push(SegmentStatus {
            name: "lan".into(),
            subnet: "10.0.0.0/24".into(),
            gateway: "10.0.0.1".into(),
            nat: true,
            dhcp: false,
            global: false,
            connect: None,
            peer_connected: None,
            frames: SegmentFrames {
                dropped: 17,
                ..SegmentFrames::default()
            },
        });
        let out = render_status(&status, false);
        assert!(out.contains("DROPPED"), "got:\n{out}");
        assert!(
            out.contains("lan     10.0.0.0/24        10.0.0.1        on/off   17"),
            "got:\n{out}"
        );
    }

    /// Downloads in flight are reported too, so `up` looking stuck can be told
    /// apart from `up` being slow.
    #[test]
    fn downloads_in_flight_are_listed_with_progress() {
        let mut status = lab(Vec::new());
        status.pulls.push(PullStatus {
            machine: "dc01".into(),
            kind: PullKind::Template,
            reference: "ghcr.io/vmlab/win11:1".into(),
            bytes_done: 512,
            bytes_total: 1024,
            percent: 50,
        });
        let out = render_status(&status, false);
        assert!(
            out.contains("dc01    template  50%      ghcr.io/vmlab/win11:1"),
            "got:\n{out}"
        );
    }

    /// Nothing running is a table with no rows, not a panic or a stray header.
    #[test]
    fn an_empty_lab_renders_just_its_name() {
        assert_eq!(render_status(&lab(Vec::new()), true), "lab \"demo\"\n");
    }

    /// What `vmlab vm|container start|stop|restart` puts on the wire. Both
    /// nouns route here, so this is the whole mapping — and `--force` is the
    /// difference between a graceful stop and a kill, so it has to reach the
    /// request rather than stopping at the verb.
    #[test]
    fn power_ops_build_their_documented_requests() {
        assert_eq!(
            PowerOp::Start.request("dc01".into(), true, Vec::new()),
            // Start has nothing to force.
            LabRequest::MachineStart {
                machine: "dc01".into(),
                record: Vec::new(),
            }
        );
        assert_eq!(
            PowerOp::Stop.request("dc01".into(), true, Vec::new()),
            LabRequest::MachineStop {
                machine: "dc01".into(),
                force: true,
            }
        );
        assert_eq!(
            PowerOp::Restart.request("dc01".into(), false, Vec::new()),
            LabRequest::MachineRestart {
                machine: "dc01".into(),
                force: false,
                record: Vec::new(),
            }
        );
    }

    #[test]
    fn region_value_validates_arity() {
        assert_eq!(region_value(None).unwrap(), None);
        assert_eq!(
            region_value(Some(vec![1, 2, 3, 4]))
                .unwrap()
                .map(Region::as_tuple),
            Some((1, 2, 3, 4))
        );
        assert!(region_value(Some(vec![1, 2, 3])).is_err());
        assert!(region_value(Some(vec![1, 2, 3, 4, 5])).is_err());
    }

    #[test]
    fn guest_controls_are_escaped_before_log_styling() {
        let text = "guest\x1b[2J\u{9b}31m";
        let line = json!({
            "event": "script.log",
            "ts": "2026-06-21T14:32:01Z",
            "data": {"message": text}
        })
        .to_string();
        let styled = format_log_line(&line, true, LogFormat::Pretty, true);
        assert!(styled.contains("\x1b[36mscript.log"));
        assert!(styled.contains("guest\\u{1b}[2J\\u{9b}31m"));
        for events in [true, false] {
            let plain = format_log_line(text, events, LogFormat::Pretty, false);
            assert_eq!(plain, "guest\\u{1b}[2J\\u{9b}31m");
        }
    }

    #[test]
    fn exec_stream_keeps_separate_offsets_and_recovers_gaps_from_the_reply() {
        let (mut out, mut err) = (0, 0);
        let mut take = |chunk| super::exec_chunk(chunk, &mut out, &mut err);
        assert_eq!(take("stdout:0:é:"), Some(("é:", false)));
        assert_eq!(take("stderr:0:x"), Some(("x", true)));
        assert_eq!(take("stdout:4:z"), None);
        assert_eq!(&"é:yz"[out..], "yz");
        assert_eq!(err, 1);
    }

    #[test]
    fn pretty_formats_events_without_color() {
        let line = json!({
            "event": "vm.started",
            "ts": "2026-06-21T14:32:01Z",
            "data": {"vm": "web01", "pid": 12345}
        })
        .to_string();
        let out = format_log_line(&line, true, LogFormat::Pretty, false);
        assert!(out.contains("vm.started"), "got: {out}");
        assert!(out.contains("vm=web01"), "got: {out}");
        assert!(out.contains("pid=12345"), "got: {out}");
        // No ANSI escapes when color is disabled.
        assert!(!out.contains('\x1b'), "got: {out}");
    }

    #[test]
    fn jsonl_returns_input_verbatim() {
        let line = r#"{"event":"vm.ready","ts":"2026-06-21T14:32:09Z"}"#;
        assert_eq!(format_log_line(line, true, LogFormat::Jsonl, false), line);
    }

    #[test]
    fn plain_text_passes_through_in_pretty() {
        let line = "qemu: some raw serial output";
        assert_eq!(
            format_log_line(line, false, LogFormat::Pretty, true),
            line,
            "non-events lines must pass through untouched"
        );
    }

    #[test]
    fn unparseable_events_line_falls_back_to_raw() {
        let line = "not json at all";
        assert_eq!(format_log_line(line, true, LogFormat::Pretty, false), line);
    }

    /// The DNS report renders off the `dns.table` payload. All three kinds of
    /// rule land in one table: a name that will not resolve is answered by
    /// whichever of them matched, so a reader should not have to join tables
    /// to find out which.
    #[test]
    fn the_dns_table_lists_records_wildcards_and_sinkholes_together() {
        let out = render_dns(&json!({
            "segments": [{
                "segment": "lan",
                "zone": {
                    "suffix": "vmlab.internal",
                    "records": [
                        {"name": "dc01.lan.vmlab.internal", "ip": "10.0.0.10", "kind": "dynamic"},
                        {"name": "intranet.corp", "ip": "10.0.0.5", "kind": "static"},
                    ],
                    "wildcards": [{"id": 1, "pattern": "*.corp", "ip": "10.0.0.6"}],
                    "sinkholes": [{"id": 2, "pattern": "*.telemetry.example", "mode": "nxdomain"}],
                },
            }],
        }));
        assert!(
            out.contains("segment \"lan\" — zone vmlab.internal"),
            "got:\n{out}"
        );
        assert!(
            out.contains("dc01.lan.vmlab.internal 10.0.0.10 dynamic"),
            "got:\n{out}"
        );
        assert!(
            out.contains("intranet.corp           10.0.0.5  static"),
            "got:\n{out}"
        );
        assert!(
            out.contains("*.corp                  10.0.0.6  wildcard"),
            "got:\n{out}"
        );
        // A sinkhole answers with nothing, so it has no address — but the mode
        // decides how the guest fails, so it stays on the row.
        assert!(
            out.contains("*.telemetry.example     -         sinkhole/nxdomain"),
            "got:\n{out}"
        );
    }

    /// Segments with no local zone are omitted by the daemon, so a lab whose
    /// segments all delegate reads as a sentence rather than a bare header.
    #[test]
    fn a_lab_serving_no_dns_says_so() {
        assert_eq!(
            render_dns(&json!({"segments": []})),
            "no segment in this lab serves DNS\n"
        );
    }

    /// A segment whose zone is empty is still worth naming: it serves DNS, it
    /// just knows nothing yet.
    #[test]
    fn an_empty_zone_is_named_rather_than_skipped() {
        let out = render_dns(&json!({
            "segments": [{
                "segment": "dmz",
                "zone": {"suffix": "vmlab.internal", "records": [], "wildcards": [], "sinkholes": []},
            }],
        }));
        assert_eq!(
            out,
            "segment \"dmz\" — zone vmlab.internal\n  (no records)\n"
        );
    }

    /// What an interrupted `vmlab pull` cancels. `status` reports one row per
    /// machine waiting on a download, so two machines sharing one template
    /// appear twice — and each machine is cancelled once.
    #[test]
    fn an_interrupted_pull_cancels_each_waiting_machine_once() {
        let mut status = lab(Vec::new());
        status.pulls = downloading(&["dc01", "web", "dc01"]);
        assert_eq!(pulling_machines(&status, &[]), vec!["dc01", "web"]);
        assert!(pulling_machines(&lab(Vec::new()), &[]).is_empty());
    }

    /// `vmlab pull web` cancels `web`'s download and nothing else. The lab may
    /// be downloading for a machine this invocation never named — the console
    /// or a second terminal started it — and walking away from that one is
    /// right where cancelling it is not.
    #[test]
    fn an_interrupted_pull_leaves_downloads_it_did_not_ask_for_alone() {
        let mut status = lab(Vec::new());
        status.pulls = downloading(&["dc01", "web"]);
        assert_eq!(pulling_machines(&status, &["web".to_string()]), vec!["web"]);
        // A machine that is named but is not downloading has nothing to cancel.
        assert!(pulling_machines(&status, &["ghost".to_string()]).is_empty());
    }

    /// One in-flight download per named machine, as `status` reports them.
    fn downloading(machines: &[&str]) -> Vec<PullStatus> {
        machines
            .iter()
            .map(|machine| PullStatus {
                machine: (*machine).into(),
                kind: PullKind::Template,
                reference: format!("ghcr.io/vmlab/{machine}:1"),
                bytes_done: 1,
                bytes_total: 2,
                percent: 50,
            })
            .collect()
    }

    #[test]
    fn root_for_matches_by_name() {
        let labs = vec![
            json!({"name": "alpha", "root": "/labs/alpha", "state": "running"}),
            json!({"name": "beta", "root": "/labs/beta", "state": "failed"}),
        ];
        assert_eq!(
            root_for(&labs, "beta").unwrap(),
            std::path::PathBuf::from("/labs/beta")
        );
        assert!(root_for(&labs, "gamma").is_none());
        assert!(root_for(&[], "alpha").is_none());
    }

    const DESTROY_HELPER: &str = "VMLAB_TEST_DESTROY_HELPER";
    const DESTROY_ROOT: &str = "VMLAB_TEST_DESTROY_ROOT";

    /// A supervisor for the destroy verbs: it lists one lab, `l`, and notes at
    /// each `lab.release` whether the lab's directory was still there.
    struct ReleaseRecorder {
        root: std::path::PathBuf,
        fail: bool,
        seen: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
    }

    #[async_trait::async_trait]
    impl crate::proto::server::Handler<crate::proto::SupRequest> for ReleaseRecorder {
        async fn handle(
            &self,
            req: crate::proto::SupRequest,
            _s: &crate::proto::server::Streamer,
        ) -> Result<serde_json::Value, crate::proto::CommandError> {
            use crate::proto::SupRequest;
            match req {
                SupRequest::Ping {} => Ok(json!("pong")),
                SupRequest::Version {} => Ok(json!(crate::version::BUILD)),
                SupRequest::Status {} => Ok(json!([
                    {"name": "l", "root": self.root, "pid": 1, "state": "failed"}
                ])),
                SupRequest::LabRelease { name } => {
                    assert_eq!(name, "l");
                    self.seen
                        .lock()
                        .unwrap()
                        .push(crate::paths::lab_local_dir(&self.root).exists());
                    if self.fail {
                        Err(crate::proto::CommandError::conflict(
                            "lab daemon for l did not exit after SIGKILL",
                        ))
                    } else {
                        Ok(json!(true))
                    }
                }
                _ => Err(crate::proto::CommandError::conflict(
                    "not served by the test's supervisor",
                )),
            }
        }
    }

    /// Run [`destroy_helper`] for `case` in a child with scratch XDG
    /// directories and a scratch lab root, so the paths and the working
    /// directory of this process are untouched.
    fn run_destroy_helper(case: &str) {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::lab::tests::destroy_helper",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(DESTROY_HELPER, case)
            .env(DESTROY_ROOT, scratch.path().join("lab"))
            .env("XDG_RUNTIME_DIR", scratch.path().join("run"))
            .env("XDG_STATE_HOME", scratch.path().join("state"))
            .env("XDG_DATA_HOME", scratch.path().join("data"))
            .env("XDG_CONFIG_HOME", scratch.path().join("config"))
            .env_remove("VMLAB_INSTANCE")
            .env_remove("VMLAB_WORK_DIR")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "helper failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Lab-lifecycle F22: with no answering daemon, `vmlab lab destroy
    /// <name>` removed `.vmlab/` and asked for the release afterwards, so a
    /// daemon that was starting, or the guests of one that crashed, lost
    /// their files while they ran. The release must come while the directory
    /// is still there.
    #[test]
    fn a_lab_destroy_releases_before_it_removes() {
        run_destroy_helper("lab-destroy-order");
    }

    #[test]
    fn offline_destroy_removes_machine_runtime_dirs() {
        run_destroy_helper("destroy-order");
    }

    /// Lab-lifecycle F22: `vmlab destroy` discarded the release's result, so
    /// a release that failed (a daemon that survives SIGKILL, an orphan that
    /// cannot be killed) was followed by the removal and "destroyed".
    #[test]
    fn a_destroy_stops_at_a_failed_release() {
        run_destroy_helper("destroy-failed-release");
    }

    /// Lab-lifecycle F22, the same for the verb by lab name.
    #[test]
    fn a_lab_destroy_stops_at_a_failed_release() {
        run_destroy_helper("lab-destroy-failed-release");
    }

    /// A lab `l` with a `.vmlab/` and no daemon, a [`ReleaseRecorder`] on the
    /// supervisor socket, and the destroy verb the case names.
    #[test]
    #[ignore = "subprocess helper for the lab-lifecycle F22 tests"]
    fn destroy_helper() {
        let Ok(case) = std::env::var(DESTROY_HELPER) else {
            return;
        };
        let root = std::path::PathBuf::from(std::env::var_os(DESTROY_ROOT).unwrap());
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        std::fs::write(
            root.join("vmlab.wcl"),
            "import <vmlab.wcl>\nlab \"l\" { vm \"a\" { template = \"x86_64/t\" } }\n",
        )
        .unwrap();
        let lab_local = crate::paths::lab_local_dir(&root);
        std::fs::create_dir_all(lab_local.join("vms/a")).unwrap();
        std::fs::write(lab_local.join("vms/a/disk.qcow2"), b"disk").unwrap();

        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        use crate::paths::{MachineKind, lab_socket, machine_runtime_dir};
        let vm = machine_runtime_dir("l", MachineKind::Vm, "a");
        let container = machine_runtime_dir("l", MachineKind::Container, &"c".repeat(63));
        let other = machine_runtime_dir("other", MachineKind::Vm, "a");
        for dir in [&vm, &container, &other] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("agent.sock"), b"").unwrap();
        }
        let control = lab_socket("l");
        std::fs::write(&control, b"").unwrap();
        let fail = case.ends_with("failed-release");
        let serving = tokio::runtime::Runtime::new().unwrap();
        let _server = serving
            .block_on(crate::proto::server::Server::bind(
                &crate::paths::supervisor_socket(),
                std::sync::Arc::new(ReleaseRecorder {
                    root: root.clone(),
                    fail,
                    seen: seen.clone(),
                }),
            ))
            .unwrap();

        let result = match case.as_str() {
            "destroy-order" | "destroy-failed-release" => {
                std::env::set_current_dir(&root).unwrap();
                super::cmd_destroy(false)
            }
            _ => super::cmd_lab_destroy("l", false),
        };
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen.first(),
            Some(&true),
            "the first release must find the lab directory in place: {seen:?}, {result:?}"
        );
        if fail {
            let err = result.expect_err("the destroy went on past a failed release");
            assert!(
                format!("{err:#}").contains("did not exit after SIGKILL"),
                "{err:#}"
            );
            assert!(
                lab_local.join("vms/a/disk.qcow2").exists(),
                "the lab directory was removed after a failed release"
            );
        } else {
            result.expect("the destroy failed");
            assert!(!lab_local.exists(), "the lab directory is still there");
        }
        assert!(control.exists());
        assert!(other.join("agent.sock").exists());
        for dir in [vm, container] {
            assert_eq!(dir.exists(), fail, "{}", dir.display());
            assert_eq!(dir.join("agent.sock").exists(), fail);
        }
    }
}
