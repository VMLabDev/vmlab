//! The encrypted connection of server mode (`docs/plans/server-mode/DESIGN.md`,
//! PRD §23.1). Unfinished, and in no release.
//!
//! - [`key`]: the key pair of a side and its file.
//! - [`tls`]: TLS 1.3 where each side knows the key of the other one, and the
//!   first bytes.
//! - [`hello`]: the forms of the first bytes, and the check of the version.
//! - [`pairing`]: the code and the messages of a pairing.
//! - [`frame`], [`mux`]: the frames and channels, without I/O.
//! - [`conn`]: a running connection.
//! - [`accounts`]: the socket between the port service and the accounts of the
//!   server.
//! - [`limits`]: every number.
//!
//! The port service is a program with few dependencies (P4 of the design), so
//! nothing in here uses another crate of vmlab.
//!
//! A client connects like this, and the port service and the link daemon do the
//! other half between them:
//!
//! ```text
//! tls::tune(&tcp)?;
//! let (mut stream, answer) = tls::Client::new(&pair, key).connect(tcp, Purpose::Connect, &[]).await?;
//! let (version, server) = hello::exchange(&mut stream, Side::Client, &own).await?;
//! let connection = Connection::start(stream, Side::Client);
//! let channel = connection.open(Kind::Status, b"").await?;
//! ```

pub mod accounts;
pub mod conn;
pub mod frame;
#[cfg(any(test, fuzzing))]
pub mod fuzzing;
pub mod hello;
pub mod key;
pub mod limits;
pub mod mux;
pub mod pairing;
mod queue;
#[cfg(test)]
mod tests;
pub mod tls;
