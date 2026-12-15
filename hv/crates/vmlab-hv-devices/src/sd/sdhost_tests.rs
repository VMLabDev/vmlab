//! SDHOST with a card, as Linux's `sdhost-bcm2835` drives it: the commands
//! and their responses, PIO, transfers through a DMA channel paced by DREQ
//! 13 with the drain of a read's last words, a channel started before its
//! command, the interrupt line, and a snapshot taken while the card is in
//! use.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};

use super::card::tests::{file_bytes, image};
use super::card::{RCA, SdCard};
use super::sdhost::{self, Sdhost, cmd, edm, hcfg, hsts};
use crate::bcm2835::dma::{BCM2835_CHANNELS, Dma};
use crate::{BusDevice, GuestMemory, IrqLine, Snapshot};

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

impl Line {
    fn high(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

const RAM: usize = 4 << 20;
/// The bus address of RAM 0 on the Pi 3B (the uncached alias).
const BUS: u32 = 0xc000_0000;
/// The bus address of SDHOST's data port.
const PORT: u32 = 0x7e20_2040;

const SDCMD: u64 = 0x00;
const SDARG: u64 = 0x04;
const SDRSP0: u64 = 0x10;
const SDHSTS: u64 = 0x20;
const SDEDM: u64 = 0x34;
const SDHCFG: u64 = 0x38;
const SDHBCT: u64 = 0x3c;
const SDDATA: u64 = 0x40;
const SDHBLC: u64 = 0x50;

const R1: u32 = 0;
const R1B: u32 = cmd::BUSYWAIT;
const R2: u32 = cmd::LONG_RESPONSE;
const NONE: u32 = cmd::NO_RESPONSE;

/// DMA control block bits (RS1).
const TI_INT_EN: u32 = 1 << 0;
const TI_WAIT_RESP: u32 = 1 << 3;
const TI_D_INC: u32 = 1 << 4;
const TI_D_DREQ: u32 = 1 << 6;
const TI_S_INC: u32 = 1 << 8;
const TI_S_DREQ: u32 = 1 << 10;
const PERMAP: u32 = sdhost::DREQ << 16;
const CS_ACTIVE: u32 = 1;
const CS_END: u32 = 2;
const CS_INT: u32 = 4;
const CS_ABORT: u32 = 1 << 30;

struct Rig {
    host: Arc<Mutex<Sdhost>>,
    line: Arc<Line>,
    dma: Dma,
    dma_line: Arc<Line>,
    memory: GuestMemory,
    file: tempfile::NamedTempFile,
}

fn rig() -> Rig {
    let (disk, file) = image(64 << 20, false);
    let memory = GuestMemory::from_ranges(&[(GuestAddress(0), RAM)]).unwrap();
    let line = Arc::new(Line::default());
    let host = Arc::new(Mutex::new(Sdhost::new(
        "sdhost",
        line.clone(),
        Some(SdCard::new(disk).unwrap()),
    )));
    let dma_line = Arc::new(Line::default());
    let lines: Vec<Arc<dyn IrqLine>> = (0..BCM2835_CHANNELS)
        .map(|_| dma_line.clone() as Arc<dyn IrqLine>)
        .collect();
    let mut dma = Dma::new(memory.clone(), 0x3fff_ffff, lines);
    dma.attach(sdhost::DREQ, PORT, host.clone());
    Rig {
        host,
        line,
        dma,
        dma_line,
        memory,
        file,
    }
}

impl Rig {
    fn r(&mut self, offset: u64) -> u32 {
        let mut data = [0u8; 4];
        self.host.lock().read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn w(&mut self, offset: u64, value: u32) {
        self.host.lock().write(offset, &value.to_le_bytes());
    }

    fn dma_w(&mut self, offset: u64, value: u32) {
        self.dma.write(offset, &value.to_le_bytes());
    }

    fn dma_r(&mut self, offset: u64) -> u32 {
        let mut data = [0u8; 4];
        self.dma.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    /// A command as the driver sends it: argument, then the command with
    /// `NEW_FLAG`; the command register after it.
    fn command(&mut self, index: u32, argument: u32, flags: u32) -> u32 {
        self.w(SDARG, argument);
        self.w(SDCMD, index | flags | cmd::NEW);
        self.r(SDCMD)
    }

    /// The card to `tran`, and the driver's reset of the controller.
    fn selected(&mut self) {
        let edm = self.r(SDEDM);
        self.w(SDEDM, edm);
        self.w(SDHCFG, hcfg::BUSY_EN);
        assert_eq!(self.command(0, 0, NONE) & cmd::FAIL, 0);
        assert_eq!(self.command(8, 0x1aa, R1) & cmd::FAIL, 0);
        assert_eq!(self.r(SDRSP0), 0x1aa);
        self.command(55, 0, R1);
        self.command(41, 0x40ff_8000, R1);
        self.command(2, 0, R2);
        self.command(3, 0, R1);
        assert_eq!(self.r(SDRSP0) >> 16, u32::from(RCA));
        assert_eq!(self.command(7, u32::from(RCA) << 16, R1B) & cmd::FAIL, 0);
        assert_ne!(self.r(SDHSTS) & hsts::BUSY, 0);
        assert!(self.line.high());
        self.w(SDHSTS, hsts::BUSY);
        assert!(!self.line.high());
    }

    fn block(&self, at: u64, words: [u32; 8]) {
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        self.memory.write_slice(&bytes, GuestAddress(at)).unwrap();
    }

    fn ram(&self, at: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        self.memory.read_slice(&mut out, GuestAddress(at)).unwrap();
        out
    }

    /// Start channel 4 on one control block at `at`.
    fn start(&mut self, at: u64, words: [u32; 8]) {
        self.block(at, words);
        self.dma_w(0x400, 1 << 31);
        self.dma_w(0x404, BUS | at as u32);
        self.dma_w(0x400, CS_ACTIVE);
    }
}

#[test]
fn commands_answer_and_a_missing_response_fails_with_a_time_out() {
    let mut rig = rig();
    assert_eq!(rig.r(SDEDM), 0xc60f, "QEMU's reset value");
    let edm = rig.r(SDEDM);
    rig.w(SDEDM, edm);
    assert_eq!(rig.r(SDEDM) & edm::FSM, edm::IDENTMODE);
    rig.command(0, 0, NONE);
    // CMD5 is no command of an SD memory card.
    let sdcmd = rig.command(5, 0, R1);
    assert_eq!(sdcmd & (cmd::NEW | cmd::FAIL), cmd::FAIL);
    assert_eq!(rig.r(SDHSTS) & hsts::CMD_TIME_OUT, hsts::CMD_TIME_OUT);
    // The time-out does not interrupt; it clears when 1 is written.
    assert!(!rig.line.high());
    rig.w(SDHSTS, hsts::LATCHED);
    assert_eq!(rig.r(SDHSTS), 0);
    // A command without a response never fails.
    assert_eq!(rig.command(5, 0, NONE) & cmd::FAIL, 0);
    rig.selected();
    // CMD9: the CSD, with its first byte in the top of SDRSP3.
    rig.command(9, u32::from(RCA) << 16, R1);
    rig.command(7, 0, NONE);
    rig.command(9, u32::from(RCA) << 16, R2);
    let csd = rig.host.lock().card().unwrap().csd();
    for (index, at) in [12usize, 8, 4, 0].into_iter().enumerate() {
        let word = u32::from_be_bytes(csd[at..at + 4].try_into().unwrap());
        assert_eq!(rig.r(SDRSP0 + 4 * index as u64), word, "SDRSP{index}");
    }
    // A long response asked of a short one fails.
    rig.command(7, u32::from(RCA) << 16, R1B);
    let sdcmd = rig.command(13, u32::from(RCA) << 16, R2);
    assert_ne!(sdcmd & cmd::FAIL, 0);
}

#[test]
fn a_pio_read_interrupts_on_data_and_ends_in_data_mode() {
    let mut rig = rig();
    rig.selected();
    rig.w(SDHCFG, hcfg::BUSY_EN | hcfg::DATA_EN);
    rig.w(SDHBCT, 512);
    rig.w(SDHBLC, 1);
    rig.command(17, 512, R1 | cmd::READ);
    assert!(rig.line.high(), "data in the FIFO");
    let edm = rig.r(SDEDM);
    assert_eq!(edm & edm::FSM, edm::READDATA);
    assert_eq!(edm >> edm::COUNT_SHIFT & 0x1f, 16);
    assert_eq!(rig.r(SDHSTS) & hsts::DATA, hsts::DATA);
    let mut bytes = Vec::new();
    for _ in 0..128 {
        bytes.extend(rig.r(SDDATA).to_le_bytes());
    }
    assert_eq!(bytes, file_bytes(&rig.file, 512, 512));
    assert_eq!(rig.r(SDEDM) & 0x1ff, edm::DATAMODE);
    assert_eq!(rig.r(SDHSTS), 0);
    assert!(!rig.line.high());
}

#[test]
fn a_pio_write_takes_the_block_and_interrupts_at_its_end() {
    let mut rig = rig();
    rig.selected();
    rig.w(SDHCFG, hcfg::BUSY_EN | hcfg::DATA_EN);
    rig.w(SDHBCT, 512);
    rig.w(SDHBLC, 1);
    rig.command(24, 3 * 512, R1 | cmd::WRITE);
    assert!(rig.line.high(), "room for data");
    assert_eq!(rig.r(SDEDM) & 0x1ff, edm::WRITEDATA);
    // The driver moves to the block interrupt after the first data one.
    rig.w(SDHCFG, hcfg::BUSY_EN | hcfg::BLOCK_EN);
    assert!(!rig.line.high());
    for index in 0..128u32 {
        rig.w(SDDATA, 0x1122_3300 | index);
    }
    assert_eq!(rig.r(SDHSTS), hsts::BLOCK);
    assert!(rig.line.high());
    rig.w(SDHSTS, hsts::BLOCK);
    assert!(!rig.line.high());
    assert_eq!(rig.r(SDEDM) & 0x1ff, edm::DATAMODE);
    let written = file_bytes(&rig.file, 3 * 512, 512);
    let expected: Vec<u8> = (0..128u32)
        .flat_map(|index| (0x1122_3300 | index).to_le_bytes())
        .collect();
    assert_eq!(written, expected);
}

#[test]
fn a_dma_read_leaves_the_last_words_for_the_drain_and_stops_with_cmd12() {
    let mut rig = rig();
    rig.selected();
    rig.w(SDHCFG, hcfg::BUSY_EN);
    rig.w(SDHBCT, 512);
    rig.w(SDHBLC, 3);
    rig.command(18, 4 * 512, R1 | cmd::READ);
    // The driver's control block: all but the last three words.
    let length = 3 * 512 - 12;
    rig.start(
        0x1000,
        [
            TI_INT_EN | TI_WAIT_RESP | TI_D_INC | TI_S_DREQ | PERMAP,
            PORT,
            BUS | 0x10_0000,
            length,
            0,
            0,
            0,
            0,
        ],
    );
    assert_eq!(
        rig.dma_r(0x400) & (CS_ACTIVE | CS_END | CS_INT),
        CS_END | CS_INT
    );
    assert!(rig.dma_line.high());
    let edm = rig.r(SDEDM);
    assert_eq!(edm >> edm::COUNT_SHIFT & 0x1f, 3, "the drain's words");
    let mut bytes = rig.ram(0x10_0000, length as usize);
    for _ in 0..3 {
        bytes.extend(rig.r(SDDATA).to_le_bytes());
    }
    assert_eq!(bytes, file_bytes(&rig.file, 4 * 512, 3 * 512));
    assert_eq!(rig.r(SDEDM) & 0x1ff, edm::DATAMODE);
    assert_eq!(rig.command(12, 0, R1B) & cmd::FAIL, 0);
    assert_eq!(rig.r(SDHSTS), hsts::BUSY);
    assert!(rig.line.high());
}

#[test]
fn a_dma_write_reaches_the_card_and_cmd12_ends_it() {
    let mut rig = rig();
    rig.selected();
    let data: Vec<u8> = (0..1024u32).map(|i| (i * 13 + 5) as u8).collect();
    rig.memory
        .write_slice(&data, GuestAddress(0x20_0000))
        .unwrap();
    rig.w(SDHCFG, hcfg::BUSY_EN);
    rig.w(SDHBCT, 512);
    rig.w(SDHBLC, 2);
    rig.command(25, 10 * 512, R1 | cmd::WRITE);
    rig.start(
        0x1000,
        [
            TI_INT_EN | TI_WAIT_RESP | TI_S_INC | TI_D_DREQ | PERMAP,
            BUS | 0x20_0000,
            PORT,
            1024,
            0,
            0,
            0,
            0,
        ],
    );
    assert_eq!(rig.dma_r(0x400) & (CS_ACTIVE | CS_END), CS_END);
    assert_eq!(rig.r(SDEDM) & 0x1ff, edm::DATAMODE);
    assert_eq!(rig.command(12, 0, R1B) & cmd::FAIL, 0);
    assert_eq!(file_bytes(&rig.file, 10 * 512, 1024), data);
}

#[test]
fn a_channel_started_before_its_command_waits_for_the_dreq() {
    let mut rig = rig();
    rig.selected();
    rig.start(
        0x1000,
        [
            TI_INT_EN | TI_D_INC | TI_S_DREQ | PERMAP,
            PORT,
            BUS | 0x10_0000,
            512,
            0,
            0,
            0,
            0,
        ],
    );
    // No data yet: the channel holds, active, with nothing moved.
    assert_eq!(rig.dma_r(0x400) & (CS_ACTIVE | CS_END), CS_ACTIVE);
    assert_eq!(rig.dma_r(0x404), BUS | 0x1000);
    assert_eq!(rig.dma_r(0x414), 512);
    rig.dma.poll();
    assert_eq!(rig.dma_r(0x400) & CS_ACTIVE, CS_ACTIVE);
    rig.w(SDHBCT, 512);
    rig.w(SDHBLC, 1);
    rig.command(17, 7 * 512, R1 | cmd::READ);
    rig.dma.poll();
    assert_eq!(
        rig.dma_r(0x400) & (CS_ACTIVE | CS_END | CS_INT),
        CS_END | CS_INT
    );
    assert_eq!(rig.dma_r(0x404), 0);
    assert_eq!(rig.ram(0x10_0000, 512), file_bytes(&rig.file, 7 * 512, 512));
}

#[test]
fn an_abort_ends_a_held_channel_as_linux_stops_it() {
    let mut rig = rig();
    rig.selected();
    rig.start(
        0x1000,
        [
            TI_D_INC | TI_S_DREQ | PERMAP,
            PORT,
            BUS | 0x10_0000,
            512,
            0,
            BUS | 0x1020,
            0,
            0,
        ],
    );
    assert_eq!(rig.dma_r(0x400) & CS_ACTIVE, CS_ACTIVE);
    // `bcm2835_dma_abort`: clear NEXTCONBK, then ABORT with ACTIVE.
    rig.dma_w(0x41c, 0);
    rig.dma_w(0x400, CS_ABORT | CS_ACTIVE);
    let cs = rig.dma_r(0x400);
    assert_eq!(cs & (CS_ACTIVE | CS_ABORT), 0);
    assert_eq!(rig.dma_r(0x404), 0, "idle: no control block");
}

#[test]
fn a_snapshot_in_the_middle_of_a_pio_read_continues_on_a_new_controller() {
    let mut rig = rig();
    rig.selected();
    rig.w(SDHCFG, hcfg::BUSY_EN | hcfg::DATA_EN);
    rig.w(SDHBCT, 512);
    rig.w(SDHBLC, 2);
    rig.command(18, 0, R1 | cmd::READ);
    let mut bytes = Vec::new();
    for _ in 0..200 {
        bytes.extend(rig.r(SDDATA).to_le_bytes());
    }
    let state = rig.host.lock().save_state().unwrap();
    // DMA also owns the old controller. Release both before reopening the card.
    drop(rig.dma);
    drop(rig.host);
    let disk = vmlab_disk::open(rig.file.path(), vmlab_disk::Format::Raw, false).unwrap();
    let line = Arc::new(Line::default());
    let mut restored = Sdhost::new("sdhost", line.clone(), Some(SdCard::new(disk).unwrap()));
    restored.restore_state(&state).unwrap();
    assert!(line.high(), "the data interrupt as it was");
    for _ in 200..256 {
        let mut data = [0u8; 4];
        restored.read(SDDATA, &mut data);
        bytes.extend(data);
    }
    assert_eq!(bytes, file_bytes(&rig.file, 0, 1024));
    assert!(!line.high());
    assert!(restored.restore_state(b"vmlab-sdhost-v1\0{").is_err());
    let mut without = Sdhost::new("sdhost", line, None);
    assert!(without.restore_state(&state).is_err());
}

#[test]
fn a_read_of_1024_blocks_in_a_chain_of_two_blocks_moves_all_of_them() {
    // Linux's largest request: 512 KiB, its `max_req_size`, which is more
    // blocks than nine bits of SDHBLC could count.
    let mut rig = rig();
    rig.selected();
    rig.w(SDHCFG, hcfg::BUSY_EN);
    rig.w(SDHBCT, 512);
    rig.w(SDHBLC, 1024);
    assert_eq!(rig.r(SDHBLC), 1024);
    rig.command(18, 0, R1 | cmd::READ);
    let total = 1024 * 512u32;
    let first = 300 * 1024;
    let ti = TI_D_INC | TI_S_DREQ | PERMAP;
    rig.block(
        0x1020,
        [
            ti | TI_INT_EN,
            PORT,
            BUS | (0x10_0000 + first),
            total - first - 12,
            0,
            0,
            0,
            0,
        ],
    );
    rig.start(
        0x1000,
        [ti, PORT, BUS | 0x10_0000, first, 0, BUS | 0x1020, 0, 0],
    );
    assert_eq!(rig.dma_r(0x400) & (CS_ACTIVE | CS_END), CS_END);
    let mut bytes = rig.ram(0x10_0000, (total - 12) as usize);
    for _ in 0..3 {
        bytes.extend(rig.r(SDDATA).to_le_bytes());
    }
    assert_eq!(bytes, file_bytes(&rig.file, 0, total as usize));
    assert_eq!(rig.command(12, 0, R1B) & cmd::FAIL, 0);
}
