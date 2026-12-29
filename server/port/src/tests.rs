//! The whole service with real sockets. Only the kernel's word on who a caller
//! is comes from the test, because one test program has one account.
//! `tests/server_accounts.rs` of vmlab does the same with real accounts.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::os::fd::BorrowedFd;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpSocket, TcpStream, UnixStream};
use tokio::time::timeout;
use vmlab_link::accounts::{
    Caller, ClientNumber, Event, FromService, Offer, Packets, PairingEnd, Refusal, Registration,
    SOCKET, Unavailable, Waiting, dial,
};
use vmlab_link::hello::{Answer, Purpose};
use vmlab_link::key::{KeyPair, PublicKey};
use vmlab_link::pairing::{Code, PairingAnswer, PairingMessage};
use vmlab_link::tls::{self, ClientStream, ServerKey, TlsError};

use crate::limits;
use crate::list::{Account, Client, List, Times};
use crate::service::{Accounts, Listen, Options, Service};

const ALICE: u32 = 4_000_001;
const BOB: u32 = 4_000_002;
const MALLORY: u32 = 4_000_003;

#[derive(Default)]
struct Machine {
    /// Who the next caller is.
    caller: Mutex<u32>,
    names: Mutex<HashMap<u32, String>>,
}

impl Accounts for Arc<Machine> {
    fn caller(&self, _: BorrowedFd<'_>) -> io::Result<u32> {
        Ok(*self.caller.lock().unwrap())
    }

    fn name(&self, uid: u32) -> io::Result<Option<String>> {
        Ok(self.names.lock().unwrap().get(&uid).cloned())
    }

    fn uid(&self, name: &str) -> io::Result<Option<u32>> {
        let names = self.names.lock().unwrap();
        Ok(names.iter().find(|(_, n)| *n == name).map(|(uid, _)| *uid))
    }
}

/// A server with alice and bob, who may use it and have one client each, and
/// mallory, who may not.
struct Server {
    folder: TempDir,
    machine: Arc<Machine>,
    address: SocketAddr,
    key: PublicKey,
    task: tokio::task::JoinHandle<()>,
}

/// A folder that no other account can open, as the service wants it.
fn private_folder() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;

    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn account(uid: u32, name: &str) -> Account {
    Account {
        uid,
        name: name.into(),
    }
}

fn key(folder: &Path, name: &str) -> KeyPair {
    KeyPair::load_or_create(&folder.join(name)).unwrap()
}

fn number(account: u32) -> ClientNumber {
    ClientNumber([account as u8; 16])
}

impl Server {
    fn start() -> Self {
        let folder = private_folder();
        let client = |uid: u32, name: &str| Client {
            number: number(uid),
            name: format!("{name}'s laptop"),
            account: uid,
            key: key(folder.path(), name).public(),
        };
        let list = List::new(
            vec![account(ALICE, "alice"), account(BOB, "bob")],
            vec![client(ALICE, "alice"), client(BOB, "bob")],
        );
        Self::start_with(folder, list)
    }

    fn start_with(folder: TempDir, list: List) -> Self {
        list.save(folder.path()).unwrap();
        let machine = Arc::new(Machine::default());
        for (uid, name) in [
            (0, "root"),
            (ALICE, "alice"),
            (BOB, "bob"),
            (MALLORY, "mallory"),
        ] {
            machine.names.lock().unwrap().insert(uid, name.into());
        }
        let service = Service::open(
            &Options {
                build: "0.1".into(),
                listen: Listen::Address("127.0.0.1:0".parse().unwrap()),
                address: None,
                state: folder.path().into(),
                run: folder.path().into(),
            },
            machine.clone(),
        )
        .unwrap();
        Self {
            folder,
            machine,
            address: service.address().unwrap(),
            key: service.key(),
            task: tokio::spawn(service.run()),
        }
    }

    fn list(&self) -> List {
        List::load(self.folder.path()).unwrap()
    }

    fn packets(&self, uid: u32) -> Packets {
        *self.machine.caller.lock().unwrap() = uid;
        dial(&self.folder.path().join(SOCKET)).unwrap()
    }

    /// Calls as this account, and waits for the first answer.
    async fn call(&self, uid: u32) -> Result<Caller, Unavailable> {
        Caller::greet(self.packets(uid), "0.1").await
    }

    async fn daemon(&self, uid: u32) -> Registration {
        self.call(uid).await.unwrap().register().await.unwrap()
    }

    /// TCP from another address of this machine, `127.0.<from>`.
    async fn tcp(&self, from: [u8; 2]) -> TcpStream {
        let socket = TcpSocket::new_v4().unwrap();
        let from = SocketAddr::from(([127, 0, from[0], from[1]], 0));
        socket.bind(from).unwrap();
        socket.connect(self.address).await.unwrap()
    }

    async fn connect(
        &self,
        name: &str,
        purpose: Purpose,
        from: [u8; 2],
    ) -> Result<(ClientStream<TcpStream>, Answer), TlsError> {
        let pair = key(self.folder.path(), name);
        let client = tls::Client::new(&pair, ServerKey::Key(self.key));
        let stream = self.tcp(from).await;
        client.connect(stream, purpose, b"").await
    }

    async fn answer(&self, name: &str) -> Answer {
        let connected = self.connect(name, Purpose::Connect, [0, 1]).await;
        connected.unwrap().1
    }

    /// A connection that is up, with its other end at the link daemon.
    async fn up(&self, name: &str, daemon: &Registration) -> (ClientStream<TcpStream>, UnixStream) {
        let (stream, answer) = self.connect(name, Purpose::Connect, [0, 1]).await.unwrap();
        assert_eq!(answer, Answer::Yes);
        let (_, far) = next(daemon).await;
        (stream, far)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn next(daemon: &Registration) -> (ClientNumber, UnixStream) {
    let taken = timeout(Duration::from_secs(10), daemon.next()).await;
    let Event::Connection(client, stream) = taken.unwrap().unwrap().unwrap() else {
        panic!("a client was removed");
    };
    stream.set_nonblocking(true).unwrap();
    (client.number, UnixStream::from_std(stream).unwrap())
}

async fn nothing_for(daemon: &Registration) {
    let wait = timeout(Duration::from_millis(100), daemon.next());
    assert!(wait.await.is_err(), "the link daemon got something");
}

/// Data goes through in both directions.
async fn works(client: &mut ClientStream<TcpStream>, daemon: &mut UnixStream) {
    let mut got = [0; 4];
    client.write_all(b"ping").await.unwrap();
    client.flush().await.unwrap();
    daemon.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"ping");
    daemon.write_all(b"pong").await.unwrap();
    client.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"pong");
}

async fn is_closed(stream: &mut (impl tokio::io::AsyncRead + Unpin)) {
    let mut rest = [0; 16];
    let read = timeout(Duration::from_secs(5), stream.read(&mut rest));
    let read = read.await.expect("the connection is open");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
}

fn refused(result: Result<impl Sized, Unavailable>) -> Refusal {
    match result {
        Err(Unavailable::Refused { code, .. }) => code,
        Err(error) => panic!("{error}"),
        Ok(_) => panic!("the service agreed"),
    }
}

// ---- Clients -------------------------------------------------------------

#[tokio::test]
async fn a_client_that_is_not_in_the_list_gets_nothing() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    for purpose in [Purpose::Connect, Purpose::Pair, Purpose::Other(9)] {
        let error = server
            .connect("stranger", purpose, [0, 1])
            .await
            .map(|(_, answer)| answer)
            .unwrap_err();
        assert!(matches!(error, TlsError::NotKnown), "{error}");
    }
    nothing_for(&alice).await;

    // Without TLS there is no text that names a program or a version.
    let mut stream = server.tcp([0, 2]).await;
    stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    // At most one alert of TLS: its kind, the version, the length and 2 bytes.
    assert!(
        matches!(answer[..], [] | [21, 3, _, 0, 2, _, _]),
        "{answer:?}"
    );
}

#[tokio::test]
async fn each_client_reaches_only_the_link_daemon_of_its_account() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    assert_eq!((&*alice.account, &*bob.account), ("alice", "bob"));

    let (mut a, answer) = server
        .connect("alice", Purpose::Connect, [0, 1])
        .await
        .unwrap();
    assert_eq!(answer, Answer::Yes);
    let (client, mut at_alice) = next(&alice).await;
    assert_eq!(client, number(ALICE));
    nothing_for(&bob).await;

    let (mut b, mut at_bob) = server.up("bob", &bob).await;
    nothing_for(&alice).await;
    works(&mut a, &mut at_alice).await;
    works(&mut b, &mut at_bob).await;

    // The end of one is not the end of the other.
    drop(a);
    is_closed(&mut at_alice).await;
    drop(alice);
    works(&mut b, &mut at_bob).await;
    // Without her link daemon nobody else gets the client of alice.
    let mut answer = server.answer("alice").await;
    for _ in 0..50 {
        // The service may still be reading the end of the registration.
        if answer == Answer::NoLinkDaemon {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        answer = server.answer("alice").await;
    }
    assert_eq!(answer, Answer::NoLinkDaemon);
    nothing_for(&bob).await;
}

#[tokio::test]
async fn a_new_connection_of_a_client_replaces_the_old_one() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    let (mut other, mut at_bob) = server.up("bob", &bob).await;
    let (mut old, mut old_far) = server.up("alice", &alice).await;
    let (mut new, mut new_far) = server.up("alice", &alice).await;
    is_closed(&mut old).await;
    is_closed(&mut old_far).await;
    works(&mut new, &mut new_far).await;
    works(&mut other, &mut at_bob).await;
}

#[tokio::test]
async fn connections_stay_when_the_link_daemon_registers_again() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let (mut client, mut far) = server.up("alice", &alice).await;
    drop(alice);
    works(&mut client, &mut far).await;
}

#[tokio::test]
async fn what_the_service_cannot_do_has_its_answer() {
    let server = Server::start();
    let _alice = server.daemon(ALICE).await;
    for (purpose, expected) in [
        (Purpose::Pair, Answer::PairedAlready),
        (Purpose::Other(3), Answer::UnknownPurpose),
    ] {
        let (mut stream, answer) = server.connect("alice", purpose, [0, 1]).await.unwrap();
        assert_eq!(answer, expected);
        is_closed(&mut stream).await;
    }
    // Bob's link daemon does not run.
    assert_eq!(server.answer("bob").await, Answer::NoLinkDaemon);
}

#[tokio::test]
async fn a_link_daemon_that_takes_nothing_holds_up_only_its_own_clients() {
    let server = Server::start();
    let _alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    let mut answers = Vec::new();
    for n in 0..200u8 {
        let connected = server
            .connect("alice", Purpose::Connect, [1, n + 1])
            .await
            .unwrap();
        answers.push(connected.1);
        if answers.last() != Some(&Answer::Yes) {
            break;
        }
    }
    assert_eq!(answers.last(), Some(&Answer::TooMany));
    assert!(answers.len() > 4, "{answers:?}");
    let (mut client, mut far) = server.up("bob", &bob).await;
    works(&mut client, &mut far).await;
}

// ---- Limits for connections that are not known ---------------------------

#[tokio::test]
async fn an_address_has_eight_unknown_connections_and_known_ones_stay() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let (mut client, mut far) = server.up("alice", &alice).await;
    let mut open = Vec::new();
    for _ in 0..limits::UNKNOWN_FOR_ADDRESS {
        open.push(server.tcp([0, 1]).await);
    }
    // One of them must be in its place before the next one comes.
    tokio::time::sleep(Duration::from_millis(100)).await;
    is_closed(&mut server.tcp([0, 1]).await).await;
    for stream in &mut open {
        let read = timeout(Duration::from_millis(10), stream.read_u8());
        assert!(read.await.is_err(), "one of the first eight was closed");
    }
    works(&mut client, &mut far).await;
    // Another address is not touched.
    let connected = server.connect("bob", Purpose::Connect, [0, 2]).await;
    assert_eq!(connected.unwrap().1, Answer::NoLinkDaemon);
}

#[tokio::test]
async fn a_full_table_makes_room_and_does_not_touch_known_connections() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let (mut client, mut far) = server.up("alice", &alice).await;
    let mut open = Vec::new();
    for n in 0..limits::UNKNOWN {
        let address = (n / limits::UNKNOWN_FOR_ADDRESS) as u8 + 10;
        open.push(server.tcp([2, address]).await);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    // A known client still gets in, and the oldest unknown one goes.
    let bob = server.daemon(BOB).await;
    let (mut other, mut at_bob) = server.up("bob", &bob).await;
    is_closed(&mut open[0]).await;
    let read = timeout(Duration::from_millis(50), open[1].read_u8());
    assert!(read.await.is_err(), "more than one was closed");
    works(&mut client, &mut far).await;
    works(&mut other, &mut at_bob).await;
}

#[tokio::test]
async fn an_address_that_comes_too_often_is_closed_before_tls() {
    let server = Server::start();
    // Each one ends at once, so the eight places are not what is tested.
    let mut closed = 0;
    for _ in 0..limits::NEW_FOR_ADDRESS {
        drop(server.tcp([3, 1]).await);
    }
    for _ in 0..5 {
        let connected = server.connect("alice", Purpose::Connect, [3, 1]).await;
        closed += u32::from(matches!(connected, Err(TlsError::Io(_))));
    }
    // A slow machine may need more than a second for all of them.
    assert!(closed > 0);
    tokio::time::sleep(limits::NEW_WITHIN).await;
    let connected = server.connect("alice", Purpose::Connect, [3, 1]).await;
    assert_eq!(connected.unwrap().1, Answer::NoLinkDaemon);
}

// ---- Accounts ------------------------------------------------------------

#[tokio::test]
async fn an_account_that_is_not_allowed_gets_nothing() {
    let server = Server::start();
    assert_eq!(refused(server.call(MALLORY).await), Refusal::NotAllowed);
    // Also when it does not wait for an answer. What it sent is not read, and
    // the kernel may tell it that in place of the refusal.
    let packets = server.packets(MALLORY);
    let request = serde_json::json!({"version": 1, "build": "", "want": "register"});
    let _ = packets.try_send(&request, None);
    let answer = packets.receive::<FromService>().await;
    assert!(
        matches!(answer, Err(_) | Ok(Some(FromService::Refused { .. }))),
        "{answer:?}"
    );
    // And with more connections than an allowed one may have.
    for _ in 0..limits::ACCOUNT_CONNECTIONS + 4 {
        assert_eq!(refused(server.call(MALLORY).await), Refusal::NotAllowed);
    }
}

#[tokio::test]
async fn a_claim_to_be_somebody_else_changes_nothing() {
    let server = Server::start();
    let packets = server.packets(BOB);
    let welcome: FromService = packets.receive().await.unwrap().unwrap();
    assert!(matches!(welcome, FromService::Welcome { .. }));
    let claim = serde_json::json!({
        "version": 1, "build": "0.1", "want": "register",
        "account": "alice", "user": "alice", "uid": ALICE,
    });
    packets.send(&claim).await.unwrap();
    let answer: FromService = packets.receive().await.unwrap().unwrap();
    let account = "bob".to_owned();
    assert_eq!(answer, FromService::Registered { account });
    assert_eq!(server.answer("alice").await, Answer::NoLinkDaemon);
    assert_eq!(server.answer("bob").await, Answer::Yes);
}

#[tokio::test]
async fn an_account_has_one_link_daemon() {
    let server = Server::start();
    let first = server.daemon(ALICE).await;
    let second = server.call(ALICE).await.unwrap().register().await;
    assert_eq!(refused(second), Refusal::Registered);
    let (mut client, mut far) = server.up("alice", &first).await;
    works(&mut client, &mut far).await;
    drop(first);
    let again = async {
        while server.call(ALICE).await.unwrap().register().await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(5), again).await.unwrap();
}

#[tokio::test]
async fn an_account_has_sixteen_connections() {
    let server = Server::start();
    let mut open = Vec::new();
    for _ in 0..limits::ACCOUNT_CONNECTIONS {
        open.push(server.call(ALICE).await.unwrap());
    }
    assert_eq!(refused(server.call(ALICE).await), Refusal::TooMany);
    server.daemon(BOB).await;
    open.pop();
    let again = async {
        while server.call(ALICE).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(5), again).await.unwrap();
}

#[tokio::test]
async fn a_request_that_the_service_does_not_know_is_refused() {
    let server = Server::start();
    for (request, expected) in [
        (serde_json::json!({"version": 1}), Refusal::BadRequest),
        (serde_json::json!("x".repeat(4000)), Refusal::BadRequest),
        (
            serde_json::json!({"version": 9, "build": "9", "want": "register"}),
            Refusal::Version,
        ),
    ] {
        let packets = server.packets(ALICE);
        let _: FromService = packets.receive().await.unwrap().unwrap();
        packets.send(&request).await.unwrap();
        let answer: FromService = packets.receive().await.unwrap().unwrap();
        let FromService::Refused { code, .. } = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(code, expected);
    }
}

#[tokio::test]
async fn only_root_allows_accounts_and_root_itself_cannot_register() {
    let server = Server::start();
    let alice = server.call(ALICE).await.unwrap();
    assert_eq!(refused(alice.allow("mallory").await), Refusal::NotRoot);
    assert_eq!(server.list().accounts.len(), 2);
    let root = server.call(0).await.unwrap();
    assert_eq!(refused(root.register().await), Refusal::NotAllowed);
    for nobody in ["root", "nobody-there"] {
        let root = server.call(0).await.unwrap();
        assert_eq!(refused(root.allow(nobody).await), Refusal::Failed);
    }

    let root = server.call(0).await.unwrap();
    let allowed = root.allow("mallory").await.unwrap();
    assert_eq!(allowed, ("mallory".to_owned(), MALLORY));
    // It is on disk already, and holds at once.
    assert_eq!(server.list().account(MALLORY).unwrap().name, "mallory");
    assert_eq!(server.list().clients.len(), 2);
    server.daemon(MALLORY).await;
}

#[tokio::test]
async fn an_account_that_was_allowed_twice_keeps_all_it_has() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let (mut client, mut far) = server.up("alice", &alice).await;
    let before = server.list();
    let root = server.call(0).await.unwrap();
    root.allow("alice").await.unwrap();
    assert_eq!(server.list(), before);
    works(&mut client, &mut far).await;
    server.up("alice", &alice).await;
}

#[tokio::test]
async fn a_uid_that_now_belongs_to_somebody_else_has_no_clients() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    let (mut client, mut far) = server.up("alice", &alice).await;
    let (mut other, mut at_bob) = server.up("bob", &bob).await;
    // The account of alice was removed, and carol got its uid.
    let names = &server.machine.names;
    names.lock().unwrap().insert(ALICE, "carol".into());
    assert_eq!(server.answer("alice").await, Answer::UnknownKey);
    assert_eq!(refused(server.call(ALICE).await), Refusal::NotAllowed);

    // Carol starts without the clients of alice, and what was up ends.
    let root = server.call(0).await.unwrap();
    root.allow("carol").await.unwrap();
    is_closed(&mut client).await;
    is_closed(&mut far).await;
    let gone = timeout(Duration::from_secs(5), alice.next()).await.unwrap();
    assert!(!matches!(gone, Ok(Some(_))));
    let list = server.list();
    assert_eq!(
        list.accounts,
        [account(BOB, "bob"), account(ALICE, "carol")]
    );
    assert_eq!(list.clients.len(), 1);
    let error = server.connect("alice", Purpose::Connect, [0, 1]).await;
    assert!(matches!(error, Err(TlsError::NotKnown)));
    works(&mut other, &mut at_bob).await;
    let carol = server.daemon(ALICE).await;
    assert_eq!(carol.account, "carol");
}

#[tokio::test]
async fn a_change_that_cannot_be_written_does_not_hold() {
    use std::os::unix::fs::PermissionsExt as _;

    let server = Server::start();
    let mode = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(server.folder.path(), mode).unwrap();
    };
    let root = server.call(0).await.unwrap();
    mode(0o500);
    let result = root.allow("mallory").await;
    mode(0o700);
    // Root can write into each folder.
    if !nix::unistd::geteuid().is_root() {
        assert_eq!(refused(result), Refusal::Failed);
        assert_eq!(refused(server.call(MALLORY).await), Refusal::NotAllowed);
    }
}

#[tokio::test]
async fn what_is_taken_away_is_gone_also_when_the_disk_is_full() {
    use std::os::unix::fs::PermissionsExt as _;

    // Root can write into each folder.
    if nix::unistd::geteuid().is_root() {
        return;
    }
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    let (mut client, _far) = server.up("alice", &alice).await;
    let (mut other, _far) = server.up("bob", &bob).await;
    let of_alice = server.call(ALICE).await.unwrap();
    let root = server.call(0).await.unwrap();
    let mode = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(server.folder.path(), mode).unwrap();
    };
    mode(0o500);
    let removed = of_alice.remove("alice's laptop").await;
    let disallowed = root.disallow("bob").await;
    mode(0o700);
    // Nobody is told that it is done (K3), and the way in is closed (K5).
    for text in [removed.unwrap_err(), disallowed.unwrap_err()].map(|e| e.to_string()) {
        assert!(text.contains("not on disk"), "{text}");
    }
    is_closed(&mut client).await;
    is_closed(&mut other).await;
    for name in ["alice", "bob"] {
        let again = server.connect(name, Purpose::Connect, [0, 1]).await;
        assert!(matches!(again, Err(TlsError::NotKnown)), "{name}");
    }
    assert_eq!(server.list().clients.len(), 2);
    // The next list that can be written has it.
    let root = server.call(0).await.unwrap();
    root.allow("mallory").await.unwrap();
    let list = server.list();
    assert_eq!((list.clients.len(), list.accounts.len()), (0, 2));
}

// ---- Pairing -------------------------------------------------------------

impl Server {
    async fn pair(&self, uid: u32, replace: Option<&str>) -> (Offer, Waiting) {
        self.call(uid).await.unwrap().pair(replace).await.unwrap()
    }

    /// What a client with this key gets for these bytes as its message.
    async fn send_pairing(&self, name: &str, message: &[u8]) -> Result<Paired, TlsError> {
        let pair = key(self.folder.path(), name);
        let client = tls::Client::new(&pair, ServerKey::Fingerprint(self.key.fingerprint()));
        let stream = self.tcp([7, 1]).await;
        let (mut stream, answer) = client.connect(stream, Purpose::Pair, message).await?;
        if answer != Answer::Yes {
            is_closed(&mut stream).await;
            return Ok(Err(answer));
        }
        Ok(Ok(PairingAnswer::read(&mut stream).await.unwrap().unwrap()))
    }

    async fn use_code(&self, name: &str, code: &Code) -> Result<Paired, TlsError> {
        let message = PairingMessage {
            code: code.clone(),
            name: format!("{name} here"),
        };
        self.send_pairing(name, &message.encode()).await
    }

    async fn names(&self, uid: u32) -> Vec<String> {
        let clients = self.call(uid).await.unwrap().clients().await.unwrap();
        clients.into_iter().map(|client| client.name).collect()
    }
}

type Paired = Result<PairingAnswer, Answer>;

fn wrong() -> Code {
    Code::new().unwrap()
}

#[tokio::test]
async fn a_code_pairs_one_client_with_the_account_that_asked_for_it() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    let (offer, waiting) = server.pair(ALICE, None).await;
    assert_eq!(offer.address.to_string(), server.address.to_string());
    assert_eq!(offer.key, server.key.fingerprint());
    assert_eq!((offer.seconds, offer.replaced), (600, false));

    let paired = server.use_code("new", &offer.code).await.unwrap().unwrap();
    assert_eq!(paired.account, "alice");
    let told = waiting.end().await.unwrap().unwrap();
    assert_eq!((told.number, &*told.name), (paired.number, "new here"));
    // It is on disk before the client knows it.
    let list = server.list();
    let client = list.client(paired.number).unwrap();
    assert_eq!(client.account, ALICE);
    assert_eq!(client.key, key(server.folder.path(), "new").public());
    assert!(list.times[&paired.number].paired.unwrap() > 1_700_000_000);

    // Now the client connects by itself, and reaches alice alone.
    let (mut stream, mut far) = server.up("new", &alice).await;
    works(&mut stream, &mut far).await;
    nothing_for(&bob).await;

    // The code is used up. No pairing is open, so a stranger ends in the
    // handshake (A5).
    let again = server.use_code("other", &offer.code).await;
    assert!(matches!(again, Err(TlsError::NotKnown)));
    // And while another pairing is open, it gets the same as a wrong code.
    let _open = server.pair(BOB, None).await;
    let again = server.use_code("other", &offer.code).await.unwrap();
    assert_eq!(again, Err(Answer::BadCode));
    assert_eq!(server.list().clients.len(), 3);
}

#[tokio::test]
async fn each_refusal_of_a_pairing_has_its_byte() {
    let server = Server::start();
    let (offer, _waiting) = server.pair(ALICE, None).await;
    // 3 and 4: with an open pairing the handshake of a stranger is finished.
    for (purpose, expected) in [
        (Purpose::Connect, Answer::UnknownKey),
        (Purpose::Other(9), Answer::UnknownPurpose),
    ] {
        let connected = server.connect("stranger", purpose, [0, 1]).await;
        let (mut stream, answer) = connected.unwrap();
        assert_eq!(answer, expected);
        is_closed(&mut stream).await;
    }
    // 5: wrong, or broken.
    let wrong = server.use_code("stranger", &wrong()).await.unwrap();
    assert_eq!(wrong, Err(Answer::BadCode));
    let good = PairingMessage {
        code: offer.code.clone(),
        name: "x".into(),
    };
    let mut with_control = good.encode();
    *with_control.last_mut().unwrap() = 0x1b;
    let too_long = [&[82, 0][..], &[0; 82]].concat();
    for broken in [&with_control[..], &[0, 0], &too_long] {
        let answer = server.send_pairing("stranger", broken).await.unwrap();
        assert_eq!(answer, Err(Answer::BadCode), "{broken:?}");
    }
    // 6: the key is in the list. The code is not used up by that.
    let known = server.use_code("alice", &offer.code).await.unwrap();
    assert_eq!(known, Err(Answer::PairedAlready));
    assert_eq!(server.list().clients.len(), 2);
    server.use_code("new", &offer.code).await.unwrap().unwrap();
}

#[tokio::test]
async fn an_account_has_thirty_two_clients() {
    let server = Server::start();
    for n in 0..limits::CLIENTS - 1 {
        let (offer, _) = server.pair(ALICE, None).await;
        let name = format!("client {n}");
        // Not more than an address may in one second.
        tokio::time::sleep(Duration::from_millis(60)).await;
        let paired = server.use_code(&name, &offer.code).await.unwrap();
        assert!(paired.is_ok(), "{n}: {paired:?}");
    }
    let (offer, waiting) = server.pair(ALICE, None).await;
    let full = server.use_code("one more", &offer.code).await.unwrap();
    assert_eq!(full, Err(Answer::TooManyClients));
    // Another account is not touched by that.
    let (other, _) = server.pair(BOB, None).await;
    let paired = server.use_code("of bob", &other.code).await.unwrap();
    assert_eq!(paired.unwrap().account, "bob");
    // With one client less the same command works.
    let caller = server.call(ALICE).await.unwrap();
    caller.remove("client 3 here").await.unwrap();
    let paired = server.use_code("one more", &offer.code).await.unwrap();
    assert!(paired.is_ok());
    assert!(waiting.end().await.unwrap().is_ok());
    // A new key for a client that is there needs no room.
    let (offer, _) = server.pair(ALICE, Some("client 4 here")).await;
    let paired = server.use_code("new key", &offer.code).await.unwrap();
    assert!(paired.is_ok());
    assert_eq!(server.names(ALICE).await.len(), limits::CLIENTS);
}

#[tokio::test]
async fn a_code_that_is_too_old_is_refused() {
    let server = Server::start();
    let (old, waiting) = server.pair(ALICE, None).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(300)).await;
    tokio::time::resume();
    let (_new, _) = server.pair(BOB, None).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(301)).await;
    tokio::time::resume();
    let answer = server.use_code("new", &old.code).await.unwrap();
    assert_eq!(answer, Err(Answer::BadCode));
    let end = waiting.end().await.unwrap();
    assert_eq!(end, Err(PairingEnd::Expired));
    // When the other one is over too, strangers do not get past the handshake.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(300)).await;
    tokio::time::resume();
    let error = server.use_code("new", &old.code).await;
    assert!(matches!(error, Err(TlsError::NotKnown)));
    assert_eq!(server.list().clients.len(), 2);
}

#[tokio::test]
async fn many_wrong_codes_do_not_end_an_open_pairing() {
    let server = Server::start();
    let (offer, waiting) = server.pair(ALICE, None).await;
    for n in 0..60 {
        // One try for each connection, and not too many in one second.
        tokio::time::sleep(Duration::from_millis(55)).await;
        let answer = server.use_code("stranger", &wrong()).await;
        assert_eq!(answer.unwrap(), Err(Answer::BadCode), "{n}");
    }
    let paired = server.use_code("new", &offer.code).await.unwrap();
    assert_eq!(paired.unwrap().account, "alice");
    assert!(waiting.end().await.unwrap().is_ok());
}

#[tokio::test]
async fn a_code_that_two_clients_use_at_once_pairs_one() {
    let server = Server::start();
    let (offer, _waiting) = server.pair(ALICE, None).await;
    let (a, b) = tokio::join!(
        server.use_code("first", &offer.code),
        server.use_code("second", &offer.code),
    );
    // The slower one can come after the end of the pairing.
    let paired = [a, b].map(|result| matches!(result, Ok(Ok(_))));
    assert!(paired[0] != paired[1], "{paired:?}");
    assert_eq!(server.list().clients.len(), 3);
}

#[tokio::test]
async fn a_pairing_outlives_who_waits_and_ends_by_a_new_one_or_cancel() {
    let server = Server::start();
    let (first, waiting) = server.pair(ALICE, None).await;
    let (of_bob, bob) = server.pair(BOB, None).await;
    let (second, gone) = server.pair(ALICE, None).await;
    assert!(second.replaced);
    assert!(!of_bob.replaced);
    assert_eq!(waiting.end().await.unwrap(), Err(PairingEnd::Replaced));
    let answer = server.use_code("new", &first.code).await.unwrap();
    assert_eq!(answer, Err(Answer::BadCode));
    // Ctrl-C ends only the wait.
    drop(gone);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let paired = server.use_code("new", &second.code).await.unwrap();
    assert!(paired.is_ok());

    assert!(!cancel(&server, ALICE).await);
    assert!(cancel(&server, BOB).await);
    assert_eq!(bob.end().await.unwrap(), Err(PairingEnd::Cancelled));
    let answer = server.use_code("other", &of_bob.code).await;
    assert!(matches!(answer, Err(TlsError::NotKnown)));
}

async fn cancel(server: &Server, uid: u32) -> bool {
    let caller = server.call(uid).await.unwrap();
    caller.cancel_pairing().await.unwrap()
}

#[tokio::test]
async fn a_new_key_for_a_client_keeps_its_number_and_ends_the_old_key() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let (mut old, mut far) = server.up("alice", &alice).await;
    // Only a client of the own account.
    let other = server.call(ALICE).await.unwrap().pair(Some("bob's laptop"));
    assert_eq!(refused(other.await), Refusal::Failed);

    let (offer, _waiting) = server.pair(ALICE, Some("alice's laptop")).await;
    let paired = server.use_code("new", &offer.code).await.unwrap().unwrap();
    assert_eq!(paired.number, number(ALICE));
    is_closed(&mut old).await;
    is_closed(&mut far).await;
    let error = server.connect("alice", Purpose::Connect, [0, 1]).await;
    assert!(matches!(error, Err(TlsError::NotKnown)));
    // The client was not removed, so the link daemon hears of a connection only.
    let (mut new, mut far) = server.up("new", &alice).await;
    works(&mut new, &mut far).await;
    assert_eq!(server.names(ALICE).await, ["new here"]);
}

#[tokio::test]
async fn a_new_key_of_the_server_ends_all_and_the_clients_pair_again() {
    let server = Server::start();
    let (alice, bob) = (server.daemon(ALICE).await, server.daemon(BOB).await);
    let mut ups = [
        server.up("alice", &alice).await,
        server.up("bob", &bob).await,
    ];
    let (_, waiting) = server.pair(BOB, None).await;
    // Only root, and nothing has changed before.
    let caller = server.call(ALICE).await.unwrap();
    assert_eq!(refused(caller.new_key().await), Refusal::NotRoot);
    for (near, far) in &mut ups {
        works(near, far).await;
    }

    let (key, clients) = server.call(0).await.unwrap().new_key().await.unwrap();
    assert_eq!(clients, 2);
    assert_ne!(key, server.key.fingerprint());
    for (near, far) in &mut ups {
        is_closed(near).await;
        is_closed(far).await;
    }
    // Its command names the old key.
    assert_eq!(waiting.end().await.unwrap(), Err(PairingEnd::Failed));
    // A client that knows the old key sends nothing to this server.
    let error = server.connect("alice", Purpose::Connect, [0, 1]).await;
    assert!(matches!(error, Err(TlsError::WrongServerKey)));

    // With `--replace` it is the same client as before.
    let (offer, _waiting) = server.pair(ALICE, Some("alice's laptop")).await;
    assert_eq!(offer.key, key);
    let of_disk = KeyPair::load(&server.folder.path().join("server.key")).unwrap();
    assert_eq!(of_disk.public().fingerprint(), key);
    let server = Server {
        key: of_disk.public(),
        ..server
    };
    let paired = server.use_code("new", &offer.code).await.unwrap().unwrap();
    assert_eq!(paired.number, number(ALICE));
    let (mut near, mut far) = server.up("new", &alice).await;
    works(&mut near, &mut far).await;
}

#[tokio::test]
async fn a_new_key_that_cannot_be_written_changes_nothing() {
    use std::os::unix::fs::PermissionsExt as _;

    // Root can write into each folder.
    if nix::unistd::geteuid().is_root() {
        return;
    }
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let (mut near, mut far) = server.up("alice", &alice).await;
    let mode = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(server.folder.path(), mode).unwrap();
    };
    let caller = server.call(0).await.unwrap();
    mode(0o500);
    let result = caller.new_key().await;
    mode(0o700);
    assert_eq!(refused(result), Refusal::Failed);
    works(&mut near, &mut far).await;
    server.up("alice", &alice).await;
}

#[tokio::test]
async fn a_pairing_that_cannot_be_written_does_not_hold() {
    use std::os::unix::fs::PermissionsExt as _;

    // Root can write into each folder.
    if nix::unistd::geteuid().is_root() {
        return;
    }
    let server = Server::start();
    let (offer, waiting) = server.pair(ALICE, None).await;
    key(server.folder.path(), "new");
    let mode = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(server.folder.path(), mode).unwrap();
    };
    mode(0o500);
    let answer = server.use_code("new", &offer.code).await;
    mode(0o700);
    assert_eq!(answer.unwrap(), Err(Answer::BadCode));
    assert_eq!(waiting.end().await.unwrap(), Err(PairingEnd::Failed));
    let error = server.connect("new", Purpose::Connect, [0, 1]).await;
    assert!(matches!(error, Err(TlsError::NotKnown)));
    assert_eq!(server.list().clients.len(), 2);
}

#[tokio::test]
async fn a_stranger_that_sends_no_code_keeps_its_place_among_the_unknown() {
    let server = Server::start();
    let _open = server.pair(ALICE, None).await;
    let pair = key(server.folder.path(), "stranger");
    let client = tls::Client::new(&pair, ServerKey::Key(server.key));
    let mut tries = Vec::new();
    for _ in 0..limits::UNKNOWN_FOR_ADDRESS {
        let (client, stream) = (client.clone(), server.tcp([8, 1]).await);
        tries.push(tokio::spawn(async move {
            client.connect(stream, Purpose::Pair, b"").await.map(|_| ())
        }));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(tries.iter().all(|one| !one.is_finished()));
    is_closed(&mut server.tcp([8, 1]).await).await;
}

// ---- The list of clients and removal -------------------------------------

#[tokio::test]
async fn an_account_sees_and_removes_only_its_own_clients() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    let (mut client, mut far) = server.up("alice", &alice).await;
    let (mut other, mut at_bob) = server.up("bob", &bob).await;
    assert_eq!(server.names(ALICE).await, ["alice's laptop"]);
    assert_eq!(server.names(BOB).await, ["bob's laptop"]);
    let all = server.call(0).await.unwrap().clients().await.unwrap();
    let accounts: Vec<_> = all.iter().map(|client| &*client.account).collect();
    assert_eq!(accounts, ["alice", "bob"]);
    assert!(all[0].connected);
    assert_eq!(all[0].last.unwrap().address.to_string(), "127.0.0.1");

    // The answer is the one for a client that is not there at all.
    let mut texts = Vec::new();
    for name in ["bob's laptop", &number(BOB).to_string(), "nobody"] {
        let result = server.call(ALICE).await.unwrap().remove(name).await;
        let Err(Unavailable::Refused { code, text }) = result else {
            panic!("alice removed {name}");
        };
        assert_eq!(code, Refusal::Failed);
        texts.push(text.replace(name, "X"));
    }
    assert!(texts.iter().all(|text| *text == texts[0]), "{texts:?}");
    assert_eq!(server.list().clients.len(), 2);
    works(&mut other, &mut at_bob).await;

    // Her own one is cut at once, and its link daemon hears it.
    let caller = server.call(ALICE).await.unwrap();
    let removed = caller.remove("alice's laptop").await.unwrap();
    assert_eq!((removed.number, removed.connected), (number(ALICE), true));
    is_closed(&mut client).await;
    is_closed(&mut far).await;
    let event = timeout(Duration::from_secs(5), alice.next()).await.unwrap();
    let Ok(Some(Event::Removed(told))) = event else {
        panic!("{event:?}");
    };
    assert_eq!(told.number, number(ALICE));
    assert!(server.names(ALICE).await.is_empty());
    assert_eq!(server.list().clients.len(), 1);
    let error = server.connect("alice", Purpose::Connect, [0, 1]).await;
    assert!(matches!(error, Err(TlsError::NotKnown)));
    // Nobody else notices it.
    works(&mut other, &mut at_bob).await;

    // Root removes the client of anybody.
    let root = server.call(0).await.unwrap();
    root.remove(&number(BOB).to_string()).await.unwrap();
    is_closed(&mut other).await;
    assert!(server.list().clients.is_empty());
}

#[tokio::test]
async fn an_account_that_is_not_allowed_any_more_loses_all() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let bob = server.daemon(BOB).await;
    let (mut client, _far) = server.up("alice", &alice).await;
    let (mut other, mut at_bob) = server.up("bob", &bob).await;
    let (offer, waiting) = server.pair(ALICE, None).await;
    let of_alice = server.call(ALICE).await.unwrap();
    assert_eq!(refused(of_alice.disallow("bob").await), Refusal::NotRoot);
    let nobody = server.call(0).await.unwrap().disallow("mallory").await;
    assert_eq!(refused(nobody), Refusal::Failed);

    // Also when the account does not exist any more.
    server.machine.names.lock().unwrap().remove(&ALICE);
    let root = server.call(0).await.unwrap();
    let gone = root.disallow("alice").await.unwrap();
    assert_eq!(gone, ("alice".to_owned(), ALICE, 1));
    is_closed(&mut client).await;
    assert_eq!(waiting.end().await.unwrap(), Err(PairingEnd::Failed));
    let event = timeout(Duration::from_secs(5), alice.next()).await.unwrap();
    assert!(!matches!(event, Ok(Some(_))), "{event:?}");
    assert_eq!(refused(server.call(ALICE).await), Refusal::NotAllowed);
    let error = server.use_code("new", &offer.code).await;
    assert!(matches!(error, Err(TlsError::NotKnown)));
    assert_eq!(server.list().accounts, [account(BOB, "bob")]);
    assert_eq!(server.list().clients.len(), 1);
    works(&mut other, &mut at_bob).await;
}

#[tokio::test]
async fn root_and_accounts_that_are_not_allowed_cannot_pair() {
    let server = Server::start();
    let root = server.call(0).await.unwrap().pair(None).await;
    assert_eq!(refused(root), Refusal::NotAllowed);
    let root = server.call(0).await.unwrap().cancel_pairing().await;
    assert_eq!(refused(root), Refusal::NotAllowed);
    assert_eq!(refused(server.call(MALLORY).await), Refusal::NotAllowed);
}

#[tokio::test]
async fn the_list_of_all_accounts_is_longer_than_one_packet() {
    let folder = private_folder();
    let mut list = List::new(vec![account(ALICE, "alice")], Vec::new());
    for n in 0..limits::CLIENTS as u8 {
        let number = ClientNumber([n; 16]);
        list.clients.push(Client {
            number,
            name: "x".repeat(64),
            account: ALICE,
            key: key(folder.path(), &format!("key {n}")).public(),
        });
        let paired = Some(1);
        list.times.insert(number, Times { paired, last: None });
    }
    let server = Server::start_with(folder, list);
    assert_eq!(server.names(ALICE).await.len(), limits::CLIENTS);
}

#[tokio::test]
async fn the_time_of_the_last_connection_reaches_the_disk() {
    let server = Server::start();
    let alice = server.daemon(ALICE).await;
    let (_client, _far) = server.up("alice", &alice).await;
    let root = server.call(0).await.unwrap();
    root.allow("mallory").await.unwrap();
    // The change of the list has it already, and else it comes a little later.
    let times = &server.list().times[&number(ALICE)];
    assert!(times.last.is_some());
    assert_eq!(times.paired, None);
}
