//! Display transport shared by the hypervisor and its consumers.
//!
//! See `PROTOCOL.md` for the versioned wire contract and integration API.

mod client;
mod core;
pub mod font;
mod input;
mod lease;
pub mod protocol;
pub mod rfb;
pub mod trace;
mod transport;

pub use client::Client;
pub use core::{
    Cursor, Desktop, DisplayServer, Frame, FrameSource, HANDSHAKE_TIMEOUT, InputSink,
    MAX_HANDSHAKES, MAX_SESSIONS, MAX_SUBSCRIPTIONS, MAX_WINDOWS, MicrophoneFeed, MicrophoneInput,
    Pixels, SoundSource, SoundTaker,
};
pub use lease::{BufferGuard, BufferLease, REVOKE_AFTER};
pub use protocol::{Capabilities, Capture, FrameFlags, Message, Rect, SoundEncoding, SurfaceKind};
pub use transport::{Packet, receive, send};

use std::io;

pub(crate) fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
