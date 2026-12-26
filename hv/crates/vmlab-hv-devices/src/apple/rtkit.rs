//! The RTKit protocol of the Apple M1's coprocessors (phase asahi K3, N10,
//! card Z8): what every coprocessor firmware speaks first on its mailbox,
//! as a state machine in Rust. No firmware runs (D1).
//!
//! Sources: W4, Linux's `drivers/soc/apple/rtkit.c` (the endpoints, the
//! management messages and their fields, the power states, the buffer
//! requests of the system log, the crash log and the I/O report, the
//! entries of the system log, the versions 11 and 12) and its users'
//! order of boot, shutdown, idle, quiesce and wake. Read for facts,
//! nothing copied. The conversation is modelled as the open driver holds
//! it: where the driver does not say what the coprocessor does, the
//! choice below is ours (mark D).
//!
//! The conversation:
//!
//! - **Start** (the ASC's CPU starts): the coprocessor sends `HELLO` with
//!   the versions 11 to 12. The AP answers `HELLO_REPLY` with one version.
//! - **The endpoint map**: one `EPMAP` message for each group of 32
//!   endpoints that holds one, the last with `LAST`. The AP answers each,
//!   with `MORE` until the last.
//! - **The start of each endpoint** (`STARTEP`). When the AP starts a
//!   service endpoint the coprocessor asks it for a buffer: the crash log
//!   with a `CRASH` message of a size and no address, the system log and
//!   the I/O report with a buffer request; the system log also says how
//!   many entries of how many bytes it has. The AP answers each request
//!   with the address of the buffer it allocated.
//! - **On**: when the crash log and the I/O report are started and every
//!   service endpoint that the AP started has its buffer, the coprocessor
//!   acknowledges the IOP power state `ON`. Linux starts all three service
//!   endpoints; U-Boot leaves the system log out (card Z11), so the system
//!   log is not needed (mark D). The AP sets its own power state `ON`; the
//!   coprocessor writes an entry into its system log when it has one, and
//!   then acknowledges (card Z22: the acknowledgement is the last message,
//!   as OpenBSD's cold polling needs).
//! - **A wake while it starts**: U-Boot asks for the IOP power state `ON`
//!   before the `HELLO` (card Z11, W6 `arch/arm/mach-apple/rtkit.c`), and
//!   Linux's wake asks `INIT`. Either, while the conversation has not
//!   reached `ON`, gets no answer of its own: the acknowledgement of `ON`
//!   at the end of the boot answers it.
//! - **Power states**: `SLEEP`, `QUIESCED` and `OFF` of the IOP lose the
//!   coprocessor's context: the AP frees the buffers and forgets the
//!   endpoints (`apple_rtkit_reinit`), so the coprocessor forgets them too.
//!   `IDLE` keeps it. `INIT` (the AP's wake) from `IDLE` is acknowledged
//!   with `ON`; from `SLEEP` or `QUIESCED` the coprocessor starts the
//!   conversation again with `HELLO`; from `OFF` it does not answer, as
//!   the driver's "cannot be restarted" says (mark D).
//! - **A wake while it is on** (card Z27, R5): Linux's `apple_rtkit_wake`
//!   refuses to run while its own instance thinks the coprocessor runs, so
//!   an `INIT` that finds the IOP `ON` comes from a new instance of the
//!   AP's side: a driver bound again (`apple-dcp`'s component bind after
//!   an unbind of `apple-drm`, which sends no shutdown first) or an OS
//!   after the one before it. That instance waits for the endpoint map,
//!   so the coprocessor starts the conversation again with `HELLO`, its
//!   context lost (mark D).
//!
//! Each loss of the context counts up [`Rtkit::epoch`], from which the
//! coprocessor's function learns that its conversation on the application
//! endpoints is over (card Z27: the DCP's IOMFB and AFK).
//! - **Stop** (the ASC's CPU stops): everything is forgotten, and messages
//!   that were not yet in the mailbox are lost.
//!
//! The messages of the application endpoints (0x20 and above) go to the
//! caller ([`Rtkit::receive`]), the coprocessor's function.
//!
//! Card Z12 adds what the SMC needs (N15), from Linux's `macsmc.c` and
//! `rtkit.c`. The SMC places its buffers in its own SRAM: its request
//! carries the address, the AP maps it (`shmem_setup`) and sends no
//! answer, so such a buffer is the coprocessor's as soon as it asks
//! ([`Buffers::Own`]). And its CPU runs before Linux comes: the AP's first
//! message is the wake `INIT`, which the coprocessor parked in `QUIESCED`
//! answers with `HELLO` ([`Rtkit::park`], mark D: what iBoot leaves the
//! SMC in is no fact of an open text).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// The coprocessor writes guest memory at an address the AP gave it:
/// `false` when nothing is there. The test coprocessor sees physical
/// addresses; a coprocessor behind a DART (Z9) gets a wrapper.
pub type Dma = Arc<dyn Fn(u64, &[u8]) -> bool + Send + Sync>;

/// The system endpoints.
pub const EP_MGMT: u8 = 0;
pub const EP_CRASHLOG: u8 = 1;
pub const EP_SYSLOG: u8 = 2;
pub const EP_DEBUG: u8 = 3;
pub const EP_IOREPORT: u8 = 4;
pub const EP_OSLOG: u8 = 8;
/// The first application endpoint.
pub const EP_APP: u8 = 0x20;

/// The management messages: the type in bits 59 to 52.
pub const MGMT_HELLO: u64 = 1;
pub const MGMT_HELLO_REPLY: u64 = 2;
/// The AP's ping and the coprocessor's answer (phase macos-m1, card #2812,
/// stop D9): m1n1's `fw/asc/mgmt.py` names both and sends the ping with
/// nothing below the type. RTBuddy of the 13.5 kernel pings a DCP about
/// two seconds after its start with a value below the type, warns ten
/// times that no answer came, and then panics on its watchdog (a trace,
/// mark TR). The answer carries what the ping carried (mark D: no text
/// says what a firmware puts there).
pub const MGMT_PING: u64 = 3;
pub const MGMT_PONG: u64 = 4;
pub const MGMT_STARTEP: u64 = 5;
pub const MGMT_SET_IOP_PWR_STATE: u64 = 6;
pub const MGMT_SET_IOP_PWR_STATE_ACK: u64 = 7;
pub const MGMT_EPMAP: u64 = 8;
pub const MGMT_SET_AP_PWR_STATE: u64 = 0xb;

/// The bits of `EPMAP` and its reply.
pub const EPMAP_LAST: u64 = 1 << 51;
pub const EPMAP_MORE: u64 = 1;
/// The group of an `EPMAP` and of its reply, in bits 34 to 32.
pub const EPMAP_BASE_SHIFT: u64 = 32;
pub const EPMAP_BASE_MASK: u64 = 7;
/// The flag of `STARTEP`.
pub const STARTEP_FLAG: u64 = 1 << 1;

/// The power states.
pub const PWR_OFF: u16 = 0x00;
pub const PWR_SLEEP: u16 = 0x01;
pub const PWR_IDLE: u16 = 0x201;
pub const PWR_QUIESCED: u16 = 0x10;
pub const PWR_ON: u16 = 0x20;
pub const PWR_INIT: u16 = 0x220;

/// The versions of the protocol the coprocessor offers.
pub const MIN_VERSION: u16 = 11;
pub const MAX_VERSION: u16 = 12;

/// The service messages: the type in bits 59 to 52.
pub const BUFFER_REQUEST: u64 = 1;
pub const CRASHLOG_CRASH: u64 = 1;

/// The AP's requests for a crash on the crash log endpoint (card #2860,
/// GPU YC4c): the whole message, with no type. m1n1's `fw/asc/crash.py`
/// sends 0x22 for a hard crash and 0x40 for a soft one; the 13.5 kernel
/// sends 0x22 to the GPU's coprocessor at each panic (a trace, mark TR).
pub const CRASHLOG_REQUEST_HARD: u64 = 0x22;
pub const CRASHLOG_REQUEST_SOFT: u64 = 0x40;

/// The crash log the coprocessor writes into the crash log's buffer when
/// it crashes (Linux's `rtkit-crashlog.c`, m1n1's `fw/asc/crash.py`): a
/// header of 0x20 bytes, then sections of a 16-byte head (the four
/// characters, a flag word at +8, the size with the head at +12), and a
/// last section of the header's four characters.
pub mod crashlog {
    /// `CLHE`, as the little-endian word that the parsers compare.
    pub const HEADER: u32 = u32::from_be_bytes(*b"CLHE");
    /// `Cstr`: a 32-bit id, then the text.
    pub const STR: u32 = u32::from_be_bytes(*b"Cstr");
    pub const HEADER_SIZE: usize = 0x20;
    pub const SECTION_HEAD: usize = 0x10;
}
pub const SYSLOG_LOG: u64 = 5;
pub const SYSLOG_INIT: u64 = 8;

/// The buffers the coprocessor asks for, in 4K pages, and the shape of its
/// system log: vmlab-hv's own numbers (mark D).
pub const BUFFER_PAGES: u64 = 1;
pub const SYSLOG_ENTRIES: u64 = 8;
pub const SYSLOG_MSG_SIZE: u64 = 0x80;
/// The context of each entry of the system log.
pub const SYSLOG_CONTEXT: &str = "vmlab-hv";

/// The type field of a message.
pub fn kind(msg: u64) -> u64 {
    (msg >> 52) & 0xff
}

/// A message with its type field.
pub fn with_kind(kind: u64, rest: u64) -> u64 {
    (rest & !(0xff << 52)) | (kind << 52)
}

/// The power state field of a management message.
pub fn power(msg: u64) -> u16 {
    msg as u16
}

/// Where the conversation is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    /// The CPU of the coprocessor does not run.
    #[default]
    Stopped,
    /// `HELLO` was sent.
    Hello,
    /// The endpoint map, from the group `next` on.
    Map { next: u8 },
    /// The map is acknowledged: the AP starts the endpoints.
    Starting,
    /// The IOP power state `ON` was acknowledged.
    Running,
    /// The IOP is in a power state that lost the context.
    Asleep,
    /// The coprocessor crashed at the AP's request and said so on the
    /// crash log endpoint (card #2860): it answers nothing until its CPU
    /// is stopped and started again.
    Crashed,
}

/// A buffer the AP gave a service endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Buffer {
    pub iova: u64,
    pub size: u64,
}

/// What a snapshot keeps of the conversation.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct RtkitState {
    pub phase: Phase,
    pub version: u16,
    pub iop: u16,
    pub ap: u16,
    /// The endpoints the AP started.
    pub started: Vec<u8>,
    /// The buffers of the service endpoints.
    pub buffers: BTreeMap<u8, Buffer>,
    /// The next entry of the system log.
    pub syslog_index: u64,
    /// How many times the AP set its power state `ON`.
    pub ap_on: u64,
    /// The messages for the AP that are not yet in the mailbox: the
    /// endpoint and the first half.
    pub outbox: VecDeque<(u8, u64)>,
    /// How many times the coprocessor lost its context (card Z27).
    #[serde(default)]
    pub epoch: u64,
    /// What the last stop of a running CPU kept for the next start (card
    /// #2838, Y9-2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Kept>,
    /// The endpoints that the AP's replies to the endpoint map of this
    /// start named as its own (Y9-2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub echoed: Vec<u8>,
    /// How many times a start took back what a stop kept (Y9-2).
    #[serde(default)]
    pub resumed: u64,
}

/// What a stop of a running coprocessor's CPU keeps (card #2838, Y9-2):
/// the endpoints that the AP had started, and the buffers of the service
/// endpoints among them.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Kept {
    pub started: Vec<u8>,
    pub buffers: BTreeMap<u8, Buffer>,
}

/// Where the buffers of the service endpoints come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffers {
    /// The AP allocates each and answers the request with its address.
    Ap,
    /// In the coprocessor's own memory, from this address on, one after
    /// the other in the order of [`SERVICES`]: the request carries the
    /// address, and the AP does not answer it.
    Own(u64),
}

/// A coprocessor's side of RTKit.
pub struct Rtkit {
    state: RtkitState,
    /// The application endpoints of the coprocessor.
    apps: Vec<u8>,
    dma: Dma,
    name: String,
    /// What the system log calls the coprocessor.
    label: String,
    buffers: Buffers,
    /// Whether the system log says its shape before it asks for its
    /// buffer ([`Rtkit::say_syslog_shape_first`]).
    syslog_shape_first: bool,
}

/// The service endpoints the coprocessor has, each of which asks for a
/// buffer when it starts.
pub const SERVICES: [u8; 3] = [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT];

/// The service endpoints that both open drivers start, without which the
/// coprocessor does not turn on (card Z11: U-Boot starts no system log).
pub const REQUIRED: [u8; 2] = [EP_CRASHLOG, EP_IOREPORT];

/// What the system log calls a coprocessor when it says it is on, unless
/// [`Rtkit::labelled`] names it.
pub const DEFAULT_LABEL: &str = "the test coprocessor";

impl Rtkit {
    /// A write of `bytes` at the coprocessor's address `at` through its
    /// DMA, for a firmware that fills memory the AP gave it: false when the
    /// address is not mapped.
    pub fn dma(&self, at: u64, bytes: &[u8]) -> bool {
        (self.dma)(at, bytes)
    }

    /// A coprocessor with the service endpoints and the application
    /// endpoints `apps`, writing guest memory through `dma`.
    pub fn new(name: impl Into<String>, apps: &[u8], dma: Dma) -> Self {
        assert!(apps.iter().all(|ep| *ep >= EP_APP));
        Self {
            state: RtkitState::default(),
            apps: apps.to_vec(),
            dma,
            name: name.into(),
            label: DEFAULT_LABEL.into(),
            buffers: Buffers::Ap,
            syslog_shape_first: false,
        }
    }

    /// The same coprocessor, called `label` in its system log (card Z11:
    /// "the NVMe coprocessor").
    pub fn labelled(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// The same, with `label` for the coprocessor in its system log and
    /// its buffers from `buffers`.
    pub fn with(mut self, label: impl Into<String>, buffers: Buffers) -> Self {
        self.label = label.into();
        self.buffers = buffers;
        self
    }

    /// The system log sends `SYSLOG_INIT`, the number and the size of its
    /// entries, before it asks for its buffer. Without it the request goes
    /// first. The driver of the macOS 27.3.1 kernel computes the size of
    /// the entries when the request comes and panics when it does not know
    /// their number yet (card #3258, G1457). Linux and U-Boot take both
    /// orders, and the 13.5 kernel gets the one it always got.
    pub fn say_syslog_shape_first(&mut self, first: bool) {
        self.syslog_shape_first = first;
    }

    /// The CPU of the coprocessor runs and its IOP is parked in
    /// `QUIESCED`, with no context: the AP's wake `INIT` starts the
    /// conversation with `HELLO`.
    pub fn park(&mut self) {
        self.stop();
        self.state.phase = Phase::Asleep;
        self.state.iop = PWR_QUIESCED;
    }

    /// The address of service endpoint `ep`'s buffer in the coprocessor's
    /// own memory.
    fn own_buffer(&self, ep: u8) -> Option<Buffer> {
        let Buffers::Own(base) = self.buffers else {
            return None;
        };
        let index = SERVICES.iter().position(|service| *service == ep)? as u64;
        Some(Buffer {
            iova: base + index * (BUFFER_PAGES << 12),
            size: BUFFER_PAGES << 12,
        })
    }

    /// Ask for the buffer of service endpoint `ep` with a message of
    /// `kind`. A buffer of its own is the coprocessor's at once.
    fn request_buffer(&mut self, ep: u8, kind: u64) {
        let iova = match self.own_buffer(ep) {
            Some(buffer) => {
                self.state.buffers.insert(ep, buffer);
                buffer.iova
            }
            None => 0,
        };
        self.send(ep, with_kind(kind, (BUFFER_PAGES << 44) | iova));
    }

    /// Every endpoint of the map.
    fn endpoints(&self) -> Vec<u8> {
        SERVICES.iter().chain(&self.apps).copied().collect()
    }

    pub fn phase(&self) -> Phase {
        self.state.phase
    }

    pub fn iop_power(&self) -> u16 {
        self.state.iop
    }

    pub fn ap_power(&self) -> u16 {
        self.state.ap
    }

    /// Whether the AP started endpoint `ep`.
    pub fn is_started(&self, ep: u8) -> bool {
        self.state.started.contains(&ep)
    }

    /// The buffer of service endpoint `ep`.
    pub fn buffer(&self, ep: u8) -> Option<Buffer> {
        self.state.buffers.get(&ep).copied()
    }

    /// The next message for the AP.
    pub fn take(&mut self) -> Option<(u8, u64)> {
        self.state.outbox.pop_front()
    }

    /// Whether a message for the AP waits.
    pub fn has_outgoing(&self) -> bool {
        !self.state.outbox.is_empty()
    }

    fn send(&mut self, ep: u8, msg: u64) {
        self.state.outbox.push_back((ep, msg));
    }

    fn mgmt(&mut self, kind: u64, rest: u64) {
        self.send(EP_MGMT, with_kind(kind, rest));
    }

    /// The CPU of the coprocessor starts: the conversation begins.
    pub fn start(&mut self) {
        self.state = RtkitState {
            ap_on: self.state.ap_on,
            syslog_index: self.state.syslog_index,
            epoch: self.state.epoch,
            kept: self.state.kept.take(),
            resumed: self.state.resumed,
            ..RtkitState::default()
        };
        self.hello();
    }

    /// The AP stops the CPU of a coprocessor that it put to idle (card
    /// #2838, Y9-2): the conversation ends as at [`Rtkit::stop`], and a
    /// running coprocessor keeps the endpoints that the AP started and
    /// their buffers, which its memory still holds. At the next start the
    /// AP's replies to the endpoint map name the endpoints that it still
    /// counts as started (the 13.5 kernel echoes the map's bits; Linux and
    /// m1n1 send none), and those are started again with what was kept
    /// ([`Rtkit::resumed`]). Mark TR: a trace of the 13.5 kernel, which
    /// sends no `STARTEP` after such a start.
    pub fn stop_keeping(&mut self) {
        let kept = (self.state.phase == Phase::Running).then(|| Kept {
            started: self.state.started.clone(),
            buffers: self.state.buffers.clone(),
        });
        self.stop();
        self.state.kept = kept;
    }

    /// How many times a start took back the endpoints that a stop kept:
    /// the function then takes back its own conversation (card #2838).
    pub fn resumed(&self) -> u64 {
        self.state.resumed
    }

    /// How many times the coprocessor lost its context: a start or stop
    /// of its CPU, a `HELLO` after a wake, and the power states that lose
    /// it. The function's conversation on the application endpoints ends
    /// with each.
    pub fn epoch(&self) -> u64 {
        self.state.epoch
    }

    fn hello(&mut self) {
        self.state.epoch += 1;
        self.state.phase = Phase::Hello;
        self.state.iop = PWR_INIT;
        self.state.started.clear();
        self.state.buffers.clear();
        self.state.echoed.clear();
        self.mgmt(
            MGMT_HELLO,
            u64::from(MIN_VERSION) | (u64::from(MAX_VERSION) << 16),
        );
    }

    /// The CPU of the coprocessor stops: everything is forgotten.
    pub fn stop(&mut self) {
        self.state = RtkitState {
            ap_on: self.state.ap_on,
            syslog_index: self.state.syslog_index,
            epoch: self.state.epoch + 1,
            resumed: self.state.resumed,
            ..RtkitState::default()
        };
    }

    /// A message of the AP to the coprocessor's endpoint `ep`. A message of
    /// a started application endpoint comes back to the caller.
    pub fn receive(&mut self, ep: u8, msg: u64) -> Option<(u8, u64)> {
        if self.state.phase == Phase::Stopped {
            log::warn!(
                "{}: a message to endpoint {ep:#x} while the CPU is stopped",
                self.name
            );
            return None;
        }
        if self.state.phase == Phase::Crashed {
            // A crashed coprocessor runs nothing (card #2860): the AP's
            // messages until the stop of its CPU are not answered. The
            // 13.5 kernel sends some tens of thousands at a panic, so the
            // line is at debug.
            log::debug!(
                "{}: a message {msg:#x} to endpoint {ep:#x} after the crash: no answer",
                self.name
            );
            return None;
        }
        match ep {
            EP_MGMT => self.management(msg),
            EP_CRASHLOG | EP_SYSLOG | EP_IOREPORT => self.service(ep, msg),
            _ if self.apps.contains(&ep) && self.is_started(ep) => return Some((ep, msg)),
            _ => log::warn!(
                "{}: a message {msg:#x} to endpoint {ep:#x}, which is not started",
                self.name
            ),
        }
        None
    }

    /// A message of the coprocessor's function on application endpoint
    /// `ep`. `false`: the endpoint is not started, and it is not sent.
    pub fn send_app(&mut self, ep: u8, msg: u64) -> bool {
        if !self.apps.contains(&ep) || !self.is_started(ep) || self.state.phase == Phase::Crashed {
            return false;
        }
        self.send(ep, msg);
        true
    }

    fn management(&mut self, msg: u64) {
        match kind(msg) {
            MGMT_HELLO_REPLY => {
                let (min, max) = (msg as u16, (msg >> 16) as u16);
                if self.state.phase != Phase::Hello
                    || min != max
                    || !(MIN_VERSION..=MAX_VERSION).contains(&min)
                {
                    log::warn!(
                        "{}: HELLO_REPLY {msg:#x} in {:?}: no answer",
                        self.name,
                        self.state.phase
                    );
                    return;
                }
                self.state.version = min;
                self.epmap(0);
            }
            MGMT_EPMAP => {
                let Phase::Map { next } = self.state.phase else {
                    log::warn!("{}: an EPMAP reply out of turn", self.name);
                    return;
                };
                self.note_echo(msg);
                if msg & EPMAP_LAST != 0 {
                    self.state.phase = Phase::Starting;
                    self.take_back_kept();
                    self.ready();
                } else if msg & EPMAP_MORE != 0 {
                    self.epmap(next);
                }
            }
            MGMT_STARTEP => {
                let ep = (msg >> 32) as u8;
                if !self.endpoints().contains(&ep) {
                    log::warn!("{}: STARTEP of endpoint {ep:#x}, which it lacks", self.name);
                    return;
                }
                if !self.state.started.contains(&ep) {
                    self.state.started.push(ep);
                }
                match ep {
                    EP_CRASHLOG => self.request_buffer(ep, CRASHLOG_CRASH),
                    EP_SYSLOG => {
                        let shape =
                            with_kind(SYSLOG_INIT, SYSLOG_ENTRIES | (SYSLOG_MSG_SIZE << 24));
                        if self.syslog_shape_first {
                            self.send(ep, shape);
                        }
                        self.request_buffer(ep, BUFFER_REQUEST);
                        if !self.syslog_shape_first {
                            self.send(ep, shape);
                        }
                    }
                    EP_IOREPORT => self.request_buffer(ep, BUFFER_REQUEST),
                    _ => {}
                }
                self.ready();
            }
            MGMT_PING => self.mgmt(MGMT_PONG, msg),
            MGMT_SET_IOP_PWR_STATE => self.iop_power_state(power(msg)),
            MGMT_SET_AP_PWR_STATE => {
                let state = power(msg);
                self.state.ap = state;
                // The entry of the system log goes out before the
                // acknowledgement, so that nothing follows the answer that
                // the AP waits for (card Z22, F2: OpenBSD's `aplsmc`
                // polls while cold and takes any message after it as the
                // answer to its first command).
                if state == PWR_ON && self.state.iop == PWR_ON {
                    self.state.ap_on += 1;
                    let line = format!("{} is on ({})", self.label, self.state.ap_on);
                    self.syslog(&line);
                }
                self.mgmt(MGMT_SET_AP_PWR_STATE, u64::from(state));
            }
            other => log::warn!(
                "{}: an unknown management message {msg:#x} (type {other:#x})",
                self.name
            ),
        }
    }

    /// The `EPMAP` message of the first group at or after `group` that
    /// holds an endpoint.
    fn epmap(&mut self, group: u8) {
        let endpoints = self.endpoints();
        let groups: Vec<u8> = (0..8u8)
            .filter(|g| endpoints.iter().any(|ep| ep / 32 == *g))
            .collect();
        let Some(&base) = groups.iter().find(|g| **g >= group) else {
            return;
        };
        let bitmap = endpoints
            .iter()
            .filter(|ep| *ep / 32 == base)
            .fold(0u64, |bits, ep| bits | 1 << (ep % 32));
        let last = groups.last() == Some(&base);
        self.state.phase = Phase::Map { next: base + 1 };
        self.mgmt(
            MGMT_EPMAP,
            bitmap | (u64::from(base) << 32) | if last { EPMAP_LAST } else { 0 },
        );
    }

    /// The endpoints of the group of an `EPMAP` reply that the reply
    /// names: the bits of the coprocessor's own map that the reply has
    /// set. Bit 0 of group 0 is `MORE` and no endpoint of the map.
    fn note_echo(&mut self, msg: u64) {
        let group = ((msg >> EPMAP_BASE_SHIFT) & EPMAP_BASE_MASK) as u8;
        for ep in self.endpoints() {
            if ep / 32 == group && ep != EP_MGMT && msg & (1 << (ep % 32)) != 0 {
                self.state.echoed.push(ep);
            }
        }
    }

    /// At the last reply of the map: the endpoints that the replies named
    /// are started, with the buffers that the last stop kept (Y9-2). With
    /// no such reply what was kept is forgotten, as a start forgets.
    fn take_back_kept(&mut self) {
        let kept = self.state.kept.take();
        if self.state.echoed.is_empty() {
            return;
        }
        let kept = kept.unwrap_or_default();
        for ep in std::mem::take(&mut self.state.echoed) {
            if !self.state.started.contains(&ep) {
                self.state.started.push(ep);
            }
            if let Some(buffer) = kept.buffers.get(&ep) {
                self.state.buffers.insert(ep, *buffer);
            } else if SERVICES.contains(&ep) {
                log::warn!(
                    "{}: the AP counts endpoint {ep:#x} as started, and no stop kept its buffer",
                    self.name
                );
            }
        }
        self.state.resumed += 1;
        log::info!(
            "{}: the AP keeps endpoints {:x?}: the coprocessor takes them back",
            self.name,
            self.state.started
        );
    }

    /// When the required service endpoints are started and every started
    /// one has its buffer, the IOP is on.
    fn ready(&mut self) {
        if self.state.phase != Phase::Starting {
            return;
        }
        if REQUIRED.iter().all(|ep| self.is_started(*ep))
            && SERVICES
                .iter()
                .filter(|ep| self.is_started(**ep))
                .all(|ep| self.state.buffers.contains_key(ep))
        {
            self.state.phase = Phase::Running;
            self.state.iop = PWR_ON;
            self.mgmt(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON));
        }
    }

    /// Whether the conversation is between the start of the CPU, or a
    /// `HELLO` after a wake, and the IOP's `ON`.
    fn starting(&self) -> bool {
        matches!(
            self.state.phase,
            Phase::Hello | Phase::Map { .. } | Phase::Starting
        )
    }

    fn iop_power_state(&mut self, state: u16) {
        match state {
            PWR_INIT => match self.state.iop {
                PWR_IDLE => {
                    self.state.iop = PWR_ON;
                    self.state.phase = Phase::Running;
                    self.mgmt(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON));
                }
                PWR_ON if self.state.phase == Phase::Running => {
                    log::info!(
                        "{}: a wake while it is on: a new AP, the conversation starts again",
                        self.name
                    );
                    self.hello();
                }
                PWR_SLEEP | PWR_QUIESCED => self.hello(),
                PWR_OFF => log::warn!("{}: a wake from OFF: no answer", self.name),
                _ => log::debug!("{}: a wake while it starts: answered at ON", self.name),
            },
            PWR_ON if self.starting() => {
                log::debug!("{}: ON while it starts: answered at ON", self.name);
            }
            PWR_SLEEP | PWR_QUIESCED | PWR_OFF => {
                self.state.epoch += 1;
                self.state.iop = state;
                self.state.phase = Phase::Asleep;
                self.state.started.clear();
                self.state.buffers.clear();
                self.mgmt(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(state));
            }
            _ => {
                self.state.iop = state;
                self.mgmt(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(state));
            }
        }
    }

    fn service(&mut self, ep: u8, msg: u64) {
        if ep == EP_CRASHLOG && matches!(msg, CRASHLOG_REQUEST_HARD | CRASHLOG_REQUEST_SOFT) {
            self.crash(msg);
            return;
        }
        match kind(msg) {
            BUFFER_REQUEST => {
                // The answer to a buffer request, and to the crash log's
                // first `CRASH` (the same type): the size in pages and the
                // address.
                let buffer = Buffer {
                    iova: msg & ((1 << 44) - 1),
                    size: ((msg >> 44) & 0xff) << 12,
                };
                if buffer.iova == 0 || buffer.size == 0 {
                    log::warn!("{}: endpoint {ep:#x} got no buffer ({msg:#x})", self.name);
                    return;
                }
                self.state.buffers.insert(ep, buffer);
                self.ready();
            }
            SYSLOG_LOG if ep == EP_SYSLOG => {}
            0x8 | 0xc if ep == EP_IOREPORT => {}
            _ => log::warn!(
                "{}: an unknown message {msg:#x} to endpoint {ep:#x}",
                self.name
            ),
        }
    }

    /// The AP asks the coprocessor to crash (card #2860): it writes its
    /// crash log into the crash log's buffer and sends the crash message,
    /// the buffer's size in pages and its address, as Linux's
    /// `apple_rtkit_crashlog_rx` and m1n1's `handle_crashed` take it: the
    /// first message of the type after the buffer is the crash. Then it
    /// runs nothing until its CPU is stopped and started again. Mark D:
    /// what a firmware writes into its log is its own; ours is one line.
    fn crash(&mut self, request: u64) {
        let Some(buffer) = self.buffer(EP_CRASHLOG) else {
            log::warn!(
                "{}: the AP asks for a crash ({request:#x}) before the crash log has a buffer: no answer",
                self.name
            );
            return;
        };
        let line = format!("{}: crashed at the AP's request ({request:#x})", self.label);
        let log = crash_log(&line, buffer.size as usize);
        if !(self.dma)(buffer.iova, &log) {
            log::warn!("{}: the crash log's buffer cannot take the log", self.name);
        }
        log::info!(
            "{}: crashes at the AP's request ({request:#x}); it runs nothing until its CPU starts again",
            self.name
        );
        self.state.phase = Phase::Crashed;
        self.state.epoch += 1;
        self.send(
            EP_CRASHLOG,
            with_kind(CRASHLOG_CRASH, ((buffer.size >> 12) << 44) | buffer.iova),
        );
    }

    /// Write `line` into the next entry of the system log and say so. An
    /// entry: 8 bytes, 24 of context, then the message.
    fn syslog(&mut self, line: &str) {
        let Some(buffer) = self.buffer(EP_SYSLOG) else {
            return;
        };
        let index = self.state.syslog_index % SYSLOG_ENTRIES;
        let entry_size = 0x20 + SYSLOG_MSG_SIZE;
        let mut entry = vec![0u8; entry_size as usize];
        let context = SYSLOG_CONTEXT.as_bytes();
        entry[8..8 + context.len()].copy_from_slice(context);
        let text = &line.as_bytes()[..line.len().min(SYSLOG_MSG_SIZE as usize - 1)];
        entry[0x20..0x20 + text.len()].copy_from_slice(text);
        if (index + 1) * entry_size > buffer.size
            || !(self.dma)(buffer.iova + index * entry_size, &entry)
        {
            log::warn!(
                "{}: the system log's buffer cannot take an entry",
                self.name
            );
            return;
        }
        self.state.syslog_index += 1;
        self.send(EP_SYSLOG, with_kind(SYSLOG_LOG, index));
    }

    pub fn save(&self) -> RtkitState {
        self.state.clone()
    }

    pub fn restore(&mut self, state: RtkitState) {
        self.state = state;
    }
}

/// A crash log of one `Cstr` section with `line`, no longer than `room`
/// bytes (the text is cut to fit).
pub fn crash_log(line: &str, room: usize) -> Vec<u8> {
    use crashlog::*;
    let fixed = HEADER_SIZE + SECTION_HEAD + 4 + 1 + SECTION_HEAD;
    let text = &line.as_bytes()[..line.len().min(room.saturating_sub(fixed))];
    // The section's size with its head, the id and the text's end, kept
    // a multiple of 4.
    let section = (SECTION_HEAD + 4 + text.len() + 1).next_multiple_of(4);
    let total = HEADER_SIZE + section + SECTION_HEAD;
    let mut log = vec![0u8; total];
    let word = |log: &mut Vec<u8>, at: usize, value: u32| {
        log[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    word(&mut log, 0, HEADER);
    word(&mut log, 8, total as u32);
    let at = HEADER_SIZE;
    word(&mut log, at, STR);
    word(&mut log, at + 12, section as u32);
    log[at + SECTION_HEAD + 4..at + SECTION_HEAD + 4 + text.len()].copy_from_slice(text);
    let end = at + section;
    word(&mut log, end, HEADER);
    word(&mut log, end + 12, SECTION_HEAD as u32);
    log
}

#[cfg(test)]
mod tests;
