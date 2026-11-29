//! The goldfish RTC of the riscv64 `virt` machine (DESIGN.md V2c): the time
//! of day in nanoseconds since 1970, an alarm and its interrupt. It is the
//! guest's `rtc0`.
//!
//! Sources (L12): no text of the device was read, so the registers are
//! pinned by probes of QEMU 11.1.3 (L10,
//! `docs/hwref/riscv-virt-devices-oracle.json`, run `rtc`), as 3d pinned
//! the PL031. What they show:
//!
//! - 0x00 and 0x04 are the low and the high half of the time. A read of
//!   the low half takes the time and keeps its high half, which 0x04 then
//!   reads. A write of either half sets that half of the time now.
//! - 0x08 and 0x0c are the alarm. A write of 0x0c keeps the high half; a
//!   write of 0x08 sets the low half and starts the alarm, which fires at
//!   once when its time has passed. 0x18 reads 1 while an alarm runs, 0x14
//!   stops it.
//! - 0x10 enables the interrupt (bit 0), 0x1c clears a fired alarm. The
//!   line is high while a fired alarm is enabled.
//! - Accesses of 4 bytes; 8 bytes are two of them, narrower ones read zero
//!   and write nothing.
//!
//! The device has no thread. Its owner gives it the time, and calls `tick`
//! when `deadline` is reached.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{restore_json, save_json, set_half, word_read, word_write};
use crate::pl031::Clock;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block in the device tree.
pub const SIZE: u64 = 0x1000;

const TIME_LOW: u64 = 0x00;
const TIME_HIGH: u64 = 0x04;
const ALARM_LOW: u64 = 0x08;
const ALARM_HIGH: u64 = 0x0c;
const IRQ_ENABLED: u64 = 0x10;
const CLEAR_ALARM: u64 = 0x14;
const ALARM_STATUS: u64 = 0x18;
const CLEAR_INTERRUPT: u64 = 0x1c;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    /// The time is this plus the clock.
    offset: u64,
    /// The high half of the time at the last read of the low half.
    latched: u32,
    alarm: u64,
    running: bool,
    enabled: bool,
    fired: bool,
}

pub struct GoldfishRtc {
    state: State,
    clock: Arc<dyn Clock>,
    irq: Arc<dyn IrqLine>,
    level: Option<bool>,
}

impl GoldfishRtc {
    /// A clock that reads `epoch_ns` (nanoseconds since 1970) when `clock`
    /// is at 0.
    pub fn new(epoch_ns: u64, clock: Arc<dyn Clock>, irq: Arc<dyn IrqLine>) -> Self {
        let mut rtc = Self {
            state: State {
                offset: epoch_ns,
                ..State::default()
            },
            clock,
            irq,
            level: None,
        };
        rtc.update_irq();
        rtc
    }

    fn now(&self) -> u64 {
        self.state.offset.wrapping_add(self.clock.now_ns())
    }

    fn set_now(&mut self, time: u64) {
        self.state.offset = time.wrapping_sub(self.clock.now_ns());
    }

    /// Fire the alarm when its time has come, and drive the line.
    pub fn tick(&mut self) {
        if self.state.running && self.now() >= self.state.alarm {
            self.state.running = false;
            self.state.fired = true;
        }
        self.update_irq();
    }

    /// The time of the clock, in nanoseconds, at which `tick` has work.
    pub fn deadline(&self) -> Option<u64> {
        self.state.running.then(|| {
            self.state
                .alarm
                .wrapping_sub(self.state.offset)
                .max(self.clock.now_ns())
        })
    }

    fn update_irq(&mut self) {
        let level = self.state.fired && self.state.enabled;
        if self.level != Some(level) {
            self.level = Some(level);
            self.irq.set_level(level);
        }
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        self.tick();
        match offset {
            TIME_LOW => {
                let now = self.now();
                self.state.latched = (now >> 32) as u32;
                now as u32
            }
            TIME_HIGH => self.state.latched,
            ALARM_LOW => self.state.alarm as u32,
            ALARM_HIGH => (self.state.alarm >> 32) as u32,
            IRQ_ENABLED => u32::from(self.state.enabled),
            ALARM_STATUS => u32::from(self.state.running),
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        self.tick();
        match offset {
            TIME_LOW | TIME_HIGH => {
                let time = set_half(self.now(), offset, value);
                self.set_now(time);
            }
            ALARM_HIGH => self.state.alarm = set_half(self.state.alarm, 4, value),
            ALARM_LOW => {
                self.state.alarm = set_half(self.state.alarm, 0, value);
                self.state.running = true;
            }
            IRQ_ENABLED => self.state.enabled = value & 1 != 0,
            CLEAR_ALARM => self.state.running = false,
            CLEAR_INTERRUPT => self.state.fired = false,
            _ => {}
        }
        self.tick();
    }
}

impl BusDevice for GoldfishRtc {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        word_read(offset, data, |offset| self.read_register(offset));
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        word_write(offset, data, |offset, value| {
            self.write_register(offset, value)
        });
    }
}

impl Resettable for GoldfishRtc {
    /// The time of day survives a reset; the alarm and the interrupt do not.
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State {
            offset: self.state.offset,
            ..State::default()
        };
        self.level = None;
        self.update_irq();
        Ok(())
    }
}

/// The section of the RTC in a snapshot: its layout, version 1.
const SNAPSHOT_MAGIC: &[u8; 5] = b"GFRT\x01";

/// The section key of the RTC.
pub const STATE_ID: &str = "riscv-goldfish-rtc";

/// A snapshot keeps the registers and the offset of the time from the
/// clock of the machine, which a restore puts back first (card C9): the
/// guest reads the time of day of the save, as the PL031 of `virt` does.
impl Snapshot for GoldfishRtc {
    fn state_id(&self) -> String {
        STATE_ID.into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        save_json(SNAPSHOT_MAGIC, &self.state)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        self.state = restore_json(STATE_ID, SNAPSHOT_MAGIC, bytes)?;
        self.level = None;
        self.update_irq();
        Ok(())
    }
}
