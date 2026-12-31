//! Host-side client for the in-guest `vmlab-agent` (guest/agent-proto): the
//! `vmlab.agent.0` virtio-serial port carrying framed, multiplexed channels
//! — terminals, streaming exec, file transfer, tails, metrics, clipboard.
//! QEMU owns the socket (`server=on,wait=off`); the daemon connects as the
//! single client and re-exposes each terminal
//! session as a per-session unix socket that is a dumb raw byte pipe (what
//! `vmlab shell` and the web terminal attach to).
//!
//! Handshake: the host sends `Hello{token}` and waits for the agent's hello
//! echoing the token. The token is the resync barrier after an online
//! snapshot restore — everything before the echo is stale replay, and the
//! frame magic lets the decoder skip mid-frame garbage (see
//! `guest/agent-proto`). No echo within the timeout means the guest has no
//! agent (template predates it) — callers turn that into an actionable
//! error.
//! On ISA serial only, the guest announces itself first so the host cannot
//! leave a hello in COM1 for Windows serial mouse detection to consume;
//! agents older than the announcement get a fallback hello, only where an
//! agent is expected and a limited number of times after a boot
//! ([`Greeting`], `FallbackHello` in `machine.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(test)]
use tokio::net::UnixListener;
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::{Mutex, Notify, watch};

use vmlab_agent_proto::fileops::{self, Request, Response};
// The file vocabulary itself, re-exported so callers of this client never
// have to reach past it to name an operation (§19.5).
pub use vmlab_agent_proto::app::AppMode;
pub use vmlab_agent_proto::fileops::{Attrs, DirEntry, ErrorCode, LinkKind, Op, OpenFlags, Reply};
pub use vmlab_agent_proto::watch::{EntryKind, StatRecord};
use vmlab_agent_proto::watch::{RecordDecoder, WatchRecord, encode_record};
use vmlab_agent_proto::{
    AgentMsg, DiskUsage, FrameDecoder, FrameKind, HostMsg, INITIAL_WINDOW, MAX_PAYLOAD,
    PROTO_VERSION, RecvWindow, encode_ctrl, encode_frame, features,
};
pub use vmlab_agent_proto::{Logon, NetInterface, OsInfo, ShutdownMode};

use crate::sync::LockRecover;

#[cfg(test)]
#[path = "agent_conformance.rs"]
pub(super) mod conformance;

/// What the agent said about itself in the handshake.
#[derive(Debug, Clone)]
pub struct AgentInfo {
    pub agent_version: String,
    pub os: String,
    pub features: Vec<String>,
    /// The agent process that answered, which its pongs repeat; `None` from
    /// an agent too old to name one, and from the legacy tier.
    pub instance: Option<String>,
}

/// What a ping found ([`AgentHandle::ping_outcome`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pong {
    /// The agent this handle handshook answered.
    Same,
    /// Another agent instance answered: the agent restarted, and the handle's
    /// handshake is stale.
    Other,
    /// No answer in time, or the connection is gone.
    Silent,
}

/// One metrics sample.
#[derive(Debug, Clone)]
pub struct MetricsSnapshot {
    pub cpu_pct: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disks: Vec<DiskUsage>,
}

/// Everything a session consumer can observe.
#[derive(Debug)]
pub enum SessionEvent {
    Data(Vec<u8>),
    /// Exec stderr.
    Stderr(Vec<u8>),
    /// No more guest→host bytes, and the channel is still open: an exec's
    /// output pipes drained.
    /// Host→guest bytes may still flow after it.
    Eof,
    /// Terminal shell / exec process ended.
    Exited(i32),
    /// The agent failed this channel.
    Error(String),
}

/// Guest-granted credit for host→guest payload on one channel.
struct SendCredit {
    avail: std::sync::Mutex<u64>,
    closed: AtomicBool,
    notify: Notify,
}

impl SendCredit {
    fn new() -> Self {
        Self {
            avail: std::sync::Mutex::new(INITIAL_WINDOW),
            closed: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    /// Take up to `want` bytes of credit, waiting for a grant if empty.
    /// Returns 0 once the channel is closed.
    async fn take(&self, want: usize) -> usize {
        loop {
            let notified = self.notify.notified();
            {
                let mut g = self.avail.lock_recover();
                if self.closed.load(Ordering::SeqCst) {
                    return 0;
                }
                if *g > 0 {
                    let n = (*g).min(want as u64).min(MAX_PAYLOAD as u64) as usize;
                    *g -= n as u64;
                    return n;
                }
            }
            notified.await;
        }
    }

    fn grant(&self, bytes: u64) {
        let mut g = self.avail.lock_recover();
        *g = g.saturating_add(bytes);
        self.notify.notify_waiters();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
}

/// Host-granted credit for guest→host payload on one channel: what the
/// guest may still send. The reader takes from it as frames arrive and the
/// consumer adds each `window_adjust` it sends, so the bytes queued for one
/// channel never pass [`INITIAL_WINDOW`].
struct RecvCredit {
    avail: std::sync::Mutex<u64>,
    /// Why the reader ended the channel (the guest sent past its window, or
    /// the queue overflowed), for the consumer to read once the queue is
    /// drained (the queue can be full when the reader finds out).
    overrun: std::sync::Mutex<Option<String>>,
}

impl RecvCredit {
    fn new() -> Self {
        Self {
            avail: std::sync::Mutex::new(INITIAL_WINDOW),
            overrun: std::sync::Mutex::new(None),
        }
    }

    /// Account for `bytes` of arrived payload. `false` when the guest sent
    /// more than it was granted.
    fn take(&self, bytes: usize) -> bool {
        let mut g = self.avail.lock_recover();
        match g.checked_sub(bytes as u64) {
            Some(left) => {
                *g = left;
                true
            }
            None => false,
        }
    }

    fn grant(&self, bytes: u64) {
        let mut g = self.avail.lock_recover();
        *g = g.saturating_add(bytes);
    }
}

struct SessionEntry {
    queue: Arc<SessionQueue>,
    credit: Arc<SendCredit>,
    recv_credit: Arc<RecvCredit>,
}

impl Drop for SessionEntry {
    /// The entry is the reader's end of the queue: once it is gone the
    /// consumer reads what is queued and then end-of-stream.
    fn drop(&mut self) {
        self.queue.close();
    }
}

/// Per-session event queue depth. The reader enforces the receive window
/// ([`RecvCredit`]), which caps the queued bytes, but a window's worth of
/// tiny frames can outnumber a byte-sized bound. This caps the count, to
/// within one event per stream; see [`SessionQueue::push`] for what happens
/// at it.
const SESSION_QUEUE: usize = 2048;

/// How long the reader's `close` for one session may wait for the writer.
/// The reader itself never waits (see [`close_session`]).
const STALL_TIMEOUT: Duration = Duration::from_secs(10);

/// The events of one session between the connection's one reader task and
/// the session's consumer. The reader's side never waits: one consumer that
/// stopped reading must not keep the reader from the frames of every other
/// channel, nor from a `pong`, an `opened` or a `window_adjust`.
struct SessionQueue {
    state: std::sync::Mutex<SessionQueueState>,
    notify: Notify,
}

#[derive(Default)]
struct SessionQueueState {
    events: std::collections::VecDeque<SessionEvent>,
    closed: bool,
}

impl SessionQueue {
    fn new() -> Self {
        Self {
            state: Default::default(),
            notify: Notify::new(),
        }
    }

    /// Queue one event without waiting. Below [`SESSION_QUEUE`] events each
    /// frame is its own event. At the depth, payload joins the newest queued
    /// event of its own stream, which need not be the last event: a guest
    /// that writes stdout and stderr in turn stays inside its window and
    /// must keep its channel. The bytes of each stream stay in order. What
    /// is given up, that far behind, is the order between the two streams,
    /// which the guest's two pipes never promised. A stream with no event in
    /// the queue gets one, so the queue passes the depth by one event per
    /// stream at most. One `Eof` is taken past the depth and a repeated one
    /// is dropped: an exec ends with `Eof` and then its exit, and no payload
    /// joins behind an `Eof`. The event that ends the session is always
    /// taken, as only one can arrive. `false` is an event the full queue
    /// cannot take: payload behind an `Eof`, which no agent sends.
    fn push(&self, ev: SessionEvent) -> bool {
        let mut st = self.state.lock_recover();
        let terminal = matches!(ev, SessionEvent::Exited(_) | SessionEvent::Error(_));
        if st.events.len() < SESSION_QUEUE || terminal {
            st.events.push_back(ev);
        } else if matches!(ev, SessionEvent::Eof) {
            if !matches!(st.events.back(), Some(SessionEvent::Eof)) {
                st.events.push_back(ev);
            }
        } else {
            let more = match &ev {
                SessionEvent::Data(more) | SessionEvent::Stderr(more) => more,
                _ => return false,
            };
            // An empty frame carries nothing a consumer acts on.
            if !more.is_empty() {
                let stderr = matches!(ev, SessionEvent::Stderr(_));
                // The newest event of this stream. It is one of the last
                // two payload events once both streams are queued, so the
                // search is short.
                let mut tail = None;
                for queued in st.events.iter_mut().rev() {
                    match queued {
                        SessionEvent::Stderr(bytes) if stderr => tail = Some(bytes),
                        SessionEvent::Data(bytes) if !stderr => tail = Some(bytes),
                        SessionEvent::Data(_) | SessionEvent::Stderr(_) => continue,
                        _ => return false,
                    }
                    break;
                }
                match tail {
                    Some(tail) => tail.extend_from_slice(more),
                    None => st.events.push_back(ev),
                }
            }
        }
        drop(st);
        self.notify.notify_one();
        true
    }

    /// No more events: the consumer reads what is queued, then `None`.
    fn close(&self) {
        self.state.lock_recover().closed = true;
        self.notify.notify_one();
    }

    /// The next event, or `None` once the queue is closed and empty. One
    /// consumer reads a queue, and nothing is lost when this is cancelled.
    async fn recv(&self) -> Option<SessionEvent> {
        loop {
            {
                let mut st = self.state.lock_recover();
                if let Some(ev) = st.events.pop_front() {
                    return Some(ev);
                }
                if st.closed {
                    return None;
                }
            }
            self.notify.notified().await;
        }
    }
}

/// The most output, stdout and stderr together, a collected
/// [`AgentHandle::exec`] holds. The guest decides how much a command writes,
/// so without a ceiling one endless stream grows the lab daemon until the
/// timeout. A caller that needs more streams it over [`AgentHandle::open_exec`].
pub const EXEC_OUTPUT_LIMIT: usize = 64 * 1024 * 1024;

/// How long an `open_*` waits for the agent's `opened`.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// The polling C agent runs over a baud-limited ISA UART. Under host load
/// DOS/9x can take longer than the modern agent to service an open.
const LEGACY_OPEN_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a console app open waits for `opened`. The agent answers it once
/// the program has started, which right after a guest restart waits for the
/// capture helper: up to 20 s for it to connect and 20 s more for it to map
/// the window device, and a second open waits for the first's helper. Above
/// all of that, so a start that fails is refused by the agent with its own
/// reason rather than given up on here (checklist F1).
const CONSOLE_OPEN_TIMEOUT: Duration = Duration::from_secs(90);

struct Inner {
    /// The connection's runtime, so cleanup can be spawned from any thread
    /// (scripts drop sessions on non-runtime threads).
    rt: tokio::runtime::Handle,
    /// The reader task, aborted on shutdown/drop. Without this the task
    /// stays blocked in `read()` holding the socket's read half — and
    /// QEMU's `server=on` chardev serves ONE client at a time, so a
    /// half-dead connection blocks every future connect (the post-restore
    /// reconnect would queue in the listen backlog forever).
    reader: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    writer: Mutex<OwnedWriteHalf>,
    /// The socket itself, apart from its two halves, so [`AgentHandle::shutdown`]
    /// can hang up on QEMU without waiting for the writer lock or for the
    /// last handle clone (see there).
    sock: std::os::fd::OwnedFd,
    /// Set once the connection is over: shut down, its socket ended, or a
    /// ping gave up in the middle of writing its frame. A ping in flight
    /// ends the moment it flips, so a shutdown never waits for one.
    closed: watch::Sender<bool>,
    /// When the reader last got bytes from the agent: how long a connection
    /// that misses a ping had been silent says whether the guest stalled or
    /// the pong was only late.
    last_rx: std::sync::Mutex<std::time::Instant>,
    announced: watch::Sender<bool>,
    /// Whether this connection's hello went out to a guest that had not
    /// spoken ([`Greeting::GuestFirst`]'s fallback).
    fallback_hello: AtomicBool,
    sessions: Mutex<HashMap<u32, SessionEntry>>,
    /// Waiters for `opened`/error replies to an `open_*` message, keyed by
    /// channel id (std mutex: never held across await).
    open_waiters: std::sync::Mutex<HashMap<u32, OpenWaiter>>,
    next_id: AtomicU32,
    /// The handshake result (`None` until the token echo arrives).
    hello: watch::Sender<Option<Result<AgentInfo, u32>>>,
    /// Incremented per `pong`, with the agent instance that sent it.
    pong: watch::Sender<(u64, Option<String>)>,
    /// Latest metrics sample.
    metrics: watch::Sender<Option<MetricsSnapshot>>,
    /// Incremented per clipboard report, with the text.
    clipboard: watch::Sender<(u64, String)>,
    /// Incremented per `clipboard_set` / `clipboard_failed` — the answers an
    /// agent advertising `clipboard_reply` gives besides the text itself.
    clipboard_answer: watch::Sender<(u64, ClipboardAnswer)>,
    /// One clipboard request in flight at a time: the answers carry no
    /// request id, so two overlapping requests could take each other's.
    clipboard_op: Mutex<()>,
    /// Incremented per net_info reply, with the interfaces.
    net_info: watch::Sender<(u64, Vec<NetInterface>)>,
    /// Incremented per os_info reply, with the info.
    os_info: watch::Sender<(u64, Option<OsInfo>)>,
    /// Incremented per tree_status reply, with the tree and its live count.
    tree_status: watch::Sender<(u64, String, u32)>,
    /// One tree_status request in flight at a time, so a reply is always
    /// the answer to the question being waited on.
    tree_op: Mutex<()>,
    /// Incremented per shutting_down ack.
    shutting_down: watch::Sender<u64>,
    /// Incremented per `time_set` / `time_set_failed`, with the failure.
    time_set: watch::Sender<(u64, Option<String>)>,
    /// Incremented per `time` reply, with the guest's clock in Unix ms.
    guest_time: watch::Sender<(u64, i64)>,
    /// One set_time or get_time request in flight at a time: the answers
    /// carry no id.
    time_op: Mutex<()>,
    /// Incremented per `autologon_set` / `autologon_failed`: whether
    /// anything changed, or the failure.
    autologon: watch::Sender<(u64, Result<bool, String>)>,
    /// Incremented per `console_session` reply, with the console's account.
    console_session: watch::Sender<(u64, Option<String>)>,
    /// One autologon request in flight at a time: the answers carry no id.
    autologon_op: Mutex<()>,
    /// Whether `subscribe_metrics` has been sent on this connection.
    metrics_subscribed: AtomicBool,
    token: String,
}

/// Where a pull puts the guest's bytes as they arrive.
trait PullSink {
    /// Take one chunk, or fail the pull.
    async fn write(&mut self, chunk: &[u8]) -> Result<()>;
    /// Every chunk has arrived and the digest matched.
    async fn finish(&mut self) -> Result<()> {
        Ok(())
    }
    /// How many bytes the host lets this pull write, where the host has a
    /// bound of its own. A size the guest reports past it is refused before
    /// the first read.
    fn room(&self) -> Option<u64> {
        None
    }
}

/// Upper limit on the space a pull leaves free.
const PULL_RESERVE_MAX: u64 = 1 << 30;

/// How many bytes a pull writes before it measures the free space again.
/// Other writers share the disk, so one measurement does not hold for long.
const PULL_REMEASURE: u64 = 64 * 1024 * 1024;

/// Leave 5% of the filesystem free, but keep small pulls possible on a
/// nearly full volume. The previous file still occupies space during staging.
fn pull_budget(total: u64, free: u64) -> u64 {
    free - (total / 20).min(PULL_RESERVE_MAX).min(free / 2)
}

fn pull_room(file: &tokio::fs::File) -> Result<u64> {
    let stat = nix::sys::statvfs::fstatvfs(file).context("measuring pull destination space")?;
    let unit = stat.fragment_size() as u64;
    let total = (stat.blocks() as u64).saturating_mul(unit);
    if total == 0 {
        bail!("the pull destination reports no filesystem size");
    }
    let free = (stat.blocks_available() as u64).saturating_mul(unit);
    Ok(pull_budget(total, free))
}

fn no_room(wanted: u64, room: u64) -> anyhow::Error {
    anyhow!(
        "the guest sends {wanted} bytes and the host has room for {room} \
         (free space less the reserve a pull leaves)"
    )
}

/// Straight to a host file, never held in memory. The guest decides what it
/// sends, so the bound is the host's: the free space of the destination's
/// filesystem, measured here and never taken from the guest.
struct FileSink {
    file: tokio::fs::File,
    /// Bytes this pull may still write. `None` for a destination that fills
    /// no disk: a device or a FIFO.
    left: Option<u64>,
    /// Bytes until `left` is measured again.
    remeasure_in: u64,
}

impl FileSink {
    /// A sink for a regular file, bounded by the room on its filesystem.
    fn new(file: tokio::fs::File) -> Result<FileSink> {
        Ok(FileSink {
            left: Some(pull_room(&file)?),
            file,
            remeasure_in: PULL_REMEASURE,
        })
    }

    // A later sample can only tighten the original allowance. Otherwise
    // repeatedly halving the remaining free space would exhaust the reserve.
    fn remeasure(&mut self, sample: Result<u64>) {
        if let (Some(left), Ok(room)) = (&mut self.left, sample) {
            *left = (*left).min(room);
        }
        self.remeasure_in = PULL_REMEASURE;
    }

    /// A sink for a destination that is not a regular file.
    fn unbounded(file: tokio::fs::File) -> FileSink {
        FileSink {
            file,
            left: None,
            remeasure_in: PULL_REMEASURE,
        }
    }
}

impl PullSink for FileSink {
    async fn write(&mut self, chunk: &[u8]) -> Result<()> {
        let len = chunk.len() as u64;
        if self.left.is_some() {
            if self.remeasure_in < len {
                self.remeasure(pull_room(&self.file));
            }
            self.remeasure_in = self.remeasure_in.saturating_sub(len);
        }
        if let Some(left) = self.left {
            if len > left {
                return Err(no_room(len, left));
            }
            self.left = Some(left - len);
        }
        Ok(self.file.write_all(chunk).await?)
    }
    async fn finish(&mut self) -> Result<()> {
        Ok(self.file.flush().await?)
    }
    fn room(&self) -> Option<u64> {
        self.left
    }
}

/// Pin each directory before creating or opening its children. A guest with
/// write access to a share must not redirect the pull through a symlink.
fn pull_parent(parent: &Path) -> Result<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, mkdirat, open, openat};

    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = open(".", flags, Mode::empty())?;
    for component in parent.components() {
        let name = component.as_os_str();
        dir = match openat(&dir, name, flags, Mode::empty()) {
            Err(rustix::io::Errno::NOENT) => {
                match mkdirat(&dir, name, Mode::from_raw_mode(0o777)) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                    Err(e) => return Err(e.into()),
                }
                openat(&dir, name, flags, Mode::empty())?
            }
            other => other?,
        };
    }
    Ok(dir)
}

/// The part-written file of a pull, removed when the pull ends. After the
/// rename that completes a pull there is nothing at this path to remove.
struct PullTemp(PathBuf);

impl Drop for PullTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The longest file name most Linux filesystems take, in bytes.
const NAME_MAX: usize = 255;

/// The name of a pull's part-written file: the destination's own name, so a
/// file left behind by a killed daemon can be told apart, cut on a character
/// boundary to whatever the suffix leaves of [`NAME_MAX`]. A destination
/// whose name is already at the limit is as valid as any other.
fn pull_temp_name(name: &str, pid: u32, n: u64) -> String {
    let suffix = format!(".vmlab-pull.{pid}.{n}");
    let mut keep = name.len().min(NAME_MAX.saturating_sub(1 + suffix.len()));
    while !name.is_char_boundary(keep) {
        keep -= 1;
    }
    format!(".{}{suffix}", &name[..keep])
}

/// A new file in `dir` for a pull onto `target` to fill. Never an existing
/// file: the name is taken exclusively. `private` is for a directory other
/// users share, where the bytes of a pull are nobody else's to read.
async fn create_pull_temp(
    dir: &Path,
    target: &Path,
    private: bool,
) -> std::io::Result<(tokio::fs::File, PullTemp)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(pull_temp_name(&name, std::process::id(), n));
        let mut options = tokio::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        if private {
            options.mode(0o600);
        }
        match options.open(&temp).await {
            Ok(file) => return Ok((file, PullTemp(temp))),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Whether replacing this existing destination by a rename would lose
/// something a write into it keeps: another hard link, which would go on
/// naming the old bytes, or an owner other than this process, which a new
/// file cannot be given.
fn rename_would_lose(existing: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    existing.nlink() > 1 || existing.uid() != nix::unistd::Uid::effective().as_raw()
}

/// Write the verified bytes of a pull into the destination that is already
/// there, keeping its inode and everything that hangs off it.
async fn copy_into(from: &mut tokio::fs::File, target: &Path) -> std::io::Result<()> {
    use tokio::io::AsyncSeekExt;
    from.rewind().await?;
    let mut to = tokio::fs::OpenOptions::new()
        .write(true)
        .custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits())
        .truncate(true)
        .open(target)
        .await?;
    tokio::io::copy(from, &mut to).await?;
    to.flush().await
}

/// Into memory, for a caller that wants the bytes. The ceiling is checked
/// chunk by chunk, so an oversized file is refused mid-flight rather than
/// buffered whole and then rejected.
struct MemorySink {
    remote: String,
    buf: Vec<u8>,
    limit: u64,
    /// The pull was refused here, at the ceiling, and for no other reason.
    over: bool,
}

impl PullSink for MemorySink {
    async fn write(&mut self, chunk: &[u8]) -> Result<()> {
        if self.buf.len() as u64 + chunk.len() as u64 > self.limit {
            self.over = true;
            return Err(anyhow::Error::new(crate::proto::over_inline_limit(
                format!("pull {}", self.remote),
                self.limit,
            )));
        }
        self.buf.extend_from_slice(chunk);
        Ok(())
    }
}

/// Handle to one guest's agent channel. Cheap to clone (`Arc` inner).
/// Dropping the last clone tears the connection down (the reader task holds
/// only a `Weak`).
#[derive(Clone)]
pub struct AgentHandle {
    inner: Arc<Inner>,
}

/// When the host may send its hello on a fresh agent connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Greeting {
    /// At once: every transport but ISA serial.
    HostFirst,
    /// ISA serial: wait for the guest's NUL announcement so no hello waits
    /// in COM1 for Windows serial mouse detection to read as a mouse ID
    /// ("VMLB" holds the `M` a Microsoft mouse answers with). With
    /// `fallback`, a guest still silent when the handshake budget runs out
    /// gets the hello anyway, for agents that predate the announcement.
    GuestFirst { fallback: bool },
}

impl AgentHandle {
    /// Connect to the agent socket and complete the token handshake.
    pub async fn connect(path: &Path, handshake_timeout: Duration) -> Result<AgentHandle> {
        Self::connect_serial(path, handshake_timeout, Greeting::HostFirst).await
    }

    /// Connect with an explicit [`Greeting`]: when the host may say hello.
    pub(super) async fn connect_serial(
        path: &Path,
        handshake_timeout: Duration,
        greeting: Greeting,
    ) -> Result<AgentHandle> {
        let mut deadline = tokio::time::Instant::now() + handshake_timeout;
        let stream = UnixStream::connect(path)
            .await
            .with_context(|| format!("connecting agent socket {}", path.display()))?;
        let sock = std::os::fd::AsFd::as_fd(&stream)
            .try_clone_to_owned()
            .context("duplicating the agent socket")?;
        let (read_half, write_half) = stream.into_split();

        let token = format!("{:016x}", rand::random::<u64>());
        let inner = Arc::new(Inner {
            rt: tokio::runtime::Handle::current(),
            reader: std::sync::Mutex::new(None),
            writer: Mutex::new(write_half),
            sock,
            closed: watch::Sender::new(false),
            last_rx: std::sync::Mutex::new(std::time::Instant::now()),
            announced: watch::Sender::new(false),
            fallback_hello: AtomicBool::new(false),
            sessions: Mutex::new(HashMap::new()),
            open_waiters: std::sync::Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            hello: watch::Sender::new(None),
            pong: watch::Sender::new((0, None)),
            metrics: watch::Sender::new(None),
            clipboard: watch::Sender::new((0, String::new())),
            clipboard_answer: watch::Sender::new((0, ClipboardAnswer::Set)),
            clipboard_op: Mutex::new(()),
            net_info: watch::Sender::new((0, Vec::new())),
            os_info: watch::Sender::new((0, None)),
            tree_status: watch::Sender::new((0, String::new(), 0)),
            tree_op: Mutex::new(()),
            shutting_down: watch::Sender::new(0),
            time_set: watch::Sender::new((0, None)),
            guest_time: watch::Sender::new((0, 0)),
            time_op: Mutex::new(()),
            autologon: watch::Sender::new((0, Ok(false))),
            console_session: watch::Sender::new((0, None)),
            autologon_op: Mutex::new(()),
            metrics_subscribed: AtomicBool::new(false),
            token,
        });
        let handle = AgentHandle {
            inner: inner.clone(),
        };

        // Reader task: holds only a Weak so it never keeps the connection
        // alive; the JoinHandle lets shutdown/drop abort it (which drops the
        // read half and actually closes the socket — see `Inner::reader`).
        let weak = Arc::downgrade(&inner);
        let task = tokio::spawn(async move { reader_task(weak, read_half).await });
        *inner.reader.lock_recover() = Some(task);

        if let Greeting::GuestFirst { fallback } = greeting {
            let mut announced = inner.announced.subscribe();
            let spoke = announced.wait_for(|announced| *announced);
            match tokio::time::timeout_at(deadline, spoke).await {
                Ok(spoke) => {
                    spoke.context("agent channel closed before guest spoke")?;
                }
                // An agent built before guest-first never speaks first: it
                // gets its hello now, and the reply its own budget. Should
                // nobody answer, dropping the connection drops whatever of
                // the hello the guest had not read (both hypervisors discard
                // unread input on hangup).
                Err(_) if fallback => {
                    inner.fallback_hello.store(true, Ordering::Relaxed);
                    deadline = tokio::time::Instant::now() + handshake_timeout;
                }
                Err(_) => bail!("no vmlab-agent answered on the agent channel"),
            }
        }

        // Subscribe before sending: the reader can process the reply on
        // another worker before the write returns, and watch::send drops it
        // if no receiver is subscribed.
        let mut rx = handle.inner.hello.subscribe();
        handle
            .send_msg(&HostMsg::Hello {
                proto_version: PROTO_VERSION,
                token: handle.inner.token.clone(),
            })
            .await
            .context("sending agent handshake")?;

        let reply = tokio::time::timeout_at(deadline, rx.wait_for(Option::is_some))
            .await
            .map_err(|_| anyhow!("no vmlab-agent answered on the agent channel"))?
            .map_err(|_| anyhow!("agent channel closed during handshake"))?;
        if let Some(Err(proto_version)) = *reply {
            bail!(
                "agent speaks proto v{proto_version}, host expects v{PROTO_VERSION} — \
                 rebuild the template to update its agent"
            );
        }
        Ok(handle)
    }

    /// The handshake info (always present after a successful `connect`).
    /// Whether the agent on this connection answered a hello it had not
    /// announced itself for: an agent older than guest-first on ISA serial.
    pub(super) fn answered_fallback_hello(&self) -> bool {
        self.inner.fallback_hello.load(Ordering::Relaxed)
    }

    pub fn info(&self) -> AgentInfo {
        self.inner
            .hello
            .borrow()
            .clone()
            .expect("connect completed the handshake")
            .expect("connect accepted the agent protocol version")
    }

    pub fn has_feature(&self, feature: &str) -> bool {
        self.info().features.iter().any(|f| f == feature)
    }

    async fn send_msg(&self, msg: &HostMsg) -> Result<()> {
        let frame = encode_ctrl(msg)?;
        let mut w = self.inner.writer.lock().await;
        w.write_all(&frame).await.context("agent write")?;
        w.flush().await.context("agent flush")?;
        Ok(())
    }

    async fn send_data(&self, id: u32, payload: &[u8]) -> Result<()> {
        let mut w = self.inner.writer.lock().await;
        w.write_all(&encode_frame(FrameKind::Data, id, payload))
            .await
            .context("agent write")?;
        w.flush().await.context("agent flush")?;
        Ok(())
    }

    /// Tear the connection down now — both directions of the socket — and
    /// fail every open session so consumers unblock. Used around snapshot
    /// restores and when replacing a dead handle; dropping the last handle
    /// does the same implicitly.
    pub async fn shutdown(&self) {
        self.inner.closed.send_replace(true);
        if let Some(task) = self.inner.reader.lock_recover().take() {
            task.abort();
        }
        // Hang up both directions, on the socket itself rather than on the
        // write half. QEMU's `server=on` chardev serves one client, and
        // session-held handle clones (an exec, an attached terminal, a
        // lingering tail) keep this socket open past the shutdown. A write
        // shutdown alone only puts an EOF in the stream, which QEMU sees
        // when it next reads — and it reads only while the guest has
        // receive buffers free. A guest agent stuck writing to a host that
        // stopped reading frees none, so QEMU never read the EOF, never let
        // the next client in (connects failed with EAGAIN on the full
        // backlog), and the agent stayed unreachable until the last clone
        // dropped: the 25-220 s outages after an online restore (VML-106).
        // Shutting down both directions raises a hangup QEMU handles without
        // reading, and fails any write of ours blocked on the full socket,
        // which frees the writer lock.
        let _ = socket2::SockRef::from(&self.inner.sock).shutdown(std::net::Shutdown::Both);
        // Dropping the entries drops their event senders, so session
        // consumers' recv() sees end-of-stream and their pumps wind down.
        let mut sessions = self.inner.sessions.lock().await;
        for (_, entry) in sessions.drain() {
            entry.credit.close();
        }
        self.inner.open_waiters.lock_recover().clear();
    }

    /// How long since the agent last sent anything on this connection.
    pub fn silent_for(&self) -> Duration {
        self.inner.last_rx.lock_recover().elapsed()
    }

    /// How many sessions are open on this connection right now — every exec,
    /// terminal, tail, file session and watch that has not ended. What a
    /// replacement of the agent waits on before it restarts the agent out from
    /// under them (§19.4).
    pub async fn open_sessions(&self) -> usize {
        self.inner.sessions.lock().await.len()
    }

    /// Whether the agent this handle handshook still answers. An agent that
    /// restarted in the guest answers pings on the very same channel, so the
    /// pong is also checked against the instance the handshake named: a
    /// different one means the version, features and sessions this handle
    /// knows are a former agent's, and the handle is as spent as a silent
    /// one. Agents that name no instance are taken at their word.
    pub async fn ping(&self, timeout: Duration) -> bool {
        self.ping_outcome(timeout).await == Pong::Same
    }

    /// [`ping`](Self::ping), telling a silent agent from a different one.
    pub async fn ping_outcome(&self, timeout: Duration) -> Pong {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut closed = self.inner.closed.subscribe();
        if *closed.borrow_and_update() {
            return Pong::Silent;
        }
        let mut rx = self.inner.pong.subscribe();
        rx.mark_unchanged();
        // Bounded, the send too: a guest that stopped reading leaves the
        // socket full, and an unbounded write would hold the caller for as
        // long as that lasts. And never past the connection's end.
        let answered = tokio::select! {
            answered = async {
                self.send_ctrl_by(&HostMsg::Ping, deadline).await
                    && matches!(tokio::time::timeout_at(deadline, rx.changed()).await, Ok(Ok(())))
            } => answered,
            _ = closed.wait_for(|over| *over) => false,
        };
        if !answered {
            return Pong::Silent;
        }
        let pong = rx.borrow().1.clone();
        let handshook = self
            .inner
            .hello
            .borrow()
            .as_ref()
            .and_then(|reply| reply.as_ref().ok())
            .and_then(|info| info.instance.clone());
        if pong != handshook {
            tracing::debug!(
                ?handshook,
                ?pong,
                "agent: a different agent instance answered; its handshake is stale"
            );
            return Pong::Other;
        }
        Pong::Same
    }

    /// Write one control frame by `deadline`. The wait for the writer lock is bounded
    /// on its own and leaves the stream as it was. A write still unfinished
    /// at the deadline may have put part of the frame on the stream, and
    /// nothing written after it would parse where the agent expects, so the
    /// connection then counts as over: it is replaced, never kept as merely
    /// slow. (A frame this small rarely splits on a unix socket, but a full
    /// socket is exactly when it can.)
    async fn send_ctrl_by(&self, msg: &HostMsg, deadline: tokio::time::Instant) -> bool {
        let Ok(frame) = encode_ctrl(msg) else {
            return false;
        };
        let Ok(mut w) = tokio::time::timeout_at(deadline, self.inner.writer.lock()).await else {
            return false;
        };
        match tokio::time::timeout_at(deadline, async {
            w.write_all(&frame).await?;
            w.flush().await
        })
        .await
        {
            Ok(written) => written.is_ok(),
            Err(_) => {
                self.inner.closed.send_replace(true);
                false
            }
        }
    }

    /// Whether the connection is still open: not shut down, its socket not
    /// ended, its stream not torn by an unfinished ping.
    pub fn is_open(&self) -> bool {
        !*self.inner.closed.borrow()
            && self
                .inner
                .reader
                .lock_recover()
                .as_ref()
                .is_some_and(|task| !task.is_finished())
    }

    /// Whether two handles are the same connection.
    pub fn same_connection(&self, other: &AgentHandle) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Open a channel and wait for the agent's `opened` (or error).
    async fn open(&self, build: impl FnOnce(u32) -> HostMsg) -> Result<AgentSession> {
        self.open_within(build, Duration::ZERO).await
    }

    /// [`open`](Self::open), waiting at least `floor` for `opened`.
    async fn open_within(
        &self,
        build: impl FnOnce(u32) -> HostMsg,
        floor: Duration,
    ) -> Result<AgentSession> {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let queue = Arc::new(SessionQueue::new());
        // The opened/error reply arrives on a oneshot so the session's event
        // queue only ever carries post-open traffic.
        let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
        let credit = Arc::new(SendCredit::new());
        let recv_credit = Arc::new(RecvCredit::new());
        self.inner.sessions.lock().await.insert(
            id,
            SessionEntry {
                queue: queue.clone(),
                credit: credit.clone(),
                recv_credit: recv_credit.clone(),
            },
        );
        // Stash the oneshot where the reader finds it.
        self.inner
            .open_waiters
            .lock()
            .unwrap()
            .insert(id, opened_tx);

        let mut session = AgentSession {
            handle: self.clone(),
            id,
            rx: queue,
            credit,
            recv_credit,
            window: RecvWindow::default(),
            closed: false,
        };
        if let Err(e) = self.send_msg(&build(id)).await {
            session.forget().await;
            return Err(e);
        }
        let timeout = if self.info().agent_version.starts_with("agent-legacy=") {
            LEGACY_OPEN_TIMEOUT
        } else {
            OPEN_TIMEOUT
        }
        .max(floor);
        let started = tokio::time::Instant::now();
        match tokio::time::timeout(timeout, opened_rx).await {
            Ok(Ok(Ok(()))) => {
                tracing::info!(
                    channel = id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "agent channel opened"
                );
                Ok(session)
            }
            Ok(Ok(Err(refusal))) => {
                session.forget().await;
                Err(anyhow!("{refusal}"))
            }
            // The reader dropped the waiter: the connection ended, or was
            // replaced, before the agent answered.
            Ok(Err(_)) => {
                session.forget().await;
                Err(AgentChannelInterrupted::ClosedBeforeOpen.into())
            }
            Err(_) => {
                session.forget().await;
                let _ = self.send_msg(&HostMsg::Close { id }).await;
                Err(AgentChannelInterrupted::OpenTimedOut.into())
            }
        }
    }

    /// Interactive shell session. `command` overrides the guest's default
    /// shell.
    ///
    /// `logon` is who the shell runs as (§19.2), already resolved from the
    /// machine's declaration by [`crate::labd::identity::resolve`]; `None`
    /// is the agent identity, which is what everything vmlab does on its own
    /// behalf passes. `env` is applied over that identity's own environment.
    pub async fn open_terminal(
        &self,
        cols: u16,
        rows: u16,
        command: Option<Vec<String>>,
        env: Vec<(String, String)>,
        logon: Option<Logon>,
    ) -> Result<AgentSession> {
        self.open(|id| HostMsg::OpenTerminal {
            id,
            cols,
            rows,
            command,
            env,
            logon,
        })
        .await
    }

    /// Streaming exec session (stdin via [`AgentSession::send`] +
    /// [`AgentSession::eof`]).
    pub async fn open_exec(
        &self,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        cwd: Option<String>,
        logon: Option<Logon>,
    ) -> Result<AgentSession> {
        self.open(|id| HostMsg::OpenExec {
            id,
            argv,
            env,
            cwd,
            logon,
            tree: None,
        })
        .await
    }

    /// [`Self::open_exec`] as the agent identity, inside the process tree
    /// `tree`: whatever the exec starts stays countable through
    /// [`Self::tree_alive`] after the session is closed. Needs an agent
    /// advertising [`features::TREE`].
    pub async fn open_exec_in_tree(&self, argv: Vec<String>, tree: &str) -> Result<AgentSession> {
        if !self.has_feature(features::TREE) {
            bail!(
                "this guest's agent has no `tree` support — rebuild the template, or push \
                 the shipped agent with `vmlab machine repair-agent`"
            );
        }
        let tree = tree.to_string();
        self.open(|id| HostMsg::OpenExec {
            id,
            argv,
            env: Vec::new(),
            cwd: None,
            logon: None,
            tree: Some(tree),
        })
        .await
    }

    /// How many processes of the process tree `tree` are still alive in the
    /// guest; zero once it has drained or if the guest has restarted since.
    pub async fn tree_alive(&self, tree: &str, timeout: Duration) -> Result<u32> {
        if !self.has_feature(features::TREE) {
            bail!("this guest's agent has no `tree` support");
        }
        let _one_at_a_time = self.inner.tree_op.lock().await;
        let mut rx = self.inner.tree_status.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::TreeStatus {
            tree: tree.to_string(),
        })
        .await?;
        let wait = async {
            loop {
                rx.changed()
                    .await
                    .map_err(|_| anyhow!("agent channel closed"))?;
                let (_, answered, alive) = rx.borrow_and_update().clone();
                if answered == tree {
                    return Ok(alive);
                }
            }
        };
        tokio::time::timeout(timeout, wait)
            .await
            .map_err(|_| anyhow!("agent sent no tree_status within {timeout:?}"))?
    }

    /// Follow a guest file (`tail -F`); the session yields `Data` chunks.
    /// `logon` is whose view of the filesystem it is read through (§19.2).
    pub async fn open_tail(&self, path: String, logon: Option<Logon>) -> Result<AgentSession> {
        self.open(|id| HostMsg::OpenTail { id, path, logon }).await
    }

    /// Watch the guest tree at `path` recursively (§19.5). `prune` is the
    /// host's list of root-relative directory prefixes the guest registers no
    /// watcher under — the host still owns globs, negations and semantics
    /// entirely; the guest is handed a list, never asked a question.
    ///
    /// The open carries no `logon`: a watcher produces none of the
    /// developer's files, so it runs as the agent identity, which also makes
    /// coverage complete by construction rather than bounded by what one
    /// account can traverse.
    pub async fn open_watch(&self, path: String, prune: Vec<String>) -> Result<WatchSession> {
        if !self.has_feature(vmlab_agent_proto::features::WATCH) {
            bail!("the guest agent has no `watch` support — rebuild the template to update it");
        }
        let session = self
            .open(|id| HostMsg::OpenWatch { id, path, prune })
            .await?;
        Ok(WatchSession {
            session,
            decoder: RecordDecoder::new(),
        })
    }

    /// Follow the Windows event log.
    pub async fn open_eventlog(&self, filter: Option<String>) -> Result<AgentSession> {
        self.open(|id| HostMsg::OpenEventLog { id, filter }).await
    }

    /// Open a **shared app** session (PRD §20): the guest end of `mode`'s
    /// window protocol, with `argv` started as `logon` for waypipe and X11.
    /// The session's data bytes are length-prefixed [`app`] records, and its
    /// [`SessionEvent::Exited`] is the program's exit.
    ///
    /// [`app`]: vmlab_agent_proto::app
    pub async fn open_app(
        &self,
        mode: AppMode,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        cwd: Option<String>,
        logon: Option<Logon>,
    ) -> Result<AgentSession> {
        let floor = match mode {
            AppMode::Console => CONSOLE_OPEN_TIMEOUT,
            _ => Duration::ZERO,
        };
        self.open_within(
            |id| HostMsg::OpenApp {
                id,
                mode,
                argv,
                env,
                cwd,
                logon,
                split_logs: self.has_feature(features::APP_LOG_SPLIT),
            },
            floor,
        )
        .await
    }

    /// One transport connection of the app session `app` (an
    /// [`Self::open_app`] channel id), as a raw byte channel that half-closes
    /// like an exec's.
    pub async fn open_app_conn(&self, app: u32) -> Result<AgentSession> {
        self.open(|id| HostMsg::OpenAppConn { id, app }).await
    }

    /// Run to completion, collecting output. `128 + signal` codes on Unix.
    /// After the channel opens, one timeout covers sending stdin and
    /// collecting output.
    /// Stdout and stderr together stop at [`EXEC_OUTPUT_LIMIT`]: past it the
    /// command is ended and the exec is an error.
    pub async fn exec(
        &self,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        cwd: Option<String>,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
        logon: Option<Logon>,
    ) -> Result<ExecOutput> {
        let display = argv.join(" ");
        let session = self.open_exec(argv, env, cwd, logon).await?;
        self.collect_exec(session, display, stdin, timeout, None)
            .await
    }

    pub(super) async fn collect_exec(
        &self,
        mut session: AgentSession,
        display: String,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
        stream: Option<&super::Streamer>,
    ) -> Result<ExecOutput> {
        let sender = session.sender();
        // Let an in-flight frame finish if the exec ends during a write.
        // Dropping the session closes its credit and wakes a blocked sender.
        let send_input = tokio::spawn(async move {
            let result = async {
                if let Some(stdin) = stdin {
                    sender.send(&stdin).await?;
                }
                sender.eof().await
            }
            .await;
            // The child can exit before reading stdin. The receive half
            // owns the terminal event and reports the command's result.
            if sender.credit.closed.load(Ordering::SeqCst) {
                Ok(())
            } else {
                result
            }
        });
        let collect_output = async {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let mut stdout = LiveOutput::default();
            let mut stderr = LiveOutput::default();
            loop {
                let ev = session.recv().await;
                if let Some(SessionEvent::Data(b) | SessionEvent::Stderr(b)) = &ev
                    && out.len() + err.len() + b.len() > EXEC_OUTPUT_LIMIT
                {
                    // Dropping the session closes the channel and ends the
                    // command in the guest.
                    bail!(
                        "exec `{display}` wrote more than {} MiB of output, the most a collected \
                         exec holds; send the output to a file in the guest and copy that",
                        EXEC_OUTPUT_LIMIT / (1024 * 1024)
                    );
                }
                match ev {
                    Some(SessionEvent::Data(b)) => {
                        out.extend(b);
                        if let Some(stream) = stream {
                            stdout.send(stream, "stdout", &out).await;
                        }
                    }
                    Some(SessionEvent::Stderr(b)) => {
                        err.extend(b);
                        if let Some(stream) = stream {
                            stderr.send(stream, "stderr", &err).await;
                        }
                    }
                    Some(SessionEvent::Exited(code)) => {
                        return Ok(ExecOutput {
                            exit_code: code,
                            stdout: out,
                            stderr: err,
                        });
                    }
                    Some(SessionEvent::Error(msg)) => bail!("exec `{display}`: {msg}"),
                    // The output EOF precedes the exit code.
                    Some(SessionEvent::Eof) => {}
                    None => {
                        return Err(AgentChannelInterrupted::ExecClosed(display.clone()).into());
                    }
                }
            }
        };
        let result = tokio::time::timeout(timeout, async {
            let mut collect_output = std::pin::pin!(collect_output);
            tokio::select! {
                result = &mut collect_output => result,
                sent = send_input => {
                    sent??;
                    collect_output.await
                }
            }
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => {
                session.forget().await;
                let handle = self.clone();
                let id = session.id;
                let mut close = Box::pin(async move {
                    let _ = handle.send_msg(&HostMsg::Close { id }).await;
                });
                // Poll once to take a place in the writer queue before a
                // retry can open another session. Finish the write in the
                // background if the writer or socket is busy.
                if futures::poll!(&mut close).is_pending() {
                    self.inner.rt.spawn(close);
                }
                Err(AgentChannelInterrupted::ExecTimedOut { display, timeout }.into())
            }
        }
    }

    /// Open a file **RPC session** on the guest (PRD §19.5): handle-based,
    /// offset-addressed and pipelined. Every transfer below runs over one, and
    /// so does the workspace syncer, so there is only ever one file
    /// vocabulary.
    ///
    /// `logon` is whose files these are (§19.2); `None` is the agent
    /// identity, which is what vmlab's own machinery passes.
    pub async fn open_fileops(&self, logon: Option<Logon>) -> Result<FileOps> {
        if !self.has_feature(features::FILEOPS) {
            bail!(
                "this guest's agent has no `fileops` support — rebuild the template, or push the \
                 shipped agent with `vmlab machine repair-agent`"
            );
        }
        let session = self.open(|id| HostMsg::OpenFileOps { id, logon }).await?;
        Ok(FileOps::start(session))
    }

    /// Push a host file into the guest, returning the verified digest+size.
    pub async fn push_file(
        &self,
        local: &Path,
        remote: &str,
        mode: Option<u32>,
    ) -> Result<(String, u64)> {
        self.push_file_as(local, remote, mode, None).await
    }

    /// The same, as a declared account (§19.2).
    pub async fn push_file_as(
        &self,
        local: &Path,
        remote: &str,
        mode: Option<u32>,
        logon: Option<Logon>,
    ) -> Result<(String, u64)> {
        let ops = self
            .open_fileops(logon)
            .await
            .with_context(|| format!("push {remote}"))?;
        ops.push(local, remote, mode).await
    }

    /// Push bytes held in memory into a guest file, as a declared account
    /// (§19.2), returning the verified digest+size — the inline form on the
    /// wire. The bytes never pass through a file on this host.
    pub async fn push_bytes_as(
        &self,
        bytes: &[u8],
        remote: &str,
        mode: Option<u32>,
        logon: Option<Logon>,
    ) -> Result<(String, u64)> {
        let ops = self
            .open_fileops(logon)
            .await
            .with_context(|| format!("push {remote}"))?;
        ops.push_bytes_making_parents(bytes, remote, mode).await
    }

    /// Push a host file or directory tree into the guest, returning
    /// `(files, bytes)`. Guest paths join with `/` (works on Windows too).
    ///
    /// The whole tree rides **one** channel: the walk is host-side already,
    /// so what the guest sees is an explicit `mkdir` per directory and a
    /// pipelined stream of writes — no per-file channel setup.
    pub async fn push_tree(&self, src: &Path, guest_dest: &str) -> Result<(usize, u64)> {
        let src = crate::client_paths::followed(src)?;
        let entries = walk_tree_for_push(src.path(), guest_dest)?;
        let ops = self
            .open_fileops(None)
            .await
            .with_context(|| format!("push {guest_dest}"))?;
        let mut made: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut bytes = 0u64;
        let files = entries.len();
        for (local, remote, mode) in entries {
            if let Some(parent) = guest_parent(&remote)
                && made.insert(parent.clone())
            {
                ops.mkdir_p(&parent).await?;
            }
            let (_sha, len) = ops.push(&local, &remote, mode).await?;
            bytes += len;
        }
        Ok((files, bytes))
    }

    /// Pull a guest file to the host, returning the verified digest+size.
    pub async fn pull_file(&self, remote: &str, local: &Path) -> Result<(String, u64)> {
        self.pull_file_as(remote, local, None).await
    }

    /// The same, as a declared account (§19.2).
    pub async fn pull_file_as(
        &self,
        remote: &str,
        local: &Path,
        logon: Option<Logon>,
    ) -> Result<(String, u64)> {
        use std::os::fd::AsRawFd;

        // The guest is asked before the host is touched: an agent that
        // cannot serve the transfer costs the destination nothing.
        let ops = self
            .open_fileops(logon)
            .await
            .with_context(|| format!("pull {remote}"))?;
        let creating = || format!("creating {}", local.display());
        let name = local
            .file_name()
            .context("pull destination must name a file")?;
        let raw = local.as_os_str().as_encoded_bytes();
        if raw.ends_with(b"/") || raw.ends_with(b"/.") {
            bail!("pull destination must name a file");
        }
        let parent = pull_parent(local.parent().unwrap_or(Path::new(""))).with_context(creating)?;
        let beside = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()));
        let target = beside.join(name);
        let existing = match tokio::fs::symlink_metadata(&target).await {
            Ok(meta) if meta.is_symlink() => {
                bail!("refusing to pull onto symlink {}", local.display())
            }
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(creating),
        };
        if existing.as_ref().is_some_and(|meta| !meta.is_file()) {
            // A device, a FIFO or a directory: nothing a failed pull could
            // lose, and nothing a rename may replace. A directory fails here.
            let file = tokio::fs::OpenOptions::new()
                .write(true)
                .custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits())
                .open(&target)
                .await
                .with_context(|| format!("creating {}", local.display()))?;
            return ops.pull(remote, &mut FileSink::unbounded(file)).await;
        }
        // The bytes land in a new file and reach the destination only once
        // the digest has matched, so every failure — a guest path that is not
        // there, a dropped connection, a mismatch — leaves the host file as
        // it was.
        let mut in_place = existing.as_ref().is_some_and(rename_would_lose);
        let (file, temp) = match create_pull_temp(&beside, &target, false).await {
            Ok(made) => made,
            // Writing a file that exists takes the right to write it, not
            // the right to create beside it: the bytes wait elsewhere.
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && existing.is_some() => {
                in_place = true;
                create_pull_temp(&std::env::temp_dir(), &target, true)
                    .await
                    .with_context(creating)?
            }
            Err(e) => return Err(e).with_context(creating),
        };
        let mut sink = FileSink::new(file)?;
        let pulled = ops.pull(remote, &mut sink).await?;
        if in_place {
            // A rename would need the directory, or would leave another
            // hard link on the old bytes or change the owner. The file is
            // written where it is instead, from bytes already verified.
            copy_into(&mut sink.file, &target)
                .await
                .with_context(creating)?;
            return Ok(pulled);
        }
        if let Some(meta) = existing {
            sink.file
                .set_permissions(meta.permissions())
                .await
                .with_context(creating)?;
        }
        tokio::fs::rename(&temp.0, &target)
            .await
            .with_context(creating)?;
        Ok(pulled)
    }

    /// Pull a guest file into memory, for a caller that wants the bytes rather
    /// than a file on this host — the inline form on the wire.
    ///
    /// `limit` is enforced as the bytes arrive, so an oversized file costs one
    /// chunk of memory rather than all of it, and the caller gets the limit by
    /// code instead of a file cut short.
    pub async fn pull_bytes(&self, remote: &str, limit: u64) -> Result<(String, Vec<u8>)> {
        self.pull_bytes_as(remote, limit, None).await
    }

    /// The same, as a declared account (§19.2).
    pub async fn pull_bytes_as(
        &self,
        remote: &str,
        limit: u64,
        logon: Option<Logon>,
    ) -> Result<(String, Vec<u8>)> {
        let mut sink = MemorySink {
            remote: remote.to_string(),
            buf: Vec::new(),
            limit,
            over: false,
        };
        let ops = self
            .open_fileops(logon)
            .await
            .with_context(|| format!("pull {remote}"))?;
        let (sha256, _len) = ops.pull(remote, &mut sink).await?;
        Ok((sha256, sink.buf))
    }

    /// Resize a terminal session.
    pub async fn resize(&self, id: u32, cols: u16, rows: u16) -> Result<()> {
        self.send_msg(&HostMsg::Resize { id, cols, rows }).await
    }

    /// Latest metrics sample, subscribing on first use (2s cadence).
    pub async fn stats(&self, timeout: Duration) -> Result<MetricsSnapshot> {
        if let Some(m) = self.inner.metrics.borrow().clone() {
            return Ok(m);
        }
        let mut rx = self.inner.metrics.subscribe();
        if !self.inner.metrics_subscribed.swap(true, Ordering::SeqCst) {
            self.send_msg(&HostMsg::SubscribeMetrics { interval_secs: 2 })
                .await?;
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(m) = rx.borrow().clone() {
                return Ok(m);
            }
            tokio::time::timeout_at(deadline, rx.changed())
                .await
                .map_err(|_| anyhow!("agent sent no metrics within {timeout:?}"))?
                .map_err(|_| anyhow!("agent channel closed"))?;
        }
    }

    /// The guest's network interfaces (loopback excluded).
    pub async fn net_interfaces(&self, timeout: Duration) -> Result<Vec<NetInterface>> {
        let mut rx = self.inner.net_info.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::NetInfo).await?;
        tokio::time::timeout(timeout, rx.changed())
            .await
            .map_err(|_| anyhow!("agent sent no net_info within {timeout:?}"))?
            .map_err(|_| anyhow!("agent channel closed"))?;
        let (_, interfaces) = rx.borrow().clone();
        Ok(interfaces)
    }

    /// Structured guest OS information.
    pub async fn osinfo(&self, timeout: Duration) -> Result<OsInfo> {
        let mut rx = self.inner.os_info.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::OsInfo).await?;
        tokio::time::timeout(timeout, rx.changed())
            .await
            .map_err(|_| anyhow!("agent sent no os_info within {timeout:?}"))?
            .map_err(|_| anyhow!("agent channel closed"))?;
        let (_, info) = rx.borrow().clone();
        info.ok_or_else(|| anyhow!("agent sent no os_info"))
    }

    /// Set the guest's system clock to `at` (§7.3). Refused on an agent that
    /// does not advertise [`features::SET_TIME`], which would drop the
    /// request unanswered.
    pub async fn set_time(&self, at: std::time::SystemTime, timeout: Duration) -> Result<()> {
        if !self.has_feature(features::SET_TIME) {
            bail!("the guest's agent cannot set the clock (no `set_time` feature)");
        }
        let unix_ms = at
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| anyhow!("a time before 1970 cannot be sent"))?
            .as_millis();
        let unix_ms = i64::try_from(unix_ms).map_err(|_| anyhow!("time out of range"))?;
        let _op = self.inner.time_op.lock().await;
        let mut rx = self.inner.time_set.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::SetTime { unix_ms }).await?;
        tokio::time::timeout(timeout, rx.changed())
            .await
            .map_err(|_| anyhow!("agent did not answer set_time within {timeout:?}"))?
            .map_err(|_| anyhow!("agent channel closed"))?;
        match rx.borrow().1.clone() {
            None => Ok(()),
            Some(msg) => Err(anyhow!("the guest refused to set its clock: {msg}")),
        }
    }

    /// Read the guest's system clock, in milliseconds since the Unix epoch
    /// (§7.3). Refused on an agent that does not advertise
    /// [`features::GET_TIME`], which would drop the request unanswered.
    pub async fn get_time(&self, timeout: Duration) -> Result<i64> {
        if !self.has_feature(features::GET_TIME) {
            bail!("the guest's agent cannot report the clock (no `get_time` feature)");
        }
        let _op = self.inner.time_op.lock().await;
        let mut rx = self.inner.guest_time.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::GetTime).await?;
        tokio::time::timeout(timeout, rx.changed())
            .await
            .map_err(|_| anyhow!("agent did not answer get_time within {timeout:?}"))?
            .map_err(|_| anyhow!("agent channel closed"))?;
        Ok(rx.borrow().1)
    }

    /// Make the guest log `logon`'s account on at its console at boot
    /// (apps console H7). Returns whether anything was written. Refused on
    /// an agent that does not advertise [`features::AUTOLOGON`].
    pub async fn set_autologon(&self, logon: Logon, timeout: Duration) -> Result<bool> {
        if !self.has_feature(features::AUTOLOGON) {
            bail!("the guest's agent cannot set autologon (no `autologon` feature)");
        }
        let _op = self.inner.autologon_op.lock().await;
        let mut rx = self.inner.autologon.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::SetAutologon { logon }).await?;
        tokio::time::timeout(timeout, rx.changed())
            .await
            .map_err(|_| anyhow!("agent did not answer set_autologon within {timeout:?}"))?
            .map_err(|_| anyhow!("agent channel closed"))?;
        rx.borrow()
            .1
            .clone()
            .map_err(|msg| anyhow!("the guest refused autologon: {msg}"))
    }

    /// The account logged on at the guest's console session, as
    /// `DOMAIN\user`, or `None` when nobody is. Refused on an agent that
    /// does not advertise [`features::AUTOLOGON`].
    pub async fn console_user(&self, timeout: Duration) -> Result<Option<String>> {
        if !self.has_feature(features::AUTOLOGON) {
            bail!("the guest's agent cannot report the console session (no `autologon` feature)");
        }
        let _op = self.inner.autologon_op.lock().await;
        let mut rx = self.inner.console_session.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::ConsoleSession).await?;
        tokio::time::timeout(timeout, rx.changed())
            .await
            .map_err(|_| anyhow!("agent did not answer console_session within {timeout:?}"))?
            .map_err(|_| anyhow!("agent channel closed"))?;
        Ok(rx.borrow().1.clone())
    }

    /// Ask the guest to shut down. The agent acks and then the whole
    /// connection may vanish before any further bytes arrive, so a missing
    /// ack within `timeout` still counts as success — only a failed *send*
    /// is an error (the guest never got the request).
    pub async fn shutdown_guest(&self, mode: ShutdownMode, timeout: Duration) -> Result<()> {
        let mut rx = self.inner.shutting_down.subscribe();
        rx.mark_unchanged();
        self.send_msg(&HostMsg::Shutdown { mode }).await?;
        let _ = tokio::time::timeout(timeout, rx.changed()).await;
        Ok(())
    }

    /// Set the guest's clipboard. Refused, rather than sent into a void, on
    /// an agent that does not advertise [`features::CLIPBOARD`]: such an
    /// agent drops the request and a caller would report a copy that never
    /// happened.
    ///
    /// An agent advertising [`features::CLIPBOARD_REPLY`] confirms the set or
    /// says why it could not — a Windows guest nobody is logged on to — and
    /// this waits up to `timeout` for that answer, so success is never
    /// reported before the guest has the text. An older agent answers nothing
    /// on success, so against one the set is fire-and-forget, as it always
    /// was.
    ///
    /// [`features::CLIPBOARD`]: vmlab_agent_proto::features::CLIPBOARD
    /// [`features::CLIPBOARD_REPLY`]: vmlab_agent_proto::features::CLIPBOARD_REPLY
    pub async fn set_clipboard(&self, text: String, timeout: Duration) -> Result<()> {
        self.require_clipboard()?;
        let _op = self.inner.clipboard_op.lock().await;
        if !self.has_feature(features::CLIPBOARD_REPLY) {
            return self.send_msg(&HostMsg::SetClipboard { text }).await;
        }
        let mut answers = self.inner.clipboard_answer.subscribe();
        answers.mark_unchanged();
        self.send_msg(&HostMsg::SetClipboard { text }).await?;
        tokio::time::timeout(timeout, answers.changed())
            .await
            .map_err(|_| anyhow!("the agent did not confirm the clipboard within {timeout:?}"))?
            .map_err(|_| anyhow!("agent channel closed"))?;
        let (_, answer) = answers.borrow().clone();
        match answer {
            ClipboardAnswer::Set => Ok(()),
            ClipboardAnswer::Failed(msg) => Err(anyhow::Error::new(ClipboardRefused(msg))),
        }
    }

    /// Read the guest's clipboard; refused on an agent without the feature,
    /// which would never answer. An agent advertising
    /// [`features::CLIPBOARD_REPLY`] that cannot read it says why at once,
    /// rather than leaving the caller to wait out `timeout`.
    ///
    /// [`features::CLIPBOARD_REPLY`]: vmlab_agent_proto::features::CLIPBOARD_REPLY
    pub async fn get_clipboard(&self, timeout: Duration) -> Result<String> {
        self.require_clipboard()?;
        let _op = self.inner.clipboard_op.lock().await;
        let mut texts = self.inner.clipboard.subscribe();
        texts.mark_unchanged();
        let mut answers = self.inner.clipboard_answer.subscribe();
        answers.mark_unchanged();
        self.send_msg(&HostMsg::GetClipboard).await?;
        let wait = async {
            loop {
                tokio::select! {
                    changed = texts.changed() => {
                        changed.map_err(|_| anyhow!("agent channel closed"))?;
                        let (_, text) = texts.borrow().clone();
                        return Ok(text);
                    }
                    changed = answers.changed() => {
                        changed.map_err(|_| anyhow!("agent channel closed"))?;
                        // A stray `clipboard_set` is not this request's.
                        if let (_, ClipboardAnswer::Failed(msg)) = answers.borrow().clone() {
                            return Err(anyhow::Error::new(ClipboardRefused(msg)));
                        }
                    }
                }
            }
        };
        tokio::time::timeout(timeout, wait)
            .await
            .map_err(|_| anyhow!("agent sent no clipboard within {timeout:?}"))?
    }

    fn require_clipboard(&self) -> Result<()> {
        if !self.has_feature(vmlab_agent_proto::features::CLIPBOARD) {
            bail!(NO_CLIPBOARD);
        }
        Ok(())
    }
}

/// An agent's answer to a clipboard request other than the text itself.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ClipboardAnswer {
    Set,
    Failed(String),
}

/// The guest agent's own reason a clipboard request could not be served —
/// e.g. nobody is logged on to a Windows guest's desktop. A refusal the user
/// acts on, not a fault in vmlab.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ClipboardRefused(pub String);

/// Why a clipboard request is refused: the agent advertises `clipboard` only
/// where its own environment reaches a display server, which a headless guest
/// never has.
pub const NO_CLIPBOARD: &str = "the guest agent has no clipboard (it offers one only where it \
     can reach a display server; a headless guest has none)";

/// One open channel, held by its consumer. Dropping it closes the channel
/// on the agent side (best-effort).
pub struct AgentSession {
    handle: AgentHandle,
    pub id: u32,
    rx: Arc<SessionQueue>,
    credit: Arc<SendCredit>,
    recv_credit: Arc<RecvCredit>,
    window: RecvWindow,
    closed: bool,
}

impl AgentSession {
    /// Bound a nonblocking drain to the events ready at its start. A
    /// closed queue has one final recv for EOF or an overrun error.
    pub(crate) fn pending_events(&self) -> usize {
        let state = self.rx.state.lock_recover();
        state.events.len() + usize::from(state.closed)
    }

    /// Next event; grants receive window back as data is consumed. `None`
    /// once the channel (or connection) is gone.
    ///
    /// Safe to cancel, so it can be a branch of a `select!`: the only wait
    /// is for the queue, which loses nothing, and an event that was taken
    /// is returned without another wait. The `window_adjust` is written by
    /// a task of its own (see [`Self::grant`]).
    pub async fn recv(&mut self) -> Option<SessionEvent> {
        let Some(ev) = self.rx.recv().await else {
            // The reader ended the channel (the guest sent past its window,
            // or the queue overflowed): say so, once, after what was queued.
            let msg = self.recv_credit.overrun.lock_recover().take()?;
            self.closed = true; // the reader already sent the close
            return Some(SessionEvent::Error(msg));
        };
        if let SessionEvent::Data(b) | SessionEvent::Stderr(b) = &ev
            && let Some(grant) = self.window.recv(b.len())
        {
            self.grant(grant);
        }
        if matches!(ev, SessionEvent::Exited(_) | SessionEvent::Error(_)) {
            self.closed = true; // agent already tore its side down
        }
        Some(ev)
    }

    /// Give the guest `bytes` of receive window back. The grant is counted
    /// at once and its `window_adjust` is written by a task on the
    /// connection's runtime, not by [`Self::recv`]: the write waits for the
    /// writer lock and for room in the socket, and a `recv` dropped in that
    /// wait would lose the event it had taken and the grant, and could cut
    /// the frame in the middle, which tears the stream for every channel.
    /// The window bounds how many of these tasks one channel has waiting:
    /// the guest sends nothing more until a grant reaches it.
    fn grant(&self, bytes: u64) {
        // Counted before it is sent: the guest may use the grant as soon as
        // it reads it.
        self.recv_credit.grant(bytes);
        let handle = self.handle.clone();
        let id = self.id;
        let rt = handle.inner.rt.clone();
        rt.spawn(async move {
            let _ = handle.send_msg(&HostMsg::WindowAdjust { id, bytes }).await;
        });
    }

    /// Send host→guest bytes (terminal input, exec stdin, pushed file data),
    /// respecting the guest's credit window.
    pub async fn send(&self, bytes: &[u8]) -> Result<()> {
        self.sender().send(bytes).await
    }

    /// No more host→guest bytes (exec stdin EOF / end of pushed file).
    pub async fn eof(&self) -> Result<()> {
        self.sender().eof().await
    }

    /// This session's host→guest half, for a consumer that sends from one
    /// task while another drains [`Self::recv`] — a splice, where waiting
    /// on either direction must not stop the other.
    pub fn sender(&self) -> SessionSender {
        SessionSender {
            handle: self.handle.clone(),
            id: self.id,
            credit: self.credit.clone(),
        }
    }

    /// Resize this terminal session's PTY.
    pub async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.handle.resize(self.id, cols, rows).await
    }

    /// Explicitly close (also implied by drop).
    pub async fn close(mut self) {
        self.forget().await;
        let _ = self.handle.send_msg(&HostMsg::Close { id: self.id }).await;
    }

    /// Drop local state without messaging the agent.
    async fn forget(&mut self) {
        self.closed = true;
        self.handle.inner.sessions.lock().await.remove(&self.id);
        self.handle
            .inner
            .open_waiters
            .lock()
            .unwrap()
            .remove(&self.id);
    }
}

impl Drop for AgentSession {
    fn drop(&mut self) {
        self.credit.close();
        if self.closed {
            return;
        }
        let handle = self.handle.clone();
        let id = self.id;
        handle.inner.open_waiters.lock_recover().remove(&id);
        // Spawned on the connection's own runtime: a drop on a non-runtime
        // thread (script executors) must not panic.
        let rt = handle.inner.rt.clone();
        rt.spawn(async move {
            handle.inner.sessions.lock().await.remove(&id);
            let _ = handle.send_msg(&HostMsg::Close { id }).await;
        });
    }
}

/// The host→guest half of an [`AgentSession`]. It does not keep the channel
/// open: once the session is closed, sending fails.
#[derive(Clone)]
pub struct SessionSender {
    handle: AgentHandle,
    id: u32,
    credit: Arc<SendCredit>,
}

impl SessionSender {
    /// See [`AgentSession::send`].
    pub async fn send(&self, mut bytes: &[u8]) -> Result<()> {
        while !bytes.is_empty() {
            let n = self.credit.take(bytes.len()).await;
            if n == 0 {
                bail!("agent channel closed");
            }
            self.handle.send_data(self.id, &bytes[..n]).await?;
            bytes = &bytes[n..];
        }
        Ok(())
    }

    /// See [`AgentSession::eof`].
    pub async fn eof(&self) -> Result<()> {
        self.handle.send_msg(&HostMsg::Eof { id: self.id }).await
    }
}

/// One open `fileops` channel: a pipelined RPC session over the guest's
/// filesystem (PRD §19.5).
///
/// **Many requests outstanding, replies matched by id and free to complete
/// out of order.** That is the throughput decision rather than a nicety:
/// against the round trip this channel measures, one-at-a-time would deliver
/// under 1 MB/s where the raw channel does 80. A pump task owns the reading
/// half and hands each reply to the call that is waiting for its id, so
/// nothing here has to care what order the guest finished in.
///
/// Handles are the guest's and are scoped to the channel, so dropping this
/// releases every file it had open.
pub struct FileOps {
    inner: Arc<FileOpsInner>,
    /// Owns the session and demultiplexes its replies. Aborting it drops the
    /// session, which closes the channel on the guest side.
    pump: tokio::task::JoinHandle<()>,
}

struct FileOpsInner {
    handle: AgentHandle,
    id: u32,
    credit: Arc<SendCredit>,
    /// Held for the length of one record. Two concurrent calls must not
    /// interleave their bytes inside the channel's byte stream.
    wire: Mutex<()>,
    pending: std::sync::Mutex<Pending>,
    next_id: AtomicU64,
    /// When the guest last answered a request on this channel — the
    /// watchdog's notion of progress. A reply to any request counts: a
    /// pipelined transfer is judged by whether the channel moves, not by
    /// whether one particular chunk has been acknowledged yet. A record
    /// with an id no call waits for does not count.
    last_reply: std::sync::Mutex<tokio::time::Instant>,
    /// How long the channel may stay silent before a call gives up, in
    /// milliseconds — [`FILEOPS_STALL`] unless a caller set otherwise.
    stall_ms: AtomicU64,
}

/// One reply, or the reason the channel will never produce it.
type Answer = Result<(Reply, Vec<u8>), String>;

/// Calls waiting for a reply, and the reason there will never be one.
#[derive(Default)]
struct Pending {
    waiters: HashMap<u64, tokio::sync::oneshot::Sender<Answer>>,
    /// Set once the channel has failed: later calls fail with it rather than
    /// waiting for a reply that cannot come.
    failed: Option<String>,
}

/// How many requests a transfer keeps outstanding, and how big each one is.
/// The window is what turns the round trip from a per-chunk cost into a
/// one-off; the chunk is inside [`fileops::MAX_DATA`], so one record never
/// has to be split across two.
const TRANSFER_WINDOW: usize = 16;
const TRANSFER_CHUNK: usize = 64 * 1024;

/// How long a file channel may go with **nothing** arriving from the guest
/// before the call waiting on it fails, naming what it asked for.
///
/// Without this a reply lost on the wire — a Windows agent abandons a port
/// write that pends 15 s and reopens the port, telling nobody — left the
/// transfer, and the `vmlab cp` behind it, waiting forever. The budget is
/// idle time, not elapsed time: a transfer that is slow but moving renews it
/// with every reply, so a cold disk or a loaded guest never trips it, and
/// the figure only has to exceed the longest *single* round trip a healthy
/// guest takes. The agent's own port reset fires at 15 s; four times that
/// leaves room for a guest paging under load, a Defender scan holding an
/// open, or a `mkdir` on a network drive, and still answers inside the
/// minute an unattended run would otherwise lose to a hang.
pub const FILEOPS_STALL: Duration = Duration::from_secs(60);

/// The slowest hashing rate a guest is granted before its `digest` of a
/// file counts as stalled: a digest is one request with no progress inside
/// it, so its budget grows with the file. 2 MiB/s is well under any disk
/// and CPU a guest runs on — a 20 MB driver adds ten seconds, a gigabyte
/// about eight and a half minutes.
const DIGEST_FLOOR_BYTES_PER_SEC: u64 = 2 * 1024 * 1024;

/// The watchdog budget for a digest of `len` bytes.
fn digest_budget(stall: Duration, len: u64) -> Duration {
    stall + Duration::from_secs(len / DIGEST_FLOOR_BYTES_PER_SEC)
}

impl FileOps {
    /// The connected agent's OS, not the host's path syntax.
    pub fn windows_names(&self) -> bool {
        self.inner.handle.info().os == "windows"
    }
    fn start(session: AgentSession) -> FileOps {
        let inner = Arc::new(FileOpsInner {
            handle: session.handle.clone(),
            id: session.id,
            credit: session.credit.clone(),
            wire: Mutex::new(()),
            pending: std::sync::Mutex::new(Pending::default()),
            next_id: AtomicU64::new(1),
            last_reply: std::sync::Mutex::new(tokio::time::Instant::now()),
            stall_ms: AtomicU64::new(FILEOPS_STALL.as_millis() as u64),
        });
        let pump = tokio::spawn(fileops_pump(session, inner.clone()));
        FileOps { inner, pump }
    }

    /// How long this channel may stay silent before a call on it fails
    /// (see [`FILEOPS_STALL`]). Tests shorten it; nothing else should.
    pub fn set_stall_timeout(&self, stall: Duration) {
        self.inner
            .stall_ms
            .store(stall.as_millis() as u64, Ordering::SeqCst);
    }

    /// Push a host file, verifying against the guest's own digest of what
    /// landed on its disk — the strongest thing the retired whole-file
    /// transfer offered, and what the workspace syncer leans on next (§19.5).
    pub async fn push(
        &self,
        local: &Path,
        remote: &str,
        mode: Option<u32>,
    ) -> Result<(String, u64)> {
        use sha2::{Digest, Sha256};
        let mut file = tokio::fs::File::open(local)
            .await
            .with_context(|| format!("opening {}", local.display()))?;
        let handle = self.open_for_push_making_parents(remote, mode).await?;

        let mut hasher = Sha256::new();
        let mut offset = 0u64;
        let mut inflight: tokio::task::JoinSet<Result<()>> = tokio::task::JoinSet::new();
        // The window is what pays the round trip once instead of per chunk:
        // reading the next chunk overlaps the writes already on the wire.
        let mut failure = None;
        'push: loop {
            let mut buf = vec![0u8; TRANSFER_CHUNK];
            let n = match file.read(&mut buf).await {
                Ok(n) => n,
                Err(e) => {
                    failure =
                        Some(anyhow::Error::new(e).context(format!("reading {}", local.display())));
                    break 'push;
                }
            };
            if n == 0 {
                break 'push;
            }
            buf.truncate(n);
            hasher.update(&buf);
            while inflight.len() >= TRANSFER_WINDOW {
                if let Err(e) = join_one(&mut inflight).await {
                    failure = Some(e);
                    break 'push;
                }
            }
            let inner = self.inner.clone();
            let at = offset;
            offset += n as u64;
            inflight.spawn(async move {
                inner
                    .expect_ok(Op::Write { handle, offset: at }, &buf)
                    .await
                    .with_context(|| format!("writing at offset {at}"))
            });
        }
        // Drain what is still on the wire — every one of them, not just up to
        // the first that finishes.
        while failure.is_none()
            && let Some(joined) = inflight.join_next().await
        {
            failure = match joined {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e),
                Err(e) => Some(anyhow!("{e}")),
            };
        }
        inflight.shutdown().await;
        // The handle is released either way: a failed push must not leave the
        // guest holding a file open.
        let closed = self.inner.expect_ok(Op::Close { handle }, &[]).await;
        if let Some(e) = failure {
            return Err(e.context(format!("push {remote}")));
        }
        closed.with_context(|| format!("push {remote}"))?;

        let local_sha = hex::encode(hasher.finalize());
        let (sha256, len) = self
            .digest_of_len(remote, offset, false)
            .await
            .with_context(|| format!("push {remote}"))?;
        if sha256 != local_sha {
            bail!("push {remote}: digest mismatch after transfer");
        }
        Ok((sha256, len))
    }

    /// Write `bytes` to a guest file, created (or truncated) with `mode`, and
    /// verify it against the guest's digest. For content that exists only in
    /// memory and must not pass through a host file — a playbook's variables
    /// file, whose secrets would otherwise sit on the host disk too.
    pub async fn push_bytes(&self, bytes: &[u8], remote: &str, mode: Option<u32>) -> Result<()> {
        let handle = self
            .open_for_push(remote, mode)
            .await
            .with_context(|| format!("push {remote}"))?;
        self.write_bytes(handle, bytes, remote).await.map(|_| ())
    }

    /// The same for the inline form of a push, which a person invoked: the
    /// guest directories are made where they are missing, as [`Self::push`]
    /// makes them, and the verified digest and size come back.
    pub async fn push_bytes_making_parents(
        &self,
        bytes: &[u8],
        remote: &str,
        mode: Option<u32>,
    ) -> Result<(String, u64)> {
        let handle = self.open_for_push_making_parents(remote, mode).await?;
        self.write_bytes(handle, bytes, remote).await
    }

    /// Write `bytes` through an open push handle, close it, and verify the
    /// guest's digest of the file against them.
    async fn write_bytes(&self, handle: u64, bytes: &[u8], remote: &str) -> Result<(String, u64)> {
        use sha2::{Digest, Sha256};
        let mut written = Ok(());
        for (i, chunk) in bytes.chunks(TRANSFER_CHUNK).enumerate() {
            let offset = (i * TRANSFER_CHUNK) as u64;
            written = self
                .inner
                .expect_ok(Op::Write { handle, offset }, chunk)
                .await
                .with_context(|| format!("writing at offset {offset}"));
            if written.is_err() {
                break;
            }
        }
        let closed = self.inner.expect_ok(Op::Close { handle }, &[]).await;
        written.with_context(|| format!("push {remote}"))?;
        closed.with_context(|| format!("push {remote}"))?;
        let (sha256, len) = self
            .digest_of_len(remote, bytes.len() as u64, false)
            .await
            .with_context(|| format!("push {remote}"))?;
        if sha256 != hex::encode(Sha256::digest(bytes)) {
            bail!("push {remote}: digest mismatch after transfer");
        }
        Ok((sha256, len))
    }

    /// Open `remote` for a push. The one recoverable open failure is that the
    /// guest has no directory to put the file in yet: making the parents
    /// costs a round trip only where it is actually needed.
    async fn open_for_push_making_parents(&self, remote: &str, mode: Option<u32>) -> Result<u64> {
        match self.open_for_push(remote, mode).await {
            Ok(h) => Ok(h),
            Err(e) if e.code == ErrorCode::NoSuchFile => {
                if let Some(parent) = guest_parent(remote) {
                    self.mkdir_p(&parent).await?;
                }
                self.open_for_push(remote, mode)
                    .await
                    .with_context(|| format!("push {remote}"))
            }
            Err(e) => Err(anyhow::Error::new(e).context(format!("push {remote}"))),
        }
    }

    async fn open_for_push(&self, remote: &str, mode: Option<u32>) -> Result<u64, FileOpsError> {
        self.inner
            .open_handle(Op::Open {
                path: remote.to_string(),
                flags: OpenFlags::create_truncate(),
                mode,
            })
            .await
    }

    /// Pull a guest file into `sink`, verified against the guest's digest.
    ///
    /// Reads are issued a window ahead and reassembled in order: the sink is
    /// sequential, but the round trips are not paid one at a time.
    async fn pull(&self, remote: &str, sink: &mut impl PullSink) -> Result<(String, u64)> {
        use sha2::{Digest, Sha256};
        let attrs = self
            .stat(remote)
            .await
            .with_context(|| format!("pull {remote}"))?;
        if attrs.kind == EntryKind::Dir {
            bail!("pull {remote}: is a directory");
        }
        // The size is the guest's word. It bounds the pull only once the
        // host has checked it against a bound of its own.
        if let Some(room) = sink.room()
            && attrs.size > room
        {
            return Err(no_room(attrs.size, room)).with_context(|| format!("pull {remote}"));
        }
        let handle = self
            .inner
            .open_handle(Op::Open {
                path: remote.to_string(),
                flags: OpenFlags::read(),
                mode: None,
            })
            .await
            .with_context(|| format!("pull {remote}"))?;

        let mut hasher = Sha256::new();
        let mut got = 0u64;
        // A changing or dishonest guest must not turn a finite pull into an
        // endless disk write. Allow one chunk of growth after the stat. The
        // sink holds the host's own bound, which no stat can raise.
        let limit = attrs.size.saturating_add(TRANSFER_CHUNK as u64);
        let mut queued = 0u64;
        let mut window: std::collections::VecDeque<tokio::task::JoinHandle<Result<Vec<u8>>>> =
            std::collections::VecDeque::new();
        let outcome = loop {
            // Top the window up, but never past what the stat said the file
            // holds: reads off the end cost a round trip each to learn
            // nothing. Once `queued` has covered it the window stays empty
            // and every further read goes one at a time below, which is how
            // a file that grew under us still finishes.
            while window.len() < TRANSFER_WINDOW && queued < attrs.size {
                let inner = self.inner.clone();
                let at = queued;
                queued += TRANSFER_CHUNK as u64;
                window.push_back(tokio::spawn(async move {
                    inner
                        .read_at(handle, at, TRANSFER_CHUNK as u32)
                        .await
                        .with_context(|| format!("reading at offset {at}"))
                }));
            }
            let bytes = match window.pop_front() {
                Some(next) => match next.await {
                    Ok(Ok(bytes)) => bytes,
                    Ok(Err(e)) => break Err(e),
                    Err(e) => break Err(anyhow!("{e}")),
                },
                None => match self.inner.read_at(handle, got, TRANSFER_CHUNK as u32).await {
                    Ok(bytes) => bytes,
                    Err(e) => break Err(e),
                },
            };
            // The agent fills a read or hits end-of-file, so anything short
            // is the end — whether or not the stat agreed.
            let done = bytes.len() < TRANSFER_CHUNK;
            if bytes.len() as u64 > limit.saturating_sub(got) {
                break Err(anyhow!("pull exceeds stat size plus growth allowance"));
            }
            hasher.update(&bytes);
            got += bytes.len() as u64;
            if let Err(e) = sink.write(&bytes).await {
                break Err(e);
            }
            if done {
                break Ok(());
            }
        };
        for task in window {
            task.abort();
        }
        let closed = self.inner.expect_ok(Op::Close { handle }, &[]).await;
        outcome.with_context(|| format!("pull {remote}"))?;
        closed.with_context(|| format!("pull {remote}"))?;
        sink.finish().await?;

        let (sha256, len) = self
            .digest_of_len(remote, got, false)
            .await
            .with_context(|| format!("pull {remote}"))?;
        if hex::encode(hasher.finalize()) != sha256 || len != got {
            bail!("pull {remote}: digest mismatch after transfer");
        }
        Ok((sha256, len))
    }

    /// Pull a guest file onto the host at `local`, verified against the
    /// guest's own digest of what it read.
    ///
    /// The workspace syncer's half of the transfer pair (§19.6): the guest is
    /// where the developer authors, so this is the direction that carries
    /// their work onto the canonical copy, and it runs on the same session as
    /// the stat-walk that decided to run it.
    pub async fn pull_to(&self, remote: &str, local: &Path, mode: u32) -> Result<(String, u64)> {
        // Apply the host umask before writing any bytes. A later chmod
        // would bypass it, and an existing file would ignore the mode.
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(local)
            .await
            .with_context(|| format!("creating {}", local.display()))?;
        self.pull(remote, &mut FileSink::new(file)?).await
    }

    /// Pull a guest file into memory on this session, verified like any pull,
    /// holding no more than `limit` bytes. `None` where the file holds more.
    ///
    /// The bound is on the bytes as they arrive. The size the guest reports
    /// is its word, and a file can grow after it is given, so no stat is a
    /// bound: this is the read for a caller that must not trust one
    /// (`dev sync diff`, §19.6).
    pub async fn pull_capped(&self, remote: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let mut sink = MemorySink {
            remote: remote.to_string(),
            buf: Vec::new(),
            limit,
            over: false,
        };
        match self.pull(remote, &mut sink).await {
            Ok(_) => Ok(Some(sink.buf)),
            Err(_) if sink.over => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Every entry in `dir`, each described by its own attributes and never
    /// followed through a symlink.
    ///
    /// Streamed from the guest in [`READDIR_CHUNK`](fileops::READDIR_CHUNK)
    /// slices and returned whole: a directory is the unit a walk descends,
    /// and a caller that had to resume one would be writing the loop below a
    /// second time.
    pub async fn readdir(&self, dir: &str) -> Result<Vec<DirEntry>> {
        let handle = self
            .inner
            .open_handle(Op::OpenDir {
                path: dir.to_string(),
            })
            .await
            .with_context(|| format!("reading directory {dir}"))?;
        let mut all = Vec::new();
        let outcome = loop {
            match self.inner.call(Op::ReadDir { handle }, &[]).await {
                Ok((Reply::Entries { entries, eof }, _)) => {
                    if let Err(e) = entries.iter().try_for_each(|entry| {
                        super::workspace::ignore::validate_entry_name(
                            &entry.name,
                            self.windows_names(),
                        )
                    }) {
                        break Err(e);
                    }
                    if entries.is_empty() && !eof {
                        break Err(super::workspace::ignore::GuestListingError(
                            "guest directory listing made no progress".into(),
                        )
                        .into());
                    }
                    if let Err(e) = super::workspace::ignore::entry_budget(
                        all.len(),
                        entries.len(),
                        super::workspace::ignore::MAX_DIRECTORY_ENTRIES,
                    ) {
                        break Err(e);
                    }
                    all.extend(entries);
                    if eof {
                        break Ok(());
                    }
                }
                Ok((Reply::Error { code, msg }, _)) => {
                    break Err(anyhow::Error::new(FileOpsError { code, msg }));
                }
                Ok((other, _)) => break Err(anyhow!("agent answered a readdir with {other:?}")),
                Err(e) => break Err(e),
            }
        };
        // Released either way: a failed walk must not leave the guest holding
        // a directory open for the life of the session.
        let closed = self.inner.expect_ok(Op::Close { handle }, &[]).await;
        outcome.with_context(|| format!("reading directory {dir}"))?;
        closed.with_context(|| format!("reading directory {dir}"))?;
        Ok(all)
    }

    /// One operation on this session, in the guest's own file vocabulary.
    ///
    /// The transfers above are the convenient callers; this is for one that
    /// needs the vocabulary itself.
    ///
    /// A failed operation is `Ok(Reply::Error { .. })`: the channel is
    /// unaffected, and only a channel that has died is `Err`.
    pub async fn request(&self, op: Op, payload: &[u8]) -> Result<(Reply, Vec<u8>)> {
        self.inner.call(op, payload).await
    }

    /// Workspace SHA-256 and length, refusing a final symlink.
    ///
    /// Costs an `lstat` first: a digest is one request the guest answers only
    /// when it has read the whole file, so the watchdog that guards it has
    /// to know how big the file is before it can tell slow from stalled.
    pub async fn digest_nofollow(&self, path: &str) -> Result<(String, u64)> {
        let attrs = self.lstat(path).await?.context("missing guest file")?;
        self.digest_of_len(path, attrs.size, true).await
    }

    /// Digest for a caller that already knows the length,
    /// which is what sizes the watchdog's budget (see
    /// [`DIGEST_FLOOR_BYTES_PER_SEC`]).
    async fn digest_of_len(&self, path: &str, len: u64, no_follow: bool) -> Result<(String, u64)> {
        let budget = digest_budget(self.inner.stall(), len);
        match self
            .inner
            .call_within(
                Op::Digest {
                    path: path.to_string(),
                    no_follow,
                },
                &[],
                budget,
            )
            .await?
        {
            (Reply::Digest { sha256, len }, _) => Ok((sha256, len)),
            (other, _) => bail!("agent answered a digest with {other:?}"),
        }
    }

    /// What is at `path`, following symlinks.
    pub async fn stat(&self, path: &str) -> Result<Attrs> {
        match self
            .inner
            .call(
                Op::Stat {
                    path: path.to_string(),
                },
                &[],
            )
            .await?
        {
            (Reply::Attrs { attrs }, _) => Ok(attrs),
            (other, _) => bail!("agent answered a stat with {other:?}"),
        }
    }

    /// What is at `path` **itself**, never followed — `Ok(None)` where
    /// nothing is there.
    ///
    /// Absence is an answer rather than an error because the callers that
    /// want it are asking "does the guest hold this?": the workspace syncer
    /// probes a path it may well be about to create.
    pub async fn lstat(&self, path: &str) -> Result<Option<Attrs>> {
        match self
            .inner
            .call(
                Op::Lstat {
                    path: path.to_string(),
                },
                &[],
            )
            .await?
        {
            (Reply::Attrs { attrs }, _) => Ok(Some(attrs)),
            (
                Reply::Error {
                    code: ErrorCode::NoSuchFile,
                    ..
                },
                _,
            ) => Ok(None),
            (Reply::Error { code, msg }, _) => {
                Err(anyhow::Error::new(FileOpsError { code, msg }).context(format!("lstat {path}")))
            }
            (other, _) => bail!("agent answered an lstat with {other:?}"),
        }
    }

    /// A symlink's target string, verbatim. vmlab never translates one across
    /// the seam (§19.6).
    pub async fn readlink(&self, path: &str) -> Result<String> {
        match self
            .inner
            .call(
                Op::Readlink {
                    path: path.to_string(),
                },
                &[],
            )
            .await?
        {
            (Reply::Name { path }, _) => Ok(path),
            (Reply::Error { code, msg }, _) => {
                Err(anyhow::Error::new(FileOpsError { code, msg })
                    .context(format!("readlink {path}")))
            }
            (other, _) => bail!("agent answered a readlink with {other:?}"),
        }
    }

    /// Create a symlink at `link` pointing at `target`. `kind` is carried
    /// because Windows picks a different object for a file and a directory
    /// link at creation, and a dangling link does not reveal which it is.
    pub async fn symlink(&self, target: &str, link: &str, kind: LinkKind) -> Result<()> {
        self.inner
            .expect_ok(
                Op::Symlink {
                    target: target.to_string(),
                    link: link.to_string(),
                    kind,
                },
                &[],
            )
            .await
            .with_context(|| format!("linking {link} → {target}"))
    }

    /// Remove a file or symlink; already-absent is success, since that is the
    /// state the caller asked for.
    pub async fn remove(&self, path: &str) -> Result<()> {
        self.absent_is_fine(
            Op::Remove {
                path: path.to_string(),
            },
            path,
        )
        .await
    }

    /// Remove an empty directory; already-absent is success.
    pub async fn rmdir(&self, path: &str) -> Result<()> {
        self.absent_is_fine(
            Op::Rmdir {
                path: path.to_string(),
            },
            path,
        )
        .await
    }

    async fn absent_is_fine(&self, op: Op, path: &str) -> Result<()> {
        match self.inner.expect_ok(op, &[]).await {
            Ok(()) => Ok(()),
            Err(e) => {
                if e.downcast_ref::<FileOpsError>()
                    .is_some_and(|e| e.code == ErrorCode::NoSuchFile)
                {
                    return Ok(());
                }
                Err(e.context(format!("removing {path}")))
            }
        }
    }

    pub async fn install(&self, from: &str, to: &str, exchange: bool) -> Result<()> {
        self.inner
            .expect_ok(
                Op::Install {
                    from: from.to_string(),
                    to: to.to_string(),
                    exchange,
                },
                &[],
            )
            .await
            .with_context(|| format!("installing {from} → {to}"))
    }

    /// Rename, overwriting `to` where the guest OS allows it.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.inner
            .expect_ok(
                Op::Rename {
                    from: from.to_string(),
                    to: to.to_string(),
                },
                &[],
            )
            .await
            .with_context(|| format!("renaming {from} → {to}"))
    }

    /// Create one directory, treating an existing one as success.
    ///
    /// `case_sensitive` rides the creation because NTFS accepts the
    /// per-directory flag only while the directory is still empty, so it can
    /// never be a later `setstat` (§19.5).
    pub async fn mkdir(&self, path: &str, case_sensitive: bool) -> Result<()> {
        match self
            .inner
            .expect_ok(
                Op::Mkdir {
                    path: path.to_string(),
                    mode: None,
                    case_sensitive,
                },
                &[],
            )
            .await
        {
            Ok(()) => Ok(()),
            Err(e) => {
                if e.downcast_ref::<FileOpsError>()
                    .is_some_and(|e| e.code == ErrorCode::AlreadyExists)
                {
                    return Ok(());
                }
                Err(e.context(format!("creating guest directory {path}")))
            }
        }
    }

    /// Create one directory that only its owner can enter (`0700` on Linux;
    /// a Windows guest ignores the mode and needs its ACL set separately).
    /// One that already exists is an error rather than success: its mode is
    /// whatever it was made with, so it is not known to be private.
    pub async fn mkdir_private(&self, path: &str) -> Result<()> {
        self.inner
            .expect_ok(
                Op::Mkdir {
                    path: path.to_string(),
                    mode: Some(0o700),
                    case_sensitive: false,
                },
                &[],
            )
            .await
            .with_context(|| format!("creating private guest directory {path}"))
    }

    /// Create `dir` and every missing parent, ignoring the ones already
    /// there. Both guest separators are accepted, and a Windows drive root
    /// (`C:`) is a place rather than a directory to create.
    pub async fn mkdir_p(&self, dir: &str) -> Result<()> {
        let sep = if dir.contains('/') { '/' } else { '\\' };
        let mut prefix = String::new();
        for part in dir.split(['/', '\\']) {
            if part.is_empty() {
                if prefix.is_empty() {
                    prefix.push(sep); // an absolute Unix path's root
                }
                continue;
            }
            if !prefix.is_empty() && !prefix.ends_with(sep) {
                prefix.push(sep);
            }
            prefix.push_str(part);
            if part.ends_with(':') {
                continue;
            }
            // Already there is the normal case for a parent, not a failure,
            // which is exactly what `mkdir` already tolerates.
            self.mkdir(&prefix, false)
                .await
                .with_context(|| format!("creating guest directory {dir}"))?;
        }
        Ok(())
    }

    /// Close the channel now, rather than at drop.
    pub async fn close(self) {
        drop(self);
    }
}

impl Drop for FileOps {
    fn drop(&mut self) {
        // Dropping the pump's session is what sends the `close`, which is
        // what releases the guest's handles.
        self.pump.abort();
    }
}

impl FileOpsInner {
    /// One request, awaited by id. The reply may arrive after replies to
    /// requests sent later — that is the point.
    async fn call(&self, op: Op, payload: &[u8]) -> Result<(Reply, Vec<u8>)> {
        let stall = self.stall();
        self.call_within(op, payload, stall).await
    }

    /// The channel's silence budget, as set.
    fn stall(&self) -> Duration {
        Duration::from_millis(self.stall_ms.load(Ordering::SeqCst))
    }

    /// When the guest last answered a request on this channel.
    fn last_reply(&self) -> tokio::time::Instant {
        *self.last_reply.lock_recover()
    }

    /// [`call`](Self::call) under a watchdog of `budget`: the call fails —
    /// and takes the whole channel with it — once **nothing** has arrived
    /// from the guest for that long, measured from whichever is later, the
    /// request going out or the channel's last reply. A reply to any other
    /// request renews it, so a transfer that is slow but moving is never
    /// mistaken for one that has stopped; only a channel that has gone
    /// silent with this request unanswered trips it.
    ///
    /// The whole channel fails rather than the one call because a reply
    /// that never came means a frame was lost or the guest's session is
    /// gone, and a record stream has no resynchronisation point: every
    /// later reply on it would be suspect.
    async fn call_within(
        &self,
        op: Op,
        payload: &[u8],
        budget: Duration,
    ) -> Result<(Reply, Vec<u8>)> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let label = op_label(&op);
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        {
            let mut pending = self.pending.lock_recover();
            if let Some(failed) = &pending.failed {
                bail!("{failed}");
            }
            pending.waiters.insert(id, tx);
        }
        if let Err(e) = self.send_record(&Request { id, op }, payload).await {
            self.pending.lock_recover().waiters.remove(&id);
            return Err(e);
        }
        let sent = tokio::time::Instant::now();
        loop {
            let since = self.last_reply().max(sent);
            let Some(remaining) = budget.checked_sub(since.elapsed()) else {
                let msg = format!(
                    "the guest's agent answered nothing for {budget:?}: {label} is unanswered \
                     and nothing else moved on the file channel"
                );
                tracing::warn!("agent fileops channel {}: {msg}", self.id);
                self.fail_all(msg.clone());
                bail!("{msg}");
            };
            match tokio::time::timeout(remaining, &mut rx).await {
                Ok(Ok(Ok(answer))) => return Ok(answer),
                Ok(Ok(Err(msg))) => bail!("{msg}"),
                Ok(Err(_)) => bail!("agent channel closed during a file operation"),
                // Silent for the budget *since we last looked*; the channel
                // may still have moved for someone else in the meantime,
                // which the next pass of the loop credits.
                Err(_) => continue,
            }
        }
    }

    /// A call whose only success is [`Reply::Ok`].
    async fn expect_ok(&self, op: Op, payload: &[u8]) -> Result<()> {
        match self.call(op, payload).await? {
            (Reply::Ok, _) => Ok(()),
            (Reply::Error { code, msg }, _) => Err(anyhow::Error::new(FileOpsError { code, msg })),
            (other, _) => bail!("agent answered with {other:?}"),
        }
    }

    /// An open, keeping the coded failure a caller may recover from.
    async fn open_handle(&self, op: Op) -> Result<u64, FileOpsError> {
        match self.call(op, &[]).await {
            Ok((Reply::Handle { handle }, _)) => Ok(handle),
            Ok((Reply::Error { code, msg }, _)) => Err(FileOpsError { code, msg }),
            Ok((other, _)) => Err(FileOpsError {
                code: ErrorCode::Failure,
                msg: format!("agent answered an open with {other:?}"),
            }),
            Err(e) => Err(FileOpsError {
                code: ErrorCode::Failure,
                msg: format!("{e:#}"),
            }),
        }
    }

    async fn read_at(&self, handle: u64, offset: u64, len: u32) -> Result<Vec<u8>> {
        match self
            .call(
                Op::Read {
                    handle,
                    offset,
                    len,
                },
                &[],
            )
            .await?
        {
            (Reply::Data, bytes) => Ok(bytes),
            (Reply::Error { code, msg }, _) => Err(anyhow::Error::new(FileOpsError { code, msg })),
            (other, _) => bail!("agent answered a read with {other:?}"),
        }
    }

    /// Put one record on the wire, chunked into the credit window and atomic
    /// against the other calls sharing this channel.
    async fn send_record(&self, request: &Request, payload: &[u8]) -> Result<()> {
        let bytes = fileops::encode_record(request, payload);
        let _wire = self.wire.lock().await;
        let mut off = 0;
        while off < bytes.len() {
            let n = self.credit.take(bytes.len() - off).await;
            if n == 0 {
                // The channel is gone. The reader closes the credit the
                // moment the agent's error arrives, a beat before the pump
                // records why; wait that beat out so the failure carries
                // the agent's own reason rather than a bare "closed".
                for _ in 0..25 {
                    if let Some(reason) = &self.pending.lock_recover().failed {
                        bail!("{reason}");
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                bail!("agent channel closed");
            }
            self.handle.send_data(self.id, &bytes[off..off + n]).await?;
            off += n;
        }
        Ok(())
    }

    /// Fail every waiting call, and everything that arrives after.
    fn fail_all(&self, msg: String) {
        let mut pending = self.pending.lock_recover();
        pending.failed.get_or_insert(msg.clone());
        for (_, waiter) in pending.waiters.drain() {
            let _ = waiter.send(Err(msg.clone()));
        }
    }
}

/// A guest-side operation that failed, in the vocabulary the reply carried.
/// `push` branches on it (a missing parent directory is recoverable).
#[derive(Debug)]
pub struct FileOpsError {
    pub code: ErrorCode,
    pub msg: String,
}

impl std::fmt::Display for FileOpsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for FileOpsError {}

/// Own the session's reading half and hand every reply to the call waiting
/// for its id. Nothing else reads the channel, so a reply is never stuck
/// behind a caller that has gone away.
async fn fileops_pump(mut session: AgentSession, inner: Arc<FileOpsInner>) {
    let mut decoder = fileops::RecordDecoder::new();
    loop {
        match session.recv().await {
            Some(SessionEvent::Data(bytes)) => {
                decoder.push(&bytes);
                loop {
                    match decoder.next_record::<Response>() {
                        Ok(Some((response, payload))) => {
                            let waiter = inner.pending.lock_recover().waiters.remove(&response.id);
                            // Only a record that answers a call is
                            // progress. One with an id nobody waits for
                            // leaves the watchdog's clock alone, or a guest
                            // could hold every call open with such records.
                            if let Some(waiter) = waiter {
                                *inner.last_reply.lock_recover() = tokio::time::Instant::now();
                                let _ = waiter.send(Ok((response.reply, payload)));
                            }
                        }
                        Ok(None) => break,
                        // There is no resynchronisation point inside a
                        // channel, so a record we cannot frame ends it.
                        Err(e) => {
                            inner.fail_all(e);
                            return;
                        }
                    }
                }
            }
            Some(SessionEvent::Error(msg)) => {
                inner.fail_all(msg);
                return;
            }
            None => {
                inner.fail_all("agent closed the file channel".into());
                return;
            }
            Some(_) => {}
        }
    }
}

/// Await one in-flight transfer chunk, flattening the join.
async fn join_one(set: &mut tokio::task::JoinSet<Result<()>>) -> Result<()> {
    match set.join_next().await {
        Some(Ok(r)) => r,
        Some(Err(e)) => Err(anyhow!("{e}")),
        None => Ok(()),
    }
}

/// What a request asked for, in the words the watchdog's error uses: the
/// path where the request names one, the offset where it names a handle, so
/// the failure names the file, or the context around it does.
fn op_label(op: &Op) -> String {
    match op {
        Op::Open { path, .. } => format!("the open of {path}"),
        Op::Close { .. } => "a close".into(),
        Op::Read { offset, .. } => format!("the read at offset {offset}"),
        Op::Write { offset, .. } => format!("the write at offset {offset}"),
        Op::Fstat { .. } => "an fstat".into(),
        Op::Fsetstat { .. } => "an fsetstat".into(),
        Op::Stat { path } => format!("the stat of {path}"),
        Op::Lstat { path } => format!("the lstat of {path}"),
        Op::Setstat { path, .. } => format!("the setstat of {path}"),
        Op::OpenDir { path } => format!("the opendir of {path}"),
        Op::ReadDir { .. } => "a readdir".into(),
        Op::Mkdir { path, .. } => format!("the mkdir of {path}"),
        Op::Rmdir { path } => format!("the rmdir of {path}"),
        Op::Remove { path } => format!("the removal of {path}"),
        Op::Rename { from, to } => format!("the rename of {from} to {to}"),
        Op::Install { from, to, .. } => format!("the installation of {from} at {to}"),
        Op::Realpath { path } => format!("the realpath of {path}"),
        Op::Symlink { link, .. } => format!("the symlink at {link}"),
        Op::Readlink { path } => format!("the readlink of {path}"),
        Op::Digest { path, .. } => format!("the digest of {path}"),
    }
}

/// The directory part of a guest path, in the guest's own spelling. `None`
/// where the path names no directory at all.
fn guest_parent(path: &str) -> Option<String> {
    let cut = path.rfind(['/', '\\'])?;
    if cut == 0 {
        return None; // directly under the root: nothing to create
    }
    Some(path[..cut].to_string())
}

/// What a watch channel reports. Paths, never events: the guest's dirty set
/// coalesces, so a path created, modified and deleted inside one drain window
/// has no single kind to report (§19.5).
#[derive(Debug)]
pub enum WatchReport {
    /// The guest's dirty set went empty → non-empty. One nudge per drain
    /// window: drain now if idle, or let the burst batch itself.
    Dirty,
    /// The answer to a [`WatchSession::drain`]: one record per dirty path,
    /// each the path plus its current stat, or a tombstone if it is gone.
    Batch(Vec<StatRecord>),
    /// The answer to a drain when coverage was lost — a platform event queue
    /// overflowed, the guest's set hit its cap, or a subtree vanished without
    /// per-child events. All of them mean the same thing to the host: run the
    /// stat-walk. It never needs to know which fired.
    Rescan,
    /// The channel failed. The watch root vanishing arrives here naming the
    /// root, rather than as a batch of tombstones for everything under it.
    Error(String),
}

/// One open watch channel. Its records ride the channel's own credit window
/// rather than the control channel: a 30 000-path batch is megabytes of JSON,
/// and control frames are not flow-controlled.
pub struct WatchSession {
    session: AgentSession,
    decoder: RecordDecoder,
}

impl WatchSession {
    /// Swap the guest's dirty set out. At most one drain is outstanding; the
    /// answer is one [`WatchReport::Batch`] or one [`WatchReport::Rescan`],
    /// though a [`WatchReport::Dirty`] the guest sent before the drain reached
    /// it can still arrive first. There is no ack for the answer, because a
    /// dropped channel already implies a stat-walk, so the loss self-heals.
    pub async fn drain(&self) -> Result<()> {
        self.session
            .send(&encode_record(&WatchRecord::Drain))
            .await
            .context("requesting a watch drain")
    }

    /// Next record. `None` once the channel (or connection) is gone.
    pub async fn recv(&mut self) -> Option<WatchReport> {
        loop {
            let record = match self.decoder.next_record() {
                Ok(record) => record,
                Err(e) => return Some(WatchReport::Error(e)),
            };
            if let Some(record) = record {
                return Some(match record {
                    WatchRecord::Dirty => WatchReport::Dirty,
                    WatchRecord::Batch { entries } => WatchReport::Batch(entries),
                    WatchRecord::Rescan => WatchReport::Rescan,
                    // Host→agent only; an agent sending one is desynced.
                    WatchRecord::Drain => {
                        WatchReport::Error("agent sent a drain on a watch channel".into())
                    }
                });
            }
            match self.session.recv().await? {
                SessionEvent::Data(bytes) => self.decoder.push(&bytes),
                SessionEvent::Error(msg) => return Some(WatchReport::Error(msg)),
                other => {
                    return Some(WatchReport::Error(format!(
                        "unexpected {other:?} on a watch channel"
                    )));
                }
            }
        }
    }

    pub async fn close(self) {
        self.session.close().await;
    }
}

/// A channel interrupted while opening or running, apart from an explicit
/// refusal from the guest.
#[derive(Debug, thiserror::Error)]
pub(super) enum AgentChannelInterrupted {
    #[error("the agent connection closed before the channel opened")]
    ClosedBeforeOpen,
    #[error("agent did not open the channel in time")]
    OpenTimedOut,
    #[error("agent channel closed during exec `{0}`")]
    ExecClosed(String),
    #[error("exec `{display}` timed out after {timeout:?}")]
    ExecTimedOut { display: String, timeout: Duration },
}

/// Collected output of [`AgentHandle::exec`].
#[derive(Debug)]
pub struct ExecOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// A waiter for the `opened`/error reply to an `open_*` message.
/// A refusal carries the agent's message.
type OpenWaiter = tokio::sync::oneshot::Sender<Result<(), String>>;

impl Drop for Inner {
    fn drop(&mut self) {
        // Last handle gone: abort the reader so its blocked `read()` drops
        // the socket's read half (see the `reader` field for why).
        if let Some(task) = self.reader.lock_recover().take() {
            task.abort();
        }
    }
}

async fn reader_task(weak: Weak<Inner>, mut read_half: tokio::net::unix::OwnedReadHalf) {
    let mut announced = false;
    let mut decoder = FrameDecoder::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match read_half.read(&mut buf).await {
            Ok(0) | Err(_) => break, // QEMU gone / handle dropped
            Ok(n) => n,
        };
        let Some(inner) = weak.upgrade() else { break };
        *inner.last_rx.lock_recover() = std::time::Instant::now();
        // Boot messages on COM1 can precede the agent's marker in this read.
        if !announced && buf[..n].contains(&0) {
            inner.announced.send_replace(true);
            announced = true;
        }
        decoder.push(&buf[..n]);
        while let Some(frame) = decoder.next_frame() {
            match frame.kind {
                FrameKind::Ctrl => match serde_json::from_slice::<AgentMsg>(&frame.payload) {
                    Ok(msg) => handle_ctrl(&inner, msg).await,
                    Err(e) => tracing::warn!("agent: unparseable ctl frame: {e}"),
                },
                FrameKind::Data => {
                    deliver(&inner, frame.channel, SessionEvent::Data(frame.payload)).await
                }
                FrameKind::DataErr => {
                    deliver(&inner, frame.channel, SessionEvent::Stderr(frame.payload)).await
                }
            }
        }
    }
    // Connection over: close every session queue so consumers see None, and
    // drop any open-waiters.
    if let Some(inner) = weak.upgrade() {
        inner.closed.send_replace(true);
        let mut sessions = inner.sessions.lock().await;
        for (_, entry) in sessions.drain() {
            entry.credit.close();
        }
        inner.open_waiters.lock_recover().clear();
    }
}

async fn handle_ctrl(inner: &Arc<Inner>, msg: AgentMsg) {
    match msg {
        AgentMsg::Hello {
            proto_version,
            agent_version,
            os,
            features,
            token,
            instance,
        } => {
            if token != inner.token {
                // Stale reply from before a snapshot restore — not ours.
                return;
            }
            inner.hello.send_if_modified(|reply| {
                if reply.is_some() {
                    return false;
                }
                *reply = Some(if proto_version == PROTO_VERSION {
                    Ok(AgentInfo {
                        agent_version,
                        os,
                        features,
                        instance,
                    })
                } else {
                    Err(proto_version)
                });
                true
            });
        }
        AgentMsg::Opened { id } => {
            if let Some(w) = inner.open_waiters.lock_recover().remove(&id) {
                let _ = w.send(Ok(()));
            }
        }
        AgentMsg::Error { id: Some(id), msg } => {
            let waiter = inner.open_waiters.lock_recover().remove(&id);
            match waiter {
                Some(w) => {
                    let _ = w.send(Err(msg));
                }
                None => deliver(inner, id, SessionEvent::Error(msg)).await,
            }
        }
        AgentMsg::Error { id: None, msg } => {
            tracing::warn!("agent error: {msg}");
        }
        AgentMsg::Eof { id } => deliver(inner, id, SessionEvent::Eof).await,
        AgentMsg::Exited { id, code } => deliver(inner, id, SessionEvent::Exited(code)).await,
        AgentMsg::WindowAdjust { id, bytes } => {
            if let Some(entry) = inner.sessions.lock().await.get(&id) {
                entry.credit.grant(bytes);
            }
        }
        AgentMsg::Metrics {
            cpu_pct,
            mem_used,
            mem_total,
            disks,
        } => {
            // `send_replace`, not `send`: `stats` reads the latest sample
            // with nobody subscribed between calls, and `send` drops a value
            // no receiver is waiting on — which froze the first sample in
            // place for the life of the connection (#185).
            inner.metrics.send_replace(Some(MetricsSnapshot {
                cpu_pct,
                mem_used,
                mem_total,
                disks,
            }));
        }
        AgentMsg::Clipboard { text } => {
            let seq = inner.clipboard.borrow().0 + 1;
            let _ = inner.clipboard.send((seq, text));
        }
        AgentMsg::ClipboardSet => {
            let seq = inner.clipboard_answer.borrow().0 + 1;
            let _ = inner.clipboard_answer.send((seq, ClipboardAnswer::Set));
        }
        AgentMsg::ClipboardFailed { msg } => {
            let seq = inner.clipboard_answer.borrow().0 + 1;
            let _ = inner
                .clipboard_answer
                .send((seq, ClipboardAnswer::Failed(msg)));
        }
        AgentMsg::NetInfo { interfaces } => {
            let seq = inner.net_info.borrow().0 + 1;
            let _ = inner.net_info.send((seq, interfaces));
        }
        AgentMsg::OsInfo { info } => {
            let seq = inner.os_info.borrow().0 + 1;
            let _ = inner.os_info.send((seq, Some(info)));
        }
        AgentMsg::TreeStatus { tree, alive } => {
            let seq = inner.tree_status.borrow().0 + 1;
            let _ = inner.tree_status.send((seq, tree, alive));
        }
        AgentMsg::ShuttingDown { mode } => {
            tracing::debug!("agent acked shutdown ({mode:?})");
            let seq = *inner.shutting_down.borrow() + 1;
            let _ = inner.shutting_down.send(seq);
        }
        AgentMsg::TimeSet => {
            let seq = inner.time_set.borrow().0 + 1;
            let _ = inner.time_set.send((seq, None));
        }
        AgentMsg::TimeSetFailed { msg } => {
            let seq = inner.time_set.borrow().0 + 1;
            let _ = inner.time_set.send((seq, Some(msg)));
        }
        AgentMsg::Time { unix_ms } => {
            let seq = inner.guest_time.borrow().0 + 1;
            let _ = inner.guest_time.send((seq, unix_ms));
        }
        AgentMsg::AutologonSet { changed } => {
            let seq = inner.autologon.borrow().0 + 1;
            let _ = inner.autologon.send((seq, Ok(changed)));
        }
        AgentMsg::AutologonFailed { msg } => {
            let seq = inner.autologon.borrow().0 + 1;
            let _ = inner.autologon.send((seq, Err(msg)));
        }
        AgentMsg::ConsoleSession { user } => {
            let seq = inner.console_session.borrow().0 + 1;
            let _ = inner.console_session.send((seq, user));
        }
        AgentMsg::Pong { instance } => {
            let seq = inner.pong.borrow().0 + 1;
            let _ = inner.pong.send((seq, instance));
        }
    }
}

/// Route a session event. This runs on the connection's one reader task and
/// waits for no consumer: an event its session's queue cannot take closes
/// that session (the rest of the mux keeps flowing).
async fn deliver(inner: &Arc<Inner>, id: u32, ev: SessionEvent) {
    let terminal = matches!(ev, SessionEvent::Exited(_) | SessionEvent::Error(_));
    let entry = {
        let sessions = inner.sessions.lock().await;
        sessions
            .get(&id)
            .map(|e| (e.queue.clone(), e.recv_credit.clone()))
    };
    let Some((queue, recv_credit)) = entry else {
        return; // late frames after close: normal
    };
    // The receive window: a guest that sends more than it was granted loses
    // that channel, and the frame is dropped rather than queued.
    if let SessionEvent::Data(b) | SessionEvent::Stderr(b) = &ev
        && !recv_credit.take(b.len())
    {
        tracing::warn!("agent session {id}: the guest sent past its receive window, closing it");
        *recv_credit.overrun.lock_recover() = Some(format!(
            "the guest agent sent more than the receive window of {INITIAL_WINDOW} bytes \
             it was granted on this channel, so the host closed the channel"
        ));
        close_session(inner, id).await;
        return;
    }
    if !queue.push(ev) {
        tracing::warn!("agent session {id}: its queue overflowed, closing that session");
        *recv_credit.overrun.lock_recover() = Some(format!(
            "the consumer of this channel fell behind and its queue of {SESSION_QUEUE} events \
             overflowed, so the host closed the channel"
        ));
        close_session(inner, id).await;
        return;
    }
    if terminal {
        // The agent already dropped its side; free the entry (the consumer
        // keeps draining what's queued).
        if let Some(entry) = inner.sessions.lock().await.remove(&id) {
            entry.credit.close();
        }
    }
}

/// The reader ends one session: its queue closes behind what it holds, and
/// the agent is told to drop its side. The `close` is written by a task of
/// its own, because the reader must not wait for the writer: a guest that
/// does not read leaves the socket full and the writer lock held. That task
/// waits [`STALL_TIMEOUT`] at most. When the `close` is never sent the
/// agent keeps its side of the channel, and the host drops the late frames
/// of a channel it no longer has. A write cut off in the middle of the
/// frame tears the stream, so the connection then counts as over, as it
/// does for a ping.
async fn close_session(inner: &Arc<Inner>, id: u32) {
    if let Some(entry) = inner.sessions.lock().await.remove(&id) {
        entry.credit.close();
    }
    let inner = inner.clone();
    inner.rt.clone().spawn(async move {
        let deadline = tokio::time::Instant::now() + STALL_TIMEOUT;
        let frame = encode_ctrl(&HostMsg::Close { id }).expect("close fits one control frame");
        let Ok(mut w) = tokio::time::timeout_at(deadline, inner.writer.lock()).await else {
            return;
        };
        let written = tokio::time::timeout_at(deadline, async {
            w.write_all(&frame).await?;
            w.flush().await
        })
        .await;
        if written.is_err() {
            inner.closed.send_replace(true);
        }
    });
}

/// Stream complete characters from one collected output. The CLI can recover
/// a missed chunk from the final reply, whose offsets count UTF-8 bytes
/// after lossy conversion.
#[derive(Default)]
struct LiveOutput {
    consumed: usize,
    written: usize,
}

impl LiveOutput {
    async fn send(&mut self, stream: &super::Streamer, name: &str, bytes: &[u8]) {
        let mut next = &bytes[self.consumed..];
        if let Some(last) = next.utf8_chunks().last() {
            let tail = last.invalid();
            if std::str::from_utf8(tail).is_err_and(|e| e.error_len().is_none()) {
                next = &next[..next.len() - tail.len()];
            }
        }
        if !next.is_empty() {
            let text = String::from_utf8_lossy(next);
            stream
                .chunk(format!("{name}:{}:{text}", self.written))
                .await;
            self.consumed += next.len();
            self.written += text.len();
        }
    }
}

/// Re-expose one terminal session as a raw-byte unix socket at `sock_path`:
/// the first client with the daemon's UID is bridged to the session. When it hangs up
/// (or the shell exits) the session closes and the socket is unlinked.
/// Nobody connecting within a minute also closes it.
pub async fn expose_terminal_socket(session: AgentSession, sock_path: PathBuf) -> Result<()> {
    // Keep the PTY byte stream raw. Its local companion socket carries
    // only the agent's exit status, and closes empty on a detach.
    let (exit, status) = tokio::sync::oneshot::channel::<i32>();
    crate::labd::one_shot::serve_one(
        sock_path.with_extension("exit"),
        move |mut socket| async move {
            if let Ok(code) = status.await {
                let _ = socket.write_i32(code).await;
            }
        },
        || async {},
    )
    .await?;
    let idle = std::sync::Arc::new(tokio::sync::Mutex::new(Some(session)));
    let abandoned = idle.clone();
    crate::labd::one_shot::serve_one(
        sock_path,
        move |stream| async move {
            let Some(mut session) = idle.lock().await.take() else {
                return;
            };
            let (mut client_rx, mut client_tx) = stream.into_split();
            let mut buf = [0u8; 8 * 1024];
            loop {
                tokio::select! {
                    n = client_rx.read(&mut buf) => {
                        match n {
                            Ok(0) | Err(_) => break, // client hung up
                            Ok(n) => {
                                if session.send(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    ev = session.recv() => {
                        match ev {
                            Some(SessionEvent::Data(b)) => {
                                if client_tx.write_all(&b).await.is_err() {
                                    break;
                                }
                            }
                            Some(SessionEvent::Exited(code)) => {
                                let _ = exit.send(code);
                                break;
                            }
                            Some(SessionEvent::Error(_)) | None => break,
                            Some(_) => {}
                        }
                    }
                }
            }
            session.close().await;
        },
        // Nobody came: the shell the open already spawned has nothing to
        // talk to, so it goes rather than lingering in the guest.
        move || async move {
            if let Some(session) = abandoned.lock().await.take() {
                session.close().await;
            }
        },
    )
    .await
}

/// Match the first non-loopback IPv4 address reported for each requested
/// MAC. MACs compare case-insensitively; result order follows `macs`, which
/// is the configuration's NIC declaration order.
pub fn ipv4_by_mac(interfaces: &[NetInterface], macs: &[String]) -> Vec<Option<String>> {
    macs.iter()
        .map(|want| {
            interfaces
                .iter()
                .find(|iface| {
                    iface
                        .mac
                        .as_deref()
                        .is_some_and(|actual| actual.eq_ignore_ascii_case(want))
                })
                .and_then(|iface| {
                    iface
                        .ipv4
                        .iter()
                        .find(|address| !address.starts_with("127."))
                        .cloned()
                })
        })
        .collect()
}

/// Enumerate a host file or directory tree for a guest push: one
/// `(local file, guest path, unix mode bits)` triple per regular file.
/// Guest paths join with `/` regardless of guest OS (the agent normalises).
/// Symlinks are followed; a depth cap turns symlink cycles into an error
/// instead of an unbounded walk.
pub fn walk_tree_for_push(
    src: &Path,
    guest_dest: &str,
) -> Result<Vec<(PathBuf, String, Option<u32>)>> {
    const MAX_DEPTH: usize = 64;
    fn mode_of(p: &Path) -> Option<u32> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p)
            .ok()
            .map(|m| m.permissions().mode() & 0o777)
    }
    if !src.is_dir() {
        return Ok(vec![(
            src.to_path_buf(),
            guest_dest.to_string(),
            mode_of(src),
        )]);
    }
    let sep = if guest_dest.ends_with('/') || guest_dest.ends_with('\\') {
        ""
    } else {
        "/"
    };
    let mut out = Vec::new();
    let mut stack = vec![(src.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            bail!(
                "tree under {} exceeds {MAX_DEPTH} directory levels (symlink cycle?)",
                src.display()
            );
        }
        for entry in std::fs::read_dir(&dir)
            .with_context(|| format!("reading directory {}", dir.display()))?
        {
            let path = entry?.path();
            if path.is_dir() {
                stack.push((path, depth + 1));
            } else {
                let rel = path.strip_prefix(src)?.to_string_lossy().replace('\\', "/");
                let mode = mode_of(&path);
                out.push((path, format!("{guest_dest}{sep}{rel}"), mode));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use vmlab_agent_proto::Frame;
    use vmlab_agent_proto::watch::{EntryKind, Stat};

    const HANDSHAKE: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn legacy_open_survives_slow_uart_but_modern_open_stays_bounded() {
        for legacy in [false, true] {
            let (_dir, handle, peer) = deaf_agent().await;
            peer.set_nonblocking(true).unwrap();
            let mut peer = UnixStream::from_std(peer).unwrap();
            if legacy {
                let mut info = handle.info();
                info.agent_version = "agent-legacy=test".into();
                handle.inner.hello.send_replace(Some(Ok(info)));
            }
            let before = tokio::time::Instant::now();
            let open = handle.open_exec(vec!["command".into()], vec![], None, None);
            tokio::pin!(open);
            let mut decoder = FrameDecoder::new();
            let request = tokio::select! {
                _ = &mut open => panic!("open finished before the request arrived"),
                request = next_msg(&mut peer, &mut decoder) => request,
            };
            let HostMsg::OpenExec { id, .. } = request else {
                panic!("expected an exec request");
            };
            // Only the simulated UART delay races the open deadline.
            tokio::time::pause();
            let early = tokio::select! {
                result = &mut open => Some(result),
                () = tokio::time::sleep(Duration::from_secs(20)) => None,
            };
            tokio::time::resume();
            let elapsed = before.elapsed();
            if legacy {
                assert!(early.is_none());
                assert!(elapsed >= Duration::from_secs(20));
                peer.write_all(&encode_ctrl(&AgentMsg::Opened { id }).unwrap())
                    .await
                    .unwrap();
                assert!(open.await.is_ok());
            } else {
                let Some(Err(error)) = early else {
                    panic!("modern open outlasted its deadline");
                };
                assert!(matches!(
                    error.downcast_ref::<AgentChannelInterrupted>(),
                    Some(AgentChannelInterrupted::OpenTimedOut)
                ));
                assert!(elapsed >= OPEN_TIMEOUT);
                assert!(elapsed < Duration::from_secs(20));
            }
        }
    }

    /// What `mock:overrun` sends on its channel: more than the window.
    const FLOOD_BYTES: usize = 300 * 1024;

    /// The host granted one window on the channel and the guest sent past
    /// it: the channel ends with an error that names the window, and what
    /// the consumer is left to read is no more than the host granted
    /// (review of the guest agents, F4).
    #[tokio::test]
    async fn a_guest_that_ignores_its_credit_loses_the_channel() {
        let (_dir, path) = mock_agent(true).await;
        let handle = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let mut session = handle
            .open_exec(vec!["mock:overrun".into()], vec![], None, None)
            .await
            .unwrap();
        // Nothing is read here, so the host grants no credit past the
        // first window.
        let id = session.id;
        let dropped = async {
            while handle.inner.sessions.lock().await.contains_key(&id) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), dropped)
            .await
            .expect("the host kept a channel whose guest sent past its window");

        let mut queued = 0usize;
        let error = loop {
            let ev = tokio::time::timeout(Duration::from_secs(5), session.recv())
                .await
                .expect("the session did not end");
            match ev {
                Some(SessionEvent::Data(b)) => queued += b.len(),
                Some(SessionEvent::Error(msg)) => break msg,
                other => panic!("the session ended without an error: {other:?}"),
            }
        };
        assert!(error.contains("window"), "{error}");
        assert!(
            queued as u64 <= INITIAL_WINDOW,
            "{queued} bytes sat in the queue of one channel"
        );
        // The connection outlives the channel.
        assert!(handle.ping(Duration::from_secs(2)).await);
    }

    /// What `mock:small-frames`, `mock:mixed-frames` and `mock:past-eof`
    /// send: more frames than one session queue holds, of one byte each.
    /// The first two then end with `Eof` and an exit code of 3.
    const SMALL_FRAMES: usize = SESSION_QUEUE + 500;

    /// One channel holds more frames than its queue while nobody reads it.
    /// The reader goes on to the frames behind them: a pong arrives inside
    /// the ping's budget and a second channel opens and delivers. The first
    /// channel is intact, since its frames fit the window (review of the
    /// guest agents, F5).
    #[tokio::test]
    async fn a_full_session_queue_does_not_delay_a_pong() {
        let (_dir, path) = mock_agent(true).await;
        let handle = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let mut full = handle
            .open_exec(vec!["mock:small-frames".into()], vec![], None, None)
            .await
            .unwrap();
        // `full` is not read. The pong and the second channel's frames are
        // behind its frames on the stream.
        assert!(
            handle.ping(Duration::from_secs(2)).await,
            "the pong waited behind a channel nobody reads"
        );
        let mut other = tokio::time::timeout(
            Duration::from_secs(2),
            handle.open_terminal(80, 24, None, vec![], None),
        )
        .await
        .expect("a second channel did not open while the first was full")
        .unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(2), other.recv())
            .await
            .expect("the second channel delivered nothing while the first was full");
        assert!(matches!(ev, Some(SessionEvent::Data(_))), "{ev:?}");

        // Every byte of the first channel is still there, in order.
        let mut got = 0usize;
        while got < SMALL_FRAMES {
            let ev = tokio::time::timeout(Duration::from_secs(5), full.recv())
                .await
                .expect("the first channel lost what it had queued");
            match ev {
                Some(SessionEvent::Data(b)) => {
                    assert!(b.iter().all(|&c| c == b's'));
                    got += b.len();
                }
                other => panic!("the first channel ended early: {other:?}"),
            }
        }
        assert_eq!(got, SMALL_FRAMES);
        // The command ended behind a full queue: its end is there too.
        let mut end = Vec::new();
        for _ in 0..2 {
            end.push(
                tokio::time::timeout(Duration::from_secs(5), full.recv())
                    .await
                    .expect("the first channel lost the end of its command"),
            );
        }
        assert!(
            matches!(
                end[..],
                [Some(SessionEvent::Eof), Some(SessionEvent::Exited(3))]
            ),
            "{end:?}"
        );
    }

    /// Payload the queue cannot take (behind an `Eof`, past its depth)
    /// arrives while nobody reads: the reader closes that one channel at
    /// once, with an error that says why, and the connection goes on (F5).
    #[tokio::test]
    async fn a_channel_that_overfills_its_queue_is_closed_without_a_wait() {
        let (_dir, path) = mock_agent(true).await;
        let handle = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let mut session = handle
            .open_exec(vec!["mock:past-eof".into()], vec![], None, None)
            .await
            .unwrap();
        assert!(
            handle.ping(Duration::from_secs(2)).await,
            "the pong waited behind a channel nobody reads"
        );
        assert!(
            !handle.inner.sessions.lock().await.contains_key(&session.id),
            "the host kept a channel whose queue overflowed"
        );
        let mut events = 0usize;
        let error = loop {
            let ev = tokio::time::timeout(Duration::from_secs(5), session.recv())
                .await
                .expect("the session did not end");
            match ev {
                Some(SessionEvent::Data(_) | SessionEvent::Eof) => events += 1,
                Some(SessionEvent::Error(msg)) => break msg,
                other => panic!("the session ended without an error: {other:?}"),
            }
        };
        assert!(error.contains("queue"), "{error}");
        assert!(
            events <= SESSION_QUEUE + 1,
            "{events} events sat in one queue"
        );
    }

    /// Wait, without reading the session, until the reader has queued the
    /// end of its channel or closed its queue. There is no time limit: each
    /// pass lets the reader task run.
    async fn queue_settled(session: &AgentSession) {
        loop {
            {
                let st = session.rx.state.lock_recover();
                let ended = matches!(
                    st.events.back(),
                    Some(SessionEvent::Exited(_) | SessionEvent::Error(_))
                );
                if ended || st.closed {
                    return;
                }
            }
            tokio::task::yield_now().await;
        }
    }

    /// A guest that writes stdout and stderr in turn, a byte a frame, stays
    /// far inside its window while it passes the depth of the queue of a
    /// consumer that is behind. It broke no rule, so the channel is kept:
    /// every byte of each stream arrives, then the end of the command
    /// (second review of the guest agents, G6).
    #[tokio::test]
    async fn interleaved_streams_inside_the_window_keep_the_channel() {
        let (_dir, path) = mock_agent(true).await;
        let handle = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let mut session = handle
            .open_exec(vec!["mock:mixed-frames".into()], vec![], None, None)
            .await
            .unwrap();
        // Nobody reads the channel until all of it has arrived.
        queue_settled(&session).await;
        let queued = session.rx.state.lock_recover().events.len();
        assert!(
            queued <= SESSION_QUEUE + 4,
            "{queued} events sat in one queue"
        );

        let (mut out, mut err, mut eof) = (0usize, 0usize, false);
        let code = loop {
            match session.recv().await {
                Some(SessionEvent::Data(b)) => {
                    assert!(!eof && b.iter().all(|&c| c == b's'));
                    out += b.len();
                }
                Some(SessionEvent::Stderr(b)) => {
                    assert!(!eof && b.iter().all(|&c| c == b'e'));
                    err += b.len();
                }
                Some(SessionEvent::Eof) => eof = true,
                Some(SessionEvent::Exited(code)) => break code,
                other => panic!("the channel of an honest guest ended early: {other:?}"),
            }
        };
        assert_eq!(
            (out, err),
            (SMALL_FRAMES.div_ceil(2), SMALL_FRAMES / 2),
            "bytes of stdout and of stderr"
        );
        assert!(eof, "the end of the output was lost");
        assert_eq!(code, 3);
    }

    /// The queue at its depth: each stream's payload joins the newest event
    /// of that stream, in order, and the queue passes the depth by one event
    /// per stream, the `Eof` and the exit at most. Payload behind the `Eof`
    /// is refused (G6).
    #[test]
    fn a_full_queue_joins_each_stream_and_stays_bounded() {
        let queue = SessionQueue::new();
        for _ in 0..SESSION_QUEUE {
            assert!(queue.push(SessionEvent::Data(vec![0])));
        }
        // Stderr has no event in the queue yet: it gets one.
        for n in 1..=200u8 {
            assert!(queue.push(SessionEvent::Stderr(vec![n])));
            assert!(queue.push(SessionEvent::Data(vec![n])));
            assert!(queue.push(SessionEvent::Data(vec![])));
        }
        assert!(queue.push(SessionEvent::Eof));
        assert!(queue.push(SessionEvent::Eof));
        assert!(!queue.push(SessionEvent::Data(vec![1])));
        assert!(!queue.push(SessionEvent::Stderr(vec![1])));
        assert!(queue.push(SessionEvent::Exited(0)));

        let st = queue.state.lock_recover();
        assert_eq!(st.events.len(), SESSION_QUEUE + 3);
        let order: Vec<u8> = (1..=200).collect();
        let Some(SessionEvent::Data(last_out)) = st.events.get(SESSION_QUEUE - 1) else {
            panic!("the last stdout event is not where it was queued");
        };
        assert_eq!(last_out[1..], order[..]);
        let Some(SessionEvent::Stderr(all_err)) = st.events.get(SESSION_QUEUE) else {
            panic!("stderr got no event of its own");
        };
        assert_eq!(all_err[..], order[..]);
    }

    /// What `mock:indexed-frames` sends: this many full frames, each filled
    /// with its index.
    const INDEXED_FRAMES: u8 = 3;

    /// A `recv` whose `window_adjust` cannot be written yet (another task
    /// holds the writer) still returns the event it took, and the grant
    /// reaches the agent once the writer is free. A `select!` that drops a
    /// `recv` at that point loses neither (second review of the guest
    /// agents, G4).
    #[tokio::test]
    async fn a_cancelled_recv_loses_neither_bytes_nor_credit() {
        use futures::FutureExt;

        let (_dir, path) = mock_agent(true).await;
        let handle = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let mut session = handle
            .open_exec(vec!["mock:indexed-frames".into()], vec![], None, None)
            .await
            .unwrap();
        // All three frames are queued before the first is read. No time
        // limit: each pass lets the reader task run.
        while session.rx.state.lock_recover().events.len() < INDEXED_FRAMES as usize {
            tokio::task::yield_now().await;
        }

        // Another task holds the writer, as a file push does. Each `recv`
        // is polled once and dropped, which is what a `select!` does to it
        // when another branch is ready. The second frame crosses the
        // replenish point.
        let writer = handle.inner.writer.lock().await;
        let mut frames = Vec::new();
        for _ in 0..INDEXED_FRAMES {
            match session.recv().now_or_never() {
                Some(Some(SessionEvent::Data(b))) => {
                    assert_eq!(b.len(), MAX_PAYLOAD);
                    assert!(b.iter().all(|&c| c == b[0]), "a frame was torn");
                    frames.push(b[0]);
                }
                // The `recv` waited: what it had taken is gone with it.
                None => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        drop(writer);
        assert_eq!(
            frames,
            (0..INDEXED_FRAMES).collect::<Vec<u8>>(),
            "a recv that was dropped took a frame with it"
        );

        // The agent answers the `window_adjust` it gets, then exits.
        let granted = match session.recv().await {
            Some(SessionEvent::Data(b)) => String::from_utf8(b).unwrap(),
            other => panic!("no grant reached the agent: {other:?}"),
        };
        assert_eq!(granted, format!("granted:{}", 2 * MAX_PAYLOAD));
        assert!(matches!(
            session.recv().await,
            Some(SessionEvent::Exited(0))
        ));
    }

    /// A minimal in-process agent speaking the real frame protocol over a
    /// unix socket, mirroring what `guest/agent` does: echo terminals,
    /// canned exec output, in-memory file store.
    async fn mock_agent(answer_hello: bool) -> (tempfile::TempDir, PathBuf) {
        mock_agent_with(
            answer_hello,
            vec![
                "terminal".into(),
                "exec".into(),
                "fileops".into(),
                "watch".into(),
            ],
        )
        .await
    }

    /// Send what a `mock:flood` exec may: full frames while both the host's
    /// credit and the flood's remaining bytes cover one.
    async fn pump_flood(
        tx: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
        id: u32,
        (credit, left): &mut (u64, u64),
    ) {
        let frame = encode_frame(FrameKind::Data, id, &[b'x'; MAX_PAYLOAD]);
        while *credit >= MAX_PAYLOAD as u64 && *left >= MAX_PAYLOAD as u64 {
            if tx.lock().await.write_all(&frame).await.is_err() {
                return;
            }
            *credit -= MAX_PAYLOAD as u64;
            *left -= MAX_PAYLOAD as u64;
        }
    }

    /// The same agent, advertising exactly `features` — for the callers that
    /// have to see an agent *without* one.
    async fn mock_agent_with(
        answer_hello: bool,
        advertised: Vec<String>,
    ) -> (tempfile::TempDir, PathBuf) {
        mock_agent_with_version(answer_hello.then_some(PROTO_VERSION), advertised).await
    }

    async fn mock_agent_with_version(
        version: Option<u32>,
        advertised: Vec<String>,
    ) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&path).expect("bind mock agent socket");
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let (mut rx, tx) = stream.into_split();
            let tx = Arc::new(Mutex::new(tx));
            let send = |msg: AgentMsg| {
                let tx = tx.clone();
                async move {
                    let _ = tx.lock().await.write_all(&encode_ctrl(&msg).unwrap()).await;
                }
            };
            // Data goes out under the host's credit, like the agent's own
            // pumps: the host closes a channel that sends past its window.
            let out = Arc::new(MockOut {
                tx: tx.clone(),
                channels: std::sync::Mutex::new(HashMap::new()),
            });
            let send_data = |id: u32, payload: Vec<u8>| {
                let out = out.clone();
                async move { out.data(id, payload).await }
            };

            let mut dec = FrameDecoder::new();
            let mut buf = [0u8; 8192];
            // Channel kinds the mock tracks.
            let mut terminals: Vec<u32> = Vec::new();
            // `mock:flood` execs: channel -> (send credit, bytes still to
            // send). The flood spends only the credit the host granted.
            let mut floods: HashMap<u32, (u64, u64)> = HashMap::new();
            // `mock:indexed-frames` execs.
            let mut indexed: Vec<u32> = Vec::new();
            // File sessions: channel -> the in-memory filesystem it serves,
            // its record decoder and its handle table.
            let mut files: HashMap<u32, MockFiles> = HashMap::new();
            // Watch channels: the root the host named, its record decoder,
            // and how many drains it has asked for.
            let mut watches: HashMap<u32, (String, RecordDecoder, usize)> = HashMap::new();
            // The guest clipboard, and whether anyone is logged on to the
            // desktop it belongs to (`mock:no-desktop` says nobody is).
            let mut clip = String::new();
            // The account the mock's autologon is set to, which is also who
            // its console reports.
            let mut autologon: Option<String> = None;
            let desktop = !advertised.iter().any(|f| f == "mock:no-desktop");
            let restarted = advertised.iter().any(|f| f == "mock:restarted");
            let replies = advertised.iter().any(|f| f == features::CLIPBOARD_REPLY);
            let mut pulled = b"pulled-file-content".repeat(1000);
            pulled.truncate(10_000);
            let fs = MockFs::default();
            fs.store
                .lock()
                .unwrap()
                .insert("/guest/some-file".to_string(), pulled);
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
                    match kind {
                        FrameKind::Ctrl => {
                            let msg: HostMsg = serde_json::from_slice(&payload).unwrap();
                            match msg {
                                HostMsg::Hello { token, .. } => {
                                    // A stale hello first — the host must
                                    // ignore it (wrong token).
                                    send(AgentMsg::Hello {
                                        proto_version: PROTO_VERSION - 1,
                                        agent_version: "stale".into(),
                                        os: "linux".into(),
                                        features: vec![],
                                        token: "not-your-token".into(),
                                        instance: Some("stale".into()),
                                    })
                                    .await;
                                    if let Some(proto_version) = version {
                                        send(AgentMsg::Hello {
                                            proto_version,
                                            agent_version: "0.1.0-mock".into(),
                                            os: "linux".into(),
                                            features: advertised.clone(),
                                            token,
                                            instance: Some("mock-1".into()),
                                        })
                                        .await;
                                    }
                                }
                                // `mock:restarted`: the agent that handshook
                                // was replaced, and its successor answers.
                                HostMsg::Ping => {
                                    let instance = if restarted { "mock-2" } else { "mock-1" };
                                    send(AgentMsg::Pong {
                                        instance: Some(instance.into()),
                                    })
                                    .await
                                }
                                HostMsg::OpenTerminal { id, command, .. } => {
                                    if command.as_deref() == Some(&["/no/shell".to_string()]) {
                                        send(AgentMsg::Error {
                                            id: Some(id),
                                            msg: "terminal: no shell found".into(),
                                        })
                                        .await;
                                    } else {
                                        terminals.push(id);
                                        send(AgentMsg::Opened { id }).await;
                                        send_data(id, b"prompt$ ".to_vec()).await;
                                    }
                                }
                                HostMsg::Resize { id, cols, rows } => {
                                    send_data(id, format!("resized:{cols}x{rows}").into_bytes())
                                        .await;
                                }
                                HostMsg::OpenExec {
                                    id,
                                    argv,
                                    logon,
                                    tree,
                                    ..
                                } => {
                                    send(AgentMsg::Opened { id }).await;
                                    // `mock:overrun`: a guest that ignores its
                                    // credit, sending past the window with
                                    // no grant and never ending the exec.
                                    if argv.first().is_some_and(|s| s == "mock:overrun") {
                                        let chunk = vec![7u8; 4096];
                                        let mut w = tx.lock().await;
                                        for _ in 0..FLOOD_BYTES / chunk.len() {
                                            let _ = w
                                                .write_all(&encode_frame(
                                                    FrameKind::Data,
                                                    id,
                                                    &chunk,
                                                ))
                                                .await;
                                        }
                                        continue;
                                    }
                                    // `mock:small-frames`,
                                    // `mock:mixed-frames` and
                                    // `mock:past-eof`: more frames than one
                                    // session queue holds, one byte each,
                                    // so far inside the window. The first
                                    // is all stdout (`s`). The second sends
                                    // stdout and stderr (`e`) in turn. Both
                                    // end as the agent's exec does. The
                                    // third is all stdout, and sends
                                    // payload behind its `Eof`.
                                    let small = argv.first().map(String::as_str);
                                    if let Some("mock:small-frames")
                                    | Some("mock:mixed-frames")
                                    | Some("mock:past-eof") = small
                                    {
                                        let mixed = small == Some("mock:mixed-frames");
                                        let mut w = tx.lock().await;
                                        for n in 0..SMALL_FRAMES {
                                            let frame = if mixed && n % 2 == 1 {
                                                encode_frame(FrameKind::DataErr, id, b"e")
                                            } else {
                                                encode_frame(FrameKind::Data, id, b"s")
                                            };
                                            let _ = w.write_all(&frame).await;
                                        }
                                        drop(w);
                                        send(AgentMsg::Eof { id }).await;
                                        if small == Some("mock:past-eof") {
                                            let _ = tx
                                                .lock()
                                                .await
                                                .write_all(&encode_frame(FrameKind::Data, id, b"s"))
                                                .await;
                                        } else {
                                            send(AgentMsg::Exited { id, code: 3 }).await;
                                        }
                                        continue;
                                    }
                                    // `mock:indexed-frames`: three full
                                    // frames, each filled with its index.
                                    // Every `window_adjust` the host then
                                    // sends for the channel is answered
                                    // with `granted:<bytes>` and the exit.
                                    if small == Some("mock:indexed-frames") {
                                        for n in 0..INDEXED_FRAMES {
                                            send_data(id, vec![n; MAX_PAYLOAD]).await;
                                        }
                                        indexed.push(id);
                                        continue;
                                    }
                                    // A command that never stops writing
                                    // and never exits: twice the collect
                                    // ceiling, so the mock itself is bounded.
                                    if argv.first().is_some_and(|s| s == "mock:flood") {
                                        let mut flood =
                                            (INITIAL_WINDOW, 2 * EXEC_OUTPUT_LIMIT as u64);
                                        pump_flood(&tx, id, &mut flood).await;
                                        floods.insert(id, flood);
                                        continue;
                                    }
                                    // Echo who the open said to run as, so a
                                    // test can assert the identity actually
                                    // reached the wire (PRD §19.2).
                                    let who = logon
                                        .map(|l| format!(" as:{}:{}", l.user, l.elevated))
                                        .unwrap_or_default();
                                    let tree = tree.map(|t| format!(" in:{t}")).unwrap_or_default();
                                    send_data(
                                        id,
                                        format!("ran:{}{who}{tree}", argv.join(" ")).into_bytes(),
                                    )
                                    .await;
                                    let _ = tx
                                        .lock()
                                        .await
                                        .write_all(&encode_frame(
                                            FrameKind::DataErr,
                                            id,
                                            b"warning-line",
                                        ))
                                        .await;
                                    send(AgentMsg::Exited { id, code: 42 }).await;
                                }
                                HostMsg::OpenFileOps { id, logon } => {
                                    files.insert(id, MockFiles::new(fs.clone(), logon));
                                    send(AgentMsg::Opened { id }).await;
                                }
                                // A watch: the root must exist, the channel
                                // nudges once, and each drain is answered
                                // with a batch (then a rescan).
                                HostMsg::OpenWatch { id, path, prune } => {
                                    if path.contains("vanished") {
                                        send(AgentMsg::Error {
                                            id: Some(id),
                                            msg: format!("watch root {path} is gone"),
                                        })
                                        .await;
                                    } else {
                                        assert_eq!(prune, vec!["node_modules".to_string()]);
                                        watches.insert(id, (path, RecordDecoder::new(), 0));
                                        send(AgentMsg::Opened { id }).await;
                                        send_data(id, encode_record(&WatchRecord::Dirty)).await;
                                    }
                                }
                                HostMsg::WindowAdjust { id, bytes } => {
                                    if let Some(flood) = floods.get_mut(&id) {
                                        flood.0 += bytes;
                                        pump_flood(&tx, id, flood).await;
                                    } else {
                                        out.grant(id, bytes).await;
                                    }
                                    if indexed.contains(&id) {
                                        send_data(id, format!("granted:{bytes}").into_bytes())
                                            .await;
                                        send(AgentMsg::Exited { id, code: 0 }).await;
                                    }
                                }
                                HostMsg::Close { id } => {
                                    floods.remove(&id);
                                    terminals.retain(|&channel| channel != id);
                                    files.remove(&id);
                                    watches.remove(&id);
                                }
                                // An idle first sample, then a busy one
                                // after the host has stopped waiting.
                                HostMsg::SubscribeMetrics { .. } => {
                                    send(AgentMsg::Metrics {
                                        cpu_pct: 0.0,
                                        mem_used: 100,
                                        mem_total: 200,
                                        disks: vec![],
                                    })
                                    .await;
                                    tokio::time::sleep(Duration::from_millis(300)).await;
                                    send(AgentMsg::Metrics {
                                        cpu_pct: 12.5,
                                        mem_used: 150,
                                        mem_total: 200,
                                        disks: vec![],
                                    })
                                    .await;
                                }
                                HostMsg::NetInfo => {
                                    send(AgentMsg::NetInfo {
                                        interfaces: vec![NetInterface {
                                            name: "eth0".into(),
                                            mac: Some("52:54:00:AA:BB:01".into()),
                                            ipv4: vec!["10.0.0.15".into()],
                                            ipv6: vec![],
                                        }],
                                    })
                                    .await;
                                }
                                // A tree named `<word>-<n>` has n live
                                // processes. An answer about some other
                                // tree goes first, which the host must not
                                // take for its own.
                                HostMsg::TreeStatus { tree } => {
                                    send(AgentMsg::TreeStatus {
                                        tree: "someone-else".into(),
                                        alive: 99,
                                    })
                                    .await;
                                    let alive = tree
                                        .rsplit('-')
                                        .next()
                                        .and_then(|n| n.parse().ok())
                                        .unwrap_or(0);
                                    send(AgentMsg::TreeStatus { tree, alive }).await;
                                }
                                HostMsg::OsInfo => {
                                    send(AgentMsg::OsInfo {
                                        info: OsInfo {
                                            id: "mocklinux".into(),
                                            name: "Mock Linux".into(),
                                            version: "1.0".into(),
                                            kernel: "6.0.0".into(),
                                            arch: "x86_64".into(),
                                            hostname: "mock0".into(),
                                        },
                                    })
                                    .await;
                                }
                                HostMsg::Shutdown { mode } => {
                                    send(AgentMsg::ShuttingDown { mode }).await;
                                }
                                // A guest clock an hour ahead of the host's.
                                HostMsg::GetTime => {
                                    send(AgentMsg::Time {
                                        unix_ms: MOCK_CLOCK_AHEAD_MS
                                            + std::time::SystemTime::now()
                                                .duration_since(std::time::UNIX_EPOCH)
                                                .unwrap()
                                                .as_millis()
                                                as i64,
                                    })
                                    .await;
                                }
                                // An empty password is refused; the console
                                // has whoever autologon names.
                                HostMsg::SetAutologon { logon } => {
                                    send(if logon.secret.is_empty() {
                                        AgentMsg::AutologonFailed {
                                            msg: "no password".into(),
                                        }
                                    } else {
                                        let changed = autologon.as_deref() != Some(&logon.user);
                                        autologon = Some(logon.user);
                                        AgentMsg::AutologonSet { changed }
                                    })
                                    .await;
                                }
                                HostMsg::ConsoleSession => {
                                    send(AgentMsg::ConsoleSession {
                                        user: autologon.as_ref().map(|u| format!(r"MOCK\{u}")),
                                    })
                                    .await;
                                }
                                // A clock before 2000 is refused, as a guest
                                // without the privilege would refuse any.
                                HostMsg::SetTime { unix_ms } => {
                                    send(if unix_ms < 946_684_800_000 {
                                        AgentMsg::TimeSetFailed {
                                            msg: "privilege not held".into(),
                                        }
                                    } else {
                                        AgentMsg::TimeSet
                                    })
                                    .await;
                                }
                                // What the agent does: with `clipboard_reply`
                                // every request is answered; without it a set
                                // is silent and a failure is a channel-less
                                // error the host cannot attribute.
                                HostMsg::SetClipboard { text } => match (desktop, replies) {
                                    (true, true) => {
                                        clip = text;
                                        send(AgentMsg::ClipboardSet).await;
                                    }
                                    (true, false) => clip = text,
                                    (false, true) => {
                                        send(AgentMsg::ClipboardFailed {
                                            msg: MOCK_NO_DESKTOP.into(),
                                        })
                                        .await
                                    }
                                    (false, false) => {
                                        send(AgentMsg::Error {
                                            id: None,
                                            msg: MOCK_NO_DESKTOP.into(),
                                        })
                                        .await
                                    }
                                },
                                HostMsg::GetClipboard => match (desktop, replies) {
                                    (true, _) => {
                                        send(AgentMsg::Clipboard { text: clip.clone() }).await
                                    }
                                    (false, true) => {
                                        send(AgentMsg::ClipboardFailed {
                                            msg: MOCK_NO_DESKTOP.into(),
                                        })
                                        .await
                                    }
                                    (false, false) => {
                                        send(AgentMsg::Error {
                                            id: None,
                                            msg: MOCK_NO_DESKTOP.into(),
                                        })
                                        .await
                                    }
                                },
                                _ => {}
                            }
                        }
                        FrameKind::Data => {
                            if let Some((root, decoder, drains)) = watches.get_mut(&channel) {
                                decoder.push(&payload);
                                while let Some(record) = decoder.next_record().unwrap() {
                                    assert_eq!(record, WatchRecord::Drain);
                                    *drains += 1;
                                    let answer = if *drains == 1 {
                                        // Big enough to span many frames, so
                                        // the host reassembles one record out
                                        // of the channel's byte stream.
                                        let mut entries = vec![StatRecord::tombstone("gone.txt")];
                                        entries.extend((0..3000).map(|i| StatRecord {
                                            path: format!("{root}/f{i}"),
                                            stat: Some(Stat {
                                                kind: EntryKind::File,
                                                size: i,
                                                mtime_ns: 1_700_000_000_000_000_000,
                                            }),
                                        }));
                                        WatchRecord::Batch { entries }
                                    } else {
                                        WatchRecord::Rescan
                                    };
                                    for chunk in encode_record(&answer).chunks(4096) {
                                        send_data(channel, chunk.to_vec()).await;
                                    }
                                }
                            } else if let Some(fs) = files.get_mut(&channel) {
                                // Credit back what was consumed, like the
                                // agent's own reader does: a transfer is
                                // many times the initial window, so a mock
                                // that never granted would simply stall.
                                send(AgentMsg::WindowAdjust {
                                    id: channel,
                                    bytes: payload.len() as u64,
                                })
                                .await;
                                // A file session: frame the requests out of
                                // the stream and answer each by its own id,
                                // deliberately in a shuffled order so the
                                // host cannot rely on the one it asked in.
                                for (response, bytes) in fs.serve(&payload) {
                                    if fs.slow {
                                        tokio::time::sleep(SLOW_REPLY).await;
                                    }
                                    for chunk in
                                        fileops::encode_record(&response, &bytes).chunks(4096)
                                    {
                                        send_data(channel, chunk.to_vec()).await;
                                    }
                                }
                                // The channel fails on the guest's side,
                                // behind whatever it had sent on it.
                                if let Some(msg) = fs.ended.take() {
                                    send(AgentMsg::Error {
                                        id: Some(channel),
                                        msg,
                                    })
                                    .await;
                                }
                            } else if payload == b"exit\r" || payload == b"exit 37\r" {
                                // The shell exits, as `exit` at a prompt does.
                                terminals.retain(|&id| id != channel);
                                send(AgentMsg::Exited {
                                    id: channel,
                                    code: if payload == b"exit\r" { 0 } else { 37 },
                                })
                                .await;
                            } else {
                                // Echo terminal.
                                send_data(channel, payload).await;
                            }
                        }
                        FrameKind::DataErr => {}
                    }
                }
            }
        });
        (dir, path)
    }

    /// The mock's guest→host data path: each channel starts with one window
    /// of credit, and a frame with no credit left waits, in order, for the
    /// host's `window_adjust`.
    struct MockOut {
        tx: Arc<Mutex<OwnedWriteHalf>>,
        channels: std::sync::Mutex<HashMap<u32, MockChannel>>,
    }

    struct MockChannel {
        credit: u64,
        waiting: std::collections::VecDeque<Vec<u8>>,
    }

    impl MockOut {
        async fn data(&self, id: u32, payload: Vec<u8>) {
            let ready = {
                let mut channels = self.channels.lock().unwrap();
                let ch = channels.entry(id).or_insert_with(|| MockChannel {
                    credit: INITIAL_WINDOW,
                    waiting: Default::default(),
                });
                if ch.waiting.is_empty() && ch.credit >= payload.len() as u64 {
                    ch.credit -= payload.len() as u64;
                    Some(payload)
                } else {
                    ch.waiting.push_back(payload);
                    None
                }
            };
            if let Some(payload) = ready {
                self.write(id, &payload).await;
            }
        }

        async fn grant(&self, id: u32, bytes: u64) {
            let ready: Vec<Vec<u8>> = {
                let mut channels = self.channels.lock().unwrap();
                let Some(ch) = channels.get_mut(&id) else {
                    return;
                };
                ch.credit += bytes;
                let mut ready = Vec::new();
                while let Some(len) = ch.waiting.front().map(|p| p.len() as u64)
                    && ch.credit >= len
                {
                    ch.credit -= len;
                    ready.extend(ch.waiting.pop_front());
                }
                ready
            };
            for payload in ready {
                self.write(id, &payload).await;
            }
        }

        async fn write(&self, id: u32, payload: &[u8]) {
            let frame = encode_frame(FrameKind::Data, id, payload);
            let _ = self.tx.lock().await.write_all(&frame).await;
        }
    }

    /// An in-memory guest filesystem behind one `fileops` channel: enough of
    /// the vocabulary for a transfer, and it answers a batch of requests in
    /// **reverse** order so a host that assumed replies come back in the
    /// order it asked would fail here rather than in a guest.
    struct MockFiles {
        fs: MockFs,
        handles: HashMap<u64, String>,
        /// A directory handle's remaining entries, served a slice at a time
        /// so a reader that stopped at the first reply would come up short.
        dir_handles: HashMap<u64, std::collections::VecDeque<DirEntry>>,
        /// Malicious directories that never send eof. The value selects
        /// empty non-progress pages rather than an endless stream of entries.
        endless_dirs: HashMap<u64, bool>,
        next_handle: u64,
        decoder: fileops::RecordDecoder,
        /// What the open said this session runs as, reportable through
        /// `realpath("/who")` — the mock's way of showing the identity
        /// actually reached the wire (§19.2).
        who: String,
        /// Pace every reply by [`SLOW_REPLY`]: a guest that is slow but
        /// moving, which the watchdog must never mistake for one that
        /// stopped.
        slow: bool,
        /// Bytes served so far from a file named `claims-everything`.
        endless_served: u64,
        /// Set by a request that makes the mock fail the channel once its
        /// replies are out: the reason the guest gives.
        ended: Option<String>,
    }

    /// The id of the reply the mock sends for a `stat` of a path named
    /// `answers-nobody`: one no call of the host waits for.
    const NOBODY_ID: u64 = 999_999;
    const NOBODY_ENDED: &str = "the mock ended the channel behind a reply to nobody";

    /// Where the mock ends a file named `claims-everything` by an error.
    const ENDLESS_STOP: u64 = 16 * 1024 * 1024;
    const ENDLESS_STOPPED: &str = "the mock stopped an endless file";

    /// The marker reply [`MockFiles::op`] hands back for a request the
    /// stalled peer never answers; `serve` drops it on the floor.
    const SWALLOWED: &str = "<swallowed>";

    /// How long the slow mock sits on each reply.
    const SLOW_REPLY: Duration = Duration::from_millis(40);

    /// The guest's filesystem, shared by every session on one connection —
    /// what one channel writes, the next can stat. Handles are deliberately
    /// *not* shared: they are scoped to their channel.
    #[derive(Clone, Default)]
    struct MockFs {
        store: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>>,
        dirs: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    }

    impl MockFiles {
        fn new(fs: MockFs, logon: Option<Logon>) -> MockFiles {
            MockFiles {
                fs,
                handles: HashMap::new(),
                dir_handles: HashMap::new(),
                endless_dirs: HashMap::new(),
                next_handle: 1,
                decoder: fileops::RecordDecoder::new(),
                who: logon
                    .map(|l| format!("as:{}:{}", l.user, l.elevated))
                    .unwrap_or_else(|| "as:agent".into()),
                slow: false,
                endless_served: 0,
                ended: None,
            }
        }

        fn serve(&mut self, bytes: &[u8]) -> Vec<(Response, Vec<u8>)> {
            self.decoder.push(bytes);
            let mut out = Vec::new();
            while let Some((request, payload)) = self
                .decoder
                .next_record::<Request>()
                .expect("framed request")
            {
                // A file named `slow` is served at a crawl: every reply is
                // paced, so a transfer into it moves but never fast.
                if let Op::Open { path, .. } = &request.op
                    && path.contains("slow")
                {
                    self.slow = true;
                }
                // A `stat` of a path named `answers-nobody` gets no answer:
                // a record with an id nobody waits for goes out in its
                // place, and then the guest fails the channel, so the host
                // has handled that record by the time its call returns.
                if let Op::Stat { path } = &request.op
                    && path.contains("answers-nobody")
                {
                    out.push((
                        Response {
                            id: NOBODY_ID,
                            reply: Reply::Ok,
                        },
                        Vec::new(),
                    ));
                    self.ended = Some(NOBODY_ENDED.into());
                    continue;
                }
                let (reply, bytes) = self.op(request.op, payload);
                // The one reply a stalled peer never sends.
                if matches!(&reply, Reply::Error { msg, .. } if msg == SWALLOWED) {
                    continue;
                }
                out.push((
                    Response {
                        id: request.id,
                        reply,
                    },
                    bytes,
                ));
            }
            out.reverse();
            out
        }

        fn op(&mut self, op: Op, payload: Vec<u8>) -> (Reply, Vec<u8>) {
            let missing = |path: &str| Reply::Error {
                code: ErrorCode::NoSuchFile,
                msg: format!("no such file: {path}"),
            };
            match op {
                Op::Open { path, flags, .. } => {
                    if flags.create {
                        // A push into a directory nobody made yet is the one
                        // failure the host recovers from.
                        if let Some(parent) = guest_parent(&path)
                            && !self.fs.dirs.lock().unwrap().contains(&parent)
                        {
                            return (missing(&parent), Vec::new());
                        }
                        self.fs
                            .store
                            .lock()
                            .unwrap()
                            .insert(path.clone(), Vec::new());
                    } else if !self.fs.store.lock().unwrap().contains_key(&path) {
                        return (missing(&path), Vec::new());
                    }
                    let handle = self.next_handle;
                    self.next_handle += 1;
                    self.handles.insert(handle, path);
                    (Reply::Handle { handle }, Vec::new())
                }
                Op::Write { handle, offset } => {
                    let Some(path) = self.handles.get(&handle).cloned() else {
                        return (
                            Reply::Error {
                                code: ErrorCode::BadHandle,
                                msg: "no such handle".into(),
                            },
                            Vec::new(),
                        );
                    };
                    // A stalled peer: the first chunk of a file named for
                    // it is acknowledged and every later one vanishes, as a
                    // frame dropped on a port reset does — bytes were
                    // acknowledged, then nothing, with no error anywhere.
                    if path.contains("stalls") && offset > 0 {
                        return (
                            Reply::Error {
                                code: ErrorCode::Failure,
                                msg: SWALLOWED.into(),
                            },
                            Vec::new(),
                        );
                    }
                    let mut store = self.fs.store.lock().unwrap();
                    let file = store.entry(path).or_default();
                    let end = offset as usize + payload.len();
                    if file.len() < end {
                        file.resize(end, 0);
                    }
                    file[offset as usize..end].copy_from_slice(&payload);
                    (Reply::Ok, Vec::new())
                }
                Op::Read {
                    handle,
                    offset,
                    len,
                } => {
                    // A file named `claims-everything` never ends: every
                    // read is a full one, at any offset. The mock stops it
                    // by an error of its own after `ENDLESS_STOP` bytes, so
                    // a host that believes it cannot fill the test host.
                    if self
                        .handles
                        .get(&handle)
                        .is_some_and(|p| p.contains("claims-everything"))
                    {
                        self.endless_served += len as u64;
                        if self.endless_served > ENDLESS_STOP {
                            return (
                                Reply::Error {
                                    code: ErrorCode::Failure,
                                    msg: ENDLESS_STOPPED.into(),
                                },
                                Vec::new(),
                            );
                        }
                        return (Reply::Data, vec![9; len as usize]);
                    }
                    let store = self.fs.store.lock().unwrap();
                    let Some(file) = self.handles.get(&handle).and_then(|p| store.get(p)) else {
                        return (
                            Reply::Error {
                                code: ErrorCode::BadHandle,
                                msg: "no such handle".into(),
                            },
                            Vec::new(),
                        );
                    };
                    let from = (offset as usize).min(file.len());
                    let to = (from + len as usize).min(file.len());
                    (Reply::Data, file[from..to].to_vec())
                }
                Op::Close { handle } => {
                    self.handles.remove(&handle);
                    self.dir_handles.remove(&handle);
                    self.endless_dirs.remove(&handle);
                    (Reply::Ok, Vec::new())
                }
                Op::OpenDir { path } => {
                    if !self.fs.dirs.lock().unwrap().contains(&path) {
                        return (missing(&path), Vec::new());
                    }
                    let mut entries: Vec<DirEntry> = Vec::new();
                    let under = |child: &String| {
                        child.rsplit_once('/').map(|(dir, name)| {
                            (dir == path.trim_end_matches('/'), name.to_string())
                        })
                    };
                    for (child, bytes) in self.fs.store.lock().unwrap().iter() {
                        if let Some((true, name)) = under(child) {
                            entries.push(DirEntry {
                                name,
                                attrs: Attrs {
                                    kind: EntryKind::File,
                                    size: bytes.len() as u64,
                                    mtime_ns: 1_700_000_000_000_000_000,
                                    atime_ns: 1_700_000_000_000_000_000,
                                    mode: Some(0o644),
                                },
                            });
                        }
                    }
                    for child in self.fs.dirs.lock().unwrap().iter() {
                        if let Some((true, name)) = under(child) {
                            entries.push(DirEntry {
                                name,
                                attrs: Attrs {
                                    kind: EntryKind::Dir,
                                    size: 0,
                                    mtime_ns: 0,
                                    atime_ns: 0,
                                    mode: Some(0o755),
                                },
                            });
                        }
                    }
                    entries.sort_by(|a, b| a.name.cmp(&b.name));
                    let handle = self.next_handle;
                    self.next_handle += 1;
                    if path == "/guest/never-eof" || path == "/guest/never-eof-empty" {
                        self.endless_dirs.insert(handle, path.ends_with("empty"));
                    }
                    self.dir_handles.insert(handle, entries.into());
                    (Reply::Handle { handle }, Vec::new())
                }
                Op::ReadDir { handle } => {
                    if let Some(empty) = self.endless_dirs.get(&handle) {
                        let entries = if *empty {
                            Vec::new()
                        } else {
                            vec![
                                DirEntry {
                                    name: "entry".into(),
                                    attrs: Attrs {
                                        kind: EntryKind::File,
                                        size: 0,
                                        mtime_ns: 0,
                                        atime_ns: 0,
                                        mode: None
                                    },
                                };
                                fileops::READDIR_CHUNK
                            ]
                        };
                        return (
                            Reply::Entries {
                                entries,
                                eof: false,
                            },
                            Vec::new(),
                        );
                    }
                    let Some(left) = self.dir_handles.get_mut(&handle) else {
                        return (
                            Reply::Error {
                                code: ErrorCode::BadHandle,
                                msg: "no such directory handle".into(),
                            },
                            Vec::new(),
                        );
                    };
                    // One entry a slice: a client that read only the first
                    // reply would see a directory with one thing in it.
                    let entries: Vec<DirEntry> = left.pop_front().into_iter().collect();
                    (
                        Reply::Entries {
                            eof: left.is_empty(),
                            entries,
                        },
                        Vec::new(),
                    )
                }
                Op::Stat { path } | Op::Lstat { path } => {
                    match self.fs.store.lock().unwrap().get(&path) {
                        Some(file) => (
                            Reply::Attrs {
                                attrs: Attrs {
                                    kind: EntryKind::File,
                                    // A path named `shrinking` reports a size
                                    // the file does not have — what a file
                                    // truncated between the stat and the
                                    // reads looks like to a puller.
                                    size: if path.contains("claims-everything") {
                                        u64::MAX
                                    } else if path.contains("growing-hostile") {
                                        0
                                    } else if path.contains("shrinking") {
                                        file.len() as u64 + (1 << 20)
                                    } else {
                                        file.len() as u64
                                    },
                                    mtime_ns: 1_700_000_000_000_000_000,
                                    atime_ns: 1_700_000_000_000_000_000,
                                    mode: Some(match path.as_str() {
                                        "/world-writable" => 0o777,
                                        "/no-access" => 0,
                                        _ => 0o644,
                                    }),
                                },
                            },
                            Vec::new(),
                        ),
                        None if self.fs.dirs.lock().unwrap().contains(&path) => (
                            Reply::Attrs {
                                attrs: Attrs {
                                    kind: EntryKind::Dir,
                                    size: 0,
                                    mtime_ns: 0,
                                    atime_ns: 0,
                                    mode: Some(0o755),
                                },
                            },
                            Vec::new(),
                        ),
                        None => (missing(&path), Vec::new()),
                    }
                }
                Op::Mkdir { path, .. } => {
                    if !self.fs.dirs.lock().unwrap().insert(path.clone()) {
                        return (
                            Reply::Error {
                                code: ErrorCode::AlreadyExists,
                                msg: format!("already exists: {path}"),
                            },
                            Vec::new(),
                        );
                    }
                    (Reply::Ok, Vec::new())
                }
                Op::Digest { path, .. } => match self.fs.store.lock().unwrap().get(&path) {
                    Some(file) => {
                        use sha2::{Digest, Sha256};
                        (
                            Reply::Digest {
                                sha256: hex::encode(Sha256::digest(file)),
                                len: file.len() as u64,
                            },
                            Vec::new(),
                        )
                    }
                    None => (missing(&path), Vec::new()),
                },
                Op::Realpath { path } if path == "/who" => (
                    Reply::Name {
                        path: self.who.clone(),
                    },
                    Vec::new(),
                ),
                other => (
                    Reply::Error {
                        code: ErrorCode::Unsupported,
                        msg: format!("the mock does not serve {other:?}"),
                    },
                    Vec::new(),
                ),
            }
        }
    }

    /// QEMU's `server=on` chardev serves one client at a time: the next
    /// connect only proceeds once the previous socket fully closes. Both
    /// dropping the last handle and an explicit shutdown must free the slot
    /// (the reader task must not keep the read half alive) — this is the
    /// snapshot-restore reconnect path.
    #[tokio::test]
    async fn dropped_and_shutdown_handles_free_the_one_client_slot() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&path).expect("bind");
        tokio::spawn(async move {
            // Serve clients strictly sequentially, like QEMU.
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut dec = FrameDecoder::new();
                let mut buf = [0u8; 4096];
                'client: loop {
                    let n = match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break 'client,
                        Ok(n) => n,
                    };
                    dec.push(&buf[..n]);
                    while let Some(f) = dec.next_frame() {
                        if f.kind != FrameKind::Ctrl {
                            continue;
                        }
                        if let Ok(HostMsg::Hello { token, .. }) =
                            serde_json::from_slice::<HostMsg>(&f.payload)
                        {
                            let reply = encode_ctrl(&AgentMsg::Hello {
                                proto_version: PROTO_VERSION,
                                agent_version: "seq-mock".into(),
                                os: "linux".into(),
                                features: vec![],
                                token,
                                instance: None,
                            })
                            .unwrap();
                            let _ = stream.write_all(&reply).await;
                        }
                    }
                }
            }
        });

        // First connection handshakes, then is dropped.
        let first = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        drop(first);
        // Second connect must not hang in the backlog behind the first.
        let second = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        // Explicit shutdown (the restore path) frees the slot too, even
        // with a session-held clone still alive.
        let keep_alive = second.clone();
        second.shutdown().await;
        drop(second);
        let third = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        assert_eq!(third.info().agent_version, "seq-mock");
        drop(keep_alive);
    }

    /// A handshaken connection to a mock agent that answers the hello, then
    /// never reads again (QEMU with a guest that has no receive buffers
    /// free), and that agent's end of the socket.
    async fn deaf_agent() -> (
        tempfile::TempDir,
        AgentHandle,
        std::os::unix::net::UnixStream,
    ) {
        use std::io::{Read as _, Write as _};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("agent.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut dec = FrameDecoder::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).expect("read");
                assert!(n > 0, "the host hung up before its hello");
                dec.push(&buf[..n]);
                while let Some(f) = dec.next_frame() {
                    if let Ok(HostMsg::Hello { token, .. }) =
                        serde_json::from_slice::<HostMsg>(&f.payload)
                    {
                        let reply = encode_ctrl(&AgentMsg::Hello {
                            proto_version: PROTO_VERSION,
                            agent_version: "deaf-mock".into(),
                            os: "linux".into(),
                            features: vec![],
                            token,
                            instance: None,
                        })
                        .unwrap();
                        stream.write_all(&reply).expect("hello");
                        return stream;
                    }
                }
            }
        });
        let handle = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let peer = tokio::task::spawn_blocking(move || server.join().expect("server"))
            .await
            .expect("join");
        (dir, handle, peer)
    }

    async fn next_msg(peer: &mut UnixStream, decoder: &mut FrameDecoder) -> HostMsg {
        loop {
            if let Some(frame) = decoder.next_frame() {
                return serde_json::from_slice(&frame.payload).unwrap();
            }
            let mut buf = [0; 4096];
            let n = peer.read(&mut buf).await.unwrap();
            assert!(n > 0, "host closed the connection");
            decoder.push(&buf[..n]);
        }
    }

    #[tokio::test]
    async fn exec_timeout_queues_close_behind_another_session() {
        let (_dir, handle, peer) = deaf_agent().await;
        peer.set_nonblocking(true).unwrap();
        let mut peer = UnixStream::from_std(peer).unwrap();
        let mut decoder = FrameDecoder::new();
        let (other, ()) = tokio::join!(
            handle.open_exec(vec!["other".into()], vec![], None, None),
            async {
                let HostMsg::OpenExec { id, .. } = next_msg(&mut peer, &mut decoder).await else {
                    panic!("expected the other session to open");
                };
                peer.write_all(&encode_ctrl(&AgentMsg::Opened { id }).unwrap())
                    .await
                    .unwrap();
            }
        );
        let mut other = other.unwrap();

        let exec_handle = handle.clone();
        let exec = tokio::spawn(async move {
            exec_handle
                .exec(
                    vec!["silent".into()],
                    vec![],
                    None,
                    None,
                    Duration::ZERO,
                    None,
                )
                .await
        });
        let HostMsg::OpenExec { id, .. } = next_msg(&mut peer, &mut decoder).await else {
            panic!("expected the silent exec to open");
        };
        let other_handle = other.handle.clone();
        let (release, released) = tokio::sync::oneshot::channel();
        let (locked, acquired) = tokio::sync::oneshot::channel();
        let holder = tokio::spawn(async move {
            let _guard = other_handle.inner.writer.lock().await;
            locked.send(()).unwrap();
            released.await.unwrap();
        });
        acquired.await.unwrap();
        peer.write_all(&encode_ctrl(&AgentMsg::Opened { id }).unwrap())
            .await
            .unwrap();
        let error = tokio::time::timeout(Duration::from_secs(3), exec)
            .await
            .expect("exec timeout waited for the writer")
            .unwrap()
            .expect_err("silent exec should time out");
        assert!(matches!(
            error.downcast_ref::<AgentChannelInterrupted>(),
            Some(AgentChannelInterrupted::ExecTimedOut { .. })
        ));
        assert!(handle.is_open());

        release.send(()).unwrap();
        holder.await.unwrap();
        handle.send_msg(&HostMsg::Ping).await.unwrap();
        let mut msg = next_msg(&mut peer, &mut decoder).await;
        if matches!(msg, HostMsg::Eof { id: eof } if eof == id) {
            msg = next_msg(&mut peer, &mut decoder).await;
        }
        assert!(matches!(msg, HostMsg::Close { id: closed } if closed == id));
        peer.write_all(&encode_frame(FrameKind::Data, other.id, b"still open"))
            .await
            .unwrap();
        assert!(
            matches!(other.recv().await, Some(SessionEvent::Data(bytes)) if bytes == b"still open")
        );
    }

    /// QEMU reads the agent socket only while the guest has receive buffers
    /// free, so it can miss an EOF in the stream for as long as the guest is
    /// stuck — and with it the end of its one client. A shutdown must
    /// therefore hang up, which QEMU sees without reading, also while a
    /// session still holds a clone of the handle (VML-106).
    #[tokio::test]
    async fn shutdown_hangs_up_on_a_peer_that_does_not_read() {
        use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
        use std::os::fd::AsFd as _;

        let (_dir, handle, peer) = deaf_agent().await;
        let session_clone = handle.clone();
        handle.shutdown().await;

        let mut fds = [PollFd::new(peer.as_fd(), PollFlags::POLLIN)];
        poll(&mut fds, PollTimeout::from(2000u16)).expect("poll");
        let revents = fds[0].revents().unwrap_or(PollFlags::empty());
        assert!(
            revents.contains(PollFlags::POLLHUP),
            "the peer sees no hangup, only {revents:?}: QEMU would keep the client slot"
        );
        drop(session_clone);
    }

    /// A write of ours blocked on a socket the agent side no longer drains
    /// fails at the shutdown, and the writer lock it held is free again: a
    /// shutdown never waits on, nor leaves behind, a stuck write (VML-106).
    #[tokio::test]
    async fn shutdown_fails_a_write_blocked_on_a_full_socket() {
        let (_dir, handle, peer) = deaf_agent().await;
        let writer = handle.clone();
        let blocked = tokio::spawn(async move {
            let chunk = vec![0u8; 16 * 1024];
            loop {
                if let Err(e) = writer.send_data(1, &chunk).await {
                    return e;
                }
            }
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!blocked.is_finished(), "the socket never filled up");
        tokio::time::timeout(Duration::from_secs(1), handle.shutdown())
            .await
            .expect("the shutdown waited on the blocked write");
        tokio::time::timeout(Duration::from_secs(2), blocked)
            .await
            .expect("the blocked write outlived the shutdown")
            .expect("task");
        let after = tokio::time::timeout(Duration::from_secs(1), handle.send_msg(&HostMsg::Ping))
            .await
            .expect("the writer lock is still held");
        assert!(
            after.is_err(),
            "a write on a shut-down connection succeeded"
        );
        assert!(!handle.is_open());
        drop(peer);
    }

    /// A ping on a connection that is shut down meanwhile ends at once rather
    /// than at its timeout.
    #[tokio::test]
    async fn a_ping_ends_when_its_connection_is_shut_down() {
        let (_dir, handle, peer) = deaf_agent().await;
        let pinger = handle.clone();
        let ping = tokio::spawn(async move { pinger.ping_outcome(Duration::from_secs(60)).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!ping.is_finished(), "a deaf agent answered");
        handle.shutdown().await;
        let outcome = tokio::time::timeout(Duration::from_secs(1), ping)
            .await
            .expect("the ping outlived the shutdown")
            .expect("task");
        assert_eq!(outcome, Pong::Silent);
        drop(peer);
    }

    #[tokio::test]
    async fn oversized_control_requests_leave_the_connection_usable() {
        let (_dir, path) = mock_agent_with(
            true,
            vec!["clipboard".into(), "clipboard_reply".into(), "exec".into()],
        )
        .await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let error = agent
            .set_clipboard("x".repeat(300_000), HANDSHAKE)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("maximum is 65536 bytes"));
        let error = agent
            .open_exec(vec!["x".repeat(300_000)], vec![], None, None)
            .await
            .err()
            .expect("oversized open must fail");
        assert!(error.to_string().contains("maximum is 65536 bytes"));
        assert!(agent.inner.sessions.lock().await.is_empty());
        assert!(agent.inner.open_waiters.lock().unwrap().is_empty());
        assert!(agent.ping(HANDSHAKE).await);
    }

    #[tokio::test]
    async fn handshake_reports_info_and_ignores_stale_hello() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let info = agent.info();
        assert_eq!(info.agent_version, "0.1.0-mock");
        assert_eq!(info.os, "linux");
        assert!(agent.has_feature("terminal"));
        assert!(!agent.has_feature("clipboard"));
        assert!(agent.ping(Duration::from_secs(5)).await);
    }

    /// The agent in the guest restarted under a live connection: its
    /// successor answers the ping, but as another instance, so the handle
    /// that handshook the first one reports itself spent.
    #[tokio::test]
    async fn a_ping_answered_by_a_restarted_agent_fails() {
        let (_dir, path) = mock_agent_with(true, vec!["mock:restarted".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        assert_eq!(agent.info().instance.as_deref(), Some("mock-1"));
        assert!(!agent.ping(Duration::from_secs(5)).await);
    }

    #[tokio::test]
    async fn handshake_times_out_when_nothing_answers() {
        let (_dir, path) = mock_agent(false).await;
        let Err(err) = AgentHandle::connect(&path, Duration::from_millis(300)).await else {
            panic!("expected handshake timeout");
        };
        assert!(err.to_string().contains("no vmlab-agent answered"), "{err}");
    }

    #[tokio::test]
    async fn a_version_mismatch_is_named_in_the_error() {
        let guest_version = PROTO_VERSION - 1;
        let (_dir, path) = mock_agent_with_version(Some(guest_version), vec![]).await;
        let Err(err) = AgentHandle::connect(&path, HANDSHAKE).await else {
            panic!("expected the incompatible agent to be refused");
        };
        let error = err.to_string();
        assert!(
            error.contains(&format!("agent speaks proto v{guest_version}")),
            "{error}"
        );
        assert!(
            error.contains(&format!("host expects v{PROTO_VERSION}")),
            "{error}"
        );
    }

    #[tokio::test]
    async fn legacy_serial_sends_nothing_until_guest_announces() {
        let (_mock_dir, mock_path) = mock_agent(true).await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let guest = tokio::spawn(async move {
            // Repeated probes of a silent guest must not queue mouse IDs.
            for _ in 0..2 {
                let (mut port, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                port.read_to_end(&mut bytes).await.unwrap();
                assert!(bytes.is_empty(), "host queued bytes before guest spoke");
            }
            let (mut port, _) = listener.accept().await.unwrap();
            port.write_all(b"Booting from disk\r\n").await.unwrap();
            let mut byte = [0];
            assert!(
                tokio::time::timeout(Duration::from_millis(100), port.read(&mut byte))
                    .await
                    .is_err()
            );
            port.write_all(b"Starting agent\r\n\0").await.unwrap();
            let mut agent = UnixStream::connect(mock_path).await.unwrap();
            tokio::io::copy_bidirectional(&mut port, &mut agent)
                .await
                .unwrap();
        });
        let greeting = Greeting::GuestFirst { fallback: false };
        for _ in 0..2 {
            assert!(
                AgentHandle::connect_serial(&path, Duration::from_millis(100), greeting)
                    .await
                    .is_err()
            );
        }
        let agent = AgentHandle::connect_serial(&path, HANDSHAKE, greeting)
            .await
            .unwrap();
        assert_eq!(agent.info().os, "linux");
        assert!(agent.ping(HANDSHAKE).await);
        agent.shutdown().await;
        guest.await.unwrap();
    }

    #[tokio::test]
    async fn legacy_serial_falls_back_to_a_hello_for_an_agent_that_never_speaks() {
        // The mock is an old agent: silent until the host's hello.
        let (_mock_dir, mock_path) = mock_agent(true).await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let wait = Duration::from_millis(300);
        let guest = tokio::spawn(async move {
            let (mut port, _) = listener.accept().await.unwrap();
            let opened = tokio::time::Instant::now();
            let mut first = [0];
            port.read_exact(&mut first).await.unwrap();
            // Accepting lags the host's clock start by a little.
            assert!(
                opened.elapsed() >= wait - Duration::from_millis(50),
                "host sent a byte {:?} after connecting, before its guest-first wait",
                opened.elapsed()
            );
            let mut agent = UnixStream::connect(mock_path).await.unwrap();
            agent.write_all(&first).await.unwrap();
            tokio::io::copy_bidirectional(&mut port, &mut agent)
                .await
                .unwrap();
        });
        let greeting = Greeting::GuestFirst { fallback: true };
        let agent = AgentHandle::connect_serial(&path, wait, greeting)
            .await
            .unwrap();
        assert_eq!(agent.info().os, "linux");
        assert!(agent.ping(HANDSHAKE).await);
        agent.shutdown().await;
        guest.await.unwrap();
    }

    /// The whole path on a socket (#678): a silent guest on ISA serial reads
    /// no byte from an unarmed slot's connect or probe, and an old agent
    /// that never speaks first is found by a slot armed for an expected
    /// agent once the boot delay has passed.
    #[tokio::test]
    async fn a_silent_serial_guest_reads_nothing_until_an_agent_is_expected() {
        use super::super::machine::{AgentSlot, LEGACY_HELLO_BOOT_DELAY, LEGACY_HELLO_TRIES};
        use crate::profiles::AgentTransport;
        let (_mock_dir, mock_path) = mock_agent(true).await;
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("serial.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        // The guest's COM1: counts what the host sends, and from the first
        // host byte on is an old agent, silent until the host's hello.
        let (seen_tx, seen) = tokio::sync::watch::channel(0usize);
        tokio::spawn(async move {
            loop {
                let (mut port, _) = listener.accept().await.unwrap();
                let mut first = [0];
                if port.read_exact(&mut first).await.is_err() {
                    continue; // the host hung up having sent nothing
                }
                seen_tx.send_modify(|n| *n += 1);
                let mut agent = UnixStream::connect(&mock_path).await.unwrap();
                agent.write_all(&first).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut port, &mut agent).await;
            }
        });

        let slot = AgentSlot::for_transport(AgentTransport::IsaSerial);
        assert!(!slot.probe(&sock).await);
        slot.arm_fallback_hello(false);
        assert!(!slot.probe(&sock).await);
        assert!(slot.connect("m1", &sock, "hint").await.is_err());
        // Armed for an expected agent, but the boot is too young.
        slot.arm_fallback_hello(true);
        assert!(!slot.probe(&sock).await);
        assert_eq!(*seen.borrow(), 0, "the host wrote into a silent COM1");

        slot.arm_fallback_hello_since(std::time::Instant::now() - LEGACY_HELLO_BOOT_DELAY);
        assert!(slot.probe(&sock).await, "the old agent got no hello");
        assert_eq!(*seen.borrow(), 1);
        assert_eq!(
            slot.fallback_hellos_left(),
            LEGACY_HELLO_TRIES,
            "an agent that answered the hello gets a fresh budget"
        );
    }

    #[tokio::test]
    async fn terminal_echoes_and_resizes() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let mut session = agent
            .open_terminal(80, 24, None, vec![], None)
            .await
            .unwrap();
        match session.recv().await.unwrap() {
            SessionEvent::Data(b) => assert_eq!(b, b"prompt$ "),
            other => panic!("expected prompt, got {other:?}"),
        }
        session.send(b"ls\r").await.unwrap();
        match session.recv().await.unwrap() {
            SessionEvent::Data(b) => assert_eq!(b, b"ls\r"),
            other => panic!("expected echo, got {other:?}"),
        }
        agent.resize(session.id, 132, 43).await.unwrap();
        match session.recv().await.unwrap() {
            SessionEvent::Data(b) => assert_eq!(b, b"resized:132x43"),
            other => panic!("expected resize marker, got {other:?}"),
        }
        session.close().await;
    }

    #[tokio::test]
    async fn terminal_open_failure_is_an_error() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let Err(err) = agent
            .open_terminal(80, 24, Some(vec!["/no/shell".into()]), vec![], None)
            .await
        else {
            panic!("expected open failure");
        };
        assert!(err.to_string().contains("no shell found"), "{err}");
    }

    /// PRD §19.5: identity rides per-open and self-contained — the host puts
    /// the whole triple on every open rather than handing out a handshake id,
    /// so a re-handshake after a snapshot restore costs nothing.
    #[tokio::test]
    async fn an_open_carries_the_whole_logon_not_a_handle() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let out = agent
            .exec(
                vec!["whoami".into()],
                vec![],
                None,
                None,
                Duration::from_secs(5),
                Some(Logon {
                    user: r"PROBE\dev".into(),
                    secret: "vmlab123!".into(),
                    elevated: true,
                }),
            )
            .await
            .unwrap();
        assert_eq!(out.stdout, br"ran:whoami as:PROBE\dev:true");
    }

    #[tokio::test]
    async fn live_exec_output_waits_only_for_the_rest_of_a_split_character() {
        let (stream, mut rx) = crate::proto::server::Streamer::test_channel();
        let mut output = LiveOutput::default();
        output.send(&stream, "stdout", b"a\xc3").await;
        output.send(&stream, "stdout", "aé".as_bytes()).await;
        for expected in ["stdout:0:a", "stdout:1:é"] {
            let crate::proto::Message::Stream { chunk, .. } = rx.try_recv().unwrap() else {
                panic!("expected output before exit");
            };
            assert_eq!(chunk, expected);
        }
    }

    #[tokio::test]
    async fn exec_collects_streams_and_exit_code() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let out = agent
            .exec(
                vec!["echo".into(), "hi".into()],
                vec![],
                None,
                None,
                Duration::from_secs(5),
                None,
            )
            .await
            .unwrap();
        assert_eq!(out.exit_code, 42);
        assert_eq!(out.stdout, b"ran:echo hi");
        assert_eq!(out.stderr, b"warning-line");
    }

    /// A command that writes without end (`cat /dev/zero`, or a guest that
    /// turned hostile answering a probe) must not grow the lab daemon until
    /// the timeout: the collect stops at its ceiling and says so.
    #[tokio::test]
    async fn a_collected_exec_refuses_output_past_its_ceiling() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let timeout = Duration::from_secs(20);
        let before = tokio::time::Instant::now();
        let err = agent
            .exec(vec!["mock:flood".into()], vec![], None, None, timeout, None)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("more than 64 MiB of output"),
            "the error names the limit: {err}"
        );
        assert!(before.elapsed() < timeout, "it must not run to the timeout");
        // The channel was closed, so the connection still serves the next
        // exec.
        let out = agent
            .exec(
                vec!["echo".into()],
                vec![],
                None,
                None,
                Duration::from_secs(5),
                None,
            )
            .await
            .unwrap();
        assert_eq!(out.stdout, b"ran:echo");
    }

    #[tokio::test]
    async fn push_and_pull_verify_digests() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();

        let local = work.path().join("upload.bin");
        let payload: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&local, &payload).unwrap();
        let (sha, len) = agent
            .push_file(&local, "/guest/upload.bin", None)
            .await
            .unwrap();
        assert_eq!(len, payload.len() as u64);
        use sha2::{Digest, Sha256};
        assert_eq!(sha, hex::encode(Sha256::digest(&payload)));

        let dest = work.path().join("download.bin");
        let (_sha, len) = agent.pull_file("/guest/some-file", &dest).await.unwrap();
        assert_eq!(len, 10_000);
        assert_eq!(std::fs::read(&dest).unwrap().len(), 10_000);
    }

    /// A guest that stops answering mid-transfer — a frame dropped on a port
    /// reset, a session gone on its side — fails the push within the
    /// watchdog's budget, naming the file and the request it was waiting
    /// on, instead of waiting forever. The whole channel is spent with it:
    /// the next call on it fails at once with the same reason.
    #[tokio::test]
    async fn a_stalled_peer_fails_the_push_with_the_watchdog_error_not_a_hang() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        ops.set_stall_timeout(Duration::from_millis(300));
        let work = tempfile::tempdir().unwrap();
        let local = work.path().join("driver.sys");
        std::fs::write(&local, vec![7u8; 4 * TRANSFER_CHUNK]).unwrap();

        let outcome = tokio::time::timeout(
            Duration::from_secs(10),
            ops.push(&local, "/guest/driver/stalls.sys", None),
        )
        .await
        .expect("the push returned instead of hanging");
        let err = format!("{:#}", outcome.unwrap_err());
        assert!(err.contains("push /guest/driver/stalls.sys"), "{err}");
        assert!(err.contains("answered nothing for 300ms"), "{err}");
        assert!(err.contains("the write at offset"), "{err}");

        let next = format!("{:#}", ops.stat("/guest/some-file").await.unwrap_err());
        assert!(next.contains("answered nothing"), "{next}");
    }

    /// Only a record that answers a waiting call is progress (review
    /// guest-agents F15): a record with an id nobody waits for leaves the
    /// watchdog's clock where it was, so a guest cannot hold every call on
    /// the channel open by sending such records. The mock sends one in place
    /// of the answer and then fails the channel, which orders the host's
    /// handling of that record before the call's return.
    #[tokio::test]
    async fn replies_to_nobody_do_not_renew_the_watchdog() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        ops.stat("/guest/some-file").await.unwrap();
        let answered = ops.inner.last_reply();

        let err = format!("{:#}", ops.stat("/guest/answers-nobody").await.unwrap_err());
        assert!(err.contains(NOBODY_ENDED), "{err}");
        assert_eq!(
            ops.inner.last_reply(),
            answered,
            "a record that answered no call counted as progress"
        );
    }

    /// The watchdog measures silence, not elapsed time: a transfer that is
    /// slow but moving renews it with every reply, so a push that takes
    /// many budgets end to end still lands intact.
    #[tokio::test]
    async fn a_slow_but_moving_transfer_never_trips_the_watchdog() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        ops.set_stall_timeout(Duration::from_millis(150));
        let work = tempfile::tempdir().unwrap();
        let local = work.path().join("big.dll");
        let payload: Vec<u8> = (0..12 * TRANSFER_CHUNK).map(|i| (i % 253) as u8).collect();
        std::fs::write(&local, &payload).unwrap();

        let started = tokio::time::Instant::now();
        let (sha, len) = ops.push(&local, "/guest/slow.dll", None).await.unwrap();
        assert!(
            started.elapsed() > Duration::from_millis(300),
            "the mock was meant to be slow"
        );
        assert_eq!(len, payload.len() as u64);
        use sha2::{Digest, Sha256};
        assert_eq!(sha, hex::encode(Sha256::digest(&payload)));
    }

    /// A digest is one request the guest answers only once it has read the
    /// whole file, so its budget grows with the file: a 20 MB driver gets
    /// ten seconds more, a gigabyte over eight minutes, and an empty file
    /// nothing beyond the channel's own budget.
    #[test]
    fn a_digests_budget_grows_with_the_file() {
        let stall = Duration::from_secs(60);
        assert_eq!(digest_budget(stall, 0), Duration::from_secs(60));
        assert_eq!(
            digest_budget(stall, 20 * 1024 * 1024),
            Duration::from_secs(70)
        );
        assert_eq!(
            digest_budget(stall, 1024 * 1024 * 1024),
            Duration::from_secs(60 + 512)
        );
    }

    /// The workspace syncer's guest→host transfer: the same verified pull,
    /// on the session that decided to run it rather than on one of its own.
    #[tokio::test]
    async fn a_session_pulls_a_guest_file_onto_the_host() {
        let (_dir, path) = mock_agent(true).await;
        let work = tempfile::tempdir().unwrap();
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();

        let dest = work.path().join("from-guest.bin");
        let (sha, len) = ops.pull_to("/guest/some-file", &dest, 0o600).await.unwrap();
        assert_eq!(len, 10_000);
        let landed = std::fs::read(&dest).unwrap();
        assert_eq!(landed.len(), 10_000);
        use sha2::{Digest, Sha256};
        assert_eq!(sha, hex::encode(Sha256::digest(&landed)));
    }

    #[tokio::test]
    async fn workspace_pull_applies_host_permissions_at_creation() {
        use crate::labd::workspace::guest::GuestFs;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let (_dir, path) = mock_agent(true).await;
        let work = tempfile::tempdir().unwrap();
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        let source = work.path().join("source");
        std::fs::write(&source, b"data").unwrap();
        for (remote, mode) in [("/world-writable", 0o755), ("/no-access", 0o600)] {
            ops.push(&source, remote, None).await.unwrap();
            let dest = work.path().join(&remote[1..]);
            GuestFs::pull(&ops, remote, &dest).await.unwrap();
            // Compare with the same host's umask without changing it for other tests.
            let reference = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(dest.with_extension("reference"))
                .unwrap();
            assert_eq!(
                std::fs::metadata(&dest).unwrap().permissions().mode(),
                reference.metadata().unwrap().permissions().mode()
            );
            assert_eq!(std::fs::read(dest).unwrap(), b"data");
        }
    }

    #[tokio::test]
    async fn hostile_pull_cannot_write_past_stat_allowance() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("source");
        std::fs::write(&source, vec![7; TRANSFER_CHUNK * 4]).unwrap();
        ops.push(&source, "/growing-hostile", None).await.unwrap();
        let dest = work.path().join("dest");
        let err = ops
            .pull_to("/growing-hostile", &dest, 0o600)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("stat size"));
        assert!(std::fs::metadata(&dest).unwrap().len() <= TRANSFER_CHUNK as u64);
        let err = agent
            .pull_file("/growing-hostile", &dest)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("stat size"));
        assert!(std::fs::metadata(&dest).unwrap().len() <= TRANSFER_CHUNK as u64);
    }

    /// The guest answers `stat` with the largest size there is and every
    /// read with a full chunk. The size is the guest's word, so it bounds
    /// nothing: the bound is the room the host measured on its own disk, and
    /// a size past it is refused before a byte is written (guest-agents F7).
    #[tokio::test]
    async fn a_guest_cannot_choose_how_much_a_pull_writes() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("source");
        std::fs::write(&source, b"seed").unwrap();
        ops.push(&source, "/claims-everything", None).await.unwrap();

        let dest = work.path().join("dest");
        let err = ops
            .pull_to("/claims-everything", &dest, 0o600)
            .await
            .unwrap_err();
        let said = format!("{err:#}");
        assert!(said.contains("the host has room for"), "{said}");
        assert!(!said.contains(ENDLESS_STOPPED), "{said}");
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 0);

        let dest = work.path().join("dest-file");
        let err = agent
            .pull_file("/claims-everything", &dest)
            .await
            .unwrap_err();
        let said = format!("{err:#}");
        assert!(said.contains("the host has room for"), "{said}");
        assert!(!dest.exists());
    }

    #[test]
    fn pull_reserve_leaves_room_for_small_files() {
        let mib = 1 << 20;
        assert_eq!(pull_budget(100 * mib, 0), 0);
        assert_eq!(pull_budget(100 * mib, 8192), 4096);
        assert_eq!(pull_budget(100 * mib, 20 * mib), 15 * mib);
        assert_eq!(pull_budget(u64::MAX, 4 << 30), 3 << 30);
    }

    #[tokio::test]
    async fn a_failed_space_sample_keeps_the_unspent_limit() {
        let file = tokio::fs::File::from_std(tempfile::tempfile().unwrap());
        let mut sink = FileSink::new(file).unwrap();
        sink.remeasure(Ok(4));
        sink.write(b"abc").await.unwrap();
        sink.remeasure(Err(anyhow!("measurement failed")));
        assert_eq!(sink.room(), Some(1));
        sink.remeasure(Ok(10));
        assert!(sink.write(b"de").await.is_err());
    }

    /// The room is spent as the bytes land, so a guest whose `stat` was
    /// modest and whose reads are not is stopped by the sink as well.
    #[tokio::test]
    async fn a_file_sink_stops_at_the_room_it_was_given() {
        let work = tempfile::tempdir().unwrap();
        let file = tokio::fs::File::create(work.path().join("dest"))
            .await
            .unwrap();
        let mut sink = FileSink {
            file,
            left: Some(TRANSFER_CHUNK as u64 + 1),
            remeasure_in: u64::MAX,
        };
        let chunk = vec![1u8; TRANSFER_CHUNK];
        sink.write(&chunk).await.unwrap();
        let err = sink.write(&chunk).await.unwrap_err();
        assert!(format!("{err:#}").contains("the host has room for"));
        sink.finish().await.unwrap();
        assert_eq!(
            std::fs::metadata(work.path().join("dest")).unwrap().len(),
            TRANSFER_CHUNK as u64
        );
    }

    /// A directory arrives whole, however many slices the guest streams it
    /// in — the walk that reads it descends a directory at a time, and one
    /// that stopped at the first slice would report a tree with one file in
    /// it and delete the rest.
    #[tokio::test]
    async fn a_directory_is_read_to_its_end_rather_than_one_slice() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        ops.mkdir("/guest/tree", false).await.unwrap();
        ops.mkdir("/guest/tree/sub", false).await.unwrap();
        for name in ["a.rs", "b.rs", "c.rs"] {
            let local = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(local.path(), name).unwrap();
            ops.push(local.path(), &format!("/guest/tree/{name}"), None)
                .await
                .unwrap();
        }

        let entries = ops.readdir("/guest/tree").await.unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["a.rs", "b.rs", "c.rs", "sub"]);
        assert_eq!(entries[3].attrs.kind, EntryKind::Dir);
        assert_eq!(entries[0].attrs.size, 4);

        // A directory nobody made is an error rather than an empty tree: an
        // empty answer would read as "the guest deleted everything".
        assert!(ops.readdir("/guest/absent").await.is_err());
    }

    #[tokio::test]
    async fn a_directory_that_never_sets_eof_fails_and_releases_its_handle() {
        for dir in ["/guest/never-eof", "/guest/never-eof-empty"] {
            let (_dir, path) = mock_agent(true).await;
            let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
            let ops = agent.open_fileops(None).await.unwrap();
            ops.mkdir(dir, false).await.unwrap();
            let error = tokio::time::timeout(Duration::from_secs(15), ops.readdir(dir))
                .await
                .expect("a non-terminating guest must not hang readdir")
                .unwrap_err();
            assert!(
                error
                    .downcast_ref::<crate::labd::workspace::ignore::GuestListingError>()
                    .is_some(),
                "{error:#}"
            );
            let (reply, _) = ops.request(Op::ReadDir { handle: 1 }, &[]).await.unwrap();
            assert!(
                matches!(
                    reply,
                    Reply::Error {
                        code: ErrorCode::BadHandle,
                        ..
                    }
                ),
                "{reply:?}"
            );
        }
    }

    /// The inline form of a pull: the same transfer, verified the same way,
    /// handed back as bytes instead of written to a host path.
    #[tokio::test]
    async fn pull_bytes_returns_the_verified_file() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let (sha, bytes) = agent.pull_bytes("/guest/some-file", 1 << 20).await.unwrap();
        assert_eq!(bytes.len(), 10_000);
        use sha2::{Digest, Sha256};
        assert_eq!(sha, hex::encode(Sha256::digest(&bytes)));
    }

    /// A file too big to come back inline is refused while it streams, so
    /// nothing buffers past the ceiling and the caller is told the limit
    /// rather than handed a truncated file.
    #[tokio::test]
    async fn pull_bytes_refuses_a_file_over_the_ceiling() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let err = agent
            .pull_bytes("/guest/some-file", 4_096)
            .await
            .unwrap_err();
        let coded = crate::proto::CommandError::from(err);
        assert_eq!(coded.code, crate::proto::ErrorCode::InvalidArgument);
        assert!(coded.message.contains("4096"), "{}", coded.message);
    }

    /// The capped read of a file session: the bytes where the file fits, and
    /// `None`, not an error and not a cut file, where it holds more.
    #[tokio::test]
    async fn pull_capped_answers_none_for_a_file_over_the_limit() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        let bytes = ops.pull_capped("/guest/some-file", 1 << 20).await.unwrap();
        assert_eq!(bytes.map(|b| b.len()), Some(10_000));
        let over = ops.pull_capped("/guest/some-file", 4_096).await.unwrap();
        assert_eq!(over, None);
        assert!(ops.pull_capped("/guest/absent", 4_096).await.is_err());
    }

    /// The throughput decision, asserted rather than assumed: a caller may
    /// have many requests outstanding at once and the replies are matched by
    /// id, so an agent that answers them in a different order (this mock
    /// answers each batch backwards) is served correctly.
    #[tokio::test]
    async fn requests_pipeline_and_replies_may_come_back_out_of_order() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let ops = agent.open_fileops(None).await.unwrap();
        ops.mkdir_p("/guest").await.unwrap();

        // Sixteen opens in flight at once, each answered against its own id.
        let mut inflight = Vec::new();
        for i in 0..16u32 {
            let inner = ops.inner.clone();
            inflight.push(tokio::spawn(async move {
                inner
                    .open_handle(Op::Open {
                        path: format!("/guest/f{i}"),
                        flags: OpenFlags::create_truncate(),
                        mode: None,
                    })
                    .await
            }));
        }
        let mut handles = Vec::new();
        for task in inflight {
            handles.push(task.await.unwrap().expect("each open answers"));
        }
        handles.sort_unstable();
        handles.dedup();
        assert_eq!(handles.len(), 16, "every open got its own handle");
    }

    /// A transfer bigger than the in-flight window has to wait for **every**
    /// write it issued, not just until one of them finishes — otherwise the
    /// tail of the file is still on the wire when the push declares itself
    /// done, and what lands is a file with holes in it.
    #[tokio::test]
    async fn a_push_past_the_window_waits_for_every_write_it_issued() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let local = work.path().join("big.bin");
        // Several times the in-flight window, so writes are still queued when
        // the local file runs out.
        let payload: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&local, &payload).unwrap();

        let (sha, len) = agent
            .push_file(&local, "/guest/big.bin", None)
            .await
            .unwrap();
        use sha2::{Digest, Sha256};
        assert_eq!(len, payload.len() as u64);
        assert_eq!(sha, hex::encode(Sha256::digest(&payload)));

        // And what came back is byte-for-byte what went out.
        let back = work.path().join("back.bin");
        agent.pull_file("/guest/big.bin", &back).await.unwrap();
        assert_eq!(std::fs::read(&back).unwrap(), payload);
    }

    /// A file shorter than the stat that planned the reads must finish, not
    /// spin: the reads are planned from a size that can be stale by the time
    /// they run, so end-of-file is what the reads say, not what the stat did.
    #[tokio::test]
    async fn a_pull_finishes_when_the_file_is_shorter_than_its_stat() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();

        // Seed a file whose stat over-reports (the mock lies about any path
        // named `shrinking`).
        let seed = work.path().join("seed.bin");
        std::fs::write(&seed, vec![7u8; 5_000]).unwrap();
        agent
            .push_file(&seed, "/guest/shrinking.bin", None)
            .await
            .unwrap();

        let out = work.path().join("out.bin");
        let (_sha, len) = tokio::time::timeout(
            Duration::from_secs(10),
            agent.pull_file("/guest/shrinking.bin", &out),
        )
        .await
        .expect("the pull must end rather than chase a size that is not there")
        .unwrap();
        assert_eq!(len, 5_000);
        assert_eq!(std::fs::read(&out).unwrap(), vec![7u8; 5_000]);
    }

    /// §19.2: a file session is one of the four opens that carry the declared
    /// login, and the triple goes across whole rather than as a handshake id.
    #[tokio::test]
    async fn a_file_session_carries_the_logon_the_host_resolved() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();

        let ops = agent
            .open_fileops(Some(Logon {
                user: r"PROBE\dev".into(),
                secret: "vmlab123!".into(),
                elevated: true,
            }))
            .await
            .unwrap();
        let (reply, _) = ops
            .inner
            .call(
                Op::Realpath {
                    path: "/who".into(),
                },
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            reply,
            Reply::Name {
                path: r"as:PROBE\dev:true".into()
            }
        );

        // And vmlab's own machinery keeps the agent identity.
        let ops = agent.open_fileops(None).await.unwrap();
        let (reply, _) = ops
            .inner
            .call(
                Op::Realpath {
                    path: "/who".into(),
                },
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            reply,
            Reply::Name {
                path: "as:agent".into()
            }
        );
    }

    /// A tree push rides one channel: the directories are explicit `mkdir`s
    /// and the files stream through behind them, which is what makes the
    /// migration off the whole-file transfer cheap (§19.5).
    #[tokio::test]
    async fn a_tree_push_makes_its_directories_and_lands_every_file() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("pkgs/nginx")).unwrap();
        std::fs::write(src.path().join("playbook.wcl"), "root file").unwrap();
        std::fs::write(src.path().join("pkgs/nginx/conf"), "nested file").unwrap();

        let (files, bytes) = agent.push_tree(src.path(), "/weave/pb").await.unwrap();
        assert_eq!(files, 2);
        assert_eq!(bytes, ("root file".len() + "nested file".len()) as u64);

        // Both landed where the walk said them to, on a channel of their
        // own — the handles died with the push, the files did not.
        let ops = agent.open_fileops(None).await.unwrap();
        assert_eq!(ops.stat("/weave/pb/playbook.wcl").await.unwrap().size, 9);
        assert_eq!(
            ops.stat("/weave/pb/pkgs/nginx/conf").await.unwrap().size,
            11
        );
    }

    /// An agent too old to serve `fileops` says so where the caller can act
    /// on it, rather than opening a channel that never answers.
    #[tokio::test]
    async fn a_transfer_against_an_agent_without_the_feature_is_refused() {
        let (_dir, path) = mock_agent_with(true, vec!["terminal".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let local = work.path().join("x.bin");
        std::fs::write(&local, b"x").unwrap();
        let err = agent
            .push_file(&local, "/guest/x.bin", None)
            .await
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains("repair-agent"), "{err}");
        assert!(err.starts_with("push /guest/x.bin"), "{err}");
    }

    /// A pull that fails costs the host nothing: the destination a user named
    /// still holds what it held, and nothing is left beside it. Before, the
    /// destination was emptied first and the guest asked second, so a typo in
    /// the guest path destroyed the host file it was aimed at.
    #[tokio::test]
    async fn a_failed_pull_leaves_the_host_file_as_it_was() {
        let work = tempfile::tempdir().unwrap();
        let dest = work.path().join("notes.txt");
        std::fs::write(&dest, b"keep me").unwrap();

        // A guest path the agent does not hold.
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let err = agent.pull_file("/guest/typo", &dest).await.unwrap_err();
        let err = format!("{err:#}");
        assert!(err.starts_with("pull /guest/typo"), "{err}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep me");

        // A transfer that fails part-way, after bytes have arrived.
        let source = work.path().join("source");
        std::fs::write(&source, vec![7; TRANSFER_CHUNK * 4]).unwrap();
        agent
            .push_file(&source, "/growing-hostile", None)
            .await
            .unwrap();
        let err = agent
            .pull_file("/growing-hostile", &dest)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("stat size"), "{err:#}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep me");

        // An agent that cannot serve the transfer at all.
        let (_dir, path) = mock_agent_with(true, vec!["terminal".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let err = agent
            .pull_file("/guest/some-file", &dest)
            .await
            .unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains("repair-agent"), "{err}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep me");

        // No failure left a part-written file beside the destination.
        let left: Vec<_> = std::fs::read_dir(work.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != "notes.txt" && n != "source")
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// Two inline pushes to one machine at the same time each land their own
    /// bytes. Before, both wrote `<temp_dir>/vmlab-cp-<pid>-<machine>` first
    /// and pushed that file second, so the later write replaced the bytes of
    /// the earlier push, or removed the file under it.
    #[tokio::test]
    async fn inline_pushes_to_one_machine_do_not_share_a_temp_file() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let first = vec![1u8; TRANSFER_CHUNK + 17];
        let second = vec![2u8; 300];
        // `slow` in the name makes the mock sit on each reply of the first
        // push, the open included.
        let (a, b) = tokio::join!(
            super::super::push_inline(&agent, &first, "/slow-first", None, None),
            super::super::push_inline(&agent, &second, "/second", None, None),
        );
        let (sha, len) = a.expect("the first push");
        assert_eq!(len, first.len() as u64);
        assert_eq!(
            sha,
            hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&first))
        );
        let (sha, len) = b.expect("the second push");
        assert_eq!(len, second.len() as u64);
        assert_eq!(
            sha,
            hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&second))
        );
        let limit = crate::proto::INLINE_FILE_LIMIT;
        let (_, held) = agent.pull_bytes("/slow-first", limit).await.unwrap();
        assert!(held == first, "the first guest path holds other bytes");
        let (_, held) = agent.pull_bytes("/second", limit).await.unwrap();
        assert!(held == second, "the second guest path holds other bytes");
    }

    /// An inline push writes nothing on the host: its bytes go from memory to
    /// the guest. Before, they passed through a file with a name any local
    /// user could predict, written through a symlink planted there, so the
    /// push overwrote the file the link pointed to.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_inline_push_does_not_write_through_a_planted_symlink() {
        let work = tempfile::tempdir().unwrap();
        let victim = work.path().join("victim");
        std::fs::write(&victim, b"keep me").unwrap();
        // The name the daemon used for a machine called `f2-symlink`.
        let planted =
            std::env::temp_dir().join(format!("vmlab-cp-{}-f2-symlink", std::process::id()));
        let _ = std::fs::remove_file(&planted);
        std::os::unix::fs::symlink(&victim, &planted).unwrap();

        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let pushed =
            super::super::push_inline(&agent, b"pushed bytes", "/pushed", None, None).await;
        let link_left = std::fs::symlink_metadata(&planted).is_ok();
        let _ = std::fs::remove_file(&planted);

        pushed.expect("the push");
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
        assert!(link_left, "the push removed a file it did not make");
        let (_, held) = agent
            .pull_bytes("/pushed", crate::proto::INLINE_FILE_LIMIT)
            .await
            .unwrap();
        assert_eq!(held, b"pushed bytes");
    }

    #[tokio::test]
    async fn a_pull_refuses_live_dangling_and_parent_symlinks() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let victim = work.path().join("victim");
        let link = work.path().join("link");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        for live in [false, true] {
            if live {
                std::fs::write(&victim, b"old").unwrap();
            }
            let err = agent
                .pull_file("/guest/some-file", &link)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("symlink"));
            assert_eq!(std::fs::read_link(&link).unwrap(), victim);
            assert_eq!(victim.exists(), live);
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"old");

        let parent = work.path().join("parent");
        std::os::unix::fs::symlink(work.path(), &parent).unwrap();
        agent
            .pull_file("/guest/some-file", &parent.join("new/file"))
            .await
            .unwrap_err();
        assert!(!work.path().join("new").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_pull_onto_an_existing_file_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let real = work.path().join("real.bin");
        std::fs::write(&real, b"old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let (_sha, len) = agent.pull_file("/guest/some-file", &real).await.unwrap();
        assert_eq!(len, 10_000);
        assert_eq!(std::fs::read(&real).unwrap().len(), 10_000);
        let mode = std::fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 1);
    }

    /// G8: the part-written file's name is the destination's own plus a
    /// suffix, and a destination already near the 255-byte name limit left no
    /// room for one, so the pull failed with "File name too long" before a
    /// byte was read.
    #[tokio::test]
    async fn a_pull_onto_a_long_name_succeeds() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let dest = work.path().join("a".repeat(250));

        let (_sha, len) = agent.pull_file("/guest/some-file", &dest).await.unwrap();
        assert_eq!(len, 10_000);
        assert_eq!(std::fs::read(&dest).unwrap().len(), 10_000);
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 1);

        // The same onto a name that is already there, in characters of more
        // than one byte, which a cut must not split.
        let dest = work.path().join("\u{e9}".repeat(125));
        std::fs::write(&dest, b"old").unwrap();
        let (_sha, len) = agent.pull_file("/guest/some-file", &dest).await.unwrap();
        assert_eq!(len, 10_000);
        assert_eq!(std::fs::read(&dest).unwrap().len(), 10_000);
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 2);
    }

    /// G8: the part-written file's name never passes the limit, whatever the
    /// destination is called, and a short name is kept whole.
    #[test]
    fn a_pull_temp_name_fits_the_name_limit() {
        assert_eq!(pull_temp_name("f", 7, 3), ".f.vmlab-pull.7.3");
        for name in [
            "a".repeat(255),
            "\u{e9}".repeat(127),
            "\u{1f600}".repeat(63),
        ] {
            let temp = pull_temp_name(&name, u32::MAX, u64::MAX);
            assert!(temp.len() <= NAME_MAX, "{}", temp.len());
            assert!(temp.ends_with(&format!(".vmlab-pull.{}.{}", u32::MAX, u64::MAX)));
        }
    }

    /// G9: writing a file takes the right to write the file, not the right to
    /// create and rename beside it. A destination the user may write, in a
    /// directory they may not, is pulled onto in place — and still only once
    /// the transfer has verified, so a failed pull leaves it as it was.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_pull_onto_a_writable_file_in_a_read_only_directory_succeeds() {
        use std::os::unix::fs::PermissionsExt;
        /// Puts the directory's mode back, so the tempdir can be removed
        /// whichever way the test ends.
        struct Writable(PathBuf);
        impl Drop for Writable {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
        }

        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let ro = work.path().join("ro");
        std::fs::create_dir(&ro).unwrap();
        let dest = ro.join("f");
        std::fs::write(&dest, b"keep me").unwrap();
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let _restore = Writable(ro.clone());
        if std::fs::File::create(ro.join("probe")).is_ok() {
            // Root, or a filesystem without modes: the directory refuses
            // nothing here, so there is no fault to show.
            return;
        }

        // A failed pull still costs the destination nothing.
        let err = agent.pull_file("/guest/typo", &dest).await.unwrap_err();
        assert!(
            format!("{err:#}").starts_with("pull /guest/typo"),
            "{err:#}"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep me");

        let (_sha, len) = agent.pull_file("/guest/some-file", &dest).await.unwrap();
        assert_eq!(len, 10_000);
        assert_eq!(std::fs::read(&dest).unwrap().len(), 10_000);
        let mode = std::fs::metadata(&dest).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
        assert_eq!(std::fs::read_dir(&ro).unwrap().count(), 1);
    }

    /// G9: a rename gives the destination a new inode, so another name of the
    /// old file would keep the old bytes. A destination with a second hard
    /// link is written in place, and both names read the pulled bytes.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_pull_onto_a_hard_linked_file_writes_through_both_names() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let work = tempfile::tempdir().unwrap();
        let dest = work.path().join("one");
        let other = work.path().join("two");
        std::fs::write(&dest, b"old").unwrap();
        std::fs::hard_link(&dest, &other).unwrap();

        let (_sha, len) = agent.pull_file("/guest/some-file", &dest).await.unwrap();
        assert_eq!(len, 10_000);
        assert_eq!(std::fs::read(&dest).unwrap().len(), 10_000);
        assert!(std::fs::read(&other).unwrap() == std::fs::read(&dest).unwrap());
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 2);
    }

    const MOCK_NO_DESKTOP: &str = "no one is logged on to the desktop";
    /// How far ahead of the host the mock guest's clock runs.
    const MOCK_CLOCK_AHEAD_MS: i64 = 3_600_000;

    fn clipboard_features(extra: &[&str]) -> Vec<String> {
        ["terminal", features::CLIPBOARD]
            .iter()
            .chain(extra)
            .map(|f| f.to_string())
            .collect()
    }

    /// An agent that answers clipboard requests confirms a set before it is
    /// reported, and the text it holds is what a get reads back.
    #[tokio::test]
    async fn a_confirmed_set_reads_back() {
        let (_dir, path) =
            mock_agent_with(true, clipboard_features(&[features::CLIPBOARD_REPLY])).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        agent
            .set_clipboard("hello".into(), Duration::from_secs(5))
            .await
            .unwrap();
        let text = agent.get_clipboard(Duration::from_secs(5)).await.unwrap();
        assert_eq!(text, "hello");
    }

    /// F22: a Windows guest at the lock screen with nobody logged on. Both
    /// verbs are refused at once with the agent's reason — never a reported
    /// copy, never a get that waits out its timeout — and the refusal is a
    /// [`ClipboardRefused`] the lab daemon can name the machine in.
    #[tokio::test]
    async fn nobody_logged_on_is_refused_at_once_by_reason() {
        let (_dir, path) = mock_agent_with(
            true,
            clipboard_features(&[features::CLIPBOARD_REPLY, "mock:no-desktop"]),
        )
        .await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let started = std::time::Instant::now();
        let set = agent
            .set_clipboard("x".into(), Duration::from_secs(10))
            .await
            .unwrap_err();
        assert_eq!(
            set.downcast_ref::<ClipboardRefused>(),
            Some(&ClipboardRefused(MOCK_NO_DESKTOP.into()))
        );
        let get = agent
            .get_clipboard(Duration::from_secs(10))
            .await
            .unwrap_err();
        assert_eq!(
            get.downcast_ref::<ClipboardRefused>(),
            Some(&ClipboardRefused(MOCK_NO_DESKTOP.into()))
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// An agent that predates `clipboard_reply` answers nothing on a set, so
    /// the set stays fire-and-forget rather than waiting for a confirmation
    /// that will never come — today's behaviour, kept.
    #[tokio::test]
    async fn an_older_agents_set_is_not_waited_on() {
        let (_dir, path) = mock_agent_with(true, clipboard_features(&[])).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let started = std::time::Instant::now();
        agent
            .set_clipboard("old".into(), Duration::from_secs(10))
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        let text = agent.get_clipboard(Duration::from_secs(5)).await.unwrap();
        assert_eq!(text, "old");
    }

    /// An agent that does not advertise `clipboard` drops both requests, so
    /// neither may be sent: a set would report a copy that never happened and
    /// a get would wait out its whole timeout.
    #[tokio::test]
    async fn clipboard_on_an_agent_without_the_feature_is_refused() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let set = agent
            .set_clipboard("hi".into(), Duration::from_secs(10))
            .await
            .unwrap_err();
        assert!(set.to_string().contains("no clipboard"), "{set}");
        let started = std::time::Instant::now();
        let get = agent
            .get_clipboard(Duration::from_secs(10))
            .await
            .unwrap_err();
        assert!(get.to_string().contains("no clipboard"), "{get}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    /// Guest paths come in both spellings, and a Windows drive root is a
    /// place rather than a directory anyone can create.
    #[test]
    fn a_guest_paths_parent_is_read_in_the_guests_own_spelling() {
        assert_eq!(
            guest_parent("/weave/pb/x.wcl").as_deref(),
            Some("/weave/pb")
        );
        assert_eq!(
            guest_parent(r"C:\src\app\x.rs").as_deref(),
            Some(r"C:\src\app")
        );
        assert_eq!(guest_parent("C:/src/x").as_deref(), Some("C:/src"));
        // Directly under the root, and no directory at all.
        assert_eq!(guest_parent("/motd"), None);
        assert_eq!(guest_parent("motd"), None);
    }

    #[tokio::test]
    async fn a_tree_exec_and_its_status_round_trip() {
        let (_dir, path) = mock_agent_with(true, vec!["exec".into(), "tree".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();

        let mut session = agent
            .open_exec_in_tree(vec!["config-weave".into()], "pb-7")
            .await
            .unwrap();
        let Some(SessionEvent::Data(out)) = session.recv().await else {
            panic!("expected the echo");
        };
        assert_eq!(out, b"ran:config-weave in:pb-7");

        let wait = Duration::from_secs(5);
        assert_eq!(agent.tree_alive("pb-3", wait).await.unwrap(), 3);
        assert_eq!(agent.tree_alive("pb-0", wait).await.unwrap(), 0);
    }

    /// `set_autologon` says whether it changed anything, carries the guest's
    /// refusal back, and both autologon requests are refused by name on an
    /// agent without the feature.
    #[tokio::test]
    async fn autologon_round_trips_and_is_refused_without_the_feature() {
        let wait = Duration::from_secs(600);
        let logon = |secret: &str| Logon {
            user: "dev".into(),
            secret: secret.into(),
            elevated: false,
        };
        let (_dir, path) = mock_agent_with(true, vec!["exec".into(), "autologon".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        assert_eq!(agent.console_user(wait).await.unwrap(), None);
        assert!(agent.set_autologon(logon("pw"), wait).await.unwrap());
        assert!(!agent.set_autologon(logon("pw"), wait).await.unwrap());
        assert_eq!(
            agent.console_user(wait).await.unwrap().as_deref(),
            Some(r"MOCK\dev")
        );
        let refused = agent.set_autologon(logon(""), wait).await.unwrap_err();
        assert!(refused.to_string().contains("no password"), "{refused}");

        let (_dir, path) = mock_agent_with(true, vec!["exec".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let err = agent.set_autologon(logon("pw"), wait).await.unwrap_err();
        assert!(err.to_string().contains("autologon"), "{err}");
        let err = agent.console_user(wait).await.unwrap_err();
        assert!(err.to_string().contains("autologon"), "{err}");
    }

    /// `set_time` round-trips, carries the guest's refusal back as an error,
    /// and is refused by name on an agent that cannot set the clock.
    #[tokio::test]
    async fn set_time_round_trips_and_is_refused_without_the_feature() {
        let wait = Duration::from_secs(5);
        let (_dir, path) = mock_agent_with(true, vec!["exec".into(), "set_time".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        agent
            .set_time(std::time::SystemTime::now(), wait)
            .await
            .expect("set");
        let refused = agent
            .set_time(std::time::UNIX_EPOCH + Duration::from_secs(86_400), wait)
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("privilege not held"),
            "{refused}"
        );

        let (_dir, path) = mock_agent_with(true, vec!["exec".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let err = agent
            .set_time(std::time::SystemTime::now(), wait)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("set_time"), "{err}");
    }

    /// **A fresh handshake checks the guest clock before anyone gets the
    /// handle** (§7.3, #186): the slot's hook reads the mock guest an hour
    /// ahead, sets it and says so; a handle reused while its agent answers
    /// does not check again.
    #[tokio::test]
    async fn a_fresh_handshake_corrects_a_drifted_guest_clock() {
        let (_dir, path) = mock_agent_with(
            true,
            vec!["exec".into(), "get_time".into(), "set_time".into()],
        )
        .await;
        let seen = Arc::new(std::sync::Mutex::new(
            Vec::<(String, serde_json::Value)>::new(),
        ));
        let sink = Arc::clone(&seen);
        let slot = super::super::machine::AgentSlot::default();
        slot.set_handshake_hook(super::super::boot_clock::hook(
            "dc1".into(),
            crate::config::model::Clock::Host,
            Arc::new(move |e: &str, v| sink.lock().unwrap().push((e.to_string(), v))),
        ));
        assert!(slot.probe(&path).await);
        slot.connect("dc1", &path, "no agent").await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(seen[0].0, "machine.clock_drift");
        assert_eq!(seen[0].1["corrected"], true);
        let drift = seen[0].1["drift_ms"].as_i64().unwrap();
        assert!(
            (MOCK_CLOCK_AHEAD_MS - 1_000..MOCK_CLOCK_AHEAD_MS + 5_000).contains(&drift),
            "{drift}"
        );
    }

    /// `get_time` answers the guest's clock, and is refused by name on an
    /// agent that cannot report it.
    #[tokio::test]
    async fn get_time_round_trips_and_is_refused_without_the_feature() {
        let wait = Duration::from_secs(5);
        let (_dir, path) = mock_agent_with(true, vec!["exec".into(), "get_time".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let host = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let guest = agent.get_time(wait).await.expect("read");
        let ahead = guest - host;
        assert!(
            (MOCK_CLOCK_AHEAD_MS..MOCK_CLOCK_AHEAD_MS + 5_000).contains(&ahead),
            "{ahead}"
        );

        let (_dir, path) = mock_agent_with(true, vec!["exec".into(), "set_time".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let err = agent.get_time(wait).await.unwrap_err();
        assert!(err.to_string().contains("get_time"), "{err}");
    }

    #[tokio::test]
    async fn an_agent_without_trees_is_refused_by_name() {
        let (_dir, path) = mock_agent_with(true, vec!["exec".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let err = agent
            .open_exec_in_tree(vec!["x".into()], "pb-1")
            .await
            .err()
            .expect("no tree support");
        assert!(err.to_string().contains("`tree`"), "{err}");
        let err = agent
            .tree_alive("pb-1", Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("`tree`"), "{err}");
    }

    #[tokio::test]
    async fn net_osinfo_and_shutdown_round_trip() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();

        let ifaces = agent.net_interfaces(Duration::from_secs(5)).await.unwrap();
        assert_eq!(ifaces.len(), 1);
        assert_eq!(ifaces[0].ipv4, vec!["10.0.0.15".to_string()]);
        // MAC matching is case-insensitive and follows declaration order.
        let ips = ipv4_by_mac(
            &ifaces,
            &["aa:aa:aa:aa:aa:aa".into(), "52:54:00:aa:bb:01".into()],
        );
        assert_eq!(ips, vec![None, Some("10.0.0.15".to_string())]);

        let info = agent.osinfo(Duration::from_secs(5)).await.unwrap();
        assert_eq!(info.id, "mocklinux");
        assert_eq!(info.hostname, "mock0");

        agent
            .shutdown_guest(ShutdownMode::Powerdown, Duration::from_secs(5))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn stats_subscribes_and_returns_a_sample() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let m = agent.stats(Duration::from_secs(5)).await.unwrap();
        assert_eq!(m.mem_total, 200);
        assert_eq!(m.cpu_pct, 0.0);
    }

    /// A sample that lands while nobody is waiting still replaces the one
    /// `stats` hands out (#185: the first sample used to stay forever).
    #[tokio::test]
    async fn stats_reads_the_latest_sample_not_the_first() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let first = agent.stats(Duration::from_secs(5)).await.unwrap();
        assert_eq!((first.cpu_pct, first.mem_used), (0.0, 100));
        tokio::time::sleep(Duration::from_millis(800)).await;
        let later = agent.stats(Duration::from_secs(5)).await.unwrap();
        assert_eq!((later.cpu_pct, later.mem_used), (12.5, 150));
    }

    #[tokio::test]
    async fn exposed_terminal_socket_bridges_a_client() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let session = agent
            .open_terminal(80, 24, None, vec![], None)
            .await
            .unwrap();
        let work = tempfile::tempdir().unwrap();
        let sock = work.path().join("term-1.sock");
        expose_terminal_socket(session, sock.clone()).await.unwrap();
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let mut client = UnixStream::connect(&sock).await.unwrap();
        // Prompt arrives through the bridge.
        let mut got = Vec::new();
        while !got.ends_with(b"prompt$ ") {
            let mut b = [0u8; 256];
            let n = client.read(&mut b).await.unwrap();
            assert!(n > 0, "bridge closed early");
            got.extend(&b[..n]);
        }
        // Keystrokes echo back through the bridge.
        client.write_all(b"whoami\r").await.unwrap();
        let mut b = [0u8; 256];
        let n = client.read(&mut b).await.unwrap();
        assert_eq!(&b[..n], b"whoami\r");
        // Hanging up unlinks the socket (session closed on the agent side).
        drop(client);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while sock.exists() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "socket not unlinked"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The guest shell exiting ends the bridge: the client reads end of
    /// stream, which is what returns `vmlab shell` to its prompt.
    #[tokio::test]
    async fn a_guest_shell_exiting_hangs_up_the_exposed_socket() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let session = agent
            .open_terminal(80, 24, None, vec![], None)
            .await
            .unwrap();
        let work = tempfile::tempdir().unwrap();
        let sock = work.path().join("term-1.sock");
        expose_terminal_socket(session, sock.clone()).await.unwrap();

        let mut client = UnixStream::connect(&sock).await.unwrap();
        let mut status = UnixStream::connect(sock.with_extension("exit"))
            .await
            .unwrap();
        client.write_all(b"exit 37\r").await.unwrap();
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut rest))
            .await
            .expect("the bridge stayed open after the shell exited")
            .unwrap();
        assert_eq!(status.read_i32().await.unwrap(), 37);
    }

    /// The whole watch contract from the host's side: one nudge, a drain
    /// answered with stat records reassembled out of the channel's byte
    /// stream, and a second drain answered with the one overflow value.
    #[tokio::test]
    async fn watch_nudges_then_drains_into_records_and_a_rescan() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let mut watch = agent
            .open_watch("/home/dev/work".into(), vec!["node_modules".into()])
            .await
            .unwrap();

        assert!(matches!(watch.recv().await, Some(WatchReport::Dirty)));

        watch.drain().await.unwrap();
        let Some(WatchReport::Batch(entries)) = watch.recv().await else {
            panic!("expected a batch");
        };
        assert_eq!(entries.len(), 3001);
        // A tombstone is the absence of a stat, not a kind of its own.
        assert_eq!(entries[0].path, "gone.txt");
        assert_eq!(entries[0].stat, None);
        let last = entries.last().unwrap();
        assert_eq!(last.path, "/home/dev/work/f2999");
        assert_eq!(last.stat.as_ref().unwrap().kind, EntryKind::File);

        watch.drain().await.unwrap();
        assert!(matches!(watch.recv().await, Some(WatchReport::Rescan)));
        watch.close().await;
    }

    /// The root vanishing fails the channel by name, so a halt can say *the
    /// workspace directory is gone* rather than *the guest deleted 4 000
    /// files*.
    #[tokio::test]
    async fn a_vanished_watch_root_fails_the_open_by_name() {
        let (_dir, path) = mock_agent(true).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let Err(err) = agent
            .open_watch("/home/dev/vanished".into(), vec!["node_modules".into()])
            .await
        else {
            panic!("expected the open to fail");
        };
        assert!(err.to_string().contains("/home/dev/vanished"), "{err}");
    }

    /// An agent too old to watch says so where the caller can act on it,
    /// instead of timing out on a channel that never opens.
    #[tokio::test]
    async fn watching_an_agent_without_the_feature_is_refused() {
        let (_dir, path) = mock_agent_with(true, vec!["terminal".into()]).await;
        let agent = AgentHandle::connect(&path, HANDSHAKE).await.unwrap();
        let Err(err) = agent.open_watch("/home/dev/work".into(), vec![]).await else {
            panic!("expected the open to be refused");
        };
        assert!(err.to_string().contains("rebuild the template"), "{err}");
    }

    #[test]
    fn walk_tree_enumerates_files_with_modes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pkgs/nginx/resources")).unwrap();
        std::fs::write(dir.path().join("playbook.wcl"), "x").unwrap();
        let script = dir.path().join("pkgs/nginx/resources/conf.wscript");
        std::fs::write(&script, "y").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o750)).unwrap();

        let mut entries = walk_tree_for_push(dir.path(), "/weave/pb").unwrap();
        entries.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].1, "/weave/pb/pkgs/nginx/resources/conf.wscript");
        assert_eq!(entries[0].2, Some(0o750));
        assert_eq!(entries[1].1, "/weave/pb/playbook.wcl");

        // Trailing slash on the destination doesn't double up.
        let entries = walk_tree_for_push(dir.path(), "/weave/pb/").unwrap();
        assert!(entries.iter().all(|(_, to, _)| !to.contains("//")));

        // A single file maps to the destination verbatim.
        let single = walk_tree_for_push(&script, "C:/weave/x.wscript").unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].1, "C:/weave/x.wscript");
    }
}
