//! The SEP's block of the Apple M1 (phase macos-m1): the first range of
//! `/arm-io/sep`, with the ASC mailbox at +0x8000 (`mailbox.rs`) and,
//! behind it, a model of the SEP as far as the open texts describe one
//! (card #2814, MC12g, EO2 of `DESIGN.md`): the boot conversation of its
//! boot ROM, the endpoint discovery, and a table of the endpoints that the
//! texts name. No SEP firmware runs (KX2), and the model has no service
//! yet: a message to a service gets a log line.
//!
//! **The decisions.** Q14 of `MC6-REPORT.md`, answered O1 by the operator
//! on 2026-12-17 (`DESIGN.md`, S5 "E5"): the mailbox and the answer to the
//! HMAC invalidation. Q1 of MC12f, answered O1 on 2026-12-19 (card #2814):
//! build the SEP model. Each answer below is one of KX1: what an open
//! driver also sends, answered from that driver's source.
//!
//! **Sources.** T1, the Asahi pages "SEP" and "ASC"; T2, m1n1 v1.9.9
//! (`src/sep.c`, `src/asc.c`, `proxyclient/m1n1/hw/sep.py`); T4, the Asahi
//! kernel's `drivers/soc/apple/sep.rs` and `mailbox.c`: the mailbox at
//! +0x8000 of the block, and the format of the first half of a message,
//! the endpoint in bits 7 to 0, a tag in bits 15 to 8, the type in bits
//! 23 to 16, a parameter in bits 31 to 24 and data in bits 63 to 32, with
//! 0xff the endpoint of the boot ROM. The trace of the 13.5 kernel on our
//! model (MC6g, card #2718): what the kernel accesses and what it sends.
//! Read for facts, nothing copied.
//!
//! **What the device does.**
//!
//! - The mailbox's registers of the AP's side, each accessible as words
//!   of 32 bits and as registers of 64 bits (E with m1n1 and Linux for the
//!   layout, T1, T2, T4; the words and bit 0 of the A2I control by the
//!   trace, MC6g F8, marks D and TR in `mailbox.rs`).
//! - The SEP takes a message in the write that sends it, since the kernel
//!   polls for its answer at once (MC6g).
//! - **The boot conversation (E: T2 `SEP.boot`, T4 `start` and its
//!   replies).** The model has three stages ([`Stage`]). In the boot ROM,
//!   [`ROM_GET_STATUS`] is answered with [`ROM_STATUS_OK`], and
//!   [`ROM_BOOT_TZ0`] with [`ROM_BOOT_TZ0_DONE`] and then
//!   [`ROM_BOOT_TZ0_DONE_2`]: the second stage. There the status is
//!   answered the same way. The data of the status is the stage
//!   ([`STATUS_ROM`], [`STATUS_TZ0`]; mark TR: the kernel reads it, and
//!   no text has it). In the second stage the model takes [`ROM_BOOT_IMG4`], whose
//!   data is the page of the firmware, and [`SHMEM_SET`] on
//!   [`SHMEM_ENDPOINT`], whose data is the page of the shared memory, in
//!   either order. The 13.5 kernel sends [`SHMEM_SET_13`] in its place
//!   (mark TR). When it has both it answers [`ROM_BOOT_IMG4_DONE`]:
//!   the third stage, the SEP's system.
//! - **The answer to the IMG4 is the model's own statement (mark D).** A
//!   SEP reads the firmware, checks its manifest and runs it (T1). The
//!   model reads neither page and runs nothing (KX2): it says that its
//!   system is up, which is true of the model and says nothing of the
//!   file (MC12f, Q1 O1, item 3). The operator's answer MQ6 = O1 allows
//!   this "firmware accepted" reply: the model may keep keys of its own
//!   per machine in the machine folder and serve them. No key is built
//!   yet, since the formats of key store requests are in no open text.
//! - **The discovery (E: T2 `_handle_ep_discovery`, T4
//!   `MSG_ADVERTISE_EP`).** After that answer the model sends one message
//!   on [`DISCOVERY_ENDPOINT`] for each endpoint of [`ENDPOINTS`] that has
//!   a four-character name: the type [`DISCOVERY_ADVERTISE`], the
//!   endpoint's number as the parameter, the name as the data, first
//!   character in the high byte.
//! - **The endpoints have started (T1: the message and its data; mark
//!   TR: its type and each endpoint's value, card #2852, stop S30).**
//!   After the message that the system is up the model sends, for each
//!   endpoint that it named, the message [`DISCOVERY_STARTED`] on
//!   [`DISCOVERY_ENDPOINT`] with the endpoint as the parameter and the
//!   endpoint's OOL buffer sizes in pages as the data ([`Endpoint::ool`],
//!   one of the four values that T1 gives). Without it the 13.5 kernel
//!   publishes no service of a SEP endpoint, its boot policy waits for
//!   the service of `pnon`, kernelmanagerd waits in the boot policy and
//!   never checks in, and the registry stays busy until watchdogd panics.
//!   The type was found by sweeps from the SEP's side (types 1 to 0xc,
//!   halves, each alone), the values by the checks that the kernel's
//!   xART and hibernation services make at their start.
//! - **The control endpoint says that the system is up (mark TR, card
//!   #2837, stop S24).** After the discovery the model sends one message
//!   that nobody asked for, on [`CONTROL_ENDPOINT`] with the type
//!   [`CONTROL_ALIVE`]. The 13.5 kernel sleeps after the answer to boot
//!   IMG4 until it has this message: it reads no register of the mailbox
//!   and sends nothing, and after 65 s it panics, because the SEP's
//!   system failed to boot. With the message its SEP manager logs that
//!   the system is alive. The type is in no text read (T1, T2, T4): it
//!   was found by sending the kernel each type from 0 to 0x13 on this
//!   endpoint from the SEP's side, one boot for the sweep and one for
//!   each of three types alone. The kernel logs every other type as a
//!   message that it did not ask for, except 0x11, which it answers with
//!   a control message of the type 0x12. The model sends neither. A
//!   public console log of a real T8103 has the same order: the answer to
//!   boot IMG4, the endpoints, then the manager's line that the system
//!   is alive.
//! - **The HMAC invalidation (mark TR).** A message to the boot ROM's
//!   endpoint of the type [`ROM_INVALIDATE_HMAC`] gets a reply
//!   from the same endpoint with the same tag, the type
//!   [`ROM_INVALIDATE_HMAC_DONE`], and 0 as its parameter and data. The
//!   request's type is in no text: it is what the 13.5 kernel sends at
//!   the last step of its lockdown, where it logs "SIO HMAC invalidation"
//!   (MC6g F2, F3). The reply's type is ours, an inference: each of the
//!   four request and reply pairs of the ROM that T2 names differs by
//!   100, and the kernel's own check accepted the value on a scratch
//!   mailbox (MC6g F5, F6). The reply is true of this machine: it has no
//!   hibernation image and no key of one.
//! - **The ping of the trusted accessory endpoint (T1: a trace with its
//!   meaning).** In the third stage a message of the type [`STAC_PING`]
//!   to the endpoint 0x18 comes back as it is.
//! - **Every other message** gets a log line with its endpoint and the
//!   endpoint's name of [`ENDPOINTS`], its type and the type's name where
//!   T1 or T2 gives one, its tag, parameter and data, and no reply (KX1,
//!   item 3; the SEP's protocol has no error answer in any text): the
//!   model does not guess what a SEP would say. That holds for a request
//!   of the boot conversation in a stage that no text shows it in.
//! - Replies that find I2A full wait in the device and follow as the
//!   guest reads.
//! - **The fill of the queues (TR).** In the boot conversation the 13.5
//!   kernel sets bit 0 of the I2A control and polls that control. It
//!   takes an answer only when the control has the count of the queue:
//!   without it the kernel reads no answer to its first get status and
//!   panics on the timeout (card #2814, stop S19, a trace). So the
//!   mailbox has the fill that the mailbox of every ASC has
//!   (`Mailbox::with_fill`, MC12c). The node's `compatible` names the
//!   same wrapper as theirs.
//! - **The four interrupts of the mailbox (D).** The node has four
//!   interrupts, and the model drives them as the mailbox's four in the
//!   order of every other ASC ([`Sep::set_irqs`]). No trace shows the
//!   kernel waiting for one: it polls at the HMAC invalidation and in
//!   the boot conversation.
//! - Every other offset of the block, the ASC's own registers among them,
//!   reads 0 and drops a write, and its first access is logged: the trace
//!   shows no access outside the mailbox.
//! - Snapshot and reset: the mailbox, the stage and the two pages, and the
//!   replies that wait, in one section. A reset puts the model back into
//!   its boot ROM.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use crate::apple::mailbox::{self, Mailbox, MailboxState, Message};
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the block: the first `reg` range of `/arm-io/sep` in the
/// tree of the J274 (MC6g, "The node in the filled tree").
pub const SIZE: u64 = 0x6_c000;
/// The mailbox in the block (T1, T2).
pub const MAILBOX: u64 = 0x8000;

/// The endpoint of the SEP's boot ROM (T1, T2, T4).
pub const ROM_ENDPOINT: u8 = 0xff;
/// The endpoint that takes the shared memory (T1 "Boot254", T2, T4).
pub const SHMEM_ENDPOINT: u8 = 0xfe;
/// The endpoint on which the SEP's system names its endpoints (T1, T2,
/// T4).
pub const DISCOVERY_ENDPOINT: u8 = 0xfd;

/// The requests of the boot ROM (T2 `BootRomMsg`, T4).
pub const ROM_GET_STATUS: u8 = 2;
pub const ROM_BOOT_TZ0: u8 = 5;
pub const ROM_BOOT_IMG4: u8 = 6;
/// The request of [`SHMEM_ENDPOINT`] (T2, T4).
pub const SHMEM_SET: u8 = 0x18;
/// The request that the 13.5 kernel sends [`SHMEM_ENDPOINT`] in the place
/// of [`SHMEM_SET`], right after boot IMG4 (mark TR, card #2814, stop
/// S21: a trace, the type is in no text). Its data has the form of a
/// page number, as that of [`SHMEM_SET`] has. The kernel then waits for
/// the answer to boot IMG4 and panics without it after 60 s, so the
/// model takes it as the shared memory message.
pub const SHMEM_SET_13: u8 = 0x14;
/// The replies of the boot ROM (T2 `BootRomStatus`, T4).
pub const ROM_STATUS_OK: u8 = 0x66;
pub const ROM_BOOT_TZ0_DONE: u8 = 0x69;
pub const ROM_BOOT_TZ0_DONE_2: u8 = 0xd2;
pub const ROM_BOOT_IMG4_DONE: u8 = 0x6a;
/// The data of [`ROM_STATUS_OK`]: the stage that the boot ROM is in (mark
/// TR, card #2814, stop S20). No text has them: T2 and T4 read the type
/// only. The 13.5 kernel reads the data and panics on a value it does
/// not expect. By boots with each value in turn, before boot TZ0 it
/// takes 1 of the 12 values tried (0 to 8, 0x10, 0x20, 0x40), and after
/// boot TZ0 it takes 2 of the 8 values tried (1 to 8).
pub const STATUS_ROM: u32 = 1;
pub const STATUS_TZ0: u32 = 2;
/// The control endpoint (T1's table).
pub const CONTROL_ENDPOINT: u8 = 0x00;
/// The type of the message with which the SEP's system says, unasked,
/// that it is up (mark TR, card #2837, stop S24: a sweep of the types 0
/// to 0x13 against the 13.5 kernel, in no text). Its tag, parameter and
/// data are 0: the sweep sent it so, and the kernel took it.
pub const CONTROL_ALIVE: u8 = 0xd;
/// The type with which the control endpoint answers a request that sets
/// an endpoint's lengths or pointers (T1: it "replies to incoming
/// requests with a message type of 0x1", and with the input parameters
/// on success, at least for the messages that set input or output
/// lengths or pointers). The answer keeps the request's tag and data and
/// has 0 as its parameter (mark TR, card #2852, stop S31: with the
/// request's parameter, the endpoint, the 13.5 kernel's service takes
/// the answer as a failure and panics at its start).
pub const CONTROL_ACK: u8 = 0x1;
/// The four requests of the 13.5 kernel on the control endpoint that set
/// up an endpoint's OOL buffers, in the order it sends them, one after
/// the answer to the other: the endpoint as the parameter, a page or a
/// length as the data (mark TR, card #2852, stop S31: a trace, the
/// types are in no text; T1 names such messages and four fits the two
/// lengths and two pointers of an input and an output buffer). The
/// kernel sends them for the three endpoints whose service has OOL
/// buffers and waits for each answer: without them the key store's
/// clients wait for the SEP.
pub const CONTROL_SETUP: [u8; 4] = [0x4, 0x2, 0x5, 0x3];
/// The type of a discovery message that names an endpoint (T2, T4).
pub const DISCOVERY_ADVERTISE: u8 = 0;
/// The type of the discovery message that says that an endpoint has
/// started, with its OOL buffer sizes as the data (T1: the message and
/// its data; the type is in no text, mark TR, card #2852, stop S30). It
/// was found by sending the kernel, for the boot policy's endpoint, each
/// type from 1 to 0xc, then halves of that range, then each type alone:
/// with type 1 the kernel publishes the endpoint's service, and with no
/// other.
pub const DISCOVERY_STARTED: u8 = 1;
/// The type of the request that the 13.5 kernel sends the ROM at its SIO
/// HMAC invalidation (MC6g F2: a trace, in no text).
pub const ROM_INVALIDATE_HMAC: u8 = 0x1b;
/// The type of our reply to it (mark TR: an inference, MC6g F6).
pub const ROM_INVALIDATE_HMAC_DONE: u8 = 0x7f;
/// The trusted accessory endpoint and its ping, which comes back as it
/// was sent (T1, "SEP Trusted Accessory notes").
pub const STAC_ENDPOINT: u8 = 0x18;
pub const STAC_PING: u8 = 0xf;

/// One endpoint that an open text names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub number: u8,
    /// What T1's table calls it.
    pub name: &'static str,
    /// The four characters the discovery names it by, where T1 gives
    /// them: the names its table has in lower case, which it takes from
    /// the tracer, and `xarm`, the name in the tracer's lines of the xART
    /// manager. `None`: T1 has a description and no such name, and the
    /// model does not make one up.
    pub fourcc: Option<[u8; 4]>,
    /// The messages the texts name, by type: for the log.
    pub messages: &'static [(u8, &'static str)],
    /// The data of the message [`DISCOVERY_STARTED`] for the endpoint:
    /// its OOL buffer sizes in pages, one of the four values that T1
    /// gives, or `None` for an endpoint that the discovery does not name.
    /// Which value an endpoint has is in no text (mark TR, card #2852,
    /// stop S30): the 13.5 kernel's services check theirs at their start,
    /// and the values are those that the boots took.
    pub ool: Option<u32>,
}

const fn endpoint(
    number: u8,
    name: &'static str,
    fourcc: Option<&'static [u8; 4]>,
    messages: &'static [(u8, &'static str)],
) -> Endpoint {
    Endpoint {
        number,
        name,
        fourcc: match fourcc {
            Some(name) => Some(*name),
            None => None,
        },
        messages,
        ool: match fourcc {
            Some(_) => Some(OOL_ONE),
            None => None,
        },
    }
}

/// The OOL buffer sizes of a named endpoint: 0x1010101, the value of T1
/// that each named endpoint but the two of the xART has.
pub const OOL_ONE: u32 = 0x0101_0101;
/// The OOL buffer sizes of the two xART endpoints: 0x2020202 of T1. With
/// [`OOL_ONE`] the kernel's xART service panics at its start because its
/// buffer is larger than the pages that the sizes allow, and with
/// 0x2020404 because it is smaller (stop S30, two boots).
pub const OOL_XART: u32 = 0x0202_0202;

const fn xart(endpoint: Endpoint) -> Endpoint {
    Endpoint {
        ool: Some(OOL_XART),
        ..endpoint
    }
}

/// The 15 endpoints of T1's table, in its order, with the messages that
/// T1 and T2 name for each. T1 marks most purposes as guesses. The types
/// of the xART manager are those of T1's "xART init flow" and "xART fetch
/// notes", which T1 calls incomplete: they name a message in the log and
/// the model answers none of them.
pub const ENDPOINTS: [Endpoint; 15] = [
    endpoint(
        CONTROL_ENDPOINT,
        "the control endpoint",
        None,
        &[
            (CONTROL_ACK, "the acknowledgement of a request"),
            (0x4, "the set up of an endpoint's buffers, first"),
            (0x2, "the set up of an endpoint's buffers, second"),
            (0x5, "the set up of an endpoint's buffers, third"),
            (0x3, "the set up of an endpoint's buffers, fourth"),
            (CONTROL_ALIVE, "the SEP's system is up"),
        ],
    ),
    endpoint(0x08, "secure biometrics", None, &[]),
    endpoint(0x0a, "the credential manager", None, &[]),
    endpoint(0x0c, "sse", Some(b"sse "), &[]),
    endpoint(0x0e, "HDCP", None, &[]),
    xart(endpoint(0x10, "xars, the xART setup", Some(b"xars"), &[])),
    endpoint(0x12, "the key store", None, &[]),
    xart(endpoint(
        0x13,
        "the xART manager",
        Some(b"xarm"),
        &[
            (0x0, "a fetch request"),
            (0x5, "the answer to a fetch: done"),
            (0x7, "the answer to a fetch: an error"),
            (0x13, "in the trace of the gigalocker's start"),
        ],
    )),
    endpoint(0x14, "hibe, hibernation", Some(b"hibe"), &[]),
    endpoint(0x15, "pnon, the boot policy", Some(b"pnon"), &[]),
    endpoint(0x17, "skdl, the kext deny list", Some(b"skdl"), &[]),
    endpoint(
        STAC_ENDPOINT,
        "stac, the trusted accessory",
        Some(b"stac"),
        &[(STAC_PING, "a ping")],
    ),
    endpoint(
        DISCOVERY_ENDPOINT,
        "the discovery",
        None,
        &[
            (DISCOVERY_ADVERTISE, "an endpoint is named"),
            (DISCOVERY_STARTED, "an endpoint has started"),
        ],
    ),
    endpoint(
        SHMEM_ENDPOINT,
        "the shared memory of the boot",
        None,
        &[
            (SHMEM_SET, "set the shared memory"),
            (
                SHMEM_SET_13,
                "set the shared memory, as the 13.5 kernel does",
            ),
        ],
    ),
    endpoint(
        ROM_ENDPOINT,
        "the boot ROM",
        None,
        &[
            (ROM_GET_STATUS, "get status"),
            (ROM_BOOT_TZ0, "boot TZ0"),
            (ROM_BOOT_IMG4, "boot IMG4"),
            (16, "get random"),
            (ROM_INVALIDATE_HMAC, "invalidate the HMAC"),
        ],
    ),
];

/// The endpoint `number` of [`ENDPOINTS`].
pub fn endpoint_of(number: u8) -> Option<&'static Endpoint> {
    ENDPOINTS.iter().find(|e| e.number == number)
}

/// How the log names a message: the endpoint's name and the type's, each
/// "in no text" where the table has none.
pub fn describe(message: SepMessage) -> String {
    let Some(endpoint) = endpoint_of(message.endpoint) else {
        return "an endpoint that no text names".to_string();
    };
    match endpoint.messages.iter().find(|m| m.0 == message.kind) {
        Some((_, what)) => format!("{}: {what}", endpoint.name),
        None => format!("{}: a type that no text names", endpoint.name),
    }
}

/// The first half of a SEP message in the format of T2 and T4.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SepMessage {
    pub endpoint: u8,
    pub tag: u8,
    pub kind: u8,
    pub param: u8,
    pub data: u32,
}

impl SepMessage {
    pub fn decode(msg0: u64) -> Self {
        Self {
            endpoint: msg0 as u8,
            tag: (msg0 >> 8) as u8,
            kind: (msg0 >> 16) as u8,
            param: (msg0 >> 24) as u8,
            data: (msg0 >> 32) as u32,
        }
    }

    pub fn encode(self) -> u64 {
        u64::from(self.endpoint)
            | u64::from(self.tag) << 8
            | u64::from(self.kind) << 16
            | u64::from(self.param) << 24
            | u64::from(self.data) << 32
    }
}

/// Where the model is in its boot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Stage {
    /// The boot ROM, as at a reset.
    #[default]
    Rom,
    /// After boot TZ0: the ROM's second stage, which takes the firmware.
    Tz0,
    /// After boot IMG4 and the shared memory: the SEP's system.
    System,
}

/// The state of the boot conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Boot {
    pub stage: Stage,
    /// The data of boot IMG4: the firmware's address in pages of 4096
    /// bytes, as the AP's DART maps it (T2, T4).
    pub firmware: Option<u32>,
    /// The data of the shared memory message, the same way.
    pub shared_memory: Option<u32>,
}

/// The messages that name the endpoints (T2, T4): one for each endpoint
/// of [`ENDPOINTS`] with a four-character name.
pub fn discovery() -> Vec<SepMessage> {
    ENDPOINTS
        .iter()
        .filter_map(|e| {
            Some(SepMessage {
                endpoint: DISCOVERY_ENDPOINT,
                tag: 0,
                kind: DISCOVERY_ADVERTISE,
                param: e.number,
                data: u32::from_be_bytes(e.fourcc?),
            })
        })
        .collect()
}

/// What the model says to `message` in the state `boot`, which it moves
/// on: the replies in their order, or `None` for a message it has no
/// answer to.
pub fn answer(boot: &mut Boot, message: SepMessage) -> Option<Vec<SepMessage>> {
    let rom = |kind| SepMessage {
        endpoint: ROM_ENDPOINT,
        tag: message.tag,
        kind,
        param: 0,
        data: 0,
    };
    match (message.endpoint, message.kind, boot.stage) {
        (ROM_ENDPOINT, ROM_INVALIDATE_HMAC, _) => Some(vec![rom(ROM_INVALIDATE_HMAC_DONE)]),
        (ROM_ENDPOINT, ROM_GET_STATUS, Stage::Rom) => Some(vec![SepMessage {
            data: STATUS_ROM,
            ..rom(ROM_STATUS_OK)
        }]),
        (ROM_ENDPOINT, ROM_GET_STATUS, Stage::Tz0) => Some(vec![SepMessage {
            data: STATUS_TZ0,
            ..rom(ROM_STATUS_OK)
        }]),
        (ROM_ENDPOINT, ROM_BOOT_TZ0, Stage::Rom) => {
            boot.stage = Stage::Tz0;
            Some(vec![rom(ROM_BOOT_TZ0_DONE), rom(ROM_BOOT_TZ0_DONE_2)])
        }
        (ROM_ENDPOINT, ROM_BOOT_IMG4, Stage::Tz0) if boot.firmware.is_none() => {
            boot.firmware = Some(message.data);
            Some(system(boot, message.tag))
        }
        (SHMEM_ENDPOINT, SHMEM_SET | SHMEM_SET_13, Stage::Tz0) if boot.shared_memory.is_none() => {
            boot.shared_memory = Some(message.data);
            Some(system(boot, message.tag))
        }
        (STAC_ENDPOINT, STAC_PING, Stage::System) => Some(vec![message]),
        (CONTROL_ENDPOINT, kind, Stage::System) if CONTROL_SETUP.contains(&kind) => {
            Some(vec![SepMessage {
                kind: CONTROL_ACK,
                param: 0,
                ..message
            }])
        }
        _ => None,
    }
}

/// The messages that say that each named endpoint has started (stop
/// S30), in the order of [`ENDPOINTS`]: the endpoint's number as the
/// parameter, as in [`discovery`], and its OOL buffer sizes as the data.
pub fn started() -> Vec<SepMessage> {
    ENDPOINTS
        .iter()
        .filter_map(|e| {
            Some(SepMessage {
                endpoint: DISCOVERY_ENDPOINT,
                tag: 0,
                kind: DISCOVERY_STARTED,
                param: e.number,
                data: e.ool?,
            })
        })
        .collect()
}

/// The message with which the SEP's system says that it is up (stop
/// S24).
pub fn alive() -> SepMessage {
    SepMessage {
        endpoint: CONTROL_ENDPOINT,
        tag: 0,
        kind: CONTROL_ALIVE,
        param: 0,
        data: 0,
    }
}

/// The step into the SEP's system, once the model has the firmware's page
/// and the shared memory's: the answer to boot IMG4, then the discovery,
/// then the message that the system is up, then the messages that the
/// endpoints have started (the order of the boot that passed stop S30).
/// With one of the two pages it says nothing yet.
fn system(boot: &mut Boot, tag: u8) -> Vec<SepMessage> {
    if boot.firmware.is_none() || boot.shared_memory.is_none() {
        return Vec::new();
    }
    boot.stage = Stage::System;
    let mut replies = vec![SepMessage {
        endpoint: ROM_ENDPOINT,
        tag,
        kind: ROM_BOOT_IMG4_DONE,
        param: 0,
        data: 0,
    }];
    replies.extend(discovery());
    replies.push(alive());
    replies.extend(started());
    replies
}

/// The words of the mailbox that the AP's side has: the two controls, the
/// send of A2I and the receive of I2A.
fn ap_register(offset: u64) -> bool {
    matches!(offset, mailbox::A2I_CONTROL | mailbox::I2A_CONTROL)
        || [
            mailbox::A2I_SEND0,
            mailbox::A2I_SEND1,
            mailbox::I2A_RECV0,
            mailbox::I2A_RECV1,
        ]
        .contains(&(offset & !4))
}

/// The most replies that wait in the device for room in I2A: more than
/// one boot's discovery. A guest that reads nothing loses what comes
/// after them.
pub const WAITING: usize = 64;

#[derive(serde::Serialize, serde::Deserialize)]
struct State {
    mailbox: MailboxState,
    /// Absent in a snapshot from before card #2814: the boot ROM, with
    /// nothing waiting.
    #[serde(default)]
    boot: Boot,
    #[serde(default)]
    waiting: VecDeque<SepMessage>,
}

/// The SEP's block.
pub struct Sep {
    mailbox: Mailbox,
    boot: Boot,
    /// The replies that found I2A full, oldest first.
    waiting: VecDeque<SepMessage>,
    /// The offsets outside the mailbox's registers that were accessed:
    /// each is logged once.
    unknown: BTreeSet<u64>,
    /// The messages that got a reply and those that got none, for the
    /// tests and the log.
    answered: u64,
    unanswered: u64,
    /// The last message that got no reply, as the log line names it.
    last_unanswered: Option<SepMessage>,
    id: String,
}

impl Sep {
    /// The block, with the key `id` for its snapshot section.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            mailbox: Mailbox::new().with_fill(),
            boot: Boot::default(),
            waiting: VecDeque::new(),
            unknown: BTreeSet::new(),
            answered: 0,
            unanswered: 0,
            last_unanswered: None,
            id: id.into(),
        }
    }

    /// Wire the mailbox's four interrupts, in the order of the node's
    /// `interrupts` (mark D, the module's text).
    pub fn set_irqs(&mut self, irqs: [Arc<dyn IrqLine>; 4]) {
        self.mailbox.set_irqs(irqs);
    }

    /// How many messages of the AP got an answer, and how many got none.
    pub fn counts(&self) -> (u64, u64) {
        (self.answered, self.unanswered)
    }

    /// The last message of the AP that got a log line and no reply.
    pub fn last_unanswered(&self) -> Option<SepMessage> {
        self.last_unanswered
    }

    /// Where the model is in its boot.
    pub fn boot(&self) -> Boot {
        self.boot
    }

    /// Move the replies that wait into I2A, as far as it has room.
    fn flush(&mut self) {
        while self.mailbox.i2a_room() {
            let Some(reply) = self.waiting.pop_front() else {
                break;
            };
            self.mailbox.iop_send(Message {
                msg0: reply.encode(),
                msg1: 0,
            });
        }
    }

    /// The SEP's side: it takes what A2I holds and answers into I2A.
    fn pump(&mut self) {
        while let Some(Message { msg0, msg1 }) = self.mailbox.iop_receive() {
            let message = SepMessage::decode(msg0);
            let SepMessage {
                endpoint,
                tag,
                kind,
                param,
                data,
            } = message;
            let what = describe(message);
            let before = self.boot.stage;
            let Some(replies) = answer(&mut self.boot, message) else {
                self.unanswered += 1;
                self.last_unanswered = Some(message);
                log::info!(
                    "{}: a message with no answer of ours ({what}; the stage is {before:?}): \
                     endpoint {endpoint:#x}, tag {tag:#x}, type {kind:#x}, parameter \
                     {param:#x}, data {data:#x}, second half {msg1:#x}",
                    self.id
                );
                continue;
            };
            self.answered += 1;
            let up = replies.contains(&alive());
            let kinds: Vec<String> = replies
                .iter()
                .filter(|r| r.endpoint != DISCOVERY_ENDPOINT && **r != alive())
                .map(|r| format!("{:#x}", r.kind))
                .collect();
            let on_discovery = |kind| {
                replies
                    .iter()
                    .filter(|r| r.endpoint == DISCOVERY_ENDPOINT && r.kind == kind)
                    .count()
            };
            let (named, started) = (
                on_discovery(DISCOVERY_ADVERTISE),
                on_discovery(DISCOVERY_STARTED),
            );
            log::info!(
                "{}: {what} (endpoint {endpoint:#x}, tag {tag:#x}, type {kind:#x}, parameter \
                 {param:#x}, data {data:#x}; the stage is {before:?}): {}{}",
                self.id,
                if kinds.is_empty() {
                    "taken, no reply yet".to_string()
                } else {
                    format!("answered with the type {}", kinds.join(" and "))
                },
                if named == 0 {
                    String::new()
                } else {
                    format!(
                        ", then {named} endpoints named on {DISCOVERY_ENDPOINT:#x}{}",
                        if up {
                            ", then the control endpoint says that the system is up"
                        } else {
                            ""
                        }
                    ) + &if started == 0 {
                        String::new()
                    } else {
                        format!(", then {started} endpoints have started")
                    }
                }
            );
            if self.boot.stage != before {
                log::info!(
                    "{}: the stage is {:?} now (the firmware's page {:x?}, the shared \
                     memory's page {:x?}; the model reads neither, KX2)",
                    self.id,
                    self.boot.stage,
                    self.boot.firmware,
                    self.boot.shared_memory
                );
            }
            for reply in replies {
                if self.waiting.len() < WAITING {
                    self.waiting.push_back(reply);
                } else {
                    log::warn!(
                        "{}: {WAITING} replies wait for the guest to read I2A, a reply is lost",
                        self.id
                    );
                }
            }
            self.flush();
        }
    }

    fn unknown(&mut self, offset: u64, write: bool) {
        if self.unknown.insert(offset) {
            log::info!(
                "{}: the guest {} offset {offset:#x} of the block, which the device does not \
                 have",
                self.id,
                if write { "writes" } else { "reads" }
            );
        }
    }

    /// The 32-bit word at the aligned `offset` of the block.
    fn read_word(&mut self, offset: u64) -> u32 {
        match offset.checked_sub(MAILBOX) {
            Some(register) if ap_register(register) => {
                let word = self.mailbox.read_word(register);
                log::debug!("{}: read of +{offset:#x}: {word:#x}", self.id);
                // A read that took a message off I2A makes room.
                self.flush();
                word
            }
            _ => {
                self.unknown(offset, false);
                0
            }
        }
    }

    fn write_word(&mut self, offset: u64, value: u32) {
        match offset.checked_sub(MAILBOX) {
            Some(register) if ap_register(register) => {
                log::debug!("{}: write of +{offset:#x}: {value:#x}", self.id);
                self.mailbox.write_word(register, value);
                self.pump();
            }
            _ => self.unknown(offset, true),
        }
    }
}

/// An access is to the 32-bit words that hold its bytes, low first: one
/// of 8 bytes is two words. A write of fewer than 4 bytes is dropped: no
/// trace shows one, and a word of the mailbox has no stored value to
/// merge it into.
impl BusDevice for Sep {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let first = offset & !3;
        let last = (offset + data.len().max(1) as u64 - 1) & !3;
        let mut bytes = Vec::with_capacity((last - first + 4) as usize);
        let mut word = first;
        while word <= last {
            bytes.extend(self.read_word(word).to_le_bytes());
            word += 4;
        }
        let skip = (offset - first) as usize;
        data.copy_from_slice(&bytes[skip..skip + data.len()]);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if !offset.is_multiple_of(4) || !data.len().is_multiple_of(4) || data.is_empty() {
            self.unknown(offset, true);
            return;
        }
        let (words, _) = data.as_chunks::<4>();
        for (index, word) in words.iter().enumerate() {
            self.write_word(offset + 4 * index as u64, u32::from_le_bytes(*word));
        }
    }
}

/// Both queues empty and the control's bit clear, as at the start of the
/// machine, and the model in its boot ROM.
impl Resettable for Sep {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.mailbox.clear();
        self.boot = Boot::default();
        self.waiting.clear();
        Ok(())
    }
}

impl Snapshot for Sep {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(
            &self.id,
            &State {
                mailbox: self.mailbox.save(),
                boot: self.boot,
                waiting: self.waiting.clone(),
            },
        )
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = super::load_json(&self.id, state)?;
        self.mailbox.restore(state.mailbox);
        self.boot = state.boot;
        self.waiting = state.waiting;
        self.waiting.truncate(WAITING);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
