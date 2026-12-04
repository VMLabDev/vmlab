//! What only Linux answers: the virtio port found through `/sys`, metrics
//! from `/proc`, `os-release`, the init system that brings the guest down,
//! a clipboard through `wl-copy`/`xclip` when a display is reachable, and
//! the features only Linux serves — the workspace watch, process trees and
//! shared apps over waypipe and X11.

use std::fs;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use vmlab_agent_proto::{DiskUsage, OsInfo, PORT_NAME, ShutdownMode, features};

use super::login::Account;
use super::{CpuSample, Port};

/// What the handshake calls this kernel.
pub(super) const NAME: &str = "linux";

pub(super) fn child_pids(pid: libc::pid_t) -> Vec<libc::pid_t> {
    fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|pid| pid.parse().ok())
        .collect()
}

/// What a Linux agent serves beyond every Unix agent's set.
pub(super) const FEATURES: &[&str] = &[
    features::WATCH,
    features::TREE,
    // Whether `waypipe` is installed is the login's business, and the host
    // learns it from the open failing; X11 needs nothing.
    features::APP_WAYPIPE,
    features::APP_LOG_SPLIT,
    features::APP_X11,
];

/// The `PATH` a login gets, from `login.defs`' own two answers: `ENV_SUPATH`
/// for uid 0 and `ENV_PATH` for everyone else. Taken from there rather than
/// invented because a login shell that cannot find `ip` — or that *can* find
/// it when a real login could not — is a difference a developer will hit and
/// not be able to explain.
///
/// `SUPATH` doubles as what the agent's own root sessions get, so root's
/// `PATH` is one string rather than two that have to be kept equal.
pub(super) const SUPATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
pub(super) const USER_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// root's home, where the agent's own terminal starts.
pub(super) const ROOT_HOME: &str = "/root";

/// The interactive shells tried, in order, for a terminal that names none.
pub(super) const SHELLS: &[&str] = &["/bin/bash", "/usr/bin/bash", "/bin/sh"];

/// The property vmlab-hv's firmware stage writes on a board machine (phase
/// raspi RV3): the path of the device tree node of the agent's UART, the
/// mini UART of a Raspberry Pi of group B1 or B2.
const AGENT_UART_PROPERTY: &str = "/sys/firmware/devicetree/base/chosen/vmlab,agent-uart";

/// Where the kernel shows the device tree it booted with.
const DEVICE_TREE: &str = "/sys/firmware/devicetree/base";

/// The agent port: the UART a board's device tree names, the virtio-serial
/// port by name, or COM1 on a machine with no virtio-serial controller but a
/// UART (PRD §7.4).
pub(super) fn find_port() -> Option<Port> {
    if let Ok(node) = fs::read(AGENT_UART_PROPERTY) {
        // Named, but no tty of it yet: its driver has not bound. The caller
        // retries; the virtio port and COM1 are not this machine's.
        let path = tty_of_node(Path::new("/sys/class/tty"), Path::new(DEVICE_TREE), &node)?;
        return Some(Port {
            note: Some(format!(
                "the board's tree names {} for the agent; serving on {}",
                dt_string(&node),
                path.display()
            )),
            path,
            tty: true,
        });
    }
    let com1 = PathBuf::from("/dev/ttyS0");
    if !has_virtio_serial_controller() && com1.exists() {
        return Some(Port {
            note: Some(format!("no virtio-serial; serving on {}", com1.display())),
            path: com1,
            tty: true,
        });
    }
    find_virtio_port(PORT_NAME).map(|path| Port {
        path,
        tty: false,
        note: None,
    })
}

/// A device tree string property: its bytes up to the terminating NUL.
fn dt_string(value: &[u8]) -> String {
    let end = value.iter().position(|b| *b == 0).unwrap_or(value.len());
    String::from_utf8_lossy(&value[..end]).into_owned()
}

/// The `/dev` node of the tty whose device is the device tree node `node`
/// (a property value, `/soc/serial@7e215040`): the entry of `class`
/// (`/sys/class/tty`) whose `device/of_node` is that node under `tree`.
fn tty_of_node(class: &Path, tree: &Path, node: &[u8]) -> Option<PathBuf> {
    let node = dt_string(node);
    let want = fs::canonicalize(tree.join(node.trim_start_matches('/'))).ok()?;
    let mut entries: Vec<_> = fs::read_dir(class).ok()?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    entries.into_iter().find_map(|entry| {
        let of_node = fs::canonicalize(entry.path().join("device").join("of_node")).ok()?;
        (of_node == want).then(|| PathBuf::from("/dev").join(entry.file_name()))
    })
}

/// Resolve a virtio-serial port by its name property. Without udev there are
/// no /dev/virtio-ports/<name> symlinks, so scan /sys and fall back to the
/// symlink path for distros that do run udev.
fn find_virtio_port(name: &str) -> Option<PathBuf> {
    if let Ok(entries) = fs::read_dir("/sys/class/virtio-ports") {
        for entry in entries.flatten() {
            let port_name = fs::read_to_string(entry.path().join("name")).unwrap_or_default();
            if port_name.trim() == name {
                return Some(PathBuf::from("/dev").join(entry.file_name()));
            }
        }
    }
    let byname = PathBuf::from("/dev/virtio-ports").join(name);
    byname.exists().then_some(byname)
}

/// Whether this VM has a virtio-serial controller at all (PCI vendor 1af4,
/// device 1003 legacy or 1043 modern). Hardware, not timing: the profile
/// decided it before boot, so its absence is a fact, not a race — and the
/// signal that the agent channel is the 16550 on COM1 instead (PRD §7.4).
fn has_virtio_serial_controller() -> bool {
    let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") else {
        return false;
    };
    entries.flatten().any(|e| {
        let vendor = fs::read_to_string(e.path().join("vendor")).unwrap_or_default();
        let device = fs::read_to_string(e.path().join("device")).unwrap_or_default();
        vendor.trim() == "0x1af4" && matches!(device.trim(), "0x1003" | "0x1043")
    })
}

/// Where shared-app sessions (PRD §20) put their guest end, as the program
/// sees it — inside a container these resolve under its root filesystem.
pub(super) struct AppPaths {
    /// The parent of every session's private directory.
    pub(super) run: String,
    /// The X socket directory every X client looks in.
    pub(super) x11_unix: String,
}

impl Default for AppPaths {
    fn default() -> AppPaths {
        AppPaths {
            run: "/run/vmlab-app".to_string(),
            x11_unix: "/tmp/.X11-unix".to_string(),
        }
    }
}

/// A session's private directory: under a parent anyone may pass through but
/// nobody else may list, replacing whatever an earlier agent left at the
/// name, mode 0700 and the session's own.
pub(super) fn make_app_dir(
    parent: &Path,
    dir: &Path,
    owner: Option<(u32, u32)>,
) -> std::io::Result<()> {
    if !parent.is_dir() {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o711))?;
    }
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    fs::create_dir(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    if let Some((uid, gid)) = owner {
        std::os::unix::fs::chown(dir, Some(uid), Some(gid))?;
    }
    Ok(())
}

/// Structured OS info from /etc/os-release + uname. Infallible: an initramfs
/// without os-release (container micro-VMs) still answers with the kernel's
/// view.
pub(super) fn os_info() -> OsInfo {
    let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let field = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_string())
            .filter(|v| !v.is_empty())
    };
    let uts = super::uname();
    OsInfo {
        id: field("ID").unwrap_or_else(|| "linux".into()),
        name: field("PRETTY_NAME")
            .or_else(|| field("NAME"))
            .unwrap_or_else(|| "Linux".into()),
        version: field("VERSION_ID").unwrap_or_default(),
        kernel: uts.0,
        arch: uts.1,
        hostname: uts.2,
    }
}

/// The shutdown guard (card #1561): a power-off, reboot or halt asked of
/// systemd ends even when a unit never finishes its stop. A unit's own
/// `TimeoutStopSec` can be long, and Ubuntu's `unattended-upgrades.service`
/// has 1800 s: its helper, asked to stop while it is still starting (a
/// power-off asked during the boot), can miss the SIGTERM and hold the
/// shutdown for those 30 minutes, past every rung of the host's stop
/// ladder, whose last one cuts the power (§7.2). After `$1` seconds the
/// guard looks at systemd's jobs every `$2` seconds and kills, with
/// SIGKILL, the unit of a stop job that is running in two looks in a row;
/// the rest of the shutdown then goes on as systemd plans it, with its
/// unmounts. It ends when systemd no longer answers, and the final stage
/// of the shutdown kills it otherwise.
pub(super) const SHUTDOWN_GUARD: &str = r#"sleep "$1"
seen=
while :; do
    jobs=$(systemctl list-jobs --no-legend) || exit 0
    now=$(printf '%s\n' "$jobs" | awk '$3 == "stop" && $4 == "running" { print $1 ":" $2 }')
    for job in $now; do
        case " $seen " in
        *" $job "*) systemctl kill --signal=SIGKILL -- "${job#*:}" ;;
        esac
    done
    seen=$(echo $now)
    sleep "$2"
done
"#;

/// The guard's first look, and the time between looks, in seconds: a stop
/// job is killed once the shutdown is 60 s old and the job has run for 15 s
/// more, at most 90 s after the request, within the two minutes the host's
/// agent rung gives a guest with no ACPI power button.
const SHUTDOWN_GUARD_TIMES: [&str; 2] = ["60", "15"];

/// The command that starts the guard as a transient unit of its own. With
/// no default dependencies it does not conflict with `shutdown.target`, so
/// the shutdown it watches does not stop it.
fn shutdown_guard_argv() -> Vec<&'static str> {
    let mut argv = vec![
        "systemd-run",
        "--quiet",
        "--collect",
        "--unit=vmlab-shutdown-guard",
        "--property=DefaultDependencies=no",
        "--",
        "/bin/sh",
        "-c",
        SHUTDOWN_GUARD,
        "vmlab-shutdown-guard",
    ];
    argv.extend(SHUTDOWN_GUARD_TIMES);
    argv
}

/// Bring the guest down: ask the init system so services stop cleanly, and
/// fall back to the raw reboot(2) syscall — which is the *only* path in a
/// container micro-VM's initramfs (no init system; the agent is cinit's
/// child and runs with CAP_SYS_BOOT). Through systemd the shutdown guard
/// starts first; a guard that cannot start does not stop the shutdown.
pub(super) fn shutdown(mode: ShutdownMode) -> Result<(), String> {
    let argv: &[&str] = if Path::new("/run/systemd/system").exists() {
        let guard = shutdown_guard_argv();
        match Command::new(guard[0]).args(&guard[1..]).status() {
            Ok(status) if status.success() => {}
            Ok(status) => eprintln!("vmlab-agent: the shutdown guard did not start: {status}"),
            Err(e) => eprintln!("vmlab-agent: the shutdown guard did not start: {e}"),
        }
        match mode {
            ShutdownMode::Powerdown => &["systemctl", "poweroff"],
            ShutdownMode::Reboot => &["systemctl", "reboot"],
            ShutdownMode::Halt => &["systemctl", "halt"],
        }
    } else if Path::new("/sbin/openrc-shutdown").exists() {
        match mode {
            ShutdownMode::Powerdown => &["/sbin/openrc-shutdown", "-p", "now"],
            ShutdownMode::Reboot => &["/sbin/openrc-shutdown", "-r", "now"],
            ShutdownMode::Halt => &["/sbin/openrc-shutdown", "-H", "now"],
        }
    } else {
        &[]
    };
    if !argv.is_empty()
        && let Ok(status) = Command::new(argv[0]).args(&argv[1..]).status()
        && status.success()
    {
        return Ok(());
    }
    // SAFETY: sync then reboot(2); nothing to clean up — the guest is going
    // down.
    unsafe { libc::sync() };
    let cmd = match mode {
        ShutdownMode::Powerdown => libc::LINUX_REBOOT_CMD_POWER_OFF,
        ShutdownMode::Reboot => libc::LINUX_REBOOT_CMD_RESTART,
        ShutdownMode::Halt => libc::LINUX_REBOOT_CMD_HALT,
    };
    // SAFETY: see above.
    if unsafe { libc::reboot(cmd) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

// ---- metrics sampling ------------------------------------------------------

/// Cumulative (busy, total) jiffies from /proc/stat's aggregate cpu line.
pub fn cpu_sample() -> CpuSample {
    let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
    let Some(line) = stat.lines().find(|l| l.starts_with("cpu ")) else {
        return (0, 0);
    };
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|f| f.parse().ok())
        .collect();
    let total: u64 = fields.iter().sum();
    let idle = fields.get(3).copied().unwrap_or(0) + fields.get(4).copied().unwrap_or(0);
    (total.saturating_sub(idle), total)
}

/// (used, total) bytes; "used" excludes reclaimable cache (MemAvailable).
pub fn mem_sample() -> (u64, u64) {
    let mut total = 0u64;
    let mut avail = 0u64;
    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    for line in meminfo.lines() {
        let kb = |l: &str| {
            l.split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024
        };
        if line.starts_with("MemTotal:") {
            total = kb(line);
        } else if line.starts_with("MemAvailable:") {
            avail = kb(line);
        }
    }
    (total.saturating_sub(avail), total)
}

pub fn disk_sample() -> Vec<DiskUsage> {
    let mut out = Vec::new();
    let mut seen_devices = Vec::new();
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    for line in mounts.lines() {
        let mut it = line.split_whitespace();
        let (Some(device), Some(mount)) = (it.next(), it.next()) else {
            continue;
        };
        // Real block-backed filesystems only; one entry per device (bind
        // mounts and btrfs subvolumes repeat the device).
        if !device.starts_with("/dev/") || seen_devices.contains(&device.to_string()) {
            continue;
        }
        let Ok(vfs) = nix::sys::statvfs::statvfs(mount) else {
            continue;
        };
        // c_ulong is 32 bits on the i686 build, so widen explicitly; on the
        // 64-bit builds the conversion is the identity clippy would remove.
        #[allow(clippy::useless_conversion)]
        let frsize: u64 = vfs.fragment_size().into();
        #[allow(clippy::useless_conversion)]
        let total = u64::from(vfs.blocks()) * frsize;
        if total == 0 {
            continue;
        }
        seen_devices.push(device.to_string());
        out.push(DiskUsage {
            mount: mount.to_string(),
            used: total - vfs.blocks_available() * frsize,
            total,
        });
    }
    out
}

// ---- clipboard (best-effort; headless guests never advertise it) ----------

/// A clipboard helper the agent's own environment can run.
pub(super) struct Clipboard {
    get: Vec<String>,
    set: Vec<String>,
}

impl Clipboard {
    /// A clipboard exists only when the agent's own environment can reach a
    /// display server (never true for the root service on server templates)
    /// and a helper tool is installed.
    pub(super) fn probe() -> Option<Clipboard> {
        let has = |bin: &str| {
            std::env::var_os("PATH")
                .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(bin).exists()))
        };
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && has("wl-copy") && has("wl-paste") {
            return Some(Clipboard {
                get: vec!["wl-paste".into(), "--no-newline".into()],
                set: vec!["wl-copy".into()],
            });
        }
        if std::env::var_os("DISPLAY").is_some() && has("xclip") {
            return Some(Clipboard {
                get: vec![
                    "xclip".into(),
                    "-selection".into(),
                    "clipboard".into(),
                    "-o".into(),
                ],
                set: vec!["xclip".into(), "-selection".into(), "clipboard".into()],
            });
        }
        None
    }

    pub(super) fn get(&self) -> Result<String, String> {
        let out = crate::clipboard::tool_output(
            Command::new(&self.get[0])
                .args(&self.get[1..])
                .stderr(Stdio::null()),
        )
        .map_err(|e| format!("the clipboard tool failed: {e}"))?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub(super) fn set(&self, text: &str) -> Result<(), String> {
        self.run_set(text)
            .map_err(|e| format!("the clipboard tool failed: {e}"))
    }

    fn run_set(&self, text: &str) -> std::io::Result<()> {
        use std::io::Write;
        let mut child = Command::new(&self.set[0])
            .args(&self.set[1..])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(stdin) = child.stdin.as_mut() {
            stdin.write_all(text.as_bytes())?;
        }
        drop(child.stdin.take());
        let status = child.wait()?;
        if !status.success() {
            return Err(std::io::Error::other(format!(
                "{} exited {status}",
                self.set[0]
            )));
        }
        Ok(())
    }
}

/// Set CLOCK_REALTIME. The system clock only — the hardware clock is left
/// to the guest's own sync, and nothing is shelled out to.
pub(super) fn set_clock(unix_ms: i64) -> Result<(), String> {
    let ts = libc::timespec {
        tv_sec: unix_ms.div_euclid(1000) as libc::time_t,
        tv_nsec: (unix_ms.rem_euclid(1000) * 1_000_000) as libc::c_long,
    };
    // SAFETY: a plain syscall reading one initialised timespec.
    match unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } {
        0 => Ok(()),
        _ => Err(format!(
            "clock_settime(CLOCK_REALTIME): {}",
            std::io::Error::last_os_error()
        )),
    }
}

// ---- what a login gets ------------------------------------------------------

/// Create the session's `XDG_RUNTIME_DIR` and hand back its guest-side path.
///
/// Rootless container tooling — the case §19.2 names — puts its state here
/// and fails in ways that read as a broken installation when it is absent.
/// logind owns this directory on a guest that has one and will mount its own
/// tmpfs over ours; doing it anyway is what covers the guests that have PAM
/// but no logind, and the `setuid` route, which has neither.
///
/// The path is resolved inside `root` ([`super::in_root::resolve`]), so a
/// container's own `/run` or `/run/user` symlink cannot steer the create out
/// of its root filesystem, and the directory itself is opened without
/// following a symlink planted at its name: the mode and the owner are then
/// set on what was opened, never on a link's target.
pub(super) fn runtime_dir(root: &Path, account: &Account) -> Option<String> {
    let inside = format!("/run/user/{}", account.uid);
    let path = super::in_root::resolve(root, &inside, crate::mux::Last::Keep).ok()?;
    fs::create_dir_all(&path).ok()?;
    let dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .ok()?;
    let _ = nix::sys::stat::fchmod(dir.as_fd(), nix::sys::stat::Mode::from_bits_truncate(0o700));
    // Root-owned it would be useless to the session it exists for.
    nix::unistd::fchown(
        dir.as_fd(),
        Some(nix::unistd::Uid::from_raw(account.uid)),
        Some(nix::unistd::Gid::from_raw(account.gid)),
    )
    .ok()?;
    Some(inside)
}

/// This thread's filesystem identity, worn until the value is dropped: the
/// account's uid, gid and supplementary groups, as exec gives a session.
///
/// Linux keeps credentials per thread. `setfsuid`/`setfsgid` change only the
/// calling thread's filesystem ids, and so does the raw `setgroups` syscall —
/// it is libc's wrapper that copies a group change to every thread of the
/// process, which the multithreaded agent must never do. So the groups are
/// the account's for this thread alone: a file reachable only through one of
/// its groups opens, and one reachable only through a group the agent holds
/// does not.
///
/// Raw syscalls because musl does not expose `setfsuid`/`setfsgid` at all,
/// and the agent is built against it.
pub(super) struct ThreadIds {
    previous_uid: u32,
    previous_gid: u32,
    /// The thread's own groups, put back on drop; `None` when it never
    /// changed them.
    previous_groups: Option<Vec<u32>>,
}

impl ThreadIds {
    /// Read as `uid`/`gid` with `groups` on this thread.
    ///
    /// A thread that already runs as the account (a container agent started
    /// as its user) changes nothing: its groups are already the account's.
    /// Otherwise it fails when it cannot take the account's groups, rather
    /// than read with the agent's — the agent's groups may reach what the
    /// account cannot.
    pub(super) fn assume(uid: u32, gid: u32, groups: &[u32]) -> std::io::Result<ThreadIds> {
        let previous_groups = if already_running_as(uid, gid) {
            None
        } else {
            let previous = thread_groups()?;
            set_thread_groups(groups).map_err(|e| {
                std::io::Error::new(
                    e.kind(),
                    format!("cannot read as uid {uid}: cannot take its groups: {e}"),
                )
            })?;
            Some(previous)
        };
        let (previous_uid, previous_gid) = set_fs_ids(uid, gid);
        Ok(ThreadIds {
            previous_uid,
            previous_gid,
            previous_groups,
        })
    }
}

impl Drop for ThreadIds {
    fn drop(&mut self) {
        set_fs_ids(self.previous_uid, self.previous_gid);
        if let Some(groups) = &self.previous_groups {
            let _ = set_thread_groups(groups);
        }
    }
}

/// Whether this thread already runs as `uid`/`gid`.
fn already_running_as(uid: u32, gid: u32) -> bool {
    nix::unistd::geteuid().as_raw() == uid && nix::unistd::getegid().as_raw() == gid
}

/// This thread's supplementary groups.
fn thread_groups() -> std::io::Result<Vec<u32>> {
    // SAFETY: with a size of 0 the call only counts, and writes nothing.
    let count = unsafe { libc::syscall(libc::SYS_getgroups, 0, std::ptr::null_mut::<u32>()) };
    if count < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut groups = vec![0u32; count as usize];
    // SAFETY: `groups` holds `count` gids for the kernel to fill.
    let got = unsafe { libc::syscall(libc::SYS_getgroups, count, groups.as_mut_ptr()) };
    if got < 0 {
        return Err(std::io::Error::last_os_error());
    }
    groups.truncate(got as usize);
    Ok(groups)
}

/// Set this thread's supplementary groups, and only this thread's.
fn set_thread_groups(groups: &[u32]) -> std::io::Result<()> {
    // SAFETY: the raw syscall reads `groups.len()` gids and changes only the
    // calling thread's credentials (libc's wrapper would change every
    // thread's).
    let rc = unsafe { libc::syscall(libc::SYS_setgroups, groups.len(), groups.as_ptr()) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Set this thread's filesystem uid/gid, returning the previous pair.
fn set_fs_ids(uid: u32, gid: u32) -> (u32, u32) {
    // SAFETY: two argument-free-by-value Linux syscalls that only ever affect
    // the calling thread.
    unsafe {
        let previous_gid = libc::syscall(libc::SYS_setfsgid, gid) as u32;
        let previous_uid = libc::syscall(libc::SYS_setfsuid, uid) as u32;
        (previous_uid, previous_gid)
    }
}

#[cfg(test)]
mod tests {
    use super::{ThreadIds, set_thread_groups, thread_groups};
    use std::os::unix::fs::PermissionsExt;

    /// Card #1561: the shutdown guard kills the unit of a stop job that is
    /// running in two looks in a row, and nothing else: not a start job,
    /// not a stop job still waiting, not a stop job that was only running
    /// in one look, nor one whose unit has a new job. It runs here against
    /// a `systemctl` that plays back four looks and then stops answering,
    /// as systemd does at the end of a shutdown, which ends the guard.
    #[test]
    fn the_shutdown_guard_kills_only_a_stop_job_that_stays_running() {
        let dir = tempfile::tempdir().unwrap();
        let looks = [
            "  1 a.service stop running\n  2 b.service start running\n  3 c.service stop waiting\n  7 e.service stop running\n",
            "  1 a.service stop running\n  4 d.service stop running\n  3 c.service stop running\n  8 e.service stop running\n",
            "  4 d.service stop running\n",
            "",
        ];
        for (n, look) in looks.iter().enumerate() {
            std::fs::write(dir.path().join(format!("look{}", n + 1)), look).unwrap();
        }
        let fake = dir.path().join("systemctl");
        std::fs::write(
            &fake,
            r#"#!/bin/sh
d=$(dirname "$0")
case "$1" in
list-jobs)
    n=$(( $(cat "$d/count" 2>/dev/null || echo 0) + 1 ))
    echo "$n" > "$d/count"
    [ -f "$d/look$n" ] || exit 1
    cat "$d/look$n" ;;
kill) echo "$*" >> "$d/killed" ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            dir.path().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let status = std::process::Command::new("/bin/sh")
            .env("PATH", path)
            .args(["-c", super::SHUTDOWN_GUARD, "guard", "0", "0"])
            .status()
            .unwrap();
        assert!(
            status.success(),
            "the guard ends when systemd stops answering"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("count"))
                .unwrap()
                .trim(),
            "5",
            "four looks, then the one that is not answered"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("killed")).unwrap(),
            "kill --signal=SIGKILL -- a.service\nkill --signal=SIGKILL -- d.service\n"
        );
    }

    /// The guard is its own transient unit with no default dependencies, so
    /// the shutdown does not stop it, and it gets its two times.
    #[test]
    fn the_shutdown_guard_runs_outside_the_shutdown_it_watches() {
        let argv = super::shutdown_guard_argv();
        assert_eq!(argv[0], "systemd-run");
        assert!(argv.contains(&"--property=DefaultDependencies=no"));
        assert!(argv.contains(&"--unit=vmlab-shutdown-guard"));
        assert_eq!(&argv[argv.len() - 2..], ["60", "15"]);
        let script = argv
            .iter()
            .position(|a| *a == super::SHUTDOWN_GUARD)
            .unwrap();
        assert_eq!(argv[script - 1], "-c");
        assert_eq!(argv[script + 1], "vmlab-shutdown-guard", "the script's $0");
    }

    /// Phase raspi RV3: the tty of the node the board's tree names is the
    /// one whose `device/of_node` resolves to it, found in a sysfs laid out
    /// as a Raspberry Pi 4B's kernel lays it out: the mini UART is ttyS0,
    /// the PL011 ttyAMA0, and the 8250 placeholders have no node.
    #[test]
    fn the_board_uart_is_the_tty_of_the_named_node() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("devicetree/base");
        let devices = dir.path().join("devices");
        let class = dir.path().join("class/tty");
        for node in ["soc/serial@7e215040", "soc/serial@7e201000"] {
            std::fs::create_dir_all(tree.join(node)).unwrap();
        }
        std::fs::create_dir_all(&class).unwrap();
        for (tty, device, node) in [
            ("ttyAMA0", "fe201000.serial", Some("soc/serial@7e201000")),
            ("ttyS0", "fe215040.serial", Some("soc/serial@7e215040")),
            ("ttyS1", "serial8250", None),
        ] {
            let dev = devices.join(device);
            std::fs::create_dir_all(&dev).unwrap();
            if let Some(node) = node {
                symlink(tree.join(node), dev.join("of_node")).unwrap();
            }
            std::fs::create_dir_all(class.join(tty)).unwrap();
            symlink(&dev, class.join(tty).join("device")).unwrap();
        }
        let found = |node: &[u8]| super::tty_of_node(&class, &tree, node);
        assert_eq!(
            found(b"/soc/serial@7e215040\0"),
            Some(std::path::PathBuf::from("/dev/ttyS0"))
        );
        assert_eq!(
            found(b"/soc/serial@7e201000"),
            Some(std::path::PathBuf::from("/dev/ttyAMA0"))
        );
        assert_eq!(found(b"/soc/serial@7e340000\0"), None);
        assert_eq!(
            super::dt_string(b"/soc/serial@7e215040\0"),
            "/soc/serial@7e215040"
        );
    }

    /// Without the privilege to change groups the agent must not read as an
    /// account with its own groups instead: that is the read the account
    /// could not do itself.
    #[test]
    fn an_agent_that_cannot_take_the_groups_refuses_rather_than_reads_with_its_own() {
        if nix::unistd::geteuid().is_root() {
            return; // root can take them; the next test covers that.
        }
        let me = nix::unistd::geteuid().as_raw();
        let before = thread_groups().unwrap();
        let other = me + 1;
        assert!(ThreadIds::assume(other, other, &[other]).is_err());
        assert_eq!(thread_groups().unwrap(), before, "nothing changed");
        // As itself it has nothing to take, and reads as before.
        let gid = nix::unistd::getegid().as_raw();
        drop(ThreadIds::assume(me, gid, &[gid]).unwrap());
    }

    /// Code review F13: a file reachable only through one of the account's
    /// supplementary groups is readable as the account, and one reachable
    /// only through a group the agent holds is not.
    ///
    /// Needs root, or root in a user namespace with groups mapped:
    /// `unshare --user --map-root-user --map-auto <test binary> --ignored`.
    #[test]
    #[ignore = "needs root or a user namespace with mapped groups"]
    fn a_thread_reads_with_the_accounts_groups_and_not_the_agents() {
        assert!(nix::unistd::geteuid().is_root(), "run as root");
        let (account, account_group, agent_group) = (1000, 2001, 2002);
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o711)).unwrap();
        let only_for = |name: &str, gid: u32| {
            let path = dir.path().join(name);
            std::fs::write(&path, name).unwrap();
            std::os::unix::fs::chown(&path, Some(0), Some(gid)).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o040)).unwrap();
            path
        };
        let theirs = only_for("theirs", account_group);
        let agents = only_for("agents", agent_group);

        // A thread of its own: these are per-thread credentials, and the
        // harness's other threads must not see them.
        std::thread::spawn(move || {
            set_thread_groups(&[agent_group]).unwrap();

            let ids = ThreadIds::assume(account, account, &[account, account_group]).unwrap();
            assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");
            assert_eq!(
                std::fs::read(&agents).unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied,
                "the agent's group must not reach the account's read"
            );
            drop(ids);
            assert_eq!(thread_groups().unwrap(), vec![agent_group], "groups back");

            let ids = ThreadIds::assume(account, account, &[account]).unwrap();
            assert!(std::fs::read(&theirs).is_err(), "not a member, no read");
            drop(ids);
        })
        .join()
        .unwrap();
    }

    fn me() -> super::Account {
        let uid = nix::unistd::geteuid().as_raw();
        let gid = nix::unistd::getegid().as_raw();
        super::Account {
            name: "me".to_string(),
            uid,
            gid,
            groups: vec![gid],
            home: "/".to_string(),
            shell: "/bin/sh".to_string(),
        }
    }

    /// Code review F55: a container's `/run` symlinked out of its root
    /// filesystem does not steer the runtime directory out with it.
    #[test]
    fn the_runtime_dir_stays_inside_the_root_past_a_run_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("rootfs");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("run")).unwrap();
        let account = me();

        let inside = super::runtime_dir(&root, &account).unwrap();
        assert_eq!(inside, format!("/run/user/{}", account.uid));
        assert!(
            std::fs::read_dir(&outside).unwrap().next().is_none(),
            "nothing was made outside the root"
        );
    }

    /// Code review F55: a symlink planted at the runtime directory's own name
    /// is refused, and its target's mode is left alone.
    #[test]
    fn the_runtime_dir_refuses_a_symlink_at_its_own_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("rootfs");
        let target = dir.path().join("target");
        let account = me();
        std::fs::create_dir_all(root.join("run/user")).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let name = root.join(format!("run/user/{}", account.uid));
        std::os::unix::fs::symlink(&target, &name).unwrap();

        assert_eq!(super::runtime_dir(&root, &account), None);
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "the link's target was not touched");
    }
}
