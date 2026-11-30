//! The random number generator of the BCM2835 family at 0x3f10_4000 on the
//! boards of group B1 (phase raspi RD3, card RC13): the hardware behind
//! `brcm,bcm2835-rng`, which Linux's `bcm2835-rng` reads for `/dev/hwrng`.
//! The first boot of Raspberry Pi OS takes its new disk ID from there, so
//! without it the boot waits for ever.
//!
//! - 0x00 control: bit 0 runs the generator; the register keeps what is
//!   written.
//! - 0x04 status: the count of words in the FIFO in bits 24 to 31, and the
//!   warm-up count that the driver writes in bits 0 to 19, kept.
//! - 0x08 data: each read takes one word.
//! - 0x0c the FIFO threshold, which reads 0.
//! - 0x10 the interrupt mask, kept.
//!
//! What QEMU's `raspi3b` answers over qtest (RS6, card RC13) settled the
//! values: the status reads one word in the FIFO at all times, from reset
//! and with the generator off, and keeps the warm-up count written; the
//! data register gives a word at every read; the threshold reads 0 after a
//! write. The layout is that of the BSD driver of the block (RS5, FreeBSD
//! `bcm2835_rng.c`), *from memory*: no file was read. The words come from
//! the host's `getrandom`, as for the RNG200.

use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the block that the machine decodes: the five registers.
pub const SIZE: u64 = 0x20;

const CTRL: u64 = 0x00;
const STATUS: u64 = 0x04;
const DATA: u64 = 0x08;
const INT_MASK: u64 = 0x10;

/// The words that the status says are in the FIFO.
const FIFO_WORDS: u32 = 1;
/// The bits of the status that keep the warm-up count.
const WARMUP: u32 = 0x000f_ffff;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Rng {
    ctrl: u32,
    warmup: u32,
    int_mask: u32,
}

impl Rng {
    pub fn new() -> Self {
        Self::default()
    }

    fn word() -> u32 {
        let mut bytes = [0u8; 4];
        // SAFETY: the buffer is 4 writable bytes.
        let filled = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), 4, 0) };
        if filled != 4 {
            log::warn!("raspi rng: getrandom failed");
        }
        u32::from_le_bytes(bytes)
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        match offset {
            CTRL => self.ctrl,
            STATUS => FIFO_WORDS << 24 | self.warmup,
            DATA => Self::word(),
            INT_MASK => self.int_mask,
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            CTRL => self.ctrl = value,
            STATUS => self.warmup = value & WARMUP,
            INT_MASK => self.int_mask = value,
            _ => {}
        }
    }
}

impl BusDevice for Rng {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, super::take(offset, data));
    }
}

impl Resettable for Rng {
    fn reset(&mut self) -> Result<(), DeviceError> {
        *self = Self::default();
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIRNG35";

impl Snapshot for Rng {
    fn state_id(&self) -> String {
        "raspi/rng".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(MAGIC, self)
    }

    /// Only the registers come back: the words come from the host.
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Rng = super::load_state(MAGIC, bytes, "raspi/rng")?;
        if saved.warmup > WARMUP {
            return Err(DeviceError::State(
                "raspi/rng: the warm-up count is wider than its field".into(),
            ));
        }
        *self = saved;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rng: &mut Rng, offset: u64) -> u32 {
        let mut data = [0; 4];
        rng.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(rng: &mut Rng, offset: u64, value: u32) {
        rng.write(offset, &value.to_le_bytes());
    }

    /// The register answers of QEMU's `raspi3b` (card RC13, over qtest).
    #[test]
    fn the_generator_answers_as_qemus_raspi3b() {
        let mut rng = Rng::new();
        assert_eq!(read(&mut rng, CTRL), 0);
        assert_eq!(read(&mut rng, STATUS), 0x0100_0000);
        assert_eq!(read(&mut rng, INT_MASK), 0);
        // Linux's probe: the warm-up count, then the generator on.
        write(&mut rng, STATUS, 0x4_0000);
        write(&mut rng, CTRL, 1);
        assert_eq!(read(&mut rng, CTRL), 1);
        assert_eq!(read(&mut rng, STATUS), 0x0104_0000);
        let words: Vec<u32> = (0..6).map(|_| read(&mut rng, DATA)).collect();
        assert!(words.windows(2).any(|pair| pair[0] != pair[1]));
        write(&mut rng, INT_MASK, 1);
        write(&mut rng, 0x0c, 2);
        assert_eq!((read(&mut rng, 0x0c), read(&mut rng, INT_MASK)), (0, 1));
        // Off, the FIFO still reads one word, as QEMU's.
        write(&mut rng, CTRL, 0);
        assert_eq!(read(&mut rng, STATUS), 0x0104_0000);
        let saved = rng.save_state().unwrap();
        let mut back = Rng::new();
        back.restore_state(&saved).unwrap();
        assert_eq!(back.save_state().unwrap(), saved);
        rng.reset().unwrap();
        assert_eq!(read(&mut rng, STATUS), 0x0100_0000);
    }
}
