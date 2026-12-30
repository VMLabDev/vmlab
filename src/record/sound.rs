//! The sound of a recording as a pure core (ADR-0003): the PCM that the
//! guest plays in, one track of [`RATE`] Hz stereo out, on the clock of the
//! recording. No I/O, and no clock of its own.
//!
//! vmlab-hv says of each piece when it is played, and that places it in the
//! track. What nobody plays is silence, so a guest that is silent, stops its
//! stream, reboots or is replaced under the recording needs nothing special.
//! Two things keep a sound whole:
//!
//! - The times of the pieces jitter, and the guest's sound runs at the clock
//!   of the host's sound card, not at that of the video. So a piece follows
//!   the one before it without a gap, and the resampler plays the stream
//!   faster or slower by some millionths until its times agree again.
//! - Only when every piece of the next [`LOOKAHEAD`] is late is there a break
//!   in the guest's stream, and then the track gets silence of that length.
//!
//! The track is on the wall clock. [`Splice`] makes that of the file from it,
//! by the cuts of the video.

use std::collections::VecDeque;
use std::time::Duration;

use super::core::Span;

/// The rate of the track, which AAC and Opus both take.
pub const RATE: u32 = 48_000;
/// The bytes of one frame of the track: two S16LE samples.
pub const FRAME_BYTES: usize = 4;

/// How much later sound a piece waits for before it gets its place.
const LOOKAHEAD: i64 = 100_000_000;
/// How far the track ends before the present: [`LOOKAHEAD`], and time for a
/// piece to come from a host under load.
const HOLD: Duration = Duration::from_millis(300);
/// A stream that is this much late has a break: 25 ms.
const BREAK: f64 = 0.025 * RATE as f64;
/// A stream that is this much early leaves sound out to be in step: 40 ms.
const EARLY: f64 = 0.040 * RATE as f64;
/// A stream that is at most this much off is in step: 1 ms.
const IN_STEP: f64 = 0.001 * RATE as f64;
/// The time in which a stream comes back into step, when it is off by less.
const RECOVER: f64 = 10.0 * RATE as f64;
/// The most sound that waits for a slow ffmpeg: two minutes, 23 MB.
const MOST_WAITING: usize = 120 * RATE as usize;
/// What a piece counts for at least, so that tiny ones have a limit too, and
/// how many of them one look ahead reads.
const LEAST_PIECE: usize = 64;
const MOST_AHEAD: usize = 1024;
/// A stream without a new piece for this long has ended.
const ENDED: i64 = 250_000_000;
/// The most of the track that one call gives.
const MOST_TAKEN: i64 = RATE as i64;
/// Half the length of the filter of the resampler, in samples at the lower
/// of the two rates.
const TAPS: usize = 16;
/// Steps of the filter's table for each sample.
const PHASES: usize = 512;

/// From this peak on something is a sound, and what the guest plays below it
/// is idle: 10 steps of 16 bit, -70 dB of full scale. The dither of a guest's
/// mixer, and what its resampler leaves of silence, are one to three steps.
/// The quietest sounds that a person hears at a normal volume are louder.
const LOUD: f32 = 10.0 / 32768.0;
/// The most of the track that waits for the end of an idle stretch, one
/// minute: 12 MB. What is older is silence, should the video show it.
const MOST_UNDECIDED: usize = 60 * RATE as usize * FRAME_BYTES;

type Frame = [f32; 2];

/// One piece of what the guest plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// When it is played, in nanoseconds from the start of the recording.
    pub at: i64,
    /// Another number for each stream that the guest opens.
    pub stream: u32,
    pub rate: u32,
    pub frames: Vec<Frame>,
}

impl Piece {
    /// From when to when it is played, as offsets from the start of the
    /// recording, when a person can hear it.
    pub fn loud(&self) -> Option<(Duration, Duration)> {
        if self.rate == 0 || !self.frames.iter().flatten().any(|s| s.abs() >= LOUD) {
            return None;
        }
        let at = Duration::from_nanos(self.at.max(0) as u64);
        let length = self.frames.len() as u64 * 1_000_000_000 / u64::from(self.rate);
        Some((at, at + Duration::from_nanos(length)))
    }

    /// Its length in the track.
    fn length(&self) -> usize {
        let frames = self.frames.len() as u64 * u64::from(RATE) / u64::from(self.rate);
        (frames as usize).max(LEAST_PIECE)
    }
}

struct Waiting {
    piece: Piece,
    /// It came no faster than it plays. The time of a piece that follows
    /// another one at once, as in a burst after a stall, says nothing.
    leading: bool,
}

/// The stream that plays.
struct Run {
    stream: u32,
    rate: u32,
    resampler: Resampler,
    /// The frame of the track where the resampler goes on.
    next: i64,
    /// Frames of the stream still to leave out, since it was early. That is
    /// more than one piece of most guests.
    skip: usize,
}

/// See the module's documentation.
#[derive(Default)]
pub struct SoundTrack {
    waiting: VecDeque<Waiting>,
    run: Option<Run>,
    /// Pieces of the track, in order and without overlap.
    placed: VecDeque<(i64, Vec<Frame>)>,
    /// The length of all in `waiting` and `placed`.
    held: usize,
    /// The first frame of the track.
    origin: i64,
    /// The next frame that [`SoundTrack::take`] gives.
    taken: i64,
    lost: u64,
}

fn frame_of(nanoseconds: i64) -> f64 {
    nanoseconds as f64 * f64::from(RATE) / 1e9
}

impl SoundTrack {
    /// The track starts at `origin`, where the video does.
    pub fn start(&mut self, origin: Duration) {
        self.origin = frame_of(origin.as_nanos() as i64).round() as i64;
        self.taken = self.origin;
        self.trim();
    }

    /// The video has not started: what is older than a second will not be in
    /// the track.
    pub fn forget(&mut self, now: Duration) {
        let old = now.as_nanos() as i64 - 1_000_000_000;
        while let Some(w) = self.waiting.pop_front_if(|w| w.piece.at < old) {
            self.held -= w.piece.length();
        }
    }

    /// Frames that are not in the track, because ffmpeg was too slow or they
    /// came too late.
    pub fn lost(&self) -> u64 {
        self.lost
    }

    /// The guest plays `piece`. The pieces of a stream come in order.
    pub fn play(&mut self, piece: Piece) {
        if piece.rate == 0 || piece.frames.is_empty() {
            return;
        }
        if self.held + piece.length() > MOST_WAITING {
            self.lost += piece.length() as u64;
            return;
        }
        let leading = self.waiting.back().is_none_or(|last| {
            let last = &last.piece;
            let length = last.frames.len() as i64 * 1_000_000_000 / i64::from(last.rate);
            last.stream != piece.stream || piece.at - last.at >= length / 2
        });
        self.held += piece.length();
        self.waiting.push_back(Waiting { piece, leading });
    }

    /// The track up to [`HOLD`] before `now`, as S16LE, and at most one
    /// second of it.
    pub fn take(&mut self, now: Duration) -> Vec<u8> {
        let now_ns = now.as_nanos() as i64;
        while self
            .waiting
            .front()
            .is_some_and(|w| w.piece.at.saturating_add(LOOKAHEAD) <= now_ns)
        {
            self.place();
        }
        if self.waiting.is_empty()
            && let Some(run) = &self.run
            && (run.next as f64) < frame_of(now_ns - ENDED)
        {
            self.end_run();
        }
        let end = frame_of(now.saturating_sub(HOLD).as_nanos() as i64) as i64;
        self.cut(end)
    }

    /// The rest of the track up to its `length`, at most one second for each
    /// call. Empty when the track has that length.
    pub fn finish(&mut self, origin: Duration, length: Duration) -> Vec<u8> {
        while !self.waiting.is_empty() {
            self.place();
        }
        self.end_run();
        let start = frame_of(origin.as_nanos() as i64).round() as i64;
        self.cut(start + frame_of(length.as_nanos() as i64).round() as i64)
    }

    /// Give the first waiting piece its place.
    fn place(&mut self) {
        let front = &self.waiting[0].piece;
        let (stream, rate, at) = (front.stream, front.rate, front.at);
        // Where the piece belongs: the earliest place that a leading piece
        // of the next 100 ms gives it, since a time is only ever late.
        let mut before = 0;
        let mut place: Option<f64> = None;
        for w in self.waiting.iter().take(MOST_AHEAD) {
            let p = &w.piece;
            if p.stream != stream || p.rate != rate || p.at.saturating_sub(at) > LOOKAHEAD {
                break;
            }
            if w.leading {
                let here = frame_of(p.at) - before as f64 * f64::from(RATE) / f64::from(rate);
                place = Some(place.map_or(here, |place| place.min(here)));
            }
            before += p.frames.len();
        }
        let piece = self.waiting.pop_front().expect("a waiting piece").piece;
        self.held -= piece.length();
        let mut frames = piece.frames;

        if self
            .run
            .as_ref()
            .is_none_or(|run| run.stream != stream || run.rate != rate)
        {
            self.end_run();
            self.begin_run(stream, rate, place.unwrap_or(frame_of(at)));
        } else if let (Some(run), Some(place)) = (&mut self.run, place) {
            let late = place - (run.next as f64 + run.resampler.pending());
            if late > BREAK {
                self.end_run();
                self.begin_run(stream, rate, place);
            } else if late < -EARLY {
                run.skip = (-late * f64::from(rate) / f64::from(RATE)) as usize;
            } else if run.skip > 0 {
                // It is in step after them.
            } else if late.abs() > IN_STEP {
                run.resampler.stretch(late / RECOVER);
            } else {
                run.resampler.stretch(0.0);
            }
        }
        let run = self.run.as_mut().expect("a run");
        let skipped = run.skip.min(frames.len());
        frames.drain(..skipped);
        run.skip -= skipped;
        let out = run.resampler.push(&frames);
        let at = run.next;
        run.next += out.len() as i64;
        self.put(at, out);
    }

    fn begin_run(&mut self, stream: u32, rate: u32, at: f64) {
        // Never before the end of what is there.
        let end = self
            .placed
            .back()
            .map_or(i64::MIN, |(at, frames)| at + frames.len() as i64);
        self.run = Some(Run {
            stream,
            rate,
            resampler: Resampler::new(rate),
            next: (at.round() as i64).max(end),
            skip: 0,
        });
    }

    fn end_run(&mut self) {
        if let Some(run) = self.run.take() {
            let mut resampler = run.resampler;
            let out = resampler.end();
            self.put(run.next, out);
        }
    }

    fn put(&mut self, at: i64, frames: Vec<Frame>) {
        if frames.is_empty() {
            return;
        }
        self.held += frames.len();
        self.placed.push_back((at, frames));
        self.trim();
    }

    /// Leave out what lies before the next frame to give.
    fn trim(&mut self) {
        while let Some((at, frames)) = self.placed.front_mut() {
            let late = (self.taken - *at).clamp(0, frames.len() as i64) as usize;
            if late == 0 {
                return;
            }
            self.held -= late;
            let end = *at + late as i64;
            self.lost += (end - self.origin.max(*at)).max(0) as u64;
            if late == frames.len() {
                self.placed.pop_front();
            } else {
                frames.drain(..late);
                *at += late as i64;
                return;
            }
        }
    }

    /// The frames from the last call up to `end`.
    fn cut(&mut self, end: i64) -> Vec<u8> {
        let end = end.min(self.taken + MOST_TAKEN);
        let bytes = (end - self.taken).max(0) as usize * FRAME_BYTES;
        let mut out = Vec::with_capacity(bytes);
        while self.taken < end {
            let Some((at, frames)) = self.placed.front_mut().filter(|(at, _)| *at < end) else {
                out.resize(bytes, 0);
                self.taken = end;
                break;
            };
            // `trim` left nothing before `taken`.
            let silence = (*at - self.taken) as usize;
            out.resize(out.len() + silence * FRAME_BYTES, 0);
            let n = frames.len().min((end - *at) as usize);
            for frame in frames.drain(..n) {
                for sample in frame {
                    let sample = (sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
                    out.extend_from_slice(&sample.to_le_bytes());
                }
            }
            self.held -= n;
            *at += n as i64;
            self.taken = *at;
            if frames.is_empty() {
                self.placed.pop_front();
            }
        }
        out
    }
}

/// Cuts the track where the video is cut. It has no rounding that adds up:
/// after `n` frames of the video the sound is as long as they are.
pub struct Splice {
    fps: u32,
    /// The track from the frame `base` on, as S16LE.
    pcm: VecDeque<u8>,
    base: u64,
    /// The spans to come.
    spans: VecDeque<Span>,
    /// The next frame of the track that belongs into the file, and how many
    /// from there on do.
    next: u64,
    left: u64,
    /// The end of the last span begun, and the video's length with it.
    to: Option<u64>,
    video: u64,
}

impl Splice {
    /// The video starts with the interval `first`.
    pub fn new(fps: u32, first: u64) -> Self {
        Self {
            fps,
            pcm: VecDeque::new(),
            base: at_interval(first, fps),
            spans: VecDeque::new(),
            next: 0,
            left: 0,
            to: None,
            video: 0,
        }
    }

    /// The next of the track, and of what the video shows.
    pub fn push(&mut self, pcm: &[u8], spans: Vec<Span>) {
        self.pcm.extend(pcm);
        self.spans.extend(spans);
    }

    /// The sound of the file, as far as the track and the spans go.
    pub fn take(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while self.left > 0 || self.begin_span() {
            // What waited too long for its span.
            let gone = self.base.saturating_sub(self.next).min(self.left);
            self.give_silence(gone, &mut out);
            self.drop_to(self.next);
            let there = (self.pcm.len() / FRAME_BYTES) as u64;
            if self.left > 0 && there == 0 {
                break;
            }
            let frames = self.left.min(there);
            out.extend(self.pcm.drain(..frames as usize * FRAME_BYTES));
            self.base += frames;
            self.next += frames;
            self.left -= frames;
        }
        let over = self.pcm.len().saturating_sub(MOST_UNDECIDED);
        self.drop_to(self.base + (over / FRAME_BYTES) as u64);
        out
    }

    /// The track has ended: what the video has beyond it is silence.
    pub fn finish(&mut self) -> Vec<u8> {
        let mut out = self.take();
        while self.left > 0 || self.begin_span() {
            self.give_silence(self.left, &mut out);
        }
        out
    }

    fn give_silence(&mut self, frames: u64, out: &mut Vec<u8>) {
        out.resize(out.len() + frames as usize * FRAME_BYTES, 0);
        self.next += frames;
        self.left -= frames;
    }

    fn begin_span(&mut self) -> bool {
        let Some(span) = self.spans.pop_front() else {
            return false;
        };
        if self.to != Some(span.from) {
            self.next = at_interval(span.from, self.fps);
        }
        self.to = Some(span.to);
        let before = at_interval(self.video, self.fps);
        self.video += span.to - span.from;
        self.left = at_interval(self.video, self.fps) - before;
        true
    }

    /// Leave out the track before `frame`.
    fn drop_to(&mut self, frame: u64) {
        let frames = frame.saturating_sub(self.base);
        let frames = frames.min((self.pcm.len() / FRAME_BYTES) as u64);
        self.pcm.drain(..frames as usize * FRAME_BYTES);
        self.base += frames;
    }
}

/// The frame of the track at which `interval` of the video starts.
fn at_interval(interval: u64, fps: u32) -> u64 {
    (interval * u64::from(RATE) + u64::from(fps) / 2) / u64::from(fps)
}

/// A resampler with a windowed sinc filter whose ratio can change at any
/// frame without a step in the sound. At the rate of the track, and in step,
/// it gives each frame as it is.
struct Resampler {
    /// Frames of the stream for each frame of the track, without a stretch.
    base: f64,
    step: f64,
    /// The width of the filter against that of the lower rate.
    cutoff: f64,
    /// Half the length of the filter in frames of the stream.
    half: usize,
    table: Vec<f32>,
    history: Vec<Frame>,
    /// Where in `history` the next frame of the track lies.
    position: f64,
}

impl Resampler {
    fn new(rate: u32) -> Self {
        let base = f64::from(rate) / f64::from(RATE);
        let cutoff = (1.0 / base).min(1.0);
        let half = (TAPS as f64 / cutoff).ceil() as usize;
        let table = (0..=TAPS * PHASES + 1)
            .map(|i| {
                let x = i as f64 / PHASES as f64;
                if i == 0 {
                    return 1.0;
                }
                if x >= TAPS as f64 {
                    return 0.0;
                }
                let pi = std::f64::consts::PI;
                let (w, x) = (pi * x / TAPS as f64, pi * x);
                let window = 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                (x.sin() / x * window) as f32
            })
            .collect();
        Self {
            base,
            step: base,
            cutoff,
            half,
            table,
            history: vec![[0.0; 2]; half],
            position: half as f64,
        }
    }

    /// Give more of the track for each frame of the stream, by this part.
    fn stretch(&mut self, by: f64) {
        self.step = self.base * (1.0 - by);
    }

    /// The frames of the track between the next one and that of the next
    /// frame of the stream.
    fn pending(&self) -> f64 {
        (self.history.len() as f64 - self.position) / self.step
    }

    fn push(&mut self, frames: &[Frame]) -> Vec<Frame> {
        self.history.extend_from_slice(frames);
        self.run(self.history.len() as f64 - self.half as f64)
    }

    /// The last frames, which waited for ones after them.
    fn end(&mut self) -> Vec<Frame> {
        let end = self.history.len() as f64;
        self.history
            .resize(self.history.len() + self.half, [0.0; 2]);
        self.run(end)
    }

    fn run(&mut self, end: f64) -> Vec<Frame> {
        let mut out = Vec::new();
        while self.position < end {
            let first = (self.position as usize + 1).saturating_sub(self.half);
            let last = (self.position as usize + self.half).min(self.history.len() - 1);
            let mut sum = [0.0f32; 2];
            for (i, frame) in self.history[first..=last].iter().enumerate() {
                let x = ((first + i) as f64 - self.position).abs() * self.cutoff;
                let x = (x * PHASES as f64).min((TAPS * PHASES) as f64);
                let (at, part) = (x as usize, x.fract() as f32);
                let k = self.table[at] + (self.table[at + 1] - self.table[at]) * part;
                sum[0] += frame[0] * k;
                sum[1] += frame[1] * k;
            }
            out.push(sum.map(|s| s * self.cutoff as f32));
            self.position += self.step;
        }
        let used = (self.position as usize).saturating_sub(self.half);
        let used = used.min(self.history.len());
        self.history.drain(..used);
        self.position -= used as f64;
        out
    }
}

#[cfg(test)]
mod tests;
