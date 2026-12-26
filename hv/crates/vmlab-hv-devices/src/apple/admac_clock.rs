//! The second clock of the audio DMA engine of the Apple M1 (phase macos-m1,
//! card #3335, step B1 of `hv/docs/plans/phase-macos-m1/SOUND.md`): 8 bytes
//! that only read, the low word at `+0x0` and the high word at `+0x4`. No
//! machine of vmlab has it yet: step B3 places it, at the second `reg` range
//! of the node `admac-sio` in the user's own tree. The address is in no
//! code of ours.
//!
//! No public source describes this range. What we know:
//!
//! - The tree of macOS 13.5 names it in three nodes: `aop`,
//!   `admac-aop-audio` and `admac-sio`.
//! - In its clock check the driver of the engine reads the counter of the
//!   engine and then this clock, `+0x4` before `+0x0`, 8 times (measured,
//!   card #3283). It wants a scale of at least 1 between the two. With this
//!   clock the check passes, and while it read 0 it did not (card #3335).
//! - Another reader takes the clock once a second: high, low, high.
//!
//! What is ours, and not measured:
//!
//! - Its rate, that of the counter of the engine ([`admac::FREQUENCY`]).
//! - That a read of the high word holds the low word that belongs to it for
//!   the next read of the low word. Two reads that a carry of the low word
//!   parts, or a late vCPU, then still give one time.
//!
//! [`admac::FREQUENCY`]: super::admac::FREQUENCY

use super::wdt::Counter;
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The size of the range.
pub const SIZE: u64 = 8;
pub const LOW: u64 = 0x0;
pub const HIGH: u64 = 0x4;

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct State {
    /// The low word that belongs to the high word read last.
    held: Option<u32>,
}

/// The clock.
pub struct AdmacClock {
    name: String,
    state: State,
    counter: Counter,
}

impl AdmacClock {
    /// The clock `name` on the machine's 24 MHz `counter`.
    pub fn new(name: impl Into<String>, counter: Counter) -> Self {
        Self {
            name: name.into(),
            state: State::default(),
            counter,
        }
    }

    pub fn read_register(&mut self, offset: u64) -> u32 {
        let now = (self.counter)();
        match offset {
            LOW => self.state.held.take().unwrap_or(now as u32),
            HIGH => {
                self.state.held = Some(now as u32);
                (now >> 32) as u32
            }
            _ => 0,
        }
    }
}

impl BusDevice for AdmacClock {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        if offset == LOW && data.len() == SIZE as usize {
            self.state.held = None;
            data.copy_from_slice(&(self.counter)().to_le_bytes());
            return;
        }
        for (index, bytes) in data.chunks_mut(4).enumerate() {
            let value = self.read_register((offset & !3) + 4 * index as u64);
            bytes.copy_from_slice(&value.to_le_bytes()[..bytes.len()]);
        }
    }

    /// The clock only reads.
    fn write(&mut self, _offset: u64, _data: &[u8]) {}
}

impl Resettable for AdmacClock {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        Ok(())
    }
}

/// The held word. The time itself is that of the machine's counter, which is
/// restored before the devices.
impl Snapshot for AdmacClock {
    fn state_id(&self) -> String {
        self.name.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.name, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.state = super::load_json(&self.name, state)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    /// One count before the low word carries into the high word.
    const EDGE: u64 = 0x3_ffff_ffff;

    fn clock() -> (AdmacClock, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(EDGE));
        let counter = now.clone();
        let counter: Counter = Arc::new(move || counter.load(Ordering::Relaxed));
        (AdmacClock::new("apple/admac-clock", counter), now)
    }

    fn word(clock: &mut AdmacClock, offset: u64) -> u64 {
        let mut data = [0; 4];
        clock.read(offset, &mut data);
        u64::from(u32::from_le_bytes(data))
    }

    #[test]
    fn the_two_halves_are_one_time_across_a_carry() {
        let (mut clock, now) = clock();
        let high = word(&mut clock, HIGH);
        now.store(EDGE + 1, Ordering::Relaxed);
        assert_eq!(high << 32 | word(&mut clock, LOW), EDGE);
        // The held word serves one read: the next one is the time now.
        assert_eq!(word(&mut clock, LOW), 0);
        assert_eq!(
            word(&mut clock, HIGH) << 32 | word(&mut clock, LOW),
            EDGE + 1
        );
    }

    #[test]
    fn one_read_of_eight_bytes_is_the_time_now() {
        let (mut clock, now) = clock();
        word(&mut clock, HIGH);
        now.store(EDGE + 1, Ordering::Relaxed);
        let mut data = [0; SIZE as usize];
        clock.read(LOW, &mut data);
        assert_eq!(u64::from_le_bytes(data), EDGE + 1);
        now.store(EDGE + 2, Ordering::Relaxed);
        assert_eq!(word(&mut clock, LOW), 1);
    }

    /// Saved between the two halves, and the carry comes before the restore.
    #[test]
    fn the_halves_are_one_time_across_a_save_and_a_restore() {
        let (mut clock, _) = clock();
        let high = word(&mut clock, HIGH);
        let saved = clock.save_state().unwrap();

        let (mut restored, now) = self::clock();
        now.store(EDGE + 5, Ordering::Relaxed);
        restored.restore_state(&saved).unwrap();
        assert_eq!(high << 32 | word(&mut restored, LOW), EDGE);
        assert_eq!(
            word(&mut restored, HIGH) << 32 | word(&mut restored, LOW),
            EDGE + 5
        );
        assert!(restored.restore_state(b"no state").is_err());
    }

    #[test]
    fn a_write_changes_nothing_and_a_reset_drops_the_held_word() {
        let (mut clock, now) = clock();
        clock.write(LOW, &[0xff; 8]);
        assert_eq!(word(&mut clock, HIGH), EDGE >> 32);
        clock.reset().unwrap();
        now.store(EDGE + 1, Ordering::Relaxed);
        assert_eq!(word(&mut clock, LOW), 0);
    }
}
