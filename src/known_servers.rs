//! The servers that this machine is paired with (PRD §23.3, sections 4 and 5
//! of `docs/plans/server-mode/DESIGN.md`). Unfinished, and in no release.
//!
//! Each server has a folder below `~/.config/vmlab/servers` with the private
//! key of this machine for it and what this machine knows about it.

use std::collections::BTreeMap;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;
use tokio::net::TcpStream;
use tokio::time::timeout;
use vmlab_link::conn::Connection;
use vmlab_link::hello::{self, Answer, Hello, HelloError, Mismatch, Purpose};
use vmlab_link::key::{Fingerprint, KeyPair, PublicKey, random};
use vmlab_link::limits::{CLIENT_NAME, HANDSHAKE_TIME};
use vmlab_link::mux::{ByeCode, Kind, Side};
use vmlab_link::pairing::{Code, PairingAnswer, PairingMessage, ServerAddress, is_client_name};
use vmlab_link::tls::{self, Client, ServerKey, TlsError};

use crate::linkd::{Status, UNIT as LINK_UNIT};
use crate::version::BUILD;

const SERVERS: &str = "servers";
const KEY: &str = "key";
const ENTRY: &str = "server.json";

/// Which lab folder uses which server.
const LABS: &str = "labs.json";

/// Time for the whole first connection after a pairing.
const CHECK_TIME: Duration = Duration::from_secs(30);

/// What this machine knows about a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    address: ServerAddress,
    /// The public key of the server.
    key: PublicKey,
    /// The account there. `None` when the answer of the pairing got lost, and
    /// the link daemon that could say it did not run.
    account: Option<String>,
    /// For so many seconds the server waits for files of this machine when it is
    /// away (W4). The user writes it into the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file_wait: Option<u16>,
    /// `false`: no text goes to the clipboard of a machine there, or comes from it.
    /// The user writes it into the file too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clipboard: Option<bool>,
    /// `false`: no window gives the microphone of this machine to a machine there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    microphone: Option<bool>,
}

/// W4. A shorter one than the least would end before a dead connection is seen.
const FILE_WAIT: u16 = 20;
const LEAST_FILE_WAIT: u16 = 8;

/// The command that `vmlab server pair` printed, and the names of the user.
pub(crate) struct Pairing {
    pub address: ServerAddress,
    pub key: Fingerprint,
    pub code: Code,
    /// The name of this machine at the server.
    pub client: String,
    /// The name of the server here, else the server's own name.
    pub server: Option<String>,
}

/// A finished pairing.
#[derive(Debug)]
pub(crate) struct Paired {
    /// The name of the server here.
    pub server: String,
    pub account: Option<String>,
    /// It took the place of an older pairing with the same account.
    pub renewed: bool,
    pub first: First,
}

/// How the first connection after the pairing went (A4).
pub(crate) type First = Result<(), NoConnection>;

/// A server that this machine is paired with, ready to connect to it.
pub(crate) struct Known {
    pub address: ServerAddress,
    pub account: Option<String>,
    /// How long the server waits for files of this machine (W4).
    pub wait: Duration,
    /// Whether consoles may share the clipboard of this machine.
    pub clipboard: bool,
    /// Whether a console may turn on the microphone of this machine.
    pub microphone: bool,
    pub pairing: PairingId,
    client: Client,
}

/// What makes a pairing this one: the address, the key of the server and the key
/// of this machine. The name of a server can go to another pairing.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PairingId {
    address: ServerAddress,
    server: PublicKey,
    own: PublicKey,
}

impl Known {
    /// Connects. `session` tells the server if this is the same program as
    /// before (W3).
    pub async fn connect(&self, session: [u8; 16]) -> Result<(Connection, Hello), NoConnection> {
        connect(&self.client, &self.address, session, &mut Shown::default()).await
    }
}

/// The servers that lab folders use, in `labs.json` (X1).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Labs {
    #[serde(default)]
    labs: BTreeMap<PathBuf, String>,
}

/// The folder of all servers.
#[derive(Clone)]
pub(crate) struct Servers {
    folder: PathBuf,
}

impl Servers {
    pub fn open() -> Result<Self> {
        Self::at(crate::paths::config_dir().join(SERVERS))
    }

    /// Makes the folder. Refuses one that another account owns or can open.
    pub fn at(folder: PathBuf) -> Result<Self> {
        if let Some(parent) = folder.parent() {
            crate::durable_json::ensure_directory(parent)?;
        }
        match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                return Err(e).with_context(|| format!("creating {}", folder.display()));
            }
            _ => {}
        }
        let meta = std::fs::symlink_metadata(&folder)
            .with_context(|| format!("reading {}", folder.display()))?;
        ensure!(
            meta.is_dir() && meta.uid() == nix::unistd::geteuid().as_raw(),
            "{} must be a folder of this account: it holds private keys",
            folder.display()
        );
        ensure!(
            meta.mode() & 0o077 == 0,
            "other accounts can open {0}, which holds private keys. Repair it with: chmod 700 {0}",
            folder.display()
        );
        Ok(Self { folder })
    }

    /// The folder itself. Only the own account can open it.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// For a change of a list here: two commands at once must not lose the
    /// change of one of them.
    pub fn lock(&self) -> Result<nix::fcntl::Flock<std::fs::File>> {
        let folder = std::fs::File::open(&self.folder)
            .with_context(|| format!("opening {}", self.folder.display()))?;
        nix::fcntl::Flock::lock(folder, nix::fcntl::FlockArg::LockExclusive)
            .map_err(|(_, error)| error)
            .with_context(|| format!("locking {}", self.folder.display()))
    }

    fn entry(&self, name: &str) -> Result<Entry> {
        // The name comes from the user or from a file, and becomes a path.
        if folder_name(name) != name || !self.folder.join(name).is_dir() {
            bail!(
                "This machine is not paired with a server \"{name}\". `vmlab server list` shows \
                 the servers that it knows. To pair it, run `vmlab server pair` on the server."
            );
        }
        let path = self.folder.join(name).join(ENTRY);
        let text = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_slice(&text).with_context(|| format!("reading {}", path.display()))
    }

    /// What is needed to connect to this server.
    pub fn load(&self, name: &str) -> Result<Known> {
        let entry = self.entry(name)?;
        let pair = KeyPair::load(&self.folder.join(name).join(KEY))?;
        let pairing = PairingId {
            address: entry.address.clone(),
            server: entry.key,
            own: pair.public(),
        };
        let wait = entry.file_wait.unwrap_or(FILE_WAIT);
        ensure!(
            wait >= LEAST_FILE_WAIT,
            "`file_wait` in {} must be at least {LEAST_FILE_WAIT} seconds",
            self.folder.join(name).join(ENTRY).display()
        );
        Ok(Known {
            wait: Duration::from_secs(wait.into()),
            clipboard: entry.clipboard.unwrap_or(true),
            microphone: entry.microphone.unwrap_or(true),
            pairing,
            address: entry.address,
            account: entry.account,
            client: Client::new(&pair, ServerKey::Key(entry.key)),
        })
    }

    /// The names of all servers here, in order.
    pub fn names(&self) -> Result<Vec<String>> {
        let folder = std::fs::read_dir(&self.folder)
            .with_context(|| format!("reading {}", self.folder.display()))?;
        let mut names = Vec::new();
        for found in folder {
            // Other files here have a dot in their name.
            if let Ok(name) = found?.file_name().into_string()
                && folder_name(&name) == name
            {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Deletes the key and the entry of a server. Gives the lab folders that
    /// still use it: they must not run on this machine without a word.
    pub fn forget(&self, name: &str) -> Result<Vec<PathBuf>> {
        let folder = self.folder.join(name);
        ensure!(
            folder_name(name) == name && folder.is_dir(),
            "this machine is not paired with a server \"{name}\""
        );
        std::fs::remove_dir_all(&folder)
            .with_context(|| format!("deleting {}", folder.display()))?;
        let labs = read_labs(&self.folder)?.labs.into_iter();
        Ok(labs
            .filter(|(_, server)| server == name)
            .map(|(lab, _)| lab)
            .collect())
    }

    /// Chooses the server for the lab in this folder, or none. Gives the one
    /// from before.
    pub fn choose(&self, lab: &Path, server: Option<&str>) -> Result<Option<String>> {
        if let Some(server) = server {
            self.entry(server)?;
        }
        let _lock = self.lock()?;
        let mut labs = read_labs(&self.folder)?;
        let before = match server {
            Some(server) => labs.labs.insert(lab.to_owned(), server.to_owned()),
            None => labs.labs.remove(lab),
        };
        crate::durable_json::save(&self.folder.join(LABS), &labs)?;
        Ok(before)
    }

    /// Pairs this machine, by the order of A2: the key is on disk before the
    /// first connection, and the code goes only to a server that has proved
    /// the key in the command. The entry has its place as soon as the server
    /// has answered, so an end of this program after that loses nothing.
    pub async fn pair(&self, pairing: Pairing) -> Result<Paired> {
        let Pairing {
            address,
            key,
            code,
            client: name,
            server,
        } = pairing;
        ensure!(
            is_client_name(&name),
            "the name of this machine has 1 to {CLIENT_NAME} bytes and no control characters. \
             Give another one with --name"
        );
        if let Some(server) = &server {
            ensure!(
                folder_name(server) == *server,
                "the name of a server has letters, digits, `-` and `_`"
            );
            ensure!(
                !self.folder.join(server).exists(),
                "there is a server \"{server}\" here already. Take another name with --as"
            );
        }
        // It goes away again when the pairing fails.
        let new = tempfile::Builder::new()
            .prefix(".new-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.folder)
            .with_context(|| format!("creating a folder in {}", self.folder.display()))?;
        let pair = KeyPair::load_or_create(&new.path().join(KEY))?;

        let client = Client::new(&pair, ServerKey::Fingerprint(key));
        let message = PairingMessage { code, name }.encode();
        let stream = reach(&address).await?;
        let answer = match client.connect(stream, Purpose::Pair, &message).await {
            Ok((mut stream, Answer::Yes)) => {
                let key = tls::server_key(&stream).context("the server has shown no key")?;
                match timeout(HANDSHAKE_TIME, PairingAnswer::read(&mut stream)).await {
                    Ok(Ok(Some(answer))) => Ok((key, answer)),
                    _ => Err("the answer of the server got lost".to_owned()),
                }
            }
            Ok((_, refused)) => bail!(refused.refusal().unwrap_or_default()),
            // No pairing is open at all, which is the same to the user.
            Err(TlsError::NotKnown) => bail!(Answer::BadCode.refusal().unwrap_or_default()),
            Err(TlsError::WrongServerKey) => bail!(
                "The server at {address} has another key than the one in the command, so the code \
                 was not sent. Another machine may answer at this address, or the server was set \
                 up again. Run `vmlab server pair` on the server again."
            ),
            // It can have come before the code went out, or after its use.
            Err(error) => Err(error.to_string()),
        };

        let (key, answer) = match answer {
            Ok(answer) => answer,
            Err(error) => {
                return self
                    .find_out(new, &client, address, server.as_deref(), &error)
                    .await;
            }
        };
        let entry = Entry {
            address,
            key,
            account: Some(answer.account),
            file_wait: None,
            clipboard: None,
            microphone: None,
        };
        crate::durable_json::save(&new.path().join(ENTRY), &entry)?;
        let (server, renewed) = self.keep(new, &entry, server.as_deref(), &answer.server)?;
        let seen = first_connection(&client, &entry.address).await;
        Ok(Paired {
            server,
            account: entry.account,
            renewed,
            first: seen.first,
        })
    }

    /// The answer of the server got lost. A connection tells if it has paired
    /// the key (A4).
    async fn find_out(
        &self,
        new: tempfile::TempDir,
        client: &Client,
        address: ServerAddress,
        wanted: Option<&str>,
        error: &str,
    ) -> Result<Paired> {
        let seen = first_connection(client, &address).await;
        let (Ok(()) | Err(NoConnection::NoLinkDaemon | NoConnection::Version(_)), Some(key)) =
            (&seen.first, seen.shown.key)
        else {
            bail!(
                "The pairing did not finish: {error}. If `vmlab server clients` on the server \
                 shows this machine, remove it there. Then run `vmlab server pair` again."
            )
        };
        let is_ip = address.host.parse::<std::net::IpAddr>().is_ok();
        let own_name = if is_ip { "" } else { &address.host }.to_owned();
        let entry = Entry {
            address,
            key,
            account: seen.account,
            file_wait: None,
            clipboard: None,
            microphone: None,
        };
        crate::durable_json::save(&new.path().join(ENTRY), &entry)?;
        let (server, renewed) = self.keep(new, &entry, wanted, &own_name)?;
        Ok(Paired {
            server,
            account: entry.account,
            renewed,
            first: seen.first,
        })
    }

    /// Gives the folder of a new pairing its place.
    fn keep(
        &self,
        new: tempfile::TempDir,
        entry: &Entry,
        wanted: Option<&str>,
        own_name: &str,
    ) -> Result<(String, bool)> {
        let sync = |folder: &Path| {
            std::fs::File::open(folder)
                .and_then(|folder| folder.sync_all())
                .with_context(|| format!("flushing {}", folder.display()))
        };
        if wanted.is_none()
            && let Some(name) = self.same(entry)?
        {
            // The key first. An old entry fits to it too, unless the server has
            // got a new key or address, and then a new pairing repairs it.
            let old = self.folder.join(&name);
            // The user has written it there.
            let mut entry = entry.clone();
            let old_entry = self.entry(&name)?;
            entry.file_wait = old_entry.file_wait;
            entry.clipboard = old_entry.clipboard;
            entry.microphone = old_entry.microphone;
            crate::durable_json::save(&new.path().join(ENTRY), &entry)?;
            for file in [KEY, ENTRY] {
                std::fs::rename(new.path().join(file), old.join(file))
                    .with_context(|| format!("replacing {}", old.join(file).display()))?;
            }
            sync(&old)?;
            return Ok((name, true));
        }
        let first = wanted.map_or_else(|| folder_name(own_name), str::to_owned);
        let new = new.keep();
        for n in 1..1000 {
            let name = match n {
                1 => first.clone(),
                n => format!("{first}-{n}"),
            };
            // A folder with files in it is not replaced by this.
            if std::fs::rename(&new, self.folder.join(&name)).is_ok() {
                sync(&self.folder)?;
                return Ok((name, false));
            }
        }
        bail!(
            "This machine is paired, but its entry stays in {}: no name for it is free",
            new.display()
        )
    }

    /// The name of the entry for the same account of the same server. A server
    /// with a new key is known by its address: with its old key nothing works
    /// there any more.
    fn same(&self, entry: &Entry) -> Result<Option<String>> {
        if entry.account.is_none() {
            return Ok(None);
        }
        for name in self.names()? {
            // One that cannot be read is none that may be replaced.
            if self.entry(&name).is_ok_and(|old| {
                old.account == entry.account
                    && (old.key == entry.key || old.address == entry.address)
            }) {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }
}

fn read_labs(folder: &Path) -> Result<Labs> {
    let path = folder.join(LABS);
    match std::fs::read(&path) {
        Ok(text) => {
            serde_json::from_slice(&text).with_context(|| format!("reading {}", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Labs::default()),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

/// The server that was chosen for the lab around the present folder. This is the one
/// look that vmlab takes at the files of server mode when nobody uses it (B6).
pub(crate) fn chosen_here() -> Result<Option<String>> {
    let folder = std::env::current_dir().unwrap_or_default();
    chosen_in(&crate::paths::config_dir().join(SERVERS), &folder)
}

fn chosen_in(servers: &Path, folder: &Path) -> Result<Option<String>> {
    let mut labs = read_labs(servers)?.labs;
    if labs.is_empty() {
        return Ok(None);
    }
    // Without a lab around there is nothing to choose for.
    let root = crate::paths::find_lab_root(folder).ok();
    Ok(root.and_then(|root| labs.remove(&root)))
}

/// The name of this machine for a server, as far as it fits.
pub(crate) fn own_name() -> String {
    let system = nix::sys::utsname::uname();
    let name = system.map_or_else(
        |_| String::new(),
        |system| system.nodename().to_string_lossy().into_owned(),
    );
    let name = &name[..name.floor_char_boundary(CLIENT_NAME)];
    if is_client_name(name) { name } else { "client" }.to_owned()
}

/// A name for a folder out of the first part of a host name. The server gives
/// that name, so it must not lead out of the folder or to a file in it: those
/// have a dot.
fn folder_name(name: &str) -> String {
    let first = name.split('.').next().unwrap_or_default();
    let safe = |c: char| match c {
        c if c.is_ascii_alphanumeric() || c == '_' => c,
        _ => '-',
    };
    let name: String = first.chars().take(CLIENT_NAME).map(safe).collect();
    match name.trim_matches('-') {
        "" => "server".to_owned(),
        name => name.to_owned(),
    }
}

async fn reach(address: &ServerAddress) -> Result<TcpStream> {
    let connect = TcpStream::connect((address.host.as_str(), address.port));
    let stream = timeout(HANDSHAKE_TIME, connect)
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))
        .flatten()
        .with_context(|| format!("cannot reach the server at {address}"))?;
    tls::tune(&stream).with_context(|| format!("connecting to {address}"))?;
    Ok(stream)
}

/// Why there is no connection to a server.
#[derive(Debug, Clone)]
pub(crate) enum NoConnection {
    /// Nothing answers at the address.
    Unreachable(String),
    /// The link daemon of the account does not run.
    NoLinkDaemon,
    /// The key is not known at the server (C10).
    NotKnown,
    WrongKey,
    /// Two machines have the same key and replace each other (W3).
    KeyUsedTwice,
    Version(Mismatch),
    /// The port service is of another version.
    Service(&'static str),
    Failed(String),
    /// The connection is there, and the server does not give what was asked for.
    Refused(String),
    /// The user has turned the clipboard off for this server.
    ClipboardOff,
    /// The user has turned the microphone off for this server.
    MicrophoneOff,
}

impl NoConnection {
    /// Waiting does not help (W2).
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            NoConnection::NotKnown
                | NoConnection::KeyUsedTwice
                | NoConnection::Version(_)
                | NoConnection::Service(_)
        )
    }

    /// In a few words, for a list of servers.
    pub fn short(&self) -> &'static str {
        match self {
            NoConnection::Unreachable(_) => "not reachable",
            NoConnection::NoLinkDaemon => "the daemon of your account does not run there",
            NoConnection::NotKnown => "does not know this machine",
            NoConnection::WrongKey => "another key than the one that is known here",
            NoConnection::KeyUsedTwice => "two machines use the same key",
            NoConnection::Version(_) | NoConnection::Service(_) => "another version of vmlab",
            NoConnection::Failed(_) => "the connection failed",
            NoConnection::Refused(_) => "refused",
            NoConnection::ClipboardOff => "the clipboard is off",
            NoConnection::MicrophoneOff => "the microphone is off",
        }
    }

    /// What the user reads. `server` is the name of the server here.
    pub fn message(&self, server: &str) -> String {
        match self {
            NoConnection::Unreachable(why) => format!(
                "The server \"{server}\" is not reachable: {why}. Look if it runs, if its port \
                 service runs, and if its firewall lets this machine in."
            ),
            NoConnection::NoLinkDaemon => format!(
                "The daemon of your account does not run on the server \"{server}\". Start it \
                 there, in your account: systemctl --user start {LINK_UNIT}"
            ),
            NoConnection::NotKnown => format!(
                "The server \"{server}\" does not know this machine. It was removed there, or \
                 the server was set up again. Pair it again: run `vmlab server pair` on the \
                 server."
            ),
            NoConnection::WrongKey => format!(
                "At the address of the server \"{server}\" answers a machine with another key. \
                 Either the server has got a new key, and then pair it again: `vmlab server \
                 pair --replace <client>` on the server keeps the labs of this machine, and \
                 `vmlab server clients` there shows its name. Or another machine has its address."
            ),
            NoConnection::KeyUsedTwice => format!(
                "Two machines use the same key for the server \"{server}\", perhaps because one is \
                 a copy of the other. Pair one of them again: run `vmlab server pair` on the \
                 server."
            ),
            NoConnection::Version(mismatch) => mismatch.message(server),
            NoConnection::Service(text) => (*text).to_owned(),
            NoConnection::Failed(why) => {
                format!("The connection to the server \"{server}\" failed: {why}")
            }
            NoConnection::Refused(why) => format!("The server \"{server}\" refused it: {why}"),
            NoConnection::ClipboardOff => format!(
                "The clipboard is turned off for the server \"{server}\": {SERVERS}/{server}/{ENTRY} \
                 in the configuration of vmlab on this machine has `\"clipboard\": false`."
            ),
            NoConnection::MicrophoneOff => format!(
                "The microphone is turned off for the server \"{server}\": {SERVERS}/{server}/{ENTRY} \
                 in the configuration of vmlab on this machine has `\"microphone\": false`."
            ),
        }
    }
}

/// What the server has shown, also when no connection came up.
#[derive(Default)]
struct Shown {
    key: Option<PublicKey>,
}

async fn connect(
    client: &Client,
    address: &ServerAddress,
    session: [u8; 16],
    shown: &mut Shown,
) -> Result<(Connection, Hello), NoConnection> {
    let stream = reach(address)
        .await
        .map_err(|error| NoConnection::Unreachable(format!("{:#}", error.root_cause())))?;
    let (mut stream, answer) = match client.connect(stream, Purpose::Connect, b"").await {
        Ok(connected) => connected,
        Err(TlsError::NotKnown) => return Err(NoConnection::NotKnown),
        Err(TlsError::WrongServerKey) => return Err(NoConnection::WrongKey),
        Err(error) => return Err(NoConnection::Failed(error.to_string())),
    };
    shown.key = tls::server_key(&stream);
    match answer {
        Answer::Yes => {}
        Answer::NoLinkDaemon => return Err(NoConnection::NoLinkDaemon),
        Answer::UnknownKey => return Err(NoConnection::NotKnown),
        Answer::UnknownPurpose | Answer::Other(_) => {
            return Err(NoConnection::Service(answer.refusal().unwrap_or_default()));
        }
        other => {
            let why = other.refusal().unwrap_or_default();
            return Err(NoConnection::Failed(why.to_owned()));
        }
    }
    let own = Hello::new(BUILD, Some(session));
    match hello::exchange(&mut stream, Side::Client, &own).await {
        Ok((_, server)) => Ok((Connection::start(stream, Side::Client), server)),
        Err(HelloError::Version(mismatch)) => Err(NoConnection::Version(mismatch)),
        Err(error) => Err(NoConnection::Failed(error.to_string())),
    }
}

struct Seen {
    first: First,
    shown: Shown,
    account: Option<String>,
}

/// Connects once after a pairing, so that a version that does not fit shows at
/// once, and to find out if a pairing whose answer got lost is good (A4).
async fn first_connection(client: &Client, address: &ServerAddress) -> Seen {
    let (mut shown, mut account) = (Shown::default(), None);
    let check = async {
        let session = random().map_err(|error| NoConnection::Failed(error.to_string()))?;
        let (connection, _) = connect(client, address, session, &mut shown).await?;
        account = Some(ask_status(&connection).await?.account);
        connection.close(ByeCode::Ended).await;
        Ok(())
    };
    let first = match timeout(CHECK_TIME, check).await {
        Ok(first) => first,
        Err(_) => Err(NoConnection::Failed(
            "the server did not answer in time".into(),
        )),
    };
    Seen {
        first,
        shown,
        account,
    }
}

async fn ask_status(connection: &Connection) -> Result<Status, NoConnection> {
    let ask = async {
        let mut channel = connection.open(Kind::Status, b"").await?;
        channel.shutdown().await?;
        let text = channel.read_message().await?.context("no status came")?;
        anyhow::Ok(serde_json::from_slice(&text)?)
    };
    ask.await
        .map_err(|error| NoConnection::Failed(format!("{error:#}")))
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt as _;
    use tokio::net::TcpListener;
    use vmlab_link::accounts::{Offer, Waiting};
    use vmlab_link::tls::Server as TlsServer;

    use super::*;
    use crate::linkd::tests::{ALICE, BOB, Server, server};

    struct Here {
        folder: tempfile::TempDir,
        servers: Servers,
    }

    fn here() -> Here {
        let folder = tempfile::tempdir().unwrap();
        let servers = Servers::at(folder.path().join("vmlab/servers")).unwrap();
        Here { folder, servers }
    }

    impl Here {
        fn names(&self) -> Vec<String> {
            let folder = std::fs::read_dir(&self.servers.folder).unwrap();
            let mut names: Vec<_> = folder
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        fn entry(&self, name: &str) -> Entry {
            let path = self.servers.folder.join(name).join(ENTRY);
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        }
    }

    fn command(offer: &Offer, server: Option<&str>) -> Pairing {
        Pairing {
            address: offer.address.clone(),
            key: offer.key,
            code: offer.code.clone(),
            client: "laptop".into(),
            server: server.map(str::to_owned),
        }
    }

    async fn open(server: &Server, uid: u32) -> (Offer, Waiting) {
        server.call(uid).await.pair(None).await.unwrap()
    }

    #[tokio::test]
    async fn a_printed_command_pairs_and_the_key_works_from_then_on() {
        let (server, here) = (server(), here());
        server.link_daemon(ALICE).await;
        let (offer, waiting) = open(&server, ALICE).await;
        let pairing = command(&offer, Some("lab"));
        let paired = here.servers.pair(pairing).await.unwrap();
        assert_eq!((&*paired.server, paired.renewed), ("lab", false));
        assert_eq!(paired.account.as_deref(), Some("alice"));
        assert!(paired.first.is_ok(), "{:?}", paired.first);
        assert_eq!(waiting.end().await.unwrap().unwrap().name, "laptop");

        assert_eq!(here.names(), ["lab"]);
        let entry = here.entry("lab");
        assert_eq!(entry.address, offer.address);
        assert_eq!(entry.key.fingerprint(), offer.key);
        for (path, mode) in [("", 0o700), ("lab", 0o700), ("lab/key", 0o600)] {
            let meta = std::fs::metadata(here.servers.folder.join(path)).unwrap();
            assert_eq!(meta.mode() & 0o777, mode, "{path}");
        }
        let file = std::fs::metadata(here.servers.folder.join("lab/server.json"));
        assert_eq!(file.unwrap().mode() & 0o777, 0o600);
        // Without the private key and without the code.
        let text = std::fs::read_to_string(here.servers.folder.join("lab/server.json"));
        assert!(!text.unwrap().contains(&offer.code.reveal()));

        // The stored files are enough for the next connection.
        let pair = KeyPair::load(&here.servers.folder.join("lab/key")).unwrap();
        let client = Client::new(&pair, ServerKey::Key(entry.key));
        let seen = first_connection(&client, &entry.address).await;
        assert!(seen.first.is_ok(), "{:?}", seen.first);
        assert_eq!(seen.account.as_deref(), Some("alice"));

        // The name is taken now, and nothing is sent to find that out.
        let (offer, _waiting) = open(&server, ALICE).await;
        let error = here.servers.pair(command(&offer, Some("lab"))).await;
        assert!(error.unwrap_err().to_string().contains("--as"));
    }

    #[tokio::test]
    async fn each_account_has_an_entry_and_a_second_pairing_renews_it() {
        let (server, here) = (server(), here());
        let mut names = Vec::new();
        for uid in [ALICE, BOB] {
            let (offer, _waiting) = open(&server, uid).await;
            let paired = here.servers.pair(command(&offer, None)).await.unwrap();
            // Their link daemons do not run.
            assert!(matches!(paired.first, Err(NoConnection::NoLinkDaemon)));
            assert!(!paired.renewed);
            names.push(paired.server);
        }
        assert_eq!(names[1], format!("{}-2", names[0]));
        let key = |name: &str| std::fs::read(here.servers.folder.join(name).join(KEY)).unwrap();
        let (of_alice, of_bob) = (key(&names[0]), key(&names[1]));

        let mut entry = here.entry(&names[1]);
        entry.file_wait = Some(45);
        entry.clipboard = Some(false);
        entry.microphone = Some(false);
        let path = here.servers.folder.join(&names[1]).join(ENTRY);
        crate::durable_json::save(&path, &entry).unwrap();
        let (offer, _waiting) = open(&server, BOB).await;
        let paired = here.servers.pair(command(&offer, None)).await.unwrap();
        assert!(paired.renewed);
        // What the user has set stays.
        assert_eq!(here.entry(&names[1]).file_wait, Some(45));
        let may = |name: &str| {
            let known = here.servers.load(name).unwrap();
            (known.clipboard, known.microphone)
        };
        assert_eq!(may(&names[1]), (false, false));
        assert_eq!(may(&names[0]), (true, true));
        assert_eq!(paired.server, names[1]);
        assert_eq!(key(&names[0]), of_alice);
        assert_ne!(key(&names[1]), of_bob);
        assert_eq!(here.names().len(), 2);
    }

    #[tokio::test]
    async fn after_a_new_key_of_the_server_the_entry_and_the_labs_stay() {
        let (server, here) = (server(), here());
        server.link_daemon(ALICE).await;
        let (offer, _waiting) = open(&server, ALICE).await;
        here.servers
            .pair(command(&offer, Some("home")))
            .await
            .unwrap();
        let lab = here.folder.path().canonicalize().unwrap().join("lab");
        std::fs::create_dir(&lab).unwrap();
        std::fs::write(lab.join(crate::paths::LAB_FILE), "").unwrap();
        here.servers.choose(&lab, Some("home")).unwrap();

        let (key, _) = server.call(0).await.new_key().await.unwrap();
        // Without a new pairing it says what to do, and sends nothing.
        let known = here.servers.load("home").unwrap();
        let error = known.connect([1; 16]).await.err().unwrap();
        assert!(matches!(error, NoConnection::WrongKey), "{error:?}");
        assert!(error.message("home").contains("pair --replace"));

        let caller = server.call(ALICE).await;
        let (offer, waiting) = caller.pair(Some("laptop")).await.unwrap();
        assert_eq!(offer.key, key);
        let paired = here.servers.pair(command(&offer, None)).await.unwrap();
        assert_eq!((&*paired.server, paired.renewed), ("home", true));
        assert!(paired.first.is_ok(), "{:?}", paired.first);
        assert!(waiting.end().await.unwrap().is_ok());
        let chosen = chosen_in(&here.servers.folder, &lab).unwrap();
        assert_eq!(chosen.as_deref(), Some("home"));
        assert_eq!(here.names().len(), 2, "{:?}", here.names());
    }

    #[tokio::test]
    async fn a_refused_pairing_leaves_nothing_behind() {
        let (server, here) = (server(), here());
        let (offer, _waiting) = open(&server, ALICE).await;
        let mut wrong = command(&offer, None);
        wrong.code = Code::new().unwrap();
        let shown = wrong.code.reveal();
        let error = here.servers.pair(wrong).await.unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("wrong, too old or used"), "{error}");
        assert!(!error.contains(&shown));

        // The used code, first with a pairing open and then without one.
        here.servers.pair(command(&offer, None)).await.unwrap();
        let (_other, _waiting) = open(&server, BOB).await;
        for _ in 0..2 {
            let error = here.servers.pair(command(&offer, None)).await.unwrap_err();
            let error = format!("{error:#}");
            assert!(error.contains("wrong, too old or used"), "{error}");
            server.call(BOB).await.cancel_pairing().await.unwrap();
        }
        assert_eq!(here.names().len(), 1);

        let mut name = command(&offer, None);
        name.client = "a\nb".into();
        assert!(here.servers.pair(name).await.is_err());
        for bad in ["../x", "labs.json", "", "a b"] {
            let error = here.servers.pair(command(&offer, Some(bad))).await;
            assert!(error.is_err(), "{bad}");
        }
    }

    /// A server that is not the port service: `serve` gets each connection
    /// after its first bytes.
    async fn fake<F>(
        serve: impl Fn(usize, tls::Greeted<TcpStream>) -> F + Send + 'static,
    ) -> (Pairing, tokio::task::JoinHandle<()>)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let folder = tempfile::tempdir().unwrap();
        let pair = KeyPair::load_or_create(&folder.path().join(KEY)).unwrap();
        let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = port.local_addr().unwrap();
        let pairing = Pairing {
            address: (address.ip(), address.port()).into(),
            key: pair.public().fingerprint(),
            code: Code::new().unwrap(),
            client: "laptop".into(),
            server: None,
        };
        let tls = TlsServer::new(&pair, std::sync::Arc::new(|_: PublicKey| true));
        let task = tokio::spawn(async move {
            let mut n = 0;
            loop {
                let (stream, _) = port.accept().await.unwrap();
                if let Ok(greeted) = tls.accept(stream).await {
                    serve(n, greeted).await;
                    n += 1;
                }
            }
        });
        (pairing, task)
    }

    #[tokio::test]
    async fn each_answer_byte_has_its_message() {
        for (byte, part) in [
            (2, "Try again later"),
            (3, "Pair it again"),
            (4, "Update vmlab on the server"),
            (5, "wrong, too old or used"),
            (6, "paired already"),
            (7, "Remove a client on the server first"),
            (200, "Update vmlab on this machine"),
        ] {
            let here = here();
            let (pairing, task) = fake(move |_, mut greeted| async move {
                assert_eq!(greeted.purpose, Purpose::Pair);
                let message = PairingMessage::read(&mut greeted.stream).await;
                assert!(message.unwrap().is_some());
                greeted.stream.write_all(&[byte]).await.unwrap();
                let _ = greeted.stream.shutdown().await;
            })
            .await;
            let error = here.servers.pair(pairing).await.unwrap_err().to_string();
            assert!(error.contains(part), "{byte}: {error}");
            assert!(here.names().is_empty());
            task.abort();
        }
    }

    #[tokio::test]
    async fn a_server_with_another_key_gets_no_code() {
        let here = here();
        let (sent, mut got) = tokio::sync::mpsc::unbounded_channel();
        let (mut pairing, task) = fake(move |_, _| {
            let _ = sent.send(());
            std::future::ready(())
        })
        .await;
        let other = KeyPair::load_or_create(&here.folder.path().join("other")).unwrap();
        pairing.key = other.public().fingerprint();
        let error = here.servers.pair(pairing).await.unwrap_err().to_string();
        assert!(error.contains("the code was not sent"), "{error}");
        assert!(got.try_recv().is_err(), "the server got the first bytes");
        assert!(here.names().is_empty());
        task.abort();
    }

    /// Ctrl-C while the first connection waits.
    #[tokio::test]
    async fn an_end_during_the_first_connection_keeps_the_pairing() {
        let here = here();
        let (reached, mut first) = tokio::sync::mpsc::unbounded_channel();
        let (pairing, task) = fake(move |n, mut greeted| {
            let reached = reached.clone();
            async move {
                if n > 0 {
                    let _ = reached.send(());
                    return std::future::pending().await;
                }
                let _ = PairingMessage::read(&mut greeted.stream).await;
                let answer = PairingAnswer {
                    number: vmlab_link::accounts::ClientNumber([1; 16]),
                    account: "alice".into(),
                    server: "lab".into(),
                };
                let bytes = [vec![Answer::Yes.byte()], answer.encode()].concat();
                greeted.stream.write_all(&bytes).await.unwrap();
                let _ = greeted.stream.shutdown().await;
            }
        })
        .await;
        let key = pairing.key;
        tokio::select! {
            result = here.servers.pair(pairing) => panic!("{result:?}"),
            _ = first.recv() => {}
        }
        assert_eq!(here.names(), ["lab"]);
        assert_eq!(here.entry("lab").key.fingerprint(), key);
        assert!(KeyPair::load(&here.servers.folder.join("lab/key")).is_ok());
        task.abort();
    }

    #[tokio::test]
    async fn a_lost_answer_is_found_out_by_a_connection() {
        // The second connection tells if the first one has paired the key.
        for (second, good) in [(Answer::NoLinkDaemon, true), (Answer::UnknownKey, false)] {
            let here = here();
            let (pairing, task) = fake(move |n, mut greeted| async move {
                if n == 0 {
                    let _ = PairingMessage::read(&mut greeted.stream).await;
                    return;
                }
                assert_eq!(greeted.purpose, Purpose::Connect);
                let _ = greeted.stream.write_all(&[second.byte()]).await;
                let _ = greeted.stream.shutdown().await;
                let _ = greeted.stream.read(&mut [0; 16]).await;
            })
            .await;
            let key = pairing.key;
            let result = here.servers.pair(pairing).await;
            if good {
                let paired = result.unwrap();
                assert_eq!((&*paired.server, paired.account), ("server", None));
                assert_eq!(here.entry("server").key.fingerprint(), key);
            } else {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("did not finish"), "{error}");
                assert!(here.names().is_empty());
            }
            task.abort();
        }
    }

    #[tokio::test]
    async fn a_lab_folder_keeps_its_server_until_it_is_taken_back() {
        let (server, here) = (server(), here());
        let (offer, _waiting) = open(&server, ALICE).await;
        here.servers
            .pair(command(&offer, Some("home")))
            .await
            .unwrap();
        let servers = &here.servers;
        let lab = here.folder.path().canonicalize().unwrap().join("lab");
        std::fs::create_dir_all(lab.join("scripts")).unwrap();
        let chosen = |folder: &Path| chosen_in(&servers.folder, folder).unwrap();
        // Without a choice no lab is looked for.
        assert_eq!(chosen(Path::new("/does/not/exist")), None);

        let error = servers.choose(&lab, Some("other")).unwrap_err().to_string();
        assert!(
            error.contains("not paired with a server \"other\""),
            "{error}"
        );
        assert!(servers.choose(&lab, Some("../home")).is_err());
        assert_eq!(servers.choose(&lab, Some("home")).unwrap(), None);
        std::fs::write(lab.join(crate::paths::LAB_FILE), "").unwrap();
        assert_eq!(chosen(&lab.join("scripts")).as_deref(), Some("home"));
        assert_eq!(chosen(here.folder.path()), None);
        assert_eq!(servers.names().unwrap(), ["home"]);

        // A lab whose server is gone does not run here instead.
        assert_eq!(servers.forget("home").unwrap(), [lab.as_path()]);
        assert!(servers.names().unwrap().is_empty());
        assert_eq!(chosen(&lab).as_deref(), Some("home"));
        let error = servers.load("home").err().unwrap().to_string();
        assert!(error.contains("not paired"), "{error}");
        assert!(servers.forget("../servers").is_err());
        let before = servers.choose(&lab, None).unwrap();
        assert_eq!(before.as_deref(), Some("home"));
        assert_eq!(chosen(&lab), None);
    }

    #[test]
    fn the_folder_is_closed_for_others() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("servers");
        Servers::at(path.clone()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = Servers::at(path).err().unwrap().to_string();
        assert!(error.contains("chmod 700"), "{error}");
    }

    #[test]
    fn a_server_cannot_choose_a_place_outside_of_its_folder() {
        for (name, folder) in [
            ("lab", "lab"),
            ("lab.home.example", "lab"),
            ("My_Lab-2", "My_Lab-2"),
            ("../../x", "server"),
            ("labs.json", "labs"),
            ("a/b\u{1b}c", "a-b-c"),
            ("-", "server"),
            ("", "server"),
        ] {
            assert_eq!(folder_name(name), folder, "{name:?}");
        }
        assert!(is_client_name(&own_name()));
    }
}
