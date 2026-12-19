//! The ASC mailbox of the Apple M1 (phase asahi K2, N9, card Z8): the
//! `apple,asc-mailbox-v4` of the Linux tree, at +0x8000 of each ASC, the
//! block of a coprocessor (`asc.rs`).
//!
//! Sources: W1, the Asahi page "ASC" (the mailbox at +0x8000, two queues
//! of 128-bit messages, the low 8 bits of the second half the endpoint,
//! four interrupts in a row at the AIC, the sends at +0x8800 and +0x8808,
//! the receives at +0x8830 and +0x8838, the two status registers with
//! bit 17 empty); W4, Linux's `drivers/soc/apple/mailbox.c` (the ASC
//! offsets of both queues on both sides, bit 16 `FULL`, the message's
//! second half as 32 bits, the names and the use of the four interrupts)
//! and the `mbox@` nodes of `t8103.dtsi`. Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - Two queues: A2I, from the main CPU (the AP) to the coprocessor (the
//!   IOP), and I2A back. Each side sees the same registers: the AP writes
//!   A2I at `A2I_SEND0`/`A2I_SEND1` and reads I2A at
//!   `I2A_RECV0`/`I2A_RECV1`; the IOP reads A2I at `A2I_RECV0`/`A2I_RECV1`
//!   and writes I2A at `I2A_SEND0`/`I2A_SEND1`. The write of the second
//!   half queues the message; the read of the second half takes it off.
//!   A read of an empty queue reads 0, a write to a full queue is lost.
//! - The control of each queue has `FULL` (bit 16) and `EMPTY` (bit 17).
//! - The second half keeps its low 32 bits, which is all that Linux writes
//!   and reads (`APPLE_MBOX_MSG1_MSG`). Above them a received second half
//!   reads 0, or under [`Mailbox::with_fill`] the count and pointer fields (phase macos-m1 MC12c, stop S3; T2,
//!   m1n1's `R_OUTBOX1`): the messages of I2A in bits 56 to 52 and of A2I
//!   in bits 51 to 48, counted before the read takes its message off, and
//!   the read pointer of I2A and the write pointer of A2I in bits 47 to 44
//!   and 43 to 40. The kernel of macOS 13.5 takes messages for as long as
//!   the count of I2A says, and with 0 there it read eight halves for one
//!   message and took the seven empty ones for messages (mark TR: which
//!   count ends its loop is in no text).
//! - The four interrupts are levels: A2I empty (`send-empty`), A2I not
//!   empty (`send-not-empty`), I2A empty (`recv-empty`) and I2A not empty
//!   (`recv-not-empty`). The ASC variant has no mask of its own: Linux
//!   masks them at the AIC.
//! - The depth of a queue is [`DEPTH`]: no open text gives it (mark D).
//! - A register of 64 bits can be accessed as two words of 32 bits
//!   ([`Mailbox::read_word`], [`Mailbox::write_word`]; phase macos-m1,
//!   card #2723): the kernel of macOS 13.5 writes and reads each half of
//!   a message as a low and a high word (MC6g, the trace of
//!   `/arm-io/sep`), where m1n1 and Linux use one access of 64 bits. The
//!   write of the high word of the second half queues the message, and
//!   the read of the high word of the second half takes it off (mark D:
//!   which word does it is in no text, and the trace shows the kernel
//!   accessing the low word first). An access of 64 bits is the two words,
//!   low first.
//! - The A2I control keeps its bit 0 ([`CONTROL_ENABLE`], "enable" in
//!   m1n1's client), which the kernel of macOS sets before its first
//!   message (MC6g X1), and under [`Mailbox::with_fill`] the I2A control
//!   does too: RTBuddy sets it before it starts a coprocessor (MC12c, stop
//!   S3). It changes nothing else (mark TR: no text says what it enables).
//! - Under [`Mailbox::with_fill`], the mailbox of an ASC, each control has
//!   the fill of its queue (MC12c, stop S3; T2, m1n1's
//!   `R_MBOX_CTRL`): the messages in bits 23 to 20, the read pointer in
//!   bits 15 to 12 and the write pointer in bits 11 to 8. The kernel of
//!   macOS reads the I2A control in its interrupt and takes no message
//!   while these read 0. The pointers count the messages taken off and
//!   put in, modulo 16; the count stops at 15, the most its four bits
//!   hold, where the queue holds [`DEPTH`] (mark D).

use std::collections::VecDeque;
use std::sync::Arc;

use crate::IrqLine;

/// The size of the mailbox block (`reg` of the Linux node).
pub const SIZE: u64 = 0x4000;

pub const A2I_CONTROL: u64 = 0x110;
pub const I2A_CONTROL: u64 = 0x114;
pub const A2I_SEND0: u64 = 0x800;
pub const A2I_SEND1: u64 = 0x808;
pub const A2I_RECV0: u64 = 0x810;
pub const A2I_RECV1: u64 = 0x818;
pub const I2A_SEND0: u64 = 0x820;
pub const I2A_SEND1: u64 = 0x828;
pub const I2A_RECV0: u64 = 0x830;
pub const I2A_RECV1: u64 = 0x838;

/// Bit 0 of the A2I control: kept as written (card #2723).
pub const CONTROL_ENABLE: u32 = 1 << 0;
pub const CONTROL_FULL: u32 = 1 << 16;
pub const CONTROL_EMPTY: u32 = 1 << 17;
/// The fill of a queue in its control (T2, `R_MBOX_CTRL`): the write
/// pointer, the read pointer and the count of messages, four bits each.
pub const CONTROL_WPTR_SHIFT: u32 = 8;
pub const CONTROL_RPTR_SHIFT: u32 = 12;
pub const CONTROL_COUNT_SHIFT: u32 = 20;
/// The fields above the low 32 bits of a received second half (T2,
/// `R_OUTBOX1`), as bits of its high word: the write pointer of A2I, the
/// read pointer of I2A, the messages of A2I and the messages of I2A.
pub const RECV1_INPTR_SHIFT: u32 = 40 - 32;
pub const RECV1_OUTPTR_SHIFT: u32 = 44 - 32;
pub const RECV1_INCNT_SHIFT: u32 = 48 - 32;
pub const RECV1_OUTCNT_SHIFT: u32 = 52 - 32;
/// The most a count field of four bits holds.
const COUNT_MAX: usize = 15;

/// The messages each queue holds: vmlab-hv's own number (mark D).
pub const DEPTH: usize = 16;

/// The interrupts in the order of the Linux node: `send-empty`,
/// `send-not-empty`, `recv-empty`, `recv-not-empty`.
pub const IRQ_SEND_EMPTY: usize = 0;
pub const IRQ_SEND_NOT_EMPTY: usize = 1;
pub const IRQ_RECV_EMPTY: usize = 2;
pub const IRQ_RECV_NOT_EMPTY: usize = 3;

/// One message: the first half, and the second half's 32 bits, whose low
/// 8 bits are the endpoint in RTKit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Message {
    pub msg0: u64,
    pub msg1: u32,
}

/// One direction: the queue and the first half of a send in progress.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Queue {
    messages: VecDeque<Message>,
    msg0: u64,
    /// The low word of the second half of a send in progress (card
    /// #2723). A section from before has none.
    #[serde(default)]
    msg1: u32,
    /// The bits of the control that are kept as written.
    #[serde(default)]
    control: u32,
    /// The messages put in and taken off since the start, modulo 16: the
    /// write and the read pointer (MC12c). A section from before has none.
    #[serde(default)]
    put: u8,
    #[serde(default)]
    taken: u8,
}

impl Queue {
    fn control(&self) -> u32 {
        let mut control = self.control;
        if self.messages.len() >= DEPTH {
            control |= CONTROL_FULL;
        }
        if self.messages.is_empty() {
            control |= CONTROL_EMPTY;
        }
        control
    }

    /// The fill of the queue as its control has it.
    fn fill(&self) -> u32 {
        self.count() << CONTROL_COUNT_SHIFT
            | u32::from(self.taken) << CONTROL_RPTR_SHIFT
            | u32::from(self.put) << CONTROL_WPTR_SHIFT
    }

    /// The messages in the queue, as a field of four bits holds them.
    fn count(&self) -> u32 {
        self.messages.len().min(COUNT_MAX) as u32
    }

    fn push(&mut self, message: Message) -> bool {
        if self.messages.len() >= DEPTH {
            return false;
        }
        self.messages.push_back(message);
        self.put = (self.put + 1) & 0xf;
        true
    }

    fn pop(&mut self) -> Option<Message> {
        let message = self.messages.pop_front()?;
        self.taken = (self.taken + 1) & 0xf;
        Some(message)
    }
}

/// What a snapshot keeps of a mailbox.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct MailboxState {
    a2i: Queue,
    i2a: Queue,
}

/// The two queues and their four interrupts.
#[derive(Default)]
pub struct Mailbox {
    state: MailboxState,
    irqs: Vec<Arc<dyn IrqLine>>,
    levels: [bool; 4],
    /// Whether the registers have the fill of the queues
    /// ([`Mailbox::with_fill`]).
    fill: bool,
}

impl Mailbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// The mailbox with the fill of its queues in its registers (phase
    /// macos-m1 MC12c, stop S3): the count and the two pointers in each
    /// control, the counts and pointers above the low 32 bits of a
    /// received second half, and bit 0 of the I2A control kept as written.
    /// The mailbox of an ASC has them. The SEP's stays as the trace of
    /// MC6g left it, which shows the kernel going on without them.
    pub fn with_fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// Wire the four interrupts, in the order of the Linux node.
    pub fn set_irqs(&mut self, irqs: [Arc<dyn IrqLine>; 4]) {
        self.irqs = irqs.into();
        self.levels = [false; 4];
        for (line, level) in self.irqs.iter().zip(self.wanted()) {
            line.set_level(level);
        }
        self.levels = self.wanted();
    }

    fn wanted(&self) -> [bool; 4] {
        let a2i = self.state.a2i.messages.is_empty();
        let i2a = self.state.i2a.messages.is_empty();
        [a2i, !a2i, i2a, !i2a]
    }

    fn update(&mut self) {
        let wanted = self.wanted();
        for (index, line) in self.irqs.iter().enumerate() {
            if wanted[index] != self.levels[index] {
                line.set_level(wanted[index]);
            }
        }
        self.levels = wanted;
    }

    /// Empty both queues (a reset of the machine).
    pub fn clear(&mut self) {
        self.state = MailboxState::default();
        self.update();
    }

    /// The AP queues a message for the IOP. `false`: A2I is full and the
    /// message is lost.
    pub fn ap_send(&mut self, message: Message) -> bool {
        let sent = self.state.a2i.push(message);
        self.update();
        sent
    }

    /// The IOP takes the oldest message of A2I.
    pub fn iop_receive(&mut self) -> Option<Message> {
        let message = self.state.a2i.pop();
        self.update();
        message
    }

    /// The IOP queues a message for the AP. `false`: I2A is full.
    pub fn iop_send(&mut self, message: Message) -> bool {
        let sent = self.state.i2a.push(message);
        self.update();
        sent
    }

    /// The AP takes the oldest message of I2A.
    pub fn ap_receive(&mut self) -> Option<Message> {
        let message = self.state.i2a.pop();
        self.update();
        message
    }

    /// Whether I2A has room for another message.
    pub fn i2a_room(&self) -> bool {
        self.state.i2a.messages.len() < DEPTH
    }

    /// Whether A2I holds a message.
    pub fn a2i_pending(&self) -> bool {
        !self.state.a2i.messages.is_empty()
    }

    /// Whether I2A is empty.
    pub fn i2a_empty(&self) -> bool {
        self.state.i2a.messages.is_empty()
    }

    /// A register read of 64 bits at `offset` of the block, the offset of
    /// a register: its two words, low first. The receive of a second half
    /// takes the message off its queue.
    pub fn read(&mut self, offset: u64) -> u64 {
        match offset {
            // The controls are 32 bits wide, one behind the other.
            A2I_CONTROL | I2A_CONTROL => u64::from(self.read_word(offset)),
            A2I_RECV0 | A2I_RECV1 | I2A_RECV0 | I2A_RECV1 => {
                let low = u64::from(self.read_word(offset));
                low | u64::from(self.read_word(offset + 4)) << 32
            }
            _ => 0,
        }
    }

    /// A register write of 64 bits at `offset` of the block, the offset of
    /// a register: its two words, low first. The send of a second half
    /// queues the message.
    pub fn write(&mut self, offset: u64, value: u64) {
        match offset {
            A2I_CONTROL | I2A_CONTROL => self.write_word(offset, value as u32),
            A2I_SEND0 | A2I_SEND1 | I2A_SEND0 | I2A_SEND1 => {
                self.write_word(offset, value as u32);
                self.write_word(offset + 4, (value >> 32) as u32);
            }
            _ => {}
        }
    }

    /// A read of the 32-bit word at `offset` of the block, a multiple of
    /// 4. The high word of the receive of a second half takes the message
    /// off its queue.
    pub fn read_word(&mut self, offset: u64) -> u32 {
        let high = offset & 4 != 0;
        let half = |value: u64| {
            if high {
                (value >> 32) as u32
            } else {
                value as u32
            }
        };
        match offset & !4 {
            _ if offset == A2I_CONTROL || offset == I2A_CONTROL => {
                let queue = if offset == A2I_CONTROL {
                    &self.state.a2i
                } else {
                    &self.state.i2a
                };
                queue.control() | if self.fill { queue.fill() } else { 0 }
            }
            A2I_RECV0 => half(self.state.a2i.messages.front().map_or(0, |m| m.msg0)),
            I2A_RECV0 => half(self.state.i2a.messages.front().map_or(0, |m| m.msg0)),
            A2I_RECV1 if !high => self.state.a2i.messages.front().map_or(0, |m| m.msg1),
            I2A_RECV1 if !high => self.state.i2a.messages.front().map_or(0, |m| m.msg1),
            // The high 32 bits of the IOP's second half read 0 (mark D:
            // no guest is on that side).
            A2I_RECV1 => {
                self.iop_receive();
                0
            }
            // The AP's have the fill of both queues as it is before the
            // message leaves (MC12c, stop S3).
            I2A_RECV1 => {
                let (a2i, i2a) = (&self.state.a2i, &self.state.i2a);
                let fill = i2a.count() << RECV1_OUTCNT_SHIFT
                    | a2i.count() << RECV1_INCNT_SHIFT
                    | u32::from(i2a.taken) << RECV1_OUTPTR_SHIFT
                    | u32::from(a2i.put) << RECV1_INPTR_SHIFT;
                self.ap_receive();
                if self.fill { fill } else { 0 }
            }
            _ => 0,
        }
    }

    /// A write of the 32-bit word at `offset` of the block, a multiple of
    /// 4. The high word of the send of a second half queues the message.
    pub fn write_word(&mut self, offset: u64, value: u32) {
        let high = offset & 4 != 0;
        let merge = |old: u64| {
            if high {
                old & 0xffff_ffff | u64::from(value) << 32
            } else {
                old & !0xffff_ffff | u64::from(value)
            }
        };
        match offset & !4 {
            _ if offset == A2I_CONTROL => self.state.a2i.control = value & CONTROL_ENABLE,
            // Without the fill no trace shows a write of the I2A control:
            // dropped.
            _ if offset == I2A_CONTROL => {
                if self.fill {
                    self.state.i2a.control = value & CONTROL_ENABLE;
                }
            }
            A2I_SEND0 => self.state.a2i.msg0 = merge(self.state.a2i.msg0),
            I2A_SEND0 => self.state.i2a.msg0 = merge(self.state.i2a.msg0),
            A2I_SEND1 if !high => self.state.a2i.msg1 = value,
            I2A_SEND1 if !high => self.state.i2a.msg1 = value,
            A2I_SEND1 => {
                let message = Message {
                    msg0: self.state.a2i.msg0,
                    msg1: self.state.a2i.msg1,
                };
                if !self.ap_send(message) {
                    log::warn!("apple mailbox: A2I is full, a message of the AP is lost");
                }
            }
            I2A_SEND1 => {
                let message = Message {
                    msg0: self.state.i2a.msg0,
                    msg1: self.state.i2a.msg1,
                };
                if !self.iop_send(message) {
                    log::warn!("apple mailbox: I2A is full, a message of the IOP is lost");
                }
            }
            _ => {}
        }
    }

    pub fn save(&self) -> MailboxState {
        self.state.clone()
    }

    pub fn restore(&mut self, state: MailboxState) {
        self.state = state;
        // Drive every line again: the levels before the restore are not
        // those of the saved state.
        self.levels = self.wanted().map(|level| !level);
        self.update();
    }
}

#[cfg(test)]
mod tests;
