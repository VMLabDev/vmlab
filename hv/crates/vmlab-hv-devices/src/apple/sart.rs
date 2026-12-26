//! SART, the list of memory ranges that the NVMe coprocessor of the Apple
//! M1 may reach by itself (phase asahi K4, N11, card Z11): `iommu@27bc50000`
//! of `t8103.dtsi`, compatible `apple,t8103-sart`, the second version of the
//! block.
//!
//! Sources: W4, Linux's `drivers/soc/apple/sart.c` (16 entries; of entry
//! `n` the configuration word at `4 * n` with the flags in bits 31 to 24
//! and the size in 4K pages in bits 23 to 0, and the address in 4K pages
//! at `0x40 + 4 * n`; an entry with flags is in use, and one that is in use
//! when the driver probes belongs to the boot loader), its use by
//! `drivers/nvme/host/apple.c` (the buffers of RTKit's service endpoints are
//! the ranges it allows, the I/O buffers are not); W6, U-Boot's
//! `arch/arm/mach-apple/sart.c`, which reads and writes the same words.
//! Read for facts, nothing copied.
//!
//! What the model does. Every word is stored as written. A range is allowed
//! when an entry with flags covers it from end to end ([`Sart::allows`]):
//! the coprocessor's own DMA, the entries of its system log, goes through
//! that check (`ans.rs`). The DMA of the NVMe commands does not: it goes
//! through the NVMMU, the TCBs of `ans.rs`, as Linux's driver says. The
//! meaning of each flag bit is unknown to the open texts; any flag allows
//! (mark D). The boot stage leaves every entry empty.
//!
//! The throttles (card #3260, stop G1500). The kernel of macOS 27 reads
//! [`THROTTLES`] words from [`THROTTLE`] on, one time and with no write
//! before it (a trace of our model), and panics on a word of 0. No open
//! text names them. Under the monitors each reads [`NO_THROTTLE`], a
//! value of ours and the value of no chip (mark D): every bit set, for a
//! block that limits nothing, which is what the model does.

use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the block (`reg` of the Linux node).
pub const SIZE: u64 = 0x1_0000;
/// The entries of the list.
pub const ENTRIES: usize = 16;
/// The words of entry `n`.
pub const CONFIG: u64 = 0x00;
pub const PADDR: u64 = 0x40;
/// The fields of the configuration word.
pub const CONFIG_FLAGS_SHIFT: u32 = 24;
pub const CONFIG_SIZE: u32 = 0x00ff_ffff;
/// The words of the throttles, one each 8 bytes, and what they read.
pub const THROTTLE: u64 = 0x8014;
pub const THROTTLE_STEP: u64 = 8;
pub const THROTTLES: u64 = 3;
pub const NO_THROTTLE: u32 = u32::MAX;
/// The unit of the size and the address.
pub const PAGE_SHIFT: u32 = 12;

#[derive(serde::Serialize, serde::Deserialize)]
struct State {
    config: Vec<u32>,
    paddr: Vec<u32>,
}

/// A SART of the second version.
pub struct Sart {
    config: [u32; ENTRIES],
    paddr: [u32; ENTRIES],
    throttles: bool,
    id: String,
}

impl Sart {
    /// A SART with every entry empty, with the key `id` for its snapshot
    /// section.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            config: [0; ENTRIES],
            paddr: [0; ENTRIES],
            throttles: false,
            id: id.into(),
        }
    }

    /// The same SART, whose throttle words read [`NO_THROTTLE`] where
    /// `monitored`: a boot under the monitors, a kernel of macOS 27.
    pub fn under_monitors(mut self, monitored: bool) -> Self {
        self.throttles = monitored;
        self
    }

    /// Entry `n`: its flags, its address and its size in bytes.
    pub fn entry(&self, n: usize) -> (u8, u64, u64) {
        let config = self.config[n];
        (
            (config >> CONFIG_FLAGS_SHIFT) as u8,
            u64::from(self.paddr[n]) << PAGE_SHIFT,
            u64::from(config & CONFIG_SIZE) << PAGE_SHIFT,
        )
    }

    /// Whether an entry with flags covers `len` bytes at `address`.
    pub fn allows(&self, address: u64, len: u64) -> bool {
        let Some(end) = address.checked_add(len) else {
            return false;
        };
        (0..ENTRIES).any(|n| {
            let (flags, base, size) = self.entry(n);
            flags != 0 && base <= address && end <= base + size
        })
    }

    pub fn read_register(&self, offset: u64) -> u32 {
        let index = (offset % 0x40 / 4) as usize;
        match offset {
            0x00..0x40 => self.config[index],
            0x40..0x80 => self.paddr[index],
            _ if self.throttles
                && (0..THROTTLES).any(|n| offset == THROTTLE + THROTTLE_STEP * n) =>
            {
                NO_THROTTLE
            }
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        let index = (offset % 0x40 / 4) as usize;
        match offset {
            0x00..0x40 => self.config[index] = value,
            0x40..0x80 => self.paddr[index] = value,
            _ => log::debug!("{}: a write of {value:#x} to {offset:#x}", self.id),
        }
    }
}

impl BusDevice for Sart {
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

impl Resettable for Sart {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.config = [0; ENTRIES];
        self.paddr = [0; ENTRIES];
        Ok(())
    }
}

impl Snapshot for Sart {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(
            &self.id,
            &State {
                config: self.config.to_vec(),
                paddr: self.paddr.to_vec(),
            },
        )
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = super::load_json(&self.id, state)?;
        let (Ok(config), Ok(paddr)) = (
            <[u32; ENTRIES]>::try_from(state.config),
            <[u32; ENTRIES]>::try_from(state.paddr),
        ) else {
            return Err(DeviceError::State(format!(
                "{}: not {ENTRIES} entries",
                self.id
            )));
        };
        self.config = config;
        self.paddr = paddr;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
