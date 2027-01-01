//! A buffer for sound that comes over a network.
//!
//! Pieces come unevenly and at the clock of the other side. [`Line::pull`]
//! gives them out evenly at the clock of this side: a resampler reads a
//! little faster or slower, by what [`Follow`] finds in the fill. So the
//! delay stays the same, however long the sound plays.
//!
//! The buffer holds as little as the connection allows. It begins with
//! [`START`], grows when pieces come too late, and shrinks slowly when they
//! are in time again. When it has much more than it needs, as after a stall,
//! it leaves a part of the sound out, with a crossfade. A sound that stops
//! for want of pieces fades out, and the next one fades in, so that no
//! sample jumps.

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::sync::LazyLock;

use crate::follow::Follow;
use crate::{AudioFormat, SampleFormat};

/// The left and the right sample, from -1 to 1.
pub type Frame = [f32; 2];

/// What waits in the buffer at first, in seconds, when a part was taken.
pub const START: f64 = 0.010;
/// What it may grow by.
const MOST: f64 = 0.250;
/// With less than this left, the next piece was nearly too late.
const NEAR: f64 = 0.002;
/// The least that the buffer grows by.
const STEP: f64 = 0.003;
/// Parts within this time see the same late piece.
const SAME: f64 = 0.020;
/// The buffer shrinks after this time without a late piece, and then by
/// `SHRINK` seconds in each second. A busy computer is late again after some
/// minutes, and each time that the buffer is too short then is heard.
const CALM: f64 = 300.0;
const SHRINK: f64 = 0.000_1;
/// More than this over what is needed is left out at once.
const SURPLUS: f64 = 0.030;
/// The most that waits here when nobody takes it.
const FULL: f64 = 1.0;
/// A fade, and a crossfade.
const FADE: f64 = 0.002;
const CROSS: f64 = 0.005;
/// A gap in the times of the pieces that is a pause of the source.
const PAUSE_NS: u64 = 20_000_000;

/// The resampler looks at this many frames around the one that it makes.
const TAPS: usize = 32;
/// The frames before the next one that it needs, and those after it.
const BEFORE: usize = TAPS / 2 - 1;
const AFTER: usize = TAPS / 2;
const PHASES: usize = 256;

/// A windowed sinc for each place between two frames. At a whole frame it
/// gives that frame unchanged.
static KERNEL: LazyLock<Vec<[f32; TAPS]>> = LazyLock::new(|| {
    let row = |phase: usize| {
        std::array::from_fn(|tap| {
            let x = tap as f64 - BEFORE as f64 - phase as f64 / PHASES as f64;
            if x == 0.0 {
                return 1.0;
            }
            // Blackman-Harris.
            let t = (x / (TAPS / 2) as f64).clamp(-1.0, 1.0);
            let window = 0.35875
                + 0.48829 * (PI * t).cos()
                + 0.14128 * (2.0 * PI * t).cos()
                + 0.01168 * (3.0 * PI * t).cos();
            let sinc = match x.fract() == 0.0 {
                true => 0.0,
                false => (PI * x).sin() / (PI * x),
            };
            (sinc * window) as f32
        })
    };
    (0..=PHASES).map(row).collect()
});

/// A part of the sound that is being left out.
struct Cut {
    frames: usize,
    /// How much of the crossfade is done, in frames.
    done: usize,
}

pub struct Line {
    rate: f64,
    /// [`BEFORE`] frames that were played, and then those that wait.
    queue: VecDeque<Frame>,
    /// The place of the next frame between two of the queue, 0 to 1.
    place: f64,
    follow: Follow,
    playing: bool,
    gain: f64,
    cut: Option<Cut>,
    /// Frames since the sound stopped, and since pieces came again.
    silent: usize,
    waited: usize,
    /// The source has made a pause, so that no piece is late.
    paused: bool,
    /// When the sound that came so far ends, at the clock of the source.
    ends_ns: Option<u64>,
    /// What the buffer has grown by, in seconds, and the time without a late
    /// piece.
    grown: f64,
    calm: f64,
}

impl Line {
    pub fn new(rate: u32) -> Self {
        LazyLock::force(&KERNEL);
        let mut queue = VecDeque::with_capacity(rate as usize + 2 * TAPS);
        queue.resize(BEFORE, [0.0; 2]);
        Self {
            rate: f64::from(rate),
            queue,
            place: 0.0,
            follow: Follow::default(),
            playing: false,
            gain: 0.0,
            cut: None,
            silent: 0,
            waited: 0,
            paused: true,
            ends_ns: None,
            grown: 0.0,
            calm: 0.0,
        }
    }

    fn frames(&self, seconds: f64) -> usize {
        (seconds * self.rate) as usize
    }

    /// The frames that can be made from what waits.
    fn ready(&self) -> usize {
        self.queue.len().saturating_sub(BEFORE + AFTER)
    }

    /// What should be left after a part was taken, in frames.
    fn aim(&self) -> usize {
        self.frames(START + self.grown)
    }

    /// The sound that waits, in seconds.
    pub fn delay(&self) -> f64 {
        self.ready() as f64 / self.rate
    }

    /// Whether the last part had sound.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Adds a piece. `time_ns` is when the source plays or takes its first
    /// frame, at the source's clock.
    pub fn push(&mut self, time_ns: u64, piece: &[Frame]) {
        self.paused |= self
            .ends_ns
            .is_some_and(|end| time_ns > end.saturating_add(PAUSE_NS));
        let length = (piece.len() as f64 / self.rate * 1e9) as u64;
        // The times of single pieces jitter, and the clock of the source is not
        // exactly at its rate. So the end follows the times slowly.
        let end = match self.ends_ns {
            Some(end) if end.abs_diff(time_ns) < PAUSE_NS => {
                end.saturating_add_signed(time_ns.wrapping_sub(end) as i64 / 16)
            }
            _ => time_ns,
        };
        self.ends_ns = Some(end.saturating_add(length));
        self.queue.extend(piece);
        let most = self.frames(FULL);
        if self.ready() > most {
            self.queue.drain(..self.ready() - most);
            self.gain = 0.0;
        }
    }

    /// Fills `out` with the next part, and with silence where there is none.
    pub fn pull(&mut self, out: &mut [Frame]) {
        if !self.playing && !self.can_start(out.len()) {
            out.fill([0.0; 2]);
            self.silent = self.silent.saturating_add(out.len());
            return;
        }
        let speed = 1.0 + self.follow.speed();
        let fade = self.frames(FADE).max(1) as f64;
        let mut parts = out.iter_mut();
        for frame in parts.by_ref() {
            let ready = self.ready() as f64 - self.place;
            if ready < 1.0 {
                *frame = [0.0; 2];
                self.stop();
                break;
            }
            self.gain = (self.gain + 1.0 / fade).min(1.0).min((ready - 1.0) / fade);
            *frame = self.sample().map(|sample| sample * self.gain as f32);
            self.place += speed;
            while self.place >= 1.0 {
                self.queue.pop_front();
                self.place -= 1.0;
            }
        }
        let rest = parts.len();
        parts.for_each(|frame| *frame = [0.0; 2]);
        match self.playing {
            true => self.watch(out.len()),
            false => self.silent = rest,
        }
    }

    /// Whether enough waits to begin with.
    fn can_start(&mut self, requested: usize) -> bool {
        let ready = self.ready();
        if ready == 0 {
            return false;
        }
        if self.waited == 0 && !self.paused && self.silent < self.frames(MOST) {
            self.grow(self.silent as f64 / self.rate);
        }
        self.waited += requested;
        // A sound that is shorter than the buffer has to begin too.
        let is_short = self.waited > 2 * self.aim() + requested;
        self.playing = ready >= self.aim() + requested || is_short;
        if self.playing {
            (self.waited, self.paused) = (0, false);
        }
        self.playing
    }

    fn stop(&mut self) {
        self.queue.clear();
        self.queue.resize(BEFORE, [0.0; 2]);
        (self.place, self.gain) = (0.0, 0.0);
        (self.silent, self.waited) = (0, 0);
        (self.playing, self.cut) = (false, None);
    }

    fn grow(&mut self, seconds: f64) {
        self.grown = (self.grown + seconds.max(STEP)).min(MOST);
        self.calm = 0.0;
    }

    /// Looks at the fill after a part of `taken` frames.
    fn watch(&mut self, taken: usize) {
        let left = self.ready();
        let seconds = taken as f64 / self.rate;
        if left < self.frames(NEAR) {
            if self.calm > SAME {
                self.grow(STEP);
            }
            self.calm = 0.0;
        } else if self.calm > CALM {
            self.grown = (self.grown - SHRINK * seconds).max(0.0);
        }
        self.calm += seconds;
        if self.cut.is_some() {
            return;
        }
        let distance = left as f64 - self.aim() as f64;
        self.follow.steer(distance, self.rate, taken as f64);
        if self.follow.distance() > SURPLUS * self.rate && distance > SURPLUS * self.rate {
            self.follow.forget_distance();
            self.cut = Some(Cut {
                frames: distance as usize - self.frames(CROSS).min(distance as usize),
                done: 0,
            });
        }
    }

    /// The sound at the present place.
    fn sample(&mut self) -> Frame {
        let here = self.at(0);
        let length = self.frames(CROSS).max(1);
        let Some(cut) = &mut self.cut else {
            return here;
        };
        let (skip, part) = (cut.frames, cut.done as f32 / length as f32);
        cut.done += 1;
        let is_done = cut.done > length;
        // The next piece can be late during the crossfade too.
        if skip + 1 > self.ready() {
            self.cut = None;
            return here;
        }
        let there = self.at(skip);
        if is_done {
            self.cut = None;
            self.queue.drain(..skip);
            return there;
        }
        [0, 1].map(|side| here[side] * (1.0 - part) + there[side] * part)
    }

    /// The sound `skip` frames after the present place.
    fn at(&self, skip: usize) -> Frame {
        let phase = self.place * PHASES as f64;
        let (row, part) = (phase as usize, phase.fract() as f32);
        let (one, two) = (&KERNEL[row], &KERNEL[row + 1]);
        let mut sum = [0.0; 2];
        for (tap, frame) in self.queue.range(skip..skip + TAPS).enumerate() {
            let weight = one[tap] + (two[tap] - one[tap]) * part;
            sum[0] += frame[0] * weight;
            sum[1] += frame[1] * weight;
        }
        sum
    }
}

/// Adds the frames of interleaved PCM to `frames`. A mono sample goes to both
/// sides.
pub fn decode(format: AudioFormat, pcm: &[u8], frames: &mut Vec<Frame>) {
    let sample = |bytes: &[u8]| match format.sample_format {
        SampleFormat::S16Le => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0,
        SampleFormat::F32Le => {
            let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            // Foreign data: no infinity may get into the sums.
            if value.is_finite() {
                value.clamp(-4.0, 4.0)
            } else {
                0.0
            }
        }
    };
    let size = format.frame_bytes();
    frames.extend(pcm.chunks_exact(size).map(|frame| {
        let one = size / usize::from(format.channels);
        [sample(frame), sample(&frame[size - one..])]
    }));
}

/// The interleaved PCM of these frames. `pcm` has exactly their size.
pub fn encode(format: AudioFormat, frames: &[Frame], pcm: &mut [u8]) {
    let size = format.frame_bytes();
    for (frame, out) in frames.iter().zip(pcm.chunks_exact_mut(size)) {
        let samples = match format.channels {
            1 => [(frame[0] + frame[1]) / 2.0; 2],
            _ => *frame,
        };
        let one = size / usize::from(format.channels);
        for (sample, out) in samples.iter().zip(out.chunks_exact_mut(one)) {
            match format.sample_format {
                SampleFormat::S16Le => {
                    let value = (sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
                    out.copy_from_slice(&value.to_le_bytes());
                }
                SampleFormat::F32Le => out.copy_from_slice(&sample.to_le_bytes()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone of 440 Hz, as the source plays it.
    fn tone(rate: u32, first: u64, frames: usize) -> Vec<Frame> {
        let step = 440.0 * 2.0 * PI / f64::from(rate);
        (0..frames as u64)
            .map(|i| [((first + i) as f64 * step).sin() as f32 * 0.5; 2])
            .collect()
    }

    /// What a run has shown.
    #[derive(Debug, Default)]
    struct Heard {
        /// Times in which the sound stopped.
        breaks: usize,
        /// The largest bend from one sample to the next two.
        bend: f32,
        /// The shortest and the longest delay in the second half.
        least: f64,
        most: f64,
    }

    /// The source is faster by `ppm` and makes pieces of 5 ms. `late` gives
    /// the seconds that a piece needs on its way.
    fn run(rate: u32, seconds: u64, ppm: f64, mut late: impl FnMut(u64) -> f64) -> Heard {
        let mut line = Line::new(rate);
        let size = rate as usize / 200;
        let part = rate as usize / 750;
        let every = size as f64 / f64::from(rate) / (1.0 + ppm / 1e6);
        let (mut next, mut comes) = (0, late(0));
        let mut heard = Heard {
            least: f64::MAX,
            ..Heard::default()
        };
        let mut out = vec![[0.0; 2]; part];
        let mut last = [0.0f32; 2];
        let mut was_playing = false;
        for pull in 0..seconds * u64::from(rate) / part as u64 {
            let now = pull as f64 * part as f64 / f64::from(rate);
            while comes <= now {
                let time = (next as f64 * every * 1e9) as u64;
                line.push(time, &tone(rate, next * size as u64, size));
                next += 1;
                // One after the other, as on a stream.
                comes = comes.max(next as f64 * every + late(next));
            }
            line.pull(&mut out);
            for [sample, _] in &out {
                let bend = (sample - 2.0 * last[1] + last[0]).abs();
                heard.bend = heard.bend.max(bend);
                last = [last[1], *sample];
            }
            heard.breaks += usize::from(was_playing && !line.is_playing());
            was_playing = line.is_playing();
            if now > seconds as f64 / 2.0 {
                heard.least = heard.least.min(line.delay());
                heard.most = heard.most.max(line.delay());
            }
        }
        heard
    }

    /// The bend of the tone itself is less than 0.002 at 48 kHz and 0.06 at
    /// 8 kHz. A sample that jumps in the tone has up to 1.
    const SMOOTH: f32 = 0.012;
    const SMOOTH_8K: f32 = 0.12;

    #[test]
    fn no_delay_grows_and_no_sample_jumps_in_30_minutes() {
        for ppm in [-300.0, -40.0, 0.0, 300.0] {
            // Up to 6 ms of jitter.
            let heard = run(8000, 1800, ppm, |piece| {
                0.004 + (piece * 7919 % 97) as f64 / 97.0 * 0.006
            });
            assert_eq!(heard.breaks, 0, "{ppm}: {heard:?}");
            assert!(heard.bend < SMOOTH_8K, "{ppm}: {heard:?}");
            assert!(heard.most < 0.035, "{ppm}: {heard:?}");
        }
    }

    #[test]
    fn a_bad_connection_gets_a_longer_buffer_and_a_good_one_gets_it_back() {
        // One piece of each second comes 60 ms late.
        let bad = |piece: u64| if piece % 200 == 199 { 0.062 } else { 0.002 };
        let heard = run(48_000, 60, 100.0, bad);
        assert!((1..=4).contains(&heard.breaks), "{heard:?}");
        assert!(heard.bend < SMOOTH, "{heard:?}");
        assert!(heard.most < 0.15, "{heard:?}");
        let heard = run(8000, 2400, 100.0, |piece| match piece < 2000 {
            true => bad(piece),
            false => 0.002,
        });
        assert!(heard.most < 0.030, "{heard:?}");
    }

    #[test]
    fn what_a_stall_held_back_is_left_out() {
        // All pieces of half a second come at its end.
        let heard = run(48_000, 20, 0.0, |piece| match piece {
            1000..1100 => 0.002 + (1100 - piece) as f64 * 0.005,
            _ => 0.002,
        });
        assert_eq!(heard.breaks, 1, "{heard:?}");
        assert!(heard.bend < SMOOTH, "{heard:?}");
        assert!(heard.most < 0.045, "{heard:?}");
    }

    #[test]
    fn a_short_sound_is_played_and_a_pause_of_the_source_is_not_late() {
        let mut line = Line::new(48_000);
        let mut out = [[0.0; 2]; 64];
        let sound = tone(48_000, 0, 240);
        for round in 0..20u64 {
            line.push(round * 200_000_000, &sound);
            let mut loud = 0;
            for _ in 0..100 {
                line.pull(&mut out);
                loud += out.iter().filter(|frame| frame[0].abs() > 0.01).count();
            }
            assert!(loud > 150, "round {round}: {loud}");
        }
        assert_eq!(line.grown, 0.0);
        assert!(!line.is_playing());
    }

    #[test]
    fn at_the_same_clock_the_samples_do_not_change() {
        let mut line = Line::new(48_000);
        let sound: Vec<Frame> = (0..9600)
            .map(|i| [((i * 7919) % 2000) as f32 / 2000.0 - 0.5, 0.25])
            .collect();
        // Enough to begin with the first part: the buffer, a part and the kernel.
        let first = 480 + 64 + AFTER;
        line.push(0, &sound[..first]);
        let mut all = Vec::new();
        let mut out = [[0.0; 2]; 64];
        for piece in sound[first..].as_chunks::<64>().0 {
            line.pull(&mut out);
            // The loop would answer to the fill that the test sets.
            line.follow = Follow::default();
            all.extend(out);
            line.push(0, piece);
        }
        let from = 96;
        assert!(all[from..8000] == sound[from..8000]);
    }

    #[test]
    fn a_line_that_nobody_takes_from_holds_one_second() {
        let mut line = Line::new(48_000);
        for piece in 0..1000 {
            line.push(piece * 10_000_000, &[[0.1; 2]; 480]);
        }
        assert!(line.delay() <= FULL);
    }

    #[test]
    fn pcm_goes_there_and_back() {
        for sample_format in [SampleFormat::S16Le, SampleFormat::F32Le] {
            for channels in [1, 2] {
                let format = AudioFormat {
                    sample_format,
                    channels,
                    rate: 48_000,
                };
                let values = [-32768i16, -1, 0, 1, 12345, 32767, 7, -7];
                let pcm: Vec<u8> = values
                    .iter()
                    .flat_map(|value| match sample_format {
                        SampleFormat::S16Le => value.to_le_bytes().to_vec(),
                        SampleFormat::F32Le => (f32::from(*value) / 32768.0).to_le_bytes().to_vec(),
                    })
                    .collect();
                let mut frames = Vec::new();
                decode(format, &pcm, &mut frames);
                assert_eq!(frames.len(), 8 / usize::from(channels));
                let mut back = vec![0; pcm.len()];
                encode(format, &frames, &mut back);
                assert_eq!(back, pcm);
            }
        }
        let format = AudioFormat {
            sample_format: SampleFormat::F32Le,
            channels: 1,
            rate: 48_000,
        };
        let mut frames = Vec::new();
        for value in [f32::NAN, f32::INFINITY] {
            decode(format, &value.to_le_bytes(), &mut frames);
        }
        assert_eq!(frames, [[0.0; 2]; 2]);
    }
}
