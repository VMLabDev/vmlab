//! Unit tests of the M1's serial port (P3 of phase asahi) against what m1n1
//! v1.9.9 does with it: poll `TXBE` and write `UTXH`, poll `RXD` and read
//! `URXH`, wait on `TXE` before a baud change.

use super::*;
use parking_lot::Mutex;
use std::sync::Arc;

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn uart() -> (S5lUart, Sink) {
    let sink = Sink::default();
    (S5lUart::new(SerialOut::new(Box::new(sink.clone()))), sink)
}

fn read(uart: &mut S5lUart, offset: u64) -> u32 {
    let mut data = [0; 4];
    uart.read(offset, &mut data);
    u32::from_le_bytes(data)
}

fn write(uart: &mut S5lUart, offset: u64, value: u32) {
    uart.write(offset, &value.to_le_bytes());
}

#[test]
fn a_byte_written_to_utxh_leaves_at_once_and_the_transmitter_stays_empty() {
    let (mut uart, sink) = uart();
    for byte in b"m1n1\r\n" {
        let status = read(&mut uart, UTRSTAT);
        assert_ne!(status & UTRSTAT_TXBE, 0, "m1n1 waits on TXBE");
        write(&mut uart, UTXH, u32::from(*byte));
    }
    assert_eq!(&*sink.0.lock(), b"m1n1\r\n");
    let status = read(&mut uart, UTRSTAT);
    assert_eq!(
        status & (UTRSTAT_TXBE | UTRSTAT_TXE),
        UTRSTAT_TXBE | UTRSTAT_TXE
    );
    assert_eq!(read(&mut uart, UFSTAT) & 0xf0, 0, "the transmit count is 0");
}

#[test]
fn received_bytes_wait_in_a_fifo_of_sixteen_in_order() {
    let (mut uart, _) = uart();
    assert_eq!(read(&mut uart, UTRSTAT) & UTRSTAT_RXD, 0);
    assert_eq!(read(&mut uart, URXH), 0, "an empty FIFO reads 0");
    let bytes: Vec<u8> = (0..20).collect();
    assert_eq!(uart.receive(&bytes), FIFO_SIZE, "the FIFO takes 16");
    assert_eq!(uart.can_receive(), 0);
    assert_eq!(read(&mut uart, UFSTAT), UFSTAT_RXFULL);
    for expected in 0..16u32 {
        assert_ne!(read(&mut uart, UTRSTAT) & UTRSTAT_RXD, 0);
        assert_eq!(read(&mut uart, URXH), expected);
        assert_eq!(read(&mut uart, UFSTAT), 15 - expected);
    }
    assert_eq!(read(&mut uart, UTRSTAT) & UTRSTAT_RXD, 0);
    assert_eq!(uart.can_receive(), FIFO_SIZE);
}

#[test]
fn the_fifo_reset_bit_empties_the_receive_fifo_and_reads_back_clear() {
    let (mut uart, _) = uart();
    uart.receive(b"abc");
    write(&mut uart, UFCON, 0b111);
    assert_eq!(read(&mut uart, UFCON), 0b001);
    assert_eq!(read(&mut uart, UTRSTAT) & UTRSTAT_RXD, 0);
    assert_eq!(read(&mut uart, UFSTAT), 0);
}

#[test]
fn line_settings_are_stored_and_a_reset_clears_them() {
    let (mut uart, sink) = uart();
    for (offset, value) in [(ULCON, 0x3), (UCON, 0x3205), (UBRDIV, 12), (UFRACVAL, 0xf)] {
        write(&mut uart, offset, value);
        assert_eq!(read(&mut uart, offset), value, "offset {offset:#x}");
    }
    // A byte access reaches the register; an unknown offset reads 0.
    let mut byte = [0u8; 1];
    uart.read(UCON + 1, &mut byte);
    assert_eq!(byte[0], 0x05);
    assert_eq!(read(&mut uart, 0x100), 0);
    uart.receive(b"x");
    uart.reset().unwrap();
    for offset in [ULCON, UCON, UFCON, UBRDIV, UFRACVAL, UFSTAT] {
        assert_eq!(read(&mut uart, offset), 0, "offset {offset:#x}");
    }
    assert_eq!(read(&mut uart, UTRSTAT), UTRSTAT_TXBE | UTRSTAT_TXE);
    assert!(sink.0.lock().is_empty());
}

#[derive(Default)]
struct Line(std::sync::atomic::AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn the_interrupt_follows_linux_s_apple_flow_for_transmit_and_receive() {
    // W4, samsung_tty.c: the transmit interrupt is an edge, so the driver
    // enables it and writes the first bytes itself; the handler clears the
    // status with a write of 1. Received bytes raise the timeout status.
    let (mut uart, sink) = uart();
    let line = Arc::new(Line::default());
    uart.set_irq(line.clone());
    let high = |line: &Line| line.0.load(std::sync::atomic::Ordering::SeqCst);
    write(&mut uart, UTXH, u32::from(b'a'));
    assert!(!high(&line), "no enable bit: no interrupt");
    assert_ne!(read(&mut uart, UTRSTAT) & UTRSTAT_TXTHRESH, 0);
    write(&mut uart, UTRSTAT, UTRSTAT_TXTHRESH);
    write(&mut uart, UCON, UCON_TXTHRESH_ENA);
    assert!(!high(&line));
    write(&mut uart, UTXH, u32::from(b'b'));
    assert!(high(&line), "the FIFO emptied past its threshold");
    write(&mut uart, UTRSTAT, UTRSTAT_TXTHRESH);
    assert!(!high(&line));
    assert_eq!(&*sink.0.lock(), b"ab");

    write(
        &mut uart,
        UCON,
        UCON_RXTO_ENA | UCON_RXTO_LEGACY_ENA | UCON_RXTHRESH_ENA,
    );
    assert_eq!(uart.receive(b"xy"), 2);
    assert!(high(&line));
    // The handler clears the status first, then drains the FIFO.
    write(
        &mut uart,
        UTRSTAT,
        UTRSTAT_RXTO | UTRSTAT_RXTHRESH | UTRSTAT_RXTO_LEGACY,
    );
    assert!(high(&line), "bytes wait: the status stays");
    assert_eq!(read(&mut uart, URXH), u32::from(b'x'));
    assert_eq!(read(&mut uart, URXH), u32::from(b'y'));
    write(&mut uart, UTRSTAT, UTRSTAT_RXTO);
    assert!(!high(&line), "the FIFO is empty");
    uart.reset().unwrap();
    assert!(!high(&line));
}

#[test]
fn a_crossing_is_not_lost_to_a_clear_written_after_a_refill() {
    // W7, OpenBSD's exuart.c: `exuart_start` writes up to sixteen bytes and
    // enables the transmit threshold; `exuart_s5l_intr` reads UTRSTAT,
    // refills the FIFO from the handler, and only then writes back the
    // status it read. On the wire the refill drains after that write, so
    // the next interrupt comes (card Z22).
    let (mut uart, sink) = uart();
    let line = Arc::new(Line::default());
    uart.set_irq(line.clone());
    let high = |line: &Line| line.0.load(std::sync::atomic::Ordering::SeqCst);
    write(
        &mut uart,
        UTRSTAT,
        UTRSTAT_TXTHRESH | UTRSTAT_RXTHRESH | UTRSTAT_RXTO,
    );
    for byte in b"0123456789abcdef" {
        write(&mut uart, UTXH, u32::from(*byte));
    }
    write(&mut uart, UCON, UCON_TXTHRESH_ENA);
    assert!(high(&line));
    // The handler: read, refill, write back what it read.
    let status = read(&mut uart, UTRSTAT);
    for byte in b"ghij" {
        write(&mut uart, UTXH, u32::from(*byte));
    }
    write(&mut uart, UTRSTAT, status);
    assert!(high(&line), "the refill's crossing is still to come");
    // The next interrupt: nothing more to send, so the driver turns the
    // enable off, then writes back the status.
    let status = read(&mut uart, UTRSTAT);
    write(&mut uart, UCON, 0);
    write(&mut uart, UTRSTAT, status);
    assert!(!high(&line));
    assert_eq!(
        read(&mut uart, UTRSTAT) & UTRSTAT_TXTHRESH,
        0,
        "no crossing owed"
    );
    assert_eq!(&*sink.0.lock(), b"0123456789abcdefghij");
}
