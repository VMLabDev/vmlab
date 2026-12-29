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
use vmlab_link::accounts::{Caller, ClientName, Event, FOLDER, Registration, Unavailable};
use vmlab_link::conn::{Channel, Connection};
use vmlab_link::hello::{self, Hello};
use vmlab_link::mux::{Kind, RefuseCode, Side};

use crate::version::BUILD;

/// The waits between two tries to register: doubled from the first to the last.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LAST_WAIT: Duration = Duration::from_secs(30);

/// What a channel of the kind `status` answers, as one message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Status {
    /// The build of the link daemon.
    pub(crate) build: String,
    /// The account on the server.
    pub(crate) account: String,
    /// The name that the server has for this client.
    pub(crate) client: String,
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
            Ok(Some(Event::Connection(client, stream))) => {
                tokio::spawn(connection(client, stream, account.clone()));
            }
            // Its connection ends by itself, because the service has cut it.
            Ok(Some(Event::Removed(ClientName { number, name }))) => {
                info!(client = %number, name, "removed");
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

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::os::fd::BorrowedFd;
    use std::sync::Mutex;

    use tokio::net::TcpStream;
    use vmlab_link::accounts::{ClientNumber, SOCKET, dial};
    use vmlab_link::hello::{Answer, Purpose};
    use vmlab_link::key::KeyPair;
    use vmlab_link::mux::{ByeCode, OpenError};
    use vmlab_link::tls::{Client, ServerKey};
    use vmlab_port::list::{Account, Client as Paired, List};
    use vmlab_port::service::{Accounts, Listen, Options, Service};

    use super::*;

    pub(crate) const ALICE: u32 = 4_000_001;
    pub(crate) const BOB: u32 = 4_000_002;

    /// The caller is who the test says: a test program has one account.
    #[derive(Clone, Default)]
    struct Machine(Arc<Mutex<u32>>);

    impl Accounts for Machine {
        fn caller(&self, _: BorrowedFd<'_>) -> std::io::Result<u32> {
            Ok(*self.0.lock().unwrap())
        }

        fn name(&self, uid: u32) -> std::io::Result<Option<String>> {
            Ok(HashMap::from([(ALICE, "alice".into()), (BOB, "bob".into())]).remove(&uid))
        }

        fn uid(&self, _: &str) -> std::io::Result<Option<u32>> {
            Ok(None)
        }
    }

    pub(crate) struct Server {
        folder: tempfile::TempDir,
        machine: Machine,
        address: SocketAddr,
        key: ServerKey,
    }

    fn key(folder: &Path, name: &str) -> KeyPair {
        KeyPair::load_or_create(&folder.join(name)).unwrap()
    }

    /// A folder that no other account can open, as the service wants it.
    fn private_folder() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt as _;

        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    /// The port service with one client each for alice and bob.
    pub(crate) fn server() -> Server {
        let folder = private_folder();
        let mut list = List::default();
        for (uid, name) in [(ALICE, "alice"), (BOB, "bob")] {
            list.accounts.push(Account {
                uid,
                name: name.into(),
            });
            list.clients.push(Paired {
                number: ClientNumber([uid as u8; 16]),
                name: format!("{name}'s laptop"),
                account: uid,
                key: key(folder.path(), name).public(),
            });
        }
        list.save(folder.path()).unwrap();
        let options = Options {
            build: "0.1".into(),
            listen: Listen::Address("127.0.0.1:0".parse().unwrap()),
            address: None,
            state: folder.path().into(),
            run: folder.path().into(),
        };
        let machine = Machine::default();
        let service = Service::open(&options, machine.clone()).unwrap();
        let server = Server {
            address: service.address().unwrap(),
            key: ServerKey::Key(service.key()),
            folder,
            machine,
        };
        tokio::spawn(service.run());
        server
    }

    impl Server {
        /// Calls the port service as this account.
        pub(crate) async fn call(&self, uid: u32) -> Caller {
            *self.machine.0.lock().unwrap() = uid;
            let packets = dial(&self.folder.path().join(SOCKET)).unwrap();
            Caller::greet(packets, BUILD).await.unwrap()
        }

        pub(crate) async fn link_daemon(&self, uid: u32) {
            let registration = self.call(uid).await.register().await.unwrap();
            tokio::spawn(async move { serve(&registration).await });
        }

        async fn connect(&self, name: &str, own: &Hello) -> Result<Connection, hello::HelloError> {
            let tcp = TcpStream::connect(self.address).await.unwrap();
            let client = Client::new(&key(self.folder.path(), name), self.key);
            let (mut stream, answer) = client.connect(tcp, Purpose::Connect, b"").await.unwrap();
            assert_eq!(answer, Answer::Yes);
            hello::exchange(&mut stream, Side::Client, own).await?;
            Ok(Connection::start(stream, Side::Client))
        }
    }

    async fn status(connection: &Connection) -> Status {
        let mut channel = connection.open(Kind::Status, b"").await.unwrap();
        channel.shutdown().await.unwrap();
        let text = channel.read_message().await.unwrap().unwrap();
        assert_eq!(channel.read_message().await.unwrap(), None);
        serde_json::from_slice(&text).unwrap()
    }

    #[tokio::test]
    async fn status_comes_from_the_link_daemon_of_the_clients_account() {
        let server = server();
        server.link_daemon(ALICE).await;
        server.link_daemon(BOB).await;
        let own = Hello::new("0.9", Some([1; 16]));
        for name in ["alice", "bob"] {
            let connection = server.connect(name, &own).await.unwrap();
            let expected = Status {
                build: BUILD.into(),
                account: name.into(),
                client: format!("{name}'s laptop"),
            };
            assert_eq!(status(&connection).await, expected);
            // What it cannot do yet does not end the connection.
            for kind in Kind::ALL {
                if kind != Kind::Status {
                    let refused = connection.open(kind, b"").await.err().unwrap();
                    assert!(matches!(refused, OpenError::Refused { .. }), "{refused}");
                }
            }
            assert_eq!(status(&connection).await, expected);
            connection.close(ByeCode::Ended).await;
        }
    }

    #[tokio::test]
    async fn a_client_of_another_version_learns_what_to_update() {
        let server = server();
        server.link_daemon(ALICE).await;
        let newer = Hello {
            lowest: 8,
            highest: 9,
            ..Hello::new("9.0", Some([1; 16]))
        };
        let Err(hello::HelloError::Version(mismatch)) = server.connect("alice", &newer).await
        else {
            panic!("the versions fit");
        };
        assert_eq!(mismatch.update, Side::Server);
        assert_eq!(mismatch.server_build, BUILD);
    }

    #[tokio::test]
    async fn without_a_port_service_it_waits_and_a_wrong_one_ends_it() {
        let folder = tempfile::tempdir().unwrap();
        let wait = Duration::from_millis(200);
        let waits = tokio::time::timeout(wait, stay_registered(folder.path())).await;
        assert!(waits.is_err());
        // A socket of the own account is not that of the service (U5).
        let _socket = vmlab_link::accounts::Listener::bind(folder.path()).unwrap();
        let error = stay_registered(folder.path()).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("cannot be trusted"),
            "{error:#}"
        );
    }
}
