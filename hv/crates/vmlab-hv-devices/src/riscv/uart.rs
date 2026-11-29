//! The 16550 of the riscv64 `virt` machine (DESIGN.md V2e): the existing
//! [`Serial`] on eight bytes of MMIO at 0x10000000, one register per byte.
//!
//! Sources: the probes of QEMU 11.1.3 (L10,
//! `docs/hwref/riscv-virt-devices-oracle.json`, run `uart`), on top of what
//! `serial.rs` already follows. What they show of the mapping:
//!
//! - An access is cut into naturally aligned parts (an access of 4 bytes at
//!   offset 3 is offset 3, then 2 bytes at 4, then offset 6), and each part
//!   reaches the one register at its offset: a read gives that register's
//!   byte, zero-extended, and a write gives it the low byte.
//! - MCR reads 0x08 (OUT2) after a reset.

use crate::serial::{Serial, SerialOut};
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the window: one register per byte.
pub const SIZE: u64 = 8;
/// What MCR holds after a reset on `virt`.
const RESET_MCR: u8 = 0x08;

/// The parts of an access of `len` bytes at `offset`: each naturally
/// aligned, the widest that fits.
fn parts(offset: u64, len: usize) -> impl Iterator<Item = (u64, usize)> {
    let mut at = offset;
    let end = offset + len as u64;
    std::iter::from_fn(move || {
        if at >= end {
            return None;
        }
        let mut size = 8u64;
        while !at.is_multiple_of(size) || at + size > end {
            size /= 2;
        }
        let part = (at, size as usize);
        at += size;
        Some(part)
    })
}

/// A [`Serial`] on the MMIO bus of `virt`.
pub struct Uart(pub Serial);

impl Uart {
    pub fn new(mut serial: Serial) -> Self {
        serial.set_reset_mcr(RESET_MCR);
        Self(serial)
    }

    /// Offer host bytes: how many the receive FIFO took.
    pub fn input(&mut self, bytes: &[u8]) -> usize {
        self.0.input(bytes)
    }

    /// Advance running guest time, as [`Serial::advance`].
    pub fn advance(&mut self, ns: u64) {
        self.0.advance(ns);
    }

    /// Where the UART writes.
    pub fn output(&self) -> SerialOut {
        self.0.output()
    }
}

impl BusDevice for Uart {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        data.fill(0);
        for (at, _) in parts(offset, data.len()) {
            if at < SIZE {
                let mut byte = [0];
                self.0.read(at, &mut byte);
                data[(at - offset) as usize] = byte[0];
            }
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        for (at, _) in parts(offset, data.len()) {
            if at < SIZE {
                self.0.write(at, &data[(at - offset) as usize..][..1]);
            }
        }
    }
}

impl Resettable for Uart {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.0.reset()
    }
}

/// The state of the 16550 is the one of [`Serial`], under its id.
impl Snapshot for Uart {
    fn state_id(&self) -> String {
        self.0.state_id()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.0.save_state()
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        self.0.restore_state(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::parts;

    #[test]
    fn an_access_is_cut_into_aligned_parts() {
        let cut = |offset, len| parts(offset, len).collect::<Vec<_>>();
        assert_eq!(cut(0, 4), [(0, 4)]);
        assert_eq!(cut(3, 4), [(3, 1), (4, 2), (6, 1)]);
        assert_eq!(cut(1, 2), [(1, 1), (2, 1)]);
        assert_eq!(cut(7, 8), [(7, 1), (8, 4), (12, 2), (14, 1)]);
    }
}
