//! The core PMU of `apple-m1` (phase asahi N13, card Z6): ten counters,
//! their control and event registers, and the interrupt as a FIQ source of
//! the core. The counters count the instructions that the core runs, the
//! cycle counter too (C8).
//!
//! Sources: W4, Linux 6.18's `drivers/perf/apple_m1_cpu_pmu.c` and
//! `arch/arm64/include/asm/apple_m1_pmu.h` (the encodings, the fields of
//! `PMCR0`, `PMCR1`, `PMESR0`, `PMESR1` and `PMSR`, the fixed events of
//! counters 0 and 1, "bit 47 is what triggers the overflow interrupt" of
//! the 48-bit counters, and how the driver clears an interrupt), and
//! `drivers/irqchip/irq-apple-aic.c` (the PMU raises the FIQ while
//! `PMCR0` is in the FIQ mode with its active bit set); W1, the Asahi page
//! "System Registers" (the same fields). Read for facts, nothing copied.
//!
//! - **The counters.** `PMC0` to `PMC9` are 48 bits wide. Counter 0 counts
//!   cycles and counter 1 instructions, both fixed. Counters 2 to 9 count
//!   the event that their byte of `PMESR0` (counters 2 to 5) or `PMESR1`
//!   (6 to 9) names. Here every counter that counts cycles (event 0x02,
//!   `CORE_ACTIVE_CYCLE`) or instructions (0x8c, `INST_ALL`) counts the
//!   instructions that the core ran, and a counter of any other event
//!   stands still (mark D: no guest of this card counts another event).
//! - **When a counter counts.** While its enable bit of `PMCR0` (bits 7:0,
//!   33:32) is set and one of its two level bits of `PMCR1` (EL0 in bits
//!   15:8 and 41:40, EL1 in 23:16 and 49:48) is. A counter counts the
//!   instructions of every level while either bit is set: the emulator
//!   does not count by level (C8, mark D). With `PMCR0` bit 20 a counter
//!   stops while the interrupt is active.
//! - **The overflow.** A counter overflows when its bit 47 goes from 0 to
//!   1. `PMSR` shows bit 47 of each counter: Linux clears an overflow by
//!   writing the counter (`armpmu_event_set_period`), and never writes
//!   `PMSR`, which the page lists as read-only. An overflow of a counter
//!   whose interrupt bit of `PMCR0` (bits 19:12, 45:44) is set, while the
//!   interrupt mode of `PMCR0` (bits 10:8) is not off, sets the active bit
//!   (bit 11). The FIQ source is high while the mode is FIQ (4) and the
//!   active bit is set; Linux's handler drops it by writing the mode with
//!   the active bit clear. The other modes raise nothing (mark D).
//! - **Exactness.** A read of a counter gives the instructions up to and
//!   including the `MRS` (`State::retired`). An overflow is seen at the end
//!   of the slice of the vCPU, and the slice ends at the count where the
//!   next overflow is due, so the FIQ is raised at that instruction's
//!   block. A write that moves the next overflow ends the slice that runs.

use vmlab_hv_tcg_aarch64::sysreg::encoding;

const fn row(op1: u16, crn: u16, crm: u16, op2: u16) -> u16 {
    encoding(3, op1, crn, crm, op2)
}

pub const PMCR0: u16 = row(1, 15, 0, 0);
pub const PMCR1: u16 = row(1, 15, 1, 0);
pub const PMESR0: u16 = row(1, 15, 5, 0);
pub const PMESR1: u16 = row(1, 15, 6, 0);
pub const PMSR: u16 = row(1, 15, 13, 0);
pub const COUNTERS: usize = 10;
pub const PMC: [u16; COUNTERS] = [
    row(2, 15, 0, 0),
    row(2, 15, 1, 0),
    row(2, 15, 2, 0),
    row(2, 15, 3, 0),
    row(2, 15, 4, 0),
    row(2, 15, 5, 0),
    row(2, 15, 6, 0),
    row(2, 15, 7, 0),
    row(2, 15, 9, 0),
    row(2, 15, 10, 0),
];

/// The registers of the PMU, in the order of [`Registers::values`].
pub const REGISTERS: [u16; 5 + COUNTERS] = [
    PMCR0, PMCR1, PMESR0, PMESR1, PMSR, PMC[0], PMC[1], PMC[2], PMC[3], PMC[4], PMC[5], PMC[6],
    PMC[7], PMC[8], PMC[9],
];

pub const IMODE_SHIFT: u32 = 8;
pub const IMODE_MASK: u64 = 7 << IMODE_SHIFT;
pub const IMODE_OFF: u64 = 0;
pub const IMODE_FIQ: u64 = 4;
pub const IACT: u64 = 1 << 11;
pub const STOP_ON_PMI: u64 = 1 << 20;

/// The width of a counter, and the bit whose rise is the overflow.
pub const COUNTER_MASK: u64 = (1 << 48) - 1;
pub const OVERFLOW_BIT: u64 = 1 << 47;

/// The events that count here: cycles and instructions.
pub const EVENT_CYCLES: u8 = 0x02;
pub const EVENT_INSTRUCTIONS: u8 = 0x8c;

/// The bit of counter `n` in a field of `PMCR0` or `PMCR1` whose counters
/// 0 to 7 start at `low` and 8 and 9 at `high`.
fn bit(n: usize, low: u32, high: u32) -> u64 {
    if n < 8 {
        1 << (low + n as u32)
    } else {
        1 << (high + (n - 8) as u32)
    }
}

/// The PMU registers of one core, by their slots in its rows.
#[derive(Clone, Copy, Debug)]
pub struct Slots(pub [usize; 5 + COUNTERS]);

/// The values of the PMU registers of one core.
pub struct Registers<'a> {
    pub values: &'a mut [u64],
    pub slots: Slots,
}

impl Registers<'_> {
    fn get(&self, n: usize) -> u64 {
        self.values[self.slots.0[n]]
    }

    fn set(&mut self, n: usize, value: u64) {
        self.values[self.slots.0[n]] = value;
    }

    pub fn pmcr0(&self) -> u64 {
        self.get(0)
    }

    fn pmcr1(&self) -> u64 {
        self.get(1)
    }

    pub fn counter(&self, n: usize) -> u64 {
        self.get(5 + n)
    }

    fn set_counter(&mut self, n: usize, value: u64) {
        self.set(5 + n, value & COUNTER_MASK);
    }

    /// The event of counter `n`.
    fn event(&self, n: usize) -> u8 {
        match n {
            0 => EVENT_CYCLES,
            1 => EVENT_INSTRUCTIONS,
            2..=5 => (self.get(2) >> ((n - 2) * 8)) as u8,
            _ => (self.get(3) >> ((n - 6) * 8)) as u8,
        }
    }

    /// Whether counter `n` counts now.
    pub fn counting(&self, n: usize) -> bool {
        let pmcr0 = self.pmcr0();
        let pmcr1 = self.pmcr1();
        pmcr0 & bit(n, 0, 32) != 0
            && pmcr1 & (bit(n, 8, 40) | bit(n, 16, 48)) != 0
            && matches!(self.event(n), EVENT_CYCLES | EVENT_INSTRUCTIONS)
            && pmcr0 & (STOP_ON_PMI | IACT) != STOP_ON_PMI | IACT
    }

    fn interrupts(&self, n: usize) -> bool {
        self.pmcr0() & bit(n, 12, 44) != 0
    }

    fn mode(&self) -> u64 {
        (self.pmcr0() & IMODE_MASK) >> IMODE_SHIFT
    }

    /// `PMSR`: bit 47 of each counter.
    pub fn status(&self) -> u64 {
        (0..COUNTERS)
            .filter(|&n| self.counter(n) & OVERFLOW_BIT != 0)
            .fold(0, |status, n| status | 1 << n)
    }

    /// Count `delta` instructions on each counter that counts, and set the
    /// active bit for an overflow that interrupts.
    pub fn count(&mut self, delta: u64) {
        if delta == 0 {
            return;
        }
        let mut overflow = false;
        for n in 0..COUNTERS {
            if !self.counting(n) {
                continue;
            }
            let before = self.counter(n);
            overflow |= self.interrupts(n) && delta >= until_overflow(before);
            self.set_counter(n, before.wrapping_add(delta));
        }
        if overflow && self.mode() != IMODE_OFF {
            let pmcr0 = self.pmcr0();
            self.set(0, pmcr0 | IACT);
        }
    }

    /// The instructions until the next overflow that interrupts, if a
    /// counter that counts can raise one.
    pub fn next_overflow(&self) -> Option<u64> {
        if self.mode() == IMODE_OFF {
            return None;
        }
        (0..COUNTERS)
            .filter(|&n| self.counting(n) && self.interrupts(n))
            .map(|n| until_overflow(self.counter(n)))
            .min()
    }

    /// Whether the PMU's FIQ source is high.
    pub fn fiq(&self) -> bool {
        self.mode() == IMODE_FIQ && self.pmcr0() & IACT != 0
    }
}

/// The instructions that take a counter at `value` to its next overflow:
/// to bit 47, or past the wrap to bit 47 again.
pub fn until_overflow(value: u64) -> u64 {
    let value = value & COUNTER_MASK;
    if value < OVERFLOW_BIT {
        OVERFLOW_BIT - value
    } else {
        COUNTER_MASK + 1 - value + OVERFLOW_BIT
    }
}
