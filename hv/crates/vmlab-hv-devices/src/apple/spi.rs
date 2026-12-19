//! The SPI controller of the Apple M1 (phase macos-m1, card #2784, MC7b):
//! `apple,spi` in the Linux tree, `spi-1,spimc` in Apple's, the one at
//! `0x2_3510_4000` of the T8103 on IRQ 615 of the AIC, with the NOR flash
//! of the machine on its bus ([`nor`]).
//!
//! Why: the restore system of macOS 13.5 waits for the IOKit resource
//! `IONVRAM`, which the kernel publishes when a controller of the NVRAM
//! registers (T3, `iokit/Kernel/IOPlatformExpert.cpp`,
//! `registerNVRAMController`). On the M1 that controller sits on the node
//! `anvram` of the flash, behind this block.
//!
//! Sources: W4, Linux's `drivers/spi/spi-apple.c` (the registers, their
//! bits, the depth of the FIFOs, how a transfer is counted, started and
//! waited for); W2, m1n1's `proxyclient/m1n1/hw/spi.py` (the same
//! registers by name, and the ones that Linux does not use). Read for
//! facts, nothing copied.
//!
//! What the model does:
//!
//! - A transfer runs while `RUN` (bit 0 of the control, +0x00) is set, in
//!   words of 8, 16 or 32 bits (`CFG`, +0x04, bits 16:15), counted by
//!   `TXCNT` (+0x4c) and `RXCNT` (+0x34). A word moves when the transmit
//!   count is 0 or the transmit FIFO has a word, and the receive count is
//!   0 or the receive FIFO has room. A counted transmit word comes from
//!   the transmit FIFO; with the transmit count at 0 the line idles and
//!   the target gets zeros. A counted receive word goes into the receive
//!   FIFO; with the receive count at 0 what the target answers is
//!   dropped. Each FIFO holds 16 words. A word moves at once, with no
//!   time on the wire (mark D: no target of this machine is slow).
//! - A count that reaches 0 sets its bit of `IF_XFER` (+0x134), bit 0 for
//!   the receive and bit 1 for the transmit count, and of the status
//!   (+0x08), bit 0 and bit 22. Both keep the bits until a write of 1.
//! - Bit 1 of the status says that a FIFO crossed its threshold: it is
//!   set when a word moves and leaves the receive FIFO at or above the
//!   threshold, or the transmit FIFO at or below it with words still
//!   counted, and it reads set while the receive FIFO is at or above the
//!   threshold. A write of 1 clears what was set by a word (mark TR for
//!   the receive half, see below; D for the rest).
//! - The interrupt enables of the status are in `CFG`: bit 7 for bit 0,
//!   bit 8 for bit 1, bit 21 for bit 22 (W4).
//! - `IF_FIFO` (+0x13c) reads the state of the FIFOs: the receive FIFO at
//!   or above the threshold (bit 4), the transmit FIFO at or below it
//!   (bit 5), the receive FIFO full (bit 8), the transmit FIFO empty
//!   (bit 9). The threshold is 8, 4 or 1 words (`CFG` bits 18:17). These
//!   four follow the FIFOs and a write does not clear them (mark D: Linux
//!   clears the register before a transfer and then waits for a bit whose
//!   condition holds). No transfer overflows or underruns: a read of an
//!   empty receive FIFO gives 0, and a write to a full transmit FIFO is
//!   lost.
//! - `FIFOSTAT` (+0x10c): the levels, in bits 15:8 and 31:24, the
//!   transmit FIFO full in bit 4 and the receive FIFO empty in bit 20.
//! - The interrupt is high while a bit of `IF_XFER` is set in `IE_XFER`
//!   (+0x130), a bit of `IF_FIFO` in `IE_FIFO` (+0x138), or a bit of the
//!   status is enabled in `CFG`.
//! - Chip select is bit 1 of `PIN` (+0x0c), the level of the line, low
//!   for selected: a change tells the target ([`SpiTarget::select`]).
//!   That is how Linux drives it. On a board whose chip select is a pin
//!   of the GPIO controller ([`SpiController::chip_select_by_pin`]) the
//!   bit is stored and selects nothing, and the pin tells the controller
//!   its level ([`SpiController::chip_select`]).
//! - What the macOS 13.5 driver does with the block (card #2784, mark
//!   TR, the model's own access log): it never raises `PIN` and lowers a
//!   pin of the GPIO controller around each transfer; it writes both
//!   counts with the same number, fills the transmit FIFO, and waits on
//!   the status (+0x08) for the bits 0 and 22, which it then clears by
//!   writing them; it reads the level of the receive FIFO in `FIFOSTAT`
//!   and takes that many words. It does not touch `IF_XFER` or `IF_FIFO`
//!   and enables no interrupt. Bit 22 for the end of the transmit count
//!   is m1n1's; Linux does not use the status. For a transfer of more
//!   words than a FIFO holds it fills the transmit FIFO and then reads
//!   the status a few times: with bit 1 never set it gave the transfer
//!   up and ran into a timeout of 5 s, and with bit 1 as above it takes
//!   the words of the receive FIFO and fills the transmit FIFO again.
//! - Bits 2 and 3 of the control empty the transmit and the receive FIFO
//!   and read 0. Every other register keeps what is written: the clock
//!   divider, the delays, the pin and shift configurations.

pub mod nor;

use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block (`reg` of the node).
pub const SIZE: u64 = 0x4000;

/// The registers.
pub const CTRL: u64 = 0x000;
pub const CFG: u64 = 0x004;
pub const STATUS: u64 = 0x008;
pub const PIN: u64 = 0x00c;
pub const TXDATA: u64 = 0x010;
pub const RXDATA: u64 = 0x020;
pub const CLKDIV: u64 = 0x030;
pub const RXCNT: u64 = 0x034;
pub const WORD_DELAY: u64 = 0x038;
pub const TXCNT: u64 = 0x04c;
pub const FIFOSTAT: u64 = 0x10c;
pub const IE_XFER: u64 = 0x130;
pub const IF_XFER: u64 = 0x134;
pub const IE_FIFO: u64 = 0x138;
pub const IF_FIFO: u64 = 0x13c;
pub const SHIFTCFG: u64 = 0x150;
pub const PINCFG: u64 = 0x154;
pub const DELAY_PRE: u64 = 0x160;
pub const DELAY_POST: u64 = 0x168;

/// The bits of the control.
pub const CTRL_RUN: u32 = 1 << 0;
pub const CTRL_TX_RESET: u32 = 1 << 2;
pub const CTRL_RX_RESET: u32 = 1 << 3;

/// The fields of the configuration that the model reads.
pub const CFG_WORD_SIZE_SHIFT: u32 = 15;
pub const CFG_FIFO_THRESH_SHIFT: u32 = 17;

/// The interrupt enables of the configuration for the bits of the status.
pub const CFG_IE_RXCOMPLETE: u32 = 1 << 7;
pub const CFG_IE_TXRXTHRESH: u32 = 1 << 8;
pub const CFG_IE_TXCOMPLETE: u32 = 1 << 21;

/// The bits of the status.
pub const STATUS_RXCOMPLETE: u32 = 1 << 0;
pub const STATUS_TXRXTHRESH: u32 = 1 << 1;
pub const STATUS_TXCOMPLETE: u32 = 1 << 22;

/// Chip select in `PIN`: the level of the line.
pub const PIN_CS: u32 = 1 << 1;

/// The bits of `FIFOSTAT`.
pub const FIFOSTAT_TXFULL: u32 = 1 << 4;
pub const FIFOSTAT_LEVEL_TX_SHIFT: u32 = 8;
pub const FIFOSTAT_RXEMPTY: u32 = 1 << 20;
pub const FIFOSTAT_LEVEL_RX_SHIFT: u32 = 24;

/// The bits of `IE_XFER` and `IF_XFER`.
pub const XFER_RXCOMPLETE: u32 = 1 << 0;
pub const XFER_TXCOMPLETE: u32 = 1 << 1;

/// The bits of `IE_FIFO` and `IF_FIFO`.
pub const FIFO_RXTHRESH: u32 = 1 << 4;
pub const FIFO_TXTHRESH: u32 = 1 << 5;
pub const FIFO_RXFULL: u32 = 1 << 8;
pub const FIFO_TXEMPTY: u32 = 1 << 9;

/// The words that each FIFO holds.
pub const FIFO_DEPTH: usize = 16;

/// The target on the bus.
pub trait SpiTarget: Send {
    /// Chip select changed: `true` when the target is selected.
    fn select(&mut self, selected: bool);
    /// One byte each way while the target is selected.
    fn transfer(&mut self, out: u8) -> u8;
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    run: bool,
    cfg: u32,
    /// The bits of the status that stay until cleared.
    status: u32,
    pin: u32,
    rxcnt: u32,
    txcnt: u32,
    ie_xfer: u32,
    if_xfer: u32,
    ie_fifo: u32,
    tx: VecDeque<u32>,
    rx: VecDeque<u32>,
    /// The target is selected.
    selected: bool,
    /// The registers that only keep what is written, by offset.
    stored: Vec<(u64, u32)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            run: false,
            cfg: 0,
            status: 0,
            // The line is high: nothing is selected.
            pin: PIN_CS,
            rxcnt: 0,
            txcnt: 0,
            ie_xfer: 0,
            if_xfer: 0,
            ie_fifo: 0,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            selected: false,
            stored: Vec::new(),
        }
    }
}

/// One SPI controller with the target on its bus.
pub struct SpiController {
    state: State,
    target: Option<Arc<Mutex<dyn SpiTarget>>>,
    irq: Option<Arc<dyn IrqLine>>,
    level: bool,
    /// Chip select is a pin of the GPIO controller, not the bit of `PIN`.
    by_pin: bool,
    /// The key of its snapshot section.
    id: String,
}

impl SpiController {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            state: State::default(),
            target: None,
            irq: None,
            level: false,
            by_pin: false,
            id: id.into(),
        }
    }

    /// The board drives chip select with a pin of its GPIO controller,
    /// which calls [`Self::chip_select`]: the bit of `PIN` selects
    /// nothing.
    pub fn chip_select_by_pin(&mut self) {
        self.by_pin = true;
    }

    /// The level of the chip select line, low for selected.
    pub fn chip_select(&mut self, high: bool) {
        if self.state.selected == high {
            self.state.selected = !high;
            if let Some(target) = &self.target {
                target.lock().select(!high);
            }
        }
    }

    /// Put the target on the bus.
    pub fn attach(&mut self, target: Arc<Mutex<dyn SpiTarget>>) {
        self.target = Some(target);
    }

    /// Wire the IRQ line.
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.level = false;
        self.update();
    }

    /// The bytes of a word.
    fn word_bytes(&self) -> usize {
        match (self.state.cfg >> CFG_WORD_SIZE_SHIFT) & 3 {
            0 => 1,
            1 => 2,
            _ => 4,
        }
    }

    /// The threshold of the FIFOs in words.
    fn threshold(&self) -> usize {
        match (self.state.cfg >> CFG_FIFO_THRESH_SHIFT) & 3 {
            0 => 8,
            1 => 4,
            _ => 1,
        }
    }

    /// `IF_FIFO` as the guest reads it.
    pub fn fifo_flags(&self) -> u32 {
        let (tx, rx) = (self.state.tx.len(), self.state.rx.len());
        let mut flags = 0;
        if rx >= self.threshold() {
            flags |= FIFO_RXTHRESH;
        }
        if tx <= self.threshold() {
            flags |= FIFO_TXTHRESH;
        }
        if rx == FIFO_DEPTH {
            flags |= FIFO_RXFULL;
        }
        if tx == 0 {
            flags |= FIFO_TXEMPTY;
        }
        flags
    }

    /// The status as the guest reads it: the bits that stay until
    /// cleared, and the threshold bit while the receive FIFO is at or
    /// above the threshold.
    pub fn status(&self) -> u32 {
        let mut status = self.state.status;
        if self.state.rx.len() >= self.threshold() {
            status |= STATUS_TXRXTHRESH;
        }
        status
    }

    /// Whether the interrupt is high.
    fn pending(&self) -> bool {
        let (status, cfg) = (self.status(), self.state.cfg);
        self.state.if_xfer & self.state.ie_xfer != 0
            || self.fifo_flags() & self.state.ie_fifo != 0
            || status & STATUS_RXCOMPLETE != 0 && cfg & CFG_IE_RXCOMPLETE != 0
            || status & STATUS_TXRXTHRESH != 0 && cfg & CFG_IE_TXRXTHRESH != 0
            || status & STATUS_TXCOMPLETE != 0 && cfg & CFG_IE_TXCOMPLETE != 0
    }

    fn update(&mut self) {
        let level = self.pending();
        if let Some(irq) = &self.irq
            && level != self.level
        {
            self.level = level;
            irq.set_level(level);
        }
    }

    /// Move every word that can move.
    fn pump(&mut self) {
        let bytes = self.word_bytes();
        while self.state.run {
            let (send, receive) = (self.state.txcnt != 0, self.state.rxcnt != 0);
            if !send && !receive
                || send && self.state.tx.is_empty()
                || receive && self.state.rx.len() == FIFO_DEPTH
            {
                break;
            }
            let out = if send {
                self.state.tx.pop_front().unwrap_or(0)
            } else {
                0
            };
            // The first bit on the wire is the highest of the word.
            let mut word = 0u32;
            for at in (0..bytes).rev() {
                let byte = (out >> (8 * at)) as u8;
                let back = match &self.target {
                    Some(target) if self.state.selected => target.lock().transfer(byte),
                    // No target drives the line.
                    _ => 0xff,
                };
                word |= u32::from(back) << (8 * at);
            }
            if send {
                self.state.txcnt -= 1;
                if self.state.txcnt == 0 {
                    self.state.if_xfer |= XFER_TXCOMPLETE;
                    self.state.status |= STATUS_TXCOMPLETE;
                }
            }
            if receive {
                self.state.rx.push_back(word);
                self.state.rxcnt -= 1;
                if self.state.rxcnt == 0 {
                    self.state.if_xfer |= XFER_RXCOMPLETE;
                    self.state.status |= STATUS_RXCOMPLETE;
                }
            }
            // A FIFO crossed its threshold with words still to move.
            let threshold = self.threshold();
            if self.state.rx.len() >= threshold
                || self.state.txcnt != 0 && self.state.tx.len() <= threshold
            {
                self.state.status |= STATUS_TXRXTHRESH;
            }
        }
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        let value = match offset {
            CTRL => u32::from(self.state.run),
            CFG => self.state.cfg,
            STATUS => self.status(),
            PIN => self.state.pin,
            RXDATA => self.state.rx.pop_front().unwrap_or(0),
            RXCNT => self.state.rxcnt,
            TXCNT => self.state.txcnt,
            FIFOSTAT => {
                let (tx, rx) = (self.state.tx.len() as u32, self.state.rx.len() as u32);
                let mut value = tx << FIFOSTAT_LEVEL_TX_SHIFT | rx << FIFOSTAT_LEVEL_RX_SHIFT;
                if tx as usize == FIFO_DEPTH {
                    value |= FIFOSTAT_TXFULL;
                }
                if rx == 0 {
                    value |= FIFOSTAT_RXEMPTY;
                }
                value
            }
            IE_XFER => self.state.ie_xfer,
            IF_XFER => self.state.if_xfer,
            IE_FIFO => self.state.ie_fifo,
            IF_FIFO => self.fifo_flags(),
            _ => self
                .state
                .stored
                .iter()
                .find(|(at, _)| *at == offset)
                .map_or(0, |(_, value)| *value),
        };
        // A word that left the receive FIFO makes room for the next.
        self.pump();
        self.update();
        value
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            CTRL => {
                if value & CTRL_TX_RESET != 0 {
                    self.state.tx.clear();
                }
                if value & CTRL_RX_RESET != 0 {
                    self.state.rx.clear();
                }
                self.state.run = value & CTRL_RUN != 0;
            }
            CFG => self.state.cfg = value,
            STATUS => self.state.status &= !value,
            PIN => {
                self.state.pin = value;
                if !self.by_pin {
                    self.chip_select(value & PIN_CS != 0);
                }
            }
            TXDATA => {
                if self.state.tx.len() < FIFO_DEPTH {
                    self.state.tx.push_back(value);
                }
            }
            RXDATA | FIFOSTAT | IF_FIFO => {}
            RXCNT => self.state.rxcnt = value,
            TXCNT => self.state.txcnt = value,
            IE_XFER => self.state.ie_xfer = value,
            IF_XFER => self.state.if_xfer &= !value,
            IE_FIFO => self.state.ie_fifo = value,
            _ => match self.state.stored.iter_mut().find(|(at, _)| *at == offset) {
                Some((_, stored)) => *stored = value,
                None if offset < SIZE => self.state.stored.push((offset, value)),
                None => {}
            },
        }
        self.pump();
        self.update();
    }
}

impl BusDevice for SpiController {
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

impl Resettable for SpiController {
    fn reset(&mut self) -> Result<(), DeviceError> {
        // The line of a pin keeps its level: the pin controller tells a
        // change at its own reset.
        let selected = self.state.selected;
        self.state = State::default();
        self.state.selected = selected;
        if !self.by_pin {
            self.chip_select(true);
        }
        self.update();
        Ok(())
    }
}

/// The registers, the counts and the FIFOs. The target keeps a section of
/// its own.
impl Snapshot for SpiController {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.state = super::load_json(&self.id, state)?;
        self.level = !self.pending();
        self.update();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
