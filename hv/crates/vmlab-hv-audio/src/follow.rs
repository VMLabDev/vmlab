//! The rate of a stream whose source has a clock of its own (card #3489).
//!
//! The source writes at its clock and the host callback reads at the clock
//! of the sound card. The two differ by some hundred millionths, so the
//! queue between them would be empty or full after some minutes. [`Follow`]
//! watches the fill of the queue at each callback and says how much faster
//! or slower than its nominal rate the stream has to be read. The resampler
//! of the sound server does the rest.
//!
//! The control is a second-order loop with critical damping, behind a
//! low-pass filter that hides the steps in which packets and callbacks move
//! the fill. After a step of 100 millionths between the clocks the fill
//! moves by about 10 frames, and it is back within half a minute.
//!
//! The aim of the fill is as short as a quiet host allows, and it grows
//! when the source comes late (card #3523). Recorded packets of macOS from
//! 4,891 s at all loads had fewer breaks so than with a fixed aim that is
//! 1 ms longer.

/// How fast the loop answers, in radians per second.
const BANDWIDTH: f64 = 0.2;
/// The time constant of the filter of the fill, in seconds.
const SMOOTHING: f64 = 0.5;
/// The most that the rate is changed: 2,000 millionths, 3.5 cents. Clocks of
/// sound cards differ by some hundred.
pub const MAX_SPEED: f64 = 0.002;
/// A callback that leaves less than this, in seconds, says that the source
/// is late. The aim is then longer by `STEP`, and by `MOST` in all.
const NEAR: f64 = 0.0015;
const STEP: f64 = 0.002;
const MOST: f64 = 0.011;
/// Callbacks within this time see the same late source.
const SAME: f64 = 0.02;
/// The aim shrinks after so many seconds in which the source was not late,
/// by 0.25 ms in a second.
const CALM: f64 = 30.0;
const SHRINK: f64 = 0.000_25;
/// A sound shorter than the reserve starts at the callback after this many.
const WAITS: u8 = 2;

/// What one callback gets: silence, then frames of the queue. The rest of
/// it, if there is one, is silence too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Take {
    pub silence: usize,
    pub frames: usize,
}

#[derive(Default)]
pub struct Follow {
    playing: bool,
    waits: u8,
    /// The filtered distance of the fill from its aim, in frames.
    distance: f64,
    /// The difference of the two clocks, as far as it is known.
    drift: f64,
    speed: f64,
    /// What the aim has grown by, in seconds, and how long the source has
    /// not been late.
    grown: f64,
    calm: f64,
}

impl Follow {
    /// One callback that asks for `requested` frames while `queued` wait. It
    /// leaves `reserve` frames in the queue, and what the aim has grown by,
    /// when the clocks agree.
    pub fn take(&mut self, queued: usize, requested: usize, reserve: usize, rate: u32) -> Take {
        let played = self.playing;
        let take = self.pull(queued, requested, reserve + self.grown(rate), rate);
        if played {
            let left = (queued - take.frames) as f64 / f64::from(rate);
            self.watch(left, requested as f64 / f64::from(rate));
        }
        take
    }

    /// The frames that the aim has grown by.
    pub fn grown(&self, rate: u32) -> usize {
        (self.grown * f64::from(rate)).round() as usize
    }

    /// A callback left `left` seconds of sound. The next comes in `seconds`.
    fn watch(&mut self, left: f64, seconds: f64) {
        if left < NEAR {
            if self.calm > SAME {
                self.grown = (self.grown + STEP).min(MOST);
            }
            self.calm = 0.0;
        } else if self.calm > CALM {
            self.grown = (self.grown - SHRINK * seconds).max(0.0);
        }
        self.calm += seconds;
    }

    fn pull(&mut self, queued: usize, requested: usize, reserve: usize, rate: u32) -> Take {
        if !self.playing && queued != 0 {
            if queued > reserve {
                // Begin inside the callback, so that the reserve is exact
                // from the first frame on.
                self.playing = true;
                let frames = (queued - reserve).min(requested);
                return Take {
                    silence: requested - frames,
                    frames,
                };
            }
            self.playing = self.waits == WAITS;
            self.waits += 1;
        }
        if !self.playing {
            return Take {
                silence: requested,
                frames: 0,
            };
        }
        let frames = queued.min(requested);
        if frames < requested {
            // The source is late or has ended. Fill the reserve again before
            // the next frame, and learn nothing from an empty queue.
            self.playing = false;
            self.waits = 0;
        } else {
            let distance = queued as f64 - (requested + reserve) as f64;
            self.steer(distance, f64::from(rate), requested as f64);
        }
        Take { silence: 0, frames }
    }

    /// The filtered distance of the fill from its aim, in frames.
    pub(crate) fn distance(&self) -> f64 {
        self.distance
    }

    /// The fill was put back to its aim at once.
    pub(crate) fn forget_distance(&mut self) {
        self.distance = 0.0;
    }

    /// `distance` is that of the fill from its aim, and `frames` what was
    /// taken since the last call.
    pub(crate) fn steer(&mut self, distance: f64, rate: f64, frames: f64) {
        let seconds = frames / rate;
        self.distance += (distance - self.distance) * (seconds / SMOOTHING).min(1.0);
        let answer = 2.0 * BANDWIDTH / rate * self.distance;
        let step = BANDWIDTH * BANDWIDTH / rate * self.distance * seconds;
        // At the limit the distance says nothing about the clocks.
        if (answer + self.drift + step).abs() < MAX_SPEED {
            self.drift += step;
        }
        self.speed = (answer + self.drift).clamp(-MAX_SPEED, MAX_SPEED);
    }

    /// How much faster than its nominal rate the stream is read: 0.0001 is
    /// 100 millionths.
    pub fn speed(&self) -> f64 {
        self.speed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    #[test]
    fn a_sound_starts_with_its_reserve_and_a_short_one_starts_too() {
        let mut follow = Follow::default();
        let nothing = Take {
            silence: 256,
            frames: 0,
        };
        assert_eq!(follow.take(0, 256, 240, RATE), nothing);
        assert_eq!(follow.take(240, 256, 240, RATE), nothing);
        let start = Take {
            silence: 206,
            frames: 50,
        };
        assert_eq!(follow.take(290, 256, 240, RATE), start);
        let whole = Take {
            silence: 0,
            frames: 256,
        };
        assert_eq!(follow.take(496, 256, 240, RATE), whole);
        // The source is late: what is there, then the reserve again.
        let short = Take {
            silence: 0,
            frames: 100,
        };
        assert_eq!(follow.take(100, 256, 240, RATE), short);
        for _ in 0..2 {
            assert_eq!(follow.take(96, 256, 240, RATE), nothing);
        }
        let end = Take {
            silence: 0,
            frames: 96,
        };
        assert_eq!(follow.take(96, 256, 240, RATE), end);
        assert_eq!(follow.take(0, 256, 240, RATE), nothing);
        assert_eq!(follow.speed(), 0.0);
    }

    /// Callbacks of 256 frames, each with `left` frames more than it takes.
    fn callbacks(follow: &mut Follow, seconds: f64, left: usize) {
        for _ in 0..(seconds * 48_000.0 / 256.0) as usize {
            follow.take(256 + left, 256, 192, RATE);
        }
    }

    #[test]
    fn the_aim_grows_while_the_source_is_late_and_shrinks_slowly_after_it() {
        let mut follow = Follow::default();
        callbacks(&mut follow, 60.0, 192);
        assert_eq!(follow.grown(RATE), 0, "a source in time");
        // One late packet is seen by one callback or by several.
        callbacks(&mut follow, 0.02, 70);
        assert_eq!(follow.grown(RATE), 96);
        callbacks(&mut follow, 29.0, 240);
        assert_eq!(follow.grown(RATE), 96, "no change for 30 s");
        callbacks(&mut follow, 5.0, 240);
        let less = follow.grown(RATE);
        assert!((44..=52).contains(&less), "{less}");
        callbacks(&mut follow, 5.0, 240);
        assert_eq!(follow.grown(RATE), 0);
        for _ in 0..20 {
            callbacks(&mut follow, 1.0, 192);
            follow.take(100, 256, 192, RATE);
            callbacks(&mut follow, 0.1, 192);
        }
        assert_eq!(follow.grown(RATE), 528, "11 ms at most");
    }

    #[test]
    fn the_rate_stays_inside_its_limits_and_forgets_a_long_queue() {
        let mut follow = Follow::default();
        follow.take(300, 256, 240, RATE);
        for _ in 0..10_000 {
            follow.take(4096, 256, 240, RATE);
            assert!((0.0..=MAX_SPEED).contains(&follow.speed()));
        }
        assert_eq!(follow.speed(), MAX_SPEED);
        // Two seconds after the queue is at its aim the rate is nearly back.
        for _ in 0..375 {
            follow.take(496, 256, 240, RATE);
        }
        assert!(follow.speed() < MAX_SPEED / 2.0, "{}", follow.speed());
    }
}
