//! AFK and EPIC, the transport of the DCP's endpoints `0x20` and `0x28`
//! (phase asahi, card Z28, I4 and I7 of `DESIGN.md`): the ring buffers in
//! a buffer of the AP's, the queue entries, the EPIC headers, and two
//! services on them: the system service on `0x20`, and on `0x28` the DP-AV
//! service, which hands the AP the EDID of the display of ours
//! (`edid.rs`). Card Z29 adds a third on `0x23`: `disp0-service`, the
//! display interface that m1n1 speaks before Linux (`disp0.rs`, I12),
//! held by m1n1's side of AFK (W2, `src/afk.c`), which is the driver's in
//! every part the model reads. Card YC4 of phase macos-m1 adds the other
//! eleven EPIC endpoints that m1n1's tracer names for a DCP (YD2 of that
//! phase's design), each when the machine description lists it
//! ([`Service::Unserved`]): AFK starts, the service is announced, and
//! every command gets the EPIC error, but for the service calls of
//! [`unserved_call`] (card #2821).
//!
//! Sources: W5 at `asahi-7.3.4-2`, `drivers/gpu/drm/apple/afk.c` and
//! `afk.h` (the message types in bits 63 to 48, `GETBUF` and the fields of
//! `INIT_TX` and `INIT_RX` in blocks of 64 bytes, the ring header with its
//! size, read pointer and write pointer, the queue entry with its magic,
//! the wrap of an entry that does not fit, the EPIC header and sub header,
//! the types and categories, the announce of a service with its name and
//! its properties, a command and its reply, the service call of
//! `afk_service_call`), `systemep.c` (the services the system endpoint
//! matches by name), `epic/dpavservep.c` (the service matched by its
//! `EPICName` at unit 0, the call of group 1 and command 7 that copies the
//! EDID, its request and its answer), `dcp.c` (`dcp_start`: the two
//! endpoints and their waits of one second each) and `iomfb.c`
//! (`dcp_get_modes`, which asks for the EDID). Read for facts under D3,
//! nothing copied. For card YC4, T2 of phase macos-m1: m1n1 v1.9.9,
//! `proxyclient/hv/trace_dcp.py` (the number and the name of each endpoint
//! of a DCP, the name of the service that the tracer looks for on six of
//! them, and that it finds a service by the `EPICName` of its announce,
//! else by the announce's name). Where the driver does not say what the
//! firmware does, the choice below is ours (mark D).
//!
//! The conversation. The AP starts the endpoint and sends `INIT`. The DCP
//! answers `INIT_ACK` and asks for a buffer with `GETBUF`; the AP answers
//! `GETBUF_ACK` with its bus address. The DCP writes two ring headers into
//! it, the AP's ring to the DCP first and its own ring to the AP after,
//! and names them with `INIT_TX` and `INIT_RX`. The AP sends `START`, the
//! DCP answers `START_ACK`, which ends the AP's wait, and announces its
//! service on channel 0. From then on each side writes queue entries into
//! the ring it sends on, moves the ring's write pointer and says so with
//! `SEND` (the AP) or `RECV` (the DCP); the reader moves the read pointer.
//! The AP's command names two buffers of its own, one the DCP reads and one
//! it writes, and the DCP's reply carries the command back with its return
//! code. `SHUTDOWN` is answered with a teardown report of the service on
//! its channel (card Z27), then `SHUTDOWN_ACK`, and the DCP forgets the
//! buffer. The DCP reads and writes all of it through `dcp_dart`.

pub mod disp0;
pub mod edid;

use crate::apple::iomfb::dict::{self, Value};
use crate::apple::iomfb::{DmaRead, Iomfb};
use crate::apple::rtkit::{Dma, Rtkit};
use vmlab_hv_proto::machine::AppleDcpEndpoint;

/// The system endpoint.
pub const SYSTEM_ENDPOINT: u8 = 0x20;
/// The DP-AV service's endpoint.
pub const DPAV_ENDPOINT: u8 = 0x28;

/// The message types, in bits 63 to 48.
pub const INIT: u64 = 0x80;
pub const INIT_ACK: u64 = 0xa0;
/// The bits of `INIT` and `INIT_ACK` below the type: the protocol version
/// (card #2804).
pub const INIT_VERSION: u64 = (1 << 48) - 1;
pub const GETBUF: u64 = 0x89;
pub const GETBUF_ACK: u64 = 0xa1;
pub const INIT_TX: u64 = 0x8a;
pub const INIT_RX: u64 = 0x8b;
pub const START: u64 = 0xa3;
pub const START_ACK: u64 = 0x86;
pub const SEND: u64 = 0xa2;
pub const RECV: u64 = 0x85;
pub const SHUTDOWN: u64 = 0xc0;
pub const SHUTDOWN_ACK: u64 = 0xc1;
/// The AP stops the rings and keeps the buffer, and the DCP acknowledges
/// (card #2838, Y9-2). In no open source: the 13.5 kernel sends `STOP`
/// to every AFK endpoint of a DCP that no client holds, one after the
/// other as each is acknowledged, then waits for the coprocessor to idle
/// and stops its CPU; a later `START` takes the rings up again. Mark TR:
/// the type of the acknowledgement was found by tries (the driver goes on
/// to the next endpoint after `0x87` and not after `0x84` or `0x88`).
pub const STOP: u64 = 0xa4;
pub const STOP_ACK: u64 = 0x87;

/// The size of a block, in which `GETBUF` and the rings are counted.
pub const BLOCK: u64 = 64;
/// The tag that `GETBUF` names and the rings repeat (mark D).
pub const BUFFER_TAG: u64 = 1;
/// The buffer the DCP asks for (mark D): the two rings.
pub const BUFFER_SIZE: u64 = 0x8000;
/// The size of each ring, its header included (mark D).
pub const RING_SIZE: u64 = 0x4000;
/// Where the AP's ring to the DCP is in the buffer.
pub const TX_RING: u64 = 0;
/// Where the DCP's ring to the AP is in the buffer.
pub const RX_RING: u64 = RING_SIZE;
/// The layout of a ring, by its step. The header is three steps: the size
/// of the data at +0 and [`RING_FORMAT`] at +4, the read pointer one step
/// on, the write pointer two steps on. The data follows, and each entry
/// starts on a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingLayout {
    step: u32,
}

impl RingLayout {
    /// The layout of a block a step, which Linux, m1n1 and the 13.5 kernel
    /// take.
    pub const BLOCKS: Self = Self { step: BLOCK as u32 };
    /// The layout of 128 bytes a step, the one of the ring that the
    /// description in m1n1's `fw/afk/rbep.py` shows (T2 of phase
    /// macos-m1). The driver of the macOS 27.3.1 kernel compares the size
    /// of the data with the one of this layout and panics on the other
    /// (card #3258, G1459).
    pub const LINES: Self = Self { step: 128 };

    /// The size of the header.
    pub const fn header(self) -> u64 {
        3 * self.step as u64
    }

    /// Where the read pointer is.
    pub const fn rptr(self) -> u64 {
        self.step as u64
    }

    /// Where the write pointer is.
    pub const fn wptr(self) -> u64 {
        2 * self.step as u64
    }

    /// The size of the data.
    pub const fn data(self) -> u32 {
        (RING_SIZE - self.header()) as u32
    }

    /// Where the entry after one that ends at `end` starts.
    const fn align(self, end: u32) -> u32 {
        end.div_ceil(self.step) * self.step
    }
}
/// The second word of the ring header, at +4, which the open drivers name
/// `unk` and never read. The two halves are those of the header that
/// m1n1's `fw/afk/rbep.py` prints in its description of the layout (T2 of
/// phase macos-m1): 6 below, 7 above. The reader of the 13.5 kernel takes
/// the first word of a queue entry for its magic only when the upper half
/// is that one, and for a length otherwise, on which it aborts the ring
/// (card #2812, stop D7; found by tries, mark TR). The lower half as the
/// open text has it: 0 and 1 pass the same tries.
pub const RING_FORMAT: u32 = (7 << 16) | 6;
pub const RING_FORMAT_AT: usize = 4;

/// The queue entry: magic, size, channel, type.
pub const QE_MAGIC: u32 = 0x2050_4f49;
pub const QE_HEADER: u32 = 16;
/// The EPIC header and its sub header.
pub const EPIC_HEADER: usize = 16;
pub const SUB_HEADER: usize = 24;
const HEADERS: usize = EPIC_HEADER + SUB_HEADER;

/// The EPIC types of a queue entry.
pub const TYPE_NOTIFY: u32 = 0;
pub const TYPE_COMMAND: u32 = 3;
pub const TYPE_REPLY: u32 = 4;
pub const TYPE_NOTIFY_ACK: u32 = 8;
/// The power messages of the 27.3.1 kernel (G1864, card #3408): an entry of
/// [`TYPE_NOTIFY`] without EPIC headers, three words long: a count, the
/// length of the rest, and the message. The count is 0 in the first message
/// to an endpoint and 1 in the next one (G1866). The answer has the count of
/// what it answers, which is also the count of the DCP's own messages, as
/// each has one answer. The kernel sends `POWER_SLEEP` to an endpoint
/// of a DCP that no client holds, about a minute after its start, and holds
/// the DCP driver until `POWER_SLEEP_ACK` comes. `POWER_WAKE` takes the
/// endpoint up again and has its own answer. The two answers are values
/// with which the kernel goes on (mark TR). No boot shows what a real DCP
/// sends.
pub const POWER_SLEEP: u32 = 2;
pub const POWER_SLEEP_ACK: u32 = 3;
pub const POWER_WAKE: u32 = 4;
pub const POWER_WAKE_ACK: u32 = 5;
/// The categories of a sub header.
pub const CAT_REPORT: u8 = 0x00;
pub const CAT_NOTIFY: u8 = 0x10;
pub const CAT_REPLY: u8 = 0x20;
pub const CAT_COMMAND: u8 = 0x30;
/// The sub types.
pub const SUBTYPE_ANNOUNCE: u16 = 0x30;
pub const SUBTYPE_TEARDOWN: u16 = 0x32;
pub const SUBTYPE_STD_SERVICE: u16 = 0xc0;

/// The size of a command's payload, packed (Z28's F1): return code, the two buffers and their
/// lengths, two cookies.
pub const COMMAND: usize = 30;
/// The header of a service call and its magic.
pub const SERVICE_CALL: usize = 64;
pub const SERVICE_CALL_MAGIC: u32 = 0x6970_6378;
/// The DP-AV service's call that copies the EDID.
pub const COPY_EDID: (u16, u32) = (1, 7);
/// Its request and the head of its answer: the buffer's size, then the
/// size used at +32.
pub const COPY_EDID_HEAD: usize = 48;
/// The bytes before the EDID in the answer (mark D: zeros).
pub const EDID_LEADING: usize = 8;
/// The largest buffer of a command the DCP reads or writes (mark D).
pub const MAX_TRANSFER: u32 = 0x1_0000;
/// The return code of what the DCP does not serve (mark D).
pub const UNSUPPORTED: u32 = 0xe000_02c7;

/// The channel each service is announced on.
pub const CHANNEL: u32 = 0;
/// The name the system service is announced and matched by.
pub const SYSTEM_NAME: &str = "system";
/// The DP-AV service's `EPICName`, which the driver matches, and its
/// provider class, which it logs (mark D).
pub const DPAV_NAME: &str = "dcpav-service-epic";
pub const DPAV_CLASS: &str = "vmlab-hv,dcpav";

/// The `EPICLocation` of an announce with properties. The proxy drivers
/// of the 13.5 kernel (the DP-AV family and the DPTX port) read this
/// property of the service and end their start without it, so that the
/// service stays a nub with no driver and no command ever comes (card
/// #2821, stop D13; a guest trace of the start, mark TR). Linux skips the
/// key (`parse_epic_service_init`).
///
/// The value decides the `Location` that a proxy publishes. The machine
/// is a J274, a Mac mini: its display is behind the HDMI port and so
/// outside the machine, and the word says that (card #2828, stop D15:
/// the restore tool of 13.5 waits for an AV controller at this location
/// and unit 0, and gives up after 10 s where the proxies publish another).
/// The word is the one that open DDC tools for macOS match the proxy of
/// the DP-AV service by (m1ddc and MonitorControl's `Arm64DDC.swift`
/// compare its `Location` with it), mark T for the word, D for giving it
/// to every service of the display.
pub const EPIC_LOCATION: &str = "External";

fn kind(msg: u64) -> u64 {
    msg >> 48
}

/// The body of a power message.
fn power_body(count: u32, message: u32) -> [u8; 12] {
    let mut body = [0; 12];
    body[..4].copy_from_slice(&count.to_le_bytes());
    body[4..8].copy_from_slice(&4u32.to_le_bytes());
    body[8..].copy_from_slice(&message.to_le_bytes());
    body
}

/// The count and the power message in the body of an entry.
fn power_message(body: &[u8]) -> Option<(u32, u32)> {
    let (count, message) = (u32_at(body.get(..12)?, 0), u32_at(body, 8));
    (body == power_body(count, message)).then_some((count, message))
}

fn message(kind: u64, rest: u64) -> u64 {
    (kind << 48) | (rest & 0xffff_ffff_ffff)
}

/// `INIT_TX` or `INIT_RX` for a ring at `offset` of the buffer.
pub fn init_ring(kind: u64, offset: u64) -> u64 {
    message(
        kind,
        ((offset / BLOCK) << 32) | ((RING_SIZE / BLOCK) << 16) | BUFFER_TAG,
    )
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The service an endpoint carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    System,
    DpAv,
    /// m1n1's display interface on `0x23` (card Z29, `disp0.rs`).
    Disp0,
    /// An endpoint the model has no service for (phase macos-m1, card
    /// YC4): it starts, announces its service, and answers every command
    /// with [`UNSUPPORTED`], but for the calls of [`unserved_call`].
    Unserved(AppleDcpEndpoint),
}

/// The name of the service that m1n1's tracer looks for on an endpoint
/// the model does not serve, where it names one. On the others it takes
/// the service by the name of the endpoint.
pub fn unserved_service(endpoint: AppleDcpEndpoint) -> Option<&'static str> {
    match endpoint {
        AppleDcpEndpoint::Dpavctrl => Some("dcpav-controller-epic"),
        AppleDcpEndpoint::Dpdev => Some("dcpdp-device-epic"),
        AppleDcpEndpoint::Av => Some("dcpav-audio-interface-epic"),
        AppleDcpEndpoint::Dptxport => Some("dcpdptx-port-epic"),
        AppleDcpEndpoint::Hdcp => Some("dcpdptx-hdcp-auth-session"),
        AppleDcpEndpoint::Test
        | AppleDcpEndpoint::Dcpexpert
        | AppleDcpEndpoint::DcpavPower
        | AppleDcpEndpoint::Dpsac
        | AppleDcpEndpoint::CbApToDcpService
        | AppleDcpEndpoint::Remotealloc => None,
    }
}

/// The provider class of an endpoint the model does not serve, which a
/// client only logs (mark D, as [`DPAV_CLASS`]).
pub fn unserved_class(endpoint: AppleDcpEndpoint) -> String {
    format!("vmlab-hv,{}", endpoint.name())
}

/// The call of the AV controller's service by which the AP asks whether
/// the controller takes part in power management. m1n1's tracer names it
/// (`getParticipatesPowerManagement`, group 0 and command 14 on the
/// firmware it traced). The 13.5 kernel sends group 0 and command 12 with
/// 32 bytes of zeros as the proxy's first call (found by tries, mark TR).
pub const PARTICIPATES_IN_POWER: (u16, u32) = (0, 12);
/// Where the answer of that call holds its value: after 16 bytes, as the
/// value of `setPower` and `getPower` in m1n1's `fw/dcp/dcpav.py`.
pub const CALL_VALUE_AT: usize = 16;

/// The answer's data of a service call on an endpoint the model has no
/// service for, for the calls the 13.5 kernel cannot go on without (card
/// #2821). `None`: the call is not served.
///
/// Stop D14: with any other answer of [`PARTICIPATES_IN_POWER`] (a
/// refusal, or the zeros sent back) the controller's proxy registers
/// without a place in the power plane, and the driver of the J274's DP to
/// HDMI converter, which waits for that controller, stops the kernel. The
/// answer is the request with a 1 at [`CALL_VALUE_AT`].
pub fn unserved_call(
    endpoint: AppleDcpEndpoint,
    group: u16,
    command: u32,
    data: &[u8],
) -> Option<Vec<u8>> {
    match endpoint {
        AppleDcpEndpoint::Dpavctrl
            if (group, command) == PARTICIPATES_IN_POWER && data.len() >= CALL_VALUE_AT + 4 =>
        {
            let mut answer = data.to_vec();
            answer[CALL_VALUE_AT..CALL_VALUE_AT + 4].copy_from_slice(&1u32.to_le_bytes());
            Some(answer)
        }
        _ => None,
    }
}

impl Service {
    pub fn endpoint(self) -> u8 {
        match self {
            Service::System => SYSTEM_ENDPOINT,
            Service::DpAv => DPAV_ENDPOINT,
            Service::Disp0 => disp0::ENDPOINT,
            Service::Unserved(endpoint) => endpoint.number(),
        }
    }

    /// The name of the service in the log.
    pub fn label(self) -> &'static str {
        match self {
            Service::System => "system",
            Service::DpAv => "DP-AV",
            Service::Disp0 => "disp0",
            Service::Unserved(endpoint) => endpoint.name(),
        }
    }

    /// The payload of its announce: a name of 32 bytes, and for the DP-AV
    /// service the properties the driver matches it by. m1n1 matches
    /// `disp0-service` by the name when no properties come (mark D: no
    /// properties). An endpoint the model does not serve (card YC4)
    /// announces the service m1n1's tracer looks for there, with the
    /// properties it finds it by and [`EPIC_LOCATION`], at unit 0; where
    /// the tracer names no
    /// service, the name is the endpoint's and no properties come (mark
    /// D: what the firmware announces there is in no text).
    pub fn announce(self) -> Vec<u8> {
        let (name, class) = match self {
            Service::System => (SYSTEM_NAME, None),
            Service::DpAv => (DPAV_NAME, Some(DPAV_CLASS.to_owned())),
            Service::Disp0 => (disp0::NAME, None),
            Service::Unserved(endpoint) => match unserved_service(endpoint) {
                Some(name) => (name, Some(unserved_class(endpoint))),
                None => (endpoint.name(), None),
            },
        };
        let mut payload = name.as_bytes().to_vec();
        payload.resize(32, 0);
        if let Some(class) = class {
            payload.extend(dict::serialize(&Value::dict([
                ("EPICName", Value::String(name.to_owned())),
                ("EPICProviderClass", Value::String(class)),
                ("EPICLocation", Value::String(EPIC_LOCATION.to_owned())),
                ("EPICUnit", Value::Int(0)),
            ])));
        }
        payload
    }
}

/// What a snapshot keeps of an AFK endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AfkState {
    /// The bus address of the AP's buffer, once it gave it.
    buffer: Option<u64>,
    /// Whether the AP sent `START`.
    started: bool,
    /// The DCP's read pointer in the AP's ring.
    rptr: u32,
    /// The DCP's write pointer in its ring.
    wptr: u32,
    /// The sequence number of the DCP's next EPIC header.
    seq: u16,
}

/// The DCP's side of one AFK endpoint.
pub struct Afk {
    service: Service,
    state: AfkState,
    read: DmaRead,
    write: Dma,
    name: String,
    layout: RingLayout,
}

impl Afk {
    /// The endpoint of `service`, reading and writing the AP's memory
    /// through `read` and `write`, with `name` in its log.
    pub fn new(service: Service, name: impl Into<String>, read: DmaRead, write: Dma) -> Self {
        Self {
            service,
            state: AfkState::default(),
            read,
            write,
            name: name.into(),
            layout: RingLayout::BLOCKS,
        }
    }

    /// The layout of the rings that the DCP makes from the next buffer on.
    pub fn set_layout(&mut self, layout: RingLayout) {
        self.layout = layout;
    }

    pub fn endpoint(&self) -> u8 {
        self.service.endpoint()
    }

    pub fn service(&self) -> Service {
        self.service
    }

    /// Whether the AP started the rings.
    pub fn started(&self) -> bool {
        self.state.started
    }

    pub fn reset(&mut self) {
        self.state = AfkState::default();
    }

    pub fn save(&self) -> AfkState {
        self.state.clone()
    }

    pub fn restore(&mut self, state: AfkState) {
        self.state = state;
    }

    fn read_at(&self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let base = self.state.buffer?;
        let mut bytes = vec![0; len];
        if offset + len as u64 > BUFFER_SIZE || !(self.read)(base + offset, &mut bytes) {
            log::warn!("{}: the buffer at {offset:#x} reads nothing", self.name);
            return None;
        }
        Some(bytes)
    }

    fn write_at(&self, offset: u64, bytes: &[u8]) -> bool {
        let Some(base) = self.state.buffer else {
            return false;
        };
        let ok = offset + bytes.len() as u64 <= BUFFER_SIZE && (self.write)(base + offset, bytes);
        if !ok {
            log::warn!(
                "{}: {:#x} bytes at {offset:#x} of the buffer are not written",
                self.name,
                bytes.len()
            );
        }
        ok
    }

    fn pointer(&self, ring: u64, which: u64) -> Option<u32> {
        self.read_at(ring + which, 4).map(|b| u32_at(&b, 0))
    }

    fn send(&self, rtkit: &mut Rtkit, kind: u64, rest: u64) {
        rtkit.send_app(self.endpoint(), message(kind, rest));
    }

    /// A message of the AP on the endpoint. `iomfb` is the display that
    /// m1n1's interface sets (card Z29).
    pub fn receive(&mut self, rtkit: &mut Rtkit, msg: u64, iomfb: Option<&mut Iomfb>) {
        match kind(msg) {
            INIT => {
                // The INIT of Apple's driver names its protocol version in
                // the rest of the message, and the driver panics when the
                // INIT_ACK names another (a trace of the 13.5 kernel; card
                // #2804, mark TR). The DCP names the AP's: Linux and m1n1
                // send 0, as before.
                let version = msg & INIT_VERSION;
                log::debug!("{}: INIT, version {version:#x}", self.name);
                self.state = AfkState::default();
                self.send(rtkit, INIT_ACK, version);
                self.send(rtkit, GETBUF, ((BUFFER_SIZE / BLOCK) << 16) | BUFFER_TAG);
            }
            GETBUF_ACK => self.buffer(rtkit, msg & 0xffff_ffff_ffff),
            START if self.state.buffer.is_none() => {
                log::warn!("{}: START before a buffer", self.name);
            }
            START => {
                log::info!(
                    "{}: started, {:?} on channel {CHANNEL}",
                    self.name,
                    self.service
                );
                self.state.started = true;
                self.send(rtkit, START_ACK, 0);
                self.post(
                    rtkit,
                    TYPE_NOTIFY,
                    CAT_REPORT,
                    SUBTYPE_ANNOUNCE,
                    0,
                    &self.service.announce(),
                );
            }
            SEND | RECV if !self.state.started => {
                log::warn!("{}: SEND before START", self.name);
            }
            // The 27.3.1 kernel rings with the type of `RECV` and has its
            // write pointer in bits 47 to 16 (G1864, card #3408, mark TR).
            // The pointer in the ring says the same.
            SEND | RECV => self.drain(rtkit, iomfb),
            SHUTDOWN => {
                // The service goes first with a teardown report on its
                // channel (card Z27): the driver's teardown forgets the
                // service, and a driver bound again takes the next
                // announce (`dcpavserv_teardown`, else "unit 0 already
                // exists" and the EDID's wait of one second).
                if self.state.started {
                    self.post(rtkit, TYPE_NOTIFY, CAT_REPORT, SUBTYPE_TEARDOWN, 0, &[]);
                }
                log::info!("{}: shut down", self.name);
                self.state = AfkState::default();
                self.send(rtkit, SHUTDOWN_ACK, 0);
            }
            STOP => {
                log::info!("{}: stopped", self.name);
                self.state.started = false;
                self.send(rtkit, STOP_ACK, 0);
            }
            other => log::warn!("{}: an unknown message {other:#x}: {msg:#x}", self.name),
        }
    }

    /// The AP's buffer at `iova`: the two ring headers, then `INIT_TX` and
    /// `INIT_RX`.
    fn buffer(&mut self, rtkit: &mut Rtkit, iova: u64) {
        if self.state.buffer.is_some() {
            log::warn!("{}: a second buffer at {iova:#x} is ignored", self.name);
            return;
        }
        log::debug!("{}: the buffer at bus address {iova:#x}", self.name);
        self.state.buffer = Some(iova);
        let mut header = vec![0; self.layout.header() as usize];
        header[..4].copy_from_slice(&self.layout.data().to_le_bytes());
        header[RING_FORMAT_AT..RING_FORMAT_AT + 4].copy_from_slice(&RING_FORMAT.to_le_bytes());
        if !(self.write_at(TX_RING, &header) && self.write_at(RX_RING, &header)) {
            self.state.buffer = None;
            return;
        }
        rtkit.send_app(self.endpoint(), init_ring(INIT_TX, TX_RING));
        rtkit.send_app(self.endpoint(), init_ring(INIT_RX, RX_RING));
    }

    /// Every entry the AP wrote into its ring since the last `SEND`.
    fn drain(&mut self, rtkit: &mut Rtkit, mut iomfb: Option<&mut Iomfb>) {
        // An entry takes a block at least: the ring holds no more.
        for _ in 0..self.layout.data() / BLOCK as u32 {
            let Some(wptr) = self.pointer(TX_RING, self.layout.wptr()) else {
                return;
            };
            if self.state.rptr == wptr {
                return;
            }
            let Some((channel, kind, data)) = self.next_entry() else {
                // A ring the DCP cannot read: it skips to the AP's pointer.
                self.state.rptr = if wptr < self.layout.data() { wptr } else { 0 };
                self.write_at(TX_RING + self.layout.rptr(), &self.state.rptr.to_le_bytes());
                return;
            };
            self.write_at(TX_RING + self.layout.rptr(), &self.state.rptr.to_le_bytes());
            self.entry(rtkit, channel, kind, &data, iomfb.as_deref_mut());
        }
    }

    /// The entry at the read pointer, which moves past it.
    fn next_entry(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        let data = TX_RING + self.layout.header();
        let mut rptr = self.state.rptr;
        if rptr > self.layout.data() - QE_HEADER {
            log::warn!("{}: a read pointer {rptr:#x} outside the ring", self.name);
            return None;
        }
        let mut qe = self.read_at(data + u64::from(rptr), QE_HEADER as usize)?;
        // An entry that does not fit before the end is at the start.
        if u32_at(&qe, 0) == QE_MAGIC
            && u64::from(rptr) + u64::from(QE_HEADER) + u64::from(u32_at(&qe, 4))
                > u64::from(self.layout.data())
        {
            rptr = 0;
            qe = self.read_at(data, QE_HEADER as usize)?;
        }
        let (magic, size) = (u32_at(&qe, 0), u32_at(&qe, 4));
        if magic != QE_MAGIC
            || u64::from(rptr) + u64::from(QE_HEADER) + u64::from(size)
                > u64::from(self.layout.data())
        {
            log::warn!(
                "{}: an entry at {rptr:#x} of magic {magic:#x} and size {size:#x} is refused",
                self.name
            );
            return None;
        }
        let bytes = self.read_at(data + u64::from(rptr + QE_HEADER), size as usize)?;
        let mut next = self.layout.align(rptr + QE_HEADER + size);
        if next >= self.layout.data() {
            next = 0;
        }
        self.state.rptr = next;
        Some((u32_at(&qe, 8), u32_at(&qe, 12), bytes))
    }

    /// One entry of the AP.
    fn entry(
        &mut self,
        rtkit: &mut Rtkit,
        channel: u32,
        kind: u32,
        data: &[u8],
        iomfb: Option<&mut Iomfb>,
    ) {
        if (channel, kind) == (CHANNEL, TYPE_NOTIFY)
            && let Some((count, asked)) = power_message(data)
        {
            let answer = match asked {
                POWER_SLEEP => POWER_SLEEP_ACK,
                POWER_WAKE => POWER_WAKE_ACK,
                other => {
                    log::warn!("{}: the power message {other} is not known", self.name);
                    return;
                }
            };
            log::info!("{}: the power message {asked}, answered", self.name);
            self.enqueue(rtkit, TYPE_NOTIFY, &power_body(count, answer));
            return;
        }
        if data.len() < HEADERS {
            log::warn!("{}: an entry of {} bytes is refused", self.name, data.len());
            return;
        }
        let category = data[EPIC_HEADER + 5];
        let subtype = u16_at(data, EPIC_HEADER + 6);
        let tag = u16_at(data, EPIC_HEADER + 16);
        let payload = &data[HEADERS..];
        if channel != CHANNEL {
            log::warn!(
                "{}: an entry on channel {channel}, which has no service",
                self.name
            );
            return;
        }
        match (kind, category) {
            (TYPE_COMMAND, CAT_COMMAND) if payload.len() >= COMMAND => {
                let mut reply = payload[..COMMAND].to_vec();
                let (rxbuf, rxlen) = (u64_at(payload, 4), u32_at(payload, 20));
                let (txbuf, txlen) = (u64_at(payload, 12), u32_at(payload, 24));
                let retcode = if self.service == Service::Disp0 {
                    match self.disp0(subtype, rxbuf, rxlen, txbuf, txlen, iomfb) {
                        Ok(used) => {
                            // m1n1 copies as much of its receive buffer as
                            // the reply says.
                            reply[20..24].copy_from_slice(&used.to_le_bytes());
                            0
                        }
                        Err(code) => code,
                    }
                } else {
                    let display = iomfb.is_none_or(|iomfb| iomfb.connected());
                    self.command(subtype, rxbuf, rxlen, txbuf, txlen, display)
                };
                reply[..4].copy_from_slice(&retcode.to_le_bytes());
                self.post(rtkit, TYPE_REPLY, CAT_REPLY, subtype, tag, &reply);
            }
            // A command too short for its two buffers, on an endpoint with
            // no service of ours (card YC4): the return code alone, so that
            // every command there has its answer.
            (TYPE_COMMAND, CAT_COMMAND) if matches!(self.service, Service::Unserved(_)) => {
                log::info!(
                    "{}: command {subtype:#x} with {} bytes is not served",
                    self.name,
                    payload.len()
                );
                self.post(
                    rtkit,
                    TYPE_REPLY,
                    CAT_REPLY,
                    subtype,
                    tag,
                    &UNSUPPORTED.to_le_bytes(),
                );
            }
            (TYPE_NOTIFY_ACK, _) => log::debug!("{}: a notify ack {tag:#x}", self.name),
            _ => log::warn!(
                "{}: an entry of type {kind:#x}, category {category:#x}, sub type {subtype:#x} has no answer",
                self.name
            ),
        }
    }

    /// The AP's command: its return code. The DCP reads `txbuf` and writes
    /// its answer into `rxbuf`, both buffers of the AP's. `display` is
    /// whether the DCP has a display connected: without one the DP-AV
    /// service has no EDID to give (card YC3).
    fn command(
        &self,
        subtype: u16,
        rxbuf: u64,
        rxlen: u32,
        txbuf: u64,
        txlen: u32,
        display: bool,
    ) -> u32 {
        match self.service {
            Service::System => {
                // The system service takes every property it is given.
                log::debug!("{}: command {subtype:#x}, taken", self.name);
                0
            }
            Service::Disp0 => UNSUPPORTED,
            Service::Unserved(endpoint)
                if subtype == SUBTYPE_STD_SERVICE
                    && (SERVICE_CALL as u32..=MAX_TRANSFER).contains(&txlen)
                    && rxlen <= MAX_TRANSFER =>
            {
                // A service call: the few that the 13.5 kernel cannot go
                // on without have an answer ([`unserved_call`]).
                let mut call = vec![0; txlen as usize];
                if !(self.read)(txbuf, &mut call) {
                    log::warn!("{}: the call at {txbuf:#x} reads nothing", self.name);
                    return UNSUPPORTED;
                }
                let (group, number) = (u16_at(&call, 2), u32_at(&call, 4));
                if u32_at(&call, 12) != SERVICE_CALL_MAGIC {
                    log::warn!("{}: a service call without its magic", self.name);
                    return UNSUPPORTED;
                }
                let Some(data) = unserved_call(endpoint, group, number, &call[SERVICE_CALL..])
                else {
                    log::info!(
                        "{}: the service call {group}/{number} of {txlen:#x} bytes into {rxlen:#x} is not served",
                        self.name
                    );
                    return UNSUPPORTED;
                };
                let mut answer = call[..SERVICE_CALL].to_vec();
                answer[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
                answer.extend_from_slice(&data);
                if answer.len() > rxlen as usize || !(self.write)(rxbuf, &answer) {
                    log::warn!(
                        "{}: the answer of the service call {group}/{number} is not written",
                        self.name
                    );
                    return UNSUPPORTED;
                }
                log::info!(
                    "{}: the service call {group}/{number} is answered",
                    self.name
                );
                0
            }
            Service::Unserved(_) => {
                // No other command of the endpoint is served (card YC4).
                // Neither buffer of the AP's is read or written.
                log::info!(
                    "{}: command {subtype:#x} of {txlen:#x} bytes into {rxlen:#x} is not served",
                    self.name
                );
                UNSUPPORTED
            }
            Service::DpAv if subtype != SUBTYPE_STD_SERVICE => {
                log::warn!("{}: command {subtype:#x} is not served", self.name);
                UNSUPPORTED
            }
            Service::DpAv => {
                if !(SERVICE_CALL as u32..=MAX_TRANSFER).contains(&txlen) || rxlen > MAX_TRANSFER {
                    log::warn!(
                        "{}: a service call of {txlen:#x} bytes into {rxlen:#x} is refused",
                        self.name
                    );
                    return UNSUPPORTED;
                }
                let mut call = vec![0; txlen as usize];
                if !(self.read)(txbuf, &mut call) {
                    log::warn!("{}: the call at {txbuf:#x} reads nothing", self.name);
                    return UNSUPPORTED;
                }
                match self.service_call(&call, display) {
                    Some(answer) if answer.len() <= rxlen as usize => {
                        if (self.write)(rxbuf, &answer) {
                            0
                        } else {
                            log::warn!("{}: the answer at {rxbuf:#x} is not written", self.name);
                            UNSUPPORTED
                        }
                    }
                    Some(answer) => {
                        log::warn!(
                            "{}: an answer of {:#x} bytes does not fit {rxlen:#x}",
                            self.name,
                            answer.len()
                        );
                        UNSUPPORTED
                    }
                    None => UNSUPPORTED,
                }
            }
        }
    }

    /// A command of m1n1's display interface: the length of the answer
    /// written into `rxbuf`, or the return code.
    fn disp0(
        &self,
        subtype: u16,
        rxbuf: u64,
        rxlen: u32,
        txbuf: u64,
        txlen: u32,
        iomfb: Option<&mut Iomfb>,
    ) -> Result<u32, u32> {
        let Some(iomfb) = iomfb else {
            log::warn!("{}: no display", self.name);
            return Err(UNSUPPORTED);
        };
        if subtype != SUBTYPE_STD_SERVICE || txlen > MAX_TRANSFER || rxlen > MAX_TRANSFER {
            log::warn!(
                "{}: command {subtype:#x} of {txlen:#x} bytes into {rxlen:#x} is refused",
                self.name
            );
            return Err(UNSUPPORTED);
        }
        let mut request = vec![0; txlen as usize];
        if !(self.read)(txbuf, &mut request) {
            log::warn!("{}: the request at {txbuf:#x} reads nothing", self.name);
            return Err(UNSUPPORTED);
        }
        let answer = disp0::serve(iomfb, &request, &self.name)?;
        if answer.len() > rxlen as usize {
            log::warn!(
                "{}: an answer of {:#x} bytes does not fit {rxlen:#x}",
                self.name,
                answer.len()
            );
            return Err(UNSUPPORTED);
        }
        if !(self.write)(rxbuf, &answer) {
            log::warn!("{}: the answer at {rxbuf:#x} is not written", self.name);
            return Err(UNSUPPORTED);
        }
        Ok(answer.len() as u32)
    }

    /// A service call of the DP-AV service: the header of the call with
    /// the answer's length, and the answer. With no `display` connected
    /// there is no EDID, and the call is not served (card YC3, mark D).
    fn service_call(&self, call: &[u8], display: bool) -> Option<Vec<u8>> {
        let group = u16_at(call, 2);
        let command = u32_at(call, 4);
        let data_len = u32_at(call, 8) as usize;
        if u32_at(call, 12) != SERVICE_CALL_MAGIC {
            log::warn!("{}: a service call without its magic", self.name);
            return None;
        }
        let data = &call[SERVICE_CALL..];
        if (group, command) != COPY_EDID || data_len < COPY_EDID_HEAD || data.len() < COPY_EDID_HEAD
        {
            log::warn!(
                "{}: the service call {group}/{command} is not served",
                self.name
            );
            return None;
        }
        if !display {
            log::info!("{}: no display connected, no EDID", self.name);
            return None;
        }
        let max_size = u64_at(data, 0);
        let edid = edid::edid();
        let used = (EDID_LEADING + edid.len()) as u64;
        if max_size < used {
            log::warn!(
                "{}: an EDID buffer of {max_size:#x} bytes is too small",
                self.name
            );
            return None;
        }
        let body = COPY_EDID_HEAD + EDID_LEADING + edid.len();
        let mut answer = call[..SERVICE_CALL].to_vec();
        answer[8..12].copy_from_slice(&(body as u32).to_le_bytes());
        let mut head = [0u8; COPY_EDID_HEAD];
        head[..8].copy_from_slice(&max_size.to_le_bytes());
        head[32..40].copy_from_slice(&used.to_le_bytes());
        answer.extend_from_slice(&head);
        answer.extend_from_slice(&[0; EDID_LEADING]);
        answer.extend_from_slice(&edid);
        log::info!("{}: the EDID of ours, {} bytes", self.name, edid.len());
        Some(answer)
    }

    /// An entry of the DCP into its ring, and `RECV`. `false`: the ring
    /// has no room, and nothing is sent.
    fn post(
        &mut self,
        rtkit: &mut Rtkit,
        kind: u32,
        category: u8,
        subtype: u16,
        tag: u16,
        payload: &[u8],
    ) -> bool {
        let mut epic_header = [0u8; EPIC_HEADER];
        epic_header[0] = 2;
        epic_header[1..3].copy_from_slice(&self.state.seq.to_le_bytes());
        let mut sub = [0u8; SUB_HEADER];
        sub[..4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        sub[4] = 4;
        sub[5] = category;
        sub[6..8].copy_from_slice(&subtype.to_le_bytes());
        sub[16..18].copy_from_slice(&tag.to_le_bytes());
        if category == CAT_REPLY {
            sub[20..24].copy_from_slice(&(payload.len() as u32).saturating_sub(4).to_le_bytes());
        }
        let posted = self.enqueue(rtkit, kind, &[&epic_header[..], &sub, payload].concat());
        if posted {
            self.state.seq = self.state.seq.wrapping_add(1);
        }
        posted
    }

    /// `body` as an entry of `kind` in the ring to the AP, and the doorbell.
    fn enqueue(&mut self, rtkit: &mut Rtkit, kind: u32, body: &[u8]) -> bool {
        let Some(rptr) = self.pointer(RX_RING, self.layout.rptr()) else {
            return false;
        };
        let size = body.len() as u32;
        let total = QE_HEADER + size;
        let mut wptr = self.state.wptr;
        // Where the entry goes: at the write pointer, or, when it does not
        // fit before the end, a second queue entry at the start with the
        // headers and the payload after it. The write pointer never comes
        // to rest on the AP's read pointer, which would read as empty.
        let fits = |end: u32| {
            let end = self.layout.align(end);
            if end >= self.layout.data() {
                rptr != 0
            } else {
                end != rptr
            }
        };
        let place = if wptr < rptr {
            (wptr + total <= rptr && fits(wptr + total)).then_some((wptr, false))
        } else if wptr + total <= self.layout.data() && fits(wptr + total) {
            Some((wptr, false))
        } else if wptr + total > self.layout.data()
            && wptr + QE_HEADER <= self.layout.data()
            && total < rptr
            && fits(total)
        {
            Some((wptr, true))
        } else {
            None
        };
        let Some((at, wrapped)) = place else {
            log::warn!("{}: the ring to the AP is full", self.name);
            return false;
        };
        let data = RX_RING + self.layout.header();
        let mut qe = Vec::with_capacity(QE_HEADER as usize);
        for word in [QE_MAGIC, size, CHANNEL, kind] {
            qe.extend_from_slice(&word.to_le_bytes());
        }
        let mut entry = qe.clone();
        entry.extend_from_slice(body);
        if wrapped {
            self.write_at(data + u64::from(at), &qe);
            self.write_at(data, &entry);
            wptr = total;
        } else {
            self.write_at(data + u64::from(at), &entry);
            wptr = at + total;
        }
        wptr = self.layout.align(wptr);
        if wptr >= self.layout.data() {
            wptr = 0;
        }
        self.state.wptr = wptr;
        self.write_at(RX_RING + self.layout.wptr(), &wptr.to_le_bytes());
        self.send(rtkit, RECV, u64::from(wptr));
        true
    }
}

#[cfg(test)]
mod tests;
