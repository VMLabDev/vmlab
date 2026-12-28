//! Both sockets of the port service: the network port with TLS, and the one for
//! the accounts of this machine (sections 2.2 and 3 of the design).

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsFd as _, BorrowedFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::net::sockopt::set_socket_send_buffer_size;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UnixStream};
use tokio::sync::oneshot;
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;
use vmlab_link::accounts::{
    self, ClientName, ClientNumber, FIRST_PACKET, FromService, HIGHEST_VERSION, LOWEST_VERSION,
    ListenError, Listener, Packets, Refusal, Request, Want,
};
use vmlab_link::hello::{Answer, Purpose};
use vmlab_link::key::{KeyError, KeyPair, PublicKey};
use vmlab_link::mux::printable;
use vmlab_link::tls::{self, Server, ServerStream};

use crate::gate::{Gate, Source};
use crate::limits;
use crate::list::{Account, Client, List, ListError, check_folder};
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
    list: Arc<List>,
    /// The link daemons, by the uid of their account.
    daemons: HashMap<u32, Daemon>,
    /// The connections that are up, by client.
    live: HashMap<ClientNumber, Live>,
    /// Connections to the socket for the accounts, by uid.
    callers: HashMap<u32, usize>,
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
    fn adopt(&mut self, list: List) {
        self.daemons
            .retain(|uid, daemon| list.account(*uid) == Some(&daemon.account));
        self.live
            .retain(|_, live| list.by_key(live.client.key) == Some(&live.client));
        self.list = Arc::new(list);
    }
}

struct Shared {
    state: Mutex<State>,
    gate: Mutex<Gate<oneshot::Sender<()>>>,
    accounts: Box<dyn Accounts>,
    folder: PathBuf,
    build: String,
    /// One change of the list at a time.
    change: tokio::sync::Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The service with its sockets open.
pub struct Service {
    port: TcpListener,
    socket: Listener,
    server: Server,
    key: PublicKey,
    shared: Arc<Shared>,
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
        let socket = Listener::bind(&options.run)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                list: Arc::new(list),
                daemons: HashMap::new(),
                live: HashMap::new(),
                callers: HashMap::new(),
                next: 0,
            }),
            gate: Mutex::default(),
            accounts: Box::new(accounts),
            folder: options.state.clone(),
            build: options.build.clone(),
            change: tokio::sync::Mutex::new(()),
        });
        let known = shared.clone();
        let admit = move |key: PublicKey| lock(&known.state).list.by_key(key).is_some();
        Ok(Self {
            port,
            socket,
            server: Server::new(&pair, Arc::new(admit)),
            key: pair.public(),
            shared,
        })
    }

    pub fn address(&self) -> io::Result<SocketAddr> {
        self.port.local_addr()
    }

    pub fn key(&self) -> PublicKey {
        self.key
    }

    /// Serves both sockets. It ends only when it is dropped, and all
    /// connections with it.
    pub async fn run(self) {
        let Self {
            port,
            socket,
            server,
            shared,
            ..
        } = self;
        tokio::join!(
            clients(port, server, shared.clone()),
            callers(socket, shared)
        );
    }
}

fn listen(listen: Listen) -> io::Result<TcpListener> {
    let bind = |address: SocketAddr| {
        let socket = match address {
            SocketAddr::V4(_) => TcpSocket::new_v4()?,
            SocketAddr::V6(_) => TcpSocket::new_v6()?,
        };
        socket.set_reuseaddr(true)?;
        socket.bind(address)?;
        socket.listen(1024)
    };
    match listen {
        Listen::Address(address) => bind(address),
        // One socket for both families, where the machine has IPv6.
        Listen::Port(port) => match bind((Ipv6Addr::UNSPECIFIED, port).into()) {
            Err(e) if e.kind() != io::ErrorKind::AddrInUse => {
                bind((Ipv4Addr::UNSPECIFIED, port).into())
            }
            result => result,
        },
    }
}

/// Too many open files, for example. The next try is not at once.
async fn accept_failed(error: &io::Error) {
    log!("cannot take a connection: {error}");
    tokio::time::sleep(Duration::from_millis(100)).await;
}

// ---- The network ---------------------------------------------------------

async fn clients(port: TcpListener, server: Server, shared: Arc<Shared>) {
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
        tasks.spawn(client(stream, address, server.clone(), place, closed));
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
    server: Server,
    place: Place,
    closed: oneshot::Receiver<()>,
) {
    let _ = tls::tune(&stream);
    let greeted = tokio::select! {
        biased;
        _ = closed => return,
        greeted = server.accept(stream) => greeted,
    };
    // Who is not known gets nothing but the end of the handshake (C10).
    let Ok(greeted) = greeted else { return };
    if !place.leave() {
        return;
    }
    let shared = place.shared.clone();
    let answer = match greeted.purpose {
        Purpose::Connect => match shared.hand_over(greeted.key, address).await {
            Ok(up) => return up.run(greeted.stream).await,
            Err(answer) => answer,
        },
        // No pairing is open: this build cannot open one yet.
        Purpose::Pair => Answer::BadCode,
        Purpose::Other(_) => Answer::UnknownPurpose,
    };
    refuse(greeted.stream, answer).await;
}

/// Sends the answer and waits until the client has closed the connection, so
/// that a close with unread data does not throw the answer away.
async fn refuse(mut stream: ServerStream<TcpStream>, answer: Answer) {
    let _ = timeout(limits::REFUSAL, async {
        stream.write_all(&[answer.byte()]).await?;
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
    /// ends the one that the client had before (W3).
    async fn hand_over(
        self: &Arc<Self>,
        key: PublicKey,
        address: SocketAddr,
    ) -> Result<Up, Answer> {
        let list = lock(&self.state).list.clone();
        let client = list.by_key(key).ok_or(Answer::UnknownKey)?;
        let account = list.account(client.account).ok_or(Answer::UnknownKey)?;
        let who = Who(client, account, address);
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
        // The list may have changed since the handshake.
        if state.list.by_key(key) != Some(client)
            || state.list.account(account.uid) != Some(account)
        {
            return Err(Answer::UnknownKey);
        }
        let daemon = state
            .daemons
            .get(&account.uid)
            .ok_or(Answer::NoLinkDaemon)?;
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

fn socket_pair() -> io::Result<(UnixStream, std::os::unix::net::UnixStream)> {
    let (near, far) = std::os::unix::net::UnixStream::pair()?;
    for end in [&near, &far] {
        set_socket_send_buffer_size(end, limits::RELAY)?;
        end.set_nonblocking(true)?;
    }
    Ok((UnixStream::from_std(near)?, far))
}

/// A client in the log.
struct Who<'a>(&'a Client, &'a Account, SocketAddr);

impl std::fmt::Display for Who<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Who(client, account, address) = self;
        write!(
            f,
            "account {}, client {} \"{}\", from {}",
            printable(&account.name),
            client.number,
            printable(&client.name),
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
        (Want::Register, None) => {
            let text = "root cannot use server mode. Use your own account";
            Err(refusal(Refusal::NotAllowed, text))
        }
        (Want::Allow { user }, None) => {
            let answer = shared.allow(&user).await?;
            packets.try_send(&answer, None).map_err(failed)
        }
        (Want::Allow { .. }, Some(_)) => {
            let text = "Only an administrator can allow an account. Run it as root";
            Err(refusal(Refusal::NotRoot, text))
        }
    }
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
            let folder = self.folder.clone();
            // On disk before it holds and before it is confirmed (K3).
            let list = spawn_blocking(move || list.save(&folder).map(|()| list))
                .await
                .map_err(|e| failed(e.into()))?
                .map_err(|e| refusal(Refusal::Failed, e.to_string()))?;
            lock(&self.state).adopt(list);
            log!(
                "allowed: account {}, uid {}",
                printable(&account.name),
                account.uid
            );
        }
        Ok(answer)
    }
}
