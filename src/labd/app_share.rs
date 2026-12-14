//! The lab daemon's half of a **shared app** (PRD §20.3, ADR-0016):
//! `machine.app_open`.
//!
//! The host end of every window protocol runs in the CLI, because only a
//! process in the user's desktop session can reach the compositor or the X
//! server, and the daemon is headless (§11). So the daemon only brokers: it
//! opens the agent's app session and hands the CLI two unix sockets in the
//! machine's run directory.
//!
//! - **control** (`app-<id>.sock`) serves one client and relays the app
//!   channel's records to it verbatim, then one [`AppRecord::Exited`] or
//!   [`AppRecord::Failed`] translated from the control channel, which the CLI
//!   never sees. The client hanging up closes the session, which kills the
//!   guest program.
//! - **conns** (`app-<id>-conns.sock`) turns every connection into one
//!   `open_app_conn` channel and splices the two with half-close.
//!
//! A **console** session (apps console B1, B2) has no transport connection,
//! so it binds no conns socket. Its control socket carries records both
//! ways: the agent's window records to the client, and the client's
//! requests of B5 (`focus`, `raise`, `close`) to the agent, each checked to
//! be one. The reply names the machine's display socket, where the viewer
//! reads the windows' pixels (D8: pixels never pass through here).
//!
//! Both sockets are unlinked when the session ends, however it ends; a
//! machine stopping ends it, because the agent channel closes under it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use vmlab_agent_proto::app::{self, AppMode, AppRecord};
use vmlab_agent_proto::features;

use crate::appshare::MAX_APP_CONNECTIONS;
use crate::labd::guest_os::GuestOs;
use crate::labd::one_shot::ACCEPT_GRACE;
use crate::labd::vm_agent::{AgentHandle, AgentSession, Logon, SessionEvent};
use crate::proto::CommandError;
use crate::status::PowerState;

/// How long the `waypipe` probe may take. It is one `command -v` in a shell.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// How long the agent has to say who is logged on at the console.
const CONSOLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How many record bytes the control relay holds for a client that has not
/// connected yet. Records are small and the client connects at once; a
/// backlog this size means nobody is coming, and the session fails rather
/// than buffering without bound.
const BACKLOG_LIMIT: usize = 4 * 1024 * 1024;

/// The machine a shared app is opened on, as far as the broker needs it.
pub struct Target {
    pub name: String,
    pub guest_os: GuestOs,
    /// Where the session's sockets go, beside the machine's terminal sockets.
    pub run_dir: PathBuf,
    /// The machine runs on vmlab-hv (§22), which serves the window device.
    pub on_vmlab_hv: bool,
    /// The machine declares `window_device = true` (apps console AC4).
    pub window_device: bool,
    /// The machine's power state, asked when the agent channel closes under
    /// a session, so the words say whether to wait or that it stopped.
    pub state: StateProbe,
}

/// Reads a machine's power state on demand.
pub type StateProbe = Arc<dyn Fn() -> BoxFuture<'static, PowerState> + Send + Sync>;

/// The words of a session whose agent channel closed under it, with the
/// machine `state` read at that moment. A machine that still runs is one
/// whose agent is reconnecting: the Windows agent reopens its port after an
/// online snapshot restore, and a host connection open across that reopen
/// ends with every session on it (apps console checklist F2). Running the
/// app again a moment later reaches the reconnected agent.
fn channel_closed(machine: &str, state: PowerState) -> String {
    match state {
        PowerState::Running => format!(
            "the agent channel closed while `{machine}` kept running: its agent is \
             reconnecting, as it does after a snapshot restore; wait a moment and run the \
             app again"
        ),
        state => format!("the agent channel closed: `{machine}` is {state}"),
    }
}

/// What [`relay_control`] needs to word a closed agent channel.
struct Closed {
    machine: String,
    state: StateProbe,
}

impl Closed {
    async fn words(&self) -> String {
        channel_closed(&self.machine, (self.state)().await)
    }
}

/// `machine.app_open`'s arguments, before any of them is checked.
pub struct AppRequest {
    pub mode: String,
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub cookie: Option<String>,
    /// The `--user` the caller named, if any: a console session refuses one
    /// that is not the account at the console (Q3).
    pub user: Option<String>,
}

/// The three window protocols, before an X11 cookie is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    Waypipe,
    X11,
    Console,
}

impl Via {
    fn parse(mode: &str) -> Option<Via> {
        match mode {
            "waypipe" => Some(Via::Waypipe),
            "x11" => Some(Via::X11),
            "console" => Some(Via::Console),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Via::Waypipe => "waypipe",
            Via::X11 => "x11",
            Via::Console => "console",
        }
    }

    /// The guest family whose own window protocol this is (§20.1).
    fn family(self) -> GuestOs {
        match self {
            Via::Waypipe | Via::X11 => GuestOs::Linux,
            Via::Console => GuestOs::Windows,
        }
    }

    fn feature(self) -> &'static str {
        match self {
            Via::Waypipe => features::APP_WAYPIPE,
            Via::X11 => features::APP_X11,
            Via::Console => features::APP_CONSOLE,
        }
    }
}

fn family_name(os: GuestOs) -> &'static str {
    match os {
        GuestOs::Linux => "Linux",
        GuestOs::Windows => "Windows",
        GuestOs::Macos => "macOS",
    }
}

/// Open a shared app on `target` and serve its two sockets.
///
/// `logon` resolves who the program runs as (§20.2). It is a closure so the
/// refusals keep §20.3's order: a mode the machine cannot serve is refused
/// before an identity it would never use is looked up.
pub async fn open(
    target: &Target,
    agent: &AgentHandle,
    req: AppRequest,
    logon: impl FnOnce() -> Result<Option<Logon>, CommandError>,
) -> Result<Value, CommandError> {
    let machine = target.name.as_str();
    let via = Via::parse(&req.mode).ok_or_else(|| {
        CommandError::invalid(format!(
            "unknown shared-app mode `{}`: expected `waypipe`, `x11` or `console`",
            req.mode
        ))
    })?;
    if target.guest_os == GuestOs::Macos {
        return Err(CommandError::unsupported(format!(
            "`{machine}` is a macOS guest: {}",
            crate::appshare::MACOS_UNSHARED
        )));
    }
    if via.family() != target.guest_os {
        return Err(CommandError::unsupported(format!(
            "`{}` shares apps from {} guests; `{machine}` is a {} guest",
            via.name(),
            family_name(via.family()),
            family_name(target.guest_os),
        )));
    }
    if !agent.has_feature(via.feature()) {
        return Err(CommandError::unsupported(format!(
            "the agent on `{machine}` predates shared apps over `{}`; run `vmlab machine \
             repair-agent {machine}`",
            via.name()
        )));
    }

    if via == Via::Console {
        return open_console(target, agent, req, logon).await;
    }

    let logon = logon()?;

    let mode = match via {
        Via::Waypipe => AppMode::Waypipe,
        Via::Console => unreachable!("opened above"),
        Via::X11 => match req.cookie {
            Some(cookie) if app::valid_cookie(&cookie) => AppMode::X11 { cookie },
            Some(_) => {
                return Err(CommandError::invalid(
                    "an `x11` cookie is 32 lowercase hex digits",
                ));
            }
            None => {
                return Err(CommandError::invalid(
                    "`x11` needs the cookie the caller minted for this session",
                ));
            }
        },
    };
    if req.argv.is_empty() {
        return Err(CommandError::invalid(format!(
            "`{}` needs a program to run",
            via.name()
        )));
    }

    if via == Via::Waypipe {
        probe_waypipe(machine, agent, logon.as_ref()).await?;
    }

    let session = agent
        .open_app(mode, req.argv, Vec::new(), req.cwd, logon)
        .await
        .map_err(|e| CommandError::from(e).prefixed(machine))?;
    let id = session.id;
    let control = target.run_dir.join(format!("app-{id}.sock"));
    let conns = target.run_dir.join(format!("app-{id}-conns.sock"));
    serve(
        session,
        agent.clone(),
        closed_of(target),
        control.clone(),
        Some(conns.clone()),
    )?;

    Ok(json!({"session": id, "control": control, "conns": conns}))
}

/// The console half of [`open`] (apps console B1, B2), past the checks every
/// mode shares. It refuses by name, in this order: a machine not on
/// vmlab-hv, one without the window device, no program, nobody logged on at
/// the console (the fix is the `autologon` setting of the default login),
/// and a `--user` who is not the account at the console (Q3). The program
/// runs as the console's user, so the agent is handed no logon.
async fn open_console(
    target: &Target,
    agent: &AgentHandle,
    req: AppRequest,
    logon: impl FnOnce() -> Result<Option<Logon>, CommandError>,
) -> Result<Value, CommandError> {
    let machine = target.name.as_str();
    if !target.on_vmlab_hv {
        return Err(CommandError::unsupported(format!(
            "`console` shares apps from Windows guests on vmlab-hv; `{machine}` runs on QEMU"
        )));
    }
    if !target.window_device {
        return Err(CommandError::unsupported(format!(
            "`console` needs the window device: set `window_device = true` on `{machine}` \
             (with `secure_boot = false`) and restart it"
        )));
    }
    if req.argv.is_empty() {
        return Err(CommandError::invalid("`console` needs a program to run"));
    }
    let console = agent
        .console_user(CONSOLE_TIMEOUT)
        .await
        .map_err(|e| CommandError::failed(format!("{machine}: {e:#}")))?;
    let Some(console) = console else {
        return Err(CommandError::invalid(format!(
            "nobody is logged on at the console of `{machine}`, where a `console` app runs: \
             set `autologon = true` on its default `login {{}}` and run `vmlab up`"
        )));
    };
    if let Some(user) = &req.user {
        let wanted = logon()?;
        let account = wanted.as_ref().map_or(user.as_str(), |l| l.user.as_str());
        if !crate::labd::autologon::is_account(&console, account) {
            return Err(CommandError::invalid(format!(
                "`{console}` is logged on at the console of `{machine}`, and a `console` app \
                 runs as that user; `--user {user}` names another account"
            )));
        }
    }
    let session = agent
        .open_app(AppMode::Console, req.argv, Vec::new(), req.cwd, None)
        .await
        .map_err(|e| CommandError::from(e).prefixed(machine))?;
    let id = session.id;
    let control = target.run_dir.join(format!("app-{id}.sock"));
    serve(
        session,
        agent.clone(),
        closed_of(target),
        control.clone(),
        None,
    )?;
    Ok(json!({
        "session": id,
        "control": control,
        "display": target.run_dir.join("display.sock"),
        "console_user": console,
    }))
}

/// Refuse a waypipe session the guest cannot run, as `unsupported` — the one
/// code the CLI turns into its X11 fallback (§20.1). Asked as the identity
/// the program would run as, since `PATH` is that login's.
async fn probe_waypipe(
    machine: &str,
    agent: &AgentHandle,
    logon: Option<&Logon>,
) -> Result<(), CommandError> {
    let argv = ["sh", "-c", "command -v waypipe"]
        .map(String::from)
        .to_vec();
    let out = agent
        .exec(argv, Vec::new(), None, None, PROBE_TIMEOUT, logon.cloned())
        .await
        .map_err(|e| CommandError::from(e).prefixed(machine))?;
    if out.exit_code != 0 || String::from_utf8_lossy(&out.stdout).trim().is_empty() {
        let who = logon.map_or("the agent identity", |l| l.user.as_str());
        return Err(CommandError::unsupported(format!(
            "`{machine}` has no `waypipe` on PATH for `{who}`"
        )));
    }
    Ok(())
}

/// Bind the sockets and run the session behind them. Returns once they
/// exist, since the reply that names them has not been sent yet. A session
/// without `conns` is a console session: its client's requests go to the
/// agent.
fn closed_of(target: &Target) -> Closed {
    Closed {
        machine: target.name.clone(),
        state: Arc::clone(&target.state),
    }
}

fn serve(
    session: AgentSession,
    agent: AgentHandle,
    closed: Closed,
    control: PathBuf,
    conns: Option<PathBuf>,
) -> Result<()> {
    let control_listener = bind(&control)?;
    let conns_listener = match conns.as_deref().map(bind).transpose() {
        Ok(l) => l,
        Err(e) => {
            let _ = std::fs::remove_file(&control);
            return Err(e);
        }
    };
    let app = session.id;
    let resize = agent.has_feature(features::APP_CONSOLE_RESIZE);
    tokio::spawn(async move {
        let (notes_tx, notes) = tokio::sync::mpsc::channel(MAX_APP_CONNECTIONS);
        let accepting = conns_listener
            .map(|listener| tokio::spawn(accept_conns(listener, agent, app, notes_tx)));
        let requests = accepting.is_none().then(|| ClientRequests::new(resize));
        relay_control(session, control_listener, notes, requests, closed).await;
        // Dropping the accept loop drops every splice it runs, and each
        // dropped channel is closed on the agent.
        if let Some(accepting) = accepting {
            accepting.abort();
        }
        let _ = std::fs::remove_file(&control);
        if let Some(conns) = conns {
            let _ = std::fs::remove_file(&conns);
        }
    });
    Ok(())
}

/// The client's bytes on a console session's control socket, on their way
/// to the agent: only the requests of B5 pass, re-encoded. Anything else is
/// the refusal that ends the session. A `resize` (W9) to an agent without
/// [`features::APP_CONSOLE_RESIZE`] is dropped: that agent would end the
/// session on it, and the host window then keeps the guest window's size.
struct ClientRequests {
    decoder: app::RecordDecoder,
    resize: bool,
}

impl ClientRequests {
    fn new(resize: bool) -> Self {
        Self {
            decoder: app::RecordDecoder::new(),
            resize,
        }
    }

    fn pass(&mut self, data: &[u8]) -> Result<Vec<u8>, String> {
        self.decoder.push(data);
        let mut out = Vec::new();
        loop {
            match self.decoder.next_record() {
                Ok(None) => return Ok(out),
                Ok(Some(AppRecord::Resize { .. })) if !self.resize => {}
                Ok(Some(record)) if record.is_host_request() => {
                    out.extend(app::encode_record(&record))
                }
                Ok(Some(_)) => {
                    return Err(
                        "the client wrote a record that is not `focus`, `raise`, `close`, \
                         `resize` or `drop`"
                            .into(),
                    );
                }
                Err(e) => return Err(format!("the client's record stream is unusable: {e}")),
            }
        }
    }
}

/// A private socket at `path`: the same run directory as `term-<id>.sock`,
/// readable by the daemon's user alone.
fn bind(path: &Path) -> Result<UnixListener> {
    bind_staged(path, |_| {})
}

/// [`bind`], with `staged` called on the bound socket before it is moved to
/// `path`, for the test that it is never at `path` with the umask's mode.
///
/// `bind` creates the socket with the mode the umask leaves, so it is bound
/// in a fresh directory only the daemon's user can enter (`.s` and six random
/// characters, beside `path`), made 0600 there, and then renamed onto `path`.
/// The staged path is never longer than the longest socket name the run
/// directory's budget reserves (`paths::MACHINE_SOCKET_NAME_MAX`).
fn bind_staged(path: &Path, staged: impl FnOnce(&Path)) -> Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    let parent = path
        .parent()
        .with_context(|| format!("{} has no directory", path.display()))?;
    std::fs::create_dir_all(parent).ok();
    let stage = tempfile::Builder::new()
        .prefix(".s")
        .rand_bytes(6)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .with_context(|| format!("staging a socket in {}", parent.display()))?;
    let tmp = stage.path().join("s");
    let listener =
        UnixListener::bind(&tmp).with_context(|| format!("binding {}", path.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("restricting {}", path.display()))?;
    staged(&tmp);
    std::fs::rename(&tmp, path).with_context(|| format!("placing {}", path.display()))?;
    Ok(listener)
}

/// What one session event puts on the control socket.
enum Relay {
    /// Records the agent may write, encoded again by the daemon.
    More(Vec<u8>),
    /// The last record: the session is over.
    Last(Vec<u8>),
    /// The agent wrote what it may not. The bytes are the records before it
    /// and the daemon's own `failed` record; the session is over and the
    /// relay closes it on the agent.
    Rejected(Vec<u8>),
}

/// The agent's records on their way to the CLI. `exited` and `failed` end a
/// session and are the daemon's to write, so the relay decodes the agent's
/// stream and passes on only the records an agent writes. A guest controls
/// every byte of that stream.
#[derive(Default)]
struct AgentRecords {
    decoder: app::RecordDecoder,
}

impl AgentRecords {
    /// The bytes for the control socket that `data` from the agent yields:
    /// the complete records in it, or the refusal that ends the session.
    fn pass(&mut self, data: &[u8]) -> Relay {
        self.decoder.push(data);
        let mut out = Vec::new();
        loop {
            let refusal = match self.decoder.next_record() {
                Ok(None) => return Relay::More(out),
                Ok(Some(
                    record @ (AppRecord::Ready { .. }
                    | AppRecord::Pending
                    | AppRecord::Log { .. }
                    | AppRecord::Diagnostic { .. }
                    | AppRecord::WindowOpened { .. }
                    | AppRecord::WindowChanged { .. }
                    | AppRecord::WindowClosed { .. }
                    | AppRecord::WindowRefused { .. }
                    | AppRecord::Focused { .. }
                    | AppRecord::DropFolder { .. }
                    | AppRecord::Dropped { .. }),
                )) => {
                    out.extend(app::encode_record(&record));
                    continue;
                }
                Ok(Some(
                    AppRecord::Focus { .. }
                    | AppRecord::Raise { .. }
                    | AppRecord::Close { .. }
                    | AppRecord::Resize { .. }
                    | AppRecord::Drop { .. },
                )) => "the agent wrote a request, which only the host writes".into(),
                Ok(Some(AppRecord::Exited { .. })) => {
                    "the agent wrote an `exited` record, which only the lab daemon writes".into()
                }
                Ok(Some(AppRecord::Failed { .. })) => {
                    "the agent wrote a `failed` record, which only the lab daemon writes".into()
                }
                Err(e) => format!("the agent's record stream is unusable: {e}"),
            };
            out.extend(app::encode_record(&AppRecord::Failed { msg: refusal }));
            return Relay::Rejected(out);
        }
    }

    async fn relay_of(&mut self, ev: Option<SessionEvent>, closed: &Closed) -> Option<Relay> {
        let last = |record| Some(Relay::Last(app::encode_record(&record)));
        match ev {
            Some(SessionEvent::Data(bytes)) => Some(self.pass(&bytes)),
            Some(SessionEvent::Exited(code)) => last(AppRecord::Exited { code }),
            Some(SessionEvent::Error(msg)) => last(AppRecord::Failed { msg }),
            None => last(AppRecord::Failed {
                msg: closed.words().await,
            }),
            Some(SessionEvent::Stderr(_) | SessionEvent::Eof) => None,
        }
    }
}

/// Serve the control socket's one client until the session ends.
///
/// The session is drained from the start, client or no client: the agent
/// multiplexer closes a channel whose consumer stalls, so records that arrive
/// before the CLI connects wait here instead. A session that ends before then
/// still reaches the client, so a program that exits at once still reports
/// its code.
///
/// `notes` are the daemon's own lines for the CLI — a connection the agent
/// would not open — sent as `log` records beside the agent's. With
/// `requests` (a console session) the client's requests go to the agent;
/// otherwise what the client writes is read and ignored.
async fn relay_control(
    mut session: AgentSession,
    listener: UnixListener,
    mut notes: tokio::sync::mpsc::Receiver<String>,
    mut requests: Option<ClientRequests>,
    closed: Closed,
) {
    let note = |text: String| app::encode_record(&AppRecord::Log { text });
    let grace = tokio::time::sleep(ACCEPT_GRACE);
    tokio::pin!(grace);
    let mut backlog = Vec::new();
    let mut over = false;
    let mut records = AgentRecords::default();
    let client = loop {
        tokio::select! {
            accepted = listener.accept() => break accepted.ok().map(|(stream, _)| stream),
            _ = &mut grace => break None,
            // Leave refusal notes in their bounded queue until a client reads.
            ev = session.recv(), if !over => match records.relay_of(ev, &closed).await {
                Some(Relay::More(bytes)) => {
                    backlog.extend(bytes);
                    if backlog.len() > BACKLOG_LIMIT {
                        backlog.extend(app::encode_record(&AppRecord::Failed {
                            msg: "nobody read the session's records".into(),
                        }));
                        session.close().await;
                        return finish_unread(listener, backlog, grace).await;
                    }
                }
                Some(Relay::Last(bytes)) => {
                    backlog.extend(bytes);
                    over = true;
                }
                Some(Relay::Rejected(bytes)) => {
                    backlog.extend(bytes);
                    session.close().await;
                    return finish_unread(listener, backlog, grace).await;
                }
                None => {}
            },
        }
    };
    drop(listener);
    let Some(client) = client else {
        // Nobody came: the program the open started has nobody to show its
        // windows to, so it goes rather than lingering in the guest.
        if !over {
            session.close().await;
        }
        return;
    };

    let (mut client_rx, mut client_tx) = client.into_split();
    if client_tx.write_all(&backlog).await.is_err() {
        if !over {
            session.close().await;
        }
        return;
    }
    if over {
        return;
    }
    let mut from_client = vec![0u8; 16 * 1024];
    let sender = session.sender();
    loop {
        tokio::select! {
            n = client_rx.read(&mut from_client) => match n {
                Ok(0) | Err(_) => {
                    session.close().await;
                    return;
                }
                Ok(n) if requests.is_some() => match requests
                    .as_mut()
                    .expect("checked above")
                    .pass(&from_client[..n])
                {
                    Ok(bytes) => {
                        if !bytes.is_empty() && sender.send(&bytes).await.is_err() {
                            let _ = client_tx
                                .write_all(&app::encode_record(&AppRecord::Failed {
                                    msg: closed.words().await,
                                }))
                                .await;
                            session.close().await;
                            return;
                        }
                    }
                    Err(msg) => {
                        let _ = client_tx
                            .write_all(&app::encode_record(&AppRecord::Failed { msg }))
                            .await;
                        session.close().await;
                        return;
                    }
                },
                Ok(_) => {}
            },
            Some(text) = notes.recv() => {
                if client_tx.write_all(&note(text)).await.is_err() {
                    session.close().await;
                    return;
                }
            }
            ev = session.recv() => match records.relay_of(ev, &closed).await {
                Some(Relay::More(bytes)) => {
                    if client_tx.write_all(&bytes).await.is_err() {
                        session.close().await;
                        return;
                    }
                }
                Some(Relay::Last(bytes)) => {
                    let _ = client_tx.write_all(&bytes).await;
                    return;
                }
                Some(Relay::Rejected(bytes)) => {
                    let _ = client_tx.write_all(&bytes).await;
                    session.close().await;
                    return;
                }
                None => {}
            },
        }
    }
}

/// Hand a client that arrives within the grace whatever was held for it,
/// once the session is already over.
async fn finish_unread(
    listener: UnixListener,
    backlog: Vec<u8>,
    grace: std::pin::Pin<&mut tokio::time::Sleep>,
) {
    tokio::select! {
        accepted = listener.accept() => if let Ok((mut client, _)) = accepted {
            let _ = client.write_all(&backlog).await;
        },
        _ = grace => {}
    }
}

/// Accept transport connections for the app session `app` until aborted,
/// telling `notes` of each one the agent would not open.
async fn accept_conns(
    listener: UnixListener,
    agent: AgentHandle,
    app: u32,
    notes: tokio::sync::mpsc::Sender<String>,
) {
    let mut splices = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept(), if splices.len() < MAX_APP_CONNECTIONS => match accepted {
                Ok((stream, _)) => {
                    splices.spawn(conn(stream, agent.clone(), app, notes.clone()));
                }
                Err(e) => {
                    tracing::warn!("app session {app}: accepting a connection failed: {e}");
                    return;
                }
            },
            Some(_) = splices.join_next() => {}
        }
    }
}

/// One transport connection: its own agent channel, spliced both ways.
async fn conn(
    stream: UnixStream,
    agent: AgentHandle,
    app: u32,
    notes: tokio::sync::mpsc::Sender<String>,
) {
    match agent.open_app_conn(app).await {
        Ok(session) => splice(stream, session).await,
        // Only this connection fails: dropping the stream closes it, and the
        // protocol's own client decides what one refused connection means.
        // Its client sees only the close, so the reason goes to the CLI.
        Err(e) => {
            tracing::warn!("app session {app}: opening a connection failed: {e:#}");
            let _ = notes.try_send(format!("a connection could not be opened: {e:#}"));
        }
    }
}

/// Copy bytes both ways with half-close, as an exec's channel carries them:
/// the client's EOF becomes the agent's `eof`, and the agent's EOF shuts the
/// client's write half. Done when both halves are, or at once when the
/// channel ends.
async fn splice(stream: UnixStream, mut session: AgentSession) {
    let (mut client_rx, mut client_tx) = stream.into_split();
    let sender = session.sender();
    let up = async move {
        use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
        use std::os::fd::AsFd;

        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = client_rx.read(&mut buf).await.map_err(|_| ())?;
            if n == 0 {
                // Send EOF even when the guest already half-closed its end:
                // two half-closes also produce POLLHUP.
                sender.eof().await.map_err(|_| ())?;
                // A timed-out X11 proxy drops both halves. Don't wait for
                // a silent guest to send EOF after the client is gone.
                let mut fds = [PollFd::new(client_rx.as_ref().as_fd(), PollFlags::empty())];
                poll(&mut fds, PollTimeout::ZERO).map_err(|_| ())?;
                let events = fds[0].revents().unwrap_or(PollFlags::empty());
                if events.contains(PollFlags::POLLHUP) {
                    return Err(());
                }
                return Ok(());
            }
            sender.send(&buf[..n]).await.map_err(|_| ())?;
        }
    };
    let down = async {
        loop {
            match session.recv().await {
                Some(SessionEvent::Data(bytes)) => {
                    client_tx.write_all(&bytes).await.map_err(|_| ())?;
                }
                Some(SessionEvent::Eof) => return client_tx.shutdown().await.map_err(|_| ()),
                Some(SessionEvent::Stderr(_)) => {}
                Some(SessionEvent::Exited(_) | SessionEvent::Error(_)) | None => return Err(()),
            }
        }
    };
    let _ = tokio::try_join!(up, down);
    session.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::{Mutex, mpsc};
    use vmlab_agent_proto::{
        AgentMsg, Frame, FrameDecoder, FrameKind, HostMsg, PROTO_VERSION, encode_ctrl, encode_frame,
    };

    /// What the scripted agent saw the host send, apart from the handshake
    /// and credit grants.
    #[derive(Debug)]
    enum Seen {
        Ctrl(HostMsg),
        Data(u32, Vec<u8>),
    }

    /// An agent whose every answer the test writes. It handshakes with the
    /// features it was given and otherwise only reports what arrived.
    struct Scripted {
        seen: mpsc::UnboundedReceiver<Seen>,
        tx: Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    }

    impl Scripted {
        async fn say(&self, msg: AgentMsg) {
            let _ = self
                .tx
                .lock()
                .await
                .write_all(&encode_ctrl(&msg).unwrap())
                .await;
        }

        async fn data(&self, id: u32, bytes: &[u8]) {
            let frame = encode_frame(FrameKind::Data, id, bytes);
            let _ = self.tx.lock().await.write_all(&frame).await;
        }

        async fn record(&self, id: u32, record: AppRecord) {
            self.data(id, &app::encode_record(&record)).await;
        }

        async fn next(&mut self) -> Seen {
            tokio::time::timeout(Duration::from_secs(5), self.seen.recv())
                .await
                .expect("the host sent nothing")
                .expect("the host hung up")
        }

        async fn next_ctrl(&mut self) -> HostMsg {
            match self.next().await {
                Seen::Ctrl(msg) => msg,
                other => panic!("expected a control message, got {other:?}"),
            }
        }

        /// Answer the waypipe probe with `found`, checking it ran as `who`.
        async fn answer_probe(&mut self, found: bool, who: Option<&str>) {
            let HostMsg::OpenExec {
                id, argv, logon, ..
            } = self.next_ctrl().await
            else {
                panic!("expected the waypipe probe");
            };
            assert_eq!(argv, ["sh", "-c", "command -v waypipe"]);
            assert_eq!(logon.map(|l| l.user).as_deref(), who);
            self.say(AgentMsg::Opened { id }).await;
            // A collected exec closes its stdin at once.
            assert!(matches!(self.next_ctrl().await, HostMsg::Eof { id: eof } if eof == id));
            if found {
                self.data(id, b"/usr/bin/waypipe\n").await;
            }
            self.say(AgentMsg::Exited {
                id,
                code: if found { 0 } else { 1 },
            })
            .await;
        }

        /// Accept the `open_app`, returning its channel and mode.
        async fn accept_app(&mut self) -> (u32, AppMode, Vec<String>, Option<Logon>) {
            let HostMsg::OpenApp {
                id,
                mode,
                argv,
                logon,
                ..
            } = self.next_ctrl().await
            else {
                panic!("expected open_app");
            };
            self.say(AgentMsg::Opened { id }).await;
            (id, mode, argv, logon)
        }
    }

    async fn scripted(features: &[&str]) -> (tempfile::TempDir, AgentHandle, Scripted) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (seen_tx, seen) = mpsc::unbounded_channel();
        let (tx_slot, tx_rx) = tokio::sync::oneshot::channel();
        let features: Vec<String> = features.iter().map(|f| f.to_string()).collect();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rx, tx) = stream.into_split();
            let tx = Arc::new(Mutex::new(tx));
            let _ = tx_slot.send(tx.clone());
            let mut dec = FrameDecoder::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = match rx.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                dec.push(&buf[..n]);
                while let Some(Frame {
                    kind,
                    channel,
                    payload,
                }) = dec.next_frame()
                {
                    if kind != FrameKind::Ctrl {
                        let _ = seen_tx.send(Seen::Data(channel, payload));
                        continue;
                    }
                    match serde_json::from_slice(&payload).unwrap() {
                        HostMsg::Hello { token, .. } => {
                            let hello = AgentMsg::Hello {
                                proto_version: PROTO_VERSION,
                                agent_version: "0.1.0-mock".into(),
                                os: "linux".into(),
                                features: features.clone(),
                                token,
                                instance: None,
                            };
                            let _ = tx
                                .lock()
                                .await
                                .write_all(&encode_ctrl(&hello).unwrap())
                                .await;
                        }
                        HostMsg::WindowAdjust { .. } => {}
                        msg => {
                            let _ = seen_tx.send(Seen::Ctrl(msg));
                        }
                    }
                }
            }
        });
        let handle = AgentHandle::connect(&path, Duration::from_secs(5))
            .await
            .unwrap();
        let tx = tx_rx.await.unwrap();
        (dir, handle, Scripted { seen, tx })
    }

    const ALL: &[&str] = &[features::APP_WAYPIPE, features::APP_X11];

    #[tokio::test]
    async fn waypipe_log_split_is_negotiated_with_the_agent() {
        for supported in [false, true] {
            let advertised = if supported {
                vec![features::APP_WAYPIPE, features::APP_LOG_SPLIT]
            } else {
                vec![features::APP_WAYPIPE]
            };
            let (_dir, agent, mut script) = scripted(&advertised).await;
            let opening = agent.open_app(AppMode::Waypipe, vec!["true".into()], vec![], None, None);
            let accepting = async {
                let message = script.next_ctrl().await;
                let wire = serde_json::to_value(&message).unwrap();
                if supported {
                    assert_eq!(wire["split_logs"], true);
                } else {
                    assert!(
                        wire.get("split_logs").is_none(),
                        "old agents get the old open"
                    );
                }
                let HostMsg::OpenApp { id, split_logs, .. } = message else {
                    panic!("expected open_app");
                };
                assert_eq!(split_logs, supported);
                script.say(AgentMsg::Opened { id }).await;
            };
            let (opened, ()) = tokio::join!(opening, accepting);
            opened.unwrap().close().await;
        }
    }

    fn target(dir: &Path, os: GuestOs) -> Target {
        Target {
            name: "web".into(),
            guest_os: os,
            run_dir: dir.join("run"),
            on_vmlab_hv: true,
            window_device: true,
            state: state_of(PowerState::Running),
        }
    }

    fn state_of(state: PowerState) -> StateProbe {
        Arc::new(move || Box::pin(async move { state }))
    }

    fn request(mode: &str, argv: &[&str]) -> AppRequest {
        AppRequest {
            mode: mode.into(),
            argv: argv.iter().map(|a| a.to_string()).collect(),
            cwd: None,
            cookie: None,
            user: None,
        }
    }

    fn dev() -> Option<Logon> {
        Some(Logon {
            user: "dev".into(),
            secret: "hunter2".into(),
            elevated: false,
        })
    }

    fn cookie() -> String {
        "0123456789abcdef".repeat(2)
    }

    /// Open on a fresh scripted agent, answering the agent's side with
    /// `script` concurrently.
    async fn open_scripted<F, Fut>(
        os: GuestOs,
        req: AppRequest,
        logon: Option<Logon>,
        script: F,
    ) -> (tempfile::TempDir, Scripted, Result<Value, CommandError>)
    where
        F: FnOnce(Scripted) -> Fut,
        Fut: Future<Output = Scripted>,
    {
        let (dir, agent, script_end) = scripted(ALL).await;
        let target = target(dir.path(), os);
        let (reply, script_end) =
            tokio::join!(open(&target, &agent, req, || Ok(logon)), script(script_end));
        (dir, script_end, reply)
    }

    async fn read_record(stream: &mut UnixStream) -> AppRecord {
        let mut dec = app::RecordDecoder::new();
        let mut buf = [0u8; 4096];
        loop {
            if let Some(r) = dec.next_record().unwrap() {
                return r;
            }
            let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
                .await
                .expect("no record arrived")
                .unwrap();
            assert!(n > 0, "control socket closed before a record");
            dec.push(&buf[..n]);
        }
    }

    async fn gone(path: &Path) -> bool {
        for _ in 0..100 {
            if !path.exists() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    fn path_of(reply: &Value, key: &str) -> PathBuf {
        PathBuf::from(reply[key].as_str().unwrap())
    }

    /// A waypipe open probes the guest as the login, opens the session as
    /// that login and answers with the two sockets, private to the daemon's
    /// user, named after the session.
    #[tokio::test]
    async fn a_waypipe_open_probes_then_replies_with_both_sockets() {
        let (_dir, _agent, reply) = open_scripted(
            GuestOs::Linux,
            request("waypipe", &["foot"]),
            dev(),
            |mut a| async move {
                a.answer_probe(true, Some("dev")).await;
                let (id, mode, argv, logon) = a.accept_app().await;
                assert_eq!(id, 2);
                assert_eq!(mode, AppMode::Waypipe);
                assert_eq!(argv, ["foot"]);
                assert_eq!(logon.unwrap().user, "dev");
                a
            },
        )
        .await;
        let reply = reply.unwrap();
        assert_eq!(reply["session"], 2);
        let control = path_of(&reply, "control");
        let conns = path_of(&reply, "conns");
        assert!(control.ends_with("run/app-2.sock"), "{control:?}");
        assert!(conns.ends_with("run/app-2-conns.sock"), "{conns:?}");
        use std::os::unix::fs::PermissionsExt;
        for sock in [&control, &conns] {
            let mode = std::fs::metadata(sock).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{sock:?}");
        }
    }

    /// A session socket is not at its path until it is 0600, and before that
    /// it sits in a directory only the daemon's user can enter, so it is
    /// never reachable with the mode the umask leaves (appshare-media N8,
    /// guest-agents-2 N9). The staging directory goes away and the socket
    /// still takes connections at its path.
    #[tokio::test]
    async fn a_session_socket_is_private_before_it_is_at_its_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        std::fs::create_dir(&run).unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = run.join("app-4294967295-conns.sock");
        let mut seen = false;
        let listener = bind_staged(&path, |tmp| {
            seen = true;
            assert!(
                !path.exists(),
                "the socket is at its path before it is private"
            );
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(tmp), 0o600, "{tmp:?}");
            assert_eq!(mode(tmp.parent().unwrap()), 0o700, "{tmp:?}");
            assert!(tmp.as_os_str().len() <= path.as_os_str().len(), "{tmp:?}");
        })
        .unwrap();
        assert!(seen);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let left: Vec<_> = std::fs::read_dir(&run)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            [std::ffi::OsString::from("app-4294967295-conns.sock")]
        );
        let (client, server) = tokio::join!(UnixStream::connect(&path), listener.accept());
        client.unwrap();
        server.unwrap();
    }

    /// An X11 open carries the caller's cookie to the agent and needs no
    /// probe: X11 needs nothing installed in the guest.
    #[tokio::test]
    async fn an_x11_open_carries_the_cookie() {
        let mut req = request("x11", &["xeyes"]);
        req.cookie = Some(cookie());
        let (_dir, _agent, reply) = open_scripted(GuestOs::Linux, req, None, |mut a| async move {
            let (_, mode, _, logon) = a.accept_app().await;
            assert_eq!(mode, AppMode::X11 { cookie: cookie() });
            assert!(logon.is_none(), "no login is the agent identity");
            a
        })
        .await;
        let reply = reply.unwrap();
        assert_eq!(reply["session"], 1);
    }

    /// The agent refusing the open is the reply, under the machine's name,
    /// and leaves no socket behind.
    #[tokio::test]
    async fn an_agent_refusal_is_the_reply() {
        let mut req = request("x11", &["xeyes"]);
        req.cookie = Some(cookie());
        let (dir, _agent, reply) = open_scripted(GuestOs::Linux, req, None, |mut a| async move {
            let HostMsg::OpenApp { id, .. } = a.next_ctrl().await else {
                panic!("expected open_app");
            };
            a.say(AgentMsg::Error {
                id: Some(id),
                msg: "app: cannot make the X socket directory".into(),
            })
            .await;
            a
        })
        .await;
        let err = reply.unwrap_err();
        assert_eq!(err.message, "web: app: cannot make the X socket directory");
        assert!(!dir.path().join("run").exists());
    }

    async fn x11_session() -> (tempfile::TempDir, Scripted, u32, Value) {
        let mut req = request("x11", &["xeyes"]);
        req.cookie = Some(cookie());
        let (dir, agent, reply) = open_scripted(GuestOs::Linux, req, None, |mut a| async move {
            a.accept_app().await;
            a
        })
        .await;
        let reply = reply.unwrap();
        let id = reply["session"].as_u64().unwrap() as u32;
        (dir, agent, id, reply)
    }

    /// The agent's records reach the CLI byte for byte — including those
    /// sent before it connected — and its exit becomes an `exited` record,
    /// after which the control socket closes and both sockets go.
    #[tokio::test]
    async fn records_are_relayed_and_the_exit_ends_the_session() {
        let (_dir, agent, id, reply) = x11_session().await;
        agent
            .record(
                id,
                AppRecord::Ready {
                    display: Some(":10".into()),
                },
            )
            .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        assert_eq!(
            read_record(&mut control).await,
            AppRecord::Ready {
                display: Some(":10".into())
            }
        );
        agent.record(id, AppRecord::Pending).await;
        assert_eq!(read_record(&mut control).await, AppRecord::Pending);
        agent.say(AgentMsg::Exited { id, code: 3 }).await;
        assert_eq!(
            read_record(&mut control).await,
            AppRecord::Exited { code: 3 }
        );
        let mut rest = Vec::new();
        control.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
        assert!(gone(&path_of(&reply, "control")).await);
        assert!(gone(&path_of(&reply, "conns")).await);
    }

    /// An agent error on the app channel becomes a `failed` record.
    #[tokio::test]
    async fn an_agent_error_becomes_a_failed_record() {
        let (_dir, agent, id, reply) = x11_session().await;
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        agent
            .say(AgentMsg::Error {
                id: Some(id),
                msg: "Xauthority unwritable".into(),
            })
            .await;
        assert_eq!(
            read_record(&mut control).await,
            AppRecord::Failed {
                msg: "Xauthority unwritable".into()
            }
        );
        assert!(gone(&path_of(&reply, "conns")).await);
    }

    /// Every record left on a control socket that the daemon has closed.
    async fn records_to_the_end(control: &mut UnixStream) -> Vec<AppRecord> {
        let mut bytes = Vec::new();
        control.read_to_end(&mut bytes).await.unwrap();
        let mut dec = app::RecordDecoder::new();
        dec.push(&bytes);
        let mut out = Vec::new();
        while let Some(record) = dec.next_record().unwrap() {
            out.push(record);
        }
        out
    }

    /// The next control message the scripted agent saw must close `id`.
    async fn expect_close(agent: &mut Scripted, id: u32) {
        match agent.seen.recv().await.expect("the host hung up") {
            Seen::Ctrl(HostMsg::Close { id: closed }) => assert_eq!(closed, id),
            other => panic!("expected close, got {other:?}"),
        }
    }

    /// `exited` is the daemon's record (review appshare-media F12). An agent
    /// that writes one does not hand the CLI an exit code: the records before
    /// it arrive, the daemon fails the session in its own words and closes
    /// the channel on the agent, so the program does not run on unseen.
    #[tokio::test]
    async fn an_agent_written_exited_record_does_not_end_the_session() {
        let (_dir, mut agent, id, reply) = x11_session().await;
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let mut data = app::encode_record(&AppRecord::Log { text: "hi".into() });
        data.extend(app::encode_record(&AppRecord::Exited { code: 0 }));
        data.extend(app::encode_record(&AppRecord::Pending));
        agent.data(id, &data).await;
        // The program's real end, which a relay that took the agent's record
        // for its own would still be waiting to pass on.
        agent.say(AgentMsg::Exited { id, code: 7 }).await;
        assert_eq!(
            records_to_the_end(&mut control).await,
            [
                AppRecord::Log { text: "hi".into() },
                AppRecord::Failed {
                    msg: "the agent wrote an `exited` record, which only the lab daemon writes"
                        .into()
                },
            ]
        );
        expect_close(&mut agent, id).await;
    }

    /// The same for `failed`, written before the CLI connected: the text the
    /// CLI reports is the daemon's, not the guest's.
    #[tokio::test]
    async fn an_agent_written_failed_record_is_not_relayed() {
        let (_dir, mut agent, id, reply) = x11_session().await;
        agent
            .record(
                id,
                AppRecord::Failed {
                    msg: "the lab daemon says no".into(),
                },
            )
            .await;
        expect_close(&mut agent, id).await;
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        assert_eq!(
            records_to_the_end(&mut control).await,
            [AppRecord::Failed {
                msg: "the agent wrote a `failed` record, which only the lab daemon writes".into()
            }]
        );
    }

    /// A record of a kind the protocol does not have fails the session at the
    /// daemon, and nothing of it reaches the CLI.
    #[tokio::test]
    async fn an_unknown_agent_record_fails_the_session() {
        let (_dir, mut agent, id, reply) = x11_session().await;
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let json = br#"{"record":"shutdown"}"#;
        let mut data = (json.len() as u32).to_le_bytes().to_vec();
        data.extend_from_slice(json);
        agent.data(id, &data).await;
        let records = records_to_the_end(&mut control).await;
        let [AppRecord::Failed { msg }] = records.as_slice() else {
            panic!("expected one failed record, got {records:?}");
        };
        assert!(
            msg.starts_with("the agent's record stream is unusable: undecodable app record"),
            "{msg}"
        );
        expect_close(&mut agent, id).await;
    }

    /// The CLI hanging up on the control socket closes the app channel on
    /// the agent, which kills the program, and unlinks both sockets.
    #[tokio::test]
    async fn the_cli_hanging_up_closes_the_session() {
        let (_dir, mut agent, id, reply) = x11_session().await;
        let control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        drop(control);
        match agent.next_ctrl().await {
            HostMsg::Close { id: closed } => assert_eq!(closed, id),
            other => panic!("expected close, got {other:?}"),
        }
        assert!(gone(&path_of(&reply, "control")).await);
        assert!(gone(&path_of(&reply, "conns")).await);
    }

    #[tokio::test]
    async fn connections_wait_for_a_free_agent_channel() {
        let (_dir, mut agent, _app, reply) = x11_session().await;
        let _control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let path = path_of(&reply, "conns");
        let mut clients = Vec::new();
        let mut ids = Vec::new();
        for _ in 0..MAX_APP_CONNECTIONS {
            clients.push(UnixStream::connect(&path).await.unwrap());
            let HostMsg::OpenAppConn { id, .. } = agent.next_ctrl().await else {
                panic!("expected open_app_conn");
            };
            ids.push(id);
        }
        let _extra = UnixStream::connect(&path).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), agent.seen.recv())
                .await
                .is_err()
        );
        agent
            .say(AgentMsg::Error {
                id: Some(ids[0]),
                msg: "no parked connection".into(),
            })
            .await;
        assert!(matches!(
            agent.next_ctrl().await,
            HostMsg::OpenAppConn { .. }
        ));
    }

    #[tokio::test]
    async fn a_disconnected_proxy_releases_a_silent_channel() {
        let (_dir, mut agent, _app, reply) = x11_session().await;
        let _control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let client = UnixStream::connect(path_of(&reply, "conns")).await.unwrap();
        let HostMsg::OpenAppConn { id, .. } = agent.next_ctrl().await else {
            panic!("expected open_app_conn");
        };
        agent.say(AgentMsg::Opened { id }).await;
        drop(client);
        assert!(matches!(agent.next_ctrl().await, HostMsg::Eof { id: ch } if ch == id));
        assert!(matches!(agent.next_ctrl().await, HostMsg::Close { id: ch } if ch == id));
    }

    /// A connection to `conns` becomes an `open_app_conn` naming the session,
    /// bytes flow both ways, and each side's EOF half-closes the other: the
    /// guest's EOF shuts the client's write half while the client can still
    /// send, and the client's EOF reaches the agent as `eof`.
    #[tokio::test]
    async fn a_connection_is_spliced_with_half_close() {
        let (_dir, mut agent, app, reply) = x11_session().await;
        let _control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let mut client = UnixStream::connect(path_of(&reply, "conns")).await.unwrap();
        let HostMsg::OpenAppConn { id, app: of } = agent.next_ctrl().await else {
            panic!("expected open_app_conn");
        };
        assert_eq!(of, app);
        agent.say(AgentMsg::Opened { id }).await;

        agent.data(id, b"from-guest").await;
        agent.say(AgentMsg::Eof { id }).await;
        let mut got = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut got))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            got, b"from-guest",
            "the guest's EOF shuts the client's read side"
        );

        client.write_all(b"from-host").await.unwrap();
        match agent.next().await {
            Seen::Data(ch, bytes) => assert_eq!((ch, bytes.as_slice()), (id, &b"from-host"[..])),
            other => panic!("expected data, got {other:?}"),
        }
        client.shutdown().await.unwrap();
        match agent.next_ctrl().await {
            HostMsg::Eof { id: eof } => assert_eq!(eof, id),
            other => panic!("expected eof, got {other:?}"),
        }
        // Both halves done: the connection's channel closes, and the session
        // goes on.
        match agent.next_ctrl().await {
            HostMsg::Close { id: closed } => assert_eq!(closed, id),
            other => panic!("expected close, got {other:?}"),
        }
        assert!(path_of(&reply, "conns").exists());
    }

    /// The client's EOF first: the agent hears `eof` and can still answer.
    #[tokio::test]
    async fn the_clients_eof_leaves_the_guest_half_open() {
        let (_dir, mut agent, _app, reply) = x11_session().await;
        let _control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let mut client = UnixStream::connect(path_of(&reply, "conns")).await.unwrap();
        let HostMsg::OpenAppConn { id, .. } = agent.next_ctrl().await else {
            panic!("expected open_app_conn");
        };
        agent.say(AgentMsg::Opened { id }).await;
        client.shutdown().await.unwrap();
        match agent.next_ctrl().await {
            HostMsg::Eof { id: eof } => assert_eq!(eof, id),
            other => panic!("expected eof, got {other:?}"),
        }
        agent.data(id, b"late-reply").await;
        agent.say(AgentMsg::Eof { id }).await;
        let mut got = Vec::new();
        client.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"late-reply");
    }

    /// A connection the agent will not open closes that client only, and
    /// the CLI is told why, since that client sees only the close; the next
    /// connection is served.
    #[tokio::test]
    async fn a_refused_connection_closes_only_that_client() {
        let (_dir, mut agent, _app, reply) = x11_session().await;
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let mut refused = UnixStream::connect(path_of(&reply, "conns")).await.unwrap();
        let HostMsg::OpenAppConn { id, .. } = agent.next_ctrl().await else {
            panic!("expected open_app_conn");
        };
        agent
            .say(AgentMsg::Error {
                id: Some(id),
                msg: "no parked connection".into(),
            })
            .await;
        let mut got = Vec::new();
        refused.read_to_end(&mut got).await.unwrap();
        assert!(got.is_empty());
        assert_eq!(
            read_record(&mut control).await,
            AppRecord::Log {
                text: "a connection could not be opened: no parked connection".into()
            }
        );

        let _next = UnixStream::connect(path_of(&reply, "conns")).await.unwrap();
        assert!(matches!(
            agent.next_ctrl().await,
            HostMsg::OpenAppConn { .. }
        ));
    }

    /// The agent channel closing under a session while the machine runs (the
    /// agent reconnecting after an online restore, checklist F2): the CLI is
    /// told to wait and run the app again, and both sockets go.
    #[tokio::test]
    async fn the_agent_going_away_fails_the_session() {
        let (_dir, agent, _id, reply) = x11_session().await;
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let _ = agent.tx.lock().await.shutdown().await;
        assert_eq!(
            read_record(&mut control).await,
            AppRecord::Failed {
                msg: channel_closed("web", PowerState::Running)
            }
        );
        assert!(gone(&path_of(&reply, "control")).await);
        assert!(gone(&path_of(&reply, "conns")).await);
    }

    /// The words of a closed agent channel follow the machine's state when
    /// it closed: a running machine's agent is reconnecting, so they say to
    /// wait and try again; a stopped one says so instead.
    #[test]
    fn a_closed_channel_says_to_wait_only_while_the_machine_runs() {
        let running = channel_closed("win", PowerState::Running);
        assert!(running.contains("`win` kept running"), "{running}");
        assert!(running.contains("reconnecting"), "{running}");
        assert!(running.contains("run the app again"), "{running}");
        assert_eq!(
            channel_closed("win", PowerState::Stopping),
            "the agent channel closed: `win` is stopping"
        );
        assert_eq!(
            channel_closed("win", PowerState::Stopped),
            "the agent channel closed: `win` is stopped"
        );
    }

    /// A console session on a machine in `state`, cut by its agent channel
    /// closing: the record the CLI reads. The control socket goes too.
    async fn console_cut_while(state: PowerState) -> AppRecord {
        let (_dir, agent, reply) = open_console_with(
            |t| Target {
                state: state_of(state),
                ..t
            },
            request("console", &["notepad.exe"]),
            None,
            async |mut a| {
                a.answer_console(Some("WIN\\dev")).await;
                a.accept_app().await;
                a
            },
        )
        .await;
        let reply = reply.unwrap();
        let mut control = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let _ = agent.tx.lock().await.shutdown().await;
        let record = read_record(&mut control).await;
        assert!(gone(&path_of(&reply, "control")).await);
        record
    }

    /// A console session whose agent channel closes while the machine still
    /// runs — the first `app run` after an online restore (checklist F2) —
    /// ends with words that say the agent is reconnecting, read from the
    /// machine's state at that moment.
    #[tokio::test]
    async fn a_console_session_cut_by_a_reconnect_says_to_run_it_again() {
        assert_eq!(
            console_cut_while(PowerState::Running).await,
            AppRecord::Failed {
                msg: channel_closed("web", PowerState::Running)
            }
        );
    }

    /// The same close on a machine that is stopping names the state and
    /// does not say to wait.
    #[tokio::test]
    async fn a_session_cut_by_a_stop_names_the_state() {
        assert_eq!(
            console_cut_while(PowerState::Stopping).await,
            AppRecord::Failed {
                msg: "the agent channel closed: `web` is stopping".into()
            }
        );
    }

    /// Every refusal before the session opens, with its code and words.
    #[tokio::test]
    async fn refusals_name_their_reason() {
        use crate::proto::error::ErrorCode::{InvalidArgument, Unsupported};
        let refuse = |os, features: &'static [&'static str], req, logon| async move {
            let (dir, agent, _script) = scripted(features).await;
            let err = open(&target(dir.path(), os), &agent, req, || Ok(logon))
                .await
                .unwrap_err();
            (err.code, err.message)
        };
        let x11 = |cookie: Option<&str>, argv: &[&str]| {
            let mut req = request("x11", argv);
            req.cookie = cookie.map(String::from);
            req
        };
        let cases = [
            (
                refuse(GuestOs::Linux, ALL, request("vnc", &["x"]), None).await,
                (
                    InvalidArgument,
                    "unknown shared-app mode `vnc`: expected `waypipe`, `x11` or `console`",
                ),
            ),
            (
                refuse(GuestOs::Windows, ALL, request("waypipe", &["x"]), dev()).await,
                (
                    Unsupported,
                    "`waypipe` shares apps from Linux guests; `web` is a Windows guest",
                ),
            ),
            (
                refuse(
                    GuestOs::Linux,
                    &[features::APP_WAYPIPE],
                    x11(Some(&cookie()), &["x"]),
                    None,
                )
                .await,
                (
                    Unsupported,
                    "the agent on `web` predates shared apps over `x11`; run `vmlab machine \
                     repair-agent web`",
                ),
            ),
            (
                refuse(GuestOs::Linux, ALL, x11(None, &["x"]), None).await,
                (
                    InvalidArgument,
                    "`x11` needs the cookie the caller minted for this session",
                ),
            ),
            (
                refuse(GuestOs::Linux, ALL, x11(Some("ABC"), &["x"]), None).await,
                (
                    InvalidArgument,
                    "an `x11` cookie is 32 lowercase hex digits",
                ),
            ),
            (
                refuse(GuestOs::Linux, ALL, x11(Some(&cookie()), &[]), None).await,
                (InvalidArgument, "`x11` needs a program to run"),
            ),
            (
                refuse(GuestOs::Linux, ALL, request("waypipe", &[]), None).await,
                (InvalidArgument, "`waypipe` needs a program to run"),
            ),
            (
                refuse(GuestOs::Linux, ALL, request("rdp", &[]), dev()).await,
                (
                    InvalidArgument,
                    "unknown shared-app mode `rdp`: expected `waypipe`, `x11` or `console`",
                ),
            ),
        ];
        for ((code, message), (want_code, want)) in cases {
            assert_eq!((code, message.as_str()), (want_code, want));
        }
    }

    /// A login resolution that fails is the reply, unchanged.
    #[tokio::test]
    async fn a_failed_login_resolution_is_the_reply() {
        let (dir, agent, _script) = scripted(ALL).await;
        let err = open(
            &target(dir.path(), GuestOs::Linux),
            &agent,
            request("waypipe", &["foot"]),
            || Err(CommandError::failed("`ghost` is not a login declared")),
        )
        .await
        .unwrap_err();
        assert_eq!(err, CommandError::failed("`ghost` is not a login declared"));
    }

    /// A guest with no `waypipe` for the login is `unsupported`, naming the
    /// account — or the agent identity when there is no login — which is
    /// what the CLI falls back to X11 on.
    #[tokio::test]
    async fn a_guest_without_waypipe_is_unsupported() {
        for (logon, who) in [(dev(), "dev"), (None, "the agent identity")] {
            let expect = logon.as_ref().map(|l| l.user.clone());
            let (_dir, _agent, reply) = open_scripted(
                GuestOs::Linux,
                request("waypipe", &["foot"]),
                logon,
                |mut a| async move {
                    a.answer_probe(false, expect.as_deref()).await;
                    a
                },
            )
            .await;
            let err = reply.unwrap_err();
            assert_eq!(err.code, crate::proto::error::ErrorCode::Unsupported);
            assert_eq!(
                err.message,
                format!("`web` has no `waypipe` on PATH for `{who}`")
            );
        }
    }

    // ---- console mode (apps console B1, B2, B5) -----------------------------

    const CONSOLE: &[&str] = &[
        features::APP_CONSOLE,
        features::APP_CONSOLE_RESIZE,
        features::AUTOLOGON,
    ];

    impl Scripted {
        /// Answer the broker's question of who is at the console.
        async fn answer_console(&mut self, user: Option<&str>) {
            assert!(matches!(self.next_ctrl().await, HostMsg::ConsoleSession));
            self.say(AgentMsg::ConsoleSession {
                user: user.map(str::to_string),
            })
            .await;
        }

        /// The next `n` records the host wrote on channel `id`.
        async fn records_on(&mut self, id: u32, n: usize) -> Vec<AppRecord> {
            let mut dec = app::RecordDecoder::new();
            let mut out = Vec::new();
            loop {
                while let Some(r) = dec.next_record().unwrap() {
                    out.push(r);
                }
                if out.len() >= n {
                    return out;
                }
                match self.next().await {
                    Seen::Data(channel, bytes) if channel == id => dec.push(&bytes),
                    other => panic!("expected data on {id}, got {other:?}"),
                }
            }
        }
    }

    async fn open_console_with(
        target_of: impl FnOnce(Target) -> Target,
        req: AppRequest,
        logon: Option<Logon>,
        script: impl AsyncFnOnce(Scripted) -> Scripted,
    ) -> (tempfile::TempDir, Scripted, Result<Value, CommandError>) {
        let (dir, agent, script_end) = scripted(CONSOLE).await;
        let target = target_of(target(dir.path(), GuestOs::Windows));
        let (reply, script_end) =
            tokio::join!(open(&target, &agent, req, || Ok(logon)), script(script_end));
        (dir, script_end, reply)
    }

    /// A console open asks who is at the console, opens the session with no
    /// logon, and answers with the control socket and the display socket and
    /// no conns socket (B2). The agent's window records reach the client;
    /// the client's requests reach the agent, re-encoded; anything else from
    /// the client ends the session with the reason (B5).
    #[tokio::test]
    async fn a_console_open_relays_windows_out_and_requests_in() {
        let (dir, mut agent, reply) = open_console_with(
            |t| t,
            request("console", &["notepad.exe"]),
            None,
            async |mut a| {
                a.answer_console(Some("WIN\\dev")).await;
                let (_, mode, argv, logon) = a.accept_app().await;
                assert_eq!(mode, AppMode::Console);
                assert_eq!(argv, ["notepad.exe"]);
                assert!(logon.is_none(), "the console's user runs it");
                a
            },
        )
        .await;
        let reply = reply.unwrap();
        let id = reply["session"].as_u64().unwrap() as u32;
        assert!(reply.get("conns").is_none(), "{reply}");
        assert!(path_of(&reply, "display").ends_with("run/display.sock"));
        assert_eq!(reply["console_user"], "WIN\\dev");
        assert!(!dir.path().join(format!("run/app-{id}-conns.sock")).exists());

        let mut client = UnixStream::connect(path_of(&reply, "control"))
            .await
            .unwrap();
        let opened = AppRecord::WindowOpened {
            id: 5,
            pid: 9,
            title: "Notepad".into(),
            width: 640,
            height: 480,
            parent: None,
            resizable: true,
            popup: false,
            x: 80,
            y: 80,
            dpi: Some(96),
        };
        // One at a time: `read_record` keeps no bytes past its record.
        agent.record(id, AppRecord::Ready { display: None }).await;
        assert_eq!(
            read_record(&mut client).await,
            AppRecord::Ready { display: None }
        );
        agent.record(id, opened.clone()).await;
        assert_eq!(read_record(&mut client).await, opened);

        let resize = AppRecord::Resize {
            id: 5,
            width: 800,
            height: 600,
        };
        let mut bytes = app::encode_record(&AppRecord::Raise { id: 5 });
        bytes.extend(app::encode_record(&AppRecord::Focus { id: 5, seq: 1 }));
        bytes.extend(app::encode_record(&resize));
        client.write_all(&bytes[..5]).await.unwrap();
        client.write_all(&bytes[5..]).await.unwrap();
        assert_eq!(
            agent.records_on(id, 3).await,
            [
                AppRecord::Raise { id: 5 },
                AppRecord::Focus { id: 5, seq: 1 },
                resize,
            ]
        );
        let focused = AppRecord::Focused {
            id: 5,
            seq: 1,
            ok: true,
        };
        agent.record(id, focused.clone()).await;
        assert_eq!(read_record(&mut client).await, focused);

        // AC10: the drop folder and the answer go out, a drop goes in.
        let folder = AppRecord::DropFolder {
            path: r"C:\Users\dev\Downloads\vmlab-drops\1".into(),
        };
        agent.record(id, folder.clone()).await;
        assert_eq!(read_record(&mut client).await, folder);
        let drop = AppRecord::Drop {
            id: 5,
            x: 3,
            y: 4,
            paths: vec![r"C:\Users\dev\Downloads\vmlab-drops\1\a.txt".into()],
        };
        client.write_all(&app::encode_record(&drop)).await.unwrap();
        assert_eq!(agent.records_on(id, 1).await, [drop]);
        let dropped = AppRecord::Dropped {
            id: 5,
            ok: true,
            detail: "copy".into(),
        };
        agent.record(id, dropped.clone()).await;
        assert_eq!(read_record(&mut client).await, dropped);

        // A record only the agent writes, from the client.
        client
            .write_all(&app::encode_record(&AppRecord::WindowClosed { id: 5 }))
            .await
            .unwrap();
        assert!(matches!(
            read_record(&mut client).await,
            AppRecord::Failed { msg } if msg.contains("not `focus`, `raise`, `close`, `resize` or `drop`")
        ));
        assert!(matches!(agent.next_ctrl().await, HostMsg::Close { id: c } if c == id));
    }

    /// A `resize` to an agent that does not take it is dropped, and the
    /// requests around it pass (W9).
    #[test]
    fn a_resize_to_an_agent_without_it_is_dropped() {
        let resize = AppRecord::Resize {
            id: 5,
            width: 800,
            height: 600,
        };
        let mut bytes = app::encode_record(&resize);
        bytes.extend(app::encode_record(&AppRecord::Raise { id: 5 }));
        assert_eq!(
            ClientRequests::new(false).pass(&bytes).unwrap(),
            app::encode_record(&AppRecord::Raise { id: 5 })
        );
        assert_eq!(ClientRequests::new(true).pass(&bytes).unwrap(), bytes);
    }

    /// An agent that writes a request of the host desyncs the session.
    #[tokio::test]
    async fn an_agent_that_writes_a_request_is_refused() {
        let mut records = AgentRecords::default();
        let bytes = app::encode_record(&AppRecord::Close { id: 1 });
        let Relay::Rejected(out) = records.pass(&bytes) else {
            panic!("a request from the agent was relayed");
        };
        let mut dec = app::RecordDecoder::new();
        dec.push(&out);
        assert!(matches!(
            dec.next_record().unwrap(),
            Some(AppRecord::Failed { msg }) if msg.contains("only the host writes")
        ));
    }

    /// The console refusals, each by name and before anything is opened:
    /// QEMU, no window device, no program, nobody at the console (naming
    /// `autologon`), and a `--user` who is not the console's account (Q3).
    #[tokio::test]
    async fn console_opens_are_refused_by_name() {
        let refused = |reply: Result<Value, CommandError>| reply.unwrap_err().message;

        let (_d, _a, reply) = open_console_with(
            |t| Target {
                on_vmlab_hv: false,
                ..t
            },
            request("console", &["a.exe"]),
            None,
            async |a| a,
        )
        .await;
        assert!(refused(reply).contains("runs on QEMU"));

        let (_d, _a, reply) = open_console_with(
            |t| Target {
                window_device: false,
                ..t
            },
            request("console", &["a.exe"]),
            None,
            async |a| a,
        )
        .await;
        assert!(refused(reply).contains("window_device = true"));

        let (_d, _a, reply) =
            open_console_with(|t| t, request("console", &[]), None, async |a| a).await;
        assert!(refused(reply).contains("needs a program"));

        let (_d, _a, reply) = open_console_with(
            |t| t,
            request("console", &["a.exe"]),
            None,
            async |mut a| {
                a.answer_console(None).await;
                a
            },
        )
        .await;
        let msg = refused(reply);
        assert!(
            msg.contains("nobody is logged on") && msg.contains("autologon = true"),
            "{msg}"
        );

        let mut req = request("console", &["a.exe"]);
        req.user = Some("ops".into());
        let ops = Some(Logon {
            user: "ops".into(),
            secret: "pw".into(),
            elevated: false,
        });
        let (_d, _a, reply) = open_console_with(
            |t| t,
            req,
            ops,
            async |mut a| {
                a.answer_console(Some("WIN\\dev")).await;
                a
            },
        )
        .await;
        let msg = refused(reply);
        assert!(
            msg.contains("`WIN\\dev` is logged on") && msg.contains("--user ops"),
            "{msg}"
        );

        // `--user` naming the console's own account opens.
        let mut req = request("console", &["a.exe"]);
        req.user = Some("dev".into());
        let (_d, _a, reply) = open_console_with(
            |t| t,
            req,
            dev(),
            async |mut a| {
                a.answer_console(Some("WIN\\dev")).await;
                let (_, mode, _, logon) = a.accept_app().await;
                assert_eq!(mode, AppMode::Console);
                assert!(logon.is_none());
                a
            },
        )
        .await;
        assert!(reply.is_ok());

        // A Linux guest is refused by family.
        let (dir, agent, _s) = scripted(CONSOLE).await;
        let reply = open(
            &target(dir.path(), GuestOs::Linux),
            &agent,
            request("console", &["a.exe"]),
            || Ok(None),
        )
        .await;
        assert!(refused(reply).contains("shares apps from Windows guests"));
    }
}
