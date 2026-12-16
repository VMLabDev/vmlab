//! vmlab-cinit — PID 1 of an OCI-container micro-VM.
//!
//! Boot sequence:
//!  1. mount /proc, /sys, /dev; load the kernel modules the asset ships
//!  2. parse `vmlab.root=` / `vmlab.scratch=` from the kernel cmdline
//!  3. squashfs (RO) + ext4 scratch (mkfs on first boot) → overlay /rootfs
//!  4. open the `vmlab.ctl.0` virtio port; emit `boot` (repeating) until the
//!     host answers with the `spec` command (ContainerSpec)
//!  5. mount runtime filesystems, write identity files; mount virtiofs
//!     volumes (proto v4 — vhost-user-fs devices the host attached; its
//!     virtiofsd migrates state through the snapshot, PRD §18)
//!  6. loopback + DHCP per NIC (busybox udhcpc — see net.rs), emit `net_up`
//!  7. mount CIFS volumes from the segment gateway (network must be up;
//!     the fallback when the host has no virtiofsd)
//!  8. in idle mode emit `idle` and wait for stop; otherwise resolve user,
//!     build env, clone namespaces + exec the container, and emit `started`
//!  9. reap children; when a workload container exits: emit `exited`, power off
//!
//! Any fatal init error prints to the console and powers off, so the host's
//! missing-`exited` handling classifies the VM as crashed.

mod cmdline;
mod container;
mod ctl;
mod health;
mod mounts;
mod net;
mod reap;
mod sig;
mod users;
mod util;

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::sys::signal::{Signal, kill};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;

use vmlab_cinit_proto::{ContainerSpec, CtlCommand, CtlEvent, PROTO_VERSION, RuntimeMode};

use crate::util::{Result, power_off};

fn main() {
    println!("vmlab-cinit: starting (proto v{PROTO_VERSION})");
    if let Err(e) = run() {
        eprintln!("vmlab-cinit: FATAL: {e}");
    }
    power_off();
}

/// Announce boot until the host answers with the spec. The `boot` line
/// repeats each second: with `server=on,wait=off` chardevs, lines written
/// before the host attaches are dropped, so a single announcement could be
/// lost. Commands other than `spec` are meaningless this early; `stop` aborts
/// boot.
fn wait_for_spec(ctl: &ctl::Ctl) -> Result<ContainerSpec> {
    if !ctl.available() {
        return Err("ctl port vmlab.ctl.0 absent — cannot receive the container spec".into());
    }
    loop {
        ctl.emit(&CtlEvent::Boot {
            proto_version: PROTO_VERSION,
        });
        match ctl.recv_command(Duration::from_secs(1)) {
            Some(CtlCommand::Spec { spec }) => return Ok(*spec),
            Some(CtlCommand::Stop { .. }) => return Err("stop requested before spec".into()),
            Some(_) | None => {}
        }
    }
}

/// Start `vmlab-agent --container` (interactive terminals, streaming exec,
/// file transfer — the `vmlab.agent.0` port; see guest/agent-proto). The
/// agent joins the workload namespaces per session via `setns_pid`; in idle
/// mode there are none and sessions plainly chroot into the rootfs. Returns
/// the agent's pid so callers can respawn it if it ever dies.
fn spawn_agent(
    spec: &ContainerSpec,
    env: &[(String, String)],
    setns_pid: Option<u32>,
) -> Option<Pid> {
    const AGENT: &str = "/vmlab-agent";
    const CONFIG: &str = "/run/vmlab-agent.json";
    if !std::path::Path::new(AGENT).exists() {
        println!("vmlab-cinit: no vmlab-agent in initramfs, skipping");
        return None;
    }
    let config = vmlab_agent_proto::ContainerConfig {
        rootfs: mounts::ROOTFS.to_string(),
        setns_pid,
        env: env.to_vec(),
        workdir: spec.workdir.clone(),
        // §19.2's container floor: sessions land as the workload's own user
        // unless a `login {}` says otherwise.
        user: spec.user.clone(),
    };
    let json = match serde_json::to_string(&config) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("vmlab-cinit: warning: cannot serialise agent config: {e}");
            return None;
        }
    };
    if let Err(e) = std::fs::write(CONFIG, json) {
        eprintln!("vmlab-cinit: warning: cannot write {CONFIG}: {e}");
        return None;
    }
    match Command::new(AGENT).args(["--container", CONFIG]).spawn() {
        Ok(child) => {
            println!("vmlab-cinit: vmlab-agent running (pid {})", child.id());
            Some(Pid::from_raw(child.id() as i32))
        }
        Err(e) => {
            eprintln!("vmlab-cinit: warning: vmlab-agent failed to start: {e}");
            None
        }
    }
}

/// Idle has no image entrypoint. Terminate the agent and sessions together,
/// then reap the agent and any orphans it leaves to PID 1 before power-off.
fn stop_idle(target: Pid, grace: Duration) -> Result<()> {
    let start = Instant::now();
    let _ = kill(target, Signal::SIGTERM);
    loop {
        match waitpid(target, Some(WaitPidFlag::WNOHANG)) {
            Err(Errno::ECHILD) => return Ok(()),
            Ok(WaitStatus::StillAlive) => {
                let remaining = grace.saturating_sub(start.elapsed());
                thread::sleep(remaining.min(Duration::from_millis(20)));
            }
            Ok(_) | Err(Errno::EINTR) => {}
            Err(e) => return Err(format!("waitpid: {e}")),
        }
        if start.elapsed() >= grace {
            let _ = kill(target, Signal::SIGKILL);
            return Ok(());
        }
    }
}

fn run() -> Result<()> {
    // -- filesystems ---------------------------------------------------------
    mounts::mount_early()?;
    mounts::load_modules()?;
    let devices = cmdline::read()?;
    mounts::mount_container_root(&devices.root, &devices.scratch)?;

    // -- ctl channel + spec ---------------------------------------------------
    let ctl = Arc::new(ctl::Ctl::open());
    let spec = wait_for_spec(&ctl)?;

    mounts::mount_rootfs_runtime()?;
    mounts::install_shell_fallback();
    mounts::write_identity(&spec.hostname)?;

    // -- virtiofs volumes (device mounts — no network needed) ------------------
    for vol in spec.volumes.iter().filter(|v| v.tag.is_some()) {
        let tag = vol.tag.as_deref().expect("filtered on tag");
        mounts::mount_virtiofs(tag, &vol.target, vol.read_only)?;
    }

    // -- networking ----------------------------------------------------------
    net::loopback_up()?;
    for n in 0..spec.nics {
        let lease = net::dhcp_up(n)?;
        if n == 0
            && let Some(ip) = lease
        {
            ctl.emit(&CtlEvent::NetUp { ip });
        }
    }
    if spec.nics > 0 {
        // An image whose resolv.conf cannot be written (F56) still boots.
        if let Err(e) = net::write_resolv_conf(spec.nics) {
            eprintln!("vmlab-cinit: warning: /etc/resolv.conf not written: {e}");
        }
    }

    // -- CIFS volumes (network mounts — after DHCP) ----------------------------
    if spec.volumes.iter().any(|v| v.tag.is_none()) {
        let smb = spec
            .smb
            .as_ref()
            .ok_or("spec declares CIFS volumes but no smb coordinates")?;
        for vol in spec.volumes.iter().filter(|v| v.tag.is_none()) {
            mounts::mount_volume(smb, &vol.share, &vol.target, vol.read_only)?;
        }
    }

    if spec.mode == RuntimeMode::Idle {
        println!("vmlab-cinit: idle mode; OCI entrypoint and cmd are disabled");
        // Terminals/exec in idle mode chroot into the prepared rootfs (no
        // workload namespaces exist).
        let idle_env = container::build_env(&spec, None);
        if !ctl.begin_launch() {
            return Ok(());
        }
        let mut agent_pid = spawn_agent(&spec, &idle_env, None);
        ctl.emit(&CtlEvent::Idle);
        // Keep respawn and stop on the same thread. Once stop wins, never
        // start a fresh agent while its sessions are shutting down.
        let poll = Duration::from_millis(100);
        let mut timeout = poll;
        loop {
            match ctl.recv_command(timeout) {
                Some(CtlCommand::Stop { grace_secs }) => {
                    // In this dedicated micro-VM PID 1 owns every session,
                    // including detached processes in other process groups.
                    if Pid::this().as_raw() != 1 {
                        return Err("idle stop requires PID 1".into());
                    }
                    return stop_idle(Pid::from_raw(-1), Duration::from_secs(grace_secs));
                }
                Some(CtlCommand::Resync) => ctl.resync(),
                Some(CtlCommand::Spec { .. }) => {
                    eprintln!("vmlab-cinit: warning: spec received after boot, ignoring");
                }
                None => {}
            }
            timeout = poll;
            match waitpid(None::<Pid>, Some(WaitPidFlag::WNOHANG)) {
                Ok(status) => {
                    if let Some((pid, code)) = reap::exit_code(&status) {
                        timeout = Duration::ZERO;
                        eprintln!("vmlab-cinit: idle child {pid} exited with code {code}");
                        if Some(Pid::from_raw(pid)) == agent_pid {
                            thread::sleep(Duration::from_millis(500));
                            agent_pid = spawn_agent(&spec, &idle_env, None);
                        }
                    }
                }
                Err(Errno::EINTR | Errno::ECHILD) => {}
                Err(e) => return Err(format!("waitpid: {e}")),
            }
        }
    }

    // -- container -----------------------------------------------------------
    let user = match &spec.user {
        Some(u) => Some(users::resolve_user_in_rootfs(u, mounts::ROOTFS)?),
        None => None,
    };
    let env = container::build_env(&spec, user.as_ref());
    let stop_signal = match &spec.stop_signal {
        Some(name) => sig::parse_signal(name)?,
        None => libc::SIGTERM,
    };

    let reaper = Arc::new(reap::Reaper::default());
    let exited = Arc::new(AtomicBool::new(false));

    if !ctl.begin_launch() {
        return Ok(());
    }
    let process = container::spawn(&spec, user.as_ref(), &env)?;
    let child = process.pid;
    // Interactive terminal/exec sessions (vmlab-agent) join the workload's
    // PID and mount namespaces, then chroot into its rootfs. Respawned via
    // the reaper if it ever dies.
    let setns_pid = child.as_raw() as u32;
    if let Some(mut exit) = reaper.spawn(|| spawn_agent(&spec, &env, Some(setns_pid))) {
        let spec = spec.clone();
        let env = env.clone();
        let reaper = reaper.clone();
        thread::spawn(move || {
            while exit.recv().is_ok() {
                eprintln!("vmlab-cinit: vmlab-agent died; respawning");
                thread::sleep(Duration::from_millis(500));
                match reaper.spawn(|| spawn_agent(&spec, &env, Some(setns_pid))) {
                    Some(rx) => exit = rx,
                    None => return,
                }
            }
        });
    }
    ctl.emit(&CtlEvent::Started {
        pid: child.as_raw() as u32,
    });

    // Host commands: Stop = graceful signal now, SIGKILL after the grace;
    // Resync replays lifecycle events after an online snapshot restore. A
    // duplicate Spec is ignored.
    {
        let exited = exited.clone();
        let ctl_replay = ctl.clone();
        ctl.spawn_dispatcher(move |cmd| match cmd {
            CtlCommand::Stop { grace_secs } => {
                println!("vmlab-cinit: stop requested (grace {grace_secs}s)");
                // SAFETY: child supplies the workload PID and stop_signal is
                // a validated Linux signal number.
                unsafe { libc::kill(child.as_raw(), stop_signal) };
                let exited = exited.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_secs(grace_secs));
                    if !exited.load(Ordering::SeqCst) {
                        println!("vmlab-cinit: grace expired, killing container");
                        let _ = kill(child, Signal::SIGKILL);
                    }
                });
            }
            CtlCommand::Resync => {
                println!("vmlab-cinit: resync requested");
                ctl_replay.resync();
            }
            CtlCommand::Spec { .. } => {
                eprintln!("vmlab-cinit: warning: spec received after boot, ignoring");
            }
        });
    }

    if let Some(hc) = &spec.healthcheck {
        health::spawn(
            hc,
            &env,
            container::ExecIdentity::new(spec.workdir.as_deref(), user.as_ref())?,
            ctl.clone(),
            reaper.clone(),
            exited.clone(),
            process.namespaces.clone(),
        )?;
    }

    // -- reap loop (main thread) ---------------------------------------------
    // Sole waitpid(-1) caller: routes non-container exits (healthcheck runs,
    // a dying vmlab-agent) through the reaper, breaks when the container is done.
    let code = loop {
        match reaper.reap() {
            Ok(status) => {
                if let Some((pid, code)) = reap::exit_code(&status)
                    && pid == child.as_raw()
                {
                    break code;
                }
            }
            Err(Errno::EINTR) => {}
            // No children at all — should not happen while the container
            // lives, but don't busy-spin if it somehow does.
            Err(Errno::ECHILD) => thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("waitpid: {e}")),
        }
    };
    exited.store(true, Ordering::SeqCst);
    println!("vmlab-cinit: container exited with code {code}");
    ctl.emit(&CtlEvent::Exited { code });
    // Bounded flush so `exited` reaches a connected host; power_off() (via
    // main) then syncs and drops the machine.
    ctl.drain(Duration::from_secs(2));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;

    #[test]
    fn idle_stop_allows_cleanup_and_reaps_before_poweroff() {
        let mut child = Command::new("sh")
            .args([
                "-euc",
                "trap 'printf done; exit 0' TERM; printf ready; while :; do :; done",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = child.stdout.take().unwrap();
        let mut ready = [0; 5];
        output.read_exact(&mut ready).unwrap();
        let pid = Pid::from_raw(child.id() as i32);
        drop(child); // stop_idle owns waitpid.
        stop_idle(pid, Duration::from_secs(5)).unwrap();
        assert_eq!(waitpid(pid, Some(WaitPidFlag::WNOHANG)), Err(Errno::ECHILD));
        let mut cleanup = String::new();
        output.read_to_string(&mut cleanup).unwrap();
        assert_eq!(cleanup, "done");
    }

    #[test]
    fn idle_stop_kills_a_child_that_ignores_term_after_grace() {
        let mut child = Command::new("sh")
            .args(["-euc", "trap '' TERM; printf ready; exec sleep 10"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = child.stdout.take().unwrap();
        output.read_exact(&mut [0; 5]).unwrap();
        let pid = Pid::from_raw(child.id() as i32);
        let grace = Duration::from_millis(50);
        let start = Instant::now();
        stop_idle(pid, grace).unwrap();
        assert!(start.elapsed() >= grace);
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
}
