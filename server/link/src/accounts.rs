//! The socket between the port service and the accounts of the server
//! (section 3 of the design): its place, its messages, and the caller's half.
//!
//! Each message is JSON in one packet of `SOCK_SEQPACKET`. The service speaks
//! first, because the kernel has already told it who the caller is. So an
//! account that is not allowed gets its refusal without a wait, and nothing
//! that it sends is read.
//!
//! Neither side ever says who somebody is. The service takes the account of a
//! caller from the kernel (U1), and the caller takes the account of the service
//! from it and compares that with who owns the socket (U5).

use std::fmt;
use std::io::{self, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd as _, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags,
    SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketAddrUnix, SocketFlags, SocketType,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::time::timeout;

use super::key::Fingerprint;
use super::mux::printable;
use super::pairing::{Code, ServerAddress};

/// The folder of the socket. Only root and the account of the service can write
/// there.
pub const FOLDER: &str = "/run/vmlab-port";

/// The name of the socket in [`FOLDER`].
pub const SOCKET: &str = "accounts.sock";

/// The versions of these messages that this build speaks. They are not those of
/// the connection to the client, because service, account and client can each
/// have another build (U6).
pub const LOWEST_VERSION: u16 = 1;
pub const HIGHEST_VERSION: u16 = 1;

/// The longest packet.
pub const PACKET: usize = 4096;

/// Time that a side has to send its first packet.
pub const FIRST_PACKET: Duration = Duration::from_secs(10);

/// The number of a client. It stays when the client gets a new key (A9).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientNumber(pub [u8; 16]);

impl fmt::Display for ClientNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", u128::from_be_bytes(self.0))
    }
}

impl fmt::Debug for ClientNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the number of a client is 32 digits from 0 to f")]
pub struct NotANumber;

impl FromStr for ClientNumber {
    type Err = NotANumber;

    fn from_str(text: &str) -> Result<Self, NotANumber> {
        let digits = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        if text.len() != 32 || !text.bytes().all(digits) {
            return Err(NotANumber);
        }
        let number = u128::from_str_radix(text, 16).map_err(|_| NotANumber)?;
        Ok(Self(number.to_be_bytes()))
    }
}

impl Serialize for ClientNumber {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ClientNumber {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// What the service sends. `welcome` and `refused` keep their form for all
/// versions, so that two builds of any age can tell each other what is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FromService {
    /// The first packet, when the caller may ask for something.
    Welcome {
        lowest: u16,
        highest: u16,
        build: String,
    },
    /// The last packet: the service closes the socket after it.
    Refused { code: Refusal, text: String },
    /// The caller is the link daemon of this account now.
    Registered { account: String },
    /// The account may use server mode.
    Allowed { account: String, uid: u32 },
    /// The account may not use server mode any more, and its clients are gone.
    Disallowed {
        account: String,
        uid: u32,
        clients: usize,
    },
    /// The server has a new key. No client can connect until it has paired again.
    NewKey { key: Fingerprint, clients: usize },
    /// A pairing is open.
    Pairing(Offer),
    /// The end of the caller's pairing: this client has paired.
    Paired { client: ClientName },
    /// The end of the caller's pairing, without a client.
    PairingEnded { why: PairingEnd },
    /// Whether there was a pairing to end.
    Cancelled { open: bool },
    /// One client of the list. There is a packet for each, and then `end`.
    Listed(Box<ClientInfo>),
    /// The list is complete.
    End,
    /// To the one who asked for it, and to the link daemon of the account (K6):
    /// this client is not paired any more.
    Removed(Box<ClientInfo>),
    /// A client of the account has connected. The packet carries one end of a
    /// socket pair, and all bytes in it are those of the client.
    Connection { client: ClientName },
}

/// What the user takes to the client (A1, A10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub address: ServerAddress,
    pub key: Fingerprint,
    pub code: Code,
    /// The time until the code is too old.
    pub seconds: u64,
    /// This one took the place of an older pairing of the account (A6).
    pub replaced: bool,
}

/// Why a pairing ended without a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PairingEnd {
    /// Its time is over.
    Expired,
    /// The account has started another one (A6).
    Replaced,
    /// `--cancel`.
    Cancelled,
    /// The account may not use server mode any more, or the client could not
    /// be written to disk.
    Failed,
    /// Of a newer service.
    #[serde(other)]
    Other,
}

/// A client in the list of clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInfo {
    pub number: ClientNumber,
    pub name: String,
    /// The name of its account.
    pub account: String,
    /// Its connection is up. For one that was just removed: it was.
    pub connected: bool,
    /// When it was paired, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LastConnection>,
}

/// The start of the last connection of a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastConnection {
    /// In seconds since 1970.
    pub time: u64,
    pub address: std::net::IpAddr,
}

/// The client of a connection (U8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientName {
    pub number: ClientNumber,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Refusal {
    /// No administrator has allowed the account (U2).
    NotAllowed,
    /// Only root may ask for this.
    NotRoot,
    /// The account has a link daemon already (U4).
    Registered,
    /// The account has too many connections to the service.
    TooMany,
    /// No version in common.
    Version,
    /// The service does not understand the request.
    BadRequest,
    /// The request is understood and cannot be done.
    Failed,
    /// Of a newer service.
    #[serde(other)]
    Other,
}

/// What a caller sends. Its form is that of its version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub version: u16,
    /// For messages only.
    pub build: String,
    pub want: Want,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Want {
    /// To be the link daemon of the caller's account.
    Register,
    /// Root: to allow an account.
    Allow { user: String },
    /// Root: to take that back, with all clients of the account (K9).
    Disallow { user: String },
    /// Root: to give the server a new key.
    NewKey,
    /// To open a pairing for the caller's account. With `replace` the new key
    /// is for this client (A9), else for a new one.
    Pair {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replace: Option<String>,
    },
    /// To end the open pairing of the caller's account.
    CancelPairing,
    /// The clients of the caller's account, or all of them for root.
    Clients,
    /// To remove one of these clients, by its number or its name.
    Remove { client: String },
}

/// One end of a `SOCK_SEQPACKET` connection.
pub struct Packets {
    socket: AsyncFd<OwnedFd>,
}

impl AsFd for Packets {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.get_ref().as_fd()
    }
}

impl Packets {
    /// Takes a socket that does not block.
    pub fn new(socket: OwnedFd) -> io::Result<Self> {
        Ok(Self {
            socket: AsyncFd::new(socket)?,
        })
    }

    /// Two ends that are connected with each other.
    pub fn pair() -> io::Result<(Self, Self)> {
        let (a, b) = rustix::net::socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )?;
        Ok((Self::new(a)?, Self::new(b)?))
    }

    /// Sends one packet, or says at once that there is no room for it.
    pub fn try_send(
        &self,
        message: &impl Serialize,
        carried: Option<BorrowedFd<'_>>,
    ) -> io::Result<()> {
        send(self.as_fd(), &encode(message)?, carried)
    }

    pub async fn send(&self, message: &impl Serialize) -> io::Result<()> {
        let bytes = encode(message)?;
        self.socket
            .async_io(Interest::WRITABLE, |socket| {
                send(socket.as_fd(), &bytes, None)
            })
            .await
    }

    /// The next packet. `None` when the other side has closed the socket. A
    /// descriptor that comes with it is never taken.
    pub async fn receive<T: DeserializeOwned>(&self) -> io::Result<Option<T>> {
        let mut buffer = [0; PACKET];
        let count = self
            .socket
            .async_io(Interest::READABLE, |socket| {
                let (_, count) = rustix::net::recv(socket, &mut buffer[..], RecvFlags::TRUNC)?;
                Ok(count)
            })
            .await?;
        decode(&buffer, count)
    }

    /// The next packet with the descriptor that it carries.
    async fn receive_carried<T: DeserializeOwned>(
        &self,
    ) -> io::Result<Option<(T, Option<OwnedFd>)>> {
        let mut buffer = [0; PACKET];
        let (count, carried) = self
            .socket
            .async_io(Interest::READABLE, |socket| {
                let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                let mut control = RecvAncillaryBuffer::new(&mut space);
                let received = rustix::net::recvmsg(
                    socket,
                    &mut [IoSliceMut::new(&mut buffer)],
                    &mut control,
                    RecvFlags::TRUNC | RecvFlags::CMSG_CLOEXEC,
                )?;
                let carried = control.drain().find_map(|message| match message {
                    RecvAncillaryMessage::ScmRights(mut all) => all.next(),
                    _ => None,
                });
                if received.flags.contains(ReturnFlags::CTRUNC) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the connection of a client got lost on its way: too many open files",
                    ));
                }
                Ok((received.bytes, carried))
            })
            .await?;
        Ok(decode(&buffer, count)?.map(|message| (message, carried)))
    }
}

fn send(socket: BorrowedFd<'_>, bytes: &[u8], carried: Option<BorrowedFd<'_>>) -> io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    let carried = carried.as_slice();
    if !carried.is_empty() {
        control.push(SendAncillaryMessage::ScmRights(carried));
    }
    rustix::net::sendmsg(
        socket,
        &[IoSlice::new(bytes)],
        &mut control,
        SendFlags::NOSIGNAL | SendFlags::DONTWAIT,
    )?;
    Ok(())
}

fn encode(message: &impl Serialize) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(message)?;
    if bytes.len() > PACKET {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the message is too long",
        ));
    }
    Ok(bytes)
}

/// `count` is the length that the sender gave the packet.
fn decode<T: DeserializeOwned>(buffer: &[u8; PACKET], count: usize) -> io::Result<Option<T>> {
    if count == 0 {
        return Ok(None);
    }
    let bytes = buffer
        .get(..count)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the message is too long"))?;
    Ok(Some(serde_json::from_slice(bytes)?))
}

/// The service cannot be used. [`Unavailable::may_pass`] tells if a later try
/// can help a link daemon.
#[derive(Debug, thiserror::Error)]
pub enum Unavailable {
    #[error("server mode is not turned on here: the port service does not run")]
    NotRunning,
    #[error("the port service cannot be trusted: {0}")]
    NotTrusted(String),
    #[error("{0}")]
    Version(String),
    #[error("{text}")]
    Refused { code: Refusal, text: String },
    #[error("the port service did not answer")]
    NoAnswer,
    #[error("the connection to the port service failed: {0}")]
    Io(#[from] io::Error),
}

impl Unavailable {
    pub fn may_pass(&self) -> bool {
        match self {
            Unavailable::NotRunning | Unavailable::NoAnswer | Unavailable::Io(_) => true,
            // The service says `failed` to a link daemon only when the system
            // did, for example at the look-up of the account.
            Unavailable::Refused { code, .. } => {
                matches!(code, Refusal::TooMany | Refusal::Failed)
            }
            Unavailable::NotTrusted(_) | Unavailable::Version(_) => false,
        }
    }
}

/// The highest version that both sides speak, or what to update.
fn common_version(lowest: u16, highest: u16, build: &str, own: &str) -> Result<u16, Unavailable> {
    let common = highest.min(HIGHEST_VERSION);
    if common >= lowest.max(LOWEST_VERSION) {
        return Ok(common);
    }
    let old = if highest < HIGHEST_VERSION {
        "the port service: an administrator installs it again with a newer vmlab"
    } else {
        "vmlab in this account"
    };
    Err(Unavailable::Version(format!(
        "This vmlab ({}) and the port service ({}) cannot talk to each other.\nUpdate {old}.",
        printable(own),
        printable(build)
    )))
}

/// The rules of U5. `peer` is the account that the kernel names for the other
/// end of the socket.
fn check_owner(
    folder: &std::fs::Metadata,
    socket: &std::fs::Metadata,
    peer: u32,
    own: u32,
) -> Result<(), &'static str> {
    if !folder.is_dir() || !socket.file_type().is_socket() {
        return Err("its socket is not where it belongs");
    }
    if folder.uid() != peer || socket.uid() != peer {
        return Err("another account than the one that owns its socket answers there");
    }
    if folder.mode() & 0o022 != 0 {
        return Err("other accounts can write into the folder of its socket");
    }
    if peer == own {
        return Err("it runs in the account that calls it");
    }
    Ok(())
}

/// A caller that the service has let in.
pub struct Caller {
    packets: Packets,
    version: u16,
    build: String,
}

impl fmt::Debug for Caller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Caller")
    }
}

impl Caller {
    /// Connects to the service whose socket is in `folder`, and checks that it
    /// is the service (U5). `build` is the one of this program.
    pub async fn connect(folder: &Path, build: &str) -> Result<Self, Unavailable> {
        let path = folder.join(SOCKET);
        let packets = dial(&path)?;
        let peer = rustix::net::sockopt::socket_peercred(&packets)
            .map_err(io::Error::from)?
            .uid
            .as_raw();
        let own = nix::unistd::geteuid().as_raw();
        check_owner(
            &std::fs::symlink_metadata(folder)?,
            &std::fs::symlink_metadata(&path)?,
            peer,
            own,
        )
        .map_err(|why| Unavailable::NotTrusted(why.to_owned()))?;
        Self::greet(packets, build).await
    }

    /// Reads the first packet of the service, on a socket that is connected
    /// already. It does not check who the service is.
    pub async fn greet(packets: Packets, build: &str) -> Result<Self, Unavailable> {
        match first(&packets).await? {
            FromService::Welcome {
                lowest,
                highest,
                build: other,
            } => Ok(Self {
                version: common_version(lowest, highest, &other, build)?,
                build: build.to_owned(),
                packets,
            }),
            FromService::Refused { code, text } => Err(refused(code, &text)),
            _ => Err(unexpected()),
        }
    }

    async fn ask(&self, want: Want) -> Result<FromService, Unavailable> {
        let request = Request {
            version: self.version,
            build: self.build.clone(),
            want,
        };
        self.packets.send(&request).await?;
        match first(&self.packets).await? {
            FromService::Refused { code, text } => Err(refused(code, &text)),
            answer => Ok(answer),
        }
    }

    /// Becomes the link daemon of the caller's account, for as long as the
    /// [`Registration`] lives.
    pub async fn register(self) -> Result<Registration, Unavailable> {
        match self.ask(Want::Register).await? {
            FromService::Registered { account } => Ok(Registration {
                packets: self.packets,
                account,
            }),
            _ => Err(unexpected()),
        }
    }

    /// Allows an account, as root. Gives its name and its uid.
    pub async fn allow(self, user: &str) -> Result<(String, u32), Unavailable> {
        let user = user.to_owned();
        match self.ask(Want::Allow { user }).await? {
            FromService::Allowed { account, uid } => Ok((account, uid)),
            _ => Err(unexpected()),
        }
    }

    /// Takes the right of an account back, as root. Gives its name, its uid and
    /// how many clients it had.
    pub async fn disallow(self, user: &str) -> Result<(String, u32, usize), Unavailable> {
        let user = user.to_owned();
        match self.ask(Want::Disallow { user }).await? {
            FromService::Disallowed {
                account,
                uid,
                clients,
            } => Ok((account, uid, clients)),
            _ => Err(unexpected()),
        }
    }

    /// Gives the server a new key, as root. Gives its fingerprint and how many
    /// clients have to pair again.
    pub async fn new_key(self) -> Result<(Fingerprint, usize), Unavailable> {
        match self.ask(Want::NewKey).await? {
            FromService::NewKey { key, clients } => Ok((key, clients)),
            _ => Err(unexpected()),
        }
    }

    /// Opens a pairing. It stays open when the [`Waiting`] is dropped.
    pub async fn pair(self, replace: Option<&str>) -> Result<(Offer, Waiting), Unavailable> {
        let replace = replace.map(str::to_owned);
        match self.ask(Want::Pair { replace }).await? {
            FromService::Pairing(offer) => {
                let waiting = Waiting {
                    packets: self.packets,
                    // The service says it itself when the time is over.
                    most: Duration::from_secs(offer.seconds.min(86_400)) + 2 * FIRST_PACKET,
                };
                Ok((offer, waiting))
            }
            _ => Err(unexpected()),
        }
    }

    /// Ends the open pairing of the account. `false` when there was none.
    pub async fn cancel_pairing(self) -> Result<bool, Unavailable> {
        match self.ask(Want::CancelPairing).await? {
            FromService::Cancelled { open } => Ok(open),
            _ => Err(unexpected()),
        }
    }

    /// The clients of the caller's account, or of all accounts for root.
    pub async fn clients(self) -> Result<Vec<ClientInfo>, Unavailable> {
        let mut answer = self.ask(Want::Clients).await?;
        let mut clients = Vec::new();
        loop {
            match answer {
                FromService::Listed(client) => clients.push(*client),
                FromService::End => return Ok(clients),
                FromService::Refused { code, text } => return Err(refused(code, &text)),
                _ => return Err(unexpected()),
            }
            answer = first(&self.packets).await?;
        }
    }

    /// Removes a client, by its number or its name.
    pub async fn remove(self, client: &str) -> Result<ClientInfo, Unavailable> {
        let client = client.to_owned();
        match self.ask(Want::Remove { client }).await? {
            FromService::Removed(client) => Ok(*client),
            _ => Err(unexpected()),
        }
    }
}

/// The end of a pairing that the caller has opened.
pub struct Waiting {
    packets: Packets,
    most: Duration,
}

impl Waiting {
    pub async fn end(self) -> Result<Result<ClientName, PairingEnd>, Unavailable> {
        let packet = timeout(self.most, self.packets.receive());
        let packet = packet.await.map_err(|_| Unavailable::NoAnswer)??;
        match packet.ok_or(Unavailable::NoAnswer)? {
            FromService::Paired { client } => Ok(Ok(client)),
            FromService::PairingEnded { why } => Ok(Err(why)),
            FromService::Refused { code, text } => Err(refused(code, &text)),
            _ => Err(unexpected()),
        }
    }
}

/// Connects to the socket at `path`. It does not check who answers there:
/// [`Caller::connect`] does.
pub fn dial(path: &Path) -> Result<Packets, Unavailable> {
    let socket = rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::SEQPACKET,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )
    .map_err(io::Error::from)?;
    let address = SocketAddrUnix::new(path).map_err(io::Error::from)?;
    rustix::net::connect(&socket, &address).map_err(|error| {
        let error = io::Error::from(error);
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Unavailable::NotRunning,
            _ => Unavailable::Io(error),
        }
    })?;
    Ok(Packets::new(socket)?)
}

async fn first(packets: &Packets) -> Result<FromService, Unavailable> {
    timeout(FIRST_PACKET, packets.receive())
        .await
        .map_err(|_| Unavailable::NoAnswer)??
        .ok_or(Unavailable::NoAnswer)
}

fn refused(code: Refusal, text: &str) -> Unavailable {
    Unavailable::Refused {
        code,
        text: printable(text),
    }
}

fn unexpected() -> Unavailable {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "it sent another message than the expected one",
    )
    .into()
}

/// The place of the link daemon at the port service. The service gives it up
/// when this value is dropped.
pub struct Registration {
    packets: Packets,
    /// The name of the account, as the service knows it.
    pub account: String,
}

/// What the service tells a link daemon.
#[derive(Debug)]
pub enum Event {
    /// A client has connected.
    Connection(ClientName, UnixStream),
    /// A client is not paired any more. The service has cut its connection (K6).
    Removed(ClientName),
}

impl Registration {
    /// The next event. `None` when the service has gone.
    pub async fn next(&self) -> io::Result<Option<Event>> {
        let Some((message, carried)) = self.packets.receive_carried().await? else {
            return Ok(None);
        };
        match (message, carried) {
            (FromService::Connection { mut client }, Some(stream)) => {
                client.name = printable(&client.name);
                Ok(Some(Event::Connection(client, UnixStream::from(stream))))
            }
            (FromService::Removed(client), None) => Ok(Some(Event::Removed(ClientName {
                number: client.number,
                name: printable(&client.name),
            }))),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "it sent another message than the expected one",
            )),
        }
    }
}

/// The service's half of the socket.
pub struct Listener {
    socket: AsyncFd<OwnedFd>,
}

/// Why the socket of the service cannot be made.
#[derive(Debug, thiserror::Error)]
pub enum ListenError {
    #[error("cannot make the socket {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(
        "the folder {} must belong to the account of the port service, and no other account may \
         write there",
        .0.display()
    )]
    Folder(PathBuf),
}

impl Listener {
    /// Makes the socket in `folder`. Everybody can connect to it: who may ask
    /// for what is decided for each caller. One that is left over from an
    /// earlier run goes away.
    pub fn bind(folder: &Path) -> Result<Self, ListenError> {
        let path = folder.join(SOCKET);
        let error = |source: io::Error| ListenError::Io {
            path: path.clone(),
            source,
        };
        let meta = std::fs::symlink_metadata(folder).map_err(error)?;
        if !meta.is_dir()
            || meta.uid() != nix::unistd::geteuid().as_raw()
            || meta.mode() & 0o022 != 0
        {
            return Err(ListenError::Folder(folder.to_owned()));
        }
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(error(e)),
            _ => {}
        }
        Self::open(&path).map_err(error)
    }

    fn open(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::PermissionsExt as _;

        let socket = rustix::net::socket_with(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )?;
        rustix::net::bind(&socket, &SocketAddrUnix::new(path)?)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
        rustix::net::listen(&socket, 128)?;
        Ok(Self {
            socket: AsyncFd::new(socket)?,
        })
    }

    pub async fn accept(&self) -> io::Result<Packets> {
        let socket = self
            .socket
            .async_io(Interest::READABLE, |socket| {
                Ok(rustix::net::accept_with(
                    socket,
                    SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
                )?)
            })
            .await?;
        Packets::new(socket)
    }
}

/// The account of the caller, from the kernel (U1).
pub fn caller(socket: BorrowedFd<'_>) -> io::Result<u32> {
    Ok(rustix::net::sockopt::socket_peercred(socket)?.uid.as_raw())
}

/// For messages in a log: which descriptor this is.
impl fmt::Debug for Packets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let raw: RawFd = self.as_fd().as_raw_fd();
        write!(f, "Packets({raw})")
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_number_reads_back_from_its_text() {
        let number = ClientNumber(*b"\x00\x01cdefghijklmno\xff");
        let text = number.to_string();
        assert_eq!(text.len(), 32);
        assert!(text.starts_with("000163"), "{text}");
        assert_eq!(text.parse(), Ok(number));
        for bad in [
            "",
            &text[1..],
            &text.to_uppercase(),
            &format!("+{}", &text[1..]),
        ] {
            assert_eq!(bad.parse::<ClientNumber>(), Err(NotANumber), "{bad}");
        }
    }

    #[test]
    fn the_messages_have_their_written_form() {
        let text = |message: &FromService| serde_json::to_string(message).unwrap();
        assert_eq!(
            text(&FromService::Welcome {
                lowest: 1,
                highest: 2,
                build: "0.1".into()
            }),
            r#"{"welcome":{"lowest":1,"highest":2,"build":"0.1"}}"#
        );
        assert_eq!(
            text(&FromService::Refused {
                code: Refusal::NotAllowed,
                text: "no".into()
            }),
            r#"{"refused":{"code":"not-allowed","text":"no"}}"#
        );
        let request = Request {
            version: 1,
            build: "0.1".into(),
            want: Want::Register,
        };
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"version":1,"build":"0.1","want":"register"}"#
        );
        // The parts of the command, and the code in no `Debug`.
        let offer = FromService::Pairing(Offer {
            address: "192.0.2.1".parse().unwrap(),
            key: format!("sha256:{}", "A".repeat(43)).parse().unwrap(),
            code: "a".repeat(26).parse().unwrap(),
            seconds: 600,
            replaced: false,
        });
        let written = text(&offer);
        assert_eq!(
            written,
            format!(
                r#"{{"pairing":{{"address":"192.0.2.1:8655","key":"sha256:{}","code":"{}","seconds":600,"replaced":false}}}}"#,
                "A".repeat(43),
                "a".repeat(26)
            )
        );
        assert_eq!(
            serde_json::from_str::<FromService>(&written).unwrap(),
            offer
        );
        assert!(!format!("{offer:?}").contains("aaaa"));
        for (want, form) in [
            (Want::Pair { replace: None }, r#"{"pair":{}}"#),
            (Want::CancelPairing, r#""cancel-pairing""#),
            (Want::Clients, r#""clients""#),
        ] {
            assert_eq!(serde_json::to_string(&want).unwrap(), form);
            assert_eq!(serde_json::from_str::<Want>(form).unwrap(), want);
        }
        // A newer service can have refusals that this build does not know.
        let newer = r#"{"refused":{"code":"on-holiday","text":"later"}}"#;
        assert_eq!(
            serde_json::from_str::<FromService>(newer).unwrap(),
            FromService::Refused {
                code: Refusal::Other,
                text: "later".into()
            }
        );
    }

    #[test]
    fn a_version_that_does_not_fit_names_the_side_to_update() {
        let version = |lowest, highest| common_version(lowest, highest, "0.9\x1b", "0.5");
        assert_eq!(version(1, 1).unwrap(), 1);
        assert_eq!(version(1, 7).unwrap(), 1);
        let newer = version(2, 7).unwrap_err().to_string();
        assert!(newer.contains("Update vmlab in this account"), "{newer}");
        assert!(!newer.contains('\x1b'), "{newer}");
        let older = version(0, 0).unwrap_err().to_string();
        assert!(older.contains("Update the port service"), "{older}");
    }

    #[test]
    fn the_caller_trusts_only_a_socket_of_the_account_that_answers() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("run");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join(SOCKET);
        let _socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let mode = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
            std::fs::symlink_metadata(&folder).unwrap()
        };
        let socket = std::fs::symlink_metadata(&path).unwrap();
        let owner = socket.uid();
        let other = owner.wrapping_add(1);

        assert_eq!(check_owner(&mode(0o755), &socket, owner, other), Ok(()));
        // Somebody else answers than the one who owns the place.
        assert!(check_owner(&mode(0o755), &socket, other, other.wrapping_add(1)).is_err());
        // Others can put a socket there.
        assert!(check_owner(&mode(0o775), &socket, owner, other).is_err());
        assert!(check_owner(&mode(0o757), &socket, owner, other).is_err());
        // A socket of the caller itself.
        assert!(check_owner(&mode(0o755), &socket, owner, owner).is_err());
        // Another thing than a socket in a folder.
        let file = std::fs::symlink_metadata("/proc/self/stat").unwrap();
        assert!(check_owner(&mode(0o755), &file, owner, other).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        let link = std::fs::symlink_metadata(&link).unwrap();
        assert!(check_owner(&link, &socket, owner, other).is_err());
    }

    #[tokio::test]
    async fn a_service_in_the_callers_own_account_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let error = Caller::connect(dir.path(), "1").await.unwrap_err();
        assert!(matches!(error, Unavailable::NotRunning), "{error}");
        assert!(error.may_pass());

        let _listener = Listener::bind(dir.path()).unwrap();
        let error = Caller::connect(dir.path(), "1").await.unwrap_err();
        assert!(matches!(error, Unavailable::NotTrusted(_)), "{error}");
        assert!(!error.may_pass());
    }

    #[tokio::test]
    async fn the_socket_is_made_again_but_not_where_others_can_write() {
        let dir = tempfile::tempdir().unwrap();
        drop(Listener::bind(dir.path()).unwrap());
        let listener = Listener::bind(dir.path()).unwrap();
        let mode = std::fs::metadata(dir.path().join(SOCKET)).unwrap().mode();
        assert_eq!(mode & 0o777, 0o666);
        let near = dial(&dir.path().join(SOCKET)).unwrap();
        let far = listener.accept().await.unwrap();
        let own = nix::unistd::geteuid().as_raw();
        assert_eq!(caller(far.as_fd()).unwrap(), own);
        assert_eq!(caller(near.as_fd()).unwrap(), own);

        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(
            Listener::bind(dir.path()),
            Err(ListenError::Folder(_))
        ));
    }

    #[tokio::test]
    async fn a_connection_travels_with_its_packet() {
        let (service, account) = Packets::pair().unwrap();
        let (mut client, passed) = UnixStream::pair().unwrap();
        let message = FromService::Connection {
            client: ClientName {
                number: ClientNumber([7; 16]),
                name: "lap\x1btop".into(),
            },
        };
        service.try_send(&message, Some(passed.as_fd())).unwrap();
        drop(passed);
        let registration = Registration {
            packets: account,
            account: "alice".into(),
        };
        let Event::Connection(name, mut stream) = registration.next().await.unwrap().unwrap()
        else {
            panic!("no connection");
        };
        assert_eq!(name.name, "lap\u{fffd}top");
        client.write_all(b"hello").unwrap();
        drop(client);
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello");

        // A connection without its socket is of no use.
        service.try_send(&message, None).unwrap();
        assert!(registration.next().await.is_err());
        drop(service);
        assert!(registration.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_packet_that_is_too_long_or_no_message_is_an_error() {
        let (a, b) = Packets::pair().unwrap();
        assert!(a.send(&"x".repeat(PACKET)).await.is_err());
        send(a.as_fd(), &[b' '; PACKET + 1], None).unwrap();
        assert!(b.receive::<FromService>().await.is_err());
        send(a.as_fd(), b"{\"welcome\":", None).unwrap();
        assert!(b.receive::<FromService>().await.is_err());
        // The longest one fits.
        a.send(&"x".repeat(PACKET - 2)).await.unwrap();
        let text: String = b.receive().await.unwrap().unwrap();
        assert_eq!(text.len(), PACKET - 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_service_that_says_nothing_is_given_up() {
        let (_service, account) = Packets::pair().unwrap();
        let error = Caller::greet(account, "1").await.unwrap_err();
        assert!(matches!(error, Unavailable::NoAnswer), "{error}");
        // A link daemon goes on after a fault of the system at the service, and
        // ends when its account is not allowed.
        assert!(refused(Refusal::Failed, "").may_pass());
        assert!(!refused(Refusal::NotAllowed, "").may_pass());
    }
}
