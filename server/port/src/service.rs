//! Both sockets of the port service: the network port with TLS, and the one for
//! the accounts of this machine (sections 2.2 and 3 of the design).

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::os::fd::{AsFd as _, BorrowedFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::io::Errno;
use rustix::net::sockopt::{set_ipv6_v6only, set_socket_send_buffer_size};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UnixStream};
use tokio::sync::oneshot;
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{MissedTickBehavior, interval, sleep_until, timeout};
use vmlab_link::accounts::{
    self, ClientInfo, ClientName, ClientNumber, FIRST_PACKET, FromService, HIGHEST_VERSION,
    LOWEST_VERSION, LastConnection, ListenError, Listener, Offer, Packets, PairingEnd, Refusal,
    Request, Want,
};
use vmlab_link::hello::{Answer, Purpose};
use vmlab_link::key::{self, KeyError, KeyPair, PublicKey};
use vmlab_link::mux::printable;
use vmlab_link::pairing::{Code, NotAnAddress, PairingAnswer, PairingMessage, ServerAddress};
use vmlab_link::tls::{self, Greeted, Server, ServerStream, TlsError};

use crate::gate::{Gate, Source};
use crate::limits;
use crate::list::{Account, Client, List, ListError, NoClient, Times, check_folder};
use crate::pairings::Pairings;
use crate::refusals::{Line, Refusals, Why};
use crate::relay::relay;

const KEY: &str = "server.key";

/// What the system knows about accounts. Each call can block.
pub trait Accounts: Send + Sync + 'static {
    /// The uid of the program at the other end of the socket.
    fn caller(&self, socket: BorrowedFd<'_>) -> io::Result<u32>;
    fn name(&self, uid: u32) -> io::Result<Option<String>>;
    fn uid(&self, name: &str) -> io::Result<Option<u32>>;
}

/// The kernel and the list of users of this machine.
pub struct System;

impl Accounts for System {
    fn caller(&self, socket: BorrowedFd<'_>) -> io::Result<u32> {
        accounts::caller(socket)
    }

    fn name(&self, uid: u32) -> io::Result<Option<String>> {
        let user = nix::unistd::User::from_uid(uid.into())?;
        Ok(user.map(|user| user.name))
    }

    fn uid(&self, name: &str) -> io::Result<Option<u32>> {
        let user = nix::unistd::User::from_name(name)?;
        Ok(user.map(|user| user.uid.as_raw()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listen {
    /// All addresses of the machine.
    Port(u16),
    Address(SocketAddr),
}

#[derive(Debug, Clone)]
pub struct Options {
    /// The build of this program, for messages.
    pub build: String,
    pub listen: Listen,
    /// What a pairing gives to the client as the address of this server: a name
    /// or an address, and a port when it is another one (A10).
    pub address: Option<String>,
    /// The folder of the server's key and of the list. Mode 0700.
    pub state: PathBuf,
    /// The folder of the socket for the accounts.
    pub run: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the port service has no work that needs root, so it does not run as root")]
    Root,
    #[error("cannot listen on the port: {0}")]
    Port(#[source] io::Error),
    #[error(transparent)]
    Address(#[from] NotAnAddress),
    #[error(transparent)]
    Socket(#[from] ListenError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    List(#[from] ListError),
}

/// Writes one line of the log. The journal adds the time.
macro_rules! log {
    ($($text:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($text)*);
    }};
}

struct State {
    /// The key of the server, and TLS with it.
    key: PublicKey,
    server: Server,
    list: Arc<List>,
    /// The link daemons, by the uid of their account.
    daemons: HashMap<u32, Daemon>,
    /// The connections that are up, by client.
    live: HashMap<ClientNumber, Live>,
    /// Connections to the socket for the accounts, by uid.
    callers: HashMap<u32, usize>,
    pairings: Pairings,
    /// The list has a last connection that is not on disk yet.
    unsaved: bool,
    next: u64,
}

struct Daemon {
    id: u64,
    account: Account,
    packets: Arc<Packets>,
    /// Ends the place of the link daemon when it is dropped.
    _cut: oneshot::Sender<()>,
}

struct Live {
    id: u64,
    client: Client,
    /// Ends the connection when it is dropped.
    _cut: oneshot::Sender<()>,
}

impl State {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Takes a new list, and ends what it does not allow any more (K5). This
    /// has the lock that also admits connections, so one that is just coming up
    /// is either ended here or refused.
    fn adopt(&mut self, mut list: List) {
        list.keep_last_of(&self.list);
        let old = self.list.clone();
        let gone: Vec<_> = old
            .clients
            .iter()
            .filter(|client| list.client(client.number).is_none())
            .map(|client| (client.account, Box::new(self.info(client))))
            .collect();
        self.pairings.adopt(&list);
        self.daemons
            .retain(|uid, daemon| list.account(*uid) == Some(&daemon.account));
        self.live
            .retain(|_, live| list.by_key(live.client.key) == Some(&live.client));
        self.list = Arc::new(list);
        for (uid, client) in gone {
            log!(
                "removed: account {}, client {} \"{}\"",
                printable(&client.account),
                client.number,
                in_quotes(&client.name)
            );
            // The link daemon of an account that is not allowed any more has
            // lost its place already. One that takes nothing loses it here: it
            // must not go on as if the client was still paired (K6).
            if let Some(daemon) = self.daemons.get(&uid)
                && let Err(error) = daemon.packets.try_send(&FromService::Removed(client), None)
            {
                log!("the link daemon of uid {uid} does not take the removal: {error}");
                self.daemons.remove(&uid);
            }
        }
    }

    fn info(&self, client: &Client) -> ClientInfo {
        let times = self.list.times.get(&client.number);
        let account = self.list.account(client.account);
        ClientInfo {
            number: client.number,
            name: client.name.clone(),
            account: account.map_or_else(String::new, |account| account.name.clone()),
            connected: self.live.contains_key(&client.number),
            paired: times.and_then(|times| times.paired),
            last: times.and_then(|times| times.last),
        }
    }
}

struct Shared {
    state: Mutex<State>,
    gate: Mutex<Gate<oneshot::Sender<()>>>,
    accounts: Box<dyn Accounts>,
    folder: PathBuf,
    build: String,
    /// The address for pairings that the administrator has set.
    address: Option<ServerAddress>,
    /// The address of the port. It can stand for all addresses.
    port: SocketAddr,
    refusals: Mutex<Refusals>,
    /// One change of the list at a time.
    change: tokio::sync::Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The clock of the pairings.
fn now() -> tokio::time::Instant {
    tokio::time::Instant::now()
}

fn since_1970() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs())
}

/// The service with its sockets open.
pub struct Service {
    port: TcpListener,
    socket: Listener,
    shared: Arc<Shared>,
}

/// TLS with this key. While a pairing is open, a key that is not known gets its
/// answer after the handshake (C11).
fn server_with(pair: &KeyPair, shared: Weak<Shared>) -> Server {
    let admit = move |key: PublicKey| {
        shared.upgrade().is_some_and(|shared| {
            let state = lock(&shared.state);
            state.list.by_key(key).is_some() || state.pairings.any(now())
        })
    };
    Server::new(pair, Arc::new(admit))
}

impl Service {
    /// Reads key and list, and opens the sockets. The first start makes the key.
    pub fn open(options: &Options, accounts: impl Accounts) -> Result<Self, StartError> {
        check_folder(&options.state)?;
        let list = List::load(&options.state)?;
        let pair = KeyPair::load_or_create(&options.state.join(KEY))?;
        // Before the socket for the accounts: a second service fails here and
        // does not take the socket of the first one away.
        let port = listen(options.listen).map_err(StartError::Port)?;
        let local = port.local_addr().map_err(StartError::Port)?;
        let address = options.address.as_deref();
        let address = address
            .map(|text| ServerAddress::read(text, local.port()))
            .transpose()?;
        let socket = Listener::bind(&options.run)?;
        let shared = Arc::new_cyclic(|shared| Shared {
            state: Mutex::new(State {
                key: pair.public(),
                server: server_with(&pair, shared.clone()),
                list: Arc::new(list),
                daemons: HashMap::new(),
                live: HashMap::new(),
                callers: HashMap::new(),
                pairings: Pairings::default(),
                unsaved: false,
                next: 0,
            }),
            gate: Mutex::default(),
            accounts: Box::new(accounts),
            folder: options.state.clone(),
            build: options.build.clone(),
            address,
            port: local,
            refusals: Mutex::default(),
            change: tokio::sync::Mutex::new(()),
        });
        Ok(Self {
            port,
            socket,
            shared,
        })
    }

    pub fn address(&self) -> io::Result<SocketAddr> {
        self.port.local_addr()
    }

    pub fn key(&self) -> PublicKey {
        lock(&self.shared.state).key
    }

    /// Serves both sockets. It ends only when it is dropped, and all
    /// connections with it.
    pub async fn run(self) {
        let Self {
            port,
            socket,
            shared,
        } = self;
        tokio::join!(
            clients(port, shared.clone()),
            callers(socket, shared.clone()),
            keep_house(shared)
        );
    }
}

fn listen(listen: Listen) -> io::Result<TcpListener> {
    let bind = |address: SocketAddr, both: bool| {
        let socket = match address {
            SocketAddr::V4(_) => TcpSocket::new_v4()?,
            SocketAddr::V6(_) => TcpSocket::new_v6()?,
        };
        socket.set_reuseaddr(true)?;
        if both {
            // The system may have another default (net.ipv6.bindv6only).
            set_ipv6_v6only(&socket, false)?;
        }
        socket.bind(address)?;
        socket.listen(1024)
    };
    match listen {
        Listen::Address(address) => bind(address, false),
        // One socket for both families, where the machine has IPv6.
        Listen::Port(port) => match bind((Ipv6Addr::UNSPECIFIED, port).into(), true) {
            Err(e) if e.kind() != io::ErrorKind::AddrInUse => {
                bind((Ipv4Addr::UNSPECIFIED, port).into(), false)
            }
            result => result,
        },
    }
}

/// The address of the interface with the default route. Nothing is sent: a UDP
/// socket that connects only picks its route.
fn outgoing_address() -> Option<IpAddr> {
    let pick = |own: IpAddr, far: IpAddr| {
        let socket = UdpSocket::bind((own, 0)).ok()?;
        socket.connect((far, 9)).ok()?;
        let address = socket.local_addr().ok()?.ip();
        (!address.is_loopback() && !address.is_unspecified()).then_some(address)
    };
    // Addresses for documentation, which no machine has.
    let v4 = Ipv4Addr::new(192, 0, 2, 1);
    let v6 = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);
    pick(Ipv4Addr::UNSPECIFIED.into(), v4.into())
        .or_else(|| pick(Ipv6Addr::UNSPECIFIED.into(), v6.into()))
}

/// Writes the refusals that nobody else writes, and the times of the last
/// connections.
async fn keep_house(shared: Arc<Shared>) {
    let mut turns = interval(limits::SAVE_TIMES);
    turns.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        turns.tick().await;
        for line in lock(&shared.refusals).due(Instant::now()) {
            log!("{line}");
        }
        shared.save_times().await;
    }
}

/// Too many open files, for example. The next try is not at once.
async fn accept_failed(error: &io::Error) {
    log!("cannot take a connection: {error}");
    tokio::time::sleep(Duration::from_millis(100)).await;
}

// ---- The network ---------------------------------------------------------

async fn clients(port: TcpListener, shared: Arc<Shared>) {
    let mut tasks = JoinSet::new();
    loop {
        let (stream, address) = match port.accept().await {
            Ok(new) => new,
            Err(error) => {
                accept_failed(&error).await;
                continue;
            }
        };
        while tasks.try_join_next().is_some() {}
        let (closer, closed) = oneshot::channel();
        let source = Source::from(address.ip());
        let Some(number) = lock(&shared.gate).enter(source, closer, Instant::now()) else {
            continue;
        };
        let place = Place {
            shared: shared.clone(),
            number,
        };
        let (server, key) = {
            let state = lock(&shared.state);
            (state.server.clone(), state.key)
        };
        tasks.spawn(client(stream, address, (server, key), place, closed));
    }
}

/// A place in the [`Gate`].
struct Place {
    shared: Arc<Shared>,
    number: u64,
}

impl Place {
    /// `false` when the connection had to make room for another one.
    fn leave(&self) -> bool {
        lock(&self.shared.gate).leave(self.number)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.leave();
    }
}

async fn client(
    stream: TcpStream,
    address: SocketAddr,
    (server, own_key): (Server, PublicKey),
    place: Place,
    mut closed: oneshot::Receiver<()>,
) {
    let _ = tls::tune(&stream);
    let greeted = tokio::select! {
        biased;
        _ = &mut closed => return,
        greeted = server.accept(stream) => greeted,
    };
    let shared = place.shared.clone();
    let greeted = match greeted {
        Ok(greeted) => greeted,
        Err(error) => {
            // Who is not known gets nothing but the end of the handshake (C10).
            if matches!(error, TlsError::UnknownClient) {
                shared.refused(address, Why::UnknownKey);
            }
            return;
        }
    };
    let known = lock(&shared.state).list.by_key(greeted.key).cloned();
    let Some(known) = known else {
        return stranger(greeted, address, place, closed).await;
    };
    if !place.leave() {
        return;
    }
    let answer = match greeted.purpose {
        Purpose::Connect => match shared.hand_over(greeted.key, own_key, address).await {
            Ok(up) => return up.run(greeted.stream).await,
            Err(answer) => answer,
        },
        // A key pairs one time (A8). Its message is not needed for that.
        Purpose::Pair => {
            shared.refused_client(&known, address, "it is paired already");
            Answer::PairedAlready
        }
        Purpose::Other(_) => {
            shared.refused_known(&known, address, Why::UnknownPurpose);
            Answer::UnknownPurpose
        }
    };
    refuse(greeted.stream, answer).await;
}

/// A client whose key is not known, while a pairing is open (C11). It keeps its
/// place among the unknown connections until it has shown a code that is valid.
async fn stranger(
    greeted: Greeted<TcpStream>,
    address: SocketAddr,
    place: Place,
    mut closed: oneshot::Receiver<()>,
) {
    let Greeted {
        mut stream,
        key,
        purpose,
    } = greeted;
    let shared = place.shared.clone();
    let answer = match purpose {
        Purpose::Connect => {
            shared.refused(address, Why::UnknownKey);
            Answer::UnknownKey
        }
        Purpose::Other(_) => {
            shared.refused(address, Why::UnknownPurpose);
            Answer::UnknownPurpose
        }
        Purpose::Pair => {
            let message = timeout(limits::PAIRING_MESSAGE, PairingMessage::read(&mut stream));
            let message = tokio::select! {
                biased;
                _ = &mut closed => return,
                message = message => message,
            };
            let Ok(Ok(message)) = message else { return };
            let open = |message: &PairingMessage| {
                let state = lock(&shared.state);
                state.pairings.find(message.code.hash(), now()).is_some()
            };
            if let Some(message) = message.filter(open) {
                if !place.leave() {
                    return;
                }
                let bytes = match shared.complete(key, message, address).await {
                    Ok(answer) => [vec![Answer::Yes.byte()], answer.encode()].concat(),
                    Err(answer) => vec![answer.byte()],
                };
                return last_words(stream, &bytes).await;
            }
            shared.refused(address, Why::BadCode);
            Answer::BadCode
        }
    };
    tokio::select! {
        biased;
        _ = closed => {}
        () = refuse(stream, answer) => {}
    }
}

async fn refuse(stream: ServerStream<TcpStream>, answer: Answer) {
    last_words(stream, &[answer.byte()]).await;
}

/// Sends the bytes and waits until the client has closed the connection, so
/// that a close with unread data does not throw them away.
async fn last_words(mut stream: ServerStream<TcpStream>, bytes: &[u8]) {
    let _ = timeout(limits::REFUSAL, async {
        stream.write_all(bytes).await?;
        stream.shutdown().await?;
        let mut rest = [0; 1024];
        while stream.read(&mut rest).await? > 0 {}
        io::Result::Ok(())
    })
    .await;
}

/// A connection that its link daemon has got.
struct Up {
    shared: Arc<Shared>,
    number: ClientNumber,
    id: u64,
    daemon: UnixStream,
    cut: oneshot::Receiver<()>,
}

impl Up {
    async fn run(self, mut stream: ServerStream<TcpStream>) {
        let _entry = Entry {
            shared: self.shared,
            number: self.number,
            id: self.id,
        };
        let mut cut = self.cut;
        // One byte always fits into the socket of a new connection.
        let answer = async {
            stream.write_all(&[Answer::Yes.byte()]).await?;
            stream.flush().await
        };
        let sent = tokio::select! {
            _ = &mut cut => return,
            sent = answer => sent,
        };
        if sent.is_ok() {
            relay(stream, self.daemon, cut).await;
        }
    }
}

/// Takes the connection out of the live ones, unless a newer one of the same
/// client is there.
struct Entry {
    shared: Arc<Shared>,
    number: ClientNumber,
    id: u64,
}

impl Drop for Entry {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        if state
            .live
            .get(&self.number)
            .is_some_and(|l| l.id == self.id)
        {
            state.live.remove(&self.number);
        }
    }
}

impl Shared {
    /// Gives a connection of this key to the link daemon of its account, and
    /// ends the one that the client had before (W3). `own_key` is the key of the
    /// server that the client has seen.
    async fn hand_over(
        self: &Arc<Self>,
        key: PublicKey,
        own_key: PublicKey,
        address: SocketAddr,
    ) -> Result<Up, Answer> {
        let list = lock(&self.state).list.clone();
        let client = list.by_key(key).ok_or(Answer::UnknownKey)?;
        let account = list.account(client.account).ok_or(Answer::UnknownKey)?;
        let who = Who(client, &account.name, address);
        match self.is_still(account).await {
            Ok(true) => {}
            Ok(false) => {
                log!("refused: {who}: the account is another one now");
                return Err(Answer::UnknownKey);
            }
            Err(error) => {
                log!("refused: {who}: cannot look up the account: {error}");
                return Err(Answer::TooMany);
            }
        }
        let (near, far) = socket_pair().map_err(|error| {
            log!("refused: {who}: no socket: {error}");
            Answer::TooMany
        })?;
        let message = FromService::Connection {
            client: ClientName {
                number: client.number,
                name: client.name.clone(),
            },
        };
        let (closer, cut) = oneshot::channel();

        let mut state = lock(&self.state);
        if state.key != own_key {
            // The next try of the client shows it the new key.
            log!("refused: {who}: the server has got a new key just now");
            return Err(Answer::TooMany);
        }
        // The list may have changed since the handshake.
        if state.list.by_key(key) != Some(client)
            || state.list.account(account.uid) != Some(account)
        {
            drop(state);
            self.refused(address, Why::UnknownKey);
            return Err(Answer::UnknownKey);
        }
        let Some(daemon) = state.daemons.get(&account.uid) else {
            drop(state);
            self.refused_known(client, address, Why::NoLinkDaemon);
            return Err(Answer::NoLinkDaemon);
        };
        if let Err(error) = daemon.packets.try_send(&message, Some(far.as_fd())) {
            log!("refused: {who}: its link daemon does not take it: {error}");
            // It has not taken the ones before, or it is just going away.
            let full = error.kind() == io::ErrorKind::WouldBlock
                || error.raw_os_error() == Some(Errno::TOOMANYREFS.raw_os_error());
            return Err(if full {
                Answer::TooMany
            } else {
                Answer::NoLinkDaemon
            });
        }
        let id = state.id();
        let live = Live {
            id,
            client: client.clone(),
            _cut: closer,
        };
        state.live.insert(client.number, live);
        let last = LastConnection {
            time: since_1970(),
            address: address.ip().to_canonical(),
        };
        let times = &mut Arc::make_mut(&mut state.list).times;
        times.entry(client.number).or_default().last = Some(last);
        state.unsaved = true;
        drop(state);
        log!("connected: {who}");
        Ok(Up {
            shared: self.clone(),
            number: client.number,
            id,
            daemon: near,
            cut,
        })
    }

    /// Counts a refusal, and gives its line when it is time for one.
    fn count(&self, address: SocketAddr, why: Why) -> Option<Line> {
        let source = Source::from(address.ip());
        lock(&self.refusals).note(source, why, Instant::now())
    }

    /// Counts a stranger that is refused, for the log.
    fn refused(&self, address: SocketAddr, why: Why) {
        if let Some(line) = self.count(address, why) {
            log!("{line}");
        }
    }

    /// The same for a client that is paired. It can come again and again too.
    fn refused_known(&self, client: &Client, address: SocketAddr, why: Why) {
        if let Some(line) = self.count(address, why) {
            let list = lock(&self.state).list.clone();
            let account = list.account(client.account);
            let account = account.map_or("", |account| &account.name);
            log!("{line}: {}", Who(client, account, address));
        }
    }

    fn refused_client(&self, client: &Client, address: SocketAddr, why: &str) {
        let list = lock(&self.state).list.clone();
        let account = list.account(client.account);
        let account = account.map_or("", |account| &account.name);
        log!("refused: {}: {why}", Who(client, account, address));
    }

    /// Uses the code of a pairing up, writes the client to disk, and then gives
    /// the answer for it (A4).
    async fn complete(
        self: &Arc<Self>,
        key: PublicKey,
        message: PairingMessage,
        address: SocketAddr,
    ) -> Result<PairingAnswer, Answer> {
        let _one = self.change.lock().await;
        let from = address.ip().to_canonical();
        let (pairing, mut list) = {
            let mut state = lock(&self.state);
            let list = List::clone(&state.list);
            // The same key on two connections at once.
            if list.by_key(key).is_some() {
                log!("refused: a key that is paired already, from {from}");
                return Err(Answer::PairedAlready);
            }
            let code = message.code.hash();
            // Since the first look at it the code can have been used, or its
            // time can be over.
            let Some(found) = state.pairings.find(code, now()) else {
                drop(state);
                self.refused(address, Why::BadCode);
                return Err(Answer::BadCode);
            };
            let account = &found.account;
            let clients = list.clients_of(Some(account.uid)).count();
            if found.replace.is_none() && clients >= limits::CLIENTS {
                // The code stays valid, so that the same command works when the
                // user has removed a client.
                log!(
                    "refused: pairing for account {}, from {from}: it has too many clients",
                    printable(&account.name)
                );
                return Err(Answer::TooManyClients);
            }
            let taken = state.pairings.take(code, now());
            (taken.ok_or(Answer::BadCode)?, list)
        };

        let number = match pairing.replace {
            Some(number) => Ok(number),
            None => key::random().map(ClientNumber),
        };
        let account = pairing.account.clone();
        let result = async {
            let client = Client {
                number: number.map_err(|e| e.to_string())?,
                name: message.name,
                account: account.uid,
                key,
            };
            list.clients.retain(|old| old.number != client.number);
            list.clients.push(client.clone());
            list.times.insert(
                client.number,
                Times {
                    paired: Some(since_1970()),
                    last: None,
                },
            );
            self.commit(list).await.map(|()| client)
        };
        match result.await {
            Ok(client) => {
                let who = Who(&client, &account.name, address);
                let new = match pairing.replace {
                    Some(_) => ", with a new key for this client",
                    None => "",
                };
                log!("paired: {who}{new}");
                pairing.end(Ok(ClientName {
                    number: client.number,
                    name: client.name,
                }));
                Ok(PairingAnswer {
                    number: client.number,
                    account: account.name,
                    server: own_name(),
                })
            }
            Err(error) => {
                let name = printable(&account.name);
                log!("refused: pairing for account {name}, from {from}: {error}");
                pairing.end(Err(PairingEnd::Failed));
                // The code is used up, and so is what this answer says.
                Err(Answer::BadCode)
            }
        }
    }

    /// Writes a new list and makes it hold: on disk first (K3). The caller has
    /// the lock `change`.
    async fn commit(self: &Arc<Self>, list: List) -> Result<(), String> {
        let folder = self.folder.clone();
        let list = spawn_blocking(move || list.save(&folder).map(|()| list))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        lock(&self.state).adopt(list);
        Ok(())
    }

    /// The same for a list that takes a right away. It holds at once, also when
    /// the disk does not take it: else a client that fills the disk could not be
    /// removed (K5). Then the write is tried again each minute. The caller has
    /// the lock `change`.
    async fn take_away(self: &Arc<Self>, list: List) -> Result<(), FromService> {
        let Err(error) = self.commit(list.clone()).await else {
            return Ok(());
        };
        {
            let mut state = lock(&self.state);
            state.adopt(list);
            state.unsaved = true;
        }
        log!("cannot write the list, so what was removed is back after a restart: {error}");
        let text = format!(
            "It has no access any more, but this is not on disk: {error}. The port service tries \
             it again each minute. If it is started again before that works, the access is back"
        );
        Err(refusal(Refusal::Failed, text))
    }

    /// The times of the last connections do not go to disk with each
    /// connection, else a client could keep the disk busy.
    async fn save_times(self: &Arc<Self>) {
        let _one = self.change.lock().await;
        let list = {
            let mut state = lock(&self.state);
            if !std::mem::take(&mut state.unsaved) {
                return;
            }
            state.list.clone()
        };
        let folder = self.folder.clone();
        let saved = spawn_blocking(move || list.save(&folder)).await;
        let error = match saved {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error.to_string(),
            Err(error) => error.to_string(),
        };
        log!("cannot write the list of clients: {error}");
        lock(&self.state).unsaved = true;
    }

    /// The address for the command of a pairing (A10).
    fn public_address(&self) -> Option<ServerAddress> {
        if let Some(address) = &self.address {
            return Some(address.clone());
        }
        let own = Some(self.port.ip()).filter(|ip| !ip.is_unspecified());
        let ip = own.or_else(outgoing_address)?;
        Some((ip, self.port.port()).into())
    }

    /// Whether uid and name belong to one account of the machine still (U3).
    async fn is_still(self: &Arc<Self>, account: &Account) -> io::Result<bool> {
        let uid = account.uid;
        let name = self.look_up(move |accounts| accounts.name(uid)).await?;
        Ok(name.as_ref() == Some(&account.name))
    }

    async fn look_up<T: Send + 'static>(
        self: &Arc<Self>,
        ask: impl FnOnce(&dyn Accounts) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let shared = self.clone();
        spawn_blocking(move || ask(&*shared.accounts)).await?
    }
}

/// The name of this machine.
fn own_name() -> String {
    nix::sys::utsname::uname().map_or_else(
        |_| String::new(),
        |system| system.nodename().to_string_lossy().into_owned(),
    )
}

fn socket_pair() -> io::Result<(UnixStream, std::os::unix::net::UnixStream)> {
    let (near, far) = std::os::unix::net::UnixStream::pair()?;
    for end in [&near, &far] {
        set_socket_send_buffer_size(end, limits::RELAY)?;
        end.set_nonblocking(true)?;
    }
    Ok((UnixStream::from_std(near)?, far))
}

/// The name of a client between quotes. A quote in it must not look like the end
/// of the name, with a false address behind it.
fn in_quotes(name: &str) -> String {
    printable(name).replace('\\', r"\\").replace('"', "\\\"")
}

/// A client in the log.
struct Who<'a>(&'a Client, &'a str, SocketAddr);

impl std::fmt::Display for Who<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Who(client, account, address) = self;
        write!(
            f,
            "account {}, client {} \"{}\", from {}",
            printable(account),
            client.number,
            in_quotes(&client.name),
            address.ip().to_canonical()
        )
    }
}

// ---- The accounts --------------------------------------------------------

async fn callers(socket: Listener, shared: Arc<Shared>) {
    let mut tasks = JoinSet::new();
    loop {
        let packets = match socket.accept().await {
            Ok(packets) => packets,
            Err(error) => {
                accept_failed(&error).await;
                continue;
            }
        };
        while tasks.try_join_next().is_some() {}
        let Ok(uid) = shared.accounts.caller(packets.as_fd()) else {
            continue;
        };
        // Only root and allowed accounts get a task and a place. So an account
        // that is not allowed can use up nothing here, also not with the many
        // uids that a user can have.
        let account = lock(&shared.state).list.account(uid).cloned();
        if uid != 0 && account.is_none() {
            let _ = packets.try_send(&not_allowed(), None);
            continue;
        }
        let Some(turn) = Turn::take(&shared, uid) else {
            let text = "This account has too many connections to the port service";
            let _ = packets.try_send(&refusal(Refusal::TooMany, text), None);
            continue;
        };
        tasks.spawn(caller(Arc::new(packets), account, turn));
    }
}

fn refusal(code: Refusal, text: impl Into<String>) -> FromService {
    FromService::Refused {
        code,
        text: text.into(),
    }
}

fn not_allowed() -> FromService {
    refusal(
        Refusal::NotAllowed,
        "This account may not use server mode. An administrator allows it with: \
         vmlab server allow <user>",
    )
}

/// One of the connections that an account may have to the socket (U6).
struct Turn {
    shared: Arc<Shared>,
    uid: u32,
}

impl Turn {
    fn take(shared: &Arc<Shared>, uid: u32) -> Option<Self> {
        let mut state = lock(&shared.state);
        let count = state.callers.entry(uid).or_insert(0);
        if *count >= limits::ACCOUNT_CONNECTIONS {
            return None;
        }
        *count += 1;
        Some(Self {
            shared: shared.clone(),
            uid,
        })
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        if let Some(count) = state.callers.get_mut(&self.uid) {
            *count -= 1;
            if *count == 0 {
                state.callers.remove(&self.uid);
            }
        }
    }
}

/// Serves one caller. `account` is `None` for root alone.
async fn caller(packets: Arc<Packets>, account: Option<Account>, turn: Turn) {
    if let Err(answer) = serve(&packets, account, &turn.shared).await {
        // The place of the caller must not wait for one that does not read.
        let _ = packets.try_send(&answer, None);
    }
}

async fn serve(
    packets: &Arc<Packets>,
    account: Option<Account>,
    shared: &Arc<Shared>,
) -> Result<(), FromService> {
    let failed = |error: io::Error| refusal(Refusal::Failed, format!("It failed: {error}"));
    if let Some(account) = &account
        && !shared.is_still(account).await.map_err(failed)?
    {
        return Err(not_allowed());
    }
    let welcome = FromService::Welcome {
        lowest: LOWEST_VERSION,
        highest: HIGHEST_VERSION,
        build: shared.build.clone(),
    };
    packets.try_send(&welcome, None).map_err(failed)?;
    let request: Request = match timeout(FIRST_PACKET, packets.receive()).await {
        Ok(Ok(Some(request))) => request,
        // Gone, or without a request in time.
        Ok(Ok(None)) | Err(_) => return Ok(()),
        Ok(Err(_)) => {
            let text = "The port service does not understand this vmlab";
            return Err(refusal(Refusal::BadRequest, text));
        }
    };
    if !(LOWEST_VERSION..=HIGHEST_VERSION).contains(&request.version) {
        let text = "This vmlab and the port service have no version in common";
        return Err(refusal(Refusal::Version, text));
    }
    match (request.want, account) {
        (Want::Register, Some(account)) => register(packets, account, shared).await,
        (Want::Register | Want::Pair { .. } | Want::CancelPairing, None) => {
            let text = "root cannot use server mode. Use your own account";
            Err(refusal(Refusal::NotAllowed, text))
        }
        (Want::Allow { user }, None) => {
            let answer = shared.allow(&user).await?;
            packets.try_send(&answer, None).map_err(failed)
        }
        (Want::Disallow { user }, None) => {
            let answer = shared.disallow(&user).await?;
            packets.try_send(&answer, None).map_err(failed)
        }
        (Want::Allow { .. } | Want::Disallow { .. }, Some(_)) => {
            let text = "Only an administrator can allow or disallow an account. Run it as root";
            Err(refusal(Refusal::NotRoot, text))
        }
        (Want::NewKey, None) => {
            let answer = shared.new_key().await?;
            packets.try_send(&answer, None).map_err(failed)
        }
        (Want::NewKey, Some(_)) => {
            let text = "Only an administrator can give the server a new key. Run it as root";
            Err(refusal(Refusal::NotRoot, text))
        }
        (Want::Pair { replace }, Some(account)) => pair(packets, account, replace, shared).await,
        (Want::CancelPairing, Some(account)) => {
            let mut state = lock(&shared.state);
            let why = PairingEnd::Cancelled;
            let open = state.pairings.stop(account.uid, why, now());
            drop(state);
            if open {
                log!("pairing cancelled: account {}", printable(&account.name));
            }
            packets
                .try_send(&FromService::Cancelled { open }, None)
                .map_err(failed)
        }
        // Root has no clients of its own, and manages those of all accounts.
        (Want::Clients, account) => {
            let clients: Vec<ClientInfo> = {
                let state = lock(&shared.state);
                let clients = state.list.clients_of(account.map(|account| account.uid));
                clients.map(|client| state.info(client)).collect()
            };
            let send = async {
                for client in clients {
                    packets.send(&FromService::Listed(Box::new(client))).await?;
                }
                packets.send(&FromService::End).await
            };
            // One that does not read must not keep its place.
            timeout(FIRST_PACKET, send)
                .await
                .unwrap_or(Ok(()))
                .map_err(failed)
        }
        (Want::Remove { client }, account) => {
            let answer = shared.remove(&client, account.as_ref()).await?;
            packets.try_send(&answer, None).map_err(failed)
        }
    }
}

/// Opens a pairing for the account of the caller, and tells the caller how it
/// ends. It stays open when the caller goes away (A7).
async fn pair(
    packets: &Arc<Packets>,
    account: Account,
    replace: Option<String>,
    shared: &Arc<Shared>,
) -> Result<(), FromService> {
    let failed = |error: io::Error| refusal(Refusal::Failed, format!("It failed: {error}"));
    let address = shared.public_address().ok_or_else(|| {
        let text = "This machine has no address with a default route. An administrator gives the \
                    port service the address for clients with --address";
        refusal(Refusal::Failed, text)
    })?;
    let code = Code::new().map_err(|error| refusal(Refusal::Failed, error.to_string()))?;
    let hash = code.hash();
    let name = printable(&account.name);
    let start = now();
    let (mut end, replaced, own_key) = {
        let mut state = lock(&shared.state);
        // The list may have changed since the caller came.
        if state.list.account(account.uid) != Some(&account) {
            return Err(not_allowed());
        }
        let replace = replace
            .map(|text| find(&state.list, &text, Some(&account)).map(|client| client.number))
            .transpose()?;
        let (end, replaced) = state.pairings.open(hash, account, replace, start);
        (end, replaced, state.key)
    };
    log!("pairing open: account {name}");
    let offer = Offer {
        address,
        key: own_key.fingerprint(),
        code,
        seconds: limits::PAIRING.as_secs(),
        replaced,
    };
    packets
        .try_send(&FromService::Pairing(offer), None)
        .map_err(failed)?;
    let result = tokio::select! {
        biased;
        end = &mut end => end,
        () = sleep_until(start + limits::PAIRING) => {
            if lock(&shared.state).pairings.expire(hash, now()) {
                log!("pairing over: account {name}: no client came in time");
                Ok(Err(PairingEnd::Expired))
            } else {
                // A client came at the last moment.
                end.await
            }
        }
        // The caller has nothing more to say. It has gone.
        _ = packets.receive::<serde::de::IgnoredAny>() => return Ok(()),
    };
    let answer = match result {
        Ok(Ok(client)) => FromService::Paired { client },
        Ok(Err(why)) => FromService::PairingEnded { why },
        Err(_) => FromService::PairingEnded {
            why: PairingEnd::Failed,
        },
    };
    packets.try_send(&answer, None).map_err(failed)
}

/// The client that a caller names. Root sees all accounts, and an account only
/// its own clients: the answer does not tell if another one has such a client.
fn find<'a>(
    list: &'a List,
    text: &str,
    account: Option<&Account>,
) -> Result<&'a Client, FromService> {
    // An answer has a limit, and no name is longer than this.
    let shown = printable(&text[..text.floor_char_boundary(vmlab_link::limits::CLIENT_NAME)]);
    let found = list.find(text, account.map(|account| account.uid));
    found.map_err(|why| {
        let text = match (why, account) {
            (NoClient::Unknown, Some(_)) => {
                format!("This account has no client \"{shown}\". See: vmlab server clients")
            }
            (NoClient::Unknown, None) => {
                format!("There is no client \"{shown}\". See: vmlab server clients")
            }
            (NoClient::Many(numbers), _) => format!(
                "{} clients have the name \"{shown}\". Give the number of one: vmlab server \
                 clients shows them",
                numbers.len()
            ),
        };
        refusal(Refusal::Failed, text)
    })
}

/// Makes the caller the link daemon of its account until it goes away.
async fn register(
    packets: &Arc<Packets>,
    account: Account,
    shared: &Arc<Shared>,
) -> Result<(), FromService> {
    let failed = |error: io::Error| refusal(Refusal::Failed, format!("It failed: {error}"));
    set_socket_send_buffer_size(packets, limits::HAND_OVER).map_err(|e| failed(e.into()))?;
    let (closer, cut) = oneshot::channel();
    let uid = account.uid;
    let name = printable(&account.name);
    let place = {
        let mut state = lock(&shared.state);
        // The list may have changed since the caller came.
        if state.list.account(uid) != Some(&account) {
            return Err(not_allowed());
        }
        if state.daemons.contains_key(&uid) {
            let text = "The link daemon of this account runs already";
            return Err(refusal(Refusal::Registered, text));
        }
        let answer = FromService::Registered {
            account: account.name.clone(),
        };
        // Under the lock, so that no connection comes before it.
        packets.try_send(&answer, None).map_err(failed)?;
        let id = state.id();
        let daemon = Daemon {
            id,
            account,
            packets: packets.clone(),
            _cut: closer,
        };
        state.daemons.insert(uid, daemon);
        Registered {
            shared: shared.clone(),
            uid,
            id,
        }
    };
    log!("link daemon registered: account {name}");
    // It has nothing more to say. A packet or the end of the socket ends its
    // place, and the connections that it has stay up.
    tokio::select! {
        _ = cut => {}
        _ = packets.receive::<serde::de::IgnoredAny>() => {}
    }
    drop(place);
    log!("link daemon gone: account {name}");
    Ok(())
}

/// Takes the link daemon out of the list, unless another one is there.
struct Registered {
    shared: Arc<Shared>,
    uid: u32,
    id: u64,
}

impl Drop for Registered {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        if state
            .daemons
            .get(&self.uid)
            .is_some_and(|d| d.id == self.id)
        {
            state.daemons.remove(&self.uid);
        }
    }
}

impl Shared {
    /// Allows an account (U2). The caller is root.
    async fn allow(self: &Arc<Self>, user: &str) -> Result<FromService, FromService> {
        let failed = |error: io::Error| refusal(Refusal::Failed, format!("It failed: {error}"));
        let wanted = user.to_owned();
        let found = self
            .look_up(move |accounts| {
                let Some(uid) = accounts.uid(&wanted)? else {
                    return Ok(None);
                };
                // The name that the system gives for the uid is the one that is
                // compared later.
                Ok(accounts.name(uid)?.map(|name| Account { uid, name }))
            })
            .await
            .map_err(failed)?;
        let Some(account) = found else {
            let text = format!("This machine has no account \"{}\"", printable(user));
            return Err(refusal(Refusal::Failed, text));
        };
        if account.uid == 0 || account.uid == nix::unistd::geteuid().as_raw() {
            let text = format!("{} cannot use server mode", printable(&account.name));
            return Err(refusal(Refusal::Failed, text));
        }
        let answer = FromService::Allowed {
            account: account.name.clone(),
            uid: account.uid,
        };

        let _one = self.change.lock().await;
        let mut list = List::clone(&lock(&self.state).list);
        if list.allow(account.clone()) {
            let done = self.commit(list).await;
            done.map_err(|error| refusal(Refusal::Failed, error))?;
            log!(
                "allowed: account {}, uid {}",
                printable(&account.name),
                account.uid
            );
        }
        Ok(answer)
    }

    /// Takes the right of an account back, with all of its clients (K9). The
    /// caller is root. The account need not exist any more.
    async fn disallow(self: &Arc<Self>, user: &str) -> Result<FromService, FromService> {
        let _one = self.change.lock().await;
        let mut list = List::clone(&lock(&self.state).list);
        let account = list.accounts.iter().find(|account| account.name == user);
        let Some(account) = account.cloned() else {
            let shown = printable(&user[..user.floor_char_boundary(256)]);
            let text = format!("The account \"{shown}\" is not allowed to use server mode");
            return Err(refusal(Refusal::Failed, text));
        };
        let clients = list.clients_of(Some(account.uid)).count();
        list.disallow(account.uid);
        self.take_away(list).await?;
        log!(
            "disallowed: account {}, uid {}",
            printable(&account.name),
            account.uid
        );
        Ok(FromService::Disallowed {
            account: account.name,
            uid: account.uid,
            clients,
        })
    }

    /// Gives the server a new key, on disk first. All connections and pairings
    /// end, and the clients stay in the list, so that `pair --replace` keeps
    /// their labs. The caller is root.
    async fn new_key(self: &Arc<Self>) -> Result<FromService, FromService> {
        let _one = self.change.lock().await;
        let path = self.folder.join(KEY);
        let pair = spawn_blocking(move || KeyPair::replace(&path))
            .await
            .map_err(|error| refusal(Refusal::Failed, error.to_string()))?
            .map_err(|error| refusal(Refusal::Failed, error.to_string()))?;
        let mut state = lock(&self.state);
        state.key = pair.public();
        state.server = server_with(&pair, Arc::downgrade(self));
        state.live.clear();
        state.pairings.stop_all(PairingEnd::Failed);
        let key = pair.public().fingerprint();
        log!("the server has a new key: {key}. All connections and pairings have ended");
        Ok(FromService::NewKey {
            key,
            clients: state.list.clients.len(),
        })
    }

    /// Removes a client (K5). `account` is `None` for root.
    async fn remove(
        self: &Arc<Self>,
        text: &str,
        account: Option<&Account>,
    ) -> Result<FromService, FromService> {
        let _one = self.change.lock().await;
        let (mut list, client) = {
            let state = lock(&self.state);
            let client = find(&state.list, text, account)?;
            (List::clone(&state.list), state.info(client))
        };
        list.remove(client.number);
        self.take_away(list).await?;
        Ok(FromService::Removed(Box::new(client)))
    }
}
