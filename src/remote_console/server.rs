//! The server's end of a console: between the `display.sock` of a machine and the
//! channels of a client.
//!
//! No picture waits here (V2). While the client is behind, only the newest frame of
//! the machine is held, and what changed in the frames before it is remembered as
//! marks. So a slow connection gets fewer pictures and not older ones.

use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncWriteExt as _, split};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tracing::{debug, warn};
use vmlab_hv_display::{Capabilities, Client, FrameFlags, Message, Packet};
use vmlab_link::conn::{Channel, read_message, send_message};
use vmlab_link::limits::MESSAGE;

use super::message::{CODECS, FromClient, FromServer, bad, decode_input, encode_display, is_state};
use super::picture::{Marks, Sender, Size};
use crate::hvdisplay::{self, Surface};

/// Pictures that the client has not shown yet. With one on the way and one on the
/// screen neither side waits for the other one longer than it has to.
const AHEAD: u64 = 2;

/// Messages between the threads and the channel.
const QUEUE: usize = 4;

/// Input that the machine has not taken yet.
const INPUT_QUEUE: usize = 64;

/// Time for the first message of the client, and for the machine to answer.
pub(super) const PATIENCE: Duration = Duration::from_secs(10);

/// More areas than this in one frame count as the whole picture.
const AREAS: usize = 4096;

/// Connects to the machine for the pictures, or for the input.
pub(super) async fn connect(socket: &Path, capabilities: u32) -> anyhow::Result<Machine> {
    let socket: PathBuf = socket.to_owned();
    let client = tokio::task::spawn_blocking(move || {
        let stream = UnixStream::connect(&socket)?;
        hvdisplay::handshake(stream, capabilities, PATIENCE, &socket)
    });
    let client = client.await??;
    let end = End(client.stream().try_clone()?);
    Ok(Machine {
        client: Arc::new(client),
        _end: end,
    })
}

pub(crate) async fn connect_picture(socket: &Path) -> anyhow::Result<Machine> {
    connect(socket, Capabilities::FRAMES | Capabilities::FRAME_FLAGS).await
}

pub(crate) async fn connect_input(socket: &Path) -> anyhow::Result<Machine> {
    let input = Capabilities::INPUT | Capabilities::CURSOR | Capabilities::POINTER_PIXELS;
    connect(socket, input).await
}

/// A connection to the display of a machine. It ends with this value, and with it the
/// threads that wait for it.
pub(crate) struct Machine {
    pub(super) client: Arc<Client>,
    _end: End,
}

struct End(UnixStream);

impl Drop for End {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

pub(super) fn thread(
    name: &str,
    work: impl FnOnce() -> io::Result<()> + Send + 'static,
) -> io::Result<std::thread::JoinHandle<()>> {
    let name = name.to_owned();
    std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            if let Err(error) = work() {
                debug!("{name} has ended: {error}");
            }
        })
}

pub(super) fn gone<T>(_: T) -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}

// ---- The pictures --------------------------------------------------------

/// A frame that the machine lends until it is released.
struct Frame {
    surface: Arc<Surface>,
    buffer: u32,
    seq: u64,
    flags: FrameFlags,
}

#[derive(Default)]
struct State {
    /// The newest frame, when it was not sent yet.
    frame: Option<Frame>,
    /// What may have changed since the last frame that was taken.
    marks: Option<Marks>,
    /// Pictures that were sent, and those of them that the client has shown.
    sent: u64,
    shown: u64,
    over: bool,
}

#[derive(Default)]
struct Newest {
    state: Mutex<State>,
    changed: Condvar,
}

impl Newest {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self) {
        self.lock().over = true;
        self.changed.notify_all();
    }

    /// Puts this frame in the place of the last one, which it gives back.
    fn put(&self, frame: Frame, size: Size, damage: &[vmlab_hv_display::Rect]) -> Option<Frame> {
        let mut state = self.lock();
        let marks = state.marks.take().filter(|marks| marks.size() == size);
        let mut marks = marks.unwrap_or_else(|| Marks::new(size, true));
        if damage.len() > AREAS {
            marks = Marks::new(size, true);
        } else {
            damage.iter().for_each(|area| marks.add(*area));
        }
        state.marks = Some(marks);
        let old = state.frame.replace(frame);
        self.changed.notify_all();
        old
    }

    /// Waits until the client wants a picture and there is a new one.
    fn next(&self) -> Option<(Frame, Marks)> {
        let waits = |state: &mut State| {
            !state.over
                && (state.frame.is_none() || state.sent.saturating_sub(state.shown) >= AHEAD)
        };
        let mut state = self
            .changed
            .wait_while(self.lock(), waits)
            .unwrap_or_else(PoisonError::into_inner);
        if state.over {
            return None;
        }
        let frame = state.frame.take()?;
        let size = state.marks.as_ref()?.size();
        let marks = state.marks.replace(Marks::new(size, false))?;
        Some((frame, marks))
    }

    fn sent(&self) {
        self.lock().sent += 1;
    }

    fn shown(&self, number: u64) -> io::Result<()> {
        let mut state = self.lock();
        // The answer to the last one can come before `sent` was called here.
        if number > state.sent + 1 {
            return Err(bad("the client has shown a picture that was not sent"));
        }
        state.shown = state.shown.max(number);
        self.changed.notify_all();
        Ok(())
    }
}

/// Takes the frames of the machine as they come.
fn read_frames(client: &Client, newest: &Newest) -> io::Result<()> {
    let mut surface: Option<Arc<Surface>> = None;
    loop {
        let Packet { message, fds } = client.receive()?;
        match message {
            Message::SurfaceConfigure { .. } => {
                let new = Surface::configure(&message, fds).map_err(io::Error::other)?;
                surface = Some(Arc::new(new));
            }
            Message::FrameReady {
                surface_id,
                buffer,
                seq,
                flags,
                damage,
                ..
            } => {
                let current = surface.as_ref().filter(|surface| surface.id == surface_id);
                let Some(surface) = current else {
                    client.release(surface_id, buffer, seq)?;
                    continue;
                };
                let size = Size::new(surface.width, surface.height)
                    .ok_or_else(|| bad("the machine has a picture of an impossible size"))?;
                let frame = Frame {
                    surface: surface.clone(),
                    buffer,
                    seq,
                    flags,
                };
                if let Some(old) = newest.put(frame, size, &damage) {
                    client.release(old.surface.id, old.buffer, old.seq)?;
                }
            }
            _ => {}
        }
    }
}

/// Sends the pictures, each one when the client wants it.
fn send_pictures(
    client: &Client,
    newest: &Newest,
    messages: &mpsc::Sender<Vec<u8>>,
) -> io::Result<()> {
    let mut sender = Sender::new();
    let send = |message| messages.blocking_send(message).map_err(gone);
    while let Some((frame, marks)) = newest.next() {
        let surface = &frame.surface;
        let pixels = surface
            .buffers
            .get(frame.buffer as usize)
            .ok_or_else(|| bad("the machine has no such buffer"))?;
        let is_picture = sender.send(&marks, pixels, surface.stride as usize, frame.flags, send)?;
        client.release(surface.id, frame.buffer, frame.seq)?;
        if is_picture {
            newest.sent();
        }
    }
    Ok(())
}

/// Serves a channel of the kind `picture` until one side ends.
pub(crate) async fn serve_picture(channel: Channel, machine: Machine) -> io::Result<()> {
    let (mut from_client, mut to_client) = split(channel);
    let first = timeout(PATIENCE, read_message(&mut from_client)).await??;
    let FromClient::Start { codecs } = FromClient::decode(&first.unwrap_or_default())? else {
        return Err(bad("the client did not start the picture"));
    };
    let start = FromServer::Start {
        codecs: codecs & CODECS,
    };
    send_message(&mut to_client, &start.encode()).await?;

    let newest = Arc::new(Newest::default());
    let (messages, mut queue) = mpsc::channel(QUEUE);
    let (client, shared) = (machine.client.clone(), newest.clone());
    thread("console-frames", move || {
        let end = read_frames(&client, &shared);
        shared.end();
        end
    })?;
    let (client, shared) = (machine.client.clone(), newest.clone());
    thread("console-picture", move || {
        send_pictures(&client, &shared, &messages)
    })?;
    let send = async {
        while let Some(message) = queue.recv().await {
            send_message(&mut to_client, &message).await?;
        }
        // The machine has gone.
        to_client.shutdown().await
    };
    let hear = async {
        while let Some(message) = read_message(&mut from_client).await? {
            match FromClient::decode(&message)? {
                FromClient::Shown(number) => newest.shown(number)?,
                FromClient::Start { .. } => return Err(bad("a second start of the picture")),
            }
        }
        Ok(())
    };
    let end = tokio::select! {
        end = send => end,
        end = hear => end,
    };
    newest.end();
    end
}

// ---- The input -----------------------------------------------------------

/// Serves a channel of the kind `input` until one side ends. Keys that are still down
/// then are let go of by the machine, because its connection ends too.
pub(crate) async fn serve_input(channel: Channel, machine: Machine) -> io::Result<()> {
    let (mut from_client, mut to_client) = split(channel);
    let (messages, mut queue) = mpsc::channel(QUEUE);
    let client = machine.client.clone();
    thread("console-cursor", move || {
        let mut was_told = false;
        loop {
            let message = client.receive()?.message;
            if !is_state(&message) {
                continue;
            }
            let bytes = encode_display(&message)?;
            if bytes.len() <= MESSAGE {
                messages.blocking_send(bytes).map_err(gone)?;
            } else if !std::mem::replace(&mut was_told, true) {
                warn!("a cursor is too large to be sent, so the client keeps the last one");
            }
        }
    })?;
    let (input, mut inputs) = mpsc::channel::<Message>(INPUT_QUEUE);
    let client = machine.client.clone();
    thread("console-input", move || {
        while let Some(message) = inputs.blocking_recv() {
            client.send(&message)?;
        }
        Ok(())
    })?;
    let send = async {
        while let Some(message) = queue.recv().await {
            send_message(&mut to_client, &message).await?;
        }
        to_client.shutdown().await
    };
    let hear = async {
        while let Some(message) = read_message(&mut from_client).await? {
            input.send(decode_input(&message)?).await.map_err(gone)?;
        }
        Ok(())
    };
    tokio::select! {
        end = send => end,
        end = hear => end,
    }
}
