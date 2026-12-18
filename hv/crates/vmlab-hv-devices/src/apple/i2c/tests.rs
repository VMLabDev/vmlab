//! Unit tests of the I2C controller (P3 of phase asahi) against what
//! Linux's `i2c-pasemi-core.c` and m1n1's `src/i2c.c` put into its FIFOs
//! and read of its status (W4, W2), with a recording target on the bus.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// A target that records what it sees and reads back a counting pattern.
#[derive(Default)]
struct Recorder {
    seen: Vec<String>,
    next: u8,
}

impl I2cTarget for Recorder {
    fn start(&mut self, read: bool) -> bool {
        self.seen
            .push(if read { "start-read" } else { "start-write" }.into());
        true
    }

    fn write(&mut self, byte: u8) {
        self.seen.push(format!("w{byte:02x}"));
    }

    fn read(&mut self) -> u8 {
        self.next += 1;
        self.next
    }

    fn stop(&mut self) {
        self.seen.push("stop".into());
    }
}

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

fn controller() -> (I2cController, Arc<Mutex<Recorder>>, Arc<Line>) {
    let mut i2c = I2cController::new("apple/i2c0");
    let target = Arc::new(Mutex::new(Recorder::default()));
    i2c.attach(0x38, target.clone());
    let line = Arc::new(Line::default());
    i2c.set_irq(line.clone());
    (i2c, target, line)
}

#[test]
fn a_write_and_a_read_with_a_repeated_start_reach_the_target_and_end_with_xen() {
    let (mut i2c, target, _) = controller();
    // Linux's pasemi_i2c_xfer of a register write then a read of three.
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1);
    i2c.write_register(MTXFIFO, 0x1a);
    assert_eq!(i2c.status() & SMSTA_XEN, 0, "no stop yet");
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1 | 1);
    i2c.write_register(MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | 3);
    let status = i2c.read_register(SMSTA);
    assert_eq!(
        status & (SMSTA_XEN | SMSTA_MRNE | SMSTA_MTE),
        SMSTA_XEN | SMSTA_MRNE | SMSTA_MTE
    );
    assert_eq!(status & (SMSTA_MTN | SMSTA_XIP), 0);
    let bytes: Vec<u32> = (0..4).map(|_| i2c.read_register(MRXFIFO)).collect();
    assert_eq!(bytes, [1, 2, 3, MRXFIFO_EMPTY]);
    assert_eq!(
        target.lock().seen,
        ["start-write", "w1a", "start-read", "stop"]
    );
    // The driver clears XEN with a write of it.
    i2c.write_register(SMSTA, SMSTA_XEN);
    assert_eq!(i2c.read_register(SMSTA), SMSTA_MTE);
}

#[test]
fn an_absent_address_is_not_acknowledged_and_its_bytes_go_nowhere() {
    let (mut i2c, target, _) = controller();
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x50 << 1);
    i2c.write_register(MTXFIFO, MTXFIFO_STOP);
    let status = i2c.read_register(SMSTA);
    assert_ne!(status & SMSTA_MTN, 0, "NACK");
    assert_ne!(status & SMSTA_XEN, 0, "the transfer still ends at its stop");
    assert!(target.lock().seen.is_empty());
    // m1n1 clears the status with all ones before its next transfer.
    i2c.write_register(SMSTA, 0xffff_ffff);
    assert_eq!(i2c.read_register(SMSTA), SMSTA_MTE);
}

#[test]
fn the_interrupt_is_a_status_bit_under_the_mask_as_linux_waits_for_it() {
    let (mut i2c, _, line) = controller();
    // pasemi_smb_waitready: the mask is XEN and MTN while it waits.
    i2c.write_register(IMASK, SMSTA_XEN | SMSTA_MTN);
    assert!(!line.0.load(Ordering::SeqCst));
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1);
    i2c.write_register(MTXFIFO, 0x55 | MTXFIFO_STOP);
    assert!(line.0.load(Ordering::SeqCst), "XEN under the mask");
    // pasemi_irq_handler masks it again.
    i2c.write_register(IMASK, 0);
    assert!(!line.0.load(Ordering::SeqCst));
}

#[test]
fn the_control_empties_the_fifos_and_drops_the_transfer_and_keeps_the_rest() {
    let (mut i2c, target, _) = controller();
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1 | 1);
    i2c.write_register(MTXFIFO, MTXFIFO_READ | 2);
    assert_ne!(i2c.status() & SMSTA_MRNE, 0);
    // pasemi_reset: MTR, MRR, UJM and the clock divider.
    i2c.write_register(CTL, CTL_MTR | CTL_MRR | 1 << 8 | 15);
    assert_eq!(i2c.status() & SMSTA_MRNE, 0);
    assert_eq!(i2c.read_register(CTL), 1 << 8 | 15, "the reset bits read 0");
    assert_eq!(target.lock().seen, ["start-read", "stop"]);
    // A data byte without a transfer goes nowhere.
    i2c.write_register(MTXFIFO, 0x12);
    assert_eq!(target.lock().seen.len(), 2);
    assert_eq!(i2c.read_register(REV), 0);
}

#[test]
fn a_snapshot_keeps_the_fifo_and_the_status_and_a_reset_clears_them() {
    let (mut i2c, _, line) = controller();
    i2c.write_register(IMASK, SMSTA_XEN);
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1 | 1);
    i2c.write_register(MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | 2);
    let saved = i2c.save_state().unwrap();
    let (mut other, _, other_line) = controller();
    other.restore_state(&saved).unwrap();
    assert_eq!(other.status(), i2c.status());
    assert!(
        other_line.0.load(Ordering::SeqCst),
        "the line comes back high"
    );
    assert_eq!(other.read_register(MRXFIFO), 1);
    i2c.reset().unwrap();
    assert_eq!(i2c.status(), SMSTA_MTE);
    assert!(!line.0.load(Ordering::SeqCst));
}

#[test]
fn a_read_raises_mrf_at_the_count_of_the_receive_threshold_as_macos_waits_for_it() {
    let (mut i2c, _, line) = controller();
    // The form of the 13.5 kernel's read of a register (card #2768), with
    // numbers of ours, none of them the kernel's: a register's number
    // with a stop, a count into the threshold, the read of that count,
    // and then a mask with MRF and without XEN.
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1);
    i2c.write_register(MTXFIFO, MTXFIFO_STOP | 0x52);
    assert_eq!(i2c.read_register(RXTHRESHOLD), 0, "the reset value");
    i2c.write_register(RXTHRESHOLD, 5 << RXTHRESHOLD_COUNT_SHIFT);
    assert_eq!(i2c.read_register(RXTHRESHOLD), 5 << RXTHRESHOLD_COUNT_SHIFT);
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1 | 1);
    i2c.write_register(MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | 5);
    assert_ne!(i2c.read_register(SMSTA) & SMSTA_MRF, 0);
    assert!(!line.0.load(Ordering::SeqCst));
    i2c.write_register(IMASK, SMSTA_MTN | SMSTA_MRF);
    assert!(line.0.load(Ordering::SeqCst), "MRF under the mask");
    // After the interrupt the kernel reads the count of the receive FIFO
    // and expects the bytes it asked for.
    assert_eq!(i2c.read_register(MCNT), 5 << MCNT_RX_SHIFT);
    // Below the count the bit is clear: the driver takes a byte.
    assert_eq!(i2c.read_register(MRXFIFO), 1);
    assert_eq!(i2c.read_register(MCNT), 4 << MCNT_RX_SHIFT);
    assert_eq!(i2c.read_register(SMSTA) & SMSTA_MRF, 0);
    assert!(!line.0.load(Ordering::SeqCst));

    // A read of fewer bytes than the count does not raise it.
    let (mut i2c, _, _) = controller();
    i2c.write_register(RXTHRESHOLD, 5 << RXTHRESHOLD_COUNT_SHIFT);
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1 | 1);
    i2c.write_register(MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | 4);
    assert_eq!(i2c.read_register(SMSTA) & SMSTA_MRF, 0);

    // Without a count (Linux and m1n1 never write one) the bit is the
    // FIFO's depth: a read of a few bytes leaves it clear.
    let (mut i2c, _, _) = controller();
    i2c.write_register(MTXFIFO, MTXFIFO_START | 0x38 << 1 | 1);
    i2c.write_register(MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | 5);
    assert_eq!(i2c.read_register(SMSTA) & SMSTA_MRF, 0);

    // A snapshot keeps the threshold, and a reset clears it.
    let (mut i2c, _, _) = controller();
    i2c.write_register(RXTHRESHOLD, 4 << RXTHRESHOLD_COUNT_SHIFT);
    let saved = i2c.save_state().unwrap();
    let (mut other, _, _) = controller();
    other.restore_state(&saved).unwrap();
    assert_eq!(
        other.read_register(RXTHRESHOLD),
        4 << RXTHRESHOLD_COUNT_SHIFT
    );
    other.reset().unwrap();
    assert_eq!(other.read_register(RXTHRESHOLD), 0);
}
