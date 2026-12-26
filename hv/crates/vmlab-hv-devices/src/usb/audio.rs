//! A USB sound device of vmlab's own (card #3409): USB Audio Class 2.0,
//! playback only, two channels of 16 bits at 48,000 Hz, high speed. The
//! reasons for these choices are in section 10 of
//! `hv/docs/plans/phase-macos-m1/SOUND.md`.
//!
//! The controller serves one isochronous OUT packet each millisecond
//! ([`UsbDevice::timed_iso`]), and the device has the sink read the packet
//! from the guest's memory into its own queue. The USB frame clock and the
//! clock of the sound server are two clocks. The endpoint is asynchronous:
//! the device tells the guest over its feedback endpoint how many frames to
//! send, so that the queue keeps its fill and no frame is dropped, repeated
//! or converted.
//!
//! Sources, all of USB-IF: "Universal Serial Bus Device Class Definition
//! for Audio Devices" 2.0 (UAC2 below), its "Audio Data Formats" and
//! "Terminal Types" 2.0, and USB 2.0.

use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::{
    OutData, SetupPacket, UsbDevice, UsbSpeed, UsbTransfer,
    state::{Reader, Writer, invalid},
};
use crate::audio::{AudioFormat, HostAudio, PlaybackSink, SampleFormat};
use crate::{DeviceError, Snapshot};

const RATE: u32 = 48_000;
const FORMAT: AudioFormat = AudioFormat {
    sample_format: SampleFormat::S16Le,
    channels: 2,
    rate: RATE,
};
const FRAME: usize = 4;
/// The frames of a packet at the nominal rate, and at most: the guest adds
/// a frame to a packet when the feedback asks for more (UAC2 3.16.2).
const PACKET_FRAMES: usize = 48;
const MAX_PACKET: usize = (PACKET_FRAMES + 1) * FRAME;
const OUT: u8 = 0x01;
const FEEDBACK: u8 = 0x81;
/// The entities of the audio function (UAC2 4.1).
const INPUT_TERMINAL: u8 = 1;
const OUTPUT_TERMINAL: u8 = 3;
const CLOCK_SOURCE: u8 = 4;

/// The nominal feedback value: frames in a microframe, 16.16 (USB 2.0
/// 5.12.4.2).
const NOMINAL: i64 = ((RATE as i64) << 16) / 8000;
/// The furthest the feedback leaves the nominal rate, in millionths. One
/// frame in twenty packets is well inside [`MAX_PACKET`].
const MAX_PPM: i64 = 1000;
/// The time in which the feedback takes away a wrong fill of the queue.
const SETTLE_SECONDS: i64 = 2;
/// The packets that the mean of the queue's fill is taken over. The fill
/// falls by a whole quantum at each callback of the sound server.
const MEAN_PACKETS: i64 = 256;
/// The longest that the end of a sound is waited for after a stop, and what
/// the sound server has of it once the queue is empty.
const DRAIN: Duration = Duration::from_millis(200);
const DRAIN_SERVER: Duration = Duration::from_millis(30);

const DEVICE: [u8; 18] = [18, 1, 0, 2, 0xef, 2, 1, 64, 0x27, 6, 1, 0, 0, 1, 1, 2, 3, 1];
const QUALIFIER: [u8; 10] = [10, 6, 0, 2, 0xef, 2, 1, 64, 1, 0];
const CONFIGURATION_BYTES: u8 = 134;
const CONTROL_BYTES: u8 = 46;
#[rustfmt::skip]
const CONFIGURATION: [u8; CONFIGURATION_BYTES as usize] = [
    9, 2, CONFIGURATION_BYTES, 0, 2, 1, 0, 0x80, 50,
    // The two interfaces are one audio function (UAC2 4.6).
    8, 0x0b, 0, 2, 1, 0, 0x20, 0,
    // AudioControl interface, with no endpoint.
    9, 4, 0, 0, 0, 1, 1, 0x20, 0,
    9, 0x24, 1, 0, 2, 1, CONTROL_BYTES, 0, 0,
    // Clock source: internal and fixed, its rate and its validity readable.
    8, 0x24, 10, CLOCK_SOURCE, 1, 5, 0, 0,
    // Input terminal: USB streaming, front left and front right.
    17, 0x24, 2, INPUT_TERMINAL, 1, 1, 0, CLOCK_SOURCE, 2, 3, 0, 0, 0, 0, 0, 0, 0,
    // Output terminal: a speaker.
    12, 0x24, 3, OUTPUT_TERMINAL, 1, 3, 0, INPUT_TERMINAL, CLOCK_SOURCE, 0, 0, 0,
    // AudioStreaming interface: setting 0 has no endpoint and no sound.
    9, 4, 1, 0, 0, 1, 2, 0x20, 0,
    9, 4, 1, 1, 2, 1, 2, 0x20, 0,
    // PCM, front left and front right.
    16, 0x24, 1, INPUT_TERMINAL, 0, 1, 1, 0, 0, 0, 2, 3, 0, 0, 0, 0,
    // Format type I: 2 bytes for a sample, 16 bits of them used.
    6, 0x24, 2, 1, 2, 16,
    // Isochronous, asynchronous, data, each 8 microframes.
    7, 5, OUT, 0x05, MAX_PACKET as u8, 0, 4,
    8, 0x25, 1, 0, 0, 0, 0, 0,
    // Isochronous, feedback, each 8 microframes.
    7, 5, FEEDBACK, 0x11, 4, 0, 4,
];

/// Where the packets go.
enum Output {
    Closed,
    /// A thread waits for the sound server, which can take seconds
    /// ([`Streams`]).
    Opening,
    Open(Box<dyn PlaybackSink>),
    /// The sound server gave no stream: the sound is lost, and the guest
    /// goes on.
    Silent,
}

/// How many streams may still play their end while another one opens.
const DRAINS: usize = 1;

type Opened = Result<Box<dyn PlaybackSink>, DeviceError>;

/// The threads of a device, which a guest that starts and stops without end
/// must not multiply: one that opens a stream, and at most `DRAINS + 1` that
/// end one. A stream opens only while no more than `DRAINS` end, so there are
/// never more than `DRAINS + 1` streams of the sound server.
#[derive(Default)]
struct Streams {
    state: Mutex<StreamState>,
    drained: Condvar,
}

#[derive(Default)]
struct StreamState {
    /// The opening thread runs. It stays the only one when the guest gives
    /// the start up and starts again.
    opening: bool,
    /// The guest waits for the stream.
    wanted: bool,
    answer: Option<Opened>,
    draining: usize,
}

impl Streams {
    /// The opening thread: open streams until one is wanted when it is there,
    /// or none is wanted.
    fn open(&self, host: &dyn HostAudio) {
        loop {
            let mut state = self.state.lock().unwrap();
            while state.wanted && state.draining > DRAINS {
                state = self.drained.wait(state).unwrap();
            }
            if !state.wanted {
                state.opening = false;
                return;
            }
            drop(state);
            let answer = host.open_playback(FORMAT);
            let mut state = self.state.lock().unwrap();
            if state.wanted {
                state.answer = Some(answer);
                state.opening = false;
                return;
            }
            // The guest gave this one up. It ends without the lock, which
            // the controller takes.
            drop(state);
            drop(answer);
        }
    }
}

/// The opening thread, for the case that the backend panics: the guest then
/// plays to nothing and does not wait for ever.
struct OpenThread(Arc<Streams>);

impl Drop for OpenThread {
    fn drop(&mut self) {
        if thread::panicking() {
            let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            state.opening = false;
            if state.wanted {
                let e = DeviceError::Other("the sound backend panicked".into());
                state.answer = Some(Err(e));
            }
        }
    }
}

/// A stream that plays its end. The fields drop in this order: the count
/// falls when the stream is gone.
struct Drain {
    sink: Box<dyn PlaybackSink>,
    _count: DrainCount,
}

struct DrainCount(Arc<Streams>);

impl Drop for DrainCount {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.draining -= 1;
        self.0.drained.notify_all();
    }
}

pub struct UsbAudio {
    host: Arc<dyn HostAudio>,
    streams: Arc<Streams>,
    serial: String,
    configuration: u8,
    /// The AudioStreaming interface is on its setting 1.
    streaming: bool,
    output: Output,
    /// The mean fill of the sink's queue, in 1/256 frames.
    fill: Option<i64>,
    feedback: u32,
    /// The log says that the sound server gives no stream. It says it once,
    /// until a stream opens again: macOS starts the stream often.
    refusal_said: bool,
    /// The sound server fell behind, and packets are left out until the
    /// queue is at its fill again.
    skipping: bool,
}

/// The mean fill of a queue with the limit `limit`, in bytes: the middle
/// between the limit and what a callback that takes half of it leaves.
fn fill_target(limit: usize) -> usize {
    limit * 3 / 4
}

impl UsbAudio {
    pub fn new(serial: impl Into<String>, host: Arc<dyn HostAudio>) -> Self {
        Self {
            host,
            streams: Arc::default(),
            serial: serial.into(),
            configuration: 0,
            streaming: false,
            output: Output::Closed,
            fill: None,
            feedback: NOMINAL as u32,
            refusal_said: false,
            skipping: false,
        }
    }

    /// Whether the log has to say that a start of the stream ended so.
    pub(super) fn says(&mut self, refused: bool) -> bool {
        let said = std::mem::replace(&mut self.refusal_said, refused);
        refused && !said
    }

    fn open(&mut self) {
        self.fill = None;
        self.feedback = NOMINAL as u32;
        self.skipping = false;
        self.output = Output::Opening;
        let mut state = self.streams.state.lock().unwrap();
        state.wanted = true;
        if state.opening {
            // The thread of a start that the guest gave up serves this one.
            return;
        }
        state.opening = true;
        drop(state);
        let (host, thread) = (self.host.clone(), OpenThread(self.streams.clone()));
        let started = thread::Builder::new()
            .name("usb-audio-open".into())
            .spawn(move || thread.0.open(&*host));
        if let Err(e) = started {
            log::warn!("USB sound: no thread to open the stream: {e}");
            let mut state = self.streams.state.lock().unwrap();
            state.opening = false;
            state.wanted = false;
            self.output = Output::Silent;
        }
    }

    /// Whether the sound server has answered.
    fn settled(&mut self) -> bool {
        if matches!(self.output, Output::Opening) {
            let Some(answer) = self.streams.state.lock().unwrap().answer.take() else {
                return false;
            };
            let say = self.says(answer.is_err());
            self.output = match answer {
                Ok(sink) => Output::Open(sink),
                Err(e) => {
                    if say {
                        log::warn!("USB sound: the guest plays to nothing: {e}");
                    }
                    Output::Silent
                }
            };
        }
        true
    }

    /// Give the stream back. What is queued still plays, on a thread that
    /// ends with it: the end of a short sound is not cut.
    fn close(&mut self) {
        self.streaming = false;
        let output = std::mem::replace(&mut self.output, Output::Closed);
        let mut state = self.streams.state.lock().unwrap();
        state.wanted = false;
        self.streams.drained.notify_all();
        let sink = match (output, state.answer.take()) {
            (Output::Open(sink), _) | (_, Some(Ok(sink))) => sink,
            _ => return,
        };
        state.draining += 1;
        drop(state);
        let drain = Drain {
            sink,
            _count: DrainCount(self.streams.clone()),
        };
        // Without a thread the closure is dropped here, and the sink with it.
        let _ = thread::Builder::new()
            .name("usb-audio-drain".into())
            .spawn(move || {
                // The whole of it: a closure takes only the fields it names.
                let drain = drain;
                let end = Instant::now() + DRAIN;
                while drain.sink.queued_bytes() != 0 && Instant::now() < end {
                    thread::sleep(Duration::from_millis(2));
                }
                thread::sleep(DRAIN_SERVER);
            });
    }

    /// Whether the queue of the sink takes a packet now. The sound server
    /// can stand still, or come seconds after the start of a stream, and
    /// the feedback would need a minute to take the delay of a full queue
    /// away. So a queue that a packet of `length` bytes would bring past
    /// twice its limit gets no more until it is at its fill again. That much
    /// is all that the ring of the PipeWire backend holds at its longest
    /// limit.
    fn takes(&mut self, length: usize) -> bool {
        let Output::Open(sink) = &self.output else {
            return false;
        };
        let Some(limit) = sink.queue_limit_bytes() else {
            return true;
        };
        let queued = sink.queued_bytes();
        if self.skipping {
            self.skipping = queued > fill_target(limit);
            // The mean holds the fill of the time before.
            self.fill = None;
        } else if queued + length > 2 * limit {
            log::warn!(
                "USB sound: the sound server is behind, {queued} bytes wait: packets are left out"
            );
            self.skipping = true;
        }
        !self.skipping
    }

    /// Follow the queue of the sink: ask the guest for a little more than
    /// the nominal rate when its mean fill is low, for less when it is high.
    fn follow(&mut self) {
        let Output::Open(sink) = &self.output else {
            return;
        };
        let Some(limit) = sink.queue_limit_bytes() else {
            return;
        };
        let target = (fill_target(limit) / FRAME) as i64 * 256;
        let now = (sink.queued_bytes() / FRAME) as i64 * 256;
        let mean = self.fill.unwrap_or(target);
        let mean = mean + (now - mean) / MEAN_PACKETS;
        self.fill = Some(mean);
        let ppm = (target - mean) * 1_000_000 / (256 * i64::from(RATE) * SETTLE_SECONDS);
        let ppm = ppm.clamp(-MAX_PPM, MAX_PPM);
        self.feedback = (NOMINAL + NOMINAL * ppm / 1_000_000) as u32;
    }

    fn string(&self, index: u8) -> Option<Vec<u8>> {
        let text = match index {
            0 => return Some(vec![4, 3, 9, 4]),
            1 => "vmlab",
            2 => "vmlab USB Audio",
            3 => &self.serial,
            _ => return None,
        };
        let units: Vec<u8> = text
            .encode_utf16()
            .take(126)
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut bytes = vec![units.len() as u8 + 2, 3];
        bytes.extend(units);
        Some(bytes)
    }

    fn descriptor(&self, value: u16) -> Option<Vec<u8>> {
        let [index, kind] = value.to_le_bytes();
        Some(match (kind, index) {
            (1, 0) => DEVICE.to_vec(),
            (2, 0) => CONFIGURATION.to_vec(),
            (3, _) => return self.string(index),
            (6, 0) => QUALIFIER.to_vec(),
            (7, 0) => {
                // The same at full speed, with an interval of one frame on
                // the endpoints.
                let mut bytes = CONFIGURATION.to_vec();
                bytes[1] = 7;
                let end = bytes.len();
                bytes[end - 16] = 1;
                bytes[end - 1] = 1;
                bytes
            }
            _ => return None,
        })
    }

    /// SET_INTERFACE of the AudioStreaming interface. The start of a stream
    /// waits, NAKed, until the sound server has answered.
    fn set_streaming(&mut self, on: bool) -> UsbTransfer {
        if !on {
            self.close();
        } else if !self.streaming {
            if matches!(self.output, Output::Closed) {
                self.open();
            }
            if !self.settled() {
                return UsbTransfer::Nak;
            }
            self.streaming = true;
        }
        UsbTransfer::Ack(vec![])
    }
}

impl UsbDevice for UsbAudio {
    fn speed(&self) -> UsbSpeed {
        UsbSpeed::High
    }

    fn reset(&mut self) {
        self.close();
        self.configuration = 0;
    }

    fn control(&mut self, s: SetupPacket, data: &[u8]) -> UsbTransfer {
        let configured = self.configuration != 0;
        let selector = s.value >> 8;
        let reply = match (s.request_type, s.request) {
            (0x80, 0) => vec![0, 0],
            (0x81 | 0x82, 0) if configured => vec![0, 0],
            // Nothing here halts, so there is no halt to clear.
            (0x02, 1) if configured && s.value == 0 => vec![],
            (0, 5) => vec![],
            (0x80, 6) => match self.descriptor(s.value) {
                Some(bytes) => bytes,
                None => return UsbTransfer::Stall,
            },
            (0x80, 8) => vec![self.configuration],
            (0, 9) if s.value <= 1 => {
                self.close();
                self.configuration = s.value as u8;
                vec![]
            }
            (0x81, 10) if configured && s.index < 2 => {
                vec![u8::from(s.index == 1 && self.streaming)]
            }
            (1, 11) if configured && s.index == 0 && s.value == 0 => vec![],
            (1, 11) if configured && s.index == 1 && s.value < 2 => {
                return self.set_streaming(s.value == 1);
            }
            // The clock source (UAC2 5.2.5.1): its rate, the one range of
            // it, and its validity.
            (0xa1 | 0x21, _) if s.index == u16::from(CLOCK_SOURCE) << 8 => {
                match (s.request_type, s.request, selector) {
                    (0xa1, 1, 1) => RATE.to_le_bytes().to_vec(),
                    (0xa1, 1, 2) => vec![1],
                    (0xa1, 2, 1) => {
                        let mut range = vec![1, 0];
                        range.extend([RATE, RATE, 0].iter().flat_map(|n| n.to_le_bytes()));
                        range
                    }
                    (0x21, 1, 1) if data == RATE.to_le_bytes() => vec![],
                    _ => return UsbTransfer::Stall,
                }
            }
            _ => return UsbTransfer::Stall,
        };
        UsbTransfer::Ack(reply.into_iter().take(s.length as usize).collect())
    }

    fn timed_iso(&self) -> bool {
        true
    }

    fn iso_out(
        &mut self,
        endpoint: u8,
        length: usize,
        data: &mut dyn OutData,
    ) -> Result<UsbTransfer, DeviceError> {
        if endpoint != OUT || !self.streaming {
            return Ok(UsbTransfer::Stall);
        }
        if length > MAX_PACKET {
            return Ok(UsbTransfer::Babble);
        }
        self.settled();
        // Half a frame at the end of a packet is no sound.
        let whole = length / FRAME * FRAME;
        if whole != 0
            && self.takes(whole)
            && let Output::Open(sink) = &mut self.output
        {
            sink.write_period_with(whole, &mut |out| data.read(out))?;
        }
        self.follow();
        Ok(UsbTransfer::Out(length))
    }

    fn transfer(&mut self, endpoint: u8, mut data: &[u8], max_length: usize) -> UsbTransfer {
        match endpoint {
            OUT => self
                .iso_out(endpoint, data.len(), &mut data)
                .unwrap_or(UsbTransfer::Stall),
            FEEDBACK if self.streaming => {
                let mut value = self.feedback.to_le_bytes().to_vec();
                value.truncate(max_length);
                UsbTransfer::Ack(value)
            }
            _ => UsbTransfer::Stall,
        }
    }
}

impl Snapshot for UsbAudio {
    fn state_id(&self) -> String {
        "usb-audio".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut w = Writer(b"VHVUAC01".to_vec());
        w.u64(u64::from(self.configuration));
        w.u64(u64::from(self.streaming));
        Ok(w.0)
    }
    /// The queue is not in the state: a stream that ran starts again with
    /// silence, and the feedback at the nominal rate.
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let mut r = Reader(bytes);
        if r.take(8)? != b"VHVUAC01" {
            return Err(invalid());
        }
        let configuration = u8::try_from(r.u64()?).map_err(|_| invalid())?;
        let streaming = r.bool()?;
        r.end()?;
        if configuration > 1 || (streaming && configuration == 0) {
            return Err(invalid());
        }
        self.close();
        self.configuration = configuration;
        self.streaming = streaming;
        if streaming {
            self.open();
        }
        Ok(())
    }
}
