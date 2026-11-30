//! Shared apps (PRD §20): one guest program's windows on the host desktop,
//! carried in the guest family's own window protocol (ADR-0016).
//!
//! An [`HostMsg::OpenApp`](vmlab_agent_proto::HostMsg::OpenApp) channel
//! carries length-prefixed [`AppRecord`]s, and every transport connection of
//! the protocol is a channel of its own, opened by the host with
//! [`HostMsg::OpenAppConn`](vmlab_agent_proto::HostMsg::OpenAppConn).
//!
//! Waypipe and X11 clients connect *out* of the guest, which ADR-0013 gives
//! no channel open. So the agent listens on the guest's behalf, parks every
//! connection it accepts, and announces it with one
//! [`Pending`](AppRecord::Pending); the host's `OpenAppConn` adopts the
//! oldest one. A connection nobody adopts within the grace is closed. RDP
//! runs the other way: each `OpenAppConn` dials the guest's own RDP listener
//! on loopback, and nothing else.
//!
//! The listening half needs unix sockets and is Linux's; the platform makes
//! the session's private directory, because only it knows whose it is and
//! where a container's root filesystem starts. The rest — the session table,
//! the records, the connection pumps — is the same on both guest targets.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use vmlab_agent_proto::app::{self, AppMode, AppRecord};
use vmlab_agent_proto::{AgentMsg, FrameKind, Logon, RecvWindow};

use crate::mux::{Credit, Input, InputRx, Mux, Platform, pump_out};

/// Total time an RDP connection's dial may take. Under the host's wait for
/// `opened`, so a guest with no RDP listener comes back as an error naming
/// why rather than as the host giving up on the channel.
const DIAL_BUDGET: Duration = Duration::from_secs(10);

/// How long an RDP session waits for the guest's listener before `Ready`.
/// Turning Remote Desktop on starts TermService, whose listener takes about
/// 40 s to accept on a fresh Windows Server 2022, and a connection dialled
/// before then is refused.
const LISTENER_BUDGET: Duration = Duration::from_secs(120);

/// What the open asked to run, for the modes that run something.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct AppSpec {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<String>,
    pub split_logs: bool,
}

/// The knobs a test turns. Production runs on the contract's own values.
#[derive(Clone, Copy)]
struct Tuning {
    /// How long an accepted connection waits for the host to adopt it.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    grace: Duration,
    /// Where an RDP connection is dialled, on the guest's loopback.
    rdp_port: u16,
    /// How long an RDP session waits for that listener before `Ready`.
    listener_budget: Duration,
}

impl Default for Tuning {
    fn default() -> Tuning {
        Tuning {
            grace: Duration::from_secs(app::PENDING_GRACE_SECS),
            rdp_port: app::RDP_PORT,
            listener_budget: LISTENER_BUDGET,
        }
    }
}

/// Every live app session on one mux, by the channel id it was opened on.
///
/// The connection channels a session spawns are not in here: once adopted
/// they are ordinary channels in the mux, and outlive the session that
/// parked them until their own close or EOF.
#[derive(Default)]
pub struct Apps {
    sessions: Mutex<HashMap<u32, Arc<AppSession>>>,
    tuning: Mutex<Tuning>,
    /// The next ticket of a console start (see [`Apps::reserve`]).
    next_ticket: AtomicU64,
}

impl Apps {
    /// Replace the grace and the RDP port, so a test neither waits 30 s nor
    /// needs port 3389.
    #[cfg(test)]
    pub fn tune(&self, grace: Duration, rdp_port: u16) {
        let mut tuning = self.tuning.lock().unwrap();
        (tuning.grace, tuning.rdp_port) = (grace, rdp_port);
    }

    /// Replace how long an RDP session waits for its listener.
    #[cfg(test)]
    pub fn tune_listener(&self, budget: Duration) {
        self.tuning.lock().unwrap().listener_budget = budget;
    }

    fn tuning(&self) -> Tuning {
        *self.tuning.lock().unwrap()
    }

    fn get(&self, id: u32) -> Option<Arc<AppSession>> {
        self.sessions.lock().unwrap().get(&id).cloned()
    }

    /// Add a session, unless the id is already one.
    fn insert(&self, id: u32, session: AppSession) -> bool {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.contains_key(&id) {
            return false;
        }
        sessions.insert(id, Arc::new(session));
        true
    }

    /// End a session: take it out of the table and release what it holds.
    /// Idempotent, because both the program's exit and the host's close
    /// arrive here.
    fn end(&self, id: u32) {
        let session = self.sessions.lock().unwrap().remove(&id);
        if let Some(session) = session {
            session.close();
        }
    }

    /// Hold `id` for a console session whose start is still running, and
    /// return the ticket [`settle`](Self::settle) names it by. `None` when
    /// the id is already a session.
    fn reserve(&self, id: u32) -> Option<u64> {
        let ticket = self.next_ticket.fetch_add(1, Ordering::Relaxed);
        self.insert(id, AppSession::Starting(ticket))
            .then_some(ticket)
    }

    /// Put the started `session` in the place `ticket` holds. False, with
    /// nothing changed, when the place is gone: the host closed the channel,
    /// or a new host connection dropped every start, while it ran.
    fn settle(&self, id: u32, ticket: u64, session: AppSession) -> bool {
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.get(&id).map(|s| &**s) {
            Some(AppSession::Starting(held)) if *held == ticket => {
                sessions.insert(id, Arc::new(session));
                true
            }
            _ => false,
        }
    }

    /// Give up the place `ticket` holds, after a start that failed. True
    /// when it was still held, so the host still waits on the open.
    fn release(&self, id: u32, ticket: u64) -> bool {
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.get(&id).map(|s| &**s) {
            Some(AppSession::Starting(held)) if *held == ticket => {
                sessions.remove(&id);
                true
            }
            _ => false,
        }
    }
}

/// One app session, as `OpenAppConn` needs to find it.
enum AppSession {
    /// Connections are dialled on demand; there is nothing to hold.
    Rdp,
    /// Connections are accepted, parked and adopted.
    #[cfg(target_os = "linux")]
    Parking(Arc<parking::Endpoint>),
    /// A console session (apps console B1): no connections at all.
    Console(Arc<dyn ConsoleApp>),
    /// A console session whose start runs on its own thread (it can wait
    /// for the capture helper for many seconds after a guest restart), by
    /// the ticket of that start.
    Starting(u64),
}

impl AppSession {
    fn close(&self) {
        match self {
            AppSession::Rdp | AppSession::Starting(_) => {}
            AppSession::Console(console) => console.close(),
            #[cfg(target_os = "linux")]
            AppSession::Parking(endpoint) => endpoint.close(),
        }
    }
}

/// `HostMsg::OpenApp`.
pub fn open(
    mux: &Mux,
    platform: &dyn Platform,
    id: u32,
    mode: AppMode,
    spec: AppSpec,
    logon: Option<Logon>,
) {
    let mux = &mux.for_channel(id);
    match mode {
        AppMode::Rdp => open_rdp(mux, platform, id, logon),
        #[cfg(target_os = "linux")]
        AppMode::Waypipe => {
            parking::open(mux, platform, id, parking::Protocol::Waypipe, spec, logon)
        }
        #[cfg(target_os = "linux")]
        AppMode::X11 { cookie } => match app::valid_cookie(&cookie) {
            true => parking::open(
                mux,
                platform,
                id,
                parking::Protocol::X11 { cookie },
                spec,
                logon,
            ),
            false => mux.send_error(Some(id), "app: an X11 cookie is 32 lowercase hex digits"),
        },
        #[cfg(not(target_os = "linux"))]
        AppMode::Waypipe | AppMode::X11 { .. } => {
            let _ = spec;
            mux.send_error(
                Some(id),
                "shared apps over waypipe and X11 need a Linux guest",
            )
        }
        AppMode::Console => open_console(mux, platform, id, spec, logon),
    }
}

/// What a console app session reports while it runs (apps console B3, B4).
/// Only the Windows platform and the tests make one.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub enum ConsoleEvent {
    /// A record for the app channel: a `window_*` record, `focused` or `log`.
    Record(AppRecord),
    /// The session cannot go on (the capture helper ended or failed).
    Failed(String),
}

/// How a platform starts a console app session (apps console B1): `argv` in
/// the console session inside a job, its windows served by the capture
/// helper, whose records arrive on the sender. The error is what the open
/// fails with. A value, because the start runs off the thread that reads
/// the port and can take many seconds.
pub type ConsoleStart = Arc<
    dyn Fn(
            &[String],
            Option<&str>,
            std::sync::mpsc::Sender<ConsoleEvent>,
        ) -> Result<Arc<dyn ConsoleApp>, String>
        + Send
        + Sync,
>;

/// One console app session as the platform runs it: the program in the
/// console session inside a job, its windows served by the capture helper.
pub trait ConsoleApp: Send + Sync {
    /// Pass one host request (`focus`, `raise`, `close`) to the helper.
    fn request(&self, record: &AppRecord) -> Result<(), String>;
    /// Block until the job of the session has no process left, and return
    /// the exit code of the program the session started (B3). Returns at
    /// once after [`close`](Self::close).
    fn wait(&self) -> i32;
    /// End the job and stop serving its windows (B7). Idempotent.
    fn close(&self);
}

/// The console half (apps console B1 to B7): start the program through the
/// platform, relay the helper's records, pass the host's requests to it, and
/// report the program's exit once its job is empty. The program runs as the
/// user logged on at the console, so the open takes no logon: the host
/// refuses `--user` for another account before it asks (Q3).
///
/// The start runs on a thread of its own and `opened` (or the refusal)
/// follows it. Right after a guest restart it waits for the new desktop and
/// the capture helper for many seconds, and on the thread that reads the
/// port that wait silenced the agent: a second `app run` then found no
/// answer to its ping, replaced the connection, and so lost the first
/// open (checklist F1).
fn open_console(mux: &Mux, platform: &dyn Platform, id: u32, spec: AppSpec, logon: Option<Logon>) {
    if logon.is_some() {
        mux.send_error(
            Some(id),
            "app: a console session runs as the user logged on at the console; it takes no logon",
        );
        return;
    }
    if spec.argv.is_empty() {
        mux.send_error(Some(id), "app: a console session needs a program to run");
        return;
    }
    let start = match platform.app_console() {
        Ok(start) => start,
        Err(e) => {
            mux.send_error(Some(id), e);
            return;
        }
    };
    let Some(ticket) = mux.apps().reserve(id) else {
        mux.send_error(Some(id), "channel id already in use");
        return;
    };
    // Registered before the start, so the host's close and a new host
    // connection end it like any channel: either takes the place the start
    // holds, and the start then ends what it started and says nothing.
    let end_mux = mux.clone();
    let Some((input, credit)) =
        mux.register(id, None, Some(Box::new(move || end_mux.apps().end(id))))
    else {
        mux.apps().end(id);
        return;
    };
    let mux = mux.clone();
    thread::spawn(move || {
        let (events_tx, events) = std::sync::mpsc::channel();
        match start(&spec.argv, spec.cwd.as_deref(), events_tx) {
            Ok(console) => {
                if mux
                    .apps()
                    .settle(id, ticket, AppSession::Console(Arc::clone(&console)))
                {
                    serve_console(&mux, id, console, events, input, credit);
                } else {
                    // Nobody waits on it any more: end what was started.
                    console.close();
                }
            }
            Err(e) => {
                if mux.apps().release(id, ticket) {
                    mux.send_error(Some(id), e);
                    mux.remove_finished(id);
                }
            }
        }
    });
}

/// Serve a started console session on channel `id`, registered already.
fn serve_console(
    mux: &Mux,
    id: u32,
    console: Arc<dyn ConsoleApp>,
    events: std::sync::mpsc::Receiver<ConsoleEvent>,
    input: InputRx,
    credit: Arc<Credit>,
) {
    mux.send_ctrl(&AgentMsg::Opened { id });
    let records = Records::new(mux, id, credit);
    records.send(&AppRecord::Ready { display: None });

    // The host's requests: decoded, checked and handed to the helper.
    {
        let (mux, console) = (mux.clone(), Arc::clone(&console));
        thread::spawn(move || {
            let mut window = RecvWindow::default();
            let mut decoder = app::RecordDecoder::new();
            for chunk in input {
                let Input::Bytes(bytes) = chunk else { continue };
                if let Some(grant) = window.recv(bytes.len()) {
                    mux.send_ctrl(&AgentMsg::WindowAdjust { id, bytes: grant });
                }
                decoder.push(&bytes);
                loop {
                    let refusal = match decoder.next_record() {
                        Ok(None) => break,
                        Ok(Some(record)) if record.is_host_request() => {
                            match console.request(&record) {
                                Ok(()) => continue,
                                Err(e) => format!("app: {e}"),
                            }
                        }
                        Ok(Some(_)) => {
                            "app: the host sent a record that is not a request of B5".to_string()
                        }
                        Err(e) => format!("app: {e}"),
                    };
                    fail_console(&mux, id, refusal);
                    return;
                }
            }
        });
    }
    // The helper's records, relayed in order.
    {
        let (mux, records) = (mux.clone(), records.clone());
        thread::spawn(move || {
            for event in events {
                match event {
                    ConsoleEvent::Record(record) => {
                        if !records.send(&record) {
                            return;
                        }
                    }
                    ConsoleEvent::Failed(why) => {
                        fail_console(&mux, id, format!("app: {why}"));
                        return;
                    }
                }
            }
        });
    }
    // Reaper: an empty job is the session's end. A session the host closed,
    // or one that failed, is gone from the table already and says nothing.
    let mux = mux.clone();
    thread::spawn(move || {
        let code = console.wait();
        if mux.apps().get(id).is_some() {
            mux.apps().end(id);
            mux.send_ctrl(&AgentMsg::Exited { id, code });
            mux.remove_finished(id);
        }
    });
}

/// End a console session with an error, once.
fn fail_console(mux: &Mux, id: u32, why: String) {
    if mux.apps().get(id).is_some() {
        mux.apps().end(id);
        mux.send_error(Some(id), why);
        mux.remove_finished(id);
    }
}

/// The RDP half: make sure the guest can serve the account a RemoteApp
/// session, wait for its RDP listener, then hold the session open until the
/// host closes it. It starts no process — the RDP client names the program.
///
/// `Ready` waits for the listener to accept, because preparing the guest may
/// have just turned Remote Desktop on, and the host starts its RDP client on
/// `Ready`: a client that dials sooner is refused and gives up.
fn open_rdp(mux: &Mux, platform: &dyn Platform, id: u32, logon: Option<Logon>) {
    let Some(logon) = logon else {
        mux.send_error(Some(id), "RDP needs an account");
        return;
    };
    if let Err(e) = platform.app_rdp_prepare(&logon) {
        mux.send_error(Some(id), e);
        return;
    }
    if !mux.apps().insert(id, AppSession::Rdp) {
        mux.send_error(Some(id), "channel id already in use");
        return;
    }
    let end_mux = mux.clone();
    let Some((input, credit)) =
        mux.register(id, None, Some(Box::new(move || end_mux.apps().end(id))))
    else {
        mux.apps().end(id);
        return;
    };
    mux.send_ctrl(&AgentMsg::Opened { id });
    drain(mux, id, input);
    let records = Records::new(mux, id, credit);
    let Tuning {
        rdp_port,
        listener_budget,
        ..
    } = mux.apps().tuning();
    let mux = mux.clone();
    let alive = {
        let mux = mux.clone();
        move || mux.apps().get(id).is_some()
    };
    thread::spawn(
        move || match await_listener(&records, &alive, rdp_port, listener_budget) {
            Ok(()) => {
                records.send(&AppRecord::Ready { display: None });
            }
            Err(e) => {
                if alive() {
                    mux.send_error(Some(id), e);
                    mux.apps().end(id);
                    mux.remove_finished(id);
                }
            }
        },
    );
}

/// Wait until the guest's RDP listener accepts a connection, saying so on
/// the record stream the first time it does not. Gives up after `budget`,
/// or once the session has ended.
fn await_listener(
    records: &Records,
    alive: &dyn Fn() -> bool,
    port: u16,
    budget: Duration,
) -> Result<(), String> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let deadline = std::time::Instant::now() + budget;
    let mut said = false;
    loop {
        if TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok() {
            return Ok(());
        }
        if !alive() {
            return Err("app: the session ended".into());
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "app: Remote Desktop is not listening on {addr} after {budget:?}"
            ));
        }
        if !said {
            said = true;
            let text = format!("waiting for Remote Desktop to listen on {addr}");
            if !records.send(&AppRecord::Log { text }) {
                return Err("app: the session closed".into());
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// `HostMsg::OpenAppConn`: one transport connection of session `app`, as
/// channel `id`.
pub fn open_conn(mux: &Mux, id: u32, app: u32) {
    let mux = &mux.for_channel(id);
    let Some(session) = mux.apps().get(app) else {
        mux.send_error(Some(id), format!("app: no app session {app}"));
        return;
    };
    match &*session {
        AppSession::Rdp => dial_rdp(mux, id, mux.apps().tuning().rdp_port),
        AppSession::Console(_) | AppSession::Starting(_) => mux.send_error(
            Some(id),
            format!("app: app session {app} is a console session, which has no connections"),
        ),
        #[cfg(target_os = "linux")]
        AppSession::Parking(endpoint) => match endpoint.adopt(mux.apps().tuning().grace) {
            Some(stream) => match Conn::unix(stream) {
                Ok(conn) => serve(mux, id, conn),
                Err(e) => mux.send_error(Some(id), format!("app: cannot share the socket: {e}")),
            },
            None => mux.send_error(
                Some(id),
                format!("app: app session {app} has no parked connection"),
            ),
        },
    }
}

/// The app channel's record stream. Several threads write to it — the
/// listener announcing connections, a pump per output stream logging — and
/// a record must not interleave with another, so they take turns.
#[derive(Clone)]
struct Records {
    mux: Mux,
    id: u32,
    credit: Arc<Credit>,
    turn: Arc<Mutex<()>>,
}

impl Records {
    fn new(mux: &Mux, id: u32, credit: Arc<Credit>) -> Records {
        Records {
            mux: mux.clone(),
            id,
            credit,
            turn: Arc::new(Mutex::new(())),
        }
    }

    /// Send one record within the channel's credit. `false` once the
    /// channel has closed.
    fn send(&self, record: &AppRecord) -> bool {
        let bytes = app::encode_record(record);
        let _turn = self.turn.lock().unwrap();
        let mut off = 0;
        while off < bytes.len() {
            let take = self.credit.take(bytes.len() - off);
            if take == 0 {
                return false;
            }
            self.mux
                .send_data(FrameKind::Data, self.id, &bytes[off..off + take]);
            off += take;
        }
        true
    }
}

/// The host writes nothing an app channel acts on; consume it anyway, so a
/// host that does cannot stall on its window.
fn drain(mux: &Mux, id: u32, input: crate::mux::InputRx) {
    let mux = mux.clone();
    thread::spawn(move || {
        let mut window = RecvWindow::default();
        for chunk in input {
            if let Input::Bytes(b) = chunk
                && let Some(grant) = window.recv(b.len())
            {
                mux.send_ctrl(&AgentMsg::WindowAdjust { id, bytes: grant });
            }
        }
    });
}

// ---- connection channels ----------------------------------------------------

/// One transport connection, split so each direction can run on its own
/// thread and half-close on its own.
struct Conn {
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    /// Shut a direction of the socket down: the write half for a host EOF,
    /// both for a host close.
    shutdown: Arc<dyn Fn(Shutdown) + Send + Sync>,
}

impl Conn {
    fn tcp(stream: TcpStream) -> std::io::Result<Conn> {
        let (reader, writer) = (stream.try_clone()?, stream.try_clone()?);
        Ok(Conn {
            reader: Box::new(reader),
            writer: Box::new(writer),
            shutdown: Arc::new(move |how| {
                let _ = stream.shutdown(how);
            }),
        })
    }

    #[cfg(target_os = "linux")]
    fn unix(stream: std::os::unix::net::UnixStream) -> std::io::Result<Conn> {
        let (reader, writer) = (stream.try_clone()?, stream.try_clone()?);
        Ok(Conn {
            reader: Box::new(reader),
            writer: Box::new(writer),
            shutdown: Arc::new(move |how| {
                let _ = stream.shutdown(how);
            }),
        })
    }
}

/// The socket a connection channel is carrying, shared with its kill hook so
/// a host `close` interrupts a blocked dial or a blocked read. `closed` lives
/// under the same lock as the socket: a close racing the dial must find
/// either the socket to shut down or the flag that stops the dial publishing
/// one.
#[derive(Default)]
struct Shared {
    shutdown: Option<Arc<dyn Fn(Shutdown) + Send + Sync>>,
    closed: bool,
}

/// Register channel `id` with a kill hook that shuts down whatever socket
/// `shared` ends up holding.
fn register_conn(
    mux: &Mux,
    id: u32,
    shared: &Arc<Mutex<Shared>>,
) -> Option<(crate::mux::InputRx, Arc<Credit>)> {
    let kill_shared = shared.clone();
    mux.register(
        id,
        None,
        Some(Box::new(move || {
            let mut s = kill_shared.lock().unwrap();
            s.closed = true;
            if let Some(shutdown) = s.shutdown.take() {
                shutdown(Shutdown::Both);
            }
        })),
    )
}

/// Carry an adopted connection as channel `id`.
#[cfg(target_os = "linux")]
fn serve(mux: &Mux, id: u32, conn: Conn) {
    let shared = Arc::new(Mutex::new(Shared {
        shutdown: Some(conn.shutdown.clone()),
        closed: false,
    }));
    let Some((input, credit)) = register_conn(mux, id, &shared) else {
        (conn.shutdown)(Shutdown::Both);
        return;
    };
    mux.send_ctrl(&AgentMsg::Opened { id });
    let mux = mux.clone();
    thread::spawn(move || pump_conn(&mux, id, conn, input, credit, shared));
}

/// Dial the guest's own RDP listener as channel `id`. The channel is
/// registered before the dial, not after: a host that gives up while the
/// agent is still connecting sends `close`, and the kill hook has to be in
/// place to catch it. `opened` follows only once connected.
fn dial_rdp(mux: &Mux, id: u32, port: u16) {
    let shared = Arc::new(Mutex::new(Shared::default()));
    let Some((input, credit)) = register_conn(mux, id, &shared) else {
        return;
    };
    let mux = mux.clone();
    thread::spawn(move || {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let conn = match TcpStream::connect_timeout(&addr, DIAL_BUDGET).and_then(|stream| {
            // Interactive traffic: a forwarded keystroke must not wait for
            // Nagle to fill a segment.
            let _ = stream.set_nodelay(true);
            Conn::tcp(stream)
        }) {
            Ok(conn) => conn,
            Err(e) => {
                if !shared.lock().unwrap().closed {
                    mux.send_error(Some(id), format!("app: dial {addr}: {e}"));
                }
                mux.remove_finished(id);
                return;
            }
        };
        {
            let mut s = shared.lock().unwrap();
            if s.closed {
                (conn.shutdown)(Shutdown::Both);
                return; // the host gave up while we were dialling
            }
            s.shutdown = Some(conn.shutdown.clone());
        }
        mux.send_ctrl(&AgentMsg::Opened { id });
        pump_conn(&mux, id, conn, input, credit, shared);
    });
}

/// Both directions of a connection channel. Each half-closes on its own:
/// the socket reaching EOF sends `AgentMsg::Eof` and leaves the channel
/// open for host→guest bytes; a host `Eof` shuts the socket's write half
/// and leaves it open for guest→host bytes. The channel goes once both
/// halves are done, or as soon as the host closes it.
fn pump_conn(
    mux: &Mux,
    id: u32,
    conn: Conn,
    input: crate::mux::InputRx,
    credit: Arc<Credit>,
    shared: Arc<Mutex<Shared>>,
) {
    let Conn {
        reader,
        mut writer,
        shutdown,
    } = conn;
    let halves = Arc::new(AtomicU8::new(0));
    {
        let (mux, halves) = (mux.clone(), halves.clone());
        thread::spawn(move || {
            pump_out(&mux, id, FrameKind::Data, &credit, reader);
            if !shared.lock().unwrap().closed {
                mux.send_ctrl(&AgentMsg::Eof { id });
            }
            finish_half(&mux, id, &halves);
        });
    }
    let mut window = RecvWindow::default();
    for msg in input {
        match msg {
            Input::Bytes(bytes) => {
                if writer.write_all(&bytes).is_err() {
                    break; // the peer is gone; the read half reports it
                }
                if let Some(grant) = window.recv(bytes.len()) {
                    mux.send_ctrl(&AgentMsg::WindowAdjust { id, bytes: grant });
                }
            }
            Input::Eof => {
                shutdown(Shutdown::Write);
                break;
            }
        }
    }
    finish_half(mux, id, &halves);
}

/// Retire one direction; the second to arrive drops the channel.
fn finish_half(mux: &Mux, id: u32, halves: &AtomicU8) {
    if halves.fetch_add(1, Ordering::SeqCst) == 1 {
        mux.remove_finished(id);
    }
}

// ---- the parking modes: waypipe and X11 -------------------------------------

/// Where a waypipe or X11 session's guest end lives, as the platform made it.
#[cfg(target_os = "linux")]
pub struct AppHome {
    /// The session's private directory as the agent opens it. The platform
    /// has created it, mode 0700, owned by [`owner`](Self::owner).
    pub dir: std::path::PathBuf,
    /// The same directory as the program sees it — different inside a
    /// container, whose root filesystem the agent reaches from outside.
    pub seen: String,
    /// The X socket directory, `/tmp/.X11-unix`, as the agent opens it.
    pub x11_unix: std::path::PathBuf,
    /// Who owns the directory and everything the agent writes into it:
    /// `(uid, gid)`, or `None` where the program runs as the agent itself.
    pub owner: Option<(u32, u32)>,
    /// The guest's hostname, for the Xauthority file's local entry.
    pub hostname: String,
}

#[cfg(target_os = "linux")]
mod parking {
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, Read};
    use std::os::fd::AsFd;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    use vmlab_agent_proto::app::AppRecord;
    use vmlab_agent_proto::{AgentMsg, Logon};

    use super::{AppHome, AppSession, AppSpec, Records, drain};
    use crate::mux::{Mux, Platform};
    use crate::spawn::{Identity, ProcessSpec, Spawned};

    /// The longest log line sent as one record; a longer one is split.
    /// Far under the record bound.
    const LOG_LINE_MAX: u64 = 16 * 1024;

    /// The first X display a session may claim. Below it are the displays a
    /// guest's own X servers conventionally take.
    const FIRST_DISPLAY: u32 = 10;

    /// The last one tried before giving up.
    const LAST_DISPLAY: u32 = 1000;

    /// The most connections one session holds parked at a time. A program
    /// opens a handful; the abstract X socket has no file mode, so anyone in
    /// the guest can dial it, and the queue must not grow without bound.
    pub(crate) const MAX_PARKED: usize = 64;

    pub enum Protocol {
        Waypipe,
        X11 { cookie: String },
    }

    /// The guest end of a parking session: its listeners, the connections
    /// waiting for the host, and what to remove when it ends.
    pub struct Endpoint {
        listeners: Vec<UnixListener>,
        parked: Mutex<VecDeque<(Instant, UnixStream)>>,
        closed: AtomicBool,
        dir: PathBuf,
        /// Sockets outside the private directory: the X display's path.
        unlink: Vec<PathBuf>,
        /// The uid the program runs as, where it is not the agent's own.
        owner: Option<u32>,
    }

    /// Whether a peer running as `peer` may hand the session a connection:
    /// the program's own uid, the agent's, or root. The abstract X socket
    /// carries no file permissions, so this is the only thing between it
    /// and every other account in the guest.
    pub(crate) fn admits(peer: u32, owner: Option<u32>, agent: u32) -> bool {
        peer == 0 || peer == agent || Some(peer) == owner
    }

    impl Endpoint {
        /// Park `stream` if its peer may connect and the queue has room.
        /// `false` drops it, which closes it.
        fn park(&self, stream: UnixStream) -> bool {
            let peer = match nix::sys::socket::getsockopt(
                &stream,
                nix::sys::socket::sockopt::PeerCredentials,
            ) {
                Ok(cred) => cred.uid(),
                Err(_) => return false,
            };
            if !admits(peer, self.owner, nix::unistd::geteuid().as_raw()) {
                eprintln!("vmlab-agent: app: refused a connection from uid {peer}");
                return false;
            }
            self.queue(stream)
        }

        /// Append `stream` to the parked queue, unless it is full.
        fn queue(&self, stream: UnixStream) -> bool {
            let mut parked = self.parked.lock().unwrap();
            if parked.len() >= MAX_PARKED {
                return false;
            }
            parked.push_back((Instant::now(), stream));
            true
        }

        /// The oldest connection still within the grace.
        pub fn adopt(&self, grace: Duration) -> Option<UnixStream> {
            let mut parked = self.parked.lock().unwrap();
            while let Some((at, stream)) = parked.pop_front() {
                if at.elapsed() <= grace {
                    return Some(stream);
                }
            }
            None
        }

        /// Close every connection parked longer than the grace.
        fn expire(&self, grace: Duration) {
            self.parked
                .lock()
                .unwrap()
                .retain(|(at, _)| at.elapsed() <= grace);
        }

        /// Stop listening, drop what is parked, remove the directory and any
        /// socket outside it. Connections already adopted are channels of
        /// their own and are not touched.
        pub fn close(&self) {
            if self.closed.swap(true, Ordering::SeqCst) {
                return;
            }
            self.parked.lock().unwrap().clear();
            for path in &self.unlink {
                let _ = std::fs::remove_file(path);
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The environment variable that tags every process of one session.
    pub(crate) const SESSION_VAR: &str = "VMLAB_APP_SESSION";

    /// Makes each session's tag unique within this agent process; the agent's
    /// pid in front makes it unique across agents.
    static NEXT_TAG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// SIGKILL every process whose environment carries
    /// `VMLAB_APP_SESSION=<tag>`, repeating while a pass still finds one so a
    /// process forked mid-scan is caught too. Processes that dropped the
    /// variable, or whose environment this agent cannot read, are missed.
    pub(crate) fn kill_tagged(tag: &str) {
        let marker = format!("{SESSION_VAR}={tag}");
        let me = std::process::id();
        for _ in 0..5 {
            let mut found = false;
            let Ok(entries) = std::fs::read_dir("/proc") else {
                return;
            };
            for entry in entries.flatten() {
                let Some(pid) = entry
                    .file_name()
                    .to_str()
                    .and_then(|n| n.parse::<u32>().ok())
                else {
                    continue;
                };
                if pid == me {
                    continue;
                }
                // Pinned before its environment is read, so the process
                // killed is the one whose environment carried the tag, not
                // a later holder of its pid.
                let process = crate::unix::ProcessRef::open(pid);
                let Ok(environ) = std::fs::read(entry.path().join("environ")) else {
                    continue;
                };
                if environ
                    .split(|b| *b == 0)
                    .any(|var| var == marker.as_bytes())
                {
                    process.signal(nix::sys::signal::Signal::SIGKILL);
                    found = true;
                }
            }
            if !found {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The process tree a session's program runs in, named for its tag.
    pub(crate) fn app_tree(tag: &str) -> String {
        format!("app-{tag}")
    }

    pub fn open(
        mux: &Mux,
        platform: &dyn Platform,
        id: u32,
        protocol: Protocol,
        spec: AppSpec,
        logon: Option<Logon>,
    ) {
        let Some(exe) = spec.argv.first().cloned() else {
            mux.send_error(Some(id), "app: empty argv");
            return;
        };
        let identity: Identity = logon.into();
        // Named for this agent process as well as the channel: a directory a
        // killed agent left behind is replaced, never shared.
        let name = format!("{}-{id}", std::process::id());
        let home = match platform.app_home(&identity, &name) {
            Ok(home) => home,
            Err(e) => {
                mux.send_error(Some(id), format!("app: {e}"));
                return;
            }
        };
        let endpoint = match listen(&home, &protocol) {
            Ok(endpoint) => endpoint,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&home.dir);
                mux.send_error(Some(id), format!("app: {e}"));
                return;
            }
        };
        // Every process the program starts inherits the tag, so closing the
        // session can find them all, not only the one it started.
        let tag = format!("{name}-{}", NEXT_TAG.fetch_add(1, Ordering::Relaxed));
        let mut env = spec.env;
        env.push((SESSION_VAR.into(), tag.clone()));
        // The program runs under a shepherd, so whatever it starts stays
        // reachable after it detaches or drops the tag.
        let tree = app_tree(&tag);
        let split_logs = spec.split_logs && matches!(&protocol, Protocol::Waypipe);
        let (argv, env, display) = match &protocol {
            Protocol::Waypipe => (waypipe_argv(&home.seen, spec.argv, split_logs), env, None),
            Protocol::X11 { .. } => {
                let display = endpoint.display.expect("an X11 endpoint has a display");
                let mut env = env;
                env.push(("DISPLAY".into(), format!(":{display}")));
                env.push(("XAUTHORITY".into(), format!("{}/Xauthority", home.seen)));
                (spec.argv, env, Some(format!(":{display}")))
            }
        };
        let endpoint = Arc::new(endpoint.endpoint);
        let Spawned {
            input,
            output,
            errors,
            resize: _,
            kill,
            wait,
        } = match platform.spawner().exec(
            &identity,
            ProcessSpec {
                argv,
                env,
                cwd: spec.cwd,
                tree: Some(tree.clone()),
            },
        ) {
            Ok(p) => p,
            Err(e) => {
                endpoint.close();
                mux.send_error(Some(id), format!("app {exe}: {e}"));
                return;
            }
        };
        // The program reads nothing from the agent.
        drop(input);

        if !mux.apps().insert(id, AppSession::Parking(endpoint.clone())) {
            kill();
            wait();
            endpoint.close();
            mux.send_error(Some(id), "channel id already in use");
            return;
        }
        // The kill hook fires on host `close`; skip the kill once the program
        // has been reaped (its pid may be recycled).
        let done = Arc::new(AtomicBool::new(false));
        let kill: Arc<dyn Fn() + Send + Sync> = Arc::from(kill);
        let (kill_done, session_kill, end_mux) = (done.clone(), kill.clone(), mux.clone());
        let Some((host_input, credit)) = mux.register(
            id,
            None,
            Some(Box::new(move || {
                // The program's children outlive a kill of the program, and
                // hold its output open, which would keep the session from
                // ever ending. The tree goes first: once the shepherd is
                // gone its orphans are init's, and only the tag finds them.
                crate::unix::shepherd::kill_tree(&tree);
                if !kill_done.load(Ordering::SeqCst) {
                    session_kill();
                }
                kill_tagged(&tag);
                end_mux.apps().end(id);
            })),
        ) else {
            kill();
            wait();
            mux.apps().end(id);
            return;
        };
        mux.send_ctrl(&AgentMsg::Opened { id });
        let records = Records::new(mux, id, credit);
        // `ready` goes before the listener is read, so it precedes every
        // `pending`: connections the program made already wait in the
        // backlog.
        records.send(&AppRecord::Ready { display });
        drain(mux, id, host_input);

        {
            let (endpoint, records) = (endpoint.clone(), records.clone());
            let grace = mux.apps().tuning().grace;
            thread::spawn(move || accept_loop(&endpoint, &records, grace));
        }
        let pumps: Vec<_> = std::iter::once((output, false))
            .chain(errors.map(|src| (src, split_logs)))
            .map(|(src, diagnostic)| {
                let records = records.clone();
                thread::spawn(move || pump_log(&records, src, diagnostic))
            })
            .collect();

        // Reaper: the program's exit is the session's end. Tear the endpoint
        // down first, so a host told `exited` finds nothing left behind.
        let mux = mux.clone();
        thread::spawn(move || {
            let code = wait();
            done.store(true, Ordering::SeqCst);
            mux.apps().end(id);
            for pump in pumps {
                let _ = pump.join();
            }
            mux.send_ctrl(&AgentMsg::Exited { id, code });
            mux.remove_finished(id);
        });
    }

    /// The bound endpoint, and the display it claimed (X11 only).
    pub(crate) struct Bound {
        endpoint: Endpoint,
        display: Option<u32>,
    }

    /// Bind the protocol's listeners and write what the program will read.
    pub(crate) fn listen(home: &AppHome, protocol: &Protocol) -> std::io::Result<Bound> {
        let (listeners, unlink, display) = match protocol {
            Protocol::Waypipe => {
                let path = home.dir.join("wp.sock");
                let listener = bind_private(&path)?;
                give(&path, home.owner)?;
                (vec![listener], vec![], None)
            }
            Protocol::X11 { cookie } => {
                let (n, listeners, path) = claim_display(&home.x11_unix, home.owner)?;
                let claimed = (|| {
                    give(&path, home.owner)?;
                    write_private(
                        &home.dir.join("Xauthority"),
                        &xauthority(&home.hostname, n, &cookie_bytes(cookie)),
                        home.owner,
                    )
                })();
                if let Err(e) = claimed {
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                (listeners, vec![path], Some(n))
            }
        };
        for listener in &listeners {
            listener.set_nonblocking(true)?;
        }
        Ok(Bound {
            endpoint: Endpoint {
                listeners,
                parked: Mutex::new(VecDeque::new()),
                closed: AtomicBool::new(false),
                dir: home.dir.clone(),
                unlink,
                owner: home.owner.map(|(uid, _)| uid),
            },
            display,
        })
    }

    /// Bind a path socket that is mode 0600 from the moment it exists.
    ///
    /// The mode is set on the unbound socket, which Linux carries onto the
    /// file `bind` creates, so no `chmod` of the name follows the bind. The
    /// session's account owns the private directory (and may own the X
    /// socket directory) and can put a link at the name at any moment after
    /// the bind (review guest-agents-2 G1).
    fn bind_private(path: &Path) -> std::io::Result<UnixListener> {
        use nix::sys::socket::{
            AddressFamily, Backlog, SockFlag, SockType, UnixAddr, bind, listen, socket,
        };
        use std::os::fd::AsRawFd;
        let sock = socket(
            AddressFamily::Unix,
            SockType::Stream,
            SockFlag::SOCK_CLOEXEC,
            None,
        )?;
        nix::sys::stat::fchmod(
            sock.as_fd(),
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )?;
        bind(sock.as_raw_fd(), &UnixAddr::new(path)?)?;
        listen(&sock, Backlog::MAXCONN)?;
        Ok(UnixListener::from(sock))
    }

    /// Hand the socket the agent just bound at `path` to the session's
    /// identity.
    ///
    /// The name is opened once, without following a link, and both the
    /// check and the chown are of what was opened: a socket, the agent's
    /// own, with no second name. A symlink or a file hard-linked to the name
    /// since the bind is refused, so the agent never chowns a file it did
    /// not make (review guest-agents-2 G1).
    pub(crate) fn give(path: &Path, owner: Option<(u32, u32)>) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
        let Some((uid, gid)) = owner else {
            return Ok(());
        };
        let pinned = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let meta = pinned.metadata()?;
        let agent = nix::unistd::geteuid().as_raw();
        if !meta.file_type().is_socket() || meta.uid() != agent || meta.nlink() != 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "{} is not the socket the agent bound: it was replaced",
                    path.display()
                ),
            ));
        }
        // SAFETY: `pinned` is an open descriptor for the length of the call,
        // and the path is a NUL-terminated empty string, which with
        // AT_EMPTY_PATH names the descriptor's own file.
        let rc = unsafe {
            libc::fchownat(
                pinned.as_raw_fd(),
                c"".as_ptr(),
                uid,
                gid,
                libc::AT_EMPTY_PATH,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Write a new file at `path`, mode 0600 and the session's own.
    ///
    /// The name must not exist: `O_EXCL` refuses a symlink the session's
    /// account planted there instead of writing through it, and the chown
    /// is of the descriptor, never of the name (review guest-agents-2 G1).
    fn write_private(path: &Path, bytes: &[u8], owner: Option<(u32, u32)>) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        file.write_all(bytes)?;
        if let Some((uid, gid)) = owner {
            std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;
        }
        Ok(())
    }

    /// Claim the first display from [`FIRST_DISPLAY`] up whose abstract
    /// *and* path sockets are both free. Both, because a libxcb release
    /// tries the abstract name first and a future one only the path; a
    /// display holding one of the two would let whoever owns the other
    /// capture the program.
    fn claim_display(
        x11_unix: &Path,
        owner: Option<(u32, u32)>,
    ) -> std::io::Result<(u32, Vec<UnixListener>, PathBuf)> {
        x11_dir(x11_unix, owner)?;
        for n in FIRST_DISPLAY..=LAST_DISPLAY {
            let name = format!("/tmp/.X11-unix/X{n}");
            let Ok(abstract_) = SocketAddr::from_abstract_name(name.as_bytes())
                .and_then(|a| UnixListener::bind_addr(&a))
            else {
                continue;
            };
            let path = x11_unix.join(format!("X{n}"));
            if let Ok(listener) = bind_private(&path) {
                return Ok((n, vec![abstract_, listener], path));
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            format!("no free X display between :{FIRST_DISPLAY} and :{LAST_DISPLAY}"),
        ))
    }

    /// Make `x11_unix` the X socket directory, or check the one already there
    /// (code review F54): a real directory — a symlink at the name is
    /// refused, never followed — owned by root, the agent or the session's
    /// own account. Anyone may create `/tmp/.X11-unix` before the agent
    /// does, and a directory they own is one where they can swap the
    /// session's socket out from under it.
    pub(crate) fn x11_dir(x11_unix: &Path, owner: Option<(u32, u32)>) -> std::io::Result<()> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let created = match std::fs::symlink_metadata(x11_unix) {
            Ok(_) => false,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = x11_unix.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                match std::fs::create_dir(x11_unix) {
                    Ok(()) => true,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        };
        // O_NOFOLLOW: a symlink at the name fails here rather than being
        // followed, and every check below is of what was opened.
        let dir = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(x11_unix)
            .map_err(|e| {
                std::io::Error::new(
                    e.kind(),
                    format!(
                        "{}: not a directory the agent trusts: {e}",
                        x11_unix.display()
                    ),
                )
            })?;
        let meta = dir.metadata()?;
        let agent = nix::unistd::geteuid().as_raw();
        if !x11_dir_owner_trusted(meta.uid(), agent, owner) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "{} is owned by uid {}, not root or the session's account",
                    x11_unix.display(),
                    meta.uid()
                ),
            ));
        }
        if created {
            dir.set_permissions(std::fs::Permissions::from_mode(0o1777))?;
        }
        Ok(())
    }

    /// Whether an X socket directory owned by `uid` is one the agent may put
    /// a session's socket in: root's, the agent's own, or the session's.
    pub(crate) fn x11_dir_owner_trusted(uid: u32, agent: u32, owner: Option<(u32, u32)>) -> bool {
        uid == 0 || uid == agent || owner.is_some_and(|(o, _)| o == uid)
    }

    /// `waypipe server` on the session's socket, with the program after it.
    ///
    /// A `sh` in front fills in `XDG_RUNTIME_DIR` only where the identity's
    /// own environment has none — the login decides that, and the agent
    /// cannot see what `su -l` gives it. The absolute `--display` means
    /// waypipe itself needs none.
    pub(crate) fn waypipe_argv(seen: &str, argv: Vec<String>, split_logs: bool) -> Vec<String> {
        let mut out: Vec<String> = [
            "/bin/sh",
            "-c",
            r#"XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-$1}"; export XDG_RUNTIME_DIR; shift; exec "$@""#,
            "sh",
            seen,
            "waypipe",
            "--compress",
            "lz4",
            "--socket",
            &format!("{seen}/wp.sock"),
            "--display",
            &format!("{seen}/wayland-vmlab"),
            "server",
            "--",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if split_logs {
            // Keep program output on stdout, leaving waypipe's stderr on
            // its own pipe. Positional arguments preserve the original argv.
            out.extend(["/bin/sh", "-c", "exec \"$@\" 2>&1", "sh"].map(String::from));
        }
        out.extend(argv);
        out
    }

    /// Accept and park until the session ends, announcing each connection
    /// and closing whatever outstays the grace.
    fn accept_loop(endpoint: &Endpoint, records: &Records, grace: Duration) {
        let tick = (grace / 4).clamp(Duration::from_millis(10), Duration::from_millis(250));
        let tick = PollTimeout::try_from(tick).unwrap_or(PollTimeout::MAX);
        while !endpoint.closed.load(Ordering::SeqCst) {
            let mut fds: Vec<PollFd> = endpoint
                .listeners
                .iter()
                .map(|l| PollFd::new(l.as_fd(), PollFlags::POLLIN))
                .collect();
            if poll(&mut fds, tick).is_err() {
                thread::sleep(Duration::from_millis(10));
            }
            for listener in &endpoint.listeners {
                while let Ok((stream, _)) = listener.accept() {
                    if stream.set_nonblocking(false).is_err() || !endpoint.park(stream) {
                        continue;
                    }
                    records.send(&AppRecord::Pending);
                }
            }
            endpoint.expire(grace);
        }
    }

    /// The program's output, a record per line. Once the channel has gone
    /// the lines are still read, so a chatty program never blocks on a full
    /// pipe.
    fn pump_log(records: &Records, src: Box<dyn Read + Send>, diagnostic: bool) {
        let mut src = BufReader::new(src);
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut src).take(LOG_LINE_MAX).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if line.ends_with(b"\n") {
                line.pop();
                if line.ends_with(b"\r") {
                    line.pop();
                }
            }
            let text = String::from_utf8_lossy(&line).into_owned();
            records.send(&if diagnostic {
                AppRecord::Diagnostic { text }
            } else {
                AppRecord::Log { text }
            });
        }
    }

    /// A cookie's 32 hex digits as its 16 bytes. The caller has checked
    /// them with `valid_cookie`.
    fn cookie_bytes(cookie: &str) -> Vec<u8> {
        (0..cookie.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&cookie[i..i + 2], 16).unwrap_or(0))
            .collect()
    }

    /// An Xauthority file holding `cookie` as `MIT-MAGIC-COOKIE-1` for
    /// display `n`, twice: once for the local host by name, and once for
    /// any address, so a client that names the host differently still
    /// finds it. libXau's format: big-endian `u16` family, then four
    /// `u16`-length-prefixed fields — address, display number, auth name,
    /// auth data.
    pub(crate) fn xauthority(hostname: &str, n: u32, cookie: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (family, address) in [(FAMILY_LOCAL, hostname.as_bytes()), (FAMILY_WILD, &[][..])] {
            out.extend_from_slice(&family.to_be_bytes());
            for field in [
                address,
                n.to_string().as_bytes(),
                b"MIT-MAGIC-COOKIE-1",
                cookie,
            ] {
                out.extend_from_slice(&(field.len() as u16).to_be_bytes());
                out.extend_from_slice(field);
            }
        }
        out
    }

    pub(crate) const FAMILY_LOCAL: u16 = 256;
    pub(crate) const FAMILY_WILD: u16 = 65535;

    #[cfg(test)]
    mod tests {
        use super::*;

        fn endpoint(owner: Option<u32>) -> Endpoint {
            Endpoint {
                listeners: vec![],
                parked: Mutex::new(VecDeque::new()),
                closed: AtomicBool::new(false),
                dir: PathBuf::from("/nonexistent"),
                unlink: vec![],
                owner,
            }
        }

        /// Only the program's own account, the agent's and root may hand a
        /// session a connection; anyone else in the guest is refused.
        #[test]
        fn only_the_programs_owner_the_agent_or_root_may_connect() {
            assert!(admits(1000, Some(1000), 0));
            assert!(admits(0, Some(1000), 0));
            assert!(admits(500, None, 500));
            assert!(!admits(1001, Some(1000), 0));
            assert!(!admits(1001, None, 500));
        }

        /// The peer of a connection this process made is this process:
        /// admitted, and parked.
        #[test]
        fn a_connection_from_this_account_is_parked() {
            let endpoint = endpoint(None);
            let (ours, _theirs) = UnixStream::pair().unwrap();
            assert!(endpoint.park(ours));
            assert_eq!(endpoint.parked.lock().unwrap().len(), 1);
        }

        /// A session holds at most [`MAX_PARKED`] connections waiting for the
        /// host; past that they are dropped, not queued.
        #[test]
        fn the_parked_queue_is_capped() {
            let endpoint = endpoint(None);
            let mut peers = Vec::new();
            for _ in 0..MAX_PARKED {
                let (ours, theirs) = UnixStream::pair().unwrap();
                peers.push(theirs);
                assert!(endpoint.queue(ours));
            }
            let (ours, _theirs) = UnixStream::pair().unwrap();
            assert!(!endpoint.queue(ours), "the queue must stop at its cap");
            assert_eq!(endpoint.parked.lock().unwrap().len(), MAX_PARKED);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) use parking::{
    FAMILY_LOCAL, FAMILY_WILD, Protocol, give, listen, waypipe_argv, x11_dir,
    x11_dir_owner_trusted, xauthority,
};
