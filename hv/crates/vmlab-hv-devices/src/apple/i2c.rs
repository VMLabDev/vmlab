//! The I2C controllers of the Apple M1 (phase asahi N16, card Z13):
//! `apple,i2c` in the Linux tree, five of them at `0x2_3501_0000` and on in
//! steps of 0x4000 on the T8103, on IRQs 627 to 631 of the AIC. The block
//! is the SMBus controller of PA Semi, which Apple kept.
//!
//! Sources: W4, Linux's `i2c-pasemi-core.c` and `i2c-pasemi-platform.c`
//! (the registers, their bits, how a transfer is put into the transmit
//! FIFO and how the driver waits for its end, by polling or by the
//! interrupt) and the nodes `i2c@235010000` to `i2c@235020000` of
//! `t8103.dtsi`; W2, m1n1 v1.9.9 (`src/i2c.c`: the same FIFO protocol for
//! its SMBus block reads and writes, the clearing of the FIFOs through the
//! control register, the status cleared with all ones). Read for facts,
//! nothing copied.
//!
//! What the model does:
//!
//! - A write of the transmit FIFO (+0x00) runs at once. An entry with
//!   `START` (bit 8) addresses the target in bits 7:1, bit 0 the direction;
//!   a target that is absent does not acknowledge, and the status gets
//!   `MTN` (bit 21). An entry with `READ` (bit 10) reads the count in bits
//!   7:0 from the addressed target into the receive FIFO. Any other entry
//!   is a data byte for the target. `STOP` (bit 9) on any entry ends the
//!   transfer after the entry, and sets `XEN` (bit 27), the end of a
//!   transfer that both drivers wait for.
//! - A read of the receive FIFO (+0x04) takes the next byte, or reads
//!   `EMPTY` (bit 8).
//! - The status (+0x14): `XEN` and `MTN` stay until a write of 1 clears
//!   them; `MTE` (bit 16, the transmit FIFO is empty) is always set,
//!   because an entry runs when it is written; `MRNE` (bit 19) is set
//!   while the receive FIFO has a byte. The bus is never busy (`XIP`) and
//!   never jammed, and no transfer times out (mark D: no target of this
//!   machine stretches the clock).
//! - The interrupt is high while a bit of the status is set in the mask
//!   (+0x18). Linux masks `XEN` and `MTN` while it waits.
//! - The control (+0x1c): bit 10 empties the receive FIFO and bit 9 the
//!   transmit FIFO, which also drops the transfer under way; both read 0.
//!   The enable, the unjam bit and the clock divider are stored.
//! - The receive threshold (+0x2c, card #2768, MC6w; mark TR, in no text
//!   read): before a read the macOS 13.5 kernel writes the count of bytes
//!   it asks for into bits 15:8 of this register, and then waits for the
//!   interrupt of `MRF` (bit 20 of the status, "master receive FIFO full"
//!   in m1n1's `proxyclient/m1n1/hw/i2c.py`) and not of `XEN`. So `MRF` is
//!   set while the receive FIFO holds at least that count of bytes; with a
//!   count of 0, the reset value, while it holds [`RX_DEPTH`] bytes. The
//!   register keeps what is written. Linux and m1n1 never write it and
//!   never look at `MRF`.
//! - The counts (+0x08, `MCNT` of m1n1's `i2c.py`; card #2768): bits 15:8
//!   are the bytes in the receive FIFO. After the interrupt of `MRF` the
//!   13.5 kernel reads the register and panics when the count is below
//!   what it asked for ("RxFIFO doesn't have enough bytes", a trace; mark
//!   TR). The transmit count in bits 7:0 reads 0: an entry runs when it is
//!   written.
//! - The revision (+0x28) reads 0 (mark D): no open text gives the value
//!   of the T8103's block. Linux sets the enable bit for a revision from 6
//!   on, and m1n1 never sets it, so the model needs no enable bit.

use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block (`reg` of the Linux node).
pub const SIZE: u64 = 0x4000;

/// The registers.
pub const MTXFIFO: u64 = 0x00;
pub const MRXFIFO: u64 = 0x04;
/// The counts of the FIFOs: the receive FIFO's bytes in bits 15:8.
pub const MCNT: u64 = 0x08;
pub const MCNT_RX_SHIFT: u32 = 8;
pub const XFSTA: u64 = 0x0c;
pub const SMSTA: u64 = 0x14;
pub const IMASK: u64 = 0x18;
pub const CTL: u64 = 0x1c;
pub const REV: u64 = 0x28;
/// The receive threshold (card #2768): the count in bits 15:8.
pub const RXTHRESHOLD: u64 = 0x2c;
pub const RXTHRESHOLD_COUNT_SHIFT: u32 = 8;

/// The bits of a transmit FIFO entry.
pub const MTXFIFO_READ: u32 = 1 << 10;
pub const MTXFIFO_STOP: u32 = 1 << 9;
pub const MTXFIFO_START: u32 = 1 << 8;
/// The receive FIFO reads this when it is empty.
pub const MRXFIFO_EMPTY: u32 = 1 << 8;

/// The bits of the status.
pub const SMSTA_XIP: u32 = 1 << 28;
pub const SMSTA_XEN: u32 = 1 << 27;
pub const SMSTA_MTN: u32 = 1 << 21;
pub const SMSTA_MRF: u32 = 1 << 20;
pub const SMSTA_MRNE: u32 = 1 << 19;
pub const SMSTA_MTE: u32 = 1 << 16;

/// The bits of the control.
pub const CTL_EN: u32 = 1 << 11;
pub const CTL_MRR: u32 = 1 << 10;
pub const CTL_MTR: u32 = 1 << 9;

/// The bytes the receive FIFO holds: a read of more is cut to it (mark D,
/// the depth is no fact of a text this card read; the largest transfer of
/// either driver is a register of the port controller, 65 bytes).
pub const RX_DEPTH: usize = 256;

/// A target on the bus, at its 7-bit address.
pub trait I2cTarget: Send {
    /// A start or a repeated start addressed to this target, for a read
    /// or a write. `false`: no acknowledge.
    fn start(&mut self, read: bool) -> bool;
    /// A byte of a write.
    fn write(&mut self, byte: u8);
    /// The next byte of a read.
    fn read(&mut self) -> u8;
    /// The stop condition at the end of a transfer to this target.
    fn stop(&mut self);
}

/// The transfer under way: the target's address, and whether it
/// acknowledged.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Transfer {
    address: u8,
    read: bool,
    acked: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    rx: VecDeque<u8>,
    /// The bits of the status that stay until cleared: `XEN` and `MTN`.
    sticky: u32,
    imask: u32,
    ctl: u32,
    /// Absent in a snapshot from before card #2768: the reset value.
    #[serde(default)]
    rx_threshold: u32,
    transfer: Option<Transfer>,
}

/// One I2C controller with the targets on its bus.
pub struct I2cController {
    state: State,
    targets: Vec<(u8, Arc<Mutex<dyn I2cTarget>>)>,
    irq: Option<Arc<dyn IrqLine>>,
    level: bool,
    /// The key of its snapshot section: the machine names each controller.
    id: String,
}

impl I2cController {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            state: State::default(),
            targets: Vec::new(),
            irq: None,
            level: false,
            id: id.into(),
        }
    }

    /// Put a target on the bus at its 7-bit `address`.
    pub fn attach(&mut self, address: u8, target: Arc<Mutex<dyn I2cTarget>>) {
        self.targets.push((address & 0x7f, target));
    }

    /// Wire the IRQ line.
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.level = false;
        self.update();
    }

    fn target(&self, address: u8) -> Option<&Arc<Mutex<dyn I2cTarget>>> {
        self.targets
            .iter()
            .find(|(at, _)| *at == address)
            .map(|(_, target)| target)
    }

    /// The status as the guest reads it.
    pub fn status(&self) -> u32 {
        let mut status = self.state.sticky | SMSTA_MTE;
        if !self.state.rx.is_empty() {
            status |= SMSTA_MRNE;
        }
        let full = match (self.state.rx_threshold >> RXTHRESHOLD_COUNT_SHIFT) & 0xff {
            0 => RX_DEPTH,
            count => count as usize,
        };
        if self.state.rx.len() >= full {
            status |= SMSTA_MRF;
        }
        status
    }

    fn update(&mut self) {
        let level = self.status() & self.state.imask != 0;
        if let Some(irq) = &self.irq
            && level != self.level
        {
            self.level = level;
            irq.set_level(level);
        }
    }

    /// One entry of the transmit FIFO, run at once.
    fn transmit(&mut self, entry: u32) {
        if entry & MTXFIFO_START != 0 {
            let address = ((entry >> 1) & 0x7f) as u8;
            let read = entry & 1 != 0;
            let acked = self
                .target(address)
                .is_some_and(|target| target.lock().start(read));
            if !acked {
                self.state.sticky |= SMSTA_MTN;
            }
            self.state.transfer = Some(Transfer {
                address,
                read,
                acked,
            });
        } else if let Some(transfer) = self.state.transfer.filter(|t| t.acked) {
            let target = self.target(transfer.address).cloned();
            if let Some(target) = target {
                let mut target = target.lock();
                if entry & MTXFIFO_READ != 0 {
                    if transfer.read {
                        for _ in 0..entry & 0xff {
                            let byte = target.read();
                            if self.state.rx.len() < RX_DEPTH {
                                self.state.rx.push_back(byte);
                            }
                        }
                    }
                } else if !transfer.read {
                    target.write(entry as u8);
                }
            }
        }
        if entry & MTXFIFO_STOP != 0 {
            if let Some(transfer) = self.state.transfer.take()
                && transfer.acked
                && let Some(target) = self.target(transfer.address)
            {
                target.lock().stop();
            }
            self.state.sticky |= SMSTA_XEN;
        }
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        let value = match offset {
            MRXFIFO => match self.state.rx.pop_front() {
                Some(byte) => u32::from(byte),
                None => MRXFIFO_EMPTY,
            },
            MCNT => (self.state.rx.len().min(0xff) as u32) << MCNT_RX_SHIFT,
            SMSTA => self.status(),
            IMASK => self.state.imask,
            CTL => self.state.ctl,
            RXTHRESHOLD => self.state.rx_threshold,
            _ => 0,
        };
        self.update();
        value
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            MTXFIFO => self.transmit(value),
            SMSTA => self.state.sticky &= !value,
            IMASK => self.state.imask = value,
            RXTHRESHOLD => self.state.rx_threshold = value,
            CTL => {
                if value & CTL_MRR != 0 {
                    self.state.rx.clear();
                }
                if value & CTL_MTR != 0
                    && let Some(transfer) = self.state.transfer.take()
                    && transfer.acked
                    && let Some(target) = self.target(transfer.address)
                {
                    target.lock().stop();
                }
                self.state.ctl = value & !(CTL_MRR | CTL_MTR);
            }
            _ => {}
        }
        self.update();
    }
}

impl BusDevice for I2cController {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let word = self.read_register(offset & !3);
        log::trace!(
            "{}: read +{offset:#x} {} bytes {word:#x}",
            self.id,
            data.len()
        );
        let value = word.to_le_bytes();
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
        let word = u32::from_le_bytes(value);
        log::trace!(
            "{}: write +{offset:#x} {} bytes {word:#x}",
            self.id,
            data.len()
        );
        self.write_register(offset & !3, word);
    }
}

impl Resettable for I2cController {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        self.update();
        Ok(())
    }
}

/// The FIFO, the status, the mask, the control and the transfer under way
/// (card Z13). Each target keeps a section of its own.
impl Snapshot for I2cController {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.state = super::load_json(&self.id, state)?;
        self.level = self.status() & self.state.imask == 0;
        self.update();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
