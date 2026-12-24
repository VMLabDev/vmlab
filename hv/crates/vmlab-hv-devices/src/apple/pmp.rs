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
//!   After a system sleep the AP starts the CPU again and keeps its
//!   endpoints: the firmware "keeps its endpoints and everything the host
//!   gave it" (`aurora-silicon/linux` at `5c54ae5ad`, `drivers/soc/apple/
//!   pmp.rs`) and says no `Startup`, on which the 13.5 kernel panics then
//!   (card #3095, stop G603).
//! - `Configure` is acknowledged at once with `Configure_Ack`, whose field
//!   is the physical page number of the firmware's information page (card
//!   #2871; T12 of MC6-REPORT.md: on a real M1 a page of the PMP's SRAM,
//!   the third `reg` of `/arm-io/pmp`). The page is [`Sram`]'s, in the
//!   layout of T12 with values of ours (mark D): the power manager driver
//!   reads its node table from it at once and builds an energy node for each
//!   name. With the field 0, the model's answer before, the AP read nothing
//!   and the power manager stopped there (S35 of MS5c). m1n1's client also
//!   reads three tables that the firmware wrote into the shared memory of
//!   `Configure`. The model writes one of them, the device information at
//!   [`DEVICE_INFO`], before it acknowledges (card #2871, MS5i of
//!   MS5-REPORT.md): `ApplePMP` reads two lists there when `Configure_Ack`
//!   comes and sends `Init1` only when each has a record. Their layout is
//!   that of a real M1's shared memory at `Configure_Ack` (#2815's reading,
//!   layout only); the names are the guest's own, the perf domains of its
//!   tree's `/arm-io/pmgr` ([`device_information`]), with the CLPC's
//!   device name that the user sets in the host config (card #2915) as one
//!   more record of the second list, and the rest is ours (mark D). The
//!   other parts of the memory stay as the AP left them.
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

/// Where the firmware writes its device information in the shared memory
/// of `Configure` (m1n1's `pmp.py` names the part; MS5h F2 of
/// MS5-REPORT.md: `ApplePMP` reads it when `Configure_Ack` comes), and the
/// part's size (to +0x5000, MS5i).
pub const DEVICE_INFO: u64 = 0x4000;
pub const DEVICE_INFO_SIZE: usize = 0x1000;
/// The first list of the device information, the performance domains
/// (MS5i): records of 0x2c bytes from its start, each a name of up to 7
/// bytes and its NUL, then three entries of 12 bytes from +0x8, each a
/// 4-byte tag, a zero word and a 16-bit number; the list ends at the first
/// record whose first byte is 0, and the second list starts at 0xb0, so it
/// holds four at most. A real M1 has three.
pub const DOMAIN_RECORD: usize = 0x2c;
pub const DOMAIN_NAME: usize = 8;
pub const DOMAIN_ENTRY: usize = 12;
pub const DOMAIN_ENTRIES: usize = 3;
pub const DOMAIN_SLOTS: usize = 4;
/// The second list (MS5i): records of 0x18 bytes from 0xb0, each a name of
/// up to 11 bytes and its NUL at +0x0, ending at the first empty record.
pub const NODES: usize = 0xb0;
pub const NODE_RECORD: usize = 0x18;
pub const NODE_NAME: usize = 0xc;
/// The property of the tree's `/arm-io/pmgr` that names the perf domains,
/// and its layout (the J274's tree, MS5i): records of 0x1c bytes, a name of
/// up to 15 bytes and its NUL at +0xc, and a 16-bit field at +0x8 that is
/// nonzero in the domains of the first list (all three of a real M1's) and
/// 0 in the others, which are records of the second list.
pub const PERF_DOMAINS: &str = "perf-domains";
pub const PERF_DOMAIN_RECORD: usize = 0x1c;
pub const PERF_DOMAIN_FIELD: usize = 0x8;
pub const PERF_DOMAIN_NAME: usize = 0xc;

/// The device information for a tree whose `/arm-io/pmgr` has the
/// property [`PERF_DOMAINS`] `perf_domains`: each domain with its field at
/// +0x8 set a record of the first list, each other one a record of the
/// second, in the order of the tree, the names cut to their fields. The
/// tags and numbers of the first list's entries are ours (mark D): `d`,
/// the record's and the entry's digits and `x`, and 0x100 plus 0x10 times
/// the record plus the entry. `clpc_name`, the user's PMP device name for
/// the CLPC (card #2915, MS5j of MS5-REPORT.md), is one more record of the
/// second list, after the tree's: `AppleT8103CLPCv3` asks `ApplePMP` for it
/// and starts only when it is there (S38 of MS5i). The order of the
/// records does not matter (MS5i F4). Empty when the property names no
/// domain: the model then writes nothing, the name or not.
pub fn device_information(perf_domains: &[u8], clpc_name: Option<[u8; 3]>) -> Vec<u8> {
    let name = |record: &[u8], limit: usize| {
        let field = &record[PERF_DOMAIN_NAME..];
        let len = field
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(field.len());
        field[..len.min(limit - 1)].to_vec()
    };
    let (mut domains, mut nodes) = (Vec::new(), Vec::new());
    for record in perf_domains.as_chunks::<PERF_DOMAIN_RECORD>().0 {
        let field = &record[PERF_DOMAIN_FIELD..PERF_DOMAIN_FIELD + 2];
        if field != [0, 0] {
            domains.push(name(&record[..], DOMAIN_NAME));
        } else {
            nodes.push(name(&record[..], NODE_NAME));
        }
    }
    domains.retain(|name| !name.is_empty());
    nodes.retain(|name| !name.is_empty());
    if domains.is_empty() && nodes.is_empty() {
        return Vec::new();
    }
    nodes.extend(clpc_name.map(|name| name.to_vec()));
    let mut info = vec![0; DEVICE_INFO_SIZE];
    for (n, name) in domains.iter().take(DOMAIN_SLOTS).enumerate() {
        let at = n * DOMAIN_RECORD;
        info[at..at + name.len()].copy_from_slice(name);
        for e in 0..DOMAIN_ENTRIES {
            let entry = at + DOMAIN_NAME + e * DOMAIN_ENTRY;
            info[entry..entry + 4].copy_from_slice(&[b'd', b'0' + n as u8, b'0' + e as u8, b'x']);
            let number = 0x100 + 0x10 * n as u16 + e as u16;
            info[entry + 8..entry + 10].copy_from_slice(&number.to_le_bytes());
        }
    }
    let slots = (DEVICE_INFO_SIZE - NODES) / NODE_RECORD - 1;
    for (n, name) in nodes.iter().take(slots).enumerate() {
        let at = NODES + n * NODE_RECORD;
        info[at..at + name.len()].copy_from_slice(name);
    }
    info
}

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
/// `Startup`, and the count of RTKit's warm starts that it followed.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PmpState {
    pub announced: Option<u64>,
    #[serde(default)]
    pub resumed: u64,
}

/// The PMP's firmware on endpoint 0x20.
#[derive(Debug, Default)]
pub struct Pmp {
    state: PmpState,
    logged: BTreeSet<u64>,
    id: String,
    /// The physical page number that `Configure_Ack` names.
    info_page: u64,
    /// What the model writes at [`DEVICE_INFO`] of the shared memory of
    /// `Configure` ([`device_information`]); nothing when empty.
    device_info: Vec<u8>,
}

impl Pmp {
    /// The firmware, naming the page at the physical address `info_page`
    /// in `Configure_Ack`, and writing `device_info` into the shared memory
    /// of `Configure` at [`DEVICE_INFO`] before it.
    pub fn new(id: impl Into<String>, info_page: u64, device_info: Vec<u8>) -> Self {
        Self {
            id: id.into(),
            info_page: info_page / PAGE,
            device_info,
            ..Self::default()
        }
    }

    /// `Startup`, when the AP has started the endpoint in this context of
    /// RTKit and it was not sent in it yet.
    pub fn poll(&mut self, rtkit: &mut Rtkit) {
        let epoch = rtkit.epoch();
        if rtkit.resumed() != self.state.resumed {
            // A warm start: the conversation goes on.
            self.state.resumed = rtkit.resumed();
            self.state.announced = self.state.announced.map(|_| epoch);
        }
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
                // The field is the shared memory's address through
                // `dart-pmp` (T12 of MC6-REPORT.md).
                let at = (msg & FIELDS) + DEVICE_INFO;
                if !self.device_info.is_empty() && !rtkit.dma(at, &self.device_info) {
                    log::warn!(
                        "{}: the device information at {at:#x} of the shared memory could \
                         not be written",
                        self.id
                    );
                }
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
