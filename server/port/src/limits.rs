//! The numbers of the port service (section 2.7 of the design, C22), in one
//! place. Those of the connection itself are in [`vmlab_link::limits`]: the time
//! for the handshake and the data that may come in it are used here as well.

use std::time::Duration;

pub use vmlab_link::limits::PORT;

/// Time for the pairing message, after the handshake and the first 9 bytes.
pub const PAIRING_MESSAGE: Duration = Duration::from_secs(10);

/// Time that a pairing is open (A1).
pub const PAIRING: Duration = Duration::from_secs(600);

/// Connections that are not known yet, in total.
pub const UNKNOWN: usize = 64;

/// The same for one address, or one /64 of IPv6.
pub const UNKNOWN_FOR_ADDRESS: usize = 8;

/// New connections of one address in [`NEW_WITHIN`].
pub const NEW_FOR_ADDRESS: u32 = 20;

/// New connections of all addresses in [`NEW_WITHIN`]. It bounds the memory for
/// the counts of [`NEW_FOR_ADDRESS`].
pub const NEW: usize = 1024;

pub const NEW_WITHIN: Duration = Duration::from_secs(1);

/// Connections of one account to the socket for the accounts (U6).
pub const ACCOUNT_CONNECTIONS: usize = 16;

/// An address gets one line in the log for its refusals in this time.
pub const REFUSALS_WITHIN: Duration = Duration::from_secs(60);

/// Addresses that have a line of their own. More of them share one.
pub const REFUSALS: usize = 1024;

/// How often the times of the last connections are written to disk.
pub const SAVE_TIMES: Duration = Duration::from_secs(60);

/// Clients of one account.
pub const CLIENTS: usize = 32;

/// The send buffers of the socket pair to a link daemon, and what the service
/// itself holds for each direction of a connection (C19).
pub const RELAY: usize = 64 * 1024;

/// The send buffer of a link daemon's place. It has room for some connections
/// that the link daemon has not taken yet, and each holds a descriptor.
pub const HAND_OVER: usize = 16 * 1024;

/// Time for the other direction after one has ended (C25 needs 2 s).
pub const LAST_BYTES: Duration = Duration::from_secs(3);

/// Time in which a client must take [`RELAY`] bytes.
pub const STUCK: Duration = Duration::from_secs(30);

/// Time in which a client reads the answer that refuses it.
pub const REFUSAL: Duration = Duration::from_secs(1);
