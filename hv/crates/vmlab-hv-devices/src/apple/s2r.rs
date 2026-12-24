//! The system sleep of the Apple M1 (phase macos-m1, card #3095): the timer
//! of the always-on power manager that powers the chip down with RAM kept
//! ("suspend to RAM"), and the AOP's wake words that say what wakes it.
//!
//! Sources: `aurora-silicon/linux` at `5c54ae5ad`, `drivers/soc/apple/
//! sleep-t8103.h` and the node `sleep-controller@23b700000` of its
//! `t8103.dtsi`: the timer at +0x44000 of `pmgr_mini`, which the sleep
//! writes last; the wake block at `0x2_3d00_4000` with the bit that keeps
//! RAM up at +0x0, five mask words from +0x8 (a set bit masks) and five
//! status words from +0x1c (a write of 1 clears); and the numbers of the
//! sources. Read for facts, nothing copied. That the 13.5 kernel writes the
//! timer last too is a trace of ours (mark TR, stop G600).
//!
//! What the model does:
//!
//! - A write of bit 0 of the timer arms it. The machine takes the CPUs down
//!   when each of them is on its way down (`vmlab-hv-vmm`, `apple.rs`), as
//!   the timer gives the last core time for its last instructions.
//! - A source wakes the machine only when its mask bit is clear. Its status
//!   bit is then set, and the timer is no longer armed.
//! - No part of the chip loses its registers but the cores (mark D): the
//!   guest writes again what it finds changed on a real M1.

use std::sync::Arc;

use parking_lot::Mutex;

use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The timer, from the base of `pmgr_mini`.
pub const TIMER: u64 = 0x4_4000;
/// The size of each of the two blocks on the bus: a page.
pub const SIZE: u64 = 0x4000;

/// The offsets in the wake block.
pub const KEEP_RAM: u64 = 0x0;
pub const MASK: u64 = 0x8;
pub const STATUS: u64 = 0x1c;
/// The mask words, and the status words.
pub const WORDS: usize = 5;

/// The wake sources: `SMC.CPUWakeupAP`, and `ATC0.USBWakeup` of the first
/// type C port, which that of the second follows.
pub const SOURCE_SMC: usize = 76;
/// `NUB.SPMI0Sw3IRQ`: the alarm of the PMIC's clock (card #3105).
pub const SOURCE_ALARM: usize = 54;
pub const SOURCE_USB: usize = 133;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct State {
    armed: bool,
    keep_ram: u32,
    mask: [u32; WORDS],
    status: [u32; WORDS],
}

/// The timer and the wake words of one machine.
#[derive(Default)]
pub struct SystemSleep {
    state: State,
}

impl SystemSleep {
    /// Whether the guest armed the timer: the machine sleeps once its cores
    /// are down, and until [`wake`](Self::wake).
    pub fn armed(&self) -> bool {
        self.state.armed
    }

    /// `source` asks for a wake: whether the guest left it on.
    pub fn wake(&mut self, source: usize) -> bool {
        let (word, bit) = (source / 32, 1 << (source % 32));
        if self.state.mask[word] & bit != 0 {
            return false;
        }
        self.state.status[word] |= bit;
        self.state.armed = false;
        true
    }

    /// End the sleep with no source.
    pub fn disarm(&mut self) {
        self.state.armed = false;
    }

    fn read_word(&self, block: Block, offset: u64) -> u32 {
        match (block, offset) {
            (Block::Wake, KEEP_RAM) => self.state.keep_ram,
            (Block::Wake, _) => match word(offset) {
                Some((false, n)) => self.state.mask[n],
                Some((true, n)) => self.state.status[n],
                None => 0,
            },
            (Block::Timer, _) => 0,
        }
    }

    fn write_word(&mut self, block: Block, offset: u64, value: u32) {
        match (block, offset) {
            (Block::Timer, 0) if value & 1 != 0 => {
                log::info!("apple: the guest arms the sleep of the chip");
                self.state.armed = true;
            }
            (Block::Wake, KEEP_RAM) => self.state.keep_ram = value,
            (Block::Wake, _) => match word(offset) {
                Some((false, n)) => self.state.mask[n] = value,
                Some((true, n)) => self.state.status[n] &= !value,
                None => {}
            },
            (Block::Timer, _) => {}
        }
    }
}

/// The word of the wake block at `offset`: whether it is a status word, and
/// its number.
fn word(offset: u64) -> Option<(bool, usize)> {
    [(false, MASK), (true, STATUS)]
        .into_iter()
        .find_map(|(status, first)| {
            let n = offset.checked_sub(first)? / 4;
            (n < WORDS as u64).then_some((status, n as usize))
        })
}

/// The two blocks on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    Timer,
    Wake,
}

/// One of the blocks, for the bus.
pub struct Region {
    pub sleep: Arc<Mutex<SystemSleep>>,
    pub block: Block,
}

impl BusDevice for Region {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let sleep = self.sleep.lock();
        for (n, byte) in data.iter_mut().enumerate() {
            let at = offset + n as u64;
            *byte = sleep.read_word(self.block, at & !3).to_le_bytes()[(at & 3) as usize];
        }
    }

    /// The registers take whole words, as the guests write them.
    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut sleep = self.sleep.lock();
        for (n, bytes) in data.as_chunks().0.iter().enumerate() {
            let value = u32::from_le_bytes(*bytes);
            sleep.write_word(self.block, offset + 4 * n as u64, value);
        }
    }
}

impl Resettable for SystemSleep {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::default();
        Ok(())
    }
}

impl Snapshot for SystemSleep {
    fn state_id(&self) -> String {
        "apple/s2r".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.state_id(), &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.state = super::load_json(&self.state_id(), state)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(sleep: &Arc<Mutex<SystemSleep>>, block: Block, offset: u64, value: u32) {
        let sleep = sleep.clone();
        Region { sleep, block }.write(offset, &value.to_le_bytes());
    }

    fn read(sleep: &Arc<Mutex<SystemSleep>>, block: Block, offset: u64) -> u32 {
        let mut word = [0xff; 4];
        let sleep = sleep.clone();
        Region { sleep, block }.read(offset, &mut word);
        u32::from_le_bytes(word)
    }

    #[test]
    fn the_timer_arms_and_an_unmasked_source_wakes() {
        let sleep = Arc::new(Mutex::new(SystemSleep::default()));
        write(&sleep, Block::Timer, 0, 0);
        assert!(!sleep.lock().armed());
        write(&sleep, Block::Timer, 0, 1);
        assert!(sleep.lock().armed());
        // The word of the USB sources masked, and then without that of the
        // first port (bit 133 % 32 = 5 of word 4).
        let mask = MASK + 4 * 4;
        write(&sleep, Block::Wake, mask, u32::MAX);
        assert!(!sleep.lock().wake(SOURCE_USB));
        assert!(sleep.lock().armed(), "a masked source wakes nothing");
        write(&sleep, Block::Wake, mask, !(1 << 5));
        assert_eq!(read(&sleep, Block::Wake, mask), !(1 << 5));
        assert!(sleep.lock().wake(SOURCE_USB));
        assert!(!sleep.lock().armed());
        let status = STATUS + 4 * 4;
        assert_eq!(read(&sleep, Block::Wake, status), 1 << 5);
        write(&sleep, Block::Wake, status, 1 << 5);
        assert_eq!(read(&sleep, Block::Wake, status), 0);
    }

    #[test]
    fn a_snapshot_keeps_an_armed_timer_and_a_reset_does_not() {
        let sleep = Arc::new(Mutex::new(SystemSleep::default()));
        write(&sleep, Block::Timer, 0, 1);
        write(&sleep, Block::Wake, MASK, 7);
        let saved = sleep.lock().save_state().unwrap();
        sleep.lock().reset().unwrap();
        assert!(!sleep.lock().armed());
        assert_eq!(read(&sleep, Block::Wake, MASK), 0);
        sleep.lock().restore_state(&saved).unwrap();
        assert!(sleep.lock().armed());
        assert_eq!(read(&sleep, Block::Wake, MASK), 7);
    }
}
