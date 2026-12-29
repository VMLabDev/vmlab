//! The numbers of the connection (C22 of the design), in one place. The limits
//! that the port service needs for connections that are not known yet are its
//! own.

use std::time::Duration;

/// The port of a server, when its administrator has not chosen another (C1).
pub const PORT: u16 = 8655;

/// The data of one frame. With its header a frame fills one TLS record.
pub const FRAME_DATA: usize = 16_376;

/// Channels in one connection. A channel counts until both directions have
/// ended and the program here has let go of it.
pub const CHANNELS: usize = 1024;

/// The part of the window that each channel always has (C21).
pub const BASE_WINDOW: u32 = 64 * 1024;

/// The first window of a channel that carries files, as far as the store
/// allows it (C20).
pub const BULK_WINDOW: u32 = 1024 * 1024;

/// The largest window of a channel.
pub const MAX_WINDOW: u32 = 4 * 1024 * 1024;

/// What all windows of one receiver together may have above their base (C21).
pub const WINDOW_STORE: u32 = 32 * 1024 * 1024;

/// A window grows when its half was used up within this time.
pub const WINDOW_GROWS_WITHIN: Duration = Duration::from_millis(100);

/// What a channel holds of its own data that was not sent yet.
pub const SEND_BUFFER: usize = 256 * 1024;

/// The data of a kind in `OPEN`.
pub const OPEN_DATA: usize = 1024;

/// The text of a `REFUSE`.
pub const REFUSE_TEXT: usize = 512;

/// One message in a channel. The content of files is not a message.
pub const MESSAGE: usize = 1024 * 1024;

/// One of this many data frames is a bulk frame when one waits (C18).
pub const BULK_SHARE: u32 = 8;

/// What the driver hands to the socket at once. It can no longer be overtaken.
pub const WRITE_BATCH: usize = 64 * 1024;

/// `TCP_NOTSENT_LOWAT` of the socket (C19).
pub const NOT_SENT: u32 = 128 * 1024;

/// A side that received nothing for this long sends `PING` (W1).
pub const PING_AFTER: Duration = Duration::from_secs(2);

/// A side that received nothing for this long takes the connection as dead.
pub const DEAD_AFTER: Duration = Duration::from_secs(6);

/// The time that the side that ends the connection has for all that is left: a
/// write that is under way, the `BYE` and the wait for the other side (C25).
pub const BYE_WAIT: Duration = Duration::from_secs(2);

/// Time for the TLS handshake with the first bytes, and once more for the hello.
pub const HANDSHAKE_TIME: Duration = Duration::from_secs(10);

/// What a side reads before the other one has proved its key.
pub const HANDSHAKE_DATA: usize = 64 * 1024;

/// The content of a hello.
pub const HELLO: usize = 512;

/// The name of a client in the pairing message.
pub const CLIENT_NAME: usize = 64;

/// The pairing message with its length: a code and a name.
pub const PAIRING_MESSAGE: usize = 2 + 16 + 1 + CLIENT_NAME;

/// The pairing answer with its length: a number and two texts.
pub const PAIRING_ANSWER: usize = 2 + 16 + 2 * (1 + 255);
