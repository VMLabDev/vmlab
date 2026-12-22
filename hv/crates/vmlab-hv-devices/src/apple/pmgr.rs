//! The power manager of the Apple M1 (phase asahi H6, card Z2): tier T2
//! power states, and the CPU start block of tier T1. Two blocks on the
//! T8103: `pmgr` at `0x2_3b70_0000`, whose CPU start block is at +0x54000,
//! and `pmgr_mini` at `0x2_3d28_0000`.
//!
//! Sources: W4, Linux's `pmgr-pwrstate.c` (the fields of a power state
//! register) and the nodes of `t8103.dtsi` and `t8103-pmgr.dtsi` (the two
//! blocks and their 127 states); W1, the Asahi documentation of SMP start
//! as m1n1 implements it; W2, m1n1 v1.9.9 (`src/smp.c`: the offset 0x54000
//! of the CPU start block on the T8103, its system start word at +0x4, the
//! start word of each cluster at +0x8 + 4 * cluster and the stop word at
//! +0x0; `src/pmgr.c`). Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - A power state is one 32-bit register: the driver writes a target
//!   state into bits 3:0 and waits until the actual state in bits 7:4
//!   equals it. The model makes them equal at once. The two "was gated"
//!   flags (bits 8 and 9) read 0. Every other bit is stored.
//! - Asserting RESET on the ANS2 power state register synchronously resets
//!   the attached coprocessor.
//! - Every word of the state range reads `0xff` at power-on: active, as
//!   the boot hands the machine over with its devices on. A driver that
//!   finds a domain off at boot that must stay on warns (Linux's
//!   `apple,always-on`), and none does here.
//! - A domain wired to a device (card GZ4: `ps_gfx` to the GPU) tells it
//!   when its target goes to power gated (0) and when it leaves it, so the
//!   device loses its state as the M1's does.
//! - The SEP gates its own domain at its sleep (card #2962): the actual
//!   state of [`PS_SEP`] is then 0 with the target as it was, until the SEP
//!   wakes ([`PowerManager::set_actual`]).
//! - The CPU start block: a write of the start word of a cluster with bit
//!   `core` set starts that core at its reset address
//!   ([`PowerManager::take_starts`] gives the machine the cores to start).
//!   The system start word and the stop word are stored; a stop of a
//!   running core is no part of this card (the cores of Linux never stop).
//! - Every other word of the block is stored.

use std::collections::HashMap;

use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The power state range of each block (`reg` of the Linux nodes).
pub const PMGR_STATES: u64 = 0x1_4000;
pub const MINI_STATES: u64 = 0x4000;
/// The CPU start block of the T8103, from the base of `pmgr`.
pub const CPU_START: u64 = 0x5_4000;
pub const CPU_START_SIZE: u64 = 0x4000;
/// The size of `pmgr` as the machine maps it: through the CPU start block.
pub const PMGR_SIZE: u64 = CPU_START + CPU_START_SIZE;

/// The fields of a power state register.
pub const PS_TARGET: u32 = 0xf;
pub const PS_ACTUAL: u32 = 0xf0;
pub const PS_WAS_GATED: u32 = 0x300;
pub const PS_ACTIVE: u32 = 0xf;
pub const PS_RESET: u32 = 1 << 31;
/// The target of a power gated domain (`APPLE_PMGR_PS_PWRGATE`).
pub const PS_PWRGATE: u32 = 0;
/// The ANS2 power state register in the T8103 main PMGR.
pub const PS_ANS2: u64 = 0x3f0;

/// The SEP's power state register in the T8103 main PMGR (`ps_sep` of
/// `t8103-pmgr.dtsi`). After its sleep the M1's SEP has the actual state 0
/// there, and sets no other bit (the Linux fork `aurora-silicon/linux`,
/// `drivers/soc/apple/pm_shim.c` at `5c54ae5ad`, measured on a J313).
pub const PS_SEP: u64 = 0xc00;

/// The offsets in the CPU start block.
pub const START_STOP: u64 = 0x0;
pub const START_SYSTEM: u64 = 0x4;
pub const START_CLUSTER: u64 = 0x8;
/// The cores of a cluster of the T8103.
pub const CORES_PER_CLUSTER: usize = 4;
/// The clusters of the T8103: E, then P.
pub const CLUSTERS: usize = 2;

/// One power manager block.
pub struct PowerManager {
    /// The end of the power state range.
    states: u64,
    /// Whether the block has the CPU start block.
    cpu_start: bool,
    words: HashMap<u64, u32>,
    /// The cores that a start word named and the machine did not start
    /// yet, by `cluster * 4 + core`.
    starts: u32,
    ans2_reset: Option<Box<dyn FnMut() -> Result<(), DeviceError> + Send>>,
    /// The devices of the domains wired to one, by the offset of the
    /// domain's register: told `false` when it is gated, `true` when it is
    /// on again.
    power_hooks: Vec<(u64, PowerHook)>,
}

/// What a domain tells its device.
pub type PowerHook = Box<dyn FnMut(bool) + Send>;

impl PowerManager {
    /// `pmgr`, with its CPU start block.
    pub fn pmgr() -> Self {
        Self::new(PMGR_STATES, true)
    }

    /// `pmgr_mini`.
    pub fn mini() -> Self {
        Self::new(MINI_STATES, false)
    }

    fn new(states: u64, cpu_start: bool) -> Self {
        Self {
            states,
            cpu_start,
            words: HashMap::new(),
            starts: 0,
            ans2_reset: None,
            power_hooks: Vec::new(),
        }
    }

    /// Wire the ANS2 reset on the main PMGR.
    pub fn set_ans2_reset(
        &mut self,
        reset: impl FnMut() -> Result<(), DeviceError> + Send + 'static,
    ) {
        self.ans2_reset = Some(Box::new(reset));
    }

    /// Wire the domain whose register is at `offset` to its device.
    pub fn set_power_hook(&mut self, offset: u64, hook: impl FnMut(bool) + Send + 'static) {
        self.power_hooks.push((offset, Box::new(hook)));
    }

    /// A device gates its own domain, or powers it on again: the actual state
    /// of the register at `offset` is 0 or the target, which stays.
    pub fn set_actual(&mut self, offset: u64, on: bool) {
        let value = self.read_register(offset) & !PS_ACTUAL;
        let actual = if on { value & PS_TARGET } else { PS_PWRGATE };
        self.words.insert(offset, value | actual << 4);
    }

    /// The size of the block on the bus.
    pub fn size(&self) -> u64 {
        if self.cpu_start {
            PMGR_SIZE
        } else {
            self.states
        }
    }

    /// The cores to start, as a mask of `cluster * 4 + core`, once each.
    pub fn take_starts(&mut self) -> u32 {
        std::mem::take(&mut self.starts)
    }

    pub fn read_register(&self, offset: u64) -> u32 {
        match self.words.get(&offset) {
            Some(value) => *value,
            None if offset < self.states => PS_ACTIVE << 4 | PS_ACTIVE,
            None => 0,
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        if offset < self.states {
            let target = value & PS_TARGET;
            let asserting_ans2_reset = offset == PS_ANS2
                && value & PS_RESET != 0
                && self.read_register(offset) & PS_RESET == 0;
            let was_gated = self.read_register(offset) & PS_TARGET == PS_PWRGATE;
            let gated = target == PS_PWRGATE;
            self.words
                .insert(offset, (value & !(PS_ACTUAL | PS_WAS_GATED)) | target << 4);
            if asserting_ans2_reset
                && let Some(reset) = &mut self.ans2_reset
                && let Err(err) = reset()
            {
                log::error!("apple/pmgr: ANS2 reset failed: {err}");
            }
            if was_gated != gated {
                for (_, hook) in self.power_hooks.iter_mut().filter(|(at, _)| *at == offset) {
                    hook(!gated);
                }
            }
            return;
        }
        if self.cpu_start && offset >= CPU_START {
            let within = offset - CPU_START;
            let start = START_CLUSTER..START_CLUSTER + 4 * CLUSTERS as u64;
            if start.contains(&within) {
                let cluster = ((within - START_CLUSTER) / 4) as usize;
                let cores = value & ((1 << CORES_PER_CLUSTER) - 1);
                self.starts |= cores << (cluster * CORES_PER_CLUSTER);
            }
        }
        self.words.insert(offset, value);
    }
}

impl BusDevice for PowerManager {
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

impl Resettable for PowerManager {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.words.clear();
        self.starts = 0;
        Ok(())
    }
}

/// The words that were written, and the starts that the machine has not
/// taken (card Z5).
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    words: Vec<(u64, u32)>,
    starts: u32,
}

impl Snapshot for PowerManager {
    fn state_id(&self) -> String {
        if self.cpu_start {
            "apple/pmgr".into()
        } else {
            "apple/pmgr-mini".into()
        }
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut words: Vec<(u64, u32)> = self.words.iter().map(|(k, v)| (*k, *v)).collect();
        words.sort_unstable();
        super::save_json(
            &self.state_id(),
            &Saved {
                words,
                starts: self.starts,
            },
        )
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_json(&self.state_id(), state)?;
        if saved.words.iter().any(|(offset, _)| *offset >= self.size()) {
            return Err(DeviceError::State(format!(
                "{}: a word outside the block",
                self.state_id()
            )));
        }
        self.words = saved.words.into_iter().collect();
        self.starts = saved.starts;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
