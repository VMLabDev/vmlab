//! The sound of a machine on a server, and the microphone of the client for it.
//!
//! Both are display messages of vmlab-hv, each way on a channel of its own (V5). The
//! first one says what the machine has, so the viewer reads the same as from vmlab-hv on
//! this machine. The viewer holds sound back for as long as the connection needs it, and
//! follows the clock of the server. Here nothing waits: a piece that is too old because
//! the connection was slow is left out.
//!
//! A channel for the microphone is there only after the user has turned it on in the
//! window (V10). Only the client opens channels, so no server can ask for it.

use std::io;

use anyhow::Result;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, split};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tracing::debug;
use vmlab_hv_display::protocol::VERSION;
use vmlab_hv_display::{Capabilities, Message};
use vmlab_link::conn::{Channel, read_message, send_message};

use super::client::monotonic;
use super::message::{SoundPacker, bad, decode_sound};
use super::server::{Machine, PATIENCE, connect, gone, thread};
use crate::clientd::Want;

/// A piece that waited for so long is not sent. The viewer waits 250 ms at most for a
/// piece, so it could not play it.
const OLD: u64 = 300_000_000;

/// Pieces that wait for the channel. vmlab-hv makes one each few milliseconds.
const QUEUE: usize = 64;

/// The longest message of the viewer, far above a piece of its microphone.
const PACKET: usize = 64 * 1024;

/// Asks for the sound, and whether there is a microphone.
pub(crate) async fn connect_sound(socket: &std::path::Path) -> Result<Machine> {
    connect(socket, Capabilities::AUDIO | Capabilities::MICROPHONE).await
}

/// `None` when the machine has no microphone, or another window has given it one.
pub(crate) async fn connect_microphone(socket: &std::path::Path) -> Result<Option<Machine>> {
    let machine = connect(socket, Capabilities::MICROPHONE).await?;
    let has_one = machine.client.capabilities.has(Capabilities::MICROPHONE);
    Ok(has_one.then_some(machine))
}

fn hello(capabilities: Capabilities) -> Message {
    Message::Hello {
        version: VERSION,
        capabilities,
    }
}

/// Sends the pieces that are still worth it. Each one has the time at which it began to
/// wait, on the clock of this machine.
async fn send_pieces(
    mut pieces: mpsc::Receiver<(u64, Message)>,
    to: &mut (impl AsyncWrite + Unpin),
    packer: &mut SoundPacker,
) -> io::Result<()> {
    while let Some((since, piece)) = pieces.recv().await {
        if monotonic().saturating_sub(since) <= OLD {
            send_message(to, &packer.encode(&piece)?).await?;
        }
    }
    Ok(())
}

/// Ends when the other side has closed its end. It has nothing to say.
async fn hear_nothing(from: &mut (impl AsyncRead + Unpin)) -> io::Result<()> {
    match read_message(from).await? {
        Some(_) => Err(bad("a message where none is allowed")),
        None => Ok(()),
    }
}

// ---- The server ----------------------------------------------------------

/// Serves a channel of the kind `sound` until one side ends.
pub(crate) async fn serve_sound(channel: Channel, machine: Machine) -> io::Result<()> {
    let (mut from_client, mut to_client) = split(channel);
    let mut packer = SoundPacker::new()?;
    let first = hello(machine.client.capabilities);
    send_message(&mut to_client, &packer.encode(&first)?).await?;

    let (sender, pieces) = mpsc::channel(QUEUE);
    let client = machine.client.clone();
    thread("console-sound", move || {
        loop {
            let message = client.receive()?.message;
            if let Message::Sound { time_ns, .. } = message {
                // While this waits, the machine goes on and keeps the newest sound.
                sender.blocking_send((time_ns, message)).map_err(gone)?;
            }
        }
    })?;
    tokio::select! {
        end = send_pieces(pieces, &mut to_client, &mut packer) => end?,
        end = hear_nothing(&mut from_client) => return end,
    }
    // The machine has gone.
    to_client.shutdown().await
}

/// Serves a channel of the kind `microphone` until one side ends. The machine records
/// from its own host again then.
pub(crate) async fn serve_microphone(channel: Channel, machine: Machine) -> io::Result<()> {
    let (mut from_client, mut to_client) = split(channel);
    let mut packer = SoundPacker::new()?;
    let first = hello(machine.client.capabilities);
    send_message(&mut to_client, &packer.encode(&first)?).await?;

    let (sender, mut wishes) = mpsc::channel(QUEUE);
    let client = machine.client.clone();
    thread("console-record", move || {
        loop {
            let message = client.receive()?.message;
            if matches!(message, Message::Capture(_)) {
                sender.blocking_send(message).map_err(gone)?;
            }
        }
    })?;
    let (pieces, mut queue) = mpsc::channel(QUEUE);
    let client = machine.client.clone();
    thread("console-microphone", move || {
        while let Some(message) = queue.blocking_recv() {
            client.send(&message)?;
        }
        Ok(())
    })?;
    let tell = async {
        while let Some(wish) = wishes.recv().await {
            send_message(&mut to_client, &packer.encode(&wish)?).await?;
        }
        to_client.shutdown().await
    };
    let hear = async {
        while let Some(message) = read_message(&mut from_client).await? {
            // When the machine takes none, the piece is lost and nothing waits.
            let _ = pieces.try_send(piece(&message)?);
        }
        Ok(())
    };
    tokio::select! {
        end = tell => end,
        end = hear => end,
    }
}

fn piece(bytes: &[u8]) -> io::Result<Message> {
    match decode_sound(bytes)? {
        message @ Message::Sound { .. } => Ok(message),
        _ => Err(bad("a display message that is no sound")),
    }
}

// ---- The client ----------------------------------------------------------

/// Serves the connections of the viewer for sound. `open` opens a channel. It goes on
/// until the viewer is gone, because the viewer connects again after each end.
pub(crate) async fn serve(
    listener: UnixListener,
    machine: &str,
    open: impl AsyncFn(Want) -> Result<UnixStream>,
) -> Result<()> {
    let mut connections = JoinSet::new();
    loop {
        let (viewer, _) = tokio::select! {
            viewer = listener.accept() => viewer?,
            Some(_) = connections.join_next() => continue,
        };
        // The viewer sends its first message at once, and opens one connection
        // after the other.
        match start(viewer, machine, &open).await {
            Ok(connection) => {
                connections.spawn(async move {
                    if let Err(error) = connection.carry().await {
                        debug!("a connection for sound has ended: {error}");
                    }
                });
            }
            Err(error) => debug!("no sound of {machine}: {error:#}"),
        }
    }
}

/// A connection of the viewer and the channel for it.
struct Connection {
    viewer: UnixStream,
    channel: UnixStream,
    is_microphone: bool,
}

async fn start(
    mut viewer: UnixStream,
    machine: &str,
    open: &impl AsyncFn(Want) -> Result<UnixStream>,
) -> Result<Connection> {
    let first = timeout(PATIENCE, read_packet(&mut viewer)).await??;
    let is_microphone = match first {
        Some(Message::Hello {
            version: VERSION,
            capabilities,
        }) => match capabilities.0 {
            Capabilities::MICROPHONE => true,
            asked if asked & Capabilities::AUDIO != 0 => false,
            _ => return Err(bad("the viewer asked for what is not there").into()),
        },
        _ => return Err(bad("this is no viewer of this version").into()),
    };
    let machine = machine.to_owned();
    let channel = match is_microphone {
        true => open(Want::Microphone(machine)).await?,
        false => open(Want::Sound(machine)).await?,
    };
    Ok(Connection {
        viewer,
        channel,
        is_microphone,
    })
}

impl Connection {
    async fn carry(self) -> io::Result<()> {
        let (mut from_server, mut to_server) = split(self.channel);
        let (mut from_viewer, mut to_viewer) = split(self.viewer);
        let is_microphone = self.is_microphone;
        let from_server = async {
            let mut is_first = true;
            while let Some(message) = read_message(&mut from_server).await? {
                let message = decode_sound(&message)?;
                let is_right = match &message {
                    Message::Hello { .. } => is_first,
                    Message::Sound { .. } => !is_first && !is_microphone,
                    Message::Capture(_) => !is_first && is_microphone,
                    _ => false,
                };
                if !is_right {
                    return Err(bad("the server sent something else than sound"));
                }
                is_first = false;
                to_viewer.write_all(&message.encode()?).await?;
            }
            Ok(())
        };
        if !is_microphone {
            return tokio::select! {
                end = from_server => end,
                end = async {
                    match read_packet(&mut from_viewer).await? {
                        Some(_) => Err(bad("the viewer sent something for the sound")),
                        None => Ok(()),
                    }
                } => end,
            };
        }
        let mut packer = SoundPacker::new()?;
        let (pieces, queue) = mpsc::channel(QUEUE);
        tokio::select! {
            end = from_server => end,
            end = send_pieces(queue, &mut to_server, &mut packer) => end,
            end = async {
                while let Some(message) = read_packet(&mut from_viewer).await? {
                    if !matches!(message, Message::Sound { .. }) {
                        return Err(bad("the viewer sent something else than its microphone"));
                    }
                    // While the connection is slow, the newest pieces are lost here and
                    // the old ones in `send_pieces`.
                    let _ = pieces.try_send((monotonic(), message));
                }
                Ok(())
            } => end,
        }
    }
}

/// The next message of the viewer. None of them has files with it.
async fn read_packet(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Message>> {
    let mut head = [0; 4];
    match stream.read_exact(&mut head).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let len = u32::from_le_bytes(head) as usize;
    if !(head.len()..=PACKET).contains(&len) {
        return Err(bad("a message of the viewer has an impossible length"));
    }
    let mut bytes = vec![0; len];
    bytes[..head.len()].copy_from_slice(&head);
    stream.read_exact(&mut bytes[head.len()..]).await?;
    Message::decode(&bytes).map(Some)
}
