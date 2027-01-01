//! `vmlab console` attaches a native or VNC viewer to a VM (PRD §11).
//!
//! Every VM serves VNC on a unix socket. We pick a viewer with
//! [`crate::viewer::detect_for`]. A configured unix-socket VNC viewer dials
//! the socket directly. Detected VNC viewers connect through a localhost
//! display bridge.
//! With `--tcp` or no viewer at all we just bridge and print the address —
//! the WSL2 path, where the viewer lives on the Windows side.
//!
//! A localhost port is open to every user of the host, and `vnc.sock`
//! asks its clients for nothing. So each bridge has a password of its own
//! and asks every TCP peer for it ([`crate::vnc_auth`]) before it connects
//! that peer to the socket.
//!
//! Against a server (PRD §23, unfinished) the same command runs there first and
//! looks at the lab and the machine. Then the bridge is here, on this machine, and
//! each viewer gets a channel of the one connection to the server. No port opens
//! on the server.

use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use tokio::net::UnixStream;

use super::lab::{current_lab, lab_status, split_vm_ref};
use crate::cli::daemon;
use crate::clientd::{self, Want};
use crate::config::hypervisor::HypervisorKind;
use crate::proto::server::Server;
use crate::remote_console;
use crate::remote_console::clipboard::{Shared, VIEWER_TIMEOUT};
use crate::status::{MachineKind, PowerState};
use crate::viewer::{self, ConsoleViewer, Transport};

const CLIPBOARD_NEEDS: &str = "--clipboard requires vmlab-hv-viewer";

pub fn cmd_console(vm_ref: &str, tcp: bool, clipboard: Option<String>) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let (lab_opt, vm) = split_vm_ref(vm_ref)?;
        let lab = match lab_opt {
            Some(l) => l,
            None => {
                // The cwd's lab: a name registered from another checkout is
                // that checkout's display, not this one's (ADR-0011).
                let (name, root) = current_lab()?;
                daemon::check_registration(&name, &root).await?;
                name
            }
        };
        // Ensure the lab daemon is up so the socket exists.
        let client = daemon::try_lab_daemon(&lab)
            .await?
            .ok_or_else(|| anyhow!("lab \"{lab}\" is not running — `vmlab up` first"))?;

        let status = lab_status(&client).await?;
        let machine = status
            .machines
            .iter()
            .find(|m| m.name == vm)
            .ok_or_else(|| anyhow!("machine {lab}/{vm} not found"))?;
        if machine.kind() != MachineKind::Vm {
            bail!("machine {lab}/{vm} has no console display");
        }
        if machine.state == PowerState::Stopped {
            bail!("machine {lab}/{vm} is stopped — start it first");
        }
        let sock = crate::paths::machine_runtime_dir(&lab, crate::paths::MachineKind::Vm, &vm)
            .join("vnc.sock");
        let has_socket = || match sock.exists() {
            true => Ok(()),
            false => Err(anyhow!(
                "VNC socket for {lab}/{vm} not found ({})",
                sock.display()
            )),
        };
        if crate::client_paths::is_served() {
            // The viewer is at the client, which opens the console next.
            return has_socket();
        }
        let viewer = match viewer::detect_for(machine.hypervisor, tcp) {
            ConsoleViewer::Native(mut viewer) => {
                viewer.clipboard = clipboard;
                return viewer.launch(&lab, &vm);
            }
            ConsoleViewer::Vnc(_) if clipboard.is_some() => {
                bail!(CLIPBOARD_NEEDS)
            }
            ConsoleViewer::Vnc(viewer) => viewer,
        };

        has_socket()?;
        // No viewer (or --tcp forced): bridge and print the address for the
        // user to point any VNC client at (the WSL2 path).
        let Some(viewer) = viewer.filter(|_| !tcp) else {
            return hold_bridge(Display::Socket(sock), &lab, &vm).await;
        };
        match viewer.transport {
            // A host-configured unix-socket viewer dials the socket directly;
            // nothing to hold open.
            Transport::Unix => viewer::launch(&viewer, &sock.display().to_string()),
            // remote-viewer/gvncviewer/vncviewer need a TCP bridge held open
            // for the life
            // of the viewer. Run it in a detached helper so the terminal is
            // freed; the helper exits when the viewer window closes.
            Transport::Tcp => open_detached(None, &lab, &vm),
        }
    })
}

/// The console of a machine that runs on this server, which has said that there
/// is one.
pub(super) fn open_from_server(
    server: &str,
    lab: &str,
    vm: &str,
    tcp: bool,
    clipboard: Option<&str>,
) -> Result<()> {
    if !tcp {
        match viewer::detect_for(HypervisorKind::Vmlab, false) {
            ConsoleViewer::Native(_) => return open_native(server, lab, vm, clipboard),
            ConsoleViewer::Vnc(_) if clipboard.is_some() => bail!(CLIPBOARD_NEEDS),
            ConsoleViewer::Vnc(Some(_)) => return open_detached(Some(server), lab, vm),
            ConsoleViewer::Vnc(None) => {}
        }
    }
    let display = Display::Server {
        server: server.to_owned(),
        machine: format!("{lab}/{vm}"),
    };
    tokio::runtime::Runtime::new()?.block_on(hold_bridge(display, lab, vm))
}

/// The native viewer, from a helper in the background. The helper has nobody to tell
/// what goes wrong, so the first try is here.
fn open_native(server: &str, lab: &str, vm: &str, clipboard: Option<&str>) -> Result<()> {
    let machine = format!("{lab}/{vm}");
    tokio::runtime::Runtime::new()?.block_on(async {
        if clipboard.is_some() {
            clientd::call(server, Want::Clipboard(machine.clone())).await?;
        }
        clientd::call(server, Want::Picture(machine)).await
    })?;
    viewer::spawn_detached_native(server, lab, vm, clipboard)?;
    println!("opened {lab}/{vm} in vmlab-hv-viewer");
    Ok(())
}

/// Shows a machine of a server in the native viewer, until its window closes or the
/// machine is down. The viewer connects to a socket that is only for it.
pub fn run_native(server: &str, lab: &str, vm: &str, clipboard: Option<String>) -> Result<()> {
    let ConsoleViewer::Native(mut viewer) = viewer::detect_for(HypervisorKind::Vmlab, false) else {
        bail!("no vmlab-hv-viewer found");
    };
    viewer.clipboard = clipboard;
    tokio::runtime::Runtime::new()?.block_on(async {
        let folder = socket_folder()?;
        let socket = folder.path().join("display.sock");
        let listener = crate::labd::one_shot::bind_private(&socket)
            .with_context(|| format!("binding {}", socket.display()))?;
        let sound_socket = folder.path().join("sound.sock");
        let sounds = crate::labd::one_shot::bind_private(&sound_socket)
            .with_context(|| format!("binding {}", sound_socket.display()))?;
        let lab_socket = folder.path().join("lab.sock");
        let _clipboard = match viewer.clipboard {
            Some(_) => {
                let server = server.to_owned();
                let open = move |want| -> Pin<Box<dyn Future<Output = _> + Send>> {
                    let server = server.clone();
                    Box::pin(async move { clientd::call(&server, want).await })
                };
                let shared = Shared::new(lab, vm, Box::new(open));
                Some(Server::bind(&lab_socket, Arc::new(shared)).await?)
            }
            None => None,
        };
        let mut command = viewer.command_at(&socket, &lab_socket, Some(&sound_socket), vm);
        if viewer.clipboard.is_some() {
            command
                .arg("--clipboard-timeout")
                .arg(VIEWER_TIMEOUT.as_secs().to_string());
        }
        let mut window = tokio::process::Command::from(command)
            .envs(viewer::native_log(&format!("{server}: {lab}/{vm}")))
            .spawn()
            .context("starting vmlab-hv-viewer")?;
        let machine = format!("{lab}/{vm}");
        let open = async |want| clientd::call(server, want).await;
        tokio::select! {
            _ = window.wait() => Ok(()),
            // The viewer sees that this program has gone, and closes its window.
            end = remote_console::client::serve(listener, &machine, &open) => end,
            end = remote_console::sound::serve(sounds, &machine, &open) => end,
        }
    })
}

fn open_detached(server: Option<&str>, lab: &str, vm: &str) -> Result<()> {
    let password = viewer::spawn_detached_bridge(server, lab, vm)?;
    println!("opened {lab}/{vm} in a viewer (closes with the window)");
    println!("if the viewer asks for a password: {password}");
    Ok(())
}

/// Bridges, prints the address and waits for Ctrl-C.
async fn hold_bridge(display: Display, lab: &str, vm: &str) -> Result<()> {
    let password = crate::vnc_auth::new_password();
    let port = bridge(display, password.clone()).await?;
    // Take SIGINT before the address is printed: a reader that acts
    // on the address line may interrupt at once, and until the
    // handler is installed an interrupt kills the process.
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    println!("VNC for {lab}/{vm} on 127.0.0.1:{port}");
    println!("password: {password}");
    println!("connect a VNC viewer there (Ctrl-C to stop the bridge)");
    interrupt.recv().await;
    Ok(())
}

/// Where the bytes of a console come from.
#[derive(Clone)]
enum Display {
    /// The `vnc.sock` of a machine on this host.
    Socket(PathBuf),
    /// A machine on a server, as `lab/machine`.
    Server { server: String, machine: String },
}

impl Display {
    /// One RFB session.
    async fn open(&self) -> io::Result<UnixStream> {
        match self {
            Display::Socket(path) => UnixStream::connect(path).await,
            Display::Server { server, machine } => {
                clientd::call(server, Want::Console(machine.clone()))
                    .await
                    .map_err(io::Error::other)
            }
        }
    }
}

/// Hold a unix→TCP VNC bridge and the viewer for a backgrounded console
/// (the hidden `__vncbridge` verb spawned by [`viewer::spawn_detached_bridge`]).
/// Blocks until the viewer window closes, then exits — tearing the bridge
/// down. Runs detached, so it never ties up the user's terminal.
///
/// `server` is the one that the machine runs on, when it is not this host.
pub fn run_bridge(server: Option<String>, lab: String, vm: String) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        // A viewer that takes a socket gets one of its own for a server.
        let mut own_socket = None;
        let (display, sock) = match server.filter(|server| !server.is_empty()) {
            Some(server) => {
                let display = Display::Server {
                    server,
                    machine: format!("{lab}/{vm}"),
                };
                let folder = own_socket.insert(socket_folder()?);
                let sock = folder.path().join("vnc.sock");
                (display, sock)
            }
            None => {
                let sock =
                    crate::paths::machine_runtime_dir(&lab, crate::paths::MachineKind::Vm, &vm)
                        .join("vnc.sock");
                if !sock.exists() {
                    bail!("VNC socket for {lab}/{vm} not found ({})", sock.display());
                }
                (Display::Socket(sock.clone()), sock)
            }
        };
        let viewer = viewer::detect().ok_or_else(|| anyhow!("no VNC viewer found"))?;
        // `_handoff` is the file the viewer reads the password from. It is
        // removed when the helper ends.
        let (mut child, _handoff) = match viewer.transport {
            Transport::Unix => {
                if own_socket.is_some() {
                    relay(&sock, display)?;
                }
                let child = viewer::spawn_child(&viewer, &sock.display().to_string())?;
                (child, None)
            }
            Transport::Tcp => {
                // The command that started this helper made the password,
                // so that it could print it. It is in the environment and
                // not in the arguments, which every user of the host reads.
                let password = std::env::var(viewer::BRIDGE_PASSWORD_ENV)
                    .ok()
                    .filter(|password| crate::vnc_auth::is_password(password))
                    .unwrap_or_else(crate::vnc_auth::new_password);
                let port = bridge(display, password.clone()).await?;
                viewer::spawn_bridged(&viewer, port, &password)?
            }
        };
        // Hold the bridge alive until the viewer window is closed.
        tokio::task::spawn_blocking(move || child.wait()).await.ok();
        Ok(())
    })
}

/// A folder that only this account can enter, for the socket of one viewer.
fn socket_folder() -> Result<tempfile::TempDir> {
    let runtime = crate::paths::runtime_dir();
    crate::paths::ensure_private_dir(&runtime)?;
    tempfile::Builder::new()
        .prefix("console-")
        .tempdir_in(&runtime)
        .context("making a folder for the console")
}

/// Gives each caller of a new socket at `sock` a session of its own. Only this
/// account reaches it, so it asks for nothing, as the `vnc.sock` of a machine.
fn relay(sock: &Path, display: Display) -> Result<()> {
    let listener = crate::labd::one_shot::bind_private(sock)
        .with_context(|| format!("binding {}", sock.display()))?;
    tokio::spawn(async move {
        while let Ok((mut viewer, _)) = listener.accept().await {
            let display = display.clone();
            tokio::spawn(async move {
                if let Ok(mut server) = display.open().await {
                    crate::vnc_auth::carry(&mut viewer, &mut server).await;
                }
            });
        }
    });
    Ok(())
}

/// Bridge the VNC display of a VM to a localhost TCP port. Binds a VNC
/// display port (5900 + N) when one is free so viewers taking `host:N`
/// work, falling back to any free port for clients that take a raw port.
///
/// Every TCP peer must answer a VNC authentication challenge with
/// `password` before the bridge connects it to the display.
async fn bridge(display: Display, password: String) -> Result<u16> {
    use tokio::net::TcpListener;
    // Prefer a display port so `host:display` viewers connect cleanly.
    let mut listener = None;
    for display in 0u16..100 {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", 5900 + display)).await {
            listener = Some(l);
            break;
        }
    }
    let listener = match listener {
        Some(l) => l,
        None => TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("binding console TCP bridge")?,
    };
    let port = listener.local_addr()?.port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let display = display.clone();
            let password = password.clone();
            tokio::spawn(async move {
                let _ = serve_viewer(tcp, &display, &password).await;
            });
        }
    });
    Ok(port)
}

/// One bridged connection: admit the viewer, connect it to the display,
/// and copy both ways until either side closes.
async fn serve_viewer(
    mut tcp: tokio::net::TcpStream,
    display: &Display,
    password: &str,
) -> io::Result<()> {
    use crate::vnc_auth;

    // Nothing reaches the display for a peer without the password.
    let admitted = vnc_auth::challenge_viewer(&mut tcp, password).await?;
    let mut unix = match open_console(display).await {
        Ok(unix) => unix,
        Err(e) => {
            vnc_auth::refuse(&mut tcp, &admitted, "the console is not available").await?;
            return Err(e);
        }
    };
    vnc_auth::admit(&mut tcp, admitted).await?;

    vnc_auth::carry(&mut tcp, &mut unix).await;
    Ok(())
}

/// Connect to the display and take the handshake to where an admitted
/// viewer's stands.
async fn open_console(display: &Display) -> io::Result<UnixStream> {
    let mut unix = display.open().await?;
    crate::vnc_auth::open_server(&mut unix).await?;
    Ok(unix)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpStream, UnixListener};
    use tokio::sync::mpsc;

    use super::*;

    /// A fake `vnc.sock`: an RFB server that offers security type None, as
    /// vmlab-hv and QEMU do. It counts what it accepts and hands each
    /// connection to the test once the security result is sent.
    struct FakeVnc {
        _dir: tempfile::TempDir,
        sock: PathBuf,
        accepted: Arc<AtomicUsize>,
        sessions: mpsc::UnboundedReceiver<UnixStream>,
    }

    fn fake_vnc() -> FakeVnc {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vnc.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let (tx, sessions) = mpsc::unbounded_channel();
        let count = accepted.clone();
        tokio::spawn(async move {
            while let Ok((mut unix, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let tx = tx.clone();
                tokio::spawn(async move {
                    let mut version = [0u8; 12];
                    unix.write_all(b"RFB 003.008\n").await.ok()?;
                    unix.read_exact(&mut version).await.ok()?;
                    unix.write_all(&[1, 1]).await.ok()?;
                    unix.read_u8().await.ok()?;
                    unix.write_u32(0).await.ok()?;
                    tx.send(unix).ok()
                });
            }
        });
        FakeVnc {
            _dir: dir,
            sock,
            accepted,
            sessions,
        }
    }

    /// The viewer's half of the RFB handshake, up to the security result,
    /// which it returns (0 is success). It takes security type None when
    /// the server offers it, and else answers the VNC authentication
    /// challenge with `password`.
    async fn viewer_handshake(tcp: &mut TcpStream, password: &str) -> u32 {
        let mut version = [0u8; 12];
        tcp.read_exact(&mut version).await.unwrap();
        tcp.write_all(b"RFB 003.008\n").await.unwrap();
        let mut types = vec![0u8; tcp.read_u8().await.unwrap() as usize];
        tcp.read_exact(&mut types).await.unwrap();
        if types.contains(&1) {
            tcp.write_all(&[1]).await.unwrap();
        } else {
            assert_eq!(types, [2], "the bridge offers VNC authentication only");
            tcp.write_all(&[2]).await.unwrap();
            let mut challenge = [0u8; 16];
            tcp.read_exact(&mut challenge).await.unwrap();
            tcp.write_all(&crate::vnc_auth::response(password, &challenge))
                .await
                .unwrap();
        }
        tcp.read_u32().await.unwrap()
    }

    const PASSWORD: &str = "Ab3dEf7h";

    // display-2 F9: the bridge copied every TCP connection to `vnc.sock`
    // and asked the peer for nothing.
    #[tokio::test]
    async fn the_console_bridge_does_not_serve_an_unknown_tcp_peer() {
        let vnc = fake_vnc();
        let port = bridge(Display::Socket(vnc.sock.clone()), PASSWORD.into())
            .await
            .unwrap();
        let mut tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        // A peer vmlab did not start has no password to give.
        let result = viewer_handshake(&mut tcp, "").await;
        assert_ne!(result, 0, "the bridge let a peer in that gave no password");
        assert_eq!(
            vnc.accepted.load(Ordering::SeqCst),
            0,
            "the bridge connected an unknown peer to vnc.sock"
        );
        // The refusal ends the connection.
        let mut rest = Vec::new();
        let _ = tcp.read_to_end(&mut rest).await;
        assert_eq!(vnc.accepted.load(Ordering::SeqCst), 0);
    }

    // display-2 F12, first effect: the VM stops, and the viewer never
    // learns that the server is gone.
    #[tokio::test]
    async fn the_bridge_passes_a_server_close_to_the_viewer() {
        let mut vnc = fake_vnc();
        let port = bridge(Display::Socket(vnc.sock.clone()), PASSWORD.into())
            .await
            .unwrap();
        let mut tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        assert_eq!(viewer_handshake(&mut tcp, PASSWORD).await, 0);
        drop(vnc.sessions.recv().await.unwrap());
        let mut buf = [0u8; 16];
        assert_eq!(tcp.read(&mut buf).await.unwrap(), 0);
    }

    // display-2 F12, second effect: the viewer closes, and its session
    // stays in the display server.
    #[tokio::test]
    async fn the_bridge_passes_a_viewer_close_to_the_server() {
        let mut vnc = fake_vnc();
        let port = bridge(Display::Socket(vnc.sock.clone()), PASSWORD.into())
            .await
            .unwrap();
        let mut tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        assert_eq!(viewer_handshake(&mut tcp, PASSWORD).await, 0);
        let mut unix = vnc.sessions.recv().await.unwrap();
        drop(tcp);
        let mut buf = [0u8; 16];
        assert_eq!(unix.read(&mut buf).await.unwrap(), 0);
    }

    /// A viewer from the host config takes the path of a socket and does the whole
    /// handshake with the machine.
    #[tokio::test]
    async fn a_viewer_that_takes_a_socket_gets_one_for_a_machine_on_a_server() {
        use std::os::unix::fs::PermissionsExt as _;

        let mut vnc = fake_vnc();
        let folder = tempfile::tempdir().unwrap();
        let sock = folder.path().join("vnc.sock");
        relay(&sock, Display::Socket(vnc.sock.clone())).unwrap();
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let mut viewer = UnixStream::connect(&sock).await.unwrap();
        crate::vnc_auth::open_server(&mut viewer).await.unwrap();
        let mut unix = vnc.sessions.recv().await.unwrap();
        viewer.write_all(b"\x01").await.unwrap();
        assert_eq!(unix.read_u8().await.unwrap(), 1);
        drop(unix);
        assert_eq!(viewer.read(&mut [0]).await.unwrap(), 0);
    }
}
