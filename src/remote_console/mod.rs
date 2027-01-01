//! The console of a machine that runs on a server (PRD §23.2, section 6a of
//! `docs/plans/server-mode/DESIGN.md`). Unfinished, and in no release.
//!
//! On the server the link daemon reads the pictures from the `display.sock` of the
//! machine and sends the blocks that changed, without loss ([`server`]). On the
//! client a helper serves a `display.sock` of its own to the native viewer
//! ([`client`]), so the viewer is the one for local machines. Keys and the pointer go through a
//! channel of their own, and the cursor comes back on it, so neither waits for a
//! large picture.
//!
//! [`sound`] has what the machine plays, and the microphone of the client when the user
//! has turned it on. [`clipboard`] carries the text of both clipboards when the user asked for it.
//! [`message`] has the bytes of all these channels, and [`picture`] finds what changed
//! and puts it together again.

pub(crate) mod client;
pub(crate) mod clipboard;
#[cfg(any(test, fuzzing))]
pub mod fuzzing;
#[cfg(test)]
mod measure;
pub(crate) mod message;
pub(crate) mod picture;
pub(crate) mod server;
pub(crate) mod sound;
#[cfg(test)]
pub(crate) mod tests;
