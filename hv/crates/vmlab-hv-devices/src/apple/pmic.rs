//! The PMIC of the Apple M1 on the SPMI bus (phase asahi N14, card Z12):
//! `pmic@f` of `t8103.dtsi`, compatible `apple,sera-pmic` and
//! `apple,spmi-nvmem`, at the bus's slave 0xf. Linux sees its registers as
//! one NVMEM of 64K bytes (`apple-spmi-nvmem.c`) and names cells in it:
//! the boot stage, the boot error count and the panic count, the shutdown
//! flag, and the RTC offset.
//!
//! Sources: W4, the node `pmic@f` of `t8103.dtsi` (the cells and their
//! places), Linux's `apple-spmi-nvmem.c` (16-bit register addresses of one
//! byte each), `macsmc-reboot.c` (what the boot stage and the shutdown flag
//! mean: `0x30` while the kernel runs, `0x00` after a clean shutdown, the
//! flag set for a power-off) and, at v7.3.7, `rtc-macsmc.c` (the RTC: the
//! SMC's key `CLKM`, a 48-bit counter of 32768 Hz, plus the 48-bit offset
//! in this PMIC, is the time in seconds since 1970 shifted left by 15).
//! Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - Every register keeps what is written: the PMIC's registers are
//!   non-volatile, so a reset of the machine keeps them, with one change:
//!   the boot stage of vmlab-hv, which does iBoot's last step (B2), writes
//!   [`BOOT_STAGE_IBOOT_DONE`] into the cell of the boot stage at each
//!   start (mark D: what iBoot writes there before is no fact of an open
//!   text).
//! - The RTC counter ([`Pmic::rtc_counter`], the SMC's `CLKM`) counts the
//!   host's time since [`RTC_EPOCH`] at 32768 Hz, and the RTC offset of a
//!   new machine is that epoch: so the guest's clock is the host's clock.
//!   A guest that sets its clock changes the offset, which a snapshot
//!   keeps, and the counter goes on with the host's time across a
//!   restore. Where the real counter starts and what offset a new machine
//!   has: mark D.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{DeviceError, Resettable, Snapshot};

/// The slave address of the PMIC on the SPMI bus (`reg = <0xf ...>`).
pub const SID: u8 = 0xf;

/// The cells of the Linux node: their register, and their size in bytes.
pub const BOOT_STAGE: u16 = 0x9f01;
pub const BOOT_ERROR_COUNT: u16 = 0x9f02;
pub const PANIC_COUNT: u16 = 0x9f02;
pub const BOOT_ERROR_STAGE: u16 = 0x9f03;
/// The shutdown flag is bit 3 of this register.
pub const SHUTDOWN_FLAG: u16 = 0x9f0f;
pub const SHUTDOWN_FLAG_BIT: u8 = 1 << 3;
pub const FAULT_SHADOW: u16 = 0xa67b;
pub const SOCD: u16 = 0xab00;
pub const PM_SETTING: u16 = 0xd001;
pub const RTC_OFFSET: u16 = 0xd100;
pub const RTC_BYTES: usize = 6;

/// The boot stages of `macsmc-reboot.c`.
pub const BOOT_STAGE_SHUTDOWN: u8 = 0x00;
pub const BOOT_STAGE_IBOOT_DONE: u8 = 0x2f;
pub const BOOT_STAGE_KERNEL_STARTED: u8 = 0x30;

/// The RTC counts at 32768 Hz: a second is 1 << 15.
pub const RTC_SEC_SHIFT: u32 = 15;
/// Where vmlab-hv's RTC counter starts, in seconds since 1970: 2020-09-13
/// 12:26:40 UTC, a round number of the year of the machine (mark D).
pub const RTC_EPOCH: u64 = 1_600_000_000;
const RTC_MASK: u64 = (1 << (8 * RTC_BYTES)) - 1;

/// The host's time since 1970, which the RTC counts.
pub type Clock = Arc<dyn Fn() -> Duration + Send + Sync>;

/// The host's clock.
pub fn host_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
    })
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    /// The registers that are not 0.
    registers: BTreeMap<u16, u8>,
}

/// The PMIC.
pub struct Pmic {
    state: State,
    clock: Clock,
    id: String,
}

impl Pmic {
    /// A PMIC of a new machine on `clock`, with the key `id` for its
    /// snapshot section: the RTC offset makes its RTC the host's clock.
    pub fn new(id: impl Into<String>, clock: Clock) -> Self {
        let mut pmic = Self {
            state: State::default(),
            clock,
            id: id.into(),
        };
        let offset = (RTC_EPOCH << RTC_SEC_SHIFT).to_le_bytes();
        pmic.write(RTC_OFFSET, &offset[..RTC_BYTES]);
        pmic.boot();
        pmic
    }

    /// The register at `address`.
    pub fn register(&self, address: u16) -> u8 {
        self.state
            .registers
            .get(&address)
            .copied()
            .unwrap_or_default()
    }

    /// `len` registers from `address` on.
    pub fn read(&self, address: u16, len: usize) -> Vec<u8> {
        (0..len)
            .map(|n| self.register(address.wrapping_add(n as u16)))
            .collect()
    }

    /// Write `bytes` from `address` on.
    pub fn write(&mut self, address: u16, bytes: &[u8]) {
        for (n, byte) in bytes.iter().enumerate() {
            let at = address.wrapping_add(n as u16);
            if *byte == 0 {
                self.state.registers.remove(&at);
            } else {
                self.state.registers.insert(at, *byte);
            }
        }
    }

    /// The boot stage of vmlab-hv starts the machine.
    fn boot(&mut self) {
        self.write(BOOT_STAGE, &[BOOT_STAGE_IBOOT_DONE]);
    }

    /// Whether the shutdown flag is set: a power-off of the SMC stays off.
    pub fn shutdown_flag(&self) -> bool {
        self.register(SHUTDOWN_FLAG) & SHUTDOWN_FLAG_BIT != 0
    }

    /// The RTC counter, 48 bits at 32768 Hz: the SMC's `CLKM`.
    pub fn rtc_counter(&self) -> u64 {
        let now = (self.clock)();
        let ticks = (u128::from(now.as_secs().wrapping_sub(RTC_EPOCH)) << RTC_SEC_SHIFT)
            + ((u128::from(now.subsec_nanos()) << RTC_SEC_SHIFT) / 1_000_000_000);
        ticks as u64 & RTC_MASK
    }

    /// The RTC offset, 48 bits.
    pub fn rtc_offset(&self) -> u64 {
        let mut bytes = [0u8; 8];
        bytes[..RTC_BYTES].copy_from_slice(&self.read(RTC_OFFSET, RTC_BYTES));
        u64::from_le_bytes(bytes)
    }

    /// The time of the RTC in seconds since 1970, as Linux's
    /// `rtc-macsmc.c` reads it.
    pub fn rtc_seconds(&self) -> i64 {
        let sum = self.rtc_counter().wrapping_add(self.rtc_offset()) & RTC_MASK;
        // Sign-extended from 48 bits.
        ((sum << 16) as i64) >> (16 + RTC_SEC_SHIFT)
    }
}

/// A reset keeps the registers, which are non-volatile, and runs the boot
/// stage again.
impl Resettable for Pmic {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.boot();
        Ok(())
    }
}

impl Snapshot for Pmic {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.state = super::load_json(&self.id, state)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
