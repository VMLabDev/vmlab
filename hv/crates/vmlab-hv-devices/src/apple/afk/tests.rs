//! P3 of card Z28: AFK and the two EPIC services as a script, through the
//! DCP's registers. The AP's side below holds the conversation as Linux's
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

/// The guest memory the DCP's DART shows it: bus addresses from 0.
type Memory = Arc<Mutex<Vec<u8>>>;

/// Where the AP's AFK buffer of each endpoint is, and its command buffers.
const BUFFERS: [u64; 2] = [0x10_0000, 0x11_0000];
const TXBUF: u64 = 0x20_0000;
const RXBUF: u64 = 0x28_0000;

/// The driver's `EDID_BUF_SIZE`: 8 leading bytes and 32 KiB.
const EDID_BUF_SIZE: u64 = 8 + 0x8000;

fn dcp(memory: &Memory) -> Asc {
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
    Asc::dcp("apple/dcp", write, read)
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
    asc.write(CPU_CTRL, &CPU_CTRL_START.to_le_bytes());
    poll(asc);
    send(asc, EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)));
    poll(asc);
    send(asc, EP_MGMT, with_kind(MGMT_EPMAP, EPMAP_MORE));
    poll(asc);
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
    for ep in DCP_ENDPOINTS {
        send(
            asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    assert_eq!(poll(asc), vec![]);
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
#[derive(Clone, Copy, Debug, Default)]
struct Ring {
    /// The bus address of its header.
    header: u64,
    bufsz: u32,
}

impl Ring {
    fn data(&self) -> u64 {
        self.header + RING_HEADER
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
}

impl Ap {
    fn new() -> Self {
        let memory: Memory = Arc::new(Mutex::new(vec![0; 0x30_0000]));
        let mut asc = dcp(&memory);
        boot_rtkit(&mut asc);
        Self { asc, memory }
    }

    fn endpoint(ep: u8) -> Endpoint {
        Endpoint {
            ep,
            buffer: BUFFERS[usize::from(ep == DPAV_ENDPOINT)],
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
                    assert_eq!(u64::from(bufsz) + RING_HEADER, size, "afk_init_rxtx");
                    let ring = Ring { header, bufsz };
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
        let mut rptr = rd32(&self.memory, ring.header + RING_RPTR);
        let wptr = rd32(&self.memory, ring.header + RING_WPTR);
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
        let mut next = (rptr + 16 + size).div_ceil(64) * 64;
        if next == ring.bufsz {
            next = 0;
        }
        wr(&self.memory, ring.header + RING_RPTR, &next.to_le_bytes());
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
        let rptr = rd32(&self.memory, ring.header + RING_RPTR);
        let mut wptr = rd32(&self.memory, ring.header + RING_WPTR);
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
        wptr = (wptr + body.len() as u32).div_ceil(64) * 64;
        if wptr == ring.bufsz {
            wptr = 0;
        }
        wr(&self.memory, ring.header + RING_WPTR, &wptr.to_le_bytes());
        send(&mut self.asc, e.ep, (SEND << 48) | u64::from(wptr));
    }

    /// `afk_send_command`: the command with its two buffers, and the reply
    /// it waits for: the return code.
    fn command(&mut self, e: &mut Endpoint, subtype: u16, tx: &[u8], rxlen: u32) -> u32 {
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
        u32_at(&reply.payload, 0)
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

#[test]
fn both_rings_wrap_and_every_command_is_answered() {
    let mut ap = Ap::new();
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
    wr(&ap.memory, ring.header + RING_WPTR, &64u32.to_le_bytes());
    send(&mut ap.asc, DPAV_ENDPOINT, (SEND << 48) | 64);
    assert_eq!(poll(&mut ap.asc), vec![]);
    assert_eq!(
        rd32(&ap.memory, ring.header + RING_RPTR),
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
    let mut asc = dcp(&ap.memory);
    asc.restore_state(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(!asc.afk(Service::DpAv).unwrap().started());
    // A reset forgets the rings.
    ap.asc.reset().unwrap();
    assert!(!ap.asc.afk(Service::DpAv).unwrap().started());
}
