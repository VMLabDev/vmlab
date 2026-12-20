//! The serial port of the Apple M1 (phase asahi H3, card Z1): a UART of the
//! Samsung type (`apple,s5l-uart` in the Linux tree), at `0x2_3520_0000`
//! on the T8103.
//!
//! Sources: W2, m1n1 v1.9.9 (`src/uart.c`, `src/uart_regs.h`, `src/start.S`):
//! the nine registers it names and the status bits it polls; W4, the node
//! `serial@235200000` of `t8103.dtsi` for the address. Read for facts,
//! nothing copied.
//!
//! What the model does, and why:
//!
//! - A byte written to `UTXH` leaves at once while the host end takes it.
//!   When the host end is full (a socket whose reader has fallen behind:
//!   an AF_UNIX stream holds only some hundreds of one-byte writes), the
//!   byte waits in a transmit FIFO of 16, and [`S5lUart::transmit`], which
//!   the machine calls each poll, sends it later. No byte is lost to a slow
//!   reader (card #1519, F9 of Z16-REPORT.md: a lost byte cut an agent
//!   frame, and the host waited forever for the answer of an exec). While
//!   the FIFO holds bytes `UTRSTAT` has neither `TXBE` nor `TXE`, `UFSTAT`
//!   gives the transmit count in bits 7:4 and `TXFULL` (bit 9) when it holds
//!   16; m1n1 polls those bits before each byte and before it changes the
//!   baud rate, and Linux stops at `TXFULL`. A byte written to a full FIFO
//!   is lost, as on the wire.
//! - The receive FIFO holds 16 bytes. `UTRSTAT.RXD` says it holds one or
//!   more; `UFSTAT` gives the count in bits 3:0 and `RXFULL` when it holds
//!   16. A read of `URXH` takes the oldest byte, or reads 0 when the FIFO
//!   is empty. m1n1's proxy reads every byte this way.
//! - `UFCON` bits 1 and 2 empty the receive and the transmit FIFO and read
//!   back as 0. The other bits, `ULCON`, `UCON`, `UBRDIV` and `UFRACVAL`
//!   are stored: no line setting changes what the host sees.
//! - The interrupt (card Z2, on IRQ 605 of the AIC; sources add W4,
//!   Linux's `samsung_tty.c` and `serial_s3c.h`, for the Apple flavour of
//!   the port): `UTRSTAT` has three status bits that a write of 1 clears,
//!   and `UCON` an enable bit for each. The transmit threshold status is
//!   set when the transmit FIFO is empty after a byte written to `UTXH`, or
//!   when `transmit` empties it (the port's transmit interrupt is an edge,
//!   so Linux writes the first bytes itself). On the wire the FIFO
//!   drains after the bytes are written, so a crossing is never lost to a
//!   clear that the driver writes after it wrote the bytes: a crossing
//!   while the status is set is owed, and a write that clears the status
//!   raises it again at once (card Z22: OpenBSD's `exuart_s5l_intr` refills
//!   the FIFO and then writes back the status it read, and its console
//!   stopped after the first sixteen bytes of a userland write; W7,
//!   `sys/dev/fdt/exuart.c`). The receive timeout status is set when
//!   bytes arrive, and stays set after a clear while the FIFO still holds
//!   bytes. It is `RXTO`, or the legacy bit where `UCON` enables the legacy
//!   timeout and not `RXTO`, as Apple's serial driver of macOS 13.5 does
//!   (card #2859: it enables the legacy timeout and the threshold, and
//!   reads `URXH` only on their interrupt); a write of `UCON` while bytes
//!   wait moves the timeout to the bit it chooses. The receive threshold
//!   status is never set: the timeout serves every byte. The line is high
//!   while a status bit and its enable are both set. m1n1 polls and enables
//!   none (D7).
//! - An access to any byte of a register is an access to the register; an
//!   offset with no register reads 0 and ignores a write.

use std::collections::VecDeque;
use std::io::Write;

use std::sync::Arc;

use crate::serial::SerialOut;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block: one 16K page, as the ADT names it.
pub const SIZE: u64 = 0x4000;

/// The depth of the receive FIFO.
pub const FIFO_SIZE: usize = 16;

pub const ULCON: u64 = 0x000;
pub const UCON: u64 = 0x004;
pub const UFCON: u64 = 0x008;
pub const UTRSTAT: u64 = 0x010;
pub const UFSTAT: u64 = 0x018;
pub const UTXH: u64 = 0x020;
pub const URXH: u64 = 0x024;
pub const UBRDIV: u64 = 0x028;
pub const UFRACVAL: u64 = 0x02c;

pub const UTRSTAT_RXD: u32 = 1 << 0;
pub const UTRSTAT_TXBE: u32 = 1 << 1;
pub const UTRSTAT_TXE: u32 = 1 << 2;
/// The status bits of the interrupts: the legacy receive timeout, the
/// receive threshold, the transmit threshold and the receive timeout.
pub const UTRSTAT_RXTO_LEGACY: u32 = 1 << 3;
pub const UTRSTAT_RXTHRESH: u32 = 1 << 4;
pub const UTRSTAT_TXTHRESH: u32 = 1 << 5;
pub const UTRSTAT_RXTO: u32 = 1 << 9;
const UTRSTAT_INTERRUPTS: u32 =
    UTRSTAT_RXTO_LEGACY | UTRSTAT_RXTHRESH | UTRSTAT_TXTHRESH | UTRSTAT_RXTO;
/// The enable bit in `UCON` of each status bit, in the same order.
pub const UCON_RXTO_ENA: u32 = 1 << 9;
pub const UCON_RXTO_LEGACY_ENA: u32 = 1 << 11;
pub const UCON_RXTHRESH_ENA: u32 = 1 << 12;
pub const UCON_TXTHRESH_ENA: u32 = 1 << 13;
const ENABLES: [(u32, u32); 4] = [
    (UTRSTAT_RXTO_LEGACY, UCON_RXTO_LEGACY_ENA),
    (UTRSTAT_RXTHRESH, UCON_RXTHRESH_ENA),
    (UTRSTAT_TXTHRESH, UCON_TXTHRESH_ENA),
    (UTRSTAT_RXTO, UCON_RXTO_ENA),
];
pub const UFSTAT_RXFULL: u32 = 1 << 8;
/// The transmit count of `UFSTAT`, and its full bit.
pub const UFSTAT_TXCOUNT_SHIFT: u32 = 4;
pub const UFSTAT_TXFULL: u32 = 1 << 9;
const UFCON_RX_RESET: u32 = 1 << 1;
const UFCON_TX_RESET: u32 = 1 << 2;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct State {
    ulcon: u32,
    ucon: u32,
    ufcon: u32,
    utrstat: u32,
    ubrdiv: u32,
    ufracval: u32,
    rx: VecDeque<u8>,
    /// The bytes that the host end did not take yet. A snapshot of an
    /// older release has none.
    #[serde(default)]
    tx: VecDeque<u8>,
    /// The transmit FIFO crossed its threshold while `TXTHRESH` was set:
    /// that crossing is still to come (card Z22).
    #[serde(default)]
    tx_owed: bool,
}

/// The status bit of the receive timeout under the enables `ucon`: the
/// legacy bit where only the legacy timeout is enabled, else `RXTO`.
fn timeout_bit(ucon: u32) -> u32 {
    if ucon & UCON_RXTO_ENA == 0 && ucon & UCON_RXTO_LEGACY_ENA != 0 {
        UTRSTAT_RXTO_LEGACY
    } else {
        UTRSTAT_RXTO
    }
}

/// A Samsung-type UART of the M1.
pub struct S5lUart {
    state: State,
    out: SerialOut,
    irq: Option<Arc<dyn IrqLine>>,
    /// The level that the line was given last.
    level: bool,
    /// The section of the port in a snapshot: `apple/uart0` for the
    /// console, `apple/uart2` for the agent's port (card Z15).
    id: &'static str,
}

impl S5lUart {
    pub fn new(out: SerialOut) -> Self {
        Self::named(out, "apple/uart0")
    }

    /// A port whose snapshot section is `id`: a machine with two ports
    /// names each (card Z15).
    pub fn named(out: SerialOut, id: &'static str) -> Self {
        Self {
            state: State::default(),
            out,
            irq: None,
            level: false,
            id,
        }
    }

    /// Wire the interrupt line of the port.
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.level = false;
        self.update();
    }

    /// Whether the interrupt line is high.
    pub fn interrupt(&self) -> bool {
        ENABLES.iter().any(|(status, enable)| {
            self.state.utrstat & status != 0 && self.state.ucon & enable != 0
        })
    }

    fn update(&mut self) {
        let level = self.interrupt();
        if let Some(irq) = &self.irq
            && level != self.level
        {
            self.level = level;
            irq.set_level(level);
        }
    }

    /// How many bytes `receive` takes now.
    pub fn can_receive(&self) -> usize {
        FIFO_SIZE - self.state.rx.len()
    }

    /// Send what waits in the transmit FIFO, as far as the host end takes
    /// it. The machine calls this each poll.
    pub fn transmit(&mut self) {
        if self.state.tx.is_empty() {
            return;
        }
        while !self.state.tx.is_empty() {
            let (front, _) = self.state.tx.as_slices();
            match self.out.write(front) {
                Ok(0) => break,
                Ok(count) => {
                    self.state.tx.drain(..count);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    break;
                }
                // A failed sink loses the bytes, as a UART with no cable.
                Err(_) => self.state.tx.clear(),
            }
        }
        let _ = self.out.flush();
        if self.state.tx.is_empty() {
            self.cross_threshold();
        }
        self.update();
    }

    /// The transmit FIFO crosses its threshold: the status is set, and a
    /// crossing while it is set already is owed (card Z22).
    fn cross_threshold(&mut self) {
        if self.state.utrstat & UTRSTAT_TXTHRESH != 0 {
            self.state.tx_owed = true;
        }
        self.state.utrstat |= UTRSTAT_TXTHRESH;
    }

    /// A byte for the host: at once while the host end takes it, else into
    /// the transmit FIFO behind the bytes there.
    fn send(&mut self, byte: u8) {
        if self.state.tx.is_empty() {
            match self.out.write(&[byte]) {
                Ok(0) => self.state.tx.push_back(byte),
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    self.state.tx.push_back(byte);
                }
                // A failed write loses the byte, as a UART with no cable.
                Err(_) => {}
            }
            let _ = self.out.flush();
        } else if self.state.tx.len() < FIFO_SIZE {
            self.state.tx.push_back(byte);
        }
        if self.state.tx.is_empty() {
            self.cross_threshold();
        }
    }

    /// Bytes from the host for the guest. Returns how many the FIFO took:
    /// the caller keeps the rest and offers it again later.
    pub fn receive(&mut self, bytes: &[u8]) -> usize {
        let count = bytes.len().min(self.can_receive());
        self.state.rx.extend(&bytes[..count]);
        if count > 0 {
            self.state.utrstat |= self.rx_timeout();
            self.update();
        }
        count
    }

    /// The status bit that reports the receive timeout: `RXTO`, or the
    /// legacy bit where the driver enabled the legacy timeout and not the
    /// other (card #2859: Apple's serial driver of macOS 13.5 enables the
    /// legacy timeout and the threshold, and never reads `URXH` without
    /// their interrupt; Linux's enables `RXTO`).
    fn rx_timeout(&self) -> u32 {
        timeout_bit(self.state.ucon)
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        let state = &mut self.state;
        match offset {
            ULCON => state.ulcon,
            UCON => state.ucon,
            UFCON => state.ufcon,
            UTRSTAT => {
                let mut value = state.utrstat;
                if state.tx.is_empty() {
                    value |= UTRSTAT_TXBE | UTRSTAT_TXE;
                }
                if !state.rx.is_empty() {
                    value |= UTRSTAT_RXD;
                }
                value
            }
            UFSTAT => {
                let count = state.rx.len();
                let rx = if count == FIFO_SIZE {
                    UFSTAT_RXFULL
                } else {
                    count as u32
                };
                let count = state.tx.len();
                let tx = if count == FIFO_SIZE {
                    UFSTAT_TXFULL
                } else {
                    (count as u32) << UFSTAT_TXCOUNT_SHIFT
                };
                rx | tx
            }
            URXH => u32::from(state.rx.pop_front().unwrap_or(0)),
            UBRDIV => state.ubrdiv,
            UFRACVAL => state.ufracval,
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        let timeout = self.rx_timeout();
        let state = &mut self.state;
        match offset {
            ULCON => state.ulcon = value,
            UCON => {
                state.ucon = value;
                // Bytes that wait time out in the bit that the new enables
                // choose: a driver that opens the port after they came gets
                // its interrupt (card #2859).
                if !state.rx.is_empty() {
                    state.utrstat = (state.utrstat & !(UTRSTAT_RXTO | UTRSTAT_RXTO_LEGACY))
                        | timeout_bit(value);
                }
            }
            UFCON => {
                if value & UFCON_RX_RESET != 0 {
                    state.rx.clear();
                }
                if value & UFCON_TX_RESET != 0 {
                    state.tx.clear();
                }
                state.ufcon = value & !(UFCON_RX_RESET | UFCON_TX_RESET);
            }
            UTRSTAT => {
                state.utrstat &= !(value & UTRSTAT_INTERRUPTS);
                if value & UTRSTAT_TXTHRESH != 0 && state.tx_owed {
                    state.tx_owed = false;
                    state.utrstat |= UTRSTAT_TXTHRESH;
                }
                if !state.rx.is_empty() {
                    state.utrstat |= timeout;
                }
            }
            UTXH => self.send(value as u8),
            UBRDIV => state.ubrdiv = value,
            UFRACVAL => state.ufracval = value,
            _ => {}
        }
    }
}

impl BusDevice for S5lUart {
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
        self.update();
    }
}

impl Resettable for S5lUart {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        self.update();
        Ok(())
    }
}

/// The registers and both FIFOs (card Z5). What left the port is gone, as
/// on the wire; what the host end had not taken leaves after the restore.
impl Snapshot for S5lUart {
    fn state_id(&self) -> String {
        self.id.into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.state_id(), &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let restored: State = super::load_json(&self.state_id(), state)?;
        if restored.rx.len() > FIFO_SIZE || restored.tx.len() > FIFO_SIZE {
            return Err(DeviceError::State(format!(
                "{}: more bytes than a FIFO holds",
                self.id
            )));
        }
        self.state = restored;
        // The line takes the level of the restored state.
        self.level = !self.interrupt();
        self.update();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
