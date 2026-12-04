//! The RNG200 random number generator of the BCM2711 (DESIGN.md RD2):
//! the hardware behind `brcm,bcm2711-rng200`. Linux's `iproc-rng200`
//! driver uses the control, reset, interrupt status and FIFO registers.
//! The BCM2711 device tree describes the 0x28-byte window with no IRQ.
//!
//! - 0x00 control: any value but 0 in bits 0 to 12 runs the generator.
//!   Mainline Linux writes 1 there; the Raspberry Pi kernel's
//!   `bcm2711_rng200_init` writes 0x7fff (the whole field and divider 3).
//!   The driver then polls the bit count with no limit, so a model that
//!   ran only on 1 hung its first boot (cards #1577 and #1579).
//! - 0x04 and 0x08: the soft resets of the RNG and of the bit generator.
//! - 0x0c the count of bits made since the generator ran, 0x10 the count
//!   that a driver waits for before it trusts the output.
//! - 0x18 the interrupt status (write 1 to clear), 0x1c its enables.
//! - 0x20 the FIFO: each read takes one 32-bit word.
//! - 0x24 the words in the FIFO in bits 0 to 7, and a threshold above.
//!
//! The words come from the host's `getrandom`. While the generator runs
//! the FIFO is full and the bit count is past any warm-up threshold: the
//! source of the host needs no warm-up. The model uses zero power-on
//! register values and an immediately replenished 16-word FIFO.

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

const RBGEN_MASK: u32 = 0x1fff;
const STARTUP_MET: u32 = 1 << 17;
const COUNT_MET: u32 = 1;
const IRQ_MASK: u32 = (1 << 31) | STARTUP_MET | (1 << 5) | COUNT_MET;
const FIFO_WORDS: u32 = 16;
/// The bit count of a generator that has just started: past the warm-up
/// that the drivers ask for.
const WARM: u32 = 0x0010_0000;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Rng200 {
    ctrl: u32,
    threshold: u32,
    status: u32,
    enable: u32,
    fifo_threshold: u32,
    soft_reset: bool,
    rbg_soft_reset: bool,
    /// Words read since the generator started.
    taken: u32,
}

impl Rng200 {
    pub fn new() -> Self {
        Self::default()
    }

    fn running(&self) -> bool {
        self.ctrl & RBGEN_MASK != 0 && !self.soft_reset && !self.rbg_soft_reset
    }

    fn bit_count(&self) -> u32 {
        WARM.wrapping_add(self.taken.wrapping_mul(32))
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
            SOFT_RESET => u32::from(self.soft_reset),
            RBG_SOFT_RESET => u32::from(self.rbg_soft_reset),
            TOTAL_BIT_COUNT if self.running() => self.bit_count(),
            BIT_COUNT_THRESHOLD => self.threshold,
            INT_STATUS => self.status,
            INT_ENABLE => self.enable,
            FIFO_DATA if self.running() => {
                let before = self.bit_count();
                self.taken = self.taken.wrapping_add(1);
                if before < self.threshold && self.bit_count() >= self.threshold {
                    self.status |= COUNT_MET;
                }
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
        let was_running = self.running();
        match offset {
            CTRL => self.ctrl = value & 0x0fff_ffff,
            SOFT_RESET => self.soft_reset = value & 1 != 0,
            RBG_SOFT_RESET => self.rbg_soft_reset = value & 1 != 0,
            BIT_COUNT_THRESHOLD => self.threshold = value,
            INT_STATUS => self.status &= !value,
            INT_ENABLE => self.enable = value & IRQ_MASK,
            FIFO_COUNT => self.fifo_threshold = (value >> 8) & 0xff,
            _ => {}
        }
        if !self.running() {
            self.taken = 0;
        } else if !was_running {
            self.status |= STARTUP_MET;
            if self.threshold != 0 && self.threshold <= self.bit_count() {
                self.status |= COUNT_MET;
            }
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
        self.enable &= IRQ_MASK;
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

    fn write(rng: &mut Rng200, offset: u64, value: u32) {
        rng.write(offset, &value.to_le_bytes());
    }

    #[test]
    fn linux_probe_reads_host_words_and_can_restart_the_generator() {
        let mut rng = Rng200::new();
        for offset in (0..0x28).step_by(4) {
            assert_eq!(read(&mut rng, offset), 0, "reset value at {offset:#x}");
        }
        // Keep the divider while changing the low 13-bit field. A field of
        // 0 stops the generator; any other value runs it (card #1577).
        write(&mut rng, 0x00, 3 << 13);
        assert_eq!(read(&mut rng, 0x24) & 0xff, 0);
        let ctrl = read(&mut rng, 0x00) & !0x1fff;
        write(&mut rng, 0x00, ctrl | 1);
        assert_eq!(read(&mut rng, 0x00), 3 << 13 | 1);
        assert_eq!(read(&mut rng, 0x18), 1 << 17);
        assert_eq!(read(&mut rng, 0x24) & 0xff, 16);
        read(&mut rng, 0x20);
        assert_eq!(read(&mut rng, 0x0c), 0x10_0020);

        write(&mut rng, 0x00, ctrl);
        write(&mut rng, 0x18, u32::MAX);
        assert_eq!(read(&mut rng, 0x18), 0);
        for offset in [0x08, 0x04, 0x04, 0x08] {
            let reset = read(&mut rng, offset) ^ 1;
            write(&mut rng, offset, reset);
            assert_eq!(read(&mut rng, offset), reset);
        }
        assert_eq!(read(&mut rng, 0x24), 0);
        write(&mut rng, 0x00, ctrl | 1);
        assert_eq!(read(&mut rng, 0x0c), 0x10_0000);
        assert_eq!(read(&mut rng, 0x18), 1 << 17);
        assert_eq!(read(&mut rng, 0x24) & 0xff, 16);
    }

    /// Card #1577: the Raspberry Pi kernel's `bcm2711_rng200_init` sets
    /// the threshold and the FIFO threshold, then writes the divider with
    /// the whole enable field, and its read polls the bit count until it is
    /// past 16 with no limit and no wait flag. The generator runs on that
    /// write, and the read finds words; disabled as `iproc_rng200_cleanup`
    /// does it, it stops again.
    #[test]
    fn the_raspberry_pi_kernel_enables_the_generator_with_the_whole_field() {
        let mut rng = Rng200::new();
        assert_eq!(read(&mut rng, CTRL) & RBGEN_MASK, 0, "its init runs");
        write(&mut rng, BIT_COUNT_THRESHOLD, 0x40000);
        write(&mut rng, FIFO_COUNT, 2 << 8);
        assert_eq!(read(&mut rng, TOTAL_BIT_COUNT), 0);
        write(&mut rng, CTRL, 0x7fff);
        assert!(
            read(&mut rng, TOTAL_BIT_COUNT) > 16,
            "the warm-up loop ends"
        );
        assert_eq!(read(&mut rng, FIFO_COUNT) & 0xff, FIFO_WORDS);
        read(&mut rng, FIFO_DATA);
        let ctrl = read(&mut rng, CTRL) & !RBGEN_MASK;
        write(&mut rng, CTRL, ctrl);
        assert_eq!(read(&mut rng, TOTAL_BIT_COUNT), 0);
        assert_eq!(read(&mut rng, FIFO_COUNT) & 0xff, 0);
    }

    #[test]
    fn a_running_generator_has_a_full_fifo_of_words_that_differ() {
        let mut rng = Rng200::new();
        assert_eq!(read(&mut rng, FIFO_COUNT), 0);
        assert_eq!(read(&mut rng, FIFO_DATA), 0);
        rng.write(BIT_COUNT_THRESHOLD, &0x4_0000u32.to_le_bytes());
        rng.write(FIFO_COUNT, &(2u32 << 8).to_le_bytes());
        rng.write(CTRL, &(3u32 << 13 | 1).to_le_bytes());
        assert!(read(&mut rng, TOTAL_BIT_COUNT) > read(&mut rng, BIT_COUNT_THRESHOLD));
        assert_eq!(read(&mut rng, FIFO_COUNT), 2 << 8 | 16);
        let words: Vec<u32> = (0..8).map(|_| read(&mut rng, FIFO_DATA)).collect();
        assert!(words.windows(2).any(|pair| pair[0] != pair[1]));
        assert_eq!(read(&mut rng, TOTAL_BIT_COUNT), WARM + 8 * 32);
        assert_eq!(read(&mut rng, INT_STATUS), (1 << 17) | 1);
        write(&mut rng, INT_STATUS, 1);
        assert_eq!(read(&mut rng, INT_STATUS), 1 << 17);
        write(&mut rng, INT_ENABLE, u32::MAX);
        assert_eq!(read(&mut rng, INT_ENABLE), 0x8002_0021);
        rng.write(CTRL, &0u32.to_le_bytes());
        assert_eq!(read(&mut rng, FIFO_COUNT), 2 << 8);
    }
}
