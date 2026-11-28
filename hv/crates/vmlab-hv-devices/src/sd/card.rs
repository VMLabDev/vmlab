//! An SD memory card in SD mode (DESIGN.md RD5), on a [`DiskImage`].
//!
//! The card goes through the states of the identification mode (idle,
//! ready, ident) and of the data transfer mode (stby, tran, data, rcv, prg,
//! dis), and answers the commands of the classes it reports in its CSD:
//! basic (0), block read (2), block write (4), erase (5), application
//! specific (8) and switch (10). It has no write-protect groups, no lock,
//! no security, no 1.8 V signalling (`ACMD41` never sets S18A, `CMD11` is
//! illegal) and no `CMD23`, which its SCR says.
//!
//! A card of at most 2 GiB is a standard-capacity card (SDSC) with a CSD of
//! version 1 and byte addresses. A larger card is a high-capacity card
//! (SDHC, SDXC above 32 GiB) with a CSD of version 2 and block addresses.
//! The size of the image is rounded up to what the CSD can say: a read of
//! the rounding reads zeros, and a write to it is refused as out of range,
//! so the image never grows.
//!
//! A block moves the moment the host asks for it: the card is never busy,
//! so `prg` is left as soon as it is entered and `READY_FOR_DATA` is always
//! set. Data leaves the card through [`SdCard::read_data`] and enters it
//! through [`SdCard::write_data`], in any amount: a host moves a block of
//! its block size at a time, a DMA engine a descriptor at a time.
//!
//! Errors follow the spec's two kinds. A command that is illegal in the
//! state, or unknown, gets no response and sets `ILLEGAL_COMMAND`, which
//! the response to the next command reports and clears. An error of the
//! command's own argument (out of range, a misaligned address, a block
//! length the card cannot take, a write to a read-only card) is in that
//! command's own response, and the card does not leave `tran`.
//!
//! Sources: RS4, the SD Physical Layer Simplified Specification (version
//! 3.01: the states, the commands, the responses, OCR, CID, CSD versions 1
//! and 2, SCR, SD status and the switch function status), from memory; RS6,
//! QEMU 11.1.3's `sd-card` on `raspi4b` through qtest
//! (`docs/hwref/raspi4b-sd-oracle.json`), for the values where the spec
//! leaves a choice: the SCR and the switch function support bits.

use serde::{Deserialize, Serialize};
use vmlab_disk::DiskImage;

/// The block of every transfer of memory.
pub const BLOCK: usize = 512;
/// The largest standard-capacity card.
pub const SDSC_MAX: u64 = 2 << 30;
/// What a high-capacity card's `C_SIZE` counts: 512 KiB.
const SDHC_UNIT: u64 = 512 << 10;
/// The largest card that a CSD of version 2 can say: 22 bits of `C_SIZE`.
pub const CARD_MAX: u64 = (1 << 22) * SDHC_UNIT;

/// The voltage window of the card, 2.7 to 3.6 V (OCR bits 15 to 23).
pub const OCR_WINDOW: u32 = 0x00ff_8000;
const OCR_BUSY: u32 = 1 << 31;
const OCR_CCS: u32 = 1 << 30;
const ACMD41_HCS: u32 = 1 << 30;

/// The card status bits (the R1 response).
pub mod status {
    pub const OUT_OF_RANGE: u32 = 1 << 31;
    pub const ADDRESS_ERROR: u32 = 1 << 30;
    pub const BLOCK_LEN_ERROR: u32 = 1 << 29;
    pub const ERASE_SEQ_ERROR: u32 = 1 << 28;
    pub const WP_VIOLATION: u32 = 1 << 26;
    pub const ILLEGAL_COMMAND: u32 = 1 << 22;
    pub const READY_FOR_DATA: u32 = 1 << 8;
    pub const APP_CMD: u32 = 1 << 5;
    /// The bits that a response reports once and clears.
    pub const CLEAR_ON_READ: u32 = OUT_OF_RANGE
        | ADDRESS_ERROR
        | BLOCK_LEN_ERROR
        | ERASE_SEQ_ERROR
        | WP_VIOLATION
        | ILLEGAL_COMMAND;
}

/// The response of a card to a command, as the bits between the start
/// and the CRC. `R2` is the CID or CSD with its CRC byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    /// No response: the command was illegal, or addressed another card,
    /// or has none (`CMD0`, `CMD4`, `CMD15`).
    None,
    R1(u32),
    /// R1 with busy on DAT0: the card is never busy.
    R1b(u32),
    R2([u8; 16]),
    R3(u32),
    R6(u32),
    R7(u32),
}

/// The state of the card (the spec's `CURRENT_STATE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Idle = 0,
    Ready = 1,
    Ident = 2,
    Stby = 3,
    Tran = 4,
    Data = 5,
    Rcv = 6,
    Prg = 7,
    Dis = 8,
    /// Inactive (`CMD15`): no command is answered until a power cycle.
    Ina = 15,
}

/// What the data lines carry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Lines {
    None,
    /// A memory read from the byte address `at` (of the next block that
    /// the card fetches), one block or until `CMD12`.
    Read {
        at: u64,
        single: bool,
    },
    /// A memory write to the byte address `at` (of the block being
    /// filled), one block or until `CMD12`.
    Write {
        at: u64,
        single: bool,
    },
    /// A register or status block (SCR, SD status, the switch status, the
    /// count of written blocks), read once.
    Register,
}

/// Everything of the card that a snapshot keeps: the disk is not in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardState {
    state: State,
    rca: u16,
    /// The next command is an application command (`CMD55` came before).
    app: bool,
    /// The bits that the next response reports, then clears.
    pending: u32,
    block_len: u32,
    /// `ACMD6`: 0 for one data line, 2 for four.
    bus_width: u8,
    high_speed: bool,
    erase_start: Option<u64>,
    erase_end: Option<u64>,
    /// The blocks that the last write put on the card (`ACMD22`).
    written: u32,
    data: Lines,
    /// The block in flight: a read's block and how much of it went out, a
    /// write's block as far as it came in, a register's bytes.
    buffer: Vec<u8>,
    position: usize,
}

impl CardState {
    fn power_on() -> Self {
        Self {
            state: State::Idle,
            rca: 0,
            app: false,
            pending: 0,
            block_len: BLOCK as u32,
            bus_width: 0,
            high_speed: false,
            erase_start: None,
            erase_end: None,
            written: 0,
            data: Lines::None,
            buffer: Vec::new(),
            position: 0,
        }
    }
}

/// The relative card address that `CMD3` publishes. Any value but 0 does;
/// QEMU picks a random one each time.
pub const RCA: u16 = 0xb368;

pub struct SdCard {
    disk: Box<dyn DiskImage>,
    /// The bytes of the image; the card reports `capacity`, at least this.
    image: u64,
    capacity: u64,
    high_capacity: bool,
    cid: [u8; 16],
    csd: [u8; 16],
    s: CardState,
}

/// Put `value` into the bits `high..=low` of a big-endian 128-bit register.
fn put_bits(register: &mut [u8; 16], high: u32, low: u32, value: u64) {
    for bit in low..=high {
        let byte = 15 - (bit / 8) as usize;
        let mask = 1u8 << (bit % 8);
        if value >> (bit - low) & 1 != 0 {
            register[byte] |= mask;
        } else {
            register[byte] &= !mask;
        }
    }
}

/// The CRC7 of the spec (x^7 + x^3 + 1) over `bytes`.
pub fn crc7(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in bytes {
        for bit in (0..8).rev() {
            let input = (byte >> bit) & 1;
            let top = (crc >> 6) & 1;
            crc = (crc << 1) & 0x7f;
            if input ^ top != 0 {
                crc ^= 0x09;
            }
        }
    }
    crc
}

/// The last byte of a CID or CSD: the CRC7 of the 15 bytes before it and
/// the end bit.
fn seal(register: &mut [u8; 16]) {
    register[15] = crc7(&register[..15]) << 1 | 1;
}

/// The card of this machine: the manufacturer and product of vmlab, made
/// in November 2026.
fn cid(serial: u32) -> [u8; 16] {
    let mut cid = [0u8; 16];
    put_bits(&mut cid, 127, 120, 0x00); // MID
    put_bits(&mut cid, 119, 104, u64::from(u16::from_be_bytes(*b"VL"))); // OID
    let name = u64::from_be_bytes([0, 0, 0, b'V', b'M', b'L', b'A', b'B']);
    put_bits(&mut cid, 103, 64, name); // PNM
    put_bits(&mut cid, 63, 56, 0x10); // PRV 1.0
    put_bits(&mut cid, 55, 24, u64::from(serial)); // PSN
    put_bits(&mut cid, 19, 8, (26 << 4) | 11); // MDT
    seal(&mut cid);
    cid
}

/// The CSD of a card of `capacity` bytes (a multiple of its unit) and
/// whether it is high capacity. Classes 0, 2, 4, 5, 8 and 10.
fn csd(capacity: u64, high_capacity: bool, read_only: bool) -> [u8; 16] {
    let mut csd = [0u8; 16];
    put_bits(&mut csd, 103, 96, 0x32); // TRAN_SPEED: 25 MHz
    put_bits(&mut csd, 95, 84, 0x535); // CCC
    put_bits(&mut csd, 46, 46, 1); // ERASE_BLK_EN: erase by 512 bytes
    put_bits(&mut csd, 12, 12, u64::from(read_only)); // TMP_WRITE_PROTECT
    if high_capacity {
        put_bits(&mut csd, 127, 126, 1); // CSD_STRUCTURE 2.0
        put_bits(&mut csd, 119, 112, 0x0e); // TAAC: 1 ms
        put_bits(&mut csd, 83, 80, 9); // READ_BL_LEN
        put_bits(&mut csd, 69, 48, capacity / SDHC_UNIT - 1); // C_SIZE
        put_bits(&mut csd, 45, 39, 0x7f); // SECTOR_SIZE: 64 KiB
        put_bits(&mut csd, 28, 26, 2); // R2W_FACTOR
        put_bits(&mut csd, 25, 22, 9); // WRITE_BL_LEN
    } else {
        let read_bl_len = sdsc_block_shift(capacity);
        put_bits(&mut csd, 119, 112, 0x26); // TAAC
        put_bits(&mut csd, 83, 80, u64::from(read_bl_len));
        put_bits(&mut csd, 73, 62, capacity / sdsc_unit(capacity) - 1); // C_SIZE
        put_bits(&mut csd, 61, 50, 0xfff); // the VDD currents: the largest
        put_bits(&mut csd, 49, 47, 7); // C_SIZE_MULT: 512
        put_bits(&mut csd, 45, 39, 0x7f); // SECTOR_SIZE: 64 KiB
        put_bits(&mut csd, 28, 26, 2); // R2W_FACTOR
        put_bits(&mut csd, 25, 22, u64::from(read_bl_len)); // WRITE_BL_LEN
    }
    seal(&mut csd);
    csd
}

/// `READ_BL_LEN` of a standard-capacity card: 512 bytes up to 1 GiB, 1024
/// above, so that a 12-bit `C_SIZE` with `C_SIZE_MULT` 7 reaches 2 GiB.
fn sdsc_block_shift(size: u64) -> u32 {
    if size > 1 << 30 { 10 } else { 9 }
}

/// What one count of `C_SIZE` is on a standard-capacity card.
fn sdsc_unit(size: u64) -> u64 {
    512 << sdsc_block_shift(size)
}

/// The size that a card reports for an image of `size` bytes.
pub fn card_capacity(size: u64) -> u64 {
    let unit = if size <= SDSC_MAX {
        sdsc_unit(size)
    } else {
        SDHC_UNIT
    };
    size.div_ceil(unit).max(1) * unit
}

/// The SCR: structure 1.0, physical layer 3.0x, security 1.01, one and
/// four data lines, no `CMD23`. The bytes are QEMU's.
const SCR: [u8; 8] = [0x02, 0x25, 0x80, 0x00, 0, 0, 0, 0];

impl SdCard {
    /// A card on `disk`. Refused when the image is empty or larger than a
    /// CSD can say.
    pub fn new(disk: Box<dyn DiskImage>) -> Result<Self, String> {
        let image = disk.size();
        if image == 0 {
            return Err("an SD card image of 0 bytes".into());
        }
        if image > CARD_MAX {
            return Err(format!(
                "an SD card image of {image} bytes is larger than an SD card can be (2 TiB)"
            ));
        }
        let capacity = card_capacity(image);
        let high_capacity = capacity > SDSC_MAX;
        let read_only = disk.read_only();
        Ok(Self {
            disk,
            image,
            capacity,
            high_capacity,
            cid: cid(0x5a6b_0001),
            csd: csd(capacity, high_capacity, read_only),
            s: CardState::power_on(),
        })
    }

    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    pub fn high_capacity(&self) -> bool {
        self.high_capacity
    }

    pub fn read_only(&self) -> bool {
        self.disk.read_only()
    }

    pub fn state(&self) -> State {
        self.s.state
    }

    pub fn cid(&self) -> [u8; 16] {
        self.cid
    }

    pub fn csd(&self) -> [u8; 16] {
        self.csd
    }

    /// Power off and on: back to idle.
    pub fn power_cycle(&mut self) {
        self.s = CardState::power_on();
    }

    pub fn save(&self) -> CardState {
        self.s.clone()
    }

    /// Take a saved state. Refused when it does not fit this card.
    pub fn restore(&mut self, state: CardState) -> Result<(), String> {
        if state.buffer.len() > BLOCK
            || state.position > state.buffer.len()
            || ![BLOCK as u32, 1024].contains(&state.block_len)
        {
            return Err("the SD card's buffer or block length is out of range".into());
        }
        let beyond = |at: &u64| *at > self.capacity;
        match &state.data {
            Lines::Read { at, .. } | Lines::Write { at, .. } if beyond(at) => {
                return Err("the SD card's transfer is beyond the card".into());
            }
            _ => {}
        }
        self.s = state;
        Ok(())
    }

    /// Whether data waits to be read from the card.
    pub fn sending(&self) -> bool {
        self.s.state == State::Data
    }

    /// Whether the card waits for data.
    pub fn receiving(&self) -> bool {
        self.s.state == State::Rcv
    }

    /// The R1 status of a response: the state at the command, the bits
    /// that wait, `READY_FOR_DATA`, and `APP_CMD` when the card takes the
    /// next command (or took this one) as an application command.
    fn r1(&mut self, at: State, app: bool, errors: u32) -> u32 {
        let value = self.s.pending
            | errors
            | (at as u32) << 9
            | status::READY_FOR_DATA
            | if app { status::APP_CMD } else { 0 };
        self.s.pending &= !status::CLEAR_ON_READ;
        value
    }

    fn illegal(&mut self) -> Response {
        self.s.pending |= status::ILLEGAL_COMMAND;
        Response::None
    }

    fn end_data(&mut self) {
        self.s.data = Lines::None;
        self.s.buffer.clear();
        self.s.position = 0;
    }

    /// Send a register: the card goes to `data` with its bytes.
    fn send_register(&mut self, bytes: Vec<u8>) {
        self.s.buffer = bytes;
        self.s.position = 0;
        self.s.data = Lines::Register;
        self.s.state = State::Data;
    }

    /// The byte address of a block command's argument, or the error of
    /// the response: out of range, or not on a block of a byte-addressed
    /// card.
    fn address(&self, argument: u32) -> Result<u64, u32> {
        let at = if self.high_capacity {
            u64::from(argument) * BLOCK as u64
        } else {
            u64::from(argument)
        };
        if at >= self.capacity {
            Err(status::OUT_OF_RANGE)
        } else if !at.is_multiple_of(BLOCK as u64) {
            Err(status::ADDRESS_ERROR)
        } else {
            Ok(at)
        }
    }

    /// The 512-bit status of `CMD6`: function 1 of group 1 (high speed)
    /// beside the default of each group. A group asked for function 15
    /// keeps its function and says which it is.
    fn switch_status(&mut self, argument: u32) -> Vec<u8> {
        let switch = argument & 1 << 31 != 0;
        let mut status = vec![0u8; 64];
        // Bits 511 to 496: the largest current, 100 mA.
        status[1] = 100;
        // The support bits of groups 6 to 1, function 15 of each included.
        for group in 0..6 {
            let support: u16 = if group == 5 { 0x8003 } else { 0x8001 };
            status[2 + 2 * group..4 + 2 * group].copy_from_slice(&support.to_be_bytes());
        }
        let mut results = [0u8; 6];
        let mut high_speed = self.s.high_speed;
        for (group, result) in results.iter_mut().enumerate() {
            let asked = (argument >> (4 * group)) & 0xf;
            let current = if group == 0 { u8::from(high_speed) } else { 0 };
            *result = match (group, asked) {
                (_, 0xf) => current,
                (_, 0) => 0,
                (0, 1) => 1,
                _ => 0xf,
            };
        }
        // A switch takes effect only when no group asked for a function
        // that the card lacks.
        if switch && !results.contains(&0xf) {
            high_speed = results[0] == 1;
            self.s.high_speed = high_speed;
        }
        // Bits 399 to 376: the results of groups 6 to 1, four bits each.
        status[14] = results[5] << 4 | results[4];
        status[15] = results[3] << 4 | results[2];
        status[16] = results[1] << 4 | results[0];
        status
    }

    /// The 512-bit SD status of `ACMD13`.
    fn sd_status(&self) -> Vec<u8> {
        let mut status = vec![0u8; 64];
        status[0] = self.s.bus_width << 6;
        // SPEED_CLASS 10, AU_SIZE 4 MiB, ERASE_SIZE 1 AU, ERASE_TIMEOUT 1 s.
        status[8] = 4;
        status[10] = 9 << 4;
        status[12] = 1;
        status[13] = 1 << 2;
        status
    }

    /// Erase the blocks from `start` to `end`, both byte addresses of a
    /// block: they read zeros after it, as the SCR says.
    fn erase(&mut self, start: u64, end: u64) -> u32 {
        if start > end || end >= self.capacity {
            return status::OUT_OF_RANGE;
        }
        if self.disk.read_only() {
            return status::WP_VIOLATION;
        }
        let zeros = vec![0u8; 1 << 20];
        let mut at = start;
        let stop = (end + BLOCK as u64).min(self.image);
        while at < stop {
            let count = ((stop - at) as usize).min(zeros.len());
            if let Err(error) = self.disk.write_at(at, &zeros[..count]) {
                log::warn!("sd: erase at {at:#x}: {error}");
                return status::OUT_OF_RANGE;
            }
            at += count as u64;
        }
        0
    }

    /// One command to the card.
    pub fn command(&mut self, index: u8, argument: u32) -> Response {
        if self.s.state == State::Ina {
            return Response::None;
        }
        let response = self.dispatch(index, argument);
        // A valid command clears what waited to be reported, whether or not
        // its response carries the status (R2, R3 and R7 do not).
        if response != Response::None {
            self.s.pending &= !status::CLEAR_ON_READ;
        }
        response
    }

    fn dispatch(&mut self, index: u8, argument: u32) -> Response {
        let app = std::mem::take(&mut self.s.app);
        if app && let Some(response) = self.app_command(index, argument) {
            return response;
        }
        let at = self.s.state;
        let addressed = (argument >> 16) as u16 == self.s.rca;
        use State::*;
        match index {
            0 => {
                self.s = CardState::power_on();
                Response::None
            }
            2 if at == Ready => {
                self.s.state = Ident;
                Response::R2(self.cid)
            }
            3 if matches!(at, Ident | Stby) => {
                self.s.rca = RCA;
                self.s.state = Stby;
                let status = self.r1(at, false, 0);
                let low = (status >> 8 & 0xc000) | (status >> 6 & 0x2000) | (status & 0x1fff);
                Response::R6(u32::from(self.s.rca) << 16 | low)
            }
            6 if at == Tran => {
                let status = self.switch_status(argument);
                let response = self.r1(at, false, 0);
                self.send_register(status);
                Response::R1(response)
            }
            7 => match at {
                Stby if addressed => {
                    self.s.state = Tran;
                    Response::R1b(self.r1(at, false, 0))
                }
                Tran | Data | Prg if addressed => Response::R1b(self.r1(at, false, 0)),
                Tran | Data | Prg => {
                    self.end_data();
                    self.s.state = Stby;
                    Response::None
                }
                Stby | Dis => Response::None,
                _ => self.illegal(),
            },
            8 if at == Idle => {
                // Only the 2.7 to 3.6 V range is supported.
                if (argument >> 8) & 0xf == 1 {
                    Response::R7(argument & 0xfff)
                } else {
                    Response::None
                }
            }
            9 | 10 if at == Stby => {
                if addressed {
                    Response::R2(if index == 9 { self.csd } else { self.cid })
                } else {
                    Response::None
                }
            }
            12 if matches!(at, Data | Rcv) => {
                // A part of a block that came in is dropped.
                self.end_data();
                self.s.state = Tran;
                Response::R1b(self.r1(at, false, 0))
            }
            13 if matches!(at, Stby | Tran | Data | Rcv | Prg | Dis) => {
                if addressed {
                    Response::R1(self.r1(at, false, 0))
                } else {
                    Response::None
                }
            }
            15 if matches!(at, Stby | Tran | Data | Rcv | Prg | Dis) => {
                if addressed {
                    self.s.state = Ina;
                }
                Response::None
            }
            16 if at == Tran => {
                // A high-capacity card reads and writes 512 bytes whatever
                // this says; a standard one takes its block, no part of one.
                let error = if self.high_capacity || argument == BLOCK as u32 {
                    if !self.high_capacity {
                        self.s.block_len = argument;
                    }
                    0
                } else {
                    status::BLOCK_LEN_ERROR
                };
                Response::R1(self.r1(at, false, error))
            }
            17 | 18 if at == Tran => match self.address(argument) {
                Ok(address) => {
                    let response = self.r1(at, false, 0);
                    self.s.buffer.clear();
                    self.s.position = 0;
                    self.s.data = Lines::Read {
                        at: address,
                        single: index == 17,
                    };
                    self.s.state = Data;
                    Response::R1(response)
                }
                Err(error) => Response::R1(self.r1(at, false, error)),
            },
            24 | 25 if at == Tran => {
                let checked = self.address(argument).and_then(|address| {
                    if self.disk.read_only() {
                        Err(status::WP_VIOLATION)
                    } else {
                        Ok(address)
                    }
                });
                match checked {
                    Ok(address) => {
                        let response = self.r1(at, false, 0);
                        self.s.buffer.clear();
                        self.s.position = 0;
                        self.s.written = 0;
                        self.s.data = Lines::Write {
                            at: address,
                            single: index == 24,
                        };
                        self.s.state = Rcv;
                        Response::R1(response)
                    }
                    Err(error) => Response::R1(self.r1(at, false, error)),
                }
            }
            32 | 33 if at == Tran => {
                let address = if self.high_capacity {
                    u64::from(argument) * BLOCK as u64
                } else {
                    u64::from(argument) & !(BLOCK as u64 - 1)
                };
                if index == 32 {
                    self.s.erase_start = Some(address);
                    self.s.erase_end = None;
                    Response::R1(self.r1(at, false, 0))
                } else if self.s.erase_start.is_some() {
                    self.s.erase_end = Some(address);
                    Response::R1(self.r1(at, false, 0))
                } else {
                    Response::R1(self.r1(at, false, status::ERASE_SEQ_ERROR))
                }
            }
            38 if at == Tran => {
                let error = match (self.s.erase_start.take(), self.s.erase_end.take()) {
                    (Some(start), Some(end)) => self.erase(start, end),
                    _ => status::ERASE_SEQ_ERROR,
                };
                Response::R1b(self.r1(at, false, error))
            }
            55 if matches!(at, Idle | Stby | Tran | Data | Rcv | Prg | Dis) => {
                // In idle the card has no address yet and takes any.
                if addressed || at == Idle {
                    self.s.app = true;
                    Response::R1(self.r1(at, true, 0))
                } else {
                    Response::None
                }
            }
            _ => self.illegal(),
        }
    }

    /// An application command, or `None` when the index is no application
    /// command and is taken as a plain one.
    fn app_command(&mut self, index: u8, argument: u32) -> Option<Response> {
        use State::*;
        let at = self.s.state;
        Some(match index {
            6 if at == Tran => {
                let error = match argument & 3 {
                    0 | 2 => {
                        self.s.bus_width = (argument & 3) as u8;
                        0
                    }
                    _ => status::ILLEGAL_COMMAND,
                };
                Response::R1(self.r1(at, true, error))
            }
            13 if at == Tran => {
                let response = self.r1(at, true, 0);
                let status = self.sd_status();
                self.send_register(status);
                Response::R1(response)
            }
            22 if at == Tran => {
                let response = self.r1(at, true, 0);
                self.send_register(self.s.written.to_be_bytes().to_vec());
                Response::R1(response)
            }
            23 | 42 if at == Tran => Response::R1(self.r1(at, true, 0)),
            41 if at == Idle => {
                let window = argument & OCR_WINDOW;
                let ready = window != 0 && (argument & ACMD41_HCS != 0 || !self.high_capacity);
                let mut ocr = OCR_WINDOW;
                if ready {
                    self.s.state = State::Ready;
                    ocr |= OCR_BUSY;
                    if self.high_capacity {
                        ocr |= OCR_CCS;
                    }
                }
                Response::R3(ocr)
            }
            51 if at == Tran => {
                let response = self.r1(at, true, 0);
                self.send_register(SCR.to_vec());
                Response::R1(response)
            }
            6 | 13 | 22 | 23 | 41 | 42 | 51 => self.illegal(),
            _ => return None,
        })
    }

    /// Fill the buffer with the next block of a memory read. `false` when
    /// it is beyond the card or the image cannot be read.
    fn fetch(&mut self, at: u64) -> bool {
        let mut block = vec![0u8; BLOCK];
        if !self.read_blocks(at, &mut block) {
            return false;
        }
        self.s.buffer = block;
        self.s.position = 0;
        true
    }

    /// Whole blocks from the byte address `at`: what lies beyond the image
    /// and inside the card reads zeros.
    fn read_blocks(&mut self, at: u64, out: &mut [u8]) -> bool {
        let end = at + out.len() as u64;
        if end > self.capacity {
            self.s.pending |= status::OUT_OF_RANGE;
            return false;
        }
        let inside = self.image.saturating_sub(at).min(out.len() as u64) as usize;
        if inside > 0
            && let Err(error) = self.disk.read_at(at, &mut out[..inside])
        {
            log::warn!("sd: read at {at:#x}: {error}");
            self.s.pending |= status::ADDRESS_ERROR;
            return false;
        }
        out[inside..].fill(0);
        true
    }

    /// Bytes of the data that the card sends. Returns how many it gave:
    /// fewer than asked when the transfer ends (a single block, a
    /// register) or fails (the end of the card).
    pub fn read_data(&mut self, out: &mut [u8]) -> usize {
        if self.s.state != State::Data {
            return 0;
        }
        let mut given = 0;
        while given < out.len() {
            match self.s.data.clone() {
                Lines::Register => {
                    let rest = &self.s.buffer[self.s.position..];
                    let count = rest.len().min(out.len() - given);
                    out[given..given + count].copy_from_slice(&rest[..count]);
                    self.s.position += count;
                    given += count;
                    if self.s.position == self.s.buffer.len() {
                        self.end_data();
                        self.s.state = State::Tran;
                        break;
                    }
                }
                Lines::Read { at, single } => {
                    if self.s.position < self.s.buffer.len() {
                        let rest = &self.s.buffer[self.s.position..];
                        let count = rest.len().min(out.len() - given);
                        out[given..given + count].copy_from_slice(&rest[..count]);
                        self.s.position += count;
                        given += count;
                        if self.s.position == self.s.buffer.len() && single {
                            self.end_data();
                            self.s.state = State::Tran;
                            break;
                        }
                        continue;
                    }
                    // Whole blocks go straight from the image to the host.
                    let whole = (out.len() - given) / BLOCK;
                    let blocks = if single { whole.min(1) } else { whole };
                    if blocks > 0 {
                        let bytes = blocks * BLOCK;
                        if !self.read_blocks(at, &mut out[given..given + bytes]) {
                            break;
                        }
                        given += bytes;
                        self.s.data = Lines::Read {
                            at: at + bytes as u64,
                            single,
                        };
                        if single {
                            self.end_data();
                            self.s.state = State::Tran;
                            break;
                        }
                        continue;
                    }
                    if !self.fetch(at) {
                        break;
                    }
                    self.s.data = Lines::Read {
                        at: at + BLOCK as u64,
                        single,
                    };
                }
                Lines::Write { .. } | Lines::None => break,
            }
        }
        given
    }

    /// Write a whole block at `at`: refused beyond the image.
    fn store(&mut self, at: u64, block: &[u8]) -> bool {
        if at + block.len() as u64 > self.image {
            self.s.pending |= status::OUT_OF_RANGE;
            return false;
        }
        if let Err(error) = self.disk.write_at(at, block) {
            log::warn!("sd: write at {at:#x}: {error}");
            self.s.pending |= status::ADDRESS_ERROR;
            return false;
        }
        self.s.written += (block.len() / BLOCK) as u32;
        true
    }

    /// Bytes of the data that the card receives. Returns how many it took:
    /// fewer when the transfer ends (a single block) or fails.
    pub fn write_data(&mut self, data: &[u8]) -> usize {
        if self.s.state != State::Rcv {
            return 0;
        }
        let mut taken = 0;
        while taken < data.len() {
            let Lines::Write { at, single } = self.s.data.clone() else {
                break;
            };
            if self.s.buffer.is_empty() && data.len() - taken >= BLOCK {
                let whole = (data.len() - taken) / BLOCK;
                let blocks = if single { 1 } else { whole };
                let bytes = blocks * BLOCK;
                if !self.store(at, &data[taken..taken + bytes]) {
                    break;
                }
                taken += bytes;
                self.s.data = Lines::Write {
                    at: at + bytes as u64,
                    single,
                };
            } else {
                let count = (BLOCK - self.s.buffer.len()).min(data.len() - taken);
                self.s.buffer.extend_from_slice(&data[taken..taken + count]);
                taken += count;
                if self.s.buffer.len() < BLOCK {
                    continue;
                }
                let block = std::mem::take(&mut self.s.buffer);
                if !self.store(at, &block) {
                    break;
                }
                self.s.data = Lines::Write {
                    at: at + BLOCK as u64,
                    single,
                };
            }
            if single {
                // Programmed at once: through prg back to tran.
                self.end_data();
                self.s.state = State::Tran;
                break;
            }
        }
        taken
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A raw image in a temporary file, filled with a pattern for its
    /// first MiB, and the file.
    pub(crate) fn image(
        size: u64,
        read_only: bool,
    ) -> (Box<dyn DiskImage>, tempfile::NamedTempFile) {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let pattern: Vec<u8> = (0..size.min(1 << 20) as usize)
            .map(|i| (i * 7 + 3) as u8)
            .collect();
        file.write_all(&pattern).unwrap();
        file.as_file().set_len(size).unwrap();
        let disk = vmlab_disk::open(file.path(), vmlab_disk::Format::Raw, read_only).unwrap();
        (disk, file)
    }

    /// The bytes of the file from `at`.
    pub(crate) fn file_bytes(file: &tempfile::NamedTempFile, at: u64, len: usize) -> Vec<u8> {
        use std::os::unix::fs::FileExt;
        let mut out = vec![0u8; len];
        file.as_file().read_exact_at(&mut out, at).unwrap();
        out
    }

    /// The bits `high..=low` of a big-endian 128-bit register.
    pub(crate) fn bits(register: &[u8; 16], high: u32, low: u32) -> u64 {
        (low..=high).rev().fold(0, |value, bit| {
            value << 1 | u64::from(register[15 - (bit / 8) as usize] >> (bit % 8) & 1)
        })
    }

    /// A card brought to `tran` as Linux brings it.
    pub(crate) fn selected(card: &mut SdCard) {
        assert_eq!(card.command(0, 0), Response::None);
        assert_eq!(card.command(8, 0x1aa), Response::R7(0x1aa));
        assert!(matches!(card.command(55, 0), Response::R1(_)));
        assert_eq!(card.command(41, 0), Response::R3(OCR_WINDOW));
        assert!(matches!(card.command(55, 0), Response::R1(_)));
        let Response::R3(ocr) = card.command(41, 0x40ff_8000) else {
            panic!("no OCR");
        };
        assert_ne!(ocr & OCR_BUSY, 0);
        assert!(matches!(card.command(2, 0), Response::R2(_)));
        let Response::R6(r6) = card.command(3, 0) else {
            panic!("no RCA");
        };
        assert_eq!(r6 >> 16, u32::from(RCA));
        assert_eq!(card.command(7, u32::from(RCA) << 16), Response::R1b(0x700));
        assert_eq!(card.state(), State::Tran);
    }

    fn rca() -> u32 {
        u32::from(RCA) << 16
    }

    fn card(size: u64) -> (SdCard, tempfile::NamedTempFile) {
        let (disk, file) = image(size, false);
        (SdCard::new(disk).unwrap(), file)
    }

    #[test]
    fn the_crc7_of_the_spec() {
        // CMD0 with argument 0: the spec's example, CRC 0x4a.
        assert_eq!(crc7(&[0x40, 0, 0, 0, 0]), 0x4a);
        // CMD17 with argument 0: 0x2a.
        assert_eq!(crc7(&[0x51, 0, 0, 0, 0]), 0x2a);
    }

    #[test]
    fn a_small_card_is_standard_capacity_with_a_version_1_csd() {
        let (card, _) = card(64 << 20);
        assert!(!card.high_capacity());
        let csd = card.csd();
        assert_eq!(bits(&csd, 127, 126), 0);
        assert_eq!(bits(&csd, 83, 80), 9);
        assert_eq!(bits(&csd, 49, 47), 7);
        let capacity = (bits(&csd, 73, 62) + 1) << (7 + 2) << 9;
        assert_eq!(capacity, 64 << 20);
        assert_eq!(crc7(&csd[..15]) << 1 | 1, csd[15]);
    }

    #[test]
    fn a_card_above_2_gib_is_high_capacity_with_a_version_2_csd() {
        let csd = csd(card_capacity(4 << 30), true, false);
        assert_eq!(bits(&csd, 127, 126), 1);
        assert_eq!((bits(&csd, 69, 48) + 1) * (512 << 10), 4 << 30);
        assert_eq!(card_capacity((2 << 30) + 1), (2 << 30) + (512 << 10));
    }

    #[test]
    fn sizes_round_up_to_what_the_csd_says() {
        assert_eq!(card_capacity(1), 256 << 10);
        assert_eq!(card_capacity((1 << 30) + 1), (1 << 30) + (512 << 10));
        assert_eq!(card_capacity(2 << 30), 2 << 30);
        let csd = csd(card_capacity(2 << 30), false, false);
        assert_eq!(bits(&csd, 83, 80), 10);
        assert_eq!((bits(&csd, 73, 62) + 1) << 9 << 10, 2 << 30);
    }

    #[test]
    fn identification_goes_through_the_states() {
        let (mut card, _) = card(1 << 20);
        assert_eq!(card.state(), State::Idle);
        // CMD2 before the card is ready is illegal, and the next response
        // says so once.
        assert_eq!(card.command(2, 0), Response::None);
        assert_eq!(
            card.command(55, 0),
            Response::R1(status::ILLEGAL_COMMAND | status::READY_FOR_DATA | status::APP_CMD)
        );
        assert_eq!(
            card.command(41, 0x00ff_8000),
            Response::R3(OCR_BUSY | OCR_WINDOW)
        );
        assert_eq!(card.state(), State::Ready);
        assert!(matches!(card.command(2, 0), Response::R2(_)));
        assert_eq!(card.state(), State::Ident);
        assert_eq!(card.command(3, 0), Response::R6(rca() | 0x500));
        assert_eq!(card.state(), State::Stby);
        assert_eq!(card.command(9, rca()), Response::R2(card.csd()));
        assert_eq!(card.command(10, rca()), Response::R2(card.cid()));
        // Addressed to another card: no response, and no error.
        assert_eq!(card.command(13, 0x1234_0000), Response::None);
        assert_eq!(card.command(13, rca()), Response::R1(0x700));
        assert_eq!(card.command(7, rca()), Response::R1b(0x700));
        assert_eq!(card.command(13, rca()), Response::R1(0x900));
        // Deselect.
        assert_eq!(card.command(7, 0), Response::None);
        assert_eq!(card.state(), State::Stby);
    }

    #[test]
    fn a_high_capacity_card_needs_hcs_and_says_ccs() {
        let (disk, _file) = image(4 << 30, false);
        let mut card = SdCard::new(disk).unwrap();
        assert!(card.high_capacity());
        assert_eq!(card.command(55, 0), Response::R1(0x120));
        // Without HCS a high-capacity card never becomes ready.
        assert_eq!(card.command(41, 0x00ff_8000), Response::R3(OCR_WINDOW));
        assert_eq!(card.state(), State::Idle);
        card.command(55, 0);
        assert_eq!(
            card.command(41, 0x40ff_8000),
            Response::R3(OCR_BUSY | OCR_CCS | OCR_WINDOW)
        );
    }

    #[test]
    fn a_single_block_read_and_write() {
        let (mut card, bytes) = card(1 << 20);
        selected(&mut card);
        assert_eq!(card.command(16, 512), Response::R1(0x900));
        assert_eq!(card.command(17, 1024), Response::R1(0x900));
        assert_eq!(card.state(), State::Data);
        let mut block = [0u8; 600];
        // A single block gives 512 bytes, then the card is back in tran.
        assert_eq!(card.read_data(&mut block), 512);
        assert_eq!(&block[..512], &file_bytes(&bytes, 1024, 512)[..]);
        assert_eq!(card.state(), State::Tran);
        assert_eq!(card.command(24, 2048), Response::R1(0x900));
        assert_eq!(card.state(), State::Rcv);
        // In pieces, as a host's data port brings it.
        for chunk in [[0xaa; 4]; 128] {
            assert_eq!(card.write_data(&chunk), 4);
        }
        assert_eq!(card.state(), State::Tran);
        assert_eq!(file_bytes(&bytes, 2048, 512), vec![0xaa; 512]);
        // ACMD22: one block was written.
        card.command(55, rca());
        assert_eq!(card.command(22, 0), Response::R1(0x920));
        let mut count = [0u8; 4];
        assert_eq!(card.read_data(&mut count), 4);
        assert_eq!(u32::from_be_bytes(count), 1);
    }

    #[test]
    fn a_multiple_block_read_runs_until_cmd12() {
        let (mut card, bytes) = card(1 << 20);
        selected(&mut card);
        card.command(18, 512);
        let mut data = vec![0u8; 3 * 512 + 100];
        assert_eq!(card.read_data(&mut data), data.len());
        assert_eq!(data, file_bytes(&bytes, 512, data.len()));
        assert_eq!(card.state(), State::Data);
        assert_eq!(card.command(12, 0), Response::R1b(0xb00));
        assert_eq!(card.state(), State::Tran);
    }

    #[test]
    fn a_multiple_block_write_and_its_stop() {
        let (mut card, bytes) = card(1 << 20);
        selected(&mut card);
        card.command(25, 4096);
        let data = vec![0x5c; 2 * 512];
        assert_eq!(card.write_data(&data), data.len());
        // Half a block, then the stop: the half is dropped.
        assert_eq!(card.write_data(&[0x77; 256]), 256);
        assert_eq!(card.command(12, 0), Response::R1b(0xd00));
        assert_eq!(card.state(), State::Tran);
        assert_eq!(file_bytes(&bytes, 4096, 1024), data);
        assert_ne!(file_bytes(&bytes, 5120, 1)[0], 0x77);
    }

    #[test]
    fn errors_of_the_argument_are_in_the_response() {
        let (mut card, _) = card(1 << 20);
        selected(&mut card);
        assert_eq!(
            card.command(17, 1 << 20),
            Response::R1(status::OUT_OF_RANGE | 0x900)
        );
        assert_eq!(card.state(), State::Tran);
        assert_eq!(
            card.command(17, 100),
            Response::R1(status::ADDRESS_ERROR | 0x900)
        );
        assert_eq!(
            card.command(16, 256),
            Response::R1(status::BLOCK_LEN_ERROR | 0x900)
        );
        // Reported once.
        assert_eq!(card.command(13, rca()), Response::R1(0x900));
        // CMD23 is not supported: illegal, reported by the next response.
        assert_eq!(card.command(23, 4), Response::None);
        assert_eq!(
            card.command(13, rca()),
            Response::R1(status::ILLEGAL_COMMAND | 0x900)
        );
    }

    #[test]
    fn a_read_only_card_refuses_a_write() {
        let (disk, _file) = image(1 << 20, true);
        let mut card = SdCard::new(disk).unwrap();
        assert_eq!(bits(&card.csd(), 12, 12), 1);
        selected(&mut card);
        assert_eq!(
            card.command(24, 0),
            Response::R1(status::WP_VIOLATION | 0x900)
        );
        assert_eq!(card.state(), State::Tran);
    }

    #[test]
    fn the_rounding_reads_zeros_and_refuses_writes() {
        // 1000 blocks round up to 1024 (256 KiB units).
        let (mut card, _) = card(1000 * 512);
        assert_eq!(card.capacity(), 1024 * 512);
        selected(&mut card);
        card.command(17, 1010 * 512);
        let mut block = [1u8; 512];
        assert_eq!(card.read_data(&mut block), 512);
        assert_eq!(block, [0; 512]);
        card.command(24, 1010 * 512);
        assert_eq!(card.write_data(&[0; 512]), 0);
        assert_eq!(
            card.command(12, 0),
            Response::R1b(status::OUT_OF_RANGE | 0xd00)
        );
    }

    #[test]
    fn erase_zeroes_the_range() {
        let (mut card, bytes) = card(1 << 20);
        selected(&mut card);
        assert_eq!(
            card.command(38, 0),
            Response::R1b(status::ERASE_SEQ_ERROR | 0x900)
        );
        card.command(32, 1024);
        card.command(33, 2048);
        assert_eq!(card.command(38, 0), Response::R1b(0x900));
        let bytes = file_bytes(&bytes, 0, 4096);
        assert!(bytes[1024..2560].iter().all(|&b| b == 0));
        assert_ne!(bytes[2560], 0);
        assert_ne!(bytes[1023], 0);
    }

    #[test]
    fn the_registers_and_the_switch_to_high_speed() {
        let (mut card, _) = card(1 << 20);
        selected(&mut card);
        card.command(55, rca());
        assert_eq!(card.command(51, 0), Response::R1(0x920));
        let mut scr = [0u8; 8];
        assert_eq!(card.read_data(&mut scr), 8);
        assert_eq!(scr, SCR);
        assert_eq!(card.state(), State::Tran);
        card.command(55, rca());
        assert_eq!(card.command(6, 2), Response::R1(0x920));
        card.command(55, rca());
        card.command(13, 0);
        let mut ssr = [0u8; 64];
        assert_eq!(card.read_data(&mut ssr), 64);
        assert_eq!(ssr[0] >> 6, 2);
        // Check high speed, then switch to it.
        let mut status = [0u8; 64];
        card.command(6, 0x00ff_fff1);
        assert_eq!(card.read_data(&mut status), 64);
        assert_eq!(u16::from_be_bytes([status[12], status[13]]), 0x8003);
        assert_eq!(status[16] & 0xf, 1);
        assert_eq!(status[16] >> 4, 0);
        assert!(!card.s.high_speed);
        card.command(6, 0x80ff_fff1);
        card.read_data(&mut status);
        assert!(card.s.high_speed);
        // A function that the card lacks: 0xf, and no switch.
        card.command(6, 0x80ff_fff3);
        card.read_data(&mut status);
        assert_eq!(status[16] & 0xf, 0xf);
        assert!(card.s.high_speed);
    }

    #[test]
    fn no_1_8_v_and_no_sdio() {
        let (mut card, _) = card(1 << 20);
        card.command(55, 0);
        // S18R asked: no S18A in the answer.
        let Response::R3(ocr) = card.command(41, 0x5100_8000) else {
            panic!("no OCR")
        };
        assert_eq!(ocr & 1 << 24, 0);
        assert_eq!(card.command(5, 0), Response::None);
        assert_eq!(card.command(11, 0), Response::None);
    }

    #[test]
    fn a_state_round_trips_and_a_bad_one_is_refused() {
        let (mut card, _) = card(1 << 20);
        selected(&mut card);
        card.command(18, 0);
        let mut part = [0u8; 100];
        card.read_data(&mut part);
        let saved = card.save();
        let json = serde_json::to_vec(&saved).unwrap();
        let back: CardState = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, saved);
        let mut bad = saved.clone();
        bad.position = 600;
        assert!(card.restore(bad).is_err());
        assert!(card.restore(saved).is_ok());
    }
}
