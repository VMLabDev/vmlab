//! The Interrupt Translation Service of a GICv3 (phase-aarch64-v8x
//! DESIGN.md V7): the command queue, the device, collection and interrupt
//! translation tables in guest memory, and `GITS_TRANSLATER`, which turns a
//! message of a PCI function into an LPI of a redistributor of [`Gicv3`].
//!
//! Sources: the Arm Generic Interrupt Controller Architecture Specification,
//! GIC architecture version 3 and version 4 (Arm IHI 0069), chapters 5 and
//! 6 (the ITS, its commands and its tables) and 12 (its registers), and the
//! answers of the ITS of a running QEMU 11.1.3 with
//! `-machine virt,gic-version=3` over qtest: the reset values and write
//! masks of the registers below. No QEMU source was read.
//!
//! What the specification leaves to the implementation, and this model
//! chooses:
//!
//! - `GITS_TYPER` is QEMU's: physical LPIs, an ITT entry of 12 bytes, 16
//!   EventID, DeviceID and collection ID bits (CIL), and a target address
//!   that is the processor number of a redistributor (PTA 0). `GITS_BASER0`
//!   is the device table and `GITS_BASER1` the collection table, both of
//!   8-byte entries, flat or two-level (`Indirect`), in pages of 4, 16 or
//!   64 KiB. The other six read 0.
//! - The entries are this model's: a device table entry is the valid bit,
//!   the EventID bits less one at bits 5:1 and the ITT address at bits
//!   51:8. A collection table entry is the valid bit and the processor
//!   number at bits 31:16. An ITT entry is the valid bit, the LPI at bits
//!   31:8 and the collection at bits 47:32 of its first 8 bytes.
//! - Nothing is cached: each command and each message reads the tables.
//! - The commands run when `GITS_CWRITER` is written, or when the ITS is
//!   enabled with commands waiting, before the write returns.
//!   `GITS_CTLR.Quiescent` reads 1. A command that names what is not
//!   mapped, or an ID out of range, does nothing, and the queue goes on
//!   (no stall). The commands of GICv4 do nothing.
//! - A message whose DeviceID, EventID or collection is not mapped is
//!   dropped, as is one that arrives while the ITS is disabled. A write of
//!   a CPU to `GITS_TRANSLATER` is a message of DeviceID 0.

use std::sync::Arc;

use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use vm_memory::{Bytes, GuestAddress};

use crate::gicv3::{Gicv3, ID_BITS, LPI_BASE};
use crate::lock_order::{Ordered, Rank};
use crate::{BusDevice, DeviceError, GuestMemory, MsiMessage, MsiSink, Resettable, Snapshot};

/// The two 64 KiB frames of the ITS: its control frame, then its
/// translation frame.
pub const SIZE: u64 = 0x2_0000;
/// `GITS_TRANSLATER`, in the translation frame.
pub const TRANSLATER: u64 = 0x1_0040;

const SNAPSHOT_MAGIC: &[u8; 5] = b"GITS\x01";

const IIDR: u32 = 0x43b;
/// `GITS_TYPER` of QEMU: Physical, ITT_entry_size 11 (12 bytes), IDbits 15,
/// Devbits 15, CIDbits 15 and CIL.
const TYPER: u64 = 0x1f_0001_efb1;
const ITT_ENTRY: u64 = 12;
const CTLR_ENABLED: u32 = 1;
const CTLR_QUIESCENT: u32 = 1 << 31;
/// The bits of `GITS_CBASER` that a write keeps: Valid, the two cache
/// fields, the address (51:12), Shareability and Size.
const CBASER_MASK: u64 = 0xb8ef_ffff_ffff_fcff;
/// The offset field of `GITS_CWRITER` and `GITS_CREADR` (19:5).
const QUEUE_OFFSET: u64 = 0xf_ffe0;
/// The bits of a `GITS_BASER` that a write keeps: Valid, Indirect, the two
/// cache fields and everything below the entry size.
const BASER_MASK: u64 = 0xf8e0_ffff_ffff_ffff;
const BASER_VALID: u64 = 1 << 63;
const BASER_INDIRECT: u64 = 1 << 62;
/// The device table: Type 1, Entry_Size 7 (8 bytes), pages of 64 KiB.
const BASER_DEVICES: u64 = 0x0107_0000_0000_0200;
/// The collection table: Type 4, Entry_Size 7, pages of 64 KiB.
const BASER_COLLECTIONS: u64 = 0x0407_0000_0000_0200;
const BASERS: usize = 8;
/// The size of an entry of the device and collection tables.
const TABLE_ENTRY: u64 = 8;
const VALID: u64 = 1;
/// The ITT address of a device table entry, and of `MAPD` (51:8).
const ITT_ADDRESS: u64 = 0x000f_ffff_ffff_ff00;

/// The ID registers from 0xffd0: PIDR4 to 7, PIDR0 to 3 and CIDR0 to 3.
const IDS: [u8; 12] = [0x44, 0, 0, 0, 0x94, 0xb4, 0x3b, 0, 0x0d, 0xf0, 0x05, 0xb1];

/// The commands (Arm IHI 0069, 5.3).
mod command {
    pub const MOVI: u8 = 0x01;
    pub const INT: u8 = 0x03;
    pub const CLEAR: u8 = 0x04;
    pub const SYNC: u8 = 0x05;
    pub const MAPD: u8 = 0x08;
    pub const MAPC: u8 = 0x09;
    pub const MAPTI: u8 = 0x0a;
    pub const MAPI: u8 = 0x0b;
    pub const INV: u8 = 0x0c;
    pub const INVALL: u8 = 0x0d;
    pub const MOVALL: u8 = 0x0e;
    pub const DISCARD: u8 = 0x0f;
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
struct State {
    enabled: bool,
    cbaser: u64,
    cwriter: u64,
    creadr: u64,
    baser: [u64; BASERS],
}

impl State {
    fn reset() -> Self {
        let mut baser = [0; BASERS];
        baser[0] = BASER_DEVICES;
        baser[1] = BASER_COLLECTIONS;
        Self {
            enabled: false,
            cbaser: 0,
            cwriter: 0,
            creadr: 0,
            baser,
        }
    }
}

/// An interrupt translation entry: the LPI and its collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Translation {
    intid: u32,
    collection: u16,
}

struct Inner {
    id: String,
    gic: Arc<Mutex<Gicv3>>,
    memory: GuestMemory,
    state: Mutex<State>,
}

/// The ITS. A clone is a handle onto the same one: the bus has one, and
/// each PCI function has one in its [`ItsMsi`].
#[derive(Clone)]
pub struct Its(Arc<Inner>);

impl Its {
    /// The ITS of `gic`, whose tables are in `memory`. The controller gets
    /// that memory too, for its LPI tables.
    pub fn new(id: impl Into<String>, gic: Arc<Mutex<Gicv3>>, memory: GuestMemory) -> Self {
        Gicv3::lock(&gic).attach_memory(memory.clone());
        Self(Arc::new(Inner {
            id: id.into(),
            gic,
            memory,
            state: Mutex::new(State::reset()),
        }))
    }

    /// The sink of the messages of the PCI function with the requester ID
    /// `device`, whose `msi-map` makes it that DeviceID. `translater` is the
    /// guest address of `GITS_TRANSLATER`.
    pub fn sink(&self, translater: u64, device: u32) -> ItsMsi {
        ItsMsi {
            its: self.clone(),
            translater,
            device,
        }
    }

    /// A message of `device` with `event`: the LPI that the tables give it
    /// goes pending in the redistributor of its collection.
    pub fn translate(&self, device: u32, event: u32) {
        let state = self.state();
        if !state.enabled {
            return;
        }
        if let Some((cpu, translation)) = self.route(&state, device, event) {
            self.controller().set_lpi(cpu, translation.intid, true);
        }
    }

    // ---- the locks, in the order of `lock_order.rs` ---------------------

    /// The lock of the state of the ITS: the first of the order. No thread
    /// that holds the controller takes it.
    fn state(&self) -> Ordered<MutexGuard<'_, State>> {
        Ordered::take(Rank::Its, || self.0.state.lock())
    }

    /// The lock of the controller, which the ITS takes after its own.
    fn controller(&self) -> Ordered<MutexGuard<'_, Gicv3>> {
        Gicv3::lock(&self.0.gic)
    }

    // ---- the tables in guest memory -------------------------------------

    fn load(&self, at: u64) -> Option<u64> {
        self.0.memory.read_obj::<u64>(GuestAddress(at)).ok()
    }

    fn store(&self, at: u64, value: u64) {
        let _ = self.0.memory.write_obj(value, GuestAddress(at));
    }

    /// The address of entry `id` of the table of `baser`, flat or two-level.
    fn entry(&self, baser: u64, id: u64) -> Option<u64> {
        if baser & BASER_VALID == 0 {
            return None;
        }
        let page: u64 = match (baser >> 8) & 3 {
            0 => 0x1000,
            1 => 0x4000,
            2 => 0x1_0000,
            _ => return None,
        };
        let mut base = baser & 0x0000_ffff_ffff_f000 & !(page - 1);
        if page == 0x1_0000 {
            // Bits 15:12 of a table of 64 KiB pages are bits 51:48.
            base |= (baser >> 12 & 0xf) << 48;
        }
        let bytes = ((baser & 0xff) + 1) * page;
        let offset = id * TABLE_ENTRY;
        if baser & BASER_INDIRECT == 0 {
            return (offset < bytes).then_some(base + offset);
        }
        // A two-level table: 8-byte level 1 entries, each with a page of
        // entries.
        let index = offset / page;
        if index * 8 >= bytes {
            return None;
        }
        let level1 = self.load(base + index * 8)?;
        if level1 & BASER_VALID == 0 {
            return None;
        }
        let level2 = level1 & 0x000f_ffff_ffff_f000 & !(page - 1);
        Some(level2 + offset % page)
    }

    fn device_entry(&self, state: &State, device: u32) -> Option<u64> {
        if device >= 1 << ID_BITS {
            return None;
        }
        self.entry(state.baser[0], u64::from(device))
    }

    fn collection_entry(&self, state: &State, collection: u16) -> Option<u64> {
        self.entry(state.baser[1], u64::from(collection))
    }

    /// The ITT address and the EventID bits of a mapped device.
    fn device(&self, state: &State, device: u32) -> Option<(u64, u32)> {
        let entry = self.load(self.device_entry(state, device)?)?;
        (entry & VALID != 0).then(|| (entry & ITT_ADDRESS, ((entry >> 1) & 0x1f) as u32 + 1))
    }

    /// The address of the ITT entry of `event` of a mapped device.
    fn translation_entry(&self, state: &State, device: u32, event: u32) -> Option<u64> {
        let (itt, bits) = self.device(state, device)?;
        (u64::from(event) < 1u64 << bits).then(|| itt + u64::from(event) * ITT_ENTRY)
    }

    fn translation(&self, state: &State, device: u32, event: u32) -> Option<Translation> {
        let entry = self.load(self.translation_entry(state, device, event)?)?;
        (entry & VALID != 0).then_some(Translation {
            intid: ((entry >> 8) & 0xff_ffff) as u32,
            collection: (entry >> 32) as u16,
        })
    }

    /// The processor number that a mapped collection targets.
    fn target(&self, state: &State, collection: u16) -> Option<usize> {
        let entry = self.load(self.collection_entry(state, collection)?)?;
        (entry & VALID != 0).then_some(((entry >> 16) & 0xffff) as usize)
    }

    /// The CPU and the translation of `event` of `device`.
    fn route(&self, state: &State, device: u32, event: u32) -> Option<(usize, Translation)> {
        let translation = self.translation(state, device, event)?;
        Some((self.target(state, translation.collection)?, translation))
    }

    // ---- the command queue ----------------------------------------------

    /// Run the commands from `GITS_CREADR` to `GITS_CWRITER`.
    fn process(&self, state: &mut State) {
        if !state.enabled || state.cbaser & BASER_VALID == 0 {
            return;
        }
        let size = ((state.cbaser & 0xff) + 1) * 0x1000;
        let base = state.cbaser & 0x000f_ffff_ffff_f000;
        if state.cwriter >= size || state.creadr >= size {
            return;
        }
        while state.creadr != state.cwriter {
            let at = base + state.creadr;
            let mut words = [0u64; 4];
            for (index, word) in words.iter_mut().enumerate() {
                *word = self.load(at + index as u64 * 8).unwrap_or(0);
            }
            self.execute(state, words);
            state.creadr = (state.creadr + 32) % size;
        }
    }

    fn execute(&self, state: &State, words: [u64; 4]) {
        let device = (words[0] >> 32) as u32;
        let event = words[1] as u32;
        let cpus = self.controller().cpus();
        // The processor number of a target address (PTA 0), bits 51:16.
        let processor = |word: u64| ((word >> 16) & 0xf_ffff_ffff) as usize;
        match words[0] as u8 {
            command::MAPD => {
                let Some(at) = self.device_entry(state, device) else {
                    return;
                };
                let bits = words[1] & 0x1f;
                let entry = if words[2] >> 63 != 0 {
                    if bits + 1 > u64::from(ID_BITS) {
                        return;
                    }
                    VALID | bits << 1 | (words[2] & ITT_ADDRESS)
                } else {
                    0
                };
                self.store(at, entry);
            }
            command::MAPC => {
                let collection = words[2] as u16;
                let Some(at) = self.collection_entry(state, collection) else {
                    return;
                };
                let target = processor(words[2]);
                let entry = if words[2] >> 63 != 0 {
                    if target >= cpus {
                        return;
                    }
                    VALID | (target as u64) << 16
                } else {
                    0
                };
                self.store(at, entry);
            }
            code @ (command::MAPTI | command::MAPI) => {
                let intid = if code == command::MAPTI {
                    (words[1] >> 32) as u32
                } else {
                    event
                };
                let collection = words[2] as u16;
                if !(LPI_BASE..1 << ID_BITS).contains(&intid) {
                    return;
                }
                if let Some(at) = self.translation_entry(state, device, event) {
                    let entry = VALID | u64::from(intid) << 8 | u64::from(collection) << 32;
                    self.store(at, entry);
                }
            }
            command::MOVI => {
                let collection = words[2] as u16;
                let (Some(at), Some((from, translation)), Some(to)) = (
                    self.translation_entry(state, device, event),
                    self.route(state, device, event),
                    self.target(state, collection),
                ) else {
                    return;
                };
                let entry = VALID | u64::from(translation.intid) << 8 | u64::from(collection) << 32;
                self.store(at, entry);
                self.controller().move_lpi(from, to, translation.intid);
            }
            command::DISCARD => {
                let Some(at) = self.translation_entry(state, device, event) else {
                    return;
                };
                if let Some((cpu, translation)) = self.route(state, device, event) {
                    self.controller().set_lpi(cpu, translation.intid, false);
                }
                self.store(at, 0);
            }
            code @ (command::INT | command::CLEAR) => {
                if let Some((cpu, translation)) = self.route(state, device, event) {
                    let pending = code == command::INT;
                    self.controller().set_lpi(cpu, translation.intid, pending);
                }
            }
            command::INV => {
                if let Some((cpu, _)) = self.route(state, device, event) {
                    self.controller().invalidate(cpu);
                }
            }
            command::INVALL => {
                if let Some(cpu) = self.target(state, words[2] as u16) {
                    self.controller().invalidate(cpu);
                }
            }
            command::MOVALL => {
                let (from, to) = (processor(words[2]), processor(words[3]));
                self.controller().move_all_lpis(from, to);
            }
            // SYNC has nothing to wait for: every command is done when it
            // is read.
            command::SYNC => {}
            _ => {}
        }
    }

    // ---- the registers --------------------------------------------------

    fn read_register(&self, offset: u64) -> u64 {
        let state = self.state();
        match offset {
            0x0000 => u64::from(CTLR_QUIESCENT | u32::from(state.enabled)),
            0x0004 => u64::from(IIDR),
            0x0008 => TYPER,
            0x000c => TYPER >> 32,
            0x0080 => state.cbaser,
            0x0084 => state.cbaser >> 32,
            0x0088 => state.cwriter,
            0x008c => state.cwriter >> 32,
            0x0090 => state.creadr,
            0x0094 => state.creadr >> 32,
            0x0100..=0x013c => {
                let value = state.baser[((offset - 0x100) / 8) as usize];
                if offset & 4 == 0 { value } else { value >> 32 }
            }
            0xffd0..=0xfffc => u64::from(IDS[((offset - 0xffd0) / 4) as usize]),
            _ => 0,
        }
    }

    /// A write of `value` to the register at `offset`: `wide` is a 64-bit
    /// access of a 64-bit register, else the 32-bit half at `offset`.
    fn write_register(&self, offset: u64, value: u64, wide: bool) {
        let mut state = self.state();
        let merge = |old: u64, mask: u64| {
            let new = if wide {
                value
            } else if offset & 4 == 0 {
                (old & !0xffff_ffff) | (value & 0xffff_ffff)
            } else {
                (old & 0xffff_ffff) | value << 32
            };
            (old & !mask) | (new & mask)
        };
        match offset & !4 {
            0x0000 if offset == 0 => {
                let enable = value as u32 & CTLR_ENABLED != 0;
                if enable != state.enabled {
                    state.enabled = enable;
                    self.process(&mut state);
                }
            }
            0x0080 if !state.enabled => {
                state.cbaser = merge(state.cbaser, CBASER_MASK);
                state.creadr = 0;
            }
            0x0088 => {
                state.cwriter = merge(state.cwriter, QUEUE_OFFSET);
                self.process(&mut state);
            }
            0x0100..=0x0108 if !state.enabled => {
                let index = ((offset - 0x100) / 8) as usize;
                state.baser[index] = merge(state.baser[index], BASER_MASK);
            }
            0x10040 if offset == TRANSLATER => {
                drop(state);
                self.translate(0, value as u32);
            }
            _ => {}
        }
    }
}

impl BusDevice for Its {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = match data.len() {
            8 if offset & 7 == 0 => {
                self.read_register(offset) & 0xffff_ffff | self.read_register(offset + 4) << 32
            }
            4 if offset & 3 == 0 => self.read_register(offset) & 0xffff_ffff,
            _ => 0,
        };
        for (byte, value) in data.iter_mut().zip(value.to_le_bytes()) {
            *byte = value;
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut bytes = [0; 8];
        for (byte, value) in bytes.iter_mut().zip(data) {
            *byte = *value;
        }
        let value = u64::from_le_bytes(bytes);
        match data.len() {
            8 if offset & 7 == 0 => self.write_register(offset, value, true),
            4 if offset & 3 == 0 => self.write_register(offset, value, false),
            // `GITS_TRANSLATER` takes a 16-bit write too.
            2 if offset == TRANSLATER => self.write_register(offset, value, false),
            _ => {}
        }
    }
}

impl Resettable for Its {
    fn reset(&mut self) -> Result<(), DeviceError> {
        *self.state() = State::reset();
        Ok(())
    }
}

impl Snapshot for Its {
    fn state_id(&self) -> String {
        self.0.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut bytes = SNAPSHOT_MAGIC.to_vec();
        bytes.extend(
            serde_json::to_vec(&*self.state())
                .map_err(|error| DeviceError::State(error.to_string()))?,
        );
        Ok(bytes)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |what: &str| DeviceError::State(format!("{}: {what}", self.0.id));
        let Some(body) = bytes.strip_prefix(SNAPSHOT_MAGIC) else {
            return Err(invalid("invalid ITS state or version"));
        };
        let state: State =
            serde_json::from_slice(body).map_err(|error| invalid(&error.to_string()))?;
        let reset = State::reset();
        let fixed = !BASER_MASK;
        if state
            .baser
            .iter()
            .zip(reset.baser)
            .any(|(value, reset)| value & fixed != reset & fixed || (reset == 0 && *value != 0))
            || state.cwriter & !QUEUE_OFFSET != 0
            || state.creadr & !QUEUE_OFFSET != 0
            || state.cbaser & !CBASER_MASK != 0
        {
            return Err(invalid("a register of the ITS is out of range"));
        }
        *self.state() = state;
        Ok(())
    }
}

/// The [`MsiSink`] of one PCI function behind the ITS: a message to
/// `GITS_TRANSLATER` is translated with the DeviceID of the function, and
/// a message to another address reaches nothing.
pub struct ItsMsi {
    its: Its,
    translater: u64,
    device: u32,
}

impl MsiSink for ItsMsi {
    fn signal(&self, msg: MsiMessage) {
        if msg.address == self.translater {
            self.its.translate(self.device, msg.data);
        }
    }
}

#[cfg(test)]
#[path = "gicv3_its_tests.rs"]
mod tests;
