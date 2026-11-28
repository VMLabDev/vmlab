//! An SD host controller of the SD Host Controller Simplified
//! Specification, version 3.00, with one slot (DESIGN.md RD2: the EMMC2 of
//! the BCM2711; RD4 adds the brcmstb form of the BCM2712).
//!
//! The registers are the spec's standard set: the SDMA address (also
//! argument 2), block size and count, argument, transfer mode and command,
//! the response, the buffer data port, the present state, host control 1,
//! power, block gap and wake-up control, clock and timeout control, the
//! software reset, the normal and error interrupt status with their status
//! and signal enables, the auto CMD error status, host control 2, the
//! capabilities, the maximum current, the force event registers, the ADMA
//! error status and address, the slot interrupt status and the version.
//! Any access width reaches them: Linux's `sdhci-iproc` makes 32-bit
//! accesses with shadow registers, the generic driver 8, 16 and 32-bit
//! ones. Writing the upper byte of the command register issues the
//! command; writing the upper byte of the SDMA address resumes an SDMA
//! transfer that stopped at its boundary.
//!
//! Data moves by the buffer data port (PIO), by SDMA, or by ADMA2 with
//! 32-bit descriptors. A DMA transfer runs to its end within the write
//! that issues the command (or resumes it), so the command complete and
//! transfer complete interrupts are raised together; a PIO transfer moves
//! a block each time the guest empties or fills the buffer. Auto CMD12 ends
//! a multiple-block transfer. A command with a busy response and no data
//! raises transfer complete with command complete, as the busy ends at
//! once. A command that the card does not answer raises the command
//! timeout error beside command complete, as QEMU's model does.
//!
//! The capabilities are those of QEMU's `raspi4b` (`0x0521_34b4`: a 52 MHz
//! base clock, 1024-byte blocks, high speed, 3.3 and 1.8 V) with SDMA and
//! ADMA2 added, which the BCM2711's EMMC2 has and its driver uses; no
//! 64-bit addressing, no UHS mode. The version register is QEMU's
//! (`0x2402`: vendor 0x24, specification 3.00).
//!
//! A DMA address is a bus address. The machine gives the window through
//! which the controller sees RAM, as the `dma-ranges` of its bus say: on
//! the Pi 4B's tree the first GiB of RAM at bus `0xc000_0000`.
//!
//! Sources: RS4, the SD Host Controller Simplified Specification, version
//! 3.00 (the registers, their bits, the SDMA boundary, the ADMA2
//! descriptor), from memory; RS6, QEMU 11.1.3's `generic-sdhci` on
//! `raspi4b` through qtest (`docs/hwref/raspi4b-sd-oracle.json`) for the
//! reset values, the capabilities and the order of the statuses; RS3, the
//! device tree `bcm2711-rpi-4-b.dtb` (the address, the interrupt, the
//! `dma-ranges` of `emmc2bus`). No QEMU source was read for this file.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use vm_memory::{Bytes, GuestAddress};

use super::card::{CardState, Response, SdCard};
use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The size of the register block.
pub const SIZE: u64 = 0x100;

/// QEMU's capabilities on `raspi4b`, with SDMA (bit 22) and ADMA2 (bit 19).
pub const CAPABILITIES: u64 = 0x0521_34b4 | 1 << 22 | 1 << 19;
/// The version register: vendor 0x24, specification 3.00.
pub const VERSION: u16 = 0x2402;

/// The normal interrupt status bits.
pub mod normal {
    pub const COMMAND_COMPLETE: u16 = 1 << 0;
    pub const TRANSFER_COMPLETE: u16 = 1 << 1;
    pub const BLOCK_GAP: u16 = 1 << 2;
    pub const DMA: u16 = 1 << 3;
    pub const BUFFER_WRITE_READY: u16 = 1 << 4;
    pub const BUFFER_READ_READY: u16 = 1 << 5;
    pub const CARD_INSERTION: u16 = 1 << 6;
    pub const CARD_REMOVAL: u16 = 1 << 7;
    pub const ERROR: u16 = 1 << 15;
}

/// The error interrupt status bits.
pub mod error {
    pub const COMMAND_TIMEOUT: u16 = 1 << 0;
    pub const DATA_TIMEOUT: u16 = 1 << 4;
    pub const AUTO_CMD: u16 = 1 << 8;
    pub const ADMA: u16 = 1 << 9;
}

const TM_DMA: u16 = 1 << 0;
const TM_BLOCK_COUNT: u16 = 1 << 1;
const TM_AUTO_CMD12: u16 = 1 << 2;
const TM_READ: u16 = 1 << 4;
const TM_MULTI: u16 = 1 << 5;

const CMD_RESPONSE: u16 = 3;
const CMD_RESPONSE_BUSY: u16 = 3;
const CMD_DATA: u16 = 1 << 5;
const CMD_ABORT: u16 = 3 << 6;

const RESET_ALL: u8 = 1 << 0;
const RESET_CMD: u8 = 1 << 1;
const RESET_DATA: u8 = 1 << 2;

/// Host control 1: the DMA select (bits 3 and 4).
const HC1_DMA_MASK: u8 = 3 << 3;
const HC1_ADMA2_32: u8 = 2 << 3;

/// The ADMA2 descriptor attributes.
const ADMA_VALID: u16 = 1 << 0;
const ADMA_END: u16 = 1 << 1;
const ADMA_INT: u16 = 1 << 2;
const ADMA_ACT_MASK: u16 = 3 << 4;
const ADMA_ACT_TRAN: u16 = 2 << 4;
const ADMA_ACT_LINK: u16 = 3 << 4;
/// The ADMA error state: fetching a descriptor (ST_FDS) or transferring
/// data (ST_TFR), and the length mismatch bit.
const ADMA_ERROR_FDS: u8 = 1;
const ADMA_ERROR_TFR: u8 = 3;
const ADMA_ERROR_LENGTH: u8 = 1 << 2;
/// The descriptors that one transfer may walk: a loop of links ends in an
/// ADMA error.
const ADMA_MAX_DESCRIPTORS: usize = 1 << 16;

/// The largest block of the capabilities (1024 bytes): a larger block size
/// moves 1024 bytes.
const MAX_BLOCK: usize = 1024;

/// The bus addresses at `bus` and up, `size` bytes, are RAM from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaWindow {
    pub bus: u64,
    pub size: u64,
}

/// A data transfer that has begun and not ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Transfer {
    read: bool,
    block_size: u16,
    /// The blocks still to move; `None` for an open-ended transfer.
    blocks: Option<u32>,
    count_register: bool,
    dma: bool,
    auto_cmd12: bool,
    /// An SDMA transfer stopped at its boundary, waiting for a new address.
    paused: bool,
}

/// Every register and the transfer: what a snapshot keeps of the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    sdma_address: u32,
    block_size: u16,
    block_count: u16,
    argument: u32,
    transfer_mode: u16,
    command: u16,
    response: [u32; 4],
    host_control1: u8,
    power: u8,
    block_gap: u8,
    wakeup: u8,
    clock: u16,
    timeout: u8,
    normal_status: u16,
    error_status: u16,
    normal_enable: u16,
    error_enable: u16,
    normal_signal: u16,
    error_signal: u16,
    auto_cmd_error: u16,
    host_control2: u16,
    adma_error: u8,
    adma_address: u64,
    /// The insertion of the card at power-on, raised when the guest first
    /// enables its status.
    insertion_pending: bool,
    transfer: Option<Transfer>,
    buffer: Vec<u8>,
    position: usize,
}

impl State {
    fn power_on(card: bool) -> Self {
        Self {
            sdma_address: 0,
            block_size: 0,
            block_count: 0,
            argument: 0,
            transfer_mode: 0,
            command: 0,
            response: [0; 4],
            host_control1: 0,
            power: 0,
            block_gap: 0,
            wakeup: 0,
            clock: 0,
            timeout: 0,
            normal_status: 0,
            error_status: 0,
            normal_enable: 0,
            error_enable: 0,
            normal_signal: 0,
            error_signal: 0,
            auto_cmd_error: 0,
            host_control2: 0,
            adma_error: 0,
            adma_address: 0,
            insertion_pending: card,
            transfer: None,
            buffer: Vec::new(),
            position: 0,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    host: State,
    card: Option<CardState>,
}

const SNAPSHOT_MAGIC: &[u8] = b"vmlab-sdhci-v1\0";

pub struct Sdhci {
    id: String,
    memory: GuestMemory,
    irq: Arc<dyn IrqLine>,
    window: Option<DmaWindow>,
    card: Option<SdCard>,
    s: State,
    level: Option<bool>,
}

/// Merge the bytes of `mask` (one bit per byte) of `value` into `old`.
fn merge(old: u32, value: u32, mask: u8) -> u32 {
    let mut bytes = old.to_le_bytes();
    for (index, byte) in value.to_le_bytes().iter().enumerate() {
        if mask & 1 << index != 0 {
            bytes[index] = *byte;
        }
    }
    u32::from_le_bytes(bytes)
}

impl Sdhci {
    pub fn new(
        id: impl Into<String>,
        memory: GuestMemory,
        irq: Arc<dyn IrqLine>,
        window: Option<DmaWindow>,
        card: Option<SdCard>,
    ) -> Self {
        let present = card.is_some();
        Self {
            id: id.into(),
            memory,
            irq,
            window,
            card,
            s: State::power_on(present),
            level: None,
        }
    }

    pub fn card(&self) -> Option<&SdCard> {
        self.card.as_ref()
    }

    /// The interrupt line: a status that its signal enable lets through.
    fn pending(&self) -> bool {
        self.s.normal_status & self.s.normal_signal & !normal::ERROR != 0
            || self.s.error_status & self.s.error_signal != 0
    }

    fn update(&mut self) {
        let level = self.pending();
        if self.level != Some(level) {
            self.level = Some(level);
            self.irq.set_level(level);
        }
    }

    fn raise(&mut self, bits: u16) {
        self.s.normal_status |= bits & self.s.normal_enable;
    }

    fn raise_error(&mut self, bits: u16) {
        self.s.error_status |= bits & self.s.error_enable;
    }

    fn normal_status(&self) -> u16 {
        let summary = if self.s.error_status != 0 {
            normal::ERROR
        } else {
            0
        };
        self.s.normal_status | summary
    }

    fn present_state(&self) -> u32 {
        let mut value = 0xf << 20 | 1 << 24 | 1 << 17;
        if let Some(card) = &self.card {
            value |= 1 << 16 | 1 << 18;
            if !card.read_only() {
                value |= 1 << 19;
            }
        } else {
            value |= 1 << 19;
        }
        if let Some(transfer) = &self.s.transfer {
            // DAT inhibit while the transfer lasts. The DAT line is active
            // for a write, and for a read until its last block, as on
            // QEMU's controller.
            value |= 1 << 1;
            if !transfer.read || transfer.blocks != Some(1) {
                value |= 1 << 2;
            }
            if transfer.read {
                value |= 1 << 9;
                if !transfer.dma && self.s.position < self.s.buffer.len() {
                    value |= 1 << 11;
                }
            } else {
                value |= 1 << 8;
                if !transfer.dma {
                    value |= 1 << 10;
                }
            }
        }
        value
    }

    fn read32(&self, offset: u64) -> u32 {
        let s = &self.s;
        match offset {
            0x00 => s.sdma_address,
            0x04 => u32::from(s.block_size) | u32::from(s.block_count) << 16,
            0x08 => s.argument,
            0x0c => u32::from(s.transfer_mode) | u32::from(s.command) << 16,
            0x10 | 0x14 | 0x18 | 0x1c => s.response[(offset as usize - 0x10) / 4],
            0x24 => self.present_state(),
            0x28 => {
                u32::from(s.host_control1)
                    | u32::from(s.power) << 8
                    | u32::from(s.block_gap) << 16
                    | u32::from(s.wakeup) << 24
            }
            0x2c => {
                // The internal clock is stable as soon as it runs.
                let clock = (s.clock & !2) | (s.clock & 1) << 1;
                u32::from(clock) | u32::from(s.timeout) << 16
            }
            0x30 => u32::from(self.normal_status()) | u32::from(s.error_status) << 16,
            0x34 => u32::from(s.normal_enable) | u32::from(s.error_enable) << 16,
            0x38 => u32::from(s.normal_signal) | u32::from(s.error_signal) << 16,
            0x3c => u32::from(s.auto_cmd_error) | u32::from(s.host_control2) << 16,
            0x40 => CAPABILITIES as u32,
            0x44 => (CAPABILITIES >> 32) as u32,
            0x54 => u32::from(s.adma_error),
            0x58 => s.adma_address as u32,
            0x5c => (s.adma_address >> 32) as u32,
            0xfc => u32::from(VERSION) << 16,
            _ => 0,
        }
    }

    fn write32(&mut self, offset: u64, value: u32, mask: u8) {
        let low = |old: u16| merge(u32::from(old), value, mask & 3) as u16;
        let high = |old: u16| (merge(u32::from(old) << 16, value, mask & 0xc) >> 16) as u16;
        let byte = |old: u8, index: u32| (merge(u32::from(old) << (8 * index), value, mask & (1 << index)) >> (8 * index)) as u8;
        match offset {
            0x00 => {
                self.s.sdma_address = merge(self.s.sdma_address, value, mask);
                if mask & 8 != 0 && self.s.transfer.as_ref().is_some_and(|t| t.paused) {
                    if let Some(transfer) = &mut self.s.transfer {
                        transfer.paused = false;
                    }
                    self.sdma();
                }
            }
            0x04 => {
                self.s.block_size = low(self.s.block_size);
                self.s.block_count = high(self.s.block_count);
            }
            0x08 => self.s.argument = merge(self.s.argument, value, mask),
            0x0c => {
                self.s.transfer_mode = low(self.s.transfer_mode);
                self.s.command = high(self.s.command);
                if mask & 8 != 0 {
                    self.issue();
                }
            }
            0x28 => {
                self.s.host_control1 = byte(self.s.host_control1, 0);
                let power = byte(self.s.power, 1);
                if self.s.power & 1 != 0 && power & 1 == 0 {
                    // The card loses its supply.
                    if let Some(card) = &mut self.card {
                        card.power_cycle();
                    }
                    self.end_transfer();
                }
                self.s.power = power;
                self.s.block_gap = byte(self.s.block_gap, 2);
                self.s.wakeup = byte(self.s.wakeup, 3);
            }
            0x2c => {
                self.s.clock = low(self.s.clock);
                self.s.timeout = byte(self.s.timeout, 2);
                if mask & 8 != 0 {
                    self.reset((value >> 24) as u8);
                }
            }
            0x30 => {
                let clear = |old: u16, bits: u16| old & !bits;
                let normal = low(0) & !normal::ERROR;
                let error = high(0);
                self.s.normal_status = clear(self.s.normal_status, normal);
                self.s.error_status = clear(self.s.error_status, error);
            }
            0x34 => {
                // Bit 15 is kept as written, as QEMU keeps it; the summary
                // of the errors is not gated by it.
                self.s.normal_enable = low(self.s.normal_enable);
                self.s.error_enable = high(self.s.error_enable);
                self.s.normal_status &= self.s.normal_enable;
                self.s.error_status &= self.s.error_enable;
                if self.s.insertion_pending && self.s.normal_enable & normal::CARD_INSERTION != 0 {
                    self.s.insertion_pending = false;
                    self.raise(normal::CARD_INSERTION);
                }
            }
            0x38 => {
                self.s.normal_signal = low(self.s.normal_signal);
                self.s.error_signal = high(self.s.error_signal);
            }
            0x3c => self.s.host_control2 = high(self.s.host_control2),
            0x50 => {
                // Force event: set the auto CMD and error statuses written.
                self.s.auto_cmd_error |= low(0);
                let forced = high(0);
                self.raise_error(forced);
            }
            0x54 => self.s.adma_error = byte(self.s.adma_error, 0) & 7,
            0x58 => {
                let old = self.s.adma_address as u32;
                self.s.adma_address =
                    (self.s.adma_address & !0xffff_ffff) | u64::from(merge(old, value, mask));
            }
            0x5c => {
                let old = (self.s.adma_address >> 32) as u32;
                self.s.adma_address = (self.s.adma_address & 0xffff_ffff)
                    | u64::from(merge(old, value, mask)) << 32;
            }
            _ => {}
        }
    }

    fn end_transfer(&mut self) {
        self.s.transfer = None;
        self.s.buffer.clear();
        self.s.position = 0;
    }

    fn reset(&mut self, bits: u8) {
        if bits & RESET_ALL != 0 {
            let insertion = self.card.is_some();
            self.s = State::power_on(insertion);
            return;
        }
        if bits & RESET_CMD != 0 {
            self.s.normal_status &= !normal::COMMAND_COMPLETE;
        }
        if bits & RESET_DATA != 0 {
            self.end_transfer();
            self.s.normal_status &= !(normal::TRANSFER_COMPLETE
                | normal::BLOCK_GAP
                | normal::DMA
                | normal::BUFFER_WRITE_READY
                | normal::BUFFER_READ_READY);
        }
    }

    /// The command register was written: send the command to the card.
    fn issue(&mut self) {
        let command = self.s.command;
        let index = (command >> 8 & 0x3f) as u8;
        let response_type = command & CMD_RESPONSE;
        let data = command & CMD_DATA != 0;
        let abort = command & CMD_ABORT == CMD_ABORT;
        // A command that needs the data lines (data, or a busy response)
        // is not sent while a transfer holds them, unless it aborts it.
        if self.s.transfer.is_some()
            && !abort
            && (data || response_type == CMD_RESPONSE_BUSY)
        {
            log::debug!("{}: CMD{index} dropped while the data lines are busy", self.id);
            return;
        }
        if abort {
            self.end_transfer();
        }
        // The card hears the command whatever the power register says, as
        // on QEMU's controller.
        let argument = self.s.argument;
        let response = self
            .card
            .as_mut()
            .map_or(Response::None, |card| card.command(index, argument));
        self.raise(normal::COMMAND_COMPLETE);
        match response {
            Response::None => {
                if response_type != 0 {
                    self.raise_error(error::COMMAND_TIMEOUT);
                    return;
                }
            }
            Response::R2(bytes) => {
                // The response registers hold bits 127 to 8 of R2: no CRC.
                let mut value = [0u8; 16];
                for (index, slot) in value.iter_mut().take(15).enumerate() {
                    *slot = bytes[14 - index];
                }
                for (index, word) in self.s.response.iter_mut().enumerate() {
                    *word = u32::from_le_bytes(value[4 * index..4 * index + 4].try_into().unwrap());
                }
            }
            Response::R1(value)
            | Response::R1b(value)
            | Response::R3(value)
            | Response::R6(value)
            | Response::R7(value) => self.s.response = [value, 0, 0, 0],
        }
        if response_type == CMD_RESPONSE_BUSY && !data {
            self.raise(normal::TRANSFER_COMPLETE);
        }
        if data {
            self.begin_data();
        }
    }

    /// The data phase of the command just issued.
    fn begin_data(&mut self) {
        let mode = self.s.transfer_mode;
        let read = mode & TM_READ != 0;
        let ready = self.card.as_ref().is_some_and(|card| {
            if read {
                card.sending()
            } else {
                card.receiving()
            }
        });
        let block_size = self.s.block_size & 0xfff;
        if !ready || block_size == 0 {
            self.raise_error(error::DATA_TIMEOUT);
            return;
        }
        let multi = mode & TM_MULTI != 0;
        let count_register = multi && mode & TM_BLOCK_COUNT != 0;
        let blocks = if !multi {
            Some(1)
        } else if count_register {
            Some(u32::from(self.s.block_count))
        } else {
            None
        };
        if blocks == Some(0) {
            self.raise(normal::TRANSFER_COMPLETE);
            return;
        }
        let dma = mode & TM_DMA != 0;
        self.s.transfer = Some(Transfer {
            read,
            block_size,
            blocks,
            count_register,
            dma,
            auto_cmd12: multi && mode & (3 << 2) == TM_AUTO_CMD12,
            paused: false,
        });
        self.s.buffer.clear();
        self.s.position = 0;
        if dma {
            match self.s.host_control1 & HC1_DMA_MASK {
                0 => self.sdma(),
                HC1_ADMA2_32 => self.adma2(),
                _ => {
                    // ADMA1 and 64-bit ADMA2 are not in the capabilities.
                    self.s.adma_error = ADMA_ERROR_FDS;
                    self.raise_error(error::ADMA);
                    self.end_transfer();
                }
            }
        } else if read {
            self.fill();
        } else {
            self.raise(normal::BUFFER_WRITE_READY);
        }
    }

    fn block_bytes(&self) -> usize {
        self.s
            .transfer
            .as_ref()
            .map_or(0, |t| usize::from(t.block_size).min(MAX_BLOCK))
    }

    /// One block of a PIO read into the buffer.
    fn fill(&mut self) {
        let size = self.block_bytes();
        let mut block = vec![0u8; size];
        let got = self.card.as_mut().map_or(0, |card| card.read_data(&mut block));
        if got < size {
            self.raise_error(error::DATA_TIMEOUT);
            self.end_transfer();
            return;
        }
        self.s.buffer = block;
        self.s.position = 0;
        self.raise(normal::BUFFER_READ_READY);
    }

    /// A block moved: count it. `true` when the transfer has more blocks.
    fn block_done(&mut self) -> bool {
        let Some(transfer) = &mut self.s.transfer else {
            return false;
        };
        if transfer.count_register {
            self.s.block_count = self.s.block_count.wrapping_sub(1);
        }
        match &mut transfer.blocks {
            Some(blocks) => {
                *blocks -= 1;
                *blocks > 0
            }
            None => true,
        }
    }

    /// The last block moved: auto CMD12, then transfer complete.
    fn finish(&mut self) {
        let auto = self.s.transfer.as_ref().is_some_and(|t| t.auto_cmd12);
        self.end_transfer();
        if auto {
            match self.card.as_mut().map(|card| card.command(12, 0)) {
                Some(Response::R1b(value)) | Some(Response::R1(value)) => {
                    self.s.response[3] = value;
                }
                _ => {
                    self.s.auto_cmd_error |= 1 << 1;
                    self.raise_error(error::AUTO_CMD);
                }
            }
        }
        self.raise(normal::TRANSFER_COMPLETE);
    }

    fn data_port_read(&mut self, data: &mut [u8]) {
        let reading = self
            .s
            .transfer
            .as_ref()
            .is_some_and(|t| t.read && !t.dma);
        if !reading || self.s.position >= self.s.buffer.len() {
            data.fill(0);
            return;
        }
        for byte in data.iter_mut() {
            *byte = self.s.buffer.get(self.s.position).copied().unwrap_or(0);
            self.s.position = (self.s.position + 1).min(self.s.buffer.len());
        }
        if self.s.position == self.s.buffer.len() {
            if self.block_done() {
                self.fill();
            } else {
                self.finish();
            }
        }
    }

    fn data_port_write(&mut self, data: &[u8]) {
        let writing = self
            .s
            .transfer
            .as_ref()
            .is_some_and(|t| !t.read && !t.dma);
        if !writing {
            return;
        }
        let size = self.block_bytes();
        let room = size - self.s.buffer.len();
        self.s
            .buffer
            .extend_from_slice(&data[..data.len().min(room)]);
        if self.s.buffer.len() < size {
            return;
        }
        let block = std::mem::take(&mut self.s.buffer);
        let taken = self.card.as_mut().map_or(0, |card| card.write_data(&block));
        if taken < block.len() {
            self.raise_error(error::DATA_TIMEOUT);
            self.end_transfer();
            return;
        }
        if self.block_done() {
            self.raise(normal::BUFFER_WRITE_READY);
        } else {
            self.finish();
        }
    }

    /// RAM behind a bus address.
    fn physical(&self, bus: u64) -> u64 {
        match self.window {
            Some(window) if (window.bus..window.bus + window.size).contains(&bus) => {
                bus - window.bus
            }
            _ => bus,
        }
    }

    /// Move `len` bytes between the card and RAM at the bus address `at`.
    /// `false` when RAM is not there or the card stops.
    fn move_bytes(&mut self, read: bool, at: u64, len: usize) -> bool {
        let address = GuestAddress(self.physical(at));
        let mut bytes = vec![0u8; len];
        let Some(card) = self.card.as_mut() else {
            return false;
        };
        if read {
            if card.read_data(&mut bytes) < len {
                return false;
            }
            self.memory.write_slice(&bytes, address).is_ok()
        } else {
            if self.memory.read_slice(&mut bytes, address).is_err() {
                return false;
            }
            card.write_data(&bytes) == len
        }
    }

    /// Run an SDMA transfer from the SDMA address, until its end or the
    /// boundary of its buffer.
    fn sdma(&mut self) {
        let Some(transfer) = self.s.transfer.clone() else {
            return;
        };
        let size = self.block_bytes();
        let boundary = 4096u64 << ((self.s.block_size >> 12) & 7);
        let mut at = u64::from(self.s.sdma_address);
        loop {
            if !self.move_bytes(transfer.read, at, size) {
                self.raise_error(error::DATA_TIMEOUT);
                self.end_transfer();
                return;
            }
            at += size as u64;
            if !self.block_done() {
                self.s.sdma_address = at as u32;
                self.finish();
                return;
            }
            if at.is_multiple_of(boundary) {
                self.s.sdma_address = at as u32;
                if let Some(transfer) = &mut self.s.transfer {
                    transfer.paused = true;
                }
                self.raise(normal::DMA);
                return;
            }
        }
    }

    fn adma_failed(&mut self, state: u8) {
        self.s.adma_error = state;
        self.raise_error(error::ADMA);
        self.end_transfer();
    }

    /// Run an ADMA2 transfer through its descriptor table.
    fn adma2(&mut self) {
        let Some(transfer) = self.s.transfer.clone() else {
            return;
        };
        let size = self.block_bytes();
        let mut left = transfer.blocks.map(|blocks| blocks as usize * size);
        // The part of a block that a descriptor ended within.
        let mut partial = 0usize;
        let mut descriptor = self.s.adma_address;
        for _ in 0..ADMA_MAX_DESCRIPTORS {
            let mut raw = [0u8; 8];
            if self
                .memory
                .read_slice(&mut raw, GuestAddress(self.physical(descriptor)))
                .is_err()
            {
                self.s.adma_address = descriptor;
                return self.adma_failed(ADMA_ERROR_FDS);
            }
            let attributes = u16::from_le_bytes([raw[0], raw[1]]);
            let length = match u16::from_le_bytes([raw[2], raw[3]]) {
                0 => 65536,
                length => usize::from(length),
            };
            let address = u64::from(u32::from_le_bytes(raw[4..8].try_into().unwrap()));
            if attributes & ADMA_VALID == 0 {
                self.s.adma_address = descriptor;
                return self.adma_failed(ADMA_ERROR_FDS);
            }
            let mut next = descriptor + 8;
            match attributes & ADMA_ACT_MASK {
                ADMA_ACT_TRAN => {
                    let count = left.map_or(length, |left| left.min(length));
                    if count > 0 && !self.move_bytes(transfer.read, address, count) {
                        self.s.adma_address = descriptor;
                        return self.adma_failed(ADMA_ERROR_TFR);
                    }
                    if let Some(left) = &mut left {
                        *left -= count;
                    }
                    partial += count;
                    while partial >= size {
                        partial -= size;
                        if !self.block_done() {
                            break;
                        }
                    }
                }
                ADMA_ACT_LINK => next = address,
                _ => {}
            }
            if attributes & ADMA_INT != 0 {
                self.raise(normal::DMA);
            }
            self.s.adma_address = next;
            let done = left == Some(0);
            if done {
                self.finish();
                return;
            }
            if attributes & ADMA_END != 0 {
                if left.is_none() {
                    self.finish();
                    return;
                }
                // The table ended before the data did.
                return self.adma_failed(ADMA_ERROR_TFR | ADMA_ERROR_LENGTH);
            }
            descriptor = next;
        }
        self.adma_failed(ADMA_ERROR_FDS);
    }
}

impl BusDevice for Sdhci {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        if (0x20..0x24).contains(&offset) {
            self.data_port_read(data);
            self.update();
            return;
        }
        for (index, byte) in data.iter_mut().enumerate() {
            let at = offset + index as u64;
            *byte = self.read32(at & !3).to_le_bytes()[(at & 3) as usize];
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if (0x20..0x24).contains(&offset) {
            self.data_port_write(data);
            self.update();
            return;
        }
        // Each 32-bit word that the access covers, with its bytes.
        let mut index = 0;
        while index < data.len() {
            let at = offset + index as u64;
            let word = at & !3;
            let mut value = 0u32;
            let mut mask = 0u8;
            while index < data.len() && (offset + index as u64) & !3 == word {
                let lane = ((offset + index as u64) & 3) as u32;
                value |= u32::from(data[index]) << (8 * lane);
                mask |= 1 << lane;
                index += 1;
            }
            self.write32(word, value, mask);
        }
        self.update();
    }
}

impl Resettable for Sdhci {
    fn reset(&mut self) -> Result<(), DeviceError> {
        if let Some(card) = &mut self.card {
            card.power_cycle();
        }
        self.s = State::power_on(self.card.is_some());
        self.update();
        Ok(())
    }
}

impl Snapshot for Sdhci {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let saved = Saved {
            host: self.s.clone(),
            card: self.card.as_ref().map(SdCard::save),
        };
        let mut bytes = SNAPSHOT_MAGIC.to_vec();
        bytes.extend(
            serde_json::to_vec(&saved).map_err(|error| DeviceError::State(error.to_string()))?,
        );
        Ok(bytes)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |what: &str| DeviceError::State(format!("{}: {what}", self.id));
        if bytes.len() > 64 << 10 || !bytes.starts_with(SNAPSHOT_MAGIC) {
            return Err(invalid("invalid SDHCI state or version"));
        }
        let saved: Saved = serde_json::from_slice(&bytes[SNAPSHOT_MAGIC.len()..])
            .map_err(|error| invalid(&error.to_string()))?;
        if saved.host.buffer.len() > MAX_BLOCK || saved.host.position > saved.host.buffer.len() {
            return Err(invalid("the buffer position is outside the buffer"));
        }
        match (&mut self.card, saved.card) {
            (Some(card), Some(state)) => card.restore(state).map_err(|e| invalid(&e))?,
            (None, None) => {}
            _ => return Err(invalid("the state and the machine differ in their card")),
        }
        self.s = saved.host;
        self.level = None;
        self.update();
        Ok(())
    }
}
