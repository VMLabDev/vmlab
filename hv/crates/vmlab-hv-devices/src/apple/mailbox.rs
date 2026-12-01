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
//!   and reads (`APPLE_MBOX_MSG1_MSG`). The count and pointer fields that
//!   Linux names above them read 0 (mark D: no guest reads them).
//! - The four interrupts are levels: A2I empty (`send-empty`), A2I not
//!   empty (`send-not-empty`), I2A empty (`recv-empty`) and I2A not empty
//!   (`recv-not-empty`). The ASC variant has no mask of its own: Linux
//!   masks them at the AIC.
//! - The depth of a queue is [`DEPTH`]: no open text gives it (mark D).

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

pub const CONTROL_FULL: u32 = 1 << 16;
pub const CONTROL_EMPTY: u32 = 1 << 17;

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
}

impl Queue {
    fn control(&self) -> u32 {
        let mut control = 0;
        if self.messages.len() >= DEPTH {
            control |= CONTROL_FULL;
        }
        if self.messages.is_empty() {
            control |= CONTROL_EMPTY;
        }
        control
    }

    fn push(&mut self, message: Message) -> bool {
        if self.messages.len() >= DEPTH {
            return false;
        }
        self.messages.push_back(message);
        true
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
}

impl Mailbox {
    pub fn new() -> Self {
        Self::default()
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
        let message = self.state.a2i.messages.pop_front();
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
        let message = self.state.i2a.messages.pop_front();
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

    /// A register read at `offset` of the block. The receive of a second
    /// half takes the message off its queue.
    pub fn read(&mut self, offset: u64) -> u64 {
        match offset {
            A2I_CONTROL => u64::from(self.state.a2i.control()),
            I2A_CONTROL => u64::from(self.state.i2a.control()),
            A2I_RECV0 => self.state.a2i.messages.front().map_or(0, |m| m.msg0),
            I2A_RECV0 => self.state.i2a.messages.front().map_or(0, |m| m.msg0),
            A2I_RECV1 => self.iop_receive().map_or(0, |m| u64::from(m.msg1)),
            I2A_RECV1 => self.ap_receive().map_or(0, |m| u64::from(m.msg1)),
            _ => 0,
        }
    }

    /// A register write at `offset` of the block. The send of a second
    /// half queues the message.
    pub fn write(&mut self, offset: u64, value: u64) {
        match offset {
            A2I_SEND0 => self.state.a2i.msg0 = value,
            I2A_SEND0 => self.state.i2a.msg0 = value,
            A2I_SEND1 => {
                let message = Message {
                    msg0: self.state.a2i.msg0,
                    msg1: value as u32,
                };
                if !self.ap_send(message) {
                    log::warn!("apple mailbox: A2I is full, a message of the AP is lost");
                }
            }
            I2A_SEND1 => {
                let message = Message {
                    msg0: self.state.i2a.msg0,
                    msg1: value as u32,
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
