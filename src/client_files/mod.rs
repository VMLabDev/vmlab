//! The files of a client that a server may use (section 6 of
//! `docs/plans/server-mode/DESIGN.md`, PRD §23.4). Unfinished, and in no
//! release.
//!
//! A lab on a server works on the files of the client. This is the client's
//! side of it, which trusts nothing that the server says:
//!
//! - [`list`] makes the list of allowed paths out of the lab file (F8),
//! - [`accepted`] keeps what the user has accepted outside of the lab folder
//!   (F10),
//! - [`served`] has the lists of the labs in use (F9),
//! - [`tree`] says what the lists allow for a path,
//! - [`message`] has the messages of a channel of the kind `files`,
//! - [`server`] answers them (F11 to F15),
//! - [`watch`] tells the server about changes (F16).

pub(crate) mod accepted;
#[cfg(any(test, fuzzing))]
pub mod fuzzing;
pub(crate) mod list;
pub(crate) mod message;
pub(crate) mod served;
pub(crate) mod server;
#[cfg(test)]
mod tests;
mod tree;
pub(crate) mod watch;
