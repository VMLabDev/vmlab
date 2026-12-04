//! The generic timer as a value (DESIGN.md G3, A6): two timers that compare
//! the system counter with a compare value, and their output lines. The core
//! knows no interrupt controller: a machine wires the lines.
//!
//! Sources read: S6, the answers of a running QEMU to reads and writes of
//! the timer registers (`tests/qemu-cortex-a53-sysregs.txt`, and the
//! lockstep). No file of S2 to S5 was opened.

/// The timers of `System::timers`: the physical and the virtual timer of
/// EL1 and EL0, and the physical and the virtual timer of EL2 (E7 of phase
/// asahi), which only a model with EL2 reaches.
pub const PHYSICAL: u8 = 0;
pub const VIRTUAL: u8 = 1;
pub const HYP_PHYSICAL: u8 = 2;
pub const HYP_VIRTUAL: u8 = 3;
pub const COUNT: usize = 4;

/// One timer: the physical one or the virtual one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timer {
    /// ENABLE and IMASK, the two bits of the control register that a write
    /// changes.
    pub control: u8,
    pub compare: u64,
}

impl Timer {
    pub const ENABLE: u8 = 1;
    pub const IMASK: u8 = 2;
    /// ISTATUS, which a read computes.
    pub const ISTATUS: u8 = 4;

    /// Whether the timer is enabled and the counter has reached its compare
    /// value.
    pub fn fired(&self, count: u64) -> bool {
        self.control & Self::ENABLE != 0 && count >= self.compare
    }

    /// The control register as a read gives it, with ISTATUS.
    pub fn control(&self, count: u64) -> u64 {
        let status = if self.fired(count) { Self::ISTATUS } else { 0 };
        u64::from(self.control | status)
    }

    pub fn set_control(&mut self, value: u64) {
        self.control = value as u8 & (Self::ENABLE | Self::IMASK);
    }

    /// The timer value: the 32 bits that are left until the compare value.
    pub fn value(&self, count: u64) -> u64 {
        u64::from(self.compare.wrapping_sub(count) as u32)
    }

    /// A write of the timer value: the compare value is the counter plus the
    /// signed 32 bits.
    pub fn set_value(&mut self, count: u64, value: u64) {
        self.compare = count.wrapping_add(i64::from(value as u32 as i32) as u64);
    }

    /// The output line: fired and not masked.
    pub fn line(&self, count: u64) -> bool {
        self.fired(count) && self.control & Self::IMASK == 0
    }

    /// The count at which the line rises, when it is low and can rise.
    pub fn deadline(&self, count: u64) -> Option<u64> {
        let armed = self.control & Self::ENABLE != 0 && self.control & Self::IMASK == 0;
        (armed && count < self.compare).then_some(self.compare)
    }
}

/// The output lines of the four timers. On the `virt` machine the physical
/// line is PPI 30, the virtual line PPI 27, the physical line of EL2 PPI
/// 26 and the virtual line of EL2 PPI 28. A machine without EL2 wires the
/// first two: the timers of EL2 cannot be enabled there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lines {
    pub physical: bool,
    pub virtual_: bool,
    pub hyp_physical: bool,
    pub hyp_virtual: bool,
}

/// The lines of the timers `[physical, virtual, hyp physical, hyp
/// virtual]` at `count` of the system counter. `offset`: CNTVOFF_EL2, which
/// the virtual timer of EL1 counts behind the system counter (E9 of phase
/// asahi). The virtual timer of EL2 has none: E2H is set.
pub fn lines(timers: &[Timer; COUNT], count: u64, offset: u64) -> Lines {
    Lines {
        physical: timers[0].line(count),
        virtual_: timers[1].line(count.wrapping_sub(offset)),
        hyp_physical: timers[2].line(count),
        hyp_virtual: timers[3].line(count),
    }
}

/// The earliest count of the system counter at which a line rises, with
/// the virtual timer of EL1 `offset` behind (`lines`). `None`: no line can
/// rise without a write to a timer register.
pub fn deadline(timers: &[Timer; COUNT], count: u64, offset: u64) -> Option<u64> {
    timers
        .iter()
        .enumerate()
        .filter_map(|(at, timer)| {
            if at == usize::from(VIRTUAL) {
                timer
                    .deadline(count.wrapping_sub(offset))
                    .map(|due| due.wrapping_add(offset))
            } else {
                timer.deadline(count)
            }
        })
        .min()
}

/// The count that the timer `which` compares: the system counter, less
/// `offset` for the virtual timer of EL1 (`lines`).
pub fn count_of(which: u8, count: u64, offset: u64) -> u64 {
    if which == VIRTUAL {
        count.wrapping_sub(offset)
    } else {
        count
    }
}

/// The event stream of the generic timer (card #1607): with EVNTEN (bit 2)
/// of CNTKCTL_EL1 or CNTHCTL_EL2 set, the timer sends the CPU an event each
/// time the bit EVNTI (bits 7 to 4) of its counter goes from 0 to 1, or
/// from 1 to 0 with EVNTDIR (bit 3) set. The first count after `count` at
/// which `control` sends one, or `None` with EVNTEN clear. Every value of
/// the counter is a step of it, so the transition comes at the count whose
/// low EVNTI + 1 bits are `1 << EVNTI` (0 to 1) or 0 (1 to 0).
///
/// Sources: general knowledge of the public layout of the two registers.
/// No file of S2 to S5, no QEMU source (X1), no Arm pseudocode (X2).
pub fn stream_next(control: u64, count: u64) -> Option<u64> {
    if control & 1 << 2 == 0 {
        return None;
    }
    let bit = (control >> 4) & 15;
    let period = 2u64 << bit;
    let at = if control & 1 << 3 == 0 {
        1u64 << bit
    } else {
        0
    };
    let base = count - count % period;
    let next = base.wrapping_add(at);
    Some(if next > count {
        next
    } else {
        next.wrapping_add(period)
    })
}

/// Whether the stream of `control` sent an event in the counts after `from`
/// up to `to`, both of the counter that the stream watches.
pub fn stream_sent(control: u64, from: u64, to: u64) -> bool {
    to > from && stream_next(control, from).is_some_and(|next| next <= to)
}

/// Where the count of the system counter comes from (DESIGN.md V4).
#[derive(Clone, Copy, Debug)]
pub enum Clock {
    /// A count that the owner of the CPU sets: a test, or the lockstep,
    /// where the leader gives it.
    Manual(u64),
    /// Host time: `base` at `origin`, then `frequency` counts per second. A
    /// machine keeps `base` over a pause and in a snapshot.
    Host {
        origin: std::time::Instant,
        base: u64,
        frequency: u64,
    },
}

impl Clock {
    /// A clock of host time that starts at `base` now.
    pub fn host(base: u64, frequency: u64) -> Self {
        Self::Host {
            origin: std::time::Instant::now(),
            base,
            frequency,
        }
    }

    pub fn count(&self) -> u64 {
        match *self {
            Self::Manual(count) => count,
            Self::Host {
                origin,
                base,
                frequency,
            } => {
                let elapsed = origin.elapsed().as_nanos();
                let ticks = elapsed * u128::from(frequency) / 1_000_000_000;
                base.wrapping_add(ticks as u64)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_fires_at_its_compare_value_and_the_mask_holds_the_line() {
        let mut timer = Timer {
            control: 0,
            compare: 100,
        };
        // Disabled: no status and no line, whatever the count.
        assert_eq!(timer.control(500), 0);
        assert!(!timer.line(500));
        assert_eq!(timer.deadline(0), None);
        timer.set_control(1);
        assert_eq!(timer.control(99), 1);
        assert!(!timer.line(99));
        assert_eq!(timer.deadline(99), Some(100));
        assert_eq!(timer.control(100), 5);
        assert!(timer.line(100));
        assert_eq!(timer.deadline(100), None);
        // Masked: the status shows, and the line stays low.
        timer.set_control(0xffff_ffff_ffff_ffff);
        assert_eq!(timer.control, 3);
        assert_eq!(timer.control(100), 7);
        assert!(!timer.line(100));
        assert_eq!(timer.deadline(0), None);
        // The compare value is unsigned.
        timer.set_control(1);
        timer.compare = u64::MAX;
        assert!(!timer.line(1 << 63));
        assert!(timer.line(u64::MAX));
    }

    #[test]
    fn the_timer_value_is_32_signed_bits_from_the_counter() {
        let mut timer = Timer::default();
        timer.set_value(1000, 50);
        assert_eq!(timer.compare, 1050);
        assert_eq!(timer.value(1000), 50);
        assert_eq!(timer.value(1051), 0xffff_ffff);
        // A negative value is in the past. The bits above 31 are not read.
        timer.set_value(1000, 0xdead_beef_ffff_fff0);
        assert_eq!(timer.compare, 984);
        timer.set_control(1);
        assert!(timer.line(1000));
    }

    #[test]
    fn the_four_lines_and_the_next_deadline() {
        let mut timers = [Timer::default(); COUNT];
        timers[0].compare = 300;
        timers[0].set_control(1);
        timers[1].compare = 200;
        timers[1].set_control(1);
        assert_eq!(lines(&timers, 100, 0), Lines::default());
        assert_eq!(deadline(&timers, 100, 0), Some(200));
        assert_eq!(
            lines(&timers, 250, 0),
            Lines {
                virtual_: true,
                ..Lines::default()
            }
        );
        assert_eq!(deadline(&timers, 250, 0), Some(300));
        assert_eq!(deadline(&timers, 300, 0), None);
        // The timers of EL2 (E7 of phase asahi) have lines of their own.
        timers[usize::from(HYP_PHYSICAL)].compare = 400;
        timers[usize::from(HYP_PHYSICAL)].set_control(1);
        timers[usize::from(HYP_VIRTUAL)].compare = 500;
        timers[usize::from(HYP_VIRTUAL)].set_control(3);
        assert_eq!(deadline(&timers, 300, 0), Some(400));
        assert_eq!(
            lines(&timers, 600, 0),
            Lines {
                physical: true,
                virtual_: true,
                hyp_physical: true,
                hyp_virtual: false,
            }
        );
    }

    /// The virtual timer of EL1 counts CNTVOFF_EL2 behind the system
    /// counter (E9 of phase asahi), the others do not.
    #[test]
    fn the_virtual_timer_of_el1_counts_behind_by_the_offset() {
        let mut timers = [Timer::default(); COUNT];
        timers[usize::from(VIRTUAL)].compare = 100;
        timers[usize::from(VIRTUAL)].set_control(1);
        timers[usize::from(HYP_VIRTUAL)].compare = 100;
        timers[usize::from(HYP_VIRTUAL)].set_control(1);
        let lines_at = |count| lines(&timers, count, 1000);
        assert!(!lines_at(1050).virtual_);
        assert!(lines_at(1050).hyp_virtual);
        assert!(lines_at(1100).virtual_);
        timers[usize::from(HYP_VIRTUAL)].set_control(0);
        assert_eq!(deadline(&timers, 1050, 1000), Some(1100));
        assert_eq!(count_of(VIRTUAL, 1050, 1000), 50);
        assert_eq!(count_of(PHYSICAL, 1050, 1000), 1050);
    }

    #[test]
    fn a_manual_clock_stands_and_a_host_clock_runs_from_its_base() {
        assert_eq!(Clock::Manual(7).count(), 7);
        let clock = Clock::host(1 << 40, 1_000_000_000);
        let first = clock.count();
        assert!(first >= 1 << 40);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = clock.count();
        assert!(second >= first + 1_000_000, "{first} {second}");
    }

    #[test]
    fn the_event_stream_sends_at_each_transition_of_its_bit() {
        // Off: never.
        assert_eq!(stream_next(0xf0, 5), None);
        assert!(!stream_sent(0xf0, 0, u64::MAX));
        // EVNTEN, bit 0, 0 to 1: the odd counts.
        assert_eq!(stream_next(0x04, 0), Some(1));
        assert_eq!(stream_next(0x04, 1), Some(3));
        assert_eq!(stream_next(0x04, 2), Some(3));
        // Bit 3 (EVNTI 3), 0 to 1: every 16 counts, at 8 of each.
        assert_eq!(stream_next(0x34, 0), Some(8));
        assert_eq!(stream_next(0x34, 8), Some(24));
        assert_eq!(stream_next(0x34, 23), Some(24));
        // EVNTDIR: 1 to 0, at the multiples of 16.
        assert_eq!(stream_next(0x3c, 8), Some(16));
        assert_eq!(stream_next(0x3c, 16), Some(32));
        // Sent between two counts only when a transition lies after the
        // first and up to the second.
        assert!(stream_sent(0x34, 7, 8));
        assert!(!stream_sent(0x34, 8, 23));
        assert!(stream_sent(0x34, 8, 24));
        assert!(!stream_sent(0x34, 9, 9));
        // At the top of the counter the next transition wraps.
        assert_eq!(stream_next(0xf4, u64::MAX - 1), Some(1 << 15));
    }
}
