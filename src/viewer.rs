//! Host-side viewer launching for `gui = true` and `vmlab console`
//! (PRD §11).
//!
//! Every VM runs headless with VNC on a unix socket; a `gui = true` window
//! is a *separate* viewer process the CLI launches, never QEMU's own GTK
//! window. Decoupling the window from the VM means closing it only
//! disconnects — the VM keeps running and `vmlab console` can reattach.
//!
//! For VNC, an explicit `viewer` in host config connects to the unix socket.
//! Otherwise `remote-viewer`, `gvncviewer` and `vncviewer` are discovered
//! on `PATH` in that order and connect through a detached TCP bridge.
//!
//! vmlab-hv machines prefer the native viewer via [`detect_for`]. It connects
//! to `display.sock` and gets the lab control socket only with `--clipboard`.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow};

use crate::config::host::HostConfig;
use crate::config::hypervisor::HypervisorKind;

/// A vmlab-hv viewer launched directly against the native display protocol.
#[derive(Debug, Clone)]
pub struct NativeViewer {
    pub binary: PathBuf,
    pub release_chord: Option<String>,
    pub clipboard: Option<String>,
}

impl NativeViewer {
    fn command(&self, lab: &str, vm: &str) -> Command {
        let display = crate::paths::machine_runtime_dir(lab, crate::paths::MachineKind::Vm, vm)
            .join("display.sock");
        self.command_at(&display, &crate::paths::lab_socket(lab), None, vm)
    }

    /// The viewer for a display at this socket. The clipboard is asked for at `lab`, the
    /// control socket of the lab. With a socket for `sound` the window plays the sound of
    /// the machine and has its microphone. For a machine on this host vmlab-hv does that.
    pub fn command_at(
        &self,
        display: &Path,
        lab: &Path,
        sound: Option<&Path>,
        vm: &str,
    ) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .arg("--display")
            .arg(display)
            .arg("--machine")
            .arg(vm);
        if let Some(sound) = sound {
            command.arg("--sound").arg(sound);
        }
        if let Some(mode) = &self.clipboard {
            command
                .arg("--lab-socket")
                .arg(lab)
                .arg(format!("--clipboard={mode}"));
        }
        if let Some(chord) = &self.release_chord {
            command.arg("--release-chord").arg(chord);
        }
        command
    }

    /// The viewer waits for its socket and reconnects itself after a reboot.
    pub fn launch(&self, lab: &str, vm: &str) -> Result<()> {
        let viewer = self.command(lab, vm);
        detached(viewer.get_program())
            .args(viewer.get_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .envs(native_log(&format!("{lab}/{vm}")))
            .spawn()
            .with_context(|| format!("launching `{}`", self.binary.display()))?;
        println!("launched {} for {lab}/{vm}", self.binary.display());
        Ok(())
    }
}

/// Where a native viewer in the background says what it does, such as the way in which
/// it draws: `viewer.log` in the state directory, for all windows.
/// The viewer opens it by this variable. Without a log the viewer works all the same.
pub fn native_log(machine: &str) -> Option<(&'static str, PathBuf)> {
    let path = crate::paths::state_dir().join("viewer.log");
    begin_log(&path, machine).ok()?;
    Some(("VMLAB_VIEWER_LOG", path))
}

/// Above this size the log starts again.
const LOG_LIMIT: u64 = 1 << 20;

fn begin_log(path: &Path, machine: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if path.metadata().is_ok_and(|file| file.len() > LOG_LIMIT) {
        std::fs::remove_file(path)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    writeln!(file, "{now} {machine}")
}

/// The display client selected for a machine's actual hypervisor.
#[derive(Debug, Clone)]
pub enum ConsoleViewer {
    Native(NativeViewer),
    Vnc(Option<Viewer>),
}

const NATIVE_VIEWER_MISSING: &str = "vmlab-hv-viewer not found; install it from \
    the vmlab-hv release bundle beside vmlab-hv or on PATH, or set host.vmlab_hv_viewer; using VNC";

/// Select a machine's viewer. `tcp` explicitly requests the VNC bridge.
pub fn detect_for(hypervisor: HypervisorKind, tcp: bool) -> ConsoleViewer {
    let host = HostConfig::load_default_or_warn();
    let viewer = select_for(hypervisor, tcp, &host, &find_binary, &on_path);
    if hypervisor == HypervisorKind::Vmlab && !tcp && matches!(viewer, ConsoleViewer::Vnc(_)) {
        eprintln!("{NATIVE_VIEWER_MISSING}");
    }
    viewer
}

fn select_for(
    hypervisor: HypervisorKind,
    tcp: bool,
    host: &HostConfig,
    find: &impl Fn(&Path) -> Option<PathBuf>,
    on_path: &impl Fn(&str) -> bool,
) -> ConsoleViewer {
    if hypervisor == HypervisorKind::Vmlab
        && !tcp
        && let Some(binary) = native_binary_with(host, own_viewer(), find)
    {
        return ConsoleViewer::Native(NativeViewer {
            binary,
            release_chord: host.viewer_release_chord.clone(),
            clipboard: None,
        });
    }
    ConsoleViewer::Vnc(detect_vnc(host, on_path))
}

/// The native viewer binary: the host config's `vmlab_hv_viewer`, else the
/// one beside `vmlab_hv`, else the one of this vmlab's install, else
/// `vmlab-hv-viewer` on `PATH`. A shared app of
/// the mode `console` runs it in app mode (apps console B2).
pub fn native_binary(host: &HostConfig) -> Option<PathBuf> {
    native_binary_with(host, own_viewer(), &find_binary)
}

fn own_viewer() -> Option<PathBuf> {
    crate::own_parts::OwnParts::of_this_vmlab().hv_program("vmlab-hv-viewer")
}

fn native_binary_with(
    host: &HostConfig,
    own: Option<PathBuf>,
    find: &impl Fn(&Path) -> Option<PathBuf>,
) -> Option<PathBuf> {
    match &host.vmlab_hv_viewer {
        Some(binary) => find(binary),
        None => host
            .vmlab_hv
            .as_deref()
            .and_then(find)
            .and_then(|hv| find(&hv.with_file_name("vmlab-hv-viewer")))
            .or(own)
            .or_else(|| find(Path::new("vmlab-hv-viewer"))),
    }
}

/// Resolve a bare binary on PATH, or check a configured path directly.
fn find_binary(binary: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |path: &Path| {
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if binary.components().count() > 1 || binary.is_absolute() {
        return executable(binary).then(|| binary.to_path_buf());
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(binary))
            .find(|path| executable(path))
    })
}

/// How a viewer reaches the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Connects to the VNC unix socket directly (no bridge needed).
    Unix,
    /// Needs a `host:display` TCP endpoint; the caller bridges first.
    Tcp,
}

/// A resolved viewer: a command template and how it connects. `{}` in the
/// template is replaced by the target (socket path or `host:display`).
#[derive(Debug, Clone)]
pub struct Viewer {
    pub cmd: String,
    pub transport: Transport,
}

/// A command that outlives the terminal it is started from. `setsid` gives it a session of
/// its own; without that program it runs directly.
pub(crate) fn detached(program: &OsStr) -> Command {
    detached_by(on_path("setsid").then(|| Path::new("setsid")), program)
}

/// The process group of its own is there before the program starts. Without it a terminal
/// that closes as soon as vmlab ends hangs up `setsid` before that has made the session.
/// `vmlab.exe` closes its terminal so.
fn detached_by(setsid: Option<&Path>, program: &OsStr) -> Command {
    let mut command = match setsid {
        Some(setsid) => {
            let mut command = Command::new(setsid);
            command.arg("--").arg(program);
            command
        }
        None => Command::new(program),
    };
    command.process_group(0);
    command
}

/// Whether `bin` is an executable on `PATH`.
fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file()))
        .unwrap_or(false)
}

/// Resolve a viewer: host config first, then known clients on `PATH`.
/// Known clients connect through the TCP bridge.
pub fn detect() -> Option<Viewer> {
    let host = HostConfig::load_default_or_warn();
    detect_vnc(&host, &on_path)
}

fn detect_vnc(host: &HostConfig, on_path: &impl Fn(&str) -> bool) -> Option<Viewer> {
    if let Some(cmd) = &host.viewer {
        return Some(Viewer {
            cmd: cmd.clone(),
            transport: Transport::Unix,
        });
    }
    let known = [
        // remote-viewer (virt-viewer) is preferred, but its `vnc+unix://`
        // URI is unsupported in virt-viewer 11 (gtk-vnc aborts with a
        // `host != NULL` assertion), so drive it over the TCP bridge with a
        // plain `vnc://` URI — that works on every version. The detached
        // bridge helper holds the socket open, so the `gui = true` auto-open
        // still works after the CLI exits.
        ("remote-viewer", "remote-viewer vnc://{}", Transport::Tcp),
        ("gvncviewer", "gvncviewer {}", Transport::Tcp),
        ("vncviewer", "vncviewer {}", Transport::Tcp),
    ];
    for (bin, cmd, transport) in known {
        if on_path(bin) {
            return Some(Viewer {
                cmd: cmd.to_string(),
                transport,
            });
        }
    }
    None
}

/// Only conventional display ports have a portable host:display spelling.
fn display_target(port: u16) -> Result<String> {
    anyhow::ensure!(
        (5900..6000).contains(&port),
        "no free VNC display port (5900–5999), use vmlab console --tcp"
    );
    Ok(format!("127.0.0.1:{}", port - 5900))
}

/// Parse only the template. Socket names are literal data, even inside a URI.
fn viewer_command(viewer: &Viewer, target: &str) -> Result<Command> {
    let words = shlex::split(&viewer.cmd).context("invalid quoting in viewer command")?;
    let mut parts = words.iter().map(|word| word.replace("{}", target));
    let prog = parts
        .next()
        .filter(|prog| !prog.is_empty())
        .ok_or_else(|| anyhow!("empty viewer command"))?;
    let mut command = Command::new(prog);
    command.args(parts);
    if !words.iter().any(|word| word.contains("{}")) {
        command.arg(format!("unix://{target}"));
    }
    Ok(command)
}

pub fn spawn_child(viewer: &Viewer, target: &str) -> Result<std::process::Child> {
    let mut command = viewer_command(viewer, target)?;
    let child = command
        .spawn()
        .with_context(|| format!("launching viewer `{}`", viewer.cmd))?;
    println!("launched {}", command.get_program().to_string_lossy());
    Ok(child)
}

/// Spawn a viewer and detach (we don't wait on it). For unix-socket
/// viewers that talk straight to QEMU's socket.
pub fn launch(viewer: &Viewer, target: &str) -> Result<()> {
    spawn_child(viewer, target)?;
    Ok(())
}

/// The environment variable that carries a bridge's password to its
/// detached helper.
pub const BRIDGE_PASSWORD_ENV: &str = "VMLAB_VNCBRIDGE_PASSWORD";

/// Start a detected viewer against the console TCP bridge, and hand it the
/// bridge's password where the viewer can be handed one: `remote-viewer`
/// in a connection file, `vncviewer` in a password file. `gvncviewer` has
/// no way to take one, so it asks, and the user types what `vmlab console`
/// printed. The returned file must live as long as the viewer may read it.
pub fn spawn_bridged(
    viewer: &Viewer,
    port: u16,
    password: &str,
) -> Result<(std::process::Child, Option<tempfile::NamedTempFile>)> {
    let (handoff, mut command) = bridged_command(viewer, port, password)?;
    let child = command
        .spawn()
        .with_context(|| format!("launching viewer `{}`", viewer.cmd))?;
    Ok((child, handoff))
}

/// The password file, if the viewer takes one, and the command line that
/// names it. The file is owner-only, as every temporary file is.
fn bridged_command(
    viewer: &Viewer,
    port: u16,
    password: &str,
) -> Result<(Option<tempfile::NamedTempFile>, Command)> {
    use std::io::Write;
    let handoff = |suffix: &str, content: &[u8]| -> Result<tempfile::NamedTempFile> {
        let mut file = tempfile::Builder::new()
            .prefix("vmlab-console-")
            .suffix(suffix)
            .tempfile()
            .context("creating the viewer's password file")?;
        file.write_all(content)?;
        file.flush()?;
        Ok(file)
    };
    match viewer.cmd.split_whitespace().next() {
        Some("remote-viewer") => {
            let file = handoff(
                ".vv",
                format!(
                    "[virt-viewer]\ntype=vnc\nhost=127.0.0.1\nport={port}\npassword={password}\n"
                )
                .as_bytes(),
            )?;
            let mut command = Command::new("remote-viewer");
            command.arg(file.path());
            Ok((Some(file), command))
        }
        Some("vncviewer") => {
            let file = handoff(".passwd", &crate::vnc_auth::password_file(password))?;
            let mut command = Command::new("vncviewer");
            command
                .arg("-passwd")
                .arg(file.path())
                .arg(display_target(port)?);
            Ok((Some(file), command))
        }
        _ => Ok((None, viewer_command(viewer, &display_target(port)?)?)),
    }
}

/// Launch a detached background helper that holds a unix→TCP VNC bridge and
/// the viewer for a TCP-only client, freeing the caller's terminal. The
/// helper (`vmlab __vncbridge`) exits when the viewer window closes,
/// tearing the bridge down with it. Used by `vmlab console` and the
/// `gui = true` auto-open for gvncviewer/vncviewer.
///
/// Returns the password the helper's bridge asks every TCP peer for. The
/// helper hands it to the viewer where it can; the caller prints it for
/// the viewer that asks the user instead.
///
/// `server` is the one that the machine runs on, when it is not this one.
pub fn spawn_detached_bridge(server: Option<&str>, lab: &str, vm: &str) -> Result<String> {
    let password = crate::vnc_auth::new_password();
    let mut args = vec!["--lab", lab, "--vm", vm];
    if let Some(server) = server {
        args.extend(["--server", server]);
    }
    spawn_helper(&args, Some(&password)).context("spawning background vnc bridge")?;
    Ok(password)
}

/// The same helper with the native viewer, for a machine that runs on a server.
pub fn spawn_detached_native(
    server: &str,
    lab: &str,
    vm: &str,
    clipboard: Option<&str>,
) -> Result<()> {
    let mut args = vec!["--lab", lab, "--vm", vm, "--server", server, "--native"];
    let clipboard = clipboard.map(|mode| format!("--clipboard={mode}"));
    args.extend(clipboard.as_deref());
    spawn_helper(&args, None).context("starting the viewer in the background")
}

fn spawn_helper(args: &[&str], password: Option<&str>) -> Result<()> {
    let exe = std::env::current_exe().context("locating vmlab binary")?;
    let mut cmd = detached(exe.as_os_str());
    cmd.arg("__vncbridge").args(args);
    if let Some(password) = password {
        cmd.env(BRIDGE_PASSWORD_ENV, password);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

/// Open a viewer for a lab VM, using its reported hypervisor for `gui = true`.
/// The native viewer waits for its display socket. A VNC unix-socket viewer
/// is launched directly; a TCP-only viewer runs in a detached bridge so it
/// survives the CLI exiting. Prints how to attach when no viewer is found.
pub fn open_for(lab: &str, vm: &str, hypervisor: HypervisorKind) -> Result<()> {
    let viewer = match detect_for(hypervisor, false) {
        ConsoleViewer::Native(viewer) => return viewer.launch(lab, vm),
        ConsoleViewer::Vnc(viewer) => viewer,
    };
    let sock =
        crate::paths::machine_runtime_dir(lab, crate::paths::MachineKind::Vm, vm).join("vnc.sock");
    if !sock.exists() {
        return Ok(());
    }
    match viewer {
        Some(v) if v.transport == Transport::Unix => launch(&v, &sock.display().to_string()),
        Some(_) => {
            let password = spawn_detached_bridge(None, lab, vm)?;
            println!("gui: opened a viewer for {vm} (if it asks for a password: {password})");
            Ok(())
        }
        None => {
            println!(
                "gui: no VNC viewer found — install virt-viewer (remote-viewer), or run \
                 `vmlab console {lab}/{vm}`"
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal that closes hangs up its foreground process group. `env` stands for a
    /// `setsid` that has not made its session yet.
    #[test]
    fn a_detached_command_leaves_the_process_group_of_the_terminal_at_once() {
        for setsid in [None, Some(Path::new("env"))] {
            let mut child = detached_by(setsid, OsStr::new("sleep"))
                .arg("60")
                .spawn()
                .unwrap();
            let pid = nix::unistd::Pid::from_raw(child.id() as i32);
            let group = nix::unistd::getpgid(Some(pid));
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(group, Ok(pid), "setsid: {setsid:?}");
        }
    }

    #[test]
    fn a_build_gui_finds_a_viewer_when_remote_viewer_is_installed() {
        let host = HostConfig::default();
        let find = available(&["remote-viewer"]);
        let ConsoleViewer::Vnc(Some(viewer)) =
            select_available(HypervisorKind::Vmlab, false, &host, &find)
        else {
            panic!("the build should launch the installed remote-viewer");
        };
        assert_eq!(viewer.cmd, "remote-viewer vnc://{}");
        assert_eq!(viewer.transport, Transport::Tcp);
    }

    fn tcp_viewer(cmd: &str) -> Viewer {
        Viewer {
            cmd: cmd.to_string(),
            transport: Transport::Tcp,
        }
    }

    #[test]
    fn quoted_viewer_arguments_and_socket_names_remain_intact() {
        let mut viewer = Viewer {
            cmd: r#"'my viewer' --title "lab one" --socket={} '{}'"#.into(),
            transport: Transport::Unix,
        };
        let target = "/tmp/a 'quoted' dir/vnc.sock";
        let command = viewer_command(&viewer, target).unwrap();
        assert_eq!(command.get_program(), "my viewer");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--title",
                "lab one",
                "--socket=/tmp/a 'quoted' dir/vnc.sock",
                target
            ]
        );
        viewer.cmd = "viewer".into();
        let command = viewer_command(&viewer, target).unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["unix:///tmp/a 'quoted' dir/vnc.sock"]
        );
        viewer.cmd = "viewer 'unfinished".into();
        assert!(viewer_command(&viewer, target).is_err());
    }

    #[test]
    fn fallback_ports_never_become_display_numbers() {
        assert_eq!(display_target(5900).unwrap(), "127.0.0.1:0");
        assert_eq!(display_target(5999).unwrap(), "127.0.0.1:99");
        for port in [5899, 6000, 49152] {
            for cmd in ["gvncviewer {}", "vncviewer {}"] {
                assert!(bridged_command(&tcp_viewer(cmd), port, "").is_err());
            }
            let viewer = tcp_viewer("remote-viewer vnc://{}");
            let (file, _) = bridged_command(&viewer, port, "").unwrap();
            let contents = std::fs::read_to_string(file.unwrap().path()).unwrap();
            assert!(contents.contains(&format!("port={port}\n")));
        }
    }

    // display-2 F9: the bridge asks for a password, so the viewer vmlab
    // starts must be given it, and in a file no other user reads.
    #[test]
    fn a_bridged_viewer_is_handed_the_password_in_an_owner_only_file() {
        use std::os::unix::fs::PermissionsExt;

        let (file, command) =
            bridged_command(&tcp_viewer("remote-viewer vnc://{}"), 5903, "Ab3dEf7h").unwrap();
        let file = file.unwrap();
        assert_eq!(command.get_program(), "remote-viewer");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [file.path().as_os_str()]
        );
        assert_eq!(
            std::fs::read_to_string(file.path()).unwrap(),
            "[virt-viewer]\ntype=vnc\nhost=127.0.0.1\nport=5903\npassword=Ab3dEf7h\n"
        );
        assert_eq!(
            file.path().metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );

        let (file, command) =
            bridged_command(&tcp_viewer("vncviewer {}"), 5903, "password").unwrap();
        let file = file.unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                OsStr::new("-passwd"),
                file.path().as_os_str(),
                OsStr::new("127.0.0.1:3")
            ]
        );
        assert_eq!(
            std::fs::read(file.path()).unwrap(),
            crate::vnc_auth::password_file("password")
        );
        assert_eq!(
            file.path().metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );

        // gvncviewer takes no password: it asks the user.
        let (file, command) =
            bridged_command(&tcp_viewer("gvncviewer {}"), 5903, "Ab3dEf7h").unwrap();
        assert!(file.is_none());
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["127.0.0.1:3"]);
    }

    fn available<'a>(binaries: &'a [&'a str]) -> impl Fn(&Path) -> Option<PathBuf> + 'a {
        |path| {
            binaries
                .iter()
                .any(|bin| path == Path::new(bin))
                .then(|| path.to_path_buf())
        }
    }

    fn select_available(
        hypervisor: HypervisorKind,
        tcp: bool,
        host: &HostConfig,
        find: &impl Fn(&Path) -> Option<PathBuf>,
    ) -> ConsoleViewer {
        select_for(hypervisor, tcp, host, find, &|bin| {
            find(Path::new(bin)).is_some()
        })
    }

    #[test]
    fn viewer_selection_follows_the_reported_hypervisor_and_tcp_override() {
        let host = HostConfig::default();
        let find = available(&["vmlab-hv-viewer", "remote-viewer"]);
        assert!(matches!(
            select_available(HypervisorKind::Vmlab, false, &host, &find),
            ConsoleViewer::Native(_)
        ));
        for (hypervisor, tcp) in [(HypervisorKind::Qemu, false), (HypervisorKind::Vmlab, true)] {
            let ConsoleViewer::Vnc(Some(viewer)) = select_available(hypervisor, tcp, &host, &find)
            else {
                panic!("expected VNC");
            };
            assert_eq!(viewer.cmd, "remote-viewer vnc://{}");
            assert_eq!(viewer.transport, Transport::Tcp);
        }
    }

    #[test]
    fn configured_native_viewer_wins_then_sibling_then_path() {
        let mut host = HostConfig {
            vmlab_hv: Some("/opt/hv/vmlab-hv".into()),
            vmlab_hv_viewer: Some("/custom/viewer".into()),
            ..Default::default()
        };
        let find = available(&[
            "/custom/viewer",
            "/opt/hv/vmlab-hv",
            "/opt/hv/vmlab-hv-viewer",
            "vmlab-hv-viewer",
        ]);
        let selected = |host: &HostConfig| {
            let ConsoleViewer::Native(viewer) =
                select_available(HypervisorKind::Vmlab, false, host, &find)
            else {
                panic!("expected native viewer");
            };
            viewer.binary
        };
        assert_eq!(selected(&host), Path::new("/custom/viewer"));
        host.vmlab_hv_viewer = None;
        assert_eq!(selected(&host), Path::new("/opt/hv/vmlab-hv-viewer"));
        let own = || Some(PathBuf::from("/v/hv/bin/vmlab-hv-viewer"));
        assert_eq!(
            native_binary_with(&host, own(), &find).unwrap(),
            Path::new("/opt/hv/vmlab-hv-viewer")
        );
        host.vmlab_hv = None;
        assert_eq!(native_binary_with(&host, own(), &find), own());
        assert_eq!(selected(&host), Path::new("vmlab-hv-viewer"));
    }

    #[test]
    fn missing_native_viewer_falls_back_to_configured_or_detected_vnc_or_bridge() {
        let mut host = HostConfig {
            vmlab_hv_viewer: Some("/missing/viewer".into()),
            viewer: Some("custom-vnc {}".into()),
            ..Default::default()
        };
        // An explicit override is authoritative even if a native viewer is on PATH.
        let find = available(&["vmlab-hv-viewer", "gvncviewer"]);
        let ConsoleViewer::Vnc(Some(viewer)) =
            select_available(HypervisorKind::Vmlab, false, &host, &find)
        else {
            panic!("expected configured VNC fallback");
        };
        assert_eq!(viewer.cmd, "custom-vnc {}");
        assert_eq!(viewer.transport, Transport::Unix);
        host.viewer = None;
        let ConsoleViewer::Vnc(Some(viewer)) =
            select_available(HypervisorKind::Vmlab, false, &host, &find)
        else {
            panic!("expected detected VNC fallback");
        };
        assert_eq!(viewer.cmd, "gvncviewer {}");
        host.vmlab_hv_viewer = None;
        assert!(matches!(
            select_available(HypervisorKind::Vmlab, false, &host, &available(&[])),
            ConsoleViewer::Vnc(None)
        ));
    }

    #[test]
    fn native_arguments_preserve_paths_and_leave_shm_detection_to_the_viewer() {
        let mut viewer = NativeViewer {
            binary: "/path with spaces/viewer".into(),
            release_chord: None,
            clipboard: Some("both".into()),
        };
        let expected = [
            "--display".into(),
            crate::paths::machine_runtime_dir("lab", crate::paths::MachineKind::Vm, "vm")
                .join("display.sock")
                .into_os_string(),
            "--machine".into(),
            "vm".into(),
            "--lab-socket".into(),
            crate::paths::lab_socket("lab").into_os_string(),
            "--clipboard=both".into(),
        ];
        let command = viewer.command("lab", "vm");
        assert_eq!(
            command.get_program(),
            OsStr::new("/path with spaces/viewer")
        );
        assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
        viewer.release_chord = Some("ctrl_r+alt_r".into());
        let command = viewer.command("lab", "vm");
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(&args[..7], expected);
        assert_eq!(&args[7..], ["--release-chord", "ctrl_r+alt_r"]);
    }

    #[test]
    fn the_log_names_each_machine_and_starts_again_when_it_is_large() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("state/viewer.log");
        for machine in ["lab/one", "lab/two"] {
            begin_log(&path, machine).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().next().unwrap().ends_with(" lab/one"));
        std::fs::write(&path, vec![b'x'; LOG_LIMIT as usize + 1]).unwrap();
        begin_log(&path, "lab/three").unwrap();
        assert!(path.metadata().unwrap().len() < 100);
    }

    #[test]
    fn native_command_runs_a_fake_executable_without_a_display_socket() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("fake viewer");
        std::fs::write(&binary, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\n").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(find_binary(&binary).is_none());
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(find_binary(&binary), Some(binary.clone()));
        let viewer = NativeViewer {
            binary: binary.clone(),
            release_chord: Some("ctrl_r+alt_r".into()),
            clipboard: None,
        };
        // A fork in a parallel test can briefly inherit the write handle
        // `fs::write` held, and exec then fails with ETXTBSY until that child
        // execs or exits; retry only that error.
        let status = (0..50)
            .find_map(|_| match viewer.command("fake-lab", "fake-vm").status() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    None
                }
                other => Some(other.unwrap()),
            })
            .expect("fake viewer stayed busy");
        assert!(status.success());
        let args = std::fs::read_to_string(binary.with_file_name("fake viewer.args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            viewer
                .command("fake-lab", "fake-vm")
                .get_args()
                .map(|a| a.to_str().unwrap())
                .collect::<Vec<_>>()
        );
    }
}
