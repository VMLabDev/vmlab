//! The system timer of the BCM2835 family (RS1, "BCM2835 ARM Peripherals",
//! chapter 12; DESIGN.md RD2): a free-running 64-bit counter at 1 MHz and
//! four 32-bit compare registers. When the low word of the counter equals a
//! compare register, its match bit in `CS` is set and its interrupt line
//! rises. A write of 1 to a match bit clears it and lowers the line.
//!
//! As QEMU's model (RS7), the counter is the time of the machine in
//! microseconds, and a write of a compare register arms it against the low
//! word as it is at that moment. The machine calls `tick` to fire what is
//! due.

use std::sync::Arc;

use crate::pl031::Clock;
use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block.
pub const SIZE: u64 = 0x1000;

const CS: u64 = 0x00;
const CLO: u64 = 0x04;
const CHI: u64 = 0x08;
const C0: u64 = 0x0c;
const C3: u64 = 0x18;

pub struct SystemTimer {
    clock: Arc<dyn Clock>,
    lines: [Arc<dyn IrqLine>; 4],
    status: u32,
    compare: [u32; 4],
    /// For each compare register, the counter at which it fires, or `None`
    /// when it has fired since its last write.
    due: [Option<u64>; 4],
}

impl SystemTimer {
    pub fn new(clock: Arc<dyn Clock>, lines: [Arc<dyn IrqLine>; 4]) -> Self {
        Self {
            clock,
            lines,
            status: 0,
            compare: [0; 4],
            due: [None; 4],
        }
    }

    fn now_us(&self) -> u64 {
        self.clock.now_ns() / 1_000
    }

    /// Fire every compare register whose time has come.
    pub fn tick(&mut self) {
        let now = self.now_us();
        for index in 0..4 {
            if self.due[index].is_some_and(|due| due <= now) {
                self.due[index] = None;
                self.status |= 1 << index;
                self.lines[index].set_level(true);
            }
        }
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        self.tick();
        match offset {
            CS => self.status,
            CLO => self.now_us() as u32,
            CHI => (self.now_us() >> 32) as u32,
            C0..=C3 => self.compare[((offset - C0) / 4) as usize],
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            CS => {
                self.status &= !value;
                for index in 0..4 {
                    if value & (1 << index) != 0 {
                        self.lines[index].set_level(false);
                    }
                }
            }
            C0..=C3 => {
                let index = ((offset - C0) / 4) as usize;
                self.compare[index] = value;
                let now = self.now_us();
                // The low word reaches the value this many microseconds
                // from now: a value that is the low word now is a whole
                // turn of it away.
                let delay = value.wrapping_sub(now as u32);
                self.due[index] = Some(now + u64::from(delay));
            }
            _ => {}
        }
    }
}

impl BusDevice for SystemTimer {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, super::take(offset, data));
    }
}

impl Resettable for SystemTimer {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.status = 0;
        self.compare = [0; 4];
        self.due = [None; 4];
        for line in &self.lines {
            line.set_level(false);
        }
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPISYT01";

/// The timer in a snapshot. The counter is the machine's clock, which the
/// machine restores before its devices, so the times when the compares are
/// due keep their meaning.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    status: u32,
    compare: [u32; 4],
    due: [Option<u64>; 4],
}

impl Snapshot for SystemTimer {
    fn state_id(&self) -> String {
        "raspi/system-timer".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(
            MAGIC,
            &Saved {
                status: self.status,
                compare: self.compare,
                due: self.due,
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_state(MAGIC, bytes, "raspi/system-timer")?;
        if saved.status > 0xf {
            return Err(DeviceError::State(
                "raspi/system-timer: the status has bits the timer lacks".into(),
            ));
        }
        self.status = saved.status;
        self.compare = saved.compare;
        self.due = saved.due;
        for (index, line) in self.lines.iter().enumerate() {
            line.set_level(self.status & (1 << index) != 0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    #[derive(Default)]
    struct TestClock(AtomicU64);
    impl Clock for TestClock {
        fn now_ns(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    #[derive(Default)]
    struct Level(AtomicBool);
    impl IrqLine for Level {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }

    fn read(timer: &mut SystemTimer, offset: u64) -> u32 {
        let mut data = [0; 4];
        timer.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    #[test]
    fn a_compare_fires_when_the_counter_reaches_it_and_a_write_clears_it() {
        let clock = Arc::new(TestClock::default());
        let lines: [Arc<Level>; 4] = Default::default();
        let mut timer = SystemTimer::new(
            clock.clone(),
            lines.clone().map(|line| line as Arc<dyn IrqLine>),
        );
        clock.0.store(5_000_000, Ordering::SeqCst);
        assert_eq!(read(&mut timer, CLO), 5_000);
        assert_eq!(read(&mut timer, CHI), 0);
        timer.write(C0 + 4, &5_100u32.to_le_bytes());
        clock.0.store(5_099_000, Ordering::SeqCst);
        timer.tick();
        assert_eq!(read(&mut timer, CS), 0);
        clock.0.store(5_100_000, Ordering::SeqCst);
        timer.tick();
        assert_eq!(read(&mut timer, CS), 2);
        assert!(lines[1].0.load(Ordering::SeqCst));
        // It fires once per write.
        timer.write(CS, &2u32.to_le_bytes());
        clock.0.store(9_000_000, Ordering::SeqCst);
        timer.tick();
        assert_eq!(read(&mut timer, CS), 0);
        assert!(!lines[1].0.load(Ordering::SeqCst));
        assert_eq!(read(&mut timer, C0 + 4), 5_100);
    }
}
