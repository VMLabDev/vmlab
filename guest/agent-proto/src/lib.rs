//! The wire contract between the vmlab host and `vmlab-agent`, the in-guest
//! agent that serves interactive terminals, streaming exec, file operations,
//! tailing, metrics and clipboard over **one** virtio-serial port
//! (`vmlab.agent.0`) — the agent's traffic never touches the guest network.
//!
//! The stream is a sequence of length-prefixed frames multiplexing many
//! channels over the single port:
//!
//! ```text
//! magic "VMLB" | len u32 LE | kind u8 | channel u32 LE | payload (len bytes)
//! ```
//!
//! Channel 0 is the control channel; its payloads are JSON-encoded
//! [`HostMsg`] / [`AgentMsg`]. Every other channel is a byte stream opened by
//! a control message (`open_terminal`, `open_exec`, …) whose bytes ride
//! [`FrameKind::Data`] frames ([`FrameKind::DataErr`] for exec stderr).
//!
//! The magic prefix exists for resynchronisation: after an online snapshot
//! restore QEMU can replay or drop bytes on the virtio-serial stream, so a
//! receiver that desyncs rescans to the next magic ([`FrameDecoder`]) and the
//! host re-handshakes with a fresh [`HostMsg::Hello`] token, which the agent
//! echoes — everything before the echo is discarded.
//!
//! Data channels are flow-controlled with credit windows: a sender may have
//! at most the granted window of un-acknowledged payload bytes in flight per
//! channel; the receiver grants more with `window_adjust`. Control frames are
//! never subject to flow control.

use serde::{Deserialize, Serialize};

pub mod app;
pub mod fileops;
pub mod watch;

/// Version of this contract. The agent reports it in [`AgentMsg::Hello`]; the
/// host refuses to drive an agent speaking a different version.
///
/// v2: `net_info`, `os_info` and `shutdown` are baseline (the host relies on
/// them for IP discovery, readiness metadata and the graceful stop ladder).
pub const PROTO_VERSION: u32 = 2;

/// The virtio-serial port name the agent serves on (both full VMs and
/// container micro-VMs).
pub const PORT_NAME: &str = "vmlab.agent.0";

/// Hard cap on a single frame's payload.
pub const MAX_PAYLOAD: usize = 64 * 1024;

/// Initial per-channel receive window either side grants when a channel
/// opens. Generous enough that interactive terminals never stall on credit.
pub const INITIAL_WINDOW: u64 = 256 * 1024;

/// Replenish threshold: grant more credit once half the window is consumed.
pub const WINDOW_REPLENISH: u64 = INITIAL_WINDOW / 2;

/// Feature strings advertised in [`AgentMsg::Hello`]. Hosts must tolerate
/// absent features (e.g. `clipboard` never appears on a headless guest).
pub mod features {
    pub const TERMINAL: &str = "terminal";
    pub const EXEC: &str = "exec";
    /// The handle-based, offset-addressed file RPC session
    /// ([`HostMsg::OpenFileOps`], [`crate::fileops`], PRD §19.5). It replaced
    /// the whole-file `file` vocabulary outright: an agent that predates it
    /// fails through this capability path, which is why `PROTO_VERSION` did
    /// not need to move.
    pub const FILEOPS: &str = "fileops";
    pub const TAIL: &str = "tail";
    pub const METRICS: &str = "metrics";
    pub const CLIPBOARD: &str = "clipboard";
    /// The agent answers **every** clipboard request: `set_clipboard` with
    /// [`AgentMsg::ClipboardSet`] once the text is on the guest clipboard,
    /// `get_clipboard` with [`AgentMsg::Clipboard`], and either with
    /// [`AgentMsg::ClipboardFailed`] naming why it could not — a Windows
    /// guest nobody is logged on to has no clipboard to reach, though it
    /// still advertises [`CLIPBOARD`] because a logon can arrive at any time.
    ///
    /// An agent without it sets silently and reports a failure as a
    /// channel-less [`AgentMsg::Error`] the host cannot attribute, so a host
    /// can only fire and forget a set and wait out a get. Being a feature
    /// rather than a version bump is what lets `PROTO_VERSION` stay put.
    pub const CLIPBOARD_REPLY: &str = "clipboard_reply";
    /// Windows event-log tailing.
    pub const EVENTLOG: &str = "eventlog";
    /// The recursive guest tree watch backing the workspace syncer
    /// (§19.4, [`crate::watch`]).
    pub const WATCH: &str = "watch";
    /// Process trees: [`HostMsg::OpenExec`] honours `tree`, and the agent
    /// answers [`HostMsg::TreeStatus`]. An agent without it ignores `tree`
    /// (unknown fields are dropped), so a host checks for this before
    /// relying on one.
    pub const TREE: &str = "tree";
    /// The agent sets the guest's system clock: it answers
    /// [`HostMsg::SetTime`] with [`AgentMsg::TimeSet`] or
    /// [`AgentMsg::TimeSetFailed`]. The host uses it to bring a guest
    /// restored from an online snapshot back to the host's time (§7.3).
    pub const SET_TIME: &str = "set_time";
    /// The agent reports the guest's system clock: it answers
    /// [`HostMsg::GetTime`] with [`AgentMsg::Time`]. The host reads it each
    /// time an agent handshakes, to correct a guest that booted with the
    /// wrong time (§7.3, #186). An agent without it is left unchecked.
    pub const GET_TIME: &str = "get_time";
    /// Shared apps over waypipe (PRD §20): [`HostMsg::OpenApp`] with
    /// [`crate::app::AppMode::Waypipe`]. Advertised by every Linux agent;
    /// whether the guest has a `waypipe` binary is the host's to probe.
    pub const APP_WAYPIPE: &str = "app_waypipe";
    /// Shared apps can separate waypipe's diagnostics from program output.
    /// Hosts opt in through `split_logs` on [`HostMsg::OpenApp`].
    pub const APP_LOG_SPLIT: &str = "app_log_split";
    /// Shared apps over X11 (PRD §20): [`HostMsg::OpenApp`] with
    /// [`crate::app::AppMode::X11`]. Needs nothing installed in the guest.
    pub const APP_X11: &str = "app_x11";
    /// Shared apps through the console (apps console B1):
    /// [`HostMsg::OpenApp`] with [`crate::app::AppMode::Console`]. Advertised
    /// by the Windows agent; a guest without the window device or with nobody
    /// logged on at the console refuses the open by name.
    pub const APP_CONSOLE: &str = "app_console";
    /// A console app session takes the host's
    /// [`Resize`](crate::app::AppRecord::Resize) record (apps console W9).
    /// The lab daemon drops that record on its way to an agent without it,
    /// which would end the session on a record it does not know.
    pub const APP_CONSOLE_RESIZE: &str = "app_console_resize";
    /// Autologon of the machine's default login (apps console H7): the agent
    /// answers [`HostMsg::SetAutologon`] with [`AgentMsg::AutologonSet`] or
    /// [`AgentMsg::AutologonFailed`], and [`HostMsg::ConsoleSession`] with
    /// [`AgentMsg::ConsoleSession`]. Advertised by the Windows agent.
    pub const AUTOLOGON: &str = "autologon";
}

/// Whether `name` is usable as a process-tree name: 1 to 64 ASCII letters,
/// digits, `-` or `_`. The agent turns it into a file name and a Windows
/// object name, so nothing else is accepted.
pub fn valid_tree_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// How `vmlab-cinit` tells a container micro-VM's agent about the container
/// it serves (written as JSON, passed via `vmlab-agent --container <path>`).
/// Not host-visible — this is a guest-internal contract, but it lives here
/// so cinit and the agent share one definition.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ContainerConfig {
    /// The merged container rootfs (cinit's overlay mount).
    pub rootfs: String,
    /// A process inside the container's PID+mount namespaces to `setns`
    /// into for terminal/exec sessions. `None` in idle mode, where no
    /// namespaces exist and a plain chroot into `rootfs` is the container.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setns_pid: Option<u32>,
    /// Container environment (image env merged with lab overrides).
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Working directory inside the rootfs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// The container's user (`name[:group]` or `uid[:gid]`) — the declared
    /// `user`, else the image's `USER`, else absent for root.
    ///
    /// This is PRD §19.2's container floor: with no `login {}` declared, an
    /// attached session lands as whoever the workload itself runs as, which
    /// is devcontainers' own default. It crosses as the *spec* string rather
    /// than as cinit's resolved ids because the agent needs more of the
    /// passwd entry than cinit does — the shell, and the supplementary
    /// groups a login has to carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}

/// Initramfs layout shared by cinit and the agent: the static BusyBox that
/// cinit injects into every container rootfs so distroless images still get
/// a shell/toolbox (paths as seen *inside* the rootfs).
pub const BUSYBOX_FALLBACK: &str = "/.vmlab/busybox";
pub const BUSYBOX_BIN_DIR: &str = "/.vmlab/bin";

/// Who a channel's work runs as (PRD §19.2), carried by the opens that
/// touch a user's resources.
///
/// **Self-contained, not a handshake id.** A `logon_id` would put the
/// resource's lifetime on the host, and after a snapshot restore both sides
/// discard channel state on the re-handshake — the host would hold a
/// reference the agent has forgotten. With the triple on every open a
/// re-handshake costs nothing and §19.2's lifetime rules stay inside the
/// agent, whose cache is then a pure internal optimisation.
///
/// The secret crossing repeatedly is a non-cost: this is a pipe on the same
/// host, and the secret sits in the lab file in plaintext already (§1.2 —
/// vmlab is not a security boundary).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Logon {
    /// The guest account, e.g. `PROBE\dev`, `dev@probe.local` or `dev`.
    /// The host has already resolved a label to the account it names, so no
    /// vmlab label ever reaches the guest.
    pub user: String,
    /// The account's password.
    pub secret: String,
    /// Whether the session is elevated. Windows-only: it selects the
    /// account's linked token where it has one. `elevated` on a
    /// Linux-family profile is a §5.1 validation error, so a Linux guest
    /// never sees it set.
    #[serde(default)]
    pub elevated: bool,
}

const MAGIC: [u8; 4] = *b"VMLB";
const HEADER_LEN: usize = 4 + 4 + 1 + 4;

/// What a frame's payload is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// JSON [`HostMsg`] / [`AgentMsg`] on channel 0.
    Ctrl,
    /// Channel byte stream (PTY bytes, exec stdin/stdout, tail output, and
    /// the framed records a [`fileops`] or [`watch`] channel carries).
    Data,
    /// Exec stderr (same channel id as the exec's stdout).
    DataErr,
}

impl FrameKind {
    fn to_u8(self) -> u8 {
        match self {
            FrameKind::Ctrl => 0,
            FrameKind::Data => 1,
            FrameKind::DataErr => 2,
        }
    }

    fn from_u8(b: u8) -> Option<Self> {
        match b {
            0 => Some(FrameKind::Ctrl),
            1 => Some(FrameKind::Data),
            2 => Some(FrameKind::DataErr),
            _ => None,
        }
    }
}

/// One decoded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub channel: u32,
    pub payload: Vec<u8>,
}

/// Encode one frame. Panics if `payload` exceeds [`MAX_PAYLOAD`] — callers
/// chunk their streams.
pub fn encode_frame(kind: FrameKind, channel: u32, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() <= MAX_PAYLOAD, "frame payload too large");
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.push(kind.to_u8());
    out.extend_from_slice(&channel.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Encode a control message as JSON on channel 0.
/// Returns `InvalidInput` if the serialized payload exceeds [`MAX_PAYLOAD`].
pub fn encode_ctrl<T: Serialize>(msg: &T) -> std::io::Result<Vec<u8>> {
    let payload = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    if payload.len() > MAX_PAYLOAD {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "agent control payload is {} bytes; maximum is {MAX_PAYLOAD} bytes",
                payload.len()
            ),
        ));
    }
    Ok(encode_frame(FrameKind::Ctrl, 0, &payload))
}

/// Advance through a read in place. Compact the remaining partial record
/// only when more input arrives, never once per decoded record.
#[derive(Debug, Default)]
struct DecodeBuffer {
    bytes: Vec<u8>,
    start: usize,
}

impl std::ops::Deref for DecodeBuffer {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes[self.start..]
    }
}

impl DecodeBuffer {
    fn advance(&mut self, count: usize) {
        self.start += count;
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.start = 0;
    }

    fn push(&mut self, data: &[u8]) {
        if self.start != 0 {
            self.bytes.drain(..self.start);
            self.start = 0;
        }
        self.bytes.extend_from_slice(data);
    }
}

/// Incremental frame decoder with desync recovery: feed raw bytes with
/// [`push`](Self::push), drain complete frames with [`next_frame`]
/// (Self::next_frame). Garbage between frames (snapshot-restore replay,
/// mid-frame connect) is skipped by scanning to the next magic; a frame whose
/// header is implausible (bad kind, oversized payload) is treated as garbage
/// starting one byte in, so a magic embedded in stream data cannot wedge the
/// decoder.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: DecodeBuffer,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop all buffered bytes (host re-handshake after snapshot restore).
    pub fn clear(&mut self) {
        self.buf.clear();
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.push(data);
    }

    pub fn next_frame(&mut self) -> Option<Frame> {
        let mut offset = 0;
        loop {
            // Scan to the next magic, discarding garbage.
            match find_magic(&self.buf[offset..]) {
                Some(0) => {}
                Some(off) => {
                    offset += off;
                }
                None => {
                    // No magic: keep at most the last 3 bytes (a magic could
                    // straddle the boundary), drop the rest.
                    let keep = (self.buf.len() - offset).min(MAGIC.len() - 1);
                    self.buf.advance(self.buf.len() - keep);
                    return None;
                }
            }
            if self.buf.len() - offset < HEADER_LEN {
                self.buf.advance(offset);
                return None;
            }
            let len =
                u32::from_le_bytes(self.buf[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let kind = FrameKind::from_u8(self.buf[offset + 8]);
            let (Some(kind), true) = (kind, len <= MAX_PAYLOAD) else {
                // Implausible header: this "magic" was stream data. Skip one
                // byte and rescan.
                offset += 1;
                continue;
            };
            if self.buf.len() - offset < HEADER_LEN + len {
                self.buf.advance(offset);
                return None;
            }
            let channel = u32::from_le_bytes(self.buf[offset + 9..offset + 13].try_into().unwrap());
            let payload = self.buf[offset + HEADER_LEN..offset + HEADER_LEN + len].to_vec();
            self.buf.advance(offset + HEADER_LEN + len);
            return Some(Frame {
                kind,
                channel,
                payload,
            });
        }
    }
}

fn find_magic(buf: &[u8]) -> Option<usize> {
    buf.windows(MAGIC.len()).position(|w| w == MAGIC)
}

/// Per-channel send-side credit window. The receiver's grants add credit;
/// sending consumes it. A sender must not put more payload bytes on the wire
/// than it has credit for.
#[derive(Debug)]
pub struct SendWindow {
    credit: u64,
}

impl SendWindow {
    pub fn new(initial: u64) -> Self {
        Self { credit: initial }
    }

    pub fn credit(&self) -> u64 {
        self.credit
    }

    /// How many bytes may be sent right now (capped at one frame).
    pub fn sendable(&self) -> usize {
        self.credit.min(MAX_PAYLOAD as u64) as usize
    }

    /// Consume credit for a payload about to be sent.
    pub fn consume(&mut self, bytes: usize) {
        debug_assert!(bytes as u64 <= self.credit, "flow-control overrun");
        self.credit = self.credit.saturating_sub(bytes as u64);
    }

    /// A `window_adjust` arrived.
    pub fn grant(&mut self, bytes: u64) {
        self.credit = self.credit.saturating_add(bytes);
    }
}

/// Per-channel receive-side accounting: tracks consumed bytes and says when
/// (and how much) to replenish the sender.
#[derive(Debug, Default)]
pub struct RecvWindow {
    consumed: u64,
}

impl RecvWindow {
    /// Record received payload bytes; returns `Some(grant)` when a
    /// `window_adjust` should be sent back.
    pub fn recv(&mut self, bytes: usize) -> Option<u64> {
        self.consumed += bytes as u64;
        if self.consumed >= WINDOW_REPLENISH {
            let grant = self.consumed;
            self.consumed = 0;
            Some(grant)
        } else {
            None
        }
    }
}

/// Messages the host sends to the agent (channel 0, JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum HostMsg {
    /// Handshake. Sent on (re)connect; the agent replies with its own
    /// [`AgentMsg::Hello`] echoing `token`, and both sides discard channel
    /// state from before the exchange.
    Hello {
        proto_version: u32,
        token: String,
    },
    /// Open an interactive shell on channel `id`. `command` overrides the
    /// agent's default shell (absolute argv).
    ///
    /// `logon` is who the shell runs as; absent is the agent identity
    /// (§19.2's floor). `env` is applied *over* whatever environment that
    /// identity brings; everything vmlab opens on its own behalf sends none.
    OpenTerminal {
        id: u32,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logon: Option<Logon>,
    },
    /// Resize a terminal's PTY.
    Resize {
        id: u32,
        cols: u16,
        rows: u16,
    },
    /// Run `argv` (no PTY) on channel `id`: stdin = host DATA frames,
    /// stdout = guest DATA frames, stderr = guest DATA_ERR frames, exit via
    /// [`AgentMsg::Exited`].
    ///
    /// `tree` (from an agent advertising [`features::TREE`]) names the
    /// process tree the exec runs in: every process it starts stays a member
    /// of that tree, including one orphaned by its parent's death, so a
    /// [`HostMsg::TreeStatus`] can tell whether any of them is still alive
    /// after the channel is closed. Closing the channel still kills only the
    /// process `argv` started.
    OpenExec {
        id: u32,
        argv: Vec<String>,
        #[serde(default)]
        env: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logon: Option<Logon>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tree: Option<String>,
    },
    /// No more host->guest bytes on this channel (exec stdin EOF — see
    /// [`AgentMsg::Eof`] for the other direction).
    Eof {
        id: u32,
    },
    /// Open a file **RPC session** on channel `id`: the channel then carries
    /// length-prefixed [`fileops`] records — JSON metadata with raw bytes
    /// appended for a read or a write — under the usual credit window.
    ///
    /// One file vocabulary, not two. The whole-file, path-addressed pair this
    /// replaced could not express a client that opens once and writes 400
    /// times, and the syncer (§19.6) needs `stat`, mtimes and offset writes,
    /// so keeping both would have made every consumer choose and made the
    /// third straddle them. Handles are scoped to this channel and die with
    /// it.
    ///
    /// `logon` is whose files these are; absent is the agent identity
    /// (§19.2's floor).
    OpenFileOps {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logon: Option<Logon>,
    },
    /// Follow a file (like `tail -F`): existing tail then live appends as
    /// DATA frames until closed. Survives rotation/truncation.
    ///
    /// `logon` is whose view of the filesystem the file is read through;
    /// absent is the agent identity.
    OpenTail {
        id: u32,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logon: Option<Logon>,
    },
    /// Watch the tree at `path` recursively on channel `id`, which becomes a
    /// stream of length-prefixed [`watch`] records rather than a byte
    /// stream. `prune` is a list of root-relative, `/`-separated directory
    /// prefixes no watcher is registered under — the host computes it from
    /// its own ignore rules, so the guest is handed the answer and never
    /// asked the question (§19.6).
    ///
    /// It carries no `logon`: a watcher *observes*, producing none of the
    /// developer's files, so §19.2's rule puts it on the agent identity —
    /// which also makes coverage complete by construction rather than
    /// bounded by what one account can traverse.
    OpenWatch {
        id: u32,
        path: String,
        #[serde(default)]
        prune: Vec<String>,
    },
    /// Follow the Windows event log (XML-rendered events as DATA frames).
    /// `filter` is an XPath query, default `*` on the System channel.
    ///
    /// It carries no [`Logon`]: the event log is machine-scoped and its ACLs
    /// assume an administrator, so an ordinary login would get a silently
    /// empty Security channel. A stated agent-identity read beats a quiet
    /// empty one (§19.5).
    OpenEventLog {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<String>,
    },
    /// Set the guest clipboard. An agent advertising
    /// [`features::CLIPBOARD_REPLY`] answers [`AgentMsg::ClipboardSet`] or
    /// [`AgentMsg::ClipboardFailed`]; an older one answers nothing on success.
    SetClipboard {
        text: String,
    },
    /// Ask for the guest clipboard; the agent replies [`AgentMsg::Clipboard`]
    /// (or, with [`features::CLIPBOARD_REPLY`], [`AgentMsg::ClipboardFailed`]).
    GetClipboard,
    /// Start periodic [`AgentMsg::Metrics`].
    SubscribeMetrics {
        interval_secs: u64,
    },
    UnsubscribeMetrics,
    /// Ask for the guest's network interfaces; the agent replies
    /// [`AgentMsg::NetInfo`].
    NetInfo,
    /// Ask for structured OS information; the agent replies
    /// [`AgentMsg::OsInfo`].
    OsInfo,
    /// Ask how many processes of the tree `tree` (an [`HostMsg::OpenExec`]
    /// `tree`) are still alive; the agent replies [`AgentMsg::TreeStatus`].
    /// A tree the agent has no record of has none: it never existed, every
    /// member has exited, or the guest restarted since.
    TreeStatus {
        tree: String,
    },
    /// Shut the guest down. The agent replies [`AgentMsg::ShuttingDown`]
    /// *before* executing (the reply may be the last bytes on the wire); the
    /// host must treat a vanishing connection after this as success.
    Shutdown {
        mode: ShutdownMode,
    },
    /// Set the guest's system clock to `unix_ms`, milliseconds since the Unix
    /// epoch, UTC. The agent replies [`AgentMsg::TimeSet`] once the clock is
    /// set, or [`AgentMsg::TimeSetFailed`] naming why it could not be. Only
    /// sent to an agent advertising [`features::SET_TIME`].
    SetTime {
        unix_ms: i64,
    },
    /// Ask for the guest's system clock; the agent replies [`AgentMsg::Time`].
    /// Only sent to an agent advertising [`features::GET_TIME`].
    GetTime,
    /// Make Windows log `logon`'s account on at the console at boot and after
    /// a logoff (apps console H7): the password is stored as the LSA secret
    /// `DefaultPassword`, never as a registry value, and the Winlogon values
    /// `AutoAdminLogon`, `DefaultUserName` and `DefaultDomainName` are set.
    /// A plain `DefaultPassword` value and `AutoLogonCount` are removed, and
    /// the policy `EnableFirstLogonAnimation` is set to 0 so the first
    /// sign-in animation of a fresh account does not cover the desktop.
    /// Written only where they differ. The agent replies
    /// [`AgentMsg::AutologonSet`] or [`AgentMsg::AutologonFailed`]. Only sent
    /// to an agent advertising [`features::AUTOLOGON`]; `elevated` is unused.
    SetAutologon {
        logon: Logon,
    },
    /// Ask who is logged on at the console session; the agent replies
    /// [`AgentMsg::ConsoleSession`]. Only sent to an agent advertising
    /// [`features::AUTOLOGON`].
    ConsoleSession,
    /// Open a **shared app** session on channel `id` (PRD §20), which then
    /// carries length-prefixed [`app`] records rather than raw bytes. For
    /// waypipe and X11 the agent sets up the guest-side endpoint and starts
    /// `argv` as `logon` in `cwd` with `env` applied over that identity's
    /// environment; the program's exit ends the session with
    /// [`AgentMsg::Exited`]. `logon` is who the program runs as; absent is
    /// the agent identity.
    OpenApp {
        id: u32,
        #[serde(flatten)]
        mode: app::AppMode,
        #[serde(default)]
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logon: Option<Logon>,
        /// Request [`app::AppRecord::Diagnostic`] for waypipe's own stderr.
        /// Only sent when the agent advertises [`features::APP_LOG_SPLIT`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        split_logs: bool,
    },
    /// Open one transport connection of the app session `app` as a raw byte
    /// channel `id`. For waypipe and X11 it adopts the oldest guest-side
    /// connection parked under an [`app::AppRecord::Pending`]; with none
    /// parked the open fails. A console session has no connections and
    /// refuses it. Either side's EOF half-closes, as for exec.
    OpenAppConn {
        id: u32,
        app: u32,
    },
    /// Grant the guest more send credit on a channel.
    WindowAdjust {
        id: u32,
        bytes: u64,
    },
    /// Tear down a channel (kills the terminal/exec process, stops a tail,
    /// releases a file session's handles). The agent must not send further
    /// frames for `id`.
    Close {
        id: u32,
    },
    Ping,
}

/// Messages the agent sends to the host (channel 0, JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AgentMsg {
    /// Handshake reply; `token` echoes [`HostMsg::Hello`]. `features` lists
    /// what this agent supports on this guest (see [`features`]).
    Hello {
        proto_version: u32,
        agent_version: String,
        os: String,
        features: Vec<String>,
        token: String,
        /// This agent process, picked fresh each time it starts and repeated
        /// in every [`AgentMsg::Pong`]. A host whose ping is answered under a
        /// different instance knows the agent it handshook has been replaced
        /// on the same channel (a service restart, a guest reboot QEMU's
        /// chardev outlived) and re-handshakes. Absent from older agents and
        /// the legacy tier, which a host cannot tell apart across a restart.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
    },
    /// A channel opened by the host is live (terminal spawned, exec started,
    /// file session ready, tail/eventlog following).
    Opened { id: u32 },
    /// The channel's process ended (terminal shell exit, exec exit).
    /// `code` is the exit code, or `128 + signal` on Unix signal death.
    Exited { id: u32, code: i32 },
    /// No more guest->host bytes on this channel, and the channel stays
    /// open: the mirror of [`HostMsg::Eof`], and the one message §19 adds in
    /// this direction. It gives `exec` stdout a clean end without tearing the
    /// channel down.
    ///
    /// It is a message, not a channel open, so the guest still never
    /// initiates a stream (ADR-0013).
    Eof { id: u32 },
    /// Periodic sample after [`HostMsg::SubscribeMetrics`].
    Metrics {
        cpu_pct: f32,
        mem_used: u64,
        mem_total: u64,
        disks: Vec<DiskUsage>,
    },
    /// Guest clipboard contents (reply to `get_clipboard`, or spontaneous on
    /// guest-side clipboard change).
    Clipboard { text: String },
    /// The text of a [`HostMsg::SetClipboard`] is on the guest clipboard
    /// (only from an agent advertising [`features::CLIPBOARD_REPLY`]).
    ClipboardSet,
    /// A clipboard request could not be served, and why — e.g. nobody is
    /// logged on to a Windows guest's desktop (only from an agent
    /// advertising [`features::CLIPBOARD_REPLY`]).
    ClipboardFailed { msg: String },
    /// Reply to [`HostMsg::NetInfo`].
    NetInfo { interfaces: Vec<NetInterface> },
    /// Reply to [`HostMsg::OsInfo`].
    OsInfo { info: OsInfo },
    /// Reply to [`HostMsg::TreeStatus`]: how many processes of `tree` are
    /// alive, zero once the tree has drained.
    TreeStatus { tree: String, alive: u32 },
    /// Ack of [`HostMsg::Shutdown`], sent just before the agent executes it.
    ShuttingDown { mode: ShutdownMode },
    /// Reply to [`HostMsg::SetTime`]: the guest clock is set.
    TimeSet,
    /// Reply to [`HostMsg::SetTime`]: the guest clock could not be set.
    TimeSetFailed { msg: String },
    /// Reply to [`HostMsg::GetTime`]: the guest's system clock, milliseconds
    /// since the Unix epoch, UTC.
    Time { unix_ms: i64 },
    /// Reply to [`HostMsg::SetAutologon`]: the values are in place.
    /// `changed` is false when every one of them already was, so Windows has
    /// nothing new to read at the next boot.
    AutologonSet { changed: bool },
    /// Reply to [`HostMsg::SetAutologon`]: the values could not be set.
    AutologonFailed { msg: String },
    /// Reply to [`HostMsg::ConsoleSession`]: the account logged on at the
    /// console session as `DOMAIN\user`, or `None` when nobody is (the logon
    /// screen, or a boot whose logon has not finished).
    ConsoleSession {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
    },
    /// Grant the host more send credit on a channel.
    WindowAdjust { id: u32, bytes: u64 },
    /// A channel failed (`id` set) or the agent hit a channel-less error.
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u32>,
        msg: String,
    },
    /// Reply to [`HostMsg::Ping`], naming the agent process that answered
    /// (see [`AgentMsg::Hello`]'s `instance`).
    Pong {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
    },
}

/// One mounted filesystem in [`AgentMsg::Metrics`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskUsage {
    /// Mount point (Unix) or drive root like `C:\` (Windows).
    pub mount: String,
    pub used: u64,
    pub total: u64,
}

/// How [`HostMsg::Shutdown`] should bring the guest down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShutdownMode {
    /// Power the guest off.
    Powerdown,
    Reboot,
    /// Stop the OS without powering off. Guests without a distinct halt
    /// (Windows) treat this as `Powerdown`.
    Halt,
}

/// One guest NIC in [`AgentMsg::NetInfo`]. Loopback is excluded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetInterface {
    pub name: String,
    /// Lowercase colon-separated MAC, absent for interfaces without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    /// Dotted-quad IPv4 addresses (no prefix length).
    #[serde(default)]
    pub ipv4: Vec<String>,
    /// IPv6 addresses (no prefix length, no zone).
    #[serde(default)]
    pub ipv6: Vec<String>,
}

/// Reply payload of [`AgentMsg::OsInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsInfo {
    /// Machine-readable OS id: os-release `ID` on Linux, `"windows"` on
    /// Windows.
    pub id: String,
    /// Human-readable OS name (os-release `PRETTY_NAME` / registry
    /// `ProductName`).
    pub name: String,
    /// OS version string (os-release `VERSION_ID` / Windows display version).
    pub version: String,
    /// Kernel release (`uname -r` / `major.minor.build`).
    pub kernel: String,
    /// Machine architecture (`uname -m` style: `x86_64`, `aarch64`, …).
    pub arch: String,
    pub hostname: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoding_a_burst_leaves_the_unread_tail_in_place() {
        let frame = encode_frame(FrameKind::Data, 7, b"");
        let mut decoder = FrameDecoder::new();
        decoder.push(&frame.repeat(5000));
        let start = decoder.buf.as_ptr();
        for i in 1..5000 {
            assert_eq!(decoder.next_frame().unwrap().channel, 7);
            assert_eq!(decoder.buf.as_ptr(), start.wrapping_add(i * frame.len()));
        }
        decoder.push(&frame);
        assert!(decoder.next_frame().is_some());
        assert!(decoder.next_frame().is_some());
        assert!(decoder.next_frame().is_none());
    }

    #[test]
    fn hostile_headers_resync_to_valid_frame() {
        let mut decoder = FrameDecoder::new();
        let mut wire = Vec::new();
        for _ in 0..100_000 {
            wire.extend_from_slice(&MAGIC);
            wire.extend_from_slice(&u32::MAX.to_le_bytes());
            wire.extend_from_slice(&[255; 5]);
        }
        wire.extend(encode_frame(FrameKind::Data, 7, b"ok"));
        decoder.push(&wire);
        let frame = decoder.next_frame().unwrap();
        assert_eq!(frame.payload, b"ok");
        assert!(decoder.buf.is_empty());
        decoder.push(&wire[..wire.len() - 1]);
        assert!(decoder.next_frame().is_none());
        assert!(decoder.buf.len() <= HEADER_LEN + 2);
    }

    /// `open_app` flattens its mode beside the channel id, and both opens
    /// round-trip through the spelling the agent and the daemon share.
    #[test]
    fn app_opens_round_trip() {
        let open = HostMsg::OpenApp {
            id: 7,
            mode: app::AppMode::X11 {
                cookie: "ab".repeat(16),
            },
            argv: vec!["xeyes".into()],
            env: vec![],
            cwd: None,
            logon: None,
            split_logs: false,
        };
        let json = serde_json::to_string(&open).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{{"cmd":"open_app","id":7,"mode":"x11","cookie":"{}","argv":["xeyes"]}}"#,
                "ab".repeat(16)
            )
        );
        assert_eq!(serde_json::from_str::<HostMsg>(&json).unwrap(), open);
        assert!(
            !json.contains("split_logs"),
            "older agents see the original open"
        );
        let mut split = serde_json::to_value(&open).unwrap();
        split["split_logs"] = true.into();
        assert!(matches!(
            serde_json::from_value::<HostMsg>(split).unwrap(),
            HostMsg::OpenApp {
                split_logs: true,
                ..
            }
        ));
        // RDP RemoteApp is gone from the vocabulary (apps console AC12).
        assert!(
            serde_json::from_str::<HostMsg>(r#"{"cmd":"open_app","id":1,"mode":"rdp"}"#).is_err()
        );
        let conn = HostMsg::OpenAppConn { id: 9, app: 7 };
        let json = serde_json::to_string(&conn).unwrap();
        assert_eq!(json, r#"{"cmd":"open_app_conn","id":9,"app":7}"#);
        assert_eq!(serde_json::from_str::<HostMsg>(&json).unwrap(), conn);
    }

    fn roundtrip<T>(v: &T) -> T
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        serde_json::from_str(&serde_json::to_string(v).unwrap()).unwrap()
    }

    #[test]
    fn frame_roundtrips() {
        let wire = encode_frame(FrameKind::Data, 7, b"hello");
        let mut dec = FrameDecoder::new();
        dec.push(&wire);
        let f = dec.next_frame().unwrap();
        assert_eq!(f.kind, FrameKind::Data);
        assert_eq!(f.channel, 7);
        assert_eq!(f.payload, b"hello");
        assert!(dec.next_frame().is_none());
    }

    #[test]
    fn decoder_handles_split_delivery() {
        let wire = encode_frame(FrameKind::DataErr, 3, &[9u8; 1000]);
        let mut dec = FrameDecoder::new();
        for chunk in wire.chunks(13) {
            dec.push(chunk);
        }
        let f = dec.next_frame().unwrap();
        assert_eq!(f.kind, FrameKind::DataErr);
        assert_eq!(f.payload.len(), 1000);
    }

    #[test]
    fn decoder_rescans_past_garbage() {
        let mut wire = b"replayed junk from a snapshot \xff\x00".to_vec();
        wire.extend(encode_frame(FrameKind::Ctrl, 0, b"{}"));
        // And garbage *between* frames too.
        wire.extend(b"more noise");
        wire.extend(encode_frame(FrameKind::Data, 1, b"x"));
        let mut dec = FrameDecoder::new();
        dec.push(&wire);
        assert_eq!(dec.next_frame().unwrap().channel, 0);
        assert_eq!(dec.next_frame().unwrap().payload, b"x");
        assert!(dec.next_frame().is_none());
    }

    #[test]
    fn decoder_skips_false_magic_with_bad_header() {
        // A magic followed by an implausible kind byte must not wedge the
        // decoder: it skips a byte and finds the real frame behind it.
        let mut wire = Vec::new();
        wire.extend_from_slice(b"VMLB");
        wire.extend_from_slice(&(10u32).to_le_bytes());
        wire.push(0xEE); // invalid kind
        wire.extend_from_slice(&[0; 4]);
        wire.extend(encode_frame(FrameKind::Data, 2, b"real"));
        let mut dec = FrameDecoder::new();
        dec.push(&wire);
        let f = dec.next_frame().unwrap();
        assert_eq!(f.channel, 2);
        assert_eq!(f.payload, b"real");
    }

    #[test]
    fn decoder_skips_false_magic_with_oversize_len() {
        let mut wire = Vec::new();
        wire.extend_from_slice(b"VMLB");
        wire.extend_from_slice(&(u32::MAX).to_le_bytes());
        wire.push(1);
        wire.extend_from_slice(&[0; 4]);
        wire.extend(encode_frame(FrameKind::Ctrl, 0, b"[]"));
        let mut dec = FrameDecoder::new();
        dec.push(&wire);
        assert_eq!(dec.next_frame().unwrap().payload, b"[]");
    }

    #[test]
    fn decoder_keeps_partial_magic_tail() {
        let mut dec = FrameDecoder::new();
        dec.push(b"garbage garbage VM");
        assert!(dec.next_frame().is_none());
        // The trailing "VM" must survive the garbage drop so a magic split
        // across pushes still decodes.
        let rest = &encode_frame(FrameKind::Data, 5, b"ok")[4..];
        dec.push(b"LB"); // completes the magic...
        dec.push(rest); // ...followed by the rest of the frame
        let f = dec.next_frame().unwrap();
        assert_eq!(f.channel, 5);
        assert_eq!(f.payload, b"ok");
    }

    #[test]
    fn empty_payload_frames_work() {
        let wire = encode_frame(FrameKind::Data, 9, b"");
        let mut dec = FrameDecoder::new();
        dec.push(&wire);
        let f = dec.next_frame().unwrap();
        assert_eq!(f.channel, 9);
        assert!(f.payload.is_empty());
    }

    #[test]
    fn send_window_accounts_credit() {
        let mut w = SendWindow::new(10);
        assert_eq!(w.sendable(), 10);
        w.consume(10);
        assert_eq!(w.sendable(), 0);
        w.grant(INITIAL_WINDOW);
        assert_eq!(w.sendable(), MAX_PAYLOAD); // capped at one frame
    }

    #[test]
    fn recv_window_replenishes_at_threshold() {
        let mut w = RecvWindow::default();
        assert_eq!(w.recv(1000), None);
        let grant = w.recv(WINDOW_REPLENISH as usize).unwrap();
        assert_eq!(grant, 1000 + WINDOW_REPLENISH);
        assert_eq!(w.recv(8), None); // counter reset
    }

    #[test]
    fn host_msgs_roundtrip() {
        for m in [
            HostMsg::Hello {
                proto_version: PROTO_VERSION,
                token: "t0".into(),
            },
            HostMsg::OpenTerminal {
                id: 1,
                cols: 120,
                rows: 32,
                command: None,
                env: vec![],
                logon: None,
            },
            HostMsg::OpenTerminal {
                id: 2,
                cols: 80,
                rows: 24,
                command: Some(vec!["/bin/zsh".into(), "-l".into()]),
                env: vec![("LANG".into(), "en_GB.UTF-8".into())],
                logon: Some(Logon {
                    user: r"PROBE\dev".into(),
                    secret: "vmlab123!".into(),
                    elevated: true,
                }),
            },
            HostMsg::Resize {
                id: 1,
                cols: 132,
                rows: 43,
            },
            HostMsg::OpenExec {
                id: 3,
                argv: vec!["ls".into(), "-l".into()],
                env: vec![("K".into(), "v".into())],
                cwd: Some("/tmp".into()),
                logon: Some(Logon {
                    user: "dev".into(),
                    secret: "hunter2".into(),
                    elevated: false,
                }),
                tree: Some("pb-1".into()),
            },
            HostMsg::Eof { id: 3 },
            HostMsg::OpenFileOps { id: 4, logon: None },
            HostMsg::OpenFileOps {
                id: 5,
                logon: Some(Logon {
                    user: "dev".into(),
                    secret: "hunter2".into(),
                    elevated: false,
                }),
            },
            HostMsg::OpenTail {
                id: 6,
                path: "/var/log/syslog".into(),
                logon: None,
            },
            HostMsg::OpenEventLog {
                id: 7,
                filter: None,
            },
            HostMsg::OpenWatch {
                id: 8,
                path: "/home/dev/work".into(),
                prune: vec!["node_modules".into(), "target/debug".into()],
            },
            HostMsg::SetClipboard { text: "hi".into() },
            HostMsg::GetClipboard,
            HostMsg::SubscribeMetrics { interval_secs: 5 },
            HostMsg::UnsubscribeMetrics,
            HostMsg::NetInfo,
            HostMsg::OsInfo,
            HostMsg::TreeStatus {
                tree: "pb-1".into(),
            },
            HostMsg::Shutdown {
                mode: ShutdownMode::Reboot,
            },
            HostMsg::WindowAdjust {
                id: 4,
                bytes: 65536,
            },
            HostMsg::Close { id: 1 },
            HostMsg::Ping,
        ] {
            assert_eq!(roundtrip(&m), m);
        }
    }

    #[test]
    fn agent_msgs_roundtrip() {
        for m in [
            AgentMsg::Hello {
                proto_version: PROTO_VERSION,
                agent_version: "0.1.0".into(),
                os: "linux".into(),
                features: vec![features::TERMINAL.into(), features::EXEC.into()],
                token: "t0".into(),
                instance: Some("9f1c".into()),
            },
            AgentMsg::Opened { id: 1 },
            AgentMsg::Eof { id: 10 },
            AgentMsg::Exited { id: 1, code: 130 },
            AgentMsg::Metrics {
                cpu_pct: 12.5,
                mem_used: 1 << 30,
                mem_total: 4 << 30,
                disks: vec![DiskUsage {
                    mount: "/".into(),
                    used: 10,
                    total: 100,
                }],
            },
            AgentMsg::Clipboard {
                text: "clip".into(),
            },
            AgentMsg::ClipboardSet,
            AgentMsg::ClipboardFailed {
                msg: "no one is logged on".into(),
            },
            AgentMsg::NetInfo {
                interfaces: vec![NetInterface {
                    name: "eth0".into(),
                    mac: Some("52:54:00:12:34:56".into()),
                    ipv4: vec!["10.0.0.15".into()],
                    ipv6: vec!["fe80::5054:ff:fe12:3456".into()],
                }],
            },
            AgentMsg::OsInfo {
                info: OsInfo {
                    id: "ubuntu".into(),
                    name: "Ubuntu 24.04.2 LTS".into(),
                    version: "24.04".into(),
                    kernel: "6.8.0-45-generic".into(),
                    arch: "x86_64".into(),
                    hostname: "vm0".into(),
                },
            },
            AgentMsg::TreeStatus {
                tree: "pb-1".into(),
                alive: 2,
            },
            AgentMsg::ShuttingDown {
                mode: ShutdownMode::Powerdown,
            },
            AgentMsg::TimeSet,
            AgentMsg::TimeSetFailed {
                msg: "privilege not held".into(),
            },
            AgentMsg::WindowAdjust { id: 2, bytes: 1 },
            AgentMsg::Error {
                id: Some(9),
                msg: "no such file".into(),
            },
            AgentMsg::Error {
                id: None,
                msg: "bad frame".into(),
            },
            AgentMsg::Pong {
                instance: Some("9f1c".into()),
            },
            AgentMsg::Pong { instance: None },
        ] {
            assert_eq!(roundtrip(&m), m);
        }
    }

    /// An error from an older agent may still carry the `cause` field the
    /// removed tunnel vocabulary used; it parses, and the field is dropped.
    #[test]
    fn an_older_agents_error_cause_still_parses() {
        assert_eq!(
            serde_json::from_str::<AgentMsg>(
                r#"{"event":"error","id":4,"msg":"nope","cause":"connect_failed"}"#
            )
            .unwrap(),
            AgentMsg::Error {
                id: Some(4),
                msg: "nope".into(),
            }
        );
    }

    /// The instance an agent names itself by is additive both ways: an older
    /// agent's hello and pong parse with none, and a host built before it
    /// existed, whose pong carried no fields, still reads a newer agent's.
    #[test]
    fn the_agent_instance_is_optional_on_the_wire() {
        assert_eq!(
            serde_json::from_str::<AgentMsg>(r#"{"event":"pong"}"#).unwrap(),
            AgentMsg::Pong { instance: None }
        );
        assert_eq!(
            serde_json::to_string(&AgentMsg::Pong { instance: None }).unwrap(),
            r#"{"event":"pong"}"#
        );
        match serde_json::from_str::<AgentMsg>(
            r#"{"event":"hello","proto_version":2,"agent_version":"0.1.0","os":"linux","features":[],"token":"t"}"#,
        )
        .unwrap()
        {
            AgentMsg::Hello { instance, .. } => assert_eq!(instance, None),
            other => panic!("expected hello, got {other:?}"),
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "event", rename_all = "snake_case")]
        enum OlderHostView {
            Pong,
        }
        let newer = serde_json::to_string(&AgentMsg::Pong {
            instance: Some("9f1c".into()),
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<OlderHostView>(&newer).unwrap(),
            OlderHostView::Pong
        );
    }

    #[test]
    fn ctl_msgs_use_snake_case_tags() {
        assert_eq!(
            serde_json::to_string(&HostMsg::Ping).unwrap(),
            r#"{"cmd":"ping"}"#
        );
        assert_eq!(
            serde_json::to_string(&HostMsg::Resize {
                id: 1,
                cols: 80,
                rows: 24
            })
            .unwrap(),
            r#"{"cmd":"resize","id":1,"cols":80,"rows":24}"#
        );
        assert_eq!(
            serde_json::to_string(&AgentMsg::Opened { id: 3 }).unwrap(),
            r#"{"event":"opened","id":3}"#
        );
        assert_eq!(
            serde_json::to_string(&AgentMsg::ClipboardSet).unwrap(),
            r#"{"event":"clipboard_set"}"#
        );
        assert_eq!(
            serde_json::to_string(&AgentMsg::ClipboardFailed { msg: "x".into() }).unwrap(),
            r#"{"event":"clipboard_failed","msg":"x"}"#
        );
        assert_eq!(
            serde_json::to_string(&HostMsg::Shutdown {
                mode: ShutdownMode::Powerdown
            })
            .unwrap(),
            r#"{"cmd":"shutdown","mode":"powerdown"}"#
        );
        assert_eq!(
            serde_json::to_string(&HostMsg::NetInfo).unwrap(),
            r#"{"cmd":"net_info"}"#
        );
    }

    /// §19.5: two opens never carry a `logon`, each for a stated reason —
    /// a watcher observes rather than produces, and the event log is
    /// machine-scoped. The check is that the
    /// field cannot be set on them at all, which is what the wire shows.
    #[test]
    fn two_opens_carry_no_logon() {
        for (msg, wire) in [
            (
                HostMsg::OpenWatch {
                    id: 8,
                    path: "/home/dev/work".into(),
                    prune: vec![],
                },
                r#"{"cmd":"open_watch","id":8,"path":"/home/dev/work","prune":[]}"#,
            ),
            (
                HostMsg::OpenEventLog {
                    id: 10,
                    filter: None,
                },
                r#"{"cmd":"open_event_log","id":10}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&msg).unwrap(), wire);
        }
    }

    /// The absent case is the agent identity and must not put a null on the
    /// wire — an agent built before §19.2 still parses these, and a host
    /// built before it still parses an open that carries one.
    #[test]
    fn a_tree_name_is_a_short_plain_word() {
        assert!(valid_tree_name("pb-1700000000000-3"));
        assert!(valid_tree_name("a_b"));
        for bad in ["", "a/b", "..", "a b", "a\\b", &"x".repeat(65)] {
            assert!(!valid_tree_name(bad), "{bad:?}");
        }
    }

    /// An exec without a tree is the exact message an older agent parses,
    /// and an older host's open parses as one with no tree.
    #[test]
    fn an_exec_tree_is_optional_on_the_wire() {
        let old = r#"{"cmd":"open_exec","id":1,"argv":["true"],"env":[]}"#;
        let HostMsg::OpenExec { tree, .. } = serde_json::from_str(old).unwrap() else {
            panic!("not an exec");
        };
        assert_eq!(tree, None);
        let with = serde_json::to_string(&HostMsg::OpenExec {
            id: 1,
            argv: vec!["true".into()],
            env: vec![],
            cwd: None,
            logon: None,
            tree: Some("pb-1".into()),
        })
        .unwrap();
        assert_eq!(
            with,
            r#"{"cmd":"open_exec","id":1,"argv":["true"],"env":[],"tree":"pb-1"}"#
        );
    }

    #[test]
    fn a_logon_is_optional_and_self_contained() {
        assert_eq!(
            serde_json::to_string(&HostMsg::OpenTail {
                id: 6,
                path: "/var/log/syslog".into(),
                logon: None,
            })
            .unwrap(),
            r#"{"cmd":"open_tail","id":6,"path":"/var/log/syslog"}"#
        );
        assert_eq!(
            serde_json::to_string(&HostMsg::OpenExec {
                id: 3,
                argv: vec!["whoami".into()],
                env: vec![],
                cwd: None,
                logon: Some(Logon {
                    user: r"PROBE\dev".into(),
                    secret: "vmlab123!".into(),
                    elevated: true,
                }),
                tree: None,
            })
            .unwrap(),
            r#"{"cmd":"open_exec","id":3,"argv":["whoami"],"env":[],"logon":{"user":"PROBE\\dev","secret":"vmlab123!","elevated":true}}"#
        );
        // §19.2's "everything a person invokes": a file session is one of the
        // four opens that carry the triple, and it carries nothing else.
        assert_eq!(
            serde_json::to_string(&HostMsg::OpenFileOps {
                id: 4,
                logon: Some(Logon {
                    user: "dev".into(),
                    secret: "hunter2".into(),
                    elevated: false,
                }),
            })
            .unwrap(),
            r#"{"cmd":"open_file_ops","id":4,"logon":{"user":"dev","secret":"hunter2","elevated":false}}"#
        );
        // An open from a host that predates the field is the agent identity,
        // not a parse error.
        assert_eq!(
            serde_json::from_str::<HostMsg>(
                r#"{"cmd":"open_terminal","id":1,"cols":80,"rows":24}"#
            )
            .unwrap(),
            HostMsg::OpenTerminal {
                id: 1,
                cols: 80,
                rows: 24,
                command: None,
                env: vec![],
                logon: None,
            }
        );
    }

    #[test]
    fn control_encoding_checks_serialized_size_including_json_escaping() {
        let overhead = serde_json::to_vec(&HostMsg::SetClipboard {
            text: String::new(),
        })
        .unwrap()
        .len();
        let fitting = HostMsg::SetClipboard {
            text: "x".repeat(MAX_PAYLOAD - overhead),
        };
        let wire = encode_ctrl(&fitting).unwrap();
        let mut decoder = FrameDecoder::new();
        for bytes in wire.chunks(4093) {
            decoder.push(bytes);
        }
        let frame = decoder.next_frame().unwrap();
        assert_eq!(frame.payload.len(), MAX_PAYLOAD);
        assert_eq!(
            serde_json::from_slice::<HostMsg>(&frame.payload).unwrap(),
            fitting
        );
        for text in ["x".repeat(MAX_PAYLOAD - overhead + 1), "\0".repeat(12_000)] {
            let error = encode_ctrl(&HostMsg::SetClipboard { text }).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
            assert!(error.to_string().contains("maximum is 65536 bytes"));
        }
    }

    #[test]
    fn encode_ctrl_produces_a_channel0_ctrl_frame() {
        let wire = encode_ctrl(&HostMsg::Ping).unwrap();
        let mut dec = FrameDecoder::new();
        dec.push(&wire);
        let f = dec.next_frame().unwrap();
        assert_eq!(f.kind, FrameKind::Ctrl);
        assert_eq!(f.channel, 0);
        let m: HostMsg = serde_json::from_slice(&f.payload).unwrap();
        assert_eq!(m, HostMsg::Ping);
    }

    /// The legacy C agent parses and writes these by hand, so their JSON shape
    /// is pinned rather than left to serde's defaults.
    #[test]
    fn set_time_wire_shape() {
        assert_eq!(
            serde_json::to_value(HostMsg::SetTime {
                unix_ms: 1_760_000_000_123
            })
            .unwrap(),
            serde_json::json!({"cmd": "set_time", "unix_ms": 1_760_000_000_123_i64})
        );
        assert_eq!(
            serde_json::from_value::<AgentMsg>(serde_json::json!({"event": "time_set"})).unwrap(),
            AgentMsg::TimeSet
        );
        assert_eq!(
            serde_json::from_value::<AgentMsg>(
                serde_json::json!({"event": "time_set_failed", "msg": "no"})
            )
            .unwrap(),
            AgentMsg::TimeSetFailed { msg: "no".into() }
        );
    }

    #[test]
    fn autologon_wire_shape() {
        let logon = Logon {
            user: r"PROBE\dev".into(),
            secret: "pw".into(),
            elevated: false,
        };
        assert_eq!(
            serde_json::to_value(HostMsg::SetAutologon { logon }).unwrap(),
            serde_json::json!({"cmd": "set_autologon",
                "logon": {"user": "PROBE\\dev", "secret": "pw", "elevated": false}})
        );
        assert_eq!(
            serde_json::to_value(HostMsg::ConsoleSession).unwrap(),
            serde_json::json!({"cmd": "console_session"})
        );
        assert_eq!(
            serde_json::from_value::<AgentMsg>(
                serde_json::json!({"event": "autologon_set", "changed": true})
            )
            .unwrap(),
            AgentMsg::AutologonSet { changed: true }
        );
        assert_eq!(
            serde_json::from_value::<AgentMsg>(
                serde_json::json!({"event": "autologon_failed", "msg": "no"})
            )
            .unwrap(),
            AgentMsg::AutologonFailed { msg: "no".into() }
        );
        assert_eq!(
            serde_json::from_value::<AgentMsg>(serde_json::json!({"event": "console_session"}))
                .unwrap(),
            AgentMsg::ConsoleSession { user: None }
        );
    }

    #[test]
    fn get_time_wire_shape() {
        assert_eq!(
            serde_json::to_value(HostMsg::GetTime).unwrap(),
            serde_json::json!({"cmd": "get_time"})
        );
        assert_eq!(
            serde_json::to_value(AgentMsg::Time {
                unix_ms: 1_760_000_000_123
            })
            .unwrap(),
            serde_json::json!({"event": "time", "unix_ms": 1_760_000_000_123_i64})
        );
    }
}
