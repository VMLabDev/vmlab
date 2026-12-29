//! What the connection costs: speed, delay of a small message and processor
//! time, with TLS and without it, and through the port service. Not part of the
//! test run:
//!
//! ```text
//! cargo test --release -p vmlab-port --test measure -- --ignored --exact connection --nocapture
//! ```
//!
//! Client and server are two processes, and the port service is another one
//! where it takes part. One more is the network of 1 Gbit/s
//! and 0.5 ms: it holds each piece of data back for as long as a wire of this
//! speed and length would. `VMLAB_LINK_SECONDS` sets the time of each transfer.
//! The results of the first run are in
//! `docs/plans/server-mode/s0-connection.md`.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener as StdListener, TcpStream as StdStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use vmlab_link::accounts::{Caller, ClientNumber, Event, SOCKET, dial};
use vmlab_link::conn::{Channel, Connection};
use vmlab_link::hello::{Answer, Purpose};
use vmlab_link::key::{KeyPair, PublicKey};
use vmlab_link::mux::{ByeCode, Kind, Side};
use vmlab_link::tls::{Client, Server, ServerKey, tune};
use vmlab_port::list::{Account, Client as Paired, List};
use vmlab_port::service::{Accounts, Listen, Options, Service};

/// The part that this process plays: `server <way> <key folder>`,
/// `port <key folder>` or `network <address>`.
const PART: &str = "VMLAB_LINK_PART";

const BITS: f64 = 1e9;
const ONE_WAY: Duration = Duration::from_micros(250);
const BLOCK: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// TCP alone, without frames.
    Bare,
    /// The frames without encryption.
    Frames,
    /// Frames and TLS, without the port service.
    Tls,
    /// The connection as it is: TLS ends in the port service, and the server
    /// is a link daemon behind it.
    Service,
}

impl Way {
    const ALL: [Way; 4] = [Way::Bare, Way::Frames, Way::Tls, Way::Service];

    fn name(self) -> &'static str {
        match self {
            Way::Bare => "TCP alone",
            Way::Frames => "frames",
            Way::Tls => "frames and TLS",
            Way::Service => "through the port service",
        }
    }
}

/// Processor time of a process, all threads, in and out of the kernel.
fn processor_time(process: u32) -> Duration {
    let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).unwrap();
    let after_name = &stat[stat.rfind(')').unwrap() + 2..];
    let field = |n: usize| -> u64 { after_name.split(' ').nth(n).unwrap().parse().unwrap() };
    // `CLK_TCK` is 100 on each architecture that vmlab runs on.
    let ticks = 100.0;
    Duration::from_secs_f64((field(11) + field(12)) as f64 / ticks)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap()
}

/// Another process of this program. It ends with this value.
struct Part(Child);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts this test program once more for another part. It prints its address.
fn start(part: &str) -> (Part, SocketAddr) {
    let mut child = Part(
        Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("other_part")
            .env(PART, part)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = child.0.stdout.take().unwrap();
    for line in BufReader::new(out).lines() {
        if let Some((_, address)) = line.unwrap().split_once("address ") {
            return (child, address.parse().unwrap());
        }
    }
    panic!("the other part did not print its address");
}

#[test]
#[ignore = "a part of `connection`, which starts it"]
fn other_part() {
    let Ok(part) = std::env::var(PART) else {
        return;
    };
    let words: Vec<_> = part.split(' ').collect();
    match words[..] {
        ["server", way, folder] => {
            let way = Way::ALL[way.parse::<usize>().unwrap()];
            let folder = std::path::Path::new(folder);
            runtime().block_on(server(way, folder));
        }
        ["port", folder] => runtime().block_on(port(std::path::Path::new(folder))),
        ["network", server] => network(server.parse().unwrap()),
        _ => panic!("{part}"),
    }
}

// ---- The server ----------------------------------------------------------

async fn server(way: Way, folder: &std::path::Path) {
    if way == Way::Service {
        return link_daemon(folder).await;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("\naddress {}", listener.local_addr().unwrap());
    let key = KeyPair::load_or_create(&folder.join("server")).unwrap();
    let tls = Server::new(&key, Arc::new(|_: PublicKey| true));
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        tune(&stream).unwrap();
        match way {
            Way::Bare => tokio::spawn(async move { serve(stream).await }),
            Way::Frames => tokio::spawn(channels(Connection::start(stream, Side::Server))),
            Way::Tls => {
                let mut stream = tls.accept(stream).await.unwrap().stream;
                stream.write_all(&[Answer::Yes.byte()]).await.unwrap();
                stream.flush().await.unwrap();
                tokio::spawn(channels(Connection::start(stream, Side::Server)))
            }
            Way::Service => unreachable!("it has no port"),
        };
    }
}

async fn link_daemon(folder: &std::path::Path) {
    let packets = dial(&folder.join(SOCKET)).unwrap();
    let caller = Caller::greet(packets, "").await.unwrap();
    let place = caller.register().await.unwrap();
    println!("\naddress 0.0.0.0:0");
    while let Some(event) = place.next().await.unwrap() {
        let Event::Connection(_, stream) = event else {
            continue;
        };
        stream.set_nonblocking(true).unwrap();
        let stream = tokio::net::UnixStream::from_std(stream).unwrap();
        tokio::spawn(channels(Connection::start(stream, Side::Server)));
    }
}

/// All callers are one account here.
struct OneAccount;

const ACCOUNT: u32 = 1;

impl Accounts for OneAccount {
    fn caller(&self, _: std::os::fd::BorrowedFd<'_>) -> std::io::Result<u32> {
        Ok(ACCOUNT)
    }

    fn name(&self, _: u32) -> std::io::Result<Option<String>> {
        Ok(Some("one".into()))
    }

    fn uid(&self, _: &str) -> std::io::Result<Option<u32>> {
        Ok(Some(ACCOUNT))
    }
}

/// A folder that no other account can open, as the service wants it.
fn private_folder() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;

    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

async fn port(folder: &std::path::Path) {
    let client = KeyPair::load_or_create(&folder.join("client")).unwrap();
    let account = Account {
        uid: ACCOUNT,
        name: "one".into(),
    };
    let client = Paired {
        number: ClientNumber([1; 16]),
        name: "client".into(),
        account: ACCOUNT,
        key: client.public(),
    };
    let list = List::new(vec![account], vec![client]);
    list.save(folder).unwrap();
    let options = Options {
        build: String::new(),
        listen: Listen::Address("127.0.0.1:0".parse().unwrap()),
        address: None,
        state: folder.into(),
        run: folder.into(),
    };
    let service = Service::open(&options, OneAccount).unwrap();
    println!("\naddress {}", service.address().unwrap());
    service.run().await;
}

async fn channels(connection: Connection) {
    while let Some(incoming) = connection.next().await {
        tokio::spawn(serve(incoming.accept()));
    }
}

/// The first byte says what the client wants.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S) {
    match stream.read_u8().await {
        // Take data until the end, and say how much it was.
        Ok(b'u') => {
            let count = drain(&mut stream).await;
            let _ = stream.write_u64(count).await;
            let _ = stream.shutdown().await;
        }
        // Give data until the client goes away.
        Ok(b'd') => {
            let block = vec![0x5a; BLOCK];
            while stream.write_all(&block).await.is_ok() {}
        }
        Ok(b'e') => {
            while let Ok(byte) = stream.read_u8().await {
                if stream.write_all(&[byte]).await.is_err() {
                    break;
                }
            }
        }
        Ok(b'p') => {
            let _ = stream
                .write_u64(processor_time(std::process::id()).as_millis() as u64)
                .await;
            let _ = stream.shutdown().await;
        }
        _ => {}
    }
}

async fn drain<S: AsyncRead + Unpin>(stream: &mut S) -> u64 {
    let mut block = vec![0; BLOCK];
    let mut count = 0;
    while let Ok(n @ 1..) = stream.read(&mut block).await {
        count += n as u64;
    }
    count
}

// ---- The network ---------------------------------------------------------

/// What is on the way in one direction, with the time when it arrives.
#[derive(Default)]
struct Wire {
    pieces: Mutex<Pieces>,
    changed: Condvar,
}

#[derive(Default)]
struct Pieces {
    queue: VecDeque<(Instant, Vec<u8>)>,
    bytes: usize,
}

/// A switch has little room. More would only add delay.
const ROOM: usize = 64 * 1024;

fn network(server: SocketAddr) {
    let listener = StdListener::bind("127.0.0.1:0").unwrap();
    // Before `accept`, so that the kernel tells the sender from the start.
    let small = |socket: socket2::SockRef<'_>| {
        socket.set_recv_buffer_size(ROOM).unwrap();
        socket.set_send_buffer_size(ROOM).unwrap();
    };
    small(socket2::SockRef::from(&listener));
    println!("\naddress {}", listener.local_addr().unwrap());
    loop {
        let (near, _) = listener.accept().unwrap();
        let far = StdStream::connect(server).unwrap();
        for stream in [&near, &far] {
            small(socket2::SockRef::from(stream));
            stream.set_nodelay(true).unwrap();
        }
        direction(near.try_clone().unwrap(), far.try_clone().unwrap());
        direction(far, near);
    }
}

fn direction(mut from: StdStream, mut to: StdStream) {
    let wire = Arc::new(Wire::default());
    let other = wire.clone();
    std::thread::spawn(move || {
        let mut free = Instant::now();
        let mut buffer = [0; 1500 * 8];
        loop {
            let count = from.read(&mut buffer).unwrap_or(0);
            // The wire is busy with this piece for as long as its bits take.
            free = free.max(Instant::now()) + Duration::from_secs_f64(count as f64 * 8.0 / BITS);
            let mut pieces = other
                .changed
                .wait_while(other.pieces.lock().unwrap(), |p| p.bytes > ROOM)
                .unwrap();
            pieces
                .queue
                .push_back((free + ONE_WAY, buffer[..count].to_vec()));
            pieces.bytes += count;
            other.changed.notify_all();
            if count == 0 {
                return;
            }
        }
    });
    std::thread::spawn(move || {
        loop {
            let (due, piece) = {
                let mut pieces = wire
                    .changed
                    .wait_while(wire.pieces.lock().unwrap(), |p| p.queue.is_empty())
                    .unwrap();
                pieces.queue.pop_front().unwrap()
            };
            // Sleeps are late by 50 us and more. The last part is a loop.
            let left = due.saturating_duration_since(Instant::now());
            std::thread::sleep(left.saturating_sub(Duration::from_micros(120)));
            while Instant::now() < due {
                std::hint::spin_loop();
            }
            if piece.is_empty() {
                let _ = to.shutdown(std::net::Shutdown::Write);
                return;
            }
            let sent = to.write_all(&piece);
            wire.pieces.lock().unwrap().bytes -= piece.len();
            wire.changed.notify_all();
            if sent.is_err() {
                return;
            }
        }
    });
}

// ---- The client ----------------------------------------------------------

/// Opens streams for one way of the connection.
enum Link {
    Bare(SocketAddr),
    Channels(Connection),
}

enum Stream {
    Bare(TcpStream),
    Channel(Channel),
}

impl Link {
    async fn new(way: Way, address: SocketAddr, folder: &std::path::Path) -> Self {
        if way == Way::Bare {
            return Link::Bare(address);
        }
        let stream = TcpStream::connect(address).await.unwrap();
        tune(&stream).unwrap();
        if way == Way::Frames {
            return Link::Channels(Connection::start(stream, Side::Client));
        }
        let key = |name: &str| KeyPair::load_or_create(&folder.join(name)).unwrap();
        let server = match way {
            Way::Service => key("server.key"),
            _ => key("server"),
        };
        let client = Client::new(&key("client"), ServerKey::Key(server.public()));
        let (stream, answer) = client.connect(stream, Purpose::Connect, b"").await.unwrap();
        assert_eq!(answer, Answer::Yes);
        Link::Channels(Connection::start(stream, Side::Client))
    }

    async fn open(&self, kind: Kind, want: u8) -> Stream {
        let mut stream = match self {
            Link::Bare(address) => {
                let stream = TcpStream::connect(address).await.unwrap();
                tune(&stream).unwrap();
                Stream::Bare(stream)
            }
            Link::Channels(connection) => {
                Stream::Channel(connection.open(kind, b"").await.unwrap())
            }
        };
        stream.write(&[want]).await;
        stream
    }

    /// Processor time of the client and of the server.
    async fn processor(&self) -> (Duration, Duration) {
        let mut stream = self.open(Kind::Status, b'p').await;
        let mut answer = [0; 8];
        stream.read_exact(&mut answer).await;
        let far = Duration::from_millis(u64::from_be_bytes(answer));
        (processor_time(std::process::id()), far)
    }
}

impl Stream {
    async fn write(&mut self, data: &[u8]) {
        match self {
            Stream::Bare(s) => s.write_all(data).await.unwrap(),
            Stream::Channel(s) => s.write_all(data).await.unwrap(),
        }
    }

    async fn read(&mut self, out: &mut [u8]) -> usize {
        match self {
            Stream::Bare(s) => s.read(out).await.unwrap(),
            Stream::Channel(s) => s.read(out).await.unwrap(),
        }
    }

    async fn read_exact(&mut self, out: &mut [u8]) {
        match self {
            Stream::Bare(s) => s.read_exact(out).await.unwrap(),
            Stream::Channel(s) => s.read_exact(out).await.unwrap(),
        };
    }

    async fn finish(&mut self) {
        match self {
            Stream::Bare(s) => s.shutdown().await.unwrap(),
            Stream::Channel(s) => s.shutdown().await.unwrap(),
        }
    }
}

/// One large stream. Prints the speed and the processor time for each GB.
async fn transfer(link: &Link, service: Option<u32>, up: bool, time: Duration) -> String {
    let before = link.processor().await;
    let service_before = service.map(processor_time);
    let mut stream = link.open(Kind::Files, if up { b'u' } else { b'd' }).await;
    let start = Instant::now();
    let mut count = 0u64;
    let mut block = vec![0x5a; BLOCK];
    if up {
        while start.elapsed() < time {
            stream.write(&block).await;
        }
        stream.finish().await;
        let mut answer = [0; 8];
        stream.read_exact(&mut answer).await;
        count = u64::from_be_bytes(answer);
    } else {
        while start.elapsed() < time {
            count += stream.read(&mut block).await as u64;
        }
    }
    let speed = count as f64 / start.elapsed().as_secs_f64() / 1e6;
    drop(stream);
    let after = link.processor().await;
    let service_after = service.map(processor_time);
    let each = |a: Duration, b: Duration| (b - a).as_secs_f64() / (count as f64 / 1e9);
    let mut text = format!(
        "{speed:.0} MB/s, client {:.2} s/GB, server {:.2} s/GB",
        each(before.0, after.0),
        each(before.1, after.1)
    );
    if let (Some(before), Some(after)) = (service_before, service_after) {
        text += &format!(", port service {:.2} s/GB", each(before, after));
    }
    text
}

/// The time of one byte there and back, over and over.
async fn delay(link: &Link, time: Duration) -> String {
    let mut stream = link.open(Kind::Command, b'e').await;
    let mut times = Vec::new();
    let end = Instant::now() + time;
    while Instant::now() < end {
        let start = Instant::now();
        stream.write(b"k").await;
        stream.read_exact(&mut [0]).await;
        times.push(start.elapsed());
        // As with a person: the next key does not follow at once.
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    times.sort();
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize].as_secs_f64() * 1e3;
    format!(
        "median {:.2} ms, 99 % {:.2} ms, longest {:.2} ms ({} times)",
        at(0.5),
        at(0.99),
        at(1.0),
        times.len()
    )
}

/// The delay while a large stream runs in one direction.
async fn delay_beside(link: &Arc<Link>, up: bool, time: Duration) -> String {
    let mut bulk = link.open(Kind::Files, if up { b'u' } else { b'd' }).await;
    let task = tokio::spawn(async move {
        let mut block = vec![0x5a; BLOCK];
        loop {
            if up {
                bulk.write(&block).await;
            } else {
                bulk.read(&mut block).await;
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let result = delay(link, time).await;
    task.abort();
    let _ = task.await;
    result
}

#[test]
#[ignore = "a measurement, not a test"]
fn connection() {
    let seconds = std::env::var("VMLAB_LINK_SECONDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(3.0);
    let time = Duration::from_secs_f64(seconds);
    let folder = private_folder();
    for (network, slow) in [("no limit", false), ("1 Gbit/s, 0.5 ms", true)] {
        for (number, way) in Way::ALL.into_iter().enumerate() {
            let part = format!("server {number} {}", folder.path().display());
            let port =
                (way == Way::Service).then(|| start(&format!("port {}", folder.path().display())));
            let (_server, mut address) = start(&part);
            if let Some((_, port)) = &port {
                address = *port;
            }
            let service = port.as_ref().map(|(process, _)| process.0.id());
            let mut _wire = None;
            if slow {
                let (child, near) = start(&format!("network {address}"));
                _wire = Some(child);
                address = near;
            }
            runtime().block_on(async {
                let link = Arc::new(Link::new(way, address, folder.path()).await);
                let show = |what: &str, result: String| {
                    println!("{network} | {} | {what} | {result}", way.name());
                };
                show("to the server", transfer(&link, service, true, time).await);
                show("to the client", transfer(&link, service, false, time).await);
                show("delay, idle", delay(&link, time / 2).await);
                // TCP alone would need a second connection for this, and that
                // is another question.
                if let Link::Channels(connection) = &*link {
                    show(
                        "delay, large stream up",
                        delay_beside(&link, true, time / 2).await,
                    );
                    show(
                        "delay, large stream down",
                        delay_beside(&link, false, time / 2).await,
                    );
                    connection.close(ByeCode::Ended).await;
                }
            });
        }
    }
}
