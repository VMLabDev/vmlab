//! The way in for the microphone of the guest: PCM that a client of the
//! display server gives in the place of the host's microphone.
//!
//! [`TapHost`](super::tap::TapHost) wraps each capture stream that a sound
//! device opens, and a device opens one only when the machine has a
//! microphone (audio plan D1). While a client is plugged in, the guest hears
//! this client and nothing of the host. Without one it hears the host as
//! before.
//!
//! The device side never waits: the client's PCM crosses a lock-free ring,
//! and a [`Line`] evens out the network and the other clock.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use vmlab_hv_display::{Capture, Message, MicrophoneFeed, MicrophoneInput, SoundEncoding};

use super::line::{Frame, Line, decode, encode};
use super::ring::SpscRing;
use super::{AudioFormat, CaptureSource, SampleFormat};

/// A frame in the ring: two samples of 32 bits. A piece of another format
/// than the present one can then never shift the bytes of the next.
const FRAME: usize = 8;
/// More than a third of a second at 48 kHz. The line has the rest.
const RING: usize = 16_384 * FRAME;

/// What the clients of one machine give to its microphone.
#[derive(Default)]
pub struct Microphone {
    /// Made for the first client.
    ring: OnceLock<SpscRing>,
    plugged: AtomicBool,
    wanted: Mutex<Option<Capture>>,
    streams: AtomicU32,
    /// The stream that may read the ring.
    current: AtomicU32,
}

impl Microphone {
    /// A capture stream of the guest, in front of the host's own.
    pub fn stream(
        self: &Arc<Self>,
        format: AudioFormat,
        host: Box<dyn CaptureSource>,
    ) -> Box<dyn CaptureSource> {
        let number = self.streams.fetch_add(1, Ordering::Relaxed) + 1;
        let encoding = match format.sample_format {
            SampleFormat::S16Le => SoundEncoding::S16Le,
            SampleFormat::F32Le => SoundEncoding::F32Le,
        };
        let mut wanted = self.wanted.lock();
        *wanted = Some(Capture {
            stream: number,
            rate: format.rate,
            channels: u32::from(format.channels),
            encoding,
        });
        self.current.store(number, Ordering::Release);
        drop(wanted);
        Box::new(Stream {
            host,
            microphone: self.clone(),
            number,
            format,
            line: Line::new(format.rate),
            time_ns: 0,
            bytes: vec![0; 1024 * FRAME],
            frames: Vec::with_capacity(1024),
        })
    }
}

impl MicrophoneInput for Microphone {
    fn plug(self: Arc<Self>) -> Option<Box<dyn MicrophoneFeed>> {
        self.ring
            .get_or_init(|| SpscRing::with_capacity_bytes(RING));
        let is_free = !self.plugged.swap(true, Ordering::AcqRel);
        is_free.then(|| {
            Box::new(Feed {
                microphone: self,
                giving: Mutex::default(),
            }) as Box<dyn MicrophoneFeed>
        })
    }
}

/// The one client that is plugged in.
struct Feed {
    microphone: Arc<Microphone>,
    /// Held while the ring is filled: it takes one producer.
    giving: Mutex<Vec<Frame>>,
}

impl MicrophoneFeed for Feed {
    fn wanted(&self) -> Option<Capture> {
        *self.microphone.wanted.lock()
    }

    fn give(&self, sound: Message) {
        let Message::Sound {
            stream,
            rate,
            channels,
            encoding,
            pcm,
            ..
        } = sound
        else {
            return;
        };
        let given = Capture {
            stream,
            rate,
            channels,
            encoding,
        };
        // What was on its way when the guest opened another stream.
        if self.wanted() != Some(given) {
            return;
        }
        let Some(ring) = self.microphone.ring.get() else {
            return;
        };
        let format = AudioFormat {
            sample_format: match encoding {
                SoundEncoding::S16Le => SampleFormat::S16Le,
                SoundEncoding::F32Le => SampleFormat::F32Le,
            },
            channels: channels as u8,
            rate,
        };
        let mut frames = self.giving.lock();
        frames.clear();
        decode(format, &pcm, &mut frames);
        for part in frames.chunks(1024) {
            let bytes: Vec<u8> = part
                .iter()
                .flatten()
                .flat_map(|sample| sample.to_le_bytes())
                .collect();
            ring.push_drop_oldest(&bytes);
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.microphone.plugged.store(false, Ordering::Release);
    }
}

struct Stream {
    host: Box<dyn CaptureSource>,
    microphone: Arc<Microphone>,
    number: u32,
    format: AudioFormat,
    line: Line,
    time_ns: u64,
    bytes: Vec<u8>,
    frames: Vec<Frame>,
}

impl Stream {
    fn is_plugged(&self) -> bool {
        self.microphone.plugged.load(Ordering::Acquire)
    }

    /// Moves what has come from the ring into the line.
    fn fill(&mut self) {
        if self.microphone.current.load(Ordering::Acquire) != self.number {
            return;
        }
        let Some(ring) = self.microphone.ring.get() else {
            return;
        };
        loop {
            let length = ring.pop_max(&mut self.bytes);
            if length == 0 {
                return;
            }
            self.frames.clear();
            let frames = self.bytes[..length]
                .as_chunks::<FRAME>()
                .0
                .iter()
                .map(|frame| {
                    let sample = |at: usize| {
                        f32::from_le_bytes([frame[at], frame[at + 1], frame[at + 2], frame[at + 3]])
                    };
                    [sample(0), sample(4)]
                });
            self.frames.extend(frames);
            self.line.push(self.time_ns, &self.frames);
            let bytes = self.frames.len() * self.format.frame_bytes();
            self.time_ns += self.format.nanoseconds(bytes);
        }
    }
}

impl CaptureSource for Stream {
    fn read_period(&mut self, out: &mut [u8]) {
        // The host's stream goes on, so that it is at the present when the
        // client goes away.
        self.host.read_period(out);
        self.fill();
        if !self.is_plugged() && !self.line.is_playing() {
            return;
        }
        // After the client has gone its last sound fades out first.
        let size = self.format.frame_bytes();
        for part in out.chunks_mut(1024 * size) {
            self.frames.clear();
            self.frames.resize(part.len() / size, [0.0; 2]);
            self.line.pull(&mut self.frames);
            encode(self.format, &self.frames, part);
        }
    }

    fn latency_bytes(&self) -> usize {
        match self.is_plugged() {
            true => {
                let frames = self.line.delay() * f64::from(self.format.rate);
                frames as usize * self.format.frame_bytes()
            }
            false => self.host.latency_bytes(),
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let mut wanted = self.microphone.wanted.lock();
        if wanted.is_some_and(|wanted| wanted.stream == self.number) {
            *wanted = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::HostAudio;
    use super::super::recording::RecordingHost;
    use super::super::tap::TapHost;
    use super::*;

    const FORMAT: AudioFormat = AudioFormat {
        sample_format: SampleFormat::S16Le,
        channels: 1,
        rate: 48_000,
    };

    fn sound(wanted: Capture, value: i16, frames: usize) -> Message {
        Message::Sound {
            time_ns: 0,
            stream: wanted.stream,
            rate: wanted.rate,
            channels: wanted.channels,
            encoding: wanted.encoding,
            pcm: value.to_le_bytes().repeat(frames),
        }
    }

    fn read(source: &mut dyn CaptureSource, frames: usize) -> Vec<i16> {
        let mut pcm = vec![0; frames * 2];
        source.read_period(&mut pcm);
        pcm.as_chunks::<2>()
            .0
            .iter()
            .map(|sample| i16::from_le_bytes(*sample))
            .collect()
    }

    #[test]
    fn a_client_takes_the_place_of_the_host_until_it_goes() {
        let script = vec![7i16.to_le_bytes().repeat(48); 400];
        let host = TapHost::new(Arc::new(RecordingHost::with_capture_script(script)));
        let microphone = host.microphone();
        let feed = microphone.clone().plug().unwrap();
        assert!(microphone.clone().plug().is_none(), "only one at a time");
        assert_eq!(feed.wanted(), None, "the guest does not record");

        let mut source = host.open_capture(FORMAT).unwrap();
        let wanted = feed.wanted().unwrap();
        assert_eq!((wanted.rate, wanted.channels), (48_000, 1));
        assert_eq!(read(&mut *source, 48), [0; 48], "nothing of the host");
        let mut heard = Vec::new();
        for _ in 0..100 {
            feed.give(sound(wanted, 1000, 48));
            heard.extend(read(&mut *source, 48));
        }
        assert!(
            heard[2400..]
                .iter()
                .all(|value| (999..=1001).contains(value))
        );

        drop(feed);
        let rest: Vec<i16> = (0..50).flat_map(|_| read(&mut *source, 48)).collect();
        assert!(rest[1200..].iter().all(|value| *value == 7), "the host");
        let feed = microphone.plug().unwrap();
        drop(source);
        assert_eq!(feed.wanted(), None);
    }

    #[test]
    fn what_was_for_an_older_stream_is_not_heard() {
        let host = TapHost::new(Arc::new(RecordingHost::new()));
        let feed = host.microphone().plug().unwrap();
        let old = host.open_capture(FORMAT).unwrap();
        let first = feed.wanted().unwrap();
        let mut new = host.open_capture(FORMAT).unwrap();
        drop(old);
        assert_ne!(feed.wanted().unwrap().stream, first.stream);
        feed.give(sound(first, 1000, 4800));
        for _ in 0..20 {
            assert_eq!(read(&mut *new, 48), [0; 48]);
        }
    }
}
