//! The SPMI controller of the Apple M1 (phase asahi N14, card Z12):
//! `spmi@23d0d9300` of `t8103.dtsi`, compatible `apple,t8103-spmi` and
//! `apple,spmi`, with the PMIC (`pmic.rs`) at slave 0xf of its bus.
//!
//! Sources: W2, m1n1 v1.9.9 (MIT), `src/spmi.c`: the registers of the
//! first generation (the status at +0x00, the command at +0x04, the reply
//! at +0x08), the fields of a command (the opcode in bits 7:0, the slave
//! in bits 14:8, the active bit 15, the register in bits 31:16), of a
//! reply (the same opcode and slave, the acknowledge bit 15, one parity
//! bit for each byte read in bits 31:16) and of the status (the receive
//! FIFO is empty: bit 24, its count of words: bits 23:16; the transmit
//! FIFO is empty: bit 8, its count: bits 7:0), and the SPMI opcodes; W4,
//! Linux's `spmi-apple-controller.c` (a command, its data in words of
//! four bytes after it, a wait for the receive FIFO, the reply's first
//! word, then the data read) and the node of `t8103.dtsi`. Read for facts,
//! nothing copied.
//!
//! What the model does:
//!
//! - A write of the command register starts a command, or gives the next
//!   word of data of the command that waits for its data. A write takes
//!   one data byte for a register write, the count in the opcode for the
//!   extended writes (1 to 16, or 1 to 8 for the long form), and none for
//!   the rest. The command runs when it has its data: the transmit FIFO is
//!   always empty.
//! - The reply goes into the receive FIFO: one word with the opcode and the
//!   slave, then the bytes read, four to a word. A slave that is present
//!   acknowledges a command that reads nothing and sets one parity bit for
//!   each byte that it reads (mark D: the parity is no value of the bus
//!   here, only the mask that m1n1 checks). A slave that is absent answers
//!   nothing but the reply word, with no acknowledge.
//! - The receive FIFO holds [`RX_DEPTH`] words (mark D: no text this card
//!   read gives the depth; the longest reply is 5 words and both drivers
//!   read each reply before the next command). A reply that does not fit
//!   whole is dropped and logged once: the command still runs.
//! - A read of the reply register takes the next word, or reads 0.
//! - The commands that change the power state of a slave (reset, sleep,
//!   shutdown, wakeup) and the zero write are acknowledged and do nothing
//!   (mark D: no guest of this card sends them to the PMIC).
//! - The controller has no interrupt: neither driver waits for one.

use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::apple::pmic::Pmic;
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the block (`reg` of the Linux node).
pub const SIZE: u64 = 0x100;

/// The registers of the first generation.
pub const STATUS: u64 = 0x00;
pub const CMD: u64 = 0x04;
pub const REPLY: u64 = 0x08;

/// The bits of the status.
pub const STATUS_RX_EMPTY: u32 = 1 << 24;
pub const STATUS_TX_EMPTY: u32 = 1 << 8;

/// The words the receive FIFO holds (mark D).
pub const RX_DEPTH: usize = 64;

/// The fields of a command and a reply.
pub const CMD_ACTIVE: u32 = 1 << 15;
pub const REPLY_ACK: u32 = 1 << 15;

/// The opcodes, with the count of bytes in their low bits where they have
/// one.
pub const OPC_EXT_WRITE: u8 = 0x00;
pub const OPC_RESET: u8 = 0x10;
pub const OPC_SLEEP: u8 = 0x11;
pub const OPC_SHUTDOWN: u8 = 0x12;
pub const OPC_WAKEUP: u8 = 0x13;
pub const OPC_EXT_READ: u8 = 0x20;
pub const OPC_EXT_WRITEL: u8 = 0x30;
pub const OPC_EXT_READL: u8 = 0x38;
pub const OPC_WRITE: u8 = 0x40;
pub const OPC_READ: u8 = 0x60;
pub const OPC_ZERO_WRITE: u8 = 0x80;

/// What a command does, decoded from its opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// Write this many bytes from the register on.
    Write(usize),
    /// Read this many bytes from the register on.
    Read(usize),
    /// Reset, sleep, shutdown, wakeup or the zero write: acknowledged.
    Control,
    /// An opcode that the bus does not define.
    Unknown,
}

fn decode(opcode: u8) -> Op {
    match opcode {
        0x00..=0x0f => Op::Write(usize::from(opcode & 0xf) + 1),
        OPC_RESET..=OPC_WAKEUP => Op::Control,
        0x20..=0x2f => Op::Read(usize::from(opcode & 0xf) + 1),
        0x30..=0x37 => Op::Write(usize::from(opcode & 0x7) + 1),
        0x38..=0x3f => Op::Read(usize::from(opcode & 0x7) + 1),
        0x40..=0x5f => Op::Write(1),
        0x60..=0x7f => Op::Read(1),
        0x80..=0xff => Op::Control,
        _ => Op::Unknown,
    }
}

/// A command that waits for its data.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pending {
    command: u32,
    data: Vec<u8>,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    pending: Option<Pending>,
    rx: VecDeque<u32>,
}

/// The SPMI controller with the PMIC on its bus.
pub struct SpmiController {
    state: State,
    pmic: Arc<Mutex<Pmic>>,
    id: String,
    /// Whether a dropped reply was logged.
    overflowed: bool,
}

impl SpmiController {
    /// The controller with `pmic` at its slave address, with the key `id`
    /// for its snapshot section.
    pub fn new(id: impl Into<String>, pmic: Arc<Mutex<Pmic>>) -> Self {
        Self {
            state: State::default(),
            pmic,
            id: id.into(),
            overflowed: false,
        }
    }

    fn status(&self) -> u32 {
        let mut status = STATUS_TX_EMPTY | ((self.state.rx.len() as u32) << 16);
        if self.state.rx.is_empty() {
            status |= STATUS_RX_EMPTY;
        }
        status
    }

    fn command(&mut self, value: u32) {
        let pending = match self.state.pending.take() {
            Some(mut pending) => {
                pending.data.extend_from_slice(&value.to_le_bytes());
                pending
            }
            None => Pending {
                command: value,
                data: Vec::new(),
            },
        };
        let opcode = pending.command as u8;
        if let Op::Write(len) = decode(opcode)
            && pending.data.len() < len
        {
            self.state.pending = Some(pending);
            return;
        }
        self.run(pending);
    }

    fn run(&mut self, pending: Pending) {
        let opcode = pending.command as u8;
        let slave = ((pending.command >> 8) & 0x7f) as u8;
        let register = (pending.command >> 16) as u16;
        let present = slave == crate::apple::pmic::SID;
        let mut reply = u32::from(opcode) | (u32::from(slave) << 8);
        let mut data = Vec::new();
        match decode(opcode) {
            Op::Write(len) if present => {
                // A register write carries its address in the command.
                self.pmic.lock().write(register, &pending.data[..len]);
                reply |= REPLY_ACK;
            }
            Op::Read(len) if present => {
                data = self.pmic.lock().read(register, len);
                reply |= ((1u32 << len) - 1) << 16;
            }
            Op::Control if present => reply |= REPLY_ACK,
            Op::Unknown => {
                log::warn!("{}: an unknown opcode {opcode:#x}", self.id);
            }
            _ => log::warn!(
                "{}: opcode {opcode:#x} to slave {slave:#x}, which is absent",
                self.id
            ),
        }
        let words = 1 + data.len().div_ceil(4);
        if self.state.rx.len() + words > RX_DEPTH {
            if !self.overflowed {
                self.overflowed = true;
                log::warn!("{}: the receive FIFO is full: replies are dropped", self.id);
            }
            return;
        }
        self.state.rx.push_back(reply);
        for word in data.chunks(4) {
            let mut bytes = [0u8; 4];
            bytes[..word.len()].copy_from_slice(word);
            self.state.rx.push_back(u32::from_le_bytes(bytes));
        }
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        match offset {
            STATUS => self.status(),
            REPLY => self.state.rx.pop_front().unwrap_or_default(),
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        if offset == CMD {
            self.command(value);
        }
    }
}

impl BusDevice for SpmiController {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let aligned = offset & !3;
        let value = self.read_register(aligned).to_le_bytes();
        let within = (offset - aligned) as usize;
        for (byte, value) in data
            .iter_mut()
            .zip(value[within.min(4)..].iter().chain(std::iter::repeat(&0)))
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

/// A reset empties the FIFOs. The PMIC is a section of its own.
impl Resettable for SpmiController {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        Ok(())
    }
}

impl Snapshot for SpmiController {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let mut state: State = super::load_json(&self.id, state)?;
        state.rx.truncate(RX_DEPTH);
        self.state = state;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
