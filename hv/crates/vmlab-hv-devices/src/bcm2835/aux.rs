//! The aux block of the BCM2835 family and its mini UART (RS1, "BCM2835
//! ARM Peripherals", chapter 2; DESIGN.md RD2): the UART that the machine
//! gives the agent (RF6).
//!
//! The block starts with `AUX_IRQ` (0x00, bit 0: the mini UART interrupts)
//! and `AUX_ENABLES` (0x04, bit 0: the mini UART is on, bits 1 and 2: the
//! two SPI masters, which are absent here). The mini UART follows at 0x40
//! with the registers of a 16550 four bytes apart, as the 8250 driver of
//! Linux reaches it: data (and the low byte of the divisor with `DLAB`),
//! `IER` (and the high byte), `IIR`, `LCR`, `MCR`, `LSR`, `MSR`, scratch,
//! then the extra control (0x60), status (0x64) and baud (0x68) registers.
//!
//! A transmitted byte leaves at once, so the transmitter is always empty
//! and idle. The receive FIFO holds 8 bytes. The interrupt is a level: a
//! byte waits with the receive interrupt enabled, or the transmit
//! interrupt is enabled.
//!
//! Where the document and QEMU's model (RS6, RS7) differ this model follows
//! the document: QEMU reads `LCR`, `MCR`, scratch and baud as 0, keeps no
//! divisor and keeps the mini UART enabled whatever `AUX_ENABLES` says. The
//! board keeps those registers, and a mini UART that is not enabled does
//! not answer. The oracle's run reads them at reset only, where both agree.

use std::io::Write;
use std::sync::Arc;

use crate::serial::SerialOut;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the whole aux block.
pub const SIZE: u64 = 0x100;
/// The offset of the mini UART in the block.
pub const MINI_UART: u64 = 0x40;

const FIFO: usize = 8;
const IER_RX: u32 = 1 << 0;
const IER_TX: u32 = 1 << 1;
const LCR_DLAB: u32 = 1 << 7;

pub struct Aux {
    out: SerialOut,
    irq: Arc<dyn IrqLine>,
    enables: u32,
    ier: u32,
    lcr: u32,
    mcr: u32,
    scratch: u32,
    cntl: u32,
    baud: u32,
    fifo: std::collections::VecDeque<u8>,
}

impl Aux {
    pub fn new(out: SerialOut, irq: Arc<dyn IrqLine>) -> Self {
        Self {
            out,
            irq,
            // The firmware of the board turns the mini UART on for the
            // agent (RF6), as `enable_uart=1` does.
            enables: 1,
            ier: 0,
            lcr: 0,
            mcr: 0,
            scratch: 0,
            cntl: 3,
            baud: 0,
            fifo: Default::default(),
        }
    }

    /// The room in the receive FIFO.
    pub fn can_receive(&self) -> usize {
        if self.enabled() {
            FIFO - self.fifo.len()
        } else {
            0
        }
    }

    /// Bytes from the host. Returns how many the FIFO took.
    pub fn receive(&mut self, bytes: &[u8]) -> usize {
        let count = bytes.len().min(self.can_receive());
        self.fifo.extend(&bytes[..count]);
        self.update();
        count
    }

    fn enabled(&self) -> bool {
        self.enables & 1 != 0
    }

    fn pending(&self) -> bool {
        self.enabled()
            && ((self.ier & IER_RX != 0 && !self.fifo.is_empty()) || self.ier & IER_TX != 0)
    }

    fn update(&self) {
        self.irq.set_level(self.pending());
    }

    fn read_uart(&mut self, offset: u64) -> u32 {
        let dlab = self.lcr & LCR_DLAB != 0;
        match offset {
            0x00 if dlab => self.baud & 0xff,
            0x00 => {
                let byte = self.fifo.pop_front().unwrap_or(0);
                self.update();
                u32::from(byte)
            }
            0x04 if dlab => (self.baud >> 8) & 0xff,
            // The FIFO enables read 1, as on QEMU (RS6).
            0x04 => 0xc0 | self.ier,
            0x08 => {
                // FIFOs on, then the source: 2 a byte, 1 the transmitter.
                let source = if self.ier & IER_RX != 0 && !self.fifo.is_empty() {
                    0b100
                } else {
                    0b010
                };
                0xc0 | source | u32::from(!self.pending())
            }
            0x0c => self.lcr,
            0x10 => self.mcr,
            0x14 => 0x60 | u32::from(!self.fifo.is_empty()),
            // No modem lines.
            0x18 => 0,
            0x1c => self.scratch,
            0x20 => self.cntl,
            0x24 => {
                let count = self.fifo.len() as u32;
                0x30e | u32::from(count != 0) | count << 16
            }
            0x28 => self.baud,
            _ => 0,
        }
    }

    fn write_uart(&mut self, offset: u64, value: u32) {
        let dlab = self.lcr & LCR_DLAB != 0;
        match offset {
            0x00 if dlab => self.baud = (self.baud & 0xff00) | (value & 0xff),
            0x00 => {
                let _ = self.out.write_all(&[value as u8]);
                let _ = self.out.flush();
            }
            0x04 if dlab => self.baud = (self.baud & 0xff) | (value & 0xff) << 8,
            0x04 => self.ier = value & (IER_RX | IER_TX),
            0x08 => {
                if value & 0b10 != 0 {
                    self.fifo.clear();
                }
            }
            0x0c => self.lcr = value & 0xff,
            0x10 => self.mcr = value & 0xff,
            0x1c => self.scratch = value & 0xff,
            0x20 => self.cntl = value & 0xff,
            0x28 => self.baud = value & 0xffff,
            _ => {}
        }
        self.update();
    }
}

impl BusDevice for Aux {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let register = offset & !3;
        let value = match register {
            0x00 => u32::from(self.pending()),
            0x04 => self.enables,
            _ if register >= MINI_UART && self.enabled() => self.read_uart(register - MINI_UART),
            _ => 0,
        };
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let register = offset & !3;
        let value = super::take(offset, data);
        match register {
            0x04 => {
                self.enables = value & 7;
                self.update();
            }
            _ if register >= MINI_UART && self.enabled() => {
                self.write_uart(register - MINI_UART, value);
            }
            _ => {}
        }
    }
}

impl Resettable for Aux {
    fn reset(&mut self) -> Result<(), DeviceError> {
        let (out, irq) = (self.out.clone(), self.irq.clone());
        *self = Self::new(out, irq);
        self.update();
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIAUX01";

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    enables: u32,
    ier: u32,
    lcr: u32,
    mcr: u32,
    scratch: u32,
    cntl: u32,
    baud: u32,
    fifo: Vec<u8>,
}

impl Snapshot for Aux {
    fn state_id(&self) -> String {
        "raspi/aux".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(
            MAGIC,
            &Saved {
                enables: self.enables,
                ier: self.ier,
                lcr: self.lcr,
                mcr: self.mcr,
                scratch: self.scratch,
                cntl: self.cntl,
                baud: self.baud,
                fifo: self.fifo.iter().copied().collect(),
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_state(MAGIC, bytes, "raspi/aux")?;
        if saved.fifo.len() > FIFO
            || saved.enables > 7
            || saved.ier & !(IER_RX | IER_TX) != 0
            || saved.lcr > 0xff
            || saved.mcr > 0xff
            || saved.scratch > 0xff
            || saved.cntl > 0xff
            || saved.baud > 0xffff
        {
            return Err(DeviceError::State(
                "raspi/aux: the state is outside what the mini UART holds".into(),
            ));
        }
        self.enables = saved.enables;
        self.ier = saved.ier;
        self.lcr = saved.lcr;
        self.mcr = saved.mcr;
        self.scratch = saved.scratch;
        self.cntl = saved.cntl;
        self.baud = saved.baud;
        self.fifo = saved.fifo.into();
        self.update();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Default)]
    struct Level(AtomicBool);
    impl IrqLine for Level {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }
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

    fn read(aux: &mut Aux, offset: u64) -> u32 {
        let mut data = [0; 4];
        aux.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(aux: &mut Aux, offset: u64, value: u32) {
        aux.write(offset, &value.to_le_bytes());
    }

    #[test]
    fn the_mini_uart_answers_only_when_it_is_enabled() {
        let sink = Sink::default();
        let line = Arc::new(Level::default());
        let mut aux = Aux::new(SerialOut::new(Box::new(sink.clone())), line.clone());
        assert_eq!(read(&mut aux, 0x04), 1);
        write(&mut aux, 0x04, 0);
        write(&mut aux, 0x40, u32::from(b'x'));
        assert!(sink.0.lock().is_empty());
        assert_eq!(aux.receive(b"a"), 0);
        write(&mut aux, 0x04, 1);
        write(&mut aux, 0x40, u32::from(b'x'));
        assert_eq!(*sink.0.lock(), b"x");
        assert_eq!(read(&mut aux, 0x54), 0x60);
        assert_eq!(read(&mut aux, 0x48), 0xc3);
        // A byte with the receive interrupt on.
        write(&mut aux, 0x44, IER_RX);
        assert_eq!(aux.receive(b"hello world"), 8);
        assert!(line.0.load(Ordering::SeqCst));
        assert_eq!(read(&mut aux, 0x00), 1);
        assert_eq!(read(&mut aux, 0x48), 0xc4);
        assert_eq!(read(&mut aux, 0x54), 0x61);
        assert_eq!(read(&mut aux, 0x64), 0x8_030f);
        assert_eq!(read(&mut aux, 0x40), u32::from(b'h'));
        write(&mut aux, 0x48, 0b10);
        assert!(!line.0.load(Ordering::SeqCst));
        assert_eq!(read(&mut aux, 0x48), 0xc3);
        // The divisor behind DLAB, and the stored registers.
        write(&mut aux, 0x4c, 0x83);
        write(&mut aux, 0x40, 0x0e);
        write(&mut aux, 0x44, 0x01);
        write(&mut aux, 0x4c, 0x03);
        assert_eq!(read(&mut aux, 0x68), 0x10e);
        assert_eq!(read(&mut aux, 0x4c), 3);
        write(&mut aux, 0x5c, 0x5a);
        assert_eq!(read(&mut aux, 0x5c), 0x5a);
        assert_eq!(*sink.0.lock(), b"x");
    }
}
