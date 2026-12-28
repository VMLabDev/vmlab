//! The link daemon of server mode, `vmlab __linkd` (PRD §23.2,
//! `docs/plans/server-mode/DESIGN.md`). Unfinished: nothing starts it yet.
//!
//! One runs in each account of the server that may use server mode. It
//! registers at the port service, which hands it the connections of the clients
//! of this account, and speaks the protocol of the connection with them. For now
//! it answers only channels of the kind `status`.
//!
//! It is no part of the supervisor, and it must do no file operation below the
//! mount that it will serve (P1, P2).

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;
use tracing::{info, warn};
use vmlab_link::accounts::{Caller, ClientName, FOLDER, Registration, Unavailable};
use vmlab_link::conn::{Channel, Connection};
use vmlab_link::hello::{self, Hello};
use vmlab_link::mux::{Kind, RefuseCode, Side};

use crate::version::BUILD;

/// The waits between two tries to register: doubled from the first to the last.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LAST_WAIT: Duration = Duration::from_secs(30);

/// What a channel of the kind `status` answers, as one message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Status {
    /// The build of the link daemon.
    build: String,
    /// The account on the server.
    account: String,
    /// The name that the server has for this client.
    client: String,
}

/// Runs in the foreground until the port service refuses this account.
pub fn run() -> Result<()> {
    tokio::runtime::Runtime::new()
        .context("creating tokio runtime")?
        .block_on(stay_registered(Path::new(FOLDER)))
}

/// Registers, and does it again when the port service was started again (W10).
/// The connections that are up do not depend on the registration.
async fn stay_registered(folder: &Path) -> Result<()> {
    let mut wait = FIRST_WAIT;
    let mut told = false;
    loop {
        let registered = async { Caller::connect(folder, BUILD).await?.register().await };
        match registered.await {
            Ok(registration) => {
                info!(account = %registration.account, "registered at the port service");
                (wait, told) = (FIRST_WAIT, false);
                serve(&registration).await;
            }
            Err(error) if error.may_pass() => {
                // Said once, and not again with each try.
                if !std::mem::replace(&mut told, true) {
                    warn!("{error}. Trying again");
                }
            }
            Err(error) => return Err(final_error(error)),
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(LAST_WAIT);
    }
}

fn final_error(error: Unavailable) -> anyhow::Error {
    anyhow::Error::new(error).context("cannot be the link daemon of this account")
}

/// Takes the connections of clients until the port service goes away.
async fn serve(registration: &Registration) {
    let account: Arc<str> = registration.account.as_str().into();
    loop {
        match registration.next().await {
            Ok(Some((client, stream))) => {
                tokio::spawn(connection(client, stream, account.clone()));
            }
            Ok(None) => return warn!("the port service has gone"),
            Err(error) => return warn!("lost the port service: {error}"),
        }
    }
}

/// One client, from the hello to the end.
async fn connection(client: ClientName, stream: UnixStream, account: Arc<str>) {
    let ClientName { number, name } = &client;
    let ready = async {
        stream.set_nonblocking(true)?;
        let mut stream = tokio::net::UnixStream::from_std(stream)?;
        let own = Hello::new(BUILD, None);
        let (_, other) = hello::exchange(&mut stream, Side::Server, &own).await?;
        anyhow::Ok((stream, other))
    };
    let (stream, other) = match ready.await {
        Ok(ready) => ready,
        Err(error) => return warn!(client = %number, name, "no connection: {error}"),
    };
    info!(client = %number, name, build = other.build, "connected");
    let connection = Connection::start(stream, Side::Server);
    while let Some(incoming) = connection.next().await {
        match incoming.kind() {
            Kind::Status => {
                let status = Status {
                    build: BUILD.to_owned(),
                    account: account.to_string(),
                    client: name.clone(),
                };
                tokio::spawn(answer_status(incoming.accept(), status));
            }
            Kind::Command | Kind::Files | Kind::Changes | Kind::Vnc | Kind::Forward => {
                incoming.refuse(
                    RefuseCode::UnknownKind,
                    "the vmlab on the server cannot do this yet",
                );
            }
        }
    }
    let end = connection.ended().await;
    info!(client = %number, name, "disconnected: {end}");
}

async fn answer_status(mut channel: Channel, status: Status) {
    let answer = async {
        let text = serde_json::to_vec(&status)?;
        channel.send_message(&text).await?;
        channel.shutdown().await
    };
    // The client went away.
    let _ = answer.await;
}
