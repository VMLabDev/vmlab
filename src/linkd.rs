//! The link daemon of server mode, `vmlab __linkd` (PRD §23.2,
//! `docs/plans/server-mode/DESIGN.md`). Unfinished, and in no release.
//!
//! One runs in each account of the server that may use server mode. It
//! registers at the port service, which hands it the connections of the clients
//! of this account, and speaks the protocol of the connection with them. For now
//! it answers channels of the kind `status`, runs the commands that
//! [`crate::cli::place`] allows, mounts the files of a client
//! ([`crate::client_mount`]), and carries the consoles of machines and the port
//! forwards of the labs of a client ([`crate::client_ports`]).
//!
//! It is no part of the supervisor, and it must do no file operation below the
//! mounts that it serves (P1, P2).

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};
use vmlab_link::accounts::{
    Caller, ClientName, ClientNumber, Event, FOLDER, Registration, Unavailable,
};
use vmlab_link::conn::{Channel, Connection, Incoming};
use vmlab_link::hello::{self, Hello};
use vmlab_link::mux::{ByeCode, Kind, RefuseCode, Side};

use crate::client_mount::Mounts;
use crate::config::validate::is_dns_label;
use crate::paths::{MachineKind, lab_socket_in, machine_runtime_dir_in};
use crate::proto::client::LabClient;
use crate::remote_command;
use crate::remote_console::{clipboard, server, sound};
use crate::supervisor::registry::Registry;
use crate::version::BUILD;
use crate::{client_paths, client_ports};

/// The unit of the user that runs it (section 10).
pub(crate) const UNIT: &str = "vmlab-link.service";

/// Commands of one connection at a time. Each one is a process.
const COMMANDS: usize = 64;

/// Consoles of one connection at a time. Each one is a connection to a machine.
const CONSOLES: usize = 32;

/// Connections to port forwards at a time, as many as a client program opens.
const FORWARDS: usize = crate::client_ports::client::FLOWS;

/// W3: two programs with one key replace each other. After this many returns of
/// a program that had been replaced, with less than this time between two
/// connections, the new connection ends.
const RETURNS: usize = 3;
const RETURNS_WITHIN: Duration = Duration::from_secs(60);

/// A lab without a daemon and without a command for so long is down (F9). A
/// command that has only just made its list comes well within that time.
const IDLE: Duration = Duration::from_secs(60);

/// Programs of one client that are remembered.
const SESSIONS: usize = 8;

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
        .block_on(async {
            let program = crate::paths::vmlab_exe().context("finding vmlab")?;
            let mounts = Arc::new(Mounts::open(&crate::paths::state_dir()));
            let work = Arc::new(Work::new(program, mounts));
            stay_registered(Path::new(FOLDER), work).await
        })
}

/// What all connections share.
struct Work {
    /// The `vmlab` that commands run (P3).
    program: PathBuf,
    /// The files of the clients.
    mounts: Arc<Mounts>,
    sessions: Mutex<HashMap<ClientNumber, Sessions>>,
    /// The lab folders of the commands that run now and use files, and how many
    /// commands each one has.
    in_use: Mutex<HashMap<(ClientNumber, PathBuf), usize>>,
    /// [`IDLE`], and less in tests.
    idle: Duration,
    /// Where the sockets of the machines are.
    runtime: PathBuf,
    /// The labs of a client that have a daemon.
    labs: fn(&client_paths::Client) -> Result<client_ports::link::Labs>,
}

/// The client that a command comes from.
pub(crate) struct Owner {
    work: Arc<Work>,
    number: ClientNumber,
    name: String,
}

impl Owner {
    /// Where its files are, or would be. Nothing is mounted for that.
    pub fn client(&self) -> Result<client_paths::Client> {
        self.work.mounts.place(self.number)
    }

    pub async fn mount(&self) -> Result<()> {
        self.work.mounts.client(self.number).await.map(|_| ())
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The files of the lab in this folder of the client are needed until the
    /// value is gone.
    pub fn uses(&self, root: &Path) -> InUse {
        let lab = (self.number, root.to_owned());
        *lock(&self.work.in_use).entry(lab.clone()).or_default() += 1;
        InUse {
            work: self.work.clone(),
            lab,
        }
    }
}

pub(crate) struct InUse {
    work: Arc<Work>,
    lab: (ClientNumber, PathBuf),
}

impl Drop for InUse {
    fn drop(&mut self) {
        let mut in_use = lock(&self.work.in_use);
        if let Some(count) = in_use.get_mut(&self.lab) {
            *count -= 1;
            if *count == 0 {
                in_use.remove(&self.lab);
            }
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Work {
    fn new(program: PathBuf, mounts: Arc<Mounts>) -> Self {
        Self {
            program,
            mounts,
            sessions: Mutex::default(),
            in_use: Mutex::default(),
            idle: IDLE,
            runtime: crate::paths::runtime_dir(),
            labs: client_ports::link::labs_of,
        }
    }

    /// `false` when the key of this client is used by two programs (W3).
    fn admit(&self, client: ClientNumber, session: Option<[u8; 16]>) -> bool {
        let mut sessions = lock(&self.sessions);
        let sessions = sessions.entry(client).or_default();
        session.is_none_or(|session| sessions.admit(session, Instant::now()))
    }
}

/// The programs that had a connection with the key of one client. One program
/// has the same session number for as long as it runs, and a user has only one.
/// So a number that comes back after another one means that there are two.
#[derive(Default)]
struct Sessions {
    /// The present one last.
    seen: Vec<[u8; 16]>,
    returns: usize,
    last: Option<Instant>,
}

impl Sessions {
    fn admit(&mut self, session: [u8; 16], now: Instant) -> bool {
        let last = self.last.replace(now);
        if last.is_none_or(|last| now.duration_since(last) > RETURNS_WITHIN) {
            (self.seen, self.returns) = (Vec::new(), 0);
        }
        if self.seen.last() == Some(&session) {
            return true;
        }
        if let Some(place) = self.seen.iter().position(|seen| *seen == session) {
            self.seen.remove(place);
            self.returns += 1;
        } else if self.seen.len() == SESSIONS {
            self.seen.remove(0);
        }
        self.seen.push(session);
        self.returns < RETURNS
    }
}

/// Registers, and does it again when the port service was started again (W10).
/// The connections that are up do not depend on the registration.
async fn stay_registered(folder: &Path, work: Arc<Work>) -> Result<()> {
    let mut wait = FIRST_WAIT;
    let mut told = false;
    loop {
        let registered = async { Caller::connect(folder, BUILD).await?.register().await };
        match registered.await {
            Ok(registration) => {
                info!(account = %registration.account, "registered at the port service");
                (wait, told) = (FIRST_WAIT, false);
                serve(&registration, &work).await;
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
async fn serve(registration: &Registration, work: &Arc<Work>) {
    let account: Arc<str> = registration.account.as_str().into();
    loop {
        match registration.next().await {
            Ok(Some(Event::Connection(client, stream))) => {
                tokio::spawn(connection(client, stream, account.clone(), work.clone()));
            }
            // Its connection ends by itself, because the service has cut it.
            Ok(Some(Event::Removed(ClientName { number, name }))) => {
                info!(client = %number, name, "removed");
                let work = work.clone();
                tokio::spawn(async move { work.mounts.remove(number).await });
            }
            Ok(None) => return warn!("the port service has gone"),
            Err(error) => return warn!("lost the port service: {error}"),
        }
    }
}

/// One client, from the hello to the end.
async fn connection(client: ClientName, stream: UnixStream, account: Arc<str>, work: Arc<Work>) {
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
    if !work.admit(*number, other.session) {
        warn!(client = %number, name, "two programs use the key of this client in turn");
        connection.close(ByeCode::KeyUsedTwice).await;
        return;
    }
    let places = Arc::new(Semaphore::new(COMMANDS));
    let consoles = Arc::new(Semaphore::new(CONSOLES));
    let inputs = Arc::new(Semaphore::new(CONSOLES));
    let clipboards = Arc::new(Semaphore::new(CONSOLES));
    let sounds = Arc::new(Semaphore::new(CONSOLES));
    let microphones = Arc::new(Semaphore::new(CONSOLES));
    let forwards = Arc::new(Semaphore::new(FORWARDS));
    // It ends with this connection.
    let mut house = JoinSet::new();
    house.spawn(release_idle(work.clone(), *number));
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
            Kind::Command => {
                let Ok(place) = places.clone().try_acquire_owned() else {
                    incoming.refuse(RefuseCode::TooMany, "too many commands run at once");
                    continue;
                };
                let channel = incoming.accept();
                let owner = Owner {
                    work: work.clone(),
                    number: *number,
                    name: name.clone(),
                };
                tokio::spawn(async move {
                    remote_command::serve(channel, &owner.work.program, &owner).await;
                    drop(place);
                });
            }
            Kind::Files | Kind::Changes => {
                let (work, number) = (work.clone(), *number);
                // To mount takes a moment, and the commands do not wait for it.
                tokio::spawn(async move { files(incoming, &work, number).await });
            }
            Kind::Vnc
            | Kind::Picture
            | Kind::Input
            | Kind::Clipboard
            | Kind::Sound
            | Kind::Microphone => {
                let places = match incoming.kind() {
                    Kind::Clipboard => &clipboards,
                    // These belong to a console that is counted already.
                    Kind::Input => &inputs,
                    Kind::Sound => &sounds,
                    Kind::Microphone => &microphones,
                    _ => &consoles,
                };
                let Ok(place) = places.clone().try_acquire_owned() else {
                    incoming.refuse(RefuseCode::TooMany, "too many consoles are open");
                    continue;
                };
                let work = work.clone();
                tokio::spawn(async move {
                    console(incoming, &work.runtime).await;
                    drop(place);
                });
            }
            Kind::Forward => {
                let Ok(place) = forwards.clone().try_acquire_owned() else {
                    incoming.refuse(RefuseCode::TooMany, "too many connections are open");
                    continue;
                };
                let work = work.clone();
                tokio::spawn(async move {
                    client_ports::link::carry(incoming, &work.runtime).await;
                    drop(place);
                });
            }
            Kind::Ports => {
                let (work, number) = (work.clone(), *number);
                tokio::spawn(async move {
                    let labs = || (work.labs)(&work.mounts.place(number)?);
                    let served = client_ports::link::serve(incoming.accept(), &work.runtime, labs);
                    if let Err(error) = served.await {
                        info!(client = %number, "the channel for ports has ended: {error:#}");
                    }
                });
            }
        }
    }
    let end = connection.ended().await;
    info!(client = %number, name, "disconnected: {end}");
}

/// Tells the client which labs are down, so that it stops to serve their files
/// (F9). Only the server knows that. A lab that stays without a daemon and without
/// a command for that long is down. After the loss of the connection this begins again.
async fn release_idle(work: Arc<Work>, number: ClientNumber) {
    let idle = work.idle;
    // Since when each list is without use.
    let mut since: HashMap<(PathBuf, u64), Instant> = HashMap::new();
    loop {
        tokio::time::sleep(idle / 4).await;
        let round = async {
            let place = work.mounts.place(number)?;
            // A client whose files nobody has asked for yet has no mount.
            let Some(client) = work.mounts.present(number).await else {
                return Ok(());
            };
            let labs = client.labs().await?;
            let waiting = crate::record::delivery::retry_in_child(&work.program, &place).await?;
            let registry = Registry::load()?;
            since.retain(|lab, _| labs.contains(lab));
            for (lab, stamp) in labs {
                let root = place.place(&lab);
                let has_daemon = registry.labs().iter().any(|entry| entry.root == root);
                let has_command = lock(&work.in_use).contains_key(&(number, lab.clone()));
                let list = (lab, stamp);
                if has_daemon || has_command || waiting.contains(&list.0) {
                    since.remove(&list);
                    continue;
                }
                if since
                    .entry(list.clone())
                    .or_insert_with(Instant::now)
                    .elapsed()
                    >= idle
                {
                    info!(client = %number, "{} is down", list.0.display());
                    since.remove(&list);
                    client.release(list.0, stamp).await?;
                }
            }
            anyhow::Ok(())
        };
        if let Err(error) = round.await {
            // The next round does it.
            debug!(client = %number, "cannot look which labs are down: {error:#}");
        }
    }
}

/// The files of this client, or the changes of them.
async fn files(incoming: Incoming, work: &Work, number: ClientNumber) {
    let client = match work.mounts.client(number).await {
        Ok(client) => client,
        Err(error) => {
            warn!(client = %number, "no mount for its files: {error:#}");
            let text = format!("the server cannot show the files of this machine: {error:#}");
            return incoming.refuse(RefuseCode::NotAllowed, &text);
        }
    };
    match incoming.kind() {
        Kind::Files => client.serve_files(incoming.accept()).await,
        _ => client.serve_changes(incoming.accept()).await,
    }
}

/// The console of a machine of this account: the bytes of its VNC socket, or what the
/// native viewer needs from its display socket, or a request for its clipboard to the
/// daemon of the lab. No network reaches these sockets. The command `console` has looked at
/// the lab and the machine before. This opens no path but the one of a socket (P2).
async fn console(incoming: Incoming, runtime: &Path) {
    // The names become parts of a path.
    let names = std::str::from_utf8(incoming.data())
        .ok()
        .and_then(|name| name.split_once('/'))
        .filter(|(lab, machine)| is_dns_label(lab) && is_dns_label(machine));
    let Some((lab, machine)) = names else {
        return incoming.refuse(RefuseCode::NotAllowed, "this is no name of a machine");
    };
    let folder = machine_runtime_dir_in(runtime, lab, MachineKind::Vm, machine);
    let text = format!("{lab}/{machine} has no console now");
    let has_none = |error: anyhow::Error| {
        debug!("no console in {}: {error:#}", folder.display());
        text
    };
    let display = folder.join("display.sock");
    let ended = match incoming.kind() {
        Kind::Picture => match server::connect_picture(&display).await {
            Ok(machine) => server::serve_picture(incoming.accept(), machine).await,
            Err(error) => return incoming.refuse(RefuseCode::NotAllowed, &has_none(error)),
        },
        Kind::Input => match server::connect_input(&display).await {
            Ok(machine) => server::serve_input(incoming.accept(), machine).await,
            Err(error) => return incoming.refuse(RefuseCode::NotAllowed, &has_none(error)),
        },
        Kind::Sound => match sound::connect_sound(&display).await {
            Ok(machine) => sound::serve_sound(incoming.accept(), machine).await,
            Err(error) => return incoming.refuse(RefuseCode::NotAllowed, &has_none(error)),
        },
        Kind::Microphone => match sound::connect_microphone(&display).await {
            Ok(Some(machine)) => sound::serve_microphone(incoming.accept(), machine).await,
            Ok(None) => {
                let text = format!("{lab}/{machine} takes no microphone now");
                return incoming.refuse(RefuseCode::NotAllowed, &text);
            }
            Err(error) => return incoming.refuse(RefuseCode::NotAllowed, &has_none(error)),
        },
        Kind::Clipboard => match LabClient::connect(&lab_socket_in(runtime, lab)).await {
            Ok(daemon) => {
                let machine = machine.to_owned();
                clipboard::serve(incoming.accept(), daemon, machine).await
            }
            Err(error) => return incoming.refuse(RefuseCode::NotAllowed, &has_none(error.into())),
        },
        _ => match tokio::net::UnixStream::connect(folder.join("vnc.sock")).await {
            Ok(mut vnc) => {
                crate::vnc_auth::carry(&mut incoming.accept(), &mut vnc).await;
                Ok(())
            }
            Err(error) => return incoming.refuse(RefuseCode::NotAllowed, &has_none(error.into())),
        },
    };
    if let Err(error) = ended {
        debug!("a console has ended: {error}");
    }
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
    use std::net::SocketAddr;
    use std::os::fd::BorrowedFd;

    use tokio::net::TcpStream;
    use vmlab_link::accounts::{SOCKET, dial};
    use vmlab_link::hello::{Answer, Purpose};
    use vmlab_link::key::KeyPair;
    use vmlab_link::mux::{End, OpenError};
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

        /// Its commands run `/bin/false`.
        pub(crate) async fn link_daemon(&self, uid: u32) {
            self.link_daemon_with(uid, Path::new("/bin/false")).await;
        }

        /// The mounts of the link daemon of this account.
        fn mounts(&self, uid: u32) -> Arc<Mounts> {
            let state = self.folder.path().join(format!("state-{uid}"));
            Arc::new(Mounts::open(&state))
        }

        /// The test can look at its mounts.
        pub(crate) async fn link_daemon_with_mounts(&self, uid: u32) -> Arc<Mounts> {
            let mounts = self.mounts(uid);
            self.serve_with(uid, Path::new("/bin/false"), mounts.clone())
                .await;
            mounts
        }

        /// It refuses the files of the clients.
        pub(crate) async fn link_daemon_without_mounts(&self, uid: u32) {
            let blocked = self.folder.path().join("no-folder");
            std::fs::write(&blocked, "").unwrap();
            let mounts = Arc::new(Mounts::open(&blocked));
            self.serve_with(uid, Path::new("/bin/false"), mounts).await;
        }

        /// It ends when the value is aborted, and its connections do not.
        pub(crate) async fn link_daemon_with(
            &self,
            uid: u32,
            program: &Path,
        ) -> tokio::task::JoinHandle<()> {
            self.serve_with(uid, program, self.mounts(uid)).await
        }

        async fn serve_with(
            &self,
            uid: u32,
            program: &Path,
            mounts: Arc<Mounts>,
        ) -> tokio::task::JoinHandle<()> {
            self.serve_work(uid, Work::new(program.into(), mounts))
                .await
        }

        async fn serve_work(&self, uid: u32, work: Work) -> tokio::task::JoinHandle<()> {
            let registration = self.call(uid).await.register().await.unwrap();
            let work = Arc::new(work);
            tokio::spawn(async move { serve(&registration, &work).await })
        }

        /// It gives the ports of the labs in the file `labs` beside the mount of
        /// each client. The sockets are below `runtime`.
        pub(crate) async fn link_daemon_with_ports(&self, uid: u32, runtime: PathBuf) -> PathBuf {
            let mounts = self.mounts(uid);
            let client = mounts.place(ClientNumber([uid as u8; 16])).unwrap();
            let work = Work {
                runtime,
                labs: |client| {
                    let text = std::fs::read(client.folder().join("labs"))?;
                    Ok(serde_json::from_slice(&text)?)
                },
                ..Work::new("/bin/false".into(), mounts)
            };
            self.serve_work(uid, work).await;
            client.folder().to_owned()
        }

        /// It takes a lab for down after so long.
        pub(crate) async fn link_daemon_with_idle(&self, uid: u32, program: &Path, idle: Duration) {
            let work = Work {
                idle,
                ..Work::new(program.into(), self.mounts(uid))
            };
            self.serve_work(uid, work).await;
        }

        /// It has the machine `web/a`, whose display socket this is. The answer is the
        /// place for the socket of the lab daemon.
        pub(crate) async fn link_daemon_with_display(&self, uid: u32, display: &Path) -> PathBuf {
            let runtime = self.folder.path().join(format!("run-{uid}"));
            let folder = machine_runtime_dir_in(&runtime, "web", MachineKind::Vm, "a");
            std::fs::create_dir_all(&folder).unwrap();
            std::os::unix::fs::symlink(display, folder.join("display.sock")).unwrap();
            let lab = lab_socket_in(&runtime, "web");
            let work = Work {
                runtime,
                ..Work::new("/bin/false".into(), self.mounts(uid))
            };
            self.serve_work(uid, work).await;
            lab
        }

        /// A link daemon of a later build. It takes the channels for files, and
        /// the test does what the mount would do.
        pub(crate) async fn file_daemon(
            &self,
            uid: u32,
        ) -> tokio::sync::mpsc::UnboundedReceiver<Channel> {
            let registration = self.call(uid).await.register().await.unwrap();
            let (send, channels) = tokio::sync::mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Ok(Some(Event::Connection(_, stream))) = registration.next().await {
                    stream.set_nonblocking(true).unwrap();
                    let mut stream = tokio::net::UnixStream::from_std(stream).unwrap();
                    let own = Hello::new(BUILD, None);
                    // The test can cut it right here, and then comes the next one.
                    if hello::exchange(&mut stream, Side::Server, &own)
                        .await
                        .is_err()
                    {
                        continue;
                    }
                    let connection = Connection::start(stream, Side::Server);
                    let send = send.clone();
                    tokio::spawn(async move {
                        while let Some(incoming) = connection.next().await {
                            if incoming.kind() == Kind::Files {
                                let _ = send.send(incoming.accept());
                            }
                        }
                    });
                }
            });
            channels
        }

        pub(crate) fn address(&self) -> SocketAddr {
            self.address
        }

        /// An entry for the client of `alice` or `bob`, that connects to
        /// `address`.
        pub(crate) fn entry(&self, name: &str, address: SocketAddr) -> String {
            let ServerKey::Key(key) = self.key else {
                unreachable!("the test knows it");
            };
            let entry = serde_json::json!({
                "address": address.to_string(),
                "key": key,
                "account": name,
            });
            entry.to_string()
        }

        pub(crate) fn key_file(&self, name: &str) -> PathBuf {
            self.folder.path().join(name)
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

    #[tokio::test]
    async fn a_console_is_the_socket_of_a_machine_of_the_same_account() {
        use tokio::io::AsyncReadExt as _;

        let server = server();
        // Each account has a machine with the same name.
        let mut listeners = Vec::new();
        for (uid, name) in [(ALICE, "alice"), (BOB, "bob")] {
            let runtime = server.folder.path().join(name.to_owned() + "-run");
            let folder = machine_runtime_dir_in(&runtime, "web", MachineKind::Vm, "a");
            std::fs::create_dir_all(&folder).unwrap();
            let socket = tokio::net::UnixListener::bind(folder.join("vnc.sock")).unwrap();
            listeners.push(socket);
            let work = Work {
                runtime,
                ..Work::new("/bin/false".into(), server.mounts(uid))
            };
            server.serve_work(uid, work).await;
        }
        let own = Hello::new("0.9", Some([1; 16]));
        let connection = server.connect("alice", &own).await.unwrap();
        let (channel, machine) =
            tokio::join!(connection.open(Kind::Vnc, b"web/a"), listeners[0].accept());
        let (mut channel, (mut machine, _)) = (channel.unwrap(), machine.unwrap());
        machine.write_all(b"RFB 003.008\n").await.unwrap();
        let mut version = [0; 12];
        channel.read_exact(&mut version).await.unwrap();
        assert_eq!(&version, b"RFB 003.008\n");
        channel.write_all(&version).await.unwrap();
        machine.read_exact(&mut version).await.unwrap();
        // The machine stops, and the client hears of it.
        drop(machine);
        assert_eq!(channel.read(&mut version).await.unwrap_or(0), 0);

        // The client goes away, and the session at the machine ends.
        let (channel, machine) =
            tokio::join!(connection.open(Kind::Vnc, b"web/a"), listeners[0].accept());
        drop(channel.unwrap());
        let (mut machine, _) = machine.unwrap();
        assert_eq!(machine.read(&mut version).await.unwrap(), 0);

        for name in [
            &b"web/b"[..],
            b"web",
            b"../web/a",
            b"web/..",
            b"web/a/x",
            b"web/a\0",
            b"\xff/a",
            b"",
        ] {
            let refused = connection.open(Kind::Vnc, name).await.err().unwrap();
            assert!(matches!(refused, OpenError::Refused { .. }), "{refused}");
        }
        assert_eq!(status(&connection).await.account, "alice");
    }

    #[tokio::test]
    async fn one_client_has_only_so_many_consoles() {
        let server = server();
        let runtime = server.folder.path().join("run");
        let folder = machine_runtime_dir_in(&runtime, "web", MachineKind::Vm, "a");
        std::fs::create_dir_all(&folder).unwrap();
        let _socket = tokio::net::UnixListener::bind(folder.join("vnc.sock")).unwrap();
        let work = Work {
            runtime,
            ..Work::new("/bin/false".into(), server.mounts(ALICE))
        };
        server.serve_work(ALICE, work).await;
        let own = Hello::new("0.9", Some([1; 16]));
        let connection = server.connect("alice", &own).await.unwrap();
        let mut open = Vec::new();
        for _ in 0..CONSOLES {
            open.push(connection.open(Kind::Vnc, b"web/a").await.unwrap());
        }
        let refused = connection.open(Kind::Vnc, b"web/a").await.err().unwrap();
        assert!(
            refused.to_string().contains("too many consoles"),
            "{refused}"
        );
        // Commands have their own places.
        connection.open(Kind::Command, b"").await.unwrap();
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
                if kind == Kind::Forward {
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

    #[test]
    fn a_program_that_comes_back_after_another_one_shows_a_copied_key() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let (a, b) = ([1; 16], [2; 16]);
        // One program that loses its connection again and again.
        let mut one = Sessions::default();
        assert!((0..50).all(|n| one.admit(a, after(n))));
        // A client program that was started again, many times.
        let mut new = Sessions::default();
        assert!((0..50).all(|n| new.admit([n as u8; 16], after(n))));
        assert!(new.seen.len() <= SESSIONS);
        // Two that replace each other.
        let mut two = Sessions::default();
        let admitted: Vec<_> = [a, b, a, b, a]
            .into_iter()
            .map(|session| two.admit(session, start))
            .collect();
        assert_eq!(admitted, [true, true, true, true, false]);
        // The other one has stopped, and later this is forgotten.
        assert!(!two.admit(b, after(1)));
        assert!(two.admit(b, after(2)));
        assert!(two.admit(a, after(100)));
    }

    #[tokio::test]
    async fn a_copied_client_gets_the_reason() {
        let server = server();
        server.link_daemon(ALICE).await;
        let mut ends = Vec::new();
        for n in 0..5 {
            let own = Hello::new("0.9", Some([n % 2; 16]));
            let connection = server.connect("alice", &own).await.unwrap();
            if n < 4 {
                status(&connection).await;
            }
            ends.push(connection);
        }
        let last = ends.pop().unwrap().ended().await;
        assert_eq!(last, End::Bye(ByeCode::KeyUsedTwice));
    }

    #[tokio::test]
    async fn without_a_port_service_it_waits_and_a_wrong_one_ends_it() {
        let folder = tempfile::tempdir().unwrap();
        let work = || {
            Arc::new(Work::new(
                "/bin/false".into(),
                Arc::new(Mounts::open(folder.path())),
            ))
        };
        let wait = Duration::from_millis(200);
        let waits = tokio::time::timeout(wait, stay_registered(folder.path(), work())).await;
        assert!(waits.is_err());
        // A socket of the own account is not that of the service (U5).
        let _socket = vmlab_link::accounts::Listener::bind(folder.path()).unwrap();
        let error = stay_registered(folder.path(), work()).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("cannot be trusted"),
            "{error:#}"
        );
    }
}
