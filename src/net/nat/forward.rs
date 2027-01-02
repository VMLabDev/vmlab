//! Port forwarding (PRD §9.8): host listeners proxied into guests through
//! the NAT engine's active-open primitives. Works without privileges for
//! any host port the daemon user may bind.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream, UdpSocket, UnixListener, UnixStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use super::NatEngine;
use crate::client_ports::{PEER_IDLE, carry_datagrams};
use crate::net::accept::AcceptErrors;
use crate::sync::LockRecover as _;

async fn udp_receive(
    errors: &mut AcceptErrors,
    result: std::io::Result<(usize, SocketAddr)>,
) -> Option<(usize, SocketAddr)> {
    match result {
        Ok(packet) => {
            errors.accepted();
            Some(packet)
        }
        Err(e) => {
            errors.failed_operation("udp forward", "recv", &e).await;
            None
        }
    }
}

#[tokio::test(start_paused = true)]
async fn udp_receive_pauses_after_each_error_only() {
    let mut errors = AcceptErrors::default();
    let start = tokio::time::Instant::now();
    for _ in 0..2 {
        let error = std::io::Error::other("receive failed");
        assert!(udp_receive(&mut errors, Err(error)).await.is_none());
    }
    let packet = (0, SocketAddr::from(([127, 0, 0, 1], 1234)));
    assert_eq!(udp_receive(&mut errors, Ok(packet)).await, Some(packet));
    assert_eq!(start.elapsed(), crate::net::accept::PAUSE * 2);
}

/// A listener whose connections go to a guest: a port of the host, or the
/// private socket of a forward that opens on a client of this server
/// (PRD §23.8).
pub trait Accept: Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static;

    /// The next connection, and who opened it when that is an address.
    fn next(
        &self,
    ) -> impl Future<Output = std::io::Result<(Self::Stream, Option<SocketAddr>)>> + Send;
}

impl Accept for TcpListener {
    type Stream = TcpStream;

    async fn next(&self) -> std::io::Result<(TcpStream, Option<SocketAddr>)> {
        let (stream, peer) = self.accept().await?;
        Ok((stream, Some(peer)))
    }
}

/// A listener, after connections that came before its forward took them.
struct After {
    early: std::sync::Mutex<VecDeque<TcpStream>>,
    listener: TcpListener,
}

impl Accept for After {
    type Stream = TcpStream;

    async fn next(&self) -> std::io::Result<(TcpStream, Option<SocketAddr>)> {
        let early = self.early.lock_recover().pop_front();
        match early {
            Some(stream) => {
                let peer = stream.peer_addr().ok();
                Ok((stream, peer))
            }
            None => self.listener.next().await,
        }
    }
}

impl Accept for UnixListener {
    type Stream = UnixStream;

    async fn next(&self) -> std::io::Result<(UnixStream, Option<SocketAddr>)> {
        Ok((self.accept().await?.0, None))
    }
}

/// Removes the socket of a forward with its task.
struct SocketFile(PathBuf);

impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Spawners tying host sockets to guest endpoints via a [`NatEngine`].
pub struct PortForwarder;

/// A UDP forward's remote peer that sends nothing and gets nothing back for
/// this long is dropped, with its engine flow and gateway port. The same
/// expiry as an outbound UDP flow.
const UDP_PEER_IDLE: Duration = Duration::from_secs(60);

/// Each peer holds a gateway port and two tasks. Leave room for other
/// hosts even when one sender cycles through its source ports.
pub(super) const MAX_UDP_PER_SOURCE: usize = 32;
pub(super) const MAX_UDP_PER_FORWARD: usize = 128;

/// How many connections one TCP forward holds at once (review networking-2
/// F28). Each is a host socket, a task, a pipe and a vTCP flow of the lab
/// daemon for as long as its peer keeps it, and whoever reaches the listener
/// opens them. A connection past the limit is accepted and closed at once.
/// Every forward of a segment together holds no more than the engine's
/// [`super::MAX_FORWARDED_TCP`], so this is the share one forward may take
/// of it.
pub(super) const MAX_TCP_PER_FORWARD: usize = 128;

/// A non-blocking TCP listener on `listen`, bound the way
/// [`TcpListener::bind`] binds one (`SO_REUSEADDR`, so a port whose last
/// connections sit in `TIME_WAIT` can be listened on again) but
/// synchronously, so the caller learns whether it got the port.
pub(crate) fn bind_tcp(listen: SocketAddr) -> std::io::Result<std::net::TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(
        Domain::for_address(listen),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&listen.into())?;
    socket.listen(1024)?;
    Ok(socket.into())
}

impl PortForwarder {
    /// Listen on `listen`; every accepted TCP connection becomes a vTCP
    /// active open to `guest_ip:guest_port` with bytes copied both ways, up
    /// to [`MAX_TCP_PER_FORWARD`] at once.
    ///
    /// The bind happens here, before the task is spawned, so a port that is
    /// already taken is the caller's error to report rather than a warning
    /// inside a task nobody awaits. Returns the address actually bound,
    /// which differs from `listen` when it asks for port 0.
    pub fn spawn_tcp_forward(
        listen: SocketAddr,
        engine: Arc<NatEngine>,
        guest_ip: Ipv4Addr,
        guest_port: u16,
    ) -> std::io::Result<(JoinHandle<()>, SocketAddr)> {
        let listener = TcpListener::from_std(bind_tcp(listen)?)?;
        let bound = listener.local_addr()?;
        let question = crate::wsl::ports::question(bound);
        let handle = tokio::spawn(async move {
            let early = match question {
                Some(question) => question.ask(&listener).await,
                None => Vec::new(),
            };
            let listener = After {
                early: early.into_iter().collect::<VecDeque<_>>().into(),
                listener,
            };
            Self::serve_tcp(listener, engine, guest_ip, guest_port).await;
        });
        Ok((handle, bound))
    }

    /// As [`Self::spawn_tcp_forward`] but on an already-bound listener
    /// (lets callers bind port 0 and learn the port first).
    pub async fn serve_tcp(
        listener: impl Accept,
        engine: Arc<NatEngine>,
        guest_ip: Ipv4Addr,
        guest_port: u16,
    ) {
        info!(%guest_ip, guest_port, "tcp forward up");
        let mut errors = AcceptErrors::default();
        let own = Arc::new(Semaphore::new(MAX_TCP_PER_FORWARD));
        // Whether the last connection was refused, so that a run of
        // refusals is one warning.
        let mut full = false;
        loop {
            let (mut sock, peer) = match listener.next().await {
                Ok(a) => a,
                Err(e) => {
                    errors.failed("tcp forward", &e).await;
                    continue;
                }
            };
            errors.accepted();
            // A slot of this forward and one of the engine, both held by the
            // connection's task until it ends.
            let slots = own
                .clone()
                .try_acquire_owned()
                .ok()
                .zip(engine.forwarded_tcp.clone().try_acquire_owned().ok());
            let Some(slots) = slots else {
                if !full {
                    full = true;
                    warn!(
                        ?peer, %guest_ip, guest_port,
                        "tcp forward: at its connection limit, closing new connections until one ends"
                    );
                }
                // Dropping `sock` closes it.
                continue;
            };
            full = false;
            let engine = engine.clone();
            tokio::spawn(async move {
                let _slots = slots;
                match engine.open_tcp_to_guest(guest_ip, guest_port).await {
                    Ok(mut guest) => {
                        let _ = tokio::io::copy_bidirectional(&mut sock, &mut guest).await;
                    }
                    Err(e) => {
                        debug!(?peer, error = %e, "tcp forward: guest open failed");
                        // Dropping `sock` closes the host side.
                    }
                }
            });
        }
    }

    /// Listen on a private unix socket for a forward that opens on a client of
    /// this server. Each connection to it is one TCP connection, or one peer of a
    /// UDP forward with its datagrams.
    pub(crate) fn spawn_socket_forward(
        socket: &Path,
        engine: Arc<NatEngine>,
        guest_ip: Ipv4Addr,
        guest_port: u16,
        is_udp: bool,
    ) -> std::io::Result<JoinHandle<()>> {
        let listener = crate::labd::one_shot::bind_private(socket)?;
        let file = SocketFile(socket.to_owned());
        Ok(tokio::spawn(async move {
            let _file = file;
            if is_udp {
                Self::serve_datagrams(listener, engine, guest_ip, guest_port).await;
            } else {
                Self::serve_tcp(listener, engine, guest_ip, guest_port).await;
            }
        }))
    }

    async fn serve_datagrams(
        listener: UnixListener,
        engine: Arc<NatEngine>,
        guest_ip: Ipv4Addr,
        guest_port: u16,
    ) {
        let mut errors = AcceptErrors::default();
        let places = Arc::new(Semaphore::new(MAX_UDP_PER_FORWARD));
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(e) => {
                    errors.failed("udp forward", &e).await;
                    continue;
                }
            };
            errors.accepted();
            let Ok(place) = places.clone().try_acquire_owned() else {
                continue;
            };
            match engine.udp_bind_guest_flow(guest_ip, guest_port) {
                Ok((to_guest, from_guest)) => {
                    tokio::spawn(async move {
                        let _place = place;
                        let to = |datagram| {
                            let sent = to_guest.send(datagram);
                            async { sent.await.map_err(std::io::Error::other) }
                        };
                        let _ = carry_datagrams(stream, from_guest, to, PEER_IDLE).await;
                    });
                }
                Err(e) => warn!(error = %e, "udp forward: no flow for a peer"),
            }
        }
    }

    /// Listen for UDP on `listen`; each distinct remote source address is
    /// mapped to its own engine-side guest flow so replies return to the
    /// right peer. Binds before spawning, as [`Self::spawn_tcp_forward`].
    pub fn spawn_udp_forward(
        listen: SocketAddr,
        engine: Arc<NatEngine>,
        guest_ip: Ipv4Addr,
        guest_port: u16,
    ) -> std::io::Result<(JoinHandle<()>, SocketAddr)> {
        let sock = std::net::UdpSocket::bind(listen)?;
        sock.set_nonblocking(true)?;
        let sock = UdpSocket::from_std(sock)?;
        let bound = sock.local_addr()?;
        let handle = tokio::spawn(Self::serve_udp(sock, engine, guest_ip, guest_port));
        Ok((handle, bound))
    }

    /// As [`Self::spawn_udp_forward`] but on an already-bound socket.
    pub async fn serve_udp(
        sock: UdpSocket,
        engine: Arc<NatEngine>,
        guest_ip: Ipv4Addr,
        guest_port: u16,
    ) {
        Self::serve_udp_with_idle(sock, engine, guest_ip, guest_port, UDP_PEER_IDLE).await
    }

    /// [`Self::serve_udp`] with the peer idle expiry given, so a test need
    /// not wait a minute.
    ///
    /// Each remote peer gets one task that carries both directions over its
    /// own engine flow and ends after `idle` without traffic either way.
    /// Ending drops the flow, which frees its gateway port, so peers that
    /// come and go do not exhaust the ephemeral range.
    pub(super) async fn serve_udp_with_idle(
        sock: UdpSocket,
        engine: Arc<NatEngine>,
        guest_ip: Ipv4Addr,
        guest_port: u16,
        idle: Duration,
    ) {
        info!(addr = ?sock.local_addr().ok(), %guest_ip, guest_port, "udp forward up");
        let sock = Arc::new(sock);
        let mut remotes: HashMap<SocketAddr, mpsc::Sender<Vec<u8>>> = HashMap::new();
        let mut buf = vec![0u8; 65535];
        let mut errors = AcceptErrors::default();
        loop {
            let Some((n, from)) = udp_receive(&mut errors, sock.recv_from(&mut buf).await).await
            else {
                continue;
            };
            let tx = match remotes.get(&from) {
                Some(tx) if !tx.is_closed() => tx.clone(),
                _ => {
                    // Forget the peers whose task has ended before adding one.
                    remotes.retain(|_, tx| !tx.is_closed());
                    let same_ip = remotes.keys().filter(|p| p.ip() == from.ip()).count();
                    if remotes.len() >= MAX_UDP_PER_FORWARD || same_ip >= MAX_UDP_PER_SOURCE {
                        continue;
                    }
                    let (to_guest, from_guest) =
                        match engine.udp_bind_guest_flow(guest_ip, guest_port) {
                            Ok(flow) => flow,
                            Err(e) => {
                                warn!(%from, error = %e, "udp forward: datagram dropped");
                                continue;
                            }
                        };
                    let (to_peer, from_peer) = mpsc::channel(64);
                    tokio::spawn(Self::udp_peer(
                        sock.clone(),
                        from,
                        from_peer,
                        to_guest,
                        from_guest,
                        idle,
                    ));
                    remotes.insert(from, to_peer.clone());
                    to_peer
                }
            };
            // Never stall the shared socket on one peer's backlog.
            if let Ok(slot) = tx.try_reserve() {
                slot.send(buf[..n].to_vec());
            }
        }
    }

    /// One remote peer of a UDP forward: its datagrams to the guest, the
    /// guest's replies back to it, until `idle` passes with neither.
    async fn udp_peer(
        sock: Arc<UdpSocket>,
        peer: SocketAddr,
        mut from_peer: mpsc::Receiver<Vec<u8>>,
        to_guest: mpsc::Sender<Vec<u8>>,
        mut from_guest: mpsc::Receiver<Vec<u8>>,
        idle: Duration,
    ) {
        loop {
            tokio::select! {
                got = from_peer.recv() => match got {
                    Some(payload) => {
                        if to_guest.send(payload).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                },
                got = from_guest.recv() => match got {
                    Some(payload) => {
                        let _ = sock.send_to(&payload, peer).await;
                    }
                    None => break,
                },
                () = tokio::time::sleep(idle) => {
                    debug!(%peer, "udp forward: peer idle, expiring");
                    break;
                }
            }
        }
    }
}
