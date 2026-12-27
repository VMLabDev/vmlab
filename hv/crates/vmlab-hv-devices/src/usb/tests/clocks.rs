//! The USB sound device against a sound server whose clock is not that of
//! the packets (card #3489), in made-up time: a source, a queue, a resampler
//! and a callback, each at its own times.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::DeviceError;
use crate::audio::follow::{Follow, MAX_SPEED};
use crate::audio::{AudioFormat, CaptureSource, HostAudio, PlaybackSink};
use crate::usb::{SetupPacket, UsbAudio, UsbDevice, UsbTransfer};

const RATE: f64 = 48_000.0;
const PACKET: u32 = 48;
const QUANTUM: f64 = 256.0;
const STREAM: f64 = 600.0;
/// The sink is away from here on, and for this long.
const AWAY: f64 = 300.0;
const GONE: f64 = 3.0;
/// The time in which the control settles after a start and after `GONE`.
const SETTLE: f64 = 40.0;

/// The queue of one stream: runs of frames, each with the number of its
/// first frame.
#[derive(Default)]
struct Queue {
    runs: VecDeque<(u32, u32)>,
    queued: usize,
    reserve: usize,
    follow: Follow,
    /// The frames that the resampler read, with their fraction.
    read: f64,
    pull: usize,
}

type Shared = Arc<Mutex<Queue>>;

/// Hands out the queue of the stream that was opened last.
#[derive(Clone, Default)]
struct Server(Arc<Mutex<Shared>>);

struct Sink(Shared);

impl HostAudio for Server {
    fn name(&self) -> &'static str {
        "clocks"
    }
    fn open_playback(&self, _: AudioFormat) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        unreachable!("the packets have a clock of their own")
    }
    fn open_following(
        &self,
        _: AudioFormat,
        reserve: usize,
    ) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        let queue = Shared::default();
        queue.lock().unwrap().pull = QUANTUM as usize;
        queue.lock().unwrap().reserve = reserve / 4;
        *self.0.lock().unwrap() = queue.clone();
        Ok(Box::new(Sink(queue)))
    }
    fn open_capture(&self, _: AudioFormat) -> Result<Box<dyn CaptureSource>, DeviceError> {
        unreachable!()
    }
}

impl PlaybackSink for Sink {
    fn write_period(&mut self, pcm: &[u8]) {
        let frame = |at: usize| u32::from_le_bytes(pcm[at..at + 4].try_into().unwrap());
        let mut queue = self.0.lock().unwrap();
        queue.runs.push_back((frame(0), PACKET));
        queue.queued += PACKET as usize;
    }
    fn latency_bytes(&self) -> usize {
        self.0.lock().unwrap().queued * 4
    }
    fn queue_limit_bytes(&self) -> Option<usize> {
        let queue = self.0.lock().unwrap();
        Some((queue.pull + queue.reserve + queue.follow.grown(RATE as u32)) * 4)
    }
}

/// What the callbacks of one stream saw.
#[derive(Default)]
struct Seen {
    next: Option<u32>,
    /// The times of silence, and of frames that are missing or repeated.
    breaks: Vec<f64>,
    /// The time, the frames over or under the aim, and the speed.
    states: Vec<(f64, f64, f64)>,
}

impl Seen {
    fn callback(&mut self, queue: &mut Queue, now: f64) {
        let before = queue.read.floor();
        queue.read += QUANTUM * (1.0 + queue.follow.speed());
        let requested = (queue.read.floor() - before) as usize;
        queue.pull = requested;
        let aim = requested + queue.reserve + queue.follow.grown(RATE as u32);
        let distance = queue.queued as f64 - aim as f64;
        let take = queue
            .follow
            .take(queue.queued, requested, queue.reserve, RATE as u32);
        let mut whole = take.frames == requested;
        let mut left = take.frames as u32;
        queue.queued -= take.frames;
        while left != 0 {
            let run = queue.runs.front_mut().unwrap();
            whole &= self.next.is_none_or(|next| next == run.0);
            let n = left.min(run.1);
            *run = (run.0 + n, run.1 - n);
            self.next = Some(run.0);
            left -= n;
            if run.1 == 0 {
                queue.runs.pop_front();
            }
        }
        if !whole {
            self.breaks.push(now);
        }
        self.states.push((now, distance, queue.follow.speed()));
    }
}

/// The times at which packets are late: up to 0.7 ms, and one in `rare` up
/// to `most`.
struct Lateness {
    random: u64,
    rare: u64,
    most: f64,
}

/// As measured with macOS on a host with a load of 9 to 21, but more often:
/// of 1,374,000 packets there 2 came over 3.3 ms late (card #3489).
const QUIET: Lateness = Lateness {
    random: 0x3489,
    rare: 0x4000,
    most: 0.0033,
};

impl Lateness {
    fn next(&mut self) -> f64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        let part = (self.random % 1000) as f64 / 1000.0;
        let rare = (self.random >> 20).is_multiple_of(self.rare);
        part * if rare { self.most } else { 0.0007 }
    }
}

fn set_interface(device: &mut UsbAudio, setting: u8) {
    let request = SetupPacket::from_bytes([1, 11, setting, 0, 1, 0, 0, 0]);
    while device.control(request, &[]) == UsbTransfer::Nak {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// One stream of `seconds`. The clock of the sink is `ppm` millionths faster
/// than that of the packets.
fn play(
    device: &mut UsbAudio,
    server: &Server,
    ppm: f64,
    seconds: f64,
    mut lateness: Lateness,
) -> Seen {
    set_interface(device, 1);
    let queue = server.0.lock().unwrap().clone();
    let mut seen = Seen::default();
    let quantum = QUANTUM / RATE / (1.0 + ppm * 1e-6);
    let mut callbacks = 0u32;
    let mut packet = [0; PACKET as usize * 4];
    for n in 0..(seconds * RATE) as u32 / PACKET {
        let now = f64::from(n) * 0.001 + lateness.next();
        loop {
            let at = 0.0021 + f64::from(callbacks) * quantum;
            if at > now {
                break;
            }
            callbacks += 1;
            if !(AWAY..AWAY + GONE).contains(&at) {
                seen.callback(&mut queue.lock().unwrap(), at);
            }
        }
        packet[..4].copy_from_slice(&(n * PACKET).to_le_bytes());
        assert_eq!(
            device.transfer(1, &packet, packet.len()),
            UsbTransfer::Out(packet.len())
        );
    }
    set_interface(device, 0);
    seen
}

/// Ten minutes, with a sink that goes away in the middle, after a short
/// sound that the guest stopped.
fn ten_minutes(ppm: f64) {
    let server = Server::default();
    let mut device = UsbAudio::new("s", Arc::new(server.clone()));
    device.control(SetupPacket::from_bytes([0, 9, 1, 0, 0, 0, 0, 0]), &[]);
    play(&mut device, &server, ppm, 5.0, QUIET);
    let seen = play(&mut device, &server, ppm, STREAM, QUIET);

    let settling = |at: f64| at < SETTLE || (AWAY..AWAY + GONE + SETTLE).contains(&at);
    // A start and a return each have one gap. Between clocks that are within
    // 100 millionths there is no other, not while the control settles.
    let early: Vec<f64> = seen
        .breaks
        .iter()
        .copied()
        .filter(|&at| !(at < 0.02 || (AWAY - 0.1..AWAY + GONE + 0.1).contains(&at)))
        .collect();
    assert!(
        early.iter().all(|&at| settling(at)),
        "{ppm}: breaks at {early:?}"
    );
    assert!(ppm.abs() > 100.0 || early.is_empty(), "{ppm}: {early:?}");

    let settled = || seen.states.iter().filter(|s| !settling(s.0));
    let span = |values: &mut dyn Iterator<Item = f64>| {
        values.fold((f64::MAX, f64::MIN), |(low, high), v| {
            (low.min(v), high.max(v))
        })
    };
    // Below the aim by no more than the latest packet, the phase of the
    // packets against the callbacks and one step of the aim, and above it by
    // that phase and what an aim that shrinks leaves.
    let fill = span(&mut settled().map(|s| s.1));
    assert!(fill.0 > -300.0 && fill.1 < 100.0, "{ppm}: {fill:?}");
    // The rate is that of the source: a faster sink reads less. It leaves it
    // while the aim moves.
    let speeds = span(&mut settled().map(|s| s.2 * 1e6));
    let mut sorted: Vec<f64> = settled().map(|s| s.2 * 1e6).collect();
    sorted.sort_by(f64::total_cmp);
    let speed = sorted[sorted.len() / 2];
    assert!((speed + ppm).abs() < 60.0, "{ppm}: {speed}");
    let steps = seen.states.windows(2).map(|w| (w[1].2 - w[0].2).abs());
    let step = steps.fold(0.0, f64::max) * 1e6;
    let most = seen.states.iter().map(|s| s.2.abs()).fold(0.0, f64::max);
    assert!(most <= MAX_SPEED && step < 60.0, "{ppm}: {most} {step}");
    let late = |from: f64, to: f64| {
        let far = seen
            .states
            .iter()
            .rev()
            .find(|s| (from..to).contains(&s.0) && (s.2 * 1e6 + ppm).abs() > 60.0);
        far.map_or(0.0, |s| s.0 - from)
    };
    let first = span(
        &mut seen
            .states
            .iter()
            .filter(|s| (0.1..SETTLE).contains(&s.0))
            .map(|s| s.1),
    );
    eprintln!(
        "{ppm:>6} ppm: settled fill {:.0}..{:.0} speed {:.1}..{:.1} ppm; at the start fill {:.0}..{:.0}, settled after {:.1} s, after the return {:.1} s; most {:.0} ppm, step {:.2} ppm a callback, breaks {}",
        fill.0,
        fill.1,
        speeds.0,
        speeds.1,
        first.0,
        first.1,
        late(0.0, SETTLE),
        late(AWAY + GONE, STREAM),
        most * 1e6,
        step,
        seen.breaks.len()
    );
}

#[test]
fn ten_minutes_with_one_clock() {
    ten_minutes(0.0);
}

#[test]
fn ten_minutes_with_a_sink_100_millionths_faster() {
    ten_minutes(100.0);
}

#[test]
fn ten_minutes_with_a_sink_100_millionths_slower() {
    ten_minutes(-100.0);
}

#[test]
fn ten_minutes_with_a_sink_1000_millionths_faster() {
    ten_minutes(1000.0);
}

#[test]
fn ten_minutes_with_a_sink_1000_millionths_slower() {
    ten_minutes(-1000.0);
}

/// A source on a loaded host, with a packet up to 9 ms late about each half
/// a second, half of them later than the aim of a quiet host holds: some
/// 100 in the last 100 s. The aim grows until nearly none breaks the sound.
#[test]
fn an_aim_that_grows_holds_a_source_that_is_often_late() {
    let server = Server::default();
    let mut device = UsbAudio::new("s", Arc::new(server.clone()));
    device.control(SetupPacket::from_bytes([0, 9, 1, 0, 0, 0, 0, 0]), &[]);
    let often = Lateness {
        random: 0x3523,
        rare: 512,
        most: 0.009,
    };
    let seen = play(&mut device, &server, 0.0, 120.0, often);
    let queue = server.0.lock().unwrap().clone();
    let grown = queue.lock().unwrap().follow.grown(RATE as u32);
    let after = seen.breaks.iter().filter(|&&at| at > 20.0).count();
    eprintln!(
        "breaks {}, after 20 s {after}, the aim grew by {grown}",
        seen.breaks.len()
    );
    assert!(grown > 288 && seen.breaks.len() > after && after <= 2);
}
