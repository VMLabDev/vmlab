//! Shared apps (PRD §20): one guest program's windows on the host desktop,
//! carried by the guest family's own window protocol (ADR-0016).
//!
//! The host end runs here, in the CLI process, because only a process started
//! in the user's desktop session can reach the compositor or the X server. The
//! lab daemon opens the agent session and hands the CLI two unix sockets
//! (`machine.app_open`): `control`, carrying the session's records, and
//! `conns`, where every connection becomes one transport connection of the
//! protocol. This module picks the protocol ([`select_mode`]) and drives a
//! session ([`run`]); [`waypipe`] and [`rdp`] are the two host ends that are
//! client programs, and the X11 end is a cookie-checking proxy.
//!
//! The mode `console` (apps console B1, B2) is the fourth: a Windows guest
//! on vmlab-hv with the window device. It has no transport connection. The
//! CLI starts `vmlab-hv-viewer` in app mode on the session's control socket,
//! the machine's display socket and the lab daemon's socket, and waits for
//! it; the viewer exits with the program's code.

pub mod rdp;
pub mod waypipe;
pub mod x11;

use std::borrow::Cow;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;
use vmlab_agent_proto::app::{AppRecord, RecordDecoder};

use crate::proto::client::LabClient;
use crate::proto::{CommandError, ErrorCode, LabRequest};

/// Why a macOS guest shares no app (PRD §20.1): the three protocols are
/// waypipe and X11 from a Linux guest and RDP RemoteApp from a Windows one,
/// and macOS serves none of them.
pub const MACOS_UNSHARED: &str = "shared apps are not supported on macOS guests — vmlab carries \
     waypipe and X11 from Linux guests and RDP RemoteApp from Windows ones, and macOS serves \
     none of them; use `vmlab console` for its desktop";

/// The refusal for a macOS `machine`.
fn unshared(machine: &str) -> String {
    format!("`{machine}` is a macOS guest: {MACOS_UNSHARED}")
}

/// The refusal when the CLI has no desktop to put a window on (PRD §20.1).
pub const NO_GRAPHICAL_SESSION: &str =
    "no graphical session: neither WAYLAND_DISPLAY nor DISPLAY is set";

/// Which guest family a machine belongs to, as far as sharing an app goes:
/// Windows when its effective profile name starts with `windows`, macOS when
/// it starts with `macos`, else Linux (the same rule as `labd::guest_os`). A
/// container is Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestFamily {
    Linux,
    Windows,
    /// No window protocol vmlab carries runs on macOS, so it shares none.
    Macos,
}

impl GuestFamily {
    /// The family of a machine whose effective profile is `profile`.
    pub fn of_profile(profile: Option<&str>) -> Self {
        match profile {
            Some(p) if p.starts_with("windows") => Self::Windows,
            Some(p) if p.starts_with("macos") => Self::Macos,
            _ => Self::Linux,
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Linux => "a Linux guest",
            Self::Windows => "a Windows guest",
            Self::Macos => "a macOS guest",
        }
    }
}

/// The window protocol a session carries (PRD §20.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    Waypipe,
    X11,
    Rdp,
    /// A Windows guest on vmlab-hv with the window device (apps console).
    Console,
}

impl Mode {
    /// The spelling `machine.app_open` and `--via` use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waypipe => "waypipe",
            Self::X11 => "x11",
            Self::Rdp => "rdp",
            Self::Console => "console",
        }
    }

    /// The guest family that can serve this protocol.
    fn family(self) -> GuestFamily {
        match self {
            Self::Waypipe | Self::X11 => GuestFamily::Linux,
            Self::Rdp | Self::Console => GuestFamily::Windows,
        }
    }
}

/// What the CLI's own environment offers: the host session and which host
/// binaries it found. Read once by [`HostEnv::detect`], so the choice in
/// [`select_mode`] stays a pure function of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostEnv {
    /// `WAYLAND_DISPLAY` is set.
    pub wayland: bool,
    /// `DISPLAY` is set.
    pub x11: bool,
    /// The waypipe client, from host config or `PATH`.
    pub waypipe: Option<PathBuf>,
    /// The FreeRDP client, from host config or `PATH`.
    pub freerdp: Option<PathBuf>,
    /// The host config's `app_x11_fallback`: a guest without waypipe may be
    /// shared over X11 without `--via x11` (PRD §20.1).
    pub x11_fallback: bool,
    /// The native viewer, which shows a console session's windows: the host
    /// config's `vmlab_hv_viewer`, else beside `vmlab_hv`, else on `PATH`.
    pub viewer: Option<PathBuf>,
    /// The host config's `viewer_release_chord`, handed to the viewer.
    pub release_chord: Option<String>,
}

impl HostEnv {
    /// Read the host session from the environment and find the two client
    /// binaries (PRD §20.4): the host config's `waypipe` and `freerdp` when
    /// set, else `waypipe`, then `xfreerdp3` and `xfreerdp`, on `PATH`.
    pub fn detect() -> Self {
        let set = |var| std::env::var_os(var).is_some_and(|v| !v.is_empty());
        let cfg = crate::config::host::HostConfig::load_default_or_warn();
        let viewer = crate::viewer::native_binary(&cfg);
        Self {
            wayland: set("WAYLAND_DISPLAY"),
            x11: set("DISPLAY"),
            waypipe: cfg.waypipe.or_else(|| on_path("waypipe")),
            freerdp: cfg
                .freerdp
                .or_else(|| on_path("xfreerdp3"))
                .or_else(|| on_path("xfreerdp")),
            x11_fallback: cfg.app_x11_fallback,
            viewer,
            release_chord: cfg.viewer_release_chord,
        }
    }
}

/// `bin`'s full path when it is an executable file on `PATH`.
fn on_path(bin: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(bin))
        .find(|p| p.is_file())
}

/// The protocol [`select_mode`] chose, and the notice to print on stderr when
/// it is a fallback rather than the first choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    pub mode: Mode,
    pub notice: Option<String>,
}

/// Pick the protocol for one `app run` (PRD §20.1), or the refusal to print.
///
/// Windows is `console` when the machine can serve it (`console`: it runs on
/// vmlab-hv with the window device, B1) and the host has the native viewer,
/// else `rdp`. A Linux guest on a Wayland host is `waypipe`,
/// falling back to `x11` through Xwayland when the host has no waypipe and
/// `DISPLAY` is set; on an X11 host it is `x11`. `--via` overrides the choice
/// and never falls back, and one the guest family cannot serve is refused by
/// name.
pub fn select_mode(
    machine: &str,
    family: GuestFamily,
    console: bool,
    via: Option<Mode>,
    host: &HostEnv,
) -> Result<Selected, String> {
    // Before anything about the host: no host could share from it.
    if family == GuestFamily::Macos {
        return Err(unshared(machine));
    }
    if !host.wayland && !host.x11 {
        return Err(NO_GRAPHICAL_SESSION.into());
    }
    if let Some(mode) = via
        && mode.family() != family
    {
        return Err(format!(
            "`--via {}` shares apps from {}s; `{machine}` is {}",
            mode.as_str(),
            match mode.family() {
                GuestFamily::Linux => "Linux guest",
                GuestFamily::Windows => "Windows guest",
                GuestFamily::Macos => "macOS guest",
            },
            family.noun(),
        ));
    }
    let chosen = |mode| Ok(Selected { mode, notice: None });
    match (family, via) {
        (GuestFamily::Macos, _) => Err(unshared(machine)),
        (GuestFamily::Windows, Some(Mode::Console)) => {
            if !console {
                Err(format!(
                    "`--via console` needs the window device: set `window_device = true` on \
                     `{machine}` (with `secure_boot = false`)"
                ))
            } else if host.viewer.is_none() {
                Err(NO_HOST_VIEWER.into())
            } else {
                chosen(Mode::Console)
            }
        }
        (GuestFamily::Windows, None) if console && host.viewer.is_some() => chosen(Mode::Console),
        // The console path is the default (apps console AC11); RDP stays for
        // one release as the fallback, and says why it was picked.
        (GuestFamily::Windows, None) => {
            let why = if console {
                Cow::Borrowed(NO_HOST_VIEWER)
            } else {
                Cow::Owned(format!(
                    "`{machine}` has no window device for the console path (`window_device = \
                     true`, with `secure_boot = false`, gives it one)"
                ))
            };
            match host.freerdp {
                Some(_) => Ok(Selected {
                    mode: Mode::Rdp,
                    notice: Some(format!("{why}; {RDP_FALLBACK}")),
                }),
                None => Err(format!("{why}; {NO_HOST_FREERDP}")),
            }
        }
        (GuestFamily::Windows, Some(_)) => match host.freerdp {
            Some(_) => chosen(Mode::Rdp),
            None => Err(NO_HOST_FREERDP.into()),
        },
        (GuestFamily::Linux, Some(Mode::Waypipe)) => {
            if !host.wayland {
                Err("`--via waypipe` needs a Wayland session: WAYLAND_DISPLAY is not set".into())
            } else if host.waypipe.is_none() {
                Err(NO_HOST_WAYPIPE.into())
            } else {
                chosen(Mode::Waypipe)
            }
        }
        (GuestFamily::Linux, Some(_)) => {
            if host.x11 {
                chosen(Mode::X11)
            } else {
                Err("`--via x11` needs an X server: DISPLAY is not set".into())
            }
        }
        (GuestFamily::Linux, None) => {
            if !host.wayland {
                chosen(Mode::X11)
            } else if host.waypipe.is_some() {
                chosen(Mode::Waypipe)
            } else if host.x11 {
                Ok(Selected {
                    mode: Mode::X11,
                    notice: Some(format!(
                        "{NO_HOST_WAYPIPE}; falling back to X11 through Xwayland"
                    )),
                })
            } else {
                Err(format!(
                    "{NO_HOST_WAYPIPE}, and DISPLAY is not set, so there is no X11 to fall \
                     back to"
                ))
            }
        }
    }
}

const NO_HOST_VIEWER: &str = "this host has no `vmlab-hv-viewer` (beside vmlab-hv, on PATH, or \
     `vmlab_hv_viewer` in config.wcl), which shows a `console` session's windows";

const NO_HOST_FREERDP: &str = "no FreeRDP 3 on this host: shared apps from a Windows guest \
     need `xfreerdp3` or `xfreerdp` on PATH, or `freerdp` in config.wcl";

/// The end of the notice of an RDP fallback (apps console P3): RDP is kept
/// for one release after the console path became the default.
pub const RDP_FALLBACK: &str =
    "falling back to RDP RemoteApp (`--via rdp`), which a later release removes";

const NO_HOST_WAYPIPE: &str = "this host has no `waypipe` on PATH (or `waypipe` in config.wcl)";

/// Whether a refusal from the lab daemon falls back to X11, and the notice
/// that says so (PRD §20.1): the daemon answers `unsupported` when the guest
/// has no waypipe for the login, and the CLI falls back when it chose waypipe
/// itself, the host has `DISPLAY` set, and the host config allows it with
/// `app_x11_fallback = true`.
///
/// The guest answers the daemon's waypipe probe, so without that setting a
/// fallback would let the guest choose the one transport that opens the
/// host's X server to it (PRD §1.2). The X11 transport is the user's to opt
/// into.
pub fn daemon_fallback(
    mode: Mode,
    via: Option<Mode>,
    host: &HostEnv,
    refusal: &CommandError,
) -> Option<String> {
    (guest_lacks_waypipe(mode, via, refusal) && host.x11 && host.x11_fallback)
        .then(|| format!("{}; falling back to X11 through Xwayland", refusal.message))
}

/// Whether a refusal of a console open falls back to RDP (apps console
/// AC11): the CLI chose `console` itself, the host has FreeRDP, and the
/// refusal is not the missing IVSHMEM driver, which `app run` installs and
/// opens again. Every other refusal of the open (a machine started without
/// the device, nobody at the console, `--user` for another account) comes
/// before anything ran, and RDP RemoteApp serves those cases.
pub fn console_fallback(
    mode: Mode,
    via: Option<Mode>,
    host: &HostEnv,
    refusal: &CommandError,
) -> bool {
    mode == Mode::Console
        && via.is_none()
        && host.freerdp.is_some()
        && !refusal.message.contains(NO_IVSHMEM_DEVICE)
}

/// The refusal [`run`] reports when [`daemon_fallback`] gave none: the
/// daemon's own, with the two ways to X11 named when only the user's consent
/// is missing.
fn without_fallback(
    mode: Mode,
    via: Option<Mode>,
    host: &HostEnv,
    mut refusal: CommandError,
) -> CommandError {
    if guest_lacks_waypipe(mode, via, &refusal) && host.x11 && !host.x11_fallback {
        refusal.message.push_str(NO_X11_CONSENT);
    }
    refusal
}

const NO_X11_CONSENT: &str = "; X11 gives the guest program access to this desktop's X server, \
     so vmlab does not fall back to it on the guest's word: pass `--via x11`, or set \
     `app_x11_fallback = true` in config.wcl";

/// The one refusal a fallback can follow: the CLI chose waypipe itself and
/// the daemon says the guest has none.
fn guest_lacks_waypipe(mode: Mode, via: Option<Mode>, refusal: &CommandError) -> bool {
    mode == Mode::Waypipe && via.is_none() && refusal.code == ErrorCode::Unsupported
}

/// One `app run`, as the command line spelled it.
#[derive(Debug, Clone)]
pub struct Request {
    pub machine: String,
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub verbose: bool,
    /// Share this desktop's clipboard with the guest over an RDP session,
    /// both ways (`--clipboard`). Off unless asked for: a redirected
    /// clipboard lets the guest read every host copy without a paste.
    pub clipboard: bool,
    /// The lab daemon's socket, which a console session's viewer asks for
    /// the clipboard.
    pub lab_socket: Option<PathBuf>,
}

/// Run one shared-app session to its end and return the exit code `app run`
/// exits with: the program's, FreeRDP's on failure for `rdp`, or 130/143 when
/// interrupted. An RDP disconnect or logoff returns zero.
///
/// `selected` is [`select_mode`]'s answer. A waypipe session the daemon
/// refuses because the guest has no waypipe is reopened as X11 when
/// [`daemon_fallback`] says so, which takes the host config's consent.
pub async fn run(
    client: &LabClient,
    req: &Request,
    selected: Mode,
    via: Option<Mode>,
    host: &HostEnv,
) -> Result<i32> {
    match attempt(client, req, selected, host).await? {
        Attempt::Ran(code) => Ok(code),
        Attempt::Refused(refusal) if console_fallback(selected, via, host, &refusal) => {
            eprintln!("{}; {RDP_FALLBACK}", refusal.message);
            match attempt(client, req, Mode::Rdp, host).await? {
                Attempt::Ran(code) => Ok(code),
                Attempt::Refused(refusal) => Err(refusal.into()),
            }
        }
        Attempt::Refused(refusal) => match daemon_fallback(selected, via, host, &refusal) {
            Some(notice) => {
                eprintln!("{notice}");
                match attempt(client, req, Mode::X11, host).await? {
                    Attempt::Ran(code) => Ok(code),
                    Attempt::Refused(refusal) => Err(refusal.into()),
                }
            }
            None => Err(without_fallback(selected, via, host, refusal).into()),
        },
    }
}

enum Attempt {
    /// The daemon refused to open the session; nothing ran.
    Refused(CommandError),
    /// The session ran and ended with this exit code.
    Ran(i32),
}

/// Set up the host end for `mode`, open the session, and drive it.
async fn attempt(client: &LabClient, req: &Request, mode: Mode, host: &HostEnv) -> Result<Attempt> {
    if mode == Mode::Console {
        return console(client, req, host).await;
    }
    let mut end = match mode {
        Mode::Console => unreachable!("handled above"),
        Mode::Waypipe => {
            let bin = host
                .waypipe
                .as_deref()
                .ok_or_else(|| anyhow!(NO_HOST_WAYPIPE))?;
            HostEnd::Waypipe(waypipe::Client::start(bin, req.verbose).await?)
        }
        Mode::X11 => {
            let (cookie, adopt) = x11_end()?;
            HostEnd::X11 { cookie, adopt }
        }
        Mode::Rdp => {
            // Before the open: the agent turns Remote Desktop on and leaves
            // it on, so what the command line alone decides is refused first.
            rdp::check_request(host.freerdp.as_deref(), req)?;
            HostEnd::Rdp(rdp::Server::bind()?)
        }
    };
    let (argv, cwd) = match mode {
        // The RDP client names the program; the agent starts nothing.
        Mode::Rdp => (Vec::new(), None),
        _ => (req.argv.clone(), req.cwd.clone()),
    };
    let reply = client
        .send(LabRequest::MachineAppOpen {
            machine: req.machine.clone(),
            mode: mode.as_str().into(),
            argv,
            cwd,
            cookie: match &end {
                HostEnd::X11 { cookie, .. } => Some(cookie.clone()),
                _ => None,
            },
            user: req.user.clone(),
            password: req.password.clone(),
        })
        .await;
    let reply = match reply {
        Ok(reply) => reply,
        Err(e) => return Ok(Attempt::Refused(CommandError::from(e))),
    };
    let path = |key: &str| {
        reply[key]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("machine.app_open answered without `{key}`"))
    };
    let (control, conns) = (path("control")?, path("conns")?);
    if let HostEnd::Rdp(server) = &mut end {
        let creds = rdp::Credentials::from_reply(&reply["rdp"])?;
        server.prepare(host.freerdp.as_deref(), req, &creds)?;
    }
    drive(&req.machine, &control, &conns, &mut end, req.verbose)
        .await
        .map(Attempt::Ran)
}

/// A console session (B2): open it, start the viewer in app mode on its
/// sockets, and wait for the viewer, which exits with the program's code.
/// Interrupting `app run` ends the viewer, whose hang-up closes the session,
/// and the agent ends the job (B7).
async fn console(client: &LabClient, req: &Request, host: &HostEnv) -> Result<Attempt> {
    let viewer = host
        .viewer
        .as_deref()
        .ok_or_else(|| anyhow!(NO_HOST_VIEWER))?;
    let reply = client
        .send(LabRequest::MachineAppOpen {
            machine: req.machine.clone(),
            mode: Mode::Console.as_str().into(),
            argv: req.argv.clone(),
            cwd: req.cwd.clone(),
            cookie: None,
            user: req.user.clone(),
            password: req.password.clone(),
        })
        .await;
    let reply = match reply {
        Ok(reply) => reply,
        Err(e) => return Ok(Attempt::Refused(CommandError::from(e))),
    };
    let path = |key: &str| {
        reply[key]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("machine.app_open answered without `{key}`"))
    };
    let argv = console_viewer_args(
        &path("control")?,
        &path("display")?,
        req,
        host.release_chord.as_deref(),
    );
    let mut child = tokio::process::Command::new(viewer)
        .args(&argv)
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("starting {}", viewer.display()))?;
    use tokio::signal::unix::{SignalKind, signal};
    let mut sigterm = signal(SignalKind::terminate())?;
    let code = tokio::select! {
        status = child.wait() => {
            let status = status.with_context(|| format!("waiting for {}", viewer.display()))?;
            match status.code() {
                Some(code) => code,
                None => bail!("{} ended by a signal ({status})", viewer.display()),
            }
        }
        _ = tokio::signal::ctrl_c() => 130,
        _ = sigterm.recv() => 143,
    };
    Ok(Attempt::Ran(code))
}

/// The viewer's arguments for a console session: app mode on `control`,
/// the frames from `display`, and the lab socket for `--clipboard`.
fn console_viewer_args(
    control: &Path,
    display: &Path,
    req: &Request,
    release_chord: Option<&str>,
) -> Vec<std::ffi::OsString> {
    let mut argv: Vec<std::ffi::OsString> = vec![
        "--display".into(),
        display.into(),
        "--app-control".into(),
        control.into(),
        "--machine".into(),
        req.machine.clone().into(),
    ];
    if let Some(lab) = &req.lab_socket {
        argv.extend(["--lab-socket".into(), lab.into()]);
        if req.clipboard {
            argv.push("--clipboard".into());
        }
    }
    if let Some(chord) = release_chord {
        argv.extend(["--release-chord".into(), chord.into()]);
    }
    argv
}

/// Whether a console open failed because the guest has no IVSHMEM driver,
/// which the CLI installs on the first `app run` and then retries (U4).
pub fn wants_window_driver(refusal: &anyhow::Error) -> bool {
    refusal.to_string().contains(NO_IVSHMEM_DEVICE)
}

/// The words of the agent's refusal when the helper finds no window device,
/// which means the IVSHMEM driver is not installed.
const NO_IVSHMEM_DEVICE: &str = "no IVSHMEM device";

/// Adopt one guest-side connection: splice the `conns` stream it arrived on
/// to the host end.
type Adopt =
    Arc<dyn Fn(UnixStream) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

/// The host end of one session.
enum HostEnd {
    Waypipe(waypipe::Client),
    X11 { cookie: String, adopt: Adopt },
    Rdp(rdp::Server),
}

/// Something the host end did that the session reacts to.
enum HostEvent {
    /// The host-side client opened a transport connection (RDP).
    Accepted(UnixStream),
    /// The host-side client exited with this code.
    Exited(i32),
}

impl HostEnd {
    /// The next thing the host end does. Pends forever for an end with
    /// nothing to report, which is X11's.
    async fn event(&mut self) -> Result<HostEvent> {
        match self {
            Self::Waypipe(client) => Ok(HostEvent::Exited(client.wait().await?)),
            Self::X11 { .. } => std::future::pending().await,
            Self::Rdp(server) => server.event().await,
        }
    }
}

/// The X11 host end: a fresh session cookie, and the proxy that checks it on
/// every connection and swaps in the host display's own (T5's
/// `appshare::x11`). The one place this module touches X11.
fn x11_end() -> Result<(String, Adopt)> {
    let display = Arc::new(x11::HostDisplay::from_env()?);
    let cookie = x11::mint_cookie();
    let session_cookie = cookie.clone();
    let adopt: Adopt = Arc::new(move |guest: UnixStream| {
        let (display, cookie) = (display.clone(), session_cookie.clone());
        Box::pin(async move { x11::proxy(guest, &display, &cookie).await })
    });
    Ok((cookie, adopt))
}

/// Drive an opened session: relay its records and adopt its connections until
/// it ends, returning the exit code `app run` exits with.
async fn drive(
    machine: &str,
    control: &Path,
    conns: &Path,
    end: &mut HostEnd,
    verbose: bool,
) -> Result<i32> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut control = UnixStream::connect(control)
        .await
        .with_context(|| format!("connecting to {}", control.display()))?;
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut decoder = RecordDecoder::new();
    let mut buf = vec![0u8; 16 * 1024];
    let adopt: Option<Adopt> = match end {
        HostEnd::Waypipe(client) => Some(client.adopter()),
        HostEnd::X11 { adopt, .. } => Some(adopt.clone()),
        HostEnd::Rdp(_) => None,
    };
    loop {
        tokio::select! {
            read = control.read(&mut buf) => {
                let n = read.context("reading the session's control socket")?;
                if n == 0 {
                    bail!("the lab daemon closed the session on `{machine}` without saying why");
                }
                decoder.push(&buf[..n]);
                while let Some(record) = decoder.next_record().map_err(|e| anyhow!(e))? {
                    match record {
                        AppRecord::Ready { .. } => {
                            if let HostEnd::Rdp(server) = end {
                                server.start()?;
                            }
                        }
                        AppRecord::Pending => match &adopt {
                            Some(adopt) => splice_pending(machine, conns, adopt.clone()),
                            None => bail!("the agent announced a connection an RDP session never makes"),
                        },
                        record @ (AppRecord::Log { .. } | AppRecord::Diagnostic { .. }) => {
                            if let Some(text) = log_text(&record, verbose) {
                                eprintln!("[{machine}] {text}");
                            }
                        }
                        AppRecord::Exited { code } => return Ok(code),
                        AppRecord::Failed { msg } => bail!(printable(&msg).into_owned()),
                        // The records of a console session, which the viewer
                        // reads and this loop never drives.
                        AppRecord::WindowOpened { .. }
                        | AppRecord::WindowChanged { .. }
                        | AppRecord::WindowClosed { .. }
                        | AppRecord::WindowRefused { .. }
                        | AppRecord::Focused { .. }
                        | AppRecord::Focus { .. }
                        | AppRecord::Raise { .. }
                        | AppRecord::Close { .. }
                        | AppRecord::Resize { .. }
                        | AppRecord::DropFolder { .. }
                        | AppRecord::Drop { .. }
                        | AppRecord::Dropped { .. } => {
                            bail!("the agent sent a record of a `console` session on another mode's session")
                        }
                    }
                }
            }
            event = end.event() => match event? {
                HostEvent::Accepted(stream) => splice_accepted(machine, conns, stream),
                HostEvent::Exited(code) => return match end {
                    HostEnd::Rdp(server) => server.finish(code),
                    _ => Err(anyhow!("the host's waypipe client exited with code {code}")),
                },
            },
            _ = tokio::signal::ctrl_c() => return Ok(130),
            _ = sigterm.recv() => return Ok(143),
        }
    }
}

/// The text of a `log` or `diagnostic` record as the terminal is shown it:
/// the guest wrote it, so it goes through [`printable`].
fn log_text(record: &AppRecord, verbose: bool) -> Option<Cow<'_, str>> {
    match record {
        AppRecord::Log { text } => Some(printable(text)),
        AppRecord::Diagnostic { text } if verbose => Some(printable(text)),
        _ => None,
    }
}

/// One line of text the guest had a hand in, made safe to print among
/// vmlab's own lines: every control character but tab becomes U+FFFD, so an
/// escape sequence cannot move the cursor, set the title or rewrite a line
/// vmlab printed before. That takes the C1 range too, which some terminals
/// read as the same sequences.
pub(crate) fn printable(text: &str) -> Cow<'_, str> {
    let unsafe_char = |c: char| c.is_control() && c != '\t';
    if text.contains(unsafe_char) {
        Cow::Owned(text.replace(unsafe_char, "\u{fffd}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// A `pending` record: open the connection on `conns` that adopts the parked
/// guest connection, and hand it to the host end.
fn splice_pending(machine: &str, conns: &Path, adopt: Adopt) {
    let (machine, conns) = (machine.to_string(), conns.to_path_buf());
    tokio::spawn(async move {
        let result = async {
            let guest = UnixStream::connect(&conns).await?;
            adopt(guest).await
        }
        .await;
        if let Err(e) = result {
            eprintln!("[{machine}] a connection failed: {e:#}");
        }
    });
}

/// A connection the host-side client made: carry it to the guest through a
/// new connection on `conns`.
fn splice_accepted(machine: &str, conns: &Path, mut host: UnixStream) {
    let (machine, conns) = (machine.to_string(), conns.to_path_buf());
    tokio::spawn(async move {
        let result = async {
            let mut guest = UnixStream::connect(&conns).await?;
            tokio::io::copy_bidirectional(&mut host, &mut guest).await?;
            anyhow::Ok(())
        }
        .await;
        if let Err(e) = result {
            eprintln!("[{machine}] a connection failed: {e:#}");
        }
    });
}

/// A private directory for one session's host-side sockets: mode 0700 under
/// `$XDG_RUNTIME_DIR` (the system temp dir without one), removed on drop.
fn private_dir() -> Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;

    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    tempfile::Builder::new()
        .prefix("vmlab-app-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(&base)
        .with_context(|| format!("making a private directory in {}", base.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_logs_are_always_visible_and_diagnostics_need_verbose() {
        let program = AppRecord::Log {
            text: "waypipe diagnostic".into(),
        };
        let diagnostic = AppRecord::Diagnostic {
            text: "waypipe diagnostic".into(),
        };
        for verbose in [false, true] {
            assert_eq!(
                log_text(&program, verbose).as_deref(),
                Some("waypipe diagnostic")
            );
            assert_eq!(
                log_text(&diagnostic, verbose).as_deref(),
                verbose.then_some("waypipe diagnostic")
            );
        }
    }

    /// The guest writes a record's text, and vmlab prints it among its own
    /// status lines: no escape sequence or carriage return reaches the
    /// terminal (review F13).
    #[test]
    fn log_text_has_no_control_characters() {
        let hostile = "a\u{1b}]0;x\u{7}b\rc\td\u{9b}2Je\u{7f}";
        for record in [
            AppRecord::Log {
                text: hostile.into(),
            },
            AppRecord::Diagnostic {
                text: hostile.into(),
            },
        ] {
            let text = log_text(&record, true).unwrap();
            assert!(
                !text.chars().any(|c| c.is_control() && c != '\t'),
                "{text:?}"
            );
            assert_eq!(
                text,
                "a\u{fffd}]0;x\u{fffd}b\u{fffd}c\td\u{fffd}2Je\u{fffd}"
            );
        }
    }

    /// A `failed` record's message becomes the CLI's error line, and may
    /// quote the guest: it is cleaned the same way (review F13).
    #[tokio::test]
    async fn a_failed_message_has_no_control_characters() {
        let (_dir, control, conns) = fake_daemon(vec![AppRecord::Failed {
            msg: "gone\u{1b}[2K\rok".into(),
        }])
        .await;
        let mut end = HostEnd::X11 {
            cookie: String::new(),
            adopt: Arc::new(|_| Box::pin(async { Ok(()) })),
        };
        let err = drive("web", &control, &conns, &mut end, false)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "gone\u{fffd}[2K\u{fffd}ok");
    }

    /// A lab daemon that counts the requests it is sent and refuses each.
    struct CountingLab(Arc<std::sync::atomic::AtomicUsize>);

    #[async_trait::async_trait]
    impl crate::proto::server::Handler<LabRequest> for CountingLab {
        async fn handle(
            &self,
            _req: LabRequest,
            _stream: &crate::proto::server::Streamer,
        ) -> Result<serde_json::Value, CommandError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(CommandError::failed("the fake lab opens nothing"))
        }
    }

    /// FreeRDP's `/app` rules decide from the command line alone whether an
    /// argv can be carried. `machine.app_open` turns Remote Desktop on in the
    /// guest and leaves it on, so the refusal comes before it (review F11).
    #[tokio::test]
    async fn an_argv_freerdp_cannot_carry_is_refused_before_the_open() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("lab.sock");
        let sent = Arc::new(AtomicUsize::new(0));
        let _server =
            crate::proto::server::Server::bind(&sock, Arc::new(CountingLab(sent.clone())))
                .await
                .unwrap();
        let client = LabClient::connect(&sock).await.unwrap();
        let req = Request {
            machine: "win".into(),
            argv: vec!["notepad".into(), "it's.txt".into()],
            cwd: None,
            user: None,
            password: None,
            verbose: false,
            clipboard: false,
            lab_socket: None,
        };
        let host = host(true, true, false, true);

        let refusal = match attempt(&client, &req, Mode::Rdp, &host).await {
            Err(e) => e.to_string(),
            Ok(Attempt::Refused(e)) => panic!("the daemon was asked and refused: {}", e.message),
            Ok(Attempt::Ran(code)) => panic!("the session ran and exited {code}"),
        };
        assert!(refusal.contains("FreeRDP's `/app` option"), "{refusal}");
        assert_eq!(sent.load(Ordering::SeqCst), 0, "requests sent to the lab");

        // An argv FreeRDP can carry does reach the daemon.
        let req = Request {
            argv: vec!["notepad".into()],
            ..req
        };
        assert!(matches!(
            attempt(&client, &req, Mode::Rdp, &host).await,
            Ok(Attempt::Refused(_))
        ));
        assert_eq!(sent.load(Ordering::SeqCst), 1);
    }

    fn host(wayland: bool, x11: bool, waypipe: bool, freerdp: bool) -> HostEnv {
        HostEnv {
            wayland,
            x11,
            waypipe: waypipe.then(|| PathBuf::from("/usr/bin/waypipe")),
            freerdp: freerdp.then(|| PathBuf::from("/usr/bin/xfreerdp3")),
            x11_fallback: false,
            viewer: None,
            release_chord: None,
        }
    }

    /// `host` with `app_x11_fallback = true` in the host config.
    fn consenting(host: HostEnv) -> HostEnv {
        HostEnv {
            x11_fallback: true,
            ..host
        }
    }

    fn pick(family: GuestFamily, via: Option<Mode>, host: &HostEnv) -> Result<Selected, String> {
        select_mode("web", family, false, via, host)
    }

    /// The console path is the default for a Windows guest (apps console
    /// AC11): one with the window device gets `console` when the host has
    /// the viewer, and with no `--via` falls back to `rdp` with a notice
    /// that names why and that RDP goes away; `--via console` without the
    /// device or without the viewer is refused by name, and `--via rdp`
    /// still picks RDP with no notice.
    #[test]
    fn a_windows_guest_with_the_window_device_picks_console() {
        let with_viewer = HostEnv {
            viewer: Some(PathBuf::from("/opt/hv/vmlab-hv-viewer")),
            ..host(true, false, false, true)
        };
        let windows = GuestFamily::Windows;
        assert_eq!(
            select_mode("win", windows, true, None, &with_viewer),
            mode(Mode::Console)
        );
        assert_eq!(
            select_mode("win", windows, true, Some(Mode::Rdp), &with_viewer),
            mode(Mode::Rdp)
        );
        let fallback = |console, host: &HostEnv| {
            let picked = select_mode("win", windows, console, None, host).expect("picked");
            assert_eq!(picked.mode, Mode::Rdp);
            let notice = picked.notice.expect("an RDP fallback says so");
            assert!(
                notice.ends_with(
                    "falling back to RDP RemoteApp (`--via rdp`), which a later release removes"
                ),
                "{notice}"
            );
            notice
        };
        let no_device = fallback(false, &with_viewer);
        assert!(
            no_device.contains("`win` has no window device"),
            "{no_device}"
        );
        assert!(no_device.contains("window_device = true"), "{no_device}");
        let no_viewer = host(true, false, false, true);
        let notice = fallback(true, &no_viewer);
        assert!(notice.contains("no `vmlab-hv-viewer`"), "{notice}");
        // With neither the console path nor FreeRDP there is nothing to fall
        // back to, and the refusal names both.
        let neither =
            select_mode("win", windows, true, None, &host(true, false, false, false)).unwrap_err();
        assert!(neither.contains("no `vmlab-hv-viewer`"), "{neither}");
        assert!(neither.contains("no FreeRDP 3"), "{neither}");
        let err = select_mode("win", windows, true, Some(Mode::Console), &no_viewer).unwrap_err();
        assert!(err.contains("vmlab-hv-viewer"), "{err}");
        let err =
            select_mode("win", windows, false, Some(Mode::Console), &with_viewer).unwrap_err();
        assert!(err.contains("window_device = true"), "{err}");
        let err = select_mode(
            "web",
            GuestFamily::Linux,
            false,
            Some(Mode::Console),
            &with_viewer,
        )
        .unwrap_err();
        assert!(err.contains("Windows guest"), "{err}");
    }

    /// A console open the lab daemon refuses falls back to RDP only when the
    /// CLI chose `console` itself and the host has FreeRDP, and never for the
    /// missing IVSHMEM driver, which `app run` installs and opens again
    /// (apps console AC11).
    #[test]
    fn a_refused_console_open_falls_back_to_rdp_unless_forced() {
        let refusal = CommandError::new(
            ErrorCode::Unsupported,
            "`console` needs the window device: set `window_device = true` on `win`",
        );
        let host = HostEnv {
            viewer: Some(PathBuf::from("/opt/hv/vmlab-hv-viewer")),
            ..host(true, false, false, true)
        };
        assert!(console_fallback(Mode::Console, None, &host, &refusal));
        let nobody = CommandError::invalid("nobody is logged on at the console of `win`");
        assert!(console_fallback(Mode::Console, None, &host, &nobody));
        assert!(!console_fallback(
            Mode::Console,
            Some(Mode::Console),
            &host,
            &refusal
        ));
        assert!(!console_fallback(Mode::Rdp, None, &host, &refusal));
        let no_freerdp = HostEnv {
            freerdp: None,
            ..host.clone()
        };
        assert!(!console_fallback(
            Mode::Console,
            None,
            &no_freerdp,
            &refusal
        ));
        let driver = CommandError::failed("win: the helper found no IVSHMEM device");
        assert!(!console_fallback(Mode::Console, None, &host, &driver));
        assert!(wants_window_driver(&anyhow::Error::from(driver)));
    }

    /// The viewer of a console session is started in app mode on the
    /// session's control socket and the machine's display socket, with the
    /// lab socket, and `--clipboard` only when asked for (B2).
    #[test]
    fn the_console_viewer_gets_the_sessions_sockets() {
        let mut req = Request {
            machine: "win".into(),
            argv: vec!["notepad.exe".into()],
            cwd: None,
            user: None,
            password: None,
            verbose: false,
            clipboard: false,
            lab_socket: Some(PathBuf::from("/run/lab.sock")),
        };
        let args = |req: &Request, chord| {
            console_viewer_args(
                Path::new("/run/app-3.sock"),
                Path::new("/run/display.sock"),
                req,
                chord,
            )
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect::<Vec<_>>()
        };
        assert_eq!(
            args(&req, None),
            [
                "--display",
                "/run/display.sock",
                "--app-control",
                "/run/app-3.sock",
                "--machine",
                "win",
                "--lab-socket",
                "/run/lab.sock"
            ]
        );
        req.clipboard = true;
        let with = args(&req, Some("ctrl+alt"));
        assert!(with.ends_with(&[
            "--lab-socket".to_string(),
            "/run/lab.sock".into(),
            "--clipboard".into(),
            "--release-chord".into(),
            "ctrl+alt".into()
        ]));
        // The viewer refuses `--clipboard` without the lab socket.
        req.lab_socket = None;
        assert!(!args(&req, None).contains(&"--clipboard".to_string()));
    }

    fn mode(mode: Mode) -> Result<Selected, String> {
        Ok(Selected { mode, notice: None })
    }

    /// PRD §20.1's table, row by row: a Linux guest on Wayland rides waypipe,
    /// on X11 it rides X11, and a Windows guest rides the console path on
    /// either, or RDP as the fallback.
    #[test]
    fn every_row_of_the_protocol_table_picks_its_protocol() {
        use GuestFamily::*;
        assert_eq!(
            pick(Linux, None, &host(true, true, true, true)),
            mode(Mode::Waypipe)
        );
        assert_eq!(
            pick(Linux, None, &host(true, false, true, false)),
            mode(Mode::Waypipe)
        );
        assert_eq!(
            pick(Linux, None, &host(false, true, true, true)),
            mode(Mode::X11)
        );
        assert_eq!(
            pick(Linux, None, &host(false, true, false, false)),
            mode(Mode::X11)
        );
        // Without the window device or the viewer, RDP as the fallback,
        // with its notice (apps console AC11).
        for host in [
            host(true, true, true, true),
            host(false, true, false, true),
            host(true, false, false, true),
        ] {
            let picked = pick(Windows, None, &host).expect("picked");
            assert_eq!(picked.mode, Mode::Rdp, "{host:?}");
            assert!(picked.notice.is_some(), "{host:?}");
            let viewer = HostEnv {
                viewer: Some(PathBuf::from("/opt/hv/vmlab-hv-viewer")),
                ..host.clone()
            };
            assert_eq!(
                select_mode("web", Windows, true, None, &viewer),
                mode(Mode::Console)
            );
        }
    }

    /// A host with no waypipe falls back to X11 through Xwayland, and says
    /// so; with no `DISPLAY` either it refuses and names the missing waypipe.
    #[test]
    fn a_host_without_waypipe_falls_back_to_x11_or_refuses() {
        let fell_back = pick(GuestFamily::Linux, None, &host(true, true, false, false)).unwrap();
        assert_eq!(fell_back.mode, Mode::X11);
        assert_eq!(
            fell_back.notice.as_deref(),
            Some(
                "this host has no `waypipe` on PATH (or `waypipe` in config.wcl); falling \
                 back to X11 through Xwayland"
            )
        );
        let refused = pick(GuestFamily::Linux, None, &host(true, false, false, false)).unwrap_err();
        assert!(refused.contains("no `waypipe`"), "{refused}");
        assert!(refused.contains("no X11 to fall back to"), "{refused}");
    }

    /// With neither `WAYLAND_DISPLAY` nor `DISPLAY` there is no desktop, and
    /// no `--via` changes that.
    #[test]
    fn no_graphical_session_is_refused_in_the_prds_words() {
        for family in [GuestFamily::Linux, GuestFamily::Windows] {
            for via in [None, Some(Mode::Waypipe), Some(Mode::X11), Some(Mode::Rdp)] {
                assert_eq!(
                    pick(family, via, &host(false, false, true, true)),
                    Err("no graphical session: neither WAYLAND_DISPLAY nor DISPLAY is set".into())
                );
            }
        }
    }

    /// `--via` overrides the choice where the family can serve it, and never
    /// falls back: a forced waypipe with no host waypipe is refused.
    #[test]
    fn via_overrides_the_choice_without_falling_back() {
        use GuestFamily::*;
        assert_eq!(
            pick(Linux, Some(Mode::X11), &host(true, true, true, false)),
            mode(Mode::X11)
        );
        assert_eq!(
            pick(Linux, Some(Mode::Waypipe), &host(true, true, true, false)),
            mode(Mode::Waypipe)
        );
        assert_eq!(
            pick(Windows, Some(Mode::Rdp), &host(true, true, false, true)),
            mode(Mode::Rdp)
        );
        let forced = pick(Linux, Some(Mode::Waypipe), &host(true, true, false, false)).unwrap_err();
        assert!(forced.contains("no `waypipe`"), "{forced}");
        assert_eq!(
            pick(Linux, Some(Mode::Waypipe), &host(false, true, true, false)),
            Err("`--via waypipe` needs a Wayland session: WAYLAND_DISPLAY is not set".into())
        );
        assert_eq!(
            pick(Linux, Some(Mode::X11), &host(true, false, true, false)),
            Err("`--via x11` needs an X server: DISPLAY is not set".into())
        );
    }

    /// A `--via` the guest family cannot serve is refused by name (PRD §20.1).
    #[test]
    fn a_protocol_the_family_cannot_serve_is_refused_by_name() {
        let all = host(true, true, true, true);
        assert_eq!(
            pick(GuestFamily::Linux, Some(Mode::Rdp), &all),
            Err("`--via rdp` shares apps from Windows guests; `web` is a Linux guest".into())
        );
        assert_eq!(
            pick(GuestFamily::Windows, Some(Mode::Waypipe), &all),
            Err("`--via waypipe` shares apps from Linux guests; `web` is a Windows guest".into())
        );
        assert_eq!(
            pick(GuestFamily::Windows, Some(Mode::X11), &all),
            Err("`--via x11` shares apps from Linux guests; `web` is a Windows guest".into())
        );
    }

    /// A Windows guest with no FreeRDP on the host is refused, naming both
    /// binaries and the config key.
    #[test]
    fn a_windows_guest_needs_freerdp_on_the_host() {
        let refused = pick(GuestFamily::Windows, None, &host(true, true, true, false)).unwrap_err();
        assert!(refused.contains("`xfreerdp3` or `xfreerdp`"), "{refused}");
        assert!(refused.contains("`freerdp` in config.wcl"), "{refused}");
    }

    /// The daemon's `unsupported` for a guest without waypipe falls back to
    /// X11 only when the host config allows it, the CLI chose waypipe itself
    /// and `DISPLAY` is set, and the notice carries the daemon's reason.
    #[test]
    fn a_guest_without_waypipe_falls_back_only_when_waypipe_was_not_forced() {
        let refusal = CommandError::new(
            ErrorCode::Unsupported,
            "`web` has no `waypipe` on PATH for `dev`",
        );
        let both = consenting(host(true, true, true, false));
        assert_eq!(
            daemon_fallback(Mode::Waypipe, None, &both, &refusal).as_deref(),
            Some("`web` has no `waypipe` on PATH for `dev`; falling back to X11 through Xwayland")
        );
        assert_eq!(
            daemon_fallback(Mode::Waypipe, Some(Mode::Waypipe), &both, &refusal),
            None
        );
        assert_eq!(
            daemon_fallback(
                Mode::Waypipe,
                None,
                &consenting(host(true, false, true, false)),
                &refusal
            ),
            None
        );
        let other = CommandError::new(ErrorCode::NotFound, "no machine `web`");
        assert_eq!(daemon_fallback(Mode::Waypipe, None, &both, &other), None);
    }

    /// The guest answers the waypipe probe, so its refusal alone never picks
    /// X11 (review appshare-media F2): the fallback needs the host config's
    /// `app_x11_fallback`.
    #[test]
    fn a_guest_refusal_does_not_select_x11_unasked() {
        let unsupported = CommandError::new(
            ErrorCode::Unsupported,
            "`web` has no `waypipe` on PATH for `dev`",
        );
        let unasked = host(true, true, true, true);
        assert_eq!(
            daemon_fallback(Mode::Waypipe, None, &unasked, &unsupported),
            None
        );
        assert!(daemon_fallback(Mode::Waypipe, None, &consenting(unasked), &unsupported).is_some());
    }

    /// The refusal that takes the fallback's place names both ways to X11,
    /// and only where consent is all that is missing.
    #[test]
    fn a_refused_fallback_names_the_two_ways_to_x11() {
        let unsupported = || {
            CommandError::new(
                ErrorCode::Unsupported,
                "`web` has no `waypipe` on PATH for `dev`",
            )
        };
        let unasked = host(true, true, true, true);
        let told = without_fallback(Mode::Waypipe, None, &unasked, unsupported());
        assert_eq!(told.code, ErrorCode::Unsupported);
        assert_eq!(
            told.message,
            "`web` has no `waypipe` on PATH for `dev`; X11 gives the guest program access to \
             this desktop's X server, so vmlab does not fall back to it on the guest's word: \
             pass `--via x11`, or set `app_x11_fallback = true` in config.wcl"
        );
        // `--via waypipe` asked for no fallback, and with no `DISPLAY` there
        // is no X11 to name.
        for (via, host) in [
            (Some(Mode::Waypipe), unasked.clone()),
            (None, host(true, false, true, true)),
        ] {
            assert_eq!(
                without_fallback(Mode::Waypipe, via, &host, unsupported()).message,
                "`web` has no `waypipe` on PATH for `dev`"
            );
        }
        let other = CommandError::new(ErrorCode::NotFound, "no machine `web`");
        assert_eq!(
            without_fallback(Mode::Waypipe, None, &unasked, other).message,
            "no machine `web`"
        );
    }

    /// The guest family follows the profile name, the way `labd::guest_os`
    /// reads it.
    #[test]
    fn the_guest_family_follows_the_profile_name() {
        assert_eq!(
            GuestFamily::of_profile(Some("windows-11")),
            GuestFamily::Windows
        );
        assert_eq!(
            GuestFamily::of_profile(Some("windows-legacy")),
            GuestFamily::Windows
        );
        assert_eq!(GuestFamily::of_profile(Some("alpine")), GuestFamily::Linux);
        assert_eq!(GuestFamily::of_profile(None), GuestFamily::Linux);
    }

    /// A stand-in lab daemon: a `control` socket that sends `records`, and a
    /// `conns` socket that accepts one connection and says `conn` on it.
    async fn fake_daemon(records: Vec<AppRecord>) -> (tempfile::TempDir, PathBuf, PathBuf) {
        use tokio::io::AsyncWriteExt;
        use tokio::net::UnixListener;
        use vmlab_agent_proto::app::encode_record;

        let dir = tempfile::tempdir().unwrap();
        let (control, conns) = (dir.path().join("control"), dir.path().join("conns"));
        let control_l = UnixListener::bind(&control).unwrap();
        let conns_l = UnixListener::bind(&conns).unwrap();
        tokio::spawn(async move {
            let (mut c, _) = control_l.accept().await.unwrap();
            for r in records {
                c.write_all(&encode_record(&r)).await.unwrap();
            }
            // Hold the socket open until the CLI hangs up.
            let _ = c.read(&mut [0u8; 1]).await;
        });
        tokio::spawn(async move {
            if let Ok((mut s, _)) = conns_l.accept().await {
                s.write_all(b"conn").await.unwrap();
            }
        });
        (dir, control, conns)
    }

    /// The session driver adopts each `pending` connection through `conns`,
    /// and `exited` ends the session with the program's code.
    #[tokio::test]
    async fn a_pending_connection_is_adopted_and_exited_ends_the_session() {
        let (_dir, control, conns) = fake_daemon(vec![
            AppRecord::Ready { display: None },
            AppRecord::Pending,
            AppRecord::Log {
                text: "hello".into(),
            },
        ])
        .await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = Arc::new(std::sync::Mutex::new(Some(tx)));
        let adopt: Adopt = Arc::new(move |mut guest: UnixStream| {
            let tx = tx.clone();
            Box::pin(async move {
                let mut got = [0u8; 4];
                guest.read_exact(&mut got).await?;
                let _ = tx.lock().unwrap().take().unwrap().send(got);
                Ok(())
            })
        });
        let mut end = HostEnd::X11 {
            cookie: String::new(),
            adopt,
        };
        {
            let driving = drive("web", &control, &conns, &mut end, false);
            tokio::pin!(driving);
            // The fake daemon never sends `exited`, so the adoption is what
            // finishes first.
            let got = tokio::select! {
                got = rx => got.unwrap(),
                r = &mut driving => panic!("session ended early: {:?}", r.map_err(|e| e.to_string())),
            };
            assert_eq!(&got, b"conn");
        }

        let (_dir, control, conns) = fake_daemon(vec![AppRecord::Exited { code: 3 }]).await;
        assert_eq!(
            drive("web", &control, &conns, &mut end, false)
                .await
                .unwrap(),
            3
        );
    }

    /// FreeRDP starts on the agent's `ready`, which waits for the guest's RDP
    /// listener, and not on the daemon's reply: started sooner, its
    /// connection is refused and it gives up. A user logoff ends the session
    /// successfully.
    #[tokio::test]
    async fn freerdp_starts_on_ready_and_its_exit_ends_the_session() {
        use std::os::unix::fs::PermissionsExt;

        let bin_dir = tempfile::tempdir().unwrap();
        let (bin, started) = (
            bin_dir.path().join("freerdp"),
            bin_dir.path().join("started"),
        );
        std::fs::write(
            &bin,
            format!("#!/bin/sh\ncat > '{}'\nexit 12\n", started.display()),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let req = Request {
            machine: "win".into(),
            argv: vec!["notepad.exe".into()],
            cwd: None,
            user: None,
            password: None,
            verbose: false,
            clipboard: false,
            lab_socket: None,
        };
        let creds = rdp::Credentials {
            user: "dev".into(),
            domain: None,
            password: Some("pw".into()),
        };
        let rdp_end = || {
            let mut server = rdp::Server::bind().unwrap();
            server.prepare(Some(&bin), &req, &creds).unwrap();
            HostEnd::Rdp(server)
        };

        let (_dir, control, conns) = fake_daemon(vec![
            AppRecord::Log {
                text: "waiting for Remote Desktop to listen on 127.0.0.1:3389".into(),
            },
            AppRecord::Failed {
                msg: "no listener".into(),
            },
        ])
        .await;
        let mut end = rdp_end();
        assert!(
            drive("win", &control, &conns, &mut end, false)
                .await
                .is_err()
        );
        assert!(!started.exists(), "FreeRDP started before `ready`");

        let (_dir, control, conns) = fake_daemon(vec![AppRecord::Ready { display: None }]).await;
        let mut end = rdp_end();
        assert_eq!(
            drive("win", &control, &conns, &mut end, false)
                .await
                .unwrap(),
            0
        );
        let stdin = std::fs::read_to_string(&started).unwrap();
        assert!(stdin.contains("/app:program:notepad.exe\n"), "{stdin}");
    }

    /// `failed` ends the session with the daemon's message.
    #[tokio::test]
    async fn failed_ends_the_session_with_its_message() {
        let (_dir, control, conns) = fake_daemon(vec![AppRecord::Failed {
            msg: "the agent went away".into(),
        }])
        .await;
        let mut end = HostEnd::X11 {
            cookie: String::new(),
            adopt: Arc::new(|_| Box::pin(async { Ok(()) })),
        };
        let err = drive("web", &control, &conns, &mut end, false)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "the agent went away");
    }
}
