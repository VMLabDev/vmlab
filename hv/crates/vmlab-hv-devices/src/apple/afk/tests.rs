//! P3 of card Z28: AFK and the two EPIC services as a script, through the
//! DCP's registers. Card Z29 adds the third, m1n1's `disp0-service`, held
//! as m1n1 v1.9.9 holds it (`src/afk.c`: `afk_epic_start_ep`,
//! `afk_epic_start_interface`, `afk_epic_command`; `src/dcp_iboot.c`;
//! `src/display.c`: `display_configure`). The AP's side below holds the conversation as Linux's
//! `apple-dcp` of the fork at `asahi-7.3.4-2` does (`afk.c`: `afk_start`,
//! `afk_getbuf`, `afk_init_rxtx`, `afk_recv`, `afk_recv_handle_init`,
//! `afk_send_epic`, `afk_send_command`, `afk_service_call`;
//! `epic/dpavservep.c`: `dcpavserv_init` and `dcpavserv_copy_edid`;
//! `parser.c`: `parse_epic_service_init`). Written again from those facts,
//! nothing copied.

use std::sync::{Arc, Mutex};

use super::*;
use crate::apple::asc::{Asc, CPU_CTRL, CPU_CTRL_START, DCP_ENDPOINTS, MAILBOX};
use crate::apple::iomfb::{MODES, dict};
use crate::apple::mailbox;
use crate::apple::rtkit::{
    BUFFER_REQUEST, EP_MGMT, EPMAP_LAST, EPMAP_MORE, MGMT_EPMAP, MGMT_HELLO_REPLY,
    MGMT_SET_AP_PWR_STATE, MGMT_STARTEP, PWR_ON, SERVICES, STARTEP_FLAG, with_kind,
};
use crate::{BusDevice, Resettable, Snapshot};
use vmlab_hv_proto::machine::AppleDcpEndpoint;

/// The guest memory the DCP's DART shows it: bus addresses from 0.
type Memory = Arc<Mutex<Vec<u8>>>;

/// Where the AP's AFK buffer of each endpoint is, and its command buffers.
const BUFFERS: [u64; 3] = [0x10_0000, 0x11_0000, 0x12_0000];
/// The AFK buffer of an endpoint of card YC4: one each, after those.
fn unserved_buffer(ep: u8) -> u64 {
    0x13_0000 + u64::from(ep - 0x20) * BUFFER_SIZE
}
const TXBUF: u64 = 0x20_0000;
const RXBUF: u64 = 0x28_0000;

/// The driver's `EDID_BUF_SIZE`: 8 leading bytes and 32 KiB.
const EDID_BUF_SIZE: u64 = 8 + 0x8000;

fn dcp(memory: &Memory) -> Asc {
    dcp_of(memory, true, &[])
}

/// The DCP with the endpoints of `unserved` beside its four (card YC4).
fn dcp_listed(memory: &Memory, unserved: &[AppleDcpEndpoint]) -> Asc {
    dcp_of(memory, true, unserved)
}

/// The DCP, or the second DCP with no display connected (card YC3).
fn dcp_with(memory: &Memory, display: bool) -> Asc {
    dcp_of(memory, display, &[])
}

/// The DCP with the endpoints of `unserved`, or the second DCP.
fn dcp_of(memory: &Memory, display: bool, unserved: &[AppleDcpEndpoint]) -> Asc {
    let write = {
        let memory = memory.clone();
        Arc::new(move |iova: u64, bytes: &[u8]| {
            let mut memory = memory.lock().unwrap();
            let Some(slot) = memory.get_mut(iova as usize..iova as usize + bytes.len()) else {
                return false;
            };
            slot.copy_from_slice(bytes);
            true
        })
    };
    let read = {
        let memory = memory.clone();
        Arc::new(move |iova: u64, bytes: &mut [u8]| {
            let memory = memory.lock().unwrap();
            let Some(slot) = memory.get(iova as usize..iova as usize + bytes.len()) else {
                return false;
            };
            bytes.copy_from_slice(slot);
            true
        })
    };
    if display {
        Asc::dcp_with("apple/dcp", write, read, unserved)
    } else {
        Asc::dcp_without_display("apple/dcpext", write, read)
    }
}

fn send(asc: &mut Asc, ep: u8, msg: u64) {
    asc.write(MAILBOX + mailbox::A2I_SEND0, &msg.to_le_bytes());
    asc.write(MAILBOX + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
}

fn read64(asc: &mut Asc, offset: u64) -> u64 {
    let mut bytes = [0; 8];
    asc.read(offset, &mut bytes);
    u64::from_le_bytes(bytes)
}

fn poll(asc: &mut Asc) -> Vec<(u8, u64)> {
    let mut got = Vec::new();
    loop {
        let mut control = [0; 4];
        asc.read(MAILBOX + mailbox::I2A_CONTROL, &mut control);
        if u32::from_le_bytes(control) & mailbox::CONTROL_EMPTY != 0 {
            return got;
        }
        let msg0 = read64(asc, MAILBOX + mailbox::I2A_RECV0);
        let msg1 = read64(asc, MAILBOX + mailbox::I2A_RECV1);
        got.push((msg1 as u8, msg0));
    }
}

/// RTKit's boot as Linux's `apple-dcp` runs it, with the DCP's
/// application endpoints started.
fn boot_rtkit(asc: &mut Asc) {
    boot_rtkit_with(asc, &DCP_ENDPOINTS);
}

/// The same boot, starting the application endpoints `apps`. It gives the
/// endpoints that the map names from `0x20` to `0x3f`.
fn boot_rtkit_with(asc: &mut Asc, apps: &[u8]) -> Vec<u8> {
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    poll(asc);
    send(asc, EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    poll(asc);
    send(asc, EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    let map = poll(asc);
    assert_eq!(map.len(), 1, "one EPMAP: {map:x?}");
    assert_eq!(map[0].0, EP_MGMT);
    assert_eq!((map[0].1 >> 32) & 7, 1, "the group from 0x20");
    assert_ne!(map[0].1 & EPMAP_LAST, 0, "the last group");
    let mapped = (0..32u8)
        .filter(|bit| map[0].1 & (1 << bit) != 0)
        .map(|bit| 0x20 + bit)
        .collect();
    send(asc, EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST));
    for ep in SERVICES {
        send(
            asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    poll(asc);
    for (n, ep) in SERVICES.into_iter().enumerate() {
        send(
            asc,
            ep,
            with_kind(BUFFER_REQUEST, (1 << 44) | (0x4000 + n as u64 * 0x4000)),
        );
    }
    poll(asc);
    send(
        asc,
        EP_MGMT,
        with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
    );
    poll(asc);
    for ep in apps {
        send(
            asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(*ep) << 32) | STARTEP_FLAG),
        );
    }
    assert_eq!(poll(asc), vec![]);
    mapped
}

fn rd(memory: &Memory, at: u64, len: usize) -> Vec<u8> {
    memory.lock().unwrap()[at as usize..at as usize + len].to_vec()
}

fn wr(memory: &Memory, at: u64, bytes: &[u8]) {
    memory.lock().unwrap()[at as usize..at as usize + bytes.len()].copy_from_slice(bytes);
}

fn rd32(memory: &Memory, at: u64) -> u32 {
    u32_at(&rd(memory, at, 4), 0)
}

/// A ring as the AP holds it (`struct afk_ringbuffer`).
#[derive(Clone, Copy, Debug)]
struct Ring {
    /// The bus address of its header.
    header: u64,
    bufsz: u32,
    layout: RingLayout,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            header: 0,
            bufsz: 0,
            layout: RingLayout::BLOCKS,
        }
    }
}

impl Ring {
    fn data(&self) -> u64 {
        self.header + self.layout.header()
    }
}

/// An EPIC message the AP read.
#[derive(Debug)]
struct Epic {
    channel: u32,
    kind: u32,
    category: u8,
    subtype: u16,
    tag: u16,
    payload: Vec<u8>,
}

/// The AP's side of one AFK endpoint (`struct apple_dcp_afkep`).
struct Endpoint {
    ep: u8,
    buffer: u64,
    tx: Ring,
    rx: Ring,
    started: bool,
    seq: u16,
    cmd_tag: u8,
    /// The services the AP matched: channel, name, `EPICName`, unit.
    services: Vec<(u32, String, Option<String>, Option<i64>)>,
}

struct Ap {
    asc: Asc,
    memory: Memory,
    layout: RingLayout,
}

impl Ap {
    fn new() -> Self {
        Self::with(true)
    }

    /// The AP of the second DCP, which has no display (card YC3).
    fn without_display() -> Self {
        Self::with(false)
    }

    fn with(display: bool) -> Self {
        let memory: Memory = Arc::new(Mutex::new(vec![0; 0x30_0000]));
        let mut asc = dcp_with(&memory, display);
        boot_rtkit(&mut asc);
        Self {
            asc,
            memory,
            layout: RingLayout::BLOCKS,
        }
    }

    /// The AP of a kernel under the monitors (card #3258).
    fn under_monitors() -> Self {
        let memory: Memory = Arc::new(Mutex::new(vec![0; 0x30_0000]));
        let mut asc = dcp_with(&memory, true).under_monitors(true);
        boot_rtkit(&mut asc);
        Self {
            asc,
            memory,
            layout: RingLayout::LINES,
        }
    }

    /// The AP of a DCP with the endpoints of `unserved` (card YC4), each
    /// started beside the four.
    fn listed(unserved: &[AppleDcpEndpoint]) -> Self {
        let memory: Memory = Arc::new(Mutex::new(vec![0; 0x30_0000]));
        let mut asc = dcp_listed(&memory, unserved);
        let mut apps = DCP_ENDPOINTS.to_vec();
        apps.extend(unserved.iter().map(|ep| ep.number()));
        boot_rtkit_with(&mut asc, &apps);
        Self {
            asc,
            memory,
            layout: RingLayout::BLOCKS,
        }
    }

    fn endpoint(ep: u8) -> Endpoint {
        Endpoint {
            ep,
            buffer: match ep {
                SYSTEM_ENDPOINT => BUFFERS[0],
                DPAV_ENDPOINT => BUFFERS[1],
                disp0::ENDPOINT => BUFFERS[2],
                other => unserved_buffer(other),
            },
            tx: Ring::default(),
            rx: Ring::default(),
            started: false,
            seq: 0,
            cmd_tag: 0,
            services: Vec::new(),
        }
    }

    /// `afk_start`, and the work of `afk_receive_message_worker` on every
    /// message the DCP answers with, until `START_ACK`.
    fn start(&mut self, ep: u8) -> Endpoint {
        let mut e = Self::endpoint(ep);
        send(&mut self.asc, ep, INIT << 48);
        self.work(&mut e);
        assert!(e.started, "afk_start would wait 1 s on {ep:#x}");
        e
    }

    /// The worker: each message of the DCP on the endpoint, as the driver
    /// handles it.
    fn work(&mut self, e: &mut Endpoint) {
        let mut queue: std::collections::VecDeque<u64> = poll(&mut self.asc)
            .into_iter()
            .map(|(ep, msg)| {
                assert_eq!(ep, e.ep);
                msg
            })
            .collect();
        while let Some(msg) = queue.pop_front() {
            match msg >> 48 {
                INIT_ACK => {}
                GETBUF => {
                    let size = ((msg >> 16) & 0xffff) << 6;
                    assert_eq!(size, BUFFER_SIZE);
                    assert_eq!(msg & 0xffff, BUFFER_TAG);
                    send(&mut self.asc, e.ep, (GETBUF_ACK << 48) | e.buffer);
                }
                kind @ (INIT_TX | INIT_RX) => {
                    let base = ((msg >> 32) & 0xffff) << 6;
                    let size = ((msg >> 16) & 0xffff) << 6;
                    assert_eq!(msg & 0xffff, BUFFER_TAG);
                    assert!(base + size <= BUFFER_SIZE);
                    let header = e.buffer + base;
                    let bufsz = rd32(&self.memory, header);
                    assert_eq!(
                        u64::from(bufsz) + self.layout.header(),
                        size,
                        "afk_init_rxtx"
                    );
                    let ring = Ring {
                        header,
                        bufsz,
                        layout: self.layout,
                    };
                    if kind == INIT_TX {
                        e.tx = ring;
                    } else {
                        e.rx = ring;
                    }
                    if e.tx.bufsz != 0 && e.rx.bufsz != 0 {
                        send(&mut self.asc, e.ep, START << 48);
                    }
                }
                START_ACK => e.started = true,
                SHUTDOWN_ACK => e.started = false,
                RECV => {
                    while let Some(epic) = self.recv(e) {
                        assert_eq!(epic.kind, TYPE_NOTIFY, "{epic:?}");
                        assert_eq!(epic.category, CAT_REPORT);
                        if epic.subtype == SUBTYPE_TEARDOWN {
                            // `afk_recv_handle_teardown`: the service of
                            // the channel goes (card Z27).
                            let before = e.services.len();
                            e.services.retain(|(channel, ..)| *channel != epic.channel);
                            assert_eq!(e.services.len() + 1, before, "a teardown of a service");
                            continue;
                        }
                        assert_eq!(epic.subtype, SUBTYPE_ANNOUNCE);
                        self.init_service(e, epic.channel, &epic.payload);
                    }
                }
                other => panic!("an unknown AFK message type {other:#x}"),
            }
            queue.extend(poll(&mut self.asc).into_iter().map(|(_, msg)| msg));
        }
    }

    /// `afk_recv_handle_init` with `parse_epic_service_init`.
    fn init_service(&self, e: &mut Endpoint, channel: u32, payload: &[u8]) {
        assert!(payload.len() >= 32);
        let name = String::from_utf8(
            payload[..32]
                .iter()
                .copied()
                .take_while(|b| *b != 0)
                .collect(),
        )
        .unwrap();
        let props = &payload[32..];
        let (mut epic_name, mut unit) = (None, None);
        if props.len() > 36 {
            let fields = parse_flat_dict(props);
            epic_name = fields
                .iter()
                .find(|(k, _)| k == "EPICName")
                .map(|(_, v)| v.clone().unwrap_left());
            unit = fields
                .iter()
                .find(|(k, _)| k == "EPICUnit")
                .map(|(_, v)| v.clone().unwrap_right());
            assert!(fields.iter().any(|(k, _)| k == "EPICProviderClass"));
        }
        e.services.push((channel, name, epic_name, unit));
    }

    /// `afk_recv`: the next entry of the DCP's ring, or `None`.
    fn recv(&mut self, e: &Endpoint) -> Option<Epic> {
        let ring = e.rx;
        let mut rptr = rd32(&self.memory, ring.header + ring.layout.rptr());
        let wptr = rd32(&self.memory, ring.header + ring.layout.wptr());
        if rptr == wptr {
            return None;
        }
        let mut qe = rd(&self.memory, ring.data() + u64::from(rptr), 16);
        assert_eq!(u32_at(&qe, 0), QE_MAGIC);
        if rptr + 16 + u32_at(&qe, 4) > ring.bufsz {
            rptr = 0;
            qe = rd(&self.memory, ring.data(), 16);
            assert_eq!(u32_at(&qe, 0), QE_MAGIC, "the second entry of a wrap");
        }
        let size = u32_at(&qe, 4);
        assert!(rptr + 16 + size <= ring.bufsz);
        let data = rd(
            &self.memory,
            ring.data() + u64::from(rptr) + 16,
            size as usize,
        );
        let mut next = ring.layout.align(rptr + 16 + size);
        if next == ring.bufsz {
            next = 0;
        }
        wr(
            &self.memory,
            ring.header + ring.layout.rptr(),
            &next.to_le_bytes(),
        );
        assert_eq!(data[0], 2, "the EPIC header's version");
        assert_eq!(
            u32_at(&data, 16) as usize,
            size as usize - 40,
            "the sub header's length"
        );
        Some(Epic {
            channel: u32_at(&qe, 8),
            kind: u32_at(&qe, 12),
            category: data[16 + 5],
            subtype: u16_at(&data, 16 + 6),
            tag: u16_at(&data, 16 + 16),
            payload: data[40..].to_vec(),
        })
    }

    /// `afk_send_epic`: an entry into the AP's ring, then `SEND`.
    #[allow(clippy::too_many_arguments)]
    fn send_epic(
        &mut self,
        e: &mut Endpoint,
        channel: u32,
        tag: u16,
        kind: u32,
        category: u8,
        subtype: u16,
        payload: &[u8],
    ) {
        let ring = e.tx;
        let rptr = rd32(&self.memory, ring.header + ring.layout.rptr());
        let mut wptr = rd32(&self.memory, ring.header + ring.layout.wptr());
        let epic = 40 + payload.len() as u32;
        let total = 16 + epic;
        let mut qe = Vec::new();
        for word in [QE_MAGIC, epic, channel, kind] {
            qe.extend_from_slice(&word.to_le_bytes());
        }
        let at;
        if wptr < rptr {
            assert!(wptr + total <= rptr, "no room");
            at = wptr;
            wptr += 16;
        } else if wptr + total > ring.bufsz {
            assert!(16 <= rptr && 16 + epic <= rptr, "no room at the start");
            wr(&self.memory, ring.data() + u64::from(wptr), &qe);
            at = 0;
            wptr = 16;
        } else {
            at = wptr;
            wptr += 16;
        }
        wr(&self.memory, ring.data() + u64::from(at), &qe);
        let mut body = vec![0u8; 40];
        body[0] = 2;
        body[1..3].copy_from_slice(&e.seq.to_le_bytes());
        e.seq = e.seq.wrapping_add(1);
        body[16..20].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        body[20] = 4;
        body[21] = category;
        body[22..24].copy_from_slice(&subtype.to_le_bytes());
        body[32..34].copy_from_slice(&tag.to_le_bytes());
        body.extend_from_slice(payload);
        wr(&self.memory, ring.data() + u64::from(wptr), &body);
        wptr = ring.layout.align(wptr + body.len() as u32);
        if wptr == ring.bufsz {
            wptr = 0;
        }
        wr(
            &self.memory,
            ring.header + ring.layout.wptr(),
            &wptr.to_le_bytes(),
        );
        send(&mut self.asc, e.ep, (SEND << 48) | u64::from(wptr));
    }

    /// `afk_send_command`: the command with its two buffers, and the reply
    /// it waits for: the return code.
    fn command(&mut self, e: &mut Endpoint, subtype: u16, tx: &[u8], rxlen: u32) -> u32 {
        self.command_reply(e, subtype, tx, rxlen).0
    }

    /// `afk_send_command` and the reply's return code and `rxlen`.
    fn command_reply(
        &mut self,
        e: &mut Endpoint,
        subtype: u16,
        tx: &[u8],
        rxlen: u32,
    ) -> (u32, u32) {
        wr(&self.memory, TXBUF, tx);
        wr(&self.memory, RXBUF, &vec![0; rxlen as usize]);
        // `struct epic_cmd`, packed: 30 bytes.
        let mut cmd = vec![0u8; 30];
        cmd[4..12].copy_from_slice(&RXBUF.to_le_bytes());
        cmd[12..20].copy_from_slice(&TXBUF.to_le_bytes());
        cmd[20..24].copy_from_slice(&rxlen.to_le_bytes());
        cmd[24..28].copy_from_slice(&(tx.len() as u32).to_le_bytes());
        let idx = 0u16;
        let tag = (u16::from(e.cmd_tag) << 8) | idx;
        e.cmd_tag = e.cmd_tag.wrapping_add(1);
        let channel = e.services[0].0;
        self.send_epic(e, channel, tag, TYPE_COMMAND, CAT_COMMAND, subtype, &cmd);
        let got = poll(&mut self.asc);
        assert_eq!(got.len(), 1, "one RECV: {got:x?}");
        assert_eq!(got[0].1 >> 48, RECV);
        let reply = self.recv(e).expect("the reply");
        assert!(self.recv(e).is_none());
        assert_eq!(reply.kind, TYPE_REPLY);
        assert_eq!(reply.category, CAT_REPLY);
        assert_eq!(reply.tag, tag, "the reply carries the command's tag");
        assert_eq!(reply.channel, channel);
        assert!(reply.payload.len() >= COMMAND);
        (u32_at(&reply.payload, 0), u32_at(&reply.payload, 20))
    }

    /// `dcp_ib_cmd` of m1n1: the request with its header in the transmit
    /// buffer, a receive buffer of `RXBUF_LEN`, and `afk_epic_command`,
    /// which copies as much of the receive buffer as the reply says. The
    /// return code, and the answer after its header.
    fn iboot(&mut self, e: &mut Endpoint, op: u32, input: &[u8]) -> (u32, Vec<u8>) {
        let mut tx = op.to_le_bytes().to_vec();
        tx.extend_from_slice(&((16 + input.len()) as u32).to_le_bytes());
        tx.extend_from_slice(&[0; 8]);
        tx.extend_from_slice(input);
        let (retcode, rxlen) = self.command_reply(e, SUBTYPE_STD_SERVICE, &tx, 0x4000);
        if retcode != 0 {
            return (retcode, Vec::new());
        }
        assert!(rxlen <= 0x4000, "m1n1 asserts the reply fits");
        let rx = rd(&self.memory, RXBUF, rxlen as usize);
        assert_eq!(u32_at(&rx, 0), op, "the answer names the operation");
        assert_eq!(u32_at(&rx, 4), rxlen, "and its length");
        (retcode, rx[8..].to_vec())
    }

    /// `dcpavserv_copy_edid` through `afk_service_call`: the EDID, or the
    /// error the driver logs.
    fn copy_edid(&mut self, e: &mut Endpoint) -> Result<Vec<u8>, &'static str> {
        let data_len = 48u64;
        // `bfr_len`: the larger of the request with its pad and the reply,
        // as the driver sizes it (its reply size counts a pointer's 8).
        let bfr_len = (data_len + EDID_BUF_SIZE).max(8 + EDID_BUF_SIZE) as usize + 64;
        let mut bfr = vec![0u8; bfr_len];
        bfr[2..4].copy_from_slice(&COPY_EDID.0.to_le_bytes());
        bfr[4..8].copy_from_slice(&COPY_EDID.1.to_le_bytes());
        bfr[8..12].copy_from_slice(&((data_len + EDID_BUF_SIZE) as u32).to_le_bytes());
        bfr[12..16].copy_from_slice(&SERVICE_CALL_MAGIC.to_le_bytes());
        bfr[64..72].copy_from_slice(&EDID_BUF_SIZE.to_le_bytes());
        let retcode = self.command(e, SUBTYPE_STD_SERVICE, &bfr, bfr_len as u32);
        if retcode != 0 {
            return Err("retcode");
        }
        let out = rd(&self.memory, RXBUF, bfr_len);
        if u32_at(&out, 12) != SERVICE_CALL_MAGIC
            || u16_at(&out, 2) != COPY_EDID.0
            || u32_at(&out, 4) != COPY_EDID.1
        {
            return Err("the call header");
        }
        let retlen = (u32_at(&out, 8) as usize).min(8 + EDID_BUF_SIZE as usize);
        let resp = &out[64..64 + retlen];
        if u64_at(resp, 0) != EDID_BUF_SIZE {
            return Err("max_size");
        }
        let used = u64_at(resp, 32) as usize;
        if used < 8 + 128 {
            return Err("used_size");
        }
        let blocks = usize::from(resp[48 + 8 + 0x7e]);
        if (1 + blocks) * 128 != used - 8 {
            return Err("the block count");
        }
        Ok(resp[48 + 8..48 + used].to_vec())
    }
}

/// The values of a flat dictionary of the `0xd3` format: strings left,
/// integers right.
fn parse_flat_dict(bytes: &[u8]) -> Vec<(String, Either)> {
    assert_eq!(u32_at(bytes, 0), dict::HEADER);
    let mut at = 4;
    let tag = |at: &mut usize| {
        *at = at.div_ceil(4) * 4;
        let word = u32_at(bytes, *at);
        *at += 4;
        ((word >> 24) & 0x1f, (word & 0xff_ffff) as usize)
    };
    let (kind, pairs) = tag(&mut at);
    assert_eq!(kind, dict::TYPE_DICTIONARY);
    let mut out = Vec::new();
    for _ in 0..pairs {
        let (kind, len) = tag(&mut at);
        assert_eq!(kind, dict::TYPE_STRING);
        let key = String::from_utf8(bytes[at..at + len].to_vec()).unwrap();
        at += len;
        let (kind, len) = tag(&mut at);
        let value = match kind {
            dict::TYPE_STRING => {
                Either::Left(String::from_utf8(bytes[at..at + len].to_vec()).unwrap())
            }
            dict::TYPE_INT64 => Either::Right(u64_at(bytes, at) as i64),
            other => panic!("type {other}"),
        };
        at += if kind == dict::TYPE_INT64 { 8 } else { len };
        out.push((key, value));
    }
    out
}

#[derive(Clone, Debug)]
enum Either {
    Left(String),
    Right(i64),
}

impl Either {
    fn unwrap_left(self) -> String {
        match self {
            Either::Left(s) => s,
            Either::Right(_) => panic!("an integer"),
        }
    }

    fn unwrap_right(self) -> i64 {
        match self {
            Either::Right(v) => v,
            Either::Left(_) => panic!("a string"),
        }
    }
}

#[test]
fn linux_starts_both_endpoints_and_copies_the_edid_of_ours() {
    let mut ap = Ap::new();
    // `dcp_start`: the system endpoint, then the DP-AV service.
    let system = ap.start(SYSTEM_ENDPOINT);
    assert_eq!(
        system.services,
        vec![(CHANNEL, SYSTEM_NAME.to_owned(), None, None)]
    );
    let mut dpav = ap.start(DPAV_ENDPOINT);
    // `dcpavserv_init`: matched by its `EPICName` at unit 0.
    assert_eq!(dpav.services.len(), 1);
    assert_eq!(dpav.services[0].2.as_deref(), Some(DPAV_NAME));
    assert_eq!(dpav.services[0].3, Some(0));
    assert!(ap.asc.afk(Service::System).unwrap().started());
    assert!(ap.asc.afk(Service::DpAv).unwrap().started());
    // `dcp_get_modes`.
    let edid = ap.copy_edid(&mut dpav).unwrap();
    assert_eq!(edid, edid::edid());
    // A second probe asks again and gets the same.
    assert_eq!(ap.copy_edid(&mut dpav).unwrap(), edid);
}

#[test]
fn the_edid_agrees_with_the_mode_list() {
    let e = edid::edid();
    assert_eq!(e.len(), edid::BLOCK);
    assert_eq!(&e[..8], &[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
    assert_eq!(
        e.iter().fold(0u8, |s, b| s.wrapping_add(*b)),
        0,
        "the checksum"
    );
    assert_eq!((e[18], e[19]), (1, 4));
    assert_eq!(
        (i64::from(e[21]), i64::from(e[22])),
        crate::apple::iomfb::IMAGE_SIZE_CM
    );
    assert_eq!(e[126], 0, "no extension");
    // The detailed timings, decoded as a reader of EDID does.
    let mut timings = Vec::new();
    let mut name = None;
    for d in e[54..126].chunks(18) {
        let clock = u16::from_le_bytes([d[0], d[1]]);
        if clock == 0 {
            if d[3] == 0xfc {
                let text: Vec<u8> = d[5..].iter().copied().take_while(|b| *b != 0x0a).collect();
                name = Some(String::from_utf8(text).unwrap());
            }
            continue;
        }
        let hi = |b: u8, shift: u8| u32::from((b >> shift) & 0xf) << 8;
        let h_active = u32::from(d[2]) | hi(d[4], 4);
        let h_blank = u32::from(d[3]) | hi(d[4], 0);
        let v_active = u32::from(d[5]) | hi(d[7], 4);
        let v_blank = u32::from(d[6]) | hi(d[7], 0);
        let h_fp = u32::from(d[8]) | (u32::from(d[11] >> 6) << 8);
        let h_sync = u32::from(d[9]) | (u32::from((d[11] >> 4) & 3) << 8);
        let v_fp = u32::from(d[10] >> 4) | (u32::from((d[11] >> 2) & 3) << 4);
        let v_sync = u32::from(d[10] & 0xf) | (u32::from(d[11] & 3) << 4);
        let size_mm = (
            u32::from(d[12]) | hi(d[14], 4),
            u32::from(d[13]) | hi(d[14], 0),
        );
        assert_eq!(size_mm, (530, 300));
        assert_eq!(d[17] & 0x18, 0x18, "digital separate sync");
        timings.push((
            clock,
            h_active,
            h_fp,
            h_sync,
            h_active + h_blank,
            v_active,
            v_fp,
            v_sync,
            v_active + v_blank,
        ));
    }
    assert_eq!(name.as_deref(), Some(edid::MONITOR_NAME));
    assert_eq!(
        timings.len(),
        MODES.len(),
        "one detailed timing for each mode"
    );
    let preferred = MODES.iter().find(|m| m.preferred).unwrap();
    assert_eq!(
        timings[0].1, preferred.horizontal.active,
        "the preferred mode first"
    );
    assert_eq!(timings[0].5, preferred.vertical.active);
    for mode in &MODES {
        let h = mode.horizontal;
        let v = mode.vertical;
        let clock = ((u64::from(h.total) * u64::from(v.total) * u64::from(mode.refresh) + 5_000)
            / 10_000) as u16;
        assert!(
            timings.contains(&(
                clock,
                h.active,
                h.front_porch,
                h.sync_width,
                h.total,
                v.active,
                v.front_porch,
                v.sync_width,
                v.total
            )),
            "the mode {}x{} is in the EDID: {timings:?}",
            h.active,
            v.active
        );
    }
    assert_eq!(
        timings.iter().map(|t| t.0).collect::<Vec<_>>(),
        [6500, 7425, 14850]
    );
    // Established 1024x768 at 60 Hz, and the standard 16:9 timings.
    assert_eq!(e[36] & 0x08, 0x08);
    assert_eq!(&e[38..42], &[0x81, 0xc0, 0xd1, 0xc0]);
    assert!(e[42..54].iter().all(|b| *b == 1));
}

/// Stop G161 (card #2973): the UUID of the display is the EDID's bytes 8
/// to 23 with the serial number as zeros, in the groups of a UUID.
#[test]
fn the_uuid_of_the_display_is_the_start_of_its_edid() {
    assert_eq!(edid::uuid(), "59AC2800-0000-0000-0024-0104A2351E78");
    let edid = edid::edid();
    assert_ne!(edid[12..16], [0; 4], "the serial number that it leaves out");
}

#[test]
fn both_rings_wrap_and_every_command_is_answered() {
    rings_wrap(Ap::new());
}

/// Card #3258, G1459: under the monitors the rings have the layout of 128
/// bytes a step, whose numbers are those of the ring in m1n1's
/// `fw/afk/rbep.py` for a ring of its size, and they wrap as the others.
#[test]
fn both_rings_wrap_in_the_layout_of_a_kernel_under_the_monitors() {
    let layout = RingLayout::LINES;
    assert_eq!(
        (layout.rptr(), layout.wptr(), layout.header(), layout.data()),
        (0x80, 0x100, 0x180, 0x3e80)
    );
    rings_wrap(Ap::under_monitors());
}

fn rings_wrap(mut ap: Ap) {
    let mut system = ap.start(SYSTEM_ENDPOINT);
    // Each command and each reply takes two blocks: three hundred of them
    // go round each ring more than once, through the second queue entry at
    // the end.
    let property = [0u8; 40];
    for _ in 0..300 {
        assert_eq!(
            ap.command(&mut system, 0x43, &property, property.len() as u32),
            0
        );
    }
    let mut dpav = ap.start(DPAV_ENDPOINT);
    for _ in 0..200 {
        assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
    }
}

#[test]
fn a_call_the_service_does_not_serve_is_refused_and_the_ring_goes_on() {
    let mut ap = Ap::new();
    let mut dpav = ap.start(DPAV_ENDPOINT);
    // Another group and command.
    let mut call = vec![0u8; 64 + 48];
    call[2..4].copy_from_slice(&2u16.to_le_bytes());
    call[8..12].copy_from_slice(&48u32.to_le_bytes());
    call[12..16].copy_from_slice(&SERVICE_CALL_MAGIC.to_le_bytes());
    assert_eq!(
        ap.command(&mut dpav, SUBTYPE_STD_SERVICE, &call, 112),
        UNSUPPORTED
    );
    // No magic.
    let mut call = vec![0u8; 64 + 48];
    call[2..4].copy_from_slice(&1u16.to_le_bytes());
    call[4..8].copy_from_slice(&7u32.to_le_bytes());
    assert_eq!(
        ap.command(&mut dpav, SUBTYPE_STD_SERVICE, &call, 112),
        UNSUPPORTED
    );
    // An EDID that does not fit the AP's buffer.
    let mut call = vec![0u8; 64 + 48];
    call[2..4].copy_from_slice(&1u16.to_le_bytes());
    call[4..8].copy_from_slice(&7u32.to_le_bytes());
    call[8..12].copy_from_slice(&48u32.to_le_bytes());
    call[12..16].copy_from_slice(&SERVICE_CALL_MAGIC.to_le_bytes());
    call[64..72].copy_from_slice(&EDID_BUF_SIZE.to_le_bytes());
    assert_eq!(
        ap.command(&mut dpav, SUBTYPE_STD_SERVICE, &call, 112),
        UNSUPPORTED
    );
    // A buffer larger than the DCP reads.
    let huge = vec![0u8; MAX_TRANSFER as usize + 1];
    assert_eq!(
        ap.command(&mut dpav, SUBTYPE_STD_SERVICE, &huge, 64),
        UNSUPPORTED
    );
    // Another sub type.
    assert_eq!(ap.command(&mut dpav, 0x43, &[0; 64], 64), UNSUPPORTED);
    // The service still answers.
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
}

#[test]
fn an_entry_without_its_magic_is_skipped() {
    let mut ap = Ap::new();
    let mut dpav = ap.start(DPAV_ENDPOINT);
    // Garbage at the AP's write pointer, and SEND.
    let ring = dpav.tx;
    wr(&ap.memory, ring.data(), &[0xaa; 64]);
    wr(
        &ap.memory,
        ring.header + ring.layout.wptr(),
        &64u32.to_le_bytes(),
    );
    send(&mut ap.asc, DPAV_ENDPOINT, (SEND << 48) | 64);
    assert_eq!(poll(&mut ap.asc), vec![]);
    assert_eq!(
        rd32(&ap.memory, ring.header + ring.layout.rptr()),
        64,
        "the DCP skips to the write pointer"
    );
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
}

#[test]
fn a_shutdown_forgets_the_buffer_and_init_starts_again() {
    let mut ap = Ap::new();
    let mut dpav = ap.start(DPAV_ENDPOINT);
    send(&mut ap.asc, DPAV_ENDPOINT, SHUTDOWN << 48);
    ap.work(&mut dpav);
    assert!(!dpav.started, "SHUTDOWN_ACK");
    assert!(
        dpav.services.is_empty(),
        "the teardown report before SHUTDOWN_ACK (card Z27)"
    );
    assert!(!ap.asc.afk(Service::DpAv).unwrap().started());
    // `afk_init` and `afk_start` of a bind again: a fresh endpoint.
    wr(&ap.memory, BUFFERS[1], &[0; BUFFER_SIZE as usize]);
    let mut dpav = ap.start(DPAV_ENDPOINT);
    assert_eq!(dpav.services.len(), 1);
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
}

#[test]
fn a_snapshot_keeps_the_rings_and_a_section_without_afk_restores() {
    let mut ap = Ap::new();
    let mut dpav = ap.start(DPAV_ENDPOINT);
    for _ in 0..150 {
        assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
    }
    let section = ap.asc.save_state().unwrap();
    // A new DCP restores the section and answers on the same rings.
    let mut asc = dcp(&ap.memory);
    asc.restore_state(&section).unwrap();
    ap.asc = asc;
    for _ in 0..150 {
        assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
    }
    // A section from before card Z28 has no AFK: it restores with the
    // endpoints at their reset state.
    let mut old: serde_json::Value = serde_json::from_slice(&section).unwrap();
    old.as_object_mut().unwrap().remove("afk");
    old.as_object_mut().unwrap().remove("afk_endpoints");
    let mut asc = dcp(&ap.memory);
    asc.restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(!asc.afk(Service::DpAv).unwrap().started());
    // A reset forgets the rings.
    ap.asc.reset().unwrap();
    assert!(!ap.asc.afk(Service::DpAv).unwrap().started());
}

/// A `dcp_layer_t` of m1n1's `display_swap`: one plane at `iova`.
fn iboot_layer(iova: u64, stride: u32, width: u32, height: u32, fmt: u32) -> Vec<u8> {
    let mut layer = vec![0u8; disp0::LAYER_SIZE];
    layer[4..12].copy_from_slice(&iova.to_le_bytes());
    layer[16..20].copy_from_slice(&stride.to_le_bytes());
    // `addr_format`: planar.
    layer[36..40].copy_from_slice(&1u32.to_le_bytes());
    for (at, value) in [
        (136, 1),
        (140, width),
        (144, height),
        (148, fmt),
        (152, 2),
        (156, 1),
    ] {
        layer[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    layer
}

/// m1n1's pixel of 30 bits (`fb.c`), from 8 bits of each colour.
fn w30r(r: u8, g: u8, b: u8) -> [u8; 4] {
    ((u32::from(b) << 2) | (u32::from(g) << 12) | (u32::from(r) << 22)).to_le_bytes()
}

fn composed(ap: &Ap) -> (u32, u32, Vec<u8>) {
    let scene = ap.asc.scanout().unwrap().lock().clone().expect("a scene");
    let memory = ap.memory.clone();
    let read: crate::apple::iomfb::DmaRead = Arc::new(move |iova: u64, bytes: &mut [u8]| {
        let memory = memory.lock().unwrap();
        let Some(slot) = memory.get(iova as usize..iova as usize + bytes.len()) else {
            return false;
        };
        bytes.copy_from_slice(slot);
        true
    });
    let mut warnings = Vec::new();
    let pixels = crate::apple::iomfb::scanout::compose(&scene, &read, &mut |w| warnings.push(w));
    assert!(warnings.is_empty(), "{warnings:?}");
    (scene.width, scene.height, pixels)
}

/// Card Z29 (I12): `display_configure` of m1n1 v1.9.9 for an external
/// display. It starts endpoint `0x23` and matches `disp0-service` by its
/// name, finds the display connected with IOMFB's modes and one colour
/// mode, picks a mode as m1n1 does for the boot stage's framebuffer of 3
/// MiB, sets it, and puts its framebuffer on the display in the 30-bit
/// format, which the composed frame shows. A swap of the interface sets a
/// second layer with its rectangles, and the shutdown of the endpoint
/// keeps the picture.
#[test]
fn m1n1_finds_the_display_sets_its_mode_and_puts_its_framebuffer_on_it() {
    let mut ap = Ap::new();
    let mut iboot = ap.start(disp0::ENDPOINT);
    assert_eq!(
        iboot.services,
        vec![(CHANNEL, disp0::NAME.to_owned(), None, None)],
        "m1n1 matches the service by its announced name"
    );
    assert!(ap.asc.scanout().unwrap().lock().is_none());

    // Power on, and the display's status.
    assert_eq!(ap.iboot(&mut iboot, disp0::SET_POWER, &[1]), (0, vec![]));
    let (code, hpd) = ap.iboot(&mut iboot, disp0::GET_HPD, &[]);
    assert_eq!(code, 0);
    assert_eq!(hpd[0], 1, "connected");
    assert_eq!(u32_at(&hpd, 4) as usize, MODES.len(), "timing_cnt");
    assert_eq!(u32_at(&hpd, 8), 1, "color_cnt");

    // The timing modes: IOMFB's, valid, at 60 Hz in 16.16.
    let (code, timings) = ap.iboot(&mut iboot, disp0::GET_TIMING_MODES, &[]);
    assert_eq!(code, 0);
    assert_eq!(u32_at(&timings, 0) as usize, MODES.len());
    let modes: Vec<[u32; 4]> = timings[4..]
        .chunks(disp0::MODE_SIZE)
        .map(|m| std::array::from_fn(|n| u32_at(m, n * 4)))
        .collect();
    assert_eq!(
        modes,
        MODES
            .iter()
            .map(|m| [1, m.horizontal.active, m.vertical.active, 60 << 16])
            .collect::<Vec<_>>()
    );
    let (code, colors) = ap.iboot(&mut iboot, disp0::GET_COLOR_MODES, &[]);
    assert_eq!(code, 0);
    assert_eq!(u32_at(&colors, 0), 1);
    let color: [u32; 5] = std::array::from_fn(|n| u32_at(&colors, 4 + n * 4));
    assert_eq!(color, disp0::COLOR_MODE);

    // m1n1's choice without a wanted mode: the largest whose 4 bytes a
    // pixel fit the framebuffer, which is the preferred 1024x768 for the
    // boot stage's 3 MiB; its size with the colour mode's bytes a pixel
    // and 24 pages fits too, so m1n1 swaps in place.
    let fb_size = 1024 * 768 * 4;
    let best = modes
        .iter()
        .filter(|m| m[1] * m[2] * 4 <= fb_size)
        .max_by_key(|m| m[1])
        .unwrap();
    assert_eq!(best[1..3], [1024, 768]);
    let size = (best[1] * best[2] * color[4].div_ceil(8) + 24 * 0x4000).div_ceil(0x4000) * 0x4000;
    assert!(size <= fb_size, "{size:#x}");

    // A mode that is not ours is refused and keeps the mode.
    let mut unknown = vec![0u8; 2 * disp0::MODE_SIZE];
    for (n, value) in [1u32, 800, 600, 60 << 16].into_iter().enumerate() {
        unknown[n * 4..n * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    assert_eq!(
        ap.iboot(&mut iboot, disp0::SET_MODE, &unknown).0,
        disp0::UNSUPPORTED
    );
    assert_eq!(ap.asc.iomfb().unwrap().mode().horizontal.active, 1024);
    // `dcp_ib_set_mode` with the timing mode and the colour mode as m1n1
    // read them: 1280x720 first, then 1024x768.
    for want in [&modes[1], best] {
        let mut set = timings
            [4 + disp0::MODE_SIZE * modes.iter().position(|m| m == want).unwrap()..]
            [..disp0::MODE_SIZE]
            .to_vec();
        set.extend_from_slice(&colors[4..4 + disp0::MODE_SIZE]);
        assert_eq!(ap.iboot(&mut iboot, disp0::SET_MODE, &set), (0, vec![]));
        let mode = ap.asc.iomfb().unwrap().mode();
        assert_eq!(
            [mode.horizontal.active, mode.vertical.active],
            [want[1], want[2]]
        );
    }

    // `display_swap`: the framebuffer in `w30r`. A surface of 16 by 8
    // stands for it, red above green.
    let fb = 0x2c_0000u64;
    for y in 0..8u64 {
        let pixel = if y < 4 {
            w30r(0xff, 0, 0)
        } else {
            w30r(0, 0xff, 0)
        };
        wr(&ap.memory, fb + y * 64, &pixel.repeat(16));
    }
    let layer = iboot_layer(fb, 64, 16, 8, disp0::FMT_W30R);
    assert_eq!(
        ap.iboot(&mut iboot, disp0::SET_SURFACE, &layer),
        (0, vec![])
    );
    let (width, height, pixels) = composed(&ap);
    assert_eq!((width, height), (1024, 768));
    let at = |x: usize, y: usize| &pixels[(y * 1024 + x) * 4..(y * 1024 + x) * 4 + 3];
    assert_eq!(at(0, 0), [0, 0, 0xff], "red, as XRGB8888 bytes");
    assert_eq!(at(15, 7), [0, 0xff, 0], "green");
    assert_eq!(at(16, 0), [0, 0, 0], "black around it");

    // A swap of the interface: a second layer of `BGRA` with its
    // rectangles, in the layout of 13.3 and later.
    let (code, begun) = ap.iboot(&mut iboot, disp0::SWAP_BEGIN, &[]);
    assert_eq!(code, 0);
    let id = u32_at(&begun, 12);
    assert!(id >= 1, "a swap ID");
    let blue = 0x2d_0000u64;
    wr(&ap.memory, blue, &[0xff, 0, 0, 0xff].repeat(8 * 4));
    let mut cmd = vec![0u8; disp0::SET_LAYER_V13_3];
    cmd[4..8].copy_from_slice(&1u32.to_le_bytes());
    cmd[8..8 + disp0::LAYER_SIZE].copy_from_slice(&iboot_layer(blue, 32, 8, 4, disp0::FMT_BGRA));
    let rects = 8 + disp0::LAYER_SIZE + 8;
    for (n, value) in [8u32, 4, 0, 0, 8, 4, 100, 50].into_iter().enumerate() {
        cmd[rects + n * 4..rects + n * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    assert_eq!(ap.iboot(&mut iboot, disp0::SWAP_SET_LAYER, &cmd).0, 0);
    assert_eq!(composed(&ap).2, pixels, "nothing shows before SWAP_END");
    assert_eq!(ap.iboot(&mut iboot, disp0::SWAP_END, &[0; 12]).0, 0);
    let (_, _, swapped) = composed(&ap);
    let at = |x: usize, y: usize| &swapped[(y * 1024 + x) * 4..(y * 1024 + x) * 4 + 3];
    assert_eq!(at(100, 50), [0xff, 0, 0], "blue at its destination");
    assert_eq!(at(107, 53), [0xff, 0, 0]);
    assert_eq!(at(108, 53), [0, 0, 0]);
    assert_eq!(at(0, 0), [0, 0, 0xff], "the framebuffer stays");
    let (code, again) = ap.iboot(&mut iboot, disp0::SWAP_BEGIN, &[]);
    assert_eq!((code, u32_at(&again, 12)), (0, id + 1));
    assert_eq!(ap.iboot(&mut iboot, disp0::SWAP_END, &[0; 12]).0, 0);

    // An operation the service does not serve.
    assert_eq!(ap.iboot(&mut iboot, 7, &[]).0, disp0::UNSUPPORTED);

    // `dcp_ib_shutdown`: the endpoint stops, and the picture stays until
    // Linux's first swap (I13).
    send(&mut ap.asc, disp0::ENDPOINT, SHUTDOWN << 48);
    ap.work(&mut iboot);
    assert!(!iboot.started);
    assert!(!ap.asc.afk(Service::Disp0).unwrap().started());
    assert_eq!(composed(&ap).2, swapped);
}

/// Card Z29: a section of the DCP from card Z28, with two AFK endpoints,
/// restores with `disp0-service` at its reset state, and a section with
/// m1n1's swap in progress keeps it.
#[test]
fn a_section_of_two_afk_endpoints_restores_and_a_swap_in_progress_is_kept() {
    let mut ap = Ap::new();
    let mut iboot = ap.start(disp0::ENDPOINT);
    let mut dpav = ap.start(DPAV_ENDPOINT);
    assert_eq!(ap.iboot(&mut iboot, disp0::SWAP_BEGIN, &[]).0, 0);
    let section = ap.asc.save_state().unwrap();
    let mut asc = dcp(&ap.memory);
    asc.restore_state(&section).unwrap();
    ap.asc = asc;
    assert_eq!(ap.iboot(&mut iboot, disp0::SWAP_END, &[0; 12]).0, 0);
    assert!(ap.asc.scanout().unwrap().lock().is_some());

    let mut old: serde_json::Value = serde_json::from_slice(&section).unwrap();
    old["afk"].as_array_mut().unwrap().truncate(2);
    old.as_object_mut().unwrap().remove("afk_endpoints");
    let mut asc = dcp(&ap.memory);
    asc.restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(!asc.afk(Service::Disp0).unwrap().started());
    ap.asc = asc;
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
}

// P3 of card YC4 of phase macos-m1: the endpoints that the model has no
// service for, each held as the AP of card Z28 holds an endpoint.

/// The service that the AP finds on an endpoint of card YC4: its channel,
/// the name of its announce, its `EPICName` and its unit.
fn unserved_announce(endpoint: AppleDcpEndpoint) -> (u32, String, Option<String>, Option<i64>) {
    match unserved_service(endpoint) {
        Some(name) => (CHANNEL, name.to_owned(), Some(name.to_owned()), Some(0)),
        None => (CHANNEL, endpoint.name().to_owned(), None, None),
    }
}

/// A service call as `afk_service_call` sends one: group, command, the
/// length of its data and the magic.
fn service_call(group: u16, command: u32, data: usize) -> Vec<u8> {
    let mut call = vec![0u8; SERVICE_CALL + data];
    call[2..4].copy_from_slice(&group.to_le_bytes());
    call[4..8].copy_from_slice(&command.to_le_bytes());
    call[8..12].copy_from_slice(&(data as u32).to_le_bytes());
    call[12..16].copy_from_slice(&SERVICE_CALL_MAGIC.to_le_bytes());
    call
}

#[test]
fn the_map_holds_the_four_endpoints_unless_the_description_lists_more() {
    // The default: the map of card Z24, and an endpoint outside it takes
    // no start and answers nothing.
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x30_0000]));
    let mut asc = dcp(&memory);
    assert_eq!(boot_rtkit_with(&mut asc, &DCP_ENDPOINTS), DCP_ENDPOINTS);
    for endpoint in AppleDcpEndpoint::ALL {
        assert!(asc.afk(Service::Unserved(endpoint)).is_none());
        send(
            &mut asc,
            EP_MGMT,
            with_kind(
                MGMT_STARTEP,
                (u64::from(endpoint.number()) << 32) | STARTEP_FLAG,
            ),
        );
        send(&mut asc, endpoint.number(), INIT << 48);
        assert_eq!(poll(&mut asc), vec![], "{endpoint:?}");
    }

    // A list: those endpoints and no other, in any order, one named twice.
    let listed = [
        AppleDcpEndpoint::Hdcp,
        AppleDcpEndpoint::Test,
        AppleDcpEndpoint::Hdcp,
    ];
    let mut asc = dcp_listed(&memory, &listed);
    assert_eq!(
        boot_rtkit_with(&mut asc, &DCP_ENDPOINTS),
        [0x20, 0x21, 0x23, 0x28, 0x2b, 0x37]
    );
    assert!(asc.afk(Service::Unserved(AppleDcpEndpoint::Test)).is_some());
    assert!(asc.afk(Service::Unserved(AppleDcpEndpoint::Hdcp)).is_some());
    assert!(asc.afk(Service::Unserved(AppleDcpEndpoint::Av)).is_none());

    // All of them: the 15 endpoints that m1n1's tracer names for a DCP.
    let mut asc = dcp_listed(&memory, &AppleDcpEndpoint::ALL);
    let mapped = boot_rtkit_with(&mut asc, &DCP_ENDPOINTS);
    assert_eq!(mapped.len(), 15);
    assert_eq!(
        mapped,
        (0x20..=0x2d).chain([0x37]).collect::<Vec<u8>>(),
        "0x20 to 0x2d and IOMFB"
    );
}

#[test]
fn each_listed_endpoint_starts_announces_its_service_and_refuses_every_command() {
    let mut ap = Ap::listed(&AppleDcpEndpoint::ALL);
    for endpoint in AppleDcpEndpoint::ALL {
        let ep = endpoint.number();
        // `afk_start`: INIT to START_ACK, then the announce on channel 0.
        let mut e = ap.start(ep);
        assert_eq!(e.services, vec![unserved_announce(endpoint)], "{ep:#x}");
        assert!(ap.asc.afk(Service::Unserved(endpoint)).unwrap().started());

        // Every command has its reply, with the EPIC error, and the DCP
        // writes nothing into the AP's receive buffer. A service call:
        let call = service_call(COPY_EDID.0, COPY_EDID.1, 48);
        let (retcode, rxlen) = ap.command_reply(&mut e, SUBTYPE_STD_SERVICE, &call, 112);
        assert_eq!(retcode, UNSUPPORTED, "{ep:#x}");
        assert_eq!(rxlen, 112, "the reply carries the command back");
        assert_eq!(rd(&ap.memory, RXBUF, 112), vec![0; 112]);
        // A call without its magic, another sub type, no buffers at all,
        // and a buffer larger than the DCP reads elsewhere.
        assert_eq!(
            ap.command(&mut e, SUBTYPE_STD_SERVICE, &[0; 112], 112),
            UNSUPPORTED
        );
        for subtype in [0x43, SUBTYPE_ANNOUNCE, 0xffff] {
            assert_eq!(ap.command(&mut e, subtype, &[0; 64], 64), UNSUPPORTED);
        }
        assert_eq!(ap.command(&mut e, SUBTYPE_STD_SERVICE, &[], 0), UNSUPPORTED);
        let huge = vec![0u8; MAX_TRANSFER as usize + 1];
        assert_eq!(
            ap.command(&mut e, SUBTYPE_STD_SERVICE, &huge, 64),
            UNSUPPORTED
        );

        // A command too short for its two buffers: the return code alone.
        let tag = 0x7700 | u16::from(ep);
        ap.send_epic(
            &mut e,
            CHANNEL,
            tag,
            TYPE_COMMAND,
            CAT_COMMAND,
            SUBTYPE_STD_SERVICE,
            &[0; 4],
        );
        let got = poll(&mut ap.asc);
        assert_eq!(got.len(), 1, "one RECV: {got:x?}");
        let reply = ap.recv(&e).expect("the reply");
        assert_eq!(
            (reply.kind, reply.category, reply.tag, reply.subtype),
            (TYPE_REPLY, CAT_REPLY, tag, SUBTYPE_STD_SERVICE)
        );
        assert_eq!(reply.payload, UNSUPPORTED.to_le_bytes());
        assert!(ap.recv(&e).is_none());
    }

    // The services of ours are as before beside them.
    let mut dpav = ap.start(DPAV_ENDPOINT);
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
    let system = ap.start(SYSTEM_ENDPOINT);
    assert_eq!(
        system.services,
        vec![(CHANNEL, SYSTEM_NAME.to_owned(), None, None)]
    );
}

#[test]
fn a_listed_endpoint_goes_on_through_the_ring_wrap_and_starts_again_after_a_shutdown() {
    let endpoint = AppleDcpEndpoint::Dptxport;
    let mut ap = Ap::listed(&[endpoint]);
    let mut e = ap.start(endpoint.number());
    // More commands than either ring holds: both wrap.
    for n in 0..400u16 {
        assert_eq!(ap.command(&mut e, n, &[0; 64], 64), UNSUPPORTED, "{n}");
    }
    // `afk_shutdown`: the teardown report, then SHUTDOWN_ACK.
    send(&mut ap.asc, endpoint.number(), SHUTDOWN << 48);
    ap.work(&mut e);
    assert!(!e.started, "SHUTDOWN_ACK");
    assert!(e.services.is_empty(), "the teardown report");
    assert!(!ap.asc.afk(Service::Unserved(endpoint)).unwrap().started());
    // A bind again: a fresh endpoint with its announce.
    wr(
        &ap.memory,
        unserved_buffer(endpoint.number()),
        &[0; BUFFER_SIZE as usize],
    );
    let mut e = ap.start(endpoint.number());
    assert_eq!(e.services, vec![unserved_announce(endpoint)]);
    assert_eq!(ap.command(&mut e, 0x43, &[0; 64], 64), UNSUPPORTED);
}

#[test]
fn a_snapshot_keeps_each_listed_endpoint_by_its_number() {
    let listed = [AppleDcpEndpoint::Dpavctrl, AppleDcpEndpoint::Remotealloc];
    let mut ap = Ap::listed(&listed);
    let mut dpav = ap.start(DPAV_ENDPOINT);
    let mut last = ap.start(AppleDcpEndpoint::Remotealloc.number());
    for _ in 0..3 {
        assert_eq!(ap.command(&mut last, 0x43, &[0; 64], 64), UNSUPPORTED);
    }
    let section = ap.asc.save_state().unwrap();

    // A new DCP of the same description answers on the same rings.
    let mut asc = dcp_listed(&ap.memory, &listed);
    asc.restore_state(&section).unwrap();
    let started = |asc: &Asc, endpoint| asc.afk(Service::Unserved(endpoint)).unwrap().started();
    assert!(started(&asc, AppleDcpEndpoint::Remotealloc));
    assert!(!started(&asc, AppleDcpEndpoint::Dpavctrl));
    ap.asc = asc;
    assert_eq!(ap.command(&mut last, 0x43, &[0; 64], 64), UNSUPPORTED);
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));

    // A DCP with more endpoints takes the section: each state goes to the
    // endpoint of its number, and the others are at their reset state.
    let mut asc = dcp_listed(&ap.memory, &AppleDcpEndpoint::ALL);
    asc.restore_state(&section).unwrap();
    for endpoint in AppleDcpEndpoint::ALL {
        assert_eq!(
            started(&asc, endpoint),
            endpoint == AppleDcpEndpoint::Remotealloc,
            "{endpoint:?}"
        );
    }
    assert!(asc.afk(Service::DpAv).unwrap().started());

    // A DCP without an endpoint of the section refuses it: the section is
    // of a machine with another description.
    for unserved in [&[][..], &[AppleDcpEndpoint::Remotealloc][..]] {
        let mut asc = dcp_listed(&ap.memory, unserved);
        assert!(asc.restore_state(&section).is_err());
    }
    // So does one of as many endpoints, one of them another.
    let mut asc = dcp_listed(
        &ap.memory,
        &[AppleDcpEndpoint::Dpavctrl, AppleDcpEndpoint::Hdcp],
    );
    assert!(asc.restore_state(&section).is_err());

    // A section of the DCP of before, which names no endpoint, restores
    // into a DCP with a list: the three of ours in order.
    let mut plain = Ap::new();
    let mut dpav = plain.start(DPAV_ENDPOINT);
    let mut old: serde_json::Value =
        serde_json::from_slice(&plain.asc.save_state().unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("afk_endpoints");
    let mut asc = dcp_listed(&plain.memory, &AppleDcpEndpoint::ALL);
    asc.restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(asc.afk(Service::DpAv).unwrap().started());
    assert!(!started(&asc, AppleDcpEndpoint::Test));
    // The RTKit of that section has the map of the four: the AP of the
    // restored machine holds the endpoints it started.
    plain.asc = asc;
    assert_eq!(plain.copy_edid(&mut dpav), Ok(edid::edid()));

    // A reset forgets the rings of every endpoint.
    ap.asc.reset().unwrap();
    assert!(!started(&ap.asc, AppleDcpEndpoint::Remotealloc));
}

/// P3 of card YC3 (phase macos-m1, MC16, YD7): the AFK endpoints of the
/// second DCP start and announce their services as the first's do, and
/// say that no display is connected: the DP-AV service has no EDID, and
/// `disp0-service` reports no hotplug, no timing mode and no colour mode,
/// and refuses a mode set, a surface and a swap.
#[test]
fn the_second_dcp_announces_its_services_and_reports_no_display() {
    let mut ap = Ap::without_display();
    let system = ap.start(SYSTEM_ENDPOINT);
    assert_eq!(
        system.services,
        vec![(CHANNEL, SYSTEM_NAME.to_owned(), None, None)]
    );
    let mut dpav = ap.start(DPAV_ENDPOINT);
    assert_eq!(dpav.services.len(), 1);
    assert_eq!(dpav.services[0].2.as_deref(), Some(DPAV_NAME));
    // `dcpavserv_copy_edid` gets the EPIC error, twice: the ring goes on.
    assert_eq!(ap.copy_edid(&mut dpav), Err("retcode"));
    assert_eq!(ap.copy_edid(&mut dpav), Err("retcode"));

    let mut iboot = ap.start(disp0::ENDPOINT);
    assert_eq!(
        iboot.services,
        vec![(CHANNEL, disp0::NAME.to_owned(), None, None)]
    );
    assert_eq!(ap.iboot(&mut iboot, disp0::SET_POWER, &[1]), (0, vec![]));
    let (code, hpd) = ap.iboot(&mut iboot, disp0::GET_HPD, &[]);
    assert_eq!(code, 0);
    assert_eq!(hpd[0], 0, "not connected");
    assert_eq!(u32_at(&hpd, 4), 0, "timing_cnt");
    assert_eq!(u32_at(&hpd, 8), 0, "color_cnt");
    let (code, timings) = ap.iboot(&mut iboot, disp0::GET_TIMING_MODES, &[]);
    assert_eq!((code, timings), (0, 0u32.to_le_bytes().to_vec()));
    let (code, colors) = ap.iboot(&mut iboot, disp0::GET_COLOR_MODES, &[]);
    assert_eq!((code, colors), (0, 0u32.to_le_bytes().to_vec()));

    // A mode of the first DCP's display, a surface and a swap: refused.
    let mut set = vec![0u8; 2 * disp0::MODE_SIZE];
    let mode = &MODES[0];
    for (n, value) in [1, mode.horizontal.active, mode.vertical.active, 60 << 16]
        .into_iter()
        .enumerate()
    {
        set[n * 4..n * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (op, input) in [
        (disp0::SET_MODE, set),
        (disp0::SET_SURFACE, vec![0; disp0::LAYER_SIZE]),
        (disp0::SWAP_BEGIN, vec![]),
        (disp0::SWAP_END, vec![]),
    ] {
        assert_eq!(
            ap.iboot(&mut iboot, op, &input).0,
            disp0::UNSUPPORTED,
            "operation {op}"
        );
    }
    assert!(ap.asc.scanout().unwrap().lock().is_none());
}

/// Card #2804 (YC7 of MC16): the `INIT` of Apple's driver names a protocol
/// version below the type, and the `INIT_ACK` names the same one. Linux's
/// `INIT` names none and gets none, as before. The version here is made
/// up.
#[test]
fn init_ack_names_the_protocol_version_of_the_init() {
    let memory: Memory = Arc::new(Mutex::new(vec![0; 0x40_0000]));
    let mut asc = dcp(&memory);
    boot_rtkit(&mut asc);
    for (ep, version) in [(SYSTEM_ENDPOINT, 0x5a), (DPAV_ENDPOINT, 0)] {
        send(&mut asc, ep, (INIT << 48) | version);
        let answers = poll(&mut asc);
        assert_eq!(
            answers.first(),
            Some(&(ep, (INIT_ACK << 48) | version)),
            "{answers:x?}"
        );
        assert_eq!(answers.get(1).map(|(_, msg)| msg >> 48), Some(GETBUF));
    }
}

/// Card #2812, stop D7. Each ring header the DCP writes names the format
/// of its entries in the word after the size: the halves 6 and 7 that
/// m1n1's `fw/afk/rbep.py` shows in a header (T2), without which the
/// reader of the 13.5 kernel takes an entry's magic for a length. The
/// rest of the header is as Linux reads it, and the announce that follows
/// `START` starts with the magic.
#[test]
fn each_ring_header_names_the_format_of_its_entries() {
    let mut ap = Ap::new();
    let e = ap.start(SYSTEM_ENDPOINT);
    for ring in [e.tx, e.rx] {
        assert_eq!(rd32(&ap.memory, ring.header), ring.layout.data());
        let format = rd32(&ap.memory, ring.header + RING_FORMAT_AT as u64);
        assert_eq!((format & 0xffff, format >> 16), (6, 7));
        // Nothing else is in the first block of the header.
        assert!(rd(&ap.memory, ring.header + 8, 56).iter().all(|b| *b == 0));
    }
    assert_eq!(rd32(&ap.memory, e.rx.data()), QE_MAGIC);
    assert_ne!(rd32(&ap.memory, e.rx.header + e.rx.layout.wptr()), 0);
}

/// Stop D13 of card #2821: an announce with properties names the location
/// of its service, which the proxy drivers of the 13.5 kernel read before
/// they start. An announce without properties has none. Stop D15 (card
/// #2828): the location is that of a display outside the machine, which a
/// J274 has behind its HDMI port. The word is the one that the open DDC
/// tools m1ddc and MonitorControl match the proxy of the DP-AV service by.
#[test]
fn an_announce_with_properties_names_the_location_of_its_service() {
    assert_eq!(EPIC_LOCATION, "External");
    let mut services = vec![Service::System, Service::DpAv, Service::Disp0];
    services.extend(AppleDcpEndpoint::ALL.map(Service::Unserved));
    let mut with = 0;
    for service in services {
        let announce = service.announce();
        let props = &announce[32..];
        if props.is_empty() {
            continue;
        }
        with += 1;
        let fields = parse_flat_dict(props);
        let location: Vec<String> = fields
            .iter()
            .filter(|(k, _)| k == "EPICLocation")
            .map(|(_, v)| v.clone().unwrap_left())
            .collect();
        assert_eq!(location, [EPIC_LOCATION], "{service:?}");
        // The three that Linux needs stay.
        for key in ["EPICName", "EPICProviderClass", "EPICUnit"] {
            assert!(fields.iter().any(|(k, _)| k == key), "{service:?}: {key}");
        }
    }
    // The DP-AV service and the five of m1n1's tracer.
    assert_eq!(with, 6);
}

/// Card #2821, stop D14: the AV controller's proxy of the 13.5 kernel
/// asks first whether the controller takes part in power management, and
/// with a refusal or with zeros it registers outside the power plane. The
/// request here is made up after what a boot showed: 32 bytes of zeros in
/// buffers of 0x60 bytes.
#[test]
fn the_av_controller_says_that_it_takes_part_in_power_management() {
    let mut ap = Ap::listed(&AppleDcpEndpoint::ALL);
    let mut e = ap.start(AppleDcpEndpoint::Dpavctrl.number());
    let (group, command) = PARTICIPATES_IN_POWER;
    let call = service_call(group, command, 32);
    let (retcode, _) = ap.command_reply(&mut e, SUBTYPE_STD_SERVICE, &call, 0x60);
    assert_eq!(retcode, 0);
    let answer = rd(&ap.memory, RXBUF, 0x60);
    assert_eq!(&answer[..SERVICE_CALL], &call[..SERVICE_CALL], "the header");
    let data = &answer[SERVICE_CALL..];
    assert_eq!(u32_at(data, CALL_VALUE_AT), 1);
    assert!(data[..CALL_VALUE_AT].iter().all(|b| *b == 0));
    assert!(data[CALL_VALUE_AT + 4..].iter().all(|b| *b == 0));

    // A request too short for the value, and an answer that does not fit
    // the AP's buffer, are refused, and nothing is written.
    let short = service_call(group, command, 8);
    assert_eq!(
        ap.command(&mut e, SUBTYPE_STD_SERVICE, &short, 0x60),
        UNSUPPORTED
    );
    assert_eq!(
        ap.command(&mut e, SUBTYPE_STD_SERVICE, &call, 0x40),
        UNSUPPORTED
    );
    // The next command of the controller, and the same call on another
    // endpoint, have no answer of ours.
    let next = service_call(group, command + 1, 32);
    assert_eq!(
        ap.command(&mut e, SUBTYPE_STD_SERVICE, &next, 0x60),
        UNSUPPORTED
    );
    assert_eq!(rd(&ap.memory, RXBUF, 0x60), vec![0; 0x60]);
    let mut dpdev = ap.start(AppleDcpEndpoint::Dpdev.number());
    assert_eq!(
        ap.command(&mut dpdev, SUBTYPE_STD_SERVICE, &call, 0x60),
        UNSUPPORTED
    );
}

/// `STOP` (card #2838, Y9-2) is acknowledged with `STOP_ACK`, after which
/// the endpoint is not started and keeps its buffer: `START` takes the
/// rings up again with no `INIT` and no buffer (a trace of the 13.5
/// kernel, mark TR).
#[test]
fn stop_is_acknowledged_and_start_takes_the_rings_up_again() {
    let mut ap = Ap::new();
    let mut dpav = ap.start(DPAV_ENDPOINT);
    send(&mut ap.asc, DPAV_ENDPOINT, STOP << 48);
    assert_eq!(poll(&mut ap.asc), vec![(DPAV_ENDPOINT, STOP_ACK << 48)]);
    assert!(!ap.asc.afk(Service::DpAv).unwrap().started());
    send(&mut ap.asc, DPAV_ENDPOINT, START << 48);
    ap.work(&mut dpav);
    assert!(dpav.started, "START_ACK");
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
}

/// G1864 (card #3408), by a trace of the 27.3.1 kernel on this model (mark
/// TR): to stop a DCP that no client holds, the kernel writes an entry of
/// three words into the ring of an endpoint, rings with the type of `RECV`
/// and its write pointer in bits 47 to 16, and waits for the entry that
/// answers it. The service goes on after the endpoint is awake again.
#[test]
fn a_power_message_is_answered_and_the_ring_goes_on() {
    let mut ap = Ap::under_monitors();
    let mut dpav = ap.start(DPAV_ENDPOINT);
    for (count, asked, answer) in [(0u32, 2u32, Some(3u32)), (1, 4, Some(5)), (2, 9, None)] {
        let words = |message: u32| {
            [count, 4, message]
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let (tx, rx) = (dpav.tx, dpav.rx);
        let at = rd32(&ap.memory, tx.header + tx.layout.wptr());
        let mut entry: Vec<u8> = [QE_MAGIC, 12, CHANNEL, TYPE_NOTIFY]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        entry.extend_from_slice(&words(asked));
        wr(&ap.memory, tx.data() + u64::from(at), &entry);
        let wptr = tx.layout.align(at + 28);
        wr(
            &ap.memory,
            tx.header + tx.layout.wptr(),
            &wptr.to_le_bytes(),
        );
        let from = rd32(&ap.memory, rx.header + rx.layout.wptr());
        send(
            &mut ap.asc,
            DPAV_ENDPOINT,
            (RECV << 48) | (u64::from(wptr) << 16),
        );
        assert_eq!(
            rd32(&ap.memory, tx.header + tx.layout.rptr()),
            wptr,
            "the DCP read the entry"
        );
        let to = rd32(&ap.memory, rx.header + rx.layout.wptr());
        let Some(answer) = answer else {
            assert_eq!(to, from, "no answer to a message of no known meaning");
            assert!(poll(&mut ap.asc).is_empty());
            continue;
        };
        assert_eq!(to, rx.layout.align(from + 28));
        assert_eq!(
            poll(&mut ap.asc),
            vec![(DPAV_ENDPOINT, (RECV << 48) | u64::from(to))]
        );
        let got = rd(&ap.memory, rx.data() + u64::from(from), 28);
        assert_eq!(u32_at(&got, 0), QE_MAGIC);
        assert_eq!(u32_at(&got, 4), 12);
        assert_eq!(u32_at(&got, 12), TYPE_NOTIFY);
        assert_eq!(got[16..], words(answer));
        wr(&ap.memory, rx.header + rx.layout.rptr(), &to.to_le_bytes());
    }
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
}

/// Y9-2 of card #2838, as the 13.5 kernel holds it (a trace, mark TR):
/// 60 s after a DCP has no client the driver sends `STOP` to each AFK
/// endpoint, one after the other as each is acknowledged, polls the CPU
/// status until the CPU runs idle, and stops the CPU. At the restart, the
/// kernel's replies to the endpoint map name the endpoints that it still
/// counts as started, and it sends no `STARTEP` and no buffer: the
/// coprocessor is on again with what it kept, IOMFB keeps its shared
/// memory, and `START` takes the rings up again with the buffer of before.
#[test]
fn an_idle_stop_of_the_cpu_keeps_the_conversation_for_the_restart() {
    use crate::apple::asc::{
        CPU_CTRL, CPU_STATUS, CPU_STATUS_MBOXES_TO_AP_EMPTY, CPU_STATUS_RUNNING,
        CPU_STATUS_STOPPED, IDLE_STATUS, IDLE_STATUS_IDLE,
    };
    use crate::apple::iomfb;
    use crate::apple::rtkit::{MGMT_HELLO, MGMT_SET_IOP_PWR_STATE_ACK, kind};
    let mut ap = Ap::new();
    let mut dpav = ap.start(DPAV_ENDPOINT);
    assert_eq!(ap.copy_edid(&mut dpav), Ok(edid::edid()));
    // IOMFB's shared memory, at a made-up bus address.
    let shmem = 0x2_0000;
    send(&mut ap.asc, iomfb::ENDPOINT, iomfb::set_shmem(shmem));
    poll(&mut ap.asc);
    assert_eq!(ap.asc.iomfb().unwrap().shmem(), Some(shmem));
    // A swap, and the call that the driver makes before the stop. The swap
    // is still owed, and the DCP says nothing of it (stop G163).
    let black = iomfb::scanout::Swap {
        id: 7,
        mask: iomfb::scanout::SET_BACKGROUND,
        background: 0xff00_0000,
        layers: [None; iomfb::scanout::SURFACES],
        clear: false,
    };
    for (tag, input, out) in [
        (
            "A408",
            black.encode(&crate::apple::iomfb::scanout::L13_5),
            12u32,
        ),
        ("A500", vec![0; 4], 0),
    ] {
        let mut packet = iomfb::wire_tag(tag).to_vec();
        packet.extend((input.len() as u32).to_le_bytes());
        packet.extend(out.to_le_bytes());
        packet.extend(&input);
        let at = shmem as usize;
        ap.memory.lock().unwrap()[at..at + packet.len()].copy_from_slice(&packet);
        let length = packet.len() as u32 + out;
        send(
            &mut ap.asc,
            iomfb::ENDPOINT,
            iomfb::msg(iomfb::CONTEXT_CMD, length, 0, false),
        );
        assert_eq!(
            poll(&mut ap.asc),
            vec![(iomfb::ENDPOINT, iomfb::ack(iomfb::CONTEXT_CMD))],
            "the ack of {tag}"
        );
    }
    ap.asc.tick(1_000_000_000);
    assert_eq!(poll(&mut ap.asc), vec![], "at rest");

    send(&mut ap.asc, DPAV_ENDPOINT, STOP << 48);
    assert_eq!(poll(&mut ap.asc), vec![(DPAV_ENDPOINT, STOP_ACK << 48)]);
    assert!(!ap.asc.afk(Service::DpAv).unwrap().started());
    let idle = CPU_STATUS_RUNNING | CPU_STATUS_MBOXES_TO_AP_EMPTY;
    assert_eq!(read64(&mut ap.asc, CPU_STATUS) as u32 & idle, idle);
    // The 27.3.1 kernel polls the idle status instead (G1865).
    assert_eq!(
        read64(&mut ap.asc, IDLE_STATUS),
        u64::from(IDLE_STATUS_IDLE)
    );
    ap.asc.write(CPU_CTRL, &0u32.to_le_bytes());
    let status = read64(&mut ap.asc, CPU_STATUS) as u32;
    assert_eq!(
        status & (CPU_STATUS_RUNNING | CPU_STATUS_STOPPED),
        CPU_STATUS_STOPPED
    );
    assert_eq!(
        ap.asc.iomfb().unwrap().shmem(),
        None,
        "the conversation ends"
    );

    ap.asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    let hello = poll(&mut ap.asc);
    assert_eq!(hello.len(), 1);
    assert_eq!(kind(hello[0].1), MGMT_HELLO);
    send(
        &mut ap.asc,
        EP_MGMT,
        with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)),
    );
    // Each reply names the bits of the map's group.
    let group0 = poll(&mut ap.asc);
    assert_eq!(group0.len(), 1);
    let bits0 = group0[0].1 & 0xffff_ffff;
    send(
        &mut ap.asc,
        EP_MGMT,
        with_kind(MGMT_EPMAP, bits0 | EPMAP_MORE),
    );
    let group1 = poll(&mut ap.asc);
    assert_eq!(group1.len(), 1);
    assert_ne!(group1[0].1 & EPMAP_LAST, 0);
    let bits1 = group1[0].1 & 0xffff_ffff;
    send(
        &mut ap.asc,
        EP_MGMT,
        with_kind(MGMT_EPMAP, bits1 | (1 << 32) | EPMAP_LAST),
    );
    assert_eq!(
        poll(&mut ap.asc),
        vec![(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
        )],
        "on, with no STARTEP and no buffer"
    );
    assert_eq!(ap.asc.rtkit().resumed(), 1);
    assert_eq!(
        ap.asc.iomfb().unwrap().shmem(),
        Some(shmem),
        "IOMFB goes on"
    );
    // The swap completes before the driver's first call, with no wait for a
    // blank: `D589` on the asynchronous context, at 0x40000.
    ap.asc.tick(1_000_000_001);
    let got = poll(&mut ap.asc);
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].0, got[0].1 >> 8 & 0xf), (iomfb::ENDPOINT, 3));
    let at = shmem as usize + 0x4_0000;
    let packet = ap.memory.lock().unwrap()[at..at + 16].to_vec();
    assert_eq!(packet[..4], iomfb::wire_tag("D589"));
    assert_eq!(packet[12..], 7u32.to_le_bytes(), "the swap's ID");

    send(&mut ap.asc, DPAV_ENDPOINT, START << 48);
    ap.work(&mut dpav);
    assert!(dpav.started, "START_ACK");
    assert_eq!(
        ap.copy_edid(&mut dpav),
        Ok(edid::edid()),
        "the rings of before"
    );
}

/// A reset of the machine forgets what an idle stop kept (card #2838):
/// the boot after it is a first boot, and IOMFB has no shared memory.
#[test]
fn a_reset_forgets_what_an_idle_stop_kept() {
    use crate::apple::iomfb;
    let mut ap = Ap::new();
    send(&mut ap.asc, iomfb::ENDPOINT, iomfb::set_shmem(0x2_0000));
    poll(&mut ap.asc);
    ap.asc.write(CPU_CTRL, &0u32.to_le_bytes());
    assert!(ap.asc.rtkit().save().kept.is_some(), "the stop kept");
    ap.asc.reset().unwrap();
    assert_eq!(ap.asc.rtkit().save().kept, None);
    boot_rtkit(&mut ap.asc);
    assert_eq!(ap.asc.rtkit().resumed(), 0);
    assert_eq!(ap.asc.iomfb().unwrap().shmem(), None);
}
