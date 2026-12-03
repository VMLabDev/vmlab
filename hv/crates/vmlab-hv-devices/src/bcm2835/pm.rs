//! The power manager of the BCM2835 family and its watchdog (RS1; DESIGN.md
//! RD2, RF9). Every write carries the password 0x5a in its top byte, and a
//! write without it does nothing. A read gives the stored value without the
//! password.
//!
//! - `RSTC` (0x1c): its field `WRCFG` (bits 4 and 5) set to "full reset"
//!   (0x20) resets the machine when the watchdog runs out.
//! - `RSTS` (0x20): what the firmware reads after a reset. The kernel of
//!   the Pi marks a halt by the partition 63 there, the bits 0x555, before
//!   it resets: then the reset is a power-off (RF9).
//! - `WDOG` (0x24): the time left of the watchdog, in ticks of 1/65536 s,
//!   in its low 20 bits.
//!
//! QEMU's model (RS7) resets at once on a write of `RSTC` with the reset
//! bit and keeps no time. This one counts the watchdog down, as the board
//! does: the kernel's restart sets 10 ticks, and a watchdog that the guest
//! arms and stops feeding resets the machine in its time. Every other
//! register of the block (the power domains that `bcm2835-power` drives)
//! keeps what is written, without the password; their status bits that
//! the driver waits on read as done.

use std::sync::Arc;

use super::PASSWORD;
use crate::pl031::Clock;
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the register block in the device tree.
pub const SIZE: u64 = 0x114;

const RSTC: u64 = 0x1c;
const RSTS: u64 = 0x20;
const WDOG: u64 = 0x24;
const IMAGE: u64 = 0x108;
const GRAFX: u64 = 0x10c;
const PROC: u64 = 0x110;
const POWUP: u32 = 1;
const POWOK: u32 = 1 << 1;
const MEMREP: u32 = 1 << 3;
const MRDONE: u32 = 1 << 4;
const WRCFG_MASK: u32 = 0x30;
const WRCFG_FULL_RESET: u32 = 0x20;
const WDOG_TIME: u32 = 0x000f_ffff;
/// The bits of the halt partition in `RSTS`.
const HALT: u32 = 0x555;
const TICKS_PER_SECOND: u64 = 65_536;

/// What the power manager asks the machine to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    Reset,
    PowerOff,
}

pub struct PowerManager {
    clock: Arc<dyn Clock>,
    registers: [u32; (SIZE / 4) as usize],
    /// The time of the machine at which the watchdog runs out.
    deadline: Option<u64>,
    action: Option<Action>,
}

impl PowerManager {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let mut registers = [0; (SIZE / 4) as usize];
        // What QEMU's `raspi4b` reads at power-on (the oracle's run `pm`):
        // the watchdog off, and the power-on reset flag in `RSTS`.
        registers[(RSTC / 4) as usize] = 0x102;
        registers[(RSTS / 4) as usize] = 0x1000;
        Self {
            clock,
            registers,
            deadline: None,
            action: None,
        }
    }

    /// What the guest asked for since the last call.
    pub fn take_action(&mut self) -> Option<Action> {
        self.tick();
        self.action.take()
    }

    /// Run the watchdog out when its time has come.
    pub fn tick(&mut self) {
        if self
            .deadline
            .is_some_and(|deadline| deadline <= self.clock.now_ns())
        {
            self.deadline = None;
            self.registers[(WDOG / 4) as usize] = 0;
            let halt = self.registers[(RSTS / 4) as usize] & HALT == HALT;
            log::info!(
                "raspi pm: the watchdog ran out: {}",
                if halt { "power-off" } else { "reset" }
            );
            self.action = Some(if halt {
                Action::PowerOff
            } else {
                Action::Reset
            });
        }
    }

    fn arm(&mut self) {
        let rstc = self.registers[(RSTC / 4) as usize];
        if rstc & WRCFG_MASK != WRCFG_FULL_RESET {
            self.deadline = None;
            return;
        }
        let ticks = u64::from(self.registers[(WDOG / 4) as usize] & WDOG_TIME);
        log::debug!("raspi pm: the watchdog runs out in {ticks} ticks");
        self.deadline = Some(self.clock.now_ns() + ticks * 1_000_000_000 / TICKS_PER_SECOND);
        self.tick();
    }

    fn read_register(&mut self, offset: u64) -> u32 {
        self.tick();
        if offset == WDOG
            && let Some(deadline) = self.deadline
        {
            let left = deadline.saturating_sub(self.clock.now_ns());
            return (left * TICKS_PER_SECOND / 1_000_000_000) as u32 & WDOG_TIME;
        }
        let value = self
            .registers
            .get((offset / 4) as usize)
            .copied()
            .unwrap_or(0);
        if matches!(offset, IMAGE | GRAFX | PROC) {
            // The emulated domains power up and finish memory repair immediately.
            (value & !(POWOK | MRDONE)) | (value & (POWUP | MEMREP)) << 1
        } else {
            value
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        if value & 0xff00_0000 != PASSWORD {
            log::debug!("raspi pm: a write of {value:#x} at {offset:#x} lacks the password");
            return;
        }
        let Some(slot) = self.registers.get_mut((offset / 4) as usize) else {
            return;
        };
        *slot = value & 0x00ff_ffff;
        if offset == RSTC || offset == WDOG {
            self.arm();
        }
    }
}

impl BusDevice for PowerManager {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, super::take(offset, data));
    }
}

impl Resettable for PowerManager {
    /// A reset keeps `RSTS`: the firmware reads it after the reset.
    fn reset(&mut self) -> Result<(), DeviceError> {
        let rsts = self.registers[(RSTS / 4) as usize];
        self.registers = [0; (SIZE / 4) as usize];
        self.registers[(RSTC / 4) as usize] = 0x102;
        self.registers[(RSTS / 4) as usize] = rsts;
        self.deadline = None;
        self.action = None;
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIPMW01";

/// The power manager in a snapshot: its registers, when the watchdog runs
/// out in the machine's time, and an action the machine has not taken.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    registers: Vec<u32>,
    deadline: Option<u64>,
    action: Option<Action>,
}

impl Snapshot for PowerManager {
    fn state_id(&self) -> String {
        "raspi/pm".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(
            MAGIC,
            &Saved {
                registers: self.registers.to_vec(),
                deadline: self.deadline,
                action: self.action,
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_state(MAGIC, bytes, "raspi/pm")?;
        self.registers = saved.registers.try_into().map_err(|_| {
            DeviceError::State("raspi/pm: the state has another count of registers".into())
        })?;
        self.deadline = saved.deadline;
        self.action = saved.action;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Default)]
    struct TestClock(AtomicU64);
    impl Clock for TestClock {
        fn now_ns(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn write(pm: &mut PowerManager, offset: u64, value: u32) {
        pm.write(offset, &value.to_le_bytes());
    }

    fn read(pm: &mut PowerManager, offset: u64) -> u32 {
        let mut data = [0; 4];
        pm.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    #[test]
    fn power_and_memory_repair_status_follow_domain_requests() {
        let mut pm = PowerManager::new(Arc::new(TestClock::default()));
        write(&mut pm, IMAGE, PASSWORD | POWUP);
        assert_eq!(read(&mut pm, IMAGE), POWUP | POWOK);
        write(&mut pm, IMAGE, PASSWORD | POWUP | MEMREP);
        assert_eq!(read(&mut pm, IMAGE), POWUP | POWOK | MEMREP | MRDONE);
        write(&mut pm, IMAGE, PASSWORD | POWOK | MRDONE);
        assert_eq!(read(&mut pm, IMAGE), 0);
    }

    #[test]
    fn the_restart_of_the_kernel_resets_after_ten_ticks() {
        let clock = Arc::new(TestClock::default());
        let mut pm = PowerManager::new(clock.clone());
        write(&mut pm, WDOG, PASSWORD | 10);
        write(&mut pm, RSTC, PASSWORD | WRCFG_FULL_RESET);
        assert_eq!(read(&mut pm, RSTC), WRCFG_FULL_RESET);
        assert_eq!(pm.take_action(), None);
        clock.0.store(160_000, Ordering::SeqCst);
        assert_eq!(pm.take_action(), Some(Action::Reset));
        assert_eq!(pm.take_action(), None);
    }

    #[test]
    fn the_halt_partition_makes_the_reset_a_power_off() {
        let clock = Arc::new(TestClock::default());
        let mut pm = PowerManager::new(clock.clone());
        write(&mut pm, RSTS, PASSWORD | HALT);
        write(&mut pm, WDOG, PASSWORD | 10);
        write(&mut pm, RSTC, PASSWORD | WRCFG_FULL_RESET);
        clock.0.store(1_000_000, Ordering::SeqCst);
        assert_eq!(pm.take_action(), Some(Action::PowerOff));
    }

    #[test]
    fn a_write_without_the_password_does_nothing_and_a_fed_watchdog_waits() {
        let clock = Arc::new(TestClock::default());
        let mut pm = PowerManager::new(clock.clone());
        write(&mut pm, WDOG, 10);
        assert_eq!(read(&mut pm, WDOG), 0);
        // 15 seconds, then fed again after 10.
        write(&mut pm, WDOG, PASSWORD | 15 << 16);
        write(&mut pm, RSTC, PASSWORD | WRCFG_FULL_RESET);
        clock.0.store(10_000_000_000, Ordering::SeqCst);
        assert_eq!(read(&mut pm, WDOG), 5 << 16);
        write(&mut pm, WDOG, PASSWORD | 15 << 16);
        write(&mut pm, RSTC, PASSWORD | WRCFG_FULL_RESET);
        clock.0.store(20_000_000_000, Ordering::SeqCst);
        assert_eq!(pm.take_action(), None);
        // Stopped: RSTC without the full reset.
        write(&mut pm, RSTC, PASSWORD | 0x102);
        clock.0.store(90_000_000_000, Ordering::SeqCst);
        assert_eq!(pm.take_action(), None);
    }
}
