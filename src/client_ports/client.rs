//! The end at the client program: it opens the ports that the server asks for, as
//! far as the lab file on this machine allows them, and keeps them over a cut.
//!
//! The server is not trusted (H8). It says which forwards run. What may open is
//! decided here ([`refusal`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use socket2::SockRef;
use tokio::io::{copy_bidirectional_with_sizes, split};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::sleep;
use tracing::{debug, info, warn};
use vmlab_link::conn::{Channel, read_message, send_message};

use super::windows::{self, Reached};
use super::{
    DATAGRAMS, LabPorts, Opened, PEER_IDLE, PIECE, Port, State, Task, Transport, address,
    carry_datagrams,
};
use crate::net::accept::AcceptErrors;
use crate::net::nat::bind_tcp;
use crate::sync::LockRecover as _;

/// Ports of one lab. Far more than a lab file has.
const PORTS: usize = 256;

/// Connections to all ports of one server at a time. The other half of the
/// channels stays for commands, consoles and files.
pub(crate) const FLOWS: usize = 512;

/// A port that is taken is tried again after so long. A program of Windows has to
/// be asked each time, and that starts a program there.
const AGAIN: Duration = Duration::from_secs(5);
const WINDOWS_AGAIN: Duration = Duration::from_secs(30);

/// The way to the server.
pub(crate) trait Way: Send + Sync + 'static {
    /// A channel to this forward. It waits a short time for a server that is
    /// away.
    fn open(&self, address: String) -> impl Future<Output = Option<Channel>> + Send;
}

/// What makes two forwards the same port. The server has another number for it
/// after each start of the machine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    folder: PathBuf,
    machine: String,
    guest_port: u16,
    port: Port,
    /// A lab file can ask for the same thing two times.
    nth: usize,
}

struct Entry {
    place: Arc<Place>,
    /// `None` when the port may not open.
    _task: Option<Task>,
}

/// One port, for its task and for the list.
struct Place {
    /// The forward that it leads to now: the name of its lab, and its number.
    to: Mutex<(String, u64)>,
    state: Mutex<Option<State>>,
    changed: Arc<watch::Sender<()>>,
}

impl Place {
    fn set(&self, state: State) {
        *self.state.lock_recover() = Some(state);
        self.changed.send_replace(());
    }

    fn address(&self) -> String {
        let to = self.to.lock_recover();
        address(&to.0, to.1)
    }
}

/// The ports of the labs that run on one server.
pub(crate) struct Ports {
    entries: Mutex<BTreeMap<Key, Entry>>,
    changed: Arc<watch::Sender<()>>,
    flows: Arc<Semaphore>,
}

/// What the lab file of each lab asks for, by the folder of the lab.
pub(crate) type Allowed = BTreeMap<PathBuf, BTreeSet<Port>>;

/// Why this port does not open, when the lab file is the reason.
///
/// A script of the lab can open one too, and only the server knows that. It gets
/// what no lab file has to ask for: a port of the loopback address that needs no
/// right.
fn refusal(allowed: &BTreeSet<Port>, port: &Port) -> Option<String> {
    let is_free = port.bind == Ipv4Addr::LOCALHOST && port.port.is_none_or(|port| port >= 1024);
    if is_free || allowed.contains(port) {
        return None;
    }
    let number = port
        .port
        .map_or("a free port".into(), |p| format!("port {p}"));
    Some(format!(
        "the lab file there does not ask for {number} on {}",
        port.bind
    ))
}

impl Ports {
    pub fn new() -> Self {
        Self {
            entries: Mutex::default(),
            changed: Arc::new(watch::Sender::new(())),
            flows: Arc::new(Semaphore::new(FLOWS)),
        }
    }

    /// Closes all ports.
    pub fn clear(&self) {
        self.entries.lock_recover().clear();
    }

    /// Does what the server says on this channel, until it ends. The ports stay
    /// open after that.
    pub async fn follow(
        &self,
        channel: Channel,
        way: &Arc<impl Way>,
        mut allowed: watch::Receiver<Allowed>,
    ) -> Result<()> {
        let (mut from_server, mut to_server) = split(channel);
        let labs = watch::Sender::new(None);
        let hear = async {
            while let Some(message) = read_message(&mut from_server).await? {
                labs.send_replace(Some(serde_json::from_slice::<Vec<LabPorts>>(&message)?));
            }
            anyhow::Ok(())
        };
        let open = async {
            let mut labs = labs.subscribe();
            loop {
                if let Some(labs) = &*labs.borrow_and_update() {
                    self.set(labs, &allowed.borrow_and_update(), way);
                }
                tokio::select! {
                    changed = labs.changed() => changed?,
                    changed = allowed.changed() => changed?,
                }
            }
        };
        let tell = async {
            let mut changed = self.changed.subscribe();
            changed.mark_changed();
            loop {
                changed.changed().await?;
                let states = serde_json::to_vec(&self.states())?;
                send_message(&mut to_server, &states).await?;
            }
        };
        tokio::select! {
            result = hear => result,
            result = open => result,
            result = tell => result,
        }
    }

    fn states(&self) -> Vec<Opened> {
        let entries = self.entries.lock_recover();
        let states = entries.values().filter_map(|entry| {
            Some(Opened {
                id: entry.place.to.lock_recover().1,
                state: entry.place.state.lock_recover().clone()?,
            })
        });
        states.collect()
    }

    /// Opens and closes until these are the ports.
    fn set(&self, labs: &[LabPorts], allowed: &Allowed, way: &Arc<impl Way>) {
        let mut wanted = BTreeMap::new();
        // By folder: the server can name one more than once.
        let mut counts: BTreeMap<&Path, usize> = BTreeMap::new();
        for lab in labs {
            // A lab that this machine does not serve gets nothing.
            let Some(allowed) = allowed.get(&lab.folder) else {
                continue;
            };
            let count = counts.entry(&lab.folder).or_default();
            let left = PORTS - *count;
            if lab.wanted.len() > left {
                warn!("the server asks for more than {PORTS} ports of one lab");
            }
            *count += lab.wanted.len().min(left);
            for one in lab.wanted.iter().take(left) {
                let mut key = Key {
                    folder: lab.folder.clone(),
                    machine: one.machine.clone(),
                    guest_port: one.guest_port,
                    port: one.port,
                    nth: 0,
                };
                while wanted.contains_key(&key) {
                    key.nth += 1;
                }
                let to = (lab.name.clone(), one.id);
                wanted.insert(key, (to, one.held, refusal(allowed, &one.port)));
            }
        }
        let mut entries = self.entries.lock_recover();
        entries.retain(|key, _| wanted.contains_key(key));
        for (key, (to, held, refusal)) in wanted {
            if let Some(entry) = entries.get(&key) {
                // One whose right has changed with a new list begins again.
                if entry._task.is_some() == refusal.is_none() {
                    *entry.place.to.lock_recover() = to;
                    continue;
                }
            }
            let place = Arc::new(Place {
                to: Mutex::new(to),
                state: Mutex::new(refusal.clone().map(|why| State::Closed { why })),
                changed: self.changed.clone(),
            });
            let task = refusal.is_none().then(|| {
                let (place, way, flows) = (place.clone(), way.clone(), self.flows.clone());
                Task(tokio::spawn(async move {
                    keep_open(key.port, held, &place, &way, &flows).await;
                }))
            });
            entries.insert(key, Entry { place, _task: task });
        }
        drop(entries);
        self.changed.send_replace(());
    }

    /// What the user has to know before a lab with these ports starts: each one
    /// that something else has.
    pub fn taken(&self, folder: &Path, ports: &BTreeSet<Port>) -> Vec<String> {
        let entries = self.entries.lock_recover();
        let is_own = |port: &Port| {
            let mut own = entries.keys().filter(|key| key.folder == folder);
            own.any(|key| key.port.port == port.port && key.port.transport == port.transport)
        };
        let ports = ports.iter().filter(|port| !is_own(port));
        ports
            .filter_map(|port| {
                let number = port.port?;
                let error = bind(port, number).err()?;
                Some(reason(port, number, &error))
            })
            .collect()
    }
}

enum Socket {
    Tcp(TcpListener),
    Udp(UdpSocket),
}

impl Socket {
    fn port(&self) -> io::Result<u16> {
        let address = match self {
            Self::Tcp(listener) => listener.local_addr(),
            Self::Udp(socket) => socket.local_addr(),
        };
        Ok(address?.port())
    }
}

fn bind(port: &Port, number: u16) -> io::Result<Socket> {
    let address = SocketAddr::from((port.bind, number));
    match port.transport {
        Transport::Tcp => {
            let listener = TcpListener::from_std(bind_tcp(address)?)?;
            Ok(Socket::Tcp(listener))
        }
        Transport::Udp => {
            let socket = std::net::UdpSocket::bind(address)?;
            socket.set_nonblocking(true)?;
            Ok(Socket::Udp(UdpSocket::from_std(socket)?))
        }
    }
}

fn reason(port: &Port, number: u16, error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AddrInUse => format!("port {number} is taken by another program"),
        io::ErrorKind::PermissionDenied => {
            format!("only root may open port {number}, because it is below 1024")
        }
        io::ErrorKind::AddrNotAvailable => {
            format!("there is no address {} (`bind`)", port.bind)
        }
        _ => format!("port {number} does not open: {error}"),
    }
}

/// Opens the port, again and again while something else has it, and serves it.
async fn keep_open(
    port: Port,
    held: Option<u16>,
    place: &Place,
    way: &Arc<impl Way>,
    flows: &Arc<Semaphore>,
) {
    let mut held = held;
    loop {
        // The last one that a free port had, and then any.
        let first = port.port.or(held.take()).unwrap_or(0);
        let mut socket = bind(&port, first).map_err(|error| (first, error));
        if socket.is_err() && port.port.is_none() {
            socket = bind(&port, 0).map_err(|error| (0, error));
        }
        let (why, pause) = match socket {
            Ok(socket) => match serve(socket, port.bind, place, way, flows).await {
                Ok(why) => (why, WINDOWS_AGAIN),
                Err(error) => (format!("the port does not open: {error}"), AGAIN),
            },
            Err((number, error)) => (reason(&port, number, &error), AGAIN),
        };
        let state = State::Closed { why };
        if place.state.lock_recover().as_ref() != Some(&state) {
            info!("a forward is not open: {state:?}");
            place.set(state);
        }
        // Any other free port can be tried at once.
        if port.port.is_some() {
            sleep(pause).await;
        } else {
            sleep(Duration::from_secs(1)).await;
        }
    }
}

/// Serves the port. It comes back only when a program of Windows has it.
async fn serve(
    socket: Socket,
    bind: Ipv4Addr,
    place: &Place,
    way: &Arc<impl Way>,
    flows: &Arc<Semaphore>,
) -> io::Result<String> {
    let number = socket.port()?;
    let mut early = Vec::new();
    if let Socket::Tcp(listener) = &socket
        && (bind.is_loopback() || bind.is_unspecified())
        && let Some(curl) = windows::asker().await
    {
        let ask = |url| windows::curl(curl, url);
        let (reached, others) = windows::who_answers(listener, ask).await?;
        early = others;
        match reached {
            Reached::Here => {}
            Reached::Another => {
                return Ok(format!("port {number} is taken by a program of Windows"));
            }
            Reached::Nobody => warn!("Windows does not reach port {number} of this WSL"),
        }
    }
    info!("a forward is open on {bind}:{number}");
    place.set(State::Open { port: number });
    match socket {
        Socket::Tcp(listener) => serve_tcp(listener, early, place, way, flows).await,
        Socket::Udp(socket) => serve_udp(socket, place, way, flows).await,
    }
}

async fn serve_tcp(
    listener: TcpListener,
    early: Vec<TcpStream>,
    place: &Place,
    way: &Arc<impl Way>,
    flows: &Arc<Semaphore>,
) -> io::Result<String> {
    let mut errors = AcceptErrors::default();
    // They end with the port.
    let mut connections = JoinSet::new();
    let mut early = early.into_iter();
    loop {
        while connections.try_join_next().is_some() {}
        let stream = match early.next() {
            Some(stream) => stream,
            None => match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(error) => {
                    errors.failed("a forward", &error).await;
                    continue;
                }
            },
        };
        errors.accepted();
        // At the limit it is closed at once, as with a local forward.
        if let Ok(flow) = flows.clone().try_acquire_owned() {
            connections.spawn(connection(stream, place.address(), way.clone(), flow));
        }
    }
}

async fn connection(
    mut stream: TcpStream,
    address: String,
    way: Arc<impl Way>,
    _flow: OwnedSemaphorePermit,
) {
    let _ = stream.set_nodelay(true);
    let Some(mut channel) = way.open(address).await else {
        return;
    };
    let done = copy_bidirectional_with_sizes(&mut stream, &mut channel, PIECE, PIECE).await;
    if let Err(error) = done {
        debug!("a connection to a forward has ended: {error}");
        // The program has to see that the end is missing, so this is a reset and
        // no end.
        let _ = SockRef::from(&stream).set_linger(Some(Duration::ZERO));
    }
}

async fn serve_udp(
    socket: UdpSocket,
    place: &Place,
    way: &Arc<impl Way>,
    flows: &Arc<Semaphore>,
) -> io::Result<String> {
    let socket = Arc::new(socket);
    let mut errors = AcceptErrors::default();
    let mut peers: BTreeMap<SocketAddr, mpsc::Sender<Vec<u8>>> = BTreeMap::new();
    let mut tasks = JoinSet::new();
    let mut buffer = vec![0; usize::from(u16::MAX)];
    loop {
        while tasks.try_join_next().is_some() {}
        let (count, peer) = match socket.recv_from(&mut buffer).await {
            Ok(received) => received,
            Err(error) => {
                errors.failed_operation("a forward", "recv", &error).await;
                continue;
            }
        };
        errors.accepted();
        let known = peers.get(&peer).filter(|peer| !peer.is_closed());
        let to_peer = match known {
            Some(peer) => peer.clone(),
            None => {
                peers.retain(|_, peer| !peer.is_closed());
                let Ok(flow) = flows.clone().try_acquire_owned() else {
                    continue;
                };
                let (send, from_peer) = mpsc::channel(DATAGRAMS);
                let (socket, way, address) = (socket.clone(), way.clone(), place.address());
                tasks.spawn(async move {
                    let _flow = flow;
                    let Some(channel) = way.open(address).await else {
                        return;
                    };
                    let back = |datagram: Vec<u8>| {
                        let socket = &socket;
                        async move {
                            // The peer can be gone. Then nothing more comes from it.
                            let _ = socket.send_to(&datagram, peer).await;
                            Ok(())
                        }
                    };
                    let _ = carry_datagrams(channel, from_peer, back, PEER_IDLE).await;
                });
                peers.insert(peer, send.clone());
                send
            }
        };
        // One slow peer never holds the others up.
        let _ = to_peer.try_send(buffer[..count].to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_ports::Wanted;

    fn port(bind: [u8; 4], port: Option<u16>, transport: Transport) -> Port {
        Port {
            bind: bind.into(),
            port,
            transport,
        }
    }

    const HOME: [u8; 4] = [127, 0, 0, 1];
    const ALL: [u8; 4] = [0, 0, 0, 0];

    #[test]
    fn pf3_the_server_cannot_open_more_than_the_lab_file_and_a_script_may() {
        use Transport::{Tcp, Udp};
        let allowed = BTreeSet::from([
            port(ALL, Some(8080), Tcp),
            port(HOME, Some(80), Tcp),
            port(ALL, None, Tcp),
        ]);
        for good in [
            port(ALL, Some(8080), Tcp),
            port(HOME, Some(80), Tcp),
            port(ALL, None, Tcp),
            // As a script opens them.
            port(HOME, Some(8080), Tcp),
            port(HOME, None, Udp),
        ] {
            assert_eq!(refusal(&allowed, &good), None, "{good:?}");
        }
        for bad in [
            port(ALL, Some(8081), Tcp),
            port(ALL, Some(8080), Udp),
            port([192, 168, 1, 2], Some(8080), Tcp),
            port(HOME, Some(81), Tcp),
            port(HOME, Some(80), Udp),
            port(ALL, None, Udp),
        ] {
            let why = refusal(&allowed, &bad).unwrap();
            assert!(why.contains("does not ask for"), "{why}");
        }
    }

    struct NoWay;

    impl Way for NoWay {
        async fn open(&self, _: String) -> Option<Channel> {
            None
        }
    }

    #[tokio::test]
    async fn pf3_one_lab_gets_no_more_ports_when_the_server_names_it_again() {
        let lab = |folder: &str, count| LabPorts {
            name: "demo".into(),
            folder: folder.into(),
            wanted: (0..count)
                .map(|id| Wanted {
                    id,
                    machine: "web".into(),
                    guest_port: 80,
                    // The lab file does not ask for it, so nothing opens here.
                    port: port(ALL, None, Transport::Tcp),
                    held: None,
                })
                .collect(),
        };
        let folders = ["/one", "/two"].map(|folder| (folder.into(), BTreeSet::new()));
        let ports = Ports::new();
        let labs = [
            lab("/one", 200),
            lab("/one", 200),
            lab("/one", 200),
            lab("/two", 10),
        ];
        ports.set(&labs, &Allowed::from(folders), &Arc::new(NoWay));
        let entries = ports.entries.lock_recover();
        let of = |folder| {
            let keys = entries.keys();
            keys.filter(|key| key.folder == Path::new(folder)).count()
        };
        assert_eq!((of("/one"), of("/two")), (PORTS, 10));
    }

    #[tokio::test]
    async fn a_port_that_does_not_open_has_a_clear_reason() {
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let number = other.local_addr().unwrap().port();
        let taken = port(HOME, Some(number), Transport::Tcp);
        let error = bind(&taken, number).err().unwrap();
        assert_eq!(
            reason(&taken, number, &error),
            format!("port {number} is taken by another program")
        );
        // An address for documentation, which no machine has.
        let foreign = port([192, 0, 2, 1], Some(0), Transport::Udp);
        let error = bind(&foreign, 0).err().unwrap();
        let why = reason(&foreign, 0, &error);
        assert!(why.contains("no address 192.0.2.1"), "{why}");
        let ports = Ports::new();
        let asked = BTreeSet::from([taken, port(HOME, None, Transport::Tcp)]);
        assert_eq!(ports.taken(Path::new("/lab"), &asked).len(), 1);
        drop(other);
        assert!(ports.taken(Path::new("/lab"), &asked).is_empty());
    }
}
