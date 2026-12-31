//! vmlab-hv's native frame protocol (PRD §22, phase 2b; vmlab-hv's
//! phase-2 D7/D8) as vmlab consumes it: the client side of a vmlab-hv
//! machine's `display.sock`.
//!
//! The wire, the handshake and the descriptor passing are
//! [`vmlab_hv_display`]'s; this is what vmlab does with them. A frame arrives
//! as an index into a ring of shared-memory buffers the server configured,
//! with the rectangles that changed; the pixels are read straight out of that
//! buffer (`B G R x`, the RFB raw layout the recorder already consumes) and
//! the buffer is released at once, so the server never waits on vmlab. The
//! cursor arrives as its own shape and position rather than painted into the
//! frame.
//!
//! Three consumers, as vmlab has over RFB for QEMU (`crate::vnc`): a one-shot
//! [`capture`] for screenshots and vision, an [`InputConn`] for scripted keys
//! and pointer, and a [`NativeStream`] the console recorder reads. The
//! protocol client is blocking, so each runs on a thread of its own or on
//! the blocking pool.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use image::RgbImage;
use vmlab_hv_display::protocol::{ARGB8888, XRGB8888};
use vmlab_hv_display::{Capabilities, Client, FrameFlags, Message, Packet, SurfaceKind};

use crate::vnc::StreamEvent;

/// How long a connect waits for a socket that is about to appear: vmlab-hv
/// binds `display.sock` just after its control socket.
const CONNECT_PATIENCE: Duration = Duration::from_secs(3);

/// How long a capture waits for the frame the server owes every new client.
const FIRST_FRAME: Duration = Duration::from_secs(10);

/// How long an input connection waits for the server's Hello, and then for
/// room in the socket for one write. The sender holds the machine's input
/// lock for as long as it waits.
const INPUT_PATIENCE: Duration = Duration::from_secs(5);

/// Connect and handshake, retrying a socket that is not there yet. The
/// handshake as a whole takes `patience` at most.
fn connect(path: &Path, capabilities: u32, patience: Duration) -> Result<Client> {
    let deadline = Instant::now() + CONNECT_PATIENCE;
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return handshake(stream, capabilities, patience, path),
            Err(e)
                if Instant::now() < deadline
                    && matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                return Err(e).with_context(|| format!("connecting to {}", path.display()));
            }
        }
    }
}

/// The Hello exchange, given up after `patience`. A unix socket takes a
/// connection as soon as its listener exists, so a hypervisor that is
/// stopped or hung accepts and never answers. A read timeout bounds one read
/// and not the exchange, so a peer that sends a byte at a time would outlast
/// it: a watchdog shuts the socket down at the deadline, which ends whatever
/// read or write the handshake is in.
pub(crate) fn handshake(
    stream: UnixStream,
    capabilities: u32,
    patience: Duration,
    path: &Path,
) -> Result<Client> {
    let socket = stream
        .try_clone()
        .context("a second handle on the socket")?;
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::Builder::new()
        .name("vmlab-hv-hello".into())
        .spawn(move || {
            let late = matches!(
                wait.recv_timeout(patience),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            );
            if late {
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
            late
        })
        .context("spawning the vmlab-hv handshake watchdog")?;
    let client = Client::from_stream(stream, Capabilities(capabilities));
    drop(done);
    if watchdog.join().unwrap_or(true) {
        bail!(
            "vmlab-hv did not answer the display handshake on {} within {patience:?}",
            path.display()
        );
    }
    client.with_context(|| format!("vmlab-hv display handshake on {}", path.display()))
}

/// The largest surface side vmlab accepts, as vmlab-hv's server core and its
/// viewer do.
const MAX_SURFACE_SIDE: u32 = 16384;

/// The largest surface buffer vmlab accepts (`stride * height`), as
/// vmlab-hv's server core and its viewer do.
const MAX_SURFACE_BYTES: u64 = 256 << 20;

/// The most damage rectangles one frame may carry: the limit vmlab-hv's
/// server core holds its own frames to. The codec takes any count that fits
/// a message, about a million.
const MAX_DAMAGE_RECTS: usize = 65535;

/// How many bytes of pixels the damage of one frame may come to, as
/// `crate::vnc` allows one update. [`decode`] holds them all until the
/// batch goes to the recorder, and nothing else bounds their sum: every
/// rectangle may be the whole surface.
const MAX_DAMAGE_BYTES: u64 = 2 * MAX_SURFACE_BYTES;

/// The shared-memory surface the server last configured.
pub(crate) struct Surface {
    pub(crate) id: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: u32,
    pub(crate) buffers: Vec<File>,
}

impl Surface {
    /// A `SurfaceConfigure` and the buffers that came with it.
    pub(crate) fn configure(message: &Message, fds: Vec<std::os::fd::OwnedFd>) -> Result<Self> {
        let Message::SurfaceConfigure {
            surface_id,
            width,
            height,
            drm_fourcc,
            stride,
            kind,
            ..
        } = message
        else {
            bail!("not a surface configure: {message:?}");
        };
        if *kind != SurfaceKind::Shm {
            bail!("vmlab-hv offered a dma-buf surface vmlab did not ask for");
        }
        if *drm_fourcc != XRGB8888 && *drm_fourcc != ARGB8888 {
            bail!("vmlab-hv surface format {drm_fourcc:#x} is not XRGB8888");
        }
        // The peer is one machine's hypervisor process and this runs in the
        // lab daemon: every size is checked here, before any of them sizes
        // an allocation or is cut to the 16 bits the recorder's events carry.
        if *width == 0
            || *height == 0
            || *width > MAX_SURFACE_SIDE
            || *height > MAX_SURFACE_SIDE
            || u64::from(*stride) < u64::from(*width) * 4
            || fds.is_empty()
        {
            bail!("vmlab-hv surface {width}x{height} stride {stride} is malformed");
        }
        if u64::from(*stride) * u64::from(*height) > MAX_SURFACE_BYTES {
            bail!("vmlab-hv surface {width}x{height} stride {stride} exceeds 256 MiB");
        }
        let size = u64::from(*stride) * u64::from(*height);
        let buffers = fds
            .into_iter()
            .map(|fd| pixel_buffer(fd, size))
            .collect::<Result<_>>()?;
        Ok(Self {
            id: *surface_id,
            width: *width,
            height: *height,
            stride: *stride,
            buffers,
        })
    }

    /// The `w`x`h` region at `(x, y)` of buffer `index`, as `B G R x` rows.
    pub(crate) fn read(&self, index: u32, x: u32, y: u32, w: u32, h: u32) -> io::Result<Vec<u8>> {
        let file = self
            .buffers
            .get(index as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no such buffer"))?;
        let row = (w * 4) as usize;
        let mut out = vec![0u8; row * h as usize];
        if w == self.width && x == 0 && self.stride == self.width * 4 {
            file.read_exact_at(&mut out, u64::from(y) * u64::from(self.stride))?;
            return Ok(out);
        }
        for r in 0..h {
            let offset = u64::from(y + r) * u64::from(self.stride) + u64::from(x) * 4;
            let at = r as usize * row;
            file.read_exact_at(&mut out[at..at + row], offset)?;
        }
        Ok(out)
    }
}

/// A buffer descriptor the peer passed, taken only when it is shared memory
/// of at least `size` bytes. The pixels are read with `pread` on the lab
/// daemon's blocking pool, under no deadline, so a descriptor that the peer
/// chose from a file system that can block (FUSE, NFS, a pipe) would hold a
/// thread for as long as that file system liked. vmlab-hv sends memfds.
/// `F_GET_SEALS` answers only for shmem and hugetlbfs files — a memfd or a
/// tmpfs file — and is refused for every other descriptor, which is the test.
fn pixel_buffer(fd: std::os::fd::OwnedFd, size: u64) -> Result<File> {
    if let Err(e) = rustix::fs::fcntl_get_seals(&fd) {
        bail!("vmlab-hv passed a surface buffer that is not shared memory ({e})");
    }
    let file = File::from(fd);
    let len = file
        .metadata()
        .context("the size of a vmlab-hv surface buffer")?
        .len();
    if len < size {
        bail!("vmlab-hv passed a surface buffer of {len} bytes for a surface of {size}");
    }
    Ok(file)
}

/// One full frame from the machine's display, as RGB.
pub async fn capture(path: &Path) -> Result<RgbImage> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || capture_blocking(&path, FIRST_FRAME))
        .await
        .context("vmlab-hv capture task")?
}

fn capture_blocking(path: &Path, patience: Duration) -> Result<RgbImage> {
    // One deadline for the handshake and the frame: the socket being
    // connected says nothing about the server answering.
    let deadline = Instant::now() + patience;
    let client = connect(
        path,
        Capabilities::FRAMES | Capabilities::FRAME_FLAGS,
        patience,
    )?;
    let mut surface: Option<Surface> = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!(
                "no guest display output on {} within {patience:?}",
                path.display()
            );
        }
        client.stream().set_read_timeout(Some(remaining))?;
        let Packet { message, fds } = client
            .receive()
            .with_context(|| format!("waiting for a frame on {}", path.display()))?;
        match &message {
            Message::SurfaceConfigure { .. } => surface = Some(Surface::configure(&message, fds)?),
            Message::FrameReady {
                surface_id,
                buffer,
                seq,
                flags,
                ..
            } => {
                if flags.has(FrameFlags::PLACEHOLDER) {
                    client.release(*surface_id, *buffer, *seq)?;
                    continue;
                }
                let current = surface.as_ref().filter(|s| s.id == *surface_id);
                let Some(s) = current else {
                    client.release(*surface_id, *buffer, *seq)?;
                    continue;
                };
                // Shm pixels are complete whatever the damage says.
                let bgrx = s.read(*buffer, 0, 0, s.width, s.height)?;
                client.release(*surface_id, *buffer, *seq)?;
                return Ok(rgb_from_bgrx(s.width, s.height, &bgrx));
            }
            _ => {}
        }
    }
}

/// `B G R x` pixels as an RGB image.
fn rgb_from_bgrx(width: u32, height: u32, bgrx: &[u8]) -> RgbImage {
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for px in bgrx.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    RgbImage::from_raw(width, height, rgb).expect("one pixel per four bytes")
}

/// A pointer button's bit in the protocol's held-button mask.
pub fn button_bit(button: &str) -> Result<u32> {
    match button {
        "left" => Ok(1),
        "middle" => Ok(2),
        "right" => Ok(4),
        other => Err(anyhow!("unknown mouse button `{other}`")),
    }
}

/// One connection per machine, kept open so input arrives in order.
pub struct InputConn {
    path: PathBuf,
    client: Option<InputSession>,
    /// How long one handshake, and one write, may wait on the server.
    patience: Duration,
}

struct InputSession {
    client: Client,
    reader: Option<std::thread::JoinHandle<()>>,
    // The server releases held input on disconnect.
    held: u32,
}

impl InputSession {
    fn open(path: &Path, patience: Duration) -> Result<Self> {
        let caps = Capabilities::INPUT | Capabilities::POINTER_PIXELS;
        let client = connect(path, caps, patience)?;
        client.stream().set_write_timeout(Some(patience))?;
        let socket = client.stream().try_clone()?;
        // LED changes can fill the server's send buffer even while we are
        // idle. Discard each notification and any attached descriptors.
        let reader = std::thread::Builder::new()
            .name("vmlab-hv-input".into())
            .spawn(move || {
                while vmlab_hv_display::receive(&socket).is_ok() {}
                let _ = socket.shutdown(std::net::Shutdown::Both);
            })
            .context("starting the display input reader")?;
        Ok(Self {
            client,
            reader: Some(reader),
            held: 0,
        })
    }
}

impl Drop for InputSession {
    fn drop(&mut self) {
        let _ = self.client.stream().shutdown(std::net::Shutdown::Both);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl InputConn {
    pub fn new(path: PathBuf) -> Self {
        Self::with_patience(path, INPUT_PATIENCE)
    }

    pub(crate) fn with_patience(path: PathBuf, patience: Duration) -> Self {
        Self {
            path,
            client: None,
            patience,
        }
    }

    /// Reconnect once if the first message fails. After a complete message
    /// the guest may have acted on it, so never replay the batch.
    ///
    /// No wait in here is unbounded, because the caller holds the machine's
    /// input lock: the handshake is given up after `patience`, and so is a
    /// write to a server that has stopped reading. A connection that failed
    /// is never kept, a timed-out write having left half a message on it.
    pub fn send(&mut self, messages: &[Message]) -> Result<()> {
        self.send_with(|client, held| {
            for (sent, message) in messages.iter().enumerate() {
                client.send(message).map_err(|e| (sent, e))?;
                if let Message::Buttons { mask } = message {
                    *held = *mask;
                }
            }
            Ok(())
        })
    }

    pub(crate) fn pointer_to(&mut self, x: u32, y: u32) -> Result<()> {
        let path = self.path.clone();
        let patience = self.patience;
        self.send_with(|client, _| {
            let (width, height) = if client.capabilities.has(Capabilities::POINTER_PIXELS) {
                (0, 0)
            } else {
                // Older servers need explicit dimensions. Stop at configure,
                // even when the screen is still showing the placeholder.
                let size = || {
                    let frames =
                        connect(&path, Capabilities::FRAMES, patience).map_err(io::Error::other)?;
                    frames.stream().set_read_timeout(Some(patience))?;
                    match frames.receive()?.message {
                        Message::SurfaceConfigure { width, height, .. } => Ok((width, height)),
                        _ => Err(io::Error::other("expected display surface configuration")),
                    }
                };
                size().map_err(|e| (0, e))?
            };
            client
                .send(&Message::PointerAbs {
                    x,
                    y,
                    width,
                    height,
                })
                .map_err(|e| (0, e))
        })
    }

    pub(crate) fn button(&mut self, bit: u32, down: bool) -> Result<()> {
        self.send_with(|client, held| {
            let mask = if down { *held | bit } else { *held & !bit };
            client
                .send(&Message::Buttons { mask })
                .map_err(|e| (0, e))?;
            *held = mask;
            Ok(())
        })
    }

    fn send_with(
        &mut self,
        send: impl Fn(&Client, &mut u32) -> Result<(), (usize, io::Error)>,
    ) -> Result<()> {
        for attempt in 0..2 {
            let mut session = match self.client.take() {
                Some(client) => client,
                None => InputSession::open(&self.path, self.patience)?,
            };
            match send(&session.client, &mut session.held) {
                Ok(()) => {
                    self.client = Some(session);
                    return Ok(());
                }
                Err((0, e)) if attempt == 0 => {
                    tracing::debug!("vmlab-hv input connection dropped ({e}); reconnecting");
                }
                Err((sent, e)) => {
                    return Err(e).with_context(|| {
                        format!(
                            "sending input on {} after {sent} messages",
                            self.path.display()
                        )
                    });
                }
            }
        }
        unreachable!("the second attempt returns")
    }
}

/// The recorder's stream: every frame's damage, the cursor and resizes, as
/// the events the RFB stream yields (`crate::vnc::StreamEvent`).
pub struct NativeStream {
    events: tokio::sync::mpsc::Receiver<io::Result<Batch>>,
    /// When the frame of the last batch was made, on the host's monotonic
    /// clock.
    time_ns: Option<u64>,
    /// A second handle on the socket, shut down on drop so the reader thread
    /// blocked in a receive ends with it.
    shutdown: UnixStream,
    pub width: u16,
    pub height: u16,
}

impl NativeStream {
    /// Connect and wait for the server's first configure, so the caller
    /// knows the screen size — the server sends one to every new client,
    /// paused machine or not.
    pub async fn connect(path: &Path) -> Result<Self> {
        Self::connect_within(path, FIRST_FRAME).await
    }

    /// [`Self::connect`], with the handshake and the wait for the first
    /// configure given up on together after `patience`.
    pub(crate) async fn connect_within(path: &Path, patience: Duration) -> Result<Self> {
        let at = path.to_path_buf();
        let (client, surface) = tokio::task::spawn_blocking(move || first_configure(&at, patience))
            .await
            .context("vmlab-hv stream connect task")??;
        let shutdown = client.stream().try_clone()?;
        let (width, height) = (clamp16(surface.width), clamp16(surface.height));
        let (tx, events) = tokio::sync::mpsc::channel(8);
        std::thread::Builder::new()
            .name("vmlab-hv-frames".into())
            .spawn(move || read_frames(client, surface, tx))
            .context("spawning the vmlab-hv frame reader")?;
        Ok(Self {
            events,
            time_ns: None,
            shutdown,
            width,
            height,
        })
    }

    /// The next batch of events; an error once the connection has gone.
    pub async fn next_update(&mut self) -> Result<Vec<StreamEvent>> {
        match self.events.recv().await {
            Some(Ok(batch)) => {
                self.time_ns = batch.time_ns;
                Ok(batch.events)
            }
            Some(Err(e)) => Err(anyhow!(e).context("vmlab-hv frame stream")),
            None => bail!("vmlab-hv frame stream closed"),
        }
    }

    /// When the frame of the last [`Self::next_update`] was made, in
    /// nanoseconds of the host's monotonic clock. `None` when it was no
    /// frame.
    pub fn time_ns(&self) -> Option<u64> {
        self.time_ns
    }
}

impl Drop for NativeStream {
    fn drop(&mut self) {
        let _ = self.shutdown.shutdown(std::net::Shutdown::Both);
    }
}

/// What the guest plays, on a connection of its own.
pub struct SoundStream {
    pieces: tokio::sync::mpsc::Receiver<Message>,
    /// As in [`NativeStream`].
    shutdown: UnixStream,
}

impl SoundStream {
    /// Connect. `None`: the machine has no sound device, or its vmlab-hv is
    /// of a release that gives no sound away.
    pub async fn connect(path: &Path) -> Result<Option<Self>> {
        let at = path.to_path_buf();
        let client =
            tokio::task::spawn_blocking(move || connect(&at, Capabilities::AUDIO, FIRST_FRAME))
                .await
                .context("vmlab-hv sound connect task")??;
        if !client.capabilities.has(Capabilities::AUDIO) {
            return Ok(None);
        }
        let shutdown = client.stream().try_clone()?;
        let (tx, pieces) = tokio::sync::mpsc::channel(64);
        std::thread::Builder::new()
            .name("vmlab-hv-sound".into())
            .spawn(move || {
                while let Ok(packet) = client.receive() {
                    if tx.blocking_send(packet.message).is_err() {
                        return;
                    }
                }
            })
            .context("spawning the vmlab-hv sound reader")?;
        Ok(Some(Self { pieces, shutdown }))
    }

    /// The next [`Message::Sound`]; `None` once the connection has gone.
    pub async fn next(&mut self) -> Option<Message> {
        self.pieces.recv().await
    }
}

impl Drop for SoundStream {
    fn drop(&mut self) {
        let _ = self.shutdown.shutdown(std::net::Shutdown::Both);
    }
}

/// Connect and read until the server's first configure, under one deadline
/// for the whole wait. A read timeout bounds one read, so a server that kept
/// sending cursor messages and never a configure would outlast one set once.
fn first_configure(path: &Path, patience: Duration) -> Result<(Client, Surface)> {
    let deadline = Instant::now() + patience;
    let client = connect(
        path,
        Capabilities::FRAMES | Capabilities::CURSOR | Capabilities::FRAME_FLAGS,
        patience,
    )?;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!(
                "no display surface on {} within {patience:?}",
                path.display()
            );
        }
        client.stream().set_read_timeout(Some(remaining))?;
        let Packet { message, fds } = client
            .receive()
            .with_context(|| format!("waiting for a surface on {}", path.display()))?;
        if let Message::SurfaceConfigure { .. } = message {
            let surface = Surface::configure(&message, fds)?;
            client.stream().set_read_timeout(None)?;
            return Ok((client, surface));
        }
    }
}

fn clamp16(v: u32) -> u16 {
    v.min(u32::from(u16::MAX)) as u16
}

/// The events of one packet.
struct Batch {
    time_ns: Option<u64>,
    events: Vec<StreamEvent>,
}

/// The reader thread: decode until the connection or the receiver goes.
fn read_frames(
    client: Client,
    mut surface: Surface,
    tx: tokio::sync::mpsc::Sender<io::Result<Batch>>,
) {
    loop {
        let batch = client.receive().and_then(|packet| {
            let time_ns = match &packet.message {
                Message::FrameReady { timestamp_ns, .. } => Some(*timestamp_ns),
                _ => None,
            };
            let events = decode(&client, &mut surface, packet)?;
            Ok(Batch { time_ns, events })
        });
        let failed = batch.is_err();
        if tx.blocking_send(batch).is_err() || failed {
            return;
        }
    }
}

/// One packet as the recorder's events, releasing any frame it carried.
fn decode(client: &Client, surface: &mut Surface, packet: Packet) -> io::Result<Vec<StreamEvent>> {
    let Packet { message, fds } = packet;
    Ok(match &message {
        Message::SurfaceConfigure { .. } => {
            *surface = Surface::configure(&message, fds)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{e:#}")))?;
            vec![StreamEvent::DesktopSize {
                w: clamp16(surface.width),
                h: clamp16(surface.height),
            }]
        }
        Message::FrameReady {
            surface_id,
            buffer,
            seq,
            damage,
            flags,
            ..
        } => {
            // The count and the sum are checked before a byte is read: the
            // peer is one machine's hypervisor process, and every rectangle
            // below becomes memory the lab daemon keeps until the batch is
            // consumed.
            if damage.len() > MAX_DAMAGE_RECTS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "vmlab-hv frame carries {} damage rectangles, above the limit of \
                         {MAX_DAMAGE_RECTS}",
                        damage.len()
                    ),
                ));
            }
            let mut events = Vec::new();
            // A frame from a superseded configure is released unread: the
            // configure that replaced it promises a full frame of its own.
            if *surface_id == surface.id && !flags.has(FrameFlags::PLACEHOLDER) {
                let clipped = |r: &vmlab_hv_display::Rect| {
                    let (x, y) = (r.x.min(surface.width), r.y.min(surface.height));
                    let w = r.width.min(surface.width - x);
                    let h = r.height.min(surface.height - y);
                    (x, y, w, h)
                };
                // Each term is at most one surface (2^30 bytes) and there
                // are at most 65535, so the sum cannot wrap.
                let bytes: u64 = damage
                    .iter()
                    .map(|r| {
                        let (_, _, w, h) = clipped(r);
                        u64::from(w) * 4 * u64::from(h)
                    })
                    .sum();
                if bytes > MAX_DAMAGE_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "vmlab-hv frame carries {bytes} bytes of damage, above the limit \
                             of {MAX_DAMAGE_BYTES}"
                        ),
                    ));
                }
                for r in damage {
                    let (x, y, w, h) = clipped(r);
                    if w == 0 || h == 0 {
                        continue;
                    }
                    events.push(StreamEvent::Rect {
                        x: clamp16(x),
                        y: clamp16(y),
                        w: clamp16(w),
                        h: clamp16(h),
                        bgrx: surface.read(*buffer, x, y, w, h)?,
                    });
                }
            }
            client.release(*surface_id, *buffer, *seq)?;
            events
        }
        Message::CursorShape {
            width,
            height,
            hot_x,
            hot_y,
            argb,
        } => vec![StreamEvent::Cursor {
            hotspot: (clamp16(*hot_x), clamp16(*hot_y)),
            w: clamp16(*width),
            h: clamp16(*height),
            // Premultiplied ARGB words, `B G R A` in memory, to the
            // premultiplied RGBA the recorder composites.
            rgba: argb
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[2], p[1], p[0], p[3]])
                .collect(),
        }],
        Message::CursorState { x, y, visible } => vec![StreamEvent::Pointer {
            x: *x,
            y: *y,
            visible: *visible,
        }],
        _ => Vec::new(),
    })
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
