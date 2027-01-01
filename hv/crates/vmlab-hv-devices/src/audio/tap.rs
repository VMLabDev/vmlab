//! The way out for what the guest plays: a copy of the PCM on its way from
//! the sound device to the sound server of the host.
//!
//! [`TapHost`] wraps the backend of a machine, the null backend too, so the
//! copy is the same on a host with PipeWire, with PulseAudio and with
//! neither, and the volume of the user does not change it. Capture streams
//! go past it into [`super::microphone`]: the microphone is never copied.
//!
//! The copy goes into a ring of [`SLOTS`] records in the [`Tap`]. The device
//! writes it without a lock, an allocation or a wait, and nobody can hold it
//! up: each [`Taker`] has its own place in the ring, and one that is too
//! slow finds its records overwritten and counts them as lost. Without a
//! taker the device reads one atomic number and copies nothing.
//!
//! Each record says when its first frame is played: the monotonic clock of
//! the host at the write, plus what the sink had queued. So a taker needs
//! no other message for silence, a break of the stream or its end.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::{Arc, OnceLock};

use vmlab_hv_display::{Message, SoundEncoding, SoundSource, SoundTaker};

use super::microphone::Microphone;
use super::{AudioError, AudioFormat, CaptureSource, HostAudio, PlaybackSink, SampleFormat};
use crate::virtio::gpu::monotonic_ns;

/// The records of the ring, 8 MB in all: more than one second of sound. The
/// USB sound device writes 1000 periods in a second, and the HDA of a Windows
/// guest about 1500.
const SLOTS: usize = 2048;
const SLOT_WORDS: usize = 1024;
/// The most PCM of one record: 512 frames of any format, as much as the
/// devices write at once. A longer period takes several.
const SLOT_BYTES: usize = SLOT_WORDS * 4;

/// One record behind a sequence number: odd while it is written, and
/// `2 * index + 2` when it holds the record `index`.
struct Slot {
    seq: AtomicU64,
    time_ns: AtomicU64,
    stream: AtomicU32,
    rate: AtomicU32,
    /// Bits 0 to 15: the bytes of PCM. 16 to 23: channels. 24: F32.
    shape: AtomicU32,
    pcm: [AtomicU32; SLOT_WORDS],
}

/// What the takers of one machine read.
#[derive(Default)]
pub struct Tap {
    /// Made for the first taker: a machine that nobody listens to has none.
    slots: OnceLock<Box<[Slot]>>,
    /// The records written so far.
    head: AtomicU64,
    takers: AtomicUsize,
    streams: AtomicU32,
    writing: AtomicBool,
}

impl Tap {
    fn heard(&self) -> bool {
        self.takers.load(Ordering::Acquire) != 0
    }

    /// Copy `pcm`, whose first frame is played at `time_ns`.
    fn put(&self, stream: u32, format: AudioFormat, time_ns: u64, pcm: &[u8]) {
        let Some(slots) = self.slots.get() else {
            return;
        };
        // A machine has one sound device, which writes one stream at a time.
        // Should two ever meet here, the second loses its period.
        if self.writing.swap(true, Ordering::Acquire) {
            return;
        }
        for (i, part) in pcm.chunks(SLOT_BYTES).enumerate() {
            let index = self.head.load(Ordering::Relaxed);
            let slot = &slots[index as usize % SLOTS];
            slot.seq.store(2 * index + 1, Ordering::Relaxed);
            fence(Ordering::Release);
            let time = time_ns + format.nanoseconds(i * SLOT_BYTES);
            slot.time_ns.store(time, Ordering::Relaxed);
            slot.stream.store(stream, Ordering::Relaxed);
            slot.rate.store(format.rate, Ordering::Relaxed);
            let float = u32::from(format.sample_format == SampleFormat::F32Le);
            slot.shape.store(
                part.len() as u32 | u32::from(format.channels) << 16 | float << 24,
                Ordering::Relaxed,
            );
            for (word, bytes) in slot.pcm.iter().zip(part.chunks(4)) {
                let mut le = [0; 4];
                le[..bytes.len()].copy_from_slice(bytes);
                word.store(u32::from_le_bytes(le), Ordering::Relaxed);
            }
            slot.seq.store(2 * index + 2, Ordering::Release);
            self.head.store(index + 1, Ordering::Release);
        }
        self.writing.store(false, Ordering::Release);
    }

    /// Hear everything that the guest plays from now on.
    pub fn taker(self: &Arc<Self>) -> Taker {
        self.slots.get_or_init(|| {
            (0..SLOTS)
                .map(|_| Slot {
                    seq: AtomicU64::new(0),
                    time_ns: AtomicU64::new(0),
                    stream: AtomicU32::new(0),
                    rate: AtomicU32::new(0),
                    shape: AtomicU32::new(0),
                    pcm: [const { AtomicU32::new(0) }; SLOT_WORDS],
                })
                .collect()
        });
        let next = self.head.load(Ordering::Acquire);
        self.takers.fetch_add(1, Ordering::AcqRel);
        Taker {
            tap: self.clone(),
            next,
            lost: 0,
        }
    }
}

impl SoundSource for Tap {
    fn listen(self: Arc<Self>) -> Box<dyn SoundTaker> {
        Box::new(self.taker())
    }
}

/// One listener of a [`Tap`], with its own place in the ring.
pub struct Taker {
    tap: Arc<Tap>,
    next: u64,
    lost: u64,
}

impl SoundTaker for Taker {
    fn next(&mut self) -> Option<Message> {
        let slots = self.tap.slots.get()?;
        loop {
            let head = self.tap.head.load(Ordering::Acquire);
            if self.next == head {
                return None;
            }
            if head - self.next > SLOTS as u64 {
                // Go on in the middle of the ring: at its end the device
                // would overwrite the next record too.
                let next = head - SLOTS as u64 / 2;
                self.lost += next - self.next;
                self.next = next;
            }
            let index = self.next;
            let slot = &slots[index as usize % SLOTS];
            self.next += 1;
            let whole = 2 * index + 2;
            if slot.seq.load(Ordering::Acquire) == whole {
                let shape = slot.shape.load(Ordering::Relaxed);
                let bytes = (shape as usize & 0xffff).min(SLOT_BYTES);
                let mut pcm: Vec<u8> = slot.pcm[..bytes.div_ceil(4)]
                    .iter()
                    .flat_map(|word| word.load(Ordering::Relaxed).to_le_bytes())
                    .collect();
                pcm.truncate(bytes);
                let message = Message::Sound {
                    time_ns: slot.time_ns.load(Ordering::Relaxed),
                    stream: slot.stream.load(Ordering::Relaxed),
                    rate: slot.rate.load(Ordering::Relaxed),
                    channels: shape >> 16 & 0xff,
                    encoding: if shape >> 24 == 0 {
                        SoundEncoding::S16Le
                    } else {
                        SoundEncoding::F32Le
                    },
                    pcm,
                };
                fence(Ordering::Acquire);
                if slot.seq.load(Ordering::Relaxed) == whole {
                    return Some(message);
                }
            }
            // The device was faster and has overwritten the record.
            self.lost += 1;
        }
    }

    fn lost(&mut self) -> u64 {
        std::mem::take(&mut self.lost)
    }
}

impl Drop for Taker {
    fn drop(&mut self) {
        self.tap.takers.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A backend whose playback streams a [`Tap`] hears, and whose microphone a
/// client can replace.
pub struct TapHost {
    host: Arc<dyn HostAudio>,
    tap: Arc<Tap>,
    microphone: Arc<Microphone>,
}

impl TapHost {
    pub fn new(host: Arc<dyn HostAudio>) -> Self {
        Self {
            host,
            tap: Arc::default(),
            microphone: Arc::default(),
        }
    }

    pub fn microphone(&self) -> Arc<Microphone> {
        self.microphone.clone()
    }

    pub fn tap(&self) -> Arc<Tap> {
        self.tap.clone()
    }

    fn sink(&self, format: AudioFormat, sink: Box<dyn PlaybackSink>) -> Box<dyn PlaybackSink> {
        Box::new(TapSink {
            sink,
            tap: self.tap.clone(),
            stream: self.tap.streams.fetch_add(1, Ordering::Relaxed),
            format,
        })
    }
}

impl HostAudio for TapHost {
    fn name(&self) -> &'static str {
        self.host.name()
    }
    fn open_playback(&self, format: AudioFormat) -> Result<Box<dyn PlaybackSink>, AudioError> {
        Ok(self.sink(format, self.host.open_playback(format)?))
    }
    fn open_following(
        &self,
        format: AudioFormat,
        reserve: usize,
    ) -> Result<Box<dyn PlaybackSink>, AudioError> {
        Ok(self.sink(format, self.host.open_following(format, reserve)?))
    }
    fn open_capture(&self, format: AudioFormat) -> Result<Box<dyn CaptureSource>, AudioError> {
        let host = self.host.open_capture(format)?;
        Ok(self.microphone.stream(format, host))
    }
}

struct TapSink {
    sink: Box<dyn PlaybackSink>,
    tap: Arc<Tap>,
    stream: u32,
    format: AudioFormat,
}

impl TapSink {
    /// When a period written now is played.
    fn time(&self) -> u64 {
        monotonic_ns() + self.format.nanoseconds(self.sink.queued_bytes())
    }
}

impl PlaybackSink for TapSink {
    fn write_period(&mut self, pcm: &[u8]) {
        let time = self.tap.heard().then(|| self.time());
        self.sink.write_period(pcm);
        if let Some(time) = time {
            self.tap.put(self.stream, self.format, time, pcm);
        }
    }
    fn write_period_with(
        &mut self,
        len: usize,
        fill: &mut dyn FnMut(&mut [u8]) -> Result<(), AudioError>,
    ) -> Result<(), AudioError> {
        if !self.tap.heard() {
            return self.sink.write_period_with(len, fill);
        }
        let mut time = self.time();
        let (tap, stream, format) = (&self.tap, self.stream, self.format);
        self.sink.write_period_with(len, &mut |out| {
            fill(out)?;
            tap.put(stream, format, time, out);
            time += format.nanoseconds(out.len());
            Ok(())
        })
    }
    fn latency_bytes(&self) -> usize {
        self.sink.latency_bytes()
    }
    fn queued_bytes(&self) -> usize {
        self.sink.queued_bytes()
    }
    fn queue_limit_bytes(&self) -> Option<usize> {
        self.sink.queue_limit_bytes()
    }
    fn room_bytes(&self) -> Option<usize> {
        self.sink.room_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::super::null::NullHost;
    use super::super::recording::RecordingHost;
    use super::*;

    const FORMAT: AudioFormat = AudioFormat {
        sample_format: SampleFormat::S16Le,
        channels: 2,
        rate: 48_000,
    };

    fn pcm(taker: &mut Taker) -> Vec<u8> {
        let mut all = Vec::new();
        while let Some(Message::Sound { pcm, .. }) = taker.next() {
            all.extend(pcm);
        }
        all
    }

    #[test]
    fn two_takers_hear_what_the_null_backend_discards() {
        let host = TapHost::new(Arc::new(NullHost));
        assert_eq!(host.name(), "null");
        let mut sink = host.open_playback(FORMAT).unwrap();
        sink.write_period(&[9; 64]);
        assert!(host.tap.slots.get().is_none(), "no copy without a taker");
        let before = monotonic_ns();
        let (mut one, mut two) = (host.tap().taker(), host.tap().taker());
        // Longer than a record, so it comes in two, the second later.
        let period: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        sink.write_period(&period);
        let mut times = Vec::new();
        let mut heard = Vec::new();
        while let Some(message) = one.next() {
            let Message::Sound {
                time_ns,
                stream: 0,
                rate: 48_000,
                channels: 2,
                encoding: SoundEncoding::S16Le,
                pcm,
            } = message
            else {
                panic!("{message:?}");
            };
            times.push(time_ns);
            heard.extend(pcm);
        }
        assert_eq!(heard, period);
        assert!(times[0] >= before);
        assert_eq!(times[1] - times[0], FORMAT.nanoseconds(SLOT_BYTES));
        assert_eq!(pcm(&mut two), period);
        drop((one, two));
        assert!(!host.tap.heard());
    }

    #[test]
    fn a_new_stream_has_a_number_and_a_format_of_its_own() {
        let host = TapHost::new(Arc::new(NullHost));
        let mut taker = host.tap().taker();
        host.open_playback(FORMAT).unwrap().write_period(&[1; 4]);
        let float = AudioFormat {
            sample_format: SampleFormat::F32Le,
            channels: 1,
            rate: 44_100,
        };
        // Written in place, as the USB sound device does.
        host.open_following(float, 0)
            .unwrap()
            .write_period_with(8, &mut |out| {
                out.fill(2);
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            taker.next(),
            Some(Message::Sound {
                stream: 0,
                rate: 48_000,
                channels: 2,
                ..
            })
        ));
        let Some(Message::Sound {
            stream: 1,
            rate: 44_100,
            channels: 1,
            encoding: SoundEncoding::F32Le,
            pcm,
            ..
        }) = taker.next()
        else {
            panic!("the second stream");
        };
        assert_eq!(pcm, [2; 8]);
    }

    #[test]
    fn a_slow_taker_loses_records_and_the_backend_loses_none() {
        let backend = RecordingHost::new();
        let host = TapHost::new(Arc::new(backend.clone()));
        let mut taker = host.tap().taker();
        let mut sink = host.open_playback(FORMAT).unwrap();
        let periods = 3 * SLOTS as u32;
        for i in 0..periods {
            sink.write_period(&i.to_le_bytes());
        }
        assert_eq!(backend.periods().len(), periods as usize);
        let heard = pcm(&mut taker);
        assert_eq!(heard.len(), SLOTS / 2 * 4);
        assert!(heard.ends_with(&(periods - 1).to_le_bytes()));
        assert_eq!(taker.lost() as usize, 3 * SLOTS - SLOTS / 2);
        assert_eq!(taker.lost(), 0);
    }

    #[test]
    fn a_taker_never_hears_a_torn_record() {
        let host = TapHost::new(Arc::new(NullHost));
        let mut taker = host.tap().taker();
        let mut sink = host.open_playback(FORMAT).unwrap();
        let writer = std::thread::spawn(move || {
            for i in 0..200_000u32 {
                sink.write_period(&[i as u8; SLOT_BYTES]);
            }
        });
        let mut last = 0;
        while !writer.is_finished() {
            while let Some(Message::Sound { pcm, time_ns, .. }) = taker.next() {
                assert!(pcm.iter().all(|b| *b == pcm[0]));
                assert!(time_ns >= last);
                last = time_ns;
            }
        }
        writer.join().unwrap();
    }

    #[test]
    fn the_microphone_goes_past_the_tap() {
        let host = TapHost::new(Arc::new(RecordingHost::with_capture_script(vec![vec![
            7;
            4
        ]])));
        let mut taker = host.tap().taker();
        let mut heard = [0; 4];
        host.open_capture(FORMAT).unwrap().read_period(&mut heard);
        assert_eq!(heard, [7; 4]);
        assert_eq!(taker.next(), None);
    }
}
