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
//!   vmlab-hv keeps no register over its own stop: each start makes a new
//!   PMIC, so a date that a guest set is gone then, and the clock is the
//!   host's again.
//!
//! Card #2755 (phase macos-m1, MC6t) adds the PMU as the tree of macOS
//! names it: `/arm-io/nub-spmi/spmi-pmu`, compatible `pmu,spmi` and
//! `pmu,sera`, `reg` slave 0xf, the same slave. Its `info-` properties
//! name registers, and their values here are values of ours, read on the
//! J293: `info-rtc` ([`RTC_COUNTER`]), `info-rtc_alarm_ctrl`
//! ([`RTC_ALARM_CTRL`]) with `info-rtc_alarm_ctrl_en_mask`
//! ([`RTC_ALARM_ENABLE`]), `info-rtc_alarm_offset` ([`RTC_ALARM`]),
//! `info-rtc_alarm_event` ([`RTC_ALARM_EVENT`]),
//! `info-rtc_irq_mask_offset` ([`RTC_IRQ_MASK`]), `info-pm_setting`
//! ([`PM_SETTING`], the place of the Linux cell), `info-clock_offset` and
//! `info-rtc_scrpad` ([`RTC_OFFSET`] and [`RTC_BYTES`], the place and the
//! size of the Linux cell), `info-leg_scrpad` ([`LEG_SCRPAD`], one below
//! the Linux cell of the boot stage, and m1n1's `hw/pmu.py` clears the
//! error counts at +2 of it, the Linux cell [`PANIC_COUNT`]),
//! `info-scrpad` ([`SCRPAD`]), `info-scrpad_socd` (the Linux cell
//! [`SOCD`]) and `info-fault_log` ([`FAULT_LOG`]). No public text
//! describes the RTC's registers on the bus: Linux reads the counter
//! through the SMC. So what they do here is mark D, and to be checked
//! against a trace of the kernel's driver when it reaches them:
//!
//! - The registers of the counter read the RTC counter, the lowest byte
//!   first: the 6 registers lie between `info-rtc` and
//!   `info-rtc_alarm_offset`. They count in 1/65536 s
//!   ([`Pmic::bus_counter`]), twice as fast as `CLKM`, while the 6 bytes of
//!   the offset stay in the 1/32768 s of `rtc-macsmc.c`. That is measured
//!   on our own guest (card #3109): with the counter of `CLKM` here, the
//!   clock of macOS was the offset plus half of the counter, in each of its
//!   starts. A read of the first register takes the
//!   counter, and a read of another of the 6 gives a byte of the value
//!   last taken, so a driver that reads them from the lowest on, in one
//!   command or byte by byte, gets one value. A write of the counter is
//!   dropped: a guest sets its clock by the offset, which is kept.
//! - The alarm's registers (the control, the 4 bytes of the alarm, the
//!   event, the interrupt mask) keep what is written, but for the event bit
//!   of the control ([`RTC_ALARM_FIRED`]), which a write of 1 clears. The
//!   alarm compares whole seconds of the counter, and wakes a machine that
//!   sleeps ([`Pmic::alarm_fires`], card #3105): `rtc-macsmc.c` of
//!   `aurora-silicon/linux` at `5c54ae5ad` has the unit and the three bits
//!   of the control, and calls the compare a match. So an alarm that the
//!   guest sets in the past does not fire (stop G681: the 13.5 kernel sets
//!   each alarm there while it reads the counter at half its rate, which
//!   card #3109 corrects). In a machine that is awake it sets its event and
//!   is over ([`Pmic::alarm_passes`], card #3118): no slave of the model
//!   triggers a line of the bus, so the guest hears nothing. The driver
//!   writes 1 to the interrupt mask to keep the alarm quiet and 0 to let it
//!   out ([`RTC_IRQ_MASKED`]), so a masked alarm sets its event and wakes
//!   nothing. What the event register holds is in no text.
//! - A register that no text and no property of the tree names
//!   ([`described`]; the 32 registers of the bus's basic forms count as
//!   named and keep what is written) reads 0 and drops a write, as a
//!   register of the controller with no model does, and the slave still
//!   acknowledges. The first read and the first write of each such
//!   register are logged, up to [`LOG_LIMIT`] lines.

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

// The registers that the `info-` properties of `spmi-pmu` name (card
// #2755): values of ours, read on the J293.

/// `info-leg_scrpad`. The tree gives no size: the model takes the 16
/// registers that the Linux cells span (mark D).
pub const LEG_SCRPAD: u16 = 0x9f00;
pub const LEG_SCRPAD_SIZE: u16 = 0x10;
/// `info-scrpad`, with its size. The cells of the fault shadow and of
/// [`SOCD`] are inside it.
pub const SCRPAD: u16 = 0xa000;
pub const SCRPAD_SIZE: u16 = 0x1000;
/// `info-rtc_alarm_ctrl`, and the enable bit of
/// `info-rtc_alarm_ctrl_en_mask`.
pub const RTC_ALARM_CTRL: u16 = 0xd000;
pub const RTC_ALARM_ENABLE: u8 = 0x40;
/// The event of the control (`RTC_CTRL_ALARM_EVENT` of `rtc-macsmc.c`): the
/// alarm fired. A write of 1 clears it.
pub const RTC_ALARM_FIRED: u8 = 0x02;
/// `info-rtc`: the first of the [`RTC_BYTES`] registers of the counter.
pub const RTC_COUNTER: u16 = 0xd002;
/// `info-rtc_alarm_offset`: the alarm, up to the event register.
pub const RTC_ALARM: u16 = 0xd008;
pub const RTC_ALARM_BYTES: usize = 4;
/// `info-rtc_alarm_event`.
pub const RTC_ALARM_EVENT: u16 = 0xd00c;
/// `info-rtc_irq_mask_offset`.
pub const RTC_IRQ_MASK: u16 = 0xd00e;
/// The bit of the interrupt mask that keeps the alarm from waking the
/// machine: `rtc-macsmc.c` writes 1 and 0.
pub const RTC_IRQ_MASKED: u8 = 0x01;
/// How long an alarm still wakes a machine that goes to sleep after its
/// second (mark D). The 13.5 kernel sets the alarm in the last tenth of a
/// second before the chip goes down (card #3118, a trace), and on an M1 an
/// alarm of that moment is a wake that waits.
pub const ALARM_KEPT_SECONDS: u64 = 2;
/// `info-fault_log`, with its size.
pub const FAULT_LOG: u16 = 0xd200;
pub const FAULT_LOG_SIZE: u16 = 4;

/// The registers that the basic forms of the bus address (a register
/// write, a register read, the zero write: 5 bits of address). They keep
/// what is written, as before card #2755: the bus defines them for every
/// slave, and no text says what the PMU has there (mark D).
pub const BASIC_REGISTERS: u16 = 0x20;

/// The most lines that the accesses of registers with no description log.
pub const LOG_LIMIT: usize = 64;

/// Whether a text or a property of the tree names the register at
/// `address`: the cells of the Linux node, the registers and areas of the
/// `info-` properties above, and the [`BASIC_REGISTERS`].
pub fn described(address: u16) -> bool {
    let within = |base: u16, size: u16| (base..base + size).contains(&address);
    within(0, BASIC_REGISTERS)
        || within(LEG_SCRPAD, LEG_SCRPAD_SIZE)
        || within(SCRPAD, SCRPAD_SIZE)
        || within(RTC_ALARM_CTRL, RTC_ALARM_EVENT - RTC_ALARM_CTRL + 1)
        || address == RTC_IRQ_MASK
        || within(RTC_OFFSET, RTC_BYTES as u16)
        || within(FAULT_LOG, FAULT_LOG_SIZE)
}

/// Which of the counter's registers `address` is, if it is one.
fn counter_byte(address: u16) -> Option<usize> {
    let byte = usize::from(address.checked_sub(RTC_COUNTER)?);
    (byte < RTC_BYTES).then_some(byte)
}

/// The boot stages of `macsmc-reboot.c`.
pub const BOOT_STAGE_SHUTDOWN: u8 = 0x00;
pub const BOOT_STAGE_IBOOT_DONE: u8 = 0x2f;
pub const BOOT_STAGE_KERNEL_STARTED: u8 = 0x30;

/// The RTC counts at 32768 Hz: a second is 1 << 15.
pub const RTC_SEC_SHIFT: u32 = 15;
/// The counter's registers on the bus count at 65536 Hz (card #3109).
pub const BUS_SEC_SHIFT: u32 = 16;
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
    /// The first second of the counter that the alarm can match (card
    /// #3105): the one in which the guest last wrote the alarm or turned it
    /// on, and after a match the one behind it.
    #[serde(default)]
    alarm_set: u64,
}

/// The PMIC.
pub struct Pmic {
    state: State,
    clock: Clock,
    id: String,
    /// The counter as the last read from its first register took it.
    latched: Option<u64>,
    /// The registers with no description whose first read or write was
    /// logged.
    logged: std::collections::BTreeSet<(u16, bool)>,
}

impl Pmic {
    /// A PMIC of a new machine on `clock`, with the key `id` for its
    /// snapshot section: the RTC offset makes its RTC the host's clock.
    pub fn new(id: impl Into<String>, clock: Clock) -> Self {
        let mut pmic = Self {
            state: State::default(),
            clock,
            id: id.into(),
            latched: None,
            logged: Default::default(),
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

    /// The first accesses of registers with no description are logged, up
    /// to [`LOG_LIMIT`] lines.
    fn undescribed(&mut self, address: u16, write: bool) {
        if self.logged.len() < LOG_LIMIT && self.logged.insert((address, write)) {
            log::info!(
                "{}: the guest {} the register {address:#x}, which no text describes: it \
                 reads 0 and a write is dropped{}",
                self.id,
                if write { "writes" } else { "reads" },
                if self.logged.len() == LOG_LIMIT {
                    ". Further registers are not logged"
                } else {
                    ""
                }
            );
        }
    }

    /// A read of `len` registers from `address` on by a command of the
    /// bus: the counter's registers give the RTC counter, a register with
    /// a description what it holds, and any other 0.
    pub fn bus_read(&mut self, address: u16, len: usize) -> Vec<u8> {
        (0..len)
            .map(|n| {
                let at = address.wrapping_add(n as u16);
                if let Some(byte) = counter_byte(at) {
                    // A read of the first register, or one with nothing
                    // latched, takes the counter.
                    let counter = match self.latched {
                        Some(counter) if byte != 0 => counter,
                        _ => self.bus_counter(),
                    };
                    self.latched = Some(counter);
                    counter.to_le_bytes()[byte]
                } else if described(at) {
                    self.register(at)
                } else {
                    self.undescribed(at, false);
                    0
                }
            })
            .collect()
    }

    /// A write of `bytes` from `address` on by a command of the bus: a
    /// register with a description keeps its byte, the counter's registers
    /// and any other drop it.
    pub fn bus_write(&mut self, address: u16, bytes: &[u8]) {
        for (n, byte) in bytes.iter().enumerate() {
            let at = address.wrapping_add(n as u16);
            let turned_on =
                at == RTC_ALARM_CTRL && byte & !self.register(at) & RTC_ALARM_ENABLE != 0;
            if turned_on || (RTC_ALARM..RTC_ALARM_EVENT).contains(&at) {
                self.state.alarm_set = self.rtc_counter() >> RTC_SEC_SHIFT;
            }
            if counter_byte(at).is_some() {
                if self.logged.insert((at, true)) {
                    log::info!(
                        "{}: the guest writes the RTC counter's register {at:#x}: the write \
                         is dropped, the clock is set by the offset",
                        self.id
                    );
                }
            } else if at == RTC_ALARM_CTRL {
                let fired = self.register(at) & !byte & RTC_ALARM_FIRED;
                self.write(at, &[byte & !RTC_ALARM_FIRED | fired]);
            } else if described(at) {
                self.write(at, &[*byte]);
            } else {
                self.undescribed(at, true);
            }
        }
    }

    /// The alarm, as the guest left it: whether its enable bit is set, and
    /// the bytes of the alarm register.
    pub fn rtc_alarm(&self) -> (bool, [u8; RTC_ALARM_BYTES]) {
        let mut alarm = [0; RTC_ALARM_BYTES];
        alarm.copy_from_slice(&self.read(RTC_ALARM, RTC_ALARM_BYTES));
        (self.register(RTC_ALARM_CTRL) & RTC_ALARM_ENABLE != 0, alarm)
    }

    /// Whether the alarm fires now, in a machine that sleeps (card #3105): it
    /// is on and its second has come since the guest set it, and the guest
    /// did not mask it.
    pub fn alarm_fires(&mut self) -> bool {
        self.alarm_comes(0) && self.register(RTC_IRQ_MASK) & RTC_IRQ_MASKED == 0
    }

    /// The machine is awake: an alarm whose second is over by
    /// [`ALARM_KEPT_SECONDS`] wakes no later sleep (card #3118).
    pub fn alarm_passes(&mut self) {
        self.alarm_comes(ALARM_KEPT_SECONDS);
    }

    /// Whether the alarm is on and its second came since the guest set it,
    /// `late` seconds ago or longer. It then has its event, and comes no more
    /// until the guest sets it again. An event that is not cleared holds no
    /// later alarm back: the 13.5 kernel sets the next one without a write of
    /// 1 to its bit.
    fn alarm_comes(&mut self, late: u64) -> bool {
        let (enabled, alarm) = self.rtc_alarm();
        if !enabled {
            return false;
        }
        let alarm = u64::from(u32::from_le_bytes(alarm));
        let now = self.rtc_counter() >> RTC_SEC_SHIFT;
        let comes = self.state.alarm_set <= alarm && alarm + late <= now;
        if comes {
            self.state.alarm_set = alarm + 1;
            let control = self.register(RTC_ALARM_CTRL);
            self.write(RTC_ALARM_CTRL, &[control | RTC_ALARM_FIRED]);
        }
        comes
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
        self.ticks(RTC_SEC_SHIFT)
    }

    /// The RTC counter as the PMU's own registers have it, 48 bits at
    /// 65536 Hz.
    pub fn bus_counter(&self) -> u64 {
        self.ticks(BUS_SEC_SHIFT)
    }

    /// The host's time since [`RTC_EPOCH`], a second being 1 << `shift`.
    fn ticks(&self, shift: u32) -> u64 {
        let now = (self.clock)();
        let ticks = (u128::from(now.as_secs().wrapping_sub(RTC_EPOCH)) << shift)
            + ((u128::from(now.subsec_nanos()) << shift) / 1_000_000_000);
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
