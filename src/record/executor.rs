//! The recorder's executor: the RFB read loop, the ffmpeg child and the
//! clock, around the pure [`Core`].
//!
//! Three concerns, three tasks. The *reader* owns the display connection —
//! RFB on QEMU's VNC socket, or vmlab-hv's native frame protocol on its
//! `display.sock` ([`StreamSource`]) — and feeds every decoded rectangle to
//! the core; when the connection drops it marks the gap and retries the
//! socket until it is back (a `vm restart` or a snapshot restore replaces the
//! hypervisor under it, D6). The *input* task drains
//! the display's feed into the core. The *clock* — the recorder task itself
//! — ticks at the frame rate, takes the frames due and writes them to
//! ffmpeg. Any event can advance the clock and resize a frame, so core
//! operations run on the blocking pool. Encoding never holds the core.
//!
//! A recording with sound has two more ([`SoundTasks`]): one hears what the
//! guest plays, on a connection of its own, and one writes the track of
//! [`super::sound`] to a second pipe of ffmpeg. With idle compression a third
//! tells the core when there is sound. ffmpeg takes both pipes at
//! the pace of the later one, so neither task may wait for the frames.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use tokio::io::AsyncWriteExt;
use tokio::net::unix::pipe;
use tokio::sync::{Mutex, Notify, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use vmlab_hv_display::{Message, SoundEncoding};

use super::core::{Core, CursorShape, Cut, Frames, Later, TimelineEntry};
use super::encoder::{Encoder, EncoderPlan, MAX_VIDEO_BYTES};
use super::input::TimedInput;
use super::sound::{Piece, SoundTrack, Splice};
use super::{Settings, timeline_path};
use crate::hvdisplay::{NativeStream, SoundStream};
use crate::sync::LockRecover;
use crate::vnc::{StreamEvent, VncClient};

/// How often a dropped connection is retried.
const RECONNECT_EVERY: Duration = Duration::from_millis(250);

/// How far the video ends before the present. A host under load needs a while
/// for a picture, which vmlab-hv gives with the time it was made. It has its
/// place in the video as long as the core has not gone past that. Less than
/// what the sound waits for, and more than a picture takes on a busy host.
const PICTURE_WAIT: Duration = Duration::from_millis(150);

/// How often the sound goes to ffmpeg.
const SOUND_EVERY: Duration = Duration::from_millis(20);
/// A piece of sound whose time is further from the present is not placed.
const SOUND_NEAR: i64 = 10_000_000_000;

/// Where a recording's frames come from: a socket path, so a reconnect finds
/// the hypervisor a restart put in place of the old one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamSource {
    /// An RFB server: QEMU's `-vnc` socket.
    Vnc(PathBuf),
    /// vmlab-hv's native frame protocol (§22, phase 2b): damage, cursor
    /// shape and position, resizes, with no RFB in between (HV phase-2 D8).
    Native(PathBuf),
}

impl StreamSource {
    fn path(&self) -> &std::path::Path {
        match self {
            Self::Vnc(p) | Self::Native(p) => p,
        }
    }
}

/// One live connection to a [`StreamSource`].
enum Stream {
    Vnc(VncClient),
    Native(NativeStream),
}

impl Stream {
    async fn connect(source: &StreamSource) -> Result<Self> {
        Ok(match source {
            StreamSource::Vnc(sock) => {
                let mut client = VncClient::connect(sock).await?;
                client
                    .start_stream()
                    .await
                    .context("starting the VNC stream")?;
                Self::Vnc(client)
            }
            StreamSource::Native(sock) => Self::Native(NativeStream::connect(sock).await?),
        })
    }

    fn size(&self) -> (u16, u16) {
        match self {
            Self::Vnc(c) => (c.width, c.height),
            Self::Native(c) => (c.width, c.height),
        }
    }

    async fn next_update(&mut self) -> Result<Vec<StreamEvent>> {
        match self {
            Self::Vnc(c) => c.next_update().await,
            Self::Native(c) => c.next_update().await,
        }
    }

    /// When the last update was made, as an offset from the start of the
    /// recording: RFB does not say, so that is now.
    fn time(&self, clock: Clock) -> Duration {
        let now = clock.now();
        match self {
            Self::Vnc(_) => now,
            Self::Native(c) => c.time_ns().map_or(now, |ns| clock.at(ns).min(now)),
        }
    }
}

/// What a recorder needs: nothing about a lab (D18).
pub struct RecorderSpec {
    /// Where the machine's frames come from.
    pub source: StreamSource,
    /// Where the video goes; its extension chose the format.
    pub output: PathBuf,
    pub settings: Settings,
    /// The ffmpeg to run, already checked for the format's encoder.
    pub ffmpeg: PathBuf,
    /// The display's input feed.
    pub inputs: mpsc::UnboundedReceiver<TimedInput>,
}

/// A finalised recording.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    pub path: PathBuf,
    /// Length of the video written.
    pub duration: Duration,
    /// The timeline sidecar, when one was asked for.
    pub timeline: Option<PathBuf>,
    /// Why it ended on its own (duration, byte limit or error).
    pub ended_by: Option<String>,
}

/// A live recording: stop it and get the finished file.
pub struct Recorder {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<Finished>>,
    pub started: Instant,
}

impl Recorder {
    /// Connect to the socket, start ffmpeg and begin the clock. Returns once
    /// the first connection is up and the encoder is running, so a caller
    /// holding a paused VM (D20) knows the first frame will be caught; a
    /// socket that refuses or an ffmpeg that fails to start are errors here,
    /// not later.
    pub async fn start(spec: RecorderSpec) -> Result<Self> {
        Self::begin(spec, false).await
    }

    /// As [`Recorder::start`], with what the guest plays in the file. An
    /// error when the machine gives no sound.
    pub async fn start_with_sound(spec: RecorderSpec) -> Result<Self> {
        Self::begin(spec, true).await
    }

    async fn begin(spec: RecorderSpec, with_sound: bool) -> Result<Self> {
        let client = Stream::connect(&spec.source)
            .await
            .with_context(|| format!("connecting to {}", spec.source.path().display()))?;
        let (encoder, sound) = if with_sound {
            let stream = SoundStream::connect(spec.source.path())
                .await?
                .ok_or_else(|| {
                    anyhow!(
                        "the running VM gives no sound: it started without a sound device, or \
                         under an older vmlab; restart it, or record with `--no-audio`"
                    )
                })?;
            let plan = EncoderPlan::with_sound(&spec.ffmpeg, &spec.settings, &spec.output);
            let (encoder, pipe) = Encoder::spawn_with_sound(&plan, &spec.output)?;
            (encoder, Some((stream, pipe)))
        } else {
            let plan = EncoderPlan::new(&spec.ffmpeg, &spec.settings, &spec.output);
            (Encoder::spawn(&plan, &spec.output)?, None)
        };

        let clock = Clock::start();
        let started = clock.started;
        let mut initial = Core::new(spec.settings.clone());
        if matches!(spec.source, StreamSource::Native(_)) {
            initial.wait_for_frame();
        }
        let (w, h) = client.size();
        let core = SharedCore(Arc::new(Mutex::new(initial)));
        core.apply(move |c| c.connected(Duration::ZERO, w, h)).await;
        let (stop, stopped) = watch::channel(false);
        let sound = sound.map(|(stream, pipe)| {
            SoundTasks::spawn(
                spec.source.path().to_path_buf(),
                stream,
                pipe,
                core.clone(),
                &spec.settings,
                clock,
            )
        });
        let task = tokio::spawn(run(spec, client, encoder, sound, core, clock, stopped));
        Ok(Self {
            stop,
            task,
            started,
        })
    }

    /// Whether the recording ended on its own.
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// Finalise: close ffmpeg's stdin, let it write its trailer, wait.
    pub async fn stop(mut self) -> Result<Finished> {
        let _ = self.stop.send(true);
        self.wait().await
    }

    /// Waiting on a JoinHandle is cancel-safe if a stop request wins the race.
    pub(crate) async fn wait(&mut self) -> Result<Finished> {
        (&mut self.task)
            .await
            .map_err(|e| anyhow!("recorder task failed: {e}"))?
    }
}

#[derive(Clone)]
struct SharedCore(Arc<Mutex<Core>>);

impl SharedCore {
    // Acquire before dispatch so only one job per recorder occupies the
    // blocking pool. Even if its caller is aborted, an in-flight job keeps
    // the guard until completion, so finalisation waits for it.
    async fn apply<T: Send + 'static>(&self, f: impl FnOnce(&mut Core) -> T + Send + 'static) -> T {
        let mut core = self.0.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || f(&mut core))
            .await
            .expect("recorder core task failed")
    }
}

async fn run(
    spec: RecorderSpec,
    client: Stream,
    mut encoder: Encoder,
    mut sound: Option<SoundTasks>,
    core: SharedCore,
    clock: Clock,
    mut stopped: watch::Receiver<bool>,
) -> Result<Finished> {
    let started = clock.started;
    let RecorderSpec {
        source,
        output,
        settings,
        inputs,
        ..
    } = spec;
    let native = matches!(source, StreamSource::Native(_));
    let reader_stop = stopped.clone();
    let reader = tokio::spawn(read_loop(source, client, core.clone(), clock, reader_stop));
    let feed = tokio::spawn(input_loop(inputs, core.clone(), started, native));

    let dt = Duration::from_nanos(1_000_000_000 / u64::from(settings.fps));
    let mut ticks = tokio::time::interval(dt);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ended_by = None;
    let mut encoder_exited = false;
    let mut long_enough = false;
    let write = loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => break Ok(()),
            exit = encoder.wait_for_exit() => {
                // Skip the flush. finish() checks the cached exit status.
                encoder_exited = true;
                ended_by = Some("ffmpeg exited early".into());
                break exit;
            }
            _ = ticks.tick() => {}
        }
        let frames = core.apply(move |c| c.tick(clock.due())).await;
        if let Err(e) = write_frames(&mut encoder, &frames).await {
            break Err(e);
        }
        if let Some(max) = settings.max_duration {
            let video = core.0.lock().await.video_duration();
            if video >= max {
                long_enough = true;
                ended_by = Some(format!(
                    "reached the maximum duration of {:.1} s",
                    max.as_secs_f64()
                ));
                break Ok(());
            }
        }
    };
    reader.abort();
    feed.abort();

    // Flush what the clock owes (an open idle run, the last interval), then
    // the trailer. A write error means ffmpeg is gone; finish still reports
    // what it left behind.
    let flush = write.is_ok() && !encoder_exited;
    let (frames, duration, timeline, dropped) = core
        .apply(move |c| {
            let frames = if flush {
                c.finish(if long_enough {
                    clock.due()
                } else {
                    clock.now()
                })
            } else {
                Frames::default()
            };
            (
                frames,
                c.video_duration(),
                c.take_timeline(),
                c.dropped_frames(),
            )
        })
        .await;
    if dropped > 0 {
        tracing::warn!(
            "recorder: {}: the encoder fell behind; {} frames repeat the picture before them",
            output.display(),
            dropped
        );
    }
    let write = match write {
        Ok(()) => {
            if let Some(sound) = sound.as_mut().filter(|_| flush) {
                sound.finish();
            }
            write_frames(&mut encoder, &frames).await
        }
        Err(e) => Err(e),
    };
    if write.is_err() || !flush {
        // Closes the pipe of the sound, which ffmpeg may still wait for.
        sound = None;
    }
    if let Err(e) = write {
        // At -fs ffmpeg stops reading but can keep stdin open throughout
        // finalisation. Give it the full trailer timeout in
        // finish(). Below the limit a stall can mean a partial frame.
        if e.kind() == std::io::ErrorKind::TimedOut && !at_video_limit(&output) {
            return Err(e).with_context(|| {
                format!("ffmpeg timed out writing frames to {}", output.display())
            });
        }
        ended_by = Some(format!("writing a frame to ffmpeg: {e}"));
    }
    let path = encoder.finish().await?;
    drop(sound);
    // At -fs ffmpeg closes its pipe successfully, possibly mid-write.
    // Only classify that as a limit after checking its exit status.
    if at_video_limit(&path) {
        ended_by = Some(format!(
            "reached the maximum video size of {MAX_VIDEO_BYTES} bytes"
        ));
    }

    let timeline = match timeline {
        Some((events, cuts)) => {
            let side = timeline_path(&output);
            let doc = Timeline {
                video: path.file_name().map(|n| n.to_string_lossy().into_owned()),
                fps: settings.fps,
                size: settings.size,
                duration: duration.as_secs_f64(),
                events,
                cuts,
            };
            let dest = side.clone();
            tokio::task::spawn_blocking(move || doc.write(&dest))
                .await?
                .with_context(|| format!("writing {}", side.display()))?;
            Some(side)
        }
        None => None,
    };
    Ok(Finished {
        path,
        duration,
        timeline,
        ended_by,
    })
}

/// The clock of a recording, which starts at zero.
#[derive(Clone, Copy)]
struct Clock {
    started: Instant,
    /// The start on the host's monotonic clock, by which vmlab-hv says when a
    /// picture is made and a sound is played.
    started_ns: i64,
}

impl Clock {
    fn start() -> Self {
        Self {
            started: Instant::now(),
            started_ns: monotonic_ns(),
        }
    }

    fn now(self) -> Duration {
        self.started.elapsed()
    }

    /// Up to where the video is due.
    fn due(self) -> Duration {
        self.now().saturating_sub(PICTURE_WAIT)
    }

    /// A time of the host's monotonic clock, or zero when it is before the
    /// start.
    fn at(self, monotonic_ns: u64) -> Duration {
        let ns = i128::from(monotonic_ns) - i128::from(self.started_ns);
        Duration::from_nanos(u64::try_from(ns.max(0)).unwrap_or(u64::MAX))
    }
}

/// The host's monotonic clock.
fn monotonic_ns() -> i64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    now.tv_sec * 1_000_000_000 + now.tv_nsec
}

/// What the guest plays, on its way into the file. The tasks end when this
/// drops.
struct SoundTasks {
    _tasks: JoinSet<()>,
    /// Told when the video is over.
    over: Option<oneshot::Sender<()>>,
}

impl SoundTasks {
    fn spawn(
        socket: PathBuf,
        stream: SoundStream,
        pipe: pipe::Sender,
        core: SharedCore,
        settings: &Settings,
        clock: Clock,
    ) -> Self {
        let fps = settings.fps;
        let track = Arc::new(std::sync::Mutex::new(SoundTrack::default()));
        let (end, over) = oneshot::channel();
        let mut tasks = JoinSet::new();
        let loud = settings.compress_idle.map(|_| Arc::new(Loud::default()));
        if let Some(loud) = loud.clone() {
            tasks.spawn(tell(loud, core.clone()));
        }
        tasks.spawn(hear(socket, stream, track.clone(), loud, clock));
        tasks.spawn(async move {
            if let Err(e) = write_sound(&track, pipe, &core, fps, clock, over).await {
                // ffmpeg has gone. The frames find that out too, and why.
                tracing::debug!("recorder: writing the sound to ffmpeg: {e}");
            }
            let lost = track.lock_recover().lost();
            if lost > 0 {
                tracing::warn!(
                    "recorder: {:.1} s of the guest's sound are silence in the recording: the \
                     encoder or the host was too slow",
                    lost as f64 / f64::from(super::sound::RATE)
                );
            }
        });
        Self {
            _tasks: tasks,
            over: Some(end),
        }
    }

    /// The core has finished: write the track up to the end of the video and
    /// close it.
    fn finish(&mut self) {
        if let Some(over) = self.over.take() {
            let _ = over.send(());
        }
    }
}

/// When the guest was to be heard, on its way from [`hear`] to [`tell`].
#[derive(Default)]
struct Loud {
    range: std::sync::Mutex<Option<(Duration, Duration)>>,
    more: Notify,
}

impl Loud {
    fn add(&self, (from, to): (Duration, Duration)) {
        let mut range = self.range.lock_recover();
        let (a, b) = range.unwrap_or((from, to));
        *range = Some((a.min(from), b.max(to)));
        self.more.notify_one();
    }
}

/// Tell the core that the guest is to be heard: the picture of that time is
/// not idle. This does not wait for ffmpeg, as [`write_sound`] does, and
/// [`hear`] does not wait for this: a guest can play thousands of pieces in a
/// second, and the core takes a while for each frame.
async fn tell(loud: Arc<Loud>, core: SharedCore) {
    loop {
        loud.more.notified().await;
        let range = loud.range.lock_recover().take();
        if let Some((from, to)) = range {
            core.apply(move |c| c.sound(from, to)).await;
        }
    }
}

/// Put every piece that the guest plays into the track, and connect again
/// when a `vm restart` or a restore replaces the hypervisor. `loud` is there
/// when the core wants to know of sound.
async fn hear(
    socket: PathBuf,
    mut stream: SoundStream,
    track: Arc<std::sync::Mutex<SoundTrack>>,
    loud: Option<Arc<Loud>>,
    clock: Clock,
) {
    loop {
        while let Some(message) = stream.next().await {
            if let Some(piece) = piece_of(message, clock.started_ns)
                && (piece.at - clock.now().as_nanos() as i64).abs() < SOUND_NEAR
            {
                if let Some(loud) = &loud
                    && let Some(range) = piece.loud()
                {
                    loud.add(range);
                }
                track.lock_recover().play(piece);
            }
        }
        stream = loop {
            tokio::time::sleep(RECONNECT_EVERY).await;
            if let Ok(Some(stream)) = SoundStream::connect(&socket).await {
                break stream;
            }
        };
    }
}

fn piece_of(message: Message, started_ns: i64) -> Option<Piece> {
    let Message::Sound {
        time_ns,
        stream,
        rate,
        channels,
        encoding,
        pcm,
    } = message
    else {
        return None;
    };
    let samples: Vec<f32> = match encoding {
        SoundEncoding::S16Le => {
            let samples = pcm.as_chunks::<2>().0.iter();
            samples
                .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
                .collect()
        }
        SoundEncoding::F32Le => {
            let samples = pcm
                .as_chunks::<4>()
                .0
                .iter()
                .map(|s| f32::from_le_bytes(*s));
            // A guest can write anything, and a NaN would stay in the filter.
            samples
                .map(|s| {
                    if s.is_finite() {
                        s.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    }
                })
                .collect()
        }
    };
    let frames = match channels {
        1 => samples.iter().map(|s| [*s; 2]).collect(),
        2 => samples.as_chunks::<2>().0.to_vec(),
        _ => return None,
    };
    Some(Piece {
        at: i64::try_from(time_ns).ok()?.checked_sub(started_ns)?,
        stream,
        rate,
        frames,
    })
}

/// Write the track to ffmpeg, from the first frame of the video to its end,
/// without what the video leaves out. The wait for a slow ffmpeg is only
/// here: what the guest plays meanwhile is kept in the track, up to its
/// limit.
///
/// ffmpeg may wait for this pipe while the clock waits for ffmpeg, so this
/// task moves the core on by itself.
async fn write_sound(
    track: &std::sync::Mutex<SoundTrack>,
    mut pipe: pipe::Sender,
    core: &SharedCore,
    fps: u32,
    clock: Clock,
    mut over: oneshot::Receiver<()>,
) -> std::io::Result<()> {
    let mut ticks = tokio::time::interval(SOUND_EVERY);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut file: Option<Splice> = None;
    let begin = |origin: Option<(u64, Duration)>| {
        origin.map(|(first, at)| {
            track.lock_recover().start(at);
            Splice::new(fps, first)
        })
    };
    loop {
        tokio::select! {
            biased;
            told = &mut over => match told {
                Ok(()) => break,
                Err(_) => return Ok(()),
            },
            _ = ticks.tick() => {}
        }
        if file.is_none() {
            file = begin(core.0.lock().await.origin());
        }
        let Some(file) = &mut file else {
            track.lock_recover().forget(clock.now());
            continue;
        };
        let spans = core.apply(move |c| c.take_spans(clock.due())).await;
        file.push(&track.lock_recover().take(clock.now()), spans);
        pipe.write_all(&file.take()).await?;
    }
    // What was played at the end is still on its way here.
    tokio::time::sleep(SOUND_EVERY).await;
    let (origin, end, mut spans) = {
        let mut core = core.0.lock().await;
        (core.origin(), core.end(), core.take_spans(Duration::ZERO))
    };
    let Some((_, start)) = origin else {
        return Ok(());
    };
    let Some(mut file) = file.or_else(|| begin(origin)) else {
        return Ok(());
    };
    let length = end.saturating_sub(start);
    loop {
        let pcm = track.lock_recover().finish(start, length);
        if pcm.is_empty() {
            break;
        }
        file.push(&pcm, std::mem::take(&mut spans));
        pipe.write_all(&file.take()).await?;
    }
    file.push(&[], spans);
    pipe.write_all(&file.finish()).await
}

#[derive(serde::Serialize)]
struct Timeline {
    video: Option<String>,
    fps: u32,
    size: super::Size,
    duration: f64,
    events: Vec<TimelineEntry>,
    cuts: Vec<Cut>,
}

impl Timeline {
    fn write(self, path: &std::path::Path) -> Result<()> {
        use std::io::{BufWriter, Write};

        // Replace even a previously public file with a fresh private inode.
        let parent = path.parent().context("missing timeline directory")?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        {
            let mut writer = BufWriter::new(&mut file);
            serde_json::to_writer_pretty(&mut writer, &self)?;
            writer.flush()?;
        }
        file.persist(path)?;
        Ok(())
    }
}

fn at_video_limit(path: &std::path::Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() >= MAX_VIDEO_BYTES)
}

async fn write_frames(encoder: &mut Encoder, frames: &Frames) -> std::io::Result<()> {
    for run in frames.runs() {
        for _ in 0..run.count {
            encoder.write_frame(&run.frame.rgb).await?;
        }
    }
    Ok(())
}

/// Feed every update to the core; on a drop, mark the gap and reconnect.
async fn read_loop(
    source: StreamSource,
    mut client: Stream,
    core: SharedCore,
    clock: Clock,
    mut stopped: watch::Receiver<bool>,
) {
    loop {
        // Stream until the connection fails.
        loop {
            let next = tokio::select! {
                r = client.next_update() => r,
                _ = stopped.changed() => return,
            };
            match next {
                Ok(events) => {
                    let at = client.time(clock);
                    let native = matches!(client, Stream::Native(_));
                    core.apply(move |c| apply_update(c, at, events, native))
                        .await;
                }
                Err(e) => {
                    tracing::debug!("recorder: display stream ended: {e:#}");
                    break;
                }
            }
        }
        core.apply(move |c| c.disconnected(clock.now())).await;
        // Retry until the socket is back (a restart's new hypervisor) or we
        // stop.
        loop {
            tokio::select! {
                _ = tokio::time::sleep(RECONNECT_EVERY) => {}
                _ = stopped.changed() => return,
            }
            if let Ok(c) = Stream::connect(&source).await {
                let (w, h) = c.size();
                core.apply(move |c| c.connected(clock.now(), w, h)).await;
                client = c;
                break;
            }
        }
    }
}

fn apply_update(c: &mut Core, at: Duration, events: Vec<StreamEvent>, native: bool) {
    for ev in events {
        match ev {
            StreamEvent::Rect { x, y, w, h, bgrx } => c.rect(at, x, y, w, h, &bgrx),
            StreamEvent::DesktopSize { w, h } => c.desktop_size(at, w, h),
            StreamEvent::Cursor {
                hotspot,
                w,
                h,
                rgba,
            } => {
                let shape = CursorShape {
                    hotspot,
                    width: w,
                    height: h,
                    rgba,
                };
                if native {
                    c.later(at, Later::Cursor(shape));
                } else {
                    c.rfb_cursor(at, shape);
                }
            }
            StreamEvent::Pointer { x, y, visible } => c.later(
                at,
                Later::Pointer {
                    x: i64::from(x),
                    y: i64::from(y),
                    visible,
                },
            ),
        }
    }
}

async fn input_loop(
    mut inputs: mpsc::UnboundedReceiver<TimedInput>,
    core: SharedCore,
    started: Instant,
    native: bool,
) {
    while let Some(input) = inputs.recv().await {
        let at = input.at.saturating_duration_since(started);
        // A native picture says when it was made, and one from before this
        // input can still come.
        core.apply(move |c| {
            if native {
                c.later(at, Later::Input(input.event));
            } else {
                c.input(at, input.event);
            }
        })
        .await;
    }
}

#[cfg(test)]
mod sound_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::encoder::{check, probe};
    use crate::record::input::InputEvent;
    use crate::record::{Format, RecordOptions, Size};
    use crate::vnc::fake::{self, pattern, raw_rect, update};

    #[tokio::test]
    async fn frame_work_runs_off_the_async_worker() {
        let opts = RecordOptions {
            size: Some(Size::new(64, 32)),
            ..Default::default()
        };
        let settings = Settings::resolve(&PathBuf::from("x.mp4"), &opts).unwrap();
        let core = SharedCore(Arc::new(Mutex::new(Core::new(settings))));
        let worker = std::thread::current().id();
        let thread = core
            .apply(|c| {
                c.connected(Duration::ZERO, 1, 1);
                c.rect(Duration::ZERO, 0, 0, 1, 1, &[1, 2, 3, 0]);
                assert!(!c.finish(Duration::ZERO).is_empty());
                std::thread::current().id()
            })
            .await;
        assert_ne!(thread, worker);
    }

    #[test]
    fn replacing_a_public_timeline_makes_it_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.mp4.events.json");
        std::fs::write(&path, b"{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        Timeline {
            video: Some("demo.mp4".into()),
            fps: 30,
            size: Size::new(64, 32),
            duration: 1.0,
            events: vec![],
            cuts: vec![],
        }
        .write(&path)
        .unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    async fn start_with_encoder_script(
        dir: &std::path::Path,
        server: &fake::FakeRfb,
        script: &str,
    ) -> Recorder {
        use std::os::unix::fs::PermissionsExt;

        let ffmpeg = dir.join("ffmpeg");
        std::fs::write(&ffmpeg, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o700)).unwrap();
        let output = dir.join("recording.mp4");
        let settings = Settings::resolve(&output, &RecordOptions::default()).unwrap();
        // A parallel test's fork can inherit fs::write's handle until exec
        // or exit, and spawning the script then fails with ETXTBSY. Retry
        // only that error, bounded. The sleep is a real one: some callers
        // run on a paused clock.
        for attempt in 0..50 {
            let (_tx, inputs) = mpsc::unbounded_channel();
            match Recorder::start(RecorderSpec {
                source: StreamSource::Vnc(server.path.clone()),
                output: output.clone(),
                settings: settings.clone(),
                ffmpeg: ffmpeg.clone(),
                inputs,
            })
            .await
            {
                Ok(recorder) => return recorder,
                Err(error)
                    if attempt < 49
                        && error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                            e.kind() == std::io::ErrorKind::ExecutableFileBusy
                        }) =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => panic!("starting the recorder: {error:#}"),
            }
        }
        unreachable!("the last attempt returns or panics")
    }

    #[tokio::test]
    async fn byte_limit_ends_a_recording_without_a_duration() {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::spawn(16, 16, vec![]);
        // Simulate ffmpeg reaching -fs with a sparse file and closing stdin.
        let rec = start_with_encoder_script(
            dir.path(),
            &server,
            r#"while [ "$1" != "-fs" ]; do shift; done
exec truncate -s "$2" "$3""#,
        )
        .await;
        let done = rec.task.await.unwrap().unwrap();
        assert_eq!(std::fs::metadata(done.path).unwrap().len(), MAX_VIDEO_BYTES);
        assert!(done.ended_by.unwrap().contains("maximum video size"));
    }

    #[tokio::test]
    async fn byte_limit_allows_a_slow_trailer_during_a_frame_write() {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::spawn(16, 16, vec![]);
        // Read only the start of a frame larger than the pipe, then keep
        // stdin open until the simulated trailer write is released.
        let rec = start_with_encoder_script(
            dir.path(),
            &server,
            r#"while [ "$1" != "-fs" ]; do shift; done
head -c 1 >/dev/null
truncate -s "$2" "$3"
while [ ! -f "$3.release" ]; do sleep 0.01; done"#,
        )
        .await;
        let output = dir.path().join("recording.mp4");
        tokio::time::timeout(Duration::from_secs(30), async {
            while !at_video_limit(&output) {
                assert!(!rec.is_finished());
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("encoder never received the first frame");

        tokio::time::pause();
        tokio::time::sleep(Duration::from_secs(15)).await;
        tokio::time::resume();
        assert!(!rec.is_finished(), "write timeout interrupted the trailer");
        std::fs::write(dir.path().join("recording.mp4.release"), []).unwrap();
        let done = rec.task.await.unwrap().unwrap();
        assert!(done.ended_by.unwrap().contains("maximum video size"));
    }

    #[tokio::test]
    async fn stop_returns_when_the_encoder_stops_reading() {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::spawn(16, 16, vec![]);
        let rec = start_with_encoder_script(dir.path(), &server, "exec sleep infinity").await;
        // The clock is paused only now: a paused clock jumps ahead whenever
        // the runtime is idle, and would end the VNC handshake's deadline
        // while the fake server's answer is still on its way.
        tokio::time::pause();
        // Even before the first tick, finalization owes at least one frame.
        // The default frame is larger than the pipe and the child never reads.
        let error = tokio::time::timeout(Duration::from_secs(60), rec.stop())
            .await
            .expect("record stop hung on the encoder")
            .unwrap_err();
        assert!(error.to_string().contains("ffmpeg timed out"), "{error:#}");
    }

    #[tokio::test]
    async fn finish_reads_stderr_before_it_waits() {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::spawn(16, 16, vec![]);
        let rec = start_with_encoder_script(
            dir.path(),
            &server,
            concat!(
                "head -c 1048576 /dev/zero >&2\n",
                "cat >/dev/null\n",
                "head -c 1048576 /dev/zero >&2\n",
                "printf 'encoder diagnostic\\n' >&2\nexit 1",
            ),
        )
        .await;
        let error = rec.stop().await.unwrap_err().to_string();
        assert!(error.contains("ffmpeg exited"), "{error}");
        assert!(error.contains("encoder diagnostic"), "{error}");
    }

    /// Against the fake server: the recorder starts only once connected,
    /// survives the socket vanishing and coming back, takes inputs, and
    /// finalises to a file with a timeline beside it.
    #[tokio::test]
    async fn records_across_a_vanished_socket_and_finalises() {
        let avail = probe(None).await;
        let Ok(ffmpeg) = check(&avail, Format::Mp4) else {
            eprintln!("skipping: no ffmpeg with libx264 on this host");
            return;
        };
        let img = pattern(32, 16);
        let mut server = fake::spawn(32, 16, vec![update(&[raw_rect(&img, 0, 0, 32, 16)])]);
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("rec.mp4");
        let settings = Settings::resolve(
            &output,
            &RecordOptions {
                fps: Some(20),
                size: Some(Size::new(64, 32)),
                timeline: true,
                ..Default::default()
            },
        )
        .unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let rec = Recorder::start(RecorderSpec {
            source: StreamSource::Vnc(server.path.clone()),
            output: output.clone(),
            settings,
            ffmpeg,
            inputs: rx,
        })
        .await
        .unwrap();
        assert_eq!(
            server.connections.load(std::sync::atomic::Ordering::SeqCst),
            1
        );

        tokio::time::sleep(Duration::from_millis(300)).await;
        tx.send(TimedInput {
            at: Instant::now(),
            event: InputEvent::Click {
                button: "left".into(),
                x: Some(5),
                y: Some(5),
            },
        })
        .unwrap();
        server.vanish();
        tokio::time::sleep(Duration::from_millis(400)).await;
        server.reappear(32, 16, vec![update(&[raw_rect(&img, 0, 0, 32, 16)])]);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(
            server.connections.load(std::sync::atomic::Ordering::SeqCst) >= 2,
            "reconnected once the socket was back"
        );
        assert!(!rec.is_finished());

        let done = rec.stop().await.unwrap();
        assert_eq!(done.path, output);
        assert!(
            done.duration >= Duration::from_millis(1000),
            "{:?}",
            done.duration
        );
        assert!(output.metadata().unwrap().len() > 0);
        let side = done.timeline.unwrap();
        let doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&side).unwrap()).unwrap();
        assert_eq!(doc["events"][0]["kind"], "click");
        assert_eq!(doc["fps"], 20);
    }

    /// A socket nobody listens on is refused at start, not later.
    #[tokio::test]
    async fn start_fails_when_the_socket_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let (_tx, rx) = mpsc::unbounded_channel();
        let output = dir.path().join("x.mp4");
        let err = Recorder::start(RecorderSpec {
            source: StreamSource::Vnc(dir.path().join("missing.sock")),
            output: output.clone(),
            settings: Settings::resolve(&output, &RecordOptions::default()).unwrap(),
            ffmpeg: PathBuf::from("/nonexistent/ffmpeg"),
            inputs: rx,
        })
        .await
        .err()
        .expect("a missing socket refuses the start");
        assert!(format!("{err:#}").contains("missing.sock"), "{err:#}");
    }

    /// The recording stops itself at the maximum duration with a reason.
    #[tokio::test]
    async fn max_duration_ends_the_recording() {
        let avail = probe(None).await;
        let Ok(ffmpeg) = check(&avail, Format::Webm) else {
            eprintln!("skipping: no ffmpeg with libvpx-vp9 on this host");
            return;
        };
        let img = pattern(8, 8);
        let server = fake::spawn(8, 8, vec![update(&[raw_rect(&img, 0, 0, 8, 8)])]);
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("short.webm");
        let settings = Settings::resolve(
            &output,
            &RecordOptions {
                fps: Some(20),
                size: Some(Size::new(32, 32)),
                max_duration: Some(0.5),
                ..Default::default()
            },
        )
        .unwrap();
        let (_tx, rx) = mpsc::unbounded_channel();
        let rec = Recorder::start(RecorderSpec {
            source: StreamSource::Vnc(server.path.clone()),
            output,
            settings,
            ffmpeg,
            inputs: rx,
        })
        .await
        .unwrap();
        // Bounded, not one-shot: on a loaded host ffmpeg and the frame clock
        // can run past 0.5 s by more than a fixed margin (VML-61).
        let deadline = Instant::now() + Duration::from_secs(30);
        while !rec.is_finished() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(rec.is_finished(), "the recording outlived 0.5 s by 30 s");
        let done = rec.stop().await.unwrap();
        assert!(
            done.ended_by
                .as_deref()
                .unwrap_or("")
                .contains("maximum duration"),
            "{done:?}"
        );
        assert!(done.duration >= Duration::from_millis(500));
    }

    /// The native source: vmlab-hv's frame protocol, across the socket going
    /// away and coming back (a `vm restart`), with the guest's own cursor.
    #[tokio::test]
    async fn records_the_native_stream_across_a_restart() {
        let avail = probe(None).await;
        let Ok(ffmpeg) = check(&avail, Format::Mp4) else {
            eprintln!("skipping: no ffmpeg with libx264 on this host");
            return;
        };
        let display = crate::hvdisplay::fake::spawn(32, 16);
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("native.mp4");
        let settings = Settings::resolve(
            &output,
            &RecordOptions {
                fps: Some(20),
                size: Some(Size::new(64, 32)),
                ..Default::default()
            },
        )
        .unwrap();
        let (_tx, rx) = mpsc::unbounded_channel();
        let rec = Recorder::start(RecorderSpec {
            source: StreamSource::Native(display.path.clone()),
            output: output.clone(),
            settings,
            ffmpeg,
            inputs: rx,
        })
        .await
        .unwrap();
        display.cursor(vmlab_hv_display::Cursor {
            width: 2,
            height: 2,
            hot_x: 0,
            hot_y: 0,
            argb: vec![255; 16],
            x: 3,
            y: 3,
            visible: true,
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        display.vanish();
        tokio::time::sleep(Duration::from_millis(300)).await;
        display.reappear();
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(
            display
                .connections
                .load(std::sync::atomic::Ordering::SeqCst)
                >= 2,
            "reconnected once the socket was back"
        );
        assert!(!rec.is_finished());
        let done = rec.stop().await.unwrap();
        assert!(done.duration >= Duration::from_millis(1000), "{done:?}");
        assert!(output.metadata().unwrap().len() > 0);
    }

    /// A guest that defines a cursor of size zero does not end the recording
    /// of its own screen (review record-vision F1).
    #[tokio::test]
    async fn a_native_cursor_of_size_zero_keeps_the_recording() {
        let avail = probe(None).await;
        let Ok(ffmpeg) = check(&avail, Format::Mp4) else {
            eprintln!("skipping: no ffmpeg with libx264 on this host");
            return;
        };
        let display = crate::hvdisplay::fake::spawn(32, 16);
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("zero-cursor.mp4");
        let settings = Settings::resolve(
            &output,
            &RecordOptions {
                fps: Some(20),
                size: Some(Size::new(64, 32)),
                ..Default::default()
            },
        )
        .unwrap();
        let (_tx, rx) = mpsc::unbounded_channel();
        let rec = Recorder::start(RecorderSpec {
            source: StreamSource::Native(display.path.clone()),
            output: output.clone(),
            settings,
            ffmpeg,
            inputs: rx,
        })
        .await
        .unwrap();
        display.cursor(vmlab_hv_display::Cursor {
            width: 0,
            height: 0,
            hot_x: 0,
            hot_y: 0,
            argb: vec![],
            x: 3,
            y: 3,
            visible: true,
        });
        // Time for the shape to arrive and for frames to be composed with it.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!rec.is_finished(), "the recorder task ended");
        rec.stop().await.unwrap();
        assert!(output.metadata().unwrap().len() > 0);
    }

    #[tokio::test]
    async fn native_recording_excludes_placeholders_and_compresses_the_gap() {
        let avail = probe(None).await;
        let Ok(ffmpeg) = check(&avail, Format::Mp4) else {
            eprintln!("skipping: no ffmpeg with libx264 on this host");
            return;
        };
        let display = crate::hvdisplay::fake::spawn(128, 64);
        display.placeholder();
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("placeholder.mp4");
        let settings = Settings::resolve(
            &output,
            &RecordOptions {
                fps: Some(20),
                size: Some(Size::new(128, 64)),
                compress_idle: Some(0.2),
                timeline: true,
                ..Default::default()
            },
        )
        .unwrap();
        let (_tx, rx) = mpsc::unbounded_channel();
        let rec = Recorder::start(RecorderSpec {
            source: StreamSource::Native(display.path.clone()),
            output: output.clone(),
            settings,
            ffmpeg,
            inputs: rx,
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        let green = [0, 255, 0, 0].repeat(128 * 64);
        display.show(
            128,
            64,
            green.clone(),
            vec![vmlab_hv_display::Rect {
                x: 0,
                y: 0,
                width: 128,
                height: 64,
            }],
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        for _ in 0..8 {
            display.placeholder();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        display.show(128, 64, green, vec![]);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let done = rec.stop().await.unwrap();
        let timeline: serde_json::Value =
            serde_json::from_slice(&std::fs::read(done.timeline.unwrap()).unwrap()).unwrap();
        assert!(
            timeline["cuts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|cut| cut["wall_start"].as_f64().unwrap() >= 0.35
                    && cut["wall_end"].as_f64().unwrap() - cut["wall_start"].as_f64().unwrap()
                        > 0.5),
            "{timeline}"
        );
        let decoded = tokio::process::Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&output)
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
            .output()
            .await
            .unwrap();
        assert!(decoded.status.success());
        assert!(!decoded.stdout.is_empty());
        assert!(
            decoded
                .stdout
                .as_chunks::<3>()
                .0
                .iter()
                .all(|p| p[0] < 10 && p[1] > 240 && p[2] < 10),
            "every encoded frame is guest green, including the first and reset gap"
        );
    }
}
