//! SDHOST, the SD host controller of the BCM2835 family that holds the SD
//! card on group B1 (DESIGN.md RD3, card RC11). It drives the same card
//! model as the SDHCI of the BCM2711 ([`super::card`]).
//!
//! The controller has one command register with the response flags, four
//! response words, a status register whose interrupt bits clear when 1 is
//! written, a host configuration with the interrupt enables, a debug
//! register (`SDEDM`) that shows the state machine of the data lines and
//! the fill of the FIFO, the byte and block counts of a transfer, and a
//! FIFO of 16 words behind the data port at 0x40. A command runs the moment
//! its `NEW_FLAG` is written, as the card is never busy: the flag reads
//! clear at once, with `FAIL_FLAG` and a command time-out where the card
//! does not answer. A read fills the FIFO from the card as the host empties
//! it, and a write passes each word to the card as it comes, so the FIFO of
//! a write never holds a word.
//!
//! Data moves by PIO through the data port, or through a DMA channel paced
//! by DREQ 13 ([`crate::bcm2835::dma::DreqPort`]): the DMA engine reads or
//! writes the same port in bulk.
//!
//! The interrupt line is high while the busy, block or SDIO status bit is
//! set, or while the data flag is and its enable is. The data flag has no
//! status bit of its own that latches (Linux's `sdhost-bcm2835` says so):
//! it is high while a read has words in the FIFO and while a write has
//! bytes still to send.
//!
//! Sources: RS1, the SDHOST registers as Linux's driver names them
//! (`drivers/mmc/host/bcm2835.c` of the Raspberry Pi kernel, GPL, read and
//! not copied: the order in which it issues a command, starts the DMA,
//! drains the last words of a read and polls `SDEDM`); RS6, QEMU 11.1.3's
//! `bcm2835-sdhost` on `raspi3b` through qtest
//! (`docs/hwref/raspi3b-sdhost-oracle.json`), for the reset value of
//! `SDEDM` and the response words; QEMU's `hw/sd/bcm2835_sdhost.c` was read
//! to settle the FIFO and the interrupt and not copied.

use std::collections::VecDeque;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::card::{CardState, Response, SdCard};
use crate::bcm2835::dma::DreqPort;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block (the `reg` of `mmc@7e202000`).
pub const SIZE: u64 = 0x100;
/// The data port, which the DMA engine addresses.
pub const DATA: u64 = 0x40;
/// The DREQ of SDHOST (`dmas = <&dma 13>` in the tree).
pub const DREQ: u32 = 13;

const SDCMD: u64 = 0x00;
const SDARG: u64 = 0x04;
const SDTOUT: u64 = 0x08;
const SDCDIV: u64 = 0x0c;
const SDRSP0: u64 = 0x10;
const SDHSTS: u64 = 0x20;
const SDVDD: u64 = 0x30;
const SDEDM: u64 = 0x34;
const SDHCFG: u64 = 0x38;
const SDHBCT: u64 = 0x3c;
const SDHBLC: u64 = 0x50;

pub mod cmd {
    pub const NEW: u32 = 0x8000;
    pub const FAIL: u32 = 0x4000;
    pub const BUSYWAIT: u32 = 0x800;
    pub const NO_RESPONSE: u32 = 0x400;
    pub const LONG_RESPONSE: u32 = 0x200;
    pub const WRITE: u32 = 0x80;
    pub const READ: u32 = 0x40;
    pub const INDEX: u32 = 0x3f;
}

pub mod hsts {
    pub const BUSY: u32 = 0x400;
    pub const BLOCK: u32 = 0x200;
    pub const SDIO: u32 = 0x100;
    pub const REW_TIME_OUT: u32 = 0x80;
    pub const CMD_TIME_OUT: u32 = 0x40;
    pub const CRC16: u32 = 0x20;
    pub const CRC7: u32 = 0x10;
    pub const FIFO: u32 = 0x08;
    pub const DATA: u32 = 0x01;
    /// The bits that latch and clear when 1 is written.
    pub const LATCHED: u32 = 0x7f8;
}

pub mod hcfg {
    pub const BUSY_EN: u32 = 1 << 10;
    pub const BLOCK_EN: u32 = 1 << 8;
    pub const SDIO_EN: u32 = 1 << 5;
    pub const DATA_EN: u32 = 1 << 4;
    /// The bits of the register.
    pub const MASK: u32 = 0x53f;
}

pub mod edm {
    pub const FSM: u32 = 0xf;
    pub const IDENTMODE: u32 = 0x0;
    pub const DATAMODE: u32 = 0x1;
    pub const READDATA: u32 = 0x2;
    pub const WRITEDATA: u32 = 0x3;
    /// The state at reset, and the one that a write of 0xf powers down.
    pub const STARTPOWDOWN: u32 = 0xf;
    pub const FORCE_DATA_MODE: u32 = 1 << 19;
    /// The fill of the FIFO, in words.
    pub const COUNT_SHIFT: u32 = 4;
    /// The write and read thresholds of the FIFO, which are kept.
    pub const KEPT: u32 = 0x3ff << 9;
}

/// `SDEDM` at reset: thresholds of 3 words and the state machine at 0xf,
/// as QEMU's `raspi3b` reads it.
const EDM_RESET: u32 = 0xc60f;
const FIFO_WORDS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Direction {
    Read,
    Write,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    cmd: u32,
    arg: u32,
    timeout: u32,
    cdiv: u32,
    rsp: [u32; 4],
    /// The latched bits of `SDHSTS`.
    status: u32,
    vdd: u32,
    /// The thresholds of `SDEDM`.
    edm: u32,
    fsm: u32,
    config: u32,
    hbct: u32,
    hblc: u32,
    fifo: VecDeque<u32>,
    /// The transfer of the last data command: its direction, the bytes
    /// still to move between the card and the FIFO, and the bytes of the
    /// current block that a write has sent.
    direction: Option<Direction>,
    remaining: u64,
    in_block: u64,
}

impl State {
    fn power_on() -> Self {
        Self {
            cmd: 0,
            arg: 0,
            timeout: 0,
            cdiv: 0,
            rsp: [0; 4],
            status: 0,
            vdd: 0,
            edm: EDM_RESET & edm::KEPT,
            fsm: EDM_RESET & edm::FSM,
            config: 0,
            hbct: 0,
            hblc: 0,
            fifo: VecDeque::new(),
            direction: None,
            remaining: 0,
            in_block: 0,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    host: State,
    card: Option<CardState>,
}

const SNAPSHOT_MAGIC: &[u8] = b"vmlab-sdhost-v1\0";

pub struct Sdhost {
    id: String,
    irq: Arc<dyn IrqLine>,
    card: Option<SdCard>,
    s: State,
    level: Option<bool>,
}

impl Sdhost {
    pub fn new(id: impl Into<String>, irq: Arc<dyn IrqLine>, card: Option<SdCard>) -> Self {
        Self {
            id: id.into(),
            irq,
            card,
            s: State::power_on(),
            level: None,
        }
    }

    pub fn card(&self) -> Option<&SdCard> {
        self.card.as_ref()
    }

    fn data_flag(&self) -> bool {
        match self.s.direction {
            Some(Direction::Read) => !self.s.fifo.is_empty(),
            Some(Direction::Write) => self.s.remaining > 0,
            None => false,
        }
    }

    fn update(&mut self) {
        let high = self.s.status & (hsts::BUSY | hsts::BLOCK | hsts::SDIO) != 0
            || (self.data_flag() && self.s.config & hcfg::DATA_EN != 0);
        if self.level != Some(high) {
            self.level = Some(high);
            self.irq.set_level(high);
        }
    }

    /// The end of the data phase: the state machine waits in data mode.
    fn end_transfer(&mut self) {
        self.s.remaining = 0;
        self.s.in_block = 0;
        if self.s.direction == Some(Direction::Write) {
            self.s.direction = None;
        }
        self.s.fsm = edm::DATAMODE;
    }

    /// Bytes from the card, at most `out.len()` and what the transfer has
    /// left. A short count: the card gave no more.
    fn from_card(&mut self, out: &mut [u8]) -> usize {
        let want = out.len().min(self.s.remaining as usize);
        let given = match &mut self.card {
            Some(card) => card.read_data(&mut out[..want]),
            None => 0,
        };
        self.s.remaining -= given as u64;
        if self.s.remaining == 0 {
            self.end_transfer();
        }
        given
    }

    /// Fill the FIFO of a read from the card.
    fn fill(&mut self) {
        while self.s.direction == Some(Direction::Read)
            && self.s.remaining > 0
            && self.s.fifo.len() < FIFO_WORDS
        {
            let mut word = [0u8; 4];
            let given = self.from_card(&mut word);
            if given == 0 {
                break;
            }
            self.s.fifo.push_back(u32::from_le_bytes(word));
        }
    }

    /// Bytes to the card, at most what the transfer has left; the block
    /// interrupt at the end of each block when it is enabled.
    fn to_card(&mut self, data: &[u8]) -> usize {
        let want = data.len().min(self.s.remaining as usize);
        let taken = match &mut self.card {
            Some(card) => card.write_data(&data[..want]),
            None => 0,
        };
        let block = u64::from(self.s.hbct.max(1));
        self.s.remaining -= taken as u64;
        self.s.in_block += taken as u64;
        if self.s.in_block >= block {
            self.s.in_block %= block;
            if self.s.config & hcfg::BLOCK_EN != 0 {
                self.s.status |= hsts::BLOCK;
            }
        }
        if self.s.remaining == 0 {
            self.end_transfer();
        }
        taken
    }

    fn command(&mut self) {
        let index = (self.s.cmd & cmd::INDEX) as u8;
        // A command ends what the last one left on the data lines.
        if self.s.direction.is_some() {
            self.s.direction = None;
            self.s.fifo.clear();
            self.s.remaining = 0;
            self.s.in_block = 0;
        }
        let response = match &mut self.card {
            Some(card) => card.command(index, self.s.arg),
            None => Response::None,
        };
        let failed = if self.s.cmd & cmd::NO_RESPONSE != 0 {
            false
        } else {
            let long = self.s.cmd & cmd::LONG_RESPONSE != 0;
            match response {
                Response::None => true,
                Response::R2(bytes) => {
                    let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
                    self.s.rsp = [word(12), word(8), word(4), word(0)];
                    false
                }
                _ if long => true,
                Response::R1(value)
                | Response::R1b(value)
                | Response::R3(value)
                | Response::R6(value)
                | Response::R7(value) => {
                    self.s.rsp = [value, 0, 0, 0];
                    false
                }
            }
        };
        if failed {
            self.s.cmd |= cmd::FAIL;
            self.s.status |= hsts::CMD_TIME_OUT;
            return;
        }
        if self.s.cmd & cmd::BUSYWAIT != 0 && self.s.config & hcfg::BUSY_EN != 0 {
            self.s.status |= hsts::BUSY;
        }
        let direction = if self.s.cmd & cmd::READ != 0 {
            Some(Direction::Read)
        } else if self.s.cmd & cmd::WRITE != 0 {
            Some(Direction::Write)
        } else {
            None
        };
        let bytes = u64::from(self.s.hbct) * u64::from(self.s.hblc);
        if let Some(direction) = direction
            && bytes > 0
        {
            self.s.direction = Some(direction);
            self.s.remaining = bytes;
            self.s.in_block = 0;
            self.s.fsm = match direction {
                Direction::Read => edm::READDATA,
                Direction::Write => edm::WRITEDATA,
            };
            match direction {
                Direction::Read => self.fill(),
                Direction::Write => {
                    // Words that were written before the command go first.
                    let queued: Vec<u8> = self
                        .s
                        .fifo
                        .drain(..)
                        .flat_map(u32::to_le_bytes)
                        .collect();
                    self.to_card(&queued);
                }
            }
        }
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        match offset {
            SDCMD => self.s.cmd,
            SDARG => self.s.arg,
            SDTOUT => self.s.timeout,
            SDCDIV => self.s.cdiv,
            0x10..=0x1c => self.s.rsp[((offset - SDRSP0) / 4) as usize],
            SDHSTS => self.s.status | u32::from(self.data_flag()),
            SDVDD => self.s.vdd,
            SDEDM => {
                self.s.edm
                    | self.s.fsm
                    | (self.s.fifo.len() as u32 & 0x1f) << edm::COUNT_SHIFT
            }
            SDHCFG => self.s.config,
            SDHBCT => self.s.hbct,
            DATA => {
                let value = self.s.fifo.pop_front().unwrap_or(0);
                self.fill();
                value
            }
            SDHBLC => self.s.hblc,
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            SDCMD => {
                self.s.cmd = value & 0xffff;
                if value & cmd::NEW != 0 {
                    self.s.cmd &= !cmd::FAIL;
                    self.command();
                    self.s.cmd &= !cmd::NEW;
                }
            }
            SDARG => self.s.arg = value,
            SDTOUT => self.s.timeout = value,
            SDCDIV => self.s.cdiv = value & 0x7ff,
            SDHSTS => self.s.status &= !(value & hsts::LATCHED),
            SDVDD => self.s.vdd = value & 1,
            SDEDM => {
                self.s.edm = value & edm::KEPT;
                if value & edm::FSM == edm::STARTPOWDOWN {
                    self.s.fsm = edm::IDENTMODE;
                }
                if value & edm::FORCE_DATA_MODE != 0 {
                    // Out of a wait: the transfer is over.
                    self.s.direction = None;
                    self.s.fifo.clear();
                    self.end_transfer();
                }
            }
            SDHCFG => self.s.config = value & hcfg::MASK,
            // The counts keep every bit: Linux asks for up to 1,024 blocks
            // of up to 1,024 bytes (its `max_req_size`, `max_blk_size`).
            SDHBCT => self.s.hbct = value,
            DATA => match self.s.direction {
                Some(Direction::Write) => {
                    self.to_card(&value.to_le_bytes());
                }
                _ => {
                    if self.s.fifo.len() < FIFO_WORDS {
                        self.s.fifo.push_back(value);
                    }
                }
            },
            SDHBLC => self.s.hblc = value,
            _ => {}
        }
    }
}

impl DreqPort for Sdhost {
    fn dreq(&mut self) -> bool {
        self.data_flag()
    }

    fn read(&mut self, out: &mut [u8]) -> usize {
        let mut given = 0;
        while given + 4 <= out.len() {
            let Some(word) = self.s.fifo.pop_front() else {
                break;
            };
            out[given..given + 4].copy_from_slice(&word.to_le_bytes());
            given += 4;
        }
        if self.s.direction == Some(Direction::Read) && given < out.len() {
            // The rest straight from the card, in whole words.
            let rest = (out.len() - given) & !3;
            given += self.from_card(&mut out[given..given + rest]);
        }
        self.fill();
        self.update();
        given
    }

    fn write(&mut self, data: &[u8]) -> usize {
        if self.s.direction != Some(Direction::Write) {
            return 0;
        }
        let taken = self.to_card(data);
        self.update();
        taken
    }
}

impl BusDevice for Sdhost {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        crate::bcm2835::put(offset, value, data);
        self.update();
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, crate::bcm2835::take(offset, data));
        self.update();
    }
}

impl Resettable for Sdhost {
    fn reset(&mut self) -> Result<(), DeviceError> {
        if let Some(card) = &mut self.card {
            card.power_cycle();
        }
        self.s = State::power_on();
        self.update();
        Ok(())
    }
}

impl Snapshot for Sdhost {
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
            return Err(invalid("invalid SDHOST state or version"));
        }
        let saved: Saved = serde_json::from_slice(&bytes[SNAPSHOT_MAGIC.len()..])
            .map_err(|error| invalid(&error.to_string()))?;
        let transfer = u64::from(saved.host.hbct) * u64::from(saved.host.hblc);
        if saved.host.fifo.len() > FIFO_WORDS || saved.host.remaining > transfer {
            return Err(invalid("the FIFO or the transfer is larger than the controller's"));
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
