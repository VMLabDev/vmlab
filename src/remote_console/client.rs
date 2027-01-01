//! The client's end of a console: a `display.sock` on this machine for the native
//! viewer, with the pictures of a machine on a server.
//!
//! The viewer gets the picture in shared memory, as from vmlab-hv on this machine,
//! and draws the cursor itself. When it lets go of a picture, the server hears that
//! it was shown. After a cut the viewer connects again by itself, and gets a new
//! picture as soon as the server is back.

use std::fs::File;
use std::io;
use std::net::Shutdown;
use std::os::fd::AsRawFd as _;
use std::os::unix::net::UnixStream as StdStream;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result};
use rustix::fs::{MemfdFlags, SealFlags};
use tokio::io::split;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, timeout};
use tracing::debug;
use vmlab_hv_display::protocol::{VERSION, XRGB8888};
use vmlab_hv_display::{Capabilities, Message, Rect, SurfaceKind};
use vmlab_link::conn::{read_message, send_message};

use super::message::{CODECS, FromClient, FromServer, bad, decode_state, encode_display, is_input};
use super::picture::{Marks, Receiver, Size};
use crate::clientd::{Down, Want};

/// What the viewer can have here. Its window device is not there yet, a picture that
/// came over a network is in no graphics memory, and sound has a socket of its own
/// ([`super::sound`]).
const CAPABILITIES: u32 = Capabilities::FRAMES
    | Capabilities::CURSOR
    | Capabilities::INPUT
    | Capabilities::FRAME_FLAGS
    | Capabilities::POINTER_PIXELS;

/// The buffers of a picture: one that the viewer shows, one that waits for it, and
/// one to write into.
const BUFFERS: usize = 3;

/// Messages between the channels and the threads.
const QUEUE: usize = 4;
const INPUT_QUEUE: usize = 256;

/// Time for the first messages of the server, and for those of the viewer.
const PATIENCE: Duration = Duration::from_secs(10);
const VIEWER: Duration = Duration::from_secs(2);

/// The pauses between two tries to reach the machine: doubled up to the last one.
const FIRST_PAUSE: Duration = Duration::from_millis(250);
const LAST_PAUSE: Duration = Duration::from_secs(5);

/// A machine that has no console for so long is down. A new start takes less.
const GONE: Duration = Duration::from_secs(5);

/// Serves the viewer until the machine is down. `open` opens a channel. While the
/// server cannot be reached, this goes on.
pub(crate) async fn serve(
    listener: UnixListener,
    machine: &str,
    open: impl AsyncFn(Want) -> Result<UnixStream>,
) -> Result<()> {
    let mut pause = FIRST_PAUSE;
    let mut refused: Option<Instant> = None;
    loop {
        let channels = match Channels::open(machine, &open).await {
            Ok(channels) => channels,
            Err(error) => {
                debug!("no console of {machine}: {error:#}");
                let is_refused = error.downcast_ref::<Down>().is_some_and(Down::is_refused);
                match (is_refused, refused) {
                    (true, Some(since)) if since.elapsed() >= GONE => return Err(error),
                    (true, None) => refused = Some(Instant::now()),
                    (true, Some(_)) => {}
                    (false, _) => refused = None,
                }
                sleep(pause).await;
                pause = match is_refused {
                    true => FIRST_PAUSE,
                    false => (pause * 2).min(LAST_PAUSE),
                };
                continue;
            }
        };
        (pause, refused) = (FIRST_PAUSE, None);
        let viewer = viewer(&listener).await?;
        if let Err(error) = show(channels, viewer).await {
            debug!("the console of {machine} has ended: {error}");
        }
    }
}

/// Both channels, and the server sends its pictures already.
struct Channels {
    picture: UnixStream,
    input: UnixStream,
}

impl Channels {
    async fn open(machine: &str, open: &impl AsyncFn(Want) -> Result<UnixStream>) -> Result<Self> {
        let mut picture = open(Want::Picture(machine.to_owned())).await?;
        let input = open(Want::Input(machine.to_owned())).await?;
        let start = FromClient::Start { codecs: CODECS };
        send_message(&mut picture, &start.encode()).await?;
        let answer = timeout(PATIENCE, read_message(&mut picture)).await??;
        let answer = answer.context("the server has closed the console")?;
        match FromServer::decode(&answer)? {
            FromServer::Start { codecs } if codecs & !CODECS == 0 => Ok(Self { picture, input }),
            _ => Err(bad("the server has started the console in another way").into()),
        }
    }
}

/// The next viewer that is still there. One that waited for too long has closed its
/// connection and comes again.
async fn viewer(listener: &UnixListener) -> io::Result<Arc<Viewer>> {
    loop {
        let stream = listener.accept().await?.0.into_std()?;
        let greeted = tokio::task::spawn_blocking(move || Viewer::greet(stream));
        match greeted.await.map_err(io::Error::other)? {
            Ok(viewer) => return Ok(Arc::new(viewer)),
            Err(error) => debug!("a viewer has gone: {error}"),
        }
    }
}

/// The connection to the viewer.
struct Viewer {
    stream: StdStream,
    /// Held for each message that is written.
    writes: Mutex<()>,
    held: Mutex<Held>,
    changed: Condvar,
}

/// The pictures that the viewer has: the surface, the buffer and the number.
#[derive(Default)]
struct Held {
    pictures: Vec<(u64, u32, u64)>,
    over: bool,
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Viewer {
    fn greet(stream: StdStream) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(VIEWER))?;
        let hello = vmlab_hv_display::receive(&stream)?.message;
        let Message::Hello {
            version: VERSION,
            capabilities,
        } = hello
        else {
            return Err(bad("this is no viewer of this version"));
        };
        stream.set_read_timeout(None)?;
        let viewer = Self {
            stream,
            writes: Mutex::default(),
            held: Mutex::default(),
            changed: Condvar::new(),
        };
        let answer = Message::Hello {
            version: VERSION,
            capabilities: Capabilities(capabilities.0 & CAPABILITIES),
        };
        viewer.send(&answer, &[])?;
        Ok(viewer)
    }

    fn send(&self, message: &Message, files: &[File]) -> io::Result<()> {
        let files: Vec<_> = files.iter().map(|file| file.as_raw_fd()).collect();
        let _alone = lock(&self.writes);
        vmlab_hv_display::send(&self.stream, message, &files)
    }

    /// Ends the connection, and with it all threads that wait for it.
    fn end(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
        lock(&self.held).over = true;
        self.changed.notify_all();
    }

    /// Waits for a buffer that the viewer does not have, and gives it this picture.
    fn hold(&self, surface: u64, number: u64) -> io::Result<u32> {
        let free = |held: &Held| {
            let mut buffers = 0..BUFFERS as u32;
            let has = |buffer| {
                let mut pictures = held.pictures.iter();
                pictures.any(|picture| (picture.0, picture.1) == (surface, buffer))
            };
            buffers.find(|buffer| !has(*buffer))
        };
        // Also for one that has pictures of another size, or a server that sends one
        // size after the other would fill the memory.
        let waits = |held: &mut Held| {
            !held.over && (held.pictures.len() >= BUFFERS || free(held).is_none())
        };
        let mut held = self
            .changed
            .wait_while(lock(&self.held), waits)
            .unwrap_or_else(PoisonError::into_inner);
        let buffer = free(&held).filter(|_| !held.over);
        let buffer = buffer.ok_or(io::ErrorKind::ConnectionAborted)?;
        held.pictures.push((surface, buffer, number));
        Ok(buffer)
    }

    fn release(&self, picture: (u64, u32, u64)) -> io::Result<()> {
        let mut held = lock(&self.held);
        let place = held.pictures.iter().position(|held| *held == picture);
        let place = place.ok_or_else(|| bad("the viewer released a picture that it has not"))?;
        held.pictures.remove(place);
        self.changed.notify_all();
        Ok(())
    }
}

/// The memory that the viewer reads the pictures of one size from.
struct Surface {
    id: u64,
    size: Size,
    buffers: Vec<File>,
    /// For each buffer the blocks that are older there than in the picture.
    old: Vec<Marks>,
}

impl Surface {
    fn new(id: u64, size: Size) -> io::Result<Self> {
        let buffer = |_| {
            let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
            let file = File::from(rustix::fs::memfd_create("vmlab-console", flags)?);
            file.set_len(size.bytes() as u64)?;
            let seals = SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL;
            rustix::fs::fcntl_add_seals(&file, seals)?;
            io::Result::Ok(file)
        };
        Ok(Self {
            id,
            size,
            buffers: (0..BUFFERS).map(buffer).collect::<io::Result<_>>()?,
            old: vec![Marks::new(size, true); BUFFERS],
        })
    }

    fn configure(&self) -> Message {
        Message::SurfaceConfigure {
            surface_id: self.id,
            width: self.size.width(),
            height: self.size.height(),
            drm_fourcc: XRGB8888,
            stride: self.size.stride() as u32,
            modifier: 0,
            kind: SurfaceKind::Shm,
            buffers: BUFFERS as u32,
        }
    }
}

/// Puts the pictures together and hands them to the viewer.
fn show_pictures(viewer: &Viewer, mut messages: mpsc::Receiver<Vec<u8>>) -> io::Result<()> {
    let mut receiver = Receiver::new()?;
    let mut surface: Option<Surface> = None;
    let mut surfaces = 0;
    let mut number = 0;
    while let Some(message) = messages.blocking_recv() {
        let Some(picture) = receiver.take(&message)? else {
            continue;
        };
        number += 1;
        let size = picture.changed.size();
        let is_new = picture.is_new || surface.is_none();
        if is_new {
            surfaces += 1;
        }
        let buffer = viewer.hold(surfaces, number)?;
        if is_new {
            let new = Surface::new(surfaces, size)?;
            viewer.send(&new.configure(), &new.buffers)?;
            surface = Some(new);
        }
        let surface = surface.as_mut().expect("it was just made");
        for old in &mut surface.old {
            old.merge(&picture.changed);
        }
        let old = &mut surface.old[buffer as usize];
        picture.write(old, &surface.buffers[buffer as usize])?;
        old.clear();
        let damage = match is_new {
            true => vec![Rect {
                x: 0,
                y: 0,
                width: size.width(),
                height: size.height(),
            }],
            false => picture.changed.areas(),
        };
        let frame = Message::FrameReady {
            flags: picture.flags,
            surface_id: surface.id,
            buffer,
            seq: number,
            timestamp_ns: monotonic(),
            damage,
        };
        viewer.send(&frame, &[])?;
    }
    Ok(())
}

pub(super) fn monotonic() -> u64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}

/// Takes what the viewer sends.
fn hear_viewer(
    viewer: &Viewer,
    shown: &mpsc::UnboundedSender<u64>,
    input: &mpsc::Sender<Message>,
) -> io::Result<()> {
    let gone = |()| io::Error::from(io::ErrorKind::BrokenPipe);
    loop {
        match vmlab_hv_display::receive(&viewer.stream)?.message {
            Message::Release {
                surface_id,
                buffer,
                seq,
            } => {
                viewer.release((surface_id, buffer, seq))?;
                // The viewer has three at most, so few of them wait here.
                shown.send(seq).map_err(|_| gone(()))?;
            }
            message if is_input(&message) => {
                input.blocking_send(message).map_err(|_| gone(()))?;
            }
            _ => return Err(bad("the viewer asked for what is not there")),
        }
    }
}

/// What a thread does for the viewer.
type Work = Box<dyn FnOnce(&Viewer) -> io::Result<()> + Send>;

/// Shows the console in this viewer until one of them ends.
async fn show(channels: Channels, viewer: Arc<Viewer>) -> io::Result<()> {
    let (messages, pictures) = mpsc::channel(QUEUE);
    let (cursor, mut cursors) = mpsc::channel::<Message>(QUEUE);
    let (shown, mut done) = mpsc::unbounded_channel();
    let (input, mut inputs) = mpsc::channel(INPUT_QUEUE);
    // When one of them ends, the viewer goes, and with it the others.
    let start = |name: &str, work: Work| {
        let viewer = viewer.clone();
        let thread = std::thread::Builder::new().name(name.to_owned());
        thread.spawn(move || {
            if let Err(error) = work(&viewer) {
                debug!("the console in the viewer has ended: {error}");
            }
            viewer.end();
        })
    };
    start(
        "console-picture",
        Box::new(move |viewer| show_pictures(viewer, pictures)),
    )?;
    start(
        "console-cursor",
        Box::new(move |viewer| {
            while let Some(message) = cursors.blocking_recv() {
                viewer.send(&message, &[])?;
            }
            Ok(())
        }),
    )?;
    start(
        "console-viewer",
        Box::new(move |viewer| hear_viewer(viewer, &shown, &input)),
    )?;

    let gone = |()| io::Error::from(io::ErrorKind::BrokenPipe);
    let (mut from_picture, mut to_picture) = split(channels.picture);
    let (mut from_input, mut to_input) = split(channels.input);
    let end = tokio::select! {
        end = async {
            while let Some(message) = read_message(&mut from_picture).await? {
                messages.send(message).await.map_err(|_| gone(()))?;
            }
            Ok(())
        } => end,
        end = async {
            while let Some(number) = done.recv().await {
                send_message(&mut to_picture, &FromClient::Shown(number).encode()).await?;
            }
            Ok(())
        } => end,
        end = async {
            while let Some(message) = read_message(&mut from_input).await? {
                cursor.send(decode_state(&message)?).await.map_err(|_| gone(()))?;
            }
            Ok(())
        } => end,
        end = async {
            while let Some(message) = inputs.recv().await {
                send_message(&mut to_input, &encode_display(&message)?).await?;
            }
            Ok(())
        } => end,
    };
    viewer.end();
    end
}
