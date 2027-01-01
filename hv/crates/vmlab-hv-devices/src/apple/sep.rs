//! The SEP's block of the Apple M1 (phase macos-m1): the first range of
//! `/arm-io/sep`, with the ASC mailbox at +0x8000 (`mailbox.rs`) and,
//! behind it, a model of the SEP as far as the open texts describe one
//! (card #2814, MC12g, EO2 of `DESIGN.md`): the boot conversation of its
//! boot ROM, the endpoint discovery, and a table of the endpoints that the
//! texts name. No SEP firmware runs (KX2). Card #2907 (MC12q) makes it
//! answer as the real SEP does in the trace of MC12h (a boot of 13.7.8 on
//! a real M1 under the m1n1 hypervisor): the order and the types of the
//! boot conversation and the discovery, and an answer of the trace's type
//! to each request of the services. The answers carry structure only (the
//! types, the tags, the key store's sequences and statuses): the trace has
//! no data word (Q35 = O2), and no value of it is in this file.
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
//! T5, "Demystifying the Secure Enclave Processor" (Mandt, Solnik and Wang,
//! Black Hat USA 2016), the control endpoint's opcodes. Read for facts,
//! nothing copied.
//!
//! **Not a source any more** (the operator's answer to question 34, card
//! #3021): the SEP driver of the Linux fork `aurora-silicon/linux`. Card #2962
//! took the messages of the sleep and the shutdown from it. They stay, and
//! what proves them are our own boots, and for the flush the trace of a real
//! SEP (card #3037), where there is a proof: each constant below says which
//! part no boot of ours has shown.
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
//!   [`ROM_BOOT_TZ0`] with [`ROM_BOOT_TZ0_DONE`]: the second stage. There
//!   the first status is answered with [`ROM_BOOT_TZ0_DONE_2`], tag 0, and
//!   then the status, as the real SEP does (MC12h items 3 and 4); a later
//!   one with the status alone. The data of the status is the stage
//!   ([`STATUS_ROM`], [`STATUS_TZ0`]; mark TR: the kernel reads it, and
//!   no text has it). In the second stage the model takes [`ROM_BOOT_IMG4`], whose
//!   data is the page of the firmware, and [`SHMEM_SET`] on
//!   [`SHMEM_ENDPOINT`], whose data is the page of the shared memory, in
//!   either order. The 13.5 kernel sends [`SHMEM_SET_13`] in its place
//!   (mark TR), the 13.7.8 kernel [`SHMEM_SET_1378`] (MC12h item 5). When it has both it answers [`ROM_BOOT_IMG4_DONE`]:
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
//!   `MSG_ADVERTISE_EP`; the order and the names, MC12h T2).** After that
//!   answer the model names the endpoints of [`FIRST_WAVE`] on
//!   [`DISCOVERY_ENDPOINT`], each with the type [`DISCOVERY_ADVERTISE`],
//!   the endpoint's number as the parameter, the name as the data, first
//!   character in the high byte, at once followed by the message that it
//!   has started. Then the xART manager's [`XARM_START`], the control
//!   endpoint's [`CONTROL_ALIVE`] and [`CONTROL_ALIVE_2`], then the
//!   [`SECOND_WAVE`] the same way. The real SEP names the second wave
//!   among the messages of its xART fetch, whose content the trace does
//!   not have (MC12h K2, K7); the model has no fetch and names it at once.
//! - **The endpoints have started (T1: the message and its data; mark
//!   TR: its type, card #2852, stop S30; each endpoint's value, MC12h).**
//!   The message [`DISCOVERY_STARTED`] on [`DISCOVERY_ENDPOINT`] with the
//!   endpoint as the parameter and the endpoint's OOL buffer sizes in
//!   pages as the data ([`Endpoint::ool`]). Without it the 13.5 kernel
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
//!   to the endpoint 0x18 comes back as it is, and so does
//!   [`STAC_REQUEST_0B`] (MC12h T5).
//! - **The services (MC12h T3 to T11, items 8 to 19).** In the third
//!   stage: the control endpoint answers [`CONTROL_REQUEST_14`] and the
//!   four set-up requests with [`CONTROL_ACK`], and says
//!   [`CONTROL_FIRST_SET_UP`] once, before the answer to the first set-up's
//!   last request; HDCP answers its first request with the type 0 and the
//!   others with 0x8, tag 0; secure biometrics answers each of its 29 types with its own, after
//!   one message of the type 0 at the first; the credential manager and
//!   the boot policy answer by the type (the credential manager in the
//!   trace's order of the answers to each type, [`CREDENTIAL_ORDER`], card
//!   #2913; [`credential_answer`],
//!   [`boot_policy_answer`]); the key store answers in its own layout
//!   ([`key_store_status`]). Where the trace has more than one answer to a
//!   type, the model gives the one that most of them were (mark D: the
//!   choice is in the request's data). Every answer keeps the request's
//!   tag, but HDCP's, and has 0 as its data. The kext deny list returns
//!   its 0x1 and 0x6 as they are, as the real SEP does (MC12h T7). Card
//!   #2907 left that answer out because boots e1 and i1 of 13.5 panicked
//!   with the IOKit busy timeout at about 110 s; card #2913 found that
//!   timeout on a boot without the answer too (r5, under load), and with
//!   the answer three boots of 13.5 (e1 to e3) and three of 13.7.8 (x2,
//!   x2b, x2c) reached the agent. Not modelled: the xART manager's fetch,
//!   which the SEP leads with data the trace does not have (MC12h K2), and
//!   the six messages that the key store sends by itself.
//! - **A key store command that no text and no trace has (mark D, card
//!   #3021).** It fails with [`SKS_FAILED`], and one warning names its number
//!   the first time it comes. The real SEP answered each of the 104 requests
//!   of MC12h, and without an answer the kernel panics about 100 s later. The
//!   model has not done what was asked, so "failed" is true of it.
//! - **The key bags of a user (TR and D, card #3678).** A 27.3.1 guest makes
//!   a bag at the first login of a user and unlocks it at the next ones, and
//!   the model does that for it, with keys of its own ([`key_bags`]) and a
//!   state that the machine keeps in a file ([`Sep::set_key_bags`]). Without
//!   that file, and for a guest whose head checksum is not the one that the
//!   model can make, which 13.5 is, each of these commands has the answer of
//!   [`key_store_status`]. No bag is in a snapshot: a restored guest finds
//!   none loaded, and its user logs in again. What the SEP gives for the
//!   state of a session (0x19) comes from a file of the user (card #3694,
//!   [`vmlab_hv_proto::sep_session`]), and without it that request fails.
//!   The keys of the guest's keychain are wrapped with a key of such a bag
//!   (0x08) and come back from it (0x45), a class that needs the unlocked
//!   user only after the password (card #3704).
//! - **The contexts of the credential manager (TR and D, card #3759).** A
//!   27.3.1 guest asks for the user with a context, and the model reads its
//!   requests in the buffers of that endpoint ([`credentials`]). A context
//!   says that the user is there only after the right password has opened the
//!   user's key bag. 13.5 has the answers of the list above.
//! - **The buffers of the key store (TR, card #3037; card #3044).** The four
//!   set-up requests of the endpoint give its input and its output buffer, and
//!   the model reads each request there ([`Sep::set_memory`], `key_store.rs`).
//!   A request that cannot be read, or that names more than it has, fails
//!   with [`SKS_FAILED`], and one warning gives the command and the reason. A
//!   guest that set no buffer up, which is one in a snapshot from before this
//!   card, gets the answers without output. So does every other guest: the
//!   13.5 kernel checks what an output holds, and refuses one that the model
//!   can make today (the head check of card #3044, `key_store.rs`).
//! - **The state of the data protection (TR, card #3593).** The setup of a
//!   fresh 27.3.1 asks for it with the command 0x47. The model has no such
//!   protection and answers that it does not support it
//!   ([`key_store::UNSUPPORTED`]). It asks for an owner of the machine in the
//!   same way, and the model has none ([`key_store::NOT_THERE`]).
//! - **The sleep and the shutdown (T5, our boots; card #2962).** The control
//!   endpoint answers [`CONTROL_SLEEP`], and the next message, whatever it
//!   holds, wakes the SEP, which says [`WAKE`]. Asleep it gates its own power domain
//!   ([`Sep::set_power_hook`]), which the kernel waits for (stop G142). The xART control endpoint
//!   answers the two requests of a shutdown, [`XARS_UNMOUNT`] and
//!   [`XARS_FLUSH`]. The model keeps no xART state, so its "done" is true:
//!   nothing is left to write.
//! - **Every other message** gets a log line with its endpoint and the
//!   endpoint's name of [`ENDPOINTS`], its type and the type's name where
//!   T1 or T2 gives one, its tag, parameter and data, and no reply (KX1,
//!   item 3; no text has an error answer for another endpoint): the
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

pub mod credentials;
#[cfg(test)]
mod fuzzing;
pub mod key_bags;
pub mod key_store;

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use crate::apple::mailbox::{self, Mailbox, MailboxState, Message};
use crate::apple::pmgr::PowerHook;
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
/// The same request as the 13.7.8 kernel sends it to the real SEP (mark
/// TR, card #2907: the trace of MC12h, T1 and item 5 of its list).
pub const SHMEM_SET_1378: u8 = 0x1c;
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
/// In this order they carry the byte length of the input, its first page of
/// 4 KiB, the byte length of the output and its first page (TR, card #3037).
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

/// The control endpoint's second message after the system is up, unasked,
/// right after [`CONTROL_ALIVE`], with tag, parameter and data 0 (mark TR,
/// card #2907: the trace of MC12h, T3 and item 7; in no text).
pub const CONTROL_ALIVE_2: u8 = 0x29;
/// The control endpoint's request that the AP sends once, before the first
/// set-up, with parameter and data 0 (mark TR, card #2907: MC12h T3, item
/// 8). The real SEP answers it with [`CONTROL_ACK`] with the same tag and
/// parameter 0, and a small word as the data whose meaning no text gives;
/// the model's data is 0 (mark D).
pub const CONTROL_REQUEST_14: u8 = 0x14;
/// The AP's request for random bits (mark TR, card #3260, stop G1513: a
/// trace of our model, in no text). The kernel of 27.3.1 sends it with
/// parameter and data 0 and panics after about 16 s without an answer. The
/// model answers [`CONTROL_ACK`] with the request's tag and 32 random bits of
/// the host as the data, the form of the boot ROM's "get random" (T2). The
/// kernel takes that, and asks 12 times in a boot. The trace of 13.7.8
/// (MC12h) does not have it.
pub const CONTROL_RANDOM: u8 = 0x36;
/// The AP's request that the SEP sleeps, at a system sleep (T5 names the
/// opcode 12 "Sleep the SEP"; mark TR, card #2962, stop G120: a trace of
/// boots). The answer is [`CONTROL_ACK`] with the request's tag, and parameter
/// and data 0: with it the 13.5 kernel goes to sleep (c2962b1), and without it
/// it panics 15 s after the request.
pub const CONTROL_SLEEP: u8 = 0xc;
/// The parameters of [`CONTROL_SLEEP`]. The 13.5 kernel sends 2 at a system
/// sleep and 4 at a power-off (mark TR, card #2962, stops G120 and G144: a
/// trace of boots) and panics 15 s later without an answer. No boot of ours
/// has shown 3.
pub const SLEEP_KINDS: [u8; 3] = [2, 3, 4];
/// What the SEP says, unasked, when the first message after its sleep wakes
/// it, in this order. That message only rings, and nothing answers it. The
/// 13.5 kernel goes on after it (card #3095, boots c3095a2 and c3095a3).
pub const WAKE: [u8; 2] = [CONTROL_ALIVE, CONTROL_FIRST_SET_UP];
/// The control endpoint's message that comes once, unasked, between the
/// last request of the first set-up and its answer, with tag, parameter
/// and data 0 (mark TR, card #2907: MC12h T3).
pub const CONTROL_FIRST_SET_UP: u8 = 0x10;
/// The xART manager's endpoint, and the message with which the SEP starts
/// its conversation, unasked, right after the first wave of the discovery,
/// with tag 2, parameter and data 0 (mark TR, card #2907: MC12h T6, item
/// 12). The rest of that conversation the SEP leads with data that the
/// trace does not have (MC12h K2, K7): the model sends this one message.
pub const XARM_ENDPOINT: u8 = 0x13;
pub const XARM_START: u8 = 0x0e;
pub const XARM_START_TAG: u8 = 2;
/// The xART control endpoint, and the two requests that the AP sends it at
/// a shutdown, one after the answer to the other: the storage is about to
/// unmount, then a flush of the cached state. The answer has the request's
/// tag and [`XARS_DONE`] as its type, and parameter and data 0. The first is
/// proven by our boots (mark TR, card #2962, stop G141): with the answer the
/// 13.5 kernel powers off, and without it it panics about 90 s later. The
/// second is proven by the trace of a real SEP at two ordered shutdowns of
/// 13.7.8 (mark TR, card #3037, section 7): it comes with the parameter 1 and
/// gets this answer. The model does not look at the parameter. No boot of ours
/// has sent it.
pub const XARS_ENDPOINT: u8 = 0x10;
pub const XARS_UNMOUNT: u8 = 0x0d;
pub const XARS_FLUSH: u8 = 0x0c;
pub const XARS_DONE: u8 = 0x00;
/// The trusted accessory endpoint's request that the real SEP answers with
/// its own type, after its xART fetch (MC12h T5, item 11). The model has
/// no fetch and answers at once (mark D).
pub const STAC_REQUEST_0B: u8 = 0x0b;

/// The endpoints of the services (MC12h, R2): HDCP, secure biometrics, the
/// credential manager, the boot policy, the kext deny list and the key
/// store.
pub const HDCP_ENDPOINT: u8 = 0x0e;
pub const SBIO_ENDPOINT: u8 = 0x08;
pub const SCRD_ENDPOINT: u8 = 0x0a;
pub const PNON_ENDPOINT: u8 = 0x15;
pub const SKDL_ENDPOINT: u8 = 0x17;
pub const SKS_ENDPOINT: u8 = 0x12;

/// The status with which the key store says that a command failed (MC12h T9:
/// the real SEP's answer to 0x0a).
pub const SKS_FAILED: u8 = 0xff;

/// The key store's command that the 13.5 kernel sends 1 s after the request
/// for a shutdown (mark TR, card #2962, stop G143: a trace of boots, in no
/// text that was found), and also many times in the session of a user (card
/// #3021). Without an answer the power-off waits for the key store's driver
/// until the kernel panics.
pub const SKS_SHUTDOWN: u8 = 0x1b;

/// The key store's command that the 13.5 kernel sends when a password of an
/// account is set (mark TR, card #3002, stop G372: a trace of boots, in no
/// text that was found). Its answer has an output in the shared buffers, and
/// the model keeps no keys to make one from. So the command fails (mark D),
/// which `opendirectoryd` takes as an error. Without an answer the caller
/// waits for ever.
pub const SKS_PASSWORD: u8 = 0x42;

/// The key store's commands that the 13.5 kernel sends when the setup of a
/// fresh system authorizes itself after the choice of the language (mark TR,
/// card #3002, stop G369: a trace of a boot, in no text that was found).
/// The model has no keys to serve them with, so they fail as
/// [`SKS_PASSWORD`] does (mark D). Without an answer the kernel's SEP driver
/// panics on its timeout.
pub const SKS_SETUP: [u8; 5] = [0x01, 0x18, 0x21, 0x23, 0x24];

/// The key store's commands that the 13.5 kernel sends when a user logs in
/// at the login window: 0x08 after the password was taken, and in the
/// session 0x27, in both of two boots, and 0x06, in one of them (mark TR,
/// card #3002, stop G380: a trace of boots, in no text that was found). They
/// fail as [`SKS_SETUP`] does, for the same reason (mark D). Without an
/// answer to 0x08 the kernel panics about 100 s later.
pub const SKS_LOGIN: [u8; 3] = [0x06, 0x08, 0x27];

/// The kext deny list's two requests, which the real SEP returns as they
/// are (MC12h T7, item 15; card #2913).
pub const SKDL_REQUESTS: [u8; 2] = [0x01, 0x06];

/// The first wave of the discovery, in its order (MC12h T2, item 6): the
/// real SEP names these right after the answer to boot IMG4.
pub const FIRST_WAVE: [u8; 7] = [
    0x14,
    STAC_ENDPOINT,
    CONTROL_ENDPOINT,
    XARS_ENDPOINT,
    XARM_ENDPOINT,
    PNON_ENDPOINT,
    HDCP_ENDPOINT,
];
/// The second wave, in its order (MC12h T2, item 13). The real SEP names
/// these among the messages of its xART fetch, the last one later still;
/// the model has no fetch (MC12h K2) and names them right after the
/// control endpoint's two messages (mark D).
pub const SECOND_WAVE: [u8; 5] = [
    SBIO_ENDPOINT,
    SKDL_ENDPOINT,
    0x0c,
    SCRD_ENDPOINT,
    SKS_ENDPOINT,
];

/// One endpoint that an open text or the trace of MC12h names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub number: u8,
    /// What T1's table calls it.
    pub name: &'static str,
    /// The four characters the discovery names it by: those that the real
    /// SEP announces in the trace of MC12h (R2), twelve endpoints, the
    /// same characters as T1's table for the seven that it names.
    pub fourcc: Option<[u8; 4]>,
    /// The messages the texts and the trace name, by type: for the log.
    pub messages: &'static [(u8, &'static str)],
    /// The data of the message [`DISCOVERY_STARTED`] for the endpoint:
    /// its OOL buffer sizes in pages, or `None` for an endpoint that the
    /// discovery does not name. Each is the real SEP's in the trace of
    /// MC12h (card #2907): [`OOL_ONE`] and [`OOL_XART`], two of T1's four
    /// values, for nine endpoints, 0 for the control endpoint, and two
    /// sizes that T1 does not list for the key store and the boot policy.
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
/// that most named endpoints have.
pub const OOL_ONE: u32 = 0x0101_0101;
/// The OOL buffer sizes of the two xART endpoints and of the trusted
/// accessory: 0x2020202 of T1. With [`OOL_ONE`] the kernel's xART service
/// panics at its start because its buffer is larger than the pages that
/// the sizes allow, and with 0x2020404 because it is smaller (stop S30,
/// two boots). The trusted accessory has it in the trace of MC12h.
pub const OOL_XART: u32 = 0x0202_0202;
/// The sizes of the key store in the trace of MC12h: 2, 1, 2 and 1 pages.
pub const OOL_SKS: u32 = 0x0201_0201;
/// The sizes of the boot policy in the trace of MC12h: 5, 5, 7 and 7 pages.
pub const OOL_PNON: u32 = 0x0505_0707;

const fn ool(endpoint: Endpoint, sizes: u32) -> Endpoint {
    Endpoint {
        ool: Some(sizes),
        ..endpoint
    }
}

/// The 15 endpoints of T1's table, in its order, with the messages that
/// T1, T2 and the trace of MC12h name for each.
pub const ENDPOINTS: [Endpoint; 15] = [
    ool(
        endpoint(
            CONTROL_ENDPOINT,
            "the control endpoint",
            Some(b"cntl"),
            &[
                (CONTROL_SLEEP, "the request to sleep"),
                (CONTROL_ACK, "the acknowledgement of a request"),
                (0x4, "the set up of an endpoint's buffers, first"),
                (0x2, "the set up of an endpoint's buffers, second"),
                (0x5, "the set up of an endpoint's buffers, third"),
                (0x3, "the set up of an endpoint's buffers, fourth"),
                (CONTROL_ALIVE, "the SEP's system is up"),
                (CONTROL_FIRST_SET_UP, "the first set up has come"),
                (CONTROL_REQUEST_14, "the request before the first set up"),
                (CONTROL_RANDOM, "random bits"),
                (CONTROL_ALIVE_2, "the second message after the system is up"),
            ],
        ),
        0,
    ),
    endpoint(SBIO_ENDPOINT, "secure biometrics", Some(b"sbio"), &[]),
    endpoint(SCRD_ENDPOINT, "the credential manager", Some(b"scrd"), &[]),
    endpoint(0x0c, "sse", Some(b"sse "), &[]),
    endpoint(
        HDCP_ENDPOINT,
        "HDCP",
        Some(b"hdcp"),
        &[(0x0, "a request, and the first answer"), (0x8, "an answer")],
    ),
    ool(
        endpoint(
            XARS_ENDPOINT,
            "xars, the xART setup",
            Some(b"xars"),
            &[
                (XARS_DONE, "the answer to a request: done"),
                (XARS_FLUSH, "flush the state that is cached"),
                (XARS_UNMOUNT, "the storage is about to unmount"),
            ],
        ),
        OOL_XART,
    ),
    ool(
        endpoint(SKS_ENDPOINT, "the key store", Some(b"sks "), &[]),
        OOL_SKS,
    ),
    ool(
        endpoint(
            XARM_ENDPOINT,
            "the xART manager",
            Some(b"xarm"),
            &[
                (0x0, "a fetch request"),
                (0x5, "the answer to a fetch: done"),
                (0x7, "the answer to a fetch: an error"),
                (XARM_START, "the start of the SEP's conversation"),
                (0x13, "in the trace of the gigalocker's start"),
            ],
        ),
        OOL_XART,
    ),
    endpoint(0x14, "hibe, hibernation", Some(b"hibe"), &[]),
    ool(
        endpoint(PNON_ENDPOINT, "pnon, the boot policy", Some(b"pnon"), &[]),
        OOL_PNON,
    ),
    endpoint(
        SKDL_ENDPOINT,
        "skdl, the kext deny list",
        Some(b"skdl"),
        &[],
    ),
    ool(
        endpoint(
            STAC_ENDPOINT,
            "stac, the trusted accessory",
            Some(b"stac"),
            &[(STAC_PING, "a ping"), (STAC_REQUEST_0B, "a request")],
        ),
        OOL_XART,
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
            (
                SHMEM_SET_1378,
                "set the shared memory, as the 13.7.8 kernel does",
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
    /// Boot TZ0 is answered and its second reply waits for the next get
    /// status (MC12h items 3 and 4). Absent in a snapshot from before card
    /// #2907.
    #[serde(default)]
    pub tz0_owed: bool,
    /// The control endpoint has said [`CONTROL_FIRST_SET_UP`].
    #[serde(default)]
    pub set_up_said: bool,
    /// The SEP sleeps, and the next message wakes it (card #2962). Absent in
    /// a snapshot from before that card: awake.
    #[serde(default)]
    pub asleep: bool,
    /// Secure biometrics has had its first request.
    #[serde(default)]
    pub sbio_said: bool,
    /// HDCP has had its first request.
    #[serde(default)]
    pub hdcp_said: bool,
    /// How many requests of each type of [`CREDENTIAL_ORDER`] the credential
    /// manager has answered (card #2913). Absent in a snapshot from before
    /// that card: none.
    #[serde(default)]
    pub scrd_counts: [u8; 7],
    /// The buffers of the key store's endpoint (card #3044). Absent in a
    /// snapshot from before that card: not set up.
    #[serde(default)]
    pub key_store: key_store::Buffers,
    /// The buffers of the credential manager's endpoint (card #3759). Absent
    /// in a snapshot from before that card: not set up.
    #[serde(default)]
    pub credentials: key_store::Buffers,
}

/// The messages with which the discovery names `number` and says that it
/// has started, one at once after the other (MC12h T2): the type
/// [`DISCOVERY_ADVERTISE`] with the endpoint as the parameter and its name
/// as the data, first character in the high byte, then
/// [`DISCOVERY_STARTED`] with the endpoint's OOL sizes.
pub fn announce(number: u8) -> [SepMessage; 2] {
    let e = endpoint_of(number).expect("an endpoint of the table");
    let message = |kind, data| SepMessage {
        endpoint: DISCOVERY_ENDPOINT,
        tag: 0,
        kind,
        param: number,
        data,
    };
    [
        message(
            DISCOVERY_ADVERTISE,
            u32::from_be_bytes(e.fourcc.expect("a named endpoint")),
        ),
        message(DISCOVERY_STARTED, e.ool.expect("a named endpoint")),
    ]
}

/// The discovery of `wave`, in its order.
pub fn wave(wave: &[u8]) -> Vec<SepMessage> {
    wave.iter().flat_map(|&n| announce(n)).collect()
}

/// A message of the SEP that nobody asked for: tag, parameter and data 0
/// unless `tag` says otherwise.
fn unasked(endpoint: u8, tag: u8, kind: u8) -> SepMessage {
    SepMessage {
        endpoint,
        tag,
        kind,
        param: 0,
        data: 0,
    }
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
        (ROM_ENDPOINT, ROM_GET_STATUS, Stage::Tz0) => {
            let status = SepMessage {
                data: STATUS_TZ0,
                ..rom(ROM_STATUS_OK)
            };
            if std::mem::take(&mut boot.tz0_owed) {
                Some(vec![unasked(ROM_ENDPOINT, 0, ROM_BOOT_TZ0_DONE_2), status])
            } else {
                Some(vec![status])
            }
        }
        (ROM_ENDPOINT, ROM_BOOT_TZ0, Stage::Rom) => {
            boot.stage = Stage::Tz0;
            boot.tz0_owed = true;
            Some(vec![rom(ROM_BOOT_TZ0_DONE)])
        }
        (ROM_ENDPOINT, ROM_BOOT_IMG4, Stage::Tz0) if boot.firmware.is_none() => {
            boot.firmware = Some(message.data);
            Some(system(boot, message.tag))
        }
        (SHMEM_ENDPOINT, SHMEM_SET | SHMEM_SET_13 | SHMEM_SET_1378, Stage::Tz0)
            if boot.shared_memory.is_none() =>
        {
            boot.shared_memory = Some(message.data);
            Some(system(boot, message.tag))
        }
        (_, _, Stage::System) if std::mem::take(&mut boot.asleep) => {
            Some(WAKE.map(|kind| unasked(CONTROL_ENDPOINT, 0, kind)).to_vec())
        }
        (_, _, Stage::System) => service(boot, message),
        _ => None,
    }
}

/// The answer of the key store to `command` (MC12h T9, item 16): the status
/// of the real SEP's reply. A command whose replies had more than one
/// status in the trace takes the one most of them had (mark D: what
/// decides it is in the request's data, which the trace does not have).
///
/// [`SKS_SHUTDOWN`] is not in the trace either: it takes 0, the status with
/// which the key store says that a command is done.
///
/// [`SKS_PASSWORD`], [`SKS_SETUP`] and [`SKS_LOGIN`] are not in the trace
/// either: they take [`SKS_FAILED`].
///
/// `None`: a command that none of them has. The model answers it with
/// [`SKS_FAILED`] too, and warns (card #3021).
pub fn key_store_status(command: u8) -> Option<u8> {
    Some(match command {
        SKS_SHUTDOWN | 0x09 | 0x10 | 0x22 | 0x2a | 0x32 | 0x41 | 0x44 | 0x47 | 0x48 | 0x4d => 0,
        0x04 | 0x19 => 0xfd,
        0x45 => 0xfe,
        0x0a | SKS_PASSWORD => SKS_FAILED,
        _ if SKS_SETUP.contains(&command) || SKS_LOGIN.contains(&command) => SKS_FAILED,
        _ => return None,
    })
}

/// The type with which the credential manager answers `kind` (MC12h T10,
/// item 17), where the trace had more than one, the one most of its
/// replies had (mark D).
pub fn credential_answer(kind: u8) -> Option<u8> {
    Some(match kind {
        0x08 | 0x17 | 0x18 => 0x00,
        0x09 => 0x01,
        0x0c => 0x15,
        0x42 | 0x55 => 0xb0,
        _ => return None,
    })
}

/// The credential manager's requests and the types of the real SEP's
/// answers to each, in the order of the trace (MC12h T10, the trace's
/// order read again by card #2913): the n-th request of a type takes the
/// n-th answer. The 13.7.8 kernel on the model sends 0x08, 0x09 and 0x0c,
/// the trace's first three requests, and the trace answers that 0x0c with
/// 0x01, not with the 0x15 that most of its answers to 0x0c are (card
/// #2913, boots r1 to r5). Past the end of a list the model gives
/// [`credential_answer`] (mark D).
pub const CREDENTIAL_ORDER: [(u8, &[u8]); 7] = [
    (0x08, &[0x00, 0x43]),
    (0x09, &[0x01; 5]),
    (0x0c, &[0x01, 0x15, 0x00, 0x00, 0x00, 0x15, 0x15, 0x15]),
    (0x17, &[0x00]),
    (0x18, &[0x00; 5]),
    (0x42, &[0xb0; 2]),
    (0x55, &[0xb0]),
];

/// The type with which the credential manager answers a request `kind`,
/// with `counts` the requests of each type of [`CREDENTIAL_ORDER`] answered
/// so far, which it moves on: the order of [`CREDENTIAL_ORDER`], then
/// [`credential_answer`].
pub fn credential_answer_in_order(counts: &mut [u8; 7], kind: u8) -> Option<u8> {
    let Some(index) = CREDENTIAL_ORDER.iter().position(|t| t.0 == kind) else {
        return credential_answer(kind);
    };
    let nth = usize::from(counts[index]);
    counts[index] = counts[index].saturating_add(1);
    CREDENTIAL_ORDER[index]
        .1
        .get(nth)
        .copied()
        .or(credential_answer(kind))
}

/// The error word of the credential manager's answer to a request that the
/// model does not know (card #3712): it says that the request failed, and
/// has no output. This word ends the wait of macOS 27.3.1 (boot c3712v1).
/// Which word a real SEP gives is not known (mark D).
pub const SCRD_FAILED: u32 = u32::MAX;

/// The type with which the boot policy answers `kind` (MC12h T11, item
/// 18), the same way.
pub fn boot_policy_answer(kind: u8) -> Option<u8> {
    Some(match kind {
        0x20 | 0x30 => 0x50,
        0x24 => 0x20,
        0x28 => 0x24,
        _ => return None,
    })
}

/// The 29 request types of secure biometrics in the trace (MC12h T8, item
/// 19): each is answered with its own type.
pub const SBIO_TYPES: [u8; 29] = [
    0x01, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1f, 0x28, 0x2b, 0x2d, 0x31, 0x32, 0x33, 0x36, 0x39, 0x42,
    0x48, 0x5b, 0x5c, 0x5d, 0x5f, 0x63, 0x6a, 0x6b, 0x6e, 0x6f, 0x73, 0x79, 0x7c,
];

/// 32 random bits of the host. `None`: it has none to give, and then the
/// guest gets no answer and no made-up word.
fn random_word() -> Option<u32> {
    let mut bytes = [0u8; 4];
    // SAFETY: the buffer is 4 writable bytes.
    let filled = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    (filled == 4).then(|| u32::from_le_bytes(bytes))
}

/// A message of the AP in the SEP's system (MC12h items 8 to 19). Each
/// answer keeps the request's tag (but those of HDCP, which have tag 0)
/// and carries no data: the trace has the types, the order and the
/// statuses, and not what a request or an answer carries (MC12h, K7).
fn service(boot: &mut Boot, message: SepMessage) -> Option<Vec<SepMessage>> {
    let reply = |kind| SepMessage {
        kind,
        param: 0,
        data: 0,
        ..message
    };
    let kind = message.kind;
    match message.endpoint {
        CONTROL_ENDPOINT if CONTROL_SETUP.contains(&kind) => {
            let buffers = match message.param {
                SKS_ENDPOINT => Some(&mut boot.key_store),
                SCRD_ENDPOINT => Some(&mut boot.credentials),
                _ => None,
            };
            if let Some(key_store::Buffers { input, output }) = buffers {
                let [input_len, input_page, output_len, _] = CONTROL_SETUP;
                *match kind {
                    _ if kind == input_len => &mut input.len,
                    _ if kind == input_page => &mut input.page,
                    _ if kind == output_len => &mut output.len,
                    _ => &mut output.page,
                } = Some(message.data);
            }
            let ack = SepMessage {
                kind: CONTROL_ACK,
                param: 0,
                ..message
            };
            if kind == CONTROL_SETUP[3] && !boot.set_up_said {
                boot.set_up_said = true;
                Some(vec![
                    unasked(CONTROL_ENDPOINT, 0, CONTROL_FIRST_SET_UP),
                    ack,
                ])
            } else {
                Some(vec![ack])
            }
        }
        CONTROL_ENDPOINT if kind == CONTROL_SLEEP && SLEEP_KINDS.contains(&message.param) => {
            boot.asleep = true;
            Some(vec![reply(CONTROL_ACK)])
        }
        CONTROL_ENDPOINT if kind == CONTROL_RANDOM => random_word().map(|data| {
            vec![SepMessage {
                data,
                ..reply(CONTROL_ACK)
            }]
        }),
        CONTROL_ENDPOINT if kind == CONTROL_REQUEST_14 => Some(vec![reply(CONTROL_ACK)]),
        STAC_ENDPOINT if [STAC_PING, STAC_REQUEST_0B].contains(&kind) => Some(vec![message]),
        SKDL_ENDPOINT if SKDL_REQUESTS.contains(&kind) => Some(vec![message]),
        HDCP_ENDPOINT if kind == 0 => {
            // The first answer has the type 0, the others 0x8 (MC12h T4).
            let kind = if std::mem::replace(&mut boot.hdcp_said, true) {
                0x8
            } else {
                0x0
            };
            Some(vec![unasked(HDCP_ENDPOINT, 0, kind)])
        }
        SBIO_ENDPOINT if SBIO_TYPES.contains(&kind) => {
            let answer = reply(kind);
            if std::mem::replace(&mut boot.sbio_said, true) {
                Some(vec![answer])
            } else {
                Some(vec![unasked(SBIO_ENDPOINT, 0, 0x00), answer])
            }
        }
        SCRD_ENDPOINT => {
            credential_answer_in_order(&mut boot.scrd_counts, kind).map(|k| vec![reply(k)])
        }
        // The model holds no xART state, so nothing is left to write.
        XARS_ENDPOINT if [XARS_UNMOUNT, XARS_FLUSH].contains(&kind) => Some(vec![reply(XARS_DONE)]),
        PNON_ENDPOINT => boot_policy_answer(kind).map(|k| vec![reply(k)]),
        // The key store's own layout (MC12h T9): the command in the tag's
        // byte, answered with bit 7 set, the sequence in the type's byte,
        // kept, and the status in the parameter's byte.
        SKS_ENDPOINT => Some(vec![SepMessage {
            endpoint: SKS_ENDPOINT,
            tag: message.tag | 0x80,
            kind: message.kind,
            param: key_store_status(message.tag).unwrap_or(SKS_FAILED),
            data: 0,
        }]),
        _ => None,
    }
}

/// The message with which the SEP's system says that it is up (stop
/// S24).
pub fn alive() -> SepMessage {
    unasked(CONTROL_ENDPOINT, 0, CONTROL_ALIVE)
}

/// The step into the SEP's system, once the model has the firmware's page
/// and the shared memory's, in the order of the real SEP (MC12h T1 to T3,
/// T6, items 5 to 7 and 13): the answer to boot IMG4, the first wave of
/// the discovery, the xART manager's first message, the control
/// endpoint's two messages that the system is up, then the second wave.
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
    replies.extend(wave(&FIRST_WAVE));
    replies.push(unasked(XARM_ENDPOINT, XARM_START_TAG, XARM_START));
    replies.push(alive());
    replies.push(unasked(CONTROL_ENDPOINT, 0, CONTROL_ALIVE_2));
    replies.extend(wave(&SECOND_WAVE));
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
    /// The key store commands that failed because no text and no trace has
    /// them: each is logged once.
    unknown_commands: BTreeSet<u8>,
    /// The key store's requests that were not read: each command and reason
    /// is logged once.
    refused: BTreeSet<(u8, key_store::Bad)>,
    /// The credential manager says that a request that it does not know
    /// failed ([`Self::fail_unknown_credentials`]).
    unknown_credentials_fail: bool,
    /// The types of such requests: each is logged once.
    unknown_credentials: BTreeSet<u8>,
    /// The contexts of the credential manager.
    credentials: credentials::Credentials,
    /// The key bags. `None`: the key store keeps no keys.
    key_bags: Option<key_bags::KeyBags>,
    /// The guest's memory as the SEP's DART maps it.
    memory: Option<(key_store::Read, key_store::Write)>,
    /// Told `false` when the SEP goes to sleep and gates its own power
    /// domain, `true` when it wakes.
    power: Option<PowerHook>,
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
            unknown_commands: BTreeSet::new(),
            refused: BTreeSet::new(),
            unknown_credentials_fail: false,
            unknown_credentials: BTreeSet::new(),
            credentials: credentials::Credentials::default(),
            key_bags: None,
            memory: None,
            power: None,
            id: id.into(),
        }
    }

    /// Wire the mailbox's four interrupts, in the order of the node's
    /// `interrupts` (mark D, the module's text).
    pub fn set_irqs(&mut self, irqs: [Arc<dyn IrqLine>; 4]) {
        self.mailbox.set_irqs(irqs);
    }

    /// Wire the power domain of the SEP.
    pub fn set_power_hook(&mut self, hook: impl FnMut(bool) + Send + 'static) {
        self.power = Some(Box::new(hook));
    }

    /// Wire the memory behind the SEP's DART, where the key store's buffers
    /// are. Without it the key store answers without output.
    pub fn set_memory(&mut self, read: key_store::Read, write: key_store::Write) {
        self.memory = Some((read, write));
    }

    /// Answer a request of the credential manager that the model does not
    /// know with [`SCRD_FAILED`], for macOS 27 (card #3712). Without an
    /// answer the guest waits 5 s for each one and takes it as failed then.
    /// macOS 13.5 keeps the silence it had.
    pub fn fail_unknown_credentials(&mut self) {
        self.unknown_credentials_fail = true;
    }

    /// Give the key store its key bags. A guest whose head checksum our rule
    /// does not make, a 13.5 one, does not get them.
    pub fn set_key_bags(&mut self, key_bags: key_bags::KeyBags) {
        self.credentials
            .set_label(key_bags.password_label().map(str::to_string));
        self.key_bags = Some(key_bags);
    }

    /// The key store's requests that were not read, with the reason.
    pub fn refused(&self) -> &BTreeSet<(u8, key_store::Bad)> {
        &self.refused
    }

    /// The key store's answer to `message`, once its request is read from
    /// the input buffer: `reply`, or [`SKS_FAILED`].
    fn key_store(&mut self, message: SepMessage, reply: SepMessage) -> SepMessage {
        let buffers = self.boot.key_store;
        let Some((read, write)) = self.memory.clone() else {
            return reply;
        };
        if buffers == key_store::Buffers::default() {
            return reply;
        }
        let command = message.tag;
        // The size of the request is the high half of the data (card #3021).
        let size = (message.data >> 16) as u16;
        let answer = match key_store::read(buffers.input, command, size, &read) {
            Ok(request) => self.key_store_answer(command, &request, reply),
            Err(bad) => Err(key_bags::Fail::Bad(bad)),
        };
        if self.key_bags.is_some() {
            // Numbers only: a request can hold a password.
            log::debug!(
                "{}: the key store command {command:#x} with {size} bytes: {:?}",
                self.id,
                answer.as_ref().map(|(status, _)| *status)
            );
        }
        let fail = match answer {
            Ok((status, None)) => {
                return SepMessage {
                    param: status,
                    ..reply
                };
            }
            Ok((status, Some(bytes))) => {
                match key_store::write(buffers.output, &zeroize::Zeroizing::new(bytes), &write) {
                    Ok(len) => {
                        return SepMessage {
                            param: status,
                            data: u32::from(len) << 16,
                            ..reply
                        };
                    }
                    Err(bad) => key_bags::Fail::Bad(bad),
                }
            }
            Err(fail) => fail,
        };
        let status = match fail {
            key_bags::Fail::Status(status) => status,
            key_bags::Fail::Bad(bad) => {
                if self.refused.insert((command, bad)) {
                    let why = match bad {
                        key_store::Bad::NoSessionData => {
                            "the machine has no data for the state of a session, which the \
                             setting `sep_session` of the VM or of its template gives"
                                .into()
                        }
                        key_store::Bad::NoBlockData => {
                            "the setting `sep_session` of the VM or of its template gives no \
                             line for each of the sources `block-...`, so no new user gets a \
                             password"
                                .into()
                        }
                        bad => format!("{bad:?}"),
                    };
                    log::warn!(
                        "{}: the key store command {command:#x} with {size} bytes fails: {why}",
                        self.id
                    );
                }
                SKS_FAILED
            }
        };
        SepMessage {
            param: status,
            data: 0,
            ..reply
        }
    }

    /// The status of `command` and its output, if it has one.
    fn key_store_answer(
        &mut self,
        command: u8,
        request: &key_store::Request,
        reply: SepMessage,
    ) -> Result<(u8, Option<Vec<u8>>), key_bags::Fail> {
        if let Some(bytes) = key_store::answer(command, request) {
            return Ok((reply.param, Some(bytes)));
        }
        if let Some(key_bags) = &mut self.key_bags
            && request.has_known_checksum()
        {
            if let Some(body) = key_bags.run(command, request, &mut self.credentials) {
                // The body can have a key: it is cleared, as the answer is.
                let body = zeroize::Zeroizing::new(body?);
                return Ok((0, Some(key_store::answer_with(request, &body))));
            }
            // A command that the model knows and has not built is named too.
            if key_store_status(command) == Some(SKS_FAILED) {
                return Err(key_store::Bad::NotBuilt.into());
            }
        }
        let status = key_store::status(command, request).unwrap_or(reply.param);
        Ok((status, None))
    }

    /// How many messages of the AP got an answer, and how many got none.
    pub fn counts(&self) -> (u64, u64) {
        (self.answered, self.unanswered)
    }

    /// The last message of the AP that got a log line and no reply.
    pub fn last_unanswered(&self) -> Option<SepMessage> {
        self.last_unanswered
    }

    /// The key store commands that failed because the model does not know
    /// them.
    pub fn unknown_commands(&self) -> &BTreeSet<u8> {
        &self.unknown_commands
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
            let asleep = self.boot.asleep;
            let failed = (self.unknown_credentials_fail
                && endpoint == SCRD_ENDPOINT
                && before == Stage::System)
                .then(|| {
                    vec![SepMessage {
                        kind: 0,
                        param: 0,
                        data: SCRD_FAILED,
                        ..message
                    }]
                });
            let credential = (failed.is_some() && !asleep)
                .then(|| self.credential(message))
                .flatten();
            let known = match credential {
                Some(reply) => Some(vec![reply]),
                None => answer(&mut self.boot, message),
            };
            if known.is_none() && failed.is_some() && self.unknown_credentials.insert(kind) {
                log::warn!(
                    "{}: the credential manager does not know the request of the type {kind:#x}: \
                     it fails",
                    self.id
                );
            }
            let Some(mut replies) = known.or(failed) else {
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
            if endpoint == SKS_ENDPOINT && !asleep {
                replies = replies
                    .into_iter()
                    .map(|reply| self.key_store(message, reply))
                    .collect();
            }
            // The message that wakes a sleeping SEP only rings: it is no command.
            if endpoint == SKS_ENDPOINT
                && !asleep
                && key_store_status(tag).is_none()
                && self.unknown_commands.insert(tag)
            {
                log::warn!(
                    "{}: the key store command {tag:#x} is not known: it fails with the status \
                     {SKS_FAILED:#x}",
                    self.id
                );
            }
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
            if self.boot.asleep != asleep
                && let Some(power) = &mut self.power
            {
                power(asleep);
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

    /// The answer of the credential manager to `message`, for macOS 27 (card
    /// #3759): its request is read from the input buffer, and a refusal is the
    /// error word that ends the guest's wait. `None`: a message without that
    /// frame.
    fn credential(&mut self, message: SepMessage) -> Option<SepMessage> {
        if !self.unknown_credentials_fail || message.tag != credentials::REQUEST {
            return None;
        }
        let (read, write) = self.memory.clone()?;
        let buffers = self.boot.credentials;
        if buffers == key_store::Buffers::default() {
            return None;
        }
        let size = u16::from_le_bytes([message.kind, message.param]);
        // It can hold a password.
        let mut request = zeroize::Zeroizing::new(vec![0; usize::from(size)]);
        let there = buffers.input.first(request.len());
        let answer = if there.is_ok_and(|address| read(address, &mut request)) {
            self.credentials.answer(&request)
        } else {
            Err((0, credentials::Refusal::NoBuffer))
        };
        // Numbers only: a request can hold a password.
        log::debug!(
            "{}: the credential manager's request with {size} bytes: {:?}",
            self.id,
            answer
                .as_ref()
                .map(|(command, answer)| (*command, answer.len()))
        );
        let answer = answer.and_then(|(command, answer)| {
            key_store::write(buffers.output, &answer, &write)
                .map_err(|_| (command, credentials::Refusal::NoBuffer))
        });
        let (size, data) = match answer {
            Ok(size) => (size, 0),
            Err((command, refusal)) => {
                if self.credentials.refuse(command, refusal) {
                    let why = match refusal {
                        credentials::Refusal::NoLabel => {
                            "the file of the setting `sep_session` names no `password-label`".into()
                        }
                        refusal => format!("{refusal:?}"),
                    };
                    log::warn!(
                        "{}: the credential manager's command {command:#x} with {size} bytes \
                         fails: {why}",
                        self.id
                    );
                }
                (0, SCRD_FAILED)
            }
        };
        let [kind, param] = size.to_le_bytes();
        Some(SepMessage {
            kind,
            param,
            data,
            ..message
        })
    }

    /// Nothing that is loaded or unlocked outlives a reset. A snapshot has no
    /// key bag either, so a restored guest logs in again.
    fn unload_key_bags(&mut self) {
        if let Some(key_bags) = &mut self.key_bags {
            key_bags.unload_all();
        }
        self.credentials.clear();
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
        self.unload_key_bags();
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
        self.unload_key_bags();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
