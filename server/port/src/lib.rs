//! The port service of server mode (`docs/plans/server-mode/DESIGN.md`, PRD
//! §23.2). Unfinished, and only `vmlab server install` starts it.
//!
//! It owns the one network port of a server and ends TLS there. It knows which
//! key of a client belongs to which account, and passes the bytes of the
//! connection on to the link daemon of that account. It reads none of them (U7),
//! and it has no right that would let it act as an account.
//!
//! - [`gate`]: the limits for connections that are not known yet.
//! - [`list`]: the accounts and clients on disk.
//! - [`pairings`]: the open pairings.
//! - `refusals`: the log lines for strangers.
//! - [`service`]: both sockets, and who gets what.
//! - `relay`: the bytes of one connection.
//! - [`limits`]: every number.

pub mod gate;
pub mod limits;
pub mod list;
pub mod pairings;
mod refusals;
mod relay;
pub mod service;
#[cfg(test)]
mod tests;
