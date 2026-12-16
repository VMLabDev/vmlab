//! The body of the fuzz target `nat_tcp` (P39 of
//! `docs/reviews/fuzz-coverage.md`): the guest TCP state machine of the NAT
//! engine, driven through [`NatEngine::handle_frame`] with no host socket.
//!
//! The engine gets a [`Connector`] that hands each guest-opened flow one end
//! of an in-memory pipe and keeps the other end for the script, and a
//! [`Pinger`] that probes nothing. Frames other than TCP are not fed in: the
//! UDP path opens host sockets. Time is tokio's paused clock, moved on only
//! by the script, so retransmissions, the connect timeout and the idle reset
//! run when the script says.
//!
//! The script plays the guest and the host side of up to six flows: four
//! the guest opens, two the engine opens toward the guest
//! ([`NatEngine::open_tcp_to_guest`]). Each payload the guest sends is a
//! fixed function of its sequence numbers, and so is each byte the host
//! side writes. The oracle adds to the sanitizers that every frame the
//! engine emits is IPv4 and TCP with valid checksums, that every byte it
//! delivers to the guest is the host's byte at that sequence number and one
//! the host side wrote, and that every byte the host side reads is the
//! guest's next byte of the flow. A raw frame from the script turns the
//! byte checks off for the rest of the input, since its payload follows no
//! such function.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use ipnet::Ipv4Net;
use tokio::io::ReadBuf;
use tokio::sync::mpsc;

use super::vtcp::{Connector, GuestStream, HostConn};
use super::{NatConfig, NatEngine, Pinger};
use crate::config::model::MacAddr;
use crate::net::frame::{
    self, ETHERTYPE_IPV4, EthView, IPPROTO_TCP, Ipv4View, TCP_ACK, TCP_FIN, TCP_RST, TCP_SYN,
    TcpFields, TcpView,
};

const GW_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
const GW_MAC: MacAddr = MacAddr([0x52, 0x56, 0, 0, 0, 2]);
const GUEST_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
const GUEST_MAC: MacAddr = MacAddr([0x52, 0x54, 0, 0x12, 0x34, 0x56]);
/// Flows the guest opens: slots `0..PASSIVE`; the engine's: the rest.
const PASSIVE: usize = 4;
const SLOTS: usize = 6;

/// The guest's byte at sequence number `seq`.
fn guest_byte(seq: u32) -> u8 {
    (seq.wrapping_mul(0x9E37_79B1) >> 24) as u8
}

/// The host side's byte at the engine's sequence number `seq`.
fn host_byte(seq: u32) -> u8 {
    (seq.wrapping_mul(0x85EB_CA77) >> 24) as u8 ^ 0x5a
}

/// Poll `fut` once, with a waker that does nothing: the script never waits.
fn poll_once<F: Future>(fut: F) -> Option<F::Output> {
    let mut fut = pin!(fut);
    match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(out) => Some(out),
        Poll::Pending => None,
    }
}

/// Probes nothing: no ICMP frame is fed in.
struct NoPing;

#[async_trait]
impl Pinger for NoPing {
    async fn ping(&self, _: Ipv4Addr) -> bool {
        false
    }
}

/// What a connect to one destination does.
#[derive(Clone, Copy)]
enum Answer {
    /// A pipe of this many bytes.
    Pipe(usize),
    Refuse,
    /// Never answers: the flow's connect timeout ends it.
    Hang,
}

/// Hands each flow one end of a pipe and keeps the other for the script.
#[derive(Default)]
struct Pipes {
    answers: Mutex<HashMap<Ipv4Addr, Answer>>,
    /// The script's ends, in the order the flows connected, per destination.
    ends: Mutex<HashMap<Ipv4Addr, VecDeque<tokio::io::DuplexStream>>>,
}

#[async_trait]
impl Connector for Pipes {
    async fn connect(&self, dst: SocketAddrV4) -> std::io::Result<Box<dyn HostConn>> {
        let answer = self
            .answers
            .lock()
            .expect("not poisoned")
            .get(dst.ip())
            .copied()
            .unwrap_or(Answer::Pipe(64 * 1024));
        match answer {
            Answer::Pipe(capacity) => {
                let (ours, theirs) = tokio::io::duplex(capacity);
                self.ends
                    .lock()
                    .expect("not poisoned")
                    .entry(*dst.ip())
                    .or_default()
                    .push_back(theirs);
                Ok(Box::new(ours))
            }
            Answer::Refuse => Err(std::io::ErrorKind::ConnectionRefused.into()),
            Answer::Hang => std::future::pending().await,
        }
    }
}

/// One flow as the script sees it.
struct Slot {
    guest_port: u16,
    /// The flow's other end: a destination the guest dials, or the gateway.
    dst_ip: Ipv4Addr,
    dst_port: u16,
    /// The engine's initial sequence number, from its SYN.
    engine_isn: Option<u32>,
    /// The guest's last SYN.
    guest_isn: u32,
    /// The sequence number of the guest's first byte of the flow.
    base: Option<u32>,
    /// The host side's end: a pipe end, or an active open's stream.
    host: Option<Box<dyn HostConn>>,
    /// Bytes the host side has read and written.
    read: u32,
    written: u32,
    /// An active open in flight hands its stream here.
    opened: Arc<Mutex<Option<GuestStream>>>,
}

impl Slot {
    fn new(i: usize) -> Self {
        let passive = i < PASSIVE;
        Self {
            guest_port: if passive {
                40000 + i as u16
            } else {
                20 + i as u16
            },
            dst_ip: if passive {
                Ipv4Addr::new(192, 0, 2, 1 + i as u8)
            } else {
                GW_IP
            },
            dst_port: if passive { 80 } else { 0 },
            engine_isn: None,
            guest_isn: 0,
            base: None,
            host: None,
            read: 0,
            written: 0,
            opened: Arc::new(Mutex::new(None)),
        }
    }

    /// A new flow in this slot: what the script knew of the last is gone.
    fn restart(&mut self, engine_isn: u32) {
        self.engine_isn = Some(engine_isn);
        self.base = None;
        self.host = None;
        self.read = 0;
        self.written = 0;
    }
}

/// The bytes of a script; past the end every field is zero.
struct Script<'a>(&'a [u8]);

impl<'a> Script<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (head, rest) = self.0.split_at(n.min(self.0.len()));
        self.0 = rest;
        head
    }

    fn byte(&mut self) -> u8 {
        self.take(1).first().copied().unwrap_or(0)
    }

    fn u16(&mut self) -> u16 {
        u16::from_be_bytes([self.byte(), self.byte()])
    }

    fn u32(&mut self) -> u32 {
        u32::from_be_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }
}

/// Run one script on a fresh runtime, so nothing of one input outlives it.
pub fn one(data: &[u8]) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("a current-thread runtime builds");
    runtime.block_on(session(data));
}

struct Run {
    engine: Arc<NatEngine>,
    output: mpsc::Receiver<Bytes>,
    pipes: Arc<Pipes>,
    slots: Vec<Slot>,
    /// A raw frame went in: the byte checks are off.
    raw: bool,
}

async fn session(data: &[u8]) {
    let mut r = Script(data);
    let mtu = 576 + r.u16() % 8500;
    let pipes = Arc::new(Pipes::default());
    let (tx, output) = mpsc::channel(1 << 14);
    let engine = NatEngine::with_seams(
        NatConfig {
            gw_ip: GW_IP,
            gw_mac: GW_MAC,
            mtu,
        },
        tx,
        Arc::new(NoPing),
        pipes.clone(),
    );
    engine.set_lab_subnets(vec![
        Ipv4Net::new(Ipv4Addr::new(10, 0, 3, 0), 24).expect("a /24 is a valid prefix"),
    ]);
    let mut run = Run {
        engine,
        output,
        pipes,
        slots: (0..SLOTS).map(Slot::new).collect(),
        raw: false,
    };
    while !r.0.is_empty() {
        let op = r.byte();
        let i = usize::from(op >> 4) % SLOTS;
        match op & 0x0f {
            0 => run.syn(i, &mut r).await,
            1..=4 => run.segment(i, &mut r).await,
            5 => run.host_write(i, &mut r),
            6 => run.host_read(i, &mut r),
            7 => {
                if let Some(host) = run.slots[i].host.as_mut() {
                    let _ = poll_once(std::future::poll_fn(|cx| {
                        Pin::new(&mut **host).poll_shutdown(cx)
                    }));
                }
            }
            8 => run.slots[i].host = None,
            9 => {
                let step = r.byte();
                let by = if step == 255 {
                    Duration::from_secs(301)
                } else {
                    Duration::from_millis(u64::from(step) * 50)
                };
                tokio::time::advance(by).await;
            }
            10 => run.active_open(i),
            11 => run.raw_frame(&mut r).await,
            _ => {}
        }
        run.settle().await;
    }
}

impl Run {
    /// Let every task run until none can, taking what the engine emitted and
    /// what the connector and the active opens handed over.
    async fn settle(&mut self) {
        for _ in 0..8 {
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            self.drain();
            for slot in &mut self.slots {
                if slot.host.is_none()
                    && let Some(stream) = slot.opened.lock().expect("not poisoned").take()
                {
                    slot.host = Some(Box::new(stream));
                }
            }
        }
    }

    /// Check each frame the engine emitted, and learn from it.
    fn drain(&mut self) {
        while let Ok(eth_frame) = self.output.try_recv() {
            let eth = EthView::parse(&eth_frame).expect("an emitted frame is ethernet");
            assert_eq!(eth.ethertype(), ETHERTYPE_IPV4);
            let ip = Ipv4View::parse(eth.payload()).expect("an emitted frame is IPv4");
            assert!(ip.checksum_valid(), "emitted IPv4 checksum");
            assert_eq!(ip.proto(), IPPROTO_TCP, "only TCP is fed in");
            let tcp = TcpView::parse(ip.payload()).expect("an emitted frame is TCP");
            assert!(
                tcp.checksum_valid(ip.src(), ip.dst()),
                "emitted TCP checksum"
            );
            if ip.dst() != GUEST_IP {
                continue;
            }
            let Some(i) = self.slots.iter().position(|s| {
                s.guest_port == tcp.dst_port()
                    && s.dst_ip == ip.src()
                    && (s.dst_port == tcp.src_port() || (s.dst_ip == GW_IP && tcp.is_syn()))
            }) else {
                continue;
            };
            let passive = i < PASSIVE;
            let slot = &mut self.slots[i];
            let (seq, flags) = (tcp.seq(), tcp.flags());
            if flags & TCP_SYN != 0 {
                if slot.engine_isn != Some(seq) {
                    slot.restart(seq);
                    if passive {
                        // A SYN-ACK follows the connect that gave its flow
                        // a pipe, in the same poll of the flow's task: the
                        // newest end is this flow's, and an older one is of
                        // a flow the script no longer follows.
                        slot.host = self
                            .pipes
                            .ends
                            .lock()
                            .expect("not poisoned")
                            .remove(&slot.dst_ip)
                            .and_then(|mut ends| ends.pop_back())
                            .map(|end| Box::new(end) as Box<dyn HostConn>);
                    } else {
                        slot.dst_port = tcp.src_port();
                    }
                }
                if passive && slot.base.is_none() {
                    slot.base = Some(tcp.ack());
                }
                continue;
            }
            if slot.base.is_none() && flags & TCP_ACK != 0 && flags & TCP_RST == 0 {
                slot.base = Some(tcp.ack());
            }
            let payload = tcp.payload();
            if self.raw || payload.is_empty() {
                continue;
            }
            let isn = slot.engine_isn.expect("data follows the engine's SYN");
            let at = seq.wrapping_sub(isn.wrapping_add(1));
            assert!(
                u64::from(at) + payload.len() as u64 <= u64::from(slot.written),
                "the engine sent bytes {at}+{} the host side has not written ({})",
                payload.len(),
                slot.written
            );
            for (j, b) in payload.iter().enumerate() {
                assert_eq!(
                    *b,
                    host_byte(seq.wrapping_add(j as u32)),
                    "the guest got another byte than the host wrote"
                );
            }
        }
    }

    /// A guest SYN opening slot `i`, with what the connect to its
    /// destination does and the destination itself for the first slot.
    async fn syn(&mut self, i: usize, r: &mut Script<'_>) {
        let isn = r.u32();
        let answer = match r.byte() % 4 {
            0 | 1 => Answer::Pipe(1 + usize::from(r.u16())),
            2 => Answer::Refuse,
            _ => Answer::Hang,
        };
        if i == 0 {
            // A destination the engine refuses: the host's loopback, the
            // gateway itself, an address of the lab.
            self.slots[0].dst_ip = match r.byte() % 4 {
                0 => Ipv4Addr::new(192, 0, 2, 1),
                1 => Ipv4Addr::new(127, 0, 0, 1),
                2 => GW_IP,
                _ => Ipv4Addr::new(10, 0, 3, 9),
            };
        }
        let slot = &mut self.slots[i];
        if i >= PASSIVE {
            return;
        }
        slot.guest_isn = isn;
        self.pipes
            .answers
            .lock()
            .expect("not poisoned")
            .insert(slot.dst_ip, answer);
        let options = mss_options(r);
        let window = r.u16();
        self.send(i, isn, 0, TCP_SYN, window, &options, &[]).await;
    }

    /// A guest segment on slot `i`, its sequence and acknowledgement numbers
    /// near where the flow is, or anywhere.
    async fn segment(&mut self, i: usize, r: &mut Script<'_>) {
        let mode = r.byte();
        let flags = r.byte() & 0x3f;
        let slot = &self.slots[i];
        let near = |r: &mut Script<'_>, at: u32| at.wrapping_add(r.u16() as i16 as u32);
        let seq = if mode & 1 == 0 {
            near(r, slot.guest_isn.wrapping_add(1))
        } else {
            r.u32()
        };
        let ack = if mode & 2 == 0 {
            near(r, slot.engine_isn.unwrap_or(0).wrapping_add(1))
        } else {
            r.u32()
        };
        if i >= PASSIVE && flags & TCP_SYN != 0 {
            // An active open's SYN-ACK starts the guest's side.
            self.slots[i].guest_isn = seq;
        }
        let window = r.u16();
        let options = if mode & 4 == 0 {
            Vec::new()
        } else {
            mss_options(r)
        };
        let len = usize::from(r.u16() % 4096);
        let data_seq = seq.wrapping_add(u32::from(flags & TCP_SYN != 0));
        let payload: Vec<u8> = (0..len as u32)
            .map(|j| guest_byte(data_seq.wrapping_add(j)))
            .collect();
        let flags = if mode & 8 == 0 {
            flags
        } else {
            flags | TCP_FIN
        };
        self.send(i, seq, ack, flags, window, &options, &payload)
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn send(
        &mut self,
        i: usize,
        seq: u32,
        ack: u32,
        flags: u8,
        window: u16,
        options: &[u8],
        payload: &[u8],
    ) {
        let slot = &self.slots[i];
        let seg = frame::tcp_build(
            GUEST_IP,
            slot.dst_ip,
            TcpFields {
                src_port: slot.guest_port,
                dst_port: slot.dst_port,
                seq,
                ack,
                flags,
                window,
                options,
            },
            payload,
        );
        let Some(packet) =
            seg.and_then(|seg| frame::ipv4_build(GUEST_IP, slot.dst_ip, IPPROTO_TCP, 64, &seg, 1))
        else {
            return;
        };
        let eth = frame::eth_build(GW_MAC, GUEST_MAC, ETHERTYPE_IPV4, &packet);
        self.engine.handle_frame(Bytes::from(eth)).await;
    }

    /// The host side writes the next bytes of its stream, as many as its
    /// end takes now.
    fn host_write(&mut self, i: usize, r: &mut Script<'_>) {
        let n = u32::from(r.u16() % 8192);
        let slot = &mut self.slots[i];
        let (Some(host), Some(isn)) = (slot.host.as_mut(), slot.engine_isn) else {
            return;
        };
        let from = isn.wrapping_add(1).wrapping_add(slot.written);
        let bytes: Vec<u8> = (0..n).map(|j| host_byte(from.wrapping_add(j))).collect();
        let wrote = poll_once(std::future::poll_fn(|cx| {
            Pin::new(&mut **host).poll_write(cx, &bytes)
        }));
        if let Some(Ok(n)) = wrote {
            slot.written = slot.written.wrapping_add(n as u32);
        }
    }

    /// The host side reads what its end holds now: the guest's next bytes.
    fn host_read(&mut self, i: usize, r: &mut Script<'_>) {
        let mut buf = vec![0; 1 + usize::from(r.u16() % 8192)];
        let slot = &mut self.slots[i];
        let Some(host) = slot.host.as_mut() else {
            return;
        };
        let mut read = ReadBuf::new(&mut buf);
        let polled = poll_once(std::future::poll_fn(|cx| {
            Pin::new(&mut **host).poll_read(cx, &mut read)
        }));
        if !matches!(polled, Some(Ok(()))) {
            return;
        }
        let got = read.filled();
        if !self.raw {
            let base = slot
                .base
                .expect("a flow with data knows the guest's first byte");
            let from = base.wrapping_add(slot.read);
            for (j, b) in got.iter().enumerate() {
                assert_eq!(
                    *b,
                    guest_byte(from.wrapping_add(j as u32)),
                    "the host side read another byte than the guest sent"
                );
            }
        }
        slot.read = slot.read.wrapping_add(got.len() as u32);
    }

    /// The engine opens a connection to the guest's port of slot `i`.
    fn active_open(&mut self, i: usize) {
        if i < PASSIVE {
            return;
        }
        let slot = &mut self.slots[i];
        slot.opened = Arc::new(Mutex::new(None));
        let opened = slot.opened.clone();
        let engine = self.engine.clone();
        let port = slot.guest_port;
        tokio::spawn(async move {
            if let Ok(stream) = engine.open_tcp_to_guest(GUEST_IP, port).await {
                *opened.lock().expect("not poisoned") = Some(stream);
            }
        });
    }

    /// A frame of the script's own bytes, if it is IPv4 and TCP.
    async fn raw_frame(&mut self, r: &mut Script<'_>) {
        let len = usize::from(r.u16() % 2048);
        let bytes = r.take(len);
        let is_tcp = EthView::parse(bytes)
            .filter(|eth| eth.ethertype() == ETHERTYPE_IPV4)
            .and_then(|eth| Ipv4View::parse(eth.payload()).map(|ip| ip.proto() == IPPROTO_TCP))
            .unwrap_or(false);
        if is_tcp {
            self.raw = true;
            self.engine
                .handle_frame(Bytes::copy_from_slice(bytes))
                .await;
        }
    }
}

/// TCP options for a SYN: none, an MSS, or the script's own bytes.
fn mss_options(r: &mut Script<'_>) -> Vec<u8> {
    match r.byte() % 3 {
        0 => Vec::new(),
        1 => {
            let [hi, lo] = r.u16().to_be_bytes();
            vec![2, 4, hi, lo]
        }
        _ => {
            let n = usize::from(r.byte() % 41);
            r.take(n).to_vec()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes the ops of a script.
    #[derive(Default)]
    struct Ops(Vec<u8>);

    impl Ops {
        fn op(mut self, slot: u8, op: u8, fields: &[u8]) -> Self {
            self.0.push(slot << 4 | op);
            self.0.extend_from_slice(fields);
            self
        }
    }

    /// A script that opens a flow across the wrap of the sequence number,
    /// carries bytes both ways and closes it passes the oracle.
    #[test]
    fn a_whole_flow_passes_the_oracle() {
        let isn: u32 = 0xffff_fff0; // across the wrap
        let mut ops = Ops(vec![0x05, 0x96]); // mtu 576 + 1430
        // SYN: isn, a pipe of 4096, an MSS of 1460, window 65535.
        let mut syn = isn.to_be_bytes().to_vec();
        syn.extend_from_slice(&[0, 0x0f, 0xff, 1, 0x05, 0xb4, 0xff, 0xff]);
        ops = ops.op(1, 0, &syn);
        // ACK of the SYN-ACK with 300 bytes.
        let seg = |seq_off: i16, flags: u8, len: u16| {
            let mut f = vec![0, flags];
            f.extend_from_slice(&seq_off.to_be_bytes());
            f.extend_from_slice(&0i16.to_be_bytes());
            f.extend_from_slice(&[0xff, 0xff]);
            f.extend_from_slice(&len.to_be_bytes());
            f
        };
        ops = ops.op(1, 1, &seg(0, TCP_ACK, 300));
        ops = ops.op(1, 6, &[0x10, 0]); // host reads
        ops = ops.op(1, 5, &[0x01, 0x00]); // host writes 256
        ops = ops.op(1, 9, &[20]); // a second
        ops = ops.op(1, 7, &[]); // host shuts down
        ops = ops.op(1, 9, &[255]); // past the idle reset
        one(&ops.0);
    }

    /// Every kind of op on every slot, with time moving, never trips the
    /// oracle.
    #[test]
    fn each_op_on_each_slot_passes_the_oracle() {
        let mut ops = Ops(vec![0, 0]);
        for slot in 0..SLOTS as u8 {
            for op in 0..12u8 {
                ops = ops.op(slot, op, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
            }
        }
        one(&ops.0);
    }
}
