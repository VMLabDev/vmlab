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
//! - A byte written to `UTXH` leaves at once. The transmit FIFO is always
//!   empty, so `UTRSTAT` always has `TXBE` and `TXE` set and `UFSTAT` has a
//!   transmit count of 0: m1n1 polls those bits before each byte and before
//!   it changes the baud rate.
//! - The receive FIFO holds 16 bytes. `UTRSTAT.RXD` says it holds one or
//!   more; `UFSTAT` gives the count in bits 3:0 and `RXFULL` when it holds
//!   16. A read of `URXH` takes the oldest byte, or reads 0 when the FIFO
//!   is empty. m1n1's proxy reads every byte this way.
//! - `UFCON` bits 1 and 2 empty the receive and the transmit FIFO and read
//!   back as 0. The other bits, `ULCON`, `UCON`, `UBRDIV` and `UFRACVAL`
//!   are stored: no line setting changes what the host sees.
//! - The interrupt status bits of `UTRSTAT` (receive timeout, receive and
//!   transmit threshold) are cleared by a write of 1 and never set: the port
//!   has no interrupt line before the AIC of card Z2, and m1n1 polls (D7).
//! - An access to any byte of a register is an access to the register; an
//!   offset with no register reads 0 and ignores a write.

use std::collections::VecDeque;
use std::io::Write;

use crate::serial::SerialOut;
use crate::{BusDevice, DeviceError, Resettable};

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
/// The receive threshold, transmit threshold and receive timeout status.
const UTRSTAT_INTERRUPTS: u32 = (1 << 4) | (1 << 5) | (1 << 9);
pub const UFSTAT_RXFULL: u32 = 1 << 8;
const UFCON_RX_RESET: u32 = 1 << 1;
const UFCON_TX_RESET: u32 = 1 << 2;

#[derive(Default)]
struct State {
    ulcon: u32,
    ucon: u32,
    ufcon: u32,
    utrstat: u32,
    ubrdiv: u32,
    ufracval: u32,
    rx: VecDeque<u8>,
}

/// A Samsung-type UART of the M1.
pub struct S5lUart {
    state: State,
    out: SerialOut,
}

impl S5lUart {
    pub fn new(out: SerialOut) -> Self {
        Self {
            state: State::default(),
            out,
        }
    }

    /// How many bytes `receive` takes now.
    pub fn can_receive(&self) -> usize {
        FIFO_SIZE - self.state.rx.len()
    }

    /// Bytes from the host for the guest. Returns how many the FIFO took:
    /// the caller keeps the rest and offers it again later.
    pub fn receive(&mut self, bytes: &[u8]) -> usize {
        let count = bytes.len().min(self.can_receive());
        self.state.rx.extend(&bytes[..count]);
        count
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        let state = &mut self.state;
        match offset {
            ULCON => state.ulcon,
            UCON => state.ucon,
            UFCON => state.ufcon,
            UTRSTAT => {
                let mut value = state.utrstat | UTRSTAT_TXBE | UTRSTAT_TXE;
                if !state.rx.is_empty() {
                    value |= UTRSTAT_RXD;
                }
                value
            }
            UFSTAT => {
                let count = state.rx.len();
                if count == FIFO_SIZE {
                    UFSTAT_RXFULL
                } else {
                    count as u32
                }
            }
            URXH => u32::from(state.rx.pop_front().unwrap_or(0)),
            UBRDIV => state.ubrdiv,
            UFRACVAL => state.ufracval,
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        let state = &mut self.state;
        match offset {
            ULCON => state.ulcon = value,
            UCON => state.ucon = value,
            UFCON => {
                if value & UFCON_RX_RESET != 0 {
                    state.rx.clear();
                }
                state.ufcon = value & !(UFCON_RX_RESET | UFCON_TX_RESET);
            }
            UTRSTAT => state.utrstat &= !(value & UTRSTAT_INTERRUPTS),
            UTXH => {
                // A failed write loses the byte, as a UART with no cable.
                let _ = self.out.write_all(&[value as u8]);
                let _ = self.out.flush();
            }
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
    }
}

impl Resettable for S5lUart {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
