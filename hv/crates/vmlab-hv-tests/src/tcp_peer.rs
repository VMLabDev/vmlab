//! A test peer on vmlab's switch socket that a guest reaches over TCP: the
//! DHCP server and the gateway's ARP of [`crate::switch`], and a minimal TCP
//! endpoint at the gateway's address with two services (card RC6 of phase
//! raspi, its transfer test):
//!
//! - [`SINK_PORT`] takes one stream and keeps its length and its SHA-256;
//! - [`SOURCE_PORT`] sends a fixed pseudo-random stream of the length given
//!   at bind and closes, the SHA-256 of which is [`TcpPeer::source_sha256`].
//!
//! The TCP is the least that a Linux peer completes a transfer with: an
//! MSS option and no other, a fixed window of 64 KiB, in-order receive with
//! a duplicate acknowledgement for anything else, and go-back-N from the
//! first unacknowledged byte after three duplicate acknowledgements or a
//! quiet interval. Every received segment's IPv4 and TCP checksums are
//! verified, and a segment that fails is dropped and counted: the guest's
//! NIC inserted those checksums.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use sha2::{Digest, Sha256};

use crate::switch::{LEASE_IP, SERVER_IP, SWITCH_MAC, build_dhcp_reply, ip_checksum, parse_dhcp};

pub const SINK_PORT: u16 = 9000;
pub const SOURCE_PORT: u16 = 9001;

const WINDOW: u32 = 0xffff;
const MSS: usize = 1460;
const ISS: u32 = 0x1000_0000;
/// Go back to the first unacknowledged byte after this long without
/// progress.
const RETRANSMIT: Duration = Duration::from_millis(300);
const MAX_FRAME: usize = 65535;

const FIN: u8 = 0x01;
const SYN: u8 = 0x02;
const RST: u8 = 0x04;
const PSH: u8 = 0x08;
const ACK: u8 = 0x10;

/// What the peer saw.
#[derive(Debug, Default, Clone)]
pub struct PeerReport {
    /// The lease was acknowledged to this MAC.
    pub leased_to: Option<[u8; 6]>,
    pub arp_replies: usize,
    /// Each stream that the sink took to its end: length and SHA-256.
    pub sunk: Vec<(u64, String)>,
    /// Bytes that the guest acknowledged of each source stream that ended.
    pub sourced: Vec<u64>,
    /// Segments dropped for a wrong IPv4 or TCP checksum.
    pub bad_checksums: usize,
    /// Segments sent again by go-back-N.
    pub retransmissions: u64,
}

pub struct TcpPeer {
    path: PathBuf,
    report: Arc<Mutex<PeerReport>>,
    stopped: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    source_sha256: String,
}

impl TcpPeer {
    /// Bind and serve on a thread. `source_len` is the length of the stream
    /// that [`SOURCE_PORT`] sends.
    pub fn bind(path: &Path, source_len: usize) -> std::io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let source = Arc::new(pseudo_random(source_len));
        let source_sha256 = hex(&Sha256::digest(&source[..]));
        let report = Arc::new(Mutex::new(PeerReport::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let (thread_report, thread_stopped) = (report.clone(), stopped.clone());
        let handle = std::thread::Builder::new()
            .name("tcp-peer".into())
            .spawn(move || {
                Peer {
                    report: thread_report,
                    source,
                    conns: HashMap::new(),
                    guest_mac: None,
                    out: Vec::new(),
                    ip_id: 0,
                }
                .serve(listener, thread_stopped)
            })?;
        Ok(Self {
            path: path.to_path_buf(),
            report,
            stopped,
            handle: Some(handle),
            source_sha256,
        })
    }

    pub fn report(&self) -> PeerReport {
        self.report.lock().clone()
    }

    /// The SHA-256 of what [`SOURCE_PORT`] sends, in hex.
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
}

impl Drop for TcpPeer {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The source stream: splitmix64 of each 8-byte block's index.
fn pseudo_random(len: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(len + 8);
    let mut state = 0x5eed_u64;
    while data.len() < len {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        data.extend_from_slice(&(z ^ (z >> 31)).to_le_bytes());
    }
    data.truncate(len);
    data
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `a` comes after `b` in sequence space.
fn after(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

struct Conn {
    local_port: u16,
    rcv_nxt: u32,
    snd_una: u32,
    snd_nxt: u32,
    /// The highest sequence number sent: what lies below it and above
    /// `snd_nxt` is a retransmission.
    snd_max: u32,
    window: u32,
    mss: usize,
    established: bool,
    hasher: Option<Sha256>,
    received: u64,
    fin_received: bool,
    /// The sequence number of our FIN, once there is one to send.
    fin_seq: Option<u32>,
    last_progress: Instant,
    dup_acks: u32,
}

struct Peer {
    report: Arc<Mutex<PeerReport>>,
    source: Arc<Vec<u8>>,
    conns: HashMap<u16, Conn>,
    guest_mac: Option<[u8; 6]>,
    out: Vec<u8>,
    ip_id: u16,
}

impl Peer {
    fn serve(mut self, listener: UnixListener, stopped: Arc<AtomicBool>) {
        let mut client: Option<UnixStream> = None;
        let mut input = Vec::new();
        let mut chunk = vec![0u8; 256 << 10];
        while !stopped.load(Ordering::Relaxed) {
            if client.is_none() {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(true);
                        client = Some(stream);
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                }
            }
            let stream = client.as_mut().unwrap();
            let mut fd = libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLIN
                    | if self.out.is_empty() {
                        0
                    } else {
                        libc::POLLOUT
                    },
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            unsafe { libc::poll(&mut fd, 1, 5) };
            let mut closed = false;
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => {
                        closed = true;
                        break;
                    }
                    Ok(n) => input.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        closed = true;
                        break;
                    }
                }
            }
            let mut used = 0;
            while input.len() - used >= 4 {
                let len = u32::from_be_bytes(input[used..used + 4].try_into().unwrap()) as usize;
                if len > MAX_FRAME {
                    closed = true;
                    break;
                }
                if input.len() - used < 4 + len {
                    break;
                }
                let frame = input[used + 4..used + 4 + len].to_vec();
                used += 4 + len;
                self.frame(&frame);
            }
            input.drain(..used);
            self.pump(Instant::now());
            while !self.out.is_empty() {
                match stream.write(&self.out) {
                    Ok(0) => break,
                    Ok(n) => {
                        self.out.drain(..n);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            if closed {
                client = None;
                input.clear();
                self.out.clear();
                self.conns.clear();
            }
        }
    }

    fn emit(&mut self, frame: &[u8]) {
        self.out
            .extend_from_slice(&(frame.len() as u32).to_be_bytes());
        self.out.extend_from_slice(frame);
    }

    fn frame(&mut self, frame: &[u8]) {
        if frame.len() < 14 {
            return;
        }
        let source: [u8; 6] = frame[6..12].try_into().unwrap();
        let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
        if ethertype == 0x0806
            && frame.len() >= 42
            && frame[14..22] == [0, 1, 8, 0, 6, 4, 0, 1]
            && frame[38..42] == SERVER_IP.octets()
        {
            let mut reply = frame[..42].to_vec();
            reply[..6].copy_from_slice(&source);
            reply[6..12].copy_from_slice(&SWITCH_MAC);
            reply[20..22].copy_from_slice(&2u16.to_be_bytes());
            reply[32..38].copy_from_slice(&frame[22..28]);
            reply[38..42].copy_from_slice(&frame[28..32]);
            reply[22..28].copy_from_slice(&SWITCH_MAC);
            reply[28..32].copy_from_slice(&SERVER_IP.octets());
            reply.resize(60, 0);
            self.emit(&reply);
            self.report.lock().arp_replies += 1;
            return;
        }
        if ethertype != 0x0800 {
            return;
        }
        if let Some(request) = parse_dhcp(frame) {
            let reply_type = match request.message_type {
                1 => 2,
                3 => 5,
                _ => return,
            };
            if reply_type == 5 {
                self.report.lock().leased_to = Some(source);
            }
            let mut reply = build_dhcp_reply(&request, reply_type, LEASE_IP);
            reply.resize(reply.len().max(60), 0);
            self.emit(&reply);
            return;
        }
        self.tcp(frame, source);
    }

    fn tcp(&mut self, frame: &[u8], source: [u8; 6]) {
        let ip = &frame[14..];
        if ip.len() < 20 || ip[0] >> 4 != 4 || ip[9] != 6 || ip[16..20] != SERVER_IP.octets() {
            return;
        }
        let header = usize::from(ip[0] & 15) * 4;
        let total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
        if header < 20 || total < header + 20 || total > ip.len() {
            return;
        }
        let segment = &ip[header..total];
        if ip_checksum(&ip[..header]) != 0 || tcp_checksum(&ip[12..16], &ip[16..20], segment) != 0 {
            self.report.lock().bad_checksums += 1;
            return;
        }
        self.guest_mac = Some(source);
        let guest_port = u16::from_be_bytes([segment[0], segment[1]]);
        let local_port = u16::from_be_bytes([segment[2], segment[3]]);
        let seq = u32::from_be_bytes(segment[4..8].try_into().unwrap());
        let ack = u32::from_be_bytes(segment[8..12].try_into().unwrap());
        let offset = usize::from(segment[12] >> 4) * 4;
        let flags = segment[13];
        let window = u32::from(u16::from_be_bytes([segment[14], segment[15]]));
        if offset < 20 || offset > segment.len() {
            return;
        }
        let payload = &segment[offset..];
        let now = Instant::now();
        if flags & RST != 0 {
            self.conns.remove(&guest_port);
            return;
        }
        if flags & SYN != 0 {
            if local_port != SINK_PORT && local_port != SOURCE_PORT {
                return;
            }
            let mut mss = MSS;
            let mut at = 20;
            while at < offset {
                match segment[at] {
                    0 => break,
                    1 => at += 1,
                    kind => {
                        let len = usize::from(*segment.get(at + 1).unwrap_or(&0));
                        if len < 2 || at + len > offset {
                            break;
                        }
                        if kind == 2 && len == 4 {
                            mss = mss.min(usize::from(u16::from_be_bytes([
                                segment[at + 2],
                                segment[at + 3],
                            ])));
                        }
                        at += len;
                    }
                }
            }
            let conn = self.conns.entry(guest_port).or_insert(Conn {
                local_port,
                rcv_nxt: seq.wrapping_add(1),
                snd_una: ISS,
                snd_nxt: ISS.wrapping_add(1),
                snd_max: ISS.wrapping_add(1),
                window,
                mss,
                established: false,
                hasher: (local_port == SINK_PORT).then(Sha256::new),
                received: 0,
                fin_received: false,
                fin_seq: None,
                last_progress: now,
                dup_acks: 0,
            });
            if !conn.established {
                self.send_segment(guest_port, ISS, SYN | ACK, &[], true);
            }
            return;
        }
        let Some(conn) = self.conns.get_mut(&guest_port) else {
            return;
        };
        conn.window = window;
        let mut answer = false;
        if flags & ACK != 0 {
            if !conn.established && ack == ISS.wrapping_add(1) {
                conn.established = true;
                conn.snd_una = ack;
                conn.last_progress = now;
            } else if after(ack, conn.snd_una) && !after(ack, conn.snd_max) {
                conn.snd_una = ack;
                if after(ack, conn.snd_nxt) {
                    conn.snd_nxt = ack;
                }
                conn.last_progress = now;
                conn.dup_acks = 0;
            } else if ack == conn.snd_una && payload.is_empty() && conn.snd_una != conn.snd_max {
                conn.dup_acks += 1;
                if conn.dup_acks == 3 {
                    conn.snd_nxt = conn.snd_una;
                    conn.last_progress = now;
                }
            }
        }
        if !payload.is_empty() {
            answer = true;
            if seq == conn.rcv_nxt {
                conn.rcv_nxt = conn.rcv_nxt.wrapping_add(payload.len() as u32);
                conn.received += payload.len() as u64;
                if let Some(hasher) = conn.hasher.as_mut() {
                    hasher.update(payload);
                }
            }
        }
        if flags & FIN != 0 && seq.wrapping_add(payload.len() as u32) == conn.rcv_nxt {
            answer = true;
            if !conn.fin_received {
                conn.fin_received = true;
                conn.rcv_nxt = conn.rcv_nxt.wrapping_add(1);
                if let Some(hasher) = conn.hasher.take() {
                    let digest = hex(&hasher.finalize());
                    let received = conn.received;
                    self.report.lock().sunk.push((received, digest));
                }
            }
        } else if flags & FIN != 0 && conn.fin_received {
            answer = true;
        }
        let conn = self.conns.get_mut(&guest_port).unwrap();
        // Both ends closed and our FIN acknowledged: the stream is over.
        if conn.fin_received
            && conn
                .fin_seq
                .is_some_and(|fin| conn.snd_una == fin.wrapping_add(1))
        {
            if conn.local_port == SOURCE_PORT {
                let acked = u64::from(conn.snd_una.wrapping_sub(ISS).wrapping_sub(2));
                self.report.lock().sourced.push(acked);
            }
            let (snd_nxt, rcv_nxt) = (conn.snd_nxt, conn.rcv_nxt);
            self.conns.remove(&guest_port);
            if answer {
                self.raw_segment(guest_port, local_port, snd_nxt, rcv_nxt, ACK, &[]);
            }
            return;
        }
        if answer {
            let seq = conn.snd_nxt;
            self.send_segment(guest_port, seq, ACK, &[], false);
        }
    }

    /// Send what each connection may: source data within the window, our
    /// FIN once the stream (or the guest's) is over, and retransmissions.
    fn pump(&mut self, now: Instant) {
        let ports: Vec<u16> = self.conns.keys().copied().collect();
        for port in ports {
            loop {
                if self.out.len() > 4 << 20 {
                    return;
                }
                let source_len = self.source.len() as u32;
                let conn = self.conns.get_mut(&port).unwrap();
                if !conn.established {
                    if now.duration_since(conn.last_progress) > RETRANSMIT {
                        conn.last_progress = now;
                        self.send_segment(port, ISS, SYN | ACK, &[], true);
                    }
                    break;
                }
                if conn.snd_una != conn.snd_max
                    && now.duration_since(conn.last_progress) > RETRANSMIT
                {
                    conn.snd_nxt = conn.snd_una;
                    conn.last_progress = now;
                }
                let data_end =
                    ISS.wrapping_add(1)
                        .wrapping_add(if conn.local_port == SOURCE_PORT {
                            source_len
                        } else {
                            0
                        });
                let in_flight = conn.snd_nxt.wrapping_sub(conn.snd_una);
                let room = conn.window.min(WINDOW).saturating_sub(in_flight) as usize;
                if after(data_end, conn.snd_nxt) {
                    let len = (data_end.wrapping_sub(conn.snd_nxt) as usize)
                        .min(conn.mss)
                        .min(room);
                    if len == 0 {
                        break;
                    }
                    let start = conn.snd_nxt.wrapping_sub(ISS).wrapping_sub(1) as usize;
                    let seq = conn.snd_nxt;
                    let retransmit = after(conn.snd_max, seq);
                    conn.snd_nxt = conn.snd_nxt.wrapping_add(len as u32);
                    if after(conn.snd_nxt, conn.snd_max) {
                        conn.snd_max = conn.snd_nxt;
                    }
                    if retransmit {
                        self.report.lock().retransmissions += 1;
                    }
                    let source = self.source.clone();
                    self.send_segment(port, seq, ACK | PSH, &source[start..start + len], false);
                    continue;
                }
                // The data is out: a FIN when the source is done, or when
                // the guest closed its stream to the sink.
                let wants_fin = conn.local_port == SOURCE_PORT || conn.fin_received;
                if wants_fin && conn.snd_nxt == data_end {
                    conn.fin_seq = Some(data_end);
                    conn.snd_nxt = data_end.wrapping_add(1);
                    if after(conn.snd_nxt, conn.snd_max) {
                        conn.snd_max = conn.snd_nxt;
                    }
                    self.send_segment(port, data_end, FIN | ACK, &[], false);
                }
                break;
            }
        }
    }

    fn send_segment(&mut self, port: u16, seq: u32, flags: u8, payload: &[u8], syn_mss: bool) {
        let Some(conn) = self.conns.get(&port) else {
            return;
        };
        let (local, rcv_nxt) = (conn.local_port, conn.rcv_nxt);
        if syn_mss {
            self.raw_segment_options(
                port,
                local,
                seq,
                rcv_nxt,
                flags,
                &[2, 4, 0x05, 0xb4],
                payload,
            );
        } else {
            self.raw_segment(port, local, seq, rcv_nxt, flags, payload);
        }
    }

    fn raw_segment(
        &mut self,
        guest_port: u16,
        local_port: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        payload: &[u8],
    ) {
        self.raw_segment_options(guest_port, local_port, seq, ack, flags, &[], payload);
    }

    #[allow(clippy::too_many_arguments)]
    fn raw_segment_options(
        &mut self,
        guest_port: u16,
        local_port: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        options: &[u8],
        payload: &[u8],
    ) {
        let Some(mac) = self.guest_mac else {
            return;
        };
        let tcp_len = 20 + options.len() + payload.len();
        let mut tcp = Vec::with_capacity(tcp_len);
        tcp.extend_from_slice(&local_port.to_be_bytes());
        tcp.extend_from_slice(&guest_port.to_be_bytes());
        tcp.extend_from_slice(&seq.to_be_bytes());
        tcp.extend_from_slice(&ack.to_be_bytes());
        tcp.push((((20 + options.len()) / 4) as u8) << 4);
        tcp.push(flags);
        tcp.extend_from_slice(&(WINDOW as u16).to_be_bytes());
        tcp.extend_from_slice(&[0, 0, 0, 0]);
        tcp.extend_from_slice(options);
        tcp.extend_from_slice(payload);
        let sum = tcp_checksum(&SERVER_IP.octets(), &LEASE_IP.octets(), &tcp);
        tcp[16..18].copy_from_slice(&sum.to_be_bytes());
        let mut ip = vec![0u8; 20];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&((20 + tcp_len) as u16).to_be_bytes());
        self.ip_id = self.ip_id.wrapping_add(1);
        ip[4..6].copy_from_slice(&self.ip_id.to_be_bytes());
        ip[6] = 0x40;
        ip[8] = 64;
        ip[9] = 6;
        ip[12..16].copy_from_slice(&SERVER_IP.octets());
        ip[16..20].copy_from_slice(&LEASE_IP.octets());
        let sum = ip_checksum(&ip);
        ip[10..12].copy_from_slice(&sum.to_be_bytes());
        let mut frame = Vec::with_capacity(14 + 20 + tcp_len);
        frame.extend_from_slice(&mac);
        frame.extend_from_slice(&SWITCH_MAC);
        frame.extend_from_slice(&0x0800u16.to_be_bytes());
        frame.extend_from_slice(&ip);
        frame.extend_from_slice(&tcp);
        frame.resize(frame.len().max(60), 0);
        self.emit(&frame);
    }
}

/// The TCP checksum over the IPv4 pseudo-header: 0 for a segment whose
/// checksum field is right, the field's value for one whose field is 0.
fn tcp_checksum(source: &[u8], destination: &[u8], segment: &[u8]) -> u16 {
    let mut pseudo = Vec::with_capacity(12 + segment.len());
    pseudo.extend_from_slice(source);
    pseudo.extend_from_slice(destination);
    pseudo.extend_from_slice(&[0, 6]);
    pseudo.extend_from_slice(&(segment.len() as u16).to_be_bytes());
    pseudo.extend_from_slice(segment);
    ip_checksum(&pseudo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_stream_is_fixed_and_the_checksum_helper_verifies() {
        let data = pseudo_random(20);
        assert_eq!(data, pseudo_random(20));
        assert_eq!(data[..8], pseudo_random(8)[..]);
        let mut segment = vec![0u8; 24];
        segment[0..2].copy_from_slice(&9000u16.to_be_bytes());
        segment[20..].copy_from_slice(b"data");
        let sum = tcp_checksum(&[10, 42, 0, 1], &[10, 42, 0, 50], &segment);
        segment[16..18].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(tcp_checksum(&[10, 42, 0, 1], &[10, 42, 0, 50], &segment), 0);
        assert!(after(5, 3) && !after(3, 5) && after(1, u32::MAX));
    }
}
