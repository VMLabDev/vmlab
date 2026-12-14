//! The per-segment userspace L2 switch (PRD §9.1).
//!
//! Every VM NIC attaches as a port over a QEMU stream-socket netdev; daemon
//! services (DHCP/DNS/NAT) attach as channel ports, and so do trunks to
//! another switch of the same segment. The switch does MAC-learning
//! forwarding between ports, honours private-VLAN-style port isolation, and
//! exposes an ingress hook seam for later L3 rule enforcement.
//!
//! Isolation holds across a trunk because a frame on a trunk says where it
//! came from. A frame that leaves on a [`PortClass::Trunk`] port carries an
//! origin tag after its MAC addresses: the ethertype [`TRUNK_TAG_ETHERTYPE`]
//! and two bytes naming the class of the port it first entered a switch on.
//! The switch at the far end removes the tag and applies the delivery rule
//! of that class. A frame from a service port travels without a tag, unless
//! its own ethertype is the tag's.

use crate::sync::LockRecover;
use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Context as _;
use bytes::Bytes;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tracing::debug;

use super::fastpath;
use super::frame::{ArpView, ETHERTYPE_ARP, ETHERTYPE_IPV4, EthView, IPPROTO_UDP};
use super::framing::{self, FramingMode, Packet};
use crate::config::model::MacAddr;

/// Per-port egress queue depth. It's ethernet: a full queue drops the frame.
pub const PORT_QUEUE_CAPACITY: usize = 512;

/// Opaque switch-port identifier, unique per switch for its lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PortId(u64);

impl PortId {
    /// The raw id, used as the port's key in the fast-path BPF maps.
    pub(crate) fn raw(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for PortId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "port{}", self.0)
    }
}

/// What kind of participant a port is — drives isolation (PRD §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortClass {
    /// A VM NIC. `isolated` ports exchange frames only with [`Service`]
    /// ports (gateway/NAT), never with other guests — the private-VLAN
    /// model. Their frames cross a [`Trunk`] with their origin, so the rule
    /// holds for the guests behind it too.
    ///
    /// [`Service`]: PortClass::Service
    /// [`Trunk`]: PortClass::Trunk
    Guest { isolated: bool },
    /// A daemon-side participant: DHCP/DNS/NAT, port-forward proxy.
    Service,
    /// A link to another switch of the same segment: a lab's trunk to the
    /// supervisor's global switch, and every port of that switch. Behind it
    /// are services and guests alike, so each frame on it carries the class
    /// of the port it came from (the module doc has the format), and a MAC
    /// learned on it is not held against a guest (review F22, F26).
    Trunk,
}

/// The ethertype of the origin tag a frame carries on a trunk (IEEE 802
/// Local Experimental Ethertype 2).
pub const TRUNK_TAG_ETHERTYPE: u16 = 0x88B6;
/// Length of the origin tag: the ethertype and the origin code.
const TRUNK_TAG_LEN: usize = 4;
const ORIGIN_SERVICE: u16 = 0;
const ORIGIN_GUEST: u16 = 1;
const ORIGIN_GUEST_ISOLATED: u16 = 2;

/// Does `frame` carry the tag's ethertype where its own ethertype would be?
fn has_trunk_tag(frame: &[u8]) -> bool {
    frame.len() >= 12 + TRUNK_TAG_LEN
        && u16::from_be_bytes([frame[12], frame[13]]) == TRUNK_TAG_ETHERTYPE
}

/// `frame` as it travels on a trunk, for a frame that entered a switch on a
/// port of class `origin`. `None` where it travels as it is: a service's
/// frame whose ethertype cannot be taken for a tag.
fn trunk_tagged(frame: &[u8], origin: &PortClass) -> Option<Bytes> {
    let code = match origin {
        PortClass::Guest { isolated: true } => ORIGIN_GUEST_ISOLATED,
        PortClass::Guest { isolated: false } => ORIGIN_GUEST,
        PortClass::Service | PortClass::Trunk if has_trunk_tag(frame) => ORIGIN_SERVICE,
        PortClass::Service | PortClass::Trunk => return None,
    };
    if frame.len() < 12 {
        return None; // a runt: the far switch drops it as this one would
    }
    let mut tagged = Vec::with_capacity(frame.len() + TRUNK_TAG_LEN);
    tagged.extend_from_slice(&frame[..12]);
    tagged.extend_from_slice(&TRUNK_TAG_ETHERTYPE.to_be_bytes());
    tagged.extend_from_slice(&code.to_be_bytes());
    tagged.extend_from_slice(&frame[12..]);
    Some(Bytes::from(tagged))
}

/// The origin of a frame read from a trunk, and the frame without its tag.
/// A frame with no tag is a service's. An origin code this switch does not
/// know is given the narrowest rule, an isolated guest's.
fn trunk_untagged(frame: Bytes) -> (PortClass, Bytes) {
    if !has_trunk_tag(&frame) {
        return (PortClass::Service, frame);
    }
    let origin = match u16::from_be_bytes([frame[14], frame[15]]) {
        ORIGIN_SERVICE => PortClass::Service,
        ORIGIN_GUEST => PortClass::Guest { isolated: false },
        _ => PortClass::Guest { isolated: true },
    };
    let mut plain = Vec::with_capacity(frame.len() - TRUNK_TAG_LEN);
    plain.extend_from_slice(&frame[..12]);
    plain.extend_from_slice(&frame[12 + TRUNK_TAG_LEN..]);
    (origin, Bytes::from(plain))
}

/// Verdict of an [`IngressHook`] for one ingress frame.
pub enum HookAction {
    /// Forward the frame unmodified.
    Pass,
    /// Drop the frame. (No in-tree hook returns this today — the L3 rules
    /// hook drops via `Inject { forward: None, .. }` — but it stays part of
    /// the seam contract and the switch tests exercise it.)
    #[allow(dead_code)]
    Drop,
    /// Forward this frame instead of the original.
    Replace(Vec<u8>),
    /// Optionally forward a frame, and queue `reply` frames back out the
    /// ingress port (e.g. a synthesised TCP RST or ICMP unreachable).
    Inject {
        forward: Option<Vec<u8>>,
        reply: Vec<Bytes>,
    },
}

/// Hook invoked on every ingress frame before learning and forwarding.
/// The seam for L3 rule enforcement (block/redirect, PRD §9.9).
pub type IngressHook = Box<dyn Fn(PortId, &PortClass, &[u8]) -> HookAction + Send + Sync>;

/// A channel-backed port handle for in-process participants.
pub struct ChannelPort {
    pub id: PortId,
    /// Frames sent here ingress the switch as if received on this port.
    pub tx: mpsc::Sender<Bytes>,
    /// Frames the switch egresses to this port.
    pub rx: mpsc::Receiver<Bytes>,
}

/// Point-in-time counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SwitchStats {
    pub ports: usize,
    /// Frames delivered to a single learned unicast destination.
    pub frames_forwarded: u64,
    /// Ingress frames flooded (unknown unicast, broadcast, multicast) that
    /// reached at least one port.
    pub frames_flooded: u64,
    /// Frames that died: hook drops, isolation drops, runts, guest frames
    /// from a service port's MAC, frames that use what another port has
    /// bound (a MAC, an address in ARP, the DHCP server role), frames too
    /// long for a trunk's tag, full or closed egress queues, and floods
    /// that reached nobody.
    pub frames_dropped: u64,
    /// Frames forwarded in-kernel by the fast path (already included in
    /// `frames_forwarded`); 0 on a pure-userspace switch.
    pub frames_offloaded: u64,
}

struct PortEntry {
    class: PortClass,
    tx: PortTx,
    config: PortConfig,
    /// The MACs learned on this port, oldest first, at most the port's
    /// limit ([`mac_limit`]). A MAC that moved to another port stays here
    /// until it is the oldest.
    learned: VecDeque<MacAddr>,
}

/// How many source MACs the switch remembers on one guest port (review F6).
/// A guest writes the source MAC of its frames, so past this a new one
/// replaces the oldest learned on that port. A frame for a MAC the switch
/// no longer remembers is flooded, as for any unknown destination.
const MAX_MACS_PER_GUEST_PORT: usize = 256;
/// The same for a service port and for a trunk, which carries every MAC of
/// the segment's far side.
const MAX_MACS_PER_SERVICE_PORT: usize = 4096;

fn mac_limit(class: &PortClass) -> usize {
    match class {
        PortClass::Guest { .. } => MAX_MACS_PER_GUEST_PORT,
        PortClass::Service | PortClass::Trunk => MAX_MACS_PER_SERVICE_PORT,
    }
}

enum PortTx {
    Packets(mpsc::Sender<Packet>),
    Frames(mpsc::Sender<Bytes>),
}

/// Out-of-band port contract: the peer's framing and network-layer MTU.
#[derive(Clone, Copy, Debug)]
pub struct PortConfig {
    pub framing: FramingMode,
    pub mtu: u16,
}

impl Default for PortConfig {
    fn default() -> Self {
        Self {
            framing: FramingMode::Raw,
            mtu: 1500,
        }
    }
}

#[derive(Default)]
struct Inner {
    ports: HashMap<PortId, PortEntry>,
    macs: HashMap<MacAddr, PortId>,
    /// What a service port holds against every other port, guest or
    /// service (review F29, F30): see [`Switch::bind_mac`],
    /// [`Switch::bind_ip`] and [`Switch::bind_dhcp_server`].
    bound_macs: HashMap<MacAddr, PortId>,
    bound_ips: HashMap<Ipv4Addr, PortId>,
    dhcp_server: Option<PortId>,
}

impl Inner {
    /// Is `port` one that may bind: a service port or a trunk?
    fn is_service(&self, port: PortId) -> bool {
        matches!(
            self.ports.get(&port),
            Some(p) if matches!(p.class, PortClass::Service | PortClass::Trunk)
        )
    }

    /// Why a frame from `port` is not that port's to send, if it is not:
    /// its source MAC, the address its ARP speaks for, or the DHCP server
    /// role belongs to another port.
    fn refusal(&self, port: PortId, src: &MacAddr, frame: &[u8]) -> Option<&'static str> {
        if self.bound_macs.get(src).is_some_and(|h| *h != port) {
            return Some("source MAC is bound to another port");
        }
        if self.bound_ips.is_empty() && self.dhcp_server.is_none() {
            return None;
        }
        let eth = EthView::parse(frame)?;
        match eth.ethertype() {
            ETHERTYPE_ARP => {
                let arp = ArpView::parse(eth.payload())?;
                self.bound_ips
                    .get(&arp.spa())
                    .is_some_and(|h| *h != port)
                    .then_some("ARP speaks for an address bound to another port")
            }
            ETHERTYPE_IPV4 if self.dhcp_server.is_some_and(|h| h != port) => {
                // Read the fixed header only: a frame the views would
                // refuse (a short or oddly sized one) must not pass as
                // "not DHCP" and still be read as an offer by a guest.
                let ip = eth.payload();
                if ip.len() < 20 || ip[0] >> 4 != 4 || ip[9] != IPPROTO_UDP {
                    return None;
                }
                // Only the first fragment carries the ports.
                if u16::from_be_bytes([ip[6], ip[7]]) & 0x1fff != 0 {
                    return None;
                }
                let udp = ip.get(usize::from(ip[0] & 0x0f) * 4..)?;
                (udp.len() >= 2 && u16::from_be_bytes([udp[0], udp[1]]) == DHCP_SERVER_PORT)
                    .then_some("DHCP server frame from a port that is not the server")
            }
            _ => None,
        }
    }
}

/// The UDP port a DHCP server sends from.
const DHCP_SERVER_PORT: u16 = 67;

/// A virtual L2 switch for one segment.
pub struct Switch {
    name: String,
    inner: Mutex<Inner>,
    hook: Mutex<Option<IngressHook>>,
    next_port: AtomicU64,
    forwarded: AtomicU64,
    flooded: AtomicU64,
    dropped: AtomicU64,
    /// Kernel fast path for this segment (PRD §9.1's substitutable
    /// backend); `None` whenever the daemon's tier probe chose userspace.
    offload: Option<Arc<fastpath::SegmentOffload>>,
}

/// May a frame that entered the segment on a port of class `origin` egress
/// a port of class `egress`? Isolated guest ports exchange frames only with
/// service ports. `origin` is never a trunk: a frame from a trunk has the
/// origin its tag names. Every frame may leave on a trunk, because the tag
/// it gets there lets the far switch apply this same rule.
fn delivery_allowed(origin: &PortClass, egress: &PortClass) -> bool {
    !matches!(
        (origin, egress),
        (PortClass::Guest { isolated: true }, PortClass::Guest { .. })
            | (PortClass::Guest { .. }, PortClass::Guest { isolated: true })
    )
}

fn is_multicast(mac: &MacAddr) -> bool {
    mac.0[0] & 0x01 != 0
}

impl Switch {
    pub fn new(name: String) -> Arc<Switch> {
        let offload = fastpath::SegmentOffload::for_segment(&name);
        Arc::new(Switch {
            name,
            inner: Mutex::new(Inner::default()),
            hook: Mutex::new(None),
            next_port: AtomicU64::new(0),
            forwarded: AtomicU64::new(0),
            flooded: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            offload,
        })
    }

    /// Install (or replace) the ingress hook. The hook runs synchronously on
    /// every ingress frame before MAC learning and forwarding.
    ///
    /// Fast-path caveat: with a kernel offload active, known unicast
    /// between two non-isolated guest stream ports is forwarded in-kernel
    /// and never reaches this hook. Everything else — broadcast/multicast,
    /// unknown MACs, and anything addressed outside the offloaded guest
    /// set (notably the gateway MAC) — always does. The L3 rules hook
    /// qualifies: it acts only on gateway-addressed IPv4. A future hook
    /// that must observe every frame has to disable the segment's offload
    /// first.
    pub fn set_ingress_hook(&self, hook: IngressHook) {
        *self.hook.lock_recover() = Some(hook);
    }

    /// Diagnostics counters; consumed by the switch tests only so far.
    /// Kernel-forwarded frames never traverse `ingress`, so the offload's
    /// counters are merged here to keep `frames_forwarded` truthful.
    #[allow(dead_code)]
    pub fn stats(&self) -> SwitchStats {
        let offloaded = self.offload.as_ref().map(|o| o.stats().0).unwrap_or(0);
        SwitchStats {
            ports: self.inner.lock_recover().ports.len(),
            frames_forwarded: self.forwarded.load(Ordering::Relaxed) + offloaded,
            frames_flooded: self.flooded.load(Ordering::Relaxed),
            frames_dropped: self.dropped.load(Ordering::Relaxed),
            frames_offloaded: offloaded,
        }
    }

    /// Attach a QEMU stream-socket connection as a port. Spawns a reader
    /// task (deframe → ingress) and a writer task (egress queue → frame).
    /// The port is removed automatically on EOF or stream error.
    #[cfg(test)]
    pub async fn add_stream_port(self: &Arc<Self>, stream: UnixStream, class: PortClass) -> PortId {
        self.add_stream_port_with_config(stream, class, PortConfig::default())
            .await
    }

    /// [`add_stream_port`](Self::add_stream_port), and a receiver that
    /// completes once the peer closes the stream (or reading it fails) and
    /// the port is gone: how a lab daemon learns that the supervisor behind
    /// a global segment's trunk went away.
    pub async fn add_stream_port_watched(
        self: &Arc<Self>,
        stream: UnixStream,
        class: PortClass,
    ) -> (PortId, tokio::sync::oneshot::Receiver<()>) {
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        let id = self
            .add_stream_port_inner(stream, class, PortConfig::default(), Some(closed_tx))
            .await;
        (id, closed_rx)
    }

    pub async fn add_stream_port_with_config(
        self: &Arc<Self>,
        stream: UnixStream,
        class: PortClass,
        config: PortConfig,
    ) -> PortId {
        self.add_stream_port_inner(stream, class, config, None)
            .await
    }

    async fn add_stream_port_inner(
        self: &Arc<Self>,
        stream: UnixStream,
        class: PortClass,
        config: PortConfig,
        closed: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> PortId {
        let id = self.alloc_port(class);
        let mut rx = self.attach(id, class, config);

        // Kernel fast path: register eligible QEMU sockets before any bytes
        // flow (VMs start paused until their ports attach, so the socket is
        // still silent and the BPF framing state machine starts on a true
        // boundary). Any failure just leaves this port on the plain path.
        let offload_tx = match (&self.offload, class, config.framing) {
            (Some(off), PortClass::Guest { isolated: false }, FramingMode::Raw) => {
                match off.add_port(id, &stream) {
                    Ok(tx) => Some(tx),
                    Err(error) => {
                        debug!(switch = %self.name, %id, %error,
                        "fast-path registration failed; port stays userspace");
                        None
                    }
                }
            }
            _ => None,
        };

        let (mut read_half, mut write_half) = stream.into_split();
        let name = self.name.clone();
        match offload_tx {
            Some(tx) => {
                // Single-writer invariant: the kernel owns this socket's
                // send path now. Userspace egress rides the dgram loopback;
                // the write half is parked in the offload so dropping it on
                // removal still EOFs QEMU.
                if let Some(off) = &self.offload {
                    off.adopt_write_half(id, write_half);
                }
                tokio::spawn(async move {
                    while let Some(packet) = rx.recv().await {
                        if let Err(error) = tx.send_frame(&packet.frame).await {
                            debug!(switch = %name, %id, %error, "offloaded port egress failed");
                            break;
                        }
                    }
                });
            }
            None => {
                let switch = Arc::clone(self);
                tokio::spawn(async move {
                    while let Some(packet) = rx.recv().await {
                        // A frame this port cannot be sent is dropped by
                        // itself, before a byte of it is written. Only a
                        // failed write ends the writer (review
                        // networking-2 F24).
                        if let Err(error) = framing::check_packet(&packet, config.framing) {
                            switch.dropped.fetch_add(1, Ordering::Relaxed);
                            debug!(switch = %name, %id, %error, "unsendable frame dropped");
                            continue;
                        }
                        if let Err(error) =
                            framing::write_packet(&mut write_half, &packet, config.framing).await
                        {
                            debug!(switch = %name, %id, %error, "stream port write failed");
                            break;
                        }
                    }
                });
            }
        }

        let switch = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                match framing::read_packet(&mut read_half, config.framing).await {
                    Ok(Some(packet)) => switch.ingress_packet(id, packet),
                    Ok(None) => {
                        debug!(switch = %switch.name, %id, "stream port EOF");
                        break;
                    }
                    Err(error) => {
                        debug!(switch = %switch.name, %id, %error, "stream port read failed");
                        break;
                    }
                }
            }
            switch.remove_port(id);
            if let Some(closed) = closed {
                let _ = closed.send(());
            }
        });

        id
    }

    /// Attach an in-process participant (DHCP/DNS/NAT service, trunk) as a
    /// port. The port is removed automatically when the returned `tx` is
    /// dropped.
    pub fn add_channel_port(self: &Arc<Self>, class: PortClass) -> ChannelPort {
        self.add_channel_port_with_mtu(class, 1500)
    }

    /// Raw participants receive complete, checksummed packets at their MTU.
    pub fn add_channel_port_with_mtu(self: &Arc<Self>, class: PortClass, mtu: u16) -> ChannelPort {
        let id = self.alloc_port(class);
        let (egress_tx, egress_rx) = mpsc::channel(PORT_QUEUE_CAPACITY);
        let (ingress_tx, mut ingress_rx) = mpsc::channel::<Bytes>(PORT_QUEUE_CAPACITY);
        self.inner.lock_recover().ports.insert(
            id,
            PortEntry {
                class,
                tx: PortTx::Frames(egress_tx),
                config: PortConfig {
                    framing: FramingMode::Raw,
                    mtu,
                },
                learned: VecDeque::new(),
            },
        );

        let switch = Arc::clone(self);
        tokio::spawn(async move {
            while let Some(frame) = ingress_rx.recv().await {
                switch.ingress(id, frame);
            }
            switch.remove_port(id);
        });

        ChannelPort {
            id,
            tx: ingress_tx,
            rx: egress_rx,
        }
    }

    /// Put `mac` on the service or trunk port `port` before that port has sent a
    /// frame, and hold it there: a frame from any other port, guest or
    /// service, with `mac` as its source is dropped and moves nothing
    /// (review F9, F30). The gateway binds its own MAC this way, and a
    /// trunk the MAC of the gateway behind it. Does nothing for a port that
    /// is gone or is a guest's.
    pub fn bind_mac(&self, port: PortId, mac: MacAddr) {
        let mut inner = self.inner.lock_recover();
        if !inner.is_service(port) {
            return;
        }
        inner.bound_macs.insert(mac, port);
        let prev = inner.macs.insert(mac, port);
        if prev != Some(port)
            && let Some(off) = &self.offload
        {
            off.relearn(mac, port);
        }
    }

    /// Hold the IPv4 address `ip` for the service port `port`: an ARP frame
    /// from any other port that names `ip` as its sender address is dropped
    /// (review F29). The gateway holds its own address this way, so no
    /// guest answers for it. Does nothing for a port that is gone or is a
    /// guest's.
    ///
    /// Fast-path caveat: as for the ingress hook, a known-unicast frame
    /// between two offloaded guest ports is forwarded in-kernel and is not
    /// checked here. A broadcast, and the first frame to any MAC, is.
    pub fn bind_ip(&self, port: PortId, ip: Ipv4Addr) {
        let mut inner = self.inner.lock_recover();
        if inner.is_service(port) {
            inner.bound_ips.insert(ip, port);
        }
    }

    /// Make the service port `port` the one DHCP server of the segment: an
    /// IPv4 frame from any other port with UDP source port 67 is dropped
    /// (review F29). Only a gateway that serves DHCP asks for this, so a
    /// segment with `dhcp = false` keeps a guest's own server. The same
    /// fast-path caveat as [`bind_ip`](Self::bind_ip). Does nothing for a
    /// port that is gone or is a guest's.
    pub fn bind_dhcp_server(&self, port: PortId) {
        let mut inner = self.inner.lock_recover();
        if inner.is_service(port) {
            inner.dhcp_server = Some(port);
        }
    }

    /// Detach a port and purge every MAC learned on it (kernel fast-path
    /// state included) and everything bound to it. Idempotent.
    pub fn remove_port(&self, id: PortId) {
        let purged = {
            let mut inner = self.inner.lock_recover();
            if inner.ports.remove(&id).is_none() {
                return;
            }
            let purged: Vec<MacAddr> = inner
                .macs
                .iter()
                .filter(|(_, p)| **p == id)
                .map(|(m, _)| *m)
                .collect();
            inner.macs.retain(|_, p| *p != id);
            inner.bound_macs.retain(|_, p| *p != id);
            inner.bound_ips.retain(|_, p| *p != id);
            if inner.dhcp_server == Some(id) {
                inner.dhcp_server = None;
            }
            debug!(switch = %self.name, %id, "port removed");
            purged
        };
        if let Some(off) = &self.offload {
            off.remove_port(id, &purged);
        }
    }

    /// Bind a unix listener and accept QEMU stream-netdev connections as
    /// ports of the given class until the returned task is aborted. A stale
    /// socket file at the path is replaced.
    pub async fn listen_unix(
        self: &Arc<Self>,
        socket_path: &Path,
        class: PortClass,
    ) -> anyhow::Result<tokio::task::JoinHandle<()>> {
        self.listen_unix_with_config(socket_path, class, PortConfig::default())
            .await
    }

    pub async fn listen_unix_with_config(
        self: &Arc<Self>,
        socket_path: &Path,
        class: PortClass,
        config: PortConfig,
    ) -> anyhow::Result<tokio::task::JoinHandle<()>> {
        match std::fs::remove_file(socket_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("removing stale socket {}", socket_path.display()));
            }
        }
        let listener = tokio::net::UnixListener::bind(socket_path)
            .with_context(|| format!("binding switch socket {}", socket_path.display()))?;
        let switch = Arc::clone(self);
        Ok(tokio::spawn(async move {
            loop {
                let stream = switch
                    .accept_stream(|| async { Ok(listener.accept().await?.0) })
                    .await;
                let id = switch
                    .add_stream_port_with_config(stream, class, config)
                    .await;
                debug!(switch = %switch.name, %id, "accepted stream port");
            }
        }))
    }

    // -- internals ----------------------------------------------------------

    async fn accept_stream<F>(&self, mut accept: impl FnMut() -> F) -> UnixStream
    where
        F: Future<Output = std::io::Result<UnixStream>>,
    {
        let mut errors = super::accept::AcceptErrors::default();
        loop {
            match accept().await {
                Ok(stream) => return stream,
                Err(error) => errors.failed(&self.name, &error).await,
            }
        }
    }

    fn alloc_port(&self, class: PortClass) -> PortId {
        let id = PortId(self.next_port.fetch_add(1, Ordering::Relaxed));
        debug!(switch = %self.name, %id, ?class, "port allocated");
        id
    }

    /// Register the port in the table and return its egress receiver.
    fn attach(&self, id: PortId, class: PortClass, config: PortConfig) -> mpsc::Receiver<Packet> {
        let (tx, rx) = mpsc::channel(PORT_QUEUE_CAPACITY);
        self.inner.lock_recover().ports.insert(
            id,
            PortEntry {
                class,
                tx: PortTx::Packets(tx),
                config,
                learned: VecDeque::new(),
            },
        );
        rx
    }

    /// Process one frame received on `port`: hook, learn, forward.
    fn ingress(&self, port: PortId, frame: Bytes) {
        self.ingress_packet(port, Packet::raw(frame));
    }

    fn ingress_packet(&self, port: PortId, mut packet: Packet) {
        let (ingress_class, mtu) = {
            let inner = self.inner.lock_recover();
            match inner.ports.get(&port) {
                Some(p) => (p.class, p.config.mtu),
                None => return, // port already gone
            }
        };

        // Where the frame entered the segment: this port, or for a trunk
        // the port its tag names. The hook and the rest see no tag.
        let origin = if ingress_class == PortClass::Trunk {
            let (origin, frame) = trunk_untagged(std::mem::take(&mut packet.frame));
            packet.frame = frame;
            origin
        } else {
            ingress_class
        };

        // Ingress hook (rule enforcement seam).
        let action = {
            let hook = self.hook.lock_recover();
            match hook.as_ref() {
                Some(h) => h(port, &ingress_class, &packet.frame),
                None => HookAction::Pass,
            }
        };
        let forward = match action {
            HookAction::Pass => vec![packet],
            HookAction::Drop => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                Vec::new()
            }
            HookAction::Replace(f) => self.rewritten(&packet, f, mtu),
            HookAction::Inject { forward, reply } => {
                if !reply.is_empty() {
                    let inner = self.inner.lock_recover();
                    if let Some(p) = inner.ports.get(&port) {
                        for r in reply {
                            self.deliver(p, &Packet::raw(r), &PortClass::Service);
                        }
                    }
                }
                forward
                    .map(|frame| self.rewritten(&packet, frame, mtu))
                    .unwrap_or_default()
            }
        };

        for packet in forward {
            self.forward_packet(port, origin, packet);
        }
    }

    fn rewritten(&self, original: &Packet, frame: Vec<u8>, mtu: u16) -> Vec<Packet> {
        if original.header.gso_type == vmlab_hv_proto::net::GSO_NONE {
            // Raw hooks calculate complete transport checksums on replacement.
            return vec![Packet::raw(Bytes::from(frame))];
        }
        match original.header.segments(&frame, mtu) {
            Ok(frames) => frames
                .into_iter()
                .map(|frame| Packet::raw(Bytes::from(frame)))
                .collect(),
            Err(_) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                Vec::new()
            }
        }
    }

    /// Queue `packet`, which entered the segment on a port of class
    /// `origin`, on the port `entry`. A trunk gets it with its origin tag.
    fn deliver(&self, entry: &PortEntry, packet: &Packet, origin: &PortClass) -> bool {
        let packets = if entry.class == PortClass::Trunk {
            self.for_trunk(entry, packet, origin)
        } else {
            packet
                .for_port(entry.config.framing, entry.config.mtu)
                .map_err(drop)
        };
        let Ok(packets) = packets else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        let mut delivered = false;
        for packet in packets {
            let sent = match &entry.tx {
                PortTx::Packets(tx) => tx.try_send(packet).is_ok(),
                PortTx::Frames(tx) => tx.try_send(packet.frame).is_ok(),
            };
            if sent {
                delivered = true;
            } else {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        delivered
    }

    /// `packet` as the trunk port `entry` sends it: whole frames at the
    /// port's MTU, each with its origin tag where it needs one. The tag is
    /// added after segmentation, so it is no part of the MTU.
    fn for_trunk(
        &self,
        entry: &PortEntry,
        packet: &Packet,
        origin: &PortClass,
    ) -> Result<Vec<Packet>, ()> {
        let mut out = Vec::new();
        for plain in packet
            .for_port(FramingMode::Raw, entry.config.mtu)
            .map_err(drop)?
        {
            let Some(tagged) = trunk_tagged(&plain.frame, origin) else {
                out.push(plain);
                continue;
            };
            if tagged.len() > framing::MAX_FRAME_LEN {
                return Err(());
            }
            out.push(Packet::raw(tagged));
        }
        let mut framed = Vec::with_capacity(out.len());
        for packet in out {
            framed.extend(
                packet
                    .for_port(entry.config.framing, entry.config.mtu)
                    .map_err(drop)?,
            );
        }
        Ok(framed)
    }

    /// Learn and forward one frame that came in on `port` and entered the
    /// segment on a port of class `origin`.
    fn forward_packet(&self, port: PortId, origin: PortClass, packet: Packet) {
        let frame = &packet.frame;

        if frame.len() < super::frame::ETH_HEADER_LEN {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            debug!(switch = %self.name, %port, len = frame.len(), "runt frame dropped");
            return;
        }
        let mut dst = [0u8; 6];
        dst.copy_from_slice(&frame[0..6]);
        let dst = MacAddr(dst);
        let mut src = [0u8; 6];
        src.copy_from_slice(&frame[6..12]);
        let src = MacAddr(src);

        let inner = &mut *self.inner.lock_recover();

        // What a service port has bound is that port's alone, whatever the
        // class of the port the frame came in on: the gateway's MAC, the
        // address its ARP answers for, and the DHCP server role (review F29,
        // F30). The frame is dropped before it teaches the switch anything.
        if let Some(why) = inner.refusal(port, &src, frame) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            debug!(switch = %self.name, %port, mac = %src, why, "frame dropped");
            return;
        }

        // A MAC a service port holds is not a guest's to send from: the
        // frame is dropped and the MAC stays where it is (review F9). A
        // guest that could move it would receive, or black-hole, every other
        // guest's traffic to the gateway.
        // A MAC that a trunk only learned is not held (review F22): behind
        // a trunk are the guests of other labs and hosts, and one frame of
        // theirs with a local guest's source MAC would cut that guest off.
        // The guest takes its MAC back with its next frame.
        if matches!(origin, PortClass::Guest { .. })
            && !is_multicast(&src)
            && let Some(holder) = inner.macs.get(&src)
            && *holder != port
            && matches!(inner.ports.get(holder), Some(p) if p.class == PortClass::Service)
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            debug!(switch = %self.name, %port, mac = %src, "guest frame from a service port's MAC dropped");
            return;
        }

        // Learn the source MAC; relearning moves it (VM migrated ports).
        // Binding changes mirror into the kernel fast path: toward the MAC's
        // new port when that port is offloaded, otherwise deleting any stale
        // kernel entry (BPF map updates are ~1µs non-blocking syscalls;
        // deferring them would open learn/unlearn ordering races).
        // A port holds a limited number of MACs: past it the oldest one
        // learned on the port is forgotten, here and in the kernel. A frame
        // from a port that is gone teaches nothing.
        if !is_multicast(&src)
            && inner.macs.get(&src) != Some(&port)
            && let Some(entry) = inner.ports.get_mut(&port)
        {
            let limit = mac_limit(&entry.class);
            while entry.learned.len() >= limit {
                let Some(oldest) = entry.learned.pop_front() else {
                    break;
                };
                // Not a MAC that has moved to another port since, and not
                // one bound to this port.
                if inner.macs.get(&oldest) == Some(&port) && !inner.bound_macs.contains_key(&oldest)
                {
                    inner.macs.remove(&oldest);
                    if let Some(off) = &self.offload {
                        off.forget(oldest);
                    }
                }
            }
            entry.learned.push_back(src);
            inner.macs.insert(src, port);
            if let Some(off) = &self.offload {
                off.relearn(src, port);
            }
        }

        let unicast_target = if is_multicast(&dst) {
            None
        } else {
            inner.macs.get(&dst).copied()
        };

        match unicast_target {
            // Known unicast destination on another port.
            Some(target) if target != port => {
                let Some(entry) = inner.ports.get(&target) else {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    return;
                };
                if !delivery_allowed(&origin, &entry.class) {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                if self.deliver(entry, &packet, &origin) {
                    self.forwarded.fetch_add(1, Ordering::Relaxed);
                } else {
                    debug!(switch = %self.name, egress = %target, "egress queue full, frame dropped");
                }
            }
            // Destination learned on the ingress port itself: never echo.
            Some(_) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            // Unknown unicast / broadcast / multicast: flood.
            None => {
                let mut delivered = 0u64;
                for (id, entry) in &inner.ports {
                    if *id == port || !delivery_allowed(&origin, &entry.class) {
                        continue;
                    }
                    if self.deliver(entry, &packet, &origin) {
                        delivered += 1;
                    } else {
                        debug!(switch = %self.name, egress = %id, "egress queue full, frame dropped");
                    }
                }
                if delivered > 0 {
                    self.flooded.fetch_add(1, Ordering::Relaxed);
                } else {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::AsyncWriteExt;
    use tokio::time::{sleep, timeout};

    use super::*;
    use crate::net::frame::{ETHERTYPE_IPV4, MAC_BROADCAST, eth_build};

    fn mac(n: u8) -> MacAddr {
        MacAddr([0x02, 0x00, 0x00, 0x00, 0x00, n])
    }

    fn frame(dst: MacAddr, src: MacAddr, tag: &[u8]) -> Bytes {
        Bytes::from(eth_build(dst, src, ETHERTYPE_IPV4, tag))
    }

    async fn recv(rx: &mut mpsc::Receiver<Bytes>) -> Bytes {
        timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("timed out waiting for frame")
            .expect("port closed")
    }

    async fn assert_no_frame(rx: &mut mpsc::Receiver<Bytes>) {
        let got = timeout(Duration::from_millis(100), rx.recv()).await;
        assert!(
            got.is_err(),
            "unexpected frame received: {:?}",
            got.unwrap()
        );
    }

    async fn wait_for<F: Fn() -> bool>(cond: F, what: &str) {
        for _ in 0..200 {
            if cond() {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    const GUEST: PortClass = PortClass::Guest { isolated: false };
    const GUEST_ISOLATED: PortClass = PortClass::Guest { isolated: true };

    #[tokio::test]
    async fn flood_then_unicast_after_learning() {
        let sw = Switch::new("seg0".into());
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let mut c = sw.add_channel_port(GUEST);

        // A -> B before B's MAC is known: flooded to B and C.
        let f1 = frame(mac(2), mac(1), b"a2b");
        a.tx.send(f1.clone()).await.unwrap();
        assert_eq!(recv(&mut b.rx).await, f1);
        assert_eq!(recv(&mut c.rx).await, f1);
        let s = sw.stats();
        assert_eq!(s.frames_flooded, 1);
        assert_eq!(s.frames_forwarded, 0);

        // B -> A: A's MAC was learned from the first frame, so unicast.
        let f2 = frame(mac(1), mac(2), b"b2a");
        b.tx.send(f2.clone()).await.unwrap();
        assert_eq!(recv(&mut a.rx).await, f2);
        assert_no_frame(&mut c.rx).await;
        let s = sw.stats();
        assert_eq!(s.frames_forwarded, 1);
        assert_eq!(s.frames_flooded, 1);

        // A -> B is now unicast too (B's MAC learned from f2... no, from
        // B's send of f2 whose src is mac(2)).
        let f3 = frame(mac(2), mac(1), b"a2b again");
        a.tx.send(f3.clone()).await.unwrap();
        assert_eq!(recv(&mut b.rx).await, f3);
        assert_no_frame(&mut c.rx).await;
        assert_eq!(sw.stats().frames_forwarded, 2);
    }

    #[tokio::test]
    async fn broadcast_floods_all_three_ports() {
        let sw = Switch::new("seg0".into());
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let mut c = sw.add_channel_port(GUEST);
        let mut d = sw.add_channel_port(GUEST);

        let f = frame(MAC_BROADCAST, mac(1), b"bcast");
        a.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut b.rx).await, f);
        assert_eq!(recv(&mut c.rx).await, f);
        assert_eq!(recv(&mut d.rx).await, f);
        assert_no_frame(&mut a.rx).await; // never echo to ingress
        assert_eq!(sw.stats().frames_flooded, 1);
    }

    #[tokio::test]
    async fn never_echoes_to_ingress_even_for_own_mac() {
        let sw = Switch::new("seg0".into());
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);

        // Teach the switch A's MAC, then have A address itself.
        a.tx.send(frame(MAC_BROADCAST, mac(1), b"hello"))
            .await
            .unwrap();
        recv(&mut b.rx).await;
        a.tx.send(frame(mac(1), mac(1), b"to self")).await.unwrap();
        assert_no_frame(&mut a.rx).await;
        assert_no_frame(&mut b.rx).await;
        wait_for(|| sw.stats().frames_dropped == 1, "self-addressed drop").await;
    }

    #[tokio::test]
    async fn isolation_matrix() {
        let sw = Switch::new("seg0".into());
        let mut gi = sw.add_channel_port(GUEST_ISOLATED);
        let mut g = sw.add_channel_port(GUEST);
        let mut s = sw.add_channel_port(PortClass::Service);
        let (m_gi, m_g, m_s) = (mac(1), mac(2), mac(3));

        // Isolated guest broadcasts: only the service port hears it.
        let f = frame(MAC_BROADCAST, m_gi, b"from gi");
        gi.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut s.rx).await, f);
        assert_no_frame(&mut g.rx).await;

        // Plain guest broadcasts: service hears it, isolated guest does not.
        let f = frame(MAC_BROADCAST, m_g, b"from g");
        g.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut s.rx).await, f);
        assert_no_frame(&mut gi.rx).await;

        // Service broadcasts: everyone hears it.
        let f = frame(MAC_BROADCAST, m_s, b"from s");
        s.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut gi.rx).await, f);
        assert_eq!(recv(&mut g.rx).await, f);

        // All MACs are now learned. Unicast checks both directions:
        let dropped_before = sw.stats().frames_dropped;
        // isolated guest -> guest: blocked.
        gi.tx.send(frame(m_g, m_gi, b"gi2g")).await.unwrap();
        assert_no_frame(&mut g.rx).await;
        // guest -> isolated guest: blocked.
        g.tx.send(frame(m_gi, m_g, b"g2gi")).await.unwrap();
        assert_no_frame(&mut gi.rx).await;
        wait_for(
            || sw.stats().frames_dropped == dropped_before + 2,
            "isolation drops",
        )
        .await;
        // isolated guest -> service: unicast passes.
        let f = frame(m_s, m_gi, b"gi2s");
        gi.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut s.rx).await, f);
        // service -> isolated guest: unicast passes.
        let f = frame(m_gi, m_s, b"s2gi");
        s.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut gi.rx).await, f);
        // guest -> guest unaffected requires a second plain guest.
        let mut g2 = sw.add_channel_port(GUEST);
        let f = frame(MAC_BROADCAST, mac(4), b"from g2");
        g2.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut g.rx).await, f);
        let f = frame(mac(4), m_g, b"g2g2");
        g.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut g2.rx).await, f);
    }

    #[tokio::test]
    async fn hook_drop_blocks_forwarding() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        sw.set_ingress_hook(Box::new(|_, _, _| HookAction::Drop));

        a.tx.send(frame(MAC_BROADCAST, mac(1), b"doomed"))
            .await
            .unwrap();
        assert_no_frame(&mut b.rx).await;
        wait_for(|| sw.stats().frames_dropped == 1, "hook drop counted").await;
        assert_eq!(sw.stats().frames_flooded, 0);
    }

    #[tokio::test]
    async fn hook_replace_forwards_modified_frame() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let replacement = eth_build(MAC_BROADCAST, mac(9), ETHERTYPE_IPV4, b"rewritten");
        let r2 = replacement.clone();
        sw.set_ingress_hook(Box::new(move |_, _, _| HookAction::Replace(r2.clone())));

        a.tx.send(frame(MAC_BROADCAST, mac(1), b"original"))
            .await
            .unwrap();
        assert_eq!(recv(&mut b.rx).await, Bytes::from(replacement));
    }

    #[tokio::test]
    async fn hook_inject_replies_out_ingress_without_forwarding() {
        let sw = Switch::new("seg0".into());
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let reply = frame(mac(1), mac(9), b"synthesised reply");
        let r2 = reply.clone();
        sw.set_ingress_hook(Box::new(move |_, _, _| HookAction::Inject {
            forward: None,
            reply: vec![r2.clone()],
        }));

        a.tx.send(frame(MAC_BROADCAST, mac(1), b"probe"))
            .await
            .unwrap();
        // Reply comes back out the ingress port; nothing reaches B.
        assert_eq!(recv(&mut a.rx).await, reply);
        assert_no_frame(&mut b.rx).await;
    }

    #[tokio::test]
    async fn hook_inject_can_also_forward() {
        let sw = Switch::new("seg0".into());
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let reply = frame(mac(1), mac(9), b"reply");
        let forwarded = eth_build(MAC_BROADCAST, mac(1), ETHERTYPE_IPV4, b"mutated");
        let (r2, f2) = (reply.clone(), forwarded.clone());
        sw.set_ingress_hook(Box::new(move |_, _, _| HookAction::Inject {
            forward: Some(f2.clone()),
            reply: vec![r2.clone()],
        }));

        a.tx.send(frame(MAC_BROADCAST, mac(1), b"probe"))
            .await
            .unwrap();
        assert_eq!(recv(&mut a.rx).await, reply);
        assert_eq!(recv(&mut b.rx).await, Bytes::from(forwarded));
    }

    #[tokio::test]
    async fn hook_sees_port_and_class() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST_ISOLATED);
        let seen = Arc::new(Mutex::new(None));
        let seen2 = Arc::clone(&seen);
        sw.set_ingress_hook(Box::new(move |id, class, frame| {
            *seen2.lock().unwrap() = Some((id, *class, frame.len()));
            HookAction::Pass
        }));

        let f = frame(MAC_BROADCAST, mac(1), b"peek");
        let flen = f.len();
        a.tx.send(f).await.unwrap();
        wait_for(|| seen.lock().unwrap().is_some(), "hook invocation").await;
        assert_eq!(*seen.lock().unwrap(), Some((a.id, GUEST_ISOLATED, flen)));
    }

    #[tokio::test]
    async fn stream_port_carries_frames_and_is_removed_on_close() {
        let sw = Switch::new("seg0".into());
        let (qemu_side, switch_side) = UnixStream::pair().unwrap();
        let port_id = sw.add_stream_port(switch_side, GUEST).await;
        let mut svc = sw.add_channel_port(PortClass::Service);
        assert_eq!(sw.stats().ports, 2);

        // "QEMU" sends a frame in: deframed and flooded to the service port.
        let (mut qemu_read, mut qemu_write) = qemu_side.into_split();
        let f_in = frame(MAC_BROADCAST, mac(1), b"hello from guest");
        framing::write_frame(&mut qemu_write, &f_in).await.unwrap();
        assert_eq!(recv(&mut svc.rx).await, f_in);

        // Service replies unicast to the learned guest MAC; the stream port
        // writer frames it back out the socket.
        let f_out = frame(mac(1), mac(9), b"hello from service");
        svc.tx.send(f_out.clone()).await.unwrap();
        let got = framing::read_frame(&mut qemu_read).await.unwrap().unwrap();
        assert_eq!(got, f_out);

        // Closing the QEMU side removes the port and its learned MACs.
        qemu_write.shutdown().await.unwrap();
        drop(qemu_write);
        drop(qemu_read);
        wait_for(|| sw.stats().ports == 1, "stream port removal").await;

        // The guest MAC was purged: unicast to it floods (and reaches no
        // one but existing ports — here, nobody else), so it drops.
        let dropped_before = sw.stats().frames_dropped;
        svc.tx.send(frame(mac(1), mac(9), b"ghost")).await.unwrap();
        wait_for(
            || sw.stats().frames_dropped > dropped_before,
            "flood to nobody drops",
        )
        .await;
        let _ = port_id;
    }

    #[tokio::test]
    async fn channel_port_removed_when_sender_dropped() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let _b = sw.add_channel_port(GUEST);
        assert_eq!(sw.stats().ports, 2);
        drop(a); // drops both tx and rx
        wait_for(|| sw.stats().ports == 1, "channel port removal").await;
    }

    #[tokio::test(start_paused = true)]
    async fn unix_accept_recovers_after_descriptor_exhaustion() {
        let sw = Switch::new("seg0".into());
        let (stream, _peer) = UnixStream::pair().unwrap();
        let mut attempts = [
            Err(std::io::Error::from_raw_os_error(nix::libc::EMFILE)),
            Ok(stream),
        ]
        .into_iter();
        let start = tokio::time::Instant::now();
        let _stream = sw
            .accept_stream(|| std::future::ready(attempts.next().unwrap()))
            .await;
        assert_eq!(start.elapsed(), crate::net::accept::PAUSE);
        assert!(attempts.next().is_none());
    }

    #[tokio::test]
    async fn listen_unix_accepts_qemu_connections() {
        let dir = std::env::temp_dir().join(format!("vmlab-net-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("seg0.sock");

        let sw = Switch::new("seg0".into());
        let handle = sw.listen_unix(&path, GUEST).await.unwrap();
        let mut svc = sw.add_channel_port(PortClass::Service);

        let stream = UnixStream::connect(&path).await.unwrap();
        let (_qemu_read, mut qemu_write) = stream.into_split();
        let f = frame(MAC_BROADCAST, mac(1), b"via listener");
        framing::write_frame(&mut qemu_write, &f).await.unwrap();
        assert_eq!(recv(&mut svc.rx).await, f);
        wait_for(|| sw.stats().ports == 2, "accepted port").await;

        handle.abort();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[tokio::test]
    async fn full_egress_queue_drops_frames() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let b = sw.add_channel_port(GUEST);
        // Nobody reads b.rx: its 512-deep egress queue fills, then drops.
        let total = PORT_QUEUE_CAPACITY + 50;
        for _ in 0..total {
            a.tx.send(frame(MAC_BROADCAST, mac(1), b"flood"))
                .await
                .unwrap();
        }
        wait_for(
            || sw.stats().frames_dropped >= 50,
            "queue-full drops counted",
        )
        .await;
        drop(b);
    }

    #[tokio::test]
    async fn runt_frames_are_dropped() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        a.tx.send(Bytes::from_static(b"tooshort")).await.unwrap();
        assert_no_frame(&mut b.rx).await;
        wait_for(|| sw.stats().frames_dropped == 1, "runt drop").await;
    }

    #[tokio::test]
    async fn relearning_moves_a_mac() {
        let sw = Switch::new("seg0".into());
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let mut c = sw.add_channel_port(GUEST);

        // mac(7) first appears on port B...
        b.tx.send(frame(MAC_BROADCAST, mac(7), b"on b"))
            .await
            .unwrap();
        recv(&mut a.rx).await;
        recv(&mut c.rx).await;
        // ...then moves to port C.
        c.tx.send(frame(MAC_BROADCAST, mac(7), b"moved to c"))
            .await
            .unwrap();
        recv(&mut a.rx).await;
        recv(&mut b.rx).await;

        // Unicast to mac(7) now goes to C only.
        let f = frame(mac(7), mac(1), b"find me");
        a.tx.send(f.clone()).await.unwrap();
        assert_eq!(recv(&mut c.rx).await, f);
        assert_no_frame(&mut b.rx).await;
    }

    fn gso_packet(udp: bool) -> Packet {
        use vmlab_hv_proto::net::{GSO_TCPV4, GSO_UDP, Header, NEEDS_CSUM};
        let transport_len = if udp { 8 } else { 20 };
        let mut frame = vec![0; 34 + transport_len + 4097];
        frame[..6].fill(0xff);
        frame[6..12].copy_from_slice(&mac(1).0);
        frame[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
        frame[14] = 0x45;
        let ip_len = (frame.len() - 14) as u16;
        frame[16..18].copy_from_slice(&ip_len.to_be_bytes());
        frame[22] = 64;
        frame[23] = if udp { 17 } else { 6 };
        frame[26..34].copy_from_slice(&[10, 0, 0, 1, 10, 0, 0, 2]);
        frame[34..38].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        if udp {
            frame[38..40].copy_from_slice(&((transport_len + 4097) as u16).to_be_bytes());
        } else {
            frame[46] = 0x50;
            frame[47] = 0x18;
        }
        for (index, byte) in frame[34 + transport_len..].iter_mut().enumerate() {
            *byte = index as u8;
        }
        Packet {
            frame: Bytes::from(frame),
            header: Header {
                flags: NEEDS_CSUM,
                gso_type: if udp { GSO_UDP } else { GSO_TCPV4 },
                hdr_len: (34 + transport_len) as u16,
                gso_size: if udp { 1100 } else { 1460 },
                csum_start: 34,
                csum_offset: if udp { 6 } else { 16 },
            },
            queue: 1,
        }
    }

    fn assert_segment(frame: &[u8], udp: bool, mtu: usize) -> &[u8] {
        use crate::net::frame::{Ipv4View, TcpView, UdpView};
        assert!(frame.len() - 14 <= mtu);
        let ip = Ipv4View::parse(&frame[14..]).unwrap();
        assert!(ip.checksum_valid());
        if udp {
            let udp = UdpView::parse(ip.payload()).unwrap();
            assert!(udp.checksum_valid(ip.src(), ip.dst()));
            &frame[42..]
        } else {
            let tcp = TcpView::parse(ip.payload()).unwrap();
            assert!(tcp.checksum_valid(ip.src(), ip.dst()));
            &frame[54..]
        }
    }

    #[tokio::test]
    async fn vnet_passthrough_and_raw_segmentation_at_stream_seam() {
        for udp in [false, true] {
            let switch = Switch::new("offload".into());
            let source_mode = FramingMode::Vnet { queue_pairs: 2 };
            let target_mode = FramingMode::Vnet { queue_pairs: 4 };
            let (source, mut guest) = UnixStream::pair().unwrap();
            switch
                .add_stream_port_with_config(
                    source,
                    GUEST,
                    PortConfig {
                        framing: source_mode,
                        mtu: 1500,
                    },
                )
                .await;
            let (target, mut peer) = UnixStream::pair().unwrap();
            switch
                .add_stream_port_with_config(
                    target,
                    GUEST,
                    PortConfig {
                        framing: target_mode,
                        mtu: 1500,
                    },
                )
                .await;
            let (raw, mut qemu) = UnixStream::pair().unwrap();
            switch
                .add_stream_port_with_config(
                    raw,
                    GUEST,
                    PortConfig {
                        framing: FramingMode::Raw,
                        mtu: 1200,
                    },
                )
                .await;
            let mut service = switch.add_channel_port(PortClass::Service);
            let packet = gso_packet(udp);
            framing::write_packet(&mut guest, &packet, source_mode)
                .await
                .unwrap();
            let forwarded = timeout(
                Duration::from_secs(2),
                framing::read_packet(&mut peer, target_mode),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
            assert_eq!(forwarded.frame, packet.frame);
            assert_eq!(forwarded.header, packet.header);
            assert_eq!(
                forwarded.queue,
                (vmlab_hv_proto::net::flow_hash(&packet.frame) % 4) as u16
            );
            let mut raw_payload = Vec::new();
            let mut service_payload = Vec::new();
            while raw_payload.len() < 4097 {
                let frame = timeout(Duration::from_secs(2), framing::read_frame(&mut qemu))
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                raw_payload.extend_from_slice(assert_segment(&frame, udp, 1200));
            }
            while service_payload.len() < 4097 {
                let frame = recv(&mut service.rx).await;
                service_payload.extend_from_slice(assert_segment(&frame, udp, 1500));
            }
            let offset = if udp { 42 } else { 54 };
            assert_eq!(raw_payload, packet.frame[offset..]);
            assert_eq!(service_payload, packet.frame[offset..]);
        }
    }

    #[tokio::test]
    async fn rewritten_gso_packet_gets_complete_checksums() {
        let switch = Switch::new("rewrite".into());
        let mode = FramingMode::Vnet { queue_pairs: 2 };
        let (source, mut guest) = UnixStream::pair().unwrap();
        switch
            .add_stream_port_with_config(
                source,
                GUEST,
                PortConfig {
                    framing: mode,
                    mtu: 1500,
                },
            )
            .await;
        let (target, mut peer) = UnixStream::pair().unwrap();
        switch
            .add_stream_port_with_config(
                target,
                GUEST,
                PortConfig {
                    framing: mode,
                    mtu: 1500,
                },
            )
            .await;
        switch.set_ingress_hook(Box::new(|_, _, frame| {
            let mut replacement = frame.to_vec();
            replacement[33] = 9;
            HookAction::Replace(replacement)
        }));
        let packet = gso_packet(false);
        framing::write_packet(&mut guest, &packet, mode)
            .await
            .unwrap();
        let mut payload = Vec::new();
        while payload.len() < 4097 {
            let received = timeout(
                Duration::from_secs(2),
                framing::read_packet(&mut peer, mode),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
            assert_eq!(received.header, vmlab_hv_proto::net::Header::default());
            assert_eq!(received.frame[33], 9);
            payload.extend_from_slice(assert_segment(&received.frame, false, 1500));
        }
        assert_eq!(payload, packet.frame[54..]);
    }

    #[tokio::test]
    async fn uso_datagrams_that_exceed_a_raw_ports_mtu_are_dropped() {
        let switch = Switch::new("uso-mtu".into());
        let mode = FramingMode::Vnet { queue_pairs: 2 };
        let (source, mut guest) = UnixStream::pair().unwrap();
        switch
            .add_stream_port_with_config(
                source,
                GUEST,
                PortConfig {
                    framing: mode,
                    mtu: 1500,
                },
            )
            .await;
        let mut raw = switch.add_channel_port_with_mtu(GUEST, 1200);
        let mut packet = gso_packet(true);
        packet.header.gso_size = 1460;
        framing::write_packet(&mut guest, &packet, mode)
            .await
            .unwrap();
        wait_for(
            || switch.stats().frames_dropped != 0,
            "incompatible USO counted",
        )
        .await;
        assert_no_frame(&mut raw.rx).await;
    }

    /// Review networking-2 F24: a raw port accepts a frame four bytes
    /// longer than a vnet stream carries. That frame is dropped for the vnet
    /// port, by itself, and the port's writer lives to send the next one.
    #[tokio::test]
    async fn an_oversized_frame_does_not_end_a_vnet_ports_writer() {
        let switch = Switch::new("oversized".into());
        let mode = FramingMode::Vnet { queue_pairs: 2 };
        let (raw, mut qemu) = UnixStream::pair().unwrap();
        switch.add_stream_port(raw, GUEST).await;
        let (vnet, mut peer) = UnixStream::pair().unwrap();
        switch
            .add_stream_port_with_config(
                vnet,
                GUEST,
                PortConfig {
                    framing: mode,
                    mtu: 1500,
                },
            )
            .await;
        // A port that can carry the frame: the flood reaches it, so the one
        // drop counted is the vnet port's.
        let mut other = switch.add_channel_port(GUEST);
        let broadcast = |len: usize| {
            let mut frame = vec![0u8; len];
            frame[..6].copy_from_slice(&[0xff; 6]);
            frame[6..12].copy_from_slice(&[0x02, 0, 0, 0, 0, 0x24]);
            frame[12..14].copy_from_slice(&[0x88, 0xb5]);
            frame
        };
        let oversized = broadcast(vmlab_hv_proto::net::MAX_FRAME_LEN + 2);
        assert!(oversized.len() <= framing::MAX_FRAME_LEN);
        // The reader of the raw port takes the frame while this writes it.
        let (written, ()) = tokio::join!(framing::write_frame(&mut qemu, &oversized), async {
            wait_for(
                || switch.stats().frames_dropped == 1,
                "the oversized frame dropped for the vnet port",
            )
            .await
        });
        written.unwrap();
        assert_eq!(recv(&mut other.rx).await, oversized);

        let small = broadcast(60);
        framing::write_frame(&mut qemu, &small).await.unwrap();
        let received = timeout(
            Duration::from_secs(2),
            framing::read_packet(&mut peer, mode),
        )
        .await
        .expect("the vnet port's writer is gone")
        .unwrap()
        .unwrap();
        assert_eq!(received.frame, small);
    }

    /// Review F6: a guest that sends from 100 000 source MACs leaves no more
    /// than its port's limit in the table, the newest of them is the one
    /// kept, and what another port taught the switch stays.
    #[tokio::test]
    async fn the_mac_table_is_bounded() {
        fn forged(i: u32) -> MacAddr {
            let b = i.to_be_bytes();
            MacAddr([0x02, 0x10, b[0], b[1], b[2], b[3]])
        }

        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let b = sw.add_channel_port(GUEST);
        sw.ingress(b.id, frame(MAC_BROADCAST, mac(1), b"b is here"));

        const FRAMES: u32 = 100_000;
        for i in 0..FRAMES {
            sw.ingress(a.id, frame(MAC_BROADCAST, forged(i), b"x"));
        }
        {
            let inner = sw.inner.lock_recover();
            assert!(
                inner.macs.len() <= MAX_MACS_PER_GUEST_PORT + 1,
                "the table holds {} MACs, over the limit of one guest port ({MAX_MACS_PER_GUEST_PORT}) and the one of port b",
                inner.macs.len()
            );
            assert_eq!(inner.macs.get(&mac(1)), Some(&b.id), "port b's MAC stays");
            assert_eq!(
                inner.macs.get(&forged(FRAMES - 1)),
                Some(&a.id),
                "the newest MAC is known"
            );
            assert_eq!(inner.macs.get(&forged(0)), None, "the oldest was dropped");
        }

        // Removing the port still purges everything learned on it.
        sw.remove_port(a.id);
        assert_eq!(sw.inner.lock_recover().macs.len(), 1);
    }

    /// A MAC that moved to another port is not dropped when the port it
    /// left reaches its limit.
    #[tokio::test]
    async fn a_moved_mac_outlives_the_limit_of_the_port_it_left() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let b = sw.add_channel_port(GUEST);
        sw.ingress(a.id, frame(MAC_BROADCAST, mac(7), b"on a"));
        sw.ingress(b.id, frame(MAC_BROADCAST, mac(7), b"moved to b"));
        for i in 0..=MAX_MACS_PER_GUEST_PORT as u32 {
            let n = i.to_be_bytes();
            let src = MacAddr([0x02, 0x10, n[0], n[1], n[2], n[3]]);
            sw.ingress(a.id, frame(MAC_BROADCAST, src, b"x"));
        }
        assert_eq!(sw.inner.lock_recover().macs.get(&mac(7)), Some(&b.id));
    }

    /// Review F9: a guest that sends from the gateway's MAC must not become
    /// where the segment delivers the gateway's frames.
    #[tokio::test]
    async fn a_guest_cannot_take_the_gateway_mac() {
        let sw = Switch::new("seg0".into());
        let mut svc = sw.add_channel_port(PortClass::Service);
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let gateway = mac(0x47);

        // The service port speaks from G, so the switch knows where G is.
        let hello = frame(MAC_BROADCAST, gateway, b"from the gateway");
        svc.tx.send(hello.clone()).await.unwrap();
        assert_eq!(recv(&mut a.rx).await, hello);
        assert_eq!(recv(&mut b.rx).await, hello);

        // Guest A sends one frame with G as its source. Wait until the
        // switch has dealt with it, whichever way.
        a.tx.send(frame(mac(9), gateway, b"spoof")).await.unwrap();
        wait_for(
            || {
                let s = sw.stats();
                s.frames_flooded + s.frames_dropped >= 2
            },
            "the spoofed frame handled",
        )
        .await;
        while b.rx.try_recv().is_ok() {}
        while svc.rx.try_recv().is_ok() {}

        // Guest B's frame to G still reaches the service port, not A.
        let to_gateway = frame(gateway, mac(2), b"to the gateway");
        b.tx.send(to_gateway.clone()).await.unwrap();
        assert_no_frame(&mut a.rx).await;
        assert_eq!(recv(&mut svc.rx).await, to_gateway);
    }

    /// A MAC bound to a service port is that port's before it has sent a
    /// frame, until it is bound to another.
    #[tokio::test]
    async fn a_bound_mac_is_held_before_its_port_speaks() {
        let sw = Switch::new("seg0".into());
        let mut svc = sw.add_channel_port(PortClass::Service);
        let mut a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let gateway = mac(0x47);
        sw.bind_mac(svc.id, gateway);

        a.tx.send(frame(mac(9), gateway, b"spoof")).await.unwrap();
        wait_for(
            || sw.stats().frames_dropped == 1,
            "the spoofed frame dropped",
        )
        .await;
        assert_no_frame(&mut b.rx).await;
        assert_no_frame(&mut svc.rx).await;

        let to_gateway = frame(gateway, mac(2), b"to the gateway");
        b.tx.send(to_gateway.clone()).await.unwrap();
        assert_eq!(recv(&mut svc.rx).await, to_gateway);
        assert_no_frame(&mut a.rx).await;

        // Binding it to another service port moves it: the gateway is now
        // behind that trunk.
        let mut trunk = sw.add_channel_port(PortClass::Service);
        sw.bind_mac(trunk.id, gateway);
        let again = frame(gateway, mac(2), b"to the gateway again");
        b.tx.send(again.clone()).await.unwrap();
        assert_eq!(recv(&mut trunk.rx).await, again);
    }

    /// The next frame queued for a port, without a wait: `Switch::ingress`
    /// has queued every frame it delivers by the time it returns.
    fn next(port: &mut ChannelPort) -> Option<Bytes> {
        port.rx.try_recv().ok()
    }

    fn tagged(frame: &Bytes, origin: PortClass) -> Bytes {
        trunk_tagged(frame, &origin).expect("a tagged frame")
    }

    /// Review F22: a frame from behind a trunk that carries a local guest's
    /// source MAC moves the MAC to the trunk, and the guest takes it back
    /// with its next frame.
    #[tokio::test]
    async fn a_trunk_does_not_keep_a_guests_mac() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let t = sw.add_channel_port(PortClass::Trunk);
        let x = mac(0x21);

        let first = frame(MAC_BROADCAST, x, b"first");
        sw.ingress(a.id, first.clone());
        // A guest of another lab sends from X.
        let far = frame(MAC_BROADCAST, x, b"from behind the trunk");
        sw.ingress(t.id, tagged(&far, GUEST));
        let second = frame(MAC_BROADCAST, x, b"second");
        sw.ingress(a.id, second.clone());
        let marker = frame(MAC_BROADCAST, mac(0x22), b"marker");
        sw.ingress(t.id, marker.clone());

        assert_eq!(next(&mut b), Some(first));
        assert_eq!(next(&mut b), Some(far));
        assert_eq!(next(&mut b), Some(second), "A's frame after the trunk's");
        assert_eq!(next(&mut b), Some(marker));
        assert_eq!(sw.stats().frames_dropped, 0);
        assert_eq!(sw.inner.lock_recover().macs.get(&x), Some(&a.id));
    }

    /// A MAC bound to a trunk (the gateway's of a global segment, in a
    /// lab's switch) is held against the guests like one on a service port.
    #[tokio::test]
    async fn a_mac_bound_to_a_trunk_is_held() {
        let sw = Switch::new("seg0".into());
        let a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let mut t = sw.add_channel_port(PortClass::Trunk);
        let gateway = mac(0x47);
        sw.bind_mac(t.id, gateway);

        sw.ingress(a.id, frame(MAC_BROADCAST, gateway, b"spoof"));
        assert_eq!(sw.stats().frames_dropped, 1);
        assert_eq!(next(&mut b), None);

        let to_gateway = frame(gateway, mac(2), b"to the gateway");
        sw.ingress(b.id, to_gateway.clone());
        assert_eq!(next(&mut t), Some(tagged(&to_gateway, GUEST)));

        // The binding ends with the port.
        sw.remove_port(t.id);
        let taken = frame(MAC_BROADCAST, gateway, b"no trunk, no binding");
        sw.ingress(a.id, taken.clone());
        assert_eq!(next(&mut b), Some(taken));
    }

    /// Review F26: an isolated NIC exchanges no frame with a guest behind a
    /// trunk, in either direction, and still reaches the services there.
    /// `lab` is a lab's switch and `sup` the supervisor's; the test carries
    /// each frame over the trunk between them by hand.
    #[tokio::test]
    async fn an_isolated_nic_reaches_no_guest_behind_a_trunk() {
        let lab = Switch::new("lab".into());
        let mut isolated = lab.add_channel_port(GUEST_ISOLATED);
        let mut lab_trunk = lab.add_channel_port(PortClass::Trunk);
        let sup = Switch::new("sup".into());
        let mut sup_trunk = sup.add_channel_port(PortClass::Trunk);
        let mut other_lab = sup.add_channel_port(PortClass::Trunk);
        let mut far_guest = sup.add_channel_port(GUEST);
        let mut service = sup.add_channel_port(PortClass::Service);

        // Out: the isolated NIC's broadcast reaches the service and no guest.
        let hello = frame(MAC_BROADCAST, mac(1), b"from the isolated nic");
        lab.ingress(isolated.id, hello.clone());
        let on_trunk = next(&mut lab_trunk).expect("the broadcast on the trunk");
        sup.ingress(sup_trunk.id, on_trunk);
        let marker = frame(MAC_BROADCAST, mac(0x47), b"marker");
        sup.ingress(service.id, marker.clone());
        assert_eq!(next(&mut far_guest), Some(marker.clone()));
        assert_eq!(next(&mut service), Some(hello.clone()));
        // The trunk to another lab passes it on as an isolated guest's, so
        // that lab's switch keeps it from its guests too.
        assert_eq!(next(&mut other_lab), Some(tagged(&hello, GUEST_ISOLATED)));
        assert_eq!(next(&mut other_lab), Some(marker.clone()));

        // In: a far guest's frame for the isolated NIC stops at the lab's
        // switch, and the service's reply behind it arrives.
        assert_eq!(next(&mut sup_trunk), Some(marker.clone()));
        lab.ingress(lab_trunk.id, marker.clone());
        assert_eq!(next(&mut isolated), Some(marker));
        let knock = frame(mac(1), mac(9), b"from a far guest");
        sup.ingress(far_guest.id, knock.clone());
        let on_trunk = next(&mut sup_trunk).expect("the far guest's frame on the trunk");
        assert_eq!(on_trunk, tagged(&knock, GUEST));
        lab.ingress(lab_trunk.id, on_trunk);
        let reply = frame(mac(1), mac(0x47), b"from the service");
        sup.ingress(service.id, reply.clone());
        let on_trunk = next(&mut sup_trunk).expect("the reply on the trunk");
        lab.ingress(lab_trunk.id, on_trunk);
        assert_eq!(next(&mut isolated), Some(reply));
        assert_eq!(next(&mut isolated), None);
    }

    /// The origin on a trunk is the switch's word, not the guest's: a guest
    /// frame that looks like a tag is tagged around it, and a service frame
    /// that looks like one is tagged so that it is not taken for one.
    #[tokio::test]
    async fn a_guest_cannot_forge_a_trunk_tag() {
        let sw = Switch::new("seg0".into());
        let isolated = sw.add_channel_port(GUEST_ISOLATED);
        let service = sw.add_channel_port(PortClass::Service);
        let mut trunk = sw.add_channel_port(PortClass::Trunk);

        let plain = frame(MAC_BROADCAST, mac(1), b"claims a service sent it");
        let forged = tagged(&plain, GUEST);
        let mut as_service = forged.to_vec();
        as_service[14..16].copy_from_slice(&ORIGIN_SERVICE.to_be_bytes());
        let forged = Bytes::from(as_service);
        sw.ingress(isolated.id, forged.clone());
        let on_trunk = next(&mut trunk).expect("the forged frame on the trunk");
        assert_eq!(trunk_untagged(on_trunk), (GUEST_ISOLATED, forged.clone()));

        sw.ingress(service.id, forged.clone());
        let on_trunk = next(&mut trunk).expect("the service's frame on the trunk");
        assert_eq!(trunk_untagged(on_trunk), (PortClass::Service, forged));

        // A service's ordinary frame travels as it is, and reads back as a
        // service's. An origin code from a later build is an isolated
        // guest's.
        let ordinary = frame(MAC_BROADCAST, mac(0x47), b"ordinary");
        sw.ingress(service.id, ordinary.clone());
        assert_eq!(next(&mut trunk), Some(ordinary.clone()));
        assert_eq!(
            trunk_untagged(ordinary.clone()),
            (PortClass::Service, ordinary.clone())
        );
        let mut unknown = tagged(&ordinary, GUEST).to_vec();
        unknown[14..16].copy_from_slice(&0xffffu16.to_be_bytes());
        assert_eq!(
            trunk_untagged(Bytes::from(unknown)),
            (GUEST_ISOLATED, ordinary)
        );
    }

    /// Review F30: a bound MAC is held against a service port too. On a
    /// global segment every port of the supervisor's switch is one, and a
    /// frame from a trunk with the gateway's MAC as its source must not
    /// move the gateway behind that trunk.
    #[tokio::test]
    async fn a_bound_mac_is_held_against_a_service_port() {
        let sw = Switch::new("global/seg0".into());
        let mut g = sw.add_channel_port(PortClass::Service);
        let mut t1 = sw.add_channel_port(PortClass::Service);
        let t2 = sw.add_channel_port(PortClass::Service);
        let gateway = mac(0x47);
        sw.bind_mac(g.id, gateway);

        t1.tx
            .send(frame(MAC_BROADCAST, gateway, b"spoof"))
            .await
            .unwrap();
        // T2's frame follows the spoofed one into the switch only by
        // chance of scheduling, so wait until the switch has dealt with
        // the spoofed one, whichever way.
        while {
            let s = sw.stats();
            s.frames_flooded + s.frames_dropped == 0
        } {
            tokio::task::yield_now().await;
        }
        let to_gateway = frame(gateway, mac(2), b"to the gateway");
        t2.tx.send(to_gateway.clone()).await.unwrap();

        // The first frame G reads is T2's: the spoofed one was not flooded
        // to it, and the gateway's MAC is still on G.
        assert_eq!(g.rx.recv().await.unwrap(), to_gateway);
        // The marker reaches T1 after anything the switch gave it before.
        let marker = frame(MAC_BROADCAST, mac(2), b"marker");
        t2.tx.send(marker.clone()).await.unwrap();
        assert_eq!(t1.rx.recv().await.unwrap(), marker);
    }

    /// A bound MAC stays when its port learns more MACs than it may hold:
    /// a trunk that carries the gateway also carries a far side a guest
    /// there can fill with forged sources (review F21's way around F9).
    #[tokio::test]
    async fn a_bound_mac_outlives_the_limit_of_its_port() {
        let sw = Switch::new("seg0".into());
        let mut trunk = sw.add_channel_port(PortClass::Service);
        let mut a = sw.add_channel_port(GUEST);
        let b = sw.add_channel_port(GUEST);
        let gateway = mac(0x47);
        // Learned first, then bound: the MAC is the oldest of the port.
        trunk
            .tx
            .send(frame(MAC_BROADCAST, gateway, b"hello"))
            .await
            .unwrap();
        assert_eq!(a.rx.recv().await.unwrap().len(), 14 + 5);
        sw.bind_mac(trunk.id, gateway);

        for i in 0..MAX_MACS_PER_SERVICE_PORT as u32 {
            let b4 = i.to_be_bytes();
            let src = MacAddr([2, 9, b4[0], b4[1], b4[2], b4[3]]);
            trunk
                .tx
                .send(frame(MAC_BROADCAST, src, b"x"))
                .await
                .unwrap();
            // Keep A's queue empty, so nothing is dropped for a full one.
            a.rx.recv().await.unwrap();
        }

        // A frame to the gateway is still unicast to the trunk: A, a
        // third port, does not see it flooded before the marker.
        while trunk.rx.try_recv().is_ok() {}
        let to_gateway = frame(gateway, mac(2), b"to the gateway");
        b.tx.send(to_gateway.clone()).await.unwrap();
        let marker = frame(MAC_BROADCAST, mac(2), b"marker");
        b.tx.send(marker.clone()).await.unwrap();
        assert_eq!(a.rx.recv().await.unwrap(), marker);
        assert_eq!(trunk.rx.recv().await.unwrap(), to_gateway);
    }

    /// Review F29 at the switch: a held address and the DHCP server role
    /// are let go with the port that held them.
    #[tokio::test]
    async fn what_a_port_bound_goes_with_the_port() {
        use crate::net::frame::arp_reply_build;
        let sw = Switch::new("seg0".into());
        let svc = sw.add_channel_port(PortClass::Service);
        let a = sw.add_channel_port(GUEST);
        let mut b = sw.add_channel_port(GUEST);
        let ip = Ipv4Addr::new(10, 0, 0, 1);
        sw.bind_mac(svc.id, mac(0x47));
        sw.bind_ip(svc.id, ip);
        sw.bind_dhcp_server(svc.id);
        // A guest port binds nothing.
        sw.bind_ip(a.id, Ipv4Addr::new(10, 0, 0, 9));
        sw.bind_dhcp_server(a.id);
        {
            let inner = sw.inner.lock_recover();
            assert_eq!(inner.bound_ips.len(), 1);
            assert_eq!(inner.dhcp_server, Some(svc.id));
        }

        sw.remove_port(svc.id);
        {
            let inner = sw.inner.lock_recover();
            assert!(inner.bound_macs.is_empty());
            assert!(inner.bound_ips.is_empty());
            assert_eq!(inner.dhcp_server, None);
        }
        // With no holder the address is anyone's again.
        let arp = Bytes::from(arp_reply_build(mac(1), ip, MAC_BROADCAST, ip));
        a.tx.send(arp.clone()).await.unwrap();
        assert_eq!(b.rx.recv().await.unwrap(), arp);
    }
}
