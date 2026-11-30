//! The register files of tier T2 (DESIGN.md RD2, "Three tiers"): blocks
//! that keep what is written and read what lets the driver finish its
//! probe, with no function behind them. Each kind names the bits that it
//! reads as done.
//!
//! - `Cprman`, the clock manager: every write carries the password, which a
//!   read does not give back. The PLLs read as locked (`CM_LOCK`), and a
//!   clock is busy exactly while it is enabled, so a driver that turns one
//!   off and waits for it to stop never waits. The power-on values are the ones that QEMU's
//!   `raspi4b` reads, so that the kernel computes the same rates (RS6, the
//!   oracle file).
//! - `Gpio`: the function selects and the pulls are kept. A pin that is an
//!   output reads the level last set, an input reads 0 (RQ1).
//! - `Avs`: the temperature monitor reads a valid 45 degrees.
//! - `Thermal`: the temperature sensor of the BCM2837 (group B1, card
//!   RC13) reads valid, with the value that QEMU's `raspi3b` reads over
//!   qtest (`0x6cf`: the valid bit 10 and 719, 25 degrees with the slope
//!   and offset of the BCM2837 in Linux's `bcm2835_thermal`).
//! - `SdhciNoCard`: an SD host with no card: a reset ends at once, an
//!   internal clock is stable as soon as it runs, and no card is present.
//! - `Plain`: keeps what is written, as the ARM-local block of the BCM2711,
//!   whose interrupts the GIC carries.
//! - `Asb`: the AXI bridges of the power manager (the `asb` range of
//!   `watchdog@7e100000`; card RC9). The bridge ID at 0x20 reads `BRDG`,
//!   which `bcm2835-power` checks before it registers its domains (RS6:
//!   the kernel's first read there, `RC1-REPORT.md`), and each control
//!   register acknowledges (bit 1) what it is asked (bit 0, stop) at once
//!   (*from memory* of the BCM2835 power domain binding's driver).
//!   `RpividAsb` is the same for the BCM2711's second block, the
//!   `rpivid_asb` range, which the driver checks the same way.

use super::PASSWORD;
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Cprman,
    Gpio,
    Avs,
    Thermal,
    SdhciNoCard,
    Asb,
    RpividAsb,
}

/// The bridge ID of the ASB block and what it reads: "BRDG".
const ASB_ID: (u64, u32) = (0x20, 0x6272_6467);

/// `CM_LOCK` and its lock bits of PLLA to PLLH.
const CM_LOCK: u64 = 0x114;
const CM_LOCK_ALL: u32 = 0x1f00;
/// The busy bit and the enable bit of a clock's control register.
const CM_BUSY: u32 = 1 << 7;
const CM_ENAB: u32 = 1 << 4;
/// What the temperature register of the AVS monitor reads: valid (bits 16
/// and 10) and the raw value of 45 degrees, as the BCM2711 thermal driver
/// computes it (slope -487, offset 410040).
const AVS_TEMPERATURE: (u64, u32) = (0x200, 1 << 16 | 1 << 10 | 749);
/// What the status register of the BCM2837's sensor reads (`TSENSSTAT`).
const THERMAL_STATUS: (u64, u32) = (0x04, 0x6cf);

/// The power-on values of the clock manager of QEMU's `raspi4b` (the reads
/// at reset of `docs/hwref/raspi4b-devices-oracle.json`, the run `cprman`):
/// offset and value, for each register that does not read 0.
pub const CPRMAN_RESET: &[(u64, u32)] = &[
    (0x0008, 0x245),
    (0x000c, 0x3000),
    (0x0028, 0x244),
    (0x002c, 0x3000),
    (0x0030, 0x244),
    (0x0034, 0x3000),
    (0x0070, 0x200),
    (0x0078, 0x96),
    (0x007c, 0x14000),
    (0x0080, 0x291),
    (0x0084, 0x249f00),
    (0x0090, 0x91),
    (0x0094, 0x4000),
    (0x0098, 0x200),
    (0x00a0, 0x200),
    (0x00a8, 0x200),
    (0x00e0, 0x91),
    (0x00e4, 0xa000),
    (0x00e8, 0x291),
    (0x00ec, 0x13333),
    (0x00f0, 0x296),
    (0x00f4, 0xa6ab),
    (0x00f8, 0x97),
    (0x00fc, 0x2000),
    (0x0104, 0x8a),
    (0x0108, 0x228),
    (0x010c, 0x20a),
    (0x0114, 0x1f00),
    (0x01a8, 0x4006),
    (0x01ac, 0x3000),
    (0x01c0, 0x295),
    (0x01c4, 0x6000),
    (0x1014, 0x144000),
    (0x101c, 0x100),
    (0x1034, 0x144000),
    (0x103c, 0x100),
    (0x1054, 0x144000),
    (0x105c, 0x100),
    (0x1070, 0x900000),
    (0x1074, 0xc),
    (0x1100, 0x2103a),
    (0x1120, 0x2103e),
    (0x1140, 0x21034),
    (0x1160, 0x2102d),
    (0x1200, 0x98000),
    (0x1220, 0x80000),
    (0x1240, 0x15556),
    (0x1300, 0x100),
    (0x1320, 0x100),
    (0x1340, 0x100),
    (0x1360, 0x4),
    (0x1400, 0x3),
    (0x1420, 0x100),
    (0x1440, 0x4),
    (0x1520, 0x2),
    (0x1540, 0x4),
    (0x1600, 0x100),
    (0x1620, 0x2),
    (0x1640, 0x100),
];

/// The power-on pulls of the GPIO block of QEMU's `raspi4b` (the run
/// `gpio`): the pull-up and pull-down registers of the BCM2711.
pub const GPIO_RESET: &[(u64, u32)] = &[
    (0xe4, 0xaaa9_5555),
    (0xe8, 0xa0aa_aaaa),
    (0xec, 0x50aa_a95a),
    (0xf0, 0x0005_5555),
];

pub struct RegisterFile {
    kind: Kind,
    /// What tells the file apart in a snapshot where a machine has several
    /// of its kind (the Pi 5's, card RC17); `None` names it by its kind.
    name: Option<String>,
    registers: Vec<u32>,
    reset: &'static [(u64, u32)],
}

impl RegisterFile {
    pub fn new(kind: Kind, size: u64, reset: &'static [(u64, u32)]) -> Self {
        let mut file = Self {
            kind,
            name: None,
            registers: vec![0; (size / 4) as usize],
            reset,
        };
        file.power_on();
        file
    }

    /// The file named `name` in a snapshot: a machine with several files of
    /// one kind names each (card RC17).
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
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
                } else if offset < 0x200 && offset.is_multiple_of(8) {
                    // A clock is busy while it is enabled, and stops at
                    // once (`ENAB` is bit 4).
                    (value & !CM_BUSY) | (value & CM_ENAB) << 3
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
            Kind::Avs if offset == AVS_TEMPERATURE.0 => AVS_TEMPERATURE.1,
            Kind::Avs => value,
            Kind::Thermal if offset == THERMAL_STATUS.0 => THERMAL_STATUS.1,
            Kind::Thermal => value,
            Kind::Asb | Kind::RpividAsb if offset == ASB_ID.0 => ASB_ID.1,
            // The acknowledgement (bit 1) follows the stop request (bit 0).
            Kind::Asb | Kind::RpividAsb => (value & !2) | (value & 1) << 1,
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

const MAGIC: &[u8; 8] = b"RPIREG01";

impl Snapshot for RegisterFile {
    /// A file of a kind that a machine has once is named by its kind,
    /// else by the name the machine gave it.
    fn state_id(&self) -> String {
        match &self.name {
            Some(name) => format!("raspi/regfile-{name}"),
            None => format!("raspi/regfile-{:?}", self.kind).to_ascii_lowercase(),
        }
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(MAGIC, &self.registers)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let registers: Vec<u32> = super::load_state(MAGIC, bytes, &self.state_id())?;
        if registers.len() != self.registers.len() {
            return Err(DeviceError::State(format!(
                "{}: the state has another count of registers",
                self.state_id()
            )));
        }
        self.registers = registers;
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
    fn the_asb_names_its_bridge_and_acknowledges_a_stop_at_once() {
        let mut file = RegisterFile::new(Kind::Asb, 0x100, &[]);
        assert_eq!(read(&mut file, 0x20), 0x6272_6467);
        assert_eq!(read(&mut file, 0x08), 0);
        write(&mut file, 0x08, 1);
        assert_eq!(read(&mut file, 0x08), 0b11);
        write(&mut file, 0x08, 0);
        assert_eq!(read(&mut file, 0x08), 0);
    }

    #[test]
    fn the_clock_manager_wants_the_password_and_is_locked_and_never_busy() {
        let mut file = RegisterFile::new(Kind::Cprman, 0x2000, &[]);
        write(&mut file, 0xf0, 0x91);
        assert_eq!(read(&mut file, 0xf0), 0);
        write(&mut file, 0xf0, PASSWORD | 0x91);
        assert_eq!(read(&mut file, 0xf0), 0x91);
        write(&mut file, 0xf0, PASSWORD | 0x81);
        assert_eq!(read(&mut file, 0xf0), 0x01);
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
        let mut avs = RegisterFile::new(Kind::Avs, 0xf00, &[]);
        assert_eq!(read(&mut avs, 0x200) & 0x3ff, 749);
    }

    /// The BCM2837's sensor reads as QEMU's `raspi3b` does (card RC13):
    /// valid, 719, whatever is written; its control register is kept.
    #[test]
    fn the_thermal_sensor_of_b1_reads_valid() {
        let mut thermal = RegisterFile::new(Kind::Thermal, 0x100, &[]);
        assert_eq!(read(&mut thermal, 0x00), 0);
        assert_eq!(read(&mut thermal, 0x04), 0x6cf);
        thermal.write(0x00, &0x0300_0001u32.to_le_bytes());
        thermal.write(0x04, &0u32.to_le_bytes());
        assert_eq!(read(&mut thermal, 0x00), 0x0300_0001);
        assert_eq!(read(&mut thermal, 0x04), 0x6cf);
    }

    /// A machine with several files of one kind names each in a snapshot
    /// (the Pi 5's, card RC17); a file it has once keeps its kind's id.
    #[test]
    fn a_named_file_has_its_own_snapshot_section() {
        use crate::Snapshot;
        let plain = RegisterFile::new(Kind::Plain, 0x10, &[]);
        assert_eq!(plain.state_id(), "raspi/regfile-plain");
        let mut named = RegisterFile::new(Kind::Plain, 0x10, &[]).named("107d508500");
        assert_eq!(named.state_id(), "raspi/regfile-107d508500");
        write(&mut named, 4, 0x55);
        let saved = named.save_state().unwrap();
        let mut back = RegisterFile::new(Kind::Plain, 0x10, &[]).named("107d508500");
        back.restore_state(&saved).unwrap();
        assert_eq!(read(&mut back, 4), 0x55);
    }
}
