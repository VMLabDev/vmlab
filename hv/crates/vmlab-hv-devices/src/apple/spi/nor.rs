//! A serial NOR flash on the SPI bus (phase macos-m1, card #2784, MC7b):
//! the chip behind the node `spinor` of the M1's tree, which holds the
//! NVRAM store among other parts.
//!
//! The content is vmlab-hv's own: erased flash, and what the machine
//! writes into it before the boot ([`Nor::load`]). It lives with the
//! machine's state (a snapshot has it) and starts new at each start of
//! vmlab-hv.
//!
//! Sources: the command set that serial NOR flashes share, as the data
//! sheets of such parts give it and as Linux's `include/linux/mtd/spi-nor.h`
//! names it (W4). Read for facts, nothing copied.
//!
//! The commands, each from the fall of chip select to its rise:
//!
//! - `0x9f`: the identification, three bytes ([`Nor::id`]).
//! - `0x05`: the status, for as long as the controller clocks. Bit 1 is
//!   the write enable latch. Bit 0, write in progress, is never set: a
//!   program and an erase end at the rise of chip select (mark D).
//! - `0x06` and `0x04`: set and clear the write enable latch.
//! - `0x03`: read from a 24-bit address on. `0x0b`: the same after one
//!   dummy byte. The address wraps at the end of the chip.
//! - `0x02`: program from a 24-bit address on, inside its page of 256
//!   bytes, where the address wraps. A program clears bits and sets none.
//! - `0x20`, `0x52`, `0xd8`: erase the block of 4 KiB, 32 KiB or 64 KiB
//!   that holds the 24-bit address. `0x60` and `0xc7`: erase the chip.
//! - A program and an erase need the write enable latch and clear it.
//! - `0x01` (write the status) takes its bytes and changes nothing: no
//!   block is protected. `0x35` reads a second status of 0.
//! - Every other command is counted and logged once, and reads all ones.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::SpiTarget;
use crate::{DeviceError, Resettable, Snapshot};

/// The commands.
pub const WRITE_STATUS: u8 = 0x01;
pub const PROGRAM: u8 = 0x02;
pub const READ: u8 = 0x03;
pub const WRITE_DISABLE: u8 = 0x04;
pub const READ_STATUS: u8 = 0x05;
pub const WRITE_ENABLE: u8 = 0x06;
pub const FAST_READ: u8 = 0x0b;
pub const ERASE_4K: u8 = 0x20;
pub const READ_STATUS_2: u8 = 0x35;
pub const ERASE_32K: u8 = 0x52;
pub const ERASE_CHIP: u8 = 0x60;
pub const READ_ID: u8 = 0x9f;
pub const ERASE_CHIP_2: u8 = 0xc7;
pub const ERASE_64K: u8 = 0xd8;

/// The write enable latch in the status.
pub const STATUS_WEL: u8 = 1 << 1;

/// The page of a program.
pub const PAGE: u32 = 256;
/// The unit that the content is kept in: the smallest erase block.
pub const SECTOR: u32 = 0x1000;

/// What follows the command byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    /// Nothing selected the chip, or the command is over.
    Idle,
    /// The command byte comes next.
    Command,
    /// Address bytes come: how many are still to come.
    Address { command: u8, left: u8 },
    /// The dummy byte of a fast read.
    Dummy,
    /// Bytes of the content go out.
    Read,
    /// Bytes of a program come in.
    Program,
    /// The status goes out.
    Status,
    /// The identification goes out: the next byte.
    Id(u8),
    /// Bytes that mean nothing here come or go.
    Ignore { reads: u8 },
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    /// The sectors that are not erased, by their number.
    sectors: BTreeMap<u32, Vec<u8>>,
    phase: Phase,
    address: u32,
    write_enabled: bool,
    /// An erase that the rise of chip select runs: the first byte and
    /// the length.
    erase: Option<(u32, u32)>,
    /// The commands that the model does not know, with their counts.
    unknown: BTreeMap<u8, u64>,
}

/// The flash chip.
pub struct Nor {
    state: State,
    size: u32,
    id: [u8; 3],
    /// The key of its snapshot section.
    name: String,
}

impl Nor {
    /// A chip of `size` bytes, a power of two of at least one sector and
    /// at most 16 MiB (the commands have 24-bit addresses), all erased,
    /// that names itself with `id`.
    pub fn new(name: impl Into<String>, size: u32, id: [u8; 3]) -> Self {
        assert!(size.is_power_of_two() && (SECTOR..=1 << 24).contains(&size));
        Self {
            state: State {
                sectors: BTreeMap::new(),
                phase: Phase::Idle,
                address: 0,
                write_enabled: false,
                erase: None,
                unknown: BTreeMap::new(),
            },
            size,
            id,
            name: name.into(),
        }
    }

    /// The size of the chip in bytes.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// The three bytes that the chip names itself with.
    pub fn id(&self) -> [u8; 3] {
        self.id
    }

    /// Put `bytes` into the chip at `at`, as the factory does: no erase
    /// and no latch.
    pub fn load(&mut self, at: u32, bytes: &[u8]) {
        for (n, byte) in bytes.iter().enumerate() {
            self.set(at.wrapping_add(n as u32), *byte);
        }
    }

    /// `length` bytes of the content from `at`.
    pub fn content(&self, at: u32, length: u32) -> Vec<u8> {
        (0..length).map(|n| self.get(at.wrapping_add(n))).collect()
    }

    /// The commands that the model does not know and the guest sent, with
    /// their counts.
    pub fn unknown(&self) -> Vec<(u8, u64)> {
        self.state
            .unknown
            .iter()
            .map(|(command, count)| (*command, *count))
            .collect()
    }

    fn get(&self, at: u32) -> u8 {
        let at = at & (self.size - 1);
        self.state
            .sectors
            .get(&(at / SECTOR))
            .map_or(0xff, |sector| sector[(at % SECTOR) as usize])
    }

    fn set(&mut self, at: u32, byte: u8) {
        let at = at & (self.size - 1);
        if byte == 0xff && !self.state.sectors.contains_key(&(at / SECTOR)) {
            return;
        }
        self.state
            .sectors
            .entry(at / SECTOR)
            .or_insert_with(|| vec![0xff; SECTOR as usize])[(at % SECTOR) as usize] = byte;
    }

    fn command(&mut self, command: u8) -> Phase {
        match command {
            READ_ID => Phase::Id(0),
            READ_STATUS => Phase::Status,
            READ_STATUS_2 => Phase::Ignore { reads: 0 },
            WRITE_STATUS => Phase::Ignore { reads: 0xff },
            WRITE_ENABLE => {
                self.state.write_enabled = true;
                Phase::Ignore { reads: 0xff }
            }
            WRITE_DISABLE => {
                self.state.write_enabled = false;
                Phase::Ignore { reads: 0xff }
            }
            READ | FAST_READ | PROGRAM | ERASE_4K | ERASE_32K | ERASE_64K => {
                self.state.address = 0;
                Phase::Address { command, left: 3 }
            }
            ERASE_CHIP | ERASE_CHIP_2 => {
                if self.state.write_enabled {
                    self.state.erase = Some((0, self.size));
                }
                Phase::Ignore { reads: 0xff }
            }
            other => {
                let count = self.state.unknown.entry(other).or_insert(0);
                if *count == 0 {
                    log::debug!(
                        "{}: the guest sends the command {other:#04x}, which the flash does not know",
                        self.name
                    );
                }
                *count += 1;
                Phase::Ignore { reads: 0xff }
            }
        }
    }

    /// The last address byte of `command` has come.
    fn addressed(&mut self, command: u8) -> Phase {
        match command {
            READ => Phase::Read,
            FAST_READ => Phase::Dummy,
            PROGRAM if self.state.write_enabled => Phase::Program,
            ERASE_4K | ERASE_32K | ERASE_64K if self.state.write_enabled => {
                let length = match command {
                    ERASE_4K => SECTOR,
                    ERASE_32K => 8 * SECTOR,
                    _ => 16 * SECTOR,
                }
                .min(self.size);
                self.state.erase = Some((self.state.address & !(length - 1), length));
                Phase::Ignore { reads: 0xff }
            }
            _ => Phase::Ignore { reads: 0xff },
        }
    }
}

impl SpiTarget for Nor {
    fn select(&mut self, selected: bool) {
        if selected {
            self.state.phase = Phase::Command;
            self.state.erase = None;
            return;
        }
        // A program or an erase runs at the rise of chip select and
        // takes the latch with it.
        if let Some((from, length)) = self.state.erase.take() {
            for sector in from / SECTOR..(from + length).div_ceil(SECTOR) {
                self.state.sectors.remove(&sector);
            }
            self.state.write_enabled = false;
        }
        if self.state.phase == Phase::Program {
            self.state.write_enabled = false;
        }
        self.state.phase = Phase::Idle;
    }

    fn transfer(&mut self, out: u8) -> u8 {
        let (next, back) = match self.state.phase {
            Phase::Idle => (Phase::Idle, 0xff),
            Phase::Command => (self.command(out), 0xff),
            Phase::Address { command, left } => {
                self.state.address = self.state.address << 8 | u32::from(out);
                let next = if left == 1 {
                    self.addressed(command)
                } else {
                    Phase::Address {
                        command,
                        left: left - 1,
                    }
                };
                (next, 0xff)
            }
            Phase::Dummy => (Phase::Read, 0xff),
            Phase::Read => {
                let byte = self.get(self.state.address);
                self.state.address = self.state.address.wrapping_add(1);
                (Phase::Read, byte)
            }
            Phase::Program => {
                let at = self.state.address;
                let old = self.get(at);
                self.set(at, old & out);
                // The address wraps inside the page.
                self.state.address = at & !(PAGE - 1) | at.wrapping_add(1) & (PAGE - 1);
                (Phase::Program, 0xff)
            }
            Phase::Status => (
                Phase::Status,
                if self.state.write_enabled {
                    STATUS_WEL
                } else {
                    0
                },
            ),
            Phase::Id(at) => (
                Phase::Id(at.saturating_add(1)),
                self.id.get(usize::from(at)).copied().unwrap_or(0),
            ),
            Phase::Ignore { reads } => (Phase::Ignore { reads }, reads),
        };
        self.state.phase = next;
        back
    }
}

/// A reset of the machine leaves the content: the chip keeps it without
/// power. The command under way and the latch go.
impl Resettable for Nor {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state.phase = Phase::Idle;
        self.state.erase = None;
        self.state.write_enabled = false;
        Ok(())
    }
}

/// The content and the command under way.
impl Snapshot for Nor {
    fn state_id(&self) -> String {
        self.name.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        crate::apple::save_json(&self.name, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = crate::apple::load_json(&self.name, state)?;
        let sectors = self.size / SECTOR;
        if state
            .sectors
            .iter()
            .any(|(at, bytes)| *at >= sectors || bytes.len() != SECTOR as usize)
        {
            return Err(DeviceError::State(format!(
                "{}: a sector outside the chip",
                self.name
            )));
        }
        self.state = state;
        Ok(())
    }
}
