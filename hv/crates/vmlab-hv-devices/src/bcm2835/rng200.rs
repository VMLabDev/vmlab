//! The RNG200 random number generator of the BCM2711 (DESIGN.md RD2):
//! the hardware behind `brcm,bcm2711-rng200`. QEMU has no model of it. The
//! register layout below is the one that the BSD driver of the same block
//! (RS5, FreeBSD `bcm2838_rng.c`) uses, *from memory*: the file was not
//! read in card RC1, and the card that next touches this model checks it
//! (DESIGN.md, "from memory").
//!
//! - 0x00 control: bit 0 runs the generator, the divider above it is kept.
//! - 0x04 and 0x08: the soft resets of the RNG and of the bit generator.
//! - 0x0c the count of bits made since the generator ran, 0x10 the count
//!   that a driver waits for before it trusts the output.
//! - 0x18 the interrupt status (write 1 to clear), 0x1c its enables.
//! - 0x20 the FIFO: each read takes one 32-bit word.
//! - 0x24 the words in the FIFO in bits 0 to 7, and a threshold above.
//!
//! The words come from the host's `getrandom`. While the generator runs
//! the FIFO is full and the bit count is past any warm-up threshold: the
//! source of the host needs no warm-up. No error is ever reported.

use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the register block in the device tree.
pub const SIZE: u64 = 0x28;

const CTRL: u64 = 0x00;
const SOFT_RESET: u64 = 0x04;
const RBG_SOFT_RESET: u64 = 0x08;
const TOTAL_BIT_COUNT: u64 = 0x0c;
const BIT_COUNT_THRESHOLD: u64 = 0x10;
const INT_STATUS: u64 = 0x18;
const INT_ENABLE: u64 = 0x1c;
const FIFO_DATA: u64 = 0x20;
const FIFO_COUNT: u64 = 0x24;

const RUN: u32 = 1;
const FIFO_WORDS: u32 = 16;
/// The bit count of a generator that has just started: past the warm-up
/// that the drivers ask for.
const WARM: u32 = 0x0010_0000;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Rng200 {
    ctrl: u32,
    threshold: u32,
    status: u32,
    enable: u32,
    fifo_threshold: u32,
    /// Words read since the generator started.
    taken: u32,
}

impl Rng200 {
    pub fn new() -> Self {
        Self::default()
    }

    fn running(&self) -> bool {
        self.ctrl & RUN != 0
    }

    fn word() -> u32 {
        let mut bytes = [0u8; 4];
        // SAFETY: the buffer is 4 writable bytes.
        let filled = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), 4, 0) };
        if filled != 4 {
            log::warn!("raspi rng200: getrandom failed");
        }
        u32::from_le_bytes(bytes)
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        match offset {
            CTRL => self.ctrl,
            TOTAL_BIT_COUNT if self.running() => WARM.wrapping_add(self.taken.wrapping_mul(32)),
            BIT_COUNT_THRESHOLD => self.threshold,
            INT_STATUS => self.status,
            INT_ENABLE => self.enable,
            FIFO_DATA if self.running() => {
                self.taken = self.taken.wrapping_add(1);
                Self::word()
            }
            FIFO_COUNT => {
                let count = if self.running() { FIFO_WORDS } else { 0 };
                self.fifo_threshold << 8 | count
            }
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            CTRL => {
                if value & RUN == 0 {
                    self.taken = 0;
                }
                self.ctrl = value & 0x0fff_ffff;
            }
            SOFT_RESET | RBG_SOFT_RESET if value & 1 != 0 => self.taken = 0,
            BIT_COUNT_THRESHOLD => self.threshold = value,
            INT_STATUS => self.status &= !value,
            INT_ENABLE => self.enable = value,
            FIFO_COUNT => self.fifo_threshold = (value >> 8) & 0xff,
            _ => {}
        }
    }
}

impl BusDevice for Rng200 {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, super::take(offset, data));
    }
}

impl Resettable for Rng200 {
    fn reset(&mut self) -> Result<(), DeviceError> {
        *self = Self::default();
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIRNG01";

impl Snapshot for Rng200 {
    fn state_id(&self) -> String {
        "raspi/rng200".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(MAGIC, self)
    }

    /// The words that it gives come from the host, so a restored generator
    /// gives other words than it would have: only its registers come back.
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        *self = super::load_state(MAGIC, bytes, "raspi/rng200")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rng: &mut Rng200, offset: u64) -> u32 {
        let mut data = [0; 4];
        rng.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    #[test]
    fn a_running_generator_has_a_full_fifo_of_words_that_differ() {
        let mut rng = Rng200::new();
        assert_eq!(read(&mut rng, FIFO_COUNT), 0);
        assert_eq!(read(&mut rng, FIFO_DATA), 0);
        rng.write(BIT_COUNT_THRESHOLD, &0x4_0000u32.to_le_bytes());
        rng.write(FIFO_COUNT, &(2u32 << 8).to_le_bytes());
        rng.write(CTRL, &(3u32 << 13 | RUN).to_le_bytes());
        assert!(read(&mut rng, TOTAL_BIT_COUNT) > read(&mut rng, BIT_COUNT_THRESHOLD));
        assert_eq!(read(&mut rng, FIFO_COUNT), 2 << 8 | 16);
        let words: Vec<u32> = (0..8).map(|_| read(&mut rng, FIFO_DATA)).collect();
        assert!(words.windows(2).any(|pair| pair[0] != pair[1]));
        assert_eq!(read(&mut rng, TOTAL_BIT_COUNT), WARM + 8 * 32);
        assert_eq!(read(&mut rng, INT_STATUS), 0);
        rng.write(CTRL, &0u32.to_le_bytes());
        assert_eq!(read(&mut rng, FIFO_COUNT), 2 << 8);
    }
}
