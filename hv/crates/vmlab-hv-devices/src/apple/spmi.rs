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
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the block (`reg` of the Linux node).
pub const SIZE: u64 = 0x100;

/// The registers of the first generation.
pub const STATUS: u64 = 0x00;
pub const CMD: u64 = 0x04;
pub const REPLY: u64 = 0x08;

/// The bits of the status.
pub const STATUS_RX_EMPTY: u32 = 1 << 24;
pub const STATUS_TX_EMPTY: u32 = 1 << 8;

/// The words the receive FIFO holds (T1, "FIFOs").
pub const RX_DEPTH: usize = 64;

/// The interrupt areas (T1, "Interrupts"): a word of the mask area has a
/// bit set for each line that reaches the AIC, a word of the flag area has
/// a bit set for each line that triggered, and a write of 1 clears a flag.
/// Words 0 to 7 are the 256 lines of the bus's participants, word
/// [`CONTROLLER_WORD`] the lines of the controller.
pub const IRQ_MASK: u64 = 0x20;
pub const IRQ_FLAG: u64 = 0x60;
pub const IRQ_WORDS: usize = 9;
pub const CONTROLLER_WORD: usize = 8;

/// The lines of the controller, bits of word [`CONTROLLER_WORD`].
/// A command with [`CMD_NOTIFY`] completed and its reply is in the receive
/// FIFO.
pub const IRQ_NOTIFY: u32 = 1 << 0;
/// A read completed with parity failures: both lines trigger.
pub const IRQ_READ_FAIL_1: u32 = 1 << 6;
pub const IRQ_READ_FAIL_2: u32 = 1 << 11;
/// A command that is no read completed and the slave did not acknowledge.
pub const IRQ_ACK_FAIL: u32 = 1 << 7;
/// A read of the reply register while the receive FIFO is empty. A write
/// does not clear it, only a reset.
pub const IRQ_FAIL: u32 = 1 << 27;

/// The action register: a write of bit 0 clears both FIFOs.
pub const ACTION1: u64 = 0xa4;
pub const ACTION1_CLEAR_FIFOS: u32 = 1 << 0;

/// The fields of a command and a reply. Bit 15 of a command is the notify
/// flag of T1, which m1n1's C code calls the active bit and sets in every
/// command.
pub const CMD_NOTIFY: u32 = 1 << 15;
pub const CMD_ACTIVE: u32 = CMD_NOTIFY;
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
    /// The mask and the flag areas. A snapshot from before card #2738 has
    /// none: all lines masked, none triggered.
    #[serde(default)]
    mask: [u32; IRQ_WORDS],
    #[serde(default)]
    flag: [u32; IRQ_WORDS],
}

/// The SPMI controller, with the PMIC on its bus or with no slave.
pub struct SpmiController {
    state: State,
    pmic: Option<Arc<Mutex<Pmic>>>,
    irq: Option<Arc<dyn IrqLine>>,
    /// The level the interrupt line was last given.
    level: bool,
    id: String,
    /// Whether a dropped reply was logged.
    overflowed: bool,
    /// The registers with no model whose first access was logged.
    logged: std::collections::BTreeSet<(u64, bool)>,
}

impl SpmiController {
    /// The controller with `pmic` at its slave address, with the key `id`
    /// for its snapshot section.
    pub fn new(id: impl Into<String>, pmic: Arc<Mutex<Pmic>>) -> Self {
        Self::build(id.into(), Some(pmic))
    }

    /// A controller whose bus has no slave that answers: every command
    /// gets a reply with no acknowledge and no parity bit.
    pub fn without_slaves(id: impl Into<String>) -> Self {
        Self::build(id.into(), None)
    }

    fn build(id: String, pmic: Option<Arc<Mutex<Pmic>>>) -> Self {
        Self {
            state: State::default(),
            pmic,
            irq: None,
            level: false,
            id,
            overflowed: false,
            logged: Default::default(),
        }
    }

    /// The line of the AIC that the controller drives: the second entry of
    /// `interrupts` of its node of the ADT (T1).
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
    }

    /// The line is high while a line is both unmasked and triggered.
    fn update_irq(&mut self) {
        let level = self
            .state
            .mask
            .iter()
            .zip(&self.state.flag)
            .any(|(mask, flag)| mask & flag != 0);
        if let Some(irq) = &self.irq
            && level != self.level
        {
            irq.set_level(level);
        }
        self.level = level;
    }

    fn trigger(&mut self, lines: u32) {
        self.state.flag[CONTROLLER_WORD] |= lines;
        self.update_irq();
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
        let pmic = self
            .pmic
            .clone()
            .filter(|_| slave == crate::apple::pmic::SID);
        let mut reply = u32::from(opcode) | (u32::from(slave) << 8);
        let mut data = Vec::new();
        let mut lines = 0;
        let op = decode(opcode);
        match (op, &pmic) {
            (Op::Write(len), Some(pmic)) => {
                // A register write carries its address in the command.
                pmic.lock().write(register, &pending.data[..len]);
                reply |= REPLY_ACK;
            }
            (Op::Read(len), Some(pmic)) => {
                data = pmic.lock().read(register, len);
                reply |= ((1u32 << len) - 1) << 16;
            }
            (Op::Control, Some(_)) => reply |= REPLY_ACK,
            (Op::Unknown, _) => {
                log::warn!("{}: an unknown opcode {opcode:#x}", self.id);
            }
            // No slave answers. A read still has its data words (T1: the
            // count follows the opcode), with no parity bit; their bytes
            // are 0 here (mark D).
            (Op::Read(len), None) => {
                data = vec![0; len];
                lines |= IRQ_READ_FAIL_1 | IRQ_READ_FAIL_2;
            }
            (Op::Write(_) | Op::Control, None) => lines |= IRQ_ACK_FAIL,
        }
        log::debug!(
            "{}: command: opcode {opcode:#x} slave {slave:#x} parameter {register:#x} notify {} \
             data bytes {}: {}",
            self.id,
            pending.command & CMD_NOTIFY != 0,
            pending.data.len(),
            match (op, pmic.is_some()) {
                (Op::Unknown, _) => "the opcode is unknown",
                (_, true) => "the slave answers",
                (_, false) => "no slave answers",
            }
        );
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
        if pending.command & CMD_NOTIFY != 0 {
            lines |= IRQ_NOTIFY;
        }
        if lines != 0 {
            self.trigger(lines);
        }
    }

    /// The index of the word of an interrupt area at `offset`, if it is one.
    fn irq_word(offset: u64, base: u64) -> Option<usize> {
        let index = offset.checked_sub(base)? / 4;
        (index < IRQ_WORDS as u64).then_some(index as usize)
    }

    /// The first access of each kind to a register with no model is logged.
    fn unknown(&mut self, offset: u64, write: bool) {
        if self.logged.insert((offset, write)) {
            log::info!(
                "{}: the guest {} +{offset:#x}, a register with no model: it reads 0 and a \
                 write is dropped",
                self.id,
                if write { "writes" } else { "reads" }
            );
        }
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        if let Some(index) = Self::irq_word(offset, IRQ_MASK) {
            return self.state.mask[index];
        }
        if let Some(index) = Self::irq_word(offset, IRQ_FLAG) {
            return self.state.flag[index];
        }
        match offset {
            STATUS => self.status(),
            REPLY => match self.state.rx.pop_front() {
                Some(word) => word,
                None => {
                    if self.state.flag[CONTROLLER_WORD] & IRQ_FAIL == 0 {
                        log::warn!(
                            "{}: the guest reads the reply register while the receive FIFO \
                             is empty: the fail line triggers",
                            self.id
                        );
                    }
                    self.trigger(IRQ_FAIL);
                    0
                }
            },
            _ => {
                self.unknown(offset, false);
                0
            }
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        if let Some(index) = Self::irq_word(offset, IRQ_MASK) {
            self.state.mask[index] = value;
            self.update_irq();
        } else if let Some(index) = Self::irq_word(offset, IRQ_FLAG) {
            // A write of 1 clears a flag, but not the fail line's.
            let keep = if index == CONTROLLER_WORD { IRQ_FAIL } else { 0 };
            self.state.flag[index] &= !value | keep;
            self.update_irq();
        } else if offset == CMD {
            self.command(value);
        } else if offset == ACTION1 {
            if value & ACTION1_CLEAR_FIFOS != 0 {
                self.state.pending = None;
                self.state.rx.clear();
            }
            if value & !ACTION1_CLEAR_FIFOS != 0 {
                self.unknown(offset, true);
            }
        } else {
            self.unknown(offset, true);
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
        log::trace!(
            "{}: read +{offset:#x} {} bytes {:#x}",
            self.id,
            data.len(),
            u32::from_le_bytes(value)
        );
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut value = [0; 4];
        for (value, byte) in value.iter_mut().zip(data) {
            *value = *byte;
        }
        let value = u32::from_le_bytes(value);
        log::trace!("{}: write +{offset:#x} {} bytes {value:#x}", self.id, data.len());
        self.write_register(offset & !3, value);
    }
}

/// A reset empties the FIFOs, masks every line and clears every flag. The
/// PMIC is a section of its own.
impl Resettable for SpmiController {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        self.update_irq();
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
        self.update_irq();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
