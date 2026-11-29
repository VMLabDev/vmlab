//! The register files of the Apple M1 (phase asahi tier T2, card Z2):
//! blocks that keep what is written and read back what lets their drivers
//! finish (S1). Three kinds: a plain file ([`RegisterFile`]: the pin
//! controllers and the clock generator of H10, the CPU implementation
//! registers of H8), the cluster frequency control of H9 ([`Cpufreq`]), and
//! the power manager of H6 with its CPU start block (`pmgr.rs`).
//!
//! Sources: for H9, W2, m1n1 v1.9.9 (`src/cpufreq.c`: the base of each
//! cluster's block, the p-state command at +0x20020 with its busy and set
//! bits, and the other words it writes), and W4, Linux's
//! `apple-soc-cpufreq.c` (the command at +0x20 and the status at +0x50 of
//! the node `performance-controller@210e20000`, the T8103 layout of the
//! current p-state); for H10, W4, `pinctrl-apple-gpio.c`,
//! `clk-apple-nco.c` and the nodes of `t8103.dtsi`; for H8, W2,
//! `src/smp.c` (the reset address at offset 0, with its lock bit). Read
//! for facts, nothing copied.

use crate::{BusDevice, DeviceError, Resettable};

/// A block of `size` bytes that keeps what is written. Accesses of 1, 2,
/// 4 and 8 bytes; it reads 0 at reset.
pub struct RegisterFile {
    bytes: Vec<u8>,
}

impl RegisterFile {
    pub fn new(size: u64) -> Self {
        Self {
            bytes: vec![0; size as usize],
        }
    }

    /// The 64-bit word at `offset`, for the machine.
    pub fn read_u64(&self, offset: u64) -> u64 {
        let mut word = [0; 8];
        self.read_bytes(offset, &mut word);
        u64::from_le_bytes(word)
    }

    pub fn write_u64(&mut self, offset: u64, value: u64) {
        self.write_bytes(offset, &value.to_le_bytes());
    }

    fn read_bytes(&self, offset: u64, data: &mut [u8]) {
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = self
                .bytes
                .get(offset as usize + index)
                .copied()
                .unwrap_or(0);
        }
    }

    fn write_bytes(&mut self, offset: u64, data: &[u8]) {
        for (index, byte) in data.iter().enumerate() {
            if let Some(slot) = self.bytes.get_mut(offset as usize + index) {
                *slot = *byte;
            }
        }
    }
}

impl BusDevice for RegisterFile {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.read_bytes(offset, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_bytes(offset, data);
    }
}

impl Resettable for RegisterFile {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.bytes.fill(0);
        Ok(())
    }
}

/// The block of one CPU cluster's frequency control, as m1n1 sees it from
/// its base (`0x2_10e0_0000` for the E cluster, `0x2_11e0_0000` for the P
/// cluster of the T8103).
pub const CPUFREQ_SIZE: u64 = 0x8_0000;
/// The p-state command, a 64-bit register, and the status.
pub const CPUFREQ_CMD: u64 = 0x2_0020;
pub const CPUFREQ_STATUS: u64 = 0x2_0050;
pub const CPUFREQ_CMD_BUSY: u64 = 1 << 31;
pub const CPUFREQ_CMD_SET: u64 = 1 << 25;
pub const CPUFREQ_CMD_APSC_BUSY: u64 = 1 << 7;
/// The p-state of the first field of the command.
const CPUFREQ_CMD_PS1: u64 = 0x1f;

/// One cluster's frequency control: a register file where a command with
/// `SET` takes effect at once. The status then reads the new p-state as
/// both its current and its target p-state, and no busy bit is ever set.
/// The frequency of the emulated CPU does not change (H9).
pub struct Cpufreq {
    file: RegisterFile,
}

impl Default for Cpufreq {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpufreq {
    pub fn new() -> Self {
        Self {
            file: RegisterFile::new(CPUFREQ_SIZE),
        }
    }
}

impl BusDevice for Cpufreq {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.file.read(offset, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.file.write(offset, data);
        if (CPUFREQ_CMD..CPUFREQ_CMD + 8).contains(&offset) {
            let command = self.file.read_u64(CPUFREQ_CMD);
            if command & CPUFREQ_CMD_SET != 0 {
                let pstate = command & CPUFREQ_CMD_PS1 & 0xf;
                let status = self.file.read_u64(CPUFREQ_STATUS) & !0xff;
                self.file
                    .write_u64(CPUFREQ_STATUS, status | pstate << 4 | pstate);
            }
            self.file.write_u64(
                CPUFREQ_CMD,
                command & !(CPUFREQ_CMD_SET | CPUFREQ_CMD_BUSY | CPUFREQ_CMD_APSC_BUSY),
            );
        }
    }
}

impl Resettable for Cpufreq {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.file.reset()
    }
}

#[cfg(test)]
mod tests;
