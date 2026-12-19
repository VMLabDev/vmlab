//! The AES accelerator of the Apple M1 (phase macos-m1, card MC6y, stop
//! Y1): `aes,s8000` at the first `reg` of `/arm-io/aes` in the tree of
//! the J274, behind stream 1 of `dart-sio` (the `reg` of the tree's node
//! `mapper-aes`).
//!
//! The 13.5 kernel reaches it right after it mounts its root: its driver
//! waits for the status to say that the hardware is seeded, then encrypts
//! with a key of the hardware and waits for the interrupt of a barrier. With no device here the status reads 0 and the kernel stops.
//!
//! Sources: T2, m1n1 (`proxyclient/m1n1/hw/aes.py`, read for the facts of
//! the registers and of the command words, nothing copied): CONTROL at
//! +0x08 (start, stop, clear the FIFO, reset), the interrupt status at
//! +0x18 and its enable at +0x1c, the FIFO status at +0x24, the command
//! FIFO at +0x200, and the commands by the opcode in bits 31 to 28 of
//! their first word: SET_KEY (1), SET_IV (2), CRYPT (5), GET_IV (6),
//! BARRIER (8), with the fields named below. `proxyclient/experiments/
//! aes.py` of the same tree: the key and the IV follow their command as
//! big-endian words, CRYPT is followed by a word of upper address bits,
//! the source and the destination, both bus addresses of the DART, and a
//! key of the hardware has no key words. FIPS 197 and NIST SP 800-38A for
//! the cipher (`cipher.rs`).
//!
//! *Measured* on the 13.5 kernel (card MC6y, by which reads end its wait
//! and by the count of words it writes; no value of its writes is here):
//!
//! - The status at +0x0c: the kernel goes on only when bits 7 to 13 are
//!   all set ([`STATUS_SEEDED`]). The model says them from power-on.
//! - GET_IV is followed by one word, a bus address: the model writes the
//!   16 bytes of the slot's IV there (*inferred*: m1n1 names the opcode
//!   and no operand).
//! - The kernel writes +0x20 once before it starts the device: the model
//!   keeps the word and reads it back, and gives it no meaning.
//! - +0x30 ([`BARRIER_TAG`], card MC6z, stop Y9; m1n1 names no register
//!   there): after the interrupt of a BARRIER the kernel reads it one
//!   time, and it goes on only when the register reads the bits of that
//!   BARRIER below its interrupt bit. With 0 there the driver waits for
//!   ever, and the thread that boots the system waits behind it. With a
//!   value of no barrier it reads the register in a loop. The width of
//!   the field is *inferred*: every bit below the interrupt bit.
//!
//! What the model does:
//!
//! - The command FIFO holds words until the device is started; started,
//!   it runs each command as soon as its last word is written.
//! - Two key slots and four IV slots. A software key is 16, 24 or 32
//!   bytes by KEYLEN. A key of the hardware (UID, GID0, GID1) is a key
//!   **of ours** ([`hardware_key`]): the keys of a Mac are in no file and
//!   no source, and what this machine encrypts with them matches no Mac.
//! - CRYPT reads LEN bytes at the source through the DART, runs them
//!   through the key in its mode (ECB, CBC, CTR) with the IV of its slot,
//!   leaves the next IV in the slot and writes the result at the
//!   destination. A length that is no multiple of a block, or an unknown
//!   opcode, sets `UNKNOWN_COMMAND`; a slot with no key sets the slot's
//!   `EMPTY` bit. The word of upper address bits must be 0: a bus address
//!   of the DART has 32 bits.
//! - BARRIER with its interrupt bit sets `FLAG` and leaves its lower bits
//!   in [`BARRIER_TAG`]. The line is high while a
//!   bit of the status is enabled. A write of 1 clears a status bit.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

pub mod cipher;

use cipher::{BLOCK, Key, Mode};

/// The size of the register block (the tree's `reg`).
pub const SIZE: u64 = 0x4000;

pub const CONTROL: u64 = 0x08;
pub const STATUS: u64 = 0x0c;
pub const IRQ_STATUS: u64 = 0x18;
pub const IRQ_ENABLE: u64 = 0x1c;
/// Written once by the 13.5 kernel before the start; kept, no meaning.
pub const UNNAMED_20: u64 = 0x20;
pub const FIFO_STATUS: u64 = 0x24;
/// The bits below the interrupt bit of the last BARRIER that raised the
/// interrupt (*measured*, card MC6z).
pub const BARRIER_TAG: u64 = 0x30;
pub const CMD_FIFO: u64 = 0x200;

pub const CONTROL_START: u32 = 1 << 0;
pub const CONTROL_STOP: u32 = 1 << 1;
pub const CONTROL_CLEAR_FIFO: u32 = 1 << 2;
pub const CONTROL_RESET: u32 = 1 << 3;

/// The bits of the status that the 13.5 kernel waits for (*measured*).
pub const STATUS_SEEDED: u32 = 0x7f << 7;

pub const IRQ_FIFO_OVERFLOW: u32 = 1 << 1;
pub const IRQ_UNKNOWN_COMMAND: u32 = 1 << 2;
pub const IRQ_FLAG: u32 = 1 << 5;
pub const IRQ_KEY0_EMPTY: u32 = 1 << 11;
pub const IRQ_KEY1_EMPTY: u32 = 1 << 17;

pub const FIFO_EMPTY: u32 = 1 << 1;
pub const FIFO_FULL: u32 = 1 << 2;
pub const FIFO_LEVEL_SHIFT: u32 = 8;
/// The words that the FIFO holds while the device is stopped.
pub const FIFO_WORDS: usize = 128;

pub const OPCODE_SHIFT: u32 = 28;
pub const OP_SET_KEY: u32 = 1;
pub const OP_SET_IV: u32 = 2;
pub const OP_CRYPT: u32 = 5;
pub const OP_GET_IV: u32 = 6;
pub const OP_BARRIER: u32 = 8;

/// SET_KEY: the slot in bit 27, the key in bits 26 to 24 (0 is a
/// software key), the length in bits 23 and 22, the direction in bit 20
/// and the mode in bits 17 and 16.
pub const KEY_SLOT_SHIFT: u32 = 27;
pub const KEY_SELECT_SHIFT: u32 = 24;
pub const KEY_LEN_SHIFT: u32 = 22;
pub const KEY_ENCRYPT: u32 = 1 << 20;
pub const KEY_MODE_SHIFT: u32 = 16;
pub const SELECT_SOFTWARE: u32 = 0;
pub const SELECT_UID: u32 = 1;
pub const SELECT_GID0: u32 = 2;
pub const SELECT_GID1: u32 = 3;
/// SET_IV and GET_IV: the slot in bits 27 and 26.
pub const IV_SLOT_SHIFT: u32 = 26;
/// CRYPT: the key slot in bit 27, the IV slot in bits 26 and 25, the
/// length in bits 24 to 0.
pub const CRYPT_IV_SLOT_SHIFT: u32 = 25;
pub const CRYPT_LEN: u32 = (1 << 25) - 1;
/// BARRIER: raise the interrupt.
pub const BARRIER_IRQ: u32 = 1 << 27;
/// BARRIER: the bits that [`BARRIER_TAG`] reads after the interrupt.
pub const BARRIER_TAG_BITS: u32 = BARRIER_IRQ - 1;

/// A read and a write of the device's bus address space: stream 1 of
/// `dart-sio`. `false`: the address is not mapped.
pub type DmaRead = Arc<dyn Fn(u64, &mut [u8]) -> bool + Send + Sync>;
pub type DmaWrite = Arc<dyn Fn(u64, &[u8]) -> bool + Send + Sync>;

/// The key of the hardware that SET_KEY selects with `select`, 32 bytes
/// **of ours**: a text of ours, with the selector in the first byte, so
/// that the keys differ at every length. It is the key of no Mac.
pub fn hardware_key(select: u32) -> [u8; 32] {
    let mut key = *b" vmlab-hv apple aes hardware key";
    key[0] = select as u8;
    key
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Slot {
    key: Vec<u8>,
    encrypt: bool,
    mode: Mode,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct State {
    started: bool,
    irq_status: u32,
    irq_enable: u32,
    unnamed_20: u32,
    /// Absent in a snapshot from before the register: 0, as at power-on.
    #[serde(default)]
    barrier_tag: u32,
    fifo: VecDeque<u32>,
    keys: [Option<Slot>; 2],
    ivs: [[u8; BLOCK]; 4],
}

/// The AES accelerator.
pub struct Aes {
    name: String,
    state: State,
    read: DmaRead,
    write: DmaWrite,
    irq: Option<Arc<dyn IrqLine>>,
    level: bool,
}

impl Aes {
    /// The device `name`, reading and writing its data through `read` and
    /// `write`.
    pub fn new(name: impl Into<String>, read: DmaRead, write: DmaWrite) -> Self {
        Self {
            name: name.into(),
            state: State::default(),
            read,
            write,
            irq: None,
            level: false,
        }
    }

    /// Wire the IRQ line.
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.level = false;
        self.drive();
    }

    fn drive(&mut self) {
        let level = self.state.irq_status & self.state.irq_enable != 0;
        if let Some(irq) = &self.irq
            && level != self.level
        {
            self.level = level;
            irq.set_level(level);
        }
    }

    /// The words of the command whose first word is `word`, with it.
    /// `None`: no command of the model.
    fn words_of(word: u32) -> Option<usize> {
        match word >> OPCODE_SHIFT {
            OP_SET_KEY => Some(match (word >> KEY_SELECT_SHIFT) & 7 {
                // A software key follows its command; 3 is no length.
                SELECT_SOFTWARE => match (word >> KEY_LEN_SHIFT) & 3 {
                    0 => 1 + 4,
                    1 => 1 + 6,
                    2 => 1 + 8,
                    _ => return None,
                },
                _ => 1,
            }),
            OP_SET_IV => Some(1 + 4),
            // The upper address bits, the source, the destination.
            OP_CRYPT => Some(1 + 3),
            // The address that takes the IV.
            OP_GET_IV => Some(1 + 1),
            OP_BARRIER => Some(1),
            _ => None,
        }
    }

    /// Run every whole command of the FIFO.
    fn run(&mut self) {
        while self.state.started {
            let Some(&first) = self.state.fifo.front() else {
                break;
            };
            let Some(count) = Self::words_of(first) else {
                log::debug!("{}: a word that starts no command", self.name);
                self.state.fifo.pop_front();
                self.state.irq_status |= IRQ_UNKNOWN_COMMAND;
                continue;
            };
            if self.state.fifo.len() < count {
                break;
            }
            let words: Vec<u32> = self.state.fifo.drain(..count).collect();
            self.command(&words);
        }
        self.drive();
    }

    fn command(&mut self, words: &[u32]) {
        let first = words[0];
        let big_endian = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_be_bytes()).collect()
        };
        match first >> OPCODE_SHIFT {
            OP_SET_KEY => {
                let slot = ((first >> KEY_SLOT_SHIFT) & 1) as usize;
                let select = (first >> KEY_SELECT_SHIFT) & 7;
                let len = match (first >> KEY_LEN_SHIFT) & 3 {
                    0 => 16,
                    1 => 24,
                    2 => 32,
                    _ => 0,
                };
                let mode = match (first >> KEY_MODE_SHIFT) & 3 {
                    0 => Some(Mode::Ecb),
                    1 => Some(Mode::Cbc),
                    2 => Some(Mode::Ctr),
                    _ => None,
                };
                let key = match select {
                    SELECT_SOFTWARE => Some(big_endian(&words[1..])),
                    SELECT_UID | SELECT_GID0 | SELECT_GID1 if len != 0 => {
                        Some(hardware_key(select)[..len].to_vec())
                    }
                    _ => None,
                };
                log::trace!(
                    "{}: SET_KEY slot {slot}, key {select}, {len} bytes, mode {mode:?}",
                    self.name
                );
                // A key or a mode that the model does not have leaves the
                // slot empty: a CRYPT with it says so.
                self.state.keys[slot] = key.zip(mode).map(|(key, mode)| Slot {
                    key,
                    encrypt: first & KEY_ENCRYPT != 0,
                    mode,
                });
            }
            OP_SET_IV => {
                let slot = ((first >> IV_SLOT_SHIFT) & 3) as usize;
                self.state.ivs[slot].copy_from_slice(&big_endian(&words[1..]));
                log::trace!("{}: SET_IV slot {slot}", self.name);
            }
            OP_CRYPT => self.crypt(first, words[1], words[2], words[3]),
            OP_GET_IV => {
                let slot = ((first >> IV_SLOT_SHIFT) & 3) as usize;
                let iv = self.state.ivs[slot];
                if !(self.write)(u64::from(words[1]), &iv) {
                    log::warn!("{}: GET_IV: the address is not mapped", self.name);
                }
                log::trace!("{}: GET_IV slot {slot}", self.name);
            }
            OP_BARRIER => {
                if first & BARRIER_IRQ != 0 {
                    self.state.barrier_tag = first & BARRIER_TAG_BITS;
                    self.state.irq_status |= IRQ_FLAG;
                }
                log::trace!("{}: BARRIER", self.name);
            }
            _ => unreachable!("words_of names the opcodes"),
        }
    }

    fn crypt(&mut self, first: u32, upper: u32, source: u32, destination: u32) {
        let slot = ((first >> KEY_SLOT_SHIFT) & 1) as usize;
        let iv_slot = ((first >> CRYPT_IV_SLOT_SHIFT) & 3) as usize;
        let len = (first & CRYPT_LEN) as usize;
        log::trace!(
            "{}: CRYPT key slot {slot}, IV slot {iv_slot}, {len} bytes",
            self.name
        );
        if !len.is_multiple_of(BLOCK) || upper != 0 {
            log::debug!(
                "{}: CRYPT of {len} bytes with the upper address word {upper:#x}: refused",
                self.name
            );
            self.state.irq_status |= IRQ_UNKNOWN_COMMAND;
            return;
        }
        let Some(key_slot) = self.state.keys[slot].clone() else {
            self.state.irq_status |= [IRQ_KEY0_EMPTY, IRQ_KEY1_EMPTY][slot];
            return;
        };
        let key = Key::new(&key_slot.key).expect("a slot holds a key of 16, 24 or 32 bytes");
        let mut data = vec![0u8; len];
        if !(self.read)(u64::from(source), &mut data) {
            log::warn!("{}: CRYPT: the source is not mapped", self.name);
            return;
        }
        cipher::crypt(
            &key,
            key_slot.mode,
            key_slot.encrypt,
            &mut self.state.ivs[iv_slot],
            &mut data,
        );
        if !(self.write)(u64::from(destination), &data) {
            log::warn!("{}: CRYPT: the destination is not mapped", self.name);
        }
    }

    pub fn read_register(&self, offset: u64) -> u32 {
        match offset {
            CONTROL => u32::from(self.state.started),
            STATUS => STATUS_SEEDED,
            IRQ_STATUS => self.state.irq_status,
            IRQ_ENABLE => self.state.irq_enable,
            UNNAMED_20 => self.state.unnamed_20,
            BARRIER_TAG => self.state.barrier_tag,
            FIFO_STATUS => {
                let level = self.state.fifo.len();
                ((level as u32) << FIFO_LEVEL_SHIFT)
                    | if level == 0 { FIFO_EMPTY } else { 0 }
                    | if level >= FIFO_WORDS { FIFO_FULL } else { 0 }
            }
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            CONTROL => {
                if value & CONTROL_RESET != 0 {
                    self.state = State::default();
                }
                if value & CONTROL_CLEAR_FIFO != 0 {
                    self.state.fifo.clear();
                }
                if value & CONTROL_STOP != 0 {
                    self.state.started = false;
                }
                if value & CONTROL_START != 0 {
                    self.state.started = true;
                }
            }
            IRQ_STATUS => self.state.irq_status &= !value,
            IRQ_ENABLE => self.state.irq_enable = value,
            UNNAMED_20 => self.state.unnamed_20 = value,
            CMD_FIFO => {
                if self.state.fifo.len() >= FIFO_WORDS {
                    self.state.irq_status |= IRQ_FIFO_OVERFLOW;
                } else {
                    self.state.fifo.push_back(value);
                }
            }
            _ => return,
        }
        self.run();
    }
}

impl BusDevice for Aes {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3).to_le_bytes();
        for (byte, value) in data
            .iter_mut()
            .zip(value.iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut value = [0; 4];
        for (value, byte) in value.iter_mut().zip(data) {
            *value = *byte;
        }
        self.write_register(offset & !3, u32::from_le_bytes(value));
    }
}

impl Resettable for Aes {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        self.drive();
        Ok(())
    }
}

/// The registers, the FIFO and the slots.
impl Snapshot for Aes {
    fn state_id(&self) -> String {
        self.name.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.state_id(), &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = super::load_json(&self.state_id(), state)?;
        let key_fits = |slot: &Option<Slot>| {
            slot.as_ref()
                .is_none_or(|slot| matches!(slot.key.len(), 16 | 24 | 32))
        };
        if state.fifo.len() > FIFO_WORDS || !state.keys.iter().all(key_fits) {
            return Err(DeviceError::State(format!(
                "{}: a FIFO or a key of a size the device does not have",
                self.name
            )));
        }
        self.state = state;
        self.level = self.state.irq_status & self.state.irq_enable == 0;
        self.drive();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
