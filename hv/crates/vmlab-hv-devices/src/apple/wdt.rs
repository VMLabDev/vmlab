//! The watchdog of the Apple M1 (phase asahi H7, card Z2): `apple,wdt` in
//! the Linux tree, at `0x2_3d2b_0000` on the T8103, on IRQ 338 of the AIC.
//!
//! Sources: W1, the Asahi page "Watchdog Timer (WDT)": a 32-bit counter at
//! 24 MHz at +0x10, its compare value at +0x14 (120 seconds when the boot
//! hands over), its control at +0x1c, a reboot when the counter reaches
//! the compare value with bit 2 set, and two more sets at +0x0 and +0x20
//! that reboot into recovery; W4, Linux's `apple_wdt.c` (the interrupt
//! enable and status bits of the control, and how it starts, pings, stops
//! and restarts) and the node `watchdog@23d2b0000` of `t8103.dtsi`; W2,
//! m1n1 v1.9.9 (`src/wdt.c`: it disables the second set, and reboots with
//! it). Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - Three sets of three registers: a counter, a compare value and a
//!   control. The counter runs at the 24 MHz of the machine's counter from
//!   the value last written to it, and wraps at 32 bits.
//! - When a counter reaches its compare value and its control has
//!   `RESET_EN` (bit 2), the machine resets ([`Watchdog::poll`] says so).
//!   Recovery mode is no part of this machine: the sets at +0x0 and +0x20
//!   reset it the same way (mark D).
//! - With `IRQ_EN` (bit 0) the same condition sets `IRQ_STATUS` (bit 1),
//!   which a write of 1 clears, and the IRQ line is high while a set has
//!   both. Linux enables neither on the way to its shell.
//! - At power-on and after a reset the second set runs with 120 seconds,
//!   as the boot hands it over: m1n1 disables it (W1).
//! - In the system sleep the counters stand still, while the counter of the
//!   CPUs goes on (card #3118): `drivers/soc/apple/sleep-t8103.h` of
//!   `aurora-silicon/linux` at `5c54ae5ad` sets the second set to 60 seconds
//!   right before the chip goes down, as its guard from there to the wake,
//!   and the alarm of the clock may wake the machine later than that.
//!
//! The counter is read from the machine's clock when the guest reads it
//! and when the machine polls the device each millisecond, so a reset
//! comes at most a poll after the compare value.

use std::sync::Arc;

use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block (`reg` of the Linux node).
pub const SIZE: u64 = 0x4000;
/// The rate of the counter: the 24 MHz reference.
pub const FREQUENCY: u64 = 24_000_000;
/// The compare value of the second set when the boot hands over.
pub const BOOT_TIMEOUT: u32 = 120 * FREQUENCY as u32;

/// The offsets in a set.
pub const COUNT: u64 = 0x0;
pub const ALARM: u64 = 0x4;
pub const CTRL: u64 = 0xc;
/// The sets: the system watchdog is the second.
pub const SETS: [u64; 3] = [0x00, 0x10, 0x20];

pub const CTRL_IRQ_EN: u32 = 1 << 0;
pub const CTRL_IRQ_STATUS: u32 = 1 << 1;
pub const CTRL_RESET_EN: u32 = 1 << 2;

/// The counts of the machine's 24 MHz counter now.
pub type Counter = Arc<dyn Fn() -> u64 + Send + Sync>;

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Set {
    /// The counter's value at `since`.
    count: u32,
    since: u64,
    alarm: u32,
    ctrl: u32,
    /// The machine sleeps: the counter stands at `count`.
    #[serde(default)]
    stopped: bool,
}

impl Set {
    fn count(&self, now: u64) -> u32 {
        if self.stopped {
            return self.count;
        }
        self.count.wrapping_add(now.wrapping_sub(self.since) as u32)
    }

    fn expired(&self, now: u64) -> bool {
        self.count(now) >= self.alarm
    }
}

/// The watchdog of an M1.
pub struct Watchdog {
    sets: [Set; 3],
    counter: Counter,
    irq: Option<Arc<dyn IrqLine>>,
    level: bool,
}

impl Watchdog {
    /// The watchdog, counting at 24 MHz with `counter`.
    pub fn new(counter: Counter) -> Self {
        let mut wdt = Self {
            sets: [Set::default(); 3],
            counter,
            irq: None,
            level: false,
        };
        wdt.power_on();
        wdt
    }

    fn power_on(&mut self) {
        let now = (self.counter)();
        self.sets = [Set {
            since: now,
            ..Set::default()
        }; 3];
        self.sets[1].alarm = BOOT_TIMEOUT;
        self.sets[1].ctrl = CTRL_RESET_EN;
    }

    /// Wire the IRQ line.
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.level = false;
        self.update(false);
    }

    /// The machine goes to sleep or wakes: the counters stand still in
    /// between.
    pub fn set_stopped(&mut self, stopped: bool) {
        let now = (self.counter)();
        for set in &mut self.sets {
            set.count = set.count(now);
            set.since = now;
            set.stopped = stopped;
        }
    }

    /// Check the counters now. `true`: a watchdog bit, and the machine
    /// resets.
    pub fn poll(&mut self) -> bool {
        self.update(true)
    }

    /// Set the interrupt status of each set whose counter reached its
    /// compare value, and drive the line. With `reset`, say whether a set
    /// with `RESET_EN` expired.
    fn update(&mut self, reset: bool) -> bool {
        let now = (self.counter)();
        let mut bite = false;
        for (index, set) in self.sets.iter_mut().enumerate() {
            if set.expired(now) {
                if set.ctrl & CTRL_IRQ_EN != 0 {
                    set.ctrl |= CTRL_IRQ_STATUS;
                }
                if set.ctrl & CTRL_RESET_EN != 0 {
                    if reset {
                        log::debug!(
                            "watchdog set {index} expired at tick {now}: count {}, alarm {}, last count write at {}",
                            set.count(now),
                            set.alarm,
                            set.since
                        );
                    }
                    bite = true;
                }
            }
        }
        let level = self
            .sets
            .iter()
            .any(|set| set.ctrl & (CTRL_IRQ_EN | CTRL_IRQ_STATUS) == CTRL_IRQ_EN | CTRL_IRQ_STATUS);
        if let Some(irq) = &self.irq
            && level != self.level
        {
            self.level = level;
            irq.set_level(level);
        }
        reset && bite
    }

    fn set_of(offset: u64) -> Option<(usize, u64)> {
        let index = SETS.iter().rposition(|base| offset >= *base)?;
        let within = offset - SETS[index];
        (within < 0x10).then_some((index, within))
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        self.update(false);
        let now = (self.counter)();
        match Self::set_of(offset) {
            Some((set, COUNT)) => self.sets[set].count(now),
            Some((set, ALARM)) => self.sets[set].alarm,
            Some((set, CTRL)) => self.sets[set].ctrl,
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        let now = (self.counter)();
        match Self::set_of(offset) {
            Some((set, COUNT)) => {
                self.sets[set].count = value;
                self.sets[set].since = now;
            }
            Some((set, ALARM)) => self.sets[set].alarm = value,
            Some((set, CTRL)) => {
                let set = &mut self.sets[set];
                let status = set.ctrl & CTRL_IRQ_STATUS & !value;
                set.ctrl = (value & (CTRL_IRQ_EN | CTRL_RESET_EN)) | status;
            }
            _ => return,
        }
        log::trace!("watchdog write at tick {now}: {offset:#x} = {value:#x}");
        self.update(false);
    }
}

impl BusDevice for Watchdog {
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

impl Resettable for Watchdog {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.power_on();
        self.update(false);
        Ok(())
    }
}

/// The three sets (card Z5). Each counts from the machine's counter, which
/// a restore puts back before the devices: so the counts and the time left
/// to a bite come back as they were.
impl Snapshot for Watchdog {
    fn state_id(&self) -> String {
        "apple/wdt".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.state_id(), &self.sets)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.sets = super::load_json(&self.state_id(), state)?;
        let level = self
            .sets
            .iter()
            .any(|set| set.ctrl & (CTRL_IRQ_EN | CTRL_IRQ_STATUS) == CTRL_IRQ_EN | CTRL_IRQ_STATUS);
        self.level = !level;
        self.update(false);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
