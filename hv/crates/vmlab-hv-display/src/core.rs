use crate::{
    Capabilities, Capture, FrameFlags, Message, Rect, SurfaceKind, invalid, protocol, receive, send,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::net::Shutdown;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::{
    fs::FileExt,
    net::{UnixListener, UnixStream},
};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// Connections one server holds at once, unfinished handshakes included. A
/// connection above the limit is refused.
pub const MAX_SESSIONS: usize = 64;
/// Connections that have not finished their handshake. One more closes the
/// oldest of them, so a client that speaks is never kept out by clients that
/// send nothing.
pub const MAX_HANDSHAKES: usize = 16;
/// The longest wait for one read of a handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Keys one connection may hold down at once. A connection that presses one
/// more is closed, so its record of held keys cannot grow without limit.
pub const MAX_HELD_KEYS: usize = 256;
/// Windows one server holds at once (apps console, W3). The window device
/// has at most 32 slots.
pub const MAX_WINDOWS: usize = 64;
/// Window subscriptions one connection may hold (W2). One more closes it.
pub const MAX_SUBSCRIPTIONS: usize = 64;
const ACCEPT_RETRY: Duration = Duration::from_millis(50);
const WARN_EVERY: Duration = Duration::from_secs(5);
/// How often a connection with the audio capability looks for new sound. The
/// sound device must not wake it: that would be a system call on its path.
const SOUND_POLL: Duration = Duration::from_millis(5);

/// Immutable snapshots or reusable allocations protected by publication leases.
#[derive(Clone)]
pub enum Pixels {
    Shm(Arc<Vec<u8>>),
    Dmabuf {
        fd: Arc<OwnedFd>,
        acquire: Option<Arc<OwnedFd>>,
    },
    /// A reusable allocation, lent only while its publication lease is valid.
    Leased {
        buffers: Arc<Vec<Arc<OwnedFd>>>,
        buffer: u32,
        acquire: Option<Arc<OwnedFd>>,
        lease: Arc<crate::BufferLease>,
        readback: Arc<dyn Fn() -> io::Result<Vec<u8>> + Send + Sync>,
        cpu: Option<Arc<Vec<u8>>>,
    },
}

type DmaDescriptors<'a> = (Vec<&'a Arc<OwnedFd>>, u32, Option<&'a Arc<OwnedFd>>);

impl Pixels {
    fn dma(&self) -> Option<DmaDescriptors<'_>> {
        match self {
            Self::Shm(_) => None,
            Self::Dmabuf { fd, acquire } => Some((vec![fd], 0, acquire.as_ref())),
            Self::Leased {
                buffers,
                buffer,
                acquire,
                ..
            } => Some((buffers.iter().collect(), *buffer, acquire.as_ref())),
        }
    }
    pub(crate) fn pin(&self) -> Option<Option<crate::BufferGuard>> {
        match self {
            Self::Leased { lease, .. } => lease.acquire().map(Some),
            _ => Some(None),
        }
    }
    /// A pin that a client keeps until its Release. See `acquire_revocable`.
    fn pin_for_client(
        &self,
        revoke: impl FnOnce() + Send + 'static,
    ) -> Option<Option<crate::BufferGuard>> {
        match self {
            Self::Leased { lease, .. } => lease.acquire_revocable(revoke).map(Some),
            _ => Some(None),
        }
    }
}

#[derive(Clone)]
pub struct Frame {
    pub flags: FrameFlags,
    /// Increment on reset or same-sized scanout replacement to force configure.
    /// Stable dma-buf clients instead track allocation identities and layout.
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub drm_fourcc: u32,
    pub modifier: u64,
    pub timestamp_ns: u64,
    pub damage: Vec<Rect>,
    pub pixels: Pixels,
}
impl Frame {
    pub fn full(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }
    fn validate(&self) -> io::Result<()> {
        if self.width == 0
            || self.height == 0
            || self.width > 16384
            || self.height > 16384
            || self.stride < self.width * 4
            || self.stride as u64 * self.height as u64 > 256 * 1024 * 1024
            || ![
                protocol::XRGB8888,
                protocol::ARGB8888,
                protocol::XBGR8888,
                protocol::ABGR8888,
            ]
            .contains(&self.drm_fourcc)
            || self.damage.len() > 65535
            || self.damage.iter().any(|r| {
                r.x as u64 + r.width as u64 > self.width as u64
                    || r.y as u64 + r.height as u64 > self.height as u64
            })
        {
            return Err(invalid("invalid frame geometry, format, or damage"));
        }
        if let Pixels::Shm(bytes) = &self.pixels
            && (bytes.len() != self.stride as usize * self.height as usize || self.modifier != 0)
        {
            return Err(invalid("invalid shm pixels"));
        }
        if let Pixels::Leased {
            buffers, buffer, ..
        } = &self.pixels
            && (buffers.is_empty() || buffers.len() > 16 || *buffer as usize >= buffers.len())
        {
            return Err(invalid("invalid dma-buf pool"));
        }
        Ok(())
    }
}

/// Take what a client gives to the microphone, until it ends.
fn take_microphone(stream: &UnixStream, feed: &dyn MicrophoneFeed) -> io::Result<()> {
    loop {
        match receive(stream)?.message {
            sound @ Message::Sound { .. } => feed.give(sound),
            _ => return Err(invalid("unexpected message for the microphone")),
        }
    }
}
/// Whether an error of `accept` says that the listener itself is unusable.
/// Every other error is about one connection or about a resource that can
/// come back (`EMFILE`, `ENFILE`, `ENOBUFS`, `ENOMEM`, `ECONNABORTED`).
fn accept_error_is_final(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EBADF | libc::EINVAL | libc::ENOTSOCK | libc::EOPNOTSUPP | libc::EFAULT)
    )
}

/// Device integration supplies snapshots and synchronized CPU readback.
/// Immutable dma-bufs stay unchanged while any Frame Arc exists. Leased buffers
/// instead exclude writes until all sampling guards have been released.
pub trait FrameSource: Send + Sync + 'static {
    fn frame(&self) -> io::Result<Frame>;
    fn readback(&self, frame: &Frame) -> io::Result<Vec<u8>>;
}
/// What the guest plays, for the connections with the audio capability.
pub trait SoundSource: Send + Sync + 'static {
    /// Hear everything that the guest plays from now on.
    fn listen(self: Arc<Self>) -> Box<dyn SoundTaker>;
}
/// The place of one connection in the sound. It never holds the guest up:
/// what it does not take in time it loses.
pub trait SoundTaker: Send {
    /// The next [`Message::Sound`], or `None` when it has them all.
    fn next(&mut self) -> Option<Message>;
    /// How many messages it has lost since the last call.
    fn lost(&mut self) -> u64;
}
/// The microphone of the guest, for the connections with the microphone
/// capability.
pub trait MicrophoneInput: Send + Sync + 'static {
    /// Takes the place of the host's microphone until the end of the feed.
    /// `None` while another connection has it.
    fn plug(self: Arc<Self>) -> Option<Box<dyn MicrophoneFeed>>;
}
/// The place of one connection at the microphone of the guest.
pub trait MicrophoneFeed: Send + Sync {
    /// The stream in which the guest records now.
    fn wanted(&self) -> Option<Capture>;
    /// Gives the guest a [`Message::Sound`]. It never waits, and drops what
    /// is not for the present stream.
    fn give(&self, sound: Message);
}
pub trait InputSink: Send + Sync + 'static {
    fn input(&self, message: Message);
}

/// The guest's virtual desktop as the window device's helper reports it
/// (apps console U10): the bounding rectangle of every guest monitor, in the
/// coordinates of the window positions. The guest's absolute pointer spans
/// this rectangle, so a window on a second monitor is reached through it and
/// not through the console's frame, which shows one monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Desktop {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    /// Premultiplied ARGB words in little-endian order, bytes B G R A.
    pub argb: Vec<u8>,
    pub x: i32,
    pub y: i32,
    pub visible: bool,
}

#[derive(Clone)]
struct PublishedCursor {
    current: Arc<Cursor>,
    seq: u64,
    shape_seq: u64,
    // RFB encodes visibility as a change in shape dimensions.
    rfb_seq: u64,
}

impl PublishedCursor {
    fn new() -> Self {
        Self {
            current: Arc::default(),
            seq: 1,
            shape_seq: 1,
            rfb_seq: 1,
        }
    }

    fn update(&mut self, cursor: Cursor) -> io::Result<bool> {
        let old = &self.current;
        let shape_changed = old.width != cursor.width
            || old.height != cursor.height
            || old.hot_x != cursor.hot_x
            || old.hot_y != cursor.hot_y
            || old.argb != cursor.argb;
        let visibility_changed = old.visible != cursor.visible;
        if !shape_changed && !visibility_changed && old.x == cursor.x && old.y == cursor.y {
            return Ok(false);
        }
        if shape_changed {
            validate_cursor(&cursor)?;
            self.shape_seq += 1;
        }
        if shape_changed || visibility_changed {
            self.rfb_seq += 1;
        }
        self.current = Arc::new(cursor);
        self.seq += 1;
        Ok(true)
    }
}

pub(crate) struct State {
    pub frame: Arc<Frame>,
    /// Sequence at the last frame replacement. A leased CpuCopy advances
    /// delivery (seq) without superseding a capture that has consumed damage.
    frame_seq: u64,
    pub seq: u64,
    cursor: PublishedCursor,
    pub leds: u32,
    pub led_seq: u64,
    /// The latest frame of each live window, by window id.
    windows: BTreeMap<u64, WindowEntry>,
    /// The cursor of the window device (W5): what a connection with a window
    /// subscription gets in place of the console's cursor.
    window_cursor: PublishedCursor,
    /// The guest desktop of the window device (U10), `None` until the helper
    /// writes one; window pointers then fall back to the console's frame.
    window_desktop: Option<Desktop>,
    revision: u64,
}
struct WindowEntry {
    frame: Arc<Frame>,
    /// Plus one on every publication of this window.
    seq: u64,
    /// The top left pixel of the window on the guest desktop (W4).
    position: (i32, i32),
}
struct Shared {
    closed: Arc<AtomicBool>,
    sessions: Mutex<Vec<SessionEntry>>,
    warned: Mutex<Option<Instant>>,
    capture: Mutex<()>,
    state: Mutex<State>,
    changed: Condvar,
    source: Arc<dyn FrameSource>,
    sound: std::sync::OnceLock<Arc<dyn SoundSource>>,
    microphone: std::sync::OnceLock<Arc<dyn MicrophoneInput>>,
    cpu_clients: AtomicUsize,
    viewers: AtomicUsize,
    accept_failures: AtomicU64,
    input: Arc<crate::input::InputQueue>,
    input_worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    held_input: Mutex<HeldInput>,
}
/// What each connection holds down in the guest, by connection.
#[derive(Default)]
struct HeldInput {
    next: u64,
    clients: BTreeMap<u64, Holding>,
}
#[derive(Default)]
struct Holding {
    keys: BTreeSet<String>,
    buttons: u32,
}
/// The input of one connection. It records the keys and the pointer buttons
/// that the connection holds down, and releases them in the guest when it
/// drops: a client that closes, fails or is closed by the server cannot leave
/// a key or a button down. A key that another connection also holds stays
/// down, and the buttons go back to what the other connections hold.
pub(crate) struct InputClient {
    server: DisplayServer,
    id: u64,
}
impl InputClient {
    pub(crate) fn send(&self, message: Message) -> io::Result<()> {
        let shared = &self.server.shared;
        match &message {
            Message::Key { qcode, down } => {
                // The record and the queue change under one lock, so that a
                // release at the end of another connection cannot pass a
                // press of this one.
                let mut held = shared.held_input.lock().unwrap();
                let mine = held.clients.entry(self.id).or_default();
                if !*down {
                    mine.keys.remove(qcode);
                } else if !mine.keys.contains(qcode) {
                    if mine.keys.len() >= MAX_HELD_KEYS {
                        return Err(invalid("too many keys held down"));
                    }
                    mine.keys.insert(qcode.clone());
                }
                shared.input.push(message)
            }
            Message::Buttons { mask } => {
                let mut held = shared.held_input.lock().unwrap();
                held.clients.entry(self.id).or_default().buttons = *mask;
                shared.input.push(message)
            }
            _ => shared.input.push(message),
        }
    }
}
impl Drop for InputClient {
    fn drop(&mut self) {
        let shared = &self.server.shared;
        let mut held = shared.held_input.lock().unwrap();
        let Some(mine) = held.clients.remove(&self.id) else {
            return;
        };
        // A push fails only when the server has stopped: no guest input then.
        for qcode in mine.keys {
            if !held
                .clients
                .values()
                .any(|other| other.keys.contains(&qcode))
            {
                let _ = shared.input.push(Message::Key { qcode, down: false });
            }
        }
        if mine.buttons != 0 {
            let mask = held
                .clients
                .values()
                .fold(0, |mask, other| mask | other.buttons);
            let _ = shared.input.push(Message::Buttons { mask });
        }
    }
}
struct SessionEntry {
    stream: Weak<UnixStream>,
    established: Arc<AtomicBool>,
}
/// One connection in the server's list. It leaves the list when this drops.
pub(crate) struct Session {
    stream: Arc<UnixStream>,
    established: Arc<AtomicBool>,
    shared: Arc<Shared>,
    read_timeout: Option<Duration>,
}
impl Session {
    /// The handshake is over: the connection is no longer one that
    /// `MAX_HANDSHAKES` may close, and its reads wait as long as before.
    pub(crate) fn established(&self) -> io::Result<()> {
        {
            // Under the list lock, so that a connection is either closed as
            // an unfinished handshake or established, never both.
            let _sessions = self.shared.sessions.lock().unwrap();
            self.established.store(true, Ordering::SeqCst);
        }
        self.stream.set_read_timeout(self.read_timeout)
    }
}
impl Drop for Shared {
    fn drop(&mut self) {
        self.input.close();
    }
}
#[derive(Clone)]
pub struct DisplayServer {
    shared: Arc<Shared>,
}
impl DisplayServer {
    pub fn new(source: Arc<dyn FrameSource>, sink: Arc<dyn InputSink>) -> io::Result<Self> {
        let frame = source.frame()?;
        frame.validate()?;
        let closed = Arc::new(AtomicBool::new(false));
        let input = Arc::new(crate::input::InputQueue::default());
        let messages = input.clone();
        let input_worker = std::thread::Builder::new()
            .name("display-input".into())
            .spawn(move || {
                while let Some(message) = messages.pop() {
                    sink.input(message);
                }
            })?;
        Ok(Self {
            shared: Arc::new(Shared {
                closed,
                sessions: Mutex::new(Vec::new()),
                warned: Mutex::new(None),
                capture: Mutex::new(()),
                state: Mutex::new(State {
                    frame: Arc::new(frame),
                    frame_seq: 1,
                    seq: 1,
                    cursor: PublishedCursor::new(),
                    leds: 0,
                    led_seq: 1,
                    windows: BTreeMap::new(),
                    window_cursor: PublishedCursor::new(),
                    window_desktop: None,
                    revision: 0,
                }),
                changed: Condvar::new(),
                source,
                sound: std::sync::OnceLock::new(),
                microphone: std::sync::OnceLock::new(),
                cpu_clients: AtomicUsize::new(0),
                viewers: AtomicUsize::new(0),
                accept_failures: AtomicU64::new(0),
                input,
                input_worker: Mutex::new(Some(input_worker)),
                held_input: Mutex::new(HeldInput::default()),
            }),
        })
    }
    /// Offer the audio capability. The first source stays.
    pub fn set_sound(&self, source: Arc<dyn SoundSource>) {
        let _ = self.shared.sound.set(source);
    }
    /// Offer the microphone capability. The first input stays.
    pub fn set_microphone(&self, input: Arc<dyn MicrophoneInput>) {
        let _ = self.shared.microphone.set(input);
    }
    /// Interrupt all sessions, including unfinished handshakes and blocked writes.
    pub fn shutdown(&self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.input.close();
        for stream in self
            .shared
            .sessions
            .lock()
            .unwrap()
            .drain(..)
            .filter_map(|s| s.stream.upgrade())
        {
            let _ = stream.shutdown(Shutdown::Both);
        }
        {
            let _state = self.shared.state.lock().unwrap();
            self.shared.changed.notify_all();
        }
        if let Some(worker) = self.shared.input_worker.lock().unwrap().take()
            && worker.thread().id() != std::thread::current().id()
        {
            let _ = worker.join();
        }
    }

    /// Enter a connection into the list, as an unfinished handshake. This is
    /// where `MAX_SESSIONS`, `MAX_HANDSHAKES` and `HANDSHAKE_TIMEOUT` apply.
    pub(crate) fn session(&self, stream: &UnixStream) -> io::Result<Session> {
        let session = Arc::new(stream.try_clone()?);
        let read_timeout = session.read_timeout()?;
        let established = Arc::new(AtomicBool::new(false));
        {
            let mut sessions = self.shared.sessions.lock().unwrap();
            if self.shared.closed.load(Ordering::SeqCst) {
                return Err(io::Error::other("display server has stopped"));
            }
            sessions.retain(|session| session.stream.strong_count() != 0);
            let unfinished = |entry: &SessionEntry| !entry.established.load(Ordering::SeqCst);
            if sessions.iter().filter(|entry| unfinished(entry)).count() >= MAX_HANDSHAKES
                && let Some(oldest) = sessions.iter().position(unfinished)
            {
                if let Some(stream) = sessions.remove(oldest).stream.upgrade() {
                    let _ = stream.shutdown(Shutdown::Both);
                }
                self.warn(format_args!(
                    "display: closed the oldest of {MAX_HANDSHAKES} unfinished handshakes"
                ));
            }
            if sessions.len() >= MAX_SESSIONS {
                self.warn(format_args!(
                    "display: refused a connection, {MAX_SESSIONS} are open"
                ));
                return Err(io::Error::other("too many display connections"));
            }
            sessions.push(SessionEntry {
                stream: Arc::downgrade(&session),
                established: established.clone(),
            });
        }
        session.set_read_timeout(Some(
            read_timeout.map_or(HANDSHAKE_TIMEOUT, |own| own.min(HANDSHAKE_TIMEOUT)),
        ))?;
        Ok(Session {
            stream: session,
            established,
            shared: self.shared.clone(),
            read_timeout,
        })
    }

    /// Warn, at most once per five seconds for the whole server.
    fn warn(&self, text: std::fmt::Arguments<'_>) {
        let now = Instant::now();
        let mut warned = self.shared.warned.lock().unwrap();
        if warned.is_none_or(|last| now.duration_since(last) >= WARN_EVERY) {
            *warned = Some(now);
            log::warn!("{text}");
        }
    }

    /// Connections that are open now, unfinished handshakes included.
    pub fn sessions(&self) -> usize {
        let sessions = self.shared.sessions.lock().unwrap();
        sessions
            .iter()
            .filter(|session| session.stream.strong_count() != 0)
            .count()
    }

    /// How many times an accept loop of this server got an error from
    /// `accept`, temporary or final.
    pub fn accept_failures(&self) -> u64 {
        self.shared.accept_failures.load(Ordering::SeqCst)
    }

    /// Capture the source once. No socket or client lock is acquired here.
    pub fn publish(&self) -> io::Result<()> {
        self.capture(false)
    }

    /// Capture the source once, and warn when that fails, at most once per
    /// five seconds for the whole server. The last valid frame stays.
    pub fn publish_or_warn(&self) {
        if let Err(error) = self.publish() {
            self.warn(format_args!(
                "display frame: {error}; the last valid frame stays"
            ));
        }
    }

    /// Publish a device flush without calling back into the locked device.
    pub fn publish_frame(&self, frame: Frame) -> io::Result<()> {
        frame.validate()?;
        self.replace(frame, false, None)
    }

    pub fn needs_cpu(&self) -> bool {
        self.shared.cpu_clients.load(Ordering::SeqCst) != 0
    }

    /// Whether a connected client wants frames. A client that connects gets a
    /// frame captured for it, so a source that costs much to capture can rest
    /// while there is none (card #3008).
    pub fn watched(&self) -> bool {
        self.shared.viewers.load(Ordering::SeqCst) != 0
    }

    pub(crate) fn viewer(&self) -> Viewer {
        self.shared.viewers.fetch_add(1, Ordering::SeqCst);
        Viewer(self.clone())
    }

    pub(crate) fn cpu_client(&self) -> CpuClient {
        self.shared.cpu_clients.fetch_add(1, Ordering::SeqCst);
        CpuClient(self.clone())
    }

    fn capture(&self, force: bool) -> io::Result<()> {
        // Keep capture order and publication order identical for dirty sources.
        let _capture = self.shared.capture.lock().unwrap();
        let frame_seq = self.shared.state.lock().unwrap().frame_seq;
        let frame = self.shared.source.frame()?;
        frame.validate()?;
        self.replace(frame, force, Some(frame_seq))
    }

    fn replace(&self, mut frame: Frame, force: bool, expected: Option<u64>) -> io::Result<()> {
        let mut state = self.shared.state.lock().unwrap();
        if expected.is_some_and(|seq| seq != state.frame_seq) {
            return Ok(());
        }
        let previous = &state.frame;
        if !force
            && frame.damage.is_empty()
            && (
                frame.generation,
                frame.width,
                frame.height,
                frame.stride,
                frame.drm_fourcc,
                frame.modifier,
                frame.flags,
            ) == (
                previous.generation,
                previous.width,
                previous.height,
                previous.stride,
                previous.drm_fourcc,
                previous.modifier,
                previous.flags,
            )
            && std::mem::discriminant(&frame.pixels) == std::mem::discriminant(&previous.pixels)
        {
            return Ok(());
        }
        if frame.flags != previous.flags {
            frame.damage = vec![frame.full()];
        }
        state.frame = Arc::new(frame);
        state.seq += 1;
        state.frame_seq = state.seq;
        state.revision += 1;
        self.shared.changed.notify_all();
        Ok(())
    }
    /// Publish a frame of one guest window (W3). Only the clients that
    /// subscribed to `window` get it, each on a surface of that window. The
    /// pixels are shared memory: the window device's frames are copied out
    /// of the region (W6).
    pub fn publish_window(&self, window: u64, frame: Frame) -> io::Result<()> {
        frame.validate()?;
        if window == 0 || !matches!(frame.pixels, Pixels::Shm(_)) {
            return Err(invalid("a window frame needs a window id and shm pixels"));
        }
        let mut state = self.shared.state.lock().unwrap();
        let live = state.windows.len();
        let entry = match state.windows.entry(window) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(_) if live >= MAX_WINDOWS => {
                return Err(invalid("too many windows"));
            }
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(WindowEntry {
                frame: Arc::new(frame.clone()),
                seq: 0,
                position: (0, 0),
            }),
        };
        entry.frame = Arc::new(frame);
        entry.seq += 1;
        state.revision += 1;
        self.shared.changed.notify_all();
        Ok(())
    }
    /// Set where a live window's top left pixel is on the guest desktop
    /// (W4). A `WindowPointer` of the window lands there plus its own
    /// position. Returns false when the window is not live.
    pub fn place_window(&self, window: u64, x: i32, y: i32) -> bool {
        let mut state = self.shared.state.lock().unwrap();
        match state.windows.get_mut(&window) {
            Some(entry) => {
                entry.position = (x, y);
                true
            }
            None => false,
        }
    }
    /// Publish the cursor of the window device (W5). Its position is not
    /// used: the pointer over an app window is the host's own. A connection
    /// that holds a window subscription gets this cursor in its CursorShape
    /// and CursorState, with the position 0, in place of the console's.
    pub fn set_window_cursor(&self, cursor: Cursor) -> io::Result<()> {
        let cursor = Cursor {
            x: 0,
            y: 0,
            ..cursor
        };
        let mut state = self.shared.state.lock().unwrap();
        if !state.window_cursor.update(cursor)? {
            return Ok(());
        }
        state.revision += 1;
        self.shared.changed.notify_all();
        Ok(())
    }
    /// Set the guest desktop of the window device (U10), or `None` when the
    /// helper has written none (before it starts, after a reset).
    pub fn set_window_desktop(&self, desktop: Option<Desktop>) {
        self.shared.state.lock().unwrap().window_desktop = desktop;
    }
    /// The desktop position of a pointer inside a window's surface (W4):
    /// the window's position plus the pointer clamped to the window, clamped
    /// to the guest desktop (U10) and given relative to its top left corner,
    /// or clamped to the console's frame while the helper has reported no
    /// desktop. None when the window is not live.
    fn window_pointer(&self, window: u64, x: u32, y: u32) -> Option<Message> {
        let state = self.shared.state.lock().unwrap();
        let entry = state.windows.get(&window)?;
        let desktop = state.window_desktop.unwrap_or(Desktop {
            x: 0,
            y: 0,
            width: state.frame.width,
            height: state.frame.height,
        });
        let along = |position: i32, offset: u32, size: u32, origin: i32, limit: u32| {
            let offset = i64::from(offset.min(size.saturating_sub(1)));
            (i64::from(position) + offset - i64::from(origin))
                .clamp(0, i64::from(limit.saturating_sub(1))) as u32
        };
        Some(Message::PointerAbs {
            x: along(
                entry.position.0,
                x,
                entry.frame.width,
                desktop.x,
                desktop.width,
            ),
            y: along(
                entry.position.1,
                y,
                entry.frame.height,
                desktop.y,
                desktop.height,
            ),
            width: desktop.width,
            height: desktop.height,
        })
    }
    /// The window has no slot any more: its subscribers get `WindowGone`.
    pub fn window_gone(&self, window: u64) {
        let mut state = self.shared.state.lock().unwrap();
        if state.windows.remove(&window).is_some() {
            state.revision += 1;
            self.shared.changed.notify_all();
        }
    }
    /// The ids of the live windows.
    pub fn windows(&self) -> Vec<u64> {
        self.shared
            .state
            .lock()
            .unwrap()
            .windows
            .keys()
            .copied()
            .collect()
    }
    pub fn set_cursor(&self, cursor: Cursor) -> io::Result<()> {
        let mut state = self.shared.state.lock().unwrap();
        if !state.cursor.update(cursor)? {
            return Ok(());
        }
        state.revision += 1;
        self.shared.changed.notify_all();
        Ok(())
    }
    pub fn set_leds(&self, mask: u32) {
        let mut state = self.shared.state.lock().unwrap();
        if state.leds == mask & 7 {
            return;
        }
        state.leds = mask & 7;
        state.led_seq += 1;
        state.revision += 1;
        self.shared.changed.notify_all();
    }
    pub(crate) fn snapshot(&self) -> (Arc<Frame>, u64, Arc<Cursor>, u64, u32, u64) {
        let s = self.shared.state.lock().unwrap();
        (
            s.frame.clone(),
            s.seq,
            s.cursor.current.clone(),
            s.cursor.rfb_seq,
            s.leds,
            s.led_seq,
        )
    }
    pub(crate) fn input_client(&self) -> InputClient {
        let mut held = self.shared.held_input.lock().unwrap();
        held.next += 1;
        InputClient {
            server: self.clone(),
            id: held.next,
        }
    }
    pub(crate) fn cpu_pixels(&self, frame: &Frame) -> io::Result<Vec<u8>> {
        let mut bytes = match &frame.pixels {
            Pixels::Shm(b) => b.as_ref().clone(),
            Pixels::Dmabuf { .. } => self.shared.source.readback(frame)?,
            Pixels::Leased { cpu, readback, .. } => match cpu {
                Some(bytes) => bytes.as_ref().clone(),
                None => readback()?,
            },
        };
        if bytes.len() != frame.stride as usize * frame.height as usize {
            return Err(invalid("invalid readback length"));
        }
        if matches!(frame.drm_fourcc, protocol::XBGR8888 | protocol::ABGR8888) {
            for row in bytes.chunks_mut(frame.stride as usize) {
                for pixel in row[..frame.width as usize * 4].as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
            }
        }
        Ok(bytes)
    }
    /// Accept until the listener fails for good or the server is shut down.
    /// Each connection has its own worker. The caller owns socket binding,
    /// permissions, and listener lifetime.
    pub fn serve(&self, listener: UnixListener, rfb: bool) -> io::Result<()> {
        self.serve_while(&listener, rfb, "display", |_| true, || true)
            .0
    }
    /// The accept loop. It runs while `running` says so and the server is not
    /// shut down, and starts one worker named `name` for each connection that
    /// `admit` lets in. An error of `accept` that can pass (no descriptor, no
    /// memory, a connection that was aborted) is waited out: the listener
    /// stays. Only an error that says the listener itself is unusable ends
    /// the loop, and is returned. A connection that gets no thread is closed.
    ///
    /// The workers that may still run are returned. Shut the server down
    /// before joining them.
    pub fn serve_while(
        &self,
        listener: &UnixListener,
        rfb: bool,
        name: &str,
        admit: impl Fn(&UnixStream) -> bool,
        running: impl Fn() -> bool,
    ) -> (io::Result<()>, Vec<std::thread::JoinHandle<()>>) {
        let mut workers = Vec::new();
        if let Err(error) = listener.set_nonblocking(true) {
            return (Err(error), workers);
        }
        let result = loop {
            if !running() || self.shared.closed.load(Ordering::SeqCst) {
                break Ok(());
            }
            let stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => {
                    self.shared.accept_failures.fetch_add(1, Ordering::SeqCst);
                    if accept_error_is_final(&error) {
                        break Err(error);
                    }
                    self.warn(format_args!("{name}: accept failed, trying again: {error}"));
                    std::thread::sleep(ACCEPT_RETRY);
                    continue;
                }
            };
            if !admit(&stream) {
                continue;
            }
            workers.retain(|worker: &std::thread::JoinHandle<()>| !worker.is_finished());
            let server = self.clone();
            let label = name.to_owned();
            let worker = std::thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || {
                    let result = if rfb {
                        server.serve_rfb(stream)
                    } else {
                        server.serve_native(stream)
                    };
                    if let Err(error) = result {
                        log::warn!("{label} client ended: {error}");
                    }
                });
            match worker {
                Ok(worker) => workers.push(worker),
                Err(error) => self.warn(format_args!(
                    "{name}: closed a connection, no thread for it: {error}"
                )),
            }
        };
        (result, workers)
    }
    pub fn serve_native(&self, stream: UnixStream) -> io::Result<()> {
        let session = self.session(&stream)?;
        let Message::Hello {
            version: protocol::VERSION,
            capabilities,
        } = receive(&stream)?.message
        else {
            return Err(invalid("expected display v1 Hello"));
        };
        session.established()?;
        let mut caps = Capabilities(capabilities.0 & Capabilities::ALL.0);
        // Sound has a connection of its own, so that no frame delays it.
        const BOTH: u32 = Capabilities::AUDIO | Capabilities::MICROPHONE;
        let microphone = self.shared.microphone.get();
        let mut sound = None;
        let mut feed: Option<Arc<dyn MicrophoneFeed>> = None;
        match caps.0 {
            Capabilities::AUDIO | BOTH => {
                sound = self.shared.sound.get().map(|s| s.clone().listen());
                if sound.is_none() {
                    caps.0 = 0;
                } else if microphone.is_none() {
                    caps.0 = Capabilities::AUDIO;
                }
            }
            Capabilities::MICROPHONE => {
                feed = microphone.and_then(|m| m.clone().plug()).map(Arc::from);
                if feed.is_none() {
                    caps.0 = 0;
                }
            }
            _ => caps.0 &= !BOTH,
        }
        let _cpu = (caps.has(Capabilities::FRAMES) && !caps.has(Capabilities::DMABUF_OK))
            .then(|| self.cpu_client());
        // Before the capture, so that no change after it is missed.
        let _viewer = caps.has(Capabilities::FRAMES).then(|| self.viewer());
        if caps.has(Capabilities::FRAMES) {
            // A source that fails now does not refuse the client: it gets
            // the last valid frame.
            self.publish_or_warn();
        }
        send(
            &stream,
            &Message::Hello {
                version: protocol::VERSION,
                capabilities: caps,
            },
            &[],
        )?;
        let local = Arc::new(Mutex::new(ClientState::default()));
        let reader = stream.try_clone()?;
        let state = local.clone();
        let server = self.clone();
        let given = feed.clone();
        let handle = std::thread::Builder::new().spawn(move || {
            let input = server.input_client();
            let result = match given {
                Some(feed) => take_microphone(&reader, &*feed),
                None => server.native_input(&reader, caps, &state, &input),
            };
            // The end of the connection, whatever ended it: release what it
            // held down in the guest.
            drop(input);
            {
                let mut local = state.lock().unwrap();
                local.closed = true;
                local.revision += 1;
            }
            let _state = server.shared.state.lock().unwrap();
            server.shared.changed.notify_all();
            let _ = reader.shutdown(Shutdown::Both);
            result
        })?;
        let result = match (sound, feed) {
            (Some(sound), _) => self.native_sound(&stream, &local, sound),
            (None, Some(feed)) => self.native_microphone(&stream, &local, &*feed),
            _ => self.native_frames(&stream, caps, &local, &session.stream),
        };
        let _ = stream.shutdown(Shutdown::Both);
        let input = handle
            .join()
            .map_err(|_| io::Error::other("display input thread panicked"))?;
        // The peer can close while the writer is sending an update, before
        // the input thread has marked the session closed.
        match result {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                ) => {}
            result => result?,
        }
        match input {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                ) =>
            {
                Ok(())
            }
            result => result,
        }
    }
    fn native_sound(
        &self,
        stream: &UnixStream,
        local: &Mutex<ClientState>,
        mut sound: Box<dyn SoundTaker>,
    ) -> io::Result<()> {
        while !local.lock().unwrap().closed && !self.shared.closed.load(Ordering::SeqCst) {
            while let Some(message) = sound.next() {
                // Only this thread waits for a slow client.
                send(stream, &message, &[])?;
            }
            let lost = sound.lost();
            if lost != 0 {
                self.warn(format_args!(
                    "display: a client was too slow for the sound of the guest and lost \
                     {lost} pieces of it"
                ));
            }
            std::thread::sleep(SOUND_POLL);
        }
        Ok(())
    }
    /// Tell the client whether the guest records.
    fn native_microphone(
        &self,
        stream: &UnixStream,
        local: &Mutex<ClientState>,
        feed: &dyn MicrophoneFeed,
    ) -> io::Result<()> {
        let mut told = None;
        while !local.lock().unwrap().closed && !self.shared.closed.load(Ordering::SeqCst) {
            let wanted = feed.wanted();
            if told != Some(wanted) {
                send(stream, &Message::Capture(wanted), &[])?;
                told = Some(wanted);
            }
            std::thread::sleep(SOUND_POLL);
        }
        Ok(())
    }
    fn native_input(
        &self,
        stream: &UnixStream,
        caps: Capabilities,
        local: &Mutex<ClientState>,
        input: &InputClient,
    ) -> io::Result<()> {
        loop {
            let msg = receive(stream)?.message;
            match msg {
                Message::Release {
                    surface_id,
                    buffer,
                    seq,
                } if caps.has(Capabilities::FRAMES) => {
                    let mut s = local.lock().unwrap();
                    let key = (surface_id, buffer, seq);
                    if s.held.remove(&key).is_none() && s.window_held.remove(&key).is_none() {
                        return Err(invalid("release does not match a held frame"));
                    }
                }
                Message::WindowSubscribe { window } if caps.has(Capabilities::WINDOWS) => {
                    let mut s = local.lock().unwrap();
                    if !s.subscriptions.contains(&window)
                        && s.subscriptions.len() >= MAX_SUBSCRIPTIONS
                    {
                        return Err(invalid("too many window subscriptions"));
                    }
                    s.subscriptions.insert(window);
                }
                Message::WindowUnsubscribe { window } if caps.has(Capabilities::WINDOWS) => {
                    local.lock().unwrap().subscriptions.remove(&window);
                }
                Message::WindowPointer { window, x, y }
                    if caps.has(Capabilities::WINDOWS) && caps.has(Capabilities::INPUT) =>
                {
                    // A window that ended between the client's move and this
                    // read is not an error: the move goes nowhere.
                    if let Some(pointer) = self.window_pointer(window, x, y) {
                        input.send(pointer)?;
                    }
                    continue;
                }
                Message::CpuCopy { surface_id } if caps.has(Capabilities::CPU_COPY) => {
                    {
                        let mut s = local.lock().unwrap();
                        // 0 is the state before the first configure and names no
                        // surface: ids start at 1. Without this a connection with
                        // no surface could force a capture for every client.
                        if s.surface == 0 {
                            return Err(invalid("CpuCopy before a configured surface"));
                        }
                        if s.surface != surface_id {
                            return Err(invalid("CpuCopy names stale surface"));
                        }
                        // Select CPU mode before seq advances: the frames worker reads
                        // both under the state lock, so it never sees the new seq
                        // without the mode and sends no dma-buf configure in between.
                        s.cpu_copy = true;
                    }
                    let mut state = self.shared.state.lock().unwrap();
                    if matches!(state.frame.pixels, Pixels::Leased { .. }) {
                        state.seq += 1;
                    } else {
                        drop(state);
                        self.capture(true)?;
                    }
                }
                Message::PointerAbs {
                    x,
                    y,
                    width: 0,
                    height: 0,
                } if caps.has(Capabilities::INPUT) && caps.has(Capabilities::POINTER_PIXELS) => {
                    let (frame, ..) = self.snapshot();
                    input.send(Message::PointerAbs {
                        x,
                        y,
                        width: frame.width,
                        height: frame.height,
                    })?;
                    continue;
                }
                Message::Key { .. }
                | Message::PointerAbs { .. }
                | Message::Buttons { .. }
                | Message::Scroll { .. }
                    if caps.has(Capabilities::INPUT) =>
                {
                    input.send(msg)?;
                    continue;
                }
                Message::RequestSize { width, height }
                    if caps.has(Capabilities::INPUT)
                        && (1..=16384).contains(&width)
                        && (1..=16384).contains(&height) =>
                {
                    input.send(msg)?;
                    continue;
                }
                _ => return Err(invalid("unexpected client message or missing capability")),
            }
            local.lock().unwrap().revision += 1;
            let _state = self.shared.state.lock().unwrap();
            self.shared.changed.notify_all();
        }
    }
    fn native_frames(
        &self,
        stream: &UnixStream,
        caps: Capabilities,
        local: &Arc<Mutex<ClientState>>,
        // What a revoked lease closes.
        peer: &Arc<UnixStream>,
    ) -> io::Result<()> {
        let mut ring: Vec<File> = Vec::new();
        let mut dma_buffers: Vec<Arc<OwnedFd>> = Vec::new();
        let mut geometry = None;
        // Surface ids are unique in a connection, the console's and the
        // windows' together, so FrameReady and Release name one surface.
        let mut next_surface = 0;
        let mut surface = 0;
        let mut client_windows: BTreeMap<u64, ClientWindow> = BTreeMap::new();
        let mut last = 0;
        let mut cursor_seen = (false, 0);
        let mut shape_seen = (false, 0);
        let mut led_seen = 0;
        let mut cpu_mode = !caps.has(Capabilities::DMABUF_OK);
        let mut cpu_client = None;
        loop {
            // One snapshot of both, state before local as in the wait below. CpuCopy
            // sets cpu_copy before it advances seq, so a new seq comes with the mode.
            // Keep metadata flowing when the ring is full without pinning skipped pixels.
            let (
                closed,
                cpu_copy,
                local_revision,
                frame,
                seq,
                cursor,
                cs,
                leds,
                ls,
                revision,
                windows,
            ) = {
                let s = self.shared.state.lock().unwrap();
                let l = local.lock().unwrap();
                let can_send_frame = caps.has(Capabilities::FRAMES) && l.held.len() < 3;
                // A connection with a window subscription shows app windows:
                // its cursor is the window device's (W5).
                let window_cursor = caps.has(Capabilities::WINDOWS) && !l.subscriptions.is_empty();
                let cursor = if window_cursor {
                    &s.window_cursor
                } else {
                    &s.cursor
                };
                let windows: Vec<SubscribedWindow> =
                    if caps.has(Capabilities::FRAMES) && caps.has(Capabilities::WINDOWS) {
                        l.subscriptions
                            .iter()
                            .map(|w| (*w, s.windows.get(w).map(|e| (e.frame.clone(), e.seq))))
                            .collect()
                    } else {
                        Vec::new()
                    };
                (
                    l.closed,
                    l.cpu_copy,
                    l.revision,
                    can_send_frame.then(|| s.frame.clone()),
                    s.seq,
                    cursor.clone(),
                    (window_cursor, cursor.seq),
                    s.leds,
                    s.led_seq,
                    s.revision,
                    windows,
                )
            };
            if closed || self.shared.closed.load(Ordering::SeqCst) {
                return Ok(());
            }
            if caps.has(Capabilities::CURSOR) && cs != cursor_seen {
                let shape = (cs.0, cursor.shape_seq);
                let cursor = &cursor.current;
                if shape != shape_seen {
                    send(
                        stream,
                        &Message::CursorShape {
                            width: cursor.width,
                            height: cursor.height,
                            hot_x: cursor.hot_x,
                            hot_y: cursor.hot_y,
                            argb: cursor.argb.clone(),
                        },
                        &[],
                    )?;
                    shape_seen = shape;
                }
                send(
                    stream,
                    &Message::CursorState {
                        x: cursor.x,
                        y: cursor.y,
                        visible: cursor.visible,
                    },
                    &[],
                )?;
                cursor_seen = cs;
            }
            if caps.has(Capabilities::INPUT) && ls != led_seen {
                send(stream, &Message::LedState { mask: leds }, &[])?;
                led_seen = ls;
            }
            self.window_frames(
                stream,
                caps,
                local,
                windows,
                &mut client_windows,
                &mut next_surface,
            )?;
            // CpuCopy always advances seq after it sets cpu_copy. Waiting for that seq
            // sends one CPU frame, not a stale one followed by the captured one.
            if let Some(frame) = frame
                && seq != last
            {
                cpu_mode |= cpu_copy;
                if cpu_copy && cpu_client.is_none() && caps.has(Capabilities::DMABUF_OK) {
                    cpu_client = Some(self.cpu_client());
                }
                let dma =
                    frame.pixels.dma().is_some() && caps.has(Capabilities::DMABUF_OK) && !cpu_mode;
                let stable = dma && caps.has(Capabilities::STABLE_BUFFERS);
                let geom = (
                    // Guest scanout flips can change generation while capture keeps
                    // the same output pool. Its descriptors identify the surface.
                    if stable { 0 } else { frame.generation },
                    frame.width,
                    frame.height,
                    frame.stride,
                    if !dma && frame.drm_fourcc == protocol::XBGR8888 {
                        protocol::XRGB8888
                    } else if !dma && frame.drm_fourcc == protocol::ABGR8888 {
                        protocol::ARGB8888
                    } else {
                        frame.drm_fourcc
                    },
                    if dma { frame.modifier } else { 0 },
                    dma,
                );
                let pin = if !dma && matches!(&frame.pixels, Pixels::Leased { .. }) {
                    Some(None)
                } else if dma {
                    // The producer waits for this pin until the client's Release.
                    // A client that sends none loses its connection, not the guest
                    // its GPU commands: the producer revokes the pin after a while.
                    let local = Arc::downgrade(local);
                    let peer = Arc::downgrade(peer);
                    let shared = Arc::downgrade(&self.shared);
                    frame.pixels.pin_for_client(move || {
                        if let Some(local) = local.upgrade() {
                            let held = {
                                let mut local = local.lock().unwrap();
                                local.closed = true;
                                local.revision += 1;
                                std::mem::take(&mut local.held)
                            };
                            log::warn!(
                                "display client closed: it kept {} direct frame(s) without \
                                 Release while the guest needed the buffer",
                                held.len()
                            );
                        }
                        if let Some(peer) = peer.upgrade() {
                            let _ = peer.shutdown(Shutdown::Both);
                        }
                        if let Some(shared) = shared.upgrade() {
                            let _state = shared.state.lock().unwrap();
                            shared.changed.notify_all();
                        }
                    })
                } else {
                    frame.pixels.pin()
                };
                let Some(pin) = pin else {
                    std::thread::park_timeout(Duration::from_millis(1));
                    continue;
                };
                let mut s = local.lock().unwrap();
                // A revocation empties `held` and sets `closed` under this lock.
                // A pin taken before it must not enter `held` after it.
                if s.closed {
                    return Ok(());
                }
                // Old dma-buf Frames stay alive until Release, even after reconfigure.
                if s.held.len() < 3 {
                    let mut buffers_changed = false;
                    if dma {
                        // Retain compatible allocations across flip-chain changes.
                        // The v1 descriptor limit bounds each connection's cache.
                        let buffers = frame.pixels.dma().unwrap().0;
                        if geometry != Some(geom) || !stable {
                            dma_buffers.clear();
                        }
                        let added: Vec<_> = buffers
                            .iter()
                            .filter(|fd| !dma_buffers.iter().any(|old| Arc::ptr_eq(fd, old)))
                            .map(|fd| (*fd).clone())
                            .collect();
                        buffers_changed = !added.is_empty();
                        if dma_buffers.len() + added.len() > 16 {
                            dma_buffers = buffers.into_iter().cloned().collect();
                        } else {
                            dma_buffers.extend(added);
                        }
                    }
                    let reconfigure =
                        geometry != Some(geom) || (dma && (!stable || buffers_changed));
                    if reconfigure {
                        next_surface += 1;
                        surface = next_surface;
                        s.surface = surface;
                        ring.clear();
                        if !dma {
                            dma_buffers.clear();
                            for _ in 0..3 {
                                ring.push(memfd(frame.stride as u64 * frame.height as u64)?);
                            }
                        }
                        geometry = Some(geom);
                    }
                    let index = if dma {
                        Some(if stable {
                            let (buffers, buffer, _) = frame.pixels.dma().unwrap();
                            dma_buffers
                                .iter()
                                .position(|fd| Arc::ptr_eq(fd, buffers[buffer as usize]))
                                .unwrap() as u32
                        } else {
                            0
                        })
                    } else {
                        (0..3).find(|i| !s.held.keys().any(|(sid, b, _)| *sid == surface && b == i))
                    };
                    if let Some(index) = index {
                        // Only dma-buf clients retain a producer lease through Release.
                        // CPU readback below owns its own transient lease.
                        let (dma_pin, cpu_pin) = if dma { (pin, None) } else { (None, pin) };
                        s.held
                            .insert((surface, index, seq), (frame.clone(), dma_pin));
                        drop(s);
                        if reconfigure {
                            let fds = if dma {
                                let (buffers, buffer, _) = frame.pixels.dma().unwrap();
                                if stable {
                                    dma_buffers.iter().map(|fd| fd.as_raw_fd()).collect()
                                } else {
                                    vec![buffers[buffer as usize].as_raw_fd()]
                                }
                            } else {
                                ring.iter().map(AsRawFd::as_raw_fd).collect()
                            };
                            send(
                                stream,
                                &Message::SurfaceConfigure {
                                    surface_id: surface,
                                    width: frame.width,
                                    height: frame.height,
                                    drm_fourcc: geom.4,
                                    stride: frame.stride,
                                    modifier: geom.5,
                                    kind: if dma {
                                        SurfaceKind::Dmabuf
                                    } else {
                                        SurfaceKind::Shm
                                    },
                                    buffers: fds.len() as u32,
                                },
                                &fds,
                            )?;
                        }
                        if !dma {
                            // Reset can destroy readback resources after this frame was captured.
                            let pixels = match self.cpu_pixels(&frame) {
                                Ok(pixels) => pixels,
                                Err(error)
                                    if error.kind() == io::ErrorKind::WouldBlock
                                        || self.shared.state.lock().unwrap().frame.generation
                                            != frame.generation =>
                                {
                                    local.lock().unwrap().held.remove(&(surface, index, seq));
                                    drop(cpu_pin);
                                    if error.kind() == io::ErrorKind::WouldBlock {
                                        std::thread::park_timeout(Duration::from_millis(1));
                                    }
                                    continue;
                                }
                                Err(error) => return Err(error),
                            };
                            ring[index as usize].write_all_at(&pixels, 0)?;
                            drop(cpu_pin);
                            // Shm has its own immutable storage; it need not stall the guest.
                        }
                        let sync = if dma {
                            frame
                                .pixels
                                .dma()
                                .unwrap()
                                .2
                                .map(|fd| vec![fd.as_raw_fd()])
                                .unwrap_or_default()
                        } else {
                            vec![]
                        };
                        // A skipped frame may have damaged pixels outside the latest damage list.
                        let damage = if reconfigure || seq != last + 1 || cpu_copy {
                            vec![frame.full()]
                        } else {
                            frame.damage.clone()
                        };
                        send(
                            stream,
                            &Message::FrameReady {
                                flags: if caps.has(Capabilities::FRAME_FLAGS) {
                                    frame.flags
                                } else {
                                    FrameFlags::default()
                                },
                                surface_id: surface,
                                buffer: index,
                                seq,
                                timestamp_ns: frame.timestamp_ns,
                                damage,
                            },
                            &sync,
                        )?;
                        last = seq;
                        // Readback remains selected for this connection.
                        if cpu_copy {
                            local.lock().unwrap().cpu_copy = false;
                        }
                    }
                }
            }
            // The reader drops its local lock before taking state to notify.
            // Checking both revisions under state prevents lost wakeups on Release.
            let state = self.shared.state.lock().unwrap();
            if state.revision == revision
                && local.lock().unwrap().revision == local_revision
                && !self.shared.closed.load(Ordering::SeqCst)
            {
                drop(self.shared.changed.wait(state).unwrap());
            }
        }
    }
}
#[derive(Default)]
struct ClientState {
    held: BTreeMap<(u64, u32, u64), HeldFrame>,
    /// Window frames the client holds, with the window of each (W3).
    window_held: BTreeMap<(u64, u32, u64), u64>,
    /// The windows the client asked for (W2).
    subscriptions: BTreeSet<u64>,
    closed: bool,
    cpu_copy: bool,
    surface: u64,
    revision: u64,
}
/// One window's surface on one connection.
#[derive(Default)]
struct ClientWindow {
    surface: u64,
    geometry: Option<(u64, u32, u32, u32, u32)>,
    ring: Vec<File>,
    last: u64,
}
/// Frames a connection holds of one window at most, as of the console.
const WINDOW_RING: u32 = 3;

impl DisplayServer {
    /// Send what changed in the subscribed windows: a `WindowGone` for a
    /// window that ended, and for a new frame a `WindowConfigure` when its
    /// geometry is new and a `FrameReady`. A window whose three buffers are
    /// all held waits for a Release.
    fn window_frames(
        &self,
        stream: &UnixStream,
        caps: Capabilities,
        local: &Mutex<ClientState>,
        windows: Vec<SubscribedWindow>,
        client_windows: &mut BTreeMap<u64, ClientWindow>,
        next_surface: &mut u64,
    ) -> io::Result<()> {
        // An unsubscribed window is forgotten without a message.
        client_windows.retain(|id, _| windows.iter().any(|(w, _)| w == id));
        for (window, entry) in windows {
            let Some((frame, seq)) = entry else {
                if client_windows.remove(&window).is_some() {
                    local.lock().unwrap().subscriptions.remove(&window);
                    send(stream, &Message::WindowGone { window }, &[])?;
                }
                continue;
            };
            let client = client_windows.entry(window).or_default();
            let Pixels::Shm(bytes) = &frame.pixels else {
                continue;
            };
            if seq == client.last {
                continue;
            }
            let geometry = (
                frame.generation,
                frame.width,
                frame.height,
                frame.stride,
                frame.drm_fourcc,
            );
            let mut s = local.lock().unwrap();
            if s.window_held.values().filter(|w| **w == window).count() >= WINDOW_RING as usize {
                continue;
            }
            let reconfigure = client.geometry != Some(geometry);
            if reconfigure {
                *next_surface += 1;
                client.surface = *next_surface;
                client.ring = (0..WINDOW_RING)
                    .map(|_| memfd(frame.stride as u64 * frame.height as u64))
                    .collect::<io::Result<_>>()?;
                client.geometry = Some(geometry);
            }
            let surface = client.surface;
            let Some(index) = (0..WINDOW_RING).find(|i| {
                !s.window_held
                    .keys()
                    .any(|(sid, b, _)| *sid == surface && b == i)
            }) else {
                continue;
            };
            s.window_held.insert((surface, index, seq), window);
            drop(s);
            if reconfigure {
                let fds: Vec<_> = client.ring.iter().map(AsRawFd::as_raw_fd).collect();
                send(
                    stream,
                    &Message::WindowConfigure {
                        window,
                        surface_id: surface,
                        width: frame.width,
                        height: frame.height,
                        drm_fourcc: frame.drm_fourcc,
                        stride: frame.stride,
                        modifier: 0,
                        kind: SurfaceKind::Shm,
                        buffers: WINDOW_RING,
                    },
                    &fds,
                )?;
            }
            client.ring[index as usize].write_all_at(bytes, 0)?;
            let damage = if reconfigure || seq != client.last + 1 {
                vec![frame.full()]
            } else {
                frame.damage.clone()
            };
            send(
                stream,
                &Message::FrameReady {
                    flags: if caps.has(Capabilities::FRAME_FLAGS) {
                        frame.flags
                    } else {
                        FrameFlags::default()
                    },
                    surface_id: surface,
                    buffer: index,
                    seq,
                    timestamp_ns: frame.timestamp_ns,
                    damage,
                },
                &[],
            )?;
            client.last = seq;
        }
        Ok(())
    }
}
type HeldFrame = (Arc<Frame>, Option<crate::BufferGuard>);
/// A subscribed window and its latest frame with its sequence, if it is live.
type SubscribedWindow = (u64, Option<(Arc<Frame>, u64)>);

/// A connection that wants frames.
pub(crate) struct Viewer(DisplayServer);
impl Drop for Viewer {
    fn drop(&mut self) {
        self.0.shared.viewers.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) struct CpuClient(DisplayServer);
impl Drop for CpuClient {
    fn drop(&mut self) {
        self.0.shared.cpu_clients.fetch_sub(1, Ordering::SeqCst);
    }
}
fn validate_cursor(cursor: &Cursor) -> io::Result<()> {
    Message::decode(
        &Message::CursorShape {
            width: cursor.width,
            height: cursor.height,
            hot_x: cursor.hot_x,
            hot_y: cursor.hot_y,
            argb: cursor.argb.clone(),
        }
        .encode()?,
    )?;
    Ok(())
}
fn memfd(size: u64) -> io::Result<File> {
    // SAFETY: The name is NUL-terminated and flags are valid for memfd_create.
    let fd = unsafe {
        libc::memfd_create(
            c"vmlab-frame".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: memfd_create returned a new descriptor, now owned by File.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size)?;
    // SAFETY: fcntl operates on a live file. Size seals prevent client truncation.
    if unsafe {
        libc::fcntl(
            fd,
            libc::F_ADD_SEALS,
            libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review F3 (docs/reviews/display.md): a shortage must not end a listener.
    #[test]
    fn only_a_broken_listener_ends_the_accept_loop() {
        for temporary in [
            libc::EMFILE,
            libc::ENFILE,
            libc::ENOBUFS,
            libc::ENOMEM,
            libc::ECONNABORTED,
            libc::EINTR,
            libc::EPERM,
        ] {
            assert!(!accept_error_is_final(&io::Error::from_raw_os_error(
                temporary
            )));
        }
        for last in [libc::EBADF, libc::EINVAL, libc::ENOTSOCK] {
            assert!(accept_error_is_final(&io::Error::from_raw_os_error(last)));
        }
    }
}
