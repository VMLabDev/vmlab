//! Reconnect display transport, including replacement processes at the same socket.

use std::collections::BTreeMap;
use std::io;
use std::net::Shutdown;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vmlab_hv_display::{Capabilities, Client, Message, Packet};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(120);

fn connect(path: &Path) -> io::Result<UnixStream> {
    // SAFETY: zero is valid for sockaddr_un; the family and path are set below.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.len() >= address.sun_path.len() || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid display socket path",
        ));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (destination, byte) in address.sun_path.iter_mut().zip(bytes) {
        *destination = *byte as libc::c_char;
    }
    // SAFETY: socket takes constants and returns a new owned descriptor.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful socket call returned a new descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: address is initialized and its pointer and length match sockaddr_un.
    let result = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    if result < 0 {
        let error = io::Error::last_os_error();
        return Err(if error.raw_os_error() == Some(libc::EINPROGRESS) {
            io::ErrorKind::WouldBlock.into()
        } else {
            error
        });
    }
    let stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// Packets handed to the event loop and not yet dropped by it. At this many
/// the reader stops reading, so the server's writer waits on the socket and
/// its next message carries the latest cursor and frame state: a guest that
/// changes its cursor faster than the viewer draws cannot grow the queue.
const IN_FLIGHT: usize = 32;

/// The count of packets in flight, shared by the reader and its tickets.
#[derive(Clone, Default)]
struct Credit(Arc<(Mutex<usize>, Condvar)>);

impl Credit {
    /// Wait for room for one more packet. `None` when the connection is
    /// dropped while it waits.
    fn take(&self, cancelled: &mpsc::Receiver<()>) -> Option<Ticket> {
        let (count, freed) = &*self.0;
        let mut held = count.lock().unwrap();
        while *held >= IN_FLIGHT {
            if cancelled.try_recv().is_ok() {
                return None;
            }
            held = freed
                .wait_timeout(held, Duration::from_millis(50))
                .unwrap()
                .0;
        }
        *held += 1;
        Some(Ticket(self.clone()))
    }
}

/// One packet's place in flight, given back when the event that carries it
/// is dropped, handled or not.
pub(crate) struct Ticket(Credit);

impl Drop for Ticket {
    fn drop(&mut self) {
        let (count, freed) = &*(self.0).0;
        *count.lock().unwrap() -= 1;
        freed.notify_one();
    }
}

pub(crate) enum Event {
    Connected(u64, Arc<Client>),
    /// Keep the ticket until the packet is handled.
    Packet(u64, Packet, Ticket),
    Disconnected(u64, io::Error),
    Gone,
    Failed(io::Error),
}

/// X11 drains user events before polling input again. Wake it once, then
/// keep the wake outstanding through presentation. Packet tickets bound
/// the batch even when the reader outruns the window.
#[derive(Default)]
pub(crate) struct X11Queue {
    pending: Vec<Event>,
    awake: bool,
}

impl X11Queue {
    /// True if the reader needs to wake winit.
    pub fn push(&mut self, event: Event) -> bool {
        self.pending.push(event);
        !std::mem::replace(&mut self.awake, true)
    }

    /// Take one snapshot per about_to_wait. Keep wire order but present
    /// only the last frame of each window. A resize can replace a window's
    /// surface within this batch, before the core sees its configuration.
    pub fn batch(
        queue: &Mutex<Self>,
        app: Option<&crate::app::AppCore>,
    ) -> impl Iterator<Item = (Event, bool)> + use<> {
        let batch = std::mem::take(&mut queue.lock().unwrap().pending);
        let mut configured = BTreeMap::new();
        let mut newest = BTreeMap::new();
        for (index, event) in batch.iter().enumerate() {
            let Event::Packet(generation, packet, _) = event else {
                continue;
            };
            match packet.message {
                Message::WindowConfigure {
                    surface_id, window, ..
                } => {
                    configured.insert((*generation, surface_id), window);
                }
                Message::FrameReady { surface_id, .. } => {
                    let window = configured
                        .get(&(*generation, surface_id))
                        .copied()
                        .or_else(|| app?.owner(surface_id));
                    newest.insert((*generation, window), index);
                }
                _ => {}
            }
        }
        let mut present = vec![false; batch.len()];
        for index in newest.into_values() {
            present[index] = true;
        }
        batch.into_iter().zip(present)
    }

    pub fn finish(queue: &Mutex<Self>) -> bool {
        // A packet that raced the draw either gets a new turn here or
        // finds awake cleared under the same lock and sends its own wake.
        let mut queue = queue.lock().unwrap();
        queue.awake = !queue.pending.is_empty();
        queue.awake
    }
}

struct Peer {
    // A connected peer may be invisible in the viewer's PID namespace.
    fd: Option<OwnedFd>,
}

fn peer_pid(stream: &UnixStream) -> io::Result<libc::pid_t> {
    // SAFETY: both pointers refer to correctly sized, writable objects.
    unsafe {
        let mut credentials: libc::ucred = std::mem::zeroed();
        let mut length = std::mem::size_of_val(&credentials) as libc::socklen_t;
        if libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(credentials.pid)
    }
}

impl Peer {
    fn new(stream: &UnixStream) -> Self {
        Self::for_pid(peer_pid(stream).unwrap_or(0))
    }

    fn for_pid(pid: libc::pid_t) -> Self {
        if pid <= 0 {
            return Self { fd: None };
        }
        // SAFETY: pidfd_open takes a PID and flags, and returns an owned descriptor.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        Self {
            // SAFETY: only a successful syscall returns a new descriptor.
            fd: (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) }),
        }
    }

    fn wait(&self, stream: &UnixStream) -> io::Result<()> {
        let mut descriptors = [
            libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                // poll ignores negative descriptors.
                fd: self.fd.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        loop {
            // SAFETY: both entries remain valid for the entire poll.
            if unsafe { libc::poll(descriptors.as_mut_ptr(), 2, -1) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if descriptors[1].revents != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "display process exited",
                ));
            }
            return Ok(());
        }
    }

    fn alive(&self) -> bool {
        // After socket loss, only a known live process warrants unlimited retries.
        let Some(fd) = &self.fd else {
            return false;
        };
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll points at one live descriptor and does not retain the pointer.
        unsafe { libc::poll(&mut poll, 1, 0) <= 0 }
    }
}

pub(crate) struct Connection {
    capabilities: Arc<Mutex<Capabilities>>,
    stop: mpsc::Sender<()>,
    stream: Arc<Mutex<Option<UnixStream>>>,
    thread: Option<JoinHandle<()>>,
}

impl Connection {
    /// CpuCopy applies only to the current socket. Keep future handshakes
    /// on shared memory even if the server rejects a stale surface.
    pub(crate) fn prefer_shm(&self) {
        self.capabilities.lock().unwrap().0 &= !Capabilities::DMABUF_OK;
    }

    pub(crate) fn start(
        path: PathBuf,
        shm: bool,
        notify: impl FnMut(Event) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn(
            path,
            None,
            crate::Core::capabilities(shm),
            STARTUP_TIMEOUT,
            notify,
        )
    }

    /// As [`start`](Self::start), with the capabilities of app mode.
    pub(crate) fn start_with(
        path: PathBuf,
        capabilities: Capabilities,
        notify: impl FnMut(Event) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn(path, None, capabilities, STARTUP_TIMEOUT, notify)
    }

    #[cfg(test)]
    fn from_client(
        path: PathBuf,
        initial: Arc<Client>,
        notify: impl FnMut(Event) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let capabilities = initial.capabilities;
        Self::spawn(path, Some(initial), capabilities, STARTUP_TIMEOUT, notify)
    }

    fn spawn(
        path: PathBuf,
        initial: Option<Arc<Client>>,
        capabilities: Capabilities,
        startup_timeout: Duration,
        mut notify: impl FnMut(Event) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let mut peer = initial.as_ref().map(|client| Peer::new(client.stream()));
        let initial_stream = initial
            .as_ref()
            .map(|client| {
                client
                    .stream()
                    .set_write_timeout(Some(Duration::from_secs(2)))?;
                client.stream().try_clone()
            })
            .transpose()?;
        let stream = Arc::new(Mutex::new(initial_stream));
        let current = stream.clone();
        let capabilities = Arc::new(Mutex::new(capabilities));
        let requested = capabilities.clone();
        let (stop, cancelled) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("viewer-display".into())
            .spawn(move || {
                let credit = Credit::default();
                let mut source = initial;
                let mut generation = 0;
                let startup_deadline = Instant::now() + startup_timeout;
                let mut delay = Duration::ZERO;
                let mut gone_at = None;
                loop {
                    if source.is_none() {
                        let startup = peer.is_none();
                        let deadline = if startup {
                            Some(startup_deadline)
                        } else if peer.as_ref().is_some_and(|peer| !peer.alive()) {
                            Some(*gone_at.get_or_insert_with(Instant::now) + Duration::from_secs(5))
                        } else {
                            None
                        };
                        let remaining = deadline.map_or(Duration::MAX, |until| {
                            until.saturating_duration_since(Instant::now())
                        });
                        if remaining.is_zero() {
                            if startup {
                                notify(Event::Failed(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "timed out waiting for the display socket",
                                )));
                            } else {
                                notify(Event::Gone);
                            }
                            return;
                        }
                        if cancelled.recv_timeout(delay.min(remaining))
                            != Err(mpsc::RecvTimeoutError::Timeout)
                        {
                            return;
                        }
                        let remaining = deadline.map_or(Duration::from_secs(2), |until| {
                            until
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_secs(2))
                        });
                        if remaining.is_zero() {
                            continue;
                        }
                        let attempt = (|| -> io::Result<(Arc<Client>, Peer)> {
                            let stream = connect(&path)?;
                            let replacement = Peer::new(&stream);
                            stream.set_read_timeout(Some(remaining))?;
                            stream.set_write_timeout(Some(remaining))?;
                            *current.lock().unwrap() = Some(stream.try_clone()?);
                            let caps = *requested.lock().unwrap();
                            let client = Client::from_stream(stream, caps)?;
                            if !client.capabilities.has(Capabilities::FRAMES) {
                                return Err(crate::invalid("server did not negotiate frames"));
                            }
                            client.stream().set_read_timeout(None)?;
                            client
                                .stream()
                                .set_write_timeout(Some(Duration::from_secs(2)))?;
                            Ok((Arc::new(client), replacement))
                        })();
                        match attempt {
                            Ok((client, replacement)) => {
                                if cancelled.try_recv().is_ok() {
                                    return;
                                }
                                source = Some(client.clone());
                                peer = Some(replacement);
                                if !notify(Event::Connected(generation, client)) {
                                    return;
                                }
                            }
                            Err(error) => {
                                current.lock().unwrap().take();
                                if startup && !retryable(&error) {
                                    notify(Event::Failed(error));
                                    return;
                                }
                                delay = (delay.max(Duration::from_millis(50)) * 2)
                                    .min(Duration::from_secs(2));
                                continue;
                            }
                        }
                    }
                    let active = source.take().unwrap();
                    let error = loop {
                        let Some(ticket) = credit.take(&cancelled) else {
                            return;
                        };
                        if cancelled.try_recv().is_ok() {
                            return;
                        }
                        if let Err(error) = peer.as_ref().unwrap().wait(active.stream()) {
                            break error;
                        }
                        let packet = active.receive().and_then(|packet| {
                            if matches!(packet.message, Message::FrameReady { .. }) {
                                for fd in &packet.fds {
                                    crate::wait_fence(fd.as_raw_fd())?;
                                }
                            }
                            Ok(packet)
                        });
                        match packet {
                            Ok(packet) => {
                                if !notify(Event::Packet(generation, packet, ticket)) {
                                    return;
                                }
                            }
                            Err(error) => break error,
                        }
                    };
                    let _ = active.stream().shutdown(Shutdown::Both);
                    if !notify(Event::Disconnected(generation, error)) {
                        return;
                    }
                    generation += 1;
                    delay = Duration::from_millis(100);
                    gone_at = None;
                }
            })?;
        Ok(Self {
            capabilities,
            stop,
            stream,
            thread: Some(thread),
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(stream) = self.stream.lock().unwrap().as_ref() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::time::Instant;
    use vmlab_hv_display::{Capabilities, receive, send};

    fn picture(surface_id: u64, buffer: u32, seq: u64) -> Packet {
        Packet {
            message: Message::FrameReady {
                surface_id,
                buffer,
                seq,
                flags: Default::default(),
                timestamp_ns: 0,
                damage: vec![],
            },
            fds: vec![],
        }
    }

    #[test]
    fn x11_keeps_the_last_picture_of_each_window_across_resize() {
        use crate::app::{AppCore, AppWindow, Received};

        let (client, server) = initial();
        server.set_nonblocking(true).unwrap();
        let mut core = AppCore::new(client).unwrap();
        for id in [11, 22] {
            core.windows
                .insert(id, AppWindow::new(id, String::new(), 1, 1));
        }
        let configure = |window, surface_id, width| {
            let file = tempfile::tempfile().unwrap();
            file.set_len(u64::from(width) * 4).unwrap();
            Packet {
                message: Message::WindowConfigure {
                    window,
                    surface_id,
                    width,
                    height: 1,
                    drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                    stride: width * 4,
                    modifier: 0,
                    kind: vmlab_hv_display::SurfaceKind::Shm,
                    buffers: 1,
                },
                fds: vec![file.into()],
            }
        };
        core.receive(configure(11, 1, 1)).unwrap();
        let queue = Mutex::new(X11Queue::default());
        let credit = Credit::default();
        let (_stop, cancelled) = mpsc::channel();
        for (i, packet) in [
            picture(1, 0, 1),
            configure(22, 2, 1),
            picture(2, 0, 2),
            configure(11, 3, 2),
            picture(3, 0, 3),
        ]
        .into_iter()
        .enumerate()
        {
            let ticket = credit.take(&cancelled).unwrap();
            let wake = queue.lock().unwrap().push(Event::Packet(1, packet, ticket));
            assert_eq!(wake, i == 0);
        }
        let mut drawn = vec![];
        for (event, present) in X11Queue::batch(&queue, Some(&core)) {
            let Event::Packet(_, packet, _) = event else {
                panic!()
            };
            if let Received::Frame(id, frame) = core.receive_for_display(packet, present).unwrap() {
                drawn.push((id, frame.seq));
                core.release(&frame).unwrap();
            }
        }
        assert!(!X11Queue::finish(&queue));
        assert_eq!(drawn, [(22, 2), (11, 3)]);
        assert_eq!(core.windows[&11].width, 2);
        for seq in 1..=3 {
            assert_eq!(
                receive(&server).unwrap().message,
                Message::Release {
                    surface_id: seq,
                    buffer: 0,
                    seq,
                }
            );
        }
    }

    #[test]
    fn skipped_console_frame_is_checked_released_and_refreshed_in_full() {
        use std::os::unix::fs::FileExt;

        let (client, server) = initial();
        server.set_nonblocking(true).unwrap();
        let mut core = crate::Core::new(client, "ctrl+alt").unwrap();
        let file = tempfile::tempfile().unwrap();
        file.set_len(8).unwrap();
        core.receive(Packet {
            message: Message::SurfaceConfigure {
                surface_id: 1,
                width: 2,
                height: 1,
                drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                stride: 8,
                modifier: 0,
                kind: vmlab_hv_display::SurfaceKind::Shm,
                buffers: 1,
            },
            fds: vec![file.try_clone().unwrap().into()],
        })
        .unwrap();
        let first = core.receive(picture(1, 0, 1)).unwrap().unwrap();
        core.release(&first).unwrap();
        receive(&server).unwrap();
        for bad in [picture(2, 0, 2), picture(1, 1, 2)] {
            assert_eq!(
                core.receive_for_display(bad, false).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        file.write_all_at(&[7; 8], 0).unwrap();
        core.receive_for_display(picture(1, 0, 2), false).unwrap();
        assert_eq!(
            receive(&server).unwrap().message,
            Message::Release {
                surface_id: 1,
                buffer: 0,
                seq: 2,
            }
        );
        let next = core.receive(picture(1, 0, 3)).unwrap().unwrap();
        assert_eq!(next.damage, first.damage);
        assert_eq!(core.surfaces[&1].pixels, [7; 8]);
    }

    #[test]
    fn x11_yields_to_input_and_presents_the_last_frame() {
        let queue = Mutex::new(X11Queue::default());
        let credit = Credit::default();
        let (_stop, cancelled) = mpsc::channel();
        let push = |message| {
            let ticket = credit.take(&cancelled).unwrap();
            let packet = Packet {
                message,
                fds: vec![],
            };
            queue.lock().unwrap().push(Event::Packet(1, packet, ticket))
        };
        let frame = |seq| {
            push(Message::FrameReady {
                surface_id: 1,
                buffer: 0,
                seq,
                flags: Default::default(),
                timestamp_ns: 0,
                damage: vec![],
            })
        };
        assert!(frame(1));
        let mut drawn = vec![];
        let mut cursor = false;
        let mut input_pending = false;
        let mut handled_after = None;
        loop {
            // X input is polled once before each about_to_wait.
            if std::mem::take(&mut input_pending) {
                handled_after = Some(drawn.len());
            }
            for (event, present) in X11Queue::batch(&queue, None) {
                let Event::Packet(_, packet, _) = event else {
                    panic!()
                };
                match packet.message {
                    Message::FrameReady { seq, .. } if present => {
                        drawn.push(seq);
                        if seq == 1 {
                            // Arrivals during a slow present must not enqueue
                            // another user event while winit drains them.
                            input_pending = true;
                            for i in 2..=30 {
                                assert!(!frame(i));
                                if i == 10 {
                                    assert!(!push(Message::CursorState {
                                        x: 1,
                                        y: 2,
                                        visible: true,
                                    }));
                                }
                            }
                        }
                    }
                    Message::CursorState { .. } => cursor = true,
                    _ => {}
                }
            }
            if !X11Queue::finish(&queue) {
                break;
            }
        }
        assert_eq!(handled_after, Some(1));
        assert_eq!(drawn, [1, 30]);
        assert!(cursor);
        assert!(frame(31), "an idle loop needs a fresh wake");
    }

    #[test]
    fn invisible_peer_pid_allows_socket_data_and_disconnect() {
        // SO_PEERCRED reports zero for a peer outside our PID namespace.
        let peer = Peer::for_pid(0);
        let (client, server) = initial();
        send(&server, &Message::LedState { mask: 4 }, &[]).unwrap();
        peer.wait(client.stream()).unwrap();
        assert_eq!(
            client.receive().unwrap().message,
            Message::LedState { mask: 4 }
        );
        drop(server);
        peer.wait(client.stream()).unwrap();
        assert!(client.receive().is_err());
        assert!(!peer.alive());
    }

    fn handshake(stream: &UnixStream) {
        let packet = receive(stream).unwrap();
        assert!(matches!(packet.message, Message::Hello { .. }));
        send(stream, &packet.message, &[]).unwrap();
    }

    fn initial() -> (Arc<Client>, UnixStream) {
        let (server, client) = UnixStream::pair().unwrap();
        let thread = std::thread::spawn(move || {
            handshake(&server);
            server
        });
        let client = Arc::new(Client::from_stream(client, Capabilities::ALL).unwrap());
        (client, thread.join().unwrap())
    }

    #[test]
    fn startup_deadline_bounds_missing_refused_and_stalled_sockets() {
        assert_eq!(STARTUP_TIMEOUT, Duration::from_secs(120));
        for mode in ["missing", "refused", "stalled"] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("display.sock");
            let listener = (mode != "missing").then(|| UnixListener::bind(&path).unwrap());
            let listener = if mode == "refused" {
                drop(listener);
                None
            } else {
                listener
            };
            let (sender, events) = mpsc::channel();
            let started = Instant::now();
            let connection = Connection::spawn(
                path,
                None,
                Capabilities::ALL,
                Duration::from_millis(150),
                move |event| sender.send(event).is_ok(),
            )
            .unwrap();
            let _stalled = listener.map(|listener| {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                assert!(matches!(
                    receive(&stream).unwrap().message,
                    Message::Hello { .. }
                ));
                stream
            });
            assert!(
                matches!(events.recv_timeout(Duration::from_secs(3)).unwrap(), Event::Failed(error) if error.kind() == io::ErrorKind::TimedOut)
            );
            assert!(started.elapsed() >= Duration::from_millis(150));
            drop(connection);
            assert!(matches!(
                events.try_recv(),
                Err(mpsc::TryRecvError::Disconnected)
            ));
        }
    }

    #[test]
    fn full_listener_backlog_cannot_block_the_startup_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("display.sock");
        let listener = UnixListener::bind(&path).unwrap();
        // SAFETY: this test owns the listener; a zero backlog bounds the fixture.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        let _pending = connect(&path).unwrap();
        assert_eq!(
            connect(&path).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let (sender, events) = mpsc::channel();
        let _connection = Connection::spawn(
            path,
            None,
            Capabilities::ALL,
            Duration::from_millis(150),
            move |event| sender.send(event).is_ok(),
        )
        .unwrap();
        assert!(
            matches!(events.recv_timeout(Duration::from_secs(3)).unwrap(), Event::Failed(error) if error.kind() == io::ErrorKind::TimedOut)
        );
    }

    #[test]
    fn startup_wait_can_be_cancelled_without_a_peer() {
        let directory = tempfile::tempdir().unwrap();
        let (sender, events) = mpsc::channel();
        let connection =
            Connection::start(directory.path().join("missing.sock"), true, move |event| {
                sender.send(event).is_ok()
            })
            .unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(150)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        let started = Instant::now();
        drop(connection);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(matches!(
            events.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn import_failure_survives_disconnect_on_stale_cpu_copy() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("display.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (sender, events) = mpsc::channel();
        let connection =
            Connection::start(path, false, move |event| sender.send(event).is_ok()).unwrap();
        for generation in 0..3 {
            let (server, _) = listener.accept().unwrap();
            handshake(&server);
            let Event::Connected(id, client) = events.recv_timeout(Duration::from_secs(3)).unwrap()
            else {
                panic!("expected a display connection");
            };
            assert_eq!(id, generation);
            let expected = crate::Core::capabilities(generation == 2);
            assert_eq!(client.capabilities, expected);
            if generation == 1 {
                connection.prefer_shm();
                client.cpu_copy(7).unwrap();
                assert_eq!(
                    receive(&server).unwrap().message,
                    Message::CpuCopy { surface_id: 7 }
                );
                // The server has already configured another surface and closes.
            }
            drop(server);
            assert!(matches!(
                events.recv_timeout(Duration::from_secs(3)).unwrap(),
                Event::Disconnected(id, _) if id == generation
            ));
        }
    }

    #[test]
    fn truncated_packet_reconnects_and_drop_cancels_a_stalled_handshake() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("display.sock");
        let (client, mut server) = initial();
        let (sender, events) = mpsc::channel();
        let connection = Connection::from_client(path.clone(), client, move |event| {
            sender.send(event).is_ok()
        })
        .unwrap();
        server.write_all(&[1, 0]).unwrap();
        drop(server);
        assert!(
            matches!(events.recv_timeout(Duration::from_secs(3)).unwrap(), Event::Disconnected(0, error) if error.kind() == io::ErrorKind::UnexpectedEof)
        );
        let listener = UnixListener::bind(&path).unwrap();
        let (resumed, _) = listener.accept().unwrap();
        handshake(&resumed);
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Connected(1, _)
        ));
        send(&resumed, &Message::LedState { mask: 4 }, &[]).unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Packet(
                1,
                Packet {
                    message: Message::LedState { mask: 4 },
                    ..
                },
                _
            )
        ));
        drop(resumed);
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Disconnected(1, _)
        ));
        let (stalled, _) = listener.accept().unwrap();
        assert!(matches!(
            receive(&stalled).unwrap().message,
            Message::Hello { .. }
        ));
        let start = Instant::now();
        drop(connection);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_reader_stops_while_the_event_loop_holds_its_packets() {
        let directory = tempfile::tempdir().unwrap();
        let (client, server) = initial();
        let (sender, events) = mpsc::channel();
        let _connection = Connection::from_client(
            directory.path().join("display.sock"),
            client,
            move |event| sender.send(event).is_ok(),
        )
        .unwrap();
        for mask in 0..IN_FLIGHT as u32 + 8 {
            send(&server, &Message::LedState { mask }, &[]).unwrap();
        }
        let mut held = Vec::new();
        for _ in 0..IN_FLIGHT {
            held.push(events.recv_timeout(Duration::from_secs(3)).unwrap());
        }
        // The rest wait in the socket, not in the queue.
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(200)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        // Handling one packet lets exactly one more through, in order.
        held.remove(0);
        let next = events.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(
            &next,
            Event::Packet(0, Packet { message: Message::LedState { mask }, .. }, _)
                if *mask == IN_FLIGHT as u32
        ));
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(200)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        held.clear();
        drop(next);
        for _ in 0..7 {
            assert!(matches!(
                events.recv_timeout(Duration::from_secs(3)).unwrap(),
                Event::Packet(0, ..)
            ));
        }
    }

    #[test]
    fn peer_helper() {
        let Some(path) = std::env::var_os("VMLAB_VIEWER_PEER_HELPER") else {
            return;
        };
        let listener = UnixListener::bind(path).unwrap();
        let (stream, _) = listener.accept().unwrap();
        handshake(&stream);
        let _ = receive(&stream);
    }

    #[test]
    fn replacement_process_at_the_same_socket_gets_a_fresh_connection() {
        fn spawn(path: &std::path::Path) -> vmlab_hv_tests::process::ManagedChild {
            let child = vmlab_hv_tests::process::ManagedChild::helper(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "connection::tests::peer_helper"])
                    .env("VMLAB_VIEWER_PEER_HELPER", path)
                    .stdout(std::process::Stdio::null()),
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while !path.exists() {
                assert!(Instant::now() < deadline);
                std::thread::park_timeout(Duration::from_millis(10));
            }
            child
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("display.sock");
        let mut old = spawn(&path);
        let client = Arc::new(Client::connect(&path, Capabilities::ALL).unwrap());
        let (sender, events) = mpsc::channel();
        let connection = Connection::from_client(path.clone(), client, move |event| {
            sender.send(event).is_ok()
        })
        .unwrap();
        old.kill().unwrap();
        old.wait().unwrap();
        std::fs::remove_file(&path).unwrap();
        let mut replacement = spawn(&path);
        loop {
            match events.recv_timeout(Duration::from_secs(3)).unwrap() {
                Event::Disconnected(0, _) => {}
                Event::Connected(1, client) => {
                    assert_eq!(
                        peer_pid(client.stream()).unwrap(),
                        replacement.id() as libc::pid_t
                    );
                    break;
                }
                _ => panic!("replacement process was not reconnected"),
            }
        }
        drop(connection);
        assert!(replacement.wait().unwrap().success());
    }

    #[test]
    fn original_process_exit_is_distinct_from_a_display_disconnect() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("display.sock");
        let mut child = vmlab_hv_tests::process::ManagedChild::helper(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "connection::tests::peer_helper"])
                .env("VMLAB_VIEWER_PEER_HELPER", &path)
                .stdout(std::process::Stdio::null()),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !path.exists() {
            assert!(Instant::now() < deadline);
            std::thread::park_timeout(Duration::from_millis(10));
        }
        let client = Arc::new(Client::connect(&path, Capabilities::ALL).unwrap());
        let (sender, events) = mpsc::channel();
        let _connection =
            Connection::from_client(path, client, move |event| sender.send(event).is_ok()).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        loop {
            match events.recv_timeout(Duration::from_secs(8)).unwrap() {
                Event::Gone => break,
                Event::Disconnected(..) => {}
                _ => panic!("unexpected reconnect to a dead machine"),
            }
        }
    }
}
