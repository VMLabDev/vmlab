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

/// Card #2859: Apple's serial driver of macOS 13.5 opens the agent's port
/// with the legacy receive timeout and the threshold enabled, not `RXTO`
/// (the enables our model's log showed on `uart2`), and reads `URXH` only
/// on their interrupt. Bytes that came before the open time out in the
/// legacy bit once `UCON` enables it, bytes after it do too, the status
/// stays while bytes wait and goes with the last one.
#[test]
fn the_legacy_receive_timeout_serves_a_driver_that_enables_only_it() {
    let (mut uart, _sink) = uart();
    let line = Arc::new(Line::default());
    uart.set_irq(line.clone());
    let high = |line: &Line| line.0.load(std::sync::atomic::Ordering::SeqCst);
    // Bytes before the driver opens the port: no enable, no interrupt.
    assert_eq!(uart.receive(b"h"), 1);
    assert!(!high(&line));
    write(&mut uart, UCON, UCON_RXTO_LEGACY_ENA | UCON_RXTHRESH_ENA);
    assert!(
        high(&line),
        "the byte that waits times out in the legacy bit"
    );
    assert_ne!(read(&mut uart, UTRSTAT) & UTRSTAT_RXTO_LEGACY, 0);
    write(&mut uart, UTRSTAT, UTRSTAT_RXTO_LEGACY | UTRSTAT_RXTHRESH);
    assert!(high(&line), "a byte waits: the status stays");
    assert_eq!(read(&mut uart, URXH), u32::from(b'h'));
    write(&mut uart, UTRSTAT, UTRSTAT_RXTO_LEGACY | UTRSTAT_RXTHRESH);
    assert!(!high(&line), "the FIFO is empty");
    // Bytes after the open.
    assert_eq!(uart.receive(b"ok"), 2);
    assert!(high(&line));
    assert_eq!(
        read(&mut uart, UTRSTAT) & UTRSTAT_RXTO,
        0,
        "not the other bit"
    );
    assert_eq!(read(&mut uart, URXH), u32::from(b'o'));
    assert_eq!(read(&mut uart, URXH), u32::from(b'k'));
    write(&mut uart, UTRSTAT, UTRSTAT_RXTO_LEGACY);
    assert!(!high(&line));
    // With `RXTO` enabled as well, as Linux's driver enables it, the
    // timeout is `RXTO` alone.
    write(&mut uart, UCON, UCON_RXTO_ENA | UCON_RXTO_LEGACY_ENA);
    assert_eq!(uart.receive(b"x"), 1);
    let status = read(&mut uart, UTRSTAT);
    assert_ne!(status & UTRSTAT_RXTO, 0);
    assert_eq!(status & UTRSTAT_RXTO_LEGACY, 0);
}

/// A host end that takes `room` bytes and then refuses with `WouldBlock`
/// until it is given more room, as a socket whose reader has fallen behind.
#[derive(Clone, Default)]
struct Slow {
    taken: Arc<Mutex<Vec<u8>>>,
    room: Arc<Mutex<usize>>,
}

impl Write for Slow {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut room = self.room.lock();
        if *room == 0 {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let count = bytes.len().min(*room);
        *room -= count;
        self.taken.lock().extend_from_slice(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Card #1519, F9 of Z16-REPORT.md: a byte that the host end refuses waits
/// in the transmit FIFO, the status bits say so, and `transmit` sends it
/// later in order. Before, the byte was lost, and the agent's frame with it.
#[test]
fn a_byte_the_host_end_refuses_waits_in_the_transmit_fifo_and_leaves_later() {
    let slow = Slow::default();
    *slow.room.lock() = 2;
    let mut uart = S5lUart::new(SerialOut::new(Box::new(slow.clone())));
    let line = Arc::new(Line::default());
    uart.set_irq(line.clone());
    let high = |line: &Line| line.0.load(std::sync::atomic::Ordering::SeqCst);
    write(&mut uart, UCON, UCON_TXTHRESH_ENA);
    write(&mut uart, UTXH, u32::from(b'a'));
    write(&mut uart, UTXH, u32::from(b'b'));
    // 'b' crossed while the status was set: the first clear raises it again
    // (card Z22), the second leaves it clear.
    write(&mut uart, UTRSTAT, UTRSTAT_TXTHRESH);
    write(&mut uart, UTRSTAT, UTRSTAT_TXTHRESH);
    assert!(!high(&line));
    // The host end is full: the bytes wait, as Linux's `tx_chars` writes
    // them, while `TXFULL` is clear.
    let mut sent = b"ab".to_vec();
    for byte in 0..FIFO_SIZE as u8 {
        assert_eq!(read(&mut uart, UFSTAT) & UFSTAT_TXFULL, 0);
        write(&mut uart, UTXH, u32::from(byte));
        sent.push(byte);
        let status = read(&mut uart, UTRSTAT);
        assert_eq!(status & (UTRSTAT_TXBE | UTRSTAT_TXE), 0, "bytes wait");
        assert_eq!(status & UTRSTAT_TXTHRESH, 0, "the FIFO is not empty");
    }
    assert_eq!(read(&mut uart, UFSTAT) & UFSTAT_TXFULL, UFSTAT_TXFULL);
    assert!(!high(&line), "no interrupt while the FIFO holds bytes");
    uart.transmit();
    assert_eq!(
        read(&mut uart, UFSTAT) & UFSTAT_TXFULL,
        UFSTAT_TXFULL,
        "no room yet"
    );
    *slow.room.lock() = 5;
    uart.transmit();
    assert_eq!(
        read(&mut uart, UFSTAT) >> UFSTAT_TXCOUNT_SHIFT & 0xf,
        FIFO_SIZE as u32 - 5
    );
    assert!(!high(&line));
    *slow.room.lock() = usize::MAX;
    uart.transmit();
    assert_eq!(*slow.taken.lock(), sent, "every byte, in order");
    assert!(high(&line), "the FIFO emptied: the transmit interrupt");
    let status = read(&mut uart, UTRSTAT);
    assert_eq!(
        status & (UTRSTAT_TXBE | UTRSTAT_TXE),
        UTRSTAT_TXBE | UTRSTAT_TXE
    );
    assert_eq!(read(&mut uart, UFSTAT), 0);
}

/// The waiting bytes are part of a snapshot, and the FIFO reset bit drops
/// them.
#[test]
fn the_transmit_fifo_is_saved_restored_and_emptied_by_its_reset_bit() {
    let slow = Slow::default();
    let mut uart = S5lUart::new(SerialOut::new(Box::new(slow.clone())));
    write(&mut uart, UTXH, u32::from(b'z'));
    let state = uart.save_state().unwrap();
    let mut restored = S5lUart::new(SerialOut::new(Box::new(slow.clone())));
    restored.restore_state(&state).unwrap();
    assert_eq!(read(&mut restored, UFSTAT) >> UFSTAT_TXCOUNT_SHIFT & 0xf, 1);
    *slow.room.lock() = usize::MAX;
    restored.transmit();
    assert_eq!(*slow.taken.lock(), b"z");
    *slow.room.lock() = 0;
    write(&mut uart, UFCON, 1 << 2);
    assert_eq!(read(&mut uart, UFSTAT), 0);
    assert_eq!(read(&mut uart, UFCON) & (1 << 2), 0);
}

/// The agent's port on the host socket the machine gives it: a client
/// that reads only now and then gets every byte of a long output, in
/// order. An AF_UNIX stream holds only some hundreds of one-byte writes.
#[test]
fn a_host_socket_reader_that_falls_behind_loses_no_byte() {
    use std::io::Read;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("agent.sock");
    let socket = crate::serial::HostSocket::bind(&path).unwrap();
    let mut uart = S5lUart::named(socket.output(), "apple/uart2");
    let mut client = std::os::unix::net::UnixStream::connect(&path).unwrap();
    client.set_nonblocking(true).unwrap();
    // The machine accepts the client at its next poll of the socket.
    let _ = socket.read(&mut [0; 0]);
    let sent: Vec<u8> = (0..64 * 1024).map(|i| (i % 251) as u8).collect();
    let mut received = Vec::new();
    let mut chunk = [0; 4096];
    let mut next = 0;
    while received.len() < sent.len() {
        // The guest writes as Linux does, until `TXFULL`.
        while next < sent.len() && read(&mut uart, UFSTAT) & UFSTAT_TXFULL == 0 {
            write(&mut uart, UTXH, u32::from(sent[next]));
            next += 1;
        }
        // The reader takes one chunk only when the port is full; then the
        // machine's poll.
        if read(&mut uart, UFSTAT) & UFSTAT_TXFULL != 0 || next == sent.len() {
            match client.read(&mut chunk) {
                Ok(count) => received.extend_from_slice(&chunk[..count]),
                Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock),
            }
        }
        uart.transmit();
    }
    assert_eq!(received, sent);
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
