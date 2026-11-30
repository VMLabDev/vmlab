//! The Arm PL011 UART of the aarch64 `virt` machine.
//!
//! Sources: the PrimeCell UART (PL011) Technical Reference Manual, Arm DDI
//! 0183, chapter 3 (the register summary and descriptions), and what a
//! running QEMU 11.1.3 answers (`docs/hwref/virt-devices-oracle.json`,
//! recorded by `scripts/virt-devices-oracle.py`). Where the manual and QEMU
//! differ this model does what QEMU does, because the guests ran there:
//!
//! - A transmitted byte leaves at once and sets the transmit interrupt. The
//!   transmit FIFO is always empty.
//! - The receive interrupt rises when a byte arrives in an empty FIFO, at
//!   every level of `IFLS`, and falls when a read empties the FIFO. There is
//!   no receive timeout interrupt.
//! - The receive FIFO holds 16 bytes, or one with `LCR_H.FEN` clear. A
//!   change of `FEN` empties it.
//! - The enable bits of `CR` gate nothing. The loopback bit is stored and
//!   does nothing: QEMU loops the data back, and no probe covers it.
//! - A read of `DR` with nothing received gives the byte at the read
//!   position again.
//! - An access to any byte of a register is an access to the register.
//!
//! Break and the line errors are not modelled: the host side has no way to
//! make one.
//!
//! A UART whose host end must not lose a byte holds its transmit FIFO
//! ([`Pl011::hold_transmit`], card RC17: RP1's `uart0`, the agent's port of
//! a Pi 5): a byte that the host end does not take waits in a FIFO of
//! 32 bytes, the depth of the r1p5 that the tree's `arm,primecell-periphid`
//! names, so that the driver writes half a FIFO at each transmit interrupt
//! without looking at `TXFF`; `FR` reports it (`TXFE`, `TXFF`, `BUSY`), the
//! transmit interrupt rises when the FIFO is at or below half full, and
//! [`Pl011::transmit`] drains it as the host end takes bytes. Without it a
//! byte that the host end does not take is lost, as above.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::serial::SerialOut;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block.
pub const SIZE: u64 = 0x1000;

const FIFO_SIZE: usize = 16;
/// The depth of a held transmit FIFO (the r1p5's).
const HELD_FIFO_SIZE: usize = 32;
const SNAPSHOT_MAGIC: &[u8; 5] = b"P011\x01";

const DR: u64 = 0x00;
const RSR: u64 = 0x04;
const FR: u64 = 0x18;
const ILPR: u64 = 0x20;
const IBRD: u64 = 0x24;
const FBRD: u64 = 0x28;
const LCR_H: u64 = 0x2c;
const CR: u64 = 0x30;
const IFLS: u64 = 0x34;
const IMSC: u64 = 0x38;
const RIS: u64 = 0x3c;
const MIS: u64 = 0x40;
const ICR: u64 = 0x44;
const DMACR: u64 = 0x48;
const ID: u64 = 0xfe0;

const FR_BUSY: u32 = 1 << 3;
const FR_RXFE: u32 = 1 << 4;
const FR_TXFF: u32 = 1 << 5;
const FR_RXFF: u32 = 1 << 6;
const FR_TXFE: u32 = 1 << 7;
const LCR_FEN: u32 = 1 << 4;
const INT_RX: u32 = 1 << 4;
const INT_TX: u32 = 1 << 5;

/// UARTPeriphID0 to 3 and UARTPCellID0 to 3.
const IDS: [u8; 8] = [0x11, 0x10, 0x14, 0x00, 0x0d, 0xf0, 0x05, 0xb1];

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    fifo: [u8; FIFO_SIZE],
    read_pos: usize,
    read_count: usize,
    ilpr: u32,
    ibrd: u32,
    fbrd: u32,
    lcr_h: u32,
    cr: u32,
    ifls: u32,
    imsc: u32,
    ris: u32,
    dmacr: u32,
    /// The held transmit FIFO: what the host end has not taken yet.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    held: VecDeque<u8>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            fifo: [0; FIFO_SIZE],
            read_pos: 0,
            read_count: 0,
            ilpr: 0,
            ibrd: 0,
            fbrd: 0,
            lcr_h: 0,
            cr: 0x300,
            ifls: 0x12,
            imsc: 0,
            ris: 0,
            dmacr: 0,
            held: VecDeque::new(),
        }
    }
}

impl State {
    fn depth(&self) -> usize {
        if self.lcr_h & LCR_FEN != 0 {
            FIFO_SIZE
        } else {
            1
        }
    }

    /// The depth of the held transmit FIFO: 32 bytes, or one with
    /// `LCR_H.FEN` clear.
    fn held_depth(&self) -> usize {
        if self.lcr_h & LCR_FEN != 0 {
            HELD_FIFO_SIZE
        } else {
            1
        }
    }

    fn flags(&self) -> u32 {
        let mut flags = if self.held.is_empty() {
            FR_TXFE
        } else {
            FR_BUSY
        };
        if self.held.len() >= self.held_depth() {
            flags |= FR_TXFF;
        }
        if self.read_count == 0 {
            flags |= FR_RXFE;
        }
        if self.read_count == self.depth() {
            flags |= FR_RXFF;
        }
        flags
    }
}

pub struct Pl011 {
    id: String,
    state: State,
    out: SerialOut,
    irq: Arc<dyn IrqLine>,
    level: Option<bool>,
    /// Whether the transmit FIFO holds what the host end does not take.
    hold: bool,
}

impl Pl011 {
    pub fn new(id: impl Into<String>, out: SerialOut, irq: Arc<dyn IrqLine>) -> Self {
        let mut uart = Self {
            id: id.into(),
            state: State::default(),
            out,
            irq,
            level: None,
            hold: false,
        };
        uart.update_irq();
        uart
    }

    /// Hold the transmit FIFO: a byte that the host end does not take
    /// waits for [`Pl011::transmit`] instead of being lost (card RC17).
    pub fn hold_transmit(&mut self) {
        self.hold = true;
    }

    /// Give the host end what the held transmit FIFO has, as far as it
    /// takes it, and raise the transmit interrupt once the FIFO is at or
    /// below half full.
    pub fn transmit(&mut self) {
        if !self.hold {
            return;
        }
        self.drain();
        if self.state.held.len() <= self.state.held_depth() / 2 {
            self.state.ris |= INT_TX;
        }
        self.update_irq();
    }

    fn drain(&mut self) {
        while let Some(&byte) = self.state.held.front() {
            match self.out.write(&[byte]) {
                Ok(0) => break,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    break;
                }
                // A host end that fails must not stop the guest's UART.
                Ok(_) | Err(_) => {
                    self.state.held.pop_front();
                }
            }
        }
    }

    /// How many bytes `receive` takes now.
    pub fn can_receive(&self) -> usize {
        self.state.depth() - self.state.read_count
    }

    /// Bytes from the host for the guest. Returns how many the FIFO took:
    /// the caller keeps the rest and offers it again later.
    pub fn receive(&mut self, bytes: &[u8]) -> usize {
        let count = bytes.len().min(self.can_receive());
        for &byte in &bytes[..count] {
            let depth = self.state.depth();
            let slot = (self.state.read_pos + self.state.read_count) % depth;
            self.state.fifo[slot] = byte;
            self.state.read_count += 1;
            if self.state.read_count == 1 {
                self.state.ris |= INT_RX;
            }
        }
        self.update_irq();
        count
    }

    fn update_irq(&mut self) {
        let level = self.state.ris & self.state.imsc != 0;
        if self.level != Some(level) {
            self.level = Some(level);
            self.irq.set_level(level);
        }
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        let state = &mut self.state;
        match offset {
            DR => {
                let byte = state.fifo[state.read_pos];
                if state.read_count > 0 {
                    state.read_count -= 1;
                    state.read_pos = (state.read_pos + 1) % state.depth();
                }
                if state.read_count == 0 {
                    state.ris &= !INT_RX;
                }
                self.update_irq();
                u32::from(byte)
            }
            RSR => 0,
            FR => state.flags(),
            ILPR => state.ilpr,
            IBRD => state.ibrd,
            FBRD => state.fbrd,
            LCR_H => state.lcr_h,
            CR => state.cr,
            IFLS => state.ifls,
            IMSC => state.imsc,
            RIS => state.ris,
            MIS => state.ris & state.imsc,
            DMACR => state.dmacr,
            ID..=0xffc => u32::from(IDS[((offset - ID) / 4) as usize]),
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        let state = &mut self.state;
        match offset {
            DR if self.hold => {
                // A write to a full FIFO is lost, as on the UART; the
                // driver waits for `TXFF` to clear.
                if state.held.len() < state.held_depth() {
                    state.held.push_back(value as u8);
                }
                self.drain();
                let state = &mut self.state;
                if state.held.len() <= state.held_depth() / 2 {
                    state.ris |= INT_TX;
                } else {
                    state.ris &= !INT_TX;
                }
            }
            DR => {
                // A failed write loses the byte, as a UART with no cable.
                let _ = self.out.write_all(&[value as u8]);
                let _ = self.out.flush();
                state.ris |= INT_TX;
            }
            RSR => {}
            ILPR => state.ilpr = value,
            IBRD => state.ibrd = value & 0xffff,
            FBRD => state.fbrd = value & 0x3f,
            LCR_H => {
                if (state.lcr_h ^ value) & LCR_FEN != 0 {
                    state.read_pos = 0;
                    state.read_count = 0;
                }
                state.lcr_h = value;
            }
            CR => state.cr = value & 0xffff,
            IFLS => state.ifls = value,
            IMSC => state.imsc = value,
            ICR => state.ris &= !value,
            DMACR => state.dmacr = value,
            _ => {}
        }
        self.update_irq();
    }
}

impl BusDevice for Pl011 {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3).to_le_bytes();
        for (byte, value) in data
            .iter_mut()
            .zip(value.iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut value = [0; 4];
        for (value, byte) in value.iter_mut().zip(data) {
            *value = *byte;
        }
        self.write_register(offset & !3, u32::from_le_bytes(value));
    }
}

impl Resettable for Pl011 {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        self.level = None;
        self.update_irq();
        Ok(())
    }
}

impl Snapshot for Pl011 {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut bytes = SNAPSHOT_MAGIC.to_vec();
        bytes.extend(
            serde_json::to_vec(&self.state)
                .map_err(|error| DeviceError::State(error.to_string()))?,
        );
        Ok(bytes)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |what: &str| DeviceError::State(format!("{}: {what}", self.id));
        if bytes.len() > 4096 || !bytes.starts_with(SNAPSHOT_MAGIC) {
            return Err(invalid("invalid PL011 state or version"));
        }
        let state: State = serde_json::from_slice(&bytes[SNAPSHOT_MAGIC.len()..])
            .map_err(|error| invalid(&error.to_string()))?;
        let depth = state.depth();
        if state.read_pos >= depth || state.read_count > depth || state.held.len() > HELD_FIFO_SIZE
        {
            return Err(invalid("the FIFO position is outside the FIFO"));
        }
        self.state = state;
        self.level = None;
        self.update_irq();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use parking_lot::Mutex;

    use super::*;

    /// A host end that takes `room` bytes, then would block.
    struct Host {
        taken: Arc<Mutex<Vec<u8>>>,
        room: Arc<Mutex<usize>>,
    }

    impl Write for Host {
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

    #[derive(Default)]
    struct Line(AtomicBool);

    impl IrqLine for Line {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }

    fn read(uart: &mut Pl011, offset: u64) -> u32 {
        let mut data = [0; 4];
        uart.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(uart: &mut Pl011, offset: u64, value: u32) {
        uart.write(offset, &value.to_le_bytes());
    }

    /// Card RC17: with its transmit FIFO held, a byte that the host end
    /// does not take waits, `FR` says so, the transmit interrupt waits for
    /// the FIFO to drain to half, and nothing is lost; a snapshot keeps
    /// what waits.
    #[test]
    fn a_held_transmit_fifo_loses_no_byte_that_the_host_end_does_not_take() {
        let taken = Arc::new(Mutex::new(Vec::new()));
        let room = Arc::new(Mutex::new(2));
        let line = Arc::new(Line::default());
        let host = Host {
            taken: taken.clone(),
            room: room.clone(),
        };
        let mut uart = Pl011::new("uart0", SerialOut::new(Box::new(host)), line.clone());
        uart.hold_transmit();
        write(&mut uart, LCR_H, LCR_FEN);
        write(&mut uart, IMSC, INT_TX);
        for byte in 0..32u32 {
            assert_eq!(read(&mut uart, FR) & FR_TXFF, 0, "room for byte {byte}");
            write(&mut uart, DR, byte);
        }
        // Two left; thirty wait, the FIFO of 32 is not full.
        assert_eq!(*taken.lock(), [0, 1]);
        let flags = read(&mut uart, FR);
        assert_eq!(flags & (FR_TXFE | FR_BUSY | FR_TXFF), FR_BUSY);
        assert!(!line.0.load(Ordering::SeqCst), "more than half full");
        write(&mut uart, DR, 32);
        write(&mut uart, DR, 33);
        assert_ne!(read(&mut uart, FR) & FR_TXFF, 0);
        // A write to the full FIFO is lost, as on the UART.
        write(&mut uart, DR, 99);
        let saved = uart.save_state().unwrap();
        // The host end takes sixteen: the FIFO is at half, the interrupt
        // rises, and the driver may write half a FIFO without a look at
        // `TXFF`.
        *room.lock() = 16;
        uart.transmit();
        assert!(line.0.load(Ordering::SeqCst));
        assert_eq!(read(&mut uart, FR) & FR_TXFF, 0);
        *room.lock() = usize::MAX;
        uart.transmit();
        assert_eq!(*taken.lock(), (0..34).map(|b| b as u8).collect::<Vec<_>>());
        assert_ne!(read(&mut uart, FR) & FR_TXFE, 0);
        // What waited at the save comes back with the snapshot.
        taken.lock().clear();
        uart.restore_state(&saved).unwrap();
        uart.transmit();
        assert_eq!(*taken.lock(), (2..34).map(|b| b as u8).collect::<Vec<_>>());
    }
}
