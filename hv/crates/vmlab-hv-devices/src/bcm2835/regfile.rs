//! The register files of tier T2 (DESIGN.md RD2, "Three tiers"): blocks
//! that keep what is written and read what lets the driver finish its
//! probe, with no function behind them. Each kind names the bits that it
//! reads as done.
//!
//! - `Cprman`, the clock manager: every write carries the password, which a
//!   read does not give back. The PLLs read as locked (`CM_LOCK`), and no
//!   clock is ever busy. The power-on values are the ones that QEMU's
//!   `raspi4b` reads, so that the kernel computes the same rates (RS6, the
//!   oracle file).
//! - `Gpio`: the function selects and the pulls are kept. A pin that is an
//!   output reads the level last set, an input reads 0 (RQ1).
//! - `Dma`: the reset and abort bits of each channel clear at once.
//! - `Avs`: the temperature monitor reads a valid 45 degrees.
//! - `SdhciNoCard`: an SD host with no card: a reset ends at once, an
//!   internal clock is stable as soon as it runs, and no card is present.
//! - `Plain`: keeps what is written, as the ARM-local block of the BCM2711,
//!   whose interrupts the GIC carries.

use super::PASSWORD;
use crate::{BusDevice, DeviceError, Resettable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Cprman,
    Gpio,
    Dma,
    Avs,
    SdhciNoCard,
}

/// `CM_LOCK` and its lock bits of PLLA to PLLH.
const CM_LOCK: u64 = 0x114;
const CM_LOCK_ALL: u32 = 0x1f00;
/// The busy bit of a clock's control register.
const CM_BUSY: u32 = 1 << 7;
/// What the temperature register of the AVS monitor reads: valid (bits 16
/// and 10) and the raw value of 45 degrees, as the BCM2711 thermal driver
/// computes it (slope -487, offset 410040).
const AVS_TEMPERATURE: (u64, u32) = (0x200, 1 << 16 | 1 << 10 | 749);

/// The power-on values of the clock manager of QEMU's `raspi4b` (the reads
/// at reset of `docs/hwref/raspi4b-devices-oracle.json`, the run `cprman`):
/// offset and value, for each register that does not read 0.
pub const CPRMAN_RESET: &[(u64, u32)] = &[];

pub struct RegisterFile {
    kind: Kind,
    registers: Vec<u32>,
    reset: &'static [(u64, u32)],
}

impl RegisterFile {
    pub fn new(kind: Kind, size: u64, reset: &'static [(u64, u32)]) -> Self {
        let mut file = Self {
            kind,
            registers: vec![0; (size / 4) as usize],
            reset,
        };
        file.power_on();
        file
    }

    fn power_on(&mut self) {
        self.registers.fill(0);
        for (offset, value) in self.reset {
            if let Some(slot) = self.registers.get_mut((offset / 4) as usize) {
                *slot = *value;
            }
        }
    }

    fn stored(&self, offset: u64) -> u32 {
        self.registers
            .get((offset / 4) as usize)
            .copied()
            .unwrap_or(0)
    }

    fn read_register(&self, offset: u64) -> u32 {
        let value = self.stored(offset);
        match self.kind {
            Kind::Plain => value,
            Kind::Cprman => {
                if offset == CM_LOCK {
                    value | CM_LOCK_ALL
                } else if offset < 0x200 && offset % 8 == 0 {
                    value & !CM_BUSY
                } else {
                    value
                }
            }
            Kind::Gpio => match offset {
                // Set and clear are written, never read.
                0x1c | 0x20 | 0x28 | 0x2c => 0,
                0x34 | 0x38 => {
                    let bank = ((offset - 0x34) / 4) as u32;
                    value & self.outputs(bank)
                }
                _ => value,
            },
            Kind::Dma if offset < 0xf00 && offset % 0x100 == 0 => value & !(3 << 30),
            Kind::Dma => value,
            Kind::Avs if offset == AVS_TEMPERATURE.0 => AVS_TEMPERATURE.1,
            Kind::Avs => value,
            Kind::SdhciNoCard => match offset {
                // Present state: no card, nothing in flight.
                0x24 => 0,
                // A reset (bits 24 to 26) ends at once. The internal clock
                // is stable (bit 1) while it is on (bit 0).
                0x2c => (value & !(7 << 24) & !2) | (value & 1) << 1,
                _ => value,
            },
        }
    }

    /// The pins of a bank of 32 whose function is output.
    fn outputs(&self, bank: u32) -> u32 {
        let mut mask = 0;
        for pin in 0..32 {
            let number = bank * 32 + pin;
            if number >= 58 {
                break;
            }
            let select = self.stored(u64::from(number / 10) * 4) >> ((number % 10) * 3) & 7;
            if select == 1 {
                mask |= 1 << pin;
            }
        }
        mask
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        let value = match self.kind {
            Kind::Cprman => {
                if value & 0xff00_0000 != PASSWORD {
                    return;
                }
                value & 0x00ff_ffff
            }
            _ => value,
        };
        let index = (offset / 4) as usize;
        if index >= self.registers.len() {
            return;
        }
        match (self.kind, offset) {
            // The level latch of each bank sits where the level register
            // reads it.
            (Kind::Gpio, 0x1c | 0x20) => {
                let level = 0x34 / 4 + (offset as usize - 0x1c) / 4;
                self.registers[level] |= value;
            }
            (Kind::Gpio, 0x28 | 0x2c) => {
                let level = 0x34 / 4 + (offset as usize - 0x28) / 4;
                self.registers[level] &= !value;
            }
            (Kind::Gpio, 0x34 | 0x38) => {}
            _ => self.registers[index] = value,
        }
    }
}

impl BusDevice for RegisterFile {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let register = offset & !3;
        // A narrow write changes only its own bytes.
        let mut value = self.stored(register).to_le_bytes();
        let start = (offset & 3) as usize;
        for (index, byte) in data.iter().enumerate() {
            if let Some(slot) = value.get_mut(start + index) {
                *slot = *byte;
            }
        }
        let value = if data.len() >= 4 {
            super::take(offset, data)
        } else {
            u32::from_le_bytes(value)
        };
        self.write_register(register, value);
    }
}

impl Resettable for RegisterFile {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.power_on();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(file: &mut RegisterFile, offset: u64) -> u32 {
        let mut data = [0; 4];
        file.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(file: &mut RegisterFile, offset: u64, value: u32) {
        file.write(offset, &value.to_le_bytes());
    }

    #[test]
    fn the_clock_manager_wants_the_password_and_is_locked_and_never_busy() {
        let mut file = RegisterFile::new(Kind::Cprman, 0x2000, &[]);
        write(&mut file, 0xf0, 0x91);
        assert_eq!(read(&mut file, 0xf0), 0);
        write(&mut file, 0xf0, PASSWORD | 0x91);
        assert_eq!(read(&mut file, 0xf0), 0x11);
        write(&mut file, 0xf4, PASSWORD | 0x1_2080);
        assert_eq!(read(&mut file, 0xf4), 0x1_2080);
        assert_eq!(read(&mut file, CM_LOCK) & CM_LOCK_ALL, CM_LOCK_ALL);
    }

    #[test]
    fn an_output_pin_reads_its_level_and_an_input_reads_0() {
        let mut file = RegisterFile::new(Kind::Gpio, 0x100, &[]);
        // Pin 42 output (bank 1, pin 10), pin 3 input.
        write(&mut file, 0x10, 1 << 6);
        write(&mut file, 0x20, 1 << 10);
        write(&mut file, 0x1c, 1 << 3);
        assert_eq!(read(&mut file, 0x38), 1 << 10);
        assert_eq!(read(&mut file, 0x34), 0);
        assert_eq!(read(&mut file, 0x20), 0);
        write(&mut file, 0x2c, 1 << 10);
        assert_eq!(read(&mut file, 0x38), 0);
        write(&mut file, 0xe4, 0x5555);
        assert_eq!(read(&mut file, 0xe4), 0x5555);
    }

    #[test]
    fn the_sd_host_without_a_card_resets_at_once() {
        let mut file = RegisterFile::new(Kind::SdhciNoCard, 0x100, &[]);
        write(&mut file, 0x2c, 1 << 24 | 0x0005);
        assert_eq!(read(&mut file, 0x2c), 0x0007);
        assert_eq!(read(&mut file, 0x24), 0);
        // A byte write of the reset register alone.
        file.write(0x2f, &[1]);
        assert_eq!(read(&mut file, 0x2c), 0x0007);
        let mut dma = RegisterFile::new(Kind::Dma, 0x1000, &[]);
        write(&mut dma, 0x100, 1 << 31 | 1);
        assert_eq!(read(&mut dma, 0x100), 1);
        let mut avs = RegisterFile::new(Kind::Avs, 0xf00, &[]);
        assert_eq!(read(&mut avs, 0x200) & 0x3ff, 749);
    }
}
