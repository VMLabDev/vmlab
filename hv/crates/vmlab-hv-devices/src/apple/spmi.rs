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
//! Card #2738 (phase macos-m1, MC6p) adds what macOS's kernel needs of the
//! M1's three controllers, `nub-spmi`, `nub-spmi1` and `aop-spmi1` of the
//! ADT (`spmi,gen1`), each with these registers at the first `reg` of its
//! node. Sources (mark TR): T1, the Asahi documentation at `91f1406b`, the
//! page "SPMI" (the register list, the batches of words in the two FIFOs,
//! the fields of a command and a reply, the basic and the extended
//! register forms, the FIFOs of 64 words with the empty and the full bit,
//! the action register, the interrupt areas and the lines of the
//! controller, and that the second interrupt of the node is the AIC line
//! of interest); T2, m1n1 v1.9.9, `proxyclient/m1n1/hw/spmi1.py` and
//! `spmi.py` (the same registers and fields for the first generation, the
//! names of the controller's lines) and `proxyclient/m1n1/trace/spmi.py`;
//! T4, the Asahi fork of Linux at `asahi-7.3.4-2`,
//! `drivers/spmi/spmi-apple-controller.c` (the mask area at +0x20, the
//! flag area at +0x60, 256 lines of the bus and 32 of the controller, line
//! 256 after a command with bit 15, the flush of the FIFOs at +0xa4) and
//! the binding `apple,spmi.yaml` (one `reg`, one optional interrupt). Read
//! for facts, nothing copied.
//!
//! What the model does:
//!
//! - A write of the command register starts a command, or gives the next
//!   word of data of the command that waits for its data. An extended
//!   write takes the count of bytes in its opcode (1 to 16, or 1 to 8 for
//!   the long form) as words of four bytes after it. Every other command
//!   has no data: a register write, a register read and the zero write
//!   carry the register (5 bits) and the value in the parameter, bits
//!   31:16 of the command, and the opcode of their reply has those in its
//!   low bits (T1). The command runs when it has its data: the transmit
//!   FIFO is always empty.
//! - The reply goes into the receive FIFO: one word with the opcode and the
//!   slave, then the bytes read, four to a word. A slave that is present
//!   acknowledges a command that reads nothing and sets one parity bit for
//!   each byte that it reads (mark D: the parity is no value of the bus
//!   here, only the mask that m1n1 checks). When no slave answers, the
//!   reply has no acknowledge and no parity bit, a read still has its data
//!   words (T1: their count follows the opcode; mark D: they are 0), and
//!   the first command to each such slave is logged.
//! - The receive FIFO holds [`RX_DEPTH`] words (T1), and the status has its
//!   count, the empty bit and the full bit. A reply that does not fit
//!   whole is dropped and logged once: the command still runs (mark D: T1
//!   says the real controller keeps the command in the transmit FIFO until
//!   the reply fits; both open drivers read each reply before the next
//!   command).
//! - A read of the reply register takes the next word. With the FIFO empty
//!   it reads 0 and triggers the fail line, which no write clears.
//! - The commands that change the power state of a slave (reset, sleep,
//!   shutdown, wakeup) are acknowledged and do nothing (mark D: no guest
//!   of this card sends them to the PMIC).
//! - The interrupt areas: seven words of masks at +0x20 and seven of flags
//!   at +0x60. Words 0 to 5 are the lines of the bus's participants, which
//!   keep their mask and which no slave of the model triggers. Word 6 is
//!   the controller's (card #2778: where the ADT of the M1 has its lines,
//!   see [`CONTROLLER_LINE`]): notify (bit 0) after a command with bit 15 whose
//!   reply is in the FIFO, the two read failure lines (bits 6 and 11)
//!   after a read with a parity failure, the acknowledge failure line
//!   (bit 7) after another command that no slave acknowledged, and the
//!   fail line (bit 27). A write of 1 clears a flag, a masked line still
//!   triggers, and the AIC line is high while a line is both unmasked and
//!   triggered. Mark D: every bit of a mask word keeps what is written
//!   (T1 lists the bits that can be set for the third generation only).
//! - A write of bit 0 of the action register at +0xa4 empties both FIFOs.
//! - `CONFIG1`, the cursors and the peek registers of T1 (+0xa0, +0xb0 to
//!   +0xbc), the words of the areas after the seventh, and the two other
//!   `reg` entries of the ADT's node have no model: no guest of this card
//!   accesses them (D7). A register with no model reads 0 and drops a
//!   write, and the first access of each kind is logged.
//! - The first controller has the PMIC at slave 0xf. The two others have
//!   no slave: no text this card read describes a register of the slaves
//!   that the ADT names on them.
//! - Card #2755 (MC6t): a command reaches the PMIC through its
//!   [`Pmic::bus_read`] and [`Pmic::bus_write`], which give the RTC
//!   counter at the registers that the tree of macOS names for it and
//!   answer a register with no description as the controller answers one
//!   of its own: 0, a dropped write, the first access logged. `btm`, the
//!   second child of `nub-spmi` at the same slave 0xf, has no registers of
//!   its own here: no text describes one.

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
pub const STATUS_RX_FULL: u32 = 1 << 25;
pub const STATUS_RX_EMPTY: u32 = 1 << 24;
pub const STATUS_TX_EMPTY: u32 = 1 << 8;

/// The words the receive FIFO holds (T1, "FIFOs").
pub const RX_DEPTH: usize = 64;

/// The interrupt areas (T1, "Interrupts"): a word of the mask area has a
/// bit set for each line that reaches the AIC, a word of the flag area has
/// a bit set for each line that triggered, and a write of 1 clears a flag.
/// The words before [`CONTROLLER_WORD`] are the lines of the bus's
/// participants, word [`CONTROLLER_WORD`] the lines of the controller.
///
/// Card #2778 (phase macos-m1, MC6z): on the first generation the
/// controller's word is the seventh, not the ninth of T1 and T2, which
/// describe a later generation. Source (mark TR): the ADT of the M1. Each
/// of its three controllers is its own interrupt parent, and the entries
/// of its `interrupts` that have itself as their parent are the line
/// [`CONTROLLER_LINE`] and lines of the 31 after it, the first of them the
/// first entry (read in the J274's tree and in the J293's registry). So
/// the lines of the controller start at 192: six words of bus lines, then
/// the controller's. The kernel of macOS unmasks its lines there and
/// waits for the notify line after each command: with the word at the
/// ninth place each command ran into the kernel's timeout of two seconds.
pub const IRQ_MASK: u64 = 0x20;
pub const IRQ_FLAG: u64 = 0x60;
/// The first line of the controller in the numbers of its own interrupt
/// domain, as the ADT names it.
pub const CONTROLLER_LINE: usize = 192;
pub const CONTROLLER_WORD: usize = CONTROLLER_LINE / 32;
pub const IRQ_WORDS: usize = CONTROLLER_WORD + 1;
/// The words that the state keeps for each area: a snapshot from before
/// card #2778 has nine.
const STATE_WORDS: usize = 9;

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

/// The key of a slave in the set of logged places, above every register
/// offset.
const NO_SLAVE: u64 = 1 << 32;

/// What a command does, decoded from its opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// Write this many bytes from the register on.
    Write(usize),
    /// Read this many bytes from the register on.
    Read(usize),
    /// Reset, sleep, shutdown or wakeup: acknowledged.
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
        // The zero write: one byte to register 0.
        0x80..=0xff => Op::Write(1),
        _ => Op::Unknown,
    }
}

/// The count of data bytes that follow a command in the transmit FIFO: the
/// extended writes have them, the basic forms carry their value in the
/// parameter (T1, "Basic register access").
fn data_after(opcode: u8) -> usize {
    match opcode {
        0x00..=0x0f => usize::from(opcode & 0xf) + 1,
        0x30..=0x37 => usize::from(opcode & 0x7) + 1,
        _ => 0,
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
    mask: [u32; STATE_WORDS],
    #[serde(default)]
    flag: [u32; STATE_WORDS],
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
    /// The registers with no model whose first read or write was logged,
    /// and the slaves that do not answer whose first command was.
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
        if self.state.rx.len() == RX_DEPTH {
            status |= STATUS_RX_FULL;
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
        if pending.data.len() < data_after(pending.command as u8) {
            self.state.pending = Some(pending);
            return;
        }
        self.run(pending);
    }

    fn run(&mut self, pending: Pending) {
        let slave = ((pending.command >> 8) & 0x7f) as u8;
        let parameter = (pending.command >> 16) as u16;
        // The basic forms take the register and the value from the
        // parameter, and the opcode that goes on the bus, which the reply
        // carries, has them in its low bits (T1).
        let (opcode, register, written) = match pending.command as u8 {
            0x40..=0x5f => {
                let register = parameter as u8 & 0x1f;
                (
                    OPC_WRITE | register,
                    u16::from(register),
                    vec![(parameter >> 8) as u8],
                )
            }
            0x60..=0x7f => {
                let register = parameter as u8 & 0x1f;
                (OPC_READ | register, u16::from(register), Vec::new())
            }
            0x80..=0xff => {
                let value = (parameter >> 8) as u8 & 0x7f;
                (OPC_ZERO_WRITE | value, 0, vec![value])
            }
            opcode => (opcode, parameter, pending.data.clone()),
        };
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
                pmic.lock().bus_write(register, &written[..len]);
                reply |= REPLY_ACK;
            }
            (Op::Read(len), Some(pmic)) => {
                data = pmic.lock().bus_read(register, len);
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
        if pmic.is_none() && self.logged.insert((NO_SLAVE + u64::from(slave), true)) {
            log::info!(
                "{}: a command to slave {slave:#x}, which no slave of the model answers: \
                 the reply has no acknowledge and no parity bit",
                self.id
            );
        }
        log::debug!(
            "{}: command: opcode {opcode:#x} slave {slave:#x} parameter {parameter:#x} notify {} \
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
            let keep = if index == CONTROLLER_WORD {
                IRQ_FAIL
            } else {
                0
            };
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
        log::trace!(
            "{}: write +{offset:#x} {} bytes {value:#x}",
            self.id,
            data.len()
        );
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
        // A snapshot from before card #2778 had the controller's lines in
        // the ninth word: nothing waits on them there now, so the words
        // past the controller's are dropped.
        state.mask[IRQ_WORDS..].fill(0);
        state.flag[IRQ_WORDS..].fill(0);
        self.state = state;
        self.update_irq();
        Ok(())
    }
}

/// The size of the second `reg` block of a controller's node in the ADT.
pub const QUEUE2_SIZE: u64 = 0x100;

/// The second `reg` block of an SPMI controller's node in the ADT of the
/// M1 (card #2778, phase macos-m1, MC6z): a second queue of the
/// controller, which holds nothing here.
///
/// No public text describes the block. What is known (mark D, inferred):
/// the node's `queue-depth` has two words, one for each queue. After a
/// command that no slave acknowledged, the kernel of macOS reads +0x0 and
/// +0x8 of the block in turn for as long as bit 24 of +0x0 is clear: the
/// status and the reply register of the first block, [`STATUS`] and
/// [`REPLY`], with [`STATUS_RX_EMPTY`]. With no device there both read 0,
/// and the kernel's thread never left the loop.
///
/// The model: the status says that both FIFOs are empty, every other
/// register reads 0, and a write is dropped. It has no state.
#[derive(Default)]
pub struct SecondQueue;

impl SecondQueue {
    pub fn read_register(&self, offset: u64) -> u32 {
        match offset {
            STATUS => STATUS_RX_EMPTY | STATUS_TX_EMPTY,
            _ => 0,
        }
    }
}

impl BusDevice for SecondQueue {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3).to_le_bytes();
        let from = (offset & 3) as usize;
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = value.get(from + index).copied().unwrap_or(0);
        }
    }

    fn write(&mut self, _offset: u64, _data: &[u8]) {}
}

#[cfg(test)]
mod tests;
