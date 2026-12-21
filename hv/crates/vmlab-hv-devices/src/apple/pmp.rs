//! The power manager's coprocessor of the Apple M1 (`/arm-io/pmp`; phase
//! macos-m1, card #2802, GPU YC3, stop G1): what its firmware says on its
//! one application endpoint, 0x20, behind the ASC and RTKit of Z8
//! (`asc.rs`, `rtkit.rs`). No Apple firmware runs (KX2): the conversation
//! is ours.
//!
//! Why it is here: the 13.5 kernel's power manager driver waits for this
//! coprocessor before it serves its clients, and the GPU's driver is one
//! of them. Its probe sleeps in the power manager for as long as the PMP
//! has said nothing on endpoint 0x20 (MS7-REPORT.md, "GPU YC3").
//!
//! Sources: T2, m1n1 v1.9.9 `proxyclient/m1n1/fw/pmp.py` (MIT): the
//! message type in bits 56 to 44, the firmware's `Startup` (type 0) that
//! opens the conversation, the AP's `Configure` (0x10) with the address of
//! its shared memory in the low bits and the firmware's `Configure_Ack`
//! (0x20), the AP's `Init1` (0x200), `Init2` (0x202) and the message 0x100,
//! each acknowledged by the next type up (0x201, 0x203) or by 0x110, with
//! the same two fields. Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - When the AP starts endpoint 0x20, the firmware sends `Startup`: once
//!   for each context of RTKit (a new `HELLO` loses it, `Rtkit::epoch`).
//! - `Configure` is acknowledged at once with `Configure_Ack` and no other
//!   field. m1n1's client then reads three tables that the firmware wrote
//!   into the shared memory. The model writes nothing there (mark D): the
//!   memory stays as the AP left it, and the address goes through a DART
//!   that the model does not walk.
//! - `Init1`, `Init2` and 0x100 are acknowledged with their two fields as
//!   they came.
//! - The AP's later requests 0x204, 0x208, 0x20a and 0x20c are acknowledged
//!   with the next type up and their fields as they came, and its notices
//!   0x20e and 0x20f get no answer (card #2871, from T12 of MC6-REPORT.md:
//!   the PMP mailbox of a real M1 under m1n1, read by #2815, where each of
//!   the 85 acknowledgements carries the fields of its request and no
//!   notice is answered).
//! - Any other type gets no answer and one warning for each type (KX1's
//!   third answer: the protocol has no error message in T2).

use std::collections::BTreeSet;

use crate::apple::rtkit::Rtkit;

/// The firmware's application endpoint.
pub const ENDPOINT: u8 = 0x20;

/// The type of a message: bits 56 to 44.
pub const TYPE_SHIFT: u32 = 44;
pub const TYPE_MASK: u64 = 0x1fff;
/// The fields below the type.
pub const FIELDS: u64 = (1 << TYPE_SHIFT) - 1;

pub const STARTUP: u64 = 0x00;
pub const CONFIGURE: u64 = 0x10;
pub const CONFIGURE_ACK: u64 = 0x20;
pub const INIT1: u64 = 0x200;
pub const INIT1_ACK: u64 = 0x201;
pub const INIT2: u64 = 0x202;
pub const INIT2_ACK: u64 = 0x203;
pub const UNK: u64 = 0x100;
pub const UNK_ACK: u64 = 0x110;
/// The AP's requests after `Init2` (T12): each is acknowledged with the
/// next type up, as `Init1` is.
pub const REQUESTS: [u64; 4] = [0x204, 0x208, 0x20a, 0x20c];
/// The AP's notices (T12; 0x20e is `DevPwr` in m1n1's `pmp.py`): the
/// firmware answers none.
pub const NOTICES: [u64; 2] = [0x20e, 0x20f];

/// The type of `msg`.
pub fn kind(msg: u64) -> u64 {
    msg >> TYPE_SHIFT & TYPE_MASK
}

/// A message of `kind` with `fields` below it.
pub fn message(kind: u64, fields: u64) -> u64 {
    (kind & TYPE_MASK) << TYPE_SHIFT | fields & FIELDS
}

/// What the model keeps: the context of RTKit in which it last sent
/// `Startup`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PmpState {
    pub announced: Option<u64>,
}

/// The PMP's firmware on endpoint 0x20.
#[derive(Debug, Default)]
pub struct Pmp {
    state: PmpState,
    logged: BTreeSet<u64>,
    id: String,
}

impl Pmp {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    /// `Startup`, when the AP has started the endpoint in this context of
    /// RTKit and it was not sent in it yet.
    pub fn poll(&mut self, rtkit: &mut Rtkit) {
        let epoch = rtkit.epoch();
        if self.state.announced == Some(epoch) || !rtkit.is_started(ENDPOINT) {
            return;
        }
        if rtkit.send_app(ENDPOINT, message(STARTUP, 0)) {
            log::info!("{}: Startup", self.id);
            self.state.announced = Some(epoch);
        }
    }

    /// A message of the AP on endpoint 0x20.
    pub fn receive(&mut self, rtkit: &mut Rtkit, msg: u64) {
        let answer = match kind(msg) {
            CONFIGURE => {
                log::info!("{}: Configure", self.id);
                message(CONFIGURE_ACK, 0)
            }
            INIT1 => message(INIT1_ACK, msg),
            INIT2 => message(INIT2_ACK, msg),
            UNK => message(UNK_ACK, msg),
            request if REQUESTS.contains(&request) => message(request + 1, msg),
            notice if NOTICES.contains(&notice) => {
                log::trace!("{}: notice {notice:#x} ({msg:#x})", self.id);
                return;
            }
            other => {
                if self.logged.insert(other) {
                    log::warn!(
                        "{}: a message of type {other:#x} ({msg:#x}), which the model does not answer",
                        self.id
                    );
                }
                return;
            }
        };
        rtkit.send_app(ENDPOINT, answer);
    }

    pub fn save(&self) -> PmpState {
        self.state.clone()
    }

    pub fn restore(&mut self, state: PmpState) {
        self.state = state;
    }
}

#[cfg(test)]
mod tests;
