//! The client program of server mode, `vmlab __clientd` (P5, sections 1 and 9
//! of `docs/plans/server-mode/DESIGN.md`, PRD §23.5). Unfinished, and in no
//! release.
//!
//! One runs for each user of a client. It holds one connection to each server
//! that is in use, and connects again by itself after a cut. The first command
//! that needs a server starts it, and it ends 60 s after nothing needs it. The
//! commands reach it over a socket in the runtime directory. It carries commands
//! and serves the files of the labs ([`crate::client_files`]) and their port
//! forwards ([`crate::client_ports`]).

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncWriteExt as _, copy, split};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, Command};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tracing::{info, warn};
use vmlab_link::conn::{Channel, Connection, read_message, send_message};
use vmlab_link::key::random;
use vmlab_link::limits::HANDSHAKE_TIME;
use vmlab_link::mux::{ByeCode, ChannelError, End, Kind, OpenError};

use crate::client_files;
use crate::client_files::list::List;
use crate::client_files::served::Served;
use crate::client_files::server::{self, FileServer};
use crate::client_ports::client::{Ports, Way};
use crate::known_servers::{Known, NoConnection, Servers};
use crate::proto::server::SocketGuard;
use crate::version::BUILD;

/// A server is needed for this long after the last command, and the program
/// lives for as long (section 1).
const UNNEEDED: Duration = Duration::from_secs(60);

/// How often it looks if something is not needed any more.
const HOUSEKEEPING: Duration = Duration::from_secs(1);

/// W2: how long a loss is a new one, the time for one try in it, and the pause
/// after such a try.
const NEW_LOSS: Duration = Duration::from_secs(30);
const QUICK_TRY: Duration = Duration::from_secs(2);
const QUICK_PAUSE: Duration = Duration::from_millis(500);

/// The pauses after that. The last one stays.
const PAUSES: [u64; 5] = [2, 4, 8, 16, 30];

/// The time for one try that a command waits for, and for each later one.
const FULL_TRY: Duration = HANDSHAKE_TIME;

/// Time for all that the program does before it answers a command.
const ANSWER: Duration = Duration::from_secs(60);

/// After this a command says what it waits for.
const NOTICE: Duration = Duration::from_secs(3);

/// Tries to open a channel, when connections end just then.
const OPENS: usize = 3;

/// Time for a message on the local socket.
const LOCAL: Duration = Duration::from_secs(10);

/// Time for one way to start this program, for all of them, and the most tries.
const START: Duration = Duration::from_secs(5);
const STARTS: Duration = Duration::from_secs(20);
const MOST_STARTS: usize = 6;

/// The pause after a channel for files that has ended while the connection is up.
const FILES_AGAIN: Duration = Duration::from_secs(1);

/// What the way through `wslg.exe` does not keep of the environment, and this
/// program needs.
const ENVIRONMENT: [&str; 6] = [
    "HOME",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "RUST_LOG",
];

/// Beside them the umask, in octal digits: files that the server makes get the
/// rights that a command of this user would give them (F15).
const UMASK: &str = "umask";

/// Goes with them too: the file for the log.
const LOG: &str = "log";

// ---- The local socket ----------------------------------------------------

/// The first message of the program. It keeps its form in all versions, and so
/// does [`Ask::Leave`], so that a new vmlab can replace an old program (W9).
#[derive(Debug, Serialize, Deserialize)]
struct Welcome {
    build: String,
}

/// The first message of a command.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Ask {
    /// End: a vmlab of another build takes the place.
    Leave,
    Server {
        name: String,
        want: Want,
    },
    /// Serve the files of a lab to this server.
    Files {
        name: String,
        list: Box<List>,
    },
}

/// What a command needs a server for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Want {
    /// Only to know if it can be reached.
    State,
    /// A channel for one command. All bytes after the answer are its bytes.
    Command,
    /// The same for the console of this machine, as `lab/machine`: its VNC socket.
    Console(String),
    /// Its pictures for the native viewer ([`crate::remote_console`]).
    Picture(String),
    /// Its input and its cursor.
    Input(String),
    /// One question to its clipboard.
    Clipboard(String),
    /// What it plays.
    Sound(String),
    /// The microphone of this machine for it.
    Microphone(String),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Reply {
    Up {
        /// The build of the vmlab on the server.
        build: String,
        /// Something that the user has to know, said one time.
        #[serde(default)]
        warning: Option<String>,
    },
    /// The list is on the disk and in use.
    Serving {
        /// Ports that the lab wants and something else has now, each as a
        /// sentence.
        taken: Vec<String>,
    },
    Down {
        /// In a few words, for a list.
        short: String,
        /// For the user.
        text: String,
    },
}

/// No connection to the server.
#[derive(Debug, thiserror::Error)]
#[error("{text}")]
pub(crate) struct Down {
    pub short: String,
    text: String,
}

impl Down {
    /// The server is there and does not give this.
    pub fn is_refused(&self) -> bool {
        self.short == NoConnection::Refused(String::new()).short()
    }
}

fn socket_path() -> PathBuf {
    crate::paths::runtime_dir().join("client.sock")
}

async fn send(stream: &mut UnixStream, message: &impl Serialize) -> io::Result<()> {
    let message = serde_json::to_vec(message)?;
    timeout(LOCAL, send_message(stream, &message)).await?
}

async fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> io::Result<Option<T>> {
    let message = timeout(LOCAL, read_message(stream)).await??;
    Ok(message
        .map(|message| serde_json::from_slice(&message))
        .transpose()?)
}

/// Only the own account may be at the other end (P5). The kernel says who it
/// is.
fn is_own(stream: &UnixStream) -> bool {
    let own = nix::unistd::geteuid().as_raw();
    stream.peer_cred().is_ok_and(|peer| peer.uid() == own)
}

// ---- A command -----------------------------------------------------------

/// Asks the client program for a server, and starts the program when it does
/// not run. An error of the kind [`Down`] tells why the server is not there.
pub(crate) async fn call(server: &str, want: Want) -> Result<UnixStream> {
    // A name that is not known needs no program.
    Servers::open()?.load(server)?;
    let (stream, _) = call_at(&socket_path(), server, want, start_program).await?;
    Ok(stream)
}

/// Serves the files of a lab to this server, from now until the lab is down
/// there. It does not need the server to be there. It gives what the user has to
/// know about the ports of the lab.
pub(crate) async fn serve_files(server: &str, list: List) -> Result<Vec<String>> {
    Servers::open()?.load(server)?;
    serve_files_at(&socket_path(), server, list, start_program).await
}

async fn serve_files_at(
    path: &Path,
    server: &str,
    list: List,
    start: impl AsyncFn(usize) -> Result<Child>,
) -> Result<Vec<String>> {
    let ask = Ask::Files {
        name: server.to_owned(),
        list: Box::new(list),
    };
    let mut stream = reach_program(path, start).await?;
    send(&mut stream, &ask).await?;
    match receive(&mut stream).await? {
        Some(Reply::Serving { taken }) => Ok(taken),
        Some(Reply::Down { short, text }) => bail!(Down { short, text }),
        Some(Reply::Up { .. }) | None => bail!("the client program of vmlab has ended"),
    }
}

/// The build of the vmlab on the server, when it is there.
pub(crate) async fn state(server: &str) -> Result<String> {
    let path = socket_path();
    let (_, build) = call_at(&path, server, Want::State, start_program).await?;
    Ok(build)
}

async fn call_at(
    path: &Path,
    server: &str,
    want: Want,
    start: impl AsyncFn(usize) -> Result<Child>,
) -> Result<(UnixStream, String)> {
    let mut stream = reach_program(path, start).await?;
    let ask = Ask::Server {
        name: server.to_owned(),
        want,
    };
    send(&mut stream, &ask).await?;
    let reply = {
        // The program has its own limits for all that it does here.
        let answer = async {
            let message = timeout(ANSWER, read_message(&mut stream)).await??;
            let message = message.context("the client program of vmlab has ended")?;
            anyhow::Ok(serde_json::from_slice(&message)?)
        };
        let mut answer = std::pin::pin!(answer);
        tokio::select! {
            reply = &mut answer => reply?,
            () = sleep(NOTICE) => {
                eprintln!("Connecting to the server \"{server}\".");
                answer.await?
            }
        }
    };
    match reply {
        Reply::Up { build, warning } => {
            if let Some(warning) = warning {
                eprintln!("warning: {warning}.");
            }
            Ok((stream, build))
        }
        Reply::Down { short, text } => bail!(Down { short, text }),
        Reply::Serving { .. } => bail!("the client program of vmlab has given another answer"),
    }
}

/// The program of this build, after its first message.
async fn reach_program(
    path: &Path,
    start: impl AsyncFn(usize) -> Result<Child>,
) -> Result<UnixStream> {
    if let Some(folder) = path.parent() {
        // Refuses a folder of somebody else.
        crate::paths::ensure_private_dir(folder)?;
    }
    let deadline = Instant::now() + STARTS;
    let mut started: Option<(Child, Instant)> = None;
    let mut starts = 0;
    loop {
        if let Ok(mut stream) = UnixStream::connect(path).await {
            ensure!(
                is_own(&stream),
                "another account answers at {}, so nothing was sent there",
                path.display()
            );
            match receive::<Welcome>(&mut stream).await {
                Ok(Some(welcome)) if welcome.build == BUILD => return Ok(stream),
                Ok(Some(_)) => {
                    // It closes its socket before it answers with its end.
                    let _ = send(&mut stream, &Ask::Leave).await;
                    let _ = receive::<Welcome>(&mut stream).await;
                }
                // It is just ending.
                Ok(None) | Err(_) => {}
            }
        } else {
            let ended = match &mut started {
                Some((child, at)) => child.try_wait()?.is_some() || at.elapsed() > START,
                None => true,
            };
            // One that has ended has lost against another one that was started
            // at the same time, or it cannot start this way.
            if ended && starts < MOST_STARTS {
                started = Some((start(starts).await?, Instant::now()));
                starts += 1;
            }
        }
        ensure!(
            Instant::now() < deadline && (starts < MOST_STARTS || !is_over(&mut started)),
            "the client program of vmlab did not start. Its log is {}",
            log_path().display()
        );
        sleep(Duration::from_millis(50)).await;
    }
}

fn is_over(started: &mut Option<(Child, Instant)>) -> bool {
    let child = started.as_mut().map(|(child, _)| child.try_wait());
    child.is_none_or(|status| !matches!(status, Ok(None)))
}

fn log_path() -> PathBuf {
    crate::paths::state_dir().join("clientd.log")
}

fn open_log(path: &Path) -> Result<std::fs::File> {
    std::fs::File::options()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

/// Starts the program so that it outlives this command, its terminal and its
/// session. `before` is how many tries there were.
async fn start_program(before: usize) -> Result<Child> {
    let exe = crate::paths::vmlab_exe()?;
    crate::paths::ensure_dir(&crate::paths::state_dir())?;
    let log = open_log(&log_path())?;
    let mut ways = Vec::new();
    if let Some(distribution) = wsl_distribution() {
        match wsl_command(&exe, &distribution).await {
            Some(command) => ways.push(command),
            None if before == 0 => wsl_note(),
            None => {}
        }
    }
    let has_wsl = !ways.is_empty();
    ways.push(scope_command(&exe));
    let mut plain = Command::new(&exe);
    plain.arg("__clientd");
    ways.push(plain);
    if has_wsl && before == 1 {
        wsl_note();
    }
    let last = ways.len() - 1;
    for command in ways.iter_mut().skip(before.min(last)) {
        command
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?);
        match command.spawn() {
            // Such as a system without systemd.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => return result.context("starting the client program of vmlab"),
        }
    }
    bail!(
        "cannot start the client program of vmlab: {} is gone",
        exe.display()
    )
}

/// In a scope of its own, as the supervisor (PRD §3.1).
fn scope_command(exe: &Path) -> Command {
    let mut command = Command::new("systemd-run");
    command.args([
        "--user",
        "--scope",
        "--quiet",
        "--description=vmlab client program",
    ]);
    if exe.as_os_str().as_encoded_bytes().contains(&b'$') {
        command.arg("--expand-environment=no");
    }
    command.arg("--").arg(exe).arg("__clientd");
    command
}

/// The name of the distribution when this is WSL (WS3).
pub(crate) fn wsl_distribution() -> Option<String> {
    let system = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let name = std::env::var("WSL_DISTRO_NAME").ok()?;
    let is_wsl = system.to_lowercase().contains("microsoft");
    (is_wsl && !name.is_empty()).then_some(name)
}

fn wsl_note() {
    eprintln!(
        "vmlab cannot keep WSL running from here, so the connection to the server ends when the \
         last window of WSL is closed."
    );
}

/// Through `wslg.exe`, so that Windows counts the program and WSL does not stop
/// while it runs (WS1). `None` when there is no such way here.
async fn wsl_command(exe: &Path, distribution: &str) -> Option<Command> {
    // The drive can be mounted at another place than /mnt/c.
    let windows = r"C:\Program Files\WSL\wslg.exe";
    let found = Command::new("wslpath").args(["-u", windows]).output();
    let found = timeout(LOCAL, found).await.ok()?.ok()?;
    let wslg = PathBuf::from(String::from_utf8(found.stdout).ok()?.trim_end());
    let user = nix::unistd::User::from_uid(nix::unistd::geteuid()).ok()??;
    let mut variables: HashMap<_, _> = ENVIRONMENT
        .into_iter()
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    variables.extend(own_umask().map(|umask| (UMASK, umask)));
    variables.insert(LOG, log_path().to_str()?.to_owned());
    if !wslg.is_file() {
        return None;
    }
    let words = wsl_words(exe, distribution, &user.name, &variables)?;
    // Not the `.exe` itself: the entry for it can be gone from the kernel (L3).
    let mut command = Command::new("/init");
    command.arg(wslg).args(words);
    Some(command)
}

/// As the kernel writes it. To ask in the usual way would change it.
fn own_umask() -> Option<String> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let umask = status.lines().find_map(|line| line.strip_prefix("Umask:"));
    umask.map(|umask| umask.trim().to_owned())
}

/// What follows the path of `wslg.exe`. The words pass through a command line of
/// Windows and a shell, so only plain characters go there, and the environment
/// as hexadecimal digits.
fn wsl_words(
    exe: &Path,
    distribution: &str,
    user: &str,
    variables: &HashMap<&str, String>,
) -> Option<Vec<String>> {
    let is_plain = |word: &&str| {
        let good = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
        !word.is_empty() && word.chars().all(good)
    };
    let [exe, distribution, user] = [exe.to_str()?, distribution, user]
        .map(|word| Some(word).filter(is_plain).map(str::to_owned));
    let environment = hex::encode(serde_json::to_vec(variables).ok()?);
    Some(vec![
        "wslg.exe".into(),
        "-d".into(),
        distribution?,
        "-u".into(),
        user?,
        "--cd".into(),
        "/".into(),
        "--".into(),
        exe?,
        "__clientd".into(),
        "--environment".into(),
        environment,
    ])
}

// ---- The program ---------------------------------------------------------

/// Runs in the foreground until nothing needs it.
pub fn run(environment: Option<String>) -> Result<()> {
    if let Some(environment) = environment {
        return Err(start_again(&environment)?).context("starting vmlab again");
    }
    crate::supervisor::start_session();
    raise_file_limit();
    let runtime = tokio::runtime::Runtime::new().context("creating tokio runtime")?;
    runtime.block_on(async {
        let program = Program::new(Servers::open()?)?;
        serve(&socket_path(), program).await
    })
}

/// A server can have many files open here, and the usual limit is 1,024.
fn raise_file_limit() {
    use rustix::process::{Resource, getrlimit, setrlimit};

    let mut limit = getrlimit(Resource::Nofile);
    limit.current = limit.maximum;
    if let Err(error) = setrlimit(Resource::Nofile, limit) {
        warn!("cannot raise the limit of open files: {error}");
    }
}

/// Puts the environment in place. A process cannot change its own one safely, so
/// this program starts itself again in its place. It comes back only with an
/// error.
fn start_again(environment: &str) -> Result<io::Error> {
    use std::os::unix::process::CommandExt as _;

    let text = hex::decode(environment).context("the environment is no hexadecimal text")?;
    let variables: HashMap<String, String> = serde_json::from_slice(&text)?;
    if let Some(umask) = variables.get(UMASK) {
        let umask = u32::from_str_radix(umask, 8).context("the umask is no octal number")?;
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(umask & 0o777));
    }
    let known = |(name, _): &(String, String)| ENVIRONMENT.contains(&name.as_str());
    let mut command = std::process::Command::new(crate::paths::self_exe()?);
    command.arg("__clientd");
    if let Some(log) = variables.get(LOG) {
        // What comes from `wslg.exe` is a pipe to the command that started this.
        // It breaks when the terminal of that command is closed.
        let log = open_log(Path::new(log))?;
        command.stdout(log.try_clone()?).stderr(log);
    }
    command.envs(variables.into_iter().filter(known));
    Ok(command.exec())
}

/// Serves the socket until nothing needs the program, or a vmlab of another
/// build takes its place.
async fn serve(path: &Path, program: Arc<Program>) -> Result<()> {
    let guard = SocketGuard::acquire(path)
        .await
        .context("a client program is already running")?;
    match std::fs::remove_file(path) {
        // It was left by a program that was killed (WS4).
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = crate::labd::one_shot::bind_private(path)
        .with_context(|| format!("binding {}", path.display()))?;
    info!(build = BUILD, "started");
    program.serve_last();
    let left = tokio::select! {
        left = accept(&listener, &program) => Some(left),
        () = keep_house(&program) => None,
    };
    // In this order, so that a command that comes now finds no socket and starts
    // the next program.
    let _ = std::fs::remove_file(path);
    drop(listener);
    drop(guard);
    match left {
        Some(caller) => {
            info!("another build takes the place");
            drop(caller);
        }
        None => info!("nothing needs a server any more"),
    }
    program.close().await;
    Ok(())
}

/// Takes the callers. It comes back with the one that wants the place.
async fn accept(listener: &UnixListener, program: &Arc<Program>) -> UnixStream {
    let (leave, mut left) = tokio::sync::mpsc::channel(1);
    loop {
        let stream = tokio::select! {
            Some(caller) = left.recv() => return caller,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(error) => {
                    warn!("cannot take a caller: {error}");
                    sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        if !is_own(&stream) {
            warn!("refused a caller of another account");
            continue;
        }
        let (program, leave) = (program.clone(), leave.clone());
        tokio::spawn(async move {
            let _busy = program.busy();
            match caller(stream, &program).await {
                Ok(Some(stream)) => {
                    let _ = leave.send(stream).await;
                }
                Ok(None) => {}
                Err(error) => info!("a caller has gone: {error}"),
            }
        });
    }
}

/// One command. It gives the socket back when this program shall end.
async fn caller(mut stream: UnixStream, program: &Arc<Program>) -> Result<Option<UnixStream>> {
    let welcome = Welcome {
        build: BUILD.to_owned(),
    };
    send(&mut stream, &welcome).await?;
    let (name, want) = match receive(&mut stream).await? {
        None => return Ok(None),
        Some(Ask::Leave) => return Ok(Some(stream)),
        Some(Ask::Files { name, list }) => {
            let reply = match program.serve_files(&name, *list).await {
                Ok(taken) => Reply::Serving { taken },
                Err(why) => Reply::Down {
                    short: why.short().to_owned(),
                    text: why.message(&name),
                },
            };
            send(&mut stream, &reply).await?;
            return Ok(None);
        }
        Some(Ask::Server { name, want }) => (name, want),
    };
    let opened = program.open(&name, want).await;
    let (link, _need, build, channel) = match opened {
        Ok(opened) => opened,
        Err(why) => {
            let reply = Reply::Down {
                short: why.short().to_owned(),
                text: why.message(&name),
            };
            send(&mut stream, &reply).await?;
            return Ok(None);
        }
    };
    let warning = link.files.watcher.take_warning();
    send(&mut stream, &Reply::Up { build, warning }).await?;
    let Some(channel) = channel else {
        return Ok(None);
    };
    carry(stream, channel).await;
    Ok(None)
}

/// Carries the bytes between a command and its channel until one of them ends.
pub(crate) async fn carry(mut command: UnixStream, channel: Channel) {
    let (mut from_command, mut to_command) = command.split();
    let (mut from_server, mut to_server) = split(channel);
    tokio::select! {
        // The command never ends its side before it is done, so this means that
        // it is gone. The channel ends at once, and its work on the server too.
        _ = copy(&mut from_command, &mut to_server) => {}
        _ = copy(&mut from_server, &mut to_command) => {
            let _ = to_command.shutdown().await;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many need something, and since when it is this number.
#[derive(Debug)]
struct Needs(Mutex<(usize, Instant)>);

impl Needs {
    fn new() -> Self {
        Self(Mutex::new((0, Instant::now())))
    }

    fn add(self: &Arc<Self>) -> Need {
        lock(&self.0).0 += 1;
        Need(self.clone())
    }

    fn are_over(&self) -> bool {
        let (count, since) = *lock(&self.0);
        count == 0 && since.elapsed() >= UNNEEDED
    }
}

struct Need(Arc<Needs>);

impl Drop for Need {
    fn drop(&mut self) {
        let mut needs = lock(&self.0.0);
        *needs = (needs.0 - 1, Instant::now());
    }
}

struct Program {
    servers: Servers,
    /// The same for as long as this program runs (W3).
    session: [u8; 16],
    links: Mutex<HashMap<String, Arc<Link>>>,
    /// Links that say goodbye to their server.
    ending: Mutex<Vec<Arc<Link>>>,
    callers: Arc<Needs>,
    /// Folders that are watched, for all servers together (F16).
    watches: Arc<AtomicU64>,
}

impl Program {
    fn new(servers: Servers) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            servers,
            session: random()?,
            links: Mutex::default(),
            ending: Mutex::default(),
            callers: Arc::new(Needs::new()),
            watches: Arc::default(),
        }))
    }

    fn busy(&self) -> Need {
        self.callers.add()
    }

    /// Opens a channel for a command when it wants one. It gives the build of
    /// the server too, and what keeps the connection.
    #[allow(clippy::type_complexity)]
    async fn open(
        &self,
        name: &str,
        want: Want,
    ) -> Result<(Arc<Link>, Need, String, Option<Channel>), NoConnection> {
        let mut tries = 1;
        loop {
            // Again for each try, because the pairing can be another one now.
            let (link, need) = self.need(name)?;
            // The user can change this at any time, also while a window is open.
            match want {
                Want::Clipboard(_)
                    if !self.servers.load(name).is_ok_and(|known| known.clipboard) =>
                {
                    return Err(NoConnection::ClipboardOff);
                }
                Want::Microphone(_)
                    if !self.servers.load(name).is_ok_and(|known| known.microphone) =>
                {
                    return Err(NoConnection::MicrophoneOff);
                }
                _ => {}
            }
            let up = match link.up().await {
                Ok(up) => up,
                Err(_) if link.is_over() && tries < OPENS => {
                    tries += 1;
                    continue;
                }
                Err(why) => return Err(why),
            };
            let build = up.build.clone();
            let (kind, data) = match &want {
                Want::State => return Ok((link, need, build, None)),
                Want::Command => (Kind::Command, ""),
                Want::Console(machine) => (Kind::Vnc, machine.as_str()),
                Want::Picture(machine) => (Kind::Picture, machine.as_str()),
                Want::Input(machine) => (Kind::Input, machine.as_str()),
                Want::Clipboard(machine) => (Kind::Clipboard, machine.as_str()),
                Want::Sound(machine) => (Kind::Sound, machine.as_str()),
                Want::Microphone(machine) => (Kind::Microphone, machine.as_str()),
            };
            match up.connection.open(kind, data.as_bytes()).await {
                Ok(channel) => return Ok((link, need, build, Some(channel))),
                // The connection was dead already, and only now it shows.
                Err(OpenError::Ended(end) | OpenError::Channel(ChannelError::Ended(end))) => {
                    let why = lost_by(&end);
                    if why.is_final() || tries == OPENS {
                        return Err(why);
                    }
                    tries += 1;
                    link.left(&up).await;
                }
                Err(error @ OpenError::Refused { .. }) => {
                    return Err(NoConnection::Refused(error.to_string()));
                }
                Err(error) => return Err(NoConnection::Failed(error.to_string())),
            }
        }
    }

    /// Serves the files of a lab to this server.
    async fn serve_files(&self, name: &str, list: List) -> Result<Vec<String>, NoConnection> {
        let (link, _need) = self.need(name)?;
        let served = link.served.clone();
        let taken = link.ports.taken(&list.lab, &list.ports);
        // It writes to the disk.
        let done = tokio::task::spawn_blocking(move || served.allow(list)).await;
        done.map_err(anyhow::Error::from)
            .flatten()
            .map_err(|error| NoConnection::Failed(format!("{error:#}")))?;
        Ok(taken)
    }

    /// Goes on with the labs that the last program served, on each server.
    fn serve_last(&self) {
        let names = self.servers.names().unwrap_or_else(|error| {
            warn!("cannot look for labs that use files: {error:#}");
            Vec::new()
        });
        for name in names {
            // One that is broken says so to the command that needs it.
            if Served::open(&self.servers, &name).is_ok_and(|served| !served.is_empty()) {
                let _ = self.need(&name);
            }
        }
    }

    /// The link to this server, and what keeps it. A link of an older pairing
    /// with this name ends: it could lead to another account.
    fn need(&self, name: &str) -> Result<(Arc<Link>, Need), NoConnection> {
        // The entry is read under the lock, so an old one never replaces a new one.
        let mut links = lock(&self.links);
        let known = self.servers.load(name);
        if let Some(link) = links.get(name) {
            if link.fits(&known) {
                return Ok((link.clone(), link.needs.add()));
            }
            links.remove(name).into_iter().for_each(|old| self.end(old));
        }
        let failed = |error| NoConnection::Failed(format!("{error:#}"));
        let known = known.map_err(failed)?;
        // A list that cannot be read stops this, and is never taken as empty (K3).
        let served = Served::open(&self.servers, name).map_err(failed)?;
        let link = Arc::new(Link::new(name, known, served, self.watches.clone()));
        let need = link.needs.add();
        // The server can be away for long, and the labs of the last program still
        // run there. So they need the link before the first connection.
        let lab = (!link.served.is_empty()).then(|| link.needs.add());
        tokio::spawn(link.clone().run(self.session, lab));
        links.insert(name.to_owned(), link.clone());
        Ok((link, need))
    }

    /// Ends the connections that nothing needs, and those whose pairing is not
    /// here any more. `true` when nothing is left.
    fn tidy(&self) -> bool {
        let mut links = lock(&self.links);
        // `need` counts under the same lock, so none of them is taken now.
        links.retain(|name, link| {
            let over = link.needs.are_over() || !link.fits(&self.servers.load(name));
            if over {
                self.end(link.clone());
            }
            !over
        });
        lock(&self.ending).retain(|link| !link.over.is_closed());
        links.is_empty() && self.callers.are_over()
    }

    fn end(&self, link: Arc<Link>) {
        link.over.send_replace(true);
        lock(&self.ending).push(link);
    }

    /// Ends all connections in order.
    async fn close(&self) {
        let links = std::mem::take(&mut *lock(&self.links));
        links.into_values().for_each(|link| self.end(link));
        let ending = std::mem::take(&mut *lock(&self.ending));
        for link in ending {
            // The task of the link has the last receiver.
            let _ = timeout(2 * vmlab_link::limits::BYE_WAIT, link.over.closed()).await;
        }
    }
}

async fn keep_house(program: &Program) {
    while !program.tidy() {
        sleep(HOUSEKEEPING).await;
    }
}

/// A connection that is up.
struct Up {
    connection: Connection,
    /// Of the vmlab on the server.
    build: String,
}

#[derive(Clone)]
enum State {
    /// The first try has not ended.
    New,
    Up(Arc<Up>),
    Down(NoConnection),
}

/// What a server is like now, and the tries to reach it.
#[derive(Clone)]
struct Now {
    state: State,
    /// Tries that were started, and tries that have ended.
    started: u64,
    ended: u64,
}

/// One server: it holds the connection, and connects again after a loss.
struct Link {
    name: String,
    /// The pairing that this link was made from.
    known: Known,
    /// The labs that use files of this machine there.
    served: Arc<Served>,
    /// It has the open files of the server, also after a cut (D5).
    files: Arc<FileServer>,
    /// The ports that are open for the labs there. They stay over a cut.
    ports: Ports,
    needs: Arc<Needs>,
    now: watch::Sender<Now>,
    /// Commands that wait for a try: the number of the one that has to end.
    wanted: watch::Sender<u64>,
    over: watch::Sender<bool>,
}

impl Link {
    fn new(name: &str, known: Known, served: Served, watches: Arc<AtomicU64>) -> Self {
        let served = Arc::new(served);
        Self {
            name: name.to_owned(),
            files: Arc::new(FileServer::sharing(served.clone(), known.wait, watches)),
            known,
            served,
            ports: Ports::new(),
            needs: Arc::new(Needs::new()),
            now: watch::Sender::new(Now {
                state: State::New,
                started: 0,
                ended: 0,
            }),
            // The command that made this link waits for the first try.
            wanted: watch::Sender::new(1),
            over: watch::Sender::new(false),
        }
    }

    /// Whether the entry on disk is still the one of this link.
    fn fits(&self, present: &Result<Known>) -> bool {
        matches!(present, Ok(known) if known.pairing == self.known.pairing)
    }

    fn is_over(&self) -> bool {
        *self.over.borrow()
    }

    /// Waits for the end of this link.
    async fn given_up(&self) {
        let _ = self.over.subscribe().wait_for(|over| *over).await;
    }

    /// The connection. When there is none, this waits for the end of a try that
    /// starts after now, because one that runs already can be too old to see
    /// that the server is back.
    async fn up(&self) -> Result<Arc<Up>, NoConnection> {
        let mut now = self.now.subscribe();
        let wanted = match &*now.borrow_and_update() {
            Now {
                state: State::New, ..
            } => 1,
            now => now.started + 1,
        };
        let is_up = |now: &Now| matches!(now.state, State::Up(_));
        let is_down = !is_up(&now.borrow());
        if is_down {
            self.wanted
                .send_modify(|number| *number = wanted.max(*number));
        }
        let state = async {
            let now = now.wait_for(|now| is_up(now) || now.ended >= wanted).await;
            now.map(|now| now.state.clone())
        };
        let state = tokio::select! {
            biased;
            () = self.given_up() => None,
            state = state => state.ok(),
        };
        match state {
            Some(State::Up(up)) => Ok(up),
            Some(State::Down(why)) => Err(why),
            Some(State::New) | None => Err(NoConnection::Failed("it was given up".into())),
        }
    }

    /// Waits until this connection is not the present one any more.
    async fn left(&self, up: &Arc<Up>) {
        let is_other =
            |now: &Now| !matches!(&now.state, State::Up(present) if Arc::ptr_eq(present, up));
        let mut now = self.now.subscribe();
        tokio::select! {
            _ = now.wait_for(is_other) => {}
            () = self.given_up() => {}
        }
    }

    /// Runs until the link is given up. While a lab there uses files of this
    /// machine, `lab` keeps the link, also when the connection is lost.
    async fn run(self: Arc<Self>, session: [u8; 16], mut lab: Option<Need>) {
        let mut over = self.over.subscribe();
        let work = async {
            let mut lost = Instant::now();
            // Pauses since the last connection that were not quick.
            let mut pauses = 0;
            loop {
                let is_wanted = {
                    let mut wanted = false;
                    self.now.send_modify(|now| {
                        now.started += 1;
                        wanted = *self.wanted.borrow() >= now.started;
                    });
                    wanted
                };
                let limit = match lost.elapsed() < NEW_LOSS && !is_wanted {
                    true => QUICK_TRY,
                    false => FULL_TRY,
                };
                let why = match self.attempt(session, limit).await {
                    Ok(up) => {
                        info!(server = self.name, build = up.build, "connected");
                        self.set(State::Up(up.clone()));
                        let end = tokio::select! {
                            end = up.connection.ended() => end,
                            never = self.serve(&up.connection, &mut lab) => match never {},
                            never = self.tell(&up.connection) => match never {},
                            never = self.open_ports(&up.connection) => match never {},
                        };
                        info!(server = self.name, "disconnected: {end}");
                        (lost, pauses) = (Instant::now(), 0);
                        lost_by(&end)
                    }
                    Err(why) => why,
                };
                let is_final = why.is_final();
                if is_final || self.served.is_empty() {
                    lab = None;
                    self.ports.clear();
                }
                if !matches!(&*self.now.borrow(), Now { state: State::Down(old), .. }
                    if old.short() == why.short())
                {
                    info!(
                        server = self.name,
                        "no connection: {}",
                        why.message(&self.name)
                    );
                }
                self.set(State::Down(why));
                let pause = pause(lost.elapsed(), &mut pauses);
                // A command starts a try at once (W2).
                let mut wanted = self.wanted.subscribe();
                let started = self.now.borrow().started;
                let command = wanted.wait_for(|wanted| *wanted > started);
                tokio::select! {
                    _ = command => {}
                    // Waiting does not help here, only the user can.
                    () = sleep_until(Instant::now() + pause), if !is_final => {}
                }
            }
        };
        tokio::select! {
            () = work => {}
            _ = over.wait_for(|over| *over) => {}
        }
        self.ports.clear();
        let state = self.now.borrow().state.clone();
        if let State::Up(up) = state {
            up.connection.close(ByeCode::Ended).await;
        }
    }

    /// Serves files on this connection as long as a lab needs them. `lab` keeps
    /// the link, until the server refuses the channel or no lab is left.
    async fn serve(
        &self,
        connection: &Connection,
        lab: &mut Option<Need>,
    ) -> std::convert::Infallible {
        loop {
            self.served.wait(true).await;
            lab.get_or_insert_with(|| self.needs.add());
            match connection.open(Kind::Files, b"").await {
                Ok(channel) => {
                    let ended = tokio::select! {
                        ended = server::serve(channel, self.files.clone()) => ended,
                        never = self.keep_lab(lab) => match never {},
                    };
                    if let Err(error) = ended {
                        info!(
                            server = self.name,
                            "the channel for files has ended: {error:#}"
                        );
                    }
                    sleep(FILES_AGAIN).await;
                }
                // Such as a server that cannot do it yet. Only another build
                // there helps, and that comes with another connection.
                Err(error @ OpenError::Refused { .. }) => {
                    info!(server = self.name, "the server takes no files: {error}");
                    *lab = None;
                    std::future::pending::<()>().await;
                }
                // The connection ends, and the next one goes on.
                Err(_) => sleep(FILES_AGAIN).await,
            }
        }
    }

    /// Tells the server about changes of the files, as long as a lab needs them.
    async fn tell(&self, connection: &Connection) -> std::convert::Infallible {
        loop {
            self.served.wait(true).await;
            match connection.open(Kind::Changes, b"").await {
                Ok(channel) => {
                    if let Err(error) =
                        client_files::watch::serve(channel, self.files.clone()).await
                    {
                        info!(
                            server = self.name,
                            "the channel for changes has ended: {error:#}"
                        );
                    }
                }
                Err(OpenError::Refused { .. }) => std::future::pending::<()>().await,
                Err(_) => {}
            }
            sleep(FILES_AGAIN).await;
        }
    }

    /// Opens the ports of the labs, as long as there are labs.
    async fn open_ports(self: &Arc<Self>, connection: &Connection) -> std::convert::Infallible {
        let way = Arc::new(ToServer(Arc::downgrade(self)));
        loop {
            self.served.wait(true).await;
            match connection.open(Kind::Ports, b"").await {
                Ok(channel) => {
                    let ended = self.ports.follow(channel, &way, self.served.ports()).await;
                    if let Err(error) = ended {
                        info!(
                            server = self.name,
                            "the channel for ports has ended: {error:#}"
                        );
                    }
                }
                Err(error @ OpenError::Refused { .. }) => {
                    info!(server = self.name, "the server opens no ports: {error}");
                    std::future::pending::<()>().await;
                }
                Err(_) => {}
            }
            sleep(FILES_AGAIN).await;
        }
    }

    /// Lets go of the connection while no lab uses files. The channel stays, for
    /// the next lab.
    async fn keep_lab(&self, lab: &mut Option<Need>) -> std::convert::Infallible {
        loop {
            self.served.wait(false).await;
            *lab = None;
            self.served.wait(true).await;
            *lab = Some(self.needs.add());
        }
    }

    async fn attempt(&self, session: [u8; 16], limit: Duration) -> Result<Arc<Up>, NoConnection> {
        match timeout(limit, self.known.connect(session)).await {
            Ok(result) => result.map(|(connection, server)| {
                Arc::new(Up {
                    connection,
                    build: server.build,
                })
            }),
            Err(_) => Err(NoConnection::Unreachable(
                "it did not answer in time".into(),
            )),
        }
    }

    /// The present try has ended like this. A connection that ends was one try.
    fn set(&self, state: State) {
        self.now.send_modify(|now| {
            now.state = state;
            now.ended = now.started;
        });
    }
}

/// The way of a connection to a forward. The ports belong to the link, so they do
/// not keep it.
struct ToServer(Weak<Link>);

impl Way for ToServer {
    async fn open(&self, address: String) -> Option<Channel> {
        let link = self.0.upgrade()?;
        for _ in 0..OPENS {
            // While the server is away, this waits for the end of one try.
            let up = link.up().await.ok()?;
            match up.connection.open(Kind::Forward, address.as_bytes()).await {
                Ok(channel) => return Some(channel),
                Err(OpenError::Ended(_) | OpenError::Channel(ChannelError::Ended(_))) => {
                    link.left(&up).await;
                }
                Err(error) => {
                    info!(server = link.name, "no connection to a forward: {error}");
                    return None;
                }
            }
        }
        None
    }
}

/// What the end of a connection means for the next try.
fn lost_by(end: &End) -> NoConnection {
    match end {
        End::Bye(ByeCode::KeyUsedTwice) => NoConnection::KeyUsedTwice,
        end => NoConnection::Failed(end.to_string()),
    }
}

/// The pause before the next try (W2). `count` is how many slow ones there were.
fn pause(lost_for: Duration, count: &mut usize) -> Duration {
    if lost_for < NEW_LOSS {
        return QUICK_PAUSE;
    }
    let seconds = PAUSES[(*count).min(PAUSES.len() - 1)];
    *count += 1;
    // The clients of a server that comes back do not all come at once.
    Duration::from_secs(seconds).mul_f64(1.0 + rand::random::<f64>() / 4.0)
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::mpsc;
    use tokio::task::{JoinHandle, JoinSet};

    use super::*;
    use crate::client_files::accepted::Accepted;
    use crate::client_files::fuzzing::World;
    use crate::client_files::message::{Answer, Request as FileRequest, Target};
    use crate::client_ports::{Port, Transport, Wanted};
    use crate::labd::client_ports::ClientPorts;
    use crate::status::ClientPortState;
    use tokio::io::AsyncReadExt as _;
    use vmlab_link::accounts::ClientNumber;

    use crate::linkd::tests::{ALICE, BOB, Server, server};
    use crate::remote_command::{self, Exit, Lost, Request};

    /// A network that can be cut.
    struct Wire {
        address: SocketAddr,
        to: SocketAddr,
        task: JoinHandle<()>,
        // A bound SO_REUSEADDR socket alone can share its port with another Wire.
        listener: Arc<TcpListener>,
    }

    impl Wire {
        async fn new(to: SocketAddr) -> Self {
            let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
            Self {
                address: listener.local_addr().unwrap(),
                to,
                task: tokio::spawn(carry(listener.clone(), Some(to))),
                listener,
            }
        }

        /// End all connections and drop new ones until [`Self::mend`].
        async fn cut(&mut self) {
            self.route(None).await;
            // The listener stays open. Wait until the cut drops a connection.
            timeout(Duration::from_secs(10), async {
                let probe = TcpStream::connect(self.address).await.unwrap();
                assert_eq!(probe.peek(&mut [0]).await.unwrap(), 0);
            })
            .await
            .expect("the cut did not drop the connection");
        }

        async fn mend(&mut self) {
            self.route(Some(self.to)).await;
        }

        async fn route(&mut self, to: Option<SocketAddr>) {
            self.task.abort();
            let _ = (&mut self.task).await;
            self.task = tokio::spawn(carry(self.listener.clone(), to));
        }
    }

    async fn carry(port: Arc<TcpListener>, to: Option<SocketAddr>) {
        let mut connections = JoinSet::new();
        loop {
            let (mut near, _) = port.accept().await.unwrap();
            let Some(to) = to else { continue };
            connections.spawn(async move {
                let mut far = TcpStream::connect(to).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
            });
        }
    }

    #[tokio::test]
    async fn a_cut_wire_keeps_its_port() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut wire = Wire::new(server.local_addr().unwrap()).await;
        wire.cut().await;
        assert_eq!(
            TcpListener::bind(wire.address).await.unwrap_err().kind(),
            std::io::ErrorKind::AddrInUse
        );
        wire.mend().await;
    }

    /// A client of alice, whose client program runs.
    struct Here {
        folder: tempfile::TempDir,
        program: Arc<Program>,
        wire: Wire,
        task: JoinHandle<Result<()>>,
    }

    /// Pairs the name `lab` with this account.
    fn pair_with(server: &Server, account: &str, folder: &Path, address: SocketAddr) {
        let entry = folder.join("config/servers/lab");
        std::fs::create_dir(&entry).unwrap();
        std::fs::copy(server.key_file(account), entry.join("key")).unwrap();
        std::fs::write(entry.join("server.json"), server.entry(account, address)).unwrap();
    }

    async fn here(server: &Server) -> Here {
        let folder = tempfile::tempdir().unwrap();
        let wire = Wire::new(server.address()).await;
        let servers = Servers::at(folder.path().join("config/servers")).unwrap();
        pair_with(server, "alice", folder.path(), wire.address);
        let program = Program::new(servers).unwrap();
        let path = folder.path().join("run/client.sock");
        let task = tokio::spawn({
            let (path, program) = (path.clone(), program.clone());
            async move { serve(&path, program).await }
        });
        while !path.exists() {
            sleep(Duration::from_millis(5)).await;
        }
        Here {
            folder,
            program,
            wire,
            task,
        }
    }

    impl Here {
        fn socket(&self) -> PathBuf {
            self.folder.path().join("run/client.sock")
        }

        async fn call(&self, want: Want) -> Result<(UnixStream, String)> {
            let start = async |_| bail!("it was started again");
            call_at(&self.socket(), "lab", want, start).await
        }

        /// `vmlab status` with this option.
        async fn status(&self, option: &str) -> Result<(Exit, String, String)> {
            self.command(&request(&["status", option]), nothing()).await
        }

        async fn command(
            &self,
            request: &Request,
            here: remote_command::Here,
        ) -> Result<(Exit, String, String)> {
            let (mut stream, _) = self.call(Want::Command).await?;
            let (mut output, mut errors) = (Vec::new(), Vec::new());
            let end = remote_command::run(&mut stream, request, here, &mut output, &mut errors);
            let exit = timeout(Duration::from_secs(60), end).await??;
            let text = |bytes| String::from_utf8(bytes).unwrap();
            Ok((exit, text(output), text(errors)))
        }

        async fn down(&self) -> String {
            let error = self.call(Want::State).await.map(|_| ()).unwrap_err();
            assert!(error.is::<Down>(), "{error:#}");
            error.to_string()
        }

        fn link(&self) -> Arc<Link> {
            lock(&self.program.links)["lab"].clone()
        }
    }

    fn request(words: &[&str]) -> Request {
        let words = words.iter().map(|word| (*word).to_owned()).collect();
        let lab = ("demo".to_owned(), PathBuf::from("/home/ann/lab"));
        Request::new(words, Some(lab), false, None).unwrap()
    }

    /// Nobody types anything.
    fn nothing() -> remote_command::Here {
        remote_command::Here {
            input: None,
            events: mpsc::channel(1).1,
        }
    }

    /// An input that has these pieces and then ends.
    fn typed(pieces: &[&[u8]]) -> mpsc::Receiver<io::Result<Vec<u8>>> {
        let (send, input) = mpsc::channel(pieces.len() + 1);
        for piece in pieces.iter().copied().chain([&b""[..]]) {
            send.try_send(Ok(piece.to_vec())).unwrap();
        }
        input
    }

    async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
        let wait = async {
            while !ready() {
                sleep(Duration::from_millis(20)).await;
            }
        };
        let came = timeout(Duration::from_secs(20), wait).await;
        assert!(came.is_ok(), "{what} did not come");
    }

    /// A program that stands for the `vmlab` of the server.
    fn script(folder: &Path, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let path = folder.join("vmlab");
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn all_over(needs: &Needs) {
        lock(&needs.0).1 = Instant::now() - UNNEEDED;
    }

    #[tokio::test]
    async fn commands_at_the_same_time_share_one_connection() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        // Each one waits for the other, so they really run together.
        let text = "read -r line; echo \"$1 $line\"; echo no >&2
            case $line in *--json*) touch \"$0--json\";; *) touch \"$0-v\";; esac
            while ! [ -e \"$0-v\" ] || ! [ -e \"$0--json\" ]; do sleep 0.01; done; exit 3";
        let program = script(folder.path(), text);
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let both = async { tokio::join!(here.status("-v"), here.status("--json")) };
        let (one, other) = timeout(Duration::from_secs(20), both).await.unwrap();
        for (result, option) in [(one, "-v"), (other, "--json")] {
            let (exit, output, errors) = result.unwrap();
            assert_eq!(exit, Exit::Code(3));
            let words = format!("{{\"words\":[\"status\",\"{option}\"],\"lab\":\"demo\"");
            assert!(
                output.starts_with(&format!("__command {words},")),
                "{output}"
            );
            assert!(output.ends_with(",\"terminal\":null}\n"), "{output}");
            let number = format!("{:02x}", ALICE as u8).repeat(16);
            let mount = format!("clients/{number}");
            assert!(
                output.contains(&format!("{mount}/root/home/ann/lab\"")),
                "{output}"
            );
            assert!(output.contains(&format!("{mount}\",")), "{output}");
            assert_eq!(errors, "no\n");
        }
        assert_eq!(here.link().now.borrow().started, 1);
    }

    #[tokio::test]
    async fn a_lost_connection_comes_back_by_itself() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let runs = folder.path().join("runs");
        let text = format!("touch {}; sleep 60", runs.display());
        server
            .link_daemon_with(ALICE, &script(folder.path(), &text))
            .await;
        let mut here = here(&server).await;
        let (_, build) = here.call(Want::State).await.unwrap();
        assert_eq!(build, BUILD);
        let running = here.status("-v");
        let cut = async {
            wait_for("the command", || runs.exists()).await;
            // The word of it reaches the client.
            sleep(Duration::from_millis(300)).await;
            here.wire.task.abort();
        };
        let (result, ()) = tokio::join!(running, cut);
        let lost = result.unwrap_err();
        assert!(lost.downcast::<Lost>().unwrap().started);
        here.wire.cut().await;
        let down = here.down().await;
        // The cut drops the connection during the handshake.
        assert!(
            down.contains("connection to the server \"lab\" failed"),
            "{down}"
        );

        // No command asks for it now.
        here.wire.mend().await;
        let mut now = here.link().now.subscribe();
        let up = now.wait_for(|now| matches!(now.state, State::Up(_)));
        timeout(Duration::from_secs(20), up).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_console_that_the_server_does_not_have_keeps_the_connection() {
        let server = server();
        server.link_daemon(ALICE).await;
        let here = here(&server).await;
        let refused = here.call(Want::Console("web/a".into())).await;
        let refused = refused.map(|_| ()).unwrap_err().to_string();
        assert!(refused.contains("web/a has no console now"), "{refused}");
        here.call(Want::State).await.unwrap();
        assert_eq!(here.link().now.borrow().started, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_native_viewer_shows_a_machine_of_the_server_again_after_a_cut() {
        use crate::hvdisplay::fake;
        use crate::remote_console::tests::{Helper, with};
        use vmlab_hv_display::{Message, Rect};

        let display = fake::spawn(300, 200);
        let server = server();
        server.link_daemon_with_display(ALICE, &display.path).await;
        let mut here = here(&server).await;
        for name in ["web/b", "../web/a", "web"] {
            let refused = here.call(Want::Picture(name.into())).await;
            let refused = refused.map(|_| ()).unwrap_err();
            let is_refused = refused.downcast_ref().is_some_and(Down::is_refused);
            assert!(is_refused, "{refused:#}");
        }

        let socket = here.socket();
        let helper = Helper::new(async move |want| {
            let start = async |_| bail!("it was started again");
            Ok(call_at(&socket, "lab", want, start).await?.0)
        });
        let first = fake::pattern(300, 200);
        let (viewer, _) = with(helper.viewer().await, move |viewer| viewer.until(&first)).await;
        let key = Message::Key {
            qcode: "a".into(),
            down: true,
        };
        viewer.client.send(&key).unwrap();
        let inputs = display.inputs.clone();
        wait_for("the key", || inputs.lock().unwrap().contains(&key)).await;

        // The window of the viewer sees the end, and connects again.
        here.wire.cut().await;
        drop(with(viewer, |viewer| while viewer.client.receive().is_ok() {}).await);
        let later = vec![7; 300 * 200 * 4];
        let whole = Rect {
            x: 0,
            y: 0,
            width: 300,
            height: 200,
        };
        display.show(300, 200, later.clone(), vec![whole]);
        here.wire.mend().await;
        with(helper.viewer().await, move |viewer| viewer.until(&later)).await;
        let up = Message::Key {
            qcode: "a".into(),
            down: false,
        };
        let inputs = display.inputs.clone();
        wait_for("the key to come up", || {
            inputs.lock().unwrap().contains(&up)
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sound_and_the_microphone_go_through_the_connection() {
        use std::sync::atomic::Ordering;

        use crate::hvdisplay::fake;
        use crate::remote_console::tests::Helper;
        use vmlab_hv_display::{Capabilities, Capture, Client, Message, SoundEncoding};

        const SOUND: u32 = Capabilities::AUDIO | Capabilities::MICROPHONE;
        async fn receive(client: &Arc<Client>) -> io::Result<Message> {
            let client = client.clone();
            let received = tokio::task::spawn_blocking(move || client.receive());
            received.await.unwrap().map(|packet| packet.message)
        }

        let display = fake::spawn(30, 20);
        let (sound, guest) = (display.sound(), display.microphone());
        let server = server();
        server.link_daemon_with_display(ALICE, &display.path).await;
        let mut here = here(&server).await;
        let socket = here.socket();
        let helper = Helper::new(async move |want| {
            let start = async |_| bail!("it was started again");
            Ok(call_at(&socket, "lab", want, start).await?.0)
        });

        let speaker = helper.sound(SOUND).await.unwrap();
        assert_eq!(speaker.capabilities, Capabilities(SOUND));
        // This one is too old to be played, and the next one is not.
        sound.play_at(fake::now_ns() - 400_000_000, [1; 48].into_iter());
        sound.play([2; 48].into_iter());
        let Message::Sound { pcm, .. } = receive(&speaker).await.unwrap() else {
            panic!("no sound");
        };
        assert_eq!(pcm, [2, 0].repeat(96));
        // Nothing of this has asked for the microphone.
        assert!(!guest.is_taken.load(Ordering::SeqCst));

        let capture = Capture {
            stream: 3,
            rate: 48_000,
            channels: 1,
            encoding: SoundEncoding::S16Le,
        };
        *guest.wanted.lock().unwrap() = Some(capture);
        let microphone = helper.sound(Capabilities::MICROPHONE).await.unwrap();
        assert!(guest.is_taken.load(Ordering::SeqCst));
        assert_eq!(
            receive(&microphone).await.unwrap(),
            Message::Capture(Some(capture))
        );
        let said = Message::Sound {
            time_ns: 5,
            stream: 3,
            rate: 48_000,
            channels: 1,
            encoding: SoundEncoding::S16Le,
            pcm: vec![7; 96],
        };
        microphone.send(&said).unwrap();
        wait_for("the voice", || {
            guest.heard.lock().unwrap().contains(&said)
        })
        .await;
        // The guest has one microphone.
        assert!(helper.sound(Capabilities::MICROPHONE).await.is_err());
        // Turned off in the window.
        drop(microphone);
        wait_for("the end of the microphone", || {
            !guest.is_taken.load(Ordering::SeqCst)
        })
        .await;

        // After a cut the viewer connects again.
        here.wire.cut().await;
        while receive(&speaker).await.is_ok() {}
        here.wire.mend().await;
        let speaker = helper.sound(SOUND).await.unwrap();
        sound.play([3; 48].into_iter());
        let again = receive(&speaker).await.unwrap();
        assert!(matches!(again, Message::Sound { .. }), "{again:?}");

        let file = here.folder.path().join("config/servers/lab/server.json");
        let mut entry: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        entry["microphone"] = false.into();
        std::fs::write(&file, entry.to_string()).unwrap();
        let refused = here.call(Want::Microphone("web/a".into())).await;
        let refused = refused.map(|_| ()).unwrap_err().to_string();
        assert!(refused.contains("`\"microphone\": false`"), "{refused}");
        assert!(helper.sound(Capabilities::MICROPHONE).await.is_err());
        assert!(!guest.is_taken.load(Ordering::SeqCst));
    }

    /// The lab daemon of a machine with a clipboard.
    struct Clipboard(std::sync::Mutex<String>);

    #[async_trait::async_trait]
    impl crate::proto::server::Handler<crate::proto::LabRequest> for Clipboard {
        async fn handle(
            &self,
            request: crate::proto::LabRequest,
            _: &crate::proto::server::Streamer,
        ) -> Result<serde_json::Value, crate::proto::CommandError> {
            use crate::proto::{CommandError, LabRequest};
            let mut own = self.0.lock().unwrap();
            match request {
                LabRequest::MachineClipboardGet { machine } if machine == "a" => {
                    Ok(own.clone().into())
                }
                LabRequest::MachineClipboardSet { machine, text } if machine == "a" => {
                    if text == "refuse" {
                        return Err(CommandError::failed("nobody is logged in"));
                    }
                    *own = text;
                    Ok(true.into())
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn the_clipboard_goes_both_ways_until_the_user_turns_it_off() {
        use crate::proto::LabRequest;
        use crate::proto::client::LabClient;
        use crate::remote_console::clipboard::Shared;

        let display = crate::hvdisplay::fake::spawn(30, 20);
        let server = server();
        let lab = server.link_daemon_with_display(ALICE, &display.path).await;
        let here = here(&server).await;
        let clipboard = Arc::new(Clipboard(std::sync::Mutex::new("of the guest".into())));
        let _lab = crate::proto::server::Server::bind(&lab, clipboard.clone())
            .await
            .unwrap();

        // What the helper has for the viewer.
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("lab.sock");
        let program = here.socket();
        let open = move |want| -> std::pin::Pin<Box<dyn Future<Output = _> + Send>> {
            let program = program.clone();
            Box::pin(async move {
                let start = async |_| bail!("it was started again");
                Ok(call_at(&program, "lab", want, start).await?.0)
            })
        };
        let shared = Arc::new(Shared::new("web", "a", Box::new(open)));
        let _shared = crate::proto::server::Server::bind(&socket, shared)
            .await
            .unwrap();
        let viewer = LabClient::connect(&socket).await.unwrap();
        let get = |machine: &str| LabRequest::MachineClipboardGet {
            machine: machine.into(),
        };
        let set = |text: &str| LabRequest::MachineClipboardSet {
            machine: "a".into(),
            text: text.into(),
        };

        assert_eq!(viewer.send(get("a")).await.unwrap(), "of the guest");
        // More than one message, with a cut in the middle of a character.
        let long = format!("x{}", "ä€".repeat(500_000));
        for text in [long.as_str(), ""] {
            assert_eq!(viewer.send(set(text)).await.unwrap(), true);
            assert_eq!(*clipboard.0.lock().unwrap(), text);
            assert_eq!(viewer.send(get("a")).await.unwrap(), text);
        }
        let error = viewer.send(set("refuse")).await.unwrap_err().to_string();
        assert!(error.contains("nobody is logged in"), "{error}");
        // The viewer reaches nothing else of the lab.
        for other in [get("b"), LabRequest::Status {}] {
            let error = viewer.send(other).await.unwrap_err().to_string();
            assert!(error.contains("not for the viewer of a"), "{error}");
        }

        let file = here.folder.path().join("config/servers/lab/server.json");
        let mut entry: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        entry["clipboard"] = false.into();
        std::fs::write(&file, entry.to_string()).unwrap();
        for request in [get("a"), set("secret")] {
            let error = viewer.send(request).await.unwrap_err().to_string();
            assert!(error.contains("`\"clipboard\": false`"), "{error}");
        }
        assert_eq!(*clipboard.0.lock().unwrap(), "");
    }

    #[tokio::test]
    async fn each_reason_has_its_message() {
        let server = server();
        let here = here(&server).await;
        let down = here.down().await;
        assert!(
            down.contains("systemctl --user start vmlab-link.service"),
            "{down}"
        );
        // The link daemon comes, and the next command sees it at once.
        server.link_daemon(ALICE).await;
        here.call(Want::State).await.unwrap();

        // Removed: the connection is cut, and nothing tries again.
        let removed = server.call(ALICE).await.remove("alice's laptop").await;
        assert!(removed.unwrap().connected);
        // The client learns of the cut a moment after the server has made it.
        let link = here.link();
        let mut now = link.now.subscribe();
        let cut = now.wait_for(|now| !matches!(now.state, State::Up(_)));
        timeout(Duration::from_secs(10), cut)
            .await
            .unwrap()
            .unwrap();
        let down = here.down().await;
        assert!(down.contains("does not know this machine"), "{down}");
        let tries = here.link().now.borrow().started;
        sleep(3 * QUICK_PAUSE).await;
        assert_eq!(here.link().now.borrow().started, tries);

        let error = here.program.need("other").map(|_| ());
        let error = error.err().unwrap().message("other");
        assert!(
            error.contains("not paired with a server \"other\""),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_command_that_goes_away_ends_its_work_on_the_server() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let program = script(folder.path(), "echo $$; while :; do sleep 0.05; done");
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let (mut stream, _) = here.call(Want::Command).await.unwrap();
        let request = serde_json::to_vec(&request(&["status"])).unwrap();
        send_message(&mut stream, &request).await.unwrap();
        // First that it has started. Then a kind, the number of the process and
        // the end of the line.
        read_message(&mut stream).await.unwrap().unwrap();
        let message = read_message(&mut stream).await.unwrap().unwrap();
        let pid: u32 = String::from_utf8_lossy(&message[1..])
            .trim()
            .parse()
            .unwrap();
        assert!(crate::supervisor::process_running(pid));
        drop(stream);
        let ended = async {
            while crate::supervisor::process_running(pid) {
                sleep(Duration::from_millis(20)).await;
            }
        };
        // Where `SIGHUP` is ignored for this test, `SIGKILL` comes after 10 s.
        timeout(Duration::from_secs(20), ended).await.unwrap();
    }

    #[tokio::test]
    async fn input_from_a_pipe_reaches_the_command_and_all_comes_back() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let program = script(folder.path(), "read -r line; cat; echo done >&2; exit 7");
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        // Far more than what may be on its way.
        let piece = "0123456789abcde\n".repeat(4096);
        let request = Request {
            input: true,
            ..request(&["status"])
        };
        let there = remote_command::Here {
            input: Some(typed(&[piece.as_bytes(); 16])),
            ..nothing()
        };
        let (exit, output, errors) = here.command(&request, there).await.unwrap();
        assert_eq!(exit, Exit::Code(7));
        assert!(output == piece.repeat(16), "{} bytes", output.len());
        assert_eq!(errors, "done\n");
        // Without input the command finds an end and does not wait.
        let (exit, output, _) = here.status("-v").await.unwrap();
        assert_eq!((exit, &*output), (Exit::Code(7), ""));
    }

    #[tokio::test]
    async fn a_text_typed_in_a_terminal_comes_as_a_pipe_with_an_end() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let program = script(
            folder.path(),
            "read -r line; [ -t 0 ] && echo tty; cat; echo; exit 4",
        );
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let words = ["template", "login", "r", "-u", "u", "--password-stdin"];
        let request = Request {
            input: true,
            terminal: Some(remote_command::Terminal {
                errors: true,
                ..Default::default()
            }),
            ..request(&words)
        };
        let there = remote_command::Here {
            // No end of a line, and more than a line of a terminal can have.
            input: Some(typed(&[&[b'x'; 6000][..]])),
            ..nothing()
        };
        let (exit, output, _) = here.command(&request, there).await.unwrap();
        assert_eq!(exit, Exit::Code(4));
        assert_eq!(output, "x".repeat(6000) + "\n");
    }

    #[tokio::test]
    async fn after_a_cut_a_part_of_the_input_is_not_taken_for_all_of_it() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        // `HUP` does nothing here, so an end of the input would show.
        let text = "trap '' HUP; read -r line; echo $$ > \"$0-pid\"; head -c 4 > \"$0-part\"
            cat > /dev/null; touch \"$0-all\"";
        let program = script(folder.path(), text);
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let request = Request {
            input: true,
            ..request(&["clipboard", "set", "a"])
        };
        let (send, input) = mpsc::channel(1);
        send.send(Ok(b"half".to_vec())).await.unwrap();
        let there = remote_command::Here {
            input: Some(input),
            ..nothing()
        };
        let file = |name: &str| folder.path().join(format!("vmlab-{name}"));
        let cut = async {
            let part = || std::fs::read(file("part")).is_ok_and(|part| part == b"half");
            wait_for("the first part", part).await;
            here.wire.task.abort();
        };
        let (result, ()) = tokio::join!(here.command(&request, there), cut);
        assert!(result.unwrap_err().is::<Lost>());
        let pid = std::fs::read_to_string(file("pid")).unwrap();
        let pid: u32 = pid.trim().parse().unwrap();
        wait_for("the end of the command", || {
            !crate::supervisor::process_running(pid)
        })
        .await;
        assert!(!file("all").exists());
    }

    #[tokio::test]
    async fn no_word_is_in_the_list_of_processes_or_goes_to_a_shell() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let text = "read -r line; tr '\\0' ' ' < /proc/$$/cmdline; echo; env; echo \"$line\" >&2";
        let program = script(folder.path(), text);
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let evil = "; touch $(pwd)/x `id` \n&& 'a\" | *";
        let words = [
            "exec",
            "a",
            "--user",
            "u",
            "--password",
            "hunter2",
            "--",
            "echo",
            evil,
        ];
        let (_, output, errors) = here.command(&request(&words), nothing()).await.unwrap();
        assert!(output.contains("vmlab __command"), "{output}");
        assert!(
            !output.contains("hunter2") && !output.contains("touch"),
            "{output}"
        );
        // They came as they were typed.
        let handed: serde_json::Value = serde_json::from_str(&errors).unwrap();
        assert_eq!(handed["words"], serde_json::json!(words));
    }

    #[tokio::test]
    async fn an_interrupt_reaches_the_command_also_when_it_takes_no_input() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        // A shell cannot trap a signal that it was started without, as the tests
        // are when they run in the background.
        let text = "[ \"$1\" = again ] || exec env --default-signal=INT \"$0\" again
            trap 'echo cancelled; exit 5' INT; echo ready > \"$0-ready\"
            while :; do sleep 0.05; done";
        let program = script(folder.path(), text);
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let request = Request {
            input: true,
            ..request(&["down"])
        };
        let (events, received) = mpsc::channel(1);
        let there = remote_command::Here {
            // It never gets through.
            input: Some(typed(&[&[b'x'; 60_000][..]; 8])),
            events: received,
        };
        let interrupt = async {
            let ready = folder.path().join("vmlab-ready");
            wait_for("the command", || ready.exists()).await;
            events.send(remote_command::Event::Interrupt).await.unwrap();
        };
        let (result, ()) = tokio::join!(here.command(&request, there), interrupt);
        let (exit, output, _) = result.unwrap();
        assert_eq!((exit, &*output), (Exit::Code(5), "cancelled\n"));
    }

    /// What the real program does with the terminal that it gets, in words of
    /// the shell.
    const TAKE_TERMINAL: &str = "read -r line
        path=$(printf %s \"$line\" | sed 's/.*\"path\":\"\\([^\"]*\\)\".*/\\1/')
        exec < \"$path\" > \"$path\"";

    #[tokio::test]
    async fn a_terminal_has_its_size_and_leaves_the_text_alone() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let text = format!(
            "{TAKE_TERMINAL}
            [ -t 1 ] && echo tty; stty size; echo apart >&2; read -r typed; echo \"$typed\"
            while [ \"$(stty size)\" = '43 132' ]; do sleep 0.02; done; stty size; read -r end || echo end"
        );
        let program = script(folder.path(), &text);
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let size = |columns, rows| remote_command::Size { columns, rows };
        let request = Request {
            input: true,
            terminal: Some(remote_command::Terminal {
                input: true,
                output: true,
                size: size(132, 43),
                ..Default::default()
            }),
            ..request(&["status"])
        };
        let (events, received) = mpsc::channel(1);
        events
            .send(remote_command::Event::Size(size(80, 24)))
            .await
            .unwrap();
        let there = remote_command::Here {
            input: Some(typed(&[b"hello\n"])),
            events: received,
        };
        let (exit, output, errors) = here.command(&request, there).await.unwrap();
        assert_eq!(exit, Exit::Code(0));
        // The new size can come before the first question for it. No echo of what
        // was typed, and no other ends of lines.
        let output = output.replacen("43 132", "24 80", 1);
        assert_eq!(output, "tty\n24 80\nhello\n24 80\nend\n");
        assert_eq!(errors, "apart\n");
    }

    #[tokio::test]
    async fn a_shell_and_a_large_transfer_do_not_hold_each_other_up() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let text = format!(
            "{TAKE_TERMINAL}
            case $line in *shell*) stty -echo; echo ready; exec cat;; *) exec yes;; esac"
        );
        let program = script(folder.path(), &text);
        server.link_daemon_with(ALICE, &program).await;
        let here = here(&server).await;
        let terminal = remote_command::Terminal {
            input: true,
            output: true,
            errors: true,
            ..Default::default()
        };
        let start = async |words: &[&str]| {
            let (mut stream, _) = here.call(Want::Command).await.unwrap();
            let request = Request {
                input: true,
                terminal: Some(terminal),
                ..request(words)
            };
            let request = serde_json::to_vec(&request).unwrap();
            send_message(&mut stream, &request).await.unwrap();
            // It has started.
            read_message(&mut stream).await.unwrap().unwrap();
            stream
        };
        // One that nobody reads, and one that is read all the time.
        let _stuck = start(&["logs", "stuck"]).await;
        let mut large = start(&["logs", "large"]).await;
        let mut shell = start(&["shell", "a"]).await;
        let mut bytes = 0;
        let transfer = async {
            loop {
                bytes += read_message(&mut large).await.unwrap().unwrap().len();
            }
        };
        let keys = async {
            let ready = read_message(&mut shell).await.unwrap().unwrap();
            assert_eq!(ready[1..6], *b"ready");
            let mut slowest = Duration::ZERO;
            for _ in 0..50 {
                let pressed = Instant::now();
                send_message(&mut shell, b"\x01x\n").await.unwrap();
                let mut echo = 0;
                while echo < 2 {
                    let answer = read_message(&mut shell).await.unwrap().unwrap();
                    // 1 is output. The other ones say that the input was taken.
                    echo += if answer[0] == 1 { answer.len() - 1 } else { 0 };
                }
                slowest = slowest.max(pressed.elapsed());
            }
            slowest
        };
        let slowest = tokio::select! {
            () = transfer => unreachable!("it never ends"),
            slowest = timeout(Duration::from_secs(60), keys) => slowest.unwrap(),
        };
        assert!(slowest < Duration::from_secs(5), "{slowest:?}");
        assert!(bytes > 1024 * 1024, "only {bytes} bytes came beside it");
    }

    #[tokio::test]
    async fn after_a_cut_a_change_goes_on_and_the_rest_ends() {
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        // Each one writes more than the way to the client holds.
        let text = "read -r line; case $line in *down*) n=down;; *) n=logs;; esac
            echo $$ > \"$0-$n\"; while ! [ -e \"$0-cut\" ]; do sleep 0.02; done
            head -c 1000000 /dev/zero; sleep 0.5; echo end; mv \"$0-$n\" \"$0-$n-done\"; sleep 0.2";
        let program = script(folder.path(), text);
        server.link_daemon_with(ALICE, &program).await;
        let mut here = here(&server).await;
        let (down, logs) = (request(&["down"]), request(&["logs"]));
        let file = |name: &str| folder.path().join(format!("vmlab-{name}"));
        let cut = async {
            wait_for("both", || file("down").exists() && file("logs").exists()).await;
            // The word of it reaches the client.
            sleep(Duration::from_millis(300)).await;
            here.wire.task.abort();
        };
        let (one, other, ()) = tokio::join!(
            here.command(&down, nothing()),
            here.command(&logs, nothing()),
            cut
        );
        for result in [one, other] {
            let lost = result.unwrap_err().downcast::<Lost>().unwrap();
            assert!(lost.started);
        }
        here.wire.cut().await;
        // The server has seen it too, and `logs` is gone.
        let pid = std::fs::read_to_string(file("logs")).unwrap();
        let pid: u32 = pid.trim().parse().unwrap();
        wait_for("the end of logs", || {
            !crate::supervisor::process_running(pid)
        })
        .await;
        std::fs::write(file("cut"), "").unwrap();
        wait_for("the end of down", || file("down-done").exists()).await;
        assert!(!file("logs-done").exists());
    }

    #[tokio::test]
    async fn a_name_that_was_paired_again_leads_to_the_new_account() {
        let server = server();
        let folders = [ALICE, BOB].map(|account| (account, tempfile::tempdir().unwrap()));
        for (account, folder) in &folders {
            let program = script(folder.path(), &format!("echo {account}"));
            server.link_daemon_with(*account, &program).await;
        }
        let here = here(&server).await;
        let (_, output, _) = here.status("-v").await.unwrap();
        assert_eq!(output, format!("{ALICE}\n"));
        let State::Up(old) = here.link().now.borrow().state.clone() else {
            panic!("it was connected");
        };
        here.program.servers.forget("lab").unwrap();
        pair_with(&server, "bob", here.folder.path(), here.wire.address);
        // At once, and with several commands at the same time.
        let both = async { tokio::join!(here.status("-v"), here.status("-v")) };
        let (one, other) = timeout(Duration::from_secs(20), both).await.unwrap();
        for result in [one, other] {
            assert_eq!(result.unwrap().1, format!("{BOB}\n"));
        }
        let end = timeout(Duration::from_secs(10), old.connection.ended()).await;
        assert_eq!(end.unwrap(), End::Here);
    }

    #[tokio::test]
    async fn a_forgotten_server_is_left_without_a_new_command() {
        let server = server();
        server.link_daemon(ALICE).await;
        let here = here(&server).await;
        // A command that still runs does not keep the connection.
        let _stream = here.call(Want::Command).await.unwrap();
        let link = here.link();
        let State::Up(up) = link.now.borrow().state.clone() else {
            panic!("it was connected");
        };
        here.program.servers.forget("lab").unwrap();
        let end = timeout(Duration::from_secs(10), up.connection.ended()).await;
        assert_eq!(end.unwrap(), End::Here);
        // Nobody waits for a link that was given up.
        let waits = async { tokio::join!(link.up(), link.left(&up)) };
        let (result, ()) = timeout(Duration::from_secs(5), waits).await.unwrap();
        assert!(result.is_err());
        assert!(here.down().await.contains("not paired"));
    }

    #[tokio::test]
    async fn it_ends_when_nothing_needs_it() {
        let server = server();
        server.link_daemon(ALICE).await;
        let here = here(&server).await;
        let (stream, _) = here.call(Want::Command).await.unwrap();
        let link = here.link();
        // A command that still runs needs it, however long.
        all_over(&here.program.callers);
        all_over(&link.needs);
        sleep(HOUSEKEEPING * 3 / 2).await;
        assert!(!here.task.is_finished());
        drop(stream);
        while lock(&link.needs.0).0 > 0 || lock(&here.program.callers.0).0 > 0 {
            sleep(Duration::from_millis(5)).await;
        }
        all_over(&here.program.callers);
        all_over(&link.needs);
        let socket = here.socket();
        let end = timeout(Duration::from_secs(10), here.task).await;
        end.unwrap().unwrap().unwrap();
        assert!(!socket.exists());
        let State::Up(up) = link.now.borrow().state.clone() else {
            panic!("it was connected");
        };
        assert_eq!(up.connection.ended().await, End::Here);
    }

    #[tokio::test]
    async fn another_build_takes_the_place() {
        let server = server();
        let here = here(&server).await;
        let mut stream = UnixStream::connect(here.socket()).await.unwrap();
        let welcome: Welcome = receive(&mut stream).await.unwrap().unwrap();
        assert_eq!(welcome.build, BUILD);
        // A second program of the same user does not get the socket.
        let second = serve(&here.socket(), here.program.clone()).await;
        assert!(format!("{:#}", second.unwrap_err()).contains("already running"));
        send(&mut stream, &Ask::Leave).await.unwrap();
        // The end of the socket comes after its place is free.
        assert!(receive::<Welcome>(&mut stream).await.unwrap().is_none());
        assert!(!here.socket().exists());
        SocketGuard::acquire(&here.socket()).await.unwrap();
        here.task.await.unwrap().unwrap();
    }

    impl Here {
        fn servers(&self) -> Servers {
            Servers::at(self.folder.path().join("config/servers")).unwrap()
        }

        /// As a command that starts a machine.
        async fn serve_files(&self, list: &List) -> Result<Vec<String>> {
            let start = async |_| bail!("it was started again");
            serve_files_at(&self.socket(), "lab", list.clone(), start).await
        }

        /// The user has said yes to each path.
        fn accept(&self, list: &List) {
            for (path, allowed) in list.outside() {
                Accepted::accept(&self.servers(), &list.lab, path, allowed.right).unwrap();
            }
        }
    }

    /// The answer of the client to the server.
    async fn ask(channel: &mut Channel, request: FileRequest) -> Answer {
        let answer = async {
            channel.send_message(&request.encode(1, 0)).await.unwrap();
            channel.read_message().await.unwrap().unwrap()
        };
        let answer = timeout(Duration::from_secs(20), answer).await.unwrap();
        Answer::decode(&answer).unwrap().2
    }

    async fn next(channels: &mut mpsc::UnboundedReceiver<Channel>) -> Channel {
        let next = timeout(Duration::from_secs(20), channels.recv()).await;
        let mut channel = next.expect("a channel for files comes").unwrap();
        let begin = FileRequest::Begin {
            session: random().unwrap(),
            given_up: Vec::new(),
        };
        let begun = ask(&mut channel, begin).await;
        assert!(
            matches!(
                begun,
                Answer::Begun {
                    is_known: false,
                    wait: 20,
                    ..
                }
            ),
            "{begun:?}"
        );
        channel
    }

    #[tokio::test]
    async fn f9_the_files_of_a_lab_are_there_until_it_is_down() {
        let server = server();
        let mut channels = server.file_daemon(ALICE).await;
        let mut here = here(&server).await;
        let world = World::new();
        // The command has asked. The client program does not rely on that.
        let error = here.serve_files(&world.list).await.unwrap_err();
        assert!(error.to_string().contains("not accepted"), "{error}");
        here.accept(&world.list);
        here.serve_files(&world.list).await.unwrap();
        let look = |path| FileRequest::Look(Target::Path(world.path(path)));
        let mut channel = next(&mut channels).await;
        let found = ask(&mut channel, look("iso/win.iso")).await;
        assert!(matches!(found, Answer::Attributes(_)), "{found:?}");
        let refused = ask(&mut channel, look("outside/secret")).await;
        assert!(matches!(refused, Answer::Error(_)), "{refused:?}");

        // No command runs, and the lab keeps the program and the connection.
        let link = here.link();
        wait_for("the end of the command", || {
            lock(&here.program.callers.0).0 == 0
        })
        .await;
        all_over(&here.program.callers);
        all_over(&link.needs);
        sleep(HOUSEKEEPING * 3 / 2).await;
        assert!(!here.task.is_finished());
        // After a cut the files come back without a command.
        here.wire.cut().await;
        here.wire.mend().await;
        let mut channel = next(&mut channels).await;
        let Answer::Allowed { lab, stamp, .. } = ask(&mut channel, FileRequest::Allowed).await
        else {
            panic!("it has a list");
        };
        let end = channel.read_message().await.unwrap().unwrap();
        assert!(matches!(Answer::decode(&end), Some((1, _, Answer::Done))));
        let release = FileRequest::Release { lab, stamp };
        assert_eq!(ask(&mut channel, release).await, Answer::Done);
        wait_for("the end of the need", || lock(&link.needs.0).0 == 0).await;
        // The next lab uses the same channel.
        here.serve_files(&world.list).await.unwrap();
        let found = ask(&mut channel, look("iso/win.iso")).await;
        assert!(matches!(found, Answer::Attributes(_)), "{found:?}");
        wait_for("the need", || lock(&link.needs.0).0 == 1).await;
    }

    #[tokio::test]
    async fn f9_a_new_client_program_serves_what_the_last_one_did() {
        let server = server();
        let mut channels = server.file_daemon(ALICE).await;
        let here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        here.serve_files(&world.list).await.unwrap();
        next(&mut channels).await;
        here.task.abort();
        here.program.close().await;

        let program = Program::new(here.servers()).unwrap();
        program.serve_last();
        let mut channel = next(&mut channels).await;
        let look = FileRequest::Look(Target::Path(world.path("iso/win.iso")));
        let found = ask(&mut channel, look).await;
        assert!(matches!(found, Answer::Attributes(_)), "{found:?}");
    }

    #[tokio::test]
    async fn f9_a_new_client_program_waits_for_a_server_that_is_away() {
        let server = server();
        let mut channels = server.file_daemon(ALICE).await;
        let mut here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        here.serve_files(&world.list).await.unwrap();
        next(&mut channels).await;
        here.task.abort();
        here.program.close().await;
        here.wire.cut().await;

        let program = Program::new(here.servers()).unwrap();
        program.serve_last();
        let link = lock(&program.links)["lab"].clone();
        let mut now = link.now.subscribe();
        let failed = now.wait_for(|now| now.ended >= 2);
        timeout(Duration::from_secs(20), failed)
            .await
            .unwrap()
            .unwrap();
        // The time without a need is over, and only the lab keeps the program.
        all_over(&program.callers);
        all_over(&link.needs);
        assert!(!program.tidy());
        here.wire.mend().await;
        let mut channel = next(&mut channels).await;
        let look = FileRequest::Look(Target::Path(world.path("iso/win.iso")));
        let found = ask(&mut channel, look).await;
        assert!(matches!(found, Answer::Attributes(_)), "{found:?}");
        // One need, however many connections there were.
        assert_eq!(lock(&link.needs.0).0, 1);
    }

    #[tokio::test]
    async fn f9_a_server_that_has_removed_this_machine_is_given_up() {
        let server = server();
        let mut channels = server.file_daemon(ALICE).await;
        let here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        here.serve_files(&world.list).await.unwrap();
        next(&mut channels).await;
        here.task.abort();
        here.program.close().await;
        let removed = server.call(ALICE).await.remove("alice's laptop").await;
        removed.unwrap();

        let program = Program::new(here.servers()).unwrap();
        program.serve_last();
        let link = lock(&program.links)["lab"].clone();
        assert_eq!(lock(&link.needs.0).0, 1);
        wait_for("the end of the need", || lock(&link.needs.0).0 == 0).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn f9_the_list_of_a_lab_goes_after_its_last_command() {
        if !crate::client_mount::can_mount() {
            return;
        }
        let server = server();
        let folder = tempfile::tempdir().unwrap();
        let end = folder.path().join("end");
        // It reads the lab file at the place that it is told.
        let text = format!(
            "read -r line; root=${{line#*'\"root\":\"'}}; root=${{root%%'\"'*}}
            grep '^lab' \"$root/vmlab.wcl\"; case $line in *'\"has_files\":true'*) echo files;; esac
            while ! [ -e {} ]; do sleep 0.05; done",
            end.display()
        );
        let idle = Duration::from_secs(1);
        let program = script(folder.path(), &text);
        server.link_daemon_with_idle(ALICE, &program, idle).await;
        let here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        let link = {
            here.serve_files(&world.list).await.unwrap();
            here.link()
        };
        let request = Request {
            root: Some(world.path("lab")),
            home: world.path("home"),
            ..request(&["up"])
        };
        let up = here.command(&request, nothing());
        let ends = async {
            // Far longer than a lab without a command keeps its list.
            sleep(3 * idle).await;
            assert!(!link.served.is_empty(), "the list went under a command");
            std::fs::write(&end, "").unwrap();
        };
        let (result, ()) = tokio::join!(up, ends);
        let (exit, output, errors) = result.unwrap();
        assert_eq!(exit, Exit::Code(0), "{errors}");
        assert_eq!(output, "lab \"demo\" {\nfiles\n");
        wait_for("the end of the list", || link.served.is_empty()).await;
    }

    /// The client program, the port service and the link daemon as they are.
    #[tokio::test(flavor = "multi_thread")]
    async fn f1_d1_the_link_daemon_shows_the_files_and_their_changes() {
        if !crate::client_mount::can_mount() {
            return;
        }
        let server = server();
        let mounts = server.link_daemon_with_mounts(ALICE).await;
        let mut here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        here.serve_files(&world.list).await.unwrap();
        let mount = mounts.client(ClientNumber([ALICE as u8; 16])).await;
        let mount = mount.unwrap();
        let place = |path: &str| {
            let path = world.path(path);
            mount.root().join(path.strip_prefix("/").unwrap())
        };
        let (own, far) = (world.path("lab/src/a.txt"), place("lab/src/a.txt"));
        let holds = async |text: &'static str| {
            let far = far.clone();
            let read = move || {
                let start = Instant::now();
                while std::fs::read_to_string(&far).ok().as_deref() != Some(text) {
                    assert!(start.elapsed() < Duration::from_secs(20), "{text}");
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            tokio::task::spawn_blocking(read).await.unwrap();
        };
        holds("hello").await;
        std::fs::write(&own, "changed at the client").unwrap();
        holds("changed at the client").await;
        // The files come back after a cut, with what has changed in it.
        here.wire.cut().await;
        std::fs::write(&own, "changed in the cut").unwrap();
        here.wire.mend().await;
        holds("changed in the cut").await;
        // Refused by the client, also for the link daemon.
        let secret = place("outside/secret");
        let read = tokio::task::spawn_blocking(move || std::fs::read(secret));
        assert!(read.await.unwrap().is_err());
        mounts.remove(ClientNumber([ALICE as u8; 16])).await;
    }

    #[tokio::test]
    async fn a_server_that_takes_no_files_still_takes_commands() {
        let server = server();
        server.link_daemon_without_mounts(ALICE).await;
        let here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        here.serve_files(&world.list).await.unwrap();
        here.call(Want::State).await.unwrap();
        let link = here.link();
        sleep(FILES_AGAIN / 2).await;
        wait_for("the end of the need", || lock(&link.needs.0).0 == 0).await;
        here.call(Want::State).await.unwrap();
        assert_eq!(link.now.borrow().started, 1);
    }

    #[test]
    fn f15_the_umask_of_the_command_is_known() {
        use std::os::unix::fs::MetadataExt as _;

        let folder = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(folder.path().join("new")).unwrap();
        let umask = u32::from_str_radix(&own_umask().unwrap(), 8).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o666 & !umask);
    }

    #[test]
    fn a_new_loss_is_tried_quickly_and_an_old_one_seldom() {
        let mut count = 0;
        assert_eq!(pause(Duration::from_secs(29), &mut count), QUICK_PAUSE);
        for seconds in [2, 4, 8, 16, 30, 30] {
            let pause = pause(NEW_LOSS, &mut count).as_secs_f64() / f64::from(seconds);
            assert!((1.0..=1.25).contains(&pause), "{seconds}: {pause}");
        }
    }

    #[test]
    fn the_way_through_windows_carries_only_plain_words() {
        let variables = HashMap::from([("XDG_RUNTIME_DIR", "/run/user/1 $(x)".to_owned())]);
        let words =
            |exe: &str, user: &str| wsl_words(Path::new(exe), "Ubuntu-24.04", user, &variables);
        let good = words("/home/ann/.local/bin/vmlab", "ann").unwrap();
        assert_eq!(
            good[..10],
            [
                "wslg.exe",
                "-d",
                "Ubuntu-24.04",
                "-u",
                "ann",
                "--cd",
                "/",
                "--",
                "/home/ann/.local/bin/vmlab",
                "__clientd"
            ]
        );
        let environment = hex::decode(&good[11]).unwrap();
        let back: HashMap<String, String> = serde_json::from_slice(&environment).unwrap();
        assert_eq!(back["XDG_RUNTIME_DIR"], "/run/user/1 $(x)");
        assert_eq!(words("/home/ann b/vmlab", "ann"), None);
        assert_eq!(words("/vmlab", "a;b"), None);
    }

    /// A lab daemon with forwards, whose guest gives back what it gets.
    struct Lab {
        runtime: tempfile::TempDir,
        ports: Arc<ClientPorts>,
        cancel: tokio_util::sync::CancellationToken,
    }

    impl Lab {
        async fn new(server: &Server, folder: &Path) -> Self {
            let runtime = tempfile::tempdir().unwrap();
            let client = server
                .link_daemon_with_ports(ALICE, runtime.path().to_owned())
                .await;
            std::fs::create_dir_all(&client).unwrap();
            let labs = serde_json::json!({ "demo": folder });
            std::fs::write(client.join("labs"), labs.to_string()).unwrap();
            let sockets = crate::paths::lab_ports_dir_in(runtime.path(), "demo");
            let client = crate::client_paths::Client::new(client);
            let ports = Arc::new(ClientPorts::at(client, sockets));
            let events = tokio::sync::broadcast::channel(16).0;
            let events = Arc::new(crate::labd::events::EventLog::new("demo", events).unwrap());
            let cancel = tokio_util::sync::CancellationToken::new();
            ports.clone().serve(events, cancel.clone()).await.unwrap();
            Self {
                runtime,
                ports,
                cancel,
            }
        }

        /// A machine starts with this forward, in place of all others.
        fn forward(&self, id: u64, port: Port) {
            let echo = crate::labd::one_shot::bind_private(&self.ports.socket(id)).unwrap();
            tokio::spawn(async move {
                while let Ok((stream, _)) = echo.accept().await {
                    let (mut from, mut to) = split(stream);
                    tokio::spawn(async move {
                        let _ = copy(&mut from, &mut to).await;
                        let _ = to.shutdown().await;
                    });
                }
            });
            self.ports.set(vec![Wanted {
                id,
                machine: "web".into(),
                guest_port: 80,
                port,
                held: None,
            }]);
        }

        async fn wait(&self, id: u64, state: ClientPortState) -> (Option<String>, Option<u16>) {
            wait_for("the state of a port", || {
                self.ports.state(id).0.state == state
            })
            .await;
            let (at_client, port) = self.ports.state(id);
            (at_client.reason, port)
        }
    }

    fn any_port(transport: Transport) -> Port {
        Port {
            bind: std::net::Ipv4Addr::LOCALHOST,
            port: None,
            transport,
        }
    }

    async fn echo(stream: &mut TcpStream, text: &[u8]) {
        stream.write_all(text).await.unwrap();
        let mut back = vec![0; text.len()];
        let read = stream.read_exact(&mut back);
        timeout(Duration::from_secs(20), read)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(back, text);
    }

    // The link daemon mounts the files, and an access to them can block a thread.
    #[tokio::test(flavor = "multi_thread")]
    async fn pf4_a_port_stays_open_over_a_cut_and_a_new_start_of_the_machine() {
        let server = server();
        let mut here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        let lab = Lab::new(&server, &world.list.lab).await;
        here.serve_files(&world.list).await.unwrap();
        lab.forward(1, any_port(Transport::Tcp));
        let port = lab.wait(1, ClientPortState::Open).await.1.unwrap();
        let mut old = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let large = vec![7; 3_000_000];
        let (mut read, mut write) = old.split();
        let mut back = vec![0; large.len()];
        let both = async { tokio::join!(write.write_all(&large), read.read_exact(&mut back)) };
        let (sent, came) = timeout(Duration::from_secs(20), both).await.unwrap();
        sent.unwrap();
        came.unwrap();
        assert!(back == large);
        // One direction can end before the other one.
        let mut half = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        half.write_all(b"all of it").await.unwrap();
        half.shutdown().await.unwrap();
        let mut rest = String::new();
        half.read_to_string(&mut rest).await.unwrap();
        assert_eq!(rest, "all of it");

        here.wire.cut().await;
        // It is an error and no end, or a part would look like all.
        let end = timeout(Duration::from_secs(20), old.read(&mut [0])).await;
        assert_eq!(
            end.unwrap().unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        lab.wait(1, ClientPortState::Away).await;
        // The port is still there. This one is told that nobody answers.
        let mut early = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let end = timeout(Duration::from_secs(20), early.read(&mut [0])).await;
        assert_eq!(end.unwrap().unwrap_or(0), 0);
        // A connection that comes with the server goes on while the client hears
        // of the forwards again. For this the port must never close.
        for round in 0..3 {
            if round > 0 {
                here.wire.cut().await;
                lab.wait(1, ClientPortState::Away).await;
            }
            here.wire.mend().await;
            let mut now = here.link().now.subscribe();
            let up = now.wait_for(|now| matches!(now.state, State::Up(_)));
            timeout(Duration::from_secs(20), up).await.unwrap().unwrap();
            let mut new = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            echo(&mut new, b"at once").await;
            assert_eq!(lab.wait(1, ClientPortState::Open).await.1, Some(port));
            echo(&mut new, b"and later").await;
        }

        // A machine that starts again has another number, and the same port.
        lab.ports.set(Vec::new());
        wait_for("the end of the port", || {
            std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
        })
        .await;
        lab.forward(2, any_port(Transport::Tcp));
        assert_eq!(lab.wait(2, ClientPortState::Open).await.1, Some(port));
        let mut new = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        echo(&mut new, b"again").await;

        // The next client program opens it too. A lab daemon that ends closes it.
        here.task.abort();
        here.program.close().await;
        lab.wait(2, ClientPortState::Away).await;
        let program = Program::new(here.servers()).unwrap();
        program.serve_last();
        assert_eq!(lab.wait(2, ClientPortState::Open).await.1, Some(port));
        lab.cancel.cancel();
        std::fs::remove_dir_all(lab.runtime.path().join("labs")).unwrap();
        lab.ports.set(Vec::new());
        wait_for("the end of the port", || {
            std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
        })
        .await;
    }

    // The link daemon mounts the files, and an access to them can block a thread.
    #[tokio::test(flavor = "multi_thread")]
    async fn pf6_datagrams_reach_the_guest_and_come_back() {
        let server = server();
        let here = here(&server).await;
        let world = World::new();
        here.accept(&world.list);
        let lab = Lab::new(&server, &world.list.lab).await;
        here.serve_files(&world.list).await.unwrap();
        lab.forward(1, any_port(Transport::Udp));
        let port = lab.wait(1, ClientPortState::Open).await.1.unwrap();
        let mut peers = Vec::new();
        for n in 0..3u8 {
            let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            peer.connect(("127.0.0.1", port)).await.unwrap();
            peer.send(&vec![n; 1000 + usize::from(n)]).await.unwrap();
            peers.push(peer);
        }
        // Each one gets its own back, and with the right length.
        for (n, peer) in (0u8..).zip(&peers) {
            let mut back = vec![9; 5000];
            let came = timeout(Duration::from_secs(20), peer.recv(&mut back));
            let count = came.await.unwrap().unwrap();
            assert_eq!(back[..count], vec![n; 1000 + usize::from(n)]);
        }
    }

    // The link daemon mounts the files, and an access to them can block a thread.
    #[tokio::test(flavor = "multi_thread")]
    async fn pf5_a_taken_port_has_a_reason_and_opens_when_it_is_free() {
        let server = server();
        let here = here(&server).await;
        let mut world = World::new();
        here.accept(&world.list);
        let lab = Lab::new(&server, &world.list.lab).await;
        let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = other.local_addr().unwrap().port();
        let wanted = Port {
            port: Some(port),
            ..any_port(Transport::Tcp)
        };
        world.list.ports.insert(wanted);
        let taken = format!("port {port} is taken by another program");
        // The command says it before the lab starts.
        let said = here.serve_files(&world.list).await.unwrap();
        assert_eq!(said, std::slice::from_ref(&taken));
        lab.forward(1, wanted);
        assert_eq!(lab.wait(1, ClientPortState::Closed).await.0, Some(taken));
        drop(other);
        lab.wait(1, ClientPortState::Open).await;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        echo(&mut stream, b"now").await;
        // Its own port is not one that something else has.
        assert!(here.serve_files(&world.list).await.unwrap().is_empty());

        // PF3: the lab file does not ask for the whole network.
        let everywhere = Port {
            bind: std::net::Ipv4Addr::UNSPECIFIED,
            ..any_port(Transport::Tcp)
        };
        lab.forward(2, everywhere);
        let why = lab.wait(2, ClientPortState::Closed).await.0.unwrap();
        assert!(why.contains("does not ask for"), "{why}");
        // The user changes the lab file and runs `up` again.
        world.list.ports.insert(everywhere);
        here.serve_files(&world.list).await.unwrap();
        lab.wait(2, ClientPortState::Open).await;
    }
}
