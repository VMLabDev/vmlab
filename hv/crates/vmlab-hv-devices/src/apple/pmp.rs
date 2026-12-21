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
//! - `Configure` is acknowledged at once with `Configure_Ack`, whose field
//!   is the physical page number of the firmware's information page (card
//!   #2871; T12 of MC6-REPORT.md: on a real M1 a page of the PMP's SRAM,
//!   the third `reg` of `/arm-io/pmp`). The page is [`Sram`]'s, in the
//!   layout of T12 with values of ours (mark D): the power manager driver
//!   reads its node table from it at once and builds an energy node for each
//!   name. With the field 0, the model's answer before, the AP read nothing
//!   and the power manager stopped there (S35 of MS5c). m1n1's client also
//!   reads three tables that the firmware wrote into the shared memory of
//!   `Configure`. The model writes nothing there (mark D): the memory stays
//!   as the AP left it.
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
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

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

/// The size of the PMP's SRAM, the third `reg` of `/arm-io/pmp` in the
/// J274's tree. The kernel maps it, and the page that `Configure_Ack` names
/// is one of its pages on a real M1 (T12).
pub const SRAM_SIZE: u64 = 0x8_0000;
/// Where in the SRAM the model keeps that page (ours, mark D).
pub const INFO_PAGE: u64 = 0x4_0000;
pub const PAGE: u64 = 0x1000;
/// The page's table of nodes, as the 13.5 power manager reads it (run `e2`
/// of card #2871, the model's log of the offsets it read) and as T12 lays
/// it out on a real M1: a name of up to 15 bytes and its NUL in a slot of
/// 16 bytes from 0x400, the list ending at the first empty slot; a 32-bit
/// word for each node from 0x800, a 64-bit word for each from 0x20 that
/// the driver reads only where the 32-bit word is 0, and a 32-bit word for
/// each from 0xa00 whose upper half it reads. The page's first word is 0.
pub const INFO_NAMES: u64 = 0x400;
pub const INFO_NAME_SLOT: u64 = 0x10;
pub const INFO_WORDS: u64 = 0x800;
pub const INFO_ADDRESSES: u64 = 0x20;
pub const INFO_FLAGS: u64 = 0xa00;
/// The nodes of the model's page (ours, mark D). Each has a nonzero word
/// at 0x800, as the first four of a real M1 have (T12): a node whose word is
/// 0 is one whose 64-bit word is an address in the AP's own map of the
/// PMP's registers (T12: in the table that the AP writes at 0xe000 of the
/// shared memory), and without that address the power manager panics on the
/// node's memory map (S35a of MS5c).
pub const INFO_NODES: u64 = 4;
/// The word at 0x800 of each node (ours, mark D: nonzero, below 0x100, as
/// each of the real page's is).
pub const INFO_WORD: u32 = 0x40;

/// The firmware's information page: the layout of T12 with the model's
/// nodes, named `pmp0` to `pmp3` (ours).
pub fn info_page() -> Vec<u8> {
    let mut page = vec![0; PAGE as usize];
    for n in 0..INFO_NODES {
        let name = format!("pmp{n}");
        let at = (INFO_NAMES + n * INFO_NAME_SLOT) as usize;
        page[at..at + name.len()].copy_from_slice(name.as_bytes());
        let at = (INFO_WORDS + n * 4) as usize;
        page[at..at + 4].copy_from_slice(&INFO_WORD.to_le_bytes());
    }
    page
}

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
    /// The physical page number that `Configure_Ack` names.
    info_page: u64,
}

impl Pmp {
    /// The firmware, naming the page at the physical address `info_page`
    /// in `Configure_Ack`.
    pub fn new(id: impl Into<String>, info_page: u64) -> Self {
        Self {
            id: id.into(),
            info_page: info_page / PAGE,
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
                message(CONFIGURE_ACK, self.info_page)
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

/// The PMP's SRAM as the AP sees it (card #2871): read-only, the
/// information page at [`INFO_PAGE`], zero elsewhere. A write is lost, as
/// the kernel's mapping of it takes none. It keeps no state.
pub struct Sram {
    page: Vec<u8>,
    id: String,
}

impl Sram {
    /// The SRAM, with the key `id` for the machine's files.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            page: info_page(),
            id: id.into(),
        }
    }
}

impl BusDevice for Sram {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        for (n, byte) in data.iter_mut().enumerate() {
            *byte = (offset + n as u64)
                .checked_sub(INFO_PAGE)
                .and_then(|at| self.page.get(at as usize))
                .copied()
                .unwrap_or(0);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        log::debug!(
            "{}: a write of {} bytes at {offset:#x}, which the SRAM drops",
            self.id,
            data.len()
        );
    }
}

impl Resettable for Sram {
    fn reset(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
}

/// The SRAM keeps nothing: its page is the same in every run.
impl Snapshot for Sram {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        Ok(Vec::new())
    }

    fn restore_state(&mut self, _state: &[u8]) -> Result<(), DeviceError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
