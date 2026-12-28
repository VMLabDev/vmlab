//! How a CPU waits for another one that will answer soon: it looks again
//! and again for [`SPIN`], and then sleeps for [`NAP`] between two looks
//! (card #3655).
//!
//! It never yields. Linux takes the rest of its turn from a thread that
//! yields, so beside another thread on the same host CPU each yield costs
//! about 5 ms. A wait of 0.3 ms that yielded after each 64 looks took 67 ms
//! on helios, 0.9 ms with naps, and 0.3 ms when it only spun. For that time
//! the CPU takes no mail either, and all the others wait for it.
//!
//! A thread that sleeps keeps its share of the host CPU, and leaves it to
//! the thread that the wait is for when both are on the same one.

use std::time::{Duration, Instant};

/// Most answers come sooner than this.
const SPIN: Duration = Duration::from_micros(50);
const NAP: Duration = Duration::from_micros(50);
/// The looks between two looks at the clock.
const LOOKS: u32 = 64;

/// One wait.
pub(crate) struct Wait {
    looks: u32,
    started: Instant,
}

impl Wait {
    pub(crate) fn new() -> Self {
        Self {
            looks: 0,
            started: Instant::now(),
        }
    }

    /// Between two looks. `true` each time it looked at the clock, when the
    /// caller does what need not be done at every look.
    #[inline]
    pub(crate) fn pause(&mut self) -> bool {
        self.looks += 1;
        if self.looks < LOOKS {
            std::hint::spin_loop();
            return false;
        }
        self.looks = 0;
        if self.started.elapsed() >= SPIN {
            // A nap is long: look and do the rest after each.
            self.looks = LOOKS - 1;
            std::thread::sleep(NAP);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Two threads on one host CPU: one only computes, the other waits. With
    /// a yield after each 64 looks this takes some seconds.
    #[test]
    fn a_wait_beside_a_busy_thread_does_not_lose_the_host_cpu() {
        fn stay_on(set: &libc::cpu_set_t) {
            // SAFETY: the set is a whole `cpu_set_t`, and 0 is this thread.
            let done = unsafe { libc::sched_setaffinity(0, size_of_val(set), set) };
            assert_eq!(done, 0);
        }
        // SAFETY: a zeroed set is a valid, empty one.
        let mut one: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        // SAFETY: the CPU that this thread is on is one that it may use.
        unsafe { libc::CPU_SET(libc::sched_getcpu() as usize, &mut one) };
        let over = AtomicBool::new(false);
        let took = std::thread::scope(|scope| {
            scope.spawn(|| {
                stay_on(&one);
                while !over.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
            let waits = scope.spawn(|| {
                stay_on(&one);
                let started = Instant::now();
                for _ in 0..3000 {
                    // The answer comes after some hundred looks, or sooner
                    // when the host took the CPU away in between.
                    let mut wait = Wait::new();
                    for _ in 0..4 * LOOKS {
                        wait.pause();
                        if wait.started.elapsed() > SPIN {
                            break;
                        }
                    }
                }
                started.elapsed()
            });
            let took = waits.join();
            over.store(true, Ordering::Relaxed);
            took.unwrap()
        });
        assert!(
            took < Duration::from_millis(1500),
            "3000 waits took {took:?}"
        );
    }
}
