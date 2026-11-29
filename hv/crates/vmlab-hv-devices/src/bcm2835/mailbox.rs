//! The VideoCore mailbox of the BCM2835 family as the ARM sees it (RS1;
//! DESIGN.md RD1): mailbox 0 carries the VideoCore's answers to the ARM,
//! mailbox 1 the ARM's requests. The block of the device tree
//! (`brcm,bcm2835-mbox`, 0x40 bytes) holds:
//!
//! - 0x00 to 0x0c: read mailbox 0, the oldest answer. An empty mailbox
//!   reads 0xf, as QEMU's (RS6).
//! - 0x10 peek, 0x14 sender, 0x18 status (bit 31 full, bit 30 empty), 0x1c
//!   configuration (bit 0 enables the interrupt of an answer, bit 4 says
//!   that one waits).
//! - 0x20 to 0x2c: write mailbox 1. 0x38: its status.
//!
//! A message is a channel in its low four bits and an address in the rest.
//! The property channel (8) is answered at once: the buffer is read from
//! guest RAM, answered in place (`property.rs`), and the same message goes
//! back in mailbox 0. The interrupt line is high while an answer waits and
//! bit 0 of the configuration is set. The other channels are not served;
//! the first message of each is logged.

use std::collections::VecDeque;
use std::sync::Arc;

use vm_memory::{Bytes, GuestAddress};

use super::property::{MAX_BUFFER, Property};
use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The size of the register block.
pub const SIZE: u64 = 0x40;

/// What an empty mailbox reads.
const EMPTY_READ: u32 = 0x0f;
const FULL: u32 = 1 << 31;
const EMPTY: u32 = 1 << 30;
const CONFIG_IRQ: u32 = 1 << 0;
const CONFIG_PENDING: u32 = 1 << 4;
/// The depth of a mailbox (RS1).
const DEPTH: usize = 8;
const PROPERTY: u32 = 8;

pub struct Mailbox {
    memory: GuestMemory,
    /// The bits of a bus address that name RAM: the VideoCore sees the
    /// ARM's RAM through an alias above it.
    bus_mask: u32,
    irq: Arc<dyn IrqLine>,
    answers: VecDeque<u32>,
    config: u32,
    property: Property,
    /// The channels other than the property channel that a message came
    /// to, each logged once.
    ignored: u16,
}

impl Mailbox {
    pub fn new(
        memory: GuestMemory,
        bus_mask: u32,
        irq: Arc<dyn IrqLine>,
        property: Property,
    ) -> Self {
        Self {
            memory,
            bus_mask,
            irq,
            answers: VecDeque::new(),
            config: 0,
            property,
            ignored: 0,
        }
    }

    pub fn property(&self) -> &Property {
        &self.property
    }

    pub fn property_mut(&mut self) -> &mut Property {
        &mut self.property
    }

    fn update(&self) {
        self.irq
            .set_level(!self.answers.is_empty() && self.config & CONFIG_IRQ != 0);
    }

    fn status(&self) -> u32 {
        match self.answers.len() {
            0 => EMPTY,
            DEPTH.. => FULL,
            _ => 0,
        }
    }

    /// Answer a message to the property channel.
    fn serve(&mut self, message: u32) {
        let address = u64::from(message & !0xf & self.bus_mask);
        let mut size = [0u8; 4];
        if self
            .memory
            .read_slice(&mut size, GuestAddress(address))
            .is_err()
        {
            log::warn!("raspi mailbox: a property buffer at {address:#x} is outside RAM");
            return;
        }
        let size = (u32::from_le_bytes(size) as usize).min(MAX_BUFFER);
        let mut buffer = vec![0u8; size];
        if self
            .memory
            .read_slice(&mut buffer, GuestAddress(address))
            .is_err()
        {
            log::warn!("raspi mailbox: a property buffer at {address:#x} ends outside RAM");
            return;
        }
        if self.property.process(&mut buffer)
            && let Err(error) = self.memory.write_slice(&buffer, GuestAddress(address))
        {
            log::warn!("raspi mailbox: writing the answer at {address:#x}: {error}");
        }
        if self.answers.len() < DEPTH {
            self.answers.push_back(message);
        }
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        match offset {
            0x00..=0x0c => {
                let value = self.answers.pop_front().unwrap_or(EMPTY_READ);
                self.update();
                value
            }
            0x10 => self.answers.front().copied().unwrap_or(EMPTY_READ),
            0x18 => self.status(),
            0x1c => {
                let pending = if self.answers.is_empty() {
                    0
                } else {
                    CONFIG_PENDING
                };
                self.config | pending
            }
            // Mailbox 1 is empty: the VideoCore takes each request at once.
            0x38 => EMPTY,
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            0x1c => self.config = value & CONFIG_IRQ,
            0x20..=0x2c => {
                let channel = value & 0xf;
                if channel == PROPERTY {
                    self.serve(value);
                } else if self.ignored & (1 << channel) == 0 {
                    self.ignored |= 1 << channel;
                    log::info!("raspi mailbox: channel {channel} is not served");
                }
            }
            _ => {}
        }
        self.update();
    }
}

impl BusDevice for Mailbox {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, super::take(offset, data));
    }
}

impl Resettable for Mailbox {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.answers.clear();
        self.config = 0;
        self.ignored = 0;
        self.property.reset();
        self.update();
        Ok(())
    }
}
const MAGIC: &[u8; 8] = b"RPIMBX01";

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    answers: Vec<u32>,
    config: u32,
    ignored: u16,
    property: super::property::SavedProperty,
}

impl Snapshot for Mailbox {
    fn state_id(&self) -> String {
        "raspi/mailbox".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(
            MAGIC,
            &Saved {
                answers: self.answers.iter().copied().collect(),
                config: self.config,
                ignored: self.ignored,
                property: self.property.save(),
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_state(MAGIC, bytes, "raspi/mailbox")?;
        if saved.answers.len() > DEPTH || saved.config & !CONFIG_IRQ != 0 {
            return Err(DeviceError::State(
                "raspi/mailbox: the state is outside what the mailbox holds".into(),
            ));
        }
        self.property
            .restore(saved.property)
            .map_err(|e| DeviceError::State(format!("raspi/mailbox: {e}")))?;
        self.answers = saved.answers.into();
        self.config = saved.config;
        self.ignored = saved.ignored;
        self.update();
        Ok(())
    }
}

