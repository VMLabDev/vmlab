//! The servers that this machine is paired with (PRD §23.3, sections 4 and 5
//! of `docs/plans/server-mode/DESIGN.md`). Unfinished, and in no release.
//!
//! Each server has a folder below `~/.config/vmlab/servers` with the private
//! key of this machine for it and what this machine knows about it.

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

use crate::linkd::Status;
use crate::version::BUILD;

const KEY: &str = "key";
const ENTRY: &str = "server.json";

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
}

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
#[derive(Debug)]
pub(crate) enum First {
    Up,
    /// The link daemon of the account does not run.
    NoLinkDaemon,
    Version(Mismatch),
    /// The key is not known at the server.
    NotKnown,
    Failed(String),
}

/// The folder of all servers.
pub(crate) struct Servers {
    folder: PathBuf,
}

impl Servers {
    pub fn open() -> Result<Self> {
        Self::at(crate::paths::config_dir().join("servers"))
    }

    /// Makes the folder. Refuses one that another account owns or can open.
    fn at(folder: PathBuf) -> Result<Self> {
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
        let (First::Up | First::NoLinkDaemon | First::Version(_), Some(key)) =
            (&seen.first, seen.key)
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
            // The key first. An old entry fits to it too, but for the address.
            let old = self.folder.join(&name);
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

    /// The name of the entry for the same account of the same server.
    fn same(&self, entry: &Entry) -> Result<Option<String>> {
        if entry.account.is_none() {
            return Ok(None);
        }
        let folder = std::fs::read_dir(&self.folder)
            .with_context(|| format!("reading {}", self.folder.display()))?;
        for found in folder {
            let found = found?;
            let Ok(name) = found.file_name().into_string() else {
                continue;
            };
            if folder_name(&name) != name {
                continue;
            }
            // One that cannot be read is none that may be replaced.
            let old = std::fs::read(found.path().join(ENTRY))
                .ok()
                .and_then(|text| serde_json::from_slice::<Entry>(&text).ok());
            if old.is_some_and(|old| old.key == entry.key && old.account == entry.account) {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }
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

struct Seen {
    first: First,
    /// What the server has shown, when it was reached.
    key: Option<PublicKey>,
    account: Option<String>,
}

/// Connects once after a pairing, so that a version that does not fit shows at
/// once, and to find out if a pairing whose answer got lost is good (A4).
async fn first_connection(client: &Client, address: &ServerAddress) -> Seen {
    let mut seen = Seen {
        first: First::Failed(String::new()),
        key: None,
        account: None,
    };
    let result = timeout(CHECK_TIME, connect_once(client, address, &mut seen)).await;
    seen.first = match result {
        Ok(Ok(first)) => first,
        Ok(Err(error)) => First::Failed(format!("{error:#}")),
        Err(_) => First::Failed("the server did not answer in time".into()),
    };
    seen
}

async fn connect_once(client: &Client, address: &ServerAddress, seen: &mut Seen) -> Result<First> {
    let stream = reach(address).await?;
    let (mut stream, answer) = match client.connect(stream, Purpose::Connect, b"").await {
        Err(TlsError::NotKnown) => return Ok(First::NotKnown),
        result => result?,
    };
    seen.key = tls::server_key(&stream);
    match answer {
        Answer::Yes => {}
        Answer::NoLinkDaemon => return Ok(First::NoLinkDaemon),
        Answer::UnknownKey => return Ok(First::NotKnown),
        other => bail!(other.refusal().unwrap_or_default()),
    }
    let own = Hello::new(BUILD, Some(random()?));
    match hello::exchange(&mut stream, Side::Client, &own).await {
        Err(HelloError::Version(mismatch)) => return Ok(First::Version(mismatch)),
        result => result?,
    };
    let connection = Connection::start(stream, Side::Client);
    let mut channel = connection.open(Kind::Status, b"").await?;
    channel.shutdown().await?;
    let text = channel.read_message().await?.context("no status came")?;
    let status: Status = serde_json::from_slice(&text)?;
    seen.account = Some(status.account);
    connection.close(ByeCode::Ended).await;
    Ok(First::Up)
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
        assert!(matches!(paired.first, First::Up), "{:?}", paired.first);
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
        assert!(matches!(seen.first, First::Up), "{:?}", seen.first);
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
            assert!(matches!(paired.first, First::NoLinkDaemon));
            assert!(!paired.renewed);
            names.push(paired.server);
        }
        assert_eq!(names[1], format!("{}-2", names[0]));
        let key = |name: &str| std::fs::read(here.servers.folder.join(name).join(KEY)).unwrap();
        let (of_alice, of_bob) = (key(&names[0]), key(&names[1]));

        let (offer, _waiting) = open(&server, BOB).await;
        let paired = here.servers.pair(command(&offer, None)).await.unwrap();
        assert!(paired.renewed);
        assert_eq!(paired.server, names[1]);
        assert_eq!(key(&names[0]), of_alice);
        assert_ne!(key(&names[1]), of_bob);
        assert_eq!(here.names().len(), 2);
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
