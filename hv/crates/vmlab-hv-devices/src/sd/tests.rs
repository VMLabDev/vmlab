//! The SDHCI with a card: PIO, SDMA and ADMA2 as Linux's `sdhci` drives
//! them, the interrupt line, and snapshots taken while the card is in use.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::card::tests::{file_bytes, image};
use super::card::{RCA, SdCard};
use super::sdhci::{DmaWindow, Sdhci, error, normal};
use crate::{BusDevice, GuestMemory, IrqLine, Snapshot};

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

const RAM: usize = 4 << 20;
/// The bus address of RAM 0, as the Pi 4B's `emmc2bus` says.
const BUS: u64 = 0xc000_0000;

struct Rig {
    host: Sdhci,
    line: Arc<Line>,
    memory: GuestMemory,
    file: tempfile::NamedTempFile,
}

fn rig_with(size: u64) -> Rig {
    let (disk, file) = image(size, false);
    let memory = GuestMemory::from_ranges(&[(GuestAddress(0), RAM)]).unwrap();
    let line = Arc::new(Line::default());
    let host = Sdhci::new(
        "emmc2",
        memory.clone(),
        line.clone(),
        Some(DmaWindow {
            bus: BUS,
            size: 1 << 30,
        }),
        Some(SdCard::new(disk).unwrap()),
    );
    Rig {
        host,
        line,
        memory,
        file,
    }
}

impl Rig {
    fn r32(&mut self, offset: u64) -> u32 {
        let mut data = [0u8; 4];
        self.host.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn w32(&mut self, offset: u64, value: u32) {
        self.host.write(offset, &value.to_le_bytes());
    }

    fn w16(&mut self, offset: u64, value: u16) {
        self.host.write(offset, &value.to_le_bytes());
    }

    fn w8(&mut self, offset: u64, value: u8) {
        self.host.write(offset, &[value]);
    }

    fn status(&mut self) -> u32 {
        self.r32(0x30)
    }

    fn clear(&mut self) {
        self.w32(0x30, 0xffff_ffff);
    }

    /// A command as the generic driver issues it: argument, transfer
    /// mode, then the command register with a 16-bit write.
    fn command(&mut self, index: u16, argument: u32, flags: u16, mode: u16) -> u32 {
        self.w32(0x08, argument);
        self.w16(0x0c, mode);
        self.w16(0x0e, index << 8 | flags);
        let status = self.status();
        self.w32(0x30, u32::from(normal::COMMAND_COMPLETE));
        status
    }

    /// The card's power and clock on, every status enabled, the card in
    /// `tran` with 4 data lines.
    fn bring_up(&mut self) {
        self.w8(0x29, 0x0f);
        self.w16(0x2c, 0x0005);
        self.w32(0x34, 0xffff_ffff);
        self.w32(0x38, 0xffff_ffff);
        assert_eq!(self.status() & 0xffff, u32::from(normal::CARD_INSERTION));
        self.clear();
        assert!(!self.line.0.load(Ordering::SeqCst));
        self.command(0, 0, 0, 0);
        self.command(8, 0x1aa, R48, 0);
        self.command(55, 0, R48, 0);
        self.command(41, 0x40ff_8000, R48_NO_CRC, 0);
        self.command(2, 0, R136, 0);
        self.command(3, 0, R48, 0);
        assert_eq!(self.r32(0x10) >> 16, u32::from(RCA));
        let status = self.command(7, u32::from(RCA) << 16, R48_BUSY, 0);
        assert_eq!(
            status & 0xffff,
            u32::from(normal::COMMAND_COMPLETE | normal::TRANSFER_COMPLETE)
        );
        self.clear();
        self.command(55, u32::from(RCA) << 16, R48, 0);
        self.command(6, 2, R48, 0);
        self.command(16, 512, R48, 0);
        self.clear();
    }

    fn ram(&self, at: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        self.memory.read_slice(&mut out, GuestAddress(at)).unwrap();
        out
    }
}

/// The response type and checks of the command register.
const R48: u16 = 2 | 1 << 3 | 1 << 4;
const R48_NO_CRC: u16 = 2;
const R48_BUSY: u16 = 3 | 1 << 3 | 1 << 4;
const R136: u16 = 1 | 1 << 3;
const DATA: u16 = 1 << 5;
const TM_DMA: u16 = 1;
const TM_COUNT: u16 = 1 << 1;
const TM_ACMD12: u16 = 1 << 2;
const TM_READ: u16 = 1 << 4;
const TM_MULTI: u16 = 1 << 5;

#[test]
fn the_reset_values_and_a_card_present() {
    let mut rig = rig_with(1 << 20);
    assert_eq!(rig.r32(0x24), 0x01ff_0000);
    assert_eq!(rig.r32(0x40), 0x0569_34b4);
    assert_eq!(rig.r32(0xfc), 0x2402_0000);
    // A reset of all ends at once and leaves the card where it was.
    rig.w8(0x2f, 1);
    assert_eq!(rig.r32(0x2c), 0);
}

#[test]
fn identification_and_a_timeout_through_the_registers() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    // SDIO's CMD5: no response, a command timeout, the line high.
    let status = rig.command(5, 0, R48_NO_CRC, 0);
    assert_eq!(status & 0xffff, 0x8001);
    assert_eq!(status >> 16, u32::from(error::COMMAND_TIMEOUT));
    assert!(rig.line.0.load(Ordering::SeqCst));
    rig.clear();
    assert!(!rig.line.0.load(Ordering::SeqCst));
    // The next response reports the illegal command.
    rig.command(13, u32::from(RCA) << 16, R48, 0);
    assert_eq!(rig.r32(0x10), 1 << 22 | 0x900);
}

#[test]
fn a_pio_read_of_two_blocks_with_auto_cmd12() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    rig.w32(0x04, 512 | 2 << 16);
    let mode = TM_READ | TM_MULTI | TM_COUNT | TM_ACMD12;
    let status = rig.command(18, 4096, R48 | DATA, mode);
    assert_eq!(
        status & 0xffff,
        u32::from(normal::COMMAND_COMPLETE | normal::BUFFER_READ_READY)
    );
    let mut data = Vec::new();
    for block in 0..2 {
        assert_ne!(rig.r32(0x24) & 1 << 11, 0, "block {block} is in the buffer");
        rig.w32(0x30, u32::from(normal::BUFFER_READ_READY));
        for _ in 0..128 {
            data.extend(rig.r32(0x20).to_le_bytes());
        }
    }
    assert_eq!(data, file_bytes(&rig.file, 4096, 1024));
    assert_eq!(rig.status() & 0xffff, u32::from(normal::TRANSFER_COMPLETE));
    assert_eq!(rig.r32(0x24), 0x01ff_0000);
    assert_eq!(rig.r32(0x04) >> 16, 0);
    // Auto CMD12's response, from the card in data.
    assert_eq!(rig.r32(0x1c), 0xb00);
}

#[test]
fn a_pio_write_of_one_block() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    rig.w32(0x04, 512 | 1 << 16);
    let status = rig.command(24, 8192, R48 | DATA, 0);
    assert_eq!(
        status & 0xffff,
        u32::from(normal::COMMAND_COMPLETE | normal::BUFFER_WRITE_READY)
    );
    assert_ne!(rig.r32(0x24) & 1 << 10, 0);
    for index in 0..128u32 {
        rig.w32(0x20, 0x0102_0304 + index);
    }
    assert_ne!(rig.status() & u32::from(normal::TRANSFER_COMPLETE), 0);
    let written = file_bytes(&rig.file, 8192, 8);
    assert_eq!(written, [4, 3, 2, 1, 5, 3, 2, 1]);
}

/// Write an ADMA2 table of 32-bit descriptors at `at`: (attributes,
/// length, address).
fn table(rig: &Rig, at: u64, descriptors: &[(u16, u16, u32)]) {
    for (index, (attributes, length, address)) in descriptors.iter().enumerate() {
        let mut raw = [0u8; 8];
        raw[..2].copy_from_slice(&attributes.to_le_bytes());
        raw[2..4].copy_from_slice(&length.to_le_bytes());
        raw[4..].copy_from_slice(&address.to_le_bytes());
        rig.memory
            .write_slice(&raw, GuestAddress(at + 8 * index as u64))
            .unwrap();
    }
}

const TRAN: u16 = 1 | 2 << 4;
const END: u16 = 1 << 1;
const LINK: u16 = 1 | 3 << 4;

#[test]
fn an_adma2_read_through_the_bus_window_with_a_link() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    // 3 blocks: 1000 bytes, then a link, then 536 bytes, the descriptors
    // and the buffers given as bus addresses.
    table(
        &rig,
        0x1000,
        &[
            (TRAN, 1000, (BUS + 0x10000) as u32),
            (LINK, 0, (BUS + 0x2000) as u32),
        ],
    );
    table(
        &rig,
        0x2000,
        &[(TRAN | END, 536, (BUS + 0x10000 + 1000) as u32)],
    );
    rig.w32(0x58, (BUS + 0x1000) as u32);
    rig.w8(0x28, 2 << 3);
    rig.w32(0x04, 512 | 3 << 16);
    let mode = TM_DMA | TM_READ | TM_MULTI | TM_COUNT | TM_ACMD12;
    let status = rig.command(18, 512, R48 | DATA, mode);
    assert_eq!(
        status & 0xffff,
        u32::from(normal::COMMAND_COMPLETE | normal::TRANSFER_COMPLETE)
    );
    assert_eq!(rig.ram(0x10000, 1536), file_bytes(&rig.file, 512, 1536));
    assert_eq!(rig.r32(0x04) >> 16, 0);
    assert_eq!(rig.r32(0x58), (BUS + 0x2008) as u32);
    assert_eq!(rig.r32(0x24), 0x01ff_0000);
}

#[test]
fn an_adma2_write_then_its_read_back() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    let data: Vec<u8> = (0..2048).map(|i| (i % 251) as u8).collect();
    rig.memory
        .write_slice(&data, GuestAddress(0x20000))
        .unwrap();
    table(&rig, 0x1000, &[(TRAN | END, 2048, (BUS + 0x20000) as u32)]);
    rig.w32(0x58, (BUS + 0x1000) as u32);
    rig.w8(0x28, 2 << 3);
    rig.w32(0x04, 512 | 4 << 16);
    let mode = TM_DMA | TM_MULTI | TM_COUNT | TM_ACMD12;
    let status = rig.command(25, 0x8000, R48 | DATA, mode);
    assert_eq!(status & 0xffff, 3);
    assert_eq!(file_bytes(&rig.file, 0x8000, 2048), data);
    // The card is back in tran after auto CMD12.
    rig.command(13, u32::from(RCA) << 16, R48, 0);
    assert_eq!(rig.r32(0x10), 0x900);
}

#[test]
fn an_adma2_table_that_ends_early_is_an_adma_error() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    table(&rig, 0x1000, &[(TRAN | END, 512, (BUS + 0x10000) as u32)]);
    rig.w32(0x58, (BUS + 0x1000) as u32);
    rig.w8(0x28, 2 << 3);
    rig.w32(0x04, 512 | 2 << 16);
    let status = rig.command(18, 0, R48 | DATA, TM_DMA | TM_READ | TM_MULTI | TM_COUNT);
    assert_eq!(status >> 16, u32::from(error::ADMA));
    assert_eq!(rig.r32(0x54), 3 | 1 << 2);
    // An invalid descriptor too.
    rig.w8(0x2f, 6);
    rig.clear();
    rig.command(12, 0, R48_BUSY, 3 << 6);
    table(&rig, 0x1000, &[(0, 512, 0)]);
    rig.w32(0x58, 0x1000);
    rig.w32(0x04, 512 | 1 << 16);
    let status = rig.command(17, 0, R48 | DATA, TM_DMA | TM_READ);
    assert_eq!(status >> 16, u32::from(error::ADMA));
    assert_eq!(rig.r32(0x54), 1);
}

#[test]
fn sdma_stops_at_its_boundary_and_resumes_at_the_new_address() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    // A 4 KiB boundary, 12 blocks from 0x3000: 8 blocks to 0x4000, then
    // the driver gives 0x8000 and the rest arrives there.
    rig.w8(0x28, 0);
    rig.w32(0x00, (BUS + 0x3000) as u32);
    rig.w32(0x04, 512 | 12 << 16);
    let mode = TM_DMA | TM_READ | TM_MULTI | TM_COUNT | TM_ACMD12;
    let status = rig.command(18, 0, R48 | DATA, mode);
    assert_eq!(
        status & 0xffff,
        u32::from(normal::COMMAND_COMPLETE | normal::DMA)
    );
    assert_eq!(rig.r32(0x00), (BUS + 0x4000) as u32);
    assert_ne!(rig.r32(0x24) & 2, 0);
    rig.clear();
    rig.w32(0x00, (BUS + 0x8000) as u32);
    assert_eq!(rig.status() & 0xffff, u32::from(normal::TRANSFER_COMPLETE));
    assert_eq!(rig.ram(0x3000, 4096), file_bytes(&rig.file, 0, 4096));
    assert_eq!(rig.ram(0x8000, 2048), file_bytes(&rig.file, 4096, 2048));
}

#[test]
fn iproc_writes_the_mode_and_the_command_as_one_word() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    rig.w32(0x04, 512 | 1 << 16);
    rig.w32(0x08, 0);
    rig.w32(
        0x0c,
        u32::from(TM_READ) | u32::from(17 << 8 | R48 | DATA) << 16,
    );
    assert_eq!(rig.status() & 0xffff, 0x21);
}

#[test]
fn a_snapshot_in_the_middle_of_a_pio_read_continues_on_a_new_controller() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    rig.w32(0x04, 512 | 4 << 16);
    let mode = TM_READ | TM_MULTI | TM_COUNT | TM_ACMD12;
    rig.command(18, 0x1000, R48 | DATA, mode);
    // A block and a half is read.
    let mut before = Vec::new();
    for _ in 0..192 {
        before.extend(rig.r32(0x20).to_le_bytes());
    }
    let state = rig.host.save_state().unwrap();
    drop(rig.host);
    // The card's image is the same disk: a new controller on it takes the
    // state and the guest reads on.
    let (disk, _) = (
        vmlab_disk::open(rig.file.path(), vmlab_disk::Format::Raw, false).unwrap(),
        (),
    );
    let line = Arc::new(Line::default());
    let mut restored = Sdhci::new(
        "emmc2",
        rig.memory.clone(),
        line.clone(),
        None,
        Some(SdCard::new(disk).unwrap()),
    );
    restored.restore_state(&state).unwrap();
    // The interrupt of the second block waits, so the line is high again.
    assert!(line.0.load(Ordering::SeqCst));
    let mut after = Vec::new();
    for _ in 0..320 {
        let mut word = [0u8; 4];
        restored.read(0x20, &mut word);
        after.extend(word);
    }
    let mut all = before;
    all.extend(after);
    assert_eq!(all, file_bytes(&rig.file, 0x1000, 2048));
    let mut status = [0u8; 4];
    restored.read(0x30, &mut status);
    assert_ne!(
        u32::from_le_bytes(status) & u32::from(normal::TRANSFER_COMPLETE),
        0
    );
    // A state of another kind of machine is refused.
    let mut empty = Sdhci::new("emmc2", rig.memory.clone(), line, None, None);
    assert!(empty.restore_state(&state).is_err());
    assert!(empty.restore_state(b"not a state").is_err());
}

#[test]
fn a_snapshot_while_sdma_waits_at_its_boundary() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    rig.w32(0x00, (BUS + 0x3000) as u32);
    rig.w32(0x04, 512 | 10 << 16);
    rig.command(
        25,
        0x10000,
        R48 | DATA,
        TM_DMA | TM_MULTI | TM_COUNT | TM_ACMD12,
    );
    let state = rig.host.save_state().unwrap();
    rig.host.restore_state(&state).unwrap();
    rig.w32(0x00, (BUS + 0x3000) as u32);
    assert_ne!(rig.status() & u32::from(normal::TRANSFER_COMPLETE), 0);
    let mut expected = rig.ram(0x3000, 4096);
    expected.extend(rig.ram(0x3000, 1024));
    assert_eq!(file_bytes(&rig.file, 0x10000, 5120), expected);
}

#[test]
fn power_off_puts_the_card_back_in_idle() {
    let mut rig = rig_with(1 << 20);
    rig.bring_up();
    rig.w8(0x29, 0);
    rig.w8(0x29, 0x0f);
    // CMD13 has no answer in idle: a timeout.
    let status = rig.command(13, u32::from(RCA) << 16, R48, 0);
    assert_eq!(status >> 16, u32::from(error::COMMAND_TIMEOUT));
}
