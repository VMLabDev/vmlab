//! Unit tests of the DockChannel UART (DK1 to DK3 of DQ3) with made-up
//! bytes, against what m1n1 v1.9.9 (DS1) and the published kernel code
//! (DS5) do with it: poll the free space and write the send register; at
//! the start clear the interrupt block, set the drain period and read the
//! far end's receive register once.

use super::*;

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

/// A sink that takes nothing: a host stream that fails.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("no cable"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("no cable"))
    }
}

fn port() -> (Arc<Mutex<DockChannelUart>>, Interrupts, Sink) {
    let sink = Sink::default();
    let uart = Arc::new(Mutex::new(DockChannelUart::new(SerialOut::new(Box::new(
        sink.clone(),
    )))));
    (uart.clone(), Interrupts(uart), sink)
}

fn read(device: &mut dyn BusDevice, offset: u64) -> u32 {
    let mut data = [0; 4];
    device.read(offset, &mut data);
    u32::from_le_bytes(data)
}

fn write(device: &mut dyn BusDevice, offset: u64, value: u32) {
    device.write(offset, &value.to_le_bytes());
}

#[test]
fn dk1_m1n1_polls_the_free_space_and_each_byte_leaves_at_once() {
    let (uart, _, sink) = port();
    let mut uart = uart.lock();
    for byte in b"made-up console bytes\r\n" {
        let free = read(&mut *uart, DATA_TX_FREE);
        assert_ne!(free, 0, "m1n1 waits while the free space is 0");
        write(&mut *uart, DATA_TX8, u32::from(*byte) | 0xab00);
    }
    assert_eq!(
        &*sink.0.lock(),
        b"made-up console bytes\r\n",
        "only the low byte is sent"
    );
    assert_eq!(
        read(&mut *uart, DATA_TX_FREE),
        TX_FREE,
        "the FIFO stays empty"
    );
}

#[test]
fn dk1_the_free_space_is_not_zero_under_the_published_default_mask() {
    let (uart, _, _) = port();
    assert_ne!(read(&mut *uart.lock(), DATA_TX_FREE) & 0x1ff, 0);
}

#[test]
fn dk1_the_wider_send_registers_send_their_bytes_low_byte_first() {
    let (uart, _, sink) = port();
    let mut uart = uart.lock();
    write(&mut *uart, DATA_TX16, u32::from_le_bytes(*b"ab\xff\xff"));
    write(&mut *uart, DATA_TX24, u32::from_le_bytes(*b"cde\xff"));
    write(&mut *uart, DATA_TX32, u32::from_le_bytes(*b"fghi"));
    write(&mut *uart, DATA_TX8, u32::from(b'j'));
    assert_eq!(&*sink.0.lock(), b"abcdefghij");
}

#[test]
fn dk1_a_byte_write_of_the_send_register_sends_the_byte() {
    let (uart, _, sink) = port();
    uart.lock().write(DATA_TX8, b"x");
    uart.lock().write(DATA_TX8 + 1, b"y");
    assert_eq!(
        &*sink.0.lock(),
        b"xy",
        "any byte of a register is the register"
    );
}

#[test]
fn dk1_the_thresholds_and_the_drain_period_are_stored() {
    let (uart, _, sink) = port();
    let mut uart = uart.lock();
    for (offset, value) in [
        (TX_THRESHOLD, 0x11),
        (RX_THRESHOLD, 0x22),
        (DRAIN_PERIOD, 0x3456),
    ] {
        write(&mut *uart, offset, value);
    }
    assert_eq!(read(&mut *uart, TX_THRESHOLD), 0x11);
    assert_eq!(read(&mut *uart, RX_THRESHOLD), 0x22);
    assert_eq!(read(&mut *uart, DRAIN_PERIOD), 0x3456);
    assert!(
        sink.0.lock().is_empty(),
        "a configuration write sends nothing"
    );
}

#[test]
fn dk1_the_far_end_and_the_receive_side_read_zero() {
    let (uart, _, sink) = port();
    let mut uart = uart.lock();
    // The kernel's start reads the far end's receive register once.
    assert_eq!(read(&mut *uart, 0xc01c), 0);
    write(&mut *uart, 0xc004, u32::from(b'z'));
    for offset in [
        RX_STATUS,
        DATA_RX8,
        0x4020,
        0x4024,
        DATA_RX32,
        DATA_RX_COUNT,
    ] {
        assert_eq!(read(&mut *uart, offset), 0, "{offset:#x}: no byte waits");
    }
    assert_eq!(read(&mut *uart, 0x8000), 0);
    assert_eq!(read(&mut *uart, 0xfffc), 0);
    assert!(
        sink.0.lock().is_empty(),
        "the far end sends nothing to the host"
    );
}

#[test]
fn dk1_an_offset_with_no_register_reads_zero_and_ignores_a_write() {
    let (uart, mut irq, sink) = port();
    {
        let mut uart = uart.lock();
        for offset in [0x000c, 0x4000, 0x4030, 0x7ffc] {
            write(&mut *uart, offset, 0x5a);
            assert_eq!(read(&mut *uart, offset), 0, "{offset:#x}");
        }
        assert_eq!(uart.unknown.len(), 4, "each is logged once");
        assert_eq!(read(&mut *uart, 0x4000), 0);
        assert_eq!(uart.unknown.len(), 4);
    }
    write(&mut irq, 0x10, 1);
    assert_eq!(read(&mut irq, 0x14), 0);
    assert_eq!(uart.lock().unknown.len(), 6);
    assert!(sink.0.lock().is_empty());
}

#[test]
fn dk1_a_failed_host_stream_loses_the_byte_and_the_port_goes_on() {
    let mut uart = DockChannelUart::new(SerialOut::new(Box::new(Broken)));
    write(&mut uart, DATA_TX8, u32::from(b'a'));
    assert_eq!(read(&mut uart, DATA_TX_FREE), TX_FREE);
}

#[test]
fn dk2_the_interrupt_block_keeps_its_masks_and_reads_no_flag() {
    let (_, mut irq, _) = port();
    // The kernel's start clears the mask and the flags of both blocks.
    write(&mut irq, IRQ_MASK, 0);
    write(&mut irq, IRQ_FLAGS, 3);
    write(&mut irq, ERR_IRQ_MASK, 0);
    write(&mut irq, ERR_IRQ_FLAGS, 0);
    assert_eq!(read(&mut irq, IRQ_FLAGS), 0);
    write(&mut irq, IRQ_MASK, 1);
    write(&mut irq, ERR_IRQ_MASK, 0x7);
    write(&mut irq, ERR_IRQ_FLAGS, 0x2);
    assert_eq!(read(&mut irq, IRQ_MASK), 1);
    assert_eq!(read(&mut irq, IRQ_FLAGS), 0, "no condition raises a flag");
    assert_eq!(read(&mut irq, ERR_IRQ_MASK), 0x7);
    assert_eq!(read(&mut irq, ERR_IRQ_FLAGS), 0x2);
}

fn configure(uart: &Arc<Mutex<DockChannelUart>>, irq: &mut Interrupts) {
    let mut device = uart.lock();
    write(&mut *device, TX_THRESHOLD, 0x10);
    write(&mut *device, RX_THRESHOLD, 0x20);
    write(&mut *device, DRAIN_PERIOD, 0x30);
    drop(device);
    write(irq, IRQ_MASK, 0x1);
    write(irq, ERR_IRQ_MASK, 0x2);
    write(irq, ERR_IRQ_FLAGS, 0x3);
}

fn registers(uart: &Arc<Mutex<DockChannelUart>>, irq: &mut Interrupts) -> Vec<u32> {
    let mut values: Vec<u32> = [TX_THRESHOLD, RX_THRESHOLD, DRAIN_PERIOD]
        .iter()
        .map(|offset| read(&mut *uart.lock(), *offset))
        .collect();
    values.extend(
        [IRQ_MASK, IRQ_FLAGS, ERR_IRQ_MASK, ERR_IRQ_FLAGS]
            .iter()
            .map(|offset| read(irq, *offset)),
    );
    values
}

#[test]
fn dk3_a_snapshot_restores_every_stored_register() {
    let (uart, mut irq, _) = port();
    configure(&uart, &mut irq);
    let saved = uart.lock().save_state().unwrap();
    let expected = registers(&uart, &mut irq);
    assert_eq!(expected, [0x10, 0x20, 0x30, 0x1, 1, 0x2, 0x3]);

    let (other, mut other_irq, sink) = port();
    assert_eq!(other.lock().state_id(), "apple/dockchannel-uart");
    other.lock().restore_state(&saved).unwrap();
    assert_eq!(registers(&other, &mut other_irq), expected);
    write(&mut *other.lock(), DATA_TX8, u32::from(b'r'));
    assert_eq!(&*sink.0.lock(), b"r", "the restored port sends");
}

#[test]
fn dk3_a_section_that_is_no_state_of_the_port_is_refused() {
    let (uart, _, _) = port();
    let error = uart.lock().restore_state(b"{\"bogus\": 1}").unwrap_err();
    assert!(
        error.to_string().contains("apple/dockchannel-uart"),
        "{error}"
    );
}

#[test]
fn dk3_a_reset_clears_every_stored_register() {
    let (uart, mut irq, _) = port();
    configure(&uart, &mut irq);
    uart.lock().reset().unwrap();
    assert_eq!(registers(&uart, &mut irq), [0; 7]);
    assert_eq!(read(&mut *uart.lock(), DATA_TX_FREE), TX_FREE);
}

#[test]
fn dk5_reads_in_order_at_each_width_and_distinguishes_nul_from_empty() {
    let (uart, _, _) = port();
    let uart = &mut *uart.lock();
    assert_eq!(uart.receive(b"abcdefghij\0"), 11);
    assert_eq!(read(uart, RX_STATUS), 11);
    assert_eq!(read(uart, DATA_RX8), 0x610b);
    assert_eq!(read(uart, DATA_RX16), 0x6362);
    assert_eq!(read(uart, DATA_RX24), 0x666564);
    assert_eq!(read(uart, DATA_RX32), 0x6a696867);
    assert_eq!(read(uart, DATA_RX_COUNT), 1);
    assert_eq!(read(uart, DATA_RX8), 1);
    assert_eq!(read(uart, DATA_RX8), 0);
    assert_eq!(read(uart, RX_STATUS), 0);
    uart.receive(b"xy");
    assert_eq!(read(uart, DATA_RX32), 0x7978);
}

#[test]
fn dk5_a_full_fifo_survives_restore_and_reset_empties_it() {
    let (uart, _, _) = port();
    let uart = &mut *uart.lock();
    assert_eq!(uart.receive(&[7; RX_DEPTH + 1]), RX_DEPTH);
    assert_eq!(uart.receive(b"x"), 0);
    let saved = uart.save_state().unwrap();
    uart.reset().unwrap();
    assert_eq!(uart.can_receive(), RX_DEPTH);
    uart.restore_state(&saved).unwrap();
    assert_eq!(read(uart, RX_STATUS), 127);
    assert_eq!(read(uart, DATA_RX8), 0x077f);
    assert_eq!(uart.receive(b"xy"), 1);
}

#[derive(Default)]
struct Line(Mutex<bool>);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        *self.0.lock() = high;
    }
}

#[test]
fn dk6_the_mask_gates_each_latched_flag_and_live_conditions_survive_clear() {
    let (uart, mut irq, _) = port();
    let line = Arc::new(Line::default());
    uart.lock().set_irq(line.clone());
    let high = || *line.0.lock();
    write(&mut *uart.lock(), TX_THRESHOLD, TX_FREE + 1);
    write(&mut *uart.lock(), RX_THRESHOLD, 2);
    uart.lock().receive(b"a");
    assert_eq!(read(&mut irq, IRQ_FLAGS), 0);
    write(&mut *uart.lock(), TX_THRESHOLD, TX_FREE);
    assert_eq!(read(&mut irq, IRQ_FLAGS), 1);
    assert!(!high());
    write(&mut irq, IRQ_MASK, 1);
    assert!(high());
    write(&mut irq, IRQ_MASK, 0);
    uart.lock().receive(b"b");
    write(&mut irq, IRQ_FLAGS, 3);
    assert_eq!(read(&mut irq, IRQ_FLAGS), 3);
    assert!(!high());
    write(&mut irq, IRQ_MASK, 2);
    assert!(high());
    read(&mut *uart.lock(), DATA_RX8);
    assert!(high());
    let saved = uart.lock().save_state().unwrap();
    uart.lock().reset().unwrap();
    assert!(!high());
    uart.lock().restore_state(&saved).unwrap();
    assert!(high());
    write(&mut irq, IRQ_FLAGS, 2);
    assert!(!high());
    assert_eq!(read(&mut irq, IRQ_FLAGS), 1);
    write(&mut *uart.lock(), TX_THRESHOLD, TX_FREE + 1);
    write(&mut irq, IRQ_FLAGS, 1);
    assert_eq!(read(&mut irq, IRQ_FLAGS), 0);
}
