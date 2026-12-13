//! The DockChannel UART of the Apple M1 (phase macos-m1, card #1774, DK1
//! to DK6 of `hv/docs/plans/phase-macos-m1/DQ3-DOCKCHANNEL.md`, option
//! DO1): the node `/arm-io/dockchannel-uart` of Apple's tree, which the
//! kernel of macOS 13.5 takes as its serial console, and which m1n1 uses
//! as a second console when the tree names it.
//!
//! Sources (DQ3, "Sources"): DS1, m1n1 v1.9.9 `src/dockchannel_uart.c`
//! (MIT); DS2, m1n1's `proxyclient/m1n1/hw/dockchannel.py`; DS3, the Asahi
//! fork's `drivers/soc/apple/dockchannel.c`; DS4, OpenBSD's `apldc.c`; DS5,
//! the facts of the published XNU serial code. Offsets and bit numbers
//! only, nothing copied. The register codes `DR1` to `DR14` are DQ3's.
//!
//! The node has two `reg` ranges, and the device is placed at both: range
//! 0, the FIFO of channel 0 ([`DockChannelUart`] on the bus), and range 1,
//! its interrupt block ([`Interrupts`] on the bus). What the model does,
//! and why:
//!
//! - Output by polling (DK1). A byte written to the send register (DR4)
//!   goes to the host stream at once, and the send registers of two, three
//!   and four bytes (DR5) send theirs the same way, low byte first. So the
//!   FIFO is always empty, and the free-space count (DR6) reads
//!   [`TX_FREE`], a constant that is not 0 under the mask the published
//!   kernel code uses when the tree has no `dock-wstat-mask` (DU4). A host
//!   stream that fails loses the byte, as a port with no cable.
//! - The thresholds (DR1 and DR2) latch the flags in DR13 (DK6).
//!   The drain period (DR3) is stored without a timer.
//! - Input (DK5) waits in a bounded FIFO. DR7 and DR10 report its level.
//!   DR8 takes one byte and DR9 takes up to four, low byte first.
//! - The far end (DR11), the two pages at `0x8000` and `0xc000`, reads 0
//!   and ignores a write: the kernel reads its receive register once at
//!   the start to drop a byte of its own output, and an empty FIFO has
//!   none.
//! - DR12 gates the shared level line. DR14 stores the error mask and flags.
//! - An access to any byte of a register is an access to the register. An
//!   offset of either range with no register reads 0, ignores a write, and
//!   is logged the first time: that is the access DU3 asks about, which the
//!   running kernel would make if it left the published driver.
//! - Snapshot and reset (DK3, MR4): the stored registers, in one section.

use std::collections::{BTreeSet, VecDeque};
use std::io::Write;
use std::sync::Arc;

use parking_lot::Mutex;

use crate::serial::SerialOut;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of range 0: the configuration and data pages of both ends of
/// channel 0, four 16K pages.
pub const FIFO_SIZE: u64 = 0x1_0000;
/// The size of range 1, as Apple's tree gives it for the M1 (DS6).
pub const IRQ_SIZE: u64 = 0x18;

/// DR1 to DR3, the near end's configuration page.
pub const TX_THRESHOLD: u64 = 0x0000;
pub const RX_THRESHOLD: u64 = 0x0004;
pub const DRAIN_PERIOD: u64 = 0x0008;
/// DR4 and DR5: send one, two, three and four bytes.
pub const DATA_TX8: u64 = 0x4004;
pub const DATA_TX16: u64 = 0x4008;
pub const DATA_TX24: u64 = 0x400c;
pub const DATA_TX32: u64 = 0x4010;
/// DR6: the free space.
pub const DATA_TX_FREE: u64 = 0x4014;
/// DR7 to DR10: the receive side.
pub const RX_STATUS: u64 = 0x4018;
pub const DATA_RX8: u64 = 0x401c;
pub const DATA_RX16: u64 = 0x4020;
pub const DATA_RX24: u64 = 0x4024;
pub const DATA_RX32: u64 = 0x4028;
pub const DATA_RX_COUNT: u64 = 0x402c;
/// DR11: the far end's two pages, from here to the end of range 0.
pub const FAR_END: u64 = 0x8000;

/// DR12 to DR14 in range 1.
pub const IRQ_MASK: u64 = 0x00;
pub const IRQ_FLAGS: u64 = 0x04;
pub const ERR_IRQ_MASK: u64 = 0x08;
pub const ERR_IRQ_FLAGS: u64 = 0x0c;

/// What DR6 reads: the count of bytes that fit. The FIFO never fills, so
/// a constant: the largest count under the published default mask, `0x1ff`
/// (DS5, DU4).
pub const TX_FREE: u32 = 0x1ff;

/// DU4 is open. Use the largest level DR7 can report in seven bits.
pub const RX_DEPTH: usize = 0x7f;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    #[serde(default)]
    rx: VecDeque<u8>,
    tx_threshold: u32,
    rx_threshold: u32,
    drain_period: u32,
    irq_mask: u32,
    #[serde(default)]
    irq_flags: u32,
    err_irq_mask: u32,
    err_irq_flags: u32,
}

/// The DockChannel UART: range 0 on the bus. Range 1 is [`Interrupts`].
pub struct DockChannelUart {
    state: State,
    irq: Option<Arc<dyn IrqLine>>,
    out: SerialOut,
    /// The offsets with no register that were accessed, by range: each is
    /// logged once.
    unknown: BTreeSet<(u8, u64)>,
    /// The registers that were read or written, by range and offset: the
    /// first access of each kind is logged at debug, a trace of what the
    /// guest's driver does.
    seen: BTreeSet<(u8, u64, bool)>,
}

impl DockChannelUart {
    pub fn new(out: SerialOut) -> Self {
        Self {
            state: State::default(),
            irq: None,
            out,
            unknown: BTreeSet::new(),
            seen: BTreeSet::new(),
        }
    }

    /// The first access to an offset with no register: logged by its
    /// range and offset, the place of DU3.
    fn unknown(&mut self, range: u8, offset: u64, write: bool) {
        if self.unknown.insert((range, offset)) {
            log::info!(
                "apple: the guest {} the DockChannel UART at range {range} offset {offset:#x}, \
                 which is none of DR1 to DR14 (DQ3, DU3)",
                if write { "writes" } else { "reads" }
            );
        }
    }

    /// The first read or write of a register.
    fn trace(&mut self, range: u8, offset: u64, write: bool) {
        if self.seen.insert((range, offset, write)) {
            log::debug!(
                "apple: the guest {} the DockChannel UART at range {range} offset {offset:#x} \
                 first",
                if write { "writes" } else { "reads" }
            );
        }
    }

    /// `count` bytes of `value`, low byte first, to the host.
    fn send(&mut self, value: u32, count: usize) {
        let bytes = value.to_le_bytes();
        // A failed host stream loses the bytes, as a port with no cable.
        let _ = self.out.write_all(&bytes[..count]);
        let _ = self.out.flush();
    }

    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.update_irq();
    }

    fn update_irq(&mut self) {
        let s = &mut self.state;
        // DK6 is open on zero thresholds. Treat zero as off for both send and receive.
        // W1C cannot clear a live condition.
        if (1..=TX_FREE).contains(&s.tx_threshold) {
            s.irq_flags |= 1;
        }
        if (1..=s.rx.len() as u32).contains(&s.rx_threshold) {
            s.irq_flags |= 2;
        }
        if let Some(irq) = &self.irq {
            irq.set_level(s.irq_flags & s.irq_mask != 0);
        }
    }

    pub fn can_receive(&self) -> usize {
        RX_DEPTH - self.state.rx.len()
    }

    /// Take only the prefix that fits, leaving the rest with the host.
    pub fn receive(&mut self, bytes: &[u8]) -> usize {
        let count = self.can_receive().min(bytes.len());
        self.state.rx.extend(&bytes[..count]);
        if count != 0 {
            self.update_irq();
        }
        count
    }

    fn read_fifo(&mut self, offset: u64) -> u32 {
        match offset {
            TX_THRESHOLD => self.state.tx_threshold,
            RX_THRESHOLD => self.state.rx_threshold,
            DRAIN_PERIOD => self.state.drain_period,
            DATA_TX_FREE => TX_FREE,
            DATA_TX8..=DATA_TX32 => 0,
            RX_STATUS | DATA_RX_COUNT => self.state.rx.len() as u32,
            DATA_RX8 => {
                // DU5 is open. Count before popping so the last NUL differs from empty.
                let level = self.state.rx.len() as u32;
                level | (u32::from(self.state.rx.pop_front().unwrap_or_default()) << 8)
            }
            DATA_RX16..=DATA_RX32 => {
                let width = 2 + ((offset - DATA_RX16) / 4) as usize;
                let mut bytes = [0; 4];
                for byte in &mut bytes[..width] {
                    *byte = self.state.rx.pop_front().unwrap_or_default();
                }
                u32::from_le_bytes(bytes)
            }
            FAR_END.. => 0,
            _ => {
                self.unknown(0, offset, false);
                0
            }
        }
    }

    fn write_fifo(&mut self, offset: u64, value: u32) {
        match offset {
            TX_THRESHOLD => self.state.tx_threshold = value,
            RX_THRESHOLD => self.state.rx_threshold = value,
            DRAIN_PERIOD => self.state.drain_period = value,
            DATA_TX8 => self.send(value, 1),
            DATA_TX16 => self.send(value, 2),
            DATA_TX24 => self.send(value, 3),
            DATA_TX32 => self.send(value, 4),
            DATA_TX_FREE | RX_STATUS..=DATA_RX_COUNT => {}
            FAR_END.. => {}
            _ => self.unknown(0, offset, true),
        }
        if matches!(offset, TX_THRESHOLD | RX_THRESHOLD) {
            self.update_irq();
        }
    }

    fn read_irq(&mut self, offset: u64) -> u32 {
        match offset {
            IRQ_MASK => self.state.irq_mask,
            IRQ_FLAGS => self.state.irq_flags,
            ERR_IRQ_MASK => self.state.err_irq_mask,
            ERR_IRQ_FLAGS => self.state.err_irq_flags,
            _ => {
                self.unknown(1, offset, false);
                0
            }
        }
    }

    fn write_irq(&mut self, offset: u64, value: u32) {
        match offset {
            IRQ_MASK => self.state.irq_mask = value,
            IRQ_FLAGS => self.state.irq_flags &= !value,
            ERR_IRQ_MASK => self.state.err_irq_mask = value,
            ERR_IRQ_FLAGS => self.state.err_irq_flags = value,
            _ => self.unknown(1, offset, true),
        }
        self.update_irq();
    }
}

/// The register value of an access of `data.len()` bytes.
fn value_of(data: &[u8]) -> u32 {
    let mut value = [0; 4];
    for (value, byte) in value.iter_mut().zip(data) {
        *value = *byte;
    }
    u32::from_le_bytes(value)
}

fn fill(data: &mut [u8], value: u32) {
    for (byte, value) in data
        .iter_mut()
        .zip(value.to_le_bytes().iter().chain(std::iter::repeat(&0)))
    {
        *byte = *value;
    }
}

impl BusDevice for DockChannelUart {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        self.trace(0, offset & !3, false);
        let value = self.read_fifo(offset & !3);
        fill(data, value);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.trace(0, offset & !3, true);
        self.write_fifo(offset & !3, value_of(data));
    }
}

/// Range 1 of the DockChannel UART on the bus: its interrupt block.
pub struct Interrupts(pub Arc<Mutex<DockChannelUart>>);

impl BusDevice for Interrupts {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let mut uart = self.0.lock();
        uart.trace(1, offset & !3, false);
        let value = uart.read_irq(offset & !3);
        fill(data, value);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut uart = self.0.lock();
        uart.trace(1, offset & !3, true);
        uart.write_irq(offset & !3, value_of(data));
    }
}

impl Resettable for DockChannelUart {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        self.update_irq();
        Ok(())
    }
}

/// The stored registers of both ranges. What left the port is gone, as on
/// the wire.
impl Snapshot for DockChannelUart {
    fn state_id(&self) -> String {
        "apple/dockchannel-uart".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.state_id(), &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let restored: State = super::load_json(&self.state_id(), state)?;
        if restored.rx.len() > RX_DEPTH || restored.irq_flags & !3 != 0 {
            return Err(DeviceError::State(format!(
                "{}: invalid FIFO level or interrupt flags",
                self.state_id()
            )));
        }
        self.state = restored;
        self.update_irq();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
