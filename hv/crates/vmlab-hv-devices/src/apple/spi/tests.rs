//! Unit tests of the SPI controller against what Linux's `spi-apple.c`
//! writes and waits for (W4), and of the NOR flash against the command
//! set of such parts. Every value is made up.

use super::nor::{self, Nor};
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// A target that records what it sees and answers a counting pattern.
#[derive(Default)]
struct Recorder {
    seen: Vec<String>,
    next: u8,
}

impl SpiTarget for Recorder {
    fn select(&mut self, selected: bool) {
        self.seen
            .push(if selected { "select" } else { "release" }.into());
    }

    fn transfer(&mut self, out: u8) -> u8 {
        self.seen.push(format!("{out:02x}"));
        self.next += 1;
        self.next
    }
}

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

fn controller() -> (SpiController, Arc<Mutex<Recorder>>, Arc<Line>) {
    let mut spi = SpiController::new("apple/spi1");
    let target = Arc::new(Mutex::new(Recorder::default()));
    spi.attach(target.clone());
    let line = Arc::new(Line::default());
    spi.set_irq(line.clone());
    (spi, target, line)
}

/// Linux's `apple_spi_transfer_one` for a transfer of `tx` and then of
/// `rx` words, polled: the FIFOs reset, the flags cleared, the counts,
/// the words, `RUN`, and the wait for the completion bits.
fn transfer(spi: &mut SpiController, tx: &[u32], rx: usize) -> Vec<u32> {
    spi.write_register(CTRL, CTRL_RX_RESET | CTRL_TX_RESET);
    spi.write_register(IF_XFER, !0);
    spi.write_register(IF_FIFO, !0);
    spi.write_register(TXCNT, tx.len() as u32);
    spi.write_register(RXCNT, rx as u32);
    let mut tx = tx.iter();
    let mut fill = |spi: &mut SpiController| {
        let level = (spi.read_register(FIFOSTAT) >> FIFOSTAT_LEVEL_TX_SHIFT) & 0xff;
        for _ in level as usize..FIFO_DEPTH {
            match tx.next() {
                Some(word) => spi.write_register(TXDATA, *word),
                None => break,
            }
        }
    };
    fill(spi);
    spi.write_register(CTRL, CTRL_RUN);
    let mut back = Vec::new();
    for _ in 0..1000 {
        fill(spi);
        let level = spi.read_register(FIFOSTAT) >> FIFOSTAT_LEVEL_RX_SHIFT;
        for _ in 0..level {
            back.push(spi.read_register(RXDATA));
        }
        if spi.read_register(TXCNT) == 0 && spi.read_register(RXCNT) == 0 && level == 0 {
            break;
        }
    }
    spi.write_register(CTRL, 0);
    back
}

#[test]
fn a_transfer_moves_the_counted_words_and_sets_the_completion_bits() {
    let (mut spi, target, _) = controller();
    assert_eq!(spi.read_register(PIN), PIN_CS, "nothing selected at reset");
    spi.write_register(PIN, 0);
    // Words in the FIFO do not move before RUN.
    spi.write_register(TXCNT, 2);
    spi.write_register(TXDATA, 0xa1);
    spi.write_register(TXDATA, 0xa2);
    assert_eq!(
        spi.read_register(FIFOSTAT),
        2 << FIFOSTAT_LEVEL_TX_SHIFT | FIFOSTAT_RXEMPTY
    );
    assert_eq!(spi.read_register(IF_XFER), 0);
    spi.write_register(CTRL, CTRL_RUN);
    assert_eq!(spi.read_register(CTRL), CTRL_RUN);
    assert_eq!(spi.read_register(TXCNT), 0);
    assert_eq!(spi.read_register(IF_XFER), XFER_TXCOMPLETE);
    // The threshold bit: the first of the two words left the transmit
    // FIFO at one word, below the threshold, with one still counted.
    assert_eq!(
        spi.read_register(STATUS),
        STATUS_TXCOMPLETE | STATUS_TXRXTHRESH
    );
    // With no receive count what the target answers is dropped.
    assert_eq!(spi.read_register(FIFOSTAT), FIFOSTAT_RXEMPTY);
    spi.write_register(IF_XFER, XFER_TXCOMPLETE);
    spi.write_register(STATUS, STATUS_TXCOMPLETE | STATUS_TXRXTHRESH);
    assert_eq!(spi.read_register(IF_XFER), 0);
    assert_eq!(spi.read_register(STATUS), 0);
    // A receive count alone clocks zeros out and keeps the answers.
    spi.write_register(RXCNT, 3);
    assert_eq!(spi.read_register(IF_XFER), XFER_RXCOMPLETE);
    // Three words are below the threshold of 8.
    assert_eq!(spi.read_register(STATUS), STATUS_RXCOMPLETE);
    assert_eq!(spi.read_register(FIFOSTAT), 3 << FIFOSTAT_LEVEL_RX_SHIFT);
    let back: Vec<u32> = (0..3).map(|_| spi.read_register(RXDATA)).collect();
    assert_eq!(back, [3, 4, 5]);
    assert_eq!(spi.read_register(RXDATA), 0, "an empty FIFO reads 0");
    spi.write_register(PIN, PIN_CS);
    assert_eq!(
        target.lock().seen,
        ["select", "a1", "a2", "00", "00", "00", "release"]
    );
}

#[test]
fn both_counts_move_a_word_each_way_and_a_full_receive_fifo_holds_the_rest() {
    let (mut spi, target, _) = controller();
    spi.write_register(PIN, 0);
    let words: Vec<u32> = (0x10..0x10 + 20).collect();
    // Twenty words each way: the transmit FIFO takes sixteen, and so
    // does the receive FIFO, until the guest reads.
    let back = transfer(&mut spi, &words, 20);
    assert_eq!(back, (1..=20).collect::<Vec<u32>>());
    assert_eq!(target.lock().seen.len(), 21);
    assert_eq!(
        spi.read_register(IF_XFER),
        XFER_TXCOMPLETE | XFER_RXCOMPLETE
    );
    // The same by hand: the receive FIFO is full after sixteen words and
    // four stay counted until a read makes room.
    spi.write_register(CTRL, CTRL_RX_RESET | CTRL_TX_RESET);
    spi.write_register(IF_XFER, !0);
    spi.write_register(RXCNT, 20);
    spi.write_register(CTRL, CTRL_RUN);
    assert_eq!(spi.read_register(RXCNT), 4);
    assert_ne!(spi.fifo_flags() & FIFO_RXFULL, 0);
    assert_eq!(spi.read_register(IF_XFER), 0);
    spi.read_register(RXDATA);
    assert_eq!(spi.read_register(RXCNT), 3);
    for _ in 0..3 {
        spi.read_register(RXDATA);
    }
    assert_eq!(spi.read_register(RXCNT), 0);
    assert_eq!(spi.read_register(IF_XFER), XFER_RXCOMPLETE);
    // A seventeenth word does not fit the transmit FIFO.
    spi.write_register(CTRL, CTRL_RX_RESET | CTRL_TX_RESET);
    for word in 0..17 {
        spi.write_register(TXDATA, word);
    }
    assert_eq!(
        spi.read_register(FIFOSTAT),
        16 << FIFOSTAT_LEVEL_TX_SHIFT | FIFOSTAT_TXFULL | FIFOSTAT_RXEMPTY
    );
}

/// The transfer of the macOS 13.5 driver (card #2784, the model's own
/// access log): both counts the same, the threshold at one word, the
/// transmit FIFO filled, and then the status read for the threshold bit,
/// the receive FIFO emptied by its level and the transmit FIFO filled
/// again, until the bits 0 and 22 say that both counts are done.
#[test]
fn a_transfer_longer_than_the_fifos_goes_on_by_the_threshold_bit_of_the_status() {
    let (mut spi, target, line) = controller();
    spi.write_register(PIN, 0);
    let count = 36;
    spi.write_register(STATUS, !0);
    spi.write_register(RXCNT, count);
    spi.write_register(TXCNT, count);
    spi.write_register(CFG, 2 << CFG_FIFO_THRESH_SHIFT);
    spi.write_register(CTRL, CTRL_RUN | CTRL_TX_RESET | CTRL_RX_RESET);
    assert_eq!(spi.read_register(STATUS), 0);
    let mut sent = 0;
    let mut back = Vec::new();
    let done = STATUS_RXCOMPLETE | STATUS_TXCOMPLETE;
    for round in 0.. {
        assert!(round < 10, "the transfer ends");
        while sent < count && spi.read_register(FIFOSTAT) & FIFOSTAT_TXFULL == 0 {
            spi.write_register(TXDATA, 0x40 + sent);
            sent += 1;
        }
        let status = spi.read_register(STATUS);
        assert_ne!(status & STATUS_TXRXTHRESH, 0, "round {round}");
        let level = spi.read_register(FIFOSTAT) >> FIFOSTAT_LEVEL_RX_SHIFT;
        assert_eq!(level, 16.min(count - back.len() as u32));
        for _ in 0..level {
            back.push(spi.read_register(RXDATA));
        }
        if status & done == done {
            break;
        }
        spi.write_register(STATUS, STATUS_TXRXTHRESH);
    }
    assert_eq!(back, (1..=count).collect::<Vec<u32>>());
    assert_eq!(target.lock().seen.len(), 1 + count as usize);
    // No interrupt without an enable. With the enables of the
    // configuration the bits of the status raise it.
    assert!(!line.0.load(Ordering::SeqCst));
    for enable in [CFG_IE_RXCOMPLETE, CFG_IE_TXCOMPLETE] {
        spi.write_register(CFG, enable);
        assert!(line.0.load(Ordering::SeqCst));
        spi.write_register(CFG, 0);
        assert!(!line.0.load(Ordering::SeqCst));
    }
    // The threshold bit: cleared with the receive FIFO empty it stays
    // clear until a word moves, and then until it is cleared again.
    spi.write_register(STATUS, !0);
    assert_eq!(spi.read_register(STATUS), 0);
    spi.write_register(CFG, CFG_IE_TXRXTHRESH | 2 << CFG_FIFO_THRESH_SHIFT);
    assert!(!line.0.load(Ordering::SeqCst));
    spi.write_register(RXCNT, 1);
    assert!(line.0.load(Ordering::SeqCst), "a word waits");
    spi.read_register(RXDATA);
    assert!(line.0.load(Ordering::SeqCst), "the bit stays until cleared");
    spi.write_register(STATUS, STATUS_TXRXTHRESH);
    assert!(!line.0.load(Ordering::SeqCst));
}

#[test]
fn a_word_of_sixteen_or_thirty_two_bits_goes_out_highest_byte_first() {
    let (mut spi, target, _) = controller();
    spi.write_register(PIN, 0);
    spi.write_register(CFG, 1 << CFG_WORD_SIZE_SHIFT);
    assert_eq!(transfer(&mut spi, &[0x1234], 1), [0x0102]);
    spi.write_register(CFG, 2 << CFG_WORD_SIZE_SHIFT);
    assert_eq!(transfer(&mut spi, &[0xa1b2_c3d4], 1), [0x0304_0506]);
    assert_eq!(
        target.lock().seen,
        ["select", "12", "34", "a1", "b2", "c3", "d4"]
    );
    // With the line high no target answers: the bus reads all ones.
    spi.write_register(PIN, PIN_CS);
    spi.write_register(CFG, 0);
    assert_eq!(transfer(&mut spi, &[], 2), [0xff, 0xff]);
}

#[test]
fn the_interrupt_follows_the_enabled_bits_of_the_transfer_and_of_the_fifos() {
    let (mut spi, _, line) = controller();
    let high = || line.0.load(Ordering::SeqCst);
    assert!(!high());
    // The completion of a count.
    spi.write_register(IE_XFER, XFER_RXCOMPLETE);
    spi.write_register(RXCNT, 1);
    spi.write_register(CTRL, CTRL_RUN);
    assert!(high());
    spi.write_register(IF_XFER, XFER_RXCOMPLETE);
    assert!(!high());
    spi.write_register(IE_XFER, 0);
    // The receive threshold: 8 words, then 4, then 1 (CFG bits 18:17).
    spi.write_register(CTRL, CTRL_RX_RESET | CTRL_RUN);
    spi.write_register(IE_FIFO, FIFO_RXTHRESH);
    spi.write_register(RXCNT, 3);
    assert!(!high(), "three words are below the threshold of 8");
    spi.write_register(CFG, 1 << CFG_FIFO_THRESH_SHIFT);
    assert!(!high(), "and below 4");
    spi.write_register(CFG, 2 << CFG_FIFO_THRESH_SHIFT);
    assert!(high(), "and not below 1");
    // The flags of the FIFOs follow the FIFOs: a write does not clear
    // them, a read of the words does.
    spi.write_register(IF_FIFO, !0);
    assert!(high());
    for _ in 0..3 {
        spi.read_register(RXDATA);
    }
    assert!(!high());
    // The transmit FIFO is at or below its threshold and empty when idle.
    assert_eq!(spi.read_register(IF_FIFO), FIFO_TXTHRESH | FIFO_TXEMPTY);
    spi.write_register(IE_FIFO, FIFO_TXEMPTY);
    assert!(high());
    // A reset of the machine drops everything and releases the target.
    spi.write_register(PIN, 0);
    spi.reset().unwrap();
    assert!(!high());
    assert_eq!(spi.read_register(PIN), PIN_CS);
    assert_eq!(spi.read_register(IE_FIFO), 0);
}

#[test]
fn the_other_registers_keep_what_is_written_and_a_snapshot_keeps_the_state() {
    let (mut spi, _, line) = controller();
    for (at, value) in [(CLKDIV, 0x21), (SHIFTCFG, 0x8_0c03), (DELAY_PRE, 5)] {
        spi.write_register(at, value);
        assert_eq!(spi.read_register(at), value);
    }
    assert_eq!(spi.read_register(PINCFG), 0);
    spi.write_register(IE_XFER, XFER_RXCOMPLETE);
    spi.write_register(PIN, 0);
    spi.write_register(RXCNT, 2);
    spi.write_register(CTRL, CTRL_RUN);
    assert!(line.0.load(Ordering::SeqCst));
    let saved = spi.save_state().unwrap();
    let (mut other, _, line) = controller();
    other.restore_state(&saved).unwrap();
    assert!(line.0.load(Ordering::SeqCst), "the interrupt is high again");
    assert_eq!(other.read_register(CLKDIV), 0x21);
    assert_eq!(other.read_register(RXDATA), 1);
    assert_eq!(other.read_register(RXDATA), 2);
    assert_eq!(other.read_register(PIN), 0);
    assert_eq!(other.state_id(), "apple/spi1");
}

/// One command to the flash: select, the bytes out, `read` bytes back,
/// release.
fn command(nor: &mut Nor, out: &[u8], read: usize) -> Vec<u8> {
    nor.select(true);
    for byte in out {
        nor.transfer(*byte);
    }
    let back = (0..read).map(|_| nor.transfer(0)).collect();
    nor.select(false);
    back
}

fn flash() -> Nor {
    Nor::new("apple/spinor", 1 << 20, [0x11, 0x22, 0x33])
}

#[test]
fn the_flash_names_itself_and_reads_its_content() {
    let mut nor = flash();
    assert_eq!(command(&mut nor, &[nor::READ_ID], 4), [0x11, 0x22, 0x33, 0]);
    assert_eq!(command(&mut nor, &[nor::READ, 0, 0, 0], 3), [0xff; 3]);
    nor.load(0x1_2ffe, &[1, 2, 3, 4]);
    assert_eq!(nor.content(0x1_2ffe, 4), [1, 2, 3, 4]);
    assert_eq!(
        command(&mut nor, &[nor::READ, 0x01, 0x2f, 0xfd], 6),
        [0xff, 1, 2, 3, 4, 0xff]
    );
    // A fast read has one dummy byte before the content.
    assert_eq!(
        command(&mut nor, &[nor::FAST_READ, 0x01, 0x2f, 0xfe, 0xaa], 2),
        [1, 2]
    );
    // The address wraps at the end of the chip.
    nor.load(0, &[9]);
    assert_eq!(
        command(&mut nor, &[nor::READ, 0x0f, 0xff, 0xff], 2),
        [0xff, 9]
    );
    // Without chip select nothing answers.
    assert_eq!(nor.transfer(nor::READ_ID), 0xff);
    assert_eq!(nor.transfer(0), 0xff);
}

#[test]
fn a_program_and_an_erase_need_the_latch_and_change_the_content() {
    let mut nor = flash();
    let status = |nor: &mut Nor| command(nor, &[nor::READ_STATUS], 2);
    // No latch: the program is lost.
    command(&mut nor, &[nor::PROGRAM, 0, 0x10, 0, 0x5a], 0);
    assert_eq!(nor.content(0x1000, 1), [0xff]);
    assert_eq!(status(&mut nor), [0, 0]);
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    assert_eq!(status(&mut nor), [nor::STATUS_WEL; 2]);
    command(
        &mut nor,
        &[nor::PROGRAM, 0, 0x10, 0xfe, 0x5a, 0x0f, 0x33],
        0,
    );
    // The address wraps inside the page of 256 bytes.
    assert_eq!(nor.content(0x10fe, 2), [0x5a, 0x0f]);
    assert_eq!(nor.content(0x1000, 1), [0x33]);
    assert_eq!(nor.content(0x1100, 1), [0xff]);
    assert_eq!(status(&mut nor), [0, 0], "the program took the latch");
    // A program clears bits and sets none.
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    command(&mut nor, &[nor::PROGRAM, 0, 0x10, 0xfe, 0xf0], 0);
    assert_eq!(nor.content(0x10fe, 1), [0x50]);
    // An erase of 4 KiB takes its block and no other.
    nor.load(0x2000, &[7]);
    command(&mut nor, &[nor::ERASE_4K, 0, 0x10, 0x80], 0);
    assert_eq!(nor.content(0x10fe, 1), [0x50], "no latch, no erase");
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    command(&mut nor, &[nor::ERASE_4K, 0, 0x10, 0x80], 0);
    assert_eq!(nor.content(0x1000, 0x1000), vec![0xff; 0x1000]);
    assert_eq!(nor.content(0x2000, 1), [7]);
    assert_eq!(status(&mut nor), [0, 0], "the erase took the latch");
    // 64 KiB, 32 KiB and the whole chip.
    nor.load(0x1_0000, &[1]);
    nor.load(0x1_8000, &[2]);
    nor.load(0x2_0000, &[3]);
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    command(&mut nor, &[nor::ERASE_32K, 0x01, 0x80, 0x10], 0);
    assert_eq!(nor.content(0x1_8000, 1), [0xff]);
    assert_eq!(nor.content(0x1_0000, 1), [1]);
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    command(&mut nor, &[nor::ERASE_64K, 0x01, 0x23, 0x45], 0);
    assert_eq!(nor.content(0x1_0000, 1), [0xff]);
    assert_eq!(nor.content(0x2_0000, 1), [3]);
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    command(&mut nor, &[nor::WRITE_DISABLE], 0);
    command(&mut nor, &[nor::ERASE_CHIP], 0);
    assert_eq!(nor.content(0x2_0000, 1), [3], "the latch was cleared");
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    command(&mut nor, &[nor::ERASE_CHIP_2], 0);
    assert_eq!(nor.content(0x2_0000, 1), [0xff]);
    assert_eq!(nor.content(0x2000, 1), [0xff]);
}

#[test]
fn an_unknown_command_is_counted_and_a_snapshot_keeps_the_content() {
    let mut nor = flash();
    assert_eq!(command(&mut nor, &[0xee, 1, 2], 2), [0xff, 0xff]);
    command(&mut nor, &[0xee], 0);
    assert_eq!(nor.unknown(), [(0xee, 2)]);
    assert_eq!(command(&mut nor, &[nor::READ_STATUS_2], 1), [0]);
    command(&mut nor, &[nor::WRITE_STATUS, 0xff], 0);
    nor.load(0xf_f000, &[4, 5, 6]);
    command(&mut nor, &[nor::WRITE_ENABLE], 0);
    let saved = nor.save_state().unwrap();
    let mut other = flash();
    other.restore_state(&saved).unwrap();
    assert_eq!(other.content(0xf_f000, 3), [4, 5, 6]);
    assert_eq!(
        command(&mut other, &[nor::READ_STATUS], 1),
        [nor::STATUS_WEL]
    );
    assert_eq!(other.unknown(), [(0xee, 2)]);
    // A smaller chip does not take the content of a larger one.
    let mut small = Nor::new("apple/spinor", 1 << 16, [0; 3]);
    assert!(small.restore_state(&saved).is_err());
    // A reset of the machine keeps the content and drops the latch.
    other.reset().unwrap();
    assert_eq!(other.content(0xf_f000, 3), [4, 5, 6]);
    assert_eq!(command(&mut other, &[nor::READ_STATUS], 1), [0]);
}

#[test]
fn a_chip_select_by_a_pin_takes_the_place_of_the_pin_register() {
    let (mut spi, target, _) = controller();
    spi.chip_select_by_pin();
    // The register is stored and selects nothing.
    spi.write_register(PIN, 0);
    assert_eq!(spi.read_register(PIN), 0);
    assert_eq!(transfer(&mut spi, &[0x9f], 1), [0xff]);
    assert!(target.lock().seen.is_empty());
    // The pin: low selects, high releases, and a level told twice is
    // told the target once.
    spi.chip_select(false);
    spi.chip_select(false);
    assert_eq!(transfer(&mut spi, &[0x9f], 1), [1]);
    spi.chip_select(true);
    spi.chip_select(true);
    assert_eq!(target.lock().seen, ["select", "9f", "release"]);
    // A reset of the controller leaves the line to the pin controller.
    spi.chip_select(false);
    spi.reset().unwrap();
    assert_eq!(target.lock().seen.len(), 4);
    assert_eq!(transfer(&mut spi, &[], 1), [2]);
}

#[test]
fn the_controller_reads_the_flash_as_a_driver_does() {
    let mut spi = SpiController::new("apple/spi1");
    let mut nor = flash();
    nor.load(0x700, &[0xde, 0xad, 0xbe, 0xef]);
    let nor = Arc::new(Mutex::new(nor));
    spi.attach(nor.clone());
    // The identification: the command, then three bytes back.
    spi.write_register(PIN, 0);
    assert!(transfer(&mut spi, &[u32::from(nor::READ_ID)], 0).is_empty());
    assert_eq!(transfer(&mut spi, &[], 3), [0x11, 0x22, 0x33]);
    spi.write_register(PIN, PIN_CS);
    // A read: the command and the address, then the content, in one
    // selection.
    spi.write_register(PIN, 0);
    transfer(&mut spi, &[u32::from(nor::READ), 0, 0x07, 0], 0);
    assert_eq!(transfer(&mut spi, &[], 4), [0xde, 0xad, 0xbe, 0xef]);
    spi.write_register(PIN, PIN_CS);
    // A program through the controller.
    spi.write_register(PIN, 0);
    transfer(&mut spi, &[u32::from(nor::WRITE_ENABLE)], 0);
    spi.write_register(PIN, PIN_CS);
    spi.write_register(PIN, 0);
    transfer(&mut spi, &[u32::from(nor::PROGRAM), 0, 0x08, 0, 0x42], 0);
    spi.write_register(PIN, PIN_CS);
    assert_eq!(nor.lock().content(0x800, 1), [0x42]);
}
