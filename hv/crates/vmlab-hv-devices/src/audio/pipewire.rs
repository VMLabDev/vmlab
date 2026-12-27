//! Native PipeWire streams, owned by one mainloop thread per direction. The
//! callback of a stream that follows its source runs on the data loop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::{properties::properties, spa};

use super::{
    AudioFormat, CaptureSource, HostAudio, PlaybackSink, SampleFormat, follow::Follow,
    ring::SpscRing,
};
use crate::DeviceError;

const START_TIMEOUT: Duration = Duration::from_secs(3);
const LOOP_TIMEOUT: Duration = Duration::from_millis(5);
/// One host callback's worth of frames at the latency this backend asks for.
const QUANTUM_FRAMES: usize = 256;
/// The playback queue a stream starts with: two quanta, 10.7 ms at 48 kHz.
const QUEUE_FRAMES: usize = 2 * QUANTUM_FRAMES;
/// The deepest the playback queue grows after underruns: 42.7 ms at 48 kHz.
const MAX_QUEUE_FRAMES: usize = 8 * QUANTUM_FRAMES;
/// Silence this long after a short pull means the guest stopped playing, so
/// the short pull was the end of a sound and not an underrun.
const STREAM_GAP: Duration = Duration::from_millis(250);
/// How often the worker writes the underruns it counted to the log.
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// What the playback callback counts and the worker reports (card #447).
#[derive(Default)]
struct Health {
    /// Pulls inside a running stream that got less PCM than they asked for.
    underruns: AtomicU64,
    /// Frames of silence those pulls were padded with.
    silence_frames: AtomicU64,
    /// Callbacks that came more than two quanta after the one before.
    late_callbacks: AtomicU64,
    longest_gap_us: AtomicU64,
}

/// Tells an underrun from the end of a sound. A pull that gets less PCM than
/// it asked for is held as pending. It counts once PCM arrives again within
/// [`STREAM_GAP`], and is forgotten when the guest stays silent longer.
#[derive(Default)]
struct Gaps {
    pending: u64,
    pending_frames: u64,
    first_short: Option<Instant>,
    last_pull: Option<Instant>,
}

impl Gaps {
    /// Record one pull after priming. Returns true when it confirmed an
    /// underrun, which is when the queue should grow.
    fn pull(
        &mut self,
        now: Instant,
        requested: usize,
        delivered: usize,
        rate: u32,
        health: &Health,
    ) -> bool {
        if let Some(last) = self.last_pull.replace(now) {
            let gap = now.saturating_duration_since(last);
            let quantum = Duration::from_secs_f64(requested as f64 / f64::from(rate.max(1)));
            // Counted only while PCM flows: an idle stream's callbacks stop.
            if delivered != 0 && requested != 0 && gap > 2 * quantum {
                health.late_callbacks.fetch_add(1, Ordering::Relaxed);
                health
                    .longest_gap_us
                    .fetch_max(gap.as_micros() as u64, Ordering::Relaxed);
            }
        }
        let mut confirmed = false;
        if delivered != 0 && self.pending != 0 {
            let recent = self
                .first_short
                .is_some_and(|at| now.saturating_duration_since(at) <= STREAM_GAP);
            if recent {
                health.underruns.fetch_add(self.pending, Ordering::Relaxed);
                health
                    .silence_frames
                    .fetch_add(self.pending_frames, Ordering::Relaxed);
                confirmed = true;
            }
            self.pending = 0;
            self.pending_frames = 0;
            self.first_short = None;
        }
        if delivered < requested {
            self.pending += 1;
            self.pending_frames += (requested - delivered) as u64;
            self.first_short.get_or_insert(now);
        }
        confirmed
    }
}

/// The report line for one interval, or `None` when nothing went wrong in it.
fn health_report(health: &Health, seconds: u64, queue_frames: usize) -> Option<String> {
    let underruns = health.underruns.swap(0, Ordering::Relaxed);
    let silence = health.silence_frames.swap(0, Ordering::Relaxed);
    let late = health.late_callbacks.swap(0, Ordering::Relaxed);
    let gap = health.longest_gap_us.swap(0, Ordering::Relaxed);
    (underruns != 0 || late != 0).then(|| {
        format!(
            "PipeWire playback underrun: underruns={underruns} silence_frames={silence} \
             late_callbacks={late} longest_gap_ms={:.1} interval_s={seconds} \
             queue_frames={queue_frames}",
            gap as f64 / 1000.0
        )
    })
}

pub struct PipeWireHost {
    node_name: String,
    node_description: String,
    /// The playback queue depth in frames. It outlives a stream, so a host
    /// that needed a deeper queue once does not relearn it on every sound.
    queue_frames: Arc<AtomicUsize>,
}

impl PipeWireHost {
    pub fn new(node_name: &str, node_description: &str) -> Result<Self, DeviceError> {
        if node_name.contains('\0') || node_description.contains('\0') {
            return Err(DeviceError::Other(
                "PipeWire node metadata contains NUL".into(),
            ));
        }
        pw::init();
        // Check the connection without creating a capture or playback node.
        let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(error)?;
        let context = pw::context::ContextRc::new(&mainloop, None).map_err(error)?;
        let _core = context.connect_rc(None).map_err(error)?;
        Ok(Self {
            node_name: node_name.into(),
            node_description: node_description.into(),
            queue_frames: Arc::new(AtomicUsize::new(QUEUE_FRAMES)),
        })
    }

    /// `reserve` is what a playback stream that follows its source keeps
    /// queued, in frames, and 0 for every other stream.
    fn open(
        &self,
        format: AudioFormat,
        capture: bool,
        reserve: usize,
    ) -> Result<Endpoint, DeviceError> {
        if !(1..=2).contains(&format.channels) || format.rate == 0 {
            return Err(error("invalid PCM format"));
        }
        let shared = Arc::new(Shared {
            ring: SpscRing::with_capacity_bytes(2 * MAX_QUEUE_FRAMES * format.frame_bytes()),
            stride: format.frame_bytes(),
            queue_frames: self.queue_frames.clone(),
            reserve,
            grown: AtomicUsize::new(0),
            rate_match: AtomicPtr::default(),
            pull_frames: AtomicUsize::new(QUANTUM_FRAMES),
            health: Health::default(),
            stop: AtomicBool::new(false),
            alive: AtomicBool::new(true),
            host_latency: AtomicUsize::new(0),
            transferred: AtomicUsize::new(0),
            submitted: AtomicUsize::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let name = self.node_name.clone();
        let description = self.node_description.clone();
        let worker = shared.clone();
        let join = thread::Builder::new()
            .name(if capture { "pw-capture" } else { "pw-playback" }.into())
            .spawn(move || {
                if let Err(e) = run(&name, &description, format, capture, &worker, &tx) {
                    let _ = tx.send(Err(e.to_string()));
                }
                worker.alive.store(false, Ordering::Release);
            })?;
        let endpoint = Endpoint {
            shared,
            join: Some(join),
            dropped: false,
        };
        match rx.recv_timeout(START_TIMEOUT + LOOP_TIMEOUT) {
            Ok(Ok(())) => Ok(endpoint),
            Ok(Err(e)) => Err(error(e)),
            Err(e) => Err(error(format!("stream startup: {e}"))),
        }
    }
}

impl HostAudio for PipeWireHost {
    fn name(&self) -> &'static str {
        "pipewire"
    }

    fn open_playback(&self, format: AudioFormat) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        Ok(Box::new(self.open(format, false, 0)?))
    }

    fn open_following(
        &self,
        format: AudioFormat,
        reserve: usize,
    ) -> Result<Box<dyn PlaybackSink>, DeviceError> {
        let reserve = reserve / format.frame_bytes().max(1);
        Ok(Box::new(self.open(format, false, reserve)?))
    }

    fn open_capture(&self, format: AudioFormat) -> Result<Box<dyn CaptureSource>, DeviceError> {
        Ok(Box::new(self.open(format, true, 0)?))
    }
}

fn error(e: impl std::fmt::Display) -> DeviceError {
    DeviceError::Other(format!("PipeWire: {e}"))
}

struct Shared {
    ring: SpscRing,
    stride: usize,
    queue_frames: Arc<AtomicUsize>,
    /// The frames that a stream that follows its source keeps queued after a
    /// callback ([`HostAudio::open_following`]). 0: the stream does not.
    reserve: usize,
    /// What the reserve has grown by because the source came late.
    grown: AtomicUsize,
    /// The area in which a stream tells its resampler the rate, or null while
    /// PipeWire has given none.
    rate_match: AtomicPtr<spa::sys::spa_io_rate_match>,
    /// What the last callback asked for.
    pull_frames: AtomicUsize,
    health: Health,
    stop: AtomicBool,
    alive: AtomicBool,
    host_latency: AtomicUsize,
    transferred: AtomicUsize,
    submitted: AtomicUsize,
}

impl Shared {
    /// The fill that the stream aims for, or the most that it wants.
    fn limit_frames(&self) -> usize {
        match self.reserve {
            0 => self.queue_frames.load(Ordering::Relaxed),
            reserve => {
                let grown = self.grown.load(Ordering::Relaxed);
                self.pull_frames.load(Ordering::Relaxed) + reserve + grown
            }
        }
    }

    /// Have the resampler read this playback stream faster than its nominal
    /// rate by `speed`. Only the callback of the stream calls this.
    fn set_speed(&self, speed: f64) {
        let area = self.rate_match.load(Ordering::Acquire);
        if area.is_null() {
            return;
        }
        // SAFETY: the area is part of the stream's node. PipeWire takes the
        // node out of the loop that calls the callback before it frees it.
        // The two fields are the stream's to write, and the resampler reads
        // them after the callback, so no reference is made.
        unsafe {
            let flags = &raw mut (*area).flags;
            (&raw mut (*area).rate).write_volatile(resampler_rate(speed));
            flags.write_volatile(flags.read_volatile() | spa::sys::SPA_IO_RATE_MATCH_FLAG_ACTIVE);
        }
    }
}

struct Endpoint {
    shared: Arc<Shared>,
    join: Option<JoinHandle<()>>,
    /// The ring dropped a period, so no period is written in place again
    /// (the contract of [`SpscRing::push_with`]).
    dropped: bool,
}

/// What the callbacks of a stream work with.
struct Worker {
    shared: Arc<Shared>,
    playback: Playback,
    follow: Follow,
}

#[derive(Default)]
struct Playback {
    primed: bool,
    startup_pulls: u8,
    gaps: Gaps,
}

impl Playback {
    fn pull(&mut self, ring: &SpscRing, out: &mut [u8], stride: usize) -> usize {
        let available = ring.used_bytes();
        if !self.primed && available != 0 {
            // Begin with two callbacks of PCM so timer/callback phase does not
            // consume the jitter reserve. Short one-shot sounds still drain.
            let reserve = (QUEUE_FRAMES * stride).max(2 * out.len());
            self.primed = available >= reserve || self.startup_pulls == 2;
            if !self.primed {
                self.startup_pulls += 1;
            }
        }
        let n = if self.primed { ring.pop_max(out) } else { 0 };
        out[n..].fill(0);
        n
    }

    /// As `pull`, for a stream that follows its source.
    fn pull_following(
        &mut self,
        follow: &mut Follow,
        ring: &SpscRing,
        out: &mut [u8],
        stride: usize,
        reserve: usize,
        rate: u32,
    ) -> usize {
        let queued = ring.used_bytes() / stride;
        let take = follow.take(queued, out.len() / stride, reserve, rate);
        // For the report a sound runs from its first whole pull on: the one
        // before begins with silence.
        self.primed |= take.frames * stride == out.len();
        let (silence, sound) = out.split_at_mut(take.silence * stride);
        silence.fill(0);
        let n = ring.pop_max(&mut sound[..take.frames * stride]);
        sound[n..].fill(0);
        n
    }
}

/// The rate field of the resampler for a playback stream that is read faster
/// by `speed`. It is the inverse: more output for each input. It is never
/// exactly 1: the resampler has a path of its own for that, and the sound
/// moves by one frame when it leaves it (measured with PipeWire 1.6.10).
fn resampler_rate(speed: f64) -> f64 {
    let rate = 1.0 / (1.0 + speed);
    if rate == 1.0 { 1.0 + 1e-9 } else { rate }
}

/// How a stream is connected. A stream that follows its source fills its
/// buffer inside the cycle that plays it (`RT_PROCESS`), on the thread of
/// PipeWire's data loop. The callback of any other stream runs on the
/// mainloop thread that owns it, and PipeWire then plays each buffer one
/// cycle after the callback that filled it (card #3523).
fn stream_flags(follows: bool) -> pw::stream::StreamFlags {
    let flags = pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS;
    if follows {
        flags | pw::stream::StreamFlags::RT_PROCESS
    } else {
        flags
    }
}

/// Disconnects the stream. After that no callback runs, on any thread, so
/// this drops before the listeners, whose data the callbacks use.
struct Connection<'a>(&'a pw::stream::Stream);

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        let _ = self.0.disconnect();
    }
}

// pipewire 0.10's safe Buffer cannot set pw_buffer.size. Keep raw access here
// so queued timing uses the frame units recommended by pipewire/stream.h.
struct ProcessBuffer<'a> {
    raw: std::ptr::NonNull<pw::sys::pw_buffer>,
    stream: &'a pw::stream::Stream,
}

impl<'a> ProcessBuffer<'a> {
    fn dequeue(stream: &'a pw::stream::Stream) -> Option<Self> {
        // SAFETY: the stream's one process callback is the only user of its
        // buffers. The guard returns this one before the callback ends.
        let raw = std::ptr::NonNull::new(unsafe { stream.dequeue_raw_buffer() })?;
        Some(Self { raw, stream })
    }

    fn requested(&self) -> u64 {
        // SAFETY: the guard owns a valid dequeued buffer.
        unsafe { self.raw.as_ref().requested }
    }

    fn set_frames(&mut self, frames: usize) {
        // SAFETY: only this guard accesses the dequeued buffer header.
        unsafe {
            self.raw.as_mut().size = frames as u64;
        }
    }

    fn data(&mut self) -> Option<&mut spa::buffer::Data> {
        // SAFETY: PipeWire owns the header for this dequeue's lifetime.
        let buffer = unsafe { self.raw.as_ref().buffer.as_mut() }?;
        if buffer.n_datas == 0 || buffer.datas.is_null() {
            return None;
        }
        // SAFETY: n_datas guarantees the first spa_data exists. Data is a
        // repr(transparent) wrapper. Its mutable borrow cannot outlive self.
        let data = unsafe { &mut *buffer.datas.cast::<spa::buffer::Data>() };
        if data.as_raw().chunk.is_null() {
            return None;
        }
        Some(data)
    }
}

impl Drop for ProcessBuffer<'_> {
    fn drop(&mut self) {
        // SAFETY: this is the same stream and exactly one matching dequeue.
        unsafe {
            self.stream.queue_raw_buffer(self.raw.as_ptr());
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl PlaybackSink for Endpoint {
    fn queued_bytes(&self) -> usize {
        if self.shared.alive.load(Ordering::Acquire) {
            self.shared.ring.used_bytes()
        } else {
            0
        }
    }

    fn room_bytes(&self) -> Option<usize> {
        self.shared
            .alive
            .load(Ordering::Acquire)
            .then(|| self.shared.ring.free_bytes())
    }

    fn write_period(&mut self, pcm: &[u8]) {
        if self.shared.alive.load(Ordering::Acquire) {
            let available = self.shared.ring.used_bytes();
            let offset = self
                .shared
                .submitted
                .fetch_add(pcm.len(), Ordering::Relaxed);
            let dropped = self.shared.ring.push_drop_oldest(pcm);
            if dropped != 0 {
                self.dropped = true;
                log::warn!("PipeWire overrun dma_offset={offset} dropped_bytes={dropped}");
            }
            log::debug!(target: "vmlab_hv_devices::audio::pipewire::dma",
                "PipeWire write dma_offset={offset} bytes={} available_bytes={available} dropped_bytes={dropped}", pcm.len());
        } else {
            log::debug!(target: "vmlab_hv_devices::audio::pipewire::dma",
                "PipeWire discard bytes={} reason=worker_stopped", pcm.len());
        }
    }

    fn write_period_with(
        &mut self,
        len: usize,
        fill: &mut dyn FnMut(&mut [u8]) -> Result<(), DeviceError>,
    ) -> Result<(), DeviceError> {
        if self.dropped || !self.shared.alive.load(Ordering::Acquire) {
            let mut pcm = vec![0; len];
            fill(&mut pcm)?;
            self.write_period(&pcm);
            return Ok(());
        }
        // SAFETY: the sink is not Clone and this takes it by `&mut`, so
        // there is one producer. `dropped` is false: the ring lost nothing.
        if unsafe { self.shared.ring.push_with(len, fill)? } {
            self.shared.submitted.fetch_add(len, Ordering::Relaxed);
        } else {
            log::warn!("PipeWire overrun refused_bytes={len}");
        }
        Ok(())
    }

    fn latency_bytes(&self) -> usize {
        if !self.shared.alive.load(Ordering::Acquire) {
            return 0;
        }
        self.shared
            .ring
            .used_bytes()
            .saturating_add(self.shared.host_latency.load(Ordering::Relaxed))
    }

    fn queue_limit_bytes(&self) -> Option<usize> {
        Some(self.shared.limit_frames() * self.shared.stride)
    }
}

impl CaptureSource for Endpoint {
    fn read_period(&mut self, out: &mut [u8]) {
        let n = self.shared.ring.pop_max(out);
        out[n..].fill(0);
    }

    fn latency_bytes(&self) -> usize {
        self.shared.ring.used_bytes()
    }
}

fn run(
    name: &str,
    description: &str,
    format: AudioFormat,
    capture: bool,
    shared: &Arc<Shared>,
    ready: &Sender<Result<(), String>>,
) -> Result<(), DeviceError> {
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(error)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(error)?;
    let core = context.connect_rc(None).map_err(error)?;
    let failed = Arc::new(AtomicBool::new(false));
    let failed_callback = failed.clone();
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _, _, _| {
            if id == 0 {
                failed_callback.store(true, Ordering::Release);
            }
        })
        .register();
    let stream = pw::stream::StreamBox::new(
        &core,
        name,
        properties! {
            "media.type" => "Audio",
            "media.category" => if capture { "Capture" } else { "Playback" },
            "media.role" => "Music",
            "node.name" => name,
            "node.description" => description,
            "node.latency" => "256/48000",
        },
    )
    .map_err(error)?;
    let stride = format.frame_bytes();
    let worker = Worker {
        shared: shared.clone(),
        playback: Playback::default(),
        follow: Follow::default(),
    };
    // A listener of its own: this event comes on the mainloop thread, and the
    // process callback of a stream that follows its source runs on another.
    let _areas = stream
        .add_local_listener_with_user_data(shared.clone())
        .io_changed(|_, shared, id, area, size| {
            if id == spa::sys::SPA_IO_RateMatch {
                let whole = size as usize >= size_of::<spa::sys::spa_io_rate_match>();
                let area = if whole {
                    area.cast()
                } else {
                    std::ptr::null_mut()
                };
                shared.rate_match.store(area, Ordering::Release);
            }
        })
        .register()
        .map_err(error)?;
    let _listener = stream
        .add_local_listener_with_user_data(worker)
        .process(move |stream, worker| {
            let Worker {
                shared,
                playback,
                follow,
            } = worker;
            let Some(mut buffer) = ProcessBuffer::dequeue(stream) else {
                return;
            };
            let requested = buffer.requested() as usize;
            let Some(data) = buffer.data() else {
                return;
            };
            if capture {
                let offset = data.chunk().offset() as usize;
                let size = data.chunk().size() as usize;
                if let Some(bytes) = data.data() {
                    let offset = offset.min(bytes.len());
                    let size = size.min(bytes.len() - offset) / stride * stride;
                    for period in bytes[offset..offset + size].chunks(QUANTUM_FRAMES * stride) {
                        shared.ring.push_drop_oldest(period);
                    }
                    shared.transferred.fetch_add(size, Ordering::Relaxed);
                }
            } else {
                let size = if let Some(bytes) = data.data() {
                    let frames = bytes.len() / stride;
                    let frames = if requested == 0 {
                        frames.min(QUANTUM_FRAMES)
                    } else {
                        frames.min(requested)
                    };
                    let size = frames * stride;
                    let available = shared.ring.used_bytes();
                    let reserve = shared.reserve;
                    let out = &mut bytes[..size];
                    let n = if reserve == 0 {
                        playback.pull(&shared.ring, out, stride)
                    } else {
                        shared.pull_frames.store(frames, Ordering::Relaxed);
                        let n = playback.pull_following(
                            follow,
                            &shared.ring,
                            out,
                            stride,
                            reserve,
                            format.rate,
                        );
                        shared.set_speed(follow.speed());
                        let grown = follow.grown(format.rate);
                        shared.grown.store(grown, Ordering::Relaxed);
                        n
                    };
                    let offset = shared.transferred.fetch_add(n, Ordering::Relaxed);
                    // The queue holds two host callbacks at least, and one
                    // quantum more after each underrun, up to its maximum.
                    let mut queue = (2 * frames).min(MAX_QUEUE_FRAMES);
                    if playback.primed
                        && playback.gaps.pull(
                            Instant::now(),
                            frames,
                            n / stride,
                            format.rate,
                            &shared.health,
                        )
                    {
                        queue = queue.max(
                            (shared.queue_frames.load(Ordering::Relaxed) + QUANTUM_FRAMES)
                                .min(MAX_QUEUE_FRAMES),
                        );
                    }
                    shared.queue_frames.fetch_max(queue, Ordering::Relaxed);
                    log::debug!(target: "vmlab_hv_devices::audio::pipewire::pull",
                        "PipeWire pull requested_frames={frames} available_frames={} delivered_frames={} pcm_offset={offset} dma_submitted={} queued_bytes={} silence_frames={} priming={} speed_ppm={:.1}",
                        available / stride,
                        n / stride,
                        shared.submitted.load(Ordering::Relaxed),
                        shared.ring.used_bytes(),
                        (size - n) / stride,
                        !playback.primed,
                        follow.speed() * 1e6,
                    );
                    size
                } else {
                    0
                };
                *data.chunk_mut().offset_mut() = 0;
                *data.chunk_mut().stride_mut() = stride as i32;
                *data.chunk_mut().size_mut() = size as u32;
                buffer.set_frames(size / stride);
            }
            if let Ok(time) = stream.time() {
                let rate = time.rate();
                let delay = (time.delay().max(0) as u128)
                    .saturating_mul(rate.num as u128)
                    .saturating_mul(format.rate as u128)
                    / u128::from(rate.denom.max(1));
                let bytes = delay
                    .saturating_add(time.buffered() as u128)
                    .saturating_add(time.queued() as u128)
                    .saturating_mul(stride as u128);
                shared
                    .host_latency
                    .store(bytes.min(usize::MAX as u128) as usize, Ordering::Relaxed);
            }
        })
        .register()
        .map_err(error)?;
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(match format.sample_format {
        SampleFormat::S16Le => spa::param::audio::AudioFormat::S16LE,
        SampleFormat::F32Le => spa::param::audio::AudioFormat::F32LE,
    });
    info.set_rate(format.rate);
    info.set_channels(format.channels.into());
    let mut positions = [0; spa::param::audio::MAX_CHANNELS];
    if format.channels == 1 {
        positions[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    } else {
        positions[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        positions[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    }
    info.set_position(positions);
    let pod = spa::pod::Value::Object(spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    });
    let bytes =
        spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &pod)
            .map_err(|e| error(format!("format serialization: {e:?}")))?
            .0
            .into_inner();
    let mut params =
        [spa::pod::Pod::from_bytes(&bytes).ok_or_else(|| error("invalid format pod"))?];
    let connection = Connection(&stream);
    stream
        .connect(
            if capture {
                spa::utils::Direction::Input
            } else {
                spa::utils::Direction::Output
            },
            None,
            stream_flags(shared.reserve != 0),
            &mut params,
        )
        .map_err(error)?;
    let deadline = Instant::now() + START_TIMEOUT;
    let mut started = false;
    let mut reported = Instant::now();
    while !shared.stop.load(Ordering::Acquire) {
        if !capture && reported.elapsed() >= REPORT_EVERY {
            let seconds = reported.elapsed().as_secs();
            reported = Instant::now();
            let queue = shared.limit_frames();
            if let Some(line) = health_report(&shared.health, seconds, queue) {
                log::warn!("{line}");
            }
        }
        if mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(LOOP_TIMEOUT))
            < 0
        {
            return Err(error("mainloop failed"));
        }
        if failed.load(Ordering::Acquire) {
            return Err(error("server disconnected"));
        }
        match stream.state() {
            pw::stream::StreamState::Error(e) => return Err(error(e)),
            pw::stream::StreamState::Unconnected => return Err(error("stream disconnected")),
            pw::stream::StreamState::Paused | pw::stream::StreamState::Streaming if !started => {
                let _ = ready.send(Ok(()));
                started = true;
            }
            _ => {}
        }
        if !started && Instant::now() >= deadline {
            return Err(error("stream startup timed out"));
        }
    }
    drop(connection);
    if !capture {
        let queue = shared.limit_frames();
        if let Some(line) = health_report(&shared.health, reported.elapsed().as_secs(), queue) {
            log::warn!("{line}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_prefill_preserves_pcm_and_a_quantum_of_timer_jitter() {
        for stride in [2, 4, 8] {
            let quantum = 256 * stride;
            let ring = SpscRing::with_capacity_bytes(4 * quantum);
            let mut playback = Playback::default();
            let mut out = vec![9; quantum];
            ring.push_drop_oldest(&vec![1; quantum]);
            assert_eq!(playback.pull(&ring, &mut out, stride), 0);
            assert_eq!(ring.used_bytes(), quantum);
            assert_eq!(out, vec![0; quantum]);
            ring.push_drop_oldest(&vec![2; quantum]);
            assert_eq!(playback.pull(&ring, &mut out, stride), quantum);
            assert_eq!(out, vec![1; quantum]);
            // The next pull arrives before the delayed producer runs.
            assert_eq!(playback.pull(&ring, &mut out, stride), quantum);
            assert_eq!(out, vec![2; quantum]);
            ring.push_drop_oldest(&vec![3; 2 * quantum]);
            assert_eq!(playback.pull(&ring, &mut out, stride), quantum);
            assert_eq!(out, vec![3; quantum]);
            assert_eq!(ring.used_bytes(), quantum);
        }
    }

    /// A short pull counts as an underrun only when PCM follows it: the last
    /// pull of a sound is short too, and is not one.
    #[test]
    fn an_underrun_is_a_short_pull_inside_a_running_stream() {
        let health = Health::default();
        let mut gaps = Gaps::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert!(!gaps.pull(at(0), 256, 256, 48000, &health));
        // The producer is late: one pull is 100 frames short, the next empty.
        assert!(!gaps.pull(at(5), 256, 156, 48000, &health));
        assert!(!gaps.pull(at(10), 256, 0, 48000, &health));
        assert_eq!(health.underruns.load(Ordering::Relaxed), 0);
        // PCM is back: both short pulls were an underrun.
        assert!(gaps.pull(at(16), 256, 256, 48000, &health));
        assert_eq!(health.underruns.load(Ordering::Relaxed), 2);
        assert_eq!(health.silence_frames.load(Ordering::Relaxed), 100 + 256);
        assert_eq!(health.late_callbacks.load(Ordering::Relaxed), 0);
        // The sound ends on a partial pull, and the next one starts a second
        // later: no underrun.
        assert!(!gaps.pull(at(21), 256, 96, 48000, &health));
        for step in 0..215 {
            assert!(!gaps.pull(at(26 + step * 5), 256, 0, 48000, &health));
        }
        assert!(!gaps.pull(at(1100), 256, 256, 48000, &health));
        assert_eq!(health.late_callbacks.load(Ordering::Relaxed), 0);
        assert_eq!(health.underruns.load(Ordering::Relaxed), 2);
        // A callback 30 ms after the one before is late, while PCM flows.
        assert!(!gaps.pull(at(1130), 256, 256, 48000, &health));
        assert_eq!(health.late_callbacks.load(Ordering::Relaxed), 1);
        assert_eq!(health.longest_gap_us.load(Ordering::Relaxed), 30_000);

        let line = health_report(&health, 10, 768).unwrap();
        assert_eq!(
            line,
            "PipeWire playback underrun: underruns=2 silence_frames=356 late_callbacks=1 \
             longest_gap_ms=30.0 interval_s=10 queue_frames=768"
        );
        // A report empties the counters, and a clean interval says nothing.
        assert_eq!(health_report(&health, 10, 768), None);
    }

    #[test]
    fn the_resampler_reads_faster_for_a_smaller_rate_and_never_gets_one() {
        assert!(resampler_rate(0.0001) < 1.0 && resampler_rate(-0.0001) > 1.0);
        for speed in [0.0, -0.0, 1e-18] {
            let rate = resampler_rate(speed);
            assert!(rate != 1.0 && (rate - 1.0).abs() < 1e-8, "{rate}");
        }
    }

    /// The stream of the HDA stays on its mainloop thread, one cycle behind.
    #[test]
    fn only_a_stream_that_follows_its_source_plays_inside_the_cycle() {
        use pw::stream::StreamFlags;
        let plain = StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS;
        assert_eq!(stream_flags(false), plain);
        assert_eq!(stream_flags(true), plain | StreamFlags::RT_PROCESS);
    }

    /// A host whose callback asks for more than 256 frames gets two of its
    /// own callbacks as the reserve, not two of ours.
    #[test]
    fn playback_prefill_follows_a_larger_host_quantum() {
        let stride = 4;
        let ring = SpscRing::with_capacity_bytes(4096 * stride);
        let mut playback = Playback::default();
        let mut out = vec![9; 1024 * stride];
        ring.push_drop_oldest(&vec![1; 512 * stride]);
        assert_eq!(playback.pull(&ring, &mut out, stride), 0);
        for _ in 0..3 {
            ring.push_drop_oldest(&vec![1; 512 * stride]);
        }
        assert_eq!(playback.pull(&ring, &mut out, stride), 1024 * stride);
        assert_eq!(ring.used_bytes(), 1024 * stride);
    }

    #[test]
    fn playback_prefill_drains_short_sounds_after_two_pulls() {
        let ring = SpscRing::with_capacity_bytes(4096);
        let mut playback = Playback::default();
        let mut out = [9; 1024];
        for _ in 0..4 {
            assert_eq!(playback.pull(&ring, &mut out, 4), 0);
        }
        ring.push_drop_oldest(&[1; 96 * 4]);
        for _ in 0..2 {
            assert_eq!(playback.pull(&ring, &mut out, 4), 0);
            assert_eq!(ring.used_bytes(), 96 * 4);
        }
        assert_eq!(playback.pull(&ring, &mut out, 4), 96 * 4);
        assert_eq!(&out[..96 * 4], &[1; 96 * 4]);
        assert!(out[96 * 4..].iter().all(|byte| *byte == 0));
        assert_eq!(playback.pull(&ring, &mut out, 4), 0);
        ring.push_drop_oldest(&[2; 32 * 4]);
        assert_eq!(playback.pull(&ring, &mut out, 4), 32 * 4);
        assert_eq!(&out[..32 * 4], &[2; 32 * 4]);
    }

    #[test]
    fn graph_latency_does_not_count_as_queued_pcm() {
        let endpoint = |reserve| Endpoint {
            shared: Arc::new(Shared {
                ring: SpscRing::with_capacity_bytes(4096),
                stride: 4,
                queue_frames: Arc::new(AtomicUsize::new(QUEUE_FRAMES)),
                reserve,
                grown: AtomicUsize::new(0),
                rate_match: AtomicPtr::default(),
                pull_frames: AtomicUsize::new(QUANTUM_FRAMES),
                health: Health::default(),
                stop: AtomicBool::new(false),
                alive: AtomicBool::new(true),
                host_latency: AtomicUsize::new(8192),
                transferred: AtomicUsize::new(0),
                submitted: AtomicUsize::new(0),
            }),
            join: None,
            dropped: false,
        };
        let mut sink = endpoint(0);
        assert_eq!(sink.queued_bytes(), 0);
        assert_eq!(sink.queue_limit_bytes(), Some(QUEUE_FRAMES * 4));
        assert_eq!(PlaybackSink::latency_bytes(&sink), 8192);
        // A stream that follows its source aims for a callback and the
        // reserve instead (card #3489).
        assert_eq!(endpoint(240).queue_limit_bytes(), Some((256 + 240) * 4));
        sink.write_period(&[1; 1024]);
        assert_eq!(sink.queued_bytes(), 1024);
        assert_eq!(PlaybackSink::latency_bytes(&sink), 9216);
        sink.shared.alive.store(false, Ordering::Release);
        assert_eq!(sink.queued_bytes(), 0);
        assert_eq!(PlaybackSink::latency_bytes(&sink), 0);
    }

    #[test]
    #[cfg_attr(
        vmlab_ci_no_host_assets,
        ignore = "requires a live PipeWire session and default sink"
    )]
    fn real_pipewire_playback_smoke() {
        if !super::super::probe_environment().pipewire_socket_reachable {
            eprintln!(
                "SKIP real_pipewire_playback_smoke: PipeWire socket unavailable under XDG_RUNTIME_DIR"
            );
            return;
        }
        let host = PipeWireHost::new("vmlab.test.playback", "vmlab playback smoke").unwrap();
        let format = AudioFormat {
            sample_format: SampleFormat::S16Le,
            channels: 2,
            rate: 48000,
        };
        let mut sink = host.open(format, false, 0).unwrap();
        let mut pcm = [0u8; 1024];
        for (i, frame) in pcm.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let sample =
                ((i as f32 * std::f32::consts::TAU * 440.0 / 48000.0).sin() * 1000.0) as i16;
            frame[..2].copy_from_slice(&sample.to_le_bytes());
            frame[2..].copy_from_slice(&sample.to_le_bytes());
        }
        let deadline = Instant::now() + START_TIMEOUT;
        while sink.shared.transferred.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
            sink.write_period(&pcm);
            thread::sleep(LOOP_TIMEOUT);
        }
        assert!(
            sink.shared.transferred.load(Ordering::Relaxed) > 0,
            "PipeWire connected but no playback process callback consumed PCM; check the default sink and session manager"
        );
        let worker = sink.shared.clone();
        drop(sink);
        assert!(!worker.alive.load(Ordering::Acquire));
    }

    #[test]
    #[cfg_attr(
        vmlab_ci_no_host_assets,
        ignore = "requires a live PipeWire session and default sink"
    )]
    fn real_pipewire_formats() {
        if !super::super::test_session::available("real_pipewire_formats", true) {
            return;
        }
        let host = PipeWireHost::new("vmlab.test.formats", "vmlab format smoke").unwrap();
        for sample_format in [SampleFormat::S16Le, SampleFormat::F32Le] {
            for channels in [1, 2] {
                let format = AudioFormat {
                    sample_format,
                    channels,
                    rate: 48000,
                };
                let mut sink = host.open(format, false, 0).unwrap();
                let pcm = vec![0; 256 * format.frame_bytes()];
                let deadline = Instant::now() + START_TIMEOUT;
                while sink.shared.transferred.load(Ordering::Relaxed) == 0
                    && Instant::now() < deadline
                {
                    sink.write_period(&pcm);
                    thread::sleep(LOOP_TIMEOUT);
                }
                assert!(
                    sink.shared.transferred.load(Ordering::Relaxed) > 0,
                    "format {format:?} did not process PCM"
                );
            }
        }
    }

    struct Child(std::process::Child);

    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn daemon_disconnect_joins_worker() {
        use std::process::{Command, Stdio};
        if let Some(marker) = std::env::var_os("VMLAB_AUDIO_DISCONNECT_CHILD") {
            let host = PipeWireHost::new("vmlab.test.disconnect", "disconnect test").unwrap();
            let format = AudioFormat {
                sample_format: SampleFormat::S16Le,
                channels: 2,
                rate: 48000,
            };
            // The callback of the second runs on the data loop.
            let mut sinks = [0, 240].map(|reserve| host.open(format, false, reserve).unwrap());
            let alive = |sink: &Endpoint| sink.shared.alive.load(Ordering::Acquire);
            std::fs::write(marker, b"ready").unwrap();
            let deadline = Instant::now() + START_TIMEOUT;
            while sinks.iter().any(alive) && Instant::now() < deadline {
                for sink in &mut sinks {
                    sink.write_period(&[0; 1024]);
                }
                thread::sleep(LOOP_TIMEOUT);
            }
            assert!(
                !sinks.iter().any(alive),
                "worker survived daemon disconnect"
            );
            assert_eq!(PlaybackSink::latency_bytes(&sinks[1]), 0);
            let start = Instant::now();
            drop(sinks);
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "drop did not join promptly"
            );
            return;
        }
        if Command::new("pipewire").arg("--version").output().is_err() {
            eprintln!("SKIP daemon_disconnect_joins_worker: pipewire executable unavailable");
            return;
        }
        let temp = Command::new("mktemp").arg("-d").output().unwrap();
        assert!(temp.status.success());
        let directory = std::path::PathBuf::from(String::from_utf8(temp.stdout).unwrap().trim());
        let marker = directory.join("ready");
        let mut daemon = Child(
            Command::new("pipewire")
                .env("XDG_RUNTIME_DIR", &directory)
                .env("PIPEWIRE_RUNTIME_DIR", &directory)
                .env_remove("PIPEWIRE_REMOTE")
                .env_remove("PIPEWIRE_CORE")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let socket = directory.join("pipewire-0");
        let deadline = Instant::now() + START_TIMEOUT;
        while std::os::unix::net::UnixStream::connect(&socket).is_err() && Instant::now() < deadline
        {
            assert!(
                daemon.0.try_wait().unwrap().is_none(),
                "isolated PipeWire daemon failed to start"
            );
            thread::sleep(LOOP_TIMEOUT);
        }
        assert!(socket.exists(), "isolated PipeWire socket did not appear");
        let mut client = Child(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "audio::pipewire::tests::daemon_disconnect_joins_worker",
                    "--exact",
                    "--nocapture",
                ])
                .env("XDG_RUNTIME_DIR", &directory)
                .env("PIPEWIRE_RUNTIME_DIR", &directory)
                .env("PIPEWIRE_REMOTE", "pipewire-0")
                .env("VMLAB_AUDIO_DISCONNECT_CHILD", &marker)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + START_TIMEOUT + Duration::from_secs(1);
        while !marker.exists() && Instant::now() < deadline {
            assert!(
                client.0.try_wait().unwrap().is_none(),
                "disconnect client failed before opening stream"
            );
            thread::sleep(LOOP_TIMEOUT);
        }
        assert!(marker.exists(), "disconnect client did not open stream");
        daemon.0.kill().unwrap();
        daemon.0.wait().unwrap();
        let deadline = Instant::now() + START_TIMEOUT + Duration::from_secs(1);
        loop {
            if let Some(status) = client.0.try_wait().unwrap() {
                assert!(status.success(), "disconnect client failed: {status}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "disconnect client leaked its worker"
            );
            thread::sleep(LOOP_TIMEOUT);
        }
        drop(client);
        drop(daemon);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
