//! The SEP's block of the Apple M1 (phase macos-m1, card #2723, MC6i): the
//! first range of `/arm-io/sep`, with the ASC mailbox at +0x8000
//! (`mailbox.rs`) and, behind it, a boot ROM endpoint that answers one
//! request. It is a device of ours that speaks for a SEP, and it is no
//! model of one: no SEP firmware runs (KX2), no boot conversation, no
//! endpoint discovery, no service.
//!
//! **The decision.** Q14 of `MC6-REPORT.md`, answered O1 by the operator
//! on 2026-12-17 (`DESIGN.md`, S5 "E5"): the mailbox, the one answer below,
//! and a log line with no reply for every other message.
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
//! - **The one answer (mark TR).** A message to the boot ROM's endpoint,
//!   [`ROM_ENDPOINT`], of the type [`ROM_INVALIDATE_HMAC`] gets a reply
//!   from the same endpoint with the same tag, the type
//!   [`ROM_INVALIDATE_HMAC_DONE`], and 0 as its parameter and data. The
//!   request's type is in no text: it is what the 13.5 kernel sends at
//!   the last step of its lockdown, where it logs "SIO HMAC invalidation"
//!   (MC6g F2, F3). The reply's type is ours, an inference: each of the
//!   four request and reply pairs of the ROM that T2 names differs by
//!   100, and the kernel's own check accepted the value on a scratch
//!   mailbox (MC6g F5, F6). The reply is true of this machine: it has no
//!   hibernation image and no key of one.
//! - **Every other message** gets a log line with its endpoint, tag,
//!   type, parameter and data, and no reply (Q14 = O1): the model does
//!   not guess what a SEP would say. The one measured case of a silent
//!   ROM is a panic of the kernel after 3 s (MC6g, run v0).
//! - No interrupt line: the kernel polls at this stop, and no trace shows
//!   it waiting for one.
//! - Every other offset of the block, the ASC's own registers among them,
//!   reads 0 and drops a write, and its first access is logged: the trace
//!   shows no access outside the mailbox.
//! - Snapshot and reset: the mailbox, in one section.

use std::collections::BTreeSet;

use crate::apple::mailbox::{self, Mailbox, MailboxState, Message};
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the block: the first `reg` range of `/arm-io/sep` in the
/// tree of the J274 (MC6g, "The node in the filled tree").
pub const SIZE: u64 = 0x6_c000;
/// The mailbox in the block (T1, T2).
pub const MAILBOX: u64 = 0x8000;

/// The endpoint of the SEP's boot ROM (T1, T2, T4).
pub const ROM_ENDPOINT: u8 = 0xff;
/// The type of the request that the 13.5 kernel sends the ROM at its SIO
/// HMAC invalidation (MC6g F2: a trace, in no text).
pub const ROM_INVALIDATE_HMAC: u8 = 0x1b;
/// The type of our reply to it (mark TR: an inference, MC6g F6).
pub const ROM_INVALIDATE_HMAC_DONE: u8 = 0x7f;

/// The first half of a SEP message in the format of T2 and T4.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// What the device says to a message: the one reply, or nothing.
pub fn answer(message: SepMessage) -> Option<SepMessage> {
    (message.endpoint == ROM_ENDPOINT && message.kind == ROM_INVALIDATE_HMAC).then_some(
        SepMessage {
            endpoint: ROM_ENDPOINT,
            tag: message.tag,
            kind: ROM_INVALIDATE_HMAC_DONE,
            param: 0,
            data: 0,
        },
    )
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

#[derive(serde::Serialize, serde::Deserialize)]
struct State {
    mailbox: MailboxState,
}

/// The SEP's block.
pub struct Sep {
    mailbox: Mailbox,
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
            mailbox: Mailbox::new(),
            unknown: BTreeSet::new(),
            answered: 0,
            unanswered: 0,
            last_unanswered: None,
            id: id.into(),
        }
    }

    /// How many messages of the AP got a reply, and how many got none.
    pub fn counts(&self) -> (u64, u64) {
        (self.answered, self.unanswered)
    }

    /// The last message of the AP that got a log line and no reply.
    pub fn last_unanswered(&self) -> Option<SepMessage> {
        self.last_unanswered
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
            let Some(reply) = answer(message) else {
                self.unanswered += 1;
                self.last_unanswered = Some(message);
                log::info!(
                    "{}: a message with no answer of ours (Q14 = O1): endpoint {endpoint:#x}, \
                     tag {tag:#x}, type {kind:#x}, parameter {param:#x}, data {data:#x}, \
                     second half {msg1:#x}",
                    self.id
                );
                continue;
            };
            log::info!(
                "{}: the boot ROM is asked to invalidate the HMAC (endpoint {endpoint:#x}, tag \
                 {tag:#x}, type {kind:#x}, parameter {param:#x}, data {data:#x}): answered with \
                 type {:#x} (TR)",
                self.id,
                reply.kind
            );
            let sent = self.mailbox.iop_send(Message {
                msg0: reply.encode(),
                msg1: 0,
            });
            if sent {
                self.answered += 1;
            } else {
                log::warn!("{}: I2A is full, the reply is lost", self.id);
            }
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
            Some(register) if ap_register(register) => self.mailbox.read_word(register),
            _ => {
                self.unknown(offset, false);
                0
            }
        }
    }

    fn write_word(&mut self, offset: u64, value: u32) {
        match offset.checked_sub(MAILBOX) {
            Some(register) if ap_register(register) => {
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
        for (index, word) in data.chunks_exact(4).enumerate() {
            let value = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
            self.write_word(offset + 4 * index as u64, value);
        }
    }
}

/// Both queues empty and the control's bit clear, as at the start of the
/// machine.
impl Resettable for Sep {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.mailbox.clear();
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
            },
        )
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = super::load_json(&self.id, state)?;
        self.mailbox.restore(state.mailbox);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
