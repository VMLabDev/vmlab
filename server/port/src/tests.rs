//! The whole service with real sockets. Only the kernel's word on who a caller
//! is comes from the test, because one test program has one account.
//! `tests/accounts.rs` does the same with real accounts.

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
    Caller, ClientNumber, FromService, Packets, Refusal, Registration, SOCKET, Unavailable, dial,
};
use vmlab_link::hello::{Answer, Purpose};
use vmlab_link::key::{KeyPair, PublicKey};
use vmlab_link::tls::{self, ClientStream, ServerKey, TlsError};

use crate::limits;
use crate::list::{Account, Client, List};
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
    let (client, stream) = taken.unwrap().unwrap().unwrap();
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
        (Purpose::Pair, Answer::BadCode),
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
